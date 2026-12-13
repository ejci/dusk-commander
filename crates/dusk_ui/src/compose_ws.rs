//! Compose Up / Down from a file pane (SPEC §2.5): on the compose file under the cursor, or
//! the folder's project. `dusk_docker::compose` runs `docker compose` (the one Docker CLI use
//! allowed); its output streams into a drawer run, and Stop cancels it.

use std::ffi::OsString;

use dusk_core::IoRuntime;
use dusk_core::custom_commands::{Finished, RunEvent, Running};
use dusk_docker::compose::{self, Verb};
use dusk_vfs::CancellationToken;
use gpui::{Context, Window};

use crate::actions::*;
use crate::config::AppConfig;
use crate::workspace::Workspace;

impl Workspace {
    pub(crate) fn compose_up_here(&mut self, _: &ComposeUpHere, window: &mut Window, cx: &mut Context<Self>) {
        self.compose_here(Verb::Up, window, cx);
    }

    pub(crate) fn compose_down_here(&mut self, _: &ComposeDownHere, window: &mut Window, cx: &mut Context<Self>) {
        self.compose_here(Verb::Down, window, cx);
    }

    fn compose_here(&mut self, verb: Verb, window: &mut Window, cx: &mut Context<Self>) {
        // Down removes containers: it asks first (see `ops::Modal::ComposeDown`).
        let pane = self.active_pane(window, cx);
        let (fs, location, cursor) = {
            let p = pane.read(cx);
            let cursor = p.targets().into_iter().next().filter(|t| !t.is_dir).map(|t| t.uri);
            (p.fs(), p.location().clone(), cursor)
        };
        if !location.is_local() {
            self.toast("Compose runs on projects on this Mac.", true, cx);
            return;
        }
        let configured = AppConfig::config(cx).docker.engine.trim().to_string();
        cx.spawn_in(window, async move |this, cx| {
            let found = IoRuntime::spawn(async move {
                let cancel = CancellationToken::new();
                let named = cursor
                    .filter(|u| u.path().file_name().is_some_and(|n| compose::is_compose_file(&n.to_string_lossy())));
                match named {
                    Some(file) => compose::project_of_file(fs.as_ref(), &file, &cancel).await,
                    None => compose::find_project(fs.as_ref(), &location, &cancel).await,
                }
            })
            .await
            .ok()
            .flatten();
            let engine = Self::pick_engine(configured).await;
            let _ = this.update_in(cx, |ws, window, cx| {
                let Some(project) = found else {
                    ws.toast("No compose file here or in the folders above.", true, cx);
                    return;
                };
                let Some(engine) = engine else {
                    ws.toast("No Docker engine found. Start Docker Desktop, OrbStack, Colima or Podman.", true, cx);
                    return;
                };
                match verb {
                    Verb::Up => ws.run_compose(project, engine, verb, cx),
                    Verb::Down => {
                        let name = project.name.clone();
                        let then = crate::ops::ComposeDownFrom::Pane(project);
                        ws.confirm_compose_down(name, engine, then, window, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn run_compose(
        &mut self,
        project: compose::Project,
        engine: String,
        verb: Verb,
        cx: &mut Context<Self>,
    ) {
        let (Some(dir), Some(file)) = (project.dir.local_path(), project.file.local_path()) else { return };
        let (dir, file) = (dir.to_path_buf(), file.to_path_buf());
        let what = match verb {
            Verb::Up => "Compose Up",
            Verb::Down => "Compose Down",
        };
        let name = format!("{what} {}", project.name);
        // What the drawer shows as the command line.
        let shown: Vec<OsString> = compose::argv(std::path::Path::new("docker"), &file, &project.name, verb);
        tracing::info!(project = %project.name, ?verb, "docker compose from a file pane");
        let job = IoRuntime::spawn(async move {
            let all = tokio::task::spawn_blocking(dusk_docker::endpoint::discover).await.unwrap_or_default();
            let endpoint = all.into_iter().find(|e| e.name == engine).ok_or("The Docker engine went away.")?;
            let cancel = CancellationToken::new();
            let (lines_tx, mut lines_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
            let (events, rx) = tokio::sync::mpsc::channel::<RunEvent>(2048);
            let c = cancel.clone();
            tokio::spawn(async move {
                let run = compose::run(&endpoint, &project, verb, lines_tx, c);
                let forward = async {
                    let mut last = None;
                    while let Some(text) = lines_rx.recv().await {
                        if !text.trim().is_empty() {
                            last = Some(text.clone());
                        }
                        let _ = events.send(RunEvent::Line { text, stderr: false }).await;
                    }
                    last
                };
                let (result, last_line) = tokio::join!(run, forward);
                let code = match result {
                    Ok(code) => code,
                    Err(e) => {
                        let _ = events.send(RunEvent::Line { text: e.clone(), stderr: true }).await;
                        Some(1)
                    }
                };
                let _ = events.send(RunEvent::Exited(Finished { code, last_line })).await;
            });
            Ok::<_, String>((Running::cancellable(cancel), rx))
        });
        let job = async move { job.await.map_err(|e| e.to_string()).and_then(|r| r) };
        self.start_run_with(name, shown, dir, job, cx);
    }
}
