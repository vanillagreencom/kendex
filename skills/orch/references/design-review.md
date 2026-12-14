# Design review

Read at a `lane-long` event, at each `heartbeat`, when a launched lane admits its first own-regression blocker, before a recurring fix delegation, before the overseer files a fix item, and before an overseer answer changes a running item's Requirements or Done-when. The overseer directs the work. The lane builds the item's Done-when on the approved design.

## The lane-long counts

The [`lane-long`](oversee-events.md#lane-long) line and the `lane status` reply ([lane-reach.md § Lane states](lane-reach.md#lane-states)) carry the same counts and `review_round_coverage`.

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

- Apply the same trigger and widened read as for `lane-long`. Below a known trigger, widen incomplete coverage before checking for a prior ruling.
- Skip a new brief only when the latest `design-review` or `long-reason` ruling has the same `finding_rounds` and `repeated` values as this read, widened where needed. A legacy `rounds` or `rounds_before` field is not a finding tally.
- Where neither the counts nor the widened read shows a trigger, record nothing.

**No known trigger, and review coverage is not `complete`, a count is `unread`, or the read refused.**

- Widen to the lane's workflow state and pull request timeline by the [`lane-long` handler](oversee-events.md#lane-long), including `patched_causes` for the repeated-class trigger.
- For the finding trigger, take the union of original review round IDs from positive saved `stages[].review_completion` counts and verified review records in `finding_occurrences.records` (use `source.round_id`). Count each original round once, even if several findings or both sources name it. An unread round without retained findings, a record without an original round ID, and a timeline entry that only shows a review occurred add nothing.
- Keep the larger of that distinct-round count and any known positive tally. Start the review if the widened evidence reaches either trigger. For example, two known finding rounds plus retained findings from one other original round reach three; an occurrence from either of the two known rounds adds nothing.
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
   - Append one fleet-log `ruling` under [oversee-events.md § Judgement rules](oversee-events.md#judgement-rules). Its text starts `design-review finding_rounds=[FINDING_ROUNDS] repeated=[REPEATED]` and names the brief, the pause reason, the second opinion, the overseer's decision and any separated item.
   - A `long-reason` ruling uses the same fields after its `long-reason` prefix. Use the tallies the decision read, including widened evidence. Write an unread count as `unread`, not zero.
