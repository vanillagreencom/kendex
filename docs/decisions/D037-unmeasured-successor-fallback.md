# D037: An overseer's succession with no measured room takes one account nothing measured

[← Decision Index](INDEX.md)

**Date**: 2026-11-22

**Status**: Active

**Research**: The [KEN-5435 owner-decision comment](https://linear.app/vanillagreen/issue/KEN-5435#comment-ee503fc6-d13c-4e9d-906d-c91ce2f404c2) of 2026-11-22 records the owner's Slack decision (1795367188.622989). A session at its size limit moves automatically to a signed-in account if the provider refuses that account's usage reading and every other account is at its limit. If the successor account is also at its limit, the session stops there and Jarvis moves it by hand. On 2026-11-30 Fleet's walled overseer moved to 4claude through the HTTP 429 fallback. The provider reported `plan_ended` and the successor could take no turn. [KEN-6081](https://linear.app/vanillagreen/issue/KEN-6081/an-overseer-succession-never-picks-an-account-whose-plan-has-ended) records the failed transfer.

**Supersedes**: [D019](D019-copilot-overseer-succession.md)'s exception for an unmeasured account, which kept only the caller's own account at the context mark; the rest of D019 stands.

**Decision**: An unmeasured account cannot establish room. At any overseer mark or in the watch's search for a walled overseer's successor, measured room wins. If the search finds no account with room, it takes the caller's eligible unmeasured account at a context or memory mark, in any harness and on any unmeasured reading. Otherwise it takes another eligible unmeasured account if one exists. The answer names the selected account `kept_unmeasured`. The account record, its successor and the controller record the transfer writes carry `scope: unmeasured`. At a headroom, rate or wall mark, the caller's account stays excluded. For another account, the usage endpoint must have refused the query with HTTP 429 and left either no figure or one too old for a launch to trust. Its stored login on this machine must read held, and neither a session-limit report nor its kept figure can show a spent 5-hour window. A confirmed plan end on the provider's row or in a kept reading bars either account. For the fallback to another account, a token endpoint 429, a 401 or 403, an unreachable endpoint, a reading with no data, an unheld login or a spent 5-hour window disqualifies it. An unreadable judge keeps no account.

**Why**: The owner's fallback avoids an otherwise certain wall. A usage HTTP 429 can come from an ended plan. A confirmed plan end holds until a usage reading shows that the plan serves again. A token HTTP 429 comes from renewal before any usage query. A spent 5-hour window prevents a start until reset, regardless of plan status. A running session shows that the caller's account serves as long as no reading confirms a plan end. If the account is at its limit, the successor stops on its first turn and a person moves it by hand. This is the same manual recovery the wall requires. A failed attempt leaves the predecessor in control. Only the notes listed in step 6 of [Succession](../../skills/orch/workflows/oversee.md#succession) exclude the account. They apply for a bounded time to every search, including the watch's.

**Rejected**: Keeping [D019](D019-copilot-overseer-succession.md)'s rule alone would keep the manual recovery. On 2026-11-21 and 22 every overseer search answered `none` while the main Claude account had a live plan, and each successor started by hand. Accepting every unmeasured status would take an ended plan's 401. Treating a usage 429 as proof that a plan serves let Fleet take an ended plan.

**Revisit when**: The listing can measure an account its usage query refused with a 429, by a kept figure or a reading taken with its token, or a successor taken this way walls inside its first turn.
