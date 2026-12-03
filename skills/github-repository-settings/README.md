# GitHub repository settings

github-repository-settings is a kendex package for repository owners who use AI code review. It renders the repository's local review instructions, or the review files of the GitHub review bots the owner enables. To report live rulesets, required checks and merge settings, opt in to [platform checks](references/platform-checks.md).

## Features

- Previews a takeover of existing review files without writes, and reports hand edits.
- Takes unmanaged review content over, once the package is set up.
- Renders the selected review files from shared doctrine and the repository manifest.
- Checks the review files without writes, from the working tree or from the index.
- Removes its marked review files and the owned review region, and keeps unrelated content.

[The skill](SKILL.md) lists the commands.

## Install

```bash
kendex add vanillagreencom/kendex --skill github-repository-settings
```

Needs kendex 1.25.0 or later and Python 3.11 or later.

## How it works

Set up takes over review files from an installed legacy bot-instructions owner. Until Set up runs, the write commands refuse and name Set up. Removing this package cleans up its marked review files and region when no predecessor remains. To return ownership to an installed predecessor in local mode, use Set up on bot-instructions before removal. See [Takeover and removal](SKILL.md#takeover-and-removal).

## Setup

1. Choose `off` or `on` for `GITHUB_STANDARD_BOT_REVIEW` before adoption or rendering configured review files. `off` selects local output. `on` renders the bots the existing `[bot-instructions]` manifest table enables.
2. Put the setting in the `[env]` table of `kendex.settings.toml` at the repository root, as [the settings example](kendex.settings.toml.example) shows.
3. Use Set up on this package's desktop page, or run the `kendex add` or `kendex apply` that installs this package with `--allow-repo-effects`.

Local output writes the `AGENTS.md` review pointer region. It needs the manifest's `codex` flag and an installed copy of this package inside the checkout. It leaves remote review files alone. This package installs no hosted CI.

See the [setup workflow](workflows/add-repository.md) for new repositories, the [manifest reference](schemas/repo-toml.md) for configuration and the [render spec](schemas/renders.md) for the file each bot reads.

## Licence

MIT
