//! Finder tags (SPEC M8): read from the `com.apple.metadata:_kMDItemUserTags` extended
//! attribute (a binary plist of `"Name\nColor"` strings), written through `NSURL` so Finder
//! and Spotlight see the change. Local files only; blocking — call on the I/O runtime.

use std::collections::HashMap;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use dusk_vfs::VfsPath;

const XATTR: &str = "com.apple.metadata:_kMDItemUserTags";

/// One tag. `color` is Finder's index: 0 none, 1 gray, 2 green, 3 purple, 4 blue,
/// 5 yellow, 6 red, 7 orange.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Tag {
    pub name: String,
    pub color: u8,
}

/// Parses the attribute's plist (binary or XML).
pub fn parse(bytes: &[u8]) -> Vec<Tag> {
    let Ok(plist::Value::Array(items)) = plist::Value::from_reader(std::io::Cursor::new(bytes)) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|v| v.as_string())
        .map(|s| match s.rsplit_once('\n') {
            Some((name, color)) => Tag { name: name.to_string(), color: color.trim().parse().unwrap_or(0).min(7) },
            None => Tag { name: s.to_string(), color: 0 },
        })
        .filter(|t| !t.name.is_empty())
        .collect()
}

fn xattr(path: &Path) -> Option<Vec<u8>> {
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let c_name = CString::new(XATTR).ok()?;
    // SAFETY: valid C strings; a null buffer asks for the size.
    let len =
        unsafe { libc::getxattr(c_path.as_ptr(), c_name.as_ptr(), std::ptr::null_mut(), 0, 0, libc::XATTR_NOFOLLOW) };
    if len <= 0 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    // SAFETY: the buffer holds `len` bytes.
    let got = unsafe {
        libc::getxattr(c_path.as_ptr(), c_name.as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, libc::XATTR_NOFOLLOW)
    };
    (got > 0).then(|| {
        buf.truncate(got as usize);
        buf
    })
}

/// The tags of one item (empty when it has none).
pub fn read(path: &Path) -> Vec<Tag> {
    xattr(path).map(|b| parse(&b)).unwrap_or_default()
}

/// The tags of a folder's items, for those that have any.
pub fn read_folder(dir: &Path, names: &[VfsPath]) -> HashMap<VfsPath, Vec<Tag>> {
    names
        .iter()
        .filter_map(|n| {
            let tags = read(&dir.join(n.as_os_str()));
            (!tags.is_empty()).then(|| (n.clone(), tags))
        })
        .collect()
}

/// Replaces the item's tags with `names` (Finder picks the colors of known tags).
pub fn write(path: &Path, names: &[String]) -> Result<(), String> {
    dusk_macos::set_tag_names(path, names)
}

/// Tag names typed as `Red, Work, Project X`: trimmed, empty and repeated ones dropped.
pub fn parse_names(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in text.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(name)) {
            out.push(name.to_string());
        }
    }
    out
}

/// An item's tags after editing the tags several items share: the shared ones removed from
/// the field are taken off, added ones are put on, and tags only this item had stay.
pub fn merge(current: &[String], shared: &[String], typed: &[String]) -> Vec<String> {
    let has = |list: &[String], name: &str| list.iter().any(|n| n.eq_ignore_ascii_case(name));
    let mut out: Vec<String> = current.iter().filter(|n| !has(shared, n) || has(typed, n)).cloned().collect();
    for name in typed {
        if !has(&out, name) {
            out.push(name.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_tags_only_some_items_have() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // Both items had Work; this one also had Red. Work is removed, Blue added.
        assert_eq!(merge(&s(&["Red", "Work"]), &s(&["Work"]), &s(&["Blue"])), s(&["Red", "Blue"]));
        // Nothing changed in the field: nothing changes on the item.
        assert_eq!(merge(&s(&["Red", "Work"]), &s(&["Work"]), &s(&["work"])), s(&["Red", "Work"]));
    }

    #[test]
    fn parses_tags_and_names() {
        let mut buf = Vec::new();
        plist::Value::Array(vec!["Red\n6".into(), "Work".into(), "Blue\n4".into()]).to_writer_binary(&mut buf).unwrap();
        let tags = parse(&buf);
        assert_eq!(
            tags,
            vec![
                Tag { name: "Red".into(), color: 6 },
                Tag { name: "Work".into(), color: 0 },
                Tag { name: "Blue".into(), color: 4 },
            ]
        );
        assert!(parse(b"junk").is_empty());
        assert_eq!(parse_names(" Red, work ,, Work, Project X "), vec!["Red", "work", "Project X"]);
    }

    #[test]
    fn reads_and_writes_a_real_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "x").unwrap();
        assert!(read(&file).is_empty());
        write(&file, &["Red".into(), "Dusk Commander Test".into()]).unwrap();
        let names: Vec<String> = read(&file).into_iter().map(|t| t.name).collect();
        assert_eq!(names, vec!["Red", "Dusk Commander Test"]);
        let map = read_folder(dir.path(), &[VfsPath::from_bytes("a.txt"), VfsPath::from_bytes("missing")]);
        assert_eq!(map.len(), 1);
        write(&file, &[]).unwrap();
        assert!(read(&file).is_empty());
    }
}
