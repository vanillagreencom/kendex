# Route the current Copilot head

Run on a published head from [submit-pr.md](submit-pr.md#2-push-and-submit) or after [PR comment triage](review-pr-comments.md). Carry the caller's worktree, item and pull request.

## Read and bind the head

**Skip if** workflow state `pr_order` is `open-first-returned`, `push-first` or `push-first-returned`, unless the publication caller bypasses this block. While a skip holds, this workflow sends no notice or review request.

- For `open-first-returned` or `push-first`, keep the lane's `Review:` line pending and return to [publication](submit-pr.md#2-push-and-submit).
- For `push-first-returned`, end this invocation and return to triage. After triage returns, [publication](submit-pr.md#2-push-and-submit) step 1 confirms the combined push. Step 4 then runs **Push-first ready head**, even if the head is already ready. That block records `push-first-pushed` and calls this workflow through **Published-head route**.

1. Clear `[COPILOT_WAIT]` on entry to this step, including on a restart. Follow [Current-head Copilot wait](../references/copilot-head-route.md#current-head-copilot-wait). If it returns a reply, keep it as `[COPILOT_WAIT]` and route it by that section's table.
2. Bind `[REVIEW_BASE_CHECKOUT]` per [Gate-mode routing](../references/gates.md#gate-mode-routing). Run [the review call](../references/gates.md#the-review-call) once, from `[WORKTREE_PATH]`, with `[MARK_READY]` `false`. Keep its reply as `[REVIEW_READ]`.
3. Route the reply in this order.
   - On refusal, report the keyed line and stop.
   - If `status` is `unreadable`, report `reason` and `detail` when present, then stop, even when `mode` or `head` is absent.
   - If the reply is `pending` with a `reason` starting with `head-moved`, return to step 1.
   - If a remaining review reply has no `head`, report the missing head and stop. If `[COPILOT_WAIT]` holds a reply from this pass and its `head` differs from the review reply's, return to step 1.
4. Under either gate mode, bind the reply's `head` as `[HEAD_SHA]` before any approval-only exit.
5. Read every review of the pull request, oldest first, one id, login, `commit_id`, `state` and body per line:

   ```bash
   env -u GH_REPO -u GITHUB_REPOSITORY gh api --paginate 'repos/{owner}/{repo}/pulls/[PR_NUMBER]/reviews' --jq '.[] | [.id, .user.login, .commit_id, .state, .body] | @tsv'
   ```

Run the [body check](../references/copilot-head-route.md#body-findings) before choosing a route.

## Routes

1. `off` ends this route once the body check exits `0`, per [Gate-mode routing](../references/gates.md#gate-mode-routing).
2. Under `approval`, stop after the body check exits `0` if PR comment triage called this route and handled no Copilot thread or review-body item.
3. A reviews line whose `commit_id` is `[HEAD_SHA]` and whose `state` is `APPROVED` ends this route after the body check's exit `0`: the head is approved.
4. After Copilot threads are answered and resolved, compare `[HEAD_SHA]` with the `commit_id` on the last `copilot-pull-request-reviewer[bot]` line.
   - **Head unmoved.** Send the [notice](#notice) with the first line `copilot-declined-unchanged PR #[PR_NUMBER] head [HEAD_SHA]`.
     - Under it, add one line per thread that `github.sh pr-threads [PR_NUMBER]` lists with `author` `copilot-pull-request-reviewer`. Each line gives the thread's `id`, its location and the reply that answered it, a decline's reason included.
     - Request no Copilot re-review. The overseer approves the head under [copilot-head-notices.md](../references/copilot-head-notices.md).
   - **Head moved**, by a push for any reviewer's thread or body finding. Route `[REVIEW_READ]`'s `request` by [Copilot requests](../references/gates.md#copilot-requests).
     - `requested` or `existing` takes [the wait on a moved head](../references/copilot-head-route.md#the-wait-on-a-moved-head).
     - `fallback` starts no wait, and takes that Copilot requests section's fallback route.
     - This route sends none of the notices the reply's `notices` names.

## Triage review-body findings

On exit `1` with `suppressed-entry` lines, apply [submit-pr.md § 2's quick-change triage rule](submit-pr.md#2-push-and-submit) before the triage pass. Save `[HEAD_SHA]` as `[BODY_REVIEW_HEAD]` in the new pass's context, then loop to [review-pr-comments.md](review-pr-comments.md) § 2.
- Each entry is an item: `source_type: "review-body"`, `source_id` the entry's token, and the finding's text from the review at `[BODY_REVIEW_HEAD]` in the reviews read.
- Carry that head with each entry's source identity through analysis, reporting and publication. A later head read or fix push never replaces it.
- The pass runs that workflow's §§ 5-6: Recurrence before the cap, the fix set, verification and the cause records included. That workflow's § 6.3 posts the body replies and counts the pass once.
- After that workflow's § 6.3, restart this route from its Copilot wait, review call, reviews read and route selection, the body check included. A pushed head's body findings take their own pass, with that head as their source.
- Keep the handled body items with their source-reviewed heads for the skip decision and the notices.
- Complete that workflow's § 8 before returning to the caller with the current head and whether the pass pushed.
- Discard every route selected before the pass.

## Triage open threads

Apply [submit-pr.md § 2's quick-change triage rule](submit-pr.md#2-push-and-submit) before the triage pass. Update the baseline, and loop to review-pr-comments.md § 1 for each open thread this triage has not answered, as its § 6.3 does. This route then routes the head again, with one exception:
- The call answers `comments` while any thread stands open. Where every open thread is one review-pr-comments.md § 7.1 keeps open for a human, every repeat answers `comments` until the human answers.
- On such a `comments`, end this route and leave the head to the caller's own review wait.

## Notice

In a lane, write the notice with the harness file tool to `[WORKTREE_PATH]/tmp/copilot-head-[ISSUE_ID].md`, then send it:

```bash
.agents/skills/mailbox/scripts/lane-mail notice --item [ISSUE_ID] --file [WORKTREE_PATH]/tmp/copilot-head-[ISSUE_ID].md
```

Outside a lane no overseer reads a notice, and the caller's own review wait decides the head.
