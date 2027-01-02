# Settings

Read when a workflow, a reference or a `--help` names a setting and the task needs where it is set, what it changes or its default. For example overrides, see [kendex.settings.toml.example](../kendex.settings.toml.example). Installation adds no settings.

Look up orch runtime defaults by key in [settings.rs](../runtime/src/settings.rs), at the key's use in `load`. Where another reader supplies a default, the section for that setting points to the reader.

## Where a setting is set

The orch runtime and the shell loader read each key from the first source that sets it:

1. The caller's own environment.
2. The private env file: `.env.local`, or the project file `KENDEX_ENV_FILE` names. `--no-private-env` skips it.
3. `.kendex/settings.toml`, under `[env]`.
4. `kendex.settings.toml`, under `[env]`.
5. The user's `env.toml`, under `[env]`.
6. The command's built-in default.

- An explicit empty value masks all lower-priority file and environment values. The command then applies its own empty-value rule. Most settings use their built-in default in this case.
- Commit shared defaults in `kendex.settings.toml`.
- Put a checkout-specific secret or personal override in the private env file. Set `KENDEX_ENV_FILE` in the caller's environment or project TOML to select that file.
- Put personal defaults for all repositories in a single `[env]` table in `user-settings/env.toml` under kendex's config directory. On Linux use `$XDG_CONFIG_HOME/kendex/user-settings/env.toml` when `XDG_CONFIG_HOME` is absolute, otherwise `$HOME/.config/kendex/user-settings/env.toml`. On macOS use `$HOME/Library/Application Support/kendex/user-settings/env.toml`. An absolute `KENDEX_REAL_HOME` replaces `$HOME` and selects the corresponding home-based layout. Write each value as a single-line quoted string, as in `kendex.settings.toml`.
- Persistent services resolve user settings from their installed service environment.
- Unconfined local lanes and controller windows resolve user settings from their terminal's environment.
- A confined local lane keeps a read-only copy of the user settings the opener selected at launch, with Linear credentials removed. File changes apply to the next launch. A hosted lane reads user settings on the destination host.
- A confined launch follows symlinks for `user-settings` and `env.toml`. It refuses links or targets owned by another user or inside a folder a worker can write. It also refuses a linked settings folder that contains a writable grant, a missing target, a target of the wrong type, and a seat path the launch cannot cover. Three edits give `lane-settings-lapse` events: replacing a linked settings folder, pointing its link at another folder, and replacing an `env.toml` target outside the settings folder. An event cannot hide a file that a running lane already reached, so restart the lanes it names. After any other edit that points a link on the way to the settings file or the private env file elsewhere, or that puts a link in place of either file or a folder on the way to it, restart the running confined lanes. Such an edit can uncover a file without an event.

A publication proof check reads each validation key (`DEV_VALIDATE_*`) from the first source that sets it. It reads the caller's environment, the publisher's private env file, the publisher's untracked `.kendex/settings.toml`, the candidate commit's tracked settings files and the publisher's user settings in that order. With `--no-private-env` it reads validation keys only from the caller's environment. Delivery and the programs the publisher runs come from the publisher's settings.

With `--no-private-env`, orch resolves `ORCH_STATE_DIR` from the project TOML files first, then the caller's environment, then the user file. For every other key, orch uses the caller's environment and built-in defaults. A hosted state lookup from the controller reads the hosted checkout's own files.

For an ordinary branch push, the selector gate holds if the judged declaration, the candidate commit's tracked settings, the base tip's tracked settings or the publisher's settings declare both `DEV_VALIDATE_SELECTION_CMD` and `DEV_VALIDATE_CI_CONTEXT`. The publisher reads the base at its remote-tracking tip. A failed GitHub default-branch lookup refuses `selector-worker-unproved` with `cause=unread` and names the `publication-base` read.

When the candidate worktree sends the request, its settings are the publisher's settings. A gated branch push from there refuses `selector-worker-unproved` with `cause=publisher-is-candidate` and `publisher-root=` naming the lane host's main checkout. Resend from that directory with its installed runtime so the publisher reads its own settings and programs.

The private env file is read as data and never run, one `KEY=VALUE` line at a time, with an optional leading `export`. Its two readers differ on a value outside a plain form:

- The runtime (`orch-runtime`, `agent-runtime`) reads a single-quoted string, a double-quoted string or a bare word.
- The runtime reads `$HOME`, `${HOME}` and a leading `~` as the home.
- The runtime passes over any other shell form of a key only some verbs read. Such a line for `ORCH_STATE_DIR` refuses every verb.
- The shell loader that skill scripts use, `skills/change-scope/scripts/lib/kendex-env.sh`, reads a bare word of letters, digits and `_./:@%+,=-`, or a quoted string with no `$` or backtick inside double quotes.
- Any other value of a key a script asks for fails that script's load.
- The shell loader reads no home form.

Write a value both readers read alike: a bare word or a quoted string with no `$`, `~` or backtick.

## Repository and tools

| Key | What it changes |
|---|---|
| `ORCH_STATE_DIR` | The per-item state folder, relative to the main checkout unless absolute. |
| `ORCH_ARCHIVE_ROOT` | Where the retention duty and an item's close-out archive what they remove. Leaving it unset disables archiving. |
| `ORCH_POST_MERGE_CMD` | A Bash command `scripts/post-merge` runs in the base checkout after a sync. |
| `RECONCILE_STALE_HOURS` | Hours since its last update after which `orch-runtime reconcile-items` reports a started item with no open pull request as `started-stale`. |
| `RECONCILE_GH_CLI` | The `gh` program `reconcile-items` runs. |
| `WORKTREE_CLI` | The worktree program the runtime drives. |
| `ORCH_AGENT_RUNTIME` | The agent-runtime wrapper the wake duty delivers through. |
| `LANE_MAIL_CLI` | The mailbox program a lane close asks for unanswered asks and for a hosted lane's last mail before its sandbox goes. |
| `CHANGE_SCOPE_PATHS_CLI` | The program the lane admission reads a range's changed paths through. |
| `OVERSEE_WATCH_TRACKER` | The tracker program the watch's tracker duty reads through. |
| `OVERSEE_WATCH_PR_WATCH` | The reducer the watch's GitHub duty runs per repository. |
| `LINEAR_TEAM` | The Linear team the tracker duties, the report and the admission read. |

The keys' rules, in the table's order:

- `ORCH_STATE_DIR`: `--state-dir` wins over it. Keep the state folder outside installed package directories.
- `ORCH_ARCHIVE_ROOT`: a set value is an absolute path outside linked worktrees and state or mailbox folders.
- `ORCH_ARCHIVE_ROOT`: any other value refuses each archive write; a verb that writes no archive still runs.
- `ORCH_POST_MERGE_CMD`: `ORCH_POST_MERGE_BEFORE` and `ORCH_POST_MERGE_AFTER` name the range.
- `ORCH_POST_MERGE_CMD`: a failed command keeps the range for the next run.
- `RECONCILE_STALE_HOURS`: `--stale-hours` wins.
- `RECONCILE_GH_CLI`, `WORKTREE_CLI`, `ORCH_AGENT_RUNTIME`, `LANE_MAIL_CLI`, `CHANGE_SCOPE_PATHS_CLI`, `OVERSEE_WATCH_TRACKER`, `OVERSEE_WATCH_PR_WATCH`: a relative path holding a `/` is read under the checkout the runtime runs in. Any other value is used as given.
- `LINEAR_TEAM`: unset, the tracker duties stay off.

## Review and CI

See [verify_review.rs](../runtime/src/ops/verify_review.rs) for how `verify-review` reads the refresh policy. The calls to `orch-env` in [base publication](../workflows/base-publication.md#5-verify-the-published-head) and [reviewer persistence](skill-rules.md#reviewer-persistence-is-budget-conditional) supply the fallbacks for `CI_WAIT_MAX_SECS` and `REVIEWER_SLOT_BUDGET`, respectively.

| Key | What it changes |
|---|---|
| `ORCH_DELIVERY` | `pr` delivers through a pull request. `push-base` keeps the tier's local checks and review, then pushes the resolved base branch. |
| `ORCH_PR_ORDER` | Publication order: `review-first`, `open-first` or `push-first`. |
| `ORCH_STAGES` | The optional stages the consumer runs, space-separated: `external-review`, `local-review`, `preflight`, `doc-limits`, `git-hooks`, `focused-proof`. |
| `PR_REVIEW_WAIT_SECS` | The reviewer's period on a head: [gates.md](gates.md). |
| `PR_REVIEW_ON_TIMEOUT` | What a spent review period answers: [gates.md](gates.md). |
| `PR_COPILOT_REQUESTS` | Whether orch requests a Copilot review: [gates.md](gates.md). |
| `ORCH_COPILOT_HOLD_SECS` | The bound on Copilot's work in flight on a head, in whole seconds above zero. |
| `ORCH_OVERSEER_REVIEW_TOKEN_FILE` | The app token file `approve-head` reads on every call. |
| `ORCH_OVERSEER_REVIEW_LOGIN` | The token app's bot login. |
| `CI_WAIT_MAX_SECS` | The budget of a workflow's CI wait, the repeated `verify-pr` call. |
| `QUEUE_WAIT_ARMED_MINUTES` | Minutes the merge workflow keeps waiting on an armed head whose checks are pending or unmergeable, from the first such result on that head. |
| `QUEUE_WAIT_ARM_GRACE` | Seconds `queue-watch` keeps polling a pull request that no poll has seen queued or armed, before it answers `not_queued`. |
| `QUEUE_WAIT_CONFIRM_POLLS` | Consecutive polls a `conflicting`, `ejected` or `disarmed` reading must hold before `queue-watch` ends on it. |
| `QUEUE_WAIT_PROBE_INTERVAL` | Least seconds between two review-thread probes of `queue-watch`, and between two of its check probes. |
| `QUEUE_WAIT_REACH_CMD` | A Bash command `queue-watch` runs in the project's checkout on an `ejected` verdict. |
| `CI_FIX_MAX_CYCLES` | Automatic ci-fix cycles for one pull request, counted across the heads they push. |
| `REVIEW_MAX_CYCLES` | Re-review cycles per item. |
| `REVIEW_MAX_EXTERNAL_ROUNDS` | External comment-triage passes and automatic review-wait restarts on one head. |
| `REVIEWER_SLOT_BUDGET` | Concurrent agent sessions a review may hold, the primary counted. `0` is unlimited. |
| `REVIEW_GATE_REFRESH_REVIEW`, `REVIEW_GATE_REFRESH_BRANCH`, `REVIEW_GATE_REFRESH_AUTHOR` | The refresh pull request's review route, branch and author. |

The keys' rules, in the table's order:

- `ORCH_PR_ORDER`: unset, the order follows the repository's visibility. `orch-runtime pr order --help` owns the defaults.
- `ORCH_PR_ORDER`: it decides when the pull request opens. No validation start or mode read takes it as an input.
- `ORCH_STAGES`: it is read from the base checkout's files alone, never the environment. In those files an empty value selects no optional stages. For the fallback when the key is absent, see `Stages::of` in [policy.rs](../runtime/src/policy.rs).
- `ORCH_STAGES`: a chosen stage runs whether or not its tool is installed.
- `ORCH_COPILOT_HOLD_SECS`: `approve-head` with `hold_copilot` counts it from that wait's start.
- `ORCH_COPILOT_HOLD_SECS`: what the hold does is [copilot-head-notices.md § The Copilot hold](copilot-head-notices.md#the-copilot-hold).
- `ORCH_COPILOT_HOLD_SECS`: the token app needs the repository's Checks read permission.
- `ORCH_OVERSEER_REVIEW_TOKEN_FILE`: keep it outside lane roots.
- `ORCH_OVERSEER_REVIEW_TOKEN_FILE`: the host that renews the token swaps the file atomically before expiry.
- `ORCH_OVERSEER_REVIEW_TOKEN_FILE`: the file rules are [copilot-head-notices.md § What the runtime checks](copilot-head-notices.md#what-the-runtime-checks).
- `ORCH_OVERSEER_REVIEW_LOGIN`: each approval records it, and its read-back matches it.
- `ORCH_OVERSEER_REVIEW_LOGIN`: unset, `approve-head` refuses before any call.
- `CI_WAIT_MAX_SECS`: set it above the longest required job.
- `QUEUE_WAIT_ARMED_MINUTES`: [merge-contracts.md § Armed budget](merge-contracts.md#armed-budget) reads it through `orch-env`.
- `QUEUE_WAIT_REACH_CMD`: its input is the group head's failed check names, one per line.
- `QUEUE_WAIT_REACH_CMD`: `QUEUE_REACH_CLASS`, `QUEUE_REACH_DOCS_ONLY` and `QUEUE_REACH_PATHS` (a file of paths) describe the change.
- `QUEUE_WAIT_REACH_CMD`: the command prints `outside NAME` or `within NAME` per check and exits 0.
- `QUEUE_WAIT_REACH_CMD`: a check left unanswered reads `unread`, and so do any other line, any other exit and an empty value.
- `CI_FIX_MAX_CYCLES`: a passing CI run clears the count.
- `REVIEW_MAX_CYCLES`: `0` allows one blockers-only fix round, accepted on its validation without re-review.
- `REVIEW_MAX_CYCLES`: `1` allows one fix round and one re-review of its diff.
- `REVIEWER_SLOT_BUDGET`: how reviews fit it is [skill-rules.md](skill-rules.md).
- `REVIEWER_SLOT_BUDGET`: on Codex, `agent-runtime subagent room --harness codex` reads the thread cap.
- `REVIEW_GATE_REFRESH_REVIEW`, `REVIEW_GATE_REFRESH_BRANCH`, `REVIEW_GATE_REFRESH_AUTHOR`: `verify-review` reads them from the base checkout's policy.

## Validation

`orch-runtime validate entry --help` describes how a start resolves its mode from these keys. See `prune_round` in [ops/item.rs](../runtime/src/ops/item.rs) for the `ORCH_ROUND_PRUNE_DISK_PCT` fallback.

| Key | What it changes |
|---|---|
| `DEV_VALIDATE_CMD` | The project's whole battery. |
| `DEV_VALIDATE_RANGE_CMD` | The command that validates the changes since a base. |
| `DEV_VALIDATE_SELECTION_CMD` | The selector that previews the command's own selection. |
| `DEV_VALIDATE_TEXT_CMD` | The docs mode's command. |
| `DEV_VALIDATE_CI_CONTEXT` | The required status-check context that runs the project's validation. |
| `DEV_VALIDATE_FINDING_PREFIX` | The prefix the project's commands print each finding with. |
| `ORCH_VALIDATE_MEMORY_MAX` | The memory a validation run's whole process tree is held to: whole bytes, or `K`, `M`, `G` or `T` in base 1024, at least `1G`. |
| `ORCH_ROUND_PRUNE_DISK_PCT` | Disk use percent, `1` to `100`, of the volume that holds the lane worktree's `target/`. |
| `ORCH_APPLE_WORKFLOW`, `ORCH_APPLE_LABELS` | The macOS run workflow, and the item labels that call for it. |

The keys' rules, in the table's order:

- `DEV_VALIDATE_CMD`: unset, a validation start refuses.
- `DEV_VALIDATE_TEXT_CMD`: an empty value stays set.
- `DEV_VALIDATE_FINDING_PREFIX`: unset, no run is reuse evidence.
- `ORCH_VALIDATE_MEMORY_MAX`: a value over the host's room refuses the start.
- `ORCH_ROUND_PRUNE_DISK_PCT`: at or past it, `prune-round` clears that Cargo output at a round's start.
- `ORCH_APPLE_WORKFLOW`, `ORCH_APPLE_LABELS`: `dev-return write`'s Apple gate reads them.

## Talking to you

See [orch-env](../scripts/orch-env) for the mode and its composed defaults, [agent-runtime settings](../../agent-runtime/runtime/src/settings.rs) for the question tool, and `lane-mail ask --help` for the owner ask deadline.

| Key | What it changes |
|---|---|
| `COMMUNICATION_TECHNICAL` | Wording for owner messages. See [Presentation](communication-modes.md#presentation). |
| `ORCH_USER_MODE` | The [autonomy defaults](communication-modes.md#composition). |
| `ORCH_DECISION_MODE` | `ask` presents decision points. `auto-recommended` takes the recommended one. |
| `ORCH_MERGE_AUTONOMY` | `ask` requires authorization per merge. `auto` merges once every gate is green. |
| `PM_CREATE_AUTONOMY` | Audit creation and cancellation: project-management's README. |
| `AGENT_RUNTIME_QUESTION_TOOL` | `off` or `overseer`: whether a launched controller keeps the harness's question dialog. |
| `ORCH_ASK_WAIT_MINUTES` | Minutes an owner ask waits when `lane-mail` gets no `--wait`. |
| `ORCH_OVERSEER_MAIL_ADVISORY_FILE` | Text file the hook reads when it delivers owner questions from the overseer mailbox. It prints the file's lines in order beneath each `ask` envelope, with or without choices, each notice with choices, and each watch batch directive whose `forwarded` record names either. |
| `LINEAR_OWNER_ASK_TEAM` | Destination team for ask issues. |
| `LINEAR_OWNER_ASK_PROJECT` | Destination project for ask issues. |
| `ORCH_OWNER_EMAIL` | The Linear account assigned to ask issues. |
| `ORCH_VERIFY_SCHEDULE` | Free text naming where and how often `/orch verify` runs, such as a routine or a cron job on the base checkout. |

The keys' rules, in the table's order:

- `ORCH_USER_MODE`: the default is `engineer`. An unrecognized value uses the default.
- `AGENT_RUNTIME_QUESTION_TOOL`: a worker never keeps the dialog.
- `ORCH_OVERSEER_MAIL_ADVISORY_FILE`: relative paths start at the checkout. A hook carrier may trim trailing whitespace at the end of delivery. The hook delivers and acknowledges the mail as usual when the setting is empty or the file is missing or unreadable.
- Set both destination keys to project owner asks into Linear. Leave both unset for a mailbox-only installation.
- `KENDEX_USER_EMAIL` supplies the owner account when `ORCH_OWNER_EMAIL` is unset.
- `ORCH_VERIFY_SCHEDULE`: it starts nothing.
- `ORCH_VERIFY_SCHEDULE`: a Stop with open boxes needs it: [oversee.md](../workflows/oversee.md) § 5.

## Reports

For defaults in [watch/report.rs](../runtime/src/watch/report.rs), read `Policy::read` for reports, `CYCLE_TARGETS` for cycle durations and `repeat_threshold` for the repeat-miss threshold. The report or cycle validates the settings it uses.

| Key | What it changes |
|---|---|
| `ORCH_REPORT` | `on` or `off`: whether the overseer writes progress reports. |
| `ORCH_REPORT_EVERY_MINUTES` | Minutes between timed reports. `0` turns the timer off. |
| `ORCH_REPORT_EVERY_ISSUES` | Items finished between reports. `0` turns it off. |
| `ORCH_REPORT_QUIET_HOURS` | Owner-local hours in which the overseer saves a report with no owner notice, and the Jarvis watch holds its controller notices until the hours end. Empty turns quiet hours off. |
| `ORCH_OWNER_TIME_ZONE` | The zone the quiet hours and report times read in. |
| `ORCH_REPORT_RENDER_SECS` | Lane-controlled seconds for a render change. |
| `ORCH_REPORT_TRIVIAL_SECS` | Lane-controlled seconds for a trivial change. |
| `ORCH_REPORT_MICRO_SECS` | Lane-controlled seconds for a micro change. |
| `ORCH_REPORT_SMALL_SECS` | Lane-controlled seconds for a small change. |
| `ORCH_REPORT_STANDARD_SECS` | Lane-controlled seconds for a standard change. |
| `ORCH_REPORT_REPEAT_MISSES` | Qualifying misses on one phase that trigger a process-issue request. Set `0` to turn the request off. |

Cycle targets and the repeat-miss threshold take decimal digits for 0 through 4294967295, without a sign or leading zeros. Empty uses the default. A cycle records its target and verdict at close. A malformed target leaves the verdict unmeasured and a malformed threshold suppresses the filing request. Both add a note naming the setting and preserve measured cycle times. Both `cycle report` and `cycle rollup` refuse a malformed target for a class with a recorded cycle. A rollup's `misses` counts recorded misses. Its `miss_share` compares measured lane times with the current target.

What stays immediate during `ORCH_REPORT_QUIET_HOURS`: [oversee-events.md](oversee-events.md), `report-due`.

## Fleet lanes

Launch settings and Codex compaction: [skill-rules.md](skill-rules.md) § Coordination.

See [provider.rs](../runtime/src/provider.rs) for provider call limits and waits and [agent-runtime settings](../../agent-runtime/runtime/src/settings.rs) for the launch settings it reads. For target selection, see `second-opinion --help`.

| Key | What it changes |
|---|---|
| `ORCH_OVERSEER_LANES` | The fleet cap: the lanes of every kind but `claude-cloud` that a launch's admission counts. |
| `ORCH_OVERSEER_CLOUD_LANES` | The Claude cloud sessions one overseer holds at once. |
| `ORCH_LANE_PREFERENCE` | The `harness[@host]:model:effort` entries a lane launch walks (`orch-runtime lane walk`). |
| `ORCH_LANE_OUTPUT` | `quiet` or `normal`: what a lane prints in its pane, stated in its brief. |
| `ORCH_LANE_HOST` | The lane host: `local`, `claude-cloud` or a provider executable: [lane-host.md](../schemas/lane-host.md) § Host kinds. |
| `ORCH_VALIDATE_HOST` | Enables host runs through `validate entry --host` and selects their host in `ORCH_LANE_HOST`'s forms. Unset, validation runs locally. See [lane-host.md](../schemas/lane-host.md) § Host selection. |
| `ORCH_LANE_HOST_MAX_CALLS`, `ORCH_LANE_HOST_BUSY_WAIT_SECS` | The provider's long-call cap per home, and the seconds a call waits at it. A launch's `create`, `wait` and `start` wait up to their own bound instead: [lane-host.md](../schemas/lane-host.md) § Call bound. |
| `ORCH_LANE_HOST_SHORT_MAX_CALLS`, `ORCH_LANE_HOST_SHORT_BUSY_WAIT_SECS` | The independent short-call cap and wait, so mailbox reads run while long calls wait. |
| `ORCH_LANE_HOST_ACCOUNTS_TIMEOUT_S` | Seconds the provider's `accounts` verb may take. `0` asks for no bound. |
| `ORCH_LANE_CLOUD_REPOS` | `<name>=<owner>/<repo>` pairs: the repository each account can reach. |
| `ORCH_LANE_CLOSE_SECS` | Seconds a lane stop waits after SIGTERM before SIGKILL. |
| `ORCH_LANE_WRITABLE` | Further folders a confined local lane may write, `:`-separated, each absolute or `~/`. |
| `ORCH_LANE_READABLE` | Further paths a confined local lane may read, `:`-separated, each absolute or `~/`. |
| `ORCH_LANE_NETWORK` | `closed` gives each local lane a network of its own: [Closed network](#closed-network). |
| `ORCH_LANE_NETWORK_PORT` | The one TCP port that leads from this computer's `127.0.0.1` into the lane. |
| `SECOND_OPINION_MODELS` | The second-opinion roster a lane's review walks. |
| `ORCH_MODEL_RECOVERY_LIMIT` | Model recoveries that may relaunch a lane since its last reset. |
| `AGENT_RUNTIME_TMUX_VERIFY_SECS` | Seconds a launch waits for the harness to come up at its composer, the bound of each pane wait, and how long a started fleet server has to answer before `tmux-server-unstarted`. |
| `AGENT_RUNTIME_JOB_CLAIM_SECS` | Seconds a transfer's or a stop's caller waits for its detached job to claim the intent. |
| `AGENT_RUNTIME_TMUX_SESSION` | The tmux session every harness window opens in, where the caller names none. |
| `AGENT_RUNTIME_LAUNCH_PERMISSION` | `bypass` runs every launch unattended. `native` keeps the harness's own prompts. |
| `AGENT_RUNTIME_HARNESS_BINARIES` | `harness=/absolute/path` pairs, comma-separated, to select a harness executable explicitly. |

The keys' rules, in the table's order:

- `ORCH_LANE_PREFERENCE`: unset, a launch takes the model it names.
- `ORCH_LANE_PREFERENCE`: the grammar is the example's § Fleet.
- `ORCH_VALIDATE_HOST`: unset, host runs are off. A `--host` start takes the local route, and no host step runs.
- `ORCH_VALIDATE_HOST`: a stop of a host run by its directory (`validate stop --run-dir`), and a lane close's or a round recovery's stop of its worktree, read it from the stopping process's settings, never from the run folder.
- `ORCH_VALIDATE_HOST`: `validate entry --stop` never reads it, since that stop's settings are the worktree's, which the lane writes.
- `ORCH_LANE_CLOUD_REPOS`: a `cloud-session` pick admits an account on it.
- `ORCH_LANE_WRITABLE`: it is read from the overseer's settings alone, never the lane's tree.
- `ORCH_LANE_WRITABLE`: a fleet whose `origin` is a local path or a `file://` remote names that repository here, or its lanes cannot push.
- `ORCH_LANE_WRITABLE`: an entry that is relative, the home, a folder holding the home, or inside an account seat refuses the launch.
- `ORCH_LANE_WRITABLE`: local runtime builds write to scratch in the worktree. The worker reads shared agent-runtime binaries from the host cache.
- `ORCH_LANE_READABLE`: use the overseer's settings to name extra inputs. Eligible `PATH` programs and separate program and library inputs from common tool managers are already readable. Name the needed paths for mixed or custom tool installs, external Git alternate object directories and external targets of configured main-checkout links here.
- `ORCH_LANE_READABLE`: for text in the main checkout's hidden `tmp`, put it in the brief or a tracked file, or grant the individual file by name here.
- `ORCH_LANE_READABLE`: a tool manager's mixed `PATH` directory contributes individual native executables. Its established program directories can also contribute interpreter scripts. A worker that needs a script from a mixed directory or an additional library needs a grant for that input.
- `ORCH_LANE_READABLE`: a missing entry stops that launch and names the path. Entries cannot grant the home, an account seat, or a parent of either.
- When a worker reports a missing home path, the overseer adds the needed folder to `ORCH_LANE_READABLE` and relaunches the lane. The lane keeps its session and work, and the overseer can do this without the owner.
- `ORCH_LANE_NETWORK`: unset, a lane shares this computer's network. Any value other than `closed` refuses the launch.
- `ORCH_LANE_NETWORK`: it is read from the overseer's settings alone, never the lane's tree.
- `ORCH_LANE_NETWORK_PORT`: name it in the environment of one start. In a settings file it applies to every lane, and only one lane at a time can hold the port.
- `ORCH_LANE_NETWORK_PORT`: a port without `ORCH_LANE_NETWORK=closed`, or a port in use, refuses the launch.
- `SECOND_OPINION_MODELS`: a confined local lane on Linux cannot run a second-opinion review, because it holds only its own sign-in. The overseer can run the review outside the lane.
- `ORCH_MODEL_RECOVERY_LIMIT`: the recovery that would reach it is refused and logged.
- `AGENT_RUNTIME_HARNESS_BINARIES`: a confined launch runs `--version` before opening a pane, with the worker's tool inputs, explicit read grants and an empty temporary home. Without an explicit program it tries the launcher's `PATH` in order. For a mise link it asks `mise which` from the user's home first. If every candidate fails, the refusal lists the paths and their errors. Set the installed program's absolute path if the launcher needs a different program or one that a login shell alone can find.

A local lane on Linux runs confined, with one exception:

- To run confined, a Copilot CLI lane needs `COPILOT_GITHUB_TOKEN` in `copilot help environment` and both `--session-id` and `--secret-env-vars` in `copilot --help`. The check uses the same executable that starts the lane. If a successful check shows that support is missing, the lane runs unconfined with cause `token-on-session-bus`. If a required check fails, launch refuses with `copilot-capability-unread`. If support is missing and an earlier Copilot program on `PATH` failed its own check, launch refuses with that name and the `path` of the earlier program. It also refuses with that name and a `path` where the lane can write the program, a link that leads to it or a folder on `PATH`.

A launch refuses with `confinement-unavailable` and a `path` where the lane can write the `bwrap` or `pasta` program it would run. Without `bwrap`, a Copilot launch also refuses so where the lane can write a place on `PATH` that could have held it.

A Codex launch on Linux refuses with `linked-seat` where its home holds a link leading outside the launch's grants:

- The refusal names the link and the repair. It stands whatever `AGENT_RUNTIME_UNCONFINED_START` says.
- A launch that names no account is judged on the caller's own `~/.codex`, even where `CODEX_HOME` names another folder. If the terminal server gives the lane another Codex home, the launch checks that home too, before the window opens.
- A relaunch checks both homes before it closes the existing lane.

A local start on Linux checks the links it follows and refuses with these keys. The refusal names the path as `path=`:

- `grant-link-changed`: a folder that a worker could write differs from its record. A link stands there that the record does not have, or a recorded link that Codex, Pi or Git runs code or reads instructions from is gone or replaced by a file or a folder. The key also covers a file in the place of a recorded link at `.env.local`, the checkout's private settings file. `changed=` names every entry of the folder that differs. If you made every change, run the command in `fix=`. It accepts what stands at the top of the folder. A link that the record of a folder around it refuses is not recorded. Where a folder around it has a record too, and for a link deeper in the folder that no record holds, `fix=` names no command: name the real path, or put the recorded link back.
- `grant-link-unreadable`: a link's target is absent or cannot be read.
- `grant-link-records-writable`: a granted folder is the folder of the link records.
- `grant-mount-changed`: a mounted file changed three times while the view was built, or a path that a task names changed during the start. Start again.
- `grant-git-link`: a task may write a repository whose `.git` is a link.
- `launch-home-linked`: a private Codex home, or a folder between it and the account, is a link. Check where the link leads, then remove it.

A confined Codex lane in a linked worktree receives read-only access to `.codex/hooks.json` only when Git confirms that the main checkout owns the common directory. The grant covers only that file. An absent file is normal. If `.codex` is not a directory or `hooks.json` is not a regular file, including symlinks, the launch observation names the skipped path in `codex_project_hooks_skipped`.

A lane whose checkout is the controller's own reads `.agents/skills`, `kendex.settings.toml` and `.kendex` there and cannot change them. Git cannot update them in such a lane. Make that change in a linked worktree. The launch makes an absent one empty, and Git then shows an empty `kendex.settings.toml` as a new file: do not commit it. Where one of them is a link, a lane that can write that checkout does not start: put the file or folder itself there. The launch refuses with `grant-program-unheld` for a link to a place inside that checkout or to a place that `ORCH_LANE_READABLE` names. It refuses with `grant-checkout-settings-outside` where `kendex.settings.toml` or `.kendex/settings.toml` leads to any other place.

With `ORCH_LANE_NETWORK=closed`, the Copilot exception refuses the launch. So does `AGENT_RUNTIME_UNCONFINED_START = "refuse"` in the user's own settings: [agent-runtime README § Refuse unprotected starts](../../agent-runtime/README.md#refuse-unprotected-starts). Where both are set, the closed network refuses first.

The launch record and `orch-runtime ready` name the exception. `confinement=off` means the launch goes on without the wrapper. `confinement=refused` means it is refused. A line for a setting or for `linked-seat` gives its repair as `fix=`. A line for a linked SQLite database gives the link, its target and the cause. If the Copilot capability check fails, `orch-runtime ready --duty launch` reports `confinement=refused harness=copilot cause=copilot-capability-unread` with details of the failed check. Every lane on macOS runs unconfined.

### Closed network

Many programs on a computer listen on its own address, `127.0.0.1`, and ask for no password. The control port of a browser is one. A closed network keeps a local lane away from them. To close it for every repository on a Linux computer, install the package `passt` and put this in `~/.config/kendex/user-settings/env.toml`:

```toml
[env]
ORCH_LANE_NETWORK = "closed"
```

A lane started after that cannot reach this computer's `127.0.0.1`, its `::1` or its abstract sockets. Name lookup, the internet, GitHub and the model provider still work. A Jarvis task on this computer starts in the same network, unless it drives a browser.

These stay reachable:

- Programs that listen on all addresses of the computer, at its addresses outside the default-route interface, for example its tailnet address.
- The home network.
- The tailnet.
- The computer's processes. The lane sees them and can stop those of the same user.

These stop working in the lane:

- A sign-in that returns to `localhost`.
- A tool server or a proxy on the computer's `127.0.0.1`.
- A program on this computer, reached at an address of its default-route interface, usually its home network address. In the lane, that address leads to the lane itself.
- A page the lane serves for a person outside it.
- The network of a detached job, once its lane ends.

To open one port, name it in the environment of one start: `ORCH_LANE_NETWORK_PORT=8123`. A program that listens on that port of `127.0.0.1` in the lane then answers at `127.0.0.1:8123` on the computer. No other port opens. A relaunch opens the port only if its own environment names it.

No lane starts on the open network while the setting is on. On macOS, and for a lane that would run unconfined, the launch refuses with `lane-network-unconfined`. To turn the setting off, remove `ORCH_LANE_NETWORK`. `orch-runtime ready --duty launch` makes the same network as a start and names what it lacks:

| Cause | Repair |
|---|---|
| `pasta-missing` | Install the package `passt`. |
| `pasta-failed`, `pasta-timeout` | Repair what `pasta` reports in `detail`. A computer with no route to a network is one cause. |
| `launcher-userns-off` | Let `orch-runtime` make a user namespace. |
| `network-port-unavailable` | Free the port or name another. |

For `launcher-userns-off`, read `user.max_user_namespaces`, which must be above 0. On Ubuntu, also read `kernel.apparmor_restrict_unprivileged_userns`. Where it is `1`, set it to `0` or give `orch-runtime`, `pasta` and `bwrap` an AppArmor profile that allows `userns`.

If name lookup stops in a running lane after a change of network, relaunch the lane.

After a VPN change, a turn that was running can wait for some minutes, and an interrupt with the same message sent again continues it.

## Accounts

The account judge, `orch-runtime lane pick`, reads these through [agent-runtime settings](../../agent-runtime/runtime/src/settings.rs). See `AccountSettings::read_without_policy` for the judge's defaults and `account_state_dir` for the records folder.

Fleet picker operators and Jarvis admins and members move `AGENT_RUNTIME_ACCOUNT_ALIASES`, `AGENT_RUNTIME_ACCOUNT_EXCLUDE` and `AGENT_RUNTIME_ACCOUNT_RETIRE` from login or project settings into `$XDG_CONFIG_HOME/kendex/account-policy.env` for the user that runs the pick or judge. With no absolute `XDG_CONFIG_HOME`, use `~/.config/kendex/account-policy.env` under that user's home. Write each key as `KEY=value`, with optional quoting and no spaces around `=`. Each pick reads the complete file. An empty file clears the policy. Only a missing file uses the settings order above, with one migration warning when the old settings supply policy. An unreadable file or a malformed assignment refuses the pick. Keep `AGENT_RUNTIME_ACCOUNT_MAX_PCT` in the ordinary settings sources.

| Key | What it changes |
|---|---|
| `AGENT_RUNTIME_ACCOUNT_DIRS` | The accounts the judge picks among: `:`-separated account folders, each absolute or relative to `HOME`. With no folders, the judge has no local candidates. |
| `AGENT_RUNTIME_ACCOUNT_ALIASES` | `<discovered name>=<alias>` pairs: the names the roster and the judge use. |
| `AGENT_RUNTIME_ACCOUNT_EXCLUDE` | Comma-separated account names, never paths. |
| `AGENT_RUNTIME_ACCOUNT_RETIRE` | Comma-separated `name=YYYY-MM-DD` pairs. |
| `AGENT_RUNTIME_ACCOUNT_MAX_PCT` | The usage share at or above which the judge refuses an account. A launch, a controller's own-account reading, and `accounts judge` on a supplied Claude row include the 5-hour window where the reading carries one beside a plan window. |
| `AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR` | A live session's hourly spend, in points of five hours' room, where its account measured no rate. `0` turns the charge off. |
| `AGENT_RUNTIME_CONTROLLER_HEADROOM_PCT` | The headroom a controller hands off at, on its own account. |
| `AGENT_RUNTIME_CODEX_CREDIT_FLOOR` | The Codex credit balance above which a walled window still leaves the account pickable. |
| `AGENT_RUNTIME_CLOUD_CREDIT_FLOOR` | The dollars a cloud or API credit grant must exceed to be picked. |
| `AGENT_RUNTIME_COPILOT_POOL` | `<pi root>=<used>/<granted>` pairs: the Copilot pool each Pi root spends, as you state it, where no login or provider row reads it. |
| `AGENT_RUNTIME_ACCOUNT_STATE_DIR` | The account records' root: the usage cache and the wall records. Absolute or `~/`. |
| `AGENT_RUNTIME_USAGE_TTL` | Seconds the runtime serves a cached usage figure. `0` declines every cached figure. |
| `AGENT_RUNTIME_USAGE_MAX_AGE` | A caller's own pass interval. |
| `AGENT_RUNTIME_CLAUDE_USAGE_URL`, `AGENT_RUNTIME_CODEX_USAGE_URL`, `AGENT_RUNTIME_CLAUDE_TOKEN_URL` | The usage and token endpoints, for a host that reaches them through another address. |
| `AGENT_RUNTIME_CLAUDE_CLIENT_ID` | The OAuth client id a Claude token renewal posts with. |
| `CODEX_HOME`, `COPILOT_HOME` | A home the harness's CLI reads. |

The keys' rules, in the table's order:

- `AGENT_RUNTIME_ACCOUNT_DIRS`: the judge reads an entry's harness from the credential it holds.
- `AGENT_RUNTIME_ACCOUNT_EXCLUDE`: the judge still measures an excluded account, and never places or resumes work on it on its own: not for an unnamed worker pick, a preference walk, a controller or hand-over choice, a wall resume or an exited lane's relaunch.
- `AGENT_RUNTIME_ACCOUNT_EXCLUDE`: a read that names an excluded account judges its room like any named pick, whoever runs it: `lane pick --lane`, `agent-runtime accounts pick --account` and a launch request with `judge_account: true`.
- `AGENT_RUNTIME_ACCOUNT_EXCLUDE`: the turn-end account mark is such a read, so it measures a session already running on an excluded account.
- A retirement set by `AGENT_RUNTIME_ACCOUNT_RETIRE` takes effect on the stated UTC day, even if the credential still answers. An answering credential requires no [account notice](oversee-events.md#account) on or after a settings-sourced end. An overseer on that account reaches its account mark at the turn-end check, and a controller's succession walk leaves that account, including one also named by `AGENT_RUNTIME_ACCOUNT_EXCLUDE`. A stated retire date alone does not confirm a usage wall. The roster still measures the account.
- `AGENT_RUNTIME_ACCOUNT_RETIRE`: a provider row's `plan-ends` replaces the entry for that account.
- `AGENT_RUNTIME_ACCOUNT_RETIRE`: a pick that refuses an account for retirement reports the account, its end date and the source. Usage-only reads can serve the provider's row from the usage cache (`AGENT_RUNTIME_USAGE_TTL`).
- `AGENT_RUNTIME_ACCOUNT_MAX_PCT`: the judge weighs a launch on the projected room of every plan window the lane spends and of the 5-hour window where the reading carries one; the least room decides.
- `AGENT_RUNTIME_ACCOUNT_MAX_PCT`: a launch reads an account it would otherwise read `room` as `unmeasured` where its reading is older than one lane, at the burn its projection charges a window, takes to spend the room that window shows below this bound.
- `AGENT_RUNTIME_ACCOUNT_MAX_PCT`: a launch applies this bound to the window after the session charge below.
- `AGENT_RUNTIME_ACCOUNT_MAX_PCT`: a pick's `--max-pct` replaces this key.
- `AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR`: the 5-hour window is charged all of it an hour, a week 5/168 of it, a month 5/720.
- `AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR`: it sets how old a reading a launch still trusts, by the `AGENT_RUNTIME_ACCOUNT_MAX_PCT` rule above.
- `AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR`: a lane or overseer launch charges one hour each for the candidate, the controllers that stay seated, and each live lane on the account. An overseer successor leaves out its predecessor's proved live seat.
- `AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR`: the lane count is the larger of the lane host's count across repositories and the local count from fleet state and recorded workers. See [Accounts rows](../schemas/lane-host.md#accounts-rows) for the count and its fallback.
- `AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR`: a rate the account measured on that window, shared among the spenders at the sample, replaces this key.
- `AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR`: where no lane was live at the sample, a lane is charged no less than this key.
- `AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR`: it sets how long a lane's turn-end account mark trusts the figure kept beside a usage read refused with a 429. The figure reads as room while its age, at the account's drain, leaves room above the mark on each window. The drain is the rate measured on that window, once, plus one lane's burn for each lane whose session began after the reading; a recorded worker with no start counts at the reading. With no measured rate, each live lane and counted seat is charged this key. A monthly pool counts its balance down to the mark. No kept credit balance or grant vouches for room on such a mark. Past that the judge answers `unmeasured` with a `usage-stale` detail. A controller's read of its own account keeps the kept figure.
- `AGENT_RUNTIME_CONTROLLER_HEADROOM_PCT`: it holds nothing back from a worker: a worker's pick holds an account a controller sits on to `AGENT_RUNTIME_ACCOUNT_MAX_PCT`, as it holds any account.
- `AGENT_RUNTIME_CLOUD_CREDIT_FLOOR`: the judge weighs a grant pool on its grant's verdict alone.
- `AGENT_RUNTIME_USAGE_MAX_AGE`: it widens the cache window and never narrows it.
- `AGENT_RUNTIME_CLAUDE_CLIENT_ID`: unset, every expired Claude account reads `error`.
- `CODEX_HOME`, `COPILOT_HOME`: the judge measures it as the account it names, and never makes it a candidate.

## Handoff and succession

See [turnend/marks.rs](../runtime/src/turnend/marks.rs) for the reserve and [agent-runtime settings](../../agent-runtime/runtime/src/settings.rs) for controller succession.

| Key | What it changes |
|---|---|
| `ORCH_HANDOFF_CONTEXT_PCT` | The context window share for the handoff mark, capped at 90 percent. [oversee-events.md § Hand off a lane before it runs out](oversee-events.md#hand-off-a-lane-before-it-runs-out). |
| `ORCH_HANDOFF_CONTEXT_TOKENS` | Tokens used at which every context reading is due, whatever the window. |
| `ORCH_HANDOFF_AGENT_RESERVE_TOKENS` | Tokens an attached launch keeps below the context mark for returns still to come: a whole number. |
| `ORCH_HANDOFF_HEADROOM_PCT` | The account headroom a lane's turn end hands off at. |
| `ORCH_OVERSEER_WALL_MINUTES` | Minutes to the account's wall, at the measured rate, at which the overseer hands off. `0` turns the mark off. |
| `ORCH_OVERSEER_MEMORY_PCT` | The percentage of `memory.max` that anonymous memory (`anon` in `memory.stat`) must reach for the overseer to hand off. The watch reads the harness process's own cgroup or the level named by `ORCH_OVERSEER_MEMORY_CGROUP`. An uncapped group has no memory mark. If the anonymous-memory reading is unavailable, the mark is unmeasured. |
| `ORCH_OVERSEER_MEMORY_CGROUP` | The name of the cgroup on the harness process's path, such as `tmux.service`, whose cap the memory mark judges: the nearest group so named. A name no group on the path carries reads the mark unmeasured. |
| `AGENT_RUNTIME_CONTROLLER_SUCCESSION` | `on` or `off`: whether a controller may ask for its own succession. |
| `AGENT_RUNTIME_CONTROLLER_PREFERENCE` | The `harness:model:effort` entries a succession walks for the successor. |
| `AGENT_RUNTIME_CONTROLLER_RESET_WAIT_SECS` | Maximum distance in seconds from the observed binding reset for admitting a Claude overseer's headroom wait when the walk has no successor. The same limit caps rechecks after the original reset. See `DEFAULT_CONTROLLER_RESET_WAIT_SECS` in [agent-runtime settings](../../agent-runtime/runtime/src/settings.rs) for the default. [Headroom reset](../workflows/oversee.md#headroom-reset) describes when a measured account reading clears the wait. `0` disables the wait. |
| `AGENT_RUNTIME_ACCOUNT_TOKEN_FILES` | `<account dir>=<token file>` pairs, both absolute: the file each Claude account signs in with. |
| `ORCH_WAKE_PROCESS`, `ORCH_WAKE_START` | A regular expression over the wake process's command line and the start instruction the check prints for a confirmed absence. See [Watch delivery § Single passes](watch-delivery.md#single-passes) for Copilot's attached waiter and standing wake service. |

The keys' rules, in the table's order:

- `AGENT_RUNTIME_CONTROLLER_SUCCESSION`: under `off`, `request-transfer` refuses before any intent persists.
- `AGENT_RUNTIME_CONTROLLER_PREFERENCE`: unset, a context mark's succession walks the controller's own entry alone.
- `AGENT_RUNTIME_CONTROLLER_PREFERENCE`: the grammar is the example's § Fleet.
- `AGENT_RUNTIME_ACCOUNT_TOKEN_FILES`: the successor walk and the transfer judge a declared account by its file alone, and any other account by its stored login. A declared account whose file holds no token, or an undeclared account holding no stored login, is no candidate.
- `AGENT_RUNTIME_ACCOUNT_TOKEN_FILES`: a successor's, a local lane's or `agent-runtime launch`'s launch on a declared account exports the file's text as `CLAUDE_CODE_OAUTH_TOKEN` in its own window.
- `AGENT_RUNTIME_ACCOUNT_TOKEN_FILES`: a cloud session signs in by its account's stored login whatever the setting declares, and exports no file.
- Every launch on a named Claude account clears the Claude credentials its window inherits that would outrank the account's own sign-in. A token the tmux server's environment holds signs no named account in.
- A successor's, a local lane's or `agent-runtime launch`'s launch on a named Claude account holding no sign-in refuses `successor-not-signed-in` before any window opens. A declared account whose file is missing or empty refuses with `cause=declared-token-absent file=<path>`.
- `AGENT_RUNTIME_ACCOUNT_TOKEN_FILES`: the value names paths, never a token.
- `AGENT_RUNTIME_ACCOUNT_TOKEN_FILES`: declare it in `kendex.settings.toml` `[env]`, `.env.local` or the tmux server's environment, which every successor inherits; a successor does not inherit its predecessor's own environment.

## Fleet watch

`orch-runtime watch run` judges these at its start.

| Key | What it changes |
|---|---|
| `OVERSEE_WATCH_STATE_DIR` | The watch's state folder: the claim store and the relaunch markers. |
| `ORCH_WATCH_MAIL_INTERVAL` | Seconds between the end of one mail turn and the start of the next. |
| `ORCH_OVERSEER_MARK_REPEAT` | Long passes between two repeats of a standing mark or stall line. |
| `ORCH_OVERSEER_DEAD_PASSES` | Long passes an overseer pane reads dead before the watch reports it. |
| `ORCH_WATCH_TAIL_LINES` | Pane lines a lane event carries. |
| `ORCH_WATCH_PREPARE_SECS` | Seconds a lane may read `preparing` before `lane-prepare-stuck`. |
| `ORCH_DIRECTIVE_UNREAD_SECS` | Seconds a sent directive may stay unread before `directive-unread`. |
| `ORCH_WATCH_START_STALL_SECS` | Seconds since `running_at` with no status file before `start-stalled`, or since the attempt's start (`session_since`, else `launched_at`) for a lane left `preparing` with no `running_at` after its launch ended. |
| `ORCH_WATCH_LANE_STALL_SECS` | Seconds a cloud lane's head and status may stand before `lane-stalled`. |
| `ORCH_CLOUD_STALL_MINUTES` | Minutes a stalled cloud lane's directive may stay unanswered before the watch closes the lane. |
| `ORCH_WATCH_LANE_AGE_SECS` | Seconds past `launched_at` before `lane-long`. |
| `ORCH_WALL_RELAUNCH` | The watch's recovery of a stopped worker ([lane-directive.md § Watch recovery](lane-directive.md#watch-recovery)). `auto`: the watch relaunches the lane itself at a usage or sign-in wall, moves it to another provider after 30 minutes of provider stops, and relaunches it when its harness exits. `ask`: the watch leaves each of these to the overseer; it still resumes a provider stop on the lane's own account. |
| `ORCH_CONNECTED_REPOS` | Further `OWNER/REPO` names the watch's GitHub duty reads beside the fleet's, whitespace-separated. |
| `ORCH_MAIN_WORKFLOWS` | `OWNER/REPO:FILE` entries whose main-branch runs the watch reads. |
| `ORCH_EXTERNAL_TRIAGE` | `on` or `off`: whether the GitHub duty reports outside contributions. |
| `ORCH_SECURITY_ALERTS` | `on` or `off`: whether the GitHub duty reads each repository's open security alerts. |
| `ORCH_SECURITY_ALERT_TOKEN_FILE` | The installation token file the alert reads run under. |

The keys' rules:

- `ORCH_SECURITY_ALERT_TOKEN_FILE`: the file is held to the same file rules as the review token.
- `ORCH_SECURITY_ALERT_TOKEN_FILE`: unset or unfit, the alert read refuses.

## Recording

| Key | What it changes |
|---|---|
| `ORCH_RECORD_RETENTION_DAYS` | Days past a record's own end, or a scratch entry's last write, before the retention duty removes it. |
| `ORCH_FLEET_LOG_ROW_BYTES` | Maximum text bytes in rows written by `state log append` and standing instruction rulings. |
| `ORCH_TAKEOVER_ROWS` | Maximum fleet-log rows in the [takeover read](../schemas/workflow-state.md#recording-policy). |
| `ORCH_PROGRESS_REPORT_DIR` | The owner progress reports' folder. A relative path joins the main checkout. |

The keys' rules:

- `ORCH_RECORD_RETENTION_DAYS`: `lane-mail compact` reads it too.

## QA

| Key | What it changes |
|---|---|
| `QA_PERF_PATHS` | Space-separated path globs with `*`, `?`, `[...]`, `**/` and backslash escapes. A match adds `needs-perf-test`. A Bash extended pattern makes the setting unread: the scan adds the same signal and records the key and glob as its cause. |
| `QA_PERF_RUNNER`, `QA_PERF_WORKLOAD`, `QA_PERF_BASELINE` | The performance review's runner command, workload and baseline. |
| `QA_UI_PATHS` | Space-separated path globs with `*`, `?`, `[...]`, `**/` and backslash escapes. A match adds `needs-ui-review`. A Bash extended pattern makes the setting unread: the scan adds the same signal and records the key and glob as its cause. |
| `QA_UI_DESIGN_DOC` | The design-system doc a view-changing round builds to and the UI review judges against. |

The keys' rules, in the table's order:

- For both path settings, `*` crosses `/`, `?` matches one character, `[...]` matches a character class, and `**/` also matches zero directories. A glob also matches paths beneath a matching directory. The scan does not match patterns containing `?(`, `*(`, `+(`, `@(` or `!(`.
- `QA_PERF_RUNNER`, `QA_PERF_WORKLOAD`, `QA_PERF_BASELINE`: `record-qa-decision` records `needs-perf-test` as gating only with all three set. Otherwise it records the signal as advisory.
- `QA_UI_DESIGN_DOC`: unset is reported as a gap.

## Change measurement

change-scope reads these from the base commit's settings files or the caller's environment. See `change-scope --help` for how it measures changes and [branch-growth.sh](../../change-scope/scripts/lib/branch-growth.sh) for the render roots it uses when none are configured.

| Key | What it changes |
|---|---|
| `ORCH_SIZE_RENDER_ROOTS` | The render-mirror roots the measurement sets aside from production and test counts where their source changes in the same branch. |
| `ORCH_SIZE_TEST_PATHS` | Extra test-path globs for the measurement. |
