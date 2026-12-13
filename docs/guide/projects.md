# Projects and packages

Dusk Commander recognizes the project a folder belongs to and shows what it defines: its tasks, its dependencies, the toolchain versions it pins. It also lists what Homebrew installed, finds build folders worth deleting, and shows which processes listen on a port. This page covers those views and the rules that decide what Dusk Commander runs for you and what it leaves to you.

## What runs, and what never does

Every view on this page reads files. Opening a folder, moving the cursor or opening a view never runs a package manager or any of the project's commands. The rules:

- **A task you pick runs.** In the Scripts view, a task runs when you press `↩` or `⌘↩` on it, or double-click it. Nothing else starts one.
- **Package changes are typed, not run.** Install, update, upgrade, remove and uninstall open a new terminal tab in the drawer with the exact command typed at the prompt. Nothing happens until you read it and press Return yourself. You can edit the line first or press `⌃C` to drop it.
- **Manifests and lockfiles are never edited.** `package.json`, `Cargo.toml`, `Brewfile` and every lockfile are only read.
- **Homebrew is never run.** The Homebrew view reads Homebrew's own files on disk. `brew` itself is never started.
- **The network is used only when you ask.** The Dependencies view looks up newer versions on npm or crates.io only after you press `O`.
- **Deleting and stopping ask first.** Build folders go to the Trash only after a confirmation, and a process is stopped only after a confirmation.

The Settings window lists these as locked rows under Projects. See [Safety and privacy](safety-and-privacy.md) for the app's other guarantees.

## See a folder's project

When a folder is part of a project, the path bar shows a project badge next to the Git badge, for example `pnpm 9.12 · node 22.11 (mise)` or `cargo · rust 1.83 (rust-toolchain.toml)`. Click it to open the [Scripts view](#run-a-projects-tasks).

Dusk Commander looks for a project in the folder and then in each folder above it. The first folder that holds one of these files is the project:

- `package.json` (npm, pnpm, yarn or bun)
- `Cargo.toml`
- `Brewfile`
- a task file: `Makefile`, `justfile`, `Taskfile.yml` or a `mise.toml` with tasks

The search stops at your home folder, so a stray `~/package.json` doesn't turn every folder into a project. The badge stays while you move into the project's subfolders. It appears only in folders on this Mac.

### What the badge says

- **The package manager.** For a `package.json`, the manager comes from its `packageManager` field, with the pinned version. Without that field, it comes from the nearest lockfile (`pnpm-lock.yaml`, `bun.lock`, `yarn.lock`, `package-lock.json`); a workspace member finds the lockfile at the workspace root. With neither, the badge says `npm`.
- **Task runners**, when the folder has no manifest: `make`, `just`, `task`, `mise`.
- **Pinned toolchains**, with the file that pins them in parentheses. Dusk Commander reads `.nvmrc`, `.node-version`, `.tool-versions` (shown as `asdf`), `mise.toml`, `rust-toolchain.toml` and `rust-toolchain`, from the project folder and the folders above it. The nearest file wins. Then it reads your global mise configuration, `~/.tool-versions` and rustup's default toolchain. Node versions show for JavaScript projects and Rust versions for Cargo projects.

These are the versions the project asks for, read from files. Dusk Commander doesn't run `node` or `rustc` to see what is installed.

To hide the badge, turn off **Show project badge** (`projects.badge`) in Settings → Projects. See [Settings](../reference/settings.md#projects).

## Run a project's tasks

Press `⌘K P` (or "Project: Scripts" in the Command Palette, or click the project badge) to open the Scripts view in the active pane. It lists every task the project defines, grouped by where it comes from:

- **package.json scripts**, in the order they appear in the file
- **cargo aliases**, from `.cargo/config.toml` in the project, the folders above it and your home folder
- **Makefile** targets (pattern rules, variables and special targets are left out)
- **justfile** recipes (private recipes starting with `_` are left out)
- **Taskfile** tasks
- **mise tasks**

![The Scripts view of a pnpm project, with the definition of the selected script in the other pane](../../ui-snapshots/baselines/projects--scripts.png)

Each row shows the task's name, the first line of what it does, and the command that runs it, such as `pnpm run dev` or `make build`. As you move the cursor, the task's definition opens in a Detail tab over the other pane, scrolled to its line. If you close the Detail tab, it stays closed while you move; press `Space` to show it again.

| Key | What it does |
|---|---|
| `↩` | Run the task in the drawer |
| `⌘↩` | Run the task in a terminal tab |
| `Space` | Show the task's definition in the Detail tab |
| `⇧↩` | Close the view and select the task's file in this pane |
| `⌘R` | Read the project's files again |
| `⎋` | Close the view and go back to the folder |

Double-clicking a task runs it in the drawer.

### Where a task runs

A task runs in the project's folder, through your login shell, so tools installed by Homebrew, rustup, nvm or mise are found the same way as in Terminal. If you set a shell in **Shell** (`terminal.shell`), that shell is used. The task's command is passed to the shell as separate arguments, never pasted into a command line.

- **In the drawer** (`↩`). Output streams into a tab of the [command runner](terminal.md#follow-a-commands-output). The command can't read from the keyboard there. Use this for builds, tests and other tasks that only print.
- **In a terminal tab** (`⌘↩`). The task runs in a real terminal in the drawer, so it can ask questions, draw a full-screen interface or wait for input. Use this for dev servers you want to interact with, watch modes and anything interactive. See [The embedded terminal](terminal.md#use-the-embedded-terminal).

### Stop a task

Press `⌘.` to stop the task shown in the drawer, or the most recent one still running. Dusk Commander asks the task and everything it started to quit, and forces them to quit three seconds later if they haven't. A task in a terminal tab stops with `⌃C`, as in any terminal, or when you close its tab.

## Check a project's dependencies

Press `⌘K E` ("Project: Dependencies") to list the project's direct dependencies. For a Cargo workspace, the dependencies are those of the crate you are in; versions shared through `workspace = true` are read from the workspace root.

![The Dependencies view of a pnpm project: one package out of sync, two not installed](../../ui-snapshots/baselines/projects--dependencies.png)

Rows are grouped by manager and kind: dependencies, dev dependencies, build dependencies, peer and optional dependencies, and for a `Brewfile` its formulae, casks and taps.

| Column | What it shows |
|---|---|
| Package | The package's name |
| Declared | The version range or source as the manifest writes it, such as `^18.2.0` or a local path |
| Locked | The version the lockfile pins |
| Installed | The version actually on disk: in `node_modules`, in Cargo's downloaded sources, or in Homebrew's Cellar |

The last column flags what doesn't line up. The header counts the problems ("3 to look at").

| Flag | Meaning |
|---|---|
| `! not installed` | Declared, but not on disk. The project needs an install. |
| `! out of sync` | Installed, but not the version the lockfile pins. |
| `! not locked` | Not in the lockfile, or there is no lockfile. |
| `local` | A path or workspace dependency. |
| `newer 18.3.1` | A newer version is published (only after a registry check). |

### Look at one package

The Detail tab over the other pane shows the package under the cursor: its declared, locked and installed versions, its state, the manifest and line that declare it, and for an installed package its description, license, homepage, size on disk, folder and README.

Press `↩` to open the installed package's folder in the pane.

### Check for newer versions

Press `O` to ask the npm registry or crates.io for each package's newest version. This is the only network access in these views, and it happens only when you press `O`. Packages with a newer version get a `newer` flag. Local packages and `Brewfile` entries aren't checked.

After you press `O` in a project, reopening the Dependencies view for that project checks again automatically until you quit Dusk Commander.

### Change a package

These keys open a terminal tab in the project's folder with the command typed at the prompt. Read it, then press Return to run it.

| Key | Command typed (pnpm, for example) |
|---|---|
| `U` | Update the package under the cursor: `pnpm update react` |
| `⇧U` | Update everything: `pnpm update` |
| `I` | Install what the lockfile lists: `pnpm install` |
| `⌘⌫` | Remove the package under the cursor: `pnpm remove react` |

The commands match the project's manager. npm uses `npm update`, `npm install` and `npm uninstall`; yarn uses `yarn up`, `yarn install` and `yarn remove`; bun uses `bun update`, `bun install` and `bun remove`. Cargo uses `cargo update -p <name>` (or `cargo update` for all), `cargo fetch` and `cargo remove <name>`. Updating
everything with yarn types `yarn up '*'`. A `Brewfile` uses `brew upgrade`, `brew bundle install` and `brew uninstall`.

## See what Homebrew installed

Press `⌘K B` ("Homebrew: Installed Packages") to list every formula and cask Homebrew installed on this Mac. The view opens from any folder.

Rows are grouped into formulae you installed on request, formulae installed only as dependencies, and casks.

| Column | What it shows |
|---|---|
| Name | The formula or cask |
| Installed | The installed versions |
| Size | Space on disk, including a cask's app (measured after the list appears) |
| Used by | How many installed formulae depend on it |
| Status | `outdated → 1.2.3` when Homebrew knows a newer version |

The data comes from Homebrew's install receipts in the Cellar and Caskroom and from the package index Homebrew keeps in `~/Library/Caches/Homebrew`. "Outdated" is therefore as fresh as your last `brew update`. Casks that update themselves are never counted as outdated.

The Detail tab shows the package's description, homepage, license, tap, install date, size and folder, a cask's apps, what it depends on, what uses it, and its caveats.

| Key | What it does |
|---|---|
| `↩` | Open the package's folder in the Cellar or Caskroom |
| `U` | Type `brew upgrade <name>` in a terminal tab (with `--cask` for a cask) |
| `⇧U` | Type `brew upgrade` in a terminal tab |
| `⌘⌫` | Type `brew uninstall <name>` in a terminal tab (with `--cask` for a cask) |

These terminal tabs open in your home folder.

## Free space taken by build folders

Press `⌘K X` ("Project: Build-Folder Cleanup") to search the current folder and everything under it for build output and downloaded dependencies. Open it on a folder that holds many projects to see where the space went.

![Build-Folder Cleanup listing three build folders by size](../../ui-snapshots/baselines/cleanup--view.png)

It finds `node_modules`, `target`, `.venv`, `DerivedData`, `.next`, `dist`, `.turbo`, `.gradle`, `.nuxt` and `.parcel-cache`. Names that other folders could also have count only next to the file that makes them build output: `target` next to a `Cargo.toml` or `pom.xml`, `dist` and `.next` next to a `package.json`, `.venv` next to a Python project, `.gradle` next to a Gradle build. The search doesn't look inside the folders it finds, inside `.git`, or inside other hidden folders.

Folders appear as they are found. Their sizes follow, and the list is then sorted largest first.

| Column | What it shows |
|---|---|
| Folder | The folder, relative to where you opened the view |
| Project | The project folder it belongs to |
| Last changed | When the folder itself last changed |
| Size | Space on disk |

The header shows the total, or how much of it you marked.

### Move folders to the Trash

1. Press `Space` to mark a folder (the cursor moves to the next one), or `⌘A` to mark all.
2. Press `⌘⌫`. With nothing marked, the folder under the cursor is used.
3. Confirm. The dialog names the folders and their total size.

The folders go to the Trash through the transfer queue, like any other move to the Trash. Press `⌘Z` to put them back, or take them out of the Trash in Finder. Until a build or an install makes them again, the project may not build or run.

This is a file operation. No package manager or build tool is run.

### Developer caches

Press `C` to add the macOS developer caches that exist on this Mac:

- Xcode build data (`~/Library/Developer/Xcode/DerivedData`)
- Xcode device support (`~/Library/Developer/Xcode/iOS DeviceSupport`)
- Simulator caches (`~/Library/Developer/CoreSimulator/Caches`)
- Homebrew downloads (`~/Library/Caches/Homebrew`)
- Cargo downloads (`~/.cargo/registry/cache`)
- the pnpm store (`~/.pnpm-store` or `~/Library/pnpm/store`)

They appear in their own group and are trashed the same way. The tools that use them fill them again when needed. Press `C` again to hide them.

## See what listens on a port

Press `⌘K L` ("Local Ports and Dev Servers") to list the TCP and UDP ports processes on this Mac are listening on. The view opens from any folder.

| Column | What it shows |
|---|---|
| Port | The port number, with `/udp` for UDP |
| Address | The address it listens on: `127.0.0.1` or `[::1]` for this Mac only, `*` for every network interface |
| Process | The process name and its process ID |
| Folder or container | The process's working folder, or `container <name>` for a port that Docker Desktop, OrbStack, Colima or Podman forwards to a container |

A port open on every interface is flagged `all interfaces`: other computers on your network can reach it.

Only your own processes show their ports, as in Activity Monitor. The list comes from `lsof` and `ps`.

The Detail tab shows the process's user and folder, its full command line, the chain of processes that started it, and every socket it has open.

### Go to a dev server's folder

Press `↩` to close the view and open the process's working folder in the pane.

### Stop a process

1. Press `K`. Dusk Commander asks before it does anything.
2. Click **Stop Process**. The process is asked to quit (`SIGTERM`), so it can save and clean up.

If it is still running a few seconds later, a message says so. Press `K` again to be offered **Force Quit**, which ends it with `SIGKILL` and gives it no chance to clean up. Dusk Commander never stops `launchd` or itself.

## Read lockfile changes

When a Git diff in a Detail tab shows a lockfile, Dusk Commander summarizes the packages that changed instead of showing hundreds of changed lines:

```
~ react 18.2.0 → 18.3.1
+ scheduler 0.23.2
− left-pad 1.3.0
```

`~` marks a changed version, `+` an added package and `−` a removed one. The header counts them, for example "lockfile: 1 added · 1 removed · 1 changed".

This works for `package-lock.json`, `npm-shrinkwrap.json`, `pnpm-lock.yaml`, `yarn.lock` (classic and Berry), `bun.lock`, `Cargo.lock` and `Brewfile.lock.json`. A lockfile that can't be read shows its raw diff as usual.

To see the lines themselves, click **Raw diff** in a working-tree change (**Package summary** switches back), or **Show raw diff** under the lockfile in a commit. See [Git](git.md) for the Changes and History views.

## Shortcuts

All views on this page close with `⎋` and read everything again with `⌘R`. Arrows, `⇞`, `⇟`, `↖` and `↘` move the cursor; clicking a row shows it in the Detail tab and double-clicking it does what `↩` does. The full list is in [Keyboard shortcuts](../reference/keyboard-shortcuts.md#scripts-view).
