//! Files on the macOS pasteboard (SPEC §2.2): `Cmd+C` puts file URLs there the way Finder
//! does, `Cmd+V` reads them back. Only local files can go on the pasteboard.

use dusk_vfs::VfsUri;

/// Puts `uris` on the pasteboard as files (Finder can paste them). Returns `false` without
/// touching the pasteboard if any item isn't a local file (e.g. inside an archive).
pub fn write_files(uris: &[VfsUri]) -> bool {
    let Some(paths) = uris.iter().map(|u| u.local_path().map(|p| p.to_path_buf())).collect::<Option<Vec<_>>>() else {
        return false;
    };
    dusk_macos::write_file_urls(&paths)
}

/// Puts the full paths of `uris` on the pasteboard as text, one per line. Items that aren't
/// local files are written as Dusk Commander URIs (`zip:local:///a.zip!/etc`).
pub fn write_paths(uris: &[VfsUri]) -> bool {
    let text: Vec<String> = uris
        .iter()
        .map(|u| match u.local_path() {
            Some(p) => p.to_string_lossy().into_owned(),
            None => u.to_string(),
        })
        .collect();
    dusk_macos::write_text(&text.join("\n"))
}

/// Puts `text` on the pasteboard as plain text.
pub fn write_text(text: &str) -> bool {
    dusk_macos::write_text(text)
}

/// Files on the pasteboard, if any.
pub fn read_files() -> Vec<VfsUri> {
    dusk_macos::read_file_urls().into_iter().map(VfsUri::local).collect()
}
