# Agent Runtime

A command and Rust library that starts one AI coding-agent session, watches it, hands it work and stops it. It is for people and packages that run coding agents on one machine and must start, find and stop each session exactly.

On Linux, a sandboxed worker and the helpers it starts can read only the system paths and work inputs named for the launch. They share the host network, including local services and abstract sockets. Workers can see the process IDs, command lines and open descriptor numbers of your programs, and can signal those programs to stop. The existing systemd slices, resource limits and process monitoring still apply.

## Features

- Turns one launch request into the command line for Claude Code, Codex, Copilot CLI or Pi.
- Records which process each session runs, and stops exactly that process tree.
- Runs the session on tmux by default. Standalone launches can also use a guarded Herdr terminal.
- Runs a worker's session in a sandbox on Linux.
- Tells whether a session is idle, working, asking, stopped by an account limit or exited, and says so when it cannot tell.
- Finds the session file each harness writes for a working directory.
- Reads from a session's file what it loaded into its context: the tokens its first turn left, the context by source and each rule section it read, each figure marked measured, attributed, unclear or unsupported.
- Reads how much use each account has left and picks the account a launch uses.
- Keeps launch records as JSON that another package can add its own fields to.
- Answers most commands with one versioned JSON reply, `agent-runtime-v1`.
- Builds into a user cache through its setup command, once per source revision. Where cargo is installed, the first command after a source change builds it. Without cargo, it refuses to run before that build exists.
- Builds a dependent package's runtime, such as orch's, the same way.

## Install

```sh
kendex add vanillagreencom/kendex --skill agent-runtime
```

```sh
.agents/skills/agent-runtime/scripts/setup
```

```sh
.agents/skills/agent-runtime/scripts/agent-runtime --help
```

- Rust 1.96 or later.
- The build lands in the user cache `setup --help` names, never in the installed files.
- Offline, run `setup --offline` with a populated cargo cache, or reuse a runtime already built from the same sources.

## How it works

You write a small JSON file that names the harness, the folder, how far the harness may act without asking and the file that holds the first instruction. The runtime opens a terminal, starts the harness there and records what it started. Later commands read that record. They deliver new work only while the session waits and stop only the process the runtime started. A worker's file can also name the folders the worker may change. On Linux, that session can change nothing else.

## Harnesses

| Harness | Runs in the sandbox | Tested version |
|---|---|---|
| Claude Code | on Linux | 2.1.310 |
| Codex | on Linux | 0.164.0 |
| Copilot CLI | on Linux with the supported token route | 1.0.103 |
| Pi | on Linux | 1.4.0 |

Each version was tested on Linux on 2026-10-26. The runtime refuses a harness name it does not know.

## Platforms

| Platform | Support |
|---|---|
| Linux | Supported. |
| macOS | Sessions run outside the sandbox. |
| Windows | Sessions are unsupported. |

- On Linux, the sandbox is automatic for eligible launches that name grants. Copilot CLI can run inside it when the launcher supplies `COPILOT_GITHUB_TOKEN` through the supported token route.
- [SKILL.md § Confinement](SKILL.md#confinement) names the launches that run outside it.
- On Windows, only the library's logic builds and is tested.

### Files in a Linux worker

By default, a confined worker can read system files, its checkout, its harness files and the home paths named for the launch. Orch also includes eligible programs on the launcher's `PATH` and separate program and library inputs from common tool managers. The worker's existing write limits still apply. Confinement is automatic for eligible launches and has no off switch.

The worker can read its own sign-in and no other account's. A review through the second-opinion skill needs another account, so it is not available in the worker. The overseer can run it outside.

A worker can see the target path of a link in a tool folder, even when the target is outside the paths it can open. Keep sign-in files outside a tool's program and library folders because the worker can read those folders.

Use `ORCH_LANE_READABLE` to name a needed input when its install layout mixes tools and settings or stores tools outside the usual paths. This example names a custom mise install in `~/.config/kendex/user-settings/env.toml` for every repository and worktree on this computer.

```toml
[env]
ORCH_LANE_READABLE = "~/.local/opt/mise/installs/node/22/bin:~/.local/opt/mise/installs/node/22/lib"
```

A repository's own value replaces the computer-wide value. Use absolute paths or paths starting with `~/`. The setting refuses missing paths, the whole home folder and its parents, and account folders along with paths inside or above them. [Orch fleet lane settings](https://github.com/vanillagreencom/kendex/blob/main/skills/orch/references/settings.md#fleet-lanes)

A confined worker's commits carry no signature of yours, and a repository that requires signed commits on its branch refuses its push.

On Ubuntu systems with AppArmor's Bubblewrap restrictions, a program inside a confined worker cannot start another user namespace.

### Refuse unprotected starts

Some starts on Linux cannot run in the sandbox. By default such a start goes on, and its launch record names the cause. To have this computer refuse them, put this in `~/.config/kendex/user-settings/env.toml`:

```toml
[env]
AGENT_RUNTIME_UNCONFINED_START = "refuse"
```

An unprotected start then stops before a window opens and prints one line with the cause and the repair:

```text
agent-runtime: launch-unconfined harness=copilot cause=token-on-session-bus setting=AGENT_RUNTIME_UNCONFINED_START fix=update-copilot-cli
```

- To turn the setting off, remove its line.
- The setting is for one computer. A value in a repository's settings, in `.env.local` or in the environment changes nothing.
- `refuse` is its one word. Any other word, or a settings file that cannot be read, also refuses an unprotected start. The line names the word or the file.
- `orch-runtime ready --duty launch` names each assistant that would be refused, before a start. A start that names no grants is refused only when it starts.

These starts stay outside the setting:

- An assistant you start by hand.
- A helper process that `agent-runtime process lead` starts.
- A controller, such as an overseer or Jarvis's own session.
- A hosted start. Its host protects it.
- A service that asks for `unattended-words` and runs the assistant itself.
- Every start on macOS.

## Account roster

`agent-runtime accounts roster` returns each account's usage data in `result.rows[].record`.

The host renews Claude access tokens with ten minutes left, so it updates the shared sign-in before a confined worker tries to refresh it.

- The orch fleet watch owns the renewal schedule. Each observation pass, every 240 seconds by default, renews the account of each confined Claude worker of the same user on the machine, whatever fleet started it.
- The schedule serves workers whose seat view binds the account's credentials read-only, which cannot refresh their own sign-in. A confined worker that refreshes a writable seat of its own, such as a lane-host worker's `/run/kendex-seat`, names no configured account folder, and the schedule skips it as unconfigured.
- A protected local Linux Claude worker's read-only copy holds only its Claude access token and sign-in metadata. The host keeps the Claude refresh token in the account's own file.
- On Linux, the fleet watch checks for sign-in changes every 250 ms while it has a protected Claude worker. It updates the worker's read-only copy whoever renewed the sign-in. A machine stall or a fleet lock held for more than about a second during renewal can still fail a prompt. The next prompt can use the new sign-in in the same session.
- A worker is found by the command name `claude` or that of the Claude binary `AGENT_RUNTIME_HARNESS_BINARIES` names. The schedule renews only a worker's Claude home that is one of the configured account folders.
- A machine with no fleet watch has no schedule. There, something must read accounts at least once every four minutes, since an account read also renews a token inside the window.
- Each renewal attempt writes one line to `renewal.log` under `AGENT_RUNTIME_ACCOUNT_STATE_DIR`. At 1 MiB the log moves to `renewal.log.1`.
- An account read that ends at its caller's time limit before the renewal answers writes no line, though the renewal still completes. Where a confined Claude worker runs on that account, the schedule's next pass logs the renewed token as `not-due`. Otherwise the renewal leaves no line, since an account read logs nothing for a token that is not due.
- A line holds the UTC time, `account-renewal`, `account=` (the alias, else the account folder), `by=schedule` or `by=listing`, and `outcome=renewed`, `not-due`, `refused` or `skipped`.
- In `account=`, `%` and each whitespace character are written as `%XX` escapes of their UTF-8 bytes.
- A `renewed` or `not-due` line adds `expires=`. A `refused` line adds `status=`, `code=` where the endpoint answered, and `cause=`, which runs to the end of the line.
- A `skipped` line comes from the schedule, for a token due for renewal that it did not try to renew. It adds `cause=refresh-expired` where the refresh token has expired, or `cause=refusal-recorded` while the token endpoint's last refusal stands.

- For Codex, `plan` is the plan name reported by Codex and `available_full_resets` is the number of saved resets for its usage limits. Each field is `null` when the usage data omits it.
- For Claude, `extra_usage` reports the monthly spending allowance separately from cloud `credits`. It is `null` when the usage data omits it. The object carries `is_enabled`, `monthly_limit`, `used_credits`, `utilization` as a percentage, `currency` and `decimal_places`. The amounts use the currency scale reported by Claude. Missing members are `null`.
- For Copilot, `credits_used` reports the response's raw monthly consumption and `credits.granted` reports the monthly entitlement. `credits.token_based_billing` gives the reported billing flag. `credits.unit` is `AIC` for token-based billing, `requests` for request-based billing, or `null` when the response gives no readable billing flag. Readable counts remain available when the response omits `remaining`. For unlimited quota, `credits.unlimited` is `true`.

## Setup

- Settings live under `[env]` in `kendex.settings.toml` or `.kendex/settings.toml`.
- A personal value goes in `.env.local`.
- `agent-runtime <verb> --help` names the settings each command reads.
- To look up defaults, start with the orch skill's `references/settings.md`.

| Setting | What it changes |
| --- | --- |
| `AGENT_RUNTIME_ACCOUNT_DIRS` | The account folders a launch may pick from, separated by `:`. |
| `AGENT_RUNTIME_HOST` | The host for standalone launches and controller starts. Use `tmux` (default) or `hc`. |
| `AGENT_RUNTIME_LAUNCH_PERMISSION` | Whether a launch runs unattended or keeps the harness's own prompts. |
| `AGENT_RUNTIME_HARNESS_BINARIES` | Explicit harness executables as `harness=/absolute/path` pairs. A confined lane otherwise takes the first program on the launcher's `PATH` that answers `--version` in a view with its tool and explicit read inputs and an empty temporary home. |
| `AGENT_RUNTIME_ACCOUNT_STATE_DIR` | Where account usage and limit records live: an absolute or `~/` path. |
| `AGENT_RUNTIME_ACCOUNT_TOKEN_FILES` | The token file each Claude account signs in with, as `<account dir>=<token file>` pairs. |

- `AGENT_RUNTIME_LAUNCH_PERMISSION=bypass` runs every launch unattended.
- `AGENT_RUNTIME_LAUNCH_PERMISSION=native` keeps the harness's own prompts.
- `AGENT_RUNTIME_ACCOUNT_TOKEN_FILES` names paths, never a token.
- When choosing a local account, the walk and hand-over read usage with the declared token where one is set. If the usage endpoint accepts that token but leaves a refusal with no usable figure, the folder login can supply a usage figure or confirm an ended plan. Accounts with no declaration use the folder login.
- A hand-over's, an orch local lane's or `agent-runtime launch`'s launch on a declared account exports the file's text as `CLAUDE_CODE_OAUTH_TOKEN`. An orch cloud session exports no file and signs in by its account's stored login.
- A launch on a named Claude account, a Pi `pi-claude/` seat among them, clears the Claude credentials its window inherits, so it signs in as that account alone.
- A hand-over's, an orch local lane's or `agent-runtime launch`'s launch on an account holding no sign-in refuses `successor-not-signed-in` before any window opens.
- Declare `AGENT_RUNTIME_ACCOUNT_TOKEN_FILES` in `kendex.settings.toml` `[env]` or `.env.local` for Herdr launches. Tmux sessions also inherit the tmux server's environment and can take the mapping from there.

### Herdr host setup

Set `AGENT_RUNTIME_HOST=hc` for standalone launches and controller starts, and run Herdr 0.1.21 or later. Configure the core's `shell` list with the guarded entry installed by [Fleet provisioning](https://linear.app/vanillagreen/issue/FLT-1889) or [owner provisioning](https://linear.app/vanillagreen/issue/BRAD-362).

Keep that entry in the core's configuration while its managed terminals may recover, including through Herdr updates and rollbacks.

For a confined first start, put the effective core socket in a dedicated directory owned by the core's user with mode `0700`. Keep only sockets in that directory. The worker hides the directory after mounting its grants, so a remapped seat grant must leave it outside the worker's view.

- A managed launch sets `AGENT_RUNTIME_MANAGED`. Any set value identifies a managed terminal. The entry removes the mark before it runs the harness.
- On first start the configured words are followed by `--first-start --` and the launch arguments. On recovery the core runs the configured words alone. The guard holds a recovered managed terminal without opening a shell.
- The `kendex.launch` label also tells the guard to hold the terminal without opening a shell. It is the label reserved for controller adoption.
- A launch, controller start or succession whose request names `repo` (`OWNER/REPO`) labels its terminal `kendex.repo` with that value, beside `kendex.launch`. A controller's terminal also carries `kendex.attempt`.
- A request that names no `repo` writes no `kendex.repo` label. The runtime derives none from the folder or its git remote.
- orch's `start-controller` and `request-transfer` fill the controller's `repo` where the request names none: from the start's watch `--repo`, else from the watch's flags record (`oversee-watch.flags` beside the fleet state, which stays after the watch stops).

To learn which host the next `controller start` opens on, run `agent-runtime controller host --record FILE`. Add `--socket PATH` when the start takes one.

- The reply's `result.host` is `tmux` or `hc`: an unfinished start's recorded host, else `AGENT_RUNTIME_HOST`.
- A named or recorded tmux server does not change the answer.
- The read opens and writes nothing. It refuses with the start's own key, such as `setting-invalid` or `tmux-server-unnamed`.
- Fleet's host preparation ([FLT-1891](https://linear.app/vanillagreen/issue/FLT-1891)) runs the read before a controller start.
- The read serves the move from tmux to Herdr. It is removed with tmux support.

## Licence

MIT, in the repository's LICENSE file.
