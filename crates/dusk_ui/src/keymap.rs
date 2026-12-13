//! Key bindings (SPEC §2.7): the built-in profiles `default-macos`, `commander-fn` and
//! `vim-modal`, plus the user's overrides from `keymap.toml`, which are checked when they load
//! and skipped with a warning when they don't make sense.

use std::collections::HashSet;

use dusk_config::{KeymapProfile, Loaded};
use gpui::{App, KeyBinding, NoAction};

use crate::actions::*;
use crate::commands;

pub struct Binding {
    pub keys: &'static str,
    pub context: Option<&'static str>,
    pub make: fn(&'static str, Option<&'static str>) -> KeyBinding,
}

macro_rules! b {
    ($keys:literal, $ctx:expr, $action:expr) => {
        Binding { keys: $keys, context: $ctx, make: |k, c| KeyBinding::new(k, $action, c) }
    };
}

const WS: Option<&str> = Some("Workspace");
const PANE: Option<&str> = Some("FilePane");
/// File-pane keys that are also text: they don't fire while Quick Select's field has focus,
/// so typing there inserts the character.
const PANE_KEYS: Option<&str> = Some("FilePane && !QuickSelect");
const QUICK: Option<&str> = Some("QuickSelect");
const DETAIL: Option<&str> = Some("Detail");
const MODAL: Option<&str> = Some("Modal");
const PALETTE: Option<&str> = Some("Palette");
const INPUT: Option<&str> = Some("TextInput");
const DIRCMP: Option<&str> = Some("DirCompare");
const DOCKER: Option<&str> = Some("DockerView");
const GIT: Option<&str> = Some("GitView");
const AI: Option<&str> = Some("AiView");
const SCRIPTS: Option<&str> = Some("ScriptsView");
const TOOL: Option<&str> = Some("ToolView");
/// A pane tab showing the Docker or Git view: tab keys only, so file keys never reach the
/// folder under it.
const DHOST: Option<&str> = Some("ViewHost");
/// The drawer terminal: keys go to the shell, except Cmd shortcuts.
const TERM: Option<&str> = Some("Terminal");

/// The contexts `keymap.toml` may name, and the key context each stands for.
pub const USER_CONTEXTS: &[(&str, &str)] = &[
    ("Workspace", "Workspace"),
    ("Global", "Workspace"),
    ("FilePane", "FilePane"),
    ("Pane", "FilePane"),
    ("QuickSelect", "QuickSelect"),
    ("Detail", "Detail"),
    ("DirCompare", "DirCompare"),
    ("Docker", "DockerView"),
    ("DockerLogFilter", "DockerLogFilter"),
    ("Git", "GitView"),
    ("AiConfig", "AiView"),
    ("Scripts", "ScriptsView"),
    ("Packages", "ToolView"),
    ("Terminal", "Terminal"),
    ("Modal", "Modal"),
    ("Palette", "Palette"),
    ("TextInput", "TextInput"),
];

/// Shortcuts macOS itself defines (SPEC §2.7). Built-in profiles never bind these; the app
/// menu provides their standard meaning instead (see [`system_bindings`]).
pub const OS_RESERVED: &[&str] = &[
    "cmd-h",
    "cmd-alt-h",
    "cmd-m",
    "cmd-q",
    "cmd-tab",
    "cmd-space",
    "cmd-`",
    "cmd-shift-3",
    "cmd-shift-4",
    "cmd-shift-5",
    "cmd-ctrl-f",
    "cmd-shift-backspace",
];

/// Bindings every profile shares: window, tabs, dialogs, text fields, the Detail tab.
fn common() -> Vec<Binding> {
    vec![
        b!("tab", WS, SwitchPane),
        b!("cmd-u", WS, SwapPanes),
        b!("ctrl-`", WS, ToggleDrawer),
        b!("ctrl-shift-`", WS, NewTerminal),
        // In the terminal, Tab completes in the shell instead of switching panes.
        b!("tab", TERM, NoAction),
        b!("cmd-c", TERM, TerminalCopy),
        b!("cmd-v", TERM, TerminalPaste),
        b!("cmd-w", TERM, CloseTerminal),
        b!("cmd-.", WS, StopRun),
        b!("cmd-shift-p", WS, CommandPalette),
        b!("cmd-shift-v", WS, TogglePreview),
        b!("cmd-,", WS, OpenSettings),
        b!("cmd-p", WS, FrecencyJump),
        b!("cmd-shift-g", WS, GoToLocation),
        b!("cmd-z", WS, Undo),
        b!("cmd-shift-z", WS, Redo),
        b!("cmd-shift-f", WS, ContentSearch),
        b!("cmd-alt-f", WS, FindByName),
        b!("cmd-shift-c", WS, CopyAsContext),
        b!("cmd-k t", WS, OpenInTerminal),
        b!("cmd-k n", WS, BatchRenameItems),
        b!("cmd-k s", WS, ToggleFolderSizes),
        b!("cmd-k f", WS, CompareFiles),
        b!("cmd-k c", WS, CompareDirectories),
        b!("up", DIRCMP, DirCompareUp),
        b!("down", DIRCMP, DirCompareDown),
        b!("space", DIRCMP, DirCompareMark),
        b!("cmd-a", DIRCMP, DirCompareMarkAll),
        b!("right", DIRCMP, DirCompareToRight),
        b!("left", DIRCMP, DirCompareToLeft),
        b!("enter", DIRCMP, DirCompareSync),
        b!("h", DIRCMP, DirCompareToggleSame),
        b!("c", DIRCMP, DirCompareContents),
        b!("cmd-r", DIRCMP, DirCompareRescan),
        b!("cmd-k d", WS, OpenDocker),
        b!("cmd-k o", WS, OpenWith),
        b!("cmd-k shift-t", WS, EditTags),
        b!("cmd-k m", WS, ToggleChangedFiles),
        b!("cmd-k g", WS, OpenGitChanges),
        b!("cmd-k h", WS, OpenGitHistory),
        b!("cmd-k i", WS, OpenAiContext),
        b!("cmd-k p", WS, OpenScripts),
        b!("escape", SCRIPTS, Back),
        b!("up", SCRIPTS, ScriptsUp),
        b!("k", SCRIPTS, ScriptsUp),
        b!("down", SCRIPTS, ScriptsDown),
        b!("j", SCRIPTS, ScriptsDown),
        b!("home", SCRIPTS, ScriptsHome),
        b!("end", SCRIPTS, ScriptsEnd),
        b!("pageup", SCRIPTS, ScriptsPageUp),
        b!("pagedown", SCRIPTS, ScriptsPageDown),
        b!("enter", SCRIPTS, ScriptsRun),
        b!("cmd-enter", SCRIPTS, ScriptsRunInTerminal),
        b!("space", SCRIPTS, ScriptsShow),
        b!("shift-enter", SCRIPTS, ScriptsReveal),
        b!("cmd-r", SCRIPTS, ScriptsRefresh),
        b!("cmd-k e", WS, OpenDependencies),
        b!("cmd-k b", WS, OpenHomebrew),
        b!("cmd-k x", WS, OpenCleanup),
        b!("cmd-k l", WS, OpenPorts),
        b!("escape", TOOL, Back),
        b!("up", TOOL, ToolUp),
        b!("down", TOOL, ToolDown),
        b!("home", TOOL, ToolHome),
        b!("end", TOOL, ToolEnd),
        b!("pageup", TOOL, ToolPageUp),
        b!("pagedown", TOOL, ToolPageDown),
        b!("cmd-r", TOOL, ToolRefresh),
        b!("enter", TOOL, ToolOpen),
        b!("space", TOOL, ToolToggle),
        b!("cmd-a", TOOL, ToolMarkAll),
        b!("c", TOOL, ToolToggleCaches),
        b!("u", TOOL, ToolUpdate),
        b!("shift-u", TOOL, ToolUpdateAll),
        b!("i", TOOL, ToolInstall),
        b!("cmd-backspace", TOOL, ToolRemove),
        b!("k", TOOL, ToolKill),
        b!("o", TOOL, ToolCheckRegistry),
        b!("escape", AI, Back),
        b!("up", AI, AiUp),
        b!("k", AI, AiUp),
        b!("down", AI, AiDown),
        b!("j", AI, AiDown),
        b!("home", AI, AiHome),
        b!("end", AI, AiEnd),
        b!("pageup", AI, AiPageUp),
        b!("pagedown", AI, AiPageDown),
        b!("enter", AI, AiOpen),
        b!("shift-enter", AI, AiReveal),
        b!("cmd-r", AI, AiRefresh),
        b!("l", AI, AiLinkCanonical),
        b!("escape", GIT, Back),
        b!("up", GIT, GitUp),
        b!("k", GIT, GitUp),
        b!("down", GIT, GitDown),
        b!("j", GIT, GitDown),
        b!("home", GIT, GitHome),
        b!("end", GIT, GitEnd),
        b!("pageup", GIT, GitPageUp),
        b!("pagedown", GIT, GitPageDown),
        b!("1", GIT, GitShowChanges),
        b!("2", GIT, GitShowHistory),
        b!("left", GIT, GitOtherSection),
        b!("right", GIT, GitOtherSection),
        b!("cmd-r", GIT, GitRefresh),
        b!("d", GIT, GitShowDetail),
        b!("space", GIT, GitMark),
        b!("enter", GIT, GitOpen),
        b!("shift-enter", GIT, GitOpenInOtherPane),
        b!("f5", DHOST, CopyToTarget),
        b!("cmd-i", WS, GetInfo),
        b!("cmd-y", WS, QuickLook),
        b!("cmd-alt-r", WS, RevealInFinder),
        b!("cmd-shift-d", WS, DockerSwitchEngine),
        b!("escape", DOCKER, Back),
        b!("up", DOCKER, DockerUp),
        b!("k", DOCKER, DockerUp),
        b!("down", DOCKER, DockerDown),
        b!("j", DOCKER, DockerDown),
        b!("home", DOCKER, DockerHome),
        b!("end", DOCKER, DockerEnd),
        b!("pageup", DOCKER, DockerPageUp),
        b!("pagedown", DOCKER, DockerPageDown),
        b!("1", DOCKER, DockerSection1),
        b!("2", DOCKER, DockerSection2),
        b!("3", DOCKER, DockerSection3),
        b!("4", DOCKER, DockerSection4),
        b!("]", DOCKER, DockerNextSection),
        b!("[", DOCKER, DockerPrevSection),
        b!(".", DOCKER, DockerNextTab),
        b!(",", DOCKER, DockerPrevTab),
        b!("l", DOCKER, DockerLogs),
        b!("t", DOCKER, DockerStats),
        b!("i", DOCKER, DockerInspect),
        b!("enter", DOCKER, DockerOpen),
        b!("shift-enter", DOCKER, DockerOpenInTab),
        b!("s", DOCKER, DockerToggle),
        b!("r", DOCKER, DockerRestart),
        b!("p", DOCKER, DockerPause),
        b!("e", DOCKER, DockerExec),
        b!("f8", DOCKER, DockerRemove),
        b!("cmd-backspace", DOCKER, DockerRemove),
        b!("u", DOCKER, DockerComposeUp),
        b!("d", DOCKER, DockerComposeDown),
        b!("g", DOCKER, DockerGoToFolder),
        b!("x", DOCKER, DockerClearProject),
        b!("cmd-r", DOCKER, DockerRefresh),
        b!("f", DOCKER, DockerFollowLogs),
        b!("/", DOCKER, DockerFilterLogs),
        b!("shift-t", DOCKER, DockerLogTimes),
        b!("escape", Some("DockerLogFilter"), DockerFilterDone),
        b!("enter", Some("DockerLogFilter"), DockerFilterDone),
        b!("right", DOCKER, DockerNextSection),
        b!("left", DOCKER, DockerPrevSection),
        b!("cmd-[", DHOST, Back),
        b!("cmd-t", DHOST, NewTab),
        b!("cmd-w", DHOST, CloseTab),
        b!("cmd-shift-t", DHOST, ReopenClosedTab),
        b!("ctrl-tab", DHOST, NextTab),
        b!("ctrl-shift-tab", DHOST, PreviousTab),
        b!("cmd-1", DHOST, ActivateTab1),
        b!("cmd-2", DHOST, ActivateTab2),
        b!("cmd-3", DHOST, ActivateTab3),
        b!("cmd-4", DHOST, ActivateTab4),
        b!("cmd-5", DHOST, ActivateTab5),
        b!("cmd-6", DHOST, ActivateTab6),
        b!("cmd-7", DHOST, ActivateTab7),
        b!("cmd-8", DHOST, ActivateTab8),
        b!("cmd-9", DHOST, ActivateTab9),
        b!("cmd-t", PANE, NewTab),
        b!("cmd-w", PANE, CloseTab),
        b!("cmd-shift-t", PANE, ReopenClosedTab),
        b!("ctrl-tab", PANE, NextTab),
        b!("ctrl-shift-tab", PANE, PreviousTab),
        b!("cmd-1", PANE, ActivateTab1),
        b!("cmd-2", PANE, ActivateTab2),
        b!("cmd-3", PANE, ActivateTab3),
        b!("cmd-4", PANE, ActivateTab4),
        b!("cmd-5", PANE, ActivateTab5),
        b!("cmd-6", PANE, ActivateTab6),
        b!("cmd-7", PANE, ActivateTab7),
        b!("cmd-8", PANE, ActivateTab8),
        b!("cmd-9", PANE, ActivateTab9),
        b!("cmd-[", PANE, Back),
        b!("cmd-]", PANE, Forward),
        b!("backspace", PANE, Parent),
        b!("cmd-up", PANE, Parent),
        b!("left", PANE, Parent),
        b!("right", PANE, OpenOrPreview),
        b!("enter", PANE, Open),
        b!("cmd-down", PANE, Open),
        b!("up", PANE, CursorUp),
        b!("down", PANE, CursorDown),
        b!("pageup", PANE, PageUp),
        b!("pagedown", PANE, PageDown),
        b!("home", PANE, CursorHome),
        b!("end", PANE, CursorEnd),
        b!("alt-up", PANE, CursorHome),
        b!("alt-down", PANE, CursorEnd),
        b!("space", PANE_KEYS, ToggleSelect),
        b!("shift-up", PANE, SelectUp),
        b!("shift-down", PANE, SelectDown),
        b!("cmd-a", PANE, SelectAll),
        b!("cmd-shift-.", PANE, ToggleHidden),
        b!("cmd-r", PANE, Reload),
        b!("cmd-f", PANE, OpenQuickSelect),
        b!("escape", PANE, CloseDetail),
        // File operations (SPEC §2.2). F-keys need Fn on most Mac keyboards, so each has a
        // non-F-key binding or a menu item too.
        b!("f5", PANE, CopyToTarget),
        b!("f6", PANE, MoveToTarget),
        b!("shift-f6", PANE, RenameItem),
        b!("f2", PANE, RenameItem),
        b!("f7", PANE, NewFolder),
        b!("cmd-shift-n", PANE, NewFolder),
        b!("f8", PANE, MoveToTrash),
        b!("cmd-backspace", PANE, MoveToTrash),
        b!("shift-f8", PANE, DeletePermanently),
        b!("cmd-alt-backspace", PANE, DeletePermanently),
        b!("cmd-c", PANE, CopyFiles),
        b!("cmd-v", PANE, PasteFiles),
        b!("cmd-alt-v", PANE, PasteMoveFiles),
        b!("cmd-alt-c", PANE, CopyPaths),
        // Quick Select: Esc closes it; arrows, Enter and Backspace on an empty field fall
        // through to the pane.
        b!("escape", QUICK, CloseQuickSelect),
        // Detail tab
        b!("escape", DETAIL, CloseDetail),
        b!("i", DETAIL, TogglePreviewInfo),
        b!("up", DETAIL, DetailScrollUp),
        b!("down", DETAIL, DetailScrollDown),
        b!("pageup", DETAIL, DetailPageUp),
        b!("pagedown", DETAIL, DetailPageDown),
        b!("space", DETAIL, DetailPageDown),
        b!("home", DETAIL, DetailTop),
        b!("end", DETAIL, DetailBottom),
        b!("cmd-up", DETAIL, DetailTop),
        b!("cmd-down", DETAIL, DetailBottom),
        // Dialogs
        b!("enter", MODAL, ModalConfirm),
        b!("escape", MODAL, ModalCancel),
        b!("up", PALETTE, PaletteUp),
        b!("down", PALETTE, PaletteDown),
        b!("enter", PALETTE, PaletteConfirm),
        b!("escape", PALETTE, PaletteCancel),
        b!("tab", PALETTE, PaletteComplete),
        b!("cmd-alt-r", PALETTE, ToggleSearchRegex),
        b!("cmd-alt-n", PALETTE, ToggleSearchNames),
        b!("cmd-alt-c", PALETTE, ToggleSearchCase),
        b!("cmd-enter", PALETTE, ContextCopy),
        // Text fields
        b!("backspace", INPUT, InputBackspace),
        b!("delete", INPUT, InputDelete),
        b!("left", INPUT, InputLeft),
        b!("right", INPUT, InputRight),
        b!("shift-left", INPUT, InputSelectLeft),
        b!("shift-right", INPUT, InputSelectRight),
        b!("cmd-a", INPUT, InputSelectAll),
        b!("home", INPUT, InputHome),
        b!("end", INPUT, InputEnd),
        b!("cmd-left", INPUT, InputHome),
        b!("cmd-right", INPUT, InputEnd),
        b!("ctrl-cmd-space", INPUT, ShowCharacterPalette),
        b!("cmd-v", INPUT, InputPaste),
        b!("cmd-z", INPUT, InputUndo),
        b!("cmd-shift-z", INPUT, InputRedo),
        b!("cmd-x", INPUT, InputCut),
        b!("cmd-c", INPUT, InputCopy),
    ]
}

/// `commander-fn`: Total Commander / Midnight Commander habits on top of the common set.
fn commander_fn() -> Vec<Binding> {
    vec![
        b!("f3", PANE, TogglePreview),
        b!("f4", PANE, Open),
        b!("ctrl-r", PANE, Reload),
        b!("alt-f1", PANE, SwitchPane),
    ]
}

/// `vim-modal`: single letters act in file panes; `/` filters.
fn vim_modal() -> Vec<Binding> {
    vec![
        b!("j", PANE_KEYS, CursorDown),
        b!("k", PANE_KEYS, CursorUp),
        b!("h", PANE_KEYS, Parent),
        b!("l", PANE_KEYS, Open),
        b!("g g", PANE_KEYS, CursorHome),
        b!("shift-g", PANE_KEYS, CursorEnd),
        b!("ctrl-d", PANE_KEYS, PageDown),
        b!("ctrl-u", PANE_KEYS, PageUp),
        b!("shift-j", PANE_KEYS, SelectDown),
        b!("shift-k", PANE_KEYS, SelectUp),
        b!("v", PANE_KEYS, ToggleSelect),
        b!("/", PANE_KEYS, OpenQuickSelect),
        b!("y y", PANE_KEYS, CopyFiles),
        b!("p", PANE_KEYS, PasteFiles),
        b!("d d", PANE_KEYS, MoveToTrash),
        b!("shift-d", PANE_KEYS, DeletePermanently),
        b!("r", PANE_KEYS, RenameItem),
        b!("shift-r", PANE_KEYS, Reload),
        b!("z h", PANE_KEYS, ToggleHidden),
        b!("ctrl-o", PANE_KEYS, Back),
        b!("ctrl-i", PANE_KEYS, Forward),
        b!("g t", PANE_KEYS, NextTab),
        b!("g shift-t", PANE_KEYS, PreviousTab),
        b!("o", PANE_KEYS, TogglePreview),
        b!("j", DETAIL, DetailScrollDown),
        b!("k", DETAIL, DetailScrollUp),
        b!("g g", DETAIL, DetailTop),
        b!("shift-g", DETAIL, DetailBottom),
        b!("ctrl-d", DETAIL, DetailPageDown),
        b!("ctrl-u", DETAIL, DetailPageUp),
        b!("q", DETAIL, CloseDetail),
    ]
}

/// A built-in profile.
pub fn profile(p: KeymapProfile) -> Vec<Binding> {
    let mut out = common();
    match p {
        KeymapProfile::DefaultMacos => {}
        KeymapProfile::CommanderFn => out.extend(commander_fn()),
        KeymapProfile::VimModal => out.extend(vim_modal()),
    }
    out
}

/// Standard macOS app-menu shortcuts. They keep their OS meaning, so they are allowed to use
/// reserved chords.
pub fn system_bindings() -> Vec<Binding> {
    vec![
        b!("cmd-q", None, Quit),
        b!("cmd-h", None, Hide),
        b!("cmd-alt-h", None, HideOthers),
        b!("cmd-m", None, Minimize),
        b!("cmd-w", Some("Settings"), CloseWindow),
    ]
}

/// What happened to the `keymap.toml` overrides at the last load.
#[derive(Debug, Clone, Default)]
pub struct KeymapReport {
    pub applied: usize,
    pub warnings: Vec<String>,
}

/// Normalizes a chord written by a user (`Cmd+Shift+P`, `cmd-shift-p`) to GPUI's form and
/// checks that it parses.
fn normalize_chord(chord: &str) -> Result<String, String> {
    let mut parts = Vec::new();
    for stroke in chord.split_whitespace() {
        let lower = stroke.to_ascii_lowercase().replace('+', "-").replace("opt-", "alt-").replace("option-", "alt-");
        let lower = lower.replace("command-", "cmd-").replace("control-", "ctrl-");
        gpui::Keystroke::parse(&lower).map_err(|e| format!("\"{chord}\": {e}"))?;
        parts.push(lower);
    }
    if parts.is_empty() {
        return Err("empty chord".into());
    }
    Ok(parts.join(" "))
}

/// Replaces the app's key bindings with the configured profile plus `keymap.toml`.
pub fn install(loaded: &Loaded, cx: &mut App) -> KeymapReport {
    let mut bindings: Vec<KeyBinding> = profile(loaded.config.keymap.profile)
        .into_iter()
        .chain(system_bindings())
        .map(|b| (b.make)(b.keys, b.context))
        .collect();
    let mut report = KeymapReport::default();
    for o in &loaded.keymap.overrides {
        let Some((_, context)) = USER_CONTEXTS.iter().find(|(name, _)| *name == o.context) else {
            report.warnings.push(format!("[{}]: unknown context", o.context));
            continue;
        };
        let chord = match normalize_chord(&o.chord) {
            Ok(c) => c,
            Err(e) => {
                report.warnings.push(format!("[{}] {e}", o.context));
                continue;
            }
        };
        if OS_RESERVED.contains(&chord.as_str()) {
            report.warnings.push(format!("[{}] \"{}\" is reserved by macOS", o.context, o.chord));
            continue;
        }
        let binding = match &o.action {
            None => KeyBinding::new(&chord, NoAction, Some(context)),
            Some(name) => match commands::find(name) {
                Some(c) => (c.bind)(&chord, Some(context)),
                None => {
                    report.warnings.push(format!("[{}] \"{}\": unknown action \"{name}\"", o.context, o.chord));
                    continue;
                }
            },
        };
        bindings.push(binding);
        report.applied += 1;
    }
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
    report
}

/// The context a binding belongs to for duplicate checks: its first identifier.
fn base_context(context: Option<&str>) -> &str {
    context.map(|c| c.split([' ', '&', '!', '>', '|']).next().unwrap_or(c)).unwrap_or("")
}

/// `(chord, context)` pairs bound more than once in a profile.
pub fn duplicates(bindings: &[Binding]) -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for b in bindings {
        let key = (b.keys.to_string(), base_context(b.context).to_string());
        if !seen.insert(key.clone()) {
            out.push(key);
        }
    }
    out
}

/// A chord for display in macOS style: `cmd-shift-p` → `⇧⌘P`, `cmd-k r` → `⌘K R`.
pub fn display_chord(binding: &KeyBinding) -> String {
    binding
        .keystrokes()
        .iter()
        .map(|k| {
            let k = k.inner();
            let mut s = String::new();
            if k.modifiers.control {
                s.push('⌃');
            }
            if k.modifiers.alt {
                s.push('⌥');
            }
            if k.modifiers.shift {
                s.push('⇧');
            }
            if k.modifiers.platform {
                s.push('⌘');
            }
            s.push_str(&match k.key.as_str() {
                "backspace" => "⌫".into(),
                "delete" => "⌦".into(),
                "enter" => "↩".into(),
                "escape" => "⎋".into(),
                "tab" => "⇥".into(),
                "space" => "Space".into(),
                "up" => "↑".into(),
                "down" => "↓".into(),
                "left" => "←".into(),
                "right" => "→".into(),
                "pageup" => "⇞".into(),
                "pagedown" => "⇟".into(),
                "home" => "↖".into(),
                "end" => "↘".into(),
                other if other.len() == 1 => other.to_uppercase(),
                other => other[..1].to_uppercase() + &other[1..],
            });
            s
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILES: [KeymapProfile; 3] =
        [KeymapProfile::DefaultMacos, KeymapProfile::CommanderFn, KeymapProfile::VimModal];

    /// SPEC §2.7 validation: no chord bound twice in one context, no OS-reserved chord, every
    /// chord parses — for every built-in profile.
    #[test]
    fn every_built_in_profile_is_valid() {
        for p in PROFILES {
            let bindings = profile(p);
            assert!(duplicates(&bindings).is_empty(), "{p:?}: bound twice: {:?}", duplicates(&bindings));
            for b in &bindings {
                assert!(!OS_RESERVED.contains(&b.keys), "{p:?}: `{}` is reserved by macOS", b.keys);
                for part in b.keys.split(' ') {
                    gpui::Keystroke::parse(part).unwrap_or_else(|e| panic!("{p:?}: `{}`: {e}", b.keys));
                }
            }
        }
        for b in system_bindings() {
            gpui::Keystroke::parse(b.keys).unwrap();
        }
    }

    /// Profiles that type-to-filter must not bind bare printable keys in file panes.
    #[test]
    fn type_to_filter_profiles_leave_letters_free() {
        for p in [KeymapProfile::DefaultMacos, KeymapProfile::CommanderFn] {
            for b in profile(p) {
                if base_context(b.context) == "FilePane" {
                    let first = b.keys.split(' ').next().unwrap();
                    let k = gpui::Keystroke::parse(first).unwrap();
                    let printable = k.key.chars().count() == 1 && !k.modifiers.modified();
                    assert!(!printable, "{p:?} binds `{}` in a file pane", b.keys);
                }
            }
        }
    }

    #[test]
    fn the_duplicate_check_catches_conflicts() {
        let doubled = vec![b!("j", PANE_KEYS, CursorDown), b!("j", PANE, CursorUp)];
        assert_eq!(duplicates(&doubled).len(), 1);
    }

    #[test]
    fn user_chords_are_normalized() {
        assert_eq!(normalize_chord("Cmd+Shift+P").unwrap(), "cmd-shift-p");
        assert_eq!(normalize_chord("cmd-k  r").unwrap(), "cmd-k r");
        assert_eq!(normalize_chord("Option+Up").unwrap(), "alt-up");
        assert!(normalize_chord("").is_err());
    }

    #[test]
    fn chords_display_like_macos_menus() {
        assert_eq!(display_chord(&KeyBinding::new("cmd-shift-p", CommandPalette, None)), "⇧⌘P");
        assert_eq!(display_chord(&KeyBinding::new("g g", CursorHome, None)), "G G");
        assert_eq!(display_chord(&KeyBinding::new("f5", CopyToTarget, None)), "F5");
    }
}
