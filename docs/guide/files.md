# Working with files

This page covers what you do to files: copying and moving them between the panes, renaming, deleting,
the clipboard, Undo, and the places where Dusk Commander hands a file to macOS, such as Quick Look, Open With,
Finder tags and iCloud Drive. Shortcuts are those of the default keyboard profile; the
[Keyboard shortcuts](../reference/keyboard-shortcuts.md) reference lists the others.

## What a command acts on

File commands act on the selection. With nothing selected, they act on the item under the cursor. The `..`
row at the top of a folder is never part of either. Selecting items is described in
[Navigation](navigation.md).

![Two items selected in the left pane, with the cursor on a third](../../ui-snapshots/baselines/dialogs--selection.png)

In the picture above, a copy would take `a.txt` and `data.json`, not `main.rs`.

## Copy and move to the other pane

Press `F5` to copy the selection to the folder shown in the other pane, or `F6` to move it there. The same
commands are in the **File** menu and in the Command Palette as "File: Copy to Other Pane" and "File: Move to
Other Pane". The default profile has no non-F-key shortcut for them. On most Mac keyboards you press `fn` with
an F-key, or you can bind your own key in `keymap.toml` ([Customizing](customizing.md#shortcuts)).

If the other pane shows a preview or another Detail tab, the copy goes to the folder underneath it. The bar
at the top of the preview says so, for example "transfers still go to web". A pane showing search results
can't receive a copy; open a folder there first.

### The confirmation dialog

Before it starts, Dusk Commander shows what it is about to do: the destination folder and its full path, and
the names of the first five items.

![The Copy dialog: copy 2 items to “web”, with the symlink checkbox](../../ui-snapshots/baselines/dialogs--copy.png)

Press `↩` or click **Copy** (or **Move**) to start, `⎋` to cancel.

**Copy what symlinks point to, not the links** decides what happens to symbolic links in the selection. Off,
each link is copied as a link. On, the file or folder it points to is copied instead. The checkbox starts at
the value of **Copy what symlinks point to** (`file_operations.follow_symlinks`).

When the destination isn't on this Mac, such as a server or a container, or a move takes items from one, the
dialog adds a line saying the operation can't be undone with `⌘Z`.

To skip the dialog, turn off **Ask before copying or moving** (`file_operations.confirm_transfers`) in
Settings → File Operations. `F5` and `F6` then start at once and always use the symlink setting. Locations
marked as dangerous still ask you to type their name first; see [Safety and privacy](safety-and-privacy.md).

### How copies and moves behave

- A folder that already exists in the destination is merged: its contents are copied into it item by item.
- Copying an item into the folder it is already in makes a duplicate named "name copy", then "name copy 2".
- A move within one volume is a rename and is instant. A move to another volume or a server copies each item,
  then deletes the original once the copy has arrived. A folder is removed only when everything inside it
  moved.
- Items in archives, Git commits and container images are read-only. You can copy them out with `F5`, but
  `F6` refuses, and nothing can be copied into them.
- File modification times are always kept. What else is kept depends on the [copy settings](#copy-settings).

### When a name is already taken

If the destination already has a file with the same name, the copy pauses and asks what to do. The dialog
names the file and the folder, and shows the size and modification date of both the existing and the
incoming item.

| Button | What it does |
|---|---|
| **Keep Both** | Copies the incoming item under a free name: "name 2.txt", "name 3.txt" and so on. `↩` chooses it. |
| **Replace** | Replaces the existing item. |
| **Replace if Newer** | Replaces it only if the incoming item is newer; otherwise skips it. |
| **Skip** | Leaves the existing item and doesn't copy this one. `⎋` chooses it. |
| **Stop transfer** | Ends the whole task. Items already copied stay. |

Turn on **Do the same for every conflict in this task** before you click, and the rest of the task answers
the same way without asking.

"Newer" allows for file systems that keep coarse times: two times count as equal if they are closer than
the coarser of the two locations can record (2 seconds on FAT and exFAT drives, a second on most servers).

An item you replace is not deleted. It goes to the Trash first, so you can get it back with Undo or from the
Trash. On a volume without a Trash, the incoming file is written under a hidden temporary name and the old
file is removed only once the new copy is complete, so a failed copy never leaves you with neither.

## Rename an item

Press `⇧F6` or `F2`. Rename always acts on the item under the cursor, not the selection. The name is selected
without its extension, as in Finder. Type the new name and press `↩`.

A name can't be empty, contain "/" or control characters, be "." or "..", or be longer than 255 bytes. If
something with that name already exists, the dialog says so and stays open. Search results can't be renamed
in place; press `⌘↑` to go back to the folder first.

To rename many items by a rule, use [Batch Rename](#rename-many-items-at-once).

## Create a folder

Press `F7` or `⇧⌘N`. The dialog proposes "untitled folder", already selected, so you can type over it. Press
`↩` to create the folder; the cursor moves onto it.

## Move items to the Trash

Press `F8` or `⌘⌫`. The items go to the Trash right away, without a question, because you can get them
back: press `⌘Z` to undo, or open the Trash. See [Undo and Redo](#undo-and-redo) for how Dusk Commander
puts them back.

### Volumes without a Trash

Network volumes (SMB, NFS) and servers have no Trash. On those, `F8` opens the permanent-delete dialog
instead, which says "This volume has no Trash" and that the items will be deleted immediately. Nothing is
deleted unless you confirm.

## Delete items immediately

Press `⇧F8` or `⌥⌘⌫` to delete items without moving them to the Trash. Dusk Commander asks every time, and
there is no setting to turn the question off.

![The dialog asking to delete 2 items permanently](../../ui-snapshots/baselines/dialogs--delete-permanently.png)

Click **Delete** or press `↩` to delete, `⎋` to cancel. This can't be undone.

## Follow progress in the task drawer

Copies, moves and deletions run in the background while you keep working. The footer shows a task pill:
the number of running tasks and their overall progress, for example "2 tasks · 41%". When nothing is
running but something went wrong, it shows the number of errors instead.

Click the pill, or choose "View: Show/Hide Tasks" or **View → Show Tasks**, to open the drawer at the bottom of
the window on its **Tasks** tab. Click the pill again to close it. Drag the drawer's top edge to change its height.

Each task shows its title, such as "Copying 3 items to Docs", and while it runs, the bytes done, the total
and the current speed:

- **Pause** stops the task between pieces of a file. **Resume** continues it.
- **Cancel** stops the task. Items already done stay done; a file that was half written is removed.
- When a server connection drops, the task says "Connection lost. Retrying (1 of 5)…" and tries the file
  again, waiting longer each time. See [Remote locations and archives](remote-and-archives.md).

When a task finishes, a short message appears at the bottom right: done, stopped, or how many items couldn't
be done. Items that failed are listed under the task with the reason. Click **Retry** next to one to try it
again, or **Retry All**. Retries run as new tasks into the same folders.

The right side of the drawer lists recent errors with their time. An error caused by macOS privacy
protection has an **Open Privacy Settings** button, which takes you to Full Disk Access in System Settings.
**Clear** empties the list. The drawer keeps the 20 most recent finished tasks.

## Use the clipboard

The clipboard works with Finder in both directions.

- `⌘C` puts the selected files on the clipboard, as Finder's Copy does.
- `⌘V` pastes a copy of the files on the clipboard into the active pane's folder.
- `⌥⌘V` moves them there instead ("Edit: Move Item Here"), as in Finder.
- `⌥⌘C` copies the full paths of the selected items as text, one per line. Items inside an archive or on a
  server are written as Dusk Commander locations, such as `zip:local:///Users/me/a.zip!/docs/readme.md`.

Paste doesn't ask first, as in Finder, except on a location marked as dangerous. Pasting into the folder the
files came from makes duplicates named "name copy".

Only files on this Mac can go on the clipboard. For items in an archive or on a server, copy them to a local
folder with `F5`.

## Drag files to other apps

Drag items from a pane into Finder, Mail, a browser upload field or any app that accepts files. If the item
you start dragging is selected, the whole selection comes along; otherwise only that item.

A drag from Dusk Commander always copies. Even dropped on the Trash in the Dock, it never moves or deletes
your files. Only files on this Mac can be dragged. Dusk Commander doesn't accept files dropped onto it; use
`⌘C` in Finder and `⌘V` here instead.

## Undo and Redo

Press `⌘Z` to undo the last file operation and `⇧⌘Z` to redo it. A message names what was undone, for
example "Undid: Copy 2 items to web". Undo goes back up to 100 operations and lasts until you quit.

Undo covers these operations on this Mac's disks:

- Renaming, including Batch Rename.
- New folders: undo moves the folder to the Trash.
- Copies: undo moves the copies to the Trash.
- Moves within one volume: undo moves the items back.
- Moving to the Trash: undo puts the items back where they were.
- Replacing an item during a copy: undo brings the replaced item back from the Trash.
- Folder sync from Compare Folders.

Undo doesn't cover:

- Delete Immediately, or deleting on a volume without a Trash.
- Anything on a server, in a container or in an archive.
- Moves between volumes, because the originals were deleted once copied.

An operation that included any part Undo can't reverse isn't recorded at all, so `⌘Z` skips to the one
before it.

Undo never overwrites anything. If something has taken an item's old place in the meantime, or the item is
no longer where Dusk Commander left it (for example, the Trash was emptied), Undo stops and tells you which
item. Steps already reversed stay reversed.

### How Undo of a Trash works

When Dusk Commander moves an item to the Trash, it records the original location and the item's new name in
the Trash. Undo moves the item from there back to where it was. The record is also kept in
`~/Library/Application Support/Dusk Commander/trash-log.tsv`.

Finder's **Put Back** doesn't work for items Dusk Commander moved to the Trash. Finder keeps that
information to itself, and macOS offers no way for other apps to set it. To restore such an item, use `⌘Z`
in Dusk Commander, or drag it out of the Trash yourself.

### Undo in text fields

Inside a text field, such as the rename dialog, the filter or the Command Palette, `⌘Z` and `⇧⌘Z` undo
typing, not file operations. While a dialog is open, file operations can't be undone.

## Rename many items at once

Select the items and press `⌘K N` ("File: Batch Rename…"). With nothing selected, it renames the item under
the cursor. The dialog builds each new name in four steps, shows the result for every item as you type, and
changes nothing until you confirm.

1. **Find** and **Replace with** replace text in the name without its extension. Click **Aa** to match case
   and **.\*** to use a regular expression; then `$1`, `$2` in the replacement insert the groups.
2. **Case** changes the result to lower case, UPPER case or Title Case, or keeps it as is.
3. **New name** is a template. It starts as `{name}`, which is the result so far. Click **incl. extension** to
   let steps 1 to 3 work on the whole name, extension included.
4. The extension goes back on, unless you included it.

The template understands these placeholders:

| Placeholder | Becomes |
|---|---|
| `{name}` | The name after find, replace and case change |
| `{n}` | A counter, starting at **Counter from** (1 unless you change it) |
| `{n:3}` | The counter padded to 3 digits: 001, 002, … |
| `{date}` | The modification date, as 2026-12-07 |
| `{time}` | The modification time, as 14-32-05 |
| `{ext}` | The extension, without its dot |
| `{parent}` | The name of the folder the items are in |

The counter follows the order of the items in the pane. For example, `{parent} {n:2}` renames a folder's
photos to "Trip 01.jpg", "Trip 02.jpg" and so on.

The preview marks every problem: a name that isn't valid, two items that would get the same name, or a name
another item in the folder already has. Items with a problem keep their names; the rest are renamed. Swaps
work: renaming `a` to `b` and `b` to `a` in one go is safe.

Press `⇥` to move between fields, `↩` or click **Rename** to apply, and `⎋` to cancel. The whole batch is one
step for Undo. In a folder on a server, the dialog notes that it can't be undone.

## Open files

Press `↩` on a file to open it in its default app. A file inside an archive or on a server is first copied
to `~/Library/Caches/Dusk Commander/Opened` and opened from there. Such copies are marked as downloaded, so
macOS checks them as it checks any download, and they are removed after a day.

To choose the app, press `⌘K O` ("File: Open With…"). A list shows the apps that can open the file, the
default one marked. Folders in the selection are left out.

To change which app opens all files of a kind, use "File: Change Default App…" in the Command Palette or
the **File** menu. The list asks which app should always open files like the one under the cursor.

## Look at files with macOS

- **Quick Look**: `⌘Y` opens the Quick Look panel for the selection. While it is open, it follows the cursor.
  Press `⌘Y` again to close it. Quick Look shows files on this Mac only; for others, use the
  [preview](preview-compare-search.md#preview-a-file-in-the-other-pane).
- **Get Info**: `⌘I` opens Finder's Info window for each selected item, or for the folder when nothing is
  selected. The first time, macOS asks whether Dusk Commander may control Finder. If you declined, allow it
  in System Settings → Privacy & Security → Automation.
- **Reveal in Finder**: `⌥⌘R` opens a Finder window with the items selected. With nothing selected, it shows
  the folder itself. For an item inside an archive, it reveals the archive.
- **Share**: "File: Share…" opens the macOS Share menu for the selection, for AirDrop, Mail, Messages and
  the like. It works with files on this Mac.
- **Services**: **Dusk Commander → Services** offers the services that work on files, such as those added by
  other apps, for the current selection.

## Tag files

Press `⌘K ⇧T` ("File: Edit Tags…") to set Finder tags on the selection. Type tag names separated by commas,
such as `Red, Work`, and press `↩`. The field starts with the tags every selected item already has. Tags you
add go on every selected item, and tags you remove from the field come off every item. Tags that only some of the
items have aren't shown and stay as they are. Finder picks the
colors of tags it knows.

To see tags, add the **Tags** column in Settings → Panes & Columns. To show only the items with a certain tag,
use "View: Filter by Tag…" and pick one; pick **All items** to show everything again.

Tags exist on files on this Mac only. **Keep Finder tags** (`file_operations.preserve_tags`) decides whether
copies keep them.

## Work with iCloud Drive

Files that are in iCloud but not downloaded show a cloud mark (☁) after their name. Dusk Commander never
downloads them on its own: listing a folder, previewing, comparing, searching or measuring folder sizes
leaves them in iCloud.

To change that for specific items, use the **File → iCloud** menu or the Command Palette:

- "iCloud: Download Now" starts downloading the selected files, and every file inside selected folders.
- "iCloud: Free Up Space" removes the downloaded copies from this Mac. The files stay in iCloud and download
  again when you open them.

## Remove the quarantine from an app

macOS marks files downloaded from the internet as quarantined, so Gatekeeper checks them when they first
open. The [preview](preview-compare-search.md#apps-installers-and-programs) shows which app downloaded a
file and when.

To remove the mark from software you trust, select it and choose **File → Remove Quarantine…**
("File: Remove Quarantine…" in the palette). Dusk Commander asks first and explains that macOS will then open
the item without the Gatekeeper check. For an app, the mark is removed from everything inside it too. If
nothing selected is quarantined, it says so and does nothing.

## Copy settings

These settings in Settings → File Operations apply to every copy, move and sync. See
[Settings](../reference/settings.md) for defaults.

- **Clone files on APFS** (`file_operations.clone_files`): a copy on the same APFS volume is a clone. It is
  instant and shares disk space with the original until either changes. Cloning is used only while all four
  **Keep** settings below are on.
- **Keep permissions** (`file_operations.preserve_permissions`): off, copies get standard permissions
  (rw-r--r--).
- **Keep extended attributes** (`file_operations.preserve_xattrs`): quarantine marks, download origins and
  other attributes. Local copies only.
- **Keep access control lists** (`file_operations.preserve_acls`): local copies only.
- **Keep Finder tags** (`file_operations.preserve_tags`): independent of extended attributes. Local copies
  only.
- **Write files atomically** (`file_operations.atomic_writes`): each file is written under a hidden name and
  renamed into place when complete, so the destination never holds a half-written file.
- **Verify copies** (`file_operations.verify_copies`): each copy is read back and compared with the original.
  A copy that differs is listed as a failed item. This takes about twice as long.

Between a Mac folder and a server, only modification times and, with **Keep permissions**, permissions carry
over.

## Live folder updates

Folders on this Mac update as their contents change, whether the change came from Dusk Commander, Finder or
a build in a terminal. The cursor and selection stay where they are. A burst of changes, such as a package
install, refreshes the folder at most once a second. Network volumes are checked every two seconds.

Press `⌘R` to reload a folder by hand, for example on a server.
