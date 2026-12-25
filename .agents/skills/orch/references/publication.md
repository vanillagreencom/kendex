# Pull-request publication

Read when a workflow builds the pull request body, publishes or arms a head, reruns a failed CI run or judges the merge gates. `[ISSUE_ID]` is the item's workflow-state key, and `[WORKTREE_PATH]` is the item's worktree.

## PR body

Read when building or rebuilding a pull request body.

Write the body to `[WORKTREE_PATH]/tmp/pr-body-[ISSUE_ID]-[TIMESTAMP].md` (`git-context timestamp compact`) with the harness file-write tool or `apply_patch`, never redirection or a heredoc.

```markdown
## Summary
[1-3 bullets describing the changes]

## Merge danger
- **Door:** [one-way or two-way. A change that deletes data, migrates a format or changes a published contract is one-way.]
- **Blast radius:** [who breaks if this is wrong]

## Context
- **[DECISION_ID]**: [ONE_LINE_SUMMARY] — `[DECISION_FILE_PATH]`
- **Research**: [TITLE] — `[RESEARCH_FILE_PATH]`

## Callers
- `[GH_SEARCH_CODE_QUERY]` — [RESULTS]

[Consumer notice where required below.]

## Completed Issues
- Closes [ISSUE_REF] - [TITLE]
  - Closes [SUB_ISSUE_REF] - [SUB_TITLE]

## Done-when evidence
[N]: [PROOF]

## Created Issues
- [CREATED_ISSUE_ID] - [TITLE] — Project: [PROJECT]

## QA Metrics
[Results from the QA agents that ran — project-configurable.]

## Merge decision
[Pending the merge attempt. The lane records the returned merge-route line here.]

## Proposed rules
[Each string in workflow state `pr_comment_review.proposed_rules`.]

## Test Plan
[Before-and-after evidence: the test that failed before and passes now, or the command output before and after.]
```

- Keep `## Merge decision` and `## Merge danger`: every change has a Door answer.
- On an existing pull request, keep its recorded merge decision through body updates. Use the pending text only before any attempt is recorded.
- Omit the other empty sections.
- If the repository's release policy requires a caller search for a change in the diff, include `## Callers` with the `gh search code` queries and their results. Search the organization's code by old names and by the changed values and fields for output or format changes. Record queries that return no matches and name any unread repositories. Kendex's `changelog.d/README.md` § Release standard provides its rule for changes to outputs, file formats, scripts, checks and fields that other repositories read.
- For a kendex PR that requires this search, identify each consumer project found and every unread repository by `OWNER/REPO` in `## Callers`. Include the consumer notice there with what changed, what it breaks and the one action the consumer takes. Keep each confirmed sent notice ID and its receipt, including its time, in `## Callers` beside the notice and its recipients. Check the notice and both sets of recipients on every body update. Preserve the recorded receipts with the notices and recipients they cover.
- Use the supported `Consumer notice: none needed.` declaration on its own line in `## Callers` only when the caller search finds neither a consumer project nor an unread repository. The arm also accepts older bullets that start with this sentence. Every named consumer declaration still owes its receipt at the specified time even if the section includes the no-notice line.
- Write one top-level `- Consumer notice for OWNER/REPO: action-before-merge=yes NOTICE` or `- Consumer notice for OWNER/REPO: action-before-merge=no NOTICE` line per consumer in `## Callers`. Use `yes` when the consumer must act before the merge or that need is uncertain. Use `no` when the consumer needs no action before merge. For legacy or unrecognized declarations, the receipt remains due before merge, including when another declaration for the same consumer says `no`.
- Before publishing a revised body that invalidates a notice receipt or changes its timing, confirm the PR is unarmed through [Unarm at a stop](../workflows/merge-pr-restack.md#unarm-at-a-stop). When a notice changes materially, including its timing, remove its old receipts from the revised body. Resend a revised pre-merge notice before arming. Send a deferred notice once after GitHub confirms the merge, with the merged PR link and its final notice text. [merge-pr.md § 5](../workflows/merge-pr.md#5-execute-the-merge) sends and checks receipts at both stages.
- Add each confirmed delivery beside its notice on a top-level `- Consumer notice receipt for OWNER/REPO: recipient=RECIPIENT id=ID at=UTC` line. `OWNER/REPO` names the consumer. `RECIPIENT` names the destination, either the consumer's `OWNER/REPO` or `jarvis` for the registered Jarvis mailbox. Copy `ID` from the successful `lane-mail peer send` receipt. Write `UTC` as `YYYY-MM-DDTHH:MM:SSZ` using the envelope's time, which is the UTC rendering of the first number in the ID.
- Append ` reader=offline` to an append receipt returned with `no-reader`. Keep that receipt and record the Jarvis delivery for the same consumer unless a confirmed direct receipt establishes delivery at the required time. A successful append with `reader-unjudged` uses the ordinary receipt line. Follow [merge-pr.md § 5](../workflows/merge-pr.md#5-execute-the-merge) to resolve an uncertain send or body write.
- Under `## Done-when evidence`, write one `N: text` line for each branch-provable Done-when box. `N` is the box's number in section order from 1. The text is its proving artifact at the head.
- Keep the `## Done-when evidence` section current on every body update. The runtime's close reads it where the lane cannot complete the item.
- For an approved mirror, resolve [start.md § Approved Triage checklist](../workflows/start.md#approved-triage-checklist) and number the evidence against that approval. Place one `Approved Triage checklist: [JSON]` line outside the evidence section, with the compact object `{uuid, ask, answer, digest: .verification.digest}` from the approval file. Keep the line through every body update. Before arming, confirm the exact current binding and the proof for the approved branch boxes. A new approval requires new proof mapping.
- Include each proposed rule once, and do not perform it.
- Take decision paths only from `decisions search --issue [ISSUE_ID]`.
- Check each decision path with `test -f [DECISION_FILE_PATH]`, one command per path. Omit a path that fails.
- Include qualified started bundle children in the child `Closes` lines: this pull request carries their implementation.
- For a GitHub item, save its live body from `gh issue view [N] --repo [OWNER/REPO] --json body --jq .body` under `tmp/` on every body build. Its classification under [SKILL.md § Tracker Resolution](../SKILL.md#tracker-resolution) picks `Refs` or `Closes`. A failed read stops the body build.

Before posting any new or updated body, check it against the branch diff. Run these commands separately:

```bash
.agents/skills/orch/scripts/resolve-base-branch "[WORKTREE_PATH]"
git -C "[WORKTREE_PATH]" diff "origin/[BASE_BRANCH_FROM_PREVIOUS_COMMAND]"...HEAD
```

- Correct or remove each claim about changed or unchanged behaviour that the diff does not support. Follow [reviewer SKILL.md § Ethos](../../reviewer/SKILL.md#ethos).
- Apply `ui-copy` § Pull requests to this complete branch diff when building or updating the body. Add missing entries, correct inaccurate entries and remove stale entries before posting.
- Use the same diff and the repository's release policy to determine whether `## Callers` is required. Report a missing section or missing search evidence as a body defect and correct it before posting.
- A failed read stops the body build: never post a body that went unchecked.

## Before pushing a revised head

Before any push to an existing PR, read its live `## Callers` and judge the candidate diff and release policy under § PR body, including its caller search where required. If the live body or candidate caller search names a consumer notice or unread repository that requires one, confirm the PR is neither armed nor queued through [Unarm at a stop](../workflows/merge-pr-restack.md#unarm-at-a-stop) before publishing the new head, even if its earlier final arm allowed deferred delivery. A failed read or unconfirmed unarm hands back without pushing. Check the revised body under § PR body and let the final merge attempt reevaluate the notices before a renewed arm.

## Final head proof

When a selector is declared and live merge-group admission covers the candidate comparison, the final branch push and every merge attempt require a controller-admitted local selector pass for the head, tree and whole-branch comparison. Ordinary admitted starts can still defer to required merge-group CI. See [`orch-runtime validate entry --help`](../runtime/src/validate/entry.rs) for the admission limits. The published head keeps its pass when the live tip advances and the comparison stays the same. A new head, comparison or tree needs its own pass. [Dev setup](../../dev/README.md#setup) defines the final selector context and the consumer's coverage check. Required merge-group CI still owes its own result.

Immediately before the merge or arm command, run the same proof check the branch publisher uses. Set the tool's working directory to `[PUBLISHER_ROOT]`. Bind `[HEAD]` to the SHA the merge command names in `--expected-head`:

```bash
"[PUBLISHER_ROOT]/.agents/skills/orch/scripts/orch-runtime" op --item [STATE_KEY] --request-json '{"op":"record-push","mode":"check-final-head","worktree":"[WORKTREE_PATH]","pr_number":[PR_NUMBER],"head":"[HEAD]"}'
```

- Continue on exit 0 with `result.validation.status` `passed` or `not-required`. Keep the same SHA for `--expected-head`.
- On `selector-worker-unproved` with `cause=missing-final-proof` or `cause=unproved`, confirm the PR is unarmed and out of the queue through [Unarm at a stop](../workflows/merge-pr-restack.md#unarm-at-a-stop). Take the [Validation-only publication round](../workflows/submit-pr.md#validation-only-publication-round) on the refusal's comparison and head. Use its ordinary start for `cause=unproved`. Retry the original check before the merge command. A `final-head-moved` refusal returns to the caller's head and readiness reads. A failed validation or unresolved refusal goes to the caller's stop route with its cause.
- Before a raw quick-change push, omit `pr_number` to check the local candidate at `[HEAD]`. A `selector-worker-unproved` refusal takes [micro.md § Escape](../workflows/micro.md#escape) before the push. Any other failed check stops the send.

An intermediate review push can rely on an admitted deferral. Use `intermediate: true` for the review branch request. For an unnumbered branch send, including preservation and ordinary handoff checkpoints, the arm-state check covers an `origin` that fetches from `github.com`. A checkout that fetches elsewhere and pushes to GitHub falls outside that check, as does an unnumbered GitHub Enterprise send. A numbered send checks arm and queue state where the final-proof gate applies. If the check finds the destination armed or queued, only a final send with exact proof can proceed.

On `selector-worker-unproved cause=pr-armed-or-queued`, keep the refusal and confirm [Unarm at a stop](../workflows/merge-pr-restack.md#unarm-at-a-stop) for that PR before retrying the same request once. Hand back an unread state or a repeated refusal with its cause. An immutable round checkpoint uses its own ref.

## Arm auto-merge

Read when [submit-pr.md § 2](../workflows/submit-pr.md#2-push-and-submit) step 5 arms a pull request, and when another workflow looks up when that arm runs or what its exit means.

Submit-pr arms as soon as the pull request exists, on every pass through its § 2, for a pull request that will take the queue. The arm reads the merge route of [merge-pr.md § 5](../workflows/merge-pr.md#5-execute-the-merge) step 1, and arms nothing where that route takes the pull request past the queue.

- Arm only through `github.sh pr-merge --auto`. A raw `gh pr merge --auto` is never the arm.
- **Skip if** the PR requires any consumer notice under § PR body. [merge-pr.md § 5](../workflows/merge-pr.md#5-execute-the-merge) judges the final notices before the merge or queue call, and can arm a deferred notice without its receipt.
- **Skip if** `.agents/skills/orch/scripts/orch-env ORCH_MERGE_AUTONOMY auto` prints anything but `auto`.
- **Skip if** workflow state `pr_order` reads `open-first` or `push-first`. The internal review of the pull request [start-worktree.md](../workflows/start-worktree.md) § 2.1 opened has not returned. The pass after [review-pr.md](../workflows/review-pr.md) § 9 arms it.

The arm records its merge decision by [merge-attempt.md § Record the merge decision](merge-attempt.md#record-the-merge-decision) before its exit is routed, with the armed head, the call's exit and its returned route.

- For that section, `[STATE_KEY]` is `[ISSUE_ID]` and `[MAIN_REPO_ROOT]` is the worktree.
- On exit `1`, that section confirms removal of any earlier arm before the exit is routed.

| Exit | Meaning |
|---|---|
| `75` | Armed |
| `0` | Merged |
| `1` | Armed nothing |

- On exit `75`, GitHub holds the merge as `pr-merge --help` § Approvals and review threads states.
- On exit `0`, submit-pr.md § 6 enters [merge-pr.md](../workflows/merge-pr.md), whose § 3.2 takes a merged pull request straight to its post-merge steps.
- On exit `1`, [merge-pr.md](../workflows/merge-pr.md) § 5 takes the merge after submit-pr.md § 6.1.
- In an `arm: no-merge-gate=` line, `unverified` is a failed read of the base branch's rules. Any other gap names the setting that fixes it (`pr-merge --help`).

## One rerun per head

Read when a CI verdict on a pull request's head is `status=complete` with `verdict=fail`.

Rerun a transient runner failure, such as a lost runner or a dependency install that timed out, once per head before any fix round. `[HEAD]` is the verdict's `result.head`.

1. Read the recorded rerun:

   ```bash
   .agents/skills/orch/scripts/orch-runtime state get --item [ISSUE_ID] /ci_rerun/head
   ```

2. When its `result.value` is `[HEAD]`, this head had its rerun: take the caller's next route.
3. Otherwise record the rerun for this head, then ask for it. Write the record before the ask, never after. `ci-rerun --help` says which failed run it reruns:

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-pr-progress","step":"ci-rerun","head":"[HEAD]"}'
   env -u GH_REPO -u GITHUB_REPOSITORY .agents/skills/github/scripts/github.sh ci-rerun [PR_NUMBER] --required-only
   ```

4. On a `rerun run=[RUN_ID]` line, record the run on the item:

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request-json '{"op":"record-pr-progress","step":"ci-rerun-run","head":"[HEAD]","run":[RUN_ID]}'
   ```

   Then repeat the caller's `verify-pr` call after the interval that call keeps between calls, never at once. That call then reads the rerun attempt as the current run.

5. A `no-rerun` line, or exit `1`, takes the caller's next route.

## Merge gates

Read when submit-pr.md § 6.1 judges whether the pull request may merge, and when another workflow applies one gate.

A pull request merges on exactly four deterministic gates. `MERGE_READY = true` only when all four are met.

| # | Gate | Read |
|---|------|------|
| 1 | Internal review verdict recorded | The recorded review result |
| 2 | CI green | The result submit-pr.md § 5 recorded |
| 3 | Zero unresolved review comments | A final live check |
| 4 | Reviewer-gate verdict | The result submit-pr.md § 4 recorded |

Gates 2 and 4 check recorded results: do not run the waits again.

**Gate 1** is met when the internal review verdict is recorded.

- Under a managed caller, the gate is met when `review-pr.md` completed with verdict `pass`.
- Under a standalone caller, the gate is met when `json_paths` is non-empty. Read it:

  ```bash
  STATE_READ="$(.agents/skills/orch/scripts/orch-runtime state get --item [ISSUE_ID])" && jq -c '.result.value | {json_paths: (.json_paths // []), cycles: (.cycles // 0)}' <<<"$STATE_READ"
  ```

Empty `json_paths` means no internal review is recorded. Report the unmet gate and recommend `orch review-pr [PR_NUMBER]`.

**Gate 2** is met when either holds:

- The submit-pr.md § 5 result is `status=complete` with `verdict=pass`.
- The result is `status=complete` with `verdict=none`, and its coverage check passed. The summary then carries a `CI: none configured` note.

Raw `gh pr checks` output is never the gate. On a `pr-merge --check` refusal:

1. Run `.agents/skills/github/scripts/github.sh ci-classify-refusal [PR_NUMBER]`.
2. Report its `cause:` line with its detail. `ci-classify-refusal --help` gives the output contract.

**Gate 3** is met when all three hold:

- `pr-threads` reports `unresolved_count == 0`.
- Every actionable PR-level bot comment has a reply, tracked in `pr_comment_review.replied`.
- `check-review-replies` exits 0.

Replying to every bot comment stays the hygiene rule of submit-pr.md § 3, not a gate in any mode.

On a `check-review-replies` exit `1`, the command prints one line per failing rule.

- Rewrite each reply it counts as one of the three dispositions in [finding-disposition.md § Decision flow](../../reviewer/references/finding-disposition.md#decision-flow).
- A reply or comment counts only from the pull request's author, the identity the check runs as, or an `OWNER`, `MEMBER` or `COLLABORATOR` of the repository. Post it under one of those identities.
- `check-review-replies --help` names which replies do not count. The command reports them on stderr.

Exit `2` reached no verdict, and the gate is unmet.

**Gate 4** reads the recorded gate mode, the one the runtime records per base ([gates.md § Gate-mode routing](gates.md#gate-mode-routing)):

```bash
.agents/skills/orch/scripts/orch-runtime state get --item [ISSUE_ID] /pr_review/mode
```

- Under `approval`, the gate is met when submit-pr.md § 4 ended `approved`, or when a recorded `pr_approval.forced` or `pr_approval.reviewer_down` exists.
- Under `off`, the gate does not apply.
