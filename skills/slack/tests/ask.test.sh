#!/usr/bin/env bash
# An owner ask carrying a draft, through the real relay and lane-mail: the
# posted ask shows the draft's recipient, medium and whole text between the
# question and its options, the text as typed. As standard Markdown the text
# is a fenced block longer than any backtick run in it. Oversized literal
# continuation payloads are covered by markup.test.sh. The question
# keeps its tracker links; the draft is never linked. A reserved ask is posted
# naming no default, and once more in its thread on the first poll past its
# deadline while it stays open and unanswered, never again; one first posted
# past its deadline is its own reminder. A question Slack deleted can be
# reminded in a new thread. A lost response leaves the post unconfirmed
# until Slack readback. Any other ask is listen.test.sh's. Each rule has its own
# control on a copy of the scripts.
set -uo pipefail
. "$(dirname "$0")/lib/harness.sh"

sk_fake_start
picture_posts() {
  local root channel reports manifest ask first_post completion_count mode reading box files name
  for mode in late recovered unknown answered-open closed secret ticket-cut exhausted completion-rejected; do
    root="$(sk_new_root "picture-$mode")" || return 1
    sk_bind "$root"
    channel="$(sk_channel "$root")" || return 1
    reports="$root/tmp/progress-reports"
    mkdir -p "$reports"
    python3 - "$reports" <<'PY'
from base64 import b64decode
from pathlib import Path
import sys
image = b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aR0cAAAAASUVORK5CYII=")
for name in ("first.png", "second.png"):
    Path(sys.argv[1], name).write_bytes(image)
Path(sys.argv[1], "private.png").write_bytes(image + b"\nxoxb-example12345\n")
PY
    manifest="$(jq -cn --arg dir "$reports" '
      [{path:($dir+"/first.png"),caption:"Before"},
       {path:($dir+"/missing.png"),caption:"Gone"},
       {path:($dir+"/private.png"),caption:"Unsafe"},
       {path:($dir+"/second.png"),caption:"After"}]')" || return 1
    reading='Which preview should ship?'
    if [ "$mode" = secret ]; then reading="$reading xoxb-example12345"; fi
    ask="$(sk_lm "$root" ask --item overseer --to owner --options first,second --reserved --wait 0 \
      --file "$(sk_text "picture-$mode" "$reading")")" || return 1
    ask="${ask#id=}"
    box="$(sk_box "$root")/to-overseer.jsonl"
    jq -c --arg id "$ask" --argjson pictures "$manifest" '
      if .id == $id then .pictures = $pictures else . end' "$box" >"$box.picture-test" || return 1
    mv -- "$box.picture-test" "$box" || return 1
    completion_count="$(sk_state '[.calls[] | select(. == "files.completeUploadExternal")] | length')"
    case "$mode" in
      late)
        touch "$root/tmp/presence"
        sk_poll "$root" "SLACK_JARVIS_SESSION_FILE=$root/tmp/presence"
        assert_eq "$(asks "$channel" 'Which preview')" 0 "the held ask does not appear before release"
        ;;
      recovered)
        sk_ctl /_test/fault '{"method":"chat.postMessage","accepted":true,"error":"fatal_error"}' >/dev/null
        ;;
      unknown)
        sk_ctl /_test/fault '{"method":"files.completeUploadExternal","cut":"length"}' >/dev/null
        ;;
      ticket-cut)
        sk_ctl /_test/fault '{"method":"files.getUploadURLExternal","cut":"length","after":1}' >/dev/null
        ;;
      exhausted)
        sk_ctl /_test/fault '{"method":"files.getUploadURLExternal","error":"service_unavailable","times":4}' >/dev/null
        ;;
      completion-rejected)
        sk_ctl /_test/fault '{"method":"files.completeUploadExternal","error":"invalid_arguments"}' >/dev/null
        ;;
      closed)
        sk_lm "$root" resolve --item overseer --id "$ask" --text "$(sk_text picture-close 'First.')" >/dev/null || return 1
        ;;
      answered-open)
        sk_lm "$root" send --item overseer --re "$ask" --sender owner \
          --file "$(sk_text picture-answer 'First.')" >/dev/null || return 1
        ;;
    esac
    sk_poll "$root"
    sk_poll "$root"
    sk_poll "$root"
    if [ "$mode" = exhausted ]; then sk_poll "$root"; sk_poll "$root"; fi
    if [ "$mode" = closed ] || [ "$mode" = secret ]; then
      assert_eq "$(asks "$channel" 'Which preview')|$(sk_state '[.calls[] | select(. == "files.completeUploadExternal")] | length')" \
        "0|$completion_count" "$mode: an unposted question does not share a picture group"
      continue
    fi
    first_post="$(sk_state ".messages[$(jq -Rn --arg ch "$channel" '$ch')][] | select(.text | contains(\"Which preview\")) | .ts")"
    if [ "$mode" = exhausted ] || [ "$mode" = completion-rejected ]; then
      if [ "$mode" = completion-rejected ]; then completion_count=$((completion_count + 1)); fi
      assert_eq "$(sk_state '[.calls[] | select(. == "files.completeUploadExternal")] | length')" "$completion_count" \
        "$mode: nothing calls completion after the relay gives up"
      reading="$(sk_ctl /_test/state | jq -c --arg ch "$channel" --arg thread "$first_post" '
        [.messages[$ch][] | select(.thread_ts == $thread)]')" || return 1
      assert_eq "$(jq 'length' <<<"$reading")" 1 "$mode: the question thread gets one availability reply"
      for name in first.png second.png missing.png 'Linear issue'; do
        assert_has "$reading" "$name" "$mode: the availability reply names $name"
      done
      continue
    fi
    assert_eq "$(asks "$channel" 'Which preview')|$(sk_state '[.calls[] | select(. == "files.completeUploadExternal")] | length')" \
      "1|$((completion_count + 1))" "$mode: separate relay invocations send one question and try to share the group once"
    files="$(sk_ctl /_test/state | jq -c --arg ch "$channel" --arg thread "$first_post" '
      [.messages[$ch][] | select(.thread_ts == $thread and .files != null)]')" || return 1
    assert_eq "$(jq -c 'map([.files[].title])' <<<"$files")" '[["first.png","second.png"]]' \
      "$mode: the available safe images share the question thread in order"
    if [ "$mode" != unknown ]; then
      reading="$(jq -r '.[].text' <<<"$files")"
      assert_has "$reading" Before "$mode: the group includes the first caption"
      assert_has "$reading" After "$mode: the group includes the second caption"
      assert_has "$reading" missing.png "$mode: the group names the unavailable file"
      assert_lacks "$reading" xoxb-example12345 "$mode: the group excludes secret values"
      assert_eq "$(jq -c --arg id "$ask:pictures" 'select(.id == $id and .state == "resolved") | .files' "$(sk_journal "$root")")" \
        "$(jq -c '[.[].files[].id]' <<<"$files")" "$mode: the journal preserves the shared file identifiers"
    else
      assert_eq "$(jq -c --arg id "$ask:pictures" 'select(.id == $id and .state == "unknown") | .files' "$(sk_journal "$root")")" \
        "$(jq -c '[.[].files[].id]' <<<"$files")" "the uncertain share keeps its exact file identifiers"
    fi
  done
}
picture_posts || exit 1
if [[ ${1:-} == --pictures ]]; then sk_summary; exit; fi

echo "=== slack owner task asker ==="
HOME_ROOT="$(sk_new_root jarvis-home)" || exit 1
REPO_ROOT="$(sk_new_root research)" || exit 1
for ROOT in "$HOME_ROOT" "$REPO_ROOT"; do
  sk_bind "$ROOT"
  sk_lm "$ROOT" ask --item overseer --to owner --file "$(sk_text "${ROOT##*/}-question" 'Which plan?')" \
    --options approve,hold --recommend hold --effect none >/dev/null || exit 1
done
FORWARDED_ID="jarvis-$(printf '%064d' 1)"
jq -cn --arg root "$REPO_ROOT" --arg id "$FORWARDED_ID" \
  '{route:{destination:"local",root:$root,ask:$id},question:{id:$id,from:"overseer",text:"Which plan was forwarded?"}}' \
  >"$SK_TMP/forwarded-ask"
sk_lm "$HOME_ROOT" present --item overseer --id "$FORWARDED_ID" --presenter "$FORWARDED_ID" \
  --file "$SK_TMP/forwarded-ask" >/dev/null || exit 1
OWNER_ASKS="'$SK_ROOT/skills/jarvis/scripts/jarvis-session' owner-asks render --home '$HOME_ROOT'"
sk_run SLACK_ASKS_COMMAND="$OWNER_ASKS" SLACK_REPORT_ROOT="$REPO_ROOT" -- listen --root "$REPO_ROOT" --root "$HOME_ROOT" --once
for ROOT in "$HOME_ROOT" "$REPO_ROOT"; do
  CH="$(sk_channel "$ROOT")" || exit 1
  ASKER='research overseer'
  if [ "$ROOT" = "$HOME_ROOT" ]; then ASKER=Jarvis; fi
  assert_eq "$(sk_state ".messages.${CH}[] | select(.text | contains(\"Which plan?\")) | .text | split(\"\\n\")[0]")" \
    "<@U001> <@U002> Owner Task from $ASKER:" "${ROOT##*/}: the owner task names its asker"
done
CH="$(sk_channel "$HOME_ROOT")" || exit 1
assert_eq "$(sk_state ".messages.${CH}[] | select(.text | contains(\"Which plan was forwarded?\")) | .text | split(\"\\n\")[0]")" \
  '<@U001> <@U002> Owner Task from research overseer:' 'the forwarded task names its origin repository'

echo "=== slack draft ask ==="

LINK='**[\[KEN-1\]](https://linear.app/workspace/issue/KEN-1)**'
PROJECTED_LINK='[Owner Task issue](https://linear.app/workspace/issue/BRAD-1)'
READBACK='Ask for a readback of the exact action before approving.'
MARKDOWN_DRAFT='Hello,

[Reset password](https://example.invalid) before KEN-123 ships: run ```make```.'
MARKDOWN_WANT="Send this email for $LINK?

Draft to release-list@example.com by email:

\`\`\`\`
$MARKDOWN_DRAFT
\`\`\`\`

Options: approve, deny. If you do not answer by <deadline>, the message will not be sent."
# draft_ask NAME DRAFT_TEXT — one draft ask posted from a fresh root. Sets ASK
# to its id and POSTED to its body argument and text, with the header removed
# and the expected Slack date token replaced by <deadline>.
draft_ask() {
  local root draft deadline
  root="$(sk_tracker_root "$1" Team '')"
  sk_bind "$root"
  draft="$(jq -cn --arg text "$2" '{recipient: "release-list@example.com", medium: "email", text: $text, text_hash: "sha256:0f"}')"
  ASK="$(sk_lm "$root" ask --item overseer --to owner --file "$(sk_text "$1" 'Send this email for KEN-1?')" --options approve,deny --recommend deny --effect none)"
  ASK="${ASK#id=}"
  deadline="$(jq -er --arg id "$ASK" 'select(.id == $id) | .deadline
    | "<!date^\(fromdateiso8601)^{date_short_pretty} at {time}|\(.)>"' "$(sk_box "$root")/to-overseer.jsonl")" || return 1
  sk_event_filter "$root" "if .kind == \"ask\" then .draft = $draft else . end"
  sk_poll "$root"
  POSTED="$(sk_state ".messages.$(sk_channel "$root")[] | select(.text | contains(\"Send this email for\")) | .body_arg + \"|\" + (.text | sub(\"^[^\\n]* Owner Task from $1 overseer:\\n\\n\"; \"\") | split(\"$deadline\") | join(\"<deadline>\"))")"
}

draft_ask markdown "$MARKDOWN_DRAFT"
assert_eq "$POSTED" "markdown_text|$MARKDOWN_WANT" "under the cap the draft sits in a fence longer than its backtick run, unlinked, between the linked question and the options"

sk_mutant draft-block relay.py 'if draft:' 'if draft and False:'
draft_ask control-block "$MARKDOWN_DRAFT"
assert_has "$POSTED" "Send this email for $LINK?" "control probe: the ask still posts"
assert_lacks "$POSTED" "Draft to release-list@example.com by email:" "control: the draft block dropped, the ask shows no draft"

sk_mutant fence markup.py 'fence = "`" \* max\(3, longest \+ 1\)' 'fence = ""'
draft_ask control-fence "$MARKDOWN_DRAFT"
sk_assert_red "$POSTED" "markdown_text|$MARKDOWN_WANT" "control: a draft outside a fence fails the literal assertion"

sk_mutant fence-length markup.py 'max\(3, longest \+ 1\)' '3'
draft_ask control-fence-length "$MARKDOWN_DRAFT"
sk_assert_red "$POSTED" "markdown_text|$MARKDOWN_WANT" "control: a fence its backtick run closes fails the literal assertion"

sk_bin_reset

# Read the deadline lane-mail assigned so the assertion checks Slack's date
# token and fallback without depending on the time the test takes to post.
ask_deadline() { # ROOT ASK_ID
  local at deadline
  at="$(jq -er --arg id "$2" 'select(.kind == "ask" and .id == $id) | .deadline' \
    "$(sk_box "$1")/to-overseer.jsonl")" || return 1
  deadline="$(jq -rn --arg at "$at" '$at | fromdateiso8601')" || return 1
  printf 'It stands at <!date^%s^{date_short_pretty} at {time}|%s> unless you reply in this thread.' "$deadline" "$at"
}

create_tracker_ask() { # NAME CAUSE QUESTION [referenced] [ASK_OPTIONS...]
  local name="$1" cause="$2" question="$3"
  shift 3
  ROOT="$(sk_tracker_root "$name" Team '')" || return 1
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")" || return 1
  TRACKER_REF_LINK=""
  if [ "${1:-}" = referenced ]; then
    shift
    local ref_ts ref
    sk_poll "$ROOT"
    ref_ts="$(sk_inject "$CH" U001 'Earlier work-item request.')" || { bad "$name receives its referenced request"; return 1; }
    sk_poll "$ROOT"
    ref="$(jq -er 'select(.kind == "directive") | .id' "$(sk_box "$ROOT")/to-lane.jsonl")" ||
      { bad "$name records its referenced request"; return 1; }
    TRACKER_REF_LINK="https://workspace.slack.com/archives/$CH/p${ref_ts/./}"
    set -- "$@" --ref "$ref"
  fi
  ASK="$(sk_lm "$ROOT" ask --item overseer --to owner --issue KEN-1 --file "$(sk_text "$name" "$question")" \
    --options approve,hold --wait 60 "$@")" || { bad "$name creates the owner ask"; return 1; }
  ASK="${ASK#id=}"
  jq -cn --arg ask "$ASK" --arg at "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --arg cause "$cause" '
    {id: ($ask + "-projection"), re: $ask, kind: "owner-projection", at: $at, text: "",
     projection: (if $cause == "" then
       {binding: {issue_id: "00000001-0000-4000-8000-000000000001",
         url: "https://linear.app/workspace/issue/BRAD-1"}}
       else {cause: $cause} end)}' >>"$(sk_box "$ROOT")/to-overseer.jsonl"
}

tracker_ask() { # NAME FAILURE
  local phase="${2:-}" deadline actual expected
  local question='Approve action?
The action updates the release checklist.'
  create_tracker_ask "$1" "$phase" "$question" --recommend approve --effect none || return
  deadline="$(ask_deadline "$ROOT" "$ASK")" || { bad "$1 records a deadline"; return; }
  sk_poll "$ROOT"
  actual="$(sk_state ".messages.${CH}[] | select(.text | contains(\"Approve action?\")) | .text")"
  expected="<@U001> <@U002> Owner Task from $1 overseer:

$question"
  if [ -z "$phase" ]; then
    expected="$expected

$PROJECTED_LINK"
  fi
  assert_eq "$actual" "$expected

Options: approve, hold. Recommended: approve. $deadline" \
    "$1 posts the whole question, options, recommendation and deadline"
}
tracker_ask tracker-bound
tracker_ask tracker-unavailable unavailable

echo "=== slack task deadline ==="
task_deadline() {
  local name="$1" action="$2" body="$3" expected="$4"
  local root channel ask date post
  root="$(sk_new_root "$name")" || exit 1
  sk_bind "$root"
  channel="$(sk_channel "$root")" || exit 1
  ask="$(sk_lm "$root" ask --item overseer --to owner --ask-type task \
    --file "$(sk_text "$name" "$body")" --do "$action" --evidence 'Share the receipt.' --wait 60)" || exit 1
  date="$(jq -er --arg id "${ask#id=}" \
    'select(.id == $id) | .deadline | "<!date^\(fromdateiso8601)^{date_short_pretty} at {time}|\(.)>"' \
    "$(sk_box "$root")/to-overseer.jsonl")" || exit 1
  sk_poll "$root"
  post="$(sk_state ".messages.${channel}[] | select(.user == \"UBOT\") | .text")" || exit 1
  assert_eq "$post" "<@U001> <@U002> Owner Task from $name overseer:

$expected

Required evidence: Share the receipt.

Due $date." "$name: opening, body and evidence appear once with the due date"
}
TASK_OPENING='Owner Task on KEN-1: mail the letter.'
TASK_STEPS='1. Print the letter.
2. Mail it.'
task_deadline task-deadline "$TASK_OPENING" "$TASK_OPENING" "$TASK_OPENING"
task_deadline task-steps "$TASK_OPENING" "$TASK_OPENING

$TASK_STEPS" "$TASK_OPENING

$TASK_STEPS"
CRLF_TASK_BODY="$TASK_OPENING"$'\r\n\r\n1. Print the letter.\r\n2. Mail it.'
task_deadline task-crlf "$TASK_OPENING" "$CRLF_TASK_BODY" "$CRLF_TASK_BODY"
task_deadline task-crlf-raw-action "$TASK_OPENING"$'\r' "$CRLF_TASK_BODY" "$CRLF_TASK_BODY"
task_deadline task-distinct "$TASK_OPENING" "$TASK_STEPS" "$TASK_OPENING

$TASK_STEPS"
task_deadline task-multiline-action "$TASK_OPENING

$TASK_STEPS" "$TASK_OPENING

$TASK_STEPS" "$TASK_OPENING

$TASK_STEPS"

echo "=== slack referenced ask ==="
# A linked ask stays separate from the directive, so its reply answers the ask.
REFERENCED_QUESTION='Approve referenced action?
The action updates the release checklist.'
referenced_ask() {
  ROOT="$(sk_tracker_root "$1" Team '')"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  sk_poll "$ROOT"
  REF_TS="$(sk_inject "$CH" U001 'Earlier conversation.')"
  sk_poll "$ROOT"
  REF="$(jq -r 'select(.kind == "directive") | .id' "$(sk_box "$ROOT")/to-lane.jsonl")"
  ASK="$(sk_lm "$ROOT" ask --item overseer --to owner --ref "$REF" --file "$(sk_text "$1" "$REFERENCED_QUESTION")" \
    --options approve,hold --recommend hold --effect none --wait 60)"
  ASK="${ASK#id=}"
  if [ -n "${2:-}" ]; then
    if [ -n "${3:-}" ]; then
      sk_lm "$ROOT" ask --item overseer --to owner --ref "$REF" --file "$(sk_text "$1-other" 'Other referenced action?')" --options approve,hold --recommend hold --effect none >/dev/null
    fi
    sk_lm "$ROOT" ask --item overseer --to owner --file "$(sk_text "$1-later" 'Later question?')" --options approve,hold --recommend hold --effect none >/dev/null
    sk_lm "$ROOT" notice --item overseer --to owner --file "$(sk_text "$1-notice" 'Later notice.')" >/dev/null
    sk_ctl /_test/fault "$2" >/dev/null
    if [ -n "${3:-}" ]; then sk_ctl /_test/fault "$3" >/dev/null; fi
  fi
  sk_poll "$ROOT"
  ASK_TS="$(sk_state "[.messages.${CH}[] | select(.text | contains(\"Approve referenced action?\")) | .ts][0] // \"\"")"
  POSTED="$(sk_state "[.messages.${CH}[] | select(.ts == \"$ASK_TS\") | .text][0] // \"\"")"
  REF_LINK="https://workspace.slack.com/archives/$CH/p${REF_TS/./}"
}
referenced_ask referenced
assert_eq "$RC" 0 'the fake Slack server supports the permalink request'
DEADLINE="$(ask_deadline "$ROOT" "$ASK")" || bad 'the itemless ask records a deadline'
assert_eq "$POSTED" "<@U001> <@U002> Owner Task from referenced overseer:

$REFERENCED_QUESTION

Options: approve, hold. Recommended: hold. $DEADLINE

[Referenced conversation]($REF_LINK)" \
  'the itemless ask posts the whole question, options, recommendation, deadline and referenced conversation link'
assert_eq "$(sk_state "[.messages.${CH}[] | select(.ts == \"$ASK_TS\") | .thread_ts // \"top-level\"][0]")" \
  top-level 'the ask starts its own thread'
sk_inject "$CH" U001 approve "$ASK_TS" >/dev/null
sk_poll "$ROOT"
assert_eq "$(jq -cs --arg id "$ASK" '[.[] | select(.kind == "answer" and .re == $id) | .text]' "$(sk_box "$ROOT")/to-lane.jsonl")" \
  '["approve"]' 'an owner reply in the ask thread answers the ask'

# Slack can refuse a read or post, lose its response, or reject the token.
# A lost post can have landed; a lost read cannot have posted the ask.
while IFS='|' read -r name fault second poll_rc delivered state retried; do
  referenced_ask "referenced-$name" "$fault" "$second"
  assert_eq "$RC|$ASK_TS" "$poll_rc|" "$name leaves the failed ask unposted and reports its poll result"
  assert_eq "$(asks "$CH" 'Later question?')|$(asks "$CH" 'Later notice.')" "$delivered|$delivered" \
    "$name gives later asks and notices the per-message refusal behavior"
  assert_eq "$(jq -sr --arg id "$ASK" '[.[] | select(.t == "out" and .id == $id)] | last | .state // "none"' "$(sk_journal "$ROOT")")" \
    "$state" "$name records whether this ask can retry"
  if [ "$poll_rc" -eq 1 ]; then
    assert_eq "$(field "$ERR1" id)" "$ASK" "$name reports the first failed envelope"
  fi
  sk_poll "$ROOT"
  assert_eq "$RC" 0 "$name succeeds on the next poll"
  assert_eq "$(asks "$CH" 'Approve referenced action?')" "$retried" "$name retries only an ask whose post remains pending"
  assert_eq "$(asks "$CH" 'Later question?')|$(asks "$CH" 'Later notice.')" '1|1' \
    "$name delivers each later ask and notice once across polls"
  if [ "$retried" -eq 1 ]; then
    assert_has "$(sk_state ".messages.${CH}[] | select(.text | contains(\"Approve referenced action?\")) | .text")" \
      "$REF_LINK" "$name retains the referenced conversation link on retry"
  fi
done <<'ROWS'
post-api|{"method":"chat.postMessage","error":"invalid_blocks"}||1|1|retry|1
post-lost|{"method":"chat.postMessage","drop":true}||0|1|unknown|0
post-auth|{"method":"chat.postMessage","error":"invalid_auth"}||2|0|retry|1
read-lost|{"method":"chat.getPermalink","drop":true}||1|1|retry|1
read-api|{"method":"chat.getPermalink","error":"message_not_found"}||1|1|retry|1
read-auth|{"method":"chat.getPermalink","error":"invalid_auth"}||2|0|retry|1
read-first|{"method":"chat.getPermalink","drop":true}|{"method":"chat.getPermalink","error":"message_not_found"}|1|1|retry|1
ROWS

sk_mutant ref-link relay.py '            conversation_link = f"\\n\\n\[Referenced conversation\]\(\{permalink\}\)"' '            conversation_link = ""'
referenced_ask referenced-control
sk_assert_red "$(jq -cn --arg text "$POSTED" --arg link "$REF_LINK" '$text | contains($link)')" true \
  'control: dropping the link fails the referenced conversation assertion'
sk_bin_reset

sk_mutant ref-refusal relay.py 'self\.post_refused\(err, envelope, "ask", read=True\)' 'raise err'
referenced_ask referenced-refusal-control '{"method":"chat.getPermalink","drop":true}'
sk_assert_red "$(asks "$CH" 'Later question?')|$(asks "$CH" 'Later notice.')" '1|1' \
  'control: propagating the read refusal blocks later asks and notices in the same poll'
sk_bin_reset

echo "=== slack reserved ask ==="
# reserved_ask NAME WAIT — a reserved ask posted from a fresh root, then
# polled once more. Sets ROOT, CH, ASK, ASK_TS (empty when nothing posted)
# and POSTED, the ask's text. A post fault armed before it hits its post.
reserved_ask() {
  ROOT="$(sk_tracker_root "$1" Team '')"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  ASK="$(sk_lm "$ROOT" ask --item overseer --to owner --file "$(sk_text "$1" 'Cut the 2.0.0 release?')" --options cut,hold --reserved --wait "$2")"
  ASK="${ASK#id=}"
  [ -z "${3:-}" ] || sk_ctl /_test/fault "$3" >/dev/null
  sk_poll "$ROOT"
  ASK_TS="$(sk_state "[.messages.${CH}[] | select(.text | contains(\"Cut the 2.0.0 release?\")) | .ts][0] // \"\"")"
  POSTED="$(sk_state "[.messages.${CH}[] | select(.ts == \"$ASK_TS\") | .text][0] // \"\"")"
  sk_poll "$ROOT"
}
expire_ask() {
  local box
  box="$(sk_box "$ROOT")"
  jq -c --arg id "$ASK" 'if .id == $id then .deadline = "2000-01-01T00:00:00Z" else . end' "$box/to-overseer.jsonl" > "$SK_TMP/box.jsonl"
  mv "$SK_TMP/box.jsonl" "$box/to-overseer.jsonl"
}
# Each poll starts a fresh relay reading the journal.
past_deadline() {
  expire_ask
  sk_poll "$ROOT"
  sk_poll "$ROOT"
}
# reminders: the relay's posts in the ask's thread that open with the owner mention.
reminders() { sk_state "[.messages.${CH}[] | select(.user == \"UBOT\" and .thread_ts == \"$ASK_TS\" and (.text | startswith(\"<@\")))] | length"; }
# reminder_ts: the thread the journal records for the ask's one reminder.
reminder_ts() { jq -r --arg id "$ASK:overdue" 'select(.t == "out" and .id == $id and .state == "resolved") | .thread' "$(sk_journal "$ROOT")"; }
# reminder_options: whether the reminder's own post shows the ask's options.
reminder_options() { sk_state "[.messages.${CH}[] | select(.ts == \"$(reminder_ts)\") | .text | contains(\"Options: cut, hold.\")][0] // false"; }
# answers_to_ask: the owner answers the mailbox holds for the ask.
answers_to_ask() { jq -s --arg id "$ASK" '[.[] | select(.kind == "answer" and .re == $id)] | length' "$(sk_box "$ROOT")/to-lane.jsonl" 2>/dev/null || echo 0; }
# reply_to_reminder: an owner reply in the reminder's thread, then a poll.
reply_to_reminder() { sk_inject "$CH" U001 'hold' "$(reminder_ts)" >/dev/null; sk_poll "$ROOT"; }
age_read_mailbox() {
  local box
  for box in to-lane to-overseer; do
    jq -c '.at="2000-01-01T00:00:00Z"' "$(sk_box "$ROOT")/$box.jsonl" >"$SK_TMP/aged" || return 1
    mv -- "$SK_TMP/aged" "$(sk_box "$ROOT")/$box.jsonl" || return 1
  done
  printf '50\n' >"$(sk_box "$ROOT")/to-lane.cursor"
}

echo "=== slack oversized work-item ask ==="
# Fits before linking. The production renderer expands each repeated issue
# reference, which pushes the full Markdown body past the Slack API cap.
LONG_TRACKER_ASK="$(awk 'BEGIN {print "Approve action?"; for (n=100; n<215; n++) print "- KEN-" n ": Review release notes, acceptance checks and remaining work."}')"
if create_tracker_ask tracker-overflow '' "$LONG_TRACKER_ASK" referenced --recommend approve --effect none; then
  DEADLINE="$(ask_deadline "$ROOT" "$ASK")" || bad 'the oversized item ask records a deadline'
  sk_poll "$ROOT"
  OVERFLOW_POST="$(sk_state ".messages.${CH}[] | select(.text | contains(\"Owner Task from ${ROOT##*/} overseer:\"))")"
  assert_eq "$(jq -r '.text' <<<"$OVERFLOW_POST")" \
    "<@U001> <@U002> Owner Task from ${ROOT##*/} overseer: Approve action? $PROJECTED_LINK $DEADLINE

[Referenced conversation]($TRACKER_REF_LINK)" \
    'the short root keeps the first line, item link, deadline and referenced conversation'
  OVERFLOW_TS="$(jq -r '.ts' <<<"$OVERFLOW_POST")"
  if [ -n "$OVERFLOW_TS" ]; then
    sk_inject "$CH" U001 hold "$OVERFLOW_TS" >/dev/null
    sk_poll "$ROOT"
    assert_eq "$(answers_to_ask)" 1 'a reply in the short Slack thread answers the original item ask'
  fi
fi

if create_tracker_ask tracker-overflow-replacement '' "$LONG_TRACKER_ASK" --reserved; then
  sk_poll "$ROOT"
  ASK_TS="$(sk_state ".messages.${CH}[] | select(.text | contains(\"Owner Task from ${ROOT##*/} overseer:\")) | .ts")"
  if [ -n "$ASK_TS" ]; then
    sk_ctl /_test/delete "{\"channel\":\"$CH\",\"ts\":\"$ASK_TS\"}" >/dev/null
    sk_poll "$ROOT"
    past_deadline
    assert_eq "$(sk_state ".messages.${CH}[] | select(.text | contains(\"Overdue, no default\")) | .text")" \
      "<@U001> <@U002> Overdue, no default. Owner Task from ${ROOT##*/} overseer: Approve action? $PROJECTED_LINK No default: this decision waits for your reply in this thread, due <!date^946684800^{date_short_pretty} at {time}|2000-01-01T00:00:00Z>. $READBACK" \
      'a replacement root preserves the short question, item link and reserved deadline'
    reply_to_reminder
    assert_eq "$(answers_to_ask)" 1 'a reply in the replacement thread answers the original item ask'
  else
    bad 'the oversized reserved ask opens its first thread'
  fi
fi

if create_tracker_ask tracker-overflow-reminder '' "$LONG_TRACKER_ASK" --reserved; then
  sk_poll "$ROOT"
  ASK_TS="$(sk_state ".messages.${CH}[] | select(.text | contains(\"Owner Task from ${ROOT##*/} overseer:\")) | .ts")"
  if [ -n "$ASK_TS" ]; then
    past_deadline
    assert_eq "$(reminders)" 1 'an oversized reserved ask gets one reminder in its original thread'
    assert_eq "$(sk_state ".messages.${CH}[] | select(.thread_ts == \"$ASK_TS\" and .user == \"UBOT\") | .text")" \
      "<@U001> <@U002> This Owner Task is overdue and still waiting for your answer. $PROJECTED_LINK" \
      'the one-line overdue reminder keeps the item link'
  else
    bad 'the oversized reserved ask opens a thread for the reminder'
  fi
fi

# The short form would fit with its first line if it omitted the permalink.
LONG_TRACKER_LINE="Approve action? $(printf '%11700s' '' | tr ' ' x)"
if create_tracker_ask tracker-overflow-line '' "$LONG_TRACKER_LINE" referenced --recommend approve --effect none; then
  DEADLINE="$(ask_deadline "$ROOT" "$ASK")" || bad 'the long-first-line item ask records a deadline'
  sk_poll "$ROOT"
  assert_eq "$(sk_state ".messages.${CH}[] | select(.text | contains(\"Owner Task from ${ROOT##*/} overseer:\")) | .text")" \
    "<@U001> <@U002> Owner Task from ${ROOT##*/} overseer: $PROJECTED_LINK $DEADLINE

[Referenced conversation]($TRACKER_REF_LINK)" \
    'the permalink takes precedence over the first line when the short root would exceed the cap'
fi

if create_tracker_ask tracker-overflow-unconfirmed unavailable "$LONG_TRACKER_ASK" --recommend approve --effect none; then
  sk_poll "$ROOT"
  assert_eq "$(asks "$CH" "Owner Task from ${ROOT##*/} overseer:")|$(jq -r --arg id "$ASK" \
    'select(.t == "out" and .id == $id and .state == "refused") | .reason' "$(sk_journal "$ROOT")")" \
    '0|text-too-long' 'an unconfirmed issue leaves the oversized ask refused without a short post'
fi

SECRET_ASK="$(printf 'Approve action?\n%12000s\n%s%s' '' 'xoxb-' '0123456789abcdefghij')"
if create_tracker_ask tracker-overflow-secret '' "$SECRET_ASK" --recommend approve --effect none; then
  sk_poll "$ROOT"
  assert_eq "$(asks "$CH" "Owner Task from ${ROOT##*/} overseer:")|$(jq -r --arg id "$ASK" \
    'select(.t == "out" and .id == $id and .state == "refused") | .reason' "$(sk_journal "$ROOT")")" \
    '0|secret-value' 'a value matching the secret pattern in the discarded tail refuses the whole ask'
fi

reserved_ask reserved 30
assert_has "$POSTED" "No default: " "a reserved ask posts naming no default"
assert_eq "$(reminders)" "0" "before its deadline the reserved ask is posted once"
past_deadline
assert_eq "$(reminders)" "1" "past its deadline the open reserved ask is posted once more in its thread, and never again"

reserved_ask reserved-closed 30
sk_lm "$ROOT" resolve --item overseer --id "$ASK" >/dev/null
past_deadline
assert_eq "$(reminders)" "0" "a reserved ask the overseer closed with no answer is not posted again past its deadline"

reserved_ask reserved-answered 30
sk_inject "$CH" U001 'hold' "$ASK_TS" >/dev/null
sk_poll "$ROOT"
past_deadline
assert_eq "$(answers_to_ask)|$(reminders)" "1|0" "a reserved ask the owner answered in its thread, still open, is not posted again past its deadline"

reserved_ask reserved-late 0
assert_eq "$([ -n "$ASK_TS" ] && echo posted)|$(reminders)" "posted|0" "a reserved ask first posted past its deadline is posted once, its own reminder"

spoken_ask_fixture() {
  ROOT="$(sk_new_root "$1")"
  sk_bind "$ROOT"
  CH="$(sk_channel "$ROOT")"
  sk_poll "$ROOT"
  local request options=()
  request="$(sk_lm "$ROOT" send --item overseer --directive --delivery-id "$(printf 'forward-%064x' 42)" \
    --file "$(sk_text spoken-request 'A synthetic forwarded request.')")"
  [ "${2:-spoken}" != spoken ] || options=(--delivery-id spoken-ask-0123456789ab)
  ASK_TEXT='Approve the named test step?'
  ASK="$(sk_lm "$ROOT" ask --item overseer --to owner --options yes,no --reserved --wait "${3:-5}" \
    --ref "$(field "$request" id)" ${options[@]+"${options[@]}"} --file "$(sk_text spoken-ask "$ASK_TEXT")")"
  ASK="${ASK#id=}"
}

for outcome in unanswered answered closed held resumed ordinary; do
  options=()
  spoken_ask_fixture "spoken-$outcome" "$([ "$outcome" = ordinary ] && echo ordinary || echo spoken)"
  if [ "$outcome" = held ] || [ "$outcome" = resumed ]; then
    SESSION_FILE="$ROOT/tmp/spoken-session"
    touch "$SESSION_FILE"
    options=("SLACK_JARVIS_SESSION_FILE=$SESSION_FILE")
    sk_poll "$ROOT" "${options[@]}"
    sk_lm "$ROOT" events --item overseer --box to-overseer --after 0 --mark-read >/dev/null
  fi
  sk_poll "$ROOT" ${options[@]+"${options[@]}"}
  assert_eq "$RC" 0 "$outcome: the pre-deadline poll completes"
  case "$outcome" in
    ordinary) assert_eq "$(asks "$CH" "$ASK_TEXT")" 1 'an ordinary ask on a forward posts immediately'; continue ;;
    answered) sk_lm "$ROOT" send --item overseer --re "$ASK" --file "$(sk_text spoken-answered 'A free-text answer.')" >/dev/null ;;
    closed) sk_lm "$ROOT" resolve --item overseer --id "$ASK" >/dev/null ;;
    resumed) sk_age_file "$SESSION_FILE" 600; sk_poll "$ROOT" "${options[@]}" ;;
  esac
  assert_eq "$(asks "$CH" "$ASK_TEXT")" 0 "$outcome: the relay has made no early post"
  expire_ask
  case "$outcome" in answered | closed) expected=0 ;; *) expected=1 ;; esac
  for poll in first restart; do
    sk_poll "$ROOT" ${options[@]+"${options[@]}"}
    assert_eq "$RC|$(asks "$CH" "$ASK_TEXT")" "0|$expected" "$outcome: fallback on $poll"
  done
done

spoken_ask_fixture spoken-accepted-error
expire_ask
sk_ctl /_test/fault '{"method":"chat.postMessage","accepted":true,"error":"fatal_error"}' >/dev/null
for poll in accepted recovery restart; do
  sk_poll "$ROOT"
  assert_eq "$RC|$(sk_state "[(.messages.${CH} // [])[] | select(.user == \"UBOT\")] | length")" '0|1' \
    "$poll: the uncertain fallback never sends a second Slack message"
done
assert_eq "$(jq -sr --arg id "$ASK" '[.[] | select(.id == $id and .t == "out") | .state] | unique | join("|")' \
  "$(sk_journal "$ROOT")")" 'inflight|open|unknown' 'Slack readback recovers the unknown fallback as the open ask'

spoken_ask_fixture spoken-old-window spoken 1440
sk_age_envelope "$ROOT" "$ASK" 86410
BOX="$(sk_box "$ROOT")"
jq -c --arg id "$ASK" 'if .id == $id then .deadline = ((.at | fromdate) + 86400 | todate) else . end' \
  "$BOX/to-overseer.jsonl" > "$SK_TMP/spoken-window.jsonl"
mv -- "$SK_TMP/spoken-window.jsonl" "$BOX/to-overseer.jsonl"
sk_poll "$ROOT" SLACK_THREAD_DAYS=1
assert_eq "$RC|$(asks "$CH" "$ASK_TEXT")" '0|1' 'an open long-duration ask can first post beyond the horizon'
sk_run SLACK_THREAD_DAYS=1 -- compact --root "$ROOT"
assert_eq "$RC" 0 'Slack compacts the aged fallback journal'
sk_poll "$ROOT" SLACK_THREAD_DAYS=1
assert_eq "$RC|$(asks "$CH" "$ASK_TEXT")" '0|1' 'compaction and restart keep the long-duration fallback receipt'

sk_mutant spoken-before-deadline relay.py 'at_epoch\(envelope\.get\("deadline", ""\)\) > spoken_now' 'False'
spoken_ask_fixture spoken-deadline-control
sk_poll "$ROOT"
assert_eq "$RC" 0 'control: the early post poll completes'
sk_assert_red "$(asks "$CH" "$ASK_TEXT")" 0 'control: removing the deadline guard posts the question early'
sk_bin_reset

reserved_ask reserved-lost 30 '{"method": "chat.postMessage", "drop": true, "times": 1}'
past_deadline
assert_eq "$(reminder_ts)|$(asks "$CH" 'Cut the 2.0.0 release?')" "|0" \
  "a reserved ask whose first post is unconfirmed does not start a second thread"

reserved_ask reserved-deleted 30
[ "$RC" -eq 0 ] && [ -n "$ASK_TS" ] || exit 1
# The installed compactor still runs, but its capability answer is temporarily
# unavailable. Keep the existing root's presenter when Slack replaces it.
INSTALLED="$ROOT/.agents/skills/mailbox/scripts"
rm -- "$INSTALLED" && cp -R "${SK_LANE_MAIL%/*}" "$INSTALLED" || exit 1
mkdir -p "$ROOT/.agents/skills/agent-runtime" &&
  ln -s "$SK_ROOT/skills/agent-runtime/scripts" "$ROOT/.agents/skills/agent-runtime/scripts" || exit 1
COMPACTOR="$INSTALLED/lib/lane-mail-store.py"
cp -- "$COMPACTOR" "$SK_TMP/compactor.saved" || exit 1
python3 - "$COMPACTOR" <<'PY' || exit 1
from pathlib import Path
import sys

path = Path(sys.argv[1])
source = path.read_text()
marker = 'if op == "presentation-retention":'
assert source.count(marker) == 1
path.write_text(source.replace(marker, 'if False:'))
PY
sk_ctl /_test/delete "{\"channel\":\"$CH\",\"ts\":\"$ASK_TS\"}" >/dev/null
sk_poll "$ROOT"
sk_ctl /_test/fault '{"method":"chat.postMessage","accepted":true,"error":"fatal_error"}' >/dev/null
past_deadline
assert_eq "$(sk_lm "$ROOT" pending --item overseer --to owner | jq -r '.presentation.thread_ts')" "$(reminder_ts)" \
  "the recovered replacement is the confirmed approval thread"
sk_lm "$ROOT" resolve --item overseer --id "$ASK" >/dev/null || exit 1
sk_lm "$ROOT" notice --item overseer --to owner --file "$(sk_text unrelated 'An unrelated old notice.')" >/dev/null || exit 1
OVER="$(sk_box "$ROOT")/to-overseer.jsonl"
UNRELATED="$(jq -er 'select(.kind == "notice" and (.text | contains("An unrelated old notice."))) | .id' "$OVER")" || exit 1
age_read_mailbox || exit 1
COMPACTED="$(ORCH_ARCHIVE_ROOT="$SK_TMP/archive" SK_LANE_MAIL="$INSTALLED/lane-mail" sk_lm "$ROOT" compact --item overseer)" || exit 1
assert_has "$COMPACTED" 'compacted item=overseer' "the installed compactor ran successfully"
assert_eq "$(jq -r --arg id "$UNRELATED" 'select(.id == $id) | .id' "$OVER")" "" \
  "compaction removed the unrelated aged notice"

# A refusal from a bound write must leave the event available to retry.
sk_copy bound-answer-refused
WRITER="${SK_BIN%/slack/scripts/slack}/mailbox/scripts/lane-mail"
mv -- "$WRITER" "$WRITER.real" || exit 1
cat >"$WRITER" <<'SH'
#!/usr/bin/env bash
if [ "$1" = send ]; then
  for arg in "$@"; do
    if [ "$arg" = --presenter ]; then
      printf 'lane-mail: write-failed=fixture-cleanup-check\n' >&2
      exit 2
    fi
  done
fi
exec "${BASH_SOURCE[0]}.real" "$@"
SH
chmod +x "$WRITER" || exit 1
LATE="$(sk_inject "$CH" U001 hold "$(reminder_ts)")" || exit 1
sk_poll "$ROOT"
assert_has "$ERR" 'fixture-cleanup-check' "the failed bound write is reported"
assert_eq "$(jq -r --arg ts "$LATE" 'select(.ts == $ts or (.t == "thread" and .seen == $ts)) | .t' "$(sk_journal "$ROOT")")|$(sk_reactions "$CH" "$LATE")" \
  "|" "the failed cleanup period neither routes the reply nor marks the Slack event seen"
sk_bin_reset
cp -- "$SK_TMP/compactor.saved" "$COMPACTOR" || exit 1
sk_poll "$ROOT"
sk_poll "$ROOT"
assert_eq "$([ "$(reminder_ts)" != "$ASK_TS" ] && echo moved)|$(reminder_options)|$(answers_to_ask)" "moved|true|1" \
  "a late reply in the replacement thread answers its closed original ask after current compaction"
assert_eq "$(jq -r --arg d "$CH:$LATE" 'select(.delivery_id == $d) | [.kind,.re,.sender] | join("|")' "$(sk_box "$ROOT")/to-lane.jsonl")" \
  "answer|$ASK|owner" "retry keeps the original delivery identity and never records a directive"

sk_mutant reserved-tail relay.py 'if envelope.get\("reserved"\) is True:' 'if False:'
reserved_ask control-tail 30
sk_assert_red "$(grep -c 'No default: ' <<<"$POSTED")" "1" "control: without the reserved tail the ask names no missing default"

sk_mutant reserved-early relay.py '\n\s+and at_epoch\(str\(envelope\["deadline"\]\)\) <= self\.clock\(\)\):' '):'
reserved_ask control-early 30
sk_assert_red "$(reminders)" "0" "control: without the deadline rule the reminder posts before the deadline"

sk_mutant reserved-again relay.py ' and overdue_id\(env_id\) not in state\.carried' ''
reserved_ask control-again 30
past_deadline
sk_assert_red "$(reminders)" "1" "control: without the journal rule the reminder posts on every poll"

sk_mutant reserved-closed relay.py 'env_id in state\.carried and env_id not in closed' 'env_id in state.carried'
reserved_ask control-closed 30
sk_lm "$ROOT" resolve --item overseer --id "$ASK" >/dev/null
past_deadline
sk_assert_red "$(reminders)" "0" "control: without the closed rule a closed reserved ask is posted again"

sk_mutant reserved-answered relay.py 'and env_id not in answered and' 'and'
reserved_ask control-answered 30
sk_inject "$CH" U001 'hold' "$ASK_TS" >/dev/null
sk_poll "$ROOT"
past_deadline
sk_assert_red "$(answers_to_ask)|$(reminders)" "1|0" "control: without the answered rule an answered reserved ask is posted again"

sk_mutant reserved-late relay.py 'if envelope\.get\("reserved"\) is True and at_epoch' 'if False and at_epoch'
reserved_ask control-late 0
sk_assert_red "$([ -n "$ASK_TS" ] && echo posted)|$(reminders)" "posted|0" "control: without the first-post rule a late reserved ask is posted twice"

sk_mutant reserved-unposted relay.py 'ts = self\._send\(envelope, "ask", pieces, None, presentation=retained,\s+ask_post=\(envelope, header\), conversation_link=conversation_link\)' \
  'ts = "1.000001"\n        self.bind_presentation(envelope, {"ts": ts}, "ask", retained)'
reserved_ask control-unposted 0
sk_assert_red "$([ -n "$ASK_TS" ] && echo posted)|$(reminders)" "posted|0" "control: an ask journaled open but never sent fails the posted assertion"

sk_mutant reserved-rebind relay.py 'if ask_post is not None and root is not None and thread_ts is None:' \
  'if ask_post is not None and root is not None and thread_ts is None and kind != "overdue":'
reserved_ask control-rebind 30
sk_ctl /_test/delete "{\"channel\":\"$CH\",\"ts\":\"$ASK_TS\"}" >/dev/null
sk_poll "$ROOT"
past_deadline
reply_to_reminder
sk_assert_red "$([ -n "$(reminder_ts)" ] && echo reminded)|$(answers_to_ask)" "reminded|1" \
  "control: without the rebind a reply to the replacement thread is no answer"

sk_mutant reserved-short relay.py '"overdue", self\.ask_pieces\(envelope, header\), None, presentation=retained,' \
  '"overdue", [envelope["text"]], None, presentation=retained,'
reserved_ask control-short 30
sk_ctl /_test/delete "{\"channel\":\"$CH\",\"ts\":\"$ASK_TS\"}" >/dev/null
sk_poll "$ROOT"
past_deadline
sk_assert_red "$([ -n "$(reminder_ts)" ] && echo reminded)|$(reminder_options)" "reminded|true" \
  "control: a replacement reminder built from the question text alone shows no options"
sk_bin_reset

ROOT="$(sk_new_root pre-presentation-writer)"
sk_bind "$ROOT"
CH="$(sk_channel "$ROOT")"
legacy="$ROOT/.agents/skills/mailbox/scripts"
rm -- "$legacy"
cp -R "${SK_LANE_MAIL%/*}" "$legacy"
# A pre-presentation compactor uses the original age and read rule and cannot
# advertise retained presentations. The installed writer refuses their verbs.
python3 - "$legacy/lib/lane-mail-store.py" <<'PY'
from pathlib import Path
import sys

path = Path(sys.argv[1])
source = path.read_text()
old_plan = ' or awaiting_delivery or bound'
old_entry = 'if op == "presentation-retention":'
assert source.count(old_plan) == source.count(old_entry) == 1
path.write_text(source.replace(old_plan, '').replace(old_entry, 'if False:'))
PY
mv -- "$legacy/lane-mail" "$legacy/lane-mail-current"
cat >"$legacy/lane-mail" <<'SH'
#!/usr/bin/env bash
case "$1" in
  present) printf 'lane-mail: verb-invalid=present\n' >&2; exit 2 ;;
esac
for arg in "$@"; do
  if [ "$arg" = --presenter ]; then printf 'lane-mail: option-unknown=--presenter\n' >&2; exit 2; fi
done
exec "${BASH_SOURCE[0]%/*}/lane-mail-current" "$@"
SH
chmod +x "$legacy/lane-mail"
legacy_mail() { SK_LANE_MAIL="$legacy/lane-mail" sk_lm "$ROOT" "$@" --item overseer; }
ASK="$(legacy_mail ask --to owner --file "$(sk_text legacy 'Question in a legacy checkout?')" \
  --options yes,no --reserved)"
ASK="${ASK#id=}"
sk_poll "$ROOT"
TS="$(sk_state ".messages.${CH}[] | select(.text | contains(\"Question in a legacy checkout?\")) | .ts")"
REPLY="$(sk_inject "$CH" U001 'I will confirm separately.' "$TS")"
sk_poll "$ROOT"
assert_eq "$(asks "$CH" 'Question in a legacy checkout?')|$(jq -r --arg d "$CH:$REPLY" \
  'select(.delivery_id == $d) | [.re,.sender] | join("|")' "$(sk_box "$ROOT")/to-lane.jsonl")" "1|$ASK|owner" \
  "the relay uses the legacy direct post and answer path in an older bound checkout"
BOX="$(sk_box "$ROOT")"
assert_eq "$(jq -c --arg id "$ASK" 'select(.re == $id and (.kind | startswith("owner-present")))' "$BOX/to-overseer.jsonl")" "" \
  "the old compactor's mailbox receives no new presentation records"
legacy_mail resolve --id "$ASK" >/dev/null
age_read_mailbox
ORCH_ARCHIVE_ROOT="$SK_TMP/archive" legacy_mail compact >/dev/null
assert_eq "$(jq -c --arg id "$ASK" 'select(.id == $id)' "$BOX/to-overseer.jsonl")" "" \
  "the older compaction rule ages the closed legacy ask out normally"

# The canonical owner task reading can exceed either Slack section budget.
# Use the relay's actual consumer with control characters that expand on escape.
assert_eq "$(python3 - "$SK_ROOT/skills/slack/scripts/lib" <<'PYTEST'
import json, sys
sys.path.insert(0, sys.argv[1])
import relay
from markup import escape, unescape

body = "&<>" * 1400
link = {"label": "Owner Task issue", "url": "https://linear.app/example/issue/BRAD-1"}
row = {"view": "active", "state": "checking", "question": "Review the artifact.", "summary": body,
       "age": "just now", "asker": "Jarvis", "status": "Please say what you decided or did.",
       "link": link}
for limit, blocks in ((relay.SECTION_CHARS, relay.HOME_BLOCKS), (relay.REPLY_CHARS, 1)):
    for primary in (link, None):
        reading = dict(row, link=primary, links=[dict(link, kind="linear")])
        output = relay.OWNER_ASKS_HEADER + json.dumps({
            "revision": "a" * 64, "observedAt": "2026-12-19T00:00:00Z",
            "activeCount": 1, "snoozedCount": 0, "rows": [reading]})
        sections = relay.owner_ask_sections(output, limit, blocks)
        assert len(sections) <= blocks and all(len(section) <= limit for section in sections), sections
        text = "\n".join(sections)
        assert "• Review the artifact." in text and "Omitted rows" not in text, text
        assert "<https://linear.app/example/issue/BRAD-1|Owner Task issue>" in text, text
        assert "Checking" in text and row["status"] in text, text
        preview, = [line.strip() for line in text.splitlines() if line.strip().startswith("&amp;")]
        assert preview.endswith("…") and escape(unescape(preview)) == preview, preview
        assert body.startswith(unescape(preview[:-1])) and len(preview) < len(escape(body)), preview
print("true")
PYTEST
)" true "linked reading fits Slack's escaped section limit and keeps its action, link and status"

sk_summary
