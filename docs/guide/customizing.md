# Customizing

Dusk Commander keeps its settings in plain text files in `~/.config/duskc/`. This page covers the Settings window that edits them, the files themselves, keyboard profiles and your own shortcuts, themes, and the app icon. Every setting is listed in [Settings](../reference/settings.md), and every shortcut in [Keyboard shortcuts](../reference/keyboard-shortcuts.md).

## The Settings window

Press `⌘,` to open the Settings window, or choose **Dusk Commander → Settings…**. It opens as its own window beside the main one. If it's already open, `⌘,` brings it forward. Press `⌘W` to close it.

The sidebar lists the sections: General, Panes & Columns, File Operations, Keyboard, Archives, Search, AI & Context, Terminal & Agents, Docker, Git, Projects, Connections and Advanced. Each setting shows its name, a one-line description, its control, and its key in `config.toml` in small monospaced text.

### Find a setting

Type in the search field at the top of the sidebar. It matches setting names, descriptions and `config.toml` keys, and shows every match grouped by section. Click a section in the sidebar to clear the search.

### How changes are saved

There is no Save button. A switch or a choice is written to `config.toml` the moment you click it. A text or number field is written once you pause typing. Numbers must be whole numbers, and lists are comma-separated.

Dusk Commander changes only the one value in the file. Your comments, the order of keys and the spacing stay as you wrote them. If `config.toml` doesn't exist yet, it is created from a commented template first.

If a change can't be written, the window says why in red at the top. This happens when `config.toml` has a syntax error (fix the file first), or when the new value isn't one the file accepts.

When you edit `config.toml` by hand, the open Settings window updates as soon as the file is saved. Problems in your configuration files appear in a yellow box at the top of the window.

### Settings you edit in the file

A few things show in the window as read-only lists, because they are tables in `config.toml`:

- **Custom commands** (`[[commands]]`), in Terminal & Agents.
- **Danger locations** (`[ssh.hosts.<name>]` with `danger = true`), in Connections.
- **Danger engines** (`[docker.contexts.<name>]` with `danger = true`), in Docker.

The template that Dusk Commander writes on first launch has commented examples of each. Shortcuts and themes also live in their own files; the Keyboard and General sections have buttons that open them.

### Locked rows

Some rows have a lock and no control. They state rules that are built in and can't be turned off, such as "Permanent delete always asks", "Git is read-only" and "No telemetry". They are there so you can see that the behaviour is deliberate. [Safety and privacy](safety-and-privacy.md) explains each one.

## config.toml

The configuration folder is `~/.config/duskc/`. It holds:

- `config.toml`: every setting in the Settings window.
- `keymap.toml`: your own shortcuts (see [Shortcuts](#shortcuts)).
- `themes/`: your own themes (see [Themes](#themes)).

To open `config.toml` in your text editor, choose **Help → Open config.toml** or the palette command "Dusk Commander: Open config.toml". Settings → Advanced has the same button and shows the folder's path. The file opens in the app macOS uses for `.toml` files, or in your default text editor if there is none.

### Changes apply when you save

Dusk Commander watches the configuration folder and its `themes` folder. When you save a file there, it reads the folder again and applies the result to every window: settings, shortcuts and the theme. You don't need to restart. The one exception is **Log level** (`advanced.log_level`), which applies at the next launch.

If a change doesn't seem to arrive, choose **Help → Reload Configuration** ("Dusk Commander: Reload Configuration") to read the files again right away.

### When a file has an error

A file with a syntax error, or a value of the wrong type, is not applied. Dusk Commander keeps using the last version of that file that worked, and shows a yellow banner at the top of the main window:

> A configuration file has an error. Dusk Commander keeps using the last valid settings until it's fixed.

Below it are the file name, the line number when it's known, and the message. Click **Open config.toml** to fix it, or **Dismiss** to hide the banner until the configuration changes again. The banner shows up to four problems; the Settings window lists all of them.

If the file already has an error when Dusk Commander starts, there is no earlier version to fall back on, and the built-in defaults are used until you fix it.

Smaller problems don't stop the file from loading. The banner then reads "Some settings were ignored." and names each one. This covers:

- a key Dusk Commander doesn't know, such as a misspelled setting, which is ignored;
- a theme name in `general.light_theme` or `general.dark_theme` that no theme has, in which case the built-in theme is used;
- a missing `schema_version` line.

### schema_version

Each configuration file starts with `schema_version = 1`. It records which version of the file format the file was written for.

- Without the line, the file loads with a warning asking you to add it.
- A file from a newer Dusk Commander, with a higher number, is not applied. Its error says the file comes from a newer version.
- A file from an older format will be converted when it's read, with a notice, and the file on disk is left alone. Version 1 is the only format so far.

## Keyboard profiles

A profile is a complete set of built-in shortcuts. Choose one in Settings → Keyboard → **Keyboard profile** (`keymap.profile`), or in the second step of the welcome sheet. All three share the same base: `⇧⌘P` for the Command Palette, `⌘C` and `⌘V` for files, `⌘⌫` to move to the Trash, `F5` to copy to the other pane, `⌘K` two-step shortcuts, and the rest.

- **macOS** (`default-macos`) is the base set alone. Typing a letter in a file pane starts filtering the folder (Quick Select).
- **Commander (F-keys)** (`commander-fn`) adds keys from classic two-pane file managers: `F3` previews in the other pane, `F4` opens, `⌃R` reloads, and `⌥F1` switches panes.
- **Vim** (`vim-modal`) adds single-letter keys in file panes and in the Detail tab: `J` and `K` to move, `H` and `L` to go out and in, `G G` and `⇧G` for first and last, `Y Y` to copy, `P` to paste, `D D` to move to the Trash, `Q` to close a preview. Typing in a folder doesn't filter it in this profile; press `/` or `⌘F` instead.

**Type to filter** (`keymap.type_to_filter`) turns filtering by typing off in the first two profiles. The key bar at the bottom of the window always shows the current profile's shortcuts.

The full lists, per profile, are in [Keyboard shortcuts](../reference/keyboard-shortcuts.md).

## Shortcuts

To change single shortcuts, edit `keymap.toml`. Your entries apply on top of the profile you chose. Choose **Help → Open keymap.toml**, or click **Open keymap.toml** in Settings → Keyboard. If the file doesn't exist yet, it is created with comments that explain the format.

```toml
schema_version = 1

[Workspace]
"cmd-k shift-g" = "OpenInGitApp"   # add a shortcut
"cmd-k j" = "FrecencyJump"

[FilePane]
"cmd-k r" = "Reload"
"cmd-r" = false                    # remove a built-in shortcut
```

Save the file and the new shortcuts work at once.

### Contexts

Each table names the part of the window where its shortcuts work. A shortcut in `[FilePane]` does nothing in the Git view.

| Context | Where |
|---|---|
| `Workspace` (or `Global`) | Anywhere in the main window |
| `FilePane` (or `Pane`) | A file pane |
| `QuickSelect` | The filter field of a file pane |
| `Detail` | The Detail tab: preview, diff, info |
| `DirCompare` | Folder compare |
| `Git` | The Git view |
| `Docker` | The Docker view |
| `DockerLogFilter` | The filter field of a container log |
| `AiConfig` | The AI Config Inspector |
| `Scripts` | The Scripts view |
| `Packages` | The Dependencies, Homebrew, Cleanup and Ports views |
| `Terminal` | The terminal in the drawer |
| `Palette` | The Command Palette and other pickers |
| `Modal` | Dialogs |
| `TextInput` | Text fields |

[Keyboard shortcuts](../reference/keyboard-shortcuts.md) gives the context of each group of shortcuts.

### Action names

The value is an action name such as `Reload` or `OpenInGitApp`, not the label the palette shows. Every action name is listed in the "Action name" column of [Commands](../reference/commands.md) and [Keyboard shortcuts](../reference/keyboard-shortcuts.md). Typing an action name in the Command Palette also finds its command.

### Writing a chord

- Modifiers are `cmd`, `ctrl`, `alt` and `shift`, joined to the key with `-`: `"cmd-shift-p"`. `Cmd+Shift+P`, `command`, `control`, `opt` and `option` are accepted too, in any letter case.
- Name special keys by their names: `enter`, `escape`, `tab`, `space`, `backspace`, `delete`, `up`, `down`, `left`, `right`, `home`, `end`, `pageup`, `pagedown`, `f1` to `f12`.
- Two steps are separated by a space: `"cmd-k r"` means press `⌘K`, release, then press `R`. Steps don't need a modifier; the Vim profile's `"g g"` is two presses of `G`.

A shortcut you add replaces the profile's shortcut on the same chord in that context.

### Remove a shortcut

Set the chord to `false` in the context where the profile binds it. The chord then does nothing there.

```toml
[FilePane]
"cmd-r" = false
```

### When an entry is skipped

Dusk Commander checks every entry when it loads the file. An entry it can't use is skipped and the rest still apply. Entries are skipped when:

- the context isn't one of the names above;
- the chord can't be read;
- the chord is one that macOS reserves (listed under [Shortcuts that keep their macOS meaning](../reference/keyboard-shortcuts.md#shortcuts-that-keep-their-macos-meaning)), such as `⌘Q` or `⌘H`;
- the action name doesn't exist;
- the value is neither an action name nor `false`.

Skipped entries are named in the yellow banner at the top of the main window, each starting with `keymap.toml:`. Settings → Keyboard shows how many overrides were applied and lists each skipped one with its reason.

A syntax error in `keymap.toml` works like one in `config.toml`: the file isn't applied, and your previous shortcuts stay until it's fixed.

## Themes

Dusk Commander has a light theme and a dark theme in use at any time. **Appearance** (`general.appearance`) decides which one shows: **Match macOS** switches with the system, or choose **Light** or **Dark** to stay on one. Pick the theme for each in Settings → General → **Light theme** (`general.light_theme`) and **Dark theme** (`general.dark_theme`).

![Dusk Commander in the Dusk Light theme, with a text file previewed in the right pane](../../ui-snapshots/baselines/light--preview.png)

The built-in themes are:

- Light: Dusk Light (the default), Paper, Mint, High Contrast Light.
- Dark: Dusk Dark (the default), Graphite, Midnight, Forest, High Contrast Dark.

### Make your own theme

1. Choose **Help → Open Themes Folder**, or click **Open Themes Folder** in Settings → General. The `themes` folder is created if needed.
2. Add a file ending in `.toml`, for example `sepia.toml`.
3. Save it. The theme appears in the Light theme or Dark theme list, depending on its `appearance`.

```toml
# Warm paper with a brick-red accent.
schema_version = 1
name = "Sepia"
appearance = "light"     # or "dark"

[colors]
pane_bg = "#FBF6EC"
window_bg = "#EFE6D6"
text = "#2E2418"
accent = "#B4472C"
marked_bg = "#B4472C24"
folder = "#C9873A"
```

A theme starts from Dusk Light or Dusk Dark, matching its `appearance`, and changes only the colors it lists. Colors are written `"#RRGGBB"`, or `"#RRGGBBAA"` with transparency. Edits apply when you save the file.

A theme file with the same `name` as a built-in theme replaces it. An unknown color name or a color that can't be read is skipped with a warning, and the rest of the theme still loads. A file that can't be read as TOML, or lacks `name` or `appearance`, is not loaded; if it loaded earlier, that version stays until you fix it.

### Color names

| Group | Colors |
|---|---|
| Window and panes | `window_bg`, `titlebar_bg`, `pane_bg`, `chrome_bg`, `tab_active_bg`, `border`, `separator` |
| Text | `text`, `text_secondary`, `text_tertiary` |
| Cursor and selection | `accent`, `on_accent`, `cursor_inactive_bg`, `marked_text`, `marked_bg`, `hover_bg` |
| Icons | `folder`, `file` |
| Banners and states | `warning_bg`, `warning_border`, `warning_text`, `danger`, `success` |
| Details | `key_bg` (key caps in hints), `overlay` (dimming behind dialogs), `shadow` |
| Code | `syntax_keyword`, `syntax_string`, `syntax_number`, `syntax_comment`, `syntax_function`, `syntax_type`, `syntax_property`, `syntax_punctuation` |
| Terminal | `terminal_selection`, `ansi_black`, `ansi_red`, `ansi_green`, `ansi_yellow`, `ansi_blue`, `ansi_magenta`, `ansi_cyan`, `ansi_white`, and the same eight as `ansi_bright_black` to `ansi_bright_white` |

`accent` colors the cursor row, the focus ring and primary buttons; `on_accent` is the text on top of it. `marked_text` and `marked_bg` color selected rows. `danger` is used for destructive actions, errors and the header of [danger locations](remote-and-archives.md).

## App icon

Settings → General → **App icon** (`general.app_icon`) changes the icon in the Dock while Dusk Commander runs. Pick one from the grid. **Icon version** (`general.app_icon_style`) chooses its light or dark version, or **Match Appearance** to follow the app's appearance.

The icon in Finder, and in the Dock while Dusk Commander isn't running, is always the one the app was built with (Obsidian).

## Open the files from the Help menu

The Help menu has an item for each file, and each is also in the Command Palette:

| Help menu | Palette command |
|---|---|
| **Open config.toml** | "Dusk Commander: Open config.toml" |
| **Open keymap.toml** | "Dusk Commander: Open keymap.toml" |
| **Open Themes Folder** | "Dusk Commander: Open Themes Folder" |
| **Reload Configuration** | "Dusk Commander: Reload Configuration" |
| **Welcome to Dusk Commander** | "Dusk Commander: Show Welcome" |

**Welcome to Dusk Commander** shows the welcome sheet again, with its Full Disk Access, keyboard profile and start-location steps. Going through it writes the profile and start folders it shows to `config.toml`, as on first launch. It starts from the defaults (the macOS profile and your home folder), not from your current settings, so pick your profile again before you finish.
