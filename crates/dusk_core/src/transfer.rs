//! The transfer engine (SPEC §2.2, §4.2): copies and moves between any two file systems,
//! plus trash and permanent delete, all as background tasks with progress, pause, cancel,
//! conflict questions and per-item errors.
//!
//! Backends only implement the `WritableFs` primitives. Within one file system instance the
//! engine renames (moves) or calls `copy_within` (copies), and falls back to streaming
//! `open_read` → `open_write` when that returns `Unsupported`.

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dusk_vfs::{
    CancellationToken, CopyPolicy, CopyProgress, DeletePolicy, EntryKind, EntryMeta, FileSystem, MetadataUpdate,
    VfsError, VfsPath, VfsUri, WritableFs, WriteOptions,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use crate::{IoRuntime, trash_log};

const CHUNK: usize = 1 << 20;
const TICK: Duration = Duration::from_millis(100);
/// Following symlinks never goes deeper than this, even without a detected loop.
const MAX_DEPTH: usize = 64;
/// A file whose connection drops is tried again this many times (SPEC §2.3), waiting 1, 2,
/// 4, 8, 16 seconds in between.
pub const RETRIES: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferKind {
    Copy,
    Move,
}

pub struct TransferRequest {
    pub kind: TransferKind,
    pub src_fs: Arc<dyn FileSystem>,
    pub sources: Vec<VfsUri>,
    pub dest_fs: Arc<dyn FileSystem>,
    pub dest_dir: VfsUri,
    /// Copy what symlinks point at instead of the links (SPEC §2.2 Symlink Policy).
    pub follow_symlinks: bool,
    pub options: TransferOptions,
}

/// Copy policy beyond symlinks (SPEC §2.2, M7).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TransferOptions {
    /// Cloning and which metadata to keep. Its `follow_symlinks` is ignored: the request's
    /// own field decides. Between different file systems only the modification time and
    /// (with `permissions`) the mode carry over.
    pub copy: CopyPolicy,
    /// Write each file under a hidden temporary name and rename it into place when complete,
    /// so the destination never holds a half-written file under its real name.
    pub atomic: bool,
    /// Read the copy back and compare its blake3 hash with the source's.
    pub verify: bool,
    /// Answer every conflict this way without asking (Directory Sync replaces what it
    /// already showed as older, after one confirmation).
    pub on_conflict: Option<ConflictChoice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictChoice {
    /// Replace the existing item; it goes to the Trash first where the volume has one.
    Overwrite,
    OverwriteIfNewer,
    Skip,
    /// Keep both: the incoming item gets a free name ("name 2.txt").
    Rename,
    /// Stop the whole transfer.
    Cancel,
}

#[derive(Debug, Clone, Copy)]
pub struct ConflictAnswer {
    pub choice: ConflictChoice,
    pub apply_to_all: bool,
}

/// The destination already has an item with this name. Answer through `reply`; dropping it
/// cancels the transfer.
pub struct Conflict {
    pub source: VfsUri,
    pub source_meta: EntryMeta,
    pub dest: VfsUri,
    pub dest_meta: EntryMeta,
    pub reply: oneshot::Sender<ConflictAnswer>,
}

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub items_done: u64,
    pub items_total: u64,
    pub current: Option<VfsPath>,
    /// The connection dropped and the current file is waiting to be tried again: which
    /// attempt comes next (1..=RETRIES).
    pub retrying: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct FailedItem {
    pub source: VfsUri,
    /// Where it was going, so a retry can send it there again.
    pub dest_dir: Option<VfsUri>,
    pub error: String,
    /// The error was a Full Disk Access denial (SPEC §2.3).
    pub needs_full_disk_access: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub cancelled: bool,
    pub failed: Vec<FailedItem>,
    pub items_done: u64,
    pub bytes_done: u64,
    /// What Undo needs to reverse this (SPEC §2.2); empty when it can't be undone.
    pub undo: Vec<crate::undo::Step>,
}

pub enum TransferEvent {
    Progress(Progress),
    Conflict(Conflict),
    Failed(FailedItem),
    Finished(Summary),
}

/// Controls a running task. Dropping it does not stop the task.
#[derive(Clone)]
pub struct TransferHandle {
    cancel: CancellationToken,
    copy: Arc<CopyProgress>,
}

impl TransferHandle {
    pub fn cancel(&self) {
        self.copy.paused.store(false, Ordering::Relaxed);
        self.cancel.cancel();
    }

    pub fn set_paused(&self, paused: bool) {
        self.copy.paused.store(paused, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.copy.paused.load(Ordering::Relaxed)
    }
}

/// Starts a copy or move on the I/O runtime. Events arrive on the receiver; the last one is
/// always `Finished`.
pub fn start(req: TransferRequest) -> (TransferHandle, mpsc::Receiver<TransferEvent>) {
    let (engine, handle, rx) = Engine::new(req.src_fs.clone(), req.dest_fs.clone(), req.follow_symlinks, req.options);
    IoRuntime::spawn(async move { engine.run_transfer(req.kind, req.sources, req.dest_dir).await });
    (handle, rx)
}

/// Starts moving `uris` to the Trash or deleting them for good. Trashed items are recorded
/// with their original location (SPEC §2.2).
pub fn start_delete(
    fs: Arc<dyn FileSystem>,
    uris: Vec<VfsUri>,
    policy: DeletePolicy,
) -> (TransferHandle, mpsc::Receiver<TransferEvent>) {
    let (engine, handle, rx) = Engine::new(fs.clone(), fs, false, TransferOptions::default());
    IoRuntime::spawn(async move { engine.run_delete(uris, policy).await });
    (handle, rx)
}

// ---- scanning -----------------------------------------------------------------------------------

enum Node {
    File { src: VfsUri, meta: EntryMeta },
    Link { src: VfsUri, meta: EntryMeta, target: VfsPath },
    Dir { src: VfsUri, meta: EntryMeta, children: Vec<Node> },
    Failed { src: VfsUri, error: VfsError },
}

impl Node {
    fn src(&self) -> &VfsUri {
        match self {
            Node::File { src, .. } | Node::Link { src, .. } | Node::Dir { src, .. } | Node::Failed { src, .. } => src,
        }
    }

    fn totals(&self) -> (u64, u64) {
        match self {
            Node::File { meta, .. } => (1, meta.size.unwrap_or(0)),
            Node::Link { .. } | Node::Failed { .. } => (1, 0),
            Node::Dir { children, .. } => children.iter().fold((1, 0), |(i, b), c| {
                let (ci, cb) = c.totals();
                (i + ci, b + cb)
            }),
        }
    }
}

/// Resolves a symlink target against the folder holding the link, without touching the disk.
fn resolve_link(link: &VfsPath, target: &VfsPath) -> VfsPath {
    let base = if target.is_absolute() { VfsPath::root() } else { link.parent().unwrap_or_else(VfsPath::root) };
    let mut parts: Vec<VfsPath> = base.components().collect();
    for c in target.components() {
        match c.as_bytes() {
            b"." => {}
            b".." => {
                parts.pop();
            }
            _ => parts.push(c),
        }
    }
    parts.iter().fold(VfsPath::root(), |p, c| p.join(c))
}

fn is_within(path: &VfsPath, ancestor: &VfsPath) -> bool {
    let mut a = ancestor.components();
    let mut p = path.components();
    loop {
        match (a.next(), p.next()) {
            (None, _) => return true,
            (Some(x), Some(y)) if x == y => {}
            _ => return false,
        }
    }
}

// ---- the engine ---------------------------------------------------------------------------------

struct Engine {
    src_fs: Arc<dyn FileSystem>,
    dest_fs: Arc<dyn FileSystem>,
    /// Same file system instance: `rename` and `copy_within` are allowed.
    same: bool,
    follow: bool,
    options: TransferOptions,
    cancel: CancellationToken,
    copy: Arc<CopyProgress>,
    items_done: AtomicU64,
    totals: Mutex<(u64, u64)>,
    current: Mutex<Option<VfsPath>>,
    /// See [`Progress::retrying`]; 0 when not retrying.
    retrying: AtomicU32,
    apply_to_all: Mutex<Option<ConflictChoice>>,
    failed: Mutex<Vec<FailedItem>>,
    /// Steps for Undo. Only local paths count; anything else makes the whole action
    /// irreversible.
    undo: Mutex<crate::undo::Recorder>,
    events: mpsc::Sender<TransferEvent>,
}

type BoxFut<'a, T> = Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Whether a node made it to the destination completely (so a move may remove its source).
type Done = Result<bool, VfsError>;

impl Engine {
    fn new(
        src_fs: Arc<dyn FileSystem>,
        dest_fs: Arc<dyn FileSystem>,
        follow: bool,
        options: TransferOptions,
    ) -> (Arc<Self>, TransferHandle, mpsc::Receiver<TransferEvent>) {
        let (tx, rx) = mpsc::channel(256);
        let same = !src_fs.instance_key().is_empty() && src_fs.instance_key() == dest_fs.instance_key();
        let cancel = CancellationToken::new();
        let copy = Arc::new(CopyProgress::default());
        let engine = Arc::new(Self {
            src_fs,
            dest_fs,
            same,
            follow,
            options,
            cancel: cancel.clone(),
            copy: copy.clone(),
            items_done: AtomicU64::new(0),
            totals: Mutex::new((0, 0)),
            current: Mutex::new(None),
            retrying: AtomicU32::new(0),
            apply_to_all: Mutex::new(options.on_conflict),
            failed: Mutex::new(Vec::new()),
            undo: Mutex::new(crate::undo::Recorder::new(true)),
            events: tx,
        });
        (engine, TransferHandle { cancel, copy }, rx)
    }

    fn writable(&self) -> Result<&dyn WritableFs, VfsError> {
        self.dest_fs.as_writable().ok_or(VfsError::Unsupported)
    }

    fn add_totals(&self, node: &Node) {
        let (i, b) = node.totals();
        let mut t = self.totals.lock().unwrap();
        *t = (t.0 + i, t.1 + b);
    }

    fn progress(&self) -> Progress {
        let (items_total, bytes_total) = *self.totals.lock().unwrap();
        Progress {
            bytes_done: self.copy.copied.load(Ordering::Relaxed),
            bytes_total,
            items_done: self.items_done.load(Ordering::Relaxed),
            items_total,
            current: self.current.lock().unwrap().clone(),
            retrying: Some(self.retrying.load(Ordering::Relaxed)).filter(|n| *n > 0),
        }
    }

    /// Sends progress every tick until the task ends.
    fn start_ticker(self: &Arc<Self>) -> CancellationToken {
        let stop = CancellationToken::new();
        let (this, s) = (self.clone(), stop.clone());
        IoRuntime::spawn(async move {
            loop {
                tokio::select! {
                    _ = s.cancelled() => break,
                    _ = tokio::time::sleep(TICK) => {}
                }
                if this.events.send(TransferEvent::Progress(this.progress())).await.is_err() {
                    break;
                }
            }
        });
        stop
    }

    async fn fail(&self, source: &VfsUri, dest_dir: Option<&VfsUri>, error: &VfsError) {
        if matches!(error, VfsError::Cancelled) {
            return;
        }
        let item = FailedItem {
            source: source.clone(),
            dest_dir: dest_dir.cloned(),
            error: error.to_string(),
            needs_full_disk_access: matches!(
                error,
                VfsError::PermissionDenied { hint: Some(dusk_vfs::PermissionHint::FullDiskAccess) }
            ),
        };
        tracing::warn!(source = %source.path().to_string_lossy(), error = %item.error, "transfer item failed");
        self.failed.lock().unwrap().push(item.clone());
        let _ = self.events.send(TransferEvent::Failed(item)).await;
    }

    async fn finish(&self, ticker: CancellationToken) {
        ticker.cancel();
        let p = self.progress();
        let summary = Summary {
            cancelled: self.cancel.is_cancelled(),
            failed: std::mem::take(&mut *self.failed.lock().unwrap()),
            items_done: p.items_done,
            bytes_done: p.bytes_done,
            undo: std::mem::take(&mut *self.undo.lock().unwrap()).finish(),
        };
        let _ = self.events.send(TransferEvent::Progress(p)).await;
        let _ = self.events.send(TransferEvent::Finished(summary)).await;
    }

    async fn wait_if_paused(&self) -> Result<(), VfsError> {
        while self.copy.paused.load(Ordering::Relaxed) {
            tokio::select! {
                _ = self.cancel.cancelled() => return Err(VfsError::Cancelled),
                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
        if self.cancel.is_cancelled() { Err(VfsError::Cancelled) } else { Ok(()) }
    }

    // ---- copy & move ------------------------------------------------------------------------

    async fn run_transfer(self: Arc<Self>, kind: TransferKind, sources: Vec<VfsUri>, dest_dir: VfsUri) {
        let ticker = self.start_ticker();
        if self.dest_fs.as_writable().is_none() {
            for s in &sources {
                self.fail(s, Some(&dest_dir), &VfsError::Unsupported).await;
            }
            return self.finish(ticker).await;
        }
        let mut nodes = Vec::new();
        for src in &sources {
            if self.cancel.is_cancelled() {
                break;
            }
            if self.same && is_within(dest_dir.path(), src.path()) && src.parent().as_ref() != Some(&dest_dir) {
                let e = VfsError::Other("a folder can't be copied or moved into itself".into());
                self.fail(src, Some(&dest_dir), &e).await;
                continue;
            }
            // A move within one volume is a rename: no need to look inside folders.
            let shallow = kind == TransferKind::Move && self.same;
            let node = self.scan(src.clone(), Vec::new(), shallow).await;
            self.add_totals(&node);
            nodes.push(node);
        }
        for node in nodes {
            if self.cancel.is_cancelled() {
                break;
            }
            let r = match kind {
                TransferKind::Copy => self.copy_node(node, &dest_dir, None).await,
                TransferKind::Move => self.move_node(node, &dest_dir, None).await,
            };
            if let Err(VfsError::Cancelled) = r {
                break;
            }
        }
        self.finish(ticker).await
    }

    /// Builds the tree to copy. `real` tracks the folders entered through followed symlinks, to
    /// stop loops. `shallow` stops at the top level.
    fn scan(&self, src: VfsUri, real: Vec<VfsPath>, shallow: bool) -> BoxFut<'_, Node> {
        Box::pin(async move {
            let meta = match self.src_fs.metadata(&src, self.cancel.clone()).await {
                Ok(m) => m,
                Err(error) => return Node::Failed { src, error },
            };
            match &meta.kind {
                EntryKind::Symlink { target, target_is_dir } if !self.follow => {
                    let _ = target_is_dir;
                    Node::Link { target: target.clone(), src, meta }
                }
                EntryKind::Symlink { target, target_is_dir } => match target_is_dir {
                    None => Node::Failed { src, error: VfsError::Other("the symlink's target is missing".into()) },
                    Some(false) => Node::File { src, meta },
                    Some(true) => {
                        let resolved = resolve_link(src.path(), target);
                        let inside_self =
                            real.iter().any(|r| is_within(r, &resolved)) || is_within(src.path(), &resolved);
                        if inside_self || real.len() >= MAX_DEPTH {
                            let e =
                                VfsError::Other("symlink loop: the link points at a folder that contains it".into());
                            return Node::Failed { src, error: e };
                        }
                        let mut real = real;
                        real.push(resolved);
                        self.scan_dir(src, meta, real, shallow).await
                    }
                },
                EntryKind::Dir => self.scan_dir(src, meta, real, shallow).await,
                EntryKind::File | EntryKind::Other => Node::File { src, meta },
            }
        })
    }

    async fn scan_dir(&self, src: VfsUri, meta: EntryMeta, real: Vec<VfsPath>, shallow: bool) -> Node {
        if shallow {
            return Node::Dir { src, meta, children: Vec::new() };
        }
        let (tx, mut rx) = mpsc::channel(8);
        let (fs, uri, cancel) = (self.src_fs.clone(), src.clone(), self.cancel.clone());
        let task = IoRuntime::spawn(async move { fs.read_dir(&uri, tx, cancel).await });
        let mut names = Vec::new();
        while let Some(batch) = rx.recv().await {
            names.extend(batch.into_iter().map(|e| e.name));
        }
        if let Ok(Err(error)) = task.await {
            return Node::Failed { src, error };
        }
        names.sort();
        let mut children = Vec::with_capacity(names.len());
        for name in names {
            if self.cancel.is_cancelled() {
                break;
            }
            children.push(self.scan(src.join(&name), real.clone(), false).await);
        }
        Node::Dir { src, meta, children }
    }

    /// Asks about an existing destination item, unless "apply to all" already answered.
    async fn ask(
        &self,
        source: &VfsUri,
        source_meta: &EntryMeta,
        dest: &VfsUri,
        dest_meta: EntryMeta,
    ) -> ConflictChoice {
        if let Some(choice) = *self.apply_to_all.lock().unwrap() {
            return choice;
        }
        let (reply, answer) = oneshot::channel();
        let conflict =
            Conflict { source: source.clone(), source_meta: source_meta.clone(), dest: dest.clone(), dest_meta, reply };
        if self.events.send(TransferEvent::Conflict(conflict)).await.is_err() {
            return ConflictChoice::Cancel;
        }
        let answer = tokio::select! {
            a = answer => a,
            _ = self.cancel.cancelled() => return ConflictChoice::Cancel,
        };
        match answer {
            Ok(a) => {
                if a.apply_to_all {
                    *self.apply_to_all.lock().unwrap() = Some(a.choice);
                }
                a.choice
            }
            Err(_) => ConflictChoice::Cancel,
        }
    }

    /// Where a node goes, after settling any conflict. `None` means skip it.
    /// Returns `(destination, merge_dir, atomic_replace)` where `atomic_replace` means an
    /// existing non-Trash file should be kept untouched until a new temporary copy succeeds.
    async fn destination(
        &self,
        src: &VfsUri,
        meta: &EntryMeta,
        dest_dir: &VfsUri,
        rename_to: Option<VfsPath>,
    ) -> Result<Option<(VfsUri, bool, bool)>, VfsError> {
        let name = rename_to.or_else(|| src.path().file_name()).unwrap_or_default();
        if !is_plain_name(&name) {
            // Every destination is the destination folder plus one plain name, so nothing a
            // source lists can climb out of it (SPEC §4.3), whatever the backend.
            return Err(VfsError::UnsafeArchive(format!(
                "\u{201c}{}\u{201d} isn't a plain file name, so Dusk Commander didn't copy it.",
                name.to_string_lossy()
            )));
        }
        let dest = dest_dir.join(&name);
        let existing = match self.dest_fs.metadata(&dest, self.cancel.clone()).await {
            Ok(m) => m,
            Err(VfsError::NotFound) => return Ok(Some((dest, false, false))),
            Err(e) => return Err(e),
        };
        // Copying an item onto itself makes a copy next to it, like Finder's Duplicate.
        if self.same && &dest == src {
            let free = self.free_name(dest_dir, &name, true).await?;
            return Ok(Some((free, false, false)));
        }
        let src_dir = meta.is_dir_like() && (self.follow || meta.kind == EntryKind::Dir);
        if src_dir && existing.kind == EntryKind::Dir {
            return Ok(Some((dest, true, false))); // merge folders
        }
        let tolerance =
            self.src_fs.capabilities(src).mtime_precision.max(self.dest_fs.capabilities(&dest).mtime_precision);
        let newer = match (meta.modified, existing.modified) {
            (Some(a), Some(b)) => a > b + tolerance,
            _ => false,
        };
        match self.ask(src, meta, &dest, existing.clone()).await {
            ConflictChoice::Cancel => {
                self.cancel.cancel();
                Err(VfsError::Cancelled)
            }
            ConflictChoice::Skip => Ok(None),
            ConflictChoice::OverwriteIfNewer if !newer => Ok(None),
            ConflictChoice::Overwrite | ConflictChoice::OverwriteIfNewer => {
                if !self.dest_fs.capabilities(&dest).supports_trash && !src_dir && existing.kind != EntryKind::Dir {
                    // Destination has no Trash: write to a temp file first, and only remove the
                    // existing file after the new copy has finished (and verified).
                    Ok(Some((dest, false, true)))
                } else {
                    self.remove_for_overwrite(&dest).await?;
                    Ok(Some((dest, false, false)))
                }
            }
            ConflictChoice::Rename => Ok(Some((self.free_name(dest_dir, &name, false).await?, false, false))),
        }
    }

    /// Moves the item being replaced to the Trash (recorded for undo), or deletes it where the
    /// volume has no Trash; the user already chose to overwrite it.
    async fn remove_for_overwrite(&self, dest: &VfsUri) -> Result<(), VfsError> {
        let w = self.writable()?;
        if self.dest_fs.capabilities(dest).supports_trash {
            match w.remove(dest, DeletePolicy::Trash, self.cancel.clone()).await {
                Ok(outcome) => {
                    trash_log::record(dest, outcome.trashed_to.as_ref());
                    self.undo.lock().unwrap().trashed(dest, outcome.trashed_to.as_ref());
                    return Ok(());
                }
                Err(VfsError::Unsupported) => {}
                Err(e) => return Err(e),
            }
        }
        self.undo.lock().unwrap().irreversible();
        w.remove(dest, DeletePolicy::Permanent, self.cancel.clone()).await.map(|_| ())
    }

    /// "name 2.txt", "name 3.txt", … or, for a duplicate in place, "name copy.txt", "name copy 2.txt".
    async fn free_name(&self, dir: &VfsUri, name: &VfsPath, duplicate: bool) -> Result<VfsUri, VfsError> {
        let bytes = name.as_bytes();
        let dot = bytes.iter().rposition(|b| *b == b'.').filter(|&i| i > 0);
        let (stem, ext) = dot.map_or((bytes, &b""[..]), |i| (&bytes[..i], &bytes[i..]));
        for n in 1..10_000u32 {
            let suffix = match (duplicate, n) {
                (true, 1) => " copy".to_string(),
                (true, n) => format!(" copy {n}"),
                (false, 1) => continue,
                (false, n) => format!(" {n}"),
            };
            let candidate = dir.join(&VfsPath::from_bytes([stem, suffix.as_bytes(), ext].concat()));
            match self.dest_fs.metadata(&candidate, self.cancel.clone()).await {
                Err(VfsError::NotFound) => return Ok(candidate),
                Err(e) => return Err(e),
                Ok(_) => {}
            }
        }
        Err(VfsError::AlreadyExists)
    }

    fn skip(&self, node: &Node) {
        let (items, bytes) = node.totals();
        self.items_done.fetch_add(items, Ordering::Relaxed);
        self.copy.copied.fetch_add(bytes, Ordering::Relaxed);
    }

    fn copy_node<'a>(&'a self, node: Node, dest_dir: &'a VfsUri, rename_to: Option<VfsPath>) -> BoxFut<'a, Done> {
        Box::pin(async move {
            self.wait_if_paused().await?;
            if let Node::Failed { src, error } = &node {
                self.fail(src, Some(dest_dir), error).await;
                self.items_done.fetch_add(1, Ordering::Relaxed);
                return Ok(false);
            }
            let src = node.src().clone();
            *self.current.lock().unwrap() = src.path().file_name();
            let meta = match &node {
                Node::File { meta, .. } | Node::Link { meta, .. } | Node::Dir { meta, .. } => meta.clone(),
                Node::Failed { .. } => unreachable!(),
            };
            let (dest, merge, replace_atomic) = match self.destination(&src, &meta, dest_dir, rename_to).await {
                Ok(Some(d)) => d,
                Ok(None) => {
                    self.skip(&node);
                    return Ok(false);
                }
                Err(e) => {
                    self.fail(&src, Some(dest_dir), &e).await;
                    self.skip(&node);
                    return if matches!(e, VfsError::Cancelled) { Err(e) } else { Ok(false) };
                }
            };
            let r = match node {
                Node::Dir { children, meta, .. } => {
                    let created = if merge {
                        Ok(())
                    } else {
                        let r = self.writable()?.create_dir(&dest, false, self.cancel.clone()).await;
                        if r.is_ok() {
                            self.undo.lock().unwrap().created(&dest);
                        }
                        r
                    };
                    match created {
                        Err(e) => Err(e),
                        Ok(()) => {
                            self.items_done.fetch_add(1, Ordering::Relaxed);
                            let mut all = true;
                            for child in children {
                                all &= self.copy_node(child, &dest, None).await?;
                            }
                            if !merge {
                                self.copy_times(&dest, &meta).await;
                            }
                            return Ok(all);
                        }
                    }
                }
                Node::Link { target, .. } => {
                    if replace_atomic {
                        self.remove_for_overwrite(&dest).await?;
                    }
                    self.copy_link(&src, &dest, &target).await
                }
                Node::File { meta, .. } => self.copy_file(&src, &dest, &meta, replace_atomic).await,
                Node::Failed { .. } => unreachable!(),
            };
            self.items_done.fetch_add(1, Ordering::Relaxed);
            if r.is_ok() {
                self.undo.lock().unwrap().created(&dest);
            }
            match r {
                Ok(()) => Ok(true),
                Err(VfsError::Cancelled) => Err(VfsError::Cancelled),
                Err(e) => {
                    self.fail(&src, Some(dest_dir), &e).await;
                    Ok(false)
                }
            }
        })
    }

    async fn copy_link(&self, src: &VfsUri, dest: &VfsUri, target: &VfsPath) -> Result<(), VfsError> {
        let w = self.writable()?;
        if self.same {
            match w.copy_within(src, dest, CopyPolicy::default(), self.copy.clone(), self.cancel.clone()).await {
                Err(VfsError::Unsupported) => {}
                r => return r.map(|_| ()),
            }
        }
        if !self.dest_fs.capabilities(dest).symlinks {
            return Err(VfsError::Other("the destination can't store symlinks".into()));
        }
        w.create_symlink(dest, target, self.cancel.clone()).await
    }

    async fn copy_file(
        &self,
        src: &VfsUri,
        dest: &VfsUri,
        meta: &EntryMeta,
        replace_atomic: bool,
    ) -> Result<(), VfsError> {
        let w = self.writable()?;
        // With atomic writes (or non-Trash overwrite), data goes to a hidden name next to `dest` first.
        let staged = self.options.atomic || replace_atomic;
        let target = if staged { temp_name(dest) } else { dest.clone() };
        let created = AtomicBool::new(false);
        let before = self.copy.copied.load(Ordering::Relaxed);
        let mut r = self.copy_data(src, &target, w, meta, &created).await;
        if r.is_ok() && self.options.verify {
            r = self.verify(src, &target).await;
        }
        if r.is_ok()
            && !src.is_local()
            && let Some(local_dest) = target.local_path().map(std::path::Path::to_path_buf)
        {
            let src_u = src.clone();
            let _ =
                IoRuntime::spawn_blocking(move || crate::launch::apply_quarantine(&src_u, &local_dest, false)).await;
        }
        if r.is_ok() && target != *dest {
            if replace_atomic {
                r = self.remove_for_overwrite(dest).await;
            }
            if r.is_ok() {
                r = w.rename(&target, dest, self.cancel.clone()).await;
            }
        }
        if let Err(e) = r {
            // Partial bytes no longer count; remove only what we created (never a pre-existing `dest`).
            let after = self.copy.copied.load(Ordering::Relaxed);
            self.copy.copied.fetch_sub(after.saturating_sub(before), Ordering::Relaxed);
            if created.load(Ordering::Relaxed) || staged {
                let _ = w.remove(&target, DeletePolicy::Permanent, CancellationToken::new()).await;
            }
            return Err(e);
        }
        Ok(())
    }

    /// One file's bytes (and metadata) at `dest`: `copy_within` on the same file system,
    /// otherwise streamed, retried after a dropped connection.
    async fn copy_data(
        &self,
        src: &VfsUri,
        dest: &VfsUri,
        w: &dyn WritableFs,
        meta: &EntryMeta,
        created: &AtomicBool,
    ) -> Result<(), VfsError> {
        if self.same {
            let policy = CopyPolicy { follow_symlinks: self.follow, ..self.options.copy };
            match w.copy_within(src, dest, policy, self.copy.clone(), self.cancel.clone()).await {
                Err(VfsError::Unsupported) => {}
                Ok(_) => {
                    created.store(true, Ordering::Relaxed);
                    return Ok(());
                }
                Err(e) => return Err(e),
            }
        }
        let before = self.copy.copied.load(Ordering::Relaxed);
        let mut attempt = 0;
        let r = loop {
            // A retry replaces the partial file this task wrote; the first attempt never
            // replaces anything.
            let r = self.stream(src, dest, w, attempt > 0, created).await;
            match r {
                Err(e) if e.is_retryable() && attempt < RETRIES => {
                    let after = self.copy.copied.load(Ordering::Relaxed);
                    self.copy.copied.fetch_sub(after.saturating_sub(before), Ordering::Relaxed);
                    attempt += 1;
                    self.retrying.store(attempt, Ordering::Relaxed);
                    tracing::info!(attempt, error = %e, "connection lost; retrying");
                    let wait = Duration::from_secs(1 << (attempt - 1));
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = self.cancel.cancelled() => {
                            self.retrying.store(0, Ordering::Relaxed);
                            break Err(VfsError::Cancelled);
                        }
                    }
                }
                r => {
                    self.retrying.store(0, Ordering::Relaxed);
                    break r;
                }
            }
        };
        r?;
        self.copy_times(dest, meta).await;
        Ok(())
    }

    /// Verified writes (SPEC §2.2): the copy's blake3 hash must match the source's.
    async fn verify(&self, src: &VfsUri, dest: &VfsUri) -> Result<(), VfsError> {
        let (a, b) = tokio::try_join!(self.hash(&*self.src_fs, src), self.hash(&*self.dest_fs, dest))?;
        if a == b {
            Ok(())
        } else {
            tracing::warn!("verification failed: the copy differs from the source");
            Err(VfsError::Other("verification failed: the copy differs from the source".into()))
        }
    }

    async fn hash(&self, fs: &dyn FileSystem, uri: &VfsUri) -> Result<blake3::Hash, VfsError> {
        let io = |e: std::io::Error| VfsError::Other(Box::new(e));
        let mut reader = fs.open_read(uri, self.cancel.clone()).await?;
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; CHUNK];
        loop {
            self.wait_if_paused().await?;
            let n = tokio::select! {
                r = reader.read(&mut buf) => r.map_err(io)?,
                _ = self.cancel.cancelled() => return Err(VfsError::Cancelled),
            };
            if n == 0 {
                return Ok(hasher.finalize());
            }
            hasher.update(&buf[..n]);
        }
    }

    async fn stream(
        &self,
        src: &VfsUri,
        dest: &VfsUri,
        w: &dyn WritableFs,
        retry: bool,
        created: &AtomicBool,
    ) -> Result<(), VfsError> {
        let io = |e: std::io::Error| VfsError::Other(Box::new(e));
        let mut reader = self.src_fs.open_read(src, self.cancel.clone()).await?;
        let mut writer = w.open_write(dest, WriteOptions { create_new: !retry }, self.cancel.clone()).await?;
        created.store(true, Ordering::Relaxed);
        let mut buf = vec![0u8; CHUNK];
        loop {
            self.wait_if_paused().await?;
            let n = tokio::select! {
                r = reader.read(&mut buf) => r.map_err(io)?,
                _ = self.cancel.cancelled() => return Err(VfsError::Cancelled),
            };
            if n == 0 {
                break;
            }
            tokio::select! {
                r = writer.write_all(&buf[..n]) => r.map_err(io)?,
                _ = self.cancel.cancelled() => return Err(VfsError::Cancelled),
            }
            self.copy.copied.fetch_add(n as u64, Ordering::Relaxed);
        }
        writer.shutdown().await.map_err(io)
    }

    /// Basic metadata policy (SPEC §2.2, M2): modification time always, permissions where both
    /// sides have them. `copy_within` already preserves more.
    async fn copy_times(&self, dest: &VfsUri, meta: &EntryMeta) {
        let posix = self.dest_fs.capabilities(dest).posix_permissions && self.options.copy.permissions;
        let update = MetadataUpdate { modified: meta.modified, permissions: meta.permissions.filter(|_| posix) };
        if let Ok(w) = self.writable()
            && let Err(e) = w.set_metadata(dest, &update, self.cancel.clone()).await
        {
            tracing::debug!(error = %e, "could not copy metadata");
        }
    }

    fn move_node<'a>(&'a self, node: Node, dest_dir: &'a VfsUri, rename_to: Option<VfsPath>) -> BoxFut<'a, Done> {
        Box::pin(async move {
            if !self.same {
                return self.move_by_copy(node, dest_dir, rename_to).await;
            }
            self.wait_if_paused().await?;
            if let Node::Failed { src, error } = &node {
                self.fail(src, Some(dest_dir), error).await;
                return Ok(false);
            }
            let src = node.src().clone();
            if src.parent().as_ref() == Some(dest_dir) && rename_to.is_none() {
                self.skip(&node);
                return Ok(true); // already there
            }
            *self.current.lock().unwrap() = src.path().file_name();
            let meta = match &node {
                Node::File { meta, .. } | Node::Link { meta, .. } | Node::Dir { meta, .. } => meta.clone(),
                Node::Failed { .. } => unreachable!(),
            };
            let (dest, merge, replace_atomic) = match self.destination(&src, &meta, dest_dir, rename_to).await {
                Ok(Some(d)) => d,
                Ok(None) => {
                    self.skip(&node);
                    return Ok(false);
                }
                Err(e) => {
                    self.fail(&src, Some(dest_dir), &e).await;
                    return if matches!(e, VfsError::Cancelled) { Err(e) } else { Ok(false) };
                }
            };
            if merge {
                // Both are folders: move the children in one by one, then drop the empty source.
                let children = match self.scan(src.clone(), Vec::new(), false).await {
                    Node::Dir { children, .. } => children,
                    other => vec![other],
                };
                let mut all = true;
                for child in children {
                    let child = match child {
                        Node::Dir { src, meta, .. } => Node::Dir { src, meta, children: Vec::new() },
                        other => other,
                    };
                    all &= self.move_node(child, &dest, None).await?;
                }
                if all {
                    let _ = self.writable()?.remove_empty_dir(&src, self.cancel.clone()).await;
                }
                self.items_done.fetch_add(1, Ordering::Relaxed);
                return Ok(all);
            }
            if replace_atomic {
                // Atomic replace isn't needed for a rename unless overwriting a non-Trash target;
                // remove the old destination right before renaming into place.
                if let Err(e) = self.remove_for_overwrite(&dest).await {
                    self.fail(&src, Some(dest_dir), &e).await;
                    return Ok(false);
                }
            }
            match self.writable()?.rename(&src, &dest, self.cancel.clone()).await {
                Ok(()) => {
                    self.undo.lock().unwrap().moved(&src, &dest);
                    self.skip(&node);
                    Ok(true)
                }
                Err(VfsError::Unsupported) => {
                    // Another volume: copy, then remove what was copied.
                    let node = self.scan(src.clone(), Vec::new(), false).await;
                    // Count the full tree, and settle the shallow count made before.
                    self.add_totals(&node);
                    self.items_done.fetch_add(1, Ordering::Relaxed);
                    let name = dest.path().file_name();
                    self.move_by_copy(node, dest_dir, name).await
                }
                Err(VfsError::Cancelled) => Err(VfsError::Cancelled),
                Err(e) => {
                    self.fail(&src, Some(dest_dir), &e).await;
                    Ok(false)
                }
            }
        })
    }

    /// A move across file systems: copy each item, then remove its source once it arrived.
    /// Folders are removed only when everything inside them moved.
    fn move_by_copy<'a>(&'a self, node: Node, dest_dir: &'a VfsUri, rename_to: Option<VfsPath>) -> BoxFut<'a, Done> {
        Box::pin(async move {
            let src = node.src().clone();
            let is_dir = matches!(node, Node::Dir { .. });
            let done = if is_dir {
                let Node::Dir { src, meta, children } = node else { unreachable!() };
                // Create (or merge into) the folder, then move each child.
                let probe = Node::Dir { src: src.clone(), meta: meta.clone(), children: Vec::new() };
                if !self.copy_node(probe, dest_dir, rename_to.clone()).await? {
                    // Skipped or failed: leave the source alone.
                    let (i, b) = Node::Dir { src, meta, children }.totals();
                    self.items_done.fetch_add(i.saturating_sub(1), Ordering::Relaxed);
                    self.copy.copied.fetch_add(b, Ordering::Relaxed);
                    return Ok(false);
                }
                let name = rename_to.or_else(|| src.path().file_name()).unwrap_or_default();
                let dest = dest_dir.join(&name);
                let mut all = true;
                for child in children {
                    all &= self.move_by_copy(child, &dest, None).await?;
                }
                all
            } else {
                self.copy_node(node, dest_dir, rename_to).await?
            };
            if done {
                // The source fs is the one to remove from (it may differ from the destination's).
                self.undo.lock().unwrap().irreversible();
                if let Some(w) = self.src_fs.as_writable()
                    && let Err(e) = w.remove(&src, DeletePolicy::Permanent, self.cancel.clone()).await
                {
                    self.fail(&src, None, &e).await;
                    return Ok(false);
                }
            }
            Ok(done)
        })
    }

    // ---- delete -----------------------------------------------------------------------------

    async fn run_delete(self: Arc<Self>, uris: Vec<VfsUri>, policy: DeletePolicy) {
        let ticker = self.start_ticker();
        *self.totals.lock().unwrap() = (uris.len() as u64, 0);
        let Some(w) = self.src_fs.as_writable() else {
            for u in &uris {
                self.fail(u, None, &VfsError::Unsupported).await;
            }
            return self.finish(ticker).await;
        };
        for uri in uris {
            if self.wait_if_paused().await.is_err() {
                break;
            }
            *self.current.lock().unwrap() = uri.path().file_name();
            match w.remove(&uri, policy, self.cancel.clone()).await {
                Ok(outcome) => {
                    if policy == DeletePolicy::Trash {
                        trash_log::record(&uri, outcome.trashed_to.as_ref());
                        self.undo.lock().unwrap().trashed(&uri, outcome.trashed_to.as_ref());
                    } else {
                        self.undo.lock().unwrap().irreversible();
                    }
                }
                Err(VfsError::Cancelled) => break,
                Err(VfsError::Unsupported) if policy == DeletePolicy::Trash => {
                    let e = VfsError::Other("this volume has no Trash; delete permanently instead".into());
                    self.fail(&uri, None, &e).await;
                }
                Err(e) => self.fail(&uri, None, &e).await,
            }
            self.items_done.fetch_add(1, Ordering::Relaxed);
        }
        self.finish(ticker).await
    }
}

/// One path component: not empty, `.` or `..`, and without `/` or NUL.
fn is_plain_name(name: &VfsPath) -> bool {
    let b = name.as_bytes();
    !b.is_empty() && b != b"." && b != b".." && !b.contains(&b'/') && !b.contains(&0)
}

/// `.name.duskc-<random>` next to `dest`: hidden, and unlikely to clash.
fn temp_name(dest: &VfsUri) -> VfsUri {
    let name = dest.path().file_name().map(|n| n.as_bytes().to_vec()).unwrap_or_default();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let tag = format!(".duskc-{:08x}", nanos ^ std::process::id().rotate_left(16));
    let tmp = [b".".as_slice(), &name, tag.as_bytes()].concat();
    dest.parent().unwrap_or_else(|| dest.clone()).join(&VfsPath::from_bytes(tmp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_links_and_containment() {
        let p = |s: &str| VfsPath::from_bytes(s);
        assert_eq!(resolve_link(&p("/a/b/link"), &p("../c")), p("/a/c"));
        assert_eq!(resolve_link(&p("/a/b/link"), &p("/x/./y")), p("/x/y"));
        assert!(is_within(&p("/a/b/c"), &p("/a/b")));
        assert!(is_within(&p("/a/b"), &p("/a/b")));
        assert!(!is_within(&p("/a/bc"), &p("/a/b")));
    }
}
