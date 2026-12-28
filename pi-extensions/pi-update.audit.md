# Pi package update audit from 1.10.0 to 1.12.0

Marker `1.10.0` → `1.12.0`. Run-start extension head `eb8799233f55a0fe50fd72068fa773b9f8029ee9`. The audit covers released versions above the old marker.

## Verdict

Verdict: `roll`.

- Target release: `1.12.0`, npm `@earendil-works/pi-coding-agent@1.12.0` integrity `sha512-DI7YaoRnLoudJD1Foj+eN1aqTuXowMkM8Biix+IAstlSNPOMSdcESqQO8/YGLenf/JZOBzt5Cgc4FZs+ZANtXQ==`, upstream source commit `145f6b3a1f9239e82e587ad60a17290227ae1b55`.
- Entries examined: 208 entries across 12 changelogs for Pi 1.11.0 (2026-12-21) and 1.12.0 (2026-12-25). The findings comprise 18 Required parity entries, 2 Optional improvements and 188 Non-impact entries. The checks found no shell carrier or extension change was needed. The table lists all 9 Breaking Changes entries.
- Tested extension commit: `eb8799233f55a0fe50fd72068fa773b9f8029ee9`.
- Evidence: `tmp/pi-update/run.bKNsNM` holds the source inventory, provenance, fixtures, failing controls and suite results. The exact-commit copy is `merged.BUWQ1c`. The installations resolved Pi 1.12.0 from each of the 11 tested extensions and its test directories. The tests used the default-branch extension tree `09d794bf55a4f8bbd7f4a208bae0b380c77589e4`.

### Breaking Changes

The nine entries carry no event or call from [the pi-hooks contract](pi-hooks/pi-contract.json). Agents Tmux, Skills Manager, Tool Renderer and Codex Minimal Tools use Spacer as a container child. Their code leaves the render array to Pi.

| Entry | Change | pi-hooks contract names |
|---|---|---|
| `1.11.0/chord/01` | A clean-history store uses schema 4 | None |
| `1.11.0/chord/02` | Chords validate contract schemas on their first read | None |
| `1.11.0/chord/03` | A member watch retries until its first value or the source ends | None |
| `1.11.0/durable/01` | A conversation abort returns withdrawn inputs | None |
| `1.11.0/env/01` | Remote terminal foreground state returns a tagged result | None |
| `1.11.0/tui/01` | Spacer.render returns a shared readonly array | None |
| `1.12.0/chord/01` | Worker helpers move to the workers package entry | None |
| `1.12.0/chord/02` | flushDir moves to the files package entry | None |
| `1.12.0/chord/03` | BuildMemo drops workerBase | None |

## Sources and classifications

The [tagged source tree](https://github.com/earendil-works/pi/tree/v1.12.0) and upstream main list the same 12 changelogs. Their numbered release bullets agree for both releases. The Roam hello example is a new source key and carries no release in range. The other prior keys are present. [Pi release notes](https://pi.dev/news/releases) confirm both dates and serve as a cross-check.

npm omitted `gitHead`. The installed package passed `npm audit signatures`. The verified SLSA subject matches the captured and locked tarball integrity, and the attested source commit matches the upstream tag. The evidence includes the exact verified bundle and a comparison script.

Each ID is `<version>/<source>/<bullet number>`. Numbers follow changelog order, including feature summaries. An ID range carries one reason for each of its entries.

| Source key | 1.11.0 | 1.12.0 |
|---|---:|---:|
| `agent` | 1 | 0 |
| `ai` | 24 | 3 |
| `apps/roam/examples/hello` | 0 | 0 |
| `chord` | 48 | 11 |
| `codemode` | 1 | 0 |
| `coding-agent` | 54 | 4 |
| `durable` | 15 | 5 |
| `env` | 18 | 5 |
| `mcp` | 3 | 0 |
| `schema` | 0 | 0 |
| `telemetry` | 0 | 0 |
| `tui` | 16 | 0 |

### Required parity

- `1.11.0/ai/16`, `1.11.0/coding-agent/02`, `1.11.0/coding-agent/12`. The Claude bridge mirrors Pi's native Anthropic model metadata through pi-claude-bridge/src/models.ts::buildModels and sends mapped effort through pi-claude-bridge/src/query-options.ts::buildClaudeQueryOptions. The real-session Claude fixture checks Opus and Sonnet 5.6 route to the SDK with max effort. Pi alone owns Gemini's native request path.
- `1.11.0/coding-agent/04`, `1.11.0/coding-agent/16`, `1.11.0/tui/02`, `1.11.0/tui/04`. pi-qol/extensions/qol/editor.ts::installAutocompleteHintStyling forwards completion items and results through QOL's editors. pi-qol/extensions/qol.ts::input reads explicit image paths. The real QOL editor keeps literal @ and removes the search trigger, and submission attaches the image.
- `1.11.0/coding-agent/28`, `1.11.0/coding-agent/29`. pi-nested-agents-md/extensions/nested-agents-md.ts::attachments resolves the successful read's path as written. pi-tool-renderer/extensions/tool-renderer/diff.ts::mutationPath limits whole-file snapshots to names older and newer Pi resolve alike. pi-hooks/extensions/vocab.ts::claudeToolInput passes the spelling through to hooks. The literal path fixture reaches native read, write and edit, plus the nested instructions listener. Pi may try alternate spellings after an absent exact path. The extension cannot recover the actual alternate text-read path from the result, and the fixture does not claim it can.
- `1.11.0/coding-agent/19`. pi-tool-renderer/extensions/tool-renderer/tools.ts::createReadRenderers and pi-tool-renderer/extensions/tool-renderer/images.ts::renderReadImages use the native result; the renderer, output-policy and nested-instructions fixture preserves the image and its named text in a real session.
- `1.11.0/coding-agent/06`, `1.11.0/coding-agent/07`, `1.11.0/coding-agent/31`, `1.11.0/tui/03`, `1.11.0/tui/05`. pi-tool-renderer/extensions/tool-renderer/messages.ts::renderRawUserMessageLines and the compact compaction and skill renderers carry the component's Markdown theme and its link settings. The real compact card preserves the resolved file link; the fixture does not test external terminal link launching.
- `1.11.0/tui/11`. pi-tool-renderer/extensions/tool-renderer/messages.ts::renderRawUserMessageLines uses the SDK's incremental Markdown layout. Target Markdown reuses highlighting across width changes. The real card reflows, even though the existing suite asserts the old highlighter call count.
- `1.11.0/coding-agent/37`. pi-codex-minimal-tools/src/provider-shim.ts::buildBaseCodexHeaders takes headers from Pi and gives caller headers precedence over model headers. The real Codex transport observes the models.json override over a fixture extension header in both SSE and WebSocket. The Claude bridge's pi-claude-bridge/src/native-provider.ts::buildNativeProvider invokes its SDK, which never sends Pi's raw provider headers.
- `1.12.0/coding-agent/04`. pi-tool-renderer/extensions/tool-renderer/tools.ts::createBashRenderers displays native Bash timeout text; text.ts::commandExit treats only the standalone ordinary exit status as such. A real timed-out pipe with a shell that had already exited shows both the timeout and the nonzero elapsed time. Background tasks and QOL's user Bash hook use their own process and timing paths.

### Optional improvements

- `1.11.0/ai/01`. Pi's mergeHeaders() could replace part of pi-codex-minimal-tools/src/provider-shim.ts::buildBaseCodexHeaders. Keep the Headers loop so explicit null and undefined remove headers, including caller overrides, without adding a separate conversion and while supporting the current peer range.
- `1.12.0/ai/01`. Pi's preferred-provider order could inform pi-agents-tmux/extensions/subagent/settings.ts::resolveRuntimeModelContext. Keep the existing native selector and provider order. pi-qol/extensions/qol/session-rename.ts::cheapestAvailableAutoRenameModel selects on price independently of presentation.

### Non-impact

- `1.11.0/agent/01`. Pi's agent loop resolves the missing-tool error. Extensions use the host's registered tools and do not install their own missingToolError.
- `1.11.0/ai/02`, `1.11.0/ai/05`, `1.11.0/ai/11`, `1.11.0/ai/17`, `1.12.0/ai/02`, `1.12.0/ai/03`. Pi's login owns redirect capture, default selections, device-code links and OAuth HTML; neither the Claude provider registration nor the Codex transport override handles Pi's login UI.
- `1.11.0/ai/03`, `1.11.0/ai/04`, `1.11.0/ai/12`, `1.11.0/ai/15`, `1.11.0/ai/20`, `1.11.0/ai/21`. Pi owns Radius catalog persistence, recommendation, credentials and gateway selection. Neither shipped provider registration overrides Radius.
- `1.11.0/ai/06`, `1.11.0/ai/07`. The bridge's catalog and the model-registry consumers use their existing catalog APIs. They do not load build timestamps or personalize the OpenRouter model list.
- `1.11.0/ai/08`, `1.11.0/ai/10`, `1.11.0/coding-agent/01`, `1.11.0/coding-agent/09`, `1.11.0/coding-agent/10`, `1.11.0/coding-agent/13`, `1.11.0/coding-agent/39`. Pi owns the configuration and routing for new classifier and image model types. The shipped provider registrations are chat adapters, and Codex's in-chat image-generation output is a separate stream operation.
- `1.11.0/ai/09`, `1.11.0/coding-agent/38`. The Claude bridge uses Pi's createProvider() to advertise its chat API. The Codex registration overrides the built-in API for its existing provider and does not supply an independent model catalog. Neither owns the llama.cpp or typed image and classifier registries.
- `1.11.0/ai/13`, `1.11.0/ai/14`, `1.11.0/ai/23`, `1.11.0/ai/24`, `1.11.0/coding-agent/22`, `1.11.0/coding-agent/41`, `1.11.0/coding-agent/42`. No extension registers the native Google/Vertex or Google AI Ultra endpoints or adds their thinking fields. Native model metadata flows to selectors through the existing registry.
- `1.11.0/ai/18`, `1.11.0/ai/19`, `1.11.0/coding-agent/45`. Strict-schema recovery and the Anthropic/Bedrock stop-reason retry belong to those native adapters. The Claude bridge routes through the Claude SDK and its own tool bridge, and Codex uses the Responses API. Live native Anthropic and Bedrock requests were not exercised.
- `1.11.0/ai/22`, `1.11.0/coding-agent/08`, `1.11.0/coding-agent/35`, `1.11.0/coding-agent/43`, `1.11.0/coding-agent/44`, `1.11.0/coding-agent/47`. Pi owns catalog reconciliation, auth lookups, token refresh and retiring a model runtime. Agents Tmux and QOL read Pi's registry through the existing calls. The Claude bridge's existence-only check and app-owned account discovery do not invoke Pi's OAuth refresh.
- `1.11.0/coding-agent/03`, `1.11.0/coding-agent/14`, `1.11.0/coding-agent/15`, `1.11.0/coding-agent/23`, `1.11.0/coding-agent/24`, `1.12.0/coding-agent/01`, `1.12.0/coding-agent/02`. Radius model choice and billing, MCP setup labels, and OAuth UI copy are Pi's. QOL reads existing generic model and response status fields. Neither shipped provider registration wraps Radius or Google AI Ultra.
- `1.11.0/coding-agent/05`, `1.11.0/coding-agent/26`, `1.11.0/coding-agent/30`, `1.11.0/coding-agent/32`, `1.11.0/coding-agent/33`, `1.11.0/coding-agent/34`, `1.11.0/coding-agent/40`, `1.11.0/coding-agent/49`, `1.11.0/coding-agent/50`, `1.11.0/coding-agent/51`, `1.11.0/coding-agent/52`, `1.11.0/coding-agent/54`. Pi owns transcript scheduling, native edit row rendering, theme updates, footer caching, Markdown transformer lexing, editor layout and undo, fullscreen copy, and scroll position. Custom chrome does not replicate those paths.
- `1.11.0/coding-agent/11`, `1.11.0/coding-agent/20`, `1.11.0/coding-agent/21`, `1.11.0/codemode/01`. Only native codemode declares directCallError, describes the sandbox, and reports an unavailable direct call. The carrier and tool renderer listen to actual dispatched tools; the batch extension does not resolve direct-only calls for the model.
- `1.11.0/coding-agent/17`, `1.11.0/coding-agent/27`. No extension owns Windows native PowerShell telemetry or shell lookup. The background manager has a separate process launcher. Windows was not exercised.
- `1.11.0/coding-agent/25`, `1.11.0/coding-agent/48`, `1.11.0/coding-agent/53`, `1.11.0/tui/07`, `1.11.0/tui/15`. Pi owns thinking selector captions, autocomplete selection on a stale token and native fuzzy model ordering. No extension replaces those algorithms.
- `1.11.0/coding-agent/36`, `1.12.0/coding-agent/03`. Pi owns the git-package update subprocess and semver parsing. pi update reconciles npm and git settings entries; kendex delivers path packages. Extensions neither manage Pi's SSH subprocess nor depend on its semver parser.
- `1.11.0/tui/01`. Agents Tmux, Skills Manager, Tool Renderer and Codex Minimal Tools add Spacer as a Container child. They do not read or mutate its render array directly, so the readonly signature changes no caller.
- `1.11.0/tui/06`, `1.11.0/tui/12`. Custom components don't poll a Box background function for independent updates. Tool Renderer's legacy background hook calls setBgFn() when its setting changes, and Pi invalidates native boxes on theme changes.
- `1.11.0/tui/08`, `1.11.0/tui/09`, `1.11.0/tui/10`, `1.11.0/tui/13`, `1.11.0/tui/14`, `1.11.0/tui/16`. Pi owns frame pacing, native editor wrapping and undo, container flattening, width caching, and native scroll anchoring. Extensions consume TUI classes and measurement functions without copying those mechanisms.
- `1.11.0/chord/01`–`48`, `1.12.0/chord/01`–`11`. No extension imports Chord or owns its stores, contracts, workers, event links, plugin builds or frontend.
- `1.11.0/durable/01`–`15`, `1.12.0/durable/01`–`05`. No extension imports Durable's documents, terminal delegation, tool/catalog/result or conversation APIs. The separate coding-agent file and Bash changes are classified on their own.
- `1.11.0/env/01`–`18`, `1.12.0/env/01`–`05`. No extension imports pi-env remote process, enrollment, staging, terminal or path APIs. The separate coding-agent Bash change is classified on its own.
- `1.11.0/mcp/01`–`03`. No extension imports Pi's MCP transport or login. The Claude bridge uses the Anthropic SDK and a separate MCP server library for its own children.
- `1.11.0/coding-agent/18`. Pi now loads a Unicode-space extension or resource filename as written. kendex extensions are shipped at their canonical manifest paths. Extension Manager does not use Pi’s removed internal path-normalization helper.
- `1.11.0/coding-agent/46`. Radius owns credentials and catalog caching. Neither shipped provider registration wraps its gateway or writes its catalog.

### Result and provider listeners

For the file, image and Bash changes, the `tool_result` handlers are `pi-hooks/extensions/hooks.ts`, `pi-nested-agents-md/extensions/nested-agents-md.ts`, `pi-output-policy/extensions/output-policy.ts`, `pi-qol/extensions/qol.ts`, and `pi-tool-renderer/extensions/tool-renderer/tools.ts`. The carrier copies text and tool arguments to its hook payload. Nested instructions append after native reads. Output Policy preserves tool blocks within its budgets. QOL handles task completion only. Tool Renderer renders the native result and records edit/write details where configured. The file fixture exercises literal and Unicode-space paths; it does not establish read fallback attachment for a differently spelled path.

The shipped provider registrations are `pi-claude-bridge/src/index.ts::applyProviderRegistration` and `pi-codex-minimal-tools/src/provider-shim.ts::registerOpenAICodexCustomProvider`. Pi assembles the legacy Codex registration's model headers before the shim sends them. The Claude bridge uses its SDK options with Pi's model metadata. The Codex, QOL and Web Tools `before_provider_request` handlers shape provider payloads. QOL's `after_provider_response` handler reads response status and headers. No listener consumes the new native Anthropic, Google or Radius login and stream fields.

## Proof

- `target-tools.ts` loads the real renderer, nested instructions and output policy in Pi with a scripted provider. Literal `@` and ideographic-space paths succeed for read, write and edit, and the read attaches the matching nested instructions. The old path control resolves the decoy spelling. The named image survives into the result, and the unnamed control fails. The expanded Bash result reports a 0.45 s pipe timeout and the shell's measured earlier exit. Replacing that time with zero fails. The compact user card reflows from 7 rows at width 78 to 9 rows at width 36 and retains the resolved file link. The stale-width and missing-link controls fail.
- `target-autocomplete.ts` installs the real QOL editor and autocomplete wrapper in a Pi session. The completion removes the search trigger, keeps a literal `@` in a directory name, and sends an explicitly scoped image path to the scripted model as image bytes. Removing trigger metadata leaves the search marker in the editor and fails.
- `target-claude.mjs` runs the real Claude bridge factory in Pi with the SDK stub. Both Claude 5.6 IDs reach the stub with max effort. Removing those two catalog entries fails model lookup.
- `target-codex-header.test.ts` runs the real Codex shim with stubbed SSE and WebSocket transports. Both carry the user header from `models.json` in preference to the fixture extension header. Omitting the user override fails both assertions.
- On the archived commit with target dependencies, the unchanged suites pass for pi-hooks (252), Agents Tmux (553), nested instructions (20), Output Policy (43), QOL (340), Claude bridge (740), Codex Minimal Tools (221), Skills Manager (101) and Web Tools (438). Hooks, Agents Tmux and QOL reruns used supporting files from the tested commit and a temporary project root outside the lane ancestry.
- The original Tool Renderer suite gives 199 passes and one failed old highlighting-count assertion. Pi's Markdown now keeps width-independent highlights. The real-session reflow check and its stale-width control measure the display behavior. With a visible-width assertion substituted in the evidence copy, all 200 tests pass.
- Background Tasks gives 100 passes, two skips and one failed control with Pi installed. The removed-`--no-install` control expects a dependency lookup to stall, but the installed SDK satisfies it. The two widget cases pass on the dependency-free archive. The control contacts the local fixture registry and reaches its deadline there.
- The Claude suite uses the SDK stub. Live provider authentication, billing, Windows shell behavior and terminal link launching were outside the exercised scenarios.
