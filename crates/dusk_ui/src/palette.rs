//! The Command Palette (`Cmd+Shift+P`, SPEC §2.7, §3.3): every command with its shortcut,
//! fuzzy-filtered as you type, plus custom commands ("Run: <name>") and SSH hosts
//! ("Connect: <host>"). Running one sends its action to whatever had focus before.

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, ScrollStrategy, SharedString, Subscription,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::actions::*;
use crate::commands::{self, Command};
use crate::config::AppConfig;
use crate::keymap::display_chord;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;

/// What a palette entry runs.
#[derive(Clone, Copy)]
pub enum Choice {
    Builtin(&'static Command),
    /// A `[[commands]]` entry from `config.toml`, by index.
    Custom(usize),
    /// A host from `~/.ssh/config`, by index into the list the palette was given.
    Connect(usize),
    /// A Docker engine, by index into the list the palette was given (SPEC §2.5).
    Engine(usize),
    /// An entry of a chooser (`Palette::chooser`), by index.
    Item(usize),
}

pub enum PaletteEvent {
    /// Closed; run this (if any) against the focus the palette was opened from.
    Dismissed(Option<Choice>),
}

struct Entry {
    label: SharedString,
    /// Label plus the command's binding name, for matching.
    search: String,
    shortcut: Option<SharedString>,
    choice: Choice,
}

pub struct Palette {
    input: Entity<TextInput>,
    entries: Vec<Entry>,
    /// Indices into `entries` that match the query, best first.
    matches: Vec<usize>,
    selected: usize,
    scroll: UniformListScrollHandle,
    /// A chooser keeps its entries in the order given (e.g. the default app first).
    keep_order: bool,
    _changes: Subscription,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Palette {
    /// `origin` is the focus to run commands against; its key context decides which shortcut
    /// each command shows.
    pub fn new(
        origin: Option<&FocusHandle>,
        hosts: &[String],
        engines: &[(String, String)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new("", 0..0, cx).with_placeholder("Type a command").bare());
        let changes = cx.subscribe(&input, |this, _, _: &InputEvent, cx| this.update_matches(cx));
        let mut entries: Vec<Entry> = commands::all()
            .iter()
            .filter_map(|c| {
                let label = c.label?;
                let action = (c.action)();
                let binding = match origin {
                    Some(f) => window.highest_precedence_binding_for_action_in(action.as_ref(), f),
                    None => window.highest_precedence_binding_for_action(action.as_ref()),
                };
                Some(Entry {
                    label: label.into(),
                    search: format!("{label} {}", c.name),
                    shortcut: binding.map(|b| display_chord(&b).into()),
                    choice: Choice::Builtin(c),
                })
            })
            .collect();
        entries.extend(
            AppConfig::config(cx).commands.iter().enumerate().filter(|(_, c)| !c.name.trim().is_empty()).map(
                |(i, c)| {
                    let label = format!("Run: {}", c.name.trim());
                    Entry { search: label.clone(), label: label.into(), shortcut: None, choice: Choice::Custom(i) }
                },
            ),
        );
        entries.extend(hosts.iter().enumerate().map(|(i, h)| {
            let label = format!("Connect: {h}");
            Entry {
                search: format!("{label} sftp ssh"),
                label: label.into(),
                shortcut: None,
                choice: Choice::Connect(i),
            }
        }));
        entries.extend(engines.iter().enumerate().map(|(i, (name, description))| {
            let label = format!("Docker: Use {name} ({description})");
            Entry {
                search: format!("{label} engine context"),
                label: label.into(),
                shortcut: None,
                choice: Choice::Engine(i),
            }
        }));
        let mut this = Self {
            input,
            entries,
            matches: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            keep_order: false,
            _changes: changes,
        };
        this.update_matches(cx);
        this
    }

    /// A list to pick one item from (Open With's apps), in the order given; the second
    /// value of an item shows where shortcuts do (e.g. "default").
    pub fn chooser(placeholder: &str, items: Vec<(String, Option<String>)>, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("", 0..0, cx).with_placeholder(placeholder.to_string()).bare());
        let changes = cx.subscribe(&input, |this, _, _: &InputEvent, cx| this.update_matches(cx));
        let entries = items
            .into_iter()
            .enumerate()
            .map(|(i, (label, note))| Entry {
                search: label.clone(),
                label: label.into(),
                shortcut: note.map(Into::into),
                choice: Choice::Item(i),
            })
            .collect();
        let mut this = Self {
            input,
            entries,
            matches: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            keep_order: true,
            _changes: changes,
        };
        this.update_matches(cx);
        this
    }

    /// Starts with `query` typed (the Docker engine switcher opens on "Docker: Use").
    pub fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.set_text(query, cx));
        self.update_matches(cx);
    }

    fn update_matches(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).text().to_string();
        let all = &self.entries;
        // The list is short (around 100 entries), so matching here is cheap.
        self.matches = if query.trim().is_empty() {
            let mut v: Vec<usize> = (0..all.len()).collect();
            if !self.keep_order {
                v.sort_by(|&a, &b| all[a].label.cmp(&all[b].label));
            }
            v
        } else {
            let pattern = Pattern::parse(&query, CaseMatching::Ignore, Normalization::Smart);
            let mut matcher = Matcher::new(Config::DEFAULT);
            let mut buf = Vec::new();
            let mut scored: Vec<(u32, usize)> = (0..all.len())
                .filter_map(|i| pattern.score(Utf32Str::new(&all[i].search, &mut buf), &mut matcher).map(|s| (s, i)))
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0).then(all[a.1].label.cmp(&all[b.1].label)));
            scored.into_iter().map(|(_, i)| i).collect()
        };
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn up(&mut self, _: &PaletteUp, _: &mut Window, cx: &mut Context<Self>) {
        if !self.matches.is_empty() {
            self.selected = (self.selected + self.matches.len() - 1) % self.matches.len();
            self.scroll.scroll_to_item(self.selected, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn down(&mut self, _: &PaletteDown, _: &mut Window, cx: &mut Context<Self>) {
        if !self.matches.is_empty() {
            self.selected = (self.selected + 1) % self.matches.len();
            self.scroll.scroll_to_item(self.selected, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn confirm(&mut self, _: &PaletteConfirm, _: &mut Window, cx: &mut Context<Self>) {
        let choice = self.matches.get(self.selected).map(|&i| self.entries[i].choice);
        cx.emit(PaletteEvent::Dismissed(choice));
    }

    fn cancel(&mut self, _: &PaletteCancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PaletteEvent::Dismissed(None));
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let count = self.matches.len();
        let rows: Vec<(SharedString, Option<SharedString>, Choice)> = self
            .matches
            .iter()
            .map(|&i| (self.entries[i].label.clone(), self.entries[i].shortcut.clone(), self.entries[i].choice))
            .collect();
        let selected = self.selected;
        let entity = cx.entity().downgrade();
        div()
            .key_context("Palette")
            .w(px(560.))
            .max_h(px(420.))
            .flex()
            .flex_col()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.chrome_bg)
            .shadow_lg()
            .overflow_hidden()
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.separator)
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .child(self.input.clone()),
            )
            .child(if count == 0 {
                div()
                    .p_3()
                    .text_color(theme.text_secondary)
                    .text_size(px(12.))
                    .child("No matching commands")
                    .into_any_element()
            } else {
                uniform_list("palette", count, move |range, _, _| {
                    range
                        .map(|ix| {
                            let (label, shortcut, choice) = rows[ix].clone();
                            let active = ix == selected;
                            let entity = entity.clone();
                            div()
                                .w_full()
                                .id(("cmd", ix))
                                .h(px(28.))
                                .px_2()
                                .flex()
                                .items_center()
                                .rounded(px(5.))
                                .text_size(px(13.))
                                .when(active, |d| d.bg(theme.accent).text_color(theme.on_accent))
                                .when(!active, |d| d.hover(|s| s.bg(theme.hover_bg)))
                                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(label))
                                .children(shortcut.map(|k| {
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if active { theme.on_accent } else { theme.text_secondary })
                                        .child(k)
                                }))
                                .on_click(move |_, _, cx| {
                                    let _ = entity.update(cx, |_, cx| cx.emit(PaletteEvent::Dismissed(Some(choice))));
                                })
                                .into_any_element()
                        })
                        .collect()
                })
                .track_scroll(self.scroll.clone())
                .px_1()
                .h(px((count.min(12) * 28 + 8) as f32))
                .py_1()
                .into_any_element()
            })
    }
}
