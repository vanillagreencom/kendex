# Copilot on the current head

Read when a workflow waits on Copilot's work on a pull request's current head, or routes that head once its Copilot threads are answered.

- [review-pr-comments.md](../workflows/review-pr-comments.md) runs § Current-head Copilot wait in § 1 and § 6.3, and § Copilot head route in § 7.2.
- [submit-pr.md](../workflows/submit-pr.md) § 2 step 1 runs § Copilot head route on a published head.
- submit-pr.md § 6.1 gate 3 and [micro.md](../workflows/micro.md) send a finding that only a review body carries through § Body findings.
- The overseer handles the notices this route sends by [copilot-head-notices.md](copilot-head-notices.md).

## Current-head Copilot wait

Use the caller's publication binding for the draft, Copilot and body reads. Without one, take the publication-caller read in [merge-pr.md](../workflows/merge-pr.md#read-the-publication-pull-request). Use its host, slug and number in each GitHub call and carry the binding to triage and the review call.

The wait holds the calling read while Copilot's work on the head runs. It requests and records nothing, under either gate mode.

- Run it through [Waiter launch](waiter-launch.md).
- Skip it while the pull request is a draft. This command reads whether it is one:

  ```bash
  env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" gh pr view [PR_NUMBER] --json isDraft --jq .isDraft
  ```

- Use the bound publication slug as `[OWNER/REPO]`.

```bash
env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" .agents/skills/orch/scripts/orch-runtime copilot-wait --repo [OWNER/REPO] --pr [PR_NUMBER]
```

The bound is `ORCH_COPILOT_HOLD_SECS`, counted from the wait's own start.

Every caller routes the reply's `result` by this table. An expiry is a `state` in a reply that exits 0, so route the `state`, never the exit.

| Reply | Report | Then the calling read |
|---|---|---|
| `status` `complete`, `state` `none` | nothing | continues |
| `state` `settled` | nothing | continues |
| `state` `expired` | `run`, `started_at` and `waited` | continues under the existing gate |
| `status` `unreadable` | its `reason` and `detail` | stops |
| A refusal: a nonzero exit with a keyed `orch-runtime:` line | the refusal | stops |

- `state` `none` means no Copilot work on the head.
- After `settled`, the calling read reads the review that `review` names, where it names one, with the threads and bodies.
- The expiry grants no approval.
- A read stopped on `unreadable` takes the **GitHub read failures** rule of review-pr-comments.md. A failed read is never `none`.

No bot other than Copilot holds the read.

- A Copilot thread posted after the read holds the merge as [gates.md § Gate-mode routing](gates.md#gate-mode-routing) states for each gate mode.
- Bot prose is never a gate: emoji reactions, sticky comments and checklist text carry no gating weight.

## Copilot head route

Use the [Copilot head workflow](../workflows/copilot-head-route.md#read-and-bind-the-head) to dispatch and bind the head. The current-head wait and the body check below define its accepted reads.

### Body findings

Copilot writes a finding on code the diff left unchanged only in its review body, under `Previously missed` or `Suppressed comments`. No thread carries it, and an `APPROVED` review can carry one too.

The body check is the one reader of those bodies. Run it at two points:

- after binding the head and reading the reviews, before any approval-only exit or route selection;
- again before a `copilot-approved-on-rerequest` or `copilot-declined-unchanged` notice, or the `timeout` row's `copilot-fallback` notice.

The lane answers a body finding before it waits on CI, not at the merge gate.

The body check is this command:

```bash
env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" .agents/skills/github/scripts/github.sh -C "[WORKTREE_PATH]" check-review-replies [PR_NUMBER]
```

- A `head=` other than `[HEAD_SHA]` restarts this route from its Copilot wait, review call and reviews read.
- On exit `1` with `suppressed-entry` lines, follow [Triage review-body findings](../workflows/copilot-head-route.md#triage-review-body-findings).
- Exit `1` with any other rule's line: rewrite the replies by gate 3 of [publication.md § Merge gates](publication.md#merge-gates).
- Exit `2` reached no verdict. Report its first stderr line and send nothing.
- Until the check exits `0`, this route sends no notice, and no step ends on an approved head.
- Under the thread lines of a `copilot-declined-unchanged` or `copilot-fallback` notice:
  - add one line per body finding, with its `path:line` and the URL of the comment that answered it;
  - add one line naming the id of each Copilot review at `[HEAD_SHA]` from the reviews read.

### Routes

After the body check, use the workflow's [routes](../workflows/copilot-head-route.md#routes) to decide the next step for the reviewed head.

### The wait on a moved head

Wait on the head through [the review wait](gates.md#the-review-call). Run it so that a silent head ends `timeout`, never `proceeded`:

```bash
env GH_HOST="[MERGE_REPO_HOST]" PR_REVIEW_ON_TIMEOUT=block .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request "[WORKTREE_PATH]/tmp/verify-review-request-[ISSUE_ID].json"
```

On a `complete` reply, compare its `head` with `[HEAD_SHA]`.

- A different head restarts this route from its Copilot wait.
- Otherwise read the reviews again. A `copilot-pull-request-reviewer[bot]` line whose `commit_id` is `[HEAD_SHA]` is the re-review.

| Verdict | Copilot's review at `[HEAD_SHA]` | Route |
|---------|----------------------------------|-------|
| `comments` | any | **Open threads** |
| `approved` | `APPROVED` | **Re-request approved** |
| `approved` | none, or not `APPROVED` | **Other approver** |
| `copilot-error` | error answer | **Copilot error** |
| `timeout` | present, not `APPROVED` | **Fallback** |
| `timeout` | none | **Silent head** |
| any other | any | **Caller's wait** |

- **Open threads.** Follow [Triage open threads](../workflows/copilot-head-route.md#triage-open-threads).
- **Re-request approved.** Run the body check. On its exit `0`, send the notice `copilot-approved-on-rerequest PR #[PR_NUMBER] head [HEAD_SHA]`.
- **Other approver.** This route sends no notice. Another reviewer approved the head, and no hold of [Copilot requests](gates.md#copilot-requests) stands.
- **Copilot error.** Route as [Copilot requests](gates.md#copilot-requests) says. The caller keeps the approval gate unmet and waits for the overseer's approval.
- **Fallback.** Copilot read the head again and left no open thread. Send the notice `copilot-fallback PR #[PR_NUMBER] head [HEAD_SHA]`. It asks for the overseer's fallback approval.
- **Silent head.** This route sends no notice. The overseer's `awaiting-stale` rule decides the head.
- **Caller's wait.** This route sends no notice. The caller's own review wait routes the verdict.

### Notice

Use the workflow's [notice step](../workflows/copilot-head-route.md#notice). The [body findings rules](#body-findings) specify the evidence the notices carry.
