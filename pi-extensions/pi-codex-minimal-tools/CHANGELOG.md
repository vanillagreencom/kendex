# Changelog

## Consumer-impacting changes

### 2.2.2

- On Pi 1.11 and later, image viewing and patches use the file named by a path that starts with `@`. Older Pi versions still treat the first `@` as a file completion prefix.

### 2.2.1

- Cached Codex WebSocket requests send only new input when the output token limit changes, instead of replaying the whole conversation.

### 2.2.0

- Codex model turns and `/image-gen` accept an opaque bearer token when `models.json` supplies `providers.openai-codex.headers["chatgpt-account-id"]`. Without that header, both use the account ID from the JWT as before.
- Pi 1.7.0 parity. On a model that takes mid-conversation effort, a Codex request now carries as its own effort the thinking level of the earliest reply that same model gave in the conversation, or the selected level when that model has not replied yet. Each later level change travels as a `configuration_update` item, sent only when the level differs from the one before. Replies from another model do not count. Before, every request carried `medium` as its effort and the level as an update item, so the backend could reason less than the selected level.
- A replayed tool call carries `status: "completed"`, as OpenAI returns it. Before, after an idle Codex WebSocket closed and the history was sent again, GPT-6.2 could drop its earlier reasoning as `prefix_mismatch`.
- The provider and `/image-gen` read Codex server-sent events in time linear in their size. Before, one 2 MB event that arrived in 1 KB chunks took seconds of processor time. `/image-gen` also reads events that end with CRLF or CR, and a last event that has no blank line after it.

### 2.1.6

- Pi 1.6.0 parity: the Codex provider shim sends the request Pi's own `openai-codex` provider sends. The system prompt is the first `developer` input item instead of top-level `instructions`, so GPT-6.2 models serve it from the prompt cache. On a model that takes `additional_tools`, every tool is declared in input items and a removed tool is announced as text. On a model that takes mid-conversation effort, a thinking-level change, Off included, travels as a `configuration_update` item and keeps the prompt cache. Thinking Off sends effort `none` with a reasoning summary.
- The shim sends the model's output limit as `max_output_tokens`, at least 16, unless the model sets `compat.supportsMaxOutputTokens: false`. The session header is `session-id`. On Pi 1.4.0 and later the `User-Agent` is Pi's `pi/<version> (<platform>; <runtime>; <arch>)`; an older Pi keeps the shim's earlier `pi (<platform> <release>; <arch>)`. Model and caller headers override `originator` and `User-Agent`.
- A strict tool schema is sent in OpenAI's strict form, every property required and optional ones nullable. A `strict: "prefer"` tool whose schema has a node without a type is sent non-strict; a `strict: "require"` one fails before the request.
- A cached Codex WebSocket is replaced after 45 minutes instead of reused, so a long response is less likely to reach the server's 60-minute limit. A connection-limit error in mid-response reaches Pi's retry.
- On Pi 1.5.0 and later, streamed tool-call arguments show as they arrive and are read once. Final arguments with an invalid escape such as `\usepackage` keep every field, and malformed final arguments carry `argumentsError`, so the model sees what it sent. An older Pi parses the arguments once at completion, as before. Stream state stays off the tool-call blocks.
- Whitespace-only tool output is sent as the empty-output placeholder. Thinking from another model is dropped on a model switch instead of sent as text. SSE retries remove their abort listeners after each backoff.
- With native image generation on, `image_generation` is rewritten to OpenAI's native tool inside `additional_tools` input items too.

### 2.1.5

- OpenAI tool activation and background image commands discover models from Pi's registry. New or renamed models need no probe-list update. Reasoning requests use the model's declared thinking levels. Priority cost estimates use the same multiplier for every model.

### 2.1.4

- Pi 1.0.0 parity: a replayed tool call keeps its item id only when the same model made it and the id matches the call type, `fc_` for a function call and `ctc_` for a grammar tool call. Before, a grammar tool call that another provider made replayed on `openai-codex` with an `fc_` id, and OpenAI refused the request with "Expected an ID that begins with 'ctc'".

### 2.1.3

- Codex SSE requests remain cancellable after headers arrive. Stalled SSE bodies and silent WebSockets end at the HTTP idle timeout; WebSocket handshakes use the connect timeout. A timed-out or cancelled handshake releases its transport instead of retaining sockets. Background image commands run at most four jobs at once, and session shutdown aborts them.

### 2.1.2

- A completed Responses stream with an unfinished tool call ends with an error instead of handing the agent a runnable call with incomplete arguments.

### 2.1.1

- Background image status reuses layout until job state, elapsed seconds, width or theme changes. Its timer requests a redraw without reinstalling the widget. Session shutdown releases the status cache and timer.

### 2.1.0

- A WebSocket response may hold at most 33,554,432 characters of received events that the reader has not taken yet, counted as each event arrives and before it is decoded; a binary frame counts its bytes. Past that the response stops with an error whose first line starts `codex-websocket-queue-overflow=`.
- Generated-image previews are read from disk in the background the first time a message shows them, instead of inside the render, and appear on the next redraw. At most 16,777,216 characters of base64 preview data are cached, least recently shown dropped first; one preview larger than that bound by itself is still cached until the next preview loads.

### 2.0.4

- The declared `undici` range starts at 7.29.1, so an install can no longer resolve an `undici` release that carries the published security advisories fixed in 7.29.1, two of them high. The proxy transport that routes the Codex WebSocket through `HTTPS_PROXY` or `HTTP_PROXY` uses `undici`.
- **The Codex provider shim sends the system prompt and tools again on Pi 0.86.0 and later.** Pi 0.86 moved the system prompt and the tool declarations out of a provider's `systemPrompt` and `tools` fields and into the transcript's `system` messages. The Codex provider shim still read the old fields, so on Pi 0.86 and later every `openai-codex` request reached the model with no system prompt and no tools. The shim now reads both from the transcript, with later system messages folded into the instructions and the tool set, and sends no `system` message as an input item. On a Pi host below 0.86.0 it still reads the old fields, as before.
- Long Codex sessions spend less of Pi's main thread per turn. Tool-call arguments are parsed when the call completes instead of on every streamed chunk, and streamed text is appended instead of rebuilt. A cached WebSocket request no longer serializes the whole transcript, and SSE request compression runs off the main thread.
- Pi 0.86.0 parity: with thinking set to Off, a Codex request carries the model's Off reasoning effort, `none` unless the model maps Off to another value. Before, the shim sent no reasoning field and the backend applied the model's default effort.
- Settings reads come from memory. A read is answered for one second without touching disk, then the settings files are read again. A change made in the extension manager, or a new session, applies at once; a hand edit to `settings.json` applies within one second. Before, every read went to disk.

### 2.0.2

- Patch and image validation errors expose stable error codes. Grammar schema and response-header timeout errors include a stable key and value before their explanation.

### 2.0.1

- Pi 0.85.1 parity: the SSE transport no longer fails with "Stream closed before response.completed" when the backend closes the stream right after the terminal event without a trailing blank line. The last frame is parsed at end of stream.
- `gpt-6-astra` replaces `gpt-5.6-sol` in the OpenAI model probe lists and as the model with the 2.5x `priority` service-tier cost multiplier.
- `PI_CODING_AGENT_DIR` is used only when it names a root-anchored path — a drive or UNC share on Windows, a leading `/` on POSIX. Anything else uses `~/.pi/agent`.

### 2.0.0

- **Breaking**: the settings namespace is renamed from `vstack` to `kendex`, with no compatibility fallback. Configuration previously read from `vstack.extensionManager.config["@vanillagreen/pi-codex-minimal-tools"]` in `.pi/settings.json` is now read from `kendex.extensionManager.config["@vanillagreen/pi-codex-minimal-tools"]`; settings still stored under the old key are ignored and this package silently falls back to its defaults until the key is renamed. The `package.json` block that declares these settings is renamed from `"vstack"` to `"kendex"` to match.
- **Breaking**: cross-extension interop symbols move from the `vstack.*` to the `kendex.*` `Symbol.for` registry (`kendex.pi-codex-minimal-tools.installed`, `kendex.pi.extension-manager.open-quick-settings`, `kendex.pi.project-trust`). Symbol identity is the interop contract, so a package on the old namespace cannot see one on the new namespace — upgrade every installed `@vanillagreen` Pi extension together rather than one at a time.
- Project-root detection recognizes `.kendex-lock.json` instead of `.vstack-lock.json`.
- Repository, homepage, issue-tracker, and README asset URLs now point at `vanillagreencom/kendex`.

### 1.4.0

- Pi 0.84.0 parity: `null` provider headers are now treated as deletion markers. `ModelRegistry.getApiKeyAndHeaders()` returns `ProviderHeaders` (`Record<string, string | null>`) where `null` means "remove this header"; the background image-generation request passed them to `Headers.set()`, which stringified them and transmitted the literal `"null"`. `buildHeaders()` is now exported and deletes on `null`.

### 1.3.0

- Baseline: changelog introduced at this version. Consumer-impacting changes — behavior deltas, new/renamed/removed exports, settings and config changes, protocol/audit-shape changes — are recorded here from this version forward.
