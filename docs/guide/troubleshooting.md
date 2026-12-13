# Troubleshooting

What to do when a folder won't open, a shortcut doesn't work, or a connection fails. The end of the page explains where the log and crash reports are, and how to report a bug.

## A folder says macOS is hiding it

Some folders show a yellow notice instead of their contents:

> macOS is hiding this folder from Dusk Commander. Protected folders need Full Disk Access.

macOS protects these folders, such as Mail, Messages, Safari and parts of `~/Library`, from apps without Full Disk Access. Other folders keep working without it.

To grant it:

1. Click **Open Privacy Settings** in the notice. System Settings opens at Privacy & Security → Full Disk Access.
2. Turn on Dusk Commander.
3. Switch back to Dusk Commander. It checks again and reloads the protected folders.

If you start Dusk Commander from a terminal with the `duskc` command, macOS may decide access by your terminal app instead. Start it from the Finder or the Dock to be sure the setting for Dusk Commander applies.

A different notice, "You don't have permission to see the contents of this folder.", is about the folder's own permissions, which Full Disk Access doesn't change. Press `⌘I` to see them in Get Info.

See [Safety and privacy](safety-and-privacy.md#full-disk-access-is-optional) for what Dusk Commander does with this access.

## F-keys don't work

On most Mac keyboards the top row controls brightness, volume and media. Hold `fn` and press `F5` to send `F5`. To use the top row as F-keys without `fn`, turn on **Use F1, F2, etc. keys as standard function keys** in System Settings → Keyboard → Keyboard Shortcuts… → Function Keys.

You can also do everything without F-keys. You can click the buttons in the key bar at the bottom of the window, or use these:

| F-key | Other ways |
|---|---|
| `F5` Copy | **File → Copy to Other Pane**, or `⌘C` and then `⌘V` in the other pane |
| `F6` Move | **File → Move to Other Pane**, or `⌘C` and then `⌥⌘V` in the other pane |
| `F2`, `⇧F6` Rename | **File → Rename…** |
| `F7` New folder | `⇧⌘N` |
| `F8` Move to Trash | `⌘⌫` |
| `⇧F8` Delete immediately | `⌥⌘⌫` |
| `F3` Preview (Commander profile) | `⇧⌘V` |
| `F4` Open (Commander profile) | `↩` |

## A shortcut doesn't work

Check these in order.

- **The profile.** Shortcuts differ between profiles. See which one is active in Settings → Keyboard → **Keyboard profile** (`keymap.profile`), and look the shortcut up in [Keyboard shortcuts](../reference/keyboard-shortcuts.md). In the Vim profile, typing in a folder doesn't filter it; press `/`.
- **Where you are.** A shortcut works only in its own part of the window. File-pane shortcuts don't work while a text field, the Command Palette or a dialog has focus, and letters typed into the filter field are text.
- **Two steps.** For shortcuts written `⌘K G`, press `⌘K`, let go, then press `G`.
- **Your keymap.toml.** An entry that can't be used is skipped. The yellow banner at the top of the window names each skipped entry with its reason, and Settings → Keyboard lists them all. A syntax error leaves the whole file unapplied. See [Customizing](customizing.md#shortcuts).
- **Shortcuts macOS keeps.** `⌘H`, `⌥⌘H`, `⌘M`, `⌘Q`, `⌘⇥`, `⌘Space`, `` ⌘` ``, `⇧⌘3`, `⇧⌘4`, `⇧⌘5`, `⌃⌘F` and `⇧⌘⌫` keep their macOS meaning. Dusk Commander doesn't bind them, and skips them in `keymap.toml`.
- **Other apps.** macOS and some apps claim shortcuts for the whole system, such as input source switching or a launcher. Those never reach Dusk Commander. Check System Settings → Keyboard → Keyboard Shortcuts… and the settings of the other app.

To find any command without its shortcut, press `⇧⌘P` and type part of its name.

## An SSH connection fails

Dusk Commander connects to `sftp://` locations with the system's `ssh` and your `~/.ssh/config`, the same way Terminal does. When a connection fails, the pane shows `ssh`'s own message, with buttons to go **Back** or **Disconnect**.

The quickest test is to run `ssh` with the same host in Terminal. If it fails there too, the problem is in the SSH setup, not in Dusk Commander. Common messages:

- **Could not resolve hostname**: the host name or alias is misspelled, or isn't in `~/.ssh/config`.
- **Permission denied (publickey…)**: the server didn't accept any of your keys. Check that the key is loaded in your SSH agent (`ssh-add -l`) or named with `IdentityFile` in `~/.ssh/config`.
- **connect to host … Undefined error: 0** (while the same `ssh` works in Terminal): macOS is blocking Dusk Commander from the local network. Turn on **Dusk Commander** in System Settings → Privacy & Security → Local Network, then try again. macOS asks the first time Dusk Commander reaches a device on your network; if you clicked **Don't Allow**, this switch is where to change it.
- **Host key verification failed**: the server's key is different from the one in `~/.ssh/known_hosts`. Dusk Commander never skips this check. Find out why the key changed before you remove the old entry with `ssh-keygen -R <host>`.

When `ssh` needs a password or a key passphrase, Dusk Commander shows a "Sign in to …" dialog and passes your answer to `ssh`. A server it hasn't seen before shows a "New host key for …" dialog with the key's fingerprint. Click **Trust and Connect** only if you expect that fingerprint.

If you use a different `ssh`, for example one from Homebrew, set **ssh program** (`ssh.program`) in Settings → Connections. If a connection drops during a copy, Dusk Commander retries each file up to five times before it reports an error.

To close a connection, choose **Go → Disconnect**. See [Remote locations and archives](remote-and-archives.md).

## Docker engine not reachable

The Docker view says:

> Can't reach the Docker engine "orbstack". Is it running? Start it, or pick another engine with ⇧⌘D.

![The Docker view in the left pane, showing that the engine can't be reached](../../ui-snapshots/baselines/docker--dead-engine.png)

Start the engine (Docker Desktop, OrbStack, Colima, Rancher Desktop or Podman), then press `⌘R` in the Docker view. If you have more than one engine, press `⇧⌘D` to pick another.

Dusk Commander finds engines in two places: your Docker CLI contexts, and the usual sockets of OrbStack, Docker Desktop, Rancher Desktop, Colima, Podman machines and `/var/run/docker.sock`. Contexts that use `tcp://` are not supported. The view opens on **Engine** (`docker.engine`) in Settings → Docker, or on the Docker CLI's current context when that's empty. When no engine is found at all, a message asks you to start one.

An engine reached over SSH uses strict host-key checking. If it fails, connect to that host once with `ssh` in Terminal, so its key is in `known_hosts`. See [Docker](docker.md).

## Git status is missing

The branch in the path bar and the letters on changed files appear only:

- when **Show Git status** (`git.status`) in Settings → Git is on;
- in folders on this Mac, not on servers, in archives or in containers;
- in ordinary folder tabs, not in search results.

In a very large repository, the status bar shows "Git status off:" and the reason. A repository with more tracked files than **Status limit** (`git.status_limit`, 200,000 by default) shows only the branch. Raise the limit if your Mac reads the repository fast enough.

Files Git ignores show no mark unless **Mark ignored files** (`git.show_ignored`) is on. Ahead and behind counts are as of the last fetch your Git tools made; Dusk Commander never fetches. See [Git](git.md).

## A folder is slow to open

Large folders fill in as they're read, and the status bar shows "Loading…" until the listing is complete. If a folder stays slow:

- **Folder sizes** measure every folder inside, all the way down. Press `⌘K S` to turn them off for the tab, or turn off **Folder sizes** (`panes.folder_sizes`) for new tabs.
- In a large Git repository, every listing is followed by a status scan. Lower **Status limit** (`git.status_limit`), or turn off **Show Git status** (`git.status`).
- On a server, every folder is a round trip over the network. In a container, folders are listed by running commands inside it.
- A compressed tarball (`.tar.gz`, `.tar.zst`) is read in full once before it can be listed. Above **Warn above** (`archives.index_warning_mb`) a warning shows while it reads. Leaving the folder stops the reading.

Files that are only in iCloud are never downloaded to list or measure them.

## Errors from background tasks

When a copy, move or other background task fails, a message appears briefly in the lower-right corner. The task pill at the right end of the key bar then shows ⚠ and the number of errors. Click it to open the drawer on its Tasks list: **Recent errors** lists each one with the full message from the system, the server or Docker. Click **Clear** to empty the list.

## The log

Dusk Commander writes a log to `~/Library/Logs/Dusk Commander/duskc.log`. When the log grows past 5 MB it starts a new one, and keeps up to three older logs as `duskc.1.log` to `duskc.3.log`. To open the folder, press `⇧⌘G` and type `~/Library/Logs/Dusk Commander`.

**Log level** (`advanced.log_level`) in Settings → Advanced sets how much is written: **Errors**, **Warnings**, **Info** (the default) or **Debug**. A change applies at the next launch. Set it to **Debug** before you reproduce a problem, and back afterwards.

The log contains file paths and error messages. It never contains passwords, passphrases or tokens.

## Crash reports

If Dusk Commander crashes, it writes a crash report to the same folder as the log, named `crash-<number>.log`. It contains the version, the error message and a backtrace. Crash reports are never sent anywhere. **Report a Bug…** offers to include a summary of the newest one from the last two weeks.

## Report a bug

Choose **Help → Report a Bug…** (palette: "Dusk Commander: Report a Bug…"). The dialog builds a bug report for GitHub and shows you exactly what it adds.

![The Report a Bug dialog with a title, three checkboxes and a preview of the text it adds](../../ui-snapshots/baselines/bug-report--dialog.png)

1. Type a short title, such as "Copy stops at 99%".
2. Choose what to include:
   - **Mac and app versions** (on): the Dusk Commander version, the macOS version and build, the Mac model and its processor type, and the amount of memory.
   - **Recent warnings and errors from the log** (off): the newest warning and error lines, up to 30. It appears only when the log has some.
   - **Summary of the crash on** a date (on): the error message and the steps in Dusk Commander's own code from the newest crash report of the last two weeks. It appears only when there is one.
3. Read the preview under "Added below what you write on GitHub". Your home folder is written as `~`.
4. Click **Open GitHub**.

Your browser opens a new issue for Dusk Commander on GitHub, labelled `bug`. It has your title, headings for what happened, the steps to reproduce and what you expected, and the text from the preview. Fill in the headings, add a screenshot if it helps, and submit the issue there. You need a GitHub account to submit it. Very long text is shortened to fit in the link, with a note saying so.

Dusk Commander sends nothing itself. If you close the browser page, nothing is filed.

## FAQ

### How do I go back to the default settings?

Quit Dusk Commander, move `~/.config/duskc/config.toml` to the Trash, and open Dusk Commander again. It starts with the defaults and shows the welcome sheet, as on the first launch. Remove `keymap.toml` too if you want the profile's shortcuts without your changes.

### How do I see the welcome sheet again?

Choose **Help → Welcome to Dusk Commander**. Going through it writes the keyboard profile and start folders it shows to `config.toml`.

### Installing the duskc command failed. Can I try again?

Yes. Choose **Dusk Commander → Install Command Line Tool…**. macOS asks for an administrator password to add the link in `/usr/local/bin`.
