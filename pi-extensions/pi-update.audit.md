# Pi package update audit: 1.8.0 to 1.10.0

Marker `1.8.0` → `1.10.0`. Run-start extension head: `80ea8f25e9e2f06058207cf1843a0a83e555d931`. The range excludes Unreleased entries.

## Verdict

Verdict: `roll`.

- Target release: `1.10.0`, npm `@earendil-works/pi-coding-agent@1.10.0` integrity `sha512-9300XHCA+1ZeRH8QeDhA2JVKhDhRAtyUZ5/goIzDMy0dfmNH+K4/wtLZczrSy10KyULW3c2a6E8XLmHqr6rArg==`, upstream source commit `23b38e60d3506a7fefc2b31db65e680f4d7a8350`.
- Entries examined: 129 entries from Pi 1.9.0 (2026-12-09), 1.9.1 (2026-12-10) and 1.10.0 (2026-12-11) across all 11 upstream changelogs. Counts: 2 Required parity fix entries, 3 Optional improvements and 124 Non-impact entries. The prompt checks found no extension change was needed. The table lists all 15 Breaking Changes entries.
- Tested extension commit: `80ea8f25e9e2f06058207cf1843a0a83e555d931`.
- Evidence: `tmp/pi-update/run.bsRLJ6` holds the target receipt, changelogs and inventory. Its `merged.XoLQj5` holds the exact-commit codemode and Astra fixtures. The no-carrier control result is in `tmp/run-notes-KEN-6554-1797228031000211560-6796.md`. The pi-hooks, pi-agents-tmux and pi-codex-minimal-tools entries and test directories resolved Pi 1.10.0 (`tmp/waiter.yJFv5K/wait.log` and `tmp/pi-update/run.bsRLJ6/lane-mail-entry-version.json`).
- Model-switch evidence: `tmp/pi-update/run.D1rB8l` holds `audit-model-switch.ts`, `stale-model-control.ts` and the exact-commit copy `merged.pimDxV`. The pi-agents-tmux, pi-caveman and pi-qol entries and test directories resolved Pi 1.10.0 (`tmp/waiter.L1Fh5X/wait.log`). Both model-switch and stale-control results are in `tmp/waiter.C4Ui55/wait.log`; the run notes are `tmp/run-notes-KEN-6554-1797230017272313042-23035.md`. See Proof for the suite results.

### Breaking Changes

Only `1.10.0/coding-agent/04` names a contract in [`pi-hooks/pi-contract.json`](pi-hooks/pi-contract.json). Pi no longer tells `tool_call` handlers up front which tools a codemode script might reach. The carrier does not register tools from its handler. The real-session `pi-110-codemode.test.ts` check shows it still allows or refuses the Bash call that the script actually makes. No blocking entry remains open.

| Entry | Change | pi-hooks contract names |
|---|---|---|
| `1.9.0/chord/01` | Plugins are repository folders | None |
| `1.9.0/chord/02` | Plugin install requires facet kinds and compares install inputs | None |
| `1.9.0/chord/03` | Plugin builds copy root-relative dependencies and check each importing package's declarations | None |
| `1.9.0/chord/04` | Restricted names exclude `~` | None |
| `1.9.0/chord/05` | Link protocol version 5 carries rebind state | None |
| `1.9.0/chord/06` | Ended references retain their last state for synchronous reads | None |
| `1.9.0/chord/07` | Store types use brands | None |
| `1.9.0/chord/08` | Worker script identity includes the plugin directory | None |
| `1.9.0/chord/09` | Worker stale-lock cleanup removed | None |
| `1.9.0/chord/10` | Process locking refuses AIX and SunOS | None |
| `1.9.0/env/01` | `Transport.close` returns void or a void promise | None |
| `1.9.1/chord/01` | Web base bundles use ESM and report unresolved dynamic imports | None |
| `1.10.0/chord/01` | Plugin builds refuse unlisted host package subpaths | None |
| `1.10.0/coding-agent/04` | Codemode no longer advertises child tool reach before execution | `tool_call`, cleared by `pi-110-codemode.test.ts` |
| `1.10.0/env/01` | New pi-env enrollments and deployments use platform directories | None |

## Sources and classifications

The upstream main inventory and [target tree](https://github.com/earendil-works/pi/tree/v1.10.0/packages) list the same changelogs. The release blocks match after trimming trailing whitespace. [Pi releases](https://pi.dev/news/releases) confirms all three releases. No source key disappeared. `releases` is the cross-check, not an entry source.

npm omitted `gitHead`. The installed package passed `npm audit signatures`. Its lock and signed SLSA subject match the captured integrity, and the attested source commit matches the upstream tag (`target.json`, `npm-provenance.json`, `provenance-proof.json`, `signatures/package-lock.json`).

Each ID is `<version>/<source>/<bullet number>`. Numbers follow changelog order within each release, including New Features summaries. A range applies the same reason to every ID.

| Source key | 1.9.0 | 1.9.1 | 1.10.0 |
|---|---:|---:|---:|
| `agent` | 0 | 0 | 0 |
| `ai` | 4 | 0 | 3 |
| `chord` | 26 | 2 | 2 |
| `codemode` | 6 | 0 | 2 |
| `coding-agent` | 19 | 8 | 15 |
| `durable` | 9 | 3 | 1 |
| `env` | 9 | 2 | 6 |
| `mcp` | 5 | 2 | 0 |
| `schema` | 0 | 0 | 0 |
| `telemetry` | 0 | 0 | 0 |
| `tui` | 1 | 2 | 2 |

### Required parity fixes

- `1.9.1/coding-agent/02`, `1.10.0/coding-agent/11`: Pi adds the model section and refreshes it before `before_agent_start` after a model switch. The listeners in `pi-agents-tmux/extensions/subagent/index.ts::before_agent_start` and `pi-caveman/extensions/caveman.ts::before_agent_start` append to and return the whole `event.systemPrompt`. `pi-qol/extensions/qol.ts::before_agent_start` records `systemPromptOptions`; `/context` calls `pi-qol/extensions/qol/context-usage.ts::buildQolContextUsageDetails`, which reads `ctx.getSystemPrompt()`. The background-tasks and task-panel listeners do not use the model section. The model-switch proof covers the three consumers; no extension code change is needed.

### Optional improvements

- `1.9.0/ai/01`, `1.9.0/coding-agent/03`, `1.9.0/coding-agent/07`: Model labels and ranks could inform `pi-agents-tmux/extensions/subagent/settings.ts::resolveAgentModelAttempt` when listing models from the registry. Keep explicit native selectors and the existing model policy; using the new rank to resolve ambiguous child requests would change that policy. `pi-qol/extensions/qol/session-rename.ts::cheapestAvailableAutoRenameModel` selects on cost, not presentation rank. The Codex provider shim uses Pi's catalog unchanged. `pi-claude-bridge/src/native-provider.ts` supplies a separate catalog and does not rank equivalent model variants. Pi's own picker shows the labels without an extension change.

### Non-impact

#### ai

- `1.9.0/ai/02`: Pi owns the Google AI Ultra OAuth provider; no extension supplies or wraps it.
- `1.9.0/ai/03`: Provider sign-in owns its success text; neither Codex nor the Claude SDK bridge writes Pi's OAuth completion message.
- `1.9.0/ai/04`: No Bedrock override consumes the `fetch` option. The Codex shim and Claude SDK bridge use other transports. The Codex, QOL and web-tools `before_provider_request` listeners handle payloads, and QOL's `after_provider_response` listener handles status, not this option.
- `1.10.0/ai/01`: Pi's native Anthropic path owns `claudeCodeToolNames` and keeps the previous default. The Claude bridge registers its SDK provider instead; the Codex shim does not handle Anthropic. The same provider-event listeners do not set Anthropic stream options.
- `1.10.0/ai/02`: `pi-codex-minimal-tools/src/provider-shim.ts::codexReasoning` and `buildRequestBody` use Pi's model compatibility flags and effort map rather than a list of IDs. The Astra proof compares requests from the shim and Pi's native provider. The Claude bridge does not override OpenAI models.
- `1.10.0/ai/03`: No extension registers Qwen Token Plan or maps its reasoning toggle. Provider-event listeners do not rewrite that option.

#### coding-agent

- `1.9.0/coding-agent/01`, `04`: Google AI Ultra sign-in stays in Pi.
- `1.9.0/coding-agent/02`, `06`, `08`–`10`, `12`: Pi owns codemode descriptions, discovery, prompt sections and tool name resolution. Extensions neither run the code-mode discovery API nor parse its declarations. The carrier's `tool_call` listener receives the actual child event, not the name as spelled in the script.
- `1.9.0/coding-agent/05`: Only QOL reads `pi.getAllTools()` in extension runtime. `pi-qol/extensions/qol/context-usage.ts::qcuToolDetails` inventories declarations sent to the model, not return schemas. The field does not change `tool_result`. The five listeners in pi-hooks, pi-nested-agents-md, pi-output-policy, pi-qol and pi-tool-renderer read the same event fields.
- `1.9.0/coding-agent/11`, `14`: Pi owns llama.cpp model loading, labels and ordering. The child resolver and QOL renamer do not read llama.cpp presets or reconstruct its catalog.
- `1.9.0/coding-agent/13`, `18`, `19`: No extension validates MCP direct declaration property names, owns an MCP server process or handles its OAuth callback.
- `1.9.0/coding-agent/15`: The exported configuration type now reflects behavior Pi already had. Codex reuses Pi's catalog; the Claude bridge registers SDK chat models and uses neither added field.
- `1.9.0/coding-agent/16`: Pi owns parsing and warning for `keybindings.json`; extension key handlers do not parse that file.
- `1.9.0/coding-agent/17`, `1.9.1/coding-agent/06`: `pi update` reconciles `git:` and `npm:` entries, not kendex path packages. Neither the extra copy fix nor the global Bun launcher fix changes a kendex install.
- `1.9.1/coding-agent/01`, `03`, `1.10.0/coding-agent/08`: No extension owns Radius membership, its default model or its intro.
- `1.9.1/coding-agent/04`: Native export accounting does not change the separate child dashboard or extension session readers.
- `1.9.1/coding-agent/05`, `1.10.0/coding-agent/03`, `09`–`10`: Pi owns transcript rendering and text measurement. Extension renderers keep their layouts and inherit the TUI helper fixes.
- `1.9.1/coding-agent/07`–`08`: No extension mirrors native MCP transport shutdown or wrapper reaping.
- `1.10.0/coding-agent/01`, `05`: The Astra catalog and thinking-level rules reach the Codex shim through Pi's model metadata. The real-session Astra check covers this path.
- `1.10.0/coding-agent/02`, `12`: No extension handles llama.cpp reasoning-template discovery or serializes its request options.
- `1.10.0/coding-agent/04`, `06`–`07`: No `tool_call` listener registers a child tool late. pi-hooks dispatches guards; background tasks handle Bash background requests; QOL observes questions and Bash; pi-tool-renderer records calls. The Codex and Claude provider registrations do not consume codemode reach or pending namespaces. The carrier's real-session proof clears the only breaking contract match.
- `1.10.0/coding-agent/13`: Pi owns its cache-miss explanation. QOL displays counters, and the Codex shim decides transport continuation without using the provider's returned model ID as a switch notice.
- `1.10.0/coding-agent/14`: Pi now deduplicates aliases in startup context and extension discovery. The nested instructions extension canonicalizes the input directory and skips the startup ancestry. It still owns the separate walk below that ancestry. No extension recreates Pi's native edit queue.
- `1.10.0/coding-agent/15`: The Qwen Token Plan request change has the same reach as `1.10.0/ai/03`.

#### tui

- `1.9.0/tui/01`: No shipped extension imports `fuzzyFilter`; no extension depends on its new penalty callback.
- `1.9.1/tui/01`–`02`, `1.10.0/tui/01`–`02`: No extension copies Pi's Unicode width cache, Markdown streaming cache, wrapping fast path or transcript row cache. TUI consumers use the existing render and measurement contracts.

#### Sources without direct imports

- `1.9.0/chord/01`–`26`, `1.9.1/chord/01`–`02`, `1.10.0/chord/01`–`02`: No extension uses Chord storage, references, worker locks, plugin builds or web page assets.
- `1.9.0/codemode/01`–`06`, `1.10.0/codemode/01`–`02`: No extension imports the codemode sandbox, declarations or tool catalog. Pi owns member lookup and pending namespace execution; its actual tool events are covered above.
- `1.9.0/durable/01`–`09`, `1.9.1/durable/01`–`03`, `1.10.0/durable/01`: No extension imports Durable or uses its documents, tool catalogs, filesystem, prompt entries or task names. QOL's retry and the provider hooks use coding-agent events instead.
- `1.9.0/env/01`–`09`, `1.9.1/env/01`–`02`, `1.10.0/env/01`–`06`: No extension uses the pi-env SSH transport, enrollment, file search or kept terminal APIs. Background tasks and Agents Tmux use their own process launch paths.
- `1.9.0/mcp/01`–`05`, `1.9.1/mcp/01`–`02`: No extension imports the native MCP transport or schema helpers. QOL lists tools through `pi.getAllTools()`; it does not parse the MCP result schema, server summary or transport.

## Proof

- The carrier's codemode fixture runs a real `createAgentSession` with Pi's built-in codemode extension and a scripted provider. The allowed call prints the fixture text. The refused call receives the registered hook's refusal. Removing the carrier from the same refusal check gives a successful tool result and fails that assertion.
- The Astra fixture compares real Pi sessions through the native and shim providers with stubbed HTTP and WebSocket transports. It checks valid initial reasoning, tool placement, a later effort change and continuation after the output cap shrinks.
- The model-switch fixture uses real Pi sessions with a local scripted provider. Before and after the switch, the provider receives one model section naming its target, alongside the project-agent and Caveman appends. `before_agent_start` options and `ctx.getSystemPrompt()` agree with the target. At idle, QOL's `/context` reports the new model and counts the longer prompt when only the model section changes. The control restores the first model in the options before the real listeners run. Both appends still reach the provider, but the second prompt names the first model, so the provider assertion fails.
- On the archived commit with Pi 1.10.0, `bun test --no-install ./tests` in pi-hooks passed 254 tests, including both codemode cases (`tmp/waiter.OVlNGm/wait.log`). In pi-codex-minimal-tools, `npm test` passed 221 tests and the Astra fixture passed 3 (`tmp/waiter.iuA4gA/wait.log`).
- On both model-switch copies with Pi 1.10.0 peers, Agents Tmux passed 547 tests (`tmp/waiter.wAiKgo/wait.log`), Caveman passed 55 (`tmp/waiter.qfNGUb/wait.log`) and QOL passed 337 (`tmp/waiter.J06fPP/wait.log`).
- The first archive run put suite fixtures below the real lane and omitted two rendered hook files. The passing run supplied those files from the same commit and let each suite create its own isolated temporary project.
