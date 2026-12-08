# Pi package update audit: 1.7.0 to 1.8.0

Marker `1.7.0` → `1.8.0`. Run-start extension head: `9d09f5a6d923643481ae3f9b3e99c197268f5d57`. The range contains only Pi 1.8.0 (2026-12-03). It excludes Unreleased entries.

## Verdict

Verdict: `roll`.

- Target release: `1.8.0`, npm `@earendil-works/pi-coding-agent@1.8.0` integrity `sha512-0ZsEDc+/Gl/ag6TNpPGecIWfC0DGsaVJonAT/8erGfBbSBwd8y/MQHZ+27uKT6SdWRsNjORQgcOz+dBILLep5g==`, upstream source commit `867444aa64f64a5dd69efe74a620530fa5fd37ea`.
- Entries examined: 201 Pi 1.8.0 bullets across all 11 changelogs, including five coding-agent New Features summary bullets. The 19 Breaking Changes entries are listed below; none blocks pi-hooks.
- Tested extension commit: `c894cd9f23147369191c9818d69ac81bd0c217fc`.
- Evidence: `tmp/pi-update/run.THIq0d` holds the work-copy controls and `exact-merge-proof.md` indexes the exact-commit fixtures, commands and logs in `merged.q5ZKvF`. The background-tasks, Codex and QOL entry and suite anchors all resolved Pi 1.8.0 (`versions.txt` in the archive directory). [Merge-group CI 48017799817](https://github.com/vanillagreencom/kendex/actions/runs/48017799817) passed on the tested SHA; that CI run is separate from the Pi 1.8.0 scratch suites below.

### Breaking Changes

The scan checked every entry against [`pi-hooks/pi-contract.json`](pi-hooks/pi-contract.json). A planted entry naming `agent_settled` and `ctx.signal` matched both and exited 1 (`breaking-contract-check{,-control}.json`). No entry needs a pi-hooks repair or floor change.

| Entry | Change | pi-hooks contract names |
|---|---|---|
| `ai/01` | OpenRouter chat image API rename | None |
| `chord/01` | `defineDocument` and `self.document` replace state declarations and reads | None |
| `chord/02` | `TranslationIndex.own` carries namespace declarations | None |
| `chord/03` | Receiver-free `FollowAttachment.detach` | None |
| `chord/04` | Route resolution refuses suspended addresses | None |
| `chord/05` | Plain state cannot read list or followed members | None |
| `chord/06` | Link protocol adds numbered follow sets | None |
| `chord/07` | Ticks replace remote grants and flags | None |
| `chord/08` | Web and TUI surface builders take a context | None |
| `chord/09` | Script state distinguishes building from built | None |
| `chord/10` | App kit `applyChanges` returns `AppliedChanges` | None |
| `chord/11` | `PluginsState.base` lists new or differing files | None |
| `chord/12` | `SyncFileSystem` requires `flushDir` | None |
| `chord/13` | File sync refuses missing roots | None |
| `coding-agent/06` | `getShellConfig()` uses environment transport for Windows Bash other than WSL | None |
| `coding-agent/07` | An opened session defaults new sessions to the cwd's session directory | None |
| `coding-agent/08` | OpenRouter chat image API rename | None |
| `durable/01` | `FileSystem` requires `flushDir` | None |
| `durable/02` | Indexed strings use plain text instead of JSON string literals | None |

## Sources and classifications

The upstream main snapshot and target tag each enumerate the same 11 changelogs. Their 1.8.0 blocks match after trimming trailing whitespace. [Pi releases](https://pi.dev/news/releases) confirms the release and highlights, not the inventory. Evidence: `sources/{main,v1.8.0}/packages`, `sources/changelogs-*.txt`, `sources/tree-*.json` and `sources/{releases,release-1.8.0}.html`.

npm omitted `gitHead`. An isolated install and installed-package signature audit passed. The SLSA subject matches the captured registry integrity and its signed workflow source matches the upstream tag commit (`npm-view.json`, `npm-provenance.json`, `upstream-tag-sha.txt`, `signatures/audit-signatures-installed.json`). The lock-only signature check did not inspect an installed package and is not evidence.

Each ID numbers a bullet in its changelog's 1.8.0 block in source order, including New Features summaries. Ranges are inclusive and apply the same classification and reason to each ID. Counts: 4 Required parity fix, 4 Optional improvement and 193 Non-impact.

| Changelog | Entries |
|---|---:|
| [agent](https://github.com/earendil-works/pi/blob/v1.8.0/packages/agent/CHANGELOG.md#180---2026-12-03) | 0 |
| [ai](https://github.com/earendil-works/pi/blob/v1.8.0/packages/ai/CHANGELOG.md#180---2026-12-03) | 16 |
| [chord](https://github.com/earendil-works/pi/blob/v1.8.0/packages/chord/CHANGELOG.md#180---2026-12-03) | 103 |
| [codemode](https://github.com/earendil-works/pi/blob/v1.8.0/packages/codemode/CHANGELOG.md#180---2026-12-03) | 1 |
| [coding-agent](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/CHANGELOG.md#180---2026-12-03) | 51 |
| [durable](https://github.com/earendil-works/pi/blob/v1.8.0/packages/durable/CHANGELOG.md#180---2026-12-03) | 10 |
| [env](https://github.com/earendil-works/pi/blob/v1.8.0/packages/env/CHANGELOG.md#180---2026-12-03) | 5 |
| [mcp](https://github.com/earendil-works/pi/blob/v1.8.0/packages/mcp/CHANGELOG.md#180---2026-12-03) | 7 |
| [schema](https://github.com/earendil-works/pi/blob/v1.8.0/packages/schema/CHANGELOG.md#180---2026-12-03) | 0 |
| [telemetry](https://github.com/earendil-works/pi/blob/v1.8.0/packages/telemetry/CHANGELOG.md#180---2026-12-03) | 0 |
| [tui](https://github.com/earendil-works/pi/blob/v1.8.0/packages/tui/CHANGELOG.md#180---2026-12-03) | 8 |

### Required parity fixes

Both repairs landed in [kendex#7876](https://github.com/vanillagreencom/kendex/pull/7876).

- `ai/07` (Fixed), `coding-agent/39` (Fixed): The Codex shim replayed history when the output cap shrank. `pi-codex-minimal-tools/src/provider-shim.ts::requestBodyWithoutInput` now excludes `max_output_tokens` from the continuation comparison, not the request. It still compares the other options and the full input prefix. QOL, web tools and Codex before-provider listeners do not alter the cap or implement continuation there. The Claude bridge registers its separate Claude SDK provider.
- `coding-agent/06` (Breaking Changes), `coding-agent/29` (Fixed): Native Bash inherits Pi's long-command fix. The separate `bg_task` spawn in `pi-background-tasks/extensions/background-tasks.ts::spawnTask`, the only shipped `getShellConfig()` caller, now uses `SHELL_COMMAND_ENV_VAR` for Git Bash and passes the formed arguments to resource control. POSIX and older Pi still use argv. WSL `stdin` transport already existed in 1.7.0 and did not change.

### Optional improvements

- `coding-agent/05` (New Features), `coding-agent/11` (Added): `pi-agents-tmux/extensions/subagent/index.ts::patchDashboardUsage` could pass child usage to `pi.appendUsage()` for parent cost. Kept the current code because dashboard usage still needs its own record and usage would need deduplication across resumed and replayed children.
- `coding-agent/09` (Added): `SessionManager.getCustomSessionDir()` describes one live session. It cannot replace the filesystem and multi-root search in `pi-session-manager/extensions/settings.ts` and `pi-qol/extensions/qol/session-search/cache.ts`.
- `coding-agent/27` (Fixed): QOL inherits the `/tree` summary fix with no edit. `pi-qol/extensions/qol.ts` is the sole `session_before_tree` listener; `pi-qol/extensions/qol/compaction.ts::handleQolBranchSummary` already serializes the selected user or custom entry and does not read `commonAncestorId`.

### Non-impact entries

Each entry below is Non-impact; the heading in parentheses is the upstream changelog section.

#### ai

- `ai/01` (Breaking Changes), OpenRouter image API rename: No extension binds the OpenRouter image API; web tools and QOL use chat, and native image tools target Codex.
- `ai/02` (Added), Classifier and image session IDs: No extension calls either the classifier or the image runtime API whose options gained sessionId.
- `ai/03` (Added), OpenRouter `/images` API: No extension registers the OpenRouter images provider or calls the image runtime API.
- `ai/04` (Added), OpenCode decision models: No extension calls the classifier API for OpenCode models.
- `ai/05` (Added), Baseten decision models: No extension calls the classifier API for Baseten models.
- `ai/06` (Changed), OpenRouter malformed-response retry: No OpenRouter provider override. QOL gateway privacy transforms payloads, not native finish reasons; QOL retry uses the Pi helper when present.
- `ai/08` (Fixed), Signature-only Claude deltas: The one native provider override uses openai-codex-responses, not openai-completions; QOL does not repack streamed signatures.
- `ai/09` (Fixed), Google malformed-response retry: No Google provider override; QOL retry delegates to the host helper when present. No handwritten Google finish-reason check.
- `ai/10` (Fixed), OpenCode Go request-size errors: No opencode-go provider override or mirrored overflow detection for this error.
- `ai/11` (Fixed), Bedrock token throttling: No Bedrock provider override or mirrored throttle predicate.
- `ai/12` (Fixed), Repeated OAuth sign-in: No copied OAuth flow. The Codex override handles request auth, not the OAuth callback state; the Claude bridge uses the separate Claude SDK.
- `ai/13` (Fixed), DeepSeek prompt updates: No DeepSeek provider override or prompt replay into a DeepSeek API.
- `ai/14` (Fixed), Groq optional arguments: No Groq provider override or strict schema generation for Groq.
- `ai/15` (Fixed), Google thought-signature replay: No Google/Gemini provider override or encoding of Gemini thought signatures.
- `ai/16` (Fixed), Gateway SSE retry: No extension predicate for this gateway error; the QOL helper uses Pi retry when present. The Codex shim retries transport failures and HTTP status codes specific to its own provider.

#### chord

- `chord/01` to `chord/13` (Breaking Changes): No extension imports Chord or implements its objects, links, surfaces, storage or app kit.
- `chord/14` to `chord/45` (Added): No extension imports Chord or implements its objects, links, surfaces, storage or app kit.
- `chord/46` to `chord/63` (Changed): No extension imports Chord or implements its objects, links, surfaces, storage or app kit.
- `chord/64` to `chord/103` (Fixed): No extension imports Chord or implements its objects, links, surfaces, storage or app kit.

#### codemode

- `codemode/01` (Fixed), Local `tools` and `console` bindings: No extension imports pi-codemode or runs its script wrapper.

#### coding-agent

- `coding-agent/01` (New Features), MCP 2026-07-28: Native Pi MCP negotiation; Claude bridge uses the Claude SDK and neither calls Pi MCP nor reads its mcp.json.
- `coding-agent/02` (New Features), MCP JSON schema: Published native MCP config schema; extensions neither generate nor validate Pi mcp.json.
- `coding-agent/03` (New Features), Unloaded llama.cpp models: Native /model registry behavior; extensions do not override llama.cpp catalog discovery.
- `coding-agent/04` (New Features), OpenRouter `/images` models: No extension calls codemode image generation or the OpenRouter image API.
- `coding-agent/07` (Breaking Changes), `SessionManager.open` default directory: All six `SessionManager.open` callers read or write only the open file: `pi-session-manager/extensions/model.ts::pinSessionModel` and `::sessionModelInfo`, `pi-session-manager/extensions/actions.ts::renameSession`, `pi-qol/extensions/qol/session-search/cache.ts::sessionModelInfo` and `::pinSessionModel`, and the read in `pi-qol/extensions/qol/session-search/context.ts`. None creates, forks or clones on that manager. Command-context `newSession` uses a different receiver.
- `coding-agent/08` (Breaking Changes), OpenRouter image API rename: No extension binds the renamed OpenRouter image API. Neither Codex native images nor chat payloads use it.
- `coding-agent/10` (Added), Stateless MCP negotiation: Native MCP negotiation/discovery only; no extension binds Pi MCP or assumes MCP tool lists cannot change.
- `coding-agent/12` (Added), MCP JSON schema: Only native mcp.json validation and editor completion; no extension consumes the schema.
- `coding-agent/13` (Added), Codemode OpenRouter images: Codemode and OpenRouter image registry only; no extension consumes these APIs.
- `coding-agent/14` (Added), OpenCode decision models: No modelRegistry.classify caller or opencode decision provider override.
- `coding-agent/15` (Added), Baseten decision models: No modelRegistry.classify caller or Baseten decision provider override.
- `coding-agent/16` (Changed), Unloaded llama.cpp catalog: Host llama.cpp catalog and /model UI; extensions do not mirror catalog loading.
- `coding-agent/17` (Changed), OpenCode model default: Host opencode default; no extension pins the old default model or implements that catalog.
- `coding-agent/18` (Changed), `cross-spawn` update: Host MCP process spawn only; Claude bridge uses its own SDK and background-tasks spawns the selected shell, not MCP batch commands.
- `coding-agent/19` (Changed), `minimatch` update: Native minimatch callers; no extension couples to its pattern cache or replaces these selectors.
- `coding-agent/20` (Fixed), llama.cpp login catalog refresh: Host llama.cpp login; no extension duplicates it.
- `coding-agent/21` (Fixed), Resumed session directory: Native resumed-session storage; the six SessionManager.open callers do not change the opened session directory or start a new session on that manager (coding-agent/07).
- `coding-agent/22` (Fixed), WSL detection: Host WSL detection; no extension mirrors its keybinding defaults or footer polling.
- `coding-agent/23` (Fixed), HTML export: Native HTML export; pi-session-bridge exports transcript records, not Pi HTML.
- `coding-agent/24` (Fixed), Codemode session IDs: Only native codemode classifies/generates with these options; no extension calls either API.
- `coding-agent/25` (Fixed), Prefilled input cursor: Host dialog prefills; prompt-stash passes text editing to Input and only clears its value. No extension relies on the old cursor position.
- `coding-agent/26` (Fixed), Input undo after prefill: Host Input undo history; pi-prompt-stash/extensions/prompt-stash.ts uses Input.setValue to clear and delegates editing; no undo implementation or old behavior assumption.
- `coding-agent/28` (Fixed), `/tree` current-leaf editor restoration: No extension overrides the native tree leaf or editor restoration behavior; QOL listens only to the summary path.
- `coding-agent/30` (Fixed), Shutdown on terminal loss: The existing session_shutdown event is emitted on an additional host exit path with no field change; extension listeners already implement ordinary shutdown. Native terminal-loss path was not exercised here; see runtime-surface evidence.
- `coding-agent/31` (Fixed), Codemode named bindings: Native codemode script wrapper; extensions do not build scripts with that wrapper.
- `coding-agent/32` (Fixed), llama.cpp context size: Host llama.cpp registry metadata; no extension overrides llama.cpp context sizing.
- `coding-agent/33` (Fixed), Concurrent native `prompt()` admission: Native AgentSession.prompt admission; no shipped extension concurrently calls prompt() on an idle SDK session (extensions queue via sendUserMessage).
- `coding-agent/34` (Fixed), Shifted printable keys: Host dialogs and inherited Input decoding; pi-prompt-stash forwards input rather than decoding xterm shifted printable keys itself.
- `coding-agent/35` (Fixed), Shifted deletion keys: Host dialogs and inherited Input deletion; no extension owns the native editor default bindings.
- `coding-agent/36` (Fixed), Overlay examples: Upstream examples only; neither example ships in kendex.
- `coding-agent/37` (Fixed), CLI auth model lookup: Host auth CLI; no extension shells out to these subcommands or copied their model lookup.
- `coding-agent/38` (Fixed), Native skill memory: Host skill-loading memory retention; pi-skills-manager scans and manages separate metadata and does not depend on retained native SKILL.md contents.
- `coding-agent/40` (Fixed), Claude reasoning signatures: Same OpenRouter/Bifrost signature fix as ai/08; no extension overrides that provider transport.
- `coding-agent/41` (Fixed), Google malformed-response retry: Same Google retry fix as ai/09; no extension overrides Google stop classification.
- `coding-agent/42` (Fixed), OpenCode Go request-size errors: Same OpenCode overflow fix as ai/10; no extension overrides that classifier.
- `coding-agent/43` (Fixed), Bedrock token throttling: Same Bedrock fix as ai/11; no extension overrides that provider retry path.
- `coding-agent/44` (Fixed), Gateway SSE retry: Same gateway retry fix as ai/16; no extension recognizes that literal.
- `coding-agent/45` (Fixed), Repeated OAuth sign-in: Same OAuth fix as ai/12; the Codex shim does not replace Pi sign-in.
- `coding-agent/46` (Fixed), DeepSeek prompt updates: Same DeepSeek prompt fix as ai/13; no extension mirrors that API.
- `coding-agent/47` (Fixed), Groq optional arguments: Same Groq schema fix as ai/14; no extension overrides the Groq provider.
- `coding-agent/48` (Fixed), Gemini signature replay: Same Gemini signature fix as ai/15; no extension owns that encoding.
- `coding-agent/49` (Fixed), GNU screen color detection: Host terminal color detection (tui/02); ANSI-emitting renderers do not replace capability detection.
- `coding-agent/50` (Fixed), Quoted Markdown styles: Host Markdown quote rendering (tui/03); extension views using Markdown inherit it, without a copied quote implementation.
- `coding-agent/51` (Fixed), `@` file autocomplete: Host fd autocomplete (tui/08); no extension wraps that fd query builder.

#### durable

- `durable/01` to `durable/02` (Breaking Changes): No extension imports pi-durable or implements its storage, image worker, execution env, conversation observer or codemode adapter.
- `durable/03` (Added): No extension imports pi-durable or implements its storage, image worker, execution env, conversation observer or codemode adapter.
- `durable/04` to `durable/10` (Fixed): No extension imports pi-durable or implements its storage, image worker, execution env, conversation observer or codemode adapter.

#### env

- `env/01` to `env/04` (Added): No extension imports pi-env or implements its daemon, transport or remote filesystem.
- `env/05` (Fixed): No extension imports pi-env or implements its daemon, transport or remote filesystem.

#### mcp

- `mcp/01` to `mcp/05` (Added): No extension imports pi-mcp or consumes its negotiation, config schema or process-launch implementation; Claude bridge uses the Claude SDK.
- `mcp/06` to `mcp/07` (Changed): No extension imports pi-mcp or consumes its negotiation, config schema or process-launch implementation; Claude bridge uses the Claude SDK.

#### tui

- `tui/01` (Changed), Shifted deletion defaults: Native Input and Editor keybinding defaults; pi-prompt-stash forwards search editor input and does not replace the defaults.
- `tui/02` (Fixed), GNU screen color detection: Native terminal color negotiation; extension renderers do not override truecolor discovery.
- `tui/03` (Fixed), Quoted Markdown styles: Native Markdown renderer; pi-tool-renderer and pi-agents-tmux delegate Markdown token rendering and inherit the fix.
- `tui/04` (Fixed), `Input.setValue` cursor: Native Input cursor state; pi-prompt-stash clears with setValue("") and relies on the SDK, not its old cursor position.
- `tui/05` (Fixed), `Input.setValue` undo: Native Input undo/kill/yank state; pi-prompt-stash clears with setValue("") and relies on SDK editing.
- `tui/06` (Fixed), Shifted printable keys: Native Input decoding; pi-prompt-stash forwards input to handleInput and no extension calls the new decodePrintableKey export or copies this decoding rule.
- `tui/07` (Fixed), Shifted deletion keys: Native Input deletion; pi-prompt-stash forwards the events rather than rebinding these keys.
- `tui/08` (Fixed), `@` file autocomplete: Native fd path autocomplete; extension autocomplete providers supply their own domain items and do not invoke the affected fd wrapper.

No Pi 1.8.0 entry changes a `tool_result` field. The existing readers in pi-hooks, pi-nested-agents-md, pi-output-policy, pi-qol and pi-tool-renderer keep their handling. `runtime-surface.txt` lists the listener and provider reads used in the audit. No entry changes `pi update`: it reconciles npm and Git packages, not the path packages kendex installs.

## Exact-commit checks

The release checks used a fresh archive of the tested `pi-extensions` tree, package-local Pi 1.8.0 peers, and the same probes from the work copy. Log paths below are relative to `merged.q5ZKvF`.

| Check | Result and evidence |
|---|---|
| `pi180-git-bash.probe.mjs` | 1 pass. Pi's real runner ran the full 9 KB multiline command through real Bash without exposing `PI_BASH_COMMAND` to it (`bg-session.log`). The test emulates Windows Git Bash discovery on Linux; it is not a native Windows run. |
| Background tasks target suite | 100 pass, 2 skip, 1 fail (`bg-suite.log`). The spawn regression passed. The sole failure was the negative download sentinel: with installed peers, neither launch reached the stalled registry, so the control did not hit its deadline. |
| Background tasks absent-peer sentinel | 1 pass, 1 filtered out (`bg-no-peers-sentinel.log`). A separate archive of the same SHA resolved none of the three declared Pi peers (`bg-no-peers-resolution.log`). The normal launch contacted no registry; removing `--no-install` reached the stalled loopback registry and hit its deadline. This proves the no-download guard when peers are absent, not a passing installed-peer suite. |
| Codex continuation session | 1 pass. With a scripted WebSocket and an explicit lower output cap, the shim sent the new cap, `previous_response_id: resp_1` and only the new input (`codex-continuation.log`). |
| Codex target suite | 221 pass (`codex-suite.log`). The continuation check and suite used isolated HOME and XDG paths; inherited proxies and `NODE_USE_ENV_PROXY` were unset only for the test processes. This does not prove live-provider or ambient-proxy behavior. The earlier sandbox loopback failures are KEN-6385. |
| QOL `/tree` session | 2 pass. The selected user and custom entries reached both the editor text and QOL's captured summary prompt; each selected entry's parent was the common ancestor (`tree-probe.log`). |
| QOL target suite | 337 pass, including its plain-Bun runtime-copy check against the installed peers (`qol-suite.log`). |

The first Codex launcher and QOL suite runs hit UNIX socket path limits. The original `*-long-tmpdir` logs remain. The passing runs used shorter aliases to the same scratch directories. The work-copy controls are separate from the exact-commit results: old Git Bash transport failed without `PI_BASH_COMMAND`, the old spawn arguments failed the regression, the old Codex shim omitted `previous_response_id`, and removing the selected entry from the `/tree` event failed both QOL cases (`bg-session-control.log`, `bg-control.log`, `codex-control.log`, `tree-control.log`).

## Publication and record scope

[Run 48020365805](https://github.com/vanillagreencom/kendex/actions/runs/48020365805) published `@vanillagreen/pi-background-tasks@2.2.2`. [Run 48021166190](https://github.com/vanillagreencom/kendex/actions/runs/48021166190) confirmed npm serves `@vanillagreen/pi-codex-minimal-tools@2.2.1` after the initial dispatch published it but timed out waiting for registry visibility.

The audit and marker clear 1.8.0 when they land together. They change no package code, peer range or version and perform no refresh, apply or publication. The [Pi 1.7.0 record](https://github.com/vanillagreencom/kendex/blob/9d09f5a6d923643481ae3f9b3e99c197268f5d57/pi-extensions/pi-update.audit.md) holds the prior range.
