//! M4 exit criterion (SPEC §5): a 2 GB `.tar.zst` indexes with progress and can be cancelled
//! without UI stalls. Ignored by default because it writes 2 GB; run it with
//! `cargo xtask archive`, which points `DUSKC_BENCH_DIR` at a RAM disk.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dusk_vfs::{ArchiveFormat, CancellationToken, FileSystem, Vfs, VfsError, VfsUri};
use tokio::sync::mpsc;

/// The compressed size the archive must reach.
const SIZE: u64 = 2 << 30;
/// Half-entropy data compresses to about half, so twice as much goes in.
const RAW: u64 = 4 << 30;
const FILE: usize = 100 << 10;
const BUDGET: Duration = Duration::from_millis(200);
/// A frame at 60 Hz, with slack: the longest the async runtime may go without ticking.
const MAX_STALL: Duration = Duration::from_millis(50);

fn build(path: &std::path::Path) {
    // Hex-like text (4 bits of entropy a byte): zstd has to entropy-decode all of it, unlike
    // random data, which it stores raw and copies at memory speed.
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let pool: Vec<u8> = (0..(8usize << 20))
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            b"0123456789abcdef"[(x & 15) as usize]
        })
        .collect();
    let file = std::io::BufWriter::with_capacity(8 << 20, std::fs::File::create(path).unwrap());
    let enc = zstd::stream::write::Encoder::new(file, 1).unwrap().auto_finish();
    let mut b = tar::Builder::new(enc);
    let count = (RAW / FILE as u64) as usize;
    for i in 0..count {
        let start = (i * 7919 * 64) % (pool.len() - FILE);
        let mut h = tar::Header::new_gnu();
        h.set_size(FILE as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, format!("dir{:03}/file{i:06}.bin", i % 200), &pool[start..start + FILE]).unwrap();
    }
    b.into_inner().unwrap().flush().unwrap();
}

/// Lists the archive root, cancelling once progress passes `cancel_at` (a fraction of the
/// total). Returns the result, the progress samples, the cancel latency and the longest stall
/// of a 1 ms ticker running beside it.
async fn index(
    fs: Arc<Vfs>,
    root: VfsUri,
    cancel_at: Option<f64>,
) -> (Result<(), VfsError>, Vec<u64>, Option<Duration>, Duration) {
    let cancel = CancellationToken::new();
    let (tx, mut rx) = mpsc::channel(64);
    let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let job = {
        let (fs, root, cancel) = (fs.clone(), root.clone(), cancel.clone());
        tokio::spawn(async move { fs.read_dir(&root, tx, cancel).await })
    };
    let done = Arc::new(AtomicBool::new(false));
    let ticker = {
        let done = done.clone();
        tokio::spawn(async move {
            let mut worst = Duration::ZERO;
            let mut last = Instant::now();
            while !done.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(1)).await;
                worst = worst.max(last.elapsed());
                last = Instant::now();
            }
            worst
        })
    };
    let mut samples = Vec::new();
    let mut cancelled_at = None;
    while !job.is_finished() {
        if let Some(p) = fs.archive_progress(&root) {
            assert!(!p.entries && p.total > 0);
            if samples.last() != Some(&p.done) {
                samples.push(p.done);
            }
            if let Some(f) = cancel_at
                && cancelled_at.is_none()
                && p.done as f64 >= p.total as f64 * f
            {
                cancel.cancel();
                cancelled_at = Some(Instant::now());
            }
        }
        // One sample per frame, as the progress panel does.
        tokio::time::sleep(Duration::from_millis(16)).await;
    }
    let result = job.await.unwrap();
    let latency = cancelled_at.map(|t| t.elapsed());
    done.store(true, Ordering::Relaxed);
    drain.await.unwrap();
    (result, samples, latency, ticker.await.unwrap())
}

#[test]
#[ignore = "writes 2 GB; run with `cargo xtask archive`"]
fn index_and_cancel_2gb_tar_zst() {
    let dir = std::env::var_os("DUSKC_BENCH_DIR").map(PathBuf::from).expect("set DUSKC_BENCH_DIR");
    let path = dir.join("large.tar.zst");
    if !path.exists() {
        let t = Instant::now();
        build(&path);
        eprintln!("built {} in {:?}", path.display(), t.elapsed());
    }
    let len = std::fs::metadata(&path).unwrap().len();
    assert!(len >= SIZE * 95 / 100, "archive is only {len} bytes");
    let container = VfsUri::local(path.as_path());
    let root = VfsUri::archive(container, ArchiveFormat::TarZst);
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();

    // Cancel halfway through.
    let fs = Vfs::new(dir.join("scratch"), 64 << 20);
    let (result, samples, latency, stall) = rt.block_on(index(fs.clone(), root.clone(), Some(0.5)));
    let latency = latency.expect("indexing finished before it could be cancelled");
    eprintln!("cancel: {latency:?} after {} progress updates; longest stall {stall:?}", samples.len());
    assert!(matches!(result, Err(VfsError::Cancelled)), "{result:?}");
    assert!(fs.archive_progress(&root).is_none(), "progress left behind after cancel");

    // A full index, from scratch.
    let t = Instant::now();
    let (result, samples, _, stall2) = rt.block_on(index(fs.clone(), root.clone(), None));
    let took = t.elapsed();
    result.unwrap();
    eprintln!(
        "index: {} MB in {took:?} ({:.0} MB/s), {} progress updates; longest stall {stall2:?}",
        len >> 20,
        len as f64 / 1e6 / took.as_secs_f64(),
        samples.len()
    );
    assert!(samples.windows(2).all(|w| w[0] < w[1]), "progress went backwards");
    assert!(samples.len() >= 10, "only {} progress updates", samples.len());

    assert!(latency < BUDGET, "cancel took {latency:?}");
    assert!(stall.max(stall2) < MAX_STALL, "the runtime stalled for {:?}", stall.max(stall2));
}
