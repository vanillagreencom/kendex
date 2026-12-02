# D005: Measure a trash entry once; keep the sizes in one record inside the trash

[← Decision Index](INDEX.md)

**Date**: 2026-09-25

**Status**: Active

**Research**: [KEN-1803](https://linear.app/vanillagreen/issue/KEN-1803/core-the-trash-pass-re-measures-every-kept-entry-on-every-apply)

**Refines**: [D004](D004-trash-retention.md), its measurement only

**Decision**: Measure each entry once in its lifetime. The pass records bytes by entry name in `sizes.json` inside the trash. On later passes it reads the record and drops rows for missing entries. It writes nothing when it learns nothing. A failure to read, parse or write the record stops the pass, as does an unreadable trash directory. `kendex trash list` still measures entries afresh.

**Why**: The first pass walked every kept file on every write, and a no-op apply grew linear in the kept file count, which blocked an editor that runs `kendex refresh` synchronously. Nothing writes into an entry after it lands, so a size measured once holds until the entry goes.

**Rejected**: A sidecar per entry: it doubles the directory listing every pass reads. A size in the entry's name: it needs the walk before the move and changes a name people restore by hand.

**Revisit when**: A pass's cost is dominated by the directory listing rather than measurement, or an entry gains a writer after it lands.
