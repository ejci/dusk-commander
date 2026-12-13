//! Pinned toolchain versions: `.tool-versions` (asdf), `mise.toml`, `.nvmrc`, `.node-version`,
//! `rust-toolchain(.toml)`, then the global mise and rustup settings. The nearest file wins
//! for each tool.

use std::path::Path;

use crate::read_small;

/// A version pinned for a tool, and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    /// `node`, `rust`, `bun`, `python`, …
    pub tool: String,
    pub version: String,
    /// `mise`, `.nvmrc`, `asdf`, `rust-toolchain.toml`, `rustup`.
    pub source: String,
}

impl Pin {
    /// `node 22.11 (mise)`.
    pub fn label(&self) -> String {
        format!("{} {} ({})", self.tool, crate::short_version(&self.version), self.source)
    }
}

/// Every pin found, nearest first.
#[derive(Debug, Default, Clone)]
pub struct Pins(Vec<Pin>);

impl Pins {
    /// Pins for `root`: files in it and its parents (up to the home folder, or `/` outside
    /// it), then the user's global mise config, `~/.tool-versions` and rustup's default.
    pub fn read(root: &Path, home: &Path) -> Self {
        let mut pins = Pins::default();
        let under_home = root.starts_with(home);
        for dir in root.ancestors().take(64) {
            pins.read_dir(dir);
            if under_home && dir == home {
                break;
            }
        }
        pins.read_mise(&home.join(".config/mise/config.toml"), "mise");
        pins.read_tool_versions(&home.join(".tool-versions"));
        if let Some(text) = read_small(&home.join(".rustup/settings.toml"))
            && let Ok(v) = text.parse::<toml::Table>()
            && let Some(t) = v.get("default_toolchain").and_then(|t| t.as_str())
        {
            // `stable-aarch64-apple-darwin` → `stable`.
            let channel = t.split('-').next().unwrap_or(t);
            pins.add("rust", channel, "rustup");
        }
        pins
    }

    /// The nearest pin for `tool`.
    pub fn get(&self, tool: &str) -> Option<&Pin> {
        self.0.iter().find(|p| p.tool == tool)
    }

    fn add(&mut self, tool: &str, version: &str, source: &str) {
        let version = version.trim().trim_start_matches('v');
        if version.is_empty() || self.get(tool).is_some() {
            return;
        }
        self.0.push(Pin { tool: tool.to_string(), version: version.to_string(), source: source.to_string() });
    }

    fn read_dir(&mut self, dir: &Path) {
        for (file, tool) in [(".nvmrc", "node"), (".node-version", "node"), (".python-version", "python")] {
            if let Some(text) = read_small(&dir.join(file))
                && let Some(line) = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))
            {
                self.add(tool, line, file);
            }
        }
        for file in ["mise.toml", ".mise.toml", ".config/mise.toml", "mise/config.toml"] {
            self.read_mise(&dir.join(file), "mise");
        }
        self.read_tool_versions(&dir.join(".tool-versions"));
        if let Some(text) = read_small(&dir.join("rust-toolchain.toml"))
            && let Ok(v) = text.parse::<toml::Table>()
            && let Some(c) = v.get("toolchain").and_then(|t| t.get("channel")).and_then(|c| c.as_str())
        {
            self.add("rust", c, "rust-toolchain.toml");
        }
        if let Some(text) = read_small(&dir.join("rust-toolchain"))
            && let Some(line) = text.lines().map(str::trim).find(|l| !l.is_empty())
            && !line.starts_with('[')
        {
            self.add("rust", line, "rust-toolchain");
        }
    }

    fn read_mise(&mut self, path: &Path, source: &str) {
        let Some(text) = read_small(path) else { return };
        let Ok(v) = text.parse::<toml::Table>() else { return };
        let Some(tools) = v.get("tools").and_then(|t| t.as_table()) else { return };
        for (tool, value) in tools {
            let version = match value {
                toml::Value::String(s) => Some(s.clone()),
                toml::Value::Array(a) => a.first().and_then(|x| x.as_str()).map(str::to_string),
                toml::Value::Table(t) => t.get("version").and_then(|x| x.as_str()).map(str::to_string),
                _ => None,
            };
            if let Some(version) = version {
                self.add(tool_name(tool), &version, source);
            }
        }
    }

    fn read_tool_versions(&mut self, path: &Path) {
        let Some(text) = read_small(path) else { return };
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or_default();
            let mut words = line.split_whitespace();
            if let (Some(tool), Some(version)) = (words.next(), words.next()) {
                self.add(tool_name(tool), version, "asdf");
            }
        }
    }
}

/// asdf and mise names for the same tool.
fn tool_name(name: &str) -> &str {
    match name {
        "nodejs" => "node",
        "golang" => "go",
        other => other,
    }
}
