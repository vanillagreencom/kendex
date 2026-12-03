# Heartbeat audit

Read when [oversee-events.md § `heartbeat`](oversee-events.md#heartbeat) step 5 applies this audit. The audit covers the fleet's Linear team. A GitHub-only fleet skips it with a note, since `audit-issues team` has no GitHub mode.

## Trigger

Each heartbeat input and its action:

- A fresh, complete Backlog count for the team, and `last_backlog_audit` from the fleet state:
  - Run a full audit when the record is missing, its `at` is older than 24 hours, or today's count is at least 50 above its `backlog`.
  - Otherwise skip the full audit.
- An input that failed, came back truncated or did not read:
  - Report the failure.
  - Never read it as zero, and never advance the audit record.

The overseer reads counts and identifiers only. The TPM reads bodies, comments and source. Each state command names the fleet's `[OVERSEE_STATE_DIR]`:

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

Every `report-due` owner summary follows the communication skill's [summary template](../../communication/references/reports.md#summary-template):

- Report `created N, closed M since the last report` with the outcome readings.
  - Count distinct issue IDs from verified audit-issues § 8 execution results and from lane creation and closure receipts.
  - Count since the last report sent to the owner, or since fleet start for the first.
  - Proposals and pending rows do not count.
  - Missing receipts read `counts unread`, never zero.
- For the Blocked line, read the team's Triage items fresh with `linear.sh issues list --team "[TEAM]" --state Triage --select triage --max --format=safe`. Name each item whose `created_at` is older than 24 hours. Use `triaged` to give its held reason and ask ID. When no hold stands, report that acceptance is still pending. If either read fails, report the cause.
