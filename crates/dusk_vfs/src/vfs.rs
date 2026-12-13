//! `Vfs`: one entry point for every kind of location. Reads are dispatched to the backend
//! that owns a URI (`LocalFs`, `ArchiveFs`); for writing and watching, callers take the
//! backend itself with [`Vfs::backend`], since only some locations support them.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use bytes::Bytes;
use tokio::io::AsyncRead;
use tokio_util::sync::CancellationToken;

use crate::archive::{ArchiveFs, IndexProgress};
use crate::{
    DirBatchSender, EntryMeta, FileSystem, LocalFs, SftpFs, SshOptions, VfsCapabilities, VfsError, VfsPath, VfsUri,
};

pub struct Vfs {
    local: Arc<LocalFs>,
    archives: Arc<ArchiveFs>,
    sftp: Arc<SftpFs>,
    docker: Arc<std::sync::OnceLock<Arc<dyn BackendProvider>>>,
    /// `git-tree://` (SPEC §2.4), from `dusk_git`.
    git: Arc<std::sync::OnceLock<Arc<dyn FileSystem>>>,
}

/// Backends that live in other crates (Docker, SPEC §2.5): `dusk_vfs` can't depend on them,
/// so the app registers them at startup with [`Vfs::set_docker`].
pub trait BackendProvider: Send + Sync {
    /// The file system for a location of this provider's kind.
    fn backend(&self, uri: &VfsUri) -> Arc<dyn FileSystem>;

    /// Progress of preparing a location that takes a while to open (exporting an image).
    fn progress(&self, _uri: &VfsUri) -> Option<IndexProgress> {
        None
    }
}

impl Vfs {
    /// `scratch` is where archives nested in archives (or on remote hosts) are copied, up to
    /// `scratch_limit` bytes.
    pub fn new(scratch: PathBuf, scratch_limit: u64) -> Arc<Self> {
        Self::with_ssh(scratch, scratch_limit, SshOptions::default())
    }

    pub fn with_ssh(scratch: PathBuf, scratch_limit: u64, ssh: SshOptions) -> Arc<Self> {
        let sftp = Arc::new(SftpFs::new(ssh));
        let archives = Arc::new(ArchiveFs::new(scratch, scratch_limit));
        archives.set_remote(sftp.clone());
        let docker: Arc<std::sync::OnceLock<Arc<dyn BackendProvider>>> = Arc::default();
        archives.set_docker(docker.clone());
        let git: Arc<std::sync::OnceLock<Arc<dyn FileSystem>>> = Arc::default();
        archives.set_git(git.clone());
        Arc::new(Self { local: Arc::new(LocalFs::new()), archives, sftp, docker, git })
    }

    /// Registers the `git-tree://` backend (once).
    pub fn set_git(&self, fs: Arc<dyn FileSystem>) {
        let _ = self.git.set(fs);
    }

    /// Registers the Docker backends (once).
    pub fn set_docker(&self, provider: Arc<dyn BackendProvider>) {
        let _ = self.docker.set(provider);
    }

    /// The backend that owns `uri`: writable and watchable where that backend is.
    pub fn backend(&self, uri: &VfsUri) -> Arc<dyn FileSystem> {
        match uri {
            VfsUri::Local { .. } => self.local.clone(),
            VfsUri::Archive { .. } => self.archives.clone(),
            VfsUri::Sftp { host, .. } => self.sftp.host(host),
            VfsUri::Docker { .. } => match self.docker.get() {
                Some(p) => p.backend(uri),
                None => Arc::new(Unavailable),
            },
            VfsUri::GitTree { .. } => match self.git.get() {
                Some(fs) => fs.clone(),
                None => Arc::new(Unavailable),
            },
        }
    }

    pub fn archives(&self) -> &ArchiveFs {
        &self.archives
    }

    pub fn sftp(&self) -> &Arc<SftpFs> {
        &self.sftp
    }

    /// `uri` with an `sftp://host` home folder resolved to its real path; other locations as
    /// they are.
    pub async fn resolve(&self, uri: &VfsUri, cancel: CancellationToken) -> Result<VfsUri, VfsError> {
        match uri {
            VfsUri::Sftp { host, path } if uri.is_unresolved_home() => {
                let home: VfsPath = self.sftp.host(host).home(cancel).await?;
                let rest = path.as_bytes();
                Ok(uri.with_path(if rest.is_empty() { home } else { home.join(&VfsPath::from_bytes(rest)) }))
            }
            _ => Ok(uri.clone()),
        }
    }

    /// Progress of indexing the archive `uri` is in, while that is under way.
    pub fn archive_progress(&self, uri: &VfsUri) -> Option<IndexProgress> {
        if let VfsUri::Docker { .. } = uri {
            return self.docker.get()?.progress(uri);
        }
        self.archives.progress(uri.container()?)
    }
}

#[async_trait::async_trait]
impl FileSystem for Vfs {
    fn capabilities(&self, uri: &VfsUri) -> VfsCapabilities {
        self.backend(uri).capabilities(uri)
    }

    fn listing_note(&self, uri: &VfsUri) -> Option<String> {
        self.backend(uri).listing_note(uri)
    }

    async fn metadata(&self, uri: &VfsUri, cancel: CancellationToken) -> Result<EntryMeta, VfsError> {
        self.backend(uri).metadata(uri, cancel).await
    }

    async fn read_dir(&self, uri: &VfsUri, tx: DirBatchSender, cancel: CancellationToken) -> Result<(), VfsError> {
        self.backend(uri).read_dir(uri, tx, cancel).await
    }

    async fn open_read(
        &self,
        uri: &VfsUri,
        cancel: CancellationToken,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, VfsError> {
        self.backend(uri).open_read(uri, cancel).await
    }

    async fn read_range(&self, uri: &VfsUri, range: Range<u64>, cancel: CancellationToken) -> Result<Bytes, VfsError> {
        self.backend(uri).read_range(uri, range, cancel).await
    }
}

/// Stands in for a backend that isn't registered.
struct Unavailable;

#[async_trait::async_trait]
impl FileSystem for Unavailable {
    fn capabilities(&self, _: &VfsUri) -> VfsCapabilities {
        VfsCapabilities {
            seekable_read: false,
            atomic_rename: false,
            case_sensitive: true,
            symlinks: false,
            posix_permissions: false,
            supports_trash: false,
            mtime_precision: std::time::Duration::from_secs(1),
        }
    }
    async fn metadata(&self, _: &VfsUri, _: CancellationToken) -> Result<EntryMeta, VfsError> {
        Err(VfsError::Unsupported)
    }
    async fn read_dir(&self, _: &VfsUri, _: DirBatchSender, _: CancellationToken) -> Result<(), VfsError> {
        Err(VfsError::Unsupported)
    }
    async fn open_read(&self, _: &VfsUri, _: CancellationToken) -> Result<Box<dyn AsyncRead + Send + Unpin>, VfsError> {
        Err(VfsError::Unsupported)
    }
    async fn read_range(&self, _: &VfsUri, _: Range<u64>, _: CancellationToken) -> Result<Bytes, VfsError> {
        Err(VfsError::Unsupported)
    }
}
