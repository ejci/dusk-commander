//! Help → Report a Bug… (SPEC §2.10): a dialog that shows exactly what a new GitHub issue
//! will start with, then opens that issue page, filled in, in the browser. The user reads,
//! edits and submits it there; Dusk Commander sends nothing itself.

use dusk_core::IoRuntime;
use dusk_core::bug_report::{self, Include, ReportInfo};
use gpui::{AnyElement, ClickEvent, Context, Entity, Window, div, prelude::*, px};

use crate::actions::{ModalCancel, ModalConfirm, ReportBug};
use crate::ops::{Modal, button, buttons, checkbox, primary, section_title, title};
use crate::text_input::TextInput;
use crate::theme::{MONO_FONT, Theme};
use crate::workspace::Workspace;

pub(crate) struct BugReport {
    pub title: Entity<TextInput>,
    pub include: Include,
    /// Read on the I/O runtime after the dialog opens.
    pub info: Option<ReportInfo>,
}

impl BugReport {
    fn info(&self) -> &ReportInfo {
        static EMPTY: std::sync::OnceLock<ReportInfo> = std::sync::OnceLock::new();
        self.info.as_ref().unwrap_or_else(|| EMPTY.get_or_init(ReportInfo::default))
    }

    fn body(&self) -> String {
        bug_report::body(self.info(), self.include)
    }
}

impl Workspace {
    pub(crate) fn report_bug(&mut self, _: &ReportBug, window: &mut Window, cx: &mut Context<Self>) {
        if self.ops.modal.is_some() {
            return;
        }
        let input =
            cx.new(|cx| TextInput::new("", 0..0, cx).with_placeholder("A short title, like “Copy stops at 99%”"));
        let report = BugReport { title: input, include: Include { system: true, log: false, crash: true }, info: None };
        let from = self.active_pane(window, cx);
        self.open_modal(Modal::BugReport(Box::new(report)), from, window, cx);
        let job = IoRuntime::spawn_blocking(bug_report::gather);
        cx.spawn(async move |this, cx| {
            let Ok(info) = job.await else { return };
            let _ = this.update(cx, |ws, cx| {
                if let Some(Modal::BugReport(r)) = &mut ws.ops.modal {
                    r.info = Some(info);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// "Open GitHub": the issue page, filled in, in the default browser.
    pub(crate) fn submit_bug_report(&mut self, report: BugReport, window: &mut Window, cx: &mut Context<Self>) {
        let title = report.title.read(cx).text().to_string();
        let url = bug_report::issue_url(&title, &report.body());
        if dusk_core::launch::open_web_page(&url) {
            tracing::info!("bug report page opened");
            self.close_modal(window, cx);
            self.toast("The issue is filled in on GitHub. Check it there, then press Create.", false, cx);
        } else {
            // Keep the dialog, so nothing typed is lost.
            self.ops.modal = Some(Modal::BugReport(Box::new(report)));
            self.toast("Couldn't open the browser.", true, cx);
            cx.notify();
        }
    }

    fn toggle_include(&mut self, which: fn(&mut Include) -> &mut bool, cx: &mut Context<Self>) {
        if let Some(Modal::BugReport(r)) = &mut self.ops.modal {
            let flag = which(&mut r.include);
            *flag = !*flag;
            cx.notify();
        }
    }

    pub(crate) fn render_bug_report(&self, r: &BugReport, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let info = r.info.as_ref();
        let log_lines = info.map_or(0, |i| i.log.len());
        let crash = info.and_then(|i| i.crash.as_ref());
        let preview: Vec<AnyElement> = match info {
            None => vec![div().text_color(theme.text_tertiary).child("Reading…").into_any_element()],
            Some(i) => {
                let added = bug_report::attachments(i, r.include);
                if added.trim().is_empty() {
                    vec![div().text_color(theme.text_tertiary).child("Nothing else is added.").into_any_element()]
                } else {
                    added
                        .trim_start()
                        .lines()
                        .map(|l| div().min_h(px(14.)).child(l.to_string()).into_any_element())
                        .collect()
                }
            }
        };
        div()
            .child(title("Report a Bug".into()))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_secondary)
                    .child("Fills in a new issue on GitHub. Nothing is sent until you submit it there."),
            )
            .child(r.title.clone())
            .child(section_title("Include", theme))
            .child(
                checkbox("bug-system", r.include.system, "Mac and app versions", theme)
                    .on_click(cx.listener(|ws, _: &ClickEvent, _, cx| ws.toggle_include(|i| &mut i.system, cx))),
            )
            .when(log_lines > 0, |d| {
                d.child(
                    checkbox(
                        "bug-log",
                        r.include.log,
                        format!("Recent warnings and errors from the log ({log_lines} lines)"),
                        theme,
                    )
                    .on_click(cx.listener(|ws, _: &ClickEvent, _, cx| ws.toggle_include(|i| &mut i.log, cx))),
                )
            })
            .when_some(crash, |d, c| {
                d.child(
                    checkbox("bug-crash", r.include.crash, format!("Summary of the crash on {}", c.when), theme)
                        .on_click(cx.listener(|ws, _: &ClickEvent, _, cx| ws.toggle_include(|i| &mut i.crash, cx))),
                )
            })
            .child(section_title("Added below what you write on GitHub", theme))
            .child(
                div()
                    .id("bug-preview")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.pane_bg)
                    .font_family(MONO_FONT)
                    .text_size(px(11.))
                    .text_color(theme.text_secondary)
                    .children(preview),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.text_tertiary)
                    .child("Your home folder is written as ~. Add a screenshot on GitHub if it helps."),
            )
            .child(buttons(vec![
                button("cancel", "Cancel", theme)
                    .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_cancel(&ModalCancel, w, cx)))
                    .into_any_element(),
                primary("ok", "Open GitHub", theme.accent, theme)
                    .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_confirm(&ModalConfirm, w, cx)))
                    .into_any_element(),
            ]))
    }
}
