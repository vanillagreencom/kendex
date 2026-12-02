# D024: Skill Tests uses standard GitHub runners

[← Decision Index](INDEX.md)

**Date**: 2026-10-11

**Status**: Active (macOS coverage → D026; patch proof → D027; review triggers → D030; hard limits → D038)

**Research**: [KEN-3774](https://linear.app/vanillagreen/issue/KEN-3774), [measured findings](https://uploads.linear.app/09589536-0763-447e-a0ed-6d9bf346d4cc/c9d06561-4387-464a-ad51-ffcaff2e59cb/dc460b31-e659-4b53-be3e-d5472d765adf), [KEN-6111](https://linear.app/vanillagreen/issue/KEN-6111)

**Decision**: Keep public Skill Tests on standard GitHub runners. [D026](D026-macos-native-contracts.md) governs macOS test eligibility and [D027](D027-merge-queue-proves-every-change.md) governs merge-group proof. Give each measured test job two to three times its longest passing sample under [D038](D038-time-limits-guard-hangs.md) so a hung job cannot hold the merge queue indefinitely. Use [D030](D030-skill-test-bound-warnings.md) warnings to investigate long runs.

**Why**: Shared shell changes need native macOS proof even without Mac-specific paths. Public standard compute is free. A slow healthy run can still finish and supply that proof when its job guard has headroom.

**Rejected**: Required timing checks can reject valid proof. A second Mac-only selector can omit required coverage. Paid runners need a matched result and a current allowance reading to establish their effect and cost.

**Revisit when**: A guard cancels a healthy job or a hung job keeps the queue waiting beyond its guard. A matched, owner-approved macOS pilot establishes proof time and cost with current account credits and allowance read.
