# Codex

TOML agents, a 1024-character bound on a skill's description, and no command directory: a command installs as a skill and the lock records what was written. Owner: `crates/core/src/harness/codex.rs`.

## Roots

| Scope | Path | Relocated by |
|---|---|---|
| Global | `~/.codex` | `CODEX_HOME` |
| Project | `<project>/.codex`, plus the shared `<project>/.agents` | nothing |

Project markers: a `.codex/` or `.agents/` directory.

## Surfaces

| Kind | Global | Project | Caps |
|---|---|---|---|
| agent | `~/.codex/agents/*.toml` | `.codex/agents/*.toml` | managed, both |
| skill | `~/.agents/skills/<name>/SKILL.md`, shared with Pi, OpenCode, Gemini and Copilot; `~/.codex/skills/<name>/SKILL.md` for a copy delivery | `.agents/skills/<name>/SKILL.md`, shared with Pi and Antigravity | managed, both |
| command | — | — | install, toggle, remove, refresh both; `installs_as: skill` |
| hook | `~/.codex/hooks.json` | `.codex/hooks.json` | managed, both, enforced |
| mcp-server | `~/.codex/config.toml` `[mcp_servers.<name>]` | `.codex/config.toml` | managed, both |
| plugin | `~/.codex/plugins/` cache tree with `.codex-plugin/plugin.json`, toggles in `config.toml` `[plugins]` | — | observe only, global |
| pi-extension | — | — | unsupported |

Codex removed custom prompts in 0.118 (2026-03), so `~/.codex/prompts` is read by nothing and kendex neither scans nor writes it; a command is a skill there, invoked as `$name` or through `/skills`.

Codex reads three skill roots at user level: the shared `~/.agents/skills`, `~/.codex/skills`, and `~/.codex/skills/.system`, where it stages the skills it ships. A global install lands in the shared tree, one definition every tool reading it sees. `~/.codex/skills` is read as well, and is the only one of the three that is Codex's alone, so it is where a global copy delivery writes its tree and where a skill an older install left is read back (`a_global_copy_for_codex_writes_the_directory_only_codex_reads`, `crates/core/tests/surfaces.rs`).

## Format

- A delivered skill copy's description is at most 1024 characters after the [shared description cut](README.md#surface-shapes). An in-place source keeps its authored description. No body cap.
- Name rule `Any`; namespace separator `__`.
- MCP transports: stdio and streamable HTTP, never SSE, and an SSE declaration is refused for this harness with that reason. A server is its own `[mcp_servers.<name>]` table, written through a `toml_edit` pass that keeps the file's comments, ordering and other tables (`crates/core/src/configedit/codex_mcp.rs`): `command` and `args` for a stdio server, `url` for a streamable-HTTP one, no `type`. Codex reads an `env` value literally and passes a parent variable through by its own name under `env_vars`, so a catalog `env` table becomes that list, and a `$NAME` reference that would land under another key is refused with the name to use. Switching off writes `enabled = false` on the table and switching on takes it away, so the declaration stays until removal. A project's file loads only once Codex trusts the project, which the TUI grants an undecided local project on first launch; `codex mcp add` writes the user file alone and rewrites its whole `mcp_servers` table, so kendex does not go through it.
- Agent file: TOML, `<name>.toml`. Fields written: `name`, `nickname_candidates`, `description`, `model`, `model_reasoning_effort`, `sandbox_mode`, and `developer_instructions` as a triple-quoted string carrying the whole prompt (`crates/core/src/render/agent/codex.rs`).
- Model dialect: a class uses its consumer `[model-bindings.codex]` selector when bound. An unbound class omits the model field and inherits the managed root session under [D021](../decisions/D021-runtime-model-classes.md). Exact bare ids remain readable with one compatibility warning. An omitted effort key takes the native default; accepted effort values live in `models::effort_levels`.
- Permissions: Codex has no tool allowlist. Kendex writes `sandbox_mode` from a [declared sandbox setting](../authoring/README.md#native-agent-settings) or a cap inferred from the allowlist (`crates/core/src/render/agent/codex.rs`). A declared tool allowlist produces a warning that the list itself is not enforced. In Codex 0.157.1, a spawned custom agent keeps its parent session's sandbox and network access. The rendered `sandbox_mode` has no effect on those permissions. The applied [role overrides](https://github.com/openai/codex/blob/rust-v0.157.1/codex-rs/core/src/agent/role.rs#L36-L48) omit sandbox and network settings. The [upstream tests](https://github.com/openai/codex/blob/rust-v0.157.1/codex-rs/core/src/agent/role_tests.rs#L391-L519) require the parent's permissions to remain unchanged.
- Tool vocabulary: prose is rewritten to phrases, `Read` to "open the file", `Bash` to "run a shell command" (`crates/core/src/render/vocab/mod.rs`).

## Hooks

Enforced for the events Codex understands, mapped by identity: `SessionStart`, `SessionEnd`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PreCompact`, `PostCompact`, `PermissionRequest`, `Stop`, `SubagentStop` (`codex_event`, `crates/core/src/hook.rs`). Any other event renders as advisory prose inside the agent files.

The script lands at `<root>/hooks/<name>.sh`; the registration goes into `hooks.json` in the nested matcher-plus-handlers shape, timeout in seconds as authored (Codex runs a `SessionEnd` hook for at most 3 seconds), the command finding the project root when it runs at project scope ([Hook commands](README.md#hook-commands)). Installing a hook also merges `[features] hooks = true` into `config.toml` as a text-level edit that keeps comments and ordering.

Agent scoping: none. Only `agents = "all"` custom hooks are enforced; scoped ones render as advisory prose in the agent files.

## Command rules

Codex reads command rules from `<root>/rules/*.rules` and the project's `.codex/rules/*.rules`. kendex neither scans nor writes them.

Codex writes one file there itself, `<root>/rules/default.rules` ([codex-rs `exec_policy.rs`](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/core/src/exec_policy.rs), `default_policy_path`). It appends a rule when a person answers an approval prompt with one of these:

- "Yes, and don't ask again for commands that start with …", on a command prompt: an `allow` prefix rule.
- "Yes, and allow this host in the future", on a host prompt: an allow network rule.
- "No, and block this host in the future", where a host prompt offers it: a deny network rule.

A confined agent-runtime lane binds `rules/` read-only, so the save fails. The session keeps working, and what it keeps depends on the answer.

A refused command-prefix save shows a warning that starts `Failed to apply execpolicy amendment: failed to update rules file <root>/rules/default.rules`. The approved command runs once. Codex keeps no rule, so the next matching command asks again ([codex-rs `session/handlers.rs`](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/core/src/session/handlers.rs), `resolve_exec_approval`).

A refused host-rule save shows a warning that starts `Failed to apply network policy amendment:`. Its result depends on the answer and on Codex's shared network proxy ([codex-rs `exec_policy.rs`](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/core/src/exec_policy.rs), `apply_network_rule_and_persist`; [`tools/network_approval.rs`](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/core/src/tools/network_approval.rs)):

- An allow answer with the shared network proxy running allows the host for the rest of the session.
- An allow answer with no shared network proxy denies the request.
- A block answer blocks the host for the rest of the session.

## Commands stored as skills

A declared command becomes a one-file skill tree: a generated `SKILL.md` carrying the command's prose, the loader frontmatter and the generated-file banner, recorded in the lock as an emitted skill artifact (`crates/core/src/engine/desired_command.rs`, `crates/core/src/render/command.rs`). Names resolve in one pass over every declared command in name order: a real skill keeps its name, a clashing command takes `<name>__command`, then `<name>__cmd`, each with a warning naming what to type, and when all three are taken nothing is written. At project scope the tree lands in `.agents/skills`, which Pi reads too; that the command appears in Pi's skill list is emitted as a warning.

## Output styles

| Scope | Route | Drift and lock |
|---|---|---|
| Global | Unsupported; reported, no style file or block | No installation row |
| Project | Unsupported; reported, no style file or block | No installation row |

A project declaring Claude Code receives its native style only. kendex writes no style block into repository `AGENTS.md`. Claude Code reads that file itself, so a style block would load the same style twice. The no-block case is in `crates/core/tests/output_styles.rs`.
