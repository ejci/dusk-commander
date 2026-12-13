//! A record of what Dusk Commander moved to the Trash and where it came from (SPEC §2.2). Finder's
//! "Put Back" is not public API, so this log is what M7's undo will use to restore items.
//!
//! One line per item in `~/Library/Application Support/Dusk Commander/trash-log.tsv`:
//! `<unix seconds>\t<original path, hex>\t<path in the Trash, hex, or ->`. Paths are hex so
//! any bytes survive.

use std::io::Write as _;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use dusk_vfs::{VfsPath, VfsUri};

use crate::IoRuntime;

pub use crate::dirs::support_dir;

fn log_path() -> PathBuf {
    support_dir().join("trash-log.tsv")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashRecord {
    pub when: u64,
    pub original: VfsPath,
    pub trashed: Option<VfsPath>,
}

/// Appends a record without blocking the caller.
pub fn record(original: &VfsUri, trashed: Option<&VfsUri>) {
    let line = format!(
        "{}\t{}\t{}\n",
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        hex(original.path().as_bytes()),
        trashed.map_or_else(|| "-".to_string(), |t| hex(t.path().as_bytes())),
    );
    let path = log_path();
    IoRuntime::spawn_blocking(move || {
        let r = std::fs::create_dir_all(path.parent().unwrap_or(&path))
            .and_then(|_| std::fs::OpenOptions::new().create(true).append(true).open(&path))
            .and_then(|mut f| f.write_all(line.as_bytes()));
        if let Err(e) = r {
            tracing::warn!(error = %e, "could not write the trash log");
        }
    });
}

/// Every record, oldest first.
pub fn read_all() -> Vec<TrashRecord> {
    let Ok(text) = std::fs::read_to_string(log_path()) else { return Vec::new() };
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let when = parts.next()?.parse().ok()?;
            let original = VfsPath::from_bytes(unhex(parts.next()?)?);
            let trashed = match parts.next()? {
                "-" => None,
                t => Some(VfsPath::from_bytes(unhex(t)?)),
            };
            Some(TrashRecord { when, original, trashed })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips_any_bytes() {
        let bytes = vec![0u8, 0xff, b'\t', b'\n', b'a'];
        assert_eq!(unhex(&hex(&bytes)), Some(bytes));
    }
}
