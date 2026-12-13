//! The `config.toml` schema (SPEC §2.10). Every key here must have a row in the Settings window;
//! `dusk_ui`'s settings-coverage test compares [`all_keys`] with the rows it shows.

use serde::{Deserialize, Serialize};

/// The `schema_version` this build writes and reads without migration.
pub const SCHEMA_VERSION: i64 = 1;

/// A setting with a fixed set of values, shown as a menu or segmented control.
pub trait Choice: Copy + PartialEq + 'static {
    /// `(value in config.toml, label in the Settings window)`.
    const OPTIONS: &'static [(Self, &'static str, &'static str)];

    fn as_str(self) -> &'static str {
        Self::OPTIONS.iter().find(|(v, _, _)| *v == self).map(|(_, s, _)| *s).unwrap_or_default()
    }

    fn label(self) -> &'static str {
        Self::OPTIONS.iter().find(|(v, _, _)| *v == self).map(|(_, _, l)| *l).unwrap_or_default()
    }
}

macro_rules! choice {
    ($(#[$m:meta])* $name:ident { $($variant:ident = $value:literal, $label:literal;)* } default $default:ident) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name {
            $(
                #[serde(rename = $value)]
                $variant,
            )*
        }
        impl Default for $name {
            fn default() -> Self {
                Self::$default
            }
        }
        impl Choice for $name {
            const OPTIONS: &'static [(Self, &'static str, &'static str)] = &[$((Self::$variant, $value, $label),)*];
        }
    };
}

choice!(
    /// Light, dark, or following macOS.
    Appearance { System = "system", "Match macOS"; Light = "light", "Light"; Dark = "dark", "Dark"; } default System
);
choice!(
    /// The Dock icon (SPEC §2.10); each has a light and a dark version.
    AppIcon {
        ObsidianColumns = "obsidian-columns", "Obsidian";
        ObsidianPills = "obsidian-pills", "Obsidian with Pills";
        ObsidianHairline = "obsidian-hairline", "Obsidian with Hairline";
        Columns = "columns", "Columns";
        ColumnsPills = "columns-pills", "Columns with Pills";
        ColumnsHairline = "columns-hairline", "Columns with Hairline";
        DuskSplit = "dusk-split", "Dusk Split";
        DayNight = "day-night", "Day & Night";
        HorizonSun = "horizon-sun", "Horizon Sun";
        SunsetBands = "sunset-bands", "Sunset Bands";
        SplitD = "split-d", "Split D";
    } default ObsidianColumns
);
choice!(
    /// Which version of the app icon: the one matching the appearance, or always one.
    IconStyle { Auto = "auto", "Match Appearance"; Light = "light", "Light"; Dark = "dark", "Dark"; } default Auto
);
choice!(
    /// What a file's preview opens on: its content, or its attributes (folders always show
    /// attributes). The preview's Content / Info switch changes it for the open preview.
    PreviewShows { Content = "content", "Content"; Info = "info", "Info"; } default Content
);
choice!(
    SortColumn { Name = "name", "Name"; Size = "size", "Size"; Modified = "modified", "Date Modified"; } default Name
);
choice!(
    /// "Today at 14:32" or "2026-12-07 14:32".
    DateFormat { Relative = "relative", "Relative"; Iso = "iso", "ISO 8601"; } default Relative
);
choice!(
    /// A column of the file table after Name, which is always shown first (SPEC §2.1).
    Column {
        Size = "size", "Size";
        Modified = "modified", "Date Modified";
        Created = "created", "Date Created";
        Permissions = "permissions", "Permissions";
        Tags = "tags", "Tags";
        Git = "git", "Git Status";
    } default Size
);
choice!(
    /// How Copy as LLM Context wraps files (SPEC §2.6).
    ContextFormat { Xml = "xml", "XML"; Markdown = "markdown", "Markdown"; } default Xml
);
choice!(
    /// The external terminal for `Cmd+K T` (SPEC §2.6).
    TerminalApp {
        Terminal = "terminal", "Terminal";
        ITerm2 = "iterm2", "iTerm2";
        Ghostty = "ghostty", "Ghostty";
        WezTerm = "wezterm", "WezTerm";
        Alacritty = "alacritty", "Alacritty";
        Kitty = "kitty", "kitty";
    } default Terminal
);
choice!(
    RowHeight { Compact = "compact", "Compact"; Regular = "regular", "Regular"; Large = "large", "Large"; } default Regular
);
choice!(
    /// Built-in keymap profiles (SPEC §2.7).
    KeymapProfile {
        DefaultMacos = "default-macos", "macOS";
        CommanderFn = "commander-fn", "Commander (F-keys)";
        VimModal = "vim-modal", "Vim";
    } default DefaultMacos
);
choice!(
    LogLevel { Error = "error", "Errors"; Warn = "warn", "Warnings"; Info = "info", "Info"; Debug = "debug", "Debug"; } default Info
);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub schema_version: i64,
    pub general: General,
    pub panes: Panes,
    pub file_operations: FileOperations,
    pub keymap: Keymap,
    pub archives: Archives,
    pub search: Search,
    pub ai: Ai,
    pub terminal: Terminal,
    pub ssh: Ssh,
    pub docker: Docker,
    pub git: Git,
    pub projects: Projects,
    pub advanced: Advanced,
    /// `[[commands]]`: custom commands, in the palette as "Run: <name>".
    pub commands: Vec<CustomCommand>,
}

impl Config {
    /// Whether a Docker engine is marked dangerous: its own `[docker.contexts.<name>]` entry,
    /// or, for the engine on a server opened over SFTP (named after the host), the host's
    /// `[ssh.hosts.<host>]` entry.
    pub fn is_danger_engine(&self, engine: &str) -> bool {
        self.docker.is_danger(engine) || self.ssh.is_danger(engine)
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            general: General::default(),
            panes: Panes::default(),
            file_operations: FileOperations::default(),
            keymap: Keymap::default(),
            archives: Archives::default(),
            search: Search::default(),
            ai: Ai::default(),
            terminal: Terminal::default(),
            ssh: Ssh::default(),
            docker: Docker::default(),
            git: Git::default(),
            projects: Projects::default(),
            advanced: Advanced::default(),
            commands: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    /// Reopen the last tabs at launch.
    pub restore_session: bool,
    /// Where the panes start when there is no session to restore. `~` is the home folder.
    pub start_left: String,
    pub start_right: String,
    /// Show hidden files in new tabs.
    pub show_hidden: bool,
    pub appearance: Appearance,
    pub light_theme: String,
    pub dark_theme: String,
    /// The Dock icon while Dusk Commander runs.
    pub app_icon: AppIcon,
    pub app_icon_style: IconStyle,
}

impl Default for General {
    fn default() -> Self {
        Self {
            restore_session: true,
            start_left: "~".into(),
            start_right: "~".into(),
            show_hidden: false,
            appearance: Appearance::System,
            light_theme: crate::theme::BUILTIN_LIGHT.into(),
            dark_theme: crate::theme::BUILTIN_DARK.into(),
            app_icon: AppIcon::default(),
            app_icon_style: IconStyle::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Panes {
    pub sort: SortColumn,
    pub sort_ascending: bool,
    pub date_format: DateFormat,
    pub row_height: RowHeight,
    /// Columns after Name, in order.
    pub columns: Vec<Column>,
    /// Search results open the Detail tab in the other pane by themselves.
    pub auto_detail: bool,
    /// New tabs measure folder sizes (`Cmd+K S` toggles per tab).
    pub folder_sizes: bool,
    pub preview_shows: PreviewShows,
}

impl Default for Panes {
    fn default() -> Self {
        Self {
            sort: SortColumn::Name,
            sort_ascending: true,
            date_format: DateFormat::Relative,
            row_height: RowHeight::Regular,
            columns: vec![Column::Size, Column::Modified],
            auto_detail: true,
            folder_sizes: false,
            preview_shows: PreviewShows::Content,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileOperations {
    /// Copy what symlinks point to instead of the links (default of the copy dialog checkbox).
    pub follow_symlinks: bool,
    /// Ask before `F5` / `F6` start. Paste never asks, as in Finder.
    pub confirm_transfers: bool,
    /// Clone files on APFS (copy-on-write) when every kind of metadata is kept.
    pub clone_files: bool,
    pub preserve_permissions: bool,
    pub preserve_xattrs: bool,
    pub preserve_acls: bool,
    pub preserve_tags: bool,
    /// Write under a hidden temporary name, then rename into place.
    pub atomic_writes: bool,
    /// Compare blake3 hashes of each copied file with its source.
    pub verify_copies: bool,
    /// Directory Compare: modification times this many seconds apart count as equal.
    pub compare_mtime_tolerance: i64,
}

impl Default for FileOperations {
    fn default() -> Self {
        Self {
            follow_symlinks: false,
            confirm_transfers: true,
            clone_files: true,
            preserve_permissions: true,
            preserve_xattrs: true,
            preserve_acls: true,
            preserve_tags: true,
            atomic_writes: false,
            verify_copies: false,
            compare_mtime_tolerance: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keymap {
    pub profile: KeymapProfile,
    /// Typing in a file pane opens Quick Select (`default-macos` and `commander-fn` only).
    pub type_to_filter: bool,
}

impl Default for Keymap {
    fn default() -> Self {
        Self { profile: KeymapProfile::DefaultMacos, type_to_filter: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Archives {
    /// Compressed tarballs larger than this (MB) show a warning while they are indexed.
    pub index_warning_mb: i64,
    /// Space for copies of archives nested in other archives (MB).
    pub scratch_cache_mb: i64,
}

impl Default for Archives {
    fn default() -> Self {
        Self { index_warning_mb: 512, scratch_cache_mb: 2048 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Search {
    /// Skip what `.gitignore`, `.ignore` and global Git excludes leave out.
    pub respect_ignore_files: bool,
    /// Skip files larger than this (MB).
    pub max_file_size_mb: i64,
}

impl Default for Search {
    fn default() -> Self {
        Self { respect_ignore_files: true, max_file_size_mb: 50 }
    }
}

/// AI & Context (SPEC §2.6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ai {
    /// The model budget the token estimate is measured against.
    pub budget_tokens: i64,
    /// The estimate turns amber at this share of the budget, red past it.
    pub warn_percent: i64,
    /// Files larger than this (MB) are estimated from their size.
    pub file_cap_mb: i64,
    /// After this much (MB) has been read, the rest is estimated from size.
    pub total_cap_mb: i64,
    /// Budgets offered in Copy as LLM Context: `"128k"`, `"200k"`, `"1M"`, or plain numbers.
    pub budget_presets: Vec<String>,
    /// Copy as LLM Context: XML or Markdown.
    pub format: ContextFormat,
    /// Start a pack with a tree of the included files.
    pub tree_header: bool,
    /// Leave out minified, source map and `@generated` files.
    pub skip_generated: bool,
    /// Scan packed text for keys and tokens and offer redaction.
    pub secret_guard: bool,
}

/// `"128k"` → 128000, `"1M"` → 1000000, `"64000"` → 64000.
pub fn parse_tokens(s: &str) -> Option<u64> {
    let s = s.trim();
    let (num, mult) = match s.char_indices().last()? {
        (i, 'k' | 'K') => (&s[..i], 1_000.0),
        (i, 'm' | 'M') => (&s[..i], 1_000_000.0),
        _ => (s, 1.0),
    };
    let n: f64 = num.trim().parse().ok()?;
    (n > 0.0 && n.is_finite()).then(|| (n * mult).round() as u64)
}

impl Default for Ai {
    fn default() -> Self {
        Self {
            budget_tokens: 200_000,
            warn_percent: 80,
            file_cap_mb: 5,
            total_cap_mb: 50,
            budget_presets: vec!["128k".into(), "200k".into(), "1M".into()],
            format: ContextFormat::Xml,
            tree_header: true,
            skip_generated: true,
            secret_guard: true,
        }
    }
}

/// Terminal & Agents (SPEC §2.6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Terminal {
    pub app: TerminalApp,
    /// The drawer terminal's shell. Empty: your login shell (`$SHELL`).
    pub shell: String,
    pub font_size: i64,
    /// Lines kept above the screen.
    pub scrollback: i64,
    /// Keep the terminal and the active file pane in the same folder: the pane follows the
    /// shell's `cd`, and the shell follows the pane while it waits at a prompt.
    pub follow_pane: bool,
    /// Load Dusk Commander's zsh integration (prompt and folder reports) before your own files.
    pub shell_integration: bool,
}

impl Default for Terminal {
    fn default() -> Self {
        Self {
            app: TerminalApp::default(),
            shell: String::new(),
            font_size: 12,
            scrollback: 10_000,
            follow_pane: true,
            shell_integration: true,
        }
    }
}

/// Docker (SPEC §2.5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Docker {
    /// The engine the Docker view opens on: a Docker context or engine name. Empty: the
    /// Docker CLI's current context.
    pub engine: String,
    /// Log lines loaded before following new ones.
    pub log_lines: i64,
    /// `[docker.contexts.<name>]`: per-engine settings, keyed by the Docker context name.
    pub contexts: std::collections::BTreeMap<String, SshHost>,
}

impl Default for Docker {
    fn default() -> Self {
        Self { engine: String::new(), log_lines: 1000, contexts: Default::default() }
    }
}

impl Docker {
    /// Whether the engine is marked `danger = true` (production and the like).
    pub fn is_danger(&self, engine: &str) -> bool {
        self.contexts.get(engine).is_some_and(|c| c.danger)
    }
}

/// Projects & packages (SPEC §2.11, M13). Detection reads files only; package changes are
/// never run by Dusk Commander.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Projects {
    /// The project badge in the path bar: package manager and pinned toolchain versions.
    pub badge: bool,
}

impl Default for Projects {
    fn default() -> Self {
        Self { badge: true }
    }
}

/// Git (SPEC §2.4, M10). Git is read-only: nothing here can make Dusk Commander change a
/// repository.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Git {
    /// Branch badge, status letters and folder dots in local folders inside a repository.
    pub status: bool,
    /// No status scan when the index has more files than this; the branch still shows.
    pub status_limit: i64,
    /// Mark ignored files and folders with `!`.
    pub show_ignored: bool,
    /// "Git: Open in Git App": an argv template, `{repo}` is the repository folder. Empty: the
    /// first installed of Fork, Tower, Sublime Merge, GitHub Desktop, GitKraken, Sourcetree.
    pub app: Vec<String>,
}

impl Default for Git {
    fn default() -> Self {
        Self { status: true, status_limit: 200_000, show_ignored: false, app: Vec::new() }
    }
}

/// Connections (SPEC §2.3, §2.9): how `sftp://` locations reach their hosts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ssh {
    /// The `ssh` binary. Dusk Commander passes it no options that change `~/.ssh/config`.
    pub program: String,
    /// `[ssh.hosts.<alias>]`: per-host settings, keyed by the host as written in the URI.
    pub hosts: std::collections::BTreeMap<String, SshHost>,
}

impl Default for Ssh {
    fn default() -> Self {
        Self { program: "/usr/bin/ssh".into(), hosts: Default::default() }
    }
}

impl Ssh {
    /// Whether `host` is marked `danger = true` (SPEC §2.9).
    pub fn is_danger(&self, host: &str) -> bool {
        self.hosts.get(host).is_some_and(|h| h.danger)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshHost {
    /// Production and the like: a red pane header, and destructive actions ask for the host
    /// name to be typed.
    pub danger: bool,
}

/// A custom command: an argv template, or with `shell = true` a `run` line for `/bin/sh -c`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomCommand {
    pub name: String,
    /// `["code", "{selected_files}"]`: each element is one argument (or one per selected item).
    pub argv: Vec<String>,
    /// Run `run` with `/bin/sh -c`; every substituted value is shell-quoted.
    pub shell: bool,
    pub run: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Advanced {
    pub log_level: LogLevel,
}

impl Default for Advanced {
    fn default() -> Self {
        Self { log_level: LogLevel::Info }
    }
}

/// Every key of the schema in dotted form (`general.restore_session`), `schema_version` excluded.
/// The default of a dotted key, as it is written in `config.toml` (`true`, `"~"`, `[]`).
pub fn default_value(key: &str) -> Option<String> {
    let mut value = toml::Value::try_from(Config::default()).ok()?;
    for part in key.split('.') {
        value = value.as_table()?.get(part)?.clone();
    }
    Some(value.to_string())
}

pub fn all_keys() -> Vec<String> {
    let value = toml::Value::try_from(Config::default()).expect("the default config serializes");
    let mut out = Vec::new();
    flatten("", &value, &mut out);
    out.retain(|k| k != "schema_version");
    out
}

fn flatten(prefix: &str, value: &toml::Value, out: &mut Vec<String>) {
    match value {
        toml::Value::Table(t) => {
            for (k, v) in t {
                let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                flatten(&key, v, out);
            }
        }
        _ => out.push(prefix.to_string()),
    }
}

/// The current value of a dotted key, for the Settings window.
pub fn get(config: &Config, key: &str) -> Option<crate::Value> {
    let mut value = toml::Value::try_from(config).ok()?;
    for part in key.split('.') {
        value = value.as_table_mut()?.remove(part)?;
    }
    match value {
        toml::Value::Boolean(b) => Some(crate::Value::Bool(b)),
        toml::Value::Integer(i) => Some(crate::Value::Int(i)),
        toml::Value::String(s) => Some(crate::Value::Str(s)),
        toml::Value::Array(items) => {
            Some(crate::Value::List(items.into_iter().filter_map(|v| v.as_str().map(String::from)).collect()))
        }
        _ => None,
    }
}

/// `(value, label)` pairs of a [`Choice`], for menus.
pub fn options<C: Choice>() -> Vec<(&'static str, &'static str)> {
    C::OPTIONS.iter().map(|(_, v, l)| (*v, *l)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_counts() {
        assert_eq!(parse_tokens("128k"), Some(128_000));
        assert_eq!(parse_tokens(" 1M "), Some(1_000_000));
        assert_eq!(parse_tokens("1.5m"), Some(1_500_000));
        assert_eq!(parse_tokens("64000"), Some(64_000));
        assert_eq!(parse_tokens("lots"), None);
        assert_eq!(parse_tokens("0"), None);
    }

    #[test]
    fn get_reads_dotted_keys() {
        let c = Config::default();
        assert_eq!(get(&c, "general.restore_session"), Some(crate::Value::Bool(true)));
        assert_eq!(get(&c, "keymap.profile"), Some(crate::Value::Str("default-macos".into())));
        assert_eq!(get(&c, "nope.x"), None);
    }

    #[test]
    fn a_dangerous_ssh_host_makes_its_docker_engine_dangerous() {
        let mut c = Config::default();
        c.ssh.hosts.insert("deploy@prod".into(), SshHost { danger: true });
        assert!(c.is_danger_engine("deploy@prod"));
        assert!(!c.is_danger_engine("orbstack"));
    }
}
