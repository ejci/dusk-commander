use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// Lossless path as raw bytes. macOS (and remote POSIX file systems) allow names that are
/// not valid UTF-8, so paths are never round-tripped through `String`.
/// Use [`VfsPath::to_string_lossy`] for display only.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct VfsPath(Vec<u8>);

impl VfsPath {
    pub fn root() -> Self {
        Self(b"/".to_vec())
    }

    pub fn from_bytes(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn as_os_str(&self) -> &OsStr {
        OsStr::from_bytes(&self.0)
    }

    pub fn to_std_path(&self) -> &Path {
        Path::new(self.as_os_str())
    }

    pub fn to_string_lossy(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.0)
    }

    pub fn is_absolute(&self) -> bool {
        self.0.first() == Some(&b'/')
    }

    pub fn is_root(&self) -> bool {
        self.0 == b"/"
    }

    /// The last component, or `None` for the root.
    pub fn file_name(&self) -> Option<VfsPath> {
        if self.is_root() || self.0.is_empty() {
            return None;
        }
        let trimmed = self.trimmed();
        let start = trimmed.iter().rposition(|b| *b == b'/').map_or(0, |i| i + 1);
        Some(Self(trimmed[start..].to_vec()))
    }

    /// The parent directory, or `None` for the root.
    pub fn parent(&self) -> Option<VfsPath> {
        if self.is_root() || self.0.is_empty() {
            return None;
        }
        let trimmed = self.trimmed();
        match trimmed.iter().rposition(|b| *b == b'/') {
            Some(0) => Some(Self::root()),
            Some(i) => Some(Self(trimmed[..i].to_vec())),
            None => None,
        }
    }

    /// Appends one name component (which must not contain `/`).
    pub fn join(&self, name: &VfsPath) -> VfsPath {
        let mut out = self.trimmed().to_vec();
        if out.last() != Some(&b'/') {
            out.push(b'/');
        }
        out.extend_from_slice(name.as_bytes());
        Self(out)
    }

    /// Names starting with `.` are hidden on macOS (the `UF_HIDDEN` flag is checked separately).
    pub fn is_dot_hidden(&self) -> bool {
        self.0.first() == Some(&b'.')
    }

    /// Path components, from the root down.
    pub fn components(&self) -> impl Iterator<Item = VfsPath> + '_ {
        self.0.split(|b| *b == b'/').filter(|c| !c.is_empty()).map(|c| VfsPath(c.to_vec()))
    }

    fn trimmed(&self) -> &[u8] {
        let mut end = self.0.len();
        while end > 1 && self.0[end - 1] == b'/' {
            end -= 1;
        }
        &self.0[..end]
    }
}

impl From<&Path> for VfsPath {
    fn from(p: &Path) -> Self {
        Self(p.as_os_str().as_bytes().to_vec())
    }
}

impl From<PathBuf> for VfsPath {
    fn from(p: PathBuf) -> Self {
        Self(p.into_os_string().into_vec())
    }
}

impl From<OsString> for VfsPath {
    fn from(s: OsString) -> Self {
        Self(s.into_vec())
    }
}

impl fmt::Debug for VfsPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VfsPath({:?})", self.to_string_lossy())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_and_name() {
        let p = VfsPath::from_bytes("/Users/me/src/");
        assert_eq!(p.file_name().unwrap().as_bytes(), b"src");
        assert_eq!(p.parent().unwrap().as_bytes(), b"/Users/me");
        assert_eq!(VfsPath::from_bytes("/a").parent().unwrap(), VfsPath::root());
        assert!(VfsPath::root().parent().is_none());
        assert!(VfsPath::root().file_name().is_none());
    }

    #[test]
    fn join_keeps_non_utf8_bytes() {
        let name = VfsPath::from_bytes(vec![b'f', 0xff, b'o']);
        let joined = VfsPath::root().join(&name);
        assert_eq!(joined.as_bytes(), &[b'/', b'f', 0xff, b'o']);
        assert_eq!(joined.file_name().unwrap(), name);
    }

    #[test]
    fn components() {
        let p = VfsPath::from_bytes("/Users//me/");
        let parts: Vec<_> = p.components().collect();
        assert_eq!(parts, vec![VfsPath::from_bytes("Users"), VfsPath::from_bytes("me")]);
    }
}
