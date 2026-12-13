//! The Settings window (`Cmd+,`, SPEC §2.10): a visual editor for `config.toml`. Every change
//! is written to the file at once through `toml_edit`, keeping the user's comments; edits made
//! to the file by hand show up here through hot reload. Safety invariants appear as locked rows.

use std::collections::HashMap;
use std::time::Duration;

use dusk_config::{
    AppIcon, Appearance, Choice, Column, ContextFormat, DateFormat, IconStyle, KeymapProfile, LogLevel, PreviewShows,
    RowHeight, Severity, SortColumn, TerminalApp, ThemeAppearance, Value, options,
};
use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight, Global, SharedString, Subscription, Task,
    TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions, div, point, prelude::*, px, size,
};

use crate::actions::*;
use crate::config::{self, AppConfig};
use crate::folder_picker;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{MONO_FONT, Theme, UI_FONT};

pub enum Control {
    Switch,
    Choice(Vec<(&'static str, &'static str)>),
    /// A folder: a path field plus "Choose…" for the macOS folder picker.
    Folder,
    /// A whole number, with its unit shown after the field.
    Number(&'static str),
    /// A comma-separated list; each item must pass the check.
    List(fn(&str) -> bool),
    /// `[[commands]]`: a read-only list; they are edited in `config.toml`.
    Commands,
    /// The table's columns after Name: which are shown, and in what order.
    Columns,
    /// A theme name for light (`false`) or dark (`true`) appearance.
    Theme(bool),
    /// A plain text value, e.g. a program path.
    Text,
    /// `[ssh.hosts.*]` marked `danger = true`: a read-only list, edited in `config.toml`.
    DangerHosts,
    /// `[docker.contexts.*]` marked `danger = true`, like [`Control::DangerHosts`].
    DangerContexts,
    /// The app icon: a grid of the icons with their names.
    AppIcon,
    /// A safety invariant: shown, never editable.
    Locked,
}

pub struct Row {
    /// The `config.toml` key; empty for locked rows.
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub control: Control,
}

pub struct Section {
    pub name: &'static str,
    pub rows: Vec<Row>,
}

fn row(key: &'static str, label: &'static str, description: &'static str, control: Control) -> Row {
    Row { key, label, description, control }
}

fn locked(label: &'static str, description: &'static str) -> Row {
    Row { key: "", label, description, control: Control::Locked }
}

/// The sections and rows for M1–M3 features. Later milestones add their sections here.
pub fn sections() -> Vec<Section> {
    vec![
        Section {
            name: "General",
            rows: vec![
                row(
                    "general.restore_session",
                    "Restore tabs at launch",
                    "Reopen the tabs and folders from last time.",
                    Control::Switch,
                ),
                row(
                    "general.start_left",
                    "Left pane starts at",
                    "Used when there is no session to restore. ~ is your home folder.",
                    Control::Folder,
                ),
                row(
                    "general.start_right",
                    "Right pane starts at",
                    "Used when there is no session to restore.",
                    Control::Folder,
                ),
                row(
                    "general.show_hidden",
                    "Show hidden files",
                    "Applies to every tab. ⇧⌘. toggles them until the next change here.",
                    Control::Switch,
                ),
                row(
                    "general.appearance",
                    "Appearance",
                    "Follow macOS, or always light or dark.",
                    Control::Choice(options::<Appearance>()),
                ),
                row(
                    "general.light_theme",
                    "Light theme",
                    "Built-in, or a file in the themes folder.",
                    Control::Theme(false),
                ),
                row(
                    "general.dark_theme",
                    "Dark theme",
                    "Built-in, or a file in the themes folder.",
                    Control::Theme(true),
                ),
                row(
                    "general.app_icon",
                    "App icon",
                    "Shown in the Dock while Dusk Commander runs. Finder and a closed app keep the bundle's icon (Obsidian).",
                    Control::AppIcon,
                ),
                row(
                    "general.app_icon_style",
                    "Icon version",
                    "Light or dark version of the icon, or the one matching the appearance.",
                    Control::Choice(options::<IconStyle>()),
                ),
            ],
        },
        Section {
            name: "Panes & Columns",
            rows: vec![
                row(
                    "panes.sort",
                    "Sort by",
                    "How new tabs are sorted. Click a column header to change one tab.",
                    Control::Choice(options::<SortColumn>()),
                ),
                row("panes.sort_ascending", "Ascending", "A to Z, smallest first, oldest first.", Control::Switch),
                row(
                    "panes.date_format",
                    "Dates",
                    "“Today at 14:32”, or 2026-12-07 14:32.",
                    Control::Choice(options::<DateFormat>()),
                ),
                row(
                    "panes.row_height",
                    "Row height",
                    "Height of rows in file lists.",
                    Control::Choice(options::<RowHeight>()),
                ),
                row("panes.columns", "Columns", "Shown after Name, top to bottom = left to right.", Control::Columns),
                row(
                    "panes.auto_detail",
                    "Preview search results",
                    "Find in Files opens the Detail tab in the other pane, following the selected result.",
                    Control::Switch,
                ),
                row(
                    "panes.preview_shows",
                    "Preview opens on",
                    "What a file's preview shows first: its content or its info. The preview's Content / Info switch (or I) flips it.",
                    Control::Choice(options::<PreviewShows>()),
                ),
                row(
                    "panes.folder_sizes",
                    "Folder sizes",
                    "New tabs measure every folder's total size, with bars. ⌘K S turns it on or off for a tab.",
                    Control::Switch,
                ),
            ],
        },
        Section {
            name: "File Operations",
            rows: vec![
                row(
                    "file_operations.follow_symlinks",
                    "Copy what symlinks point to",
                    "Default of the checkbox in the Copy dialog. Off copies the links themselves.",
                    Control::Switch,
                ),
                row(
                    "file_operations.confirm_transfers",
                    "Ask before copying or moving",
                    "F5 and F6 show a dialog first. Paste never asks, as in Finder.",
                    Control::Switch,
                ),
                row(
                    "file_operations.clone_files",
                    "Clone files on APFS",
                    "Copies on the same APFS volume are instant and share space until changed. Used only when all metadata below is kept.",
                    Control::Switch,
                ),
                row(
                    "file_operations.preserve_permissions",
                    "Keep permissions",
                    "Off: copies get standard permissions (rw-r--r--).",
                    Control::Switch,
                ),
                row(
                    "file_operations.preserve_xattrs",
                    "Keep extended attributes",
                    "Quarantine flags, download origins and other attributes. Local copies only.",
                    Control::Switch,
                ),
                row(
                    "file_operations.preserve_acls",
                    "Keep access control lists",
                    "Local copies only.",
                    Control::Switch,
                ),
                row(
                    "file_operations.preserve_tags",
                    "Keep Finder tags",
                    "Independent of the extended attributes switch. Local copies only.",
                    Control::Switch,
                ),
                row(
                    "file_operations.atomic_writes",
                    "Write files atomically",
                    "Each file is written under a hidden name and renamed into place when complete.",
                    Control::Switch,
                ),
                row(
                    "file_operations.verify_copies",
                    "Verify copies",
                    "Read each copy back and compare its blake3 hash with the source. Takes about twice as long.",
                    Control::Switch,
                ),
                row(
                    "file_operations.compare_mtime_tolerance",
                    "Compare Folders time tolerance",
                    "Modification times this many seconds apart count as equal (FAT keeps 2-second times, SFTP whole seconds).",
                    Control::Number("s"),
                ),
                locked(
                    "Replaced items go to the Trash",
                    "When a copy replaces an item, the old one is moved to the Trash, not deleted.",
                ),
                locked("Permanent delete always asks", "Delete Immediately shows a confirmation every time."),
                locked(
                    "iCloud files are never downloaded on their own",
                    "Listing or previewing a folder never downloads files that are only in iCloud.",
                ),
            ],
        },
        Section {
            name: "Keyboard",
            rows: vec![
                row(
                    "keymap.profile",
                    "Keyboard profile",
                    "Built-in shortcuts. Your own bindings go in keymap.toml.",
                    Control::Choice(options::<KeymapProfile>()),
                ),
                row(
                    "keymap.type_to_filter",
                    "Type to filter",
                    "Typing in a file pane filters it. Vim always uses /.",
                    Control::Switch,
                ),
            ],
        },
        Section {
            name: "Archives",
            rows: vec![
                row(
                    "archives.index_warning_mb",
                    "Warn above",
                    "Compressed tarballs are read in full once to list them. Larger ones show a warning while Dusk Commander reads.",
                    Control::Number("MB"),
                ),
                row(
                    "archives.scratch_cache_mb",
                    "Cache for nested archives",
                    "Archives inside archives are copied to ~/Library/Caches/Dusk Commander first, up to this much.",
                    Control::Number("MB"),
                ),
                locked(
                    "Unsafe archives are never opened",
                    "Archives with entries that would land outside their folder (../, symlinks out) are refused.",
                ),
                locked("Archives open read-only", "Dusk Commander never changes an archive. Copy items out with F5."),
            ],
        },
        Section {
            name: "Search",
            rows: vec![
                row(
                    "search.respect_ignore_files",
                    "Skip ignored files",
                    "Content search leaves out what .gitignore, .ignore and Git's global excludes ignore.",
                    Control::Switch,
                ),
                row(
                    "search.max_file_size_mb",
                    "Skip files larger than",
                    "Very large files are left out of content search.",
                    Control::Number("MB"),
                ),
            ],
        },
        Section {
            name: "AI & Context",
            rows: vec![
                row(
                    "ai.budget_tokens",
                    "Model budget",
                    "Selections show an estimate (~5.1k tokens) measured against this context size.",
                    Control::Number("tokens"),
                ),
                row(
                    "ai.warn_percent",
                    "Warn at",
                    "The estimate turns amber at this share of the budget, red past it.",
                    Control::Number("%"),
                ),
                row(
                    "ai.budget_presets",
                    "Budget presets",
                    "Offered in Copy as LLM Context, comma-separated: 128k, 200k, 1M.",
                    Control::List(|s| dusk_config::parse_tokens(s).is_some()),
                ),
                row(
                    "ai.format",
                    "Context format",
                    "Copy as LLM Context wraps files in <file path=\"…\"> tags or Markdown code blocks.",
                    Control::Choice(options::<ContextFormat>()),
                ),
                row(
                    "ai.tree_header",
                    "Tree header",
                    "Start a pack with a tree of the included files.",
                    Control::Switch,
                ),
                row(
                    "ai.skip_generated",
                    "Skip generated files",
                    "Minified files, source maps and files marked @generated or DO NOT EDIT.",
                    Control::Switch,
                ),
                row(
                    "ai.secret_guard",
                    "Secret guard",
                    "Scan packed text for keys, tokens and private keys, and offer to redact them.",
                    Control::Switch,
                ),
                locked(
                    "Secret files are left out",
                    ".env files, keys and credentials stay out of every pack unless you include one, once, after a confirmation.",
                ),
                row(
                    "ai.file_cap_mb",
                    "Read files up to",
                    "Larger files are estimated from their size (about 4 bytes per token).",
                    Control::Number("MB"),
                ),
                row(
                    "ai.total_cap_mb",
                    "Read at most",
                    "After this much, the rest of a selection is estimated from size.",
                    Control::Number("MB"),
                ),
            ],
        },
        Section {
            name: "Terminal & Agents",
            rows: vec![
                row(
                    "terminal.app",
                    "External terminal",
                    "⌘K T opens it in the active pane's folder.",
                    Control::Choice(options::<TerminalApp>()),
                ),
                row(
                    "terminal.shell",
                    "Shell",
                    "The drawer terminal's shell (Ctrl+`), started as a login shell. Empty: your login shell.",
                    Control::Text,
                ),
                row("terminal.font_size", "Text size", "The drawer terminal's text size.", Control::Number("pt")),
                row("terminal.scrollback", "Scrollback", "Lines kept above the screen.", Control::Number("lines")),
                row(
                    "terminal.follow_pane",
                    "Follow the file pane",
                    "The pane follows the shell's cd; the shell follows the pane only while it waits at a prompt with nothing typed.",
                    Control::Switch,
                ),
                row(
                    "terminal.shell_integration",
                    "zsh integration",
                    "Reports prompts and the folder to Dusk Commander (OSC 133 / OSC 7) from a small file loaded before your own .zshenv.",
                    Control::Switch,
                ),
                row(
                    "commands",
                    "Custom commands",
                    "Run from the Command Palette (Run: <name>). Placeholders become whole arguments, never shell text.",
                    Control::Commands,
                ),
                locked(
                    "Commands never go through a shell unless asked",
                    "argv templates run directly; with shell = true every substituted value is quoted.",
                ),
            ],
        },
        Section {
            name: "Docker",
            rows: vec![
                row(
                    "docker.engine",
                    "Engine",
                    "The Docker context the Docker view (⌘K D) opens on, e.g. orbstack or colima. Empty: the Docker CLI's current context.",
                    Control::Text,
                ),
                row(
                    "docker.log_lines",
                    "Log lines",
                    "How much of a container's log is loaded before new lines are followed.",
                    Control::Number("lines"),
                ),
                Row {
                    key: "",
                    label: "Danger engines",
                    description: "Engines marked [docker.contexts.<name>] danger = true get a red header; removing containers or files in them asks for the context name.",
                    control: Control::DangerContexts,
                },
                locked(
                    "Dusk Commander never pulls images",
                    "Reading a volume borrows an image that is already present; images are only read, never downloaded.",
                ),
                locked(
                    "Images and volumes open read-only",
                    "Their files can be previewed, compared and copied out, but not changed.",
                ),
                locked("Removing a container asks first", "F8 on a stopped container shows a confirmation."),
            ],
        },
        Section {
            name: "Git",
            rows: vec![
                row(
                    "git.status",
                    "Show Git status",
                    "In folders inside a repository: the branch with ↑ahead ↓behind in the path bar, a letter on changed files (M, A, D, ?, U) and a dot on folders with changes inside.",
                    Control::Switch,
                ),
                row(
                    "git.status_limit",
                    "Status limit",
                    "Repositories with more tracked files than this show only the branch.",
                    Control::Number("files"),
                ),
                row(
                    "git.show_ignored",
                    "Mark ignored files",
                    "Show ! on files and folders Git ignores.",
                    Control::Switch,
                ),
                row(
                    "git.app",
                    "Git app",
                    "Git: Open in Git App runs this, comma-separated, {repo} for the repository: e.g. open, -a, Fork, {repo}. Empty: the first installed of Fork, Tower, Sublime Merge, GitHub Desktop, GitKraken, Sourcetree.",
                    Control::List(|s| !s.trim().is_empty()),
                ),
                locked(
                    "Git is read-only",
                    "Dusk Commander never stages, commits, fetches, pushes or switches branches, and reading status never rewrites .git/index. Changes happen in your Git app.",
                ),
            ],
        },
        Section {
            name: "Projects",
            rows: vec![
                row(
                    "projects.badge",
                    "Show project badge",
                    "In a project folder: the package manager and pinned toolchain versions in the path bar, e.g. pnpm 9.12 · node 22.11 (mise). Read from files; a click opens the Scripts view (Cmd+K P).",
                    Control::Switch,
                ),
                locked(
                    "Tasks run only when you pick them",
                    "Opening a folder never runs a package manager. A script runs only when you press Return on it in the Scripts view.",
                ),
                locked(
                    "Package changes are never run for you",
                    "Install, add, remove, upgrade and the like only ever open in a terminal tab, pre-filled, for you to run. Manifests and lockfiles are never edited.",
                ),
                locked(
                    "Registry checks only when you ask",
                    "The Dependency view looks up newer versions on npm or crates.io only after you press O in it, for that project. Homebrew is read from its own files; brew is never run.",
                ),
                locked(
                    "Cleanup and stopping processes ask first",
                    "Build folders go to the Trash (Undo puts them back) only after you confirm. A process is asked to quit, and forced only if you confirm again.",
                ),
            ],
        },
        Section {
            name: "Connections",
            rows: vec![
                row(
                    "ssh.program",
                    "ssh program",
                    "sftp:// locations connect with this ssh and your ~/.ssh/config: aliases, keys, agents, ProxyJump.",
                    Control::Text,
                ),
                Row {
                    key: "",
                    label: "Danger locations",
                    description: "Hosts marked [ssh.hosts.<name>] danger = true get a red header; deleting, moving or copying onto them asks for the host name.",
                    control: Control::DangerHosts,
                },
                locked(
                    "Host keys are checked by OpenSSH",
                    "Dusk Commander never passes options that weaken host-key checking. New keys are shown for you to confirm.",
                ),
                locked(
                    "Passwords are never stored",
                    "SSH and archive passwords go straight to ssh or the archive and are forgotten after use.",
                ),
                locked(
                    "Dropped connections resume",
                    "A copy whose connection drops retries the file up to 5 times, waiting longer each time.",
                ),
            ],
        },
        Section {
            name: "Advanced",
            rows: vec![
                row(
                    "advanced.log_level",
                    "Log level",
                    "Detail in ~/Library/Logs/Dusk Commander/duskc.log. Applies at the next launch.",
                    Control::Choice(options::<LogLevel>()),
                ),
                locked("No telemetry", "Dusk Commander sends nothing anywhere."),
                locked("Crash reports stay on this Mac", "They are written next to the log and never sent."),
            ],
        },
    ]
}

/// The open Settings window, so `Cmd+,` brings it forward instead of opening another.
struct OpenSettings(Option<WindowHandle<SettingsWindow>>);

impl Global for OpenSettings {}

pub fn open(cx: &mut App) {
    let existing = cx.try_global::<OpenSettings>().and_then(|o| o.0);
    if let Some(handle) = existing
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let bounds = Bounds::centered(None, size(px(760.), px(540.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Settings".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(12.), px(12.))),
        }),
        window_min_size: Some(size(px(600.), px(400.))),
        ..Default::default()
    };
    match cx.open_window(options, |window, cx| cx.new(|cx| SettingsWindow::new(window, cx))) {
        Ok(handle) => cx.set_global(OpenSettings(Some(handle))),
        Err(e) => tracing::warn!(error = %e, "could not open the Settings window"),
    }
}

pub struct SettingsWindow {
    focus_handle: FocusHandle,
    search: Entity<TextInput>,
    section: usize,
    texts: HashMap<&'static str, Entity<TextInput>>,
    pending: HashMap<&'static str, Task<()>>,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for SettingsWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SettingsWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("", 0..0, cx).with_placeholder("Search settings").bare());
        let mut subs = vec![
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.observe_global::<AppConfig>(|_, cx| cx.notify()),
        ];
        let mut texts = HashMap::new();
        for section in sections() {
            for r in section.rows {
                if let Control::Folder | Control::Number(_) | Control::List(_) | Control::Text = r.control {
                    let current = current_str(r.key, cx);
                    let input = cx.new(|cx| TextInput::new(&current, current.len()..current.len(), cx));
                    let key = r.key;
                    subs.push(cx.subscribe(&input, move |this, input, _: &InputEvent, cx| {
                        let text = input.read(cx).text().to_string();
                        this.write_later(key, text, cx);
                    }));
                    texts.insert(r.key, input);
                }
            }
        }
        let focus_handle = cx.focus_handle();
        window.focus(&search.focus_handle(cx));
        Self { focus_handle, search, section: 0, texts, pending: HashMap::new(), error: None, _subscriptions: subs }
    }

    fn write(&mut self, key: &'static str, value: Value, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        config::update_many(vec![(key, value)], cx, move |result, cx| {
            let _ = this.update(cx, |this, cx| {
                this.error = result.err().map(Into::into);
                cx.notify();
            });
        });
    }

    /// Text fields are written once typing pauses.
    fn write_later(&mut self, key: &'static str, text: String, cx: &mut Context<Self>) {
        if current_str(key, cx) == text {
            self.pending.remove(key);
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(600)).await;
            let _ = this.update(cx, |this, cx| {
                this.pending.remove(key);
                let control = sections().into_iter().flat_map(|s| s.rows).find(|r| r.key == key).map(|r| r.control);
                let number = matches!(control, Some(Control::Number(_)));
                if let Some(Control::List(check)) = control {
                    let items: Vec<String> =
                        text.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                    match items.iter().find(|i| !check(i)) {
                        Some(bad) => {
                            this.error = Some(format!("“{bad}” isn't valid here.").into());
                            cx.notify();
                        }
                        None => this.write(key, Value::List(items), cx),
                    }
                } else if !number {
                    this.write(key, Value::Str(text), cx);
                } else if let Ok(n) = text.trim().parse::<i64>()
                    && n >= 0
                {
                    this.write(key, Value::Int(n), cx);
                } else {
                    this.error = Some(format!("“{}” isn't a whole number.", text.trim()).into());
                    cx.notify();
                }
            });
        });
        self.pending.insert(key, task);
    }

    fn close(&mut self, _: &CloseWindow, window: &mut Window, _: &mut Context<Self>) {
        window.remove_window();
    }

    fn render_row(&self, r: &Row, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let current = dusk_config::get(AppConfig::config(cx), r.key);
        let control: gpui::AnyElement = match &r.control {
            Control::Switch => {
                let on = matches!(current, Some(Value::Bool(true)));
                let key = r.key;
                switch(key, on, theme)
                    .on_click(cx.listener(move |this, _, _, cx| this.write(key, Value::Bool(!on), cx)))
                    .into_any_element()
            }
            Control::Choice(opts) => {
                let value = match &current {
                    Some(Value::Str(s)) => s.clone(),
                    _ => String::new(),
                };
                segmented(r.key, opts.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect(), &value, theme, cx)
            }
            Control::Theme(dark) => {
                let value = match &current {
                    Some(Value::Str(s)) => s.clone(),
                    _ => String::new(),
                };
                return self.render_theme_row(r, *dark, &value, theme, cx);
            }
            Control::Folder => {
                let input = self.texts[r.key].clone();
                // Show hand edits to the file unless the field is being typed in.
                let focused = input.focus_handle(cx).is_focused(window);
                let file_value = current_str(r.key, cx);
                if !focused && !self.pending.contains_key(r.key) && input.read(cx).text() != file_value {
                    input.update(cx, |i, cx| i.set_text(&file_value, cx));
                }
                let key = r.key;
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(200.)).child(input.clone()))
                    .child(small_button(key, "Choose…", theme).on_click(cx.listener(move |_, _, _, cx| {
                        let input = input.clone();
                        folder_picker::choose_folder(cx, move |this: &mut Self, path, cx| {
                            input.update(cx, |i, cx| i.set_text(&path, cx));
                            this.pending.remove(key);
                            this.write(key, Value::Str(path), cx);
                        });
                    })))
                    .into_any_element()
            }
            Control::List(_) | Control::Text => {
                let input = self.texts[r.key].clone();
                let focused = input.focus_handle(cx).is_focused(window);
                let file_value = current_str(r.key, cx);
                if !focused && !self.pending.contains_key(r.key) && input.read(cx).text() != file_value {
                    input.update(cx, |i, cx| i.set_text(&file_value, cx));
                }
                div().w(px(200.)).child(input).into_any_element()
            }
            Control::Number(unit) => {
                let input = self.texts[r.key].clone();
                let focused = input.focus_handle(cx).is_focused(window);
                let file_value = current_str(r.key, cx);
                if !focused && !self.pending.contains_key(r.key) && input.read(cx).text() != file_value {
                    input.update(cx, |i, cx| i.set_text(&file_value, cx));
                }
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(90.)).child(input))
                    .child(div().text_size(px(11.)).text_color(theme.text_secondary).child(*unit))
                    .into_any_element()
            }
            Control::Columns => self.render_columns(theme, cx),
            Control::AppIcon => self.render_app_icons(theme, cx),
            Control::Commands => {
                let commands = &AppConfig::config(cx).commands;
                let names: Vec<String> = commands.iter().map(|c| c.name.clone()).collect();
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap_1()
                    .max_w(px(260.))
                    .child(div().text_size(px(11.)).text_color(theme.text_secondary).child(SharedString::from(
                        if names.is_empty() { "None yet".to_string() } else { names.join(", ") },
                    )))
                    .child(
                        small_button("commands", "Edit in config.toml", theme)
                            .on_click(|_, _, cx| config::open_config_file(cx)),
                    )
                    .into_any_element()
            }
            Control::DangerHosts | Control::DangerContexts => {
                let config = AppConfig::config(cx);
                let map =
                    if matches!(r.control, Control::DangerHosts) { &config.ssh.hosts } else { &config.docker.contexts };
                let hosts: Vec<String> = map.iter().filter(|(_, h)| h.danger).map(|(name, _)| name.clone()).collect();
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap_1()
                    .max_w(px(260.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(if hosts.is_empty() { theme.text_secondary } else { theme.danger })
                            .child(SharedString::from(if hosts.is_empty() {
                                "None".to_string()
                            } else {
                                hosts.join(", ")
                            })),
                    )
                    .child(
                        small_button("danger-hosts", "Edit in config.toml", theme)
                            .on_click(|_, _, cx| config::open_config_file(cx)),
                    )
                    .into_any_element()
            }
            // A safety invariant: a quiet badge, not a control (no emoji, it clashes with the
            // flat text around it).
            Control::Locked => div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_0p5()
                .rounded(px(10.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(11.))
                .text_color(theme.text_secondary)
                .child(div().size(px(6.)).rounded(px(3.)).bg(theme.success))
                .child("Always on")
                .into_any_element(),
        };
        div()
            .flex()
            .items_center()
            .gap_4()
            .py_2()
            .border_b_1()
            .border_color(theme.separator)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(div().text_size(px(13.)).child(r.label))
                    .child(div().text_size(px(11.)).text_color(theme.text_secondary).child(r.description))
                    .when(!r.key.is_empty(), |d| {
                        d.child(
                            div()
                                .font_family(MONO_FONT)
                                .text_size(px(10.))
                                .text_color(theme.text_tertiary)
                                .child(r.key),
                        )
                    }),
            )
            .child(div().flex_shrink_0().child(control))
            .into_any_element()
    }

    /// A theme row: label on top, then a preview card per theme of that appearance.
    fn render_theme_row(
        &self,
        r: &Row,
        dark: bool,
        value: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let want = if dark { ThemeAppearance::Dark } else { ThemeAppearance::Light };
        let mut themes: Vec<dusk_config::Theme> =
            AppConfig::get(cx).loaded.themes.iter().filter(|t| t.appearance == want).cloned().collect();
        // A user file can replace a built-in of the same name; show each name once, the last wins.
        let mut seen = std::collections::HashSet::new();
        themes.reverse();
        themes.retain(|t| seen.insert(t.name.clone()));
        themes.reverse();
        let key = r.key;
        let cards = themes.into_iter().enumerate().map(|(i, t)| {
            let p = Theme::from_palette(&t.palette, dark);
            let selected = t.name == value;
            let name = t.name.clone();
            let line = |w: f32, color: gpui::Hsla| div().h(px(3.)).w(px(w)).rounded(px(1.5)).bg(color);
            div()
                .id((key, i))
                .w(px(112.))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .h(px(64.))
                        .rounded(px(7.))
                        .overflow_hidden()
                        .border_2()
                        .border_color(if selected { theme.accent } else { theme.border })
                        .bg(p.pane_bg)
                        .flex()
                        .flex_col()
                        .child(div().h(px(10.)).bg(p.titlebar_bg).border_b_1().border_color(p.border))
                        .child(
                            div()
                                .flex_1()
                                .p(px(5.))
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .flex()
                                        .gap_1()
                                        .items_center()
                                        .child(div().size(px(5.)).rounded(px(1.)).bg(p.folder))
                                        .child(line(46., p.text)),
                                )
                                .child(
                                    div()
                                        .h(px(9.))
                                        .rounded(px(2.))
                                        .bg(p.accent)
                                        .px_1()
                                        .flex()
                                        .items_center()
                                        .child(line(38., p.on_accent)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap_1()
                                        .items_center()
                                        .child(div().size(px(5.)).rounded(px(1.)).bg(p.file))
                                        .child(line(30., p.text_secondary)),
                                ),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(if selected { theme.text } else { theme.text_secondary })
                        .when(selected, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(SharedString::from(t.name)),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.write(key, Value::Str(name.clone()), cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .py_2()
            .border_b_1()
            .border_color(theme.separator)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(div().text_size(px(13.)).child(r.label))
                    .child(div().text_size(px(11.)).text_color(theme.text_secondary).child(r.description))
                    .child(
                        div().font_family(MONO_FONT).text_size(px(10.)).text_color(theme.text_tertiary).child(r.key),
                    ),
            )
            .child(div().flex().flex_wrap().gap_3().children(cards))
            .into_any_element()
    }

    /// Every column, shown ones first in their order, each with a switch and up/down buttons.
    fn render_app_icons(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let general = &AppConfig::config(cx).general;
        let current = general.app_icon;
        let dark = crate::app_icon::wants_dark(general.app_icon_style, theme.dark);
        crate::app_icon::prepare_thumbnails(cx);
        div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap_2()
            .max_w(px(360.))
            .children(AppIcon::OPTIONS.iter().map(|(icon, value, label)| {
                let on = *icon == current;
                div()
                    .id(SharedString::from(format!("app-icon-{value}")))
                    .w(px(80.))
                    .p_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .rounded(px(8.))
                    .border_2()
                    .border_color(if on { theme.accent } else { gpui::transparent_black() })
                    .when(!on, |d| d.hover(|s| s.bg(theme.hover_bg)))
                    .child(match crate::app_icon::thumbnail(*icon, dark) {
                        Some(image) => gpui::img(image).size(px(52.)).into_any_element(),
                        // Still rendering (a moment, the first time Settings opens).
                        None => div().size(px(52.)).rounded(px(12.)).bg(theme.key_bg).into_any_element(),
                    })
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_center()
                            .text_color(if on { theme.text } else { theme.text_secondary })
                            .child(*label),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.write("general.app_icon", Value::Str(value.to_string()), cx)
                    }))
            }))
            .into_any_element()
    }

    fn render_columns(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut shown: Vec<Column> = Vec::new();
        for c in &AppConfig::config(cx).panes.columns {
            if !shown.contains(c) {
                shown.push(*c);
            }
        }
        let hidden: Vec<Column> = Column::OPTIONS.iter().map(|(c, _, _)| *c).filter(|c| !shown.contains(c)).collect();
        let write = |order: Vec<Column>| Value::List(order.iter().map(|c| c.as_str().to_string()).collect());
        let arrow = |id: (&'static str, usize), label: &'static str, enabled: bool| {
            div()
                .id(id)
                .w(px(22.))
                .h(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .text_size(px(11.))
                .text_color(if enabled { theme.text_secondary } else { theme.text_tertiary.opacity(0.4) })
                .when(enabled, |d| d.hover(|s| s.bg(theme.hover_bg)))
                .child(label)
        };
        let n = shown.len();
        let rows = shown.iter().map(|c| (*c, true)).chain(hidden.iter().map(|c| (*c, false))).enumerate().map(
            |(i, (c, on))| {
                let (up, down) = (on && i > 0, on && i + 1 < n);
                let (s1, s2, s3) = (shown.clone(), shown.clone(), shown.clone());
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .w(px(120.))
                            .text_size(px(12.))
                            .when(!on, |d| d.text_color(theme.text_secondary))
                            .child(c.label()),
                    )
                    .child(arrow(("col-up", i), "▲", up).on_click(cx.listener(move |this, _, _, cx| {
                        if up {
                            let mut order = s1.clone();
                            order.swap(i, i - 1);
                            this.write("panes.columns", write(order), cx);
                        }
                    })))
                    .child(arrow(("col-down", i), "▼", down).on_click(cx.listener(move |this, _, _, cx| {
                        if down {
                            let mut order = s2.clone();
                            order.swap(i, i + 1);
                            this.write("panes.columns", write(order), cx);
                        }
                    })))
                    .child(switch_id(("col-on", i), on, theme).on_click(cx.listener(move |this, _, _, cx| {
                        let mut order = s3.clone();
                        if on {
                            order.retain(|x| *x != c);
                        } else {
                            order.push(c);
                        }
                        this.write("panes.columns", write(order), cx);
                    })))
            },
        );
        div().flex().flex_col().gap_1().children(rows).into_any_element()
    }

    fn render_extras(&self, section: &str, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = AppConfig::get(cx);
        match section {
            "General" => Some(
                link_row(
                    "Themes",
                    "Add a .toml file to the themes folder to make your own.",
                    "Open Themes Folder",
                    theme,
                )
                .on_click(|_, _, cx| config::open_themes_folder(cx))
                .into_any_element(),
            ),
            "Keyboard" => {
                let report = &state.keymap;
                let summary = if report.applied == 0 && report.warnings.is_empty() {
                    "No overrides in keymap.toml.".to_string()
                } else {
                    format!(
                        "{} override{} applied{}",
                        report.applied,
                        if report.applied == 1 { "" } else { "s" },
                        if report.warnings.is_empty() {
                            String::new()
                        } else {
                            format!(", {} skipped:", report.warnings.len())
                        }
                    )
                };
                let warnings = report.warnings.clone();
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            link_row(
                                "keymap.toml",
                                "Bind your own shortcuts on top of the profile.",
                                "Open keymap.toml",
                                theme,
                            )
                            .on_click(|_, _, cx| config::open_keymap_file(cx)),
                        )
                        .child(div().pt_1().text_size(px(11.)).text_color(theme.text_secondary).child(summary))
                        .children(warnings.into_iter().map(|w| {
                            div()
                                .text_size(px(11.))
                                .text_color(theme.danger)
                                .child(SharedString::from(format!("• {w}")))
                        }))
                        .into_any_element(),
                )
            }
            "Advanced" => {
                let dir = state.loaded.dir.display().to_string();
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            link_row(
                                "config.toml",
                                "The file these settings live in. Hand edits apply when saved.",
                                "Open config.toml",
                                theme,
                            )
                            .on_click(|_, _, cx| config::open_config_file(cx)),
                        )
                        .child(
                            div().font_family(MONO_FONT).text_size(px(10.)).text_color(theme.text_tertiary).child(dir),
                        )
                        .into_any_element(),
                )
            }
            _ => None,
        }
    }
}

fn current_str(key: &str, cx: &App) -> String {
    match dusk_config::get(AppConfig::config(cx), key) {
        Some(Value::Str(s)) => s,
        Some(Value::Int(n)) => n.to_string(),
        Some(Value::List(items)) => items.join(", "),
        _ => String::new(),
    }
}

fn switch(key: &'static str, on: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    switch_id(SharedString::from(format!("switch-{key}")), on, theme)
}

fn switch_id(id: impl Into<gpui::ElementId>, on: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(px(34.))
        .h(px(20.))
        .rounded(px(10.))
        .p(px(2.))
        .flex()
        .when(on, |d| d.justify_end().bg(theme.accent))
        .when(!on, |d| d.justify_start().bg(theme.cursor_inactive_bg))
        .child(div().size(px(16.)).rounded(px(8.)).bg(gpui::white()).shadow_sm())
}

fn segmented(
    key: &'static str,
    options: Vec<(String, String)>,
    value: &str,
    theme: &Theme,
    cx: &mut Context<SettingsWindow>,
) -> gpui::AnyElement {
    div()
        .flex()
        .flex_wrap()
        .max_w(px(320.))
        .gap_1()
        .children(options.into_iter().enumerate().map(|(i, (v, label))| {
            let selected = v == value;
            div()
                .id(SharedString::from(format!("{key}-{i}")))
                .px_2()
                .py(px(3.))
                .rounded(px(5.))
                .text_size(px(12.))
                .border_1()
                .when(selected, |d| d.bg(theme.accent).border_color(theme.accent).text_color(theme.on_accent))
                .when(!selected, |d| d.border_color(theme.border).hover(|s| s.bg(theme.hover_bg)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.write(key, Value::Str(v.clone()), cx)))
        }))
        .into_any_element()
}

fn link_row(
    label: &'static str,
    description: &'static str,
    button: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(label)
        .flex()
        .items_center()
        .gap_4()
        .py_2()
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_size(px(13.)).child(label))
                .child(div().text_size(px(11.)).text_color(theme.text_secondary).child(description)),
        )
        .child(
            div()
                .px_3()
                .py_1()
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(12.))
                .hover(|s| s.bg(theme.hover_bg))
                .child(button),
        )
}

fn small_button(id: &'static str, label: &'static str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .text_size(px(12.))
        .hover(|s| s.bg(theme.hover_bg))
        .child(label)
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let query = self.search.read(cx).text().trim().to_lowercase();
        let all = sections();
        let problems: Vec<SharedString> = AppConfig::get(cx)
            .loaded
            .problems
            .iter()
            .filter(|p| p.severity != Severity::Notice)
            .map(|p| p.summary().into())
            .collect();

        let sidebar = div()
            .w(px(190.))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .gap_0p5()
            .pt(px(40.))
            .px_2()
            .bg(theme.chrome_bg)
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .mb_2()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.pane_bg)
                    .text_size(px(12.))
                    .child(self.search.clone()),
            )
            .children(all.iter().enumerate().map(|(i, s)| {
                let active = query.is_empty() && i == self.section;
                div()
                    .id(("section", i))
                    .px_2()
                    .py_1()
                    .rounded(px(5.))
                    .text_size(px(13.))
                    .when(active, |d| d.bg(theme.accent).text_color(theme.on_accent))
                    .when(!active, |d| d.hover(|st| st.bg(theme.hover_bg)))
                    .child(s.name)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.section = i;
                        this.search.update(cx, |s, cx| s.set_text("", cx));
                        window.focus(&this.focus_handle);
                        cx.notify();
                    }))
            }));

        // The title stays put above the scrolling rows, clear of the window buttons.
        let title: SharedString =
            if query.is_empty() { all[self.section.min(all.len() - 1)].name.into() } else { "Search Results".into() };
        let header = div()
            .flex_shrink_0()
            .pt(px(36.))
            .pb_2()
            .px_6()
            .border_b_1()
            .border_color(theme.separator)
            .text_size(px(20.))
            .font_weight(FontWeight::BOLD)
            .child(title);
        let mut content =
            div().id("settings-content").flex_1().min_h_0().overflow_y_scroll().pt_2().px_6().pb_6().flex().flex_col();
        if !problems.is_empty() {
            content = content.child(
                div()
                    .mb_3()
                    .p_2()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.warning_border)
                    .bg(theme.warning_bg)
                    .text_color(theme.warning_text)
                    .text_size(px(12.))
                    .children(problems.into_iter().map(|p| div().child(p))),
            );
        }
        if let Some(e) = &self.error {
            content = content.child(div().mb_3().text_size(px(12.)).text_color(theme.danger).child(e.clone()));
        }
        if query.is_empty() {
            let section = &all[self.section.min(all.len() - 1)];
            content = content
                .children(section.rows.iter().map(|r| self.render_row(r, &theme, window, cx)).collect::<Vec<_>>())
                .children(self.render_extras(section.name, &theme, cx));
        } else {
            let mut any = false;
            for section in &all {
                let rows: Vec<&Row> = section
                    .rows
                    .iter()
                    .filter(|r| {
                        r.label.to_lowercase().contains(&query)
                            || r.description.to_lowercase().contains(&query)
                            || r.key.contains(&query)
                    })
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                any = true;
                content = content
                    .child(
                        div()
                            .pt_3()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child(section.name),
                    )
                    .children(rows.into_iter().map(|r| self.render_row(r, &theme, window, cx)).collect::<Vec<_>>());
            }
            if !any {
                content = content.child(div().text_color(theme.text_secondary).child("No settings match."));
            }
        }

        div()
            .key_context("Settings")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::close))
            .size_full()
            .flex()
            .font_family(UI_FONT)
            .bg(theme.pane_bg)
            .text_color(theme.text)
            .child(sidebar)
            .child(div().flex_1().min_w_0().h_full().flex().flex_col().child(header).child(content))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SPEC §2.10: every `config.toml` key has a row, and every row's key exists.
    #[test]
    fn every_config_key_has_a_settings_row() {
        let rows: Vec<&str> =
            sections().iter().flat_map(|s| s.rows.iter().map(|r| r.key)).filter(|k| !k.is_empty()).collect();
        let keys = dusk_config::all_keys();
        for key in &keys {
            assert!(rows.contains(&key.as_str()), "`{key}` is in config.toml but not in the Settings window");
        }
        for key in &rows {
            assert!(keys.iter().any(|k| k == key), "the Settings window shows `{key}`, which config.toml doesn't have");
        }
        let mut unique = rows.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), rows.len(), "a key appears twice");
    }

    /// Choice rows offer exactly the values the schema accepts.
    #[test]
    fn choices_round_trip_through_the_schema() {
        for section in sections() {
            for r in section.rows {
                if let Control::Choice(opts) = r.control {
                    for (value, _) in opts {
                        dusk_config::edit::set(dusk_config::TEMPLATE, r.key, Value::Str(value.into()))
                            .unwrap_or_else(|e| panic!("{}: {value}: {e}", r.key));
                    }
                }
            }
        }
    }
}
