//! Content search (SPEC §2.1, `Cmd+Shift+F`) and the file list behind `Cmd+P`.
//!
//! Both walk a local folder with `ignore` (respecting `.gitignore` and friends when asked) on
//! a parallel walker. Search results arrive as listing snapshots of matching files, so a
//! search tab is a file table: preview, `F5`, selection and Quick Select work on hits. The
//! first hit is sent at once; later ones are batched like large folder listings.
//! Files that are only in iCloud (dataless) are never read.

use std::os::macos::fs::MetadataExt as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use dusk_vfs::{CancellationToken, DirEntry, EntryKind, EntryMeta, VfsPath, VfsUri};
use grep_regex::RegexMatcherBuilder;
use grep_searcher::sinks::Lossy;
use grep_searcher::{BinaryDetection, SearcherBuilder};
use ignore::{WalkBuilder, WalkState};
use tokio::sync::mpsc;

use crate::IoRuntime;
use crate::listing::{self, Hits, ListingError, ListingEvent, ListingOptions, Row, Rows};

const SF_DATALESS: u32 = 0x4000_0000;
const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(150);
const MAX_TEXT: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    pub pattern: String,
    /// `pattern` is a regular expression; otherwise it is literal text.
    pub regex: bool,
    /// Match case exactly; otherwise "smart case" (case-insensitive unless the pattern has an
    /// uppercase letter).
    pub match_case: bool,
    pub include_hidden: bool,
    pub respect_ignore_files: bool,
    pub max_file_size: u64,
    /// Match file and folder names through the Spotlight index (SPEC M8) instead of reading
    /// contents. `regex`, `respect_ignore_files` and `max_file_size` don't apply.
    pub names: bool,
}

/// Most Spotlight results shown for one name search.
pub const NAME_LIMIT: usize = 5_000;
/// Most matching files kept for one content search.
pub const CONTENT_LIMIT: usize = 50_000;

/// A matching file, sent from the walker threads.
struct Found {
    rel: Vec<u8>,
    meta: EntryMeta,
    hits: Hits,
}

fn walker(root: &Path, include_hidden: bool, respect_ignore: bool, max_size: Option<u64>) -> WalkBuilder {
    let mut b = WalkBuilder::new(root);
    b.hidden(!include_hidden)
        .ignore(respect_ignore)
        .git_ignore(respect_ignore)
        .git_global(respect_ignore)
        .git_exclude(respect_ignore)
        .parents(respect_ignore)
        .require_git(false)
        .follow_links(false)
        .max_filesize(max_size)
        .threads(std::thread::available_parallelism().map_or(4, |n| n.get()).min(8));
    b
}

fn meta_of(md: &std::fs::Metadata, name: &[u8]) -> EntryMeta {
    EntryMeta {
        kind: EntryKind::File,
        size: Some(md.len()),
        modified: md.modified().ok(),
        created: md.created().ok(),
        permissions: Some(md.permissions().mode()),
        hidden: name.first() == Some(&b'.'),
        dataless: md.st_flags() & SF_DATALESS != 0,
    }
}

/// Searches the folder at `root` (a local URI). Events arrive like a folder listing; each
/// row's `name` is the file's path relative to `root`. Cancel to stop.
pub fn start_search(
    root: VfsUri,
    query: SearchQuery,
    opts: ListingOptions,
    cancel: CancellationToken,
) -> mpsc::UnboundedReceiver<ListingEvent> {
    let (tx, rx) = mpsc::unbounded_channel();
    if query.names {
        return start_name_search(root, query, opts, cancel);
    }
    let Some(path) = root.local_path().map(Path::to_path_buf) else {
        let _ = tx.send(ListingEvent::Failed(ListingError {
            message: "Content search works in folders on this Mac. Copy items out of the archive to search them."
                .into(),
            needs_full_disk_access: false,
            password: None,
        }));
        return rx;
    };
    let matcher = RegexMatcherBuilder::new()
        .fixed_strings(!query.regex)
        .case_smart(!query.match_case)
        .case_insensitive(false)
        .build(&query.pattern);
    let matcher = match matcher {
        Ok(m) => m,
        Err(e) => {
            let _ = tx.send(ListingEvent::Failed(ListingError {
                message: format!("The search pattern isn't valid: {e}"),
                needs_full_disk_access: false,
                password: None,
            }));
            return rx;
        }
    };
    let (found_tx, mut found_rx) = mpsc::channel::<Found>(4096);
    let searched = Arc::new(AtomicU64::new(0));
    let walk_cancel = cancel.child_token();
    {
        let (cancel, searched) = (walk_cancel.clone(), searched.clone());
        let root = path.clone();
        IoRuntime::spawn_blocking(move || {
            let walk = walker(&root, query.include_hidden, query.respect_ignore_files, Some(query.max_file_size));
            walk.build_parallel().run(|| {
                let mut searcher =
                    SearcherBuilder::new().line_number(true).binary_detection(BinaryDetection::quit(0)).build();
                let (matcher, found_tx, cancel, searched, root) =
                    (matcher.clone(), found_tx.clone(), cancel.clone(), searched.clone(), root.clone());
                Box::new(move |entry| {
                    if cancel.is_cancelled() {
                        return WalkState::Quit;
                    }
                    let Ok(entry) = entry else { return WalkState::Continue };
                    if !entry.file_type().is_some_and(|t| t.is_file()) {
                        return WalkState::Continue;
                    }
                    let Ok(md) = entry.metadata() else { return WalkState::Continue };
                    if md.st_flags() & SF_DATALESS != 0 {
                        return WalkState::Continue; // never download iCloud files to search them
                    }
                    searched.fetch_add(1, Ordering::Relaxed);
                    let mut count = 0u64;
                    let mut first: Option<(u64, String)> = None;
                    let result = searcher.search_path(
                        &matcher,
                        entry.path(),
                        Lossy(|line, text| {
                            count += 1;
                            if first.is_none() {
                                let t = text.trim();
                                let end = t.char_indices().nth(MAX_TEXT).map_or(t.len(), |(i, _)| i);
                                first = Some((line, t[..end].to_string()));
                            }
                            Ok(!cancel.is_cancelled())
                        }),
                    );
                    if result.is_ok()
                        && let Some((line, text)) = first
                    {
                        let rel = entry.path().strip_prefix(&root).unwrap_or(entry.path());
                        let rel = rel.as_os_str().as_bytes().to_vec();
                        let name = entry.file_name().as_bytes().to_vec();
                        let found = Found {
                            meta: meta_of(&md, &name),
                            rel,
                            hits: Hits { count, line, text: text.into(), found: Instant::now() },
                        };
                        if found_tx.blocking_send(found).is_err() {
                            return WalkState::Quit;
                        }
                    }
                    WalkState::Continue
                })
            });
        });
    }
    IoRuntime::spawn(async move {
        let mut raw: Vec<Arc<Row>> = Vec::new();
        let mut last_sent: Option<Instant> = None;
        let mut dirty = false;
        let send = |raw: &Vec<Arc<Row>>, complete: bool| {
            let rows: Rows = Arc::new(raw.clone());
            let view = listing::build_view(&rows, opts, None);
            ListingEvent::Snapshot { raw: rows, view, complete }
        };
        loop {
            let wait = match last_sent {
                Some(t) if dirty => SNAPSHOT_INTERVAL.saturating_sub(t.elapsed()),
                _ => Duration::from_secs(3600),
            };
            tokio::select! {
                _ = cancel.cancelled() => return,
                found = found_rx.recv() => match found {
                    Some(f) => {
                        let first = raw.is_empty();
                        let found_at = f.hits.found;
                        let entry = DirEntry { name: VfsPath::from_bytes(f.rel), meta: f.meta };
                        raw.push(Arc::new(Row::with_hits(entry, f.hits)));
                        dirty = true;
                        if raw.len() >= CONTENT_LIMIT {
                            walk_cancel.cancel();
                            break;
                        }
                        if first {
                            // The first hit goes out at once (SPEC §5, M4 exit).
                            if tx.send(send(&raw, false)).is_err() {
                                return;
                            }
                            tracing::info!(
                                target: "duskc::perf",
                                ms = crate::metrics::ms(found_at.elapsed()),
                                "search first hit sent"
                            );
                            last_sent = Some(Instant::now());
                            dirty = false;
                        }
                    }
                    None => break,
                },
                _ = tokio::time::sleep(wait) => {
                    if dirty {
                        if tx.send(send(&raw, false)).is_err() {
                            return;
                        }
                        last_sent = Some(Instant::now());
                        dirty = false;
                    }
                }
            }
        }
        tracing::info!(
            target: "duskc::perf",
            files = searched.load(Ordering::Relaxed),
            matches = raw.len(),
            "search complete"
        );
        let _ = tx.send(send(&raw, true));
    });
    rx
}

/// Spotlight name search: the whole result arrives as one snapshot (Spotlight answers in
/// well under a second from its index). Rows are named by their path relative to `root`.
fn start_name_search(
    root: VfsUri,
    query: SearchQuery,
    opts: ListingOptions,
    cancel: CancellationToken,
) -> mpsc::UnboundedReceiver<ListingEvent> {
    let (tx, rx) = mpsc::unbounded_channel();
    let Some(path) = root.local_path().map(Path::to_path_buf) else {
        let _ = tx.send(ListingEvent::Failed(ListingError {
            message: "Spotlight searches folders on this Mac.".into(),
            needs_full_disk_access: false,
            password: None,
        }));
        return rx;
    };
    IoRuntime::spawn_blocking(move || {
        let started = Instant::now();
        let spotlight_query = dusk_macos::spotlight::name_query(&query.pattern, query.match_case);
        let Some(found) = dusk_macos::spotlight::search(&path, &spotlight_query, NAME_LIMIT) else {
            let _ = tx.send(ListingEvent::Failed(ListingError {
                message: "Spotlight couldn't run this search. Is Spotlight turned off for this disk?".into(),
                needs_full_disk_access: false,
                password: None,
            }));
            return;
        };
        if cancel.is_cancelled() {
            return;
        }
        let rows = name_rows(&path, found, query.include_hidden);
        tracing::info!(target: "duskc::perf", ms = crate::metrics::ms(started.elapsed()), matches = rows.len(), "spotlight search");
        let rows: Rows = Arc::new(rows);
        let view = listing::build_view(&rows, opts, None);
        let _ = tx.send(ListingEvent::Snapshot { raw: rows, view, complete: true });
    });
    rx
}

/// Rows for Spotlight's paths: under `root` only, hidden ones (any dot component) only when
/// asked, items that no longer exist dropped.
fn name_rows(root: &Path, found: Vec<PathBuf>, include_hidden: bool) -> Vec<Arc<Row>> {
    found
        .into_iter()
        .filter_map(|p| {
            let rel = p.strip_prefix(root).ok()?.to_path_buf();
            if rel.as_os_str().is_empty() {
                return None;
            }
            if !include_hidden && rel.components().any(|c| c.as_os_str().as_bytes().first() == Some(&b'.')) {
                return None;
            }
            let md = std::fs::symlink_metadata(&p).ok()?;
            let name = p.file_name()?.as_bytes().to_vec();
            let mut meta = meta_of(&md, &name);
            if md.is_dir() {
                meta.kind = EntryKind::Dir;
                meta.size = None;
            } else if md.file_type().is_symlink() {
                let target = std::fs::read_link(&p).unwrap_or_default();
                meta.kind = EntryKind::Symlink {
                    target: VfsPath::from_bytes(target.as_os_str().as_bytes().to_vec()),
                    target_is_dir: std::fs::metadata(&p).ok().map(|m| m.is_dir()),
                };
            }
            let entry = DirEntry { name: VfsPath::from_bytes(rel.as_os_str().as_bytes().to_vec()), meta };
            Some(Arc::new(Row::new(entry)))
        })
        .collect()
}

/// Files under `root` for `Cmd+P`, as paths relative to it, in batches. Stops after `limit`
/// files or when cancelled.
pub fn walk_files(
    root: PathBuf,
    include_hidden: bool,
    respect_ignore: bool,
    limit: usize,
    cancel: CancellationToken,
) -> mpsc::Receiver<Vec<PathBuf>> {
    let (tx, rx) = mpsc::channel(8);
    IoRuntime::spawn_blocking(move || {
        let seen = Arc::new(AtomicU64::new(0));
        let walk = walker(&root, include_hidden, respect_ignore, None);
        walk.build_parallel().run(|| {
            let (tx, cancel, seen, root) = (tx.clone(), cancel.clone(), seen.clone(), root.clone());
            let mut batch = Vec::new();
            Box::new(move |entry| {
                let stop = cancel.is_cancelled() || seen.load(Ordering::Relaxed) >= limit as u64;
                if let Ok(entry) = entry.as_ref()
                    && !stop
                    && entry.file_type().is_some_and(|t| t.is_file())
                {
                    seen.fetch_add(1, Ordering::Relaxed);
                    batch.push(entry.path().strip_prefix(&root).unwrap_or(entry.path()).to_path_buf());
                }
                if (stop || batch.len() >= 512)
                    && !batch.is_empty()
                    && tx.blocking_send(std::mem::take(&mut batch)).is_err()
                {
                    return WalkState::Quit;
                }
                if stop { WalkState::Quit } else { WalkState::Continue }
            })
        });
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotlight_paths_become_rows() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src/.cache")).unwrap();
        std::fs::write(root.join("src/report.txt"), "x").unwrap();
        std::fs::write(root.join("src/.cache/report.bin"), "x").unwrap();
        let found = vec![
            root.join("src"),
            root.join("src/report.txt"),
            root.join("src/.cache/report.bin"),
            root.join("src/gone.txt"),
            PathBuf::from("/elsewhere/report.txt"),
            root.clone(),
        ];
        let names =
            |rows: Vec<Arc<Row>>| rows.iter().map(|r| r.name.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let rows = name_rows(&root, found.clone(), false);
        assert_eq!(names(rows.clone()), vec!["src", "src/report.txt"]);
        assert_eq!(rows[0].meta.kind, EntryKind::Dir);
        assert_eq!(names(name_rows(&root, found, true)).len(), 3);
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap()
    }

    fn query(p: &str) -> SearchQuery {
        SearchQuery {
            pattern: p.into(),
            regex: false,
            match_case: false,
            include_hidden: false,
            respect_ignore_files: true,
            max_file_size: 1 << 20,
            names: false,
        }
    }

    async fn collect(mut rx: mpsc::UnboundedReceiver<ListingEvent>) -> (Vec<Arc<Row>>, usize) {
        let mut snapshots = 0;
        let mut last = Vec::new();
        while let Some(e) = rx.recv().await {
            match e {
                ListingEvent::Snapshot { view, complete, .. } => {
                    snapshots += 1;
                    last = view.rows.to_vec();
                    if complete {
                        break;
                    }
                }
                ListingEvent::Failed(e) => panic!("{}", e.message),
            }
        }
        (last, snapshots)
    }

    #[test]
    fn finds_lines_respects_gitignore_and_skips_binaries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/deep")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {\n    let Needle = 1;\n    needle();\n}\n").unwrap();
        std::fs::write(root.join("src/deep/x.txt"), "no match here\n").unwrap();
        std::fs::write(root.join("target/out.rs"), "needle\n").unwrap();
        std::fs::write(root.join("blob.bin"), b"needle\0\x01\x02").unwrap();
        std::fs::write(root.join(".hidden"), "needle\n").unwrap();
        let rt = rt();
        let _guard = rt.enter();
        IoRuntime::init();
        let rx =
            start_search(VfsUri::local(root), query("needle"), ListingOptions::default(), CancellationToken::new());
        let (rows, _) = rt.block_on(collect(rx));
        let names: Vec<_> = rows.iter().map(|r| r.display.to_string()).collect();
        assert_eq!(names, ["src/main.rs"]);
        let hits = rows[0].hits.as_ref().unwrap();
        assert_eq!((hits.count, hits.line, &*hits.text), (2, 2, "let Needle = 1;"));

        // Match case and regex.
        let mut q = query("Needle");
        q.match_case = true;
        let (rows, _) = rt.block_on(collect(start_search(
            VfsUri::local(root),
            q,
            ListingOptions::default(),
            CancellationToken::new(),
        )));
        assert_eq!(rows[0].hits.as_ref().unwrap().count, 1);
        let mut q = query(r"fn \w+\(");
        q.regex = true;
        q.respect_ignore_files = false;
        let (rows, _) = rt.block_on(collect(start_search(
            VfsUri::local(root),
            q,
            ListingOptions::default(),
            CancellationToken::new(),
        )));
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn bad_regex_fails_cleanly() {
        let rt = rt();
        let _guard = rt.enter();
        IoRuntime::init();
        let mut q = query("(");
        q.regex = true;
        let mut rx =
            start_search(VfsUri::local(Path::new("/tmp")), q, ListingOptions::default(), CancellationToken::new());
        assert!(matches!(rt.block_on(rx.recv()), Some(ListingEvent::Failed(_))));
    }

    #[test]
    fn walks_files_for_jump() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("a/b")).unwrap();
        for i in 0..20 {
            std::fs::write(dir.path().join(format!("a/b/f{i}")), "").unwrap();
        }
        let rt = rt();
        let _guard = rt.enter();
        IoRuntime::init();
        let mut rx = walk_files(dir.path().to_path_buf(), false, true, 10, CancellationToken::new());
        let mut all = Vec::new();
        while let Some(b) = rt.block_on(rx.recv()) {
            all.extend(b);
        }
        assert!(all.len() >= 10 && all.len() < 20, "{}", all.len());
        assert!(all.iter().all(|p| p.starts_with("a/b")));
    }
}
