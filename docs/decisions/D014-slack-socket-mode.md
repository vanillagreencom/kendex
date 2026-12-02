# D014: The Slack relay receives owner messages over one Socket Mode connection per machine

[← Decision Index](INDEX.md)

**Date**: 2026-09-29

**Status**: Active (hosted transport and topology → D032)

**Research**: [KEN-2082](https://linear.app/vanillagreen/issue/KEN-2082/slack-the-relay-receives-owner-messages-over-socket-mode-instead-of)

**Refines**: [D009](D009-slack-relay.md), replacing its polling and its one-relay-per-person topology

**Decision**: `slack listen` opens one Socket Mode connection with `SLACK_APP_TOKEN`. Its loop acknowledges each envelope as soon as it reads it, before delivery, then sends each message event through `lane-mail`. On each connect and reconnect it reads history to deliver missed messages. One relay process and connection serve every checkout on a machine, route events by channel and use that machine's own Slack app. [D032](D032-slack-inbound-queue.md) adds hosted delivery. Live owner replies route under their parent at any age. The [journal schema](../../skills/slack/schemas/journal.md#parent-pointers) owns the parent fields. The package implements its small RFC 6455 client in [websocket.py](../../skills/slack/scripts/lib/websocket.py).

**Why**: The owner requires each message to reach and wake a session at once, and a poll waits up to its interval. Slack sends each payload to one of an app's open connections, so one connection per app on one machine is the only topology in which every event reaches the relay that can write its mailbox. Acknowledging before delivery keeps a slow download from making Slack resend the envelope. An age limit on replies dropped an owner's answer in an ongoing conversation.

**Rejected**: A shorter poll interval: still a wait, and it spends a shared allowance. The `websocket-client` package or the Slack SDK: a dependency and a package manager on the control VM for a handshake one small module holds. The Events API over HTTP: a public URL and a server on the control VM.

**Revisit when**: Slack retires Socket Mode or the `message.groups` event, one machine needs more relays than one app serves, or the catalog admits a dependency manager.
