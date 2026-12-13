# Navigation

This page covers moving around: the two panes and their tabs, the cursor and the selection, filtering a folder,
going to a location by path or by name, the columns of the file list, the Detail tab, what Dusk Commander restores
at launch, and opening folders from a terminal with `duskc`. Shortcuts are those of the macOS profile; the other
profiles are in [Keyboard shortcuts](../reference/keyboard-shortcuts.md).

## Two panes and the active pane

The window always shows two panes. One of them is active: it has a colored line along its top edge, its cursor row
is solid, and the keyboard goes to it. The title bar shows the active pane's location.

Commands act on the active pane, and commands that copy or move send items to the other pane. Clicking anywhere in
a pane makes it active.

### Switch and swap panes

- Press `⇥` to make the other pane active (**Pane: Switch to Other Pane**). In the Commander profile, `⌥F1` does
  the same.
- Press `⌘U` to swap the panes (**Pane: Swap Panes**). The two panes trade sides with all their tabs, and the
  keyboard stays with the pane it was in.

When the other pane shows a Detail tab, `⇥` moves into the Detail tab so you can scroll it, and `⇥` again goes
back. See [The Detail tab](#the-detail-tab).

## Pane tabs

Each pane has its own row of tabs. Every tab shows one location and keeps its own history, sort order and cursor.

| Shortcut | Command | What it does |
|---|---|---|
| `⌘T` | "Tab: New Tab" | Opens a tab at the same location, with the same sort order. |
| `⌘W` | "Tab: Close Tab" | Closes the tab. The last tab of a pane stays open. |
| `⇧⌘T` | "Tab: Reopen Closed Tab" | Reopens the most recently closed tab of this pane, at its location. |
| `⌃⇥` / `⌃⇧⇥` | "Tab: Next Tab" / "Tab: Previous Tab" | Moves to the next or previous tab, wrapping around. |
| `⌘1` … `⌘8` | | Shows the first to eighth tab. |
| `⌘9` | | Shows the last tab. |

You can also click a tab to show it. With more than one tab, pointing at a tab shows a ✕ that closes it.

Tab titles are folder names. The root of the startup disk is "Macintosh HD". A tab showing a view is named after the
view, such as "Git" or "Docker", and a search result tab shows the search text in quotes.

## Move the cursor

The cursor is the highlighted row. It marks the item a command acts on when nothing is selected.

| Shortcut | Moves to |
|---|---|
| `↑` / `↓` | The previous or next row |
| `⇞` / `⇟` | Twenty rows up or down |
| `↖` or `⌥↑` | The first row ("Go: First Item") |
| `↘` or `⌥↓` | The last row ("Go: Last Item") |

In the Vim profile, `j` and `k` move by one row, `gg` and `G` go to the first and last row, and `⌃U` and `⌃D` move
twenty rows.

Click a row to put the cursor on it. Double-click to open it.

## Open folders, archives and files

Press `↩` (or `⌘↓`) to open the item under the cursor (**Go: Open**):

- A folder opens in the same tab.
- An archive opens as a folder, read-only. Dusk Commander recognizes `.zip` (and `.jar`, `.whl`), `.tar`,
  `.tar.gz` and `.tgz`, `.tar.zst` and `.tzst`, and `.7z` files. See [Remote locations and
  archives](remote-and-archives.md).
- Any other file opens in its default app, as if you double-clicked it in Finder.

`→` (**Go: Open Folder or Preview File**) opens folders and archives the same way. On a file it shows the file's
preview in the other pane instead, and closes the preview if it is already open.

In the Commander profile, `F4` also opens. In the Vim profile, `l` opens.

### The `..` row

Every folder that has an enclosing folder starts with a `..` row. Opening it goes up one level. When you open a
folder, the cursor starts on `..`.

The `..` row is never selected and commands never act on it. It isn't shown in search results or while Quick Select
filters the folder.

## Go back, forward and up

| Shortcut | Command | What it does |
|---|---|---|
| `⌘[` | "Go: Back" | Returns to the previous location in this tab. |
| `⌘]` | "Go: Forward" | Goes forward again after going back. |
| `⌫`, `⌘↑` or `←` | "Go: Enclosing Folder" | Goes up one level. |

Going up or back puts the cursor on the folder you came from. At the top of an archive, going up leaves the archive
and puts the cursor on the archive file. In a search result tab, going up returns to the folder you searched.

When a tab shows a view over its folder (Git, Docker, Scripts and others), `⌘[` or `⎋` closes the view and shows
the folder again.

You can also click any folder in the path bar to go there. In the Vim profile, `h` goes up, and `⌃O` and `⌃I` go
back and forward.

## Select items

The cursor and the selection are separate. The cursor is one row; the selection is any set of items, shown in bold
on a tinted background. Commands such as Copy, Move and Trash act on the selection, or on the item under the cursor
when nothing is selected.

| Shortcut | What it does |
|---|---|
| `Space` | Selects or deselects the item under the cursor, then moves the cursor down. |
| `⇧↑` / `⇧↓` | Selects the item under the cursor and the one you move to. Repeating it extends the selection. |
| `⌘A` | Selects every item in the folder ("Selection: Select All"). Pressed again with everything selected, it clears the selection. |

With the mouse, `⌘`-click selects or deselects one item, and `⇧`-click selects every item from the cursor to the
one you click.

In the Vim profile, `v` selects or deselects the item under the cursor, and `⇧J` and `⇧K` extend the selection down
and up.

The selection belongs to the folder. Opening another folder, or going back, clears it. While items are selected,
the status line shows how many there are, their size, and an estimate of their size in LLM tokens. Folders count
toward the size once [folder sizes](#folder-sizes) have measured them.

![Two files selected, with the count, size and token estimate in the status line](../../ui-snapshots/baselines/dialogs--selection.png)

There is no command to select by name pattern or to invert the selection.

## Filter a folder with Quick Select

Quick Select narrows the list to the items whose names match what you type.

In the macOS and Commander profiles, start typing in a file pane. A Filter field opens at the bottom of the pane
with what you typed, and the list shows only matching items, with a count such as "4 of 6". You can also open the
field with `⌘F` (**View: Filter (Quick Select)**). In the Vim profile, typing letters runs Vim commands, so open the
filter with `/` or `⌘F`.

![Quick Select filtering a folder](../../ui-snapshots/baselines/overlays--quick-select.png)

Matching is fuzzy: the letters you type must appear in the name in that order, but not next to each other, so
`ctoml` finds `Cargo.toml`. Lowercase letters match either case; typing an uppercase letter makes the match
case-sensitive. The list keeps its sort order, and the cursor goes to the best match.

While the filter is open:

- `↑` and `↓` move the cursor through the matches.
- `↩` opens the item under the cursor. Opening a folder closes the filter.
- `⎋` closes the filter and shows the whole folder again, with the cursor still on the same item.

Keys typed into the filter go to the field, so `Space` adds a space rather than selecting.

To stop typing from opening the filter in the macOS and Commander profiles, switch off **Type to filter**
(`keymap.type_to_filter`) in Settings → Keyboard. `⌘F` still opens it.

## Go to a location

Press `⇧⌘G` (**Go: Go to Location…**) and type where you want to go. The active pane goes there, and Back returns.

![Go to Location completing a folder name](../../ui-snapshots/baselines/overlays--go-to-location.png)

You can type:

- An absolute path, such as `/usr/local/bin`.
- A path in your home folder, such as `~` or `~/Downloads`.
- A path relative to the active pane's folder, such as `src/app` or `../other`.
- A server, as you would give it to `ssh` or `scp`: `me@nas`, `me@nas:/srv/backup`, or `me@nas:projects` (relative
  to your login folder). See [Remote locations and archives](remote-and-archives.md).
- Any [location URI](#location-uris), such as `sftp://nas/srv` or `zip:local:///Users/me/a.zip!/docs`.

As you type, the list below shows the items in the folder you're typing in, filtered by the name after the last
`/`. Folders come first; hidden items aren't listed.

- `⇥` completes the highlighted name. A folder gets a `/` at the end, so you can continue with the next name.
- `↑` and `↓` pick an item from the list. `↩` then goes to that item.
- Without picking, `↩` goes to exactly what you typed.
- `⎋` closes the box.

A file opens its folder with the cursor on the file. An archive file opens the archive. If the location can't be
reached, the box stays open and says why.

"Go: Open Path in This Location…" opens the same box with the active pane's folder already filled in. Double-clicking
the location in the title bar does the same for the active pane's location.

## Jump to a folder or file

Press `⌘P` (**Go: Jump to Folder or File…**) to go somewhere by name. Jump lists:

- Folders you have visited, ranked by how often and how recently you opened them.
- Files under the active pane's folder, when it is on this Mac. Hidden files and files ignored by `.gitignore`,
  `.ignore` or Git's global excludes are left out, and the list stops at 100,000 files. The hint line at the bottom
  says "Listing files in …" while it reads them.

Type part of a name. Matching is fuzzy, and visited folders rank above files with similar names, more so the more
you use them. Pick a result with `↑` and `↓` and press `↩`, or click it. A folder opens in the active pane; a file
opens its folder with the cursor on the file.

With nothing typed, Jump shows only visited folders. Every folder you open in any pane counts as a visit, including
folders inside archives and on servers. Dusk Commander keeps up to 2,000 of them in `visits.json` in
`~/Library/Application Support/Dusk Commander/`.

## Hidden files

Items whose names start with a dot, and items macOS marks as hidden, are hidden by default.

Press `⇧⌘.` (**View: Show/Hide Hidden Files**, the same shortcut as in Finder) to show or hide them in every tab of
the active pane. Hidden items appear dimmed, and the status line says "Hidden files shown". In the Vim profile, `zh`
does the same.

**Show hidden files** (`general.show_hidden`) in Settings → General sets the default for new tabs. Changing it
applies to every open tab in both panes.

## Columns and sorting

The file list always starts with the Name column. Choose the other columns, and their order, with **Columns**
(`panes.columns`) in Settings → Panes & Columns:

| Column | Shows |
|---|---|
| Size | The file size. Folders show `--` unless folder sizes are on. |
| Date Modified | When the item last changed. |
| Date Created | When the item was created. |
| Permissions | Unix permissions, as `ls -l` shows them (`drwxr-xr-x`). |
| Tags | Finder tags, with their colors. |
| Git Status | The item's Git status in a repository ("Modified", or "… inside" for folders). |

Size and Date Modified are shown by default.

Folders always come before files. Names sort in natural order, ignoring case, so `file2` comes before `file10`.

Click the Name, Size or Date Modified header to sort the tab by that column; click it again to reverse the order. An
arrow in the header shows the current order. Name starts from A to Z; Size and Date Modified start with the largest
and newest. The other columns don't sort.

Clicking a header changes only that tab. New tabs use **Sort by** (`panes.sort`) and **Ascending**
(`panes.sort_ascending`).

### Row height and dates

**Row height** (`panes.row_height`) sets the height of the rows: Compact, Regular or Large.

**Dates** (`panes.date_format`) chooses how the date columns read. Relative shows "Today at 14:32", "Yesterday at
09:10" and, for older dates, "7 Dec 2026 at 18:20". ISO 8601 shows `2026-12-07 14:32`.

### Folder sizes

Press `⌘K S` (**View: Folder Sizes**) to measure the total size of every folder in the current tab. Sizes fill in as
they're measured, with a bar in the Size column for each item's share of the largest one, and the status line shows
the folder's total. Press `⌘K S` again to turn it off for the tab. **Folder sizes** (`panes.folder_sizes`) turns it
on for every new tab. [Files](files.md) covers folder sizes in detail.

## The Detail tab

Previews and other details open in the other pane as a Detail tab, laid over that pane's folder. The window keeps its
two panes; the folder underneath is only covered.

![A file preview in a Detail tab over the right pane](../../ui-snapshots/baselines/panes--preview.png)

- **Open it.** Press `⇧⌘V` (**View: Preview in Other Pane**) to preview the item under the cursor. `→` on a file
  does the same. In the Commander profile it's also `F3`; in the Vim profile, `o`.
- **It follows the cursor.** While it's open, moving the cursor in the active pane shows the new item. On the `..`
  row it shows how the folder's size is divided among its items.
- **It shows what's underneath.** A bar at the top reads, for example, "Preview over web · transfers still go to
  web". The pane's tabs stay visible.
- **Transfers still target the folder underneath.** `F5` and `F6` copy and move to the folder the Detail tab
  covers, never to the preview.
- **Focus.** Press `⇥` to move into the Detail tab, where `↑`, `↓`, `⇞`, `⇟` and `Space` scroll it. `⇥` again goes
  back to the active pane.
- **Close it.** Press `⎋`, click its ✕, press `⇧⌘V` again, or switch to another tab in that pane. The folder
  underneath comes back as it was, with its cursor, selection and scroll position. In the Vim profile, `q` also
  closes it.

Detail tabs are temporary. They aren't restored at the next launch. [Preview, compare and
search](preview-compare-search.md) describes what a preview can show.

## Session restore

When you quit, Dusk Commander remembers:

- The tabs of each pane, their locations, and which tab was showing.
- The item under the cursor in each tab, and each tab's sort order and hidden-files state.
- Which pane was active.
- The window's position and size, and whether it was zoomed. A full-screen window reopens in the frame it returns
  to.
- A view that was open in a showing tab, such as Git, Docker, the AI Config Inspector or Scripts, which opens again.

It doesn't remember back and forward history, selections, Quick Select filters, search results, closed tabs or
Detail tabs. A search result tab reopens on the folder that was searched.

At the next launch, everything above comes back. A location that no longer exists or can't be reached, such as an
unplugged disk or a server that is down, opens as an error in its tab, with a button to go to the enclosing folder. If the saved
window frame is no longer on a connected display, the window opens centered.

The session is saved shortly after each change and again at quit, in `session.json` in
`~/Library/Application Support/Dusk Commander/`. To start from the same folders every time instead, switch off
**Restore tabs at launch** (`general.restore_session`) in Settings → General. The panes then open at **Left pane
starts at** (`general.start_left`) and **Right pane starts at** (`general.start_right`), and the window opens at its
default size.

## Open from the terminal

The `duskc` command starts Dusk Commander at the locations you give it. Install it from the welcome sheet, or with
**Dusk Commander → Install Command Line Tool…**, which links it into `/usr/local/bin`.

| Command | Opens |
|---|---|
| `duskc` | The last session, or the start folders when there is none or Restore tabs at launch is off. |
| `duskc .` | The current folder in the left pane. The right pane opens at its start folder. |
| `duskc ~/a ~/b` | `~/a` in the left pane and `~/b` in the right pane. |
| `duskc sftp://nas/srv` | A [location URI](#location-uris). |

Paths are relative to the terminal's current folder and must exist. An argument that contains `://` and isn't an
existing path is read as a URI. When you give locations, Dusk Commander opens them instead of the last session. At
most two locations are accepted; with an invalid one, `duskc` prints the problem and doesn't start. `duskc --help`
shows a short usage line.

If Dusk Commander is already open, `duskc` starts a second copy of the app rather than opening a window in the
first one.

## Location URIs

Every location has a URI, a single line that names it exactly. You can type one in Go to Location or pass it to
`duskc`.

| Location | Form | Example |
|---|---|---|
| A folder on this Mac | `local://` and an absolute path, or the path alone (`file://` works too) | `local:///Users/me/src` |
| Inside an archive | The format, `:`, the archive's own URI, `!`, and the path inside | `zip:local:///Users/me/a.zip!/docs` |
| A folder on an SSH server | `sftp://`, the host, and the path. The host is an alias from `~/.ssh/config` or `user@host`. Without a path, your login folder. | `sftp://me@nas/srv/backup` |
| A container's files | `docker://`, the engine, the container, and the path | `docker://orbstack/web/app` |
| An image's files (read-only) | `docker-image://`, the engine, the image ID, and the path | `docker-image://orbstack/3f2a9c1d/etc` |
| A volume's files (read-only) | `docker-volume://`, the engine, the volume, and the path | `docker-volume://orbstack/pgdata/` |
| A Git commit's files (read-only) | `git-tree://`, the full commit ID, `@`, the repository's path, `!`, and the path inside | `git-tree://<commit>@/Users/me/src/app!/src` |

The archive formats are `zip`, `tar`, `tar.gz`, `tar.zst` and `7z`. An archive inside an archive nests: the archive
URI goes where the file's URI would be, as in `zip:tar.gz:local:///Users/me/a.tgz!/inner.zip!/etc`. In an archive
URI, `!` and `%` inside names are written `%21` and `%25`.

Views such as Git, Docker, search results and Scripts don't have URIs. Open them with their commands; see
[Git](git.md), [Docker](docker.md), [Preview, compare and search](preview-compare-search.md) and
[Projects](projects.md).
