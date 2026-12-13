//! `cargo xtask cancel` checks the M2 exit criterion (SPEC §5): cancelling a multi-GB copy
//! stops within 200 ms and leaves no partial file. Runs the ignored `m2_cancel_bench` test on
//! a RAM disk, so the gigabytes it writes never touch the SSD.

use std::process::Command;

use crate::ramdisk::RamDisk;

/// 8 GiB: a 3 GiB source plus up to two partial copies.
const SECTORS: u64 = 16 * 1024 * 1024;

pub fn run() -> Result<(), String> {
    let disk = RamDisk::attach(SECTORS)?;
    let status = Command::new("cargo")
        .args(["test", "--release", "-p", "dusk_core", "--test", "m2_cancel_bench", "--", "--ignored", "--nocapture"])
        .env("DUSKC_BENCH_DIR", &disk.mount)
        .status()
        .map_err(|e| e.to_string())?;
    drop(disk);
    if status.success() { Ok(()) } else { Err("the cancel benchmark failed".into()) }
}
