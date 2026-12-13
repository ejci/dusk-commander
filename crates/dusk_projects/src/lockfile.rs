//! Readable lockfile diffs (SPEC §2.11, M13 part 2): the packages a lockfile pins, read from
//! `package-lock.json`, `pnpm-lock.yaml`, `yarn.lock` (classic and Berry), `bun.lock`,
//! `Cargo.lock` and `Brewfile.lock.json`, and what changed between two versions of one:
//! packages added, removed, and changed (`react 18.2.0 → 18.3.1`).
//!
//! The readers are small and forgiving: a lockfile they can't read gives `None`, and the Detail
//! tab then shows the raw diff as for any other file.

use std::collections::{BTreeMap, BTreeSet};

/// Package name → the versions pinned for it (several when a tree holds more than one).
pub type Pinned = BTreeMap<String, BTreeSet<String>>;

/// The lockfile formats, by file name.
const NAMES: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "Cargo.lock",
    "Brewfile.lock.json",
];

/// Whether `name` (a file name) is a lockfile this module reads.
pub fn is_lockfile(name: &str) -> bool {
    NAMES.contains(&name)
}

/// What changed between two versions of a lockfile.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LockDiff {
    pub added: Vec<(String, Vec<String>)>,
    pub removed: Vec<(String, Vec<String>)>,
    /// Name, versions before, versions after.
    pub changed: Vec<(String, Vec<String>, Vec<String>)>,
}

impl LockDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }

    /// `3 added · 1 removed · 12 changed`.
    pub fn counts(&self) -> String {
        if self.is_empty() {
            return "no package changes".into();
        }
        let mut out = Vec::new();
        for (n, word) in [(self.added.len(), "added"), (self.removed.len(), "removed"), (self.changed.len(), "changed")]
        {
            if n > 0 {
                out.push(format!("{n} {word}"));
            }
        }
        out.join(" · ")
    }

    /// One line per package, changes first: `+ lodash 4.17.21`, `− left-pad 1.3.0`,
    /// `~ react 18.2.0 → 18.3.1`. The sign says what happened; color is extra.
    pub fn lines(&self) -> Vec<(char, String)> {
        let mut out = Vec::new();
        for (name, old, new) in &self.changed {
            out.push(('~', format!("{name} {} → {}", old.join(", "), new.join(", "))));
        }
        for (name, v) in &self.added {
            out.push(('+', format!("{name} {}", v.join(", "))));
        }
        for (name, v) in &self.removed {
            out.push(('−', format!("{name} {}", v.join(", "))));
        }
        out
    }
}

/// The summary of `old` → `new` for lockfile `name` (missing side: empty text). `None` when
/// either side can't be read as that format.
pub fn summarize(name: &str, old: &str, new: &str) -> Option<LockDiff> {
    let read = |t: &str| if t.trim().is_empty() { Some(Pinned::new()) } else { parse(name, t) };
    Some(diff(&read(old)?, &read(new)?))
}

/// The packages lockfile `name` pins.
pub fn parse(name: &str, text: &str) -> Option<Pinned> {
    match name {
        "package-lock.json" | "npm-shrinkwrap.json" => npm(text),
        "pnpm-lock.yaml" => pnpm(text),
        "yarn.lock" => yarn(text),
        "bun.lock" => bun(text),
        "Cargo.lock" => cargo(text),
        "Brewfile.lock.json" => brew(text),
        _ => None,
    }
}

pub fn diff(old: &Pinned, new: &Pinned) -> LockDiff {
    let mut d = LockDiff::default();
    let list = |s: &BTreeSet<String>| s.iter().cloned().collect::<Vec<_>>();
    for (name, versions) in new {
        match old.get(name) {
            None => d.added.push((name.clone(), list(versions))),
            Some(before) if before != versions => d.changed.push((name.clone(), list(before), list(versions))),
            Some(_) => {}
        }
    }
    for (name, versions) in old {
        if !new.contains_key(name) {
            d.removed.push((name.clone(), list(versions)));
        }
    }
    d
}

fn pin(out: &mut Pinned, name: &str, version: &str) {
    if !name.is_empty() && !version.is_empty() {
        out.entry(name.to_string()).or_default().insert(version.to_string());
    }
}

/// npm v2/v3 (`packages`, keyed by `node_modules/…` paths) and v1 (nested `dependencies`).
fn npm(text: &str) -> Option<Pinned> {
    let json: serde_json::Value = serde_json::from_str(text).ok()?;
    let mut out = Pinned::new();
    if let Some(packages) = json.get("packages").and_then(|p| p.as_object()) {
        for (path, info) in packages {
            // `""` is the project itself; paths without node_modules are workspace members.
            let Some(at) = path.rfind("node_modules/") else { continue };
            if info.get("link").and_then(|l| l.as_bool()) == Some(true) {
                continue;
            }
            let name = &path[at + "node_modules/".len()..];
            if let Some(v) = info.get("version").and_then(|v| v.as_str()) {
                pin(&mut out, name, v);
            }
        }
        return Some(out);
    }
    fn walk(deps: &serde_json::Map<String, serde_json::Value>, out: &mut Pinned) {
        for (name, info) in deps {
            if let Some(v) = info.get("version").and_then(|v| v.as_str()) {
                pin(out, name, v);
            }
            if let Some(nested) = info.get("dependencies").and_then(|d| d.as_object()) {
                walk(nested, out);
            }
        }
    }
    let deps = json.get("dependencies").and_then(|d| d.as_object())?;
    walk(deps, &mut out);
    Some(out)
}

/// Splits `name@version` at the version's `@` (a scope's leading `@` isn't it).
fn split_at_version(spec: &str) -> Option<(&str, &str)> {
    let at = spec[1..].find('@')? + 1;
    Some((&spec[..at], &spec[at + 1..]))
}

/// The keys of the top-level `packages:` map: `/name@1.0.0` (v6), `name@1.0.0` (v9),
/// `/name/1.0.0` (v5), with any `(peer@x)` suffix dropped.
fn pnpm(text: &str) -> Option<Pinned> {
    if !text.contains("lockfileVersion") {
        return None;
    }
    let mut out = Pinned::new();
    let mut inside = false;
    for line in text.lines() {
        if !line.starts_with(' ') && !line.trim().is_empty() {
            inside = line.trim_end() == "packages:";
            continue;
        }
        // Package keys are at two spaces; their fields deeper.
        if !inside || !line.starts_with("  ") || line.starts_with("   ") {
            continue;
        }
        let key = line.trim().trim_end_matches(':').trim_matches(|c| c == '\'' || c == '"');
        let key = key.split('(').next().unwrap_or(key);
        let key = key.strip_prefix('/').unwrap_or(key);
        let parsed = if key.len() > 1 && key[1..].contains('@') {
            split_at_version(key)
        } else {
            key.rsplit_once('/') // v5: name/version (scoped: @s/name/version)
        };
        if let Some((name, version)) = parsed {
            pin(&mut out, name, version);
        }
    }
    Some(out)
}

/// Classic (`version "1.0.0"`) and Berry (`version: 1.0.0`) entries; Berry's workspace
/// packages (`@workspace:`) are the project itself and skipped.
fn yarn(text: &str) -> Option<Pinned> {
    let mut out = Pinned::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        if !line.starts_with(' ') {
            current = None;
            let head = line.trim_end().trim_end_matches(':');
            if head.starts_with("__metadata") || head.contains("@workspace:") {
                continue;
            }
            let first = head.split(", ").next().unwrap_or(head).trim_matches('"');
            if let Some((name, _)) = split_at_version(first) {
                current = Some(name.to_string());
            }
            continue;
        }
        let Some(name) = &current else { continue };
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("version") {
            let version = rest.trim_start_matches(':').trim().trim_matches('"');
            pin(&mut out, name, version);
            current = None;
        }
    }
    Some(out)
}

/// bun's text lockfile (JSON with trailing commas): `"packages": { key: ["name@1.0.0", …] }`.
fn bun(text: &str) -> Option<Pinned> {
    let json: serde_json::Value = serde_json::from_str(&strip_trailing_commas(text)).ok()?;
    let packages = json.get("packages").and_then(|p| p.as_object())?;
    let mut out = Pinned::new();
    for entry in packages.values() {
        let Some(spec) = entry.as_array().and_then(|a| a.first()).and_then(|s| s.as_str()) else { continue };
        if let Some((name, version)) = split_at_version(spec)
            && !version.starts_with("workspace:")
        {
            pin(&mut out, name, version);
        }
    }
    Some(out)
}

/// Removes commas before `}` or `]` outside strings (bun.lock is JSONC-like).
fn strip_trailing_commas(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut in_string, mut escaped) = (false, false);
    for (i, ch) in text.char_indices() {
        if in_string {
            out.push(ch);
            match ch {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
            }
            ',' => {
                let next = bytes[i + 1..].iter().find(|b| !b.is_ascii_whitespace());
                if !matches!(next, Some(b'}') | Some(b']')) {
                    out.push(ch);
                }
            }
            _ => out.push(ch),
        }
    }
    out
}

/// `[[package]]` tables.
fn cargo(text: &str) -> Option<Pinned> {
    let v: toml::Table = text.parse().ok()?;
    let mut out = Pinned::new();
    for p in v.get("package").and_then(|p| p.as_array())? {
        if let (Some(n), Some(ver)) =
            (p.get("name").and_then(|x| x.as_str()), p.get("version").and_then(|x| x.as_str()))
        {
            pin(&mut out, n, ver);
        }
    }
    Some(out)
}

/// `entries.brew`, `entries.cask`, …: formulae by name, other kinds marked (`firefox (cask)`).
fn brew(text: &str) -> Option<Pinned> {
    let json: serde_json::Value = serde_json::from_str(text).ok()?;
    let entries = json.get("entries").and_then(|e| e.as_object())?;
    let mut out = Pinned::new();
    for (kind, items) in entries {
        let Some(items) = items.as_object() else { continue };
        for (name, info) in items {
            let version = info
                .get("version")
                .and_then(|v| v.as_str())
                .or_else(|| info.get("revision").and_then(|v| v.as_str()))
                .unwrap_or_default();
            let label = if kind == "brew" { name.clone() } else { format!("{name} ({kind})") };
            pin(&mut out, &label, version);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixture set (SPEC §5 M13 exit): for each format an old and new lockfile that
    /// upgrade one package, add one and remove one, so the summary must match the raw diff.
    fn check(
        name: &str,
        old: &str,
        new: &str,
        changed: (&str, &str, &str),
        added: (&str, &str),
        removed: (&str, &str),
    ) {
        let d = summarize(name, old, new).unwrap_or_else(|| panic!("{name}: unreadable"));
        let s = |x: &str| x.to_string();
        assert_eq!(d.changed, vec![(s(changed.0), vec![s(changed.1)], vec![s(changed.2)])], "{name} changed");
        assert_eq!(d.added, vec![(s(added.0), vec![s(added.1)])], "{name} added");
        assert_eq!(d.removed, vec![(s(removed.0), vec![s(removed.1)])], "{name} removed");
    }

    #[test]
    fn npm_v3_and_v1() {
        let old = r#"{"lockfileVersion":3,"packages":{"":{"name":"app"},"node_modules/react":{"version":"18.2.0"},"node_modules/left-pad":{"version":"1.3.0"},"node_modules/@types/node":{"version":"20.1.0"},"packages/ui":{"version":"0.0.1"},"node_modules/ui":{"resolved":"packages/ui","link":true}}}"#;
        let new = r#"{"lockfileVersion":3,"packages":{"":{"name":"app"},"node_modules/react":{"version":"18.3.1"},"node_modules/@types/node":{"version":"20.1.0"},"node_modules/zod":{"version":"3.23.8"}}}"#;
        check("package-lock.json", old, new, ("react", "18.2.0", "18.3.1"), ("zod", "3.23.8"), ("left-pad", "1.3.0"));
        let v1_old = r#"{"lockfileVersion":1,"dependencies":{"a":{"version":"1.0.0","dependencies":{"b":{"version":"2.0.0"}}},"c":{"version":"1.0.0"}}}"#;
        let v1_new = r#"{"lockfileVersion":1,"dependencies":{"a":{"version":"1.1.0","dependencies":{"b":{"version":"2.0.0"}}},"d":{"version":"0.1.0"}}}"#;
        check("package-lock.json", v1_old, v1_new, ("a", "1.0.0", "1.1.0"), ("d", "0.1.0"), ("c", "1.0.0"));
    }

    #[test]
    fn pnpm_v9_v6_v5() {
        let v9_old = "lockfileVersion: '9.0'\n\nimporters:\n  .:\n    dependencies:\n      react:\n        specifier: ^18\n        version: 18.2.0\n\npackages:\n\n  react@18.2.0:\n    resolution: {integrity: sha512-x}\n\n  '@babel/core@7.24.0':\n    resolution: {integrity: sha512-y}\n\n  left-pad@1.3.0:\n    resolution: {integrity: sha512-z}\n\nsnapshots:\n\n  react@18.2.0: {}\n";
        let v9_new = "lockfileVersion: '9.0'\n\npackages:\n\n  react@18.3.1:\n    resolution: {integrity: sha512-x}\n\n  '@babel/core@7.24.0':\n    resolution: {integrity: sha512-y}\n\n  react-dom@18.3.1(react@18.3.1):\n    resolution: {integrity: sha512-w}\n\nsnapshots:\n\n  react@18.3.1: {}\n";
        check(
            "pnpm-lock.yaml",
            v9_old,
            v9_new,
            ("react", "18.2.0", "18.3.1"),
            ("react-dom", "18.3.1"),
            ("left-pad", "1.3.0"),
        );
        let v6_old =
            "lockfileVersion: '6.0'\npackages:\n  /react@18.2.0:\n    dev: false\n  /a@1.0.0:\n    dev: true\n";
        let v6_new =
            "lockfileVersion: '6.0'\npackages:\n  /react@18.3.1:\n    dev: false\n  /b@2.0.0:\n    dev: true\n";
        check("pnpm-lock.yaml", v6_old, v6_new, ("react", "18.2.0", "18.3.1"), ("b", "2.0.0"), ("a", "1.0.0"));
        let v5_old =
            "lockfileVersion: 5.4\npackages:\n  /react/18.2.0:\n    dev: false\n  /@scope/a/1.0.0:\n    dev: true\n";
        let v5_new = "lockfileVersion: 5.4\npackages:\n  /react/18.3.1:\n    dev: false\n  /b/2.0.0:\n    dev: true\n";
        check("pnpm-lock.yaml", v5_old, v5_new, ("react", "18.2.0", "18.3.1"), ("b", "2.0.0"), ("@scope/a", "1.0.0"));
    }

    #[test]
    fn yarn_classic_and_berry() {
        let old = "# yarn lockfile v1\n\n\"@babel/core@^7.0.0\", \"@babel/core@^7.1.0\":\n  version \"7.24.0\"\n  resolved \"https://x\"\n\nlodash@^4.17.20:\n  version \"4.17.20\"\n\nleft-pad@^1.3.0:\n  version \"1.3.0\"\n";
        let new = "# yarn lockfile v1\n\n\"@babel/core@^7.0.0\", \"@babel/core@^7.1.0\":\n  version \"7.24.0\"\n\nlodash@^4.17.21:\n  version \"4.17.21\"\n\nzod@^3:\n  version \"3.23.8\"\n";
        check("yarn.lock", old, new, ("lodash", "4.17.20", "4.17.21"), ("zod", "3.23.8"), ("left-pad", "1.3.0"));
        let b_old = "__metadata:\n  version: 8\n\n\"app@workspace:.\":\n  version: 0.0.0-use.local\n\n\"lodash@npm:^4.17.20\":\n  version: 4.17.20\n  resolution: \"lodash@npm:4.17.20\"\n\n\"a@npm:1.0.0\":\n  version: 1.0.0\n";
        let b_new = "__metadata:\n  version: 8\n\n\"app@workspace:.\":\n  version: 0.0.0-use.local\n\n\"lodash@npm:^4.17.21\":\n  version: 4.17.21\n\n\"@s/b@npm:2.0.0\":\n  version: 2.0.0\n";
        check("yarn.lock", b_old, b_new, ("lodash", "4.17.20", "4.17.21"), ("@s/b", "2.0.0"), ("a", "1.0.0"));
    }

    #[test]
    fn bun_text_lockfile() {
        let old = "{\n  \"lockfileVersion\": 1,\n  \"workspaces\": {\n    \"\": { \"name\": \"app\", },\n  },\n  \"packages\": {\n    \"react\": [\"react@18.2.0\", \"\", {}, \"sha512-x\"],\n    \"left-pad\": [\"left-pad@1.3.0\", \"\", {}, \"sha512-y\"],\n    \"@types/bun\": [\"@types/bun@1.1.0\", \"\", {}, \"sha512-z\"],\n  },\n}\n";
        let new = "{\n  \"lockfileVersion\": 1,\n  \"packages\": {\n    \"react\": [\"react@18.3.1\", \"\", {}, \"sha512-x\"],\n    \"@types/bun\": [\"@types/bun@1.1.0\", \"\", {}, \"sha512-z\"],\n    \"hono\": [\"hono@4.5.0\", \"\", {}, \"sha512-w\"],\n  },\n}\n";
        check("bun.lock", old, new, ("react", "18.2.0", "18.3.1"), ("hono", "4.5.0"), ("left-pad", "1.3.0"));
    }

    #[test]
    fn cargo_lock() {
        let old = "version = 4\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.200\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n[[package]]\nname = \"syn\"\nversion = \"1.0.109\"\n\n[[package]]\nname = \"syn\"\nversion = \"2.0.60\"\n\n[[package]]\nname = \"atty\"\nversion = \"0.2.14\"\n";
        let new = "version = 4\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.210\"\n\n[[package]]\nname = \"syn\"\nversion = \"1.0.109\"\n\n[[package]]\nname = \"syn\"\nversion = \"2.0.60\"\n\n[[package]]\nname = \"anstream\"\nversion = \"0.6.15\"\n";
        check("Cargo.lock", old, new, ("serde", "1.0.200", "1.0.210"), ("anstream", "0.6.15"), ("atty", "0.2.14"));
        // Two versions of one crate stay one entry.
        let pinned = parse("Cargo.lock", old).unwrap();
        assert_eq!(pinned["syn"].len(), 2);
    }

    #[test]
    fn brewfile_lock() {
        let old = r#"{"entries":{"brew":{"git":{"version":"2.45.0"},"wget":{"version":"1.24.5"}},"cask":{"firefox":{"version":"127.0"}}}}"#;
        let new = r#"{"entries":{"brew":{"git":{"version":"2.46.0"}},"cask":{"firefox":{"version":"127.0"},"iterm2":{"version":"3.5.2"}}}}"#;
        check(
            "Brewfile.lock.json",
            old,
            new,
            ("git", "2.45.0", "2.46.0"),
            ("iterm2 (cask)", "3.5.2"),
            ("wget", "1.24.5"),
        );
    }

    #[test]
    fn new_and_deleted_lockfiles_and_lines() {
        let new = "version = 4\n[[package]]\nname = \"a\"\nversion = \"1.0.0\"\n";
        let d = summarize("Cargo.lock", "", new).unwrap();
        assert_eq!(d.counts(), "1 added");
        let d = summarize("Cargo.lock", new, "").unwrap();
        assert_eq!(d.lines(), vec![('−', "a 1.0.0".to_string())]);
        assert!(summarize("Cargo.lock", "not toml [[", new).is_none());
        assert!(is_lockfile("pnpm-lock.yaml") && !is_lockfile("package.json"));
    }
}
