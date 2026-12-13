//! Repository discovery, working-tree status, branch and ahead/behind (SPEC §2.4 telemetry).

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use gix::bstr::ByteSlice;
use gix::status::{Item, index_worktree};

/// A repository with a working tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Repo {
    /// The working tree's top folder.
    pub root: PathBuf,
    /// The repository's own `.git` folder (for a linked worktree, its private one).
    pub git_dir: PathBuf,
    /// Shared by all worktrees: refs, `FETCH_HEAD`, the stash.
    pub common_dir: PathBuf,
}

/// The repository whose working tree holds `dir`, if any. Bare repositories don't count.
pub fn discover(dir: &Path) -> Option<Repo> {
    let repo = gix::discover(dir).ok()?;
    let root = repo.workdir()?.to_path_buf();
    // `gix` keeps the form of the path it was given; make it absolute like `dir`.
    let root = if root.is_absolute() { root } else { dir.join(root) };
    let root = clean(&root);
    Some(Repo { root, git_dir: clean(repo.git_dir()), common_dir: clean(repo.common_dir()) })
}

/// `a/b/../c` → `a/c`, `a/./b` → `a/b`, without touching the disk (no symlinks resolved, so
/// the path stays comparable with the pane's location).
fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// What happened to a file, as one letter in the table (SPEC §2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    // Weakest first: a folder shows its strongest child.
    Ignored,
    Untracked,
    Renamed,
    TypeChange,
    Added,
    Deleted,
    Modified,
    Conflicted,
}

impl Kind {
    pub fn glyph(self) -> char {
        match self {
            Kind::Modified => 'M',
            Kind::Added => 'A',
            Kind::Deleted => 'D',
            Kind::Renamed => 'R',
            Kind::TypeChange => 'T',
            Kind::Untracked => '?',
            Kind::Ignored => '!',
            Kind::Conflicted => 'U',
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Modified => "Modified",
            Kind::Added => "Added",
            Kind::Deleted => "Deleted",
            Kind::Renamed => "Renamed",
            Kind::TypeChange => "Type changed",
            Kind::Untracked => "Untracked",
            Kind::Ignored => "Ignored",
            Kind::Conflicted => "Conflicted",
        }
    }

    /// Counts as a change (ignored files don't).
    pub fn is_change(self) -> bool {
        self != Kind::Ignored
    }
}

/// A path's state in the index (staged) and in the working tree (unstaged).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FileStatus {
    pub staged: Option<Kind>,
    pub unstaged: Option<Kind>,
    /// An untracked or ignored folder reported as a whole.
    pub is_dir: bool,
}

impl FileStatus {
    /// The letter shown: a conflict first, then the working tree, then the index.
    pub fn shown(&self) -> Option<Kind> {
        match (self.staged, self.unstaged) {
            (_, Some(Kind::Conflicted)) | (Some(Kind::Conflicted), _) => Some(Kind::Conflicted),
            (s, u) => u.or(s),
        }
    }
}

/// What a row in a folder shows: its own state, or (for a folder) the strongest state below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub kind: Kind,
    /// A folder with changes somewhere inside (a dot), rather than a changed item.
    pub inside: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Head {
    /// The branch checked out (`main`); `None` when detached.
    pub branch: Option<String>,
    /// The commit, shortened (7 characters); `None` before the first commit.
    pub commit: Option<String>,
    /// `origin/main`, if the branch tracks one.
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Skip the file scan when the index has more entries than this (SPEC "scan guards").
    pub max_files: usize,
    pub show_ignored: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { max_files: 200_000, show_ignored: false }
    }
}

#[derive(Debug, Clone)]
pub struct RepoStatus {
    pub repo: Repo,
    pub head: Head,
    /// "Merging", "Rebasing", … while one is in progress.
    pub state: Option<&'static str>,
    /// When the user's tools last fetched (`FETCH_HEAD`): ahead/behind are as of then.
    pub last_fetch: Option<SystemTime>,
    pub stashes: usize,
    /// By path relative to the root (`/`-separated, as Git writes them).
    pub files: BTreeMap<PathBuf, FileStatus>,
    /// Why files weren't scanned (too many), if they weren't.
    pub skipped: Option<String>,
    /// Staged renames: new path → old path.
    pub renamed_from: BTreeMap<PathBuf, PathBuf>,
}

impl RepoStatus {
    /// Something is changed, staged or untracked.
    pub fn dirty(&self) -> bool {
        self.files.values().any(|f| f.shown().is_some_and(Kind::is_change))
    }

    pub fn counts(&self) -> BTreeMap<Kind, usize> {
        let mut out = BTreeMap::new();
        for f in self.files.values() {
            if let Some(k) = f.shown() {
                *out.entry(k).or_default() += 1;
            }
        }
        out
    }

    /// The marks of the items directly in `dir` (an absolute folder inside the working tree):
    /// changed files with their letter, folders with the strongest change inside them. Items
    /// inside an untracked or ignored folder take its mark.
    pub fn folder(&self, dir: &Path) -> HashMap<OsString, Mark> {
        let mut out: HashMap<OsString, Mark> = HashMap::new();
        let Ok(rel) = dir.strip_prefix(&self.repo.root) else { return out };
        // Inside an untracked or ignored folder: everything shares its mark.
        for anc in rel.ancestors().filter(|a| !a.as_os_str().is_empty()) {
            if let Some(f) = self.files.get(anc).filter(|f| f.is_dir)
                && let Some(kind) = f.shown()
            {
                out.insert(OsString::new(), Mark { kind, inside: false });
                return out;
            }
        }
        let range = self.files.range(rel.to_path_buf()..);
        for (path, f) in range {
            let Ok(below) = path.strip_prefix(rel) else { break };
            let Some(kind) = f.shown() else { continue };
            let mut parts = below.components();
            let Some(first) = parts.next() else { continue };
            let name = first.as_os_str().to_os_string();
            let direct = parts.next().is_none();
            let mark = Mark { kind, inside: !direct };
            out.entry(name)
                .and_modify(|m| {
                    if mark.kind > m.kind {
                        *m = mark;
                    }
                })
                .or_insert(mark);
        }
        out
    }
}

fn state_label(s: gix::state::InProgress) -> &'static str {
    use gix::state::InProgress as P;
    match s {
        P::ApplyMailbox | P::ApplyMailboxRebase => "Applying patches",
        P::Bisect => "Bisecting",
        P::CherryPick | P::CherryPickSequence => "Cherry-picking",
        P::Merge => "Merging",
        P::Rebase | P::RebaseInteractive => "Rebasing",
        P::Revert | P::RevertSequence => "Reverting",
    }
}

fn kind_of(s: gix::diff::index::ChangeRef<'_, '_>) -> Kind {
    use gix::diff::index::ChangeRef as C;
    match s {
        C::Addition { .. } => Kind::Added,
        C::Deletion { .. } => Kind::Deleted,
        C::Modification { .. } => Kind::Modified,
        C::Rewrite { .. } => Kind::Renamed,
    }
}

fn summary_kind(s: index_worktree::iter::Summary) -> Kind {
    use index_worktree::iter::Summary as S;
    match s {
        S::Removed => Kind::Deleted,
        S::Added => Kind::Untracked,
        S::Modified => Kind::Modified,
        S::TypeChange => Kind::TypeChange,
        S::Renamed | S::Copied => Kind::Renamed,
        S::IntentToAdd => Kind::Added,
        S::Conflict => Kind::Conflicted,
    }
}

fn head_of(repo: &gix::Repository) -> Head {
    let mut out = Head::default();
    let Ok(head) = repo.head() else { return out };
    let name = head.referent_name().map(|n| n.to_owned());
    out.branch = name.as_ref().map(|n| n.shorten().to_string());
    let id = repo.head_id().ok().map(|i| i.detach());
    out.commit = id.map(|i| i.to_hex_with_len(7).to_string());
    let upstream = name
        .as_ref()
        .and_then(|n| repo.branch_remote_tracking_ref_name(n.as_ref(), gix::remote::Direction::Fetch))
        .and_then(|r| r.ok());
    if let Some(up) = upstream {
        out.upstream = Some(up.shorten().to_string());
        let up_id =
            repo.find_reference(up.as_ref()).ok().and_then(|r| r.into_fully_peeled_id().ok()).map(|i| i.detach());
        if let (Some(h), Some(u)) = (id, up_id) {
            let count = |from, hide| {
                repo.rev_walk([from]).with_hidden([hide]).all().map(|w| w.filter(|c| c.is_ok()).count()).unwrap_or(0)
            };
            out.ahead = count(h, u);
            out.behind = count(u, h);
        }
    }
    out
}

fn stash_count(common_dir: &Path) -> usize {
    std::fs::read(common_dir.join("logs/refs/stash")).map(|b| b.lines().count()).unwrap_or(0)
}

/// Reads `repo`'s state. `cancel` stops the file scan early (the result is then partial and
/// should be dropped).
pub fn scan(repo: &Repo, options: Options, cancel: Arc<AtomicBool>) -> Result<RepoStatus, String> {
    let r = gix::open(&repo.git_dir).map_err(|e| e.to_string())?;
    let head = head_of(&r);
    let mut out = RepoStatus {
        repo: repo.clone(),
        head,
        state: r.state().map(state_label),
        last_fetch: std::fs::metadata(repo.common_dir.join("FETCH_HEAD")).and_then(|m| m.modified()).ok(),
        stashes: stash_count(&repo.common_dir),
        files: BTreeMap::new(),
        skipped: None,
        renamed_from: BTreeMap::new(),
    };
    let entries = r.index_or_empty().map(|i| i.entries().len()).unwrap_or(0);
    if entries > options.max_files {
        out.skipped = Some(format!("{entries} files: above the Git status limit"));
        return Ok(out);
    }
    let mut platform = r
        .status(gix::progress::Discard)
        .map_err(|e| e.to_string())?
        .untracked_files(gix::status::UntrackedFiles::Collapsed)
        .index_worktree_submodules(None)
        .should_interrupt_owned(cancel.clone());
    if options.show_ignored {
        platform = platform.dirwalk_options(|o| o.emit_ignored(Some(gix::dir::walk::EmissionMode::CollapseDirectory)));
    }
    let iter = platform.into_iter(None).map_err(|e| e.to_string())?;
    let limit = options.max_files.max(1000);
    for item in iter {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        let Ok(item) = item else { continue };
        match item {
            Item::IndexWorktree(i) => {
                let path = PathBuf::from(i.rela_path().to_str_lossy().into_owned());
                let (kind, is_dir) = match &i {
                    index_worktree::Item::DirectoryContents { entry, .. } => {
                        let kind = match entry.status {
                            gix::dir::entry::Status::Ignored(_) => Kind::Ignored,
                            _ => Kind::Untracked,
                        };
                        (Some(kind), entry.disk_kind.is_some_and(|k| k.is_dir()))
                    }
                    _ => (i.summary().map(summary_kind), false),
                };
                let Some(kind) = kind else { continue };
                let f = out.files.entry(path).or_default();
                f.unstaged = Some(kind);
                f.is_dir |= is_dir;
            }
            Item::TreeIndex(c) => {
                let path = PathBuf::from(c.location().to_str_lossy().into_owned());
                if let gix::diff::index::ChangeRef::Rewrite { source_location, .. } = &c {
                    out.renamed_from.insert(path.clone(), PathBuf::from(source_location.to_str_lossy().into_owned()));
                }
                out.files.entry(path).or_default().staged = Some(kind_of(c));
            }
        }
        if out.files.len() >= limit {
            out.skipped = Some(format!("more than {limit} changed files: only the first are shown"));
            break;
        }
    }
    Ok(out)
}

/// Recent scans, shared by both panes (and their tabs) in the same repository.
type Recent = (Repo, bool, std::time::Instant, Arc<RepoStatus>);
static RECENT: std::sync::Mutex<Vec<Recent>> = std::sync::Mutex::new(Vec::new());

/// [`scan`], reusing a result for the same repository and options younger than `max_age`.
pub fn scan_shared(
    repo: &Repo,
    options: Options,
    cancel: Arc<AtomicBool>,
    max_age: std::time::Duration,
) -> Result<Arc<RepoStatus>, String> {
    let fresh = |(r, ignored, at, _): &Recent| r == repo && *ignored == options.show_ignored && at.elapsed() <= max_age;
    if let Some(hit) = RECENT.lock().ok().and_then(|l| l.iter().find(|e| fresh(e)).map(|e| e.3.clone())) {
        return Ok(hit);
    }
    let status = Arc::new(scan(repo, options, cancel.clone())?);
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    if let Ok(mut list) = RECENT.lock() {
        list.retain(|(r, ignored, ..)| !(r == repo && *ignored == options.show_ignored));
        list.push((repo.clone(), options.show_ignored, std::time::Instant::now(), status.clone()));
        if list.len() > 8 {
            list.remove(0);
        }
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_marks_bubble_up() {
        let mut files = BTreeMap::new();
        let st = |staged, unstaged, is_dir| FileStatus { staged, unstaged, is_dir };
        files.insert(PathBuf::from("a.txt"), st(None, Some(Kind::Modified), false));
        files.insert(PathBuf::from("src/ui/pane.rs"), st(Some(Kind::Added), None, false));
        files.insert(PathBuf::from("src/x.rs"), st(Some(Kind::Modified), Some(Kind::Conflicted), false));
        files.insert(PathBuf::from("build"), st(None, Some(Kind::Ignored), true));
        files.insert(PathBuf::from("newdir"), st(None, Some(Kind::Untracked), true));
        let s = RepoStatus {
            repo: Repo { root: "/r".into(), git_dir: "/r/.git".into(), common_dir: "/r/.git".into() },
            head: Head::default(),
            state: None,
            last_fetch: None,
            stashes: 0,
            files,
            skipped: None,
            renamed_from: BTreeMap::new(),
        };
        let top = s.folder(Path::new("/r"));
        assert_eq!(top[std::ffi::OsStr::new("a.txt")], Mark { kind: Kind::Modified, inside: false });
        assert_eq!(top[std::ffi::OsStr::new("src")], Mark { kind: Kind::Conflicted, inside: true });
        assert_eq!(top[std::ffi::OsStr::new("build")].kind, Kind::Ignored);
        assert_eq!(top[std::ffi::OsStr::new("newdir")].kind, Kind::Untracked);
        let src = s.folder(Path::new("/r/src"));
        assert_eq!(src[std::ffi::OsStr::new("ui")], Mark { kind: Kind::Added, inside: true });
        assert_eq!(src[std::ffi::OsStr::new("x.rs")].kind, Kind::Conflicted);
        // Inside an untracked folder, everything is untracked (the empty name).
        assert_eq!(s.folder(Path::new("/r/newdir/deep"))[&OsString::new()].kind, Kind::Untracked);
        assert!(s.folder(Path::new("/elsewhere")).is_empty());
        assert!(s.dirty());
    }
}
