# Changelog

## Consumer-impacting changes

### 3.7.2

- New Pi agent panes inherit environment settings from the Pi session that opens them, including settings the tmux server never received.

### 3.7.1

- The README and `delegate_subagent` descriptions now explain that an agent can delegate only to targets listed in its `allowed-subagents` frontmatter.

### 3.7.0

- `pi-agents-tmux` now reserves `subagent`, `get_subagent_result`, `steer_subagent`, and `stop_subagent` for the root Pi session, including when installed on its own.

  You do: Use `delegate_subagent` from a child only for a single background target when both agents are in the project inventory and the child's `allowed-subagents` list includes the target, and move all other full subagent calls to the root Pi session.

### 3.6.0

- A subagent keeps the parent model and thinking level when its requested class has no usable model from the parent's maker and provider. A model named in the tool call takes precedence over the file and parent model settings.
- Set `subagentRefusedModelSelectors` to block selected models before a subagent starts. Use a comma-separated list of exact selectors or prefixes ending in `*`.

### 3.5.3

- When a pane agent finishes a turn without filing a completion, Pi wakes the parent with `needs_completion`. The child can still file its result for the same task.

### 3.5.2

- Pi pane agents inherit their lane's `ORCH_STATE_DIR`. Agents in linked worktrees can write hand-over receipts to the lane's workflow state without passing `--state-dir`.

### 3.5.1

- When the startup `pi-bridge` lookup finishes after a later lookup that found a different bridge, the later bridge stays approved. Commands to that bridge no longer fail with "Command origin is not a fixed probe or the resolved pi-bridge".
- Session shutdown waits for the task registry write that each sub-agent lifecycle event starts. A task status change made just before shutdown is saved before the session ends, and the write no longer creates the session's runtime directory again after it was removed.
- Subagents find the parent pane and balance their columns when the locale is not UTF-8.

### 3.5.0

- The exported agent stats interface gives pi-hooks the session's working task count from its task registry.

- A single `subagent` call accepts `model`, including `light:medium`. Unresolvable call models fall back to the agent file's model with one warning per extension session.
- A parent running without a UI (print or RPC mode) now runs the idle-stall watchdog for its pane agents. A pane agent that stalls after auto-compaction is marked `needs_completion`, so `get_subagent_result` stops waiting on it instead of running to its timeout.

#### Fixed

- Test runtime directories are removed after each test, pass or fail, so leaked fixtures no longer eject unrelated pull requests from the merge queue. The standalone spawn benchmark keeps its runtime directories until its final cleanup.
- Subagent model resolution sends the active registry through stdin, so large registries no longer block every spawn with `E2BIG`.

### 3.4.0

- Both child launch forms resolve model classes through kendex with the active Pi model registry. Unknown model facts preserve the native parent or default model.
- Agents with no model and parent-model settings retain inheritance. The start and send commands use the active registry. OpenRouter model IDs retain their vendor path. Exact pins keep their provider.

### 3.3.3

- A parallel sub-agent that fails with a long error returns its error within `resultMaxBytes` and `resultMaxLines`, as single and chain calls already do. The full error stays in the saved full-output file.

### 3.3.2

- Background children and headless pane agents default to a 2-hour deadline (`bgTaskTimeoutMs` 7200000), up from 30 minutes, so a child whose full validation run, bounded at 60 minutes, starts within 60 minutes of launch outlives that run. The idle-stall watchdog does not reach background children, so a hung one now runs up to 2 hours before termination; set `bgTaskTimeoutMs` lower to keep a shorter bound.
- Bridge arguments stay separate from the fixed Bash lookup at process launch. Custom bridge executable paths, including paths with spaces, remain supported.
- Pane command capture accepts fixed probes and the resolved bridge executable without a shell. Shutdown tests pass file paths as data instead of constructing child code.
- Session shutdown stops a pane agent's inbox poller before it waits for the pane title command, so a task queued during shutdown stays in the inbox instead of reaching the closing session.

### 3.3.1

- Scrolling the Agents popup reuses Markdown and trace layout until content, width or theme changes. The popup retains at most 16 task traces. Saving a managed agent refreshes asynchronously with a 120-second deadline, so Pi can process other events while it waits.

### 3.3.0

- Earlier handoff keys remain visible when a later chain step stops. Stopped and refused Monitor rows use warning indicators. Intended parent stops publish no failure activity.
- Reused background sessions above their context guard threshold start a fresh agent of the same type. The fresh brief includes the new task and the prior final result. The tool result and Agents panel report `reused as fresh (context N%)`. `sameSession: true` instead reports `refused`, with the guard's estimate, threshold and fresh-agent remedy.
- Empty agent and task strings no longer reject valid parallel or chain calls. Parent cancellation reports `stopped`. Provider failures keep their error status and message in the panel and tool result, including failures whose child process exits zero.
- `get_subagent_result` accepts `agent` with a background `sessionKey`, plus the next dispatch's optional `cwd` and `agentScope`, and reports the reuse guard's own context estimate and threshold. Orchestration checks these values before reusing stored agent IDs.
- `reusedSessionBudgetPolicy` no longer permits over-threshold reuse or truncates saved history. Existing values are read with a migration warning. Remove that setting. Keep `reusedSessionBudgetThreshold` and `reusedSessionContextLimitTokens`; use `sameSession: true` when a fresh agent cannot serve the task.

- Bridge and tmux commands enforce deadlines and terminate stalled children. All dispatch modes and their initial probes share one cancellation-aware child limit. Shutdown cancels and drains queued or active dispatch actions and owned commands. Inbox claim failures restore the queued task before releasing ownership. Headless pane agents now keep the background deadline; a nonpositive timeout uses the default instead of disabling it.

### 3.2.3

- Streamed sub-agent rows keep only their static call preview in the transcript, including after completion. Live progress stays in the existing Agents panel, which shows the tool's argument preview and last recorded progress time in UTC before usage totals. Expand a completed row with Ctrl+O to read its final result. Older rows no longer trigger Pi's off-screen transcript clear and replay on each child turn.

### 3.2.2

- Completion polling and task updates reuse the dashboard's cached task registry. Local writes update the cache, so sequential child usage writes and the next completion poll do not reread registry content. External registry changes apply on the next poll or update. The cache holds only the most recent runtime and clears when a session ends.
- Tool-call previews read agent definitions from memory instead of reading files while Pi draws them. File checks update the cached definitions outside rendering, so previews use changed agent files after the next check.

### 3.2.1

- Session startup keeps fresh transcripts and saved full outputs when their working directory exists and its name ends in whitespace. Cleanup previously trimmed the name and could delete these files.

### 3.2.0

- A one-shot result keeps its last 20 assistant messages, plus the newest earlier one with text when those 20 carry only tool calls, so the final answer survives a long tool loop. Each keeps only its text and tool-call parts, with tool-call arguments cut to the tool-details bound (8,192 characters per string, 50 array items, 80 object fields, nesting depth 4). The result's new `droppedMessages` field counts the messages it no longer lists, and the expanded view shows that count. The result keeps the last 65,536 characters of the child's stderr. Tool-result and user messages are no longer held in the result; the transcript still records them.
- Transcript records hold each event once: a record with an `event` no longer repeats it as a `raw` string. When more than 8 MiB of records wait to be written, the extension stops reading the child's stdout and stderr until the writer catches up.
- Transcripts and saved full outputs (`outputs/`) follow the lane retention rule: a session's directory is deleted once its working directory is gone (a merged worktree), and any file in it older than 5 days is deleted, when the next session starts. A transcript directory written before 3.2.0 follows the rule only after its session starts again. A child agent sharing its parent's directory prunes nothing and does not rewrite the parent's record. Completion deduplication keys are cleared when a session ends.

### 3.1.1

- The agent dashboard no longer rereads child transcripts while it draws: the widget render reads no transcript file, where before every frame read up to 96 KB per working row. Each working row's activity line and usage come from a per-transcript cache, which the usage poll advances by only the bytes a transcript gained since its last read; before, the poll parsed each growing transcript from its first byte. The activity line now moves at the poll interval (`completionPollMs`) instead of every frame, and a half-written transcript line no longer shows as raw JSON. The dashboard's registry sync re-reads the task registry only when the file's version changed, and skips finished task records that have not changed since it last applied them.
- Settings reads come from memory. A read is answered for one second without touching disk, then the settings files are read again. A change made in the extension manager, or a new session, applies at once; a hand edit to `settings.json` applies within one second. Before, every read went to disk.

### 3.1.0

- A `pane: true` agent runs headless where no tmux server is reachable (`$TMUX` unset, or the server it names does not answer): the dispatch runs it as a background one-shot process with the same model and thinking, completing through its final output as any background child does, on a fresh session per delegation unless the call passes `sessionKey`, which resumes that background lane under the `reusedSessionBudget*` settings, and with no `bgTaskTimeoutMs` deadline, as a pane has none; it heads the tool result with `pane-fallback reason=no-tmux` and a `Task ID:` line per headless task. Before, the call failed with `Persistent pane agents require tmux ($TMUX is unset)`. The new `paneOnly: true` parameter keeps that refusal. `stop_subagent` on an agent whose latest task ran headless now succeeds with `no_pane=<agent>` instead of failing on the missing pane.

### 3.0.2

- Subagent refusals and diagnostics now open with a `key=value` line naming the pane, agent or resolver involved, followed by the explanation and the recovery steps. The stale-pane-cwd refusal, the forceSpawn refusal for a live pane, the unknown-agent refusal and the Pi bridge resolver notice all carry it.

### 3.0.1

- A child, one-shot or pane, runs at the agent's frontmatter `effort` level when its model id carries no `:effort` suffix: the runner and the pane launcher pass it as `--thinking`. Before, an agent that inherited the parent's model ran at Pi's default thinking level whatever its `effort` key said. A live pane picks the level up on its next launch.
- The extension uses `PI_CODING_AGENT_DIR` only when root-anchored — a drive or UNC share on Windows, a leading `/` on POSIX. Anything else uses `~/.pi/agent`. The install helper is unchanged.

### 3.0.0

- **Breaking**: the settings namespace is renamed from `vstack` to `kendex`, with no compatibility fallback. Configuration previously read from `vstack.extensionManager.config["@vanillagreen/pi-agents-tmux"]` in `.pi/settings.json` is now read from `kendex.extensionManager.config["@vanillagreen/pi-agents-tmux"]`; settings still stored under the old key are ignored and this package silently falls back to its defaults until the key is renamed. The `package.json` block that declares these settings is renamed from `"vstack"` to `"kendex"` to match.
- **Breaking**: cross-extension interop symbols move from the `vstack.*` to the `kendex.*` `Symbol.for` registry (`kendex.pi-agents-tmux.installed`, `kendex.pi-agents-tmux.statusline`, `kendex.pi.activity`, `kendex.pi.agents`, `kendex.pi.mini-dashboard-stack`, `kendex.pi.modal-lock`, `kendex.pi.project-trust`). Symbol identity is the interop contract, so a package on the old namespace cannot see one on the new namespace — upgrade every installed `@vanillagreen` Pi extension together rather than one at a time.
- Project-root detection recognizes `.kendex-lock.json` instead of `.vstack-lock.json`.
- Repository, homepage, issue-tracker, and README asset URLs now point at `vanillagreencom/kendex`.

### 2.8.8

- `PANE_LAUNCHER_VERSION` bumped 10 → 11: the launcher template changed without the bump that recycles running panes, so live persistent panes recorded at version 10 were still on the older launcher. On upgrade each such pane is killed and relaunched once so it picks up the current template. The pinning test caught this on its first CI run after the suites returned.

### 2.8.7

- The completion poller no longer re-reads terminal transcripts on every tick (kendex#1453). Transcript fingerprints (size + mtime) were cached only when a usage parse both succeeded and persisted, so any terminal task whose usage failed to persist — or whose summary backfill kept coming up empty — had its whole transcript re-read every 2s for the life of the session; a 17h session with 22 tasks and 70MB of transcripts sat at ~30% CPU and ~20MB/s of reads while idle, with visible TUI input lag. Both poll paths now key the cache on the ATTEMPT: a terminal transcript is parsed once, and again only when its bytes change. The one-shot completion-event and session-restore paths still fingerprint on success, so a transcript whose registry write lost a lock race keeps one poll-loop retry.

### 2.8.6

- The idle-stall watchdog (kendex#63 workaround) gates on the rate-limit watchdog's retry state (kendex VST-361). A pane blocked on a Claude session/usage limit is idle, stale, and outbox-less — all three stall signals hold — so it was condemned as a "post-compaction stall" ~300s in while its retry was scheduled hours out; the orchestrator retired a healthy agent and redid its work. The check now skips (`rate-limited`, observable in diagnostics) while a retry is pending, the exhausted-retries path stays the single owner of that verdict, and the synthetic summary states its cause as undetermined instead of asserting a compaction hang it never verified. Because the rate-limit watchdog observes the limit inside the CHILD Pi process while the idle-stall watchdog polls from the parent, the pending-retry state is mirrored as a marker file under the shared runtime root (written child-side on schedule, cleared on fire/resolve/cancel/exhaustion, honored parent-side for one stall threshold past the retry time so a dead child cannot park its pane forever).

### 2.8.5

- The Transcript timeline reads the nested `toolCall`/`tool_call` end-event carrier — name, id, status, `isError`/`is_error`, arguments, result (the pi-session-bridge event-sanitizer shape). Previously a nested end fell back to `name:tool`, leaving its start marked `✖ no result recorded` beside a separate neutral `tool tool · ok` row, and a nested snake-case error flag rendered as success. Id-less fallback pairing is case-insensitive on the tool name.

### 2.8.4

- The Agents popup Transcript tab renders an event timeline instead of raw JSONL (kendex VST-327). One row per event — elapsed stamp, kind, capped one-line detail — covering input, assistant text/thinking previews, turn boundaries, and lifecycle records; a tool call collapses into a single row pairing start with result (name, primary argument, status, duration, result size), a tool-call-only assistant message renders as its calls, and errors/aborts/non-zero exits are `✖`-marked rows. No event type falls through to a raw JSONL line: unrecognized types render as their type and size. The tail read grew 24 KB → 256 KB, is byte-based and streaming (only the final window is materialized; the dropped prefix is newline-counted through a fixed buffer), cuts on a line boundary only, and states how many earlier events were dropped. Decoded text is scrubbed of C0/C1 terminal controls before rendering — JSON.parse would otherwise revive escaped OSC/CSI sequences the raw view kept inert. Native pane-session `message` records render as conversation content, and only trouble-shaped lifecycle records (`abort_*`, `*_failed`, escalations) carry the failure tone. New `e` key in the trace viewer opens the item's file in `$VISUAL`/`$EDITOR` (own tmux window), listed in the footer hint.

### 2.8.3

- Agents popup times are readable run-times, not machine stamps (kendex VST-316). Monitor tree task rows show elapsed run-time — `createdAt` → now while active, `createdAt` → `completedAt` once terminal — instead of a bare local `HH:MM` clock that was ambiguous (duration vs wall time) and jumped whenever a registry poll refreshed `updatedAt`; `updatedAt` is no longer a time-of-day source anywhere in the tree. Detail panes (Session Start/Latest, Task Summary Created/Done) render local human time (`Mar 24, 16:59`) instead of UTC ISO, and the Task Summary gains a Duration line once the task is terminal (the Summary text is cached until status changes, so a live elapsed there would freeze). Running elapsed is minute-granular (`<1m` under a minute) and keeps ticking even with spinner animation disabled — the popup timer now re-renders on a slow cadence while any task is live.

### 2.8.2

- Oneshot transcript records are written strictly in event order. Each record was a separate concurrent `appendFile` call; such calls land in any order under load, so a transcript could carry an earlier `message_end` after the final buffered partial and `getFinalOutput`/last-assistant-text extraction reported the wrong message (kendex#1311). Appends now run through one ordered chain (`createTranscriptAppender`); a failed write never blocks the next record and surfaces on the result as a `transcript write failed` diagnostic instead of being dropped.

### 2.8.1

- Child spawning no longer trusts `process.argv[1]` as the pi entry (kendex#192). Previously any existing script in `argv[1]` was re-invoked as if it were pi, so a standalone harness/test that imported `runner.ts` directly and dispatched a subagent re-ran the harness recursively — an unbounded fork bomb. Self-re-invocation now requires a pi entry basename (`pi`, `pi.js`, `pi.mjs`, `pi.ts`, `cli.js`, `cli.mjs`, `cli.ts`) AND proven pi package identity: the nearest `package.json` above the realpathed entry must have `name` `@earendil-works/pi-coding-agent`, or its `pi` bin entry (object form, or string form on a package named `pi`) must itself resolve to the realpathed entry script — merely declaring a `pi` bin does not qualify. A missing manifest continues the walk upward; any other manifest read failure (EACCES etc.) rejects immediately. Anything else — including a harness literally named `cli.ts` — falls back to resolving `pi` on PATH. Compiled-binary (`/$bunfs`) and pi dev-mode behavior are unchanged.
- New `PI_SUBAGENT_ENTRY` env var explicitly overrides pi entry resolution for direct-import harnesses/tests: a path to an existing `.ts`/`.js`/`.mjs`/`.cjs` script runs under the current runtime and is resolved to an absolute path against the parent's cwd (children spawn from the delegated agent cwd, where a relative path would not resolve); anything else is used as the pi executable/command itself — separator-bearing forms (e.g. `./bin/pi`) are resolved to absolute paths against the parent's cwd because the OS never PATH-resolves a command containing a separator, while separator-free names stay verbatim for PATH resolution. Spawned children inherit the override in resolved form — the bg runner sets it on the child env and the pane launcher exports it (or unsets a stale tmux-level value when no override is active) — so a delegating child at depth 2 does not re-resolve a relative override from its own cwd.
- New `PI_SUBAGENT_DEPTH` recursion guard, independent of entry resolution: every spawned child (bg one-shot and persistent pane) carries its generation in this env var, and spawning refuses with a loud error once depth would exceed 3. The refusal is raised before `subagents:started` is emitted, so a refused dispatch never announces itself and cannot strand a permanently-"running" task row in the dashboard/task registry. New exports from `extensions/subagent/pane.ts`: `PI_SUBAGENT_ENTRY_ENV`, `PI_SUBAGENT_DEPTH_ENV`, `MAX_SUBAGENT_DEPTH`, `currentSubagentDepth()`, `assertSubagentSpawnDepth()`, `removePromptTempDir()`; `getPiInvocation()` now returns `childDepth` and accepts an optional runtime parameter.
- `/tmp/pi-subagent-*` prompt dirs are now removed recursively/forcefully on child failure and refusal paths, and reclaimed immediately when the prompt write itself fails, instead of only after a clean unlink.
- `PANE_LAUNCHER_VERSION` bumped 9 → 10: live persistent panes recorded by an older version are killed and relaunched once on upgrade so they pick up the new launcher (depth guard + entry export). A pinning test now ties the constant to the launcher template so future template changes cannot ship without a bump.

### 2.8.0

- Pi 0.84.0 parity: the failed-bg-agent transcript flush now rebuilds the partial assistant message from streamed deltas. Pi's JSON/RPC `message_update` became delta-only (`toJsonEvent()` strips the cumulative `message` and `assistantMessageEvent.partial`), so flushing the newest event alone preserved a single delta instead of the answer-so-far — and the task-summary backfill, dashboard activity, and transcript display all read the assistant text from the event's `message`, so they recovered nothing from a bg agent that died mid-answer. The flushed `buffered: true` record now restores the rebuilt message onto the event's `message` field, where those readers already look, and repeats it in a record-level `partialMessage` field for direct inspection; both are omitted when the event still carries its own snapshot. Rebuilt blocks use Pi's own content shapes (`{ type: "text", text }` / `{ type: "thinking", thinking }`). When updates were seen but nothing could be rebuilt, the flush now emits a result diagnostic naming the unrecognized `assistantMessageEvent` types instead of writing an empty forensic record. New exports from `extensions/subagent/transcripts.ts`: `PartialAssistantMessageState`, `PartialAssistantContentBlock`, `createPartialAssistantMessageState()`, `applyPartialAssistantMessage()`, `partialAssistantMessage()`, `partialAssistantMessageDiagnostic()`, `resetPartialAssistantMessage()`.

### 2.7.1

- Bg one-shot tasks now complete promptly after Pi emits `agent_settled`; the runner accepts settlement only after the latest low-level run ends, transfers timeout ownership while shutdown is active, permits continuation cancellation only before termination delivery succeeds, bounds failed termination attempts, and reports forced completion only for a matching signal or exit status.
- Provider rate-limit retry remains scoped to persistent pane children so bg one-shot settlement cannot terminate a child with an advertised retry still pending.
- Dashboard usage parsing now streams transcripts, refreshes terminal tasks through their final transcript update, evicts fingerprints when tasks leave the retained dashboard set, and drains completion usage writes before session shutdown.

### 2.7.0

- Baseline: changelog introduced at this version. Consumer-impacting changes — behavior deltas, new/renamed/removed exports, settings and config changes, protocol/audit-shape changes — are recorded here from this version forward.
