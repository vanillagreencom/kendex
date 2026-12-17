# Verify

Run one verification pass over the items in Verifying, from the consumer's base checkout. A scheduler can start an agent session for `/orch verify` with no overseer or lane running. The package supplies no scheduler.

## 1. Read open checks

```bash
.agents/skills/orch/scripts/orch-runtime reconcile-items
```

Read the JSON reply.

- Pass `--inventory PATH` to reuse the current pass's complete team inventory through the linear package.
- A successful reply exits 0 and carries `result.findings`, `result.lines` and `result.counts`; findings are data.
- A refused reply exits 1: report its diagnostic.
- A usage error exits 2.

Then:

1. Keep the box lines the invoking watch event or heartbeat supplied, including boxes the reconciliation leaves out. Except for `checklist=comment` rows, the watch has already ticked each box it read met, and commented on each it read failed or inconclusive.
2. From either source, take each `due` or `overdue` box and each `waiting` box that can be exercised under § 2 through the evidence steps. Read its item and comments live. Read each box once in this pass. For `checklist=comment`, read the live triage contract and its amendments. Read evidence from `Where:` or through **Reading lanes** and post the result once on the item in the [verification comment](../references/oversee-events.md#verification-comment) form. Leave the checklist and item open for the authorized editor. Skip numbered completion, retirement, waiver, and description or deadline edits. Hand a requested event hold to the fleet editor under § 2. For `boxes=0 checklist=comment`, leave the item open and skip step 3 for it.
3. Complete items with no open box under **Completion** below.
4. Report invalid boxes with their diagnostics.

A `verifying-merge-unread` item is one the reconciliation's search found no merge for. Where such an item has no usable watch box lines:

1. Find its linked merged pull requests in their own repositories, with the linked-PR read of [oversee-events.md § Verification](../references/oversee-events.md#verification).
2. Run the reconciliation again with one `--merged` per pull request:

```bash
.agents/skills/orch/scripts/orch-runtime reconcile-items --merged [ITEM]=[OWNER/REPO]#[N]
```

The verb reads each named pull request's merge from GitHub and judges the item's boxes from the latest one.

- Take their due, overdue and eligible waiting boxes through the same evidence and completion steps.
- Keep blocked boxes open.
- Where the item has no linked merged pull request, or the reply refuses a named read, report the item, its open boxes and the failed read.
- Do not repeat the watch's repository search.

For every item:

- For acceptance and failed checks, apply [SKILL.md § The Cycle](../SKILL.md#the-cycle), The overseer reads results. It governs a scheduled session's reading too.
- A merged item never returns to In Progress, also after a failed check: never select that state with `linear.sh issues update`.
- Use `Where:` to find the evidence or, when it names a reading lane, follow **Reading lanes**. Apply § 2 when evidence is missing. Never execute the `Where:` text as a command.

### Reading lanes

When an open post-merge box is `due`, `overdue` or a `waiting` box eligible under § 2 and its live `Where:` starts with `reading lane at `, use this route. A container outcome or an outside-authored GitHub item reported as `verifying-unjudged` stays on its existing route.

On `idle-after-return` or a recovery event for an existing reading lane, take steps 2 and 5 even if the box has closed or its `Where:` has changed. Start a worker only for an open box that meets the conditions above.

1. Use `verify-[ITEM]-box-[N]` as the lane key for a Linear item. For GitHub use `verify-gh-[REPO_HASH]-[ISSUE_NUMBER]-box-[N]`, where `REPO_HASH` is `git hash-object --stdin` over the lowercase `OWNER/REPO` with no trailing newline. Use the live checklist's box number and keep its slot through rewrites. The original item's development lane has its own key and record.
2. The overseer owns the start where one is running. Otherwise, the scheduled pass owns it. The launch owner handles one pass at a time. Before sending a launch or handling an event for a reading lane, read the original item's live comments and `orch-runtime state inspect --fleet` for the same key, including `result.open_intents` and `result.state.lanes` at every status. Initialize an absent fleet record through [oversee.md § Controller start and adoption](oversee.md#controller-start-and-adoption) step 1. An unread source leaves the launch blocked.
   - A reading lane's result for this box holds the start even after fleet pruning. This includes a comment that identifies an earlier reading lane for the same box. Take its result through step 5.
   - A matching launch intent or lane record also holds the start. Reconcile an open launch with its original request. Retry under the same key only after resolving a refusal or failed effect and proving the worker never started. An unresolved start stays pending.
   - Where the live comments show no result, keep the worker pending until you confirm it started and then ended or became unusable. An idle screen alone leaves it pending. The watch can continue the same reachable worker once after a provider error or output limit, using its original box and brief. After a confirmed end or loss of use, post an unread result in step 4's form with the cause and take it through step 5.
3. Choose a local terminal or provider-backed terminal placement and its account under [lane-launch.md § Lane directive](../references/lane-launch.md#lane-directive). Exclude `claude-cloud`. A standalone hosted pass uses the terminal launch in [handoff.md § 2](handoff.md#2-launch). Before launching, confirm the chosen worker can reach the authorized evidence at the named revision and post to the original item from that placement, including under any confinement. Report a blocked launch with the cause if no compatible placement or evidence route is confirmed. Leave the box open without recording a reading result.
4. Send one `launch-lane` request with the reading lane key as `item` and as the local worktree key where required. For a GitHub item set `repo` to the original item's `OWNER/REPO`. Omit `tracker`. Set `read_only: true` where [the read-only launch contract](../references/lane-directive.md#a-read-only-launch) admits it. Put the original tracker item, box number, `Post-merge:`, `Where:` and `Why after merge:` text, merge revision and deadline in `brief_file`. Copy the check fields as plain text, preserving their values and dropping Markdown code delimiters so evidence paths make no write claims. The brief tells the lane to perform that reading only, use scratch for its output, and leave code, commits, pull requests, and the item's state and checklist to their owners. Tell the lane to post the artifact or its durable link on the original item in the [verification comment](../references/oversee-events.md#verification-comment) form, with `Reading lane: [LANE_KEY]` under `### Box [N]`. If the reading cannot be made, post an unread result with the cause in that form. Use the existing verification comment route for a GitHub item. Report a launch as started only when its effect confirms the worker started.
   - If the lane can make the event under § 2, include the authorized action and target in its brief. Before launch, confirm the worker can perform that action as well as read and report the result. Instruct it to make the event only if the evidence is missing.
5. Read the result and its artifact on the original item. Close any still-open reading lane through `close-owned-resources` using its reading key and `ended.source` set to the result comment URL, even if the box has since closed. For a comment-backed box, stop with its reading posted and the checklist open under § 1. For other open boxes, apply **Completion** to a proved box. A failed check follows this section's acceptance rules. An inconclusive result follows § 2 at the deadline. Keep a pending reading open even after its deadline passes.

**Completion.**

- For a mirror take-over, use [start.md § Approved Triage checklist](start.md#approved-triage-checklist) for each reading and completion, including a failure or waiver. Its numbered criteria stand through verification. A change to the approved reading or deadline requires a new owner ruling. Preserve the synced description.
- Complete a proved box, a merged item and a container through the steps of [oversee-events.md § Verification](../references/oversee-events.md#verification): the evidence comment and file, `linear.sh issues complete` with the merge's `--post-merge-at`, `orch-runtime container-close` for a container, and the parent's close.
- For a recorded failed check on a Linear item, keep the box open until its repair item is filed. Once filed, write `[N]: [REPAIR_ID] [REASON]` to the evidence file and run `.agents/skills/linear/scripts/linear.sh issues complete [ITEM] --post-merge-at [MERGED_AT] --done-when-failed [N] --evidence-file [FILE]`. Cite the recorded failure in the reason.
- A GitHub item, `[OWNER/REPO]#[N]`, takes that section's GitHub form in their place.
- Run them from the base checkout, outside any confined lane. In a confined lane `container-close` writes nothing; the overseer's route owns the close.

## 2. Resolve missing evidence

A GitHub item's writes below take the form [oversee-events.md § Verification](../references/oversee-events.md#verification) gives them.

When an open post-merge box lacks evidence and the authorized reader can produce a sample by hand, make the event in this pass. A launch, a delivery or a made-up input can supply the sample if it exercises the stated pass condition at the required revision and conditions.

- Confirm the merge and any required release, deployment or period of live use. Leave a blocked box open. Take a `waiting` box early only when its trigger marks when the sample was expected and the sample can be made now.
- Before making the event, confirm the box is still open and check its comments and the reader's route for an existing pass, failure or pending reading. Apply the recorded verdict or follow the pending reading on its existing route.
- Use the reader named by `Where:`. When the overseer or scheduled pass can perform the authorized action, make the event and read its result at once. Use § 1's reading lane route for a lane. For Jarvis, use § 3's existing delegate notice and ask Jarvis to make the event and read its result in the same reading. Owner-only actions keep § 3's route.
- Record the action, revision, conditions and result in the existing verification comment. Apply § 1's completion or failed-check route to the result. Keep an unread or pending reading open and use the deadline steps below when they apply.

When a box's deadline arrives with no evidence and no proved defect:

- Read the item's comments for an earlier rewrite of this box.
- A recorded fail is a [verification comment](../references/oversee-events.md#verification-comment) whose `### Box [N]` for this box reads `- **Result**: fail`.
- Keep the item Verifying throughout.
- A missing sample creates no fix item.

1. **First deadline: rewrite the box once.**

   - First read the item's comments for a recorded fail. A box with one takes § 1's acceptance rule, citing that comment's evidence, and is not rewritten.
   - Point `Where:` at readable evidence, or set `Trigger:` to the expected sample's UTC time and `Deadline:` within 72 hours of it.
   - Keep the pass condition.
   - Save the current full description under `tmp/`, and write it back with no state option:

   ```bash
   .agents/skills/linear/scripts/linear.sh issues update [ITEM] --description-file [FILE]
   ```

   Comment `acceptance unverified: <cause>; check rewritten`, naming the box and its old and new check fields.

2. **Rewritten box past its deadline: decide.** First judge whether the missing evidence matters.

   - Where no owner-reserved outcome turns on it, this session decides: record the decision on the item as a ruling with its reason, and act on it under step 3.
   - Where an owner-reserved outcome turns on it, send one owner ask on the item.
     - Name each option with its practical consequence and give a recommendation.
     - Offer: drop the check, keep waiting with a date, or keep waiting for an event the person names.
     - For a GitHub item, `[OWNER/REPO]#[N]`, use the [GitHub owner ask form in oversee-events.md § Verification](../references/oversee-events.md#github-owner-asks). For a Linear item, use § 3.

3. **Act on the decision**, and record the decision and the changed fields on the item:

   - **Drop.** Retire the box.
     1. Read the item's comments for a recorded fail. A box with one takes § 1's acceptance rule, citing that comment's evidence, and is not waived.
     2. Write `[N]: [AUTHORITY]: [REASON]` to an evidence file; the authority is the owner's answer or this session's recorded ruling.
     3. Run `.agents/skills/linear/scripts/linear.sh issues complete [ITEM] --post-merge-at [MERGED_AT] --done-when-waived [N] --evidence-file [FILE]`, reading `[MERGED_AT]` as the completion steps read it.

     The box keeps its text as `- Waived: …` with a `Reason:` line and is never ticked. The item reaches Done once every other box is met or retired.

   - **Keep waiting, with a date.** Set `Trigger:` to the date in UTC and `Deadline:` within 72 hours of it.
   - **Keep waiting, for an event.**

     For GitHub, use the dated trigger from [oversee-events.md § Verification](../references/oversee-events.md#verification). For Linear:

     1. Resolve the open numbered box in the checklist the watch reads. Check for an approval through [start.md § Approved Triage checklist](start.md#approved-triage-checklist) first. With no approval, read the contract and its amendments for `checklist=comment` under § 1. Otherwise read the live description.
     2. If the check needs the event item's own post-merge result, the exact `[EVENT_ITEM]` identifier must appear in that box's check text. Keep the box's position, trigger and deadline. An exact identifier already present needs no edit.
        - For an approved mirror, obtain a new owner ruling if the box needs an edit. Read back the effective approved checklist through the same approval route.
        - For `checklist=comment`, the fleet editor identifies the existing contract or amendment comment that supplied this numbered box. Read `project-management/workflows/audit-issues.md` § 7.5 for Triage actor readback. To add the identifier, use the bound author credential and `linear.sh comments update [COMMENT_ID] --body-file [FILE]` on that comment in place. Keep its ID, author, heading and decision marker. Read back the exact comment, body and actor with `linear.sh comments bulk-list [ITEM] --format=safe` as § 7.5 directs.
        - For a plain Linear item that needs an edit, save the full description and use the description-file update from **First deadline**. Read back the live description. Preserve synced descriptions.
     3. Confirm the selected open box and its source with a fresh `reconcile-items` read under § 1, supplying the merged pull request binding when needed. Where the check needs the event item's own post-merge result, confirm the exact identifier in the resolved box's check text from the source readback. Finish these reads before recording or reusing a relation.
     4. Record the event as a blocker with `.agents/skills/linear/scripts/linear.sh issues block [ITEM] --by [EVENT_ITEM]` if that relation is absent.
        - `[EVENT_ITEM]` is a work item, never an owner-ask issue. `linear.sh` refuses an owner-ask issue with `refused=owner-ask`.
        - Where another home presented the owner's task as an owner ask, `[EVENT_ITEM]` is the waiting work item that already holds that task.
     5. Assign the event's item to the person who waits on it. Read the dependent item again and confirm the exact `[EVENT_ITEM]` relation in `blocked_by` before reporting the hold.

     Leave the decision pending and the hold unconfirmed when the source, required actor, box or relation cannot be confirmed. On resume, read the same box and relation before retrying an unconfirmed write.

     Before the event item merges, its open relation holds the box. In Verifying, it holds only boxes that name its issue identifier. Done and Canceled blockers release the box to its trigger and deadline.

- A later missing-sample deadline on the same box takes the same decision route, without another automatic rewrite.
- A deadline moves only through the one rewrite or a decision.
- A proved failed check follows § 1's acceptance rule.

## 3. Ask for a person's reading

- Select the reader through [communication-modes.md § Owner-only verification](../references/communication-modes.md#owner-only-verification). With no overseer, this pass takes an accessible tool reading and a delegate reading follows the delegate notice route.
- For an owner-only reading or § 2's ask on a GitHub item, `[OWNER/REPO]#[N]`, use the [GitHub owner ask form in oversee-events.md § Verification](../references/oversee-events.md#github-owner-asks).
- Read `lane-mail pending --item overseer --to owner` for an ask covering the same box. If none exists, record one under [communication-modes.md § Owner asks](../references/communication-modes.md#owner-asks). Name the box, the check, where to run it and the evidence you need.
- On a later pass without an overseer, run `lane-mail owner-answers --item overseer` to import Linear answers. Read the answer bound to the ask ID in `lane-mail events --item overseer`. Leave the box open if the evidence is still owed.
- Apply § 2 step 3 to a choice. For a reading, record its evidence on the item and complete a passing check under § 1. Close the owner ask once its outcome is known.

## 4. Record the pass

- Report the evidence comments, completed items, remaining boxes and blocked reads in the scheduler's run log or the overseer's report.
- Leave waiting and blocked boxes open.
- Name each open verification ask by mailbox ID.
