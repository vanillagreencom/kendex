# D040: The account judge spends first the room that a reset is about to take

[← Decision Index](INDEX.md)

**Date**: 2026-12-11

**Status**: Active

**Research**: [KEN-6480](https://linear.app/vanillagreen/issue/KEN-6480). The owner approved this at 9:48 pm Pacific on 2026-12-10 (Slack 1796968127.261239): the picker spends first the allowance that resets first, or whatever uses the most of each account's remaining room before it is lost.

**Supersedes**: [D020](D020-lane-host-kinds.md)'s ranking of each seat by its room alone; the rest of D020 stands.

**Decision**: Among accounts with room on refilling windows, [agent-runtime's account judge](../../skills/agent-runtime/runtime/src/accounts/mod.rs) (`reset_bonus`) weights each window's projected room by one plus the share of that window already gone at its reset, so the room nearer the end of its own window is spent first. A window near its reset weighs its room at almost twice the room, and a window just started weighs it at the room itself. A sooner reset wins only between windows of the same length: a 5-hour window four hours from its reset weighs its room at 1.2 times, and a week 24 hours from its reset at 1.86 times. An unknown reset earns no bonus, and its room counts as read. The account ranks by the least weighted room over its windows.

**Why**: Room left in a window at its reset is lost. On 2026-12-11 the judge chose an account with 61 percent room and six days to its weekly reset over one with 60 percent room and ten hours to its reset. Every overseer had to name the second account by hand. The earlier weight, one plus the inverse of one plus the hours to the reset, gave a ten-hour reset 9 percent more weight, and the projected burn of a running lane outweighed it.

**Rejected**: A second ranking rule or a setting that names the account to spend first. The weight in the selection score already orders resets, and an overseer that missed a note would lose the room.

**Revisit when**: Room spent first because its window is about to reset is missing when a later, more important start needs it, or a provider carries unused room past a reset.
