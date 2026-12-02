# D013: A green pull request is admin-merged; the queue is kept for CI, ruleset-input and shared-harness changes

[← Decision Index](INDEX.md)

**Date**: 2026-09-28

**Status**: Superseded by D027

**Research**: [KEN-2023](https://linear.app/vanillagreen/issue/KEN-2023/parked-close-on-merge-keeps-an-item-open-when-it-owes-another-pr); [KEN-3082](https://linear.app/vanillagreen/issue/KEN-3082/admin-route-merges-skip-the-queues-macos-skill-shards) for the macOS shards

**Supersedes**: [D003](D003-one-merge-path.md) in part, its one merge path and its zero bypass actors

**Decision**: Use three rulesets on the default branch, all without a bypass for the owner's admin role. The organization ruleset holds deletion, non-fast-forward, pull-request and Copilot-review rules and has no bypass actor. The repository has a required-checks ruleset and a merge-queue ruleset. The latter holds only `merge_queue` and names the lanes app as its bypass actor. An admin merge skips only the queue. GitHub still requires the checks and every review thread to be green on the current head. Merge a green pull request with `--admin` unless the change takes the queue. The harness-ci classifier selects the queue from the paths a change touches for CI changes, ruleset inputs and the shared test harness. It also uses `tools/ci-job-set`'s `queue_macos_shards` as its queue selector, per fleet D066 item 3. Any change whose selection names a merge-group macOS shard takes the queue. [D016](D016-merge-route-reads-bypass.md) governs how the route is chosen.

**Why**: The owner chose this route for speed. About four in ten merge-group runs failed or were cancelled. The median run took about half an hour, so a green pull request waited that long after its own checks passed. The two rulesets without a bypass prevent an unchecked head from merging. Their checks bind to the current head and reset on a push. A pull-request run alone does not judge a change to CI itself. On 2026-10-05, no pre-merge run ran the macOS shards and three regressions in those shards reached main. [KEN-2951](https://linear.app/vanillagreen/issue/KEN-2951) records them. [KEN-2962](https://linear.app/vanillagreen/issue/KEN-2962) added the shards to the merge queue. [KEN-2213](https://linear.app/vanillagreen/issue/KEN-2213) runs them on pull requests too and lets the group reuse successful macOS proof for an unchanged patch. A change that selects a shard still takes the queue, where Ubuntu tests check the integrated tree. From 2026-09-06 to 2026-10-05, 300 of 481 admin-route merges selected one of these shards. The admin route therefore remains mainly for `ui/` and prose changes.

**Rejected**: Keeping every merge in the queue: the wait and the failure rate above. Admitting an admin merge of a change that selects a queue macOS shard, leaving the regression to the main-push macOS roster: the owner chose the queue (fleet D066 item 3).

**Revisit when**: The pull-request run runs every merge-group job for the touched paths.
