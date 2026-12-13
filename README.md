<div align="center">

<img src="docs/images/icon.png" width="128" height="128" alt="Dusk Commander icon">

# Dusk Commander

**The two-pane file manager for people who live in code.**<br>
Fast, keyboard-first and native to macOS. Files, archives, servers, containers and Git, side by side.

[![Latest release](https://img.shields.io/github/v/release/ejci/dusk-commander?label=latest&color=3b82f6)](https://github.com/ejci/dusk-commander/releases/latest)
[![macOS 13+](https://img.shields.io/badge/macOS-13%2B-555?logo=apple)](#install)
[![Apple silicon](https://img.shields.io/badge/Apple%20silicon-native-555)](#install)
[![License: Apache 2.0](https://img.shields.io/badge/license-Apache%202.0-555)](LICENSE)

[**Download the latest version**](https://github.com/ejci/dusk-commander/releases/latest) ·
[Install with Homebrew](#install) ·
[User guide](docs/README.md)

<img src="docs/images/tour.gif" width="880" alt="A short tour: previews that follow the cursor, Git changes and history, the Command Palette, project dependencies and Copy as LLM Context">

</div>

## Why you'll like it

- **Two panes, zero friction.** Copy with `F5`, move with `F6`, undo with `⌘Z`. Filter by typing, jump
  anywhere with `⌘P`, find any command with `⇧⌘P`.
- **Everything opens like a folder.** Zip, tar and 7z archives, SFTP servers through your own `ssh` config,
  Docker containers, images and volumes, even old Git commits. Same panes, same keys.
- **See before you open.** Code with syntax highlighting, Markdown, images and app signatures preview in
  the other pane and follow the cursor.
- **Knows your projects.** Git changes, diffs and history; scripts and dependencies for npm, pnpm, Cargo
  and more; Compose stacks and containers with live stats.
- **Ready for AI work.** Token counts for any selection, one-key copy as LLM context with secrets left
  out, and the rules and settings of Claude Code, Codex, Cursor and others in one place.
- **Safe by design.** Git stays read-only, package updates are typed into a terminal for you to run,
  Trash is undoable, and nothing leaves your Mac.
- **Built for speed.** Written in Rust and drawn on the GPU with [GPUI](https://www.gpui.rs), the
  framework behind the Zed editor. Folders with 100,000 files scroll smoothly.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/light--window.png">
  <img alt="Dusk Commander: a project folder on the left with Git, project and AI badges, and a preview of its README on the right" src="docs/images/main--window.png">
</picture>

## Install

With [Homebrew](https://brew.sh):

```bash
brew install --cask ejci/tap/dusk-commander
```

Or download the latest version from the [Releases page](https://github.com/ejci/dusk-commander/releases),
unzip it and drag **Dusk Commander** to your Applications folder.

Dusk Commander needs a Mac with Apple silicon and macOS 13 Ventura or later. The Homebrew cask also installs
the `duskc` command, so `duskc .` opens the folder you're in. If you downloaded the app, choose
**Dusk Commander → Install Command Line Tool…** to add it.

## A quick tour

### Two panes, one keyboard

Each pane has tabs, history and its own selection. `F5` copies the selection to the other pane, `F6` moves
it, `⌘Z` undoes it. Type a few letters to filter a folder, `⌘P` to jump to a folder you've been to or a file
below the current one, `⇧⌘P` for every command. Three keyboard profiles come built in: macOS, classic commander (F-keys) and Vim.

<img alt="Syntax-highlighted preview of a TypeScript file in the right pane" src="docs/images/code--preview.png">

Previews open in the other pane and follow the cursor: code with syntax highlighting, Markdown, images,
property lists, and the signature and quarantine details of apps. Close the preview and the pane is
exactly as you left it. Compare two files side by side, or two folders on any pair of locations and sync
the differences.

### Archives, servers and containers

Zip, tar and 7z archives open like folders. `sftp://` locations go through your own `ssh` and
`~/.ssh/config`, so jump hosts, agents and keys work as they do in your terminal. A Docker container, image
or volume opens as a folder too. Copy between any two of them with `F5`. Mark a production host as
dangerous and every destructive action on it asks you to type its name.

### Git, read-only

<img alt="The Git view: changed files on the left, a side-by-side diff on the right" src="docs/images/git--changes.png">

Folders in a repository show the branch and each file's status. `⌘K G` lists the changes with a diff of
each, `⌘K H` the history with every commit's files. Lockfile changes are summarized as packages added,
removed and updated. Dusk Commander never writes to a repository; when you're ready to commit,
"Open in Git App" hands the folder to Fork, Tower, GitHub Desktop or whichever client you use.

### Projects and packages

<img alt="The dependencies of a pnpm project, with declared, locked and installed versions" src="docs/images/projects--dependencies.png">

In a project folder, a badge shows the package manager and the toolchain it pins. `⌘K P` lists the
project's scripts, Makefile targets and other tasks; pick one and it runs in the drawer. `⌘K E` lists
dependencies with their declared, locked and installed versions. There are views for Homebrew, for local
ports and dev servers, and for build folders you can clear out (`node_modules`, `target`, `DerivedData`)
with their sizes.

### Docker

`⌘K D` opens a view of the Docker or Podman engine: Compose stacks, containers, images and volumes, with live
CPU and memory, logs, and inspect details where secret-looking values are masked. Start, stop and restart
from the keyboard, or open a shell in a terminal tab. It works with Docker Desktop, OrbStack, Colima,
Rancher Desktop and Podman.

### For work with AI assistants

<img alt="The Copy as LLM Context dialog with a token budget and the files it will include" src="docs/images/ai--context.png">

The status line estimates the tokens in a selection. `⇧⌘C` copies files as XML or Markdown context for an
LLM, with a budget bar and a file tree; secrets, lockfiles and generated files are left out, and a scan
warns about keys in what remains. `⌘K I` shows the rules, commands, MCP servers and settings of Claude Code,
Codex, Cursor, Gemini and other tools in one place, and points out where `AGENTS.md` and `CLAUDE.md` have
drifted apart.

## Why I built it

Dusk Commander is a hobby project, built mostly out of nostalgia and curiosity.

I grew up with [Norton Commander](https://en.wikipedia.org/wiki/Norton_Commander), and two panels side by
side have felt like the right way to handle files ever since. Over the years I used
[Midnight Commander](https://midnight-commander.org) in the terminal and liked
[muCommander](https://www.mucommander.com), though as a Java app it never felt quite at home on the Mac.
These days I enjoy [Marta](https://marta.sh). Each of them shaped what I wanted: the speed of the classics,
a truly native Mac app, and a tool that understands the projects I work on every day.

Then the Zed team released [GPUI](https://www.gpui.rs), the GPU-accelerated UI framework behind their
editor, and I wanted a reason to build something real with it. Dusk Commander is that reason.

It started as a project for fun, and that's still what it is: no company and no business plan, just a
file manager I enjoy using every day. If you enjoy it too, that makes it even better.

## Safe by default

- Moving to the Trash never asks, and `⌘Z` puts things back. Deleting permanently always asks.
- Files replaced during a copy go to the Trash first.
- Dusk Commander never commits, stages, fetches or pushes, and never runs a package install or update.
- SSH host keys are checked by OpenSSH as configured; Dusk Commander never loosens that.
- No telemetry. Crash reports stay on your Mac.

[Safety and privacy](docs/guide/safety-and-privacy.md) lists exactly what it will and won't do.

## Documentation

The [user guide](docs/README.md) covers every feature, with references for all
[keyboard shortcuts](docs/reference/keyboard-shortcuts.md), [commands](docs/reference/commands.md) and
[settings](docs/reference/settings.md). Settings live in `~/.config/duskc/config.toml`, which the Settings
window (`⌘,`) edits for you without losing your comments.

## Feedback

Choose **Help → Report a Bug…** in the app. It opens a new GitHub issue with your Mac and app versions
filled in, which you can read and edit before you submit it. Ideas and questions are welcome in
[issues](https://github.com/ejci/dusk-commander/issues) too. To report a security problem privately, see
[SECURITY.md](SECURITY.md); to contribute code, see [CONTRIBUTING.md](CONTRIBUTING.md).
[CHANGELOG.md](CHANGELOG.md) lists what changed in each version.

## Build from source

You need [rustup](https://rustup.rs) (it installs the Rust version pinned in `rust-toolchain.toml`) and
Xcode's command-line tools.

```bash
git clone https://github.com/ejci/dusk-commander.git
cd dusk-commander
cargo run -p xtask -- bundle --release
open "target/release/Dusk Commander Dev.app"
```

This builds **Dusk Commander Dev**, with a DEV badge on its icon. It has its own settings (`~/.config/duskc-dev`),
session, logs and macOS permissions, so it never mixes with an installed Dusk Commander.

[Testing](docs/testing.md) describes the unit, UI and screenshot tests.

## License

Dusk Commander is made by [Miroslav Magda](https://github.com/ejci) and released under the [Apache License 2.0](LICENSE). You may use,
change and share the code, including in your own projects. If you redistribute it or something built from it,
include the [NOTICE](NOTICE) file, which credits the original author.

The license covers the code, not the name or the icon: "Dusk Commander" and its icons stay with the project.
If you publish a modified version, give it its own name and icon.
