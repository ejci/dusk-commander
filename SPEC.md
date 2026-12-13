# Product & Technical Specification: `Dusk Commander`
**Version:** 1.12 (macOS-only Dual-Pane Daily Driver + Developer Cockpit)  
**CLI Binary:** `duskc` (supports `duskc .` / `duskc <left_path> <right_path>` / `duskc <uri>`)  
**Target Platform:** **macOS only** — Apple Silicon and Intel (universal binary), minimum macOS version decided in M1. Linux and Windows are explicit non-goals: Dusk Commander uses macOS APIs directly wherever they give a better result than a portable abstraction.  
**Core Stack:** Rust + `gpui` (pinned to one source — Zed's `gpui` or `gpui-ce` — chosen in M1 and recorded in `Cargo.toml`), a dedicated `tokio` I/O runtime, `gix` (read-only Git), `bollard` (Docker/Podman), `openssh-sftp-client` (SFTP over the system `ssh` binary, spawned by Dusk Commander; see §2.3), `nucleo`, `ignore` / `grep-searcher`, `tiktoken-rs`, `tree-sitter`, `tracing`.  
**Scope:** Phase 1 (Daily Driver MVP) → Phase 2 (Daily Driver Complete) → Phase 3 (Developer Cockpit) → Phase 4 (Ecosystem) → Phase 5 (Polish & Distribution). Work proceeds milestone by milestone (`M1`, `M2`, …) as defined in §5.

### Changes in 1.13
* **Agents removed from M11 (2026-12-12, user decision):** Launch Agent Here and Agent Change Review (baselines, `Cmd+K A` / `B` / `R`) were built as M11 part 2 and then taken out; they're kept in §7. The terminal drawer (part 1) stays. Context Cart and Skeleton Mode were dropped from M11 too (§7); M11 ends with the AI Config Inspector.

### Changes in 1.12
* **Archive URIs** are written `<format>:<container URI>!<path>` (`zip:local:///a.zip!/docs`, nestable: `tar:zip:local:///a.zip!/b.tar!/`). Inside them `%` is `%25` and `!` is `%21`; the last `!` separates the container from the path. Leaving an archive root goes to its folder (§4.2).
* **Unsafe archives are refused whole:** an archive with any `..` or absolute path, a NUL in a name, a symlink that is absolute or leaves the archive, or an entry under a symlink or file is not opened at all (`VfsError::UnsafeArchive`), rather than hiding the bad entries (§2.3). The transfer engine also refuses a destination name that is not a plain name.
* **Pane rows** start with `..`, show the macOS icon for each item (by type for files, per folder for local folders), and `←` / `→` go up / open or preview (§2.1, §2.7). The key bar under the panes spans the window in equal-width buttons that show the active profile's simplest shortcut and run the command when clicked.
* **Columns are configurable:** `panes.columns` lists the columns after Name in order (`size`, `modified`, `created`, `permissions`); Settings → Panes & Columns shows each with a switch and up/down buttons. `panes.auto_detail` decides whether Find in Files opens the Detail tab by itself. Folder sizes stay in M7.
* **Built-in themes:** besides Dusk Light / Dusk Dark, Dusk Commander ships Paper, Mint and High Contrast Light, and Graphite, Midnight, Forest and High Contrast Dark, written as ordinary theme files (`crates/dusk_config/themes/`); a test checks that text meets 4.5:1 contrast. Settings → General picks them from preview cards. A user file with the same name replaces a built-in.
* **Open in External Terminal and custom commands (M5):** `Cmd+K T` opens the configured terminal in the pane's folder; `[[commands]]` run from the palette as argv templates, with shell mode quoting every value (§2.6).
* **Copy as LLM Context (M5, `Cmd+Shift+C`):** dialog with budget presets, format, tree header, destination, included and skipped lists, secret guard with redaction; settings remembered per repository (§2.6).
* **Token counter (M5):** selections show an estimated token count in the status line, measured against `ai.budget_tokens`; Settings → AI & Context (§2.6).
* **Config hot reload fix:** the configuration folder and `themes/` are watched with separate tokens, and the watch is re-armed when either folder appears. Before, a missing `themes/` folder (any setup made by First Launch) ended both watches, so hand edits to `config.toml` needed a restart.
* **Title bar path:** the title bar shows the active location as people read it (`~/src/duskc`, `~/a.zip › docs`). Click copies the full path; double-click opens Go to Location with it, selected, ready to edit or paste over. The start-folder fields in First Launch and Settings gain a Choose… button (macOS folder picker).
* **Settings gains a Search section** (`search.respect_ignore_files`, `search.max_file_size_mb`); the Archives section has `archives.index_warning_mb` and `archives.scratch_cache_mb` (§2.10).

### Changes in 1.11
* **Keyboard profile lives in `config.toml`** (`keymap.profile`, §2.10); `keymap.toml` holds only overrides, one table per context (`[FilePane]` with `"cmd-k r" = "Reload"`, or `= false` to remove a built-in binding). Settings writes the profile the same way as every other setting.
* **Config locations can be redirected** with `DUSKC_CONFIG_DIR` and `DUSKC_SUPPORT_DIR` (used by benchmarks and tests so they never touch the user's files).

### Changes in 1.10
* **VFS contract refined in M2** (§4.2): `instance_key` decides when `rename` / `copy_within` may be used; `WritableFs` gains `create_symlink`; `rename` never replaces an existing item; `remove` returns where a trashed item went; `copy_within` takes a shared progress/pause counter and never leaves a partial file.

### Changes in 1.9
* **Copy as LLM Context dialog** defined: budget bar, format/options/destination, included and skipped lists with per-pack overrides (§2.6).
* **First Launch** (M3): a three-step, skippable welcome — Full Disk Access, keyboard profile, start locations and the optional `duskc` command-line tool (§2.10).

### Changes in 1.8
* **iCloud Drive & FileProvider dataless awareness:** `LocalFs` detects `EntryMeta.dataless` (`SF_DATALESS` / `NSURLUbiquitousItemDownloadingStatusKey`) so Folder Sizes, Directory Compare, Preview, and Token Counter never auto-hydrate cloud files (M2); M8 adds explicit `Download Now` and `Free Up Space` actions.
* **File Compare & Safe `.env` Key Diff (`Cmd+K F`, M7):** Side-by-side Detail diff of focused files across both panes and any VFS pair, defaulting to key-only diff with masked values for `.env*` files.
* **macOS Binary `.plist` & `.app` Inspection (M8):** Detail tab decodes binary `.plist` files and displays `.app`/binary `codesign`, notarization, and `com.apple.quarantine` status with confirmed quarantine removal.
* **AI Context Safeguards & Cart:** Content-level secret redaction guard in Copy as LLM Context (M5). (A cross-folder Context Cart was planned for M11 and dropped: §7.)
* **Local Ports & Dev Servers (`ports://`, `Cmd+K L`, M13)** and optional macOS developer cache targets (`DerivedData`, `iOS DeviceSupport`, CoreSimulator, Homebrew/Cargo/pnpm caches) in Build-Folder Cleanup (`Cmd+K X`, M13).
* **Parked Future Power Views (§7):** Added `launchd://`, SQLite/Parquet viewer, `.pkg`/`.dmg` inspection, `apfs-snapshot://`, `dupes://`, `links://`, virtualized hex/checksum viewer, named Workspaces, and `k8s://`.

### Changes in 1.7
* **Settings window** (`Cmd+,`): a native settings window that edits `config.toml` in place, with sections for every feature area and locked rows for safety rules (§2.10).

### Changes in 1.6
* **Compose badge:** folders with a Compose file show `compose: <project> · N running` in the pane header; clicking it or `Cmd+K D` opens the Container View filtered to that project (§2.5).
* New **Project & Package Awareness** (§2.11, milestone M13): project badge with toolchain versions, Scripts view, readable lockfile diffs, Dependency view, Homebrew view, and build-folder cleanup. Picked tasks run directly; package changes only ever open a pre-filled command in the terminal for the user to confirm.

### Changes in 1.5
* Git integration is strictly **read-only**: Dusk Commander shows what is going on in a repository but never changes it. Staging, discarding, committing, push/pull/fetch, branch switching and the worktree manager move to Possible Future Improvements (§7). Former M11 (Git Write) is removed; later milestones are renumbered (Embedded Terminal & Agents is now M11, Docker is M12).
* Agent Change Review keeps its baseline in Dusk Commander's own cache instead of writing objects into the repository.

### Changes in 1.4
* Strictly dual-pane: the Inspector column is removed. Previews, diffs, commit details and container logs open as a temporary **Detail tab** in the opposite pane, layered over that pane's location (§2.1).

### Changes in 1.3
* Dusk Commander is macOS-only. All Linux/Windows requirements are removed; M8 is now **macOS Integration** (Quick Look, Open With, Finder tags, Services, Spotlight, menu bar, Homebrew cask).
* Trash restore uses `NSFileManager.trashItem`'s resulting URL; compare/sync matches names across Unicode normalization forms (APFS vs. Linux servers).

### Changes in 1.2
* Phase 1 cut down to a shippable macOS MVP split into milestones M1–M5; former Phase 1 extras moved to Phase 2.
* Git/Docker/diff output moved into an Inspector column (superseded in 1.4 by the Detail tab).
* Every pane location is a URI: file systems (`VfsUri`, layered for nesting) and non-file views (`ViewUri`).
* VFS trait split into `FileSystem` / `WritableFs` / `WatchableFs` + `ViewProvider`; byte-safe paths; defined metadata and error types; seekable reads; cancellation on every operation; copy engine in `dusk_core`.
* Keymap rebuilt around `Cmd+K` chords with an OS-reserved shortcut list enforced by tests.
* SFTP uses the system `ssh` binary; Git writes use the `git` CLI.
* Added: session restore, notification/error model, logging, config schema versioning, Full Disk Access handling, secret exclusion, argv-safe custom commands, dangerous-context marking, copy metadata policy.

---

## 1. Product Vision & Design Principles
**Dusk Commander** is a macOS-native, orthodox, keyboard-centric dual-pane file manager combining **Marta's minimalist macOS UX** with **Yazi's async Rust throughput** and **Zed's developer-native workflows** (Git, Docker/Podman, AI context packing, and terminal integration).

Its defining architectural thesis is **"Everything Is a Pane"**: each pane tab shows exactly one **location**, which is either a file system URI (`local://`, `sftp://`, `zip:`, `tar:`, `7z:`, `git-tree://`, `docker://`) or a view URI (`search://`, `git-status://`, `git-log://`, `docker-ps://`, `ai-context://`). Dual-pane transfers (`F5`), cross-VFS directory comparison, previews, and LLM context packing work identically across every file system, and view rows that represent files (search hits, changed files) expose their underlying file URI so the same operations apply to them.

Dusk Commander is **always exactly two panes**. Supplementary output — file previews, diffs, container logs, inspect data, commit details — opens as a temporary **Detail tab** in the opposite pane, layered over that pane's location. Closing it restores the pane exactly as it was, and transfers keep targeting the location underneath.

1. **Zero UI Thread Blocking:** Every directory scan, archive index, SFTP transfer, token count, Git status check, Docker API call, and content search runs on the cancellable I/O runtime. Scrolling never drops frames at the display's refresh rate (up to 120 Hz ProMotion), even in directories with 100,000+ entries.
2. **Keyboard-First, Mouse-Friendly:** Every operation is reachable via context-scoped keybindings or the fuzzy Command Palette, alongside native OS drag-and-drop and smooth trackpad scrolling. Built-in profiles never bind OS-reserved shortcuts and never bind the same chord twice within a context (enforced by tests, §2.7).
3. **Capability-Aware Unified VFS:** Local disks, SSH hosts, archives, historical Git trees, and containers implement one `dusk_vfs::FileSystem` trait with explicit capabilities and optional write/watch extensions (§4.2).
4. **Declarative & Hackable:** Versioned text configuration (`config.toml`, `keymap.toml`, `themes/*.toml`) with schema validation and live hot-reload.
5. **Safe by Default:** Destructive actions always confirm; overwritten files are recoverable; secrets are excluded from LLM context; production hosts are visibly marked.

---

## 2. Functional Requirements

Each feature is tagged with its milestone (see §5).

### 2.1 Panes, Layout & Navigation
* **Layout:**
  * **Dual-Pane (Default, M1):** Active Source Pane + Inactive Target Pane (`Tab` switches focus; `Cmd+U` swaps panes).
  * **Always two panes:** there is no third column and no global mode; the window is the Left Pane and the Right Pane at all times.
  * **Detail Tab (M3):** Context for the focused row of the active pane renders in the **opposite** pane as a temporary tab:
    * **Content:** file previews (syntax-highlighted code, Markdown, images, archive summaries, binary `.plist`, `.app`/binary signing & quarantine info, file info), Git diffs, commit details, container logs / inspect / stats, search-hit previews, agent-review diffs. Rendering is async and never blocks cursor movement in the active pane.
    * **Opening:** `Cmd+Shift+V` toggles a file preview. Views that need detail (`git-status://`, `git-log://`, `docker-ps://`, `search://`, agent review) open it automatically when they are opened.
    * **Following:** while open, it follows the cursor of the active pane.
    * **Layering:** it sits on top of the opposite pane's current tab, whose tab stays visible in the strip; a thin bar names the location underneath. One Detail tab per pane at most.
    * **Closing:** `Esc`, its ✕, `Cmd+Shift+V`, or switching to another tab in that pane closes it and restores the underlying location with cursor, selection and scroll intact.
    * **Transfers:** `F5` / `F6` / Directory Compare always target the location underneath, never the Detail tab.
    * **Focus:** `Tab` moves focus into the Detail tab (scroll, filter logs, select text) and back.
    * **Persistence:** Detail tabs are transient and are not restored by Session Restore.
  * **Pane Tabs (M1):** Independent tab strip per pane (`Cmd+T` new, `Cmd+W` close, `Cmd+Shift+T` reopen closed, `Cmd+1..9` switch).
  * **Pane History (M1):** Per-tab back/forward stack (`Cmd+[` / `Cmd+]`); `Backspace`, `Cmd+Up` or `←` navigates to the parent; `Enter` opens a directory or mounts an archive/commit/container. `→` opens a folder or archive, and on a file toggles the preview in the other pane. Folder listings start with a `..` row (not in search results or while filtering) that opens the parent; it is never selected or acted on, and a newly opened folder puts the cursor on it.
  * **Go to Location (M4, `Cmd+Shift+G`):** Type a path or any Dusk Commander URI.
* **Virtualized File Table (M1):**
  * Custom GPUI `Element` rendering only visible rows plus an overscan buffer; sorting and filtering run on the I/O runtime and swap in atomically.
  * Natural sort by default; configurable columns: `Name` (native OS icon + badges), `Size`, `Modified`, `Git Status` (M10), `Permissions`.
  * Hidden-files toggle (`Cmd+Shift+.`, matching Finder).
  * **Decoupled Cursor & Selection:** Arrow keys (or `j`/`k` in `vim-modal`) move the cursor; `Space`, `Shift+Arrows`, `+` (glob/regex select), `-` (deselect), `*` (invert), and `Cmd+A` manage the selection set.
* **Quick Select (M3):**
  * In **file panes** under `default-macos` and `commander-fn`, typing printable characters opens an inline fuzzy/substring filter (`nucleo`). Consequently, file-pane actions never use bare printable keys.
  * In **view panes** (`git-status://`, `git-log://`, `docker-ps://`, `search://`) and everywhere in `vim-modal`, filtering is opened explicitly with `/` or `Cmd+F`, which frees single letters for view actions (§2.7).
* **Frecency Jump (M4, `Cmd+P`):** Global fuzzy jump across visited locations, bookmarks, and recursive project files.
* **Content Search (M4, `Cmd+Shift+F`):** `ignore` + `grep-searcher` stream matching files and line hits into a `search://` view; hits expose their file URIs so users can preview, `F5`-copy, or pack them as LLM context.
* **Session Restore (M3):** Tabs, locations, pane layout and the window's frame (position, size, zoomed) persist across restarts; a frame no longer on a connected display opens centered instead (`~/Library/Application Support/Dusk Commander/`). Locations that no longer resolve (unmounted volume, unreachable host) reopen as an error placeholder, not a failure to launch.
* **CLI Integration (M1):** `duskc .` opens the current directory; `duskc <a> <b>` opens both locations in the left and right panes. Arguments may be plain paths or Dusk Commander URIs.

### 2.2 File Operations & Transfers
* **Standard Orthodox Operations (M2):**
  * Copy to Target (`F5`), Move to Target (`F6`), Rename (`Shift+F6` / `F2`), Create Directory (`F7` / `Cmd+Shift+N`), Move to Trash (`F8` / `Cmd+Backspace`), Permanent Delete (`Shift+F8` / `Cmd+Opt+Backspace`, always confirmed).
  * OS clipboard integration: `Cmd+C` copies selected files (and paths as text), `Cmd+V` pastes a copy, `Cmd+Opt+V` pastes as move (Finder semantics), `Cmd+Opt+C` copies full paths.
  * Bare `Backspace` only navigates to the parent directory.
* **Transfer Engine (M2, `dusk_core`):**
  * Cross-file-system transfers stream `open_read` → `open_write` with progress, pause, and cancellation. When source and destination are on the same file system instance, the engine first tries `WritableFs::copy_within`; `VfsError::Unsupported` falls back to streaming.
  * **Background Task Queue:** Status-bar progress pill expanding into a transfer drawer (pause, resume, cancel, live throughput, itemized per-file errors with retry).
  * **Conflict Modal:** `Overwrite`, `Overwrite if Newer`, `Skip`, `Rename`, plus `Apply to All`. "Newer" compares modification times using the coarser of the two file systems' `mtime_precision` as tolerance.
  * **Overwrite Safety:** Files replaced by `Overwrite` are moved to the OS trash first (where `supports_trash`) so overwrites are recoverable.
* **Copy Metadata Policy (M2 basic, M7 full):** Configurable preservation of modification time (always, M2), POSIX permissions, extended attributes, ACLs, and macOS Finder tags (M7). macOS local copies use `copyfile(3)`, which preserves metadata and clones on APFS.
* **Symlink Policy (M2):** Configurable `preserve_symlinks` vs. `dereference_symlinks` with per-transfer override; symlink loops are detected and bounded.
* **Copy-on-Write & Verified Writes (M7):** Clone fast path via `clonefile`/`copyfile` on APFS (falls back to a regular copy on HFS+, exFAT, and network volumes). Optional temp-file + atomic rename, and optional post-copy `blake3` verification.
* **Live Directory Watching (M2):** For `WatchableFs` locations, debounced events refresh visible panes without resetting cursor or selection. Event storms (e.g. `node_modules`, build output) are coalesced into a single rescan.
* **Undo / Redo (M7, `Cmd+Z` / `Cmd+Shift+Z`):**
  * Reversible log for local renames, moves, directory creation, trash, and overwrite (via the trash copy).
  * Trashing uses `NSFileManager.trashItem(at:resultingItemURL:)`; Dusk Commander records both the original path and the resulting location in the Trash, and undo moves the item back. (Finder's "Put Back" is not public API, so Finder cannot restore items Dusk Commander trashed — documented, not worked around.)
  * Operations on non-local file systems are not undoable; the UI says so before running them.
  * `Cmd+Z` is context-scoped: inside a text input (rename field, filter, palette) it edits text, not the file-operation log.
* **Batch Rename (M7, `Cmd+K N`):** Modal with regex search/replace, case transforms, counters, and metadata tokens, plus a live before/after preview and collision detection.
* **Directory Compare & Sync (M7, `Cmd+K C`):** Compares left vs. right across any file system pair (e.g. `local://` vs. `sftp://`, `local://` vs. `git-tree://`). Names are matched across Unicode normalization forms (macOS NFD vs. NFC on Linux servers and in archives) and case-insensitively when either side is case-insensitive. Default mode compares size + mtime with precision tolerance; content-hash mode is opt-in and shows the bytes it will need to read from remote file systems before starting. Differences can be selected for one-key sync.
* **File Compare & Safe `.env` Key Diff (M7, `Cmd+K F`):** Compares the focused file in the Left Pane against the focused file in the Right Pane across any VFS pair, opening a syntax-highlighted side-by-side diff in a Detail tab. For `.env*` files, defaults to **key-only diff** (missing, extra, and changed key names with values masked unless explicitly revealed for that diff).
* **Folder Sizes (M7, `Cmd+K S` or column toggle):** Recursive sizes computed on the I/O runtime with inline proportional bars; cancelled on navigation. The Detail tab uses them too: previewing a folder shows its total size, and previewing `..` shows the current folder as a visual breakdown of every item's size (requested 2026-12-12).

### 2.3 File System Backends
* **`LocalFs` (M1 read, M2 write/watch):**
  * Full-fidelity byte paths (see `VfsPath`, §4.2), including names created by other tools that are not valid UTF-8.
  * **macOS privacy (TCC):** Permission errors on protected locations (Desktop, Documents, Downloads, external/network volumes, Mail, etc.) return `VfsError::PermissionDenied { hint: FullDiskAccess }`, and the pane shows a banner with a button that opens the relevant System Settings pane.
  * Volumes: handles case-sensitive APFS volumes, external drives (exFAT/FAT with 2 s mtime precision), and SMB/NFS mounts (no FSEvents delivery — polling fallback for watching, and trash may be unavailable, in which case deletion requires the permanent-delete confirmation).
  * **iCloud Drive & FileProvider dataless files (M2 detection, M8 actions):** Inspects `SF_DATALESS` / `NSURLUbiquitousItemDownloadingStatusKey` to populate `EntryMeta.dataless` (shown with a cloud glyph). Folder Sizes, Directory Compare, Preview, and Token Counter never hydrate dataless files automatically so browsing never triggers unwanted multi-GB cloud downloads; M8 adds explicit `Download Now` and `Free Up Space` (`evictUbiquitousItem`) actions.
* **`ArchiveFs` (M4: zip, tar, tar.gz, tar.zst; M6: 7z, encrypted archives):**
  * `Enter` on an archive mounts it read-only, including archives nested inside other archives or on remote file systems (layered URIs, §4.2). Non-local or nested containers are first staged into a bounded scratch cache.
  * **Format-aware indexing:** zip reads its central directory; 7z reads its header (listing is fast, but reading one entry from a solid 7z block decompresses the whole block, so `seekable_read` is false for solid archives). Sequential streams (`.tar.gz`, `.tar.zst`) show async indexing progress, warn above a configurable size (default `512 MB`), and cache entry offsets in a bounded scratch cache.
  * **Encrypted archives (M6):** Password prompt; passwords are held in memory for the mount's lifetime only and never written to disk or logs.
  * **Security invariant:** Extraction canonicalizes every destination path and rejects `..` traversal (Zip Slip) and out-of-root symlinks.
  * RAR is out of scope until Phase 4 (requires the proprietary unrar library).
* **`SftpFs` (M6, `sftp://<host-alias>/path`):**
  * Uses the system `ssh` binary as transport (`ssh -s <host> sftp`, spawned by Dusk Commander with an argv array and spoken to with `openssh-sftp-client`; the `openssh` crate is not used because it always passes `StrictHostKeyChecking=accept-new` and `BatchMode=yes`), so `~/.ssh/config` (`Include`, `Match`, `ProxyJump`), agents (including 1Password/Secretive), certificates, FIDO keys, and ControlMaster multiplexing work exactly as in the user's terminal.
  * Host-key verification is delegated to OpenSSH (`StrictHostKeyChecking` as configured); Dusk Commander never passes options that weaken it. Unknown-host and password/passphrase prompts are surfaced through a Dusk Commander modal via `SSH_ASKPASS`.
  * Uses SFTP server-side copy (`copy-data` extension) for `copy_within` when the server supports it.
  * Connection loss mid-transfer marks the task as resumable and retries with backoff.
* **`GitTreeFs` (M10):** see §2.4.
* **`DockerContainerFs` (M12):** see §2.5.

### 2.4 Git Cockpit (Phase 3)
* **Inline Telemetry (M10):**
  * **Pane Header Badge:** `branch`, ahead/behind (`↑2 ↓1`), dirty state (`*`).
  * **Row Status Indicators:** Color-coded glyphs (`M`, `A`, `?`, `!`, `U`) on files and bubbled-up dots on parent folders.
  * **Scan Guards:** Repo roots cached per tab; status scans skipped above configurable thresholds or outside repos; uses `core.fsmonitor` when configured; `.git/` internal churn never triggers pane refreshes.
  * **Changed-Files Filter (`Cmd+K M`):** Toggles the pane to show only modified/untracked files.
* **Working Tree View (`git-status://<repo-id>`, `Cmd+K G`):**
  * Opens in the active pane with `Staged`, `Unstaged`, `Untracked` (and `Conflicted`, during a merge or rebase) groups; the opposite pane shows a syntax-highlighted unified or side-by-side diff for the focused file as a Detail tab.
  * Header shows repository state when relevant: merge / rebase / cherry-pick in progress, detached HEAD, stash count.
  * `Enter` jumps to the file in a file pane with the cursor on it; selected entries expose their file URIs, so `F5` and Copy as LLM Context work on them.
* **History (`git-log://<repo-id>`, `Cmd+K H`, M10):**
  * Virtualized commit graph for the repo or filtered to a folder/file; a Detail tab in the opposite pane shows the focused commit's message, touched files, and diffs.
  * `Enter` mounts the commit's tree as read-only `git-tree://` in the active pane (`Cmd+[` returns to the log); `Shift+Enter` mounts it in the opposite pane as a regular tab (closing any Detail tab there) — ideal for directory compare against the working tree.
  * Branch and tag names are accepted in URIs (`Cmd+Shift+G`) but are resolved to a commit id at mount time, so a mounted tree never changes underneath the user.
* **Branches & Worktrees (read-only):** Palette views list local/remote branches (last commit, ahead/behind) and existing worktrees; `Enter` on a worktree opens its folder in a pane, and `Enter` on a branch mounts its tree as `git-tree://`.
* **Read-Only Guarantee:** Dusk Commander never modifies a repository — no index writes (status is computed without refreshing or rewriting `.git/index`), no new objects, refs, stashes, worktrees, or config changes, and no network operations. Ahead/behind counts are based on the last fetch done by the user's own tools and are labelled "as of <time of last fetch>". Mounted `git-tree://` locations are read-only.
* **Hand-off to a Git Client:** Palette action `Git: Open in Git App` opens the repository in the user's configured Git client (e.g. Fork, Tower, GitHub Desktop, Sublime Merge, or `lazygit` in the external terminal), set in `config.toml` as an argv template. Committing, pushing and other changes happen there.

### 2.5 Docker & Container Cockpit (Phase 3, M12)
* **Goal (requested 2026-12-12):** (1) the file structure of any container, image or volume opens in a pane like a folder; (2) a lazydocker-style Docker view in a pane — compose stacks, containers, images, volumes, logs and an activity monitor — that opens on the current folder's compose stack. Everything below serves these two.
* **Connections & Context Switcher (`Cmd+Shift+D`):**
  * Auto-detects local Docker/Podman sockets (Docker Desktop, OrbStack, Colima, Rancher Desktop, and `podman machine` sockets), Docker contexts, and `ssh://<host-alias>` endpoints.
  * **SSH transport:** Before M12 starts, verify how `bollard`'s SSH support connects. Prefer a transport that tunnels through the system `ssh` binary (as `SftpFs` does) so Docker and SFTP share one SSH configuration; document the decision in `crates/dusk_docker`.
  * Persistent header badge (`docker: local`, `docker: ssh://prod-box`).
* **Opening the Container View:**
  * **From a folder with a Compose project:** when the current folder (or the nearest parent up to the repo root) contains `compose.yaml`, `compose.yml`, `docker-compose.yml`, or `docker-compose.yaml`, the file pane header shows a **Compose badge** next to the Git and project badges, e.g. `compose: shop · 4 running` (or `compose: shop · stopped`). The project name follows Compose's rules (`name:` in the file, else `COMPOSE_PROJECT_NAME`, else the folder name). Running counts come from containers labelled `com.docker.compose.project=<name>` on the current Docker context; if the context can't be reached, the badge shows `compose: shop · docker unavailable` instead of blocking.
  * Clicking the badge, or pressing `Cmd+K D` in such a folder, opens the Container View **filtered to that project** in the active pane (`docker-ps://<context>?project=<name>`). A removable `Project: shop ✕` chip shows the filter; removing it shows all containers.
  * `Cmd+K D` in a folder without a Compose project, or the palette action `Docker: Show All Containers`, opens the unfiltered view.
  * The folder goes into the tab's back history, so `Cmd+[` returns to it.
* **Docker View (`docker-ps://<context>[?project=<name>][&section=…]`), lazydocker-style:**
  * The pane shows one section at a time with a section bar at the top: **Stacks · Containers · Images · Volumes** (`←` / `→` or `[` / `]` to cycle, `1`–`4` to jump; the tab remembers the section). Each section is a table with a header row; `Enter` expands or collapses a stack. With a project filter the view opens on that stack.
  * **Stacks:** compose projects from container labels (`com.docker.compose.project`, `…working_dir`, `…config_files`), with services, state (`3/4 running`), CPU/RAM totals. `Enter` expands to the stack's containers; `g` opens the stack's working folder in the pane (back history returns).
  * **Containers:** state icon, name, image, uptime, ports, CPU% / RAM.
  * **Images:** repository:tag, ID, size, created, containers using it (dangling images marked).
  * **Volumes:** name, driver, size (from `/system/df`, refreshed on demand — it can be slow), containers using it, compose project.
  * **Activity monitor:** the Containers and Stacks sections show live CPU% / RAM / net I/O columns with sparklines; the Detail tab's `Stats` sub-tab graphs the focused item over the last minutes. Stats stream only for visible rows.
  * Live stats are streamed only for containers visible in the pane; the rest refresh on a slow poll.
  * **Detail tab (opposite pane) for the focused row, with sub-tabs:**
    * Container: `Logs` (streaming ANSI output with text filter, timestamps toggle and auto-scroll), `Stats & Top` (CPU, memory, network and block I/O graphs, processes), `Inspect / Env` (mounts, environment — secret-looking values masked as in the `.env` diff — ports, healthcheck).
    * Stack: `Logs` (all services interleaved, prefixed and coloured per service, like `docker compose logs -f`), `Services` (state, health, ports), `Stats` (per service), `Compose file` (the project's `compose.yaml`, highlighted).
    * Image: `Layers / History` (command and size per layer), `Inspect` (entrypoint, cmd, env, exposed ports, labels), containers using it.
    * Volume: `Inspect` (driver, mountpoint, labels, options), containers using it and where they mount it.
  * **Actions (view context, so bare letters are allowed):** `s` start/stop, `r` restart, `p` pause/unpause, `e` exec shell (`/bin/bash`, falling back to `/bin/sh`) in a terminal drawer tab, `F8` / `Cmd+Backspace` remove stopped container (confirmation modal). On a stack: `s` / `r` act on all its containers; `u` / `d` run Compose Up / Down. `Enter` on a container, image or volume opens its file system in the other pane (replacing the Detail tab, so the Docker view stays put); `Shift+Enter` opens it there as a new tab, ready for F5 or `Cmd+K C` against a local folder.
  * **Compose:** `Compose Up` / `Compose Down` via Palette or context menu on a `compose.yaml` / `docker-compose.yml` in a file pane. Compose is client-side and not part of the Engine API, so `dusk_docker` runs `docker compose` as a subprocess for these two actions only, streaming output to the drawer.
* **Image and volume file systems (read-only in M12):**
  * **`DockerImageFs` (`docker-image://<context>/<image-id>/path`):** reads the image without creating or starting anything: `GET /images/{id}/get` streams the image tarball, Dusk Commander indexes its layers into the bounded scratch cache (with progress, like `.tar.gz` archives) and merges them in order, applying whiteouts (`.wh.<name>`, `.wh..wh..opq`). Files are read from the cached layer data. Copy out, preview, Folder Sizes, File Compare and Compare Folders work; writes are refused.
  * **`DockerVolumeFs` (`docker-volume://<context>/<volume>/path`):** Docker has no API to read a volume, so Dusk Commander starts a small helper container that mounts the volume read-only (`--read-only`, no network, labelled `ejci.app.duskcommander.helper=1`, removed when the pane leaves the volume or Dusk Commander quits) and lists it with the same exec probes as `DockerContainerFs`. The helper image is one already present locally (`busybox`, `alpine`, or the image of a container using the volume); Dusk Commander never pulls an image without asking. Where the engine exposes volumes on the Mac (OrbStack's `~/OrbStack/docker/volumes/<name>`), Dusk Commander opens that folder directly instead.
  * Volumes in use by a running container can also be reached through that container's mount path in `DockerContainerFs`.
* **`DockerContainerFs` (`docker://<context>/<container>/path`):**
  * **Listing & stat (running containers):** `bollard` exec probes. The probe chain must work on GNU coreutils and BusyBox and must handle names containing spaces and newlines (e.g. `find <dir> -mindepth 1 -maxdepth 1` with `-print0`, followed by batched `stat -c`). It is tested against `alpine`, `debian`, `ubuntu`, and `distroless` images. Listings are cached per directory and invalidated on writes or manual refresh; probes are batched to limit round trips over SSH.
  * **File reads, previews & transfers:** Docker's Archive API (`download_from_container` / `upload_to_container`) scoped strictly to the selected file or transfer target — never a directory listing via recursive download.
  * **Stopped or shell-less containers:** The Archive API and `container_archive_info` (stat) still work for individual known paths. The pane shows a non-blocking banner explaining that directory listing is unavailable and offers "open path…" and `docker diff`-based listing of changed files instead of hanging.

### 2.6 AI-Era Developer Workflows
* **Token Counter (M5):**
  * Selecting files/folders asynchronously computes estimated token counts (`tiktoken-rs`, `o200k_base`) alongside byte size: `2 selected · 20.3 KB · ~5.1k tokens`. Counts are always shown as estimates (`~`) because target models use different tokenizers.
  * **Performance guards:** honors `.gitignore`, skips binaries via magic-byte sniffing, debounces selection changes, enforces per-file (`5 MB`) and total (`50 MB`) caps, and falls back to a byte-ratio heuristic for oversized selections.
  * **Budgets:** User-configurable model presets (defaults `128k`, `200k`, `1M`) with amber/red thresholds.
* **Copy as LLM Context (M5, `Cmd+Shift+C`):**
  * Formats selected files into XML (`<file path="...">`) or Markdown blocks, onto the clipboard or into a file in the opposite pane, with an optional **tree header**.
  * **Dialog:** `Cmd+Shift+C` opens a modal sheet over the main window (not a pane). It shows:
    * a budget bar with the estimated total (`~136k / 200k tokens`), the selected model preset, and the amber/red thresholds;
    * **Format** (XML / Markdown), **Options** (tree header, respect `.gitignore`), **Destination** (clipboard / file in the opposite pane), and **Recipe** (from M9);
    * an **Included** list with per-file token estimates, largest first;
    * a **Skipped** list with the reason for each file (secret, lockfile, binary, generated, over the size cap). Non-secret files can be included for this pack with one click; a secret needs an explicit "Include once…" confirmation and is never remembered.
    * The secret-guard result, if it found anything, appears above the action button with "Redact and copy" as the default.
    * `Cmd+Return` copies; the last-used format, options and destination are remembered per repository. Selections that fit the budget and trigger no warning can skip the dialog with the palette command "Copy as LLM Context (last settings)".
  * **Default exclusions:** secrets (`.env*`, `*.pem`, `*.key`, `*.p12`, `*.pfx`, `id_*` private keys, `.npmrc`, `.pypirc`, `.netrc`, credential/kubeconfig files), lockfiles, minified and generated files. Skipped files are listed in a summary toast; excluding secrets can only be disabled per pack, never globally.
  * **Content-level secret guard:** Fast regex/entropy scan on packed file contents (AWS keys, GitHub PATs, private key blocks, JWTs) warns before copying and offers one-click redaction.
  * **Context Recipes (M9):** Saved per-repo named glob/path presets.
* **Terminal Handoff (Phase 1, M5):**
  * **Open in External Terminal (`Cmd+K T`):** Opens the configured terminal (`Ghostty`, `iTerm2`, `WezTerm`, `Alacritty`, `kitty`, `Terminal.app`) in the active pane's directory.
  * **Custom Commands:** User-defined commands in `config.toml` with `{target_dir}`, `{selected_files}`, etc. Commands are **argv templates**: each placeholder expands to separate arguments and is never interpolated into a shell string. An explicit `shell = true` mode exists for pipelines, in which every substituted value is shell-quoted.
* **Command Runner Drawer (M9, `` Ctrl+` ``):** Streams stdout/stderr of custom commands. Stdin is closed; a command that appears to wait for input is shown as "waiting for input" with a suggestion to run it in the terminal instead.
* **Embedded Terminal (Phase 3, M11):**
  * **Terminal Drawer (`` Ctrl+` ``):** GPU-rendered PTY (`portable-pty` + `alacritty_terminal`) with tabs (local shell, command runner, `docker exec`). Directory sync uses OSC 7 in both directions: the shell reports its directory, and Dusk Commander only sends a `cd` to follow the pane when the shell is idle at a prompt (detected via OSC 133 shell-integration marks); otherwise it shows a "follow pane" button.
* **AI Config Inspector (`ai-context://`, `Cmd+K I`, M11):**
  * Detects `.claude/`, `.codex/`, `.cursor/`, `.gemini/`, `.opencode/`, `AGENTS.md`, `CLAUDE.md`, `llms.txt`, and `.mcp.json` in the active directory and shows a header badge (`AI: 3`).
  * Read-only aggregated view of local + global (`~/.claude`, `~/.codex`, `~/.gemini`) rules, skills, hooks, and MCP entries.
  * **Drift Detection:** Highlights content drift across `AGENTS.md`, `CLAUDE.md`, and `.cursor/rules` with a side-by-side diff. An explicit symlink helper can make one file canonical. Dusk Commander never rewrites rule files automatically.

### 2.7 Keymap
Built-in profiles: `default-macos`, `commander-fn`, `vim-modal`. Multi-key chords use a `Cmd+K` prefix (as in Zed/VS Code) for less-frequent actions, which keeps single-chord space free of OS conflicts.

**OS-reserved (never bound by built-in profiles):** `Cmd+H`, `Cmd+Opt+H`, `Cmd+M`, `Cmd+Q`, `Cmd+Tab`, `Cmd+Space`, `` Cmd+` ``, `Cmd+Shift+3/4/5`, `Cmd+Ctrl+F`, `Cmd+Shift+Backspace` (Finder: Empty Trash). `Cmd+=` / `Cmd+-` / `Cmd+0` are used only for UI zoom; `Cmd+,` opens the Settings window.

| Context | Binding (`default-macos`) | Action |
|---|---|---|
| Global | `Cmd+Shift+P` / `Cmd+P` | Command Palette / Frecency Jump |
| Global | `Cmd+Shift+F` / `Cmd+Shift+G` | Content Search / Go to Location |
| Global | `Cmd+Shift+V` / `` Ctrl+` `` | Preview in opposite pane (Detail tab) / Bottom drawer |
| Detail tab | `Esc` | Close and restore the pane underneath |
| Global | `Cmd+K G` / `Cmd+K H` / `Cmd+K D` / `Cmd+K I` | Open Git status / Git log / Containers (filtered to the folder's Compose project, if any) / AI context in active pane |
| Global | `Cmd+K T` | External terminal |
| Global | `Cmd+K P` / `Cmd+K X` | Project scripts / Build-folder cleanup |
| Global | `Cmd+K L` | Local ports (`ports://`) |
| Global | `Cmd+K E` / `Cmd+K B` | Project dependencies / Homebrew |
| Dependencies, Homebrew | `U` / `Shift+U` / `I` / `Cmd+Backspace` | Update / update all / install / remove — typed into a terminal tab, not run |
| Cleanup | `Space` / `Cmd+A` / `Cmd+Backspace` / `C` | Mark / mark all / move to Trash (confirmed) / developer caches |
| `scripts://` | `Enter` / `Cmd+.` | Run task / Stop task |
| `ports://` | `Enter` / `k` | Jump to process working directory / Kill process (confirmed) |
| Global | `Cmd+Shift+D` | Docker context switcher |
| Pane | `Tab` / `Cmd+U` | Switch focus / Swap panes |
| Pane | `Cmd+T` / `Cmd+W` / `Cmd+Shift+T` / `Cmd+1..9` | Tabs |
| Pane | `Cmd+[` / `Cmd+]` / `Backspace` / `Enter` | Back / Forward / Parent / Open |
| Pane | `←` / `→` | Parent / Open folder, or toggle preview on a file |
| File pane | `F5` / `F6` / `Shift+F6`,`F2` / `F7`,`Cmd+Shift+N` | Copy / Move / Rename / New folder |
| File pane | `F8`,`Cmd+Backspace` / `Shift+F8`,`Cmd+Opt+Backspace` | Trash / Permanent delete (confirmed) |
| File pane | `Cmd+C` / `Cmd+V` / `Cmd+Opt+V` / `Cmd+Opt+C` | Clipboard copy / paste / move / copy path |
| File pane | `Cmd+Shift+C` | Copy as LLM context |
| File pane | `Cmd+K C` / `Cmd+K F` / `Cmd+K S` / `Cmd+K N` / `Cmd+K M` | Compare dirs / Compare files / Folder sizes / Batch rename / Changed-files filter |
| File pane | `Cmd+Z` / `Cmd+Shift+Z` | Undo / Redo file operation |
| File pane | `Cmd+Shift+.` | Toggle hidden files |
| File pane | `Cmd+Y` | Quick Look (M8) |
| File pane | `Cmd+I` | Get Info in Finder (M8) |
| Global | `Alt+Cmd+F` | Find by Name via Spotlight (M8) |
| View pane | `/`, `Cmd+F` | Filter |
| `git-status://` | `Enter` | Jump to the file in a file pane |
| `git-log://` | `Enter` / `Shift+Enter` | Mount tree here / in opposite pane |
| `docker-ps://` | `s` / `r` / `p` / `e` / `F8` | Start-stop / Restart / Pause / Exec / Remove (confirmed) |

F-keys need `Fn` on most Mac keyboards unless "Use F1, F2, etc. keys as standard function keys" is enabled; every F-key action therefore also has a non-F-key binding or Palette entry.

**Validation:** A unit test loads each built-in profile and fails on (a) the same chord bound twice in one context and (b) any binding on the reserved list. User `keymap.toml` overrides are checked at load time and produce warnings, not errors.

### 2.8 Notifications, Errors & Logging (M2)
* **Severity model:** Inline pane banners for location-level problems (permission denied, host unreachable, listing unavailable); toasts for completed or failed background tasks; modals only for decisions (conflicts, destructive confirmations, host-key or password prompts).
* **Error panel:** Recent errors with full detail (underlying OS/SSH/Git/Docker message) in the drawer.
* **Logging:** `tracing` to a rotating log file in `~/Library/Logs/Dusk Commander/`. Secrets (passwords, tokens, archive passwords) are never logged.
* **Crash reports:** Panics write a local crash report with backtrace; nothing is sent anywhere. No telemetry.
* **Report a Bug** (Help menu, palette "Dusk Commander: Report a Bug…"): a dialog with a title field and checkboxes for what to add — Mac and app versions (on), the newest warnings and errors from the log (off) and a summary of a crash report from the last two weeks (on, when there is one) — and a preview of exactly that text, with the home folder written as `~`. "Open GitHub" opens the repository's new-issue page in the browser with the title and text filled in and the `bug` label; the user edits and submits it there. Dusk Commander itself sends nothing.

### 2.9 Dangerous Locations (M6)
* `config.toml` can mark SFTP hosts and Docker contexts as `danger = true` (e.g. production).
* Panes on dangerous locations get a red header and badge; destructive operations there require typing the host name to confirm.
* Shape (M6): `[ssh.hosts.<alias>]` with `danger = true`, keyed by the host as written in `sftp://<alias>/…`. "Destructive" means permanent delete (SFTP has no Trash), moving items off the host, and copying or moving onto it (a copy can replace files). Docker contexts get the same key in M12.

### 2.10 Customization (M3)
* **Configuration Directory (`~/.config/duskc/`):**
  * `config.toml`: behavior, columns, sorting, symlink/metadata policy, archive thresholds, Git scan thresholds, token caps/presets, terminal preference, agent templates, custom commands, SSH/Docker endpoints and `danger` flags.
  * `keymap.toml`: context-scoped overrides on top of the profile chosen in `config.toml` (`keymap.profile`). M3 contexts: `Workspace`, `FilePane`, `QuickSelect`, `Detail`, `Modal`, `Palette`, `TextInput`; later milestones add `ViewPane`, `GitStatus`, `GitLog`, `DockerPs`, `Drawer`.
  * `themes/*.toml`: semantic color tokens (~45: panes, selection, diff hunks, Git graph, Docker states, AI badges, danger) with automatic OS light/dark switching.
* **Settings Window (`Cmd+,`, M3):** A standard macOS settings window (separate from the main window, not a pane) that is a visual editor for `config.toml` — the file stays the single source of truth.
  * **Layout:** a sidebar of sections with a search field (matches labels, descriptions and keys), and one section shown at a time. Each setting shows a label, a one-line description, its control (switch, menu, text field, or list), and its `config.toml` key in small monospace text.
  * **Sections:**
    * **General** — session restore, start locations per pane, hidden files, appearance (light/dark/match macOS), theme.
    * **Panes & Columns** — visible columns and order, sort, date format, folder sizes, automatic Detail tab, row height.
    * **File Operations** — symlink policy, metadata preservation, overwrite-to-Trash, checksum verification, default conflict action.
    * **Keyboard** — profile, F-key behavior, type-to-filter, leader chord, a summary of `keymap.toml` overrides with conflict status.
    * **Archives** — indexing size warning, scratch cache limit.
    * **Search** — honor `.gitignore` / `.ignore` files, largest file searched.
    * **Connections** — SSH hosts (read-only, from `~/.ssh/config`), danger locations, Docker context at launch, transfer resume, Compose badge.
    * **Git** — Git app for hand-off, status scan limit, ignored files, diff style, lockfile summaries.
    * **Projects & Packages** — enabled ecosystems, registry checks (off by default), Homebrew refresh interval, cleanup patterns (including optional macOS developer cache targets).
    * **AI & Context** — model budget, context format, tree header, size caps, generated-file skipping, content-level secret guard.
    * **Terminal & Agents** — external terminal, embedded shell, follow-pane behavior, agent templates, custom commands.
    * **Advanced** — config and log locations, log level, reset.
  * **Saving:** changes are written to `config.toml` immediately with `toml_edit`, preserving comments, ordering and formatting; hand edits to the file update the open window through hot reload. "Open config.toml" opens the file in the user's editor. Keymap overrides and themes are edited in their own files; the window links to them.
  * **Locked rows:** safety invariants are shown as locked, non-editable rows so users see they exist on purpose — permanent delete always confirms, dataless iCloud/FileProvider files are never auto-hydrated during scans, secrets are always excluded from LLM context by default, `.env*` diffs mask values by default, archive passwords are never stored, package changes are never run by Dusk Commander, no telemetry, crash reports are never sent.
  * **Growth:** each section appears when its feature's milestone ships (e.g. Git in M10, Projects & Packages in M13). Every new `config.toml` key must appear in the window with a description; a test fails if the schema has a key the window doesn't show.
* **First Launch (M3):** On the first start (no `config.toml` yet) the main window opens with a welcome sheet of three steps. Every step can be skipped, and each answer is written to `config.toml` and changeable later in Settings.
  1. **Full Disk Access** — explains what macOS hides without it and what Dusk Commander does with it (reads only what the user opens; no background indexing, no telemetry). "Open Privacy Settings" deep-links to the Full Disk Access pane; Dusk Commander re-checks access when it becomes active again and reloads affected panes. Skipping is fine: protected folders show the §2.8 banner instead.
  2. **Keyboard profile** — `default-macos`, `commander-fn` or `vim-modal`, each with a few sample shortcuts. Writes `keymap.profile`.
  3. **Start** — start locations for the left and right pane (used only until a session exists to restore), and an optional install of the `duskc` command-line tool as a symlink in `/usr/local/bin` (macOS asks for an administrator password; declined or failed installs can be retried from the Dusk Commander menu).
  * Docker, SSH, Git and AI tools are detected on first use and are not part of First Launch.
* **Schema versioning:** Every file carries `schema_version`. Older versions are migrated in memory with a notice. An invalid file keeps the last valid configuration active and shows a banner with the parse error and line.

### 2.11 Project & Package Awareness (Phase 3, M13)
Dusk Commander recognizes the projects and package managers in a folder and shows what they contain. It follows the same stance as Git — **show, don't silently change** — with one deliberate exception: running a task the user explicitly picks.

* **Project Providers:** One `ProjectProvider` trait (`dusk_projects`) with built-in providers for **npm / pnpm / yarn / bun**, **cargo**, and **Homebrew**. Each provider can: detect a project, list tasks, list dependencies, summarize lockfile diffs, and report toolchain versions. Further ecosystems (uv/pip, Go, Swift, Ruby, mise) are added later through the same trait. Detection reads files only and never runs package-manager commands on navigation.
* **Project Badge:** Next to the Git badge, file panes show the detected project type and active toolchain for that folder (e.g. `pnpm · node 22.11 (mise)`, `cargo · rust 1.83`), read from `packageManager`, `.tool-versions`, `.nvmrc`, `.node-version`, `rust-toolchain.toml`, and `mise.toml`.
* **Scripts View (`scripts://<project>`, `Cmd+K P`):** Lists the project's tasks — `package.json` scripts, `Makefile` targets, `justfile` recipes, `Taskfile` tasks, `cargo` aliases, `mise` tasks — grouped by source. The Detail tab shows the exact command that will run. `Enter` runs the task in the bottom drawer (command runner, or a terminal tab for interactive tasks) in the project's directory, streaming output; `Cmd+.` stops it. A task runs only when the user picks it — never on navigation or file open.
* **Readable Lockfile Diffs:** In Git diff Detail tabs, changes to `package-lock.json`, `pnpm-lock.yaml`, `yarn.lock`, `bun.lock`, `Cargo.lock`, and `Brewfile.lock.json` are summarized as packages added / removed / changed (`react 18.2.0 → 18.3.1`), with the raw diff one toggle away.
* **Dependency View (`deps://<project>`):** Direct dependencies with declared range, locked version, and installed version, flagging mismatches (e.g. `node_modules` out of sync with the lockfile). The Detail tab shows the installed package's README, license, and size. "Outdated" checks query package registries and are **opt-in** (off by default, per project).
* **Homebrew View (`brew://`):** Installed formulae and casks with version, size on disk, outdated status, and whether each was installed on request or only as a dependency. The Detail tab shows `brew info` details, caveats, and reverse dependencies; `Enter` opens the installed files in a pane. Data comes from Homebrew's local JSON output (`brew info --json=v2 --installed`), refreshed in the background.
* **Build-Folder Cleanup (`Cmd+K X`):** Scans the current folder tree for build and dependency folders (`node_modules`, `target`, `.venv`, `DerivedData`, `.next`, `dist`, `.turbo`, `.gradle`), plus optional macOS developer cache targets (`~/Library/Developer/Xcode/DerivedData`, `iOS DeviceSupport`, CoreSimulator caches, `~/Library/Caches/Homebrew`, `~/.cargo/registry/cache`, `~/.pnpm-store`), shown in a view sorted by size with their owning project and last-modified time. Selected entries move to the Trash through the normal transfer engine (confirmed, undoable). This is a file operation, not a package-manager command.
* **Local Ports & Dev Servers (`ports://`, `Cmd+K L`):** Lists listening TCP/UDP ports on macOS (port, PID, process name, bind address, working directory, or forwarded Docker container). The Detail tab shows the process command line, parent tree, and open sockets. `Enter` jumps to the process's working directory in a file pane; `k` sends `SIGTERM` after confirmation (offering `SIGKILL` only on explicit follow-up).
* **Execution Policy:**
  * **Tasks the user picks** in the Scripts view run directly.
  * **Package changes** — install, add, remove, update/upgrade, uninstall, `brew cleanup`, and similar — are never run by Dusk Commander itself. Their actions open the exact command pre-filled in a terminal tab in the project's directory, and the user presses Return to run it. Dusk Commander never runs them in the background or without that confirmation.
  * Dusk Commander never edits manifests or lockfiles (`package.json`, `Cargo.toml`, `Brewfile`, lockfiles).
  * Commands are built as argv arrays; the pre-filled terminal text is shell-quoted.

---

## 3. UI Layout & Spatial Architecture

### 3.1 Top-Level Chrome
* **Titlebar (`34px`):** `Dusk Commander` title, active connection badges (`docker: local`, `sftp://prod` — red when `danger`), Command Palette trigger. There are no global "modes"; view shortcuts open views in the active pane.
* **Main Workspace (`flex-1`):**
  * Left Pane and Right Pane in a 50/50 split (`1px` divider, draggable). Nothing else ever takes space beside them; the bottom drawer sits below both.
  * Each pane shows a tab strip and a breadcrumb location bar rendering its URI (e.g. `local:///Users/me/src`, `zip:sftp://prod/backups/x.zip!/etc`, `git-status://duskc`).
  * Active pane: accent top/outer border and full-contrast cursor row. Inactive pane: subtly dimmed.
* **Bottom Drawer (`220px` collapsible, `` Ctrl+` ``):** Transfer queue and error panel (M2); command runner (M9); terminal tabs and `docker exec` sessions (M11–M12).
* **Footer Hint Bar (`24px`):** Context-sensitive shortcut legend, background task pill, and selection/token readout.

### 3.2 Pane Composition Examples
| Active pane | Opposite pane (Detail tab over…) | Detail tab shows |
|---|---|---|
| `local:///src/app` | `sftp://prod/srv/app` | Preview of focused file (`Cmd+Shift+V`) |
| `git-status://app` | `local:///src/app` | Diff of focused change |
| `git-log://app` | `git-tree://app@3f2a…/` | Commit message, files, diff |
| `docker-ps://local` | `docker://local/web/app/` | Logs / Inspect / Stats of focused container |
| `search://<id>` | `local:///tmp/export` | Preview at hit line |

Without a Detail tab, the opposite pane simply shows its own location (e.g. `local://` ↔ `sftp://`, or `git-log://` ↔ a mounted `git-tree://`).

### 3.3 Accessibility & Input
* Every action is reachable from the keyboard and the Command Palette.
* Built-in themes meet WCAG AA contrast for text and status glyphs; status is never conveyed by color alone (glyphs accompany colors).
* IME composition works in all text inputs (rename, filter, palette) from M3.
* Screen-reader support depends on GPUI's accessibility work; track it, and audit in Phase 5.

---

## 4. System Architecture & Rust Workspace Design

### 4.1 Cargo Workspace Structure
```text
duskc/
├── crates/
│   ├── duskc/               # Binary entry point (`duskc`), CLI args, GPUI window setup
│   ├── dusk_ui/            # GPUI Views & custom Elements (Pane, VirtualTable, DetailTab, DiffView, Drawer)
│   ├── dusk_core/          # App state entities, actions, selection/undo model, task queue, TransferEngine, IoRuntime, session restore
│   ├── dusk_vfs/           # VfsUri/VfsPath, FileSystem/WritableFs/WatchableFs traits, ViewProvider trait;
│   │                       # LocalFs, ArchiveFs, SftpFs, GitTreeFs, DockerContainerFs; SearchView
│   ├── dusk_git/           # read-only gix: status/revwalk/blobs/trees; GitStatusView, GitLogView; agent baselines
│   ├── dusk_docker/        # bollard client (sockets, SSH), log/stats/exec streams, compose runner, DockerPsView
│   ├── dusk_ai/            # AI config & drift inspector, token counter, context packer (XML/Markdown/tree-sitter)
│   ├── dusk_config/        # Versioned TOML schemas, migrations, comment-preserving writes (toml_edit), theme engine, keymap loader + validation, hot reload
│   ├── dusk_projects/      # ProjectProvider trait + npm/pnpm/yarn/bun, cargo, Homebrew; scripts, deps, lockfile summaries, cleanup scan
│   └── dusk_macos/         # objc2 bindings: icons, thumbnails, trash, Quick Look, LaunchServices, Finder tags, Spotlight, TCC hints
├── tests/                  # Cross-crate integration & VFS conformance suites
└── xtask/                  # Benchmark fixture generator (e.g. 100k-entry directory), release tasks
```

### 4.2 VFS & View Contracts (`dusk_vfs`)
All file listings, previews, transfers, directory comparisons, and token counts go through `FileSystem`. Non-file views go through `ViewProvider`.

```rust
/// Lossless path as raw bytes (macOS and remote POSIX file systems allow non-UTF-8 names).
/// Display via `to_string_lossy()`; never round-trip through `String`.
pub struct VfsPath(/* bytes */);

/// A file system location. Layered: archives wrap the URI of the file containing them,
/// so `zip` inside `tar.gz` on `sftp` is expressible.
/// String form examples:
///   local:///Users/me/a.txt
///   sftp://prod/srv/app
///   zip:sftp://prod/backups/site.zip!/etc/nginx.conf
///   git-tree://<repo-id>@<commit-id>/src/main.rs
///   docker://<context>/<container>/etc/hosts
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum VfsUri {
    Local { path: VfsPath },
    Sftp { host_alias: String, path: VfsPath },
    Archive { container: Box<VfsUri>, format: ArchiveFormat, path: VfsPath },
    GitTree { repo: RepoId, commit: ObjectId, path: VfsPath },
    DockerContainer { context: DockerContextId, container: ContainerId, path: VfsPath },
}

/// A non-file view location (git-status://, git-log://, search://, docker-ps://, ai-context://).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ViewUri {
    GitStatus { repo: RepoId },
    GitLog { repo: RepoId, scope: Option<VfsPath> },
    Search { id: SearchId },
    DockerPs { context: DockerContextId, compose_project: Option<String> },
    AiContext { root: VfsUri },
    AiCart,
    Scripts { project: VfsUri },
    Deps { project: VfsUri },
    Brew,
    Cleanup { root: VfsUri },
    Ports,
}

pub enum PaneLocation { Fs(VfsUri), View(ViewUri) }

#[derive(Debug, Clone, Copy)]
pub struct VfsCapabilities {
    pub seekable_read: bool,
    pub atomic_rename: bool,
    pub case_sensitive: bool,
    pub symlinks: bool,
    pub posix_permissions: bool,
    pub supports_trash: bool,
    pub mtime_precision: Duration, // e.g. 1ns APFS, 2s FAT/zip, 1s SFTP v3
}

pub struct EntryMeta {
    pub kind: EntryKind,              // File, Dir, Symlink { target: VfsPath, target_kind: Option<..> }, Other
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub permissions: Option<u32>,
    pub owner: Option<OwnerInfo>,
    pub hidden: bool,
    pub dataless: bool,
}

pub struct DirEntry { pub name: VfsPath, pub meta: EntryMeta }

pub enum VfsError {
    NotFound,
    PermissionDenied { hint: Option<PermissionHint> }, // e.g. FullDiskAccess
    AlreadyExists,
    NotADirectory,
    IsADirectory,
    Unsupported,                  // capability missing; callers fall back
    Transient(BoxError),          // network/connection; retryable
    Cancelled,
    Other(BoxError),
}

#[async_trait::async_trait]
pub trait FileSystem: Send + Sync {
    /// Capabilities may vary per location (e.g. FAT volume vs. APFS root).
    fn capabilities(&self, uri: &VfsUri) -> VfsCapabilities;

    async fn metadata(&self, uri: &VfsUri, cancel: CancellationToken) -> Result<EntryMeta, VfsError>;

    /// Streams directory batches so 100k+ entry folders render progressively and cancel cleanly.
    async fn read_dir(&self, uri: &VfsUri, tx: mpsc::Sender<Vec<DirEntry>>, cancel: CancellationToken)
        -> Result<(), VfsError>;

    async fn open_read(&self, uri: &VfsUri, cancel: CancellationToken)
        -> Result<Box<dyn AsyncRead + Send + Unpin>, VfsError>;

    /// Random-access read for previews and nested archives.
    /// Returns `Unsupported` when `!capabilities().seekable_read`; callers then stream or stage.
    async fn read_range(&self, uri: &VfsUri, range: Range<u64>, cancel: CancellationToken)
        -> Result<Bytes, VfsError>;

    fn as_writable(&self) -> Option<&dyn WritableFs> { None }
    fn as_watchable(&self) -> Option<&dyn WatchableFs> { None }

    /// Equal non-empty keys mean one instance: the engine may `rename` / `copy_within` between them.
    fn instance_key(&self) -> &str { "" }
}

#[async_trait::async_trait]
pub trait WritableFs: FileSystem {
    async fn open_write(&self, uri: &VfsUri, opts: WriteOptions, cancel: CancellationToken)
        -> Result<Box<dyn AsyncWrite + Send + Unpin>, VfsError>;
    async fn create_dir(&self, uri: &VfsUri, recursive: bool, cancel: CancellationToken) -> Result<(), VfsError>;
    async fn create_symlink(&self, uri: &VfsUri, target: &VfsPath, cancel: CancellationToken) -> Result<(), VfsError>;
    /// Never replaces: `AlreadyExists` if `to` exists (case-only renames allowed), `Unsupported` across volumes.
    async fn rename(&self, from: &VfsUri, to: &VfsUri, cancel: CancellationToken) -> Result<(), VfsError>;
    /// `RemoveOutcome::trashed_to` records where a trashed item went (for undo, M7).
    async fn remove(&self, uri: &VfsUri, policy: DeletePolicy, cancel: CancellationToken) -> Result<RemoveOutcome, VfsError>;
    async fn set_metadata(&self, uri: &VfsUri, meta: &MetadataUpdate, cancel: CancellationToken) -> Result<(), VfsError>;

    /// Same-file-system copy fast path (clonefile, FICLONE, SFTP copy-data, ...).
    /// Returns `Unsupported` to make the TransferEngine fall back to streaming.
    /// One file or symlink. Adds copied bytes to `progress` and waits while it is paused;
    /// a cancelled or failed copy leaves nothing at `to`.
    async fn copy_within(&self, from: &VfsUri, to: &VfsUri, policy: CopyPolicy, progress: Arc<CopyProgress>, cancel: CancellationToken)
        -> Result<TransferOutcome, VfsError>;
}

#[async_trait::async_trait]
pub trait WatchableFs: FileSystem {
    async fn watch(&self, uri: &VfsUri, tx: mpsc::Sender<WatchEvent>, cancel: CancellationToken)
        -> Result<(), VfsError>;
}

/// Non-file views. Rows that represent files expose `fs_entry`, so F5, preview,
/// and context packing work on search hits and changed files.
#[async_trait::async_trait]
pub trait ViewProvider: Send + Sync {
    async fn stream_rows(&self, uri: &ViewUri, tx: mpsc::Sender<ViewUpdate>, cancel: CancellationToken)
        -> Result<(), VfsError>;
    fn columns(&self) -> &[ColumnSpec];
    fn context_actions(&self) -> &[ActionId];
}

pub struct ViewRow {
    pub id: RowId,
    pub cells: Vec<Cell>,
    pub fs_entry: Option<VfsUri>,
    pub detail: DetailSource, // what the Detail tab in the opposite pane renders for this row
}
```

* **Transfer Engine (`dusk_core`):** owns cross-file-system copy/move, conflict resolution, metadata policy, progress, pause/resume, retries, and undo records. Backends only implement the primitives above.
* **Conformance Suite (`tests/`):** every `FileSystem` implementation runs the same test suite (listing, metadata, non-UTF-8 names where supported, cancellation mid-`read_dir` and mid-transfer, `Unsupported` fallbacks, error mapping). SFTP and Docker suites run against throwaway containers (OpenSSH server, `alpine`/`debian`/`distroless` images) in CI.

### 4.3 Runtime, Security & Native Integration Invariants
* **Runtimes:** A dedicated multi-threaded `tokio` runtime (`dusk_core::IoRuntime`) runs all I/O (`bollard`, SFTP, `gix`, file system, search, tokenization). GPUI's foreground executor never blocks; GPUI entities spawn work onto the I/O runtime and await results through runtime-agnostic channels, then update entities and `notify`. CPU-heavy work (sorting, token counting, hashing) uses `spawn_blocking` or a dedicated pool.
* **Cancellation:** Every operation carries a `CancellationToken`, cancelled when the user navigates away, closes a tab, or changes selection.
* **Security:**
  * Archive extraction canonicalizes every destination path and rejects `..` traversal and out-of-root symlinks.
  * SSH host-key verification is never weakened (OpenSSH enforces `known_hosts`).
  * Destructive operations (permanent delete, container removal) always show a confirmation modal; on `danger` locations the host name must be typed.
  * Subprocesses (`ssh`, `git`, `docker compose`, custom commands, agents) are spawned with argv arrays — never via string-interpolated shell commands unless the user explicitly configured `shell = true`, in which case values are shell-quoted.
  * Secrets are excluded from LLM context by default and never written to logs.
* **Native OS Integration:**
  * **Platform crate:** macOS integration lives in `dusk_macos` (via `objc2` / `objc2-app-kit` / `objc2-foundation`), called from backend code only.
  * **Icons & thumbnails:** `NSWorkspace` icons and `QuickLookThumbnailing` thumbnails, cached asynchronously by UTI.
  * **Drag-and-drop:** Inbound and outbound OS drag-and-drop. Outbound drag (Dusk Commander → Finder and other apps) may need AppKit code beyond GPUI's handlers; it is prototyped in M1 as a risk spike.
  * **Trash:** `NSFileManager.trashItem` where `supports_trash`; Dusk Commander records original and trashed paths for undo (§2.2).

---

## 5. Milestones & Exit Criteria
Milestones are implemented strictly in order. Each has acceptance criteria that must pass before the next begins.

### Open Follow-ups
Items left open by finished milestones. Each milestone's **Status** block has the details; remove an item here once it is done.
* **M1:** CI (`.github/workflows/ci.yml`) has never run (no GitHub remote yet); Developer ID signing and notarization wait for the secrets.
* **M12 (hand checks):** `Cmd+K D` in a folder with a compose file (project chip, stack expanded) and in one without; live CPU/memory columns and sparklines; Detail following the cursor, Logs following / paused with `f`, Stats graphs, Inspect masking; `s` / `r` / `p` on `duskc-demo`; `e` pasting into a terminal; `F8` modal on a stopped container; `u` / `d` on a small stack; `Enter` / `Shift+Enter` into a container, an image (scratch progress) and a volume, then F5 out of each; `Cmd+Shift+D` engine switch (OrbStack ↔ Colima); quitting removes volume helpers.
* **App icon (hand checks):** Settings → General → App icon shows the eight icons with names and true colors; picking one changes the Dock icon at once; switching macOS light/dark swaps to the other version with "Match Appearance"; Light/Dark pins it.
* **M13 part 1 (hand checks):** the project badge in a pnpm/npm project, a Cargo workspace member and a Makefile-only folder (and that it stays while moving into subfolders); a click on it and `Cmd+K P` open the Scripts view; arrows show each definition in the Detail tab; `Enter` on a script streams in the drawer and `Cmd+.` stops it; `Cmd+Enter` opens a terminal tab running it; a tool from mise / nvm / Homebrew is found; Settings → Projects switch hides the badge; relaunch with the Scripts view open restores it.
* **M13 parts 2–4 (hand checks):** a commit and a working-tree change to `pnpm-lock.yaml` / `Cargo.lock` show the package summary, and the raw-diff toggle works; `Cmd+K E` in a pnpm and a cargo project (flags look right after deleting a package from `node_modules`; `O` shows newer versions); `U` on a package opens a terminal tab with `pnpm update <name>` typed and not run; `Cmd+K B` lists formulae and casks with sizes, `Enter` opens a keg; `Cmd+K X` in `/Volumes/Dock/development` lists `node_modules` / `target`, `C` adds caches, trashing one asks first and Undo brings it back; `Cmd+K L` lists a running dev server with its folder, `K` asks and stops it, a stubborn one gets the SIGKILL offer.
* **M12 gaps (hand checks):** `e` on a running container opens a working shell tab (vim/top, resizing the drawer); `/` filters logs and `Shift+T` hides times; a stack's Services and an image's Used by tabs; File → Docker → Compose Up on a `compose.yaml` streams into the drawer and Stop cancels; a stopped container shows the banner and Open Path…; a `[docker.contexts.orbstack] danger = true` test shows red and asks for the name on remove; quit with a Docker / Git / AI view open and relaunch.
* **M11 part 2 (hand checks):** the `AI n` badge appears in this repository and opens the Inspector; groups list this machine's real Claude / Codex settings with secrets masked; the cursor's file and a drift diff show in the other pane; `L` on a differing `CLAUDE.md` asks first, then leaves a working link and the old file in the Trash; `Esc` and Back return to the folder.
* **M11 part 1 (hand checks):** `Ctrl+\`` opens a terminal in the pane's folder and focuses it; `cd` in the shell moves the pane; navigating the pane moves an idle shell, and with typed text the "Go to Pane Folder" button appears instead; `vim` / `less` / `htop` draw correctly and resize with the drawer; colors (`ls -G`, `git log --color`) in light and dark themes; copy/paste incl. multi-line paste into zsh; `Cmd+W` asks while `top` runs; quitting with terminals open leaves no shells behind.
* **M10 parts 3–4 + preview switch (hand checks):** History `Enter` / `Shift+Enter` open a commit's files (old content, path bar "repo @ 3f2a1c9"), Compare Folders between a commit and the working tree, Git: Branches… and Git: Worktrees…, the preview's Content / Info switch, `I`, and the "Preview opens on" setting.
* **M10 parts 2–3 (hand checks):** `Cmd+K G` / badge click opens Changes with the diff in the other pane; staged, unstaged, untracked and a merge conflict; `Space` + `F5` copies changed files; `Enter` lands on the file; History with labels, commit detail and file jumps; preview Git rows for a file, a folder and the repository root; quitting no longer crashes.
* **M10 part 1 (hand checks):** badge and letters in this repository, a folder dot, `Cmd+K M`, staging or committing in a Git app updating the badge without reloading the folder, Open in Git App, the Git Status column.
* **M9 (hand checks):** a `[[commands]]` entry that prints for a while (e.g. `argv = ["ping", "-c", "5", "apple.com"]`) streaming into the drawer, `Cmd+.` stopping a long one, one waiting on a prompt (`shell = true`, `run = "read -p 'Continue? ' x"` — with stdin closed it ends at once; `sudo -k ls` shows the hint); Save as Recipe… in Copy as LLM Context, applying it from the chip and from "AI: Copy Context from Recipe…", a glob recipe, Delete….
* **M8 (hand checks):** `Cmd+Y` Quick Look on an image and a PDF, the panel following the cursor, `Cmd+Y` / Esc closing it; `Cmd+K O` Open With list (default first) and Change Default App; `Alt+Cmd+R` Reveal in Finder (item, and the folder with nothing selected); Tags column dots and names, View: Filter by Tag…, `Cmd+K G` edit (then check in Finder); iCloud Download Now / Free Up Space on an iCloud Drive folder; Detail on a binary `.plist` (e.g. `~/Library/Preferences/*.plist`) and on apps in `/Applications` (signature, Gatekeeper, quarantine); File: Remove Quarantine… on a freshly downloaded app; `Alt+Cmd+F` Find by Name (and `Alt+Cmd+N` inside the prompt); `Cmd+I` Get Info (Automation prompt the first time); File ▸ Share… (AirDrop, Mail); app menu ▸ Services with files selected.
* **M6 (exit):** the SFTP suites pass against a throwaway local `sshd` and against a real server (OpenSSH 10.3 on macOS, over the LAN, key login), and, since 2026-12-12, against an OpenSSH container on Linux (`lscr.io/linuxserver/openssh-server` under OrbStack, `internal-sftp`, a throwaway key and pinned host key): conformance 9/9 (including cancel mid-copy), `sftp.rs` 5/5 (unknown host key refused, reconnect after a drop) and `sftp_transfer` 1/1 (connection dropped 2 MiB into an 8 MiB upload and download). Run: `DUSKC_SFTP_TEST_HOST=<alias> DUSKC_SFTP_TEST_SSH_CONFIG=<file with the alias's HostName/Port/IdentityFile/UserKnownHostsFile> cargo test … -- --test-threads=1`; the helper reads the extra config before `~/.ssh/config`, so `~/.ssh` stays untouched. Hand checks: connecting from the palette ("Connect: <host>") to a real host with a key in the agent, a password host, and an unknown host key (the askpass dialogs); the host badge and a `danger = true` host's red header and typed confirmation; a 7z and an encrypted zip from a real source.
* **M5 (exit):** two weeks of daily use as the primary file manager, from 2026-12-12. Hand checks: Copy as LLM Context to the clipboard and its "last settings" command; `Cmd+K T` with each installed terminal.
* **M2 (hand checks):** `Cmd+C` / `Cmd+V` with Finder; the Full Disk Access button in the error list; an SMB or exFAT volume (polling, no Trash, 2 s timestamps).
* **M4 (hand checks):** opening each archive format with `Enter`, a nested archive, the indexing panel and its Stop button on a large `.tar.zst`, the size warning; `F5` out of an archive and the read-only toasts inside one; `Cmd+P` ranking and `Cmd+Shift+G` with `~`, relative paths, Tab completion and an archive URI; Find in Files streaming into a tab with the Detail tab opening at the hit line; `Cmd+Shift+F` on a large repository (e.g. a Linux kernel checkout) for responsiveness.
* **M4 (gaps):** content search runs on local folders only (archives and later remote file systems need a `FileSystem`-based walker); search tabs restore as their folder, not as a search, and are not yet `search://` URIs (that waits for `ViewProvider`); the Detail tab shows no archive summary (entry count, compressed size); Frecency Jump has no bookmarks yet (bookmarks are not scheduled); archive indexes live in memory only (12 mounts), not in the scratch cache, so reopening a `.tar.zst` after a restart indexes it again.
* **UI review (hand checks):** title-bar click copies and double-click opens Go to; theme cards switch the theme; column switches and ▲/▼ in Settings with the window in front (driven from the background, only the switches registered).
* **M3 (hand checks):** First Launch on an empty config folder, skipping every step; Detail tab (`Cmd+Shift+V`) following the cursor, `Esc` restoring cursor, selection and scroll, and `F5` copying to the location underneath; Quick Select typing; Command Palette; a Settings change keeping comments in the real `config.toml`; the invalid-config banner after a hand edit; restart restoring all tabs; light/dark switching; IME with a real input method in rename, filter and palette.

### Phase 1: Daily Driver MVP (macOS)
**M1 — Shell & Table**
* Cargo workspace, `duskc` CLI args, GPUI window, `IoRuntime`, `VfsUri`/`VfsPath`, read-only `LocalFs`, virtualized table, cursor/selection, navigation and history, pane tabs, focus switching.
* CI: macOS build + tests. Signed and notarized development builds (Developer ID) produced by CI.
* Risk spikes: GPUI source choice; outbound OS drag-and-drop.
* `xtask` fixture generator for benchmark directories.
* **Exit:** In a 100,000-entry local directory, the first rows appear within 100 ms, scrolling drops no frames at the display refresh rate, and resorting never blocks input. Cold start to first frame within 10% of a bare native AppKit app that opens one window, both launched the same way and timed from the kernel's process start (`cargo xtask startup`). An absolute number is not used, because the macOS floor alone varies between about 145 and 175 ms by machine and OS version.
* **Status (2026-12-07):**
  * **Decisions:** GPUI is `gpui =0.2.2` from crates.io, with Metal shaders compiled at build time (building needs the Xcode Metal toolchain: `xcodebuild -downloadComponent MetalToolchain`). Outbound drag uses an AppKit dragging session on GPUI's `NSView` and offers Copy only, so a drop on the Trash never deletes.
  * **Measured (release build, Apple Silicon):**
    * First rows of a 100,000-entry folder: about 50 ms in the app (0.7 ms in the headless benchmark). Met.
    * Drag-out: dragging a file onto Finder or the Desktop copies it (confirmed by hand). Met.
    * Scrolling (`cargo xtask scroll`: 100,000 entries on a RAM disk, scrolled six rows a frame for 1,200 frames, on a 60 Hz display): frame median 16.67 ms, p99 under 17.7 ms, no dropped frames in 8 of the last 8 runs. Per frame, Dusk Commander's own render code takes under 1 ms and the main thread about 4.5 ms of CPU. Met. Earlier runs on a busier machine showed 1–3 slow frames (25–40 ms, once 442 ms) in 1,200, with Dusk Commander's own code at 0.3 ms in each, so the time went to GPUI drawing, the GPU or macOS; main-thread CPU was not yet recorded then. A dropped frame fails the check, so rerun it before chasing one. A 120 Hz ProMotion display is not yet measured.
    * Full listing: about 210 ms. Re-sort: 28 ms, off the UI thread, so input is never blocked. Met.
    * Cold start to first frame, measured from the kernel's process start time:
      * `cargo xtask startup` (7 interleaved direct launches each, after one warm-up): Dusk Commander median 171 ms, bare AppKit app (`xtask/startup/floor.swift`) median 171 ms, budget 188 ms. **Met.**
      * Launched through `open` (Finder, Dock, `duskc` CLI), launch services add 25–40 ms before `main`, the same for any app.
      * Precompiled shaders did not change the result.
    * **Where the time goes:** most of the time before AppKit reports launch is the main thread waiting on macOS (WindowServer, launch services), not CPU work. Dusk Commander's window setup and first draw take about 40–50 ms, mostly Metal setup inside GPUI.
  * **Exit criteria met.** Not part of them and left for later: CI (`.github/workflows/ci.yml`) has not run, because the repository has no GitHub remote yet; signing runs only once the Developer ID secrets exist. Until then, run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo xtask startup` and `cargo xtask scroll` locally.

**M2 — File Operations**
* `WritableFs` / `WatchableFs` for `LocalFs`, `EntryMeta.dataless` detection for iCloud/FileProvider files (never auto-hydrating), `TransferEngine`, `F5`–`F8`, clipboard integration, trash with original-path records, conflict modal with trash-backed overwrite, task queue drawer, watcher, notification/error model, logging, Full Disk Access handling.
* **Exit:** `LocalFs` passes the full conformance suite; cancelling a multi-GB copy stops within 200 ms and leaves no partial destination file; watcher refresh preserves cursor and selection.
* **Status (2026-12-07):**
  * **Decisions:** Local copies use `copyfile(3)` (data, mode, times, xattrs, ACLs; no clone flag, since copy-on-write is M7) with its status callback for progress, pause and cancel; other pairs stream in 1 MiB chunks. Rename uses `renamex_np(RENAME_EXCL)`. Trash uses `NSFileManager.trashItem`, and every trashed or overwritten item is recorded with its original path in `~/Library/Application Support/Dusk Commander/trash-log.tsv`. Watching uses FSEvents through `notify` (polling every 2 s on SMB/NFS/AFP/WebDAV), debounced to one refresh per 150 ms of quiet and at most one per second during a storm. Copy and move ask for confirmation, and paste doesn't (as in Finder). Trash doesn't ask where the volume has one; permanent delete always asks. The symlink policy is a per-transfer checkbox until `config.toml` arrives in M3. Logs go to `~/Library/Logs/Dusk Commander/duskc.log` (rotated at 5 MB, 3 kept), and crash reports with backtraces go next to it.
  * **Measured:**
    * Conformance suite (`crates/dusk_vfs/tests/conformance.rs`, 11 cases on `LocalFs`): listing, metadata, unusual names (invalid UTF-8 is rejected by APFS/HFS+ and surfaces as an error), cancellation mid-listing and mid-copy, error mapping, create/rename/remove, Trash with recorded location, metadata, `copy_within`, watching. Met.
    * Cancel (`cargo xtask cancel`, 3 GiB file on a RAM disk, cancelled after ¼ of it): `copyfile` path stops in 1.2 ms, streamed path in 21 ms; no file left at the destination. Met.
    * Watcher: with two items selected and the cursor on one, adding two files above them and deleting another from outside Dusk Commander refreshed the pane with the same items selected and the cursor on the same item (checked in the app). 500 changes in a burst give 1–4 refreshes (`crates/dusk_core/tests/watch.rs`). Met.
    * Transfer engine (`crates/dusk_core/tests/transfer.rs`): copy within and across file systems, conflicts (skip, keep both, replace if newer, replace with the old item trashed and recorded), duplicate in place, folder into itself refused, move by rename and by copy+delete, folder merge keeping skipped items, symlink loops, pause and cancel, trash and permanent delete.
  * **Not checked by hand yet:** `Cmd+C` / `Cmd+V` with Finder, the Full Disk Access button in the error list, and an SMB or exFAT volume (polling, no Trash, 2 s timestamps).

**M3 — Configuration, Keymap & Detail Tab**
* `dusk_config` with schema versioning and hot reload, keymap profiles + validation test, themes with light/dark switching, Settings window (sections for M1–M3 features), First Launch welcome, Command Palette, Quick Select, Detail tab with file preview (code, Markdown, images, file info), session restore, IME in text inputs.
* **Exit:** Keymap validation test passes for all built-in profiles; an invalid config edit keeps the previous config active and shows the error; a restart restores all tabs; a change made in the Settings window keeps every comment in `config.toml`, and the settings-coverage test passes; closing a Detail tab restores the opposite pane's cursor, selection and scroll exactly, and `F5` with a Detail tab open copies to the location underneath it; deleting `config.toml` and relaunching shows First Launch, and skipping every step leaves a working default configuration.
* **Status (2026-12-07):**
  * **Decisions:** `dusk_config` parses with `toml` + `serde_ignored` (unknown keys are warnings with their line) and writes with `toml_edit`; every write is validated before it is saved atomically. A file with an error keeps its last valid version active, per file (`config.toml`, `keymap.toml`, each theme). Hot reload watches the config folder and `themes/` with the M2 watcher. Themes override any subset of 34 tokens on top of the built-in Dusk Light / Dusk Dark palettes. Keymap profiles: `default-macos`, `commander-fn`, `vim-modal`; user overrides that bind an OS-reserved chord or an unknown action are skipped and listed in Settings. Quick Select filters with `nucleo-matcher` off the main thread (key context `FilePane QuickSelect`). The Detail tab previews code (tree-sitter, 12 grammars, first 512 KiB), Markdown (`pulldown-cmark`, up to 1 MiB, fenced code highlighted), images (up to 64 MiB), folders and file info; dataless files are never downloaded. Sessions are saved 500 ms after a change and at quit to `session.json`, locations stored byte-safe (UTF-8 text, otherwise hex).
  * **Measured / tested:**
    * Keymap validation for all three profiles, chord normalization and display (`crates/dusk_ui/src/keymap.rs`). Met.
    * Invalid edit keeps the previous config with the error line; broken theme keeps its previous version; first launch defaults; updates keep every comment (`crates/dusk_config/tests/reload.rs`). Settings coverage and choice round-trip (`crates/dusk_ui/src/settings.rs`). Met by test.
    * Session file round-trips any bytes (`crates/dusk_core/src/session.rs`); a launch with two folders wrote `session.json` with both tabs and the cursor.
    * Startup with config loading: 176 ms vs 184 ms budget (`cargo xtask startup`).
  * **Not checked by hand yet** (written while the author was away from the Mac): First Launch on an empty config folder and skipping every step; Detail tab (`Cmd+Shift+V`) following the cursor, `Esc` restoring cursor, selection and scroll, and `F5` copying to the location underneath; Quick Select typing; Command Palette; a Settings change keeping comments in the real file; the invalid-config banner after a hand edit; restart restoring all tabs; light/dark switching; IME with a real input method (e.g. Japanese) in rename, filter and palette.

**M4 — Archives & Search**
* `ArchiveFs` (zip, tar, tar.gz, tar.zst) with layered URIs and Zip Slip protection, Go to Location, `Cmd+P` frecency jump, content search view.
* **Exit:** Zip Slip and malicious-symlink test archives are rejected; a 2 GB `.tar.zst` indexes with progress and can be cancelled without UI stalls; search results stream within 200 ms of the first hit.
* **Status (2026-12-07):**
  * **Decisions:**
    * `dusk_vfs::Vfs` routes every URI to its backend (`LocalFs`, `ArchiveFs`); panes read through it, and write and watch only where the backend can. Archives are read-only: trash, delete, rename, new folder, paste and move out of one show a toast instead.
    * Readers: `zip` 9 (deflate, deflate64, bzip2, zstd, lzma, xz), `tar` 0.4 with `flate2` (zlib-rs) and `zstd`. Zip and plain tar read single entries by offset; `.tar.gz` and `.tar.zst` decompress from the start to the entry, so `seekable_read` is false for them.
    * Indexing runs on a blocking thread with a byte counter (progress) and a cancel check on every read. The index of the last 12 archives stays in memory, keyed by the container and stamped with its size and modified time. Archives inside archives, or on non-local file systems, are copied into `~/Library/Caches/Dusk Commander/Archives` first, pruned to `archives.scratch_cache_mb`. Dataless iCloud archives are not opened, so nothing is downloaded by browsing.
    * Opening a file from an archive with the default app copies it to `~/Library/Caches/Dusk Commander/Opened` first; dragging and `Cmd+C` of archive items are refused (no file to hand over), `F5` works.
    * Content search: `ignore`'s parallel walker (hidden files follow the pane, `.gitignore` per `search.respect_ignore_files`), `grep-searcher` with smart case, fixed strings unless `.*` is on, binary files skipped at the first NUL, files over `search.max_file_size_mb` and dataless files skipped. The first hit is sent at once, then batches every 150 ms. Results open as a tab in the active pane (one row per file, with its first hit and count), and the Detail tab opens in the other pane at the hit line.
    * Frecency: visits are counted per location in `visits.json` (Application Support), scored as count × an age weight (4 within a day, 2 a week, 1 a month, 0.5 three months, 0.25 older). `Cmd+P` matches visits and the files under the active folder (up to 100,000, `.gitignore` honored) with `nucleo-matcher` off the main thread.
    * Go to Location (`Cmd+Shift+G`) takes `~`, absolute and relative paths (with `..`) and any URI; Tab completes folder names; a folder opens, an archive mounts, a file opens its folder with the cursor on it.
  * **Measured / tested:**
    * Zip Slip, absolute paths, `..` behind backslashes, escaping and absolute symlinks, entries under a symlink and symlink-over-folder archives (zip and tar, raw headers) are all refused (`crates/dusk_vfs/tests/archive.rs`). Every format lists and reads, nested archives open, `F5` copies out (`crates/dusk_core/tests/transfer.rs`). Met.
    * `cargo xtask archive` (RAM disk): a 2,084 MB `.tar.zst` of 4 GiB text-like data in 40,960 files indexes in 1.7 s (1.3 GB/s compressed) with 94 progress updates at frame rate; cancelled halfway it stops in 18.5 ms; a 1 ms ticker on the async runtime never waited more than 3.4 ms. Met.
    * Search (`crates/dusk_core/tests/search.rs`, 5,000 files): first hit after 9 ms; every hit reaches the receiver within 31 ms of being found. Met.
    * Startup: 153–157 ms against a 139–143 ms floor (10% budget not met), the same as the M3 commit measured alongside it; see Open Follow-ups.
  * **Not checked by hand yet:** see Open Follow-ups (M4).

**M5 — AI Essentials & Terminal Handoff**
* Token counter, Copy as LLM Context dialog (XML/Markdown, tree header, secret/lockfile exclusion, content-level secret redaction guard), Open in External Terminal, argv-template custom commands.
* **Exit (Phase 1 complete):** The author uses Dusk Commander as their primary macOS file manager for two weeks; secret-exclusion and content-redaction tests pass; a file named with shell metacharacters cannot inject commands.
* **M5 Status (2026-12-12, built; exit waits on two weeks of daily use):**
  * **Token counter — done.** New crate `dusk_ai` (`tokens.rs`): `o200k_base` via `tiktoken-rs`, files read in parallel (8 at a time) on `IoRuntime`. Folders honor `.gitignore` / `.ignore` / Git excludes (local folders; archives are walked through the VFS without ignore rules) and never enter `.git`; a file selected directly counts even if ignored; hidden files count. Binary files are recognized by a NUL byte or a known signature in the first 8 KB; dataless iCloud files are skipped unread; files over `ai.file_cap_mb` (5) or past `ai.total_cap_mb` (50) are estimated at 4 bytes per token. A walk stops at 200,000 files. The pane's status line shows `3 of 10 selected · 20 KB · ~5.1k tokens` 250 ms after the selection settles (`…` while counting, `(n skipped)` for binary/cloud/unreadable files), amber from `ai.warn_percent` (80%) of `ai.budget_tokens` (200,000) and red past it. Settings gains the **AI & Context** section. Model presets (128k / 200k / 1M) as a list come with the Copy as LLM Context dialog, where the budget bar needs them.
  * **Copy as LLM Context — done.** `dusk_ai::pack` plans a pack: secret files by name (`.env*` except `.example` / `.sample` / `.template` / `.dist` / `.defaults`, `*.pem`, `*.key`, `*.p12`, `*.pfx`, `id_*` private keys, `.npmrc`, `.pypirc`, `.netrc`, `.git-credentials`, kubeconfig, `*.tfvars`, `*.tfstate`, ...) are never read; lockfiles, generated files (minified, source maps, `@generated` / `DO NOT EDIT` / long-line content), binaries, files over the caps and dataless cloud files are listed with their reason. `dusk_ai::secrets` scans included text (private key blocks, AWS, GitHub, GitLab, Slack, Stripe, Google, OpenAI and Anthropic keys, JWTs, and `password = "..."`-style assignments with an entropy check so placeholders pass) and redacts to `[REDACTED <kind>]`; findings carry byte ranges, never the secret. The dialog (`Cmd+Shift+C`, Edit menu, palette) shows the budget bar with `ai.budget_presets` as chips (a click sets `ai.budget_tokens`), XML / Markdown, tree header, respect `.gitignore` (on by default; turning it off reads the selection again), Clipboard or a file in the other pane's folder (`<folder>-context.xml`, numbered if taken), the included list (untick to leave out) and the skipped list (one-click Include; secrets need "Include once…" then a confirming click, never remembered). With findings the button reads "Redact and Copy"; "Copy as is" is one click away. `Cmd+Return` copies; the toast names up to three skipped files. Format, tree header, `.gitignore` and destination are remembered per repository in `context.json` in the support folder; "AI: Copy as LLM Context (last settings)" copies without the dialog when the pack fits the budget and the guard found nothing. New keys: `ai.budget_presets`, `ai.format`, `ai.tree_header`, `ai.skip_generated`, `ai.secret_guard`, plus a locked row "Secret files are left out". Tests: `crates/dusk_ai/tests/pack.rs` (exit criterion: secrets stay out, content is redacted) and unit tests for names, patterns, placeholders, tree and both formats.
  * **Open in External Terminal — done.** `Cmd+K T` (and the palette) opens `terminal.app` (Terminal, iTerm2, Ghostty, WezTerm, Alacritty, kitty) in the active pane's folder, or the folder holding the archive being browsed, through `/usr/bin/open` with the folder as one argument (`dusk_core::terminal`). Remote folders show a toast.
  * **Custom commands — done.** `[[commands]]` in `config.toml` (`name` plus `argv`, or `shell = true` plus `run`) appear in the palette as "Run: <name>". Placeholders `{dir}`, `{target_dir}`, `{selected_files}`, `{file}`, `{name}` become whole arguments (one per selected item) and are never shell-parsed; in shell mode each value is single-quoted. Unknown placeholders are errors, local files only. Commands run on `IoRuntime` in `{dir}` with stdin closed; a toast reports finished or the exit code with the last output line. Only the command's name is logged. Settings has a "Terminal & Agents" section (terminal choice, the list of commands with "Edit in config.toml", a locked row). Tests: `crates/dusk_core/tests/custom_commands.rs` (exit criterion: ten hostile file names through argv and shell mode, no command injected) plus unit tests.
  * **Startup budget — met again.** Marks on this Mac: `main` ~14 ms and "app launched" ~100 ms, the same as the bare AppKit app; after that GPUI's window and Metal setup take ~32 ms, building the menu bar took ~9 ms, and the first draw ~12 ms. The menu bar is now installed right after the first frame (no one can open a menu earlier; shortcuts don't depend on it). `cargo xtask startup 15`, three runs: Dusk Commander 158 / 158 / 160 ms against the bare app's 150 / 150 / 151 ms (5–6%, budget 10%); before the change 7–10%.
  * **Bundle fix:** `cargo xtask bundle` overwrote `Dusk Commander.app/Contents/MacOS/duskc` in place; macOS caches a binary's code signature per file and killed the next launch (SIGKILL, exit 137, no output). The old binary is now removed before the copy.
  * **Exit criteria:** secret exclusion and content redaction (`crates/dusk_ai/tests/pack.rs`) and shell metacharacters (`crates/dusk_core/tests/custom_commands.rs`) pass. Two weeks as the primary file manager: started 2026-12-12. Hand checks: see Open Follow-ups (M5).

### Phase 2: Daily Driver Complete
**M6 — Remote & More Archives:** `SftpFs` via system `ssh`, 7z, encrypted-archive prompts, connection badges, `danger` locations.  
* **M6 Status (2026-12-12, built; hand checks and the container run open):**
  * **7z and encrypted archives — done.** `sevenz-rust2` (AES-256, LZMA/LZMA2, BZip2, PPMd); solid and non-solid; reading one entry drains only its block. Encrypted zip (AES and ZipCrypto, `zip` with `aes-crypto`) and 7z (with or without header encryption). A pane that hits one shows "Enter Password…" and a masked dialog; the password is checked on the smallest encrypted entry, kept in memory (`Zeroizing`) for the mount only, dropped on a wrong try and when the mount is evicted, and never logged. Tests: `crates/dusk_vfs/tests/encrypted_archives.rs`.
  * **SftpFs — done.** One `ssh` process per host (`/usr/bin/ssh -s -- <host> sftp`, `ssh.program` in `config.toml`), started in its own session so prompts go to askpass, reconnected on next use when it dies. Each host is its own file-system instance, so cross-host copies stream through Dusk Commander and same-host copies use `copy-data`. `sftp://host` with no path opens the login folder. OpenSSH quirks handled: ENOTDIR reported as "no such file", "already exists" reported as a generic failure, and `posix-rename` replacing (Dusk Commander checks first; case-only renames work on case-insensitive servers). No watching and no Trash on SFTP.
  * **Askpass — done.** `ssh` runs the Dusk Commander binary as `SSH_ASKPASS` (`SSH_ASKPASS_REQUIRE=force`); the helper passes the prompt over a Unix socket in a 0700 folder with a random per-launch token (`dusk_core::askpass`). Passwords and passphrases get a masked dialog; an unknown host key shows ssh's fingerprint text and needs a click on "Trust and Connect" (Return doesn't accept it); ssh then writes `known_hosts` itself. Dialogs queue behind each other and vanish if ssh stops waiting.
  * **Resume — done.** A file whose connection drops is retried up to 5 times (1, 2, 4, 8, 16 s; cancellable), replacing the partial file; the drawer reads "Connection lost. Retrying (n of 5)…". Test: `crates/dusk_core/tests/sftp_transfer.rs` kills every server session 2 MiB into an 8 MiB upload and download and checks the bytes.
  * **Badges and danger — done.** Remote panes start their path bar with a host chip and a state dot (green connected, amber connecting/lost, red failed). Settings gains **Connections** (`ssh.program`, the danger hosts, locked rows for host-key checking, passwords and resume). The palette lists `~/.ssh/config` hosts (with `Include`) and servers visited before as "Connect: <host>"; "SFTP: Connect to Server…" opens Go to Location, which takes `user@host`, `user@host:/path`, `user@host:relative` (inside the login folder) and `sftp://` URIs.
  * **Tests:** SFTP conformance (9 cases, `crates/dusk_vfs/tests/conformance.rs`) and `crates/dusk_vfs/tests/sftp.rs` (unknown host key refused, home folder, reconnect after a drop, archives on the server, hosts kept apart) against a throwaway `sshd` with `StrictHostKeyChecking yes`.
  * **Real server (2026-12-12):** `DUSKC_SFTP_TEST_HOST=user@host cargo test -p dusk_vfs --test conformance --test sftp -- --test-threads=1` and the same for `-p dusk_core --test sftp_transfer` run every SFTP test against a real host through the user's own `~/.ssh/config` and agent. Fixtures are written over `ssh` into a `mktemp -d /tmp/duskc-test.XXXXXX` folder, removed at the end; a dropped connection kills the test's own `ssh` clients. Against OpenSSH 10.3 on macOS over the LAN: 9 + 5 + 1 passed (including `copy-data` and its cancel, and the drop 2 MiB into an 8 MiB upload and download). `--test-threads=1` keeps one test's drop from killing another's connection.
**M7 — Power Operations:** Undo/Redo, Directory Compare & Sync, File Compare & Safe `.env` Key Diff (`Cmd+K F`), Batch Rename, Folder Sizes, copy-on-write fast paths, full metadata policy, verified writes.  
* **M7 Status (2026-12-12, features done; exit checks open):** every M7 feature is built and tested. Exit: compare/sync with mtime precision and Unicode forms is covered by tests; the SFTP suites pass against an OpenSSH container on Linux (see M6 exit); the menu-bar check by hand is still open.
  * **Copy-on-write, metadata policy, verified writes — done.** Local copies use `copyfile(3)` with `COPYFILE_CLONE` when `file_operations.clone_files` is on and every kind of metadata is kept (a clone carries all of it); `copyfile` falls back to a real copy off APFS. New keys `preserve_permissions` (off: `0644`), `preserve_xattrs`, `preserve_acls`, `preserve_tags` (Finder tags kept or dropped independently of other attributes), `atomic_writes` (hidden `.name.duskc-*` file renamed into place) and `verify_copies` (blake3 of source and copy through the VFS, so it works for SFTP too; a mismatch fails the item and removes the copy). Between different file systems only the modification time and, if kept, the mode carry over. Tests: `crates/dusk_core/tests/copy_policy.rs`.
  * **Undo / Redo — done.** `dusk_core::undo`: the transfer engine records each top-level item it creates (a new folder covers its contents; items merged into an existing folder are recorded one by one), each rename-move, and each item it trashes (deletes and overwrites), with where the Trash put it. Undo reverses the steps last-first: renames back, created items to the Trash, trashed items back from the Trash; redo does them again. Renames and New Folder record too. Every step goes through `LocalFs::rename`, which never replaces, so undo stops with "something named … is in the way" rather than overwrite anything that appeared since. Not recorded: permanent deletes, moves across volumes (copy, then permanent delete of the source), and anything that writes to another file system; their dialogs say "This can't be undone with ⌘Z". Copies from a server or archive to this Mac are undoable (only the local copies go). 100 actions deep, in memory for the session. `⌘Z` / `⇧⌘Z` in a text field edit its text (fields have their own undo; password fields keep none); elsewhere they act on files, also in the Edit menu and palette. Tests: `crates/dusk_core/tests/undo.rs`.
  * **Batch Rename — done.** `Cmd+K N` (also File menu, palette "File: Batch Rename…") on the selection or the cursor's item. Find / replace (plain or regex with `$1` groups, match case), case change (lower, UPPER, Title Case), and a name template: `{name}`, `{n}` / `{n:3}` counter from a chosen start, `{date}` / `{time}` modified, `{ext}`, `{parent}`. The extension is kept unless "incl. extension" is on. A live before → after preview marks invalid names, two items getting one name, and names already in the folder (case-insensitively on case-insensitive volumes); only items without problems are renamed. Every item goes through a hidden temporary name first, so swaps and chains work and nothing is replaced. One ⌘Z undoes the whole batch on local disks. `dusk_core::batch_rename`; tests in its unit tests and `crates/dusk_core/tests/batch_rename.rs`.
  * **Folder Sizes — done.** `Cmd+K S` (View menu, palette "View: Folder Sizes") turns sizes on or off for the active tab; `panes.folder_sizes` turns them on for new tabs. Folders are measured four at a time on the I/O runtime and fill in as they finish (`…` while measuring); the Size column gets a proportional bar for each item's share of the largest, the status bar shows the folder total (or "measuring N folders…"), selections add folder sizes, and sorting by Size ranks folders by their totals. Leaving the folder or closing the tab cancels the walk. Local walks use `lstat`: hard links count once, symlinks aren't followed, other volumes aren't entered (from `/` the firmlinks into the Data volume are, and `/System/Volumes` is skipped), iCloud placeholders count by size without being downloaded; totals match `du`. SFTP and archives are walked through the VFS. The Detail tab shows a previewed folder's total (live while measuring, then size, on-disk size, files, folders, unreadable, iCloud-only), and with the cursor on `..` it shows the current folder as a breakdown: every item largest first with a bar and its percentage, reusing sizes the pane already measured. `dusk_core::folder_size`.
  * **File Compare & `.env` key diff — done.** `Cmd+K F` (File menu, palette "File: Compare Files") compares the cursor file of the left pane with the right pane's, on any pair of file systems, in a Detail tab over the pane that isn't active. Text up to 4 MB: a syntax-highlighted side-by-side line diff (patience algorithm via `similar`), changed lines tinted, unchanged runs folded to 3 lines of context ("Show all lines" / click a fold to expand), `+added −removed` in the header. Binary or larger files: identical or not, by size and blake3 hash. iCloud placeholders aren't downloaded. `.env*` / `*.env` files: key-only diff — changed, only left, only right and same keys (differences first), values shown as `••••••` until "Show values" for that diff; `export`, quotes and comments understood, a repeated key keeps its last value; `EnvEntry`'s `Debug` never prints values. A comparison doesn't follow the cursor; `Esc` closes it. `dusk_core::compare`.
  * **Directory Compare & Sync — done.** `Cmd+K C` (File menu, palette "File: Compare Folders") compares the folders of both panes on any pair of file systems in a Detail tab over the other pane. Names match across Unicode normalization forms (NFD/NFC) and case-insensitively when either side is; a pair whose names differ only that way shows in italics and isn't synced (it would leave both names on a case-sensitive server). Files compare by size and modification time with `file_operations.compare_mtime_tolerance` (default 2 s: FAT, whole-second SFTP); symlinks by target; folders on both sides are walked, a folder on one side is one item. Statuses: same, left/right newer, different, only left/right, file vs folder, unknown. `C` compares contents (blake3 of equal-size files): when anything is on a server or in an archive it first says how much it will read on this Mac and from elsewhere, and starts on a second `C`; iCloud placeholders are never read. Identical items are hidden (`H` shows them). `Space` marks, `⌘A` marks every difference, `←`/`→` set the direction (defaults: toward the missing or older side), a marked folder stands for every difference inside, `↩` syncs: a confirmation lists the copies each way and how many replace something (to the Trash locally, deleted on a server; danger hosts need the typed name), then one copy task per destination folder runs with conflicts preset to Replace (`TransferOptions::on_conflict`), so local syncs are undoable. The comparison runs again when a task finishes; `⌘R` runs it again by hand. `dusk_core::dir_compare`; tests: unit tests and `crates/dusk_core/tests/dir_compare.rs` (1 s mtime gap, NFD vs NFC name, same size and time with different bytes, sync leaves no differences, local and stream-only file systems).
  * **SFTP follow-ups from use:** the error view offers Back (and Disconnect for remote locations) instead of "Go to enclosing folder" at a server's root; "SFTP: Disconnect" and a click on the host chip close the connection and move panes on that host back through their history to a non-remote location (or home).
**Order change (2026-12-12, user decision):** M12 (Docker) is built right after M7, before M8–M11. Until the M11 terminal drawer exists, "exec into a container" copies `docker [--context <name>] exec -it <name> sh -c '…bash, else sh'` to the clipboard for the user's own terminal (Dusk Commander does not run the `docker` CLI for exec), and Compose Up/Down stream their output into the Docker view's status line.
**M8 — macOS Integration:** Quick Look (`Cmd+Y`, Finder's shortcut — `Space` stays selection — via `QLPreviewPanel`, alongside the Detail tab preview), Open With / default apps (LaunchServices), Reveal in Finder, Finder tags (column, filter, edit), iCloud `Download Now` / `Free Up Space` actions, binary `.plist` & `.app` signing/notarization/quarantine Detail preview (with confirmed `com.apple.quarantine` removal), Get Info, Share menu and Services, Spotlight-backed name search (`NSMetadataQuery`) as a fast option next to content search, a native menu bar with every action, and a Homebrew cask.  
* **M8 Status (2026-12-12, all 5 parts built; the cask waits on a public release):**
  * **Quick Look — done.** `Cmd+Y` (File menu, palette) opens the system `QLPreviewPanel` on the selection (or the cursor item) and closes it again; it follows the active pane's cursor and selection while open and never takes the keyboard. The panel finds its controller along the responder chain, so Dusk Commander adds the three controller methods to its application class (`dusk_macos::quicklook`). Files on this Mac only; elsewhere a toast points to the Detail tab.
  * **Reveal in Finder — done.** `Alt+Cmd+R` selects the items in Finder (the folder itself when nothing is selected); items inside an archive reveal the archive.
  * **Open With / default apps — done.** `Cmd+K O` lists the apps Launch Services offers (default first, marked), filtered by typing; files in archives or on servers are copied out first, as `Enter` does. "File: Change Default App…" sets the app for files of that type.
  * **Finder tags — done.** A **Tags** column (Settings → Panes & Columns) shows each item's tag colors and names, read from the `com.apple.metadata:_kMDItemUserTags` attribute on the I/O runtime only when the column or a tag filter needs them (`dusk_core::tags`). "View: Filter by Tag…" lists the folder's tags and shows only the items carrying one (the status bar says which; leaving the folder clears it). `Cmd+K Shift+T` (was `Cmd+K G` until M10) edits the selection's tags as a comma-separated list, starting from the tags all of them share; tags are written through `NSURLTagNamesKey`, so Finder and Spotlight see them and known tags keep their colors.
  * **iCloud — done.** "iCloud: Download Now" and "iCloud: Free Up Space" (File menu, palette) act on the selection, folders included (every file inside); items not in iCloud Drive are skipped and the toast says what happened. Browsing still never downloads.
  * **Property lists and code signing — done.** Binary `.plist` files (`bplist00`, up to 16 MB) preview as XML ("Binary property list, shown as XML"); XML `.plist` files highlight as markup. For apps, bundles (`.appex`, `.framework`, …), installers, disk images and executables on this Mac, the Detail tab adds Signature (Developer ID / ad-hoc / not signed, with the issuing chain and team), Identifier, Runtime (hardened or not), Notarization (stapled ticket), Gatekeeper (`spctl --assess`: accepted/rejected and its source) and Quarantine (downloaded by which app, when). `codesign` / `spctl` / `stapler` run from `dusk_core::codesign` with argv arrays, on the I/O runtime, cancelled when the cursor moves. "File: Remove Quarantine…" asks first (it skips Gatekeeper's first-open check), then clears `com.apple.quarantine` from the selection and everything inside bundles.
  * **Spotlight name search — done.** "Search: Find by Name (Spotlight)…" (`Alt+Cmd+F`, Find menu) opens the Find prompt with **Names** on (`Alt+Cmd+N` switches between names and contents). An `MDQuery` (`dusk_macos::spotlight`, `kMDItemFSName == "*text*"cd`, diacritics ignored, case per `Alt+Cmd+C`) scoped to the pane's folder runs on the I/O runtime; files and folders come back as one search tab (up to 5,000; hidden items only when hidden files show), opening folders navigates into them. Only what Spotlight indexed is found.
  * **Get Info, Share, Services — done.** `Cmd+I` asks Finder (via `osascript`, paths as arguments; macOS asks once for Automation permission, `NSAppleEventsUsageDescription` in the bundle) to open Get Info windows. "File: Share…" shows `NSSharingServicePicker` for the selection. The app menu's Services submenu works for files: GPUI handed AppKit the menu item instead of its submenu, so Dusk Commander re-points it, registers file URLs as its send type, and adds `validRequestorForSendType:returnType:` / `writeSelectionToPasteboard:types:` to GPUI's view, serving the active pane's selection.
  * **Menu bar — done.** Every palette command has a menu item (`app_menus()`; the `every_command_is_in_the_menu_bar` test fails otherwise). Added: Change Default App, Open in Terminal, iCloud and Docker submenus (File); Copy as LLM Context Again (Edit); Close Preview, Filter by Tag (View); Open Folder or Preview File, First / Last Item, Connect to Server, Disconnect (Go); Show Next / Previous Tab (Window); Open Themes Folder, Reload Configuration (Help).
  * **Homebrew cask — prepared.** `packaging/homebrew/dusk-commander.rb.in` (app plus the `duskc` binary link, Apple silicon, macOS 13+, `zap` of the config, support, cache and log folders). `.github/workflows/release.yml` runs on a `v<version>` tag: checks the tag against `Cargo.toml`, builds, signs and notarizes when the signing secrets exist, attaches `DuskCommander-<version>.zip` to a GitHub release, and, with a `HOMEBREW_TAP_TOKEN` secret, writes `Casks/dusk-commander.rb` to `ejci/homebrew-tap`. Still needed (owner's call): the repository public, the tap repository, the token, and ideally a Developer ID certificate so Gatekeeper doesn't stop the first launch.
  * **Settings:** the locked "Always on" rows show a small outlined badge with a green dot instead of the lock emoji.
**M9 — Workflow Extras:** Context Recipes, Command Runner drawer.
* **M9 Status (2026-12-12, built; hand checks open):**
  * **Command Runner — done.** "Run: <name>" streams the command's output into its own tab in the bottom drawer (`Ctrl+\``), which opens on it: stdout and stderr (stderr in amber) line by line with ANSI escapes removed, the last 20,000 lines kept, following the end unless scrolled up; the header shows the folder, running time, exit code or "Stopped". `Cmd+.` (or Stop) sends SIGTERM to the command's process group, SIGKILL 3 s later. A partial line left unfinished for 0.7 s while the command runs shows as "Waiting for input? … can't be typed into" with "Open Terminal Here". Up to 8 runs are kept; × closes one (stopping it), Run Again repeats it. `dusk_core::custom_commands::start` streams; `run` is built on it. Tests: lines and stderr, exit code and last line, prompt detection, Stop ending a shell and its child.
  * **Context Recipes — done.** In Copy as LLM Context, a **Recipe** row lists the repository's recipes (chips; a click packs it relative to the repository root), "Save as Recipe…" names what the dialog was opened on (files as paths, folders as `dir/`), and "Delete…" asks inline. Entries may be globs (`crates/*/src/**/*.rs`, `**/README.md`), matched while walking the repository (honouring "Respect .gitignore"), at most 20,000 files; entries with `..` are refused; missing ones are listed. Stored per repository in `recipes.json` in the support folder, never in the repository. "AI: Copy Context from Recipe…" (palette, Edit menu) picks one first. Test: `dusk_ai::recipes`.
  * **Exit:** SFTP conformance against an OpenSSH container and compare/sync precision were met in M6/M7; every action is in the menu bar (M8 part 5 test).
* **Exit:** SFTP conformance suite passes against an OpenSSH container (including connection drop mid-transfer); compare/sync handles mtime precision and Unicode normalization differences without false positives; every action is reachable from the menu bar.

### Phase 3: Developer Cockpit
**M10 — Git (read-only):** Telemetry, scan guards, changed-files filter, `git-status://`, `git-log://`, branch and worktree lists, `GitTreeFs`, Open in Git App.
* **App icon choice (2026-12-12, between M10 parts):** `general.app_icon` (Columns — the default and the bundle's icon — Columns with Pills, Columns with Hairline, Dusk Split, Day & Night, Horizon Sun, Sunset Bands, Split D; the artwork was redrawn and Classic removed on 2026-12-12) and `general.app_icon_style` (`auto` follows the appearance, or `light` / `dark`). Settings → General shows a picker with each icon and its name; its thumbnails are rendered with resvg as PNG (on the I/O runtime, once), exactly like the Dock icon — GPUI's own SVG images shifted the colors. The choice is the Dock icon while the app runs (rendered with resvg on the I/O runtime, set with `setApplicationIconImage`); Finder and a closed app keep the bundle icon, since rewriting the bundle would break its signature. Icons live in `assets/icons/app-icon-<name>-{light,dark}.svg`. Test: every bundled icon renders.
* **M10 Status (2026-12-12): all 4 parts built; hand checks open** (1 telemetry, 2 `git-status://` + diff Detail, 3 `git-log://` + `git-tree://`, 4 branch and worktree lists). Still open (smaller): commit graph lanes, History filtered to a folder/file, a unified diff style for working-tree changes, `/` filter in the Git view, branch names typed into `git-tree://` URIs (Go to Location), `core.fsmonitor`. Exit criteria still to check by hand: Git status on a 100k-file repository never blocks scrolling.
  * **Part 1 — telemetry, filter, hand-off — done.** New crate `dusk_git` (gix, no network or write features). In local folders inside a repository the path bar shows `⎇ main ↑2 ↓1 *` (detached: `HEAD 3f2a1c9`; "Merging"/"Rebasing"/… while one is in progress); changed items get a colored letter (`M A D R T ? ! U`) and folders a dot in the color of the strongest change inside; items inside an untracked or ignored folder share its mark. A **Git Status** column (Settings → Panes & Columns) spells it out. The status bar says "origin/main (fetched 3 h ago)" when ahead or behind, since counts are as of the user's last fetch. `Cmd+K M` (Git menu, palette) shows only changed items and folders with changes; it stays on while browsing. **Scan guards:** status runs on the I/O runtime after each listing, shared between panes for 2 s; repositories with more index entries than `git.status_limit` show only the branch; submodules aren't scanned; `.git` churn never reloads a folder (the watcher skips it) and a separate non-recursive watch on `.git` refreshes only the status. `core.fsmonitor` isn't used yet. **Git: Open in Git App** runs `git.app` (argv, `{repo}`), or the first installed of Fork, Tower, Sublime Merge, GitHub Desktop, GitKraken, Sourcetree. Settings → Git: `status`, `status_limit`, `show_ignored`, `app`, and a locked "Git is read-only" row. Edit Tags moved from `Cmd+K G` to `Cmd+K Shift+T`, so `Cmd+K G` is free for Git status. Tests: `crates/dusk_git/tests/status.rs` (letters, branch, upstream, ahead/behind, stashes, limit, detached HEAD, and `.git` byte-for-byte unchanged after a scan).
  * **Part 2 — Working Tree view — done.** `Cmd+K G`, Git menu → Changes, palette "Git: Show Changes", or a click on the branch badge opens the **Git view** over the active pane's folder (like the Docker view: `Esc` / `Cmd+[` return to the folder; the tab is titled "Git"). Header: Changes / History sections (`1` / `2`, `←` / `→`), the branch with ↑↓, the repository state (Merging, Rebasing…), detached HEAD and stash count. Changes come in **Conflicted, Staged, Unstaged, Untracked** groups (a file staged and changed again is in both; staged renames show the old path). The focused change's diff opens in a Detail tab over the other pane: side by side, syntax-highlighted, unchanged runs folded — staged is HEAD → index, unstaged is index → working tree, untracked is nothing → file, a conflict is ours (index stage 2, else HEAD) → the working tree; `.env*` files use the key-only diff with values hidden; binary or over 4 MB says "differ". `Space` marks changes; `F5` and Copy as LLM Context act on the marked changes (or the cursor's) as files in the working tree (deleted files are skipped). `Enter` closes the view and puts the cursor on the file in its folder; `d` reopens a closed diff; `Cmd+R` rescans (a watch on `.git` rescans after commits, `git add`, checkouts and fetches; plain edits show after `Cmd+R`). `dusk_git::diff` (`RepoStatus::changes`, `versions`), `dusk_core::compare::compare_contents`, `crates/dusk_ui/src/git_view.rs`, `git_ws.rs`.
  * **Part 3 — History and `git-tree://` — done.** `Cmd+K H`, Git menu → History, palette "Git: Show History", or `2` in the Git view: the newest 5,000 commits reachable from HEAD by commit time (short id, branch/tag/HEAD labels, summary, author, age). The focused commit shows in the Detail tab: summary and full message, id, author and email, date, committer if different, parents (a merge compares with its first parent), the changed files with `+added −removed` (click one to jump to it), and a unified diff of every file with 3 lines of context; `.env*` files show only line counts; binary and over-2-MB files say so. `dusk_git::log` (`log`, `commit_detail`), `dusk_core::compare::unified`, `crates/dusk_ui/src/git_detail.rs`. `Enter` on a commit opens its files in a new tab of the same pane (`Cmd+W` returns to the log); `Shift+Enter` opens them in a new tab of the other pane (closing the Detail tab there) — ready for Compare Folders against the working tree; `d` shows the commit's details. **`git-tree://<commit>@<repository>!/path`** (`VfsUri::GitTree`, `%`/`!` escaped like archive paths) is a read-only file system (`dusk_git::tree_fs::GitTreeFs`, registered with `Vfs::set_git`): folders are trees, files are blobs, symlinks show their target, executables `755`, submodules are "other", every item dated with the commit's time; previews, copying out, Compare and archives inside a commit work like on any read-only location. The commit is always a full id (`tree_fs::resolve` turns `main`, `v1.0`, `HEAD~2` into one before mounting), so a mounted tree never changes.
  * **Part 4 — branches and worktrees — done.** Git menu / palette **Git: Branches…** lists local branches (current first, then newest, with ↑↓ against their upstream) and remote branches, each with its last commit's summary; picking one browses its tree (`git-tree://`, pinned to that commit). **Git: Worktrees…** lists the main worktree and linked ones with their branch (current / main / missing); picking one opens its folder. Both read only (`dusk_git::refs`).
  * **Git in the preview (requested 2026-12-12).** A previewed local file or folder inside a repository shows **Branch** (with upstream and ↑↓ "as of the last fetch", and the repository state), **Git status** (e.g. "Modified (staged), Modified (not staged)", "Untracked (inside an untracked folder)", "3 changed items inside", "unchanged") and the **last commit** that changed it (summary; short id, author, date and age), found by walking first-parent history up to 5,000 commits (`dusk_git::last_change`). Read on the I/O runtime; the status scan is shared with the panes.
  * **Tests:** `crates/dusk_git/tests/status.rs` also covers `GitTreeFs` (listing, an old commit's content, ranges, a symlink, hidden files, not writable), `resolve`, branches with upstream counts and worktrees from both sides; `dusk_vfs` round-trips `git-tree://` URIs (including an archive inside one); groups (staged + unstaged, rename source, untracked), the versions each diff compares, the size limit, history order and labels, a commit's files and contents, a root commit, `last_change` for a file, a folder and the root — each checking `.git` is unchanged byte for byte; `dusk_core` tests the unified hunks.
* **Preview Content / Info (requested 2026-12-12).** A file's preview header has a **Content | Info** switch (also `I` in the preview, View menu, palette "View: Preview Content or Info"); it stays as set while the preview follows the cursor. Folders and files without previewable content always show Info. `panes.preview_shows` (`"content"` default, or `"info"`) picks what a new preview starts on (Settings → Panes & Columns → "Preview opens on").
* **Quit crash fixed (2026-12-12, M12 bug).** Every quit aborted: the Docker cleanup at quit awaited a Tokio timeout on GPUI's executor (no Tokio reactor), and a panic during `applicationWillTerminate` can't unwind. The timeout now runs inside the I/O runtime; test `docker_ws::tests::quit_cleanup_runs_outside_tokio`.
**M11 — Embedded Terminal & AI Config Inspector:** PTY drawer with OSC 7/133, AI Config Inspector with drift detection. (The agent launcher, Agent Change Review, Context Cart and Skeleton Mode were dropped on 2026-12-12: §7.)  
* **M11 Status (2026-12-13): parts 1–2 of 2 built; hand checks open** (1 terminal drawer, 2 AI Config Inspector). An agent launcher and Agent Change Review were built as a part 2 and removed by the user the same day (kept in `git stash` "M11 part 2 (agents + change review), removed 2026-12-12").
  * **Part 1 — terminal drawer — built.** `dusk_core::pty`: `portable-pty` opens the PTY and starts the shell (`terminal.shell`, else `$SHELL`, as a login shell; `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=DuskCommander`, `LANG` filled in when Finder gave none). Output is read on a thread of its own, scanned for OSC 7 / OSC 133 marks, then fed to `alacritty_terminal`'s screen model (scrollback `terminal.scrollback`). zsh integration (`terminal.shell_integration`): `ZDOTDIR` points at a `.zshenv` in `~/Library/Application Support/Dusk Commander/shell-integration/zsh/` (rewritten only when it differs) that restores your `ZDOTDIR`, sources your own `.zshenv`, and adds `precmd`/`preexec` hooks printing OSC 133 A/C/D and OSC 7. Other shells: idle = the shell owns the terminal's foreground process group, folder = `proc_pidinfo`, polled twice a second while shown.
  * **Drawer:** `Ctrl+\`` opens the drawer on its terminal (starting one in the active pane's folder) and focuses it; pressed in the terminal it closes the drawer and returns to the pane. `Ctrl+Shift+\`` (View → New Terminal, palette "Terminal: New Terminal Here", the drawer's `+`) adds a tab; tabs sit after Tasks and command runs (●: a program runs, ✓/✕: ended). The drawer's top edge drags (120 px up to the panes' 160 px minimum). `Cmd+W` closes the terminal tab; with a program running it asks first ("Close Anyway" / "Keep"). An ended shell offers "New Shell Here". The runner's "Open Terminal Here" opens a drawer terminal now.
  * **Following (`terminal.follow_pane`, on):** the paired pane (the last file pane with focus) follows the shell's `cd`; the shell follows the pane's folder only while it waits at a prompt with nothing typed (` cd -- '<path>'`, leading space for `HIST_IGNORE_SPACE`). Otherwise the header offers "Go to Pane Folder" (clears the typed line first; never while a program runs). Follow off: "Show in Pane". Remote, archive and view locations are not followed.
  * **Terminal itself:** cells drawn on a canvas (ASCII runs shaped together, other characters placed at their cell), 256 colors and truecolor, bold/italic/dim/underline/strikethrough/inverse, block / beam / underline cursor (outline when unfocused); colors from new theme tokens `ansi_*` and `terminal_selection` (background and text are the pane's). Keys map to xterm sequences (application cursor mode, modifiers on arrows/F-keys, Ctrl letters, Option as typed characters); `Tab` goes to the shell; `Cmd+C` / `Cmd+V` copy and paste (bracketed paste, with the end marker stripped from pasted text); mouse selection (double-click word, triple-click line); wheel scrolls the scrollback, or sends arrows to full-screen programs; `Shift+PageUp/PageDown`; OSC 52 copy only; View → Clear Terminal.
  * **Settings:** `terminal.shell`, `terminal.font_size`, `terminal.scrollback`, `terminal.follow_pane`, `terminal.shell_integration` (Settings → Terminal & Agents).
  * **Tests:** `dusk_core::pty` — the mark scanner across chunk boundaries and both terminators, quoting and paste, and a real zsh on a PTY (prompt mark, idle, `cd` reported by OSC 7 and by `proc_pidinfo`, command output on the screen, exit code, resize); `dusk_ui::terminal` — key-to-bytes mapping.
  * **Not built yet (part 1 gaps):** mouse reporting to programs (htop, vim mouse), IME composition (dead keys work through typed characters), bash/fish integration scripts (they're followed through the process fallback), font family choice, search in scrollback, links, `docker exec` tabs (M12's exec still copies the command), terminals restored after a restart.
  * **Part 2 — AI Config Inspector — built.** `dusk_ai::inspector` reads, on the I/O runtime and never writing: rule files (`AGENTS.md`, `CLAUDE.md`, `CLAUDE.local.md`, `.claude/CLAUDE.md`, `GEMINI.md`, `.cursorrules`, `.cursor/rules/**/*.md[c]`, `llms.txt`), Claude skills (`skills/*/SKILL.md`), slash commands (Claude, OpenCode, Gemini `.toml`, Codex prompts; nested folders give `/dir:name`), subagents, Claude hooks and a permissions/model summary from `settings.json` / `settings.local.json`, and MCP servers from `.mcp.json`, `~/.claude.json` (`mcpServers` only), `.cursor/mcp.json`, `.gemini/settings.json`, `opencode.json` and Codex `config.toml`; global scope is the same under the home folder (`~/.codex/AGENTS.md`, `~/.config/opencode/`). JSON with comments is accepted; unreadable files are listed as problems, not errors. Front matter `name` / `description` give the summary line.
  * **Secrets are never shown:** MCP `env` / `environment` / `headers` show key names only; URLs lose their query string; command arguments the secret scanner flags, values after `--token` / `--api-key` / `--password`-style flags or `Bearer`, and `KEY=value` with a secret-ish key show as `•••`.
  * **View:** a pane tab over the folder like the Git view (`Cmd+K I`, Git menu → AI Config Inspector, palette "AI: Config Inspector", or the `AI n` badge in the path bar, which counts the folder's markers from its listing). Groups: Rule file drift, Rules, Skills, Commands, Subagents, Hooks, MCP servers, Settings; each row shows name, summary, tool and scope ("Claude · global"). The row under the cursor shows in a Detail tab over the other pane (the file, or for drift the canonical file against the other side by side); `↩` opens it if closed, `⇧↩` goes to the file in its folder, `⌘R` (or `Cmd+K I` again) re-reads, `Esc` returns to the folder.
  * **Drift:** canonical is `AGENTS.md`, else `CLAUDE.md`; compared with `CLAUDE.md`, `GEMINI.md`, `.cursorrules` and a single `.cursor/rules` file. States: linked (a symlink to it), imports it (`@AGENTS.md`), same text, or differs (+added −removed lines). `L` on a drift row offers "Replace with Link" in a confirmation modal: the file goes to the Trash (through `WritableFs`) and a relative symlink takes its place. Not offered for `.mdc` rules (they need their header). Nothing else is ever written.
  * **Tests:** `inspects_project_and_global_config` (every source, masking, comments in JSON, TOML, drift counts), `drift_recognises_links_and_imports` (plus link-target and `.mdc` rules).
**M12 — Docker:** Connections, the lazydocker-style Docker view (`docker-ps://`: Stacks, Containers, Images, Volumes, activity columns, opening on the folder's compose stack) with Detail sub-tabs (logs, stats, inspect, layers), container and stack actions, exec tabs, compose runner, `DockerContainerFs`, read-only `DockerImageFs` and `DockerVolumeFs`.  
* **M12 Status (2026-12-13, built, gaps filled; hand checks open):**
  * **Backend — `crates/dusk_docker`.** `bollard` 0.22 with API-version negotiation (OrbStack tops out at 1.56). Engines: Docker CLI contexts (`~/.docker/contexts`, current context first) plus known sockets (OrbStack, Docker Desktop, Rancher Desktop, Colima profiles, Podman machine, `/var/run/docker.sock`), de-duplicated by socket; `ssh://` contexts tunnel through the system `ssh` with strict host-key checking. `docker.engine` in `config.toml` picks one; `Cmd+Shift+D` switches.
  * **`DockerContainerFs` — done.** GNU `find -printf` probe, BusyBox glob + `stat -c` fallback, NUL-separated; files through the Archive API one at a time (streamed tar → reader, one-entry tar upload on close); writes via `mkdir` / `ln -s` / `mv` (never replacing) / `rm -rf` (refuses `/`, no Trash) / `chmod` / `touch`. Stopped or shell-less containers list `docker diff` changes and still read known paths. Archives inside containers open.
  * **`DockerImageFs` — done.** `docker save` stream unpacked into the scratch cache (gzip / zstd layers decompressed), indexed and merged with whiteouts and opaque folders; a `complete` marker lets a reopen skip the export (a 46 MB image: 196 ms first, 29 ms from cache). LRU eviction under `archives.scratch_cache_mb`.
  * **`DockerVolumeFs` — done.** OrbStack volumes open as the local `~/OrbStack/docker/volumes/<name>` folder; elsewhere a helper container (an image already present — busybox, alpine or any `*-alpine`; never pulled), volume mounted `:ro`, no network, read-only root, auto-remove, labelled `ejci.app.duskcommander.helper=1` + `ejci.app.duskcommander.pid`; removed after 120 s idle, at quit, and when a later Dusk Commander finds one whose process is gone.
  * **Docker view — done.** `Cmd+K D` (File menu, palette) shows it in the active pane's tab over its folder (`Cmd+[` returns; file keys are off while it shows). It opens on the folder's Compose project (`name:`, `COMPOSE_PROJECT_NAME` from the environment or `.env`, else the folder name; nearest compose file up to 8 levels, stopping at `.git`) as a removable chip; "Docker: Show All Containers" opens unfiltered. Sections Stacks / Containers / Images / Volumes as tables with a header row (`←` `→`, `[` `]`, `1`–`4`; `Esc`, the ✕ or a second `Cmd+K D` closes the view), stacks expand to their services, live CPU / memory with sparklines for up to 40 running containers, volume sizes on first visit to Volumes, a 3 s refresh. Actions `s` `r` `p` `e` `F8`/`Cmd+Backspace` (stopped containers only, confirmation modal) `u` `d` `g` (stack folder) `x` (clear project) `Cmd+R`.
  * **Detail tab — done.** Follows the cursor in the other pane: container Logs (streamed, ANSI stripped, `f` follow, 20,000 lines) / Stats (CPU, memory, network graphs, disk, processes) / Inspect (environment values with secret-looking names masked); stack Logs (services interleaved, coloured per service) / Stats / Compose file; image Layers / Inspect; volume Inspect. `l` `t` `i` jump to a sub-tab, `.` `,` cycle.
  * **Tests:** unit tests (probe parsing both forms, tar/link/time helpers, whiteout merge, compose names and search, endpoint discovery, log lines and secret names, ANSI stripping), plus real-engine suites gated by `DUSKC_DOCKER_TEST=<engine>`: listing, details of a running container, nginx (GNU) / node-alpine (BusyBox) / a stopped shell-less container, the smallest local image, a throwaway volume both ways — all pass on OrbStack with nothing left behind.
  * **Gaps filled (2026-12-13):**
    * **Exec in the drawer:** `e` opens a drawer terminal tab with a shell in the container (bash if it has one, else sh) through a `bollard` TTY exec, not the `docker` CLI. `dusk_docker::exec::Shell` gives blocking byte streams plus resize (a single task applies the latest size, so sizes never land out of order) and hang-up; `dusk_core::pty::attach` runs the same terminal screen on such a remote program. The tab never follows or drives a pane (its folders aren't on this Mac). Real-engine test: the shell runs a command, sees a resize and reports `exit 3`.
    * **Logs:** a filter bar over container and stack logs (case-insensitive, "n of m lines"); `/` in the Docker view jumps into it and `Esc` / `↩` return; "times" (or `Shift+T`) shows or hides timestamps.
    * **Stack `Services` sub-tab** (service, state, status, ports, container) and an image **`Used by`** sub-tab (state, status, container). A refresh that only changes a status updates them without restarting log streams (`DockerItem::same_target`).
    * **Compose Up / Down from a file pane:** File → Docker → Compose Up / Down and the palette ("Docker: Compose Up/Down") act on the compose file under the cursor, else the folder's project; output streams into a drawer run (Stop cancels it). There is no right-click menu in the app yet, so no context-menu entry.
    * **Stopped / shell-less containers:** a banner over the listing says only changed files are shown and offers **Open Path…** (Go to Location from this folder; new palette and Go-menu command "Open Path in This Location…"). `FileSystem::listing_note` carries it.
    * **`danger = true` for engines:** `[docker.contexts.<name>]` (Settings → Docker, "Danger engines"): a red pane header in that engine's files, a red DANGER chip in the Docker view, and removing a container or deleting files there asks for the engine name to be typed.
    * **Restore after restart:** the session notes a view over each tab (`docker:<engine>[:project]`, `git:changes` / `git:history`, `ai`); at launch the visible tab of each pane reopens it. (Still a tab mode over the folder, not a `docker-ps://` `ViewProvider` location.)
    * **Probe matrix:** Debian (`python:3.12.7-slim`) added to the real-engine suite next to GNU nginx, BusyBox (node alpine) and shell-less cloudflared; all pass on OrbStack with nothing left behind. Ubuntu wasn't present locally (nothing is pulled).
**M13 — Project & Package Awareness:** `ProjectProvider` with npm/pnpm/yarn/bun, cargo and Homebrew; project badge; Scripts view; lockfile diff summaries; Dependency view; Homebrew view; build-folder & macOS developer cache cleanup; Local Ports & Dev Servers (`ports://`).
* **M13 Status (2026-12-13, all four parts built; hand checks open):**
  * **Part 1 — providers, project badge, Scripts view (built):**
    * **`dusk_projects`** (new crate, reads files only): the `ProjectProvider` trait with `Node` (npm / pnpm / yarn / bun: `packageManager`, else the nearest lockfile, also above a workspace member), `Cargo` (aliases from `.cargo/config.toml`, the project's then `~/.cargo`) and `Brew` (a `Brewfile`). Detection walks up to the nearest folder with a manifest or a task file and stops at the home folder (a stray `~/package.json` isn't every folder's project). Toolchain pins, nearest first: `.nvmrc`, `.node-version`, `.python-version`, `mise.toml` (and `.mise.toml`, `.config/mise.toml`, `mise/config.toml`), `.tool-versions`, `rust-toolchain(.toml)`, then `~/.config/mise/config.toml`, `~/.tool-versions` and rustup's default. Takes 1–2 ms on real projects.
    * **Project badge** in the path bar next to the Git and AI badges, e.g. `pnpm 9.12 · node 22.11 (mise)`, `cargo · rust stable (rustup)`, `make`; read after each listing on the I/O runtime and kept while moving inside the same project. A click opens the Scripts view. `[projects] badge` (Settings → Projects, with locked rows for the execution policy).
    * **Scripts view** (`Cmd+K P`, Go → Project Scripts, palette "Project: Scripts", the badge): tasks grouped by source — `package.json` scripts (file order), cargo aliases, `Makefile` targets (no patterns, special targets or variables), `justfile` recipes (no settings, aliases or `_private`), `Taskfile` tasks, `mise` tasks. Each row shows the first line of the definition and the exact command; the Detail tab over the other pane shows the defining file at its line. `Enter` (or a double click) runs it in the drawer's command runner (`Cmd+.` stops it), `Cmd+Enter` in a terminal tab, `Shift+Enter` shows the file in its folder, `Cmd+R` re-reads. Like the Git and AI views it is a tab mode over the folder (`scripts` in the session), not a `scripts://` location.
    * **Execution:** a task runs only when picked, through the user's login shell as `$SHELL -l -c 'exec "$@"' duskc <argv…>` so Homebrew, rustup and version-managed tools are on `PATH`; the argv is passed as arguments, never spliced into a command string. Nothing runs on navigation.
    * Tests: pnpm with mise pin and file-order scripts, yarn lockfile and `.nvmrc` above a workspace member, cargo with toolchain file, aliases and Makefile parsing, justfile / Taskfile / mise parsing, the home-folder stop, and the login-shell argv.
  * **Part 2 — readable lockfile diffs (built):** `dusk_projects::lockfile` reads `package-lock.json` (v1–v3), `pnpm-lock.yaml` (v5/v6/v9), `yarn.lock` (classic and Berry), `bun.lock`, `Cargo.lock` and `Brewfile.lock.json` into package → versions, and compares two of them (added / removed / changed, `react 18.2.0 → 18.3.1`). In the Git working-tree diff the Detail tab shows the package summary with a "Raw diff" toggle (lockfiles are read up to 32 MB; the raw side still uses the 4 MB text limit); in a commit each lockfile shows its summary with a "Show raw diff" row. Fixture tests per format check the summary against the raw change; on this repo `Cargo.lock` from 4323486 → now gives "13 added · 3 changed", matching an independent count.
  * **Part 3 — Dependency and Homebrew views (built):**
    * **Dependency view** (`Cmd+K E`, Go → Dependencies, palette "Project: Dependencies"): direct dependencies per table (npm/pnpm/yarn/bun `dependencies` / dev / peer / optional; cargo `[dependencies]` / dev / build and target tables, `workspace = true` resolved; Brewfile `brew` / `cask` / `tap`) with declared range, locked version (npm's top-level entry, else every pinned version) and installed version (`node_modules` up to the workspace root, `~/.cargo/registry/src`, the Cellar/Caskroom). Flags: not installed, out of sync, not locked; `workspace:`/`file:`/path deps are "local". The Detail tab shows description, license, homepage, size on disk and the README. `O` checks npm / crates.io for newer versions through `/usr/bin/curl` (argv, 8 s timeout) — the only network request, opt-in per project and remembered for the session.
    * **Homebrew view** (`Cmd+K B`): formulae (on request, then dependencies) and casks from each keg's `INSTALL_RECEIPT.json`, the Caskroom receipts and Homebrew's cached package index (`~/Library/Caches/Homebrew/api`: `internal/packages.*.jws.json`, else `formula.jws.json` / `cask.jws.json`) — `brew` is never run, so "outdated" is as of the user's last `brew update` (self-updating casks don't count). Sizes are measured after the list shows. The Detail tab shows versions, why it's installed, description, license, tap, install date, size, dependencies, "used by" and caveats. `Enter` opens the keg in the pane. *Deviation from the text above:* data comes from the files `brew info --json` itself reads, not from running it (Package Manager Rule).
    * **Package changes** (`U` update/upgrade, `Shift+U` all, `I` install, `Cmd+Backspace` remove/uninstall): a new terminal tab in the project folder (Homebrew: home) with the command typed at the prompt, shell-quoted, without Return (`TerminalView::with_input`, typed at the first OSC 133 prompt or after 2 s). Commands per manager in `dusk_projects::deps::change_command`.
  * **Part 4 — cleanup and ports (built):**
    * **Build-Folder Cleanup** (`Cmd+K X`): `node_modules`, `target`, `.venv`, `DerivedData`, `.next`, `dist`, `.turbo`, `.gradle`, `.nuxt`, `.parcel-cache` under the folder — ambiguous names only next to the manifest that makes them build output (`target` with `Cargo.toml`/`pom.xml`, `dist` with `package.json`, …); not descending into them or other hidden folders. `C` adds the macOS developer caches (Xcode DerivedData and iOS DeviceSupport, CoreSimulator caches, Homebrew downloads, `~/.cargo/registry/cache`, pnpm store). Folders show at once, sizes follow; largest first, with project and last change. `Space` marks, `Cmd+A` marks all, `Cmd+Backspace` asks, then moves them to the Trash through the transfer queue (undoable).
    * **Local Ports** (`Cmd+K L`): listening TCP and bound UDP ports from `lsof` (argv, in `dusk_core::ports`), with address, process, pid, user and working folder; ports a container engine forwards show the container (via `bollard`). The Detail tab shows the command line, the parent chain and every open socket. `Enter` opens the process's folder; `K` asks, then sends `SIGTERM`; if it's still running 3 s later, `K` again offers `SIGKILL` (confirmed again). Pid 1 and Dusk Commander itself are refused.
    * The four views share one list (`tool_view.rs`) and are tab modes over the folder like the Scripts view (`deps`, `brew`, `cleanup`, `ports` in the session), not `deps://` / `brew://` / `ports://` locations.
* **Exit:** Git status on a 100k-file repository never blocks scrolling; a test suite verifies that no Dusk Commander action changes any file under `.git/` (index, refs, objects, config); `docker://` listing never calls `download_from_container` on a directory and works on the alpine/debian/ubuntu test matrix; navigating into a project never runs a package-manager command, and no package-changing command runs without the user pressing Return in the terminal; lockfile summaries match the raw diff on a fixture set for every supported lockfile format.

### Phase 4: Ecosystem
* Additional VFS backends (`s3://`, `smb://`), RAR reading.

### Phase 5: Polish & Distribution
* Polished distribution: notarized `.dmg`, Homebrew cask, Sparkle auto-update.
* Accessibility audit (VoiceOver, as GPUI support allows), IME refinement, performance profiling on Intel and low-end Apple Silicon.

---

## 6. Open Questions
* **GPUI source:** Zed's `gpui` vs. `gpui-ce` — decide in M1 based on API stability and macOS feature support (drag-out, accessibility); pin the revision.
* **Minimum macOS version:** decide in M1 (newer minimum = fewer API fallbacks).
* **Docker over SSH:** confirm `bollard`'s SSH transport and whether it can share the system `ssh` configuration (before M12).
* **macOS F-key defaults:** whether `default-macos` should make F-keys primary or secondary to the Finder-style bindings — decide from M2 usage.

---

## 7. Possible Future Improvements (not scheduled)
Ideas deliberately left out of the roadmap. Dusk Commander's users are expected to change repositories with their editor or a dedicated Git client; these would only be reconsidered if that assumption proves wrong.

* **Context packing extras (dropped from M11 on 2026-12-12):**
  * **Skeleton Mode for Copy as LLM Context:** `tree-sitter` extraction of type definitions, signatures, and docstrings when full files exceed the budget.
  * **Context Cart (`ai-cart://`, `Cmd+K +` add, `Cmd+K E` open):** Persistent cross-folder staging basket that accumulates files or folders from any pane (`local://`, `search://`, `git-status://`, `git-tree://`, `sftp://`), displays a live cumulative token bar, lets users toggle full vs. `tree-sitter` skeleton per entry, and packs the whole bundle with one key.
* **Agents (removed from M11 on 2026-12-12; code in `git stash`):**
  * **Launch Agent Here (`Cmd+K A`):** Launches a configured CLI agent (`claude`, `codex`, `gemini`, `opencode`) in the active folder. Each agent is an argv template in `config.toml`, so how selected paths or packed context are passed is per-agent configuration, not hardcoded.
  * **Agent Change Review (`Cmd+K B` baseline, `Cmd+K R` review):** Launching an agent (or `Cmd+K B`) records a baseline in Dusk Commander's own cache (`~/Library/Caches/Dusk Commander/baselines/`): the current `HEAD` commit id plus copies of every file that is modified or untracked (non-ignored) at that moment. Nothing is written into the repository. Diffs compare each file against its cached copy, or against its `HEAD` version (read via `gix`) if it was clean at baseline time. `Cmd+K R` opens a review view of every file changed since the baseline, with diffs in a Detail tab — usable while an interactive agent session is still running. Changes outside the repository are not tracked.
* **Git write actions:** stage/unstage, discard changes, commit, push, pull, fetch, switch branch. If ever added, they should run the `git` CLI (not a library) so hooks, commit signing, credential helpers and `includeIf` config behave exactly as in the terminal, with destructive ones confirmed.
* **Worktree manager:** a `Git: New Agent Worktree` action (`git worktree add` for a sibling directory, opened in the opposite pane) for running agents in parallel.
* **Fetch on open:** optional background `git fetch` so ahead/behind counts are current.
* **More package ecosystems:** uv/pip, Go modules, Swift Package Manager, Ruby/Bundler, Composer, via the `ProjectProvider` trait.
* **Registry browsing:** mount a published package version as a read-only folder (e.g. `npm://react@18.3.1/`) to inspect what it ships.
* **Vulnerability reports:** opt-in `npm audit` / OSV lookups shown in the Dependency view.
* **macOS `launchd` & Brew Services (`launchd://`):** list LaunchAgents and Homebrew services with decoded `.plist` + log tail in the Detail tab, pre-filling `launchctl` / `brew services` in the terminal drawer.
* **SQLite & Parquet viewer:** read-only table/schema browser on `.sqlite`, `.db`, and `.parquet` files with row previews in the Detail tab.
* **`.pkg` & `.dmg` archive mounts:** extend `ArchiveFs` to mount macOS `.pkg` installers (xar + cpio) and `.dmg` images read-only to inspect payloads and scripts before running.
* **APFS local snapshot browser (`apfs-snapshot://`):** mount read-only Time Machine / APFS local snapshots for file recovery outside Git repos.
* **Duplicate finder (`dupes://`) & broken-symlink auditor (`links://`):** 3-stage duplicate scan (size → partial hash → `blake3`) and dangling-symlink scan streaming into views where `F8` safely trashes selections.
* **Virtualized hex & checksum Detail viewer:** inspect multi-GB binaries via `FileSystem::read_range` and verify `BLAKE3` / `SHA-256` against the clipboard.
* **Named Workspaces:** save and switch between named dual-pane tab layouts (e.g. `backend-dev` with `local://`, `docker-ps://`, and `sftp://`).
* **Kubernetes pod browser (`k8s://`):** mirror `docker-ps://` and `docker://` for `kubeconfig` contexts, reusing `danger = true` production guards.
