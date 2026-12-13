//! Transfer engine behaviour (SPEC §2.2): copy, move, conflicts, symlinks, cancel, delete.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use common::*;
use dusk_core::transfer::{self, ConflictChoice, TransferEvent, TransferKind, TransferRequest};
use dusk_vfs::{DeletePolicy, FileSystem, VfsUri};

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap()
}

fn uri(p: &Path) -> VfsUri {
    VfsUri::local(p)
}

fn req(
    kind: TransferKind,
    fs: (Arc<dyn FileSystem>, Arc<dyn FileSystem>),
    sources: &[&Path],
    dest: &Path,
) -> TransferRequest {
    TransferRequest {
        kind,
        src_fs: fs.0,
        sources: sources.iter().map(|p| uri(p)).collect(),
        dest_fs: fs.1,
        dest_dir: uri(dest),
        follow_symlinks: false,
        options: Default::default(),
    }
}

/// A source tree: a/f1.txt, a/sub/f2.bin, a/link → f1.txt, with a known mtime on f1.
fn tree(root: &Path) -> std::path::PathBuf {
    let a = root.join("a");
    std::fs::create_dir_all(a.join("sub")).unwrap();
    std::fs::write(a.join("f1.txt"), b"one").unwrap();
    std::fs::write(a.join("sub/f2.bin"), vec![7u8; 300_000]).unwrap();
    std::os::unix::fs::symlink("f1.txt", a.join("link")).unwrap();
    let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_400_000_000);
    std::fs::File::options().write(true).open(a.join("f1.txt")).unwrap().set_modified(when).unwrap();
    a
}

fn check_tree(a: &Path) {
    assert_eq!(std::fs::read(a.join("f1.txt")).unwrap(), b"one");
    assert_eq!(std::fs::read(a.join("sub/f2.bin")).unwrap(), vec![7u8; 300_000]);
    assert_eq!(std::fs::read_link(a.join("link")).unwrap(), Path::new("f1.txt"));
    let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_400_000_000);
    assert_eq!(std::fs::metadata(a.join("f1.txt")).unwrap().modified().unwrap(), when);
}

/// One trash log for the whole test binary, outside the user's Application Support.
fn isolate_trash_log() {
    static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: set once, before any test of this binary reads it.
        unsafe { std::env::set_var("DUSKC_SUPPORT_DIR", dir.path()) };
        dir
    });
}

/// The newest trash record for `original`, waiting briefly for the background write.
fn trash_record(original: &Path) -> dusk_core::trash_log::TrashRecord {
    for _ in 0..50 {
        let found = dusk_core::trash_log::read_all()
            .into_iter()
            .rev()
            .find(|r| r.original.as_bytes() == original.as_os_str().as_encoded_bytes());
        if let Some(r) = found {
            return r;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("no trash record for {}", original.display());
}

#[test]
fn copies_a_tree_within_and_across_file_systems() {
    for (name, fs) in [("same", (local(), local())), ("streamed", (stream_only(), stream_only()))] {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        let a = tree(src.path());
        let summary = rt().block_on(run(req(TransferKind::Copy, fs, &[&a], dst.path()), answer(ConflictChoice::Skip)));
        assert!(summary.failed.is_empty() && !summary.cancelled, "{name}: {:?}", summary.failed);
        check_tree(&dst.path().join("a"));
        assert_eq!(summary.bytes_done, 300_003, "{name}");
        check_tree(&a); // the source is untouched
    }
}

#[test]
fn conflicts_skip_rename_overwrite() {
    isolate_trash_log();
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("x.txt"), b"new").unwrap();
    let target = dst.path().join("x.txt");
    let run_with = |choice| {
        rt().block_on(run(
            req(TransferKind::Copy, (local(), local()), &[&src.path().join("x.txt")], dst.path()),
            answer(choice),
        ))
    };

    std::fs::write(&target, b"old").unwrap();
    run_with(ConflictChoice::Skip);
    assert_eq!(std::fs::read(&target).unwrap(), b"old");

    run_with(ConflictChoice::Rename);
    assert_eq!(std::fs::read(dst.path().join("x 2.txt")).unwrap(), b"new");
    assert_eq!(std::fs::read(&target).unwrap(), b"old");

    // The source is older than the target: "if newer" keeps the target.
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    std::fs::File::options().write(true).open(src.path().join("x.txt")).unwrap().set_modified(old).unwrap();
    run_with(ConflictChoice::OverwriteIfNewer);
    assert_eq!(std::fs::read(&target).unwrap(), b"old");

    run_with(ConflictChoice::Overwrite);
    assert_eq!(std::fs::read(&target).unwrap(), b"new");
    // The replaced file went to the Trash and was recorded; clean it out again.
    let record = trash_record(&target);
    let trashed = record.trashed.expect("trash location");
    assert_eq!(std::fs::read(trashed.to_std_path()).unwrap(), b"old");
    std::fs::remove_file(trashed.to_std_path()).unwrap();
}

#[test]
fn duplicate_in_place_and_folder_into_itself() {
    let dir = tempfile::tempdir().unwrap();
    let a = tree(dir.path());
    let fs = || (local(), local());
    let s = rt().block_on(run(req(TransferKind::Copy, fs(), &[&a.join("f1.txt")], &a), answer(ConflictChoice::Cancel)));
    assert!(s.failed.is_empty());
    assert_eq!(std::fs::read(a.join("f1 copy.txt")).unwrap(), b"one");

    let s = rt().block_on(run(req(TransferKind::Copy, fs(), &[&a], &a.join("sub")), answer(ConflictChoice::Cancel)));
    assert_eq!(s.failed.len(), 1);
    assert!(!a.join("sub/a").exists());
}

#[test]
fn moves_by_rename_and_across_file_systems() {
    for fs in [(local(), local()), (stream_only(), stream_only())] {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        let a = tree(src.path());
        let s = rt().block_on(run(req(TransferKind::Move, fs, &[&a], dst.path()), answer(ConflictChoice::Skip)));
        assert!(s.failed.is_empty(), "{:?}", s.failed);
        check_tree(&dst.path().join("a"));
        assert!(!a.exists(), "the source is gone after a move");
    }
}

#[test]
fn move_merges_folders_and_keeps_skipped_items() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let a = tree(src.path());
    std::fs::create_dir_all(dst.path().join("a")).unwrap();
    std::fs::write(dst.path().join("a/f1.txt"), b"keep").unwrap();
    let s = rt()
        .block_on(run(req(TransferKind::Move, (local(), local()), &[&a], dst.path()), answer(ConflictChoice::Skip)));
    assert!(s.failed.is_empty(), "{:?}", s.failed);
    assert_eq!(std::fs::read(dst.path().join("a/f1.txt")).unwrap(), b"keep");
    assert!(dst.path().join("a/sub/f2.bin").exists());
    // The skipped file stays at the source, so its folder does too.
    assert!(a.join("f1.txt").exists());
    assert!(!a.join("sub").exists());
}

#[test]
fn followed_symlink_loops_fail_instead_of_hanging() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    std::fs::create_dir(&a).unwrap();
    std::os::unix::fs::symlink("..", a.join("up")).unwrap();
    let dst = tempfile::tempdir().unwrap();
    let mut r = req(TransferKind::Copy, (local(), local()), &[&a], dst.path());
    r.follow_symlinks = true;
    let s = rt().block_on(run(r, answer(ConflictChoice::Skip)));
    assert_eq!(s.failed.len(), 1, "{:?}", s.failed);
    assert!(s.failed[0].error.contains("loop"));
}

#[test]
fn cancel_and_pause_leave_no_partial_file() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    // Sparse, so the source takes no space; the copy is cancelled long before it finishes.
    let big = src.path().join("big.bin");
    std::fs::File::create(&big).unwrap().set_len(4 << 30).unwrap();
    for fs in [(local(), local()), (stream_only(), stream_only())] {
        rt().block_on(async {
            let mut r = req(TransferKind::Copy, fs, &[&big], dst.path());
            // A clone would finish before the pause.
            r.options.copy.clone = false;
            let (handle, mut rx) = transfer::start(r);
            let mut paused_at = None;
            let mut cancelled_at = None;
            while let Some(event) = rx.recv().await {
                match event {
                    TransferEvent::Progress(p) if p.bytes_done > 0 && paused_at.is_none() => {
                        handle.set_paused(true);
                        paused_at = Some(p.bytes_done);
                        tokio::time::sleep(Duration::from_millis(300)).await;
                    }
                    TransferEvent::Progress(p) if paused_at.is_some() && cancelled_at.is_none() => {
                        // Paused: progress stands still (one in-flight chunk may land).
                        assert!(p.bytes_done <= paused_at.unwrap() + (8 << 20));
                        handle.cancel();
                        cancelled_at = Some(std::time::Instant::now());
                    }
                    TransferEvent::Finished(s) => {
                        assert!(s.cancelled);
                        let took = cancelled_at.expect("cancelled").elapsed();
                        assert!(took < Duration::from_millis(500), "stopped after {took:?}");
                        break;
                    }
                    _ => {}
                }
            }
        });
        assert!(!dst.path().join("big.bin").exists(), "no partial destination file");
    }
}

#[test]
fn deletes_permanently_and_to_trash() {
    isolate_trash_log();
    let dir = tempfile::tempdir().unwrap();
    let a = tree(dir.path());
    let gone = dir.path().join("gone.txt");
    std::fs::write(&gone, b"x").unwrap();
    rt().block_on(async {
        let (_h, mut rx) = transfer::start_delete(local(), vec![uri(&a)], DeletePolicy::Permanent);
        while let Some(e) = rx.recv().await {
            if let TransferEvent::Finished(s) = e {
                assert!(s.failed.is_empty());
            }
        }
        let (_h, mut rx) = transfer::start_delete(local(), vec![uri(&gone)], DeletePolicy::Trash);
        while let Some(e) = rx.recv().await {
            if let TransferEvent::Finished(s) = e {
                assert!(s.failed.is_empty());
            }
        }
    });
    assert!(!a.exists() && !gone.exists());
    let record = trash_record(&gone);
    let trashed = record.trashed.expect("trash location");
    std::fs::remove_file(trashed.to_std_path()).unwrap();
}

/// F5 out of an archive pane (SPEC §2.3): the archive is the source file system, the local
/// disk the destination; folders, files, times and in-archive symlinks arrive intact.
#[test]
fn copies_out_of_an_archive() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let a = tree(src.path());
    let tar_path = src.path().join("a.tar");
    {
        let mut b = tar::Builder::new(std::fs::File::create(&tar_path).unwrap());
        b.follow_symlinks(false);
        b.append_dir_all("a", &a).unwrap();
        b.finish().unwrap();
    }
    let vfs = dusk_vfs::Vfs::new(src.path().join("scratch"), 1 << 30);
    let root = VfsUri::archive(uri(&tar_path), dusk_vfs::ArchiveFormat::Tar);
    let request = TransferRequest {
        kind: TransferKind::Copy,
        src_fs: vfs.backend(&root),
        sources: vec![root.join(&dusk_vfs::VfsPath::from_bytes("a"))],
        dest_fs: local(),
        dest_dir: uri(dst.path()),
        follow_symlinks: false,
        options: Default::default(),
    };
    let summary = rt().block_on(run(request, answer(ConflictChoice::Skip)));
    assert!(summary.failed.is_empty() && !summary.cancelled, "{:?}", summary.failed);
    check_tree(&dst.path().join("a"));
}
