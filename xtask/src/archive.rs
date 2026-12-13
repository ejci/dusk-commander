//! `cargo xtask archive` checks the M4 exit criterion (SPEC §5): a 2 GB `.tar.zst` indexes
//! with progress and cancels within 200 ms without stalling. Runs the ignored
//! `m4_archive_bench` test on a RAM disk, so the 2 GB it writes never touch the SSD.

use std::process::Command;

use crate::ramdisk::RamDisk;

/// 3 GiB: the 2 GiB archive plus headroom.
const SECTORS: u64 = 6 * 1024 * 1024;

pub fn run() -> Result<(), String> {
    let disk = RamDisk::attach(SECTORS)?;
    let status = Command::new("cargo")
        .args(["test", "--release", "-p", "dusk_vfs", "--test", "m4_archive_bench", "--", "--ignored", "--nocapture"])
        .env("DUSKC_BENCH_DIR", &disk.mount)
        .status()
        .map_err(|e| e.to_string())?;
    drop(disk);
    if status.success() { Ok(()) } else { Err("the archive benchmark failed".into()) }
}
