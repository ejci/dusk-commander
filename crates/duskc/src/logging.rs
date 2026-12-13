//! Logging and crash reports (SPEC §2.8): `tracing` to `~/Library/Logs/Dusk Commander/duskc.log`, rotated
//! at launch, plus stderr when `DUSKC_LOG` is set. A panic writes a local crash report with a
//! backtrace next to the log. Nothing is sent anywhere, and secrets are never logged.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::{EnvFilter, Layer as _};

/// Rotate when the log is larger than this (at launch or while running).
const MAX_LOG_BYTES: u64 = 5_000_000;
/// Old logs kept: duskc.1.log … duskc.3.log.
const KEEP: usize = 3;

pub fn logs_dir() -> PathBuf {
    dusk_core::dirs::logs_dir()
}

fn rotate_files(dir: &Path) {
    let log = dir.join("duskc.log");
    for i in (1..KEEP).rev() {
        let _ = fs::rename(dir.join(format!("duskc.{i}.log")), dir.join(format!("duskc.{}.log", i + 1)));
    }
    let _ = fs::rename(&log, dir.join("duskc.1.log"));
}

fn open_log_file(dir: &Path) -> Option<(File, u64)> {
    let log = dir.join("duskc.log");
    let len = fs::metadata(&log).map(|m| m.len()).unwrap_or(0);
    if len > MAX_LOG_BYTES {
        rotate_files(dir);
    }
    let f = OpenOptions::new().create(true).append(true).mode(0o600).open(&log).ok()?;
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    Some((f, size))
}

struct RotatingWriter {
    dir: PathBuf,
    state: Mutex<Option<(File, u64)>>,
}

impl Write for RotatingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((f, written)) = guard.as_mut() {
            let n = f.write(buf)?;
            *written = written.saturating_add(n as u64);
            if *written > MAX_LOG_BYTES {
                let _ = f.flush();
                *guard = None;
                rotate_files(&self.dir);
                *guard = open_log_file(&self.dir);
            }
            Ok(n)
        } else {
            Ok(buf.len())
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match guard.as_mut() {
            Some((f, _)) => f.flush(),
            None => Ok(()),
        }
    }
}

/// `level`: `advanced.log_level` from config.toml.
pub fn init(level: &str) {
    let dir = logs_dir();
    let initial = fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).ok().and_then(|_| open_log_file(&dir));
    let file_layer = initial.map(|(f, sz)| {
        let writer = RotatingWriter { dir: dir.clone(), state: Mutex::new(Some((f, sz))) };
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(Mutex::new(writer))
            .with_filter(EnvFilter::new(level))
    });
    let stderr_layer = std::env::var("DUSKC_LOG").ok().map(|filter| {
        tracing_subscriber::fmt::layer().with_writer(std::io::stderr).with_filter(EnvFilter::new(filter))
    });
    tracing_subscriber::registry().with(file_layer).with(stderr_layer).init();
    install_panic_hook(dir);
}

fn install_panic_hook(dir: PathBuf) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        let when = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        let report = format!(
            "Dusk Commander {} crashed\nthread: {thread}\n{info}\n\nbacktrace:\n{backtrace}\n",
            env!("CARGO_PKG_VERSION")
        );
        let path = dir.join(format!("crash-{when}.log"));
        if let Ok(mut f) = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path) {
            let _ = f.write_all(report.as_bytes());
        }
        tracing::error!(report = %path.display(), "panic: {info}");
        default(info);
    }));
}
