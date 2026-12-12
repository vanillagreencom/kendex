# Lane launch

Read at [oversee.md § 3](../workflows/oversee.md#3-launch) for each item the overseer launches: § Item Tier, then § Lane directive, whose first launch takes § Shared files, then § Lane record.

- [handoff.md](../workflows/handoff.md) § 2 runs § Lane directive steps 3 and 4.
- A running lane that asks for a path outside its admitted set takes § Shared files.
- A launch refusal, and a relaunch, read [lane-directive.md](lane-directive.md).
- The surfaces named here, the tmux surface and surfaces 2 and 3, are those of [oversee.md § 1](../workflows/oversee.md#1-resolve-the-launch-surface).

## Item Tier

Every selected item takes a tier before it launches:

```bash
.agents/skills/orch/scripts/orch-runtime tier --production [ESTIMATE] --body [ITEM_BODY_FILE] --brief [BRIEF_FILE] --repo [MAIN_REPO_ROOT]
```

1. `[ESTIMATE]` is this session's estimate of the production lines the item adds, from the body read once under § Lane directive step 2.
   - Save that body as `[ITEM_BODY_FILE]`: its Location lines name the paths, and its Expected delta floors the estimate.
   - Read the fleet's `/triage_decisions/[ID]` for a Linear item. For a verified mirror take-over, match its UUID and repository and use the approved work brief as `[ITEM_BODY_FILE]`. Use the synced issue only for live identity, tracker state and blockers. An unresolved or unread decision stops launch.
   - For an ordinary sync mirror with a verified Location contract, take the recorded exact Location line when the description lacks one. For legacy items without a decision, the existing `Triage contract:` comment fallback still supplies a missing Location.
   - `orch-runtime tier --help` owns the rule.
2. With no verified Location, `tier` exits 1 with `orch-runtime: tier cause=no-location route=per-subsystem-split`. If the ordinary mirror's Triage row supplied a verified Location, recover its recorded contract through [oversee-events.md § triage](oversee-events.md#triage). Otherwise return it to filing for scope repair before retrying.
3. Copy the complete output line into the launch brief once, alone on its line. The line's `brief=` word sets the brief § Lane directive builds:
   - `micro`: `/orch micro [ISSUE_ID]`, which runs [micro.md](../workflows/micro.md): no dev subagent, no review cycle, no QA cycle.
   - `small`: `/orch small [ISSUE_ID]`, which runs [small.md](../workflows/small.md): the standard session under thin review bounds.
   - `start`: `/orch start [ISSUE_ID]`, the `standard` tier.

A tracker item at the `micro` tier launches as a lane like any other, with its tier's brief and the model class and effort [Model class](skill-rules.md#model-class) selects.

- [micro.md](../workflows/micro.md) § Items says where, and on which fleet, the overseer runs micro.md itself from the main checkout.
- Such a run holds the checkout on the item's branch until its § 3 returns it to the base.
- Start it between events, never beside another read of the base checkout.
- Read a micro run's § 5 `Checkout` value: return a main checkout still on the item's branch to the base before the next launch.

An owner-directed small change, keyed `directive-[ID]`, is the overseer's own: [directed-change.md](directed-change.md) § Who makes it states the rule, its host and its checks.

A tracker item's run that ends at [micro.md](../workflows/micro.md) § Escape or [small.md](../workflows/small.md) § Escape comes back as an item to launch at the next class up, on the branch it left. So does a run that stops before an escape, such as on a failed push or create.

`[BASE_BRANCH]` is what `.agents/skills/orch/scripts/resolve-base-branch .` prints in the main checkout.

1. Run `tier` again with `--floor` naming the class above the run's class.
2. Pass only `--floor` when no branch holds a commit past `origin/[BASE_BRANCH]`.
3. Otherwise add `--base origin/[BASE_BRANCH] --head [HEAD_REF] --repo [MAIN_REPO_ROOT]`.
   - `[HEAD_REF]` is `origin/[BRANCH]` once a pushed branch is fetched, else the local `[BRANCH]` every worktree on this host shares.
   - A hosted lane's unpushed branch exists only on its host, so that lane runs the line with its worktree as `--repo`.

File a stopped directed run through [directed-change.md § Escape](directed-change.md#escape), even if it stops before an escape. If the filed item's live owner directive block carries that review floor, pass `--floor small` and use the returned tier.

## Shared files

- Every first launch judges the files the item touches against the fleet's other lanes.
- On surfaces 2 and 3, judge the same rule yourself.
- The touched set starts with the item's Location paths, the paths the brief names, the change-scope paths in the requested range and the paths the request adds.
- A first writing launch can also admit `X_tests.rs` and `X_tests/` beside an admitted Rust module `X.rs`, including companions that do not exist yet. A module name ending in `_tests` generates no further companions.
- The launch admits each companion that fits the selected tier and lies outside the request's `in_scope` paths and any hold by an unowned open pull request or a lane the launch does not join. A joined item uses its carrier's recorded tier and can share companions with other items on that carrier.
- Admit a path through the ordinary touched-path inputs. The request may also name it in `in_scope` to omit it from the overlap refusal.
- After the transport resolves the commit for delivery, `record-push` reads the pushed tips of live co-holders in the same repository. The publishing checkout trial-merges each tip in that snapshot that changes a path both lanes hold and either lane names in `in_scope`. `push-shared-conflict` names the conflicting path and co-holder. `push-shared-evidence-unread` holds the send when a required read or trial fails.
- Regular delivery with shared-path scope needs each effective push destination to match the repository that supplied the pushed tips. [Branch preservation before retirement](skill-rules.md#preserve-the-branch-before-retirement) uses `preserve: true` and can update origin without a shared-path trial.
- A hosted publisher asks the live watch's mail duty for the evidence it needs before sending. The duty reads the fleet's scope and holds, resolves hosted branches through their provider and reads pushed tips from GitHub. When neither lane names applicable scope, the duty answers without reading checkout heads or pushed tips. The publishing checkout runs the trial. A custom `ORCH_WATCH_MAIL_INTERVAL` must have the same effective value on the publisher and the controller so the publisher waits through a scheduled mail turn.
- A `read_only` launch touches nothing, and its lane holds nothing ([lane-directive.md § A read-only launch](lane-directive.md#a-read-only-launch)).
- The launch judges a holder by its lane's liveness:

| The holder's lane | The launch |
|---|---|
| Local, running or preparing, before its review | A shared path alone refuses `launch-overlap`. |
| Running or preparing, in its review | Refuses `launch-overlap`. |
| Stopped, parked or gone | Proceeds and records nothing |
| Unreadable | Refuses `holder-unreadable` |

- A joined launch's reply's `.result.report` reads `op` `joined` with the `holder`. Send nothing after it.
- A `launch-overlap` refusal puts every shared path and its holder in the `overlaps` entry of `refusal.fields`. Decode its string value as a JSON array of objects with `file` and `holder` keys. The `file` and `holder` entries still name the first pair.
- [Lane directive § A joined launch](lane-directive.md#a-joined-launch) gives the carrier eligibility rules for a blocker-backed join. [Lane directive § Before anything is written](lane-directive.md#before-anything-is-written) gives the retry conditions for a hosted holder.
- Before retrying a standalone launch, check that the launch blockers have cleared and that any active path holds permit the launch.
- Under `ORCH_DELIVERY=push-base`, a first launch passes a holder in its review.
- A `github` item's own pull request is no holder against it.
- The lane record's `touched`, `in_scope` and `touched_excluded` use canonical names for ownership and scope checks. Use physical checkout paths for the lane's edit bound.
- A local or hosted lane's opening brief carries its checkout edit bound as one `Admitted paths:` line, ahead of the closing lines [lane-directive.md § Brief file](lane-directive.md#brief-file) lists. That section's item 1 says which records render the line. A `joined` directive carries the holder's widened set the same way, under the same rule ([lane-directive.md § A joined launch](lane-directive.md#a-joined-launch)). Each dev round the lane delegates carries the set ([dev-start.md § 2](../workflows/dev-start.md#2-delegate)).

A running lane that asks for a path outside its admitted set meets the same judge. One ask lists every path a round needs.

1. Write an `admit-paths` request, `{"item": "[ITEM_KEY]", "paths": ["[PATH]"]}`, with every asked path, with the harness file tool, and run it.
2. Read `result.admitted_paths`. A bounded lane's reply contains its complete checkout edit bound as an object with `include` and `exclude`, even when there are no exclusions. A refusal names its key in `refusal.key`.
3. Answer the lane's ask with the entire `result.admitted_paths` object as an `Admitted paths:` line. If the field is absent, the reply supplies no edit bound. Answer a refusal with its key.

Narrowing is available to a bounded mailbox lane running the `small` or `standard` workflow on the tmux surface, including hosted tmux. The overseer and lane use the narrowing-capable runtime and dev instructions.

On a heartbeat, the watch narrows a running lane before it checks the launch queue. The current session must have published its own branch with a clean worktree at that commit. The latest dev round must have closed a passing implementation or fix before that push. The current head must still match the receipt. An open, unsuperseded `dev`, `implement` or `fix` stage keeps the full set. The watch compares the head with the matching open pull request's base or the push's recorded base. A folder or file keeps its coverage if the lane admitted it at or after the push began or a joined item still holds it. Other folders contract to their changed files. An open pull request can hold changed files outside its lane's narrower set, for example after its base changes. The launch checks those files against other requests without granting them to its lane. When the evidence is incomplete, the watch keeps the hold. It reports a failed evidence read as `launch-hold-narrow-unread` and a changed set as `launch-hold-narrowed`, then checks waiters in queue order.

### Edits after publication

After a push to the lane branch, ask the overseer to admit every path the next edit needs through the widening route above. Include paths from the opening brief. Wait for the answer and bound the edit to the requested paths. If the edit needs another path, ask again before changing it. Apply this step to direct edits and delegated rounds, including CI fixes.

#### Paused restacks

At each pause, read the worktree's conflict report. For a bounded lane after publication, ask for every path the report requires you to edit, stage, or remove. Include each saved `.restack-conflict` copy the report requires you to consume. Keep the restack paused until the paths are admitted. Follow the worktree's resolution and continue instructions. Use the next report if the restack pauses again.

### Manual release

1. The lane confirms by [mailbox notice](skill-rules.md#lane-mail) which paths its branch, worktree and PR have left unchanged and which no active dev round can edit. It lists the repository-relative names without trailing slashes and leaves them alone while the overseer considers the release. A release covers paths beneath each name, even if the name does not exist yet.
2. After the confirmation, the overseer writes `{"item": "[ITEM_KEY]", "remove_paths": ["[PATH]"]}` with the confirmed names and runs the same `admit` command. It writes the narrowed set under the launch lock. The reply's `result.admitted_paths` is the complete set, or its `refusal.key` names the refusal. Additions take a separate request.
3. The overseer [sends the lane](oversee-lanes.md#talking-to-a-lane) `Admitted paths: [SET]` using the entire committed JSON object, or sends the refusal to keep the current set. A lane that needs a released path again takes the widening route and its overlap check.

While a lane carries joined items, a released name passes only where one joined item alone holds every entry it changes. Otherwise `admit-narrow-joined-paths` refuses, its `file` naming the first entry that fails: one the lane's own item holds, one two joined items share, one another joined item holds, such as a file under a folder entry, or any entry while a carried row has no `paths` ([lane-directive.md § A joined launch](lane-directive.md#a-joined-launch)). A released entry leaves its item's row.

```bash
.agents/skills/orch/scripts/orch-runtime admit --fleet --request [REQUEST_FILE]
```

## Lane directive

A local tmux launch or a provider-hosted launch takes these steps in order. A hosted launch runs from the control checkout on either a tmux or Herdr controller.

- [lane-directive.md § Launch gate](lane-directive.md#launch-gate) holds the per-provider rules of a Pi or Copilot launch and every refusal of the launch gate.
- Harness-managed sessions take [oversee.md § 1](../workflows/oversee.md#1-resolve-the-launch-surface), with no inventory or pick.

1. **Inventory.** Read the accounts a lane can launch on. On a hosted fleet the provider's reading of an account can disagree with this machine's.

   ```bash
   .agents/skills/orch/scripts/orch-runtime lane roster
   ```

2. **Model.** On a first launch, carry the item's scope comments into what the lane reads, then read the item's body once.
   - Read the item's comments: `linear.sh comments list [ID]` for a Linear item, `gh issue view [N] --repo [OWNER/REPO] --json comments` for a GitHub item.
   - Carry each scope change a comment made since filing into the item's description, and name the comment it came from.
     - A GitHub-synced Linear item keeps its synced description. Carry the change into the brief instead, and have the brief tell the lane to state it in its pull request body.
   - A comment the fleet wrote, such as a summary or a verification, carries nothing. § Item Tier reads a `Triage contract:` comment.
   - Judge the approach under the project-management skill's `references/filing.md` § Judge the approach.
     - Record go, change or drop, with the short cause-and-effect answer, in the launch `ruling` ([oversee-events.md § Judgement rules](oversee-events.md#judgement-rules)).
   - Judge whether the design choice is consequential or the approach uncertain, and record it in the same ruling.
     - When either holds, the brief tells the lane to run one one-shot `reviewer-arch` review at launch, before implementing, through [design-review.md § Patch-chain actions](design-review.md#patch-chain-actions), step **Second opinion**.
   - Judge the span. An item goes back to filing under the project-management skill's `references/filing.md` § One landing per subsystem when its Location names more than one subsystem, as the `small` class of [change-scope § Classes](../../change-scope/SKILL.md#classes) defines one. For a missing Location, follow § Item Tier step 2.
     - A body that says why the item cannot land in parts keeps it; record that reason in the same ruling.
   - Select the model class and effort through [Model class](skill-rules.md#model-class), and keep a model the brief names.
     - Read `orch-env ORCH_LANE_PREFERENCE ""` as the program's default.
     - Select the model before the account: an account with plan-wide room can have none left for one model.
     - Never pick a weaker model because an account is near its wall: pick another account.
3. **Choose.** The account judge decides.
   - Where `ORCH_LANE_PREFERENCE` is set and the brief names no model, run the preference walk with your own harness and permission words.
     - Take `.result.chosen` as [lane-directive.md § Lane preference](lane-directive.md#lane-preference) reads it:

       ```bash
       .agents/skills/orch/scripts/orch-runtime lane walk --fleet --source-harness [HARNESS] --source-flags [WORDS]
       ```

   - Otherwise judge the account for the lane's model.
     - Add `--lane [CONFIG_DIR] --projected` for an account named by hand.
     - Take `.result.record.config_dir` where `.result.exit` is 0:

       ```bash
       .agents/skills/orch/scripts/orch-runtime lane pick --fleet --harness [HARNESS] --native-model [MODEL]
       ```

   At exit 3 nothing launches: [lane-directive.md § No lane has room](lane-directive.md#no-lane-has-room) says what to read, wait on and report.

4. **Launch.** Send one request per item.
   - Choose the host under **Placement** below.
   - For a lane on this host, first run the worktree creation and ownership check in [oversee.md § 2](../workflows/oversee.md#2-select-work) step 5. The command prints the path to use as the request's `mail_root`.
   - A hosted or `claude-cloud` request names this checkout as `mail_root`; the launch creates the lane's worktree and records its path.
   - Write the brief under [lane-directive.md § Brief file](lane-directive.md#brief-file), then write the request with the harness file tool.

   ```bash
   .agents/skills/worktree/scripts/worktree create [ITEM_KEY]
   ```

   ```json
   {"op":"launch-lane","item":"[ITEM_KEY]","tracker":"[TRACKER]","repo":"[OWNER/REPO]","harness":"[HARNESS]","mail_root":"[WORKTREE_PATH]","account":"[CONFIG_DIR]","model":"[MODEL]","effort":"[EFFORT]","class":"[CLASS]","class_reason":"[CLASS_REASON]","brief_file":"[BRIEF_PATH]"}
   ```

   - `[TRACKER]` is `linear` or `github`; the admission reads the item only where the request names its tracker.
   - `repo` names the GitHub repository. A GitHub item needs it; a hosted lane needs `repo` and `account`.
   - `class` is one of the four class words; `class_reason` states why.
   - A first launch names both. A relaunch names both or neither; one naming neither runs at the record's class.
   - A launch names its model.
   - An item whose attempt below `standard` missed launches at `standard` or above.
   - A request naming an `account` also names its `model` and `effort`, a pick's or a walk's included.
   - A Pi model written `provider/id:level` names the effort.
   - Add, where it applies:
     - `host` for a hosted lane, the provider's path, or `claude-cloud` for a cloud session;
     - `permission` for a permission word other than the `AGENT_RUNTIME_LAUNCH_PERMISSION` posture's, spelled as the harness takes it;
     - `refresh: true` for a refresh lane;
     - `desktop: true` where the brief needs the owner's live display;
     - `read_only: true` where the brief changes no repository file ([lane-directive.md § A read-only launch](lane-directive.md#a-read-only-launch));
     - `in_scope` for the paths the brief names in scope;
     - `judge_account: true` for an account named by hand rather than picked;
     - `over_cap` for a deliberate launch past the cap;
     - and `obligation` for the item's accepted lineage ([lane-directive.md § Obligation lineage](lane-directive.md#obligation-lineage)).
   - Run a local or `claude-cloud` request in the foreground:

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --fleet --effect-exit --request [REQUEST_FILE]
   ```

   - For a provider-hosted request, start a detached job from the control checkout. Read the long-call cap with `orch-env ORCH_LANE_HOST_MAX_CALLS 4` ([lane-host.md § Call bound](../schemas/lane-host.md#call-bound)). Keep at most that many of your hosted launch jobs in flight, counting jobs from earlier passes and any whose start is unconfirmed. The provider pool caps long calls across the home.
   - Before each job start, including a retry, read available memory on the control host. Start only with at least 1 GB available and room under the cap. If either check prevents a start, collect any finished jobs and recheck before trying again.
   - Give each job a fresh `tmp/waiter.*` directory as [waiter-launch.md § Launch](waiter-launch.md#launch) describes. Use its absolute path as `[RUN_DIR]` and keep the request and brief readable there or at their original paths until the job ends. Run one job per request:

   ```bash
   .agents/skills/orch/scripts/orch-runtime launch-job --name launch-[ITEM_KEY] --run [RUN_DIR]/launch -- .agents/skills/orch/scripts/orch-runtime op --fleet --effect-exit --request [REQUEST_FILE] < /dev/null
   ```

   - A `launch-job` exit of 0 means the job started. Exit 75 means it may have started. Keep the run on either exit and start other eligible items while it runs. On `job-launch-failed`, report the launcher cause and read any run files it left.
   - As jobs finish, read each `launch.exit` and the `op` JSON reply in `launch.log`. Interpret the recorded exit through the `op` outcome rules below only when both reads succeed. While the outcome is unread and the recorded runner may still be live, keep the job in flight.
   - When a launch job ends without a readable `op` outcome, report the interruption and any cause in `launch.log` or `launch.err`. If `op` may have run, inspect the fleet record and let reconcile settle any open launch intent as in [oversee.md § Controller start and adoption](../workflows/oversee.md#controller-start-and-adoption) before another launch of that item.
   - Read the `op` outcome on either route. Exit 0 confirms the launch unless `.result.report.op` reads `joined`, which adds no lane. Exit 3 is a failed launch, with its cause in `.result.effect.report.intent.observation`. Exit 75 leaves an intent open for reconcile. Exit 1 is a refusal.
   - An `op` refusal whose diagnostic names `persisted_intent=` recorded its intent. Read that intent as [oversee.md § Controller start and adoption](../workflows/oversee.md#controller-start-and-adoption) says. An `op` refusal with no such field recorded no intent for the request.
   - A hosted `op` that exits 1 with `.refusal.key` `record-changed` gets one repeat of the same request in a fresh job under the same bounds. A repeat against a matching open intent reconciles that intent. Report a second `record-changed` and end the launch attempt.
   - Route other refusals through [lane-directive.md § Launch gate](lane-directive.md#launch-gate).

**Placement.**

- Through the preference walk, a Claude-class lane takes a Claude cloud entry first while its grant admits it, then the Codex fallback.
- Add no cloud session while the control host's available memory is under 2 GB or its kernel `oom_kill` count has risen, and tell the owner when either holds.
- The overseer reads these measurements itself; the launch does not.
- Each cloud session adds pull-request and stall checks to the watch, takes directives through the session channel, and stays out of the mail pass.
- Once its pull request is approved, it needs one landing lane on the fleet host.
- A Claude cloud review or audit is item work: launch it with `host` `claude-cloud` and its brief file.

Before each launch, read `.agents/skills/orch/scripts/orch-runtime host resolve`: any value but `local` makes a hosted fleet.

- A cloud entry's request names `host` `claude-cloud`; another hosted launch names `host` `[HOST]`.
- An approved cloud pull request's landing lane follows the `land=` word of `orch-runtime host --host [HOST] capabilities`. `land=handoff` launches it on this host, naming no `host`; `land=lane` names `host` `[HOST]`.
- Only `oversee` and `handoff` launch a hosted lane.
- On a hosted fleet every item's work launches as a hosted lane through this directive ([SKILL.md](../SKILL.md) § The Cycle, Item work stays in lanes).
- A local lane still opens in tmux under a Herdr controller. The [tmux session rules](lane-directive.md#tmux-session) resolve its server.
- On a provider declaring `pane=local`, use the recorded tmux window on the control host. On a provider declaring `pane=verb`, the provider starts the worker on its own terminal. A tmux launch host can open the provider's viewer in a fleet window. With `AGENT_RUNTIME_HOST=hc`, a `pane=verb` launch opens no such window. See [Launch on a provider](#launch-on-a-provider) for the start and confirmation steps.
- Use the provider selected by `ORCH_LANE_HOST` and its owner's runbook for deployment and operator access. For Fleet, use the Reach a worker section in [Hosted oversight](../docs/hosted-oversight.html) to identify the worker's backend before following the [Fleet runbook](https://github.com/vanillagreencom/fleet/blob/main/docs/runbook.md) for `fleet attach`.
- Use [Recovery relaunch](lane-directive.md#recovery-relaunch) for a dead, walled or handed-off lane. A hosted recovery uses the recorded provider and its `create --relaunch` path, including when the controller has no lane viewer. A local recovery resolves the recorded tmux endpoint.

**Filed review floor.** Launch an item with the filed floor from [directed-change.md § Escape](directed-change.md#escape) in its own local or hosted orch lane. Pass over Claude cloud. Wait if the shared-files read finds a holder of its paths or a tie to a lane carrying its blockers. Recheck those holds before every launch attempt.

**The brief.**

- For a verified mirror take-over, place one `Approved Triage scope: [JSON]` line in every launch and relaunch brief. The compact JSON contains `uuid`, `ask`, `answer` and the exact approved `body` from the fleet decision. Tmux admission checks that binding and uses the approved body's Location. On a harness-managed surface compare the same fields before launch. Obtain a new ruling before material scope changes.
- For an implementation phase, the brief is the one § Item Tier assigned, or its `github [OWNER/REPO]#[N]` spelling. Add `Model class: top` with its reason, or `Model class: fast`, only as [Model class](skill-rules.md#model-class) permits.
- For a filed review floor, put this instruction before the work in the brief. "If this brief arrives as a `joined` directive, leave the item out of your dev rounds and pull request. Confirm the item is unstarted for the overseer's [unjoin route](lane-directive.md#a-joined-launch)." If the locked launch returns `joined`, take that route and wait until the holder releases the paths and clears any blocker tie before trying again. If unjoin refuses, keep the item held and report the refusal.
- For a `claude-cloud` launch, the brief is the item body and the complete tier line, with the approved scope line for a mirror take-over, under [skill-rules.md § Coordination](skill-rules.md#coordination) for the session channel; the launch appends the cloud session words.
- `/orch` slash syntax does nothing in Codex.
  - A Codex CLI lane takes the prose form `Read .agents/skills/orch/SKILL.md and execute the orch start workflow for [ITEM]`.
  - A Codex Desktop thread takes `$orch start [ITEM]` ([handoff.md](../workflows/handoff.md) § 2).
  - A Pi lane takes `/skill:orch start [ITEM]`.
  - A Copilot CLI lane takes the Codex CLI prose form, which the launch passes as the value of `-i`.
  - At the `micro` and `small` tiers each form names the tier's `brief=` word in place of `start` ([lane-directive.md § Brief file](lane-directive.md#brief-file)).
- The brief names the implementer [dev § Implementer selection](../../dev/SKILL.md#implementer-selection) selects, and follows [skill-rules.md § Private settings](skill-rules.md#private-settings).
- It names the overseer, the status file `tmp/lane-status-[ISSUE_ID].md` and the mailbox `tmp/lane-mail/[ISSUE_ID]/`, both under the lane's worktree.
- It directs the lane to keep the status file current with:
  - its step on a `Step:` line, which the watch reads for `lane-long`;
  - its blocker;
  - its handoff paths;
  - validation minutes per round;
  - the `Review:` line [review-pr.md](../workflows/review-pr.md) § 1 and § 9 and [submit-pr.md](../workflows/submit-pr.md) § 2 write;
  - and one merge-attempt record. That record holds the attempt's exit, its exact `--expected-head` value and the `merge-route: admin|queue cause=...` line it returned.
- Later rewrites keep the review line and that record.
- The lane follows [skill-rules.md § Coordination](skill-rules.md#coordination) for issue proposals and every ask. It plans without a spawned harness child, as the dev skill's per-harness rows state.
- The brief carries no authorization line. The `stages[].authorization` row of [workflow-state.md § Field Definitions](../schemas/workflow-state.md#field-definitions) states what a round close may name as the overseer's act; [dev-start.md § Close The Round's Stages](../workflows/dev-start.md#close-the-rounds-stages) writes it.
- The launch closes every brief with the texts [lane-directive.md § Brief file](lane-directive.md#brief-file) lists. Write none of them.
- A brief sent through surface 2's own launcher carries the output-mode sentence ([skill-rules.md § Lane Output](skill-rules.md#lane-output)) that `orch-env ORCH_LANE_OUTPUT quiet` selects.

A brief naming design and implementation runs both in one lane.

- A phase boundary is a handoff, never a relaunch.
- A design-only phase exists only where the consumer's design-review trigger names it.
  - Its brief names the outcome, the admitted source and scratch paths, the required artifacts and the acceptance owner.
  - It sends no unstarted design phase through `start`'s implementation preparation.
  - It keeps the status, mailbox, context and admission outputs at their required paths.
- A design-only lane reads its brief and the recorded handoff.
- An opinion that lacks an input says so and nothing more.

## Launch on a provider

- The launch admits a provider host only on a `launch=ssh` line.
- Every create, a relaunch included, gets the account's config directory as `--account`.
- The provider's `remote-prefix` supplies the account variables and credentials. The harness command carries lane variables such as `KENDEX_LANE_ORIGIN`.

After `create`, and after `wait` for an accepted create, the launch reads and writes these host files through `cat` and `put`:

- Claude, under full bypass:
  - On a provider with home-relative transfers, set `skipDangerousModePermissionPrompt` to `true` in `.claude/settings.json` where absent and keep every other key.
  - A recorded `false` refuses the launch.
  - On a confined provider, the operator's bypass posture supplies consent through Claude's per-launch `--settings` overlay and leaves the account settings untouched.
- Pi:
  - `settings.json` under the Pi root and `.pi/settings.json` in the worktree, then the pi-hooks carrier they load ([pi-runtime.md](pi-runtime.md)).
  - The launch reads each file under the Pi root through `pi-root`, else through the root Pi starts from.
  - It matches package places and absolute selection patterns, those of a `pi config --local` override included, against paths under the root Pi starts from.
- Copilot:
  - Under the Copilot home (`copilot-home=`, else `.copilot`): the context reader extension `extensions/kendex-lane-context/extension.mjs` and `enabledFeatureFlags.EXTENSIONS` in `settings.json`; then the lane-mail hooks registered in the worktree or the home.
  - A confined provider must supply an in-root `copilot-home` for these checks.
- Codex: none. Every Codex command the launch builds carries `--dangerously-bypass-hook-trust`.

The launch then verifies the [launch record](../schemas/lane-host.md#launch-record).

A Copilot launch naming a model next reads the host's Copilot model list, through its own ssh exec rather than `cat`:

```text
ssh -T -o BatchMode=yes -o ConnectTimeout=SECS -- TARGET 'READ_PREFIX LINE'
```

- `READ_PREFIX` is `read-prefix`, and `LINE` starts `copilot --headless --stdio --no-auto-update` in the worktree with the session's environment, shell-quoted as one word.
- The lane starts with `--context long_context` only where that list prices the model the same at both tiers.
- A create with no `read-prefix`, or a read that fails, starts the lane with no `--context`, on the host's own `contextTier`, and records the cause on the launch as `copilot_model_list_unavailable`.

The launch then builds the command:

```text
ssh -t|-T -o BatchMode=yes -o ConnectTimeout=SECS -- TARGET 'PREFIX LINE'
```

- `TARGET` is `ssh-target` and `PREFIX` is `remote-prefix`.
- `LINE` is the harness command for the worktree at `path`, shell-quoted as one word, with the brief inline.
- `SECS` is `AGENT_RUNTIME_TMUX_VERIFY_SECS`.
- The client answers no host-key, password or passphrase prompt.

Where the command runs:

- On a `pane=local` host, the command runs with `-t` in the lane's window on the fleet's tmux server.
- On a `pane=verb` host, the command runs with `-T` on the control machine; `PREFIX` starts the harness in a session the provider owns, and returns.
  1. The launch then confirms the harness through `status` and `capture`.
  2. It asks `viewer-prefix`.
  3. It opens the lane's window. When the provider returns a viewer line, the launch sets `@lane-viewer-command` to that line. On exit `2` from `viewer-prefix`, the window opens without the option.

  Under the `hc` launch host (`AGENT_RUNTIME_HOST=hc`) the launch stops after step 1: it asks no `viewer-prefix`, opens no window, and records the lane as a viewer (`viewer: true`) with no window or pane.

  Any failure from the exec onward asks `stop`.

A Pi lane on a `github-copilot/` model copies these variables from the login shell into the pane's tmux session before the harness starts: each one the `github-copilot` provider in the Pi root's `models.json` names in its key or header values, and `HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY`, `NODE_EXTRA_CA_CERTS`, `SSL_CERT_FILE` and `NODE_USE_ENV_PROXY`. A provider puts those variables in the host login profile.

Every hosted launch starts the harness fresh. The lane's context continues through the item's handoff record on the host.

## Lane record

[Overseer takeover § Fleet state address](../workflows/oversee-takeover.md#fleet-state-address) gives the fleet state address.

- On the tmux surface the launch records every lane it launches or relaunches as one `lanes[]` entry; write nothing by hand.
- A launch needs the state, which [oversee.md § Controller start and adoption](../workflows/oversee.md#controller-start-and-adoption) step 1 creates.
- [lane-directive.md § Tmux session](lane-directive.md#tmux-session) names the tmux session lane windows open in.

A record's `item` is `[ITEM_KEY]` throughout oversee.md and this reference, as the launch request and the watch name it: the Linear id for a Linear item and `issue-N` for a GitHub item. It is never the `[OWNER/REPO]#[N]` the brief spells.

On surfaces 2 and 3 the overseer's first written record creates the state: a surface-2 lane record below, or a `fleet_log` or `triaged` entry ([oversee-events.md](oversee-events.md)). Before that first write, where `state exists --fleet` answers false, run `state init --fleet`.

On surface 2, record the lane after an item's first launch, with `window` null.

- `[OBLIGATION_OR_NULL]` is the accepted object from [Obligation lineage](lane-directive.md#obligation-lineage), or JSON `null` when unknown.
- `[NOW]` is `date -u +%Y-%m-%dT%H:%M:%SZ`, read before the launch it stamps.

```bash
.agents/skills/orch/scripts/orch-runtime op --fleet --request-json '{"op":"record-surface-lane","step":"create","lane":{"item":"[ITEM_KEY]","tracker":"[TRACKER]","repo":"[OWNER/REPO_OR_NULL]","harness":"[HARNESS]","window":null,"account":null,"host":null,"mail_root":"[LANE_WORKTREE]","surface":"[SURFACE]","model":"[MODEL]","session_id":null,"launched_at":"[NOW]","status":"running","obligation":[OBLIGATION_OR_NULL]}}'
```

For a recorded surface-2 item, write the changed fields to `tmp/lane-merge-[ITEM_KEY].json` with the harness file tool, and merge them.

- Each field the file names replaces the record's.
- Its `obligation` binds once ([lane-directive.md § Obligation lineage](lane-directive.md#obligation-lineage)): state one only from the accepted directive.
- Never append a second record for an item, and never replace a record whole.
- A relaunch and a handoff keep `launched_at`. A fresh launch can renew it, keeping the obligation and the previous cycle.

```bash
.agents/skills/orch/scripts/orch-runtime op --fleet --request-json '{"op":"record-surface-lane","step":"merge","item":"[ITEM_KEY]","file":"tmp/lane-merge-[ITEM_KEY].json"}'
```

```bash
.agents/skills/orch/scripts/orch-runtime state get --fleet /lanes/0/launched_at
```

- `mail_root` is the lane's worktree path as its own host sees it.
- The lane's status file is `[MAIL_ROOT]/tmp/lane-status-[ISSUE_ID].md`.
- A mailbox call for a lane whose record carries `host`, or whose `mail_root` is a worktree of another repository, takes the route of [oversee-lanes.md § Talking to a lane](oversee-lanes.md#talking-to-a-lane).
- A hosted lane's provider reads run as `orch-runtime host --host [HOST] cat` or `touch`. A lane on this host needs neither.
