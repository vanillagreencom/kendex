# D029: The repository owner merges a CI-input repair under a one-head bypass

[← Decision Index](INDEX.md)

**Date**: 2026-10-17

**Status**: Active (landing app bypass → D033)

**Research**: [KEN-4249](https://linear.app/vanillagreen/issue/KEN-4249); fleet's D095 ([FLT-1355](https://linear.app/vanillagreen/issue/FLT-1355)), the organization rule that removed every app bypass from the organization's rulesets

**Supersedes**: [D016](D016-merge-route-reads-bypass.md) in part, the gate repair; [D018](D018-platform-review-requirements.md) in part, the overseer app's emergency merge; [D027](D027-merge-queue-proves-every-change.md) in part, the bypass actors

**Decision**: This decision removed bypass actors from kendex's required-checks and merge-queue rulesets and from the github-repository-settings standard for those rulesets. [D033](D033-landing-app-proved-commit.md) adds the proved-commit exception. The overseer app has no emergency merge. Use the repair route when a merge group cannot pass because it reads a broken CI input from the default branch. The inputs are the classifier checkout, lane declaration, aggregate's needs and change-class action. The overseer asks the repository owner or the owner's delegate by mailbox and names the broken input and the repair pull request. That person adds their own credential as a bypass on both rulesets through the API and reads both back. They merge that one repair head with `gh pr merge <N> --admin --match-head-commit <SHA>`, remove both bypasses, read both rulesets back again and record the addition and removal on the repair work item. No lane runs a raw `--admin` merge and no app token gains this repair route. [D016](D016-merge-route-reads-bypass.md)'s prohibition on a lane's raw admin merge still applies without exception.

**Why**: `pr-merge` never takes `--admin` for a queue-only change, whatever bypass a ruleset lists, and every kendex change is queue-only under D027, so a restored lanes-app queue bypass is never used. A repair whose broken input also fails its own required check is refused by the required-checks ruleset too. A person's own bypass on both rulesets, held for one head and read back when added and removed, is the smallest grant that merges the repair.

**Rejected**: Restoring the lanes app's merge-queue bypass for the repair: `pr-merge` sends the queue-only repair to the queue, and the required-checks ruleset still refuses a repair that fails its own check. A standing overseer-app bypass: the organization rule removed it.

**Revisit when**: `pr-merge` gains a route that merges a queue-only change past a broken merge group, or the organization's rulesets admit an app bypass again.
