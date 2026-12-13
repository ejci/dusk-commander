# Getting started

This page covers installing Dusk Commander, the welcome steps you see the first time it opens, the parts of the
window, the Command Palette, and a short first session.

Dusk Commander is a two-pane file manager for macOS, made to be driven from the keyboard. Each pane shows a folder,
and most work moves items from the active pane to the other one. A pane can also show the inside of an archive, a
folder on an SSH server, the files of a Docker container, or a Git commit's tree, and the same keys work in all of
them. Dusk Commander reads Git, Docker and project files to show their state. It leaves changes to your Git app,
your terminal and your package manager.

## Install

Download Dusk Commander from the [GitHub Releases page](https://github.com/ejci/dusk-commander/releases), or install
it with Homebrew:

```sh
brew install --cask ejci/tap/dusk-commander
```

Then drag Dusk Commander to the Applications folder.

<!-- install details: filled in with the first release -->

## First launch

The first time Dusk Commander opens (when `~/.config/duskc/config.toml` doesn't exist yet), a welcome sheet with
three steps covers the window. Click **Continue** or press `↩` to go to the next step. Click **Skip** or press `⎋`
to keep a step's default and move on. **Skip Setup** in the top corner closes the sheet with the defaults.

When you finish, Dusk Commander creates `config.toml` with your answers. You can change each of them later in
Settings (`⌘,`). To see the sheet again, choose **Help → Welcome to Dusk Commander**.

### Full Disk Access

macOS hides some folders from apps that don't have Full Disk Access: Mail, Messages, Safari, other apps' data and
parts of `~/Library`. Without it, those folders show a notice in the pane, and everything else works as usual.

Click **Open Privacy Settings** to go to the Full Disk Access list in System Settings and switch Dusk Commander on.
When you come back, Dusk Commander checks again and reloads any pane that couldn't read its folder. The step shows
"Dusk Commander has Full Disk Access" once it's granted.

Dusk Commander reads only what you open. It doesn't index in the background and sends nothing anywhere. Skipping
this step is fine: a protected folder shows the same **Open Privacy Settings** button when you open it.

### Keyboard profile

Pick the set of shortcuts you're used to. The choice is saved as **Keyboard profile** (`keymap.profile`).

| Profile | `keymap.profile` | Feels like |
|---|---|---|
| macOS | `default-macos` | Finder: `⌘C` and `⌘V`, `⌘⌫` to Trash, `↩` to open. Typing filters the folder. |
| Commander | `commander-fn` | Classic two-pane managers: `F3` preview, `F5` copy, `F6` move, `F7` new folder, `F8` delete. Typing filters the folder. |
| Vim | `vim-modal` | `j` and `k` to move, `h` and `l` to go out and in, `gg`, `G`, `yy`, `p`, `dd`. `/` filters. |

The Commander and Vim profiles add their keys on top of the macOS profile, so `⌘C`, `F5` and the rest still work.
This guide gives the macOS profile's shortcuts. [Keyboard shortcuts](../reference/keyboard-shortcuts.md) lists all
three profiles, and [Customizing](customizing.md#shortcuts) explains how to change single shortcuts.

### Start folders and the `duskc` command

The last step sets the folders the left and right panes open in. Type a path (`~` is your home folder) or click
**Choose…**. They're saved as **Left pane starts at** (`general.start_left`) and **Right pane starts at**
(`general.start_right`). After the first session, Dusk Commander reopens your last tabs instead, so these folders
matter only when there is no session to restore.

**Install the duskc Command** adds `duskc` to `/usr/local/bin` as a link to the app, so you can open folders from a
terminal with `duskc .` or `duskc ~/a ~/b`. macOS asks for an administrator password. If you skip it or the install
fails, choose **Dusk Commander → Install Command Line Tool…** later. [Open from the
terminal](navigation.md#open-from-the-terminal) describes the command.

Docker, SSH, Git and AI tools aren't part of the welcome steps. Dusk Commander detects them the first time you use
them.

## The window at a glance

![The main window with two panes](../../ui-snapshots/baselines/panes--start.png)

### Title bar

The title bar shows the location of the active pane. Click it to copy the path. Double-click it to open Go to
Location with the path filled in, ready to edit.

### Two panes

The window always has exactly two panes, side by side. The active pane has a colored line along its top edge and a
solid highlight on its cursor row; the other pane's cursor row is gray. File operations act on the active pane and
send items to the other one. There is no third column and no separate mode: previews and other details open in the
other pane, as a Detail tab.

If a configuration file has an error, a yellow banner appears above the panes with the file and line, and Dusk
Commander keeps the last valid settings until you fix it.

### Tabs

Each pane has its own row of tabs at the top. A tab shows one location and keeps its own back and forward history.
The tab title is the folder's name, or the name of a view (Git, Docker, Scripts) when one is open in that tab.

### Path bar and badges

Below the tabs, the path bar shows the folders leading to the current one, starting at Macintosh HD, an archive, a
server or a container. Click any of them to go there.

Badges appear in the path bar when they apply:

- On an SSH server, the host name comes first, with a dot for the connection state (green when connected). A host
  you marked as dangerous shows **DANGER** on a red badge. Click the badge to disconnect.
- In a project folder, a badge on the right shows the package manager and pinned toolchain versions, such as
  `pnpm 9.12 · node 22.11`. Click it to open the project's scripts.
- In a folder with AI tool settings (`AGENTS.md`, `.claude/`, `.mcp.json` and the like), an `AI` badge counts them.
  Click it to open the AI Config Inspector.
- In a Git repository, a badge shows the branch, `↑` and `↓` for commits ahead of and behind its upstream, and `*`
  when there are changes.

The pages on [Git](git.md), [Projects](projects.md), [AI](ai.md) and [Remote locations and
archives](remote-and-archives.md) explain each one.

### Status line

At the bottom of each pane, the status line counts the items in the folder. With a selection it shows how many
items are selected, their size, and an estimate of their size in LLM tokens. It also says when a folder is still
loading and when hidden files are shown.

### Key bar

Along the bottom of the window, the key bar lists common commands with their shortcut in your keyboard profile:
Other pane, Open, Select, Preview, Copy, Move, New folder, Trash and Commands. Click a button to run its command.

### Task pill

While copies, moves or other long tasks run, a pill at the right end of the key bar shows how many are running and
how far along they are, for example `2 tasks · 40%`. After errors it shows their number. Click it to open the drawer
on its Tasks list.

### Drawer

The drawer opens below the panes, across the whole window. Press `` ⌃` `` to show or hide it with a terminal, or
click the task pill to show the Tasks list. Its tabs hold the Tasks list (running and finished transfers, with
pause, resume and cancel, and recent errors), the output of commands you run, and terminals. Drag its top edge to change its height. See
[Terminal](terminal.md) for the terminal tabs.

## The Command Palette

![The Command Palette](../../ui-snapshots/baselines/overlays--palette.png)

The Command Palette lists the commands of every part of the app. Press `⇧⌘P`, or click **Commands** in the key bar, then
type part of a command's name. Matching is fuzzy, so "hid" finds "View: Show/Hide Hidden Files". Use `↑` and `↓` to
pick a command, `↩` to run it, and `⎋` to close the palette.

Commands are named by area, such as "File: Copy to Other Pane" or "Go: Back", and each shows its shortcut on the
right. The command runs where you were before you opened the palette, so a file command acts on the active pane.

The palette also lists:

- "Run: …" for each custom command in `config.toml` ([Customizing](customizing.md)).
- "Connect: …" for each host in `~/.ssh/config` ([Remote locations and archives](remote-and-archives.md)).
- "Docker: Use …" for each Docker engine found on this Mac ([Docker](docker.md)).

Every palette command is also in the menu bar. [Commands](../reference/commands.md) lists them all.

## A first session

This walk-through uses the macOS profile and two folders of your own. Nothing in it is permanent: the last step
undoes the copy.

1. Press `⇥` until the left pane is active. Move to a folder with `↓` and press `↩` to open it. Press `⌫` to go
   back up; the cursor lands on the folder you came from.
2. Press `⇥` to make the right pane active and open the folder you want to copy into. Press `⇥` again to return to
   the left pane.
3. Select two files: put the cursor on the first and press `Space`, which selects it and moves down. Press `Space`
   on the second one too. The status line shows "2 of … selected" with their size.
4. Press `F5` to copy the selection to the folder in the right pane. A dialog names the items and the destination.
   Press `↩` to copy.

   ![The Copy dialog](../../ui-snapshots/baselines/dialogs--copy.png)

5. Move the cursor to a text file and press `⇧⌘V`. Its preview opens in the right pane, over the folder. Move the
   cursor and the preview follows. Press `⎋` to close it; the right pane shows its folder again.
6. Press `⌘Z`. Undo moves the two copies to the Trash, and a short message confirms it. Undo
   covers renames, moves, copies, new folders and the Trash on this Mac's disks.

## Next steps

- [Navigation](navigation.md): panes, tabs, selection, Quick Select, Jump, Go to Location, and the `duskc` command.
- [Files](files.md): copy, move, rename, Trash, undo, and folder sizes.
- [Preview, compare and search](preview-compare-search.md): the Detail tab, comparing files and folders, and
  searching inside files.
- [Remote locations and archives](remote-and-archives.md): SSH servers and archives.
- [Git](git.md), [Docker](docker.md), [Projects](projects.md), [AI](ai.md) and [Terminal](terminal.md).
- [Customizing](customizing.md): settings, shortcuts and themes.
- [Safety and privacy](safety-and-privacy.md): what always asks first, and what never happens.
- [Troubleshooting](troubleshooting.md).
