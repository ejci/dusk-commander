//! The workspace side of the Scripts view (SPEC §2.11, M13): opening it (`Cmd+K P`, the
//! project badge), the task definition under the cursor in a Detail tab over the other pane,
//! Show in Folder, and running a task the user picked — in the drawer's command runner, or in
//! a terminal tab. Tasks go through the user's login shell (`dusk_projects::through_login_shell`)
//! so `pnpm`, `cargo` and version-managed tools are found as in Terminal; the task's argv is
//! passed as arguments, never pasted into a command string.

use std::path::{Path, PathBuf};

use dusk_vfs::{VfsPath, VfsUri};
use gpui::{AppContext as _, Context, Entity, Focusable, WeakEntity, Window};

use crate::actions::*;
use crate::config::AppConfig;
use crate::detail::DetailView;
use crate::pane::Pane;
use crate::scripts_view::{ScriptsEvent, ScriptsView};
use crate::workspace::Workspace;

#[derive(Default)]
pub(crate) struct ScriptsState {
    view: Option<WeakEntity<ScriptsView>>,
    detail: Option<WeakEntity<DetailView>>,
    had_detail: bool,
}

impl Workspace {
    pub(crate) fn open_scripts(&mut self, _: &OpenScripts, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_open() {
            return;
        }
        let pane = self.active_pane(window, cx);
        if let Some(view) = pane.read(cx).scripts_view().cloned() {
            view.update(cx, |v, cx| v.reload(cx));
            window.focus(&view.focus_handle(cx));
            return;
        }
        let Some(dir) = pane.read(cx).location().local_path().map(Path::to_path_buf) else {
            self.toast("The Scripts view works in folders on this Mac.", true, cx);
            return;
        };
        let view = cx.new(|cx| ScriptsView::new(dir, cx));
        cx.subscribe_in(&view, window, |ws, view, event: &ScriptsEvent, window, cx| {
            ws.scripts_event(view.clone(), event, window, cx);
        })
        .detach();
        self.close_details(window, cx);
        pane.update(cx, |p, cx| p.open_scripts_view(view.clone(), cx));
        self.scripts.view = Some(view.downgrade());
        self.scripts.detail = None;
        self.scripts.had_detail = false;
        window.focus(&view.focus_handle(cx));
        cx.notify();
    }

    fn scripts_host(&self, view: &Entity<ScriptsView>, cx: &Context<Self>) -> Option<Entity<Pane>> {
        [self.left.clone(), self.right.clone()].into_iter().find(|p| p.read(cx).scripts_view() == Some(view))
    }

    /// The Detail tab over the other pane, made if needed; `None` when the user closed it
    /// (and `open` isn't set) or something else is shown there.
    fn scripts_detail(
        &mut self,
        view: &Entity<ScriptsView>,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Option<Entity<DetailView>> {
        let host = self.scripts_host(view, cx)?;
        let other = self.other(&host);
        let ours = self.scripts.detail.as_ref().and_then(|d| d.upgrade());
        let shown = other.read(cx).detail().cloned();
        if let (Some(d), Some(s)) = (&ours, &shown)
            && d == s
        {
            return ours;
        }
        if !open && (shown.is_some() || self.scripts.had_detail) {
            return None;
        }
        let fs = host.read(cx).fs();
        let detail = cx.new(|cx| DetailView::new(fs, cx));
        other.update(cx, |p, cx| p.set_detail(Some(detail.clone()), cx));
        self.scripts.detail = Some(detail.downgrade());
        self.scripts.had_detail = true;
        Some(detail)
    }

    fn scripts_event(
        &mut self,
        view: Entity<ScriptsView>,
        event: &ScriptsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ScriptsEvent::Show { file, line, open } => {
                let Some(detail) = self.scripts_detail(&view, *open, cx) else { return };
                let fs = detail.read(cx).fs();
                let uri = VfsUri::local(file.as_path());
                let line = Some(line + 1);
                detail.update(cx, |d, cx| d.show_at(fs, Some(uri), line, cx));
            }
            ScriptsEvent::Reveal(path) => {
                let Some(host) = self.scripts_host(&view, cx) else { return };
                let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return };
                let folder = VfsUri::local(dir);
                let name = VfsPath::from(Path::new(name));
                self.close_details(window, cx);
                host.update(cx, |p, cx| {
                    p.close_scripts_view(cx);
                    if p.location() == &folder {
                        p.refresh(Some(name), cx);
                    } else {
                        p.navigate(folder, Some(name), cx);
                    }
                });
                window.focus(&host.focus_handle(cx));
            }
            ScriptsEvent::Run { task, root, terminal } => {
                self.run_project_task(task.argv.clone(), root.clone(), *terminal, window, cx);
            }
        }
    }

    /// Runs a task the user picked (SPEC §2.11: never on navigation, never a package change).
    fn run_project_task(
        &mut self,
        argv: Vec<String>,
        root: PathBuf,
        terminal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shell = AppConfig::config(cx).terminal.shell.trim().to_string();
        let shell = Some(PathBuf::from(shell)).filter(|p| !p.as_os_str().is_empty());
        let wrapped = dusk_projects::through_login_shell(&argv, shell.as_deref());
        let name = dusk_projects::command_line(&argv);
        tracing::info!(task = %name, "running a project task");
        if terminal {
            self.open_terminal_tab(root, Some(wrapped), Some(name), window, cx);
        } else {
            self.start_run(name, wrapped, root, cx);
        }
    }

    /// Closes the Scripts view's Detail tab once its view isn't shown any more.
    pub(crate) fn scripts_pane_changed(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.scripts.view.as_ref().and_then(|v| v.upgrade()) else {
            self.scripts.view = None;
            return;
        };
        if self.scripts_host(&view, cx).is_some() {
            return;
        }
        if ![&self.left, &self.right].iter().any(|p| p.read(cx).holds_scripts_view(&view)) {
            self.scripts.view = None;
        }
        let Some(detail) = self.scripts.detail.take().and_then(|d| d.upgrade()) else { return };
        for pane in [self.left.clone(), self.right.clone()] {
            if pane.read(cx).detail() == Some(&detail) {
                pane.update(cx, |p, cx| p.set_detail(None, cx));
            }
        }
        self.scripts.had_detail = false;
    }
}
