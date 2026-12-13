use std::time::SystemTime;

use crate::VfsPath;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Symlink { target: VfsPath, target_is_dir: Option<bool> },
    Other,
}

#[derive(Debug, Clone)]
pub struct EntryMeta {
    pub kind: EntryKind,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub permissions: Option<u32>,
    /// Dot-file or `UF_HIDDEN` flag.
    pub hidden: bool,
    /// iCloud/FileProvider placeholder whose content isn't on disk (`SF_DATALESS`).
    /// Dusk Commander never reads these implicitly (SPEC §2.3).
    pub dataless: bool,
}

impl EntryMeta {
    /// Directories, and symlinks that point at directories, open like folders.
    pub fn is_dir_like(&self) -> bool {
        matches!(self.kind, EntryKind::Dir | EntryKind::Symlink { target_is_dir: Some(true), .. })
    }
}

#[derive(Debug, Clone)]
pub struct DirEntry {
    pub name: VfsPath,
    pub meta: EntryMeta,
}
