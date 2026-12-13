# Archives and remote servers

Dusk Commander opens archives as read-only folders and browses servers over SFTP in a pane, like any folder on your Mac. This page covers both, how to mark a production server so it asks before anything destructive, and what Undo can and can't take back on them. Container, image and volume files are covered in [Docker](docker.md#browse-container-image-and-volume-files).

## Open an archive

Put the cursor on an archive and press `↩` or `→`. The archive opens in the pane as a folder, and the path bar shows its name as part of the path. Press `⌫` or `⌘[` to leave it.

These formats open:

| Format | File names |
|---|---|
| Zip | `.zip`, `.jar`, `.whl` |
| Tar | `.tar` |
| Gzip-compressed tar | `.tar.gz`, `.tgz` |
| Zstandard-compressed tar | `.tar.zst`, `.tzst` |
| 7-Zip | `.7z` |

Other formats, such as RAR, `.tar.xz` or `.tar.bz2`, open with their default app instead.

Archives always open read-only. Dusk Commander never changes an archive: you can preview, compare and copy items out, but not rename, delete or add anything inside one.

### Archives inside archives, and on other locations

An archive inside another archive opens the same way: press `↩` on it. So does an archive on an SFTP server, inside a Git commit or in a Docker container. Dusk Commander first copies such an archive into its cache folder (`~/Library/Caches/Dusk Commander`) and reads it from there. The cache is limited by **Cache for nested archives** (`archives.scratch_cache_mb`, 2048 MB by default); the oldest copies are removed to stay under it.

An archive that is in iCloud but not downloaded doesn't open. Dusk Commander never downloads iCloud files on its own; download it first.

### Large archives

Zip and 7-Zip archives list quickly, because they keep a table of their contents. A tarball has no such table, so Dusk Commander reads the whole file once to list it, and compressed tarballs have to be decompressed for that. While it reads, the pane shows how far it has got, with a **Stop** button that leaves the archive.

Above **Warn above** (`archives.index_warning_mb`, 512 MB by default), the progress turns into a warning, so you know the wait is expected. Once listed, an archive stays quick to revisit while it's among the last dozen you opened, and until the file changes.

Reading one file from a solid 7-Zip archive means decompressing the part of the block before it, so previews in large solid archives can take a moment.

### Encrypted archives

Encrypted zip archives (both ZipCrypto and AES) and encrypted 7-Zip archives, including ones that hide their file names, ask for a password when you open them. A dialog appears; type the password and click **Open**. If the pane already shows that a password is needed, click **Enter Password…**.

The password is kept in memory only while the archive is open. It's never written to disk, to the log or to the Keychain. A wrong password is forgotten at once, and the dialog says so.

## Copy items out of an archive

Select items in the archive and press `F5` to copy them to the folder in the other pane. `F6` (move) doesn't work, because nothing can be removed from an archive.

Dusk Commander refuses to open an archive that could write outside its own folder when unpacked. If any entry climbs out with `..`, is a symlink that points outside the archive (directly, through a chain of links, or with an absolute target), would be written through a symlink, or collides with a symlink when case is ignored, the whole archive is refused with an error. Nothing from it can then be copied somewhere unexpected. This check is always on.

## Connect to a server over SFTP

Dusk Commander connects with the `ssh` program on your Mac, so your `~/.ssh/config` applies exactly as in Terminal: host aliases, users, ports, keys, `Include`, `Match`, `ProxyJump`, certificates and connection sharing. Keys in an agent, including 1Password and Secretive, work too.

To connect, do one of these:

- Open the Command Palette (`⇧⌘P`) and type the host. Every `Host` alias in `~/.ssh/config`, and every server you've visited before, is listed as "Connect: <host>".
- Choose **Go → Connect to Server…** (or "SFTP: Connect to Server…" in the palette), or press `⇧⌘G`, and type a location:
  - `sftp://prod/var/www`: the folder `/var/www` on the host `prod`.
  - `sftp://prod`: your login folder on `prod`.
  - `deploy@prod:/srv` or `deploy@prod:logs`: scp-style, as `ssh` takes it. A path without a leading `/` is relative to the login folder.

The server's folder opens in the active pane. A chip at the start of the path bar shows the host and a dot for the connection: green when connected, amber while connecting or after the connection dropped, red when it failed. When a connection fails, the pane shows `ssh`'s own message, such as "Permission denied", with **Back** and **Disconnect** buttons.

The program used is **ssh program** (`ssh.program`, `/usr/bin/ssh` by default). See [Settings](../reference/settings.md#connections).

### Passwords, passphrases and new host keys

When `ssh` needs something from you, Dusk Commander shows it in a dialog:

- **A password, key passphrase or PIN.** Type it and click **Sign In**. Dusk Commander passes it to `ssh` and doesn't keep it.
- **An unknown host key.** The dialog shows the fingerprint `ssh` reports. Click **Trust and Connect** only if it's the fingerprint you expect for this server; `ssh` then adds it to `known_hosts`, as it would in Terminal.
- **A confirmation**, for example for an agent key added with `ssh-add -c`. Click **Yes** or **No**.
- **A notice**, such as asking you to touch your security key. It closes on its own.

Host keys are checked by OpenSSH, with the settings in your `~/.ssh/config`. Dusk Commander never passes an option that weakens host-key checking. If a server's key has changed, `ssh` refuses the connection, and so does Dusk Commander.

### Work with files on a server

Files on a server work like local ones: copy, move, rename, create folders, preview and compare. Find in Files searches folders on your Mac only. A move within one server is a rename there. A copy within one server uses the server's own copy command when it has one (the `copy-data` extension), so the data doesn't travel through your Mac; otherwise it passes through.

Servers have no Trash. `F8` asks before deleting, and the item is deleted immediately.

### Dropped connections

If the connection drops during a copy, Dusk Commander reconnects and tries the current file again, up to 5 times, waiting 1, 2, 4, 8 and then 16 seconds. The task in the Tasks drawer shows "Connection lost. Retrying (2 of 5)…" meanwhile. A retried file starts over from the beginning; the partial copy is replaced.

Items that still fail are listed in the task with a **Retry** button each, and **Retry All**.

### Disconnect

Click the host chip, or choose **Go → Disconnect** ("SFTP: Disconnect"), to close the connection to the active pane's server. Panes on that server go back to where they were before. The next visit connects again.

## Mark a server or Docker engine as dangerous

For servers where a mistake is expensive, such as production, mark the host as dangerous in `config.toml`:

```toml
[ssh.hosts.prod]
danger = true
```

The name after `ssh.hosts.` must be the host exactly as you write it in the location: `prod` in `sftp://prod/…`, or `"deploy@prod"` (in quotes) if you connect as `deploy@prod`. Docker engines are marked the same way, with `[docker.contexts.<name>]`; see [Docker](docker.md#dangerous-engines).

Settings → Connections lists the dangerous hosts but doesn't change them; click **Edit in config.toml**. See [Customizing](customizing.md).

On a dangerous host:

- The host chip turns red and says DANGER, and the path bar is tinted red with a red line across the top.
- Before the action runs, the dialog asks you to type the host's name. The confirm button stays off until the name matches.

The name is asked for before:

- deleting items there (`F8` or `⇧F8`; there's no Trash on a server),
- copying or pasting items onto the host, because a copy can replace files there,
- moving items onto the host or off it, because a move deletes the originals,
- renaming an item, Batch Rename and creating a folder there,
- a Compare Folders sync that writes to the host.

Browsing, previewing and copying files from the host to elsewhere don't ask.

## Undo on servers and in archives

Undo (`⌘Z`) covers renames, moves, copies, new folders and the Trash on your Mac's own disks. It can't reverse anything done on a server or in a Docker container, because there's no Trash there to bring items back from.

- Before a copy or move onto a server, or a move off one, the dialog says "This can't be undone with ⌘Z".
- Renames and new folders on a server aren't recorded either.
- Copying from a server, archive or container to your Mac can be undone: Undo moves the copies to the Trash.
- Moving items from a server to your Mac can't be undone, because the originals are deleted on the server.

Archives are read-only, so there's nothing in them to undo. See [Safety and privacy](safety-and-privacy.md) for what else asks first.
