//! M1 exit criterion (SPEC §5): in a 100,000-entry local folder the first rows appear within
//! 100 ms. Measures time from starting a listing to the first snapshot, without the UI.
//!
//! Ignored by default. Run with:
//! `cargo test --release -p dusk_core --test m1_listing_bench -- --ignored --nocapture`
//!
//! It creates a temporary folder of 1,000 entries (deleted afterwards). The M1 criterion itself
//! needs 100,000: set `DUSKC_BENCH_ENTRIES=100000`, or point `DUSKC_BENCH_DIR` at a folder made
//! once by `cargo xtask fixture <dir> 100000` so it is reused instead of recreated.

use std::sync::Arc;
use std::time::{Duration, Instant};

use dusk_core::IoRuntime;
use dusk_core::listing::{self, ListingEvent, ListingOptions, SortColumn};
use dusk_vfs::{CancellationToken, LocalFs, VfsUri};

const DEFAULT_ENTRIES: usize = 1_000;
const FIRST_ROWS_BUDGET: Duration = Duration::from_millis(100);

#[test]
#[ignore = "creates 100k files; run explicitly in release mode"]
fn first_rows_within_100ms() {
    IoRuntime::init();
    let entries: usize =
        std::env::var("DUSKC_BENCH_ENTRIES").ok().and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_ENTRIES);
    let _keep;
    let dir = match std::env::var_os("DUSKC_BENCH_DIR") {
        Some(d) => std::path::PathBuf::from(d),
        None => {
            let tmp = tempfile::tempdir().unwrap();
            for i in 0..entries {
                std::fs::write(tmp.path().join(format!("entry-{i:06}.txt")), b"x").unwrap();
            }
            let p = tmp.path().to_path_buf();
            _keep = tmp;
            p
        }
    };

    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let mut first = Vec::new();
    let mut complete = Vec::new();
    let mut resort = Vec::new();
    let mut entries_seen = 0;
    for _ in 0..5 {
        rt.block_on(async {
            let started = Instant::now();
            let mut rx = listing::start_listing(
                Arc::new(LocalFs),
                VfsUri::local(dir.as_path()),
                ListingOptions::default(),
                None,
                CancellationToken::new(),
            );
            let mut raw = None;
            while let Some(ev) = rx.recv().await {
                match ev {
                    ListingEvent::Snapshot { raw: r, complete: done, .. } => {
                        if first.len() == complete.len() {
                            first.push(started.elapsed());
                        }
                        if done {
                            complete.push(started.elapsed());
                            raw = Some(r);
                            break;
                        }
                    }
                    ListingEvent::Failed(e) => panic!("{}", e.message),
                }
            }
            let raw = raw.expect("listing never completed");
            if std::env::var_os("DUSKC_BENCH_DIR").is_none() {
                assert_eq!(raw.len(), entries);
            }
            entries_seen = raw.len();
            let t = Instant::now();
            let opts = ListingOptions { sort: SortColumn::Size, ascending: false, show_hidden: false };
            listing::rebuild_view(raw, opts, None).await.unwrap();
            resort.push(t.elapsed());
        });
    }
    let median = |v: &mut Vec<Duration>| {
        v.sort();
        v[v.len() / 2]
    };
    let (f, c, r) = (median(&mut first), median(&mut complete), median(&mut resort));
    println!("{entries_seen} entries — first rows {f:?}, complete {c:?}, re-sort by size {r:?} (medians of 5)");
    assert!(f <= FIRST_ROWS_BUDGET, "first rows took {f:?}, budget {FIRST_ROWS_BUDGET:?}");
}
