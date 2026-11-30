# D037: An overseer's succession with no measured room takes one account nothing measured

[← Decision Index](INDEX.md)

**Date**: 2026-11-22

**Status**: Active

**Research**: The [KEN-5435 owner-decision comment](https://linear.app/vanillagreen/issue/KEN-5435#comment-ee503fc6-d13c-4e9d-906d-c91ce2f404c2) of 2026-11-22 records the owner's Slack decision (1795367188.622989).

> a session at its size limit moves by itself to a signed-in account when the provider refuses that account's usage reading and every other account is at its limit. If that account is in fact at its limit, the session stops there and Jarvis moves it by hand.

**Supersedes**: [D019](D019-copilot-overseer-succession.md)'s exception for an unmeasured account, which kept only the caller's own account at the context mark; the rest of D019 stands.

**Decision**: An unmeasured account is never room. At any overseer mark, and in the watch's walk for a walled overseer, a succession walk whose entries found no account with room takes one account nothing measured, named `kept_unmeasured` in the walk's answer, with `scope: unmeasured` on its record, its successor and the controller record the transfer writes. That account is the caller's own where the mark leaves it in (a context or memory mark, any harness), on any unmeasured reading. Else it is an account whose usage query was refused at the usage endpoint with HTTP 429 and kept no figure, or one too old for a launch to trust, whose stored login on this machine reads held, and whose 5-hour window neither a session-limit report nor its kept figure holds spent. Measured room elsewhere wins. A confirmed plan end on the provider's row or in a kept reading bars the account. As that fallback, a 429 from the token endpoint, a 401 or 403, an unreachable endpoint, a reading with no data, an account whose stored login does not read held and an account whose 5-hour window is spent are never taken. At a headroom, rate or wall mark the caller's own account stays excluded, and an unreadable judge keeps nothing.

**Why**: The owner ruled that the walk takes this account. It replaces a wall that is otherwise certain. A usage HTTP 429 can come from an ended plan. A confirmed plan end holds until a usage reading shows that the plan serves again. A token HTTP 429 comes from renewal before any usage query. A spent 5-hour window admits no start until its reset, whatever the plan holds. The caller's own account needs no usage answer while its running session shows that it serves and no reading confirms a plan end. If the account is in fact at its limit, the successor stops at its first turn and a person moves it by hand, as without the rule. A failed attempt leaves the predecessor in control. The notes orch's oversee.md § Succession step 6 lists hold their account out of every succession walk, the watch's included, for a bounded time, and every other note holds nothing.

**Revisit record (2026-11-30)**: Fleet's walled overseer moved to 4claude through the HTTP 429 fallback. The provider reported `plan_ended`, and the successor could take no turn. [KEN-6081](https://linear.app/vanillagreen/issue/KEN-6081/an-overseer-succession-never-picks-an-account-whose-plan-has-ended) records the failed transfer.

**Rejected**: D019's rule alone: on 2026-11-21 and 22 every overseer walk answered `none` while the main Claude account had a live plan, and each successor was started by hand. Every unmeasured status as the fallback: it would take an ended plan's 401. A usage 429 as proof that a plan serves: Fleet took an ended plan.

**Revisit when**: The listing can measure an account its usage query refused with a 429, by a kept figure or a reading taken with its token, or a successor taken this way walls inside its first turn.
