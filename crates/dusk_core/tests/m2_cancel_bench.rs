//! M2 exit criterion (SPEC §5): cancelling a multi-GB copy stops within 200 ms and leaves no
//! partial destination file. Ignored by default because it writes gigabytes; run it with
//! `cargo xtask cancel`, which points `DUSKC_BENCH_DIR` at a RAM disk.

mod common;

use std::time::{Duration, Instant};

use common::*;
use dusk_core::transfer::{self, TransferEvent, TransferKind, TransferRequest};
use dusk_vfs::VfsUri;

const SIZE: u64 = 3 << 30;
const BUDGET: Duration = Duration::from_millis(200);

#[test]
#[ignore = "writes gigabytes; run with `cargo xtask cancel`"]
fn cancel_multi_gb_copy_within_200ms() {
    let dir = std::env::var_os("DUSKC_BENCH_DIR").map(std::path::PathBuf::from).expect("set DUSKC_BENCH_DIR");
    let src = dir.join("source.bin");
    if std::fs::metadata(&src).map(|m| m.len()).ok() != Some(SIZE) {
        // Real data, not a sparse file, so every byte has to be read and written.
        use std::io::Write;
        let mut f = std::io::BufWriter::with_capacity(8 << 20, std::fs::File::create(&src).unwrap());
        let block: Vec<u8> = (0..(8u32 << 20)).map(|i| (i % 251) as u8).collect();
        for _ in 0..SIZE / block.len() as u64 {
            f.write_all(&block).unwrap();
        }
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let mut worst = Duration::ZERO;
    for (path, fs) in [("copyfile", (local(), local())), ("streamed", (stream_only(), stream_only()))] {
        let dest_dir = dir.join(format!("dest-{path}"));
        std::fs::create_dir_all(&dest_dir).unwrap();
        let req = TransferRequest {
            kind: TransferKind::Copy,
            src_fs: fs.0,
            sources: vec![VfsUri::local(src.as_path())],
            dest_fs: fs.1,
            dest_dir: VfsUri::local(dest_dir.as_path()),
            follow_symlinks: false,
            // Cloning would finish before the cancel.
            options: transfer::TransferOptions {
                copy: dusk_vfs::CopyPolicy { clone: false, ..Default::default() },
                ..Default::default()
            },
        };
        let (stopped, copied) = rt.block_on(async {
            let (handle, mut rx) = transfer::start(req);
            let mut cancelled_at: Option<Instant> = None;
            let mut copied = 0;
            while let Some(event) = rx.recv().await {
                match event {
                    // Cancel once a good part of the file is copied, well before the end.
                    TransferEvent::Progress(p) if cancelled_at.is_none() && p.bytes_done >= SIZE / 4 => {
                        copied = p.bytes_done;
                        handle.cancel();
                        cancelled_at = Some(Instant::now());
                    }
                    TransferEvent::Finished(s) => {
                        assert!(s.cancelled, "{path}: finished before it could be cancelled");
                        return (cancelled_at.unwrap().elapsed(), copied);
                    }
                    _ => {}
                }
            }
            panic!("no Finished event");
        });
        let left: Vec<_> = std::fs::read_dir(&dest_dir).unwrap().collect();
        println!(
            "{path}: cancelled after {:.2} GB, stopped in {:.1} ms, files left in destination: {}",
            copied as f64 / 1e9,
            stopped.as_secs_f64() * 1000.0,
            left.len()
        );
        assert!(left.is_empty(), "{path}: partial destination file left");
        worst = worst.max(stopped);
    }
    assert!(worst <= BUDGET, "slowest stop took {worst:?}");
}
