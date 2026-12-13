//! `WatchableFs` for the local disk: FSEvents through `notify`, or polling on network volumes,
//! where FSEvents delivers nothing (SPEC §2.3).

use std::path::{Path, PathBuf};
use std::time::Duration;

use notify::{EventKind, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::local::{Volume, local_path};
use crate::{LocalFs, VfsError, VfsPath, VfsUri, WatchEvent, WatchableFs};

const POLL_INTERVAL: Duration = Duration::from_secs(2);

#[async_trait::async_trait]
impl WatchableFs for LocalFs {
    async fn watch(
        &self,
        uri: &VfsUri,
        tx: mpsc::Sender<WatchEvent>,
        cancel: CancellationToken,
    ) -> Result<(), VfsError> {
        let dir = local_path(uri)?.to_path_buf();
        // FSEvents reports real paths (`/private/tmp`, not `/tmp`), so compare against both.
        let (real, is_network) = crate::local::run_blocking({
            let dir = dir.clone();
            move || {
                let real = std::fs::canonicalize(&dir).map_err(|e| VfsError::from_io(e, &dir))?;
                let is_network = Volume::of(&dir).is_network();
                Ok((real, is_network))
            }
        })
        .await?;
        let sender = tx.clone();
        let (d, r) = (dir.clone(), real.clone());
        let handler = move |res: notify::Result<notify::Event>| {
            let event = match res {
                Ok(ev) if ev.need_rescan() => Some(WatchEvent::Rescan),
                Ok(ev) if matches!(ev.kind, EventKind::Access(_)) => None,
                Ok(ev) => relevant(&ev.paths, &d, &r),
                Err(_) => Some(WatchEvent::Rescan),
            };
            // A full channel already holds an event that makes the consumer rescan.
            if let Some(event) = event {
                let _ = sender.try_send(event);
            }
        };
        let to_err = |e: notify::Error| VfsError::Other(Box::new(e));
        let mut watcher: Box<dyn Watcher + Send> = if is_network {
            let config = notify::Config::default().with_poll_interval(POLL_INTERVAL);
            Box::new(notify::PollWatcher::new(handler, config).map_err(to_err)?)
        } else {
            Box::new(notify::recommended_watcher(handler).map_err(to_err)?)
        };
        watcher.watch(&dir, RecursiveMode::NonRecursive).map_err(to_err)?;
        tokio::select! {
            _ = cancel.cancelled() => {}
            _ = tx.closed() => {}
        }
        drop(watcher);
        Ok(())
    }
}

/// Keeps events about the folder itself or its direct children; FSEvents also reports deeper ones.
/// A repository's `.git` folder churns on every Git command and never reloads the listing
/// (SPEC §2.4); the Git status follows it through its own watch.
fn relevant(paths: &[PathBuf], dir: &Path, real: &Path) -> Option<WatchEvent> {
    let mut names = Vec::new();
    let mut touched = false;
    for p in paths {
        if p.file_name().is_some_and(|n| n == ".git") && !dir.ends_with(".git") {
            continue;
        }
        if p == dir || p == real {
            touched = true;
        } else if p.parent().is_some_and(|parent| parent == dir || parent == real) {
            touched = true;
            if let Some(name) = p.file_name() {
                names.push(VfsPath::from(name.to_os_string()));
            }
        }
    }
    touched.then_some(WatchEvent::Changed { names })
}
