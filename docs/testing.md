# Testing Dusk Commander

Three kinds of automated test cover the app, plus the hand checks listed in SPEC §5.

| Layer | What it catches | Command | Time |
| --- | --- | --- | --- |
| Unit tests | logic in every crate (VFS, transfers, Git, parsers, keymap, settings coverage) | `cargo test --workspace` | ~1 min |
| 1. Headless UI tests | a key does the wrong thing, a view doesn't open or close, a dialog doesn't ask, Undo fails, a panic while drawing | `cargo test -p dusk_ui ui_tests` | ~20 s |
| 2. Random-key stress test | crashes and impossible states from key sequences nobody thought of | `cargo test -p dusk_ui monkey` | ~15 s |
| 3. UI snapshots | anything that *looks* wrong: clipped text, overlapping rows, wrong colours, layout shifts | `cargo xtask ui-snapshots` | ~3 min |

Layers 1 and 2 run with `cargo test --workspace`. Layer 3 opens real windows, so it runs
only when asked.

## Layer 1: headless UI tests

`crates/dusk_ui/src/ui_tests/`. Each test builds the real `Workspace` in gpui's test
platform (no screen) over fixture folders in a temp directory, presses real keys through the
real keymap, and checks what a user would see through a *probe*: each pane's folder, rows,
cursor, selection, open view and Detail tab, plus the open overlay, dialog, toasts and what
⌘Z would undo. The window is laid out and painted after every step, so a panic while
drawing fails the test too.

```rust
#[test]
fn copy_asks_then_copies_and_undo_removes_it() {
    let mut ui = Ui::new(basic());
    ui.cursor_to("b.txt").keys("f5");
    assert_eq!(ui.probe().modal.as_deref(), Some("transfer"));
    ui.keys("enter");
    ui.wait("copied", |p| p.modal.is_none() && p.right.rows.contains(&"b.txt".to_string()));
    ui.undo();
    ui.wait("undone", |p| !p.right.rows.contains(&"b.txt".to_string()));
}
```

- `Fixture::new().file(path, text).dir(path).git(dir, args)` builds the folders. `left/` and
  `right/` are the panes' start folders.
- `ui.keys("cmd-k g down space")` presses chords as written in the keymap; `type_text`
  types into what has focus.
- `ui.wait(what, |probe| …)` waits for I/O (listing, Git, transfers) and on timeout prints
  the whole probe.
- `ui.undo()` waits until a job's undo step is recorded, then presses ⌘Z.

Files: `files.rs` (lists, selection, tabs, copy/move/rename/trash/delete, preview,
compare, pasteboard), `overlays.rs` (palette, Go to Location, Jump, search, batch rename,
folder compare, Get Info), `views.rs` (Git, Docker, AI Config, Scripts, views per tab),
`projects.rs` (Dependencies, Cleanup, Homebrew, Ports).

**Hermetic.** Application Support, configuration, the Trash (`DUSKC_TRASH_DIR`) and the
pasteboard (`DUSKC_PASTEBOARD`) are private to the test run; the only Docker engine is a
dead one from the tests' own Docker config (`DUSKC_DOCKER_DISCOVERY=config`); and every
hand-off to another app (open a file, Open With, Reveal in Finder, terminal, Get Info, the
Git app, URLs) does nothing (`DUSKC_NO_HANDOFF`). A test can't touch your files, Trash,
clipboard, Docker or other apps.

**Probes.** `Workspace::probe` and `Pane::probe` (`#[cfg(test)]`) are the only test hooks in
app code. When a test needs to see something new, add a field there rather than reaching
into private state from the test.

## Layer 2: random-key stress test

`ui_tests/monkey.rs` presses a few hundred random keys from a safe set (movement, every
view and overlay, tabs, selection, dialogs that only ask, typing) across a project fixture,
from fixed seeds, and fails on a panic or an impossible state (a cursor on a row that
isn't listed). On failure it prints the seed and the last 30 keys. To replay or run longer:

```bash
DUSKC_MONKEY_SEED=1234 DUSKC_MONKEY_STEPS=2000 cargo test -p dusk_ui monkey -- --nocapture
```

Return is never pressed (it would run scripts and confirm dialogs), nor are keys that start
a shell, open other windows, reach the network or read the real home folder.

## Layer 3: UI snapshots

`cargo xtask ui-snapshots` builds the release app, plays every scenario in
`ui-snapshots/scenarios/` in the real app, saves a picture of the window at each
`snapshot` step and compares it with `ui-snapshots/baselines/`. A picture fails when more
than 0.2% of its pixels change by more than a small tolerance. The report,
`target/ui-snapshots/report.html`, shows baseline, new picture and differences (in red)
side by side.

```bash
cargo xtask ui-snapshots                  # build, play all, compare
cargo xtask ui-snapshots git compare      # only these scenarios
cargo xtask ui-snapshots --no-build       # reuse target/release/duskc
cargo xtask ui-snapshots --update         # accept the new pictures as baselines
```

While it runs, each scenario's window appears for a few seconds above other windows (a
covered window doesn't draw) without taking the keyboard; keep typing elsewhere if you like.

**When a picture differs**, open the report. If the change is intended, run with `--update`
and commit the new baselines with the change. If not, it's a bug.

**Writing a scenario.** One step per line; `#` starts a comment:

```text
# Git view over a pnpm project.
left web                  # fixture folder for the left pane (`.` is the fixture root)
right files
size 1100x700             # window size (default 1100x700)
appearance dark           # or light
set panes.folder_sizes = true   # any config.toml key

keys cmd-k g              # chords, separated by spaces
type hello                # text into what has focus
idle                      # until both panes have loaded, then a little longer
wait 500                  # milliseconds
snapshot changes          # saves <scenario>--changes.png
```

Fixture folders (`xtask/src/snapshots.rs`, `make_fixtures`), rebuilt for every run at
`/tmp/duskc-ui-snapshots/fx` so paths in pictures never change:

- `files`: a few text, Markdown, JSON and Rust files, a subfolder, a `.env`.
- `files-b`: like `files` with differences, for folder compare.
- `web`: a pnpm project in Git (two commits, a modified lockfile, untracked files),
  `node_modules`, `dist`, `.nvmrc`, `CLAUDE.md` / `AGENTS.md` / `.claude/`.
- `rs`: a Cargo project with a `target` folder.
- A fixture home folder with a global `~/.claude/CLAUDE.md`, and one Docker engine that
  doesn't answer.

**Deterministic.** Every file's date is 15 Jan 2024 10:30 UTC, the app runs in UTC with
"now" fixed at 1 Jun 2026 (`DUSKC_FIXED_NOW`, so "2 years ago" stays true), `HOME` is a
fixture folder, and the same isolation as the headless tests applies. Pictures are taken
at 1x, so they match on any display. Two runs in a row give identical pixels.

**How it works.** With `DUSKC_SCENARIO` set, the app plays the scenario itself
(`crates/dusk_ui/src/scenario.rs`): keystrokes go through `Window::dispatch_keystroke`,
pictures come from `CGWindowListCreateImage` on its own window (no Screen Recording
permission needed), and the app quits when done. Nothing of this runs in a normal launch.

## Pictures for the README and docs

`cargo xtask readme-shots [--no-build] [name…]` plays the scenarios in `ui-snapshots/showcase/` and writes
the pictures to `docs/images/`. It uses the same scenario format as the snapshot tests, with two differences:

- The app runs on a made-up home folder, `/Users/Shared/demo`, with a believable project in it (`lumen`, a
  pnpm app with Git history by made-up authors, and `lumen-api`, a Cargo project). The folder is created for
  the run and removed afterwards, so the path bar reads like a real Mac's while nothing in the pictures comes
  from this one. Dates are relative to the fixed "now", so they read "Today at 11:42".
- Pictures are taken at the display's full resolution, with the window's corners transparent.
- `tour.scenario` becomes the animated `docs/images/tour.gif` instead of pictures. Each `snapshot` is a frame
  named `NN_HOLD`, where HOLD is how long it stays on screen in hundredths of a second.

These pictures aren't compared with anything; look at them before committing. Rerun the command when a change
alters how a pictured screen looks.

## Before committing

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo xtask ui-snapshots      # after any change to how something looks
```
