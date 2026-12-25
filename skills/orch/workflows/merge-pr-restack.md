# Merge-pr restack cycle

Run this cycle when the base, not CI, blocks a pull request. Two verdicts route here: a `conflicting` `queue-watch` verdict in [merge-contracts.md § Queue wait](../references/merge-contracts.md#queue-wait), and the `worktree-push-base-conflict` refusal of [submit-pr.md](submit-pr.md) § 2 step 1.

- A submit-pr caller runs steps 1-3, then continues its own workflow.
- A merge-pr caller runs steps 1-4, and step 4 returns it to merge-pr.md.
- [§ Unarm at a stop](#unarm-at-a-stop) runs step 1 alone and pushes or restacks nothing.
- Never route a base conflict into ci-fix.

With `ORCH_DELIVERY=push-base`, no pull request exists:

- Skip step 1.
- Run step 2 through the guarded restack and its rules reload.
- Then, before step 2's validation, return to [base-publication.md](base-publication.md) from its entry. That route checks internal review, prepares, and returns control for another rules reload. It then validates the exact prepared head and transports it against its pinned base.
- Skip step 3 and the pull-request proof and merge steps.
- A failed restack, validation or transport hands back without a completion notice.

1. **Unarm the PR before any push.**

   - Read its node id, base branch and live arm with `env -u GH_REPO -u GITHUB_REPOSITORY gh pr view [PR_NUMBER] --json id,baseRefName,autoMergeRequest`. Keep the PR number and base branch for the publication reply in step 3.
   - Where `autoMergeRequest` is set, first disable auto-merge with `github.sh merge-queue-mutation disablePullRequestAutoMerge [PR_NODE_ID]`.
   - Then read the PR's `mergeQueueEntry` with the GraphQL query of [merge-contracts.md § Entry-ahead wait](../references/merge-contracts.md#entry-ahead-wait), given this PR's number and its repository's owner and name.
   - Where the entry is non-null, call `github.sh merge-queue-mutation dequeuePullRequest [PR_NODE_ID]`.
   - Retain any observed arm or queue entry for this PR for the caller, including a queue entry without an auto-merge request. Keep a positive observation through the confirmation and any retry.
   - Then read `autoMergeRequest` and `mergeQueueEntry` again. Either one still set hands back without pushing.

2. **Restack the branch and validate the restacked head.** Resolve the managed worktree as `[WT_PATH]`:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/worktree/scripts/worktree path [ISSUE]
   ```

   - No issue worktree hands back.
   - Before rebasing anything, [check whether a build or fix round is live](../schemas/dev-round.md#immutability-and-the-live-round) and record the landing's starting head. Write `[WT_PATH]/tmp/restack-live-round-[ISSUE].json` with the harness file tool as `{"op": "record-push", "mode": "check-live-round", "worktree": "[WT_PATH]", "landing": true}`, then send it:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime op --item [ISSUE] --request [WT_PATH]/tmp/restack-live-round-[ISSUE].json
   ```

   - The request pushes nothing.
   - Exit 0 alone permits the restack. Every other exit hands back; exit 3 names the round in flight as the reply's `live_round`.
   - Never restack with `worktree create [ISSUE] --reuse`: it rebases outside this check and has no live-round refusal.

   The restack takes the rules reload after a rebase of [SKILL.md § The Cycle](../SKILL.md#the-cycle). Start the guarded restack:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/worktree/scripts/worktree create [ISSUE] --restack --report-disposition
   ```

   - At every new conflict pause for PR delivery where `[WT_PATH]/tmp/restack-conflict-[ISSUE]` does not stand, write `conflict` to it with the harness file tool. A standing file keeps its saved validated head, `conflict <head>`, through a later conflict. Keep the file through restack and publication retries. An abort may remove it only when the abort restores the branch to its head from before the first conflict. An unreadable file hands back before publication.
   - Follow [Paused restacks](../references/lane-launch.md#paused-restacks) at each conflict pause. Use this command to continue:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/worktree/scripts/worktree restack continue "[WT_PATH]" --report-disposition
   ```

   - Never force-push over an unresolved base.

   **Conflict resolution.** When the conflict file stands, bind `[RESTACK_BASE]` to the single `restack-base: <commit>` line on stderr of the successful guarded create or continue command. This includes a clean restack on a retry. A missing or ambiguous receipt hands back before validation. If the completion output was lost, run the guarded create again to obtain its receipt. Read `[RESTACK_HEAD]`:

   ```bash
   git -C [WT_PATH] rev-parse --verify 'HEAD^{commit}'
   ```

   Read the tree of `[RESTACK_HEAD]` as `[RESTACK_TREE]` with `git -C [WT_PATH] rev-parse --verify '[RESTACK_HEAD]^{tree}'`. A failed read hands back before publication.

   After a clean create, ask whether the pinned candidate can use a run that already passed. Write `[WT_PATH]/tmp/restack-conflict-check-[ISSUE].json` with the harness file tool as `{"op": "record-push", "mode": "check-conflict-restack", "worktree": "[WT_PATH]", "head": "[RESTACK_HEAD]", "base": "[RESTACK_BASE]"}`, then send it:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime op --item [ISSUE] --request [WT_PATH]/tmp/restack-conflict-check-[ISSUE].json
   ```

   - A nonzero exit or a reply with `result.validation.status=unproved` hands back with that reply.
   - With `status=reused`, keep the validation's `run_dir` as `[RUN_DIR]` and go to step 3. Reuse proves a clean merge of the validated tree onto the newer base matched the candidate tree.
   - With `status=exact`, keep the validation's `run_dir` as `[RUN_DIR]` and read its record below. Both `exact` and `reused` use the existing run.
   - With `status=owed`, or after continuing a conflict, the caller opens and admits one conflict validation run:

     1. From the controller checkout, read the item's `/worktree` and `/branch` with `orch-runtime state get --item [ISSUE]`. Read the checked-out branch with `git -C [WT_PATH] symbolic-ref --short HEAD`. If either item field is blank, bind them with `orch-runtime op --item [ISSUE] --request-json '{"op":"record-route","worktree":"[WT_PATH]","branch":"[BRANCH]"}'`, using the checked-out `[BRANCH]`. Require both item fields to match the checkout before proceeding.
     2. Write `{"op":"begin-round","kind":"dev"}` to `[WT_PATH]/tmp/restack-conflict-round-[ISSUE].json` with the harness file tool and send it:

        ```bash
        [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime op --item [ISSUE] --request [WT_PATH]/tmp/restack-conflict-round-[ISSUE].json
        ```

     3. On a successful begin reply, bind `[CONFLICT_ROUND_ID]` to `.result.report.round_id`. Write `{"op":"record-validation-admission","round_id":"[CONFLICT_ROUND_ID]"}` to the same request path and send it with the same command. Bind `[RUN_ID]` to `.result.report.run_id`. If admission fails, close the round as `fail` under **Wait and record** and hand back the refusal.
     4. Start the admitted conflict run using this command. The caller owns the start and its record.

        ```bash
        [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime validate entry --worktree [WT_PATH] --validate-mode ci --base [RESTACK_BASE] --restack --restack-conflict --run-id [RUN_ID]
        ```

   - A run that merge-group CI admits with a declared selector can narrow from the newest other head with a standing conflict pass in this worktree. The start records `restack-conflict-source=` only when it narrows from that pass. When no earlier pass stands, the start traces the candidate back through the guarded rewrite map until a hop does not link. The source is the head before the oldest linked rewrite. With no linked hop, the run keeps the whole-branch selection.
   - The narrowed run compares the resolved tree with the tree `git merge-tree --write-tree` writes for that source merged onto `[RESTACK_BASE]`, committed on `[RESTACK_BASE]`. The run records the comparison as `class-base`. The class and docs verdict stay the whole branch's against `[RESTACK_BASE]`.
   - The run keeps the whole-branch selection when neither source is available, when a read the narrowing makes fails, or when a path the trial merge conflicts on is not among the changed paths. A run that falls back to local validation keeps it too.
   - When the pinned base requires merge-group CI and its queue-only policy defers the selector, the entry runs no selector and records `verdict=pending` with `queue-deferred` set to the comparison commit. Otherwise a CI-admitted selector receives the chosen comparison as `DEV_VALIDATE_BASE` and that comparison's changed paths. When the narrowed trees match and no paths changed, it starts no worker checks. A narrowed worker pass that cites an earlier conflict pass requires that pass to still stand at publication.

   Without a selector, required merge-group CI takes the checks over the whole branch when it admits the pinned base. The entry records that base as `queue-deferred` and runs no local command.

   Required pull-request CI and changes outside required CI coverage use the ordinary branch check over the pinned base. With required pull-request CI and no selector, the entry runs no local command, writes `ci-event=pull_request` in the run's `start` file and reports CI pending. A declared selector uses the ordinary preview to decide whether its checks run. When CI does not cover the class, the selector runs if its preview selects all lanes. Otherwise the entry runs the range command where declared or the full check.

   Follow the common wait and record steps below. The merge queue checks the whole combined tree. If the entry cannot build or verify the merge-group context, it stops before launching the selector.

   After a qualifying exact worker pass under **Wait and record**, write `conflict [RESTACK_HEAD]` to `[WT_PATH]/tmp/restack-conflict-[ISSUE]` with the harness file tool. Leave the saved marker as it stands for a `queue-deferred` record, an unscoped pull-request CI pending record, or a scoped `class-uncovered` pass. Keep any saved head through clean retries and later conflicts. It supplies a clean retry's candidate pass, which the retry reuses only when the proof check answers `status=reused`. A `status=owed` answer, for example after the source's declared validation command changes, runs validation again.

   **Clean restack.** For PR delivery with no conflict file, try step 3 with `queue_only: true` before resolving the validation mode. On `selector-worker-unproved cause=queue-only-ineligible`, continue here. For ordinary clean validation, resolve `[BASE_BRANCH]` and read the mode a range run in the worktree records:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/resolve-base-branch [WT_PATH]
   ```

   The mode read with `--base` can execute the configured selector in preview and build repository tools before any validation run is recorded.

   When preparing a prescribed cold-cache acceptance run, skip the separate mode read with `--base` in the acceptance target.

   - If the declaration alone suffices, inspect the range command declaration directly or use an already-built matching runtime to run `--resolve-mode` without `--base`. That query reports `range` or `full` without resolving a base or running the selector. The `orch-runtime` wrapper can build a missing matching runtime before it handles the query.
   - Set up the approved caches and start measurement and accounting before any invocation that can build in the acceptance target. Include runtime bootstrap and tool builds in the single validation launch's measurement or handle them as the approved protocol specifies.

   For an ordinary clean restack, read the mode with the base.

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime validate entry --resolve-mode --worktree [WT_PATH] --base origin/[BASE_BRANCH]
   ```

   - A non-zero exit from `resolve-base-branch`, `--resolve-mode` or the `--record` read below hands back with that command's stderr and pushes nothing.

   **Queue-only target.** A standalone restack start refuses and records nothing under the `queue-only-unadmitted` condition in [validation.md § Validation entry](../../dev/references/validation.md#validation-entry). On that refusal, the restack validation is the round's admitted start. Open and admit a round as the conflict route's steps 1 to 3 do, binding `[CONFLICT_ROUND_ID]` and `[RUN_ID]`, then start it:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime validate entry --run-id [RUN_ID] --worktree [WT_PATH] --validate-mode ci --base origin/[BASE_BRANCH]
   ```

   - It previews the declared selector, records required CI as pending and runs no local check. Follow **Wait and record** below.
   - Add no `--restack`. Step 3's push refuses a `--restack` record as `selector-worker-unproved cause=unproved`.

   **`validate-mode=ci`.** A covered clean restack records required CI as pending and starts no local command. Step 4's exact-head CI wait proves the published head. Record the pending run through the validation entry:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime validate entry --worktree [WT_PATH] --validate-mode ci --base origin/[BASE_BRANCH] --restack
   ```

   **`validate-mode=full`, `range` or `docs`.** `full` means the project declares no `DEV_VALIDATE_RANGE_CMD`. All three first ask whether the restacked head can skip its range re-test:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime validate entry --restack-check --worktree [WT_PATH] --base origin/[BASE_BRANCH]
   ```

   Exit 0 prints `restack=skip condition=[CONDITION] ... head=[HEAD] paths=[PATHS]` and starts no run. Record the skip on the item, then go to step 3. `[CONDITION]` is the line's `condition=` value, `[VALIDATED_HEAD]` its `validated-head=` value and `[PATHS]` its `paths=` value:

   ```bash
   jq -n --arg head [HEAD] --arg condition [CONDITION] --arg validated [VALIDATED_HEAD] --arg paths [PATHS] '{head: $head, condition: $condition, validated_head: $validated, paths: (if $paths == "none" then [] else ($paths | split(",")) end)}' > tmp/restack-skip-[ISSUE].json
   .agents/skills/orch/scripts/orch-runtime op --item [ISSUE] --request-json '{"op":"record-pr-progress","step":"restack-skip","file":"tmp/restack-skip-[ISSUE].json"}'
   ```

   - A lane also rewrites its status file's validation line to name the skip, its condition and its paths ([dev-start.md § Validation status](dev-start.md#validation-status)).
   - A skip proves tree equivalence and no more. A later run at that tree that did not pass voids the skip's proof, with every other proof of the tree.
   - Handle step 3's `missing` reply before either caller resumes.

   Under `full`, any other exit of the check goes to step 3 with no run. Under `range` or `docs`, any other exit, whatever it prints, runs the range command over the restacked branch on its base. Never pass `--validate-mode docs`: this range start runs a docs-only branch's docs command and records `validate-mode=docs`:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime validate entry --worktree [WT_PATH] --validate-mode range --base origin/[BASE_BRANCH]
   ```

   **Wait and record.** A conflict start and a queue-only target's start carry their admitted `--run-id`. The other restack starts use the [work with no admission route](../../dev/SKILL.md#long-running-validation).

   - If the start printed `run-dir=`, bind its value as `[RUN_DIR]`. A `queue-only-unadmitted` refusal takes **Queue-only target** above. Any other terminal start refusal goes directly to the failure route below.
   - A start that exits 3 printed `state=running`. Follow it with `orch-runtime validate entry --wait --run-dir [RUN_DIR]` until it reports a terminal result. Poll as [dev SKILL.md § Long-Running Validation](../../dev/SKILL.md#long-running-validation) sets out for the harness.
   - A start refused as `run-live` ran nothing. Take that refusal's route in [validation.md § Run-live refusal](../../dev/references/validation.md#run-live-refusal), then repeat the same start with the same admission.
   - Once the run ends, or for an existing `status=exact` run, read its head and times:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime validate entry --record --run-dir [RUN_DIR]
   ```

   Choose `[OUTCOME]` and the next step before closing any round this invocation opened:

   - For a conflict record, require `head=[RESTACK_HEAD]` and `tree=[RESTACK_TREE]`. A conflict record with `validate-mode=range ci-fallback=selection-unread` sets `[OUTCOME]` to `fail` and hands back with the record and log path, even if it reports `verdict=pass`.
   - A qualifying record has `validate-mode=ci verdict=pending` or a local `verdict=pass`. A new run must also have a successful start or wait. Set `[OUTCOME]` to `pass` and go to step 3 after closing any round opened here. Required CI still owes its result where the record says `pending`.
   - A terminal refusal, failed record read, candidate mismatch, `FAILING`, `no-verdict` or `state=lost` sets `[OUTCOME]` to `fail`. Keep the PR unarmed. After closing any round opened here, restart step 2 on the new base for `read=restack-ci-base`. Hand back every other failure with its refusal or verdict and its log path where a run started.

   If this invocation opened `[CONFLICT_ROUND_ID]`, send `{"op":"reconcile-round","round_id":"[CONFLICT_ROUND_ID]"}` using the conflict round request path above. If a run is still running, wait for its terminal result and reconcile again. A reconciliation refusal or unreadable run hands back. Once all runs in that round have ended, send `{"op":"accept-result","round_id":"[CONFLICT_ROUND_ID]","outcome":"[OUTCOME]"}` using the same path and command. Require the round close to succeed before following the next step. The direct close uses the validation record without a dev receipt.

3. **Push through the guarded owner.** Run each request in this step from `[MAIN_REPO_ROOT]`, the publisher's checkout, with its runtime. Quote the substituted absolute executable and request paths when binding the shell commands. For a clean restack write `[WT_PATH]/tmp/restack-push-[ISSUE].json` with the harness file tool as `{"op": "record-push", "mode": "branch", "worktree": "[WT_PATH]"}`. Add `"queue_only": true` for step 2's first try. Omit it after ordinary validation. Send the request:

   ```bash
   (cd -- "[MAIN_REPO_ROOT]" &&
     [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime op --item [ISSUE] --request [WT_PATH]/tmp/restack-push-[ISSUE].json
   )
   ```

   When the conflict file stands, write `[WT_PATH]/tmp/restack-conflict-push-[ISSUE].json` with the harness file tool as `{"op": "record-push", "mode": "branch", "worktree": "[WT_PATH]", "args": ["--publish-candidate", "[RESTACK_HEAD]", "[RESTACK_BASE]"]}`, then send:

   ```bash
   (cd -- "[MAIN_REPO_ROOT]" &&
     [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime op --item [ISSUE] --request [WT_PATH]/tmp/restack-conflict-push-[ISSUE].json
   )
   ```

   - For a submit caller carrying `intermediate: true` from its first review push, add it to either restack request before sending. Under [publication.md § Final head proof](../references/publication.md#final-head-proof), an intermediate request can use an admitted deferral. A final queue-covered request needs the final selector pass, for both clean and conflict restacks.
   - The request reconciles the SHAs the item recorded before the restack and records the restack `validate` stage where a run applies.
   - On `selector-worker-unproved cause=missing-final-proof`, take the [Validation-only publication round](submit-pr.md#validation-only-publication-round) and resend that request. Apply this refusal before the conflict-specific validation route. On `cause=pr-armed-or-queued`, take the intermediate or recovery route in [publication.md § Final head proof](../references/publication.md#final-head-proof).
   - While the conflict file stands, an ordinary branch push or a candidate without conflict proof returns `restack-conflict-validation` before transport. Resume at step 2 with the PR unarmed. The candidate needs a passing worker run on its pinned base, equivalent proof from the saved validated head, or required CI pending for its exact head, tree and pinned base. Scoped pull-request and `class-uncovered` results require the controller-admitted `validate` stage for their run. The `class-uncovered` selector proves only its exact comparison. With `ci-fallback=selection-unread`, publication requires complete proof from the controller-admitted stage. A standalone merge-group selector record needs live merge-group admission. For pending CI, publication rechecks the trusted validation declaration and the committed tree's admission at the pinned base. A pull-request CI pending record requires the declaration still to omit a selector. A successful publication leaves the required CI result pending.
   - With no conflict file, the publisher checks the live required context, merge queue and fetched base policy for an eligible queue-only candidate before authorizing its exact head. The transport requires a clean merge with the fetched tip and keeps the lease.
   - If the transport reports `worktree-push-queue-candidate-base-moved`, the publisher rechecks live admission and proof against the new tip. An unchanged comparison can reuse its final pass. A changed comparison for a final send takes the `missing-final-proof` route on the new comparison. Hand back if the publisher still reports the base-moved refusal or reports `worktree-push-queue-candidate-base-unverified`.
   - On `selector-worker-unproved cause=publisher-is-candidate` ([settings.md](../references/settings.md#where-a-setting-is-set)), an ordinary lane binds `[MAIN_REPO_ROOT]` to the refusal's `publisher-root=` and resends the same request once from that directory, then applies these routes to its reply. If the refusal recurs, hand back with it. A micro caller takes its own [§ Escape](micro.md#escape).
   - A `queue_only: true` request that returns `selector-worker-unproved cause=queue-only-ineligible` sends nothing. Continue step 2 at **Clean restack** with ordinary validation.
   - On the selector-gated ordinary route ([settings.md](../references/settings.md#where-a-setting-is-set)), a branch request sends only the exact head the admitted worker's result or a complete proof authorizes over the base it lands on. The publisher reads that result from the item's record and sends the head as a candidate without rebasing. A deferral requires live CI admission even at its recorded comparison. When the strict checks refuse, route `selector-worker-unproved` before transport:
     - With `cause=base-behind`, the head does not contain the base's tip. A caller outside this workflow restacks through steps 1-3. Within it, return to step 2 with the PR unarmed.
     - With `cause=unproved`, a caller whose tier delegates dev rounds takes [Validation-only publication round](submit-pr.md#validation-only-publication-round) for the refusal's `head=` and `base=`, then sends the same request again. A micro caller takes its own [§ Escape](micro.md#escape) instead.
     - Any other cause, `cause=declaration-conflict` among them, hands back with the refusal.
   - A `worktree-push-base-conflict` or `worktree-push-candidate-base-conflict` refusal sends nothing. Keep any conflict file, leave the PR unarmed and return to step 2 to restack against the new base. A `worktree-push-candidate-conflict` refusal hands back with the changed checkout and keeps any conflict file.
   - A fresh branch or checkpoint push is a request to publish the current checkout. Bind the intended branch ref and the selected remote's effective push URLs for this workflow. On exit 0, read `result.attempt`. Require `outcome: confirmed` and require its `commit`, `ref` and `repositories` to match the head, branch ref and destination this step needs. After a push-time rebase use the reconciled checkout head for the match.
   - On exit 75, save `result.attempt.id` and hand back the result with its cause and `overseer` route. An explicit retry uses the request below. It reads the recorded destination again even after a prior confirmation. It returns the original attempt ID, its live outcome and the saved commit. It sends nothing.
   - Advance on a confirmed result that matches this workflow's publication. A confirmed older publication or exit 1 with `not-landed` settles the named attempt. A fresh request through the usual gates publishes the current checkout. On an unresolved result give the attempt ID to the owning repository's overseer through the item's [lane route](../references/skill-rules.md#lane-mail). If a post-send refusal reports `attempt-id`, retain it with the refusal and recover that attempt before deciding to send again.
   - A confirmed branch send or retry can also report `result.hold_evidence_unread`. Retain that advisory with the publication. The exact transport confirmation still governs this step.

   Before retry, bind `[EXPECTED_REF]` to the full publication branch ref this workflow needs. Use the workflow's branch or the named pull request's head branch. Write `[WT_PATH]/tmp/restack-push-retry-[ISSUE].json` with the harness file tool as `{"op":"record-push","mode":"retry","worktree":"[WT_PATH]","attempt_id":"[ATTEMPT_ID]","ref":"[EXPECTED_REF]"}`, then run:

   ```bash
   (cd -- "[MAIN_REPO_ROOT]" &&
     [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime op --item [ISSUE] --request [WT_PATH]/tmp/restack-push-retry-[ISSUE].json
   )
   ```

   If a retry stays unresolved, the overseer inspects `orch-runtime state get --item [ISSUE] /push_attempt` from the common checkout. A caller that had no item record uses the same state commands with `--state-dir [GIT_DIR]/kendex-push-recovery`, where `[GIT_DIR]` is the target worktree's absolute Git directory. Verify the publisher stopped and verify the exact destination, ref and observed outcome through the trusted publication route. If the outcome remains uncertain, keep the attempt held. After independent verification, the overseer can clear the hold with `orch-runtime state set --item [ISSUE] /push_attempt null`. First pause the lane's publication work and check that the latest record still names the held ID. A held base send follows the manual route in [base-publication.md](base-publication.md#held-publication).

   Save the matched confirmation reply as `[PUSH_REPLY]` and bind the published commit:

   ```bash
   jq -er '.result.attempt | select(.outcome == "confirmed") | .commit | strings' "[PUSH_REPLY]"
   ```

   A matched confirmation with `result.validation.required_ci=pending`, a `result.validation.head` equal to the published commit and a nonempty `result.validation.run_dir` names the admitted run for that send. Under [Final head proof](../references/publication.md#final-head-proof), the run can carry a completed local pass while hosted CI stays pending. For a clean restack with this confirmation, return `[PUSH_REPLY]` and any PR number and base branch from step 1 to submit, or go to step 4 for merge.

   A matching retry can recover the bound validation receipt for this item and commit. For conflict resolution, require the confirmation's commit to equal `[RESTACK_HEAD]` and use `result.stage` for the conflict run from step 2. With an exact conflict pass or pending required CI, if `result.stage` does not name `[RUN_DIR]`, use the `record-restack-validation` request below to import that run. Require its reply to name the run. Remove the conflict file and return to the caller. For merge, take step 4.

   With reuse, the push records the original worker run and the candidate's skip together. If the reply does not name `[RUN_DIR]` as its stage, recover the same attempt with the retry request and match its confirmation as above. When that confirmation omits the stage, verify the recorded skip and stage:

   ```bash
   REUSE_SKIPS="$(.agents/skills/orch/scripts/orch-runtime state get --item [ISSUE] /restack_skips)" || exit 1
   REUSE_STAGES="$(.agents/skills/orch/scripts/orch-runtime state get --item [ISSUE] /stages)" || exit 1
   jq -e --arg head [RESTACK_HEAD] --arg base [RESTACK_BASE] --arg run "[RUN_DIR]" --argjson skips "$REUSE_SKIPS" '
     ($skips.result.value | map(select(.head == $head)) | last) as $skip
     | $skip.conflict == {base: $base, run_dir: $run}
       and any(.result.value[];
         .kind == "validate" and .outcome == "pass" and .end != null
         and .run_dir == $run and .proof.head == $skip.validated_head)
   ' <<<"$REUSE_STAGES" || exit 1
   ```

   A reply that names the run or a successful recovery read takes the Restack proof block with `[PREPARED_HEAD]` set to `[RESTACK_HEAD]` and `[RESTACK_BASE]` as `[PREPARED_BASE]`. An unrecorded or unread stage hands back. Remove the conflict file after the proof block admits the result.

   For a clean restack, a `ci` record needs no comparison to a local run. For a `range` or `docs` run, compare the published commit with the run record's `head=`. After a skip, compare it with the skip line's `head=`.

   A different head means the push rebased the branch again onto a moved base, and pushed a head no run validated:

   - Run step 2's mode read and skip check again on that head, and record a new skip for it.
   - Where range or docs mode does not skip, run its range command and record read.
   - The proof read below uses the resulting head.
   - Route a result that did not pass as step 2 does.
   - After a pass, bind `[RUN_DIR]` to this second run and record its stage through the same owner. Write `[WT_PATH]/tmp/restack-stage-[ISSUE].json` with the harness file tool as `{"op": "record-push", "mode": "record-restack-validation", "worktree": "[WT_PATH]", "run_dir": "[RUN_DIR]"}`, then send it:

   ```bash
   (cd -- "[MAIN_REPO_ROOT]" &&
     [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime op --item [ISSUE] --request [WT_PATH]/tmp/restack-stage-[ISSUE].json
   )
   ```

   - This request publishes nothing. Its stage write is advisory: it exits 0 whether the reply's `stage` names the run folder or reads `unrecorded`.
   - A pass or a skip takes the proof read below with no second push.
   - The worktree skill's `--no-rebase` push flag cannot hold the head still here: git refuses the rewritten branch as a non-fast-forward push.

   **Restack proof.** Before either caller resumes, bind `[WORKTREE_PATH]` to `[WT_PATH]`, `[STATE_KEY]` to `[ISSUE]` and `[PREPARED_HEAD]` to the pushed head. Keep step 2's `[BASE_BRANCH]`.

   - The block reads the pushed head's recorded skip.
   - Where one stands, the block asks the runtime whether the item's proof rows prove the pushed head.
   - The block starts no validation and prints the reader's reply:

   ```bash
   if ! RESTACK_SKIPS="$(.agents/skills/orch/scripts/orch-runtime state get --item [STATE_KEY] /restack_skips)"; then
     exit 1
   fi
   if ! RESTACK_PROOF_HEAD="$(jq -r --arg head [PREPARED_HEAD] '[(.result.value // [])[] | select(.head == $head)] | last | .validated_head // empty' <<<"$RESTACK_SKIPS")"; then
     exit 1
   fi
   if [[ -n "$RESTACK_PROOF_HEAD" ]]; then
     PREPARED_TREE="$(git -C [WORKTREE_PATH] rev-parse "[PREPARED_HEAD]^{tree}")"
     PREPARED_BASE="$(git -C [WORKTREE_PATH] merge-base [PREPARED_HEAD] origin/[BASE_BRANCH])"
     PROOF_STATUS=0
     RESTACK_PROOF="$(.agents/skills/orch/scripts/orch-runtime read-proof --item [STATE_KEY] --need restack --tree "$PREPARED_TREE" --head [PREPARED_HEAD] --base "$PREPARED_BASE")" || PROOF_STATUS=$?
     printf '%s\n' "$RESTACK_PROOF"
     [[ "$PROOF_STATUS" -eq 0 ]] || exit "$PROOF_STATUS"
     [[ "$(jq -r '.result.proof' <<<"$RESTACK_PROOF")" != missing ]] || exit 1
   fi
   ```

   For conflict reuse, use the pinned `[RESTACK_BASE]` in place of the block's merge-base read. A reused scoped CI run leaves required CI pending on `[PREPARED_HEAD]`.

   Where the item's dev round closed `pass-excused`, add `--exception-file [WORKTREE_PATH]/tmp/round-exception-[STATE_KEY].json` to the `read-proof` line: [dev-start.md § The exception file](dev-start.md#the-exception-file).

   When the block prints `missing` with `lacks.mode` `range`, keep the PR unarmed and validate the pushed head. Pass `[PREPARED_BASE]`, the commit the proof read took as `--base`, as `--base` here.

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime validate entry --worktree [WT_PATH] --validate-mode range --base [PREPARED_BASE] --reproduce
   ```

   - Follow step 2's wait and record reads for this run.
   - A result other than `validate=pass`, or a record for a head other than `[PREPARED_HEAD]`, hands back with the run's verdict, head and log path.
   - Bind `[RUN_DIR]` to the fresh run and import it with the `record-restack-validation` request above.
   - If the reply's `stage` names that run folder, repeat `read-proof` with the same head, tree, base and any exception file. Resume only on `complete`.
   - An import refusal, an unrecorded stage or a failed proof recheck hands back with its reply and keeps the PR unarmed.

   When the block prints `missing` with `lacks.mode` `ci`, keep the PR unarmed and run the CI request on the pushed head, with the same `--base`:

   ```bash
   [MAIN_REPO_ROOT]/.agents/skills/orch/scripts/orch-runtime validate entry --worktree [WT_PATH] --validate-mode ci --base [PREPARED_BASE] --restack
   ```

   - Where required CI takes the head, the entry records CI pending and runs nothing. Otherwise it runs the project's local validation route: the range command where declared, else the full battery, and a docs-only branch's docs command.
   - A `queue-only-unadmitted` refusal takes step 2's **Queue-only target** route with `--base [PREPARED_BASE]`.
   - Follow step 2's wait and record reads, and route the result as step 2 does. A record for a head other than `[PREPARED_HEAD]` hands back with the run's verdict, head and log path.
   - Import the run and repeat `read-proof` as the range route above does. Resume on `complete`, or on `pending` after a `validate-mode=ci` record.

   When the block prints `missing` with `lacks.mode` `full`, hand back with the reply and keep the PR unarmed.

   Then, for the block's result:

   - Any other nonzero exit hands back with the printed reply and keeps the PR unarmed. This holds on submit-pr's steps 1-3 route too, before its create or update can arm the queue.
   - Keep the reader's reply, its `proof` word and the rows it names with the merge decision.
   - A `pending` reply stays pending until the exact-head CI wait or the queue proves it.

4. **Return to the merge.** The head changed. Re-confirm the gate mode, then return to merge-pr.md § 5 step 1. That step reads the new exact head, repeats its proof read, waits for CI and takes the merge route again.

## Unarm at a stop

A PR that [submit-pr.md](submit-pr.md) § 2 step 5 armed at creation stays armed until something unarms it. Every run that ends without a merged PR takes this section first:

- submit-pr.md § 2 step 5, on a refused re-arm;
- a `MERGE_READY = false` stop at submit-pr.md § 6.1;
- every merge-pr.md hand-back.

The caller supplies `[STATE_KEY]` and `[STOP_DIR]`, the folder its own stop route renders into.

Run step 1 above on the PR. It reads the live arm and queue membership and unarms in its order.

- A PR it finds neither armed nor queued needs nothing.
- A hand-back means its last read still found the PR armed or queued: run step 1 once more.
- A second hand-back replaces the caller's stop with one saying the PR is still armed, and the run ends there:

```bash
.agents/skills/orch/scripts/orch-runtime state post-pr-stop record --item [STATE_KEY] --name disarm-unconfirmed --gate merge --remaining "PR #[PR_NUMBER] is still armed or queued: the lane could not disarm it, and GitHub can merge it with no lane watching" --comment-file [STOP_DIR]/post-pr-stop-[STATE_KEY].md
```

```bash
env -u GH_REPO -u GITHUB_REPOSITORY .agents/skills/github/scripts/github.sh post-comment [PR_NUMBER] --body-file [STOP_DIR]/post-pr-stop-[STATE_KEY].md
```

In a lane, also tell the overseer. Write a notice naming the PR and the stop to `[STOP_DIR]/disarm-unconfirmed-[STATE_KEY].md` with the harness file-write tool, then send it:

```bash
.agents/skills/mailbox/scripts/lane-mail notice --item [STATE_KEY] --file [STOP_DIR]/disarm-unconfirmed-[STATE_KEY].md
```
