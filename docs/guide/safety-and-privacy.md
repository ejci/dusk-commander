# Safety and privacy

Some things Dusk Commander does not do, and some things it always asks about first. None of these rules can be turned off in settings. This page lists them, says where Dusk Commander keeps its own files, and explains what Full Disk Access is used for. Most of the rules also appear as locked rows in the Settings window (`⌘,`), next to the settings they relate to.

## Nothing leaves your Mac on its own

Dusk Commander has no telemetry. It doesn't collect usage data, check for updates, or contact any server of its own.

It uses the network only for things you start:

- opening an `sftp://` location, through your own `ssh`;
- a Docker engine reached over SSH;
- a registry check in the Dependencies view, which runs only when you press `O` there. It looks up newer versions on the npm registry or crates.io for that one project.
- **Help → Report a Bug…**, which opens a page in your browser (see below).

Git status, history and branches are read from the repository on disk. Dusk Commander never fetches. Homebrew packages are read from Homebrew's own files, and `brew` is never run.

## Crash reports stay on your Mac

If Dusk Commander crashes, it writes a crash report next to its log in `~/Library/Logs/Dusk Commander/`. The report is never sent anywhere. Only your user account can read it.

## Report a Bug sends nothing itself

**Help → Report a Bug…** opens a dialog that shows exactly what it would add to a bug report. When you click **Open GitHub**, your browser opens a new-issue page for Dusk Commander on GitHub with that text filled in. Nothing is submitted until you read it, edit it if you like, and submit it there yourself. Your home folder is written as `~` throughout. [Troubleshooting](troubleshooting.md#report-a-bug) describes the dialog.

## Destructive actions ask first

- **Move to Trash** (`⌘⌫` or `F8`) doesn't ask, because the items can be put back.
- **Delete Immediately…** (`⌥⌘⌫` or `⇧F8`) always shows a confirmation that says it can't be undone.
- On a volume without a Trash, such as an SFTP server, Move to Trash asks too, and says that the items will be deleted immediately.
- Removing a container, moving build folders to the Trash in the Cleanup view, and stopping a process in the Ports view all ask first. A process is asked to quit; it's forced to quit only if you confirm a second time.

### Danger locations

You can mark an SSH host or a Docker engine as dangerous in `config.toml`, for example a production server:

```toml
[ssh.hosts.prod]
danger = true

[docker.contexts.prod]
danger = true
```

Panes on a danger location get a red header. Deleting there, moving items off it, or copying or moving items onto it asks you to type the host or engine name before it goes ahead. See [Remote locations and archives](remote-and-archives.md) and [Docker](docker.md).

## The Trash and Undo

Items you delete on this Mac's disks go to the Trash. Dusk Commander records where each one came from, so **Edit → Undo** (`⌘Z`) can put it back. Undo also reverses renames, moves and copies on this Mac's disks; a copy or a new folder is undone by moving it to the Trash. **Edit → Redo** (`⇧⌘Z`) does an undone action again.

Undo works only on this Mac's disks. It can't reverse a permanent delete, or an operation on a server, an archive or a container. Dialogs for those operations say so.

When a copy or move replaces an existing item, the old item goes to the Trash rather than being deleted, so Undo can restore it. On a volume without a Trash, such as an SFTP server, the replaced item is deleted; you have already chosen to replace it in the conflict dialog.

## Git is read-only

Dusk Commander never changes a repository. It doesn't stage, commit, discard, fetch, push, switch branches, stash, or change Git's configuration. Reading the status doesn't rewrite `.git/index`. To make a change, use **Git → Open in Git App**, which opens the repository in the Git app you set. See [Git](git.md).

## Package managers

- Opening a folder never runs a package manager. The project badge and the Dependencies view are read from manifests, lockfiles and toolchain files.
- A task in the Scripts view runs only when you pick it and press `↩`.
- Installing, updating or removing a package is never run by Dusk Commander. The command opens in a terminal tab, typed out and quoted, for you to read and run yourself.
- Manifests and lockfiles are never edited.

See [Projects](projects.md).

## Commands run without a shell

Custom commands, the SSH connection, `docker compose` and the other programs Dusk Commander starts get their arguments as a list. A file name can't be read as a shell command. If you set `shell = true` on a custom command, every value put into it is quoted for the shell.

## SSH keeps its own checks

Dusk Commander connects with the system's `ssh` and your `~/.ssh/config`. It never passes an option that weakens host-key checking. When a server's key is new, a dialog shows its fingerprint and asks you to trust it; `ssh` then adds it to `known_hosts`, as it would in Terminal. A changed key makes the connection fail, as it does in Terminal. Docker engines reached over SSH are checked the same strict way.

## Passwords and secrets

- SSH passwords and key passphrases go straight to `ssh` and are wiped from memory after use. Dusk Commander never stores them.
- An archive password is kept in memory while that archive is open and never saved.
- The log never contains passwords, passphrases or tokens. Messages from `ssh` are not logged either, because they can name hosts and users.

### Secrets stay out of LLM context

**Copy as LLM Context…** (`⇧⌘C`) leaves out secret files by default: `.env` files (but not templates such as `.env.example`), private keys and certificates, and credential files such as `.npmrc`, `.netrc` and `credentials.json`. You can include one for a single copy after a confirmation. With **Secret guard** (`ai.secret_guard`) on, the packed text is also scanned for keys and tokens, and you are offered to redact them before copying. See [AI](ai.md).

The AI Config Inspector masks values that may be secrets: environment variables and headers of MCP servers, URL query strings, and arguments that look like keys.

### .env values are hidden in diffs

Comparing two `.env` files shows which keys were added, removed or changed, with the values shown as `••••••`. Click **Show values** to see them. In a commit's diff, `.env` files show only how many lines changed, never their contents.

## iCloud files are never downloaded by a scan

Listing a folder, previewing it, measuring folder sizes, comparing and searching never download a file that is only in iCloud. Such files are skipped or counted by their size. A file is downloaded only when you open it, or when you choose **File → iCloud → Download Now**.

## Archives

Archives open read-only; Dusk Commander never changes one. To get files out, copy them to the other pane with `F5`. An archive with entries that would land outside its own folder, through `../` paths or symlinks, is refused.

## Docker images and volumes

Dusk Commander never pulls an image. Images and volumes open read-only: their files can be previewed, compared and copied out, but not changed.

## Full Disk Access is optional

macOS hides some folders from apps that don't have Full Disk Access: Mail, Messages, Safari, some of `~/Library`, and Time Machine's local snapshots. Without it, these folders show a notice in the pane, and everything else works.

If you grant it, Dusk Commander uses it only to read the folders you open. It doesn't index your disk in the background, and nothing it reads is sent anywhere. To grant it, click **Open Privacy Settings** in the notice or the welcome sheet, turn Dusk Commander on, then switch back. Dusk Commander checks again and reloads the protected folders.

## Where Dusk Commander keeps its files

| Folder | What's in it |
|---|---|
| `~/.config/duskc/` | `config.toml`, `keymap.toml` and the `themes` folder. See [Customizing](customizing.md). |
| `~/Library/Application Support/Dusk Commander/` | Your last session (`session.json`), the folders you visit for Jump (`visits.json`), the record of items moved to the Trash (`trash-log.tsv`), Copy as LLM Context preferences and recipes, and the zsh integration file for the drawer terminal. |
| `~/Library/Logs/Dusk Commander/` | The log, `duskc.log`, up to three older logs, and crash reports (`crash-<number>.log`). |
| `~/Library/Caches/Dusk Commander/` | Copies of archives found inside other archives, of files opened from archives and servers, and of Docker image layers. You can delete everything here at any time. |

If you installed the `duskc` command, there is also a link at `/usr/local/bin/duskc`.

The log, crash reports and the files Dusk Commander writes in `~/.config/duskc/` are readable only by your user account.
