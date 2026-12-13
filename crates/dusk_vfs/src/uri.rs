use std::fmt;
use std::path::Path;

use crate::VfsPath;

/// Archive formats `ArchiveFs` can mount (SPEC §2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArchiveFormat {
    Zip,
    Tar,
    TarGz,
    TarZst,
    SevenZ,
}

impl ArchiveFormat {
    pub const ALL: [ArchiveFormat; 5] = [Self::Zip, Self::Tar, Self::TarGz, Self::TarZst, Self::SevenZ];

    pub fn scheme(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
            Self::TarZst => "tar.zst",
            Self::SevenZ => "7z",
        }
    }

    /// The format a file name suggests, by extension (case-insensitive).
    pub fn from_name(name: &[u8]) -> Option<Self> {
        let lower = name.to_ascii_lowercase();
        let ends = |s: &str| lower.ends_with(s.as_bytes()) && lower.len() > s.len();
        if ends(".zip") || ends(".jar") || ends(".whl") {
            Some(Self::Zip)
        } else if ends(".tar.gz") || ends(".tgz") {
            Some(Self::TarGz)
        } else if ends(".tar.zst") || ends(".tzst") {
            Some(Self::TarZst)
        } else if ends(".tar") {
            Some(Self::Tar)
        } else if ends(".7z") {
            Some(Self::SevenZ)
        } else {
            None
        }
    }

    /// Whole-stream compression: reading one entry means decompressing everything before it.
    pub fn is_sequential(self) -> bool {
        matches!(self, Self::TarGz | Self::TarZst)
    }
}

/// What a Docker location is inside (SPEC §2.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DockerKind {
    /// `docker://<engine>/<container>/path` — a container's live file system.
    Container,
    /// `docker-image://<engine>/<image-id>/path` — an image's merged layers (read-only).
    Image,
    /// `docker-volume://<engine>/<volume>/path` — a volume's contents (read-only).
    Volume,
}

impl DockerKind {
    pub const ALL: [DockerKind; 3] = [Self::Container, Self::Image, Self::Volume];

    pub fn scheme(self) -> &'static str {
        match self {
            Self::Container => "docker",
            Self::Image => "docker-image",
            Self::Volume => "docker-volume",
        }
    }
}

/// Whether `name` can be a Docker engine, container, image ID or volume name in a URI.
pub fn valid_docker_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '+' | ':' | '@'))
}

/// A file system location (SPEC §4.2). Layered: an archive wraps the URI of the file that
/// contains it, so a zip inside a tarball is `zip:tar.gz:local:///a.tgz!/inner.zip!/etc`.
///
/// In the string form, paths inside an archive URI (including its container chain) escape
/// `%` as `%25` and `!` as `%21`, so the last `!` always separates a container from the path
/// inside it. Plain local URIs are not escaped.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum VfsUri {
    Local {
        path: VfsPath,
    },
    Archive {
        container: Box<VfsUri>,
        format: ArchiveFormat,
        path: VfsPath,
    },
    /// `sftp://<host>/path` (SPEC §2.3). `host` is an alias from `~/.ssh/config` or
    /// `[user@]host[:port]`; it is handed to the system `ssh` as the destination. An empty
    /// path (`sftp://host`) stands for the home folder, resolved when the location is opened.
    Sftp {
        host: String,
        path: VfsPath,
    },
    /// A container, image or volume on a Docker engine (SPEC §2.5). `engine` is a Docker
    /// context or engine name from `dusk_docker::endpoint::discover`; `object` is the container
    /// name or ID, the image ID, or the volume name.
    Docker {
        kind: DockerKind,
        engine: String,
        object: String,
        path: VfsPath,
    },
    /// A commit's tree, read-only (SPEC §2.4): `git-tree://<commit>@<repository>!/path`.
    /// `commit` is a full hex id (branch names are resolved before mounting, so the tree never
    /// changes underneath); `repo` is the working tree's (or bare repository's) absolute path.
    GitTree {
        repo: VfsPath,
        commit: String,
        path: VfsPath,
    },
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum UriParseError {
    #[error("unsupported location scheme `{0}`")]
    UnsupportedScheme(String),
    #[error("location must be an absolute path")]
    NotAbsolute,
    #[error("an archive location needs `!/` and a path inside the archive")]
    MissingArchivePath,
    #[error("`{0}` is not a valid SSH host")]
    BadHost(String),
}

/// Whether `host` can be passed to `ssh` as a destination: not empty, no option-like leading
/// `-`, no `/`, whitespace or control characters.
pub fn valid_ssh_host(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && host.chars().all(|c| !c.is_whitespace() && !c.is_control() && c != '/' && c != '!' && c != '%')
}

impl VfsUri {
    pub fn local(path: impl Into<VfsPath>) -> Self {
        Self::Local { path: path.into() }
    }

    /// The root of `format` archive stored at `container`.
    pub fn archive(container: VfsUri, format: ArchiveFormat) -> Self {
        Self::Archive { container: Box::new(container), format, path: VfsPath::root() }
    }

    /// An SFTP location on `host`.
    pub fn sftp(host: impl Into<String>, path: impl Into<VfsPath>) -> Self {
        Self::Sftp { host: host.into(), path: path.into() }
    }

    /// A Docker location.
    pub fn docker(
        kind: DockerKind,
        engine: impl Into<String>,
        object: impl Into<String>,
        path: impl Into<VfsPath>,
    ) -> Self {
        Self::Docker { kind, engine: engine.into(), object: object.into(), path: path.into() }
    }

    /// A commit's tree in the repository at `repo`.
    pub fn git_tree(repo: impl Into<VfsPath>, commit: impl Into<String>, path: impl Into<VfsPath>) -> Self {
        Self::GitTree { repo: repo.into(), commit: commit.into(), path: path.into() }
    }

    pub fn scheme(&self) -> &'static str {
        match self {
            Self::Local { .. } => "local",
            Self::Archive { format, .. } => format.scheme(),
            Self::Sftp { .. } => "sftp",
            Self::Docker { kind, .. } => kind.scheme(),
            Self::GitTree { .. } => "git-tree",
        }
    }

    /// The path within this location's own file system (inside the archive for archives).
    pub fn path(&self) -> &VfsPath {
        match self {
            Self::Local { path }
            | Self::Archive { path, .. }
            | Self::Sftp { path, .. }
            | Self::Docker { path, .. }
            | Self::GitTree { path, .. } => path,
        }
    }

    pub fn with_path(&self, path: VfsPath) -> Self {
        match self {
            Self::Local { .. } => Self::Local { path },
            Self::Archive { container, format, .. } => {
                Self::Archive { container: container.clone(), format: *format, path }
            }
            Self::Sftp { host, .. } => Self::Sftp { host: host.clone(), path },
            Self::Docker { kind, engine, object, .. } => {
                Self::Docker { kind: *kind, engine: engine.clone(), object: object.clone(), path }
            }
            Self::GitTree { repo, commit, .. } => Self::GitTree { repo: repo.clone(), commit: commit.clone(), path },
        }
    }

    /// The SSH host of a remote location, or of the remote file an archive is in.
    pub fn ssh_host(&self) -> Option<&str> {
        match self {
            Self::Sftp { host, .. } => Some(host),
            Self::Archive { container, .. } => container.ssh_host(),
            Self::Local { .. } | Self::Docker { .. } | Self::GitTree { .. } => None,
        }
    }

    /// `sftp://host` without a path: the home folder, still to be resolved.
    pub fn is_unresolved_home(&self) -> bool {
        // Empty is the login folder; a relative path (`user@host:docs`) is inside it.
        matches!(self, Self::Sftp { path, .. } if !path.as_bytes().starts_with(b"/"))
    }

    /// The parent within the same file system; `None` at its root.
    pub fn parent(&self) -> Option<Self> {
        self.path().parent().map(|p| self.with_path(p))
    }

    /// One level up, leaving an archive at its root: the folder holding the archive file,
    /// with the archive file as the item to focus.
    pub fn up(&self) -> Option<(Self, Option<VfsPath>)> {
        if let Some(parent) = self.parent() {
            return Some((parent, self.path().file_name()));
        }
        match self {
            Self::Archive { container, .. } => {
                let parent = container.parent().unwrap_or_else(|| (**container).clone());
                Some((parent, container.path().file_name()))
            }
            Self::Local { .. } | Self::Sftp { .. } | Self::Docker { .. } | Self::GitTree { .. } => None,
        }
    }

    pub fn join(&self, name: &VfsPath) -> Self {
        self.with_path(self.path().join(name))
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local { .. })
    }

    /// The on-disk path, for local locations only.
    pub fn local_path(&self) -> Option<&Path> {
        match self {
            Self::Local { path } => Some(path.to_std_path()),
            _ => None,
        }
    }

    /// The archive file this location is inside, if any (the innermost one).
    pub fn container(&self) -> Option<&VfsUri> {
        match self {
            Self::Archive { container, .. } => Some(container),
            Self::Local { .. } | Self::Sftp { .. } | Self::Docker { .. } | Self::GitTree { .. } => None,
        }
    }

    /// The repository and commit of a `git-tree://` location, or of the Git tree an archive
    /// is in.
    pub fn git_commit(&self) -> Option<(&VfsPath, &str)> {
        match self {
            Self::GitTree { repo, commit, .. } => Some((repo, commit)),
            Self::Archive { container, .. } => container.git_commit(),
            _ => None,
        }
    }

    /// The Docker engine and object of a Docker location, or of the Docker file an archive
    /// is in.
    pub fn docker_object(&self) -> Option<(DockerKind, &str, &str)> {
        match self {
            Self::Docker { kind, engine, object, .. } => Some((*kind, engine, object)),
            Self::Archive { container, .. } => container.docker_object(),
            _ => None,
        }
    }

    /// A short name for tabs: the last path component, the archive's file name at its root,
    /// or the host at a remote root.
    pub fn title(&self) -> Option<VfsPath> {
        match self {
            Self::Sftp { host, path } => path.file_name().or_else(|| Some(VfsPath::from_bytes(host.as_bytes()))),
            Self::Docker { object, path, .. } => {
                path.file_name().or_else(|| Some(VfsPath::from_bytes(object.as_bytes())))
            }
            Self::GitTree { repo, commit, path } => path.file_name().or_else(|| {
                let name = repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                Some(VfsPath::from_bytes(format!("{name} @ {}", &commit[..commit.len().min(7)]).into_bytes()))
            }),
            _ => self.path().file_name().or_else(|| self.container().and_then(|c| c.title())),
        }
    }

    /// Lossless string form (see the type docs).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out, false);
        out
    }

    fn write(&self, out: &mut Vec<u8>, escaped: bool) {
        match self {
            Self::Local { path } => {
                out.extend_from_slice(b"local://");
                push_path(out, path.as_bytes(), escaped);
            }
            Self::Archive { container, format, path } => {
                out.extend_from_slice(format.scheme().as_bytes());
                out.push(b':');
                container.write(out, true);
                out.push(b'!');
                push_path(out, path.as_bytes(), true);
            }
            Self::Sftp { host, path } => {
                out.extend_from_slice(b"sftp://");
                out.extend_from_slice(host.as_bytes());
                push_path(out, path.as_bytes(), escaped);
            }
            Self::Docker { kind, engine, object, path } => {
                out.extend_from_slice(kind.scheme().as_bytes());
                out.extend_from_slice(b"://");
                out.extend_from_slice(engine.as_bytes());
                out.push(b'/');
                out.extend_from_slice(object.as_bytes());
                push_path(out, path.as_bytes(), escaped);
            }
            Self::GitTree { repo, commit, path } => {
                out.extend_from_slice(b"git-tree://");
                out.extend_from_slice(commit.as_bytes());
                out.push(b'@');
                push_path(out, repo.as_bytes(), true);
                out.push(b'!');
                push_path(out, path.as_bytes(), true);
            }
        }
    }

    /// Parses `local:///abs/path`, a plain absolute path, or an archive URI such as
    /// `zip:local:///a/b.zip!/etc`. Bytes are kept as they are.
    pub fn parse(input: &[u8]) -> Result<Self, UriParseError> {
        Self::parse_inner(input, false, 0)
    }

    fn parse_inner(input: &[u8], escaped: bool, depth: usize) -> Result<Self, UriParseError> {
        const MAX_ARCHIVE_DEPTH: usize = 16;
        for format in ArchiveFormat::ALL {
            let scheme = format.scheme().as_bytes();
            if input.len() > scheme.len() && input.starts_with(scheme) && input[scheme.len()] == b':' {
                let rest = &input[scheme.len() + 1..];
                if rest.starts_with(b"//") {
                    break; // `tar://…` is not an archive URI
                }
                if depth >= MAX_ARCHIVE_DEPTH {
                    return Err(UriParseError::MissingArchivePath);
                }
                let bang = rest.iter().rposition(|b| *b == b'!').ok_or(UriParseError::MissingArchivePath)?;
                let container = Self::parse_inner(&rest[..bang], true, depth + 1)?;
                let path = unescape(&rest[bang + 1..]);
                if path.first() != Some(&b'/') {
                    return Err(UriParseError::MissingArchivePath);
                }
                return Ok(Self::Archive { container: Box::new(container), format, path: VfsPath::from_bytes(path) });
            }
        }
        let path = |bytes: &[u8]| if escaped { unescape(bytes) } else { bytes.to_vec() };
        if let Some(pos) = find_scheme_sep(input) {
            let scheme = &input[..pos];
            let rest = &input[pos + 3..];
            return match scheme {
                b"local" | b"file" => {
                    if rest.first() != Some(&b'/') {
                        return Err(UriParseError::NotAbsolute);
                    }
                    Ok(Self::local(VfsPath::from_bytes(path(rest))))
                }
                b"git-tree" => {
                    let at = rest.iter().position(|b| *b == b'@').ok_or(UriParseError::MissingArchivePath)?;
                    let commit = std::str::from_utf8(&rest[..at])
                        .ok()
                        .filter(|c| c.len() >= 4 && c.bytes().all(|b| b.is_ascii_hexdigit()))
                        .ok_or_else(|| UriParseError::BadHost(String::from_utf8_lossy(&rest[..at]).into_owned()))?;
                    let rest = &rest[at + 1..];
                    let bang = rest.iter().rposition(|b| *b == b'!').ok_or(UriParseError::MissingArchivePath)?;
                    let (repo, inner) = (unescape(&rest[..bang]), unescape(&rest[bang + 1..]));
                    if repo.first() != Some(&b'/') || inner.first() != Some(&b'/') {
                        return Err(UriParseError::NotAbsolute);
                    }
                    Ok(Self::git_tree(VfsPath::from_bytes(repo), commit, VfsPath::from_bytes(inner)))
                }
                b"sftp" => {
                    let end = rest.iter().position(|b| *b == b'/').unwrap_or(rest.len());
                    let host = std::str::from_utf8(&rest[..end])
                        .ok()
                        .filter(|h| valid_ssh_host(h))
                        .ok_or_else(|| UriParseError::BadHost(String::from_utf8_lossy(&rest[..end]).into_owned()))?;
                    Ok(Self::sftp(host, VfsPath::from_bytes(path(&rest[end..]))))
                }
                other => {
                    if let Some(kind) = DockerKind::ALL.into_iter().find(|k| k.scheme().as_bytes() == other) {
                        let mut parts = rest.splitn(3, |b| *b == b'/');
                        let name = |p: Option<&[u8]>| {
                            let p = p.unwrap_or_default();
                            std::str::from_utf8(p)
                                .ok()
                                .filter(|n| valid_docker_name(n))
                                .map(str::to_string)
                                .ok_or_else(|| UriParseError::BadHost(String::from_utf8_lossy(p).into_owned()))
                        };
                        let engine = name(parts.next())?;
                        let object = name(parts.next())?;
                        if kind == DockerKind::Volume && (object.contains(':') || object.contains('@')) {
                            return Err(UriParseError::BadHost(object));
                        }
                        let mut p = b"/".to_vec();
                        p.extend_from_slice(&path(parts.next().unwrap_or_default()));
                        return Ok(Self::docker(kind, engine, object, VfsPath::from_bytes(p)));
                    }
                    Err(UriParseError::UnsupportedScheme(String::from_utf8_lossy(other).into_owned()))
                }
            };
        }
        if input.first() != Some(&b'/') {
            return Err(UriParseError::NotAbsolute);
        }
        Ok(Self::local(VfsPath::from_bytes(path(input))))
    }

    /// Lossy display form, e.g. `local:///Users/me`.
    pub fn display(&self) -> String {
        self.to_string()
    }
}

fn push_path(out: &mut Vec<u8>, path: &[u8], escaped: bool) {
    if !escaped {
        out.extend_from_slice(path);
        return;
    }
    for &b in path {
        match b {
            b'%' => out.extend_from_slice(b"%25"),
            b'!' => out.extend_from_slice(b"%21"),
            _ => out.push(b),
        }
    }
}

fn unescape(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match &bytes[i..] {
            [b'%', b'2', b'5', ..] => {
                out.push(b'%');
                i += 3;
            }
            [b'%', b'2', b'1', ..] => {
                out.push(b'!');
                i += 3;
            }
            [b, ..] => {
                out.push(*b);
                i += 1;
            }
            [] => break,
        }
    }
    out
}

fn find_scheme_sep(input: &[u8]) -> Option<usize> {
    let pos = input.windows(3).position(|w| w == b"://")?;
    let scheme = &input[..pos];
    let valid = !scheme.is_empty()
        && scheme[0].is_ascii_alphabetic()
        && scheme.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    valid.then_some(pos)
}

impl fmt::Display for VfsUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(&self.to_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_tree_round_trips() {
        let commit = "3f2a1c9d0e8b7a6f5e4d3c2b1a0f9e8d7c6b5a49";
        let u = VfsUri::git_tree(
            VfsPath::from_bytes(b"/src/my!app".to_vec()),
            commit,
            VfsPath::from_bytes(b"/a/b.rs".to_vec()),
        );
        let text = u.to_bytes();
        assert_eq!(String::from_utf8_lossy(&text), format!("git-tree://{commit}@/src/my%21app!/a/b.rs"));
        assert_eq!(VfsUri::parse(&text).unwrap(), u);
        assert_eq!(u.git_commit().map(|(r, c)| (r.as_bytes().to_vec(), c)), Some((b"/src/my!app".to_vec(), commit)));
        let root = u.with_path(VfsPath::root());
        assert_eq!(root.title().unwrap().to_string_lossy(), "my!app @ 3f2a1c9");
        assert_eq!(u.parent().unwrap().path().as_bytes(), b"/a");
        // An archive inside a commit's tree.
        let zip = VfsUri::archive(u.with_path(VfsPath::from_bytes(b"/x.zip".to_vec())), ArchiveFormat::Zip);
        assert_eq!(VfsUri::parse(&zip.to_bytes()).unwrap(), zip);
        assert!(VfsUri::parse(b"git-tree://zz@/r!/").is_err());
        assert!(VfsUri::parse(b"git-tree://abcd@relative!/").is_err());
    }

    #[test]
    fn parses_local_forms() {
        let a = VfsUri::parse(b"local:///Users/me").unwrap();
        let b = VfsUri::parse(b"/Users/me").unwrap();
        let c = VfsUri::parse(b"file:///Users/me").unwrap();
        assert_eq!(a, b);
        assert_eq!(a, c);
        assert_eq!(a.to_string(), "local:///Users/me");
    }

    #[test]
    fn rejects_relative_and_unknown() {
        assert_eq!(VfsUri::parse(b"src"), Err(UriParseError::NotAbsolute));
        assert!(matches!(VfsUri::parse(b"ftp://prod/srv"), Err(UriParseError::UnsupportedScheme(_))));
        assert!(matches!(VfsUri::parse(b"sftp://-oProxyCommand=x/srv"), Err(UriParseError::BadHost(_))));
        assert!(matches!(VfsUri::parse(b"sftp:///srv"), Err(UriParseError::BadHost(_))));
        assert_eq!(VfsUri::parse(b"zip:local:///a.zip"), Err(UriParseError::MissingArchivePath));
    }

    #[test]
    fn colon_slash_in_a_path_is_not_a_scheme() {
        let u = VfsUri::parse(b"/tmp/a://b").unwrap();
        assert_eq!(u.path().as_bytes(), b"/tmp/a://b");
    }

    #[test]
    fn nested_archives_round_trip_with_awkward_names() {
        let file = VfsUri::local(VfsPath::from_bytes(b"/tmp/wow!/100%/b\xff.tgz".to_vec()));
        let outer = VfsUri::archive(file.clone(), ArchiveFormat::TarGz)
            .with_path(VfsPath::from_bytes(b"/in!ner/x.zip".to_vec()));
        let inner = VfsUri::archive(outer.clone(), ArchiveFormat::Zip).with_path(VfsPath::from_bytes("/etc/a!b"));
        let bytes = inner.to_bytes();
        assert_eq!(bytes, b"zip:tar.gz:local:///tmp/wow%21/100%25/b\xff.tgz!/in%21ner/x.zip!/etc/a%21b".to_vec());
        assert_eq!(VfsUri::parse(&bytes).unwrap(), inner);
        assert_eq!(VfsUri::parse(&outer.to_bytes()).unwrap(), outer);
    }

    #[test]
    fn up_leaves_an_archive_at_its_root() {
        let file = VfsUri::local(std::path::Path::new("/tmp/a.zip"));
        let root = VfsUri::archive(file, ArchiveFormat::Zip);
        let (up, focus) = root.join(&VfsPath::from_bytes("etc")).up().unwrap();
        assert_eq!(up, root);
        assert_eq!(focus.unwrap().as_bytes(), b"etc");
        let (up, focus) = root.up().unwrap();
        assert_eq!(up, VfsUri::local(std::path::Path::new("/tmp")));
        assert_eq!(focus.unwrap().as_bytes(), b"a.zip");
        assert_eq!(root.title().unwrap().as_bytes(), b"a.zip");
    }

    #[test]
    fn sftp_locations() {
        let u = VfsUri::parse(b"sftp://me@prod:2222/srv/www").unwrap();
        assert_eq!(u, VfsUri::sftp("me@prod:2222", VfsPath::from_bytes("/srv/www")));
        assert_eq!(u.to_string(), "sftp://me@prod:2222/srv/www");
        assert_eq!(u.ssh_host(), Some("me@prod:2222"));
        assert!(u.parent().unwrap().parent().unwrap().up().is_none());
        assert_eq!(VfsUri::sftp("prod", VfsPath::root()).title().unwrap().as_bytes(), b"prod");
        let home = VfsUri::parse(b"sftp://prod").unwrap();
        assert!(home.is_unresolved_home());
        // A remote archive: the container's path is escaped like any other.
        let remote = VfsUri::sftp("prod", VfsPath::from_bytes("/a!b/x.zip"));
        let zip = VfsUri::archive(remote, ArchiveFormat::Zip).with_path(VfsPath::from_bytes("/etc"));
        assert_eq!(zip.to_bytes(), b"zip:sftp://prod/a%21b/x.zip!/etc".to_vec());
        assert_eq!(VfsUri::parse(&zip.to_bytes()).unwrap(), zip);
        assert_eq!(zip.ssh_host(), Some("prod"));
    }

    #[test]
    fn docker_locations() {
        let u = VfsUri::parse(b"docker://orbstack/duskc-demo/etc/nginx").unwrap();
        assert_eq!(
            u,
            VfsUri::docker(DockerKind::Container, "orbstack", "duskc-demo", VfsPath::from_bytes("/etc/nginx"))
        );
        assert_eq!(u.to_string(), "docker://orbstack/duskc-demo/etc/nginx");
        let root = VfsUri::parse(b"docker-volume://colima/pg_data").unwrap();
        assert_eq!(root.path().as_bytes(), b"/");
        assert_eq!(root.title().unwrap().as_bytes(), b"pg_data");
        assert!(root.up().is_none());
        let image =
            VfsUri::docker(DockerKind::Image, "orbstack", "sha256:2bd2f120", VfsPath::from_bytes("/usr/x.tar.gz"));
        assert_eq!(VfsUri::parse(&image.to_bytes()).unwrap(), image);
        let tgz = VfsUri::archive(image.clone(), ArchiveFormat::TarGz).with_path(VfsPath::from_bytes("/a"));
        assert_eq!(VfsUri::parse(&tgz.to_bytes()).unwrap(), tgz);
        assert_eq!(tgz.docker_object(), Some((DockerKind::Image, "orbstack", "sha256:2bd2f120")));
        // An engine on a server opened over SFTP is named after the host.
        for engine in ["miro@homeserver.lan", "deploy@10.0.0.5:2222", "ssh-box"] {
            let remote = VfsUri::docker(DockerKind::Container, engine, "web", VfsPath::from_bytes("/srv"));
            assert_eq!(VfsUri::parse(&remote.to_bytes()).unwrap(), remote, "{engine}");
        }
        assert!(VfsUri::parse(b"docker://orbstack/bad name/x").is_err());
        assert!(VfsUri::parse(b"docker://orbstack").is_err());
    }

    #[test]
    fn formats_from_names() {
        assert_eq!(ArchiveFormat::from_name(b"a.ZIP"), Some(ArchiveFormat::Zip));
        assert_eq!(ArchiveFormat::from_name(b"a.tar.gz"), Some(ArchiveFormat::TarGz));
        assert_eq!(ArchiveFormat::from_name(b"a.tzst"), Some(ArchiveFormat::TarZst));
        assert_eq!(ArchiveFormat::from_name(b"a.tar"), Some(ArchiveFormat::Tar));
        assert_eq!(ArchiveFormat::from_name(b"a.7Z"), Some(ArchiveFormat::SevenZ));
        assert_eq!(ArchiveFormat::from_name(b".zip"), None);
        assert_eq!(ArchiveFormat::from_name(b"a.gz"), None);
    }
}
