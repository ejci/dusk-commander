//! Layer 2: random keystrokes through every view, from fixed seeds.
//!
//! Each run opens the app over a project fixture (a Git repository with a pnpm project,
//! build folders, nested folders) and presses a few hundred random keys from a safe set,
//! drawing a frame after each. It fails on any panic, and on a window state that can't be
//! right (a cursor on an item that isn't listed). The seed and the last keys are printed, so
//! a failure replays exactly:
//!
//! ```text
//! DUSKC_MONKEY_SEED=1234 DUSKC_MONKEY_STEPS=2000 cargo test -p dusk_ui monkey -- --nocapture
//! ```
//!
//! Hand-offs to other apps (open, reveal, terminal, Get Info) are switched off for all UI
//! tests (`DUSKC_NO_HANDOFF`). Still left out on purpose, because they run things or reach
//! outside the fixture: Return (runs scripts, confirms dialogs), the terminal drawer (starts
//! a shell), Quick Look and Settings (other windows), registry checks (network), the
//! developer-cache and Homebrew views (read the real home folder), Ports (lists the Mac's
//! processes), and the keys that pre-fill package commands in a terminal tab.

use super::{Fixture, Ui};

/// Keys the monkey presses. Weighted by repetition.
const KEYS: &[&str] = &[
    // Movement, everywhere.
    "up",
    "up",
    "down",
    "down",
    "down",
    "home",
    "end",
    "pageup",
    "pagedown",
    "left",
    "right",
    "tab",
    "tab",
    "escape",
    "escape",
    "space",
    "backspace",
    "cmd-[",
    "cmd-]",
    // Views and overlays.
    "cmd-k g",
    "cmd-k h",
    "cmd-k i",
    "cmd-k p",
    "cmd-k e",
    "cmd-k x",
    "cmd-k d",
    "cmd-k s",
    "cmd-k m",
    "cmd-k f",
    "cmd-k c",
    "cmd-k n",
    "cmd-shift-p",
    "cmd-shift-g",
    "cmd-p",
    "cmd-shift-f",
    "cmd-alt-f",
    "cmd-shift-v",
    "cmd-shift-.",
    "cmd-f",
    // Inside views: sections, details, marks.
    "1",
    "2",
    "3",
    "4",
    "[",
    "]",
    ".",
    ",",
    "d",
    "h",
    "j",
    "l",
    "t",
    // Tabs.
    "cmd-t",
    "cmd-w",
    "cmd-1",
    "cmd-2",
    "ctrl-tab",
    "cmd-shift-t",
    // Selection and dialogs that only ask (no Return, so nothing is confirmed).
    "cmd-a",
    "shift-down",
    "shift-up",
    "f2",
    "f5",
    "f6",
    "f7",
    "cmd-shift-n",
    "cmd-alt-backspace",
    "cmd-r",
    "cmd-z",
    // Typing into filters and prompts.
    "a",
    "b",
    "s",
    "x",
    "/",
    "-",
];

fn project() -> Fixture {
    super::views::web()
        .file("left/web/src/main.ts", "export {}\n")
        .file("left/web/dist/out.js", "x")
        .file("left/rs/Cargo.toml", "[package]\nname = \"rs\"\n")
        .file("left/rs/target/debug/bin", "x")
        .file("left/deep/a/b/c/d.txt", "d\n")
        .file("right/one.txt", "1\n")
        .file("right/two.md", "# two\n")
}

/// A small deterministic generator (xorshift64*), so runs replay without extra crates.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[(self.next() % from.len() as u64) as usize]
    }
}

/// Prints the seed and the recent keys when the run fails.
struct Replay {
    seed: u64,
    keys: Vec<&'static str>,
}

impl Drop for Replay {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let tail = &self.keys[self.keys.len().saturating_sub(30)..];
            eprintln!(
                "\nmonkey failed: DUSKC_MONKEY_SEED={} after {} keys\nlast keys: {}\n",
                self.seed,
                self.keys.len(),
                tail.join("  ")
            );
        }
    }
}

fn run(seed: u64, steps: usize) {
    let mut ui = Ui::with(project(), "left", "right", |_| {});
    let mut rng = Rng(seed.max(1));
    let mut replay = Replay { seed, keys: Vec::new() };
    for _ in 0..steps {
        let key = rng.pick(KEYS);
        replay.keys.push(key);
        ui.keys(key);
        let p = ui.probe();
        for pane in [&p.left, &p.right] {
            if let Some(c) = &pane.cursor
                && pane.view.is_none()
                && pane.filter.is_none()
            {
                assert!(pane.rows.contains(c), "cursor on {c}, which isn't listed: {pane:#?}");
            }
        }
    }
    drop(replay);
}

fn steps() -> usize {
    std::env::var("DUSKC_MONKEY_STEPS").ok().and_then(|s| s.parse().ok()).unwrap_or(250)
}

#[test]
fn monkey_seeded() {
    if let Some(seed) = std::env::var("DUSKC_MONKEY_SEED").ok().and_then(|s| s.parse().ok()) {
        run(seed, steps());
        return;
    }
    for seed in [1, 2, 3] {
        run(seed, steps());
    }
}

#[test]
fn monkey_seed_4() {
    run(4, steps());
}

#[test]
fn monkey_seed_5() {
    run(5, steps());
}
