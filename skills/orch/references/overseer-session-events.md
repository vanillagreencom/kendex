# Overseer session events

Read when [oversee.md § 4](../workflows/oversee.md#4-watch-and-advance) handles a line about the overseer's own session. [oversee-events.md § Event kinds](oversee-events.md#event-kinds) holds every other line.

## Recovery requests

Once per pass, the watch judges the recorded controller's session, account and context, then requests any recovery:

- Dead controller: the watch requests `request-transfer` with `cause: dead`, from the pending successor or the recorded launch fields and handoff. A record that supplies neither, the line's `record=`, gets no request.
  - First the account judge reads the account that successor would start on.
  - Where that account is leaving, it takes the walk's successor in its place, as for a walled controller: the owner excludes it with `AGENT_RUNTIME_ACCOUNT_EXCLUDE`, or its stated end has come, whether or not the provider reserves it. It also takes the walk's successor where the judge reads no room at the controller trigger, on plan windows or an API credit grant.
  - Where the walk answers none, the watch requests nothing, the case is pending, and the owner gets the `dead-pending` notice once, which names the account. Each pass judges the account and walks again, a leaving account still held out, and the watch requests the transfer once it finds an eligible successor by these rules, which can be on an account nothing measured. A transfer it then asks no more sends the `no-successor` notice as well.
  - Where nothing measured the account's room, the watch requests the transfer with the successor on that account.
  - Where the judge cannot read the account, an end that reads as no day included, the watch requests nothing and reads it again on the next pass. So does a walk that cannot answer. Once 30 minutes have passed since the announce, the case is pending and the owner gets the `dead-pending` notice once, with the unread line as its cause.
  - The watch reads the account end at each pick and exclusions at startup. To move a fleet's overseer off an account, exclude the account, restart the watch with `watch stop` and `watch start`, then end the old session.
- Walled controller, or live controller on its credit reserve: the watch requests `request-transfer` with `cause: walled`, and the overseer walk excludes the spent account.
- Under `AGENT_RUNTIME_CONTROLLER_SUCCESSION=off`, the watch requests no recovery for a dead, walled or reserve controller, and a provider stop is only resumed.

Recovery opens a fresh session, never a native resume. A Codex or Copilot controller's failed turn is read from its own session record, so a Copilot 429 rate limit walls it whatever its account reads.

## Provider stops

The watch recovers a stopped overseer by the stop's kind, which agent-runtime names, with nobody typing:

1. A usage limit, spent credit or an empty pool is the account's limit. The overseer moves to the first account with room in the walk. If no account has room, the walled case is pending (§ Pending walled case).
2. An ended or refused sign-in moves the overseer to another account at once, never back to the same one. The owner gets one notice naming the account to sign in again. With no other account, the walled case is pending, and its own account's reset does not resume it.
3. An overload, a server error, a broken stream, a network drop, a safety flag or Codex's capacity refusal is a provider stop. For tmux, the wake resumes the overseer on its own account once per pass. The first turn that returns ends the episode, and so does a failure read after 30 minutes with none read. After 30 minutes the overseer moves to the first entry with room on another provider. With no such entry, or a move refused or asked no more, it is resumed still. On an idle Herdr terminal, a current provider stop ends an earlier quota episode and retires its reset request.
4. The owner is told once, with the cause, when a walled case becomes pending or its own account stays unread 30 minutes past its reset. The watch sends a replacement notice when recovery is exhausted and the controller still needs a successor. The wake tells the owner once when no turn confirms a resume at the reset, naming the terminal and the line to type there.
5. The owner's notices go through the overseer mailbox's owner channel, each kind once per episode. A notice the channel did not take is sent again on each pass until it lands, whatever its episode has done since.

A walk that is refused or leaves an entry unread decides no successor: the watch walks again on the next pass.

A usage-limit banner on the overseer's pane proves no wall by itself: the pane also relays lane banners. A current login wall needs no usage confirmation.

### Pending walled case

A walled case is pending when its walk chooses no successor, or leaves a provider unread 30 minutes after the case was announced. While the same wall stands:

- The watch walks again on each pass. Once the walk chooses an account with room, the watch requests the transfer.
- At a usage wall, when the account judgement reads the overseer's own account with room and the pane stands idle, the watch asks the wake to resume the overseer once for the wall. The wake types the resume past the usage banner.

The resume ends the case on the pass that asks it. The wake checks the transcript for the resume before it makes a separate idle check. Tmux confirmation still requires a screen capture. A later wall on the same account is a new episode.

A Herdr controller needs a recorded account before the watch can walk it. If the pending notice asks for the account, record it with `agent-runtime controller adopt --account` as described under Controller start and adoption in [the oversee workflow](../workflows/oversee.md).

- The watch binds a wall to the adopted controller, its generation, the native transcript lookup and the recorded account. A reset resume requires the full binding and a reading of room on that account.
- A newly observed wall of a different kind starts its own episode. The watch settles any transfer requested for the earlier wall before it records the new one.
- A recorded turn that returns after sign-in ends the auth wall on its bound terminal. Room on the account by itself leaves the auth wall pending.
- A usage wall already announced can ask for a resume before its first walk when the account reads room and the composer stands idle. Any transfer already requested settles first.
- The wake types and confirms the resume only under its original binding. Re-adoption that changes the binding clears the old request. A delivery after the account changed refuses `hc-room-account-moved`.
- Digest-only confirmation reads the original transcript after proving the live binding. It can confirm an exact turn when screen capture fails.
- While the bound request stands, the wake keeps that resume's original digest and cursor when new mail replaces its mark. New mail can be typed past the banner on an idle composer while confirmation is pending.
- A visibly working turn holds an announced or pending wall. If a transfer failed and left the original controller in place, the watch clears the failed request and keeps the wall's phase, reset and notice.

A turn run on an overseer with a pending wall holds recovery while it works. When the turn stops at the same wall, the watch can walk again or, for an eligible usage wall, ask the wake to resume at its reset. A newly observed Herdr wall of a different kind starts a new recovery.

A failed turn that a Codex or Copilot session's own record holds stays walled whatever its account reads (§ Recovery requests), so its own account's room never resumes it: only the walk ends it.

While the same wall stands, an unread or unmeasured account reading keeps it pending. The watch walks and keeps reading the reset.

When the watch asks for a reset resume, it skips the walk on that pass.

The owner gets one notice when the case becomes pending. For a recorded account it reports whether the walk answered none or could not read a provider. For an accountless Herdr controller it gives the adoption instruction above. A resumed turn that stops at a new wall gets its own recovery and notice.

The watch keeps the reset it last read for the own account. If a later read of that account fails or leaves it unread, the reset stands. If the account is still unread 30 minutes past that reset, the owner is told once, with the cause.

## Recovery outcomes

The line announces a recovery; the duty's next run submits its request. An admitted transfer is not confirmed: its open intent owns completion. The outcomes land on the watch's stderr, `oversee-watch.err` beside the fleet state:

- `transfer-refused cause=[KEY]` under a `watch-step-failed` line: the request was refused. The recovery stays announced, and the next pass asks again.
- `successor-unread cause=[LINE]` under a `watch-step-failed` line: the walk could not answer. The recovery stays announced, and the next pass walks again. `[LINE]` names each unread host with its cause, or each unread entry with its judge's answer. For a dead controller, `account-unread account=[ACCOUNT] reason=[CAUSE]` says the account judge could not read the account its successor would start on.
- `overseer-relaunch-failed pane=[PANE] attempt=[N] retry=[pending|exhausted] step=[STEP]`, or `overseer-capacity-failed` for a reserve recovery: the transfer failed. `retry=pending` keeps recovery eligible. A dead recovery has one more attempt, held or walked. A walled or reserve recovery holds the unproved successor's account out on its next walk. A working Herdr controller can hold its wall until the turn stops. Read the failed intent with `.agents/skills/orch/scripts/orch-runtime state inspect --fleet`.
- `overseer-provider-move pane=[PANE] cause=[CAUSE] since=[EPOCH] intent=[INTENT]`: a provider stop past 30 minutes asked the move to another provider.
- `overseer-notice-sent pane=[PANE] notice=[auth|walled|dead-pending|account-unread|no-successor]`: the owner got that kind's notice for the episode. The sign-in notice is `overseer-auth-wall.txt` in the fleet state directory, and every other notice is `overseer-no-successor.txt` there. `overseer-notice-failed` says a send the next pass repeats.
- `overseer-record-unreadable pane=[PANE] harness=[HARNESS] cause=[CAUSE]`: a Codex or Copilot controller's own session record could not be read, so its hook rows were judged alone.

Replace the overseer by hand ([oversee.md § Controller start and adoption](../workflows/oversee.md#controller-start-and-adoption)):

- when the `overseer-no-successor` notice reports an exhausted transfer. A live Herdr controller can end its wall with the failed transfer recorded and no replacement notice.
- wherever the watch requests no recovery: under `AGENT_RUNTIME_CONTROLLER_SUCCESSION=off`, or for a dead record that supplies no successor.

While a pass reads the controller exited or walled, or a controller intent stands open, the native-observation duty judges no lane. The other duties keep their schedule, so the watch still reads lane mail and owner asks.

## Event kinds

### `overseer-dead`

`EVENT overseer-dead [PANE] window=[WINDOW] passes=[N] succession=[on|off] source=[SOURCE] [cause=memory-cap] [record=[GENERATION]:[PANE]|none]`: the recorded controller ended.

- `record=`: the record's launch fields cannot supply a successor, so the watch requests none.
- `succession=off`: the watch announces and recovers nothing.

The watch tells the owner of each death once, through the overseer mailbox's owner channel. Read § Recovery requests and § Recovery outcomes before treating the line as a replacement. The successor reads the handoff and follows the standing watch log.

### `overseer-walled`

`EVENT overseer-walled [PANE] window=[WINDOW] passes=[N] succession=[on|off] source=[SOURCE]`: the controller cannot take another turn on its account. The banner or the account reading follows the line.

- § Recovery requests holds the recovery.
- A login wall (`source=auth`) or an ended plan (`plan_ended`) needs the owner to restore access or sign in to another account; a usage reset does not repair it.

### `overseer-reserve`

`EVENT overseer-reserve [PANE] window=[WINDOW] passes=1 succession=[on|off] source=[SOURCE]`: the account judge reads spendable credit below the launch reserve.

- The controller stays live while the watch requests its reserve recovery under § Recovery requests.
- A refusal or an exhausted recovery leaves lane checks, mail and owner-ask deadlines running.

### `overseer-context-unmeasured`

`EVENT overseer-context-unmeasured [PANE] gap=[GAP]`: the overseer mailbox's `context.json` holds no reading, only the gap the turn-end hook gave. Nothing judges the overseer's context mark until a reading stands. No gap stops a lane or a launch. After two passes, the watch sends the owner one notice, the file `overseer-context-gap.txt`.

- `home-unnamed`, `home-mismatch`, `pane-unrecorded`: run `.agents/skills/orch/scripts/orch-runtime register --fleet` from this pane to record the launch home and pane again.
- `session-record`: a Copilot session record did not answer. Set the account's `statusLine` ([copilot-runtime.md § Account setup](copilot-runtime.md#account-setup)).
- `context-unmeasurable`: no reader of the session answered, and the session's own record holds no figure. Where the gap stands past the first tool call, hand the session over as the last bullet says.
- `usage-absent` on Codex: the rollout holds no `token_count` row yet. The overseer keeps running.
- Any other gap is this session's own payload, transcript or usage line, which no record repairs. Hand the session over through [oversee.md § Succession](../workflows/oversee.md#succession) before the context wall.

### `overseer-context-stale`

`EVENT overseer-context-stale [PANE] age=[SECONDS]`: the context reading is more than an hour old and a later Stop is recorded. For Copilot, the watch also requires a lead prompt delivered after the reading and before the latest recorded Stop. Copilot uses millisecond timestamps when available. With a seconds-only reading or Stop, the prompt must fall outside that timestamp's second on the required side. The Stop records the hook call. The hook can still ask the agent to continue.

- Hand the session over as for `overseer-context-unmeasured`.
- Report the hook's stderr from that turn end.

### `overseer-mark`

`EVENT overseer-mark [PANE] kind=[context|headroom|rate|memory] value=[N|unreadable] mark=[N] succession=[on|off]`: `orch-runtime marks --fleet` reached a mark on the recorded controller.

- A provider rejection reaches the headroom mark with `value=unreadable` when the usage reading supplies no percentage.
- The line repeats every `ORCH_OVERSEER_MARK_REPEAT` passes while the mark stands.
- The line under it names the step:
  - `succession=on`: follow [oversee.md § Succession](../workflows/oversee.md#succession), with the line's `kind` as the successor choice's `--mark`. At a headroom mark, use the line under the event to check the reset decision before a handoff. When the runtime directs a handoff, take it at the next safe point.
  - `succession=off`: no successor opens. Write the overseer handoff file and ask the owner to start a fresh overseer session.
