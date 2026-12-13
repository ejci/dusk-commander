//! The project badge in file panes (SPEC §2.11, M13): the package manager and pinned toolchain
//! versions of the project the folder belongs to, e.g. `pnpm 9.12 · node 22.11 (mise)`. It is
//! read through `dusk_projects` on the I/O runtime after each listing (a few small files, a
//! millisecond or two) and never runs a package manager. A click opens the Scripts view.

use std::path::PathBuf;
use std::sync::Arc;

use dusk_projects::Project;
use gpui::{AnyElement, Context, Task, div, prelude::*, px};

use super::Pane;
use crate::config::AppConfig;
use crate::theme::Ellipsis;
use crate::theme::Theme;
use dusk_core::IoRuntime;
use dusk_vfs::VfsUri;

pub(super) struct ProjectScan {
    location: VfsUri,
    /// The last result; kept while the next folder of the same project is read.
    pub project: Option<Arc<Project>>,
    _task: Option<Task<()>>,
}

impl Pane {
    /// Finds the project of tab `ix`'s folder (local folders), then redraws.
    pub(super) fn scan_project(&mut self, ix: usize, cx: &mut Context<Self>) {
        let enabled = AppConfig::config(cx).projects.badge;
        let Some(tab) = self.tabs.get_mut(ix) else { return };
        let dir: Option<PathBuf> = tab.location.local_path().map(|p| p.to_path_buf());
        let Some(dir) = dir.filter(|_| enabled && tab.search.is_none() && tab.error.is_none()) else {
            tab.project = None;
            return;
        };
        let (id, wanted) = (tab.id, tab.location.clone());
        let home = dusk_projects::home_dir().unwrap_or_else(|| PathBuf::from("/nonexistent"));
        let job = IoRuntime::spawn_blocking(move || dusk_projects::detect(&dir, &home));
        let task = cx.spawn(async move |this, cx| {
            let Ok(found) = job.await else { return };
            let _ = this.update(cx, |pane, cx| {
                let Some(tab) = pane.tabs.iter_mut().find(|t| t.id == id) else { return };
                let Some(scan) = tab.project.as_mut().filter(|s| s.location == wanted) else { return };
                let found = found.map(Arc::new);
                if scan.project != found {
                    scan.project = found;
                    cx.notify();
                }
                scan._task = None;
            });
        });
        // Keep the badge while another folder of the same project is read (no flicker).
        let kept = tab
            .project
            .take()
            .and_then(|s| s.project)
            .filter(|p| tab.location.local_path().is_some_and(|here| here.starts_with(&p.root)));
        tab.project = Some(ProjectScan { location: tab.location.clone(), project: kept, _task: Some(task) });
    }

    /// The project of the folder shown, once known.
    pub fn project(&self) -> Option<Arc<Project>> {
        let tab = self.tab();
        tab.project.as_ref().filter(|s| s.location == tab.location).and_then(|s| s.project.clone())
    }

    pub(super) fn render_project_badge(&self, theme: &Theme) -> Option<AnyElement> {
        let project = self.project()?;
        let text = project.badge();
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .ml_2()
                .px_1p5()
                .max_w(px(320.))
                .overflow_hidden()
                .ellipsis()
                .rounded(px(4.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(11.))
                .text_color(theme.text_secondary)
                .id("project-badge")
                .cursor_pointer()
                .hover(|h| h.bg(theme.hover_bg))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::actions::OpenScripts), cx))
                .child(text)
                .into_any_element(),
        )
    }
}
