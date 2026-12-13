//! macOS integration (SPEC M8): Quick Look (`Cmd+Y`), Reveal in Finder (`Alt+Cmd+R`), Open With
//! (`Cmd+K O`), Change Default App, Finder tags, iCloud, quarantine, Get Info (`Cmd+I`), Share
//! and the Services menu. The work itself is in `dusk_core`.

use std::path::PathBuf;
use std::sync::Arc;

use dusk_core::launch;
use dusk_vfs::VfsUri;
use gpui::{AppContext as _, Context, Entity, Focusable, Window};

use crate::actions::*;
use crate::palette::{Choice, Palette, PaletteEvent};
use crate::pane::Pane;
use crate::workspace::Workspace;

/// What Quick Look shows: the selection (or the cursor item), and which one is current.
fn quick_look_items(pane: &Pane) -> (Vec<VfsUri>, usize) {
    let cursor = pane.cursor_target().map(|t| t.uri);
    let uris: Vec<VfsUri> = pane.targets().into_iter().map(|t| t.uri).collect();
    let index = cursor.as_ref().and_then(|c| uris.iter().position(|u| u == c)).unwrap_or(0);
    (uris, index)
}

impl Workspace {
    /// `Cmd+Y`: the Quick Look panel for the selection, or closes it.
    pub(crate) fn quick_look(&mut self, _: &QuickLook, window: &mut Window, cx: &mut Context<Self>) {
        if launch::quick_look_visible() {
            launch::quick_look_close();
            self.quick_look_shown = None;
            return;
        }
        let pane = self.active_pane(window, cx);
        let (uris, index) = quick_look_items(pane.read(cx));
        if uris.is_empty() {
            return;
        }
        if uris.iter().any(|u| u.local_path().is_none()) {
            self.toast("Quick Look shows files on this Mac. ⇧⌘V previews this one.", true, cx);
            return;
        }
        if launch::quick_look(&uris, index) {
            self.quick_look_shown = Some((uris, index));
        }
    }

    /// While Quick Look shows, it follows the active pane's cursor and selection.
    pub(crate) fn quick_look_follow(&mut self, pane: &Entity<Pane>, window: &Window, cx: &mut Context<Self>) {
        if self.quick_look_shown.is_none() {
            return;
        }
        if !launch::quick_look_visible() {
            self.quick_look_shown = None;
            return;
        }
        if &self.active_pane(window, cx) != pane {
            return;
        }
        let (uris, index) = quick_look_items(pane.read(cx));
        let uris: Vec<VfsUri> = uris.into_iter().filter(|u| u.local_path().is_some()).collect();
        let next = Some((uris, index));
        if next != self.quick_look_shown {
            if let Some((uris, index)) = &next {
                launch::quick_look_follow(uris, *index);
            }
            self.quick_look_shown = next;
        }
    }

    /// `Alt+Cmd+R`: the selection in a Finder window.
    pub(crate) fn reveal_in_finder(&mut self, _: &RevealInFinder, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        let (uris, location) = {
            let p = pane.read(cx);
            let uris: Vec<VfsUri> = p.targets().into_iter().map(|t| t.uri).collect();
            (uris, p.location().clone())
        };
        // Nothing selected (an empty folder, or `..`): the folder itself.
        let uris = if uris.is_empty() { vec![location] } else { uris };
        if !launch::reveal_in_finder(&uris) {
            self.toast("Finder shows files on this Mac only.", true, cx);
        }
    }

    /// `Cmd+K O`: pick an app to open the selection with.
    pub(crate) fn open_with(&mut self, _: &OpenWith, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_app(false, window, cx);
    }

    /// Palette: Change Default App…: pick the app that opens files like the cursor item.
    pub(crate) fn change_default_app(&mut self, _: &ChangeDefaultApp, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_app(true, window, cx);
    }

    fn choose_app(&mut self, set_default: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_open() {
            return;
        }
        let pane = self.active_pane(window, cx);
        let (fs, targets, cursor) = {
            let p = pane.read(cx);
            (p.fs(), p.targets(), p.cursor_target())
        };
        let Some(first) = cursor.or_else(|| targets.first().cloned()) else { return };
        if first.is_dir {
            self.toast("Open With works on files.", true, cx);
            return;
        }
        // Open With takes the whole selection (files only); the default is per file type.
        let uris: Vec<VfsUri> = if set_default {
            vec![first.uri.clone()]
        } else {
            targets.iter().filter(|t| !t.is_dir).map(|t| t.uri.clone()).collect()
        };
        let name = first.uri.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let probe = first.uri.clone();
        let fs2 = fs.clone();
        let origin = window.focused(cx);
        cx.spawn_in(window, async move |this, cx| {
            let found = dusk_core::IoRuntime::spawn(async move { launch::apps_for(fs2, &probe).await }).await;
            let (path, apps) = match found {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => {
                    let _ = this.update(cx, |ws, cx| ws.toast(format!("Couldn't open {name}: {e}"), true, cx));
                    return;
                }
                Err(_) => return,
            };
            // Other selected files outside this Mac are copied out too, before opening.
            let mut paths = vec![path.clone()];
            for uri in uris.iter().skip(1) {
                let (fs, uri) = (fs.clone(), uri.clone());
                if let Ok(Ok((p, _))) =
                    dusk_core::IoRuntime::spawn(async move { launch::apps_for(fs, &uri).await }).await
                {
                    paths.push(p);
                }
            }
            let _ = this.update_in(cx, |ws, window, cx| {
                if apps.is_empty() {
                    ws.toast(format!("No app on this Mac opens {name}."), true, cx);
                    return;
                }
                ws.show_app_chooser(set_default, name, path, paths, apps, origin, window, cx);
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn show_app_chooser(
        &mut self,
        set_default: bool,
        name: String,
        path: PathBuf,
        paths: Vec<PathBuf>,
        apps: Vec<launch::App>,
        origin: Option<gpui::FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay_open() {
            return;
        }
        let what = if paths.len() > 1 { format!("{} files", paths.len()) } else { name.clone() };
        let placeholder =
            if set_default { format!("Always open files like {name} with…") } else { format!("Open {what} with…") };
        let items = apps.iter().map(|a| (a.name.clone(), a.is_default.then(|| "default".to_string()))).collect();
        let apps = Arc::new(apps);
        let palette = cx.new(|cx| Palette::chooser(&placeholder, items, cx));
        let sub = cx.subscribe_in(&palette, window, move |this, _, event: &PaletteEvent, window, cx| {
            let PaletteEvent::Dismissed(choice) = event;
            let origin = this.palette.take().and_then(|(_, origin, _)| origin);
            match &origin {
                Some(f) => window.focus(f),
                None => window.focus(&this.left.focus_handle(cx)),
            }
            if let Some(Choice::Item(i)) = choice
                && let Some(app) = apps.get(*i)
            {
                if set_default {
                    launch::set_default_app(path.clone(), app.path.clone());
                    this.toast(format!("Files like {name} now open with {}.", app.name), false, cx);
                } else {
                    launch::open_with(paths.clone(), app.path.clone());
                }
            }
            cx.notify();
        });
        window.focus(&palette.focus_handle(cx));
        self.palette = Some((palette, origin, sub));
        cx.notify();
    }
}

impl Workspace {
    /// Palette: View: Filter by Tag…: pick a tag present in the folder (or all items).
    pub(crate) fn filter_by_tag(&mut self, _: &FilterByTag, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_open() {
            return;
        }
        let pane = self.active_pane(window, cx);
        let (location, names, current) = {
            let p = pane.read(cx);
            let names: Vec<dusk_vfs::VfsPath> = p.items().into_iter().collect();
            (p.location().clone(), names, p.tag_filter().map(str::to_string))
        };
        let Some(dir) = location.local_path().map(|p| p.to_path_buf()) else {
            self.toast("Finder tags are on files on this Mac only.", true, cx);
            return;
        };
        let origin = window.focused(cx);
        let job = dusk_core::IoRuntime::spawn_blocking(move || dusk_core::tags::read_folder(&dir, &names));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(map) = job.await else { return };
            let mut tags: Vec<dusk_core::tags::Tag> = Vec::new();
            for t in map.into_values().flatten() {
                if !tags.iter().any(|x| x.name.eq_ignore_ascii_case(&t.name)) {
                    tags.push(t);
                }
            }
            tags.sort_by_key(|t| t.name.to_lowercase());
            let _ = this.update_in(cx, |ws, window, cx| {
                if tags.is_empty() && current.is_none() {
                    ws.toast("Nothing in this folder has a tag.", false, cx);
                    return;
                }
                let mut items: Vec<(String, Option<String>)> = vec![("All items".into(), None)];
                items.extend(
                    tags.iter()
                        .map(|t| (t.name.clone(), (current.as_deref() == Some(&t.name)).then(|| "shown".into()))),
                );
                let palette = cx.new(|cx| Palette::chooser("Show only items tagged…", items, cx));
                let pane2 = pane.clone();
                let sub = cx.subscribe_in(&palette, window, move |this, _, event: &PaletteEvent, window, cx| {
                    let PaletteEvent::Dismissed(choice) = event;
                    let origin = this.palette.take().and_then(|(_, origin, _)| origin);
                    match &origin {
                        Some(f) => window.focus(f),
                        None => window.focus(&this.left.focus_handle(cx)),
                    }
                    if let Some(Choice::Item(i)) = choice {
                        let tag = if *i == 0 { None } else { tags.get(i - 1).map(|t| t.name.clone()) };
                        pane2.update(cx, |p, cx| p.set_tag_filter(tag, cx));
                    }
                    cx.notify();
                });
                window.focus(&palette.focus_handle(cx));
                ws.palette = Some((palette, origin, sub));
                cx.notify();
            });
        })
        .detach();
    }

    /// iCloud: Download Now (selection, folders included).
    pub(crate) fn download_now(&mut self, _: &DownloadNow, window: &mut Window, cx: &mut Context<Self>) {
        self.icloud(true, window, cx);
    }

    /// iCloud: Free Up Space (the items stay in iCloud).
    pub(crate) fn free_up_space(&mut self, _: &FreeUpSpace, window: &mut Window, cx: &mut Context<Self>) {
        self.icloud(false, window, cx);
    }

    fn icloud(&mut self, download: bool, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        let targets = pane.read(cx).targets();
        let paths: Option<Vec<PathBuf>> = targets.iter().map(|t| t.uri.local_path().map(|p| p.to_path_buf())).collect();
        let Some(paths) = paths.filter(|p| !p.is_empty()) else {
            self.toast("iCloud actions work on files on this Mac.", true, cx);
            return;
        };
        let job = dusk_core::IoRuntime::spawn_blocking(move || {
            if download { dusk_core::icloud::download(&paths) } else { dusk_core::icloud::free_up_space(&paths) }
        });
        cx.spawn(async move |this, cx| {
            let Ok(o) = job.await else { return };
            let _ = this.update(cx, |ws, cx| {
                let n = |k: usize| if k == 1 { "1 file".to_string() } else { format!("{k} files") };
                let (text, error) = match (&o.failed, o.done) {
                    (Some(e), _) => (format!("iCloud: {e}"), true),
                    (None, 0) => ("Not in iCloud Drive.".to_string(), true),
                    (None, k) if download => (format!("Downloading {} from iCloud.", n(k)), false),
                    (None, k) => (format!("Freed up the space of {}; they stay in iCloud.", n(k)), false),
                };
                ws.toast(text, error, cx);
                pane.update(cx, |p, cx| p.reload_quietly(cx));
            });
        })
        .detach();
    }
}

impl Workspace {
    /// File ▸ Remove Quarantine…: asks first (Safety Rule), then clears
    /// `com.apple.quarantine` from the selection, inside bundles too.
    pub(crate) fn remove_quarantine(&mut self, _: &RemoveQuarantine, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        let targets = pane.read(cx).targets();
        let paths: Option<Vec<PathBuf>> = targets.iter().map(|t| t.uri.local_path().map(|p| p.to_path_buf())).collect();
        let Some(paths) = paths.filter(|p| !p.is_empty()) else {
            self.toast("Quarantine is on files on this Mac only.", true, cx);
            return;
        };
        let what = if targets.len() == 1 {
            format!("“{}”", targets[0].display)
        } else {
            format!("{} items", targets.len())
        };
        // Only ask when something is actually quarantined.
        let check = paths.clone();
        let job = dusk_core::IoRuntime::spawn_blocking(move || {
            check.iter().any(|p| dusk_core::codesign::quarantine(p).is_some())
        });
        cx.spawn_in(window, async move |this, cx| {
            let quarantined = job.await.unwrap_or(false);
            let _ = this.update_in(cx, |ws, window, cx| {
                if !quarantined {
                    ws.toast(format!("{what} isn't quarantined."), false, cx);
                    return;
                }
                ws.open_modal(crate::ops::Modal::RemoveQuarantine { paths, what }, pane, window, cx);
            });
        })
        .detach();
    }

    pub(crate) fn quarantine_removal_confirmed(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let job = dusk_core::IoRuntime::spawn_blocking(move || {
            let mut removed = 0;
            for p in &paths {
                match dusk_core::codesign::remove_quarantine(p) {
                    Ok(n) => removed += n,
                    Err(e) => return Err(e),
                }
            }
            Ok(removed)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |ws, cx| {
                match result {
                    Ok(n) => {
                        tracing::info!(items = n, "removed quarantine");
                        ws.toast("Removed the quarantine.", false, cx);
                    }
                    Err(e) => ws.toast(format!("Couldn't remove the quarantine: {e}"), true, cx),
                }
                for pane in [ws.left.clone(), ws.right.clone()] {
                    if let Some(d) = pane.read(cx).detail().cloned() {
                        d.update(cx, |d, cx| d.refresh_code(cx));
                    }
                }
            });
        })
        .detach();
    }
}

impl Workspace {
    /// Keeps what the Services menu acts on in step with the active pane's selection.
    pub(crate) fn services_follow(&mut self, pane: &Entity<Pane>, window: &Window, cx: &mut Context<Self>) {
        if &self.active_pane(window, cx) != pane {
            return;
        }
        let uris: Vec<VfsUri> = pane.read(cx).targets().into_iter().map(|t| t.uri).collect();
        launch::set_services_selection(&uris);
    }

    /// `Cmd+I`: Finder's Get Info window for the selection.
    pub(crate) fn get_info(&mut self, _: &GetInfo, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        let mut uris: Vec<VfsUri> = pane.read(cx).targets().into_iter().map(|t| t.uri).collect();
        if uris.is_empty() {
            uris.push(pane.read(cx).location().clone());
        }
        let job = dusk_core::IoRuntime::spawn(launch::get_info(uris));
        cx.spawn(async move |this, cx| {
            if let Ok(Err(e)) = job.await {
                let _ = this.update(cx, |ws, cx| ws.toast(e, true, cx));
            }
        })
        .detach();
    }

    /// File ▸ Share…: the system Share picker for the selection, under the active pane.
    pub(crate) fn share_items(&mut self, _: &ShareItems, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        let uris: Vec<VfsUri> = pane.read(cx).targets().into_iter().map(|t| t.uri).collect();
        if uris.iter().all(|u| u.local_path().is_none()) {
            self.toast("Share works on files on this Mac. Copy items out first.", true, cx);
            return;
        }
        let size = window.viewport_size();
        let right = self.right == pane;
        let x = f64::from(size.width) * if right { 0.75 } else { 0.25 };
        let at = (x, 64.0);
        if !launch::share(&uris, at) {
            self.toast("Nothing to share.", true, cx);
        }
    }
}
