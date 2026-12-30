# Owner asks

Read when a console lists owner asks or answered questions, or sends Reply, Done or Later through `jarvis-session`. These operations need no running controller session.

```bash
.agents/skills/jarvis/scripts/jarvis-session owner-asks list --home HOME --view active|snoozed|answered [--cursor CURSOR]
.agents/skills/jarvis/scripts/jarvis-session owner-asks render --home HOME
.agents/skills/jarvis/scripts/jarvis-session owner-asks reply|done|later --home HOME --id ID
.agents/skills/jarvis/scripts/jarvis-session owner-asks present --home HOME --destination KEY --root ROOT --id ASK
.agents/skills/jarvis/scripts/jarvis-session owner-asks deliver --home HOME
```

Each action reads one JSON object from stdin with `requestId` and `expectedRevision`. Reply requires `text`. Done takes optional evidence in `text`. Later requires `until`, a future absolute ISO time with an offset.

- Pass the page's opaque row identity and revision unchanged.

## Sources and authority

The [main and satellite binding](agent-reach.md#main-and-satellites) selects the authority. A satellite gives the main its remaining deadline less `TRANSPORT_SECONDS`. A timeout after the main's reached line reports `main-slow`. A timeout before that line reports `main-unreachable`. The main alone reads the canonical sources and owns action deltas and receipts in its home runtime directory. A selected main configured as a satellite refuses the call.

The main reads the registered projects on its declared destinations from `kendex project list --json`. A registration whose folder is missing, is not a folder or cannot be read makes that destination unreadable.

- To recover, remove the stale registration with `kendex project remove PATH`.

A registered folder that is not a git work tree, outside any repository or git metadata with no work tree, holds no mailbox and adds no asks. A repository git cannot read makes its destination unreadable.

The main reads mailbox data as the destination's account using its own package code. Reads that keep cursors take pending asks and outward and inward events from one `owner-evidence` read under the mailbox pair lock. Other reads use `pending --to owner` for open asks and `events` for presentation receipts. A Linear issue link comes from the origin mailbox's confirmed projection receipt, which `lane-mail` folds onto the ask, including reserved asks and completed issue bindings.

Jarvis's own questions enter the page when sent. An overseer's question enters when it requires reserved owner approval, has a confirmed ask issue, or its origin records a presenter. A Reply or Done leaves the ask open in its mailbox. Once the asker resolves it there, the next complete read drops the row.

Jarvis verifies Slack approval links against the relay's ask or notice, presenter and thread stamp. For a delegated ask, it matches the recorded origin identity, ask ID and presenter across registered moves. Legacy routes use destination and repository root in place of origin identity. A reserved question names its Slack approval route. Other requests link to their confirmed ask issue or to a confirmed Slack thread. A task carries its action and required evidence. The row shows an outstanding clarification or reserved approval instructions when they apply. A projection failure appears when neither of those statuses applies.

## Pages

`PAGE_ROW_FIELDS` in `scripts/lib/owner_asks.py` declares all page row fields. The same file sets the encoded byte bounds. A version-1 row may gain optional fields. Readers ignore unknown row fields. A change readers cannot ignore requires a higher `v`.

A successful page contains `v`, `homeId`, `revision`, `observedAt`, `activeCount` and `snoozedCount`, `rows`, `nextCursor` and `complete`. A row's `askedBy.name` is `Jarvis` for an ask from the main's own home. For any other ask it is `<repository> overseer`, the repository being the last segment of its mailbox root, with each non-printable character shown as its Python escape, such as `\r`. The main keeps the first name it reads for an ask until the ask closes, including after its checkout moves. A home copy of an overseer's ask takes the original's name while the original is in the read. An ask with its own recorded origin uses that origin and the ask ID for its row identity. Older envelopes keep the identity based on destination, root and ask ID. A row with a confirmed ask issue carries its title and reading text from the mailbox formatter. The issue also carries Linear’s source reference and marker. Send approvals and memory requests keep their private wording in the authorized reading, and the Linear issue directs the owner to the originating conversation. A send approval reading shows the deadline and says the message will not be sent if the owner does not answer by then. For other decisions with a recommendation, the reading shows the deadline and explains that the recommended answer stands if the owner does not answer by then. A projected recommended memory request reveals only that a default stands at its deadline, with its recommendation and choices kept in the authorized reading. Tasks, reserved decisions and decisions awaiting clarification retain their deadline in mailbox data without showing it in the reading. Existing Linear descriptions are kept. Unbound rows keep their full question or task action and evidence, with an optional summary for the deadline under the same rule.

`link` is the legacy conversation link. The optional `links` field lists the confirmed places for the question, including the Slack thread and Linear Owner Task issue when both exist. Each entry has `kind` (`slack`, `linear` or `other`), `label` and `url`. The labels are `Slack thread` and `Owner Task issue`. When `links` is absent, the question has no links.

An active or snoozed row's `waitsOn` says who acts next. `asker` means the newest retained mailbox reply by send time or a console reply that still awaits checking qualifies. If a `closed-without-answer` clarification is current, the reply must have been sent after it. For Slack, the main reads send time from the delivery identity. A reserved approval requires a Slack reply newer than any retained reply from another channel. The [answered view](#answered) still shows the last reply received. With no qualifying answer, use `owner`. Treat an absent `waitsOn` as `owner`.

For a reserved ask with a qualifying Slack answer, the list and the Slack reading show “The asker is reviewing your answer.” A free-word reply can qualify, so this status tells the owner who acts next.

When a row cannot fit the page byte bound, the page first leaves out `waitsOn`. It then shortens or omits its answer preview and may omit the optional `askType` for a decision. An absent type means decision. If the row still cannot fit, a question with a confirmed conversation link keeps as much request text as fits, with an ellipsis. A bound issue's title remains and its summary and request text shorten together. The page omits the unbound deadline summary when the full request needs its space. The linked conversation holds the full request. An unlinked question keeps its full request text. The page may omit the decision type to fit an unread-source count.

On a request without a cursor, the main reads each destination in full unless its last collection is complete, less than `COLLECTION_SECONDS`, 60 seconds, old and the [change record](#change-record) has not moved since that collection began. After a partial collection, the next request reads the sources again immediately. The rows and counts cover the mailboxes the main could read. A partial page adds bounded destination, step and cause summaries in `unread`. The page replaces summaries with an omitted-source count as needed to fit the byte limit. A full-length ask can leave too little space for even that count, in which case the page omits `unread`. Check `unread` before treating an empty page as an empty list. `list` and `render` report read failures in `owner-asks-failure` records on stderr. Continuation pages reuse the saved rows, revision, counts and source diagnostics. When every destination fails or a single row exceeds the page limit, the command returns a cause without counts.

An active or snoozed list page may carry `unreadPlaces` when it also carries `unread`. This applies to first and continuation pages. It lists one to nine distinct names in first failure order, each one to 64 printable characters. A local failure names `Jarvis main`. A failure at `JARVIS_CONTROL_HOST` names `the control computer`. Other failures use the SSH alias from `JARVIS_REMOTE_HOSTS` with its user removed. The page omits `unreadPlaces` when it would exceed the byte limit. When it is absent, use `unread` for any available failure summaries.

When a read spans multiple destinations and the local destination fails, the main tries to read its own mailbox separately. An open home copy suppresses its original. When the main cannot read its own mailbox, its last confirmed open copies still suppress their originals and remote actions wait until the home can confirm its copy state.

A change outside the owner's console can appear on the next complete read.

- A request that waits on the home's lock while a complete collection runs takes that collection if its window is still valid.
- An action's read normally becomes the last collection. A read of the ask's own mailbox keeps that collection's time, and a read of every source takes the action's time. When an action uses a complete collection that predates the current partial collection, the partial collection remains the latest reading and the next first-page request reads the sources again. After the collection window, the list reads the sources again.
- A Reply or Done ends the window once its send settles, so the next request reads the sources.

Active and snoozed rows sort by original asked-at time, then identity. A cursor binds the home, view, public revision and next position. The revision covers every row and every [answered](#answered) row, so a walk reads on through any refresh that finds the same revision. A refresh that finds a different revision invalidates the earlier cursors in every view. An accepted Reply, Done or Later invalidates cursors in every view.

Next replaces the visible page; final pages alone have `complete=true` and a null next cursor. All views share the same metadata when their source and action evidence match.

## Change record

The main's watch loop rewrites `owner-asks.changed` beside `owner-asks.json` ([home layout](home-layout.md)) after a pass reads an owner ask's change in a mailbox it reads, on any destination. A change is a new owner ask, an owner answer, a close, or a record lane-mail folds into an ask without a public envelope, such as a reservation, a presentation or an issue projection.

- The record holds one line, `at=EPOCH revision=TOKEN`: the write time in seconds and an opaque token that is new on each write. It holds no ask content.
- The watch replaces the file by rename. Follow it with a watch on its directory, or rearm a file watch after each replacement.
- On a change, run the first-page `list`.
- A close names no audience, so a peer ask's close also moves the record.
- The home's own mailbox counts when the project registry omits the home.
- A satellite's watch writes no record.
- Until the first change the record is absent.
- A failed write stays owed to the next pass that reads its sources, and the watch loop names the cause once on stderr.
- Keep a timed `list` as the fallback for a missed or failed write.

## Slack rendering

`render` walks the active and set-aside pages at one revision. It prints the reading time, counts and whole rows with the request preview, age, asker, `link`, `links` and the status of the requested reply. A successful result begins with `kendex-owner-asks-v1` on its own line, followed by one JSON object for the Slack relay. A partial reading includes the page's `unread` summaries. A capture limit can omit whole rows while preserving their counts. The Slack relay can shorten a linked row’s summary to fit a Slack section while keeping the title, conversation link and status. The relay displays the cause from the [unavailable response](#receipts-and-later).

## Reply and Done

Reply and Done send an owner answer to the ask's original mailbox with `lane-mail send --re`, the request's delivery ID and `--sender owner`. Done sends a claim with any evidence. A reserved approval still follows its exact-action and channel rules. A ruling Jarvis gives under delegated authority uses `lane-mail send --re` or `resolve --text` with `--sender jarvis`, and with the own-send record and `--delivery-id` of [agent-reach.md § Answer an ask](agent-reach.md#answer-an-ask).

An accepted Reply or Done replaces any snooze. The row then reads `checking` until the asker resolves the ask. A Later on an answered row snoozes it and keeps its answer, and the row reads `checking` again when the snooze ends.

- `answer` holds the owner's text and `at`, the time the main accepted it. Done's text can be empty.
- The row shortens text past `ANSWER_CHARS` in `scripts/lib/owner_asks.py`. Where the row still cannot fit a page whole, the page shortens the answer further or leaves `answer` out. If the row still cannot fit, a linked request may show a shortened preview with the full request at its conversation link. An unlinked request keeps its full text.
- A later Reply or Done replaces the answer.
- The main keeps the state and answer in its `owner-asks.json` record in its home runtime directory ([home layout](home-layout.md)), so both survive a reread and a restart.

The main records the request before it sends. An unconfirmed send keeps that request available for retry. An identical retry uses the same delivery ID even when the revision changes. A pending delivery recorded by a prior version keeps its saved conversation.

A Slack reply in an already bound thread can arrive after closure. The mailbox includes the original question with the reply. A new console action on a closed row cannot proceed.

## Answered

The `answered` view lists the questions the owner answered, newest answer first, in pages like the other views. `render` leaves it out.

- A row keeps the `id`, `kind`, `what`, `askedBy`, `askedAt`, `link` and any `links` its question showed while open, with `state` `answered`. Older saved answers retain their legacy link in the list when present and show its issue label as `Owner Task issue`.
- Its `answer` holds the owner's `text`, `at`, when the answer landed, and `channel`.
- The row shortens the question and the answer text past `ANSWER_CHARS`.

The answer's delivery identity names `channel`, except for a console answer. For a console answer, the main records whether the console is on the main or on a satellite when it accepts the request:

| `channel` | Route |
|---|---|
| `slack` | A Slack thread reply, from the home relay or the ask's own repository relay |
| `console` | Reply or Done in a console on the main |
| `another-computer` | Reply or Done in a console on a satellite |
| `linear` | An answer comment that owner-answers imported |
| `other` | Any other owner answer |

Every channel's answer lands in the ask's own mailbox. A `list` or `render` that collects its sources also reads the answers in each mailbox that holds an owner ask, closed asks included. Only an answer the mailbox records as the owner's counts. On the control host this read resumes from a cursor of its own, apart from the `deliver` pass's cursor, and a new answer makes it read that mailbox's asks whole.

- One answer stands per ask. A later answer to the same ask replaces it.
- A console Reply or Done enters the view when the main accepts it. The read that later finds it in the mailbox keeps that row and its channel, so the answer appears once.
- The answer recorded on an original from its home copy repeats the copy's answer and adds no row.

The main keeps the answers in its `owner-asks.json` record ([home layout](home-layout.md)), so they survive a restart and the ask's closing. It keeps the newest `ANSWERED_ROWS`, 100, and none older than `ANSWERED_SECONDS`, 30 days, both set in `scripts/lib/owner_asks.py`. Every list and action reads that record whole and rewrites it whole whenever it changes, so its size costs each call. An older decision stays in its own conversation.

An answer that no `list` or `render` reads before mailbox compaction archives it is not kept. Compaction keeps a closed exchange at least seven days by default.

## Presenting an overseer's ask

Use the destination, repository root and ask ID from the original mailbox event. The command checks the destination's registry and reads any existing receipt. A new presentation requires proof that all live watches on the origin and relay home keep the reply binding. Jarvis uses the installed orch package beside it for local reads. For a remote read it runs `<cache>/bin/orch-runtime-<KEY>` in the destination account, where `<KEY>` is the build key of Jarvis's own orch runtime sources and `<cache>` is the account's agent-runtime cache. It runs no orch runtime from the inspected checkout. The runtime asks each live watch's own bound mailbox program, the program that compacts the mailbox, whether it keeps reply bindings. An admitted presentation creates one notice for the home relay.

A native spoken ask stays in its original mailbox with its original deadline. The relay owns its one Slack post when the ask is due, open and unanswered. If Slack is unavailable then, keep the original pending. Show that same retained ask in the owner's existing Owner Tasks view, or tell the owner how to find it there while you restore the relay. Use the original ask ID and deadline throughout.

For an ordinary ask, if either proof is unavailable, Jarvis holds the presentation. With `--reserved`, it must reserve the original before it returns the information for the manual copy. If the original is already closed or the reserve fails, Jarvis reports the failure without a `sourceRef`.

- `sourceRef` names the original's row in the owner's list.
- `missingRuntime` names the caller's exact `orch-runtime-<KEY>` binary when Jarvis cannot find that build or a compatible reader in the destination's cache. Fleet places the named binary there.
- For a decision reserved for the owner, confirm the original is reserved before sending the copy. Run `lane-mail reserve --item overseer --id [ASK_ID]` in the original's checkout as the destination's account if Jarvis has not already reserved it. Stop if the reserve fails.
- Send the question as an owner ask from the Jarvis home with `lane-mail ask --source-ref` set to `sourceRef`.
- While that copy is open in the home's own mailbox, the owner's list shows the copy and leaves out the original.
- When the owner answers the copy, record that answer on the original before resolving the copy. Run `lane-mail send --item overseer --re [ASK_ID] --sender owner --delivery-id copy:[ANSWER_ID] --file [PATH]` in the original's checkout as the destination's account, `[ANSWER_ID]` being the owner's answer on the copy. If the original is still open after the copy is resolved, the list shows the original until its asker resolves it.

The presentation receipt carries a thread that the relay confirms or reports `delivery: unconfirmed` while the binding is unread. A second presenter sees the first presenter's receipt. Schedule `owner-asks deliver` in the consumer's home watch alongside `lane-mail owner-answers`. Replies go to the original mailbox with the Slack event's delivery ID. The pass follows a recorded origin identity across registered moves and keeps the same Slack thread. An original ask's issue link, outstanding clarification and resolution go to its bound home thread. The pass reports unread destinations and proceeds with deliveries whose origins it verified. Repeating the pass retries unconfirmed deliveries. The relay and the delivery command work with the interactive Jarvis session stopped.

Each `undelivered` row in the `deliver` result includes `id`, `cause` and `step`. The `step` names the failed delivery trace step, such as `read-mailboxes` for a timed-out origin read or `locate-mailbox` for a mailbox that could not be located.

## Receipts and Later

An action receipt contains `v`, `requestId`, `kind` (`accepted` or `refused`), `state` and a plain `cause`. A new action reads its ask's own mailbox twice, and the two reads must match. It reads a registered root alone. For an unregistered root, it reads every registered root to find that mailbox. The action checks membership and revision with the reread mailbox. If the route comes from an older complete collection, the check also uses the readable mailboxes from the newer partial observation. Where no registered root resolves to that mailbox, as after a registered move, or no saved collection holds the row, it needs a complete read of every source twice. A stale revision refuses with the current request state. Reusing an identity with another payload refuses. An identical retry returns the saved receipt before testing its old revision.

Later changes only main-owned visibility until the main clock reaches `until`. The row then returns with its original request time and link.

A complete read owns page membership. When it omits a resolved row, the main drops that row's checking, answer or snooze state. Failed or incomplete reads preserve action state and report the cause.

When the owner-ask operation handles a list, render or action failure, it prints one JSON object with `v:1`, `kind:"unavailable"` and a string `cause`, then exits with status 1. When `list` refuses a stale or malformed cursor, it includes `reason: "stale-cursor"`. Start again from the first page for that value. When `reason` is absent, report the `cause`.

A transport timeout or missing receipt proves neither acceptance nor refusal.

- Retain the request identity until an identical retry returns its receipt.
