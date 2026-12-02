# D015: A Copilot CLI session is measured by a kendex extension on its usage events, against the limit Copilot compacts at

[← Decision Index](INDEX.md)

**Date**: 2026-09-28

**Status**: Active

**Research**: KEN-2033; the Copilot CLI context research is attached to that issue

**Decision**: Apply the shared context-handoff rule to a Copilot CLI lane or overseer. The agent-runtime extension `copilot-lane-context.mjs` reads the session's own `session.usage_info` events and sends them to `lane-mail-check usage`. Use the limit Copilot compacts at as capacity so the handoff lands before compaction. agent-runtime refuses a Copilot fleet launch that cannot run the extension. It allows the account's status-line reader as the fallback only when the operator switched extensions off. The `preCompact` hook flags automatic compaction as a backstop. The next turn end refuses to continue until the handoff record stands. A relaunch after handoff starts a fresh session.

**Why**: Copilot cannot turn off automatic compaction. No hook payload carries a token count. The SDK's usage event is the one documented source of the counts and fires on every model call. The capacity is the SDK's documented default compaction threshold. Each guard enforces a part of the rule that Copilot cannot hold itself.

**Rejected**: The status-line command as the primary reader: a display command on its own interval. The session file's usage checkpoints: too sparse to judge a turn end on. `preCompact` alone as the mark: a notification at the compaction, so the handoff would always follow one self-compaction.

**Revisit when**: Copilot CLI gains a switch that turns automatic compaction off, a usage field that names the compaction limit, or takes extensions out of the experimental set.
