//! Build-Folder Cleanup's scan (SPEC §2.11, M13 part 4): build and dependency folders under a
//! folder tree, and optionally the macOS developer caches, with their size, owning project and
//! last change. Reads only; the UI moves what the user picks to the Trash through the transfer
//! engine.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

/// Folder names that hold build output or downloaded dependencies.
pub const BUILD_DIRS: &[&str] =
    &["node_modules", "target", ".venv", "DerivedData", ".next", "dist", ".turbo", ".gradle", ".nuxt", ".parcel-cache"];

/// Some names are ambiguous (`dist`, `target`): they only count next to a manifest that makes
/// them build output.
fn owned_by_build(name: &str, parent: &Path) -> bool {
    let has = |f: &str| parent.join(f).exists();
    match name {
        "target" => has("Cargo.toml") || has("pom.xml"),
        "dist" | ".next" | ".turbo" | ".nuxt" | ".parcel-cache" => has("package.json"),
        ".gradle" => {
            has("build.gradle") || has("build.gradle.kts") || has("settings.gradle") || has("settings.gradle.kts")
        }
        ".venv" => {
            has("pyproject.toml")
                || has("requirements.txt")
                || has("setup.py")
                || parent.join(".venv/pyvenv.cfg").exists()
        }
        _ => true,
    }
}

/// One folder that may be cleaned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub path: PathBuf,
    /// The project folder it belongs to (or a description, for developer caches).
    pub owner: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// A macOS developer cache rather than a build folder.
    pub cache: bool,
}

/// The macOS developer caches (SPEC §2.11), those that exist.
pub fn developer_caches(home: &Path) -> Vec<(PathBuf, &'static str)> {
    let mut out = vec![
        (home.join("Library/Developer/Xcode/DerivedData"), "Xcode build data"),
        (home.join("Library/Developer/Xcode/iOS DeviceSupport"), "Xcode device support"),
        (home.join("Library/Developer/CoreSimulator/Caches"), "Simulator caches"),
        (home.join("Library/Caches/Homebrew"), "Homebrew downloads"),
        (home.join(".cargo/registry/cache"), "Cargo downloads"),
        (home.join(".pnpm-store"), "pnpm store"),
        (home.join("Library/pnpm/store"), "pnpm store"),
    ];
    out.retain(|(p, _)| p.is_dir());
    out
}

/// Finds build folders under `root` (not descending into them, hidden folders other than the
/// build names, or `.git`), then sizes each. `on_found` is called as they are found, so the
/// view fills in while sizes are still counted. Blocking.
pub fn scan(
    root: &Path,
    home: &Path,
    caches: bool,
    cancel: &AtomicBool,
    mut on_found: impl FnMut(Vec<Candidate>),
) -> Vec<Candidate> {
    let mut found = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) || visited > 500_000 {
            break;
        }
        visited += 1;
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut subdirs = Vec::new();
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if !t.is_dir() {
                continue;
            }
            let name = e.file_name();
            let Some(name) = name.to_str() else { continue };
            let path = e.path();
            if BUILD_DIRS.contains(&name) && owned_by_build(name, &dir) {
                let owner = dir.strip_prefix(root).ok().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
                let project = if owner == Path::new(".") {
                    root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())
                } else {
                    owner.display().to_string()
                };
                found.push(Candidate { path, owner: project, size: 0, modified: None, cache: false });
                continue;
            }
            if name.starts_with('.') || depth >= 24 {
                continue;
            }
            subdirs.push((path, depth + 1));
        }
        stack.extend(subdirs);
    }
    if caches {
        for (path, what) in developer_caches(home) {
            if !found.iter().any(|c| path.starts_with(&c.path)) {
                found.push(Candidate { path, owner: what.to_string(), size: 0, modified: None, cache: true });
            }
        }
    }
    on_found(found.clone());
    for c in &mut found {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        c.size = crate::deps::disk_usage(&c.path);
        c.modified = std::fs::metadata(&c.path).and_then(|m| m.modified()).ok();
    }
    found.sort_by_key(|c| std::cmp::Reverse(c.size));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_build_folders_only_where_a_manifest_owns_them() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let mk = |p: &str| std::fs::create_dir_all(root.join(p)).unwrap();
        let touch = |p: &str, len: usize| std::fs::write(root.join(p), vec![0u8; len]).unwrap();
        mk("web/node_modules/react");
        touch("web/package.json", 2);
        touch("web/node_modules/react/index.js", 10_000);
        mk("web/dist");
        mk("rs/target/debug");
        touch("rs/Cargo.toml", 2);
        mk("docs/target"); // no Cargo.toml: someone's folder named target
        mk("docs/dist"); // no package.json
        mk("web/node_modules/x/node_modules"); // not descended into
        let found = scan(root, root, false, &AtomicBool::new(false), |_| {});
        let mut names: Vec<String> =
            found.iter().map(|c| c.path.strip_prefix(root).unwrap().display().to_string()).collect();
        names.sort();
        assert_eq!(names, ["rs/target", "web/dist", "web/node_modules"]);
        assert_eq!(found[0].path, root.join("web/node_modules"), "largest first");
        assert!(found[0].size >= 10_000);
        assert_eq!(found[0].owner, "web");
    }
}
