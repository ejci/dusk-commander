//! Context Recipes (SPEC §2.6, M9): named sets of paths and globs to pack, saved per
//! repository in `recipes.json` in the support folder (never inside the repository).
//!
//! A recipe entry is relative to the repository root: a file (`src/main.rs`), a folder
//! (`docs/`, everything in it), or a glob (`crates/*/src/**/*.rs`, `**/README.md`).

use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::prefs::repo_root;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipe {
    pub name: String,
    pub paths: Vec<String>,
}

/// Most files one glob recipe expands to.
pub const MAX_FILES: usize = 20_000;

fn file(support: &Path) -> PathBuf {
    support.join("recipes.json")
}

fn read_all(support: &Path) -> BTreeMap<String, Vec<Recipe>> {
    std::fs::read(file(support)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

fn write_all(support: &Path, all: &BTreeMap<String, Vec<Recipe>>) -> std::io::Result<()> {
    std::fs::create_dir_all(support)?;
    let target = file(support);
    let tmp = support.join(format!(".recipes.{}.{}.tmp", std::process::id(), NEXT_TMP.fetch_add(1, Ordering::Relaxed)));
    let bytes = serde_json::to_vec_pretty(all).map_err(std::io::Error::other)?;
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

fn key(folder: &Path) -> String {
    repo_root(folder).to_string_lossy().into_owned()
}

/// The recipes of the repository around `folder`, by name. Blocking: call on `IoRuntime`.
pub fn load(support: &Path, folder: &Path) -> Vec<Recipe> {
    let mut list = read_all(support).remove(&key(folder)).unwrap_or_default();
    list.sort_by_key(|r| r.name.to_lowercase());
    list
}

/// Saves `recipe` for the repository around `folder`, replacing one with the same name
/// (ignoring case). Blocking.
pub fn save(support: &Path, folder: &Path, recipe: Recipe) -> std::io::Result<()> {
    let mut all = read_all(support);
    let list = all.entry(key(folder)).or_default();
    list.retain(|r| !r.name.eq_ignore_ascii_case(&recipe.name));
    list.push(recipe);
    write_all(support, &all)
}

/// Deletes the recipe `name` of the repository around `folder`. Blocking.
pub fn delete(support: &Path, folder: &Path, name: &str) -> std::io::Result<()> {
    let mut all = read_all(support);
    let k = key(folder);
    if let Some(list) = all.get_mut(&k) {
        list.retain(|r| r.name != name);
        if list.is_empty() {
            all.remove(&k);
        }
    }
    write_all(support, &all)
}

/// `paths` (absolute, inside `root`) as recipe entries: relative, folders ending in `/`.
pub fn entries_for(root: &Path, paths: &[(PathBuf, bool)]) -> Vec<String> {
    let mut out: Vec<String> = paths
        .iter()
        .filter_map(|(p, is_dir)| {
            let rel = p.strip_prefix(root).ok()?.to_string_lossy().into_owned();
            Some(match (rel.is_empty(), is_dir) {
                (true, _) => "./".to_string(),
                (false, true) => format!("{rel}/"),
                (false, false) => rel,
            })
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

fn is_glob(entry: &str) -> bool {
    entry.contains(['*', '?', '[', '{'])
}

/// What a recipe stands for under `root`: existing files and folders, plus the files the
/// globs match (walking `root`, honouring `.gitignore` when `respect_ignore`). Missing entries
/// are returned separately. Blocking: call on `IoRuntime`.
pub fn resolve(root: &Path, recipe: &Recipe, respect_ignore: bool) -> (Vec<(PathBuf, bool)>, Vec<String>) {
    let mut found: Vec<(PathBuf, bool)> = Vec::new();
    let mut missing = Vec::new();
    let mut globs = globset::GlobSetBuilder::new();
    let mut any_glob = false;
    let canon_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    for entry in &recipe.paths {
        let e = entry.trim();
        if e.is_empty() {
            continue;
        }
        if is_glob(e) {
            match globset::GlobBuilder::new(e.trim_start_matches("./")).literal_separator(true).build() {
                Ok(g) => {
                    globs.add(g);
                    any_glob = true;
                }
                Err(_) => missing.push(entry.clone()),
            }
            continue;
        }
        let rel = e.trim_start_matches("./").trim_end_matches('/');
        let path = if rel.is_empty() { root.to_path_buf() } else { root.join(rel) };
        // Entries must stay inside the repository (even after resolving symlinks).
        if rel.split('/').any(|c| c == "..") {
            missing.push(entry.clone());
            continue;
        }
        match (std::fs::symlink_metadata(&path), std::fs::canonicalize(&path)) {
            (Ok(m), Ok(canon)) if canon.starts_with(&canon_root) => found.push((path, m.is_dir())),
            _ => missing.push(entry.clone()),
        }
    }
    if any_glob && let Ok(set) = globs.build() {
        let walk = ignore::WalkBuilder::new(root)
            .hidden(false)
            .ignore(respect_ignore)
            .git_ignore(respect_ignore)
            .git_exclude(respect_ignore)
            .git_global(respect_ignore)
            .require_git(false)
            .follow_links(false)
            .filter_entry(|e| e.file_name() != ".git")
            .build();
        let mut matched = 0usize;
        for entry in walk.flatten() {
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let Ok(rel) = entry.path().strip_prefix(root) else { continue };
            if set.is_match(rel) {
                found.push((entry.path().to_path_buf(), false));
                matched += 1;
                if matched >= MAX_FILES {
                    break;
                }
            }
        }
    }
    found.sort();
    found.dedup();
    (found, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_per_repository_and_resolved() {
        let support = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let repo = work.path().join("repo");
        for d in [".git", "src/ui", "docs", "target"] {
            std::fs::create_dir_all(repo.join(d)).unwrap();
        }
        for f in ["src/main.rs", "src/ui/pane.rs", "src/ui/notes.md", "docs/a.md", "target/gen.rs", "README.md"] {
            std::fs::write(repo.join(f), "x").unwrap();
        }
        std::fs::write(repo.join(".gitignore"), "target/\n").unwrap();

        let entries = entries_for(&repo, &[(repo.join("docs"), true), (repo.join("README.md"), false)]);
        assert_eq!(entries, vec!["README.md", "docs/"]);
        let recipe = Recipe {
            name: "UI".into(),
            paths: vec!["**/*.rs".into(), "docs/".into(), "gone.txt".into(), "../outside".into()],
        };
        save(support.path(), &repo.join("src/ui"), recipe.clone()).unwrap();
        assert_eq!(load(support.path(), &repo.join("docs")), vec![recipe.clone()]);
        assert!(load(support.path(), work.path()).is_empty());

        let (found, missing) = resolve(&repo, &recipe, true);
        let rel: Vec<String> =
            found.iter().map(|(p, _)| p.strip_prefix(&repo).unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(rel, vec!["docs", "src/main.rs", "src/ui/pane.rs"]);
        assert_eq!(missing, vec!["gone.txt", "../outside"]);
        // With .gitignore off, the ignored build output matches too.
        assert_eq!(resolve(&repo, &recipe, false).0.len(), 4);

        // Same name replaces; delete removes.
        save(support.path(), &repo, Recipe { name: "ui".into(), paths: vec!["README.md".into()] }).unwrap();
        assert_eq!(load(support.path(), &repo).len(), 1);
        delete(support.path(), &repo, "ui").unwrap();
        assert!(load(support.path(), &repo).is_empty());

        // Symlink pointing outside the repo is rejected.
        let outside = work.path().join("secret.txt");
        std::fs::write(&outside, "secret").unwrap();
        std::os::unix::fs::symlink(&outside, repo.join("escape.txt")).unwrap();
        let (found, missing) = resolve(&repo, &Recipe { name: "sym".into(), paths: vec!["escape.txt".into()] }, true);
        assert!(found.is_empty());
        assert_eq!(missing, vec!["escape.txt"]);
    }
}
