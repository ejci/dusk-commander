//! Directory listings for file panes: streamed from a `FileSystem`, sorted and filtered on
//! the I/O runtime, and delivered to the UI as immutable snapshots (SPEC §2.1, §4.3).

use std::cmp::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use dusk_vfs::{
    CancellationToken, DirEntry, EntryKind, EntryMeta, FileSystem, PermissionHint, VfsError, VfsPath, VfsUri,
};
use tokio::sync::mpsc;

use crate::IoRuntime;
use crate::sort::natural_cmp;

/// One directory entry plus values prepared once for display and sorting.
#[derive(Debug)]
pub struct Row {
    pub name: VfsPath,
    /// Lossy display name. Never used to build paths.
    pub display: Arc<str>,
    pub meta: EntryMeta,
    /// Content search results: where the query matched in this file (`name` is then a path
    /// relative to the search root).
    pub hits: Option<Arc<Hits>>,
    /// The `..` row a pane shows above a folder's items. It is not an item: it is never
    /// selected or acted on, only opened (to go to the parent).
    pub is_parent_link: bool,
    sort_key: Box<str>,
}

impl Row {
    /// The same row with another size: Folder Sizes (M7) give folders their total, so that
    /// sorting by size ranks them.
    pub fn with_size(&self, size: u64) -> Row {
        Row {
            name: self.name.clone(),
            display: self.display.clone(),
            meta: EntryMeta { size: Some(size), ..self.meta.clone() },
            hits: self.hits.clone(),
            is_parent_link: self.is_parent_link,
            sort_key: self.sort_key.clone(),
        }
    }
}

/// Matches of a content search in one file.
#[derive(Debug)]
pub struct Hits {
    /// Matching lines.
    pub count: u64,
    /// The first matching line: 1-based number and text (trimmed, at most 200 characters).
    pub line: u64,
    pub text: Arc<str>,
    /// When the walker found this file, for measuring how fast hits reach the screen.
    pub found: Instant,
}

impl Row {
    pub fn new(entry: DirEntry) -> Self {
        let display: Arc<str> = entry.name.to_string_lossy().into();
        let sort_key = display.to_lowercase().into_boxed_str();
        Self { name: entry.name, display, meta: entry.meta, hits: None, is_parent_link: false, sort_key }
    }

    /// The `..` row (see `is_parent_link`).
    pub fn parent_link() -> Self {
        let meta = EntryMeta {
            kind: EntryKind::Dir,
            size: None,
            modified: None,
            created: None,
            permissions: None,
            hidden: false,
            dataless: false,
        };
        Self {
            name: VfsPath::from_bytes(".."),
            display: "..".into(),
            meta,
            hits: None,
            is_parent_link: true,
            sort_key: "".into(),
        }
    }

    pub fn with_hits(entry: DirEntry, hits: Hits) -> Self {
        Self { hits: Some(Arc::new(hits)), ..Self::new(entry) }
    }

    pub fn is_dir_like(&self) -> bool {
        self.meta.is_dir_like()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortColumn {
    Name,
    Size,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListingOptions {
    pub sort: SortColumn,
    pub ascending: bool,
    pub show_hidden: bool,
}

impl Default for ListingOptions {
    fn default() -> Self {
        Self { sort: SortColumn::Name, ascending: true, show_hidden: false }
    }
}

pub type Rows = Arc<Vec<Arc<Row>>>;

/// What a pane shows: the filtered, sorted rows, and where the cursor should land.
#[derive(Debug, Clone)]
pub struct View {
    pub rows: Rows,
    pub focus_index: Option<usize>,
}

/// Filters and sorts. Folders always come first; ties fall back to the name.
pub fn build_view(raw: &[Arc<Row>], opts: ListingOptions, focus: Option<&VfsPath>) -> View {
    let mut rows: Vec<Arc<Row>> = raw.iter().filter(|r| opts.show_hidden || !r.meta.hidden).cloned().collect();
    rows.sort_unstable_by(|a, b| compare(a, b, opts));
    let focus_index = focus.and_then(|f| rows.iter().position(|r| &r.name == f));
    View { rows: Arc::new(rows), focus_index }
}

fn compare(a: &Row, b: &Row, opts: ListingOptions) -> Ordering {
    let dirs = b.is_dir_like().cmp(&a.is_dir_like());
    if dirs != Ordering::Equal {
        return dirs;
    }
    let by_name = || natural_cmp(&a.sort_key, &b.sort_key).then_with(|| a.name.cmp(&b.name));
    let primary = match opts.sort {
        SortColumn::Name => by_name(),
        SortColumn::Size => a.meta.size.unwrap_or(0).cmp(&b.meta.size.unwrap_or(0)).then_with(by_name),
        SortColumn::Modified => {
            let t = |m: &EntryMeta| m.modified.unwrap_or(SystemTime::UNIX_EPOCH);
            t(&a.meta).cmp(&t(&b.meta)).then_with(by_name)
        }
    };
    if opts.ascending { primary } else { primary.reverse() }
}

/// A listing failure, ready for an inline pane banner (SPEC §2.8).
#[derive(Debug, Clone)]
pub struct ListingError {
    pub message: String,
    pub needs_full_disk_access: bool,
    /// An encrypted archive is waiting for its password (SPEC §2.3).
    pub password: Option<PasswordNeed>,
}

/// Which archive needs a password, and whether the last one tried was wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordNeed {
    pub archive: VfsUri,
    pub wrong: bool,
}

impl From<&VfsError> for ListingError {
    fn from(e: &VfsError) -> Self {
        let needs_full_disk_access =
            matches!(e, VfsError::PermissionDenied { hint: Some(PermissionHint::FullDiskAccess) });
        let message = match e {
            VfsError::NotFound => "This folder no longer exists.".into(),
            VfsError::PermissionDenied { .. } if needs_full_disk_access => {
                "macOS is hiding this folder from Dusk Commander. Protected folders need Full Disk Access.".into()
            }
            VfsError::PermissionDenied { .. } => "You don't have permission to see the contents of this folder.".into(),
            VfsError::NotADirectory => "This is a file, not a folder.".into(),
            VfsError::PasswordRequired { .. } => "This archive is encrypted.".into(),
            VfsError::WrongPassword { .. } => "That password didn't open the archive.".into(),
            other => format!("Couldn't read this folder: {other}"),
        };
        let password = e.password_archive().map(|archive| PasswordNeed {
            archive: archive.clone(),
            wrong: matches!(e, VfsError::WrongPassword { .. }),
        });
        Self { message, needs_full_disk_access, password }
    }
}

#[derive(Debug)]
pub enum ListingEvent {
    /// A new view to show. `raw` is every entry so far (unfiltered, unsorted) for later re-sorts.
    Snapshot {
        raw: Rows,
        view: View,
        complete: bool,
    },
    Failed(ListingError),
}

/// How often partial snapshots are sent while a large folder is still being read.
const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(150);

/// Starts listing `uri` on the I/O runtime. Events arrive on the returned receiver, which can
/// be awaited from any executor. Cancelling `cancel` (or dropping the receiver) stops the work.
pub fn start_listing(
    fs: Arc<dyn FileSystem>,
    uri: VfsUri,
    opts: ListingOptions,
    focus: Option<VfsPath>,
    cancel: CancellationToken,
) -> mpsc::UnboundedReceiver<ListingEvent> {
    let (events, rx) = mpsc::unbounded_channel();
    IoRuntime::spawn(async move {
        let (tx, mut batches) = mpsc::channel::<Vec<DirEntry>>(8);
        let reader = {
            let cancel = cancel.clone();
            let uri = uri.clone();
            tokio::spawn(async move { fs.read_dir(&uri, tx, cancel).await })
        };

        let mut raw: Vec<Arc<Row>> = Vec::new();
        let mut last_sent: Option<Instant> = None;
        while let Some(batch) = batches.recv().await {
            if cancel.is_cancelled() {
                return;
            }
            raw.extend(batch.into_iter().map(|e| Arc::new(Row::new(e))));
            let due = last_sent.is_none_or(|t| t.elapsed() >= SNAPSHOT_INTERVAL);
            if due {
                last_sent = Some(Instant::now());
                if !send_snapshot(&events, &raw, opts, focus.clone(), false).await {
                    cancel.cancel();
                    return;
                }
            }
        }

        match reader.await {
            Ok(Ok(())) => {
                let _ = send_snapshot(&events, &raw, opts, focus, true).await;
            }
            Ok(Err(VfsError::Cancelled)) => {}
            Ok(Err(e)) => {
                let _ = events.send(ListingEvent::Failed(ListingError::from(&e)));
            }
            Err(join) => {
                let _ = events.send(ListingEvent::Failed(ListingError {
                    message: format!("Listing stopped unexpectedly: {join}"),
                    needs_full_disk_access: false,
                    password: None,
                }));
            }
        }
    });
    rx
}

async fn send_snapshot(
    events: &mpsc::UnboundedSender<ListingEvent>,
    raw: &[Arc<Row>],
    opts: ListingOptions,
    focus: Option<VfsPath>,
    complete: bool,
) -> bool {
    let raw: Rows = Arc::new(raw.to_vec());
    let for_sort = raw.clone();
    let Ok(view) = IoRuntime::spawn_blocking(move || build_view(&for_sort, opts, focus.as_ref())).await else {
        return false;
    };
    events.send(ListingEvent::Snapshot { raw, view, complete }).is_ok()
}

/// Re-sorts or re-filters an existing listing off the UI thread.
pub async fn rebuild_view(raw: Rows, opts: ListingOptions, focus: Option<VfsPath>) -> Option<View> {
    let (tx, mut rx) = mpsc::channel(1);
    IoRuntime::spawn_blocking(move || {
        let _ = tx.blocking_send(build_view(&raw, opts, focus.as_ref()));
    });
    rx.recv().await
}

/// Quick Select (SPEC §2.1): the rows whose name matches `query` (fuzzy, smart case, via
/// `nucleo`), in their current order, plus the index of the best match. CPU work: run it on
/// the I/O runtime.
pub fn filter_rows(rows: &[Arc<Row>], query: &str) -> (Rows, Option<usize>) {
    use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
    use nucleo_matcher::{Config, Matcher, Utf32Str};

    if query.is_empty() {
        return (Arc::new(rows.to_vec()), None);
    }
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let mut buf = Vec::new();
    let mut out = Vec::new();
    let mut best: Option<(u32, usize)> = None;
    for row in rows {
        if let Some(score) = pattern.score(Utf32Str::new(&row.display, &mut buf), &mut matcher) {
            // Ties go to the earlier row.
            if best.is_none_or(|(s, _)| score > s) {
                best = Some((score, out.len()));
            }
            out.push(row.clone());
        }
    }
    (Arc::new(out), best.map(|(_, i)| i))
}

/// [`filter_rows`] on the I/O runtime.
pub async fn filter_view(rows: Rows, query: String) -> Option<(Rows, Option<usize>)> {
    IoRuntime::spawn_blocking(move || filter_rows(&rows, &query)).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dusk_vfs::{EntryKind, LocalFs};

    #[test]
    fn quick_select_keeps_order_and_finds_the_best_match() {
        let raw = vec![
            row("Cargo.lock", EntryKind::File, 1, false),
            row("Cargo.toml", EntryKind::File, 1, false),
            row("crates", EntryKind::Dir, 0, false),
            row("README.md", EntryKind::File, 1, false),
        ];
        let (rows, best) = filter_rows(&raw, "ctoml");
        let names: Vec<&str> = rows.iter().map(|r| &*r.display).collect();
        assert_eq!(names, vec!["Cargo.toml"]);
        assert_eq!(best, Some(0));
        let (rows, best) = filter_rows(&raw, "cr");
        assert!(rows.iter().any(|r| &*r.display == "crates"));
        assert_eq!(rows[best.unwrap()].display.as_ref(), "crates");
        let (rows, _) = filter_rows(&raw, "README");
        assert_eq!(rows.len(), 1);
        let (rows, best) = filter_rows(&raw, "");
        assert_eq!((rows.len(), best), (4, None));
    }

    fn row(name: &str, kind: EntryKind, size: u64, hidden: bool) -> Arc<Row> {
        Arc::new(Row::new(DirEntry {
            name: VfsPath::from_bytes(name),
            meta: EntryMeta {
                kind,
                size: Some(size),
                modified: None,
                created: None,
                permissions: None,
                hidden,
                dataless: false,
            },
        }))
    }

    fn names(v: &View) -> Vec<&str> {
        v.rows.iter().map(|r| &*r.display).collect()
    }

    #[test]
    fn folders_first_natural_order_hidden_filtered() {
        let raw = vec![
            row("b10.txt", EntryKind::File, 1, false),
            row("b2.txt", EntryKind::File, 5, false),
            row("Zeta", EntryKind::Dir, 0, false),
            row("alpha", EntryKind::Dir, 0, false),
            row(".git", EntryKind::Dir, 0, true),
        ];
        let v = build_view(&raw, ListingOptions::default(), None);
        assert_eq!(names(&v), vec!["alpha", "Zeta", "b2.txt", "b10.txt"]);

        let opts = ListingOptions { sort: SortColumn::Size, ascending: false, show_hidden: true };
        let v = build_view(&raw, opts, Some(&VfsPath::from_bytes("b10.txt")));
        assert_eq!(names(&v), vec!["Zeta", "alpha", ".git", "b2.txt", "b10.txt"]);
        assert_eq!(v.focus_index, Some(4));
    }

    #[test]
    fn streams_a_large_folder_to_completion() {
        IoRuntime::init();
        let dir = tempfile::tempdir().unwrap();
        for i in 0..3000 {
            std::fs::write(dir.path().join(format!("f{i}")), b"").unwrap();
        }
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut rx = start_listing(
                Arc::new(LocalFs),
                VfsUri::local(dir.path()),
                ListingOptions::default(),
                Some(VfsPath::from_bytes("f42")),
                CancellationToken::new(),
            );
            let mut last = None;
            while let Some(ev) = rx.recv().await {
                match ev {
                    ListingEvent::Snapshot { view, complete: true, .. } => {
                        last = Some(view);
                        break;
                    }
                    ListingEvent::Snapshot { .. } => {}
                    ListingEvent::Failed(e) => panic!("{}", e.message),
                }
            }
            let view = last.expect("no complete snapshot");
            assert_eq!(view.rows.len(), 3000);
            assert_eq!(&*view.rows[0].display, "f0");
            assert_eq!(&*view.rows[2].display, "f2");
            assert_eq!(view.focus_index, Some(42));
        });
    }
}
