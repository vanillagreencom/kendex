# Jarvis

Jarvis turns your coding assistant into a personal assistant that carries out the work you hand it. It runs in Claude Code, Codex, Copilot CLI or Pi from a folder of its own, with or without a desktop app.

## Features

- One assistant that keeps running and handles tasks for you on your computer.
- Specialist agents for finance and tax, legal questions, research, audits, outreach and more, with the kendex install below.
- Asks before deleting, spending, making a commitment or sending in your name, unless your instructions grant that action.
- Checks each result before it reports a task as done.
- Keeps memories, rules and workflows that last between sessions.
- Picks up open work after a restart or a handover.
- Takes requests in your terminal, through [Slack](workflows/setup-slack.md) or by [voice in VGS](https://github.com/vanillagreencom/vgshell/blob/main/shell/plugins/vgs.jarvis/README.md#setup).
- Uses your mouse, keyboard and screen on Linux Wayland, including Hyprland, once you agree.
- Fills in forms and works in your accounts from its own browser profile.
- Reads reports from the agents in your other kendex projects and sends them the instructions you approve.
- Guides setup for [Linear](workflows/setup-linear.md), [GitHub](workflows/setup-github.md) and [fleet machines](workflows/setup-fleet-machine.md).
- Takes long work from Jarvis Voice on [another computer](#use-from-another-computer).
- Uses an optional [1Password broker](references/accounts-and-secrets.md#1password-broker) to access approved secrets.
- Runs skills you write yourself.

## Prerequisites

You need kendex, Git, Python 3.8 or newer, Bash, jq, tmux, a Linear workspace and a signed-in coding assistant. The continuing session keeps its open work in Linear.

Read [Initialize](references/home-layout.md#initialize) to choose a folder outside any existing project and answer the `kendex add` prompts. For Copilot CLI, complete [Copilot folder trust](references/home-layout.md#copilot-folder-trust) between installation and the first start.

## Install

### Claude Code

```sh
mkdir ~/jarvis && cd ~/jarvis && git init &&
kendex add vanillagreencom/kendex --bundle jarvis --harness claude &&
.agents/skills/jarvis/scripts/jarvis-session start --home . --harness claude &&
.agents/skills/jarvis/scripts/jarvis-session attach --home .
```

### Codex

```sh
mkdir ~/jarvis && cd ~/jarvis && git init &&
kendex add vanillagreencom/kendex --bundle jarvis --harness codex &&
.agents/skills/jarvis/scripts/jarvis-session start --home . --harness codex &&
.agents/skills/jarvis/scripts/jarvis-session attach --home .
```

### Copilot CLI

```sh
mkdir ~/jarvis && cd ~/jarvis && git init &&
kendex add vanillagreencom/kendex --bundle jarvis --harness copilot
```

#### First start after folder trust

```sh
cd ~/jarvis &&
.agents/skills/jarvis/scripts/jarvis-session start --home . --harness copilot &&
.agents/skills/jarvis/scripts/jarvis-session attach --home .
```

### Pi

```sh
mkdir ~/jarvis && cd ~/jarvis && git init &&
kendex add vanillagreencom/kendex --bundle jarvis --harness pi &&
.agents/skills/jarvis/scripts/jarvis-session start --home . --harness pi &&
.agents/skills/jarvis/scripts/jarvis-session attach --home .
```

## How it works

Give Jarvis requests in its terminal, through Slack or by voice. Keep your Jarvis home in a private Git repository of its own. Committed files travel with the repository. Scratch files and secrets stay on each computer.

| Your question | Read |
|---|---|
| How does a request get finished? | [Tasks](documentation/HIW-tasks.md) |
| How does Jarvis work with other agents? | [Delegation](documentation/HIW-delegation.md) |
| How does work continue after a restart or handover? | [Sessions](documentation/HIW-sessions.md) |
| What does Jarvis remember? | [Memory](documentation/HIW-memory.md) |
| How do requests and decisions reach Jarvis? | [Messages](documentation/HIW-messages.md) |
| What happens when a result needs another check? | [Checks](documentation/HIW-checks.md) |
| How does Jarvis use my computer and accounts? | [Tools](documentation/HIW-tools.md) |
| What belongs in my Jarvis home? | [Home](documentation/HIW-home.md) |

## Customize

Your own files sit in the Jarvis home beside the package, and package updates leave them as they are. The [home layout](references/home-layout.md) lists every file and whether Git keeps it.

- `AGENTS.md` holds your standing instructions: who decides what, and which work Jarvis may do without asking.
- Before adding an agent or skill or changing an installed agent, read [Personal additions](references/home-contract.md#personal-additions) for the checks to run before editing. Follow its refresh and readback steps after editing.
- `skills/NAME/` holds skills you write. To add one:
  1. Create `skills/my-task/SKILL.md` with a frontmatter `name: my-task` and a `description` that says when to read it, then the instructions below it.
  2. In your home's `kendex.toml`, declare `[sources."."]` with `path = "."`.
  3. List the skill under `[skills.my-task]` with `source = "."`.
- To add your own agent, give `agents/NAME.md` a frontmatter `name` and `description`, followed by its scope and instructions. Reuse the home source above and declare `[agents.NAME]` with `source = "."`.
- `memory/` holds facts and preferences under [Memory](references/memory.md). Keep secrets in a password manager, never in memory.
- Ask Jarvis to remember a fact or establish a workstream through [Personal additions](references/home-contract.md#personal-additions). Workstream notes keep the goal, scope, owner and tracker links; tasks and waiting conditions stay in the tracker.
- `kendex.settings.toml` holds shared settings under `[env]`, such as the report cadence, quiet hours, time zone and report folder. The [settings example](kendex.settings.toml.example) lists them.
- `.env.local` holds secrets and settings for one computer only. Its values override `kendex.settings.toml`.

## Use from another computer

Jarvis Voice is the VGS voice session. To use it on a second computer, set up a Jarvis satellite. The computer that runs the main Jarvis session is Jarvis main.

1. Clone the Jarvis home's private repository onto the computer.
2. In the clone, run `kendex guard install` to turn on the commit checks.
3. In the clone, run `.agents/skills/jarvis/scripts/jarvis-session main-host --home . --set DEST:/path/to/main/home`, where `DEST` is the SSH destination of Jarvis main and the path is its Jarvis home. Follow [Main and satellites](references/agent-reach.md#main-and-satellites) for where to keep this setting and when to leave it empty.
4. Move the secrets this computer needs under [Secret transfer](references/accounts-and-secrets.md#secret-transfer).
5. On Linux with systemd, stop any [session-owned watch loop](workflows/session.md#control-host-events) for this home. In the clone, run `.agents/skills/jarvis/scripts/watch-loop install --home .` as the satellite user. The watch loop runs at boot and after logout. It uses the satellite user's SSH configuration to reach Jarvis main.

The satellite handles voice, the local console, windows, apps, files, the screen and sign-ins on that computer. It forwards work that needs accounts, the fleet, the home repository or anything outside that computer to Jarvis main. Forwarded requests and answers appear in your Slack channel. Set `JARVIS_FORWARD_CONFIRM` to `on` to have it ask you first. The [settings example](kendex.settings.toml.example) says when to use it.

- Do not commit or push the Jarvis home from a satellite.

## Update

Run `kendex refresh` in your Jarvis home. With a satellite, update Jarvis main first, then each satellite. An older Jarvis main acts on nothing in a forward that a newer satellite sends without asking, while the satellite reports it delivered. Until Jarvis main is updated, set `JARVIS_FORWARD_CONFIRM` to `on` on each satellite.

`kendex refresh` updates package files on disk and restarts no unit. It preserves your instructions, own skills, memory and handoffs. Opening the home in VGS only checks the installed package and starting files. VGS Setup offers an explicit **Update** action when a package update is available there.

After a watch loop starts once with automatic replacement, it checks for compatible updates at the start of each pass. It switches after any in-flight controller recovery finishes and keeps its event log and batch state. The loop records `EVENT watch-replaced` with the old and new code keys.

The first refresh that installs automatic replacement requires one start with the new code. If an older loop is still running, use `systemctl --user restart jarvis-watch.service` for the satellite service or follow [Control-host events](workflows/session.md#control-host-events) to stop and start a session-owned watch.

- If the [satellite watch service](references/control-host-events.md#satellite) template changed, rerun `.agents/skills/jarvis/scripts/watch-loop install --home .` from the same environment you use for forwarding. The installer writes the unit, reloads systemd and restarts the service.
- For a [1Password broker](references/accounts-and-secrets.md#1password-broker) that runs this home's `op-broker`, wait for its clients to finish. For a user service, run `systemctl --user restart` with the broker's unit name. For a manually started broker, stop it and start it again with its existing settings. Check for `state=ready` before sending requests.

## Uninstall

1. Turn off each start at login:
   - If VGS starts Jarvis when you log in, turn off **Start Jarvis at boot**.
   - Remove any login entry of your own that runs `jarvis-session start --origin boot`.
2. Stop the watch loop for this home.
   - If you installed the standing satellite service for this home, run `systemctl --user disable --now jarvis-watch.service`.
   - For a session-owned loop, follow the stop procedure in [Control-host events](workflows/session.md#control-host-events).
3. Stop the session with `.agents/skills/jarvis/scripts/jarvis-session stop --home .` from your Jarvis home.
   - Run `.agents/skills/jarvis/scripts/jarvis-session status --home .` until it reads `stopped` or `off` before removing anything.
   - If it reads `blocked` or `failed`, stop and report.
4. Stop and disable each service you set up that runs a script from this home's `.agents/skills/`, such as the 1Password broker.
5. Release the Slack relay:
   - If the Slack relay on this computer also serves other checkouts, run `.agents/skills/slack/scripts/slack install` again from one of them, with one `--root` for each remaining checkout.
   - If this home is its only checkout, run `systemctl --user disable --now slack-listen.service` and delete `~/.config/systemd/user/slack-listen.service`.
6. Run `kendex remove jarvis --sweep` to remove the package and the packages only it needed. kendex turns off the commit checks before it removes commit-guards.
7. Delete this home's local state on each computer.
   - Its session record and queued forwards are in `~/.local/state/kendex/jarvis/KEY/`, where `KEY` is what `python3 -c 'import hashlib, os; print(hashlib.sha256(os.fsencode(os.path.realpath("."))).hexdigest())'` prints in the Jarvis home.
   - Its event log is in `JARVIS_LOG_DIR`, by default `~/.local/state/jarvis/`.
   - Delete only that `KEY` folder, and the log folder only when no other Jarvis home uses it.
8. Keep the Jarvis home to start again later, or delete it. Deleting it deletes your instructions, memory and handoffs, apart from any copy in its remote.

## Licence

MIT.
