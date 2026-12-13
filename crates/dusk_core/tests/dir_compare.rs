//! Directory Compare & Sync (SPEC §2.2, M7) on disk: statuses, mtime tolerance, Unicode
//! name forms, content mode, and a sync that leaves both trees the same.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, SystemTime};

use common::*;
use dusk_core::compare::Side;
use dusk_core::dir_compare::{self, Item, Options, Status};
use dusk_core::transfer::{ConflictChoice, TransferKind, TransferRequest};
use dusk_vfs::{CancellationToken, VfsUri};

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap()
}

fn put(path: &Path, body: &str, secs_ago: u64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
    let t = SystemTime::now() - Duration::from_secs(secs_ago);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(t).unwrap();
}

fn compare(l: &Path, r: &Path, fs: (Arc<dyn dusk_vfs::FileSystem>, Arc<dyn dusk_vfs::FileSystem>)) -> Vec<Item> {
    let left = Side { fs: fs.0, uri: VfsUri::local(l) };
    let right = Side { fs: fs.1, uri: VfsUri::local(r) };
    rt().block_on(dir_compare::compare_dirs(
        left,
        right,
        Options::default(),
        Arc::new(AtomicU64::new(0)),
        CancellationToken::new(),
    ))
    .unwrap()
}

fn find<'a>(items: &'a [Item], path: &str) -> &'a Item {
    items
        .iter()
        .find(|i| i.path == path)
        .unwrap_or_else(|| panic!("no {path} in {:?}", items.iter().map(|i| &i.path).collect::<Vec<_>>()))
}

#[test]
fn compare_then_sync() {
    let dir = tempfile::tempdir().unwrap();
    let (l, r) = (dir.path().join("L"), dir.path().join("R"));
    put(&l.join("same.txt"), "same", 500);
    put(&r.join("same.txt"), "same", 500);
    // One second apart: inside the 2 s tolerance (FAT, SFTP).
    put(&l.join("coarse.txt"), "c", 501);
    put(&r.join("coarse.txt"), "c", 500);
    put(&l.join("newer.txt"), "new!", 10);
    put(&r.join("newer.txt"), "old", 400);
    put(&l.join("sub/inner.txt"), "x", 300);
    put(&r.join("sub/inner.txt"), "x", 300);
    put(&r.join("sub/extra.txt"), "e", 300);
    put(&l.join("only/deep.txt"), "d", 300);
    // Same size and time, different bytes: only content mode sees it.
    put(&l.join("sneaky.bin"), "AAAA", 200);
    put(&r.join("sneaky.bin"), "BBBB", 200);
    // NFD on the left, NFC on the right: the same name.
    put(&l.join("Cafe\u{301}.txt"), "k", 300);
    put(&r.join("Café.txt"), "k", 300);

    for pair in [(local(), local()), (local(), stream_only())] {
        let items = compare(&l, &r, pair);
        assert_eq!(find(&items, "same.txt").status, Status::Same);
        assert_eq!(find(&items, "coarse.txt").status, Status::Same);
        assert_eq!(find(&items, "newer.txt").status, Status::LeftNewer);
        assert_eq!(find(&items, "sub").status, Status::Folder(true));
        assert_eq!(find(&items, "sub/extra.txt").status, Status::OnlyRight);
        assert_eq!(find(&items, "only").status, Status::OnlyLeft);
        assert!(!items.iter().any(|i| i.path.starts_with("only/")), "one-sided folders aren't expanded");
        assert_eq!(find(&items, "sneaky.bin").status, Status::Same);
        let cafe = items.iter().find(|i| i.path.starts_with("Caf")).unwrap();
        assert_eq!((cafe.status, cafe.names_differ), (Status::Same, true));
        assert_eq!(items.iter().filter(|i| i.path.starts_with("Caf")).count(), 1, "no false only-left/only-right");
    }

    let items = compare(&l, &r, (local(), local()));
    let (local_bytes, remote_bytes) = dir_compare::content_cost(&items);
    assert!(local_bytes > 0 && remote_bytes == 0);
    let items = rt()
        .block_on(dir_compare::compare_contents(
            local(),
            local(),
            items,
            Arc::new(AtomicU64::new(0)),
            CancellationToken::new(),
        ))
        .unwrap();
    assert_eq!(find(&items, "sneaky.bin").status, Status::Different);
    assert_eq!(find(&items, "coarse.txt").status, Status::Same);

    // Sync every difference with a default direction.
    let (lu, ru) = (VfsUri::local(l.as_path()), VfsUri::local(r.as_path()));
    let plan: Vec<_> = items
        .iter()
        .filter_map(|i| {
            dir_compare::default_direction(i.status).map(|d| dir_compare::sync_item(i, d, &lu, &ru).unwrap())
        })
        .collect();
    assert_eq!(plan.len(), 3, "newer.txt, sub/extra.txt, only/: {plan:?}");
    for s in &plan {
        let (src_fs, dest_fs) = (local(), local());
        let options =
            dusk_core::transfer::TransferOptions { on_conflict: Some(ConflictChoice::Overwrite), ..Default::default() };
        let req = TransferRequest {
            kind: TransferKind::Copy,
            src_fs,
            sources: vec![s.source.clone()],
            dest_fs,
            dest_dir: s.dest_dir.clone(),
            follow_symlinks: false,
            options,
        };
        let summary = rt().block_on(run(req, || panic!("sync never asks")));
        assert!(summary.failed.is_empty());
        for step in summary.undo {
            if let dusk_core::undo::Step::Trashed { trashed, .. } = step {
                let _ = std::fs::remove_file(trashed);
            }
        }
    }
    let items = compare(&l, &r, (local(), local()));
    let left_over: Vec<_> =
        items.iter().filter(|i| dir_compare::default_direction(i.status).is_some()).map(|i| &i.path).collect();
    assert!(left_over.is_empty(), "{left_over:?}");
    assert_eq!(std::fs::read_to_string(r.join("newer.txt")).unwrap(), "new!");
    assert_eq!(std::fs::read_to_string(l.join("sub/extra.txt")).unwrap(), "e");
    assert_eq!(std::fs::read_to_string(r.join("only/deep.txt")).unwrap(), "d");
}
