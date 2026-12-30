#!/usr/bin/env bash
# `slack listen`: owner text to the mailbox and the mailbox to Slack, through
# the real lane-mail and a fake Slack API paged two messages at a time. The
# rows: a directive with its delivery id, an ask posted with the mention and
# answered repeatedly in its thread until the asker closes, and answered
# under a root whose lane-mail predates --sender, a chat answer
# and a deadline default shown in the thread, a notice threaded on its ref, a
# notice on an owner's reply threaded under that reply's parent, a report
# uploaded and its thread bound from the share, a non-owner and an empty
# message answered once and not routed, an owner's files saved and named in
# the envelope, an HTML file saved, a long name cut to 200 characters, a
# refused download, Slack's sign-in page in place of a PNG and of an HTML
# file, a file with no download url and a
# body cut short under its Content-Length or inside a chunk each named by file
# id, a whole chunked body with no Content-Length saved, a directive's eyes
# mark and an ask answer's swapped for a check once the cursor passes it,
# a bounded receipt backlog behind delivery and posting, a permanent
# refusal or deleted target journaled once, temporary Slack states retried,
# cooldown shared by roots, a deferred post failure with a read swap, fatal
# permalink authentication before marking, a stop after the delivery
# or after its mark landed marked and swapped after the restart, a refused
# swap completed on the next poll, each
# Slack answer a swap counts as settled, a receipts read lane-mail refuses
# printed without failing the poll, each form of Slack's escapes and tokens
# read back as typed, catch-up over pages, the crash between the mailbox
# append and the journal mark, the second relay refused by the lock, two roots
# bound to one channel refused at start, reconnect catch-up leaving a thread
# past SLACK_THREAD_DAYS unread, owner broadcasts routed and non-owner
# broadcasts refused, a secret value refused, a 429 ending a catch-up
# unretried and a post's 429 retried after Retry-After, a
# post Slack refuses failing the poll and made again, a post whose response
# was lost journaled unknown, a refused history read failing the poll, asks
# and notices sent as markdown_text, an ask's deadline as Slack's date token,
# a notice and an ask past its cap sent as Markdown continuations, a first
# start reading Slack from the binding moment and posting nothing from the
# mailbox's past but open asks, the start's mailbox floor passing over a
# notice stamped in its own second and posting one stamped before it but
# appended after, a damaged line, a refused position read and a timed-out
# mailbox initialization each holding back no owner message, a live owner
# message reading no position, a clock start from before positions kept, a
# reply to a request the first queue pass accepted posted, queue intake and the
# receipt sweep sharing the poll allowance, daily compaction retaining aged posts in live
# threads and removing inactive ones, aged unposted envelopes skipped,
# a legacy journal reset re-posting open asks alone,
# owners re-resolved from the setting, a report whose file matches the pattern
# or is gone refused, and a notice under an owner message past the horizon
# posted once across compaction. The controls at the end plant one mutant per
# rule: the delivery id dropped, the ask thread no longer resolved, the lock
# no longer exclusive, two roots on one channel accepted, the thread-age
# horizon removed, the owner gate open, the no-text gate open, the files
# unread, the sign-in check gone, the file name kept whole, the files
# directory mode unset, the file's size unread, the name uncut, the length
# unchecked, a missing length read as zero, http.client's own error uncaught
# in the download, the seen mark gone, the cursor unread, answers left out
# of the read rule, a refused mark
# raised, each settled Slack answer unsettled, a refused receipts read raised,
# the markup unread, &amp; unescaped first, the outbound text and the report
# bytes unchecked, the body sent as text, the
# deadline as its raw stamp, the post failure swallowed, the envelope horizon removed,
# live-thread post retention removed, the start horizon removed, the history
# seed at zero, and a refused connection read as a lost response.
set -uo pipefail
. "$(dirname "$0")/lib/harness.sh"

sk_fake_start --page 2
echo "=== slack listen ==="

directives() { # ROOT — every directive's key and text; none before the first delivery
  [ -f "$(sk_box "$1")/to-lane.jsonl" ] || return 0
  jq -r 'select(.kind == "directive") | [.delivery_id, .text] | join(" ")' "$(sk_box "$1")/to-lane.jsonl"
}
answers() { jq -r 'select(.kind == "answer") | [.re, .by, .sender, .delivery_id, .text] | join(" ")' "$(sk_box "$1")/to-lane.jsonl"; }
posts() { sk_state ".messages.${1}[] | select(.user == \"UBOT\") | [(.thread_ts // \"top\"), .text] | join(\" | \")"; }
calls_of() { sk_state "[.calls[] | select(. == \"$1\")] | length"; } # METHOD

confirm_ask_issue() { # ROOT ASK URL
  jq -cn --arg ask "$2" --arg url "$3" --arg at "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
    '{id: ($ask + "-projection"), re: $ask, kind: "owner-projection", at: $at, text: "",
      projection: {binding: {url: $url}}}' >>"$(sk_box "$1")/to-overseer.jsonl"
}

# Older roots have a working writer without the installed compactor's
# presentation capability. Keep their send, resolve and replay paths real.
legacy_mailbox() {
  local scripts="$1/.agents/skills/mailbox/scripts"
  rm -- "$scripts" && mkdir -- "$scripts" || return 1
  printf '#!/usr/bin/env bash\nexec %q "$@"\n' "$SK_LANE_MAIL" >"$scripts/lane-mail" || return 1
  chmod +x "$scripts/lane-mail"
}

# --- refusals before any poll -------------------------------------------------
BARE="$(sk_new_root bare)"
sk_poll "$BARE"
assert_eq "$RC=$ERR1" "2=slack: root-unbound=$BARE" "a root with no binding is refused"
mkdir -p "$SK_TMP/noorch" && git -C "$SK_TMP/noorch" init -q
sk_poll "$SK_TMP/noorch"
assert_eq "$RC=$ERR1" "2=slack: root-unbound=$SK_TMP/noorch" "a root with no binding is refused before root construction"
sk_run -- listen --once
assert_eq "$RC=${ERR1%%=*}" "2=slack: usage" "listen with no --root is a usage refusal"

# --- owner text is a directive keyed channel:ts --------------------------------
ROOT="$(sk_new_root alpha)"
sk_bind "$ROOT"
TS1="$(sk_inject C001 U001 'Ship it today.')"
sk_poll "$ROOT"
assert_eq "$RC=$OUT" "0=slack: listening=1 poll_seconds=1
slack: delivered=ts=$TS1 id=$(jq -r --arg d "C001:$TS1" 'select(.delivery_id == $d) | .id' "$(sk_box "$ROOT")/to-lane.jsonl") path=catch-up" "a poll prints the listening and delivery lines and exits 0"
assert_eq "$(directives "$ROOT")" "C001:$TS1 Ship it today." "an owner's top-level message lands as a directive keyed channel:ts"
assert_eq "$(jq -r 'select(.t == "in") | [.kind, .ts, .thread] | join(" ")' "$(sk_journal "$ROOT")")" \
  "directive $TS1 $TS1" "the journal records the delivery by identifiers"
sk_poll "$ROOT"
assert_eq "$(directives "$ROOT" | wc -l | tr -d ' ')" "1" "a second poll delivers nothing twice"

# --- an ask: every reply answers, until the asker closes ---------------------
DIRECTIVE="$(jq -r --arg delivery "C001:$TS1" 'select(.delivery_id == $delivery) | .id' "$(sk_box "$ROOT")/to-lane.jsonl")"
sk_lm "$ROOT" ask --item overseer --to owner --ref "$DIRECTIVE" --file "$(sk_text q 'Cut the scanner?')" \
  --options cut,keep --recommend cut --effect none --wait 30 >"$SK_TMP/ask.out" || exit 1
ASK="$(sed 's/^id=//' "$SK_TMP/ask.out")"
sk_poll "$ROOT"
ASK_TS="$(sk_state '.messages.C001[] | select(.text | startswith("<@U001> <@U002> Owner Task")) | .ts')"
assert_has "$(sk_state ".messages.C001[] | select(.ts == \"$ASK_TS\") | .text")" \
  "Owner Task from alpha overseer:

Cut the scanner?

Options: cut, keep. Recommended: cut. It stands at " "the ask is posted with every owner mentioned, its options, recommendation and deadline, a blank line between its paragraphs"
assert_eq "$(sk_state ".messages.C001[] | select(.ts == \"$ASK_TS\") | .body_arg")" "markdown_text" "the ask is sent as markdown_text"
DEADLINE="$(jq -r "select(.id == \"$ASK\") | .deadline" "$(sk_box "$ROOT")/to-overseer.jsonl")"
DEADLINE_EPOCH="$(python3 -c 'import calendar, sys, time; print(calendar.timegm(time.strptime(sys.argv[1], "%Y-%m-%dT%H:%M:%SZ")))' "$DEADLINE")"
assert_has "$(sk_state ".messages.C001[] | select(.ts == \"$ASK_TS\") | .text")" \
  "It stands at <!date^$DEADLINE_EPOCH^{date_short_pretty} at {time}|$DEADLINE> unless you reply in this thread." \
  "the deadline is Slack's date token, shown in the owner's own time zone, the stamp its fallback"
sk_poll "$ROOT"
assert_eq "$(sk_state '[.messages.C001[] | select(.text | startswith("<@U001>"))] | length')" "1" "the ask is posted once"
R1="$(sk_inject C001 U002 'keep' "$ASK_TS")"
sk_poll "$ROOT"
assert_eq "$(answers "$ROOT")" "$ASK text owner C001:$R1 keep" "the first reply lands as the owner's answer with its delivery id"
R2="$(sk_inject C001 U001 'and keep the tests' "$ASK_TS")"
sk_poll "$ROOT"
assert_eq "$(answers "$ROOT")" "$ASK text owner C001:$R1 keep
$ASK text owner C001:$R2 and keep the tests" "both replies land once as answers to the ask"
assert_eq "$(sk_reactions C001 "$R1") $(sk_reactions C001 "$R2")" "eyes eyes" "both answers get eyes"
assert_eq "$(sk_lm "$ROOT" pending --item overseer --to owner | jq -r '.id')" "$ASK" "an answered ask stays pending"
assert_eq "$(sk_state "[.messages.C001[] | select(.user == \"UBOT\" and .thread_ts == \"$ASK_TS\")] | length")" "0" "the relay posts no text when it delivers a reply"
sk_lm "$ROOT" notice --item overseer --to owner --ref "$ASK" \
  --file "$(sk_text clarify 'What did you decide or do?')" >"$SK_TMP/clarification.out"
sk_poll "$ROOT"
sk_poll "$ROOT"
assert_eq "$(sk_state '[.messages.C001[] | select(.text == "What did you decide or do?") | .thread_ts] | join(" ")')" \
  "$ASK_TS" "a clarification notice reaches the original ask thread once"
ISSUE_URL=https://linear.app/fixture/issue/BRAD-1
ASK_BODY="$(sk_state ".messages.C001[] | select(.ts == \"$ASK_TS\") | .text")"
ASK_QUESTION='Cut the scanner?'
assert_has "$ASK_BODY" "[Referenced conversation](https://workspace.slack.com/archives/C001/p${TS1/./})" "the original ask links its referenced Slack conversation"
CONFIRMED_BODY="${ASK_BODY/"$ASK_QUESTION"/$ASK_QUESTION

[Owner Task issue]($ISSUE_URL)}"
confirm_ask_issue "$ROOT" "$ASK" "$ISSUE_URL" || exit 1
sk_ctl /_test/calls-reset >/dev/null || exit 1
sk_poll "$ROOT"
assert_eq "$RC|$(calls_of chat.update)|$(calls_of chat.postMessage)|$(sk_state ".messages.C001[] | select(.ts == \"$ASK_TS\") | [.body_arg, .text] | join(\"|\")")" \
  "0|1|0|markdown_text|$CONFIRMED_BODY" "an issue confirmed after posting edits the original ask with one link and sends no reply"
sk_poll "$ROOT"
assert_eq "$RC|$(calls_of chat.update)|$(calls_of chat.postMessage)" "0|1|0" "restart neither edits the ask again nor sends a link reply"
assert_eq "$(answers "$ROOT" | wc -l | tr -d ' ')" "2" "a replay lands no extra answer"
sk_lm "$ROOT" resolve --item overseer --id "$ASK" >/dev/null
assert_eq "$(sk_lm "$ROOT" pending --item overseer --to owner)" "" "explicit resolve drops the answered ask"
sk_poll "$ROOT"
assert_eq "$(jq -c '.open_asks' "$ROOT/tmp/slack/status.json")" "[]" "explicit close leaves no open ask in relay status"
sk_poll "$ROOT"
assert_eq "$(jq -s --arg id "$ASK" '[.[] | select(.t == "resolved" and .id == $id)] | length' "$(sk_journal "$ROOT")")" "1" "restart consumes the close once"

# --- a refused edit records the Slack cause ----------------------------------
sk_lm "$ROOT" ask --item overseer --to owner --reserved --file "$(sk_text issue-refused 'Hold the scanner?')" --options hold,cut >"$SK_TMP/issue-refused.out" || exit 1
REFUSED_ASK="$(sed 's/^id=//' "$SK_TMP/issue-refused.out")"
sk_poll "$ROOT"
REFUSED_TS="$(sk_state '.messages.C001[] | select(.text | contains("Hold the scanner?")) | .ts')"
REFUSED_URL=https://linear.app/fixture/issue/BRAD-2
sk_ctl /_test/fault "{\"method\":\"chat.update\",\"ts\":\"$REFUSED_TS\",\"error\":\"cant_update_message\"}" >/dev/null || exit 1
confirm_ask_issue "$ROOT" "$REFUSED_ASK" "$REFUSED_URL" || exit 1
sk_ctl /_test/calls-reset >/dev/null || exit 1
sk_poll "$ROOT"
assert_eq "$RC" "0" "a permanent edit refusal leaves the relay poll healthy"
sk_poll "$ROOT"
assert_eq "$RC|$(calls_of chat.update)|$(calls_of chat.postMessage)" \
  "0|1|0" "a refused edit posts nothing and stays settled across restart"
assert_eq "$(jq -r --arg id "$REFUSED_ASK:issue" 'select(.t == "out" and .id == $id and .state == "refused") | [.reason, .error] | join("|")' "$(sk_journal "$ROOT")")" \
  "slack-api-failed|cant_update_message" "the relay journals Slack's edit refusal and error"
sk_lm "$ROOT" resolve --item overseer --id "$REFUSED_ASK" >/dev/null || exit 1

# --- a chat answer and a deadline default appear in the thread ------------------
sk_lm "$ROOT" ask --item overseer --to owner --file "$(sk_text q2 'Merge now?')" --options yes,no --recommend no --effect none >"$SK_TMP/ask2.out"
ASK2="$(sed 's/^id=//' "$SK_TMP/ask2.out")"
sk_poll "$ROOT"
ASK2_TS="$(sk_state '.messages.C001[] | select(.text | contains("Merge now?")) | .ts')"
sk_lm "$ROOT" resolve --item overseer --id "$ASK2" --text "$(sk_text a2 'yes, after lunch')" >/dev/null
sk_poll "$ROOT"
assert_has "$(posts C001)" "$ASK2_TS | Answered in the chat: yes, after lunch" "an answer typed in the chat is shown in the ask's thread"
# Jarvis keys the owner's chat answer for its own watch; the words still show.
sk_lm "$ROOT" ask --item overseer --to owner --file "$(sk_text q2j 'Ship the fix?')" --options yes,no --recommend no --effect none >"$SK_TMP/ask2j.out"
ASK2J="$(sed 's/^id=//' "$SK_TMP/ask2j.out")"
sk_poll "$ROOT"
ASK2J_TS="$(sk_state '.messages.C001[] | select(.text | contains("Ship the fix?")) | .ts')"
sk_lm "$ROOT" resolve --item overseer --id "$ASK2J" --text "$(sk_text a2j 'yes')" --sender owner --delivery-id "jarvis-answer-$ASK2J-0123456789ab" >/dev/null
sk_poll "$ROOT"
assert_has "$(posts C001)" "$ASK2J_TS | Answered in the chat: yes" "an answer Jarvis keys for its watch is shown as a chat answer"

# Slack-thread output distinguishes each send answer from a resolve note,
# including independent revisions while a Slack-answered ask is still open.
answer_origins() { # ASSERTION ROOT CHANNEL PREFIX [ROW]
  local assertion="$1" root="$2" channel="$3" prefix="$4" only="${5:-}"
  local name origin revision close before expected ask ts note sources
  while IFS='|' read -r name origin revision close before expected sources; do
    [ -z "$only" ] || [ "$name" = "$only" ] || continue
    sk_lm "$root" ask --item overseer --to owner --reserved --file "$(sk_text "$prefix-$name" "Answer origin $prefix-$name?")" --options approve,cancel >"$SK_TMP/$prefix-$name.out" || return 1
    ask="$(sed 's/^id=//' "$SK_TMP/$prefix-$name.out")"
    sk_poll "$root"
    ts="$(sk_state ".messages.${channel}[] | select(.text | contains(\"Answer origin $prefix-$name?\")) | .ts")"
    [ -n "$ts" ] || { bad "[$prefix-$name] posts the question before answering"; return 1; }
    note=approve
    if [ "$origin" = slack ]; then
      sk_inject "$channel" U001 'approve' "$ts" >/dev/null || return 1
      sk_poll "$root"
    elif [ "$origin" = chat ]; then
      sk_lm "$root" send --item overseer --re "$ask" --file "$(sk_text "$prefix-send-$name" approve)" >/dev/null || return 1
      sk_poll "$root"
    fi
    if [ "$revision" = chat ]; then
      sk_lm "$root" send --item overseer --re "$ask" --file "$(sk_text "$prefix-revision-$name" cancel)" >/dev/null || return 1
      sk_poll "$root"
    elif [ "$revision" = slack ]; then
      sk_inject "$channel" U001 'cancel' "$ts" >/dev/null || return 1
      sk_poll "$root"
    fi
    [ "$RC" -eq 0 ] || return 1
    assert_eq "$(jq -c '.open_asks' "$root/tmp/slack/status.json")" "[\"$ask\"]" "[$prefix-$name] leaves the question open for revisions"
    # Controls target the final thread assertion; normal rows also prove
    # that a send revision reaches Slack before the close exists.
    if [ -z "$only" ]; then
      "$assertion" "$(sk_state ".messages.${channel}[] | select(.user == \"UBOT\" and .thread_ts == \"$ts\") | .text")" \
        "$before" "[$prefix-$name] posts independent chat answers before closure"
    fi
    if [ "$origin" = slack ] || [ "$revision" = slack ]; then
      note="Owner already answered in Slack; closer record for ask $ask."
    fi
    if [ "$close" = explicit ]; then
      sk_lm "$root" resolve --item overseer --id "$ask" >/dev/null || return 1
    else
      sk_lm "$root" resolve --item overseer --id "$ask" --text "$(sk_text "$prefix-close-$name" "$note")" >/dev/null || return 1
    fi
    sk_poll "$root"
    assert_eq "$RC=$(jq -c '.open_asks' "$root/tmp/slack/status.json")" "0=[]" "[$prefix-$name] closes the question in relay status"
    assert_eq "$(jq -sc --arg re "$ask" '[.[] | select(.kind == "answer" and .re == $re) | .answer_source]' "$(sk_box "$root")/to-lane.jsonl")" \
      "$sources" "[$prefix-$name] mailbox identifies each answer's producing verb"
    "$assertion" "$(sk_state ".messages.${channel}[] | select(.user == \"UBOT\" and .thread_ts == \"$ts\") | .text")" \
      "$expected" "[$prefix-$name] posts only an answer the owner gave outside Slack"
    sk_poll "$root"
    "$assertion" "$(sk_state ".messages.${channel}[] | select(.user == \"UBOT\" and .thread_ts == \"$ts\") | .text")" \
      "$expected" "[$prefix-$name] preserves the thread text across restart"
    assert_eq "$(jq -s --arg id "$ask" '[.[] | select(.t == "resolved" and .id == $id)] | length' "$(sk_journal "$root")")" \
      "1" "[$prefix-$name] consumes closure once across restart"
  done <<'ANSWER_ORIGINS'
empty-explicit|none|none|explicit|||[]
slack-note|slack|none|text|||["send","resolve"]
chat-note|none|none|text||Answered in the chat: approve|["resolve"]
chat-explicit|chat|none|explicit|Answered in the chat: approve|Answered in the chat: approve|["send"]
slack-chat-note|slack|chat|text|Answered in the chat: cancel|Answered in the chat: cancel|["send","send","resolve"]
chat-slack-note|chat|slack|text|Answered in the chat: approve|Answered in the chat: approve|["send","send","resolve"]
ANSWER_ORIGINS
}
answer_origins assert_eq "$ROOT" C001 origin || exit 1

# A voice host or bridge supplies a delivery id; only a complete option line
# from the ask may reach Slack, never that writer's header or instructions.
program_answers() { # ASSERTION ROOT CHANNEL PREFIX
  local assertion="$1" root="$2" channel="$3" prefix="$4" name choice expected ask ts text
  while IFS='|' read -r name choice expected; do
    sk_lm "$root" ask --item overseer --to owner --file "$(sk_text "$prefix-$name" "Program answer $prefix-$name?")" --options approve,cancel --recommend cancel --effect none >"$SK_TMP/$prefix-$name.out"
    ask="$(sed 's/^id=//' "$SK_TMP/$prefix-$name.out")"
    sk_poll "$root"
    ts="$(sk_state ".messages.${channel}[] | select(.text | contains(\"Program answer $prefix-$name?\")) | .ts")"
    text="$(sk_text "$prefix-answer-$name" "voice-request: caller=owner operation=$prefix-$name approved_at=now answer=chosen option=cancel
Follow .agents/skills/orch/references/communication-modes.md § Voice requests.
$choice
The owner chooses the ask's option \"approve\" and no other option.")"
    sk_lm "$root" resolve --item overseer --id "$ask" --text "$text" --delivery-id "$prefix-$name" >/dev/null
    sk_poll "$root"
    "$assertion" "$(sk_state ".messages.${channel}[] | select(.user == \"UBOT\" and .thread_ts == \"$ts\") | .text")" \
      "$expected" "a program answer [$prefix-$name] posts only its matching option or the outside-chat fallback"
  done <<'PROGRAM_ANSWERS'
approve|approve|Answered: approve.
unmatched|approved outside the chat|Answered outside the chat.
PROGRAM_ANSWERS
}
program_answers assert_eq "$ROOT" C001 program

sk_lm "$ROOT" ask --item overseer --to owner --file "$(sk_text q3 'Rotate the key?')" --options yes,no --recommend yes --effect none >"$SK_TMP/ask3.out"
ASK3="$(sed 's/^id=//' "$SK_TMP/ask3.out")"
sk_poll "$ROOT"
ASK3_TS="$(sk_state '.messages.C001[] | select(.text | contains("Rotate the key?")) | .ts')"
sk_lm "$ROOT" resolve --item overseer --id "$ASK3" --default >/dev/null
sk_poll "$ROOT"
assert_has "$(posts C001)" "$ASK3_TS | No answer by the deadline: yes stands." "a default resolution is shown in the thread"
R3="$(sk_inject C001 U001 'too late' "$ASK3_TS")"
sk_poll "$ROOT"
assert_eq "$(jq -cr --arg key "C001:$R3" 'select(.delivery_id == $key) | [.kind,.re,.sender,.text,.owner_question.text]' "$(sk_box "$ROOT")/to-lane.jsonl")" \
  "[\"answer\",\"$ASK3\",\"owner\",\"too late\",\"Rotate the key?\"]" "a reply after the default still answers the presenter-bound ask"
assert_eq "$(sk_lm "$ROOT" pending --item overseer --to owner | wc -l | tr -d ' ')" "0" "no ask is left open"

# --- a notice threads on its ref -----------------------------------------------
D1="$(jq -r 'select(.kind == "directive") | .id' "$(sk_box "$ROOT")/to-lane.jsonl" | sed -n '1p')"
sk_lm "$ROOT" notice --item overseer --to owner --ref "$D1" --file "$(sk_text n1 'Shipping.')" >/dev/null
sk_lm "$ROOT" notice --item overseer --to owner --file "$(sk_text n2 'Round done.')" >/dev/null
sk_poll "$ROOT"
assert_has "$(posts C001)" "$TS1 | Shipping." "a notice answering an owner note lands in that note's thread"
assert_has "$(posts C001)" "top | Round done." "a notice with no ref lands top-level"
assert_eq "$(sk_state '.messages.C001[] | select(.text == "Round done.") | .body_arg')" "markdown_text" "a notice is sent as markdown_text"
R0="$(sk_inject C001 U001 'and the docs' "$TS1")"
sk_poll "$ROOT"
D0="$(jq -r "select(.delivery_id == \"C001:$R0\") | .id" "$(sk_box "$ROOT")/to-lane.jsonl")"
sk_lm "$ROOT" notice --item overseer --to owner --ref "$D0" --file "$(sk_text n0 'Docs too.')" >/dev/null
sk_poll "$ROOT"
assert_has "$(posts C001)" "$TS1 | Docs too." "a notice answering an owner's reply in a thread lands in that thread"

# --- a report: uploaded with the notice as its comment, thread bound from the share
mkdir -p "$ROOT/tmp/progress-reports"
printf '# Progress\n\nAll green.\n' > "$ROOT/tmp/progress-reports/09-27-01-00.md"
sk_lm "$ROOT" notice --item overseer --to owner --attach "$ROOT/tmp/progress-reports/09-27-01-00.md" --file "$(sk_text n3 'Report: all green.')" >/dev/null
sk_poll "$ROOT"
assert_eq "$(sk_state '.uploads.F001')" "# Progress

All green." "the report file is uploaded whole"
SHARE_TS="$(sk_state '.messages.C001[] | select(.files != null) | .ts')"
assert_eq "$(sk_state ".messages.C001[] | select(.ts == \"$SHARE_TS\") | [.text, .files[0].id, .files[0].title] | join(\" \")")" \
  "Report: all green. F001 09-27-01-00.md" "the share carries the notice text as its comment"
sk_poll "$ROOT"
assert_eq "$(jq -r 'select(.t == "bound") | [.file, .ts] | join(" ")' "$(sk_journal "$ROOT")")" "F001 $SHARE_TS" \
  "the next poll binds the report's thread from the share message"
R4="$(sk_inject C001 U001 'good report' "$SHARE_TS")"
sk_poll "$ROOT"
assert_has "$(directives "$ROOT")" "C001:$R4 good report" "a reply under the report is a directive"

# --- a non-owner and an empty message: one reply each, nothing routed -------------
N1="$(sk_inject C001 U999 'let me in')"
F1="$(sk_inject C001 U001 '')"
sk_poll "$ROOT"
sk_poll "$ROOT"
assert_has "$(posts C001)" "$N1 | Only the channel's owners steer this session; this message is not routed." "a non-owner gets one reply"
assert_has "$(posts C001)" "$F1 | Only text and files are routed; this message has neither." "a message with no text and no file gets one reply"
assert_eq "$(sk_state '[.messages.C001[] | select(.text | startswith("Only"))] | length')" "2" "each is answered once"
assert_lacks "$(directives "$ROOT")" "$N1" "the non-owner's message is not routed"
assert_lacks "$(directives "$ROOT")" "$F1" "the empty message is not routed"
B1="$(sk_inject C001 U001 'broadcast' "$TS1" '"subtype": "thread_broadcast"')"
sk_event "$ROOT" C001 "$B1"
assert_eq "$(jq -s --arg d "C001:$B1" --arg ts "$TS1" '[.[] | select(.delivery_id == $d) | {text, thread_ts, parent_ts: .parent.ts}] == [{text:"broadcast", thread_ts:$ts, parent_ts:$ts}]' "$(sk_box "$ROOT")/to-lane.jsonl")" \
  "true" "an owner thread broadcast routes once with its thread pointer"
B2="$(sk_inject C001 U999 'non-owner broadcast' "$TS1" '"subtype": "thread_broadcast"')"
sk_event "$ROOT" C001 "$B2"
assert_eq "$(jq -s --arg d "C001:$B2" '[.[] | select(.delivery_id == $d)] | length' "$(sk_box "$ROOT")/to-lane.jsonl")|$(sk_state '.messages.C001[-1].text')" \
  "0|Only the channel's owners steer this session; this message is not routed." "a non-owner thread broadcast receives NOT_OWNER and no directive"

# --- an owner's files: saved under tmp/slack/files, each named in the envelope -------
text_of() { jq -r --arg d "$2" 'select(.delivery_id == $d) | .text' "$(sk_box "$1")/to-lane.jsonl"; } # ROOT DELIVERY_ID
FILES_DIR="$ROOT/tmp/slack/files"
FM1="$(sk_inject C001 U001 'get this error, why' '' "\"files\": [$(sk_file F901 'shots/shot one.png' image/png 'png bytes one'), $(sk_file F902 err.log text/plain 'log line two')]")"
sk_poll "$ROOT"
assert_eq "$RC=$(text_of "$ROOT" "C001:$FM1")" "0=get this error, why
$FILES_DIR/F901-shots_shot_one.png
$FILES_DIR/F902-err.log" "an owner's message lands with the saved path of each file, one line each, the name made one path component"
assert_eq "$(cat "$FILES_DIR/F901-shots_shot_one.png")|$(cat "$FILES_DIR/F902-err.log")" "png bytes one|log line two" \
  "each saved file holds the bytes Slack served"
assert_eq "$(sk_mode "$FILES_DIR") $(sk_mode "$FILES_DIR/F901-shots_shot_one.png")" "700 600" "the directory is 700 and each file 600"
sk_ctl /_test/fault '{"method": "download", "status": 403}' >/dev/null
sk_ctl /_test/fault '{"method": "download", "signin": true, "times": 2}' >/dev/null
FM2="$(sk_inject C001 U001 'and this one' '' "\"files\": [$(sk_file F903 a.png image/png 'x')]")"
FM3="$(sk_inject C001 U001 '' '' "\"files\": [$(sk_file F904 b.png image/png 'y')]")"
FM4="$(sk_inject C001 U001 '' '' '"files": [{"id": "F777"}]')"
FM9="$(sk_inject C001 U001 '' '' "\"files\": [$(sk_file F910 own.html text/html '<p>own</p>')]")"
sk_poll "$ROOT"
assert_eq "$RC=$(text_of "$ROOT" "C001:$FM2")" "0=and this one
file F903 not fetched: HTTP 403" "a refused download lands the message with the file id and the HTTP status"
assert_eq "$(text_of "$ROOT" "C001:$FM3")" "file F904 not fetched: HTTP 200 sign-in page, the app needs files:read" \
  "Slack's sign-in page in place of a file names files:read, and a file with no text lands"
assert_eq "$(text_of "$ROOT" "C001:$FM4")" "file F777 not fetched: no download url" "a file Slack sends with no download url lands as its id"
assert_eq "$(text_of "$ROOT" "C001:$FM9")" "file F910 not fetched: HTTP 200 sign-in page, the app needs files:read" \
  "the sign-in page in place of an HTML file is refused by its size, not its type"
FM5="$(sk_inject C001 U001 '' '' "\"files\": [$(sk_file F905 page.html text/html '<p>owner page</p>')]")"
FM6="$(sk_inject C001 U001 '' '' "\"files\": [$(sk_file F906 "$(python3 -c 'print("n" * 300 + ".txt")')" text/plain 'long')]")"
sk_poll "$ROOT"
assert_eq "$(text_of "$ROOT" "C001:$FM5")|$(cat "$FILES_DIR/F905-page.html")" "$FILES_DIR/F905-page.html|<p>owner page</p>" \
  "an HTML file the owner sent is saved, not read as the sign-in page"
LONG_SAVED="$(text_of "$ROOT" "C001:$FM6")"
LONG_BASE="${LONG_SAVED##*/}"
assert_eq "${LONG_SAVED%/*}|${#LONG_BASE}|${LONG_BASE:0:8}|$(cat "$LONG_SAVED")" "$FILES_DIR|200|F906-nnn|long" \
  "a name past the file-name limit is cut to 200 characters, the file id first"
sk_ctl /_test/fault '{"method": "download", "cut": "length"}' >/dev/null
sk_ctl /_test/fault '{"method": "download", "cut": "chunked"}' >/dev/null
FM7="$(sk_inject C001 U001 'cut short' '' "\"files\": [$(sk_file F907 g.png image/png 'cut bytes one'), $(sk_file F908 h.png image/png 'cut bytes two')]")"
sk_poll "$ROOT"
FM7_TEXT="$(text_of "$ROOT" "C001:$FM7")"
assert_eq "$RC=$(sed -n '1,2p' <<<"$FM7_TEXT")" "0=cut short
file F907 not fetched: truncated 6 of 13 bytes" "a body short of its Content-Length is not saved, and its line counts the bytes"
assert_has "$(sed -n '3p' <<<"$FM7_TEXT")" "file F908 not fetched: download (IncompleteRead(" \
  "a chunked body cut short is not saved, and the relay goes on"
sk_ctl /_test/fault '{"method": "download", "chunked": true}' >/dev/null
FM8="$(sk_inject C001 U001 '' '' "\"files\": [$(sk_file F909 k.png image/png 'chunked bytes')]")"
sk_poll "$ROOT"
assert_eq "$RC=$(text_of "$ROOT" "C001:$FM8")|$(cat "$FILES_DIR/F909-k.png")" "0=$FILES_DIR/F909-k.png|chunked bytes" \
  "a whole chunked body with no Content-Length is saved with the bytes Slack served"
assert_eq "$(ls -A "$FILES_DIR" | sed 's/^F906-n*$/F906-long/' | tr '\n' ' ')" "F901-shots_shot_one.png F902-err.log F905-page.html F906-long F909-k.png " \
  "a download that failed or was cut leaves no file behind"

# --- catch-up over pages -------------------------------------------------------------
for n in 1 2 3 4 5; do sk_inject C001 U001 "note $n" >/dev/null; done
sk_poll "$ROOT"
assert_eq "$(directives "$ROOT" | sed -n 's/^C001:[0-9.]* \(note [0-9]\)$/\1/p' | tr '\n' ',')" "note 1,note 2,note 3,note 4,note 5," \
  "five messages over three pages land once each, in order"

# --- the crash between the mailbox append and the journal mark -----------------------
crash_gap() { # ROOT — the mark of the last delivery lost, the owner writes, the relay restarts
  local root="$1" m1 m2 channel
  channel="$(sk_channel "$1")"
  m1="$(sk_inject "$channel" U001 'before the crash')"
  sk_poll "$root"
  grep -v "\"ts\": \"$m1\"" "$(sk_journal "$root")" > "$SK_TMP/journal.cut"
  cp "$SK_TMP/journal.cut" "$(sk_journal "$root")"
  m2="$(sk_inject "$channel" U001 'during the gap')"
  sk_poll "$root"
  GAP_COUNT="$(directives "$root" | grep -cE "before the crash|during the gap")"
  GAP_ID_BEFORE="$(jq -r 'select(.kind == "directive" and .text == "before the crash") | .id' "$(sk_box "$root")/to-lane.jsonl")"
  GAP_ID_JOURNAL="$(jq -r "select(.t == \"in\" and .ts == \"$m1\") | .id" "$(sk_journal "$root")")"
}
crash_gap "$ROOT"
assert_eq "$GAP_COUNT" "2" "each note arrives once across the crash"
assert_eq "$GAP_ID_JOURNAL" "$GAP_ID_BEFORE" "the replayed delivery is journaled under the envelope that landed first"

# --- a second relay on the same checkout is refused ------------------------------------
sk_relay_start "$ROOT"
sk_poll "$ROOT"
assert_eq "$RC=${ERR1%% pid=*}" "2=slack: relay-running=$ROOT" "a second relay on the checkout is refused by the lock"
sk_relay_stop

# --- reconnect catch-up does not re-read a thread past SLACK_THREAD_DAYS ---------------
GAMMA="$(sk_new_root gamma)"
sk_bind "$GAMMA"
OLD_TS="$(python3 -c 'import time; print("%.6f" % (time.time() - 8 * 86400))')"
sk_rebind_at "$GAMMA" "$(python3 -c 'import time; print("%.6f" % (time.time() - 9 * 86400))')"
OLD="$(sk_inject C002 U001 'an old topic' '' "\"ts\": \"$OLD_TS\"")"
sk_inject C002 U001 'reply under the old one' "$OLD" >/dev/null
YOUNG="$(sk_inject C002 U001 'a young topic')"
sk_poll "$GAMMA"
assert_eq "$(directives "$GAMMA" | wc -l | tr -d ' ')" "2" \
  "both topics land as directives, and the reply under the thread past SLACK_THREAD_DAYS, read in the same history, is not routed"
YR="$(sk_inject C002 U001 'reply under the young one' "$YOUNG")"
sk_poll "$GAMMA"
assert_eq "$(directives "$GAMMA" | sed -n '3p')" "C002:$YR reply under the young one" "the history read routes the reply under the young thread"
assert_eq "$(directives "$GAMMA" | wc -l | tr -d ' ')" "3" "the reply under the old thread stays unrouted"

# --- a secret value is refused, journaled, never posted --------------------------------
sk_lm "$GAMMA" notice --item overseer --to owner --file "$(sk_text s1 'token xoxb-0123456789-abcdefghij')" >/dev/null
sk_poll "$GAMMA"
SECRET_ID="$(jq -r 'select(.kind == "notice") | .id' "$(sk_box "$GAMMA")/to-overseer.jsonl")"
assert_eq "$RC=$(sed -n '/^slack: secret-value=/p' <<<"$ERR")" "0=slack: secret-value=id=$SECRET_ID" "a notice matching the secret-value pattern is refused by id"
assert_eq "$(sk_state '[.messages.C002[] | select(.text | contains("xoxb"))] | length')" "0" "nothing matching the pattern is posted"
assert_eq "$(jq -r "select(.t == \"out\" and .id == \"$SECRET_ID\") | .state" "$(sk_journal "$GAMMA")")" "refused" "the refusal is journaled"
refused_line() { jq -r "select(.t == \"out\" and .id == \"$2\" and .state != \"inflight\" and .state != \"progress\") | [.state, .reason] | join(\" \")" "$(sk_journal "$1")"; } # ROOT ID
notice_id() { jq -r "select(.text == \"$2\") | .id" "$(sk_box "$1")/to-overseer.jsonl"; } # ROOT TEXT
mkdir -p "$GAMMA/tmp/progress-reports"
LEAK="$GAMMA/tmp/progress-reports/leak.md"
printf 'ghp_%s\n' "abcdefghijklmnopqrstuvwxyz0123456789" > "$LEAK"
sk_lm "$GAMMA" notice --item overseer --to owner --attach "$LEAK" --file "$(sk_text s3 'Clean report.')" >/dev/null
sk_poll "$GAMMA"
LEAK_ID="$(notice_id "$GAMMA" 'Clean report.')"
assert_eq "$RC=$(sed -n '/^slack: secret-value=/p' <<<"$ERR")" "0=slack: secret-value=id=$LEAK_ID file=$LEAK" "a report whose file matches the pattern is refused by id and file"
assert_eq "$(refused_line "$GAMMA" "$LEAK_ID")" "refused secret-value" "the file's refusal is journaled"
assert_eq "$(sk_state '[.uploads[] | select(contains("ghp_"))] | length')" "0" "nothing matching the pattern is uploaded"
GONE="$GAMMA/tmp/progress-reports/gone.md"
printf '# Gone\n' > "$GONE"
sk_lm "$GAMMA" notice --item overseer --to owner --attach "$GONE" --file "$(sk_text s4 'Missing report.')" >/dev/null
rm -f -- "${GONE:?}"
sk_poll "$GAMMA"
assert_eq "$RC=$ERR1" "0=slack: file-unreadable=$GONE" "a report whose file is gone is refused"
assert_eq "$(refused_line "$GAMMA" "$(notice_id "$GAMMA" 'Missing report.')")" "refused file-unreadable" "the unreadable file is journaled refused"
LONG="$(python3 -c 'print("x" * 12001)')"
sk_lm "$GAMMA" notice --item overseer --to owner --file "$(sk_text s5 "$LONG")" >/dev/null
sk_poll "$GAMMA"
LONG_ID="$(notice_id "$GAMMA" "$LONG")"
assert_eq "$RC=$(refused_line "$GAMMA" "$LONG_ID")=$(sk_state '[.messages.C002[] | select(.body_arg == "markdown_text" and (.text | test("^[^\\n]*[0-9]+/[0-9]+\\n\\n"))) | .body_arg] | unique | join(" ")')" \
  "0=resolved =markdown_text" "a notice past the cap lands as standard Markdown continuations"
sk_lm "$GAMMA" ask --item overseer --to owner --file "$(sk_text s7 "q$LONG")" --options a,b --recommend a --effect none >"$SK_TMP/ask-long.out"
LONG_ASK="$(sed 's/^id=//' "$SK_TMP/ask-long.out")"
LONG_ASK_POSTS="$(sk_state '[.calls[] | select(. == "chat.postMessage")] | length')"
sk_poll "$GAMMA"
assert_eq "$RC=$(refused_line "$GAMMA" "$LONG_ASK")=$(jq -cs --arg id "$LONG_ASK" '[.[] | select(.t == "out" and .id == $id) | .state]' "$(sk_journal "$GAMMA")")=$(sk_state '[.calls[] | select(. == "chat.postMessage")] | length')" \
  "0=refused text-too-long=[\"refused\"]=$LONG_ASK_POSTS" "an oversized ask refuses before API writes, open delivery or continuation state"
LONG_REPORT="$GAMMA/tmp/progress-reports/long.md"
printf '# Long\n' > "$LONG_REPORT"
UPLOADS="$(sk_state '.uploads | length')"
sk_lm "$GAMMA" notice --item overseer --to owner --attach "$LONG_REPORT" --file "$(sk_text s6 "y$LONG")" >/dev/null
sk_poll "$GAMMA"
LONG_FILE_ID="$(notice_id "$GAMMA" "y$LONG")"
assert_eq "$RC=$(jq -r "select(.t == \"out\" and .id == \"$LONG_FILE_ID\" and .state != \"inflight\" and .state != \"progress\") | .state" "$(sk_journal "$GAMMA")")=$(sk_state '.uploads | length')" \
  "0=file=$((UPLOADS + 1))" "a notice past the cap beside a report uploads with it as the comment, the cap being markdown_text's alone"

# --- a 429 ends a catch-up read unretried; a post's 429 is honoured by Retry-After ----------
delivered() { jq -s --arg d "$2" '[.[] | select(.delivery_id == $d)] | length' "$(sk_box "$1")/to-lane.jsonl"; } # ROOT ID
sk_ctl /_test/calls-reset >/dev/null
sk_ctl /_test/fault '{"method": "conversations.history", "status": 429, "retry_after": 0, "times": 1}' >/dev/null
L1="$(sk_inject C002 U001 'after the limit')"
sk_poll "$GAMMA"
assert_eq "$RC=$ERR1=$(calls_of conversations.history)=$(delivered "$GAMMA" "C002:$L1")" "0=slack: slack-rate-limited=conversations.history=1=0" \
  "a 429 history read ends the catch-up unretried and the poll exits 0, the message behind it unread"
sk_poll "$GAMMA"
assert_eq "$(delivered "$GAMMA" "C002:$L1")" "1" "the next poll delivers the message behind the 429 once"
sk_lm "$GAMMA" notice --item overseer --to owner --file "$(sk_text s8 'Posted past the limit.')" >/dev/null
sk_ctl /_test/calls-reset >/dev/null
sk_ctl /_test/fault '{"method": "chat.postMessage", "status": 429, "retry_after": 0, "times": 1}' >/dev/null
sk_poll "$GAMMA"
assert_eq "$RC=$(calls_of chat.postMessage)=$(asks C002 'Posted past the limit.')" "0=2=1" \
  "a 429 post is retried after Retry-After in the same poll and lands once"

# --- owners re-resolved from the setting before delivery -----------------------------------
sk_poll "$GAMMA" SLACK_OWNERS="$OWNER"
assert_eq "$(jq -r '[(.owners | join(",")), (.owner_ids | keys | join(","))] | join(" ")' "$GAMMA/tmp/slack/binding.json")" \
  "$OWNER $OWNER" "a changed SLACK_OWNERS rewrites the binding's owners and ids"
X1="$(sk_inject C002 U002 'still me?')"
sk_poll "$GAMMA" SLACK_OWNERS="$OWNER"
assert_has "$(posts C002)" "$X1 | Only the channel's owners steer this session" "a removed owner loses routing at that poll"

# --- a post Slack refuses fails the poll and is made again on the next -----------------------
sk_lm "$GAMMA" ask --item overseer --to owner --file "$(sk_text q5 'Refused once?')" --options a,b --recommend a --effect none >"$SK_TMP/ask5.out"
ASK5="$(sed 's/^id=//' "$SK_TMP/ask5.out")"
sk_ctl /_test/fault '{"method": "chat.postMessage", "error": "not_in_channel", "times": 1}' >/dev/null
sk_poll "$GAMMA"
assert_eq "$RC=$ERR1" "1=slack: slack-api-failed=chat.postMessage error=not_in_channel id=$ASK5 root=$GAMMA" \
  "a post Slack refuses fails the poll, naming the error and the envelope"
assert_eq "$(jq -r '.last_poll_ok' "$GAMMA/tmp/slack/status.json")" "false" "the status record reads the poll as failed"
sk_run -- listen --status --root "$GAMMA"
assert_has "$(printf '%s' "$OUT" | sed -n '1p')" " state=failing " "the doctor row reads failing"
assert_has "$(printf '%s' "$OUT" | sed -n '1p')" " fix=slack-api-failed=chat.postMessage error=not_in_channel id=$ASK5" \
  "the row's fix names the Slack error and the envelope"
assert_eq "$(jq -r "select(.t == \"out\" and .id == \"$ASK5\") | .state" "$(sk_journal "$GAMMA")" | wc -l | tr -d ' ')" "2" \
  "the refused post records its in-flight and retry lines"
sk_poll "$GAMMA"
assert_eq "$RC=$(asks C002 'Refused once?')" "0=1" "the next poll posts the ask and exits 0"

# --- a post the network refused is made again; a lost response is journaled unknown ----------
sk_lm "$GAMMA" ask --item overseer --to owner --file "$(sk_text q6 'Refused connection?')" --options a,b --recommend a --effect none >"$SK_TMP/ask6.out"
ASK6="$(sed 's/^id=//' "$SK_TMP/ask6.out")"
sk_ctl /_test/fault '{"method": "chat.postMessage", "refuse": true, "times": 1}' >/dev/null
sk_poll "$GAMMA"
assert_eq "$RC=${ERR1%% *}" "1=slack:" "a refused connection fails the poll"
# The reserved non-listening port can time out on macOS. The transport key,
# envelope and root are the contract, not the operating system's error text.
assert_eq "${ERR1%% (*}|${ERR1##*)}" "slack: slack-unreachable=chat.postMessage| id=$ASK6 root=$GAMMA" \
  "the unsent request has the unreachable key, naming the envelope and root"
assert_eq "$(jq -r "select(.t == \"out\" and .id == \"$ASK6\") | .state" "$(sk_journal "$GAMMA")" | wc -l | tr -d ' ')" "2" \
  "a request Slack never received records its in-flight and retry lines"
sk_poll "$GAMMA"
assert_eq "$RC=$(asks C002 'Refused connection?')" "0=1" "the next poll posts the ask"
sk_lm "$GAMMA" ask --item overseer --to owner --file "$(sk_text q7 'Lost response?')" --options a,b --recommend a --effect none >"$SK_TMP/ask7.out"
ASK7="$(sed 's/^id=//' "$SK_TMP/ask7.out")"
sk_ctl /_test/fault '{"method": "chat.postMessage", "drop": true, "times": 1}' >/dev/null
sk_poll "$GAMMA"
assert_eq "$RC=${ERR1%%=*}" "0=slack: slack-response-lost" "a dropped response is reported and the poll goes on"
assert_eq "$(jq -r "select(.t == \"out\" and .id == \"$ASK7\" and .state != \"inflight\") | .state" "$(sk_journal "$GAMMA")")" "unknown" "the lost response is journaled unknown"
sk_poll "$GAMMA"
assert_eq "$(asks C002 'Lost response?')" "0" "an unknown post is never repeated"
sk_run -- listen --status --root "$GAMMA"
assert_has "$(printf '%s' "$OUT" | sed -n '1p')" " oldest_unknown=$ASK7 " "the doctor row names the oldest unknown post"

# --- a refused history read fails the poll ---------------------------------------------------------
sk_ctl /_test/fault '{"method": "conversations.history", "error": "channel_not_found", "times": 1}' >/dev/null
sk_poll "$GAMMA"
assert_eq "$RC=$ERR1=$(jq -r '.last_poll_ok' "$GAMMA/tmp/slack/status.json")" \
  "1=slack: slack-api-failed=conversations.history error=channel_not_found root=$GAMMA=false" "a refused history read fails the poll and its record"
sk_poll "$GAMMA"
assert_eq "$RC=$(jq -r '.last_poll_ok' "$GAMMA/tmp/slack/status.json")" "0=true" "the next poll succeeds"

# --- a first start: Slack from the binding moment, the mailbox from its committed position -------
for n in 1 2 3; do sk_inject C777 U001 "history $n" >/dev/null; done
PRE_PARENT="$(sk_inject C777 U001 'An adopted topic.')"
PRE_REPLY="$(sk_inject C777 U001 'A reply before binding.' "$PRE_PARENT")"
DELTA="$(sk_new_root delta)"
legacy_mailbox "$DELTA" || exit 1
sk_lm "$DELTA" notice --item overseer --to owner --file "$(sk_text n5 'Old notice.')" >/dev/null
mkdir -p "$DELTA/tmp/progress-reports"
printf '# Old report\n' > "$DELTA/tmp/progress-reports/old.md"
sk_lm "$DELTA" notice --item overseer --to owner --attach "$DELTA/tmp/progress-reports/old.md" --file "$(sk_text n6 'Old report.')" >/dev/null
sk_lm "$DELTA" ask --item overseer --to owner --file "$(sk_text q8 'Still open?')" --options a,b --recommend a --effect none >/dev/null
sk_run -- setup --root "$DELTA" --take C777
assert_eq "$RC" 0 "a channel with history is adopted"
sk_poll "$DELTA"
assert_eq "$(asks C777 'Old notice.')=$(asks C777 'Old report.')=$(asks C777 'Still open?')" "0=0=1" \
  "the mailbox's past notices and report are not posted; its open ask is"
assert_eq "$(jq -c 'select(.t == "start") | .position["to-overseer"].count' "$(sk_journal "$DELTA")" | tr '\n' ' ')" "3 " \
  "the start journals the mailbox's committed position once"
H4="$(sk_inject C777 U001 'history 4')"
sk_lm "$DELTA" notice --item overseer --to owner --file "$(sk_text n7 'New notice.')" >/dev/null
sk_poll "$DELTA"
assert_eq "$(directives "$DELTA" | tail -n 1)" "C777:$H4 history 4" "the next message is routed"
assert_eq "$(asks C777 'New notice.')" "1" "a notice written after the start is posted"

# --- the first start's mailbox floor is the committed position, not the clock's second ----------
# cutoff_poll ROOT EPOCH — one real RootRelay poll, its clock held at EPOCH.
cutoff_poll() {
  RC=0
  env -i PATH="$PATH" HOME="$SK_TMP/home" LANG=C PYTHONDONTWRITEBYTECODE=1 \
    GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" \
    SLACK_ORCH_DIR="$SK_ROOT/skills/orch" SLACK_LINEAR_DIR="$SK_LINEAR_STUB" \
    SLACK_BOT_TOKEN="$SK_TOKEN" SLACK_OWNERS="$OWNERS" SLACK_API_URL="$SK_URL" \
    python3 - "${SK_BIN%/*}/lib" "$1" "$2" 2>"$SK_TMP/err" <<'PY' || RC=$?
import sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
from api import Slack
from relay import RootRelay
from settings import load, load_presence
root, now = Path(sys.argv[2]), float(sys.argv[3])
settings = load()
RootRelay(root, settings, load_presence(root), Slack(settings.token, settings.api_url), lambda: now).poll("UBOT")
PY
  ERR1="$(sed -n '1p' "$SK_TMP/err")"
}
CUT="$(sk_new_root cutoff-second)"
sk_bind "$CUT"
CUT_CH="$(sk_channel "$CUT")"
sk_lm "$CUT" notice --item overseer --to owner --file "$(sk_text cut1 'Written in the start second.')" >/dev/null
CUT_AT="$(jq -r 'select(.text == "Written in the start second.") | .at | fromdateiso8601' "$(sk_box "$CUT")/to-overseer.jsonl")" || exit 1
cutoff_poll "$CUT" "$CUT_AT"
assert_eq "$RC=$(asks "$CUT_CH" 'Written in the start second.')" "0=0" \
  "a notice already in the mailbox, stamped in the start's own second, is not posted"
LATE="$(sk_new_root cutoff-late)"
sk_bind "$LATE"
LATE_CH="$(sk_channel "$LATE")"
# The relay's clock runs a minute ahead of lane-mail's, so the notice is
# stamped before the start and appended after it.
LATE_AT=$(( $(date -u +%s) + 60 ))
cutoff_poll "$LATE" "$LATE_AT"
sk_lm "$LATE" notice --item overseer --to owner --file "$(sk_text cut2 'Stamped before the start.')" >/dev/null
cutoff_poll "$LATE" "$LATE_AT"
assert_eq "$RC=$(asks "$LATE_CH" 'Stamped before the start.')" "0=1" \
  "a notice stamped before the start and appended after it is posted"

# --- a first start over a damaged mailbox line still delivers and seeds --------------------------
DAMAGE="$(sk_new_root cutoff-damage)"
sk_bind "$DAMAGE"
DAMAGE_CH="$(sk_channel "$DAMAGE")"
sk_lm "$DAMAGE" notice --item overseer --to owner --file "$(sk_text cut3 'Before the damage.')" >/dev/null
printf '{"broken\n' >> "$(sk_box "$DAMAGE")/to-overseer.jsonl"
DAMAGE_TS="$(sk_inject "$DAMAGE_CH" U001 'Delivered past the damage.')"
sk_poll "$DAMAGE"
assert_eq "$(directives "$DAMAGE")|$(jq -c 'select(.t == "start") | .position["to-overseer"].count' "$(sk_journal "$DAMAGE")")" \
  "$DAMAGE_CH:$DAMAGE_TS Delivered past the damage.|2" \
  "a damaged line refuses no seed: the owner message lands and the start counts the damaged line"

# --- a refused position read delivers owner messages and leaves the seed to a later poll ---------
# Each mode refuses the position read while tmp/position-refused stands, and
# counts each attempt in tmp/position-reads: the store's own read refused, or
# the mailbox's initialization timing out. A live delivery attempts none.
while IFS='|' read -r mode reason; do
  case "$mode" in
    store)
      sk_store_mutant "" '    validate_mailbox(box)
    _, snapshots = stable_snapshots(box, time.monotonic() + timeout)' '    validate_mailbox(box)
    with open(box.parent.parent / "position-reads", "a") as reads:
        reads.write("read\n")
    if (box.parent.parent / "position-refused").exists():
        raise OSError("position-refused")
    _, snapshots = stable_snapshots(box, time.monotonic() + timeout)' ;;
    init)
      sk_mutant init-timeout mailbox.py '                definitions = subprocess\.run\(' \
        '                with open(self.root / "tmp/position-reads", "a") as reads:\n                    reads.write("read\\n")\n                if (self.root / "tmp/position-refused").exists():\n                    raise subprocess.TimeoutExpired("mailbox-definitions", 0)\n                definitions = subprocess.run(' ;;
  esac
  HELD="$(sk_new_root "cutoff-held-$mode")"
  sk_bind "$HELD"
  HELD_CH="$(sk_channel "$HELD")"
  touch "$HELD/tmp/position-refused"
  HELD_TS="$(sk_inject "$HELD_CH" U001 "Delivered while unseeded $mode.")"
  sk_lm "$HELD" notice --item overseer --to owner --file "$(sk_text "cut4-$mode" "Before the seed $mode.")" >/dev/null
  sk_poll "$HELD"
  case "$ERR" in *"lane-mail-failed=$reason"*) REFUSED=yes ;; *) REFUSED=no ;; esac
  assert_eq "$RC|$REFUSED|$(directives "$HELD")|$(jq -c 'select(.t == "start")' "$(sk_journal "$HELD")")" \
    "1|yes|$HELD_CH:$HELD_TS Delivered while unseeded $mode.|" \
    "$mode: a refused position read fails the poll, delivers the owner message and writes no start"
  READS="$(wc -l < "$HELD/tmp/position-reads" | tr -d ' ')"
  LIVE_TS="$(sk_inject "$HELD_CH" U001 "Live while unseeded $mode.")"
  sk_event "$HELD" "$HELD_CH" "$LIVE_TS"
  assert_eq "$RC|$(directives "$HELD" | tail -n 1)|$(( $(wc -l < "$HELD/tmp/position-reads") - READS ))" \
    "0|$HELD_CH:$LIVE_TS Live while unseeded $mode.|0" \
    "$mode: a live owner message while unseeded lands without a position read"
  rm -- "${HELD:?}/tmp/position-refused"
  sk_poll "$HELD"
  sk_lm "$HELD" notice --item overseer --to owner --file "$(sk_text "cut5-$mode" "After the seed $mode.")" >/dev/null
  sk_poll "$HELD"
  HELD_BOUND="$(jq -r .bound_at "$HELD/tmp/slack/binding.json")" || exit 1
  assert_eq "$RC|$(asks "$HELD_CH" "Before the seed $mode.")|$(asks "$HELD_CH" "After the seed $mode.")|$(jq -c 'select(.t == "start") | .position["to-overseer"].count' "$(sk_journal "$HELD")")|$(jq -r --arg bound "$HELD_BOUND" 'select(.t == "seen" and .ts == $bound) | .t' "$(sk_journal "$HELD")" | wc -l | tr -d ' ')" \
    "0|0|1|1|1" \
    "$mode: the next poll's seed passes over the mail already there and posts later mail, and the history seed is written once"
  sk_bin_reset
done <<'ROWS'
store|position-refused
init|timeout=30 command=mailbox-definitions
ROWS

# --- a journal seeded before positions keeps its clock floor -------------------------------------
CLOCK="$(sk_new_root cutoff-clock)"
sk_bind "$CLOCK"
CLOCK_CH="$(sk_channel "$CLOCK")"
sk_lm "$CLOCK" notice --item overseer --to owner --file "$(sk_text cut6 'Aged before the floor.')" >/dev/null
sk_lm "$CLOCK" notice --item overseer --to owner --file "$(sk_text cut7 'Named in the floor second.')" >/dev/null
sk_age_envelope "$CLOCK" "$(notice_id "$CLOCK" 'Aged before the floor.')" 60
CLOCK_ID="$(notice_id "$CLOCK" 'Named in the floor second.')"
CLOCK_AT="$(jq -r --arg id "$CLOCK_ID" 'select(.id == $id) | .at' "$(sk_box "$CLOCK")/to-overseer.jsonl")" || exit 1
jq -cn --arg ts "$(jq -r .bound_at "$CLOCK/tmp/slack/binding.json")" --arg at "$CLOCK_AT" --arg id "$CLOCK_ID" \
  '{t: "seen", ts: $ts}, {t: "start", at: $at, ids: [$id]}' > "$(sk_journal "$CLOCK")" || exit 1
sk_lm "$CLOCK" notice --item overseer --to owner --file "$(sk_text cut8 'Written after the floor.')" >/dev/null
sk_poll "$CLOCK"
assert_eq "$RC|$(asks "$CLOCK_CH" 'Aged before the floor.')|$(asks "$CLOCK_CH" 'Named in the floor second.')|$(asks "$CLOCK_CH" 'Written after the floor.')" \
  "0|0|0|1" \
  "a clock start from before positions passes over mail before its second and named in it, and posts later mail"

# --- a reply to a queued request accepted before the first poll posts -------------------------------
# One queue pass drains the request; the overseer's reply lands before the
# relay's first poll, which a later process runs.
QSEED="$(sk_new_root cutoff-queue)"
sk_bind "$QSEED"
QSEED_CH="$(sk_channel "$QSEED")"
QSEED_TS="$(sk_inject "$QSEED_CH" U001 'A queued request.')"
queue_event() { # ROOT CHANNEL TS NAME
  mkdir -p -m 700 "$1/tmp/slack/inbox" || return 1
  sk_ctl /_test/state | jq --arg c "$2" --arg ts "$3" '.messages[$c][] | select(.ts == $ts) | . + {channel: $c}' \
    > "$1/tmp/slack/inbox/$4.json"
}
queue_event "$QSEED" "$QSEED_CH" "$QSEED_TS" request || exit 1
PROBE_RC=0
env -i PATH="$PATH" HOME="$SK_TMP/home" LANG=C PYTHONDONTWRITEBYTECODE=1 \
  GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" \
  SLACK_ORCH_DIR="$SK_ROOT/skills/orch" SLACK_LINEAR_DIR="$SK_LINEAR_STUB" SLACK_INBOUND=queue \
  SLACK_BOT_TOKEN="$SK_TOKEN" SLACK_OWNERS="$OWNERS" SLACK_API_URL="$SK_URL" \
  python3 - "${SK_BIN%/*}/lib" "$QSEED" 2>"$SK_TMP/err" >/dev/null <<'PY' || PROBE_RC=$?
import sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
from api import Slack
from relay import Relay
from settings import load
settings = load()
assert Relay([Path(sys.argv[2])], settings, Slack(settings.token, settings.api_url)).poll_queue()
PY
QSEED_BOUND="$(jq -r .bound_at "$QSEED/tmp/slack/binding.json")" || exit 1
assert_eq "$PROBE_RC|$(jq -r --arg bound "$QSEED_BOUND" 'select(.t == "seen" or .t == "start") | if .t == "seen" then (.ts == $bound | tostring) else .t end' "$(sk_journal "$QSEED")" | tr '\n' ' ')" \
  "0|true start " \
  "the first queue pass journals seen at the binding moment before start"
QSEED_ID="$(jq -r --arg d "$QSEED_CH:$QSEED_TS" 'select(.delivery_id == $d) | .id' "$(sk_box "$QSEED")/to-lane.jsonl")" || exit 1
sk_lm "$QSEED" notice --item overseer --to owner --ref "$QSEED_ID" --file "$(sk_text cut9 'Reply before the first poll.')" >/dev/null
sk_poll "$QSEED" SLACK_INBOUND=queue
assert_eq "$PROBE_RC|$RC|${QSEED_ID:+delivered}|$(asks "$QSEED_CH" 'Reply before the first poll.')" "0|0|delivered|1" \
  "a reply to a request the first queue pass accepted, written before the first poll, posts"

QBOUND="$(sk_new_root receipt-queue)"
sk_bind "$QBOUND"
QBOUND_CH="$(sk_channel "$QBOUND")"
for i in 1 2 3 4 5 6; do
  QLAST="$(sk_inject "$QBOUND_CH" U001 "Queued request $i.")"
  queue_event "$QBOUND" "$QBOUND_CH" "$QLAST" "$i" || exit 1
done
sk_ctl /_test/calls-reset >/dev/null
sk_poll "$QBOUND" SLACK_INBOUND=queue
assert_eq "$RC|$(jq -s 'length' "$(sk_box "$QBOUND")/to-lane.jsonl")|$(calls_of reactions.add)|$(sk_reactions "$QBOUND_CH" "$QLAST")" \
  "0|6|5|" "one queue poll delivers every request and shares five reaction calls with its receipt sweep"
QFAILED="$(sk_inject "$QBOUND_CH" U001 'Fresh queued receipt refusal.')"
queue_event "$QBOUND" "$QBOUND_CH" "$QFAILED" refused || exit 1
sk_ctl /_test/fault '{"method": "reactions.add", "error": "internal_error"}' >/dev/null
sk_ctl /_test/calls-reset >/dev/null
sk_poll "$QBOUND" SLACK_INBOUND=queue
assert_eq "$RC|$(calls_of reactions.add)|$(sk_reactions "$QBOUND_CH" "$QLAST")|$(sk_reactions "$QBOUND_CH" "$QFAILED")" \
  "0|2|eyes|" "the next poll marks the older queued delivery and attempts its fresh refusal only once"
sk_poll "$QBOUND" SLACK_INBOUND=queue
assert_eq "$RC|$(sk_reactions "$QBOUND_CH" "$QFAILED")" "0|eyes" "a later queue poll retries the fresh refusal"

# --- an external parent missed during disconnect is discovered by catch-up ------
for mode in production control; do
  DISCOVERY="$(sk_new_root "discovery-$mode")"
  sk_bind "$DISCOVERY"
  DISCOVERY_CH="$(sk_channel "$DISCOVERY")"
  sk_poll "$DISCOVERY"
  sk_run -- post --root "$DISCOVERY" --text 'An external topic.'
  assert_eq "$RC" 0 "$mode: slack post creates the external parent"
  DISCOVERY_PARENT="$(sk_state ".messages.${DISCOVERY_CH}[-1].ts")"
  DISCOVERY_REPLY="$(sk_inject "$DISCOVERY_CH" U001 'Missed while disconnected.' "$DISCOVERY_PARENT")"
  if [ "$mode" = control ]; then
    sk_mutant discovery relay.py 'if thread_ts not in self\.state\.threads:' 'if thread_ts not in self.state.threads and False:'
  fi
  sk_poll "$DISCOVERY"
  # KEN-3856 requires complete unseen app/owner entries in parent.thread,
  # in order with text, author and timestamp, alongside the cached pointer.
  if [ -f "$(sk_box "$DISCOVERY")/to-lane.jsonl" ]; then
    DISCOVERED="$(jq -s --arg d "$DISCOVERY_CH:$DISCOVERY_REPLY" --arg ts "$DISCOVERY_PARENT" --arg reply "$DISCOVERY_REPLY" \
      '[.[] | select(.delivery_id == $d and .text == "Missed while disconnected." and .thread_ts == $ts and .parent == {ts:$ts,author:"bot",excerpt:"An external topic.",thread:[{ts:$ts,author:"app",text:"An external topic."},{ts:$reply,author:"owner",text:"Missed while disconnected."}]})] | length' "$(sk_box "$DISCOVERY")/to-lane.jsonl")"
  else
    DISCOVERED=0
  fi
  if [ "$mode" = control ]; then
    sk_assert_red "$RC=$DISCOVERED" '0=1' 'control: disabled external-parent discovery breaks reply delivery'
  else
    assert_eq "$RC=$DISCOVERED" '0=1' 'KEN-3856: catch-up discovers an external parent and carries its pointer and complete unseen thread'
  fi
  sk_bin_reset
done

# --- a notice under an owner message past the horizon posts once across compaction --------------------
# A fresh notice keeps the old message's thread live through compaction.
OLD_NOTE="$(jq -r 'select(.kind == "directive" and .text == "an old topic") | .id' "$(sk_box "$GAMMA")/to-lane.jsonl")"
sk_lm "$GAMMA" notice --item overseer --to owner --ref "$OLD_NOTE" --file "$(sk_text n11 'Late ruling.')" >/dev/null
sk_poll "$GAMMA"
sk_run -- compact --root "$GAMMA"
sk_poll "$GAMMA"
assert_eq "$RC=$(asks C002 'Late ruling.')" "0=1" "a notice under an owner message past the horizon posts once across compaction"
assert_has "$(posts C002)" "$OLD | Late ruling." "it lands in that message's thread"

# Bind these roots after gamma, whose cases use the fake API's C002 channel.
# Closures first observed after the posting horizon still update state.
while read -r mode close; do
  LATE="$(sk_new_root "late-$mode-$close")"
  if [ "$mode" = legacy ]; then
    legacy_mailbox "$LATE" || exit 1
  fi
  sk_bind "$LATE"
  sk_lm "$LATE" ask --item overseer --to owner --file "$(sk_text late 'Late close?')" --options a,b --recommend a --effect none >"$SK_TMP/late.out"
  LATE_ASK="$(sed 's/^id=//' "$SK_TMP/late.out")"
  sk_poll "$LATE"
  LATE_CH="$(sk_channel "$LATE")"
  LATE_TS="$(sk_state ".messages.${LATE_CH}[-1].ts")"
  assert_eq "$(jq -c .open_asks "$LATE/tmp/slack/status.json")" "[\"$LATE_ASK\"]" "$mode/$close: the posted ask is open before closure"
  if [ "$close" = default ]; then
    sk_lm "$LATE" resolve --item overseer --id "$LATE_ASK" --default >/dev/null || exit 1
  else
    sk_lm "$LATE" resolve --item overseer --id "$LATE_ASK" >/dev/null || exit 1
  fi
  LATE_CLOSE="$(jq -r 'select(.kind == "resolution" or .kind == "answer") | .id' "$(sk_box "$LATE")/to-lane.jsonl" | tail -n 1)"
  sk_age_envelope "$LATE" "$LATE_CLOSE" 172800
  sk_poll "$LATE" SLACK_THREAD_DAYS=1
  assert_eq "$(jq -c .open_asks "$LATE/tmp/slack/status.json")" "[]" "$mode/$close: late first observation closes relay state"
  sk_poll "$LATE" SLACK_THREAD_DAYS=1
  sk_run SLACK_THREAD_DAYS=1 -- compact --root "$LATE"
  sk_poll "$LATE" SLACK_THREAD_DAYS=1
  assert_eq "$(jq -s --arg source "$LATE_CLOSE" '[.[] | select(.t == "resolved" and .source == $source)] | length' "$(sk_journal "$LATE")")" "1" "$mode/$close: restart and compaction retain closure consumption"
  LATE_REPLY="$(sk_inject "$LATE_CH" U001 'after close' "$LATE_TS")"
  sk_poll "$LATE" SLACK_THREAD_DAYS=1
  sk_poll "$LATE" SLACK_THREAD_DAYS=1
  assert_eq "$(jq -cr --arg key "$LATE_CH:$LATE_REPLY" 'select(.delivery_id == $key) | [.kind,.re,.sender,.text,.owner_question.text,.ask_status]' "$(sk_box "$LATE")/to-lane.jsonl")" \
    "[\"answer\",\"$LATE_ASK\",\"owner\",\"after close\",\"Late close?\",\"closed\"]" "$mode/$close: a retained ask routes a later reply once with its original question and closed status"
done <<'ROWS'
current explicit
legacy explicit
legacy default
ROWS

# --- daily compaction: envelope age and thread activity are separate ------------------
# Each old owner root is read, so an unread receipt cannot keep it alive.
# KEN-3856 requires its last generation delivery mark to stay independently
# of outbound envelope age, even when the thread has no recent reply.
# The controls use the same cases: bypass the age gate on an unposted notice,
# or drop an aged post despite recent activity in its thread.
# CASE AGE POSTED RECENT_REPLY MUTANT OUTCOMES ROOT_LINES POSTS
while read -r name age posted active mutant want_out want_root want_posts; do
  RET="$(sk_new_root "retention-$name")"
  sk_bind "$RET"
  RET_CH="$(sk_channel "$RET")"
  sk_poll "$RET"
  RET_TS="$(sk_inject "$RET_CH" U001 'Old retention topic.' '' "\"ts\": \"$OLD_TS\"")"
  sk_event "$RET" "$RET_CH" "$RET_TS"
  RET_ID="$(jq -r --arg d "$RET_CH:$RET_TS" 'select(.delivery_id == $d) | .id' "$(sk_box "$RET")/to-lane.jsonl")"
  sk_lm "$RET" inbox --item overseer >/dev/null
  sk_poll "$RET"
  sk_lm "$RET" notice --item overseer --to owner --ref "$RET_ID" --file "$(sk_text "retention-$name" 'Retention ruling.')" >/dev/null
  NOTE_ID="$(notice_id "$RET" 'Retention ruling.')"
  if [ "$posted" = 1 ]; then sk_poll "$RET"; fi
  if [ "$age" = old ]; then
    sk_age_envelope "$RET" "$NOTE_ID" $((8 * 86400))
    NOTE_AT="$(jq -r --arg id "$NOTE_ID" 'select(.id == $id) | .at' "$(sk_box "$RET")/to-overseer.jsonl")"
    jq -c --arg id "$NOTE_ID" --arg at "$NOTE_AT" 'if .t == "out" and .id == $id then .at = $at else . end' "$(sk_journal "$RET")" > "$SK_TMP/aged.jsonl" \
      && cp "$SK_TMP/aged.jsonl" "$(sk_journal "$RET")"
  fi
  if [ "$active" = 1 ]; then
    RET_REPLY="$(sk_inject "$RET_CH" U001 'Continue the retention topic.' "$RET_TS")"
    sk_event "$RET" "$RET_CH" "$RET_REPLY"
    sk_lm "$RET" inbox --item overseer >/dev/null
    sk_poll "$RET"
  fi
  case "$mutant" in
    none) ;;
    horizon) sk_mutant envelope-horizon relay.py 'elif at < horizon and not spoken:' 'elif False and at < horizon and not spoken:' ;;
    retain) sk_mutant out-retention store.py 'drop = str\(line\["thread"\]\) not in live' 'drop = True' ;;
    *) printf 'unknown retention mutant: %s\n' "$mutant" >&2; exit 1 ;;
  esac
  jq '.compacted_day = "2000-01-01"' "$RET/tmp/slack/status.json" > "$SK_TMP/day.json" && cp "$SK_TMP/day.json" "$RET/tmp/slack/status.json"
  sk_poll "$RET"
  assert_eq "$RC=$(jq -s --arg id "$NOTE_ID" '[.[] | select(.t == "out" and .id == $id and .state != "inflight")] | length' "$(sk_journal "$RET")")=$(jq -s --arg id "$RET_ID" '[.[] | select(.t == "in" and .id == $id)] | length' "$(sk_journal "$RET")")=$(asks "$RET_CH" 'Retention ruling.')" \
    "0=$want_out=$want_root=$want_posts" "daily compaction: $name (post record, owner root, Slack posts)"
  if [ "$name" = aged-post-inactive-thread ]; then
    assert_eq "$(jq -s --arg id "$NOTE_ID" '[.[] | select(.t == "out" and .id == $id and .state == "inflight")] | length' "$(sk_journal "$RET")")" 0 'daily compaction drops the aged inactive post pre-send record with its outcome'
  fi
  sk_bin_reset
done <<'ROWS'
young-post-old-root young 1 0 none 1 1 1
aged-post-live-thread old 1 1 none 1 1 1
aged-post-inactive-thread old 1 0 none 0 1 1
aged-unposted-envelope old 0 0 none 0 1 0
control-envelope-horizon old 0 0 horizon 1 1 1
control-live-thread-retention old 1 1 retain 0 1 1
ROWS

# --- a legacy journal reset re-posts open asks alone ---------------------------------------------------
mv "$(sk_journal "$DELTA")" "$SK_TMP/delta-journal.aside"
sk_poll "$DELTA"
assert_eq "$RC=$(asks C777 'New notice.')=$(asks C777 'Old notice.')" "0=1=0" "after the journal is moved aside no notice is posted again"
assert_eq "$(asks C777 'Still open?')" "2" "the open ask is posted once more, so its thread is bound again"
assert_eq "$(directives "$DELTA" | wc -l | tr -d ' ')" "1" "the re-read channel lands nothing twice"

# --- two roots bound to one channel are refused at start ---------------------------------------
# Two checkouts with one directory name get one default channel name, so
# the second setup finds and binds the first one's channel.
PAIR_A="$(sk_new_root pair-a/omega)"
PAIR_B="$(sk_new_root pair-b/omega)"
sk_bind "$PAIR_A"
sk_bind "$PAIR_B"
PAIR_CH="$(sk_channel "$PAIR_A")"
sk_run -- listen --root "$PAIR_A" --root "$PAIR_B" --once
assert_eq "$RC=$ERR1" "2=slack: channel-shared=$PAIR_CH roots=$PAIR_A,$PAIR_B fix=run \`slack setup --name NAME\` in one of them" \
  "two roots on one channel are refused, naming both and the channel"
assert_eq "$([ -e "$(sk_journal "$PAIR_A")" ] || [ -e "$(sk_journal "$PAIR_B")" ] && echo polled || echo untouched)" "untouched" \
  "the refusal comes before any poll"

# --- receipt marks: eyes once a directive lands, a check once the overseer reads it ---
IOTA="$(sk_new_root iota)"
sk_bind "$IOTA"
IOTA_CH="$(sk_channel "$IOTA")"
M1="$(sk_inject "$IOTA_CH" U001 'first note')"
M2="$(sk_inject "$IOTA_CH" U001 'second note')"
sk_poll "$IOTA"
assert_eq "$RC $(sk_reactions "$IOTA_CH" "$M1") $(sk_reactions "$IOTA_CH" "$M2")" "0 eyes eyes" "each directive's message is marked eyes in the poll that lands it"
sk_lm "$IOTA" inbox --item overseer --ack 1 >/dev/null
sk_poll "$IOTA"
assert_eq "$(sk_reactions "$IOTA_CH" "$M1") $(sk_reactions "$IOTA_CH" "$M2")" "white_check_mark eyes" \
  "the directive the cursor passed swaps eyes for a check; the unread one keeps eyes"
sk_lm "$IOTA" inbox --item overseer >/dev/null
sk_poll "$IOTA"
assert_eq "$(sk_reactions "$IOTA_CH" "$M2")" "white_check_mark" "an inbox read swaps the rest"
sk_ctl /_test/fault '{"method": "reactions.add", "error": "missing_scope"}' >/dev/null
M3="$(sk_inject "$IOTA_CH" U001 'third note')"
M3_NEXT="$(sk_inject "$IOTA_CH" U001 'after third note')"
sk_ctl /_test/calls-reset >/dev/null
sk_poll "$IOTA"
assert_eq "$RC=$ERR1" "0=slack: slack-api-failed=reactions.add error=missing_scope" "a mark Slack refuses is printed and fails no poll"
assert_eq "$(text_of "$IOTA" "$IOTA_CH:$M3")|$(sk_reactions "$IOTA_CH" "$M3")|$(jq -r --arg ts "$M3" 'select(.t == "mark" and .ts == $ts) | [.name, .method, .error] | join(" ")' "$(sk_journal "$IOTA")")" \
  "third note||given_up reactions.add missing_scope" "the directive lands and the journal records the permanent refusal"
assert_eq "$(sk_reactions "$IOTA_CH" "$M3_NEXT")|$(sk_state '[.calls[] | select(. == "reactions.add")] | length')" "eyes|2" "each new delivery attempts eyes once, even after a refusal"
sk_ctl /_test/calls-reset >/dev/null
sk_poll "$IOTA"
assert_eq "$(sk_reactions "$IOTA_CH" "$M3")|$(sk_state '[.calls[] | select(. == "reactions.add")] | length')" "|0" "a permanent refusal is not retried after restart"
sk_ctl /_test/fault '{"method": "reactions.add", "status": 429, "retry_after": 0}' >/dev/null
RATE_MARK="$(sk_inject "$IOTA_CH" U001 'rate limited mark')"
sk_ctl /_test/calls-reset >/dev/null
sk_poll "$IOTA"
assert_eq "$RC|$ERR1|$(sk_reactions "$IOTA_CH" "$RATE_MARK")|$(calls_of reactions.add)" \
  "0|slack: slack-rate-limited=reactions.add||1" "a rate-limited receipt makes one wire request and remains unmarked"
sk_poll "$IOTA"
assert_eq "$RC $(sk_reactions "$IOTA_CH" "$RATE_MARK")" "0 eyes" "the next poll makes the rate-limited mark"
TEMPORARY="$(sk_new_root temporary-receipts)"
sk_bind "$TEMPORARY"
TEMPORARY_CH="$(sk_channel "$TEMPORARY")"
for refusal in too_many_emoji too_many_reactions is_archived thread_locked channel_not_found access_denied not_reactable; do
  PENDING_MARK="$(sk_inject "$TEMPORARY_CH" U001 "Temporary Slack refusal $refusal")"
  sk_ctl /_test/fault "{\"method\":\"reactions.add\",\"error\":\"$refusal\"}" >/dev/null
  sk_poll "$TEMPORARY"
  assert_eq "$RC|$(sk_reactions "$TEMPORARY_CH" "$PENDING_MARK")" "0|" "$refusal leaves eyes pending"
  sk_poll "$TEMPORARY"
  assert_eq "$RC|$(sk_reactions "$TEMPORARY_CH" "$PENDING_MARK")" "0|eyes" "$refusal is retried when Slack accepts the same request"
done
sk_lm "$IOTA" inbox --item overseer >/dev/null
M4="$(sk_inject "$IOTA_CH" U001 'fourth note')"
sk_poll "$IOTA"
sk_lm "$IOTA" inbox --item overseer >/dev/null
sk_ctl /_test/fault '{"method": "reactions.add", "error": "internal_error"}' >/dev/null
sk_poll "$IOTA"
assert_eq "$RC $(sk_reactions "$IOTA_CH" "$M4")" "0 " "a swap whose check Slack refused leaves the message unmarked for that poll"
sk_poll "$IOTA"
assert_eq "$(sk_reactions "$IOTA_CH" "$M4")" "white_check_mark" "the next poll completes the swap"
assert_eq "$(sk_state "[.messages.${IOTA_CH}[] | select(.user == \"UBOT\")] | length")" "0" "no mark posts a message"
sk_ctl /_test/calls-reset >/dev/null
sk_poll "$IOTA"
assert_eq "$(sk_state '[.calls[] | select(startswith("reactions."))] | length')" "0" "a completed swap is not made again"
# answer_read ROOT CHANNEL NAME — an ask posted, an owner reply in its thread
# delivered, the overseer's inbox read past it, then a poll. Sets ANSWER to the
# reply's ts and ANSWER_SEEN to its journaled kind and its reactions before the read.
answer_read() {
  local ask_ts
  sk_lm "$1" ask --item overseer --to owner --file "$(sk_text "$3" "Answer $3?")" --options a,b --recommend a --effect none >/dev/null
  sk_poll "$1"
  ask_ts="$(sk_state "[.messages.${2}[] | select(.text | contains(\"Answer $3?\")) | .ts][0]")"
  ANSWER="$(sk_inject "$2" U001 'a' "$ask_ts")"
  sk_poll "$1"
  ANSWER_SEEN="$(jq -r --arg ts "$ANSWER" 'select(.t == "in" and .ts == $ts) | .kind' "$(sk_journal "$1")") $(sk_reactions "$2" "$ANSWER")"
  sk_lm "$1" inbox --item overseer >/dev/null
  sk_poll "$1"
}
answer_read "$IOTA" "$IOTA_CH" iota-answer
assert_eq "$ANSWER_SEEN|$(sk_reactions "$IOTA_CH" "$ANSWER")" "answer eyes|white_check_mark" \
  "an owner reply in an ask's thread lands as an answer with eyes, and swaps it for a check once the overseer's inbox reads it"
settle_rows() { # SLACK ERROR<TAB>REACTION METHOD, one line per MARK_SETTLED member
  printf '%s\t%s\n' \
    no_reaction reactions.remove \
    already_reacted reactions.add
}
swap_due() { # ROOT CHANNEL TEXT — a directive landed and read, its swap due on the next poll; prints its ts
  local ts
  ts="$(sk_inject "$2" U001 "$3")"
  sk_poll "$1"
  sk_lm "$1" inbox --item overseer >/dev/null
  printf '%s' "$ts"
}
mark_of() { jq -r --arg ts "$2" 'select(.t == "mark" and .ts == $ts) | .name' "$(sk_journal "$1")" | tail -n 1; } # ROOT TS — its last journaled mark
while IFS=$'\t' read -r error method <&3; do
  MS="$(swap_due "$IOTA" "$IOTA_CH" "settle $error")"
  sk_ctl /_test/fault "{\"method\": \"$method\", \"error\": \"$error\"}" >/dev/null
  sk_poll "$IOTA"
  assert_eq "$RC=$ERR|$(mark_of "$IOTA" "$MS")" "0=|white_check_mark" "a swap Slack answers $error on is settled: no line, the check journaled"
  sk_ctl /_test/calls-reset >/dev/null
  sk_poll "$IOTA"
  assert_eq "$(sk_state '[.calls[] | select(startswith("reactions."))] | length')" "0" "a swap settled by $error is not made again"
done 3<<<"$(settle_rows)"
GONE="$(swap_due "$IOTA" "$IOTA_CH" 'deleted before its read receipt')"
sk_ctl /_test/delete "{\"channel\":\"$IOTA_CH\",\"ts\":\"$GONE\"}" >/dev/null
sk_poll "$IOTA"
assert_eq "$RC|$(jq -r --arg ts "$GONE" 'select(.t == "mark" and .ts == $ts) | [.name, .method, .error] | join(" ")' "$(sk_journal "$IOTA")" | tail -n 1)" \
  "0|given_up reactions.remove message_not_found" "a deleted message's read receipt is given up"
sk_ctl /_test/calls-reset >/dev/null
sk_poll "$IOTA"
assert_eq "$(sk_state '[.calls[] | select(startswith("reactions."))] | length')" "0" "a deleted message's receipt is not retried after restart"
stop_rows() { # NAME<TAB>THE LINE A STOP FOLLOWS OR REPLACES<TAB>ITS REPLACEMENT<TAB>REACTIONS AT THE STOP, one line per point
  # KEN-3856 requires the generation on the directive delivery record.
  # The stop follows that complete append, before the receipt mark.
  printf '%s\t%s\t%s\t%s\n' \
    after-in 'self\.journal\.append\(t="in", channel=self\.channel, ts=ts, kind="directive", id=envelope, thread=thread_ts,\n[ ]+generation=generation\)' '\g<0>; os._exit(9)' '' \
    after-react 'self\.journal\.append\(t="mark", ts=ts, name=SEEN\)' 'os._exit(9)' eyes
}
while IFS=$'\t' read -r stop pattern repl before <&3; do
  sk_mutant "stop-$stop" relay.py "$pattern" "$repl"
  MX="$(sk_inject "$IOTA_CH" U001 "stopped $stop")"
  sk_poll "$IOTA"
  STOPPED="$RC|$(sk_reactions "$IOTA_CH" "$MX")|$(mark_of "$IOTA" "$MX")"
  if [ "$stop" = after-in ]; then
    sk_assert_red "$STOPPED" '0|eyes|eyes' 'control: stopping after the generation-bearing append fails successful poll and seen-receipt delivery'
  fi
  sk_bin_reset
  sk_poll "$IOTA"
  RESTARTED="$RC|$(sk_reactions "$IOTA_CH" "$MX")|$(mark_of "$IOTA" "$MX")"
  sk_lm "$IOTA" inbox --item overseer >/dev/null
  sk_poll "$IOTA"
  assert_eq "$STOPPED/$(text_of "$IOTA" "$IOTA_CH:$MX")/$RESTARTED/$(sk_reactions "$IOTA_CH" "$MX")" \
    "9|$before|/stopped $stop/0|eyes|eyes/white_check_mark" "a stop $stop: the directive landed, the restart marks it, the read swaps it"
done 3<<<"$(stop_rows)"

# Both roots share the real client. Advance its clock through Slack's
# Retry-After and count only reactions at the fake Slack boundary.
COOL1="$(sk_new_root cooldown-first)"; COOL2="$(sk_new_root cooldown-second)"
sk_bind "$COOL1"; sk_bind "$COOL2"
for cool in "$COOL1" "$COOL2"; do sk_inject "$(sk_channel "$cool")" U001 'Shared cooldown' >/dev/null; done
sk_ctl /_test/calls-reset >/dev/null
sk_ctl /_test/fault '{"method": "reactions.add", "status": 429, "retry_after": 60}' >/dev/null
COOL_RC=0
COOL_OUT="$(env -i PATH="$PATH" HOME="$SK_TMP/home" LANG=C PYTHONDONTWRITEBYTECODE=1 \
  GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" \
  SLACK_ORCH_DIR="$SK_ROOT/skills/orch" SLACK_LINEAR_DIR="$SK_LINEAR_STUB" \
  SLACK_BOT_TOKEN="$SK_TOKEN" SLACK_OWNERS="$OWNERS" SLACK_API_URL="$SK_URL" \
  python3 - "${SK_BIN%/*}/lib" "$COOL1" "$COOL2" <<'PY'
import json, sys, time, urllib.request
from pathlib import Path
sys.path.insert(0, sys.argv[1])
from api import Slack
from relay import Relay
from settings import load

settings = load()
now = time.time()
api = Slack(settings.token, settings.api_url, clock=lambda: now)
relay = Relay([Path(root) for root in sys.argv[2:]], settings, api, clock=lambda: now)

def add_calls():
    with urllib.request.urlopen(settings.api_url + "/_test/state", timeout=5) as answer:
        return json.load(answer)["calls"].count("reactions.add")

assert relay.poll_once()
first = [add_calls(), [len(root.state.delivered) for root in relay.roots]]
assert api.get("auth.test")["user_id"] == "UBOT"
now += 59
assert relay.poll_once()
second = add_calls()
now += 1
assert relay.poll_once()
print(json.dumps([first, second, add_calls(), [list(root.state.marks.values()) for root in relay.roots]]))
PY
)" || COOL_RC=$?
assert_eq "$COOL_RC|$(printf '%s' "$COOL_OUT" | tail -n 1 | jq -c .)" '0|[[1,[1,1]],1,3,[["eyes"],["eyes"]]]' \
  "a reaction rate limit holds the same method across roots until its cooldown ends"

FAILED_POST="$(sk_new_root receipt-post-refused)"
sk_bind "$FAILED_POST"
FAILED_CH="$(sk_channel "$FAILED_POST")"
READ_DUE="$(swap_due "$FAILED_POST" "$FAILED_CH" 'Read before a post refuses.')"
sk_lm "$FAILED_POST" notice --item overseer --to owner --file "$(sk_text receipt-post 'Refused while read.')" >/dev/null
FAILED_ID="$(jq -er 'select(.kind == "notice") | .id' "$(sk_box "$FAILED_POST")/to-overseer.jsonl")" || exit 1
sk_ctl /_test/fault '{"method":"chat.postMessage","error":"not_in_channel","times":2}' >/dev/null
sk_poll "$FAILED_POST"
assert_eq "$RC|$ERR1|$(sk_reactions "$FAILED_CH" "$READ_DUE")" \
  "1|slack: slack-api-failed=chat.postMessage error=not_in_channel id=$FAILED_ID root=$FAILED_POST|white_check_mark" \
  "a read receipt swaps after posting refuses and the poll reports the original refusal"
sk_poll "$FAILED_POST"
assert_eq "$RC|$ERR1" "1|slack: slack-api-failed=chat.postMessage error=not_in_channel id=$FAILED_ID root=$FAILED_POST" \
  "a later poll still reports the outstanding post refusal"

AUTH_POST="$(sk_new_root permalink-auth)"
sk_bind "$AUTH_POST"
AUTH_CH="$(sk_channel "$AUTH_POST")"
sk_inject "$AUTH_CH" U001 'Receipt pending before token revocation.' >/dev/null
sk_ctl /_test/fault '{"method":"reactions.add","error":"internal_error"}' >/dev/null
sk_poll "$AUTH_POST"
AUTH_ID="$(sk_lm "$AUTH_POST" ask --item overseer --to owner --file "$(sk_text auth-post 'Confirm this question?')" --options a,b --recommend a --effect none | sed -n 's/^id=//p')"
sk_ctl /_test/calls-reset >/dev/null
sk_ctl /_test/fault '{"method":"chat.getPermalink","error":"token_revoked"}' >/dev/null
sk_ctl /_test/fault '{"method":"reactions.add","error":"invalid_auth"}' >/dev/null
sk_poll "$AUTH_POST"
assert_eq "$RC|$(field "$ERR1" slack-auth-failed)|$(field "$ERR1" id)|$(calls_of reactions.add)" \
  "2|token_revoked|$AUTH_ID|0" "fatal permalink authentication keeps its envelope and stops before receipt requests"
sk_ctl /_test/faults-reset >/dev/null

# --- the receipt backlog follows owner delivery and posting ---
# Seed the incident's 143 older deliveries by replaying their journal form.
# Their Slack timestamps fall outside catch-up, so only the receipt sweep
# can reach them. The first poll has one fresh eyes mark and four old marks.
BACKLOG="$(sk_new_root mark-backlog)"
sk_bind "$BACKLOG"
BACKLOG_CH="$(sk_channel "$BACKLOG")"
BACKLOG_PARENT="$(sk_inject "$BACKLOG_CH" U001 'First request')"
sk_poll "$BACKLOG"
BACKLOG_REF="$(jq -r --arg ts "$BACKLOG_PARENT" 'select(.t == "in" and .ts == $ts) | .id' "$(sk_journal "$BACKLOG")")"
for ((i = 1; i <= 143; i++)); do
  printf -v OLD_MARK_TS '1000000000.%06d' "$i"
  sk_ctl /_test/message "{\"channel\":\"$BACKLOG_CH\",\"user\":\"U001\",\"ts\":\"$OLD_MARK_TS\",\"text\":\"Earlier delivery\"}" >/dev/null
  printf '{"t":"in","channel":"%s","ts":"%s","kind":"directive","id":"old-%s","thread":"%s","generation":1}\n' \
    "$BACKLOG_CH" "$OLD_MARK_TS" "$i" "$OLD_MARK_TS" >>"$(sk_journal "$BACKLOG")"
done
sk_lm "$BACKLOG" notice --item overseer --to owner --ref "$BACKLOG_REF" --file "$(sk_text mark-backlog 'Waiting reply.')" >/dev/null
FRESH="$(sk_inject "$BACKLOG_CH" U001 'New request')"
sk_ctl /_test/calls-reset >/dev/null
sk_poll "$BACKLOG"
MARK_CALLS="$(sk_state '[.calls[] | select(startswith("reactions.") or . == "chat.postMessage")] | join(" ")')"
assert_eq "$RC|$(directives "$BACKLOG" | tail -n 1)|$(posts "$BACKLOG_CH")|$MARK_CALLS" \
  "0|$BACKLOG_CH:$FRESH New request|$BACKLOG_PARENT | Waiting reply.|reactions.add chat.postMessage reactions.add reactions.add reactions.add reactions.add" \
  "the first poll delivers and posts ahead of the retained marks and caps all reaction calls"
sk_ctl /_test/calls-reset >/dev/null
sk_poll "$BACKLOG"
assert_eq "$RC|$(calls_of reactions.add)|$(jq -r 'select(.t == "mark" and (.ts | startswith("1000000000."))) | .ts[-2:]' "$(sk_journal "$BACKLOG")" | paste -sd ' ' -)" \
  "0|5|01 02 03 04 05 06 07 08 09" "the backlog resumes in order at the next poll"

# --- a receipts read lane-mail refuses: printed, the mark waits, the poll goes on -------
MU="$(sk_new_root mu)"
sk_store_fixture "$MU" 'def read_events(box, jq_defs, previous, receipts=False, timeout=30):
    if receipts and (box.parent.parent / "drain-refused").exists():
        raise OSError("lane-mail: drain-refused")
    return _read_events(box, jq_defs, previous, receipts=receipts, timeout=timeout)'
sk_bind "$MU"
MU_CH="$(sk_channel "$MU")"
MU1="$(swap_due "$MU" "$MU_CH" 'read me')"
touch "$MU/tmp/drain-refused"
sk_lm "$MU" notice --item overseer --to owner --file "$(sk_text n20 'Still posting.')" >/dev/null
sk_poll "$MU"
assert_eq "$RC=$ERR1" "0=slack: lane-mail-failed=lane-mail: drain-refused" "a receipts read lane-mail refuses is printed and fails no poll"
assert_eq "$(asks "$MU_CH" 'Still posting.')|$(sk_reactions "$MU_CH" "$MU1")" "1|eyes" "the notice still posts and the mark waits"
rm -- "${MU:?}/tmp/drain-refused"
sk_poll "$MU"
assert_eq "$(sk_reactions "$MU_CH" "$MU1")" "white_check_mark" "the next poll makes the swap"

# --- text as the owner typed it: Slack's escapes and tokens read back, one row per form ---
markup_rows() { # SENT<TAB>DELIVERED, one line per form
  printf '%s\t%s\n' \
    'a &amp; b &lt;c&gt;' 'a & b <c>' \
    'see <https://example.test/a?x=1&amp;y=2|the docs>' 'see the docs (https://example.test/a?x=1&y=2)' \
    'open <https://example.test/b>' 'open https://example.test/b' \
    'ask <@U002> first' 'ask @ann first' \
    'ask <@U404> too' 'ask @U404 too' \
    'ask <@U002|annie> now' 'ask @annie now' \
    '<!here> ship it :rocket:' '@here ship it :rocket:' \
    '<!channel> stop' '@channel stop' \
    '<!subteam^S1|@team> look' '@team look' \
    '<!subteam^S1> look' '@subteam look' \
    'due <!date^1392734382^{date}|Feb 18, 2014> then' 'due Feb 18, 2014 then' \
    'in <#C123|general>' 'in #general' \
    'in <#C123>' 'in #C123' \
    'in <#C124|>' 'in #C124' \
    'typed &amp;lt; as is' 'typed &lt; as is'
}
LAMBDA="$(sk_new_root lambda)"
sk_bind "$LAMBDA"
LAMBDA_CH="$(sk_channel "$LAMBDA")"
MARKUP_TS=()
while IFS=$'\t' read -r sent _; do MARKUP_TS+=("$(sk_inject "$LAMBDA_CH" U001 "$sent")"); done <<<"$(markup_rows)"
sk_poll "$LAMBDA"
assert_eq "$RC=$ERR1" "0=slack: slack-api-failed=users.info error=user_not_found" "a mention Slack will not name is printed and fails no poll"
n=0
while IFS=$'\t' read -r sent want; do
  assert_eq "$(text_of "$LAMBDA" "$LAMBDA_CH:${MARKUP_TS[$n]}")" "$want" "Slack's text [$sent] lands as [$want]"
  n=$((n + 1))
done <<<"$(markup_rows)"

# --- a root whose lane-mail predates --sender still takes the owner's reply ----
# Its lane-mail refuses --sender with the line and status a lane-mail from
# before the option prints, and runs the real program for every other call.
OLDMAIL="$(sk_new_root oldmail)"
sk_bind "$OLDMAIL"
OLDMAIL_CH="$(sk_channel "$OLDMAIL")"
rm -- "${OLDMAIL:?}/.agents/skills/mailbox/scripts"
mkdir -- "${OLDMAIL:?}/.agents/skills/mailbox/scripts"
cat >"$OLDMAIL/.agents/skills/mailbox/scripts/lane-mail" <<OLD
#!/usr/bin/env bash
for arg in "\$@"; do
  if [ "\$arg" = --sender ]; then
    printf 'lane-mail: option-unknown=--sender\nThe option is not supported by this command. Run lane-mail --help.\n' >&2
    exit 2
  fi
done
exec "$SK_LANE_MAIL" "\$@"
OLD
chmod +x "$OLDMAIL/.agents/skills/mailbox/scripts/lane-mail"
sk_lm "$OLDMAIL" ask --item overseer --to owner --file "$(sk_text oldmail-q 'Keep the scanner?')" --options cut,keep --recommend cut --effect none --wait 30 >"$SK_TMP/oldmail.out"
OLDMAIL_ASK="$(sed 's/^id=//' "$SK_TMP/oldmail.out")"
sk_poll "$OLDMAIL"
OLDMAIL_TS="$(sk_state ".messages.${OLDMAIL_CH}[] | select(.text | startswith(\"<@U001> <@U002> Owner Task\")) | .ts")"
OLDMAIL_R="$(sk_inject "$OLDMAIL_CH" U001 'keep' "$OLDMAIL_TS")"
sk_poll "$OLDMAIL"
assert_eq "$RC=$(answers "$OLDMAIL")" "0=$OLDMAIL_ASK text  $OLDMAIL_CH:$OLDMAIL_R keep" \
  "the reply lands once under its delivery id, with no sender, where the root's lane-mail refuses --sender"

# --- a delegated replacement keeps the issue link on its own Slack message ----
ISSUE_ROOT="$(sk_new_root issue-links)" || exit 1
sk_bind "$ISSUE_ROOT"
[ "$RC" -eq 0 ] || exit 1
ISSUE_CH="$(sk_channel "$ISSUE_ROOT")"

declare_issue_presentation() { # ID QUESTION [PREDECESSOR]
  jq -cn --arg root "$ISSUE_ROOT" --arg id "$1" --arg text "$2" --arg ref "${3:-}" \
    '{route:{destination:"local", root:$root, ask:$id},
      question:{id:$id, from:"overseer", text:$text}} + (if $ref == "" then {} else {ref:$ref} end)' >"$SK_TMP/issue-presentation" &&
    sk_lm "$ISSUE_ROOT" present --item overseer --id "$1" --presenter "$1" --file "$SK_TMP/issue-presentation" >/dev/null
}
confirm_delegated_issue() { # PRESENTER EVENT_NUMBER URL
  jq -cn --arg event "$(printf '%064d' "$2")" --arg text "[Ask issue]($3)" \
    '{event:{id:$event,kind:"issue",text:$text}}' >"$SK_TMP/delegated-issue" &&
    sk_lm "$ISSUE_ROOT" present --item overseer --id "$1" --presenter "$1" --file "$SK_TMP/delegated-issue" >/dev/null
}
DELEGATED="jarvis-$(printf '%064d' 1)"
REPLACEMENT="jarvis-$(printf '%064d' 2)"
declare_issue_presentation "$DELEGATED" 'First delegated question?' || exit 1
sk_poll "$ISSUE_ROOT"
DELEGATED_TS="$(sk_state ".messages.${ISSUE_CH}[] | select(.text | contains(\"First delegated question?\")) | .ts")"
declare_issue_presentation "$REPLACEMENT" 'Revised delegated question?' "$DELEGATED" || exit 1
sk_poll "$ISSUE_ROOT"
REPLACEMENT_TS="$(sk_state ".messages.${ISSUE_CH}[] | select(.thread_ts == \"$DELEGATED_TS\" and (.text | contains(\"Revised delegated question?\"))) | .ts")"
[ -n "$REPLACEMENT_TS" ] || { bad "the replacement lands under its predecessor"; exit 1; }
DELEGATED_URL=https://linear.app/fixture/issue/BRAD-3
confirm_delegated_issue "$REPLACEMENT" 3 "$DELEGATED_URL" || exit 1
sk_ctl /_test/calls-reset >/dev/null || exit 1
sk_poll "$ISSUE_ROOT"
assert_eq "$RC|$(calls_of chat.update)|$(calls_of chat.postMessage)|$(sk_state ".messages.${ISSUE_CH}[] | select(.text | contains(\"$DELEGATED_URL\")) | [.ts, .text] | join(\"|\")")" \
  "0|1|0|$REPLACEMENT_TS|<@U001> <@U002> Owner Task from issue-links overseer:

Revised delegated question?

[Ask issue]($DELEGATED_URL)" "a delegated issue link edits the replacement message in place"

# The fake applies the edit and cuts the response before the relay can confirm it.
REBOUND_URL=https://linear.app/fixture/issue/BRAD-4
sk_ctl /_test/fault "{\"method\":\"chat.update\",\"ts\":\"$REPLACEMENT_TS\",\"cut\":\"length\"}" >/dev/null || exit 1
confirm_delegated_issue "$REPLACEMENT" 4 "$REBOUND_URL" || exit 1
sk_ctl /_test/calls-reset >/dev/null || exit 1
sk_poll "$ISSUE_ROOT"
assert_eq "$RC|${ERR1%%=*}" "0|slack: slack-response-lost" "the relay recognizes an edit whose response was lost"
sk_poll "$ISSUE_ROOT"
assert_eq "$RC|$(calls_of chat.update)|$(calls_of chat.postMessage)|$(sk_state ".messages.${ISSUE_CH}[] | select(.text | contains(\"$REBOUND_URL\")) | .ts")|$(asks "$ISSUE_CH" "$DELEGATED_URL")" \
  "0|1|0|$REPLACEMENT_TS|0" "restart neither repeats an uncertain edit nor replies with a duplicate issue link"

# An issue can arrive while its presentation is still eligible to retry.
PENDING="jarvis-$(printf '%064d' 10)"
declare_issue_presentation "$PENDING" 'Keep the queued plan?' || exit 1
PENDING_URL=https://linear.app/fixture/issue/BRAD-10
confirm_delegated_issue "$PENDING" 11 "$PENDING_URL" || exit 1
sk_ctl /_test/fault '{"method":"chat.postMessage","error":"service_unavailable","times":1}' >/dev/null || exit 1
sk_ctl /_test/calls-reset >/dev/null || exit 1
sk_poll "$ISSUE_ROOT"
assert_eq "${ERR1%%=*}|$(calls_of chat.update)|$(calls_of chat.postMessage)" \
  "slack: slack-api-failed|0|1" "the transient presentation refusal leaves the issue link waiting"
sk_poll "$ISSUE_ROOT"
sk_poll "$ISSUE_ROOT"
assert_eq "$RC|$(calls_of chat.update)|$(calls_of chat.postMessage)|$(asks "$ISSUE_CH" "$PENDING_URL")" \
  "0|1|2|1" "the retried presentation receives its issue link in place"

# The ask closed through the mailbox before the relay could present it.
UNMAPPED="jarvis-$(printf '%064d' 5)"
declare_issue_presentation "$UNMAPPED" 'Keep the unposted plan?' || exit 1
UNMAPPED_URL=https://linear.app/fixture/issue/BRAD-5
confirm_delegated_issue "$UNMAPPED" 6 "$UNMAPPED_URL" || exit 1
RESOLUTION_EVENT="$(printf '%064d' 7)"
jq -cn --arg event "$RESOLUTION_EVENT" '{event:{id:$event,kind:"resolution",text:"Closed"}}' >"$SK_TMP/delegated-close" &&
  sk_lm "$ISSUE_ROOT" present --item overseer --id "$UNMAPPED" --presenter "$UNMAPPED" --file "$SK_TMP/delegated-close" >/dev/null || exit 1
sk_ctl /_test/calls-reset >/dev/null || exit 1
sk_poll "$ISSUE_ROOT"
sk_poll "$ISSUE_ROOT"
assert_eq "$RC|$(calls_of chat.update)|$(calls_of chat.postMessage)" \
  "0|0|0" "an issue follow-up without a presentation posts nothing across restart"
assert_eq "$(jq -r --arg id "$UNMAPPED-$(printf '%064d' 6)" 'select(.t == "out" and .id == $id and .state == "refused") | .reason' "$(sk_journal "$ISSUE_ROOT")")" \
  "presentation-unavailable" "the relay records why it could not edit the unposted presentation"

compact_issue_past_horizon() {
  PYTHONPATH="${SK_BIN%/*}/lib" python3 -c 'import pathlib, sys, time; from store import compact; compact(pathlib.Path(sys.argv[1]), time.time() + 86400)' "$1"
}
expire_issue_ask() { # ROOT ASK
  local box
  box="$(sk_box "$1")/to-overseer.jsonl"
  jq -c --arg id "$2" 'if .id == $id then .deadline = "2000-01-01T00:00:00Z" else . end' "$box" >"$SK_TMP/issue-overdue.jsonl" &&
    mv -- "$SK_TMP/issue-overdue.jsonl" "$box"
}

# Slack no longer has the message, but the relay still knows its stamp.
DELETED_ASK="$(sk_lm "$ISSUE_ROOT" ask --item overseer --to owner --reserved --wait 900 \
  --file "$(sk_text deleted-ask 'Keep the old plan?')" --options keep,drop)" || exit 1
DELETED_ASK="${DELETED_ASK#id=}"
sk_poll "$ISSUE_ROOT"
DELETED_TS="$(sk_state ".messages.${ISSUE_CH}[] | select(.text | contains(\"Keep the old plan?\")) | .ts")"
[ -n "$DELETED_TS" ] || exit 1
sk_ctl /_test/delete "{\"channel\":\"$ISSUE_CH\",\"ts\":\"$DELETED_TS\"}" >/dev/null || exit 1
confirm_ask_issue "$ISSUE_ROOT" "$DELETED_ASK" https://linear.app/fixture/issue/BRAD-9 || exit 1
sk_ctl /_test/calls-reset >/dev/null || exit 1
sk_poll "$ISSUE_ROOT"
assert_eq "$RC|$(calls_of chat.update)|$(calls_of chat.postMessage)" \
  "0|1|0" "a deleted ask receives no standalone issue link"
compact_issue_past_horizon "$ISSUE_ROOT" || exit 1
sk_poll "$ISSUE_ROOT"
assert_eq "$RC|$(calls_of chat.update)|$(calls_of chat.postMessage)" \
  "0|1|0" "compaction preserves the terminal refusal without repeating the edit"
sk_lm "$ISSUE_ROOT" resolve --item overseer --id "$DELETED_ASK" >/dev/null || exit 1

# Older mailbox writers let the overdue reminder move the ask without retaining its first thread.
MOVED_ROOT="$(sk_new_root moved-issue)" || exit 1
sk_bind "$MOVED_ROOT"
MOVED_CH="$(sk_channel "$MOVED_ROOT")"
legacy_mailbox "$MOVED_ROOT" || exit 1
MOVED_ASK="$(sk_lm "$MOVED_ROOT" ask --item overseer --to owner --reserved --wait 900 \
  --file "$(sk_text moved-issue-ask 'Keep the replacement plan?')" --options keep,drop)" || exit 1
MOVED_ASK="${MOVED_ASK#id=}"
sk_poll "$MOVED_ROOT"
MOVED_FIRST="$(sk_state ".messages.${MOVED_CH}[] | select(.text | contains(\"Keep the replacement plan?\")) | .ts")"
[ -n "$MOVED_FIRST" ] || exit 1
MOVED_URL=https://linear.app/fixture/issue/BRAD-8
confirm_ask_issue "$MOVED_ROOT" "$MOVED_ASK" "$MOVED_URL" || exit 1
sk_ctl /_test/calls-reset >/dev/null || exit 1
sk_poll "$MOVED_ROOT"
assert_eq "$RC|$(calls_of chat.update)|$(calls_of chat.postMessage)|$(sk_state ".messages.${MOVED_CH}[] | select(.text | contains(\"$MOVED_URL\")) | .ts")" \
  "0|1|0|$MOVED_FIRST" "the legacy ask receives its issue link before the overdue rebind"
sk_ctl /_test/delete "{\"channel\":\"$MOVED_CH\",\"ts\":\"$MOVED_FIRST\"}" >/dev/null || exit 1
expire_issue_ask "$MOVED_ROOT" "$MOVED_ASK" || exit 1
sk_poll "$MOVED_ROOT"
MOVED_TS="$(sk_state ".messages.${MOVED_CH}[] | select(.text | contains(\"Keep the replacement plan?\")) | .ts")"
[ -n "$MOVED_TS" ] && [ "$MOVED_TS" != "$MOVED_FIRST" ] || exit 1
sk_ctl /_test/delete "{\"channel\":\"$MOVED_CH\",\"ts\":\"$MOVED_TS\"}" >/dev/null || exit 1
compact_issue_past_horizon "$MOVED_ROOT" || exit 1
sk_ctl /_test/calls-reset >/dev/null || exit 1
sk_poll "$MOVED_ROOT"
assert_eq "$RC|$(calls_of chat.update)|$(calls_of chat.postMessage)|$(asks "$MOVED_CH" "$MOVED_URL")" \
  "0|0|0|0" "compaction keeps the issue receipt after the ask moves and its replacement is deleted"

# A temporary permalink failure waits. A definite deletion leaves an editable ask.
REF_TS="$(sk_inject "$ISSUE_CH" U001 'Start from this conversation.')" || exit 1
sk_poll "$ISSUE_ROOT"
REF_ID="$(jq -er --arg delivery "$ISSUE_CH:$REF_TS" 'select(.delivery_id == $delivery) | .id' "$(sk_box "$ISSUE_ROOT")/to-lane.jsonl")" || exit 1
REF_ASK="$(sk_lm "$ISSUE_ROOT" ask --item overseer --to owner --ref "$REF_ID" --reserved --wait 900 \
  --file "$(sk_text referenced-ask 'Continue the old plan?')" --options continue,drop)" || exit 1
REF_ASK="${REF_ASK#id=}"
sk_poll "$ISSUE_ROOT"
REF_ASK_TS="$(sk_state ".messages.${ISSUE_CH}[] | select(.text | contains(\"Continue the old plan?\")) | .ts")"
[ -n "$REF_ASK_TS" ] || exit 1
REF_URL=https://linear.app/fixture/issue/BRAD-6
confirm_ask_issue "$ISSUE_ROOT" "$REF_ASK" "$REF_URL" || exit 1
sk_ctl /_test/fault '{"method":"chat.getPermalink","error":"service_unavailable"}' >/dev/null || exit 1
sk_ctl /_test/calls-reset >/dev/null || exit 1
sk_poll "$ISSUE_ROOT"
assert_eq "${ERR1%%=*}|$(calls_of chat.update)|$(calls_of chat.postMessage)" \
  "slack: slack-api-failed|0|0" "a transient reference read failure defers the edit and sends no reply"
sk_ctl /_test/delete "{\"channel\":\"$ISSUE_CH\",\"ts\":\"$REF_TS\"}" >/dev/null || exit 1
sk_poll "$ISSUE_ROOT"
assert_eq "$RC|$(calls_of chat.update)|$(calls_of chat.postMessage)|$(sk_state ".messages.${ISSUE_CH}[] | select(.text | contains(\"$REF_URL\")) | [.ts, (.text | contains(\"Referenced conversation\"))] | join(\"|\")")" \
  "0|1|0|$REF_ASK_TS|false" "a deleted reference does not prevent editing the surviving ask without a reply"
sk_lm "$ISSUE_ROOT" resolve --item overseer --id "$REF_ASK" >/dev/null || exit 1

# The reserved ask's replacement is a full overdue question when its first thread is gone.
RECOVERY_ROOT="$(sk_new_root recovered-issue)" || exit 1
sk_bind "$RECOVERY_ROOT"
RECOVERY_CH="$(sk_channel "$RECOVERY_ROOT")"
OVERDUE_ASK="$(sk_lm "$RECOVERY_ROOT" ask --item overseer --to owner --reserved --wait 900 \
  --file "$(sk_text overdue-issue-ask 'Approve the overdue plan?')" --options approve,drop)" || exit 1
OVERDUE_ASK="${OVERDUE_ASK#id=}"
sk_poll "$RECOVERY_ROOT"
OVERDUE_FIRST="$(sk_state ".messages.${RECOVERY_CH}[] | select(.text | contains(\"Approve the overdue plan?\")) | .ts")"
[ -n "$OVERDUE_FIRST" ] || exit 1
sk_ctl /_test/delete "{\"channel\":\"$RECOVERY_CH\",\"ts\":\"$OVERDUE_FIRST\"}" >/dev/null || exit 1
expire_issue_ask "$RECOVERY_ROOT" "$OVERDUE_ASK" || exit 1
sk_poll "$RECOVERY_ROOT"
OVERDUE_TS="$(sk_state ".messages.${RECOVERY_CH}[] | select(.text | contains(\"Approve the overdue plan?\")) | .ts")"
[ -n "$OVERDUE_TS" ] && [ "$OVERDUE_TS" != "$OVERDUE_FIRST" ] || exit 1
# A retained Slack post can predate the task label and presentation metadata.
# Keep the original stamp that the mailbox binding names.
OLD_OVERDUE="$(sk_state ".messages.${RECOVERY_CH}[] | select(.ts == \"$OVERDUE_TS\")" |
  jq -ce --arg channel "$RECOVERY_CH" 'del(.metadata) | .channel = $channel
    | .text |= sub("Overdue, no default. Owner Task from "; "Overdue, no default. Question from ")')" || exit 1
sk_ctl /_test/delete "{\"channel\":\"$RECOVERY_CH\",\"ts\":\"$OVERDUE_TS\"}" >/dev/null || exit 1
sk_ctl /_test/message "$OLD_OVERDUE" >/dev/null || exit 1
mv -- "$(sk_journal "$RECOVERY_ROOT")" "$SK_TMP/issue-overdue.aside" || exit 1
sk_poll "$RECOVERY_ROOT"
assert_eq "$RC|$(jq -r --arg id "$OVERDUE_ASK" --arg ts "$OVERDUE_TS" 'select(.id == $id and .thread == $ts and .parent) | .parent.excerpt' "$(sk_journal "$RECOVERY_ROOT")")" \
  "0|" "mailbox recovery restores the overdue post's binding without an excerpt"
OVERDUE_URL=https://linear.app/fixture/issue/BRAD-7
confirm_ask_issue "$RECOVERY_ROOT" "$OVERDUE_ASK" "$OVERDUE_URL" || exit 1
sk_ctl /_test/fault "{\"method\":\"conversations.replies\",\"ts\":\"$OVERDUE_TS\",\"error\":\"service_unavailable\"}" >/dev/null || exit 1
sk_ctl /_test/calls-reset >/dev/null || exit 1
sk_poll "$RECOVERY_ROOT" SLACK_INBOUND=queue
assert_eq "${ERR1%%=*}|$(calls_of chat.update)|$(calls_of chat.postMessage)" \
  "slack: slack-api-failed|0|0" "a temporary recovered-post read failure waits without sending an edit or a reply"
sk_poll "$RECOVERY_ROOT" SLACK_INBOUND=queue
assert_eq "$RC|$(calls_of chat.update)|$(calls_of chat.postMessage)|$(sk_state ".messages.${RECOVERY_CH}[] | select(.text | contains(\"$OVERDUE_URL\")) | [.ts, (.text | split(\"\\n\")[0])] | join(\"|\")")" \
  "0|1|0|$OVERDUE_TS|<@U001> <@U002> Overdue, no default. Owner Task from recovered-issue overseer:" "an issue edit preserves the recovered overdue question's header"

# --- controls, one mutant per rule ------------------------------------------------------------
sk_mutant answer-origin relay.py 'envelope\.get\("re"\) in slack_answered' 'envelope.get("re") in slack_answered and False'
ORIGIN_CONTROL="$(sk_new_root origin-control)"
sk_bind "$ORIGIN_CONTROL"
answer_origins sk_assert_red "$ORIGIN_CONTROL" "$(sk_channel "$ORIGIN_CONTROL")" control-origin slack-note || exit 1
sk_bin_reset

sk_mutant answer-revision relay.py 'envelope\.get\("answer_source"\) == "resolve"' 'True'
REVISION_CONTROL="$(sk_new_root revision-control)"
sk_bind "$REVISION_CONTROL"
answer_origins sk_assert_red "$REVISION_CONTROL" "$(sk_channel "$REVISION_CONTROL")" control-revision slack-chat-note || exit 1
sk_bin_reset

sk_mutant program-answer relay.py '        elif envelope.get\("delivery_id"\) and [^\n]*:\n[\s\S]*?\n        else:' '        else:'
PROGRAM_CONTROL="$(sk_new_root program-control)"
sk_bind "$PROGRAM_CONTROL"
program_answers sk_assert_red "$PROGRAM_CONTROL" "$(sk_channel "$PROGRAM_CONTROL")" control
sk_bin_reset

sk_mutant delivery mailbox.py '"--delivery-id", delivery_id, "--file"' '"--delivery-id", delivery_id + "." + str(os.getpid()), "--file"'
DELTA="$(sk_new_root delta)"
sk_bind "$DELTA"
crash_gap "$DELTA"
assert_eq "$GAP_COUNT" "3" "control: the delivery id dropped, the replayed note lands twice"
sk_bin_reset

sk_mutant resolve relay.py '(                outcome, answer_id = self\.mail\.answer\(thread\.envelope, text, delivery\))' '\1\n                if outcome == "answered":\n                    self.mail._run("resolve", "--item", "overseer", "--id", thread.envelope)'
EPS="$(sk_new_root eps)"
legacy_mailbox "$EPS" || exit 1
sk_bind "$EPS"
sk_lm "$EPS" ask --item overseer --to owner --file "$(sk_text q4 'Which?')" --options a,b --recommend a --effect none >"$SK_TMP/eps.out"
EPS_ASK="$(sed 's/^id=//' "$SK_TMP/eps.out")"
sk_poll "$EPS"
EPS_CH="$(sk_channel "$EPS")"
ASK4_TS="$(sk_state ".messages.${EPS_CH}[] | select(.text | contains(\"Which?\")) | .ts")"
sk_inject "$EPS_CH" U001 'b' "$ASK4_TS" >/dev/null
sk_poll "$EPS"
EPS_PENDING="$(sk_lm "$EPS" pending --item overseer --to owner | jq -r '.id')"
sk_inject "$EPS_CH" U001 'and another answer' "$ASK4_TS" >/dev/null
sk_poll "$EPS"
CONTROL_FAIL="$SK_FAIL"
CONTROL_RC=0
CONTROL_OUT="$(
  assert_eq "$EPS_PENDING=$(answers "$EPS" | wc -l | tr -d ' ')" "$EPS_ASK=2" "control probe: the first reply leaves the ask open and both replies remain answers"
  [ "$SK_FAIL" = "$CONTROL_FAIL" ]
)" || CONTROL_RC=$?
assert_eq "$CONTROL_RC" "1" "control: restoring close on the first reply fails the open-ask assertion"
sk_bin_reset

# Keep the resolution route and envelope, but suppress its journal append.
sk_mutant closure-journal relay.py 'self\.journal\.append\(t="resolved", id=str\(envelope\["re"\]\), source=str\(envelope\["id"\]\)\)' 'None if True else self.journal.append(t="resolved", id=str(envelope["re"]), source=str(envelope["id"]))'
CLOSE_ROOT="$(sk_new_root closure-journal)"
sk_bind "$CLOSE_ROOT"
sk_lm "$CLOSE_ROOT" ask --item overseer --to owner --file "$(sk_text closure 'Close?')" --options a,b --recommend a --effect none >"$SK_TMP/close.out"
CLOSE_ASK="$(sed 's/^id=//' "$SK_TMP/close.out")"
sk_poll "$CLOSE_ROOT"
sk_lm "$CLOSE_ROOT" resolve --item overseer --id "$CLOSE_ASK" >/dev/null
sk_poll "$CLOSE_ROOT"
CONTROL_FAIL="$SK_FAIL"
CONTROL_RC=0
CONTROL_OUT="$(
  assert_eq "$(jq -c '.open_asks' "$CLOSE_ROOT/tmp/slack/status.json")" "[]" "explicit close leaves no open ask in relay status"
  [ "$SK_FAIL" = "$CONTROL_FAIL" ]
)" || CONTROL_RC=$?
assert_eq "$CONTROL_RC" "1" "control: disabling closure journaling turns relay status red"
sk_bin_reset

sk_mutant closure-replay store.py 'self\.resolutions\.add\(str\(line\["source"\]\)\)' 'self.resolutions.update([])'
sk_poll "$CLOSE_ROOT"
sk_poll "$CLOSE_ROOT"
CONTROL_FAIL="$SK_FAIL"
CONTROL_RC=0
CONTROL_OUT="$(
  assert_eq "$(jq -s --arg id "$CLOSE_ASK" '[.[] | select(.t == "resolved" and .id == $id)] | length' "$(sk_journal "$CLOSE_ROOT")")" "1" "restart consumes the close once"
  [ "$SK_FAIL" = "$CONTROL_FAIL" ]
)" || CONTROL_RC=$?
assert_eq "$CONTROL_RC" "1" "control: losing source replay repeats the closure record"
sk_bin_reset

sk_mutant late-closure relay.py 'if thread_ts in state\.threads and env_id not in state\.resolutions:' 'if thread_ts in state.threads and env_id not in state.resolutions and at_epoch(str(envelope["at"])) >= self.settings.horizon(self.clock()):'
LATE_CONTROL="$(sk_new_root late-control)"
sk_bind "$LATE_CONTROL"
sk_lm "$LATE_CONTROL" ask --item overseer --to owner --file "$(sk_text late-control 'Delayed?')" --options a,b --recommend a --effect none >"$SK_TMP/late-control.out"
LATE_CONTROL_ASK="$(sed 's/^id=//' "$SK_TMP/late-control.out")"
sk_poll "$LATE_CONTROL"
sk_lm "$LATE_CONTROL" resolve --item overseer --id "$LATE_CONTROL_ASK" >/dev/null
LATE_CONTROL_CLOSE="$(jq -r .id "$(sk_box "$LATE_CONTROL")/to-lane.jsonl")"
sk_age_envelope "$LATE_CONTROL" "$LATE_CONTROL_CLOSE" 172800
sk_poll "$LATE_CONTROL" SLACK_THREAD_DAYS=1
CONTROL_FAIL="$SK_FAIL"
CONTROL_RC=0
CONTROL_OUT="$(
  assert_eq "$(jq -c .open_asks "$LATE_CONTROL/tmp/slack/status.json")" "[]" "late first observation closes relay state"
  [ "$SK_FAIL" = "$CONTROL_FAIL" ]
)" || CONTROL_RC=$?
assert_eq "$CONTROL_RC" "1" "control: applying post age to closure leaves relay state open"
sk_bin_reset

sk_mutant lock store.py 'fcntl\.LOCK_EX \| fcntl\.LOCK_NB' 'fcntl.LOCK_SH | fcntl.LOCK_NB'
sk_relay_start "$EPS"
sk_poll "$EPS"
assert_eq "$RC" "0" "control: the lock no longer exclusive, a second relay runs"
sk_relay_stop
sk_bin_reset

sk_mutant shared relay.py 'if bound == channel and other != path:' 'if bound == channel and other != path and False:'
sk_run -- listen --root "$PAIR_A" --root "$PAIR_B" --once
assert_eq "$RC" "0" "control: the one-channel rule gone, both roots poll one channel"
sk_bin_reset

sk_mutant horizon relay.py 'max\(float\(thread\.ts\), thread\.active\) >= self\.settings\.horizon\(self\.clock\(\)\)' 'True'
ZETA="$(sk_new_root zeta)"
sk_bind "$ZETA"
sk_rebind_at "$ZETA" "$(python3 -c 'import time; print("%.6f" % (time.time() - 9 * 86400))')"
ZETA_CH="$(sk_channel "$ZETA")"
OLD2="$(sk_inject "$ZETA_CH" U001 'old' '' "\"ts\": \"$OLD_TS\"")"
sk_inject "$ZETA_CH" U001 'late reply' "$OLD2" >/dev/null
sk_poll "$ZETA"
assert_eq "$(directives "$ZETA" | wc -l | tr -d ' ')" "2" "control: the horizon removed, the reply under the old thread is routed"
sk_bin_reset

sk_mutant owner relay.py 'if self\.mail_author\(message, bot_user\) != "owner":' 'if self.mail_author(message, bot_user) != "owner" and False:'
N2="$(sk_inject C001 U999 'not an owner' "$TS1" '"subtype": "thread_broadcast"')"
sk_event "$ROOT" C001 "$N2"
assert_eq "$(jq -s --arg d "C001:$N2" --arg ts "$TS1" '[.[] | select(.delivery_id == $d) | {text, thread_ts, parent_ts: .parent.ts}] == [{text:"not an owner", thread_ts:$ts, parent_ts:$ts}]' "$(sk_box "$ROOT")/to-lane.jsonl")" \
  "true" "control: the owner gate open, a non-owner thread broadcast is routed"
sk_bin_reset

sk_mutant notext relay.py 'if not lines:' 'if not lines and False:'
F2="$(sk_inject "$ZETA_CH" U001 '')"
sk_poll "$ZETA"
assert_lacks "$(posts "$ZETA_CH")" "$F2 | Only text and files are routed" "control: the no-text gate open, an empty message gets no reply"
sk_bin_reset

ZETA_FILES="$ZETA/tmp/slack/files"
sk_mutant files-dropped relay.py 'lines = \(\[text\] if text else \[\]\) \+ self\.fetch_files\(message\)' 'lines = [text] if text else []'
FC1="$(sk_inject "$ZETA_CH" U001 'see file' '' "\"files\": [$(sk_file F911 c.png image/png 'c')]")"
sk_poll "$ZETA"
assert_eq "$(text_of "$ZETA" "$ZETA_CH:$FC1")" "see file" "control: the files unread, the envelope names no file"
sk_bin_reset

sk_mutant signin api.py 'if resp\.headers\.get_content_type\(\) == "text/html" and copied != size:' 'if False:'
sk_ctl /_test/fault '{"method": "download", "signin": true}' >/dev/null
FC2="$(sk_inject "$ZETA_CH" U001 '' '' "\"files\": [$(sk_file F912 d.png image/png 'd')]")"
sk_poll "$ZETA"
assert_eq "$(text_of "$ZETA" "$ZETA_CH:$FC2")" "$ZETA_FILES/F912-d.png" "control: the sign-in check gone, the sign-in page is saved as the file"
sk_bin_reset

sk_mutant name store.py 're\.sub\(r"\[\^A-Za-z0-9\._-\]", "_", f"\{file_id\}-\{name\}"\)' 'f"{file_id}-{name}"'
FC3="$(sk_inject "$ZETA_CH" U001 '' '' "\"files\": [$(sk_file F913 'shots/e.png' image/png 'e')]")"
sk_poll "$ZETA"
assert_has "$(text_of "$ZETA" "$ZETA_CH:$FC3")" "file F913 not fetched: " "control: the name kept whole, a slash in it leaves the file unsaved"
sk_bin_reset

sk_mutant file-mode store.py 'os\.chmod\(directory, 0o700\)' 'os.chmod(directory, 0o755)'
sk_inject "$ZETA_CH" U001 '' '' "\"files\": [$(sk_file F914 f.png image/png 'f')]" >/dev/null
sk_poll "$ZETA"
assert_eq "$(sk_mode "$ZETA_FILES")" "755" "control: the directory mode unset, the files directory is readable by others"
sk_bin_reset

sk_mutant html-size relay.py 'size = given if isinstance\(given, int\) else None' 'size = None'
FC4="$(sk_inject "$ZETA_CH" U001 '' '' "\"files\": [$(sk_file F915 page.html text/html '<p>page</p>')]")"
sk_poll "$ZETA"
assert_eq "$(text_of "$ZETA" "$ZETA_CH:$FC4")" "file F915 not fetched: HTTP 200 sign-in page, the app needs files:read" \
  "control: the file's size unread, an HTML file is refused as the sign-in page"
sk_bin_reset

sk_mutant name-cut store.py '\[:NAME_CHARS\]' ''
FC5="$(sk_inject "$ZETA_CH" U001 '' '' "\"files\": [$(sk_file F916 "$(python3 -c 'print("n" * 300)')" text/plain 'long')]")"
sk_poll "$ZETA"
assert_has "$(text_of "$ZETA" "$ZETA_CH:$FC5")" "file F916 not fetched: " "control: the name uncut, a long name leaves the file unsaved"
sk_bin_reset

sk_mutant length api.py 'if declared is not None and declared\.strip\(\)\.isdigit\(\) and copied != int\(declared\):' 'if False:'
sk_ctl /_test/fault '{"method": "download", "cut": "length"}' >/dev/null
FC6="$(sk_inject "$ZETA_CH" U001 '' '' "\"files\": [$(sk_file F917 i.png image/png 'cut bytes')]")"
sk_poll "$ZETA"
assert_eq "$(text_of "$ZETA" "$ZETA_CH:$FC6")|$(cat "$ZETA_FILES/F917-i.png")" "$ZETA_FILES/F917-i.png|cut " \
  "control: the length unchecked, a body cut short is saved as the file"
sk_bin_reset

sk_mutant no-length api.py 'declared = resp\.headers\.get\("Content-Length"\)' 'declared = resp.headers.get("Content-Length", "0")'
sk_ctl /_test/fault '{"method": "download", "chunked": true}' >/dev/null
FC8="$(sk_inject "$ZETA_CH" U001 '' '' "\"files\": [$(sk_file F919 l.png image/png 'chunked bytes')]")"
sk_poll "$ZETA"
assert_eq "$(text_of "$ZETA" "$ZETA_CH:$FC8")" "file F919 not fetched: truncated 13 of 0 bytes" \
  "control: a missing Content-Length read as zero, a whole chunked body is refused"
sk_bin_reset

sk_mutant http-exception api.py 'except http\.client\.HTTPException as err:' 'except LookupError as err:'
sk_file F918 j.png image/png 'cut bytes' >/dev/null
sk_ctl /_test/fault '{"method": "download", "cut": "chunked"}' >/dev/null
sk_recovery "$ZETA" download "$SK_URL/_files/F918"
sk_assert_red "$(printf '%s\n' "$OUT" | tail -n 1 | jq -r .error)" 'file-not-fetched' 'control: omitting the download catch breaks its file-not-fetched key'
sk_bin_reset

sk_mutant mark-seen relay.py 'if self\.react\("reactions\.add", ts, SEEN\):' 'if False and self.react("reactions.add", ts, SEEN):'
MC1="$(sk_inject "$ZETA_CH" U001 'mark me')"
sk_poll "$ZETA"
assert_eq "$(sk_reactions "$ZETA_CH" "$MC1")" "" "control: the seen mark gone, a delivered directive carries no reaction"
sk_bin_reset

for retry in poll delivery; do
  case "$retry" in
    poll) sk_mutant same-poll relay.py '(                print_refusal\(err\)\n                self\.catch_up_at = self\.clock\(\) \+ err\.retry_after\n)' '\1        self.mark_seen(self.state.delivered)\n' ;;
    delivery) sk_mutant delivery-sweep relay.py '(        notice\("delivered", f"ts=\{ts\} id=\{envelope\} path=\{path\}"\)\n)        self.mark_seen\(\[ts\]\)' '\1        self.mark_seen(self.state.delivered)' ;;
  esac
  RETRY_ROOT="$(sk_new_root "retry-$retry")"
  sk_bind "$RETRY_ROOT"
  RETRY_CH="$(sk_channel "$RETRY_ROOT")"
  RETRY_TS="$(sk_inject "$RETRY_CH" U001 'Refuse first mark')"
  sk_inject "$RETRY_CH" U001 'Mark next delivery' >/dev/null
  sk_ctl /_test/fault '{"method": "reactions.add", "error": "internal_error"}' >/dev/null
  sk_poll "$RETRY_ROOT"
  sk_assert_red "$(sk_reactions "$RETRY_CH" "$RETRY_TS")" '' "control: $retry retry marks a newly refused delivery in the same poll"
  sk_bin_reset
done

sk_mutant mark-cursor relay.py 'if self\.state\.delivered\.get\(ts\) not in read:' 'if False:'
CURSOR_ROOT="$(sk_new_root mark-cursor)"
sk_bind "$CURSOR_ROOT"
CURSOR_CH="$(sk_channel "$CURSOR_ROOT")"
MC2="$(sk_inject "$CURSOR_CH" U001 'unread')"
sk_poll "$CURSOR_ROOT"
assert_eq "$(sk_reactions "$CURSOR_CH" "$MC2")" "white_check_mark" "control: the cursor unread, an unread directive is marked read"
sk_bin_reset

sk_mutant answer-read relay.py 'e\["box"\] == "to-lane" and e\["line"\] is not None' 'e["box"] == "to-lane" and e["kind"] == "directive" and e["line"] is not None'
AR="$(sk_new_root answer-read)"
sk_bind "$AR"
answer_read "$AR" "$(sk_channel "$AR")" answer-control
assert_eq "$ANSWER_SEEN|$(sk_reactions "$(sk_channel "$AR")" "$ANSWER")" "answer eyes|eyes" \
  "control: the read rule kept to directives, an answer the overseer read lands and keeps eyes"
sk_bin_reset

sk_mutant mark-fatal relay.py 'print_refusal\(err\)\n                return False' 'raise err'
sk_ctl /_test/fault '{"method": "reactions.add", "error": "missing_scope"}' >/dev/null
sk_inject "$ZETA_CH" U001 'scope missing' >/dev/null
sk_poll "$ZETA"
assert_eq "$RC" "1" "control: a refused mark raised, the poll fails"
sk_bin_reset

while IFS=$'\t' read -r error method <&3; do
  sk_mutant "settled-$error" relay.py "(MARK_SETTLED = \\{[^}\\n]*)\"[a-z.]+\": \"$error\"(, )?" '\1'
  SR="$(sk_new_root "settle-$error")"
  sk_bind "$SR"
  SR_CH="$(sk_channel "$SR")"
  MS="$(swap_due "$SR" "$SR_CH" 'settle me')"
  sk_ctl /_test/fault "{\"method\": \"$method\", \"error\": \"$error\"}" >/dev/null
  sk_poll "$SR"
  sk_assert_red "$ERR1|$(mark_of "$SR" "$MS")" "|white_check_mark" \
    "control: $error no longer settled, the swap is printed as refused and no check is journaled"
  sk_bin_reset
done 3<<<"$(settle_rows)"

sk_mutant mark-read-refused relay.py '        try:\n            read = self\.read_membership\(\)\n        except Refusal as err:\n            print_refusal\(err\)\n            return\n' '        read = self.read_membership()\n'
sk_inject "$MU_CH" U001 'refused read' >/dev/null
touch "$MU/tmp/drain-refused"
sk_lm "$MU" notice --item overseer --to owner --file "$(sk_text n21 'Held back.')" >/dev/null
sk_poll "$MU"
assert_eq "$RC $(asks "$MU_CH" 'Held back.')" "1 1" "control: a refused receipts read raised, the poll fails after posting"
rm -- "${MU:?}/tmp/drain-refused"
sk_bin_reset

sk_mutant markup-skipped relay.py 'text = plain\(\(message\.get\("text"\) or ""\)\.strip\(\), self\.user_name\)' 'text = (message.get("text") or "").strip()'
MK1="$(sk_inject "$ZETA_CH" U001 'a &amp; b')"
sk_poll "$ZETA"
assert_eq "$(text_of "$ZETA" "$ZETA_CH:$MK1")" "a &amp; b" "control: the markup unread, Slack's escape lands as sent"
sk_bin_reset

sk_mutant markup-order markup.py 'return text\.replace\("&lt;", "<"\)\.replace\("&gt;", ">"\)\.replace\("&amp;", "&"\)' 'return text.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">")'
MK2="$(sk_inject "$ZETA_CH" U001 'typed &amp;lt;')"
sk_poll "$ZETA"
assert_eq "$(text_of "$ZETA" "$ZETA_CH:$MK2")" "typed <" "control: &amp; unescaped first, a typed &lt; lands as <"
sk_bin_reset

sk_mutant text-check relay.py \
  '(text, body_arg = outbound\(self\.path, text, file_comment=bool\(attach\)\)\n[ \t]+)secret_check\(text\.encode\(\), f"id=\{env_id\}"\)' \
  '\1secret_check(b"", f"id={env_id}")'
sk_lm "$ZETA" notice --item overseer --to owner --file "$(sk_text s2 'leak xoxb-0123456789-abcdefghij')" >/dev/null
sk_poll "$ZETA"
assert_eq "$(asks "$ZETA_CH" 'xoxb-0123456789')" "1" "control: the outbound text unchecked, a token posts"
sk_bin_reset

sk_mutant report-bytes relay.py 'checked_file\(attach, f"id=\{env_id\} file=\{attach\}"\)' 'checked_file(attach, f"id={env_id} file={attach}") if False else Path(attach).read_bytes()'
mkdir -p "$ZETA/tmp/progress-reports"
printf 'ghp_%s\n' "abcdefghijklmnopqrstuvwxyz0123456789" > "$ZETA/tmp/progress-reports/leak.md"
sk_lm "$ZETA" notice --item overseer --to owner --attach "$ZETA/tmp/progress-reports/leak.md" --file "$(sk_text n8 'Leaky report.')" >/dev/null
sk_poll "$ZETA"
assert_eq "$(sk_state '[.uploads[] | select(. | contains("ghp_"))] | length')" "1" "control: the report bytes unchecked, a token uploads"
sk_bin_reset

sk_mutant body-arg markup.py 'return markdown, "markdown_text"' 'return markdown, "text"'
sk_lm "$ZETA" notice --item overseer --to owner --file "$(sk_text n13 'Plain again.')" >/dev/null
sk_poll "$ZETA"
assert_eq "$(sk_state ".messages.${ZETA_CH}[] | select(.text == \"Plain again.\") | .body_arg")" "text" "control: the body sent as text, Slack renders mrkdwn"
sk_bin_reset

sk_mutant deadline relay.py 'It stands at \{local_time\(str\(envelope\[.deadline.\]\)\)\}' 'It stands at {envelope["deadline"]}'
sk_lm "$ZETA" ask --item overseer --to owner --file "$(sk_text q11 'Zulu deadline?')" --options a,b --recommend a --effect none >/dev/null
sk_poll "$ZETA"
assert_eq "$(sk_state ".messages.${ZETA_CH}[] | select(.text | contains(\"Zulu deadline?\")) | .text | contains(\"<!date^\")")" "false" \
  "control: the deadline as its raw stamp, the ask posts with no date token"
sk_bin_reset

sk_mutant swallow relay.py 'if self\.post_failed is not None:\n            raise self\.post_failed(?=\n        self\.last_ok = self\.clock\(\))' 'if self.post_failed is not None:\n            self.post_failed = None'
sk_lm "$ZETA" ask --item overseer --to owner --file "$(sk_text q9 'Swallowed?')" --options a,b --recommend a --effect none >/dev/null
sk_ctl /_test/fault '{"method": "chat.postMessage", "error": "not_in_channel", "times": 1}' >/dev/null
sk_poll "$ZETA"
assert_eq "$RC=$(jq -r '.last_poll_ok' "$ZETA/tmp/slack/status.json")" "0=true" "control: the post failure swallowed, a refused post reads as a clean poll"
sk_bin_reset


sk_mutant start relay.py 'elif self\.started_before\(envelope\):' 'elif False:'
ETA="$(sk_new_root eta)"
sk_lm "$ETA" notice --item overseer --to owner --file "$(sk_text n9 'Before the start.')" >/dev/null
sk_bind "$ETA"
sk_poll "$ETA"
assert_eq "$(asks "$(sk_channel "$ETA")" 'Before the start.')" "1" "control: the start horizon removed, a notice from before the start posts"
sk_bin_reset

# One binding owns adoption, repeat setup and delivery progress independently.
while read -r mode want; do
  LIFE="$(sk_new_root "lifetime-$mode")"
  sk_lm "$LIFE" ask --item overseer --to owner --file "$(sk_text lifetime 'Lifetime ask?')" --options yes,no --recommend no --effect none >/dev/null
  case "$mode" in seed) sk_mutant seed relay.py 'self\.journal\.append\(t="seen", ts=self\.binding\.bound_at\)' 'self.journal.append(t="seen", ts="0")' ;; floor) sk_mutant floor relay.py 'oldest = max\(thread.seen, self.binding.bound_at, key=float\)' 'oldest = thread.seen' ;; esac
  sk_run -- setup --root "$LIFE" --take C777
  sk_poll "$LIFE"
  LIFE_ASK="$(sk_state '[.messages.C777[] | select(.text | contains("Lifetime ask?"))][-1].ts')"
  QUEUED="$(sk_inject C777 U001 queued "$PRE_PARENT")"
  ANSWER="$(sk_inject C777 U001 yes "$LIFE_ASK")"
  BOUND="$(jq -r .bound_at "$LIFE/tmp/slack/binding.json")"
  if [ "$mode" = repeat ]; then
    sk_mutant repeat verbs.py 'bound_before.bound_at if bound_before else f"\{time.time\(\):.6f\}"' 'f"{time.time():.6f}"'
  fi
  sk_run SLACK_OWNERS="$OWNER" -- setup --root "$LIFE" --take C777
  sk_poll "$LIFE"
  assert_eq "$(jq -sr --arg pre "$PRE_REPLY" --arg root "$PRE_PARENT" --arg q "$QUEUED" --arg a "$ANSWER" '[any(.[]; .delivery_id == ("C777:"+$pre)), any(.[]; .delivery_id == ("C777:"+$root)), any(.[]; .delivery_id == ("C777:"+$q)), any(.[]; .delivery_id == ("C777:"+$a) and .kind == "answer")] | @json' "$(sk_box "$LIFE")/to-lane.jsonl")=$(jq -r --arg bound "$BOUND" '.bound_at == $bound' "$LIFE/tmp/slack/binding.json")" \
    "$want" "$mode: the stable binding excludes prior messages and retains queued directives and answers"
  sk_bin_reset
done <<'ROWS'
production [false,false,true,true]=true
floor [true,false,true,true]=true
seed [false,true,true,true]=true
repeat [false,false,false,false]=false
ROWS


# A one-shot fault must hit this ask, not a prior row's pending retry.
NET="$(sk_new_root network)"
sk_bind "$NET"
sk_poll "$NET"
sk_mutant network api.py 'raise Refusal\("slack-unreachable", ' 'raise Refusal("slack-response-lost", '
sk_lm "$NET" ask --item overseer --to owner --file "$(sk_text q10 'Never sent?')" --options a,b --recommend a --effect none >"$SK_TMP/ask10.out"
ASK10="$(sed 's/^id=//' "$SK_TMP/ask10.out")"
sk_ctl /_test/fault '{"method": "chat.postMessage", "refuse": true, "times": 1}' >/dev/null
sk_poll "$NET"
assert_eq "${ERR1%% (*}" "slack: slack-response-lost=chat.postMessage" \
  "control: the network mutant classifies the unsent request as a lost response"
assert_eq "$RC=$(jq -r "select(.t == \"out\" and .id == \"$ASK10\" and .state != \"inflight\") | .state" "$(sk_journal "$NET")")=$(asks "$(sk_channel "$NET")" 'Never sent?')" "0=unknown=0" \
  "control: a refused connection read as a lost response, the unsent ask is journaled unknown"
sk_bin_reset

# --- root post identity -------------------------------------------------------
post_identity_rows() {
  local named plain named_channel plain_channel ask owner outsider empty bad_icon before first second lost lost_ts reply
  named="$(sk_new_root identity-named)" || return 1
  plain="$(sk_new_root identity-plain)" || return 1
  sk_bind "$named"
  [ "$RC" = 0 ] || return 1
  sk_bind "$plain"
  [ "$RC" = 0 ] || return 1
  named_channel="$(sk_channel "$named")" || return 1
  plain_channel="$(sk_channel "$plain")" || return 1
  printf '[env]\nSLACK_POST_NAME = "Named overseer"\nSLACK_POST_ICON = ":robot_face:"\n' \
    >"$named/kendex.settings.toml" || return 1
  sk_ctl /_test/oauth-scopes '{"scopes":"chat:write, chat:write.customize"}' >/dev/null || return 1
  SK_RUN_FROM="$named" sk_run -- listen --root "$named" --root "$plain" --once
  [ "$RC" = 0 ] || return 1

  ask="$(sk_lm "$named" ask --item overseer --to owner --options yes,no --recommend yes \
    --effect none --file "$(sk_text identity-ask 'Identity question?')")" || return 1
  sk_lm "$named" notice --item overseer --to owner \
    --file "$(sk_text identity-notice 'Identity notice')" >/dev/null || return 1
  sk_lm "$plain" notice --item overseer --to owner \
    --file "$(sk_text identity-plain 'Default identity notice')" >/dev/null || return 1
  outsider="$(sk_inject "$named_channel" U404 'Not authorized')" || return 1
  empty="$(sk_inject "$named_channel" U001 '')" || return 1
  SK_RUN_FROM="$named" sk_run -- listen --root "$named" --root "$plain" --once
  [ "$RC" = 0 ] || return 1
  sk_lm "$named" resolve --item overseer --id "${ask#id=}" \
    --text "$(sk_text identity-answer 'Identity answer')" >/dev/null || return 1
  sk_poll "$named"
  [ "$RC" = 0 ] || return 1
  mkdir -- "$named/subdirectory" || return 1
  SK_RUN_FROM="$named/subdirectory" sk_run -- post --channel "$named_channel" --text 'Identity from slack post'
  [ "$RC" = 0 ] || return 1

  assert_eq "$(sk_ctl /_test/state | jq -c --arg channel "$named_channel" --arg outsider "$outsider" --arg empty "$empty" '
    [.messages[$channel][] | select(.bot_id == "B01")] as $posts
    | [($posts | length), ([$posts[] | select(.username == "Named overseer"
      and .icon_emoji == ":robot_face:" and (has("icon_url") | not))] | length),
      (["Identity question?", "Identity notice", "Identity answer", "Identity from slack post"]
        | all(. as $text | any($posts[]; .text | contains($text)))),
      ([$outsider, $empty] | all(. as $ts | any($posts[]; .thread_ts == $ts)))]')" \
    '[6,6,true,true]' "asks, notices, answers, direct posts and both refusal replies carry the root identity"
  assert_eq "$(sk_ctl /_test/state | jq -c --arg channel "$plain_channel" '
    [.messages[$channel][] | select(.user == "UBOT") | [has("username"), has("icon_emoji"), has("icon_url")]]')" \
    '[[false,false,false]]' "an unset root sends no identity fields while sharing the launch root's client"
  sk_run -- listen --status --root "$named"
  assert_eq "$RC|${OUT%% state=*}|$(field "$OUT" state)|$(field "$OUT" missing_scope)" \
    "0|slack: slack-relay=$named|ok|" "status names the healthy root with the granted scope"

  printf '[env]\nSLACK_POST_ICON = "https://example.test/overseer.png"\n' \
    >"$plain/kendex.settings.toml" || return 1
  SK_RUN_FROM="$named" sk_run -- post --root "$plain" --text 'Identity with an image'
  [ "$RC" = 0 ] || return 1
  assert_eq "$(sk_ctl /_test/state | jq -c --arg channel "$plain_channel" '
    .messages[$channel] | last | [.icon_url, has("username"), has("icon_emoji")]')" \
    '["https://example.test/overseer.png",false,false]' "an icon-only root sends an HTTPS image URL"
  before="$(calls_of chat.postMessage)" || return 1
  for bad_icon in 'robot_face' 'http://example.test/icon.png' 'https:///icon.png' 'https://example.test:wrong/icon' \
                  'https://image-user:image-password@example.test/icon.png' 'https://@example.test/icon.png'; do
    sk_run "SLACK_POST_ICON=$bad_icon" -- post --root "$plain" --text 'Invalid identity'
    assert_eq "$RC" 2 "invalid icon $bad_icon is refused"
    assert_has "$ERR1" "setting-invalid=SLACK_POST_ICON" "the refusal identifies the invalid icon setting"
    assert_lacks "$ERR" "$bad_icon" "a refusal omits the supplied icon value"
  done
  assert_eq "$(calls_of chat.postMessage)" "$before" "invalid icons never reach chat.postMessage"

  printf '[env]\n' >"$plain/kendex.settings.toml" || return 1
  sk_ctl /_test/oauth-scopes '{"scopes":"chat:write"}' >/dev/null || return 1
  owner="$(sk_inject "$named_channel" U001 'Still deliver owner messages')" || return 1
  sk_run -- listen --root "$named" --root "$plain" --once
  [ "$RC" = 0 ] || return 1
  assert_has "$(directives "$named")" "$named_channel:$owner" "missing customization permission does not block owner delivery"
  sk_run -- listen --status --root "$named" --root "$plain"
  first="$(printf '%s\n' "$OUT" | sed -n '1p')"
  second="$(printf '%s\n' "$OUT" | sed -n '2p')"
  assert_eq "$RC|${first%% state=*}|$(field "$first" state)|$(field "$first" missing_scope)" \
    "0|slack: slack-relay=$named|failing|chat:write.customize" "status names the configured root's missing grant"
  assert_eq "${second%% state=*}|$(field "$second" state)|$(field "$second" missing_scope)" \
    "slack: slack-relay=$plain|ok|" "status names the unconfigured root on the same token as healthy"
  sk_ctl /_test/oauth-scopes '{"scopes":null}' >/dev/null || return 1
  sk_poll "$named"
  [ "$RC" = 0 ] || return 1
  sk_run -- listen --status --root "$named"
  assert_eq "$RC|${OUT%% state=*}|$(field "$OUT" state)|$(field "$OUT" missing_scope)" \
    "0|slack: slack-relay=$named|ok|" "status names the healthy root when scope information is unavailable"

  lost="$(sk_lm "$named" ask --item overseer --to owner --options yes,no --reserved \
    --file "$(sk_text identity-lost 'Recover this customized ask?')")" || return 1
  lost="${lost#id=}"
  sk_ctl /_test/fault '{"method":"chat.postMessage","cut":"length"}' >/dev/null || return 1
  sk_poll "$named"
  assert_eq "$RC|$(jq -c .unknown "$named/tmp/slack/status.json")" \
    "0|[\"$lost\"]" "a lost response leaves the customized ask unknown"
  first="$(sk_ctl /_test/state | jq -c --arg channel "$named_channel" --arg id "$lost" '
    .messages[$channel][] | select(.metadata.event_payload.id == $id)')" || return 1
  lost_ts="$(jq -er .ts <<< "$first")" || return 1
  assert_eq "$(jq -c '[.bot_id, has("user"), .username]' <<< "$first")" \
    '["B01",false,"Named overseer"]' "Slack accepted the customized ask with a bot id and no user"
  reply="$(sk_inject "$named_channel" U001 'Continue the original ask' "$lost_ts")" || return 1
  sk_poll "$named"
  assert_eq "$RC|$(jq -cs --arg id "$named_channel:$reply" '
    [.[] | select(.delivery_id == $id) | [.kind, .re]]' "$(sk_box "$named")/to-lane.jsonl")" \
    "0|[[\"answer\",\"$lost\"]]" "the owner's reply answers the original customized ask after readback"
  assert_eq "$(sk_ctl /_test/state | jq -c --arg channel "$named_channel" --arg id "$lost" '
    [.messages[$channel][] | select(.metadata.event_payload.id == $id) | .ts]')" \
    "[\"$lost_ts\"]" "the recovered ask was posted once"

  printf '[env]\nSLACK_POST_ICON = "http://example.test/invalid.png"\n' \
    >"$plain/kendex.settings.toml" || return 1
  sk_lm "$plain" notice --item overseer --to owner \
    --file "$(sk_text identity-held 'Notice awaiting a repaired icon')" >/dev/null || return 1
  before="$(calls_of chat.postMessage)" || return 1
  sk_relay_start "$plain" SLACK_INBOUND=queue
  sk_run -- listen --status --root "$plain"
  first="${OUT#* fix=}"
  assert_eq "$RC|${OUT%% state=*}|$(field "$OUT" state)|${first%% *}" \
    "0|slack: slack-relay=$plain|failing|setting-invalid=SLACK_POST_ICON" "status names the root and its refused icon"
  assert_has "$(cat "$SK_TMP/relay.err")" "setting-invalid=SLACK_POST_ICON" "the running listener diagnoses the invalid icon"
  owner="$(sk_inject "$plain_channel" U001 'Deliver despite the invalid icon')" || return 1
  sk_ctl /_test/state | jq --arg channel "$plain_channel" --arg ts "$owner" \
    '.messages[$channel][] | select(.ts == $ts) | . + {channel: $channel}' >"$SK_TMP/event.json" || return 1
  sk_run SLACK_INBOUND=queue -- deliver --root "$plain" <"$SK_TMP/event.json"
  assert_eq "$RC|$(field "$OUT" path)|$(landed "$plain" "$plain_channel:$owner" 1)" \
    '0|queue|Deliver despite the invalid icon' "the queue listener delivers while its icon is refused"
  sk_relay_stop
  assert_eq "$(calls_of chat.postMessage)" "$before" "the invalid icon blocks the pending notice before posting"
  printf '[env]\nSLACK_POST_ICON = ":robot_face:"\n' >"$plain/kendex.settings.toml" || return 1
  sk_poll "$plain" SLACK_INBOUND=queue
  assert_eq "$RC|$(sk_ctl /_test/state | jq -c --arg channel "$plain_channel" '
    [.messages[$channel][] | select(.text == "Notice awaiting a repaired icon") | .icon_emoji]')" \
    '0|[":robot_face:"]' "restarting with a repaired icon posts the queued notice once"
}
post_identity_rows || bad "root post identity fixture completed" "$ERR"

# --- refusal replies without the post scope -----------------------------------
refusal_reply_scope_rows() {
  local mode scopes attempts poll_rc scope last_error root channel outsider empty owner before
  while read -r mode scopes attempts poll_rc scope; do
    root="$(sk_new_root "refusal-scope-$mode")" || return 1
    sk_bind "$root"
    [ "$RC" = 0 ] || return 1
    channel="$(sk_channel "$root")" || return 1
    printf '[env]\nSLACK_POST_NAME = "Named overseer"\n' >"$root/kendex.settings.toml" || return 1
    sk_ctl /_test/oauth-scopes "{\"scopes\":$scopes}" >/dev/null || return 1
    sk_poll "$root"
    [ "$RC" = 0 ] || return 1
    last_error=''
    if [ "$mode" = absent-header ]; then
      sk_ctl /_test/fault '{"method":"chat.postMessage","error":"missing_scope","times":2}' >/dev/null || return 1
      last_error='slack-api-failed=chat.postMessage error=missing_scope'
    fi
    outsider="$(sk_inject "$channel" U404 'Do not deliver this outsider message')" || return 1
    empty="$(sk_inject "$channel" U001 '')" || return 1
    owner="$(sk_inject "$channel" U001 'Deliver after both refusals')" || return 1
    before="$(calls_of chat.postMessage)" || return 1
    sk_poll "$root"
    assert_eq "$RC|$(jq -r .last_error "$root/tmp/slack/status.json")" "$poll_rc|$last_error" \
      "$mode: the poll retains the cause when Slack refuses a reply"
    assert_eq "$(jq -cs --arg outsider "$outsider" --arg empty "$empty" '
      [.[] | select(.t == "in" and (.ts == $outsider or .ts == $empty)) | [.kind, .reason]]
    ' "$(sk_journal "$root")")" '[["ignored","not-owner"],["ignored","no-text"]]' \
      "$mode: catch-up journals both ignored reasons"
    assert_eq "$(directives "$root")|$(jq -r .seen_ts "$root/tmp/slack/status.json")" \
      "$channel:$owner Deliver after both refusals|$owner" "$mode: catch-up delivers the later owner message and advances"
    assert_eq "$(calls_of chat.postMessage)|$(sk_ctl /_test/state | jq -c --arg channel "$channel" '
      [.messages[$channel][] | select(.bot_id)]')" "$((before + attempts))|[]" \
      "$mode: a refused reply never lands under the default identity"
    sk_run -- listen --status --root "$root"
    assert_eq "$RC|${OUT%% state=*}|$(field "$OUT" state)|$(field "$OUT" missing_scope)" \
      "0|slack: slack-relay=$root|failing|$scope" "$mode: status names the root and the confirmed missing grant"
  done <<'ROWS'
known-grant-missing "chat:write" 0 0 chat:write.customize
absent-header null 2 1
ROWS
}
refusal_reply_scope_rows || bad "refusal reply scope fixture completed" "$ERR"

# --- app posts route by owner identity, except for the relay's own posts -------
owner_app_rows() {
  local root channel name user fields expected ts actual
  local stamps=() expected_rows=() names=()
  root="$(sk_new_root owner-app)" || return 1
  sk_bind "$root"
  [ "$RC" = 0 ] || return 1
  channel="$(sk_channel "$root")" || return 1
  while IFS='|' read -r name user fields expected; do
    ts="$(sk_inject "$channel" "$user" 'App message' '' "$fields")" || return 1
    stamps+=("$ts")
    expected_rows+=("$expected")
    names+=("$name")
  done <<'ROWS'
direct owner|U001||[["directive","owner","App message"]]
named app|U001|"app_id":"A001","bot_id":"B002","bot_profile":{"name":"Dot"}|[["directive","owner","[Via Dot]\nApp message"]]
app id only|U001|"app_id":"A001"|[["directive","owner","[Via A001]\nApp message"]]
bot id only|U001|"bot_id":"B002"|[["directive","owner","[Via B002]\nApp message"]]
relay user|UBOT|"app_id":"A001"|[]
relay bot id|U001|"bot_id":"B01"|[]
other bot user|U404|"bot_id":"B002"|[]
other app user|U999|"app_id":"A001"|[]
no user||"bot_id":"B002"|[]
ROWS
  sk_poll "$root"
  [ "$RC" = 0 ] || return 1
  sk_poll "$root"
  [ "$RC" = 0 ] || return 1
  local i
  for i in "${!stamps[@]}"; do
    actual="$(jq -cs --arg d "$channel:${stamps[$i]}" '
      [.[] | select(.delivery_id == $d) | [.kind, .from, .text]]' "$(sk_box "$root")/to-lane.jsonl")" || return 1
    assert_eq "$actual" "${expected_rows[$i]}" "${names[$i]}: owner delivery and app label across two polls"
  done

  local top first second successor record expected_context
  top="$(sk_inject "$channel" U001 'App root' '' '"bot_id":"B002","bot_profile":{"name":"Dot"}')" || return 1
  sk_inject "$channel" U001 'Relay post' "$top" '"bot_id":"B01"' >/dev/null || return 1
  sk_inject "$channel" U404 'Other bot' "$top" '"bot_id":"B002"' >/dev/null || return 1
  first="$(sk_inject "$channel" U001 'App reply' "$top" '"app_id":"A001","bot_profile":{"name":"Dot"}')" || return 1
  second="$(sk_inject "$channel" U001 'Bot id reply' "$top" '"bot_id":"B002"')" || return 1
  sk_poll "$root"
  [ "$RC" = 0 ] || return 1
  record="$root/tmp/workflow-state-oversee.json"
  jq -c '.controller.generation = 1' "$record" >"$SK_TMP/owner-app-record" && mv -- "$SK_TMP/owner-app-record" "$record" || return 1
  successor="$(sk_inject "$channel" U001 'Successor reply' "$top")" || return 1
  sk_poll "$root"
  [ "$RC" = 0 ] || return 1
  actual="$(jq -cs --arg top "$top" --arg first "$first" --arg second "$second" --arg successor "$successor" '
    [.[] | select(.delivery_id | endswith(":" + $first) or endswith(":" + $second) or endswith(":" + $successor))
     | [.parent.ts == $top, .parent.author, .parent.excerpt, [.parent.thread[] | [.author, .text]]]]' \
    "$(sk_box "$root")/to-lane.jsonl")" || return 1
  expected_context="$(jq -c . <<'JSON'
[
  [true, "owner", "[Via Dot] App root", [
    ["app", "Relay post"], ["app", "Other bot"], ["owner", "[Via Dot]\nApp reply"]]],
  [true, "owner", "[Via Dot] App root", [["owner", "[Via B002]\nBot id reply"]]],
  [true, "owner", "[Via Dot] App root", [
    ["owner", "[Via Dot]\nApp root"], ["app", "Relay post"], ["app", "Other bot"], ["owner", "[Via Dot]\nApp reply"],
    ["owner", "[Via B002]\nBot id reply"], ["owner", "Successor reply"]]]
]
JSON
  )" || return 1
  assert_eq "$actual" "$expected_context" \
    "app labels and author identity stay consistent in the current and successor generation's parent and thread"
}
owner_app_rows || bad "owner app fixture completed" "$ERR"

sk_summary
