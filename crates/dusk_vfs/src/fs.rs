use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{DirEntry, EntryMeta, VfsError, VfsPath, VfsUri};

pub type DirBatchSender = mpsc::Sender<Vec<DirEntry>>;

#[derive(Debug, Clone, Copy)]
pub struct VfsCapabilities {
    pub seekable_read: bool,
    pub atomic_rename: bool,
    pub case_sensitive: bool,
    pub symlinks: bool,
    pub posix_permissions: bool,
    pub supports_trash: bool,
    pub mtime_precision: Duration,
}

/// Read access to one kind of location (SPEC §4.2). Every call takes a
/// `CancellationToken` and must stop promptly once it is cancelled.
#[async_trait::async_trait]
pub trait FileSystem: Send + Sync {
    /// Capabilities may vary per location (an exFAT stick vs. the APFS system volume).
    fn capabilities(&self, uri: &VfsUri) -> VfsCapabilities;

    /// Two file systems with the same non-empty key are one instance: the transfer engine
    /// may use `rename` and `copy_within` between them.
    fn instance_key(&self) -> &str {
        ""
    }

    /// A note for the pane when listings here are partial (a stopped container lists only
    /// what changed since its image). `None` normally.
    fn listing_note(&self, _uri: &VfsUri) -> Option<String> {
        None
    }

    async fn metadata(&self, uri: &VfsUri, cancel: CancellationToken) -> Result<EntryMeta, VfsError>;

    /// Streams directory entries in batches so very large folders render progressively.
    /// Returns once the listing is complete, failed, or was cancelled.
    async fn read_dir(&self, uri: &VfsUri, tx: DirBatchSender, cancel: CancellationToken) -> Result<(), VfsError>;

    async fn open_read(
        &self,
        uri: &VfsUri,
        cancel: CancellationToken,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, VfsError>;

    /// Random-access read. Returns `Unsupported` when `!capabilities().seekable_read`.
    async fn read_range(&self, uri: &VfsUri, range: Range<u64>, cancel: CancellationToken) -> Result<Bytes, VfsError>;

    fn as_writable(&self) -> Option<&dyn WritableFs> {
        None
    }

    fn as_watchable(&self) -> Option<&dyn WatchableFs> {
        None
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WriteOptions {
    /// Fail with `AlreadyExists` instead of replacing an existing file.
    pub create_new: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeletePolicy {
    /// Move to the OS trash. Fails with `Unsupported` where `!supports_trash`.
    Trash,
    /// Remove for good, recursively for folders.
    Permanent,
}

#[derive(Debug, Clone, Default)]
pub struct RemoveOutcome {
    /// Where a trashed item ended up, when the backend can tell (SPEC §2.2, kept for undo).
    pub trashed_to: Option<VfsUri>,
}

#[derive(Debug, Clone, Default)]
pub struct MetadataUpdate {
    pub modified: Option<SystemTime>,
    pub permissions: Option<u32>,
}

/// How a copy treats links and metadata (SPEC §2.2 Copy Metadata Policy). The modification
/// time is always kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyPolicy {
    /// Copy what a symlink points at instead of the link itself.
    pub follow_symlinks: bool,
    /// Clone on APFS (copy-on-write: instant, no extra space) where the volume allows. Only
    /// when every kind of metadata is kept, since a clone carries all of it.
    pub clone: bool,
    /// POSIX mode bits; when off, copied files get `0644` (folders `0755`).
    pub permissions: bool,
    /// Extended attributes (other than Finder tags, which `tags` decides).
    pub xattrs: bool,
    pub acls: bool,
    /// Finder tags (`com.apple.metadata:_kMDItemUserTags`).
    pub tags: bool,
}

impl Default for CopyPolicy {
    fn default() -> Self {
        Self { follow_symlinks: false, clone: true, permissions: true, xattrs: true, acls: true, tags: true }
    }
}

impl CopyPolicy {
    /// Everything is kept, so a clone (which keeps everything) is allowed.
    pub fn keeps_all(&self) -> bool {
        self.permissions && self.xattrs && self.acls && self.tags
    }
}

/// The extended attribute holding Finder tags.
pub const TAGS_XATTR: &str = "com.apple.metadata:_kMDItemUserTags";

/// Shared between the transfer engine and a backend's copy: the backend adds the bytes it
/// has copied, and waits while `paused` is set.
#[derive(Debug, Default)]
pub struct CopyProgress {
    pub copied: AtomicU64,
    pub paused: AtomicBool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TransferOutcome {
    pub bytes: u64,
}

/// Write access (SPEC §4.2). Copies and moves between file systems go through
/// `dusk_core::TransferEngine`, which only uses these primitives.
#[async_trait::async_trait]
pub trait WritableFs: FileSystem {
    async fn open_write(
        &self,
        uri: &VfsUri,
        opts: WriteOptions,
        cancel: CancellationToken,
    ) -> Result<Box<dyn AsyncWrite + Send + Unpin>, VfsError>;

    async fn create_dir(&self, uri: &VfsUri, recursive: bool, cancel: CancellationToken) -> Result<(), VfsError>;

    /// Creates a symlink at `uri` that points at `target` (stored as given, not resolved).
    async fn create_symlink(&self, uri: &VfsUri, target: &VfsPath, cancel: CancellationToken) -> Result<(), VfsError>;

    /// Renames within this file system. Never replaces: fails with `AlreadyExists` if `to`
    /// exists (a case-only rename of the same item is allowed), and with `Unsupported` when
    /// `from` and `to` are on different volumes.
    async fn rename(&self, from: &VfsUri, to: &VfsUri, cancel: CancellationToken) -> Result<(), VfsError>;

    async fn remove(
        &self,
        uri: &VfsUri,
        policy: DeletePolicy,
        cancel: CancellationToken,
    ) -> Result<RemoveOutcome, VfsError>;

    /// Removes a folder only if it is empty (atomic `rmdir`). Used after a folder merge-move
    /// so files arriving concurrently in the source folder are never deleted.
    async fn remove_empty_dir(&self, uri: &VfsUri, cancel: CancellationToken) -> Result<(), VfsError> {
        let _ = (uri, cancel);
        Err(VfsError::Unsupported)
    }

    async fn set_metadata(
        &self,
        uri: &VfsUri,
        meta: &MetadataUpdate,
        cancel: CancellationToken,
    ) -> Result<(), VfsError>;

    /// Same-file-system copy of one file or symlink (never a folder). Fails with
    /// `AlreadyExists` if `to` exists, and with `Unsupported` to make the engine stream instead.
    /// A cancelled or failed copy leaves nothing at `to`.
    async fn copy_within(
        &self,
        from: &VfsUri,
        to: &VfsUri,
        policy: CopyPolicy,
        progress: Arc<CopyProgress>,
        cancel: CancellationToken,
    ) -> Result<TransferOutcome, VfsError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEvent {
    /// Entries in the watched folder changed. `names` may be empty when the source can't tell.
    Changed { names: Vec<VfsPath> },
    /// Too much happened to track (event storm, dropped events): rescan the whole folder.
    Rescan,
}

/// Change notifications for one folder (SPEC §2.2 Live Directory Watching).
#[async_trait::async_trait]
pub trait WatchableFs: FileSystem {
    /// Watches the direct children of `uri` and sends events until `cancel` fires or the
    /// receiver is dropped.
    async fn watch(
        &self,
        uri: &VfsUri,
        tx: mpsc::Sender<WatchEvent>,
        cancel: CancellationToken,
    ) -> Result<(), VfsError>;
}
