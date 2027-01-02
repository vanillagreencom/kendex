# Jarvis session and task commands

Read by section, only for the step that needs it: [Session command](#session-command) when starting, stopping, attaching to or handing over the managed Jarvis session, or when a `jarvis-session` answer needs its meaning, and [Task command](#task-command) when launching a Jarvis task, or when a `task` answer needs its meaning.

## Session command

- Start, resume and succession read the published launch environment from the systemd user manager on Linux and from launchd's caller context on macOS.
  - Shell-only exports do not reach a managed session.
  - `environment()` in `scripts/lib/session.py` owns the list of supported names; extend it through a package change.
  - A failed source read refuses launch before handover. Status and Stop stay available.
  - The selected account's launch owner supplies credentials and harness identity. Only Pi can keep the caller's explicit `CLAUDE_CONFIG_DIR`, for its Claude provider.
- The account judge reads the machine's `kendex/account-policy.env` for each session or task pick. When present, the file supplies `AGENT_RUNTIME_ACCOUNT_ALIASES`, `AGENT_RUNTIME_ACCOUNT_EXCLUDE` and `AGENT_RUNTIME_ACCOUNT_RETIRE`. When absent, the judge uses the existing settings sources, including the published launch environment. See [Accounts](../../orch/references/settings.md#accounts) for the file location and format.
- Before the first Start with Copilot CLI, follow [Copilot folder trust](home-layout.md#copilot-folder-trust) unless the home's `JARVIS_UNATTENDED_HARNESSES` names `copilot`.
- Before the first Start with Claude Code in a home whose `JARVIS_UNATTENDED_HARNESSES` names `claude`, follow [Claude Code bypass consent](home-layout.md#claude-code-bypass-consent).
- `JARVIS_UNATTENDED_HARNESSES`, in the home's `kendex.settings.toml` `[env]`, lists comma-separated the start harnesses whose managed session runs with nobody at its pane.
  - The setting is read only when `jarvis-session start` builds a fresh launch or hands an adopted session over. That launch gives each named harness the full-bypass permission words orch writes for overseers: `--dangerously-skip-permissions` on Claude Code, `--dangerously-bypass-approvals-and-sandbox` on Codex and `--allow-all` on Copilot CLI. Every other start keeps the controller's posture: for Claude Code, the mode its session rows last stated, as [workflow-state.md § Controller](../../orch/schemas/workflow-state.md#controller) sets out; for any other harness, the recorded posture.
  - Pi has no such word.
  - An adopted start, one with `--adopt-pane` or `--adopt-terminal`, records a Claude Code session's posture from the permission mode its session rows last stated for the conversation adopted. It records that rows file and creates its directory, so the session's next prompt or turn end writes there. With no mode stated, it records the cause in `permission_unread` and no posture, and the successor choice for a handover refuses `permission-unread`, an unattended harness's handover included. A prompt or a turn end that states a mode clears every cause but `conversation-mismatch`, which needs the session adopted again. With no mode stated and the checkout of the session's directory unread, it refuses `checkout-unresolved` and adopts nothing.
  - A Codex, Copilot CLI or Pi adopted start, and a Claude Code one on a host with no `/proc` (where `--adopt-pane` gives no directory to find the rows in), records the posture read from the session's own launch words. Where those cannot be read, as on a host with no `/proc`, it keeps the posture already recorded for that same pane and process where that record names one, and records the harness's native defaults otherwise.
  - An adopted start that hands over to the same harness keeps the adopted posture. When `JARVIS_UNATTENDED_HARNESSES` names the adopted harness, the immediate handover requests full bypass.
  - A `succeed` successor on the same harness keeps the predecessor's posture and native permission words: for Claude Code, the mode its session rows last stated, mapped onto its recorded words; for any other harness, the recorded posture.
  - For a successor on another harness, the walk over `AGENT_RUNTIME_CONTROLLER_PREFERENCE` requires the target's bypass word. When `AGENT_RUNTIME_LAUNCH_PERMISSION` is set, its `bypass` value authorizes the move. When the setting is unset, the predecessor needs a transferable full-bypass posture.
  - Per-account setup, such as Claude Code bypass consent, applies to every account that the preference can pick for a bypass launch.
  - The [settings example](../kendex.settings.toml.example) states its empty default.
- Start the controller through `.agents/skills/jarvis/scripts/jarvis-session start --home HOME --harness claude|codex|copilot|pi --account DIR --mode resume|new --origin manual`.
  - Use the Jarvis package installed in HOME.
  - Supply the account directory for the selected app.
  - Start refuses `account-walled` when the accounts judge reads a spent account where Start would open: the recorded account a resume keeps, or the account `--account` names. A spent account has used 100 percent of its monthly, weekly or model window, or its plan has ended. The detail names that account.
  - Start makes that refusal before it records the start, so Start records no failure. Where no controller runs, status keeps its reading.
- Start and `succeed` open the controller on the host agent-runtime's `AGENT_RUNTIME_HOST` names: a pane of the home's private tmux server by default, or a terminal on the selected Herdr core where it reads `hc`.
  - On macOS, start the Herdr core directly, as from an SSH session. Jarvis refuses cores started through launchd because Herdr restores its config environment after exec and Darwin exposes only the exec environment.
  - The caller's environment outranks the home's `kendex.settings.toml` `[env]` for that name.
  - To move a running seat to the other host, change the setting and run `succeed`. agent-runtime's mixed-host hand-over opens the successor there and then retires the predecessor.
- Append `--model MODEL --effort LEVEL`, both or neither, to launch a stated model.
  - `MODEL` accepts the model class or native model spelling the task command takes.
  - The session records the pair as its choice.
  - Start refuses a Pi model that spends another app's account, a `pi-claude/` model.
  - A succession that falls back to the recorded account keeps that choice.
  - Without the pair, a resumed session keeps its recorded choice, and a new one runs the app's default model.
  - A running session with another or no recorded choice starts new context, as an account change does.
- A consumer can append `--brief-file PATH`, its private instructions on one printable line.
  - After the harness confirms its native identity, the session command delivers those instructions with Start.
  - The session record keeps them, so every successor, a `succeed` retry included, receives them with its Start brief.
  - The consumer can remove the file once Start answers.
  - A session started without `--brief-file` or `--keep-brief` gives its successors the Start brief alone.
  - `--keep-brief` keeps the instructions the record already holds. It refuses beside `--brief-file`, `--adopt-pane` or `--adopt-terminal`.
  - This route starts no repository overseer workflow.
- To move a Jarvis session that runs outside this package onto it, run Start from inside that session with `--mode new --origin manual --adopt-pid PID` and one of `--adopt-pane PANE` or `--adopt-terminal ADDRESS`.
  - PANE is the session's tmux pane id, such as `%3`, on the server the caller's `$TMUX` names.
  - ADDRESS is the session's Herdr terminal by its local id, such as `t7`, as `hc ls` lists it on the core the caller's `hc` selects.
  - PID is the harness process the person runs there, or a process that runs inside it.
  - Start refuses, before saving or stopping anything, when the home's record names a running or starting controller, when the pane or terminal is missing or finished, when agent-runtime reads no supported harness in it or two at the same nearest depth, or when PID is neither that harness nor runs inside it.
  - Start's own arguments select the successor's app, account, model and brief.
  - The command then follows [Succession](../workflows/session.md#succession). It updates `state/handoff.md` for Start and ends that process by its process identity. The successor opens where a fresh Start opens one, and the caller's other panes and terminals stay as they are.
  - Start answers once the hand-over settles, as `succeed` does, and status reads as it does for succession.
  - A retry is `succeed`, which selects the successor through orch's walk, not Start's arguments.
- Read `.agents/skills/jarvis/scripts/jarvis-session status --home HOME` for the recorded session.
  - A `starting` answer means a fact Start waits for, such as the native identity or the session's taking of the Start brief, is still unconfirmed.
  - While a controller is live, status also prints the attach command on stderr.
  - `--mark-unread` adds the boolean `unread` and the recorded controller's identity, `controller`, to the answer. `unread` is true only where status could not make its read, such as a runtime refusal or an unreadable record: the state and reason then name that failure, not the controller. A recorded Start failure reads false. `controller` holds the recorded `session_id`, `pane` and `server_start`, and is null where the read is unread or records no controller. For a controller on Herdr, `pane` holds its terminal's address and `server_start` is null. Without the flag the answer keeps its key set.
  - Status starts and stops nothing.
- `.agents/skills/jarvis/scripts/jarvis-session attach --home HOME` puts the caller's terminal on the live controller, in tmux or on Herdr, under [Attach](home-layout.md#attach).
  - The Herdr attach is local: it takes no account check or lifecycle lock.
  - A refusal exits 1, and its line names the cause; `terminal-unresolved` means `xdg-terminal-exec` is not on PATH. On Herdr, `hc-missing` means `hc` is not on PATH, `core-unread` that the core could not be read, its line naming why: hc's exit and first error line, an hc call that did not run or end, an answer that is not JSON, or an answer with no core id, and `core-mismatch` that the core `hc` reads, at the recorded socket or else the one the caller's `hc` selects, is not the recorded one.
  - With no live controller, it starts nothing.
- `.agents/skills/jarvis/scripts/jarvis-session report-due --home HOME` reads orch's derived schedule under [Control-host events: Delivery](control-host-events.md#delivery).
  - Succession retains the controller's original session start.
  - When adopting the [progress checkpoint](../workflows/session.md#progress-checkpoint) in an already running session, repeat its Start command once to establish the start floor.
- On a satellite, `jarvis-session forward --home HOME --record PATH` forwards an owner request to the main, under [Agent reach: Forward](agent-reach.md#forward).
- Use `jarvis-session forward-drain --home HOME` under [Agent reach: Status](agent-reach.md#status).
- Wait for one forward's answer with `jarvis-session forward-wait --home HOME --key KEY` under [Agent reach: Forward](agent-reach.md#forward).
- Add `--question SEEN` to also wake on an open spoken question whose ID differs from `SEEN`. Start with `none`. The wait exits 0 with `state` `question` and the `question` object shown on the request in status. A final answer takes precedence. When the wait reports a marked final answer, it carries `screen_only: true` as the status answer does.
- Read `jarvis-session status --home HOME --main --agent` for agent forwarding status. It replaces every marked answer's body with a screen reminder and keeps its request, answer ID and mark. The local console uses `status --main` to display the marked text on-device.
  - The satellite's `standing.forward` reports whether this `jarvis-session` supports standing forward records. `standing.drain` reports support from the package copy that last ran `forward-drain --collection`.
  - `standing.drain` reads `null` until a collection records support and whenever an older copy replaces that collection without the field. Ordinary `forward` and `forward-drain` calls leave the recorded capability as it is.
  - Offer Always allow only when both fields are `true`.
- See [Agent reach: Status](agent-reach.md#status) for the satellite's `forward_confirm` field and kept answers.

- While the main session is unregistered, a request whose receipt was lost reads `queued` with `overseer-absent`, though the main already holds it. The next delivery or the answer settles it.
- Stop through `.agents/skills/jarvis/scripts/jarvis-session stop --home HOME`.
  - An app that turns Jarvis off uses `--origin app-off`.
  - Only `start --origin app-on` clears that Off.
  - A boot caller uses `start --origin boot`; a repeated call in the same login does not start another session.
- A controller whose harness process exited without a Stop, as after a crash or a `/logout`, reads `stopped` with reason `ended`. A recorded controller whose record holds a Start failure reads that failure: `failed` with `launch-failed`, or `blocked` with `sign-in-required`. The [watch loop](control-host-events.md#delivery) starts either again by this route:
  1. Start with `--mode resume --origin manual --keep-brief` on the recorded harness and account.
  2. If that Start refuses, at once, as with `account-walled`, or once its detached start records the refusal, run `jarvis-session succeed --home HOME --exited`. It hands the exited controller over to the next account the walk picks, never the recorded one, and retires nothing live.
     - `--exited` refuses `record-unreadable` while the controller runs, while a start is open, and after a Stop. After an app-off Stop it refuses `app-off`. During an open hand-over it answers `handing-over`, as every `succeed` does.
- The Jarvis session goes on after a stop with nobody typing. agent-runtime decides ordinary recovery: its stop table for a provider stop, its account walk for a limit or an ended sign-in.
  - A recovery move can proceed with a missing or blank handoff. Start receives a note that the last session wrote none, with its recorded session ID when available. Each recovery refreshes the note for its own predecessor while the note stands alone. A planned hand-over reports `handoff-missing` for a missing handoff or a standalone recovery note, and `handoff-empty` for a blank handoff.
  - The controller sends failed hand-over details to the Jarvis inbox as data from agent-runtime. The [watch loop](control-host-events.md#delivery) sends any separate notice the owner receives.
  1. A provider stop, such as an overload, a server error, a broken stream, a dropped connection or a safety flag, resumes the same session at each watch check for up to 30 minutes. After that it moves the session to the first entry with room on another provider. With no such entry, a walk that refused, or succession off, it keeps resuming at each check. A walk that chose none past an entry it read unread is one with no such entry.
  2. An exited harness starts again with its session resumed, by the route above.
  3. A usage limit moves the session to another account with room. With none, the session waits for its account's reset and resumes there.
  4. An ended sign-in moves the session to another account and sends the owner's channel one notice naming the account.
  5. A limit or an ended sign-in that no account can take over, with no known reset, leaves the session where it stopped and sends the owner's channel one notice with its cause.
- The watch runs `jarvis-session succeed --home HOME --policy-failed CONTROLLER_JSON` for a Copilot pane with a confirmed managed policy failure. The command checks that the observed controller still owns the pane and the pane still reads `managed-policy-failed`.
  - The session runs `agent-runtime controller successor --mark dead` without recording an account wall or resuming the failed turn. The runtime walks the configured preference in order, with the caller's entry last. It lets that entry use the recorded account if the account is eligible and the launch check confirms measured room. Otherwise it excludes the recorded account from the walk.
  - A refused preparation or a walk with no successor can retry. After submission, the session reconciles any open transfer and retries on the same binding only if the runtime records a new failure for the attempted account. The runtime retires the still-live predecessor only after it confirms the successor.
- The [watch loop](control-host-events.md#delivery) takes a provider stop by running `jarvis-session succeed --home HOME --provider-stop SESSION PANE`, with `--since S --last L` where an earlier answer named the episode. SESSION and PANE name the recorded controller.
  - It runs `agent-runtime controller successor --stop provider` only where the pane reads idle. A working pane, such as one running the turn the last resume started, answers `provider_recovery` `busy` and decides nothing.
  - A pane in any other state, at a dialog or unjudged among them, answers `failed` with `handover-failed`, and the detail names the state.
  - A `resume` types a continue line into the same pane, and answers `resumed`, or `unconfirmed` where no turn confirmed the line.
  - A resume whose walk refused or read an entry unread prints one `jarvis-session: provider-walk=KEY` line, and its answer carries that key as `provider_walk`.
  - A `move-provider` hands the session over to the successor the decision chose, retired as a walled session is, and answers `moved`. A successor that fails is passed for the next one the decision chooses.
  - A `resumed`, `unconfirmed` or `moved` answer carries the `episode` the decision named. A refusal carries none, and the watch keeps the episode it held.
  - A move whose next decision chooses no successor refuses `handover-failed`. Its detail names the policy file, assignment line when available, and cause for a policy refusal, and names the walk key ahead of the accounts tried for other refused or unread walks.
- After a machine restart, or once a tmux server holding the delegate, an overseer or a lane is gone, run `.agents/skills/jarvis/scripts/jarvis-session resume --home HOME`.
  - It resumes the recorded delegate first, through Start's resume of its recorded conversation. It never opens a new conversation.
  - It then relaunches each lane whose record reads `running`, and each lane recorded `stopped` with `restart_closed`, through `orch-runtime lane relaunch --fleet ITEM` run from its checkout, in each checkout `kendex project list --json` registers. It leaves a lane hosted on another machine as it is.
  - It then resumes the overseer of each registered checkout, through `orch-runtime resume-controller --fleet` run from that checkout. It skips the home's own controller, which is the delegate, and a controller stopped on purpose.
    - That resume brings the checkout to the landed base once its start judges the predecessor gone, before the overseer opens.
    - Where the checkout did not follow and the overseer still started, its line reads `refused` with `cause=sync-base-REASON`. `sync-base-dirty` is a checkout with tracked changes that `sync-base` refused to move. `sync-base-not-run` is a start that never reached the sync, as one that reconciled an earlier open start.
    - A failed or unconfirmed resume carries a `base=` field with the same key only where the checkout did not follow. Where the sync succeeded, its line has no `base=` field.
    - Before any `sync-base` after either line, read [orch oversee.md § Controller start and adoption](../../orch/workflows/oversee.md#controller-start-and-adoption) step 9: it says when a sync may run.
  - Each session starts only after the one before it ends, so the command runs past the 60-second bound an app gives Start.
  - It does nothing to a session that still runs and prints it `resumed`: a delegate Start answers `existing`, an overseer whose start fails `controller-resume-failed` with `note=overseer-live`, and a lane refused `lane-live`.
  - A lane whose launch failed after its close, `launch-failed ... close=ID` at exit 3, is left `stopped` with `restart_closed`. A rerun relaunches it, and `lane relaunch` sends its launch alone. The rerun prints `resumed` or `refused` for it.
  - A lane whose launch is still open after its close, `launch-unconfirmed ... close=ID` at exit 75, is left `preparing` until its reconcile settles it. A rerun prints no line for it while it reads `preparing`.
  - It prints one line per session on stdout: `resumed kind=delegate|overseer|lane checkout=PATH`, with `item=KEY` for a lane, or `refused` with the same fields, then `cause=KEY` and the refusal's own fields. A refusal's field named `kind` or `cause`, or one naming the line's own field with another value, reads `orch_NAME`, such as `orch_cause=`.
  - A relaunched lane's `resumed` line adds `route=resume` or `route=fresh`, as orch's outcome line names it. A `fresh` lane started a new conversation: check its work. A lane that was still running carries no `route`.
  - A delegate's cause is the reason Start answers, such as `new-no-record`, `app-off` or `launch-failed`.
  - An overseer's or a lane's cause is orch's refusal key. Where a close, launch or resume failed or is unconfirmed, it is the key that leads orch's outcome line, with that line's fields.
  - An overseer's, a lane's or a fleet's `orch-runtime` call that cannot start or does not end has cause `unanswered`, and an answer with no key it can read has cause `answer-unread` with `exit=N`. A delegate's call that cannot start or does not end has cause `record-unreadable`.
  - A registry it cannot read prints `refused kind=projects cause=project-list-unread`. A checkout whose fleet it cannot read prints `refused kind=fleet`.
  - A registered checkout `kendex project list --json` lists as `folder-not-found`, `not-a-folder`, `unreadable` or `git-unclassified` prints `refused kind=fleet checkout=PATH cause=STATE`, as a volume not mounted yet leaves it.
  - It exits 0 when every line reads `resumed`, and 1 otherwise.

## Spoken answers

Run `jarvis-session forward-answer --home HOME --record PATH` on the computer that showed the question. The file holds one JSON object with `v` set to `1`, the request `key`, the `question` envelope ID, its `digest`, `answer` (`yes` or `no`) and a `confirmation` object. The confirmation has the forward record's `ref` and UTC `at`, and `method` set to `voice` or `physical`.

On a satellite take the key and question from `status --main --agent`. On the main use the request's envelope ID as the key and read the ask's `id`, `text` and `deadline` through `lane-mail events --agent`. The digest is lowercase SHA-256 hex over exactly the decoded UTF-8 `text` bytes. The question's `expires_at` is its deadline in UTC `YYYY-MM-DDTHH:MM:SSZ`.

- Exit 0 returns `v`, `key`, `question`, `answer`, `state` `accepted` and the answer's `envelope` ID. The answer lands immediately with `caller=unproved`.
- Exit 2 prints `jarvis-session: forward-answer=refused cause=KEY`. `record-unreadable` and `record-invalid` mean the file or record failed validation. `approval-off` or `setting-invalid` means the route is unavailable. A satellite sends only for an open forward at its current destination with the same question ID still saved. Otherwise it refuses `question-unknown` before sending. The main decides whether to accept a sent answer under its mailbox lock, even if the satellite closes the forward while the answer is on its way. The mailbox can refuse `question-unknown`, `question-closed`, `question-answered`, `question-changed` or `question-expired`. A refusal appends nothing.
- Exit 75 returns `state` `unconfirmed` with `cause`. Retry with the identical record. On a satellite, if a collection cleared the saved question, the retry returns `question-unknown` without determining whether the earlier answer landed. If the main returns `question-answered`, some answer stands, which may be a `no` or a Slack reply. Wait for the main to report the request's outcome.

## Task command

### Desktop task route

- Launch a task with `.agents/skills/jarvis/scripts/task launch --home HOME --name NAME --harness claude|codex|copilot|pi --model MODEL --task-file PATH --result-file PATH`.
  - The managed Jarvis session must be running.
  - Use the same command for each harness.
  - `MODEL` accepts the model class or native model spelling; Pi uses its provider/model spelling.
  - Add `--effort LEVEL` unless high is the intended effort.
  - The lane selector chooses the account. Add `--account DIR` to ask that selector about a named account.
  - A Pi model naming a provider no reader measures, such as an `openai/` model paid by its API key, takes `--account` naming the Pi root that holds the key.
    - The key counts only where the root holds it: a key exported in the caller's environment never reaches the task window.
    - The launch starts where `pi auth check --no-refresh` reads the key ready, and the task record's `reading` is `unmeasured`; on a measured account it is `measured`.
    - The check runs no `!command` key and renews no expired sign-in, and either one reads ready. The command stays in the person's file and runs only inside the task.
    - A `!command` key can therefore fail after the start. On Linux it fails if it needs a path or a socket that the task cannot reach.
    - A `!command` key that needs a variable such as `SSH_AUTH_SOCK` takes it from the task window, which inherits it from tmux. On Herdr it takes it from the Herdr core.
    - Without the key it refuses `account-unmeasured`, and the printed record's `refusal` carries `cause` `provider-key` with Pi's `status` and `reason`.
- Give a task that reads mail, web pages or other text from outside to Claude or Copilot, not to Pi.
- A Pi session that you open by hand is not protected from what a task on Pi wrote in the account's folder.
- Add `--short` for a task of a few minutes when every account of the harness is past the launch limit.
  - The selector then accepts an account with room left up to its wall (`agent-runtime accounts pick --max-pct 100`).
  - The projected wall still applies.
- Put the private brief in the task file.
  - Add one `--input PATH` for each other input.
  - The task reads that brief directly and writes its Output to the result file.
  - This route starts no repository overseer workflow.
- For an agent that reads mail, pages or files, put a reference to [Authority](decisions.md#authority) in its brief.
  - Require it to read that section before acting.
- Add `--cwd PATH` to start the harness in an existing directory and use its native instruction loading there.
  - Without it, the task starts in `HOME`, which a protected task reads and cannot write.
  - Relative task, input, result and working-directory paths resolve from the caller's directory.
  - Task records and scratch stay owned by the Jarvis home; the selected directory does not move them or the result destination.
  - An invalid or unavailable directory refuses before task allocation.
- Add `--browser` for browser work.
  - Each launch creates its own absolute scratch directory and browser profile beneath it.
  - The child receives `JARVIS_TASK_SCRATCH`, `JARVIS_BROWSER_PROFILE` and `JARVIS_BROWSER_PORT=0`, so Chromium allocates the profile's debugging endpoint; `jarvis-browser --port` reports the live port.
  - Downloads go to `downloads` in the task's scratch, so copy anything you need to the result folder before `task complete` removes the scratch.
  - Use that profile with the [browser guide](browser.md#profile-and-tabs).
- Name every path the task needs under [What a task can reach](#what-a-task-can-reach).
- Retain the returned task id.
  1. Read its record with `task status --home HOME --id ID`.
  2. Record the outcome with `task complete --home HOME --id ID --outcome succeeded|failed`. A succeeded task requires its result file.
     - A protected task runs this command itself. Inside, the command checks the result and records the outcome, and `task status` then reads the completion set and cleanup `null`.
     - The session that launched the task runs the command again to close the task. The first recorded outcome stands. `task cleanup` and `task cleanup --expired` close such a task too.
     - Run outside the task, complete stops the browser running on the task's profile and closes the task's window.
     - A succeeded task's scratch is removed, and its cleanup reads `done`.
     - A failed task's scratch stays for inspection, and its cleanup reads `kept`.
     - If complete refuses after it records the outcome, `task status` reads the completion set and cleanup `null`.
       1. Read the `refused=` reason. For `browser-running`, close the browser on the task's profile.
       2. Retry `task complete` with the same id. The retry runs the pending teardown on the recorded outcome, whatever `--outcome` it names.
  3. Check the result.
  4. Close task-owned browser work.
  5. For a failed task, run `task cleanup --home HOME --id ID` once its scratch is read. Cleanup closes any window still open, stops the browser running on its profile, and removes its scratch.

- `task cleanup --home HOME --expired` removes failed desktop task scratch once it has proof of terminal closure and the task has reached its 72-hour limit. It keeps result files and reports the cleaned ids in `cleaned`.
  - The limit starts at the recorded failure for a task completed normally. For `controller-ended`, it starts at the first confirmed disappearance of the terminal.
  - `kept` lists tasks whose closure is unproved, including older failed tasks with no launch record. Read their status and use `task cleanup --home HOME --id ID` for explicit cleanup of failed tasks. An unread terminal is also reported as a refusal.
  - A Herdr task whose harness is lost proves no closure until agent-runtime's stop reads its terminal gone. A terminal still standing under another program is reported as a `hc-program-mismatch` refusal that names it, and the task keeps its record and gets no closure stamp.
- A desktop launch records a running task only once the harness can take its brief.
  - When the account's harness cannot take it yet, the launch refuses `harness-setup-pending` or `harness-not-ready` and prints a `fix=` line naming the account and the steps to finish its setup.
- A desktop launch refused after task allocation prints its task id and keeps the failure cause.
  - Read that record with `task status`.
  - If cleanup is pending:
    1. Read its `reason`. Reason `browser-running` names a browser on the task's profile that could not be stopped.
    2. Close task-owned browser work.
    3. Retry `task cleanup`.
- A desktop task opens beside the controller, on its host: a window of the Jarvis tmux session, or a terminal on the controller's Herdr core. `task complete` and `task cleanup` close it when its harness ended.
  - On Herdr, a kept terminal whose harness is lost can still stand under another program. `task complete` and `task cleanup` then refuse with `hc-program-mismatch`, keep the task's record and name the terminal's address and core id for the owner to close.
- Desktop task windows in tmux open in the Jarvis session, so Stop ends them with it.
  - Once the controller has ended, Stop or Start ends a session that holds only task windows.
  - A session of that name that holds any other window stays, and Start then answers `name-conflict`.
  - An unfinished task whose window is gone reads `failed` with reason `controller-ended` and follows the same scratch retention.

The limits below cover only a protected Pi worker that orch starts on this computer. A Jarvis task on Pi uses the account's own files.

- A worker gets no model that `models.json` adds for OpenAI Codex or GitHub Copilot. A launch that names one refuses `pi-host-model-unavailable`. Name a model that Pi has without that file.
- A worker ignores an endpoint that `models.json` sets for OpenAI Codex or GitHub Copilot and goes to the provider directly. It still uses the headers and the model overrides in that file.
- The step that reads and renews a worker's sign-in counts a linked `settings.json` as absent, so it does not use the `httpProxy` in that file.

### What a task can reach

On Linux a desktop task runs protected. The harness and each program it starts see the system's programs, the user's installed tools, the task's account and the paths below. Every other path in the user's home reads as missing. A task on macOS and a harness started by hand run without this protection.

| Path | Named by | Access |
|---|---|---|
| Work folder | `--cwd` | write |
| Work folder without `--cwd` | `HOME` | read |
| Folder of the result file | `--result-file` | write |
| Scratch, with the task's tool caches | the launch | write |
| One more folder | `--write PATH`, once per folder | write |
| Task file and inputs | `--task-file`, `--input` | read |
| Extra input folders | `ORCH_LANE_READABLE` in the caller's environment, the Jarvis home's settings or user settings | read |
| Installed skills and the user's Git settings | the launch | read |
| Git folder of the main checkout, when the work folder is a linked worktree | the launch | read |

Settings files in the task's work folder do not count for `ORCH_LANE_READABLE`.

- Add the folders the work needs at launch. This task reads one repository and commits in another:

  ```bash
  .agents/skills/jarvis/scripts/task launch --home ~/jarvis --name "Update the notes" --harness claude --model standard --task-file brief.md --result-file ~/jarvis/results/notes.md --cwd ~/dev/notes --input ~/dev/app --write ~/dev/shared
  ```

- Add a repository with `--write` to let the task commit there. Give `--write` no bare repository. A linked worktree or a submodule keeps its history in another folder, so commits in one fail.
- `git config`, `git remote add` and `git push -u` fail inside a task. So do `git worktree add` in a repository that has linked checkouts and `git submodule add` in one that has submodules. The task reads a repository's Git settings, hooks, submodule folders and list of linked checkouts and cannot change them. A repository deeper inside a named folder does not have this protection.
- A small file `commondir` stays in the Git folder of each repository a task can write. Git commands outside the task work as before. `git rev-parse --git-common-dir` prints a full path there.
- In a repository a task can write, `.git` must be a real folder or file. Where it is a link, the task does not start, and the refusal has the cause `grant-git-link` and names the path.
- Your own link at `.git/hooks` or `.git/config` works.
- A start that lets a worker or a task write a folder records the links at the top of that folder, when the folder has no record yet. It does not record a link that the record of a folder around it refuses. The first start on a folder names each link that leads out of it in a `seat-links-trusted` line. A worker's launch prints that line. A task keeps it in its record, under `confinement`. Read it.
- Each later start compares the folder with its record. It refuses with `grant-link-changed` when a link that it needs leads to another place. It also refuses when a file or a folder stands in the place of a recorded link that Codex, Pi or Git runs code or reads instructions from, or when that link is gone. It refuses too when the start uses `.env.local` as its private settings file and a file stands there in the place of a recorded link.
- The refusal names the first such entry in `path=`. `changed=` names every entry of the folder that differs from the record: where its link led and what stands there now.
- If you made every change in `changed=` yourself, run the command that `fix=` names and start again. The command accepts what stands at the top of the folder. If you did not make one of the changes, do not run it. Find out what did, then put your link back. Where a folder around the folder has a record too, `fix=` names no command. Name the real path, or put the recorded link back.
- Where no record holds a link deeper in the folder, a path through that link must end in the same folder. For a worker, it can also end in a place that `ORCH_LANE_READABLE` names or in the `sources` folder of kendex's cache. Otherwise the start refuses with `grant-link-changed`, and `fix=` names no command. Name the real path instead.
- Two workers that run at the same time on one Codex account are not protected from each other.
- A session that you open by hand is not protected by this check.
- A task on this computer gives the same refusal for a link at `--task-file`, `--result-file`, `--input`, `--cwd` or `--write`, or on the way to that path, when an earlier task or worker could write the link's folder. `path=` names the link. Check where it leads. For a link at the top of that folder, do what `fix=` says, or name the real path. For a deeper link, name the real path. Your own links in other folders work.
- A new link at another name in a Codex or Pi account folder does not stop a start. The start leaves it out and names it in the same line. Codex can fail on that file until you run the command. One exception: a link in a Codex folder that leads outside the folders the start can write refuses with `linked-seat`. A link to an entry of the same name in a main Codex folder that the account already shares needs no command, when that entry is a file or a folder that Codex is known to use. A link to another account's sign-in file refuses with `linked-seat`.
- A Codex account folder holds an empty `config.toml`, `hooks.json`, `AGENTS.md`, `.env`, `hooks`, `rules` or `skills` after a protected start where it had none. Codex reads each as if it were absent. Write your own content in them as before.
- A start refuses with `grant-mount-changed` when a file it mounts changes three times while it starts, or when a path that you named changes then. Start again.
- A Codex start refuses with `launch-home-linked` when its private home, or a folder between that home and the account folder, is a link. `path=` names the link. Check where it leads, then remove it.
- Set `--cwd` to the narrowest folder that holds the work. With an explicit `--cwd` on `HOME`, or a result file directly in it, the task can change files there.
- A task cannot change the programs that start tasks. In the home that starts it, the task reads the skills folder, `kendex.settings.toml`, `.kendex` and the private settings file and cannot change them. Where the task can write that home, the launch makes an absent one empty. To change one of them, run the change in the home's own session. If one of them is a link, also the private settings file, a task that can write that home refuses: replace the link with the file, or name another work and result folder. A task in another repository can change the skills there.
- Add `--desktop` when the task uses the owner's screen. `--browser` includes it. Either one opens the Wayland and X11 displays alone, so `human-input move` and `human-input click` fail inside the task. When a page shows a robot check, the task leaves the page open, says so in its Output and ends, and the Jarvis session does the clicks.
- The private settings file is hidden: `.env.local` and the file that `KENDEX_ENV_FILE` names read as empty at the top of each folder the launch names. Name the narrowest folder that holds the work. A variable that such a file sets is not in the task's environment.
- Each configured account other than the task's own reads as an empty folder where it stands below a folder the task sees.
- The terminal server, the session bus, the SSH agent and the password broker's folder are out of reach. A program that signs in through one of them is signed out inside the task.
- Linear, Slack and GitHub are signed out inside a task: the session reads what the task needs from them first and hands the text over with `--input`.
- A `second-opinion` review is not available inside a protected task, because the task holds only its own account's sign-in. The session runs the review outside.
- A Claude task keeps the sign-in it started with. Start the task again if it loses that sign-in.
- Orch's [closed network](../../orch/references/settings.md#closed-network) setting also holds a task. If that network cannot be made, the launch refuses. With the setting on, a task without `--browser` starts only with an answer from orch.
- A task with `--browser` can reach local programs of this computer even with that setting, so add it only for a browser task.
- A named path that is missing refuses the launch with `path-missing` and names the path. The launch makes an absent result folder.
- `--write` refuses the user's home, a folder that holds it, an account folder, a protected sign-in folder and a folder that holds the terminal server's socket. The refusal names the folder.
- Work, result and `--write` folders must stay separate from the controller's task records. An overlap refuses the launch and names the requested folder.
- When the Output names a path the task could not see, launch the task again with that path added.

After a package update, orch builds itself once. A launch waits for that build, and refuses with `orch-building` if the build takes longer. Launch the task again when it is done.

When a check proves that the computer cannot provide protection, the task starts without it unless the computer [refuses unprotected starts](../../agent-runtime/README.md#refuse-unprotected-starts). The task record's `confinement` reads `unconfined` with a `cause` and, for most causes, a `detail` line that names the path or program. A protected task reads `confined`.

| Cause in `confinement` | Repair |
|---|---|
| `confinement-unavailable` | Run `orch-runtime ready --duty launch` and apply its `fix=`. |
| `harness-binary-unavailable-in-view` | No usable harness is on `PATH`, or a protected start cannot see it or the interpreter it needs. Install the harness outside `/tmp`, or name it in `AGENT_RUNTIME_HARNESS_BINARIES`. If `detail` ends with `exceeded (ENOSPC)`, raise the `/proc/sys/user/max_*_namespaces` limit that reads 0. |
| `claude-project-version` | Update Claude Code. |
| `token-on-session-bus` | Update Copilot CLI. |
| `grants-unread` | Orch is not built, and no built program exists for this computer or a tool for the download is missing. Run `.agents/skills/orch/scripts/setup`. |
| `grant-home` | Launch a Pi task on Pi's own account. |

Any other failure refuses the launch. The line reads `refused=grant-project-input`, gives the cause as `grant-cause=` and gives the repair as `fix=`. It gives `path=` where a file or folder is the cause. A folder of `PATH` that the task can write counts as the cause where `bwrap`, the harness or a tool of orch's download is missing.

| `grant-cause` | Repair |
|---|---|
| A cause from the table above, or `copilot-capability-unread`, where `fix` says to keep it outside | The task can write the path that `path` names, and that path took part in the failure. Move it outside the folders the task can write, or take it off `PATH`. |
| `grants-unread` with `path=` | Orch is not built, and the task can write the path that `path` names. Run orch's setup in the home's own session. |
| `grants-unread` with `cause=` | Orch gave no answer for this start. Follow `fix`. |
| `grant-program-unheld` | The path starts tasks and the task could change it. Run the change in the home's own session. |
| `linked-seat` | Replace the named link in the Codex home with the real file. |
| `lane-settings-unread` | Restore the private settings file or its link. |
| `setting-invalid` | Correct the setting that `key` names. |
| `lane-writable-home`, `lane-writable-seat` | Choose a work or result folder that does not hold the path the line names. |
| `grant-terminal-server`, `grant-controller-sign-in-overlap` | Choose a work, result or input folder that does not hold the path the line names, or take that entry out of `ORCH_LANE_READABLE`. |

A failed check that proves nothing of the computer also refuses, a time limit included. Launch the task again first. These states refuse each time until they are repaired:

| State | `grant-cause` | The line also has | Repair |
|---|---|---|---|
| `bwrap` cannot start | `confinement-unavailable` | `detail=bwrap confinement-trial:` and the error | Install the `bwrap` package for this computer. |
| The launch runs inside another sandbox that used its user namespaces | `confinement-unavailable` | `detail=` with `exceeded (ENOSPC)` or `No space left on device` | Launch from outside that sandbox. |
| The harness fails its `--version` check | `harness-binary-unavailable-in-view` | `detail=` with its exit status or last error line | Repair the harness that `path` names. |
| Copilot CLI refuses the help options | `copilot-capability-unread` | `cause=exit-` and its exit code | Update Copilot CLI. |
| A mise link whose tool is not installed | `harness-binary-unavailable-in-view` | `detail=` with mise's last error line | Install that tool with mise. |
| Orch's program is not downloaded yet | `grants-unread` | `cause=` with the reason the download failed | Launch again when the network works, or install cargo and run `.agents/skills/orch/scripts/setup`. |

Three refusals have a name of their own:

- A refused `--write` folder refuses with the name of its cause, such as `refused=lane-writable-home`.
- `grant-task-records-overlap` names a folder that overlaps the controller's task records. Choose a separate folder.
- With the closed network set, a cause from the first table refuses. `grants-unread` also refuses there when orch is not built or that setting cannot be read.

### Worker task route

- On a worker-enabled host, pass `--worker ROW` to select that provider inventory row. The shipped SSH provider currently refuses worker task requests before connecting.
- A worker launch can report `starting` while its group is live and workload entry remains unconfirmed. Status returns the recorded startup refusal or the workload's verified outcome when the provider has it. If status refuses `task-exit-unconfirmed`, the group has ended. Retry status or cancel the same task. Verify native harness readiness separately.
- The managed controller keeps the task record and result destination. The worker receives the task file, each named input file, and the requested harness, model and effort. The provider gives it an assignment-owned working directory. `--cwd`, `--browser`, `--desktop`, `--write`, `--account` and `--short` require the desktop route.
- The result destination requires an existing controller directory. The task command writes the result returned for its recorded assignment to that destination. A result needs a successful worker exit. An unread or mismatched provider reply leaves the task unresolved.
- Use `task status` and `task complete` with the task id. Use `task cancel` to stop and release a worker assignment. Status reports `cancelling` until the bound provider acknowledges close. It reports the provider's current reading in `worker_observation`. Retry cancellation with the same id after an unconfirmed close. Status and cleanup use the worker route recorded at launch.
