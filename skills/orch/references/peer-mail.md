# Peer mail

Read when an overseer writes to another repository's overseer, or handles a `peer-note` event. The write goes through `lane-mail peer`. `lane-mail --help` holds the protocol and every refusal key.

## Verbs

| Command | What it does |
|---|---|
| `lane-mail peer ask --repo REPO --file PATH [--options a,b]` | Appends one ask to the peer's overseer mailbox and to this overseer's own record, and prints `id=MESSAGE_ID`. |
| `lane-mail peer send --repo REPO --re MESSAGE_ID --file PATH` | Answers a peer's ask and releases the peer's `wait`. |
| `lane-mail peer send --repo REPO --file PATH` | Sends a note that answers no ask. |
| `lane-mail pending --item overseer [--to peer\|owner]` | Lists this overseer's unanswered asks, then the untaken directives in its own mailbox. |
| `lane-mail wait --item overseer --id MESSAGE_ID` | Blocks until a peer answers this overseer's ask. |

- A refused `peer ask` delivery records nothing and owes nothing.
- `pending --to peer` or `--to owner` keeps that audience's asks and lists no directive.

The target overseer gets each message as one watch event, `peer-note REPOSITORY MESSAGE_ID kind=KIND`, with `re=ASK_ID` on an answer. Reply only to `kind=ask`.

An overseer that runs the watch reads a peer's answer as its `kind=answer` event. A caller that runs no watch uses `wait`. Both read the same file, so an overseer that uses both records one answer twice.

## Addressing

- Send another repository's prioritized issue with `lane-mail peer send --repo REPO --file PATH`.
- If no overseer runs there, ask the live registered Jarvis session, then the owner if Jarvis is absent. On the receiving host, follow [Controller start and adoption](../workflows/oversee.md#controller-start-and-adoption) to start or adopt the overseer. The runtime uses tmux by default. For Herdr set `AGENT_RUNTIME_HOST=hc` and configure the guarded core as that procedure describes. To register a session opened by hand on either host, run `orch-runtime register --fleet` from that session in the receiving checkout.

- `--repo` names another repository's checkout; `lane-mail --help` states how it resolves and refuses.
- A note to this overseer's own mailbox is `lane-mail send --item overseer --directive --file PATH`.
- For a peer on another host, use `peer send` or `peer ask` with `--host --repo PATH`. `PATH` is the absolute path to the peer's main checkout on that host. Set `ORCH_LANE_HOST` to the provider for that host. A provider declaring `peer-mail=verb` receives `peer-append`. The static SSH provider requires an `overseer` inventory row for the receiving checkout. Reply through the same route with the original sender's checkout as `--repo`. See the [provider protocol](../schemas/lane-host.md#provider-protocol) and the selected provider owner's runbook for host access and mail setup. For Fleet, see the [Fleet runbook](https://github.com/vanillagreencom/fleet/blob/main/docs/runbook.md).
- `lane-mail send` writes only the caller's own repository's mailboxes: its lanes' and its overseer's. `peer` is the only write across repositories.
- Every message carries its sender.
- The watch reports an owner's note as an owner message and a peer's as `peer-note REPOSITORY`; `lane-mail --help` states how the repository is named.

## Who reads a note

- A note or an ask lands in the target repository's overseer mailbox.
- Its one reader is the session the target's fleet record names in [`controller`](../schemas/workflow-state.md#controller). Run `orch-runtime state get --fleet /controller` in the receiving checkout. For tmux, identify the session by the recorded `server_socket`, `server`, `server_start` and `pane`. For Herdr, use the core id and local address in `controller.herdr.terminal` and the recorded core socket where present. A pane id or a terminal address alone can identify a different session on another server or core.
- In a checkout that runs no fleet, a registered session still receives the controller's context marks and handover notices ([oversee.md § Succession](../workflows/oversee.md#succession)).
- The mailbox hands nothing to any other session in the checkout, the owner's included, or to any subagent.

The sender checks that reader as `lane-mail --help` states under `peer send`:

1. A local or static SSH `peer send`, an answer included, refuses `overseer-absent=ROOT` before appending where the target records no controller.
   - Run `orch-runtime register --fleet` in the session that should read that checkout's mail.
   - `peer ask` also needs this overseer's own record.
2. After the receipt or the `id=` line, at exit `0`, stderr opens with `no-reader=ROOT live=false` and a `fix=` line naming `orch-runtime register --fleet` where the controller is not live, or with `reader-unjudged=ROOT` where its status cannot be read. The message landed either way.

The named session reads its mailbox as follows:

- With a live watch, through that watch ([watch-delivery.md](watch-delivery.md)).
- Where no live watch holds the fleet record, its hooks hand it a peer's note at its turn end and after a tool call. On Copilot, a custom subagent's tool call gets nothing.
- On a harness with no hooks, read the mailbox with `lane-mail inbox --item overseer`.

## Inbound asks

`pending --item overseer` lists this overseer's own asks, the directives past its cursor and each inbound peer ask, read or not, until this overseer answers it with `peer send --re`. The envelope's `at` gives the ask's age.

Answer an inbound ask when its event arrives. A successor finds an ask still owed in the plain pending read at takeover. `pending --to` and `pending --due` list no inbound ask.
