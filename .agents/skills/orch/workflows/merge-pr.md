# PR Merge Workflow

Check the merge conditions of one or more pull requests, merge them, and close out their items.

| Command | Flow |
|---------|------|
| `merge-pr` | List ready PRs, user selects |
| `merge-pr [N]` | Merge a specific PR |
| `merge-pr all` | Merge all ready PRs in sequence |

- A step that differs for a lane ([skill-rules.md § Lane Output](../references/skill-rules.md#lane-output)) says so.
- A confined lane runs with `AGENT_RUNTIME_CONFINED=1` in its environment.
- [merge-contracts.md](../references/merge-contracts.md) holds the contracts this workflow applies at a stop, after an exit `75` and at worktree cleanup. A step names the section it takes.

## 1. Identify Candidates

Read the decision mode once. It governs every choice below, and an unset key reads `ask`:

```bash
.agents/skills/orch/scripts/orch-env ORCH_DECISION_MODE ask
```

Named stops follow [SKILL.md § The Cycle](../SKILL.md#the-cycle).

Bind `[MAIN_REPO_ROOT]` with `.agents/skills/orch/scripts/git-context common-root .`.

In a lane, bind the lane's item and starting worktree from [start-worktree.md § 5.5](start-worktree.md#55-merge) or the micro caller. On a direct invocation, take the item from the lane status file name in the lane brief ([Lane Output](../references/skill-rules.md#lane-output)) and the worktree from `git-context repo-root .` in the starting checkout. Outside a lane, leave those two values empty.

### Publication repository

Use the lane's starting worktree as the publication checkout. Outside a lane, use the main checkout or the worktree a publication caller supplies.

For the blocks below, pass values as environment data. Set `MERGE_ROOT` to `[MAIN_REPO_ROOT]` and `PUBLICATION_CHECKOUT` to the publication checkout.

```bash
(
  set -e
  . "$MERGE_ROOT/.agents/skills/github/scripts/lib/gh-origin.sh"
  kendex_github_origin_candidate "$PUBLICATION_CHECKOUT" configured
)
```

Bind the answer as `[MERGE_REPO_HOST]/[MERGE_REPO_SLUG]`. Split the slug into `[MERGE_REPO_OWNER]` and `[MERGE_REPO_NAME]`. An unreadable origin stops the pass before any PR read or state write.

Use this host and slug in every GitHub command on the publication PR. Set `GH_HOST` and `GH_REPO` explicitly and clear `GITHUB_REPOSITORY`. For native readers with a repository field or flag, pass the slug there and set `GH_HOST` on the command, including inside a waiter.

### Read the publication pull request

Use this read for one PR number at a time. Set `PUBLICATION_REPOSITORY` to the host and slug joined by a slash, and `PUBLICATION_NUMBER` to the candidate number. For a refresh, set `PUBLICATION_REFRESH=1` and pass `PUBLICATION_PR_FILE` as the existing binding. The refresh takes the repository and number from that file.

```bash
(
  set -e
  previous=null
  if [ "${PUBLICATION_REFRESH:-0}" = 1 ]; then
    previous=$(jq -ce . "$PUBLICATION_PR_FILE")
    PUBLICATION_REPOSITORY=$(jq -er '.repository' <<<"$previous")
    PUBLICATION_NUMBER=$(jq -er '.number' <<<"$previous")
  fi
  view=$(env -u GH_REPO -u GITHUB_REPOSITORY gh pr view "$PUBLICATION_NUMBER" \
    --repo "$PUBLICATION_REPOSITORY" --json number,url,id,state,headRefName,headRefOid,isCrossRepository,autoMergeRequest)
  jq -ce --arg repo "$PUBLICATION_REPOSITORY" --argjson number "$PUBLICATION_NUMBER" --argjson previous "$previous" '
    if $previous != null and (.id != $previous.node or .headRefName != $previous.branch or .isCrossRepository != $previous.fork)
    then error("publication-pr-unconfirmed")
    elif .number == $number and (.url | type == "string" and
        (ascii_downcase == ("https://" + ($repo | ascii_downcase) + "/pull/" + ($number | tostring))))
      and (.id | type == "string" and length > 0)
      and (.state | IN("OPEN", "CLOSED", "MERGED"))
      and (.headRefName | type == "string" and length > 0)
      and (.headRefOid | type == "string" and test("^[0-9a-f]{40}$"))
      and (.isCrossRepository | type == "boolean") and has("autoMergeRequest")
    then {repository: $repo, number, node: .id, state, branch: .headRefName, head: .headRefOid, fork: .isCrossRepository, armed: (.autoMergeRequest != null)}
    else error("publication-pr-unconfirmed")
    end
  ' <<<"$view"
)
```

Save the JSON under the starting checkout's `tmp/` as `[PUBLICATION_PR_FILE]` with a distinct path for each PR. Keep its repository, number, node, branch and head together. On refresh, require the same repository, number, node and branch. A moved head returns to readiness. A fresh readiness pass can bind the new head of that same PR. The bounded stop retry can also bind a new head for unarm. Save a successful refresh to a new file before replacing the previous binding.

**Publication callers.** Submit, standalone CI fix and standalone stop callers take § Publication repository from their checkout and use this read. When the caller owns a work branch, require `fork: false` and compare `branch` with its checked-out branch. In a detached worktree use the branch from `orch-runtime state get --item [STATE_KEY] /branch`. A caller without a PR number first reads it with `gh pr view "$branch" --repo "$PUBLICATION_REPOSITORY" --json number --jq .number`, using the same branch and repository. Require the bound head when an already-approved head is supplied. Report a mismatch or failed read and stop before any mutation or stop comment.

### Publication push destination

CI recovery uses this check before editing or delegation. Both CI recovery and PR triage run it again before their guarded push. Set `MERGE_ROOT`, `PUBLICATION_PR_FILE` and `PUSH_CHECKOUT` from the caller.

```bash
(
  set -eu
  repository=$(jq -er 'select(.fork == false) | .repository' "$PUBLICATION_PR_FILE")
  branch=$(jq -er '.branch' "$PUBLICATION_PR_FILE")
  "$MERGE_ROOT/.agents/skills/worktree/scripts/worktree" push-destination "$PUSH_CHECKOUT" "refs/heads/$branch" "$repository"
)
```

Save the resulting report as `[PUBLICATION_PUSH_FILE]` under the worktree's `tmp/`. The worktree command checks the branch and the repository of every effective origin push endpoint through the same auth wrapper and credential-free URL read as the push receipt.

For the branch `record-push` request, include `"--publication-target", "[PUBLICATION_PUSH_FILE]"` in `args` along with the caller's push options. Run with `BOT_REMOTE_NAME=origin`. The push owner repeats the check before sending. Require the receipt's confirmed commit, ref and repositories to match the intended commit and the saved report. Apply the same match when observing a retry of the recorded attempt. A failed check hands back before transport.

### List the candidates

```bash
env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" .agents/skills/github/scripts/github.sh pr-list-ready
```

- With no argument, present the list and ask which PR to merge.
- With `all`, take every ready PR in turn.

Every hand-back after a PR is bound takes [merge-contracts.md § Stop routes](../references/merge-contracts.md#stop-routes). That section unarms the bound PR first. A failed identity read ends before the stop route.

## 2. Cross-Check (batch merges only)

**Skip if** fewer than two PRs are in scope.

A stop here records against one PR:

1. Run § 3's per-PR state for the first PR in the reported order.
2. Record and post both stops below against that PR.

```bash
env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" .agents/skills/github/scripts/github.sh pr-cross-check [PR_NUMBERS] --quick --json
```

Show any high-severity finding, which is a conflict. On one:

- `auto-recommended` records `batch-cross-check-failed`.
- `ask` stops.

With no such finding, verify:

```bash
env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" .agents/skills/github/scripts/github.sh pr-cross-check [PR_NUMBERS] --verify --json
```

- `can_batch_merge: true` goes to § 3, in the reported `merge_order`.
- `can_batch_merge: false`: show the merge, build and test failures with their suggested remediation. Then:
  - `auto-recommended` records `batch-cross-check-failed`.
  - `ask` presents `Abort` | `Force anyway`, recommending `Abort`.

## 3. Check Merge Readiness

### Bind per-PR ownership

Run [Read the publication pull request](#read-the-publication-pull-request) independently for each candidate. Set `PUBLICATION_PR_FILE` to its JSON file and `LANE_CHECKOUT` and `LANE_ITEM` to the lane values from § 1. Leave the latter two empty outside a lane.

```bash
(
  set -eo pipefail
  issue=
  ownership=foreign
  pr_branch=$(jq -er '.branch' "$PUBLICATION_PR_FILE")
  if [ -n "$LANE_ITEM" ]; then
    lane_branch=$("$MERGE_ROOT/.agents/skills/orch/scripts/git-context" branch "$LANE_CHECKOUT")
    if [ -z "$lane_branch" ]; then
      lane_branch=$("$MERGE_ROOT/.agents/skills/orch/scripts/orch-runtime" state get --item "$LANE_ITEM" /branch |
        jq -er '.result.value | select(type == "string" and length > 0)')
    fi
    if [ "$pr_branch" = "$lane_branch" ] && jq -e '.fork == false' "$PUBLICATION_PR_FILE" >/dev/null; then
      ownership=own
      issue=$LANE_ITEM
    fi
  else
    issue=$("$MERGE_ROOT/.agents/skills/github/scripts/github.sh" pr-issue --branch-name "$pr_branch")
  fi
  jq -c --arg ownership "$ownership" --arg issue "$issue" '
    . + {ownership: $ownership, issue: $issue, state_key: (if $issue == "" then "pr-\(.number)" else $issue end)}
  ' "$PUBLICATION_PR_FILE"
)
```

Bind `[PR_BRANCH]`, `[PR_OWNERSHIP]`, `[ISSUE]` and `[STATE_KEY]` from this reply. Read failures stop before any state write. A foreign PR in a lane has PR-scoped state. A confined lane hands it back before any state write or unarm.

Before entering § 7 for a `CLOSED` result, bind the stop's state path below. Preserve any earlier stop until the closed route succeeds. § 4 reuses this issue and branch.

Read whether the item has state:

```bash
.agents/skills/orch/scripts/orch-runtime state exists --item [STATE_KEY]
```

Run `init` only where `exists` reads `false`. Pass the values as arguments:

```bash
.agents/skills/orch/scripts/orch-runtime state init --item "$STATE_KEY" --branch "$PR_BRANCH"
```

Bind `[ITEM_DIR]` to the folder that holds the record path this command prints as `result.path`:

```bash
.agents/skills/orch/scripts/orch-runtime state path --item [STATE_KEY]
```

Write every stop comment, review request and notice of this workflow in `[ITEM_DIR]`. A bound `CLOSED` result goes to [§ 7 Closed pull request](#closed-pull-request) here.

**The merge's review call.** Every review call in this workflow is [the review call](../references/gates.md#the-review-call).

- Bind `[REVIEW_BASE_CHECKOUT]` by [gates.md § Gate-mode routing](../references/gates.md#gate-mode-routing).
- Run the call from `[MAIN_REPO_ROOT]`, with `[MARK_READY]` `false`, and its request file in `[ITEM_DIR]`.
- Use the slug of the bound publication PR as `[OWNER/REPO]`.
- gates.md owns the reply's fields, verdicts and refusals.

```bash
jq -cn --arg repo "[OWNER/REPO]" --argjson pr [PR_NUMBER] --arg base "[REVIEW_BASE_CHECKOUT]" --argjson ready false \
  '{op: "verify-review", repo: $repo, pr: $pr, base_checkout: $base, mark_ready: $ready}' \
  > "[ITEM_DIR]/verify-review-request-[STATE_KEY].json"
env GH_HOST="[MERGE_REPO_HOST]" .agents/skills/orch/scripts/orch-runtime op --item [STATE_KEY] --request "[ITEM_DIR]/verify-review-request-[STATE_KEY].json"
```

**Ready-head review call.** Before each readiness check, run the merge's review call once on an open ready head. This covers a cloud PR whose lane requested no review.

- Under `approval`, the call settles the head's Copilot request ([gates.md § Copilot requests](../references/gates.md#copilot-requests)).
- Never close and reopen a PR to request review.

Read whether the PR is open and ready:

```bash
if ! MERGE_PR_OPEN_READY="$(env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" gh pr view [PR_NUMBER] --json state,isDraft --jq '.state == "OPEN" and .isDraft == false')"; then
  exit 1
fi
```

- Run the call only where `MERGE_PR_OPEN_READY` reads `true`. Never run it on a draft, closed or merged PR.
- Route the reply's `request` by Copilot requests before any review wait.

**The Copilot hold.** Bind the time of the readiness check's first call as `[HOLD_START]`. Read the bound once:

```bash
.agents/skills/orch/scripts/orch-env ORCH_COPILOT_HOLD_SECS 600
```

1. Repeat the call on a `pending` reply whose `reason` opens `copilot-pending`.
2. Repeat it on an `approved`, `proceeded` or `off` verdict whose `copilot.state` is `expired`.
3. Run each repeat through [Waiter launch](../references/waiter-launch.md), at most once every 30 seconds.
4. Stop repeating when the call answers anything else, or once that many seconds have passed since `[HOLD_START]`.
5. Route the last answer as any other:
   - Any other `pending` reply goes on to the readiness check.
   - A refusal or an `unreadable` reply stops this pass.
   - A `blocked` verdict is never a met gate, under either gate mode. Record `review-regression-open`, gate `review`, naming the location its `reason` reads, and hand back.

### Read publication readiness

Use the publication read's head as `[CHECK_HEAD]`. Set `PUBLICATION_PR_FILE`, `MERGE_ROOT` and `STATE_KEY` from the per-PR context. Set `CLEAR_READY_STOP=1` for the merge readiness pass, including the micro entry. A caller using only the readiness result leaves it unset.

```bash
(
  set -eu
  repository=$(jq -er '.repository' "$PUBLICATION_PR_FILE")
  number=$(jq -er '.number' "$PUBLICATION_PR_FILE")
  check=$(env -u GITHUB_REPOSITORY GH_HOST="${repository%%/*}" GH_REPO="${repository#*/}" \
    "$MERGE_ROOT/.agents/skills/github/scripts/github.sh" -C "$MERGE_ROOT" pr-merge "$number" --check)
  if ! current=$(env -u GH_REPO -u GITHUB_REPOSITORY gh pr view "$number" --repo "$repository" \
    --json id,headRefName,headRefOid,state 2>&1); then
    jq -c --arg cause "$current" '
      . + {state: "UNKNOWN", can_merge: false, readable: false, identity_readable: false,
           transient: false, issues: (.issues + ["publication-identity-read-failed: " + $cause])}
    ' <<<"$check"
    exit $?
  fi
  check=$(jq -ce --slurpfile binding "$PUBLICATION_PR_FILE" --argjson check "$check" '
    $binding[0] as $pr |
    def unreadable:
      any($check.issues[]; test("^(gh_error:|not_found:|ci_fetch_failed:|review_fetch_failed:|review_replies_unread:|unknown: cause=read-failed)"));
    if .id != $pr.node or .headRefName != $pr.branch then error("publication-pr-unconfirmed")
    elif .headRefOid != $pr.head then error("publication-head-moved")
    elif .state == "CLOSED" then $check + {state: .state, readable: true}
    elif unreadable then $check + {state: .state, readable: false}
    elif .state != $check.state or (.state | IN("OPEN", "MERGED") | not)
    then error("publication-readiness-unconfirmed")
    else $check + {readable: true}
    end
    | . + {identity_readable: true}
  ' <<<"$current") || exit $?
  if [ "${CLEAR_READY_STOP:-0}" = 1 ] && jq -e '.state == "OPEN" and .readable' >/dev/null <<<"$check"; then
    "$MERGE_ROOT/.agents/skills/orch/scripts/orch-runtime" state post-pr-stop clear --item "$STATE_KEY" >&2
  fi
  printf '%s\n' "$check"
)
```

The result is `CHECK`. A moved head restarts § 3. An identity mismatch preserves the preceding stop and ends the pass. An unreadable identity re-read returns `identity_readable: false` and uses the safe unarm hand-back in § 3.2. A confirmed `CLOSED` result goes to § 7. An unreadable check keeps its diagnostics in `issues` and preserves the stop. Retry by § 3.1, then use the unreadable hand-back below.

### 3.1 Resolve Transient Blockers First

Where `CHECK.transient` is `true`, route each issue by its prefix before any user prompt, then continue to § 3.2. Each re-check repeats § 3's head read.

- `unknown:` has no wait of its own. Re-check once, then continue to § 3.2 with the latest `CHECK`.
- `ci_pending:` waits nowhere here. Continue to § 3.2's gates, then to the CI wait of § 5 step 1 and its pending bound.
- `ci_fetch_failed:` and `ci_unconfigured:` re-check, at most three checks in all. Then continue with the latest `CHECK`.

### 3.2 Act On The Result

An answer with `readable: false` reports the original `issues`, then hands back through the unarm in [Stop routes](../references/merge-contracts.md#stop-routes). Preserve the standing stop. An unreadable identity re-read first takes the publication refresh in [Unarm at a stop](merge-pr-restack.md#unarm-at-a-stop). A pending CI check is a readable blocker and takes the regular CI wait.

`CHECK.state` routes first:

- `MERGED`: set `[ALREADY_MERGED]=true`. Run § 4 without § 4.1, then § 5 step 1, which goes straight to step 2.
- `CLOSED` takes [§ 7 Closed pull request](#closed-pull-request).

`can_merge` routes next:

- `can_merge: true` goes to § 4 once the gates below are met. Show any warnings.
- `can_merge: false` with `transient: true` takes the same route, after § 3.1, in two cases only:
  - Every remaining issue is `ci_pending:`. Pending CI takes the direct attempt of § 5 step 1 and its CI wait.
  - A sole `unknown: cause=computing` takes the explicit queue arm of § 5 step 1.
- Any other readable `false`: show the issues and their suggested fixes. Then:
  - `auto-recommended` takes `Fix and retry` once. The same blocker a second time records `merge-check-blocked`.
  - `ask` presents `Skip` | `Fix and retry`, recommending `Fix and retry`.

The merge gates:

- **Open review threads.** No `CHECK` field reports them. Run § 3.3 before the `not_approved` wait.
- **`not_approved`.** Read the gate mode through the merge's review call. Its `mode` is the item's recorded one ([gates.md § Gate-mode routing](../references/gates.md#gate-mode-routing)).
  - A refusal, or an `unreadable` reply with no `mode`, reads no mode. Report it and stop.
  - `mode` `off`: no approval wait. Go on to § 4. A `pending copilot-pending` answer goes on too, and the call of § 5 step 1 holds the merge call on it.
  - `mode` `approval`: a GitHub-native approval is required. Wait through the review wait ([gates.md § The review call](../references/gates.md#the-review-call)), and repeat the call while it answers `pending`.
    - At a `timeout`, `auto-recommended` records `review-gate-unmet`, and `ask` offers to wait again or stop.

Route the review wait's answers:

- `copilot-error` is never a met gate. Route it by [gates.md § Copilot requests](../references/gates.md#copilot-requests), then run the wait again.
- `comments` is an open thread. Run § 3.3, then the wait again.
- `changes_requested` returns to § 3's readiness check, whose `pr-merge --check` refuses it.
- `proceeded` is a met gate and a local verdict. Orch posts no status. Record it in the § 6 report.
- `blocked` means a regression-against-main blocker stands open on the item, under either mode ([gates.md § Which waiter answers which state](../references/gates.md#which-waiter-answers-which-state)). Record `review-regression-open`, gate `review`, naming the location its `reason` reads, and hand back.
- `unreadable`: run the call once more. A second `unreadable` records `review-gate-read-failed`.

While the item's state carries `pr_approval.forced`, stop waiting for a missing verdict.

- The `Force merge` choice of [submit-pr.md § 4. Review Gate](submit-pr.md#4-review-gate) sets it for the item.
- No push clears it.
- The prepared head takes the `--auto --queue` arm of § 5 step 1.

Bot-specific signals are never merge gates: emoji reactions, sticky-comment prose and checklist text.

- The one exception is a review body's findings section under `Suppressed comments (N)` or `Previously missed (N)`. The reply check that `pr-merge` runs (`review_replies:`) reads it.
- Only GitHub-native review state, the open-thread count and that reply check count.

### 3.3 Thread Read

Read the open review threads by [references/thread-read.md](../references/thread-read.md). That reference owns the read, its triage route, its return points and the list of every other reader of a thread.

## 4. Prepare

Reuse the `[ISSUE]` and `[PR_BRANCH]` that § 3 read for this PR. Run the worktree commands only with an `[ISSUE]`:

```bash
.agents/skills/worktree/scripts/worktree exists [ISSUE]
```

```bash
.agents/skills/worktree/scripts/worktree path [ISSUE]
```

- Bind the printed path as `[WORKTREE_PATH]`.
- Where no issue worktree exists, `[WORKTREE_PATH]` is `[MAIN_REPO_ROOT]`, and § 5 has no issue worktree to remove.

A [micro.md](micro.md) § 4 entry starts here.

- The entry itself binds `[ISSUE]`, `[PR_BRANCH]`, `[STATE_KEY]`, § 1's run-level bindings and the `[ITEM_DIR]` read of § 3.
- A return from § 5 step 1 to § 3.2 makes that entry escape, since § 3 produced no `CHECK` for it.

Read the identity the merge lands under:

```bash
.agents/skills/github/scripts/github.sh bot-token
```

`.configured: false` is an identity decision: the merge would land under the human's name. Then:

- `auto-recommended` records `bot-auth-missing`.
- `ask` presents `Merge as current user` | `Abort`, recommending `Abort`.

### 4.1 Detach Orphaned Children

**Skip if** any of these holds:

- No `[ISSUE]` was extracted.
- `TRACKER` is `github` or `none`.
- The item's state records `children_detached`: [submit-pr.md](submit-pr.md) § 2 step 5 ran this detach before its arm.

```bash
.agents/skills/linear/scripts/linear.sh issues get [ISSUE]
```

For the review audit's in-PR bundle, first run `issues validate-completion [ISSUE] --include-children-of [ISSUE]`.

- A started child whose result has `ok: true` stays attached for this PR's post-merge completion. Leave it out of the orphan split.
- An unreadable validation result or tracker read stops the merge.
- A container child stays a separate PR unit.

Split the remaining `.children` rows by `state_type`:

- `backlog` and `unstarted` are **safe**, `[SAFE_IDS]`.
- Every other state is **active**.
- Both sets empty: go to § 5.

An active child pauses the merge. Ask the user, per child, whether this PR landed its work:

- Yes closes the child Done. A static SSH or confined local lane requests the close through [Controller tracker writes](start-worktree.md#controller-tracker-writes) with the child, its live state, the PR and the owner's disposition.
- No appends it to `[SAFE_IDS]`.
- Abort stops § 4.1.

With `[SAFE_IDS]` still empty, go to § 5. Otherwise detach each safe child, so the merge does not cascade it to Done.

- A detached child keeps its project and takes no new parent. The project-management skill's references/filing.md groups related items by project or label, never by parent.
- A static SSH or confined local lane requests each detach and related link through [Controller tracker writes](start-worktree.md#controller-tracker-writes), with the child, parent, live state and PR. An unconfined local lane runs one detach pair per safe ID:

```bash
.agents/skills/linear/scripts/linear.sh issues update [SAFE_ID] --remove-parent && .agents/skills/linear/scripts/linear.sh issues add-relation [SAFE_ID] --related [ISSUE]
```

A refusal, an unconfirmed result or a non-zero exit holds the merge.

Write this comment with the harness file-write tool to `tmp/detach-comment-[ISSUE].md`, and bind that path as `[BODY_FILE]`:

```markdown
Pending children detached before merge to avoid cascade-Done; each keeps its project and a related relation to this item: [SAFE_IDS].
```

Post it on the original item:

```bash
.agents/skills/linear/scripts/linear.sh comments create [ISSUE] --body-file [BODY_FILE]
```

## 5. Execute The Merge

Use `-C` and absolute paths, never `cd &&` chains.

Use the bound publication PR for the GitHub calls below.

1. **Merge**, before any cleanup.

   `[RECOVERY_COUNT]` starts at `0`. It grows by one per recovery cycle in this run ([merge-contracts.md § Recovery cycle](../references/merge-contracts.md#recovery-cycle)).

   - Nothing persists it. A run resumed after a compaction, or relaunched by the overseer, starts a fresh count.
   - Whatever the count says, a run that keeps returning to ci-fix is the signal the cap exists for.

   `[ALREADY_MERGED]=true` skips to step 2. It keeps the recorded merge decision in the status file and the PR body.

   **Thread read.** Run § 3.3 on every entry to this step, and on every return from the cycles of [merge-contracts.md](../references/merge-contracts.md). Then read the endpoints:

   ```bash
   env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" gh pr view [PR_NUMBER] --json baseRefOid,headRefOid --jq '[.baseRefOid,.headRefOid]|@tsv'
   ```

   - The head is `[PREPARED_HEAD]`, and the base is `[PREPARED_BASE]`.
   - Require `[PREPARED_HEAD]` to equal the bound publication head. A mismatch returns to § 3 for a fresh readiness check and approval, or to micro.md § 4 for a micro entry.
   - `[PREPARED_BASE]` is the recorded base, which can trail the base branch's tip (the harness-ci skill's `wiring.md` reference, § The endpoint expressions).

   A `[MICRO_ENTRY]` run fetches both commits, then classifies the range:

   ```bash
   git -C [WORKTREE_PATH] fetch --quiet --no-tags --no-write-fetch-head origin [PREPARED_BASE] [PREPARED_HEAD]
   ```

   ```bash
   .agents/skills/orch/scripts/orch-runtime tier --base [PREPARED_BASE] --head [PREPARED_HEAD] --repo [WORKTREE_PATH]
   ```

   **The review call before a merge call.**

   - Bind `[REVIEW_BASE_CHECKOUT]` to the consumer base by Gate-mode routing.
   - Run the merge's review call (§ 3). Under `approval`, it also settles the Copilot request of `[PREPARED_HEAD]`.
   - Every merge call re-enters this step, the direct attempt's and the `--auto` arm's alike, so this call runs before each of them.
   - On a `[MICRO_ENTRY]` run, apply the [micro escape read](../references/gates.md#micro-escape-read) to every review reply for `[MICRO_HEAD]` before holding or routing its verdict. Use `[MICRO_HEAD]` as `[HEAD_SHA]` in the read.
   - Hold as § 3's Copilot hold does. `[HOLD_START]` is the time of the first call before this merge call.
   - This hold is the one before a merge call. It is never the triage's `orch-runtime copilot-wait`.

   Route the call's last answer:

   - `blocked`, under either mode, takes § 3.2's `blocked` route.
   - `comments` takes § 3.3, then this step again.
   - `unreadable`: run the call once more. A second `unreadable` records `review-gate-read-failed`.
   - `approved` and `proceeded` go on through this step.
   - `off`: run § 3.3 once more, then go on with no further call.
   - `copilot-error`: route it by [gates.md § Copilot requests](../references/gates.md#copilot-requests), then as the next row.
   - Any other `pending`, a `timeout` or a `changes_requested`:
     - A `[MICRO_ENTRY]` run goes on through this step.
     - So does an item whose state carries `pr_approval.forced`.
     - Any other run returns to § 3 for a fresh readiness check and approval.

   A `[MICRO_ENTRY]` run goes on only where all three hold. Any other answer arms nothing and escapes by micro.md condition 8.

   - The `tier` line reads `tier=micro`.
   - The reply's `mode` is `approval`.
   - `[MICRO_HEAD]` equals `[PREPARED_HEAD]`.

   **Restack proof.** Before either merge route, run the proof block of [merge-pr-restack.md step 3](merge-pr-restack.md#merge-pr-restack-cycle) with this step's `[WORKTREE_PATH]`, `[STATE_KEY]` and `[PREPARED_HEAD]`.

   - Keep its reply as that step says.
   - A nonzero exit records `validation-proof-missing` by [merge-contracts.md § Stop routes](../references/merge-contracts.md#stop-routes).

   **Consumer notice.** Before a direct attempt, queue arm or re-arm, apply [publication.md § PR body](../references/publication.md#pr-body) to the prepared diff and the live PR body's `## Callers` section. Where it requires a notice, read the receipts there for the union of named consumer projects and unread repositories. If the notice, recipient list or required receipts are incomplete or unreadable there, keep the PR unarmed through [Unarm at a stop](merge-pr-restack.md#unarm-at-a-stop) while resolving them. The main push can trigger refresh as soon as the PR lands.

   - On retry, reuse receipts already in `## Callers` for the same PR, consumer and notice. The overseer sends the notice once for each consumer through [peer mail](../references/peer-mail.md#addressing), with the PR link and item ID when there is one. A lane asks its own overseer through [Lane mail](../references/skill-rules.md#lane-mail) and waits for the receipts in `## Callers`. A lane with the `session` channel hands the pending notice back under that same section.
   - Use Jarvis's registered mailbox through the same peer send when `overseer-absent` confirms absence or `no-reader` confirms the recorded overseer is offline. Keep the consumer name in the notice to Jarvis. Record any receipt from the consumer mailbox as well. A receipt with `reader-unjudged` confirms the append. An unreadable record or other failed send leaves delivery unresolved.
   - Use the PR body's `## Callers` as the sole record of each confirmed sent notice ID and its receipt, including the receipt time. Bind each entry to the PR, consumer, recipient and notice it covers. Resolve an uncertain send from the existing peer-mail record before retrying the send. For an uncertain body write, reread the live `## Callers` section before retrying the write.
   - Reread the live PR body. Continue only when the live head and notice still match and `## Callers` holds a confirmed receipt for every required recipient. A moved head returns to § 3. A changed notice or recipient list repeats this check. An unresolved delivery hands back through [Stop routes](../references/merge-contracts.md#stop-routes).

   **Merge route.** `pr-merge` picks the route, and no step here judges it.

   - It either merges past the queue with `--admin`, bound to the prepared head, and exits `0`, or takes the queue and exits `75`.
   - Its `merge-route:` line names the cause (`pr-merge --help` § Merge route).
   - Take the direct attempt below first.
   - [publication.md § Arm auto-merge](../references/publication.md#arm-auto-merge) governs the early arm. Where GitHub has already queued a PR, the attempt exits `75`.
   - Two cases take the explicit `--auto --queue` arm below instead, which never passes `--admin`: an item whose state carries `pr_approval.forced`, and a PR on the `unknown:` route of § 3.2.

   **Who acts.** The lane merges its own PR under the token the `github.sh` router selects (`github.sh --help` names the order).

   - An emergency merge exists only in a consumer whose ruleset lists the consumer's own overseer GitHub App as a bypass actor. Only that app makes it.
   - A merge group that cannot pass because a CI input read from the default branch broke takes the recovery route in the review-gate skill's `SKILL.md` § 4. Operations.

   **The direct attempt.** Follow [merge-attempt.md § Direct attempt](../references/merge-attempt.md#direct-attempt) for the CI wait on the approved head, its pending bound, the exact-head attempt and its exit routing. Its exit `75` takes [merge-contracts.md § Queue wait](../references/merge-contracts.md#queue-wait).

   **Record the merge decision.** After each attempt here or in the arm of [submit-pr.md](submit-pr.md) § 2 step 5, apply [merge-attempt.md § Record the merge decision](../references/merge-attempt.md#record-the-merge-decision) before you route its exit.

   **The `--auto` arm** takes only that same head:

   ```bash
   env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" [MAIN_REPO_ROOT]/.agents/skills/github/scripts/github.sh -C [MAIN_REPO_ROOT] pr-merge [PR_NUMBER] --auto --queue --expected-head [PREPARED_HEAD]
   ```

   Route its exit:

   - Exit `0` merged the prepared head. Continue to step 2.
   - Exit `1` with a line starting `arm: no-merge-gate=<condition>` armed nothing and names why, with or without a `merge-route:` line before it.
     - On the `unknown:` route of § 3.2, record `merge-readiness-unresolved`.
     - Otherwise take the direct attempt above. Its exit `75` routes a base that still queues the PR.
     - Never fall back to a raw `gh pr merge --auto`.
   - Exit `75` means queued or armed. Take [merge-contracts.md § Queue wait](../references/merge-contracts.md#queue-wait), and route its verdict there.
   - On exit `1` with `CLOSED (not merged) PR #[PR_NUMBER]`, take [§ 7 Closed pull request](#closed-pull-request).
   - Any other exit is an exact-head arm failure. Report it and return to § 3.2.

2. **Post the merge comment, complete the issue and close a finished container.** **Skip if** `TRACKER=none`, as for a directed change ([SKILL.md § Tracker Resolution](../SKILL.md#tracker-resolution)), which has no tracker item to post to or complete.

   Before tracker completion or worktree cleanup, post the merge summary through [post-summary.md § 1](post-summary.md#1-post-the-summary), with this PR's and item's caller context, including `publication_pr_file`.

   - A direct delivery ([base-publication.md](base-publication.md)) passes no `pr_number`, so the summary goes on the Linear item alone. A direct delivery of a GitHub-tracked item posts no summary.
   - Include the Validation Routes of every actual round and run under [dev-implement.md § 9.1](../../dev/workflows/dev-implement.md#91-completion-summary-file), the fix and restack runs since the previous summary among them.
   - After the merge-group CI passes, keep the original pending, failed and no-verdict rows. Record that CI proof separately, by its run reference.
   - Post each bundled child's rows on its own item, through the same comment interface. A validation-routing Done-when box reads the rows where [validation.md § Where the records live](../../dev/references/validation.md#where-the-records-live) places them.

   **Linear only from here**, under [SKILL.md § Tracker Resolution](../SKILL.md#tracker-resolution): the rest of this step runs for a Linear item alone.

   - A static SSH or confined local lane requests completion through [Controller tracker writes](start-worktree.md#controller-tracker-writes). The controller owns the tracker write. An unconfined local lane owns its completion after the merge.
   - The runtime's [Lane close](../references/lane-reach.md#lane-close) can recover the lane's recorded proofs from the merged pull request, including a delivery with partial evidence.
   - The overseer owns the remaining post-merge checks on the same item.

   Before completion:

   - Give every development remainder from a cut its own issue.
   - Keep post-merge boxes on `[ISSUE]` in the form the project-management skill's `references/filing.md` § Done when states.
   - Resolve [start.md § Approved Triage checklist](start.md#approved-triage-checklist) for a Linear item. Preserve an approved mirror's synced description and use its approved numbered criteria and verification record.

   Linear's GitHub integration can set `[ISSUE]` Done when the PR merges.

   - Read the item live, and complete it with the command below even where the integration already set Done.
   - The merge lane never writes In Review or In Progress.
   - Box acceptance follows [SKILL.md § The Cycle](../SKILL.md#the-cycle), The overseer reads results.
   - For a failed post-merge check, follow [oversee-events.md](../references/oversee-events.md) § Verification.

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/linear/scripts/linear.sh issues get [ISSUE]
   ```

   ```bash
   env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" gh pr view [PR_NUMBER] --json mergedAt --jq .mergedAt
   ```

   That live UTC timestamp is `[MERGED_AT]`. An absent or unreadable timestamp is a tracker-completion failure.

   On a pull-request delivery, read the PR body:

   ```bash
   env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" gh pr view [PR_NUMBER] --json body --jq .body
   ```

   Write `[EVIDENCE_FILE]` under the checkout's `tmp/`: one `N: text` line per selected box, the text citing the recorded proof.

   - On a pull-request delivery, take `[MET_BOXES]` and those lines from the body's `## Done-when evidence` section.
   - For an approved mirror, require exactly one matching `Approved Triage checklist:` line from the PR body before using its numbers. Compare the UUID, ask, answer and digest to the current approval file. A direct delivery verifies the same binding on the proof it read against the published head. Keep mismatched proof unresolved.
   - A direct delivery ([base-publication.md](base-publication.md)) creates no pull request and reads no body.
   - Include an already-ticked box whose Evidence line needs adding, from the attached evidence file that holds its proof.
   - Select `[MET_BOXES]` under the acceptance rule. Write `all` only where that rule accepts every box. Otherwise list the box numbers in section order from 1, comma-separated.
   - Where no box needs a tick or an Evidence line, omit both `--done-when-met` and `--evidence-file`.
   - A section of plain bullets with no checkbox takes `all`, which ticks nothing and sets Done.

   For a request to the controller, include the live item state, the merged PR or direct delivery receipt, `[MERGED_AT]`, each selected box and its proof, and any approved Triage binding. The controller reads the merge or direct delivery, resolves the evidence and approval independently, runs the same completion command and returns its proof and state. An unconfined local lane runs:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/linear/scripts/linear.sh issues complete [ISSUE] --post-merge-at [MERGED_AT] --done-when-met [MET_BOXES] --evidence-file [EVIDENCE_FILE]
   ```

   For an approved mirror, add `--approved-triage-file [APPROVAL_FILE]`, including when the evidence flags are omitted. Verify the returned proof and state through that command.

   - Hold a rate-limited completion under the linear skill's `patterns/workflow-actions.md` § Quota Holds. Never record it as a failed step.
   - A required supersession that fails stays a tracker-completion failure after Done.
     - Keep the transition and its structured `supersession-incomplete` diagnostic.
     - Then retry through the same owner and completion command, with the action and options the diagnostic gives and without summary flags. A static SSH or confined local lane uses the existing ask and the recorded partial receipt.
     - That retry succeeds only after an open child's disposition.
   - Done alone does not prove these effects completed.
   - A canceled or unreadable issue is a tracker failure, not a merge record. Carry the diagnostic into § 6, and claim no tracker completion.

   **Complete the in-PR bundle's children.** This step alone selects each child's proved boxes and completes the child at merge.

   - The `issues get [ISSUE]` read above lists the children as `.children` rows, each with its `.id` and `.state_type`. Include children the GitHub integration already set Done.
   - Take each non-canceled child that this PR's child `Closes` lines name.
   - For each, repeat the live read and the completion route above with its ID, its own box selection and evidence file, and the same `[MERGED_AT]`. Keep `[ISSUE]` bound to the parent, and keep post-merge boxes on each child.
   - The call moves a qualified started child to Verifying while post-merge boxes remain open, and to Done otherwise. Record each child still Verifying in § 6 for the overseer.
   - A child read or completion failure is a tracker-completion failure.
   - Reconciliation's key search finds a child closed on its parent's `Closes` line. It can report `verifying-merge-unread` for a shared child's release-triggered or `+Nh` merge box. Then `orch-runtime reconcile-items --merged [CHILD]=[OWNER/REPO]#[PR_NUMBER]` judges the box from this merge ([verify.md § 1](verify.md#1-read-open-checks)). Name that command in the child handoff.

   **The container closes when its last child closes.**

   - Read `.parent_id` from the live issue. Empty: go to step 3.
   - Fetch the parent with its bundle. Children, or an `agent:multi` label, make the parent a container, unless its read reports `in_pr_bundle` true ([skill-rules.md § Coordination](../references/skill-rules.md#coordination)). Not a container: go to step 3.
   - An unreadable parent is a tracker failure.
   - Close the container through the runtime's serialized close, which keeps it open while a child is open. A static SSH or confined local lane requests the operation through [Controller tracker writes](start-worktree.md#controller-tracker-writes) with the observed parent, child outcome and delivery proof. The controller runs the command and returns its result. An unconfined local lane runs:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime container-close [MAIN_REPO_ROOT] [PARENT_ID]
   ```

   Keep its stderr diagnostics for § 6. Route its output:

   - `container-close: left cause=confined owner=overseer`, exit `0`: a confined lane closes nothing here, and the overseer's own route closes the container. Record `container [PARENT_ID] left to the overseer` in § 6, and climb no further.
   - `closed [PARENT_ID]`: where its stderr carries `container-close: canceled parent-id=[PARENT_ID]`, record `[PARENT_ID] → Canceled` in § 6. Otherwise record `[PARENT_ID] → Done`. If this container has a container parent, repeat this step for that parent.
   - `deferred [CHILD_IDS...]`: record `container [PARENT_ID] stays open (pending: [CHILD_IDS])` in § 6. Where `[ISSUE]` is among them and reads Verifying, the overseer closes the container after verification sets it Done. A bare `deferred` means the lock wait expired: report it.
   - `held [PARENT_ID] [HOLD_RESET]`: hold the command under the linear skill's `patterns/workflow-actions.md` § Quota Holds, and climb no further.
   - A nonzero exit keeps the container open. Carry its diagnostic into § 6, and climb no further. Report `container [PARENT_ID] stays open; rerun orch-runtime container-close once [CAUSE] is fixed`. A `completion-refused` refusal prints each refused row: follow each row's `remedy` before the rerun.

3. **Sync the main repo.** In a lane, skip this step. Once the overseer's close records the landing, the overseer brings the base checkout to the landed base with `sync-base`. A run outside a lane syncs after every merge:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/sync-base [MAIN_REPO_ROOT]
   ```

   - Its stdout is `[BASE_BRANCH]`.
   - On success, read `refs/heads/[BASE_BRANCH]` as `[NEW_SHA]`, and report it in § 6.
   - On a non-zero exit, the base stays unsynchronized. Carry the script's diagnostic into § 6's warning. Then, before cleanup, read the branch and the two SHAs:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/resolve-base-branch [MAIN_REPO_ROOT]
   ```

   ```bash
   git -C [MAIN_REPO_ROOT] rev-parse "refs/heads/[BASE_BRANCH]"
   ```

   ```bash
   git -C [MAIN_REPO_ROOT] rev-parse "refs/remotes/origin/[BASE_BRANCH]"
   ```

   The outputs are `[BASE_BRANCH]`, `[LOCAL_SHA]` and `[ORIGIN_SHA]`. A failed ref read stays in the warning as its cause. Never record the sync as done.

4. **Prepare branch and worktree cleanup.**

   - In a lane, the overseer's close owns branch and worktree cleanup. Its release of the item's origin branches is [lane-reach.md § What the close does](../references/lane-reach.md#what-the-close-does). The lane still runs step 6's close-out.
   - A local close keeps a dirty or unmerged worktree, and records the reason.
   - The static SSH provider can remove a clean detached worktree without checking whether another ref reaches its HEAD. Preserve needed commits before you hand back a hosted lane for close.
   - A run outside a lane cleans up only the PR's own branch and worktree, never unrelated branches or sibling worktrees:

   ```bash
   env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" gh pr view [PR_NUMBER] --json headRefName --jq .headRefName
   ```

   Judge the PR's worktree by [merge-contracts.md § Disposal predicate](../references/merge-contracts.md#disposal-predicate). A worktree kept on another branch leaves the merged branch to the branch delete below.

   **The merged predicate is `worktree cleanup`'s.** A branch carrying commits past its merged PR is unmerged work.

   - `worktree remove` applies this predicate when it deletes the branch.
   - A nonzero exit after the tree is gone means the branch survived, and its diagnostic names the lookup's answer. Report that as `kept` in § 6's `Branch` row.

   With no qualifying worktree, delete the local `[PR_BRANCH]` only where no worktree owns it. Check first:

   ```bash
   git -C [MAIN_REPO_ROOT] worktree list --porcelain
   ```

   - A `branch refs/heads/[PR_BRANCH]` line means a worktree still has the branch checked out. Keep the branch, and note it in § 6.
   - Where no such line stands, and the branch is present locally and not current, compare the PR's head with the branch's tip:

   ```bash
   env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" gh pr view [PR_NUMBER] --json headRefOid --jq .headRefOid
   ```

   ```bash
   git -C "$MERGE_ROOT" rev-parse --verify --end-of-options "refs/heads/$PR_BRANCH"
   ```

   - Pass `MERGE_ROOT` and `PR_BRANCH` as environment data. On equal tips, run `git -C "$MERGE_ROOT" branch -D -- "$PR_BRANCH"`.
   - Different: the branch carries commits the merge did not take. Keep it, and report it `kept` in § 6's `Branch` row.
   - Never run `git branch -d` here.

   For `merge-pr all`, or on the user's request, also sweep the project:

   - Pass each local branch as `BRANCH` and the base as `BASE_BRANCH` in the environment. Read with `env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" gh pr list --head="$BRANCH" --base="$BASE_BRANCH" --state all --json number,state,headRefOid,isCrossRepository`.
   - Delete without asking only a branch with no worktree whose tip equals the `headRefOid` of one of its **merged**, non-cross-repository PRs. That is the predicate `worktree cleanup` applies. Neither state alone nor a merge into another base passes.
   - Leave every other branch.
   - Ask before you remove a stale worktree or a branch with no PR.
   - Compare `ls [TREES_DIR]/` with `worktree list --porcelain` for orphan folders, and ask before you remove any.

5. **Answer the threads the wait's guard did not catch.** Read the merged PR's unresolved threads once, and answer each. Resolve the merge commit first:

   ```bash
   env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" gh pr view [PR_NUMBER] --json mergeCommit --jq .mergeCommit.oid
   ```

   ```bash
   env -u GITHUB_REPOSITORY GH_HOST="[MERGE_REPO_HOST]" GH_REPO="[MERGE_REPO_SLUG]" [MAIN_REPO_ROOT]/.agents/skills/github/scripts/github.sh -C [MAIN_REPO_ROOT] pr-threads [PR_NUMBER] --unresolved
   ```

   - That oid is `[MERGE_SHA]`.
   - Each reply is one of the three dispositions of [finding-disposition.md](../../reviewer/references/finding-disposition.md): `Declined: [reason]`, `Fixed in [MERGE_SHA]`, or `Tracked: [ISSUE_ID]`.
   - For `Tracked`, first create the issue under [skill-rules.md § Coordination](../references/skill-rules.md#coordination).
   - Reply and resolve through `github.sh post-reply` and `github.sh resolve-thread`, using the same host, repository and main checkout as the read above.
   - This read happens once: nothing reads a merged PR's threads after it.

6. **Verify the project and close the item out.**

   For a merged PR that required a consumer notice, including an already-merged entry or resumed close-out, read every required receipt from `## Callers` in the merged PR's live body. Check that each receipt time precedes GitHub's `mergedAt` for that PR. Report missing, unreadable or late receipts in § 6 and carry them to the overseer. Receipts sent before merge prove delivery before the merge-triggered refresh.

   If verification, a required record read or copy, or close-out fails, keep the worktree. Report the diagnostic in § 6 and take § 7's unfinished close-out route.

   Choose one close-out route and run it once. A hosted lane is unconfined and takes **The close-out elsewhere**, which copies the record before the archived close-out. For other runs, take **The close-out in a confined lane** if the environment has `AGENT_RUNTIME_CONFINED=1`. Otherwise take **The close-out elsewhere**.

   - Run the build, install and verification work the project's own instructions require after a merge. This workflow defines no generic command and infers none.
   - The route the project's own instructions name records its install record (`.kendex-lock.json`). The lane never records it after a merge or a restack.
   - Report the command and its diagnostic on a verification failure.
   - In a hosted lane, run `git stash list` in the lane worktree before close-out. Clear a nonempty list using the recovery pushes and drops in [The lane's steps before a park](../references/oversee-lanes.md#the-lanes-steps-before-a-park). Continue once the read succeeds with an empty list. If the read or cleanup fails, take § 7's unfinished close-out route.

   **The close-out in a confined lane.** Skip the copy and the archived close-out below. Where the verification passed, run the close-out with no `--archive` pair:

   ```bash
   .agents/skills/orch/scripts/orch-runtime state remove --item [STATE_KEY] --merged "[MERGE_REPO_SLUG]#[PR_NUMBER]"
   ```

   - A successful call stamps the item's record and answers `state-remove: left cause=confined owner=overseer`. The stamp completes close-out.
   - The overseer's close reads the stamp as this step's end. It ends the lane on its merge, and keeps the item's files with the open item ([schemas/workflow-state.md § Item close-out](../schemas/workflow-state.md#item-close-out)).
   - § 6's `tmp/ close-out` line reads `left to the overseer's close`.
   - A refusal keeps the worktree, and its key goes on that line.

   **The close-out elsewhere.** In an unconfined lane, save the item's record for the overseer's cycle row before the close-out. The copy to Git-ignored `tmp/cycle-state/` needs no path admission under [dev § Round Contract](../../dev/SKILL.md#round-contract).

   - Read its path, the reply's `result.path`, with `orch-runtime state path --item [STATE_KEY]` from `[MAIN_REPO_ROOT]`.
   - Create `[MAIN_REPO_ROOT]/tmp/cycle-state/` if needed.
   - Copy the record once to `[MAIN_REPO_ROOT]/tmp/cycle-state/workflow-state-pr-[PR_NUMBER].json`, named by the merged PR whatever `[STATE_KEY]` is.
   - If an earlier close-out removed the record, keep the saved copy for the cycle. Run the close-out below so the replacement records its own verified delivery. A repeat of the same attempt and delivery keeps the completed receipt when all checkpoint results are settled.
   - Where neither reads as a JSON object, report the failure and keep the worktree.

   Close the item out before any worktree removal, whatever the item's tracker state: Done, Verifying, or In Review with a box still open.

   - Verified merge close-out can delete the lane's recorded review checkpoints from origin. See [lane close outcomes](../references/lane-reach.md#what-the-close-does) for the recorded outcomes. A hold on stopping or removing a hosted lane's host does not cover this close-out.
   - An `unconfirmed` receipt entry means the remote deletion result is unknown. Repeat the named merged close to check the recorded ref and retry only at its recorded tip.
   - The overseer's close never runs it for an open item: it refuses `lane-live` while the record stands.
   - Pass no `--state-dir`: the runtime resolves the state folder the run's launch names.
   - Where § 4 found an issue worktree, pass its `tmp/` as input to `--archive`. Otherwise omit the `--archive` pair. When an archive root is configured, the command writes the tarball there without path admission.

   ```bash
   .agents/skills/orch/scripts/orch-runtime state remove --item [STATE_KEY] --merged "[MERGE_REPO_SLUG]#[PR_NUMBER]" --archive [WORKTREE_PATH]/tmp
   ```

   - A successful call completes close-out. Use its `result.kept` on § 6's `tmp/ close-out` line. [schemas/workflow-state.md § Item close-out](../schemas/workflow-state.md#item-close-out) owns the archive and reply.
   - A refusal keeps the worktree, since the worktree's records may be in no archive. The refusal's key goes on that line, and the worktree line reads `standing — close-out refused`.

   **The worktree.**

   Reach this step on a successful close-out.

   - A lane leaves its worktree: the overseer's close stops the session, then releases the worktree (step 4). § 6's worktree line reads `standing — left to the overseer's close`.
   - A run outside a lane removes the worktree once the project verification passed and the close-out is done.
     - First judge the worktree again by [merge-contracts.md § Disposal predicate](../references/merge-contracts.md#disposal-predicate), whole: step 5's replies and this step's build can each dirty the tree or move the branch.
     - `worktree remove` refuses nothing itself. Uncommitted content, untracked content and a worktree moved to another branch all leave with the folder. The predicate is the only guard.
     - Where every part holds, remove the worktree from `[MAIN_REPO_ROOT]`:

       ```bash
       env -u GH_REPO -u GITHUB_REPOSITORY [MAIN_REPO_ROOT]/.agents/skills/worktree/scripts/worktree remove [ISSUE]
       ```

   A foreign-lease refusal keeps the worktree. Carry its diagnostic onto § 6's worktree line. Where § 4 found an issue worktree, read its path last, whichever way the removal went:

   ```bash
   ls -d -- "[WORKTREE_PATH]"
   ```

   `No such file or directory` is the removal. A listed path is a worktree still standing. Write § 6 after this step, never before.

### Resume Close-out

For a merged-event directive, use its repository and pull request as `[MERGE_REPO_SLUG]` and `[PR_NUMBER]` in step 6. Take the merge verification and close-out in that step before presenting the results.

For a start handoff at close-out, results or return, read `[MERGE_REPO_SLUG]` from the checkout as § 5 directs. Pass the handoff's `branch` and every PR number in its `merged` list:

```bash
.agents/skills/orch/scripts/orch-runtime state close-out-delivery --repo [MERGE_REPO_SLUG] --branch [HANDOFF_BRANCH] [HANDOFF_PR_NUMBERS]
```

Bind `[PR_NUMBER]`, `[PR_BRANCH]` and `[TITLE]` from the reply's `result.pr`, `result.branch` and `result.title`. If the read fails or the match is missing or ambiguous, report the cause and take § 7's unfinished close-out route.

Take § 1's publication repository and bind the selected PR by [Read the publication pull request](#read-the-publication-pull-request). Bind `[ISSUE]` and `[STATE_KEY]` from the caller's `[ISSUE_ID]`. Use § 1's common-root read for `[MAIN_REPO_ROOT]` and § 4's worktree lookup for `[WORKTREE_PATH]`. Use § 3's state-path read for `[ITEM_DIR]` when presenting results. A failed context read takes § 7's unfinished close-out route.

When resuming at results or return, establish close-out success under [lane-reach.md § How a running lane is judged](../references/lane-reach.md#how-a-running-lane-is-judged). A replacement session completing its phase's earlier merge needs a stamp or receipt that identifies its launch and verified delivery. Run any remaining work of step 6 before presenting results. Use the handoff's existing facts for completed steps and report unread results as unread. Present § 6 only if it is still owed or the resumed close-out changes its result. Then run § 7 with the close-out outcome.

## 6. Present Results

Output: [Lane Output](../references/skill-rules.md#lane-output).

<output_format>

### ✅ MERGED — PR #[N]: [TITLE]

| Field | Value |
|-------|-------|
| Branch | [BRANCH_NAME] (deleted / kept) |
| Issue Tracker | [ISSUE_ID] → Done / still open — [tracker result or cause from § 5 step 2] |
| Container | [PARENT_ID] → Done / Canceled / deferred / held / left to the overseer — [pending ids or cause] |
| Base sync | local `[BASE_BRANCH]` → [NEW_SHA] |

tmp/ close-out: [KEPT_LINE_OR_FIRST_REFUSAL_LINE]

Worktree `[WORKTREE_PATH]` gone / standing — [cause]

</output_format>

- The `Container` row appears only where § 5 step 2 found a container parent.
- In a lane, the `Branch` and `Base sync` rows read `left to the overseer's close`.
- Where § 5 step 3 failed, `Base sync` carries the warning in place of a SHA: `⚠️ local [BASE_BRANCH] STALE at [LOCAL_SHA] (origin/[BASE_BRANCH] at [ORIGIN_SHA]) — [CAUSE]`.
- The worktree line closes the block with step 6's reading: `gone`, or `standing — [cause]`.
  - The cause is the one the disposal predicate named, `foreign lease`, `project verification failed`, `close-out refused` or `left to the overseer's close`.
  - Omit the line only where § 4 found no issue worktree.
- The `tmp/ close-out` line carries the archive step 6's close-out reported, its refusal key, or, in a confined lane, `left to the overseer's close`. Omit it where that step never ran.
- Add a `Review gate` row only where the merge did not proceed on a plain `approved` verdict: `⚠️ reviewer-down proceed (no reviewer posted; PR_REVIEW_ON_TIMEOUT=proceed)` or `⚠️ forced (user override)`.
- Add a `Consumer notice` row for a PR that required a notice. Report whether `## Callers` in the merged PR body proves delivery before merge, and name each recipient whose receipt is missing, unreadable or late.

For `merge-pr all`, add the cross-PR analysis and a merge table:

Output: [Lane Output](../references/skill-rules.md#lane-output).

<output_format>

### 📋 MERGE SUMMARY

| Status | PR | Issue | Note |
|--------|-----|-------|------|
| ✅ | #[N] | [ISSUE_ID] - [TITLE] | Merged |
| ⏭️ | #[P] | [ISSUE_ID] - [TITLE] | Review threads |
| ❌ | #[Q] | [ISSUE_ID] - [TITLE] | Merge conflicts |

Total: [N] PRs merged | Base sync: local `[BASE_BRANCH]` → [NEW_SHA]

Legend: ✅ merged  ⏭️ skipped (user)  ❌ skipped (error)

</output_format>

## 7. Return

- A confirmed merge takes § 5 through step 6 with the skips its route names. A quick change takes [micro.md § 5](micro.md#5-return) for close-out.
- **Unfinished close-out.** Report the cause and the step left to resume. In a lane, follow [§ Lane mail](../references/skill-rules.md#lane-mail) to end the turn with close-out still owed.
- When step 6 has confirmed close-out and this is the lane's final return, follow [§ Lane finish](../references/skill-rules.md#lane-finish).
- A run outside a lane whose issue worktree still stands, with no cause on § 6's worktree line, has not finished.
- A run that handed back at a verdict other than a merge reports that verdict and ends. It does not resume.

### Closed pull request

Read when readiness, a merge attempt or a queue wait finds this PR closed without a merge.

1. Refresh the publication read. Require the bound repository, number, node, branch and head and a `CLOSED` state. An unreadable result or mismatch hands back with the standing stop intact.
2. Unarm only this PR through [Stop routes](../references/merge-contracts.md#stop-routes). Record no closed stop until it confirms removal.
3. Outside a lane or with `[PR_OWNERSHIP]` `foreign`, record and post `pr-closed-unmerged` by Stop routes. Report the stop and end.
4. With `[PR_OWNERSHIP]` `own`, use the lane's starting worktree, even where § 4 found no worktree. Push before recording the stop by [Preserve the branch before retirement](../references/skill-rules.md#preserve-the-branch-before-retirement):

   ```bash
   jq -cn --arg worktree "$LANE_CHECKOUT" '{op: "record-push", mode: "branch", preserve: true, worktree: $worktree}' > "$PRESERVE_REQUEST" &&
     .agents/skills/orch/scripts/orch-runtime op --item "$STATE_KEY" --request "$PRESERVE_REQUEST" &&
     .agents/skills/orch/scripts/orch-runtime state post-pr-stop record --item "$STATE_KEY" --name pr-closed-unmerged --gate merge --remaining "$REMAINING" --comment-file "$ITEM_DIR/post-pr-stop-$STATE_KEY.md"
   ```

   Set `PRESERVE_REQUEST` to a request path in `[ITEM_DIR]`. Use the scope and values bound above as environment data.

   - On success, post the comment by Stop routes, report `pr-closed-unmerged` and end with the lane's final return.
   - Where the preservation refuses, nothing records the stop. Report the refusal's cause and leave the sandbox for the overseer's close. Follow [§ Lane mail](../references/skill-rules.md#lane-mail) to end the turn.
