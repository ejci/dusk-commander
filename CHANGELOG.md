# Changelog

All notable changes to Dusk Commander are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.1] - 2026-12-13

### Added

- The Docker view on a server opened over SFTP shows that server's engine, over the same SSH connection.
  `⇧⌘D` lists the servers open in either pane. This works on Mac servers too, where `docker` isn't on the
  `PATH` of an SSH session: the server's Docker socket is forwarded instead.

## [0.1.0] - 2026-12-13

The first public version. Everything below is new.

### Files
- Two panes with tabs, history, quick filter and Jump (`⌘P`) to visited folders and files.
- Copy, move, rename, batch rename, Trash and undo/redo, with a task queue for long transfers.
- Previews in the other pane: code with syntax highlighting, Markdown, images, property lists and
  app signing details. Quick Look, Open With, Finder tags, iCloud download and free-up.
- File compare, folder compare and sync between any two locations.
- Content and name search, folder sizes, and a cleanup view for build folders.

### Locations
- Zip, tar and 7z archives, including encrypted ones, open like folders.
- SFTP through the system `ssh` and `~/.ssh/config`.
- Docker and Podman containers, images and volumes as folders.
- Locations can be marked as dangerous, so destructive actions on them ask you to type the name.

### Developer tools
- Read-only Git: status marks, branch badge, changes with diffs, history, branches and worktrees,
  and summaries of lockfile changes. "Open in Git App" hands off to your Git client.
- Projects: package manager and toolchain badges, scripts and tasks, dependencies with declared,
  locked and installed versions, Homebrew, and local ports.
- Docker view: Compose stacks, containers, images and volumes, with live stats, logs, inspect
  details and a shell in a terminal tab.
- Terminal drawer and Command Runner.
- Copy as LLM Context with token estimates and secret scanning, and the AI Config Inspector.

### App
- Command Palette, three keyboard profiles (macOS, classic commander, Vim) and custom keymaps.
- Settings window that edits `~/.config/duskc/config.toml` without losing comments.
- Light and dark themes and a choice of app icons.
- Help → Report a Bug opens a prefilled GitHub issue.

[Unreleased]: https://github.com/ejci/dusk-commander/compare/v0.1.1...HEAD
[0.1.1]: https://github.com/ejci/dusk-commander/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/ejci/dusk-commander/releases/tag/v0.1.0
