# Pi package update audit from 1.10.0 to 1.12.0

Marker `1.10.0` → `1.12.0`. Run-start extension head `eb8799233f55a0fe50fd72068fa773b9f8029ee9`. The audit covers released versions above the old marker.

## Verdict

Verdict: `roll`.

- Target release: `1.12.0`, npm `@earendil-works/pi-coding-agent@1.12.0` integrity `sha512-DI7YaoRnLoudJD1Foj+eN1aqTuXowMkM8Biix+IAstlSNPOMSdcESqQO8/YGLenf/JZOBzt5Cgc4FZs+ZANtXQ==`, upstream source commit `145f6b3a1f9239e82e587ad60a17290227ae1b55`.
- Entries examined: 208 entries across 12 changelogs for Pi 1.11.0 (2026-12-21) and 1.12.0 (2026-12-25). The findings comprise 16 Required parity entries, 2 Optional improvements and 190 Non-impact entries. Codex Minimal Tools and Web Tools needed the leading-@ path fixes in [kendex#8364](https://github.com/vanillagreencom/kendex/pull/8364). The table lists all 9 Breaking Changes entries.
- Tested extension commit: `a6199d8a0888a9989c4f4a072eb96508502db118`.
- Evidence: `tmp/pi-update/run.bKNsNM` holds the captured upstream sources and provenance. `merged-a6199d8-evidence/` holds the final proof bundle for `git archive a6199d8a0888a9989c4f4a072eb96508502db118 pi-extensions` (tree `198e250455739995ab44ba384966f6c248af010f`), including fixtures, version checks, failing controls and suite logs. Pi 1.12.0 resolved from the entry files and test directories of all 11 tested packages. [Merge-group Skill Tests](https://github.com/vanillagreencom/kendex/actions/runs/52243186013) passed on the same commit.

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
- `1.11.0/coding-agent/04`, `1.11.0/coding-agent/16`, `1.11.0/tui/02`, `1.11.0/tui/04`. pi-qol/extensions/qol/editor.ts::installAutocompleteHintStyling forwards completion items and results through QOL's editors. pi-qol/extensions/qol.ts::input reads explicit image paths. The real QOL editor keeps a literal `@` and removes the search trigger. Submitting an explicitly scoped image path attaches its bytes. Codex `view_image` and `apply_patch` and Web Tools `web_fetch` and `web_research` now interpret the leading `@` that the editor delivers according to the loaded Pi version.
- `1.11.0/coding-agent/28`, `1.11.0/coding-agent/29`. pi-nested-agents-md/extensions/nested-agents-md.ts::attachments resolves the successful read's path as written. pi-tool-renderer/extensions/tool-renderer/diff.ts::mutationPath limits whole-file snapshots to names older and newer Pi resolve alike. pi-hooks/extensions/vocab.ts::claudeToolInput passes the spelling through to hooks. The native path fixture reaches read, write and edit, plus the nested instructions listener. Codex Minimal Tools `src/tools/view-image.ts::normalizeImagePath` and `src/patch/apply.ts::cleanPatchPath` and Web Tools `src/tools/web-fetch.ts` and `src/tools/web-research.ts` now use their package’s `src/pi-file-path.ts` for this convention. Research parses an exact or wildcard context glob once. On sampled Pi versions through 1.10.0, the native tools remove one leading `@`. Pi 1.11 and newer preserve it, as does an unreadable host version. The extensions use the public SDK `VERSION` and resolve their chosen spelling without retrying with the sibling spelling. Pi’s native read and edit may try alternate Unicode spellings after an absent exact path. The nested-instructions listener sees the original argument and cannot recover the alternate text-read path from the result.
- `1.11.0/coding-agent/19`. pi-tool-renderer/extensions/tool-renderer/tools.ts::createReadRenderers and pi-tool-renderer/extensions/tool-renderer/images.ts::renderReadImages use the native result; the renderer, output-policy and nested-instructions fixture preserves the image and its named text in a real session.
- `1.11.0/coding-agent/06`, `1.11.0/coding-agent/07`, `1.11.0/coding-agent/31`, `1.11.0/tui/03`, `1.11.0/tui/05`. pi-tool-renderer/extensions/tool-renderer/messages.ts::renderRawUserMessageLines and the compact compaction and skill renderers carry the component's Markdown theme and its link settings. The real compact card preserves the resolved file link; the fixture does not test external terminal link launching.
- `1.12.0/coding-agent/04`. pi-tool-renderer/extensions/tool-renderer/tools.ts::createBashRenderers displays native Bash timeout text; text.ts::commandExit treats only the standalone ordinary exit status as such. A real timed-out pipe with a shell that had already exited shows both the timeout and the nonzero elapsed time. Background tasks and QOL's user Bash hook use their own process and timing paths.

### Optional improvements

- `1.11.0/ai/01`. Pi's mergeHeaders() could replace part of pi-codex-minimal-tools/src/provider-shim.ts::buildBaseCodexHeaders. Keep the Headers loop so explicit null and undefined remove headers, including caller overrides, without adding a separate conversion and while supporting the current peer range.
- `1.12.0/ai/01`. Pi's preferred-provider order could inform pi-agents-tmux/extensions/subagent/settings.ts::resolveAgentModelAttempt. Keep the existing model resolution, which passes available model selectors from Pi’s registry to `kendex tier-model`. pi-qol/extensions/qol/session-rename.ts::cheapestAvailableAutoRenameModel selects on price independently of presentation.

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
- `1.11.0/tui/01`, `1.11.0/tui/11`. Pi makes the Spacer render array shared and readonly and reuses unchanged Container rows. Agents Tmux, Skills Manager, Tool Renderer and Codex Minimal Tools pass Spacer as a Container child and leave its render array to Pi.
- `1.11.0/coding-agent/37`. Pi changes precedence where a model declared by an extension and a `models.json` override supply the same header. The shipped Codex registration provides a transport without model definitions. The Claude bridge uses an object-form registration and sends requests through its SDK. The competing-model fixture adds a model definition to exercise Pi’s ordering and the Codex transport’s forwarding.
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

The shipped provider registrations are `pi-claude-bridge/src/index.ts::applyProviderRegistration` and `pi-codex-minimal-tools/src/provider-shim.ts::registerOpenAICodexCustomProvider`. The Codex shim forwards the headers Pi composes for its models. The Claude bridge passes SDK options built from Pi's model metadata. The Codex, QOL and Web Tools `before_provider_request` handlers shape provider payloads. QOL's `after_provider_response` handler reads response status and headers. No listener consumes the new native Anthropic, Google or Radius login and stream fields.

## Proof

- `target-tools.ts` loads the real Tool Renderer, nested-instructions and output-policy extensions in Pi with a scripted provider. Native read, write and edit use literal `@` and ideographic-space paths, and the read attaches the matching instructions. The legacy path control reads the sibling’s instructions. The native image result retains its name and image block, and the unnamed-image control fails. The Bash result reports a 0.45 s pipe timeout and the measured earlier shell exit, and setting the exit time to zero fails. The compact user card reflows from 7 rows at width 78 to 9 at width 36 and keeps its resolved file link. The stale-width and missing-link controls fail.
- `target-autocomplete.ts` runs the real QOL editor in Pi. Completion removes the search trigger, preserves the literal `@` in a directory name and delivers an explicitly scoped image to the scripted model. The planted old trigger behavior inserts the extra `@` and fails.
- `target-claude.mjs` and `target-claude-shipped.mjs` load the Claude bridge source and the exact committed bundle in Pi with a stub SDK. Opus and Sonnet 5.6 both reach the stub with max effort. Removing those two catalog entries in each control fails model lookup. The suite’s CI command rebuilds its disposable bundle, so the shipped-bundle check restores the archived bytes before running.
- The merged `tests/file-path-parity.test.ts` runs through each package’s real extension entry in Pi 1.12.0 with both filename spellings present. Codex opens the intended image, edits the intended file and creates the intended new file. Web Tools extracts the intended PDF and uses the intended research query, explicit context, exact and wildcard globs, report and raw sidecar paths. The same tests on the unchanged run-start source use Pi 1.12.0 too. Codex opens the decoy image and edits and creates files in the stripped sibling directory, while Web Tools extracts the decoy PDF. Both controls fail their assertions. The prior fix round also passed these committed checks on Pi 1.10.0.
- `target-codex-competing-headers.test.ts` adds a synthetic model definition to the real Codex registration. With both headers present, Pi 1.12.0 composes the `models.json` value. The real shim sends it on two SSE requests and the WebSocket handshake for a two-turn session. Restoring the actual 1.10.0 spread order in a disposable 1.12.0 SDK preserves both inputs and sends the model-definition value on both transports, failing both assertions. The competing model exists only in the fixture registration.
- The two repaired packages passed their type checks. Codex Minimal Tools 2.2.2 and Web Tools 4.3.3 were published from the tested commit and are served by npm. [Codex Minimal Tools publication](https://github.com/vanillagreencom/kendex/actions/runs/52246215930), [Web Tools publication](https://github.com/vanillagreencom/kendex/actions/runs/52246214997).

### Suite results

The original package suites ran on the archived merge with Pi 1.12.0. The evidence bundle’s `install-logs/`, `suite-logs/` and `suite-status.log` preserve resolution, output and exit status.

| Package | Version | Passed | Failed | Skipped |
|---|---:|---:|---:|---:|
| `pi-hooks` | 0.19.4 | 252 | 0 | 0 |
| `pi-agents-tmux` | 3.7.2 | 553 | 0 | 0 |
| `pi-background-tasks` | 2.2.2 | 100 | 1 | 2 |
| `pi-claude-bridge` | 5.5.0 | 740 | 0 | 0 |
| `pi-codex-minimal-tools` | 2.2.2 | 222 | 0 | 0 |
| `pi-nested-agents-md` | 0.1.3 | 20 | 0 | 0 |
| `pi-output-policy` | 2.1.4 | 43 | 0 | 0 |
| `pi-qol` | 2.5.4 | 340 | 0 | 0 |
| `pi-skills-manager` | 2.0.6 | 101 | 0 | 0 |
| `pi-tool-renderer` | 2.1.0 | 199 | 1 | 0 |
| `pi-web-tools` | 4.3.3 | 439 | 0 | 0 |

- Tool Renderer’s `user Markdown reuses one layout and invalidates for width, content, themes and host invalidation` failed on the old highlighter call count. Pi reuses width-independent highlights. The real compact card reflow and its stale-width control measure visible wrapping. All 200 tests pass with the width assertion changed in the evidence copy. See `suite-logs/pi-tool-renderer-suite.log`, `suite-logs/pi-tool-renderer-width-assertion.log` and `fixtures/renderer-width-evidence.patch`.
- Background Tasks’ `widget startup completes with a stalled peer registry; removing the fix reaches the deadline` expects a missing peer so its control contacts the local registry. With Pi installed, the control finds the SDK and finishes before its expected deadline. Both widget tests pass on the same commit’s dependency-free fixture copy. The control there reaches the local registry and the deadline. The standard suite skips the two explicit baseline comparisons for the dashboard operation bound and the pathological notify regex. See `suite-logs/pi-background-tasks-suite.log` and `suite-logs/pi-background-tasks-dependency-free-widget.log`.

### Limits

- The fixtures exercise Linux paths and controlled providers. Windows, PowerShell, external terminal link opening, live provider authentication and billing, and the Claude bridge’s live SDK integration remain unexercised. The file fixture exercises exact literal paths and nested-instruction attachment. It does not exercise nested attachment when Pi finds a file using a fallback Unicode spelling.
- The old-host discovery loaded both repaired packages’ extension entry points on scoped Pi 0.74.0 onward in the sampled range. Pi 0.73.1 used the previous npm scope and could not resolve the extensions’ `@earendil-works/pi-tui` import. The 1.12.0 merge audit does not establish full-suite coverage on older Pi releases.
