# The terminal and the drawer

The drawer at the bottom of the window holds the transfer queue, recent errors, the output of commands you run, and terminal tabs. This page covers the drawer, the embedded terminal and how it keeps in step with the file pane, the output of commands, opening a folder in another terminal app, and adding your own commands.

## Open the drawer

Press `` ⌃` `` ("Terminal: Show/Hide Terminal", or **View → Show Terminal**) to open the drawer. It opens on the command output you were last looking at, otherwise on a terminal, starting one in the active pane's folder if none is open, and puts the focus in it. Press `` ⌃` `` again while the terminal has the focus to close the drawer and go back to the pane. To see
transfers and errors instead, click the task pill or choose "View: Show/Hide Tasks".

Drag the drawer's top edge to make it taller or shorter.

The tabs along the top of the drawer are, from left to right:

- **Tasks**: the transfer queue and recent errors
- one tab for each command run (see [Follow a command's output](#follow-a-commands-output))
- one tab for each terminal, then **+** for a new one

### Tasks and errors

The **Tasks** tab lists copies, moves and deletions with their progress, where you can pause, resume or cancel them and retry a failed item. Next to it, **Recent errors** lists what went wrong, with **Clear** to empty the list. When an error comes from missing Full Disk Access, **Open Privacy Settings** takes you to the right place in System Settings. See [Files](files.md) for how transfers work.

While something runs or an error is waiting, the pane footer shows a pill such as "2 tasks · 40%" or "⚠ 1 error". Click it to open the drawer.

## Use the embedded terminal

A terminal tab runs your shell in the drawer, in the folder of the active pane.

- Press `` ⌃` `` to show the drawer's terminal.
- Press `` ⌃⇧` `` ("Terminal: New Terminal Here", or click **+**) to open another tab in the active pane's folder. If the pane doesn't show a folder on this Mac (a server, an archive, the Git or Docker view), the terminal starts in your home folder.

The shell starts as a login shell, as Terminal does, so it reads the same startup files. To use a different shell than your login shell, set **Shell** (`terminal.shell`) to its full path. **Text size** (`terminal.font_size`) and **Scrollback** (`terminal.scrollback`, the number of lines kept above the screen) are in the same section of Settings. Programs see `TERM=xterm-256color` with true color.

Up to 12 terminal tabs can be open. When you open another, the oldest tab whose shell has ended is closed to make room; if every shell is still running, a message asks you to close one first.

### Type and copy

Every key goes to the shell, except shortcuts with `⌘`. `⇥` completes in the shell instead of switching panes. Option with a letter types the character macOS gives it (`⌥E` starts an accent), as in Terminal's default setup.

| Keys | What they do |
|---|---|
| `⌘C` | Copy the selected text |
| `⌘V` | Paste. Shells that support it, zsh among them, receive several lines as one paste and don't run them one by one. |
| `⌘W` | Close the terminal tab |
| `⇧⇞` `⇧⇟` | Scroll the scrollback by a page |

Select text by dragging; double-click selects a word and triple-click a line. The scroll wheel and trackpad scroll the scrollback. In full-screen programs such as `less` and `vim`, scrolling moves through the program instead, as in Terminal.

A program in the terminal can put text on the clipboard (OSC 52) while the terminal has the focus. No program can read the clipboard.

"Terminal: Clear" (**View → Clear Terminal**) clears the screen and the scrollback.

### Tabs and closing

A terminal's tab shows the title its program set, otherwise the folder's name. A dot marks a tab in which a program is running. When the shell ends, the tab shows ✓ (exit code 0) or ✕, the header says "Ended", and **New Shell Here** starts a new shell in the same folder.

Closing a tab ends its shell. If a program other than the shell is running in it, Dusk Commander asks first: click **Keep** to leave it, or **Close Anyway** to end it. Quitting Dusk Commander ends every terminal and the programs in them without asking.

## Keep the terminal and the pane in the same folder

With **Follow the file pane** (`terminal.follow_pane`) on, which is the default, the terminal and a file pane move together. The terminal pairs with the file pane that last had the focus.

- **The pane follows the shell.** When you `cd` in the shell, the pane opens the same folder.
- **The shell follows the pane, carefully.** When you open another folder in the pane, Dusk Commander types a `cd` into the shell only if the shell is waiting at its prompt with nothing typed. It never types into a running program or into a command you are writing.
- **Otherwise it offers.** When the two folders differ and the shell isn't free, the terminal's header shows **Go to Pane Folder**. Click it to clear what you typed and `cd` to the pane's folder. The button doesn't appear while a program is running.

With the setting off, neither moves on its own. The header then also shows **Show in Pane**, which opens the shell's folder in the pane.

Following applies to the terminal shown in the drawer, and only to folders on this Mac. Terminal tabs that run a project task or a container shell don't follow.

### How Dusk Commander knows where the shell is

For zsh, Dusk Commander loads a small file before your own `.zshenv` that reports each prompt and the current folder (OSC 133 and OSC 7). Your configuration is read as usual after it. Turn this off with **zsh integration** (`terminal.shell_integration`).

Other shells, and zsh without the integration, still work. Shells that report their folder with OSC 7 are followed as they change. For the rest, Dusk Commander checks the shell's folder twice a second while its tab is shown, and checks whether a program is running before it types a `cd`.

## Follow a command's output

Tasks you run from the [Scripts view](projects.md#run-a-projects-tasks) with `↩` and your [own commands](#add-your-own-commands) run without a terminal. Their output streams into a tab of the drawer, one tab per run. Docker's Compose Up and Compose Down use the same tabs; see [Docker](docker.md).

The tab's mark shows the state: a dot while it runs, ✓ when it finished with exit code 0, ✕ when it failed. The header shows the command's name, its folder and its status, such as "Running · 12 s", "Finished in 3.1 s", "Exit code 1 after 4.0 s" or "Stopped after 8.2 s".

- Lines the command wrote to its error output are shown in amber. Color codes are removed.
- The view follows new output while you are at the end. Scroll up to read, and it stays put.
- The last 20,000 lines of a run are kept; a note says how many earlier ones were dropped.
- **Run Again** starts the same command in the same folder.
- Close a run's tab with its ×. Closing a tab whose command still runs stops it.
- Up to 8 runs are kept. When a ninth starts, the oldest finished run is closed.

### Stop a command

Press `⌘.` ("Run: Stop Command", or **Stop ⌘.** in the header) to stop the run shown in the drawer, or the most recent one still running. Dusk Commander asks the command and every process it started to quit (`SIGTERM`), and forces them to quit (`SIGKILL`) three seconds later if they haven't.

### Commands that wait for input

A command in this tab can't read from the keyboard. If it stops with an unfinished line, such as `Password:` or `Continue? [y/N]`, the tab shows "Waiting for input?" with **Open Terminal Here**. Stop the command, open the terminal, and run it there. For project tasks, `⌘↩` in the Scripts view runs a task in a terminal tab from the start.

## Open a folder in another terminal app

Press `⌘K T` ("Terminal: Open in External Terminal", or **File → Open in Terminal**) to open your terminal app in the active pane's folder. Inside an archive, the terminal opens in the folder that holds the archive. Servers and container folders can't be opened this way.

Choose the app in **External terminal** (`terminal.app`):

| App | `config.toml` value |
|---|---|
| Terminal | `"terminal"` (the default) |
| iTerm2 | `"iterm2"` |
| Ghostty | `"ghostty"` |
| WezTerm | `"wezterm"` |
| Alacritty | `"alacritty"` |
| kitty | `"kitty"` |

Ghostty, WezTerm, Alacritty and kitty open a new window of their own each time. If the app isn't installed, a message says so.

## Add your own commands

Commands you define in `config.toml` appear in the Command Palette (`⇧⌘P`) as "Run: <name>". They run with the active pane's folder, selection and cursor, and their output goes to a [drawer tab](#follow-a-commands-output).

Add each one as a `[[commands]]` table. Open the file with "Dusk Commander: Open config.toml", or with **Edit in config.toml** in Settings, where the commands are listed. Changes apply when you save the file.

```toml
[[commands]]
name = "Open in VS Code"
argv = ["/usr/local/bin/code", "{selected_files}"]

[[commands]]
name = "Compare with other pane"
argv = ["/usr/bin/diff", "-ru", "{file}", "{target_dir}"]

[[commands]]
name = "Largest files"
shell = true
run = "du -sh {selected_files} | sort -h"
```

### Placeholders

| Placeholder | Stands for |
|---|---|
| `{dir}` | The folder shown in the active pane |
| `{target_dir}` | The folder shown in the other pane |
| `{selected_files}` | The selected items, or the item under the cursor if nothing is selected |
| `{file}` | The item under the cursor |
| `{name}` | The file name of the item under the cursor |

Placeholders stand for files on this Mac only. On a server or in an archive, the command doesn't run and a message says why. If a placeholder has no value, for example `{target_dir}` while the other pane shows a server, nothing runs. A misspelled placeholder such as `{selected}` is an error, so a typo never runs a command with a missing argument.

### argv commands

`argv` lists the program and its arguments. Each element becomes one argument, and a placeholder never becomes shell text: a file named `x; rm -rf ~` stays one harmless argument. `{selected_files}` becomes one argument per item, and an element that contains it repeats for each item, so `"--file={selected_files}"` gives `--file=a.txt --file=b.txt`.

### Shell commands

For pipes and redirection, set `shell = true` and write the command in `run`. It runs with `/bin/sh -c`. Every value a placeholder puts in is wrapped in single quotes, so names with spaces, quotes or semicolons stay single words. `{selected_files}` becomes one quoted word per item.

### Where commands run

A command runs in the active pane's folder, or your home folder if the pane doesn't show a folder on this Mac. It can't read from the keyboard.

Commands start with Dusk Commander's own environment, not your shell's. When you open Dusk Commander from the Dock or Finder, `PATH` holds only the system folders, so give the full path of programs installed elsewhere, such as `/opt/homebrew/bin/rg`. (Project tasks in the Scripts view are different: they run through your login shell.)

## Settings and shortcuts

The terminal's settings are listed in [Settings](../reference/settings.md#terminal--agents). The drawer's keys are in [Keyboard shortcuts](../reference/keyboard-shortcuts.md#terminal-drawer); to change them, see [Customizing](customizing.md).
