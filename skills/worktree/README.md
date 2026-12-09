# Git Worktree Management

A CLI for separate Git working copies. Teams can work on independent issues while each copy receives the project's configured files, links and Git identity.

## Features

- Create or resume a worktree for an issue.
- Check for existing work before assigning the same issue again.
- Update a branch and publish it with a check for remote changes.
- Remove merged worktrees and repair configured links.
- Protect active worktrees with Git worktree locks.

## Install

```bash
kendex add vanillagreencom/kendex --skill worktree
```

## How it works

You give the CLI an issue identifier. It checks existing worktrees, branches and PRs before creating a working copy. It adds the configured links, copied files and scratch directories. The worktree holds a separate branch for the assigned change. Push and cleanup commands use the recorded branch state to complete the work.

## Setup

Run from the main checkout of a Git repository with an origin remote. Claiming work requires authenticated gh and flock. Bash 3.2 is supported.

Put project defaults in committed `kendex.settings.toml` under `[env]`. `.env.local` wins for secrets and personal overrides. The CLI never reads a `.env` file.

| Variable | Purpose |
|----------|---------|
| `WORKTREE_BASE_DIR` | Parent directory for created worktrees |
| `WORKTREE_HOSTED_NAME` | Directory name for a hosted lane's worktree (`create --hosted`) |
| `WORKTREE_DEFAULT_BRANCH` | Overrides the repository's default branch |
| `WORKTREE_SYMLINKS` | Space-separated untracked paths symlinked from the main checkout into each worktree |
| `WORKTREE_RELATIVE_SYMLINKS` | Space-separated `link=target` pairs created inside each worktree |
| `WORKTREE_COPIES` | Space-separated files copied from the main checkout |
| `WORKTREE_MKDIRS` | Space-separated gitignored scratch directories created in each worktree |
| `WORKTREE_SETUP_CMD` | Optional Bash command run after file and Git setup |
| `BOT_NAME` / `BOT_EMAIL` | Git identity for worktree commits |
| `BOT_SIGNING_KEY` | SSH signing key for those commits |
| `BOT_REMOTE_NAME` / `BOT_REMOTE_URL` | Remote for bot pushes |

- Never point `WORKTREE_BASE_DIR` inside the repository root.
- `WORKTREE_COPIES` copies a file only when neither checkout's Git index owns it. Git-owned files stay with their checkout.
- A `WORKTREE_SETUP_CMD` failure keeps the worktree for retry through `create --reuse` or the app setup hook.

```toml
[env]
# An npm project; pnpm and Next.js need the private install described below.
WORKTREE_SYMLINKS = ".env.local .cache node_modules"
WORKTREE_RELATIVE_SYMLINKS = "ui/.env=../.env.worktree"
WORKTREE_MKDIRS = "tmp"
```

A sandboxed orch lane that works a Linear item refuses `lane-settings-unlinked` unless its worktree links `.env.local`, which `fix-links` links into a worktree that already exists.

For pnpm or Next.js, leave `node_modules` out of `WORKTREE_SYMLINKS` and set `WORKTREE_SETUP_CMD = "pnpm install --frozen-lockfile"`. Each worktree then receives its own dependencies. pnpm hard-links packages from its store.

Hosted creates run this command on the lane host. The provider must deliver private files before the create that runs setup.

- Use the full path to `scripts/worktree` in the installed skill directory containing this README.
- Keep your working directory at the repository's main checkout.
- Run that executable with `--help` for each key's full semantics, default-branch fallback and refusal conditions, setup requirements and retries.
- Run it with `fix-links --help` for links beside tracked files.

To wire the Codex Desktop and Claude Code worktree hooks, read [references/hooks.md](references/hooks.md).

## Licence

MIT, in the repository's LICENSE file.
