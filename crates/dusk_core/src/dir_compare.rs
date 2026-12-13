//! Directory Compare (SPEC §2.2, M7, `Cmd+K C`): two folder trees on any pair of file systems,
//! matched by name and compared item by item.
//!
//! * Names match across Unicode normalization forms (macOS keeps NFD, Linux servers and
//!   archives usually NFC), and case-insensitively when either side is.
//! * The default compares size and modification time, with a tolerance for file systems that
//!   keep coarse times (FAT: 2 s, SFTP: whole seconds). Equal sizes with times inside the
//!   tolerance are the same; otherwise the newer side is named.
//! * Content mode ([`compare_contents`]) hashes files of equal size, after showing how much it
//!   will read ([`content_cost`]).
//! * iCloud placeholders are compared by metadata only; content mode never downloads them.
//! * Symlinks are compared by where they point, never followed.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use dusk_vfs::{CancellationToken, EntryKind, EntryMeta, FileSystem, VfsError, VfsPath, VfsUri};
use tokio::sync::mpsc;
use unicode_normalization::UnicodeNormalization as _;

use crate::IoRuntime;
use crate::compare::{self, Side};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Same,
    LeftNewer,
    RightNewer,
    /// Differs, and neither side is newer (equal times, different size or content).
    Different,
    OnlyLeft,
    OnlyRight,
    /// A file on one side, a folder on the other.
    KindMismatch,
    /// A folder on both sides; `true` if anything inside differs.
    Folder(bool),
    /// Couldn't be compared (unreadable, or content mode on an iCloud placeholder).
    Unknown,
}

impl Status {
    pub fn differs(self) -> bool {
        !matches!(self, Status::Same | Status::Folder(false))
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    /// Path from the compared folders, for display (`src/main.rs`).
    pub path: String,
    pub depth: usize,
    pub left: Option<(VfsUri, EntryMeta)>,
    pub right: Option<(VfsUri, EntryMeta)>,
    pub status: Status,
    /// Matched, but the two names aren't the same bytes (normalization or case): syncing would
    /// leave both names on a case-sensitive server, so the item isn't synced.
    pub names_differ: bool,
    /// Why it's `Unknown`.
    pub note: Option<String>,
}

impl Item {
    pub fn is_dir(&self) -> bool {
        self.left.iter().chain(&self.right).all(|(_, m)| m.kind == EntryKind::Dir)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub tolerance: Duration,
    pub include_hidden: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { tolerance: Duration::from_secs(2), include_hidden: true }
    }
}

/// Both trees, folder by folder: each folder's items (folders first, then by name) right
/// after it. A folder on only one side is one item; its contents aren't listed.
pub async fn compare_dirs(
    left: Side,
    right: Side,
    options: Options,
    progress: Arc<AtomicU64>,
    cancel: CancellationToken,
) -> Result<Vec<Item>, VfsError> {
    let fold = !left.fs.capabilities(&left.uri).case_sensitive || !right.fs.capabilities(&right.uri).case_sensitive;
    let mut out = Vec::new();
    walk(&left, &right, left.uri.clone(), right.uri.clone(), "", 0, fold, options, &progress, &cancel, &mut out)
        .await?;
    Ok(out)
}

/// Lists a folder; `Err` only for the top folders, deeper failures become `Unknown` items.
async fn list(
    fs: &Arc<dyn FileSystem>,
    uri: &VfsUri,
    cancel: &CancellationToken,
) -> Result<Vec<(VfsPath, EntryMeta)>, VfsError> {
    let (tx, mut rx) = mpsc::channel(8);
    let (f, u, c) = (fs.clone(), uri.clone(), cancel.clone());
    let task = IoRuntime::spawn(async move { f.read_dir(&u, tx, c).await });
    let mut out = Vec::new();
    while let Some(batch) = rx.recv().await {
        out.extend(batch.into_iter().map(|e| (e.name, e.meta)));
    }
    match task.await {
        Ok(Ok(())) => Ok(out),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(VfsError::Cancelled),
    }
}

/// A matched name: its key, and the item on each side.
type Pair = (String, Option<(VfsPath, EntryMeta)>, Option<(VfsPath, EntryMeta)>);

fn key(name: &VfsPath, fold: bool) -> String {
    let nfc: String = name.to_string_lossy().nfc().collect();
    if fold { nfc.to_lowercase() } else { nfc }
}

#[allow(clippy::too_many_arguments)]
fn walk<'a>(
    l: &'a Side,
    r: &'a Side,
    ldir: VfsUri,
    rdir: VfsUri,
    prefix: &'a str,
    depth: usize,
    fold: bool,
    options: Options,
    progress: &'a AtomicU64,
    cancel: &'a CancellationToken,
    out: &'a mut Vec<Item>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool, VfsError>> + Send + 'a>> {
    Box::pin(async move {
        if cancel.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        let (a, b) = tokio::join!(list(&l.fs, &ldir, cancel), list(&r.fs, &rdir, cancel));
        let (a, b) = match (a, b) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(VfsError::Cancelled), _) | (_, Err(VfsError::Cancelled)) => return Err(VfsError::Cancelled),
            (Err(e), _) | (_, Err(e)) if depth == 0 => return Err(e),
            (Err(e), _) | (_, Err(e)) => {
                // The caller's folder item becomes Unknown.
                return Err(VfsError::Other(e.to_string().into()));
            }
        };
        let visible =
            |(n, m): &(VfsPath, EntryMeta)| options.include_hidden || !(m.hidden || n.as_bytes().starts_with(b"."));
        let mut rights: HashMap<String, (VfsPath, EntryMeta)> =
            b.into_iter().filter(visible).map(|(n, m)| (key(&n, fold), (n, m))).collect();
        let mut pairs: Vec<Pair> = a
            .into_iter()
            .filter(visible)
            .map(|(n, m)| {
                let k = key(&n, fold);
                let other = rights.remove(&k);
                (k, Some((n, m)), other)
            })
            .collect();
        pairs.extend(rights.into_iter().map(|(k, v)| (k, None, Some(v))));
        let is_dir = |p: &Pair| p.1.iter().chain(&p.2).any(|(_, m)| m.kind == EntryKind::Dir);
        pairs.sort_by(|x, y| is_dir(y).cmp(&is_dir(x)).then_with(|| x.0.cmp(&y.0)));
        let mut any = false;
        for (_, left, right) in pairs {
            progress.fetch_add(1, Ordering::Relaxed);
            let name =
                left.as_ref().or(right.as_ref()).map(|(n, _)| n.to_string_lossy().into_owned()).unwrap_or_default();
            let path = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            let names_differ = matches!((&left, &right), (Some((a, _)), Some((b, _))) if a != b);
            let left = left.map(|(n, m)| (ldir.join(&n), m));
            let right = right.map(|(n, m)| (rdir.join(&n), m));
            let both_dirs = matches!((&left, &right), (Some((_, a)), Some((_, b))) if a.kind == EntryKind::Dir && b.kind == EntryKind::Dir);
            let at = out.len();
            let mut item =
                Item { path: path.clone(), depth, left, right, status: Status::Same, names_differ, note: None };
            if both_dirs {
                out.push(item);
                let (lu, ru) = (out[at].left.as_ref().unwrap().0.clone(), out[at].right.as_ref().unwrap().0.clone());
                let status = match walk(l, r, lu, ru, &path, depth + 1, fold, options, progress, cancel, out).await {
                    Ok(differs) => Status::Folder(differs),
                    Err(VfsError::Cancelled) => return Err(VfsError::Cancelled),
                    Err(e) => {
                        out[at].note = Some(e.to_string());
                        Status::Unknown
                    }
                };
                out[at].status = status;
                any |= status.differs();
                continue;
            }
            item.status =
                status(item.left.as_ref().map(|x| &x.1), item.right.as_ref().map(|x| &x.1), options.tolerance);
            any |= item.status.differs();
            out.push(item);
        }
        Ok(any)
    })
}

fn secs(t: Option<SystemTime>) -> Option<i64> {
    t.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64)
}

/// Size and modification time; symlinks by target.
pub fn status(left: Option<&EntryMeta>, right: Option<&EntryMeta>, tolerance: Duration) -> Status {
    let (a, b) = match (left, right) {
        (Some(a), Some(b)) => (a, b),
        (Some(_), None) => return Status::OnlyLeft,
        (None, Some(_)) => return Status::OnlyRight,
        (None, None) => return Status::Unknown,
    };
    match (&a.kind, &b.kind) {
        (EntryKind::Dir, EntryKind::Dir) => return Status::Folder(false),
        (EntryKind::Dir, _) | (_, EntryKind::Dir) => return Status::KindMismatch,
        (EntryKind::Symlink { target: x, .. }, EntryKind::Symlink { target: y, .. }) => {
            return if x == y { Status::Same } else { Status::Different };
        }
        (EntryKind::Symlink { .. }, _) | (_, EntryKind::Symlink { .. }) => return Status::KindMismatch,
        _ => {}
    }
    let newer = match (secs(a.modified), secs(b.modified)) {
        (Some(x), Some(y)) if (x - y).unsigned_abs() > tolerance.as_secs() => {
            Some(if x > y { Status::LeftNewer } else { Status::RightNewer })
        }
        _ => None,
    };
    if a.size == b.size { newer.unwrap_or(Status::Same) } else { newer.unwrap_or(Status::Different) }
}

/// Items content mode would hash: files of equal size on both sides, not in iCloud only.
fn hashable(item: &Item) -> bool {
    match (&item.left, &item.right) {
        (Some((_, a)), Some((_, b))) => {
            a.kind == EntryKind::File && b.kind == EntryKind::File && a.size == b.size && !a.dataless && !b.dataless
        }
        _ => false,
    }
}

/// Bytes content mode will read: (on this Mac, from other file systems — servers, archives).
pub fn content_cost(items: &[Item]) -> (u64, u64) {
    let mut cost = (0, 0);
    for item in items.iter().filter(|i| hashable(i)) {
        for (uri, meta) in item.left.iter().chain(&item.right) {
            let n = meta.size.unwrap_or(0);
            if uri.is_local() { cost.0 += n } else { cost.1 += n }
        }
    }
    cost
}

/// Re-checks files of equal size by content: identical bytes are `Same` whatever their times.
/// Folder statuses are recomputed. `progress` counts bytes read.
pub async fn compare_contents(
    left: Arc<dyn FileSystem>,
    right: Arc<dyn FileSystem>,
    mut items: Vec<Item>,
    progress: Arc<AtomicU64>,
    cancel: CancellationToken,
) -> Result<Vec<Item>, VfsError> {
    for item in items.iter_mut() {
        if cancel.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        let in_cloud = item.left.iter().chain(&item.right).any(|(_, m)| m.dataless && m.kind == EntryKind::File);
        if in_cloud && item.left.is_some() && item.right.is_some() {
            item.status = Status::Unknown;
            item.note = Some("in iCloud, not downloaded".into());
            continue;
        }
        if !hashable(item) {
            continue;
        }
        let (lu, lm) = item.left.clone().expect("hashable");
        let (ru, _) = item.right.clone().expect("hashable");
        let a = compare::hash(&Side { fs: left.clone(), uri: lu }, &cancel).await;
        let b = compare::hash(&Side { fs: right.clone(), uri: ru }, &cancel).await;
        progress.fetch_add(lm.size.unwrap_or(0) * 2, Ordering::Relaxed);
        item.status = match (a, b) {
            (Ok(a), Ok(b)) if a == b => Status::Same,
            (Ok(_), Ok(_)) => match item.status {
                Status::Same => Status::Different,
                s => s,
            },
            (Err(VfsError::Cancelled), _) | (_, Err(VfsError::Cancelled)) => return Err(VfsError::Cancelled),
            (Err(e), _) | (_, Err(e)) => {
                item.note = Some(e.to_string());
                Status::Unknown
            }
        };
    }
    refold(&mut items);
    Ok(items)
}

/// Recomputes folder statuses from their contents (items are in tree order).
fn refold(items: &mut [Item]) {
    for i in (0..items.len()).rev() {
        if let Status::Folder(_) = items[i].status {
            let depth = items[i].depth;
            let differs = items[i + 1..]
                .iter()
                .take_while(|c| c.depth > depth)
                .any(|c| c.depth == depth + 1 && c.status.differs());
            items[i].status = Status::Folder(differs);
        }
    }
}

/// One copy Directory Sync will make.
#[derive(Debug, Clone)]
pub struct SyncItem {
    /// `true`: left → right.
    pub to_right: bool,
    pub source: VfsUri,
    /// The folder it is copied into.
    pub dest_dir: VfsUri,
    /// Something is already there and will be replaced.
    pub replaces: bool,
}

/// Which way an item syncs by default: toward the side that is missing it or older.
pub fn default_direction(status: Status) -> Option<bool> {
    match status {
        Status::OnlyLeft | Status::LeftNewer => Some(true),
        Status::OnlyRight | Status::RightNewer => Some(false),
        _ => None,
    }
}

/// The copy for `item` in a direction, or why there is none.
pub fn sync_item(
    item: &Item,
    to_right: bool,
    left_root: &VfsUri,
    right_root: &VfsUri,
) -> Result<SyncItem, &'static str> {
    if item.names_differ {
        return Err("the names differ in case or Unicode form; rename one first");
    }
    if matches!(item.status, Status::Folder(_)) {
        return Err("folders on both sides sync item by item");
    }
    if item.status == Status::KindMismatch {
        return Err("a file on one side and a folder on the other");
    }
    let (from, to, to_root, from_root) = if to_right {
        (&item.left, &item.right, right_root, left_root)
    } else {
        (&item.right, &item.left, left_root, right_root)
    };
    let Some((source, _)) = from else { return Err("nothing to copy on that side") };
    // The destination folder mirrors the source's place under its root.
    let rel_parent = source.parent().and_then(|p| relative(&p, from_root));
    let dest_dir = match rel_parent {
        Some(rel) if rel.is_empty() => to_root.clone(),
        Some(rel) => rel.iter().fold(to_root.clone(), |u, part| u.join(part)),
        None => return Err("outside the compared folders"),
    };
    Ok(SyncItem { to_right, source: source.clone(), dest_dir, replaces: to.is_some() })
}

/// The path components of `uri` below `root`.
fn relative(uri: &VfsUri, root: &VfsUri) -> Option<Vec<VfsPath>> {
    let mut parts = Vec::new();
    let mut at = uri.clone();
    while &at != root {
        parts.push(at.path().file_name()?);
        at = at.parent()?;
    }
    parts.reverse();
    Some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn file(size: u64, secs: u64) -> EntryMeta {
        EntryMeta {
            kind: EntryKind::File,
            size: Some(size),
            modified: Some(UNIX_EPOCH + Duration::from_millis(secs * 1000 + 700)),
            created: None,
            permissions: None,
            hidden: false,
            dataless: false,
        }
    }

    #[test]
    fn statuses_and_tolerance() {
        let t = Duration::from_secs(2);
        assert_eq!(status(Some(&file(5, 100)), Some(&file(5, 101)), t), Status::Same, "inside the tolerance");
        assert_eq!(status(Some(&file(5, 100)), Some(&file(5, 110)), t), Status::RightNewer);
        assert_eq!(status(Some(&file(5, 110)), Some(&file(6, 100)), t), Status::LeftNewer);
        assert_eq!(status(Some(&file(5, 100)), Some(&file(6, 100)), t), Status::Different);
        assert_eq!(status(Some(&file(5, 100)), None, t), Status::OnlyLeft);
        let dir = EntryMeta { kind: EntryKind::Dir, ..file(0, 0) };
        assert_eq!(status(Some(&dir), Some(&file(1, 1)), t), Status::KindMismatch);
    }

    #[test]
    fn unicode_and_case_keys() {
        let nfd = VfsPath::from_bytes("Cafe\u{301}.txt".as_bytes());
        let nfc = VfsPath::from_bytes("Café.txt".as_bytes());
        assert_eq!(key(&nfd, false), key(&nfc, false));
        assert_ne!(key(&VfsPath::from_bytes("A"), false), key(&VfsPath::from_bytes("a"), false));
        assert_eq!(key(&VfsPath::from_bytes("A"), true), key(&VfsPath::from_bytes("a"), true));
    }
}
