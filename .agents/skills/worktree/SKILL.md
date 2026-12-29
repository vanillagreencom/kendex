---
name: worktree
description: "Load to create, list, remove, push, or repair a git worktree."
license: MIT
user-invocable: true
argument-hint: "create <ID> [<branch>] [--base <branch>|--from <ref>|--pr <N>] [--reuse [--keep-on-conflict]|--restack] [--replay] [--hosted] | create <ID> --transfer <branch> (not with <branch>, --base, --from, --pr, --reuse, --restack, or --replay) | restack continue|skip|abort <ID|path> | list | remove <ID|path>"
metadata:
  author: "vanillagreen"
  source: "kendex"
  repository: "https://github.com/vanillagreencom/kendex"
  bugs: "https://github.com/vanillagreencom/kendex/issues"
---

<!-- kendex:project-instructions:start -->
## Project Instructions

<!-- kendex:shared-instructions:start -->
Problems with a kendex-owned skill go through `kendex report`; check ownership in the file first.
<!-- kendex:shared-instructions:end -->
<!-- kendex:project-instructions:end -->

# Worktree Management

```bash
.agents/skills/worktree/scripts/worktree <command> [options]
```

Every command's contract is its `--help`: flags, exit codes, failure semantics and recovery. The top-level `worktree --help` gives the command index, the path and issue-ID rules, the configuration variables and setup-path hardening.

## Second checkouts in a confined lane

Use a Git clone in the lane's `tmp/` when a control or helper branch needs a second checkout. Use the full commit ID of the revision you need.

```bash
git clone --shared --no-checkout . tmp/NAME
git -C tmp/NAME checkout --detach "$OID"
git -C tmp/NAME status --short
```

If the source is blobless, first ask its configured promisor remote for the exact revision's tracked blobs. Run this from the source checkout in Bash.

```bash
set -o pipefail
git ls-tree -r --format='%(objecttype) %(objectname)' "$OID" |
  awk '$1 == "blob" { print $2 }' |
  git cat-file --batch-check |
  awk '$2 != "blob" { print; failed=1 } END { exit failed }'
```

Continue only when the blob check succeeds and the scratch checkout has the expected files and a clean status. To bring back a commit, run `git fetch ./tmp/NAME "$COMMIT"` and `git merge --ff-only FETCH_HEAD` from the lane. Configure the verified upstream as a remote in the scratch clone before pushing from it. An older secondary linked checkout remains readable. Import its commits into the lane or clone from it into scratch before continuing work there.

Ask the overseer to create a second managed lane. The configured Claude `WorktreeCreate` hook directs a confined lane to the scratch clone route when the shared registration folder is read-only.

## Commands

| Command | Description |
|---------|-------------|
| `create` | Claim a new issue worktree |
| `restack` | Guardedly continue, skip, or abort a tool-created paused restack |
| `list` | List all worktrees |
| `remove` | Remove worktree, clean symlinks, prune branches |
| `cleanup` | Remove worktrees whose branches are merged |
| `path` | Print the worktree path for an issue ID |
| `path --hosted` | Print the hosted lane path |
| `exists` | Check the worktree path for an issue ID |
| `merged` | Print the commit the issue tree's pull request merged as |
| `release-branches` | Delete the origin branches named for an ended item whose work the default branch holds |
| `check` | Pre-create git state check (JSON: uncommitted, unpushed) |
| `push` | Push worktree branch to remote |
| `fix-links` | Restore configured symlinks |
| `repair-links` | Restore configured symlinks, run by the git hooks |
| `codex-setup` / `codex-branch` / `codex-cleanup`, `claude-setup` / `claude-cleanup` | App-created worktree hooks |

- `repair-links` never destroys untracked data.
- `create` is a new-work claim, not a discovery command. Existing ownership exits 75.
- Inspect or monitor owned work. Never give it a second implementer.
- Rebase a branch through `worktree push`, `create --restack` or `create --reuse`.

## Policy-blocked rebase (cherry-pick replay fallback)

When an execution policy rejects top-level `git rebase` porcelain:

- Never retry the porcelain.
- Never substitute a raw `--force` push.
- Add `--replay` to the guarded restack (`create --help`). The controls stay `restack continue|skip|abort <ID>`.

## Read when

- When wiring Codex Desktop or Claude Code to run the app-created worktree hooks, read [references/hooks.md](references/hooks.md).
- When a worktree's `.agents` entry is broken, follow [workflows/repair-agent-links.md](workflows/repair-agent-links.md).
- When claiming, refreshing or releasing a worktree lease, or judging whether one is stale, read [references/session-guard.md](references/session-guard.md). `worktree-session-guard --help` gives the guard's commands, exit codes and `--repo` scope.
- Before installing JS dependencies in a worktree, read `worktree --help` § Dependencies. It owns install and linked-`node_modules` behavior.

## Session guard (ownership leases)

`scripts/worktree-session-guard` stops cleanup from destroying a claimed worktree. Its lease is a native Git worktree lock whose reason line carries the owner and a heartbeat.

## Recovering a failed removal

- Keep the first `remove` failure's diagnostic with the lane owner's records. It names the repository, worktree path, retained branch and observed registration and directory state.
- Follow the failure or refusal's manual recovery steps from the main checkout.

## Reclaiming build output

`cleanup --targets-only` prunes build output. It keeps the worktree, its branch and every tracked and untracked source file. It previews by default and deletes only under `--apply`.

1. Run it from the main checkout.
2. Read the preview.
3. Repeat with `--apply`.

It skips every leased worktree, with one exception: `--worktree PATH --owner ID` lets the session holding a worktree's lease prune that one worktree's Cargo profiles, with no retention window.

## Configuration

**Symlink only what git does not carry.**
