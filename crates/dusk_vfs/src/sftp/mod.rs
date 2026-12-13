//! `SftpFs` (SPEC §2.3): remote folders over SFTP through the system `ssh` binary.
//!
//! [`SftpFs`] keeps one [`SftpHost`] per host; each is its own file system instance (so the
//! transfer engine renames and server-side copies within one host only) with at most one
//! `ssh` connection, opened on first use and reopened after it drops. Connection state is
//! published for the panes' badges.

mod conn;

use std::collections::HashMap;
use std::io;
use std::ops::Range;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use futures_core::Stream;
use openssh_sftp_client::Error as SftpError;
use openssh_sftp_client::error::SftpErrorKind;
use openssh_sftp_client::file::TokioCompatFile;
use openssh_sftp_client::metadata::{MetaData, MetaDataBuilder, Permissions};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, ReadBuf};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use conn::Conn;
pub use conn::{SshOptions, ssh_args};

use crate::{
    CopyPolicy, CopyProgress, DeletePolicy, DirBatchSender, DirEntry, EntryKind, EntryMeta, FileSystem, MetadataUpdate,
    RemoveOutcome, TransferOutcome, VfsCapabilities, VfsError, VfsPath, VfsUri, WritableFs, WriteOptions,
};

const BATCH: usize = 512;

/// A host's connection, for the pane badge (SPEC §5 M6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnState {
    Connecting,
    Connected,
    /// Couldn't connect; ssh's last message.
    Failed(String),
    /// Was connected and dropped; the next use reconnects.
    Lost,
}

pub struct SftpFs {
    opts: Arc<RwLock<SshOptions>>,
    hosts: Mutex<HashMap<String, Arc<SftpHost>>>,
    changes: watch::Sender<u64>,
}

impl SftpFs {
    pub fn new(opts: SshOptions) -> Self {
        Self { opts: Arc::new(RwLock::new(opts)), hosts: Mutex::new(HashMap::new()), changes: watch::channel(0).0 }
    }

    /// Changes how later connections start `ssh` (open ones stay as they are).
    pub fn set_options(&self, opts: SshOptions) {
        *self.opts.write().unwrap() = opts;
    }

    pub fn options(&self) -> SshOptions {
        self.opts.read().unwrap().clone()
    }

    /// The file system for one host.
    pub fn host(&self, host: &str) -> Arc<SftpHost> {
        let mut hosts = self.hosts.lock().unwrap();
        hosts
            .entry(host.to_string())
            .or_insert_with(|| {
                Arc::new(SftpHost {
                    host: host.to_string(),
                    key: format!("sftp://{host}"),
                    opts: self.opts.clone(),
                    slot: tokio::sync::Mutex::new(None),
                    state: Mutex::new(None),
                    changes: self.changes.clone(),
                })
            })
            .clone()
    }

    /// The connection state of `host`, if Dusk Commander has tried to connect.
    pub fn state(&self, host: &str) -> Option<ConnState> {
        self.hosts.lock().unwrap().get(host).and_then(|h| h.state())
    }

    /// Bumps whenever any host's state changes.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Closes the connection to `host`; the next use reconnects.
    pub async fn disconnect(&self, host: &str) {
        let h = self.hosts.lock().unwrap().get(host).cloned();
        if let Some(h) = h {
            h.disconnect().await;
        }
    }
}

pub struct SftpHost {
    host: String,
    key: String,
    opts: Arc<RwLock<SshOptions>>,
    slot: tokio::sync::Mutex<Option<Arc<Conn>>>,
    state: Mutex<Option<ConnState>>,
    changes: watch::Sender<u64>,
}

impl SftpHost {
    pub fn name(&self) -> &str {
        &self.host
    }

    pub fn state(&self) -> Option<ConnState> {
        self.state.lock().unwrap().clone()
    }

    fn set_state(&self, state: ConnState) {
        let mut s = self.state.lock().unwrap();
        if s.as_ref() != Some(&state) {
            *s = Some(state);
            self.changes.send_modify(|n| *n += 1);
        }
    }

    async fn disconnect(&self) {
        if let Some(c) = self.slot.lock().await.take() {
            c.kill();
        }
        *self.state.lock().unwrap() = None;
        self.changes.send_modify(|n| *n += 1);
    }

    /// The open connection, connecting first if needed.
    async fn conn(&self, cancel: &CancellationToken) -> Result<Arc<Conn>, VfsError> {
        let mut slot = tokio::select! {
            s = self.slot.lock() => s,
            _ = cancel.cancelled() => return Err(VfsError::Cancelled),
        };
        if let Some(c) = &*slot {
            if c.alive() {
                return Ok(c.clone());
            }
            *slot = None;
            self.set_state(ConnState::Lost);
        }
        self.set_state(ConnState::Connecting);
        // A pane restored at launch may get here before the app's askpass bridge is up.
        for _ in 0..150 {
            if !self.opts.read().unwrap().askpass_pending {
                break;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(20)) => {}
                _ = cancel.cancelled() => return Err(VfsError::Cancelled),
            }
        }
        let opts = self.opts.read().unwrap().clone();
        match Conn::open(&opts, &self.host, cancel).await {
            Ok(c) => {
                let c = Arc::new(c);
                *slot = Some(c.clone());
                self.set_state(ConnState::Connected);
                tracing::info!(target: "duskc::sftp", "connected");
                Ok(c)
            }
            Err(VfsError::Cancelled) => {
                *self.state.lock().unwrap() = None;
                self.changes.send_modify(|n| *n += 1);
                Err(VfsError::Cancelled)
            }
            Err(e) => {
                self.set_state(ConnState::Failed(e.to_string()));
                Err(e)
            }
        }
    }

    /// Runs one SFTP call on the connection, cancellable, and notices a dropped connection.
    async fn call<T, F>(&self, cancel: &CancellationToken, op: impl FnOnce(Arc<Conn>) -> F) -> Result<T, VfsError>
    where
        F: Future<Output = Result<T, SftpError>>,
    {
        let conn = self.conn(cancel).await?;
        let r = tokio::select! {
            r = op(conn.clone()) => r,
            _ = cancel.cancelled() => return Err(VfsError::Cancelled),
        };
        r.map_err(|e| self.map_err(&conn, e))
    }

    fn map_err(&self, conn: &Conn, e: SftpError) -> VfsError {
        match e {
            SftpError::SftpError(kind, msg) => match kind {
                SftpErrorKind::NoSuchFile => VfsError::NotFound,
                SftpErrorKind::PermDenied => VfsError::PermissionDenied { hint: None },
                SftpErrorKind::OpUnsupported => VfsError::Unsupported,
                _ => VfsError::Other(msg.to_string().into()),
            },
            SftpError::UnsupportedExtension(_) => VfsError::Unsupported,
            other => {
                // Anything else means the channel itself broke: drop the connection so the next
                // call reconnects, and let callers retry.
                conn.kill();
                self.set_state(ConnState::Lost);
                VfsError::Transient(Box::new(other))
            }
        }
    }

    fn path(uri: &VfsUri) -> Result<&Path, VfsError> {
        match uri {
            VfsUri::Sftp { path, .. } if path.is_absolute() => Ok(path.to_std_path()),
            _ => Err(VfsError::Unsupported),
        }
    }

    /// The home folder (`sftp://host` without a path).
    pub async fn home(&self, cancel: CancellationToken) -> Result<VfsPath, VfsError> {
        self.call(&cancel, |c| async move { c.sftp.fs().canonicalize(".").await }).await.map(VfsPath::from)
    }

    async fn lstat(&self, path: &Path, cancel: &CancellationToken) -> Result<MetaData, VfsError> {
        let p = path.to_path_buf();
        self.call(cancel, |c| async move { c.sftp.fs().symlink_metadata(&p).await }).await
    }

    /// Full metadata for an entry whose lstat result is `md`: symlinks get their target.
    async fn entry_meta(&self, path: &Path, name: &[u8], md: MetaData, cancel: &CancellationToken) -> EntryMeta {
        let mut meta = to_meta(&md, name);
        if matches!(meta.kind, EntryKind::Symlink { .. }) {
            let p = path.to_path_buf();
            let target = self.call(cancel, |c| async move { c.sftp.fs().read_link(&p).await }).await;
            let p = path.to_path_buf();
            let followed = self.call(cancel, |c| async move { c.sftp.fs().metadata(&p).await }).await;
            meta.kind = EntryKind::Symlink {
                target: target.map(VfsPath::from).unwrap_or_default(),
                target_is_dir: followed.ok().and_then(|m| m.file_type()).map(|t| t.is_dir()),
            };
        }
        meta
    }

    async fn remove_tree(&self, path: &Path, cancel: &CancellationToken) -> Result<(), VfsError> {
        let md = self.lstat(path, cancel).await?;
        if md.file_type().is_some_and(|t| t.is_dir()) {
            let p = path.to_path_buf();
            let children = self.list_names(&p, cancel).await?;
            for name in children {
                Box::pin(self.remove_tree(&p.join(name.as_os_str()), cancel)).await?;
            }
            let p = path.to_path_buf();
            self.call(cancel, |c| async move { c.sftp.fs().remove_dir(&p).await }).await
        } else {
            let p = path.to_path_buf();
            self.call(cancel, |c| async move { c.sftp.fs().remove_file(&p).await }).await
        }
    }

    async fn list_names(&self, path: &Path, cancel: &CancellationToken) -> Result<Vec<VfsPath>, VfsError> {
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let uri = VfsUri::sftp(self.host.clone(), VfsPath::from(path));
        let list = self.read_dir(&uri, tx, cancel.clone());
        let collect = async {
            let mut names = Vec::new();
            while let Some(batch) = rx.recv().await {
                names.extend(batch.into_iter().map(|e: DirEntry| e.name));
            }
            names
        };
        let (r, names) = tokio::join!(list, collect);
        r.map(|_| names)
    }

    /// Whether `a` and `b` name the same item on a case-insensitive server (a case-only
    /// rename). SFTP has no inode numbers, so this compares the folder, the name ignoring case,
    /// and what lstat says about both.
    async fn same_item(&self, a: &Path, b: &Path, cancel: &CancellationToken) -> Result<bool, VfsError> {
        let names_match = a.parent() == b.parent()
            && match (a.file_name(), b.file_name()) {
                (Some(x), Some(y)) => x.to_string_lossy().to_lowercase() == y.to_string_lossy().to_lowercase(),
                _ => false,
            };
        if !names_match {
            return Ok(false);
        }
        let (ma, mb) = (self.lstat(a, cancel).await?, self.lstat(b, cancel).await?);
        let key = |m: &MetaData| {
            (m.len(), m.modified().map(|t| t.as_system_time()), m.permissions().map(|p| p.as_raw().bits()), m.uid())
        };
        Ok(key(&ma) == key(&mb))
    }

    async fn exists(&self, path: &Path, cancel: &CancellationToken) -> Result<bool, VfsError> {
        match self.lstat(path, cancel).await {
            Ok(_) => Ok(true),
            Err(VfsError::NotFound) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

fn to_meta(md: &MetaData, name: &[u8]) -> EntryMeta {
    let kind = match md.file_type() {
        Some(t) if t.is_dir() => EntryKind::Dir,
        Some(t) if t.is_file() => EntryKind::File,
        Some(t) if t.is_symlink() => EntryKind::Symlink { target: VfsPath::default(), target_is_dir: None },
        _ => EntryKind::Other,
    };
    let is_file = kind == EntryKind::File;
    EntryMeta {
        kind,
        size: if is_file { md.len() } else { None },
        modified: md.modified().map(|t| t.as_system_time()),
        created: None,
        permissions: md.permissions().map(|p| p.as_raw().bits() & 0o7777),
        hidden: name.first() == Some(&b'.'),
        dataless: false,
    }
}

/// Classifies stream errors: a broken connection becomes `ConnectionAborted`, which the
/// transfer engine retries (SPEC §2.3).
fn stream_err(e: io::Error) -> io::Error {
    let broken = match e.get_ref().and_then(|inner| inner.downcast_ref::<SftpError>()) {
        Some(SftpError::SftpError(..)) => false,
        Some(_) => true,
        None => !matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied),
    };
    if broken { io::Error::new(io::ErrorKind::ConnectionAborted, e.to_string()) } else { e }
}

/// A remote file as `AsyncRead` / `AsyncWrite` with errors classified.
struct RemoteFile(Pin<Box<TokioCompatFile>>);

impl AsyncRead for RemoteFile {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.0.as_mut().poll_read(cx, buf).map_err(stream_err)
    }
}

impl AsyncWrite for RemoteFile {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.0.as_mut().poll_write(cx, buf).map_err(stream_err)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.as_mut().poll_flush(cx).map_err(stream_err)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.as_mut().poll_shutdown(cx).map_err(stream_err)
    }
}

#[async_trait::async_trait]
impl FileSystem for SftpHost {
    fn capabilities(&self, _: &VfsUri) -> VfsCapabilities {
        VfsCapabilities {
            seekable_read: true,
            atomic_rename: false,
            case_sensitive: true,
            symlinks: true,
            posix_permissions: true,
            supports_trash: false,
            mtime_precision: Duration::from_secs(1),
        }
    }

    fn instance_key(&self) -> &str {
        &self.key
    }

    async fn metadata(&self, uri: &VfsUri, cancel: CancellationToken) -> Result<EntryMeta, VfsError> {
        let path = Self::path(uri)?;
        let md = self.lstat(path, &cancel).await?;
        let name = uri.path().file_name().unwrap_or_default();
        Ok(self.entry_meta(path, name.as_bytes(), md, &cancel).await)
    }

    async fn read_dir(&self, uri: &VfsUri, tx: DirBatchSender, cancel: CancellationToken) -> Result<(), VfsError> {
        let path = Self::path(uri)?.to_path_buf();
        let p = path.clone();
        let dir = match self.call(&cancel, |c| async move { c.sftp.fs().open_dir(&p).await }).await {
            // OpenSSH reports "not a folder" as "no such file", others as a generic failure.
            Err(e @ (VfsError::Other(_) | VfsError::NotFound)) => {
                let md = self.lstat(&path, &cancel).await?;
                return Err(if md.file_type().is_some_and(|t| !t.is_dir()) { VfsError::NotADirectory } else { e });
            }
            other => other?,
        };
        let mut stream = Box::pin(dir.read_dir());
        let mut batch = Vec::with_capacity(BATCH);
        let mut links = Vec::new();
        loop {
            let next = tokio::select! {
                n = std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)) => n,
                _ = cancel.cancelled() => return Err(VfsError::Cancelled),
            };
            let entry = match next {
                None => break,
                Some(Ok(e)) => e,
                Some(Err(e)) => {
                    let conn = self.conn(&cancel).await?;
                    return Err(self.map_err(&conn, e));
                }
            };
            let name = VfsPath::from(entry.filename().to_path_buf());
            if matches!(name.as_bytes(), b"." | b"..") {
                continue;
            }
            let meta = to_meta(&entry.metadata(), name.as_bytes());
            if matches!(meta.kind, EntryKind::Symlink { .. }) {
                links.push(DirEntry { name, meta });
                continue;
            }
            batch.push(DirEntry { name, meta });
            if batch.len() >= BATCH && tx.send(std::mem::take(&mut batch)).await.is_err() {
                return Err(VfsError::Cancelled);
            }
        }
        // Symlinks need target + stat; resolve them with bounded concurrency without a redundant lstat.
        if !links.is_empty()
            && let Ok(conn) = self.conn(&cancel).await
        {
            let sem = Arc::new(tokio::sync::Semaphore::new(16));
            let mut set = tokio::task::JoinSet::new();
            let total = links.len();
            let mut resolved = std::mem::take(&mut links);
            for (idx, link) in resolved.iter().enumerate() {
                let p = path.join(link.name.as_os_str());
                let conn = conn.clone();
                let sem = sem.clone();
                let c = cancel.clone();
                set.spawn(async move {
                    let _permit = sem.acquire_owned().await.ok()?;
                    if c.is_cancelled() {
                        return None;
                    }
                    let (mut fs1, mut fs2) = (conn.sftp.fs(), conn.sftp.fs());
                    let (target, followed) = tokio::join!(fs1.read_link(&p), fs2.metadata(&p));
                    Some((
                        idx,
                        target.ok().map(VfsPath::from).unwrap_or_default(),
                        followed.ok().and_then(|m| m.file_type()).map(|t| t.is_dir()),
                    ))
                });
            }
            while let Some(res) = set.join_next().await {
                if cancel.is_cancelled() {
                    set.abort_all();
                    return Err(VfsError::Cancelled);
                }
                if let Ok(Some((idx, target, target_is_dir))) = res
                    && idx < total
                {
                    resolved[idx].meta.kind = EntryKind::Symlink { target, target_is_dir };
                }
            }
            batch.extend(resolved);
        }
        // Without a connection the links stay listed, just unresolved.
        batch.append(&mut links);
        if !batch.is_empty() && tx.send(batch).await.is_err() {
            return Err(VfsError::Cancelled);
        }
        Ok(())
    }

    async fn open_read(
        &self,
        uri: &VfsUri,
        cancel: CancellationToken,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, VfsError> {
        let p = Self::path(uri)?.to_path_buf();
        let file = self.call(&cancel, |c| async move { c.sftp.open(&p).await }).await?;
        Ok(Box::new(RemoteFile(Box::pin(TokioCompatFile::new(file)))))
    }

    async fn read_range(&self, uri: &VfsUri, range: Range<u64>, cancel: CancellationToken) -> Result<Bytes, VfsError> {
        let p = Self::path(uri)?.to_path_buf();
        let file = self.call(&cancel, |c| async move { c.sftp.open(&p).await }).await?;
        let mut file = Box::pin(TokioCompatFile::new(file));
        let io = |e: io::Error| VfsError::Transient(Box::new(stream_err(e)));
        file.as_mut().seek(io::SeekFrom::Start(range.start)).await.map_err(io)?;
        let len = range.end.saturating_sub(range.start);
        let mut buf = Vec::with_capacity(len.min(16 << 20) as usize);
        let mut limited = file.as_mut().take(len);
        let read = limited.read_to_end(&mut buf);
        tokio::select! {
            r = read => r.map_err(io)?,
            _ = cancel.cancelled() => return Err(VfsError::Cancelled),
        };
        Ok(Bytes::from(buf))
    }

    fn as_writable(&self) -> Option<&dyn WritableFs> {
        Some(self)
    }
}

#[async_trait::async_trait]
impl WritableFs for SftpHost {
    async fn open_write(
        &self,
        uri: &VfsUri,
        opts: WriteOptions,
        cancel: CancellationToken,
    ) -> Result<Box<dyn AsyncWrite + Send + Unpin>, VfsError> {
        let path = Self::path(uri)?.to_path_buf();
        let p = path.clone();
        let opened = self
            .call(&cancel, |c| async move {
                let mut o = c.sftp.options();
                o.write(true).create(true);
                if opts.create_new {
                    o.create_new(true);
                } else {
                    o.truncate(true);
                }
                o.open(&p).await
            })
            .await;
        let file = match opened {
            // SFTP v3 reports an existing file as a generic failure.
            Err(VfsError::Other(_)) if opts.create_new && self.exists(&path, &cancel).await? => {
                return Err(VfsError::AlreadyExists);
            }
            other => other?,
        };
        Ok(Box::new(RemoteFile(Box::pin(TokioCompatFile::new(file)))))
    }

    async fn create_dir(&self, uri: &VfsUri, recursive: bool, cancel: CancellationToken) -> Result<(), VfsError> {
        let path = Self::path(uri)?.to_path_buf();
        let mut todo = vec![path.clone()];
        if recursive {
            todo = path.ancestors().filter(|a| a.parent().is_some()).map(Path::to_path_buf).collect();
            todo.reverse();
        }
        for dir in todo {
            let d = dir.clone();
            match self.call(&cancel, |c| async move { c.sftp.fs().create_dir(&d).await }).await {
                Ok(()) => {}
                Err(VfsError::Other(_) | VfsError::PermissionDenied { .. }) if recursive || dir != path => {
                    // Already there? Then carry on (recursive creation is idempotent).
                    let md = self.lstat(&dir, &cancel).await?;
                    if !md.file_type().is_some_and(|t| t.is_dir()) {
                        return Err(VfsError::AlreadyExists);
                    }
                }
                Err(VfsError::Other(e)) => {
                    return Err(if self.exists(&dir, &cancel).await? {
                        VfsError::AlreadyExists
                    } else {
                        VfsError::Other(e)
                    });
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    async fn create_symlink(&self, uri: &VfsUri, target: &VfsPath, cancel: CancellationToken) -> Result<(), VfsError> {
        let link = Self::path(uri)?.to_path_buf();
        if self.exists(&link, &cancel).await? {
            return Err(VfsError::AlreadyExists);
        }
        let target = target.to_std_path().to_path_buf();
        self.call(&cancel, |c| async move { c.sftp.fs().symlink(&target, &link).await }).await
    }

    async fn rename(&self, from: &VfsUri, to: &VfsUri, cancel: CancellationToken) -> Result<(), VfsError> {
        let (f, t) = (Self::path(from)?.to_path_buf(), Self::path(to)?.to_path_buf());
        // The server may use `posix-rename`, which replaces; Dusk Commander never does (WritableFs).
        // Checked first, so a race with another client could still replace.
        if f != t && self.exists(&t, &cancel).await? && !self.same_item(&f, &t, &cancel).await? {
            return Err(VfsError::AlreadyExists);
        }
        self.call(&cancel, |c| async move { c.sftp.fs().rename(&f, &t).await }).await
    }

    async fn remove(
        &self,
        uri: &VfsUri,
        policy: DeletePolicy,
        cancel: CancellationToken,
    ) -> Result<RemoveOutcome, VfsError> {
        if policy == DeletePolicy::Trash {
            return Err(VfsError::Unsupported);
        }
        self.remove_tree(Self::path(uri)?, &cancel).await?;
        Ok(RemoveOutcome::default())
    }

    async fn remove_empty_dir(&self, uri: &VfsUri, cancel: CancellationToken) -> Result<(), VfsError> {
        let p = Self::path(uri)?.to_path_buf();
        self.call(&cancel, |c| async move { c.sftp.fs().remove_dir(&p).await }).await
    }

    async fn set_metadata(
        &self,
        uri: &VfsUri,
        meta: &MetadataUpdate,
        cancel: CancellationToken,
    ) -> Result<(), VfsError> {
        let path = Self::path(uri)?.to_path_buf();
        let mut b = MetaDataBuilder::new();
        if let Some(modified) = meta.modified {
            let current = self.lstat(&path, &cancel).await?;
            let stamp =
                |t| openssh_sftp_client::UnixTimeStamp::new(t).map_err(|e| VfsError::Other(e.to_string().into()));
            let accessed = current.accessed().map(|a| a.as_system_time()).unwrap_or(modified);
            b.time(stamp(accessed)?, stamp(modified)?);
        }
        if let Some(mode) = meta.permissions {
            b.permissions(Permissions::from((mode & 0o7777) as u16));
        }
        let md = b.create();
        self.call(&cancel, |c| async move { c.sftp.fs().set_metadata(&path, md).await }).await
    }

    /// Server-side copy through the `copy-data` extension; `Unsupported` without it, so the
    /// engine streams through Dusk Commander instead.
    async fn copy_within(
        &self,
        from: &VfsUri,
        to: &VfsUri,
        policy: CopyPolicy,
        progress: Arc<CopyProgress>,
        cancel: CancellationToken,
    ) -> Result<TransferOutcome, VfsError> {
        let (f, t) = (Self::path(from)?.to_path_buf(), Self::path(to)?.to_path_buf());
        let conn = self.conn(&cancel).await?;
        if !conn.sftp.support_copy() {
            return Err(VfsError::Unsupported);
        }
        let md = self.lstat(&f, &cancel).await?;
        if md.file_type().is_some_and(|t| t.is_symlink()) && !policy.follow_symlinks {
            let p = f.clone();
            let target = self.call(&cancel, |c| async move { c.sftp.fs().read_link(&p).await }).await?;
            self.create_symlink(to, &VfsPath::from(target), cancel).await?;
            return Ok(TransferOutcome::default());
        }
        if self.exists(&t, &cancel).await? {
            return Err(VfsError::AlreadyExists);
        }
        let size = md.len().unwrap_or(0);
        self.copy_chunks(&f, &t, size, &progress, &cancel).await?;
        if let Some(m) = md.modified() {
            let update = MetadataUpdate { modified: Some(m.as_system_time()), permissions: None };
            let _ = self.set_metadata(to, &update, cancel).await;
        }
        Ok(TransferOutcome { bytes: size })
    }
}

/// Server-side copies go in chunks of this size, so they report progress and stop on cancel.
const COPY_CHUNK: u64 = 8 << 20;

impl SftpHost {
    async fn copy_chunks(
        &self,
        from: &Path,
        to: &Path,
        size: u64,
        progress: &CopyProgress,
        cancel: &CancellationToken,
    ) -> Result<(), VfsError> {
        let (src, dst) = (from.to_path_buf(), to.to_path_buf());
        let (mut from, mut to_file) = self
            .call(cancel, |c| async move {
                let from = c.sftp.open(&src).await?;
                let to = c.sftp.options().write(true).create_new(true).open(&dst).await?;
                Ok((from, to))
            })
            .await?;
        let mut done = 0;
        let result: Result<(), VfsError> = async {
            while done < size {
                while progress.paused.load(Ordering::Relaxed) {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(100)) => {}
                        _ = cancel.cancelled() => return Err(VfsError::Cancelled),
                    }
                }
                let n = (size - done).min(COPY_CHUNK);
                let Some(n) = std::num::NonZeroU64::new(n) else { break };
                let conn = self.conn(cancel).await?;
                tokio::select! {
                    r = from.copy_to(&mut to_file, n) => r.map_err(|e| self.map_err(&conn, e))?,
                    _ = cancel.cancelled() => return Err(VfsError::Cancelled),
                }
                done += n.get();
                progress.copied.fetch_add(n.get(), Ordering::Relaxed);
            }
            let conn = self.conn(cancel).await?;
            to_file.close().await.map_err(|e| self.map_err(&conn, e))
        }
        .await;
        if let Err(e) = result {
            // Only remove `to` after `create_new` succeeded above (never an existing destination).
            let dst = to.to_path_buf();
            let _ = self.call(&CancellationToken::new(), |c| async move { c.sftp.fs().remove_file(&dst).await }).await;
            return Err(e);
        }
        Ok(())
    }
}
