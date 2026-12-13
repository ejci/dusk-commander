# Working with AI tools

Dusk Commander helps you hand files to a language model and keep an eye on how AI coding tools are set up. This page covers the token estimate in the pane footer, Copy as LLM Context with its secret protection and saved recipes, and the AI Config Inspector.

Nothing here talks to an AI service. Dusk Commander counts tokens and builds text on this Mac; what you paste, and where, is up to you.

## See how many tokens a selection takes

Select files or folders and the pane footer shows an estimate next to the size, for example `3 of 40 selected · 20.3 KB · ~5.1k tokens`. The count starts a quarter of a second after the selection stops changing and runs in the background; `…` follows the number while it is still counting.

The number is always an estimate, marked `~`. It is counted with OpenAI's `o200k_base` tokenizer, and other models split text differently.

The color tells you how the selection compares with your model's context size:

- normal while it fits comfortably
- amber from **Warn at** (`ai.warn_percent`, 80 percent by default)
- red past **Model budget** (`ai.budget_tokens`, 200,000 tokens by default)

### What is counted

- Folders are counted with everything in them, leaving out what `.gitignore`, `.ignore` and Git's global excludes ignore. `.git` itself is never entered.
- Binary files are recognized by their first bytes and skipped.
- Files that are in iCloud and not downloaded are skipped without being read, so counting never downloads them.
- A file larger than **Read files up to** (`ai.file_cap_mb`, 5 MB) is estimated from its size, at about four bytes per token. Once **Read at most** (`ai.total_cap_mb`, 50 MB) has been read, the rest of the selection is estimated the same way.

When files are skipped, the footer says how many: `~5.1k tokens (2 skipped)`.

The footer counts every text file in the selection. Copy as LLM Context leaves some of them out (secrets, lockfiles, generated files), so its total is often lower.

## Copy files as context for a model

Select files or folders and press `⇧⌘C` ("AI: Copy as LLM Context…", or **Edit → Copy as LLM Context…**). With nothing selected, the item under the cursor is used; on `..` or in an empty folder, the whole folder.

A sheet opens over the window. Dusk Commander reads the files, counts their tokens and checks them for secrets, then shows what it will copy.

### The dialog

- **The budget bar** shows the estimated total against your model budget, for example `~136k / 200k tokens`, in the same colors as the footer. The buttons next to it (128k, 200k, 1M) switch the budget. Choosing one changes **Model budget** in Settings, so the footer uses it too. Set the buttons in **Budget presets** (`ai.budget_presets`).
- **Format**: XML or Markdown (see [Formats](#formats)).
- **Tree header**: start the text with a tree of the included files.
- **Respect .gitignore**: leave out ignored files in folders. Turning it off reads the selection again.
- **To**: the clipboard, or a file in the other pane's folder. The file choice appears only when the other pane shows a folder Dusk Commander can write to.
- **Recipe**: saved sets of files for this repository (see [Recipes](#save-a-set-of-files-as-a-recipe)).
- **Included**: every file that goes in, largest first, with its token estimate. Untick a file to leave it out of this copy. A ⚠ marks a file in which the secret guard found something.
- **Skipped**: every file left out, with the reason.

Press `⌘↩` or click **Copy** to copy. Press `⎋` to cancel. A message then says how many files and tokens were copied and lists what was skipped.

When the destination is a file, it is named after the folder you copied from, such as `web-context.xml` or `web-context.md`. An existing file is never replaced: the next name is `web-context 2.xml`.

### Formats

XML wraps each file in a tag with its path:

```xml
<file path="src/main.rs">
fn main() {}
</file>
```

Markdown gives each file a heading and a fenced code block labeled with its language. The fence is made longer than any run of backticks inside the file, so files that contain code fences stay intact.

With **Tree header** on, the text starts with a tree of the included files, inside `<tree>` tags or a plain code block.

The defaults for a new repository come from **Context format** (`ai.format`) and **Tree header** (`ai.tree_header`). After that, the dialog remembers the format, the options and the destination you last copied with in each repository. Only these choices are stored, in `context.json` in `~/Library/Application Support/Dusk Commander`; never file contents.

### Copy again with the same settings

"AI: Copy as LLM Context (last settings)" (**Edit → Copy as LLM Context Again**) copies the selection with the settings you last used in this repository, without showing the dialog. The dialog still appears when the selection doesn't fit the budget, when the secret guard finds something, or when every file would be left out.

### What is left out, and why

| Reason | Which files | Can you include it? |
|---|---|---|
| secret | Files that hold secrets by convention (see below) | Only with **Include once…** and a confirmation |
| lockfile | `package-lock.json`, `yarn.lock`, `pnpm-lock.yaml`, `Cargo.lock`, `go.sum`, `poetry.lock` and other lockfiles | Yes, with **Include** |
| generated | Minified files, source maps, generated protobuf and Dart files, snapshots, and files marked `@generated`, `DO NOT EDIT` or `Code generated by` near the top | Yes, with **Include** |
| over the size cap | Files larger than **Read files up to**, or past **Read at most** | Yes, with **Include** |
| binary | Images, archives, executables and other non-text files | No |
| in iCloud, not downloaded | Files that would have to be downloaded to be read | No; download them first |
| unreadable | Files that couldn't be read | No |

To keep generated files in, turn off **Skip generated files** (`ai.skip_generated`).

### Secret files

These files are left out of every pack by name, before they are read:

- `.env` and `.env.*` files, and files ending in `.env`. Templates such as `.env.example`, `.env.sample` and `.env.template` are not secrets and go in.
- Keys and certificates: `.pem`, `.key`, `.p8`, `.p12`, `.pfx`, `.jks`, `.keystore`, `.asc`, `.gpg`, and SSH private keys such as `id_rsa` and `id_ed25519`.
- Credential files: `.npmrc`, `.pypirc`, `.netrc`, `.git-credentials`, `.htpasswd`, `.pgpass`, `credentials` and `credentials.json`, `kubeconfig`, `secrets.json` and `secrets.yml`, `service-account*.json`.
- Others: `.kdbx` password databases, `.ovpn` VPN profiles, Terraform state (`.tfstate`) and variables (`.tfvars`).

To include one, click **Include once…** next to it, then **Include** under the warning "Its contents go into this pack." The file goes into this copy only. Dusk Commander doesn't remember the choice, and there is no setting that turns this protection off.

### The secret guard

Before copying, Dusk Commander scans the text of every included file for things that look like secrets: private key blocks, AWS access and secret keys, GitHub, GitLab and Slack tokens, Stripe, Google, OpenAI and Anthropic keys, JWTs, and assignments such as `password = "…"` or `api_key: …` with a random-looking value.

If it finds any, a warning above the button names each one by kind, file and line, for example "AWS access key in deploy/config.yml:12". You then choose:

- **Redact them** (the default). Each finding is replaced with a marker such as `[REDACTED AWS access key]`. The button reads **Redact and Copy**.
- **Copy as is**. The text is copied unchanged.

Redaction changes only the copied text, never your files. The guard can miss a secret or flag something harmless, so look at what you paste.

To turn the scan off, turn off **Secret guard** (`ai.secret_guard`). Secret files stay left out either way.

## Save a set of files as a recipe

If you copy the same files often, save them as a recipe for the repository.

1. Select the files and folders and press `⇧⌘C`.
2. Click **Save as Recipe…**, type a name and press `↩`.

Next time, click the recipe's name in the dialog, or choose "AI: Copy Context from Recipe…" in the Command Palette (**Edit → Copy Context from Recipe…**) from anywhere in the repository and pick it. The dialog opens on the recipe's files.

A recipe stores paths relative to the repository root: files, folders, and globs such as `crates/*/src/**/*.rs`. You can only save items inside the repository. If some entries no longer exist, the dialog lists them under "Not found here" and packs the rest. To delete a recipe, apply it and click **Delete…**.

Recipes are kept in `recipes.json` in `~/Library/Application Support/Dusk Commander`, never inside the repository. Outside a Git repository, the folder you copy from counts as the repository.

## Inspect AI tool settings

Press `⌘K I` ("AI: Config Inspector") to see how AI coding tools are set up for the current folder and for your user account. When the folder contains settings for one of these tools, the path bar shows a badge such as `AI 3`; click it to open the same view.

![The AI Config Inspector with a rule file that differs from AGENTS.md, compared in the other pane](../../ui-snapshots/baselines/ai-config--view.png)

The Inspector only reads. It never changes a settings file on its own; the one change it offers, linking a rule file, asks first.

### What it finds

It reads the settings of Claude Code, Codex, Cursor, Gemini CLI and OpenCode, plus files several tools share, and groups them:

| Group | What it lists |
|---|---|
| Rules | `AGENTS.md`, `CLAUDE.md`, `CLAUDE.local.md`, `.claude/CLAUDE.md`, `GEMINI.md`, `.cursorrules`, `llms.txt`, and Cursor's `.cursor/rules` |
| Skills | Claude skills (`.claude/skills/*/SKILL.md`) |
| Commands | Custom slash commands of Claude, OpenCode, Gemini and Codex |
| Subagents | Claude and OpenCode agent definitions |
| Hooks | Claude hooks, with their event and command |
| MCP servers | MCP servers from `.mcp.json`, `.cursor/mcp.json`, Gemini and OpenCode settings, and Codex's `config.toml` |
| Settings | Claude's `settings.json` (a summary of permissions, model and plugins) and Codex's model |

Each row shows the item's name, a one-line summary (its description, a hook's command, an MCP server's command or address) and the tool it belongs to.

### Project and global settings

Items from the folder are labeled with the tool's name. Items from your home folder are labeled `global`, such as "Claude · global". Global settings come from `~/.claude`, `~/.claude.json` (its MCP servers only), `~/.codex`, `~/.gemini`, `~/.cursor/mcp.json` and `~/.config/opencode`. They show in every folder, because every project picks them up.

Values that may be secrets are masked in the list: MCP environment variables and headers, query strings in server addresses, and arguments that look like keys or follow a flag such as `--token`. Opening the file itself shows it as it is.

### Open a settings file

As you move the cursor, the file under it opens in a Detail tab over the other pane.

| Key | What it does |
|---|---|
| `↩` | Show the file (or the comparison) in the Detail tab |
| `⇧↩` | Close the view and select the file in this pane |
| `L` | Replace a rule file with a link to the canonical one |
| `⌘R` | Read everything again |
| `⎋` | Close the view |

### Rule files that drifted apart

Several tools read their own rule file, and those files often start as copies of each other and then drift. The **Rule file drift** group at the top compares them with the canonical file: `AGENTS.md` if the folder has one, otherwise `CLAUDE.md`. It compares `CLAUDE.md`, `GEMINI.md`, `.cursorrules`, and the Cursor rule when `.cursor/rules` holds exactly one.

Each row says how the file relates to the canonical one:

- **linked**: it is a symbolic link to it
- **imports it**: it consists of an import such as `@AGENTS.md`
- **same text**: it says the same thing
- **differs: +3 −1 lines**: it has drifted

Press `↩` on a row to see both files side by side in the other pane.

### Make one rule file canonical

To make a file that drifted read the canonical file instead, move the cursor to its row and press `L`. Dusk Commander asks first, and names both files.

When you confirm, the old file goes to the Trash and a symbolic link with the same name takes its place, pointing to the canonical file. The link is relative, so it keeps working when the repository is moved or cloned. Anything that only the old file said is gone from the folder; take it out of the Trash if you need it.

Cursor's `.mdc` rules need a header of their own, so they can't be replaced with a link.

## Settings

The settings on this page are in Settings → AI & Context. See [Settings](../reference/settings.md#ai--context) for each one, and [Keyboard shortcuts](../reference/keyboard-shortcuts.md#ai-config-inspector) for the Inspector's keys.
