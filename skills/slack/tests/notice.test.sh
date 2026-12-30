#!/usr/bin/env bash
# Owner notice routing through the real relay and lane-mail. Slack supplies
# channel:ts delivery ids and thread pointers; the host worker supplies an
# operation id for voice. A pane note and an owner ask carry no delivery id.
# A satellite's jarvis-session forward supplies a forward-<sha256> key and a
# final provenance line, written here as literal text in the framed form
# forward.py writes and the legacy form it once wrote.
set -euo pipefail
. "$(dirname "$0")/lib/harness.sh"
set -e

sk_fake_start
# Jarvis produces the deadline event; the real mailbox and relay judge each
# candidate with fake time. Shared send recovery remains in recovery.test.sh.
for page_case in accepted linked-home read no-event unanswered ordinary foreign same-basename legacy seed horizon hold-answer hold-read hold-release read-during-prepare compacted-read missed invalid capability refusal-accepted refusal-read unknown; do
  ROOT="$(sk_new_root "page $page_case")"
  sk_bind "$ROOT"
  PAGE_RC=0
  env -i PATH="$PATH" HOME="$SK_TMP/home" LANG=C PYTHONDONTWRITEBYTECODE=1 \
    GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" AGENT_RUNTIME_CACHE="$AGENT_RUNTIME_CACHE" \
    SLACK_ORCH_DIR="$SK_ROOT/skills/orch" SLACK_BOT_TOKEN="$SK_TOKEN" \
    SLACK_OWNERS="$OWNERS" SLACK_API_URL="$SK_URL" SLACK_JARVIS_SESSION_FILE=tmp/page-presence \
    python3 "$SK_ROOT/skills/slack/tests/lib/owner_unread_probe.py" "${SK_BIN%/*}/lib" "$ROOT" "$page_case" \
    "$SK_ROOT/skills/jarvis/scripts/lib/watch.py" >"$SK_TMP/page-$page_case.log" 2>&1 || PAGE_RC=$?
  assert_eq "$PAGE_RC" 0 "$page_case: canonical unread page admission and root status"
  [ "$PAGE_RC" -eq 0 ] || cat "$SK_TMP/page-$page_case.log"
done

sk_copy page-binding-control
mkdir -p "${SK_BIN%/slack/scripts/slack}/jarvis"
cp -R "$SK_ROOT/skills/jarvis/scripts" "${SK_BIN%/slack/scripts/slack}/jarvis/scripts"
PAGE_PRODUCER="${SK_BIN%/slack/scripts/slack}/jarvis/scripts/lib/watch.py"
python3 - "$PAGE_PRODUCER" <<'PY'
from pathlib import Path
import sys
path = Path(sys.argv[1])
text = path.read_text()
before = 'root_events.extend((common, block) for block in unread_events)'
after = 'root_events.extend((root, block) for block in unread_events)'
assert text.count(before) == 1
changed = text.replace(before, after)
assert changed != text
path.write_text(changed)
PY
ROOT="$(sk_new_root page-binding-control)"
sk_bind "$ROOT"
PAGE_RC=0
env -i PATH="$PATH" HOME="$SK_TMP/home" LANG=C PYTHONDONTWRITEBYTECODE=1 \
  GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" AGENT_RUNTIME_CACHE="$AGENT_RUNTIME_CACHE" \
  SLACK_ORCH_DIR="$SK_ROOT/skills/orch" SLACK_BOT_TOKEN="$SK_TOKEN" \
  SLACK_OWNERS="$OWNERS" SLACK_API_URL="$SK_URL" SLACK_JARVIS_SESSION_FILE=tmp/page-presence \
  python3 "$SK_ROOT/skills/slack/tests/lib/owner_unread_probe.py" "${SK_BIN%/*}/lib" "$ROOT" linked-home \
  "$PAGE_PRODUCER" >"$SK_TMP/page-binding-control.log" 2>&1 || PAGE_RC=$?
sk_assert_red "$PAGE_RC" 0 'control: a worktree-valued page binding fails accepted delivery'
assert_has "$(cat "$SK_TMP/page-binding-control.log")" "AssertionError: ('page-count', 'linked-home', 0, 1)" \
  'control fails specifically because the linked-home page did not land'
sk_bin_reset

sk_mutant unread-action relay.py '            self.post_owner_unread\(events\)' '            pass # self.post_owner_unread(events)'
ROOT="$(sk_new_root page-control)"
sk_bind "$ROOT"
PAGE_RC=0
env -i PATH="$PATH" HOME="$SK_TMP/home" LANG=C PYTHONDONTWRITEBYTECODE=1 \
  GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" AGENT_RUNTIME_CACHE="$AGENT_RUNTIME_CACHE" \
  SLACK_ORCH_DIR="$SK_ROOT/skills/orch" SLACK_BOT_TOKEN="$SK_TOKEN" \
  SLACK_OWNERS="$OWNERS" SLACK_API_URL="$SK_URL" \
  python3 "$SK_ROOT/skills/slack/tests/lib/owner_unread_probe.py" "${SK_BIN%/*}/lib" "$ROOT" accepted \
  "$SK_ROOT/skills/jarvis/scripts/lib/watch.py" >"$SK_TMP/page-control.log" 2>&1 || PAGE_RC=$?
sk_assert_red "$PAGE_RC" 0 'control: removing the page action fails the accepted-delivery assertion'
assert_has "$(cat "$SK_TMP/page-control.log")" "AssertionError: ('page-count', 'accepted', 0, 1)" \
  'control fails specifically because the eligible page did not land'

sk_bin_reset

sk_mutant unread-reference relay.py 'chain\(retained, references\)' 'retained'
ROOT="$(sk_new_root page-reference-control)"
sk_bind "$ROOT"
PAGE_RC=0
env -i PATH="$PATH" HOME="$SK_TMP/home" LANG=C PYTHONDONTWRITEBYTECODE=1 \
  GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" AGENT_RUNTIME_CACHE="$AGENT_RUNTIME_CACHE" \
  SLACK_ORCH_DIR="$SK_ROOT/skills/orch" SLACK_BOT_TOKEN="$SK_TOKEN" \
  SLACK_OWNERS="$OWNERS" SLACK_API_URL="$SK_URL" \
  python3 "$SK_ROOT/skills/slack/tests/lib/owner_unread_probe.py" "${SK_BIN%/*}/lib" "$ROOT" compacted-read \
  "$SK_ROOT/skills/jarvis/scripts/lib/watch.py" >"$SK_TMP/page-reference-control.log" 2>&1 || PAGE_RC=$?
sk_assert_red "$PAGE_RC" 0 'control: losing the retained reference pages a compacted read original'
assert_has "$(cat "$SK_TMP/page-reference-control.log")" "AssertionError: ('page-count', 'compacted-read', 1, 0)" \
  'control fails specifically because the compacted read original was paged'
sk_bin_reset

echo "=== slack owner notices ==="
ROOT="$(sk_new_root notices)"
sk_bind "$ROOT"
CH="$(sk_channel "$ROOT")"
sk_poll "$ROOT"

TOP="$(sk_inject "$CH" U001 'Slack request.')"
sk_poll "$ROOT"
SLACK_TOP="$(jq -r --arg d "$CH:$TOP" 'select(.delivery_id == $d) | .id' "$(sk_box "$ROOT")/to-lane.jsonl")"
REPLY="$(sk_inject "$CH" U001 'Slack follow-up.' "$TOP")"
sk_poll "$ROOT"
SLACK_REPLY="$(jq -r --arg d "$CH:$REPLY" 'select(.delivery_id == $d) | .id' "$(sk_box "$ROOT")/to-lane.jsonl")"

sk_lm "$ROOT" send --item overseer --directive --delivery-id cc364a44 --file "$(sk_text voice 'Voice request.')" >/dev/null
sk_lm "$ROOT" send --item overseer --directive --file "$(sk_text terminal 'Terminal request.')" >/dev/null
# An operation id with a colon still lacks Slack's channel form.
sk_lm "$ROOT" send --item overseer --directive --delivery-id "cc364a44:$TOP" --file "$(sk_text colon 'Operation request.')" >/dev/null
VOICE="$(jq -r 'select(.text == "Voice request.") | .id' "$(sk_box "$ROOT")/to-lane.jsonl")"
TERMINAL="$(jq -r 'select(.text == "Terminal request.") | .id' "$(sk_box "$ROOT")/to-lane.jsonl")"
COLON="$(jq -r 'select(.text == "Operation request.") | .id' "$(sk_box "$ROOT")/to-lane.jsonl")"

# forward_line KEY [METHOD] [WORDS] [REQUEST_AT] — a satellite's provenance line
forward_line() {
  printf 'forwarded-request: satellite=px13 request-ref=vgs-audit:aud-1 request-at=%s confirmation-ref=vgs-audit:aud-2 confirmed-at=2026-11-02T14:03:21Z key=%s confirmation-method=%s confirmation-text=%s' \
    "${4:-2026-11-02T14:03:07.120Z}" "$1" "${2:-words}" "${3:-\"Yes.\"}"
}
# forward_directive NAME KEY TEXT — an owner directive keyed KEY; prints its id
forward_directive() {
  sk_lm "$ROOT" send --item overseer --directive --delivery-id "$2" --file "$(sk_text "$1" "$3")" >/dev/null || exit 1
  jq -r --arg d "$2" 'select(.delivery_id == $d) | .id' "$(sk_box "$ROOT")/to-lane.jsonl"
}
forward_key() { printf 'forward-%064x' "$1"; } # N — a distinct well-formed key
FWD_BARE="$(forward_directive forward-bare "$(forward_key 1)" 'Bare forward request.')"
FWD_KEY="$(forward_directive forward-key "$(forward_key 2)" "Mismatched forward request.

$(forward_line "$(forward_key 12)")")"
FWD_REV3="$(forward_directive forward-rev3 "$(forward_key 3)" "Revision 3 forward request.

forwarded-request: satellite=px13 request=e1 request-at=2026-11-02T14:03:07Z confirmation=e2 confirmation-key=c1 caller=owner key=$(forward_key 3) confirmation-text=\"forward\"")"
FWD_QUOTE="$(forward_directive forward-quote "$(forward_key 4)" "Unquoted forward request.

$(forward_line "$(forward_key 4)" words '"yes')")"
FWD_NULL="$(forward_directive forward-null "$(forward_key 8)" "Wordless forward request.

$(forward_line "$(forward_key 8)" words null)")"

# Thread pointers also identify Slack when the event lacks its delivery id.
POINTER_TS="$(sk_inject "$CH" U001 'Thread pointer request.' "$TOP")"
sk_poll "$ROOT"
POINTER="$(jq -r --arg d "$CH:$POINTER_TS" 'select(.delivery_id == $d) | .id' "$(sk_box "$ROOT")/to-lane.jsonl")"
sk_event_filter "$ROOT" "if .id == \"$POINTER\" then del(.delivery_id) else . end"

sk_lm "$ROOT" ask --item overseer --to owner --options yes,no --recommend no --effect none --file "$(sk_text ask 'Proceed?')" >/dev/null
ASK="$(jq -r 'select(.kind == "ask") | .id' "$(sk_box "$ROOT")/to-overseer.jsonl")"
sk_poll "$ROOT"
ASK_TS="$(sk_state ".messages.${CH}[] | select(.text | contains(\"Proceed?\")) | .ts")"

while IFS='|' read -r name ref expected; do
  args=()
  [ -z "$ref" ] || args=(--ref "$ref")
  sk_lm "$ROOT" notice --item overseer --to owner ${args[@]+"${args[@]}"} --file "$(sk_text "$name" "$name reply.")" >/dev/null
  sk_poll "$ROOT"
  assert_eq "$RC|$(sk_state "[.messages.${CH}[] | select(.user == \"UBOT\" and .text == \"$name reply.\") | .thread_ts] | @json")" \
    "0|$expected" "$name reply stays in its medium and thread"
done <<EOF
voice|$VOICE|[]
terminal|$TERMINAL|[]
operation-colon|$COLON|[]
slack-top|$SLACK_TOP|["$TOP"]
slack-thread|$SLACK_REPLY|["$TOP"]
thread-pointer|$POINTER|["$TOP"]
progress||[null]
ask-ruling|$ASK|["$ASK_TS"]
forward-bare|$FWD_BARE|[]
forward-key|$FWD_KEY|[]
forward-rev3|$FWD_REV3|[]
forward-quote|$FWD_QUOTE|[]
forward-null|$FWD_NULL|[]
EOF

sk_lm "$ROOT" notice --item overseer --to owner --ref "$SLACK_REPLY" --top-level --file "$(sk_text top-level 'A top-level answer.')" >/dev/null
TOP_LEVEL_ID="$(jq -r 'select(.text == "A top-level answer.") | .id' "$(sk_box "$ROOT")/to-overseer.jsonl")"
sk_poll "$ROOT"
assert_eq "$RC|$(sk_state "[.messages.${CH}[] | select(.user == \"UBOT\" and .text == \"A top-level answer.\") | .thread_ts] | @json")" \
  '0|[null]' 'a top-level answer to a Slack reply posts outside its thread'
TOP_LEVEL_TS="$(sk_state ".messages.${CH}[] | select(.text == \"A top-level answer.\") | .ts")"
assert_eq "$(jq -r --arg id "$TOP_LEVEL_ID" 'select(.t == "out" and .id == $id and .kind == "notice" and .state == "resolved") | .thread' "$(sk_journal "$ROOT")")" \
  "$TOP_LEVEL_TS" 'the relay journals the new post under the notice id'

sk_lm "$ROOT" notice --item overseer --to owner --file "$(sk_text stopped 'Session stopped.')" >/dev/null
STOPPED="$(jq -r 'select(.text == "Session stopped.") | .id' "$(sk_box "$ROOT")/to-overseer.jsonl")"
sk_lm "$ROOT" notice --item overseer --to owner --ref "$STOPPED" --file "$(sk_text resumed 'Session resumed.')" >/dev/null
sk_poll "$ROOT"
STOPPED_TS="$(sk_state ".messages.${CH}[] | select(.text == \"Session stopped.\") | .ts")"
assert_eq "$RC|$(sk_state "[.messages.${CH}[] | select(.text == \"Session resumed.\") | .thread_ts] | @json")" \
  "0|[\"$STOPPED_TS\"]" "an owner notice follows its predecessor in the same thread"

BROKEN_ROOT="$(sk_new_root notice-upload-refused)"
sk_bind "$BROKEN_ROOT"
BROKEN_CH="$(sk_channel "$BROKEN_ROOT")"
sk_poll "$BROKEN_ROOT"
mkdir -p "$BROKEN_ROOT/tmp/progress-reports"
REPORT="$BROKEN_ROOT/tmp/progress-reports/report.md"
printf 'Report data.\n' > "$REPORT"
PARENT="$(sk_lm "$BROKEN_ROOT" notice --item overseer --to owner --attach "$REPORT" --file "$(sk_text upload-comment 'Report attachment.')")"
PARENT="$(field "$PARENT" id)"
CHILD="$(sk_lm "$BROKEN_ROOT" notice --item overseer --to owner --ref "$PARENT" --top-level --file "$(sk_text independent 'Report outcome.')")"
CHILD="$(field "$CHILD" id)"
sk_lm "$BROKEN_ROOT" notice --item overseer --to owner --ref "$PARENT" --file "$(sk_text dependent 'Report follow-up.')" >/dev/null
sk_ctl /_test/fault '{"method":"files.getUploadURLExternal","error":"missing_scope","times":1}' >/dev/null
sk_poll "$BROKEN_ROOT"
assert_eq "$RC|$(jq -r --arg id "$PARENT" 'select(.t == "out" and .id == $id and .state == "retry") | .reason' "$(sk_journal "$BROKEN_ROOT")")" \
  '1|slack-api-failed' 'Slack refuses the referenced upload and the relay keeps it in retry'
assert_eq "$(sk_state "[(.messages.${BROKEN_CH} // [])[] | select(.user == \"UBOT\") | [.text, .thread_ts]] | @json")" \
  '[["Report outcome.",null]]' 'a top-level follow-up posts even while the threaded follow-up waits for the upload'
BROKEN_TS="$(sk_state "(.messages.${BROKEN_CH} // [])[] | select(.text == \"Report outcome.\") | .ts")"
assert_eq "$(jq -cs --arg id "$CHILD" 'map(select(.t == "out" and .id == $id and .kind == "notice" and .state == "resolved") | .thread)' "$(sk_journal "$BROKEN_ROOT")")" \
  "[\"$BROKEN_TS\"]" 'the independent follow-up records its own journal entry'

for timing in held late live read top-level; do
  HELD_ROOT="$(sk_new_root "notice-$timing")"
  sk_bind "$HELD_ROOT"
  HELD_CH="$(sk_channel "$HELD_ROOT")"
  TOUCH="$HELD_ROOT/tmp/jarvis-session-live"
  sk_poll "$HELD_ROOT"
  touch "$TOUCH"
  HOLD="SLACK_JARVIS_SESSION_FILE=$TOUCH"
  sk_poll "$HELD_ROOT" "$HOLD"
  sk_lm "$HELD_ROOT" notice --item overseer --to owner --file "$(sk_text "stopped-$timing" "Stop $timing.")" >/dev/null
  PARENT="$(jq -r .id "$(sk_box "$HELD_ROOT")/to-overseer.jsonl")"
  sk_lm "$HELD_ROOT" events --item overseer --box to-overseer --after 0 --mark-read >/dev/null
  if [ "$timing" != late ]; then
    args=()
    [ "$timing" != top-level ] || args=(--top-level)
    sk_lm "$HELD_ROOT" notice --item overseer --to owner --ref "$PARENT" ${args[@]+"${args[@]}"} --file "$(sk_text "outcome-$timing" "Outcome $timing.")" >/dev/null
  fi
  if [ "$timing" = read ]; then
    sk_lm "$HELD_ROOT" events --item overseer --box to-overseer --after 0 --mark-read >/dev/null
  fi
  sk_poll "$HELD_ROOT" "$HOLD"
  assert_eq "$(sk_state "[(.messages.${HELD_CH} // [])[] | select(.user == \"UBOT\")] | length")" "0" "$timing: neither notice bypasses a live hold"
  sk_age_file "$TOUCH" 600
  if [ "$timing" = live ]; then
    sk_recovery "$HELD_ROOT" notice-followup
  else
    sk_poll "$HELD_ROOT" "$HOLD"
  fi
  if [ "$timing" = late ]; then
    sk_lm "$HELD_ROOT" notice --item overseer --to owner --ref "$PARENT" --file "$(sk_text "outcome-$timing" "Outcome $timing.")" >/dev/null
    sk_poll "$HELD_ROOT" "$HOLD"
  fi
  PAIR="$(sk_state "[(.messages.${HELD_CH} // [])[] | select(.user == \"UBOT\")] | map(.thread_ts // .ts) | @json")"
  if [ "$timing" = read ]; then
    assert_eq "$PAIR" "[]" "a read follow-up keeps ordinary read suppression"
  elif [ "$timing" = top-level ]; then
    assert_eq "$(sk_state "[(.messages.${HELD_CH} // [])[] | select(.user == \"UBOT\") | [.text, .thread_ts]] | @json")" \
      '[["Outcome top-level.",null]]' 'a top-level follow-up leaves its read parent suppressed after the hold'
  else
    PARENT_TS="$(sk_state ".messages.${HELD_CH}[] | select(.text == \"Stop $timing.\") | .ts")"
    assert_eq "$PAIR" "[\"$PARENT_TS\",\"$PARENT_TS\"]" "$timing: an unread follow-up posts with its read parent after the hold"
  fi
done

sk_ctl /_test/delete "{\"channel\":\"$CH\",\"ts\":\"$STOPPED_TS\"}" >/dev/null
sk_recovery "$ROOT" poll
sk_lm "$ROOT" notice --item overseer --to owner --ref "$STOPPED" --file "$(sk_text after-delete 'Outcome after deletion.')" >/dev/null
sk_poll "$ROOT"
assert_eq "$RC|$(sk_state "[.messages.${CH}[] | select(.text == \"Outcome after deletion.\") | .thread_ts] | @json")" \
  "0|[null]" "a deleted notice thread allows the existing channel fallback"
assert_has "$ERR" "slack: notice-parent-unavailable=" "the relay reports the unavailable parent"

sk_poll "$ROOT"
assert_eq "$RC" "0" "a restart with suppressed replies succeeds"
assert_eq "$(sk_state "[.messages.${CH}[] | select(.user == \"UBOT\" and (.text == \"voice reply.\" or .text == \"terminal reply.\"))] | length")" "0" "suppressed replies stay absent across relay starts"

# The copied relay keeps the classifier but bypasses its posting decision.
sk_mutant reply-medium relay.py 'route = "notice" if not ref or owner_ask or notice_parent' 'route = "notice" if True or not ref or owner_ask or notice_parent'
sk_lm "$ROOT" notice --item overseer --to owner --ref "$VOICE" --file "$(sk_text control 'Control reply.')" >/dev/null
sk_poll "$ROOT"
assert_eq "$RC" "0" "the mutant reaches notice posting"
if (
  SK_PASS=0 SK_FAIL=0
  assert_eq "$(sk_state "[.messages.${CH}[] | select(.user == \"UBOT\" and .text == \"Control reply.\") | .thread_ts] | @json")" "[]" "voice reply stays in its medium and thread"
  sk_summary
) > "$SK_TMP/control.out"; then
  bad "control: bypassing the medium check must turn the routing assertion red"
else
  assert_has "$(cat "$SK_TMP/control.out")" 'FAIL voice reply stays in its medium and thread' "control: bypassing the medium check turns the routing assertion red"
fi
sk_bin_reset

# Without the key comparison, a directive whose line names another key posts.
sk_mutant forward-key relay.py ' or line\["key"\] != delivery_id' ''
CONTROL="$(sk_lm "$ROOT" notice --item overseer --to owner --ref "$FWD_KEY" --file "$(sk_text forward-control 'Control forward.')")"
sk_poll "$ROOT"
sk_assert_red "$RC|$(jq -r --arg id "$(field "$CONTROL" id)" 'select(.t == "out" and .id == $id and .state == "resolved") | .thread' "$(sk_journal "$ROOT")")" \
  '0|' "control: dropping the key comparison posts a mismatched forward"
sk_bin_reset

# --- quiet forwarded notices ---
ROOT="$(sk_new_root forwarded)"
sk_bind "$ROOT"
CH="$(sk_channel "$ROOT")"
sk_poll "$ROOT"
REQUEST_AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
KEY_Q="$(forward_key 5)"
FWD_QUIET="$(forward_directive forward-quiet "$KEY_Q" "Check the test plan.

$(forward_line "$KEY_Q" physical null "$REQUEST_AT")")"
QUIET_PROGRESS="$(sk_lm "$ROOT" notice --item overseer --to owner --ref "$FWD_QUIET" --progress --file "$(sk_text forward-working 'Checking the test plan.')")"
QUIET_SECOND="$(sk_lm "$ROOT" notice --item overseer --to owner --ref "$(field "$QUIET_PROGRESS" id)" --progress --file "$(sk_text forward-checking 'Checking the last detail.')")"
sk_lm "$ROOT" notice --item overseer --to owner --ref "$(field "$QUIET_SECOND" id)" --file "$(sk_text forward-chain-done 'The last detail is ready.')" >/dev/null
QUIET_FINAL="$(sk_lm "$ROOT" notice --item overseer --to owner --ref "$FWD_QUIET" --file "$(sk_text forward-done 'The test plan is ready.')")"
for poll in first restart; do
  sk_poll "$ROOT"
  assert_eq "$RC|$(sk_state "[(.messages.${CH} // [])[] | select(.user == \"UBOT\")] | length")" \
    '0|0' "recent direct and chained forward answers post nothing on $poll"
done
MAIL="$(sk_lm "$ROOT" events --item overseer)"
assert_eq "$(jq -cs --arg request "$FWD_QUIET" --arg progress "$(field "$QUIET_PROGRESS" id)" --arg final "$(field "$QUIET_FINAL" id)" '
  [any(.[]; .id == $request and .kind == "directive"),
   any(.[]; .id == $progress and .kind == "notice" and .ref == $request and .progress == true),
   any(.[]; .id == $final and .kind == "notice" and .ref == $request and .progress != true)]' <<<"$MAIL")" \
  '[true,true,true]' 'lane-mail events keeps the quiet request and both notices'

# --- forwarded notices that reach Slack ---
KEY_L="$(forward_key 6)"
FWD_LATE="$(forward_directive forward-late "$KEY_L" 'forwarded-confirmation: caller=unproved
request-text: "Book the dentist for \"Tuesday\".\rThen tell me."

'"$(forward_line "$KEY_L" physical null)")"
sk_lm "$ROOT" notice --item overseer --to owner --ref "$FWD_LATE" --progress --file "$(sk_text forward-late-progress 'Still booking the dentist.')" >/dev/null
sk_poll "$ROOT"
assert_eq "$RC|$(sk_state "[(.messages.${CH} // [])[] | select(.user == \"UBOT\")] | length")" \
  '0|0' "a late progress notice posts nothing"
LATE="$(sk_lm "$ROOT" notice --item overseer --to owner --ref "$FWD_LATE" --file "$(sk_text forward-late-answer 'The dentist booked Tuesday.')")"
LATE_ID="$(field "$LATE" id)"
sk_ctl /_test/fault '{"method": "chat.postMessage", "error": "not_in_channel", "times": 1}' >/dev/null
sk_poll "$ROOT"
assert_eq "$RC|$(sk_state "[(.messages.${CH} // [])[] | select(.user == \"UBOT\")] | length")" \
  '1|0' "a refused late answer lands no message"
assert_eq "$(jq -r --arg id "$LATE_ID" 'select(.t == "out" and .id == $id and .state == "retry") | .reason' "$(sk_journal "$ROOT")")" \
  'slack-api-failed' 'the late notice id owns its retry'

for poll in retry restart; do
  sk_poll "$ROOT"
  POST="$(sk_state "[.messages.${CH}[] | select(.user == \"UBOT\")]")"
  assert_eq "$RC|$(jq -c 'map([.thread_ts, (.text | contains("> Book the dentist for \"Tuesday\".\n> Then tell me.")),
                                              (.text | contains("The dentist booked Tuesday."))])' <<<"$POST")" \
    '0|[[null,true,true]]' "the late answer posts once with its quoted request on $poll"
done
assert_eq "$(jq -r --arg id "$LATE_ID" 'select(.t == "out" and .id == $id and .state == "resolved") |
  [.thread, (.parent.excerpt | contains("Book the dentist"))] | @json' "$(sk_journal "$ROOT")")" \
  "[$(jq -c '.[0].ts' <<<"$POST"),true]" 'the late notice id owns the Slack post and its quoted request context'

screen_only_fixture() (
  ROOT="$(sk_new_root "$1")"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  sk_poll "$ROOT"
  local_key="$(forward_key 42)"
  request="$(forward_directive "$1-request" "$local_key" "Look up the synthetic answer.

$(forward_line "$local_key" physical null "$2")")"
  THREAD=""
  if [ "${4:-}" = thread ]; then
    THREAD="$(sk_inject "$CH" UBOT 'Existing screen request thread.')"
    jq -cn --arg id "$request" --arg channel "$CH" --arg thread "$THREAD" --arg at "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
      '{t:"out", kind:"notice", state:"resolved", $id, $channel, $thread, $at}' >>"$(sk_journal "$ROOT")"
  fi
  receipt="$(sk_lm "$ROOT" notice --item overseer --to owner --ref "$request" --screen-only \
    --file "$(sk_text "$1-answer" 'Synthetic screen-only answer body.')")"
  if [ -n "${3:-}" ]; then
    sk_ctl /_test/fault "{\"method\":\"chat.postMessage\",\"accepted\":true,\"error\":\"$3\"}" >/dev/null
  fi
  for poll in first restart; do
    sk_poll "$ROOT"
    [ "$RC" -eq 0 ] || exit "$RC"
    post="$(sk_state "[(.messages.${CH} // [])[] | select(.user == \"UBOT\" and .ts != \"$THREAD\") | .text]")"
    jq -c 'map([(contains("px13") and contains("screen")), contains("Synthetic screen-only answer body.")])' <<<"$post"
  done
  jq -s 'any(.[]; tostring | contains("Synthetic screen-only answer body."))' "$(sk_journal "$ROOT")"
  if [ -n "${3:-}" ]; then
    jq -sr --arg id "$(field "$receipt" id)" '[.[] | select(.id == $id and .t == "out") | .state] | join("|")' "$(sk_journal "$ROOT")"
  fi
)

assert_eq "$(screen_only_fixture screen-quiet "$(date -u +%Y-%m-%dT%H:%M:%SZ)")" $'[]\n[]\nfalse' \
  'a recent screen-only answer stays quiet after restart'
assert_eq "$(screen_only_fixture screen-late '2000-01-01T00:00:00Z')" $'[[true,false]]\n[[true,false]]\nfalse' \
  'a late screen-only answer posts the computer and screen once and keeps its body out of Slack and the journal'
assert_eq "$(screen_only_fixture screen-accepted-root '2000-01-01T00:00:00Z' fatal_error)" \
  $'[[true,false]]\n[[true,false]]\nfalse\ninflight|unknown|resolved' \
  'an accepted root reminder with an uncertain response is recovered once'
assert_eq "$(screen_only_fixture screen-accepted-thread '2000-01-01T00:00:00Z' internal_error thread)" \
  $'[[true,false]]\n[[true,false]]\nfalse\ninflight|unknown|resolved' \
  'an accepted threaded reminder with an uncertain response is recovered once'
sk_mutant screen-only-notice relay.py 'elif route in \("notice", "reply"\) and envelope\.get\("screen_only"\) is True:' 'elif False:'
sk_assert_red "$(screen_only_fixture screen-control '2000-01-01T00:00:00Z')" $'[[true,false]]\n[[true,false]]\nfalse' \
  'control: removing screen-only replacement discloses the answer body'
sk_bin_reset

FORWARD_ASK="$(sk_lm "$ROOT" ask --item overseer --to owner --ref "$FWD_QUIET" --options yes,no --recommend no --effect none --file "$(sk_text forwarded-ask 'Choose a test plan?')")"
sk_poll "$ROOT"
ASK_POST="$(sk_state "[.messages.${CH}[] | select(.text | contains(\"Choose a test plan?\"))]")"
ASK_THREADS="$(jq -rs --arg id "$(field "$FORWARD_ASK" id)" '
  map(select(.t == "out" and .id == $id and .kind == "ask" and .state == "open") | .thread) | unique[]' "$(sk_journal "$ROOT")")"
assert_eq "$RC|$(jq -c 'map(.thread_ts)' <<<"$ASK_POST")|$ASK_THREADS" \
  "0|[null]|$(jq -r '.[0].ts' <<<"$ASK_POST")" 'a referenced owner ask posts as a channel question'

sk_lm "$ROOT" notice --item overseer --to owner --ref "$FWD_QUIET" --top-level --file "$(sk_text forward-top-level 'Forwarded top-level answer.')" >/dev/null
sk_poll "$ROOT"
assert_eq "$RC|$(sk_state "[.messages.${CH}[] | select(.text == \"Forwarded top-level answer.\") | .thread_ts] | @json")" \
  '0|[null]' 'a top-level notice to a recent forward posts directly in the channel'

KEY_A="$(forward_key 7)"
FWD_FILE="$(forward_directive forward-file "$KEY_A" "Send the report.

$(forward_line "$KEY_A" voice null "$(date -u +%Y-%m-%dT%H:%M:%SZ)")")"
REPORT="$ROOT/tmp/progress-reports/final.md"
mkdir -p "$(dirname "$REPORT")"
printf 'Report from main.\n' >"$REPORT"
sk_lm "$ROOT" notice --item overseer --to owner --ref "$FWD_FILE" --attach "$REPORT" --file "$(sk_text forward-file-answer 'Here is the report.')" >/dev/null
sk_poll "$ROOT"
assert_eq "$RC|$(sk_state "[.messages.${CH}[] |
    [(.text | contains(\"> Send the report.\")), (.text | contains(\"Here is the report.\"))] as \$text |
    select(any(\$text[]; .)) | [.thread_ts, \$text, [.files[]?.title]]] | @json")" \
  '0|[[null,[true,true],["final.md"]]]' 'a recent answer shares the request, answer and file in one post'
assert_eq "$(sk_state '.uploads[] | select(. == "Report from main.\n")')" 'Report from main.' 'Slack receives the attached report bytes'

# An older relay posted and journaled a root under the request id itself.
LEGACY_TS="$(sk_inject "$CH" UBOT 'Existing forward root.')"
jq -cn --arg id "$FWD_QUIET" --arg channel "$CH" --arg thread "$LEGACY_TS" --arg at "$REQUEST_AT" \
  '{t:"out", kind:"notice", state:"resolved", $id, $channel, $thread, $at}' >>"$(sk_journal "$ROOT")"
LEGACY_PROGRESS="$(sk_lm "$ROOT" notice --item overseer --to owner --ref "$FWD_QUIET" --progress --file "$(sk_text forward-existing 'Use the existing thread.')")"
sk_lm "$ROOT" notice --item overseer --to owner --ref "$(field "$LEGACY_PROGRESS" id)" --progress --file "$(sk_text forward-existing-child 'Continue in the existing thread.')" >/dev/null
sk_poll "$ROOT"
assert_eq "$RC|$(sk_state "[.messages.${CH}[] | select(.text == \"Use the existing thread.\" or .text == \"Continue in the existing thread.\") | .thread_ts] | @json")" \
  "0|[\"$LEGACY_TS\",\"$LEGACY_TS\"]" 'direct and chained progress use the forward thread already in the journal'

# --- an attachment following a quiet forwarded notice ---
ROOT="$(sk_new_root forward-progress-file)"
sk_bind "$ROOT"
CH="$(sk_channel "$ROOT")"
sk_poll "$ROOT"
TOUCH="$ROOT/tmp/jarvis-session-live"
touch "$TOUCH"
HOLD="SLACK_JARVIS_SESSION_FILE=$TOUCH"
KEY_P="$(forward_key 10)"
FWD_PARENT="$(forward_directive forward-progress-file "$KEY_P" "Prepare a file for this request.

$(forward_line "$KEY_P" physical null "$(date -u +%Y-%m-%dT%H:%M:%SZ)")")"
PROGRESS="$(sk_lm "$ROOT" notice --item overseer --to owner --ref "$FWD_PARENT" --progress --file "$(sk_text forward-file-progress 'Preparing the file.')")"
PROGRESS="$(sk_lm "$ROOT" notice --item overseer --to owner --ref "$(field "$PROGRESS" id)" --progress --file "$(sk_text forward-file-checking 'Checking the file.')")"
sk_poll "$ROOT" "$HOLD"
assert_eq "$RC|$(sk_state "[(.messages.${CH} // [])[] | select(.user == \"UBOT\")] | length")" \
  '0|0' 'the forwarded progress stays quiet before the file is ready'
REPORT="$ROOT/tmp/progress-reports/follow-up.md"
mkdir -p "$(dirname "$REPORT")"
printf 'Follow-up report bytes.\n' >"$REPORT"
FINAL="$(sk_lm "$ROOT" notice --item overseer --to owner --ref "$(field "$PROGRESS" id)" --attach "$REPORT" --file "$(sk_text forward-file-final 'The file is ready.')")"
for poll in first restart; do
  sk_poll "$ROOT" "$HOLD"
  assert_eq "$RC|$(sk_state "[(.messages.${CH} // [])[] | select(.user == \"UBOT\") |
    [.thread_ts, (.text | contains(\"> Prepare a file for this request.\")), (.text | contains(\"The file is ready.\")), [.files[]?.title]]] | @json")" \
    '0|[[null,true,true,["follow-up.md"]]]' "the quiet predecessor's final notice posts one request, answer and file on $poll"
done
assert_eq "$(jq -cs --arg id "$(field "$FINAL" id)" 'map(select(.t == "out" and .id == $id and .state == "file")) | length' "$(sk_journal "$ROOT")")" \
  '1' 'only the final notice owns the file delivery'

KEY_NESTED="$(forward_key 11)"
FWD_NESTED="$(forward_directive forward-progress-late "$KEY_NESTED" "Find the older record.

$(forward_line "$KEY_NESTED")")"
NESTED_PROGRESS="$(sk_lm "$ROOT" notice --item overseer --to owner --ref "$FWD_NESTED" --progress --file "$(sk_text forward-late-progress-parent 'Checking the older record.')")"
NESTED_PROGRESS="$(sk_lm "$ROOT" notice --item overseer --to owner --ref "$(field "$NESTED_PROGRESS" id)" --progress --file "$(sk_text forward-late-progress-child 'Checking the last record.')")"
sk_lm "$ROOT" notice --item overseer --to owner --ref "$(field "$NESTED_PROGRESS" id)" --file "$(sk_text forward-late-final-child 'The older record is ready.')" >/dev/null
for poll in first restart; do
  sk_poll "$ROOT" "$HOLD"
  assert_eq "$RC|$(sk_state "[(.messages.${CH} // [])[] | select(.user == \"UBOT\" and .files == null) |
    [.thread_ts, (.text | contains(\"> Find the older record.\")), (.text | contains(\"The older record is ready.\"))]] | @json")" \
    '0|[[null,true,true]]' "the late final notice alone posts with its forwarded request on $poll"
done

# --- the predecessor thread opens during the same replay ---
for outcome in accepted refused; do
  ROOT="$(sk_new_root "forward-top-level-progress-$outcome")"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  sk_poll "$ROOT"
  KEY_TOP="$(forward_key 12)"
  FWD_TOP="$(forward_directive forward-top-level-progress "$KEY_TOP" "Find the schedule.

$(forward_line "$KEY_TOP" physical null "$(date -u +%Y-%m-%dT%H:%M:%SZ)")")"
  TOP_PROGRESS="$(sk_lm "$ROOT" notice --item overseer --to owner --ref "$FWD_TOP" --progress --top-level --file "$(sk_text forward-schedule-progress 'Looking for the schedule.')")"
  sk_lm "$ROOT" notice --item overseer --to owner --ref "$(field "$TOP_PROGRESS" id)" --file "$(sk_text forward-schedule-final 'The schedule is ready.')" >/dev/null
  if [ "$outcome" = refused ]; then
    sk_ctl /_test/fault '{"method":"chat.postMessage","error":"not_in_channel","times":1}' >/dev/null
  fi
  sk_poll "$ROOT"
  POSTS="$(sk_state "[(.messages.${CH} // [])[] | select(.user == \"UBOT\")]")"
  if [ "$outcome" = accepted ]; then
    EXPECTED="0|[[$(jq -c '.[0].ts' <<<"$POSTS"),false]]"
  else
    EXPECTED='1|[[null,true]]'
  fi
  assert_eq "$RC|$(jq -c '[.[] | select(.text | contains("The schedule is ready.")) |
    [.thread_ts, (.text | contains("> Find the schedule."))]]' <<<"$POSTS")" \
    "$EXPECTED" "the same-poll final uses the $outcome progress delivery"
  sk_poll "$ROOT"
  assert_eq "$RC|$(sk_state "[(.messages.${CH} // [])[] | select(.text | contains(\"The schedule is ready.\"))] | length")" \
    '0|1' "a new relay leaves one final after a $outcome progress delivery"
done

# --- the quote yields room to a long answer ---
LONG_REQUEST="$(python3 -c 'print("Read the long answer. " + "Extra request context. " * 45)')"
while IFS='|' read -r size continued; do
  ROOT="$(sk_new_root "forward-long-$size")"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  sk_poll "$ROOT"
  KEY_LONG="$(forward_key "$size")"
  FWD_LONG="$(forward_directive "forward-long-$size" "$KEY_LONG" "$LONG_REQUEST

$(forward_line "$KEY_LONG")")"
  LONG_ANSWER="$(python3 -c 'import sys; size = int(sys.argv[1]); print("The answer begins. " + ("answer " * (size // 7 + 1))[:size] + " The answer ends.")' "$size")"
  sk_lm "$ROOT" notice --item overseer --to owner --ref "$FWD_LONG" --file "$(sk_text "forward-long-answer-$size" "$LONG_ANSWER")" >/dev/null
  for poll in first restart; do
    sk_poll "$ROOT"
    POSTS="$(sk_state "[(.messages.${CH} // [])[] | select(.user == \"UBOT\")]")"
    assert_eq "$RC|$(jq -c --arg answer "$LONG_ANSWER" --argjson continued "$continued" '
      .[0].ts as $root |
      [(map(select(.thread_ts == null)) | length),
       all(.[] | select(.thread_ts != null); .thread_ts == $root),
       (map(.text | sub("^Part [0-9]+/[0-9]+\\n\\n"; "")) | join("") | contains($answer)),
       (length > 1), ($continued or (.[0].text | contains("> Read the long answer.")))]' <<<"$POSTS")" \
      "0|[1,true,true,$continued,true]" "the answer with a $size-character payload has one channel root on $poll"
  done
done <<'ROWS'
11700|false
12200|true
ROWS

sk_summary
