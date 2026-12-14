# Design review

Read at a `lane-long` event, at each `heartbeat`, when a launched lane admits its first own-regression blocker, before a recurring fix delegation, before the overseer files a fix item, and before an overseer answer changes a running item's Requirements or Done-when. The overseer directs the work. The lane builds the item's Done-when on the approved design.

## The lane-long counts

The [`lane-long`](oversee-events.md#lane-long) line and the `lane status` reply ([lane-reach.md § Lane states](lane-reach.md#lane-states)) carry the same counts, each a string of digits or `unread`.

A round with findings followed by two explicit empty rereads shows `review_rounds_with_findings=1` and `review_rounds_without_findings=2`. It does not start a design review unless the repeated-class trigger holds.

## Inputs and actions

**The first blocker a launched lane admits under [review-cycle.md § A fix round's own regression](review-cycle.md#a-fix-rounds-own-regression).** Use this route when the launch brief names the lane's status file and mailbox under [§ Lane Output](skill-rules.md#lane-output) or identifies the cloud session channel under [§ Lane mail](skill-rules.md#lane-mail). A primary session without a lane launch brief continues under the correction rule, including when its review lifecycle is `managed`.

1. Report the blocker and the reviewed HEAD to the overseer. A mailbox lane sends a `lane-mail ask` for the Pause directive and runs `lane-mail wait` on the returned ask ID. A cloud session lane uses [§ Lane mail](skill-rules.md#lane-mail)'s blocker route, reporting on the item branch before a pull request exists and under `## Lane status` in its body afterward.
2. The overseer starts [§ Patch-chain actions](#patch-chain-actions) at admission, including below the cap. The Pause directive answers the blocker ask. A cloud session lane ends its turn and resumes on the directive.
3. Receive the approved brief before minting, pruning, stamping or delegating the correction round.

**Before a proposed fix delegation.** Input: a matched class's `observed_count >= 2` in the reply of `orch-runtime state findings query`.

- Read this route after disposition and the previous round's closure, and before `begin-round`, a prune or a delegation time.
- Carry the same query reply, with its prior coverage and exact sources, in the lane's ask or status, the design ruling and the next delegation.
- Reuse a ruling that covers those sources; a later source is new evidence.
- A failed record or query, or coverage that reads unknown, takes the widened read below and stays unknown.
- A count starts no pause, fix, validation retry or cap extension.

**Before an overseer answer narrows, widens or replaces a running item's Requirements or Done-when.**

1. Write a short table. Name each input class and each owner the changed requirement reaches, with each outcome on main, on the branch and under the proposed change.
2. Check the proposed answer against the table.
3. Post the table on the item before sending the answer.

**A `lane-long` line with `repeated_class_rounds >= 1` or `review_rounds_with_findings >= 3`.**

- Start the read and the brief in this pass.
- A count alone starts no pause.

**`heartbeat`.** Input: for each `running` lane, `.agents/skills/orch/scripts/orch-runtime lane status --item [ITEM]`.

- Skip an item whose latest `design-review` or `long-reason` ruling records the counts this read shows.
- Apply the `lane-long` entry above to readable [counts](#the-lane-long-counts). Apply the next entry to an `unread` count or a refused read.
- A `long-reason` ruling from this read names the counts as `rounds=[review_rounds_with_findings] repeated=[repeated_class_rounds]`.
- Where neither the counts nor the widened read shows a trigger, record nothing.

**A count is `unread`, or the read refused.**

- Widen the read to the lane's `patched_causes`, with the command in [finding-disposition.md § Recurrence](../../reviewer/references/finding-disposition.md#recurrence), and to its pull request timeline under [oversee-events.md § Event kinds](oversee-events.md#event-kinds).
- Start the review if that read shows the trigger facts. Count only distinct rounds with accepted findings. An unread round or a timeline entry that shows only a review occurred does not count. A known positive tally of at least three starts the read even if quiet rounds remain unread.
- A read that shows nothing takes the cause-naming step of the `lane-long` handler.
- No missing record blocks or adds a wait.
- A parked lane's stopped disk keeps that handler's rule.

**A repeated class whose cause lies outside the item's goal and can land apart.**

- File it once to its owner, with the item linked, and take it out of the lane's fix set.
- Work the goal needs continues in the lane.
- At a round cap the overseer rules on this split; the cap never ends work the goal needs. The ruling names each separated item.

**Before filing a fix item.**

1. Select recent activity: fleet-log `ruling` rows whose text starts `filed `, and item `cycle` rows whose `at` falls in the last 24 hours.
2. For each selected item, read its `filed ` ruling from the fleet log, whatever its age, the archives under [workflow-state.md § Recording policy](../schemas/workflow-state.md#recording-policy) and [§ Prune](../schemas/workflow-state.md#prune) included.
3. Match the selected item to the filed item the ruling's text names. [File one item alone](oversee-events.md#file-one-item-alone) writes the filed item's Location files and defect-class rule into that ruling.
4. A prior filing or merged fix concerns the same mechanism when its ruling names a Location file in common and the same rule every site breaks. `cycle` rows supply timing only.
5. Run this review on that mechanism instead of filing a second patch item.
6. File the approved outcome and requirements through that route's `description` and `recommendation` fields.
7. Post the complete brief through the Record step below, and carry it in the lane directive before implementation.

**The read shows a stopped review of a plan or design document, as [oversee-events.md § End spirals](oversee-events.md#end-spirals) defines it.** Take that rule in place of the `long-reason` and patch-chain entries below.

**The read shows a legitimate cause: a large migration, a long validation or a real multi-round review.**

- End the review with one `ruling` whose text starts `long-reason` and names the cause.
- The lane continues.
- Age or a round count alone never proves a patch chain.

**The read shows a patch chain.** The overseer decides to pause and records its reason, then applies § Patch-chain actions in order.

**Neither holds.**

- Name the cause under the `lane-long` handler and record one `ruling` whose text starts `long-reason`.
- Keep that handler's cause list and its Fix the source route.

## Patch-chain actions

1. **Brief.** Write one page in five parts: the item's Done-when; the defect class and its cause, as the rule every site breaks; the options, including cutting surface the Done-when does not require; the chosen design and what it deletes; what stays out of scope. Keep it in tracker or `tmp/` content.
2. **Pause.**
   - A local overseer may first run one one-shot `reviewer-arch` review through [oversee-events.md § Judgement rules](oversee-events.md#judgement-rules).
   - Send one directive carrying the completed brief and either that verdict or the Second opinion instruction below.
   - The directive tells every paused lane to finish the current round, start no further fix round, complete any requested Second opinion, then return the supplied or produced verdict for approval.
   - Use [oversee-lanes.md § Talking to a lane](oversee-lanes.md#talking-to-a-lane) to deliver the Pause directive. For a mailbox lane with a blocker ask from § Inputs and actions, send the Pause directive as `lane-mail send --re` with that ask ID. Use `lane-mail send --directive` for other mailbox pauses. Use `orch-runtime send` for a session lane.
   - A mailbox lane puts that verdict in its single approval `lane-mail ask`, then runs `lane-mail wait` for the matching answer.
   - A cloud session lane reports the verdict and pause reason through [skill-rules.md § Lane mail](skill-rules.md#lane-mail)'s blocker route and ends its turn.
   - With no current lane, take the filing entry above and carry the complete brief in its lane's directive before implementation.
3. **Second opinion.**
   - A lane whose directive carries the review instruction runs one one-shot `reviewer-arch` review, in its own lane per [SKILL.md § The Cycle](../SKILL.md#the-cycle) "Item work stays in lanes".
   - The overseer revises the brief once for the review's blockers.
   - A failed or empty review yields `second-opinion=unread`, and the overseer goes on without another review.
4. **Approve and resume.**
   - Answer a mailbox lane's approval ask with the approved brief through `lane-mail send --re`.
   - Send a cloud session lane the approved brief as its next directive.
   - The next round builds that design.
5. **Record.**
   - Post the brief as a tracker comment on the item.
   - Append one fleet-log `ruling` under [oversee-events.md § Judgement rules](oversee-events.md#judgement-rules). Its text starts `design-review rounds_before=[review_rounds_with_findings] repeated=[repeated_class_rounds]` and names the brief, the pause reason, the second opinion, the overseer's decision and any separated item.
   - Write an `unread` count as `unread`.
