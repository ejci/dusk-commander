//! Undo / Redo for file operations (SPEC §2.2, M7): a log of reversible steps on this Mac's
//! disks. Renames and moves are renamed back; created items (new folders, copies) go to the
//! Trash; trashed and overwritten items come back from where the Trash put them. Operations
//! that touch another file system, or delete permanently, are not recorded.
//!
//! Every step runs through [`LocalFs`]: renames never replace an existing item, so undo can
//! never destroy something that appeared in the meantime; it stops with an error instead.

use std::path::PathBuf;

use dusk_vfs::{CancellationToken, DeletePolicy, LocalFs, VfsError, VfsUri, WritableFs};

use crate::trash_log;

/// How many actions Undo can go back.
pub const DEPTH: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Renamed or moved from `from` to `to`.
    Moved { from: PathBuf, to: PathBuf },
    /// Created by Dusk Commander (a new folder, a copy). Undo moves it to the Trash, at `trashed`.
    Created { path: PathBuf, trashed: Option<PathBuf> },
    /// Moved to the Trash (deleted, or replaced by an overwrite); it is at `trashed`.
    Trashed { original: PathBuf, trashed: PathBuf },
}

/// One user action: everything a rename, copy, move or delete did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    /// "Copy 3 items", "Rename “a.txt”": shown as "Undo Copy 3 items".
    pub label: String,
    pub steps: Vec<Step>,
}

#[derive(Debug, Default)]
pub struct UndoLog {
    undo: Vec<Action>,
    redo: Vec<Action>,
}

impl UndoLog {
    /// A new action; anything that could be redone is forgotten, as in every editor.
    pub fn push(&mut self, action: Action) {
        if action.steps.is_empty() {
            return;
        }
        self.redo.clear();
        self.undo.push(action);
        if self.undo.len() > DEPTH {
            self.undo.remove(0);
        }
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|a| a.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|a| a.label.as_str())
    }

    pub fn take_undo(&mut self) -> Option<Action> {
        self.undo.pop()
    }

    pub fn take_redo(&mut self) -> Option<Action> {
        self.redo.pop()
    }

    /// After a successful undo: the action, as it now is, can be redone.
    pub fn undone(&mut self, action: Action) {
        self.redo.push(action);
    }

    /// After a successful redo: it can be undone again (without clearing the redo stack).
    pub fn redone(&mut self, action: Action) {
        self.undo.push(action);
    }
}

/// Why an undo or redo stopped. Steps already reversed stay reversed; the action is dropped.
#[derive(Debug)]
pub struct Stopped {
    pub error: VfsError,
    pub path: PathBuf,
}

fn uri(p: &std::path::Path) -> VfsUri {
    VfsUri::local(p)
}

fn local_path(u: &VfsUri) -> Option<PathBuf> {
    u.is_local().then(|| u.path().to_std_path().to_path_buf())
}

async fn trash(fs: &LocalFs, path: &std::path::Path) -> Result<PathBuf, VfsError> {
    let outcome = fs.remove(&uri(path), DeletePolicy::Trash, CancellationToken::new()).await?;
    let trashed = outcome.trashed_to.as_ref().and_then(local_path).ok_or(VfsError::Unsupported)?;
    trash_log::record(&uri(path), Some(&uri(&trashed)));
    Ok(trashed)
}

async fn rename(fs: &LocalFs, from: &std::path::Path, to: &std::path::Path) -> Result<(), VfsError> {
    fs.rename(&uri(from), &uri(to), CancellationToken::new()).await
}

/// Reverses an action, last step first. Returns the action as redo needs it (trash locations
/// filled in).
pub async fn undo(action: Action) -> Result<Action, Stopped> {
    let fs = LocalFs;
    let mut steps = action.steps.clone();
    for step in steps.iter_mut().rev() {
        let (r, path) = match step {
            Step::Moved { from, to } => (rename(&fs, to, from).await, to.clone()),
            Step::Created { path, trashed } => match trash(&fs, path).await {
                Ok(t) => {
                    *trashed = Some(t);
                    (Ok(()), path.clone())
                }
                Err(e) => (Err(e), path.clone()),
            },
            Step::Trashed { original, trashed } => (rename(&fs, trashed, original).await, original.clone()),
        };
        r.map_err(|error| Stopped { error, path })?;
    }
    Ok(Action { label: action.label, steps })
}

/// Does an undone action again, first step first.
pub async fn redo(action: Action) -> Result<Action, Stopped> {
    let fs = LocalFs;
    let mut steps = action.steps.clone();
    for step in steps.iter_mut() {
        let (r, path) = match step {
            Step::Moved { from, to } => (rename(&fs, from, to).await, from.clone()),
            Step::Created { path, trashed } => match trashed.take() {
                Some(t) => {
                    let r = rename(&fs, &t, path).await;
                    if r.is_err() {
                        *trashed = Some(t);
                    }
                    (r, path.clone())
                }
                None => (Err(VfsError::NotFound), path.clone()),
            },
            Step::Trashed { original, trashed } => match trash(&fs, original).await {
                Ok(t) => {
                    *trashed = t;
                    (Ok(()), original.clone())
                }
                Err(e) => (Err(e), original.clone()),
            },
        };
        r.map_err(|error| Stopped { error, path })?;
    }
    Ok(Action { label: action.label, steps })
}

/// Builds the steps of a transfer or delete as it runs (used by the transfer engine).
#[derive(Debug, Default)]
pub struct Recorder {
    steps: Vec<Step>,
    /// Something happened that can't be undone (another file system, a permanent delete).
    broken: bool,
}

impl Recorder {
    /// A transfer touching a non-local location records nothing.
    pub fn new(local: bool) -> Self {
        Self { steps: Vec::new(), broken: !local }
    }

    pub fn moved(&mut self, from: &VfsUri, to: &VfsUri) {
        match (local_path(from), local_path(to)) {
            (Some(from), Some(to)) => self.steps.push(Step::Moved { from, to }),
            _ => self.broken = true,
        }
    }

    /// `uri` is new. Inside a folder this transfer created, nothing more is needed: undoing
    /// the folder covers it.
    pub fn created(&mut self, uri: &VfsUri) {
        let Some(path) = local_path(uri) else {
            self.broken = true;
            return;
        };
        let covered = self.steps.iter().any(|s| matches!(s, Step::Created { path: p, .. } if path.starts_with(p)));
        if !covered {
            self.steps.push(Step::Created { path, trashed: None });
        }
    }

    pub fn trashed(&mut self, original: &VfsUri, trashed: Option<&VfsUri>) {
        match (local_path(original), trashed.and_then(local_path)) {
            (Some(original), Some(trashed)) => self.steps.push(Step::Trashed { original, trashed }),
            _ => self.broken = true,
        }
    }

    /// Something was removed for good: the action can't be undone as a whole.
    pub fn irreversible(&mut self) {
        self.broken = true;
    }

    /// The steps, or nothing if any part can't be undone.
    pub fn finish(self) -> Vec<Step> {
        if self.broken { Vec::new() } else { self.steps }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(n: usize) -> Action {
        Action {
            label: format!("a{n}"),
            steps: vec![Step::Moved { from: format!("/x{n}").into(), to: format!("/y{n}").into() }],
        }
    }

    #[test]
    fn push_clears_redo_and_caps_depth() {
        let mut log = UndoLog::default();
        for n in 0..(DEPTH + 5) {
            log.push(action(n));
        }
        assert_eq!(log.undo.len(), DEPTH);
        let a = log.take_undo().unwrap();
        log.undone(a);
        assert_eq!(log.redo_label(), Some(format!("a{}", DEPTH + 4).as_str()));
        log.push(action(999));
        assert_eq!(log.redo_label(), None);
        log.push(Action { label: "empty".into(), steps: vec![] });
        assert_eq!(log.undo_label(), Some("a999"));
    }

    #[test]
    fn recorder_covers_children_and_refuses_remote_or_permanent() {
        let mut r = Recorder::new(true);
        r.created(&VfsUri::local(std::path::Path::new("/d/new")));
        r.created(&VfsUri::local(std::path::Path::new("/d/new/inner.txt")));
        r.created(&VfsUri::local(std::path::Path::new("/d/other.txt")));
        assert_eq!(r.finish().len(), 2);
        let mut r = Recorder::new(true);
        r.created(&VfsUri::local(std::path::Path::new("/d/a")));
        r.irreversible();
        assert!(r.finish().is_empty());
        let mut r = Recorder::new(false);
        r.created(&VfsUri::local(std::path::Path::new("/d/a")));
        assert!(r.finish().is_empty());
    }
}
