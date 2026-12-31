# Start Session Workflow (Worktree)

The whole item session inside its worktree: open the session, implement, publish and review in the order § 2.1 reads, then finalize.

| Command | Flow |
|---------|------|
| `start` / `start [ISSUE_ID]` (from a worktree) | § 1 → § 5 |
| `start github OWNER/REPO#N` (from a worktree) | normalize to `ISSUE_ID=issue-N`, then § 1 → § 5 |

## 1. Open The Session

Set `[TIER]` to `standard` unless the caller supplied it.

1. **Write the status file.** In a lane whose brief names a status file, `tmp/lane-status-[ISSUE_ID].md`, write it before this section's first command. Rewrite it at each step change with what the brief names.

2. **Resolve the item.** Take `[ISSUE_ID]` from the argument, or from the branch:

   ```bash
   .agents/skills/orch/scripts/git-context issue-from-branch .
   ```

   Resolve `TRACKER` per [SKILL.md § Tracker Resolution](../SKILL.md#tracker-resolution). `[WORKTREE_PATH]` is what `git-context repo-root .` prints.

3. **Resume from a handoff.** First establish any [approved Triage work brief](start.md#approved-triage-work-brief). Run [start.md](start.md) § 0 for `[ISSUE_ID]`: its `handoff-standing` read, its stop-and-report rule and its `handoff-resume` stamp.

   - `none` → step 4.
   - For a stamped record on the [merge close-out route](start.md#0-resume-from-a-handoff), take that continuation directly.
   - If a retained relaunch would resume implementation delegation, receipt acceptance or no-change settlement for a hosted approved Linear mirror, take step 6's existing-state branch and tier write, then start at § 2 step 1. The full dev-start workflow mints and delegates the current launch's round and reads its new receipt.
   - Any other stamped record replaces the rest of this file. Take step 6's existing-state branch and its tier write, then continue from the first entry of the record's `remaining` list.
   - A workflow that runs this § 1, such as [small.md](small.md) § 1, names its own continuation.

4. **Refuse what is not one PR's work.** **Linear only**, before any state exists. Apply the [Ancestor gate](../references/skill-rules.md#ancestor-gate) to:

   ```bash
   .agents/skills/linear/scripts/linear.sh issues get [ISSUE_ID]
   ```

   - A Verifying item stops development preparation here. Its post-merge readings are the overseer's ([verify.md](verify.md)).
   - A container stops here, with nothing leased or initialized. List its unblocked children and say this worktree should not exist for it.
   - A blocked item stops here, with nothing leased or initialized. Name the live blockers.

5. **Claim the worktree.** **Skip if** `[WORKTREE_PATH]` is the main checkout, which the guard refuses.

   ```bash
   .agents/skills/worktree/scripts/worktree-session-guard claim [WORKTREE_PATH] --owner [ISSUE_ID] --adopt
   ```

   Pass no `--repo`.

   - Exit 75 means another session holds the lease: coordinate with that owner and go no further.
   - Exit 1 means the guard itself failed: stop and read its message.
   - Never continue unguarded.

6. **Create the record unless it stands.** Read whether it stands, and the branch:

   ```bash
   .agents/skills/orch/scripts/orch-runtime state exists --item [ISSUE_ID]
   ```

   ```bash
   .agents/skills/orch/scripts/git-context branch [WORKTREE_PATH]
   ```

   `[BRANCH]` is that branch output. `result.exists` false → create the record:

   ```bash
   .agents/skills/orch/scripts/orch-runtime state init --item [ISSUE_ID] --worktree [WORKTREE_PATH] --branch "[BRANCH]"
   ```

   `result.exists` true → keep the record and write where this session runs:

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-route","worktree":"[WORKTREE_PATH]","branch":"[BRANCH]"}'
   ```

   Record the caller's tier:

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-route","tier":"[TIER]"}'
   ```

   **Filed review floor.** For a tracker item, use the live description from step 4 or read it now if that step supplied none. Use `linear.sh issues get` for Linear or `gh issue view` for GitHub, under the tracker resolved in step 2. A failed read stops the run. If the owner directive block contains the filed floor defined in [directed-change.md § Escape](../references/directed-change.md#escape), write it with [micro.md § Escape](micro.md#escape)'s `record-route` command under this item key. Keep a wider floor already recorded on the item. A failed write stops the run before a dev or review round starts.

7. **Gate on base freshness.** Every route into a worktree reaches this step, fresh or reused, except a handoff resume (step 3):

   ```bash
   .agents/skills/orch/scripts/base-freshness [WORKTREE_PATH]
   ```

   - Exit 0 → § 2.
   - Exit 4 → rebase through the guarded restack, which also rebases a branch at its published head. Then run the gate again; it must exit 0 before § 2:

     ```bash
     .agents/skills/worktree/scripts/worktree create [ISSUE_ID] --restack
     ```

   - Exit 1, or a restack that cannot complete → run `worktree restack abort [ISSUE_ID]` where it paused, report the divergence and stop. Never review on an unverified base.
     - If the overseer rules a rebuild of reviewed work, read the reviewed head preserved on `recovery/*` and the old pull request's unresolved threads.
     - Before the rebuild's first round, post a carry-or-cut list as a comment on the item. Cite the recovery head and old pull request, list each reviewed fix and unresolved thread, and mark each entry as carried or cut. Use the list to scope the rebuild.
     - Point the rebuild reviewers to that comment. Reviewers compare the rebuild against the list and block on any reviewed fix missing from the rebuild without a cut entry.

## 2. Implement

At the standard tier, read the result of a completed small-tier round:

```bash
.agents/skills/orch/scripts/orch-runtime dev-return --text resume --worktree [WORKTREE_PATH] --issue [ISSUE_ID]
```

- When `action` is `continue`, carry `receipt.path`, `receipt.commit` and the stored QA labels into § 2.1. Skip steps 1–5 and leave `dev_agent` unset for the fix workflow to resolve if needed.
- When `action` is `delegate`, or for a small-tier caller, start at step 1. A refused read stops this pass with its diagnostic.

1. **Run Workflow**: `⤵ workflows/dev-start.md § 1-4 → § 2 step 2` with context `worktree`, `lifecycle: "managed"`, `issue_id`.
2. Parse the return's `Branch`, `Commit`, `QA`, `Validate` and `Summary` lines, the fields dev-implement returns. Where the round closed `no-change` or `pass-excused`, dev-start's managed return also names that word.
3. **A `no-change` return** ends development here, with no review, publication or merge. The round's acceptance closed the round `no-change`. Confirm the comparison stands as the item's Completion Summary under [dev-start.md § Close The Round's Stages](dev-start.md#close-the-rounds-stages).

   **Linear only**:

   For a hosted mirror with an approved launch checklist, the fleet controller completes the item from its own [hosted acceptance](dev-start.md#hosted-approved-no-change). Number the boxes the comparison meets against the approved checklist. Run `orch-runtime op --item [ISSUE_ID] --request [FILE]` on the controller with this request:

   ```json
   {"op":"accept-result","round_id":"[DEV_ROUND_ID]","outcome":"no-change","end":{"hosted_no_change":{"mode":"complete","commit":"[CONFIRMED_HEAD]","evidence":{"1":"[COMPARISON FINDING]"}}}}
   ```

   Use `"evidence": {}` for an item with no boxes. Before calling Linear, the controller checks its recorded confirmation and live readback for the exact attempt, round and HEAD. The evidence cites the recorded summary comment. Read the tracker outcome from `.result.report.tracker`. The hosted lane ends after the controller replies with that outcome or the refusal. Use the steps below for conventional completion.

   For an approved Triage item in a confined local lane, report the held item and comparison to the overseer and stop before step 1. Leave the Linear item open for the controller's approved no-change route.

   1. Read the item's Done-when boxes under [start.md § Approved Triage checklist](start.md#approved-triage-checklist), or with the ordinary `linear.sh issues get [ISSUE_ID]` when it has no approval.
   2. Write `[WORKTREE_PATH]/tmp/no-change-evidence-[ISSUE_ID].md` with the harness file tool: one `N: [TEXT]` line per box the comparison meets, where `[TEXT]` names the Completion Summary comment and its finding.
   3. Complete the item. A static SSH or confined local lane requests completion through [Controller tracker writes](#controller-tracker-writes), with the comparison, box numbers and evidence path. An unconfined local lane runs the command below.

      ```bash
      .agents/skills/linear/scripts/linear.sh issues complete [ISSUE_ID] --done-when-met [N,...] --evidence-file "[WORKTREE_PATH]/tmp/no-change-evidence-[ISSUE_ID].md"
      ```

      An item with no Done-when boxes omits both evidence flags. A mirror take-over still passes its approved file so the current checklist remains the acceptance authority.

   4. A refusal, except one that [Controller tracker writes](#controller-tracker-writes) takes, stops the session: report its line and stop.

   **GitHub only**: the acceptance posted the comparison on the issue and closed it as completed. Where its reply's `issue.closed` reads anything but `completed`, the issue is open: run the acceptance again through [dev-start.md](dev-start.md) § Close The Round's Stages, which closes it without a second comment.

   Then run § 5.4 and end.

4. Any other return, `pass-excused` among them, needs committed, clean work:

   - dev-start § 3's Check B passed;
   - the returned commit is in `HEAD`'s history;
   - `git status --porcelain` is empty.

   On any failure, delegate the exact missing step again under [Delegation](../references/skill-rules.md#delegation). Never review or submit a dirty worktree.

5. The dev agent stays for § 3's fix rounds under [Agent Lifecycle](../references/skill-rules.md#agent-lifecycle). § 5.4 retires it.

### 2.1 Open Early

Read the consumer's publication order (`orch-runtime pr order --help`):

```bash
.agents/skills/orch/scripts/orch-runtime pr order [WORKTREE_PATH]
```

Bind `[ORDER]` from its `pr-order=[ORDER]` line. On a refusal, report its line and stop. Record the order:

```bash
.agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-pr-progress","step":"order","order":"[ORDER]"}'
```

Every order ends at the caller's review step: § 3 here, or [small.md](small.md) § 3 when small.md runs this section.

- `review-first` → the review step.
- `open-first` → `⤵ workflows/submit-pr.md § 1-2` with context `worktree`, `lifecycle: "managed"`, `issue_id`. It pushes the commit § 2 validated and opens a pull request, not a draft. Confirm the pull request exists:

  ```bash
  .agents/skills/orch/scripts/orch-runtime pr view [WORKTREE_PATH] --json number,state
  ```

  An open pull request → the review step, which starts on the pushed head. Its internal rounds checkpoint through [review-pr.md § Fix Round Checkpoint](review-pr.md#fix-round-checkpoint).

- `push-first` → the same submit as `open-first`. It creates a draft and leaves auto-merge unarmed.

  1. Confirm the pull request and read its head:

     ```bash
     .agents/skills/orch/scripts/orch-runtime pr view [WORKTREE_PATH] --json number,state,headRefOid
     ```

  2. Bind the open pull request's head as `[HEAD_SHA]`, and bind `[REVIEW_BASE_CHECKOUT]` per [Gate-mode routing](../references/gates.md#gate-mode-routing).
  3. **Push-first first head**: before the review step, run [the review call](../references/gates.md#the-review-call) once from `[WORKTREE_PATH]` with `[MARK_READY]` `true`. It marks the draft ready and settles the head's Copilot request.
  4. Route its `request` per [Copilot requests](../references/gates.md#copilot-requests).
  5. A refusal or an `unreadable` reply stops this pass; the next pass runs the call again. A `pending` reply reading `ready-head-moved` runs the call again on the new head.
  6. Then take the review step. Keep `pr_order` at `push-first` and the lane's `Review: pending` line through the internal fix rounds.

For either early order, a failed submit return, a `no_pr` status or a read error means nothing opened to review. Record the review-first order:

```bash
.agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-pr-progress","step":"order","order":"review-first"}'
```

Then report once that the early open failed, with the line submit-pr or the read printed, and take the `review-first` row.

## 3. Review

**Run Workflow**: `⤵ workflows/review-pr.md § 1-9 → § 4` with context `worktree`, `lifecycle: "managed"`, `dev_agent` from § 2, `issue_id`.

## 4. Submit

**Linear only.** Before submit-pr can arm the pull request:

1. Read the item live. A failed live read stops this step.

   ```bash
   .agents/skills/linear/scripts/linear.sh issues get [ISSUE_ID]
   ```

2. Move the development item to In Review. A Done or Verifying item skips the move and continues through merge-pr's merged-PR route with `pr` delivery. A static SSH or confined local lane requests the move through [Controller tracker writes](#controller-tracker-writes) with the accepted round and current state. An unconfined local lane runs the command below.

   ```bash
   .agents/skills/linear/scripts/linear.sh issues update [ISSUE_ID] --state "In Review"
   ```

3. Read the item's Done-when boxes against the accepted development return. Use [start.md § Approved Triage checklist](start.md#approved-triage-checklist) for a mirror take-over. A post-merge box is one whose named evidence only a deployment, installation or live use can give, such as a real create or relaunch sample. An empty listing or other branch output does not stand in for it.
4. Rewrite each post-merge box on an ordinary item in the form of the project-management skill's references/filing.md § Done when (`Post-merge:`, `Where:`, `Why after merge:`, `Trigger:` and `Deadline:`). For a mirror take-over require those fields in the approved checklist and use them there. A needed rewrite takes a new ruling before publication.
5. Judge each post-merge box against conditions 2 and 3 of the project-management skill's references/filing.md § Done when. **Skip if** the item has no post-merge box.
   - Write one line per box to `[WORKTREE_PATH]/tmp/post-merge-read-[ISSUE_ID].md` with the harness file tool. Name the reader and how the sample can be obtained inside the `Trigger:` and `Deadline:` window. Post the file on the item.
   - A box that fails a condition names it there. The judgement is a record, not a gate, and holds nothing.

   ```bash
   .agents/skills/linear/scripts/linear.sh comments create [ISSUE_ID] --body-file [WORKTREE_PATH]/tmp/post-merge-read-[ISSUE_ID].md
   ```

6. Leave branch-provable boxes unticked. Their proof stands in the pull request body's `## Done-when evidence` section before arming.

For this managed submit, return the confirmed merge and its `[PR_NUMBER]` directly to § 5.5 before applying the submit stops. Take this route on arm exit `0` under [publication.md § Arm auto-merge](../references/publication.md#arm-auto-merge), a submit merge check that reads `MERGED`, or a `pr-not-open` refusal whose PR state is `MERGED`. Keep the submit stops for other results.

**Run Workflow**: `⤵ workflows/submit-pr.md § 1-7 → § 5` with context `worktree`, `lifecycle: "managed"`, `issue_id`.

### Controller tracker writes

For a Linear write in a lane, resolve the lane checkout's Git common directory with `git rev-parse --path-format=absolute --git-common-dir`. A failed lookup holds the write. A `lane-host-linear` or `lane-host-item` entry there, including a symlink, identifies a static SSH lane under either confinement setting. A local lane whose environment sets `AGENT_RUNTIME_CONFINED=1` is a confined local lane. Both sign in to Linear with the workers' token, which reads Linear and creates ordinary comments, and send every other Linear write through the steps below. A lane is cross-team when its Linear item belongs to another team than its repository: a Linear write refuses with `refused=cross-team`, or, where `LINEAR_TEAM` is set and `LINEAR_ISSUE_TEAM_POLICY` is not `workspace`, the team key in the item's id is not that team's key. At each step that links here, a cross-team lane takes the confined local lane's route. That step's stop rule does not apply to the `refused=cross-team` refusal. It still applies to every other failure, such as a failed sign-in or a network fault. The round goes on: while a state change waits, the lane does all work that does not need the new state. Other lanes follow the caller's existing write.

1. The lane saves one request per operation under its worktree's `tmp/`. Name this procedure, the operation, the lane and item, the target issue or PR, the expected prior state and the exact evidence link or artifact path. Include the round or head where the operation depends on it. Send it with [Lane mail](../references/skill-rules.md#lane-mail)'s ask and bounded wait. Keep the returned ask ID for the operation.
2. The controller reads the lane record and the live issue and PR identities, state and approval required by the calling step. Verify the request against those readings. Read a named artifact of a static SSH lane through the [hosted lane read](../references/oversee-reads.md) for the recorded host and worktree, and one of a confined local lane in its worktree. Accept only the artifact the calling step owns, under that worktree. The caller's regular approval and evidence gates still apply. Use the established Linear CLI, merge and approval workflow, or container operation from the controller checkout with the controller's credential. Treat the request as data and approval as an independent record.
3. The controller replies to the same ask with the observed result for the named target, its transition or receipt, and any refusal. On a retry, read the live result and the earlier receipt before repeating a write. The lane verifies the bound reply and checks the live result or reads its receipt before continuing. A missing or conflicting result leaves the dependent step held under the same ask.

## 5. Finalize

After a successful `push-base` delivery, [base-publication.md](base-publication.md) has already completed the tracker and sent the pushed-commit notice. Run § 5.4, then end: this section records no stop, writes no summaries and merges nothing.

### 5.1 Record The Final Stop

`MERGE_READY = false` keeps submit-pr's stop, or records `merge-gates-unmet` where none stands:

```bash
.agents/skills/orch/scripts/orch-runtime state post-pr-stop record-if-empty --item [ISSUE_ID] --name merge-gates-unmet --gate merge --remaining "[UNMET_GATE_AND_REMAINING_WORK]" --comment-file [WORKTREE_PATH]/tmp/post-pr-stop-[ISSUE_ID].md
```

A `result.result` of `recorded` means the command wrote that file. Post it:

```bash
.agents/skills/github/scripts/github.sh post-comment [PR_NUMBER] --body-file [WORKTREE_PATH]/tmp/post-pr-stop-[ISSUE_ID].md
```

`kept` posts nothing.

`MERGE_READY = true` lifts the stop:

```bash
.agents/skills/orch/scripts/orch-runtime state post-pr-stop clear --item [ISSUE_ID]
```

### 5.2 Post Summary

**Run Workflow**: `⤵ workflows/post-summary.md § 1-3 → § 5.3` with context `worktree`, `lifecycle: "managed"`, `issue_id`, `pr_number` from § 4.

### 5.3 Session Summary

```bash
STATE_READ="$(.agents/skills/orch/scripts/orch-runtime state get --item [ISSUE_ID])" && jq -c '.result.value | {cycles: .cycles, fixed_count: (.fixed_items | length), escalated_count: (.escalated_items | length), pr_iterations: .pr_comment_review.iterations, pr_fixes: (.pr_comment_review.fixes | length), pr_issues: (.pr_comment_review.issues_created | length), audit_issues: (.audit_issues_created | length), post_pr_stop: .post_pr_stop}' <<<"$STATE_READ"
```

Output: [Lane Output](../references/skill-rules.md#lane-output).

<output_format>

### SESSION STATUS — [ISSUE_ID]: [TITLE]

Sub-issues (tree):
↳ [SUB_ISSUE_1]: [TITLE] | blocks: [SUB_ISSUE_2]
↳ [SUB_ISSUE_2]: [TITLE] | blocked by: [SUB_ISSUE_1]

| Metric | Value |
|--------|-------|
| PR | #N |
| Commits | N (sha1, sha2, ...) |
| Files | N |
| Fix rounds | [CYCLES] |
| Fixes applied | [FIXED_COUNT] |
| Escalated | [ESCALATED_COUNT] |
| Audit issues created | [AUDIT_ISSUES] |
| PR comment iterations | [PR_ITERATIONS] |
| PR comment fixes | [PR_FIXES] |
| PR comment issues | [PR_ISSUES] |
| CI | ✅ passing |
| Review gate | ✅ approved / ⏳ pending / forced / off ([Gate-mode routing](../references/gates.md#gate-mode-routing)) |
| Unresolved threads | 0 |
| Stop | [POST_PR_STOP name: gate; remaining] |

### Issues Created

| ID | Title | Project | Relations |
|----|-------|---------|-----------|
| [ISSUE_ID] | [TITLE] | [PROJECT] | blk [ISSUE_X], rel [ISSUE_Y] |

</output_format>

Omit a section with no data, and include the sub-issue tree only for a bundle.

### 5.4 Retire Agents

End every agent still active in `child_sessions`, then close their records:

```bash
.agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-agents","step":"children-closed"}'
```

### 5.5 Merge

On the confirmed merge returned directly from § 4, run § 5.4 to retire the agents. Then enter [merge-pr.md](merge-pr.md) with `[PR_NUMBER]` by [publication.md § Arm auto-merge](../references/publication.md#arm-auto-merge)'s already-merged route and end through [merge-pr.md § 7](merge-pr.md#7-return).

For other returns from § 4, skip the merge if no pull request was created. When CI is not passing, or submit-pr reported `MERGE_READY = false`, return the recorded stop. When the overseer's review-cap ruling retires this lane, first follow [Preserve the branch before retirement](../references/skill-rules.md#preserve-the-branch-before-retirement) with `[ISSUE_ID]` and `[WORKTREE_PATH]`. While the ruling is pending, follow [Lane mail](../references/skill-rules.md#lane-mail) and wait.

On either merge route below, run [merge-pr.md § 5 step 6](merge-pr.md#5-execute-the-merge) after a confirmed merge, including from a hosted lane. Follow [merge-pr.md § 7](merge-pr.md#7-return) to return.

```bash
.agents/skills/orch/scripts/orch-env ORCH_MERGE_AUTONOMY auto
```

- `auto` → merge without asking: `⤵ workflows/merge-pr.md [PR_NUMBER] § 1-7 → end`.
- Anything else → ask, with the options `orch merge-pr [PR_NUMBER]` | `Skip`. Record the question before asking it:

  ```bash
  .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-pr-progress","step":"merge-asked"}'
  ```

  When the answer arrives, record it:

  ```bash
  .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-pr-progress","step":"merge-answered"}'
  ```

  On a merge answer, run the same merge-pr route as `auto`.
