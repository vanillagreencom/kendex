# Dev Implementation Workflow

Delegate one implementation round to a dev agent, then accept the round from its receipt. A single issue takes one round. A bundled issue takes one round per agent group, one group after another. Run the workflow first line to last for each round.

| Command | Behavior |
|---------|----------|
| `dev-start` | Implement the current branch's issue |
| `dev-start [ISSUE_ID]` | Implement a specific issue |
| (from start-worktree / review-pr) | Managed lifecycle with caller context |

**Caller context** (via `⤵`): `worktree`; `lifecycle`, `"managed"` (return at § 4) or `"self"` (default); `issue_id`, the workflow-state key ([workflow-state.md § Keys](../schemas/workflow-state.md#keys)), never the bare GitHub issue number.

## Start

1. **Issue.** With `lifecycle: "managed"`, `ISSUE_ID` is the caller's `issue_id`. With `lifecycle: "self"`, it is the argument, or else the branch's issue:

   ```bash
   .agents/skills/orch/scripts/git-context issue-from-branch .
   ```

2. **Tracker.** Resolve `TRACKER` per [SKILL.md § Tracker Resolution](../SKILL.md#tracker-resolution). Run the [Linear launch preflight](#linear-launch-preflight) now, before any workflow state exists.

3. **Worktree.** With `lifecycle: "managed"`, `[WORKTREE_PATH]` is the caller's `worktree`. Otherwise:
   1. Apply the worktree-scope rule of [SKILL.md § Workflow Execution](../SKILL.md#workflow-execution) and pick `[DIR]`. Inside a worktree it is `.`; from the main checkout it is the path `.agents/skills/worktree/scripts/worktree path [ISSUE_ID]` prints.
   2. Where the item has no worktree, ask the user before creating one.
   3. Resolve the root, which fills every `Worktree:` line below:

      ```bash
      .agents/skills/orch/scripts/git-context repo-root "[DIR]"
      ```

4. **State.** Check whether the item's workflow state exists:

   ```bash
   .agents/skills/orch/scripts/orch-runtime state exists --item [ISSUE_ID]
   ```

   Where the reply's `exists` is `false`, read the branch, then create the state with it:

   ```bash
   .agents/skills/orch/scripts/git-context branch [WORKTREE_PATH]
   ```

   ```bash
   .agents/skills/orch/scripts/orch-runtime state init --item [ISSUE_ID] --worktree [WORKTREE_PATH] --branch "[BRANCH]"
   ```

### Linear launch preflight

**Linear only.** Read the item; the plain read carries the bundle and its `in_pr_bundle` flag:

```bash
.agents/skills/linear/scripts/linear.sh issues get [ISSUE_ID]
```

Apply the [Ancestor gate](../references/skill-rules.md#ancestor-gate) to this read, with every further read the gate requires:

- Refuse a container before writing anything. Name its unblocked children as the startable items.
- Stop on a blocked item, naming its live blockers.
- An item the read reports `in_pr_bundle` takes the gate's in-PR bundle rule; delegate it as a [bundled issue](#bundled-issue). A verified mirror take-over's approved brief defines a single issue.

Stop on any refusal before stamping or delegating.

## 1. Determine Agent

Read the item's labels:

```bash
# Linear
.agents/skills/linear/scripts/linear.sh graphql --query 'query { issue(id: "[ISSUE_ID]") { labels { pageInfo { hasNextPage } nodes { name } } } }'
# GitHub
gh issue view [N] --repo [OWNER/REPO] --json labels --jq '.labels[].name'
```

Select the agent through [dev § Implementer selection](../../dev/SKILL.md#implementer-selection). `[LABELS]` is these labels, comma-separated, or `none`.

## 2. Delegate

Apply [Delegation](../references/skill-rules.md#delegation) for the target worktree before reusing a stored dev agent or starting a new one. Persistence follows [Agent Lifecycle](../references/skill-rules.md#agent-lifecycle).

Run the steps below for every delegation: once for a single issue, once per group of a bundled issue. Run each command as its own tool call.

1. **Preflight.** Run the [Linear launch preflight](#linear-launch-preflight) again from current facts, a managed entry included.
   - An earlier preflight, the caller's or the start's, does not replace it.
   - For a bundle, this read gives the pending sub-issues and the parent's title.

2. **Base.** Record the checkout's HEAD as the round's base, `pre_delegate_sha`. On a hosted relaunch, record the HEAD of the launched checkout, including any rebase:

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-round","step":"base","worktree":"[WORKTREE_PATH]"}'
   ```

3. **Standing round.** Read the item's last dev round:

   ```bash
   .agents/skills/orch/scripts/orch-runtime state get --item [ISSUE_ID] /dev_round_id
   ```

   A bundled group's predecessor leaves it set. Where it is not null, reconcile that round before the new one supersedes it:

   1. Write `[WORKTREE_PATH]/tmp/orch-op-[ISSUE_ID].json` with the harness file tool as `{"op": "reconcile-round", "round_id": "[PRIOR_DEV_ROUND_ID]"}`.
   2. Run it with the `op --request` command of [Close The Round's Stages](#close-the-rounds-stages).

   A run the reply reports `live` keeps running under the superseded round.

4. **Mint the round.** Write `[WORKTREE_PATH]/tmp/orch-op-[ISSUE_ID].json` with the harness file tool as `{"op": "begin-round", "kind": "dev"}`, then run it:

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request [WORKTREE_PATH]/tmp/orch-op-[ISSUE_ID].json
   ```

   `[DEV_ROUND_ID]` is the reply's `.result.report.round_id`. The one write mints the token, supersedes the open dev stage and opens the new one ([workflow-state.md](../schemas/workflow-state.md) `stages`). The implementation request may carry two more members:

   - `"group": {"n": [N], "of": [GROUPS]}` for a bundled group: group `N` of `GROUPS`, counted from 1, `N` no greater than `GROUPS`.
   - `"exception": {"by": "overseer", "id": "[ENVELOPE_ID]", "excused": ["[CHECK]"]}`, only where the overseer's answer to this lane's question grants the round known failing checks.
     - With `"by": "owner-directive"`, the owner's directive grants them.
     - Name each check whole, as a receipt's `failing` list names it, or its `FAILING:` text split on commas where it has no list.
     - Write the same JSON to `[WORKTREE_PATH]/tmp/round-exception-[ISSUE_ID].json` with the harness file tool, for the brief's `Exception:` line.
     - The exception needs a non-empty `id` and at least one check.

5. **Prune.** Apply [Round Closure](../references/skill-rules.md#round-closure)'s cleanup condition to the round's prune. Where it applies, write `[WORKTREE_PATH]/tmp/prune-round-[ISSUE_ID].json` with the harness file tool as `{"op": "prune-round", "field": "dev"}`, then run it:

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request [WORKTREE_PATH]/tmp/prune-round-[ISSUE_ID].json
   ```

6. **Delegation time.** For a `dev-implement` delegation, take [Bind the implementation round](#bind-the-implementation-round) first. Record the time after any prune ([Round Closure](../references/skill-rules.md#round-closure) step 4):

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-round","step":"delegated","round":"dev"}'
   ```

7. **Admission request.** Write `[WORKTREE_PATH]/tmp/validation-admission-[ISSUE_ID]-[DEV_ROUND_ID].json` with the harness file tool as `{"op": "record-validation-admission", "round_id": "[DEV_ROUND_ID]"}`. The brief's `Validation admission:` line is the exact command the dev agent runs before each validation start.

8. **Near-ceiling lines.** Read them:

   ```bash
   .agents/skills/orch/scripts/orch-runtime state get --item [ISSUE_ID] /near_ceiling
   ```

   The brief renders one `Near-ceiling:` line per entry.

9. **Admitted paths.** Read the lane's admitted set from its opening brief's `Admitted paths:` line, which the runtime fills from the lane record.
   - After publishing a bounded lane's branch, take [Edits after publication](../references/lane-launch.md#edits-after-publication).
   - A successful answer to the lane's widening or narrowing ask replaces it with the entire set ([lane-launch.md § Shared files](../references/lane-launch.md#shared-files)).
   - A `joined` directive's `Admitted paths:` line replaces it too: the line names the set the join widened. So does an `unjoined` directive's: the line names the set the unjoin narrowed. The runtime sends that line only where the lane's record renders one ([lane-directive.md § Brief file](../references/lane-directive.md#brief-file) item 1), so a lane that opened with no line stays unbounded through every join.
   - Render the brief's `Admitted paths:` line from the paths requested for a post-publication edit. In all other cases, copy the current set's JSON array or object unchanged, including an object with an empty `include`.
   - A lane whose opening brief carried no such line, and a session that is not a lane, render none.

10. **Spawn.** For a mirror take-over, verify the saved [approved Triage work brief](start.md#approved-triage-work-brief) against this preflight's live UUID. Pass its exact worktree file in the single-issue brief. Delegate with the [single issue](#single-issue) or [bundled issue](#bundled-issue) brief, and arm the watchdog per [Round Closure](../references/skill-rules.md#round-closure). On Codex, resolve the spawn parameters first:

    ```bash
    .agents/skills/agent-runtime/scripts/agent-runtime subagent spawn --harness codex [AGENT_TYPE]
    ```

11. **Record the session.** After each spawn:

    ```bash
    .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-agents","step":"child-open","agent_type":"[AGENT_TYPE]","agent_id":"[AGENT_OR_TASK_ID]","runtime_agent_type":"[RUNTIME_AGENT_TYPE]","agent_type_fallback":[FALLBACK_REASON_JSON_OR_NULL]}'
    ```

### Bind the implementation round

For a single hosted approved Linear mirror whose implementation round carries no exception, send `Hosted approved no-change: bind [DEV_ROUND_ID]` as the first line of a [lane-mail ask](../references/skill-rules.md#lane-mail). Wait for the fleet controller to confirm the binding before recording the delegation time. The controller follows [Hosted approved no-change](#hosted-approved-no-change).

If the controller reports `hosted-no-change-relaunch` for a round from a prior attempt, restart § 2 at Preflight on the current confirmed launch. Follow through delegation and acceptance using the new round's receipt. If the current launch or its worktree is unconfirmed, report the refusal and wait for confirmation before proceeding.

On a fresh round of a confirmed retained launch or a same-attempt replacement from [Stalled round](../references/skill-rules.md#stalled-round), continue with patch work if the controller reports `hosted-no-change-head-unpublished` or a provider refusal with cause `no-change-moved` or `no-change-dirty`. Use the recorded base and tell the implementer the unbound round cannot end with no change. Hold on other refusals.

### Single issue

<delegation_format>
Follow workflow: .agents/skills/dev/workflows/dev-implement.md

Issue: [ISSUE_ID]
Worktree: [WORKTREE_PATH]
Round ID: [DEV_ROUND_ID]
Artifact Key: [ISSUE_ID]
Labels: [LABELS]
Validation admission: .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request [WORKTREE_PATH]/tmp/validation-admission-[ISSUE_ID]-[DEV_ROUND_ID].json
[Where the round began with an exception: "Exception: [WORKTREE_PATH]/tmp/round-exception-[ISSUE_ID].json — pass it as --exception-file beside a FAILING run of an excused check"]
[For each near_ceiling line read from workflow state: "Near-ceiling: [LINE]"]
[Where step 9 holds a set: "Admitted paths: [SET]"]
[For a verified mirror take-over: "Approved Triage scope file: [WORKTREE_PATH]/tmp/approved-triage-scope-[ISSUE_ID].json"]
</delegation_format>

A GitHub item replaces the `Issue:` line with `GitHub Issue: [OWNER/REPO]#[N]`. `Artifact Key:` stays `[ISSUE_ID]`, never `OWNER/REPO#N`.

### Bundled issue

1. Group the pending sub-issues by `agent:[TYPE]` label, and order the groups per [references/skill-rules.md § Sequencing](../references/skill-rules.md#sequencing).
2. Run the groups one after another: § 2 with the round's `group`, then § 3, then the next group.
3. Every group but the last may hand its work over to the next. The last group's round always validates, and only its acceptance runs the bundle's tracker validation.

Between groups, read each completed sub-issue's comments for a `Handoff Notes` section and combine them into the next group's brief.

<delegation_format>
Follow workflow: .agents/skills/dev/workflows/dev-implement.md

Parent: [ISSUE_ID]
Sub-Issues:
↳ [SUB_ISSUE_1] (completed): [TITLE]
↳ [SUB_ISSUE_2]: [TITLE] | blocks: [SUB_ISSUE_3]
↳ [SUB_ISSUE_3]: [TITLE] | blocked by: [SUB_ISSUE_2]

Worktree: [WORKTREE_PATH]
Round ID: [DEV_ROUND_ID]
Artifact Key: [ISSUE_ID]
Group: [N] of [GROUPS]
[Where N is below GROUPS: "Hand-over: this group may commit its work and write its receipt with --validate handed-over; the last group validates"]
Labels: [the parent's labels and every sub-issue's labels, each once, comma-separated, or none]
Validation admission: .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request [WORKTREE_PATH]/tmp/validation-admission-[ISSUE_ID]-[DEV_ROUND_ID].json
[Where the round began with an exception: "Exception: [WORKTREE_PATH]/tmp/round-exception-[ISSUE_ID].json — pass it as --exception-file beside a FAILING run of an excused check"]
[For each near_ceiling line read from workflow state: "Near-ceiling: [LINE]"]
[Where step 9 holds a set: "Admitted paths: [SET]"]
Parent Title: [PARENT_TITLE — the `.title` from the preflight bundle read, verbatim]

**Work pending issues only** (completed ones are listed for context). Complete blockers before blocked issues.

**Scope**: implement YOUR assigned sub-issues only. You may fix or connect prior agents' code, but do not implement work belonging to another agent's pending sub-issues.

Current status of the bundle: [what other agents already did]

Handoff from prior agents:
[[ISSUE_ID] (agent:[TYPE])]:

- [extracted handoff notes]
</delegation_format>

## 3. Accept The Round

Accept from **A**, the receipt on disk, and **B**, git and the tracker. The agent's return message is display only. Run A and B when the § 2 watchdog answers or its deadline passes; never wait on a message.

### Paths ask

Before A, check for `[WORKTREE_PATH]/tmp/paths-ask-[ISSUE_ID]-[DEV_ROUND_ID].md`. This is the list [dev § Round Contract](../../dev/SKILL.md#round-contract) writes when it stops an edit outside the current set. A CI fix uses the file [ci-fix.md § Edit bounds](ci-fix.md#edit-bounds) names.

1. Send the file as one ask: `lane-mail ask --item [ISSUE_ID] --file [FILE]` ([skill-rules.md § Lane mail](../references/skill-rules.md#lane-mail)). Wait for the answer.
2. A successful answer replaces the entire current `Admitted paths:` set. A direct CI fix takes its edit check again under [ci-fix.md § 3.1](ci-fix.md#31-direct-fixes). For a delegated fix or implementation, start a fresh round with the new set:
   - an implement round through § 2;
   - a fix round through [dev-fix.md § 2](dev-fix.md#2-delegate) step 4;
   - a PR-comment fix round through [review-pr-comments.md § 6.1](review-pr-comments.md#61-delegate-fixes).
   - a CI fix through [ci-fix.md § 3.2](ci-fix.md#32-delegated-fixes), with a fresh CI token.
3. An answer that refuses a path changes the scope. Follow the overseer's direction before resuming, and leave refused paths out of all edits.

A session that is not a lane delegates no `Admitted paths:` line, so its rounds write no such file.

### Check A

Read the round's token, then check its receipt:

```bash
.agents/skills/orch/scripts/orch-runtime state get --item [ISSUE_ID] /dev_round_id
```

```bash
.agents/skills/orch/scripts/orch-runtime dev-return --text check --worktree [WORKTREE_PATH] --issue [ISSUE_ID] --round-id [DEV_ROUND_ID_FROM_PREVIOUS_COMMAND]
```

A is the reply's `verdict`:

| Verdict | The receipt |
|---|---|
| `accept` | Valid; its run passed, or ended `no-verdict`. |
| `accept-excused` | Valid; its run failed only on checks the round's exception excuses. |
| `no-change` | Valid; it ran no check and quotes, as `no_change`, the item's sentence that permits ending the round with no change ([dev-return.md § No-change receipt](../schemas/dev-return.md#no-change-receipt)). |
| `hand-over` | Valid; a group that is not the last committed its work and handed it over. |
| `wait` | Missing. |
| `retry` | Present but failing a gate the reply's `reason` names, or a valid receipt with a failing run no exception excuses. |

- The check selects the receipt of the run the round's newest `validate` stage names ([dev-return.md § Identity](../schemas/dev-return.md#identity-the-round-id)), and matches its `round_id`.
- Read every receipt field below from the reply's `path`, and carry that path to submit.
- The check records the round entry's kind and the run's validation time as [artifact-checks.md § Receipt check answers](../references/artifact-checks.md#receipt-check-answers) states; a retry or an escalation keeps that time.

### Check B

`B = pass` only when every check below passes:

```bash
.agents/skills/orch/scripts/orch-runtime state get --item [ISSUE_ID] /pre_delegate_sha
```

```bash
.agents/skills/orch/scripts/git-context head [WORKTREE_PATH]
```

```bash
git -C "[WORKTREE_PATH]" status --porcelain
```

```bash
.agents/skills/linear/scripts/linear.sh issues validate-completion [ISSUE_ID] --include-children-of [ISSUE_ID]
```

- **HEAD.**
  - On `no-change`, B reads no HEAD; the check's answer already holds the unmoved HEAD.
  - On `hand-over`, HEAD must differ from `pre_delegate_sha`.
  - On `accept-excused`, the selected receipt's `.commit` must equal HEAD; an unchanged HEAD is allowed. Read its begun exception by adding `--round [DEV_ROUND_ID] --exception-file [EXCEPTION_FILE]` to the proof command below.
  - Otherwise HEAD must differ from `pre_delegate_sha`, unless it did not move and the round's proof stands for HEAD's tree. Read the tree, then run the runtime's proof reader over the round's `validate` entries:

    ```bash
    git -C "[WORKTREE_PATH]" rev-parse "HEAD^{tree}"
    ```

    ```bash
    .agents/skills/orch/scripts/orch-runtime read-proof --item [ISSUE_ID] --need round --tree [TREE]
    ```

    Its `.result.proof` judges the unmoved HEAD:

    - `complete` passes.
    - `pending` passes. Only a `ci` run's pass answers it, and it means what [submit-pr.md § 1.1](submit-pr.md#11-preflight)'s `pending` row means: the commit is accepted with required CI pending after publication.
    - `missing`, or a refusal, fails.

- **Clean tree.** `status --porcelain` must print nothing. The runtime does not check the tree on a hand-over; this check does.
- **Tracker.** **Linear only**, and only on a final acceptance: a single issue's round, or a bundle's last group.
  - Every row must report `state_ok`: `[.results[].state_ok] | all`.
  - A hand-over group runs no tracker validation.
  - GitHub and ad-hoc rounds skip it; their B is the HEAD rule and the clean tree.

`--include-children-of` expands the bundle's children and the audit-created sub-issues worked in this session. The linear skill's `validate-completion` contract judges them.

- The session root stays In Progress or In Review before merge.
- Carry the qualified started children into submit-pr's child `Closes` lines and merge-pr's post-merge completion step.

The acceptance posts the item's summary comment after the close, so B never waits on it.

### Stalled round

A round that meets the [Stalled round](../references/skill-rules.md#stalled-round) conditions goes to `orch-runtime round --text recover`, whatever B reads. Never nudge or re-message its agent.

1. Reconcile the round's admitted runs first, so a lost or stopped run is a closed stage before the round is replaced:
   1. Write `[WORKTREE_PATH]/tmp/orch-op-[ISSUE_ID].json` with the harness file tool as `{"op": "reconcile-round", "round_id": "[DEV_ROUND_ID]"}`.
   2. Run it with the `op --request` command of [Close The Round's Stages](#close-the-rounds-stages).
2. Run the recovery per [Stalled round](../references/skill-rules.md#stalled-round).
3. On a `redelegate` line, the printed round id is already `dev_round_id`. Follow the [redelegation steps](../references/skill-rules.md#stalled-round), using § 2 step 5's request file for any prune.

### Acceptance table

The table covers every round that is not stalled.

| A (verdict) | B (git/tracker) | Action |
|---|---|---|
| `accept` | pass | **Accept** and close with `pass` |
| `accept-excused` | pass | **Accept** and close with `pass-excused` |
| `accept` or `accept-excused` | fail | Re-read once, then re-delegate the missing step |
| `hand-over` | pass | Close with `handed-over`, then delegate the next group |
| `hand-over` | fail | Re-read once, then re-delegate the missing step |
| `no-change` | pass | Apply the no-change row's approval hold or close |
| `no-change` | fail | Re-read once, then report and stop |
| `wait` | pass | Send one report-only nudge |
| `wait` | fail | **Not done.** Wait to the deadline, then escalate |
| `retry` | any | Never accept |

Each row's steps:

- **`accept`, pass.** **Accept** even with no return message.
  1. First confirm the receipt's `.commit` equals `git -C [WORKTREE_PATH] rev-parse HEAD`.
  2. With `validate_mode` `ci`, acceptance completes the local edits and leaves the pull request's required CI pending. Submit's exact-head wait supplies the proof.
  3. → Close The Round's Stages with `pass`, then Store Proposed Rules, Store Near-Ceiling Lines and Store QA State.
- **`accept-excused`, pass.**
  1. **Accept** as the `accept` row does.
  2. → Close The Round's Stages with `pass-excused`, then Store Proposed Rules, Store Near-Ceiling Lines and Store QA State.
  3. Tell the caller the round closed `pass-excused` with its exception file.
- **`accept` or `accept-excused`, fail.**
  1. Re-read once after a brief pause.
  2. If B still fails, re-delegate only the missing step: commit the work, or commit or revert the leftover files. No commit is missing where HEAD did not move and the round's proof reads `complete` or `pending`.
  3. Do not proceed.
- **`hand-over`, pass.**
  1. → Close The Round's Stages with `handed-over`, then Store Proposed Rules and Store Near-Ceiling Lines.
  2. Delegate the next group through § 2.
- **`hand-over`, fail.**
  1. Re-read once after a brief pause.
  2. If B still fails, re-delegate only the missing commit, or the commit or revert of the leftover files.
  3. Do not proceed.
- **`no-change`, pass.** Read the echoed `no_change` sentence in the original body from [start.md § Approved Triage checklist](start.md#approved-triage-checklist) for a mirror take-over, or in the item's description from § 2's read otherwise.
  - For a hosted Linear mirror whose launch names an approved checklist, send `Hosted approved no-change: settle [DEV_ROUND_ID]` as the first line of a [lane-mail ask](../references/skill-rules.md#lane-mail) and wait for settlement. The controller follows [Hosted approved no-change](#hosted-approved-no-change). On `hosted-no-change-relaunch`, follow [Bind the implementation round](#bind-the-implementation-round) to restart delegation. The lane ends on a confirmed tracker outcome or another refusal.
  - For an approved Triage item in a confined local lane, report the held comparison and round to the overseer. Stop before Close The Round's Stages. Leave the round and Linear item open for the controller's approved no-change route.
  - Where it permits ending this round with no change → Close The Round's Stages with `no-change`, then Store Proposed Rules, then end the workflow and return `no-change` to the caller.
  - Where it does not, the round is final → Close The Round's Stages with `fail`, then Store Proposed Rules, then end the workflow and report.
- **`no-change`, fail.**
  1. Re-read once after a brief pause.
  2. If B still fails, report the failing check and stop without closing the round.
- **`wait`, pass.**
  1. Do NOT re-run the implementation.
  2. Send ONE report-only nudge: *"re-run only your completion tail — write your dev-return artifact (`orch-runtime dev-return --text write … --round-id [DEV_ROUND_ID]`) and re-report validate status, QA labels, and summary; do NOT re-run the implementation."*
  3. Accept only when a valid receipt for THIS round appears.
- **`wait`, fail.** Wait to the deadline, then escalate per [Round Closure](../references/skill-rules.md#round-closure).
- **`retry`, any.** A receipt for THIS round exists but fails a gate; the reply's `reason` names it.
  - A structurally valid receipt whose `validate` fails may take the one recovery [validation.md § Recovery](../../dev/references/validation.md#recovery) admits, under the original brief, `pre_delegate_sha` and Check B.
    1. The runtime admits the round's next attempt, which writes its own receipt under its own run id.
    2. The check then selects the receipt the round's newest `validate` stage names.
    3. Check A again when that run has ended.
  - A failing selected receipt, or an original that qualifies for no recovery, is final:
    1. → Close The Round's Stages with `fail`, then Store Proposed Rules and Store Near-Ceiling Lines.
    2. Then end the workflow and report, without another validation round.
  - An identity or schema failure gets the report-only nudge of the `wait` row.
  - Never accept a `retry`, and never treat it as absent.

Each Store subsection runs whatever the one before it did. `status: no_pr` in Store Proposed Rules ends only that subsection, not the accept path.

### Close The Round's Stages

The runtime is the one writer of a stage's end ([workflow-state.md](../schemas/workflow-state.md) `stages`).

1. **Runs.** Write `[WORKTREE_PATH]/tmp/orch-op-[ISSUE_ID].json` with the harness file tool as `{"op": "reconcile-round", "round_id": "[DEV_ROUND_ID]"}` and run it:

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request [WORKTREE_PATH]/tmp/orch-op-[ISSUE_ID].json
   ```

   The reply's `runs` rows name each open `validate` entry the call read, with its word. A run still running, or one the runtime could not read past, stays open. For a closed run's timing in the round's report, read `orch-runtime validate entry --record --run-dir [RUN_DIR]`.

2. **Review checkpoint.** For `pass`, `pass-excused` or `handed-over`, read `orch-runtime state get --item [ISSUE_ID] /stages` and find the stage for `[DEV_ROUND_ID]`. Where the stage is open and carries `checkpoint_base`, complete [review-pr.md § Fix Round Checkpoint](review-pr.md#fix-round-checkpoint) before closing it.

3. **The round.** Write `[WORKTREE_PATH]/tmp/orch-op-[ISSUE_ID].json` with the harness file tool as the request below, then run step 1's command again:

   ```json
   {"op": "accept-result", "round_id": "[DEV_ROUND_ID]", "outcome": "[WORD]", "summary_file": "[WORKTREE_PATH]/tmp/completion-summary-[ISSUE_ID].md", "attachments": [SCREENSHOTS]}
   ```

   - `outcome` is the table's word: `pass`, `pass-excused`, `handed-over`, `no-change` or `fail`. `pass-excused` needs an exception the round began with.
   - `summary_file` holds the receipt's `summary`, written with the harness file tool. For a `fix` receipt, use `[WORKTREE_PATH]/tmp/fix-summary-[ISSUE_ID]-[DEV_ROUND_ID].md`. Start it with `## Fix Summary (round [DEV_ROUND_ID])` and a blank line, then the receipt's summary text. Replace a standalone opening `## Fix Summary` heading with the round heading.
   - `[SCREENSHOTS]` is the receipt's `screenshots` as the check echoed it, `[]` where it echoed none.
   - Omit `summary_file` and `attachments` for a bundled round. Its dev agent posts each sub-issue's summary under [dev-implement.md § 9.1](../../dev/workflows/dev-implement.md#91-completion-summary-file), and the parent's under [§ 11](../../dev/workflows/dev-implement.md#11-return-bundled).
   - A single Linear round in a static SSH or confined local lane omits both fields too. After the local round closes, request the summary through [Controller tracker writes](start-worktree.md#controller-tracker-writes). Include the closed round's receipt, summary path, attached evidence URL and every screenshot path in the receipt. A no-change round passes its comparison with no evidence attachment.
   - **GitHub.** Omit both on every close but `no-change`.
     - A `no-change` close on an `issue-N` item names `summary_file`.
     - The runtime posts it on the issue, records it as `summary_comment`, closes the issue as completed, and reports the close as `issue`.
     - Without the file the close is `held`.
   - `authorization`:
     - The lane's own acceptance of its round adds no `authorization`; it skips no ask [communication-modes.md](../references/communication-modes.md) owns.
     - An item keyed `directive-[ID]` adds `"authorization": {"by": "owner-directive", "id": "[ID]"}`, the directive the change was made under; its round needs it.
     - A close adds `"authorization": {"by": "overseer", "id": "[ENVELOPE_ID]"}` only when the overseer has acted on this lane's own question.
     - `[ENVELOPE_ID]` is the id of the envelope in the lane's inbox that answers the lane's `lane-question` for this step, or of an owner's directive the overseer relayed to the lane. A launch ruling, a fleet-log row or a session id is never that id.
     - Only this workflow writes the field.

   After the close, the runtime posts the summary through the tracker CLI where the request named the summary. The controller posts it for a single static SSH or confined local round, after reading the closed round's receipt and the live comments and attachment receipts through Linear.

   - **Fix receipts.** Create a separate comment with the round heading, evidence link and screenshots. For a controller write, prepare the comment body with the same round heading. On retry, read back the comment for that heading. Reuse it when the body and screenshot links confirm the post. Hold the summary ask if the read fails or the existing comment conflicts with the receipt. For a runtime post, read the fix comment receipt at `result.report.summary`. If present, `result.report.summary_comment` still identifies the Completion Summary.
   - **Implementation receipts.** Create or update the item's `## Completion Summary` comment. Before the controller updates it, verify that the current Linear actor is the author. A different or unverified author holds the update. Return the existing comment and evidence links with the hold. Keep earlier links, attach only screenshots still owed for the round, and return the comment ID and attachment result. A posting failure leaves the local acceptance standing and the summary ask unresolved.
   - [Workflow state § Field Definitions](../schemas/workflow-state.md#field-definitions) describes recovery and how a repeat keeps existing links.
   - A failed post, which `result.report.summary.posted` names, leaves the acceptance standing.
   - A repeated close closes nothing again and reports the recorded end and word; it takes no other authorization.

### Hosted approved no-change

On the fleet controller, write this request to scratch and run `orch-runtime op --item [ISSUE_ID] --request [FILE]` from the controller checkout:

```json
{"op":"accept-result","round_id":"[DEV_ROUND_ID]","outcome":"no-change","end":{"hosted_no_change":{"mode":"bind"}}}
```

1. On a `bind` ask, require `.result.report.state == "bound"` and reply with that result or the keyed refusal. The controller binds the current confirmed launch, a fresh undelegated round and its clean HEAD before delegation. It reads GitHub independently to establish that HEAD is an ancestor of the default branch tip or equals the published item branch tip.
2. On a `settle` ask, use `mode: "verify"`. Require `.result.report.state == "verified"`. Read `.result.report.proof` and the approved `.result.report.body`. Continue only when the clause permits the end and the summary supplies the comparison it requires.
3. Change `mode` to `accept` and add the unchanged `proof` object beside it. Run the same command. The controller checks the current approval and bound HEAD, records the proof and asks the hosted record owner to close. The controller reads back the exact closed stage before recording confirmation. The shared host account can invoke the stage transition. Only the controller's confirmation authorizes tracker completion.
4. Require `.result.report.state == "accepted"`, a confirmed summary and matching `completion.issue`, `completion.round_id` and `completion.commit`. On the same launch, retry the same request after an unconfirmed host reply or a failed summary post. A matching closed stage keeps its original end. After a relaunch, require a fresh round on the current attempt even when the prior attempt's stage closed before the reply was lost.
5. Complete the tracker item through [start-worktree.md § 2](start-worktree.md#2-implement) from the controller checkout. Reply to the lane with the tracker outcome or refusal.

### The exception file

A round closed `pass-excused` leaves its exception at `[WORKTREE_PATH]/tmp/round-exception-[ISSUE_ID].json`, the file § 2 step 4 wrote.

- [submit-pr.md](submit-pr.md) and [merge-pr-restack.md](merge-pr-restack.md) pass that path to `orch-runtime read-proof --exception-file`.
- The proof reader counts the failed run as proof only for a round closed `pass-excused` with exactly that exception.

The round's `stages` entry records the same object as its `exception`:

```bash
.agents/skills/orch/scripts/orch-runtime state get --item [ISSUE_ID] /stages
```

Where the file is absent, or a later round's exception replaced it, rewrite it before the proof read: write the closed round's `exception` object from that read to the same path with the harness file tool.

### Store Proposed Rules

1. Read the receipt's `summary`, a failing-validation receipt's included.
2. Where it has no bullet under `### Proposed Rules`, skip to the PR read.
3. For each bullet, write the rule as one JSON string to `[WORKTREE_PATH]/tmp/proposed-rule-[ISSUE_ID].json` with the harness file tool, then append it:

```bash
.agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-comment-ledger","entry":"proposed-rule","file":"[WORKTREE_PATH]/tmp/proposed-rule-[ISSUE_ID].json"}'
```

The entry skips a rule the ledger already holds.

Then resolve the PR from the worktree:

```bash
.agents/skills/orch/scripts/orch-runtime pr view "[WORKTREE_PATH]" --json number,body
```

`status: no_pr` ends this subsection; PR creation reads the stored list. Where a PR exists, read the whole stored list:

```bash
.agents/skills/orch/scripts/orch-runtime state get --item [ISSUE_ID] /pr_comment_review/proposed_rules
```

1. Write the remote `body` to `[WORKTREE_PATH]/tmp/pr-body-proposed-rules-[ISSUE_ID].md` with the harness file tool.
2. Replace only its `## Proposed rules` section with the stored list, or add the section where it is absent.
3. Keep every other line of the remote body.
4. Post that file:

```bash
.agents/skills/github/scripts/github.sh -C "[WORKTREE_PATH]" pr-edit-body [PR_NUMBER] --body-file [WORKTREE_PATH]/tmp/pr-body-proposed-rules-[ISSUE_ID].md
```

Never rebuild the body from the local worktree, and never push a commit from this step. This subsection is the one publisher of proposed rules.

### Store Near-Ceiling Lines

The accept, hand-over and final-retry routes of implement and fix rounds run this subsection. It is the one writer of `.near_ceiling`.

`[NEAR_CEILING_ARRAY]` is the receipt's `near_ceiling` as the check echoed it: a JSON array of strings, `[]` where the round left none.

- It is `null` where the byte-ceiling probe gave no answer; the echoed `near_ceiling_error` names why ([dev-return.md § Fields](../schemas/dev-return.md#fields)).
- On `null`, skip the write and name `near_ceiling_error` in the round's report.

The write replaces the key: state describes the branch as the last recorded round left it.

```bash
.agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-dev-return","near_ceiling":[NEAR_CEILING_ARRAY]}'
```

### Validation status

A lane under an overseer rewrites its status file's validation line from `.validate_rounds` per [lane-launch.md § Lane directive](../references/lane-launch.md#lane-directive). It also lists each `.restack_skips` entry's condition and paths. See the field in [workflow-state.md](../schemas/workflow-state.md) for its writers.

### Store QA State

The implement path only; a fix round has no QA signals or sub-issue set to record. `[QA_LABELS_ARRAY]` is the receipt's `qa_labels`. `[SUB_ISSUE_IDS_ARRAY]` is the bundle's sub-issue ids, `[]` for a single issue.

```bash
.agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-dev-return","qa_labels":[QA_LABELS_ARRAY],"sub_issues":[SUB_ISSUE_IDS_ARRAY]}'
```

In the PR body's `## Done-when evidence` section, map each Done-when item to the files serving it, one `N: text` line per branch-provable box ([publication.md § PR body](../references/publication.md#pr-body)).

- Every round measures against that map, never against its own last state.
- Cut an unmapped hunk unless it is a [landing enabler](../../dev/SKILL.md#engineering-rules).

## 4. Return

**Managed**: return to the parent workflow's next section, naming `no-change` or `pass-excused` where the round closed with that word. **Standalone**: the session is complete.
