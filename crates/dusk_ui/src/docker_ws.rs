//! The workspace side of Docker (SPEC §2.5): opening the Docker view (`Cmd+K D`, on the
//! current folder's Compose project), the engine switcher (`Cmd+Shift+D`), and routing the
//! view's events — the Detail tab over the other pane, files opening in the other pane, the
//! remove confirmation.

use std::sync::Arc;

use dusk_core::IoRuntime;
use dusk_docker::compose::Project;
use dusk_docker::{DockerBackends, Engines};
use dusk_vfs::{CancellationToken, VfsUri};
use gpui::{AppContext as _, Context, Entity, Focusable, Subscription, WeakEntity, Window};

use crate::actions::*;
use crate::config::AppConfig;
use crate::detail::DetailView;
use crate::docker::{DockerEvent, DockerView};
use crate::docker_detail::DockerDetail;
use crate::pane::Pane;
use crate::workspace::Workspace;

pub(crate) struct DockerState {
    pub backends: Arc<DockerBackends>,
    /// Engines found on this Mac: (name, description), refreshed in the background.
    pub engines: Arc<Vec<(String, String)>>,
    view: Option<(WeakEntity<DockerView>, Subscription)>,
    detail: Option<WeakEntity<DockerDetail>>,
}

impl DockerState {
    pub fn new(vfs: &dusk_vfs::Vfs, scratch_limit: u64) -> Self {
        let backends =
            DockerBackends::new(Engines::new(), dusk_core::dirs::cache_dir().join("Docker images"), scratch_limit);
        vfs.set_docker(backends.clone());
        // `git-tree://` (SPEC §2.4) registers here too: one place sets up other crates' backends.
        vfs.set_git(Arc::new(dusk_git::tree_fs::GitTreeFs::new()));
        Self { backends, engines: Arc::default(), view: None, detail: None }
    }
}

impl Workspace {
    pub(crate) fn refresh_docker_engines(&mut self, cx: &mut Context<Self>) {
        // Servers open in either pane over SFTP are offered too (their engine over SSH).
        let servers: Vec<String> = [&self.left, &self.right]
            .iter()
            .filter_map(|p| p.read(cx).location().ssh_host().map(str::to_string))
            .collect();
        cx.spawn(async move |this, cx| {
            let Ok(found) = IoRuntime::spawn_blocking(move || {
                for host in &servers {
                    dusk_docker::endpoint::for_ssh_host(host);
                }
                dusk_docker::endpoint::discover()
            })
            .await
            else {
                return;
            };
            let list: Vec<(String, String)> = found.into_iter().map(|e| (e.name, e.description)).collect();
            let _ = this.update(cx, |ws, cx| {
                if *ws.docker.engines != list {
                    ws.docker.engines = Arc::new(list);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The engine to open: `docker.engine` from config.toml, else the Docker CLI's current
    /// context, else the first engine found.
    /// The engine on the server `host` (an SFTP location's host), when its name can be part of
    /// a location (`valid_docker_name`).
    pub(crate) async fn server_engine(host: String) -> Option<String> {
        IoRuntime::spawn_blocking(move || dusk_docker::endpoint::for_ssh_host(&host).name)
            .await
            .ok()
            .filter(|name| dusk_vfs::valid_docker_name(name))
    }

    pub(crate) async fn pick_engine(configured: String) -> Option<String> {
        IoRuntime::spawn_blocking(move || {
            let all = dusk_docker::endpoint::discover();
            if !configured.is_empty() && all.iter().any(|e| e.name == configured) {
                return Some(configured);
            }
            dusk_docker::endpoint::preferred(&all).map(|e| e.name.clone())
        })
        .await
        .ok()
        .flatten()
    }

    /// `Cmd+K D`: the Docker view in the active pane, filtered to the folder's Compose project.
    /// A second `Cmd+K D` on a pane showing the view closes it.
    pub(crate) fn open_docker(&mut self, _: &OpenDocker, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        if pane.read(cx).docker().is_some() {
            pane.update(cx, |p, cx| p.close_docker(cx));
            window.focus(&pane.focus_handle(cx));
            return;
        }
        self.open_docker_view(true, None, window, cx);
    }

    /// After a pane changed: once no pane shows the Docker view, its Detail tab goes too.
    pub(crate) fn docker_pane_changed(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.docker.view.as_ref().map(|(v, _)| v.clone()) else { return };
        let (shown, kept) = match view.upgrade() {
            Some(v) => (
                [&self.left, &self.right].iter().any(|p| p.read(cx).docker() == Some(&v)),
                // In a background tab it keeps running, and its events still matter.
                [&self.left, &self.right].iter().any(|p| p.read(cx).any_docker().is_some_and(|(_, d)| d == v)),
            ),
            None => (false, false),
        };
        if shown {
            return;
        }
        if !kept {
            self.docker.view = None;
        }
        let Some(detail) = self.docker.detail.take().and_then(|d| d.upgrade()) else { return };
        for pane in [self.left.clone(), self.right.clone()] {
            let holds = pane.read(cx).detail().and_then(|d| d.read(cx).docker().cloned()).is_some_and(|d| d == detail);
            if holds {
                pane.update(cx, |p, cx| p.set_detail(None, cx));
            }
        }
    }

    /// Palette: Docker: Show All Containers.
    pub(crate) fn docker_show_all(&mut self, _: &DockerShowAll, window: &mut Window, cx: &mut Context<Self>) {
        self.open_docker_view(false, None, window, cx);
    }

    /// At launch: the Docker view the session noted, on its engine.
    pub(crate) fn restore_docker_view(
        &mut self,
        with_project: bool,
        engine: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_docker_view(with_project, Some(engine), window, cx);
    }

    fn open_docker_view(
        &mut self,
        with_project: bool,
        engine: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay_open() {
            return;
        }
        let pane = self.active_pane(window, cx);
        if let Some(view) = pane.read(cx).docker().cloned() {
            if !with_project {
                view.update(cx, |v, cx| {
                    // "Show All Containers": drop a project filter, too.
                    v.clear_project_filter(cx);
                    v.set_engine(engine.unwrap_or_else(|| v.engine().to_string()), cx)
                });
            }
            window.focus(&view.focus_handle(cx));
            return;
        }
        let configured = AppConfig::config(cx).docker.engine.trim().to_string();
        let (fs, location) = {
            let p = pane.read(cx);
            (p.fs(), p.location().clone())
        };
        let pane_weak = pane.downgrade();
        let server = location.ssh_host().map(str::to_string);
        cx.spawn_in(window, async move |this, cx| {
            let engine = match (engine, server) {
                (Some(e), _) => Some(e),
                // On a server opened over SFTP: the Docker engine on that server.
                (None, Some(host)) => Self::server_engine(host).await,
                (None, None) => Self::pick_engine(configured).await,
            };
            let project = if with_project && location.is_local() {
                IoRuntime::spawn(async move {
                    dusk_docker::compose::find_project(fs.as_ref(), &location, &CancellationToken::new()).await
                })
                .await
                .ok()
                .flatten()
            } else {
                None
            };
            let _ = this.update_in(cx, |ws, window, cx| {
                let Some(engine) = engine else {
                    ws.toast("No Docker engine found. Start Docker Desktop, OrbStack, Colima or Podman.", true, cx);
                    return;
                };
                let Some(pane) = pane_weak.upgrade() else { return };
                ws.show_docker_view(pane, engine, project, window, cx);
            });
        })
        .detach();
    }

    fn show_docker_view(
        &mut self,
        pane: Entity<Pane>,
        engine: String,
        project: Option<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let log_lines = AppConfig::config(cx).docker.log_lines.clamp(50, 100_000) as usize;
        let engines = self.docker.backends.engines().clone();
        let view = cx.new(|cx| DockerView::new(engines, engine, project, log_lines, cx));
        let sub = cx.subscribe_in(&view, window, |ws, view, event: &DockerEvent, window, cx| {
            ws.docker_event(view.clone(), event, window, cx);
        });
        self.close_details(window, cx);
        pane.update(cx, |p, cx| p.open_docker(view.clone(), cx));
        self.docker.view = Some((view.downgrade(), sub));
        self.docker.detail = None;
        window.focus(&view.focus_handle(cx));
        cx.notify();
    }

    /// The Docker Detail tab over the pane that doesn't show `view`, made if needed.
    fn docker_detail(
        &mut self,
        view: &Entity<DockerView>,
        create: bool,
        cx: &mut Context<Self>,
    ) -> Option<Entity<DockerDetail>> {
        let host = [self.left.clone(), self.right.clone()].into_iter().find(|p| p.read(cx).docker() == Some(view))?;
        let other = self.other(&host);
        let existing = self.docker.detail.as_ref().and_then(|d| d.upgrade());
        let shown = other.read(cx).detail().and_then(|d| d.read(cx).docker().cloned());
        if let (Some(d), Some(s)) = (&existing, &shown)
            && d == s
        {
            return existing;
        }
        // Over something else (a preview) or closed: only replace it when asked to.
        if !create && other.read(cx).detail().is_some() {
            return None;
        }
        if !create && shown.is_none() && existing.is_some() {
            // The user closed it.
            return None;
        }
        let ctx = view.read(cx).context();
        let vfs = self.vfs_handle();
        let detail = cx.new(|cx| DockerDetail::new(ctx, vfs, cx));
        let fs = host.read(cx).fs();
        let host_view = cx.new(|cx| {
            let mut d = DetailView::new(fs, cx);
            d.show_docker(detail.clone(), cx);
            d
        });
        other.update(cx, |p, cx| p.set_detail(Some(host_view), cx));
        self.docker.detail = Some(detail.downgrade());
        Some(detail)
    }

    fn docker_event(
        &mut self,
        view: Entity<DockerView>,
        event: &DockerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DockerEvent::Focus { item, tab, open } => {
                let first = self.docker.detail.is_none();
                if let Some(detail) = self.docker_detail(&view, *open || first, cx) {
                    let (item, tab) = (item.clone(), *tab);
                    detail.update(cx, |d, cx| d.show(item, tab, cx));
                } else {
                    view.update(cx, |v, _| v.detail_closed());
                }
            }
            DockerEvent::NextTab(forward) => {
                if let Some(d) = self.docker.detail.as_ref().and_then(|d| d.upgrade()) {
                    let f = *forward;
                    d.update(cx, |d, cx| d.cycle(f, cx));
                }
            }
            DockerEvent::FilterLogs => {
                if let Some(d) = self.docker.detail.as_ref().and_then(|d| d.upgrade()) {
                    let from = view.focus_handle(cx);
                    d.update(cx, |d, cx| d.focus_filter(from, window, cx));
                }
            }
            DockerEvent::LogTimes => {
                if let Some(d) = self.docker.detail.as_ref().and_then(|d| d.upgrade()) {
                    d.update(cx, |d, cx| d.toggle_times(cx));
                }
            }
            DockerEvent::FollowLogs => {
                if let Some(d) = self.docker.detail.as_ref().and_then(|d| d.upgrade()) {
                    d.update(cx, |d, cx| d.toggle_follow(cx));
                }
            }
            DockerEvent::OpenFiles { uri, new_tab } => {
                let Some(host) =
                    [self.left.clone(), self.right.clone()].into_iter().find(|p| p.read(cx).docker() == Some(&view))
                else {
                    return;
                };
                let other = self.other(&host);
                other.update(cx, |p, cx| {
                    p.set_detail(None, cx);
                    if *new_tab {
                        p.open_new_tab(uri.clone(), cx);
                    } else {
                        p.navigate(uri.clone(), None, cx);
                    }
                });
                self.docker.detail = None;
                window.focus(&other.focus_handle(cx));
                cx.notify();
            }
            DockerEvent::GoToFolder(uri) => {
                let Some(host) =
                    [self.left.clone(), self.right.clone()].into_iter().find(|p| p.read(cx).docker() == Some(&view))
                else {
                    return;
                };
                self.close_details(window, cx);
                host.update(cx, |p, cx| {
                    p.close_docker(cx);
                    p.navigate(uri.clone(), None, cx);
                });
                window.focus(&host.focus_handle(cx));
            }
            DockerEvent::ConfirmRemove { id, name } => {
                let from = self.active_pane(window, cx);
                self.confirm_docker_remove(view.downgrade(), id.clone(), name.clone(), from, window, cx);
            }
            DockerEvent::ConfirmComposeDown { project } => {
                let engine = view.read(cx).engine().to_string();
                let then = crate::ops::ComposeDownFrom::View(view.downgrade());
                self.confirm_compose_down(project.clone(), engine, then, window, cx);
            }
            DockerEvent::Toast(text, error) => self.toast(text.clone(), *error, cx),
            DockerEvent::Exec { engines, engine, id, name } => {
                self.open_container_terminal(engines.clone(), engine.clone(), id.clone(), name.clone(), window, cx);
            }
        }
    }

    /// `Cmd+Shift+D`: the palette, narrowed to Docker engines.
    pub(crate) fn docker_switch_engine(&mut self, _: &DockerSwitchEngine, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette_with("Docker: Use ", window, cx);
        self.refresh_docker_engines(cx);
    }

    /// The palette chose an engine: the open Docker view switches to it, or one opens.
    pub(crate) fn use_docker_engine(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, _)) = self.docker.engines.get(index).cloned() else { return };
        let pane = self.active_pane(window, cx);
        let view = pane.read(cx).docker().cloned().or_else(|| self.docker.view.as_ref().and_then(|(v, _)| v.upgrade()));
        match view {
            Some(view) => {
                self.close_details(window, cx);
                self.docker.detail = None;
                view.update(cx, |v, cx| v.set_engine(name, cx));
                window.focus(&view.focus_handle(cx));
            }
            None => self.open_docker_view(false, Some(name), window, cx),
        }
    }

    pub(crate) fn docker_remove_confirmed(&mut self, view: WeakEntity<DockerView>, id: String, cx: &mut Context<Self>) {
        if let Some(view) = view.upgrade() {
            view.update(cx, |v, cx| v.remove_confirmed(id, cx));
        }
    }

    /// At quit: removes this process's volume helper containers (best effort, bounded).
    pub(crate) fn docker_quit_cleanup(&self) -> impl std::future::Future<Output = ()> + use<> {
        quit_cleanup(self.docker.backends.engines().clone())
    }
}

/// The quit cleanup itself. It's awaited on GPUI's executor, which has no Tokio reactor, so
/// the timeout must run inside the I/O runtime: a Tokio timer polled here panics, and a
/// panic during `applicationWillTerminate` aborts the app.
fn quit_cleanup(engines: Arc<dusk_docker::Engines>) -> impl std::future::Future<Output = ()> {
    let job = IoRuntime::spawn(async move {
        let clean = async move {
            for docker in engines.connected() {
                dusk_docker::volume_fs::remove_own_helpers(&docker).await;
            }
        };
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), clean).await;
    });
    async move {
        let _ = job.await;
    }
}

/// The Docker locations' root label in the path bar.
pub(crate) fn root_label(uri: &VfsUri) -> Option<String> {
    match uri {
        VfsUri::Docker { kind: dusk_vfs::DockerKind::Container, object, .. } => Some(object.clone()),
        VfsUri::Docker { kind: dusk_vfs::DockerKind::Image, object, .. } => {
            let id = object.trim_start_matches("sha256:");
            Some(format!("image {}", &id[..id.len().min(12)]))
        }
        VfsUri::Docker { kind: dusk_vfs::DockerKind::Volume, object, .. } => Some(format!("volume {object}")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    /// Quitting crashed: the cleanup's timer was polled outside Tokio (2026-12-12).
    #[test]
    fn quit_cleanup_runs_outside_tokio() {
        let mut fut = std::pin::pin!(super::quit_cleanup(dusk_docker::Engines::new()));
        // Polled by hand on this thread, like GPUI's executor: no Tokio context.
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while fut.as_mut().poll(&mut cx).is_pending() {
            assert!(std::time::Instant::now() < deadline, "cleanup didn't finish");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}
