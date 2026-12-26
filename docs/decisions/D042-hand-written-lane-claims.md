# D042: Declare CI lane inputs in hand-written claims

[← Decision Index](INDEX.md)

**Date**: 2026-12-26

**Status**: Active

**Research**: [KEN-6665](https://linear.app/vanillagreen/issue/KEN-6665) records the consumer replay and the decision by the owner's delegate. [KEN-6688](https://linear.app/vanillagreen/issue/KEN-6688) implements it.

**Supersedes**: [D033](D033-landing-app-proved-commit.md) in part, derived lane selection on rolling refresh pull requests. Reverses the workflow inference introduced by [KEN-5572](https://linear.app/vanillagreen/issue/KEN-5572).

**Decision**: Read CI lane inputs from the default branch's `.github/ci-lanes.conf`. An unclaimed path outside the docs set keeps ordinary lanes eligible under the existing waivers. A proved render selects the lanes that claim its paths. Keep the queue-only default and the aggregate's proof for each skip.

**Why**: The consumer replay found no savings that required workflow inference. Unread jobs made it run checks a proved render did not reach. Hand-written claims need maintenance when job inputs change, and an omitted input can let a needed check skip.

**Rejected**: Inferring inputs from workflows and their tools. When the reader could not follow jobs, its fallbacks kept lanes eligible even on proved renders.

**Revisit when**: Representative product changes show material CI savings that safe hand-written claims cannot match.
