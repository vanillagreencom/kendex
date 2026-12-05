# Linear CLI

A shell CLI for Linear issues, projects and planning data.

## Features

- Read and change issues, projects, comments and planning data.
- Read every page a read asks for, or fail with no partial output.
- Upload attachments, list the files an issue references and download one.
- Check configured issue requirements during creation and completion.
- Observe request attempts with an opt-in journal that stops after one hour.
- Apply and create only the labels the repository's label taxonomy declares, and list the labels that drift from it.

## Install

```bash
kendex add vanillagreencom/kendex --skill linear
```

## How it works

You configure credentials and the target team. Each command sends its reads and writes to Linear's GraphQL API and keeps no tracker data on disk, with one exception: a read given `--inventory FILE` writes one audit pass's team inventory to FILE, and later reads given that file answer from it (`issues --help`, `--inventory`). Client-pair authentication keeps its OAuth token in a per-user cache file, described under § Setup. A rate-limited request reports the time the request quota refills.

## Setup

Requires Bash 4.0 or newer, curl and jq.

- Set credentials in the project's private env file, `.env.local` unless `KENDEX_ENV_FILE` selects another. A personal key can also be set on this package's Customize tab in kendex.
- Set `LINEAR_TEAM` in the project's `kendex.settings.toml` under `[env]`. [Team Target](SKILL.md#team-target) describes the write policy.

After both settings are in place, run the installed `scripts/linear.sh auth-check --strict`.

The [settings example](kendex.settings.toml.example) lists the credential keys, the committed settings and their defaults. Configure renamed states and labels under [Workflow roles](SKILL.md#workflow-roles). Use [Request journal](references/request-journal.md) to choose a carrying issue.

Credential selection and precedence, expiry and attribution: [references/authentication.md](references/authentication.md).

- On a host with the real client pair, run `scripts/linear.sh auth-mint`. It prints `access_token` and `expires_at` (epoch seconds) as JSON and writes no files. The fleet publishes the token as `LINEAR_APP_TOKEN` to its secret store and replaces it before expiry.
- Keep one minting host.

Client-pair token storage: [references/authentication.md § Client-pair token store](references/authentication.md#client-pair-token-store). Delete stale token files an earlier version left under a checkout's `.cache/linear/oauth/`.

Set `KENDEX_USER_EMAIL` to the address your Linear account signs in with. The app's Customize tab writes it to the private env file.

- With your email configured, `issues activate` can assign an unassigned issue to you.
- An orch-launched lane assigns nobody.
- `linear.sh issues --help` gives the assignment details.

`LINEAR_CACHE_ROOT` is retired with the local store: set in the environment or a project file, even empty, it fails every command with `linear-setting: retired=LINEAR_CACHE_ROOT`. Remove it.

## Licence

MIT, in the repository's LICENSE file.
