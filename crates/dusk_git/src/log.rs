//! History (SPEC §2.4, `git-log://`): the commits reachable from HEAD, newest first, and one
//! commit's message and changed files with both versions of each. Read-only.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gix::bstr::ByteSlice;

use crate::diff::Content;
use crate::status::{Kind, Repo};

/// One line of the History view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// Full hex id.
    pub id: String,
    pub short: String,
    /// The message's first line.
    pub summary: String,
    pub author: String,
    /// Author time, seconds since 1970.
    pub time: i64,
    /// Merges have more than one.
    pub parents: usize,
    /// Branches and tags pointing at it (`main`, `origin/main`, `v1.0`); `HEAD` first if so.
    pub refs: Vec<String>,
}

/// The commits reachable from HEAD, newest first (by commit time), at most `limit`. The
/// second value says whether there were more.
pub fn log(repo: &Repo, limit: usize, cancel: Arc<AtomicBool>) -> Result<(Vec<Commit>, bool), String> {
    let r = gix::open(&repo.git_dir).map_err(|e| e.to_string())?;
    let Ok(head) = r.head_id() else { return Ok((Vec::new(), false)) };
    let refs = ref_names(&r, head.detach());
    let walk = r
        .rev_walk([head.detach()])
        .sorting(gix::revision::walk::Sorting::ByCommitTime(Default::default()))
        .all()
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for info in walk {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let Ok(info) = info else { continue };
        if out.len() == limit {
            return Ok((out, true));
        }
        let Ok(commit) = info.object() else { continue };
        let id = info.id;
        let (summary, author, time) = match commit.decode() {
            Ok(c) => {
                let author = c.author().map(|a| (a.name.to_str_lossy().into_owned(), a.seconds())).ok();
                (
                    c.message_summary().to_str_lossy().into_owned(),
                    author.as_ref().map(|a| a.0.clone()).unwrap_or_default(),
                    author.map(|a| a.1).unwrap_or(0),
                )
            }
            Err(_) => (String::new(), String::new(), 0),
        };
        out.push(Commit {
            id: id.to_string(),
            short: id.to_hex_with_len(7).to_string(),
            summary,
            author,
            time,
            parents: info.parent_ids.len(),
            refs: refs.get(&id).cloned().unwrap_or_default(),
        });
    }
    Ok((out, false))
}

/// Every branch, remote branch and tag with the commit it points at; `HEAD` first.
fn ref_names(r: &gix::Repository, head: gix::ObjectId) -> HashMap<gix::ObjectId, Vec<String>> {
    let mut out: HashMap<gix::ObjectId, Vec<String>> = HashMap::new();
    out.entry(head).or_default().push("HEAD".to_string());
    let Ok(platform) = r.references() else { return out };
    let Ok(all) = platform.all() else { return out };
    for mut reference in all.flatten() {
        let name = reference.name();
        let category = name.category();
        use gix::reference::Category as C;
        if !matches!(category, Some(C::LocalBranch | C::RemoteBranch | C::Tag)) {
            continue;
        }
        let short = name.shorten().to_string();
        if short.ends_with("/HEAD") {
            continue;
        }
        if let Ok(id) = reference.peel_to_id() {
            out.entry(id.detach()).or_default().push(short);
        }
    }
    out
}

/// A file a commit changed.
#[derive(Debug, Clone)]
pub struct FileChange {
    pub path: PathBuf,
    pub kind: Kind,
    /// A rename's old path.
    pub from: Option<PathBuf>,
    /// The version in the commit's first parent.
    pub old: Content,
    /// The version in the commit.
    pub new: Content,
}

/// A commit in full: the History view's Detail tab.
#[derive(Debug, Clone)]
pub struct CommitDetail {
    pub commit: Commit,
    pub message: String,
    pub author_email: String,
    pub committer: String,
    pub committer_time: i64,
    pub parents: Vec<String>,
    pub files: Vec<FileChange>,
}

/// One commit, compared with its first parent (a root commit with nothing). Blobs over
/// `limit(path)` bytes aren't read (lockfiles may be allowed more); at most `max_files` files are listed.
pub fn commit_detail(
    repo: &Repo,
    id: &str,
    limit: &dyn Fn(&std::path::Path) -> u64,
    max_files: usize,
) -> Result<CommitDetail, String> {
    let r = gix::open(&repo.git_dir).map_err(|e| e.to_string())?;
    let oid = gix::ObjectId::from_hex(id.as_bytes()).map_err(|e| e.to_string())?;
    let commit = r.find_commit(oid).map_err(|e| e.to_string())?;
    let decoded = commit.decode().map_err(|e| e.to_string())?;
    let author = decoded.author().map_err(|e| e.to_string())?;
    let committer = decoded.committer().map_err(|e| e.to_string())?;
    let parents: Vec<gix::ObjectId> = decoded.parents().collect();
    let line = Commit {
        id: oid.to_string(),
        short: oid.to_hex_with_len(7).to_string(),
        summary: decoded.message_summary().to_str_lossy().into_owned(),
        author: author.name.to_str_lossy().into_owned(),
        time: author.seconds(),
        parents: parents.len(),
        refs: Vec::new(),
    };
    let message = decoded.message.to_str_lossy().trim_end().to_string();
    let author_email = author.email.to_str_lossy().into_owned();
    let committer_name = committer.name.to_str_lossy().into_owned();
    let committer_time = committer.seconds();
    drop(decoded);

    let new_tree = commit.tree().map_err(|e| e.to_string())?;
    let old_tree = match parents.first() {
        Some(p) => Some(r.find_commit(*p).map_err(|e| e.to_string())?.tree().map_err(|e| e.to_string())?),
        None => None,
    };
    let changes = r.diff_tree_to_tree(old_tree.as_ref(), Some(&new_tree), None).map_err(|e| e.to_string())?;
    let read_limited = |id: &gix::oid, blob: bool, limit: u64| -> Content {
        if !blob {
            return Content::Missing;
        }
        let Ok(h) = r.find_header(id) else { return Content::Missing };
        if h.size() > limit {
            return Content::TooLarge(h.size());
        }
        r.find_blob(id).map(|b| Content::Bytes(b.data.clone())).unwrap_or(Content::Missing)
    };
    let path = |b: &gix::bstr::BStr| PathBuf::from(b.to_str_lossy().into_owned());
    let mut files = Vec::new();
    use gix::object::tree::diff::ChangeDetached as C;
    for c in &changes {
        if files.len() >= max_files {
            break;
        }
        let f = match c {
            C::Addition { location, entry_mode, id, .. } => {
                if entry_mode.is_tree() {
                    continue;
                }
                FileChange {
                    path: path(location.as_ref()),
                    kind: Kind::Added,
                    from: None,
                    old: Content::Missing,
                    new: read_limited(id, entry_mode.is_blob_or_symlink(), limit(&path(location.as_ref()))),
                }
            }
            C::Deletion { location, entry_mode, id, .. } => {
                if entry_mode.is_tree() {
                    continue;
                }
                FileChange {
                    path: path(location.as_ref()),
                    kind: Kind::Deleted,
                    from: None,
                    old: read_limited(id, entry_mode.is_blob_or_symlink(), limit(&path(location.as_ref()))),
                    new: Content::Missing,
                }
            }
            C::Modification { location, previous_entry_mode, previous_id, entry_mode, id } => {
                if entry_mode.is_tree() {
                    continue;
                }
                let kind =
                    if previous_entry_mode.kind() != entry_mode.kind() { Kind::TypeChange } else { Kind::Modified };
                FileChange {
                    path: path(location.as_ref()),
                    kind,
                    from: None,
                    old: read_limited(
                        previous_id,
                        previous_entry_mode.is_blob_or_symlink(),
                        limit(&path(location.as_ref())),
                    ),
                    new: read_limited(id, entry_mode.is_blob_or_symlink(), limit(&path(location.as_ref()))),
                }
            }
            C::Rewrite { source_location, source_entry_mode, source_id, entry_mode, id, location, copy, .. } => {
                if entry_mode.is_tree() {
                    continue;
                }
                FileChange {
                    path: path(location.as_ref()),
                    kind: if *copy { Kind::Added } else { Kind::Renamed },
                    from: Some(path(source_location.as_ref())),
                    old: read_limited(
                        source_id,
                        source_entry_mode.is_blob_or_symlink(),
                        limit(&path(location.as_ref())),
                    ),
                    new: read_limited(id, entry_mode.is_blob_or_symlink(), limit(&path(location.as_ref()))),
                }
            }
        };
        files.push(f);
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(CommitDetail {
        commit: line,
        message,
        author_email,
        committer: committer_name,
        committer_time,
        parents: parents.iter().map(|p| p.to_hex_with_len(7).to_string()).collect(),
        files,
    })
}

/// The newest commit that changed `rel` (a file or folder relative to the root; empty for
/// the whole repository), looking at most `max_commits` back. `None` when it wasn't found
/// that far back (or isn't committed).
pub fn last_change(repo: &Repo, rel: &std::path::Path, max_commits: usize) -> Result<Option<Commit>, String> {
    let r = gix::open(&repo.git_dir).map_err(|e| e.to_string())?;
    let Ok(head) = r.head_id() else { return Ok(None) };
    let entry_at = |id: gix::ObjectId| -> Option<gix::ObjectId> {
        let tree = r.find_commit(id).ok()?.tree().ok()?;
        if rel.as_os_str().is_empty() {
            return Some(tree.id);
        }
        tree.lookup_entry_by_path(rel).ok().flatten().map(|e| e.object_id())
    };
    let walk = r
        .rev_walk([head.detach()])
        .sorting(gix::revision::walk::Sorting::ByCommitTime(Default::default()))
        .first_parent_only()
        .all()
        .map_err(|e| e.to_string())?;
    for info in walk.take(max_commits) {
        let Ok(info) = info else { continue };
        let here = entry_at(info.id);
        if here.is_none() {
            // Not in this commit: it was never committed (or was removed since).
            return Ok(None);
        }
        let before = info.parent_ids.first().and_then(|p| entry_at(*p));
        if here != before {
            let d = commit_detail_header(&r, info.id)?;
            return Ok(Some(d));
        }
    }
    Ok(None)
}

fn commit_detail_header(r: &gix::Repository, id: gix::ObjectId) -> Result<Commit, String> {
    let commit = r.find_commit(id).map_err(|e| e.to_string())?;
    let c = commit.decode().map_err(|e| e.to_string())?;
    let author = c.author().map_err(|e| e.to_string())?;
    Ok(Commit {
        id: id.to_string(),
        short: id.to_hex_with_len(7).to_string(),
        summary: c.message_summary().to_str_lossy().into_owned(),
        author: author.name.to_str_lossy().into_owned(),
        time: author.seconds(),
        parents: c.parents().count(),
        refs: Vec::new(),
    })
}
