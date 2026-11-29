# Control-host events

Read when starting, recovering or extending the event producer in the [session workflow](../workflows/session.md#control-host-events).

The [producer](../scripts/lib/watch.py) declares the event encoding, every header and its fields, the pass cursor and the batch state.

## Input log

`watch-loop` appends each changed local and declared-host pass to `events.log` under `JARVIS_LOG_DIR`, and keeps its progress in `batch.json` beside it.

- Give each Jarvis home that runs at the same time its own log directory.

An `EVENT` line opens a block, and the next `EVENT` or `cursor:` line closes it. A consumer check appends complete blocks under an exclusive advisory lock on the event log's inode:

- Open the log for append, or seek to its current end after taking the lock. Never write at a position cached before the lock.
- Write each append in full before releasing the lock.
- When no next event closes the last block, end the append with `cursor: {"side":"consumer","roots":{}}`.
- Encode the text as the producer encodes mail text.

A consumer check sends no mailbox batch and changes no batch state.

```text
EVENT mail repo=NAME file=to-lane destination=KEY root=FULL_PATH
ID KIND re RE
TEXT
EVENT mail repo=NAME file=to-overseer destination=KEY root=FULL_PATH
ID KIND to=owner ref= options= recommend= deadline=
TEXT
cursor: {"side":"consumer","roots":{}}
```

- Leave pass cursor bookkeeping and root positions to the producer.
- Preserve the event log's positions and inode. Avoid truncating, replacing or rotating it outside the producer.

## Delivery

The loop reads its own home's relay through the sibling Slack command `listen --status --root HOME`.

- It emits `EVENT relay-down` on an unhealthy reading and `EVENT relay-up` when a later reading is `ok`.
- A failed or unreadable status emits `EVENT relay-unavailable`, which never shows recovery.
- The mailbox signal can reach a running session while Slack is down.

The loop polls `jarvis-session report-due`, which runs `orch-runtime report due` with the controller's session start as its floor, and appends each distinct `EVENT report-due` to the event log.

- Minute cadence, quiet hours, time zone and paths come from orch's [report settings](../../orch/references/settings.md#reports).
- The Jarvis reader supplies no fleet state, so `ORCH_REPORT_EVERY_ISSUES` has no effect.
- A failed report send stays due until an owner notice receipt names the report attachment.
- Neither the producer nor the handoff stores a due time.

The loop adds `EVENT owner-unread` for an owner message that stays unread in the home inbox; the Slack relay pages the owner from it.

The loop adds `EVENT owner-unanswered` for a delivered owner message that no reply, later reply in its thread, closed ask or progress record covers.

- With a positive `JARVIS_VOICE_REMIND_SECS`, it repeats that event for an open voice request each period until a final reply; a progress notice is not one.
- The loop judges coverage from the default handoff and its archive.
- The event reminds the session; it never means the message is unread.

Every 30 seconds the loop reads the home's own controller for a wall: `jarvis-env.sh wall HOME` names the bound controller and its rows file.

- For a Claude Code or Pi controller, `orch-runtime watch wall --file PATH` reads agent-runtime's session verdict of the rows its hooks write for the controller's pane.
- A Codex or Copilot controller writes no failure row. The loop finds that session's own record with `agent-runtime session-file`, under the recorded account as the harness's home, and reads it with `watch wall --harness`.
- Where that record reads verdict `live` with no stop, the last turn ended on no failure or a new one runs. Only there the loop captures the controller's pane and reads it with `agent-runtime judge`. A decided verdict, such as `wedged` for a full context, is never read from the pane. An idle pane whose `turn` names a stop, such as Codex's capacity refusal, reads as a provider stop. An idle pane with no `turn` is a turn that returned. A pane capture or judge that fails reports `root-unreachable` once, as an unreadable verdict does.
- The verdict names the stop's kind: a usage wall, an auth wall, a provider stop or an exited harness. agent-runtime's stop table (`stop::Kind`) owns that list and names the kind of each harness's failure. The usage verdict carries the window and reset read from the failure row.
- It reads the live controller from the fleet record, including a session that has written no context stamp.
- A `wedged` verdict queues one owner notice for that controller's session and pane. The notice names the full context window as the cause. The queue keeps the notice across a controller change or a failed send, and wall recovery can proceed while it waits.
- Orch's watch treats its own wedged overseer controller as exited. It requests succession when enabled and a successor is available. Jarvis's automatic restart would resume the same full session, so the watch sends a notice and leaves the controller in place.
- For an authentication wall, it runs `jarvis-session succeed --home HOME --account-walled` once per episode. The owner notice follows the attempt and carries its outcome. If the loop ends with the predecessor, the next loop sends the owed notice once a controller is bound.
- For a usage wall, it sends the owner a notice as soon as it reads that stop, outside quiet hours. The notice names the session, account, usage window and reset time where the row supplies them.
- On each check of the same usage stop it looks for another account to take over. From the reset onward, if no successor is available, it checks the current account for room and tries to resume in the same pane. If the resume receipt is uncertain, subsequent checks look for the matching turn before they report a resume. The outcome follows in the original notice's thread while that thread is available.
- A wall ends when the controller reads unwalled or a different controller takes over. A new usage stop in the same pane starts its own episode.
- For a provider stop, the loop runs `jarvis-session succeed --home HOME --provider-stop SESSION PANE` on each check that reads the stop, by the [provider-stop route](session-command.md#session-command). A successful recovery resumes or moves the session. The watch sends no owner notice for that success.
- The loop passes back, as `--since` and `--last`, the episode the last answer named. The episode belongs to one controller, and a stop of another kind ends it before its own recovery starts.
- Any other reading ends the episode: a hook row that names no stop, a decided verdict that names none, or a Codex or Copilot record that reads none under an idle pane that draws none. While that pane is not idle, the episode stands.
- A provider-stop answer that reads neither running nor handing-over, or a resume whose answer carries `provider_walk`, reports `root-unreachable` once per refusal key in one controller's episode. The next check asks again.
- A `resumed`, `unconfirmed` or `moved` answer with no `provider_walk` clears that report. The end of the episode or a reading of another controller also clears it. A `busy` answer keeps the report.
- When that read binds no live controller, the loop reads `jarvis-session status --home HOME --mark-unread`. A recorded controller that reads `stopped` with reason `ended` has exited: its harness process is gone and no Stop asked for it. A recorded controller whose record holds the failure a Start stored, `failed` with `launch-failed` or `blocked` with `sign-in-required`, is down in the same way.
- For an exited controller, or one whose last Start failed, the loop starts it again once per exit or stored failure, by the [exited-controller route](session-command.md#session-command). It sends the owner one notice once the route settles. The notice names the harness, the account, the time the exit was read, the stored failure's reason and detail, and the outcome: the account the controller runs on again, or each refusal key.
- While that restart is in flight, or after it failed, the loop starts nothing more and sends nothing more for that exit. A restart that runs holds the exit for 300 seconds after it reads running. An exit or a stored Start failure read inside that window ends the exit as failed, whether or not the success notice was sent: the owner gets one notice of that outcome, and no further restart. A failed restart ends the exit once a controller runs again. A later exit is another one.
- The exit holds only the controller its restart started, by the identity the status read gives it. An asked Stop, or a reading of another controller, ends the exit once its notice is sent: that controller's own exit is another one.
- An unreadable verdict of the bound controller's rows, the runtime's refusal of that read included, reports `root-unreachable` once and starts nothing. So does a missing agent-runtime or mailbox package.
- A status read that answers `unread`, such as the runtime's refusal with the wrapper's `setup-required` before its setup has run, reports `root-unreachable` once with the runtime's line and starts nothing. When the wall read's own status read is refused, that check makes no exit status read, so the refusal reports once. Presence reads that refusal as no live session and reports nothing.
- A recorded Start failure before the first controller launched, such as `sign-in-required`, names no recorded harness. It is a status read that worked: the loop reports nothing for it and starts nothing.
- An unsent notice reports `root-unreachable` once and is retried each check. A retry the mailbox refuses as a repeat of the same text counts as sent: the owner holds it.
- Inside the owner's quiet hours, `ORCH_REPORT_QUIET_HOURS` in `ORCH_OWNER_TIME_ZONE`, the loop holds each wall, wedge and exit notice. `orch-runtime report quiet --at` judges the hours at the check's time.
- Recovery does not wait for the hours: the succession or restart starts in the same check, and a held notice counts as sent for its episode, so a later wall or exit starts its own recovery.
- A usage wall's outcome read while its notice is held joins that notice.
- The first check after the hours sends the held notices in order. Each names the time its stop was read.
- An unreadable quiet answer reports `root-unreachable` once, and the notice stays held until a check reads the hours over.

A host change takes effect after a stop and restart.

A single consumer block over the batch's 60 KiB cap reports `event-too-large`; split that check's output into complete smaller blocks.

The loop prints one batch pointer without its body; the [session workflow](../workflows/session.md#control-host-events) reads the body.

`vm-watch.sh` discovers registered projects on each machine through `kendex project list --json`.

- For hosted repository discovery and the account used on the control host, see [Control host setup](agent-reach.md#control-host-setup).
- It skips an entry whose `worktree` is set, and one whose `state` is neither `ok` nor `git-unclassified`.
- A root that lists but cannot be reached reports its failure once, and the other roots continue.
- A folder git cannot classify, `state` `git-unclassified`, such as a linked worktree whose main checkout was moved or deleted, is such a root for the mail pass.
  - The mail pass reports `root-unreachable` once for it, with `root=` the folder and `cause=` the state then kendex's Git error.
  - The presence pass renews no hold for it. Its result lists the folder as `unclassified`, never as a failed renewal, so no `presence-renew-failed` event names it. Once the hold it renewed before ages past `SLACK_JARVIS_SESSION_MAX_AGE`, the Slack relay posts that folder's notices, and `slack post --mention` keeps its mention, while Jarvis runs. The machine's other roots keep their holds. A folder whose `SLACK_JARVIS_SESSION_FILE` names the same file as another root's stays held while that root renews the file.
- A missing host executable reports `kendex-missing` with `fix=install-kendex-on-host-PATH`. No other listing failure does.

## Restart and destination identity

- Keep `events.log` and `batch.json` across restarts, including after an interruption or storage failure. Restart with this producer and leave recovery data untouched.
- Do not downgrade to an older producer after reclamation starts.
- Keep `JARVIS_CONTROL_HOST` at its original alias through the first upgrade: the producer binds old `host` state to that alias as `ssh:ALIAS`.
  - With no configured control alias, old host state stays dormant, and added aliases do not inherit it.
  - Restore the original control alias before binding that dormant state.
- After binding, a changed alias is another destination and never borrows the former alias's cursor.
- A removed destination stops after restart and keeps its progress for re-adding the same alias.
- Keep one stable SSH alias per physical destination. Never retarget it to another mailbox as a restart. The package proves no physical machine identity behind SSH configuration.

## Adoption from an earlier reader

Run `watch-loop --home HOME --initial-pass PASS_FILE` once to start fresh continuing state from a complete, reconciled public `vm-watch.sh` pass.

- Repeat `--initial-pass PASS_FILE` for each destination to adopt.
- The command saves state and exits before it acquires mail, sends a batch or schedules work.
- Then launch the ordinary `watch-loop --home HOME`.
- Keep initialization flags out of `ORCH_WAKE_START` and restart commands.

1. Keep the same absolute Jarvis home, log directory, destination declarations and stable SSH aliases through the switch.
   - Confirm that the log directory holds neither `batch.json` nor `events.log`, not even an empty one.
   - If either exists, restart in the ordinary way.
   - Never remove state to meet this precondition.
2. Finish the earlier reader's final drain.
   - Hand its results and outstanding delivery obligations to the continuing session.
   - Stop the earlier reader through its process owner.
   - Confirm it stopped.
   - Do not edit its private offsets.
   - Adoption imports no pending send or reminder ledger; finish those obligations, or keep their explicit consumer handoff.
3. Capture a successful, complete public pass for each destination to adopt.
   - Locally, run `.agents/skills/jarvis/scripts/vm-watch.sh --home HOME --side local > PASS_FILE`.
   - Before capturing each remote pass, run `.agents/skills/jarvis/scripts/vm-watch.sh --home HOME --print-peer-asks > PEER_ASKS_FILE` on Jarvis main. Continue only if it succeeds. The file contains only a JSON array of peer ask IDs.
   - Run the same current package's public pass on the declared remote machine through the authorized machine access route. Use `--side ssh:ALIAS --home REMOTE_HOME --peer-asks-stdin` and supply `PEER_ASKS_FILE` to the command's standard input. Use the destination's actual absolute home for `REMOTE_HOME`. The remote pass refuses missing or invalid ask IDs before it writes a cursor.
   - On the control host, run it as `JARVIS_CONTROL_USER` when that is set.
   - A remote loop's transported reader does not show that the matching package is installed there.
   - Without the matching public pass, stop adoption or keep ordinary from-beginning acquisition. This procedure installs nothing.
4. Reconcile every event in the captured outputs against the earlier reader's final results, by mail identity.
   - Hand every unhandled result to the session before adoption.
   - A pass begins with kept history, so its output can include mail already handled.
   - Resolve a failed root read; a failed root is not an empty successful root.
   - Then capture the pass again.
5. From the Jarvis home, run the native `lane-mail inbox --item overseer` for the final home inbox handoff.
   - A local home pass records positions but prints no ordinary home to-lane mail as `EVENT mail`, so the pass alone does not prove the session received those rows.
6. Initialize once with those unchanged pass files.
   - On a refusal, keep the files.
   - Fix the prerequisite the refusal names.
   - Never edit a footer.
   - Never force a reset.
   - After success, start the packaged loop under the [session workflow](../workflows/session.md#control-host-events).
   - Record the consumer's adoption and the private reader's retirement on the consumer's tracker.

Unsupplied destinations and newly discovered roots start from the beginning, and can replay kept history. On a satellite, initialization admits only `local`.

- The operator binds each unsigned pass to its actual destination, stable alias and home; the footer authenticates none of them.
- Capturing a public pass marks nothing. The loop saves a root's `to-overseer.seen` count for the relay, through `events --mark-read --count`, only once the Jarvis session drains the batch that carried the passes that read it. That mark proves no human handling and deletes no envelope.
- Kept mail stays readable through `lane-mail events --item overseer --box BOX --after 0` without `--mark-read`, under the mailbox's ordinary retention.

## Satellite

A satellite is a home whose `JARVIS_MAIN_HOST` is set.

- Install the standing watch loop under [README: Use from another computer](../README.md#use-from-another-computer). Preview the unit with `watch-loop install --home HOME --print`.
- Save the main-host binding before installing. The unit reads the saved binding at startup. It keeps the installer's exported `KENDEX_ENV_FILE`, `XDG_STATE_HOME` and `JARVIS_LOG_DIR` paths. Reinstall from the same environment you use for forwarding if those paths change.
- Read the service with `systemctl --user --property=ActiveState,SubState,Result show -- jarvis-watch.service` and its log with `journalctl --user -u jarvis-watch.service`.
- Its loop reads only its own home's mailbox, as a registered home.
- It runs no host pass, renews no presence and polls no `report-due`.
- For forwarding, follow [Agent reach: Status](agent-reach.md#status).

## Presence

The loop renews a live, bound session's presence hold apart from mail acquisition.

- An unavailable native probe denies renewal and leaves mail delivery active.

The producer's declared Slack package resolves each target root's `SLACK_JARVIS_SESSION_FILE`; a target root needs no Slack installation.

- An empty path creates no hold.
- The path can be absolute, start with `~/`, or be relative to that root, and its parent directory must exist.
- A failed renewal reports once, until a successful renewal clears it.
- A machine whose presence pass fails as a whole reports once. Its next answer clears that report, whatever any one root reports, and an answer that lists no root clears it too.
