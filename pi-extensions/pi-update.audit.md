# Pi package update audit: 1.6.0 to 1.7.0

Marker `1.6.0` → `1.7.0`. Run-start extension head: `80b01ea5f203d7f8b328987654350870007697a4`. The range holds two Pi releases: 1.6.1 (2026-11-25) and 1.7.0 (2026-11-27). Every released entry above the previous marker and at or below the target was classified; Unreleased blocks were not.

## Verdict

Verdict: `roll`.

- Target release: `1.7.0`, npm `@earendil-works/pi-coding-agent@1.7.0` integrity `sha512-opRelA1oqV/o+cByICMYU87oiHuICeCkghHMqsZsDwDz9F6qo8HFhoH4J/wZkr6tBeFor7ryOSwEmpZsusYrbA==`, upstream source commit `fb0fe823539f6d04850f6e34748c01f01f212e1f`.
- Entries examined: every entry of Pi 1.6.1 and 1.7.0 across all eleven target changelogs, 189 literal bullets including 6 coding-agent New Features summaries. The 19 Breaking Changes entries are listed below. Blocking entries: none. Required parity fixes: 7 entries, five in pi-codex-minimal-tools' openai-codex shim and two in pi-qol's rate-limit auto-resume, none landed in this audit.
- Tested extension commit: `80b01ea5f203d7f8b328987654350870007697a4`.
- Evidence: `tmp/pi-update/run.dPnWL3`, with the exact-commit proof in `merged.Be7Apq` and `merged-qol.2z16m6`. Pi 1.7.0 resolved from pi-codex-minimal-tools' extension entry and suite directory before the checks and the suite (`merged.Be7Apq/logs/version-proof.log`), and from pi-qol's extension entry and tests directory before its check and suite (`merged-qol.2z16m6/logs/version-proof.log`). Each check shows one of the gaps § Filings names. The SDK-contract rows (ai 40, 50) pass on Pi's own provider at 1.7.0 and fail through the shim, and Pi's rows fail on Pi 1.6.0 (`work.iVE8vh`). The codex-request-parity rows (ai 45) pass at Pi 1.6.0 and fail at 1.7.0 on the effort baseline. The pi-qol rate-limit rows (ai 25) pass at Pi 1.6.0 (`work.qol-1.6.0.BA0QpI`) and fail at 1.7.0, and their control passes at both. Suites at Pi 1.7.0: pi-codex-minimal-tools 199 of 210, each failure accounted for in § Checks as one of the Required parity fixes or a host cause shared with Pi 1.6.0; pi-qol 332 of 332 (`merged-qol.2z16m6/logs/suite.log`).

npm publishes no `gitHead` for 1.7.0, so the npm package is bound to the upstream tag by content: the captured tarball's SHA-512 matches the registry integrity, and all 264 source-map `sourcesContent` entries equal the files at `v1.7.0` (`npm-source-mapping.json`). The same comparison against `v1.6.0` reports 57 mismatches and 2 missing files (`npm-source-mapping-control-v1.6.0.json`), so the binding rejects another tag.

Every Breaking Changes entry in range, from every source, was checked against the current `pi-hooks/pi-contract.json`. A one-word member (`pi.on`, `ctx.signal`, `ctx.ui.notify`) matches only in its qualified form, every other name bare or qualified. `scripts/breaking-contract-check.mjs` holds the rule; a planted entry naming `agent_settled` and `ctx.signal` was caught (`breaking-contract-check-control.json`). The inventory and every comparison are in `breaking-contract-check.json`. No entry names an event or call of the contract, so pi-hooks needs no change for this range.

## Filings

- KEN-6068, pi-codex-minimal-tools (ai 40, 45, 50; coding-agent 153, 154): the openai-codex shim in `src/provider-shim.ts` and `src/providers/openai-responses-shared.ts` copies Pi's provider, and Pi 1.6.1 changed the copied code. On gpt-6.2-sol the shim still sends `reasoning.effort: "medium"` with a `configuration_update` item where Pi sends the selected effort and an update only when the level changes; it replays `function_call` items without the `status: "completed"` Pi now sends, so a Codex WebSocket that expired and resent the history loses GPT-6.2's reasoning as `prefix_mismatch`; and `parseSSE` rescans and rewrites its whole buffer on every chunk where Pi's `SseDecoder` reads in linear time. `src/background-image-generation.ts::parseSseEvents` rescans the same way. `tests/codex-request-parity.test.ts` and `tests/provider-shim-parity.test.ts` already fail at Pi 1.7.0 on the effort rows.
- KEN-6069, pi-qol (ai 25; coding-agent 127): `extensions/qol/rate-limit-auto-resume.ts` keeps the reset time of any HTTP 429 that `after_provider_response` reports as the run's hint, and schedules its resume message whenever the run stops on `error` or `aborted`. Pi 1.6.1 sends that event for each OpenAI, Azure OpenAI and Anthropic error response before the provider decides whether to retry. With provider retries enabled, a 429 on those providers that the user cancels during the backoff, or whose retry ends in an unrelated HTTP 400, now sends the resume message. Google error responses reach the listener with no headers, so pi-qol records no reset time for them and schedules nothing.

## Sources and counts

The provider source references below refer to the tested extension commit. [Tested source tree](https://github.com/vanillagreencom/kendex/tree/80b01ea5f203d7f8b328987654350870007697a4/pi-extensions)

The run enumerated every changelog in the current upstream main snapshot and at the target tag: `agent`, `ai`, `chord`, `codemode`, `coding-agent`, `durable`, `env`, `mcp`, `schema`, `telemetry` and `tui`. Both snapshots hold the same 189 in-range bullets with the same text. `client`, `protocol` and `server`, present in the last marker, are absent from both trees, as the last record found from `v1.2.0` on; the marker no longer lists them. `codemode`, `schema` and `telemetry` carry no entry in range. The release website <https://pi.dev/news/releases>, which redirects to <https://pi.dev/changelog>, lists 1.6.1 and 1.7.0 after 1.6.0, the same releases as npm and the changelogs.

The import triage at the tested commit found packages that import `@earendil-works/pi-agent-core`, `pi-ai`, `pi-coding-agent` and `pi-tui`, and none that imports `pi-chord`, `pi-codemode`, `pi-durable`, `pi-env`, `pi-mcp`, `pi-schema` or `pi-telemetry`. Entries from those sources are Non-impact. The provider registrations are openai-codex in pi-codex-minimal-tools and the Claude Agent SDK provider in pi-claude-bridge. The `before_provider_request` handlers are in pi-codex-minimal-tools (openai-codex only), pi-web-tools (openai, openai-codex and `openai-*` providers) and pi-qol (openrouter and vercel-ai-gateway); the `after_provider_response` listener is pi-qol's.

Raw evidence under `tmp/pi-update/run.dPnWL3`:

- `sources/tree-main.json`, `sources/tree-target.json`, `sources/changelogs-*.txt` and the changelogs under `sources/main` and `sources/v1.7.0`; `sources/releases.html` is the website cross-check.
- `npm-view.json`, `upstream-tag-sha.txt`, `npm/earendil-works-pi-coding-agent-1.7.0.tgz`, `npm-source-mapping.json` and `scripts/source-map-binding.mjs`; `src-v1.6.0` and `src-v1.7.0` hold the upstream source read for each classification, and `diffs/` the provider and renderer diffs between them.
- `import-triage.txt`: the packages each Pi package reaches.
- `entries-target.json` and `entries-main.json` hold each raw bullet and its source line; `classified-entries.json` holds every classification with its reason; `scripts/extract.mjs` and `scripts/classify.mjs` wrote them.

| Bucket | Literal bullets, including summaries | Bullets excluding New Features summaries |
|---|---:|---:|
| Required parity fix | 7 | 7 |
| Optional improvement | 3 | 2 |
| Non-impact | 179 | 174 |
| Total | 189 | 183 |

| Source | Entries | Required | Optional | Non-impact |
|---|---:|---:|---:|---:|
| `agent` | 1 | 0 | 0 | 1 |
| `ai` | 51 | 4 | 0 | 47 |
| `chord` | 39 | 0 | 0 | 39 |
| `coding-agent` | 72 | 3 | 3 | 66 |
| `durable` | 9 | 0 | 0 | 9 |
| `env` | 2 | 0 | 0 | 2 |
| `mcp` | 4 | 0 | 0 | 4 |
| `tui` | 11 | 0 | 0 | 11 |

## Classified entries

Entry numbers index `entries-target.json`: sources in alphabetical order, and within a source each release from newest to oldest, in changelog order. One entry adds a field to a tool result that a kendex listener reads, coding-agent 122 (`details.fullOutputError` on bash): the listeners and their classification are beside it under Optional improvements. One change widens an extension event, ai 25 and coding-agent 127 (`onResponse` and `after_provider_response` on error responses and retries): its listener and the gap are beside them under Required parity fixes. The `tool_result` listeners in pi-hooks, pi-nested-agents-md, pi-output-policy and pi-qol read no other field this range changed, and neither does pi-tool-renderer's `extensions/tool-renderer/tools.ts::registerWriteDiffEvents`, which reads `toolCallId`, `toolName`, `isError`, `details` and `input` of `write` results only. The provider override in range is covered by § Filings.

`pi update` reconciles only `git:` and `npm:` entries in Pi's settings, so entry 141 about it does not reach kendex's path packages. pi-tool-renderer draws read, bash, grep, find and ls through `pi.registerToolRenderer` and replaces no tool execution, so fixes to those tools reach its users; a change to how Pi draws them is a choice for the user, not an automatic mirror.

### Breaking Changes entries

| Entry | Release | Source | Entry | Names from the pi-hooks contract | Result |
|---:|---|---|---|---|---|
| 53 | 1.7.0 | `chord` | A named query's argument schema is JSON only: a `bytes()` leaf in `queries(Item, { name: args })` or in a private query's `[args, builder]` is refuse… | None. | Not blocking. No extension imports @earendil-works/pi-chord; the import triage finds no package in reach. |
| 54 | 1.7.0 | `chord` | Remote contracts have one shape for every caller: variants are removed. `remote(name, { version, params, hostAddress, admission?, state, methods, eve… | None. | Not blocking. No extension imports @earendil-works/pi-chord; the import triage finds no package in reach. |
| 55 | 1.7.0 | `chord` | `useVariant(ref, variant)` and `TuiScope.variant(ref, variant)` are replaced by `useLive(ref)` and `TuiScope.live(ref)`: the reference while it is li… | None. | Not blocking. No extension imports @earendil-works/pi-chord; the import triage finds no package in reach. |
| 56 | 1.7.0 | `chord` | A flag's label is a message: `remote(..., { flags: { export: messages.message("flagExport") } })` takes a `MessageData` (from the plugin's `defineMes… | None. | Not blocking. No extension imports @earendil-works/pi-chord; the import triage finds no package in reach. |
| 57 | 1.7.0 | `chord` | The link's `bound` entry carries `granted` (indexes into the version's sorted grantable members and flags) in place of `variant`; remote contracts' f… | None. | Not blocking. No extension imports @earendil-works/pi-chord; the import triage finds no package in reach. |
| 58 | 1.7.0 | `chord` | `SyncFileSystem` has `flushFile(path, context)` (fsync), as Pi Durable's `FileSystem` has it: an implementation of its own adds it. | None. | Not blocking. No extension imports @earendil-works/pi-chord; the import triage finds no package in reach. |
| 86 | 1.6.1 | `chord` | `RolloutHost` is a tagged union: `{ kind: "reloaded", host, report }`, `{ kind: "stopped", host }` or `{ kind: "failed", host, error }` (was `{ host,… | None. | Not blocking. No extension imports @earendil-works/pi-chord; the import triage finds no package in reach. |
| 87 | 1.6.1 | `chord` | `PluginSource` (`installPlugin`, the app kit's `plugins.install`) is tagged: `{ kind: "git", git, ref }` or `{ kind: "npm", npm, version }`. Migratio… | None. | Not blocking. No extension imports @earendil-works/pi-chord; the import triage finds no package in reach. |
| 88 | 1.6.1 | `chord` | `SeriesResult` (`ChordStore.commitSeries`) is tagged: `{ kind: "stored", stored }` or `{ kind: "refused", stored, refused }` (was `{ stored, refused?… | None. | Not blocking. No extension imports @earendil-works/pi-chord; the import triage finds no package in reach. |
| 89 | 1.6.1 | `chord` | Sync (experimental): writer epochs are removed. `uploadSession` no longer takes `epoch`, `putBatch` no longer passes one, and neither `PutBatchResult… | None. | Not blocking. No extension imports @earendil-works/pi-chord; the import triage finds no package in reach. |
| 95 | 1.7.0 | `coding-agent` | Removed telemetry reporting from pi for new installs and updates (`/api/report-install`), the `enableInstallTelemetry` setting (`SettingsManager.getE… | None. | Not blocking. Install telemetry removed; no extension reads `enableInstallTelemetry`, its accessors or `PI_TELEMETRY` (grep). |
| 119 | 1.6.1 | `coding-agent` | Replaced the `showCacheMissNotices` setting with one setting per transcript notice: `notices.cacheMisses`, `notices.cacheWarming`, `notices.compactio… | None. | Not blocking. No extension reads or writes `showCacheMissNotices` or its accessors (grep). |
| 164 | 1.6.1 | `durable` | Tool parks are tagged: `{ kind: "sleep", checkpoint?, until?, signals? }` and `{ kind: "wait", checkpoint?, on, policy }`, flat, in place of `{ sleep… | None. | Not blocking. No extension imports @earendil-works/pi-durable; the import triage finds no package in reach. |
| 165 | 1.6.1 | `durable` | `Wrap` is tagged: `{ kind: "tool", tool, wrap }` or `{ kind: "section", section, wrap }`. Migration: build wraps with `wrapTool()` and `wrapSection()… | None. | Not blocking. No extension imports @earendil-works/pi-durable; the import triage finds no package in reach. |
| 166 | 1.6.1 | `durable` | `onYield` hook results are tagged: `{ kind: "continue", continue }` or `{ kind: "tasks", tasks }`. Migration: add the `kind`. A task's `YieldDecision… | None. | Not blocking. No extension imports @earendil-works/pi-durable; the import triage finds no package in reach. |
| 167 | 1.6.1 | `durable` | `beforeCompact` hook results are tagged: `{ kind: "decline" }` or `{ kind: "summary", summary }`, in place of `{ decline: true }` and `{ summary }`. … | None. | Not blocking. No extension imports @earendil-works/pi-durable; the import triage finds no package in reach. |
| 168 | 1.6.1 | `durable` | `Conversation.submit(tx, draft)` and `ConversationHandle.submit(tx, draft)` are `admit(tx, draft)`; `submit(draft, context)` is unchanged. Migration:… | None. | Not blocking. No extension imports @earendil-works/pi-durable; the import triage finds no package in reach. |
| 169 | 1.6.1 | `durable` | `SignalState` is tagged: `{ kind: "value", value }` or `{ kind: "expired" }`, in place of `{ value }` and `{ expired: true }`. Migration: test `state… | None. | Not blocking. No extension imports @earendil-works/pi-durable; the import triage finds no package in reach. |
| 170 | 1.6.1 | `durable` | `CommitResult` (`Storage.commit()`) is tagged: `{ kind: "stored", stored }` or `{ kind: "refused", stored, refused }`. Migration: a custom Storage re… | None. | Not blocking. No extension imports @earendil-works/pi-durable; the import triage finds no package in reach. |

### Required parity fixes

| Entry | Release | Source and section | Entry | Classification and reason |
|---:|---|---|---|---|
| 25 | 1.6.1 | `ai` Changed | Changed `onResponse` to also fire for HTTP error responses (4xx/5xx) and for each retried attempt in the `openai-completions`, `openai-responses`, `a… | KEN-6069, pi-qol: after_provider_response now fires for each HTTP error response and retried attempt on OpenAI, Azure OpenAI and Anthropic, before the provider decides whether to retry; Google's error responses reach it with no headers (google-shared.ts::retryGoogleRequest), so extractResetAtFromHeaders finds no reset time and scheduleFromHint schedules nothing for them. extensions/qol/rate-limit-auto-resume.ts::noteProviderResponse keeps any 429's reset time as latestHint for the run, and noteAgentEnd schedules the resume from latestHint whenever the run stops on error or aborted. With rateLimitAutoResume.enabled and retry.provider.maxRetries above 0, a 429 that the user cancels during the backoff, or whose retry ends in an unrelated error, now schedules the resume message; on Pi 1.6.0 these providers passed no error response to the listener, so nothing was scheduled (§ Checks). The shim and Pi's openai-codex provider already passed error responses to the listener (code read), so on openai-codex the path predates 1.6.1. |
| 40 | 1.6.1 | `ai` Fixed | Fixed GPT-6.2 dropping earlier reasoning as `prefix_mismatch` after the OpenAI Codex WebSocket connection expired, because replayed tool calls lacked… | KEN-6068, pi-codex-minimal-tools: src/provider-shim.ts and src/providers/openai-responses-shared.ts copy Pi's openai-codex provider. Pi now replays function_call and custom_tool_call items with status "completed", so a Codex WebSocket that expired after 5 idle minutes and resent the history keeps GPT-6.2's reasoning; src/providers/openai-responses-shared.ts::convertResponsesMessages replays them without status. |
| 45 | 1.6.1 | `ai` Fixed | Fixed `openai-codex` starting GPT-6 requests at `medium` regardless of the selected thinking level. Requests now start at the selected effort and sen… | KEN-6068, pi-codex-minimal-tools: src/provider-shim.ts and src/providers/openai-responses-shared.ts copy Pi's openai-codex provider. Pi now sends the selected effort as the request's reasoning.effort and a configuration_update only when the level changes (prepareResponsesPrompt with effortBaseline "initial"); src/provider-shim.ts::buildRequestBody still sends CONFIGURATION_UPDATE_REQUEST_EFFORT "medium" with an update item, which upstream #12361 says can reason less than the selected level. |
| 50 | 1.6.1 | `ai` Fixed | Fixed Anthropic, OpenAI Codex, Mistral, and pi-messages SSE streams rescanning an incomplete event on every chunk, which made large events take time … | KEN-6068, pi-codex-minimal-tools: src/provider-shim.ts and src/providers/openai-responses-shared.ts copy Pi's openai-codex provider. Pi's Codex SSE reader now uses the shared SseDecoder, linear in event size; src/provider-shim.ts::parseSSE still rescans and rewrites its whole buffer on every chunk, so a large event (a streamed image_generation result) costs time quadratic in its size. src/background-image-generation.ts::parseSseEvents has the same per-chunk rescan and never splits CRLF-framed events. |
| 127 | 1.6.1 | `coding-agent` Changed | Changed `after_provider_response` to also fire for HTTP error responses (4xx/5xx) and for each retried attempt on OpenAI, Azure OpenAI, Anthropic, an… | KEN-6069, pi-qol: after_provider_response now fires for each HTTP error response and retried attempt on OpenAI, Azure OpenAI and Anthropic, before the provider decides whether to retry; Google's error responses reach it with no headers (google-shared.ts::retryGoogleRequest), so extractResetAtFromHeaders finds no reset time and scheduleFromHint schedules nothing for them. extensions/qol/rate-limit-auto-resume.ts::noteProviderResponse keeps any 429's reset time as latestHint for the run, and noteAgentEnd schedules the resume from latestHint whenever the run stops on error or aborted. With rateLimitAutoResume.enabled and retry.provider.maxRetries above 0, a 429 that the user cancels during the backoff, or whose retry ends in an unrelated error, now schedules the resume message; on Pi 1.6.0 these providers passed no error response to the listener, so nothing was scheduled (§ Checks). The shim and Pi's openai-codex provider already passed error responses to the listener (code read), so on openai-codex the path predates 1.6.1. |
| 153 | 1.6.1 | `coding-agent` Fixed | Fixed `openai-codex` starting GPT-6 requests at `medium` regardless of the selected thinking level ([#12361](https://github.com/earendil-works/pi/iss… | KEN-6068, pi-codex-minimal-tools: src/provider-shim.ts and src/providers/openai-responses-shared.ts copy Pi's openai-codex provider. Pi now sends the selected effort as the request's reasoning.effort and a configuration_update only when the level changes (prepareResponsesPrompt with effortBaseline "initial"); src/provider-shim.ts::buildRequestBody still sends CONFIGURATION_UPDATE_REQUEST_EFFORT "medium" with an update item, which upstream #12361 says can reason less than the selected level. |
| 154 | 1.6.1 | `coding-agent` Fixed | Fixed GPT-6.2 dropping earlier reasoning as `prefix_mismatch` after the OpenAI Codex WebSocket connection expired ([#12367](https://github.com/earend… | KEN-6068, pi-codex-minimal-tools: src/provider-shim.ts and src/providers/openai-responses-shared.ts copy Pi's openai-codex provider. Pi now replays function_call and custom_tool_call items with status "completed", so a Codex WebSocket that expired after 5 idle minutes and resent the history keeps GPT-6.2's reasoning; src/providers/openai-responses-shared.ts::convertResponsesMessages replays them without status. |

### Optional improvements

| Entry | Release | Source and section | Entry | Classification and reason |
|---:|---|---|---|---|
| 118 | 1.6.1 | `coding-agent` New Features | **Dialog status kind for extensions**: `ctx.ui.select()`, `ctx.ui.confirm()`, and `ctx.ui.input()` accept `blockedKind`, so terminals with program st… | blockedKind on ctx.ui.select/confirm/input. pi-qol extensions/qol.ts permission gate asks with ctx.ui.select, which now reports kind question; blockedKind: "permission" would report it as a permission request. Deferred: the option starts at 1.6.1, above pi-qol's Pi peer floor (>=0.86.0), and adding it is a feature choice outside this audit. |
| 121 | 1.6.1 | `coding-agent` Added | Added a `blockedKind` option to `ctx.ui.select()`, `ctx.ui.confirm()` and `ctx.ui.input()` that sets the kind of blocked program status (OSC 7501) th… | blockedKind on ctx.ui.select/confirm/input. pi-qol extensions/qol.ts permission gate asks with ctx.ui.select, which now reports kind question; blockedKind: "permission" would report it as a permission request. Deferred: the option starts at 1.6.1, above pi-qol's Pi peer floor (>=0.86.0), and adding it is a feature choice outside this audit. |
| 122 | 1.6.1 | `coding-agent` Added | Added `full_output_error` to the bash tool's structured output and `fullOutputError` to its details, `BashResult` and `BashExecutionMessage`, giving … | bash details.fullOutputError. Listeners: pi-tool-renderer tools.ts::createBashRenderers draws the output tail, whose footer now names why the full output was not saved, and has never drawn Pi's Full output warning line; it could show fullOutputError in summary mode. pi-output-policy's tool_result handler caps details generically and passes the new string. pi-questions and pi-agents-tmux keep their own fullOutputError fields. Deferred: a drawing choice for the user (pi-update skill Notes), outside this audit. |

### Non-impact entries

Each line gives one reason and every entry it covers; `classified-entries.json` holds the raw bullet beside each.

- 1 (1): streamProxy() is pi-agent-core's proxy transport; pi-qol, the one importer, calls no streamProxy (grep).
- 2, 14–15, 37, 113, 155 (6): Amazon Bedrock provider; no extension registers or overrides bedrock-converse-stream (grep).
- 3–8, 17–19, 93, 97, 100, 115 (13): Image models, pi-image and openrouter-images for codemode; no extension calls generateImages or images APIs of pi-ai, and the shim's own image_generation tool goes through the Codex Responses stream. calculateCost callers (pi-claude-bridge assistant-stream.ts, the shim) price text models, whose cost.imageOutput is unset, so pricing is unchanged.
- 9–12, 31–32, 46, 101–103, 126, 160 (12): Model catalog and default-model changes for providers no extension registers or overrides.
- 13, 16, 23, 48, 94, 104, 114, 123, 144 (9): GitHub Copilot provider; no extension registers or overrides github-copilot, and pi-web-tools' native web_search rewrite gates on openai, openai-codex and openai-* providers only (src/provider-selection.ts::isOpenAiNativeModel).
- 20, 24, 26–29, 41, 120, 129, 151–152 (11): Google Generative AI and Vertex provider; no extension registers or overrides them. pi-web-tools' Gemini search uses its own HTTP client, not pi-ai's google API.
- 21–22, 38, 116, 124–125, 158 (7): Decision models and classifier results for codemode models.classify(); no extension calls classify.
- 30 (1): retryAssistantCall() released its abort listener after each backoff. pi-qol extensions/qol/pi-ai-compat.ts::retryAssistantCallCompat (compaction summaries) and pi-skills-manager extensions/skills-manager/pi-ai-compat.ts call Pi's own retryAssistantCall when the host exports it, so the fix reaches them.
- 33–36, 44, 52, 148 (7): Pi's agent-level retry classifier (utils/retry.ts) gained patterns. It reads assistant error text, so it reaches shim and pi-claude-bridge errors unchanged; the shim keeps its HTTP <status>: prefix. Pi's openai-codex in-provider isRetryableError is unchanged between v1.6.0 and v1.7.0 (diff), so the shim's in-provider classifier has nothing to follow.
- 39, 159 (2): createProvider fetchModels catalog merge; no extension passes fetchModels (grep).
- 42, 156 (2): Cloudflare Workers AI request shape; no extension registers or overrides it.
- 43, 157 (2): anthropic-messages tool schema $schema handling; pi-claude-bridge sends tools through the Claude Agent SDK, not pi-ai's anthropic-messages API.
- 47 (1): openai-completions rawStopReason; no extension reads rawStopReason (grep).
- 49, 150 (2): Claude thinking-off catalog for Copilot and gateways; pi-claude-bridge serves its own models through the Claude Agent SDK.
- 51, 149 (2): isContextOverflow() matching; no extension calls it (grep), and Pi's compaction reads it for every provider.
- 53–91 (39): No extension imports @earendil-works/pi-chord; the import triage finds no package in reach.
- 92, 96, 98–99, 179 (5): OSC 7577 program resume and --agent-dir. Pi takes OSC7577_TOKEN out of process.env in main() before extensions load (tui program-resume.ts::takeProgramResumeToken), so processes extensions spawn do not inherit it. --agent-dir is applied by setting PI_CODING_AGENT_DIR to an absolute path (cli/agent-dir-arg.ts), which every package-config.ts reader and getAgentDir() caller already follows.
- 95 (1): Breaking: install telemetry and enableInstallTelemetry removed; no extension reads the setting, its SettingsManager accessors or PI_TELEMETRY (grep).
- 105 (1): /llama download selection; no extension extends /llama.
- 106, 110, 181 (3): Pi's own key hints now name configured keybindings; extension hints are outside these components.
- 107, 134 (2): Windows console shutdown; session_shutdown listeners now run there too, which is their contract.
- 108 (1): createAgentSessionServices diagnostics for an invalid models.json; no extension creates session services (pi-claude-bridge connector-audit.ts only names it in a comment).
- 109, 180 (2): Alt+Enter follow-up applies the autocomplete suggestion in CustomEditor.handleInput; pi-qol's QolStatusEditor (extensions/qol/editor.ts) extends CustomEditor and passes keys to CustomEditor.prototype.handleInput, so the fix reaches it.
- 111 (1): !! output out of Pi's context estimate; pi-qol context-usage.ts::qcuMessageTokens already counts excludeFromContext bashExecution messages as 0, so Pi now agrees with it.
- 112, 182–183 (3): Kitty image IDs and scrollback; pi-tool-renderer images.ts and the shim draw images with pi-tui's Image, so the fix reaches them.
- 117, 119 (2): Breaking: showCacheMissNotices replaced by notices.*; no extension reads or writes the setting or its SettingsManager accessors (grep).
- 128, 143 (2): First-time setup and pre-interactive dialogs; no extension runs before interactive mode.
- 130, 146 (2): Pi's session and RPC line readers; pi-session-manager reads sessions through Pi's SessionManager.
- 131 (1): ctx.ui.pasteToEditor/setEditorText repaint outside input handling; pi-skills-manager, pi-session-manager, pi-qol, pi-prompt-stash (extensions/prompt-stash.ts, setEditorText) and pi-agents-tmux (extensions/subagent/browser.ts, pasteToEditor) call them after awaits, so the fix reaches them.
- 132, 139 (2): bash tool output handling; no extension reimplements Pi's bash tool, and pi-tool-renderer draws the result Pi returns.
- 133, 184 (2): Editor history dedupe; no extension calls addToHistory (grep).
- 135–136 (2): Pi test and models.json schema documentation.
- 137 (1): Mermaid width note in Pi's renderer.
- 138 (1): Wayland clipboard MIME type in Pi's copy.
- 140 (1): /login stored key status; no extension calls getProviderAuthStatus (grep).
- 141 (1): pi update from WSL; pi update does not reconcile kendex's path packages.
- 142, 187 (2): Tabby right-click paste in Pi's input.
- 145 (1): Windows Git Bash discovery for Pi's bash tool.
- 147 (1): ! output expansion after reload.
- 161, 186 (2): Markdown $ parsing in pi-tui; extensions render through pi-tui Markdown, so the fix reaches them.
- 162, 188 (2): hyperlink() skips URLs over 8,192 characters; pi-tool-renderer text.ts calls pi-tui's hyperlink for file paths, so the bound reaches it.
- 163 (1): Pi's built-in MCP client; pi-web-tools' exa-mcp uses its own fetch client and the mcp source is not imported.
- 164–172 (9): No extension imports @earendil-works/pi-durable; the import triage finds no package in reach.
- 173–174 (2): No extension imports @earendil-works/pi-env; the import triage finds no package in reach.
- 175–178 (4): No extension imports @earendil-works/pi-mcp; the import triage finds no package in reach.
- 185 (1): pi-tui crash-log write.
- 189 (1): StdinBuffer bracketed paste scan; no extension uses StdinBuffer (grep).

## Checks

### Exact-commit checks

No fix landed, so the tested extension commit is the run-start head, which is the default branch's tip at the run (`origin/main`, identical `pi-extensions` tree). The proof used `git archive 80b01ea5f203d7f8b328987654350870007697a4 pi-extensions | tar -x -C <fresh extraction>` (`merged.Be7Apq`, and `merged-qol.2z16m6` for pi-qol). `scripts/merged-proof.sh` is the sequence: install, version proof, checks, then the suite with the check moved out. `scripts/qol-merged-proof.sh` runs the same sequence for pi-qol, its suite with `PI_QOL_PEER_VERSION` set to the Pi version as its DEVELOPMENT.md states.

The SDK-contract and rate-limit checks are run evidence, not committed tests: `checks/pi-codex-minimal-tools/pi-update-sdk-contract.test.ts` and `checks/pi-qol/pi-update-rate-limit-resume.test.mts` under the run directory, kept with the KEN-6065 evidence attachment. KEN-6068 and KEN-6069 ship the committed tests for their gaps.

In pi-codex-minimal-tools the install named `@earendil-works/pi-ai`, `pi-coding-agent` and `pi-tui` at 1.7.0, plus the package's DEVELOPMENT.md extras `typebox` and `undici@^7.29.1`, and `tsx` for its `tsx --test` suite, with `--no-save --include=dev --include=peer --include=optional --no-package-lock --ignore-scripts --no-audit --no-fund`. In pi-qol it named `@earendil-works/pi-agent-core`, `pi-ai`, `pi-coding-agent` and `pi-tui` at the run's Pi version, and `tsx`, with the same flags. No `package.json` changed.

| Check | Behaviour exercised | Result at the tested commit | Control |
|---|---|---|---|
| `checks/pi-codex-minimal-tools/pi-update-sdk-contract.test.ts` (ai 40, coding-agent 154) | Real `createAgentSession` on openai-codex gpt-6.2-sol over SSE, fetch stubbed: a `bash` tool call, then its follow-up request, once on Pi's provider and once through the shim. | Pi's row passes: the replayed `function_call` carries `status: "completed"`. The shim's row fails: the item has no `status` (`evidence/observed-replayed-call-*.json`). | Pi's provider. On Pi 1.6.0 Pi's row fails the same way. |
| The same file (ai 50) | One 2 MB `response.output_text.delta` event read in 256 KB and in 1 KB chunks through the same session. | Pi's row passes, 34 ms coarse against 29 ms fine. The shim's row fails, 38 ms against 2,603 ms (`evidence/observed-sse-timing-*.json`). | Pi's provider. On Pi 1.6.0 Pi's row fails, 59 ms against 2,272 ms. |
| `pi-codex-minimal-tools/tests/codex-request-parity.test.ts`, the package's own parity check (ai 45, coding-agent 153) | Two real session turns, low then high thinking, through Pi's provider and through the shim, over SSE and over WebSocket; the request bodies and headers must be equal apart from session ids. | Both rows fail on the effort: Pi's first request sends `reasoning.effort: "low"` and no update item, the shim's `"medium"` with a `configuration_update`. | Both rows pass on Pi 1.6.0, so the gap is the Pi 1.6.1 change. |
| `checks/pi-qol/pi-update-rate-limit-resume.test.mts` (ai 25, coding-agent 127) | Real `createAgentSession` on openai (`openai-responses`), fetch stubbed, pi-qol loaded with `rateLimitAutoResume.enabled`, `bufferSeconds` 0, `retry.enabled` false and `retry.provider.maxRetries` 1. An HTTP 429 with `retry-after: 2`, then `session.abort()` 300 ms later, inside the backoff. | Fails: the run stops `aborted`, and pi-qol then sends its resume message as a new request (`evidence/observed-qol-429-cancel.json`). | Passes on Pi 1.6.0: one request, no resume. |
| The same file (ai 25, coding-agent 127) | An HTTP 429 with `retry-after: 1`, then an HTTP 400 `Unsupported parameter` on the retry. | Fails: the run stops `error` on the 400 after two requests, and pi-qol sends its resume as a third (`evidence/observed-qol-429-400.json`). | Passes on Pi 1.6.0: two requests, no resume. |
| The same file, control | A terminal HTTP 429 whose message reads `Please try again in 1s.`, with no provider retry. | Passes: pi-qol sends its resume, as it should for a run that ends on a rate limit (`evidence/observed-qol-terminal-429.json`). | Passes on Pi 1.6.0 too, so the check sees a resume when pi-qol sends one. |

| Suite, unchanged entry point | Result at Pi 1.7.0 | At Pi 1.6.0 |
|---|---|---|
| pi-qol `bun test ./tests` | 332 of 332 pass across 38 files (`merged-qol.2z16m6/logs/suite.log`). | Not run. |
| pi-codex-minimal-tools `tsx --test 'tests/**/*.test.ts'` | 199 of 210 pass (`merged.Be7Apq/logs/suite.log`). Four failures follow Pi: the two `codex-request-parity` rows and the two `provider-shim-parity` rows that build thinking levels as `configuration_update` items, all on the effort baseline of ai 45. Seven are host-caused: the stalled loopback SSE and WebSocket deadline rows (`provider-body-lifetime`, `provider-websocket-deadline`, `parent cancellation terminates a stalled WebSocket upgrade`), which end on a test deadline or `WebSocket error` in this sandbox. | 203 of 210 pass (`work.iVE8vh`); the same seven host-caused rows fail. |

### Work-copy checks

The pi-codex-minimal-tools checks and suite ran first in `work.VGLjPq`, an `rsync` copy of the worktree's `pi-extensions` with the same install, with the same results and the same eleven failing rows. `work.iVE8vh` is their Pi 1.6.0 control, installed the same way at 1.6.0. The pi-qol rate-limit check ran first in `work.qol-1.7.0.gVOJdj`, an `rsync` copy with the same install, with the same results; its Pi 1.6.0 control is `work.qol-1.6.0.BA0QpI`, installed the same way at 1.6.0 (`scripts/qol-proof.sh`). The pi-qol suite ran only in `merged-qol.2z16m6`.

### Coverage limits

No interactive terminal, image-protocol terminal, live provider or every-package runtime suite was run. Only pi-codex-minimal-tools and pi-qol had Required entries, and no entry was blocking, so the audit ran no other package's suite at 1.7.0. Their classifications rest on the source reads named beside each entry. pi-qol's suite stubs the Pi peers through `tests/preload.ts` except its runtime-copy peer check, so its pass shows the package loads at 1.7.0, not the `after_provider_response` change, which the rate-limit check exercises. The SSE timing row measures one large text event; the image_generation stream the reason names is the same reader on a larger event. The WebSocket expiry that ai 40 describes was not driven: the check shows the replayed item over SSE, where the shim builds the same input items. The rate-limit check drives `openai-responses` alone; in Pi 1.7.0's source `azure-openai-responses`, `openai-completions` and `anthropic-messages` pass error responses to the listener through the same `retryProviderRequest` hook. `google-shared.ts::retryGoogleRequest` passes them with no headers, because the Google SDK's error carries none, so pi-qol reads no reset time from a Google 429 and the gap does not reach Google.

## Prior-range evidence

The [previous Pi 1.6.0 record](https://github.com/vanillagreencom/kendex/blob/80b01ea5f203d7f8b328987654350870007697a4/pi-extensions/pi-update.audit.md) owns its checks. Its tested extension commit was `27d49aa5daf025b12d0498304a80bb190fbfb9fa` and its evidence directory `tmp/pi-update/run.ZlBrHI`. Its filings KEN-5589, KEN-5590 and KEN-5591 concern the shim. The request parity rows pass on the Pi 1.6.0 control, so the shim matched Pi 1.6.0's requests at the start of this range.

## Record scope

This record clears Pi 1.7.0 when it and the marker land together. A Pi peer floor may rise to `>=1.7.0` only after that. The audit changes no package code, peer range or package version, and performs no refresh, apply or publication. KEN-6068 and KEN-6069 carry the Required parity fixes; each ships its own tests and a `### Unreleased` changelog entry under the pi-update skill's repair rule.
