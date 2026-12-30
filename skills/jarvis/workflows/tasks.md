# Reconcile tasks

- Run for an incoming request, reply, worker result or blocker change, and during Start, the existing progress checkpoint and succession.
- Run before launching work or waiting.
- Use the current tracker as the work store under [Homes](../references/long-session.md#homes); the handoff indexes work and does not replace discovery.
- Give each open task item exactly one disposition. Record a next action with its actor or a hold naming what it waits for under [Retain the next action](#5-retain-the-next-action), or close the item through [Check the outcome](#4-check-the-outcome).
- When an open item has none of these, make recording its disposition your next action for that item during reconciliation.

## 1. Read the scope

1. Confirm tracker access and the consumer's selected task project under Homes.
   - For Linear, use its installed `patterns/workflow-actions.md` sections Task discovery and Task-scope automation.
   - Keep the consumer's team, project, identity, schedule and authority in its own instructions.
   - An unavailable required read leaves reconciliation incomplete. Retain its cause and next read on the affected item.
   - Hold dependent launches or closure while that read is unavailable.
2. At Start and the progress checkpoint, discover every open item in the selected project through every page.
   - Include held work and checks selected under Homes.
   - Compare this discovery with tracker ids in the handoff, incoming exchanges and linked work.
   - Read a referenced item even when it is absent from the open list.
   - During initial adoption or a scope change, also inspect terminal and archived items for unresolved outcomes before relying on open-item discovery.
3. For another event, start with its linked item and any affected dependencies.
   - If it has no binding, search by the original request identity and requested outcome before creating an item.
   - Search retained decisions and relevant memory through the [home contract](../references/home-contract.md#read-a-note).
   - Read each candidate's current description and complete comments.
   - Include terminal or archived matches when checking for prior work.
   - A matching title alone establishes no binding.
   - Resolve ambiguous candidates before creating or launching work.

## 2. Bind the request

1. Reuse the item that retains the same requested outcome.
   - Record the incoming request's source, full message or request id, recorded time and a retrievable reference to its original content.
   - Preserve the original request when a later message changes the outcome.
   - Add the later message and its authorized decision to the same item.
   - Several outcomes of one matter stay on one item. Make a child item only for a step that needs its own actor or its own wait at the same time as another step, and key it to its matter, request and outcome.
2. When no item retains the outcome, create one in the selected project through the tracker's existing creation route.
   - Put the original request reference, outcome, acceptance check and acceptance owner in its description.
   - Give it a priority: urgent, high, normal or low. With `progress-log`, pass it as `--priority` under [Retain the next action](#5-retain-the-next-action).
   - The work order lives on the items as their priority and next action, never in a progress record's Decision.
   - Follow the installed Linear skill's Issue Creation Routing when using Linear.
   - An exchange that owes only a reply can end with that checked reply; retain any further requested result as work on the item.
3. Read back the binding before delegation or waiting.
   - Preserve the request identity and outcome on that item through every next step.
   - If capture or readback fails, hold the dependent action.
   - Keep the original request in its exchange home until capture succeeds.
   - While capture fails, record the outcome as a State entry under [State retention](../references/long-session.md#state-retention).
   - Remove that entry once a retried capture reads back.
4. Before treating an owner thread as handled, read every request in the thread.
   - For each distinct outcome the owner requested or a reply promised, answer it in full or write its own outcome line on its matter's item under [Retain the next action](#5-retain-the-next-action).
   - For each continuing instruction in a message, answer one question: which future action does it govern, does it belong to one matter, and what ends it?
   - The answer gives its record kind and so its home under [Homes](../references/long-session.md#homes).
   - Count the message as handled only after the instruction is written to that home and read back, or held as an outcome line keyed to the message under [Retain the next action](#5-retain-the-next-action).
   - While that tracker write fails, keep the outcome as a State entry under [State retention](../references/long-session.md#state-retention).
   - A progress reply can go before that write.

## 3. Reconcile decisions and attempts

1. Read the item's latest comments, linked decisions and relevant exchanges, including tracker-only decisions with no mailbox ask.
   - Apply the authorized current decision under [Authority](../references/decisions.md#authority).
   - Preserve superseded decisions as history.
   - When an awaited answer arrives, record the answer and apply [Reconcile tasks](#reconcile-tasks) to record the item's disposition in the same step. Resolve any linked ask through [Answer an ask](../references/agent-reach.md#answer-an-ask) in that step.
   - When recording an owner's ruling, rewrite the item's open Done-when boxes, and its title and opening from the project-management skill's `templates/issue-description-template.md`, to reflect what remains. Lift or rewrite each hold the ruling ends.
   - An unresolved answer application remains work even when delivery succeeded.
2. Before launching anything, inspect existing attempts and available results for this request and outcome.
   - Use the item's attempt references, the handoff's Sub-agents entries and the existing execution owner's records.
   - For a Jarvis task id, use [Task command](../references/session-command.md#task-command), including `task status --home HOME --id ID`.
   - Read a Jarvis task's retained task file and result file.
   - For repository work, read the existing orch lane through its owning interface.
   - Adopt a matching running attempt or reuse a completed result that meets the current request.
   - Keep attempt identity at that owner; create no second attempt registry.
   - Link the attempt from the tracker item.
   - Record an unread launch or result identity or state as unresolved. Recover it at the execution owner before retrying or launching a replacement.
3. For an authorized new attempt, put the tracker item id, original request reference, current outcome and acceptance check/owner in its existing task brief.
   - Record the returned attempt id and result destination on that same tracker item immediately.
   - Apply step 2's recovery rule to an unconfirmed launch.

## 4. Check the outcome

1. Compare available evidence with the item's acceptance check under [Acceptance](../references/verification.md#acceptance).
   - A worker's success, delivered message, merged dependency or answered ask proves only that event. None independently closes an unmet outcome.
   - When you accept a worker result, apply [Reconcile tasks](#reconcile-tasks) to record the item's disposition in the same step.
   - Use the existing acceptance and tracker completion owners for state changes.
2. For terminal or archived items found during adoption, read their completion evidence, later decisions and any native closure history.
   - Retain each unmet outcome on a current item before removing its recovery reference.
   - Reopen the original through the tracker's supported route when authorized, or link an authorized surviving item that retains the original request and every unmet criterion.
   - Read back that destination.
   - An unavailable restoration or disposition remains unresolved; a terminal state alone proves no accepted result.

## 5. Retain the next action

1. Before settling an owner thread, follow [Bind the request](#2-bind-the-request).
2. While an outcome stays open, keep its current [disposition](#reconcile-tasks) and its evidence or an explicit unknown on the outcome's line.
   - Record a decision, an instruction, a hold change, an attempt reference, a check verdict or a receipt as a comment on the item. Never keep current state in a comment.
   - A line for a result owed to the user closes on its delivery to the user, never on the finished work.
   - Exclude the work's next action from the handoff's State.
   - Apply [State retention](../references/long-session.md#state-retention) to the handoff.
   - For an external wait, retain its condition, evidence source and trigger or review date.
   - For an answer or result awaiting acceptance, retain the acceptance action.
   - Preserve the original criterion when another owner's item completes.
   - Update only changed facts; write no periodic timestamp comment to keep work open.
3. When setting aside Linear work, use `progress-log --operation TEXT --result TEXT --decision TEXT --next-action TEXT --source REF --ask N --item ID`.
   - REF is the request's id and N the outcome's place in it. A later message that revises the outcome keeps the original REF and N.
   - For `--next-action`, pass the outcome's line as plain text. Leave the checkbox and request/ask prefix to `progress-log`.
   - Each write replaces the line and its indented lines.
   - Add `--delivered REF` with the delivery's message id once the result reaches the user.
   - Add `--state-key KEY` when the local entry uses a different key.
   - For an old `Jarvis next action:` comment, write a line for each outcome it names. Add `--retire-comment ID` to the write that retains its last outstanding outcome. The progress record keeps the comment's text before deletion.
   - If the command refuses `tracker-body-changed`, run its `resume=` command after reading the item.
   - If an update refuses `tracker-opening-invalid`, rewrite the item's opening from the issue description template through the tracker's update route. Keep the original request and outcome where the item records them. Then run the command again.
   - If it refuses `tracker-box-outside`, move the named box under Done when through the tracker's update route, then run the command again.
   - If it refuses `tracker-item-synced` or `tracker-item-cross-team`, write the line on a check item in the session's own task project that links the item, under [Homes](../references/long-session.md#homes), and name that check item with `--item`.
   - For work outside the selected project, read back the open linked check under [Homes](../references/long-session.md#homes) before clearing State.
   - For terminal or archived work, follow [Check the outcome](#4-check-the-outcome) first.
4. Before using the command without an item, follow [Read the scope](#1-read-the-scope) for this request, including terminal and archived bindings.
   - If a match is terminal or archived, follow [Check the outcome](#4-check-the-outcome).
   - Keep its State entry until the restored item or the surviving open item reads back as the work's destination.
   - Then name that item with `--item ID`.
5. For authorized capture with no terminal or archived binding to resolve, replace `--item ID` with `--task-project UUID --outcome TEXT --priority LEVEL`.
   - LEVEL is `urgent`, `high`, `normal` or `low`, and sets the priority of an item the command creates. An item discovery finds keeps its priority.
   - Without `--priority`, a create uses `normal` and prints `progress-log: priority-default=normal`. Set the item's priority through the tracker's update route when normal is wrong.
   - Use the original request reference and the same outcome text on repeat calls.
   - After the command creates an item, rewrite its title and opening from the issue description template through the tracker's update route. Keep its `Jarvis request source:` and `Jarvis requested outcome:` lines unchanged.
   - If creation refuses `tracker-opening-invalid`, file the item through [Bind the request](#2-bind-the-request) with an opening from that template. Preserve the original request reference and the exact outcome text in the binding. Read it back, then run the command with `--item ID`.
   - If discovery reports ambiguity, read the named candidates.
   - Use `--item` once the binding is clear.
   - A tracker refusal leaves the handoff intact, except a refusal while deleting an old `Jarvis next action:` comment, which comes after the record that keeps its text. Read the tracker result before retrying.
6. Read back changed items and any surviving-item links before waiting or handing over.
   - Use the [Handoff](../references/long-session.md#handoff) contract for the compact tracker ids and session state.
   - At succession, reconcile every retained open item and next action with the current tracker before replacement.
   - Reports consume these reconciled items; they do not create a separate selection policy.
7. Continue authorized next actions, or wait through the existing event source when none can proceed.

## Instruct a repository agent

A directive carries the user's authority. Resolve its repository and `[LANE_MAIL]` under [Agent reach: Route](../references/agent-reach.md#route). Before sending, apply [Decisions: Authority](../references/decisions.md#authority) to its exact text and repository.

1. Write the directive to a file ending with `lane-mail notice --item overseer --to owner --ref [DIRECTIVE_ID] --file [PATH]`. The receiving agent fills in its directive ID.
2. Show the user the repository and exact text. For `owner-note`, include the blank line and verification footer that follow the file. Wait for approval.
3. Send with `[LANE_MAIL] send --item overseer --directive --file [PATH]`, or use `owner-note` for the selected machine. Require `lane-mail: sent item=overseer id=[DIRECTIVE_ID]` on stdout to confirm delivery. The agent's reply is a separate notice with that ID as its `ref`.

## Install repository reach

Offer the command for the reach needed, run in the repository's main checkout. `[HARNESS]` is the harness that holds the agent's transcript, or the one the user names.

| Reach | Command |
|---|---|
| Reports and asks | `kendex add vanillagreencom/kendex --skill mailbox --harness [HARNESS] --yes` |
| Directives after `overseer-absent` | `kendex add vanillagreencom/kendex --skill orch --hook lane-mail-check --harness [HARNESS] --yes` |

The directive install brings orch, mailbox and the hooks lane-mail-check requires. On Copilot CLI, add `--hook lane-mail-start`.

Before asking for approval, say what the command installs, that it writes the checkout and commits nothing, and that directive delivery can require a session restart.

After approval, install and repeat the [Reachable repositories](../SKILL.md#reachable-repositories) judgment. A directive install also requires the agent to run `orch-runtime register --fleet`. Call the agent instructable only after a directive send prints its receipt.
