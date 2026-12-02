# D030: Skill Tests warns near each bound

[← Decision Index](INDEX.md)

**Date**: 2026-10-18

**Status**: Active (hard limits → D038)

**Research**: [KEN-4340 approval](https://linear.app/vanillagreen/issue/KEN-4340#comment-6d39a703-a97c-49cd-a478-44360b4d7634) and [KEN-6111](https://linear.app/vanillagreen/issue/KEN-6111), recorded by the owner's delegate.

**Supersedes**: [D024](D024-skill-tests-time-budgets.md) for review-trigger warnings only.

**Decision**: Warn for a passing Skill Tests suite or job only above 80 percent of its own warning mark. The warning leaves the result passing and asks maintainers to investigate the runtime. The runner emits the annotation and the overseer watch reports it. Linux and macOS review values provide context in the annotation. [D038](D038-time-limits-guard-hangs.md) governs the separate hard guard that keeps a hung job from holding the merge queue.

**Why**: The measured job rows that warned on review time alone used 17 to 78 percent of their warning marks. Those alerts made it harder to find the runs that crossed the margin and needed investigation.

**Rejected**: Review-only warnings repeat without a distinct maintenance action. A timing failure at the warning mark could eject a merge group with valid test results.

**Revisit when**: An earlier warning has a separate maintenance action that the bound warning cannot supply.
