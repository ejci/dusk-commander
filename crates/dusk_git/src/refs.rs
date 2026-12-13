//! Branches and worktrees (SPEC §2.4, read-only palette lists): what exists, never changed.

use std::path::{Path, PathBuf};

use gix::bstr::ByteSlice;

use crate::status::Repo;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// `main`, or `origin/main` for a remote branch.
    pub name: String,
    pub remote: bool,
    /// Checked out in this worktree.
    pub current: bool,
    /// Full commit id it points at.
    pub commit: String,
    pub summary: String,
    /// Commit time, seconds since 1970.
    pub time: i64,
    /// For a local branch with an upstream: commits ahead and behind it (as of the last fetch).
    pub upstream: Option<(String, usize, usize)>,
}

/// Local branches (the current one first, then newest first) and remote branches (newest
/// first), without `origin/HEAD`.
pub fn branches(repo: &Repo) -> Result<Vec<Branch>, String> {
    let r = gix::open(&repo.git_dir).map_err(|e| e.to_string())?;
    let current = r.head_name().ok().flatten().map(|n| n.as_bstr().to_string());
    let platform = r.references().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (iter, remote) in [
        (platform.local_branches().map_err(|e| e.to_string())?, false),
        (platform.remote_branches().map_err(|e| e.to_string())?, true),
    ] {
        for mut reference in iter.flatten() {
            let full = reference.name().as_bstr().to_string();
            let name = reference.name().shorten().to_string();
            if remote && name.ends_with("/HEAD") {
                continue;
            }
            let Ok(id) = reference.peel_to_id() else { continue };
            let id = id.detach();
            let (summary, time) = r
                .find_commit(id)
                .ok()
                .and_then(|c| {
                    let d = c.decode().ok()?;
                    Some((d.message_summary().to_str_lossy().into_owned(), d.author().ok()?.seconds()))
                })
                .unwrap_or_default();
            let upstream = (!remote)
                .then(|| r.branch_remote_tracking_ref_name(reference.name(), gix::remote::Direction::Fetch))
                .flatten()
                .and_then(|u| u.ok())
                .and_then(|up| {
                    let up_id = r.find_reference(up.as_ref()).ok()?.into_fully_peeled_id().ok()?.detach();
                    let count = |from, hide| {
                        r.rev_walk([from])
                            .with_hidden([hide])
                            .all()
                            .map(|w| w.take(10_000).filter(|c| c.is_ok()).count())
                            .unwrap_or(0)
                    };
                    Some((up.shorten().to_string(), count(id, up_id), count(up_id, id)))
                });
            out.push(Branch {
                current: current.as_deref() == Some(full.as_str()),
                name,
                remote,
                commit: id.to_string(),
                summary,
                time,
                upstream,
            });
        }
    }
    out.sort_by_key(|a| (a.remote, !a.current, -a.time));
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// The branch checked out there, if any (detached otherwise).
    pub branch: Option<String>,
    /// The main worktree (the repository's own folder).
    pub main: bool,
    /// The one `repo` is.
    pub current: bool,
    /// Its folder is gone (pruned by Git later).
    pub missing: bool,
}

/// The main worktree and every linked one.
pub fn worktrees(repo: &Repo) -> Result<Vec<Worktree>, String> {
    let r = gix::open(&repo.git_dir).map_err(|e| e.to_string())?;
    let branch_of = |r: &gix::Repository| r.head_name().ok().flatten().map(|n| n.shorten().to_string());
    let main = r.main_repo().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    if let Some(dir) = main.workdir() {
        out.push(Worktree {
            path: dir.to_path_buf(),
            branch: branch_of(&main),
            main: true,
            current: same(dir, &repo.root),
            missing: !dir.exists(),
        });
    }
    for proxy in main.worktrees().map_err(|e| e.to_string())? {
        let Ok(path) = proxy.base() else { continue };
        let missing = !path.exists();
        let branch = if missing { None } else { proxy.into_repo().ok().and_then(|w| branch_of(&w)) };
        out.push(Worktree { current: same(&path, &repo.root), path, branch, main: false, missing });
    }
    Ok(out)
}

fn same(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(x, y)| x == y)
}
