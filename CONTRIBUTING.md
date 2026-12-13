# Contributing

Thanks for your interest in Dusk Commander. Bug reports, ideas and pull requests are all welcome.

## Reporting bugs and asking for features

In the app, choose **Help → Report a Bug…**: it opens a GitHub issue with your Mac and app versions
filled in. Otherwise, [open an issue](https://github.com/ejci/dusk-commander/issues/new/choose) and pick
a template. For security problems, see [SECURITY.md](SECURITY.md).

For anything larger than a small fix, please open an issue first, so we can agree on the approach before
you spend time on it.

## Building

You need a Mac with Apple silicon, [rustup](https://rustup.rs) (it installs the Rust version pinned in
`rust-toolchain.toml`) and Xcode's command-line tools. GPUI compiles
Metal shaders at build time; if the build can't find the `metal` compiler, run
`xcodebuild -downloadComponent MetalToolchain`.

```bash
cargo run -p xtask -- bundle --release
open "target/release/Dusk Commander Dev.app"
```

This builds **Dusk Commander Dev**, with a DEV badge on its icon. It has its own settings (`~/.config/duskc-dev`),
session, logs and macOS permissions, so it never mixes with an installed Dusk Commander.

## Before you open a pull request

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo xtask ui-snapshots
```

[docs/testing.md](docs/testing.md) explains the tests. In short: new UI behaviour gets a headless UI
test, and a change to how the app looks gets a snapshot scenario and updated baselines. Tests never
touch the real Trash, pasteboard, Docker or home folder.

If you add a setting or a command, its row in the Settings window and the generated reference pages in
`docs/reference/` must follow (`DUSKC_UPDATE_DOCS=1 cargo test -p dusk_ui docs_reference` rewrites
them). Update the user guide in `docs/guide/` when behaviour changes; [docs/STYLE.md](docs/STYLE.md)
describes how it's written.

## Ground rules

Some things Dusk Commander won't do, by design. Pull requests that change them won't be merged:

- **macOS only.** No Linux or Windows code paths.
- **Exactly two panes.** Detail views open in the other pane, never in a third column.
- **Git is read-only.** No staging, committing, fetching, pushing or anything else that writes to a
  repository. Those go to the user's Git app.
- **No package changes.** Install and update commands are typed into a terminal for the user to run;
  manifests and lockfiles are never edited.
- **Destructive actions ask first**, and SSH host-key checking is never loosened.
- **Nothing blocks the UI thread.** File, network, Git, Docker and search work runs in the background,
  and UI code goes through the `dusk_vfs` layer rather than `std::fs`.

## License

By contributing, you agree that your contributions are licensed under the
[Apache License 2.0](LICENSE), like the rest of the project.
