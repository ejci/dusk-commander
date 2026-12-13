# Settings

<!-- Generated from the app's source by `DUSKC_UPDATE_DOCS=1 cargo test -p dusk_ui docs_reference`. Don't edit by hand. -->

Every setting, as the Settings window (`⌘,`) shows it. The window edits `~/.config/duskc/config.toml`; you can also edit the file by hand, and changes apply when it's saved. See [Customizing](../guide/customizing.md).

## General

| Setting | What it does | `config.toml` key | Default |
|---|---|---|---|
| Restore tabs at launch | Reopen the tabs and folders from last time. | `general.restore_session` | `true` |
| Left pane starts at | Used when there is no session to restore. ~ is your home folder. | `general.start_left` | `"~"` |
| Right pane starts at | Used when there is no session to restore. | `general.start_right` | `"~"` |
| Show hidden files | Applies to every tab. ⇧⌘. toggles them until the next change here. | `general.show_hidden` | `false` |
| Appearance | Follow macOS, or always light or dark. | `general.appearance` | `"system"` |
| Light theme | Built-in, or a file in the themes folder. | `general.light_theme` | `"Dusk Light"` |
| Dark theme | Built-in, or a file in the themes folder. | `general.dark_theme` | `"Dusk Dark"` |
| App icon | Shown in the Dock while Dusk Commander runs. Finder and a closed app keep the bundle's icon (Obsidian). | `general.app_icon` | `"obsidian-columns"` |
| Icon version | Light or dark version of the icon, or the one matching the appearance. | `general.app_icon_style` | `"auto"` |

## Panes & Columns

| Setting | What it does | `config.toml` key | Default |
|---|---|---|---|
| Sort by | How new tabs are sorted. Click a column header to change one tab. | `panes.sort` | `"name"` |
| Ascending | A to Z, smallest first, oldest first. | `panes.sort_ascending` | `true` |
| Dates | “Today at 14:32”, or 2026-12-07 14:32. | `panes.date_format` | `"relative"` |
| Row height | Height of rows in file lists. | `panes.row_height` | `"regular"` |
| Columns | Shown after Name, top to bottom = left to right. | `panes.columns` | `["size", "modified"]` |
| Preview search results | Find in Files opens the Detail tab in the other pane, following the selected result. | `panes.auto_detail` | `true` |
| Preview opens on | What a file's preview shows first: its content or its info. The preview's Content / Info switch (or I) flips it. | `panes.preview_shows` | `"content"` |
| Folder sizes | New tabs measure every folder's total size, with bars. ⌘K S turns it on or off for a tab. | `panes.folder_sizes` | `false` |

## File Operations

| Setting | What it does | `config.toml` key | Default |
|---|---|---|---|
| Copy what symlinks point to | Default of the checkbox in the Copy dialog. Off copies the links themselves. | `file_operations.follow_symlinks` | `false` |
| Ask before copying or moving | F5 and F6 show a dialog first. Paste never asks, as in Finder. | `file_operations.confirm_transfers` | `true` |
| Clone files on APFS | Copies on the same APFS volume are instant and share space until changed. Used only when all metadata below is kept. | `file_operations.clone_files` | `true` |
| Keep permissions | Off: copies get standard permissions (rw-r--r--). | `file_operations.preserve_permissions` | `true` |
| Keep extended attributes | Quarantine flags, download origins and other attributes. Local copies only. | `file_operations.preserve_xattrs` | `true` |
| Keep access control lists | Local copies only. | `file_operations.preserve_acls` | `true` |
| Keep Finder tags | Independent of the extended attributes switch. Local copies only. | `file_operations.preserve_tags` | `true` |
| Write files atomically | Each file is written under a hidden name and renamed into place when complete. | `file_operations.atomic_writes` | `false` |
| Verify copies | Read each copy back and compare its blake3 hash with the source. Takes about twice as long. | `file_operations.verify_copies` | `false` |
| Compare Folders time tolerance | Modification times this many seconds apart count as equal (FAT keeps 2-second times, SFTP whole seconds). | `file_operations.compare_mtime_tolerance` | `2` |

Always on, and not a setting:

- **Replaced items go to the Trash.** When a copy replaces an item, the old one is moved to the Trash, not deleted.
- **Permanent delete always asks.** Delete Immediately shows a confirmation every time.
- **iCloud files are never downloaded on their own.** Listing or previewing a folder never downloads files that are only in iCloud.

## Keyboard

| Setting | What it does | `config.toml` key | Default |
|---|---|---|---|
| Keyboard profile | Built-in shortcuts. Your own bindings go in keymap.toml. | `keymap.profile` | `"default-macos"` |
| Type to filter | Typing in a file pane filters it. Vim always uses /. | `keymap.type_to_filter` | `true` |

## Archives

| Setting | What it does | `config.toml` key | Default |
|---|---|---|---|
| Warn above | Compressed tarballs are read in full once to list them. Larger ones show a warning while Dusk Commander reads. | `archives.index_warning_mb` | `512` |
| Cache for nested archives | Archives inside archives are copied to ~/Library/Caches/Dusk Commander first, up to this much. | `archives.scratch_cache_mb` | `2048` |

Always on, and not a setting:

- **Unsafe archives are never opened.** Archives with entries that would land outside their folder (../, symlinks out) are refused.
- **Archives open read-only.** Dusk Commander never changes an archive. Copy items out with F5.

## Search

| Setting | What it does | `config.toml` key | Default |
|---|---|---|---|
| Skip ignored files | Content search leaves out what .gitignore, .ignore and Git's global excludes ignore. | `search.respect_ignore_files` | `true` |
| Skip files larger than | Very large files are left out of content search. | `search.max_file_size_mb` | `50` |

## AI & Context

| Setting | What it does | `config.toml` key | Default |
|---|---|---|---|
| Model budget | Selections show an estimate (~5.1k tokens) measured against this context size. | `ai.budget_tokens` | `200000` |
| Warn at | The estimate turns amber at this share of the budget, red past it. | `ai.warn_percent` | `80` |
| Budget presets | Offered in Copy as LLM Context, comma-separated: 128k, 200k, 1M. | `ai.budget_presets` | `["128k", "200k", "1M"]` |
| Context format | Copy as LLM Context wraps files in <file path="…"> tags or Markdown code blocks. | `ai.format` | `"xml"` |
| Tree header | Start a pack with a tree of the included files. | `ai.tree_header` | `true` |
| Skip generated files | Minified files, source maps and files marked @generated or DO NOT EDIT. | `ai.skip_generated` | `true` |
| Secret guard | Scan packed text for keys, tokens and private keys, and offer to redact them. | `ai.secret_guard` | `true` |
| Read files up to | Larger files are estimated from their size (about 4 bytes per token). | `ai.file_cap_mb` | `5` |
| Read at most | After this much, the rest of a selection is estimated from size. | `ai.total_cap_mb` | `50` |

Always on, and not a setting:

- **Secret files are left out.** .env files, keys and credentials stay out of every pack unless you include one, once, after a confirmation.

## Terminal & Agents

| Setting | What it does | `config.toml` key | Default |
|---|---|---|---|
| External terminal | ⌘K T opens it in the active pane's folder. | `terminal.app` | `"terminal"` |
| Shell | The drawer terminal's shell (Ctrl+`), started as a login shell. Empty: your login shell. | `terminal.shell` | `""` |
| Text size | The drawer terminal's text size. | `terminal.font_size` | `12` |
| Scrollback | Lines kept above the screen. | `terminal.scrollback` | `10000` |
| Follow the file pane | The pane follows the shell's cd; the shell follows the pane only while it waits at a prompt with nothing typed. | `terminal.follow_pane` | `true` |
| zsh integration | Reports prompts and the folder to Dusk Commander (OSC 133 / OSC 7) from a small file loaded before your own .zshenv. | `terminal.shell_integration` | `true` |
| Custom commands | Run from the Command Palette (Run: <name>). Placeholders become whole arguments, never shell text. | `commands` | `[]` |

Always on, and not a setting:

- **Commands never go through a shell unless asked.** argv templates run directly; with shell = true every substituted value is quoted.

## Docker

| Setting | What it does | `config.toml` key | Default |
|---|---|---|---|
| Engine | The Docker context the Docker view (⌘K D) opens on, e.g. orbstack or colima. Empty: the Docker CLI's current context. | `docker.engine` | `""` |
| Log lines | How much of a container's log is loaded before new lines are followed. | `docker.log_lines` | `1000` |
| Danger engines | Engines marked [docker.contexts.<name>] danger = true get a red header; removing containers or files in them asks for the context name. | `` | — |

Always on, and not a setting:

- **Dusk Commander never pulls images.** Reading a volume borrows an image that is already present; images are only read, never downloaded.
- **Images and volumes open read-only.** Their files can be previewed, compared and copied out, but not changed.
- **Removing a container asks first.** F8 on a stopped container shows a confirmation.

## Git

| Setting | What it does | `config.toml` key | Default |
|---|---|---|---|
| Show Git status | In folders inside a repository: the branch with ↑ahead ↓behind in the path bar, a letter on changed files (M, A, D, ?, U) and a dot on folders with changes inside. | `git.status` | `true` |
| Status limit | Repositories with more tracked files than this show only the branch. | `git.status_limit` | `200000` |
| Mark ignored files | Show ! on files and folders Git ignores. | `git.show_ignored` | `false` |
| Git app | Git: Open in Git App runs this, comma-separated, {repo} for the repository: e.g. open, -a, Fork, {repo}. Empty: the first installed of Fork, Tower, Sublime Merge, GitHub Desktop, GitKraken, Sourcetree. | `git.app` | `[]` |

Always on, and not a setting:

- **Git is read-only.** Dusk Commander never stages, commits, fetches, pushes or switches branches, and reading status never rewrites .git/index. Changes happen in your Git app.

## Projects

| Setting | What it does | `config.toml` key | Default |
|---|---|---|---|
| Show project badge | In a project folder: the package manager and pinned toolchain versions in the path bar, e.g. pnpm 9.12 · node 22.11 (mise). Read from files; a click opens the Scripts view (Cmd+K P). | `projects.badge` | `true` |

Always on, and not a setting:

- **Tasks run only when you pick them.** Opening a folder never runs a package manager. A script runs only when you press Return on it in the Scripts view.
- **Package changes are never run for you.** Install, add, remove, upgrade and the like only ever open in a terminal tab, pre-filled, for you to run. Manifests and lockfiles are never edited.
- **Registry checks only when you ask.** The Dependency view looks up newer versions on npm or crates.io only after you press O in it, for that project. Homebrew is read from its own files; brew is never run.
- **Cleanup and stopping processes ask first.** Build folders go to the Trash (Undo puts them back) only after you confirm. A process is asked to quit, and forced only if you confirm again.

## Connections

| Setting | What it does | `config.toml` key | Default |
|---|---|---|---|
| ssh program | sftp:// locations connect with this ssh and your ~/.ssh/config: aliases, keys, agents, ProxyJump. | `ssh.program` | `"/usr/bin/ssh"` |
| Danger locations | Hosts marked [ssh.hosts.<name>] danger = true get a red header; deleting, moving or copying onto them asks for the host name. | `` | — |

Always on, and not a setting:

- **Host keys are checked by OpenSSH.** Dusk Commander never passes options that weaken host-key checking. New keys are shown for you to confirm.
- **Passwords are never stored.** SSH and archive passwords go straight to ssh or the archive and are forgotten after use.
- **Dropped connections resume.** A copy whose connection drops retries the file up to 5 times, waiting longer each time.

## Advanced

| Setting | What it does | `config.toml` key | Default |
|---|---|---|---|
| Log level | Detail in ~/Library/Logs/Dusk Commander/duskc.log. Applies at the next launch. | `advanced.log_level` | `"info"` |

Always on, and not a setting:

- **No telemetry.** Dusk Commander sends nothing anywhere.
- **Crash reports stay on this Mac.** They are written next to the log and never sent.

