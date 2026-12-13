//! Debounced folder watching (SPEC §2.2 Live Directory Watching). Every change, however many
//! events it produced, becomes one "refresh now" signal: bursts are coalesced, and a storm that
//! never pauses (`node_modules` installs, build output) still refreshes at most once per
//! `MAX_WAIT`.

use std::sync::Arc;
use std::time::Duration;

use dusk_vfs::{CancellationToken, FileSystem, VfsUri};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::IoRuntime;

/// Quiet time after the last event before refreshing.
pub const QUIET: Duration = Duration::from_millis(150);
/// Longest wait during a continuous storm.
pub const MAX_WAIT: Duration = Duration::from_secs(1);

/// Watches `uri` until `cancel` fires. Each `()` on the receiver means "rescan now".
/// Returns `None` if the file system can't watch.
pub fn watch_debounced(fs: Arc<dyn FileSystem>, uri: VfsUri, cancel: CancellationToken) -> Option<mpsc::Receiver<()>> {
    fs.as_watchable()?;
    let (out, rx) = mpsc::channel(1);
    IoRuntime::spawn(async move {
        let (tx, mut events) = mpsc::channel(256);
        let (fs2, uri2, c2) = (fs.clone(), uri.clone(), cancel.clone());
        let watcher = tokio::spawn(async move {
            match fs2.as_watchable() {
                Some(w) => w.watch(&uri2, tx, c2).await,
                None => Ok(()),
            }
        });
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                e = events.recv() => if e.is_none() { break },
            }
            let started = Instant::now();
            loop {
                let deadline = (Instant::now() + QUIET).min(started + MAX_WAIT);
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = tokio::time::sleep_until(deadline) => break,
                    e = events.recv() => if e.is_none() { break },
                }
            }
            // A full channel already holds a pending refresh.
            if let Err(mpsc::error::TrySendError::Closed(())) = out.try_send(()) {
                break;
            }
        }
        cancel.cancel();
        if let Ok(Err(e)) = watcher.await {
            tracing::debug!(error = %e, path = %uri.path().to_string_lossy(), "watch ended");
        }
    });
    Some(rx)
}
