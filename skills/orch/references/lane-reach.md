# Lane reach

Read from [oversee-lanes.md § Talking to a lane](oversee-lanes.md#talking-to-a-lane) when a lane's state decides how to reach it, the wake does not reach it, or it shows a harness dialog. Read from [oversee.md § 4](../workflows/oversee.md#4-watch-and-advance) when a lane closes. § Per harness says who sends a dialog's keys.

## Lane states

`.agents/skills/orch/scripts/orch-runtime lane status --item [ITEM]` reads the item's one in-flight lane record and prints its state as `result.state`, with `result.cause` where the state carries one. A Pi lane is judged by the session rows its turn end writes, never idle off its screen.

| State | How the lane is reached |
|---|---|
| `idle` | The wake types the mail line; a directive reaches the lane at once. |
| `working` | Send mail; the lane reads it at its next tool call or turn end. |
| `asking` | Answer the dialog by the lane's harness in § Per harness. |
| `rate-limit-switch` | Apply [oversee-events.md § lane-asking](oversee-events.md#lane-asking). |
| `walled` | Follow the wall's cause under [oversee-events.md § usage-limit](oversee-events.md#usage-limit). |
| `exited`, `gone` | Follow the tracker and close-out checks in [oversee-events.md § `window-gone`](oversee-events.md#window-gone). |
| `unreadable` | Resolve `result.cause` first. |
| `unjudged` | Resolve `result.cause`, read beside the recorded identity, before deciding to relaunch. |

- Mail to a `working` lane that cannot wait takes § Mail the wake cannot deliver.
- An `exited` or `gone` lane reads no mail.
- An unreadable read proves no exit.

The watch's wake duty types one line into a positively idle running lane and confirms it ([oversee-events.md § Wake outcomes](oversee-events.md#wake-delivered-wake-unconfirmed-wake-limit)). For a record outside `running`, follow the route for its state.

## Ended lanes

A [`lane-ended`](oversee-events.md#lane-ended) line names a lane whose harness ended while no tracker read says its item ended. Handle it in the heartbeat pass that prints it.

On a fleet with no Linear team, the watch reports [`parked-merged`](oversee-events.md#parked-merged) from the merged state of the parked lane's pull request or blocking dependency.

A line with `tracker=unread` comes first, even when the watch also prints `parked-merged`. Read the item in its tracker. Where it ended, close the lane through § Lane close. Otherwise take its `waits=` value.

- `nothing`: follow the tracker and close-out checks in [oversee-events.md § `window-gone`](oversee-events.md#window-gone) before a recovery relaunch. If those checks call for a relaunch:
  1. Relaunch it in this pass under [lane-directive.md § Recovery relaunch](lane-directive.md#recovery-relaunch).
  2. Where the relaunch reports `launch-overlap`, including `launch-failed` with `refusal=launch-overlap`, judge the named holder's published hunks in this pass under [oversee.md § 2 step 3](../workflows/oversee.md#2-select-work). Where the work can share the path, follow the [manual recovery steps for a shared-path refusal](lane-directive.md#recovery-after-a-shared-path-refusal). For a hold that still stands, relaunch once the holder releases the path.
  3. Where it refuses `holder-unreadable` or `touched-unreadable`, a read the holder judgement needs failed, and the lane stands as it was. Resolve the failed read its `read=` names, then relaunch it again.
  4. Where it refuses otherwise, close it in this pass through § Lane close, and tell the owner the relaunch's refusal.
- `merge` on `lane=parked`: follow its [`parked-merged`](oversee-events.md#parked-merged) line, which the watch repeats on every pass until the lane closes or relaunches.
- `merge` on `lane=stopped` with a park owed: its `park-owed` line drives the park ([oversee-events.md § `park-owed`](oversee-events.md#park-owed)).
- `merge` on any other `running` or `stopped` record: check the retained pull request and follow [oversee-events.md § `window-gone`](oversee-events.md#window-gone). If the item stays open and the pull request still needs to merge, use the recovery relaunch to finish [merge-pr.md § 5](../workflows/merge-pr.md#5-execute-the-merge).
- `owner`: the lane waits on the owner's answer to its ask. Relaunch it once the answer arrives ([oversee-lanes.md § What ends a park](oversee-lanes.md#what-ends-a-park)).
- `blocker`: a hold park, a blocking item, the `blocked` label or a saved dependency pull request holds it. When the label clears, use the next `lane-ended` line to judge any saved wait. Only a hand relaunch ends a hold park.
- A dependency wait, a recorded `until_pr` with no pull request of the lane's own, reads `blocker`.
- `unread`: the record's wait did not parse. Correct the record against [workflow-state.md § Oversee state](../schemas/workflow-state.md#oversee-state), and judge the lane again at the next line.
- `unknown`: the record names no wait and no tracker read answered for the item's blockers. Judge the item's blockers in its tracker, then act as `blocker` or `nothing` says.

## Mail the wake cannot deliver

Every running lane the wake does not reach takes this route, whatever its harness: a `working` or `unjudged` lane, a `wake-limit` lane, and a lane on a host the wake does not reach. The mail waits by default. The lane reads it at the next point [skill-rules.md § Lane mail](skill-rules.md#lane-mail) names. A lane idle at its prompt reads nothing until its next turn starts.

The first line of the lane's turn end, `lane-mail-check: KEY=VALUE`, says why its mail did not reach it:

- On `lane-record=unread`, repair the fleet state its cause names.
- On `lane-session=unbound`, relaunch the lane where its context matters.

Stop a lane for mail that cannot wait only where [lane-directive.md § Recovery relaunch](lane-directive.md#recovery-relaunch) can relaunch it. Otherwise keep the session, window, record and pending mail. The stop interrupts any turn in flight, so it is never the default. For a lane that can be relaunched:

1. Stop the lane through the runtime close on the `no_landing` ground with `interrupt`, run from the fleet's checkout. It keeps the worktree, its validation runs and a hosted lane's sandbox:

   ```bash
   .agents/skills/orch/scripts/orch-runtime --state-dir [OVERSEE_STATE_DIR] op --fleet --effect-exit --request-json '{"op": "close-owned-resources", "item": "[ITEM]", "no_landing": {"reason": "[REASON]", "source": "overseer", "interrupt": true}}'
   ```

   Read its exits as [lane-directive.md § Recovery relaunch](lane-directive.md#recovery-relaunch) step 2 states. On `ask-unanswered`, answer the ask (§ Asks and mailboxes), then run the stop again.

2. Relaunch under [lane-directive.md § Recovery relaunch](lane-directive.md#recovery-relaunch).

## Lane close

The runtime's close is the `close-lane` request. Write it with the harness file tool, then run it:

```json
{"op":"close-lane","item":"[ITEM_KEY]"}
```

```bash
.agents/skills/orch/scripts/orch-runtime --state-dir [OVERSEE_STATE_DIR] op --fleet --request [REQUEST_FILE]
```

`[ITEM_KEY]` is the lane record's `item`, `[REQUEST_FILE]` the request's path, and `[OVERSEE_STATE_DIR]` the fleet state's directory. Add members as the case needs:

- `mode`:
  - `close`, the default, ends the lane and records it `done`. For a hosted `done` record, it also reaps a leftover sandbox owned by that attempt.
  - `keep-sandbox` ends its harness and records it `stopped`, keeping its worktree and a hosted lane's sandbox. The kept sandbox alone holds no worker place.
  - `{"park": {...}}` parks a hosted lane's merge wait ([oversee-lanes.md § Parking a merge wait](oversee-lanes.md#parking-a-merge-wait)).
  - `terminal-state` prints only the tracker's verdict, in `result.state`.
  - `if-terminal` closes only on a terminal verdict.
- `delivery`: the merge the lane delivered, `{"pr": {"pr": [N], "repo": "[OWNER/REPO]"}}` or a direct push's `{"commit": {"commit": "[SHA]"}}`. The close records that merge cycle on the lane ([oversee-events.md § Direct-push cycle records](oversee-events.md#direct-push-cycle-records)).
- `landing`: `{"disposed": {"by": "overseer", "id": "[ID]", "reason": "[REASON]", "of": "record"}}`, with `of` `record`, `boxes` or `both`, gives up a merge cycle the close could not record, or merged boxes it could not settle.
- `tracker`, `repo`, `harness`: § Records with no identity.

A full close that answers `unconfirmed` leaves its intent open. A keep can replace a hosted close when the attempt still matches, branch preservation is the only failure and no mailbox power obligation is open. A definitive `close-unpushed` refusal qualifies. If the saved `close_failures.provider-close.host_close` reads `unanswered`, settle the earlier provider teardown first. If the keep refuses `close-kind-differs`, settle the full close in one of two ways:

- Ask that close again.
- Record its outcome with `{"op": "record-outcome", "intent_id": "[INTENT]", "outcome": "[OUTCOME]"}`, `[INTENT]` from the refusal's `intent`.

A manual confirmation retains the checklist gap in `result.report.intent.box_gap` and the fleet log's `close` row. The gap's `comment_at_confirmation` is `not-attempted`. Use the retained gap to follow up on the Linear item. An automatic close reports its one comment attempt in `result.notes` after confirmation.

When reconcile proves the sandbox of a held hosted full close absent and no other obligation stands, `reconcile --fleet` reports `close_out: waits-for-watch` and leaves the intent open. The watch's reconcile duty repeats the normal close for the attempt the intent recorded, including a stopped or parked lane, to publish its reply. On a Linear-tracked lane that resume waits, with no event, while the tracker duty's quota hold stands, and runs on the first reconcile tick after the reset. That close names the intent in its request's `watch_resume`, takes absence as the provider's answer and keeps any saved archive receipt. It takes over a `lane-close` marker of the same launch, as [oversee-events.md § `cloud-stall-closed`](oversee-events.md#cloud-stall-closed) says. Only that close takes the handoff: a hand retry keeps teardown owed and asks the provider to close, and `"mode":"if-terminal"` still checks the tracker. A request whose `watch_resume` names no open intent waiting for the watch refuses `watch-resume-stale`.

### Stated grounds

When the lane's phase has finished and the item stays open, use the `ended` ground. Set `source` to the evidence that the phase finished. The close records the lane as `done` and keeps the item's files so the next phase can start.

```json
{"op":"close-owned-resources","item":"[ITEM_KEY]","ended":{"source":"[SOURCE]"}}
```

When the tracker has ended the item, use the `terminal` ground with the observed verdict, `completed` or `canceled`.

```json
{"op":"close-owned-resources","item":"[ITEM_KEY]","terminal":{"verdict":"completed","source":"[SOURCE]"}}
```

### The answer

`result.word` says how far the close got:

- On `unconfirmed`, end what `result.observation` names, then close again.
- On `failed`, nothing moved; fix the cause in `result.observation`.
- A refusal exits 1 with its key in `refusal.key`; nothing past the read it names has changed.
- `close-out-owed item=[ITEM]` means the current attempt's close-out still needs proof. Follow the close-out directive in [oversee-events.md § merged](oversee-events.md#merged). Run the same `close-lane` request again when that attempt finishes close-out. If the session exited, use [Recovery relaunch](lane-directive.md#recovery-relaunch) as the event directs. After the replacement finishes close-out for an earlier merge in the same phase, use `"recover_close_out":true` and the original merged pull request as `delivery`.
- `close-out-owed item=[ITEM] route=close-lane` on a direct `close-owned-resources` request means the merge ground needs proof only `close-lane` can supply. Use `close-lane` with `"require_merge":true` and the already-merged delivery. If the merge predates the replacement in the same phase, use the Recovery close above.
- `merge-proof-missing item=[ITEM]` means the close lacks proof of the delivery's merge in the required attempt or phase.

A full close of an ended item writes `result.observation.branches` (§ What the close does), except where the release deleted and kept nothing, as where origin holds no branch named for the item:

- `deleted` and `kept` where origin holds a branch named for the item.
  - `deleted` lists each branch the close deleted.
  - `kept` lists each branch it kept, with its `tip` and its `cause`:
    - `unmerged`: the base lacks its work. Merge or delete it by hand.
    - `recovery`: a `recovery/*` branch, which fleet's reap releases once the base holds its work.
    - `symbolic`: a branch alias. Delete it by hand.
    - `unread`, naming the read that did not answer (`is-ancestor`, `merge-tree` or `base-tree`), or `deadline` where the release's time budget ran out before the branch was judged. Run that read by hand to find the cause. A `deadline` branch was not judged: delete it by hand once the base holds its work.
    - `delete-failed`, with Git's exit status and the first line it printed. Fix the cause, then delete it by hand.
- `unread` alone, with its cause, where a read judged no branch, whether or not origin holds one. Its cause is `repo-other` for a lane whose record names another repository.

A kept branch holds no other part of the close. `result.observation.branches_comment` is the answer of the one comment the confirming close posts on a Linear item, naming each `unmerged` branch and its tip.

A hosted lane's box is read from its host before the provider's close takes its sandbox:

- A park reads no box, and neither does a close of a parked record, of one that owes a park, or of a failed relaunch where the previously parked sandbox is still known to be stopped.
- A full close of a failed launch with a pending mail root uses the provider's [ownership read](../schemas/lane-host.md#provider-protocol) when the host declares both `admission=verb` and `preserve-branch=verb`. This also applies to a stopped first launch marked `unstarted` with a null mail root. Any other failed relaunch, one that may have started or replaced a parked sandbox or that never parked, keeps its root pending and takes the same proof. The exception is a relaunch whose own run took up the sandbox its confirmed root stands in and whose `create --relaunch` then failed naming no other holder of the item. That relaunch gets the root back, and its close reads the box ([workflow-state.md](../schemas/workflow-state.md)).
- For a sandbox that stands, the close skips the box read only when the provider proves the sandbox belongs to the lane's repository and item and has never admitted a harness start. It passes that proof to the provider's guarded close. A listed sandbox without proof leaves the close held at `root-pending`. A changed proof holds the close without teardown.
- A host without `admission` keeps its legacy mailbox route. A stopped record marked `unstarted` by its first launch reads no box on that route ([workflow-state.md](../schemas/workflow-state.md)).
- Other closes read the box.
- `result.observation.mail` holds what the watch had not yet announced: `envelopes`, each with its `id`, `kind`, `text` and `options`, and the box's `count` and `first` id, which the watch's cursor moves to.
- Handle each envelope as its `lane-notice` or `lane-question` line ([oversee-events.md § Event kinds](oversee-events.md#event-kinds)).
- The watch says the mail of the closes it makes as those lines and moves its cursor past them, except on `closing-mail-position-unread` below. A close you ask moves no cursor, so asking it again can show the same envelopes.
- A sandbox the provider reports absent has no box left to read. An `ownership-none` answer lets the close settle without asking for teardown.
- A close of a hosted `done` lane reads a listed sandbox's remaining mail before teardown. On a provider that declares admission, proof of ownership for a legacy sandbox with unknown start history allows the normal mailbox and teardown route. Only proof that the sandbox never admitted a harness start skips the mailbox on that route.

If the mailbox cannot be read and a `park=verb` provider lists the sandbox as stopped, a full close can record a temporary start under its close intent and retry the read once. An unanswered ask still refuses where the close requires its answer. If the close does not complete teardown, it tries to restore stopped compute. A failed restore leaves the intent open and reports `mail_power_restore` beside the original cause. For `close-lane`, read `result.observation`. For `close-owned-resources`, read `result.effect.report.intent.observation`. The direct request reports the hold in `result.effect.report.intent.outcome`.

A close held before the provider's close because the box did not read answers `unconfirmed`. Without saved envelopes, `result.observation.mail` is `"unread"`. With saved envelopes, `result.observation.mail` contains the saved mailbox reply and `result.observation.mail_read` is `"unread"`. The failure in `result.observation.cause` starts with one of these keys.

- `host-busy step=[STEP]`, which a retry clears.
- `mail-read-failed` with the read's cause.

The watch publishes saved mail after its cursor by logical line. `closing-mail-position-unread` means an older snapshot has no positions for a partial replay. The watch leaves the cursor unchanged and keeps the mail in the close's observation for manual recovery.

While a close is held, `close_failures` in its observation keeps outstanding failures by step. Read `ask`, `mail`, `stop`, `ownership`, `preserve`, `provider-close` and `list` for the fields from each failed step. A step replaces its previous failure when it answers again and clears it on success or discharge. A provider list failure appears in `close_failures.list.host_list_read`. When a held reconciliation has its own cause and reports a retained close-step cause in `cause`, it records its own cause in `reconcile_cause`. For direct `reconcile --fleet`, read `result.reconciled[].report.intent.observation`.

A full close supersedes a parked relaunch held at an unanswered `start`. A host with both capabilities takes the ownership read described above. If the close stays held, resolve its recorded cause and retry the same close. A park or a close whose read of the lane's unanswered asks fails refuses with the same keys.

### How a running lane is judged

- The close ends an exited lane, and a hosted lane whose provider holds no lane of the item.
- Any other lane closes where its merge stands and its work is over, whatever its screen reads.
- An `idle`, `rate-limit-switch` or `gone` lane, or one with no recorded pane, also closes where its tracker ended the item.
- Otherwise the close refuses `lane-live` or `pane-missing`.

The close reads those grounds this way:

- An [automatic finished close](#closes-the-watch-makes) sets `"mode":"if-terminal"` to recheck the tracker verdict before teardown. A close the watch resumes after proven teardown keeps its recorded ground instead. Where that rule ends a Verifying item's lane, the watch uses the default mode and the close keeps the item's files. For an ordinary merged delivery either mode sets `"require_merge":true` to check delivery and close-out. A running replacement needs a merge at or after its `session_since`, or its `launched_at` when `session_since` is absent. A replacement whose saved park or `pending_pr` wait names the delivered pull request can also close on that merge earlier in its phase, with close-out proof for its own attempt. Its teardown is a same-phase recovery's ([What the close does](#what-the-close-does)). A dependency-only park looks for its own delivery in the retained phase before the next attempt starts. The preceding full close is a strict lower bound on an unmarked legacy phase. A running legacy lane without a launch identity can also close after its own exit has been observed.
- A close on the merge ground checks the item's close-out proof. For a pull request, the proof must match the repository, pull request and current launch attempt. A direct push uses unnamed close-out proof and separate evidence that its commit landed in the current attempt. An independent close can use provider-confirmed absence.
- An unconfined lane's close-out leaves `close-out.json` beside the state record it removes. If a handoff re-creates the record without a close-out stamp, a receipt for the current launch attempt and the supplied pull request still proves close-out. The saved workflow copy supplies cycle metrics.
- A confined close-out stamps the live record, or writes a receipt when a previous attempt already removed it. The stamp or receipt must identify the current launch. A named close needs a stamp or receipt for its repository and pull request. An unnamed legacy close can use a timestamp where the run has no launch identity and the same phase has had one attempt. The confined record stays with the open item, and post-merge boxes stay open for the verification pass.
- A launch from Done starts a new `phase_since`. A same-phase relaunch keeps `phase_since` and starts a new `session_since`.
- A merge in the same phase before the replacement started uses a full Recovery close with `"recover_close_out":true` and the pull request as `delivery`. The close-out stamp or receipt must identify the replacement attempt and name that exact delivery. The project's GitHub reader verifies the merge and its time. Any current recovery binding must agree. A saved cycle from an earlier phase leaves the own-PR route available. Without a current binding, use the lane's own PR in its repository.
- Before checklist writes or teardown, the full close records the delivery, phase, launch attempt, and provider obligations under the fleet lock. Repeat the close without a delivery to inherit the recorded one. A delivery stated on retry must resolve to the same repository and PR or the same resolved commit in that repository. The watch retries the held delivery before looking for a new one.
- An `if-terminal` close checks the tracker verdict for the lane's item and each item joined to it when `require_merge` or `recover_close_out` is true, or when the held attempt has merge or legacy-exit authorization. Other `if-terminal` closes check the lane item's tracker verdict and any retained pull request wait. A fresh Completed verdict supplies the completion disposition while the original provider obligations stand. An open item or an unread verdict holds the close.
- A dependency-only park can deliver before wake. The terminal close checks the lane's own branch in its recorded repository, excludes the dependency PR, and accepts an advanced branch head. A known PR keeps its binding until GitHub confirms that it closed unmerged. Competing candidates require an explicitly named delivery with its own proof.

Before it acts, the close reads the merged pull request's evidence for the Linear item's branch-provable Done-when boxes wherever it holds proof of that merge: a named pull request delivery, this phase's own merge, or the delivery an earlier attempt of the same close checked. The ground the close ends the lane on does not change this. With all branch boxes proved, the completion sets the item Done, or Verifying where a post-merge box stays open.

- The close accepts a merge cycle already bound to the lane's current phase. A direct close request can carry a `cycle`, and the tracker watch can carry a `delivery_proof`. For either, the close checks the exact repository and pull request through GitHub before using it for boxes. The merge must pass the same ownership and phase checks as a named parked delivery. A pull request inferred from a park or `pending_pr` also needs GitHub's merge read for the phase.
- A lane that waits on a dependency's pull request alone proves no merge of its own.
- A keep and a `no_landing` stop read no evidence.
- An item the tracker reads canceled or Duplicate gets no completion, whatever ground the close took.

- A direct `close-owned-resources` request, and the watch's terminal close, read the evidence the same way before their own transition.
- A direct request with no stated ground refuses `lane-live` or `harness-unreadable` first, before any tracker write, while the lane's harness runs or cannot be read.
- A direct request reports the box notes in `result.notes`.
- See [`lane-close-refused`](oversee-events.md#lane-close-refused) for watch refusals. If the close refuses with `boxes-unsettled` because numbered proof is missing, supply the proof or use `close-lane` with a boxes disposal.
- A request the transition refuses after its landing reports no box notes. The Evidence lines on the item record what it ticked.
- A direct request's `disposed` field gives up the boxes as `landing` does for `close-lane`, and it posts the gap comment at once.

- Every pull request delivery uses numbered proof only when the complete Linear description history shows no edit at or after the PR opened and completion still reads the verified snapshot. An edited or unread history, an unread opening time, or a mismatched snapshot leaves the published proof numbers for manual matching. A confirmed close names them in its result and gap report. A close that requires a boxes disposal reports the cause in its refusal.
- A held checklist retry keeps the admitted delivery and its proof mode. A conclusive recheck clears that delivery's resolved gap. An unread recheck keeps the held gap.
- For an approved mirror, the close reads the effective approved checklist and requires the PR's exact approval binding in place of description history. It records the attributed proof through the same state-only completion call used by the lane.
- When evidence is incomplete, the close keeps the issue state and reports each box still missing proof. An automatic confirmation also attempts one comment on the issue. A box still missing proof may already be checked.
- Where neither the `delivery` nor the record names the merged pull request's repository, name the `repo` in the `delivery`.
- When merge proof authorizes the close, restore any unread merge evidence before retrying. When an independent exit or tracker verdict authorizes the close, `landing` disposal can waive an unread cycle record. For a box refusal, fix the cause or dispose of that box check.

### Hosted harness

The close stops a hosted lane's harness through its provider. When the provider reports that the harness has exited, a close or park skips the stop except for Pi on a provider that declares `stop=verb`. The [unanswered-ask checks](#asks-and-mailboxes) apply to that Pi stop.

- On `host-busy step=stop`, ask again.
- On `harness-unsupported harness=unknown`, pass `harness` (§ Records with no identity).

### What the close does

The close ends the harness, the detached turn its `wake` names and, on every mode but `keep-sandbox`, the validation runs of its local worktree. On the tracker's terminal verdict it archives and removes the item's files. It closes a hosted lane's sandbox, releases the window, releases or keeps the worktree, and moves the record. Nothing else is typed into the pane.

An unmarked hosted full close with a landing for the current attempt can take ordinary provider removal. Its same-phase recovery uses the provider's branch-preservation route unless independent evidence proves the replacement landed. The provider's merged archive flag requires a completed tracker item and a current landing.

The hosted lane clears its stash during [merge close-out](../workflows/merge-pr.md#5-execute-the-merge). If the provider refuses a full close over unpublished stash entries, it keeps the disk for recovery.

Step 6 of the [merge workflow](../workflows/merge-pr.md#5-execute-the-merge) releases the lane's review checkpoints and round save refs through `orch-runtime state remove --merged`. After verifying the pull request merged, the command limits deletion to each ref's recorded tip and origin, the newest save for a save ref. Read `review_checkpoint_release` in the live close-out stamp or the retained `close-out.json` receipt for each outcome, save refs included. A refused deletion records its reason and lets close-out finish.

For other full closes of unmarked writing lanes recorded as `running` or `stopped` whose harness ended, a provider that declares `preserve-branch` checks whether the retained tip is an ancestor of the origin default branch. It can also prove the merge with a same-repository pull request for the item branch that merged into the default branch with that exact tip as its head. With neither proof, the provider publishes the item branch before releasing the disk. A push refusal keeps the disk. The lane's cap charge follows [lane-directive.md § Caps](lane-directive.md#caps). For those same lane states, a provider without the capability must confirm absence through its sandbox list. Retry after the provider can preserve the branch or confirm absence. This close does not require relaunch admission.

An unmarked `parked` lane takes the provider's normal close. The [park judge](oversee-lanes.md#the-judge) checks publication, or the copy of a private item, before ending the harness.

A hosted lane marked on the fleet record, including a parked one, needs [file preservation](../schemas/lane-host.md#provider-protocol) for a full close. A provider that lacks a readable `preserve-file=verb` declaration leaves the sandbox in place. With that declaration, the provider preserves the latest head before deletion. The runtime records the bundle paths and hashes before it tries to copy the bundle whose `refs/heads/BRANCH` matches the preserved head. A copy failure leaves the close confirmed and reports how to [retry the copy](oversee-lanes.md#copying-a-private-save). The watch includes `preserve-copy-failed` with the item and retry command in the close detail.

An SSH close also waits for the worktree owner to settle its mailbox. If Git removed the checkout and the mailbox join failed, the provider keeps the ownership marker and reports the held mailbox. Repair the mailbox as the refusal names, then retry close to settle the held entries.

A full close of an ended item also releases the item's origin branches. The item ended where its tracker's verdict is terminal, or where the record or the close's `delivery` names its landing.

- An item's branch carries its key, in any case, bounded by `/`, `-` or the name's ends.
- The close deletes each branch whose work the base holds: its tip is an ancestor of the base, or merging it into the base changes nothing, as a squash merge or a superseding change leaves it.
- The base is the one `worktree push` publishes to.
- The worktree package's `release-branches` judges and deletes each branch, under the credential a push takes (`worktree release-branches --help`).
- A lane whose record names a repository other than the checkout's `origin` releases no branch.

Where the clone or the item's worktree on the host holds a dirty path it cannot set aside, the provider's close answers `host_close: refused` with `path` ([lane-host.md § Provider protocol](../schemas/lane-host.md#provider-protocol), `close`). Clean or commit what that checkout holds, then close again.

### Asks and mailboxes

A close that checks for unanswered asks refuses with `ask-unanswered` when one is pending. A Done cleanup returns its remaining mail, including unanswered asks, and can remove the sandbox before an answer is sent. When the close refuses, answer the ask and close again:

```bash
.agents/skills/mailbox/scripts/lane-mail send --item [ITEM] --re [ASK_ID] --file [PATH]
```

For a lane whose record carries `host`, add `--root [MAIL_ROOT] --host`, under the mailbox rule of [lane-launch.md § Lane record](lane-launch.md#lane-record). A `keep-sandbox` close refuses `ask-unanswered` on a running hosted lane and on a `stopped` record, whatever the item's verdict: the kept sandbox can be relaunched into a session that reads the reply.

### Records with no identity

A record written without the lane's tracker, repository or harness takes each from the request. An `issue-N` key names no tracker, and its close refuses `tracker-read-failed cause=key-ambiguous`.

- Pass `"tracker": "linear"` or `"github"` for an `issue-N` record.
- Pass `"repo": "[OWNER/REPO]"` for a GitHub lane.
- Pass `"harness"` for a hosted lane whose record names none.

Each fills only a field the record leaves empty.

### Closes the watch makes

Before a watch finished close, the tracker must read the lane's items as completed, canceled or duplicate, with one exception. The watch ends a merged hosted lane with proved close-out when its Linear item reads Verifying, the checklist its completion reads for that merge has no open branch box, and every item the lane carries has ended. That checklist is the approved Triage mirror's where one holds it. Where the mirror holds it and the merge is not that item's delivery alone, such as when the lane carries other items, only a manual completion reads it, and the lane waits without a close or a failure. The watch keeps the item's files and leaves the item to the verification pass. If that close's box read fails, the close stays held and resumes on a later pass while those conditions hold. For a running lane, the watch uses the merged pull request as delivery evidence and checks [close-out for the attempt](#how-a-running-lane-is-judged). A parked item with unfinished work, a Done item with an unchecked box among them, takes [oversee-events.md § `parked-merged`](oversee-events.md#parked-merged) instead. Its retained pull request identity follows [workflow-state.md § Oversee state](../schemas/workflow-state.md#oversee-state), so an OPEN pull request prevents the terminal close.

[oversee-events.md § Event kinds](oversee-events.md#event-kinds) says what the overseer does on each line the watch's close prints. On `lane-close-unconfirmed`, read the lane record before closing the lane by hand.

On the surfaces of [oversee.md § 1](../workflows/oversee.md#1-resolve-the-launch-surface):

- Surface 2 uses its native close, then sets its lane record `done`. The runtime's close stops only a harness its own launch recorded.
- Surface 3 continues in the overseer session and has no separate session or lane record to close.

## Per harness

Launching, resuming and the harness's own dialogs stay per harness. Every lane launches through the runtime's `launch-lane` into a tmux window ([oversee.md § 3](../workflows/oversee.md#3-launch)), and [oversee-reads.md § Bounded lane reads](oversee-reads.md#bounded-lane-reads) reads its state. The keys the launch and dialog answers below name reach a dialog one key per call:

- A hosted lane whose host declares `pane=verb` takes each key through its provider:

  ```bash
  .agents/skills/orch/scripts/orch-runtime host --host [HOST] send --item [ITEM] --key [KEY]
  ```

- Any other lane takes each key in its recorded window, only while it reads `asking` or `rate-limit-switch`:

  ```bash
  .agents/skills/orch/scripts/orch-runtime lane key --item [ITEM] --key [KEY]
  ```

The Pi commands are the pi-session-bridge CLI, documented in its [README](https://github.com/vanillagreencom/kendex/blob/main/pi-extensions/pi-session-bridge/README.md) and `pi-bridge --help`. Every Pi call selects the lane by `--name` or `--cwd`.

Each harness's launch and dialog answers:

- **Claude Code**
  - Launch: a first launch in a folder the wrapper has not trusted shows a trust prompt with "No, exit" selected: press `Down`, then `Enter`, then relaunch.
  - Dialog: press `Up` or `Down`, then `Enter`; the recorded choice line confirms it.
    - Where `critical-path-deny` is installed, it denies a launched lane's [critical-path](https://code.claude.com/docs/en/permission-modes#critical-paths) prompt at once, and the lane does not wait.
    - For any other prompt, read the command, and press `Enter` on Yes only when it stays inside the lane's own worktree.
- **Codex**
  - Launch: no dialog at launch.
  - Dialog: press the number the dialog shows, at the idle prompt.
- **Copilot CLI**
  - Launch: [copilot-runtime.md § Launch environment](copilot-runtime.md#launch-environment) holds its launch environment, and § Recovery its recovery.
    - A lane whose record's `allow_all` shows no folder-trust grant, in a folder its account has not trusted, opens on "Confirm folder trust", which the watch reports as `lane-asking`. Press `Enter` on "1. Yes".
    - Relaunch the lane if its composer then sits empty with no turn started.
  - Dialog: press `Up` or `Down`, then `Enter`.
- **Pi**
  - Launch: no dialog at launch. Use `pi-bridge state` only when the event carries no pane payload; never `history` or `stream`.
  - Dialog: `pi-bridge questions` lists a pending dialog with its request id. `pi-bridge answer` answers it with that id and the option label.
    - Never answer through the pane, where a typed number lands on the default option.
- **App or other**
  - Launch: the session or thread launcher the harness or an app-specific skill exposes ([oversee.md § 1](../workflows/oversee.md#1-resolve-the-launch-surface)). Read only the bounded state that explains the event, through its API or tooling.
  - Dialog: the API or tooling that surface exposes; a pane at its idle prompt only when nothing else exists.
