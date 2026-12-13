//! Token Counter (SPEC §2.6, M5): an estimate of how many LLM tokens a selection would take,
//! counted with `o200k_base` off the UI thread.
//!
//! Guards: folders honor `.gitignore` / `.ignore` (local folders only) and never enter `.git`;
//! binary files are recognized by their first bytes and skipped; dataless iCloud / FileProvider
//! files are skipped without reading them (reading would download them); a file over the
//! per-file cap, or any file once the total cap has been read, is estimated from its size
//! instead of being tokenized.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dusk_core::IoRuntime;
use dusk_vfs::{CancellationToken, EntryKind, FileSystem, VfsUri};
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

/// Bytes sniffed to tell binary from text.
pub(crate) const SNIFF: usize = 8 * 1024;
/// The size-based estimate used past the caps: about four bytes per token for code and prose.
pub const BYTES_PER_TOKEN: u64 = 4;
/// Files read at the same time.
pub(crate) const PARALLEL: usize = 8;
/// A folder walk stops after this many files; the estimate says it is incomplete.
const MAX_FILES: usize = 200_000;
/// How often progress is published while counting.
const PROGRESS_EVERY: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenLimits {
    /// Larger files are estimated from their size.
    pub file_cap: u64,
    /// After this many bytes have been read, the rest is estimated from size.
    pub total_cap: u64,
}

impl Default for TokenLimits {
    fn default() -> Self {
        Self { file_cap: 5 << 20, total_cap: 50 << 20 }
    }
}

/// What to count: a file, or a folder to walk.
#[derive(Debug, Clone)]
pub struct Target {
    pub uri: VfsUri,
    pub is_dir: bool,
}

/// The running or final result. Every number is an estimate: target models use different
/// tokenizers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenEstimate {
    /// Text files counted (tokenized or estimated from size).
    pub files: u64,
    /// Bytes of those files.
    pub bytes: u64,
    pub tokens: u64,
    /// Of `files`, how many were estimated from their size (over a cap).
    pub from_size: u64,
    pub binary: u64,
    /// Dataless iCloud / FileProvider files, not read.
    pub in_cloud: u64,
    pub unreadable: u64,
    /// The walk stopped at its file limit.
    pub truncated: bool,
    /// Counting finished (not cancelled, nothing left).
    pub complete: bool,
}

/// Tokens in `text` with `o200k_base`.
pub fn count_tokens(text: &str) -> usize {
    tiktoken_rs::o200k_base_singleton().encode_ordinary(text).len()
}

/// Binary by content: a NUL byte or a well-known binary signature at the start.
pub fn looks_binary(head: &[u8]) -> bool {
    const MAGIC: &[&[u8]] = &[
        b"%PDF-",
        b"PK\x03\x04",
        b"\x89PNG",
        b"GIF8",
        b"\xFF\xD8\xFF",
        b"\x7FELF",
        b"\xCF\xFA\xED\xFE",
        b"\xCA\xFE\xBA\xBE",
        b"\x1F\x8B",
        b"BZh",
        b"\xFD7zXZ",
        b"7z\xBC\xAF",
        b"\x28\xB5\x2F\xFD",
        b"Rar!",
        b"\x00asm",
        b"SQLite format 3",
        b"bplist",
        b"RIFF",
        b"OggS",
        b"fLaC",
        b"ID3",
        b"wOFF",
        b"wOF2",
    ];
    MAGIC.iter().any(|m| head.starts_with(m)) || head.contains(&0)
}

pub(crate) struct FileItem {
    pub uri: VfsUri,
    pub size: u64,
    pub dataless: bool,
}

enum Counted {
    Text { bytes: u64, tokens: u64, from_size: bool },
    Binary,
    Unreadable,
}

/// Starts counting `targets`; the receiver sees progress and then the result with
/// `complete = true`. Cancel to stop (the last value then stays incomplete).
pub fn estimate(
    fs: Arc<dyn FileSystem>,
    targets: Vec<Target>,
    limits: TokenLimits,
    cancel: CancellationToken,
) -> watch::Receiver<TokenEstimate> {
    let (tx, rx) = watch::channel(TokenEstimate::default());
    IoRuntime::spawn(async move {
        let (files, truncated) = collect(&fs, targets, true, &cancel).await;
        let mut est = TokenEstimate { truncated, ..Default::default() };
        let mut read_left = limits.total_cap;
        let mut set: JoinSet<Counted> = JoinSet::new();
        let mut published = Instant::now();
        for f in files {
            if cancel.is_cancelled() {
                return;
            }
            if f.dataless {
                est.in_cloud += 1;
                continue;
            }
            let read_whole = f.size <= limits.file_cap && f.size <= read_left;
            if read_whole {
                read_left -= f.size;
            }
            while set.len() >= PARALLEL {
                if let Some(Ok(c)) = set.join_next().await {
                    add(&mut est, c);
                }
            }
            set.spawn(count_file(fs.clone(), f.uri, f.size, read_whole, cancel.clone()));
            if published.elapsed() >= PROGRESS_EVERY {
                published = Instant::now();
                let _ = tx.send(est.clone());
            }
        }
        while let Some(joined) = set.join_next().await {
            if let Ok(c) = joined {
                add(&mut est, c);
            }
        }
        if cancel.is_cancelled() {
            return;
        }
        est.complete = true;
        let _ = tx.send(est);
    });
    rx
}

fn add(est: &mut TokenEstimate, c: Counted) {
    match c {
        Counted::Text { bytes, tokens, from_size } => {
            est.files += 1;
            est.bytes += bytes;
            est.tokens += tokens;
            est.from_size += from_size as u64;
        }
        Counted::Binary => est.binary += 1,
        Counted::Unreadable => est.unreadable += 1,
    }
}

async fn count_file(
    fs: Arc<dyn FileSystem>,
    uri: VfsUri,
    size: u64,
    read_whole: bool,
    cancel: CancellationToken,
) -> Counted {
    let Ok(reader) = fs.open_read(&uri, cancel.clone()).await else { return Counted::Unreadable };
    let limit = if read_whole { size.max(SNIFF as u64) } else { SNIFF as u64 };
    let mut buf = Vec::with_capacity(limit.min(size.max(1)) as usize);
    if reader.take(limit).read_to_end(&mut buf).await.is_err() {
        return Counted::Unreadable;
    }
    if looks_binary(&buf[..buf.len().min(SNIFF)]) {
        return Counted::Binary;
    }
    if !read_whole {
        return Counted::Text { bytes: size, tokens: size.div_ceil(BYTES_PER_TOKEN), from_size: true };
    }
    let bytes = buf.len() as u64;
    let tokens = IoRuntime::spawn_blocking(move || count_tokens(&String::from_utf8_lossy(&buf)) as u64)
        .await
        .unwrap_or(bytes.div_ceil(BYTES_PER_TOKEN));
    Counted::Text { bytes, tokens, from_size: false }
}

/// The files under `targets`, at most [`MAX_FILES`]. `respect_ignore` honors `.gitignore`,
/// `.ignore` and Git excludes in local folders; `.git` itself is always left out.
pub(crate) async fn collect(
    fs: &Arc<dyn FileSystem>,
    targets: Vec<Target>,
    respect_ignore: bool,
    cancel: &CancellationToken,
) -> (Vec<FileItem>, bool) {
    let mut out = Vec::new();
    for t in targets {
        if cancel.is_cancelled() || out.len() >= MAX_FILES {
            break;
        }
        if !t.is_dir {
            if let Ok(meta) = fs.metadata(&t.uri, cancel.clone()).await
                && meta.kind == EntryKind::File
            {
                out.push(FileItem { size: meta.size.unwrap_or(0), dataless: meta.dataless, uri: t.uri });
            }
            continue;
        }
        let room = MAX_FILES - out.len();
        match t.uri.local_path().map(Path::to_path_buf) {
            Some(root) => {
                let cancel = cancel.clone();
                if let Ok(found) =
                    IoRuntime::spawn_blocking(move || walk_local(&root, room, respect_ignore, &cancel)).await
                {
                    out.extend(found);
                }
            }
            None => walk_vfs(fs, t.uri, room, cancel, &mut out).await,
        }
    }
    let truncated = out.len() >= MAX_FILES;
    (out, truncated)
}

/// A local folder, honoring ignore files (if asked) and skipping `.git`.
fn walk_local(root: &Path, limit: usize, respect_ignore: bool, cancel: &CancellationToken) -> Vec<FileItem> {
    use std::os::macos::fs::MetadataExt;
    const SF_DATALESS: u32 = 0x4000_0000;
    let mut out = Vec::new();
    let walk = ignore::WalkBuilder::new(root)
        .hidden(false)
        .ignore(respect_ignore)
        .git_ignore(respect_ignore)
        .git_global(respect_ignore)
        .git_exclude(respect_ignore)
        .parents(respect_ignore)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build();
    for entry in walk {
        if cancel.is_cancelled() || out.len() >= limit {
            break;
        }
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Ok(md) = entry.metadata() else { continue };
        out.push(FileItem {
            uri: VfsUri::local(entry.path()),
            size: md.len(),
            dataless: md.st_flags() & SF_DATALESS != 0,
        });
    }
    out
}

/// A folder in any other file system (archives), breadth first.
async fn walk_vfs(
    fs: &Arc<dyn FileSystem>,
    root: VfsUri,
    limit: usize,
    cancel: &CancellationToken,
    out: &mut Vec<FileItem>,
) {
    let start = out.len();
    let mut queue = vec![root];
    while let Some(dir) = queue.pop() {
        if cancel.is_cancelled() || out.len() - start >= limit {
            return;
        }
        let (tx, mut rx) = mpsc::channel(16);
        let fs2 = fs.clone();
        let (d2, c2) = (dir.clone(), cancel.clone());
        let listing = tokio::spawn(async move { fs2.read_dir(&d2, tx, c2).await });
        while let Some(batch) = rx.recv().await {
            for e in batch {
                let uri = dir.join(&e.name);
                match e.meta.kind {
                    EntryKind::Dir if e.name.as_bytes() != b".git" => queue.push(uri),
                    EntryKind::File if out.len() - start < limit => {
                        out.push(FileItem { uri, size: e.meta.size.unwrap_or(0), dataless: e.meta.dataless })
                    }
                    _ => {}
                }
            }
        }
        let _ = listing.await;
    }
}
