//! The last-used Copy as LLM Context settings, remembered per repository (SPEC §2.6), in
//! `context.json` in the support folder. Only choices are stored, never file contents.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Destination {
    Clipboard,
    /// A file in the folder of the other pane.
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prefs {
    /// `true` for Markdown, `false` for XML.
    pub markdown: bool,
    pub tree_header: bool,
    pub destination: Destination,
    /// Older `context.json` files don't have it.
    #[serde(default = "yes")]
    pub respect_ignore: bool,
}

fn yes() -> bool {
    true
}

fn file(support: &Path) -> PathBuf {
    support.join("context.json")
}

/// The repository around `folder` (the nearest folder with `.git`), or `folder` itself.
pub fn repo_root(folder: &Path) -> PathBuf {
    folder.ancestors().find(|a| a.join(".git").exists()).unwrap_or(folder).to_path_buf()
}

fn read_all(support: &Path) -> BTreeMap<String, Prefs> {
    std::fs::read(file(support)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// What was used last in the repository around `folder`. Blocking: call on `IoRuntime`.
pub fn load(support: &Path, folder: &Path) -> Option<Prefs> {
    read_all(support).get(&repo_root(folder).to_string_lossy().into_owned()).copied()
}

/// Remembers `prefs` for the repository around `folder`. Blocking: call on `IoRuntime`.
pub fn save(support: &Path, folder: &Path, prefs: Prefs) -> std::io::Result<()> {
    let mut all = read_all(support);
    let key = repo_root(folder).to_string_lossy().into_owned();
    if all.get(&key) == Some(&prefs) {
        return Ok(());
    }
    all.insert(key, prefs);
    // Old entries go first once there are many.
    while all.len() > 500 {
        let first = all.keys().next().cloned().unwrap_or_default();
        all.remove(&first);
    }
    std::fs::create_dir_all(support)?;
    static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
    let target = file(support);
    let tmp = support.join(format!(".context.{}.{}.tmp", std::process::id(), NEXT_TMP.fetch_add(1, Ordering::Relaxed)));
    let bytes = serde_json::to_vec_pretty(&all).map_err(std::io::Error::other)?;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    if let Err(e) = f.write_all(&bytes) {
        drop(f);
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    drop(f);
    std::fs::rename(&tmp, &target).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembered_per_repository() {
        let support = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let repo = work.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src/ui")).unwrap();
        let p = Prefs { markdown: true, tree_header: false, destination: Destination::File, respect_ignore: false };
        save(support.path(), &repo.join("src"), p).unwrap();
        assert_eq!(load(support.path(), &repo.join("src/ui")), Some(p));
        assert_eq!(load(support.path(), work.path()), None);
    }
}
