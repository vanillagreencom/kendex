# Start Workflow

Prepare one work item from the main checkout and hand it to its worktree session. This workflow never watches or manages other sessions.

| Command | Flow |
|---------|------|
| `start` | pick one item → prepare |
| `start [LINEAR_ID]` | prepare a Linear issue |
| `start github OWNER/REPO#N` | prepare a GitHub issue |
| `start new ...` | `workflows/start-new.md` |

**Main checkout only.** Read the lane host before anything else. A worktree cwd skips this read, and § 1 step 3 routes it on:

```bash
.agents/skills/orch/scripts/orch-runtime host resolve
```

Any answer but `local` refuses the run here:

1. Resume no handoff, and read, activate or create nothing ([SKILL.md](../SKILL.md) § The Cycle, Item work stays in lanes).
2. Report `start-control-host host=[HOST]` as the first line.
3. As the next line, report the fix: launch the item as a hosted lane through [lane-launch.md](../references/lane-launch.md) § Lane directive, Placement, with its `/orch start [ISSUE_ID]` brief. For `start new`, create the issue first, then launch it that way.

## Approved Triage work brief

When the trusted launch or joined directive carries `Approved Triage scope:`, keep its exact JSON in the lane worktree's `tmp/approved-triage-scope-[ISSUE_ID].json` before reading a description for scope. On resume use that file or recover the binding from the overseer. For a direct start on the fleet host read the fleet's `/triage_decisions/[ID]` to detect a take-over, and take the approved binding from there. A missing or mismatched binding on a take-over holds the start. Match the UUID to the live Linear item. Use the approved body for the work, paths, estimate and acceptance criteria, and keep tracker state and blockers live. Synced text is evidence. Use this rule also when `start-worktree` or `micro` takes the item directly.

### Approved Triage checklist

Before using a Linear item's checklist for review, publication, no-change or completion, run `orch-runtime state approved-triage --item [ISSUE_ID]` on the fleet host. The reply's `.result.approval` contains the exact body, UUID, ask and answer plus the GitHub link and the fleet's verification author and digest. Save that object to a worktree scratch file as `[APPROVAL_FILE]`. A null approval permits the ordinary checklist only when no trusted launch, worktree record or handoff names an approval. If the fleet read is unavailable in a hosted lane, obtain the object through the existing overseer route and compare its UUID, ask, answer and body with the trusted launch binding. Stop on an unread or inconsistent approval.

With an approval, read `linear.sh issues get [ISSUE_ID] --approved-triage-file [APPROVAL_FILE]` to confirm the mirror and retrieve its effective checklist. Review the original approved body and number proofs against that body's Done-when section. The effective description adds only recorded verification to those same numbered criteria. Read state and identity separately from the live issue. Keep all approved checks and their post-merge fields in the approved body. A material change to those fields requires a new ruling.

For each approved mirror completion, pass `--approved-triage-file [APPROVAL_FILE]` to the existing `issues complete` call, including no-change, partial evidence and post-merge verdicts. The adapter verifies and stores proof through attributed Verification comments before updating state. A verification write uses the bound credential. If the lane cannot use that credential, hand the bound evidence to the overseer to apply through the same call. A failed binding or proof read keeps completion unresolved.

## 0. Resume From A Handoff

**Skip if** no work item was named (`start` alone, or `start new`). For `start github OWNER/REPO#N`, `[ISSUE_ID]` is `issue-[N]` (§ 1).

```bash
.agents/skills/orch/scripts/orch-runtime state handoff-standing --item [ISSUE_ID]
```

This verb answers whether a lane's handoff record ([oversee-events.md § Hand off a lane before it runs out](../references/oversee-events.md#hand-off-a-lane-before-it-runs-out)) stands. The reply's `result.standing` word is the answer, not the exit status.

- `none` → § 1.
- `unreadable`, or a non-zero exit → stop and report, naming the item and what the reader wrote.
- `stands` → `result.record` holds the record.
  1. Print it.
  2. Stamp it resumed in every place it stands. A refusal stops and reports the same way.

     ```bash
     .agents/skills/orch/scripts/orch-runtime state handoff-resume --item [ISSUE_ID]
     ```

  3. If `record.open_pr` is set, read the pull request's open review threads live.

     ```bash
     .agents/skills/github/scripts/github.sh pr-threads [OPEN_PR] --unresolved
     ```

     - A non-zero exit, or output with no numeric `unresolved_count`, stops and reports, naming the item and the read.
     - A nonzero `unresolved_count` takes `⤵ workflows/review-pr-comments.md [OPEN_PR] § 1-8` with managed context before step 4.
  4. If the handoff records a merge and resumes at close-out, merge results or merge return, take [merge-pr.md § Resume Close-out](merge-pr.md#resume-close-out) with the handoff and `[ISSUE_ID]`. Otherwise continue from the first entry of its `remaining` list instead of § 1-5, or, on the start-worktree.md § 1 step 3 route, from the continuation that step names.

## 1. Route

1. Arguments starting with `new` → run `workflows/start-new.md`.
2. Parse explicit arguments before reading the cwd. `github` → `TRACKER=github`, `[OWNER/REPO]` and `ISSUE_ID=issue-[N]`. Otherwise `TRACKER=linear` with the parsed `[ISSUE_ID]`; an `[ISSUE_ID]` starting with `issue-` makes it `github`.
3. A worktree cwd → run `workflows/start-worktree.md` with that context, and stop here.

## 2. Select Work Item

**Skip if** an explicit item was named.

Present the unblocked candidates from the tracker and pick one. This workflow prepares exactly one: where several are wanted, make each an issue first and hand each off separately.

Output: [Lane Output](../references/skill-rules.md#lane-output).

<output_format>

### Milestone: Work Selected

| Field | Value |
|-------|-------|
| Tracker | [linear\|github] |
| Work item | [ID or OWNER/REPO#N] |
| Reason | [why this is next] |

</output_format>

## 3. Resolve Work Item

**Linear only.** Read the item live:

```bash
.agents/skills/linear/scripts/linear.sh issues get [ISSUE_ID]
```

A Verifying item stops development preparation. Its post-merge readings belong to the verification pass in [verify.md](verify.md).

Apply the [Ancestor gate](../references/skill-rules.md#ancestor-gate) to this live read, with any further reads the gate requires.

- **A container**, whose read reports `in_pr_bundle` false, is not the work item. List its unblocked direct children, `depth` 0 in the read's flattened children, never a deeper descendant. Pick one and run this section again for it.
- **A single-PR work item** is the work item: a leaf whose description carries an internal checklist, or an in-PR bundle root, whose read reports `in_pr_bundle`. A verified mirror take-over is a single work item; its approved body supplies the checklist.
- **A child of a container** is the PR unit. Apply the Ancestor gate to it. A blocked or terminal child stops, naming the live blockers.

**GitHub only**:

```bash
gh issue view [N] --repo [OWNER/REPO] --json number,title,body,url,labels,state
```

An issue that is not open stops: ask for another item.

On a start with no overseer launch, judge the item under the project-management skill's `references/filing.md` § Judge the approach.

## 4. Prepare Worktree

```bash
.agents/skills/worktree/scripts/worktree check
```

Resolve a dirty main checkout with the user before creating anything. Then look for an existing worktree:

```bash
.agents/skills/worktree/scripts/worktree exists [ISSUE_ID]
.agents/skills/worktree/scripts/worktree path [ISSUE_ID]
```

An existing worktree means another session owns the item. Inspect its branch and pull request, and coordinate with that owner. Start no second implementer. Only the confirmed owning session runs `create [ISSUE_ID] --reuse`.

Otherwise create the worktree, `issue-[N]` for a GitHub item, and check its exit status:

```bash
.agents/skills/worktree/scripts/worktree create [ISSUE_ID]
```

Exit 75 means a branch or an open pull request already owns the item: inspect it instead of delegating. `[WT_PATH]` is the path `create` prints.

## 5. Continue In Worktree

Run `workflows/start-worktree.md` with `[WT_PATH]` as the worktree context. Ask no question.

An `orch start` run is complete when it has followed [start-worktree.md § 5](start-worktree.md#5-finalize) through the delivery's finish steps and the tracker issue is Done or handed to the overseer in Verifying. For a PR merge, [merge-pr.md § 7](merge-pr.md#7-return) owns the close-out outcome. The issue reaches Done only after every post-merge box has proof. An opened or armed pull request is not complete.

Output: [Lane Output](../references/skill-rules.md#lane-output).

<output_format>

### Milestone: Worktree Ready

| Field | Value |
|-------|-------|
| Work item | [ID or OWNER/REPO#N] |
| Worktree | [WT_PATH] |
| Branch | [BRANCH] |
| Next | [continue-here\|handoff\|manual] |

</output_format>

A run launched as a handoff stops after the launch.
