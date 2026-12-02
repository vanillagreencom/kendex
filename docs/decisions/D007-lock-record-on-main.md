# D007: The install record is recorded on main after each merge, through one rolling pull request

[← Decision Index](INDEX.md)

**Date**: 2026-09-26

**Status**: Active (landing route → D033)

**Research**: [KEN-1877](https://linear.app/vanillagreen/issue/KEN-1877/lock-stacked-pull-requests-that-change-one-package-conflict-on-kendex)

**Refines**: [D001](D001-portable-lock.md), [D003](D003-one-merge-path.md)

**Decision**: Keep `.kendex-lock.json` out of pull-request re-recording. The only exception is a lock format change for which the branch's build cannot read the record on `main`. After each push to `main`, `.github/workflows/lock-record.yml` builds kendex from that tree and runs `tools/lock-record`. If `kendex verify --scope project` reports a stale record, the tool re-records it with `kendex refresh`. The original publication route commits it on `kendex/lock`, opens or updates that branch's one pull request and arms auto-merge with the lanes app's token. [D033](D033-landing-app-proved-commit.md) governs the landing route. Outside the default branch, `kendex check` leaves the committed record untouched. Every session-start hook runs `kendex check --quiet --report-only`, which writes no tracked file. kendex stays outside consumer refresh while its record depends on the kendex build that writes it.

**Why**: Two open pull requests changing the same package each rewrote the same lock rows. The first to merge ejected the others from the queue. The cost grew with the square of the number of open pull requests on a package. The record depends on the merged tree, so it can be current only when written after the merge. At the time of this decision the queue admitted no direct commit to `main`.

**Rejected**: Laying the lock out one entry per line so git merges it: the conflict is in the values, not the layout. A workflow committing straight to `main`: refused by the ruleset, and a bypass reopens the mixed merge path.

**Revisit when**: The rolling pull request stalls at the review gate, GitHub admits a workflow commit to a queue-protected branch without a bypass actor, or the record stops depending on the kendex build that writes it.
