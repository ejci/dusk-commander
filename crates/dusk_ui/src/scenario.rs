//! UI snapshot scenarios (layer 3 of the UI tests, `docs/testing.md`). With `DUSKC_SCENARIO`
//! naming a scenario file, the window plays its steps by itself, saves pictures of itself
//! into `DUSKC_SCENARIO_OUT`, and quits. Driven by `cargo xtask ui-snapshots`, which also
//! prepares the fixture folders and configuration; nothing here runs otherwise.
//!
//! A scenario is a text file, one step per line (`#` starts a comment):
//!
//! ```text
//! keys cmd-k g          press chords, separated by spaces
//! type hello            type text into what has focus
//! idle                  wait until both panes have finished loading
//! wait 300              wait this many milliseconds
//! snapshot git-changes  save the window as git-changes.png
//! ```
//!
//! Lines naming the setup (`left`, `right`, `size`, `appearance`, `set`) are read by xtask.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{AsyncWindowContext, Keystroke, WeakEntity, Window};

use crate::workspace::Workspace;

/// Whether this launch plays a scenario.
pub(crate) fn active() -> bool {
    std::env::var_os("DUSKC_SCENARIO").is_some()
}

/// The window size a scenario asks for (`DUSKC_SCENARIO_SIZE=1280x800`).
pub(crate) fn window_size() -> Option<(f32, f32)> {
    let text = std::env::var("DUSKC_SCENARIO_SIZE").ok()?;
    let (w, h) = text.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

enum Step {
    Keys(Vec<String>),
    Type(String),
    Idle,
    Wait(u64),
    Snapshot(String),
}

fn parse(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let (word, rest) = line.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((line, ""));
        let step = match word {
            "keys" => Step::Keys(rest.split_whitespace().map(str::to_string).collect()),
            "type" => Step::Type(rest.to_string()),
            "idle" => Step::Idle,
            "wait" => Step::Wait(rest.parse().map_err(|_| format!("line {}: wait needs milliseconds", n + 1))?),
            "snapshot" if !rest.is_empty() && !rest.contains('/') => Step::Snapshot(rest.to_string()),
            "left" | "right" | "size" | "appearance" | "set" => continue,
            _ => return Err(format!("line {}: unknown step `{line}`", n + 1)),
        };
        steps.push(step);
    }
    Ok(steps)
}

/// Starts playing the scenario in `window`.
pub(crate) fn start(window: &mut Window, cx: &mut gpui::Context<Workspace>) {
    let file = PathBuf::from(std::env::var_os("DUSKC_SCENARIO").unwrap_or_default());
    let out = PathBuf::from(std::env::var_os("DUSKC_SCENARIO_OUT").unwrap_or_else(|| ".".into()));
    cx.spawn_in(window, async move |this, cx| {
        let result = match std::fs::read_to_string(&file) {
            Ok(text) => match parse(&text) {
                Ok(steps) => play(steps, &out, &this, cx).await,
                Err(e) => Err(e),
            },
            Err(e) => Err(format!("{}: {e}", file.display())),
        };
        let marker = match &result {
            Ok(()) => out.join("done"),
            Err(_) => out.join("error.txt"),
        };
        let _ = std::fs::write(marker, result.err().unwrap_or_default());
        let _ = cx.update(|_, cx| cx.quit());
    })
    .detach();
}

async fn play(
    steps: Vec<Step>,
    out: &std::path::Path,
    this: &WeakEntity<Workspace>,
    cx: &mut AsyncWindowContext,
) -> Result<(), String> {
    // A covered window doesn't draw: keep this one on top, without taking the keyboard.
    cx.update(|window, _| {
        if let Ok(view) = ns_view(window) {
            // SAFETY: the view of a live GPUI window, on the main thread.
            unsafe { dusk_core::launch::float_window(view) };
        }
    })
    .map_err(|e| e.to_string())?;
    cx.background_executor().timer(Duration::from_millis(300)).await;
    idle(this, cx).await;
    for step in steps {
        match step {
            Step::Keys(keys) => {
                for key in keys {
                    let stroke = Keystroke::parse(&key).map_err(|e| format!("`{key}`: {e}"))?;
                    cx.update(|window, cx| window.dispatch_keystroke(stroke, cx)).map_err(|e| e.to_string())?;
                    cx.background_executor().timer(Duration::from_millis(120)).await;
                }
            }
            Step::Type(text) => {
                for ch in text.chars() {
                    let key = if ch == ' ' { "space".to_string() } else { ch.to_string() };
                    let stroke = Keystroke::parse(&key).map_err(|e| format!("`{key}`: {e}"))?;
                    cx.update(|window, cx| window.dispatch_keystroke(stroke, cx)).map_err(|e| e.to_string())?;
                    cx.background_executor().timer(Duration::from_millis(40)).await;
                }
            }
            Step::Idle => idle(this, cx).await,
            Step::Wait(ms) => cx.background_executor().timer(Duration::from_millis(ms)).await,
            Step::Snapshot(name) => {
                // Let the last change reach the screen: a redraw, then two frames' time.
                cx.update(|window, _| window.refresh()).map_err(|e| e.to_string())?;
                cx.background_executor().timer(Duration::from_millis(400)).await;
                let path = out.join(format!("{name}.png"));
                cx.update(|window, _| capture(window, &path)).map_err(|e| e.to_string())??;
            }
        }
    }
    Ok(())
}

/// Until both panes have finished loading (at most 10 s), then a little longer for what
/// loads after the listing (Git status, the project badge, sizes).
async fn idle(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let busy = this.update(cx, |ws, cx| ws.panes_loading(cx)).unwrap_or(false);
        if !busy {
            break;
        }
        cx.background_executor().timer(Duration::from_millis(50)).await;
    }
    cx.background_executor().timer(Duration::from_millis(700)).await;
}

fn ns_view(window: &Window) -> Result<*mut std::ffi::c_void, String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map_err(|e| e.to_string())?.as_raw() {
        RawWindowHandle::AppKit(h) => Ok(h.ns_view.as_ptr()),
        _ => Err("not an AppKit window".into()),
    }
}

fn capture(window: &Window, path: &std::path::Path) -> Result<(), String> {
    let view = ns_view(window)?;
    // `DUSKC_SCENARIO_SHOWCASE`: pictures for the README and docs, at full resolution.
    let showcase = std::env::var_os("DUSKC_SCENARIO_SHOWCASE").is_some();
    // SAFETY: the view of a live GPUI window, on the main thread.
    unsafe { dusk_core::launch::capture_window_png(view, path, showcase) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_steps_and_skips_setup_lines() {
        let steps =
            parse("left web\nsize 1280x800\n# note\nkeys cmd-k g  down\ntype a b\nidle\nwait 50\nsnapshot one\n")
                .unwrap();
        assert_eq!(steps.len(), 5);
        assert!(matches!(&steps[0], Step::Keys(k) if k == &["cmd-k", "g", "down"]));
        assert!(matches!(&steps[1], Step::Type(t) if t == "a b"));
        assert!(parse("snapshot ../x\n").is_err(), "a snapshot name is a plain file name");
        assert!(parse("jump 3\n").is_err());
    }
}
