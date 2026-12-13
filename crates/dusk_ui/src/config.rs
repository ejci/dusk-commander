//! The active configuration (SPEC §2.10) as a GPUI global, with hot reload: changes to
//! `config.toml`, `keymap.toml` or `themes/*.toml` are re-read on the I/O runtime and applied
//! to the theme, the key bindings and every window. A file with an error keeps its last valid
//! version active (`dusk_config::load`), and the problem is shown in a banner.

use std::path::PathBuf;
use std::sync::Arc;

use dusk_config::Loaded;
use dusk_core::IoRuntime;
use dusk_vfs::{CancellationToken, LocalFs, VfsUri};
use gpui::{App, Global, Task};

use crate::keymap::{self, KeymapReport};
use crate::theme::Theme;

pub struct AppConfig {
    pub loaded: Arc<Loaded>,
    /// What the key binding loader skipped in `keymap.toml`.
    pub keymap: KeymapReport,
    /// Bumped on every apply, so views can tell a new problem list from one already dismissed.
    pub generation: u64,
    /// The folders being watched, the token that stops them, and their tasks.
    watch: Option<(Vec<PathBuf>, CancellationToken, Vec<Task<()>>)>,
}

impl Global for AppConfig {}

impl AppConfig {
    pub fn get(cx: &App) -> &Self {
        cx.global::<AppConfig>()
    }

    pub fn dir(cx: &App) -> PathBuf {
        Self::get(cx).loaded.dir.clone()
    }

    pub fn config(cx: &App) -> &dusk_config::Config {
        &Self::get(cx).loaded.config
    }
}

/// Installs the configuration read at launch and starts watching for changes.
pub fn init(loaded: Loaded, cx: &mut App) {
    cx.set_global(AppConfig {
        loaded: Arc::new(Loaded::defaults(loaded.dir.clone())),
        keymap: KeymapReport::default(),
        generation: 0,
        watch: None,
    });
    apply(loaded, cx);
}

fn apply(loaded: Loaded, cx: &mut App) {
    let report = keymap::install(&loaded, cx);
    for p in &loaded.problems {
        tracing::warn!(problem = %p.summary(), "configuration");
    }
    {
        let state = cx.global_mut::<AppConfig>();
        state.loaded = Arc::new(loaded);
        state.keymap = report;
        state.generation += 1;
    }
    Theme::refresh(cx);
    crate::app_icon::apply(cx);
    ensure_watch(cx);
    cx.refresh_windows();
}

/// Re-reads the configuration directory now (after Dusk Commander wrote to it, or from the menu).
pub fn reload(cx: &mut App) {
    let previous = AppConfig::get(cx).loaded.clone();
    let dir = previous.dir.clone();
    let job = IoRuntime::spawn_blocking(move || dusk_config::load(&dir, Some(&previous)));
    cx.spawn(async move |cx| {
        if let Ok(loaded) = job.await {
            let _ = cx.update(|cx| apply(loaded, cx));
        }
    })
    .detach();
}

/// Watches the configuration folder and its `themes/` folder, whichever exist. The set is
/// re-armed when it changes (First Launch creating the folder, a `themes/` folder appearing).
/// Each folder has its own token, so one watch ending never stops the other.
fn ensure_watch(cx: &mut App) {
    let folders = AppConfig::get(cx).loaded.watchable.clone();
    if cx.global::<AppConfig>().watch.as_ref().is_some_and(|(watched, _, _)| *watched == folders) {
        return;
    }
    if let Some((_, cancel, _)) = cx.global_mut::<AppConfig>().watch.take() {
        cancel.cancel();
    }
    let cancel = CancellationToken::new();
    let fs = Arc::new(LocalFs::new());
    let mut tasks = Vec::new();
    for folder in &folders {
        let Some(mut rx) =
            dusk_core::watch::watch_debounced(fs.clone(), VfsUri::local(folder.as_path()), cancel.child_token())
        else {
            continue;
        };
        tasks.push(cx.spawn(async move |cx| {
            while rx.recv().await.is_some() {
                if cx.update(reload).is_err() {
                    break;
                }
            }
        }));
    }
    cx.global_mut::<AppConfig>().watch = Some((folders, cancel, tasks));
}

/// Writes one setting to `config.toml` (keeping its comments) and applies it. Errors come back
/// through `on_error` on the main thread.
pub fn update(key: &'static str, value: dusk_config::Value, cx: &mut App) {
    update_many(vec![(key, value)], cx, |_, _| {});
}

pub fn update_many(
    changes: Vec<(&'static str, dusk_config::Value)>,
    cx: &mut App,
    on_done: impl FnOnce(Result<(), String>, &mut App) + 'static,
) {
    let dir = AppConfig::dir(cx);
    let job = IoRuntime::spawn_blocking(move || {
        let refs: Vec<(&str, dusk_config::Value)> = changes.into_iter().collect();
        dusk_config::update_many(&dir, &refs)
    });
    cx.spawn(async move |cx| {
        let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
        let _ = cx.update(|cx| {
            if let Err(e) = &result {
                tracing::warn!(error = %e, "could not write config.toml");
            }
            on_done(result, cx);
            reload(cx);
        });
    })
    .detach();
}

/// Opens `config.toml` in the user's editor, creating it from the template first.
pub fn open_config_file(cx: &mut App) {
    let dir = AppConfig::dir(cx);
    IoRuntime::spawn_blocking(move || {
        let file = dusk_config::config_file(&dir);
        if !file.exists()
            && let Err(e) = dusk_config::write_atomic(&file, dusk_config::TEMPLATE)
        {
            tracing::warn!(error = %e, "could not create config.toml");
            return;
        }
        dusk_core::launch::open_text_file(&file);
    });
}

pub fn open_keymap_file(cx: &mut App) {
    let dir = AppConfig::dir(cx);
    IoRuntime::spawn_blocking(move || match dusk_config::ensure_keymap_file(&dir) {
        Ok(file) => dusk_core::launch::open_text_file(&file),
        Err(e) => tracing::warn!(error = %e, "could not create keymap.toml"),
    });
}

pub fn open_themes_folder(cx: &mut App) {
    let dir = dusk_config::themes_dir(&AppConfig::dir(cx));
    IoRuntime::spawn_blocking(move || {
        if let Err(e) = dusk_config::ensure_dir(&dir) {
            tracing::warn!(error = %e, "could not create the themes folder");
            return;
        }
        dusk_core::launch::open_text_file(&dir);
    });
    // The folder may be new: start watching it.
    reload(cx);
}
