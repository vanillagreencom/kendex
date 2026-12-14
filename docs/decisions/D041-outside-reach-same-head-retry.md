# D041: An outside-reach red re-arms the same kendex head once

[← Decision Index](INDEX.md)

**Date**: 2026-12-14

**Status**: Active

**Research**: [KEN-6556](https://linear.app/vanillagreen/issue/KEN-6556); the owner's delegate's note 1797231218-3850296-9028 of 2026-12-14

**Supersedes**: [D027](D027-merge-queue-proves-every-change.md) in part, its red-head re-entry.

**Decision**: kendex applies [§ Re-queue rule](../../skills/orch/references/merge-contracts.md#re-queue-rule) as written, with no kendex narrowing. [`tools/ci-reach`](../../tools/ci-reach) is the reach command `queue-watch` runs on an ejection (`QUEUE_WAIT_REACH_CMD` in `kendex.settings.toml`). The rule sets when the same head re-arms and when the change hands back.

**Why**: `queue-watch` reads `reach: outside` where `tools/ci-reach` finds that the change's own selection runs none of the failed checks. That is a selection fact, not a cause, and triage at a hand-back assigns the cause. Requiring a new head after such a run costs an overseer round and a wait for a head the change may not need. The rule's one same-head retry bounds the cost of a wrong verdict.

**Rejected**: D027's new-head-only re-entry after every red run. After an `outside` verdict the change's own selection does not run the failed check, so a new head need not change the failing job's input.

**Revisit when**: A same-head retry after an outside verdict seldom passes, or the reach verdict places outside a failure the change causes.
