//! `git-tree://` (SPEC §2.4): a commit's tree as a read-only file system. Folders are trees,
//! files are blobs read from the object database; nothing is checked out or written. Every
//! item shows the commit's time as its modification date.

use std::collections::HashMap;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use dusk_vfs::{
    CancellationToken, DirBatchSender, DirEntry, EntryKind, EntryMeta, FileSystem, VfsCapabilities, VfsError, VfsPath,
    VfsUri,
};
use gix::bstr::ByteSlice;
use tokio::io::AsyncRead;

const BATCH: usize = 500;

/// Cheap to clone: clones share the open repositories.
#[derive(Clone, Default)]
pub struct GitTreeFs(std::sync::Arc<Repos>);

#[derive(Default)]
struct Repos {
    repos: Mutex<HashMap<PathBuf, gix::ThreadSafeRepository>>,
}

impl GitTreeFs {
    pub fn new() -> Self {
        Self::default()
    }

    fn repo(&self, root: &Path) -> Result<gix::Repository, VfsError> {
        self.0.repo(root)
    }
}

impl Repos {
    fn repo(&self, root: &Path) -> Result<gix::Repository, VfsError> {
        let mut map = self.repos.lock().unwrap();
        if let Some(r) = map.get(root) {
            return Ok(r.to_thread_local());
        }
        let r = gix::open(root).map_err(|e| other(e.to_string()))?.into_sync();
        if map.len() > 16 {
            map.clear();
        }
        map.insert(root.to_path_buf(), r.clone());
        Ok(r.to_thread_local())
    }
}

fn other(text: String) -> VfsError {
    VfsError::Other(text.into())
}

/// What a `git-tree://` location names: the repository, the commit and the path inside it
/// (relative, empty for the root).
fn parts(uri: &VfsUri) -> Result<(PathBuf, String, PathBuf), VfsError> {
    let VfsUri::GitTree { repo, commit, path } = uri else { return Err(VfsError::Unsupported) };
    let rel = path.as_bytes().strip_prefix(b"/").unwrap_or(path.as_bytes());
    let rel = rel.strip_suffix(b"/").unwrap_or(rel);
    Ok((repo.to_std_path().to_path_buf(), commit.clone(), PathBuf::from(std::ffi::OsStr::from_bytes(rel))))
}

/// The commit's tree and author time.
fn commit_tree<'r>(r: &'r gix::Repository, commit: &str) -> Result<(gix::Tree<'r>, SystemTime), VfsError> {
    let id = gix::ObjectId::from_hex(commit.as_bytes()).map_err(|_| VfsError::NotFound)?;
    let c = r.find_commit(id).map_err(|_| VfsError::NotFound)?;
    let time = c.time().map(|t| t.seconds).unwrap_or(0);
    let at = UNIX_EPOCH + Duration::from_secs(time.max(0) as u64);
    Ok((c.tree().map_err(|e| other(e.to_string()))?, at))
}

fn meta_of(
    r: &gix::Repository,
    mode: gix::object::tree::EntryMode,
    id: gix::ObjectId,
    name: &[u8],
    at: SystemTime,
) -> EntryMeta {
    let hidden = name.first() == Some(&b'.');
    let (kind, size, permissions) = if mode.is_tree() {
        (EntryKind::Dir, None, Some(0o755))
    } else if mode.is_link() {
        let target = r.find_blob(id).map(|b| b.data.clone()).unwrap_or_default();
        (EntryKind::Symlink { target: VfsPath::from_bytes(target), target_is_dir: None }, None, Some(0o755))
    } else if mode.is_blob() {
        let size = r.find_header(id).map(|h| h.size()).ok();
        (EntryKind::File, size, Some(if mode.is_executable() { 0o755 } else { 0o644 }))
    } else {
        // A submodule: a commit of another repository, not stored here.
        (EntryKind::Other, None, None)
    };
    EntryMeta { kind, size, modified: Some(at), created: None, permissions, hidden, dataless: false }
}

/// The blob at a file location (with an optional size limit in bytes).
fn blob(fs: &GitTreeFs, uri: &VfsUri, limit: Option<u64>) -> Result<Vec<u8>, VfsError> {
    let (root, commit, rel) = parts(uri)?;
    let r = fs.repo(&root)?;
    let (tree, _) = commit_tree(&r, &commit)?;
    if rel.as_os_str().is_empty() {
        return Err(VfsError::IsADirectory);
    }
    let entry = tree.lookup_entry_by_path(&rel).map_err(|e| other(e.to_string()))?.ok_or(VfsError::NotFound)?;
    let mode = entry.mode();
    if mode.is_tree() {
        return Err(VfsError::IsADirectory);
    }
    if !mode.is_blob_or_symlink() {
        return Err(VfsError::Unsupported);
    }
    let id = entry.object_id();
    if let Some(max) = limit
        && r.find_header(id).is_ok_and(|h| h.size() > max)
    {
        return Err(other("object is too large to read in memory".to_string()));
    }
    Ok(r.find_blob(id).map_err(|e| other(e.to_string()))?.data.clone())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, VfsError> + Send + 'static) -> Result<T, VfsError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| other(e.to_string()))?
}

#[async_trait::async_trait]
impl FileSystem for GitTreeFs {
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

    async fn metadata(&self, uri: &VfsUri, _: CancellationToken) -> Result<EntryMeta, VfsError> {
        let (fs, uri) = (self.clone(), uri.clone());
        blocking(move || {
            let (root, commit, rel) = parts(&uri)?;
            let r = fs.repo(&root)?;
            let (tree, at) = commit_tree(&r, &commit)?;
            if rel.as_os_str().is_empty() {
                return Ok(meta_of(&r, gix::object::tree::EntryKind::Tree.into(), tree.id, b"", at));
            }
            let e = tree.lookup_entry_by_path(&rel).map_err(|e| other(e.to_string()))?.ok_or(VfsError::NotFound)?;
            let name = rel.file_name().map(|n| n.as_bytes().to_vec()).unwrap_or_default();
            Ok(meta_of(&r, e.mode(), e.object_id(), &name, at))
        })
        .await
    }

    async fn read_dir(&self, uri: &VfsUri, tx: DirBatchSender, cancel: CancellationToken) -> Result<(), VfsError> {
        let (fs, uri) = (self.clone(), uri.clone());
        blocking(move || {
            let (root, commit, rel) = parts(&uri)?;
            let r = fs.repo(&root)?;
            let (tree, at) = commit_tree(&r, &commit)?;
            let tree = if rel.as_os_str().is_empty() {
                tree
            } else {
                let e = tree.lookup_entry_by_path(&rel).map_err(|e| other(e.to_string()))?.ok_or(VfsError::NotFound)?;
                if !e.mode().is_tree() {
                    return Err(VfsError::NotADirectory);
                }
                r.find_tree(e.object_id()).map_err(|e| other(e.to_string()))?
            };
            let mut batch = Vec::new();
            for e in tree.iter() {
                if cancel.is_cancelled() {
                    return Err(VfsError::Cancelled);
                }
                let e = e.map_err(|e| other(e.to_string()))?;
                let name = e.filename().as_bytes().to_vec();
                let meta = meta_of(&r, e.mode(), e.object_id(), &name, at);
                batch.push(DirEntry { name: VfsPath::from_bytes(name), meta });
                if batch.len() >= BATCH && tx.blocking_send(std::mem::take(&mut batch)).is_err() {
                    return Err(VfsError::Cancelled);
                }
            }
            if !batch.is_empty() {
                let _ = tx.blocking_send(batch);
            }
            Ok(())
        })
        .await
    }

    async fn open_read(
        &self,
        uri: &VfsUri,
        _: CancellationToken,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, VfsError> {
        let (fs, uri) = (self.clone(), uri.clone());
        let data = blocking(move || blob(&fs, &uri, None)).await?;
        Ok(Box::new(std::io::Cursor::new(data)))
    }

    async fn read_range(&self, uri: &VfsUri, range: Range<u64>, _: CancellationToken) -> Result<Bytes, VfsError> {
        if range.start >= range.end {
            return Ok(Bytes::new());
        }
        let (fs, uri) = (self.clone(), uri.clone());
        let data = blocking(move || blob(&fs, &uri, Some(64 << 20))).await?;
        let end = usize::try_from(range.end).unwrap_or(usize::MAX).min(data.len());
        let start = usize::try_from(range.start).unwrap_or(usize::MAX).min(end);
        Ok(Bytes::copy_from_slice(&data[start..end]))
    }
}

/// Resolves a branch, tag or commit name (`main`, `v1.0`, `HEAD~2`, `3f2a1c9`) in the
/// repository at `root` to a full commit id, so a mounted tree never moves.
pub fn resolve(root: &Path, name: &str) -> Result<String, String> {
    let r = gix::open(root).map_err(|e| e.to_string())?;
    let id = r.rev_parse_single(name.as_bytes().as_bstr()).map_err(|e| e.to_string())?;
    let commit = id.object().map_err(|e| e.to_string())?.peel_to_commit().map_err(|e| e.to_string())?;
    Ok(commit.id.to_string())
}
