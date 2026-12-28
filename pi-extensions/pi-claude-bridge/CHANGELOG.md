# Changelog

## Consumer-impacting changes

### 5.6.0

- Apps that embed the bridge can limit required Google Calendar sessions to a list of calendar IDs. The bridge blocks other Calendar reads and writes before they run.

### 5.5.0

- Apps that embed the bridge can read `accountModelCheck` to tell whether the Claude account check succeeded, failed or was skipped. The bridge keeps the current catalog when the check fails or is skipped.

### 5.4.1

- The bridge registers its bundled models without contacting Claude when Pi starts offline.

### 5.4.0

- Apps that embed the bridge can use `offeredByAccount` on refreshed models to show only models offered by each Claude account. The bridge still returns the full merged catalog.

### 5.3.1

- Callers can start a fresh turn with `persistSession: false` immediately after a Claude usage-limit error or a stream idle timeout on the same Pi session.

### 5.3.0

- Callers can pass `persistSession: false` to start a fresh Claude Code session with only the pending user messages. The bridge skips history import, and Claude Code saves no session for that turn. Opted-out turns reject deferred steers because Claude Code cannot resume their sessions. If a caller includes the same text in a later persistent turn, that turn can save it.
- After a Claude usage-limit error or a stream idle timeout, the bridge returns an error for an immediate request with `persistSession: false` on the same session. A retry a moment later works.

### 5.2.12

- Each turn of a running required Calendar query includes `requiredConnector` on its terminal assistant message, with the connector `name`, `callCount`, `errorCount`, and `pendingCount`. The counts cover calls issued on that turn. `pendingCount` counts calls whose results have yet to arrive when the turn ends.

### 5.2.11

- Connector sign-in works with accented credential directories and with a separate storage directory when Claude keeps organization metadata in the home settings file.
- On macOS, connectors can use the selected store's sign-in file if Keychain cannot supply it. Required Calendar turns accept a renewed sign-in saved to Keychain.

### 5.2.10

- Managed Claude turns no longer reuse the launch account's sign-in when the two accounts share a settings directory but use different credential stores.

### 5.2.9

- A Claude turn under a managed account saves that account's connector list even when it reused the list Pi read at startup, so the account's next Pi process starts with its connectors declared.
- A Pi process no longer replaces a newer saved connector list with the one it read at startup, so a connector disconnected since then stays undeclared in the next Pi process. `writeCachedConnectors` keeps a newer valid snapshot and returns `false`.

### 5.2.8

- A Pi turn with an empty tool list no longer sends Claude Code's built-in tools, such as Read, to Pi. These calls used to fail with "Tool read not found".

### 5.2.7

- Required connector errors include a `requiredConnectorCause` field so callers can distinguish a rejected sign-in from a failed Calendar read or a temporary inventory failure.
- Connector inventory uses only the sign-in from the selected Claude Code credential store. On macOS, it reports a Keychain read failure separately from a missing sign-in.
- Required Calendar turns fail when all Calendar tool results report errors, instead of returning a successful empty answer.
- A nonempty inventory response with only unknown or omitted connector states leaves the saved connector declarations intact.

### 5.2.5

- Turns that require Google Calendar ask Claude Code to renew a rejected sign-in token. If Claude cannot renew it, the turn reports a Claude sign-in failure.
- Turns that require Google Calendar fail when its connector cannot start, so a connection failure cannot appear as an empty calendar.

### 5.2.4

- When two Pi sessions open the same saved transcript and hold different conversations, each saves a session marker that names only its own Claude session.

### 5.2.3

- Pi Claude keeps recording connector calls and Claude session state in each open Pi transcript after another session closes.

### 5.2.2

- Pi Claude shows models pinned in a managed Claude Code profile, including models absent from Pi's catalog.
- Closing a Pi SDK session releases the bridge's reference to it. Tool-result continuations skip the model catalog lookup.

### 5.2.1

- If you enable account connectors during a turn, the bridge tells you why it refuses a queued follow-up that requires Google Calendar.

  You do: Send the follow-up again as a new turn.

### 5.2.0

- Pi Claude adds models reported by your signed-in Claude Code when Pi refreshes its model menu. New models can appear without a Pi or bridge update.

### 5.1.1

- If the host switches profiles while a turn waits for Google Calendar, the connector cache stays in the original Pi directory and the Claude child can resume a conversation rebuilt in its original profile.

### 5.1.0

- Pi integrations can keep the account default, turn off account connectors, or require only Google Calendar for one session. Each new Claude Code child uses the current scope. Requests marked `cacheRetention: "none"` do not load account connectors or change the session's scope.
- Each child that requires Calendar waits for a live inventory read. The turn reports what to do if declarations are off, the connector list is unavailable, or Calendar is missing. A completed empty inventory replaces stale cached connectors. Pi tools and the connector write policy stay unchanged.

### 5.0.7

- Update the bridge's HTTP dependencies to proxy-addr 2.0.8, hono 4.13.19 and ip-address 10.7.6, which fix GHSA-jqcg-44mw-7w3h (critical), five hono advisories and an ip-address advisory.

### 5.0.6

- A turn that carries no Pi tools no longer gets Claude Code's own file, shell and web tools. Since 4.0.4, an ordinary or embedding-host session that asked for a tool-free answer ran the child with those tools enabled and permission checks bypassed. Such a turn now has no tools, and the bridge shows no notice for it. Sessions with Pi tools, Pi's own one-shot calls and connectors sessions keep their existing restrictions.

### 5.0.5

- Bundle the Agent SDK through its supported core entry so tool validation uses the patched package-owned Zod and URI dependencies. Update the installed HTTP server dependency to @hono/node-server 2.1.8.

### 5.0.4

- Update the bridge's MCP dependency graph to @hono/node-server 2.1.5, which includes the fix for GHSA-rmxm-3fg6-px4f.

### 5.0.3

- Update the HTTP body parsing and JSON-schema URI dependencies to body-parser 2.4.0 and fast-uri 3.1.9, which fix the reported denial-of-service and URI-handling advisories.

### 5.0.2

- The shipped bridge bundles use zod 4.6.7, which fixes the oversized-collection validation memory advisory GHSA-mrhx-c7xc-m3w5.

### 5.0.1

- A tool that asks the active Pi Claude provider a separate question in the same conversation gets an error it can retry after the tool finishes. The outer turn can finish instead of hanging on the nested request. Nested requests with their own session remain independent.

### 5.0.0

- **Breaking:** The model menu offers Pi's Anthropic registry entries at run time. A model absent from that registry no longer appears in the menu. A saved model that Pi’s Anthropic list no longer has falls back to Pi’s starting model, so pick a model again once. Pi shows its fallback message. Claude Code chooses the safety fallback. New registry entries need no bridge release. An unknown model request handed to the bridge keeps its ID and shows one notice per session.

  You do: Select a `pi-claude` model from Pi's model menu if your saved model is absent from the list.

- Safety fallback notices use registry display names when available. Unknown model notices show one plain line. Model resolution details go to the debug log.
- The bridge-owned in-process tool server now uses public MCP SDK 1.32.1, replacing the Agent SDK's embedded server. Tool schemas, descriptions and bridge handlers stay in place; native validation wording and missing-argument defaults follow the public SDK. This does not establish that child or remote servers are patched, or enable HTTP input limits or bearer-audience validation.

### 4.2.0

- A managed Claude profile keeps `CLAUDE_CODE_OAUTH_TOKEN` when its config directory matches the launch account, including the default account. Other profiles discard the inherited token. Without a token, the child uses the profile folder login.
- Claude Haiku 5.5 (`claude-haiku-5-5`) is selectable under the `pi-claude` provider, listed ahead of Haiku 4.5, with 1M context and 128k output.

### 4.1.0

- Claude Sonnet 5.5 (`claude-sonnet-5-5`) is selectable under the `pi-claude` provider, listed ahead of Sonnet 5, with 1M context, 128k output and `xhigh`/`max` effort. Claude Code gets Claude Sonnet 5 as its safety fallback, and the bridge announces a switch to it; which declined turns re-run there is Claude Code's own routing.
- The installed `DEVELOPMENT.md` names pi-extension-manager's resolver contract in plain text instead of a relative link, so a scope without pi-extension-manager holds no dead link.

### 4.0.11

- After Pi compacts or navigates the history while a request is still being answered, Claude Code receives that request again as live input, with any steers queued behind it, ahead of the continuation notice. Before, the notice alone was the live prompt and the request became imported history or was gone with the summary, so a reply could ignore it ("No response requested."). Tool calls that already ran are still imported once and not run again. New user messages that arrive with the rewrite follow the request in the same prompt.
- Any rebuild of the Claude session from Pi history sends every pending user message as the prompt, as resuming already did. Before, it imported all but the last one as history.
- A prompt sent right after an abort, before the aborted query has finished shutting down, now waits for it and gets its own answer. Before, it was queued on the dying query and its turn ended aborted with no reply.
- Reported, with the live reproduction and the original fix, by Janque (kendex#3623).

### 4.0.10

- Escape during queued-message replay stops the current Claude Code child and ends the Pi turn as aborted, even when the child sends no further message. Silent replay children also receive the stream-idle deadline.

### 4.0.9

- An explicit `provider.settingSources` list now loads verbatim with connectors off and `appendSystemPrompt` on. Loading `user` settings skips the Pi agent-directory `AGENTS.md` fallback, as it does with connectors on. Project context and Pi skills still append. Unset source defaults are unchanged. The bridge pins `ENABLE_CLAUDEAI_MCP_SERVERS=0` in command-line settings as well as the child environment, because a user settings `env` map can replace inherited values. Strict MCP config is now mandatory with connectors off, even if `strictMcpConfig` is false, because user-scope MCP servers otherwise load independently of the source list. Only bridge-declared MCP servers load in that mode.

### 4.0.8

- The tool names, full tool arguments and parked tool results of a Claude Code query are released when the query ends, instead of staying in memory until the next query or session end.

### 4.0.7

- This release changes no shipped code, no declared dependency range and no behaviour, and fixes no security advisory for an installed bridge. The package's own lock, which `npm audit` and Dependabot read, now resolves fast-uri 3.1.8, hono 4.13.11, ip-address 10.7.2 and qs 6.16.0, the releases that fix their published advisories. Those four packages reach the bridge only through the MCP SDK (`@modelcontextprotocol/sdk`), a development dependency that a kendex or Pi install omits. The Claude Agent SDK, which the bundle inlines, carries its own copy of fast-uri, older than 3.1.8; no Claude Agent SDK release through 0.3.285 updates that copy.

### 4.0.6

- A query no longer reads the whole Claude executable to check its type. The bridge reads the first 16 bytes and remembers the result until the file's modification time changes.
- The restore check no longer serializes the whole Pi history after each assistant message. Each stored message is serialized and hashed once per process. Summary, custom and edited messages are hashed again at each check. The check then hashes the list of per-message hashes. The check's format changed, so the first resume of a session saved by 4.0.5 or earlier rebuilds the Claude session from Pi history once.
- A tool call's streamed arguments are parsed once, when the block completes, not again at each fragment.
- With debugging off, the bridge no longer serializes a tool result, or lists or serializes any other collection, for a debug line it never writes. With `CLAUDE_BRIDGE_DEBUG=1` set, no debug line copies tool output or the text of the user's prompt into the log.
- Settings reads come from memory. A read is answered for one second without touching disk, then the settings files are read again. A change made in the extension manager, or a new session, applies at once; a hand edit to `settings.json` applies within one second. Before, every read went to disk. The bridge's own `claude-bridge.json` files are read the same way.

### 4.0.5

- A connectors session that loads Claude user settings (the default; the README's Connectors section says how `provider.settingSources` changes that) no longer forwards the Pi agent-dir `AGENTS.md` (`~/.pi/agent/AGENTS.md`, or the file under `PI_CODING_AGENT_DIR`) when no `AGENTS.md` is found from the working directory up. Global instructions for such a session belong in Claude's user level: `~/.claude/CLAUDE.md`, the `CLAUDE.md` in the account's Claude config directory, or a Claude output style. Instructions kept only in the Pi agent-dir file no longer reach it outside a repository. Other sessions, and a repository `AGENTS.md`, are unchanged.

### 4.0.4

- **Requires Pi 0.86.0 or later**, reported at startup: a host below the floor gets one message naming the version instead of a provider that registers and then cannot bridge a tool. Pi 0.86 moved the system prompt and the tool declarations out of the provider's `Context` fields and into `system` entries of the message transcript. The bridge read the retired fields, so on Pi 0.86 and 0.87 a `pi-claude` session reached the model with no file or shell tools at all: Pi's tools were never bridged onto the `custom-tools` MCP server, while Claude Code's own built-ins stayed disabled. Pi's skills block and forwarded prompt context were dropped from the child's prompt the same way. Both are now read from the transcript, off the host namespace rather than as named imports, so an older host still loads the extension and is told to upgrade. The declared Pi peer range names 0.86.0 as its floor (kendex#2749).
- Claude Code's file, shell and web built-ins are disabled only when Pi's tools actually reached the child on the bridged server. A turn that resolves no Pi tools now keeps them and shows a notice, instead of leaving the session with neither set. The rest of the denylist, which Pi never replaced, stays denied: subagents, tasks, skills, todos, teams, worktrees, scheduling and the meta-tools. Pi's own one-shot calls (compaction and branch summaries), which carry no tools by design, are unaffected. A connectors session is also unaffected: its built-in restriction is a security boundary rather than a substitution, and its notice says so.
- A new Pi session's first turn no longer resumes a Claude Code session that was never written. On Pi 0.86 that turn arrives as a system entry followed by the user message, and the system entry carries no Claude Code record; the bridge treated it as prior history, minted a session id, wrote no file, and the second turn failed with `No conversation found`. Prior messages that carry no record are now a clean start: no session is created, none is deleted, and no record is stored (kendex#2749).

### 4.0.3

- Claude Opus 5.5 (`claude-opus-5-5`) is selectable under the `pi-claude` provider, listed between Fable 5.1 and Opus 5, with the same 1M context, 128k output and `xhigh`/`max` effort mapping as Opus 5 and the same Opus 4.8 safety fallback (kendex#2782).

### 4.0.2

- Pi 0.84.4 and later compact between tool execution and the next assistant response, which can rewrite the conversation while a bridge query is still waiting for a tool result. That query's Claude Code session held the history Pi had replaced, so every further request in the tool loop re-sent it and Pi compacted again and again. The bridge now restarts the query at that boundary: the next provider callback stops the stale query and opens a replacement over Pi's compacted context, so Claude Code sees the summary and the retained messages. Pi's context is imported whole, so the results of the tool calls Pi executed are carried across exactly once and none of them runs again. A turn in which the child ran a call Pi never sees — a claude.ai connector, or a foreign MCP tool loaded from Claude Code's own settings — is not handed over at all: those calls never reach Pi's messages and their results are never recorded, so no rebuild can carry them, and the query keeps its own history rather than risk the model repeating an account-visible call. The replacement takes a new Claude Code session id instead of reusing the one the stopped child may still be writing to, and that child's transcript is left in place. A compaction observed while a query runs also survives that query's end, so the next turn rebuilds rather than resuming the replaced history. Interrupted tool calls at a compaction boundary are now reported as expected teardown instead of a tool-result integrity fault. A turn stopped before the replacement starts ends on that abort instead of spawning it, and a failure while the stale query is being torn down surfaces on the waiting turn rather than leaving Pi with a stream that never ends. A compaction with no active query, and ordinary tool-result delivery, are unchanged.
- The bridge publishes the Anthropic login its child query authenticated as, on `Symbol.for("kendex.pi.claude-bridge.billing-identity.v1")`. The surface is `{ version: 1, currentLoginEmail(sessionId): string | undefined }` and answers for the requested Pi session only. It returns an email when the latest child attempt in that session reports the first-party backend with no API key in use. An API key, a Bedrock, Vertex, Foundry, Anthropic-AWS, Mantle or gateway backend, a child that has not started, a failed probe, and a request stopped by the logged-out credential check all answer `undefined`. Concurrent session lanes cannot overwrite each other, and an older probe cannot overwrite a newer result in the same lane. Session shutdown clears only that session's lane. The process publisher remains available to surviving sessions and a reloaded primary replaces it over the shared lane state.
- `accountInfo()` is now probed for every child query rather than only a routed one. Nothing waits for it, so it stays off the turn's critical path; a routed query still reuses the same call for its router telemetry.

### 4.0.1

- Require Claude Agent SDK 0.3.261 or later; the tested SDK bundles Claude Code 2.1.261. A configured or PATH-selected Claude executable still takes precedence and must be 2.1.255 or later for Fable 5.1.
- Fable selection now uses `claude-fable-5-1`, displayed as Claude Fable 5.1. Update saved model selections and model-effort override keys to the new ID.

- `PI_CODING_AGENT_DIR` is used only when it names a root-anchored path — a drive or UNC share on Windows, a leading `/` on POSIX. Anything else uses `~/.pi/agent`.

### 4.0.0

- **Breaking**: the settings namespace is renamed from `vstack` to `kendex`, with no compatibility fallback. Configuration previously read from `vstack.extensionManager.config["@vanillagreen/pi-claude-bridge"]` in `.pi/settings.json` is now read from `kendex.extensionManager.config["@vanillagreen/pi-claude-bridge"]`; settings still stored under the old key are ignored and this package silently falls back to its defaults until the key is renamed. The `package.json` block that declares these settings is renamed from `"vstack"` to `"kendex"` to match.
- **Breaking**: cross-extension interop symbols move from the `vstack.*` to the `kendex.*` `Symbol.for` registry (`kendex.pi.claude-account-router.v1`, `kendex.pi.claude-bridge.account-host.v1`, `kendex.pi.claude-bridge.query-lanes.v1`, `kendex.pi.claude-bridge.request-lane.v1`, `kendex.pi.claude-bridge.scheduled-persistence.v1`, `kendex.pi.claude-bridge.shared-session-lanes.v1`, `kendex.pi.claude-bridge.started-lanes.v1`, `kendex.pi.extension-config-resolver`, `kendex.pi.extension-manager.open-quick-settings`, `kendex.pi.project-trust`). Symbol identity is the interop contract, so a package on the old namespace cannot see one on the new namespace — upgrade every installed `@vanillagreen` Pi extension together rather than one at a time.
- Project-root detection recognizes `.kendex-lock.json` instead of `.vstack-lock.json`.
- Repository, homepage, issue-tracker, and README asset URLs now point at `vanillagreencom/kendex`.

### 3.2.2

- **A tool call can no longer wedge the session by never reaching Pi, and a lagging stream can no longer dispatch the same call twice (kendex#1469).** From the 2026-08-17 session that sat deadlocked 5h39m behind one `web_fetch`, five related fixes to the MCP↔stream pairing machinery:
  - The grace-timer finalize settles a still-streaming block's arguments from the MCP handler's schema-validated copy — the SDK only invokes handlers with complete input — instead of parsing truncated partial JSON, which forwarded `{}`-argument calls that Pi executed and errored (`Validation failed … Received arguments: {}`).
  - Sibling calls whose handler has fired are settled the same way; a sibling with no fired handler re-arms the grace (up to 3×) and, once grace is exhausted, is pruned (`partial_tool_calls_pruned` diagnostic) rather than executed with truncated arguments — a truncated bash command must never run.
  - Every id an ended turn hands Pi is stamped forwarded, and the streamed, completed-message, no-stream-events fallback, and finalize paths all suppress a cross-turn replay of a forwarded id — previously the replay re-dispatched the same call in the next turn (the observed duplicate executions under one tool-call id). Within one turn, a completed-message block also suppresses its lagging stream twin, and `endToolUseTurn` prunes any block still carrying partial JSON, so truncated arguments can never reach execution on any end path. A completed-message yield arriving after its turn already ended records ids only — it no longer appends calls into the content array Pi already holds by reference.
  - A handler whose call never reached Pi is failed with a retryable error — at the delivery site for settled callback generations, with a grace-finalize backstop (`tool_handler_stranded` / `tool_handlers_stranded` diagnostics) — instead of waiting forever behind the "provider may be stuck" warning; failed ids are marked dead so no late replay can execute them behind the model's back. A grace timer consumed by an already-forwarded id still settles and ends the turn for its executable siblings instead of leaving the stream with no backstop.
  - Message-boundary reaping of early tool results now PARKS them consumably instead of destroying them (label `stale_queued_tool_results_dropped` → `stale_queued_tool_results_parked`), and `claimToolCall` can pair a late-firing handler with its own queued or parked result — exact arguments first, so it can never steal a live same-name sibling's id — because the SDK staggers handler invocations and "still queued at the boundary" never proved the handler gave up. Previously such a handler errored with "no matching tool_call id" and the model re-ran an already-executed call.

### 3.2.1

- **Parallel Pi conversations and subagents no longer share mutable bridge request state.** The provider's process-global active query, Pi stream, context stack, watchdog ownership, and persisted Claude session bookkeeping could be overwritten when two `streamSimple` calls overlapped in one process. That allowed one conversation to abort, resume, or deliver tool results through another conversation's state, most visibly as hanging parallel subagents and stalled independent tool loops. Each request now runs in an `AsyncLocalStorage` lane keyed by Pi's stable provider `sessionId`; promise continuations, nested tool continuations, and the abort handler (which re-enters its lane explicitly, since an abort issued from another conversation's context would otherwise mark that conversation's record) all act on that lane, while direct hosts that omit `sessionId` keep the previous single-lane behavior. Lane registries are shared across separately loaded extension module instances so child lifecycle events persist and clean up the primary provider's state; each session's entries are pruned on its own shutdown without disturbing concurrent siblings, including an in-memory (`--no-session`) fork, which mutates the session id before shutdown; the lane a session started in and its pending persist timer are recorded per `SessionManager` on the same shared registries, so a shutdown handled by a reloaded module instance still prunes the right lane and cancels only that session's persist (`cancelScheduledSessionPersistence` now takes the manager). Requests sent with `cacheRetention: "none"` — Pi's `/compact` and branch-summary one-shots, which carry a fresh `sessionId` per call — release their lane as soon as they settle, so a long-lived process does not accumulate one lane per compaction; a host that sets `cacheRetention: "none"` on ordinary turns therefore gets no Claude-session continuity across them, matching the hint's meaning. An empty `sessionId` remains a distinct lane rather than being treated as missing, and named lanes can never claim the direct-host default session. Concurrent parent/child requests, sibling aborts, aborts issued from another lane's context, cross-module state access, lifecycle cleanup, foreign-conversation protection, and independent parallel tool-result loops are covered by regression tests.

### 3.2.0

- **Pi 0.84.0 parity: `AGENTS.override.md` is now honored when forwarding context to Claude Code.** Pi added per-directory `AGENTS.override.md` files that replace `AGENTS.md` in the same directory; the bridge mirrors the `AGENTS.*` half of that discovery and previously forwarded the superseded `AGENTS.md`. Per directory the bridge now tries `AGENTS.override.md`, `AGENTS.md`, then `AGENTS.MD`, and only accepts regular files. Pi's candidate list continues with `CLAUDE.md` and `CLAUDE.MD`, which the bridge deliberately omits — the Claude Code subprocess loads `CLAUDE.md` natively, so forwarding it would apply the same context twice. A candidate that exists but cannot be stat'd (dangling symlink, permissions) is now traced through `debug()` rather than skipped silently, since skipping an override silently forwards the file it was meant to supersede.

### 3.1.6

Found while reviewing drovr's 3.1.4 re-vendor (VST-53), same shape in the 3.1.5 source.

- **A failed account rotation now surfaces an error event instead of ending the turn silently.** The account-retry continuation drained the rotated attempt inside a `try`/`finally { stream.end() }`, so when the drain threw the stream ended FIRST and the pipeline's `.catch` then pushed its error event into an already-ended stream — a silent drop (`EventStream.push` is a no-op after end). The consumer read a failed rotation as a normal completion. The stream now ends exactly once per outcome: after a successful drain on the success path, and in the `.catch` AFTER the error event is pushed on every throw path. Only reachable with an account router published under `Symbol.for("kendex.pi.claude-account-router.v1")`; consumers without one never enter this branch.

### 3.1.5

Two follow-ons from the 3.1.4 release (kendex#1041), verified against the shipped bundle.

- **A throwing debug argument no longer escapes `debug()`.** The lazy-thunk evaluation and `JSON.stringify` introduced for VST-15 ran OUTSIDE the try that makes logging best-effort, so a thunk that throws — or a stringify failure on a circular structure or BigInt — propagated out of `debug()`. One such call site sits inside the SDK stream loop (`consumeQuery`'s per-managed-message trace), where the escape aborted the user's turn exactly when they had enabled debugging. Formatting failures now degrade that argument to an `[unprintable: <error message>]` placeholder; the remaining arguments still log.
- **Integrity toasts no longer point at a diag log that was never written.** 3.1.4 gated `diagDump` on `CLAUDE_BRIDGE_DEBUG` (VST-15) but left the tool-result integrity notifications unconditionally saying "see `<diag log path>`" — a file that does not exist in a default run. Without the debug flag those toasts now advise re-running with `CLAUDE_BRIDGE_DEBUG=1` to capture a diagnostic dump; with it, they keep pointing at the real log.

### 3.1.4

All three found by memsira while re-vendoring 3.1.3 (VST-14, VST-15, VST-16), verified against the shipped bundle at `90f246ed`.

- **Connector priming is now bounded and backs off on persistent failure (VST-14).** The inventory request `primeConnectorServers` issued carried no abort signal, so a hung claude.ai call had nothing bounding it — and since 3.1.0 removed the process-lifetime failure pin, nothing stood between "cached forever" and "one new HTTPS request per turn": a persistently failing account re-primed on every cold-key turn indefinitely. The request now carries a 10s deadline (the account-host probe's budget), and a failed or timed-out attempt arms a 60s per-scope cooldown before the next retry. Failure stays non-fatal — no connectors declared, disk-cache fallback unchanged — and loud in the debug log. Missing credentials are exempt from the cooldown (a local file check with no request to bound), so a just-completed `claude login` still takes effect on the next turn.
- **`diagDump` is gated on `CLAUDE_BRIDGE_DEBUG`, and the deferred-drop entry carries no user content (VST-15).** Diagnostic dumps were written to `<piUserDir>/claude-bridge-diag.log` unconditionally — including 60-char previews of user-authored prompt text in every `deferred_user_messages_dropped` entry — on hosts that never enabled any debug flag, in a log outside any host app's retention and cleanup boundary. `diagDump` now early-returns unless `CLAUDE_BRIDGE_DEBUG=1` (the same discipline as `debug()`), and the drop entry records site, count, per-message text lengths, and an image-only count — never message text. MIGRATION for hosts that read the diag log in post-mortems: set `CLAUDE_BRIDGE_DEBUG=1` to keep receiving entries.
- **The managed stream path no longer pays a per-SDK-message `JSON.stringify` when debugging is off (VST-15).** `consumeQuery`'s managed-message trace built its payload before `debug()` could check the DEBUG flag, once per SDK message — including one `stream_event` per streamed token. `debug()` now evaluates function arguments lazily after its early return, and the call site passes a thunk.
- **`normalizeRateLimitUtilization` no longer discards exactly 1, so the utilization warning fires at 100% (VST-16).** The fractional (`0 < v < 1`) and percent (`1 < v <= 100`) branches both excluded exactly 1, which normalized to `undefined` and read as "no warning" — suppressing the advisory `allowed_warning` toast at precisely full utilization. Exactly 1 now reads as the fractional form (100%): the fail-closed direction, since under the percent convention 1% falls below the 80% threshold anyway. The `rejected` rate-limit path never called this helper and is unaffected.

### 3.1.3

Found by drovr while re-vendoring 3.1.1 (drovr DRO-39), verified live against claude 2.1.220.

- **The connectors-mode allowlist hook no longer denies `ListMcpResources`/`ReadMcpResource` (kendex#1011).** Same alias mismatch as kendex#1007, but functional: a PreToolUse hook's `tool_name` carries the CLI's canonical (aliased) spellings `ListMcpResourcesTool`/`ReadMcpResourceTool`, while the fail-closed allowlist tested membership against the request-side spellings — so 3.1.0 silently removed the MCP-resource discovery capability it documented as preserved (and with it the mirrored resource-read audit trail kendex#1007 chose to keep). The hook now accepts both spellings of each discovery tool, derived from a single `SDK_TOOL_ALIASES` map that request-side and delivered-side surfaces share, so the pairs are declared once. The SDK option surface (`disallowedTools` un-blocking) is unchanged — it correctly uses request-side spellings, which the SDK's rule parser alias-normalizes. `ToolSearch` was never affected.

### 3.1.2

Both fixes found by memsira and drovr while re-vendoring the bridge.

- **A second mid-query steer no longer delivers the first steer to Claude twice (kendex#1009).** The deferred-replay plan captured the ENTIRE trailing user run on every provider callback, with no bound on what an earlier callback of the same query had already queued — so steer #1 replayed once on its own and again inside steer #2's concatenated prompt. `planDeferredUserReplay` now takes a `capturedThrough` lower bound (the caller passes the query's own captured position, correct for reentrant and foreign one-shot queries too) and only NEW trailing user messages are queued. The kendex#967 cursor-hold semantics for uncaptured empty runs and the kendex#993 image-block replay are unchanged.
- **The dead child-internal suppression entries for the MCP-resource built-ins are removed, and their mirroring is now deliberate (kendex#1007).** `CHILD_INTERNAL_TOOLS` listed the request-side spellings `ListMcpResources`/`ReadMcpResource`, but the SDK renames these tools on the stream side (`ListMcpResourcesTool`/`ReadMcpResourceTool`), so the suppression never fired and resource reads always mirrored into Pi. Per consumer decision (memsira + drovr), that visibility is the contract: a resource read is a real account-surface access and the Pi mirror is the audit surface for out-of-process hosts, so the two tools are now excluded from the suppression set under BOTH spellings and stay mirrored. `isChildInternalTool`/`isChildExecutedTool` now return `false` for `ListMcpResources`/`ReadMcpResource` (previously `true`, though the stream never presented those spellings). `ToolSearch`/`ScheduleWakeup` suppression (kendex#980) is unchanged.

### 3.1.1

- **Idle-window foreign (subagent-shaped) queries no longer swap or rewrite the shared Claude session (kendex#1001).** 3.1.0 protected subagent queries that arrive while the parent query is ACTIVE; one that starts while the parent is IDLE was indistinguishable from the parent conversation, so its short foreign context rebuilt the parent's session file from foreign history and its completion replaced the parent's session record with the child's id — a prompt-cache flush in both directions per use. The bridge now stamps each session record with a conversation fingerprint anchored on the opening messages of a pi history — the elements that never change (compact/tree-nav mutations set `needsRebuild` and are exempt from the check). A mismatching context that is no longer than the recorded conversation runs as a clean one-shot with exactly the reentrant-path semantics: no resume id, no session-file delete/rewrite, no record replacement on completion or failure, and any steers it captured continue its own child session rather than resuming the parent's. A mismatching context LONGER than the record's cursor still rebuilds (a real conversation only grows, so this lets the genuine conversation reclaim a record ever captured under a foreign fingerprint instead of degrading permanently to one-shots).
- The fingerprint is component-wise — `u:<12hex>` (short sha256 of the first user message's normalized text) or `u:<12hex>|a:<12hex>` (plus the first assistant message's normalized text once the conversation has one) — because a first user message alone is a weak anchor: unrelated conversations routinely open with identical text ("continue"), and a same-opener foreign context aligned with the cursor would resume across genuinely different histories. The user component must always match; the assistant component is compared only when both the record and the incoming context carry one, so a record stamped on turn 1 (no assistant yet) still matches its own grown conversation and upgrades to the two-component form on its next reuse.
- A foreign or reentrant one-shot with unresolved tool state at abort/teardown no longer marks the parent's record `needsRebuild`/`forceRotate`: the mismatch choke point (`reportToolResultMismatch`) and the cursor-advance delivery paths now observe the query's detachment, so such a query emits its full diagnostics and integrity entries without ever touching the shared record.
- The persisted `claude-bridge-session` entry gains a `conversationFingerprint` field. Entries written by earlier versions restore as identity-unknown and keep the pre-fingerprint behavior; such records adopt the anchor on their first REUSE-matched turn. New exports: `conversationFingerprint`, `conversationFingerprintsMatch`.

### 3.1.0

- **Connectors mode now enforces a fail-closed builtin ALLOWLIST at call time.** Every connectors-mode child carries a `PreToolUse` hook that permits only Pi's bridged custom tools (`mcp__custom-tools__*`), claude.ai connector tools (`mcp__claude_ai_*`, writes still subject to the write-deny gate), and the discovery built-ins (`ToolSearch`, `ListMcpResources`, `ReadMcpResource`) — and denies everything else, including future CLI built-ins the static denylist has never heard of. The hook applies in BOTH write modes (a one-shot write executor is still a connectors session ingesting third-party content), and every exception path inside it converts to a deny. New exports: `connectorBuiltinAllowlistHook`, `isAllowlistedConnectorSessionTool`, `denyAllToolsHook`.
- **MIGRATION: `enableConnectors` and `connectorWriteMode` now resolve from user-scope settings and env only.** A project's checked-in `.pi/settings.json` or `.pi/claude-bridge.json` can no longer flip them, even for a trusted project — connectors expose live account data, so a cloned repo must not be able to switch them on (or un-gate writes) by being the cwd. If you previously enabled connectors per-project, move the keys to `<PI_CODING_AGENT_DIR>/settings.json` (or `claude-bridge.json`), or set `CLAUDE_BRIDGE_ENABLE_CONNECTORS`/`CLAUDE_BRIDGE_CONNECTOR_WRITE` in the process env. Note the boundary precisely: this closes the *checked-in-file* channel; the process env remains an accepted channel by design, so an embedding whose launcher lets a project script set the bridge's env still controls these switches — env hygiene is the embedder's contract. All other options keep the existing trusted-project layering.
- **Reentrant (subagent) queries no longer touch the shared Claude session.** A subagent call routed through the parent's provider instance used to be able to shrink the parent's cursor to its own short context, clamp into a REUSE plan that resumed the parent's Claude session, or overwrite the parent's session record on completion. The prompt-batch planner now rejects a cursor beyond the messages array as proof of foreign context, the delivery-path cursor can only advance, and a reentrant fresh query runs as a clean one-shot: no resume id from the parent, no shared-session writes.
- **Deferred (mid-query) user messages are never silently lost on failure paths (#967 invariant, closes kendex#993).** Every path that discards captured steers now records a `deferred_user_messages_dropped` diagnostic (count + previews), and any session record that survives the drop is persisted with `needsRebuild` so the next turn re-imports the steers from Pi history instead of resuming past them forever. Previously a terminal failure persisted the advanced cursor with no rebuild, losing the steers permanently — and a FAILED deferred replay (continuation error, or no session to resume) finalized the turn as a success with the messages gone; those legs now surface the failure and mark the rebuild too.
- **Deferred replay preserves image blocks (kendex#993).** The replay queue was text-only, so a mid-query user message carrying images replayed as its text alone and an image-only steer was skipped entirely. Captured runs now carry their block form and replay through the same block path as the main prompt, so images survive; image-only runs are captured instead of dropped.
- Terminal `result` failures and late connector results arriving after a tool-use turn boundary (Pi stream already ended) are now captured: failures classify for account routing instead of masquerading as success, and a connector result observed late is audited `ok`/`error` instead of `unobserved`.
- A managed rate limit whose SDK iterator then throws is counted once: the router's `recordRateLimit` cooldown is no longer doubled by a re-classified `recordFailure` for the same rejection. Companion-router callbacks are also exception-isolated — a throwing telemetry callback can no longer fail a delivered turn.
- A failed connector-inventory prime (network blip, missing credentials) is no longer cached for the process lifetime; the next turn retries, keeping declarations and the disk-cache fallback reachable.
- A managed profile with a missing `.credentials.json` no longer silently borrows the DEFAULT account's OAuth token: when a credential dir is explicitly selected, only that dir is probed (`credentialCandidatePaths`).
- The account probe child (`probeProfile`) now runs under full bridge tool isolation plus a deny-all `PreToolUse` hook — it previously spawned with `bypassPermissions` and no tool restrictions.
- Non-success terminal subtypes (`error_max_turns`, `error_during_execution`) surface with session bookkeeping intact as before, and the session-verify warning toast now home-relativizes paths (the local diagnostic dump keeps absolutes).
- New exports: `scopeKeyFor` (the canonical credential-scope key rule shared with the connector cache's on-disk format) and `connectorServersSnapshot`.
- Internal module split: `index.ts` shed the SDK-stream consumer, account host/probe, query-option assembly, connector runtime, and command registration into dedicated modules. The bundle's export surface is unchanged (verified by diffing the export list before/after).

### 3.0.1

- **Connectors mode now loads only USER-scope settings in the child Claude Code** (previously `["user", "project", "local"]`). Claude Code settings files can set an `env` map and `apiKeyHelper`, so a checkout's `.claude/settings.json` could reintroduce the provider-override env the bridge scrubs from the child (e.g. `ANTHROPIC_BASE_URL`) on any connector query run in that cwd. Connector state lives in user scope, so connectors still surface unchanged. If a session genuinely needs project/local settings in the child, set `provider.settingSources` explicitly in bridge config (it still wins verbatim) — knowing it reopens the repo-controlled settings surface. Non-connectors behavior is unchanged. New export: `settingSourcesForQuery`.

### 3.0.0

- **Multi-account subscription routing (optional).** A companion extension may publish an account router on `globalThis` under the versioned symbol `kendex.pi.claude-account-router.v1` to supply a subscription profile (opaque id, label, optional `CLAUDE_CONFIG_DIR`) for each fresh Claude request. The child environment, `cc-session-io` session files, resume IDs, connector inventory/cache scope, and usage probes are all scoped to the selected profile together. Classified pre-output failures (auth, billing, rate-limit, overloaded, server, network) rotate to the next profile — capped at 16 attempts per request — while protocol setup frames are buffered (`RetryEventBuffer`) so a retried attempt never leaks a duplicate `start` frame or replays committed output. Once visible text/thinking, a Pi tool call, or a child-executed connector dispatch has reached Pi, the request is never replayed on another account; post-output failures are still recorded for the next request's routing. Managed child processes drop inherited Anthropic API/provider-override env (`ANTHROPIC_API_KEY`, `ANTHROPIC_BASE_URL`, `CLAUDE_CODE_USE_*`, …) so the selected profile remains the billing identity. Without a router the bridge behaves exactly as before. The reciprocal `kendex.pi.claude-bridge.account-host.v1` service exposes a local `/usage` probe for account-management commands.
- **BREAKING: provider ids renamed `claude-bridge/*` → `pi-claude/*`, with NO compatibility alias.** The provider registers only as `pi-claude`; commands are `/pi-claude` and `/pi-claude:connectors`. Saved sessions recorded under the old `claude-bridge` provider id will not resolve their provider; their assistant thinking signatures are also no longer recognized as bridge-authored on rebuild. This is accepted — reselect the model via `/model` and continue. Effort-override keys use bare model ids, `pi-claude/<id>`, or `*` (old `claude-bridge/<id>` keys are ignored).
- **BREAKING: bridge-side Extra Usage switch removed.** The `allowExtraUsage` setting, `/claude-bridge:extra` command, and the automatic `/extra-usage` helper are gone. Extra Usage is owned by the claude.ai account settings: if enabled there, the child Claude Code uses it natively — the bridge neither enables nor blocks it. Extra-usage/overage error copy still classifies as a rate limit (rotation trigger under a router). `isExtraUsageRequiredMessage` is no longer exported.
- **BREAKING: persisted session entry shape changed.** The `claude-bridge-session` custom entry now stores only the opaque `accountProfileId` for managed sessions — never the account's `CLAUDE_CONFIG_DIR` path, which is account-identifying and traveled with shared session archives. The config dir is re-derived through the router on restore (router absent → default profile rule). No back-compat reader for the previous shape.
- **Non-success terminal results now surface.** Claude Code results with subtypes such as `error_max_turns` and `error_during_execution` previously ended the turn silently as an empty success; they now push an explicit error event. Session continuity is preserved: the session record is still written. Deferred (mid-query) user messages are dropped on these failed turns — the error has already ended the Pi stream, so replaying them would run continuation queries whose output could never reach Pi while their tool side effects still executed.
- **BREAKING: connector-cache on-disk format bumped to version 2.** The payload's `scope` field now stores the full sha256 hex of the scope key instead of the raw `CLAUDE_CONFIG_DIR` path (account-identifying; the filename was already hashed for the same reason). External readers of `<pi dir>/connector-cache/*.json` (kendex#892) fail open on the version bump: version-1 files are rejected wholesale and rewritten on the next inventory fetch.
- The account-host `probeProfile` service now enforces an internal 10s deadline: a stalled probe child is killed and the promise settles (previously a caller that omitted `signal` could hang forever and leak the child process).
- The session-verify warning toast no longer includes the `CLAUDE_CONFIG_DIR` value (it asks to be pasted into a public issue and config-dir paths are account-identifying; the local diagnostic dump still records it) and now points at the kendex issue tracker instead of the upstream fork's.
- Account rotation announces a model switch once per distinct model per request instead of re-toasting an identical notice on every retry attempt.
- A rejected rate limit followed by a successful fallback-model recovery now completes exactly like a success (one `[rate-limit]` notification, no trailing error, session persisted) — previously possible double-notification/dropped-session paths were removed with the failure-state rework.
- New exports: `streamClaudeAgentSdk`, `__testSetSdkQueryFactory`, and the account-router surface (`CLAUDE_ACCOUNT_ROUTER_SYMBOL`, `CLAUDE_BRIDGE_ACCOUNT_HOST_SYMBOL`, `RetryEventBuffer`, `classifyClaudeFailure`, `subscriberProfileEnv`, `accountSessionScope`, `claudeDirForProfile`, `commitsVisibleOutput`, rate-limit info helpers, and the `ClaudeAccountRouterV1`/`ClaudeBridgeAccountHostV1` types).
- Rebuild imports now recover real sibling tool results when a steer split one parallel tool batch across later turns (`recoverLaterToolResults`), instead of pairing the original batch with false "[no tool result recorded]" placeholders; recovered `tool_result` blocks are inserted before any text blocks per Anthropic message convention.
- Aborting a turn with in-flight tool calls no longer raises a `tool_result_delivery_mismatch` integrity error (diag dump + toast); the expected interruption is logged and the session still rebuilds.
- Extension display name is now "Pi Claude".

### 2.1.0

- Delivering multiple queued Pi follow-ups in one call (steer-queue drain, `followUpMode="all"`) no longer forces a Claude session rebuild: the REUSE path now recognizes an unbounded trailing run of user messages, combines them into one prompt, and resumes the existing session — no session-file rewrite and no prompt-cache flush (kendex#963).
- Mid-query queued follow-ups are no longer silently dropped: when Pi injects several user messages during an active query, the entire trailing run is captured for replay after the query instead of only the last message, and the session cursor only advances over messages actually captured. Anything skipped now emits a `deferred_user_replay_skipped` diagnostic instead of vanishing (kendex#967).
- New exports: `planIncrementalPromptBatch(messages, cursor)` (REUSE-path prompt-batch planner) and `planDeferredUserReplay(messages)` (mid-query trailing-user-run capture plan).
- `cc-session-io` dependency floor raised to 0.3.2 (content-block `addUserMessage` with empty-content guard; `importMessages` keeps non-tool_result blocks alongside tool results).

### 2.0.1

- Claude Code's in-process meta-tools (`ToolSearch`, `ListMcpResources`, `ReadMcpResource`, `ScheduleWakeup`) are now classified as child-executed (`isChildExecutedTool`), matched by exact name. They no longer appear as Pi tool calls, no longer end the Pi turn, and no longer produce a `pendingResults` entry that the reaper later drops — the "dropped 1 tool result(s) whose handler never matched (ToolSearch)" warnings, the phantom failed tool calls, and the spurious pi-turn boundaries they caused are gone (kendex#980).
- These built-ins are also excluded from the connector-call audit trail: `claude-bridge-connector-call` entries (and host audit sinks) now record claude.ai connector calls only, as the trail was always documented to. Connector calls under `mcp__claude_ai_*` audit exactly as before.
- New exports: `isConnectorTool(name)` (narrow claude.ai connector-namespace test) and `isChildInternalTool(name)` (exact-match child built-in test). `isChildExecutedTool(name)` is now the union of the two; consumers that used it as a connector test should switch to `isConnectorTool`.
