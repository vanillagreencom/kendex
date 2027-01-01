# Oversee

Run a fleet: select unblocked items, launch one lane per item, and move each pull request to merge.

- The overseer owns launch, the watch and unblocking.
- Lanes merge their own pull requests.
- The overseer reviews only the Copilot thread reads and head approvals in [copilot-head-notices.md](../references/copilot-head-notices.md).
- It makes only the changes [lane-launch.md § Item Tier](../references/lane-launch.md#item-tier) leaves to this session.
- Read [Presentation](../references/communication-modes.md#presentation) before writing to the owner.
- Run unattended: resolve a blocked lane before the user notices it.

## 1. Resolve The Launch Surface

- Launch only this repository's items.
- File foreign work in its own tracker, then follow [peer-mail.md § Addressing](../references/peer-mail.md#addressing).

Once per session, take the first surface that applies:

1. `$TMUX` is set: tmux lanes. Launch each item with a `launch-lane` request under [lane-launch.md § Lane directive](../references/lane-launch.md#lane-directive).
2. The harness launches its own sessions or threads, such as Codex threads, Claude Code agent teams, or a desktop app's session tool or bundled skill: one managed session per item, carrying the brief [lane-launch.md § Lane directive](../references/lane-launch.md#lane-directive) builds.
3. Neither: no parallel surface.
   - Say so once.
   - Work the queue in this session, one item at a time, with the brief [lane-launch.md § Item Tier](../references/lane-launch.md#item-tier) assigns: `start [ISSUE_ID]`, `small [ISSUE_ID]`, or [micro.md](micro.md) for a `micro` item.
   - Select under § 2 between items.
   - A hosted fleet runs no tracker item in this session ([SKILL.md](../SKILL.md) § The Cycle, Item work stays in lanes).

Only a tmux lane is confined. Item work in a harness's managed session, or in the overseer's own session, runs with the operator's reach.

On every surface the watch reports a lane's questions as `lane-question` and unheld items in Linear Triage on every successful tracker pass. Handle their `triage` events through [oversee-events.md § triage](../references/oversee-events.md#triage). Off the tmux surface, read session banners through the harness's session tooling.

### Controller start and adoption

- Run these steps from the overseer's checkout, one command per tool call, against one fleet state.
- `[DIR]` is the absolute checkout directory.
- `[OVERSEE_STATE]` is the path `state path` prints; `[OVERSEE_STATE_DIR]` is its directory.
- A controller opens in the first tmux session of: the request's `session`, `AGENT_RUNTIME_TMUX_SESSION`, the opener's own session, the session the fleet's lanes open in.
- On the controller record's `server_socket`, the start starts a gone server with that session, or makes the session in a server that stands there without it. On any other socket, a standing server must already hold the session. [lane-directive.md § Tmux session](../references/lane-directive.md#tmux-session) states both cases.

1. Resolve the fleet state. Initialize it where `.result.exists` is false.

   ```bash
   .agents/skills/orch/scripts/orch-runtime state exists --fleet
   ```

   ```bash
   .agents/skills/orch/scripts/orch-runtime state init --fleet
   ```

   ```bash
   .agents/skills/orch/scripts/orch-runtime state path --fleet
   ```

2. Register a session you open by hand from its own tmux pane or Herdr terminal.
   - Registration reads the launch identity from the harness's SessionStart row or the running foreground process.
   - On Herdr, install and configure the guarded entry for the selected core before registering or adopting. See the agent-runtime README's Herdr host setup. The runtime proves the `kendex.launch` label before it publishes the binding.
   - It then reads the account, model and effort of the running harness process, and records the controller.
   - For Claude, it records the permission mode the session rows last stated, in Claude's permission words. With no mode stated, it records `permission_unread` with the cause and reports a `permission-unread pane=[PANE] cause=[CAUSE]` notice. Every succession then refuses `permission-unread`. A prompt or a turn end that states a mode clears every cause but `conversation-mismatch`, which needs the session registered again.
   - For Codex, Copilot and Pi, it records the permission words of the running harness process.
   - It creates an absent fleet state first.
   - Add `--account [DIR]` where neither the rows nor the environment name the account, as for a Copilot controller whose pane hides it.
   - Before relying on the session's marks, read the reply's `notices`: the hook and context-reader coverage, and any `permission-unread` notice.

   ```bash
   .agents/skills/orch/scripts/orch-runtime register --fleet
   ```

3. Adopt a controller in another terminal to record it.
   - Name its tmux pane or the local Herdr address on the selected core, and its harness.
   - Add `--socket` for a tmux server. Add `--session-id`, `--home`, `--model`, `--effort`, `--cwd` or `--account` where known.
   - The runtime proves the foreground process identity. Herdr adoption without `--cwd` reads the foreground process's working directory and refuses if the read is unavailable.
   - `--request [REQUEST_FILE]` replaces the flags with a file written with the harness file tool; that file can also carry `permission`, `extra_args` and `session_rows`.

   ```bash
   .agents/skills/agent-runtime/scripts/agent-runtime controller adopt --record [OVERSEE_STATE] --pane [PANE] --harness [HARNESS] --cwd [DIR]
   ```

   ```bash
   .agents/skills/agent-runtime/scripts/agent-runtime controller adopt --record [OVERSEE_STATE] --terminal [ADDRESS] --harness [HARNESS]
   ```

4. For the fleet's first controller, save the walk's choice.
   - Read `.result.walk.answer` first. If it is not `lane`, stop and report the reply; no session opens.
   - `.result.successor` is the controller to open, with its typed launch fields and its `handoff`.
   - `--handoff [HANDOFF_PATH]` names another handoff.
   - The controller's harness passes the same launch gate as a lane: [lane-directive.md § Harness gate](../references/lane-directive.md#harness-gate) holds each refusal's repair.

   ```bash
   .agents/skills/orch/scripts/orch-runtime successor --fleet --cwd [DIR] > [CHOICE_FILE]
   ```

5. Synchronize the checkout.
   - `sync-base` bounds no fetch: run it under the shell tool's timeout.
   - Stop on a failure or a stall.

   ```bash
   .agents/skills/orch/scripts/sync-base [DIR]
   ```

6. Compose and submit the start.
   - `[WORDS_JSON]` is a JSON array.
   - Under the successor's `permission` `native`, it holds the caller's own permission words in the harness's spelling, such as `["--permission-mode","dontAsk"]` for Claude.
   - Under `bypass` it is `[]`, and the runtime adds the harness's bypass word.
   - Native words include no full-bypass word.
   - `[WATCH_WORDS_FILE]` holds a JSON array of the watch's words: the absolute path of `.agents/skills/orch/scripts/orch-runtime`, `watch`, `run`, `--file`, `[OVERSEE_STATE]`, `--interval`, `240`, `--since`, `[FLEET_SINCE]`, `--repo`, `[ITEMS_REPO]`, and one `--repo` pair per other watched repository, resolved under § 4.
   - The runtime adds the mailbox and server reach.
   - On a first start it empties the log an earlier fleet left.
   - A request naming no `brief_file` opens on the takeover brief, which the runtime writes under `[OVERSEE_STATE_DIR]/intents/`.

   ```bash
   jq -n --slurpfile choice [CHOICE_FILE] --argjson words '[WORDS_JSON]' --slurpfile watch [WATCH_WORDS_FILE] '{op:"start-controller",controller:($choice[0].result.successor + {extra_args:$words}),watch:$watch[0]}' > [REQUEST_FILE]
   ```

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --fleet --effect-exit --request [REQUEST_FILE]
   ```

7. Read the outcome.
   - Exit 0 is confirmed, 3 failed, 75 unconfirmed with the intent left open.
   - `.result.effect.report.intent` carries the outcome, note and cause.
   - A watch that refuses or never claims leaves the start unconfirmed.
   - Read an open intent with `orch-runtime state inspect --fleet`; its reconcile owns completion.
   - Never submit a second launch to resolve an unknown outcome.

8. A start over a recorded controller refuses while that controller may still run. On `predecessor-unproven`, adopt the session from its pane instead (step 3).

9. To resume a recorded native session after its pane ends, as after a restart, run the state check (step 1) first, then the resume from the checkout:

   ```bash
   .agents/skills/orch/scripts/orch-runtime resume-controller --fleet
   ```

   - Once the start judges its predecessor gone, it brings the checkout to the landed base through `sync-base`, before the controller's window opens. A sync that refuses leaves the checkout where it stood, and the start still runs. A predecessor that may still run keeps its checkout as it stands, and the start refuses it (step 8). A start reconciled from an earlier open one moves nothing either.
   - It starts the record's own launch with `resume` set to its `session_id`, on the record's `server_socket`, with the watch flags `oversee-watch.flags` records.
   - Before its first decision, the resumed controller syncs its own base through the [takeover base sync step](oversee-takeover.md#base-sync-on-resume).
   - A gone server is started again as [lane-directive.md § Tmux session](../references/lane-directive.md#tmux-session) states.
   - It prints one line: `controller-resumed ...` at exit 0, `controller-resume-failed ... note=[NOTE] cause=[CAUSE]` at exit 3, `controller-resume-unconfirmed intent=[ID]` at exit 75.
   - On `controller-resume-failed`, where the start was refused, `note` is the refusal's key and `cause` its own cause. Otherwise `note` names the failure, and `cause` is its cause, or `-` where it carries none.
   - Where the checkout did not follow, a resumed controller's line leads `sync-base-[REASON]` in place of `controller-resumed`, at exit 4. A failed or unconfirmed one carries `base=sync-base-[REASON]` after its `intent`.
     - `[REASON]` is the word `sync-base`'s own `sync-base: [REASON]` line leads with.
     - These keys come from no such line: `sync-base-timeout` for a fetch past the read bound, `sync-base-unstarted` where the script could not start and `sync-base-exit-[N]` where it printed no reason.
     - Older resume runtimes, before the predecessor-gated start, also reported `sync-base-controller-live` for a live controller and `sync-base-[STATUS_ERROR_KEY]` for a refused status read, such as `sync-base-controller-unreadable`. Those keys came from the old status read before the sync.
     - Nor does `sync-base-not-run`, for a start that never reached the sync: it ended before judging its predecessor gone, or it reconciled an earlier open start.
   - Where the checkout did not follow, what comes next depends on the controller's state, never on the key:
     - Exit 4 reports that the resume started the controller without a successful base sync. The checkout can already match the landed base, for example when `sync-base` refuses tracked changes.
     - After a failed or unconfirmed line, the caller runs no `sync-base` until the fleet state records that the predecessor and any runner the start opened have stopped. `orch-runtime state inspect --fleet` prints that state and reads no process.
     - The runners' stop is the start's intent closed with outcome `failed`, which settles only once every runner the start opened reads stopped or gone. An open intent proves no stop.
     - The predecessor's stop is the controller record's `exit.run.generation` equal to its `generation`. A predecessor identity with no such exit record is unproven, as after a failed start's `retired: false`.
     - Where either stop stays unproven, leave the open intent to its reconcile (step 7) and the sync to a fresh start that judges its predecessor gone.
   - A record with no native id refuses `session-unrecorded field=session_id`. A fleet whose watch recorded no flags refuses `watch-flags-unrecorded`.
   - A resume keeps the recorded account.

**Refusals.**

- Read the first stderr line beginning `orch-runtime: ` as `orch-runtime: <key> field=value...`; a settings notice can precede it.
- Exit 1 with `ok: false` is a refusal.
- A line naming `persisted_intent=` means the runtime recorded an intent and the effect may have acted: inspect that intent.
- An unanswered call also leaves the outcome unknown.
- At exit 69 the runtime is unbuilt. With no cargo the wrapper prints `orch-runtime: setup-required ... run=...`: run the named `scripts/setup`, then retry. With cargo its own build failed, and the setup's refusal is the last stderr line.
- A call whose stderr opens `orch-runtime: setup-building key=...` or `agent-runtime: setup-building key=...` built its program first. If it ended on a caller's time bound, the build is the cause: retry once the build ends.

### Mailbox and handoff

- Read the mailbox and handoff through [overseer takeover § 1](oversee-takeover.md#1-read-the-mailbox-and-handoff).
- At succession, takeover and after compaction, take that route instead of the launch and stop steps.
- A new fleet continues with § 2 after those reads.

## 2. Select Work

1. Select unblocked, non-terminal development items from the tracker, read live through every page.
   - For a Linear tracker, run each line below in its own tool call. The first writes the whole read to ignored scratch storage, the second prints one row per item with no description, and the last removes the read.
   - If the read exits nonzero, stop the selection with its error and leave `launch_queue` as it is.
   - `[STATES]` names the team's open states but Triage and Verifying, comma-separated, as `linear.sh statuses list --team "[TEAM]"` lists them. The verification pass owns a Verifying item's post-merge readings.
   - Keep only an item that can start, in any state. Each of these holds it out:
     - a blocker its `blocked_by_launch` names, the field the [Ancestor gate](../references/skill-rules.md#ancestor-gate) reads;
     - the `blocked` label when `blocked_by_launch` is empty, even if the item has completed blocking relations;
     - being a container, as [skill-rules.md § Containers](../references/skill-rules.md#containers) defines one, judged from the item's children of any state as [start.md § 3](start.md#3-resolve-work-item) reads them;
     - an open ancestor whose `blocked_by_launch` names a blocker;
     - an open in-PR bundle root ancestor, whose own lane works its children;
     - a latest carrying lane record that is running, preparing or parked. This includes a lane the item joined.
   - A GitHub item labeled `blocked` is no candidate.

   ```bash
   .agents/skills/linear/scripts/linear.sh issues list --team "[TEAM]" --state "[STATES]" --select owed --max > tmp/oversee-select-source.json
   jq -r '.[] | select(.owner_ask != true) | [.id, .state, (.priority // 0), .in_pr_bundle, .parent_id, (.blocked_by_launch | join(",")), (.labels | join(","))] | @tsv' tmp/oversee-select-source.json
   rm -f tmp/oversee-select-source.json
   ```

2. Where code shows a dependency that holds an item, first record its blocking relation under the linear skill's `references/writes.md` § Blocked Label vs Issue Relations.
   - The launch's admission applies the [Ancestor gate](../references/skill-rules.md#ancestor-gate) to a `linear` item, reading the item and every container ancestor.
   - [lane-directive.md § Launch gate](../references/lane-directive.md#launch-gate) holds its refusals; a relaunch is judged as [§ Recovery relaunch](../references/lane-directive.md#recovery-relaunch) states.
3. Choose from ready queued work, eligible owed work and due parked or stopped resumes in one order: lowest tracker priority number first (Urgent is 1), unset last. Never stop a running worker for higher-priority work.
   - At equal priority, a resume nearer its merge may go first. Between queue entries put the item with more distinct open waiters first, then the older entry.
   - Treat `verdict=outranked by=[ITEM]` as a provisional deferral, not a forecast that all higher rows can launch together. After each launch or refusal, use current holds and room to choose the next row in the same order. Start lower-priority work if a place remains.
   - Keep parked records out of `launch_queue`. Check that a park is due to end before ranking its resume, including a manual decision for a hold park. Apply the Ancestor gate to stopped and parked resumes before ranking them.
   - Count an open item once if its `blocked_by_open` includes the candidate or its current launch refusal names the candidate as holder. Read blocking relations across the open tracker items, including those held out of selection. Use launch refusals from the heartbeat or account reset pass that prompted selection.
   - Read the recorded enqueue order with `orch-runtime state get --fleet /launch_queue_age` for the age tie. If the field is absent, use the current `launch_queue` order. Put new entries behind existing entries with equal priority and waiter count.
   - The tracker sets membership. Write the ordered queue as [oversee-events.md § Keep the report's inputs current](../references/oversee-events.md#keep-the-reports-inputs-current) says.
   - At the next fleet check, confirm live eligibility for the higher item named in a `launch-order wrong-choice` row and any item whose blocker cleared. Rank each eligible item with the other candidates using the same priority and tie rules. Offer it before lower-priority work as capacity permits. A fresh launch refusal holds that item while selection proceeds to the next.
   - Before leaving an item waiting on a file whose holder has a published pull request, read the holder's hunks in the same pass. Use `compare=pulls/N/files` or `holder=#N` from the watch pass that prompted selection when present. Compare both sets of hunks where both heads are pushed. Where the waiting item has no pushed head, judge the work described by its Location and brief against the holder's hunks.
   - Also judge each held item in the same pass when the cap has room and every queued item meets a holder.
   - For each judgement, narrow the item's Location to the paths it changes. Where the work can run beside the holder on a shared file, admit the path and name it in `in_scope` under [lane-launch.md § Shared files](../references/lane-launch.md#shared-files). An item waits when the edits overlap or the available evidence leaves the scope unresolved. Record the reason for that wait.
   - Compare the live selection with the interleaved `owed` and `launch-queue` rows from the [heartbeat](../references/oversee-events.md#heartbeat) or [account reset](../references/oversee-events.md#account-reset) that prompted selection. If `launch-order advisory` appears, use the live tracker read from step 1 for priority and holds.
4. Launch only where the cap has room.
   - One oversee session runs per repository.
   - The launch enforces both caps ([lane-directive.md § Caps](../references/lane-directive.md#caps)).
   - On the other surfaces, keep the same limits yourself:

   ```bash
   .agents/skills/orch/scripts/orch-env ORCH_OVERSEER_LANES 4
   .agents/skills/orch/scripts/orch-env ORCH_OVERSEER_CLOUD_LANES 10
   ```

5. An item whose `worktree create` exits 75 belongs to another session: skip it, and launch its siblings.
   - On the tmux surface the overseer's own `worktree create` in [Caller steps](#caller-steps) step 4 checks ownership before launch. The create step takes no session lease.
   - A surface that creates its own worktree environment, such as Codex app threads, records the claim in the fleet state before launch.

## 3. Launch

Foreign work follows [§ 1](#1-resolve-the-launch-surface).

Before the first launch, set the fleet's merge autonomy.

`ORCH_MERGE_AUTONOMY=ask` ([settings.md § Talking to you](../references/settings.md#talking-to-you)) makes each merge need the user's authorization. It authorizes merges, not validation.

- Set it where the overseer's settings read it ([settings.md § Where a setting is set](../references/settings.md#where-a-setting-is-set)): the private env file for a choice on this machine alone, or the overseer's launch environment. The private env file is `.env.local`, unless `KENDEX_ENV_FILE` names another file, in the environment or in the settings files; `orch-env` resolves it.
- The runtime carries an `ask` from the overseer's settings into every lane's launch, on either launch host. It never carries `auto`, so an `ask` a lane reads elsewhere stands.
- A lane whose provider owns its session runs in no tmux session, so no tmux session's environment reaches it.
- On surface 2, pass it in the launcher's environment.
- The lane's merge question then reaches the overseer as `lane-question` ([oversee-events.md § Held merges](../references/oversee-events.md#held-merges)).

```bash
printf 'ORCH_MERGE_AUTONOMY=ask\n' >> "$(.agents/skills/orch/scripts/orch-env KENDEX_ENV_FILE .env.local)"
```

Launch nothing while the watch log holds an unhandled `owner-note` or `peer-note` line written before the launch ([oversee-events.md § `owner-note`](../references/oversee-events.md#owner-note), [§ `peer-note`](../references/oversee-events.md#peer-note)).

- Before each launch, handle every line from the next unhandled one through the log's current end, read as [takeover § 1](oversee-takeover.md#mailbox-and-handoff-reads) step 7 reads it.
- The follow delivers those lines again: a line at or below the last one handled is already handled.

Launch each item in this order.

1. Assign its tier under [§ Item Tier](../references/lane-launch.md#item-tier).
2. For a local tmux or provider-hosted launch, follow [Caller steps](#caller-steps). For a harness-managed session, follow [§ 1](#1-resolve-the-launch-surface). A first launch judges the files the item touches under [§ Shared files](../references/lane-launch.md#shared-files).
   - Carry the answer to question 3 under the project-management skill's `references/filing.md` § Judge the approach in the launch ruling. If the item lacks that line or carries a different answer, post the current answer on the item before launch.
3. Record it under [§ Lane record](../references/lane-launch.md#lane-record).
   - For a harness-managed launch, `record-surface-lane` uses the last fleet check to write any `launch_priority` rows on the running lane record.

### Caller steps

1. **Inventory.** Read the accounts a lane can launch on. On a hosted fleet the provider's reading of an account can disagree with this machine's.

   ```bash
   .agents/skills/orch/scripts/orch-runtime lane roster
   ```

2. **Model.** On a first launch, carry the item's scope comments into what the lane reads, then read the item's body once.
   - Read the item's comments: `linear.sh comments list [ID]` for a Linear item, `gh issue view [N] --repo [OWNER/REPO] --json comments` for a GitHub item.
   - Carry each scope change a comment made since filing into the item's description, and name the comment it came from.
     - A GitHub-synced Linear item keeps its synced description. Carry the change into the brief instead, and have the brief tell the lane to state it in its pull request body.
   - A comment the fleet wrote, such as a summary or a verification, carries nothing. [Item Tier](../references/lane-launch.md#item-tier) reads a `Triage contract:` comment.
   - Judge the approach under the project-management skill's `references/filing.md` § Judge the approach.
     - Record go, change or drop, with the short cause-and-effect answer, in the launch `ruling` ([oversee-events.md § Judgement rules](../references/oversee-events.md#judgement-rules)).
   - Judge whether the design choice is consequential or the approach uncertain, and record it in the same ruling.
     - When either holds, the brief tells the lane to run one one-shot `reviewer-arch` review at launch, before implementing, through [design-review.md § Patch-chain actions](../references/design-review.md#patch-chain-actions), step **Second opinion**.
   - Judge the span. An item goes back to filing under the project-management skill's `references/filing.md` § One landing per subsystem when its Location names more than one subsystem, as the `small` class of [change-scope § Classes](../../change-scope/SKILL.md#classes) defines one. For a missing Location, follow [Item Tier](../references/lane-launch.md#item-tier) step 2.
     - A body that says why the item cannot land in parts keeps it; record that reason in the same ruling.
   - Select the model class and effort through [Model class](../references/skill-rules.md#model-class), and keep a model the brief names.
     - Read `orch-env ORCH_LANE_PREFERENCE ""` as the program's default.
     - Select the model before the account: an account with plan-wide room can have none left for one model.
     - Never pick a weaker model because an account is near its wall: pick another account.
3. **Choose.** The account judge decides.
   - Where `ORCH_LANE_PREFERENCE` is set and the brief names no model, run the preference walk with your own harness and permission words.

     ```bash
     .agents/skills/orch/scripts/orch-runtime lane walk --fleet --source-harness [HARNESS] --source-flags [WORDS]
     ```

   - Otherwise judge the account for the lane's model.
     - Add `--lane [CONFIG_DIR] --projected` for an account named by hand.

     ```bash
     .agents/skills/orch/scripts/orch-runtime lane pick --fleet --harness [HARNESS] --native-model [MODEL]
     ```

   Read the [account outcome](../references/lane-launch.md#account-outcome) before launching.

4. **Launch.** Send one request per item.
   - Choose the host under [Placement](../references/lane-launch.md#placement).
   - For a lane on this host, first run the worktree creation and ownership check in [§ 2](#2-select-work) step 5. The command prints the path to use as the request's `mail_root`. Use a different checkout from the one the recorded controller works in.

     ```bash
     .agents/skills/worktree/scripts/worktree create [ITEM_KEY]
     ```

   - A hosted or `claude-cloud` request names this checkout as `mail_root`; the launch creates the lane's worktree and records its path.
   - Write the brief under [lane-directive.md § Brief file](../references/lane-directive.md#brief-file), then write the [launch request](../references/lane-launch.md#launch-request) with the harness file tool.
   - Run a local or `claude-cloud` request in the foreground. Interpret the reply using [Launch outcome](../references/lane-launch.md#launch-outcome).

     ```bash
     .agents/skills/orch/scripts/orch-runtime op --fleet --effect-exit --request [REQUEST_FILE]
     ```

   - For a provider-hosted request, start a detached job from the control checkout. Read the long-call cap with `orch-env ORCH_LANE_HOST_MAX_CALLS 4` ([lane-host.md § Call bound](../schemas/lane-host.md#call-bound)). Keep at most that many of your hosted launch jobs in flight, counting jobs from earlier passes and any whose start is unconfirmed. The provider pool caps long calls across the home.
   - Before each job start, including a retry, read available memory on the control host. Start only with at least 1 GB available and room under the cap. If either check prevents a start, collect any finished jobs and recheck before trying again.
   - Give each job a fresh `tmp/waiter.*` directory as [waiter-launch.md § Launch](../references/waiter-launch.md#launch) describes. Use its absolute path as `[RUN_DIR]` and keep the request and brief readable there or at their original paths until the job ends. Run one job per request.

     ```bash
     .agents/skills/orch/scripts/orch-runtime launch-job --name launch-[ITEM_KEY] --run [RUN_DIR]/launch -- .agents/skills/orch/scripts/orch-runtime op --fleet --effect-exit --request [REQUEST_FILE] < /dev/null
     ```

   - Use the [launch outcome](../references/lane-launch.md#launch-outcome) to track each job start. Keep confirmed or possible starts in flight and start other eligible items while they run. On `job-launch-failed`, report the launcher cause and read any run files it left.
   - As jobs finish, read each `launch.exit` and the `op` JSON reply in `launch.log`. Interpret the recorded exit through the [launch outcome](../references/lane-launch.md#launch-outcome) rules only when both reads succeed. While the outcome is unread and the recorded runner may still be live, keep the job in flight.
   - When a launch job ends without a readable `op` outcome, report the interruption and any cause in `launch.log` or `launch.err`. If `op` may have run, inspect the fleet record and let reconcile settle any open launch intent as in [oversee.md § Controller start and adoption](#controller-start-and-adoption) before another launch of that item.
   - A confirmed `launch-session` intent keeps `launch_priority` rows from the last fleet check. A row gives `higher` as the item passed over and `cause` as `file`, `account`, `dependency`, `worker-limit`, `none` or `unread`. `none` means the higher item was eligible. `unread` means evidence was missing or could not establish a cause, and omits `higher` if no higher item was readable. The existing launch checks decide admission.

### Recovery relaunch

Relaunch a dead or walled lane through the runtime, as [lane-directive.md § Recovery relaunch](../references/lane-directive.md#recovery-relaunch) states.

## 4. Watch And Advance

The watch is the runtime's standing scheduler over the fleet state. [watch-delivery.md § The watch](../references/watch-delivery.md#the-watch) states how a start opens it and that a succession keeps it. A hand-opened controller starts it under [takeover § 2](oversee-takeover.md#watch-reader).

1. Pass `--file [OVERSEE_STATE]`, the file [Fleet state address](oversee-takeover.md#fleet-state-address) resolves.
   - The watch's `--since` is the earliest `lanes[].launched_at`, else the launch's own time.
   - A succession keeps that floor.
2. Pass the item repository first as `--repo`, then one `--repo` per other watched repository. The first repository and `ORCH_CONNECTED_REPOS` feed pr-watch. The other `--repo` values feed only the merged, heartbeat, report and repository checks.
3. A registered session with no live claim starts the watch from its own pane, with its shell's `TMUX_PANE`, so the claim names that pane. `watch start` launches `watch run` detached through the job launcher, with its runner record and stderr beside the fleet state.

   ```bash
   .agents/skills/orch/scripts/orch-runtime watch start --file [OVERSEE_STATE] --interval 240 --since [FLEET_SINCE] --repo [ITEMS_REPO] --repo [OTHER_REPO]
   ```

4. Read its events as § Watch delivery states.
   - Each duty appends its findings to `oversee-watch.log` beside the fleet state, as `EVENT` lines with payload lines in the shapes [oversee-events.md § Event kinds](../references/oversee-events.md#event-kinds) states.
   - Handle every line.

**Cadence.**

- The watch runs its duties on the intervals `orch-runtime watch run --help` and [settings.md § Fleet watch](../references/settings.md#fleet-watch) name, until `orch-runtime watch stop --fleet`.
- Before every pass it reads every `lanes[]` record whose status is `running`, so a launch, relaunch or close while the watch runs needs no restart.
- A failure of the runner's own records, or a duty's `unready duty= program= cause= fix=` refusal, ends the run with its cause on stderr: fix it and start the watch again.

**GitHub and the tracker.**

- Never write a monitor of your own.
- Without the github skill's watcher, the GitHub duty fails each long pass and prints none of its lines ([gates.md § Multi-PR watching](../references/gates.md#multi-pr-watching)).
- Verifying boxes and deadlines print even for queued or active lane records, and never become `owed` development work.

**The watch rule.**

- Never end a turn while the watch is stopped.
- Only the watch closes an owner ask at its deadline, where the ask's form allows, and reports it as `owner-ask-closed`.
- While the watch is down, no model recovery starts, no cleared session is bound and no reset is applied.
- Start it again before anything else.

**Confined lanes.**

- A confined lane leaves three acts to the overseer: `container-close`, `state remove` and the worktree skill's `remove`. Each prints `<act>: left cause=confined owner=overseer` in the lane.
- Its parent container closes when the overseer handles the watch's container line ([oversee-events.md § Verification](../references/oversee-events.md#verification)).
- Its `state remove` first stamps the item's record, and the overseer's close of the merged lane reads that stamp as the close-out's end ([lane-reach.md § How a running lane is judged](../references/lane-reach.md#how-a-running-lane-is-judged)).
- Its worktree leaves at that close. Its item files leave at a close that finds the item ended.
- A confined lane that works a Linear item holds only the workers' Linear token, which reads Linear and creates ordinary comments. It asks the overseer for every other Linear write, such as state, labels, estimates, relations, attachments, issue creation and the completion summary, through [start-worktree.md § Controller tracker writes](start-worktree.md#controller-tracker-writes).

**Closing a lane.**

- The `close-lane` request is the by-hand terminal close-out.
- The watch closes a parked or stopped record whose item is terminal through the same request ([oversee-events.md § `merged`](../references/oversee-events.md#merged)).
- [lane-reach.md § Lane close](../references/lane-reach.md#lane-close) holds how a close ends a lane, what each refusal asks, and each surface's close.
- Write the request with the harness file tool, then run it:

```json
{"op":"close-lane","item":"[ITEM_KEY]"}
```

```bash
.agents/skills/orch/scripts/orch-runtime --state-dir [OVERSEE_STATE_DIR] op --fleet --request [REQUEST_FILE]
```

Read the reply's `.result.word`, or a refusal's `refusal.key` at exit 1, as [lane-reach.md § Lane close](../references/lane-reach.md#lane-close) says.

### Watch delivery

Launch, follow and re-arm the watch's reader as [watch-delivery.md](../references/watch-delivery.md) states, in single passes on a harness that wakes only at a background command's exit.

### Judgement at every event

- Before reading a lane's pane, state, status file or transcript, or the watch log, for an event, read [oversee-reads.md § Bounded lane reads](../references/oversee-reads.md#bounded-lane-reads).
- Write owner summaries with communication's [reports and template](../../communication/references/reports.md).
- For an owner note marked as a voice request, apply orch's [voice requests](../references/communication-modes.md#voice-requests) before acting and communication's [voice wording](../../communication/references/voice.md) before replying.
- Judgement rules for every event: [oversee-events.md § Judgement rules](../references/oversee-events.md#judgement-rules).
- Handling per event kind: [oversee-events.md § Event kinds](../references/oversee-events.md#event-kinds).
- A direct push: the lane's close records its merge cycle from the `close-lane` request's `delivery`, `{"commit":{"commit":"[SHA]"}}`. Name the pushed commit there per [oversee-events.md § Direct-push cycle records](../references/oversee-events.md#direct-push-cycle-records).
- A lane that asks for a path outside its admitted set: [lane-launch.md § Shared files](../references/lane-launch.md#shared-files).

### Reconcile answered owner asks

Run this on each [`heartbeat`](../references/oversee-events.md#heartbeat) and on each [`owner-ask-resolved`](../references/oversee-events.md#owner-ask-resolved) line. The watch may announce an answer once. On a heartbeat, recover answered asks and unresolved Triage decisions.

1. Read `lane-mail pending --item overseer --to owner`. For an event, select its named ask alone. On a heartbeat, select all pending owner asks plus the ask IDs bound to unresolved Triage decisions or still named by holds, including closed asks. Send [independent approval tasks](../references/copilot-head-notices.md#independent-approval-tasks) through their live GitHub reconciliation.
2. Read `lane-mail events --item overseer --box to-lane` without a cursor for the other selected asks. Match a `kind=answer`, `mail_class=resolution` row to the ask by `re`. Exclude late replies.
   - For an open ask, take the latest `by=text` reply in file order unless step 3 finds a reply already bound to the decision. Leave an unsettled reply open under [communication-modes.md § Answers](../references/communication-modes.md#answers).
   - If an event's ask is absent from pending, read the original `kind=ask`, `to=owner` row with `lane-mail events --item overseer --box to-overseer`. Require the event's exact answer `id` and `by`, `answer_source=resolve`, and a `kind=resolution`, `mail_class=close` row with the same `re` and `by`, `answer_id` equal to the event's answer ID, and no `replaced_by`. Ignore an event without that binding. The bound close has already settled the mailbox. An independent approval task still takes its live GitHub route.
   - For a Triage hold whose ask is absent from pending, recover its original outbound ask and exact close from mailbox history even on a heartbeat. Follow a verified `replaced_by` to the replacement ask and confirm its source and the affected decision rows before changing their binding. Do not follow unrelated replacements. For an ordinary exact close, recover its bound answer even if no ruling exists yet. Keep missing or conflicting bindings unresolved.
   - On an unread mailbox result, report the failure and put off the affected decisions.
3. Read `.agents/skills/orch/scripts/orch-runtime state log audit --fleet` before taking a ruling. If it refuses, leave the affected decisions pending. A `ruling` whose text starts `owner-ask [ASK_ID] answer=[ANSWER_ID] ` records a settled outcome. Reuse that ruling and its answer ID. For an already-closed ask, the ruling must match the exact bound answer ID. Otherwise apply the answering gate, including [§ Outside contributions](../references/oversee-events.md#outside-contributions) for a contribution. Once the outcome stands, record the ruling under [communication-modes.md § Recording](../references/communication-modes.md#recording) with the same prefix and selected answer ID. On an unconfirmed append, read the log before closing or acting again.
4. Once the ruling stands, confirm its final notice before closing a still-open ask. Read the outbound events for an owner notice with this ask's `ref`, the recorded ruling's outcome and no `progress: true`. If none stands, send it under [communication-modes.md § Closing](../references/communication-modes.md#closing) and require the sent receipt for this ask. On a repeat refusal, confirm that the named notice meets the same tests. If the named notice belongs to another ask or is a progress update, send distinct final text that identifies this question. On an unread or unconfirmed result, report the cause and leave a still-open ask pending.
5. Once the notice is confirmed, close a still-open ask with `lane-mail resolve --item overseer --id [ASK_ID] --answer-id [ANSWER_ID]`. If close refuses, reuse the ruling and notice on the next reconciliation. An event whose exact bound close was verified in step 2 takes no close here.
   - Reconcile each bound Triage decision as [§ `triage`](../references/oversee-events.md#triage) specifies. A verified replacement moves only its verified bindings. On explicit or deadline close, complete any authorized effects and ruling before releasing that exact hold. A missing ruling calls for recovery of the bound answer, never an inferred disposition.

### Lane proposals

A lane posts each proposal as a tracker comment and reports it with a `Proposal comment:` notice.

1. Record each `Proposal comment:` notice in the fleet log: the tracker, the repository, the issue, and the comment's ID or URL.
2. Group the pending comments by tracker and by the source pull request's repository. A proposal whose source pull request has not merged waits for the next sweep.
3. For each group, launch one fresh one-shot canonical `tpm` subagent on the surface's lowest-cost model, using the surface's generated-agent call ([SKILL.md § Runtime Notes](../SKILL.md#runtime-notes)).
   - Send it the project-management skill's `workflows/proposal-sweep.md`.
   - The brief names a checkout of the source repository on this host as its worktree, the group's tracker, tracker repository and source repository, the fleet's issue IDs, and the group's comment bindings.
   - The sweep creates no carrier item and starts no lane.
   - Its analysis never runs in the overseer.
4. Capture its [single final return](../references/skill-rules.md#single-return-message), then retire it through that surface's shut-down call. Retire it on a capture failure as well.
5. Accept the return only when all of these hold:
   - It holds no other text and parses as one issue-mode audit object.
   - Its `tracker`, and for GitHub its `repository`, equal the group's.
   - Each `create` and `skip` row carries exactly one `proposal_sources[]` entry by `index`.
   - Each entry names a distinct binding of this group, and no entry points at another row.
6. On a launch, capture, parse or validation failure, stop: post no reply and record no outcome.
7. Write the accepted object with the harness file-write tool to `tmp/proposal-audit-[UTC_EPOCH].json` in the overseer's checkout, with a fresh `[UTC_EPOCH]` per group.
8. Check its rows against live fleet work. Then run the project-management skill's `workflows/audit-issues.md` as `audit-issues --analyzed tmp/proposal-audit-[UTC_EPOCH].json` under `PM_CREATE_AUTONOMY`.
9. Reply to each comment with its outcome: the created issue's ID or a one-line decline.
   - On Linear, run `.agents/skills/linear/scripts/linear.sh comments create [ISSUE_ID] --parent [COMMENT_ID] --body-file [PATH]`.
   - On GitHub, run `gh issue comment [NUMBER] --repo [OWNER/REPO] --body-file [PATH]`, with the body's first line `Proposal outcome for [COMMENT_URL]:`.
10. Record each source and its outcome in the fleet log.

### Record a lane handoff

Send a [directive](../references/oversee-lanes.md#talking-to-a-lane) asking the lane to reach its next safe point after a push, merge or pull request hold.

At that point, the lane writes `tmp/handoff-request-[ITEM].json` in its worktree using the [handoff fields](../schemas/workflow-state.md#handoff). Fill in the request below. Set `open_pr` to the current open pull request number as a JSON number, or to `null` when there is none.

```json
{"op":"record-handoff","merged":["[PR]"],"remaining":["[STEP]"],"branch":"[BRANCH]","worktree":"[WORKTREE_PATH]","open_pr":null,"traps":["[TRAP]"]}
```

```bash
.agents/skills/orch/scripts/orch-runtime op --item [ITEM] --request tmp/handoff-request-[ITEM].json
```

Require an `ok: true` reply to `record-handoff` before sending the notice or ending the session. The lane sends `lane-mail notice --item [ITEM] --file [PATH]` with a file naming the remaining work, then ends its session. Use the [`handoff` event](../references/oversee-events.md#handoff) for relaunch.

### Parking a merge wait

A hosted lane armed or queued for merge is parked: [oversee-lanes.md § Parking a merge wait](../references/oversee-lanes.md#parking-a-merge-wait).

### Talking to a lane

Answering, directing, typing into and resuming a lane: [oversee-lanes.md § Talking to a lane](../references/oversee-lanes.md#talking-to-a-lane).

## 5. Stop

Stop when the queue is empty or the user stops the fleet. An empty queue under a standing `idle` ruling from the [§ Opening question](../references/communication-modes.md#opening-question) is no stop: the watch keeps running, and the owner's later note arrives through it.

1. Run [verify.md](verify.md) once, keeping the watch's box lines.
   - A stop with due boxes open needs `ORCH_VERIFY_SCHEDULE` to name a scheduled reader that survives the stop and depends on neither this overseer nor its watch.
   - Name that schedule and its remaining boxes in the stop report and in the handoff.
   - Where the setting is unset or the reader is not confirmed to survive, name each open box and say its verification is unscheduled in the report's stop status.
2. Stop the watch, then end the follow, as [watch-delivery.md](../references/watch-delivery.md) states, so no pass reports this overseer dead and no successor resumes a stopped fleet. On a hosted fleet, stop only when `orch-runtime host list` lists no row but `available`, or name each such host.
3. Print the merge cycles.

   ```bash
   .agents/skills/orch/scripts/orch-runtime --state-dir [OVERSEE_STATE_DIR] cycle rollup
   ```

4. Prepare and deliver the stop report under [Status report](../references/communication-modes.md#status-report). Use [Save a report](../references/communication-modes.md#save-a-report) for a chat-only stop. Put only current owner decisions and actions under Owner Tasks.
5. Reapply the [takeover path check](oversee-takeover.md#1-read-the-mailbox-and-handoff).
   - Rewrite the handoff's State and Workarounds sections under [communication-modes.md § Handoff](../references/communication-modes.md#handoff).
   - Before the rewrite, lift each `standing[]` row whose end has come ([communication-modes.md § Recording](../references/communication-modes.md#recording)).
   - The handoff carries no tmux command.
6. Prepare the complete headerless body in an ignored scratch file under [communication-modes.md § Handoff](../references/communication-modes.md#handoff), then write the snapshot. On a failed write, stop and report its cause; that section names what waits for a successful one.

   ```bash
   .agents/skills/orch/scripts/orch-runtime handoff --fleet --body [BODY] --handoff [HANDOFF_PATH]
   ```

The watch's retention duty runs the retention [workflow-state.md § Recording policy](../schemas/workflow-state.md#recording-policy) states, the overseer mailbox's compaction and the scratch of `tmp/` included. Prune or compact nothing by hand.

### Succession

When the recorded controller cannot sign in or exits before answering its first brief, the fleet watch reports `overseer-walled` or `overseer-dead`. With succession enabled and an eligible successor, the watch requests a transfer with the corresponding `walled` or `dead` cause. That recovery can use an older handoff. Follow or restore the watch under [§ 4](#4-watch-and-advance). If the replacement remains pending, read [Recovery outcomes](../references/overseer-session-events.md#recovery-outcomes).

At an overseer trigger under [oversee-events.md § The overseer's own marks](../references/oversee-events.md#the-overseers-own-marks), take these steps:

At a headroom mark, hold new work and run the successor command in step 4 with `--mark headroom` before writing a handoff. Apply its reset result in step 4. If the session needs a transfer or a manual start, keep the choice and complete steps 1–3 before proceeding.

1. Wait for a safe point: finish any `merged` event, answer each lane waiting on a root answer, and collect every attached child's return.
   - Wait for each inside the current turn.
   - Claude Code uses its task list, or the measured id and status fallback, and its wait or result tools.
   - Codex, Pi and Copilot track the children they launched; Pi waits through `get_subagent_result`.
   - Where the handoff cannot wait, name every unfinished child and its known output path in the handoff's State, or say that its state and path are unknown.
2. Prepare and deliver the Markdown report under [Status report](../references/communication-modes.md#status-report), whatever `ORCH_REPORT` says. Pass `--succession` to `report write`.
   - Do not repeat a refused write during this handover.
     - Tell the user the handover has no report, give the cause from its first stderr line, put that line in the handoff, and go on.
3. Complete § 5 steps 5 and 6, including the snapshot write.
4. Save the successor's choice, or reuse the choice read at the headroom mark.
   - Name this controller's pane, and add `--mark [KIND]` (`context`, `headroom`, `rate` or `memory`) at a reported mark.
   - Read `.result.walk.answer` as § Controller start and adoption step 4 says.
   - At a headroom mark with no successor, follow [Headroom reset](#headroom-reset) for `.result.headroom_reset.action = "wait"`. For `"room"`, continue the same session and handle any other current mark. For a reply with no reset action, take the refusal path in step 7 after completing steps 1–3.

   ```bash
   .agents/skills/orch/scripts/orch-runtime successor --fleet --cwd [DIR] --predecessor [PANE] > [CHOICE_FILE]
   ```

5. Run `sync-base`.
   - For `[TRANSFER_CHOICE_FILE]`, use `[CHOICE_FILE]` for ordinary succession or `[ALT_CHOICE_FILE]` for a successor selected during a headroom wait. Compose and submit the transfer with the compare set and successor from that reply.
   - A successor that keeps the predecessor's harness adds no permission words of its own. A Claude successor takes the mode the session rows last stated, mapped onto the recorded words; the recorded posture stands only as [workflow-state.md § Controller](../schemas/workflow-state.md#controller) states. A Codex, Copilot or Pi successor keeps the recorded permission words.

   ```bash
   jq -n --slurpfile choice [TRANSFER_CHOICE_FILE] '{op:"request-transfer",cause:"live",expected:$choice[0].result.expected,successor:$choice[0].result.successor}' > [REQUEST_FILE]
   ```

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --fleet --effect-exit --request [REQUEST_FILE]
   ```

6. Read the outcome.
   - Exit 0 means the transfer is confirmed or its open intent has recorded a runner. Only a confirmed `.result.settled` publishes the successor.
   - Exit 3 is a closed failure, its note in `.result.settled.observation.note`.
   - Exit 75 leaves the intent open: read it before anything else.
   - The predecessor retires only after the successor records its first model response to the brief.
   - A readiness refusal stops the successor, leaves the predecessor in control and tells the owner once.
   - These notes hold their account out of the walk for 30 minutes, until a confirmed hand-over, or until `register --fleet` on that account: `successor-not-ready`, `successor-not-up`, `successor-unobservable`, `successor-exited`, `successor-wrong-account`, `brief-unconfirmed` and `launch-gate-refused`. Any other note holds nothing.
   - A `brief-unconfirmed` with cause `answer-unrecorded` leaves the account eligible. The successor took the brief and the separate model response wait expired.
   - A `successor-not-signed-in` holds its account the same way only when its cause is `auth-wall`: the successor's first turn met a login wall. A refusal before any window opened holds nothing, since the walk already passes over an account holding no sign-in.
   - A `successor-not-signed-in`: sign in the account it names, or exclude it, then request the transfer again.
   - A `successor-asking`: its `step` names the first-run question on the successor's screen, `folder-trust`, `bypass-consent`, or `autocompact-default`. Have the account owner or their delegate complete the step in that account's config directory before requesting the transfer again. Each request before then opens the same question. A dialog with no named step fails `successor-not-ready` with the screen it read.
   - `fallback` names why the runtime consulted the screen at the pre-brief gate. That gate can refuse the successor with its brief still unsent.
   - The successor follows the watch under [takeover § 2](oversee-takeover.md#watch-reader) and starts no second watch.

7. Handle a refusal by its key:
   - Complete steps 1–3 before reporting a manual start or recording the handoff, including when the headroom choice or recheck preceded the snapshot.
   - `succession-off`, under `AGENT_RUNTIME_CONTROLLER_SUCCESSION=off`: tell the user, under [communication-modes.md § Status report](../references/communication-modes.md#status-report), that the handoff is written and a fresh overseer session must start. At an account trigger, keep running ([oversee-events.md § Hand off a lane before it runs out](../references/oversee-events.md#hand-off-a-lane-before-it-runs-out)). At the context mark, record the handoff as the next item says.
   - A walk that answers `none`, or another refused succession: tell the user the snapshot is installed and a fresh overseer must start.
     - Record the handoff with the command the context turn-end refusal prints: a `record-overseer-ledger` `handoff` entry keeping its `handoff_file`, `session_id` and `pane_key`.
     - That record ends the context turn-end refusal for this session.
     - Read an unresolved intent before retrying.

### Headroom reset

1. Keep the standing watch follow. Hold new work and answer waiting lane questions while the account allows a turn.
2. Keep the original complete `successor` reply in `[CHOICE_FILE]` throughout the wait. Record the pane and original reset in the fleet log through [the ruling record](../references/oversee-events.md). Run the recheck from the fleet checkout.

   ```bash
   .agents/skills/orch/scripts/orch-runtime headroom-reset --fleet --choice [CHOICE_FILE]
   ```

3. For `.result.action = "pending"`, use its numeric `.result.recheck_epoch` as `[EPOCH]`. Run this one-shot timer in one additional Claude Code `Monitor` with its maximum timeout. Keep the standing follow in its original Monitor.

   ```bash
   delay=$(( [EPOCH] - $(date +%s) ))
   if [ "$delay" -gt 0 ]; then sleep "$delay" || exit; fi
   printf 'headroom-reset-tick\n'
   ```

4. On a timer tick, timer exit, or watch delivery, run the immediate recheck. Keep one reset timer at the next recheck time while the result is pending. If the timer fails, report its error and re-arm it once. If it fails again or the recheck command refuses, close the wait through step 5.
   - On watch deliveries or rechecks at or after the original reset, run the `successor` command shown in Succession step 4 with `--mark headroom` to look for an alternate. Redirect the lookup to `[ALT_CHOICE_FILE]`. Keep the original `[CHOICE_FILE]` for `headroom-reset`.
   - While the independent recheck reads pending, keep the saved choice and scheduled recheck after a refused lookup or a reply with no successor. Ignore any reset action from this lookup. If the walk answers `"lane"` with a successor, recheck the original account once more. If it still reads pending, complete Succession steps 1–3, then compose the transfer in Succession step 5 with `--slurpfile choice [ALT_CHOICE_FILE]` and submit it. Handle `"room"`, `"stop"` or a recheck refusal through the next step.
5. End the reset timer when the wait ends. For `"room"`, record continuation with the same pane and reset time, then continue in this session and apply any other current mark through its own route. For `"stop"` or a failed command, use ordinary Succession without reopening this wait. Use `--mark context` for `context-due`. For `launch-changed`, read the current controller and follow its existing recovery or takeover. A clock tick alone proves no room.
