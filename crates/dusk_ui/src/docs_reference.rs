//! The generated pages of the user guide: `docs/reference/keyboard-shortcuts.md`,
//! `settings.md` and `commands.md`. They are built from the keymap, the Settings window and
//! the command list, so they can't drift from the app: this test fails when a page is out of
//! date. To rewrite them:
//!
//! ```text
//! DUSKC_UPDATE_DOCS=1 cargo test -p dusk_ui docs_reference
//! ```

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use dusk_config::KeymapProfile;

use crate::commands;
use crate::keymap::{self, Binding};
use crate::settings::{self, Control};

const NOTE: &str = "<!-- Generated from the app's source by `DUSKC_UPDATE_DOCS=1 cargo test -p dusk_ui docs_reference`. Don't edit by hand. -->\n\n";

/// Where each key context is documented, in the order the page lists them.
const CONTEXTS: &[(&str, &str, &str)] = &[
    ("Workspace", "Anywhere in the window", "Workspace"),
    ("FilePane", "File pane", "FilePane"),
    ("QuickSelect", "Quick Select (typing to filter a folder)", "QuickSelect"),
    ("Detail", "Detail tab (preview, diff, info)", "Detail"),
    ("ViewHost", "A tab showing a view", "—"),
    ("GitView", "Git view", "Git"),
    ("DockerView", "Docker view", "Docker"),
    ("DockerLogFilter", "Docker log filter", "DockerLogFilter"),
    ("AiView", "AI Config Inspector", "AiConfig"),
    ("ScriptsView", "Scripts view", "Scripts"),
    ("ToolView", "Dependencies, Homebrew, Cleanup and Ports views", "Packages"),
    ("DirCompare", "Folder compare", "DirCompare"),
    ("Terminal", "Terminal drawer", "Terminal"),
    ("Palette", "Command Palette and other pickers", "Palette"),
    ("Modal", "Dialogs", "Modal"),
    ("TextInput", "Text fields", "TextInput"),
];

fn base_context(context: Option<&str>) -> &str {
    context.unwrap_or("Workspace").split("&&").next().unwrap_or("").split_whitespace().next().unwrap_or("")
}

/// `dusk_ui::actions::NewTab` → `NewTab`.
fn action_name(binding: &Binding) -> Option<String> {
    let kb = (binding.make)(binding.keys, binding.context);
    let full = kb.action().name();
    let name = full.rsplit("::").next().unwrap_or(full).to_string();
    (name != "NoAction" && name != "no_action").then_some(name)
}

fn describe(name: &str) -> String {
    if let Some(n) = name.strip_prefix("ActivateTab") {
        return if n == "9" { "Go to the last tab".into() } else { format!("Go to tab {n}") };
    }
    if let Some(label) = commands::all().iter().find(|c| c.name == name).and_then(|c| c.label) {
        return label.to_string();
    }
    // Spell out the action's name: `CursorDown` → "Cursor down".
    let mut out = String::new();
    for (i, ch) in name.chars().enumerate() {
        if ch.is_uppercase() && i > 0 {
            out.push(' ');
            out.extend(ch.to_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn chord(binding: &Binding) -> String {
    let shown = keymap::display_chord(&(binding.make)(binding.keys, binding.context));
    // A chord of bare letters (`j`, `g g`) is typed without Shift: write it in lowercase so it
    // doesn't read like `⇧G`.
    let bare = shown.split(' ').all(|k| k.chars().count() == 1 && k.chars().all(|c| c.is_ascii_alphabetic()));
    if bare { shown.to_lowercase() } else { shown }
}

/// Inline code that may itself hold a backtick (`` ⌃` ``).
fn code(text: &str) -> String {
    if text.contains('`') { format!("`` {text} ``") } else { format!("`{text}`") }
}

/// Context → (chord, action) rows, in the profile's order.
fn table(bindings: &[Binding]) -> BTreeMap<&'static str, Vec<(String, String)>> {
    let mut out: BTreeMap<&'static str, Vec<(String, String)>> = BTreeMap::new();
    for b in bindings {
        let Some(name) = action_name(b) else { continue };
        let ctx = base_context(b.context);
        let Some((key, ..)) = CONTEXTS.iter().find(|(k, ..)| *k == ctx) else {
            panic!("context `{ctx}` of {} is missing from CONTEXTS", b.keys)
        };
        let row = (chord(b), name);
        let rows = out.entry(key).or_default();
        if !rows.contains(&row) {
            rows.push(row);
        }
    }
    out
}

fn shortcuts_page() -> String {
    let mut s = String::from("# Keyboard shortcuts\n\n");
    s.push_str(NOTE);
    s.push_str(
        "Every shortcut of the built-in keyboard profiles, by where it works. Change the profile in \
Settings → Keyboard, and change single shortcuts in `keymap.toml` ([Customizing](../guide/customizing.md#shortcuts)) \
using the context and action names below.\n\n\
F-keys need `fn` on most Mac keyboards unless *Use F1, F2, etc. keys as standard function keys* is on in \
System Settings → Keyboard; every F-key action also has another shortcut or a palette command.\n\n\
Shortcuts written `⌘K G` are two steps: press `⌘K`, release, then press `G`.\n\n",
    );
    let base = table(&keymap::profile(KeymapProfile::DefaultMacos));
    s.push_str("## Default profile (`default-macos`)\n\n");
    for (key, title, user) in CONTEXTS {
        let Some(rows) = base.get(key) else { continue };
        let _ = writeln!(s, "### {title}\n");
        if *user != "—" {
            let _ = writeln!(s, "`keymap.toml` context: `{user}`\n");
        }
        s.push_str("| Shortcut | Action | Action name |\n|---|---|---|\n");
        for (keys, name) in rows {
            let _ = writeln!(s, "| {} | {} | `{name}` |", code(keys), describe(name));
        }
        s.push('\n');
    }
    for (profile, title, intro) in [
        (
            KeymapProfile::CommanderFn,
            "Commander profile (`commander-fn`)",
            "Everything in the default profile, plus the classic two-pane file manager keys:",
        ),
        (
            KeymapProfile::VimModal,
            "Vim profile (`vim-modal`)",
            "Everything in the default profile, plus Vim-style movement. In this profile typing in a folder \
doesn't start Quick Select; press `/` or `⌘F`.",
        ),
    ] {
        let all = table(&keymap::profile(profile));
        let _ = writeln!(s, "## {title}\n\n{intro}\n");
        s.push_str("| Where | Shortcut | Action | Action name |\n|---|---|---|---|\n");
        for (key, title, _) in CONTEXTS {
            let extra = all.get(key).into_iter().flatten().filter(|r| !base.get(key).is_some_and(|b| b.contains(r)));
            for (keys, name) in extra {
                let _ = writeln!(s, "| {title} | {} | {} | `{name}` |", code(keys), describe(name));
            }
        }
        s.push('\n');
    }
    s.push_str("## Shortcuts that keep their macOS meaning\n\n");
    s.push_str("Built-in profiles never use these: ");
    let reserved: Vec<String> = keymap::OS_RESERVED
        .iter()
        .map(|k| code(&keymap::display_chord(&gpui::KeyBinding::new(k, gpui::NoAction, None))))
        .collect();
    s.push_str(&reserved.join(", "));
    s.push_str(".\n");
    s
}

fn settings_page() -> String {
    let mut s = String::from("# Settings\n\n");
    s.push_str(NOTE);
    s.push_str(
        "Every setting, as the Settings window (`⌘,`) shows it. The window edits \
`~/.config/duskc/config.toml`; you can also edit the file by hand, and changes apply when it's saved. \
See [Customizing](../guide/customizing.md).\n\n",
    );
    for section in settings::sections() {
        let _ = writeln!(s, "## {}\n", section.name);
        let (locked, rows): (Vec<_>, Vec<_>) = section.rows.iter().partition(|r| matches!(r.control, Control::Locked));
        if !rows.is_empty() {
            s.push_str("| Setting | What it does | `config.toml` key | Default |\n|---|---|---|---|\n");
            for r in rows {
                let default = dusk_config::default_value(r.key)
                    .map(|d| format!("`{}`", d.replace('|', "\\|")))
                    .unwrap_or_else(|| "—".into());
                let _ =
                    writeln!(s, "| {} | {} | `{}` | {default} |", r.label, r.description.replace('|', "\\|"), r.key);
            }
            s.push('\n');
        }
        if !locked.is_empty() {
            s.push_str("Always on, and not a setting:\n\n");
            for r in locked {
                let _ = writeln!(s, "- **{}.** {}", r.label.trim_end_matches('.'), r.description);
            }
            s.push('\n');
        }
    }
    s
}

fn commands_page() -> String {
    let mut s = String::from("# Commands\n\n");
    s.push_str(NOTE);
    s.push_str(
        "Every command in the Command Palette (`⇧⌘P`), with its shortcut in a file pane in the default profile. \
Views have more single-key shortcuts; see [Keyboard shortcuts](keyboard-shortcuts.md). \
The action name is what `keymap.toml` uses to bind it.\n\n",
    );
    let bindings = keymap::profile(KeymapProfile::DefaultMacos);
    let mut rows: Vec<(String, String, String)> = commands::all()
        .iter()
        .filter_map(|c| {
            let label = c.label?;
            let keys: Vec<String> = bindings
                .iter()
                .filter(|b| action_name(b).as_deref() == Some(c.name))
                .filter(|b| matches!(base_context(b.context), "Workspace" | "FilePane"))
                .map(|b| code(&chord(b)))
                .collect();
            let mut keys_unique = keys.clone();
            keys_unique.dedup();
            Some((label.to_string(), keys_unique.join(" "), c.name.to_string()))
        })
        .collect();
    rows.sort();
    let mut group = String::new();
    for (label, keys, name) in rows {
        let g = label.split_once(':').map(|(g, _)| g.to_string()).unwrap_or_default();
        if g != group {
            let _ = writeln!(s, "\n## {}\n", if g.is_empty() { "Other" } else { &g });
            s.push_str("| Command | Shortcut | Action name |\n|---|---|---|\n");
            group = g;
        }
        let shown = label.split_once(": ").map(|(_, l)| l).unwrap_or(&label);
        let _ = writeln!(s, "| {shown} | {keys} | `{name}` |");
    }
    s
}

#[test]
fn docs_reference_is_current() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference");
    let pages = [
        ("keyboard-shortcuts.md", shortcuts_page()),
        ("settings.md", settings_page()),
        ("commands.md", commands_page()),
    ];
    let update = std::env::var_os("DUSKC_UPDATE_DOCS").is_some();
    let mut stale = Vec::new();
    for (file, text) in pages {
        let path = dir.join(file);
        if update {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, &text).unwrap();
        } else if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            stale.push(file);
        }
    }
    assert!(
        stale.is_empty(),
        "docs/reference is out of date ({}). Run: DUSKC_UPDATE_DOCS=1 cargo test -p dusk_ui docs_reference",
        stale.join(", ")
    );
}

/// A heading's GitHub anchor: `## Copy & move files` → `copy--move-files`.
fn anchor(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

fn anchors(text: &str) -> Vec<String> {
    let mut fenced = false;
    text.lines()
        .filter(|l| {
            if l.trim_start().starts_with("```") {
                fenced = !fenced;
            }
            !fenced
        })
        .filter_map(|l| l.strip_prefix('#').map(|h| anchor(h.trim_start_matches('#'))))
        .collect()
}

/// `[text](target)` and `![alt](target)` targets outside code.
fn links(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        if fenced {
            continue;
        }
        // Drop inline code so `[a](b)` written as an example isn't checked.
        let mut plain = String::new();
        for (i, part) in line.split('`').enumerate() {
            if i % 2 == 0 {
                plain.push_str(part);
            }
        }
        let mut rest = plain.as_str();
        while let Some(start) = rest.find("](") {
            rest = &rest[start + 2..];
            if let Some(end) = rest.find(')') {
                out.push(rest[..end].split_whitespace().next().unwrap_or("").to_string());
                rest = &rest[end..];
            }
        }
    }
    out
}

/// Every relative link and picture in the docs and the README points at something that exists,
/// and every `#anchor` at a heading.
#[test]
fn docs_links_resolve() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let mut pages: Vec<_> =
        ["README.md", "CONTRIBUTING.md", "SECURITY.md", "CHANGELOG.md"].iter().map(|p| root.join(p)).collect();
    let mut dirs = vec![root.join("docs")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "md") {
                pages.push(path);
            }
        }
    }
    let mut broken = Vec::new();
    for page in pages.iter().filter(|p| p.exists()) {
        let text = std::fs::read_to_string(page).unwrap();
        for link in links(&text) {
            if link.is_empty() || link.contains("://") || link.starts_with("mailto:") {
                continue;
            }
            let (file, fragment) = link.split_once('#').map(|(f, a)| (f, Some(a))).unwrap_or((link.as_str(), None));
            let target = if file.is_empty() { page.clone() } else { page.parent().unwrap().join(file) };
            let name = page.strip_prefix(&root).unwrap().display().to_string();
            if !target.exists() {
                broken.push(format!("{name}: {link} (no such file)"));
                continue;
            }
            if let Some(fragment) = fragment {
                let target_text = std::fs::read_to_string(&target).unwrap_or_default();
                if !anchors(&target_text).iter().any(|a| a == fragment) {
                    broken.push(format!("{name}: {link} (no such heading)"));
                }
            }
        }
    }
    assert!(broken.is_empty(), "broken links in the docs:\n{}", broken.join("\n"));
}

#[test]
fn anchors_match_github() {
    assert_eq!(anchor(" Copy & move files"), "copy--move-files");
    assert_eq!(anchor(" `keymap.toml` shortcuts"), "keymaptoml-shortcuts");
    assert_eq!(links("see [a](b.md#c) and `[x](y)` ![p](q.png)"), vec!["b.md#c", "q.png"]);
}
