//! `ArchiveFs` (SPEC §2.3): zip, tar, tar.gz, tar.zst and 7z archives mounted read-only,
//! including encrypted zip and 7z archives once their password is given.
//!
//! Mounting builds an [`index::Index`] once per archive file (zip: its central directory;
//! tar: every header, which for compressed tarballs means decompressing the whole stream,
//! with progress). Indexes are cached and rebuilt when the archive file changes. Archives
//! inside other archives are first copied to a bounded scratch folder.

mod index;
mod scan;

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::local::run_blocking;
use crate::{
    ArchiveFormat, DirBatchSender, DirEntry, EntryKind, EntryMeta, FileSystem, VfsCapabilities, VfsError, VfsPath,
    VfsUri,
};
use index::{Index, Locator};
use scan::Secret;

/// How many mounted archives keep their index in memory.
const CACHED_MOUNTS: usize = 12;
const BATCH: usize = 2048;

/// Indexing progress of one archive, in bytes of the archive file (zip: entries).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexProgress {
    pub done: u64,
    pub total: u64,
    /// `total` counts entries rather than bytes.
    pub entries: bool,
}

struct Mount {
    path: PathBuf,
    format: ArchiveFormat,
    stamp: (u64, Option<SystemTime>),
    index: Index,
    /// Zip readers ready for reuse (each holds the parsed central directory).
    zips: Mutex<Vec<zip::ZipArchive<File>>>,
    /// The parsed 7z header.
    sevenz: Option<sevenz_rust2::Archive>,
    /// The password the archive was opened with; dropped (and wiped) with the mount.
    password: Option<Secret>,
}

type Slot = Arc<tokio::sync::Mutex<Option<Arc<Mount>>>>;
/// Bytes (or entries) done, the total, and whether the total counts entries.
type Progress = (Arc<AtomicU64>, u64, bool);

pub struct ArchiveFs {
    scratch: PathBuf,
    scratch_limit: AtomicU64,
    slots: Mutex<(HashMap<VfsUri, Slot>, VecDeque<VfsUri>)>,
    progress: Mutex<HashMap<VfsUri, Progress>>,
    /// Passwords for encrypted archives, by archive URI. Memory only (SPEC §2.3): never
    /// written to disk or logs, and forgotten when the archive leaves the mount cache.
    passwords: Mutex<HashMap<VfsUri, Secret>>,
    /// Where archives on remote hosts are read from.
    remote: std::sync::OnceLock<Arc<crate::SftpFs>>,
    docker: std::sync::OnceLock<Arc<std::sync::OnceLock<Arc<dyn crate::vfs::BackendProvider>>>>,
    git: std::sync::OnceLock<Arc<std::sync::OnceLock<Arc<dyn FileSystem>>>>,
}

impl ArchiveFs {
    /// `scratch` holds copies of archives nested in other archives, up to `scratch_limit` bytes.
    pub fn new(scratch: PathBuf, scratch_limit: u64) -> Self {
        Self {
            scratch,
            scratch_limit: AtomicU64::new(scratch_limit),
            slots: Mutex::new((HashMap::new(), VecDeque::new())),
            progress: Mutex::new(HashMap::new()),
            passwords: Mutex::new(HashMap::new()),
            remote: std::sync::OnceLock::new(),
            docker: std::sync::OnceLock::new(),
            git: std::sync::OnceLock::new(),
        }
    }

    /// Lets archives on SFTP hosts be mounted (they are staged to scratch first).
    pub fn set_remote(&self, sftp: Arc<crate::SftpFs>) {
        let _ = self.remote.set(sftp);
    }

    /// Lets archives inside Git commits be mounted.
    pub(crate) fn set_git(&self, git: Arc<std::sync::OnceLock<Arc<dyn FileSystem>>>) {
        let _ = self.git.set(git);
    }

    /// Lets archives inside Docker containers, images and volumes be mounted.
    pub(crate) fn set_docker(&self, docker: Arc<std::sync::OnceLock<Arc<dyn crate::vfs::BackendProvider>>>) {
        let _ = self.docker.set(docker);
    }

    /// The file system that holds the archive file `container` (not a local one).
    fn source(&self, container: &VfsUri) -> Result<Arc<dyn FileSystem + '_>, VfsError> {
        match container {
            VfsUri::Sftp { host, .. } => {
                Ok(self.remote.get().ok_or(VfsError::Unsupported)?.host(host) as Arc<dyn FileSystem>)
            }
            VfsUri::Docker { .. } => {
                let provider = self.docker.get().and_then(|d| d.get()).ok_or(VfsError::Unsupported)?;
                Ok(provider.backend(container))
            }
            VfsUri::GitTree { .. } => Ok(self.git.get().and_then(|g| g.get()).ok_or(VfsError::Unsupported)?.clone()),
            _ => Err(VfsError::Unsupported),
        }
    }

    /// Sets the password for the encrypted archive at `container`; the next listing or read
    /// tries it. A wrong password is forgotten again.
    pub fn set_password(&self, container: &VfsUri, password: String) {
        self.passwords.lock().unwrap().insert(container.clone(), Zeroizing::new(password));
    }

    pub fn set_scratch_limit(&self, bytes: u64) {
        self.scratch_limit.store(bytes, Ordering::Relaxed);
    }

    /// Progress of an index being built for the archive at `container`, if one is.
    pub fn progress(&self, container: &VfsUri) -> Option<IndexProgress> {
        let map = self.progress.lock().unwrap();
        let (done, total, entries) = map.get(container)?;
        Some(IndexProgress { done: done.load(Ordering::Relaxed), total: *total, entries: *entries })
    }

    fn slot(&self, container: &VfsUri) -> Slot {
        let mut guard = self.slots.lock().unwrap();
        let (map, order) = &mut *guard;
        if let Some(slot) = map.get(container) {
            let slot = slot.clone();
            order.retain(|u| u != container);
            order.push_back(container.clone());
            return slot;
        }
        while order.len() >= CACHED_MOUNTS {
            let Some(old) = order.pop_front() else { break };
            map.remove(&old);
            self.passwords.lock().unwrap().remove(&old);
        }
        let slot: Slot = Arc::default();
        map.insert(container.clone(), slot.clone());
        order.push_back(container.clone());
        slot
    }

    /// The archive file on disk: the file itself for local archives, a scratch copy for
    /// archives inside archives.
    async fn container_file(&self, container: &VfsUri, cancel: &CancellationToken) -> Result<PathBuf, VfsError> {
        match container {
            VfsUri::Local { path } => Ok(path.to_std_path().to_path_buf()),
            VfsUri::Archive { .. } | VfsUri::Sftp { .. } | VfsUri::Docker { .. } | VfsUri::GitTree { .. } => {
                self.stage(container, cancel).await
            }
        }
    }

    async fn stage(&self, container: &VfsUri, cancel: &CancellationToken) -> Result<PathBuf, VfsError> {
        let meta = match container {
            VfsUri::Archive { .. } => self.metadata(container, cancel.clone()).await?,
            _ => self.source(container)?.metadata(container, cancel.clone()).await?,
        };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        container.hash(&mut h);
        meta.size.hash(&mut h);
        meta.modified.hash(&mut h);
        let name = container.path().file_name().unwrap_or_default();
        let ext: String = name
            .to_string_lossy()
            .rsplit('.')
            .next()
            .unwrap_or("bin")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(8)
            .collect();
        let ext = if ext.is_empty() { "bin" } else { ext.as_str() };
        let dest = self.scratch.join(format!("{:016x}.{ext}", h.finish()));
        if dest.exists() {
            touch(&dest);
            return Ok(dest);
        }
        let scratch_dir = self.scratch.clone();
        run_blocking(move || {
            use std::os::unix::fs::DirBuilderExt;
            if !scratch_dir.exists() {
                std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(&scratch_dir)
                    .map_err(|e| VfsError::from_io(e, &scratch_dir))?;
            }
            Ok(())
        })
        .await?;
        static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);
        let tmp = self.scratch.join(format!(
            "{:016x}.{}.{}.duskc-tmp",
            h.finish(),
            std::process::id(),
            NEXT_STAGE.fetch_add(1, Ordering::Relaxed)
        ));
        let mut reader = match container {
            VfsUri::Archive { .. } => self.open_read(container, cancel.clone()).await?,
            _ => self.source(container)?.open_read(container, cancel.clone()).await?,
        };
        let mut out = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .await
            .map_err(|e| VfsError::from_io(e, &tmp))?;
        let limit = self.scratch_limit.load(Ordering::Relaxed);
        let copied: Result<(), VfsError> = async {
            use tokio::io::AsyncWriteExt as _;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = tokio::select! {
                    r = reader.read(&mut buf) => r.map_err(|e| scan::map_io(e, cancel))?,
                    _ = cancel.cancelled() => return Err(VfsError::Cancelled),
                };
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).await.map_err(|e| VfsError::from_io(e, &tmp))?;
            }
            out.flush().await.map_err(|e| VfsError::from_io(e, &tmp))
        }
        .await;
        drop(out);
        if let Err(e) = copied {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        std::fs::rename(&tmp, &dest).map_err(|e| VfsError::from_io(e, &dest))?;
        let scratch = self.scratch.clone();
        let keep = dest.clone();
        tokio::task::spawn_blocking(move || prune(&scratch, limit, &keep));
        Ok(dest)
    }

    /// The mounted archive for `uri`, indexing it first if needed.
    async fn mount(&self, uri: &VfsUri, cancel: &CancellationToken) -> Result<Arc<Mount>, VfsError> {
        let VfsUri::Archive { container, format, .. } = uri else { return Err(VfsError::Unsupported) };
        let format = *format;
        if cancel.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        if let VfsUri::Local { path } = &**container {
            let p = path.to_std_path().to_path_buf();
            let dataless = run_blocking(move || {
                let md = std::fs::metadata(&p).map_err(|e| VfsError::from_io(e, &p))?;
                Ok(std::os::macos::fs::MetadataExt::st_flags(&md) & 0x4000_0000 != 0)
            })
            .await?;
            if dataless {
                return Err(VfsError::Other(
                    "This archive is in iCloud and not downloaded. Dusk Commander doesn't download files on its own."
                        .into(),
                ));
            }
        }
        let slot = self.slot(container);
        let mut guard = tokio::select! {
            g = slot.lock() => g,
            _ = cancel.cancelled() => return Err(VfsError::Cancelled),
        };
        let path = self.container_file(container, cancel).await?;
        let p = path.clone();
        let stamp = run_blocking(move || {
            let md = std::fs::metadata(&p).map_err(|e| VfsError::from_io(e, &p))?;
            if md.is_dir() {
                return Err(VfsError::NotADirectory);
            }
            Ok((md.len(), md.modified().ok()))
        })
        .await?;
        if let Some(m) = &*guard
            && m.stamp == stamp
            && m.path == path
        {
            return Ok(m.clone());
        }
        let counter = Arc::new(AtomicU64::new(0));
        let entries = matches!(format, ArchiveFormat::Zip | ArchiveFormat::SevenZ);
        // Zip progress counts entries; the total is unknown until the central directory is
        // read, so it starts at 0.
        self.progress
            .lock()
            .unwrap()
            .insert((**container).clone(), (counter.clone(), if entries { 0 } else { stamp.0 }, entries));
        let started = std::time::Instant::now();
        let password = self.passwords.lock().unwrap().get(&**container).cloned();
        let (p, c, k, pw) = (path.clone(), cancel.clone(), counter.clone(), password.clone());
        let scanned = run_blocking(move || scan::scan(&p, format, pw.as_ref(), &k, &c)).await;
        self.progress.lock().unwrap().remove(&**container);
        if matches!(scanned, Err(VfsError::WrongPassword { .. })) {
            self.passwords.lock().unwrap().remove(&**container);
        }
        let scanned = scanned.map_err(|e| e.for_archive(container))?;
        tracing::info!(
            target: "duskc::perf",
            ms = started.elapsed().as_millis() as u64,
            entries = scanned.index.len(),
            bytes = stamp.0,
            "archive indexed"
        );
        let mount = Arc::new(Mount {
            path,
            format,
            stamp,
            index: scanned.index,
            zips: Mutex::new(scanned.zip.into_iter().collect()),
            sevenz: scanned.sevenz,
            password,
        });
        *guard = Some(mount.clone());
        Ok(mount)
    }

    /// Streams the bytes of the file at `path` inside `mount`.
    fn stream(mount: Arc<Mount>, path: &VfsPath, cancel: CancellationToken) -> Result<ChunkReader, VfsError> {
        let (key, node) = mount.index.resolve(path).ok_or(VfsError::NotFound)?;
        match node.meta.kind {
            EntryKind::Dir => return Err(VfsError::IsADirectory),
            EntryKind::File => {}
            _ => return Err(VfsError::Unsupported),
        }
        let (loc, size) = (node.loc, node.meta.size.unwrap_or(0));
        let _ = key;
        let (tx, rx) = mpsc::channel::<io::Result<Bytes>>(4);
        tokio::task::spawn_blocking(move || {
            let mut zip = match (mount.format, loc) {
                (ArchiveFormat::Zip, Locator::Zip(_)) => {
                    let pooled = mount.zips.lock().unwrap().pop();
                    match pooled {
                        Some(z) => Some(z),
                        None => match File::open(&mount.path)
                            .map_err(|e| e.to_string())
                            .and_then(|f| zip::ZipArchive::new(f).map_err(|e| e.to_string()))
                        {
                            Ok(z) => Some(z),
                            Err(e) => {
                                let _ = tx.blocking_send(Err(io::Error::other(e)));
                                return;
                            }
                        },
                    }
                }
                _ => None,
            };
            let mut sink = |chunk: &[u8]| tx.blocking_send(Ok(Bytes::copy_from_slice(chunk))).is_ok();
            let readers =
                scan::Readers { zip: zip.as_mut(), sevenz: mount.sevenz.as_ref(), password: mount.password.as_ref() };
            let result = scan::read_entry(&mount.path, mount.format, loc, size, readers, &cancel, &mut sink);
            if let Some(z) = zip {
                mount.zips.lock().unwrap().push(z);
            }
            if let Err(e) = result
                && !matches!(e, VfsError::Cancelled)
            {
                let _ = tx.blocking_send(Err(io::Error::other(e.to_string())));
            }
        });
        Ok(ChunkReader { rx, current: Bytes::new() })
    }
}

/// Bumps a scratch file's time so pruning keeps recently used copies.
fn touch(path: &Path) {
    if let Ok(f) = File::options().append(true).open(path) {
        let _ = f.set_modified(SystemTime::now());
    }
}

/// Deletes the oldest scratch copies until the folder fits in `limit` bytes.
fn prune(dir: &Path, limit: u64, keep: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let md = e.metadata().ok()?;
            md.is_file().then(|| (md.modified().unwrap_or(SystemTime::UNIX_EPOCH), md.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, path) in files {
        if total <= limit {
            break;
        }
        if path != keep && std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

/// An `AsyncRead` over chunks sent from a blocking reader thread.
pub(crate) struct ChunkReader {
    rx: mpsc::Receiver<io::Result<Bytes>>,
    current: Bytes,
}

impl AsyncRead for ChunkReader {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        while self.current.is_empty() {
            match self.rx.poll_recv(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Ready(Some(Err(e))) => return Poll::Ready(Err(e)),
                Poll::Ready(Some(Ok(b))) => self.current = b,
            }
        }
        let n = buf.remaining().min(self.current.len());
        let chunk = self.current.split_to(n);
        buf.put_slice(&chunk);
        Poll::Ready(Ok(()))
    }
}

fn root_meta() -> EntryMeta {
    EntryMeta {
        kind: EntryKind::Dir,
        size: None,
        modified: None,
        created: None,
        permissions: None,
        hidden: false,
        dataless: false,
    }
}

#[async_trait::async_trait]
impl FileSystem for ArchiveFs {
    fn capabilities(&self, uri: &VfsUri) -> VfsCapabilities {
        let format = match uri {
            VfsUri::Archive { format, .. } => *format,
            _ => ArchiveFormat::Zip,
        };
        VfsCapabilities {
            // Reading one file of a solid 7z block decodes the block up to it.
            seekable_read: !format.is_sequential() && format != ArchiveFormat::SevenZ,
            atomic_rename: false,
            case_sensitive: true,
            symlinks: true,
            posix_permissions: true,
            supports_trash: false,
            mtime_precision: match format {
                ArchiveFormat::Zip => Duration::from_secs(2),
                ArchiveFormat::SevenZ => Duration::from_micros(1),
                _ => Duration::from_secs(1),
            },
        }
    }

    async fn metadata(&self, uri: &VfsUri, cancel: CancellationToken) -> Result<EntryMeta, VfsError> {
        let mount = self.mount(uri, &cancel).await?;
        if uri.path().is_root() {
            return Ok(root_meta());
        }
        mount.index.get(uri.path()).map(|n| n.meta.clone()).ok_or(VfsError::NotFound)
    }

    async fn read_dir(&self, uri: &VfsUri, tx: DirBatchSender, cancel: CancellationToken) -> Result<(), VfsError> {
        let mount = self.mount(uri, &cancel).await?;
        let path = match mount.index.resolve(uri.path()) {
            Some((key, n)) if n.meta.kind == EntryKind::Dir => VfsPath::from_bytes(key),
            Some(_) => return Err(VfsError::NotADirectory),
            None => return Err(VfsError::NotFound),
        };
        let mut batch = Vec::with_capacity(256);
        for (name, node) in mount.index.children(&path).ok_or(VfsError::NotADirectory)? {
            batch.push(DirEntry { name, meta: node.meta.clone() });
            if batch.len() >= BATCH {
                if cancel.is_cancelled() {
                    return Err(VfsError::Cancelled);
                }
                if tx.send(std::mem::take(&mut batch)).await.is_err() {
                    return Err(VfsError::Cancelled);
                }
            }
        }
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
        let mount = self.mount(uri, &cancel).await?;
        Ok(Box::new(Self::stream(mount, uri.path(), cancel)?))
    }

    async fn read_range(&self, uri: &VfsUri, range: Range<u64>, cancel: CancellationToken) -> Result<Bytes, VfsError> {
        if !self.capabilities(uri).seekable_read {
            return Err(VfsError::Unsupported);
        }
        let mount = self.mount(uri, &cancel).await?;
        let mut reader = Self::stream(mount, uri.path(), cancel.clone())?;
        let io = |e: io::Error| VfsError::Other(e.to_string().into());
        tokio::io::copy(&mut (&mut reader).take(range.start), &mut tokio::io::sink()).await.map_err(io)?;
        let len = range.end.saturating_sub(range.start);
        let mut buf = Vec::with_capacity(len.min(16 << 20) as usize);
        reader.take(len).read_to_end(&mut buf).await.map_err(io)?;
        Ok(Bytes::from(buf))
    }
}
