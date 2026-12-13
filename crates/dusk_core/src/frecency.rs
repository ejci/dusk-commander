//! Visited locations for `Cmd+P` (SPEC §2.1 Frecency Jump): how often and how recently each
//! folder was opened, kept in memory and saved to `visits.json` in the support folder.
//!
//! The score follows the usual "frecency" idea: each visit counts more the more recent it is.
//! Only the visit count and the last visit are stored, so the score uses the last visit's age.

use std::collections::HashMap;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use dusk_vfs::VfsUri;
use serde::{Deserialize, Serialize};

use crate::IoRuntime;

const MAX_ENTRIES: usize = 2000;
const SAVE_DELAY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Visit {
    count: u32,
    /// Seconds since the Unix epoch.
    last: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Visits {
    /// Keyed by the location's lossless string form, hex-encoded when it isn't UTF-8.
    entries: HashMap<String, Visit>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn encode(uri: &VfsUri) -> String {
    let bytes = uri.to_bytes();
    match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => format!("hex:{}", e.into_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>()),
    }
}

fn decode(s: &str) -> Option<VfsUri> {
    match s.strip_prefix("hex:") {
        Some(hex) => {
            let bytes: Option<Vec<u8>> =
                (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect();
            VfsUri::parse(&bytes?).ok()
        }
        None => VfsUri::parse(s.as_bytes()).ok(),
    }
}

fn weight(age_secs: u64) -> f64 {
    match age_secs {
        a if a < 3600 => 4.0,
        a if a < 86_400 => 2.0,
        a if a < 7 * 86_400 => 1.0,
        a if a < 30 * 86_400 => 0.5,
        _ => 0.25,
    }
}

impl Visits {
    pub fn record(&mut self, uri: &VfsUri) {
        self.record_at(uri, now());
    }

    fn record_at(&mut self, uri: &VfsUri, at: u64) {
        let v = self.entries.entry(encode(uri)).or_insert(Visit { count: 0, last: at });
        v.count = v.count.saturating_add(1);
        v.last = at;
        if self.entries.len() > MAX_ENTRIES {
            let now = now();
            let mut scored: Vec<(f64, String)> = self.entries.iter().map(|(k, v)| (score(v, now), k.clone())).collect();
            scored.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (_, k) in scored.into_iter().take(self.entries.len() - MAX_ENTRIES) {
                self.entries.remove(&k);
            }
        }
    }

    /// Every visited location with its score, best first.
    pub fn ranked(&self) -> Vec<(VfsUri, f64)> {
        let now = now();
        let mut out: Vec<(VfsUri, f64)> =
            self.entries.iter().filter_map(|(k, v)| Some((decode(k)?, score(v, now)))).collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out
    }
}

fn score(v: &Visit, now: u64) -> f64 {
    v.count as f64 * weight(now.saturating_sub(v.last))
}

pub fn visits_file() -> PathBuf {
    crate::dirs::support_dir().join("visits.json")
}

/// Reads `visits.json`. Blocking; a missing or broken file gives an empty list.
pub fn load() -> Visits {
    let Ok(text) = std::fs::read_to_string(visits_file()) else { return Visits::default() };
    serde_json::from_str(&text).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "visits.json can't be read; starting fresh");
        Visits::default()
    })
}

struct Shared {
    visits: Mutex<Visits>,
    save_pending: Mutex<bool>,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// Installs the visits read at launch. Later calls are ignored.
pub fn init(visits: Visits) {
    let _ = SHARED.set(Arc::new(Shared { visits: Mutex::new(visits), save_pending: Mutex::new(false) }));
}

fn shared() -> &'static Arc<Shared> {
    SHARED.get_or_init(|| Arc::new(Shared { visits: Mutex::default(), save_pending: Mutex::new(false) }))
}

/// Records a visit and saves the list a moment later (on the I/O runtime).
pub fn record(uri: &VfsUri) {
    let shared = shared();
    shared.visits.lock().unwrap().record(uri);
    let mut pending = shared.save_pending.lock().unwrap();
    if *pending {
        return;
    }
    *pending = true;
    let shared = shared.clone();
    IoRuntime::spawn(async move {
        tokio::time::sleep(SAVE_DELAY).await;
        *shared.save_pending.lock().unwrap() = false;
        let text = serde_json::to_string(&*shared.visits.lock().unwrap());
        let Ok(text) = text else { return };
        let _ = IoRuntime::spawn_blocking(move || {
            let file = visits_file();
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
            let tmp = file.with_file_name(format!(
                ".visits.{}.{}.tmp",
                std::process::id(),
                NEXT_TMP.fetch_add(1, Ordering::Relaxed)
            ));
            if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp) {
                if f.write_all(text.as_bytes()).is_ok() {
                    drop(f);
                    if std::fs::rename(&tmp, &file).is_ok() {
                        return;
                    }
                }
                let _ = std::fs::remove_file(&tmp);
            }
        })
        .await;
    });
}

/// Visited locations, best first.
pub fn ranked() -> Vec<(VfsUri, f64)> {
    shared().visits.lock().unwrap().ranked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_and_frequent_rank_first() {
        let mut v = Visits::default();
        let a = VfsUri::local(std::path::Path::new("/a"));
        let b = VfsUri::local(std::path::Path::new("/b"));
        let odd = VfsUri::local(dusk_vfs::VfsPath::from_bytes(b"/caf\xe9".to_vec()));
        let old = now() - 60 * 86_400;
        for _ in 0..5 {
            v.record_at(&a, old);
        }
        v.record_at(&b, now());
        v.record_at(&odd, now());
        let ranked = v.ranked();
        assert_eq!(ranked.len(), 3);
        assert_ne!(ranked[2].0, b); // 1 visit now (4.0) beats 5 visits two months ago (1.25)
        assert_eq!(ranked[2].0, a);
        let json = serde_json::to_string(&v).unwrap();
        let back: Visits = serde_json::from_str(&json).unwrap();
        assert!(back.ranked().iter().any(|(u, _)| u == &odd));
    }
}
