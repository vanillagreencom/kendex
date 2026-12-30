# Communication modes

Read when an orch session decides whether a question reaches the owner, asks the owner, reports, delivers a message to the owner, writes the overseer handoff or records a decision. This file owns the ask set: nothing outside it narrows or widens that set. A gate that cites it restates neither.

## Presentation

Read the effective Technical choice before writing the first owner message and after a setting change.

```bash
.agents/skills/orch/scripts/orch-env COMMUNICATION_TECHNICAL off
```

Use that value with communication's [reader modes](../../communication/references/messages.md#reader-modes) for every owner message.

## Ask set

These questions reach the user under either autonomy mode. Word them with communication's [questions](../../communication/references/questions.md) for the Technical choice.

| Question | Reached by |
|----------|-----------|
| Scope expansion beyond the issue | Work the issue's Done-when does not carry |
| Revisiting a recorded decision | A change that contradicts a decision record |
| A destructive action | Deleting or discarding work that is not recoverable from the tracker or git |
| A change to user experience, workflow, outcome, cost or risk | A product question a finding or a lane raises |
| The way forward after a stopped review of a plan or design document | [oversee-events.md § End spirals](oversee-events.md#end-spirals) |
| An action spending the owner's standing outside this repository | A lane's question about filing or commenting in another repository's tracker, or about retiring a reviewer |

A gate outside the set keeps its own option list in both modes and asks only where its autonomy key is `ask`:

- `ORCH_MERGE_AUTONOMY` for merge consent.
- `PM_CREATE_AUTONOMY` for the audit's creations and every row of its Cancel section. Under a composed `auto`, those creations and cancellations are recorded per § Recording instead of asked.
- `ORCH_DECISION_MODE` for the post-PR choices.

An overseer's heartbeat audit uses [heartbeat-audit.md](heartbeat-audit.md)'s authorization limits in both modes. Other audits ask under their own key alone, so a composed `auto` covers their filings wherever their tracker resolves. The last row above is a lane's question.

## Composition

[`orch-env`](../scripts/orch-env) composes three autonomy defaults from `ORCH_USER_MODE`. A key the settings ladder sets wins in both modes. A key the ladder leaves unset takes the mode's value.

| Key | Under `ceo` | Under `engineer` |
|-----|-------------|------------------|
| `ORCH_DECISION_MODE` | `auto-recommended` | `ask` |
| `ORCH_MERGE_AUTONOMY` | `auto` | `ask` |
| `PM_CREATE_AUTONOMY` | `auto` | `ask` |

## Owner asks

An overseer's question to the owner is one owner ask through the mailbox skill's `lane-mail`. Its form, deadline and every refusal are the owner-channel part of [`lane-mail --help`](../../mailbox/scripts/lane-mail).

1. Write the question with communication's [question template](../../communication/references/questions.md) for the Technical choice, to a file with the harness file tool.
   - The template's recommendation is the option the ask records as `recommend`.
   - The relay renders the ask from its mailbox fields and links to its Linear issue when the projection is confirmed.
   - Leave the recommendation out of the file: the CEO template's `**Recommended:**` line and the Engineer template's `with [RECOMMENDED_OPTION] recommended`. Where the template gives each option its text, give the reason for the recommended option there.
2. Choose the deadline. `--wait [MINUTES]` sets it for one ask; without it the ask takes `ORCH_ASK_WAIT_MINUTES`. An ask sent during the owner's night gets no reply before morning. Set its deadline after the owner's morning, unless the ask can stand on its recommended option as the safe choice.
3. Send it, and show one chat line naming the ask:

   ```bash
   .agents/skills/mailbox/scripts/lane-mail ask --item overseer --to owner --options [OPTION_A],[OPTION_B] --recommend [RECOMMENDED_OPTION] --effect none --file [PATH] --issue [ITEM] --do [ACTION_AND_CLOSING_EVIDENCE]
   ```

   Leave out `--issue` and `--do` for an ask about no tracker item. A recommended option that is irreversible, spends, makes a commitment, acts as the owner or releases is a reserved ask, below.

Add `--pictures FILE` to a decision or task when the owner needs pictures to answer. Write FILE as a JSON array with one `{"path":"tmp/progress-reports/preview.png","caption":"First preview"}` object per picture, in display order. Use the progress-report directory from the notice attachment rule. The ask accepts up to 10 PNG, JPG, GIF or WebP files of up to 10 MB each. Send draft approvals without `--pictures`.

Slack posts the pictures as one group in the question's thread. The Linear issue shows them inline above the choices. Keep the files available until both have posted. When one cannot be read, the question shows that file as unavailable. A home Slack relay cannot read files on an SSH origin. For a manual copy, provide the picture list from the home checkout and keep the original `--source-ref`.

### Item asks

`--issue [ITEM]` names the work that spawned the ask. Repeat `--blocks [ITEM]` for other waiting issues. An enabled [Linear projection](settings.md#talking-to-you) assigns the owner a separate ask issue and makes it block those issues. When a question concerns only one part of an item, move that part to its own item first and name that item with `--issue`, so the rest can start. Use a separate item, not a child ([Containers](skill-rules.md#containers)). The open ask itself blocks the items it names, so removing the tracker link frees nothing: to move an open question, send it again with `--replaces [ASK_ID]` and the new item. For an independent obligation, use `--source-ref` to record where it arose.

Use `--ask-type task --do [ACTION] --evidence [TEXT]` for a task, with the evidence that would let you close it. Word the action as communication's [action requests](../../communication/references/questions.md#action-requests).

To correct a question, send the replacement with `--replaces [ASK_ID]`. Use the original ask ID for replies to the original wording.

### Answers

- The owner can answer in the bound conversation or leave a comment on the ask issue.
- For a decision, `ok`, `yes` or `done` alone accepts the recommendation or approves the action named in a reserved ask.
- Read any other text for the decision, completion evidence or a request for follow-up. An ask stays open until its outcome is clear.
- The watch imports answers from the bound ask issue. If the owner moves it to Done without an answer, the watch asks what they decided or completed.

The owner can answer more than once. Each answer lands as `lane-mail send --item overseer --re [ASK_ID] --file [PATH]` with its own delivery id. The ask stays open in `lane-mail pending --item overseer --to owner`. The watch in [oversee.md](../workflows/oversee.md) § 4 reports each answer as `owner-ask-resolved` with its answer id.

Record each chat answer with `send --re` before acting on it. `lane-mail resolve --item overseer --id [ASK_ID] --text [PATH]` records a chat answer and closes the ask together. Use it only when that answer is the ruling and came outside the mailbox.

Record who wrote each answer with `--sender` on `send --re` or `resolve --text`:

- Pass `--sender owner` only for words that came directly from the owner, per § Recording.
- Pass `--sender jarvis` for an answer Jarvis gave under delegated authority.
- Leave it out where neither sender is proved. The answer records the sender as unrecorded.

### Closing

- Close the ask once you hold the ruling: `lane-mail resolve --item overseer --id [ASK_ID]`.
- At the deadline the watch closes an eligible unanswered decision on its recommendation. An owner reply leaves the ask open until the asker records its outcome.
- Record the ruling per § Recording. Then send `lane-mail notice --item overseer --to owner --ref [ASK_ID] --file [PATH]` naming it, so the relay posts the ruling where the question was asked.
- Record a later reply to a closed question under that question's ID with `lane-mail send --item overseer --re [ASK_ID] --sender owner --delivery-id [KEY] --file [PATH]`. Use `linear:[COMMENT_ID]` for a Linear comment. The reply carries the closed question and its status.
- In a shared Slack thread, the relay records a directive in the home mailbox for the latest delegated question posted before the reply. Jarvis's `owner-asks deliver` writes the answer to the originating mailbox with that question's presenter, the owner sender and the Slack event's delivery ID.

For an owner request the relay delivered, `--ref [ENVELOPE_ID]` on the reply binds it to that request's delivery id. Answer it under [§ Owner delivery](#owner-delivery).

### Reserved and draft asks

A decision the owner's authority reserves to the owner is a reserved ask: a deletion or other irreversible step, spending beyond an approved figure, an external commitment, anything sent as the owner, and an x.0 release of kendex or an app.

- A send as the owner on Slack or by email is a draft ask, below. Every other send as the owner, such as a GitHub or Linear comment, is a reserved ask.
- Send an ask with `--reserved` if its recommended option keeps a hand-written list, adds a guard for one, or narrows an item around a failed design.
- No deadline closes a reserved ask: close it once you hold the owner's answer.

```bash
.agents/skills/mailbox/scripts/lane-mail ask --item overseer --to owner --options [OPTION_A],[OPTION_B] --reserved --file [PATH]
```

A request for the owner to approve a Slack message or an email sent as the owner is a draft ask: `--draft [PATH]` in place of `--options` and `--recommend`, the draft file in the shape `lane-mail --help` gives.

- Send the message only when the approval for that ask id names the `text_hash` that `lane-mail pending --item overseer --to owner` prints.
- An edited draft is a new ask.

## Opening question

A session that starts with no item to work, no handoff file, no owner note and no pending owner ask (`lane-mail pending --item overseer --to owner`) asks this as an owner ask, worded with communication's [opening question](../../communication/references/questions.md#opening-question):

```bash
.agents/skills/mailbox/scripts/lane-mail ask --item overseer --to owner --options idle,tracker --recommend idle --effect none --file [PATH]
```

- `idle` stands at the deadline and launches nothing. The overseer keeps its watch running until the owner writes. That empty queue is not [oversee.md § 5](../workflows/oversee.md#5-stop)'s Stop.
- `tracker` takes work as [oversee.md § 2](../workflows/oversee.md#2-select-work) selects it.
- A reply naming issue ids or describing the work is an answer. Close the ask with `resolve` once you hold the ruling.
- A reply after the deadline arrives as an owner note.

## Status report

Use this preparation for scheduled, requested, stop and handover reports.

1. While the fleet is continuing, apply [§ Handoff](#handoff)'s hold check and count items whose hold dropped as ready. Then apply [oversee.md § 2](../workflows/oversee.md#2-select-work). For the report, read the fleet's `standing[]` rows with `holds_launches` set. Exclude dated holds whose end has passed and event-based holds whose end has been confirmed. Read the source named by each event. An `until lifted` hold stands while its row is current. Explain material active holds and any failed end read that affects a decision.
2. Read outcomes since the owner cutoff below. Cover the watched repositories and those in `ORCH_CONNECTED_REPOS`. Read fleet records and [lane status](oversee-reads.md#bounded-lane-reads) for significant outcomes and delays. Use the fleet's `launched_at` to find every running or preparing worker past 3.5 hours. Read its current status and what is being done about the delay. Read the current tracker issue and acceptance evidence for each outcome you include. Verify every claimed merge on GitHub.
3. Read `lane-mail pending --item overseer --to owner` and the owner's recent replies. Give the cause if the owner mailbox cannot be read. Use the [report settings](settings.md#reports) to give the next scheduled delivery time, allowing for quiet hours. Write the summary as standard Markdown in the configured reader mode under communication's [Reports](../../communication/references/reports.md#reports). Put each listed ask's mailbox ID beside its link in a Markdown comment such as `<!-- ASK_ID -->` so the writer can check whether the ask is still current.
4. Choose delivery by what prompted the report.
   - For an unrequested report delivered to the owner on the schedule, at handover or at stop, run `.agents/skills/orch/scripts/orch-runtime report write --state [FLEET] --repo [OWNER/REPO] --summary-file [FILE]` with one `--repo` per watched repository. Pass the written summary alone so the writer can append the figures. Add `--succession` for a handover report. Keep `result.path` and `result.notice_id` with the receipt.
   - For a pane request or a chat-only stop, [save the full report](#save-a-report) and share the file in the pane with one plain sentence.
   - For a report a person asks for in an owner or delegate mailbox note or from Slack (including `/report`), skip `report write` and read `lane-mail events --item overseer` for a `--ref` notice already answering the request with an attachment. If one stands, keep its receipt. Otherwise, [save the full report](#save-a-report). Re-read pending owner asks before sending. If an ask changed, update the file and reset its modification time to the Numbers window end. Write one plain sentence naming the attachment by its dated filename in `[CAPTION_PATH]`, such as `The attachment 12-04-06-37.md contains the report you requested.` Then send it with `lane-mail notice --item overseer --to owner --ref [REQUEST_ID] --attach [REPORT_PATH] --file [CAPTION_PATH]`. If the mailbox refuses repeated text, read the notice it names. Accept that notice as the receipt only when it matches both the request and attachment. For another notice, use distinct wording that still names the attachment and retry the same file. The request's envelope ID lets the relay deliver a `/report` answer during a Jarvis hold. Share at most one line naming the post in the pane.

The writer saves the summary, Numbers and provider headroom in one Markdown file. Numbers counts issues opened, marked done and cancelled across all Linear teams. Marked done and cancelled count status entries. The writer gives each incomplete count a plain cause. Repeat a failed scheduled write with the same summary within the same UTC minute. Other refusals and their remedies are under [report-due](oversee-events.md#report-due).

Numbers also counts distinct fleet items that landed since the owner cutoff, capped at seven days. It uses the same confirmed delivery membership and connected repositories as the landed-item cadence.

The owner cutoff is the newest report file's modification time among reports attached to a confirmed owner notice. The writer preserves that time across a retry. For the first report use the earliest recorded lane launch. With no receipt and no recorded launch, the render starts its window at the current time. Use that cutoff for the written outcomes and Numbers. The latest saved report file sets the overseer's timed cadence, including a quiet or chat-only report.

### Save a report

1. Run `.agents/skills/orch/scripts/orch-runtime report render --state [FLEET] --repo [OWNER/REPO]` with one `--repo` per watched repository. Append the Markdown from `result.body` after the written summary, with a blank line between them.
2. Run `.agents/skills/orch/scripts/orch-runtime state progress-report-path` and save the complete file to `result.path`. If a file or delivery attempt already owns that path, use the next UTC minute's path.
3. For a file that will be sent as an owner attachment, set its modification time to the UTC end of the Numbers window with `TZ=UTC touch -t YYYYMMDDhhmm.SS -- PATH` before sending. The owner receipt makes that cutoff the next report's start.

## Owner-only verification

No item waits for the owner's own use. A check only a person can take is sent only when no test can cover it and the item needs it. It is written as exact steps: what to press, what to say and what to see.

Use this table to route each due or overdue post-merge box and each waiting box admitted by [verify.md § Resolve missing evidence](../workflows/verify.md#2-resolve-missing-evidence). Choose the reader who can access the evidence.

| Reader | Action |
|---|---|
| A tool on the operator machine | The overseer reads the evidence and records the result on the item. |
| Jarvis, the owner's delegate | The box's `Where:` names "Jarvis, the owner's delegate". Send Jarvis a notice naming the item, box, check, Where and deadline. The delegate's reading is recorded on the item in the [verification comment](oversee-events.md#verification-comment) form. |
| The owner alone | Ask on the same item. Use the tracker route below. |

For a GitHub item, `[OWNER/REPO]#[N]`, use the [GitHub owner ask form in oversee-events.md § Verification](oversee-events.md#github-owner-asks). For a Linear item, use § Owner asks and name the box, check, Where and deadline. Record the reading before closing the ask.

A delegate notice creates no owner ask. Each overseer owns its verification ask through its close.

## Owner delivery

Read [communication](../../communication/SKILL.md) before each post the relay makes for a `to=owner` envelope, each `slack post`, and each notice or ask for the owner. This holds for the Jarvis session and every overseer. A message only a session reads, such as a `lane-mail send` to a lane, keeps its full detail.

### Routing

Progress reports and scheduled messages go to every open text medium (Slack and terminal), never the phone. Replies follow communication's [medium and threads](../../communication/references/messages.md#medium-and-threads).

| Message | Where | When | Mention |
|---|---|---|---|
| Decision needed | Slack and chat | When the question exists, through § Owner asks | Yes |
| Critical notice | Slack and chat | A failure that stops work, loses data or money, or needs the owner within the hour | Yes |
| Progress report | Slack and chat | On the schedule below | No |
| Reply | As communication's medium rule requires | — | No |

- A question only in the chat has not been asked.
- The Jarvis session sends a progress report every hour. An overseer sends one every `ORCH_REPORT_EVERY_MINUTES` where that is set ([guide](../kendex.settings.toml.example)), while the session runs.
  - Whether a succession writes one: [oversee.md § Succession](../workflows/oversee.md#succession).
  - The quiet hours and the morning brief after them: [oversee-events.md, `report-due`](oversee-events.md#report-due). The brief takes communication's [summary shape](../../communication/references/reports.md#summary-shape).
- A reply on Slack shows in the chat as at most one line naming the post.
- Only these message classes go to Slack, for every overseer.
- For progress reports, share the Markdown file and one plain sentence under [report-due](oversee-events.md#report-due).
- Deliver an image with `slack post --file [IMAGE_PATH]`, adding `--thread TS` for a reply.

### Thread delivery

- Give each answered owner message its own notice and `--ref`, and word it under communication's [thread rule](../../communication/references/messages.md#medium-and-threads).
- Answer a note typed in the pane in the pane only.
- Answer a Slack request for a report under [Status report](#status-report). Answer other Slack-delivered mailbox notes with `lane-mail notice --item overseer --to owner --ref [DIRECTIVE_ID] --file [PATH]`. The pane shows at most one line naming the Slack post. A directive carrying `thread_ts` takes this notice, which keeps the reply in its thread.
- Reply to a `slack post` text with `--thread TS`.
- An owner's typed yes, and a voice request, follow [§ Voice requests](#voice-requests).
- On the first delivery to a reader generation, the Slack relay delivers the whole owner and app thread up to the note in `parent.thread`. Later deliveries carry only the messages since that generation's mark. Every delivery leaves out other users' messages, and answers already delivered one by one to that generation.
- Read the delivered `parent.thread` in full from the hook's persisted output, once per revision that applies. Make no other thread read unless required history is missing. Then read that history whole through `slack thread TS`, where TS names the root or a reply. A successor reads its own delivered context.

### Owner setup

Create nothing half-finished. Give each app, bot, account, channel or key its avatar, its name under the naming convention and its description when it is created.

### Voice requests

Read communication's [voice wording](../../communication/references/voice.md) before replying.

- The fleet's host worker delivers a voice request as an owner note with `--delivery-id [OPERATION_ID]`. Its envelope carries `delivery_id`. Its first line is `voice-request: caller=... operation=... conversation=... provenance=...`.
- The caller is its `caller=` value, never a name the transcription states. An employee caller cannot approve a step only the owner may approve.
- While the request is open, send a progress notice before any step that will keep the caller waiting: `lane-mail notice --item overseer --to owner --ref [REQUEST_ENVELOPE_ID] --progress --file [PATH]`. Send it again at the period the home sets in `JARVIS_VOICE_REMIND_SECS`. Jarvis may speak or hold a progress notice.
- Send the final reply once, without `--progress`: `lane-mail notice --item overseer --to owner --ref [REQUEST_ENVELOPE_ID] --file [PATH]`. An owner ask raised while answering the request also takes `--ref [REQUEST_ENVELOPE_ID]`, so the owner's answer binds to the call. The call's outcome appears in the next progress report.
- The owner's plain approval counts: a yes typed in Slack, or spoken on a call whose caller is the owner.
  - A plain yes answers the ask it replies to (an ask bound with `--ref`, or a reserved or draft ask of [§ Owner asks](#owner-asks)), or approves a step no ask named.
  - A yes to a draft ask approves only the exact text whose `text_hash` that ask carries.
  - Acknowledge with communication's [action acknowledgement](../../communication/references/voice.md#action-acknowledgement) before acting. No code, on-screen card or option word is needed.
- A destructive or irreversible step (a delete, a force-push, a revoke, an offboard) and a money step (a payment, a purchase, new spending) wait for explicit confirmation, whatever a plain yes answered.
  - On a call, the step waits for the caller's on-screen Approve, bound to the exact operation id and the caller. Read `approved_by` and `approval` from the directive's first line. Act only when both stand and `approval` is `on-screen`.
  - In an opted-in Jarvis conversation, a spoken answer can answer one native reserved yes/no ask about the exact step. See `jarvis/references/agent-reach.md` § Spoken approval.
  - In Slack, the step waits for a typed yes to a message that names the step.
  - A transcription alone, or a yes to anything else, confirms no such step.
  - A correction voids an earlier confirmation. The corrected step needs a new one.

## Handoff

Every hold in the handoff or a lane's state names its items and an open owner ask id, or a blocking pull request or tracker item. At each start, read the named ask from `lane-mail pending --item overseer --to owner` and the named blocker from GitHub or the live tracker. Drop a hold with no id, a resolved or absent ask, or a blocker whose live state is terminal. Count its items as ready, then apply [oversee.md § 2](../workflows/oversee.md#2-select-work).

The installed snapshot has this shape. The writer generates the Start here line.

Write the Watch line for the successor's harness, not your own. Use [watch-delivery.md](watch-delivery.md) to name that harness's follow, native wait and re-arm rule. If the successor's harness is not known, record the log and next line and direct the successor to choose its own follow from that reference. Keep the cursor even when the follow changes.

```markdown
Start here: [YYYY-MM-DDThh:mm:ssZ] generation=[FLEET RECORD'S .controller.generation]

## State
Session: [HOST, SESSION STATUS, HOLDS WITH THEIR ASK OR BLOCKER IDS, AND STATE CHECK TIME]
Watch: [SUCCESSOR'S FOLLOW (`single passes` FOR COPILOT), LOG AND NATIVE WAIT, RE-ARM RULE, RUN DIRECTORY AND NEXT LOG LINE; AFTER STOP, `stopped` AND RUN DIRECTORY]
Next report: [WHEN THE REPORT IS DUE]
Open owner asks: [LANE-MAIL IDS ONLY]
In flight: [EACH TRACKER ID WITH ONE NEXT ACTION]
Unfinished sub-agents: [EACH RUNNING CONTROL-HOST SUBAGENT'S TASK FILE AND RESULT PATH, OR none; FLEET LANES STAY IN THE FLEET RECORD]

## Workarounds
[EACH WORKAROUND IN FORCE, ITS CAUSE AND THE EVENT THAT ENDS IT, OR none]
```

The handoff is a current snapshot. Its two sections carry what no other record holds, and nothing else. Write it at Stop ([oversee.md § 5](../workflows/oversee.md#5-stop)), and at a succession whose [oversee.md § Succession](../workflows/oversee.md#succession) route prepares one:

1. Before replacing the predecessor's handoff, move each record that belongs elsewhere to its home below, or confirm its home already holds it. A failed read or write at a home leaves the handoff untouched.
2. Prepare the complete body below Start here in a separate ignored scratch file. The successor and a recovery read only the installed handoff, never that scratch.
3. Write it with `.agents/skills/orch/scripts/orch-runtime handoff --fleet --body [BODY]`. Add `--handoff [PATH]` where the fleet uses another destination than `tmp/handoffs/OVERSEER-HANDOFF.md`. The writer replaces the whole snapshot and writes the fleet's current generation and the UTC time. It adds one State line naming every open lane ask the running lanes' mailboxes hold, each with its id and lane. It refuses a body that is the installed handoff, links to it or holds a Start here line.
4. A failed write stops the preparation: report its cause. Only after a successful write, complete the preparation, request a live transfer, claim a current snapshot or record it for manual recovery.

- For a live self-succession, `request-transfer` refuses a handoff whose Start here generation is missing or differs from the fleet record.
- The model-switch recovery keeps the installed content below a new Start here line (`handoff --keep-prior`).
- The watch's [dead or walled recovery](../workflows/oversee.md#succession) skips the handoff generation check. It uses the existing snapshot and bounded live records, or starts from the live records alone if there is no snapshot.
- Keep no archive copy: commits, the tracker, mailboxes and Slack hold the history.

What stays out of the handoff, and where it goes:

- Drop each closed tracker id from State. Its completion evidence stays on the item.
- Keep a line only when the successor would act wrongly or redo work without it. Remove a workaround when its end event occurs or the item that removes it lands. An unresolved checkout condition stays in State until its cause clears.
- Account, process and lane facts stay in their own records.
- Keep launch and resume order out of the snapshot. Choose under [oversee.md § 2 Select Work](../workflows/oversee.md#2-select-work) from the live tracker. The [heartbeat's interleaved `owed` and `launch-queue` rows](oversee-events.md#heartbeat) can retain an advisory order when tracker evidence is unread.
- A standing instruction is a row of the oversee record's `standing[]` ([§ Recording](#recording)), never a handoff line.
- Standing procedures and traps go to the orch skill through a lane. Rulings and filing history go to the fleet log under [§ Recording](#recording).
- Verifying checks and readings stay on their tracker items, where the watch reads them. Owed items and acceptance lines stay in the tracker. `launch_queue` records queue order only, not the order of launches and resumes together. Item context, measured facts and failed approaches stay on the item they serve. Open exchanges stay in their mailboxes, read live.
- A hosted idle wake follows [oversee-lanes.md § Talking to a lane](oversee-lanes.md#talking-to-a-lane).

This file's stance is not copied into a handoff.

## Recording

- Record a directive's stated speaker and source. Name Jarvis as the source of a Jarvis note and the overseer as the source of overseer words.
- Attribute words to the owner only when they came directly from the owner, or are quoted with their original source.
- Keep the speaker, the note id and the original quoted source in delegated filing input through its existing prose fields.
- The mailbox's `send:overseer` path sets `from=owner` for every sender. That routing value alone proves no authorship.
- Attribution changes neither authority nor the ask set.

| Decision | Record |
|----------|--------|
| Taken without asking | One `ruling` record in the fleet log, whose shape and append command are [oversee-events.md](oversee-events.md) § Judgement rules |
| Answered by the user | The same `ruling` record, plus whatever the answering gate already writes, such as `## Merge decision` in the pull request body |
| Refused or blocked | One `ruling` record naming the blocker and the option the session took |
| A standing instruction from the owner | One row of the oversee record's `standing[]` array ([workflow-state.md § Oversee state](../schemas/workflow-state.md#oversee-state)), as below |

A standing instruction:

1. When the owner gives it, write the row to a file with the harness file tool. `id` is the owner note's id; `end` is a date, an event or `until lifted`. `orch-runtime` stamps `at` where the row has none.
   - Set `holds_launches` to `true` on an instruction that holds launches. [Status report](#status-report) judges those holds before describing a delay.
   - Write a date `end` as `YYYY-MM-DDThh:mm:ssZ`.
2. Append it with `.agents/skills/orch/scripts/orch-runtime state standing add --fleet [FILE]`. The text never crosses argv.
3. A successor lifts elapsed dated instructions and reads the remaining ids and ends at [takeover](../workflows/oversee-takeover.md#1-read-the-mailbox-and-handoff).
4. To lift an instruction by ruling, read the current array with `.agents/skills/orch/scripts/orch-runtime state get --fleet /standing`. Write the remaining rows to a file as one array. Run `.agents/skills/orch/scripts/orch-runtime state standing lift --fleet [FILE]`, which replaces the array and records the lift as one `ruling` row in the same write.

A ruling given in a channel the overseer did not record is the overseer's miss, and the hand-over says so.

The fleet log is the oversee record's `fleet_log[]`. A standalone `submit-pr`, `merge-pr` or `audit-issues` session runs without that record. Its record is what its own answering gate already writes durably: `## Merge decision` in the pull request body, or the audit's § 8 report.
