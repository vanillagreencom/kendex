# Lane directive

Read the matching section when [lane-launch.md § Lane directive](lane-launch.md#lane-directive) cannot choose an account or launch a lane. Read § Recovery relaunch when [oversee.md § Recovery relaunch](../workflows/oversee.md#recovery-relaunch) brings back a dead, walled or handed-off lane. A refusal prints `orch-runtime: KEY field=value ...` on stderr. A launch that failed after it was recorded carries the key as its observation's `cause`. [settings.md](settings.md) holds the settings named here.

## No lane has room

The account judge is `.agents/skills/orch/scripts/orch-runtime lane pick --fleet --harness [HARNESS] --native-model [MODEL]`; `--lane [CONFIG_DIR]` judges one named account. A request with `judge_account: true` checks its named account through the same judge. Like `--lane`, it judges an account the owner excludes on its room ([settings.md](settings.md) `AGENT_RUNTIME_ACCOUNT_EXCLUDE`). The two can still answer differently:

- The launch charges the candidate on the projection. The `--lane` flag does so only with `--projected`, as shown in [oversee.md § Caller steps](../workflows/oversee.md#caller-steps) step 3.
- The launch judges on the host the request names, and the pick on the fleet's.
- The launch leaves out the charge of the lane it replaces; the pick does only with `--replaces [ITEM_KEY]`.

Read `.result.answer`:

- `lane` names the account in `.result.record.config_dir`.
- `unjudged` is never a verdict: repair what `.result.record.cause` names.
- `cloud-repo-unset` is a cloud-session account with no access to this checkout's repository under `ORCH_LANE_CLOUD_REPOS`.
- Any other answer refuses; on a walled one, read the roster.

An `account-walled` refusal reports `pct`, the percentage for the named `bucket`, and `resets-at`, when that window resets. The percentage can come from a usage reading or a recorded harness limit. `projected-headroom` is the room left after the launch's projected charges. When the numeric window comparison refuses the launch, `judged-pct` is the percentage that met or exceeded `max-pct`, the effective bound. `judged-pct=none` means a separate rule, such as a provider refusal, decided. `AGENT_RUNTIME_ACCOUNT_MAX_PCT` sets the launch bound and defaults to 95.

The 5-hour window is no wall for a running lane. For a start, on any account, the harness's own session-limit report on a lane holds the account's 5-hour window spent until its reset. A refusal on the 5-hour window names the `session` bucket and its `resets_at` in `projected_window`. A start is judged on the 5-hour window as on the plan windows wherever the reading carries one, including a lane-host provider row's in either form [lane-host.md § Accounts rows](../schemas/lane-host.md#accounts-rows) gives:

- One lane's hour of burn must leave the 5-hour window under the bound.
- A reading older than one lane at its burn takes to spend the room a window shows below the bound admits no start until a fresh reading. An account that would otherwise read `room` reads `unmeasured`, its `detail` starting `usage-stale`; a refused account keeps its own verdict. A provider row's age is its `observed-age`; a provider row with none is judged on its figures, whatever their age.

```bash
.agents/skills/orch/scripts/orch-runtime lane roster
```

Wait only for an account over the threshold whose `status` is `ok`. Answer any other status as the table says, and report it to the operator:

| Status | Remedy |
|---|---|
| `expired` | Log in again, or run the command `detail` names. |
| `plan_ended` | Never wait on it: it has no reset. |
| `rate_limited` | Where `headroom_pct` is null, launch on another account. Never log in again. |
| `unreachable`, `refused` | Launch on another account. Never log in again. |
| `no_credentials`, `no_usage_data` | Report it; launch on another account. |
| `error` | Repair the step `detail` names. |

- Only the owner brings a `plan_ended` account back, by restoring the plan or the access, or by taking the account out of the fleet.
- A Claude account's `error` for a missing OAuth client id needs `AGENT_RUNTIME_CLAUDE_CLIENT_ID`, set once per host.

The judge can still refuse an account with roster room on its `projected_headroom_pct`, which charges each fleet lane live on the account. Wait for a lane on that account to close, or launch on another account.

An account whose roster line reads `verdict=room` can still refuse a model: its `walled_models=` field names each model window at or past the bound. The judge refuses a lane on a named model and a lane that names no model there. Wait for that window's reset, or launch on another account. [oversee-events.md § `account`](oversee-events.md#account) says what the field names.

A Codex account past its plan windows can still have room on its credits. A walled one reopens at `binding_resets_at`.

### Pi picks

The judge reads a Pi pick on a `github-copilot/` model on the Copilot pool, from the lane host's `accounts` row for the Pi root ([lane-host.md § Accounts rows](../schemas/lane-host.md#accounts-rows)). Run `orch-runtime lane pick --fleet --harness pi --native-model [MODEL] --lane [PI_ROOT]`.

- An `unmeasured` answer whose `refusal.cause` is `provider-unmeasured` means no reading measured the pool. Never wait it out. Repair the provider's read, whose row `orch-runtime lane roster` shows, or state the pool in `AGENT_RUNTIME_COPILOT_POOL`.
- A walled pool reopens at its `binding_resets_at`. A walled stated pool moves only when the owner restates it: report it to the operator.

For a Pi pick on another model:

- A Pi pick on a `pi-claude/` model is a Claude pick on the Claude seats.
- A Pi pick on an `anthropic/` model spends an API-credit grant; a refused grant (`cause=api-credit`) has no retry time, and a local host reads no API credit.
- An `unmeasured` answer with no `refusal` is a model whose provider nothing bills: launch on a model of a billed provider.

## Lane preference

`ORCH_LANE_PREFERENCE` lists `harness[@host]:model:effort` entries in order, under the grammar of [kendex.settings.toml.example](../kendex.settings.toml.example). The walk, `.agents/skills/orch/scripts/orch-runtime lane walk --fleet`, judges each entry's account and takes the first entry the judge gives an account. An entry with `@host` is judged on that host; one without it on `ORCH_LANE_HOST`.

Use `codex:standard:high` or `copilot:standard:high` to request the standard model. The walk judges account room for a compatible project model-class override or the class table's preferred model. It skips an entry with an incompatible override as `incompatible-class-override`. With an older kendex that lacks selector hints, the walk still skips these entries as `class-unverified`.

| Option | Use |
|---|---|
| `--lane [DIR]` | Judge every entry on one account, a directory or a listed alias. |
| `--replaces [ITEM_KEY]` | On a relaunch: leave that lane's charge out, take no cloud session, and judge an account whose usage read is refused (`rate_limited`) and whose kept figure would leave room `unmeasured`. |
| `--source-harness [HARNESS]`, `--source-flags [WORDS]` | Pass over an entry whose harness cannot carry the asking session's permission posture. |

Read `.result.answer`:

- `lane`: the launch request takes `.result.chosen`.
- `none`: every entry was passed over. No reset answers the entries `.result.unread` names: repair the readings they name.
- `held`: the final, `:last` entry is a last choice, and an earlier entry had room or was unread (`.result.room`). Wait as § No lane has room says.

The request carries the chosen `harness`, `model`, `effort` and `account`, the `class` with its `class_reason`, and the entry's `host` where it is not `local`. A request naming neither `account` nor `model` runs the harness's default.

## Launch gate

The runtime judges a launch request in one transition before it writes anything; the transition's effect then prepares and opens the lane.

### Before anything is written

A transition refusal exits 1 with `ok: false` and records nothing. Fix what the key and its fields name, then send the request again. These keys need more:

- `obligation-conflict`: report the contradiction to root (§ Obligation lineage). Never rewrite the binding.
- `lane-live`, `harness-live`, `harness-unreadable`: end the lane first (§ Recovery relaunch). A launch never starts a second session beside one.
- `launch-blocked`, `launch-blocked-unread`, `overseer-unjudged`, `cap-unreadable`: never launch around it. A lane whose brief changes no repository file launches `read_only` beside its item's launch blockers ([§ A read-only launch](#a-read-only-launch)).
- `overseer-foreign`: launch from that repository's fleet, or list it in `ORCH_CONNECTED_REPOS`, as `route` says.
- `item-foreign`: file it in its own tracker and follow `route` and [peer-mail.md](peer-mail.md#addressing).
- `item-ineligible`: leave an issue bound to an owner ask for the owner (`cause=owner-ask`). For a container, select its eligible children.
- `launch-overlap` lists the shared files and their holders. Launch once those holds clear or name shared paths in `in_scope` under [lane-launch.md § Shared files](lane-launch.md#shared-files). See [§ Recovery relaunch](#recovery-relaunch) for recorded scope.
- `fleet-watch-version-mismatch` or `fleet-watch-version-unreadable`: the fleet cannot confirm that the live watch uses this command's runtime. Finish replacing the watch or stop it before retrying launch or path admission. Drain old operator commands before deploying the new writer.
- For `watch-claim-unreadable`, including a live claim with `cause=start-missing`, report the claim to the overseer because the runtime cannot stop a watch whose process identity it cannot confirm.
- `join-unreachable`: the holder is hosted or a cloud session, which no join reaches.
  - A hosted lane that carries the launch's blockers refuses with no branch read, naming them as `blockers`. Retry a standalone launch once Linear clears those blockers.
  - A hosted lane that holds a shared path always refuses, naming the held path as `file`. The refusal says whether its head commit, read on its host and compared by GitHub with the repository's default branch, changes a shared path.
  - A head that changes a shared path refuses with `item`, `file`, `holder` and `route`.
  - Any other refusal adds `branch`, `unknown` where the head itself was unread, and `cause`. `worktree-unproved` is a head that changes none of the launch's paths. A cloud session's head is never read by the launch gate.
  - For a shared path, judge a published holder's hunks under [oversee.md § 2 step 3](../workflows/oversee.md#2-select-work). Where the work can share the path, retry a standalone launch with that path in `in_scope` under [lane-launch.md § Shared files](lane-launch.md#shared-files). For a hold that still stands, retry once the holder releases the path.
- `read-only-unconfined`: nothing can hold the lane to changing no file, as `cause` names: a cloud session (`cloud`), or a harness this machine cannot confine. Launch it here on a harness the confinement holds, or on an ssh host. A first launch or one over a `done` record may instead omit `read_only`. See [§ Recovery relaunch](#recovery-relaunch) for an existing lane.
- `linked-seat`: the Codex home the launch uses holds a link leading outside its grants. Repair the link `path` names, or launch on another account. A relaunch leaves the existing lane running.
- `join-confined`: the carrier's confinement bars the join. Retry a standalone launch once Linear clears the launch blockers, or retry the join if the carrier becomes eligible under [§ A joined launch](#a-joined-launch). For `confinement-unproved`, wait for the carrier's launch to report its confinement before retrying the join.
- `join-unsent`: repair the eligible carrier's mailbox and retry. For a standalone launch, wait for Linear to clear the launch blockers.
- `join-tier-narrower`: the combined paths need a wider tier than the carrier's recorded tier. Retry a standalone launch once Linear clears the launch blockers.
- `tier-narrower`: brief the judged cycle.
- `lane-repo-conflict`: leave `repo` out of the `admit-paths` request; the lane's own is judged.
- `launch-class-missing`: name both `class` and `class_reason`, under [skill-rules.md § Model class](skill-rules.md#model-class). A relaunch naming neither keeps the record's.
- `launch-class-missed`: launch at `standard` or above.
- `launch-model-missing`, `launch-effort-missing`: name the model and effort the account was judged on.
- `permission-unrepresentable`: name a spelling the harness takes, or leave `permission` out to run the `AGENT_RUNTIME_LAUNCH_PERMISSION` posture.
- `account-spent`, `account-walled`, `account-reserved`, `account-retired`, `account-unmeasured`, `account-excluded`, `account-unjudged`: read the answer as § No lane has room does. Then choose another account, never the same one, through [oversee.md § Caller steps](../workflows/oversee.md#caller-steps) step 3.
- `cap-reached`: § Caps.

### A joined launch

A first launch can join a live lane of the same repository before that lane's review when that lane alone carries every launch blocker. An eligible join can include paths held by its carrier. Across worktrees the carrier must be unconfined. For overlap alone, use [Shared files](lane-launch.md#shared-files). The reply's `op` is `joined`. Nothing is launched and no slot is charged. The brief reaches the holder's mailbox after the holder's widened `Admitted paths:` line where the holder's record renders one ([§ Brief file](#brief-file) item 1). [skill-rules.md § Single-PR bundles](skill-rules.md#single-pr-bundles) routes the brief before the holder starts the item. A holder that opened with no admitted set stays unbounded: its record keeps that fact (`unbounded`) through every later join, added path and relaunch, so neither a directive nor a relaunch brief carries the line.

The carried row records the joined item's share of the hold as described in [workflow-state.md § Lane records](../schemas/workflow-state.md#lane-records). An `admit-paths` addition by the carrier preserves the carried item's ownership of that path or `in_scope` entry. A release that would take a shared entry refuses `admit-narrow-joined-paths`.

A joined item the holder has not started goes back to the launch queue with one request:

1. The lane confirms by [mailbox notice](skill-rules.md#lane-mail) that no commit, active dev round or pull request of its holds the item's work.
2. After the confirmation, the overseer writes `{"item": "[HOLDER_KEY]", "unjoin": "[ITEM_KEY]"}` and runs `orch-runtime admit --fleet --request [REQUEST_FILE]` ([lane-launch.md § Shared files](lane-launch.md#shared-files)).
3. The runtime removes the item's carried row under the launch lock. It removes each path and `in_scope` entry the carrier and any remaining items no longer hold. It restores releases that the remaining hold still covers and no owner still lifts. It tells the holder's mailbox `unjoined item=[ITEM_KEY] holder=[HOLDER_KEY]`, followed by the holder's narrowed `Admitted paths:` line where its record renders one. A send that does not land refuses `unjoin-unsent` and writes nothing.
4. Where [oversee.md § Caller steps](../workflows/oversee.md#caller-steps) step 4 created the item's worktree for the joined launch, remove it: `.agents/skills/worktree/scripts/worktree remove [ITEM_KEY]`. That claim is unused, and its next dispatch's `worktree create` would otherwise exit 75 and skip the item. A refused removal names what holds the worktree: report it.
5. The queue's read no longer skips the item, so its next launch is judged as a first launch. The item can rejoin if that lane still carries every blocker and remains eligible.

`admit-unjoin` refuses, writing nothing, with `cause`:

- `not-carried`, `lane-missing`, or `mixed-request` (a request naming anything beside `item`, `repo` and `unjoin`).
- `paths-unattributed`, naming as `row` a carried row with no `paths`, the item's or another's. No unjoin runs on the holder while that row stands.
- `blocks-carried`, naming as `blocked` the holder's own item or a carried item whose launch blockers name the item. Where `blocked` is a carried item, hand that item back first; where it is the holder's own, wait for the holder to land both.

A staying item's blocker read that cannot finish refuses `launch-blocked-unread`, naming that item, and writes nothing. Retry the unjoin once the tracker read succeeds.

### A read-only launch

Name `read_only: true` for a lane whose brief changes no repository file, such as a plan or a tracker-comment lane.

- On this machine, a read-only lane's confinement binds its checkout and its common git folder read-only, with write access to the checkout's `tmp`.
- On an ssh host, a request with `read_only: true` or a read-only fleet record puts the worktree path in `lane-read-only` in the worktree's git directory. `record-push` then refuses `push-read-only` in every mode that pushes.
  - On a standing writing lane, the fleet record stays writing and keeps its touched paths.
  - The turn-end check reads the record. A regular record holding bytes lets a bound Codex reader stop while the item's restack or validation remains open for its writer.
  - A writing launch on that host puts the record empty, which holds nothing.
  - A put that fails or never answers refuses the launch before the harness starts.
  - The hold is advisory: it stops neither a direct `git push` nor the `record-push` of a consumer whose committed orch render reads no record.
- A cloud session refuses `read-only-unconfined`.
- Its first launch is not judged on its item's launch blockers, or a container ancestor's: it starts beside them. The item's writing launch still waits for them.
- Its first launch judges an empty touched set: it meets no holder, and its record holds no path.
- The tier is still judged over the paths the item, brief and request supply, including any change-scope paths in the requested range. Inferred Rust test companions apply only to writing launches ([lane-launch.md § Shared files](lane-launch.md#shared-files)).
- A read-only lane takes no join on either side. A launch sharing a path with it passes it, and one whose launch blockers it alone carries refuses `launch-blocked`. A read-only launch opens its own lane beside a lane carrying its blockers.
- To give the same lane writing access, explicitly send `read_only: false` in its relaunch request (§ Recovery relaunch). Once the writing relaunch starts, the lane can publish commits already on its branch. A launch over a `done` record takes its request's setting.

### After the lane is recorded `preparing`

The effect's refusal settles the launch intent `failed` and records the lane `stopped`, with the key as the observation's `cause`. Under `--effect-exit` the reply's `settled` intent carries that observation; `.agents/skills/orch/scripts/orch-runtime state inspect --fleet` shows it.

- Fix what it names before retrying.
- If a failed cloud launch leaves an item worktree claim, resolve that claim with its owner before sending the request again.

These causes need more:

- `bypass-refused`: the account's owner removes the recorded `skipDangerousModePermissionPrompt: false`, or the lane launches without the bypass word.
- `harness-binary-missing`: install the harness, or name it in `AGENT_RUNTIME_HARNESS_BINARIES` as `harness=/absolute/path`.
- `permission-mismatch`: drop the bypass word, or name a narrower one.
- `home-relative`, `no-context-reader`: [copilot-runtime.md § Account setup](copilot-runtime.md#account-setup). Repair what `file` names.
- `tmux-session-unresolved`, `tmux-session-missing`, `tmux-server-absent`, `tmux-server-unstarted`, `tmux-socket-dir-unsafe`, `tmux-socket-dir-unmade`: § Tmux session.
- `session-owned-elsewhere`, `session-store-unreadable`: the same request meets the same refusal. Repair the store, or report the session to the operator.
- `tree-unrebased` means guarded reuse refused the tree before writing a brief or starting a harness. `item` and `head` identify the tree. If the launch could not read the head, `head` is `unread` and `detail` gives the cause.
  - A hosted lane's `create_stderr` can retain the `worktree-reuse-unrebased` notice and its explanation from `create`. If the notice is absent, including when `wait` first reports `tree=unrebased`, inspect the worktree on the lane's host. Use the lane's `mail_root` as `[TREE]`, or get the path with `.agents/skills/worktree/scripts/worktree path [ITEM_KEY]` from the host checkout. Run `git -C [TREE] status` and check the pending restack marker below. Use these same checks for a local lane.
  - To find `[BRANCH]`, run `.agents/skills/orch/scripts/orch-runtime --state-dir [STATE_DIR] state inspect --item [ITEM_KEY]` from `[TREE]` and read `result.state.branch`. Use the lane's own state directory for `[STATE_DIR]`, which is `[TREE]/tmp` on an SSH host.
  - Repair the tree on the lane's host, then send the request again.

    | Cause | Repair |
    |---|---|
    | Pending restack (`reason=pending-restack` or `git -C [TREE] config --worktree --get kendex-restack.pending` returns `true`) | Follow the pending restack steps below. |
    | The rebase or replay conflicted and was aborted. A clean tree on the item's branch indicates this cause, except for a pending restack or the published-head case below. | Use the restack command printed by worktree, or run `.agents/skills/worktree/scripts/worktree create [ITEM_KEY] --restack` for rebase and add `--replay` for cherry-pick replay. Resolve and stage the conflicting files, then run `.agents/skills/worktree/scripts/worktree restack continue [ITEM_KEY]`. |
    | Uncommitted work on an attached HEAD without the base | Commit the edits in the same tree. |
    | Detached HEAD without the base, with or without uncommitted work | Save and integrate the detached work using the steps below. |
    | A clean tree at its published head, under a consumer worktree package that predates `--keep-published` | Refresh the consumer's render so its worktree package takes `--keep-published`. This keeps the published head so the tree can be removed after the merge. |

  - Before a repair step reattaches detached HEAD, save the tip on an unused local recovery branch with `git -C [TREE] branch [RECOVERY_BRANCH] HEAD`. This saves the commit even with a conflicted index and leaves the index and files in place.
  - With a pending restack, use Git's status to choose the recovery:
    - If Git shows a paused rebase or cherry-pick, resolve and stage the conflicting files. Run `.agents/skills/worktree/scripts/worktree restack continue [ITEM_KEY]`.
    - If Git's operation ended, read `kendex-restack.branch` and `kendex-restack.originalHead` with `git -C [TREE] config --worktree --get`. If the recorded branch moved, keep all work in place and report the state and any `worktree-restack-orphan-moved` refusal to the operator. If the branch is still at the original commit, save any detached tip as above before running `.agents/skills/worktree/scripts/worktree restack abort [ITEM_KEY]` to recover the branch and clear the marker.
    - If Git refuses to reattach after a quit, preserve and stage the paths it names before retrying guarded abort. After abort succeeds, review the saved work and integrate any missing resolutions into the item branch before retrying the launch.
  - To reattach detached HEAD without a pending restack, save the tip as above. If the tree has edits, switch to `[RECOVERY_BRANCH]` and commit them there. Switch to `[BRANCH]` in the same tree and integrate the lane's commits from the recovery branch, for example by cherry-picking those commits in order. Finish any conflicts before retrying the launch.
- `linked-seat`: the Codex home the terminal server gives the lane holds a link leading outside its grants. Repair the link `path` names, or name another account.
- `grant-program-unheld`: the lane cannot keep a program read-only at the link or folder `path` names. For a skill in the controller's checkout, launch the lane in a linked worktree. For a Pi, Codex or Copilot npm package found on `PATH`, remove the write grant on the folder inside the package or replace the link `path` names.
- `launch-unconfined`: this computer refuses a lane outside the wrapper. Repair what `fix` names, or launch on a harness or account that runs inside. Never change the setting to get the lane started.
- `lane-gh-token-missing`: this host keeps no one-repository GitHub token for the lane's repository, as `repo`, `path` and `detail` name. Send the Jarvis session a notice asking the host's owner to enroll that repository in the host's Fleet token renewer, or, on a host that runs no renewer, to provide the renewer [README § Setup](../README.md#setup) requires. Then send the request again. Never launch the lane unconfined, on this host or another, to get around it. A `detail` of `no-runtime-dir` instead names this launch's own runtime folder to repair.
- `repo-unresolved`: the launch could not establish the lane's repository, as `detail` names.
  - Where neither the record nor the fleet's checkout names one, name it as the request's `repo`.
  - On `checkout-unread`, repair what `error` names in the checkout `path` names.
  - On `checkout-names-another`, the request named no `repo`, and the lane's checkout's origin names `checkout_repo`, another repository than the fleet's checkout's origin names. The lane's own git configuration may have changed it. Restore the checkout's origin, or report the lane to the operator. Name `checkout_repo` as the request's `repo` only where the lane's item works in that repository.

### Harness gate

The harness gate (agent-runtime `effects/prepare/gate.rs`) admits only a lane whose compaction is off and whose turns its hooks record. A `cause` from it is repaired as the lane's harness says; a hosted Pi or Copilot lane meets the gate on the host's own files:

- Pi: [pi-runtime.md § Lane mailbox wake (Pi)](pi-runtime.md#lane-mailbox-wake-pi).
  - Pi needs automatic compaction off in its settings, no project setting turning it on, and an installed pi-hooks carrier that supplies `context_window` and wakes on mail.
  - Its causes are `compaction-on`, `pi-settings-unreadable`, `pi-carrier-unreadable`, `pi-carrier-unresolved`, `pi-selection-unresolved`, `pi-mail-wake-missing`, `pi-mail-wake-off` and `unsupported-for-oversee harness=pi`.
  - After the repair, send the item's `launch-lane` request again, as `retry=launch-lane` says.
- Copilot: [copilot-runtime.md § Account setup](copilot-runtime.md#account-setup). Install the three lane-mail hooks through kendex, switch them back on, or repair kendex.
- `host-pi-claude-seat`: launch the Pi lane locally, or on a `github-copilot/` or `anthropic/` model.
- `home-unresolved`: name the account.

### Hosted launch

A launch record that the provider's `create` did not leave whole (`marker-failed`, `host-gitfile-unread`, `host-gitfile-invalid`, `host-runtime-unbuilt`): report it to the provider's owner.

A provider step that gave no answer holds the launch open, with a `note` ending `-unknown`. The provider may hold the item's worktree.

- A repeated launch request reconciles the open launch.
- To start a fresh one, close the held launch through [lane-reach.md § Lane close](lane-reach.md#lane-close) and confirm the sandbox is gone.
- See [§ Caps](#caps) for when a sandbox the provider acknowledged holds a slot.
- If create refuses before acknowledging the sandbox, check its ownership with the provider before retrying.

### Cloud launch

A cloud launch held as `cloud-create-unknown`, `worktree-create-unknown` or `worktree-push-unknown` has no process left to answer it, and its intent stays open.

- Read it with `orch-runtime state inspect --fleet`.
- Where its observation or `CloudCreate` phase carries `answer_by`, wait until that time, then check claude.ai/code for a session on the item's branch.
- Check again immediately before relaunching the item.
- A close that answers `intent-open` leaves the launch standing: wait for its owner to end and reconcile it, and do not launch beside it.
- Settle the lane with the runtime close, which supersedes the held launch:

  ```json
  {"op": "close-owned-resources", "item": "[ITEM_KEY]", "terminal": {"verdict": "[completed|canceled]", "source": "[SOURCE]"}}
  ```

  Use `terminal` where the item is finished. To relaunch it, use the `no_landing` ground of § Recovery relaunch.

## Brief file

- Write the brief with the harness's file tool under the checkout's `tmp/`, and name its absolute path as the request's `brief_file`.
- Keep the file until the launch settles.
- A launch with no `brief_file` starts the lane on the start workflow for its item, which continues from the item's handoff record.

The brief opens the lane's workflow, `/orch start [ITEM]` or the tier's verb, in the form its harness takes ([lane-launch.md § Lane directive](lane-launch.md#lane-directive)). A first launch or a read-only lane taking writing admission reads the tier from the brief's verb or its one `item-tier` line. An ordinary relaunch keeps the recorded tier.

The launch closes a local or hosted lane's brief with these, in order:

1. The `Admitted paths:` line carries the writing lane's physical checkout paths as JSON. The presence of `touched_excluded` selects an object with `include` and `exclude` arrays, even when either is empty. Without `touched_excluded`, the line gives an array of admitted checkout paths. A release starts by excluding both spellings of a skill path. Granting one spelling again lifts its physical exclusion. A record marked `unbounded` ([§ A joined launch](#a-joined-launch)) or `read_only` ([lane-launch.md § Shared files](lane-launch.md#shared-files)) omits the line.
2. The unattended words.
3. The lane mailbox monitor's arm line, for Claude Code and Copilot CLI ([watch-delivery.md § Lane mailbox monitor](watch-delivery.md#lane-mailbox-monitor)).
4. The output-mode sentence of [skill-rules.md § Lane Output](skill-rules.md#lane-output).

A cloud launch's brief takes the cloud session words in place of the unattended words.

## Obligation lineage

The root launch or continuity directive supplies the item's original obligation and its accepted parent mapping: the object of [workflow-state.md § Oversee state](../schemas/workflow-state.md#oversee-state) `lanes[].obligation`. Carry it as the `launch-lane` request's `obligation`.

- A record that binds none takes the stated object. A request naming none keeps the record's binding.
- A first launch naming `repo` and no `obligation` records the item as its own parent: a fresh item.
- A record with no accepted mapping stays unknown. Never reconstruct one from a title, a current parent or the checkout's repository.
- A surface-2 record carries the binding as [lane-launch.md § Lane record](lane-launch.md#lane-record) writes it.

Keep the binding through same-item launches, retries, relaunches, park and resume, account or model recovery, and context handoff. Reparenting does not rewrite the original parent. A replacement item names its predecessor's complete object as its launch request's `obligation`, or in its surface-2 record; its own item key stays separate. A cross-fleet transfer carries its accepted mapping where no retained record reaches the successor. Report a contradiction to root; never rewrite a known binding. A separate obligation needs a new tracker item or an explicit root disposition.

## Caps

The transition counts its cap before it writes anything. A `claude-cloud` request counts against `ORCH_OVERSEER_CLOUD_LANES`; every other kind, a cloud session's landing lane included, counts against `ORCH_OVERSEER_LANES`. No cap bounds the lanes on one account. The reply's `admission` lists each charge with its `reason`. A relaunch leaves its own record's charge out, so it replaces the lane it holds.

A stopped hosted lane still charges for a live or unreadable harness or wake identity, or a standing reservation. Its kept sandbox alone holds no place, regardless of the provider's power state. The sandbox stays marked as kept in the lane record.

- `cap-reached`: the refusal's `charges` field lists each charged lane with its reason. Send the request again once a lane that cap counts releases its place. Write no counting loop.
- `cap-unreadable`: fix the source it names; never launch around it.

A request's `over_cap` admits one deliberate launch past its cap; the record keeps the word.

## Tmux session

Every lane window opens in one session on the fleet's tmux server. The launch uses `AGENT_RUNTIME_TMUX_SESSION` when set, then falls back to the fleet state's `tmux.session`. A confirmed controller start or lane launch fills an absent `tmux.session` and preserves an existing value.

- An ordinary launch on the controller record's `server_socket` or an explicit recovery there can start a server after a restart. It first makes the socket's directory, mode `0700`, where it is gone.
- A fresh local launch from another socket follows the controller's recorded tmux socket, PID and start. This includes a stopped first attempt with no confirmed worker. An absent server refuses `tmux-server-absent`. A live server can have the fleet session made in it after the server verifies its own identity. A changed identity refuses `server-replaced`, an incomplete binding refuses `controller-tmux-reach-unread`, and an older client without the no-start flag refuses `tmux-client-no-start-unsupported`.
- Under a Herdr controller, a fresh local launch opens on the newest retained departed server ([workflow-state.md § Oversee state](../schemas/workflow-state.md#oversee-state) `lane_tmux_servers`) that still stands, and may make the fleet session there. One that ended is passed over. With none standing, the launch uses its own socket as any other socket. A retained server that cannot be read refuses with that read's cause.
- An established local lane relaunch uses its last confirmed endpoint. Older records without a socket resolve the confirmed PID and any recorded start first against the retained `lane_tmux_servers` endpoints, where a match keeps to its saved socket, then among the controller's and caller's sockets. A prior confirmation whose endpoint cannot be read refuses with the exact cause, or `lane-tmux-reach-unread` where the identity itself is incomplete.
- A server that stands on the controller record's `server_socket` without the session, as a user's tmux service starts one at boot, gets the session made in it, and the launch goes on. The server's other sessions and its `exit-empty` option stay as they were.
- On any other socket, such as a caller's own `$TMUX`, a launch where no server listens refuses `tmux-server-absent`.
- The server runs as its own job, a user unit or a `setsid` group, recorded in `tmux-server.runner` beside the fleet state, with its stderr in `tmux-server.err`. Stopping the caller does not end it, and an OOM kill in one pane does not end the unit. It ends with its last session.
- A socket directory that is not this user's, or that group or others may write in, refuses `tmux-socket-dir-unsafe`. One it cannot make refuses `tmux-socket-dir-unmade`.
- A launch that resolves no session refuses `tmux-session-unresolved`.
- On any other socket, a server that stands without the session refuses `tmux-session-missing`: set `AGENT_RUNTIME_TMUX_SESSION`, or create that session.
- A relaunch resolves its launch's server and session before its close, so each refusal here leaves the lane as it stood. A rerun for a lane an earlier relaunch closed sends no close, and its launch's refusal here is `launch-failed` naming that close ([§ Recovery relaunch](#recovery-relaunch)).
- A stderr file the start cannot empty, a start the launcher refused, a server that exits, or one that never answers within `AGENT_RUNTIME_TMUX_VERIFY_SECS` refuses `tmux-server-unstarted`.
  - `launch` is the launcher's answer (`refused`, `started` or `unanswered`), `exited` where the server ended before it answered, or `unrun` where the stderr file could not be written.
  - `runner` is the launcher's line, or its cause where it refused or did not answer.
  - `cause` is the server's last stderr line, else the last tmux error, else `unanswered`.
  - A lane's observation has `cause: tmux-server-unstarted`, with the refusal's own cause in `detail`.
  - A controller start's observation has `note: tmux-server-unstarted`, with `launch`, `runner` and `cause` under `fields`. `controller-resume-failed` prints that `cause`.

## Recovery relaunch

When a finished phase leaves the item open and the next phase needs a fresh launch, use the [`ended` close](lane-reach.md#stated-grounds). For example, close a finished read-only phase before launching a writing phase.

When a due resume and new work compete for a worker place, use [oversee.md § 2 step 3](../workflows/oversee.md#2-select-work) before composing the relaunch. The heartbeat checks the resume's launch blockers, including its ancestors. Its priority verdict is provisional: it does not release a hold, close a session or change the locked launch checks.

For a local lane whose session has ended, run the relaunch from the checkout with the item alone:

```bash
.agents/skills/orch/scripts/orch-runtime lane relaunch --fleet [ITEM_KEY]
```

- It runs steps 2 and 3 below from the record: the close, then the launch on the record's own account and the start brief.
  - Where no handoff record stands for the item, the start brief closes with one sentence: the last session ended without a handoff, so before the next step the worker reads its worktree's Git state and the branch's remote head, settles the last command it saw no result for, and restarts any wait it held.
  - A standing handoff record leaves the sentence out.
- Before the close, it judges the record's account with the launch's judge, with the lane's own charge left out, as the runtime's own read rather than a person's named one.
  - An account the owner excludes ([settings.md](settings.md) `AGENT_RUNTIME_ACCOUNT_EXCLUDE`) refuses `account-excluded`.
  - Any other account is admitted as the launch would admit it.
- The common recovery composer also reads the fleet decision for a Linear lane before it prepares the close. It carries the [approved Triage scope](lane-launch.md#lane-directive) into the replacement's brief. An unread or inconsistent binding refuses preparation. Locked launch checks the brief against the fleet decision again.
- The close and launch resolve the lane's established endpoint. A lane last confirmed on the controller's recorded socket can recover there after its old server's end is proved. Recovery verifies the current controller's exact server or the server started by the fleet's own job, and the launch keeps the identity verified before the close. A predecessor whose end cannot be proved refuses `restart-predecessor-unproven`.
- Exit 0 prints `resumed item=[ITEM_KEY] route=resume|fresh account=[DIR|-]`.
- A failed close prints `close-failed` on stderr at exit 3, and an open one `close-unconfirmed` at exit 75. Nothing is launched after either.
- A failed launch prints `launch-failed` at exit 3, and an open one `launch-unconfirmed` at exit 75. Both name the close's intent as `close=[ID]`. A launch refused after the close is `launch-failed` with `refusal=[KEY] ...`.
- After `launch-failed`, the lane reads `stopped` with `restart_closed`. A rerun of the relaunch sends the launch alone, and its lines name that close as `close=[ID]`. `jarvis-session resume` reruns it for each such lane.
- After `launch-unconfirmed`, the lane reads `preparing` until the launch's reconcile settles it. A reconcile that settles the launch failed leaves it `stopped` with `restart_closed`.
- Every refusal at exit 1 closes nothing. The keys are `server-socket-unrecorded`, `lane-missing`, `lane-hosted`, `lane-live` where the lane's session still runs, `handoff-unreadable` where a place the item's handoff is read from cannot be read, `harness-unreadable`, `harness-unrecorded`, `checkout-unrecorded`, `checkout-registration`, `relaunch-unprepared cause=[CAUSE]`, the account refusals [§ Before anything is written](#before-anything-is-written) lists, the launch's admission refusals, its server and session refusals in [§ Tmux session](#tmux-session) where its close is still to send, and the close's holder refusals `launch-overlap`, `holder-unreadable` and `touched-unreadable`.

Compose the steps below by hand to change the harness, account or brief, to supply a recovery close reason from step 2, for a lane whose session still runs, which step 2's `no_landing` close ends, or for a hosted lane. A relaunch sends the item's `launch-lane` request again over its standing record, from the checkout the launch ran from.

1. End the lane. The record must not be in flight, and no recorded harness or detached turn may still run. End it through its own close-out, [lane-reach.md § Mail the wake cannot deliver](lane-reach.md#mail-the-wake-cannot-deliver), or the runtime close in step 2.
2. Where the lane still stands, run the runtime close. It retires the attempt and keeps the item's work, the worktree and its validation runs among it, and a hosted lane's sandbox stands after it (§ Resume or fresh). Write the request with the harness file tool:

   ```json
   {"op": "close-owned-resources", "item": "[ITEM_KEY]", "no_landing": {"reason": "[RECOVERY_REASON]", "source": "overseer"}}
   ```

   Use `restart-recovery` after a handoff or when the session has ended. On the usage limit, sign-in, model switch or provider stop route, use `usage-limit`, `auth-wall`, `model-switch` or `provider-stop` respectively.

   With any other `no_landing.reason`, the runtime skips the holder check before closing. If that close confirms and the relaunch is refused, the lane stays `stopped`.

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --fleet --effect-exit --request [REQUEST_FILE]
   ```

   - Exit 0 is a confirmed stop.
   - Exit 3 is a failed close, its cause in the observation.
   - Exit 75 is a close still open; a repeat of the same request settles it.
   - The close stops the harness only on proof that it is idle or gone: a working lane fails `not-idle`.
   - A lane holding an unanswered ask fails `ask-unanswered` while its harness runs: answer the ask ([lane-reach.md § Asks and mailboxes](lane-reach.md#asks-and-mailboxes)).
   - Add `"interrupt": true` inside `no_landing` only for an unusable session, as after a model switch; it waives only the idle proof.
   - An open close lists what still stands in its observation's `remaining`.
   - A `pane` row marked `unaddressable: true` names a pane with no tmux server: find it with `tmux list-panes -a`, end what it runs by hand, and report the open intent to the operator.

3. Compose the relaunch request from the record, and send it as § Launch gate's request is sent:

| Field | Value |
|---|---|
| `item`, `harness`, `tracker`, `repo`, `model`, `effort`, `permission` | The record's, or the replacement's choice. |
| `mail_root` | The record's; a hosted record's `checkout`. |
| `host`, `kind` | Together, where the replacement runs where the record's lane ran. |
| `account` | The account `lane walk --fleet --replaces [ITEM_KEY]` or `lane pick --fleet --replaces [ITEM_KEY]` chose. |
| `class`, `class_reason` | Both, or neither to keep the record's. |
| `refresh` | `true` for a refresh lane. |
| `read_only` | `false` to give a read-only lane writing access. |
| `brief_file` | The continuation (§ Brief file). |
| `in_scope` | Additional append-only paths under [lane-launch.md § Shared files](lane-launch.md#shared-files). |

Before a writing relaunch of a read-only lane, run `git diff --no-relative --ignore-submodules=none --no-renames --name-only -z <base>...<branch> --` on the lane's host or use a provider command that gives the same checkout-root-relative list, including changed submodule entries and both sides of a saved rename. Read the NUL-delimited Git output for the exact names. In the relaunch brief, name each changed file as an edit path in its own pair of backticks, using `./` for root files such as `./LICENSE`. Keep the read-only hold if you cannot read the full list or express every file as an exact brief path. The brief reader omits path tokens containing whitespace, uses backticks as delimiters, and can interpret glob characters, brace lists and line suffixes as syntax.

- A request naming neither `host` nor `kind` opens a window on this machine and records a local lane.
- A relaunch without `refresh` drops the record's `refresh`.
- The confirmed launch writes `harness`, `account`, `model` and `effort` from the request, each null where the request names none: carry each one the replacement keeps.
- Left out, `tracker`, `repo`, `over_cap` and `obligation` keep the record's value. If `permission` is left out, a confirmed launch keeps the record's word when the destination harness can carry it and clears it otherwise. A failed launch keeps the word.
- A recorded `desktop` stands whatever the request names. A writing fleet record stays writing. A read-only fleet record stays read-only when the request omits `read_only` or names `true`.
- On an ssh host, `read_only: true` sets the worktree's `lane-read-only` hold for this session even over a standing writing record. The next launch over that writing record empties the hold when it omits `read_only` or names `false`. The turn-end check reads the worktree record.
- Request `kvm: true` only for a task that runs a VM, with the grant kept on restart and access to the host kernel's KVM interface at `/dev/kvm` limited to that worker's local confined Linux launches when the host has the device.
- A read-only record relaunched with `read_only: false` keeps its worktree and branch. Keep the record's host, checkout and repository. A changed endpoint refuses `writing-relaunch-checkout-changed`. The runtime reads its paths and checks launch blockers, current holders and the brief's tier as for a first writing launch. If a blocker would require joining another lane, the relaunch waits for the blocker to clear so it can keep its own worktree.
- A relaunch naming no `permission` runs the `AGENT_RUNTIME_LAUNCH_PERMISSION` posture. A confirmed launch clears the record's word if the destination harness cannot carry it. A failed launch keeps the word.
- An ordinary relaunch keeps the record's touched set, [Ancestor gate](skill-rules.md#ancestor-gate) and tier. The recovery close uses the recorded scope. A relaunch keeps that scope and adds any `in_scope` paths from its request.
- An ordinary relaunch and the recovery close compare the record's touched set, or the item's Location paths where the record holds none, with each current holder. Each holder's own append-only scope applies only to that holder's comparison. A grant owned solely by joined items leaves the holder's overlap in the check. The check can refuse `launch-overlap`, `holder-unreadable` or `touched-unreadable` before any close on a `restart-recovery`, `usage-limit`, `auth-wall`, `model-switch` or `provider-stop` reason. Under `ORCH_DELIVERY=push-base` a relaunch passes a local holder in its review.
- A record that reads `done` takes the request as the item's next phase, judged as a first launch, its tier read from the new brief.

### Recovery after a shared-path refusal

Use the manual recovery steps when [the hunk judgement](../workflows/oversee.md#2-select-work) finds that the lane can share the refused paths. Keep the lane waiting when edits overlap or the evidence leaves sharing unresolved.

1. Settle any open close through step 2 above. If the recovery close refused `launch-overlap` on recorded scope and the ended attempt still needs to close, first record the judged paths in `in_scope` through [the `admit-paths` command](lane-launch.md#shared-files).
   - For a record that carries a touched set, including an empty set, write `{"item":"[ITEM_KEY]","in_scope":["[SHARED_PATH]"]}` with every judged shared path. This request preserves the recorded paths and releases.
   - For a record with no touched set, add only `paths` to the request and supply the full Location coverage the recovery close reads from the item's current tracker description. Use the same expanded paths for brace lists and the same covering directories for wildcards. Leave the lane waiting if the Location coverage cannot be established.
   - If admission refuses `launch-overlap`, read every file and holder in [the refusal's `overlaps` field](lane-launch.md#shared-files). Apply [the same hunk judgement](../workflows/oversee.md#2-select-work) to each newly reported pair with a published holder. If the evidence resolves every overlap, retry admission with every approved path in `in_scope`. Keep the lane waiting on unresolved overlaps and other admission refusals. Retry only when the evidence or approved scope changes.
   - Once admission records the scope, follow steps 1 and 2 above with `no_landing.reason` set to `restart-recovery`. Keep step 2's idle or gone proof, ask handling and confirmation rules.
2. Once the close confirms, send step 3's `launch-lane` with the judged paths in `in_scope`. If the close already confirmed or the stopped lane can launch directly, send that request straight away. Keep the existing class by omitting `class` and `class_reason`.

### Watch recovery

Under `ORCH_WALL_RELAUNCH=auto`, the fleet watch recovers a stopped worker by itself, through this section's close and launch. A standing halt at the lane's mailbox stops every relaunch. [oversee-events.md](oversee-events.md) names each line it prints.

1. At a usage limit or spent credit, the watch walks `ORCH_LANE_PREFERENCE`, then the lane's own harness and model, for an account with room, the spent account excluded. It relaunches the lane on the entry the walk chose, on any harness whose permission words the lane's posture transfers to. A lane moves only within its own host. The walk keeps only the entries it judges on the lane's host: the entry's `@host`, else `ORCH_LANE_HOST`, else this machine. It walks the lane's own harness and model only where the fleet's host, `ORCH_LANE_HOST`, else this machine, is the lane's host. A hosted lane's walk also keeps only its own harness's entries. With no account with room and a reset named, the wake resumes the lane on its own account once the reset passes and the account reads room. Until then, and after the reset while the lane still sits at the wall, the watch walks again on each pass and relaunches the lane on the first account that gains room.
2. At an ended sign-in, the watch walks the same way and prefers another account with room. If the walk finds none, it can relaunch a Codex worker on its own account when the controller's sign-in was renewed after the worker's current attempt began and the account reads room. The attempt starts at `session_since`, or `launched_at` on a record without `session_since`. Under `ORCH_WALL_RELAUNCH=ask`, the watch prints the pick and leaves the launch to the overseer. Its `usage-limit ... wall_kind=auth` line tells the overseer once.
3. When the provider stops answering, the wake resumes the lane on its own account after each resume it delivered, at most once per watch pass. After 30 minutes of such stops (agent-runtime's `stop::PROVIDER_PATIENCE`), the watch walks the lane preference less every entry on the lane's provider and every entry it judges off this machine. It relaunches the lane on the entry the walk chose, on its own harness or another, with a brief closed by [handoff.md § 2](../workflows/handoff.md#2-launch)'s sentence naming the prior session's transcript. A hosted lane takes no provider move. With no such entry, the resumes go on. A walk it cannot judge, or a move it cannot start, is told once while it stands, and a changed refusal is told again; the resumes go on.
4. When a local lane's harness exits and its item has no merge, the watch sends `orch-runtime lane relaunch`'s close and launch. The exit may leave the window standing or take it with it; the record's process identity proves the harness ended. The launch resumes the session the record binds. A halt or a refusal holds the relaunch. It is told once while it stands, and a changed refusal is told again; each later pass asks again. The watch relaunches an assignment once, across a park: a second exit relaunches nothing and is told once as `second-death`.
5. When no account qualifies and no reset can recover the lane, the watch tells the overseer once with the cause. Under `auto`, it walks again on each later pass and relaunches the lane when an account qualifies.

### Resume or fresh

- A local relaunch on the same harness and account resumes the session the record binds, with the brief as its next prompt.
- A local Claude Code relaunch on another account resumes that session too, where the request's account's home holds it.
- A confined Claude Code relaunch resumes from its checkout's owned project directory. If the account holds that session only in an older project directory, the launch refuses and leaves the transcript in place. Set `relaunch` to `fresh` in the standing handoff and send `launch-lane` again.
- A local confined Pi relaunch on the same account opens the proved transcript from the recorded native session directory. It takes a new read-only sign-in and model snapshot from the selected Pi executable before it opens the window.
- A switched harness, any other switched account, a Pi lane without a recorded directory, a session the destination home lacks, or a standing handoff record with `relaunch` `fresh` or none starts the harness fresh instead. The observation names the reason as `route_cause`.
- A hosted relaunch always starts the harness fresh.

Outside § Parked record, a host whose capability line declares `park=none` ([lane-host.md § Host kinds](../schemas/lane-host.md#host-kinds)) is asked neither `list` nor `start`: the launch goes straight to `create --relaunch`. A `park=verb` host is asked its `list`, which tells its sandbox's two states apart:

- Standing, as the `no_landing` close of § Recovery relaunch step 2 keeps it: the launch asks the provider's `start`, then `create --relaunch`.
- Gone: an ordinary relaunch goes straight to `create --relaunch`.

A list that fails refuses the launch `host-list-failed`. An ordinary hosted relaunch whose provider's `start` answers it holds no sandbox for the item gets a fresh sandbox, with no kept worktree, session or mailbox: its observation reads `host_start: item-unknown` and `route_cause` `sandbox-absent`. A writing relaunch of a read-only lane refuses `writing-relaunch-sandbox-absent` when the inventory omits the item or `start` reports `item-unknown`. An unread inventory, a definitive start refusal, or either missing-sandbox response keeps the read-only admission. A new writing request checks current holders and requires the retained sandbox again.

A fresh start continues through the handoff record:

- Its brief is the `start` brief ([start.md § 0](../workflows/start.md#0-resume-from-a-handoff)).
- A harness switch's brief also carries the transcript sentence of [handoff.md § 2](../workflows/handoff.md#2-launch).

The brief carries the continuation either way, so paste nothing into the pane after a relaunch.

### Parked record

A `parked` record ([oversee-lanes.md § Parking a merge wait](oversee-lanes.md#parking-a-merge-wait)) is relaunched with the same request.

- The launch asks the provider's `start` for the stopped sandbox before its `create`, with no `list` read.
- The relaunch moves the parked pull request into `pending_pr` ([workflow-state.md § Oversee state](../schemas/workflow-state.md#oversee-state)), so an OPEN pull request still prevents the terminal close.
- A parked record holds no slot without a live identity or a reservation, so its relaunch can meet `cap-reached`.
