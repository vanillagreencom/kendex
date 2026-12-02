# D019: An overseer's succession walks the stated preference, whatever harness the caller runs on

[← Decision Index](INDEX.md)

**Date**: 2026-10-02

**Status**: Active (unmeasured-account exception → D037)

**Research**: KEN-2490; the evidence read for this record is a comment on that issue

**Decision**: `AGENT_RUNTIME_CONTROLLER_PREFERENCE` sets the same order for every caller harness and puts the caller entry last. Scripts use that order for all harnesses. A consumer that wants a Copilot overseer to stay on Copilot puts a `copilot:<model>:<effort>` entry first. When a successor changes harness, report it on stdout and in one fleet-log row. A Copilot account is one monthly credit pool. The preference walk in [walk.rs](../../skills/agent-runtime/runtime/src/accounts/walk.rs) sends every entry to `agent-runtime accounts pick` to judge account room. For Copilot it judges the monthly pool. An unreadable judge keeps no account. Outside the exception below, the caller's account can stay only when the judge reports `has-room` at the context mark or at a death. It stays excluded at a headroom, rate or qualifying mark or a wall. An unmeasured pool cannot establish room. This record's original exception kept the caller's unmeasured account at the context mark when an entry for the caller's harness found no account with room. The answer and one fleet-log row named it `kept_unmeasured`. [D037](D037-unmeasured-successor-fallback.md) now governs that exception. Confirm a Copilot successor with its native session identity, a delivered brief recorded as `user.message` and the lead model's first response in `events.jsonl`, and its pane after that response. Confirmation requires no overseer context record from `session.usage_info`. Every refusal of a live succession writes one fleet-log row and one owner notice.

**Why**: The preference is the owner's model order; a harness-first rule would override it for every harness and put a model order into the scripts. agent-runtime's account judge is the one judge of account room for every entry alike; at the context mark the account is not the problem, since the successor spends the pool the caller already spends, so refusing on an unmeasured caller account protects none and leaves a person to hand over by hand. A refusal that only prints to stderr reaches nobody when the overseer is unattended.

**Rejected**: The caller's own harness first: overrides the owner's ladder. The preference filtered to the caller's harness: removes the cross-harness move at a wall, which is how a one-account Copilot fleet still finds a successor.

**Revisit when**: The owner rules that harness continuity outranks the preference ladder, or Copilot changes or removes `session.usage_info`.
