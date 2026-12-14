# D041: An outside-reach red re-arms the same kendex head once

[← Decision Index](INDEX.md)

**Date**: 2026-12-14

**Status**: Active

**Research**: [KEN-6556](https://linear.app/vanillagreen/issue/KEN-6556); the owner's delegate's note 1797231218-3850296-9028 of 2026-12-14

**Supersedes**: [D027](D027-merge-queue-proves-every-change.md) in part, its red-head re-entry.

**Decision**: kendex follows the shared re-queue rule without narrowing it. A red merge-group run whose reach verdict, from [`tools/ci-reach`](../../tools/ci-reach), places every failed check outside the change re-arms the same head once. A second such run at that head hands the change back to the overseer. A run the verdict reads as within the change, or leaves unread, still re-arms only a new head, or hands back where ci-fix leaves the head unchanged.

**Why**: The reach verdict shows that the change's own selection does not run the failed check. The cause lies outside the change: another entry in the group, a flake or the base. A new head pushed for it costs an overseer round and a wait for a head the change does not need. One retry bounds the cost of a wrong verdict.

**Rejected**: D027's new-head-only re-entry after every red run. An unchanged red head repeats a known failure only when the failure is within the change.

**Revisit when**: A same-head retry after an outside verdict seldom passes, or the reach verdict places outside a failure the change causes.
