//! "Choose…" next to folder fields: the macOS open panel, limited to folders.

use dusk_vfs::VfsUri;
use gpui::{Context, PathPromptOptions};

use crate::jump;

/// Asks for one folder and passes it to `done` as `config.toml` writes folders: `~/…` inside
/// the home folder, otherwise the full path. Nothing happens if the panel is cancelled.
pub fn choose_folder<T: 'static>(cx: &mut Context<T>, done: impl FnOnce(&mut T, String, &mut Context<T>) + 'static) {
    let answer = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Choose".into()),
    });
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(paths))) = answer.await else { return };
        let Some(path) = paths.into_iter().next() else { return };
        let text = jump::pretty(&VfsUri::local(path.as_path()), &jump::home());
        let _ = this.update(cx, |this, cx| done(this, text, cx));
    })
    .detach();
}
