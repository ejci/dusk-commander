# Keyboard shortcuts

<!-- Generated from the app's source by `DUSKC_UPDATE_DOCS=1 cargo test -p dusk_ui docs_reference`. Don't edit by hand. -->

Every shortcut of the built-in keyboard profiles, by where it works. Change the profile in Settings → Keyboard, and change single shortcuts in `keymap.toml` ([Customizing](../guide/customizing.md#shortcuts)) using the context and action names below.

F-keys need `fn` on most Mac keyboards unless *Use F1, F2, etc. keys as standard function keys* is on in System Settings → Keyboard; every F-key action also has another shortcut or a palette command.

Shortcuts written `⌘K G` are two steps: press `⌘K`, release, then press `G`.

## Default profile (`default-macos`)

### Anywhere in the window

`keymap.toml` context: `Workspace`

| Shortcut | Action | Action name |
|---|---|---|
| `⇥` | Pane: Switch to Other Pane | `SwitchPane` |
| `⌘U` | Pane: Swap Panes | `SwapPanes` |
| `` ⌃` `` | Terminal: Show/Hide Terminal | `ToggleDrawer` |
| `` ⌃⇧` `` | Terminal: New Terminal Here | `NewTerminal` |
| `⌘.` | Run: Stop Command | `StopRun` |
| `⇧⌘P` | Command palette | `CommandPalette` |
| `⇧⌘V` | View: Preview in Other Pane | `TogglePreview` |
| `⌘,` | Dusk Commander: Settings… | `OpenSettings` |
| `⌘P` | Go: Jump to Folder or File… | `FrecencyJump` |
| `⇧⌘G` | Go: Go to Location… | `GoToLocation` |
| `⌘Z` | Edit: Undo | `Undo` |
| `⇧⌘Z` | Edit: Redo | `Redo` |
| `⇧⌘F` | Search: Find in Files… | `ContentSearch` |
| `⌥⌘F` | Search: Find by Name (Spotlight)… | `FindByName` |
| `⇧⌘C` | AI: Copy as LLM Context… | `CopyAsContext` |
| `⌘K T` | Terminal: Open in External Terminal | `OpenInTerminal` |
| `⌘K N` | File: Batch Rename… | `BatchRenameItems` |
| `⌘K S` | View: Folder Sizes | `ToggleFolderSizes` |
| `⌘K F` | File: Compare Files | `CompareFiles` |
| `⌘K C` | File: Compare Folders | `CompareDirectories` |
| `⌘K D` | Docker: Open Docker View | `OpenDocker` |
| `⌘K O` | File: Open With… | `OpenWith` |
| `⌘K ⇧T` | File: Edit Tags… | `EditTags` |
| `⌘K M` | Git: Show Changed Files Only | `ToggleChangedFiles` |
| `⌘K G` | Git: Show Changes | `OpenGitChanges` |
| `⌘K H` | Git: Show History | `OpenGitHistory` |
| `⌘K I` | AI: Config Inspector | `OpenAiContext` |
| `⌘K P` | Project: Scripts | `OpenScripts` |
| `⌘K E` | Project: Dependencies | `OpenDependencies` |
| `⌘K B` | Homebrew: Installed Packages | `OpenHomebrew` |
| `⌘K X` | Project: Build-Folder Cleanup | `OpenCleanup` |
| `⌘K L` | Local Ports and Dev Servers | `OpenPorts` |
| `⌘I` | File: Get Info | `GetInfo` |
| `⌘Y` | File: Quick Look | `QuickLook` |
| `⌥⌘R` | File: Reveal in Finder | `RevealInFinder` |
| `⇧⌘D` | Docker: Switch Engine… | `DockerSwitchEngine` |

### File pane

`keymap.toml` context: `FilePane`

| Shortcut | Action | Action name |
|---|---|---|
| `⌘T` | Tab: New Tab | `NewTab` |
| `⌘W` | Tab: Close Tab | `CloseTab` |
| `⇧⌘T` | Tab: Reopen Closed Tab | `ReopenClosedTab` |
| `⌃⇥` | Tab: Next Tab | `NextTab` |
| `⌃⇧⇥` | Tab: Previous Tab | `PreviousTab` |
| `⌘1` | Go to tab 1 | `ActivateTab1` |
| `⌘2` | Go to tab 2 | `ActivateTab2` |
| `⌘3` | Go to tab 3 | `ActivateTab3` |
| `⌘4` | Go to tab 4 | `ActivateTab4` |
| `⌘5` | Go to tab 5 | `ActivateTab5` |
| `⌘6` | Go to tab 6 | `ActivateTab6` |
| `⌘7` | Go to tab 7 | `ActivateTab7` |
| `⌘8` | Go to tab 8 | `ActivateTab8` |
| `⌘9` | Go to the last tab | `ActivateTab9` |
| `⌘[` | Go: Back | `Back` |
| `⌘]` | Go: Forward | `Forward` |
| `⌫` | Go: Enclosing Folder | `Parent` |
| `⌘↑` | Go: Enclosing Folder | `Parent` |
| `←` | Go: Enclosing Folder | `Parent` |
| `→` | Go: Open Folder or Preview File | `OpenOrPreview` |
| `↩` | Go: Open | `Open` |
| `⌘↓` | Go: Open | `Open` |
| `↑` | Cursor up | `CursorUp` |
| `↓` | Cursor down | `CursorDown` |
| `⇞` | Page up | `PageUp` |
| `⇟` | Page down | `PageDown` |
| `↖` | Go: First Item | `CursorHome` |
| `↘` | Go: Last Item | `CursorEnd` |
| `⌥↑` | Go: First Item | `CursorHome` |
| `⌥↓` | Go: Last Item | `CursorEnd` |
| `Space` | Toggle select | `ToggleSelect` |
| `⇧↑` | Select up | `SelectUp` |
| `⇧↓` | Select down | `SelectDown` |
| `⌘A` | Selection: Select All | `SelectAll` |
| `⇧⌘.` | View: Show/Hide Hidden Files | `ToggleHidden` |
| `⌘R` | View: Reload | `Reload` |
| `⌘F` | View: Filter (Quick Select) | `OpenQuickSelect` |
| `⎋` | View: Close Preview | `CloseDetail` |
| `F5` | File: Copy to Other Pane | `CopyToTarget` |
| `F6` | File: Move to Other Pane | `MoveToTarget` |
| `⇧F6` | File: Rename… | `RenameItem` |
| `F2` | File: Rename… | `RenameItem` |
| `F7` | File: New Folder | `NewFolder` |
| `⇧⌘N` | File: New Folder | `NewFolder` |
| `F8` | File: Move to Trash | `MoveToTrash` |
| `⌘⌫` | File: Move to Trash | `MoveToTrash` |
| `⇧F8` | File: Delete Immediately… | `DeletePermanently` |
| `⌥⌘⌫` | File: Delete Immediately… | `DeletePermanently` |
| `⌘C` | Edit: Copy | `CopyFiles` |
| `⌘V` | Edit: Paste | `PasteFiles` |
| `⌥⌘V` | Edit: Move Item Here | `PasteMoveFiles` |
| `⌥⌘C` | Edit: Copy Path | `CopyPaths` |

### Quick Select (typing to filter a folder)

`keymap.toml` context: `QuickSelect`

| Shortcut | Action | Action name |
|---|---|---|
| `⎋` | Close quick select | `CloseQuickSelect` |

### Detail tab (preview, diff, info)

`keymap.toml` context: `Detail`

| Shortcut | Action | Action name |
|---|---|---|
| `⎋` | View: Close Preview | `CloseDetail` |
| `i` | View: Preview Content or Info | `TogglePreviewInfo` |
| `↑` | Detail scroll up | `DetailScrollUp` |
| `↓` | Detail scroll down | `DetailScrollDown` |
| `⇞` | Detail page up | `DetailPageUp` |
| `⇟` | Detail page down | `DetailPageDown` |
| `Space` | Detail page down | `DetailPageDown` |
| `↖` | Detail top | `DetailTop` |
| `↘` | Detail bottom | `DetailBottom` |
| `⌘↑` | Detail top | `DetailTop` |
| `⌘↓` | Detail bottom | `DetailBottom` |

### A tab showing a view

| Shortcut | Action | Action name |
|---|---|---|
| `F5` | File: Copy to Other Pane | `CopyToTarget` |
| `⌘[` | Go: Back | `Back` |
| `⌘T` | Tab: New Tab | `NewTab` |
| `⌘W` | Tab: Close Tab | `CloseTab` |
| `⇧⌘T` | Tab: Reopen Closed Tab | `ReopenClosedTab` |
| `⌃⇥` | Tab: Next Tab | `NextTab` |
| `⌃⇧⇥` | Tab: Previous Tab | `PreviousTab` |
| `⌘1` | Go to tab 1 | `ActivateTab1` |
| `⌘2` | Go to tab 2 | `ActivateTab2` |
| `⌘3` | Go to tab 3 | `ActivateTab3` |
| `⌘4` | Go to tab 4 | `ActivateTab4` |
| `⌘5` | Go to tab 5 | `ActivateTab5` |
| `⌘6` | Go to tab 6 | `ActivateTab6` |
| `⌘7` | Go to tab 7 | `ActivateTab7` |
| `⌘8` | Go to tab 8 | `ActivateTab8` |
| `⌘9` | Go to the last tab | `ActivateTab9` |

### Git view

`keymap.toml` context: `Git`

| Shortcut | Action | Action name |
|---|---|---|
| `⎋` | Go: Back | `Back` |
| `↑` | Git up | `GitUp` |
| `k` | Git up | `GitUp` |
| `↓` | Git down | `GitDown` |
| `j` | Git down | `GitDown` |
| `↖` | Git home | `GitHome` |
| `↘` | Git end | `GitEnd` |
| `⇞` | Git page up | `GitPageUp` |
| `⇟` | Git page down | `GitPageDown` |
| `1` | Git show changes | `GitShowChanges` |
| `2` | Git show history | `GitShowHistory` |
| `←` | Git other section | `GitOtherSection` |
| `→` | Git other section | `GitOtherSection` |
| `⌘R` | Git refresh | `GitRefresh` |
| `d` | Git show detail | `GitShowDetail` |
| `Space` | Git mark | `GitMark` |
| `↩` | Git open | `GitOpen` |
| `⇧↩` | Git open in other pane | `GitOpenInOtherPane` |

### Docker view

`keymap.toml` context: `Docker`

| Shortcut | Action | Action name |
|---|---|---|
| `⎋` | Go: Back | `Back` |
| `↑` | Docker up | `DockerUp` |
| `k` | Docker up | `DockerUp` |
| `↓` | Docker down | `DockerDown` |
| `j` | Docker down | `DockerDown` |
| `↖` | Docker home | `DockerHome` |
| `↘` | Docker end | `DockerEnd` |
| `⇞` | Docker page up | `DockerPageUp` |
| `⇟` | Docker page down | `DockerPageDown` |
| `1` | Docker section1 | `DockerSection1` |
| `2` | Docker section2 | `DockerSection2` |
| `3` | Docker section3 | `DockerSection3` |
| `4` | Docker section4 | `DockerSection4` |
| `]` | Docker next section | `DockerNextSection` |
| `[` | Docker prev section | `DockerPrevSection` |
| `.` | Docker next tab | `DockerNextTab` |
| `,` | Docker prev tab | `DockerPrevTab` |
| `l` | Docker logs | `DockerLogs` |
| `t` | Docker stats | `DockerStats` |
| `i` | Docker inspect | `DockerInspect` |
| `↩` | Docker open | `DockerOpen` |
| `⇧↩` | Docker open in tab | `DockerOpenInTab` |
| `s` | Docker toggle | `DockerToggle` |
| `r` | Docker restart | `DockerRestart` |
| `p` | Docker pause | `DockerPause` |
| `e` | Docker exec | `DockerExec` |
| `F8` | Docker remove | `DockerRemove` |
| `⌘⌫` | Docker remove | `DockerRemove` |
| `u` | Docker compose up | `DockerComposeUp` |
| `d` | Docker compose down | `DockerComposeDown` |
| `g` | Docker go to folder | `DockerGoToFolder` |
| `x` | Docker clear project | `DockerClearProject` |
| `⌘R` | Docker refresh | `DockerRefresh` |
| `f` | Docker follow logs | `DockerFollowLogs` |
| `/` | Docker filter logs | `DockerFilterLogs` |
| `⇧T` | Docker log times | `DockerLogTimes` |
| `→` | Docker next section | `DockerNextSection` |
| `←` | Docker prev section | `DockerPrevSection` |

### Docker log filter

`keymap.toml` context: `DockerLogFilter`

| Shortcut | Action | Action name |
|---|---|---|
| `⎋` | Docker filter done | `DockerFilterDone` |
| `↩` | Docker filter done | `DockerFilterDone` |

### AI Config Inspector

`keymap.toml` context: `AiConfig`

| Shortcut | Action | Action name |
|---|---|---|
| `⎋` | Go: Back | `Back` |
| `↑` | Ai up | `AiUp` |
| `k` | Ai up | `AiUp` |
| `↓` | Ai down | `AiDown` |
| `j` | Ai down | `AiDown` |
| `↖` | Ai home | `AiHome` |
| `↘` | Ai end | `AiEnd` |
| `⇞` | Ai page up | `AiPageUp` |
| `⇟` | Ai page down | `AiPageDown` |
| `↩` | Ai open | `AiOpen` |
| `⇧↩` | Ai reveal | `AiReveal` |
| `⌘R` | Ai refresh | `AiRefresh` |
| `l` | Ai link canonical | `AiLinkCanonical` |

### Scripts view

`keymap.toml` context: `Scripts`

| Shortcut | Action | Action name |
|---|---|---|
| `⎋` | Go: Back | `Back` |
| `↑` | Scripts up | `ScriptsUp` |
| `k` | Scripts up | `ScriptsUp` |
| `↓` | Scripts down | `ScriptsDown` |
| `j` | Scripts down | `ScriptsDown` |
| `↖` | Scripts home | `ScriptsHome` |
| `↘` | Scripts end | `ScriptsEnd` |
| `⇞` | Scripts page up | `ScriptsPageUp` |
| `⇟` | Scripts page down | `ScriptsPageDown` |
| `↩` | Scripts run | `ScriptsRun` |
| `⌘↩` | Scripts run in terminal | `ScriptsRunInTerminal` |
| `Space` | Scripts show | `ScriptsShow` |
| `⇧↩` | Scripts reveal | `ScriptsReveal` |
| `⌘R` | Scripts refresh | `ScriptsRefresh` |

### Dependencies, Homebrew, Cleanup and Ports views

`keymap.toml` context: `Packages`

| Shortcut | Action | Action name |
|---|---|---|
| `⎋` | Go: Back | `Back` |
| `↑` | Tool up | `ToolUp` |
| `↓` | Tool down | `ToolDown` |
| `↖` | Tool home | `ToolHome` |
| `↘` | Tool end | `ToolEnd` |
| `⇞` | Tool page up | `ToolPageUp` |
| `⇟` | Tool page down | `ToolPageDown` |
| `⌘R` | Tool refresh | `ToolRefresh` |
| `↩` | Tool open | `ToolOpen` |
| `Space` | Tool toggle | `ToolToggle` |
| `⌘A` | Tool mark all | `ToolMarkAll` |
| `c` | Tool toggle caches | `ToolToggleCaches` |
| `u` | Tool update | `ToolUpdate` |
| `⇧U` | Tool update all | `ToolUpdateAll` |
| `i` | Tool install | `ToolInstall` |
| `⌘⌫` | Tool remove | `ToolRemove` |
| `k` | Tool kill | `ToolKill` |
| `o` | Tool check registry | `ToolCheckRegistry` |

### Folder compare

`keymap.toml` context: `DirCompare`

| Shortcut | Action | Action name |
|---|---|---|
| `↑` | Dir compare up | `DirCompareUp` |
| `↓` | Dir compare down | `DirCompareDown` |
| `Space` | Dir compare mark | `DirCompareMark` |
| `⌘A` | Dir compare mark all | `DirCompareMarkAll` |
| `→` | Dir compare to right | `DirCompareToRight` |
| `←` | Dir compare to left | `DirCompareToLeft` |
| `↩` | Dir compare sync | `DirCompareSync` |
| `h` | Dir compare toggle same | `DirCompareToggleSame` |
| `c` | Dir compare contents | `DirCompareContents` |
| `⌘R` | Dir compare rescan | `DirCompareRescan` |

### Terminal drawer

`keymap.toml` context: `Terminal`

| Shortcut | Action | Action name |
|---|---|---|
| `⌘C` | Terminal copy | `TerminalCopy` |
| `⌘V` | Terminal paste | `TerminalPaste` |
| `⌘W` | Close terminal | `CloseTerminal` |

### Command Palette and other pickers

`keymap.toml` context: `Palette`

| Shortcut | Action | Action name |
|---|---|---|
| `↑` | Palette up | `PaletteUp` |
| `↓` | Palette down | `PaletteDown` |
| `↩` | Palette confirm | `PaletteConfirm` |
| `⎋` | Palette cancel | `PaletteCancel` |
| `⇥` | Palette complete | `PaletteComplete` |
| `⌥⌘R` | Toggle search regex | `ToggleSearchRegex` |
| `⌥⌘N` | Toggle search names | `ToggleSearchNames` |
| `⌥⌘C` | Toggle search case | `ToggleSearchCase` |
| `⌘↩` | Context copy | `ContextCopy` |

### Dialogs

`keymap.toml` context: `Modal`

| Shortcut | Action | Action name |
|---|---|---|
| `↩` | Modal confirm | `ModalConfirm` |
| `⎋` | Modal cancel | `ModalCancel` |

### Text fields

`keymap.toml` context: `TextInput`

| Shortcut | Action | Action name |
|---|---|---|
| `⌫` | Input backspace | `InputBackspace` |
| `⌦` | Input delete | `InputDelete` |
| `←` | Input left | `InputLeft` |
| `→` | Input right | `InputRight` |
| `⇧←` | Input select left | `InputSelectLeft` |
| `⇧→` | Input select right | `InputSelectRight` |
| `⌘A` | Input select all | `InputSelectAll` |
| `↖` | Input home | `InputHome` |
| `↘` | Input end | `InputEnd` |
| `⌘←` | Input home | `InputHome` |
| `⌘→` | Input end | `InputEnd` |
| `⌃⌘Space` | Show character palette | `ShowCharacterPalette` |
| `⌘V` | Input paste | `InputPaste` |
| `⌘Z` | Input undo | `InputUndo` |
| `⇧⌘Z` | Input redo | `InputRedo` |
| `⌘X` | Input cut | `InputCut` |
| `⌘C` | Input copy | `InputCopy` |

## Commander profile (`commander-fn`)

Everything in the default profile, plus the classic two-pane file manager keys:

| Where | Shortcut | Action | Action name |
|---|---|---|---|
| File pane | `F3` | View: Preview in Other Pane | `TogglePreview` |
| File pane | `F4` | Go: Open | `Open` |
| File pane | `⌃R` | View: Reload | `Reload` |
| File pane | `⌥F1` | Pane: Switch to Other Pane | `SwitchPane` |

## Vim profile (`vim-modal`)

Everything in the default profile, plus Vim-style movement. In this profile typing in a folder doesn't start Quick Select; press `/` or `⌘F`.

| Where | Shortcut | Action | Action name |
|---|---|---|---|
| File pane | `j` | Cursor down | `CursorDown` |
| File pane | `k` | Cursor up | `CursorUp` |
| File pane | `h` | Go: Enclosing Folder | `Parent` |
| File pane | `l` | Go: Open | `Open` |
| File pane | `g g` | Go: First Item | `CursorHome` |
| File pane | `⇧G` | Go: Last Item | `CursorEnd` |
| File pane | `⌃D` | Page down | `PageDown` |
| File pane | `⌃U` | Page up | `PageUp` |
| File pane | `⇧J` | Select down | `SelectDown` |
| File pane | `⇧K` | Select up | `SelectUp` |
| File pane | `v` | Toggle select | `ToggleSelect` |
| File pane | `/` | View: Filter (Quick Select) | `OpenQuickSelect` |
| File pane | `y y` | Edit: Copy | `CopyFiles` |
| File pane | `p` | Edit: Paste | `PasteFiles` |
| File pane | `d d` | File: Move to Trash | `MoveToTrash` |
| File pane | `⇧D` | File: Delete Immediately… | `DeletePermanently` |
| File pane | `r` | File: Rename… | `RenameItem` |
| File pane | `⇧R` | View: Reload | `Reload` |
| File pane | `z h` | View: Show/Hide Hidden Files | `ToggleHidden` |
| File pane | `⌃O` | Go: Back | `Back` |
| File pane | `⌃I` | Go: Forward | `Forward` |
| File pane | `g t` | Tab: Next Tab | `NextTab` |
| File pane | `G ⇧T` | Tab: Previous Tab | `PreviousTab` |
| File pane | `o` | View: Preview in Other Pane | `TogglePreview` |
| Detail tab (preview, diff, info) | `j` | Detail scroll down | `DetailScrollDown` |
| Detail tab (preview, diff, info) | `k` | Detail scroll up | `DetailScrollUp` |
| Detail tab (preview, diff, info) | `g g` | Detail top | `DetailTop` |
| Detail tab (preview, diff, info) | `⇧G` | Detail bottom | `DetailBottom` |
| Detail tab (preview, diff, info) | `⌃D` | Detail page down | `DetailPageDown` |
| Detail tab (preview, diff, info) | `⌃U` | Detail page up | `DetailPageUp` |
| Detail tab (preview, diff, info) | `q` | View: Close Preview | `CloseDetail` |

## Shortcuts that keep their macOS meaning

Built-in profiles never use these: `⌘H`, `⌥⌘H`, `⌘M`, `⌘Q`, `⌘⇥`, `⌘Space`, `` ⌘` ``, `⇧⌘3`, `⇧⌘4`, `⇧⌘5`, `⌃⌘F`, `⇧⌘⌫`.
