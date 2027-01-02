---
name: agent-runtime
description: "Load to launch, inspect, deliver to or stop one coding-harness session through the agent-runtime CLI or Rust library."
summary: "Shared agent execution: launch, observe, deliver to and stop one Claude Code, Codex, Copilot CLI or Pi session, with every process and session identity held exactly."
license: MIT
user-invocable: true
dependencies:
  commands:
    - command: cargo
      purpose: Build the runtime from source
      floor: "1.96"
    - command: tmux
      purpose: Host a session in a pane on a private server
      optional: true
    - command: hc
      purpose: Host a standalone session in a guarded Herdr terminal
      floor: "0.1.21"
      optional: true
metadata:
  author: vanillagreen
  source: kendex
  repository: "https://github.com/vanillagreencom/kendex"
  bugs: "https://github.com/vanillagreencom/kendex/issues"
tags: [automation]
---

# Agent Runtime

```bash
.agents/skills/agent-runtime/scripts/setup                       # once per source revision, into the user cache
.agents/skills/agent-runtime/scripts/setup --detach --hold PATH  # from a caller that must answer while it builds
.agents/skills/agent-runtime/scripts/agent-runtime <verb> --help # each verb's flags and defaults; --help alone lists the verbs
```

This package owns launch, account selection under the caller's policy, session identity, delivery, handoff and stop for one harness session. It holds no GitHub policy, issue classification, report format, personal task or fleet schedule. A caller supplies its intent and policy and reads typed results.

## Rules

- Start, read, hand work to and stop a session through `launch`, `inspect`, `deliver` and `stop`.
- For a standalone launch with `AGENT_RUNTIME_HOST=hc`, read [Herdr host setup](README.md#herdr-host-setup) for the required guarded entry.
- Write no harness flag, process classifier or stop sequence of your own.
- Use `agent-runtime unattended-words --harness <claude|codex|copilot|pi>` for the common launch settings and the arguments that disable the question tool.
  - Add `--controller` when hand-starting a controller.
  - The query starts no session. The JSON reply's `result.words` is an ordered array with one string per argument.
  - Apply each entry in `result.env` to the child process environment. An older runtime may omit this map.
  - Supply model, account, session and permission options separately. For Copilot, `copilot-context-words` reads the context tier for a specific home and model.
- The reply:
  - Every verb prints one JSON reply on stdout, except `session model`, `process lead`, which becomes its program, and `accounts pick --env`.
  - Each exception's `--help` states its output.
  - A reply's `protocol` is `agent-runtime-v1`.
  - `ok` is true with a `result`, or false with a `refusal` of `key`, `fields` and `text`.
  - A refusal also prints `agent-runtime: <key> field=value ...` on stderr and exits 1.
  - A malformed command line prints `agent-runtime: usage` and exits 2.
  - Route on the key, never the text.
  - Refuse a reply whose protocol you do not know.
- An effect:
  - An effect reports one outcome: `not-started`, `confirmed`, `failed` or `unconfirmed`.
  - Reconcile an `unconfirmed` effect before you ask for the same effect again.
  - For `deliver` without `--transport`, run `deliver --no-paste` with the same text and the reply's `turns_before` as `--turns-before`.
  - A `deliver --transport` paste answers `pasted`, and nothing on this machine confirms it.
  - Confirm a `--transport` paste's turn on the remote side before you paste again.
- Use `deliver --force` only for a tmux probe. Workflows use the screen check.
- Stop a session with `stop`, by its recorded identity.
- Never stop a session by process name or by a pid alone.
- The launch intent:
  - `launch --intent` reads a JSON object whose members are the fields of `LaunchIntent` in `runtime/src/launch.rs`.
  - `grants` takes the fields of `Grants` in `runtime/src/confine.rs`.
  - `launch` ignores a member it does not know.
  - An optional member the intent omits takes its default.
  - `launch` refuses an intent that lacks a required member, such as `harness`, `cwd` or `grants.file`, with `json-invalid` before anything starts.
  - That refusal writes no launch record.
- The launch record:
  - `launch` writes the launch record.
  - `inspect` heals it as the harness comes up.
  - Pass the same file to every later verb.
- A worker that runs outside an orch lane:
  - Charge it to its account: start it with `agent-runtime process lead --worker <name> --account <config dir> -- <program>`.
  - The runtime places the record in the account records' `workers` folder. `process group --worker <name>` and `process stop --worker <name>` read it.
  - `<name>` is one path component with no leading `.`.
  - `process stop --worker <name>` removes the record once the stop reads the group stopped or already gone.
  - A group still live after the grace refuses `group-live`, and one the stop could not read refuses `stop-unreadable`. Each keeps the record.
  - `process stop --file` never removes its record.

## Confinement

A launch intent that names `grants` runs the harness inside a kernel boundary. On Linux the runtime runs it under `bwrap`:

- The wrapper mounts named system folders and starts with an empty, read-only home. Named grants make the lane's tools and files visible. The wrapper gives the lane its own `/tmp` and `/dev`.
- Each wrapper has its own Linux user namespace and shares the host's PID namespace.
- The wrapper shares the network. The lane can still reach the home network, local network services and Linux abstract sockets. The `network` member closes the computer's own addresses and abstract sockets.
- Every process the harness starts runs inside too.
- A controller's intent names no grants, so a controller runs unconfined.

The wrapper applies each `Grants` member only as the intent spells it:

- `readable`: each path is bound read-only before the writable mounts. A writable worktree inside a readable main checkout stays writable.
- `writable`: each path is bound back writable. The home mount itself stays read-only.
- `read_only`: each path is bound read-only after the writable binds, so it stays read-only inside a writable path.
- A named input that is missing stops the launch and identifies the path.
- `runtime_dir`: the wrapper makes a private view of the named runtime folder. The launch must name an input to expose it there.
- `seats`: the account paths the launch records.
- `seat_mounts`: ordered source and destination binds, each with an explicit read-only or writable mode. The wrapper applies them after the ordinary writable and read-only paths.
- `copilot_token`: a `program` and a Copilot seat `home`. When starting Copilot CLI, the launcher runs `program copilot-token --home <home>` outside the wrapper and passes its output to Copilot as `COPILOT_GITHUB_TOKEN`. A failed or empty read stops the launch with `copilot-token-unread`. The launch also passes `--secret-env-vars=COPILOT_GITHUB_TOKEN`, so Copilot keeps the token out of the shell commands and MCP servers it starts.
- `network`: a `launcher` and an optional `port`. The launcher makes a network of the lane's own and `pasta`, from the package `passt`, joins it to the computer's. `launcher` is the absolute path of a program that passes its arguments to `run_with_shared_sqlite` in `runtime/src/confine.rs`, as `orch-runtime` does. See [Closed network](#closed-network).
- `Grants` in `runtime/src/confine.rs` names the other members.

The launcher checks each mount:

- A start whose grants name a `launcher` runs under that program. The program opens each mount source without following a link and compares it with what stands in the view before the harness runs. It builds the view up to three times and then refuses with `grant-mount-changed`.
- `launcher.links` names the folder of the link records. A mount source passes a link at the top of a folder that an earlier start gave a worker to write only as the folder's record has it. A link deeper in that folder that no record holds passes when the whole path ends in the folder or in a folder of `launcher.links.readable`. Any other link there refuses with `grant-link-changed`. So does a recorded link that Codex, Pi or Git runs code or reads instructions from, when it is gone or a file or a folder stands in its place. So does a recorded link at `.env.local`, the checkout's private settings file, when a file stands in its place. `changed=` names every entry of the folder that differs from its record. The command in `fix=` accepts what stands at the top of the folder. A start does not record a link that the record of a folder around it refuses. Where a folder around it has a record too, and for a deeper link, `fix=` names no command: name the real path, or put the recorded link back.
- The launcher stays as the parent of Bubblewrap until the session ends.

For Codex, the launcher puts the targets of linked settings, instructions, hooks, rules and skills in `seat_mounts` as read-only binds. A private launch home's alias of its account's ordinary skills directory keeps its existing access. A linked state directory uses a writable bind of the directory itself. A state file linked into another Codex account uses a writable file bind. For a SQLite database outside an existing writable directory, the launcher holds a shared database lock until Bubblewrap exits and binds the database, WAL and SHM separately. The shared database must already use WAL mode. Orch refuses a launch with `linked-seat` where a link cannot be granted the required access.

When a launch runs unconfined:

- Copilot CLI runs unconfined unless its grants name `copilot_token`.
- A launch whose grants name an `unconfined` cause runs unconfined under it.
- Every harness runs unconfined on a host other than Linux.
- The launch record names the answer and its cause.
- On Linux, `AGENT_RUNTIME_UNCONFINED_START` in the user's own settings makes `launch` and orch's local start refuse with `launch-unconfined` instead: [README § Refuse unprotected starts](README.md#refuse-unprotected-starts).
- A launch whose grants name `network` never runs unconfined. It refuses with `closed-network-unconfined` and the cause.

Check the answer after a launch that must run confined:

- A misspelled top-level `grants` member launches the harness unconfined, with no refusal.
- Read the record's `confinement`.
- Its `state` is `confined`, or `unconfined` with a `cause`.
- A record with no `confinement` comes from an intent that named no grants.
- `confined` says only that the wrapper runs.
- An optional member inside `grants` that is omitted or misspelled is ignored, and the record still reads `confined`.
- The record's `command_line` shows the binds the wrapper applies.

An account seat:

- A confined Claude Code worker shares its own project transcript directory and reads its own `.claude.json` for onboarding and worktree trust. Orch sets Claude's project-folder variable to a key for the physical checkout, using the variable available from Claude Code 2.1.234. Shell snapshots and memory belong to the lane's view. The host's account renewal pass updates the sign-in file the lane reads.
- A confined Copilot CLI worker sees `config.json` read-only and gets a private copy of `settings.json` and a private `logs/` directory. It shares `session-state/<session-id>/` with the host and sees that session's `lane-status/` directory at `$COPILOT_HOME/lane-status`.
- For Codex, the whole home goes in `writable`. `Harness::home_writes` names the code entries that orch lists in `read_only` with the seat's settings file.
- For a local confined Pi worker, see [Pi confinement](#pi-confinement) for sign-in and session requirements.
- A Pi worker also takes the ordinary grants for the account it bills.
- A confined local worker can read its own sign-in and no other account's. It cannot run a `second-opinion` review. The overseer can run one outside the worker.

Inside the boundary:

- `AGENT_RUNTIME_CONFINED` is `1`.
- `AGENT_RUNTIME_GRANTS` names the read-only grants file.
- Read that file before you write outside the working tree: the kernel refuses a write outside the grants.
- A home path reads as missing if the grants file does not name it. Send the path to your overseer by lane mail and continue the work you can do within the grants.

### Closed network

With `network` in the grants:

- A connection to the computer's `127.0.0.1`, `::1` or abstract sockets fails. The gateway address leads to the gateway, never to the computer.
- The internet, the home network and the tailnet stay reachable.
- The lane copies the addresses of the computer's default-route interface. In the lane, a connection to one of them leads to the lane itself. A program that listens on all addresses of the computer stays reachable only at the computer's other addresses, such as its tailnet address.
- The lane's `/etc/resolv.conf` names one resolver, `169.254.1.1`. `pasta` passes its queries to the computer's first resolver.
- `port` opens that TCP port of the computer's `127.0.0.1` into the lane for one launch. The setups that run before the harness do not open it.
- The lane keeps the computer's process numbers. It can see your processes and stop those of your user.
- `pasta` ends when the lane ends. A detached job that outlives the lane has no network.
- A network that cannot be made stops the launch before Bubblewrap starts, with `closed-network-unavailable`, the cause and the fix.

### Pi confinement

- A local confined Pi worker uses a read-only sign-in view with API keys and the selected subscription provider's short-lived bearer.
- The host renews subscription sign-ins for OpenAI Codex and GitHub Copilot only. For any other selected subscription provider, the launch refuses with `pi-host-oauth-provider-unsupported` and names the provider. Configure an API key for that provider in Pi.
- To read that sign-in, the host starts Pi on a private folder, so this step runs no command from the account's Pi folder. A launch that names a model that `models.json` adds for OpenAI Codex or GitHub Copilot refuses with `pi-host-model-unavailable`. Name a model that Pi has without that file. The worker also ignores an endpoint that `models.json` sets for these two providers. It still uses the headers and the model overrides in that file.
- A launch that names no model while a subscription sign-in is stored refuses with `pi-host-model-unnamed`. Name a model as `provider/id`.
- The host and worker share the launch's recorded native session directory.

## Build and run

- `scripts/agent-runtime` runs the binary built from the sources beside it.
- On a cache miss on Linux x86_64, the wrapper uses `gh` to look for this key's published build. It verifies the publication and checksum before installing the executable in the cache.
- If the fetch cannot supply a binary and cargo is available, the wrapper prints `agent-runtime: setup-building key=<key> run=<path to scripts/setup>` on stderr, runs `scripts/setup` with its lines on stderr, then answers. A failed build exits 69 with the setup's refusal as the last stderr line.
- If the binary is still missing and cargo is unavailable, the wrapper prints `agent-runtime: setup-required key=<key> run=<path to scripts/setup>` on stderr and exits 69.
- A caller that must answer before a build could end, such as a harness hook, reads the key and the cache through `scripts/lib/key.sh` first. Where the binary is absent it runs `setup --detach` instead of the wrapper.
- `setup --help` states every answer and cause of `setup` and `setup --detach`.
- `setup --runtime DIR --name NAME` builds another skill's runtime crate that depends on this one.
- That skill's wrapper computes the key through `scripts/lib/key.sh`.
- orch's `scripts/setup` and `scripts/orch-runtime` are that pair.

## Reading routes

- A person installing or choosing the package: [README.md](README.md).
- A maintainer building, testing or probing it: the package's `DEVELOPMENT.md` in the catalog.
