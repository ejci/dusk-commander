# Preview, compare and search

This page covers looking inside files without opening them: the preview in the other pane, comparing two
files or two folders, measuring folder sizes, and searching by content or by name. Shortcuts are those of
the default keyboard profile; the [Keyboard shortcuts](../reference/keyboard-shortcuts.md) reference lists
the others.

## Preview a file in the other pane

Press `⇧⌘V` to preview the item under the cursor in the other pane. You can also press `→` on a file, which
opens the preview or closes it again. As you move the cursor, the preview follows it.

![A text file previewed in the right pane, over the folder “web”](../../ui-snapshots/baselines/panes--preview.png)

The preview is a temporary tab laid over the other pane. The folder underneath stays as it was, and a bar at
the top names it: "Preview over web · transfers still go to web". `F5` and `F6` still copy and move into that
folder, not into the preview.

To close the preview, press `⎋`, `⇧⌘V`, or click the ✕ in its bar. The other pane comes back with its cursor,
selection and scroll position unchanged. Previews aren't restored when you relaunch.

### Scroll the preview

Press `⇥` to move the focus into the preview, and `⇥` again to go back. In the preview:

| Key | What it does |
|---|---|
| `↑` `↓` | Scroll a little |
| `⇞` `⇟`, `Space` | Scroll a page |
| `↖` `↘`, `⌘↑` `⌘↓` | Go to the top or the bottom |
| `I` | Switch between content and info |
| `⎋` | Close the preview |

### What each kind of file shows

The header names the file and gives its kind and size. Below it:

- **Code and text** appear with line numbers. Rust, JavaScript, TypeScript, Python, JSON, shell scripts, Go,
  C, CSS, HTML, XML, TOML and YAML are highlighted; other text is shown plain. The preview reads the first
  512 KB of a file and says so in the header when there is more.
- **Markdown** is rendered: headings, lists, quotes, tables, rules, and code blocks with highlighting. Images
  in a Markdown file appear as a placeholder. Up to 1 MB is read.
- **Images** (PNG, JPEG, GIF, WebP, BMP, TIFF and SVG) are scaled to fit, with the file's info below. Images
  larger than 64 MB show info only.
- **Property lists** in binary form are converted and shown as XML, up to 16 MB. Text property lists are
  highlighted like other XML.
- **Folders** show how many items they hold and their total size, which is measured in the background (see
  [Folder sizes](#see-folder-sizes)). The size of the folder's contents on disk, and how many files are
  only in iCloud, are listed too.
- **Archives** and other files that aren't text show their info. To look inside an archive, press `↩` on it;
  see [Remote locations and archives](remote-and-archives.md).
- **Files in iCloud that aren't downloaded** show their info with a note. The preview never downloads them.

Previews work wherever the file is: on this Mac, on a server, inside an archive or in a container.

The info view lists the kind, size, creation and modification dates, permissions, where the item is, and
for a symbolic link, what it points to. For an item in a Git repository, it adds the branch, the item's Git
status and the last commit that changed it; see [Git](git.md).

### Apps, installers and programs

For apps and other bundles, installer packages, disk images and executable programs on this Mac, the info
view also asks macOS about their code signature:

- **Signature**: who signed it, "Ad-hoc" for software signed without a developer identity, or "Not signed".
  **Issued by** shows the rest of the certificate chain.
- **Identifier**, and **Runtime**: whether it uses the hardened runtime.
- **Notarization**: whether a notarization ticket is stapled to it.
- **Gatekeeper**: whether Gatekeeper accepts it, and as what, for example a notarized Developer ID app.
- **Quarantine**: whether it is marked as downloaded, by which app and when. You can remove the mark with
  **File → Remove Quarantine…**; see [Working with files](files.md#remove-the-quarantine-from-an-app).

The check runs in the background and only reads; it never changes the item.

### The size of everything in a folder

Put the cursor on the `..` row with the preview open, and the preview shows the current folder as a list of
its items, largest first, each with a bar, its size and its share of the total. Folders that haven't been
measured yet are measured there, and move into place as their sizes arrive.

### Content or info

For text, Markdown and images, a **Content** / **Info** switch at the top right of the preview chooses
between the file itself and its info. Click it, press `I` while the preview has the focus, or use "View:
Preview Content or Info". The choice stays as you move through files until you close the preview.

**Preview opens on** (`panes.preview_shows`) in Settings → Panes & Columns decides which side a new preview
starts on.

## Compare two files

Put the cursor on a file in each pane and press `⌘K F` ("File: Compare Files"). The two files appear side by
side in a Detail tab over the other pane, the left pane's file on the left. The files can be on any two
locations, for example a local file and its copy on a server.

![Two versions of b.txt side by side, with one line changed and one removed](../../ui-snapshots/baselines/compare--files.png)

The header shows how many lines were added and removed (+1 −2) and the language. Changed lines are tinted
on both sides and highlighted like the preview. Long stretches of unchanged lines are folded; click **Show
all lines** to see them, and **Fold unchanged** to fold them again.

A comparison stays put: moving the cursor doesn't change it. Press `⎋` to close it.

Text files up to 4 MB get a line diff. Larger files, and files that aren't text, are compared byte for byte,
and the result says whether they are identical and gives their sizes. A file in iCloud that isn't downloaded
isn't compared, because that would download it.

### Compare .env files safely

Files whose names start or end with `.env`, such as `.env`, `.env.local` or `prod.env`, are compared by key,
not by line. The list shows every key of either file with its status: **same**, **changed**, **only left**
or **only right**. Values are hidden behind dots, so you can compare a production file with a local one
without showing its secrets on screen.

To see the values, click **Show values**. They stay visible for that comparison only; **Hide values** hides
them again, and closing the comparison forgets the choice. Values are never written to the log.

## Compare folders and sync them

Open a folder in each pane and press `⌘K C` ("File: Compare Folders"). The two folders are compared item by
item, including everything in their subfolders, and the result appears in a Detail tab over the other pane,
with the focus in it. The folders can be on any two locations, such as a local project and its deployment on
a server.

![Folder comparison of files and files-b: six items differ, two are the same](../../ui-snapshots/baselines/compare--folders.png)

Each row shows the item's path, its size and date on the left, a mark, and its size and date on the right.
Items that are the same on both sides are hidden; press `H` to show or hide them. The line under the folder
names counts the differences, for example "6 differ · 2 same · by size and date".

| Mark | Meaning |
|---|---|
| `→` | Copying left to right would sync it: the left one is newer, or it exists only on the left |
| `←` | Copying right to left would sync it |
| `≠` | It differs, but neither side is newer; choose a direction yourself |
| `•` | A folder on both sides with differences inside |
| `=` | The same on both sides |
| `?` | Couldn't be compared, for example a folder that can't be read |

A folder that exists on only one side is a single row; its contents aren't listed.

### How items are compared

By default, two files are the same when they have the same size and their modification times are close
enough. **Compare Folders time tolerance** (`file_operations.compare_mtime_tolerance`, 2 seconds unless you
change it) sets how close, because FAT drives keep times to 2 seconds and servers to whole seconds.

Press `C` to also compare contents: files of the same size are read and compared. If some of them are on a
server or another location that isn't this Mac, Dusk Commander first says how much it will read there and
here; press `C` again to start. Files that are only in iCloud are never read.

Names are matched the way the two locations treat them. "Café" written in two different Unicode forms is
the same name, and so are names differing only in case when either side ignores case. Such pairs are
compared but not synced, because a sync could leave both spellings on the server. Symbolic links are
compared by where they point, not followed. Hidden files are always included.

### Keys

| Key | What it does |
|---|---|
| `↑` `↓` | Move the cursor |
| `Space` | Mark or unmark the item |
| `⌘A` | Mark every differing file shown |
| `→` `←` | Set the direction of the marked items, or of the item under the cursor |
| `↩` | Sync the marked items, or the item under the cursor |
| `H` | Show or hide identical items |
| `C` | Compare contents |
| `⌘R` | Compare again |
| `⎋` | Close the comparison |

### What sync does

Sync copies; it never deletes. Each item is copied in its direction, into the matching folder on the other
side, replacing what is there. A folder that exists on both sides stands for every difference inside it.
Items marked `≠` need a direction first, and a file on one side with a folder of the same name on the other
can't be synced; a note at the bottom says which items were left out and why.

Before anything is copied, a dialog sums it up: how many items go to the right, how many to the left, and how
many of them replace an existing item. Replaced items on this Mac go to the Trash. On a server they are
deleted for good, and the dialog says so. Click **Sync** or press `↩` to go ahead.

The copies run as tasks in the [task drawer](files.md#follow-progress-in-the-task-drawer), using your
[copy settings](files.md#copy-settings), and symbolic links are copied as links. When they finish, the
comparison runs again. A sync on this Mac's disks can be undone with `⌘Z`.

## See folder sizes

Press `⌘K S` ("View: Folder Sizes") to measure every folder in the current tab. Each folder's total appears
in the Size column with a bar showing its share of the largest item. Sorting by size then uses the totals,
and the footer adds the size of the selection, folders included. Press `⌘K S` again to turn it off for that
tab.

To measure folders in every new tab, turn on **Folder sizes** (`panes.folder_sizes`) in Settings →
Panes & Columns.

Measuring happens in the background and stops when you leave the folder. On this Mac's disks:

- A file with several hard links counts once.
- Symbolic links aren't followed, and other volumes mounted inside the folder aren't entered.
- Files in iCloud that aren't downloaded count with their full size, but are never downloaded.
- Folders that can't be read are counted and reported in the preview's info.

The preview of a folder shows its total too, and the `..` row shows the whole folder as a
[breakdown](#the-size-of-everything-in-a-folder).

## Find in files

Press `⇧⌘F` ("Search: Find in Files…") to search the contents of every file in the active pane's folder and
its subfolders. Type the text and press `↩`. The prompt remembers your last search.

| Key | Option |
|---|---|
| `⌥⌘C` | Match case. Off, the search ignores case unless what you type has a capital letter. |
| `⌥⌘R` | Treat the text as a regular expression |
| `⌥⌘N` | Search names with Spotlight instead (see below) |

You can also click the **Aa**, **.\*** and **Names** buttons in the prompt.

The results open in a new tab in the same pane, whose path bar reads Search “text” in, followed by the folder. Each
row is a matching file with its path from the searched folder and the first matching line. The Size column
shows how many lines match. Results arrive as they are found; the first one appears at once.

### Look at the hits

The other pane opens a preview that follows the cursor through the results, scrolled to the first matching
line, which is highlighted. To search without the preview, turn off **Preview search results**
(`panes.auto_detail`) in Settings → Panes & Columns; you can still open it with `⇧⌘V`.

Search results work like a folder: you can select them, filter them, copy them to the other pane with `F5`,
or copy them as context for a language model ([AI tools](ai.md)). Press `⌘↑` to go back to the folder, or
`⌘W` to close the tab.

### What the search skips

- Files that Git or `.ignore` files ignore, when **Skip ignored files** (`search.respect_ignore_files`) is on
  in Settings → Search. The ignore rules apply even outside a Git repository.
- Files larger than **Skip files larger than** (`search.max_file_size_mb`, 50 MB unless you change it).
- Hidden files and folders, unless the pane shows hidden files (`⇧⌘.`).
- Binary files, and files in iCloud that aren't downloaded.
- Symbolic links, which aren't followed.

A search stops after 50,000 matching files. Content search works in folders on this Mac; to search an archive
or a server, copy the files to a local folder first.

## Find by name with Spotlight

Press `⌥⌘F` ("Search: Find by Name (Spotlight)…") to find files and folders whose names contain the text you
type, anywhere inside the active pane's folder. This asks the Spotlight index, so the answer comes almost at
once. In the Find in Files prompt, `⌥⌘N` switches between the two.

The search ignores accents. It also ignores case unless you turn on **Aa** (`⌥⌘C`). Regular
expressions aren't available here. Results appear in a search tab like content results, with the same
preview. Hidden items are left out unless the pane shows hidden files, and at most 5,000 results are shown.

Spotlight finds only what it has indexed, so folders excluded in System Settings → Spotlight return nothing.
If Spotlight can't run the search at all, for example on a disk where it is turned off, Dusk Commander says
so.
