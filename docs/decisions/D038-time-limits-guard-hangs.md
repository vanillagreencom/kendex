# D038: CI and test time limits guard hangs and missing events

[← Decision Index](INDEX.md)

**Date**: 2026-12-02

**Status**: Active

**Research**: [KEN-6151](https://linear.app/vanillagreen/issue/KEN-6151) records Jarvis decision 1796170312 and the passing CI timing samples.

**Supersedes**: [D024](D024-skill-tests-time-budgets.md), [D026](D026-macos-native-contracts.md) and [D030](D030-skill-test-bound-warnings.md) for hard time limits only.

**Decision**: A hard CI or test time limit guards a hung operation or a missing event. Bind the limit to the operation or event and give job-level hang guards headroom above the slowest observed passing samples. Keep the work under test and use [D030](D030-skill-test-bound-warnings.md) for Skill Tests timing warnings.

**Why**: Hosted runner variance can push unchanged work over a speed limit, cancel a valid merge group and force it to repeat every job. Warnings keep the maintenance signal while event waits and hang guards detect missing progress.

**Rejected**: Using ordinary runner speed to decide whether a change passes. The verdict would move with runner load even when the change and test result agree.

**Revisit when**: A guard cancels a passing workload or a hung operation remains unbounded.
