# D016: The merge route reads the queue bypass and takes --admin itself; a repository names its own queue paths

[← Decision Index](INDEX.md)

**Date**: 2026-09-29

**Status**: Active (queue paths → D028, gate repair → D029)

**Research**: [KEN-2069](https://linear.app/vanillagreen/issue/KEN-2069/pr-merge-the-merge-route-reads-whether-the-token-can-bypass-the-queue)

**Supersedes**: [D003](D003-one-merge-path.md) in part, the gate-repair break-glass; [D013](D013-admin-merge-green-prs.md) in part, the by-hand merge

**Decision**: `pr-merge` uses the merge token to read the base branch's rulesets, each ruleset's `current_user_can_bypass`, and classic protection. To choose `--admin`, it must prove that the queue is the only thing the token would bypass. Every ruleset holding `merge_queue` must hold only that rule and allow bypass. Every other ruleset must answer `never`. The base queue must be empty, a direct merge method must be allowed and the change must be outside the queue-only class. Bind an admin merge to the verified head. Every other answer selects `--auto` without `--admin`. Report the route and cause on one `merge-route:` line. This record originally read `HARNESS_CI_QUEUE_PATHS` from the base commit's settings and treated every change as queue-only when the repository left the key unset. It originally assigned a gate repair to the overseer app's pull-request-mode bypass on the checks and queue rulesets. [D028](D028-queue-only-consumer-default.md) now governs queue paths, and [D029](D029-owner-merges-ci-input-repair.md) governs gate repair. A lane has no gate-repair bypass.

**Why**: GitHub answers the bypass question per caller and per ruleset, so the route asks GitHub instead of a brief or a setting. `--admin` skips every rule the token may bypass, so the route proves the queue is all it would skip. A direct push to the base invalidates every queued group, so the route requires an empty queue. An unlisted CI input must never merge without a merge-group run, so an unnamed list refuses the admin route.

**Rejected**: Lanes running raw `gh pr merge --admin`: each brief judges the route and a queue-only change can be admin-merged by mistake. A per-repository setting that turns the route on: it restates the ruleset's bypass list and drifts from it. Arming every pull request at creation: GitHub queues it before the route is read.

**Revisit when**: The pull-request run runs every merge-group job for the touched paths, or GitHub reports a ruleset's bypass through the rules endpoint itself.
