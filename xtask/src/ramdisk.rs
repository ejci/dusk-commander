//! A temporary RAM disk for benchmarks, so their files never touch the SSD.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct RamDisk {
    device: String,
    pub mount: PathBuf,
}

impl RamDisk {
    /// Attaches and formats a RAM disk of `sectors` × 512 bytes at `/Volumes/DuskBench`.
    pub fn attach(sectors: u64) -> Result<Self, String> {
        let out = Command::new("hdiutil")
            .args(["attach", "-nomount", &format!("ram://{sectors}")])
            .output()
            .map_err(|e| format!("hdiutil: {e}"))?;
        let device = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !out.status.success() || !device.starts_with("/dev/disk") || device.contains(char::is_whitespace) {
            return Err(format!("hdiutil attach failed: {device}"));
        }
        let disk = RamDisk { device, mount: PathBuf::from("/Volumes/DuskBench") };
        let status = Command::new("diskutil")
            .args(["erasevolume", "HFS+", "DuskBench", &disk.device])
            .stdout(Stdio::null())
            .status()
            .map_err(|e| format!("diskutil: {e}"))?;
        if !status.success() || !Path::new(&disk.mount).is_dir() {
            return Err("could not format the RAM disk".into());
        }
        Ok(disk)
    }
}

impl Drop for RamDisk {
    fn drop(&mut self) {
        let _ = Command::new("diskutil").args(["eject", "force", &self.device]).stdout(Stdio::null()).status();
    }
}
