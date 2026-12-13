//! AI Config Inspector (SPEC §2.6, M11): what AI coding tools are set up for a folder — rule
//! files, skills, slash commands, subagents, hooks and MCP servers — from the folder itself
//! and from the user's global settings, read-only. Drift detection compares the rule files
//! that should say the same thing (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, Cursor rules).
//!
//! Nothing is changed here. Values that may be secrets are never shown: MCP `env` and header
//! values, URL query strings, and arguments that look like keys or follow a `--token`-style
//! flag are masked.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Names in a folder that mean an AI tool is set up there (the pane badge counts these).
pub const MARKERS: &[&str] = &[
    ".claude",
    ".codex",
    ".cursor",
    ".gemini",
    ".opencode",
    "AGENTS.md",
    "CLAUDE.md",
    "CLAUDE.local.md",
    "GEMINI.md",
    ".cursorrules",
    "llms.txt",
    ".mcp.json",
    "opencode.json",
];

/// Whether `name` (an item in a folder) is one of the [`MARKERS`].
pub fn is_marker(name: &str) -> bool {
    MARKERS.contains(&name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Rules,
    Skill,
    Command,
    Subagent,
    Hook,
    Mcp,
    Settings,
}

impl Kind {
    pub const ALL: [Kind; 7] =
        [Kind::Rules, Kind::Skill, Kind::Command, Kind::Subagent, Kind::Hook, Kind::Mcp, Kind::Settings];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Rules => "Rules",
            Kind::Skill => "Skills",
            Kind::Command => "Commands",
            Kind::Subagent => "Subagents",
            Kind::Hook => "Hooks",
            Kind::Mcp => "MCP servers",
            Kind::Settings => "Settings",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tool {
    /// Read by several tools (`AGENTS.md`, `llms.txt`).
    Shared,
    Claude,
    Codex,
    Cursor,
    Gemini,
    OpenCode,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Shared => "Shared",
            Tool::Claude => "Claude",
            Tool::Codex => "Codex",
            Tool::Cursor => "Cursor",
            Tool::Gemini => "Gemini",
            Tool::OpenCode => "OpenCode",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    Project,
    Global,
}

/// One thing a tool is configured with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    pub tool: Tool,
    pub scope: Scope,
    pub name: String,
    /// The file it comes from (open it to read the whole thing).
    pub path: PathBuf,
    /// A one-line summary: a description, a hook's event and command, an MCP command.
    pub detail: String,
}

/// How a rule file compares with the canonical one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriftState {
    /// A symbolic link to it.
    Linked,
    /// Imports it (`@AGENTS.md`, Claude's import syntax) instead of repeating it.
    Imports,
    Same,
    Differs {
        added: usize,
        removed: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drift {
    /// The canonical file (`AGENTS.md` if there is one, else `CLAUDE.md`).
    pub canonical: PathBuf,
    pub other: PathBuf,
    pub state: DriftState,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inspection {
    pub dir: PathBuf,
    pub items: Vec<Item>,
    pub drift: Vec<Drift>,
    /// Files that couldn't be read or parsed, with the reason.
    pub problems: Vec<String>,
}

/// Rule files larger than this aren't compared.
const MAX_RULES: u64 = 2 << 20;
/// Settings files larger than this aren't parsed (`~/.claude.json` can grow large).
const MAX_JSON: u64 = 32 << 20;

/// The user's home folder (global scope).
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Inspects `dir` (project scope) and `home` (global scope). Blocking: run it off the UI thread.
pub fn inspect(dir: &Path, home: &Path) -> Inspection {
    let mut out = Inspection { dir: dir.to_path_buf(), ..Default::default() };
    let mut c = Collector { out: &mut out };
    project(&mut c, dir);
    global(&mut c, home);
    out.items.sort_by(|a, b| (a.kind, a.scope, a.tool, &a.name).cmp(&(b.kind, b.scope, b.tool, &b.name)));
    out.drift = drift(dir);
    out
}

struct Collector<'a> {
    out: &'a mut Inspection,
}

impl Collector<'_> {
    fn push(&mut self, kind: Kind, tool: Tool, scope: Scope, name: impl Into<String>, path: &Path, detail: String) {
        self.out.items.push(Item { kind, tool, scope, name: name.into(), path: path.to_path_buf(), detail });
    }

    fn problem(&mut self, path: &Path, why: impl std::fmt::Display) {
        self.out.problems.push(format!("{}: {why}", path.display()));
    }

    /// A rule file, if it exists: its first heading or line as the summary.
    fn rules(&mut self, tool: Tool, scope: Scope, path: &Path) {
        if !path.is_file() {
            return;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let detail = match std::fs::read_to_string(path) {
            Ok(text) => rules_summary(&text),
            Err(e) => e.to_string(),
        };
        self.push(Kind::Rules, tool, scope, name, path, detail);
    }

    /// Markdown files in `dir` (one level, or recursive), each with its front matter.
    fn markdown_dir(&mut self, kind: Kind, tool: Tool, scope: Scope, dir: &Path, prefix: &str, recursive: bool) {
        for path in files(dir, recursive, &["md", "mdc"]) {
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let fm = front_matter(&text);
            let name = fm.get("name").cloned().unwrap_or_else(|| {
                // Nested commands are namespaced: `frontend/build.md` is `/frontend:build`.
                let rel = path.strip_prefix(dir).unwrap_or(&path).with_extension("");
                let rel = rel.to_string_lossy().replace('/', ":");
                if prefix.is_empty() { stem.clone() } else { rel }
            });
            let detail = fm
                .get("description")
                .cloned()
                .unwrap_or_else(|| rules_summary(body(&text)))
                .chars()
                .take(200)
                .collect();
            self.push(kind, tool, scope, format!("{prefix}{name}"), &path, detail);
        }
    }

    /// `skills/<name>/SKILL.md`.
    fn skills(&mut self, tool: Tool, scope: Scope, dir: &Path) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut found: Vec<PathBuf> = rd.flatten().map(|e| e.path().join("SKILL.md")).filter(|p| p.is_file()).collect();
        found.sort();
        for path in found {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let fm = front_matter(&text);
            let folder = path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
            let name = fm.get("name").cloned().or(folder).unwrap_or_default();
            let detail = fm.get("description").cloned().unwrap_or_default().chars().take(200).collect();
            self.push(Kind::Skill, tool, scope, name, &path, detail);
        }
    }

    fn json(&mut self, path: &Path) -> Option<serde_json::Value> {
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > MAX_JSON {
            return None;
        }
        let text = std::fs::read_to_string(path).map_err(|e| self.problem(path, e)).ok()?;
        match serde_json::from_str(&strip_json_comments(&text)) {
            Ok(v) => Some(v),
            Err(e) => {
                self.problem(path, format!("not valid JSON ({e})"));
                None
            }
        }
    }

    /// Claude-style settings: hooks, and a summary of permissions.
    fn claude_settings(&mut self, scope: Scope, path: &Path) {
        let Some(v) = self.json(path) else { return };
        if let Some(hooks) = v.get("hooks").and_then(|h| h.as_object()) {
            for (event, entries) in hooks {
                for entry in entries.as_array().into_iter().flatten() {
                    let matcher = entry.get("matcher").and_then(|m| m.as_str()).filter(|m| !m.is_empty());
                    for hook in entry.get("hooks").and_then(|h| h.as_array()).into_iter().flatten() {
                        let command = hook
                            .get("command")
                            .and_then(|c| c.as_str())
                            .or_else(|| hook.get("prompt").and_then(|c| c.as_str()))
                            .unwrap_or("");
                        let name = match matcher {
                            Some(m) => format!("{event} · {m}"),
                            None => event.clone(),
                        };
                        self.push(Kind::Hook, Tool::Claude, scope, name, path, mask_command(command));
                    }
                }
            }
        }
        let count =
            |key: &str| v.get("permissions").and_then(|p| p.get(key)).and_then(|a| a.as_array()).map_or(0, |a| a.len());
        let (allow, ask, deny) = (count("allow"), count("ask"), count("deny"));
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut parts = Vec::new();
        if allow + ask + deny > 0 {
            parts.push(format!("permissions: {allow} allowed, {ask} ask, {deny} denied"));
        }
        if let Some(m) = v.get("model").and_then(|m| m.as_str()) {
            parts.push(format!("model {m}"));
        }
        if let Some(n) = v.get("enabledPlugins").and_then(|p| p.as_object()).map(|p| p.len()).filter(|n| *n > 0) {
            parts.push(format!("{n} plugins"));
        }
        self.push(Kind::Settings, Tool::Claude, scope, name, path, parts.join(" · "));
    }

    /// `{"mcpServers": {name: {command, args, url, env, headers}}}` (Claude, Cursor, Gemini).
    fn mcp_servers(&mut self, tool: Tool, scope: Scope, path: &Path, key: &str) {
        let Some(v) = self.json(path) else { return };
        let Some(servers) = v.get(key).and_then(|s| s.as_object()) else { return };
        for (name, s) in servers {
            self.push(Kind::Mcp, tool, scope, name.clone(), path, mcp_detail(s));
        }
    }

    /// OpenCode: `{"mcp": {name: {type, command: [...], url, environment}}}`.
    fn opencode(&mut self, scope: Scope, path: &Path) {
        let Some(v) = self.json(path) else { return };
        for (name, s) in v.get("mcp").and_then(|s| s.as_object()).into_iter().flatten() {
            self.push(Kind::Mcp, Tool::OpenCode, scope, name.clone(), path, mcp_detail(s));
        }
    }

    /// Codex: `[mcp_servers.<name>]` in `config.toml`.
    fn codex_config(&mut self, scope: Scope, path: &Path) {
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let table: toml::Table = match toml::from_str(&text) {
            Ok(t) => t,
            Err(e) => return self.problem(path, format!("not valid TOML ({})", e.message())),
        };
        for (name, s) in table.get("mcp_servers").and_then(|s| s.as_table()).into_iter().flatten() {
            let json = serde_json::to_value(s).unwrap_or_default();
            self.push(Kind::Mcp, Tool::Codex, scope, name.clone(), path, mcp_detail(&json));
        }
        if let Some(m) = table.get("model").and_then(|m| m.as_str()) {
            self.push(Kind::Settings, Tool::Codex, scope, "config.toml", path, format!("model {m}"));
        }
    }
}

fn project(c: &mut Collector, dir: &Path) {
    use Scope::Project as P;
    c.rules(Tool::Shared, P, &dir.join("AGENTS.md"));
    c.rules(Tool::Claude, P, &dir.join("CLAUDE.md"));
    c.rules(Tool::Claude, P, &dir.join("CLAUDE.local.md"));
    c.rules(Tool::Claude, P, &dir.join(".claude/CLAUDE.md"));
    c.rules(Tool::Gemini, P, &dir.join("GEMINI.md"));
    c.rules(Tool::Cursor, P, &dir.join(".cursorrules"));
    c.rules(Tool::Shared, P, &dir.join("llms.txt"));
    c.markdown_dir(Kind::Rules, Tool::Cursor, P, &dir.join(".cursor/rules"), "", true);
    c.skills(Tool::Claude, P, &dir.join(".claude/skills"));
    c.markdown_dir(Kind::Command, Tool::Claude, P, &dir.join(".claude/commands"), "/", true);
    c.markdown_dir(Kind::Subagent, Tool::Claude, P, &dir.join(".claude/agents"), "", false);
    c.markdown_dir(Kind::Command, Tool::OpenCode, P, &dir.join(".opencode/command"), "/", true);
    c.markdown_dir(Kind::Subagent, Tool::OpenCode, P, &dir.join(".opencode/agent"), "", false);
    toml_commands(c, Tool::Gemini, P, &dir.join(".gemini/commands"));
    c.claude_settings(P, &dir.join(".claude/settings.json"));
    c.claude_settings(P, &dir.join(".claude/settings.local.json"));
    c.mcp_servers(Tool::Claude, P, &dir.join(".mcp.json"), "mcpServers");
    c.mcp_servers(Tool::Cursor, P, &dir.join(".cursor/mcp.json"), "mcpServers");
    c.mcp_servers(Tool::Gemini, P, &dir.join(".gemini/settings.json"), "mcpServers");
    c.opencode(P, &dir.join("opencode.json"));
    c.codex_config(P, &dir.join(".codex/config.toml"));
}

fn global(c: &mut Collector, home: &Path) {
    use Scope::Global as G;
    c.rules(Tool::Claude, G, &home.join(".claude/CLAUDE.md"));
    c.rules(Tool::Codex, G, &home.join(".codex/AGENTS.md"));
    c.rules(Tool::Gemini, G, &home.join(".gemini/GEMINI.md"));
    c.rules(Tool::OpenCode, G, &home.join(".config/opencode/AGENTS.md"));
    c.skills(Tool::Claude, G, &home.join(".claude/skills"));
    c.markdown_dir(Kind::Command, Tool::Claude, G, &home.join(".claude/commands"), "/", true);
    c.markdown_dir(Kind::Subagent, Tool::Claude, G, &home.join(".claude/agents"), "", false);
    c.markdown_dir(Kind::Command, Tool::Codex, G, &home.join(".codex/prompts"), "/", false);
    toml_commands(c, Tool::Gemini, G, &home.join(".gemini/commands"));
    c.claude_settings(G, &home.join(".claude/settings.json"));
    // User-scope MCP servers live in ~/.claude.json, next to much else; only `mcpServers` is read.
    c.mcp_servers(Tool::Claude, G, &home.join(".claude.json"), "mcpServers");
    c.mcp_servers(Tool::Cursor, G, &home.join(".cursor/mcp.json"), "mcpServers");
    c.mcp_servers(Tool::Gemini, G, &home.join(".gemini/settings.json"), "mcpServers");
    c.opencode(G, &home.join(".config/opencode/opencode.json"));
    c.codex_config(G, &home.join(".codex/config.toml"));
}

/// Gemini's custom commands: `commands/**/*.toml` with a `description`.
fn toml_commands(c: &mut Collector, tool: Tool, scope: Scope, dir: &Path) {
    for path in files(dir, true, &["toml"]) {
        let rel = path.strip_prefix(dir).unwrap_or(&path).with_extension("");
        let name = format!("/{}", rel.to_string_lossy().replace('/', ":"));
        let detail = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| toml::from_str::<toml::Table>(&t).ok())
            .and_then(|t| t.get("description").and_then(|d| d.as_str()).map(str::to_string))
            .unwrap_or_default();
        c.push(Kind::Command, tool, scope, name, &path, detail);
    }
}

/// Files with one of `exts` under `dir`, sorted (hidden files left out).
fn files(dir: &Path, recursive: bool, exts: &[&str]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() && recursive && out.len() < 2000 => stack.push(p),
                Ok(_) if p.is_file() && p.extension().is_some_and(|x| exts.iter().any(|e| x == *e)) => out.push(p),
                _ => {}
            }
        }
    }
    out.sort();
    out
}

/// `key: value` lines of a leading `---` block.
pub fn front_matter(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else { return out };
    for line in rest.lines() {
        if line.trim_end() == "---" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && !k.starts_with(' ')
        {
            let v = v.trim().trim_matches('"').trim_matches('\'').to_string();
            if !v.is_empty() {
                out.insert(k.trim().to_string(), v);
            }
        }
    }
    out
}

/// Text after any front matter.
fn body(text: &str) -> &str {
    if let Some(rest) = text.strip_prefix("---\n")
        && let Some(end) = rest.find("\n---")
    {
        return rest[end + 4..].trim_start_matches(['-', '\r', '\n']);
    }
    text
}

/// The first heading, else the first non-empty line, else the size.
fn rules_summary(text: &str) -> String {
    let lines = text.lines().count();
    let first = text
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with('#'))
        .or_else(|| text.lines().map(str::trim).find(|l| !l.is_empty()))
        .map(|l| l.trim_start_matches('#').trim().chars().take(120).collect::<String>())
        .unwrap_or_default();
    if first.is_empty() { format!("{lines} lines") } else { format!("{first} · {lines} lines") }
}

/// An MCP server in one line: its command (masked) or URL (without query), its transport, and
/// the names (never the values) of its environment variables and headers.
fn mcp_detail(s: &serde_json::Value) -> String {
    let str_of = |k: &str| s.get(k).and_then(|v| v.as_str());
    let mut parts = Vec::new();
    let command: Vec<String> = match s.get("command") {
        Some(serde_json::Value::String(c)) => {
            let mut v = vec![c.clone()];
            v.extend(
                s.get("args")
                    .and_then(|a| a.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|a| a.as_str())
                    .map(str::to_string),
            );
            v
        }
        // OpenCode writes the whole command as an array.
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(|x| x.as_str()).map(str::to_string).collect(),
        _ => Vec::new(),
    };
    if !command.is_empty() {
        parts.push(mask_args(&command).join(" "));
    }
    if let Some(url) = str_of("url").or_else(|| str_of("httpUrl")).or_else(|| str_of("serverUrl")) {
        parts.push(url.split(['?', '#']).next().unwrap_or(url).to_string());
    }
    if let Some(t) = str_of("type").or_else(|| str_of("transport")) {
        parts.push(format!("({t})"));
    }
    for key in ["env", "environment", "headers"] {
        if let Some(obj) = s.get(key).and_then(|e| e.as_object()).filter(|o| !o.is_empty()) {
            let names: Vec<&str> = obj.keys().map(String::as_str).collect();
            parts.push(format!("{key}: {}", names.join(", ")));
        }
    }
    if s.get("disabled").and_then(|d| d.as_bool()) == Some(true)
        || s.get("enabled").and_then(|d| d.as_bool()) == Some(false)
    {
        parts.push("disabled".into());
    }
    parts.join(" ")
}

/// A shell command line with secret-looking words masked.
fn mask_command(command: &str) -> String {
    let words: Vec<String> = command.split_whitespace().map(str::to_string).collect();
    let line = mask_args(&words).join(" ");
    line.chars().take(240).collect()
}

/// Masks values that look like secrets: anything the secret scanner flags, values after a
/// `--token` / `--api-key` / `--password`-style flag, and `KEY=value` with a secret-ish key.
fn mask_args(args: &[String]) -> Vec<String> {
    let secretish = |name: &str| {
        let n = name.trim_start_matches('-').to_ascii_lowercase();
        ["token", "key", "secret", "password", "passwd", "auth", "bearer", "credential"].iter().any(|w| n.contains(w))
    };
    let mut out = Vec::with_capacity(args.len());
    let mut mask_next = false;
    for a in args {
        if mask_next {
            out.push("•••".to_string());
            mask_next = false;
            continue;
        }
        if !crate::secrets::scan(a).is_empty() {
            out.push("•••".to_string());
            continue;
        }
        if let Some((k, _)) = a.split_once('=')
            && secretish(k)
        {
            out.push(format!("{k}=•••"));
            continue;
        }
        if a.starts_with('-') && secretish(a) {
            mask_next = true;
        }
        if a.eq_ignore_ascii_case("bearer") {
            mask_next = true;
        }
        out.push(a.clone());
    }
    out
}

/// JSON with `//` and `/* */` comments removed (Cursor, Gemini and OpenCode allow them).
fn strip_json_comments(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut i, mut in_str) = (0, false);
    let mut start = 0;
    while i < b.len() {
        if in_str {
            if b[i] == b'\\' {
                i += 2;
                continue;
            }
            if b[i] == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match (b[i], b.get(i + 1)) {
            (b'"', _) => {
                in_str = true;
                i += 1;
            }
            (b'/', Some(b'/')) => {
                out.push_str(&text[start..i]);
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                start = i;
            }
            (b'/', Some(b'*')) => {
                out.push_str(&text[start..i]);
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(b.len());
                start = i;
            }
            _ => i += 1,
        }
    }
    out.push_str(&text[start.min(text.len())..]);
    out
}

/// Whether `other` may be replaced by a link to the canonical rule file. Cursor's `.mdc` rules
/// need their own header, so they aren't.
pub fn can_link(other: &Path) -> bool {
    other.extension().is_none_or(|x| x != "mdc")
}

/// The link text that makes a link at `link` point at `target`: relative, so the repository
/// can be moved or cloned (`AGENTS.md`, or `../../AGENTS.md` from `.cursor/rules/`).
pub fn link_target(link: &Path, target: &Path) -> PathBuf {
    let from: Vec<_> = link.parent().map(|p| p.components().collect()).unwrap_or_default();
    let to: Vec<_> = target.components().collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for c in &to[common..] {
        out.push(c);
    }
    out
}

/// Rule files to compare, canonical first: `AGENTS.md`, else `CLAUDE.md`.
pub fn rule_files(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = ["AGENTS.md", "CLAUDE.md", "GEMINI.md", ".cursorrules"]
        .iter()
        .map(|n| dir.join(n))
        .filter(|p| std::fs::symlink_metadata(p).is_ok())
        .collect();
    // Cursor rules take part when there is exactly one (several split the rules on purpose).
    let cursor = files(&dir.join(".cursor/rules"), true, &["md", "mdc"]);
    if let [one] = cursor.as_slice() {
        out.push(one.clone());
    }
    out
}

fn drift(dir: &Path) -> Vec<Drift> {
    let files = rule_files(dir);
    let Some((canonical, others)) = files.split_first() else { return Vec::new() };
    let Some(base) = read_small(canonical) else { return Vec::new() };
    let base_real = canonical.canonicalize().ok();
    let canonical_name = canonical.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut out = Vec::new();
    for other in others {
        let linked = std::fs::symlink_metadata(other).is_ok_and(|m| m.file_type().is_symlink())
            && other.canonicalize().ok() == base_real;
        let state = if linked {
            DriftState::Linked
        } else {
            let Some(text) = read_small(other) else { continue };
            let text = if other.extension().is_some_and(|x| x == "mdc") { body(&text).to_string() } else { text };
            if text.trim() == base.trim() {
                DriftState::Same
            } else if imports(&text, &canonical_name) {
                DriftState::Imports
            } else {
                let (added, removed) = line_diff(&base, &text);
                DriftState::Differs { added, removed }
            }
        };
        out.push(Drift { canonical: canonical.clone(), other: other.clone(), state });
    }
    out
}

/// The file is (almost) only `@AGENTS.md` imports.
fn imports(text: &str, canonical: &str) -> bool {
    let needle = format!("@{canonical}");
    let meaningful: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    meaningful.iter().any(|l| l.contains(&needle)) && meaningful.len() <= 3
}

fn read_small(p: &Path) -> Option<String> {
    let meta = std::fs::metadata(p).ok()?;
    (meta.len() <= MAX_RULES).then(|| std::fs::read_to_string(p).ok()).flatten()
}

/// Lines only in `b` (added) and only in `a` (removed).
fn line_diff(a: &str, b: &str) -> (usize, usize) {
    let diff = similar::TextDiff::from_lines(a, b);
    let (mut added, mut removed) = (0, 0);
    for op in diff.iter_all_changes() {
        match op.tag() {
            similar::ChangeTag::Insert => added += 1,
            similar::ChangeTag::Delete => removed += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    (added, removed)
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
    fn inspects_project_and_global_config() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, home) = (tmp.path().join("proj"), tmp.path().join("home"));
        write(&dir, "AGENTS.md", "# Project rules\nUse tabs.\n");
        write(&dir, "CLAUDE.md", "# Project rules\nUse tabs.\nAlso spaces.\n");
        write(&dir, "GEMINI.md", "# Project rules\nUse tabs.\n");
        write(&dir, ".claude/skills/review/SKILL.md", "---\nname: review\ndescription: Reviews diffs\n---\nBody\n");
        write(&dir, ".claude/commands/ship.md", "---\ndescription: Ship it\n---\nDo it\n");
        write(&dir, ".claude/commands/fe/build.md", "Build the frontend\n");
        write(&dir, ".claude/agents/tester.md", "---\nname: tester\ndescription: Runs tests\n---\n");
        write(
            &dir,
            ".claude/settings.json",
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"check.sh --token abc123"}]}]},"permissions":{"allow":["Bash(ls)"],"deny":[]}}"#,
        );
        write(
            &dir,
            ".mcp.json",
            r#"{"mcpServers":{"github":{"command":"npx","args":["-y","server-github","--api-key","sk-live-1234567890abcdef"],"env":{"GITHUB_TOKEN":"ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}},"docs":{"type":"http","url":"https://mcp.example.com/sse?key=secret"}}}"#,
        );
        write(
            &dir,
            ".cursor/mcp.json",
            "{\n  // comment\n  \"mcpServers\": {\"local\": {\"command\": \"node\", \"args\": [\"srv.js\"]}}\n}\n",
        );
        write(
            &dir,
            ".codex/config.toml",
            "model = \"o3\"\n[mcp_servers.fs]\ncommand = \"mcp-fs\"\nargs = [\"/tmp\"]\n",
        );
        write(&dir, "opencode.json", r#"{"mcp":{"ctx":{"type":"local","command":["ctx-mcp","--stdio"]}}}"#);
        write(&home, ".claude/CLAUDE.md", "Be brief.\n");
        write(&home, ".claude.json", r#"{"mcpServers":{"memory":{"command":"mcp-memory"}},"projects":{}}"#);

        let i = inspect(&dir, &home);
        let find = |kind: Kind, name: &str| {
            i.items
                .iter()
                .find(|x| x.kind == kind && x.name == name)
                .unwrap_or_else(|| panic!("{name} in {:?}", i.items))
        };
        assert_eq!(find(Kind::Rules, "AGENTS.md").detail, "Project rules · 2 lines");
        assert_eq!(find(Kind::Skill, "review").detail, "Reviews diffs");
        assert_eq!(find(Kind::Command, "/ship").detail, "Ship it");
        find(Kind::Command, "/fe:build");
        assert_eq!(find(Kind::Subagent, "tester").detail, "Runs tests");
        let hook = find(Kind::Hook, "PreToolUse · Bash");
        assert_eq!(hook.detail, "check.sh --token •••", "the token is masked");
        let gh = find(Kind::Mcp, "github");
        assert!(gh.detail.starts_with("npx -y server-github --api-key •••"), "{}", gh.detail);
        assert!(gh.detail.contains("env: GITHUB_TOKEN") && !gh.detail.contains("ghp_"), "{}", gh.detail);
        let docs = find(Kind::Mcp, "docs");
        assert_eq!(docs.detail, "https://mcp.example.com/sse (http)", "no query string");
        assert_eq!(find(Kind::Mcp, "local").tool, Tool::Cursor, "JSON with comments parses");
        assert_eq!(find(Kind::Mcp, "fs").detail, "mcp-fs /tmp");
        assert_eq!(find(Kind::Mcp, "ctx").detail, "ctx-mcp --stdio (local)");
        assert_eq!(find(Kind::Mcp, "memory").scope, Scope::Global);
        assert_eq!(find(Kind::Rules, "CLAUDE.md").scope, Scope::Project);
        assert!(i.items.iter().any(|x| x.kind == Kind::Rules && x.scope == Scope::Global && x.name == "CLAUDE.md"));
        assert!(find(Kind::Settings, "settings.json").detail.contains("1 allowed"));
        assert!(i.problems.is_empty(), "{:?}", i.problems);

        // Drift: CLAUDE.md has one extra line; GEMINI.md is the same.
        let states: Vec<(String, DriftState)> = i
            .drift
            .iter()
            .map(|d| (d.other.file_name().unwrap().to_string_lossy().into_owned(), d.state.clone()))
            .collect();
        assert_eq!(
            states,
            vec![
                ("CLAUDE.md".into(), DriftState::Differs { added: 1, removed: 0 }),
                ("GEMINI.md".into(), DriftState::Same),
            ]
        );
    }

    #[test]
    fn drift_recognises_links_and_imports() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        write(dir, "AGENTS.md", "# Rules\n");
        std::os::unix::fs::symlink("AGENTS.md", dir.join("CLAUDE.md")).unwrap();
        write(dir, "GEMINI.md", "# Gemini\n@AGENTS.md\n");
        let d = drift(dir);
        assert_eq!(d[0].state, DriftState::Linked);
        assert_eq!(d[1].state, DriftState::Imports);
        assert!(is_marker(".mcp.json") && !is_marker("README.md"));
        assert_eq!(link_target(Path::new("/r/CLAUDE.md"), Path::new("/r/AGENTS.md")), PathBuf::from("AGENTS.md"));
        assert_eq!(
            link_target(Path::new("/r/.cursor/rules/x.md"), Path::new("/r/AGENTS.md")),
            PathBuf::from("../../AGENTS.md")
        );
        assert!(can_link(Path::new("/r/CLAUDE.md")) && !can_link(Path::new("/r/.cursor/rules/a.mdc")));
    }
}
