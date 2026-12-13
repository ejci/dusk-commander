use crate::VfsUri;

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Why access was denied, when Dusk Commander can tell (SPEC §2.3, §2.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionHint {
    /// A TCC-protected location; granting Full Disk Access would help.
    FullDiskAccess,
}

#[derive(Debug, thiserror::Error)]
pub enum VfsError {
    #[error("not found")]
    NotFound,
    #[error("permission denied")]
    PermissionDenied { hint: Option<PermissionHint> },
    #[error("already exists")]
    AlreadyExists,
    #[error("not a directory")]
    NotADirectory,
    #[error("is a directory")]
    IsADirectory,
    #[error("not supported by this location")]
    Unsupported,
    #[error("temporarily unavailable: {0}")]
    Transient(BoxError),
    /// Couldn't connect to a remote host; the text is ssh's own explanation.
    #[error("{0}")]
    Connection(String),
    #[error("cancelled")]
    Cancelled,
    /// An archive that would write outside its own folder when extracted (Zip Slip, a symlink
    /// pointing out of the archive, an entry inside a symlink). Dusk Commander refuses to open it.
    #[error("{0}")]
    UnsafeArchive(String),
    /// An encrypted archive that needs a password before it can be listed or read. `archive`
    /// is its URI (the one to pass to `ArchiveFs::set_password`), filled in once known.
    #[error("this archive is encrypted")]
    PasswordRequired { archive: Option<Box<VfsUri>> },
    /// The password given for an encrypted archive is wrong (and was forgotten).
    #[error("wrong password")]
    WrongPassword { archive: Option<Box<VfsUri>> },
    #[error("{0}")]
    Other(BoxError),
}

impl VfsError {
    /// A dropped connection or a failed reconnect: worth retrying later (SPEC §2.3).
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Transient(_) | Self::Connection(_) => true,
            Self::Other(e) => e.downcast_ref::<std::io::Error>().is_some_and(|e| {
                use std::io::ErrorKind as K;
                matches!(e.kind(), K::ConnectionAborted | K::ConnectionReset | K::BrokenPipe | K::NotConnected)
            }),
            _ => false,
        }
    }

    pub(crate) const PASSWORD_REQUIRED: Self = Self::PasswordRequired { archive: None };
    pub(crate) const WRONG_PASSWORD: Self = Self::WrongPassword { archive: None };

    /// The archive a password error is about.
    pub fn password_archive(&self) -> Option<&VfsUri> {
        match self {
            Self::PasswordRequired { archive } | Self::WrongPassword { archive } => archive.as_deref(),
            _ => None,
        }
    }

    /// Names the archive in a password error that doesn't say yet.
    pub(crate) fn for_archive(self, uri: &VfsUri) -> Self {
        match self {
            Self::PasswordRequired { archive: None } => Self::PasswordRequired { archive: Some(Box::new(uri.clone())) },
            Self::WrongPassword { archive: None } => Self::WrongPassword { archive: Some(Box::new(uri.clone())) },
            other => other,
        }
    }

    pub fn from_io(err: std::io::Error, path: &std::path::Path) -> Self {
        use std::io::ErrorKind as K;
        match err.kind() {
            K::NotFound => Self::NotFound,
            K::PermissionDenied => Self::PermissionDenied { hint: tcc_hint(path) },
            K::AlreadyExists => Self::AlreadyExists,
            K::NotADirectory => Self::NotADirectory,
            K::IsADirectory => Self::IsADirectory,
            K::Interrupted | K::TimedOut | K::WouldBlock => Self::Transient(Box::new(err)),
            _ if err.raw_os_error() == Some(1) => Self::PermissionDenied { hint: tcc_hint(path) }, // EPERM
            _ => Self::Other(Box::new(err)),
        }
    }
}

/// Folders macOS hides from apps without Full Disk Access.
fn tcc_hint(path: &std::path::Path) -> Option<PermissionHint> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
    const PROTECTED: &[&str] = &[
        "Library/Mail",
        "Library/Messages",
        "Library/Safari",
        "Library/Cookies",
        "Library/HomeKit",
        "Library/Calendars",
        "Library/Suggestions",
        "Library/Application Support/AddressBook",
        "Library/Application Support/CallHistoryDB",
        "Library/Application Support/com.apple.TCC",
        "Library/Containers/com.apple.Safari",
        "Library/Metadata/CoreSpotlight",
    ];
    let protected = PROTECTED.iter().any(|p| path.starts_with(home.join(p)))
        || path.starts_with("/Library/Application Support/com.apple.TCC")
        || path.starts_with("/Volumes/com.apple.TimeMachine.localsnapshots");
    protected.then_some(PermissionHint::FullDiskAccess)
}
