# Security

## Reporting a vulnerability

Please don't open a public issue for security problems. Report them privately through
[GitHub's vulnerability reporting](https://github.com/ejci/dusk-commander/security/advisories/new)
instead. Include what you found, how to reproduce it, and the app version (**Dusk Commander → About
Dusk Commander**).

You'll get a reply within a week. Once a fix is released, the advisory is published with credit to
you, unless you'd rather stay anonymous.

## Supported versions

Only the latest release gets security fixes.

## What counts

Dusk Commander handles files, SSH connections, container engines and credentials-adjacent data, so
these are especially welcome:

- a way to make it delete, overwrite or move files without the confirmation it promises;
- anything that weakens SSH host-key checking or leaks passwords, keys or tokens (to logs, the
  pasteboard, LLM context or bug reports);
- a way for a file, archive, repository or container to run code when you browse or preview it;
- a way to make it write to a Git repository, run a package manager or edit a lockfile.

[Safety and privacy](docs/guide/safety-and-privacy.md) describes what it is designed to do and not do.
