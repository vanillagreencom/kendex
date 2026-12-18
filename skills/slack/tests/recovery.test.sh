#!/usr/bin/env bash
# The relay's post and catch-up recovery through a fake Slack and real lane-mail.
# Controls mutate disposable runtimes and run the same behavioral assertions.
# Inputs: skills/jarvis/scripts/**
set -uo pipefail
. "$(dirname "$0")/lib/harness.sh"

sk_fake_start --page 2
echo '=== slack recovery ==='

# Slack can accept a post, then cut either a fixed-length or chunked response.
# The in-flight journal also prevents repetition when the API catch is removed;
# that control must still fail the successful-poll and unknown-outcome assertion.
for cut in length chunked control; do
  ROOT="$(sk_new_root "cut-$cut")"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  sk_poll "$ROOT"
  sk_lm "$ROOT" notice --item overseer --to owner --file "$(sk_text "$cut" "Cut $cut.")" >/dev/null
  ID="$(jq -r .id "$(sk_box "$ROOT")/to-overseer.jsonl")"
  if [ "$cut" = control ]; then
    sk_mutant response-catch api.py 'except \(OSError, http.client.HTTPException\) as err:' 'except OSError as err:'
  fi
  HOW="$cut"
  [ "$cut" != control ] || HOW=length
  sk_ctl /_test/fault "{\"method\":\"chat.postMessage\",\"cut\":\"$HOW\"}" >/dev/null
  sk_recovery "$ROOT" poll
  STATES="$(jq -sr --arg id "$ID" '[.[] | select(.t == "out" and .id == $id) | .state] | join(",")' "$(sk_journal "$ROOT")")"
  GOT="$(printf '%s\n' "$OUT" | tail -n 1 | jq -r .error)|$STATES"
  if [ "$cut" = control ]; then
    sk_assert_red "$GOT" '|inflight,unknown' 'control: the API catch is required to settle a truncated response'
  else
    assert_eq "$GOT" '|inflight,unknown' "$cut: a truncated response settles unknown without failing the poll"
    assert_has "$ERR1" 'slack: slack-response-lost=chat.postMessage' "$cut: the response-phase HTTPException has the lost-response key"
  fi
  sk_bin_reset
  sk_poll "$ROOT"
  assert_eq "$(asks "$CH" "Cut $cut.")|$(jq -c .unknown "$ROOT/tmp/slack/status.json")" "1|[\"$ID\"]" "$cut: restart reports unknown and does not post again"
done

# The post reaches Slack before the relay can record its thread. The next
# poll reads the bot's metadata and binds a reply to the original question.
ROOT="$(sk_new_root lost-ask)"
sk_bind "$ROOT"
CH="$(sk_channel "$ROOT")"
sk_poll "$ROOT"
ASK="$(sk_lm "$ROOT" ask --item overseer --to owner --file "$(sk_text lost-ask 'Continue the original work?')" \
  --options yes,no --reserved)"
ASK="${ASK#id=}"
sk_recovery "$ROOT" kill
assert_eq "$RC" 9 "the relay stops after Slack posts the ask"
STATE="$(sk_lm "$ROOT" pending --item overseer --to owner | jq -r '.presentation.thread // "unconfirmed"')"
assert_eq "$STATE" unconfirmed "a lost response leaves the original ask without a thread"
TS="$(sk_state ".messages.${CH}[] | select(.metadata.event_payload.id == \"$ASK\") | .ts")"
APP_REPLY="$(sk_inject "$CH" U001 'Program reply' "$TS" '"app_id":"A001"')"
REPLY="$(sk_inject "$CH" U001 'Only the first part.' "$TS")"
sk_poll "$ROOT"
ROWS="$(sk_lm "$ROOT" events --item overseer --box to-lane | jq -cRs --arg ask "$ASK" '
  [split("\n")[] | fromjson? | select(.kind == "answer" and .re == $ask) | [.sender, .delivery_id, .text]]')"
assert_eq "$ROWS" "[[\"owner\",\"$CH:$APP_REPLY\",\"[Via A001]\\nProgram reply\"],[\"owner\",\"$CH:$REPLY\",\"Only the first part.\"]]" \
  "app and direct owner replies under a recovered thread reach the original ask in order"
assert_eq "$(asks "$CH" 'Continue the original work?')" 1 "the relay never repeats the unknown post"
assert_eq "$(sk_lm "$ROOT" pending --item overseer --to owner | jq -r '.presentation.thread != null')" true \
  "a Slack readback confirms the thread on the ask"

# The mailbox receipt outlives the journal for both inbound entry paths.
for route in catch-up aged live; do
  ROOT="$(sk_new_root "lost-journal-$route")"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  if [ "$route" = aged ]; then
    STAMPS="$(python3 -c 'import time; now = time.time(); print(*(f"{now - days * 86400:.6f}" for days in (10, 9, 8)))')" || exit 1
    read -r BOUND_TS OLD_TS ASK_TS <<<"$STAMPS" || exit 1
    sk_rebind_at "$ROOT" "$BOUND_TS" || exit 1
  fi
  sk_poll "$ROOT"
  ASK="$(sk_lm "$ROOT" ask --item overseer --to owner --file "$(sk_text "lost-journal-$route" 'Continue the direct ask?')" \
    --options yes,no --reserved)" || exit 1
  ASK="${ASK#id=}"
  if [ "$route" = aged ]; then
    sk_ctl /_test/fault "$(jq -cn --arg ts "$ASK_TS" '{method:"chat.postMessage",accepted:true,message_ts:$ts}')" >/dev/null || exit 1
  fi
  sk_poll "$ROOT"
  TS="$(sk_state ".messages.${CH}[] | select(.metadata.event_payload.id == \"$ASK\") | .ts")"
  if [ "$route" = aged ]; then
    assert_eq "$TS" "$ASK_TS" "the direct ask thread predates the ordinary catch-up horizon"
  fi
  BINDING="$(sk_lm "$ROOT" events --item overseer | jq -c --arg id "$ASK" \
    'select(.id == $id) | [.presentation.presenter, .presentation.thread_ts]')" || exit 1
  assert_eq "$BINDING" "[\"slack:$CH\",\"$TS\"]" "$route: the direct ask has a confirmed mailbox binding"
  if [ "$route" = live ]; then
    sk_lm "$ROOT" resolve --item overseer --id "$ASK" --text "$(sk_text lost-journal-close 'Close the work.')" >/dev/null || exit 1
    sk_poll "$ROOT"
  fi
  if [ "$route" = aged ]; then
    BOX="$(sk_box "$ROOT")/to-overseer.jsonl"
    jq -c --arg id "$ASK" 'if .id == $id then .deadline = .at else . end' "$BOX" >"$SK_TMP/expired.jsonl" || exit 1
    mv -- "$SK_TMP/expired.jsonl" "$BOX" || exit 1
    REPLY_COUNT_QUERY="[.messages.${CH}[] | select(.thread_ts == \"$TS\")] | length"
    sk_poll "$ROOT"
    REPLY_COUNT="$(sk_state "$REPLY_COUNT_QUERY")" || exit 1
    assert_eq "$RC|$REPLY_COUNT" '0|1' "the aged ask has a posted reminder"
    mv -- "$(sk_journal "$ROOT")" "$SK_TMP/lost-journal-overdue.aside" || exit 1
    sk_poll "$ROOT"
    REPLY_COUNT="$(sk_state "$REPLY_COUNT_QUERY")" || exit 1
    REFUSED="$(jq -c .refused "$ROOT/tmp/slack/status.json")" || exit 1
    assert_eq "$RC|$REPLY_COUNT|$REFUSED" \
      '0|1|[]' "restoring an overdue ask before it has an answer keeps its single reminder and healthy status"
  fi
  mv -- "$(sk_journal "$ROOT")" "$SK_TMP/lost-journal-$route.aside" || exit 1
  REPLY="$(sk_inject "$CH" U001 'Only the first change.' "$TS")"
  if [ "$route" = aged ]; then
    OLD_PARENT="$(sk_inject "$CH" U002 'Ordinary old topic.' '' "\"ts\":\"$OLD_TS\"")"
    OLD_REPLY="$(sk_inject "$CH" U002 'Reply to ordinary old topic.' "$OLD_PARENT")"
  fi
  for attempt in first replay; do
    case "$route/$attempt" in
      catch-up/first|aged/first) sk_poll "$ROOT" ;;
      live/first) sk_event "$ROOT" "$CH" "$REPLY" ;;
      */replay)
        mv -- "$(sk_journal "$ROOT")" "$SK_TMP/lost-journal-$route.replay" || exit 1
        sk_event "$ROOT" "$CH" "$REPLY"
        ;;
    esac
    ROWS="$(sk_lm "$ROOT" events --item overseer --box to-lane | jq -cRs --arg delivery "$CH:$REPLY" '
      [split("\n")[] | fromjson? | select(.delivery_id == $delivery) | [.kind, .re, .sender, .text]]')" || exit 1
    assert_eq "$RC|$ROWS" "0|[[\"answer\",\"$ASK\",\"owner\",\"Only the first change.\"]]" \
      "$route/$attempt: delivery leaves one owner answer to the original ask"
  done
  sk_poll "$ROOT"
  POSTS="$(sk_state "[.messages.${CH}[] | select(.metadata.event_payload.id == \"$ASK\")] | length")" || exit 1
  assert_eq "$RC|$POSTS" '0|1' "$route: polling after journal loss never reposts the original ask"
  if [ "$route" = aged ]; then
    assert_eq "$(jq -cs --arg delivery "$CH:$OLD_REPLY" 'map(select(.delivery_id == $delivery))' \
      "$(sk_box "$ROOT")/to-lane.jsonl")" '[]' "catch-up still skips replies under ordinary aged threads"
  fi
done

ROOT="$(sk_new_root jarvis-home)"
sk_bind "$ROOT"
CH="$(sk_channel "$ROOT")"
sk_poll "$ROOT"
BOX="$(sk_box "$ROOT")"
mkdir -p "$BOX"
# A legacy notice with no confirmed post or retention proof.
jq -cn --arg at "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --arg root "$ROOT" '
  {id:"jarvis-held",kind:"notice",from:"overseer",to:"owner",at:$at,text:"Do not post the queued delegation.",
   presentation:{presenter:"jarvis-held",route:{destination:"local",root:$root,ask:"held-ask"},
                 question:{text:"Which part can go ahead?",options:["first","both"],reserved:true}}}' >>"$BOX/to-overseer.jsonl"
sk_poll "$ROOT"
assert_eq "$(asks "$CH" 'Which part can go ahead?')" 0 "a legacy notice without a retention claim starts no Slack post"

PRESENTER="jarvis-$(printf '%064d' 1)"
jq -cn --arg root "$ROOT" '{route:{destination:"local",root:$root,ask:"settled-ask"},
  question:{id:"settled-ask",from:"overseer",text:"A settled question should not post."}}' >"$SK_TMP/presentation"
jq -cn --arg event "$(printf '%064d' 2)" '{event:{id:$event,kind:"resolution",text:"This ask is complete."}}' >"$SK_TMP/resolution"
sk_lm "$ROOT" present --item overseer --id "$PRESENTER" --presenter "$PRESENTER" --file "$SK_TMP/presentation" >/dev/null || exit 1
sk_lm "$ROOT" present --item overseer --id "$PRESENTER" --presenter "$PRESENTER" --file "$SK_TMP/resolution" >/dev/null || exit 1
sk_poll "$ROOT"
assert_eq "$(asks "$CH" 'A settled question should not post.')" 0 "a delegated ask resolved before its first post sends no stale prompt"

printf '%s' '{"recipient":"release@example.test","medium":"email","text":"Release exactly this note."}' >"$SK_TMP/approved-draft"
ASK="$(sk_lm "$ROOT" ask --item overseer --to owner --file "$(sk_text original 'Send this release draft?')" \
  --draft "$SK_TMP/approved-draft")" || exit 1
ASK="${ASK#id=}"
mkdir -p "$SK_TMP/jarvis-bin"
jq -cn --arg root "$ROOT" '[{folder:$root,state:"ok",worktree:null}]' >"$SK_TMP/jarvis-registry"
cat >"$SK_TMP/jarvis-bin/kendex" <<'SH'
#!/bin/sh
[ "$*" = "project list --json" ] || exit 97
cat "$FIXTURE_REGISTRY"
SH
chmod +x "$SK_TMP/jarvis-bin/kendex"
jarvis() {
  (cd "$ROOT" && env -i HOME="$SK_TMP/home" PATH="$SK_TMP/jarvis-bin:$PATH" LANG=C \
    XDG_CONFIG_HOME="$SK_TMP/config" XDG_DATA_HOME="$SK_TMP/data" \
    XDG_STATE_HOME="${JARVIS_FIXTURE_STATE:-$SK_TMP/state}" XDG_CACHE_HOME="$SK_TMP/cache" \
    AGENT_RUNTIME_CACHE="$AGENT_RUNTIME_CACHE" GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" \
    FIXTURE_REGISTRY="$SK_TMP/jarvis-registry" "$BASH" "$SK_ROOT/skills/jarvis/scripts/jarvis-session" owner-asks "$@")
}

OLD_TS="$(python3 -c 'import time; print("%.6f" % (time.time() - 9 * 86400))')"
sk_ctl /_test/fault "$(jq -cn --arg ts "$OLD_TS" \
  '{method:"chat.postMessage",accepted:true,error:"internal_error",message_ts:$ts}')" >/dev/null
sk_recovery "$ROOT" poll
PAGE="$(JARVIS_FIXTURE_STATE="$SK_TMP/preview" jarvis list --home "$ROOT" --view active)" || exit 1
assert_eq "$(jq -cr '[.activeCount,.rows[0].link]' <<<"$PAGE")" '[1,null]' \
  "the home approval link is unconfirmed before the relay reads the post back"
sk_event "$ROOT" "$CH" "$OLD_TS"
sk_poll "$ROOT"
sk_lm "$ROOT" present --item overseer --id "$ASK" --presenter "slack:$CH" \
  --thread-url 'https://untrusted.example.test/same-stamp' --thread-ts "$OLD_TS" >/dev/null || exit 1
PAGE="$(jarvis list --home "$ROOT" --view active)" || exit 1
assert_eq "$(jq -r '.rows[] | select(.what == "Send this release draft?") | .link.url' <<<"$PAGE")" \
  "https://workspace.slack.com/archives/$CH/p${OLD_TS/./}" "the confirmed home relay link wins over a mailbox URL with the same stamp"
ROW="$(jq -r '.rows[] | select(.what == "Send this release draft?") | .id' <<<"$PAGE")"
CONSOLE="$(jq -c '{requestId:"console",expectedRevision:.revision,text:"Read the exact wording back."}' <<<"$PAGE" |
  jarvis reply --home "$ROOT" --id "$ROW")" || exit 1
assert_eq "$(jq -r .kind <<<"$CONSOLE")" accepted "the installed Console Reply accepts the direct draft"
REPLY="$(sk_inject "$CH" U001 'Only the first change.' "$OLD_TS")"
sk_poll "$ROOT"
sk_poll "$ROOT"
assert_eq "$(asks "$CH" 'Send this release draft?')" 1 "the ambiguous response never posts the direct ask twice"
assert_eq "$(sk_lm "$ROOT" events --item overseer | jq -cs --arg ask "$ASK" --arg slack "$CH:$REPLY" '
  (map(select(.id == $ask))[0]) as $original
  | [$original.text,$original.options,$original.draft.recipient,$original.draft.text_hash,
     [ .[] | select(.kind == "answer" and .re == $ask)
        | [.sender, (if .delivery_id == $slack then "slack"
                      elif (.delivery_id | startswith("owner-ask-")) then "console" else "unknown" end), .text] ]]')" \
  "$(python3 -c 'import hashlib,json; print(json.dumps(["Send this release draft?",["approve","deny"],"release@example.test",
    hashlib.sha256(b"Release exactly this note.").hexdigest(),
    [["owner","console","Read the exact wording back."],["owner","slack","Only the first change."]]], separators=(",",":")))')" \
  "the Slack and Console replies retain their sources and the original direct draft"

# A failed pre-send append sends nothing. The next run can still post it.
ROOT="$(sk_new_root disk-full)"
sk_bind "$ROOT"
CH="$(sk_channel "$ROOT")"
sk_poll "$ROOT"
sk_lm "$ROOT" notice --item overseer --to owner --file "$(sk_text disk 'Disk full.')" >/dev/null
sk_recovery "$ROOT" append-fail
assert_eq "$(printf '%s\n' "$OUT" | tail -n 1 | jq -r .error)|$(asks "$CH" 'Disk full.')" 'OSError|0' 'a failed in-flight append sends nothing'
sk_poll "$ROOT"
assert_eq "$RC|$(asks "$CH" 'Disk full.')" '0|1' 'a later poll can post after storage recovers'

# Stop the real process after the real API accepts, before _send returns.
# Moving the in-flight append after the post leaves no record before this stop.
for mode in normal control replay-control; do
  ROOT="$(sk_new_root "kill-$mode")"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  sk_poll "$ROOT"
  sk_lm "$ROOT" notice --item overseer --to owner --file "$(sk_text "kill-$mode" "Kill $mode.")" >/dev/null
  ID="$(jq -r .id "$(sk_box "$ROOT")/to-overseer.jsonl")"
  if [ "$mode" = control ]; then
    sk_mutant post-first relay.py '(                self\._out\(envelope, kind, "inflight", \*\*fields\)\n)(                ts = str\(self\.post_message\([^\n]*\["ts"\]\)\n)' '\2\1'
  fi
  sk_recovery "$ROOT" kill
  assert_eq "$RC|$(asks "$CH" "Kill $mode.")" '9|1' "$mode: Slack accepts before the process stops"
  sk_bin_reset
  if [ "$mode" = replay-control ]; then
    sk_mutant inflight-replay store.py 'state in \("inflight", "unknown"\)' 'state in ("unknown",)'
  fi
  sk_poll "$ROOT"
  GOT="$RC|$(asks "$CH" "Kill $mode.")|$(jq -c .unknown "$ROOT/tmp/slack/status.json")"
  if [ "$mode" = normal ]; then
    assert_eq "$GOT" "0|1|[\"$ID\"]" 'restart replays a lone in-flight line as unknown and posts nothing'
  else
    sk_assert_red "$GOT" "0|1|[\"$ID\"]" "$mode: the crash recovery assertion fails with the journal rule removed"
    if [ "$mode" = control ]; then
      assert_eq "$(asks "$CH" "Kill $mode.")" '2' 'control: a post before its in-flight append posts twice across the stop'
    fi
  fi
  sk_bin_reset
done

# Slack's exhausted rate limit is an explicit refusal, not an uncertain post.
for mode in normal control; do
  ROOT="$(sk_new_root "rate-$mode")"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  sk_poll "$ROOT"
  sk_lm "$ROOT" notice --item overseer --to owner --file "$(sk_text "rate-$mode" "Rate $mode.")" >/dev/null
  if [ "$mode" = control ]; then
    sk_mutant retry-line relay.py '        self._out\(envelope, kind, "retry", reason=err.key\)' '        None if True else self._out(envelope, kind, "retry", reason=err.key)'
  fi
  sk_ctl /_test/fault '{"method":"chat.postMessage","status":429,"times":4,"retry_after":0}' >/dev/null
  sk_poll "$ROOT"
  assert_eq "$RC|$(asks "$CH" "Rate $mode.")" '1|0' "$mode: exhausted 429 retries fail the poll without a post"
  sk_bin_reset
  sk_poll "$ROOT"
  GOT="$RC|$(asks "$CH" "Rate $mode.")|$(jq -c .unknown "$ROOT/tmp/slack/status.json")"
  if [ "$mode" = normal ]; then
    assert_eq "$GOT" '0|1|[]' 'an explicit retry line leaves the rate-limited envelope postable on restart'
  else
    sk_assert_red "$GOT" '0|1|[]' 'control: removing the retry line breaks later delivery'
  fi
done

# A deleted open ask cannot block a healthy thread or same-poll outbound mail.
# lane-mail emits default/text answers and notices that reference the ask.
for mode in normal control target-control; do
while read -r answer; do
  ROOT="$(sk_new_root "missing-$mode-$answer")"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  sk_poll "$ROOT"
  sk_lm "$ROOT" ask --item overseer --to owner --file "$(sk_text "ask-$mode" 'Deleted ask?')" --options yes,no --recommend no --effect none --wait 30 >"$SK_TMP/ask.out"
  ID="$(sed 's/^id=//' "$SK_TMP/ask.out")"
  sk_poll "$ROOT"
  ASK_TS="$(sk_state ".messages.${CH}[-1].ts")"
  sk_ctl /_test/delete "{\"channel\":\"$CH\",\"ts\":\"$ASK_TS\"}" >/dev/null
  GOOD="$(sk_inject "$CH" U001 'Healthy parent.')"
  REPLY="$(sk_inject "$CH" U001 'Healthy reply.' "$GOOD")"
  sk_lm "$ROOT" notice --item overseer --to owner --ref "$ID" --file "$(sk_text "missing-$mode" "Outbound $mode.")" >/dev/null
  if [ "$mode" = control ]; then
    sk_mutant thread-refusal relay.py '        notice\("thread-read-failed",' '        raise err\n        notice("thread-read-failed",'
  elif [ "$mode" = target-control ]; then
    sk_mutant missing-target store.py 'return None if self.threads\[thread_ts\].missing else thread_ts' 'return thread_ts if self.threads[thread_ts].missing else thread_ts'
  fi
  sk_recovery "$ROOT" poll
  GOT="$(printf '%s\n' "$OUT" | tail -n 1 | jq -r .caught_up)|$(asks "$CH" "Outbound $mode.")"
  if [ "$mode" != control ]; then
    assert_eq "$GOT" 'true|1' "$mode/$answer: a deleted open ask leaves catch-up complete and outbound posts on the same poll"
    assert_has "$OUT" "slack: thread-read-failed=ts=$ASK_TS id=$ID reason=slack-api-failed" 'the per-thread failure line names its thread and envelope'
    assert_eq "$(jq -s --arg id "$ID" '[.[] | select(.t == "resolved" and .id == $id and .reason == "thread_not_found")] | length' "$(sk_journal "$ROOT")")|$(sk_lm "$ROOT" pending --item overseer --to owner | jq -r .id)" "1|$ID" 'only the journal thread closes; the mailbox ask stays open'
    assert_eq "$(jq -s --arg d "$CH:$REPLY" '[.[] | select(.delivery_id == $d)] | length' "$(sk_box "$ROOT")/to-lane.jsonl")" '1' 'another thread reply still lands'
    sk_ctl /_test/calls-reset >/dev/null
    sk_poll "$ROOT"
    assert_lacks "$OUT" "ts=$ASK_TS" 'restart skips the deleted ask thread'
    assert_eq "$(jq -s --arg id "$ID" '[.[] | select(.t == "resolved" and .id == $id)] | length' "$(sk_journal "$ROOT")")" '1' 'restart does not close the missing thread again'
    case "$answer" in
      default) sk_lm "$ROOT" resolve --item overseer --id "$ID" --default >/dev/null || exit 1 ;;
      text) sk_lm "$ROOT" resolve --item overseer --id "$ID" --text "$(sk_text missing-answer 'yes, in chat')" >/dev/null || exit 1 ;;
    esac
    sk_poll "$ROOT"
    GOT="$RC|$(sk_state "[.messages.${CH}[] | select(.bot_id != null) | (.thread_ts // \"\")] | @json")"
    if [ "$mode" = normal ]; then
      assert_eq "$GOT" '0|["",""]' "$answer: the referenced notice and later answer both post to the channel, never to the deleted ask"
      LAST_TS="$(sk_state ".messages.${CH}[-1].ts")"
      assert_eq "$(jq -sr '[.[] | select(.t == "out" and .kind == "answer" and .state == "resolved")][-1].thread' "$(sk_journal "$ROOT")")" "$LAST_TS" "$answer: the answer outcome records its new channel parent"
      sk_poll "$ROOT"
      assert_eq "$(sk_state "[.messages.${CH}[] | select(.bot_id != null)] | length")|$(sk_lm "$ROOT" pending --item overseer --to owner | wc -l | tr -d ' ')" '2|0' "$answer: restart repeats neither post and mailbox resolution closes the ask"
    else
      sk_assert_red "$GOT" '0|["",""]' "$answer: allowing missing outbound targets breaks the actual notice and answer destinations"
    fi
  else
    sk_assert_red "$GOT" 'true|1' 'control: re-raising the per-thread refusal breaks same-poll outbound'
  fi
  sk_bin_reset
done <<'ROWS'
default
text
ROWS
done

# A temporary conversations.replies refusal leaves catch-up due on the same
# RootRelay, and outbound mail still posts on the first poll. The newer thread
# is read first, so both faults leave it to that poll; the next poll reads the
# refused one. The rate control re-raises every refusal out of the poll's
# catch-up, as a slack-rate-limited one must not be.
for mode in normal control; do
while read -r parent fault want; do
  ROOT="$(sk_new_root "read-$mode-$parent-$fault")"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  sk_poll "$ROOT"
  if [ "$parent" = known ]; then
    sk_lm "$ROOT" notice --item overseer --to owner --file "$(sk_text retry-parent 'Retry parent.')" >/dev/null
    sk_poll "$ROOT"
  else
    sk_run -- post --root "$ROOT" --text 'Retry parent.'
  fi
  PARENT="$(sk_state ".messages.${CH}[-1].ts")"
  REPLY="$(sk_inject "$CH" U001 'Reply after read recovery.' "$PARENT")"
  GOOD="$(sk_inject "$CH" U001 'Unaffected parent.')"
  GOOD_REPLY="$(sk_inject "$CH" U001 'Unaffected reply.' "$GOOD")"
  sk_lm "$ROOT" notice --item overseer --to owner --file "$(sk_text retry-outbound 'Read retry outbound.')" >/dev/null
  NOTE="$(jq -r 'select(.text == "Read retry outbound.") | .id' "$(sk_box "$ROOT")/to-overseer.jsonl")"
  case "$fault" in
    rate) sk_ctl /_test/fault "{\"method\":\"conversations.replies\",\"ts\":\"$PARENT\",\"status\":429,\"retry_after\":0}" >/dev/null ;;
    cut) sk_ctl /_test/fault "{\"method\":\"conversations.replies\",\"ts\":\"$PARENT\",\"cut\":\"chunked\"}" >/dev/null ;;
  esac
  if [ "$mode" = control ]; then
    case "$fault" in
      rate) sk_mutant rate-poll relay.py 'if err\.key != "slack-rate-limited":\n                    raise' 'if True:\n                    raise' ;;
      cut) sk_mutant thread-retry relay.py '        return missing' '        return True' ;;
    esac
  fi
  sk_recovery "$ROOT" catchup-retry
  GOT="$(printf '%s\n' "$OUT" | tail -n 1 | jq -cr --arg reply "$REPLY" --arg good "$GOOD_REPLY" --arg note "$NOTE" '[.error,.polls[0].caught_up,(.polls[0].delivered | index($good) != null),(.polls[0].carried | index($note) != null),(.polls[1].delivered | index($reply) != null),(.polls[1].delivered | index($good) != null),.polls[1].caught_up]')"
  if [ "$mode" = normal ]; then
    assert_eq "$GOT" "$want" "$parent/$fault: same-instance catch-up retries the refused read while the first poll posts outbound mail"
    assert_eq "$(jq -s --arg d "$CH:$REPLY" '[.[] | select(.delivery_id == $d)] | length' "$(sk_box "$ROOT")/to-lane.jsonl")|$(asks "$CH" 'Read retry outbound.')" '1|1' "$parent/$fault: read recovery delivers the reply and outbound notice once"
  else
    sk_assert_red "$GOT" "$want" "$parent/$fault: completing a refused catch-up, or failing the poll on a rate limit, breaks same-instance recovery"
  fi
  sk_bin_reset
done <<'ROWS'
known rate ["",false,true,true,true,true,true]
known cut ["",false,true,true,true,true,true]
unknown rate ["",false,true,true,true,true,true]
unknown cut ["",false,true,true,true,true,true]
ROWS
done

# More threads hold an offline reply than Slack's allowance lets the catch-up
# read in one window. Each window's 429 ends that poll's catch-up with nothing
# slept; a poll 30 seconds into the Retry-After reads nothing; the next window
# resumes past the threads already read, newest first, until the oldest reply
# lands and the catch-up completes, every reply once. Every thread is an owner
# directive with no parent recorded, so ALLOW 1 lands one reply a window only
# while the thread read records the parent from its own page and makes no
# parent read. Each control breaks one rule: the resume, the order, the hold,
# the hold's length, the rate limit ending the catch-up, and the page parent.
WANT='["",[],0,true,false,true,true]'
while read -r allow control; do
  ROOT="$(sk_new_root "allowance-$allow-$control")"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  sk_poll "$ROOT"
  TOPICS=()
  for n in 1 2 3 4 5; do TOPICS+=("$(sk_inject "$CH" U001 "Allowance topic $n.")"); done
  sk_poll "$ROOT"
  REPLIES=()
  for n in 1 2 3 4 5; do REPLIES+=("$(sk_inject "$CH" U001 "Offline reply $n." "${TOPICS[$((n - 1))]}")"); done
  case "$control" in
    resume) sk_mutant resume relay.py '\} - due, key=float' '}, key=float' ;;
    order) sk_mutant newest-first relay.py 'key=float, reverse=True\)' 'key=float)' ;;
    hold) sk_mutant hold relay.py 'self\.clock\(\) >= self\.catch_up_at' 'True' ;;
    short-hold) sk_mutant short-hold relay.py 'self\.clock\(\) \+ err\.retry_after' 'self.clock() + 1' ;;
    rate-ends) sk_mutant rate-ends relay.py 'if err\.key in \("slack-auth-failed", "slack-rate-limited"\):' 'if err.key == "slack-auth-failed":' ;;
    page-context) sk_mutant page-context relay.py 'self\.handle\(reply, bot_user, page=page\)' 'self.handle(reply, bot_user)' ;;
  esac
  sk_recovery "$ROOT" allowance "$allow"
  GOT="$(printf '%s\n' "$OUT" | tail -n 1 | jq -cr --arg new "${REPLIES[4]}" --arg old "${REPLIES[0]}" '[
    .error,
    [.polls[].slept[]],
    ([.polls | to_entries[] | select(.key % 2 == 1) | .value.replies] | add),
    (.polls[0].delivered | index($new) != null),
    (.polls[0].delivered | index($old) != null),
    (.polls[-1].delivered | index($old) != null),
    .polls[-1].caught_up]')"
  ONCE="$(for r in "${REPLIES[@]}"; do jq -s --arg d "$CH:$r" '[.[] | select(.delivery_id == $d)] | length' "$(sk_box "$ROOT")/to-lane.jsonl"; done | sort -u | tr '\n' ' ')"
  if [ "$control" = none ]; then
    assert_eq "$GOT|$ONCE" "$WANT|1 " "allow $allow: a rate-limited catch-up holds for Retry-After and resumes newest first until every offline reply lands once"
  else
    sk_assert_red "$GOT" "$WANT" "allow $allow: the $control control breaks the resumed catch-up"
  fi
  sk_bin_reset
done <<'ROWS'
1 none
2 none
2 resume
2 order
2 hold
2 short-hold
2 rate-ends
1 page-context
ROWS

# A reply also sent to the channel reaches the catch-up through history, where
# its directive thread has no parent recorded, so its delivery reads the
# parent. With one conversations.replies call a window, the second broadcast's
# parent read takes the 429, which ends the catch-up with nothing slept; a
# later window lands it, each broadcast once. The control lets that parent
# read wait out the 429.
for control in none parent-retry; do
  ROOT="$(sk_new_root "allowance-broadcast-$control")"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  sk_poll "$ROOT"
  TOPICS=()
  for n in 1 2; do TOPICS+=("$(sk_inject "$CH" U001 "Broadcast topic $n.")"); done
  sk_poll "$ROOT"
  CASTS=()
  for n in 1 2; do CASTS+=("$(sk_inject "$CH" U001 "Offline broadcast $n." "${TOPICS[$((n - 1))]}" '"subtype": "thread_broadcast"')"); done
  [ "$control" = none ] || sk_mutant parent-retry relay.py 'retries=0 if path == "catch-up" else RETRIES' 'retries=RETRIES'
  sk_recovery "$ROOT" allowance 1
  GOT="$(printf '%s\n' "$OUT" | tail -n 1 | jq -cr '[.error, [.polls[].slept[]], .polls[-1].caught_up]')"
  ONCE="$(for c in "${CASTS[@]}"; do jq -s --arg d "$CH:$c" '[.[] | select(.delivery_id == $d)] | length' "$(sk_box "$ROOT")/to-lane.jsonl"; done | tr '\n' ' ')"
  if [ "$control" = none ]; then
    assert_eq "$GOT|$ONCE" '["",[],true]|1 1 ' "a broadcast's catch-up parent read yields to the 429 and every broadcast lands once"
  else
    sk_assert_red "$GOT" '["",[],true]' "the parent-retry control waits out the broadcast parent read's 429"
  fi
  sk_bin_reset
done

# An acknowledged live reply whose parent is deleted remains in pending_live
# after its first refusal, then is dropped once on poll without blocking posts.
for mode in normal control; do
ROOT="$(sk_new_root "pending-deleted-$mode")"
sk_bind "$ROOT"
CH="$(sk_channel "$ROOT")"
sk_poll "$ROOT"
sk_run -- post --root "$ROOT" --text 'External parent.'
PARENT="$(sk_state ".messages.${CH}[-1].ts")"
REPLY="$(sk_inject "$CH" U001 'Deleted reply.' "$PARENT")"
sk_ctl /_test/state | jq --arg c "$CH" --arg ts "$REPLY" '.messages[$c][] | select(.ts == $ts)' >"$SK_TMP/event.json" || exit 1
sk_ctl /_test/delete "{\"channel\":\"$CH\",\"ts\":\"$PARENT\"}" >/dev/null
sk_lm "$ROOT" notice --item overseer --to owner --file "$(sk_text pending 'Pending outbound.')" >/dev/null
if [ "$mode" = control ]; then
  sk_mutant pending-refusal relay.py '(if err\.key != "slack-api-failed" or err\.error) != "thread_not_found":' '\1 == "thread_not_found":'
fi
sk_recovery "$ROOT" pending "$SK_TMP/event.json"
GOT="$(printf '%s\n' "$OUT" | tail -n 1 | jq -r '[.error,.pending,.caught_up] | @json')|$(asks "$CH" 'Pending outbound.')"
if [ "$mode" = normal ]; then
  assert_eq "$GOT" '["",0,true]|1' 'a permanently refused live event is dropped and outbound mail posts'
  assert_eq "$(grep -c 'slack: thread-read-failed=' <<<"$OUT")" '1' 'the deleted live parent prints one keyed line across two polls'
else
  sk_assert_red "$GOT" '["",0,true]|1' 'control: retaining a permanently refused live event blocks outbound mail'
fi
sk_bin_reset
done

# A new ref notice makes an old parent eligible even outside history.
for mode in normal age-control discovery-control; do
  ROOT="$(sk_new_root "active-$mode")"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  sk_poll "$ROOT"
  OLD_TS="$(python3 -c 'import time; print("%.6f" % (time.time() - 9 * 86400))')"
  PARENT="$(sk_inject "$CH" U001 'Old parent.' '' "\"ts\":\"$OLD_TS\"")"
  sk_event "$ROOT" "$CH" "$PARENT"
  REF="$(jq -r --arg d "$CH:$PARENT" 'select(.delivery_id == $d) | .id' "$(sk_box "$ROOT")/to-lane.jsonl")"
  sk_lm "$ROOT" notice --item overseer --to owner --ref "$REF" --file "$(sk_text "active-$mode" 'Recent activity.')" >/dev/null
  sk_poll "$ROOT"
  assert_eq "$(sk_state ".messages.${CH}[] | select(.text == \"Recent activity.\") | .thread_ts")" "$PARENT" "$mode: the notice posts into the old parent by ref"
  REPLY="$(sk_inject "$CH" U001 'Reply while stopped.' "$PARENT")"
  case "$mode" in
    age-control) sk_mutant parent-age relay.py 'max\(float\(thread.ts\), thread.active\)' 'float(thread.ts)' ;;
    discovery-control) sk_mutant replied-only relay.py 'thread.open or thread.ts not in replied or replied\[thread.ts\]' 'thread.open or False or replied.get(thread.ts, 0.0)' ;;
  esac
  sk_poll "$ROOT"
  sk_poll "$ROOT"
  GOT="$(jq -s --arg d "$CH:$REPLY" '[.[] | select(.kind == "directive" and .delivery_id == $d)] | length' "$(sk_box "$ROOT")/to-lane.jsonl")"
  if [ "$mode" = normal ]; then
    assert_eq "$GOT" '1' 'restart reads the recently active old thread and delivers the reply once'
  else
    sk_assert_red "$GOT" '1' "$mode: omitting recent activity or absent-history threads drops the reply"
  fi
  sk_bin_reset
done

sk_summary
