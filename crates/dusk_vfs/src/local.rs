use std::fs;
use std::io::SeekFrom;
use std::ops::Range;
use std::os::macos::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::Duration;

use bytes::Bytes;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt};
use tokio_util::sync::CancellationToken;

use crate::{DirBatchSender, DirEntry, EntryKind, EntryMeta, FileSystem, VfsCapabilities, VfsError, VfsPath, VfsUri};

const UF_HIDDEN: u32 = 0x0000_8000;
const SF_DATALESS: u32 = 0x4000_0000;

/// First batch is small so the first rows show up immediately; later batches are larger.
const FIRST_BATCH: usize = 256;
const BATCH: usize = 2048;

/// The local disk: readable, writable (`local_write.rs`) and watchable (`local_watch.rs`).
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalFs;

impl LocalFs {
    pub fn new() -> Self {
        Self
    }
}

/// The on-disk path of a local URI. Other URIs never reach `LocalFs` through `Vfs`; called
/// directly with one, operations fail with `Unsupported` instead of touching a local path.
pub(crate) fn local_path(uri: &VfsUri) -> Result<&Path, VfsError> {
    uri.local_path().ok_or(VfsError::Unsupported)
}

pub(crate) fn meta_from_std(name: &VfsPath, md: &fs::Metadata, path: &Path) -> EntryMeta {
    let ft = md.file_type();
    let kind = if ft.is_symlink() {
        let target = fs::read_link(path).map(VfsPath::from).unwrap_or_default();
        // Follows the link once to know whether it opens like a folder; broken links give `None`.
        let target_is_dir = fs::metadata(path).ok().map(|m| m.is_dir());
        EntryKind::Symlink { target, target_is_dir }
    } else if ft.is_dir() {
        EntryKind::Dir
    } else if ft.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    };
    let flags = md.st_flags();
    EntryMeta {
        size: ft.is_file().then_some(md.len()),
        modified: md.modified().ok(),
        created: md.created().ok(),
        permissions: Some(md.permissions().mode()),
        hidden: name.is_dot_hidden() || flags & UF_HIDDEN != 0,
        dataless: flags & SF_DATALESS != 0,
        kind,
    }
}

fn list_blocking(dir: &Path, tx: DirBatchSender, cancel: CancellationToken) -> Result<(), VfsError> {
    let rd = fs::read_dir(dir).map_err(|e| VfsError::from_io(e, dir))?;
    let mut batch = Vec::with_capacity(FIRST_BATCH);
    let mut limit = FIRST_BATCH;
    for item in rd {
        if cancel.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        let Ok(item) = item else { continue };
        let name = VfsPath::from(item.file_name());
        let path = item.path();
        // `DirEntry::metadata` is an lstat: symlinks are reported, not followed.
        let Ok(md) = item.metadata() else { continue };
        batch.push(DirEntry { meta: meta_from_std(&name, &md, &path), name });
        if batch.len() >= limit {
            let full = std::mem::replace(&mut batch, Vec::with_capacity(BATCH));
            limit = BATCH;
            if tx.blocking_send(full).is_err() {
                return Err(VfsError::Cancelled);
            }
        }
    }
    if !batch.is_empty() && tx.blocking_send(batch).is_err() {
        return Err(VfsError::Cancelled);
    }
    Ok(())
}

pub(crate) async fn run_blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, VfsError> + Send + 'static,
) -> Result<T, VfsError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| VfsError::Other(Box::new(e)))?
}

#[async_trait::async_trait]
impl FileSystem for LocalFs {
    fn capabilities(&self, uri: &VfsUri) -> VfsCapabilities {
        let volume = Volume::of(local_path(uri).unwrap_or(Path::new("/")));
        let fat = matches!(volume.fs_type.as_str(), "msdos" | "exfat");
        VfsCapabilities {
            seekable_read: true,
            atomic_rename: true,
            case_sensitive: volume.case_sensitive,
            symlinks: !fat,
            posix_permissions: !fat,
            supports_trash: !volume.is_network(),
            mtime_precision: match volume.fs_type.as_str() {
                "msdos" | "exfat" => Duration::from_secs(2),
                "hfs" | "smbfs" | "afpfs" | "webdav" => Duration::from_secs(1),
                _ => Duration::from_nanos(1),
            },
        }
    }

    fn instance_key(&self) -> &str {
        "local"
    }

    fn as_writable(&self) -> Option<&dyn crate::WritableFs> {
        Some(self)
    }

    fn as_watchable(&self) -> Option<&dyn crate::WatchableFs> {
        Some(self)
    }

    async fn metadata(&self, uri: &VfsUri, cancel: CancellationToken) -> Result<EntryMeta, VfsError> {
        if cancel.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        let path = local_path(uri)?.to_path_buf();
        run_blocking(move || {
            let md = fs::symlink_metadata(&path).map_err(|e| VfsError::from_io(e, &path))?;
            let name = VfsPath::from(path.as_path()).file_name().unwrap_or_default();
            Ok(meta_from_std(&name, &md, &path))
        })
        .await
    }

    async fn read_dir(&self, uri: &VfsUri, tx: DirBatchSender, cancel: CancellationToken) -> Result<(), VfsError> {
        let dir = local_path(uri)?.to_path_buf();
        run_blocking(move || list_blocking(&dir, tx, cancel)).await
    }

    async fn open_read(
        &self,
        uri: &VfsUri,
        cancel: CancellationToken,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, VfsError> {
        if cancel.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        let path = local_path(uri)?;
        let file = tokio::fs::File::open(path).await.map_err(|e| VfsError::from_io(e, path))?;
        Ok(Box::new(file))
    }

    async fn read_range(&self, uri: &VfsUri, range: Range<u64>, cancel: CancellationToken) -> Result<Bytes, VfsError> {
        let path = local_path(uri)?;
        let io = |e| VfsError::from_io(e, path);
        let mut file = tokio::fs::File::open(path).await.map_err(io)?;
        file.seek(SeekFrom::Start(range.start)).await.map_err(io)?;
        let len = range.end.saturating_sub(range.start);
        let mut buf = Vec::with_capacity(len.min(16 << 20) as usize);
        let mut limited = file.take(len);
        tokio::select! {
            r = limited.read_to_end(&mut buf) => { r.map_err(io)?; }
            _ = cancel.cancelled() => return Err(VfsError::Cancelled),
        }
        Ok(Bytes::from(buf))
    }
}

/// What `statfs` and `pathconf` say about the volume holding a path.
pub(crate) struct Volume {
    pub fs_type: String,
    pub case_sensitive: bool,
}

impl Volume {
    /// Looks at `path`, or its nearest existing ancestor (for paths about to be created).
    pub fn of(path: &Path) -> Self {
        use std::os::unix::ffi::OsStrExt as _;
        let mut probe = Some(path);
        while let Some(p) = probe {
            if let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) {
                // SAFETY: `c` is a valid NUL-terminated path and `buf` a valid out-pointer.
                let mut buf: libc::statfs = unsafe { std::mem::zeroed() };
                if unsafe { libc::statfs(c.as_ptr(), &mut buf) } == 0 {
                    // SAFETY: `f_fstypename` is a NUL-terminated C string inside `buf`.
                    let name = unsafe { std::ffi::CStr::from_ptr(buf.f_fstypename.as_ptr()) };
                    let case_sensitive = unsafe { libc::pathconf(c.as_ptr(), libc::_PC_CASE_SENSITIVE) } == 1;
                    return Self { fs_type: name.to_string_lossy().into_owned(), case_sensitive };
                }
            }
            probe = p.parent();
        }
        Self { fs_type: String::new(), case_sensitive: false }
    }

    /// Network volumes: no FSEvents delivery, and usually no Trash.
    pub fn is_network(&self) -> bool {
        matches!(self.fs_type.as_str(), "smbfs" | "nfs" | "afpfs" | "webdav" | "ftp")
    }
}
