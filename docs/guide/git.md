# Git

In a folder that belongs to a Git repository, Dusk Commander shows the branch and which files changed, and it can list the changes and history of the repository with their diffs. It only reads: committing, pushing and every other change to a repository happen in your own Git app, which Dusk Commander can open for you.

Git features work in folders on your Mac. Folders on servers, in archives and in containers show no Git status.

## See the branch and changed files

When the folder shown is inside a repository, the path bar has a Git badge:

- the branch, such as `⎇ main`, or `HEAD 3f2a1c9` when no branch is checked out,
- `↑2` and `↓1` when the branch is ahead of or behind the branch it tracks,
- `*` when anything has changed,
- the operation in progress, in red, such as `Merging`, `Rebasing`, `Cherry-picking`, `Reverting` or `Bisecting`.

Click the badge to open the [Changes view](#review-changes).

Ahead and behind are counted against what your Git tools last fetched; Dusk Commander never fetches. The status bar says how old that is, for example `origin/main (fetched 2 h ago)`, or `never fetched`.

### Letters on changed files

Changed items get a letter at the end of their name, in colour:

| Letter | Meaning |
|---|---|
| `M` | Modified |
| `A` | Added |
| `D` | Deleted |
| `R` | Renamed |
| `T` | Type changed (for example a file that became a symlink) |
| `?` | Untracked |
| `U` | Conflicted |
| `!` | Ignored, shown only when **Mark ignored files** is on |

A folder with changes somewhere inside gets a dot `●`, coloured by the most serious change in it. When a file is both staged and changed again, a conflict wins, then the unstaged change. Everything inside an untracked or ignored folder shares the folder's mark.

To see the state as words, add the **Git Status** column: Settings → Panes & Columns → **Columns** (`panes.columns`, value `"git"`). It reads "Modified", "Untracked", or "Modified inside" for folders.

Get Info (`⌘I`, or `I` in a preview) also has a Git section for the item: the branch and what it tracks, whether the item is staged or not, and the last commit that changed it.

### When status updates, and when it's skipped

Status is read after each listing, and again whenever the repository's `.git` folder changes, for example after a commit, a checkout or staging in your Git app. Changes inside `.git` never reload the folder itself.

In very large repositories, status is skipped: with more tracked files than **Status limit** (`git.status_limit`, 200,000 by default), the badge shows only the branch, and the status bar says "Git status off: … above the Git status limit".

Turn Git status off altogether with **Show Git status** (`git.status`). See [Settings](../reference/settings.md#git).

## Show only changed files

Press `⌘K M` ("Git: Show Changed Files Only") to narrow the current tab to changed items and folders with changes inside. The status bar says "Changed files only" while it's on. Press `⌘K M` again to show everything.

It applies to one tab, and only in a folder inside a repository.

## Review changes

Press `⌘K G` ("Git: Show Changes") to open the Changes view in the active pane. It lists everything that differs from the last commit, in groups:

- **Conflicted**, during a merge or rebase,
- **Staged**,
- **Unstaged**,
- **Untracked**.

Each row shows the change letter, the file name, its folder (with `← old path` for a rename) and the kind of change. The header shows the branch with ahead and behind, an operation in progress, and how many stashes there are.

![The Changes view with a lockfile diff in the other pane](../../ui-snapshots/baselines/git--changes.png)

The view refreshes when the repository's `.git` folder changes. Edits to files in the working tree show after `⌘R`.

| Key | Action |
|---|---|
| `↑` `↓` (or `K` `J`) | Move between changes |
| `↖` `↘` `⇞` `⇟` | First, last, page up, page down |
| `↩` | Close the view and show the file in its folder, with the cursor on it |
| `Space` | Mark the change (and move down) |
| `F5` | Copy the marked changes (or the one under the cursor) to the other pane |
| `D` | Show the diff again after closing it |
| `→` or `2` | Switch to History |
| `⌘R` | Read status again |
| `⎋` | Close the view |

Marked changes are files in the working tree, so `⇧⌘C` (Copy as LLM Context) works on them too. Deleted files are left out, since there's nothing to copy.

### The diff

The diff of the change under the cursor opens in a Detail tab over the other pane, and follows the cursor. It's side by side, with the two versions named above it: HEAD and staged for a staged change, staged and working tree for an unstaged one. Unchanged lines are folded; click **Show all lines** to see the whole file.

Binary files and files over 4 MB only say that they differ. An untracked folder has no diff; press `↩` to open it.

Close the Detail tab with `⎋` in it, or the ✕ in its header. Transfers from the Changes view still go to the folder under the Detail tab.

### `.env` files

Files whose names start or end with `.env` (`.env`, `.env.local`, `prod.env`, `.envrc`) never show their values in a diff. Instead you see which keys changed, which exist on one side only, and which are the same. Click **Show values** to see the values of this diff, once; they're hidden again for the next one.

### Lockfiles

For lockfiles, the diff starts with a summary of the packages that changed instead of thousands of lines: `~` changed with old and new version, `+` added, `−` removed. Click **Raw diff** for the line diff, and **Package summary** to go back.

This works for `package-lock.json`, `npm-shrinkwrap.json`, `pnpm-lock.yaml`, `yarn.lock`, `bun.lock`, `Cargo.lock` and `Brewfile.lock.json`.

## Browse history

Press `⌘K H` ("Git: Show History") for the History view, or press `2` or `→` in the Changes view. It lists the commits reachable from the commit checked out (HEAD), newest first: short id, the branches and tags pointing at the commit, the first line of the message, the author and how long ago. The newest 5,000 commits are listed.

![History with a commit's details in the other pane](../../ui-snapshots/baselines/git--commit.png)

| Key | Action |
|---|---|
| `↑` `↓` (or `K` `J`) | Move between commits |
| `↩` | Browse the commit's files in a new tab in this pane |
| `⇧↩` | Browse the commit's files in a new tab in the other pane |
| `D` | Show the commit details again after closing them |
| `←` or `1` | Switch to Changes |
| `⌘R` | Read the history again |
| `⎋` | Close the view |

### Commit details

The commit under the cursor opens in a Detail tab over the other pane: its full message, id, author with email, date, committer when different, and parents. A merge is compared with its first parent, and the details say so.

Below are the files the commit changed, with lines added and removed. Click a file to jump to its diff. Each file's diff follows, as a unified diff with three lines of context. `.env` files show only how many lines changed, never their content. Lockfiles show their package summary, with **Show raw diff** below it. Files over 2 MB, and binary files, show only their sizes. The first 2,000 files of a very large commit are shown.

### Browse a commit's files

Press `↩` on a commit to open its tree as a folder in a new tab. It's the repository exactly as it was in that commit, read from Git's object database: nothing is checked out and nothing on disk changes. Every item shows the commit's date as its modification date. Press `⌘W` to close the tab and return to History.

The tree is read-only. You can preview, compare and copy items out with `F5`. `⇧↩` opens it in the other pane instead, which closes the Detail tab there; that's the quickest way to compare a commit with your working tree using Compare Folders (`⌘K C`).

## Branches and worktrees

"Git: Branches…" lists local branches (the current one first) and then remote ones, with ahead and behind for branches that track another, the last commit's message, and how long ago it was made. Choose one to browse its files as a read-only tree, like a commit in History. The tree stays at the commit the branch pointed to when you opened it, even if the branch moves later.

"Git: Worktrees…" lists the repository's worktrees with their branches. Choose one to open its folder. Worktrees whose folder no longer exists are marked "missing".

Both are in the Git menu as well. Neither creates, switches or deletes anything.

## Open the repository in your Git app

"Git: Open in Git App" (also in the Git menu) opens the current repository in your Git client, where you commit, push and make other changes.

By default Dusk Commander uses the first of these that is installed: Fork, Tower, Sublime Merge, GitHub Desktop, GitKraken, Sourcetree. To choose another, set **Git app** (`git.app`) to the command to run, with `{repo}` where the repository folder goes. For example:

```toml
[git]
app = ["open", "-a", "Fork", "{repo}"]
```

Each item is one argument; nothing goes through a shell. It works with Git status off too.

## What Dusk Commander never does to a repository

Dusk Commander reads repositories and never changes them. It doesn't:

- stage, unstage, commit, discard, stash or reset,
- check out, switch, create or delete branches, tags or worktrees,
- fetch, pull or push, or contact a remote in any other way,
- change the repository's configuration,
- write `.git/index`, not even to refresh it while reading status,
- create objects or refs.

This is always on and isn't a setting. Trees of commits and branches are read-only file systems. Files in the working tree are ordinary files: copying, renaming or deleting them works as in any folder, and Git sees those changes as you'd expect.
