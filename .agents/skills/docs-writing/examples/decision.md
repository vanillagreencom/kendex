# Decision record

The file `docs/decisions/<ID>-one-dismiss-pattern.md`, with its INDEX row appended per the decider skill:

```markdown
# D012: One dismiss pattern for sheets, dialogs and toasts

[← Decision Index](INDEX.md)

**Date**: 2026-09-14

**Status**: Active

**Research**: LUM-233

**Decision**: Every sheet, dialog and toast closes through `dismiss()` in `ui/lib/dismiss.ts`, which owns Escape, the close control and the backdrop click.

**Why**: One owner keeps the three ways to close in agreement, and a component that cannot call it cannot ship.

**Rejected**: Each component owning its close handling, with a lint rule for Escape. The lint cannot see a missing backdrop handler, so the two paths drift again.

**Revisit when**: A platform the shell draws on has a system dismiss gesture the shared owner cannot receive.
```

---

## After partial supersession

The later decision takes over backdrop clicks for dialogs with unsaved edits. The earlier record updates these two fields.

```markdown
**Status**: Active (dialog backdrop clicks with unsaved edits → D013)

**Decision**: Every sheet, dialog and toast closes through `dismiss()` in `ui/lib/dismiss.ts` for Escape, the close control and any permitted backdrop click. [D013](D013-dialog-backdrop-with-unsaved-edits.md) owns whether a backdrop click may close a dialog with unsaved edits.
```

The INDEX status is `Active (dialog backdrop clicks with unsaved edits → D013)`.

## Not this

```markdown
## Context

The dismiss question first came up in the 0.3 redesign (LUM-91), when the launcher's sheet closed on Escape but the notification centre's did not. In 0.4 we added `onEscape` to `Sheet` (LUM-140), then ...

## Appendix A: every component audited

| Component | Escape | Backdrop | Close control | Fixed in |
|---|---|---|---|---|
| `Sheet` | yes | no | yes | LUM-233 |
| `Dialog` | yes | yes | yes | |
```

An audit table and a history record what was done, which git history already holds; the reader came for the choice, its reason and when to reverse it.
