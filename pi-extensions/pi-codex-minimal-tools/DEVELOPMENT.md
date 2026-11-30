# pi-codex-minimal-tools development

What it does for a consumer is [README.md](README.md). The provider shim's doc comments in `src/provider-shim.ts` hold its wire-format mechanics.

## Invariants

- Only package tools are managed. `src/capabilities.ts::computeNextActiveTools` adds and removes the names in `PACKAGE_TOOL_NAMES`, and in strict patch mode `edit` and `write`, and nothing else; `tests/capabilities.test.ts` holds that native tools survive every sync.
- Tools register lazily, once `src/activation.ts::hasOpenAiModelsLoaded` is true, and are removed from the active set whenever it is not. A session on a non-OpenAI model must never see them, even with OpenAI models in the registry.
- Each tool's availability is one function, `src/capabilities.ts::computeToolCapabilities`, and the doctor command prints its reasons from that same function. A new gate goes there, with its reason string.
- The Codex provider shim in `src/provider-shim.ts` is held to Pi's own `openai-codex` provider: cache and session ids clamp to `OPENAI_PROMPT_CACHE_KEY_MAX_LENGTH`, `cacheRetention: "none"` suppresses the session cache key, sessionless WebSocket requests use UUIDv7, a `previous_response_not_found` retries once with full context, and the retry classifier mirrors upstream. `tests/provider-shim-parity.test.ts` is the parity suite; a Pi release that changes the wire format is matched there first.
- The shim turns the system prompt and the tool set into input items in one place, `src/providers/openai-responses-shared.ts::convertResponsesMessages`, and the top-level tools in `src/provider-shim.ts::buildRequestBody`. A context with a `system` message is the normalized transcript Pi 0.86 and later hand a provider; a context without one is an older Pi's, read from `Context.systemPrompt` and `Context.tools`. `tests/transcript-context.test.ts` builds a request from each; provider tests build their context with Pi's `normalizeContext`.
- `tests/codex-request-parity.test.ts` sends the same two real Pi session turns, with a thinking-level change between them, through the shim and through Pi's own provider, over SSE and over WebSocket, and requires the same request bodies and headers apart from the session ids.
  - Both requests carry the first level, low, as their effort, and the second turn carries the change to high as one `configuration_update` item.
  - Pi below 1.6.1 starts every request at medium, and the shim does not. On such a host, the test checks the shim's effort fields against those values and leaves them out of the comparison with Pi.
- Both Codex SSE readers, the provider's and `/image-gen`'s, read through `src/provider-shim.ts::readSseData`, in time linear in event size (`tests/sse-reading.test.ts`).
- Each fallback for a pi-ai export or subpath an older supported Pi lacks keeps a row whose expected value follows the host's surface; `tests/older-pi-host.test.ts` runs those rows again on a pi-ai without them.
- Provider failures keep their `HTTP <status>:` prefix (`tests/provider-shim-http-status.test.ts`), because Pi's limit and retry classification reads it.
- `apply_patch` paths resolve through `src/patch/apply.ts::resolvePatchPath` and a path outside `cwd` throws unless `allowAbsolutePaths`; application is all-or-nothing, rolling back touched files on a failed hunk, and CRLF files keep their line endings when the patch context is LF (`tests/apply-patch.test.ts`).
- `apply_patch` rendering is deferred to `pi-tool-renderer` by default; `tests/renderer-compatibility.test.ts` holds the tool definition to the shape that renderer assumes, so a change to either side is made in both.
- `/image-gen` authenticates with the token and headers Pi's model registry returns for the `openai-codex` provider and never with `OPENAI_API_KEY`; only `directImageGeneration` in `src/tools/image-generation.ts` reads the key, and only when `directImageApiFallback` is on.

## Tests

`node:test` suites under `tests/`, run through `tsx`. The host packages are optional peers and are not installed in the tree:

```bash
cd pi-extensions/pi-codex-minimal-tools
npm install --no-save --no-package-lock --ignore-scripts --no-audit --no-fund @earendil-works/pi-ai@1.6.0 @earendil-works/pi-coding-agent@1.6.0 @earendil-works/pi-tui@1.6.0 typebox 'undici@^7.29.1'
npm run check
```

`npm run check` is `typecheck` then `test`. Skill Tests installs the same pinned Pi peers from `.github/npm-tests/pi-codex-minimal-tools/package-lock.json` before running `typecheck` and `test`. Provider suites stub `fetch` and assert the request bodies and streamed responses.
