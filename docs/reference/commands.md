# Commands

<!-- Generated from the app's source by `DUSKC_UPDATE_DOCS=1 cargo test -p dusk_ui docs_reference`. Don't edit by hand. -->

Every command in the Command Palette (`⇧⌘P`), with its shortcut in a file pane in the default profile. Views have more single-key shortcuts; see [Keyboard shortcuts](keyboard-shortcuts.md). The action name is what `keymap.toml` uses to bind it.


## AI

| Command | Shortcut | Action name |
|---|---|---|
| Config Inspector | `⌘K I` | `OpenAiContext` |
| Copy Context from Recipe… |  | `CopyContextRecipe` |
| Copy as LLM Context (last settings) |  | `CopyAsContextLast` |
| Copy as LLM Context… | `⇧⌘C` | `CopyAsContext` |

## Docker

| Command | Shortcut | Action name |
|---|---|---|
| Compose Down |  | `ComposeDownHere` |
| Compose Up |  | `ComposeUpHere` |
| Open Docker View | `⌘K D` | `OpenDocker` |
| Show All Containers |  | `DockerShowAll` |
| Switch Engine… | `⇧⌘D` | `DockerSwitchEngine` |

## Dusk Commander

| Command | Shortcut | Action name |
|---|---|---|
| About Dusk Commander |  | `About` |
| Install Command Line Tool… |  | `InstallCommandLineTool` |
| Open Themes Folder |  | `OpenThemesFolder` |
| Open config.toml |  | `OpenConfigFile` |
| Open keymap.toml |  | `OpenKeymapFile` |
| Quit |  | `Quit` |
| Reload Configuration |  | `ReloadConfig` |
| Report a Bug… |  | `ReportBug` |
| Settings… | `⌘,` | `OpenSettings` |
| Show Welcome |  | `ShowWelcome` |

## Edit

| Command | Shortcut | Action name |
|---|---|---|
| Copy | `⌘C` | `CopyFiles` |
| Copy Path | `⌥⌘C` | `CopyPaths` |
| Move Item Here | `⌥⌘V` | `PasteMoveFiles` |
| Paste | `⌘V` | `PasteFiles` |
| Redo | `⇧⌘Z` | `Redo` |
| Undo | `⌘Z` | `Undo` |

## File

| Command | Shortcut | Action name |
|---|---|---|
| Batch Rename… | `⌘K N` | `BatchRenameItems` |
| Change Default App… |  | `ChangeDefaultApp` |
| Compare Files | `⌘K F` | `CompareFiles` |
| Compare Folders | `⌘K C` | `CompareDirectories` |
| Copy to Other Pane | `F5` | `CopyToTarget` |
| Delete Immediately… | `⇧F8` `⌥⌘⌫` | `DeletePermanently` |
| Edit Tags… | `⌘K ⇧T` | `EditTags` |
| Get Info | `⌘I` | `GetInfo` |
| Move to Other Pane | `F6` | `MoveToTarget` |
| Move to Trash | `F8` `⌘⌫` | `MoveToTrash` |
| New Folder | `F7` `⇧⌘N` | `NewFolder` |
| Open With… | `⌘K O` | `OpenWith` |
| Quick Look | `⌘Y` | `QuickLook` |
| Remove Quarantine… |  | `RemoveQuarantine` |
| Rename… | `⇧F6` `F2` | `RenameItem` |
| Reveal in Finder | `⌥⌘R` | `RevealInFinder` |
| Share… |  | `ShareItems` |

## Git

| Command | Shortcut | Action name |
|---|---|---|
| Branches… |  | `GitBranches` |
| Open in Git App |  | `OpenInGitApp` |
| Show Changed Files Only | `⌘K M` | `ToggleChangedFiles` |
| Show Changes | `⌘K G` | `OpenGitChanges` |
| Show History | `⌘K H` | `OpenGitHistory` |
| Worktrees… |  | `GitWorktrees` |

## Go

| Command | Shortcut | Action name |
|---|---|---|
| Back | `⌘[` | `Back` |
| Enclosing Folder | `⌫` `⌘↑` `←` | `Parent` |
| First Item | `↖` `⌥↑` | `CursorHome` |
| Forward | `⌘]` | `Forward` |
| Go to Location… | `⇧⌘G` | `GoToLocation` |
| Jump to Folder or File… | `⌘P` | `FrecencyJump` |
| Last Item | `↘` `⌥↓` | `CursorEnd` |
| Open | `↩` `⌘↓` | `Open` |
| Open Folder or Preview File | `→` | `OpenOrPreview` |
| Open Path in This Location… |  | `GoToLocationHere` |

## Homebrew

| Command | Shortcut | Action name |
|---|---|---|
| Installed Packages | `⌘K B` | `OpenHomebrew` |

## Other

| Command | Shortcut | Action name |
|---|---|---|
| Local Ports and Dev Servers | `⌘K L` | `OpenPorts` |

## Pane

| Command | Shortcut | Action name |
|---|---|---|
| Swap Panes | `⌘U` | `SwapPanes` |
| Switch to Other Pane | `⇥` | `SwitchPane` |

## Project

| Command | Shortcut | Action name |
|---|---|---|
| Build-Folder Cleanup | `⌘K X` | `OpenCleanup` |
| Dependencies | `⌘K E` | `OpenDependencies` |
| Scripts | `⌘K P` | `OpenScripts` |

## Run

| Command | Shortcut | Action name |
|---|---|---|
| Stop Command | `⌘.` | `StopRun` |

## SFTP

| Command | Shortcut | Action name |
|---|---|---|
| Connect to Server… |  | `ConnectToServer` |
| Disconnect |  | `Disconnect` |

## Search

| Command | Shortcut | Action name |
|---|---|---|
| Find by Name (Spotlight)… | `⌥⌘F` | `FindByName` |
| Find in Files… | `⇧⌘F` | `ContentSearch` |

## Selection

| Command | Shortcut | Action name |
|---|---|---|
| Select All | `⌘A` | `SelectAll` |

## Tab

| Command | Shortcut | Action name |
|---|---|---|
| Close Tab | `⌘W` | `CloseTab` |
| New Tab | `⌘T` | `NewTab` |
| Next Tab | `⌃⇥` | `NextTab` |
| Previous Tab | `⌃⇧⇥` | `PreviousTab` |
| Reopen Closed Tab | `⇧⌘T` | `ReopenClosedTab` |

## Terminal

| Command | Shortcut | Action name |
|---|---|---|
| Clear |  | `TerminalClear` |
| New Terminal Here | `` ⌃⇧` `` | `NewTerminal` |
| Open in External Terminal | `⌘K T` | `OpenInTerminal` |
| Show/Hide Terminal | `` ⌃` `` | `ToggleDrawer` |

## View

| Command | Shortcut | Action name |
|---|---|---|
| Close Preview | `⎋` | `CloseDetail` |
| Filter (Quick Select) | `⌘F` | `OpenQuickSelect` |
| Filter by Tag… |  | `FilterByTag` |
| Folder Sizes | `⌘K S` | `ToggleFolderSizes` |
| Preview Content or Info |  | `TogglePreviewInfo` |
| Preview in Other Pane | `⇧⌘V` | `TogglePreview` |
| Reload | `⌘R` | `Reload` |
| Show/Hide Hidden Files | `⇧⌘.` | `ToggleHidden` |
| Show/Hide Tasks |  | `ShowTasks` |

## Window

| Command | Shortcut | Action name |
|---|---|---|
| Minimize |  | `Minimize` |
| Zoom |  | `Zoom` |

## iCloud

| Command | Shortcut | Action name |
|---|---|---|
| Download Now |  | `DownloadNow` |
| Free Up Space |  | `FreeUpSpace` |
