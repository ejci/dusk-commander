//! The workspace side of the Dependency, Homebrew, Cleanup and Ports views (SPEC §2.11, M13):
//! opening them, the fact sheet for the row under the cursor in a Detail tab over the other
//! pane, and the actions that need the workspace — a package command typed into a terminal tab
//! (never run for the user), folders to the Trash through the transfer queue, and stopping a
//! process. The last two ask first.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dusk_core::IoRuntime;
use dusk_vfs::{DeletePolicy, LocalFs, VfsUri};
use gpui::{AppContext as _, Context, Entity, Focusable, WeakEntity, Window};

use crate::detail::DetailView;
use crate::info_detail::{InfoLines, InfoView};
use crate::pane::Pane;
use crate::tool_view::{Item, ToolEvent, ToolKind, ToolView};
use crate::workspace::Workspace;

#[derive(Default)]
pub(crate) struct ToolState {
    view: Option<WeakEntity<ToolView>>,
    detail: Option<WeakEntity<DetailView>>,
    had_detail: bool,
    /// Projects the user opted in to registry checks (`O`), for this session.
    registry: HashSet<PathBuf>,
    /// Processes sent `SIGTERM`: `k` again offers `SIGKILL`.
    terminated: HashSet<i32>,
    _info: Option<gpui::Task<()>>,
}

/// What a confirmed [`crate::ops::Modal::Confirm`] does.
pub(crate) enum Confirmed {
    Trash(Vec<PathBuf>, WeakEntity<ToolView>),
    Signal { pid: i32, name: String, kill: bool, view: WeakEntity<ToolView> },
}

impl Workspace {
    pub(crate) fn open_tool(&mut self, kind: ToolKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_open() {
            return;
        }
        let pane = self.active_pane(window, cx);
        if let Some(view) = pane.read(cx).tool_view().cloned()
            && view.read(cx).kind() == kind
        {
            view.update(cx, |v, cx| v.reload(cx));
            window.focus(&view.focus_handle(cx));
            return;
        }
        let local = pane.read(cx).location().local_path().map(Path::to_path_buf);
        let dir = match (kind, local) {
            (_, Some(dir)) => dir,
            (ToolKind::Brew | ToolKind::Ports, None) => dusk_projects::home_dir().unwrap_or_else(|| "/".into()),
            (_, None) => {
                self.toast(format!("The {} view works in folders on this Mac.", kind.title()), true, cx);
                return;
            }
        };
        let opted_in = kind == ToolKind::Deps && self.tools.registry.iter().any(|r| dir.starts_with(r));
        let engines = (kind == ToolKind::Ports).then(|| self.docker.backends.engines().clone());
        let view = cx.new(|cx| ToolView::new(kind, dir, engines, cx));
        if opted_in {
            view.update(cx, |v, cx| v.check_when_loaded(cx));
        }
        cx.subscribe_in(&view, window, |ws, view, event: &ToolEvent, window, cx| {
            ws.tool_event(view.clone(), event, window, cx);
        })
        .detach();
        self.close_details(window, cx);
        pane.update(cx, |p, cx| p.open_tool_view(view.clone(), cx));
        self.tools.view = Some(view.downgrade());
        self.tools.detail = None;
        self.tools.had_detail = false;
        window.focus(&view.focus_handle(cx));
        cx.notify();
    }

    fn tool_host(&self, view: &Entity<ToolView>, cx: &Context<Self>) -> Option<Entity<Pane>> {
        [self.left.clone(), self.right.clone()].into_iter().find(|p| p.read(cx).tool_view() == Some(view))
    }

    /// The Detail tab over the other pane, made if needed; `None` when the user closed it
    /// (and `open` isn't set) or something else is shown there.
    fn tool_detail(
        &mut self,
        view: &Entity<ToolView>,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Option<Entity<DetailView>> {
        let host = self.tool_host(view, cx)?;
        let other = self.other(&host);
        let ours = self.tools.detail.as_ref().and_then(|d| d.upgrade());
        let shown = other.read(cx).detail().cloned();
        if let (Some(d), Some(s)) = (&ours, &shown)
            && d == s
        {
            return ours;
        }
        if !open && (shown.is_some() || self.tools.had_detail) {
            return None;
        }
        let fs = host.read(cx).fs();
        let detail = cx.new(|cx| DetailView::new(fs, cx));
        other.update(cx, |p, cx| p.set_detail(Some(detail.clone()), cx));
        self.tools.detail = Some(detail.downgrade());
        self.tools.had_detail = true;
        Some(detail)
    }

    fn tool_event(&mut self, view: Entity<ToolView>, event: &ToolEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ToolEvent::Show { item, open } => {
                let Some(detail) = self.tool_detail(&view, *open, cx) else { return };
                let info = cx.new(|_| InfoView::loading(item_title(item)));
                detail.update(cx, |d, cx| d.show_info(info.clone(), cx));
                let item = (**item).clone();
                let job = IoRuntime::spawn_blocking(move || info_for(&item));
                self.tools._info = Some(cx.spawn(async move |_, cx| {
                    let Ok((title, lines)) = job.await else { return };
                    let _ = info.update(cx, |v, cx| v.set(title, lines, cx));
                }));
            }
            ToolEvent::Open(path) => {
                let Some(host) = self.tool_host(&view, cx) else { return };
                let folder = VfsUri::local(path.as_path());
                self.close_details(window, cx);
                host.update(cx, |p, cx| {
                    p.close_tool_view(cx);
                    p.navigate(folder, None, cx);
                });
                window.focus(&host.focus_handle(cx));
            }
            ToolEvent::Command { dir, argv } => {
                self.open_prefilled_terminal(dir.clone(), argv, window, cx);
            }
            ToolEvent::CheckedRegistry(root) => {
                self.tools.registry.insert(root.clone());
            }
            ToolEvent::Trash(items) => {
                let Some(host) = self.tool_host(&view, cx) else { return };
                let total: u64 = items.iter().map(|(_, s)| s).sum();
                let names: Vec<String> = items
                    .iter()
                    .take(4)
                    .map(|(p, _)| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                    .collect();
                let more = if items.len() > 4 { format!(" and {} more", items.len() - 4) } else { String::new() };
                let what =
                    if items.len() == 1 { "this folder".to_string() } else { format!("{} folders", items.len()) };
                let modal = crate::ops::Modal::Confirm {
                    title: format!("Move {what} ({}) to the Trash?", crate::format::size(total)),
                    body: format!(
                        "{}{more}. Build tools and package managers make them again when they're needed; until then the project may not build or run. Undo or the Trash puts them back.",
                        names.join(", ")
                    ),
                    button: "Move to Trash".into(),
                    action: Confirmed::Trash(items.iter().map(|(p, _)| p.clone()).collect(), view.downgrade()),
                };
                self.open_modal(modal, host, window, cx);
            }
            ToolEvent::Signal { pid, name } => {
                let Some(host) = self.tool_host(&view, cx) else { return };
                let kill = self.tools.terminated.contains(pid) && dusk_core::ports::alive(*pid);
                let (title, body, button) = if kill {
                    (
                        format!("Force {name} ({pid}) to quit?"),
                        "It didn't stop when asked. Forcing it to quit (SIGKILL) gives it no chance to save or clean up.".to_string(),
                        "Force Quit",
                    )
                } else {
                    (
                        format!("Stop {name} ({pid})?"),
                        "The process is asked to quit (SIGTERM). Unsaved work in it may be lost.".to_string(),
                        "Stop Process",
                    )
                };
                let modal = crate::ops::Modal::Confirm {
                    title,
                    body,
                    button: button.into(),
                    action: Confirmed::Signal { pid: *pid, name: name.clone(), kill, view: view.downgrade() },
                };
                self.open_modal(modal, host, window, cx);
            }
        }
    }

    pub(crate) fn tool_confirmed(&mut self, action: Confirmed, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Confirmed::Trash(paths, view) => {
                let title = if paths.len() == 1 {
                    let name = paths[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    format!("Moving {name} to the Trash")
                } else {
                    format!("Moving {} build folders to the Trash", paths.len())
                };
                tracing::info!(folders = paths.len(), "build-folder cleanup");
                let uris = paths.iter().map(|p| VfsUri::local(p.as_path())).collect();
                self.start_delete(Arc::new(LocalFs::new()), uris, DeletePolicy::Trash, title, window, cx);
                let _ = view.update(cx, |v, cx| v.forget(&paths, cx));
            }
            Confirmed::Signal { pid, name, kill, view } => {
                tracing::info!(pid, kill, "stopping a process");
                if let Err(e) = dusk_core::ports::signal(pid, kill) {
                    self.toast(format!("Couldn't stop {name}: {e}"), true, cx);
                    return;
                }
                if !kill {
                    self.tools.terminated.insert(pid);
                }
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
                    let alive = dusk_core::ports::alive(pid);
                    let _ = this.update(cx, |ws, cx| {
                        if !alive {
                            ws.tools.terminated.remove(&pid);
                            ws.toast(format!("{name} stopped."), false, cx);
                        } else if !kill {
                            ws.toast(format!("{name} is still running. Press K again to force it to quit."), true, cx);
                        } else {
                            ws.toast(format!("{name} is still running."), true, cx);
                        }
                    });
                    let _ = view.update(cx, |v, cx| v.reload(cx));
                })
                .detach();
            }
        }
    }

    /// Closes the view's Detail tab once its view isn't shown any more.
    pub(crate) fn tool_pane_changed(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.tools.view.as_ref().and_then(|v| v.upgrade()) else {
            self.tools.view = None;
            return;
        };
        if self.tool_host(&view, cx).is_some() {
            return;
        }
        if ![&self.left, &self.right].iter().any(|p| p.read(cx).holds_tool_view(&view)) {
            self.tools.view = None;
        }
        let Some(detail) = self.tools.detail.take().and_then(|d| d.upgrade()) else { return };
        for pane in [self.left.clone(), self.right.clone()] {
            if pane.read(cx).detail() == Some(&detail) {
                pane.update(cx, |p, cx| p.set_detail(None, cx));
            }
        }
        self.tools.had_detail = false;
    }
}

fn item_title(item: &Item) -> String {
    match item {
        Item::Dep(d) => d.name.clone(),
        Item::Brew(b) => b.name.clone(),
        Item::Clean(c) => c.path.display().to_string(),
        Item::Port(l) => format!("Port {} · {}", l.port, l.process),
    }
}

fn unix_date(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// The fact sheet for a row. Blocking (reads the package, sizes folders, asks `ps`/`lsof`).
fn info_for(item: &Item) -> (String, InfoLines) {
    let mut l = InfoLines::default();
    let title = item_title(item);
    match item {
        Item::Dep(d) => {
            l.fact("Declared", &d.declared)
                .fact("Locked", d.locked.clone().unwrap_or_else(|| "not in the lockfile".into()))
                .fact("Installed", d.installed.clone().unwrap_or_else(|| "not installed".into()))
                .fact("State", d.state.label())
                .fact("Manager", &d.manager)
                .fact("Declared in", format!("{}:{}", d.manifest.display(), d.line + 1));
            let info = dusk_projects::deps::package_info(d);
            l.fact("Description", info.description.unwrap_or_default())
                .fact("License", info.license.unwrap_or_default())
                .fact("Homepage", info.homepage.unwrap_or_default());
            if let Some(size) = info.size {
                l.fact("Size on disk", crate::format::size(size));
            }
            if let Some(p) = &d.path {
                l.fact("Folder", p.display().to_string());
            }
            match info.readme {
                Some((name, text)) => {
                    l.heading(name).text(&text);
                }
                None if d.path.is_none() => {
                    l.heading("Readme").note("Not installed here, so there's no README to show.");
                }
                None => {}
            }
        }
        Item::Brew(b) => {
            let kind = if b.kind == dusk_projects::brew::BrewKind::Cask { "cask" } else { "formula" };
            let why = if b.on_request {
                "on request"
            } else if b.as_dependency {
                "as a dependency"
            } else {
                "–"
            };
            l.fact("Kind", kind)
                .fact("Installed", b.versions.join(", "))
                .fact("Latest known", b.latest.clone().unwrap_or_default())
                .fact("Outdated", if b.outdated() { "yes" } else { "no" })
                .fact("Installed", why)
                .fact("Description", b.desc.clone().unwrap_or_default())
                .fact("Homepage", b.homepage.clone().unwrap_or_default())
                .fact("License", b.license.clone().unwrap_or_default())
                .fact("Tap", b.tap.clone().unwrap_or_default())
                .fact("Installed on", b.time.map(unix_date).unwrap_or_default())
                .fact("Size on disk", crate::format::size(b.disk_usage()))
                .fact("Folder", b.path.display().to_string());
            for app in &b.apps {
                l.fact("App", app.display().to_string());
            }
            if b.auto_updates {
                l.note("This app updates itself, so Homebrew doesn't count it as outdated.");
            }
            if !b.dependencies.is_empty() {
                l.heading(format!("Depends on ({})", b.dependencies.len())).text(&b.dependencies.join(", "));
            }
            if !b.used_by.is_empty() {
                l.heading(format!("Used by ({})", b.used_by.len())).text(&b.used_by.join(", "));
            }
            if let Some(c) = &b.caveats {
                l.heading("Caveats").text(c);
            }
            l.heading("Source").note(
                "From Homebrew's install receipts and its cached package index (as of the last brew update); nothing was run.",
            );
        }
        Item::Clean(c) => {
            l.fact("Folder", c.path.display().to_string())
                .fact("Belongs to", &c.owner)
                .fact("Size on disk", crate::format::size(c.size))
                .fact(
                    "Last changed",
                    c.modified
                        .map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_default(),
                );
            l.heading("Cleanup").note(if c.cache {
                "A cache macOS developer tools refill as needed. Moving it to the Trash frees the space; Undo or the Trash puts it back."
            } else {
                "Build output or downloaded dependencies, made again by the next build or install. It goes to the Trash through the transfer queue; Undo or the Trash puts it back."
            });
        }
        Item::Port(p) => {
            l.fact("Port", format!("{}{}", p.port, if p.udp { " (UDP)" } else { " (TCP)" }))
                .fact("Address", if p.address == "*" { "all interfaces".to_string() } else { p.address.clone() })
                .fact("Process", format!("{} ({})", p.process, p.pid))
                .fact("User", &p.user)
                .fact("Folder", p.cwd.as_ref().map(|c| c.display().to_string()).unwrap_or_default());
            let (chain, sockets) = dusk_core::ports::details(p.pid);
            if let Some(me) = chain.first() {
                l.heading("Command line").text(&me.command);
            }
            if chain.len() > 1 {
                l.heading("Started by");
                // Only the start of each parent's command: a launcher's line can run to pages.
                const MAX: usize = 300;
                for parent in chain.iter().skip(1) {
                    let cmd = &parent.command;
                    let cmd = match cmd.char_indices().nth(MAX) {
                        Some((cut, _)) => format!("{} …", &cmd[..cut]),
                        None => cmd.clone(),
                    };
                    l.text(&format!("{:>6}  {cmd}", parent.pid));
                }
            }
            if !sockets.is_empty() {
                l.heading(format!("Open sockets ({})", sockets.len()));
                for s in &sockets {
                    l.text(s);
                }
            }
        }
    }
    (title, l)
}
