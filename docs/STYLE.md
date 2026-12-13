# Writing the docs

How the user guide in `docs/` is written. Follow it for every page.

## Voice

- Write for a Mac user who knows files and a terminal, not for Rust developers.
- Second person, present tense, plain words, short sentences. "Press `F5` to copy the selection to the other pane."
- Say what happens, then how. Lead with the task ("Copy files to the other pane"), not the feature name.
- No marketing words: powerful, seamless, blazing, effortless, simply, just, easily, robust, leverage.
- No filler openings ("In this guide…", "Whether you're…", "Let's…"), no closing summaries, no emoji.
- Don't stack lists of three for rhythm. Don't overuse dashes. One idea per sentence.
- Be exact about limits and safety: what isn't undoable, what asks first, what never happens.

## Facts

- The app is the source of truth. Check every shortcut in `crates/dusk_ui/src/keymap.rs`, every palette name in
  `crates/dusk_ui/src/commands.rs`, every setting in `crates/dusk_ui/src/settings.rs`, and behaviour in the code
  of the feature. `SPEC.md` describes intent and can be out of date; where it disagrees with the code, the code wins.
- Don't document what isn't built.

## Format

- Each page: `# Title`, a short paragraph on what the page covers, then `##` sections per task, `###` for details.
- Shortcuts in code spans with macOS symbols, as the reference pages write them: `⇧⌘P`, `⌘K G` (two steps),
  `F5`, `⌥⌘⌫`. Menu paths with arrows: **Help → Report a Bug…**. Palette commands in quotes as shown in the
  palette: "Git: Show History".
- Mention the default profile's shortcut. Link to [Keyboard shortcuts](reference/keyboard-shortcuts.md) for the rest.
- Settings: name them as the Settings window does and give the key: **Folder sizes** (`panes.folder_sizes`).
  Link to [Settings](reference/settings.md).
- Use tables only for genuinely tabular things (columns of a view, keys of a view).
- Screenshots come from the UI snapshot runner (fixture data only, nothing personal):
  `![Alt text](../../ui-snapshots/baselines/<scenario>--<name>.png)`. Use them where a picture explains faster
  than text, not on every section.
- Links between pages are relative (`git.md#history`).
