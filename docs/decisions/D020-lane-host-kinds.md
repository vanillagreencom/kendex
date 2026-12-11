# D020: Lane hosts are host kinds that declare capabilities, and the account judge spends the allowance that expires first

[← Decision Index](INDEX.md)

**Date**: 2026-10-02

**Status**: Active (room ranking → D040)

**Research**: KEN-2589; the research report is attached to that issue and the design to KEN-2609

**Decision**: A lane runs on a `local`, `ssh`, `claude-cloud` or `codex-cloud` host kind. A managed cloud supplies a kind and does not satisfy the lane-host provider protocol. The provider's `capabilities` verb (`orch-runtime host capabilities`) prints one line declaring the kind's capabilities from a closed set. Callers act only on those declarations, regardless of the host or provider name. The runtime's `launch-lane` operation is the only launcher, the fleet lane record is the only record and `agent-runtime accounts pick` is the only account judge. Spend a grant that expires without refilling first, then a refilling window, then a balance without expiry. Rank each seat by its room and reserve none for its controller. The order key for a room row in [agent-runtime's account judge](../../skills/agent-runtime/runtime/src/accounts/mod.rs) (`pick`) owns the order.

**Why**: A cloud branch inside the lane launch beside the provider route would be a second launcher with its own copy of each rule. A tagged capability value lets each caller match exhaustively, where probing an exit status cannot tell an absent verb from a fault. Unspent room in a refilling window comes back at its reset; an expiring grant is lost whole.

**Rejected**: A managed cloud as a lane-host provider: it offers no SSH target, worktree path or file verbs, which the provider protocol needs.

**Revisit when**: A managed cloud offers SSH or file access into a session, a provider documents a status or stop interface for its sessions, or an allowance appears that both expires and refills.
