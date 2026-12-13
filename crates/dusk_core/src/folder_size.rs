//! Folder Sizes (SPEC §2.2, M7): recursive sizes of folders, computed on the I/O runtime and
//! cancelled when the pane leaves the folder.
//!
//! On this Mac's disks the walk uses `lstat` directly (fast, and it knows devices and inodes):
//! hard-linked files count once, symlinks are not followed, and other mounted volumes are not
//! entered — except from `/`, whose firmlinks (`/Users`, `/Applications`, …) lead into the
//! Data volume; `/System/Volumes/Data` itself is then skipped, so nothing counts twice.
//! iCloud placeholders (`SF_DATALESS`) count with their full size but are never read or
//! downloaded; `cloud` says how many there were.
//! Elsewhere (SFTP, archives) the walk goes through the VFS listing, without those refinements.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use dusk_vfs::{CancellationToken, EntryKind, FileSystem, VfsError, VfsPath, VfsUri};
use tokio::sync::mpsc;

use crate::IoRuntime;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FolderSize {
    /// Sum of file sizes, as Finder's "Size".
    pub bytes: u64,
    /// Space taken on disk (blocks), when known.
    pub on_disk: Option<u64>,
    pub files: u64,
    pub folders: u64,
    /// Folders that couldn't be read (no permission, gone meanwhile).
    pub unreadable: u64,
    /// iCloud placeholders counted by size but not on disk.
    pub cloud: u64,
}

impl FolderSize {
    fn add(&mut self, other: &FolderSize) {
        self.bytes += other.bytes;
        self.on_disk = match (self.on_disk, other.on_disk) {
            (Some(a), Some(b)) => Some(a + b),
            _ => None,
        };
        self.files += other.files;
        self.folders += other.folders;
        self.unreadable += other.unreadable;
        self.cloud += other.cloud;
    }
}

const SF_DATALESS: u32 = 0x4000_0000;

/// The size of one folder. `progress` (bytes so far) is updated as the walk goes.
pub async fn folder_size(
    fs: Arc<dyn FileSystem>,
    dir: VfsUri,
    cancel: CancellationToken,
    progress: Option<Arc<AtomicU64>>,
) -> Result<FolderSize, VfsError> {
    if let Some(path) = dir.local_path() {
        let path = path.to_path_buf();
        return IoRuntime::spawn_blocking(move || local_size(&path, &cancel, progress.as_deref()))
            .await
            .unwrap_or(Err(VfsError::Cancelled));
    }
    vfs_size(fs, dir, cancel, progress).await
}

/// Sizes of several items in one folder, at most four at a time, each sent as it finishes.
/// Files are sent at once with their own size.
pub fn sizes_of(
    fs: Arc<dyn FileSystem>,
    dir: VfsUri,
    folders: Vec<VfsPath>,
    cancel: CancellationToken,
) -> mpsc::UnboundedReceiver<(VfsPath, Result<FolderSize, VfsError>)> {
    let (tx, rx) = mpsc::unbounded_channel();
    IoRuntime::spawn(async move {
        let limit = Arc::new(tokio::sync::Semaphore::new(4));
        let mut tasks = tokio::task::JoinSet::new();
        for name in folders {
            let Ok(permit) = limit.clone().acquire_owned().await else { break };
            if cancel.is_cancelled() {
                break;
            }
            let (fs, uri, cancel, tx) = (fs.clone(), dir.join(&name), cancel.clone(), tx.clone());
            tasks.spawn(async move {
                let result = folder_size(fs, uri, cancel, None).await;
                drop(permit);
                let _ = tx.send((name, result));
            });
        }
        while tasks.join_next().await.is_some() {}
    });
    rx
}

fn local_size(root: &Path, cancel: &CancellationToken, progress: Option<&AtomicU64>) -> Result<FolderSize, VfsError> {
    use std::os::darwin::fs::MetadataExt as _;
    let meta = std::fs::symlink_metadata(root).map_err(|e| VfsError::from_io(e, root))?;
    if !meta.is_dir() {
        return Ok(FolderSize {
            bytes: meta.len(),
            on_disk: Some(meta.st_blocks() * 512),
            files: 1,
            ..Default::default()
        });
    }
    let mut total = FolderSize { on_disk: Some(0), ..Default::default() };
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let from_root = root == Path::new("/");
    let mut stack: Vec<(PathBuf, u64)> = vec![(root.to_path_buf(), meta.st_dev())];
    let mut first = true;
    while let Some((dir, dev)) = stack.pop() {
        if cancel.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if first => return Err(VfsError::from_io(e, &dir)),
            Err(_) => {
                total.unreadable += 1;
                continue;
            }
        };
        first = false;
        for entry in entries.flatten() {
            let Ok(m) = entry.metadata() else { continue };
            if m.is_dir() {
                let path = entry.path();
                let crosses = m.st_dev() != dev;
                let firmlink = from_root && dir == Path::new("/");
                if (crosses && !firmlink) || (from_root && path == Path::new("/System/Volumes")) {
                    continue;
                }
                if !seen.insert((m.st_dev(), m.st_ino())) {
                    continue;
                }
                total.folders += 1;
                stack.push((path, m.st_dev()));
                continue;
            }
            if m.is_symlink() {
                continue;
            }
            if m.st_nlink() > 1 && !seen.insert((m.st_dev(), m.st_ino())) {
                continue;
            }
            total.files += 1;
            total.bytes += m.len();
            if m.st_flags() & SF_DATALESS != 0 {
                total.cloud += 1;
            } else if let Some(d) = &mut total.on_disk {
                *d += m.st_blocks() * 512;
            }
        }
        if let Some(p) = progress {
            p.store(total.bytes, Ordering::Relaxed);
        }
    }
    Ok(total)
}

async fn vfs_size(
    fs: Arc<dyn FileSystem>,
    root: VfsUri,
    cancel: CancellationToken,
    progress: Option<Arc<AtomicU64>>,
) -> Result<FolderSize, VfsError> {
    let mut total = FolderSize::default();
    let mut stack = vec![root];
    let mut first = true;
    while let Some(dir) = stack.pop() {
        if cancel.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        let (tx, mut rx) = mpsc::channel(8);
        let (f, uri, c) = (fs.clone(), dir.clone(), cancel.clone());
        let task = IoRuntime::spawn(async move { f.read_dir(&uri, tx, c).await });
        let mut sub = FolderSize::default();
        while let Some(batch) = rx.recv().await {
            for e in batch {
                match e.meta.kind {
                    EntryKind::Dir => {
                        sub.folders += 1;
                        stack.push(dir.join(&e.name));
                    }
                    EntryKind::Symlink { .. } => {}
                    _ => {
                        sub.files += 1;
                        sub.bytes += e.meta.size.unwrap_or(0);
                        sub.cloud += u64::from(e.meta.dataless);
                    }
                }
            }
        }
        match task.await {
            Ok(Ok(())) => total.add(&sub),
            Ok(Err(e)) if first => return Err(e),
            Ok(Err(VfsError::Cancelled)) | Err(_) => return Err(VfsError::Cancelled),
            Ok(Err(_)) => total.unreadable += 1,
        }
        first = false;
        if let Some(p) = &progress {
            p.store(total.bytes, Ordering::Relaxed);
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_files_once_and_skips_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/one"), vec![0u8; 1000]).unwrap();
        std::fs::write(root.join("a/b/two"), vec![0u8; 24]).unwrap();
        std::fs::hard_link(root.join("a/one"), root.join("a/b/one-again")).unwrap();
        std::os::unix::fs::symlink(root.join("a"), root.join("loop")).unwrap();
        let size = local_size(root, &CancellationToken::new(), None).unwrap();
        assert_eq!((size.bytes, size.files, size.folders, size.unreadable), (1024, 2, 2, 0));
        assert!(size.on_disk.unwrap() >= 1024);

        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(matches!(local_size(root, &cancel, None), Err(VfsError::Cancelled)));
        assert!(local_size(&root.join("missing"), &CancellationToken::new(), None).is_err());
    }

    #[test]
    fn walks_through_the_vfs_and_measures_several() {
        IoRuntime::init();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir_all(root.join("empty")).unwrap();
        std::fs::write(root.join("a/one"), vec![0u8; 1000]).unwrap();
        std::fs::write(root.join("a/b/two"), vec![0u8; 24]).unwrap();
        let fs: Arc<dyn FileSystem> = Arc::new(dusk_vfs::LocalFs);
        let uri = VfsUri::local(root);
        let rt = IoRuntime::handle();
        let size =
            rt.block_on(vfs_size(fs.clone(), uri.join(&VfsPath::from_bytes("a")), CancellationToken::new(), None));
        assert_eq!(size.map(|s| (s.bytes, s.files, s.folders)).unwrap(), (1024, 2, 1));
        let names = ["a", "empty", "gone"].map(VfsPath::from_bytes).to_vec();
        let mut rx = sizes_of(fs, uri, names, CancellationToken::new());
        let mut got = std::collections::HashMap::new();
        while let Some((name, r)) = rt.block_on(rx.recv()) {
            got.insert(name.to_string_lossy().into_owned(), r.ok().map(|s| s.bytes));
        }
        assert_eq!(got["a"], Some(1024));
        assert_eq!(got["empty"], Some(0));
        assert_eq!(got["gone"], None);
    }

    /// `DUSKC_SIZE_PATH=/some/dir cargo test -p dusk_core --lib folder_size -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn measure_a_real_folder() {
        let path = std::env::var_os("DUSKC_SIZE_PATH").expect("DUSKC_SIZE_PATH");
        let started = std::time::Instant::now();
        let size = local_size(Path::new(&path), &CancellationToken::new(), None).unwrap();
        println!("{size:?} in {:?}", started.elapsed());
    }
}
