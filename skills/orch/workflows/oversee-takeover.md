# Overseer takeover

Run this at succession, at takeover and after compaction.

- Load `mailbox` before the first command.
- Keep the orch `SKILL.md` rules and the installed project instructions in force.
- Read only the sections each step names, and print no state file.
- Every read below is bounded; read a record by item only when a step needs it.
- A takeover never submits a fresh `start-controller`: that is a fleet's first start ([watch-delivery.md § Reader directory](../references/watch-delivery.md#reader-directory)).

## 1. Read the mailbox and handoff

### Base sync on resume

On receipt of the takeover brief, run this step once from your base checkout before acting on the mailbox, handoff or watch. After compaction alone, resume the interrupted step.

- Run `orch-runtime state inspect --fleet --start-controller-pane [PANE] --server [PID] --socket [SOCKET]` with your own tmux identity. Read `result.start` and `result.controller`. An initial null start takes you to the mailbox reads.
- For a closed matching start, require `start.publication_proved: true`. If that proof is missing, report the hold with the start's outcome and reconciliation marker. Apply this check on each reread.
- While `start.open` is true, a nonempty `controller.pending_resume` matching `start.session_id` identifies a resume. For an open resume, repeat the filtered inspection within `AGENT_RUNTIME_TMUX_VERIFY_SECS` until the same start id confirms. A missing or different id leaves the proof unread. After confirmation, require `start.session_id` to match `controller.session_id` and the brief to arrive in that native conversation with user turns from before this launch. A fresh start can also carry a session id. Go to the mailbox reads on a fresh start or a succession.
- Before syncing a resume, require `start.publication_proved: true` and `start.retired: true`.
- Read `agent-runtime controller status --record [OVERSEE_STATE]` with your own `--server`, `--socket` and `--pane`. Use `result.path` from the inspection as `[OVERSEE_STATE]`. Require `result.open_intents` to be present as an empty array. If `result.live` is true, require `result.binding` to be `bound` to your pane.
- If either read fails, any required proof is missing, a controller intent is open, or another controller reads live, report the hold and its cause under [Owner delivery](../references/communication-modes.md#owner-delivery) and skip the sync.
- Otherwise run the bounded `sync-base [DIR]` command in [oversee.md § Controller start and adoption](oversee.md#controller-start-and-adoption) step 5 with `[DIR]` set to your own base checkout. Report a refusal or timeout and its cause under [Owner delivery](../references/communication-modes.md#owner-delivery), then continue the takeover.

### Mailbox and handoff reads

The overseer mailbox carries owner and delegate notes, and data notices a program writes there, which the watch reports as `data-note` and which give no instruction ([oversee-events.md § `data-note`](../references/oversee-events.md#data-note)).

- A note arrives through `.agents/skills/mailbox/scripts/lane-mail send --item overseer --directive --file [PATH]`, run from any project checkout.
- The [watch](oversee.md#4-watch-and-advance) reports each note at least once as `owner-note`.
- Peer overseers write the same mailbox; the watch reports their notes as `peer-note` ([peer-mail.md](../references/peer-mail.md)).
- Under single passes, the lane-mail hooks hand notes over instead, as `lane-mail-check: unread=` at turn end and after tool calls ([peer-mail.md § Who reads a note](../references/peer-mail.md#who-reads-a-note)).
- Reply with `lane-mail notice --item overseer --to owner --ref [NOTE_ID] --file [PATH]`.
- Apply orch's [Presentation](../references/communication-modes.md#presentation), [Owner delivery](../references/communication-modes.md#owner-delivery) and [Thread delivery](../references/communication-modes.md#thread-delivery) to the reply.
- Ask the owner a question under [communication-modes.md § Owner asks](../references/communication-modes.md#owner-asks), never in a question dialog.
- Read the linked communication and peer-mail sections when a note, reply or ask needs them.

1. Read the mailbox before the handoff, after the base sync step on resume.
   - `.agents/skills/mailbox/scripts/lane-mail inbox --item overseer` prints every note no reader has taken, and moves the mailbox's cursor past them.
   - Act on each note but a data notice, or record it in the fleet log.
   - The watch reads through the same cursor, so it does not report those notes again. The exception is a note the watch read earlier and has not acknowledged; a repeated note id is one already seen.
   - `lane-mail pending --item overseer` lists what is still owed (`lane-mail --help`).
2. Read the standing instructions.
   - Run `orch-runtime state standing expire --fleet`. It lifts elapsed dated rows and returns the remaining ids and ends as `result.standing`. Reread those fields with `orch-runtime state get --fleet --view standing-ends` when needed.
   - Read the remaining instructions by id with `orch-runtime state get --fleet --standing-id [ID]` and follow them until their ends. Lift an instruction whose end is proved under [communication-modes.md § Recording](../references/communication-modes.md#recording).
   - Then read the recent decisions: `orch-runtime state log takeover --fleet` answers the fleet log's bounded tail as `result.rows`.
3. Read the opening hold-check paragraph of [communication-modes.md § Handoff](../references/communication-modes.md#handoff).
   - Then read the handoff the brief names (default `tmp/handoffs/OVERSEER-HANDOFF.md`), its State and Workarounds, before the first decision.
   - Read that section's snapshot and writer rules before replacing the handoff.
4. Convert, once and before the first decision, a handoff that holds anything beyond that section's snapshot shape, such as a released orch's prose. **Skip if** the handoff is absent or holds that shape alone, as a rebuilt Stop or succession writes it. A dead or walled recovery reads the existing handoff at step 3 and takes this step by the same test. Otherwise:
   1. Move each live temporary instruction into `standing[]` as [§ Recording](../references/communication-modes.md#recording) adds a row, with its source as `id` and its end event as `end`, unless `standing[]` already holds that `id`.
   2. Lift each `standing[]` row whose end is proved, as that section lifts one.
   3. Move each other live obligation to its home in [§ Handoff](../references/communication-modes.md#handoff)'s list of what stays out, or confirm the home holds it. Keep each live hold in State with its ask or blocker id, and each open owner ask id.
   4. Write the snapshot once with `orch-runtime handoff --fleet --body [BODY]`, under that section's writer rules.
5. Read the open lane asks from the mailboxes, never from the handoff alone.
   - `.agents/skills/orch/scripts/orch-runtime handoff --fleet --asks` answers every ask a running lane's mailbox holds open, with its id and lane.
   - Answer each before reporting that no lane waits on the root.
6. Read the running lane records with `orch-runtime state get --fleet --view running-lanes`.
   - Read the controller record with `orch-runtime state get --fleet /controller`, and the account listing with `.agents/skills/orch/scripts/orch-runtime lane roster`.
   - Read the whole `fleet_log` or `lanes[]` only for a named unresolved question.
   - Load only the reference section the current event needs.
7. Fill the launch queue from the tracker, before [§ 2](#2-claim-and-follow-the-watch) reports the watch ready.
   - First handle every watch-log line past the handoff's cursor under [§ 3](#3-handle-delivered-events), `owner-note` and `peer-note` lines included.
   - The log is `oversee-watch.log` in `[OVERSEE_STATE_DIR]` ([§ Fleet state address](#fleet-state-address)). Read it from the next unhandled line the handoff's Watch line names, `[NEXT_LINE]`, through its current end, `[LAST_LINE]`, the count the first command below prints.
   - At a fleet's first start, `[NEXT_LINE]` is 1, whatever a standing handoff names ([watch-delivery.md § Reader directory](../references/watch-delivery.md#reader-directory)).
   - No line waits when `[LAST_LINE]` is below `[NEXT_LINE]`, or with no log beside the fleet state, as before a registered session's first watch start: skip the `sed` read. A failed read holds every launch: report its cause under [Owner delivery](../references/communication-modes.md#owner-delivery).

   ```bash
   wc -l < [OVERSEE_STATE_DIR]/oversee-watch.log
   sed -n '[NEXT_LINE],[LAST_LINE]p' [OVERSEE_STATE_DIR]/oversee-watch.log
   ```

   - [§ 2](#watch-reader)'s follow starts at the line after `[LAST_LINE]`.
   - Read the current queue with `orch-runtime state get --fleet /launch_queue`.
   - Run [oversee.md § 2](oversee.md#2-select-work) selection against the tracker live, through every page. Read the items whose latest carrying lane is running, preparing or parked with `orch-runtime state get --fleet --view launch-holders`. The view includes joined items.
   - Read the handoff's queue list as an index only. Once the selection completes, an item the list names that the selection does not keep leaves the queue, and an item the selection keeps that the list lacks joins it.
   - Leave queue launch refusals out of the [handoff](../references/communication-modes.md#handoff), including any from the preceding session. Use the fresh heartbeat verdict for each queued item.
   - A selection that stops leaves the queue as it is.
   - Write the result as [oversee-events.md § Keep the report's inputs current](../references/oversee-events.md#keep-the-reports-inputs-current) does. Then launch under [oversee.md § 3](oversee.md#3-launch) where the cap has room.
   - On the tmux surface, the runtime judges the full request under the launch lock. Before a harness-managed launch, the overseer checks current holders under [lane-launch.md § Shared files](../references/lane-launch.md#shared-files).
   - On each [heartbeat](../references/oversee-events.md#heartbeat), follow its live selection and dispatch procedure for ready rows and items whose repository needs resolving.
8. Read the overseer's readiness with `.agents/skills/orch/scripts/orch-runtime ready --duty overseer`.
   - Report each missing key for an opted-in Linear projection. Keep recording owner asks in the mailbox while the projection is unavailable.

- With no handoff, start from the tracker.
- With no item, handoff, note or pending owner ask, send the [§ Opening question](../references/communication-modes.md#opening-question).
- With an ask, wait for its resolution through [the watch](#2-claim-and-follow-the-watch).
- The handoff stays on the overseer's host; the default path is ignored through `/tmp/`.
- Before reading or writing a custom repository path, check that Git tracks no entry there and ignores the path. Otherwise stop and report it.
- [Stop](oversee.md#5-stop) rewrites the file.

## 2. Claim and follow the watch

### Fleet state address

The fleet's record is the oversee state ([workflow-state.md § Oversee state](../schemas/workflow-state.md#oversee-state)), at one address for the whole session.

- `[OVERSEE_STATE]` is the `result.path` of the command below, run from the overseer's checkout.
- [The watch](oversee.md#4-watch-and-advance) takes it as `--file`.
- `[OVERSEE_STATE_DIR]` is its directory.
- A command run outside the overseer's checkout names it with `orch-runtime --state-dir`, so that command reads and records the same fleet.
- [lane-directive.md § Launch gate](../references/lane-directive.md#launch-gate) states which repositories' checkouts a launch admits.

```bash
.agents/skills/orch/scripts/orch-runtime state path --fleet
```

### Watch reader

1. Read [watch-delivery.md](../references/watch-delivery.md) § The watch, § Reader directory, § Claim and the section and row for this harness.
2. Read the claim through `orch-runtime watch status --fleet`.
3. With a live claim, follow the log from the line after the last one [§ 1](#mailbox-and-handoff-reads) step 7 read.
4. With no live claim, in a session the fleet state records as its overseer, start the watch from this session with the command of [oversee.md § 4](oversee.md#4-watch-and-advance).
   - Do this before following the log or reporting the watch ready.
   - Follow the log from step 3's line once `watch status` reads the claim `live`.
5. On a refusal, report it to the owner and do not report the watch ready.
   - `watch-running` names a claim another session holds; the runner's own keyed line names its cause.
   - A failed claim read takes watch-delivery.md § Claim's rule.

## 3. Handle delivered events

1. On delivery, read [oversee-reads.md](../references/oversee-reads.md) § Bounded lane reads, and [oversee.md § 4](oversee.md#4-watch-and-advance)'s Judgement at every event, only where the event needs them. Then read [oversee-events.md § Judgement rules](../references/oversee-events.md#judgement-rules) and the current [event kind](../references/oversee-events.md#event-kinds) alone.
2. Before selecting or launching work, read [oversee.md §§ 1-3](oversee.md#1-resolve-the-launch-surface) and the [lane-launch.md](../references/lane-launch.md) sections its § 3 names. Before stopping or preparing a succession, read [oversee.md § 5](oversee.md#5-stop). Read only the route the action needs.
3. After handling the event, keep following the watch under § 2.
