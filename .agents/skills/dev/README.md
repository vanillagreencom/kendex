# Dev Workflows

Implementation and review-fix workflows for coding agents. The orch skill assigns the work and receives the completed change.

## Features

- Guide an agent through planning, implementation, validation and commit.
- Apply or decline review findings with recorded reasons.
- Return the commit, validation result and review needs to the primary agent.

## Install

```bash
kendex add vanillagreencom/kendex --skill dev
```

## How it works

The primary agent assigns an issue and a worktree. The implementation agent reads the issue and changes the assigned files. It runs the project checks and commits the result. It writes a completion record and sends the result to the primary agent.

## Setup

kendex installs the required skills beside dev. Add linear for Linear issues. The orch skill assigns implementation and review-fix work.

Set `DEV_VALIDATE_CMD` in `kendex.settings.toml` under `[env]` to the project's full test, lint and typecheck command. The agent refuses to validate while it is empty and reports the setting to set. Make the command read `DEV_VALIDATE_CLASS`. Each validation command, and the selector's preview of a run, receives:

- `DEV_VALIDATE_CLASS`: `render`, `trivial`, `micro`, `small` or `standard`.
- `DEV_VALIDATE_DOCS_ONLY`: `true` or `false`.
- `DEV_VALIDATE_PATHS`: the path to a file listing the changed paths.
- `DEV_VALIDATE_BASE`: the base commit a range or ci run compares from; empty where the run has none, as for a full or docs run.
- `DEV_VALIDATE_MODE`: `full`, `range`, `docs` or `ci`: the mode the run resolved, or for the selector's preview the mode the start asked for, except `docs` for a docs-only change.
- `DEV_VALIDATE_SCOPED`: `true` where the runtime runs the selector as the command, scoped to the change; `false` otherwise.
- `DEV_VALIDATE_CI_EVENT`: the event required CI proves the head on, empty where CI does not take the run.
- `DEV_VALIDATE_CI_ADMISSION`: `admitted` or the `ci-fallback=` cause, empty where no admission was read.

For merge-group-admitted selector previews and scoped merge-group selector executions, `DEV_VALIDATE_MERGE_GROUP_CONTEXT` names an absolute path to the runtime's JSON file. The file holds `version` (integer `1`), `base` (full comparison commit ID), `tree` (full snapshot tree ID), `paths` (distinct UTF-8 repository-relative paths with rename detection disabled), `change_class` and optional `purpose`. An unreadable context fails scoped validation.

When `purpose` is `final-publication`, the runtime executes the scoped selector on the whole-branch comparison without a preview. The project's selector owns coverage. Omit a local check only when the consumer's merge-group selection for that comparison proves the check with the same scope and platform. Run the uncovered checks and fail with the cause if coverage cannot be read or verified. See [Final head proof](../orch/references/publication.md#final-head-proof) for the publication gate.

With `purpose` absent, the final scoped preview and execution receive the same captured values. Previews include CI mode resolution and intermediate review checkpoints. For an admitted fix that defers to the queue, the preview uses the whole branch comparison from its landing base. If that preview is unreadable and the stamped comparison differs, the runtime previews the stamped comparison for local selector execution. An unreadable selection there keeps the stamped range or full fallback. A covered clean-restack start only records required CI as pending. An unnarrowed merge-group conflict restack uses the guarded restack base. A narrowed run uses its comparison commit, which `DEV_VALIDATE_BASE` also names. Orch's merge-pr-restack.md defines how the run chooses its source. In a narrowed run, `base`, `paths`, `DEV_VALIDATE_BASE` and `DEV_VALIDATE_PATHS` describe the comparison, and `change_class`, `DEV_VALIDATE_CLASS` and `DEV_VALIDATE_DOCS_ONLY` stay the whole branch's against the restack base.

Set `DEV_VALIDATE_RANGE_CMD` to a command that validates only the changes since the commit in `DEV_VALIDATE_BASE`. Review-fix rounds and orch restacks use it when they need local validation. Orch's merge-pr-restack.md defines the restack route.

`DEV_VALIDATE_SELECTION_CMD`, optional, owns changed-file selection: a docs-only tree runs its scoped text suites. With no selector, `DEV_VALIDATE_TEXT_CMD`, optional, supplies the text checks. With neither, the runtime records the range or full command it runs.

Set `DEV_VALIDATE_CI_CONTEXT` to the required status check whose run proves the checks assigned to CI. See [Validation entry](references/validation.md#validation-entry) for when the worker runs the selector and when required CI holds the proof.

A local run has no time limit: the executor ends it as stalled only after the start's `quiet-secs`, 660 seconds, with no output, no new process and no CPU work, and the wait then prints `validate=FAILING cause=stalled`. The agent's wait ends when the run does.

Set project instructions in `kendex.toml` under `[skill-instructions]`.

## Licence

MIT, in the repository's LICENSE file.
