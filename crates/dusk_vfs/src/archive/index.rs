//! The in-memory index of a mounted archive: every entry by its normalized path, plus the
//! children of every folder. Building it is where the security invariant lives (SPEC §4.3):
//! an archive with an entry that would land outside the archive's own folder when extracted
//! is refused as a whole, so nothing Dusk Commander lists from it can be copied anywhere unexpected.

use std::collections::{HashMap, VecDeque};
use std::time::SystemTime;

/// More entries than this are refused (memory), with an ordinary error: it isn't unsafe.
const MAX_ENTRIES: usize = 5_000_000;

use crate::{EntryKind, EntryMeta, VfsError, VfsPath};

/// Where an entry's bytes are.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Locator {
    /// Folders, symlinks, and entries Dusk Commander can't read (devices, FIFOs, broken hard links).
    None,
    /// Index into the zip's central directory.
    Zip(usize),
    /// Offset of the data in the (decompressed) tar stream.
    Tar { offset: u64 },
    /// Index into the 7z archive's file list.
    SevenZ(usize),
}

#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub meta: EntryMeta,
    pub loc: Locator,
}

/// What an archive says about one entry, before it is checked.
pub(crate) struct RawEntry<'a> {
    pub name: &'a [u8],
    pub kind: RawKind<'a>,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub mode: Option<u32>,
    pub loc: Locator,
}

pub(crate) enum RawKind<'a> {
    File,
    Dir,
    Symlink {
        target: &'a [u8],
    },
    /// A tar hard link: the same data as another entry, named by its archive path.
    HardLink {
        target: &'a [u8],
    },
    Other,
}

#[derive(Debug, Default)]
pub(crate) struct Index {
    /// Keyed by normalized path: `/` for the root, `/a/b` below it.
    nodes: HashMap<Vec<u8>, Node>,
    /// Folded (case-insensitive) path -> canonical path, to catch case collisions on APFS.
    folded: HashMap<Vec<u8>, Vec<u8>>,
    children: HashMap<Vec<u8>, Vec<Vec<u8>>>,
}

fn dir_meta(modified: Option<SystemTime>, mode: Option<u32>, name: &[u8]) -> EntryMeta {
    EntryMeta {
        kind: EntryKind::Dir,
        size: None,
        modified,
        created: None,
        permissions: mode.map(|m| m & 0o7777),
        hidden: name.first() == Some(&b'.'),
        dataless: false,
    }
}

impl Index {
    pub fn new() -> Self {
        let mut index = Self::default();
        index.nodes.insert(b"/".to_vec(), Node { meta: dir_meta(None, None, b""), loc: Locator::None });
        index.folded.insert(b"/".to_vec(), b"/".to_vec());
        index.children.insert(b"/".to_vec(), Vec::new());
        index
    }

    pub fn len(&self) -> usize {
        self.nodes.len() - 1
    }

    pub fn get(&self, path: &VfsPath) -> Option<&Node> {
        self.nodes.get(&key(path.as_bytes()))
    }

    /// Children of a folder as `(name, node)`; `None` if `path` isn't a folder.
    pub fn children(&self, path: &VfsPath) -> Option<impl Iterator<Item = (VfsPath, &Node)>> {
        let dir = key(path.as_bytes());
        let names = self.children.get(&dir)?;
        Some(names.iter().filter_map(move |name| {
            let node = self.nodes.get(&child_key(&dir, name))?;
            Some((VfsPath::from_bytes(name.clone()), node))
        }))
    }

    /// Follows symlinks (all known to stay inside the archive) to the entry they name.
    pub fn resolve(&self, path: &VfsPath) -> Option<(Vec<u8>, &Node)> {
        let mut current = key(path.as_bytes());
        for _ in 0..16 {
            let node = self.nodes.get(&current)?;
            match &node.meta.kind {
                EntryKind::Symlink { target, .. } => {
                    current = self.resolve_through_links(parent_of(&current), target.as_bytes())?;
                }
                _ => return Some((current, node)),
            }
        }
        None
    }

    fn lookup_node(&self, path: &[u8]) -> Option<&Node> {
        self.nodes.get(path).or_else(|| self.folded.get(&fold_path(path)).and_then(|canon| self.nodes.get(canon)))
    }

    /// Resolves `target` from `base`, following any intermediate symlinks in the archive and
    /// returning `None` if it climbs above `/` or loops.
    fn resolve_through_links(&self, base: &[u8], target: &[u8]) -> Option<Vec<u8>> {
        match self.follow(base, target) {
            Followed::Inside(p) => Some(p),
            Followed::Escapes | Followed::Loops => None,
        }
    }

    fn follow(&self, base: &[u8], target: &[u8]) -> Followed {
        match self.follow_inner(base, target) {
            Ok(p) => Followed::Inside(p),
            Err(true) => Followed::Loops,
            Err(false) => Followed::Escapes,
        }
    }

    /// `Err(true)`: a loop (harmless when extracted: links are written as links); `Err(false)`:
    /// points outside the archive.
    fn follow_inner(&self, base: &[u8], target: &[u8]) -> Result<Vec<u8>, bool> {
        if target.first() == Some(&b'/') || target.is_empty() || target.contains(&0) {
            return Err(false);
        }
        let mut parts: Vec<Vec<u8>> =
            base.split(|b| *b == b'/').filter(|c| !c.is_empty()).map(|c| c.to_vec()).collect();
        let mut queue: VecDeque<Vec<u8>> = target.split(|b| *b == b'/').map(|c| c.to_vec()).collect();
        // A link seen twice is a loop (harmless: listing shows a broken link). A very long
        // chain that never repeats counts as unsafe, so a chain can't hide an escape.
        let mut seen: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
        while let Some(comp) = queue.pop_front() {
            match comp.as_slice() {
                b"" | b"." => {}
                b".." => {
                    parts.pop().ok_or(false)?;
                }
                c if c.split(|b| *b == b'\\').any(|p| p == b"..") => return Err(false),
                _ => {
                    parts.push(comp);
                    let cur = parts_to_path(&parts);
                    if let Some(Node { meta: EntryMeta { kind: EntryKind::Symlink { target: t2, .. }, .. }, .. }) =
                        self.lookup_node(&cur)
                    {
                        if !seen.insert(cur.clone()) {
                            return Err(true);
                        }
                        if seen.len() > 4096 {
                            return Err(false);
                        }
                        let tb = t2.as_bytes();
                        if tb.first() == Some(&b'/') || tb.is_empty() || tb.contains(&0) {
                            return Err(false);
                        }
                        parts.pop();
                        for seg in tb.split(|b| *b == b'/').rev() {
                            queue.push_front(seg.to_vec());
                        }
                    }
                }
            }
        }
        Ok(parts_to_path(&parts))
    }

    /// Re-validates every symlink in the archive after all entries are known, catching
    /// multi-hop symlink chains (e.g. `d/s1 -> ..`, `d/s2 -> s1/..`) and loops.
    pub fn validate_symlinks(&self) -> Result<(), VfsError> {
        for (path, node) in &self.nodes {
            if let EntryKind::Symlink { target, .. } = &node.meta.kind
                && matches!(self.follow(parent_of(path), target.as_bytes()), Followed::Escapes)
            {
                return Err(unsafe_entry(path, "is a symlink chain that points outside the archive"));
            }
        }
        Ok(())
    }

    /// Adds one entry, refusing the archive if it is unsafe.
    pub fn add(&mut self, e: RawEntry<'_>) -> Result<(), VfsError> {
        if self.nodes.len() >= MAX_ENTRIES {
            return Err(VfsError::Other(
                format!("This archive has more than {MAX_ENTRIES} entries, too many to list.").into(),
            ));
        }
        let Some(path) = normalize(e.name)? else { return Ok(()) }; // `./` and the like
        let name = path[path.iter().rposition(|b| *b == b'/').unwrap_or(0) + 1..].to_vec();
        self.ensure_parents(&path, e.name)?;
        let folded = fold_path(&path);
        if let Some(canon) = self.folded.get(&folded)
            && let Some(existing) = self.nodes.get(canon)
        {
            let same_kind = matches!(
                (&existing.meta.kind, &e.kind),
                (EntryKind::Dir, RawKind::Dir)
                    | (EntryKind::File, RawKind::File | RawKind::HardLink { .. })
                    | (EntryKind::Symlink { .. }, RawKind::Symlink { .. })
                    | (EntryKind::Other, RawKind::Other)
            );
            // The same path as another type (a file over a folder): refused. Names that differ
            // only in case (a Linux `README` next to `readme/`) are fine unless a symlink is
            // involved, which could redirect writes on a case-insensitive disk.
            let involves_link =
                matches!(e.kind, RawKind::Symlink { .. }) || matches!(existing.meta.kind, EntryKind::Symlink { .. });
            if canon == &path && !same_kind {
                return Err(unsafe_entry(e.name, "replaces an existing entry of a different type"));
            }
            if canon != &path && involves_link {
                return Err(unsafe_entry(e.name, "collides in case with a symlink"));
            }
        }
        let file_meta = |kind: EntryKind, size: Option<u64>| EntryMeta {
            kind,
            size,
            modified: e.modified,
            created: None,
            permissions: e.mode.map(|m| m & 0o7777),
            hidden: name.first() == Some(&b'.'),
            dataless: false,
        };
        let node = match e.kind {
            RawKind::Dir => {
                if let Some(existing) = self.nodes.get_mut(&path)
                    && existing.meta.kind == EntryKind::Dir
                {
                    existing.meta = dir_meta(e.modified, e.mode, &name);
                    return Ok(());
                }
                self.children.entry(path.clone()).or_default();
                Node { meta: dir_meta(e.modified, e.mode, &name), loc: Locator::None }
            }
            RawKind::File => Node { meta: file_meta(EntryKind::File, Some(e.size)), loc: e.loc },
            RawKind::Other => Node { meta: file_meta(EntryKind::Other, None), loc: Locator::None },
            RawKind::Symlink { target } => {
                if self.children.get(&path).is_some_and(|c| !c.is_empty()) {
                    return Err(unsafe_entry(e.name, "replaces a folder with a symlink"));
                }
                let resolved = resolve_relative(parent_of(&path), target)
                    .ok_or_else(|| unsafe_entry(e.name, "is a symlink that points outside the archive"))?;
                let target_is_dir = self.nodes.get(&resolved).map(|n| n.meta.kind == EntryKind::Dir);
                let kind = EntryKind::Symlink { target: VfsPath::from_bytes(target.to_vec()), target_is_dir };
                self.children.remove(&path);
                Node { meta: file_meta(kind, None), loc: Locator::None }
            }
            RawKind::HardLink { target } => {
                let target =
                    normalize(target)?.ok_or_else(|| unsafe_entry(e.name, "is a hard link to the archive's root"))?;
                match self.nodes.get(&target) {
                    Some(t) if t.meta.kind == EntryKind::File => {
                        Node { meta: file_meta(EntryKind::File, t.meta.size), loc: t.loc }
                    }
                    _ => Node { meta: file_meta(EntryKind::Other, None), loc: Locator::None },
                }
            }
        };
        self.folded.entry(folded).or_insert_with(|| path.clone());
        if self.nodes.insert(path.clone(), node).is_none() {
            self.children.entry(parent_of(&path).to_vec()).or_default().push(name);
        }
        Ok(())
    }

    /// Creates implicit folders for an entry's ancestors (zips often list only files), and
    /// refuses entries that would be written through a symlink (case-insensitively as well).
    fn ensure_parents(&mut self, path: &[u8], raw: &[u8]) -> Result<(), VfsError> {
        let mut ends: Vec<usize> =
            path.iter().enumerate().skip(1).filter(|(_, b)| **b == b'/').map(|(i, _)| i).collect();
        ends.reverse();
        // Walk from the nearest ancestor up until one exists.
        let mut missing = Vec::new();
        for end in ends.iter().copied().chain(std::iter::once(0)) {
            let ancestor = if end == 0 { &b"/"[..] } else { &path[..end] };
            match self.nodes.get(ancestor) {
                Some(n) if n.meta.kind == EntryKind::Dir => break,
                Some(_) => return Err(unsafe_entry(raw, "is inside a symlink or file")),
                // Only a symlink that differs in case is a danger (it could redirect writes on a
                // case-insensitive disk); a file or folder that differs in case is just a name.
                None => match self.lookup_node(ancestor) {
                    Some(n) if matches!(n.meta.kind, EntryKind::Symlink { .. }) => {
                        return Err(unsafe_entry(raw, "is inside a symlink"));
                    }
                    _ => missing.push(ancestor.to_vec()),
                },
            }
        }
        for dir in missing.into_iter().rev() {
            let name = dir[dir.iter().rposition(|b| *b == b'/').unwrap_or(0) + 1..].to_vec();
            self.nodes.insert(dir.clone(), Node { meta: dir_meta(None, None, &name), loc: Locator::None });
            self.folded.entry(fold_path(&dir)).or_insert_with(|| dir.clone());
            self.children.entry(dir.clone()).or_default();
            self.children.entry(parent_of(&dir).to_vec()).or_default().push(name);
        }
        Ok(())
    }
}

enum Followed {
    Inside(Vec<u8>),
    Escapes,
    /// A link that leads back to itself. Listing it just shows a broken link.
    Loops,
}

fn fold_path(path: &[u8]) -> Vec<u8> {
    match std::str::from_utf8(path) {
        Ok(s) => s.to_lowercase().into_bytes(),
        Err(_) => path.to_ascii_lowercase(),
    }
}

fn parts_to_path(parts: &[Vec<u8>]) -> Vec<u8> {
    if parts.is_empty() {
        return b"/".to_vec();
    }
    let mut out = Vec::new();
    for p in parts {
        out.push(b'/');
        out.extend_from_slice(p);
    }
    out
}

fn unsafe_entry(raw: &[u8], why: &str) -> VfsError {
    VfsError::UnsafeArchive(format!(
        "Dusk Commander didn't open this archive: the entry \u{201c}{}\u{201d} {why}. Extracting it could write files outside the destination folder.",
        String::from_utf8_lossy(raw)
    ))
}

/// `a/./b//c` → `/a/b/c`. Absolute names are read relative to the archive root (as `tar`
/// does). `..` anywhere is refused, also between backslashes, since Windows tools treat `\`
/// as a separator. `None` for names that are only the root.
pub(crate) fn normalize(raw: &[u8]) -> Result<Option<Vec<u8>>, VfsError> {
    if raw.contains(&0) {
        return Err(unsafe_entry(raw, "has a NUL byte in its name"));
    }
    let mut out = Vec::with_capacity(raw.len() + 1);
    for comp in raw.split(|b| *b == b'/') {
        if comp.is_empty() || comp == b"." {
            continue;
        }
        if comp.split(|b| *b == b'\\').any(|c| c == b"..") {
            return Err(unsafe_entry(raw, "climbs out of the archive with \u{201c}..\u{201d}"));
        }
        out.push(b'/');
        out.extend_from_slice(comp);
    }
    Ok((!out.is_empty()).then_some(out))
}

fn key(path: &[u8]) -> Vec<u8> {
    match normalize(path) {
        Ok(Some(k)) => k,
        _ => b"/".to_vec(),
    }
}

fn child_key(dir: &[u8], name: &[u8]) -> Vec<u8> {
    let mut k = if dir == b"/" { Vec::new() } else { dir.to_vec() };
    k.push(b'/');
    k.extend_from_slice(name);
    k
}

fn parent_of(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|b| *b == b'/') {
        Some(0) | None => b"/",
        Some(i) => &path[..i],
    }
}

/// Resolves a symlink target against the folder holding the link. `None` if it is absolute
/// or climbs above the archive root.
fn resolve_relative(base: &[u8], target: &[u8]) -> Option<Vec<u8>> {
    if target.first() == Some(&b'/') || target.is_empty() || target.contains(&0) {
        return None;
    }
    let mut parts: Vec<&[u8]> = base.split(|b| *b == b'/').filter(|c| !c.is_empty()).collect();
    for comp in target.split(|b| *b == b'/') {
        match comp {
            b"" | b"." => {}
            b".." => {
                parts.pop()?;
            }
            c if c.split(|b| *b == b'\\').any(|p| p == b"..") => return None,
            c => parts.push(c),
        }
    }
    let mut out = Vec::new();
    for p in parts {
        out.push(b'/');
        out.extend_from_slice(p);
    }
    if out.is_empty() {
        out.push(b'/');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &[u8]) -> RawEntry<'_> {
        RawEntry { name, kind: RawKind::File, size: 1, modified: None, mode: None, loc: Locator::None }
    }

    fn link<'a>(name: &'a [u8], target: &'a [u8]) -> RawEntry<'a> {
        RawEntry { name, kind: RawKind::Symlink { target }, size: 0, modified: None, mode: None, loc: Locator::None }
    }

    #[test]
    fn implicit_folders_and_listing() {
        let mut ix = Index::new();
        ix.add(file(b"a/b/c.txt")).unwrap();
        ix.add(file(b"./top.txt")).unwrap();
        ix.add(file(b"/abs/x")).unwrap();
        let root: Vec<_> = ix.children(&VfsPath::root()).unwrap().map(|(n, _)| n).collect();
        assert_eq!(root.len(), 3);
        assert!(ix.get(&VfsPath::from_bytes("/a/b")).unwrap().meta.is_dir_like());
        assert_eq!(ix.children(&VfsPath::from_bytes("/a/b")).unwrap().count(), 1);
        assert!(ix.get(&VfsPath::from_bytes("/abs/x")).is_some());
    }

    #[test]
    fn refuses_traversal() {
        for bad in [&b"../evil"[..], b"a/../../evil", b"a/..\\..\\evil", b"ok/\0x"] {
            let mut ix = Index::new();
            assert!(matches!(ix.add(file(bad)), Err(VfsError::UnsafeArchive(_))), "{bad:?}");
        }
    }

    #[test]
    fn refuses_symlinks_out_of_the_root_and_writes_through_them() {
        let mut ix = Index::new();
        assert!(ix.add(link(b"etc", b"/etc")).is_err());
        let mut ix = Index::new();
        assert!(ix.add(link(b"a/up", b"../../x")).is_err());
        let mut ix = Index::new();
        ix.add(link(b"a/ok", b"../b")).unwrap();
        assert!(matches!(ix.add(file(b"a/ok/passwd")), Err(VfsError::UnsafeArchive(_))));
        let mut ix = Index::new();
        ix.add(file(b"d/x")).unwrap();
        assert!(ix.add(link(b"d", b"e")).is_err());
        // Multi-hop symlink chain escape.
        let mut ix = Index::new();
        ix.add(link(b"d/s1", b"..")).unwrap();
        ix.add(link(b"d/s2", b"s1/..")).unwrap();
        assert!(matches!(ix.validate_symlinks(), Err(VfsError::UnsafeArchive(_))));
        // Case-insensitive APFS symlink bypass.
        let mut ix = Index::new();
        ix.add(link(b"Sub/Link", b"..")).unwrap();
        assert!(matches!(ix.add(file(b"sub/link/pwn")), Err(VfsError::UnsafeArchive(_))));
        // A symlink loop is not an escape.
        let mut ix = Index::new();
        ix.add(link(b"a", b"b")).unwrap();
        ix.add(link(b"b", b"a")).unwrap();
        assert!(ix.validate_symlinks().is_ok());
        // Names differing only in case (no symlink) are fine.
        let mut ix = Index::new();
        ix.add(file(b"README")).unwrap();
        ix.add(file(b"readme/notes.txt")).unwrap();
        // File overwriting an existing folder.
        let mut ix = Index::new();
        ix.add(file(b"dir/child")).unwrap();
        assert!(matches!(ix.add(file(b"dir")), Err(VfsError::UnsafeArchive(_))));
    }

    #[test]
    fn resolves_links_inside_the_archive() {
        let mut ix = Index::new();
        ix.add(file(b"real/f")).unwrap();
        ix.add(link(b"l", b"real/f")).unwrap();
        let (path, node) = ix.resolve(&VfsPath::from_bytes("/l")).unwrap();
        assert_eq!(path, b"/real/f");
        assert_eq!(node.meta.kind, EntryKind::File);
    }
}
