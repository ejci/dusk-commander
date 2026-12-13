//! Debounced watching (SPEC §2.2): a burst of changes becomes a few refreshes, not hundreds.

use std::sync::Arc;
use std::time::Duration;

use dusk_core::watch::watch_debounced;
use dusk_vfs::{CancellationToken, LocalFs, VfsUri};

#[test]
fn an_event_storm_becomes_a_few_refreshes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let cancel = CancellationToken::new();
        let mut rx = watch_debounced(Arc::new(LocalFs), VfsUri::local(root.as_path()), cancel.clone()).unwrap();
        // Wait until the watch is live (FSEvents can take a moment under load), then let the
        // probe's refreshes settle, so the count below is only the storm's.
        let probe = root.join("probe");
        let mut live = false;
        for _ in 0..20 {
            std::fs::write(&probe, b"x").unwrap();
            if let Ok(Some(())) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
                live = true;
                break;
            }
        }
        assert!(live, "the watch never reported a change");
        while let Ok(Some(())) = tokio::time::timeout(Duration::from_millis(1500), rx.recv()).await {}
        for i in 0..500 {
            std::fs::write(root.join(format!("f{i}")), b"x").unwrap();
        }
        let mut refreshes = 0;
        while let Ok(Some(())) = tokio::time::timeout(Duration::from_millis(1500), rx.recv()).await {
            refreshes += 1;
        }
        cancel.cancel();
        assert!((1..=4).contains(&refreshes), "500 changes gave {refreshes} refreshes");
    });
}

/// The config folder and its `themes/` folder are watched side by side. A watch on a folder
/// that doesn't exist ends at once; with its own child token it must not stop the other one
/// (it used to, so outside edits to `config.toml` went unnoticed after First Launch).
#[test]
fn a_failed_watch_does_not_stop_its_sibling() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let cancel = CancellationToken::new();
        let fs = Arc::new(LocalFs);
        let missing = root.join("themes");
        let mut dead = watch_debounced(fs.clone(), VfsUri::local(missing.as_path()), cancel.child_token()).unwrap();
        let mut rx = watch_debounced(fs, VfsUri::local(root.as_path()), cancel.child_token()).unwrap();
        // The missing folder's watch ends.
        assert_eq!(tokio::time::timeout(Duration::from_secs(2), dead.recv()).await, Ok(None));
        assert!(!cancel.is_cancelled());
        // Give FSEvents time to start, as the storm test does.
        tokio::time::sleep(Duration::from_millis(300)).await;
        std::fs::write(root.join("config.toml"), b"schema_version = 1\n").unwrap();
        let got = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await;
        cancel.cancel();
        assert_eq!(got, Ok(Some(())), "the config folder is still watched");
    });
}
