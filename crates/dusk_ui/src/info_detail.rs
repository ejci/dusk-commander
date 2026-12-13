//! A read-only fact sheet in the Detail tab: a title, `label  value` rows, headings and
//! wrapped text (a package's README, a formula's caveats, a process's sockets). Used by the
//! Dependency, Homebrew, Cleanup and Ports views (SPEC §2.11, M13).

use std::sync::Arc;

use gpui::{Context, SharedString, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list};

use crate::theme::Ellipsis;
use crate::theme::Theme;

#[derive(Clone)]
pub enum InfoLine {
    Fact(SharedString, SharedString),
    Heading(SharedString),
    Text(SharedString),
    Note(SharedString),
    Blank,
}

/// What a view adds, before wrapping. Wrapping happens in [`InfoView`], to the width the
/// Detail tab really has, so nothing is cut off in a half-width pane.
#[derive(Clone)]
enum Entry {
    Fact(String, String),
    Heading(String),
    Text(String),
    Note(String),
    Blank,
}

/// Builds the lines of a fact sheet.
#[derive(Default)]
pub struct InfoLines(Vec<Entry>);

impl InfoLines {
    pub fn fact(&mut self, label: &str, value: impl Into<String>) -> &mut Self {
        let value = value.into();
        if !value.is_empty() {
            self.0.push(Entry::Fact(label.to_string(), value));
        }
        self
    }

    pub fn heading(&mut self, text: impl Into<String>) -> &mut Self {
        if !self.0.is_empty() {
            self.0.push(Entry::Blank);
        }
        self.0.push(Entry::Heading(text.into()));
        self
    }

    pub fn text(&mut self, text: &str) -> &mut Self {
        for line in text.lines() {
            self.0.push(if line.trim().is_empty() { Entry::Blank } else { Entry::Text(line.to_string()) });
        }
        self
    }

    pub fn note(&mut self, text: impl Into<String>) -> &mut Self {
        self.0.push(Entry::Note(text.into()));
        self
    }

    /// The display lines for a list `width` pixels wide.
    fn wrapped(&self, width: f32) -> Vec<InfoLine> {
        // Average glyph widths at 12 px, slightly generous so lines never run past the edge.
        let cols = |px: f32, glyph: f32| ((px / glyph).floor() as usize).max(16);
        let inner = width - 2. * PAD;
        let mut out = Vec::new();
        for entry in &self.0 {
            match entry {
                Entry::Fact(label, value) => {
                    let mut first = true;
                    for line in wrap(value, cols(inner - LABEL_WIDTH, PROSE_GLYPH)) {
                        let label = if first { label.clone() } else { String::new() };
                        first = false;
                        out.push(InfoLine::Fact(label.into(), line.into()));
                    }
                }
                Entry::Heading(t) => out.push(InfoLine::Heading(t.clone().into())),
                Entry::Text(t) => {
                    out.extend(wrap(t, cols(inner, MONO_GLYPH)).into_iter().map(|l| InfoLine::Text(l.into())))
                }
                Entry::Note(t) => {
                    out.extend(wrap(t, cols(inner, PROSE_GLYPH)).into_iter().map(|l| InfoLine::Note(l.into())))
                }
                Entry::Blank => out.push(InfoLine::Blank),
            }
        }
        out
    }
}

/// Row padding left and right (`px_3`).
const PAD: f32 = 12.;
const LABEL_WIDTH: f32 = 130.;
const PROSE_GLYPH: f32 = 6.9;
const MONO_GLYPH: f32 = 7.4;

fn wrap(line: &str, width: usize) -> Vec<String> {
    let line = line.replace('\t', "    ");
    if line.chars().count() <= width {
        return if line.trim().is_empty() { Vec::new() } else { vec![line] };
    }
    let mut out = Vec::new();
    let mut current = String::new();
    for word in line.split(' ') {
        if !current.is_empty() && current.chars().count() + 1 + word.chars().count() > width {
            out.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
        while current.chars().count() > width {
            let cut: String = current.chars().take(width).collect();
            let rest: String = current.chars().skip(width).collect();
            out.push(cut);
            current = rest;
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

pub struct InfoView {
    title: SharedString,
    source: InfoLines,
    lines: Arc<Vec<InfoLine>>,
    /// The list's width the lines were wrapped for.
    width: f32,
    loading: bool,
    scroll: UniformListScrollHandle,
}

impl InfoView {
    pub fn loading(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            source: InfoLines::default(),
            lines: Arc::default(),
            width: 0.,
            loading: true,
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn set(&mut self, title: impl Into<SharedString>, lines: InfoLines, cx: &mut Context<Self>) {
        self.title = title.into();
        self.source = lines;
        self.lines = Arc::new(self.source.wrapped(self.width.max(600.)));
        self.loading = false;
        cx.notify();
    }

    /// Wraps again when the list's width changes (measured while painting).
    fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if (width - self.width).abs() < 1. {
            return;
        }
        self.width = width;
        self.lines = Arc::new(self.source.wrapped(width));
        cx.notify();
    }
}

impl Render for InfoView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let lines = self.lines.clone();
        let header = div()
            .flex_shrink_0()
            .px_3()
            .pt_2()
            .pb_1()
            .border_b_1()
            .border_color(theme.separator)
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .ellipsis()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(self.title.clone()),
            )
            .when(self.loading, |d| {
                d.child(div().text_size(px(11.)).text_color(theme.text_tertiary).child("Reading…"))
            });
        let list = uniform_list("info-lines", lines.len(), move |range, _, _| {
            range
                .map(|ix| {
                    let row =
                        div().w_full().h(px(19.)).px_3().flex().items_center().text_size(px(12.)).whitespace_nowrap();
                    match &lines[ix] {
                        InfoLine::Fact(label, value) => row
                            .child(
                                div()
                                    .w(px(LABEL_WIDTH))
                                    .flex_shrink_0()
                                    .text_color(theme.text_tertiary)
                                    .child(label.clone()),
                            )
                            .child(div().flex_1().min_w_0().overflow_hidden().ellipsis().child(value.clone())),
                        InfoLine::Heading(text) => row
                            .items_end()
                            .pb(px(2.))
                            .text_size(px(11.))
                            .text_color(theme.text_tertiary)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(text.to_uppercase()),
                        InfoLine::Text(text) => row
                            .font_family(crate::theme::MONO_FONT)
                            .text_color(theme.text_secondary)
                            .overflow_hidden()
                            .child(text.clone()),
                        InfoLine::Note(text) => row.text_color(theme.text_tertiary).italic().child(text.clone()),
                        InfoLine::Blank => row,
                    }
                    .into_any_element()
                })
                .collect()
        })
        .track_scroll(self.scroll.clone())
        .size_full();
        let view = cx.entity().downgrade();
        let measure = gpui::canvas(
            move |bounds, _, cx| {
                let width = f32::from(bounds.size.width);
                let _ = view.update(cx, |v, cx| v.set_width(width, cx));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().relative().child(measure).child(list))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wraps_at_words_and_cuts_long_words() {
        assert_eq!(super::wrap("aaa bbb ccc", 7), ["aaa bbb", "ccc"]);
        assert_eq!(super::wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert!(super::wrap("   ", 4).is_empty());
    }
}
