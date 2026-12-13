//! The Find prompt (`Cmd+Shift+F`, SPEC §2.1): text or a regular expression, with match
//! case, searched in the active pane's folder; or, with "Names" (`Alt+Cmd+F`, SPEC M8), file
//! and folder names from the Spotlight index. Results open as a search tab.

use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Window, div, prelude::*, px};

use crate::actions::*;
use crate::text_input::TextInput;
use crate::theme::Theme;

pub struct SearchRequest {
    pub pattern: String,
    pub regex: bool,
    pub match_case: bool,
    /// Names through Spotlight, not contents.
    pub names: bool,
}

pub enum SearchPromptEvent {
    Start(SearchRequest),
    Dismissed,
}

pub struct SearchPrompt {
    input: Entity<TextInput>,
    regex: bool,
    match_case: bool,
    names: bool,
    /// Where the search runs, for display.
    folder: SharedString,
    error: Option<SharedString>,
}

impl EventEmitter<SearchPromptEvent> for SearchPrompt {}

impl Focusable for SearchPrompt {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl SearchPrompt {
    /// `names` forces the mode; `None` keeps the last search's.
    pub fn new(
        folder: SharedString,
        last: Option<&SearchRequest>,
        names: Option<bool>,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = last.map_or("", |l| l.pattern.as_str());
        let input = cx.new(|cx| TextInput::new(text, 0..text.len(), cx).with_placeholder("Find").bare());
        Self {
            input,
            regex: last.is_some_and(|l| l.regex),
            match_case: last.is_some_and(|l| l.match_case),
            names: names.unwrap_or_else(|| last.is_some_and(|l| l.names)),
            folder,
            error: None,
        }
    }

    fn confirm(&mut self, _: &PaletteConfirm, _: &mut Window, cx: &mut Context<Self>) {
        let pattern = self.input.read(cx).text().to_string();
        if pattern.is_empty() {
            self.error = Some("Type something to search for.".into());
            cx.notify();
            return;
        }
        cx.emit(SearchPromptEvent::Start(SearchRequest {
            pattern,
            regex: self.regex && !self.names,
            match_case: self.match_case,
            names: self.names,
        }));
    }

    fn cancel(&mut self, _: &PaletteCancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SearchPromptEvent::Dismissed);
    }

    fn toggle_regex(&mut self, _: &ToggleSearchRegex, _: &mut Window, cx: &mut Context<Self>) {
        self.regex = !self.regex;
        cx.notify();
    }

    fn toggle_names(&mut self, _: &ToggleSearchNames, _: &mut Window, cx: &mut Context<Self>) {
        self.names = !self.names;
        cx.notify();
    }

    fn toggle_case(&mut self, _: &ToggleSearchCase, _: &mut Window, cx: &mut Context<Self>) {
        self.match_case = !self.match_case;
        cx.notify();
    }
}

fn chip(id: &'static str, label: &'static str, on: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_0p5()
        .rounded(px(4.))
        .border_1()
        .text_size(px(11.))
        .font_family("Menlo")
        .border_color(if on { theme.accent } else { theme.border })
        .when(on, |d| d.bg(theme.marked_bg).text_color(theme.marked_text))
        .hover(|s| s.bg(theme.hover_bg))
        .child(label)
}

impl Render for SearchPrompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        div()
            .key_context("Palette")
            .w(px(620.))
            .flex()
            .flex_col()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.chrome_bg)
            .shadow_lg()
            .overflow_hidden()
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::toggle_regex))
            .on_action(cx.listener(Self::toggle_case))
            .on_action(cx.listener(Self::toggle_names))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.separator)
                    .child(div().text_size(px(11.)).text_color(theme.text_secondary).child(if self.names {
                        "Find by Name"
                    } else {
                        "Find in Files"
                    }))
                    .child(div().flex_1().text_size(px(14.)).line_height(px(20.)).child(self.input.clone()))
                    .child(chip("case", "Aa", self.match_case, &theme).on_click(cx.listener(|this, _, _, cx| {
                        this.match_case = !this.match_case;
                        cx.notify();
                    })))
                    .when(!self.names, |d| {
                        d.child(chip("regex", ".*", self.regex, &theme).on_click(cx.listener(|this, _, _, cx| {
                            this.regex = !this.regex;
                            cx.notify();
                        })))
                    })
                    .child(chip("names", "Names", self.names, &theme).on_click(cx.listener(|this, _, _, cx| {
                        this.names = !this.names;
                        cx.notify();
                    }))),
            )
            .children(
                self.error.clone().map(|e| div().px_3().py_1().text_size(px(12.)).text_color(theme.danger).child(e)),
            )
            .child(div().px_3().py_1().text_size(px(11.)).text_color(theme.text_tertiary).child(SharedString::from(
                if self.names {
                    format!(
                        "In {} · ↩ search · ⌥⌘C match case · ⌥⌘N contents instead · names from the Spotlight index",
                        self.folder
                    )
                } else {
                    format!(
                        "In {} · ↩ search · ⌥⌘C match case · ⌥⌘R regular expression · ⌥⌘N names (Spotlight) · ignored files skipped per Settings",
                        self.folder
                    )
                },
            )))
    }
}
