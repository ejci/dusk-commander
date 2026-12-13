//! Dusk Commander's text configuration (SPEC §2.10): `~/.config/duskc/config.toml`, `keymap.toml` and
//! `themes/*.toml`. Files are versioned, validated, and reloaded while Dusk Commander runs; a file with
//! an error never replaces the last valid version of itself.
//!
//! This crate reads and writes files with `std::fs` and is called from the I/O runtime, never
//! from the UI thread.

pub mod edit;
pub mod keymap;
mod schema;
pub mod theme;

use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub use edit::{EditError, Value};
pub use keymap::{KeyOverride, KeymapFile};
pub use schema::*;
pub use theme::{Palette, Theme, ThemeAppearance};

static DEV_BUILD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Marks this process as a development build (`Dusk Commander Dev.app`, or `duskc` run from
/// `target/`), set once at startup: it keeps its settings, session, caches and logs apart from
/// the installed app's, so the two never mix.
pub fn set_dev_build() {
    DEV_BUILD.store(true, Ordering::Relaxed);
}

pub fn is_dev_build() -> bool {
    DEV_BUILD.load(Ordering::Relaxed)
}

/// `~/.config/duskc` (`~/.config/duskc-dev` for a development build), or `$DUSKC_CONFIG_DIR`
/// (tests, benchmarks, a throwaway profile).
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("DUSKC_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
    home.join(if is_dev_build() { ".config/duskc-dev" } else { ".config/duskc" })
}

pub fn config_file(dir: &Path) -> PathBuf {
    dir.join("config.toml")
}

pub fn keymap_file(dir: &Path) -> PathBuf {
    dir.join("keymap.toml")
}

pub fn themes_dir(dir: &Path) -> PathBuf {
    dir.join("themes")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The file was not applied; the last valid version stays active.
    Error,
    /// The file was applied, but part of it was ignored.
    Warning,
    /// Informational, e.g. an older file migrated in memory.
    Notice,
}

/// Something wrong with a configuration file, shown in a banner and in Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub severity: Severity,
    pub file: PathBuf,
    pub message: String,
    /// 1-based line, when known.
    pub line: Option<usize>,
}

impl Problem {
    pub fn error(file: &Path, message: impl Into<String>) -> Self {
        Self { severity: Severity::Error, file: file.into(), message: message.into(), line: None }
    }

    pub fn warning(file: &Path, message: impl Into<String>) -> Self {
        Self { severity: Severity::Warning, file: file.into(), message: message.into(), line: None }
    }

    fn from_toml(file: &Path, text: &str, e: &toml::de::Error) -> Self {
        let line = e.span().map(|s| line_of(text, s.start));
        Self { severity: Severity::Error, file: file.into(), message: e.message().trim().to_string(), line }
    }

    /// "config.toml, line 12: invalid type…"
    pub fn summary(&self) -> String {
        let name = self.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match self.line {
            Some(line) => format!("{name}, line {line}: {}", self.message),
            None => format!("{name}: {}", self.message),
        }
    }
}

fn line_of(text: &str, offset: usize) -> usize {
    text.as_bytes()[..offset.min(text.len())].iter().filter(|&&b| b == b'\n').count() + 1
}

/// Migrations from older `schema_version`s, applied in memory in order: entry `i` turns a
/// version `i + 1` table into version `i + 2`. Empty until the schema first changes.
const MIGRATIONS: &[fn(&mut toml::Table)] = &[];

/// Parses `config.toml`. Unknown keys are warnings; syntax and type errors are an `Err` with
/// the line, and the caller keeps its previous config.
pub fn parse_config(text: &str, file: &Path) -> Result<(Config, Vec<Problem>), Problem> {
    let table: toml::Table = toml::from_str(text).map_err(|e| Problem::from_toml(file, text, &e))?;
    let mut problems = Vec::new();
    let version = match table.get("schema_version") {
        None => {
            problems.push(Problem::warning(file, format!("add `schema_version = {SCHEMA_VERSION}` at the top")));
            SCHEMA_VERSION
        }
        Some(toml::Value::Integer(v)) => *v,
        Some(_) => return Err(Problem::error(file, "schema_version must be a whole number")),
    };
    if version > SCHEMA_VERSION {
        return Err(Problem::error(
            file,
            format!("schema_version {version} comes from a newer Dusk Commander (this one reads {SCHEMA_VERSION})"),
        ));
    }
    let first_migration = SCHEMA_VERSION as usize - 1 - MIGRATIONS.len();
    if version < 1 || (version as usize) <= first_migration {
        return Err(Problem::error(file, format!("unknown schema_version {version}")));
    }

    let mut ignored = Vec::new();
    let config: Config = if version == SCHEMA_VERSION {
        let de = toml::Deserializer::parse(text).map_err(|e| Problem::from_toml(file, text, &e))?;
        serde_ignored::deserialize(de, |path| ignored.push(path.to_string()))
            .map_err(|e: toml::de::Error| Problem::from_toml(file, text, &e))?
    } else {
        let mut table = table;
        for migrate in &MIGRATIONS[(version as usize - 1 - first_migration)..] {
            migrate(&mut table);
        }
        table.insert("schema_version".into(), toml::Value::Integer(SCHEMA_VERSION));
        problems.push(Problem {
            severity: Severity::Notice,
            file: file.into(),
            message: format!("written for schema_version {version}; read as {SCHEMA_VERSION}"),
            line: None,
        });
        serde_ignored::deserialize(toml::Value::Table(table), |path| ignored.push(path.to_string()))
            .map_err(|e: toml::de::Error| Problem::error(file, e.message().trim()))?
    };
    for key in ignored {
        problems.push(Problem::warning(file, format!("unknown setting `{key}` is ignored")));
    }
    Ok((config, problems))
}

/// Everything read from the configuration directory.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub dir: PathBuf,
    pub config: Config,
    /// `false` on the very first launch: First Launch is shown until the file exists.
    pub config_exists: bool,
    pub keymap: KeymapFile,
    /// Built-in themes first, then `themes/*.toml` sorted by file name.
    pub themes: Vec<Theme>,
    theme_files: Vec<(PathBuf, Theme)>,
    pub problems: Vec<Problem>,
    /// The folders that exist and can be watched for changes: the configuration folder and
    /// its `themes/` folder. Checked while loading, off the UI thread.
    pub watchable: Vec<PathBuf>,
}

impl Loaded {
    /// Built-in defaults, as if the directory were empty.
    pub fn defaults(dir: PathBuf) -> Self {
        Self {
            dir,
            config: Config::default(),
            config_exists: false,
            keymap: KeymapFile::default(),
            themes: theme::builtin(),
            theme_files: Vec::new(),
            problems: Vec::new(),
            watchable: Vec::new(),
        }
    }

    /// The theme for the given appearance, as chosen in `general.light_theme` / `dark_theme`.
    pub fn theme(&self, dark: bool) -> &Theme {
        let (name, fallback) = if dark {
            (&self.config.general.dark_theme, theme::BUILTIN_DARK)
        } else {
            (&self.config.general.light_theme, theme::BUILTIN_LIGHT)
        };
        self.themes
            .iter()
            .rev()
            .find(|t| &t.name == name)
            .or_else(|| self.themes.iter().find(|t| t.name == fallback))
            .expect("built-in themes are always present")
    }

    pub fn has_errors(&self) -> bool {
        self.problems.iter().any(|p| p.severity == Severity::Error)
    }
}

/// Reads the configuration directory. A file that fails to parse keeps its version from
/// `previous` (or the built-in default) and adds an error to `problems`.
pub fn load(dir: &Path, previous: Option<&Loaded>) -> Loaded {
    let mut out = Loaded::defaults(dir.to_path_buf());
    let file = config_file(dir);
    match std::fs::read_to_string(&file) {
        Ok(text) => {
            out.config_exists = true;
            match parse_config(&text, &file) {
                Ok((config, problems)) => {
                    out.config = config;
                    out.problems.extend(problems);
                }
                Err(problem) => {
                    if let Some(prev) = previous {
                        out.config = prev.config.clone();
                    }
                    out.problems.push(problem);
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            out.config_exists = true;
            if let Some(prev) = previous {
                out.config = prev.config.clone();
            }
            out.problems.push(Problem::error(&file, e.to_string()));
        }
    }

    let file = keymap_file(dir);
    match std::fs::read_to_string(&file) {
        Ok(text) => match keymap::parse(&text, &file) {
            Ok((k, problems)) => {
                out.keymap = k;
                out.problems.extend(problems);
            }
            Err(problem) => {
                if let Some(prev) = previous {
                    out.keymap = prev.keymap.clone();
                }
                out.problems.push(problem);
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => out.problems.push(Problem::error(&file, e.to_string())),
    }

    out.watchable = [dir.to_path_buf(), themes_dir(dir)].into_iter().filter(|d| d.is_dir()).collect();

    let mut files: Vec<PathBuf> = std::fs::read_dir(themes_dir(dir))
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "toml")).collect()
        })
        .unwrap_or_default();
    files.sort();
    for path in files {
        let parsed = std::fs::read_to_string(&path)
            .map_err(|e| Problem::error(&path, e.to_string()))
            .and_then(|text| theme::parse(&text, &path));
        match parsed {
            Ok((t, problems)) => {
                out.theme_files.push((path, t));
                out.problems.extend(problems);
            }
            Err(problem) => {
                if let Some((_, t)) = previous.and_then(|p| p.theme_files.iter().find(|(f, _)| *f == path)) {
                    out.theme_files.push((path, t.clone()));
                }
                out.problems.push(problem);
            }
        }
    }
    out.themes.extend(out.theme_files.iter().map(|(_, t)| t.clone()));

    let names: Vec<&str> = out.themes.iter().map(|t| t.name.as_str()).collect();
    let file = config_file(dir);
    for name in [&out.config.general.light_theme, &out.config.general.dark_theme] {
        if !names.contains(&name.as_str()) {
            out.problems.push(Problem::warning(&file, format!("no theme named \"{name}\"; using the built-in one")));
        }
    }
    out
}

/// Ensures `dir` exists on disk. Blocking; call from `IoRuntime`.
pub fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// Writes `text` to `path` through a unique `0600` temporary file and a rename, so a reader
/// (the hot-reload watcher) never sees half a file.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let tmp =
        path.with_file_name(format!(".{name}.{}.{}.tmp", std::process::id(), NEXT_TMP.fetch_add(1, Ordering::Relaxed)));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    if let Err(e) = f.write_all(text.as_bytes()) {
        drop(f);
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    drop(f);
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Sets one key in `config.toml`, creating the file from [`TEMPLATE`] if it doesn't exist.
pub fn update(dir: &Path, key: &str, v: Value) -> Result<(), String> {
    update_many(dir, &[(key, v)])
}

/// Sets several keys in one write.
pub fn update_many(dir: &Path, changes: &[(&str, Value)]) -> Result<(), String> {
    let file = config_file(dir);
    let mut text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => TEMPLATE.to_string(),
        Err(e) => return Err(e.to_string()),
    };
    for (key, v) in changes {
        text = edit::set(&text, key, v.clone()).map_err(|e| e.to_string())?;
    }
    write_atomic(&file, &text).map_err(|e| e.to_string())
}

/// Creates `keymap.toml` from its template if it doesn't exist, and returns its path.
pub fn ensure_keymap_file(dir: &Path) -> std::io::Result<PathBuf> {
    let file = keymap_file(dir);
    if !file.exists() {
        write_atomic(&file, keymap::TEMPLATE)?;
    }
    Ok(file)
}

/// The commented `config.toml` written on first launch.
pub const TEMPLATE: &str = r#"# Dusk Commander settings. The Settings window (Cmd+,) edits this file and keeps your comments.
# Changes apply as soon as the file is saved. A file with an error is not applied: Dusk Commander keeps
# the last valid settings and shows the error.
schema_version = 1

[general]
# Reopen the last tabs at launch.
restore_session = true
# Where the panes start when there is no session to restore. "~" is your home folder.
start_left = "~"
start_right = "~"
# Show hidden files in every tab (Cmd+Shift+. toggles them until this changes).
show_hidden = false
# "system" follows macOS; or "light" / "dark".
appearance = "system"
# Theme names: built-in "Dusk Light" / "Dusk Dark", or the `name` of a file in themes/.
light_theme = "Dusk Light"
dark_theme = "Dusk Dark"
# The Dock icon: "obsidian-columns", "obsidian-pills", "obsidian-hairline", "columns",
# "columns-pills", "columns-hairline", "dusk-split", "day-night", "horizon-sun",
# "sunset-bands" or "split-d".
app_icon = "obsidian-columns"
# Its version: "auto" (matches the appearance), "light" or "dark".
app_icon_style = "auto"

[panes]
# Sorting of new tabs: "name", "size" or "modified".
sort = "name"
sort_ascending = true
# "relative" (Today at 14:32) or "iso" (2026-12-07 14:32).
date_format = "relative"
# "compact", "regular" or "large".
row_height = "regular"
# Columns after Name, in order: "size", "modified", "created", "permissions".
columns = ["size", "modified"]
# Search results open the Detail tab in the other pane by themselves.
auto_detail = true
# New tabs show folder sizes (Cmd+K S turns them on or off per tab).
folder_sizes = false
# What a file's preview opens on: "content" or "info" (attributes). Folders always show info.
preview_shows = "content"

[file_operations]
# Copy what symlinks point to instead of the links themselves.
follow_symlinks = false
# Ask before F5 / F6 start. Paste never asks, as in Finder.
confirm_transfers = true
# On APFS, copies are clones: instant and sharing space until changed. Only when all the
# metadata below is kept, since a clone carries all of it.
clone_files = true
# What a copy keeps besides the modification time (always kept). Between different file
# systems (e.g. to a server) only the time and permissions carry over.
preserve_permissions = true
preserve_xattrs = true
preserve_acls = true
preserve_tags = true
# Write each file under a hidden temporary name and rename it into place when complete.
atomic_writes = false
# Read every copied file back and compare its blake3 hash with the source (reads it twice).
verify_copies = false
# Compare Folders: modification times this many seconds apart count as equal
# (FAT keeps 2-second times, SFTP whole seconds).
compare_mtime_tolerance = 2

[keymap]
# "default-macos", "commander-fn" or "vim-modal". Your own bindings go in keymap.toml.
profile = "default-macos"
# Typing in a file pane filters it. vim-modal always uses "/" instead.
type_to_filter = true

[archives]
# Compressed tarballs (.tar.gz, .tar.zst) are read in full once to list them. Above this
# size (MB) Dusk Commander shows a warning while it reads.
index_warning_mb = 512
# Space for copies of archives found inside other archives (MB), in ~/Library/Caches/Dusk Commander.
scratch_cache_mb = 2048

[search]
# Content search (Cmd+Shift+F) skips what .gitignore, .ignore and Git's global excludes leave out.
respect_ignore_files = true
# Files larger than this (MB) are skipped.
max_file_size_mb = 50

[ai]
# The model budget the token estimate is measured against (128000, 200000, 1000000, ...).
budget_tokens = 200000
# The estimate turns amber at this share of the budget (percent), red past the budget.
warn_percent = 80
# Files larger than this (MB) are estimated from their size instead of being read.
file_cap_mb = 5
# After this much (MB) has been read, the rest of a selection is estimated from size.
total_cap_mb = 50
# Budgets offered in Copy as LLM Context (Cmd+Shift+C): "128k", "200k", "1M" or plain numbers.
budget_presets = ["128k", "200k", "1M"]
# Copy as LLM Context wraps files as "xml" (<file path="...">) or "markdown" (fenced blocks).
format = "xml"
# Start a pack with a tree of the included files.
tree_header = true
# Leave out minified files, source maps and files marked @generated / DO NOT EDIT.
skip_generated = true
# Scan packed text for keys, tokens and private keys, and offer to redact them before copying.
# Secret files (.env, keys, credentials) are left out by default either way.
secret_guard = true

[terminal]
# Cmd+K T opens this in the active pane's folder: "terminal", "iterm2", "ghostty", "wezterm",
# "alacritty" or "kitty".
app = "terminal"
# The drawer terminal (Ctrl+`): its shell (empty: your login shell), text size and scrollback.
shell = ""
font_size = 12
scrollback = 10000
# Keep the terminal and the active pane in the same folder: the pane follows the shell's cd,
# and the shell follows the pane only while it waits at a prompt with nothing typed.
follow_pane = true
# zsh: report prompts and the folder (OSC 133 / OSC 7) by loading a small file before your own
# .zshenv. Other shells are followed by asking the system for their folder.
shell_integration = true

[ssh]
# The ssh that sftp:// locations connect with. Dusk Commander passes it no options that change your
# ~/.ssh/config: host keys, agents, ProxyJump and ControlMaster work as in Terminal.
program = "/usr/bin/ssh"

# Mark a host as dangerous (e.g. production) with its name as written in sftp://<host>/…:
# its panes get a red header, and deleting, moving or copying onto it asks you to type the
# host name first.
#
# [ssh.hosts.prod]
# danger = true

[docker]
# The engine the Docker view (Cmd+K D) opens on: a Docker context name such as "orbstack" or
# "colima". Empty: the Docker CLI's current context.
engine = ""
# Log lines loaded before new ones are followed.
log_lines = 1000
# Mark production engines: a red header, and removing containers or files in them asks for
# the context name to be typed.
# [docker.contexts.prod]
# danger = true

[git]
# Git is read-only: Dusk Commander never stages, commits, fetches or switches branches.
# The branch (with ahead/behind) in the path bar, a letter on changed files and a dot on
# folders with changes inside.
status = true
# Repositories with more tracked files than this show only the branch.
status_limit = 200000
# Mark files and folders Git ignores with "!".
show_ignored = false
# "Git: Open in Git App" runs this; "{repo}" is the repository folder. Empty: the first
# installed of Fork, Tower, Sublime Merge, GitHub Desktop, GitKraken, Sourcetree.
# app = ["open", "-a", "Fork", "{repo}"]
app = []

[projects]
# The project badge in the path bar: the package manager and pinned toolchain versions
# (e.g. "pnpm 9.12 · node 22.11 (mise)"), read from files. Click it for the Scripts view
# (Cmd+K P). Package-manager commands never run on navigation.
badge = true

[advanced]
# "error", "warn", "info" or "debug". Applies at the next launch.
log_level = "info"

# Custom commands appear in the Command Palette as "Run: <name>". `argv` is a list of
# arguments; placeholders become whole arguments and are never parsed by a shell:
#   {dir}             the active pane's folder
#   {target_dir}      the other pane's folder
#   {selected_files}  the selected items (one argument each), or the item under the cursor
#   {file}            the item under the cursor;  {name}  its file name
# Commands run in {dir} with no input. For pipelines set `shell = true` and write `run`;
# every value is then single-quoted for you.
#
# [[commands]]
# name = "Open in VS Code"
# argv = ["code", "{selected_files}"]
#
# [[commands]]
# name = "Count lines"
# shell = true
# run = "wc -l {selected_files} | sort -n | tail -20"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_is_the_default_config_with_every_key() {
        let (config, problems) = parse_config(TEMPLATE, Path::new("config.toml")).unwrap();
        assert_eq!(config, Config::default());
        assert!(problems.is_empty(), "{problems:?}");
        let table: toml::Table = toml::from_str(TEMPLATE).unwrap();
        let mut keys = Vec::new();
        for (section, v) in &table {
            if let Some(t) = v.as_table() {
                keys.extend(t.keys().map(|k| format!("{section}.{k}")));
            }
        }
        keys.sort();
        // `[[commands]]` is documented as commented examples: an empty `commands = []` would
        // clash with the tables people add below it.
        assert!(TEMPLATE.contains("# [[commands]]"));
        let mut expected: Vec<String> = all_keys().into_iter().filter(|k| k != "commands").collect();
        expected.sort();
        assert_eq!(keys, expected);
    }

    #[test]
    fn custom_commands_parse() {
        let text = format!(
            "{TEMPLATE}\n[[commands]]\nname = \"Open in VS Code\"\nargv = [\"code\", \"{{selected_files}}\"]\n\n[[commands]]\nname = \"Count\"\nshell = true\nrun = \"wc -l {{selected_files}}\"\n"
        );
        let (config, problems) = parse_config(&text, Path::new("config.toml")).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(config.commands.len(), 2);
        assert_eq!(config.commands[0].argv, ["code", "{selected_files}"]);
        assert!(config.commands[1].shell);
        let text = format!("{TEMPLATE}\n[ssh.hosts.prod]\ndanger = true\n");
        let (config, problems) = parse_config(&text, Path::new("config.toml")).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert!(config.ssh.is_danger("prod"));
        assert!(!config.ssh.is_danger("staging"));
        let text = format!("{TEMPLATE}\n[docker.contexts.prod]\ndanger = true\n");
        let (config, problems) = parse_config(&text, Path::new("config.toml")).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert!(config.docker.is_danger("prod") && !config.docker.is_danger("orbstack"));
    }

    #[test]
    fn errors_carry_the_line() {
        let text = "schema_version = 1\n[general]\nshow_hidden = \"yes\"\n";
        let problem = parse_config(text, Path::new("config.toml")).unwrap_err();
        assert_eq!(problem.line, Some(3), "{problem:?}");
        let problem = parse_config("schema_version = 1\n[general\n", Path::new("config.toml")).unwrap_err();
        assert_eq!(problem.line, Some(2), "{problem:?}");
    }

    #[test]
    fn unknown_keys_and_versions() {
        let (_, problems) = parse_config("schema_version = 1\n[general]\nfoo = 1\n", Path::new("c")).unwrap();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].message.contains("general.foo"), "{problems:?}");
        assert!(parse_config("schema_version = 99\n", Path::new("c")).is_err());
        assert!(parse_config("schema_version = 0\n", Path::new("c")).is_err());
        let (_, problems) = parse_config("[general]\n", Path::new("c")).unwrap();
        assert_eq!(problems[0].severity, Severity::Warning);
    }
}
