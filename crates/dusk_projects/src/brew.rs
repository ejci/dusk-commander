//! The Homebrew view's data (SPEC §2.11, M13 part 3): installed formulae and casks with their
//! versions, whether each was installed on request or only as a dependency, what uses it, and
//! whether a newer version exists.
//!
//! Read from Homebrew's local JSON, never by running `brew`: each keg's `INSTALL_RECEIPT.json`
//! in the Cellar, each cask's receipt and metadata in the Caskroom, and the package index
//! Homebrew caches under `~/Library/Caches/Homebrew/api` (versions, descriptions, caveats).
//! An index older than the last `brew update` just makes "outdated" older; nothing is fetched.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::read_small;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrewKind {
    Formula,
    Cask,
}

/// One installed formula or cask.
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub name: String,
    pub kind: BrewKind,
    /// Installed versions, oldest first (a keg folder each; `_1` is a rebuild).
    pub versions: Vec<String>,
    pub on_request: bool,
    pub as_dependency: bool,
    /// Runtime dependencies (formulae), from the receipt.
    pub dependencies: Vec<String>,
    /// Installed formulae that depend on this one.
    pub used_by: Vec<String>,
    /// When it was installed (Unix seconds).
    pub time: Option<i64>,
    pub tap: Option<String>,
    /// The Cellar or Caskroom folder.
    pub path: PathBuf,
    /// A cask's apps (`/Applications/X.app`): the Caskroom only links to them.
    pub apps: Vec<PathBuf>,
    /// From the cached index.
    pub latest: Option<String>,
    pub desc: Option<String>,
    pub homepage: Option<String>,
    pub license: Option<String>,
    pub caveats: Option<String>,
    pub auto_updates: bool,
}

impl Installed {
    /// The newest installed version.
    pub fn version(&self) -> &str {
        self.versions.last().map_or("", String::as_str)
    }

    /// A newer version is in the index (casks that update themselves aren't counted).
    pub fn outdated(&self) -> bool {
        let Some(latest) = &self.latest else { return false };
        if self.auto_updates || latest == "latest" {
            return false;
        }
        let base = |v: &str| v.split('_').next().unwrap_or(v).to_string();
        !self.versions.iter().any(|v| base(v) == *latest || v == latest)
    }
}

/// What the cached index says about a package.
#[derive(Debug, Clone, Default)]
struct Indexed {
    version: Option<String>,
    desc: Option<String>,
    homepage: Option<String>,
    license: Option<String>,
    caveats: Option<String>,
    auto_updates: bool,
}

/// Everything installed under `prefix`, with the cached index from `home`'s caches. Blocking.
pub fn installed(prefix: &Path, home: &Path) -> Vec<Installed> {
    let (formulae_index, casks_index) = read_index(home);
    let mut out = Vec::new();
    for (name, dir) in children(&prefix.join("Cellar")) {
        let versions = versions_in(&dir);
        let Some(newest) = versions.last() else { continue };
        let receipt = read_small(&dir.join(newest).join("INSTALL_RECEIPT.json"))
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .unwrap_or_default();
        let ix = formulae_index.get(&name).cloned().unwrap_or_default();
        out.push(Installed {
            name: name.clone(),
            kind: BrewKind::Formula,
            on_request: receipt.get("installed_on_request").and_then(|v| v.as_bool()).unwrap_or(false),
            as_dependency: receipt.get("installed_as_dependency").and_then(|v| v.as_bool()).unwrap_or(false),
            dependencies: receipt
                .get("runtime_dependencies")
                .and_then(|d| d.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|d| d.get("full_name").and_then(|n| n.as_str()))
                        .map(|n| n.rsplit('/').next().unwrap_or(n).to_string())
                        .collect()
                })
                .unwrap_or_default(),
            used_by: Vec::new(),
            time: receipt.get("time").and_then(|t| t.as_i64()),
            tap: receipt.get("source").and_then(|s| s.get("tap")).and_then(|t| t.as_str()).map(str::to_string),
            path: dir,
            apps: Vec::new(),
            versions,
            latest: ix.version,
            desc: ix.desc,
            homepage: ix.homepage,
            license: ix.license,
            caveats: ix.caveats,
            auto_updates: false,
        });
    }
    for (name, dir) in children(&prefix.join("Caskroom")) {
        let versions = versions_in(&dir);
        if versions.is_empty() {
            continue;
        }
        let receipt = read_small(&dir.join(".metadata/INSTALL_RECEIPT.json"))
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .unwrap_or_default();
        let ix = casks_index.get(&name).cloned().unwrap_or_default();
        let apps = cask_apps(&receipt, home);
        out.push(Installed {
            name,
            kind: BrewKind::Cask,
            on_request: receipt.get("installed_on_request").and_then(|v| v.as_bool()).unwrap_or(true),
            as_dependency: false,
            dependencies: Vec::new(),
            used_by: Vec::new(),
            time: receipt.get("time").and_then(|t| t.as_i64()),
            tap: receipt.get("source").and_then(|s| s.get("tap")).and_then(|t| t.as_str()).map(str::to_string),
            path: dir,
            apps,
            versions,
            latest: ix.version,
            desc: ix.desc,
            homepage: ix.homepage,
            license: None,
            caveats: ix.caveats,
            auto_updates: ix.auto_updates,
        });
    }
    // Reverse dependencies.
    let mut used: HashMap<String, Vec<String>> = HashMap::new();
    for i in &out {
        for d in &i.dependencies {
            used.entry(d.clone()).or_default().push(i.name.clone());
        }
    }
    for i in &mut out {
        if let Some(mut by) = used.remove(&i.name) {
            by.sort();
            i.used_by = by;
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

impl Installed {
    /// Bytes on disk: the keg or Caskroom folder plus a cask's apps. Blocking.
    pub fn disk_usage(&self) -> u64 {
        crate::deps::disk_usage(&self.path) + self.apps.iter().map(|a| crate::deps::disk_usage(a)).sum::<u64>()
    }
}

/// The `app` artifacts a cask receipt lists, where they are (`/Applications`, else
/// `~/Applications`).
fn cask_apps(receipt: &serde_json::Value, home: &Path) -> Vec<PathBuf> {
    let Some(artifacts) = receipt.get("uninstall_artifacts").and_then(|a| a.as_array()) else { return Vec::new() };
    artifacts
        .iter()
        .filter_map(|a| a.get("app")?.as_array())
        .flatten()
        .filter_map(|n| n.as_str())
        .filter(|n| !n.contains('/') && n.ends_with(".app"))
        .filter_map(|n| {
            [PathBuf::from("/Applications").join(n), home.join("Applications").join(n)].into_iter().find(|p| p.is_dir())
        })
        .collect()
}

fn children(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| Some((e.file_name().to_str()?.to_string(), e.path())))
        .filter(|(n, _)| !n.starts_with('.'))
        .collect();
    out.sort();
    out
}

fn versions_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = children(dir).into_iter().map(|(n, _)| n).collect();
    v.sort_by(|a, b| compare_versions(a, b));
    v
}

/// Compares dotted versions numerically where they are numbers (`1.10` after `1.9`).
fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |s: &str| -> Vec<(u64, String)> {
        s.split(['.', '_', '-'])
            .map(|p| {
                (p.parse::<u64>().unwrap_or(0), if p.parse::<u64>().is_ok() { String::new() } else { p.to_string() })
            })
            .collect()
    };
    parts(a).cmp(&parts(b))
}

/// The cached index: the newer combined `internal/packages.*.jws.json`, else the older
/// `formula.jws.json` and `cask.jws.json`. Missing or unreadable: empty (no "outdated").
fn read_index(home: &Path) -> (BTreeMap<String, Indexed>, BTreeMap<String, Indexed>) {
    let api = home.join("Library/Caches/Homebrew/api");
    let newest_packages = std::fs::read_dir(api.join("internal")).ok().and_then(|rd| {
        rd.flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("packages.") && n.ends_with(".jws.json"))
            })
            .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
    });
    let mut formulae = BTreeMap::new();
    let mut casks = BTreeMap::new();
    if let Some(payload) = newest_packages.and_then(|p| payload(&p)) {
        if let Some(map) = payload.get("formulae").and_then(|f| f.as_object()) {
            for (name, f) in map {
                formulae.insert(name.clone(), indexed(f, "stable_version"));
            }
        }
        if let Some(map) = payload.get("casks").and_then(|f| f.as_object()) {
            for (name, c) in map {
                casks.insert(name.clone(), indexed(c, "version"));
            }
        }
        return (formulae, casks);
    }
    if let Some(list) = payload(&api.join("formula.jws.json")).and_then(|p| p.as_array().cloned()) {
        for f in list {
            let Some(name) = f.get("name").and_then(|n| n.as_str()) else { continue };
            let mut ix = indexed(&f, "");
            ix.version = f.get("versions").and_then(|v| v.get("stable")).and_then(|v| v.as_str()).map(str::to_string);
            formulae.insert(name.to_string(), ix);
        }
    }
    if let Some(list) = payload(&api.join("cask.jws.json")).and_then(|p| p.as_array().cloned()) {
        for c in list {
            let Some(token) = c.get("token").and_then(|n| n.as_str()) else { continue };
            casks.insert(token.to_string(), indexed(&c, "version"));
        }
    }
    (formulae, casks)
}

/// A `.jws.json` file's `payload` (a JSON document inside a string).
fn payload(path: &Path) -> Option<serde_json::Value> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > 256 << 20 {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let outer: serde_json::Value = serde_json::from_str(&text).ok()?;
    serde_json::from_str(outer.get("payload")?.as_str()?).ok()
}

fn indexed(v: &serde_json::Value, version_key: &str) -> Indexed {
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string).filter(|x| !x.is_empty());
    let license = match v.get("license") {
        Some(serde_json::Value::String(l)) => Some(l.clone()),
        Some(other) if !other.is_null() => Some(other.to_string()),
        _ => None,
    };
    Indexed {
        version: if version_key.is_empty() { None } else { s(version_key) },
        desc: s("desc"),
        homepage: s("homepage"),
        license,
        caveats: s("caveats"),
        auto_updates: v.get("auto_updates").and_then(|a| a.as_bool()).unwrap_or(false),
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
    fn reads_receipts_and_the_cached_index() {
        let t = tempfile::tempdir().unwrap();
        let (prefix, home) = (t.path().join("brew"), t.path().join("home"));
        write(
            &prefix,
            "Cellar/git/2.45.0/INSTALL_RECEIPT.json",
            r#"{"installed_on_request":true,"runtime_dependencies":[{"full_name":"pcre2","version":"10.44"}],"time":1700000000,"source":{"tap":"homebrew/core"}}"#,
        );
        write(
            &prefix,
            "Cellar/pcre2/10.44/INSTALL_RECEIPT.json",
            r#"{"installed_on_request":false,"installed_as_dependency":true}"#,
        );
        write(&prefix, "Cellar/pcre2/10.9/INSTALL_RECEIPT.json", "{}");
        write(&prefix, "Caskroom/firefox/127.0/Firefox.app/x", "");
        write(&prefix, "Caskroom/chrome/120/x", "");
        let payload = serde_json::json!({
            "formulae": {"git": {"stable_version": "2.46.0", "desc": "VCS", "caveats": "Tcl moved"}, "pcre2": {"stable_version": "10.44"}},
            "casks": {"firefox": {"version": "128.0"}, "chrome": {"version": "130", "auto_updates": true}},
        });
        let outer = serde_json::json!({"payload": payload.to_string(), "signatures": []});
        write(&home, "Library/Caches/Homebrew/api/internal/packages.arm64_x.jws.json", &outer.to_string());
        let all = installed(&prefix, &home);
        let get = |n: &str| all.iter().find(|i| i.name == n).unwrap();
        assert!(get("git").outdated());
        assert_eq!(get("git").caveats.as_deref(), Some("Tcl moved"));
        assert_eq!(get("pcre2").versions, ["10.9", "10.44"], "numeric order");
        assert!(!get("pcre2").outdated());
        assert!(get("pcre2").as_dependency && !get("pcre2").on_request);
        assert_eq!(get("pcre2").used_by, ["git"]);
        assert!(get("firefox").outdated());
        assert!(!get("chrome").outdated(), "auto-updating casks aren't outdated");
        assert_eq!(get("firefox").kind, BrewKind::Cask);
    }
}
