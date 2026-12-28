# @vanillagreen/pi-claude-bridge

A Pi provider that uses a logged-in Claude Code account through the Claude Agent SDK. You keep Pi's terminal interface and tools while Claude Code handles model requests.

![Claude bridge demo response](https://raw.githubusercontent.com/vanillagreencom/kendex/main/pi-extensions/pi-claude-bridge/assets/bridge-demo.png) ![Pi Claude settings panel](https://raw.githubusercontent.com/vanillagreencom/kendex/main/pi-extensions/pi-claude-bridge/assets/settings-panel.png)

## Features

- Select Claude models from Pi's model menu.
- Run Pi tool calls during Claude conversations.
- Resume the Claude conversation across Pi turns.
- Configure model effort and forwarded prompt context.
- Optionally use the Claude account's connectors.

## Install

- npm: `pi install npm:@vanillagreen/pi-claude-bridge`.
- kendex:
  - Add the declaration below to the project's `kendex.toml`, or to `~/.config/kendex/kendex.toml` for user scope.
  - Run `kendex update-pi`.

```toml
[pi-extensions."@vanillagreen/pi-claude-bridge"]
source = "kendex"
```

- Restart Pi after installation.
- Use `kendex update-pi --check` to preview the installation.
- A Claude Code login is required.
- Make `claude` available on `PATH` or set its executable path below.

Fable 5.1 requires [Claude Code 2.1.255 or later](https://code.claude.com/docs/en/model-config#work-with-fable). This includes any executable chosen through `pathToClaudeCodeExecutable` or found on `PATH`, which takes precedence over the SDK's bundled CLI. Account access and usage-credit requirements still apply.

## How it works

- The `pi-claude` model menu combines Pi's Anthropic catalog and the models offered by your Claude Code connection, including a companion account pool when configured. When Pi refreshes the catalog, new Claude Code models can appear without an update. Claude Code chooses its safety fallback. If the bridge receives an unknown model request, it keeps the ID and shows one notice per session. A saved model absent from Pi's list uses Pi's initial model with Pi's fallback message.
- After a successful account model refresh, each model in the provider's merged catalog has an `offeredByAccount` boolean. It is `true` when that account's `supportedModels()` result includes the model and `false` otherwise. The initial bundled catalog omits the field until the first successful refresh.
- After `modelRegistry.refresh()`, read `accountModelCheck` on `modelRegistry.getRegisteredNativeProvider("pi-claude")`. It is `succeeded` when the account catalog was refreshed, `failed` when the account check failed, and `skipped` before the first check or when Pi skips the account request, such as during an offline refresh. A failed or skipped check keeps the current catalog. Any `offeredByAccount` marks in that catalog come from the last successful check.
- The bridge starts Claude Code, or resumes it, through the Claude Agent SDK, Anthropic's library for driving Claude Code from another program.
- It sends your prompt to Claude Code and offers it Pi's tools.
- When Claude Code calls a tool, Pi runs the tool and sends the result back to Claude Code.
- Pi shows the reply and remembers which Claude Code conversation it belongs to, so your next message continues it.

## Memory use

The bridge retains at most one unanswered result per forwarded tool call during a query. An idle session retains no tool-call data from completed queries.

## Prompt context

The bridge sends the nearest context file and Pi's skills list with the prompt.

- It checks `AGENTS.override.md`, `AGENTS.md` and `AGENTS.MD` while walking up from the working directory.
- With no context file found, it falls back to the one in the Pi agent directory (`~/.pi/agent`, or `PI_CODING_AGENT_DIR`), unless the loaded settings sources include `user`. Then Claude Code's own user `CLAUDE.md` and output style carry the global instructions. This rule follows the loaded sources, not the connectors switch.
- The nearest project context file and Pi skills still append when `appendSystemPrompt` is on.
- Claude Code loads its own CLAUDE.md files.
- Use the prompt settings in [Setup](#setup) to forward other Pi extension instructions.

## Connectors

Connectors are disabled by default. Set `enableConnectors` in user settings, user `claude-bridge.json`, or the `CLAUDE_BRIDGE_ENABLE_CONNECTORS` environment variable. Project settings cannot enable them.

Set `PI_OFFLINE=1` before launching Pi to list the bridge's bundled models without contacting Claude during registration. Online registration primes connectors when they are enabled and Claude credentials are present.

Connector access is read-only unless `connectorWriteMode` is exactly `allow`.

- Set `CLAUDE_BRIDGE_CONNECTOR_WRITE=allow` only for a dedicated process running an approved write.
- Keep it out of persistent settings.
- Use `/pi-claude:connectors` to list the account's connectors.

With connectors enabled, Claude Code loads user settings by default.

- An explicit `provider.settingSources` list in `claude-bridge.json` wins verbatim with connectors on or off.
- For example, `{"provider":{"settingSources":["user"]}}` loads Claude user settings while connectors stay off and Pi's project context and skills still append.
- The Pi agent-directory fallback follows the loaded sources as described in [Prompt context](#prompt-context).
- Including project or local settings lets those files affect the subprocess.

With connectors off, the bridge pins `ENABLE_CLAUDEAI_MCP_SERVERS` to `0` in both the child environment and command-line settings. User settings cannot turn it back on. Strict MCP config also stays on, even if `strictMcpConfig` is false, so only MCP servers declared by the bridge load.

An extension or embedding host can import `setSessionConnectorScope(piSessionId, scope)` from `@vanillagreen/pi-claude-bridge`. Pass the Pi session ID and set the scope before starting a turn.

- `account-default` keeps the account's usual connector behavior and clears any override.
- `none` starts the query without account connectors.
- `required-google-calendar` starts the query with only the account's connected Google Calendar. Enable account connectors and leave explicit declarations on (`CLAUDE_BRIDGE_CONNECTOR_DECLARE=off` prevents this scope from starting). Before each child starts, the bridge reads the live inventory or joins a read in progress for that account. Each inventory request has a 10-second deadline. If the inventory service rejects the token, the turn retries with a new token from the same credential store. If the store still has the rejected token, the turn starts Claude Code to renew it. Aborting the turn stops its renewal child. The turn fails if it cannot read the inventory, find a usable Calendar declaration, or confirm the child's Calendar connection before accepting the result.

With `required-google-calendar`, pass an optional third argument, an array of non-empty calendar ID strings. The bridge allows `list_events` and `get_event` only with an explicit `calendarId` that matches an entry, including `primary` only when listed. It blocks other connector tools, writes and MCP resource access. An empty list blocks all Calendar reads. Set the scope again without the list to remove the limit. The list limits new reads only. Start a new Pi session after removing a calendar, because the conversation can still contain events the bridge read earlier.

Required-scope refusals use `required_connector_unavailable` as the assistant message's `rawStopReason`. The error message identifies a Claude sign-in failure and asks the user to sign in again.

Both scoped choices keep Pi's own bridged tools. They force strict MCP and turn off Claude Code's native cloud discovery. The connector write policy applies to sessions without a calendar list. Each new Claude Code child, including rebuilds and deferred steering messages, uses the current scope and list for its Pi session. Requests marked `cacheRetention: "none"`, such as Pi's `/bug` summary, do not load account connectors or change the session's scope. Pi session shutdown clears the scope and list. Embedding hosts that do not emit shutdown must clear them with `account-default`. The bridge refuses new overrides after 1,024 active registrations rather than silently restoring account discovery for an existing session.

If you enable connectors during a turn, submit a fresh turn to use them. A queued follow-up that requires Google Calendar is refused if connectors were off when the turn started.

## Setup

The settings editor writes project values to `.pi/settings.json`. The default user file is `~/.pi/agent/settings.json`. `PI_CODING_AGENT_DIR` changes the user directory. Package values are stored under `kendex.extensionManager.config["@vanillagreen/pi-claude-bridge"]`.

Open `/extensions:settings`; settings appear under the **Pi Claude** tab, and `/pi-claude` opens the same tab. Project settings in `.pi/settings.json` apply only after Pi marks the workspace trusted. The bridge also reads `claude-bridge.json` in `~/.pi/agent` and in a trusted project's `.pi/`; a value taken from one of those files is shown with the file that supplies it, and editing it in the panel writes Pi settings, which win.

- `enabled`: register the `pi-claude/*` models; reload required.
- `appendSystemPrompt`: the context file and skills block described above.
- `includeAppendSystemPromptMd`, `includeProjectAgentsHook`, `includeTaskPanelHook`, `includeCavemanHook`: forward `APPEND_SYSTEM.md` and the prompt blocks of `pi-agents-tmux`, `pi-task-panel` and `pi-caveman`. Each is off by default because it adds Pi prompt text to every Claude Code request, so each block is sent only after the user turns it on.
- `strictMcpConfig`, `fastMode`, `pathToClaudeCodeExecutable`: how the Claude Code subprocess is launched.
- `forceEffort`, `modelEffortOverrides`: pin a Claude effort for every request or per model. Override keys are bare ids (`claude-opus-4-8`), `pi-claude/<id>` or `*`; values are `low`, `medium`, `high`, `xhigh` or `max`; a per-model entry beats the global force.

Environment variables:

- `CLAUDE_BRIDGE_STREAM_IDLE_TIMEOUT`: how long a Claude child may stay silent while the bridge waits for output. The timer first starts when the SDK launches the child, after any Calendar connector lookup. It starts again when Pi delivers tool results and the bridge waits for the next output. Bare numbers are seconds. Use `ms`, `s` or `m` to specify a unit, or `0` to turn off the timeout.
- `CLAUDE_BRIDGE_DEBUG=1`: write the bridge log, the integrity diagnostics and per-query Claude Code CLI logs under the Pi agent directory; `CLAUDE_BRIDGE_DEBUG_PATH` and `CLAUDE_BRIDGE_DIAG_PATH` move the two log files. Nothing is written to disk without it.
- `CLAUDE_BRIDGE_ISOLATED=1`: for embedding hosts that own every config directory; the bridge then reads nothing from the working directory or home. Details in [DEVELOPMENT.md](DEVELOPMENT.md).

Tool-result integrity problems always surface as a Pi error notification plus a metadata-only `claude-bridge-integrity` entry in the Pi session file, so a lost tool result can be analysed from the session alone.

Maintainer notes, the embedding and account-router contracts, and the test suites are in [DEVELOPMENT.md](DEVELOPMENT.md).

## Licence

[MIT](https://github.com/vanillagreencom/kendex/blob/main/LICENSE)
