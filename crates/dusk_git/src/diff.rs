//! The Working Tree view's data (SPEC §2.4, `git-status://`): changes grouped as Git shows
//! them, and the two versions of a changed file for its diff. Everything is read-only: blobs
//! come from the object database and the index as they are, the working tree from disk.

use std::path::{Path, PathBuf};

use gix::bstr::BStr;

use crate::status::{Kind, Repo, RepoStatus};

/// A group of the Working Tree view, in the order shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Group {
    /// During a merge or rebase: files with conflicts.
    Conflicted,
    Staged,
    Unstaged,
    Untracked,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Conflicted, Group::Staged, Group::Unstaged, Group::Untracked];

    pub fn label(self) -> &'static str {
        match self {
            Group::Conflicted => "Conflicted",
            Group::Staged => "Staged",
            Group::Unstaged => "Unstaged",
            Group::Untracked => "Untracked",
        }
    }

    /// What the two sides of this group's diffs are.
    pub fn sides(self) -> (&'static str, &'static str) {
        match self {
            Group::Conflicted => ("Ours", "Working tree"),
            Group::Staged => ("HEAD", "Staged"),
            Group::Unstaged => ("Staged", "Working tree"),
            Group::Untracked => ("Nothing", "Working tree"),
        }
    }
}

/// One row of the Working Tree view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub group: Group,
    /// Relative to the working tree's root.
    pub path: PathBuf,
    pub kind: Kind,
    /// An untracked folder reported as a whole.
    pub is_dir: bool,
    /// A staged rename's old path.
    pub from: Option<PathBuf>,
}

impl RepoStatus {
    /// Every change, by group and then path. A file can be both staged and unstaged; a
    /// conflicted file is only in Conflicted. Ignored files aren't changes.
    pub fn changes(&self) -> Vec<Change> {
        let mut out = Vec::new();
        for (path, f) in &self.files {
            let change = |group, kind| Change {
                group,
                path: path.clone(),
                kind,
                is_dir: f.is_dir,
                from: if group == Group::Staged { self.renamed_from.get(path).cloned() } else { None },
            };
            if f.shown() == Some(Kind::Conflicted) {
                out.push(change(Group::Conflicted, Kind::Conflicted));
                continue;
            }
            if let Some(k) = f.staged {
                out.push(change(Group::Staged, k));
            }
            match f.unstaged {
                Some(Kind::Untracked) => out.push(change(Group::Untracked, Kind::Untracked)),
                Some(Kind::Ignored) | None => {}
                Some(k) => out.push(change(Group::Unstaged, k)),
            }
        }
        out.sort_by(|a, b| (a.group, &a.path).cmp(&(b.group, &b.path)));
        out
    }
}

/// One side of a diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// The file isn't there on this side (added, deleted, untracked).
    Missing,
    Bytes(Vec<u8>),
    /// Over the size limit: not read.
    TooLarge(u64),
}

impl Content {
    pub fn size(&self) -> u64 {
        match self {
            Content::Missing => 0,
            Content::Bytes(b) => b.len() as u64,
            Content::TooLarge(n) => *n,
        }
    }
}

/// The two versions of a change, old first, with what each one is.
#[derive(Debug, Clone)]
pub struct Versions {
    pub old: Content,
    pub new: Content,
    pub old_label: &'static str,
    pub new_label: &'static str,
}

/// The versions a change's diff compares: staged is HEAD → index, unstaged is index →
/// working tree, untracked is nothing → working tree, and a conflict is our side (the index's
/// stage 2, or HEAD) → the working tree with its conflict markers. Files over `limit` bytes
/// aren't read.
pub fn versions(repo: &Repo, change: &Change, limit: u64) -> Result<Versions, String> {
    let r = gix::open(&repo.git_dir).map_err(|e| e.to_string())?;
    let path = change.path.as_path();
    let worktree = || worktree_file(&repo.root.join(path), limit);
    let v = match change.group {
        Group::Staged => Versions {
            old: head_blob(&r, change.from.as_deref().unwrap_or(path), limit)?,
            new: index_blob(&r, path, gix::index::entry::Stage::Unconflicted, limit)?,
            old_label: "HEAD",
            new_label: "Staged",
        },
        Group::Unstaged => Versions {
            old: index_blob(&r, path, gix::index::entry::Stage::Unconflicted, limit)?,
            new: worktree()?,
            old_label: "Staged",
            new_label: "Working tree",
        },
        Group::Untracked => {
            Versions { old: Content::Missing, new: worktree()?, old_label: "Nothing", new_label: "Working tree" }
        }
        Group::Conflicted => {
            let ours = index_blob(&r, path, gix::index::entry::Stage::Ours, limit)?;
            let old = if ours == Content::Missing { head_blob(&r, path, limit)? } else { ours };
            Versions { old, new: worktree()?, old_label: "Ours", new_label: "Working tree" }
        }
    };
    Ok(v)
}

fn rela(path: &Path) -> Result<std::borrow::Cow<'_, BStr>, String> {
    gix::path::into_bstr(path).map_err(|e| e.to_string())
}

fn blob(r: &gix::Repository, id: gix::ObjectId, limit: u64) -> Result<Content, String> {
    let size = r.find_header(id).map_err(|e| e.to_string())?.size();
    if size > limit {
        return Ok(Content::TooLarge(size));
    }
    let b = r.find_blob(id).map_err(|e| e.to_string())?;
    Ok(Content::Bytes(b.data.clone()))
}

fn head_blob(r: &gix::Repository, path: &Path, limit: u64) -> Result<Content, String> {
    // Before the first commit there's no HEAD: everything is new.
    let Ok(commit) = r.head_commit() else { return Ok(Content::Missing) };
    let tree = commit.tree().map_err(|e| e.to_string())?;
    let Some(entry) = tree.lookup_entry_by_path(path).map_err(|e| e.to_string())? else {
        return Ok(Content::Missing);
    };
    if !entry.mode().is_blob_or_symlink() {
        return Ok(Content::Missing);
    }
    blob(r, entry.object_id(), limit)
}

fn index_blob(
    r: &gix::Repository,
    path: &Path,
    stage: gix::index::entry::Stage,
    limit: u64,
) -> Result<Content, String> {
    let index = r.index_or_empty().map_err(|e| e.to_string())?;
    let Some(e) = index.entry_by_path_and_stage(rela(path)?.as_ref(), stage) else {
        return Ok(Content::Missing);
    };
    if e.mode.is_submodule() {
        return Ok(Content::Missing);
    }
    blob(r, e.id, limit)
}

fn worktree_file(full: &Path, limit: u64) -> Result<Content, String> {
    let meta = match std::fs::symlink_metadata(full) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Content::Missing),
        Err(e) => return Err(e.to_string()),
    };
    if meta.file_type().is_symlink() {
        // Git stores a link as its target.
        use std::os::unix::ffi::OsStrExt;
        let target = std::fs::read_link(full).map_err(|e| e.to_string())?;
        return Ok(Content::Bytes(target.as_os_str().as_bytes().to_vec()));
    }
    if !meta.is_file() {
        return Ok(Content::Missing);
    }
    use std::os::macos::fs::MetadataExt as _;
    if meta.st_flags() & 0x4000_0000 != 0 {
        return Err("File is in iCloud and not downloaded locally.".into());
    }
    if meta.len() > limit {
        return Ok(Content::TooLarge(meta.len()));
    }
    std::fs::read(full).map(Content::Bytes).map_err(|e| e.to_string())
}
