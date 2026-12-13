//! Batch Rename on disk (SPEC §2.2, M7): swaps and chains through temporary names, never
//! replacing anything, and undone in one step.

use std::collections::HashSet;

use dusk_core::batch_rename::{self, Item, Rule};
use dusk_core::undo::{self, Action};
use dusk_vfs::{CancellationToken, FileSystem, LocalFs, VfsPath, VfsUri};

#[test]
fn swaps_chains_and_undo() {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let dir = tempfile::tempdir().unwrap();
    for (name, body) in [("1.txt", "one"), ("2.txt", "two"), ("3.txt", "three"), ("keep.md", "k")] {
        std::fs::write(dir.path().join(name), body).unwrap();
    }
    let uri = VfsUri::local(dir.path());
    let fs = LocalFs;
    let items: Vec<Item> = ["1.txt", "2.txt", "3.txt"]
        .iter()
        .map(|n| {
            let name = VfsPath::from_bytes(n.as_bytes());
            let meta = rt.block_on(fs.metadata(&uri.join(&name), CancellationToken::new())).unwrap();
            Item { name, meta }
        })
        .collect();
    let existing: HashSet<VfsPath> =
        ["1.txt", "2.txt", "3.txt", "keep.md"].iter().map(|n| VfsPath::from_bytes(n.as_bytes())).collect();
    // 1 → 3, 2 → 2 (unchanged), 3 → 1: a swap with an item in the middle that stays.
    let rule = Rule { template: "{n}".into(), counter_start: 3, counter_step: -1, ..Default::default() };
    let plan = batch_rename::plan(&items, &rule, "", &existing, false).unwrap();
    assert_eq!(plan.iter().filter(|p| p.will_rename()).count(), 2);
    let applied = rt.block_on(batch_rename::apply(&fs, &uri, &plan, CancellationToken::new()));
    assert_eq!((applied.renamed, applied.failed.len()), (2, 0));
    let read = |n: &str| std::fs::read_to_string(dir.path().join(n)).unwrap();
    assert_eq!((read("1.txt"), read("2.txt"), read("3.txt")), ("three".into(), "two".into(), "one".into()));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 4, "no temporary names left");

    let action = Action { label: "Rename 2 items".into(), steps: applied.undo };
    rt.block_on(undo::undo(action)).unwrap();
    assert_eq!((read("1.txt"), read("2.txt"), read("3.txt")), ("one".into(), "two".into(), "three".into()));
}
