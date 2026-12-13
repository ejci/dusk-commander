//! Terminal tabs in the bottom drawer (SPEC §2.6, M11): `Ctrl+\`` shows the drawer and its
//! terminal (starting one in the active pane's folder if there is none), `Ctrl+Shift+\`` adds
//! another. With `terminal.follow_pane`, the pane follows the shell's `cd` and the shell follows
//! the pane — but only while it waits at an empty prompt; otherwise a "Go to Pane Folder"
//! button offers it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    AnyElement, ClickEvent, Context, Entity, EntityId, Focusable, SharedString, Subscription, Window, div, prelude::*,
    px,
};

use crate::actions::*;
use crate::config::AppConfig;
use crate::ops::button;
use crate::pane::Pane;
use crate::terminal::{TermViewEvent, TerminalView};
use crate::theme::Ellipsis;
use crate::theme::Theme;
use crate::workspace::Workspace;

/// Terminal tabs kept at once.
const MAX_TERMINALS: usize = 12;

pub(crate) struct TermTab {
    pub id: u64,
    pub view: Entity<TerminalView>,
    /// Asked to close while a program runs: the header asks to confirm.
    confirm_close: bool,
    _sub: Subscription,
}

#[derive(Default)]
pub(crate) struct TermState {
    pub tabs: Vec<TermTab>,
    /// The terminal shown in the drawer (`None`: Tasks or a command run).
    pub shown: Option<u64>,
    next_id: u64,
    /// The pane the terminal follows (the last file pane with focus).
    pane: Option<EntityId>,
    /// The folder last seen in that pane, so only real changes are followed.
    pane_dir: Option<PathBuf>,
    /// While the drawer shows a terminal, its folder is checked now and then (shells without
    /// OSC 7).
    poll: Option<gpui::Task<()>>,
}

impl Workspace {
    fn shown_terminal(&self) -> Option<&TermTab> {
        let id = self.term.shown?;
        self.term.tabs.iter().find(|t| t.id == id)
    }

    /// The file pane the terminal pairs with: the focused one, else the one last focused.
    fn terminal_pane(&self, window: &Window, cx: &Context<Self>) -> Entity<Pane> {
        for pane in [&self.left, &self.right] {
            if pane.focus_handle(cx).contains_focused(window, cx) {
                return pane.clone();
            }
        }
        match self.term.pane {
            Some(id) if id == self.right.entity_id() => self.right.clone(),
            _ => self.left.clone(),
        }
    }

    /// The local folder a pane shows (`None` for remote, archive or view locations).
    fn pane_folder(pane: &Entity<Pane>, cx: &Context<Self>) -> Option<PathBuf> {
        let p = pane.read(cx);
        if p.docker().is_some() || p.git_view().is_some() {
            return None;
        }
        p.location().local_path().map(Path::to_path_buf)
    }

    /// `Ctrl+\``: show the drawer's terminal and focus it; from the terminal, back to the pane
    /// (the drawer closes).
    pub(crate) fn toggle_drawer(&mut self, _: &ToggleDrawer, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown_terminal().is_some();
        let focused_terminal = self.shown_terminal().is_some_and(|t| t.view.focus_handle(cx).is_focused(window));
        if self.ops.drawer_open && (focused_terminal || !shown) {
            self.ops.drawer_open = false;
            let pane = self.terminal_pane(window, cx);
            window.focus(&pane.focus_handle(cx));
            cx.notify();
            return;
        }
        self.remember_pane(window, cx);
        self.ops.drawer_open = true;
        // A command run that was shown stays shown; otherwise the drawer opens on a terminal.
        if !shown && !self.runner_tab_shown() {
            if self.term.tabs.is_empty() {
                self.new_terminal_tab(window, cx);
            } else {
                self.term.shown = self.term.tabs.last().map(|t| t.id);
            }
        }
        if let Some(t) = self.shown_terminal() {
            window.focus(&t.view.focus_handle(cx));
        }
        self.start_terminal_poll(cx);
        cx.notify();
    }

    /// The task pill and "View: Show/Hide Tasks": the drawer on its Tasks tab (transfers and
    /// errors); again, when it already shows them, closes the drawer.
    pub(crate) fn show_tasks(&mut self, _: &ShowTasks, window: &mut Window, cx: &mut Context<Self>) {
        let on_tasks = self.ops.drawer_open && self.term.shown.is_none() && self.runner.shown.is_none();
        if on_tasks {
            self.ops.drawer_open = false;
            let pane = self.terminal_pane(window, cx);
            window.focus(&pane.focus_handle(cx));
        } else {
            self.remember_pane(window, cx);
            self.ops.drawer_open = true;
            self.term.shown = None;
            self.runner.shown = None;
        }
        cx.notify();
    }

    /// `Ctrl+Shift+\``: a new terminal tab in the active pane's folder.
    pub(crate) fn new_terminal(&mut self, _: &NewTerminal, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_pane(window, cx);
        self.ops.drawer_open = true;
        self.new_terminal_tab(window, cx);
        cx.notify();
    }

    fn remember_pane(&mut self, window: &Window, cx: &Context<Self>) {
        let pane = self.terminal_pane(window, cx);
        self.term.pane = Some(pane.entity_id());
        self.term.pane_dir = Self::pane_folder(&pane, cx);
    }

    fn new_terminal_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.terminal_pane(window, cx);
        let dir = Self::pane_folder(&pane, cx).unwrap_or_else(crate::jump::home);
        self.open_terminal_tab(dir, None, None, window, cx);
    }

    /// A terminal tab running the shell (or `argv`, named `name`) in `dir`, shown and focused.
    pub(crate) fn open_terminal_tab(
        &mut self,
        dir: PathBuf,
        argv: Option<Vec<std::ffi::OsString>>,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.make_room_for_terminal(cx) {
            return;
        }
        let view = cx.new(|cx| TerminalView::new(dir, argv, name, cx));
        self.add_terminal_tab(view, window, cx);
    }

    /// A shell in `dir` with `argv` typed at its prompt, shell-quoted, not run: the user
    /// reads it and presses Return (package changes, SPEC §2.11).
    pub(crate) fn open_prefilled_terminal(
        &mut self,
        dir: PathBuf,
        argv: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.make_room_for_terminal(cx) {
            return;
        }
        let line = dusk_projects::command_line(argv);
        tracing::info!(command = %line, "pre-filled a package command in a terminal");
        let view = cx.new(|cx| TerminalView::new(dir, None, None, cx).with_input(line, cx));
        self.add_terminal_tab(view, window, cx);
    }

    /// At most [`MAX_TERMINALS`]: drops the oldest one whose program has ended, else refuses.
    fn make_room_for_terminal(&mut self, cx: &mut Context<Self>) -> bool {
        if self.term.tabs.len() < MAX_TERMINALS {
            return true;
        }
        match self.term.tabs.iter().position(|t| !t.view.read(cx).running()) {
            Some(ix) => {
                self.term.tabs.remove(ix);
                true
            }
            None => {
                self.toast(format!("{MAX_TERMINALS} terminals are open: close one first."), true, cx);
                false
            }
        }
    }

    /// A shell in a container (`e` in the Docker view), in a new drawer tab.
    pub(crate) fn open_container_terminal(
        &mut self,
        engines: std::sync::Arc<dusk_docker::Engines>,
        engine: String,
        container: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.make_room_for_terminal(cx) {
            return;
        }
        let view = cx.new(|cx| TerminalView::new_container(engines, engine, container, name, cx));
        self.add_terminal_tab(view, window, cx);
    }

    fn add_terminal_tab(&mut self, view: Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        self.term.next_id += 1;
        let id = self.term.next_id;
        let sub = cx.subscribe_in(&view, window, move |ws, _, event: &TermViewEvent, window, cx| match event {
            TermViewEvent::Cwd(dir) => ws.terminal_moved(id, dir.clone(), window, cx),
            TermViewEvent::Changed => cx.notify(),
        });
        self.term.tabs.push(TermTab { id, view: view.clone(), confirm_close: false, _sub: sub });
        self.term.shown = Some(id);
        self.ops.drawer_open = true;
        window.focus(&view.focus_handle(cx));
        self.start_terminal_poll(cx);
        cx.notify();
    }

    /// The shell went to `dir`: the paired pane follows (when it shows a local folder).
    fn terminal_moved(&mut self, id: u64, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if !AppConfig::config(cx).terminal.follow_pane || self.term.shown != Some(id) {
            return;
        }
        let pane = self.terminal_pane(window, cx);
        let Some(current) = Self::pane_folder(&pane, cx) else { return };
        if same_dir(&current, &dir) {
            return;
        }
        self.term.pane_dir = Some(dir.clone());
        pane.update(cx, |p, cx| p.navigate(dusk_vfs::VfsUri::local(dir.as_path()), None, cx));
    }

    /// Called whenever a pane changes: if the paired pane moved to another folder, the shown
    /// terminal follows (only at an empty prompt).
    pub(crate) fn terminal_pane_changed(&mut self, pane: &Entity<Pane>, window: &mut Window, cx: &mut Context<Self>) {
        if pane.focus_handle(cx).contains_focused(window, cx) {
            self.term.pane = Some(pane.entity_id());
        }
        if self.term.pane.is_some_and(|id| id != pane.entity_id()) {
            return;
        }
        let Some(dir) = Self::pane_folder(pane, cx) else { return };
        if self.term.pane_dir.as_ref().is_some_and(|d| same_dir(d, &dir)) {
            return;
        }
        self.term.pane_dir = Some(dir.clone());
        if !AppConfig::config(cx).terminal.follow_pane || !self.ops.drawer_open {
            return;
        }
        let Some(tab) = self.shown_terminal() else { return };
        let view = tab.view.clone();
        view.update(cx, |v, _| {
            let behind = v.cwd.as_ref().is_none_or(|c| !same_dir(c, &dir));
            if behind && v.idle_now() {
                v.cd(&dir);
            }
        });
        cx.notify();
    }

    /// "Go to Pane Folder": `cd` there even though the prompt wasn't idle (only offered at a
    /// shell prompt; a running program would receive it as input).
    fn terminal_go_to_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.terminal_pane(window, cx);
        let Some(dir) = Self::pane_folder(&pane, cx) else { return };
        let Some(tab) = self.shown_terminal() else { return };
        let view = tab.view.clone();
        view.update(cx, |v, cx| {
            // Ctrl+U clears what was typed so the cd runs alone.
            if !v.busy_now() {
                v.cd_after_clearing(&dir, cx);
            }
        });
        window.focus(&view.focus_handle(cx));
        cx.notify();
    }

    /// "Show in Pane": the paired pane goes to the shell's folder.
    fn terminal_show_in_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.shown_terminal().and_then(|t| t.view.read(cx).cwd.clone()) else { return };
        let pane = self.terminal_pane(window, cx);
        self.term.pane_dir = Some(dir.clone());
        pane.update(cx, |p, cx| p.navigate(dusk_vfs::VfsUri::local(dir.as_path()), None, cx));
    }

    fn close_terminal(&mut self, id: u64, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.term.tabs.iter().position(|t| t.id == id) else { return };
        if !force && self.term.tabs[ix].view.read(cx).busy_now() {
            self.term.tabs[ix].confirm_close = true;
            self.term.shown = Some(id);
            cx.notify();
            return;
        }
        let was_focused = self.term.tabs[ix].view.focus_handle(cx).is_focused(window);
        self.term.tabs.remove(ix); // dropping the view hangs up its program
        if self.term.shown == Some(id) {
            self.term.shown = self.term.tabs.get(ix.min(self.term.tabs.len().saturating_sub(1))).map(|t| t.id);
        }
        match self.shown_terminal() {
            Some(t) if was_focused => window.focus(&t.view.focus_handle(cx)),
            _ if was_focused => {
                let pane = self.terminal_pane(window, cx);
                window.focus(&pane.focus_handle(cx));
            }
            _ => {}
        }
        cx.notify();
    }

    /// `Cmd+W` in a terminal: closes its tab (asking first if a program runs).
    pub(crate) fn close_terminal_tab(&mut self, _: &CloseTerminal, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.term.shown {
            self.close_terminal(id, false, window, cx);
        }
    }

    /// Shells without OSC 7 are asked for their folder twice a second while shown.
    fn start_terminal_poll(&mut self, cx: &mut Context<Self>) {
        if self.term.poll.is_some() {
            return;
        }
        self.term.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let keep = this.update(cx, |ws, cx| {
                    if ws.term.tabs.is_empty() {
                        ws.term.poll = None;
                        return false;
                    }
                    if ws.ops.drawer_open
                        && let Some(t) = ws.shown_terminal()
                    {
                        t.view.clone().update(cx, |v, cx| v.refresh_status(true, cx));
                    }
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Terminal tabs for the drawer's tab strip, and the "+" button.
    pub(crate) fn render_terminal_tabs(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out: Vec<AnyElement> = Vec::new();
        for t in &self.term.tabs {
            let id = t.id;
            let v = t.view.read(cx);
            let active = self.term.shown == Some(id);
            let (mark, color) = match (&v.exited, &v.error, v.busy()) {
                (_, Some(_), _) => ("✕", theme.danger),
                (Some(Some(0)), ..) => ("✓", theme.text_tertiary),
                (Some(_), ..) => ("✕", theme.text_tertiary),
                (None, None, true) => ("●", theme.accent),
                _ => ("", theme.text_tertiary),
            };
            out.push(
                div()
                    .id(SharedString::from(format!("term-tab-{id}")))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h(px(22.))
                    .max_w(px(200.))
                    .rounded(px(4.))
                    .text_size(px(11.))
                    .when(active, |d| d.bg(theme.marked_bg).text_color(theme.marked_text))
                    .when(!active, |d| d.text_color(theme.text_secondary).hover(|s| s.bg(theme.hover_bg)))
                    .child(div().text_color(theme.text_tertiary).child("›_"))
                    .child(div().min_w_0().ellipsis().child(v.label()))
                    .when(!mark.is_empty(), |d| d.child(div().text_color(color).child(mark)))
                    .child(
                        div()
                            .id(SharedString::from(format!("term-close-{id}")))
                            .px_0p5()
                            .text_color(theme.text_tertiary)
                            .hover(|s| s.text_color(theme.text))
                            .child("×")
                            .on_click(cx.listener(move |ws, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                ws.close_terminal(id, false, window, cx);
                            })),
                    )
                    .on_click(cx.listener(move |ws, _: &ClickEvent, window, cx| {
                        ws.term.shown = Some(id);
                        if let Some(t) = ws.shown_terminal() {
                            window.focus(&t.view.focus_handle(cx));
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        out.push(
            div()
                .id("term-new")
                .px_1p5()
                .h(px(22.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .text_size(px(13.))
                .text_color(theme.text_secondary)
                .hover(|s| s.bg(theme.hover_bg).text_color(theme.text))
                .child("+")
                .on_click(cx.listener(|ws, _: &ClickEvent, window, cx| ws.new_terminal(&NewTerminal, window, cx)))
                .into_any_element(),
        );
        out
    }

    /// The shown terminal with its header (folder, follow state, actions).
    pub(crate) fn render_terminal(&self, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tab = self.shown_terminal()?;
        let id = tab.id;
        let v = tab.view.read(cx);
        let home = crate::jump::home();
        let folder: SharedString = match (&v.cwd, &v.name) {
            (Some(d), _) => crate::jump::pretty(&dusk_vfs::VfsUri::local(d.as_path()), &home).into(),
            (None, Some(name)) => name.clone(),
            (None, None) => SharedString::default(),
        };
        let pane = self.terminal_pane(window, cx);
        let pane_dir = Self::pane_folder(&pane, cx);
        let follow = AppConfig::config(cx).terminal.follow_pane;
        let apart = v.name.is_none()
            && v.exited.is_none()
            && match (&pane_dir, &v.cwd) {
                (Some(p), Some(c)) => !same_dir(p, c),
                _ => false,
            };
        let status: Option<SharedString> = match (&v.exited, &v.error) {
            (_, Some(e)) => Some(e.clone()),
            (Some(Some(code)), _) => Some(format!("Ended (exit code {code})").into()),
            (Some(None), _) => Some("Ended".into()),
            _ if v.busy() => Some("Running".into()),
            _ => None,
        };
        let ended = v.exited.is_some() || v.error.is_some();
        let busy = v.busy();
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_0p5()
            .text_size(px(11.))
            .child(div().flex_1().min_w_0().ellipsis().text_color(theme.text_tertiary).child(folder))
            .children(status.map(|s| div().text_color(theme.text_secondary).child(s)))
            .when(apart && pane_dir.is_some() && !busy, |d| {
                d.child(
                    button("term-go-pane", "Go to Pane Folder", theme)
                        .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.terminal_go_to_pane(w, cx))),
                )
            })
            .when(apart && !follow, |d| {
                d.child(
                    button("term-show-pane", "Show in Pane", theme)
                        .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.terminal_show_in_pane(w, cx))),
                )
            })
            .when(ended, |d| {
                let dir = v.cwd.clone().unwrap_or_else(crate::jump::home);
                d.child(button("term-restart", "New Shell Here", theme).on_click(cx.listener(
                    move |ws, _: &ClickEvent, w, cx| {
                        ws.close_terminal(id, true, w, cx);
                        ws.open_terminal_tab(dir.clone(), None, None, w, cx);
                    },
                )))
            });
        let confirm = tab.confirm_close.then(|| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .mx_2()
                .mb_1()
                .px_2()
                .py_1()
                .rounded(px(4.))
                .bg(theme.marked_bg)
                .text_color(theme.warning_text)
                .child(div().flex_1().child("A program is still running in this terminal. Closing ends it."))
                .child(button("term-close-cancel", "Keep", theme).on_click(cx.listener(
                    move |ws, _: &ClickEvent, _, cx| {
                        if let Some(t) = ws.term.tabs.iter_mut().find(|t| t.id == id) {
                            t.confirm_close = false;
                        }
                        cx.notify();
                    },
                )))
                .child(
                    button("term-close-confirm", "Close Anyway", theme)
                        .on_click(cx.listener(move |ws, _: &ClickEvent, w, cx| ws.close_terminal(id, true, w, cx))),
                )
        });
        Some(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(header)
                .children(confirm)
                .child(div().flex_1().min_h_0().flex().child(tab.view.clone()))
                .into_any_element(),
        )
    }
}

/// Paths as written (no file-system lookups here); a trailing `/` doesn't count.
fn same_dir(a: &Path, b: &Path) -> bool {
    a.components().eq(b.components())
}
