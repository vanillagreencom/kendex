# Route the current Copilot head

Run on a published head from [submit-pr.md](submit-pr.md#2-push-and-submit) or after [PR comment triage](review-pr-comments.md). Carry the caller's worktree, item and pull request.

## Read and bind the head

Check workflow state's `pr_order` before reading the head.

- For `open-first-returned` or `push-first`, keep the lane's `Review:` line pending and return to [publication](submit-pr.md#2-push-and-submit) without sending either.
- For `push-first-returned`, complete [publication step 4's Push-first ready head](submit-pr.md#2-push-and-submit) even if the head is already ready. Continue below once that step records `push-first-pushed`.

1. Run [Current-head Copilot wait](../references/copilot-head-route.md#current-head-copilot-wait) and route its reply by that section's table. Keep the reply as `[COPILOT_WAIT]`.
2. Bind `[REVIEW_BASE_CHECKOUT]` per [Gate-mode routing](../references/gates.md#gate-mode-routing).
   - Run [the review call](../references/gates.md#the-review-call) once, from `[WORKTREE_PATH]`, with `[MARK_READY]` `false`. Keep its reply as `[REVIEW_READ]`.
   - Where the call's `head` differs from `[COPILOT_WAIT]`'s, run the wait again, then the call.
3. Route the reply:
   - A refusal ends this route. Report its keyed line.
   - If `status` is `unreadable`, report `reason` and `detail` and stop, even when `mode` is absent.
   - A `pending` reply whose `reason` opens `head-moved` restarts this route from its Copilot wait.
4. Under either gate mode, bind the reply's `head` as `[HEAD_SHA]` before any approval-only exit.
5. Read every review of the pull request, oldest first, one id, login, `commit_id`, `state` and body per line:

   ```bash
   env -u GH_REPO -u GITHUB_REPOSITORY gh api --paginate 'repos/{owner}/{repo}/pulls/[PR_NUMBER]/reviews' --jq '.[] | [.id, .user.login, .commit_id, .state, .body] | @tsv'
   ```

Run the [body check](../references/copilot-head-route.md#body-findings) before choosing a route.

## Routes

1. `off` ends this route once the body check exits `0`, per [Gate-mode routing](../references/gates.md#gate-mode-routing).
2. Under `approval`, stop after the body check exits `0` if this pass handled no Copilot thread or review-body item.
3. A reviews line whose `commit_id` is `[HEAD_SHA]` and whose `state` is `APPROVED` ends this route after the body check's exit `0`: the head is approved.
4. After Copilot threads are answered and resolved, compare `[HEAD_SHA]` with the `commit_id` on the last `copilot-pull-request-reviewer[bot]` line.
   - **Head unmoved.** Send the [notice](#notice) with the first line `copilot-declined-unchanged PR #[PR_NUMBER] head [HEAD_SHA]`.
     - Under it, add one line per thread that `github.sh pr-threads [PR_NUMBER]` lists with `author` `copilot-pull-request-reviewer`. Each line gives the thread's `id`, its location and the reply that answered it, a decline's reason included.
     - Request no Copilot re-review. The overseer approves the head under [copilot-head-notices.md](../references/copilot-head-notices.md).
   - **Head moved**, by a push for any reviewer's thread or body finding. Route `[REVIEW_READ]`'s `request` by [Copilot requests](../references/gates.md#copilot-requests).
     - `requested` or `existing` takes [the wait on a moved head](../references/copilot-head-route.md#the-wait-on-a-moved-head).
     - `fallback` starts no wait, and takes that Copilot requests section's fallback route.
     - This route sends none of the notices the reply's `notices` names.

## Notice

In a lane, write the notice with the harness file tool to `[WORKTREE_PATH]/tmp/copilot-head-[ISSUE_ID].md`, then send it:

```bash
.agents/skills/mailbox/scripts/lane-mail notice --item [ISSUE_ID] --file [WORKTREE_PATH]/tmp/copilot-head-[ISSUE_ID].md
```

Outside a lane no overseer reads a notice, and the caller's own review wait decides the head.
