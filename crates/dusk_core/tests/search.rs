//! M4 exit: content search results stream within 200 ms of the first hit (SPEC §5).
//! A large tree with one early and one late match: each hit must reach the receiver within
//! 200 ms of the walker finding it, while the walk is still running.

use std::time::{Duration, Instant};

use dusk_core::IoRuntime;
use dusk_core::listing::{ListingEvent, ListingOptions};
use dusk_core::search::{SearchQuery, start_search};
use dusk_vfs::{CancellationToken, VfsUri};

#[test]
fn hits_stream_within_200ms_of_being_found() {
    let dir = tempfile::tempdir().unwrap();
    // 5,000 files in 50 folders, 1 KB each (small, to spare the SSD), two of them matching.
    // Later hits wait at most one batching interval (150 ms) whatever the tree's size.
    let filler = "lorem ipsum dolor sit amet\n".repeat(40);
    for d in 0..50 {
        let folder = dir.path().join(format!("d{d:03}"));
        std::fs::create_dir_all(&folder).unwrap();
        for f in 0..100 {
            let text =
                if (d, f) == (3, 7) || (d, f) == (45, 50) { format!("{filler}needle\n") } else { filler.clone() };
            std::fs::write(folder.join(format!("f{f}.txt")), text).unwrap();
        }
    }
    IoRuntime::init();
    let query = SearchQuery {
        pattern: "needle".into(),
        regex: false,
        match_case: false,
        include_hidden: false,
        respect_ignore_files: true,
        max_file_size: 1 << 20,
        names: false,
    };
    let started = Instant::now();
    let mut rx = start_search(VfsUri::local(dir.path()), query, ListingOptions::default(), CancellationToken::new());
    let mut worst = Duration::ZERO;
    let mut seen = 0;
    let mut first_at = None;
    let total = IoRuntime::handle().block_on(async {
        while let Some(event) = rx.recv().await {
            let ListingEvent::Snapshot { raw, complete, .. } = event else { panic!("search failed") };
            for row in raw.iter().skip(seen) {
                let delay = row.hits.as_ref().unwrap().found.elapsed();
                worst = worst.max(delay);
                first_at.get_or_insert(started.elapsed());
            }
            seen = raw.len();
            if complete {
                break;
            }
        }
        started.elapsed()
    });
    assert_eq!(seen, 2);
    eprintln!("first hit after {first_at:?}, walk {total:?}, worst hit→receiver {worst:?}");
    assert!(worst < Duration::from_millis(200), "a hit took {worst:?} to arrive");
}
