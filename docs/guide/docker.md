# Docker

Dusk Commander talks to Docker and Podman engines directly. The Docker view lists Compose stacks, containers, images and volumes with live CPU and memory, shows logs and details in the other pane, and starts, stops and removes containers. The files of any container, image or volume open in a pane like a folder.

Dusk Commander uses the engine's API for everything except Compose Up and Compose Down, which run `docker compose`. It never pulls images.

## Engines

Dusk Commander finds engines on its own:

- Docker contexts, as `docker context ls` lists them, with a local socket or an `ssh://` endpoint,
- the sockets of OrbStack, Docker Desktop, Rancher Desktop, Colima (each profile) and Podman machines, when no context already points at them,
- `/var/run/docker.sock`.

An engine whose socket doesn't exist, usually because it isn't running, isn't listed. Contexts with a `tcp://` endpoint aren't used.

The Docker view opens on **Engine** (`docker.engine`) when that engine is found. Otherwise it uses the Docker CLI's current context (`DOCKER_CONTEXT`, or the one `docker context use` chose), and failing that the first engine found. See [Settings](../reference/settings.md#docker).

### Switch engines

Press `⇧⌘D` ("Docker: Switch Engine…"). The Command Palette opens with every engine as "Docker: Use <name> (<description>)". Choose one, and the open Docker view switches to it; if none is open, one opens on that engine.

The engine's name is shown at the top right of the Docker view, as `docker: orbstack`.

### Engines over SSH

An `ssh://` context connects with the `ssh` program on your Mac and your `~/.ssh/config`, as SFTP does. The server's host key must already be in `~/.ssh/known_hosts`: a Docker connection doesn't ask about new keys, and an unknown or changed key fails the connection. Connect once with `ssh` in Terminal to add the key.

### The engine on a server you opened over SFTP

When the active pane shows a server, such as `sftp://miro@homeserver.lan/srv`, `⌘K D` opens the Docker view on
that server's engine instead of your Mac's. It's named after the host as you typed it (`docker: miro@homeserver.lan`)
and connects over SSH the same way, so no Docker context is needed. If a context already points at the same
`ssh://` address, that context is used. `⇧⌘D` lists the servers open in either pane as well, so you can switch
between your Mac's engine and the server's.

Dusk Commander first runs `docker system dial-stdio` on the server, as the Docker CLI does. If that fails, for
example on a Mac server where `docker` isn't on the `PATH` of an SSH session, it forwards the server's Docker socket
over the same SSH connection instead. Either way your user on the server needs access to the engine (on Linux,
usually membership in the `docker` group).

## Open the Docker view

Press `⌘K D` ("Docker: Open Docker View"). The view opens in the active pane, and the folder goes into the tab's back history, so `⎋` or `⌘[` returns to it. Press `⌘K D` again to close the view.

If the folder, or one of the folders above it, contains `compose.yaml`, `compose.yml`, `docker-compose.yml` or `docker-compose.yaml`, the view opens filtered to that Compose project: on the Stacks section, with its stack expanded, and a **Project: shop ✕** chip at the top. Click the chip, or press `X`, to see everything. The project name follows Compose's rules: `name:` in the file, else `COMPOSE_PROJECT_NAME` from the environment or the folder's `.env`, else the folder's name.

"Docker: Show All Containers" opens the view without a filter, and removes the filter from a view that has one.

The Docker view is restored at the next launch with the other tabs.

## Sections and columns

The view shows one section at a time: **Stacks**, **Containers**, **Images** and **Volumes**, each with its count. Press `1` to `4` to jump to one, or `[` `]` (also `←` `→`) to step through them. Each tab remembers its section and cursor.

The list refreshes every three seconds. Live CPU and memory figures come from running containers, at most 40 at a time.

### Stacks

Compose projects, found from the labels Compose puts on its containers.

| Column | Shows |
|---|---|
| Name | The project. `▸` / `▾` shows whether it's expanded; the dot is green when all containers run, amber when some do |
| Status | "2 of 3 running" |
| Image / folder | The project's folder for a stack; the image for each of its containers |
| CPU | Total CPU of its containers, and a small graph for each container |
| Memory | Total memory in use |

Press `↩` on a stack to expand it and see its containers by service name.

### Containers

| Column | Shows |
|---|---|
| Name | With a dot: green running, amber paused or restarting, red dead, grey stopped |
| Image | The image it was created from |
| Status | As `docker ps` says it, such as "Up 3 hours" |
| Ports | Published ports, as `8080→80`. Shown only when some container publishes ports |
| CPU | Current CPU use, and a graph of the last minute and a half |
| Memory | Memory in use |

### Images

| Column | Shows |
|---|---|
| Repository:tag | Untagged (dangling) images in italics |
| ID | The short image id |
| Size | Size on disk |
| Created | How long ago |
| Used by | How many containers use it, or "unused" |

### Volumes

| Column | Shows |
|---|---|
| Name | Anonymous volumes are shortened to their first 12 characters |
| Driver | Usually `local` |
| Size | Read when you open the section, which can take a while on some engines. `⌘R` reads it again |
| Used by | "web at /data", or how many containers use it |
| Project | The Compose project it belongs to |

## Keys in the Docker view

The bottom line of the view lists the keys for the row under the cursor.

| Key | Action |
|---|---|
| `↑` `↓` (or `K` `J`) | Move |
| `↖` `↘` `⇞` `⇟` | First, last, page up, page down |
| `1` `2` `3` `4` | Stacks, Containers, Images, Volumes |
| `[` `]` or `←` `→` | Previous or next section |
| `↩` | Expand or collapse a stack; open a container's, image's or volume's files in the other pane |
| `⇧↩` | Open the files in a new tab in the other pane |
| `L` `T` `I` | Show the Logs, Stats or Inspect sub-tab in the Detail tab |
| `.` `,` | Next or previous sub-tab |
| `F` | Follow new log lines, or pause |
| `/` | Type in the log filter |
| `⇧T` | Show or hide log times |
| `S` | Start or stop |
| `R` | Restart |
| `P` | Pause or unpause |
| `E` | Open a shell in the container |
| `F8` or `⌘⌫` | Remove a stopped container |
| `U` | Compose Up |
| `D` | Compose Down |
| `G` | Go to the stack's folder |
| `X` | Remove the project filter |
| `⌘R` | Refresh now |
| `⎋` | Close the view |

All of these can be changed in `keymap.toml` under the `Docker` context. See [Keyboard shortcuts](../reference/keyboard-shortcuts.md#docker-view).

## Details in the other pane

The row under the cursor shows in a Detail tab over the other pane, which follows the cursor. Its sub-tabs depend on what the row is:

| Row | Sub-tabs |
|---|---|
| Container | Logs, Stats, Inspect |
| Stack | Logs, Services, Stats, Compose file |
| Image | Layers, Inspect, Used by |
| Volume | Inspect |

Close the Detail tab with `⎋` in it. It comes back when you press `L`, `T` or `I`.

### Logs

The container's log streams in as it's written. It starts with the last **Log lines** (`docker.log_lines`, 1000 by default); for a stack, those lines are shared between its containers. Colour codes are removed. Lines written to stderr are amber. Up to 20,000 lines are kept.

A stack's log interleaves all its containers in time order, each line starting with the container's name in its own colour, like `docker compose logs -f`.

- Press `/` to filter the log. The filter ignores case, and the bar shows how many lines match. Press `↩` or `⎋` to go back to the list, keeping the filter.
- Press `⇧T`, or click **times**, to show or hide each line's time. Times are on at first.
- Press `F`, or click **following**, to stop scrolling with new lines; it then says **paused**. Press `F` again to follow.

### Stats

For a running container: graphs of CPU, memory (against its limit, if it has one), network in and network out, the disk bytes read and written, and its processes as `docker top` lists them. For a stack, the same graphs for each of its containers, without the process list. Stats appear only while a container is running.

### Inspect

For a container: name, image, command, entrypoint, working folder, user, status, start time, exit code, health and restart count, then its ports, mounts, environment, healthcheck and labels. For an image: tags, creation date, platform and size, what it runs (entrypoint, command, exposed ports, volumes), its environment and labels. For a volume: driver, mount point, creation date, size, which containers use it and where they mount it, and labels.

Environment variables whose names suggest a secret (containing `PASS`, `SECRET`, `TOKEN`, `KEY`, `AUTH`, `CREDENTIAL`, `PRIVATE`, `COOKIE`, `SESSION`, `DSN`, `DATABASE_URL` or `SALT`) show `••••••` instead of their value. There is no way to reveal them here.

### Services, Compose file, Layers, Used by

- **Services** (stack): each service's state, status, ports and container.
- **Compose file** (stack): the compose file the stack was started from, when it's on your Mac.
- **Layers** (image): the command that made each layer, and its size.
- **Used by** (image): the containers created from it, with state and status.

## Start, stop and restart

In the Containers section, or on a container in an expanded stack:

- `S` starts a stopped container and stops a running or paused one.
- `R` restarts it.
- `P` pauses a running container and unpauses a paused one.

On a stack row, the same keys act on every container of the stack. `S` starts all of them if any is stopped, and stops all of them otherwise.

While an action runs the view says so at the bottom, and an error from the engine appears there too. None of these ask first.

## Open a shell in a container

Press `E` on a running container. A terminal tab opens in the drawer with `bash` inside the container, or `sh` if it has no `bash`. It works like any other drawer terminal; see [Terminal](terminal.md).

## Remove a container

Press `F8` or `⌘⌫` on a stopped container. A dialog asks first: the container's own files go with it; named volumes and the image stay. This can't be undone.

A running or paused container isn't removed. Stop it first with `S`.

## Compose Up and Compose Down

Compose Up runs `docker compose -f <file> -p <project> up -d`, and Compose Down runs `… down`, against the selected engine. They need the `docker` command, which Dusk Commander looks for in your `PATH` and where OrbStack, Homebrew, Docker Desktop and Rancher Desktop install it. The project must be on your Mac.

Compose Down stops and removes the stack's containers and networks, so it asks first. Named volumes and images
stay. On an engine marked as dangerous, you type the engine's name to confirm.

### From the Docker view

Press `U` or `D` on a stack, or on one of its containers. The stack's folder and compose file are the ones Compose recorded when it started it. In a view filtered to a project, they also work when the project has nothing running yet, which is how you start a stack for the first time: "Nothing from “shop” is on this engine yet. Press u for Compose Up."

The latest line of Compose's output shows at the bottom of the view, and a notice says when it's done.

### From a file pane

Choose "Docker: Compose Up" or "Docker: Compose Down" in the Command Palette, or **File → Docker → Compose Up** or **Compose Down**. They use the compose file under the cursor, or the nearest one in the folder or the folders above it.

The output streams into the Tasks drawer (`` ⌃` ``) as a run, and `⌘.` stops it. These use the engine from **Engine** (`docker.engine`), or the CLI's current context, not the one shown in an open Docker view.

## Browse container, image and volume files

Press `↩` on a container, image or volume, and its files open in the other pane, replacing the Detail tab, so the Docker view stays where it is. `⇧↩` opens them in a new tab instead. From there, `F5` copies to the folder in the other pane, and Compare Folders (`⌘K C`) works against a local folder.

You can also type the location in Go to Location (`⇧⌘G`):

- `docker://orbstack/web/etc/nginx`: a container, by name,
- `docker-image://orbstack/sha256:…/usr/share`: an image, by id,
- `docker-volume://orbstack/pg_data/`: a volume, by name.

### Containers

In a running container with a shell, you can browse, preview, copy in and out, rename, create folders and delete. Files are read and written one at a time through Docker's archive API; Dusk Commander never downloads a whole folder to list it. Containers have no Trash, so deleting asks first and is immediate.

A stopped container, or one without a shell (distroless images), can't be listed in full. A banner says so, and folders show only what changed since the image. Paths you know still open: click **Open Path…** in the banner and type one.

### Images

Images are read without creating or starting a container. The first time you open an image, Dusk Commander exports it from the engine into its cache folder, which can take a while for large images; later visits reuse it, also after a restart. The cache shares its limit with nested archives, **Cache for nested archives** (`archives.scratch_cache_mb`). Images are read-only.

### Volumes

Docker has no way to read a volume directly. On OrbStack, Dusk Commander opens the volume's folder that OrbStack shows on your Mac. On other engines it starts a small helper container that mounts the volume read-only, with no network, using `busybox` or `alpine` if one of them is already on the engine. The helper is removed after two idle minutes or when you quit Dusk Commander.

Dusk Commander never pulls an image for this. If neither image is present, the pane says so; run `docker pull busybox` yourself and try again. Volumes are read-only.

Undo (`⌘Z`) doesn't cover anything done in containers; see [Undo on servers and in archives](remote-and-archives.md#undo-on-servers-and-in-archives).

## Dangerous engines

Mark an engine as dangerous, such as a context that points at production, in `config.toml`:

```toml
[docker.contexts.prod]
danger = true
```

The name is the engine's name as the Docker view shows it after `docker:`. The engine on a server you opened over
SFTP is also dangerous when the server is: a `[ssh.hosts.<host>]` entry with `danger = true` covers both. Settings → Docker lists the dangerous engines; to change them, click **Edit in config.toml**.

For a dangerous engine:

- The Docker view's engine label turns red and reads `docker: prod · DANGER`.
- Panes showing its container, image or volume files get a red path bar.
- Removing a container asks you to type the engine's name.
- Deleting, renaming, creating folders, and copying or moving files in its containers ask for the name too, as on a [dangerous server](remote-and-archives.md#mark-a-server-or-docker-engine-as-dangerous).

Starting, stopping, restarting, pausing, opening a shell and Compose Up and Down don't ask for the name.

## When an engine isn't reachable

If the engine can't be reached, the view says so instead of a list and keeps trying every few seconds:

![The Docker view when the engine isn't running](../../ui-snapshots/baselines/docker--dead-engine.png)

Start the engine, or press `⇧⌘D` to pick another. When no engine is found at all, `⌘K D` shows "No Docker engine found. Start Docker Desktop, OrbStack, Colima or Podman."

Nothing else waits for Docker: file panes, Git and the rest of the app keep working.
