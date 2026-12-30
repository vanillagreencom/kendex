# Heartbeat audit

Read when [oversee-events.md § `heartbeat`](oversee-events.md#heartbeat) checks label holds in step 4 and runs audits in step 5. The full backlog audit covers the fleet's Linear team. A GitHub-only fleet skips that audit with a note.

## Labeled launch holds

1. List open items by launch-hold label. Use the Linear team's effective `blocked` role from the linear skill's `SKILL.md` § Workflow roles, or the GitHub repository's `blocked` label.
2. For each item, read the condition that releases the hold from its body, comments or linked decision. Check the named source once the condition can have been met. Report a missing condition or unread evidence and keep the hold.
3. When live evidence confirms release, clear the label through the tracker's normal unblock route and verify the label is gone before live selection. Apply the remaining launch checks in [oversee.md § 2](../workflows/oversee.md#2-select-work).

## Weekly test run times

On the first heartbeat each Monday (UTC), review the preceding week's timings even when the full backlog audit is skipped. Check `orch-runtime --state-dir [OVERSEE_STATE_DIR] state log audit --fleet` for a `ruling` that already records that date's review.

1. Read test-step durations and any per-test or per-suite timings from completed hosted CI jobs in the fleet's repositories.
2. Read per-check or suite timings reported in saved worker validation logs, such as the runner's `[RUN_DIR]/log`, under [the dev skill's time readings](../../dev/references/validation.md#selection-and-time-readings). Report missing readings. The validation record's total wall time covers the whole run.
3. Apply the code-quality skill's `SKILL.md` § Tests. File demonstrated waste through [§ File one item alone](oversee-events.md#file-one-item-alone), with the measured check and the protection to preserve.
4. Record the review date, missing readings and any filed items in a fleet-log `ruling` under [§ Judgement rules](oversee-events.md#judgement-rules).

## Trigger

Each heartbeat input and its action:

- A fresh, complete Backlog count for the team, and `last_backlog_audit` from the fleet state:
  - Run a full audit when the record is missing, its `at` is older than 24 hours, or today's count is at least 50 above its `backlog`.
  - Otherwise skip the full audit.
- An input that failed, came back truncated or did not read:
  - Report the failure.
  - Never read it as zero, and never advance the audit record.

For the full audit trigger, the overseer reads counts and identifiers only. The TPM reads bodies, comments and source. Each state command names the fleet's `[OVERSEE_STATE_DIR]`:

```bash
.agents/skills/orch/scripts/orch-runtime --state-dir [OVERSEE_STATE_DIR] state get --fleet /last_backlog_audit
.agents/skills/linear/scripts/linear.sh issues list --team "[TEAM]" --state Backlog --max --format ids
```

## Full audit

1. Run `audit-issues team` over Backlog, Todo, In Progress and In Review with the pass inventory from § 1.2.1. A refused inventory or reconciliation stops the audit.
2. Delegate its § 4.1 brief to one fresh canonical `tpm` as [oversee-events.md § Lane proposals](oversee-events.md#lane-proposals) launches its `tpm`. Include [SKILL.md § The Cycle](../SKILL.md#the-cycle), Item work stays in lanes. The TPM reads with `--team` and the same inventory and changes no tracker field.
3. Collect and validate its payload through audit-issues § 4.2.
4. Authorize the actions (§ Authorization), execute through audit-issues, and send the one owner ask (§ Owner ask).
5. Record the audit (§ Audit record).

## Authorization

- Before audit-issues § 6, check every proposed action against live lanes, open pull requests and branches, issue bodies and pending owner decisions.
- Hold every creation.
- Hold every action on an item with a live lane, an open pull request or branch, an owner hold or gate, a quoted owner directive, or Urgent or High priority.
- Also hold a cancel that depends on a pending owner decision, and a close by folding into a larger item.
- Under `PM_CREATE_AUTONOMY=auto`:
  - Authorize the remaining duplicate closes and `below_bar` cancels.
  - Also authorize an obsolete close whose row names a Done item or merged commit and shows it satisfies the closed item's scope.
  - A `below_bar` cancel posts its one-line failed-bar reason, then sets Canceled through audit-issues § 7's comment-then-cancel route.
- Apply the remaining label, priority, relation, hierarchy and project corrections.
- A decline outside the eligible close set needs an ask.
- Under `PM_CREATE_AUTONOMY=ask`, closures also wait for approval.
- Take held rows out of the execution set, with their `supersedes[]` and cascading child cancellations. Keep them in the findings for the owner.
- Show every held row in the owner ask or the progress report, with its proposed action, its reason and any pending ask. The automatic Cancel set is never the whole displayed Cancel section.

### High-priority project correction

The Urgent or High priority hold does not hold a `wrong_project` correction whose `to` is a map project: that project-only move changes no state or owner.

- Every other hold still applies to that correction, and every other action on the item stays held.
- Apply the project-only update and its reason comment through `audit-issues` § 7.1, then verify it live through § 7.5.

## Owner ask

1. Batch the held audit rows into one file. Name each proposed action and its evidence.
2. Send one owner ask: `lane-mail ask --item overseer --to owner --file [PATH]`, with its options and the safe recommendation, in the form [communication-modes.md § Owner asks](communication-modes.md#owner-asks) gives.
   - Never use the wrapper's interactive multi-select.
   - An open ask for the same rows stays pending; do not send it twice.
3. When the Jarvis session runs, check its presence before sending.
   - Presence means the root's `SLACK_JARVIS_SESSION_FILE` is younger than `SLACK_JARVIS_SESSION_MAX_AGE` (the slack skill's `schemas/journal.md` § The Jarvis session hold), and `slack listen --status` reports `held-by=jarvis`.
   - With presence, the Jarvis session reads the root's mailbox first.
   - Without it, the relay posts the ask to the owner.
4. After the ruling, apply only the rows the owner authorizes.

## Audit record

Record the audit once its payload validates, the authorized actions are applied and any owed ask is sent. Record a fresh Backlog count read after the audit:

```bash
.agents/skills/orch/scripts/orch-runtime --state-dir [OVERSEE_STATE_DIR] op --fleet --request-json '{"op":"record-overseer-ledger","entry":"backlog-audit","backlog":[BACKLOG_COUNT]}'
```

- Pending owner rows do not hold back the record.
- A failed pass or change leaves the earlier record standing.

## Progress report

- For a Linear team, read the team's Triage items fresh with `linear.sh issues list --team "[TEAM]" --state Triage --select triage --max --format=safe`. For each item older than 24 hours by `created_at`, read its hold reason and ask ID from `triaged`. With no hold, acceptance is still pending. Report material delays and the cause of either read failure.
