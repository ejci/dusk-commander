//! Where Dusk Commander keeps its own files. `DUSKC_SUPPORT_DIR` moves both folders (tests, benchmarks).
//! A development build uses `… Dusk Commander Dev` folders instead (`dusk_config::is_dev_build`).

use std::path::PathBuf;

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn name() -> &'static str {
    if dusk_config::is_dev_build() { "Dusk Commander Dev" } else { "Dusk Commander" }
}

/// `~/Library/Application Support/Dusk Commander`: session, trash log, visited locations.
pub fn support_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("DUSKC_SUPPORT_DIR") {
        return PathBuf::from(dir);
    }
    home().join("Library/Application Support").join(name())
}

/// `~/Library/Caches/Dusk Commander`: copies of nested archives and of files opened from archives.
/// Everything here can be deleted at any time.
pub fn cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("DUSKC_SUPPORT_DIR") {
        return PathBuf::from(dir).join("Caches");
    }
    home().join("Library/Caches").join(name())
}

/// `~/Library/Logs/Dusk Commander`: the log and local crash reports (SPEC §2.8).
pub fn logs_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("DUSKC_SUPPORT_DIR") {
        return PathBuf::from(dir).join("Logs");
    }
    home().join("Library/Logs").join(name())
}
