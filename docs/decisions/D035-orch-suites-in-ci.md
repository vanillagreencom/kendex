# D035: The orch suites run in the merge group again

[← Decision Index](INDEX.md)

**Date**: 2026-11-16

**Status**: Active

**Research**: [KEN-4687](https://linear.app/vanillagreen/issue/KEN-4687); Jarvis decision of 2026-11-16 (session 509), under the owner's delegation

**Supersedes**: [D026](D026-macos-native-contracts.md) and [D027](D027-merge-queue-proves-every-change.md) in part, their **Applies to** exception for one point: [KEN-4718](https://linear.app/vanillagreen/issue/KEN-4718)'s temporary removal of the orch test corpus from CI.

**Decision**: Run the orch suites again in `.github/workflows/skill-tests.yml`. `tools/ci-job-set` names the two shards in `ORCH_SHARDS`. `shard_of` in `skills/orch/tests/run-all.sh` sends suite names containing `lane` to `orch-state` and every other orch shell suite to `orch-rest`. On `merge_group` and `push` to `main`, the shell shards use `skill-suites-shard` on Linux and `skill-suites-macos-queue` on macOS. On `schedule` and `workflow_dispatch`, use `skill-suites-shard` on Linux and `skill-suites-macos` on macOS. A merge group runs the orch shards selected by its change's suite reach. A push to `main` runs only the suites the same-head merge group left unproved. [D026](D026-macos-native-contracts.md) records the restoration of the independent entries. On a merge group or a push to `main`, two independent Linux runtime legs run wherever the selection includes a runtime Rust target. Together they run the selected targets and package checks. A selected nightly run and a manual dispatch run every runtime target. Pull requests run neither the orch shell shards nor the runtime legs. For a measured change class (`micro`, `small` or `standard`) whose lane round CI admits, validation runs the checks in `tools/guard` and leaves all suites to the merge group ([KEN-5253](https://linear.app/vanillagreen/issue/KEN-5253)). A round CI does not admit runs the suites its changed files reach under the guard's range selection. A declared setting with no named test reader can select its tree's full suite set in a scoped round even when the merge group's unscoped path reach omits the tree.

**Why**: D026 and D027 each name the corpus's restoration as their revisit condition, and the rebuild restores it. Jarvis ruled that this ends KEN-4718's exception for the orch corpus. Independent Linux runners shorten the runtime battery's elapsed time while keeping its whole selected workload in required CI. D027 keeps the merge-queue run as the proof of a kendex change. A pull-request push runs no product CI.

**Rejected**: Keeping KEN-4718's exception for the orch corpus, under which orch regressions have no CI proof (D026, D027).

**Revisit when**: A change takes an orch suite out of the merge group's reach.
