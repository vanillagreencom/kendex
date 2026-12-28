# pi-claude-bridge development

For maintainers and embedding hosts. What the bridge does for a Pi user is [README.md](README.md). The mechanics live as doc comments on the modules named below, and this file holds the invariants that span them and the contracts a host relies on.

## Invariants

- Each native provider keeps its latest catalog in memory. A fresh registration starts from the bundled catalog. A network refresh uses the registration's workspace and live Pi Anthropic catalog. Session shutdown cancels its probe. Failed and offline refreshes keep the active catalog. See `tests/unit-native-provider.mjs`.
- Claude Code chooses its safety fallback. Unknown model requests pass through with one notice per session. Pi restores saved selections before it calls the bridge. If a saved model is absent from Pi's list, Pi uses its initial model and shows a fallback message. The notice flag belongs to the query lane and is released with it. `tests/unit-models.mjs` checks fallback delegation. `tests/unit-account-rotation-stream.mjs` checks that the selected model reaches the SDK query options.
- Request-owned state lives in a lane, never in a module-level binding.
  - Concurrent provider calls use the supplied Pi session ID as the lane key for ordinary requests. The active query context, Pi stream, pushed-context stack, watchdog, billing identity and Claude session record resolve through that lane. The calling provider supplies the model catalog for turns and retries.
  - For each request marked `cacheRetention: "none"`, `src/index.ts::streamClaudeAgentSdk` creates a separate lane and releases it on completion or startup failure. A marked request can carry the live Pi session ID without taking ownership of its lane.
  - A fresh request clears its lane's billing identity before credential validation, so a logged-out request cannot leave the previous email visible.
  - A billing probe also carries an attempt token, so an older probe cannot overwrite a newer result in the same lane.
  - A callback registered on a host-owned emitter (an `AbortSignal` listener) runs in the caller's context and must re-enter its lane explicitly.
  - Presence is judged against `undefined`: an empty string is a named lane.
  - The lane carrier and the per-session registries sit on `globalThis` under versioned symbols, because a parent and a child can load separate copies of the module.
  - `tests/unit-session-lanes.mjs`, `tests/unit-foreign-conversation.mjs`, `tests/unit-billing-identity.mjs`.
- `session_shutdown` removes only the query, Claude-session and billing-identity lanes recorded for that `SessionManager` at its `session_start`, since an in-memory session forks by mutating the same manager's id.
  - The billing-identity publisher remains process-global for surviving siblings and reload handoff.
- A tool-use turn ends at the stream's `message_stop`, because `message_delta` is what carries the real output-token count and the SDK invokes MCP handlers before it arrives. The early signals only arm the grace timer in `src/assistant-stream.ts::scheduleToolUseTurnEnd`, which force-finalizes a turn whose terminal events never come.
- A tool result whose id was never registered in the active turn is refused, never queued against another call; the remaining handlers get an internal-error result so the turn cannot report success.
  - A queued result whose handler has not fired by the next child message boundary is parked, still consumable, because the SDK staggers handler invocation.
  - A query torn down with results outstanding writes diagnostics, marks the session for rebuild, and re-imports delivered results from Pi history next turn.
  - `src/query-state.ts`, `tests/unit-tool-drain.mjs`, `tests/unit-queue.mjs`.
- Pi hands the provider a normalized transcript, not a `Context` with `systemPrompt` and `tools` fields. Both live in `system` entries of `context.messages` from Pi 0.86 on, so `src/index.ts::resolveMcpTools` reads `getCurrentTools(context.messages)` and the query's prompt append reads `getCurrentSystemPrompt(context.messages)`. A system entry amends the set in place, so the manifest is the replayed result rather than the opening declaration. `tests/unit-transcript-contract.mjs`, `tests/unit-connector-manifest.mjs`.
- Every pi-ai export the bridge needs above its floor is read off the host namespace, never named-imported. `bundle/index.js` externalizes pi-ai, so a named import of an export an older host lacks fails module linking and takes the whole extension down before anything can report a version problem. `src/native-provider.ts::supportsNativeProvider` is the one host-capability judge, and `applyProviderRegistration` refuses to register with `NATIVE_PROVIDER_UNSUPPORTED_MESSAGE` on a miss. `tests/unit-bundle-host-floor.mjs` links the shipped artifact against a stub pi-ai below the floor.
- The child runs under `permissionMode: "bypassPermissions"`, so its tool authority comes only from the tools the host declared, which reach it on the bridged `custom-tools` server.
  - Without connectors, every query carries `src/connectors.ts::CLAUDE_BRIDGE_TOOL_ISOLATION` (`tools: []`, the whole built-in denylist, the bridged allowlist) whether or not that server is present.
  - Pi's transcript replays a host's empty tool list and a declaration the bridge failed to read to the same empty set, so an empty set grants none of Claude Code's file, shell or web tools.
  - A user turn that resolves no Pi tools writes one `bridged_tools_absent` integrity entry per process and shows no notice.
  - A connectors session keeps its own restriction, held at runtime by `connectorBuiltinAllowlistHook`.
  - `tests/unit-query-options.mjs`, `tests/unit-transcript-contract.mjs`.
- A rebuild decides on the count of Claude records `priorMessages` converts to, before `deleteSession` or `createSession` runs. Pi carries history the Claude transcript cannot hold, so non-empty priors can convert to nothing; that is a clean start, not a rebuild, and it writes no session file and stores no record. `src/session-persistence.ts::syncSharedSession`, `tests/unit-sync-shared-session.mjs`.
- A pending user message is live input, never imported history: a rebuild imports what precedes the trailing user run and sends that run as the prompt, as REUSE does (`src/session-persistence.ts::syncSharedSession`).
  - A history restart keeps that rule: its live prompt is the request the dying query was answering and the steers it captured, because a summary can have replaced them, then the user run the restart callback ends in, then `HISTORY_REPLACED_PROMPT`.
  - A captured steer that run already holds is sent once.
  - The request, steers and notice are not Pi's messages, so the replacement's cursor counts Pi's messages only (`src/index.ts::historyRestartCall`).
  - A provider call that arrives while an aborted query tears down waits for that teardown, then takes the fresh-query path (`QueryContext.abortedQueryTeardown`).
  - `tests/unit-compact-restart.mjs`, `tests/unit-abort-successor.mjs`.
- An unpaired `tool_use` in a rebuilt session is paired with an explicit `is_error` result saying the output was lost, never a bare placeholder a model reads as output. `src/tool-pairing-audit.ts`.
- The primary bridge module registers one native provider per Pi extension registration. Its credential checks let Pi hide the models while no account is connected.
  - Pi's registration is upsert-by-id and replaces the stored object, so `PRIMARY_INSTANCE_KEY` and `ACTIVE_STREAM_SIMPLE_KEY` in `src/index.ts` keep a reloaded child module from swapping in its own `streamSimple` closure.
  - A host below the peer floor gets `NATIVE_PROVIDER_UNSUPPORTED_MESSAGE` once instead of a wrong registration.
  - Both native entry points route through the Claude Code subprocess; there is no raw API path, which is what keeps billing on the subscription.
- The stream-idle watchdog monitors silence while the bridge waits for the next output (`src/stream-idle-watchdog.ts::shouldMonitor`).
  - It first arms at each SDK child launch, including queued-message replay, after any Calendar inventory read. It re-arms when Pi delivers tool results.
  - After output starts, long gaps are legitimate: a child-executed connector call blocks the SDK message flow while the Pi turn stays open, and extended thinking can be delta-sparse.
  - A child that dies mid-message throws from the generator and is surfaced that way.
  - Cancellation and the idle deadline stop the current child and release the request without waiting for its iterator to settle.
  - `tests/unit-replay-cancellation.mjs` checks replay cancellation and the silent-child deadline.
- Nothing is written to disk without `CLAUDE_BRIDGE_DEBUG=1`, and no log line carries a tool payload or user-authored message content.
  - A tool result's debug line gives its block count, types and size (`src/debug.ts::describeBlocks`, which returns a function).
  - A user prompt's debug line gives its character count and, when it carries images, its block count (`src/debug.ts::describePrompt`).
  - A `debug()` argument that builds a string, array or JSON over a collection is a function, so that work runs only with debugging on.
  - `src/debug.ts`, `tests/unit-debug-discipline.mjs`.

## Child-executed tools

Pi's tools reach the child over the in-process MCP server, so a `tool_use` coming back is the child asking Pi to run something. claude.ai connectors run the other way: they are the child's own MCP servers, reachable only inside that process. So a `tool_use` under the connector namespace is never mirrored into the Pi stream: no `toolCall` block, no turn boundary, no expected-result entry (`src/connectors.ts::isChildExecutedTool`, applied at the emission sites in `src/assistant-stream.ts`). Mirroring one made Pi write a synthetic `Tool <name> not found` error beside an answer built from the real payload, and a rebuild projected that false result into the child's conversation of record.

The same rule covers Claude Code's in-process meta-tools (`ToolSearch`, `ScheduleWakeup`), matched by exact name in `src/connectors.ts::isChildInternalTool`, never by prefix. The MCP-resource built-ins stay mirrored: a resource read is a real account-surface access and consuming hosts audit it through the Pi mirror. The classifier is a namespace plus an exact-name set on purpose; "any name Pi cannot resolve" would also swallow a genuine tool-name mismatch, which must stay a loud dispatcher error. A non-bridge `mcp__<server>__<tool>` name and a bare name with no bridge manifest entry are refused at dispatch without widening the classifier; seeing a foreign MCP call commits account routing, a rejected naming slip does not.

Consequences:

- A connector tool must reach the model under one name. `src/convert.ts::mapPiToolNameToSdk` passes connector names through unchanged and `src/index.ts::resolveMcpTools` never re-offers a connector-namespace tool under the bridge prefix; Pi history recorded before that rule can still carry aliased names.
- The child's result is observed, never re-delivered (`src/assistant-stream.ts::noteChildExecutedToolResults`, fed from the SDK's `user` message). The debug line records name, error flag and byte size only.
- A connector call draws no tool card. Pi's assistant content is text, thinking or a `toolCall` its loop dispatches, so a delegated call has no honest representation; that is an upstream ask.

### The audit trail

Each child-executed connector call (never a child-internal built-in) appends a session `CustomEntry` of type `claude-bridge-connector-call` (`src/connector-audit.ts`).

- A `CustomEntry` does not enter LLM context and `convertPiMessages` reads messages, not entries, so it can neither be dispatched nor projected into the child.
- Never use `CustomMessageEntry` for this: that sibling type enters context, which is the bug again.
- The record is `{ name, toolUseId, outcome, byteSize?, childSessionId?, reason? }`, and `outcome` includes `unobserved` for a call whose result never came back, written at teardown with its cause; recording is keyed on the `tool_use` id so either path reaching a call first writes the one record.
- The audit map is query-scoped and is not cleared by `resetToolTracking`, which runs at every child message boundary.
- Pi's `createBranchedSession` copies entries into a fork, which is harmless here, unlike the `claude-bridge-session` marker beside it, which carries a `piSessionId` guard for that reason.

A host with no Pi session (`extensionApi` undefined) gets no entry and cannot tell. `setConnectorCallAuditSink` adds a process-global destination with the same shape and never replaces the entry; a sink that throws is caught and dropped, and a host running several conversations in one process routes by `childSessionId` itself.

## Connector enforcement

- Write denial is two-layered: the known write tools are passed as `disallowedTools` by exact id (the CLI's MCP permission matcher takes exact names or a whole-server glob, nothing in between), and a `PreToolUse` hook denies any connector tool classified as a write at call time.
  - Classification is fail-closed over the connector namespace: a tool is a write unless its name opens with a read verb matched as a word across naming styles, a leading server-name word skipped first; a name that opens with a read verb but also names a mutation is a write, and so is a name that does not parse.
  - `src/connectors.ts::isConnectorWriteTool`, `tests/unit-connector-writes.mjs`.
- Connectors-mode children without a calendar list carry `src/connectors.ts::connectorBuiltinAllowlistHook`: only `mcp__custom-tools__*`, `mcp__claude_ai_*` and `CONNECTOR_DISCOVERY_TOOLS` may execute, and a hook exception converts to a deny because the CLI treats a thrown hook as fail-open.
  - Connector sessions ingest untrusted third-party content, and a denylist of today's built-ins fails open on tomorrow's.
  - The account probe child gets `denyAllToolsHook`.
- With a calendar list, `calendarAllowlistMatcher` takes over `PreToolUse` for the child. It keeps `ToolSearch` and Pi tools available and checks the exact read names and fields recorded in Claude Code. It converts exceptions to denials and sets the SDK's `onFailure` option to block tool calls when a hook fails. Denials are tool errors that use the existing required-connector counts and refusal. [KEN-6710 tool record](https://linear.app/vanillagreen/issue/KEN-6710#comment-16d115ca)
  - Keep list-bearing entries in the shared v1 map as objects. Older bridge readers reject the unknown scope before starting a child. The bridge reads the list after inventory waits, and each child keeps the list captured at launch.
- `settingSourcesForQuery` owns the source selection independently of prompt appending. `extractAgentsAppend` skips the Pi agent-directory fallback whenever those sources include `user`, not only when connectors are on. Project context and Pi skills still append. `tests/unit-connector-settings.mjs` and `tests/unit-query-options.mjs` cover explicit sources and the unchanged unset defaults.
- A loaded settings `env` map can replace inherited environment values ([CLI precedence](https://code.claude.com/docs/en/env-vars#precedence)).
  - SDK `settings` maps to the higher-priority `--settings` layer ([SDK options](https://code.claude.com/docs/en/agent-sdk/typescript#options)).
  - `buildClaudeQueryOptions` pins the connectors-off value there and in the child environment, merging `fastMode` into the same object.
  - `strictMcpConfig` is mandatory with connectors off because source selection does not exclude user MCP configuration in `~/.claude.json`; the [CLI strict flag](https://code.claude.com/docs/en/cli-reference#cli-flags) admits only declared MCP servers.
  - `tests/unit-query-options.mjs` covers both boundaries, including an explicit strict-MCP opt-out.
  - Organization-managed settings remain above the command-line settings layer.
- `project` or `local` sources let a checkout's `.claude/settings.json` reintroduce through `env` and `apiKeyHelper` the provider-override environment `src/account-router.ts::subscriberProfileEnv` scrubs from managed children. Only the connector switch is pinned by the query builder.
- `enableConnectors` and `connectorWriteMode` resolve from user scope and the environment only (`src/config.ts::USER_SCOPE_ONLY_PROVIDER_KEYS`); project trust covers ordinary options and nothing that exposes live account data. `connectorWriteMode: "allow"` is per process, so an approved-write executor sets it in the child environment of a one-shot process.

## Config channels

`src/config.ts::loadConfig` layers, lowest first, `<piUserDir>/claude-bridge.json`, a trusted project's `.pi/claude-bridge.json`, then extension-manager config in `settings.json`; isolated mode keeps only the first. `legacyFileConfig` reads each file in both the nested shape (`provider.*`, `promptContext.*`) and the manager's flat keys, nested winning within one file. Provider values are normalized once over the merged result, so an invalid value in a higher layer still clears a valid one below.

`resolveExternalConfigValue` reports what those files alone resolve for one manifest key and which file supplied it, sharing `loadConfig`'s layering and normalization so the two cannot drift. `registerExternalConfigResolver` publishes it under the resolver contract stated in pi-extension-manager's DEVELOPMENT.md, § External config resolvers, before the `config.enabled === false` early return, because a bridge disabled by a file is the case the settings editor has to explain.

## Embedding hosts

- `CLAUDE_BRIDGE_ISOLATED=1` (`src/config.ts::isolatedFromEnv`) removes every cwd and home discovery: no context-file walk, no `<PI_CODING_AGENT_DIR>/settings.json` overlay, no project `.pi/` reads even when trusted, no project `APPEND_SYSTEM.md`, no `PATH` search for `claude`.
  - Settings come only from `<piUserDir>/claude-bridge.json`; logs still resolve under `PI_CODING_AGENT_DIR`.
  - `tests/unit-isolation.mjs`.
- `listAccountConnectors` and `resolveClaudeOAuth` are the programmatic form of `/pi-claude:connectors`, on the `./connector-inventory` entry point and re-exported from the package root for hosts whose vendored manifest has a closed exports map.
  - The result is discriminated: an account with no connectors is a successful empty list, and a failure is never an empty inventory.
  - `CLAUDE_SECURESTORAGE_CONFIG_DIR` selects the credential store when set. An empty override selects the default store. With the override unset, the bridge uses `CLAUDE_CONFIG_DIR` or defaults to `$HOME/.claude`.
  - On macOS the bridge checks the selected Keychain item first, then reads files as needed for the token or organization metadata. When `CLAUDE_CONFIG_DIR` is unset, legacy organization metadata can come from `$HOME/.claude.json`.
  - The entry point is a separate esbuild output, since `bundle/index.js` is tree-shaken against what `src/index.ts` calls; `tests/unit-connector-inventory-artifact.mjs` loads the built artifacts so a source change without a rebuild fails.
- `bundle/index.js` keeps `@earendil-works/pi-ai` and `@earendil-works/pi-coding-agent` external, so a root import resolves only from a tree that declares them. From anywhere else it fails with `ERR_MODULE_NOT_FOUND`, which reads exactly like a missing export; run the import from the consuming directory before reporting one.
- Startup preflight (`src/claude-executable.ts::preflightClaudeExecutable`) preserves `code`, `errno`, `syscall`, `path`, `cwd` and the detected executable file type on the error it hands the SDK.

## Account router contract

The bridge works alone. A companion may publish `kendex.pi.claude-account-router.v1` on `globalThis` (`src/account-router.ts`) to supply an opaque profile id, a label and an optional `CLAUDE_CONFIG_DIR` per fresh request; credentials stay with the Claude CLI. The selection applies to every account-scoped surface at once: the child environment (inherited API and provider-override variables scrubbed), `cc-session-io` paths resolved by the same rule as the child environment (profile dir, else the real `~/.claude`, never the parent's `CLAUDE_CONFIG_DIR`), resume ids, connector inventory scope, and `accountInfo()`.

A failed pre-output attempt is buffered in `RetryEventBuffer` so setup frames never leak into Pi, then retried under the next profile with a bounded attempt cap, after rebuilding the Claude session from Pi history.

- Text or thinking deltas, a Pi tool call, or a child-executed connector dispatch commit the request: a failure after that is surfaced, never replayed, and still reported to the router.
- The commit flag is stamped on the query context captured at buffer creation, never the live context, which can be a pushed subagent context at commit time.
- Pi session persistence stores only the opaque profile id and re-derives the directory through the router on restore.
- The reciprocal `kendex.pi.claude-bridge.account-host.v1` exposes a local `/usage` probe. Both symbols carry `version: 1`; an incompatible shape takes a new symbol.
- `tests/unit-account-rotation-stream.mjs`, `tests/unit-account-router.mjs`.

## Rate limits

`src/rate-limit.ts::normalizeRateLimitUtilization` reads a value in `(0, 1]` as a fraction and `(1, 100]` as a percent; exactly `1` is ambiguous and resolves to full, the fail-closed direction. `formatAllowedRateLimitWarning` emits a neutral toast from `ALLOWED_RATE_LIMIT_WARNING_UTILIZATION_THRESHOLD` up and never quotes a `% used` figure. Rate-limit errors are deduplicated before notification and emitted as `kendex:rate-limit` for `pi-qol`.

## Tests

```bash
npm run typecheck
npm run test:unit      # node --test over tests/unit-*.mjs, no credentials
npm run test:ci        # build, then the unit suite; what CI runs
npm test               # unit, then the integration suites
npm run test:usage     # A/B subscription-usage comparison against Claude Code direct
```

- The integration suites (`tests/int-*.sh`, `tests/int-*.mjs`) need the `pi` CLI, a logged-in Claude Code, and `CLAUDE_BRIDGE_TESTING_ALT_MODEL` and `CLAUDE_BRIDGE_TESTING_ALT_PROVIDER` from `.env.test`.
- `npm test` sources `.env.test` when present.
- `test:usage` spends real subscription usage.
- A test that spawns a child pins `HOME`, `PI_CODING_AGENT_DIR` and `CLAUDE_CONFIG_DIR` explicitly, because a spawned child inherits the process's start environment rather than a harness override.
