# D004: Bound the trash by age and size; keep mirrors for the life of the install

[← Decision Index](INDEX.md)

**Date**: 2026-09-25

**Status**: Active (measurement → D005)

**Research**: [KEN-1704](https://linear.app/vanillagreen/issue/KEN-1704/core-the-trash-is-bounded-by-age-and-size-at-the-end-of-every-apply)

**Decision**: `KENDEX_TRASH_KEEP_DAYS` and `KENDEX_TRASH_KEEP_MB` bound the trash. [trash.rs](../../crates/core/src/trash.rs) owns the defaults. The pass runs at the end of a completed `apply`, `refresh`, `remove` or `update-pi`. It keeps every entry that invocation wrote. For the size bound it counts entries newest first. From the entry that crosses the bound onward, it removes entries the invocation did not write. Keep source-cache mirrors for the life of the install. A person removes a mirror by hand.

**Why**: Removal never deletes, so a host that reinstalls Pi extensions filled with `node_modules` trees. Thirty days is longer than the interval at which a person notices a removal they did not want, and the size bound holds the disk cost whatever the replacement rate. A mirror bound would need the set of repositories every scope declares and cost a full clone on the next read, for a measured mirror cost that did not justify it.

**Rejected**: A per-entry size record beside each entry: a second file the trash layout would have to keep consistent with the entry; [D005](D005-trash-size-record.md) settled measurement with one record.

**Revisit when**: A mirror directory dominates a host's cache measurement, or the pass shows in the apply's own latency budget.
