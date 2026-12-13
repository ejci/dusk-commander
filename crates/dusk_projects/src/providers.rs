//! The built-in providers: npm / pnpm / yarn / bun, cargo, and Homebrew (a `Brewfile`).

use std::path::{Path, PathBuf};

use crate::tasks::{Source, Task, line_of};
use crate::{Detected, Pin, Pins, ProjectProvider, read_small};

/// Every provider, in badge order.
pub static PROVIDERS: &[&dyn ProjectProvider] = &[&Node, &Cargo, &Brew];

/// `package.json`: the manager from `packageManager`, else from the nearest lockfile.
pub struct Node;

/// Lockfiles and the manager they belong to, most specific first.
const LOCKFILES: &[(&str, &str)] = &[
    ("pnpm-lock.yaml", "pnpm"),
    ("bun.lock", "bun"),
    ("bun.lockb", "bun"),
    ("yarn.lock", "yarn"),
    ("package-lock.json", "npm"),
    ("npm-shrinkwrap.json", "npm"),
];

impl ProjectProvider for Node {
    fn detect(&self, dir: &Path, limit: &Path) -> Option<Detected> {
        let manifest = dir.join("package.json");
        let text = read_small(&manifest)?;
        let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        let declared = json.get("packageManager").and_then(|v| v.as_str()).and_then(|pm| {
            let (name, version) = pm.split_once('@').unwrap_or((pm, ""));
            ["npm", "pnpm", "yarn", "bun"]
                .contains(&name)
                .then(|| (name.to_string(), Some(version.to_string()).filter(|v| !v.is_empty())))
        });
        let (manager, version) = declared.unwrap_or_else(|| {
            // A workspace member's lockfile is at the workspace root, above it.
            let found = dir
                .ancestors()
                .take(64)
                .take_while(|d| d.starts_with(limit))
                .find_map(|d| LOCKFILES.iter().find(|(f, _)| d.join(f).is_file()).map(|(_, m)| m.to_string()));
            (found.unwrap_or_else(|| "npm".into()), None)
        });
        Some(Detected { provider: 0, manager, version, manifest })
    }

    fn tasks(&self, _root: &Path, detected: &Detected, _home: &Path) -> Vec<Task> {
        let Some(text) = read_small(&detected.manifest) else { return Vec::new() };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
        let Some(scripts) = json.get("scripts").and_then(|s| s.as_object()) else { return Vec::new() };
        // serde_json sorts keys: put them back in file order, found after `"scripts"`.
        let start = text.find("\"scripts\"").unwrap_or(0);
        let mut out: Vec<(usize, Task)> = scripts
            .iter()
            .filter_map(|(name, body)| {
                let body = body.as_str()?;
                let quoted = serde_json::to_string(name).ok()?;
                let at = text[start..].find(&quoted).map_or(usize::MAX, |i| start + i);
                let task = Task {
                    source: Source::Scripts,
                    name: name.clone(),
                    argv: vec![detected.manager.clone(), "run".into(), name.clone()],
                    body: body.to_string(),
                    file: detected.manifest.clone(),
                    line: if at == usize::MAX { 0 } else { line_of(&text, at) },
                };
                Some((at, task))
            })
            .collect();
        out.sort_by_key(|(at, _)| *at);
        out.into_iter().map(|(_, t)| t).collect()
    }

    fn toolchains(&self, detected: &Detected, pins: &Pins) -> Vec<Pin> {
        let mut out: Vec<Pin> = pins.get("node").cloned().into_iter().collect();
        if detected.manager == "bun"
            && let Some(p) = pins.get("bun")
        {
            out.push(p.clone());
        }
        out
    }
}

/// `Cargo.toml`, with aliases from `.cargo/config.toml` (the project's, then the user's).
pub struct Cargo;

impl ProjectProvider for Cargo {
    fn detect(&self, dir: &Path, _limit: &Path) -> Option<Detected> {
        let manifest = dir.join("Cargo.toml");
        manifest.is_file().then(|| Detected { provider: 1, manager: "cargo".into(), version: None, manifest })
    }

    fn tasks(&self, root: &Path, _detected: &Detected, home: &Path) -> Vec<Task> {
        let mut files: Vec<PathBuf> = Vec::new();
        for dir in root.ancestors().take(64) {
            files.push(dir.join(".cargo/config.toml"));
            files.push(dir.join(".cargo/config"));
            if dir == home {
                break;
            }
        }
        files.push(home.join(".cargo/config.toml"));
        let mut out: Vec<Task> = Vec::new();
        for file in files {
            let Some(text) = read_small(&file) else { continue };
            let Ok(v) = text.parse::<toml::Table>() else { continue };
            let Some(aliases) = v.get("alias").and_then(|a| a.as_table()) else { continue };
            let mut found: Vec<Task> = aliases
                .iter()
                .filter(|(name, _)| !out.iter().any(|t| &t.name == *name))
                .filter_map(|(name, value)| {
                    let body = match value {
                        toml::Value::String(s) => s.clone(),
                        toml::Value::Array(a) => a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" "),
                        _ => return None,
                    };
                    let at = text.find(&format!("\n{name}")).map_or(0, |i| line_of(&text, i + 1));
                    Some(Task {
                        source: Source::Cargo,
                        name: name.clone(),
                        argv: vec!["cargo".into(), name.clone()],
                        body: format!("cargo {body}"),
                        file: file.clone(),
                        line: at,
                    })
                })
                .collect();
            found.sort_by_key(|t| t.line);
            out.extend(found);
        }
        out
    }

    fn toolchains(&self, _detected: &Detected, pins: &Pins) -> Vec<Pin> {
        pins.get("rust").cloned().into_iter().collect()
    }
}

/// A `Brewfile`: a Homebrew bundle. It has no tasks; `brew bundle` changes packages, so it is
/// only ever offered pre-filled in a terminal (later in M13).
pub struct Brew;

impl ProjectProvider for Brew {
    fn detect(&self, dir: &Path, _limit: &Path) -> Option<Detected> {
        let manifest = dir.join("Brewfile");
        manifest.is_file().then(|| Detected { provider: 2, manager: "brew".into(), version: None, manifest })
    }
}
