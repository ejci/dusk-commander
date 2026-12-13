//! Undo / Redo of file operations (SPEC §2.2, M7), end to end: real transfers record their
//! steps, and undo / redo reverse them on disk. Items Dusk Commander trashes along the way are removed
//! from the Trash at the end of each test.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use dusk_core::transfer::{self, ConflictChoice, TransferKind, TransferRequest};
use dusk_core::undo::{self, Action, Step};
use dusk_vfs::{DeletePolicy, VfsError, VfsUri};

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap()
}

fn isolate_trash_log() {
    static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: set once, before any test of this binary reads it.
        unsafe { std::env::set_var("DUSKC_SUPPORT_DIR", dir.path()) };
        dir
    });
}

fn request(kind: TransferKind, sources: &[&Path], dest: &Path) -> TransferRequest {
    TransferRequest {
        kind,
        src_fs: local(),
        sources: sources.iter().map(|p| VfsUri::local(*p)).collect(),
        dest_fs: local(),
        dest_dir: VfsUri::local(dest),
        follow_symlinks: false,
        options: Default::default(),
    }
}

fn transfer(req: TransferRequest, choice: ConflictChoice) -> Action {
    let summary = rt().block_on(run(req, answer(choice)));
    assert!(summary.failed.is_empty(), "{:?}", summary.failed.iter().map(|f| &f.error).collect::<Vec<_>>());
    Action { label: "test".into(), steps: summary.undo }
}

fn trash(paths: &[&Path]) -> Action {
    let uris = paths.iter().map(|p| VfsUri::local(*p)).collect();
    let (_h, mut rx) = transfer::start_delete(local(), uris, DeletePolicy::Trash);
    let summary = rt().block_on(async {
        while let Some(e) = rx.recv().await {
            if let transfer::TransferEvent::Finished(s) = e {
                return s;
            }
        }
        panic!("no summary")
    });
    Action { label: "trash".into(), steps: summary.undo }
}

/// Empties what the test put in the Trash.
fn forget(action: &Action) {
    for step in &action.steps {
        let t: Option<&PathBuf> = match step {
            Step::Created { trashed, .. } => trashed.as_ref(),
            Step::Trashed { trashed, .. } => Some(trashed),
            Step::Moved { .. } => None,
        };
        if let Some(t) = t {
            let _ = std::fs::remove_dir_all(t).or_else(|_| std::fs::remove_file(t));
        }
    }
}

#[test]
fn copy_undo_redo() {
    isolate_trash_log();
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(src.join("tree/sub")).unwrap();
    std::fs::write(src.join("tree/sub/f.txt"), b"f").unwrap();
    std::fs::write(src.join("one.txt"), b"1").unwrap();
    let dest = dir.path().join("dest");
    std::fs::create_dir(&dest).unwrap();

    let action =
        transfer(request(TransferKind::Copy, &[&src.join("tree"), &src.join("one.txt")], &dest), ConflictChoice::Skip);
    // Two top-level items: the folder covers what's inside it.
    assert_eq!(action.steps.len(), 2, "{:?}", action.steps);

    let undone = rt().block_on(undo::undo(action)).unwrap();
    assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0, "the copies went to the Trash");
    assert!(src.join("tree/sub/f.txt").exists() && src.join("one.txt").exists(), "sources untouched");

    let redone = rt().block_on(undo::redo(undone)).unwrap();
    assert_eq!(std::fs::read(dest.join("tree/sub/f.txt")).unwrap(), b"f");
    assert_eq!(std::fs::read(dest.join("one.txt")).unwrap(), b"1");
    let undone = rt().block_on(undo::undo(redone)).unwrap();
    forget(&undone);
}

#[test]
fn move_and_rename_go_back() {
    isolate_trash_log();
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    std::fs::write(&a, b"a").unwrap();
    let dest = dir.path().join("dest");
    std::fs::create_dir(&dest).unwrap();

    let action = transfer(request(TransferKind::Move, &[&a], &dest), ConflictChoice::Skip);
    assert!(matches!(action.steps.as_slice(), [Step::Moved { .. }]));
    let undone = rt().block_on(undo::undo(action)).unwrap();
    assert!(a.exists() && !dest.join("a.txt").exists());
    let redone = rt().block_on(undo::redo(undone)).unwrap();
    assert!(!a.exists() && dest.join("a.txt").exists());

    // Something new took the old name: undo stops instead of replacing it.
    std::fs::write(&a, b"newcomer").unwrap();
    let stopped = rt().block_on(undo::undo(redone)).unwrap_err();
    assert!(matches!(stopped.error, VfsError::AlreadyExists), "{:?}", stopped.error);
    assert_eq!(std::fs::read(&a).unwrap(), b"newcomer");
    assert_eq!(std::fs::read(dest.join("a.txt")).unwrap(), b"a");
}

#[test]
fn overwrite_brings_the_old_file_back() {
    isolate_trash_log();
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let dest = dir.path().join("dest");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(src.join("doc.txt"), b"new").unwrap();
    std::fs::write(dest.join("doc.txt"), b"old").unwrap();

    let action = transfer(request(TransferKind::Copy, &[&src.join("doc.txt")], &dest), ConflictChoice::Overwrite);
    assert!(matches!(action.steps.as_slice(), [Step::Trashed { .. }, Step::Created { .. }]), "{:?}", action.steps);
    assert_eq!(std::fs::read(dest.join("doc.txt")).unwrap(), b"new");

    let undone = rt().block_on(undo::undo(action)).unwrap();
    assert_eq!(std::fs::read(dest.join("doc.txt")).unwrap(), b"old");
    let redone = rt().block_on(undo::redo(undone)).unwrap();
    assert_eq!(std::fs::read(dest.join("doc.txt")).unwrap(), b"new");
    let undone = rt().block_on(undo::undo(redone)).unwrap();
    assert_eq!(std::fs::read(dest.join("doc.txt")).unwrap(), b"old");
    forget(&undone);
}

#[test]
fn trash_comes_back() {
    isolate_trash_log();
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("gone.txt");
    std::fs::write(&f, b"x").unwrap();
    let action = trash(&[&f]);
    assert!(!f.exists());
    let undone = rt().block_on(undo::undo(action)).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"x");
    let redone = rt().block_on(undo::redo(undone)).unwrap();
    assert!(!f.exists());
    forget(&redone);
}

#[test]
fn permanent_and_remote_operations_are_not_recorded() {
    isolate_trash_log();
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("x.txt");
    std::fs::write(&f, b"x").unwrap();
    let (_h, mut rx) = transfer::start_delete(local(), vec![VfsUri::local(f.as_path())], DeletePolicy::Permanent);
    let summary = rt().block_on(async {
        while let Some(e) = rx.recv().await {
            if let transfer::TransferEvent::Finished(s) = e {
                return s;
            }
        }
        panic!("no summary")
    });
    assert!(summary.undo.is_empty());
}
