//! The Batch Rename dialog (`Cmd+K N`, SPEC §2.2): find / replace, case, a name template
//! with counters and dates, and a live before → after preview with every problem marked.
//! Nothing changes until "Rename" and only items without problems are renamed.

use std::collections::HashSet;

use dusk_core::batch_rename::{self, CaseChange, Item, Planned, Rule};
use dusk_vfs::VfsPath;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription, Window, div, prelude::*,
    px, uniform_list,
};

use crate::actions::*;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Ellipsis;
use crate::theme::Theme;

pub enum BatchRenameEvent {
    Apply(Vec<Planned>),
    Dismissed,
}

pub struct BatchRename {
    find: Entity<TextInput>,
    replace: Entity<TextInput>,
    template: Entity<TextInput>,
    start: Entity<TextInput>,
    regex: bool,
    match_case: bool,
    include_extension: bool,
    case: CaseChange,
    items: Vec<Item>,
    existing: HashSet<VfsPath>,
    parent: String,
    case_sensitive: bool,
    /// The folder is on another file system: Undo won't cover it.
    remote: bool,
    /// Host/engine marked `danger = true`: user must type it before applying renames.
    danger: Option<(String, Entity<TextInput>)>,
    plan: Result<Vec<Planned>, String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<BatchRenameEvent> for BatchRename {}

impl Focusable for BatchRename {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.find.focus_handle(cx)
    }
}

impl BatchRename {
    pub fn new(
        items: Vec<Item>,
        existing: HashSet<VfsPath>,
        parent: String,
        case_sensitive: bool,
        remote: bool,
        danger_host: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |text: &str, placeholder: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| TextInput::new(text, 0..text.len(), cx).with_placeholder(placeholder))
        };
        let find = field("", "Find", cx);
        let replace = field("", "Replace with", cx);
        let template = field("{name}", "{name}", cx);
        let start = field("1", "1", cx);
        let mut subs: Vec<Subscription> = [&find, &replace, &template, &start]
            .into_iter()
            .map(|i| cx.subscribe(i, |this: &mut Self, _, _: &InputEvent, cx| this.update(cx)))
            .collect();
        let danger = danger_host.map(|host| {
            let input = cx.new(|cx| TextInput::new("", 0..0, cx).with_placeholder(host.clone()));
            subs.push(cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify()));
            (host, input)
        });
        let mut this = Self {
            find,
            replace,
            template,
            start,
            regex: false,
            match_case: false,
            include_extension: false,
            case: CaseChange::Keep,
            items,
            existing,
            parent,
            case_sensitive,
            remote,
            danger,
            plan: Ok(Vec::new()),
            _subs: subs,
        };
        this.update(cx);
        this
    }

    fn rule(&self, cx: &App) -> Result<Rule, String> {
        let start = self.start.read(cx).text().trim();
        let counter_start = if start.is_empty() {
            1
        } else {
            start.parse().map_err(|_| format!("“{start}” isn't a whole number."))?
        };
        Ok(Rule {
            find: self.find.read(cx).text().to_string(),
            replace: self.replace.read(cx).text().to_string(),
            regex: self.regex,
            match_case: self.match_case,
            case: self.case,
            template: self.template.read(cx).text().to_string(),
            counter_start,
            counter_step: 1,
            include_extension: self.include_extension,
        })
    }

    fn update(&mut self, cx: &mut Context<Self>) {
        self.plan = self.rule(cx).and_then(|rule| {
            batch_rename::plan(&self.items, &rule, &self.parent, &self.existing, self.case_sensitive)
                .map_err(|e| e.to_string())
        });
        cx.notify();
    }

    fn counts(&self) -> (usize, usize) {
        match &self.plan {
            Ok(p) => (p.iter().filter(|x| x.will_rename()).count(), p.iter().filter(|x| x.problem.is_some()).count()),
            Err(_) => (0, 0),
        }
    }

    fn danger_ready(&self, cx: &App) -> bool {
        self.danger.as_ref().is_none_or(|(host, input)| input.read(cx).text().trim() == host)
    }

    fn confirm(&mut self, _: &PaletteConfirm, _: &mut Window, cx: &mut Context<Self>) {
        if !self.danger_ready(cx) {
            return;
        }
        if let Ok(plan) = &self.plan
            && plan.iter().any(|p| p.will_rename())
        {
            cx.emit(BatchRenameEvent::Apply(plan.clone()));
        }
    }

    fn cancel(&mut self, _: &PaletteCancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(BatchRenameEvent::Dismissed);
    }

    /// Tab moves between the text fields.
    fn next_field(&mut self, _: &PaletteComplete, window: &mut Window, cx: &mut Context<Self>) {
        let fields = [&self.find, &self.replace, &self.template, &self.start];
        let at = fields.iter().position(|f| f.focus_handle(cx).is_focused(window)).unwrap_or(fields.len() - 1);
        window.focus(&fields[(at + 1) % fields.len()].focus_handle(cx));
    }

    fn toggle(&mut self, which: u8, cx: &mut Context<Self>) {
        match which {
            0 => self.match_case = !self.match_case,
            1 => self.regex = !self.regex,
            _ => self.include_extension = !self.include_extension,
        }
        self.update(cx);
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
        .border_color(if on { theme.accent } else { theme.border })
        .when(on, |d| d.bg(theme.marked_bg).text_color(theme.marked_text))
        .hover(|s| s.bg(theme.hover_bg))
        .child(label)
}

fn label(text: &'static str, theme: &Theme) -> impl IntoElement {
    div().w(px(90.)).flex_shrink_0().text_size(px(12.)).text_color(theme.text_secondary).child(text)
}

impl Render for BatchRename {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let (renames, problems) = self.counts();
        let row = |l: &'static str, field: Entity<TextInput>| {
            div().flex().items_center().gap_2().child(label(l, &theme)).child(div().flex_1().child(field))
        };
        let cases = [
            ("keep", "As is", CaseChange::Keep),
            ("lower", "lower", CaseChange::Lower),
            ("upper", "UPPER", CaseChange::Upper),
            ("title", "Title Case", CaseChange::Title),
        ];
        let plan: Vec<Planned> = self.plan.clone().unwrap_or_default();
        let error = self.plan.as_ref().err().cloned();
        let preview = uniform_list("rename-preview", plan.len(), {
            move |range, _, _| {
                range
                    .map(|i| {
                        let p = &plan[i];
                        let old = p.old.to_string_lossy().into_owned();
                        let new = p.new.clone().unwrap_or_else(|| "—".into());
                        let changed = p.will_rename();
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap_2()
                            .h(px(22.))
                            .px_3()
                            .text_size(px(12.))
                            .child(div().flex_1().min_w_0().ellipsis().text_color(theme.text_secondary).child(old))
                            .child(div().text_color(theme.text_tertiary).child("→"))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .ellipsis()
                                    .text_color(if p.problem.is_some() {
                                        theme.danger
                                    } else if changed {
                                        theme.text
                                    } else {
                                        theme.text_tertiary
                                    })
                                    .child(match &p.problem {
                                        Some(problem) => format!("{new} — {}", problem.describe()),
                                        None => new,
                                    }),
                            )
                    })
                    .collect()
            }
        })
        .h(px(260.));
        let summary = match (&error, renames, problems) {
            (Some(e), _, _) => e.clone(),
            (None, 0, 0) => "Nothing changes yet.".into(),
            (None, n, 0) => format!("{n} of {} will be renamed.", self.items.len()),
            (None, n, p) => format!("{n} will be renamed; {p} with problems stay as they are."),
        };
        let danger_ready = self.danger_ready(cx);
        let danger_row = self.danger.as_ref().map(|(host, input)| {
            div()
                .mx_3()
                .mb_2()
                .p_2()
                .rounded(px(6.))
                .bg(theme.danger.opacity(0.1))
                .border_1()
                .border_color(theme.danger)
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.danger)
                        .child(format!("{host} is marked as a danger location. Type its name to continue.")),
                )
                .child(input.clone())
        });
        div()
            .key_context("Palette")
            .w(px(680.))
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
            .on_action(cx.listener(Self::next_field))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .border_b_1()
                    .border_color(theme.separator)
                    .child(div().text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).child(format!(
                        "Rename {} item{}",
                        self.items.len(),
                        if self.items.len() == 1 { "" } else { "s" }
                    )))
                    .child(
                        row("Find", self.find.clone())
                            .child(chip("case", "Aa", self.match_case, &theme).on_click(cx.listener(|t, _, _, cx| t.toggle(0, cx))))
                            .child(chip("regex", ".*", self.regex, &theme).on_click(cx.listener(|t, _, _, cx| t.toggle(1, cx)))),
                    )
                    .child(row("Replace with", self.replace.clone()))
                    .child(
                        div().flex().items_center().gap_2().child(label("Case", &theme)).children(cases.map(|(id, text, c)| {
                            chip(id, text, self.case == c, &theme).on_click(cx.listener(move |t, _, _, cx| {
                                t.case = c;
                                t.update(cx);
                            }))
                        })),
                    )
                    .child(
                        row("New name", self.template.clone())
                            .child(chip("ext", "incl. extension", self.include_extension, &theme)
                                .on_click(cx.listener(|t, _, _, cx| t.toggle(2, cx)))),
                    )
                    .child(row("Counter from", self.start.clone()))
                    .child(div().pl(px(98.)).text_size(px(11.)).text_color(theme.text_tertiary).child(
                        "{name} the name so far · {n} counter, {n:3} padded · {date} {time} modified · {ext} · {parent} folder · regex: $1 groups",
                    )),
            )
            .child(preview)
            .children(danger_row)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(theme.separator)
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(if error.is_some() { theme.danger } else { theme.text_secondary })
                            .child(SharedString::from(summary))
                            .when(self.remote, |d| d.child(" This can't be undone with ⌘Z.")),
                    )
                    .child(div().text_size(px(11.)).text_color(theme.text_tertiary).child("⇥ next field · esc cancel"))
                    .child(
                        div()
                            .id("rename-ok")
                            .px_3()
                            .py_1()
                            .rounded(px(6.))
                            .text_size(px(12.))
                            .bg(if self.danger.is_some() { theme.danger } else { theme.accent })
                            .text_color(theme.on_accent)
                            .when(renames == 0 || !danger_ready, |d| d.opacity(0.5))
                            .child(format!("Rename {renames}"))
                            .on_click(cx.listener(|t, _, w, cx| t.confirm(&PaletteConfirm, w, cx))),
                    ),
            )
    }
}
