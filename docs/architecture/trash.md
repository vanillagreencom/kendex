# Removal never deletes

Read before removing or replacing files kendex wrote, or changing the trash or its bounds.

## The approach

Move a removed or replaced installation through one writer, [`move_to_trash`](../../crates/core/src/trash.rs). Keep recovery available after a write. The retention pass limits age and size while preserving the entries the current invocation moved.

## Why

Trash lets a person recover a removed or replaced package. Retention keeps repeated replacements from filling the host disk. The bounds and the unbounded mirrors are [D004](../decisions/D004-trash-retention.md); measuring each entry once is [D005](../decisions/D005-trash-size-record.md).

## Rules

- Do move through `move_to_trash`; a second writer is a removal nobody can undo, and a name without the stamp is not kendex's and is neither listed nor removed.
- Do run the pass only at the end of a completed `apply`, `refresh`, `remove` or `update-pi`, and the desktop's equivalent after its plan is on disk; a plan-only run and every other verb leave the trash alone.
- Do preserve entries the invocation moved. Keep other entries within both retention bounds, newest first. The entry that crosses the size bound goes with everything older. The [trash implementation](../../crates/core/src/trash.rs) owns the settings and defaults.
- Do measure an entry once in its lifetime, in `sizes.json` inside the trash; `kendex trash list` measures fresh because it is the person's own request.
- Do ask before `kendex trash empty` with no age, or an age of zero, removes anything, and with no terminal refuse naming `--yes`. With an age, remove only the entries past it, oldest first, so a removal that stops leaves the newest entries and the verb exits nonzero naming the count and the cause. Neither takes what the invocation wrote.
- Do fail the pass closed: a bound that is not a count, a trash or record that will not read, or an entry that will not measure or remove stops it with what is left intact, reported as a warning, never as a failure of the verb.
- Never bound the source-cache mirrors: a mirror is kept for the life of the install and removed by hand.

## The canonical example

Use [`move_to_trash`](../../crates/core/src/trash.rs) for a new removal. The [trash tests](../../crates/core/src/trash/tests.rs) check ownership and retention.

## Revisit when

A mirror directory dominates a host's cache measurement, or the pass shows in the apply's own latency budget.

## Not governed

What is removed and when: the planner in [engine.md](engine.md) decides that, and the trash only receives it.
