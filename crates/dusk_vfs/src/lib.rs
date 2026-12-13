//! Dusk Commander's virtual file system layer (SPEC §4.2).
//!
//! UI code never touches `std::fs`: every listing and read goes through a [`FileSystem`].
//! [`LocalFs`] is readable, writable and watchable; [`ArchiveFs`] mounts archives read-only;
//! [`SftpFs`] reaches remote folders through the system `ssh`; [`Vfs`] dispatches each URI to
//! its backend. Other backends (Git trees, containers) arrive in their own milestones.

mod archive;
mod error;
mod fs;
mod local;
mod local_watch;
mod local_write;
mod meta;
mod path;
mod sftp;
mod uri;
mod vfs;

pub use archive::{ArchiveFs, IndexProgress};
pub use error::{BoxError, PermissionHint, VfsError};
pub use fs::{
    CopyPolicy, CopyProgress, DeletePolicy, DirBatchSender, FileSystem, MetadataUpdate, RemoveOutcome, TAGS_XATTR,
    TransferOutcome, VfsCapabilities, WatchEvent, WatchableFs, WritableFs, WriteOptions,
};
pub use local::LocalFs;
pub use meta::{DirEntry, EntryKind, EntryMeta};
pub use path::VfsPath;
pub use sftp::{ConnState, SftpFs, SftpHost, SshOptions, ssh_args};
pub use uri::{ArchiveFormat, DockerKind, UriParseError, VfsUri, valid_docker_name, valid_ssh_host};
pub use vfs::{BackendProvider, Vfs};

pub use tokio_util::sync::CancellationToken;
