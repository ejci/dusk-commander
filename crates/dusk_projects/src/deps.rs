//! The Dependency view's data (SPEC §2.11, M13 part 3): a project's direct dependencies with
//! the range it declares, the version its lockfile pins and the version installed, and what
//! doesn't line up (`node_modules` out of sync with the lockfile, a crate not downloaded).
//!
//! Files only. Checking registries for newer versions ([`latest_versions`]) is opt-in: it runs
//! only when the user asks, for that project, and goes through `/usr/bin/curl` with an argv.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::lockfile::{self, Pinned};
use crate::{Detected, Project, read_small};

/// Which table a dependency is declared in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DepKind {
    Normal,
    Dev,
    Build,
    Peer,
    Optional,
    Formula,
    Cask,
    Tap,
    Other,
}

impl DepKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "dependencies",
            Self::Dev => "dev dependencies",
            Self::Build => "build dependencies",
            Self::Peer => "peer dependencies",
            Self::Optional => "optional dependencies",
            Self::Formula => "formulae",
            Self::Cask => "casks",
            Self::Tap => "taps",
            Self::Other => "other",
        }
    }
}

/// How the declared, locked and installed versions line up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepState {
    Ok,
    /// Declared but not installed (`node_modules`, the cargo registry, the Cellar).
    NotInstalled,
    /// Installed, but not the version the lockfile pins.
    OutOfSync,
    /// Not in the lockfile (or there is none).
    NotLocked,
    /// A local path or workspace dependency.
    Local,
}

impl DepState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ok => "",
            Self::NotInstalled => "not installed",
            Self::OutOfSync => "out of sync",
            Self::NotLocked => "not locked",
            Self::Local => "local",
        }
    }

    /// A mismatch worth flagging.
    pub fn is_problem(self) -> bool {
        matches!(self, Self::NotInstalled | Self::OutOfSync | Self::NotLocked)
    }
}

/// One direct dependency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    /// `npm`, `cargo`, `brew`: which ecosystem's registry and commands apply.
    pub manager: String,
    pub name: String,
    pub kind: DepKind,
    /// The range or source as written (`^18.2.0`, `{ workspace = true }` → its range, `path ../x`).
    pub declared: String,
    pub locked: Option<String>,
    pub installed: Option<String>,
    /// Where the installed package is (its README, license and size come from here).
    pub path: Option<PathBuf>,
    pub state: DepState,
    /// The manifest it's declared in, and the line.
    pub manifest: PathBuf,
    pub line: u64,
}

/// The direct dependencies of every kind of project in `project`.
pub fn list(project: &Project, home: &Path) -> Vec<Dependency> {
    let mut out = Vec::new();
    for k in &project.kinds {
        match k.manager.as_str() {
            "npm" | "pnpm" | "yarn" | "bun" => out.extend(node(&project.root, k, home)),
            "cargo" => out.extend(cargo(&project.root, k, home)),
            "brew" => out.extend(brewfile(k)),
            _ => {}
        }
    }
    out
}

/// The 0-based line of the first `"name"` / `name` key after `from` in `text`.
fn line_of_key(text: &str, name: &str, quoted: bool) -> u64 {
    let needle = if quoted { format!("\"{name}\"") } else { format!("\n{name}") };
    text.find(&needle).map_or(0, |i| crate::tasks::line_of(text, i + usize::from(!quoted)))
}

/// The nearest file named one of `names` at or above `root`, up to `home` (or `/`).
fn nearest(root: &Path, home: &Path, names: &[&str]) -> Option<PathBuf> {
    let under_home = root.starts_with(home);
    for dir in root.ancestors().take(64) {
        if let Some(p) = names.iter().map(|n| dir.join(n)).find(|p| p.is_file()) {
            return Some(p);
        }
        if under_home && dir == home {
            break;
        }
    }
    None
}

fn pinned_from(lock: Option<&Path>) -> (Option<Pinned>, Option<serde_json::Value>) {
    let Some(path) = lock else { return (None, None) };
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let Some(text) = read_small_big(path) else { return (None, None) };
    let npm = (name == "package-lock.json").then(|| serde_json::from_str(&text).ok()).flatten();
    (lockfile::parse(name, &text), npm)
}

/// Lockfiles may be larger than the 4 MiB manifests limit.
fn read_small_big(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 64 << 20 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn joined(set: Option<&std::collections::BTreeSet<String>>) -> Option<String> {
    let set = set?;
    (!set.is_empty()).then(|| set.iter().cloned().collect::<Vec<_>>().join(", "))
}

fn node(root: &Path, detected: &Detected, home: &Path) -> Vec<Dependency> {
    let Some(text) = read_small(&detected.manifest) else { return Vec::new() };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    let lock = nearest(root, home, &["package-lock.json", "pnpm-lock.yaml", "yarn.lock", "bun.lock"]);
    let (pinned, npm_lock) = pinned_from(lock.as_deref());
    let mut out = Vec::new();
    for (table, kind) in [
        ("dependencies", DepKind::Normal),
        ("devDependencies", DepKind::Dev),
        ("peerDependencies", DepKind::Peer),
        ("optionalDependencies", DepKind::Optional),
    ] {
        let Some(deps) = json.get(table).and_then(|d| d.as_object()) else { continue };
        for (name, range) in deps {
            let declared = range.as_str().unwrap_or_default().to_string();
            // npm's top-level entry is the one this project uses; other formats: every pin.
            let top = npm_lock
                .as_ref()
                .and_then(|l| l.get("packages")?.get(format!("node_modules/{name}"))?.get("version")?.as_str())
                .map(str::to_string);
            let locked = top.or_else(|| joined(pinned.as_ref().and_then(|p| p.get(name))));
            // Installed: the nearest node_modules copy (hoisted to a workspace root above).
            let installed_at = root
                .ancestors()
                .take(64)
                .take_while(|d| !root.starts_with(home) || d.starts_with(home))
                .map(|d| d.join("node_modules").join(name))
                .find(|p| p.join("package.json").is_file());
            let installed = installed_at.as_ref().and_then(|p| {
                let pj = read_small(&p.join("package.json"))?;
                let v: serde_json::Value = serde_json::from_str(&pj).ok()?;
                v.get("version")?.as_str().map(str::to_string)
            });
            let local = ["workspace:", "file:", "link:", "portal:"].iter().any(|p| declared.starts_with(p));
            let state = if local {
                DepState::Local
            } else if installed.is_none() {
                DepState::NotInstalled
            } else if locked.is_none() {
                DepState::NotLocked
            } else if locked.as_deref().is_some_and(|l| !l.split(", ").any(|v| Some(v) == installed.as_deref())) {
                DepState::OutOfSync
            } else {
                DepState::Ok
            };
            out.push(Dependency {
                manager: detected.manager.clone(),
                name: name.clone(),
                kind,
                declared,
                locked,
                installed,
                path: installed_at,
                state,
                manifest: detected.manifest.clone(),
                line: line_of_key(&text, name, true),
            });
        }
    }
    out
}

/// `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]` (and target-specific ones),
/// with `workspace = true` resolved from the workspace root.
fn cargo(root: &Path, detected: &Detected, home: &Path) -> Vec<Dependency> {
    let Some(text) = read_small(&detected.manifest) else { return Vec::new() };
    let Ok(toml) = text.parse::<toml::Table>() else { return Vec::new() };
    let lock = nearest(root, home, &["Cargo.lock"]);
    let (pinned, _) = pinned_from(lock.as_deref());
    // The workspace's shared versions, from the nearest manifest with `[workspace]`.
    let workspace: toml::Table = root
        .ancestors()
        .take(64)
        .filter_map(|d| read_small(&d.join("Cargo.toml")))
        .filter_map(|t| t.parse::<toml::Table>().ok())
        .find_map(|t| t.get("workspace")?.get("dependencies")?.as_table().cloned())
        .unwrap_or_default();
    let registry = cargo_registry_dirs(home);
    let mut tables: Vec<(DepKind, &toml::Table)> = Vec::new();
    for (key, kind) in
        [("dependencies", DepKind::Normal), ("dev-dependencies", DepKind::Dev), ("build-dependencies", DepKind::Build)]
    {
        if let Some(t) = toml.get(key).and_then(|t| t.as_table()) {
            tables.push((kind, t));
        }
    }
    if let Some(targets) = toml.get("target").and_then(|t| t.as_table()) {
        for t in targets.values().filter_map(|t| t.as_table()) {
            for (key, kind) in [
                ("dependencies", DepKind::Normal),
                ("dev-dependencies", DepKind::Dev),
                ("build-dependencies", DepKind::Build),
            ] {
                if let Some(t) = t.get(key).and_then(|t| t.as_table()) {
                    tables.push((kind, t));
                }
            }
        }
    }
    let mut out = Vec::new();
    for (kind, table) in tables {
        for (key, spec) in table {
            let inherited = spec.get("workspace").and_then(|w| w.as_bool()) == Some(true);
            let source = if inherited { workspace.get(key).unwrap_or(spec) } else { spec };
            // `foo = { package = "bar" }` depends on crate `bar`.
            let name = source.get("package").and_then(|p| p.as_str()).unwrap_or(key).to_string();
            let path = source.get("path").and_then(|p| p.as_str());
            let git = source.get("git").and_then(|p| p.as_str());
            let version = source.as_str().or_else(|| source.get("version").and_then(|v| v.as_str()));
            let declared = match (version, path, git) {
                (Some(v), _, _) => v.to_string(),
                (None, Some(p), _) => format!("path {p}"),
                (None, None, Some(g)) => format!("git {g}"),
                _ => "*".into(),
            };
            let declared = if inherited { format!("{declared} (workspace)") } else { declared };
            let locked = joined(pinned.as_ref().and_then(|p| p.get(&name)));
            let (installed, at, state) = if let Some(p) = path {
                let dir = detected.manifest.parent().unwrap_or(root).join(p);
                (locked.clone(), Some(dir), DepState::Local)
            } else {
                // Downloaded sources: ~/.cargo/registry/src/<index>/<name>-<version>.
                let found = locked.as_deref().and_then(|l| {
                    l.split(", ").find_map(|v| {
                        registry
                            .iter()
                            .map(|r| r.join(format!("{name}-{v}")))
                            .find(|d| d.is_dir())
                            .map(|d| (v.to_string(), d))
                    })
                });
                let state = match (&locked, &found) {
                    (None, _) => DepState::NotLocked,
                    (Some(_), None) if git.is_none() => DepState::NotInstalled,
                    _ => DepState::Ok,
                };
                match found {
                    Some((v, d)) => (Some(v), Some(d), state),
                    None => (None, None, state),
                }
            };
            out.push(Dependency {
                manager: "cargo".into(),
                name: key.clone(),
                kind,
                declared,
                locked,
                installed,
                path: at,
                state,
                manifest: detected.manifest.clone(),
                line: line_of_key(&text, key, false),
            });
        }
    }
    out
}

fn cargo_registry_dirs(home: &Path) -> Vec<PathBuf> {
    let cargo_home = std::env::var_os("CARGO_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".cargo"));
    std::fs::read_dir(cargo_home.join("registry/src"))
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
        .unwrap_or_default()
}

/// The Homebrew prefix: `/opt/homebrew` on Apple silicon, `/usr/local` on Intel.
pub fn brew_prefix() -> Option<PathBuf> {
    ["/opt/homebrew", "/usr/local"].iter().map(PathBuf::from).find(|p| p.join("Cellar").is_dir())
}

/// `brew "name"`, `cask "name"`, `tap "user/repo"` lines.
fn brewfile(detected: &Detected) -> Vec<Dependency> {
    let Some(text) = read_small(&detected.manifest) else { return Vec::new() };
    let lock_path = detected.manifest.with_file_name("Brewfile.lock.json");
    let pinned = read_small_big(&lock_path).and_then(|t| lockfile::parse("Brewfile.lock.json", &t));
    let prefix = brew_prefix();
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        let Some((word, rest)) = line.split_once(char::is_whitespace) else { continue };
        let kind = match word {
            "brew" => DepKind::Formula,
            "cask" => DepKind::Cask,
            "tap" => DepKind::Tap,
            _ => continue,
        };
        let Some(full) = rest.trim().strip_prefix('"').and_then(|r| r.split('"').next()) else { continue };
        let short = full.rsplit('/').next().unwrap_or(full).to_string();
        let lock_key = if kind == DepKind::Cask { format!("{short} (cask)") } else { short.clone() };
        let locked = joined(pinned.as_ref().and_then(|p| p.get(&lock_key)));
        let dir = prefix.as_ref().map(|p| match kind {
            DepKind::Cask => p.join("Caskroom").join(&short),
            DepKind::Tap => p.join("Library/Taps").join(tap_dir(full)),
            _ => p.join("Cellar").join(&short),
        });
        let installed = dir.as_ref().filter(|d| d.is_dir()).and_then(|d| {
            if kind == DepKind::Tap {
                return Some("tapped".to_string());
            }
            let mut versions: Vec<String> = std::fs::read_dir(d)
                .ok()?
                .flatten()
                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                .filter(|n| !n.starts_with('.'))
                .collect();
            versions.sort();
            (!versions.is_empty()).then(|| versions.join(", "))
        });
        let state = match (&installed, &locked) {
            (None, _) => DepState::NotInstalled,
            _ if kind == DepKind::Tap => DepState::Ok,
            (Some(_), None) => DepState::NotLocked,
            (Some(i), Some(l)) if !i.split(", ").any(|v| v.split('_').next() == Some(l.as_str())) => {
                DepState::OutOfSync
            }
            _ => DepState::Ok,
        };
        out.push(Dependency {
            manager: "brew".into(),
            name: full.to_string(),
            kind,
            declared: word.to_string(),
            locked,
            installed,
            path: dir.filter(|d| d.is_dir()),
            state,
            manifest: detected.manifest.clone(),
            line: i as u64,
        });
    }
    out
}

/// `user/repo` → `user/homebrew-repo` (where `brew tap` clones it).
fn tap_dir(tap: &str) -> String {
    match tap.split_once('/') {
        Some((user, repo)) => format!("{user}/homebrew-{repo}"),
        None => tap.to_string(),
    }
}

/// What the Detail tab shows for an installed package: license, README and size on disk.
#[derive(Debug, Clone, Default)]
pub struct PackageInfo {
    pub license: Option<String>,
    pub description: Option<String>,
    pub homepage: Option<String>,
    pub readme: Option<(String, String)>,
    pub size: Option<u64>,
}

/// Reads an installed package's facts (blocking: walks its folder for the size).
pub fn package_info(dep: &Dependency) -> PackageInfo {
    let mut info = PackageInfo::default();
    let Some(dir) = &dep.path else { return info };
    if let Some(text) = read_small(&dir.join("package.json"))
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
    {
        info.license = v.get("license").and_then(|l| l.as_str()).map(str::to_string);
        info.description = v.get("description").and_then(|l| l.as_str()).map(str::to_string);
        info.homepage = v.get("homepage").and_then(|l| l.as_str()).map(str::to_string);
    }
    if let Some(text) = read_small(&dir.join("Cargo.toml"))
        && let Ok(v) = text.parse::<toml::Table>()
        && let Some(p) = v.get("package")
    {
        let s = |k: &str| p.get(k).and_then(|x| x.as_str()).map(str::to_string);
        info.license = s("license").or_else(|| s("license-file"));
        info.description = s("description");
        info.homepage = s("homepage").or_else(|| s("repository"));
    }
    let readme = std::fs::read_dir(dir).ok().and_then(|rd| {
        rd.flatten().map(|e| e.path()).find(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_ascii_lowercase().starts_with("readme"))
        })
    });
    if let Some(path) = readme
        && let Some(text) = read_small(&path)
    {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let text: String = text.chars().take(64 * 1024).collect();
        info.readme = Some((name, text));
    }
    info.size = Some(disk_usage(dir));
    info
}

/// Bytes on disk under `dir` (symlinks not followed), stopping after 200,000 entries.
pub fn disk_usage(dir: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 200_000 {
                return total;
            }
            let Ok(m) = e.path().symlink_metadata() else { continue };
            total += m.blocks() * 512;
            if m.is_dir() {
                stack.push(e.path());
            }
        }
    }
    total
}

/// Newest published versions, from the npm registry or crates.io — only when the user asks
/// (SPEC §2.11: opt-in, per project). Each lookup runs `/usr/bin/curl` with an argv and a
/// timeout; failures are left out. Blocking.
pub fn latest_versions(deps: &[Dependency], cancel: &std::sync::atomic::AtomicBool) -> BTreeMap<String, String> {
    use std::sync::atomic::Ordering;
    let mut out = BTreeMap::new();
    for d in deps {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if d.state == DepState::Local || out.contains_key(&d.name) {
            continue;
        }
        let url = match d.manager.as_str() {
            "npm" | "pnpm" | "yarn" | "bun" => {
                format!("https://registry.npmjs.org/{}/latest", d.name)
            }
            "cargo" => format!("https://crates.io/api/v1/crates/{}", d.name),
            _ => continue,
        };
        let Some(body) = curl(&url) else { continue };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) else { continue };
        let latest = v
            .get("version")
            .or_else(|| v.get("crate").and_then(|c| c.get("max_stable_version")))
            .and_then(|x| x.as_str());
        if let Some(latest) = latest {
            out.insert(d.name.clone(), latest.to_string());
        }
    }
    out
}

fn curl(url: &str) -> Option<String> {
    let out = std::process::Command::new("/usr/bin/curl")
        .args(["--silent", "--fail", "--location", "--max-time", "8", "--user-agent", "duskc (registry check)", url])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The command that changes a package, for the user to run in a terminal (SPEC §2.11: never
/// run by Dusk Commander). `action`: `update`, `remove`, or `install` (everything).
pub fn change_command(manager: &str, action: &str, name: Option<&str>) -> Option<Vec<String>> {
    let v = |a: &[&str]| Some(a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let with = |mut base: Vec<String>| {
        base.extend(name.map(str::to_string));
        Some(base)
    };
    match (manager, action) {
        ("npm", "install") => v(&["npm", "install"]),
        ("npm", "update") => with(v(&["npm", "update"])?),
        ("npm", "remove") => with(v(&["npm", "uninstall"])?),
        ("pnpm", "install") => v(&["pnpm", "install"]),
        ("pnpm", "update") => with(v(&["pnpm", "update"])?),
        ("pnpm", "remove") => with(v(&["pnpm", "remove"])?),
        ("yarn", "install") => v(&["yarn", "install"]),
        // Yarn 2+ needs a pattern: `*` updates every dependency.
        ("yarn", "update") => v(&["yarn", "up", name.unwrap_or("*")]),
        ("yarn", "remove") => with(v(&["yarn", "remove"])?),
        ("bun", "install") => v(&["bun", "install"]),
        ("bun", "update") => with(v(&["bun", "update"])?),
        ("bun", "remove") => with(v(&["bun", "remove"])?),
        ("cargo", "install") => v(&["cargo", "fetch"]),
        ("cargo", "update") => match name {
            Some(n) => v(&["cargo", "update", "-p", n]),
            None => v(&["cargo", "update"]),
        },
        ("cargo", "remove") => with(v(&["cargo", "remove"])?),
        ("brew", "install") => v(&["brew", "bundle", "install"]),
        ("brew", "update") => with(v(&["brew", "upgrade"])?),
        ("brew", "remove") => with(v(&["brew", "uninstall"])?),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn node_declared_locked_installed() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        let root = home.join("app");
        write(
            &root,
            "package.json",
            r#"{"dependencies":{"react":"^18.2.0","zod":"^3","ui":"workspace:*"},"devDependencies":{"vite":"^5"}}"#,
        );
        write(
            &root,
            "package-lock.json",
            r#"{"lockfileVersion":3,"packages":{"":{},"node_modules/react":{"version":"18.3.1"},"node_modules/zod":{"version":"3.23.8"},"node_modules/vite":{"version":"5.4.0"}}}"#,
        );
        write(&root, "node_modules/react/package.json", r#"{"version":"18.2.0","license":"MIT"}"#);
        write(&root, "node_modules/react/README.md", "# React\n");
        write(&root, "node_modules/vite/package.json", r#"{"version":"5.4.0"}"#);
        let p = crate::detect(&root, &home).unwrap();
        let deps = list(&p, &home);
        let get = |n: &str| deps.iter().find(|d| d.name == n).unwrap();
        assert_eq!(get("react").state, DepState::OutOfSync);
        assert_eq!(get("react").locked.as_deref(), Some("18.3.1"));
        assert_eq!(get("react").installed.as_deref(), Some("18.2.0"));
        assert_eq!(get("zod").state, DepState::NotInstalled);
        assert_eq!(get("ui").state, DepState::Local);
        assert_eq!(get("vite").state, DepState::Ok);
        assert_eq!(get("vite").kind, DepKind::Dev);
        let info = package_info(get("react"));
        assert_eq!(info.license.as_deref(), Some("MIT"));
        assert_eq!(info.readme.as_ref().map(|r| r.0.as_str()), Some("README.md"));
        assert!(info.size.unwrap() > 0);
    }

    #[test]
    fn cargo_workspace_inheritance_and_registry() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        let ws = home.join("ws");
        write(
            &ws,
            "Cargo.toml",
            "[workspace]\nmembers = [\"a\"]\n[workspace.dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\n",
        );
        write(
            &ws,
            "Cargo.lock",
            "version = 4\n[[package]]\nname = \"serde\"\nversion = \"1.0.210\"\n[[package]]\nname = \"anyhow\"\nversion = \"1.0.86\"\n",
        );
        write(
            &ws,
            "a/Cargo.toml",
            "[package]\nname = \"a\"\n[dependencies]\nserde.workspace = true\nanyhow = \"1\"\nlocal = { path = \"../local\" }\n[dev-dependencies]\ntempfile = \"3\"\n",
        );
        write(
            &home,
            ".cargo/registry/src/index.crates.io-x/serde-1.0.210/Cargo.toml",
            "[package]\nname=\"serde\"\nlicense = \"MIT OR Apache-2.0\"\n",
        );
        let p = crate::detect(&ws.join("a"), &home).unwrap();
        // CARGO_HOME may be set in the environment running the tests; only check when not.
        if std::env::var_os("CARGO_HOME").is_some() {
            return;
        }
        let deps = list(&p, &home);
        let get = |n: &str| deps.iter().find(|d| d.name == n).unwrap();
        assert_eq!(get("serde").declared, "1 (workspace)");
        assert_eq!(get("serde").state, DepState::Ok);
        assert_eq!(get("serde").installed.as_deref(), Some("1.0.210"));
        assert_eq!(package_info(get("serde")).license.as_deref(), Some("MIT OR Apache-2.0"));
        assert_eq!(get("anyhow").state, DepState::NotInstalled);
        assert_eq!(get("local").state, DepState::Local);
        assert_eq!(get("tempfile").state, DepState::NotLocked);
        assert_eq!(get("tempfile").kind, DepKind::Dev);
    }

    #[test]
    fn change_commands_are_argv() {
        assert_eq!(change_command("pnpm", "update", Some("react")).unwrap(), ["pnpm", "update", "react"]);
        assert_eq!(change_command("cargo", "update", Some("serde")).unwrap(), ["cargo", "update", "-p", "serde"]);
        assert_eq!(change_command("brew", "remove", Some("wget")).unwrap(), ["brew", "uninstall", "wget"]);
        assert!(change_command("make", "update", None).is_none());
        // Update all: no dangling `-p`, and Yarn gets its pattern.
        assert_eq!(change_command("cargo", "update", None).unwrap(), ["cargo", "update"]);
        assert_eq!(change_command("yarn", "update", None).unwrap(), ["yarn", "up", "*"]);
    }
}
