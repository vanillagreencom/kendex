# Reading open review threads

Read when [merge-pr.md](../workflows/merge-pr.md) § 3.3 runs the thread read: before its gate wait and before every merge call. The read runs under every gate mode and on every change class.

## The read

Bind the pull request's head as `[READ_HEAD]` with the first command below, then read its open threads. No Copilot wait runs here ([gates.md § Copilot requests](gates.md#copilot-requests)).

```bash
env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" gh pr view [PR_NUMBER] --json headRefOid --jq .headRefOid
```

```bash
env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" [MAIN_REPO_ROOT]/.agents/skills/github/scripts/github.sh -C [MAIN_REPO_ROOT] pr-threads [PR_NUMBER] --unresolved
```

Route the answer:

- A non-zero exit from either, or output with no numeric `unresolved_count`, is no answer, never zero. Report it and record `review-threads-unreadable` through [merge-contracts.md § Stop routes](merge-contracts.md#stop-routes).
- A count of zero returns to the step that ran this read: merge-pr's § 3.2 or § 5 step 1, the gate wait of [merge-contracts.md § Recovery cycle](merge-contracts.md#recovery-cycle) step 2, or [merge-contracts.md § Late-findings triage](merge-contracts.md#late-findings-triage) step 2.
  - That step is the original caller, never a fresh entry to merge-pr's § 3.3.
  - A read run again from § After the triage keeps the same caller.
- A nonzero count takes `⤵ workflows/review-pr-comments.md [PR_NUMBER] § 1-8 → thread-read.md § After the triage` with managed context, passing the bound file as `publication_pr_file`. Under `ORCH_DECISION_MODE=auto-recommended` the triage repeats within `REVIEW_MAX_EXTERNAL_ROUNDS`, then records `review-threads-open`.

## After the triage

`[READ_HEAD]` is the head this read bound before the triage; nothing here binds it again. Read the head again with the first command above and compare:

- Still `[READ_HEAD]`: the triage pushed nothing. Run this read again from its top, for the same caller.
- A new head that matches triage’s confirmed receipt: adopt its returned `publication_pr_file`. Return to merge-pr.md § 3 at its `pr-merge --check`, so § 3.1's CI wait and § 3.2's gates run on that head before any arm.
  - A `[MICRO_ENTRY]` run instead returns to [micro.md](../workflows/micro.md) § 4 on the new head, where a fix inside the admitted paths keeps the tier while the range stays within the `micro` ceiling, and the tier check escapes it otherwise.
- Any other moved head takes fresh readiness. A micro entry escapes by micro.md § Escape condition 8.

## What reads an open thread

Five readers check open threads:

- [start.md](../workflows/start.md) § 0, once on a handoff resume where the record names an open pull request, before the record's `remaining` list.
- This read: from merge-pr § 3.2 before the `not_approved` wait, and from merge-pr § 5 step 1 before every merge call.
  - Under the `off` gate mode, § 5 step 1 runs it once more after its review call.
  - The § 5 read covers the entries that skip § 3.2: a [micro.md](../workflows/micro.md) § 4 entry and every return from the merge cycles.
- `orch-runtime queue-watch`'s late-findings guard, on a thread posted after this read while the pull request is armed or queued. Its `dequeued` verdict takes [merge-contracts.md § Late-findings triage](merge-contracts.md#late-findings-triage), which runs this read.
- `ci-classify-refusal`, before a same-head retry. `ci-classify-refusal --help` states its thread and retry contract, and [merge-attempt.md § Exit routing](merge-attempt.md#exit-routing) routes its result.
- GitHub, only where the base branch's ruleset requires thread resolution: `pr-merge --help` § Approvals and review threads.

The lane answers every open thread, a review bot's included. Nothing resolves a thread for the lane.
