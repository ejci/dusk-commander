//! Which macOS icon a pane row shows, and rendering it off the main thread (SPEC §2.1: the
//! Name column shows the native OS icon).

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use dusk_vfs::{EntryKind, EntryMeta, VfsPath, VfsUri};

use crate::IoRuntime;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IconKey {
    /// The plain folder icon.
    Folder,
    /// The icon for a file type, by lowercase extension ("" for none).
    Extension(Box<str>),
    /// The icon of one item: special folders (Applications, Downloads…), app bundles and
    /// custom folder icons.
    Path(PathBuf),
}

impl IconKey {
    /// The icon for an entry named `name` in `location`, and a cheaper shared icon to show
    /// while that one loads. Only local folders get their own icon; files go by type, so a
    /// folder of 100,000 files needs only a handful of icons.
    pub fn for_entry(location: &VfsUri, name: &VfsPath, meta: &EntryMeta) -> (IconKey, Option<IconKey>) {
        if meta.is_dir_like() {
            return match location.local_path() {
                Some(dir) if !meta.dataless => {
                    (IconKey::Path(dir.join(OsStr::from_bytes(name.as_bytes()))), Some(IconKey::Folder))
                }
                _ => (IconKey::Folder, None),
            };
        }
        let ext = match meta.kind {
            EntryKind::File | EntryKind::Symlink { .. } => extension(name.as_bytes()),
            _ => String::new(),
        };
        (IconKey::Extension(ext.into()), None)
    }

    pub fn is_path(&self) -> bool {
        matches!(self, IconKey::Path(_))
    }
}

/// The lowercase extension of a file name; none for dot-files like `.gitignore`.
fn extension(name: &[u8]) -> String {
    let base = name.rsplit(|b| *b == b'/').next().unwrap_or(name);
    match base.iter().rposition(|b| *b == b'.') {
        Some(dot) if dot > 0 && base.len() - dot <= 16 => {
            std::str::from_utf8(&base[dot + 1..]).map(str::to_lowercase).unwrap_or_default()
        }
        _ => String::new(),
    }
}

static ICON_SEMAPHORE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// Renders the icon as a `px`×`px` PNG on the I/O runtime's blocking pool.
pub async fn render(key: IconKey, px: u32) -> Option<Vec<u8>> {
    let Ok(_permit) = ICON_SEMAPHORE.acquire().await else { return None };
    IoRuntime::spawn_blocking(move || match &key {
        IconKey::Folder => dusk_macos::icons::folder_icon(px),
        IconKey::Extension(ext) => dusk_macos::icons::icon_for_extension(ext, px),
        IconKey::Path(path) => dusk_macos::icons::icon_for_path(path, px),
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert_eq!(extension(b"Report.PDF"), "pdf");
        assert_eq!(extension(b"archive.tar.gz"), "gz");
        assert_eq!(extension(b".gitignore"), "");
        assert_eq!(extension(b"Makefile"), "");
        assert_eq!(extension(b"src/main.rs"), "rs");
        assert_eq!(extension(b"x.\xff"), "");
    }
}
