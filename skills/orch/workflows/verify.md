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

1. Keep the box lines the invoking watch event or heartbeat supplied, including boxes the reconciliation leaves out. The watch has already ticked each box it read met, and commented on each it read failed or inconclusive.
2. From either source, take each `due` or `overdue` box and each `waiting` box that can be exercised under § 2 through the evidence steps. Read its item and comments live. Read each box once in this pass.
3. Complete items with no open box under **Completion** below.
4. Report invalid boxes with their diagnostics.

A `verifying-merge-unread` item is one the reconciliation's search found no merge for. Where such an item has no usable watch box lines:

For an approved mirror, read the delivery from its attributed proof through
[start.md § Approved Triage checklist](start.md#approved-triage-checklist).
Use that delivery's merge time and revision. If no exact delivery is recorded,
run the approved merge settlement in [merge-pr.md § 5](merge-pr.md#5-execute-the-merge)
for the original PR. Use its recorded approval and merge time to corroborate
a legacy PR, and leave an ambiguous or unread original delivery unresolved.

For other items:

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
- For an approved mirror with an overdue open box, settle any evidence already recorded before the deadline or follow § 2's approved mirror rule. That rule also governs a reading lane that has yet to return.
- A merged item never returns to In Progress, also after a failed check: never select that state with `linear.sh issues update`.
- Read the evidence `Where:` names or follow **Reading lanes** when it names that reader. If evidence is missing, apply § 2. Never run `Where:` text as a command line.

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
5. Read the result and its artifact on the original item. Close any still-open reading lane through `close-owned-resources` using its reading key and `ended.source` set to the result comment URL, even if the box has since closed. For an open approved box, read when the passing result was first recorded and compare that time to the box's deadline. If the time is unreadable, keep the box open. If the result was recorded after the deadline, keep its evidence and use § 2's reserved ask for this exact approval, delivery, box and deadline. Apply **Completion** only after the ruling authorizes the proof. An on-time result and a proved ordinary box take **Completion** directly. A failed check follows this section's acceptance rules. An inconclusive result follows § 2 at the deadline. Keep a pending reading open even after its deadline passes.

### Completion

- Post and cite the evidence through [oversee-events.md § Verification](../references/oversee-events.md#verification) steps 1 and 2. Use that reference’s container and parent steps for their closes.
- For an approved mirror, read [start.md § Approved Triage checklist](start.md#approved-triage-checklist). Use the original attributed delivery's merge time and exact delivery record, including a direct delivery. If it is unread, reconcile the original through [merge-pr.md § 5](merge-pr.md#5-execute-the-merge) before completing. Pass `--approved-triage-file [APPROVAL_FILE] --approved-delivery [DELIVERY_JSON]` on every completion or retirement. Read an unconfirmed proof comment through `linear.sh comments bulk-list [ITEM] --format=safe` with its bound author and preserve the synced description.
- For an ordinary merged Linear item, read `[MERGED_AT]` from the linked delivery with `env -u GH_REPO -u GITHUB_REPOSITORY gh pr view [MERGED_PR_URL] --json mergedAt --jq .mergedAt`. A missing time holds completion.
- Complete a proved box with `.agents/skills/linear/scripts/linear.sh issues complete [ITEM] --post-merge-at [MERGED_AT] --done-when-met [N] --evidence-file [EVIDENCE_FILE]` and the approved flags where required. On `boxes=0`, omit both numbered evidence flags once every checked box carries its proof. Keep the recorded delivery time and approval flags.
- For a recorded failed check on a Linear item, keep the box open until its repair item is filed. Once filed, write `[N]: [REPAIR_ID] [REASON]` to the evidence file and use `--done-when-failed [N]` in place of `--done-when-met [N]`. Cite the recorded failure in the reason.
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

**Approved mirror.** Go directly to § 3 for a reserved owner ask. Include the
approval's UUID, digest, ask and answer IDs, the selected box number, its
recorded delivery and the expired deadline. Keep the box open until an
explicit owner reply to that ask. Record the reply with the same binding
before using a new date or evidence source. At the owner's date or event,
make the authorized reading using the unchanged numbered criterion and cite
the ruling in its evidence. A waiver uses the bound answer as its authority
and takes the approved completion command. Preserve the synced description
and do not take the rewrite steps below.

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
     1. Record the event as a blocker and write no date: `.agents/skills/linear/scripts/linear.sh issues block [ITEM] --by [EVENT_ITEM]`.
     2. Assign the event's item to the person who waits on it.

     While that blocker is open, the box reads `blocked`, never overdue.

- A later missing-sample deadline on the same box takes the same decision route, without another automatic rewrite.
- A deadline moves only through the one rewrite or a decision.
- A proved failed check follows § 1's acceptance rule.

## 3. Ask for a person's reading

- Select the reader through [communication-modes.md § Owner-only verification](../references/communication-modes.md#owner-only-verification). With no overseer, this pass takes an accessible tool reading and a delegate reading follows the delegate notice route.
- For an owner-only reading or § 2's ask on a GitHub item, `[OWNER/REPO]#[N]`, use the [GitHub owner ask form in oversee-events.md § Verification](../references/oversee-events.md#github-owner-asks).
- Read `lane-mail pending --item overseer --to owner`. For an approved missed deadline, reuse only a reserved ask for the exact approval, delivery, box and expired deadline. If the box has an ordinary reading ask, use the mailbox replacement route or send the reserved ask for the deadline under [communication-modes.md § Owner asks](../references/communication-modes.md#owner-asks). Only an explicit owner answer to the reserved ask resolves it.
- For other readings, reuse a pending ask for the same box or record one under the same owner-ask rule. Name the box, check, source and evidence required.
- On a later pass without an overseer, run `lane-mail owner-answers --item overseer` to import Linear answers. Read the answer bound to the ask ID in `lane-mail events --item overseer`. Leave the box open if the evidence is still owed.
- Apply § 2's approved mirror rule to its bound deadline answer. Keep the ask open while its reading or waiver is still owed.
- Apply § 2 step 3 to other choices. For a reading, record its evidence on the item and complete a passing check under § 1. Close the owner ask once its outcome is recorded.

## 4. Record the pass

- Report the evidence comments, completed items, remaining boxes and blocked reads in the scheduler's run log or the overseer's report.
- Leave waiting and blocked boxes open.
- Name each open verification ask by mailbox ID.
