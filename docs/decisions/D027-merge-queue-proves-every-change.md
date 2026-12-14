# D027: The merge-queue run proves every kendex change

[← Decision Index](INDEX.md)

**Date**: 2026-10-17

**Status**: Active (bypass actors → D029; landing app bypass → D033; orch corpus removal → D035)

**Research**: [KEN-4220](https://linear.app/vanillagreen/issue/KEN-4220), [KEN-4218](https://linear.app/vanillagreen/issue/KEN-4218), [KEN-4217](https://linear.app/vanillagreen/issue/KEN-4217), [KEN-3648](https://linear.app/vanillagreen/issue/KEN-3648); the owner's ruling in Slack thread 1792195437, messages 1792196004, 1792197483 and 1792197507; the owner's delegate's note 1797231218-3850296-9028 of 2026-12-14, [KEN-6556](https://linear.app/vanillagreen/issue/KEN-6556)

**Supersedes**: [D013](D013-admin-merge-green-prs.md) in full; [D024](D024-skill-tests-time-budgets.md) and [D026](D026-macos-native-contracts.md) in part, their matching patch proof.

**Decision**: The owner made the merge-queue run the only proof of a kendex change. A pull-request push runs no product CI. Every change takes the queue. `kendex.settings.toml` names no `HARNESS_CI_PER_PUSH_REASON`, so `change-class` reads every change as queue-only and `pr-merge` never takes `--admin`. After a red queue run, return the change to its lane. The lane re-arms a new head or hands the change back to the overseer. A run whose reach verdict, from `tools/ci-reach`, places every failed check outside the change re-arms the same head once under the shared re-queue rule, and a second such run at that head hands back. Keep the three rulesets and their bypass actors as [D013](D013-admin-merge-green-prs.md) set them, subject to the bypass changes listed in Status. kendex stops using the lanes app's queue bypass. [KEN-4218](https://linear.app/vanillagreen/issue/KEN-4218) removes product CI on pull requests and ends the merge group's reuse of pull-request macOS patch proof. Fleet's D066, which permits admin merge beside the queue, must follow through [FLT-1350](https://linear.app/vanillagreen/issue/FLT-1350).

**Applies to**: [D035](D035-orch-suites-in-ci.md) restored the orch corpus. [KEN-5489](https://linear.app/vanillagreen/issue/KEN-5489) restored required coverage of the deny hook, tools shell partition and Pi tmux, and [KEN-5655](https://linear.app/vanillagreen/issue/KEN-5655) restored the adopter suite's, as [D026](D026-macos-native-contracts.md) records. Restore and roll back coverage through the existing workflow, runner and partition owners with normal review and merge.

**Why**: The owner asked whether CI needs to run on every pull request, given its cost. With one proof per head, a pull request spends no CI minutes before review. The group tests the selected integrated tree. An unchanged red head repeats a known failure when the failure is within the change. A failed check the change does not select belongs to another change in the group, so the same head can pass once that change leaves; one retry bounds the cost of a wrong reach verdict. On 2026-10-16 fleet counted three hyprtrade pull requests that entered the queue three times each, for 5,071 minutes.

**Rejected**: D013's admin merge of a green pull request: it needs a full pull-request run, which the owner removed. Keeping the pull-request run as a second proof: it runs CI twice for each change that merges. A new head after every red run: a failure outside the change costs an overseer round and a wait for a head the change does not need.

**Revisit when**: Queue waits exceed pull-request proof or a served repository cannot use a queue.
