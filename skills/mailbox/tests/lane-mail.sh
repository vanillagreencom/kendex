#!/usr/bin/env bash
# lane-mail: the lane-to-overseer mailbox CLI. Each case builds a lane
# worktree under TMP_ROOT, drives the real script, and asserts stdout, the
# mailbox files and the keyed first line of any refusal; the hosted cases cross
# tests/fixtures/lane-host in its directory-backed mode. The peer cases build a
# second checkout, the overseer of another repository. The must-fail controls
# close the file, one per surface: the drain, inbox, pending, wait, send, peer
# send and peer ask verbs, and the mailbox_append_locked the rows call
# directly, whose control runs a library copy with its lock removed.
set -euo pipefail
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd -P)"
# shellcheck source=../../orch/tests/lib/git-env.sh
source "$REPO_ROOT/skills/orch/tests/lib/git-env.sh"
unset ORCH_ARCHIVE_ROOT
export MSYS=winsymlinks:nativestrict

LANE_MAIL="$REPO_ROOT/skills/mailbox/scripts/lane-mail"
FIXTURE_HOST="$REPO_ROOT/skills/orch/tests/fixtures/lane-host"
TMP_ROOT="$(mktemp -d)" || { echo "lane-mail: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "lane-mail: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "lane-mail: scratch=resolve-failed" >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT
# mutant_scripts and mutate_file, the two halves of the controls at the end.
# shellcheck source=../../orch/tests/lib/growth-state.sh
source "$REPO_ROOT/skills/orch/tests/lib/growth-state.sh"

# Whether this world can hold two names differing only in case. On a
# case-insensitive filesystem, every macOS default one, the second name is the
# first directory, so neither the split mailbox nor its refusal can be built.
mkdir -p "$TMP_ROOT/case-probe/A"
CASE_SENSITIVE=1
[ ! -d "$TMP_ROOT/case-probe/a" ] || CASE_SENSITIVE=0

# shellcheck source=../../orch/tests/lib/assertions.sh
source "$REPO_ROOT/skills/orch/tests/lib/assertions.sh"

# A fresh lane worktree: the orch scripts where a lane's own `.agents` tree
# holds them, so `--host` resolves the same `lane-host` a lane would run.
LANE=""
new_lane() { # NAME
  LANE="$TMP_ROOT/$1"
  mkdir -p "$LANE/.agents/skills/orch"
  git -C "$LANE" init -q -b ken-1 2>/dev/null || {
    mkdir -p "$LANE"; git -C "$LANE" init -q; git -C "$LANE" checkout -q -b ken-1
  }
  ln -sfn "$REPO_ROOT/skills/orch/scripts" "$LANE/.agents/skills/orch/scripts"
  mkdir -p "$LANE/.agents/skills/mailbox"
  ln -sfn "$REPO_ROOT/skills/mailbox/scripts" "$LANE/.agents/skills/mailbox/scripts"
  mkdir -p "$LANE/tmp"
  printf '{"controller":{"server":"7000","pane":"%%0"}}\n' > "$LANE/tmp/workflow-state-oversee.json"
}

RC=0
OUT=""
ERR=""
lm() { # ARGS...
  RC=0
  OUT="$(cd "$LANE" && "${LANE_MAIL_BIN:-$LANE_MAIL}" "$@" 2>"$TMP_ROOT/err")" || RC=$?
  ERR="$(head -n 1 "$TMP_ROOT/err")"
}

# lm on the virtual clock: the wait's naps advance lib/virtual-clock.sh's clock
# instead of passing in real seconds, and SLEPT is how far they moved it, the
# same number on an idle machine and a loaded runner. Only the wait rows run on
# it; every other verb stamps real time.
# shellcheck source=../../orch/tests/lib/virtual-clock.sh
source "$REPO_ROOT/skills/orch/tests/lib/virtual-clock.sh"
mkdir -p "$TMP_ROOT/clock-bin"
virtual_clock_install "$TMP_ROOT/clock-bin" "$TMP_ROOT/clock"
SLEPT=""
clock_lm() { # ARGS...
  local before after
  before="$(cat "$STUB_CLOCK")" || exit 1
  PATH="$TMP_ROOT/clock-bin:$PATH" lm "$@"
  after="$(cat "$STUB_CLOCK")" || exit 1
  SLEPT="$((after - before))"
}

# The count field of the header drain and inbox --peek open with; the header's
# first= field has its own row.
count_line() {
  local header
  header="$(head -n 1 <<<"$OUT")"
  printf '%s' "${header%% first=*}"
}

text() { # NAME CONTENT
  printf '%s\n' "$2" > "$TMP_ROOT/$1.txt"
  printf '%s' "$TMP_ROOT/$1.txt"
}

echo "=== lane-mail ==="

wait_refuses_notice() {
  local id state command
  local -a root_args
  new_lane 'wait notice'
  lm notice --item KEN-1 --file "$(text n 'Rebased onto main.')"
  assert_eq "$RC" 0 "notice sends successfully"
  id="$(jq -er '.id' < "$LANE/tmp/lane-mail/KEN-1/to-overseer.jsonl")"
  for state in unanswered answered; do
    root_args=()
    command='lane-mail inbox --item KEN-1'
    if [ "$state" = answered ]; then
      lm send --item KEN-1 --root "$LANE" --re "$id" --file "$(text a 'Thanks.')"
      assert_eq "$RC" 0 "a reply to the notice is delivered"
      root_args=(--root '../wait notice')
      command+=' --root ../wait\ notice'
    fi
    clock_lm wait --item KEN-1 --id "$id" --timeout 1 --interval 1 ${root_args[@]+"${root_args[@]}"}
    assert_eq "$RC=$ERR=$OUT=$SLEPT" "2=lane-mail: wait-not-ask=$id==0" \
      "wait refuses an $state notice before sleeping or returning a reply"
    assert_eq "$(sed -n '2,$p' "$TMP_ROOT/err")" \
      "This item did not send an ask with that ID. lane-mail wait returns only the answer to an ask. End your turn, or run this command to read a later reply:
$command" "the $state refusal gives a runnable inbox command"
  done
  lm inbox --item KEN-1
  assert_eq "$RC=$(jq -r '[.kind, .re, .text] | join(" ")' <<<"$OUT")" "0=answer $id Thanks." \
    "inbox delivers the notice reply that wait refused to read"
}
wait_refuses_notice

hosted_send_refused() {
  new_lane hosted_send
  local state="$LANE/tmp/workflow-state-oversee.json" box="$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl"
  mkdir -p "${box%/*}"
  printf '{"id":"kept"}\n' > "$TMP_ROOT/hosted-before"
  cp "$TMP_ROOT/hosted-before" "$box"
  printf '{"lanes":[{"item":"KEN-1","status":"running","kind":"ssh","host":"test-provider"}]}\n' > "$state"
  lm send --item KEN-1 --directive --file "$(text directive 'Hold.')"
  assert_eq "$RC=$ERR=$OUT" '2=lane-mail: host-root-required=test-provider=' "a bare directive to a recorded hosted lane is refused"
  printf '{"lanes":[{"item":"KEN-1","status":"running","host":false}]}\n' > "$state"
  lm send --item KEN-1 --re fixture-ask --file "$(text reply 'Hold confirmed.')"
  assert_eq "$RC=$ERR=$OUT" '2=lane-mail: state-unreadable=KEN-1=' "a bare reply with an unreadable fleet route is refused"
  assert_eq "$(cat "$box")" "$(cat "$TMP_ROOT/hosted-before")" "refused fleet routes leave the local mailbox unchanged"
}
hosted_send_refused

root_subdir() {
  lm ask --item KEN-1 --root tmp/lane-mail --file "$(text root 'Which checkout?')"
  assert_eq "$RC=$ERR=$OUT" "2=lane-mail: root-not-checkout=tmp/lane-mail top=$LANE=" \
    "a mailbox directory refuses as a checkout root"
  assert_eq "$(wc -l < "$TMP_ROOT/err" | tr -d ' ')" 1 "the root refusal is one keyed line"
  assert_eq "$([ -e "$LANE/tmp/lane-mail/tmp" ] && echo written || echo untouched)" untouched \
    "a refused root writes no nested mailbox"
}
new_lane root_base
git -C "$LANE" config gc.auto 0
git -C "$LANE" config maintenance.auto false
git -C "$LANE" -c user.name=Test -c user.email=test@example.com commit -q --allow-empty -m root
git -C "$LANE" worktree add -q -b root-lane "$TMP_ROOT/root-lane"
LANE="$TMP_ROOT/root-lane"
mkdir -p "$LANE/tmp/lane-mail"
ln -s "$LANE" "$TMP_ROOT/root-link"
root_subdir
for root in "$LANE" "$TMP_ROOT/root-link" omitted; do
  args=()
  [ "$root" = omitted ] || args=(--root "$root")
  lm ask --item KEN-1 ${args[@]+"${args[@]}"} --file "$(text root "Checkout $root?")"
  assert_eq "$RC=$(jq -r 'select(.id == "'"${OUT#id=}"'") | .text' "$LANE/tmp/lane-mail/KEN-1/to-overseer.jsonl")" \
    "0=Checkout $root?" "$root: an ask lands in the worktree mailbox"
done

# Each envelope writer selects the same root owner before any mailbox effect.
for verb in ask notice send resolve; do
  args=()
  case "$verb" in
    ask | notice) args=(--file "$(text root 'Which checkout?')") ;;
    send) args=(--directive --file "$(text root 'Which checkout?')") ;;
    resolve) args=(--id missing) ;;
  esac
  item=KEN-1
  [[ "$verb" != resolve ]] || item=overseer
  lm "$verb" --item "$item" --root tmp/lane-mail ${args[@]+"${args[@]}"}
  assert_eq "$RC=${ERR%% top=*}" '2=lane-mail: root-not-checkout=tmp/lane-mail' \
    "$verb: a mailbox directory cannot receive envelope writes"
  assert_eq "$([ -e "$LANE/tmp/lane-mail/tmp" ] && echo written || echo untouched)" untouched \
    "$verb: the refusal creates no nested mailbox"
done
root_reads() {
  mkdir -p "$TMP_ROOT/read-directory"
  for verb in pending drain inbox events watch; do
    args=()
    [[ "$verb" != drain ]] || args=(--after 0)
    [[ "$verb" != inbox ]] || args=(--peek)
    if [[ "$verb" == watch ]]; then
      args=(--once)
      printf '{"id":"read-wake","kind":"directive","text":"Wake"}\n' > "$TMP_ROOT/read-directory/tmp/lane-mail/KEN-1/to-lane.jsonl"
    fi
    lm "$verb" --item KEN-1 --root "$TMP_ROOT/read-directory" ${args[@]+"${args[@]}"}
    assert_eq "$RC=$ERR" '0=' "$verb: reads keep their existing directory root contract"
  done
  printf '{"id":"read-ask","kind":"ask","from":"KEN-1","text":"Wait outside Git?"}\n' \
    > "$TMP_ROOT/read-directory/tmp/lane-mail/KEN-1/to-overseer.jsonl"
  clock_lm wait --item KEN-1 --root "$TMP_ROOT/read-directory" --id read-ask --timeout 1 --interval 1
  assert_eq "$RC" 124 'wait: a read timeout keeps its existing directory root contract'
}
root_reads
root_compact() {
  mkdir -p "$TMP_ROOT/compact-directory"
  lm compact --item overseer --root "$TMP_ROOT/compact-directory"
  assert_eq "$RC=$ERR" '0=' 'compact: retention keeps its existing outside-Git root contract'
}
root_compact
lm ask --item KEN-1 --root "$TMP_ROOT/removed-write-root" --file "$(text root 'Which checkout?')"
assert_eq "$RC=${ERR%% top=*}" "2=lane-mail: root-not-checkout=$TMP_ROOT/removed-write-root" \
  'a missing root cannot receive an envelope write'
assert_eq "$([[ -e "$TMP_ROOT/removed-write-root" ]] && echo written || echo untouched)" untouched \
  'a refused missing root creates no mailbox'

new_lane envelope
lm ask --item KEN-1 --file "$(text q 'Cut the scanner?')" --options cut,keep
assert_eq "$RC" "0" "ask exits 0"
ID="${OUT#id=}"
assert_eq "${OUT%%=*}" "id" "ask prints the id it appended"
BOX="$LANE/tmp/lane-mail/KEN-1"
SHAPE="$(jq -cS 'to_entries | map(.key) | sort | join(",")' < "$BOX/to-overseer.jsonl")"
assert_eq "$SHAPE" '"at,from,id,kind,options,text"' "an ask carries id, kind, at, from, text and its options"
assert_eq "$(jq -r '.from' < "$BOX/to-overseer.jsonl")" "KEN-1" "a lane verb sends as its own item"
assert_eq "$(jq -r '.kind + " " + .text + " " + (.options | join("/"))' < "$BOX/to-overseer.jsonl")" \
  "ask Cut the scanner? cut/keep" "the ask holds its kind, its text without the trailing newline, and its choices"
assert_eq "$(jq -r '.id' < "$BOX/to-overseer.jsonl")" "$ID" "the printed id is the appended envelope's"
assert_eq "$(jq -r '.at | test("^[0-9-]{10}T[0-9:]{8}Z$")' < "$BOX/to-overseer.jsonl")" "true" "the envelope stamps a UTC time"

lm notice --item KEN-1 --file "$(text n 'Rebased onto main.')"
assert_eq "$RC=$OUT" "0=lane-mail: sent item=KEN-1 id=$(jq -r 'select(.kind == "notice") | .id' "$BOX/to-overseer.jsonl") bytes=18 to= ref=" \
  "notice prints its appended id and text bytes"
assert_eq "$(jq -rs '.[1] | .kind + " " + (has("options") | tostring)' < "$BOX/to-overseer.jsonl")" \
  "notice false" "a notice carries no options"
lm notice --item KEN-1 --file "$(text n 'x')" --options a,b
assert_eq "$RC=$ERR" "2=lane-mail: option-unknown=--options" "a notice refuses choices rather than dropping them"

new_lane wait
lm ask --item KEN-1 --file "$(text q 'Merge now?')"
MINE="${OUT#id=}"
lm ask --item KEN-1 --file "$(text q 'Rebase first?')"
OTHER="${OUT#id=}"
lm send --item KEN-1 --root "$LANE" --re "$OTHER" --file "$(text a 'Not yours.')"
assert_eq "$RC" "0" "send answers an ask by id"
clock_lm wait --item KEN-1 --id "$MINE" --timeout 1 --interval 1
assert_eq "$RC=$ERR=$SLEPT" "124=lane-mail: timeout=$MINE=1" "wait ignores an answer to another ask and exits 124 at its timeout"
lm send --item KEN-1 --root "$LANE" --re "$MINE" --file "$(text a 'Merge it.')"
lm wait --item KEN-1 --id "$MINE" --timeout 5 --interval 1
assert_eq "$RC=$OUT" "0=Merge it." "wait returns the answer that names its own ask"
assert_eq "$(jq -r '.re' < "$TMP_ROOT/err")" "$OTHER" "wait hands over the earlier unread answer on stderr"
lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'After the answer.')"
lm inbox --item KEN-1
assert_eq "$RC=$(jq -rs 'map(.kind + " " + .text) | join(",")' <<<"$OUT")" "0=directive After the answer." \
  "inbox does not repeat a waited answer and still hands over the next directive"

# The wait's cursor crosses earlier mail only after handing it over, and
# leaves later mail unread. Compaction keeps these positions logical.
for row in answer:plain directive:plain halt:plain answer:compacted directive:compacted halt:compacted; do
  new_lane "wait_${row/:/_}"
  printf '946684800\n' >"$STUB_CLOCK"
  clock_lm send --item KEN-1 --root "$LANE" --directive --file "$(text old 'Already read.')"
  lm inbox --item KEN-1
  printf '1790870400\n' >"$STUB_CLOCK"
  clock_lm ask --item KEN-1 --file "$(text q 'Selected ask.')"
  WAIT_SELECTED="${OUT#id=}"
  case "${row%%:*}" in
    answer) clock_lm send --item KEN-1 --root "$LANE" --re earlier-ask --file "$(text earlier 'Earlier mail.')" ;;
    directive) clock_lm send --item KEN-1 --root "$LANE" --directive --file "$(text earlier 'Earlier mail.')" ;;
    halt) clock_lm send --item KEN-1 --root "$LANE" --halt --file "$(text earlier 'Earlier mail.')" ;;
  esac
  WAIT_EARLIER="$(jq -rs 'last.id' < "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl")"
  clock_lm send --item KEN-1 --root "$LANE" --re "$WAIT_SELECTED" --file "$(text selected 'Selected answer.')"
  clock_lm send --item KEN-1 --root "$LANE" --directive --file "$(text later 'Later mail.')"
  WAIT_LATER="$(jq -rs 'last.id' < "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl")"
  if [ "${row#*:}" = compacted ]; then
    ORCH_RECORD_RETENTION_DAYS=5 SLACK_THREAD_DAYS=5 \
      clock_lm compact --item KEN-1 --root "$LANE"
    assert_eq "$RC" "0" "$row: compaction completes"
    assert_eq "$(wc -l < "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl" | tr -d ' ')" "3" "$row: compaction removes the earlier read line"
  fi
  lm wait --item KEN-1 --id "$WAIT_SELECTED" --timeout 5 --interval 1
  assert_eq "$RC=$OUT" "0=Selected answer." "$row: stdout holds only the selected answer"
  assert_eq "$(jq -rs 'map(.id) | join(",")' < "$TMP_ROOT/err")" "$WAIT_EARLIER" "$row: stderr holds only the earlier unread envelope"
  assert_eq "$(cat "$LANE/tmp/lane-mail/KEN-1/to-lane.cursor")" "3" "$row: wait advances to the answer's logical line"
  lm wait --item KEN-1 --id "$WAIT_SELECTED" --timeout 5 --interval 1
  assert_eq "$RC=$OUT=$ERR" "0=Selected answer.=" "$row: a restarted wait finds its answer without repeating earlier mail"
  lm inbox --item KEN-1
  assert_eq "$RC=$(jq -rs 'map(.id) | join(",")' <<<"$OUT")" "0=$WAIT_LATER" "$row: later mail stays unread until inbox delivers it"
done

# --timeout is a deadline, not a count of intervals: one shorter than the
# interval must not wait the whole interval out, so the naps sum to the timeout.
new_lane wait_deadline
lm ask --item KEN-1 --file "$(text q 'Deadline?')"
DEADLINE_ID="${OUT#id=}"
clock_lm wait --item KEN-1 --id "$DEADLINE_ID" --timeout 1 --interval 5
assert_eq "$RC=$SLEPT" "124=1" "a timeout shorter than the interval returns at its deadline"

new_lane inbox
lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Hold the PR.')"
lm inbox --item KEN-1
assert_eq "$(jq -r '.kind + " " + .text' <<<"$OUT")" "directive Hold the PR." "inbox hands over an unread directive"
assert_eq "$(cat "$LANE/tmp/lane-mail/KEN-1/to-lane.cursor")" "1" "inbox advances the cursor past what it handed over"
lm inbox --item KEN-1
assert_eq "$RC=$OUT" "0=" "a second inbox re-reads nothing"
lm ask --item KEN-1 --file "$(text q 'Merge now?')"
lm send --item KEN-1 --root "$LANE" --re "${OUT#id=}" --file "$(text a 'Answered.')"
lm inbox --item KEN-1
assert_eq "$RC=$(jq -r '.kind + " " + .text' <<<"$OUT")" "0=answer Answered." "inbox hands over an answer no wait read"
assert_eq "$(cat "$LANE/tmp/lane-mail/KEN-1/to-lane.cursor")" "2" "the cursor passes the answer it handed over"

# A lane inbox reads answers even when no ask's wait runs.
new_lane re_names_ask
lm ask --item KEN-1 --file "$(text q 'Land it?')"
RE_ASK="${OUT#id=}"
lm notice --item KEN-1 --file "$(text n 'ready: KEN-1')"
RE_NOTICE="$(jq -r 'select(.kind == "notice") | .id' < "$LANE/tmp/lane-mail/KEN-1/to-overseer.jsonl")"
# RE_SENT: the send's status and keyed line, and how many answers naming ID
# the lane's to-lane.jsonl then holds.
re_send() { # ID
  local box="$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl" answers=0
  lm send --item KEN-1 --root "$LANE" --re "$1" --file "$(text a 'GO.')" </dev/null
  [ ! -f "$box" ] || answers="$(jq -s --arg re "$1" 'map(select(.kind == "answer" and .re == $re)) | length' < "$box")"
  RE_SENT="$RC=$ERR answers=$answers"
}
while IFS='|' read -r name id want; do
  re_send "$id"
  assert_eq "$RE_SENT" "$want" "send --re to a lane: $name"
done <<ROWS
a lane notice's id receives an answer|$RE_NOTICE|0= answers=1
an unrecorded id receives an answer|1790000000-1-1|0= answers=1
the lane's own ask is answered|$RE_ASK|0= answers=1
ROWS

# A mailbox read before its first line leaves a cursor of one numeric line,
# never an empty file: a reader outside lane-mail, the fleet's state sync,
# takes nothing else. A peek writes the same count. The cursor starts
# absent, or empty as an inbox that created it with no count left it.
# FIRST_CURSOR is the exit status and the cursor's bytes in hex, 300a for `0`
# and its newline, or `absent`.
first_inbox() { # NAME absent|empty [INBOX-FLAG]
  new_lane "$1"
  if [ "$2" = empty ]; then
    mkdir -p "$LANE/tmp/lane-mail/KEN-1"
    : > "$LANE/tmp/lane-mail/KEN-1/to-lane.cursor"
  fi
  lm inbox --item KEN-1 ${3:+"$3"}
  FIRST_CURSOR="$RC=$(od -An -tx1 "$LANE/tmp/lane-mail/KEN-1/to-lane.cursor" 2>/dev/null | tr -d ' \n' || echo absent)"
}
for row in 'first_inbox|absent|' 'first_peek|absent|--peek' 'first_empty|empty|' 'first_empty_peek|empty|--peek'; do
  IFS='|' read -r NAME SEED FLAG <<<"$row"
  first_inbox "$NAME" "$SEED" "$FLAG"
  assert_eq "$FIRST_CURSOR" "0=300a" "a first inbox${FLAG:+ $FLAG} on an empty mailbox with an $SEED cursor leaves a cursor holding 0"
done

# The hook's local inbox read must work before any mailbox or scratch exists.
TMPDIR="$TMP_ROOT/absent-scratch" first_inbox first_peek_without_scratch absent --peek
assert_eq "$FIRST_CURSOR=$(count_line)" '0=300a=count=0' "a first inbox peek succeeds without a scratch directory"

# A peek on a mailbox whose directory takes no write still lists what is
# unread and exits 0: the hooks peek before every tool call, so a peek refused
# on a full disk would refuse the call that frees it. The cursor is empty, or
# absent beside its lock as a plain inbox refused write-failed leaves it, where
# neither the count nor the empty create lands; or it stands at 3 over the one
# line, where the peek's lowering does not land and so prints no notice.
# UNWRITABLE_PEEK is the exit status, the first stderr line, the header count,
# the cursor left and the directive texts printed.
unwritable_peek() { # NAME empty|absent|COUNT
  local box
  new_lane "$1"
  box="$LANE/tmp/lane-mail/KEN-1"
  LANE_MAIL_BIN="$LANE_MAIL" lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Free the disk.')"
  case "$2" in
    absent) ;;
    empty) : > "$box/to-lane.cursor" ;;
    *) printf '%s\n' "$2" > "$box/to-lane.cursor" ;;
  esac
  : > "$box/to-lane.cursor.lock"
  chmod 0555 "$box"
  lm inbox --item KEN-1 --peek
  chmod 0755 "$box"
  UNWRITABLE_PEEK="$RC=$ERR=$(count_line)=$(cat "$box/to-lane.cursor" 2>/dev/null || echo absent)"
  UNWRITABLE_PEEK+="=$(sed -n '/^{/p' <<<"$OUT" | jq -r 'select(.kind == "directive") | .text' | paste -sd, -)"
}
# SEED | UNWRITABLE_PEEK | what the row holds
UNWRITABLE_ROWS=(
  "empty|0==count=1==Free the disk.|a peek over an empty cursor it cannot write still lists the unread directive"
  "absent|0==count=1=absent=Free the disk.|a peek over an absent cursor it cannot write still lists the unread directive"
  "3|0==count=1=3=|a peek whose lowering of a cursor past the lines cannot land exits 0 and prints no notice"
)
for row in "${UNWRITABLE_ROWS[@]}"; do
  IFS='|' read -r SEED want why <<<"$row"
  unwritable_peek "peek_unwritable_$SEED" "$SEED"
  assert_eq "$UNWRITABLE_PEEK" "$want" "$why"
done

# A first peek, then pending: the peek leaves a cursor beside the lock, so
# pending reads a lane that has not read yet rather than a read that missed.
# Where the count cannot land, a directory without write permission leaves
# the empty cursor alone. PEEK_PENDING is pending's exit status, the cursor's bytes in hex
# and the directive pending lists.
peek_pending() { # NAME [UNWRITABLE]
  new_lane "$1"
  LANE_MAIL_BIN="$LANE_MAIL" lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Unread.')"
  if [ -n "${2:-}" ]; then
    : > "$LANE/tmp/lane-mail/KEN-1/to-lane.cursor"
    : > "$LANE/tmp/lane-mail/KEN-1/to-lane.cursor.lock"
    chmod 0555 "$LANE/tmp/lane-mail/KEN-1"
  fi
  lm inbox --item KEN-1 --peek
  [ -z "${2:-}" ] || chmod 0755 "$LANE/tmp/lane-mail/KEN-1"
  lm pending --item KEN-1 --root "$LANE"
  PEEK_PENDING="$RC=$(od -An -tx1 "$LANE/tmp/lane-mail/KEN-1/to-lane.cursor" 2>/dev/null | tr -d ' \n' || echo absent)"
  PEEK_PENDING+="=$(jq -r 'select(.kind == "directive") | .text' <<<"$OUT")"
}
for row in 'peek_pending||300a' 'peek_pending_unwritable|yes|'; do
  IFS='|' read -r NAME SHIM WANT <<<"$row"
  peek_pending "$NAME" "$SHIM"
  assert_eq "$PEEK_PENDING" "0=$WANT=Unread." "a first peek${SHIM:+ whose count cannot land}, then pending, lists the directive as unread"
done

# The receipt a send prints, and the repeat it refuses. A sender reads silence
# as a send that did not land, and a wrapper run twice delivers nothing twice.
new_lane receipt
lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Hold the PR.')"
SENT_ID="${OUT#*id=}"
SENT_ID="${SENT_ID%% *}"
assert_eq "$RC=$OUT" "0=lane-mail: sent item=KEN-1 id=$SENT_ID bytes=12 monitor=none" \
  "send prints one receipt naming the item, the envelope it appended, the text's bytes and that no monitor stands"
assert_eq "$(jq -r '.id' < "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl")" "$SENT_ID" \
  "the receipt's id is the appended envelope's"
lm send --item KEN-2 --root "$LANE" --directive --file "$(text d 'né')"
assert_eq "$RC=${OUT#* bytes=}" "0=3 monitor=none" "the receipt counts the text in bytes, not in characters"

lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Hold the PR.')"
assert_eq "$RC=$ERR=$OUT" "2=lane-mail: duplicate id=$SENT_ID=" \
  "the same text to the same item inside a minute is refused, naming the envelope already there"
assert_eq "$(jq -rs 'length' < "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl")" "1" \
  "and the refusal comes before the append, so the mailbox holds the one copy"
lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Hold it now.')"
assert_eq "$RC=${OUT%% id=*}" "0=lane-mail: sent item=KEN-1" "other text to that item appends as any send does"
lm send --item KEN-3 --root "$LANE" --directive --file "$(text d 'Hold the PR.')"
assert_eq "$RC=${OUT%% id=*}" "0=lane-mail: sent item=KEN-3" "the same text to another item is another message"

# A message longer than one execve argument, which Linux caps at 131072 bytes.
# A diff excerpt, a log tail or a review body reaches this size, so the guard
# takes the envelope through the work directory and no ceiling on an argument
# decides whether a send lands.
new_lane receipt_large
awk 'BEGIN { for (i = 0; i < 4000; i++) printf "the quick brown fox jumps over it\n" }' \
  > "$TMP_ROOT/large.txt"
LARGE_BYTES="$(wc -c < "$TMP_ROOT/large.txt" | tr -d ' ')"
assert_eq "$([ "$LARGE_BYTES" -gt 131072 ] && echo over || echo under)" "over" \
  "the large message really passes the ceiling one argument has"
lm send --item KEN-1 --root "$LANE" --directive --file "$TMP_ROOT/large.txt"
LARGE_ID="${OUT#*id=}"
LARGE_ID="${LARGE_ID%% *}"
assert_eq "$RC=${OUT#* bytes=}" "0=$(( LARGE_BYTES - 1 )) monitor=none" \
  "a message past that ceiling lands, and its receipt counts every byte"
assert_eq "$(jq -r '.id' < "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl")" "$LARGE_ID" \
  "and the mailbox holds the envelope the receipt names"
lm send --item KEN-1 --root "$LANE" --directive --file "$TMP_ROOT/large.txt"
assert_eq "$RC=$ERR" "2=lane-mail: duplicate id=$LARGE_ID" \
  "and the guard judged it, so its retry is refused like any other"

# The judgement is the whole envelope, not its words. A field a reader acts on
# differing makes a message of its own, so a guard reading the text alone would
# swallow an answer to another ask or a halt after a directive of those words.
new_lane receipt_identity
lm ask --item KEN-1 --file "$(text q 'first')"
ASK_A="${OUT#id=}"
lm ask --item KEN-1 --file "$(text q 'second')"
ASK_B="${OUT#id=}"
lm send --item KEN-1 --root "$LANE" --re "$ASK_A" --file "$(text a 'ok')"
lm send --item KEN-1 --root "$LANE" --re "$ASK_B" --file "$(text a 'ok')"
ANSWER_B="${OUT#*id=}"
ANSWER_B="${ANSWER_B%% *}"
assert_eq "$RC=$(jq -rs 'map(.re) | join(",")' < "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl")" \
  "0=$ASK_A,$ASK_B" "the same words answering two asks are two messages, and both land"
lm send --item KEN-1 --root "$LANE" --re "$ASK_B" --file "$(text a 'ok')"
assert_eq "$RC=$ERR" "2=lane-mail: duplicate id=$ANSWER_B" \
  "the same words answering the same ask again is the retry that is refused"
lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Stop.')"
lm send --item KEN-1 --root "$LANE" --halt --file "$(text d 'Stop.')"
assert_eq "$RC=$(jq -rs 'map(select(.text == "Stop.")) | map(.halt // false | tostring) | join(",")' \
  < "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl")" "0=false,true" \
  "a halt after an identical plain directive lands, carrying the flag the halt hook reads"

for route in minute delivery-id; do
  new_lane "reply_$route"
  lm send --item overseer --directive --delivery-id slack:note --file "$(text q 'Reply to the lane.')"
  NOTE_ID="${OUT#*id=}"
  NOTE_ID="${NOTE_ID%% *}"
  BOX="$LANE/tmp/lane-mail/overseer"
  TARGET="$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl"
  ANSWER=(send --item KEN-1 --root "$LANE" --re "$NOTE_ID" --file "$(text a 'Done.')")
  if [ "$route" = delivery-id ]; then ANSWER+=(--delivery-id reply:note); fi
  chmod 600 "$BOX"
  lm "${ANSWER[@]}"
  chmod 700 "$BOX"
  assert_eq "$RC=$ERR" "2=lane-mail: file-unreadable=$BOX" "$route: an unreadable note lookup refuses before delivery"
  assert_eq "$([ -e "$TARGET" ] && echo written || echo absent)" absent "$route: a refused lookup leaves the recipient untouched"
  touch "$BOX/to-overseer.jsonl"
  chmod 400 "$BOX/to-overseer.jsonl"
  lm "${ANSWER[@]}"
  chmod 600 "$BOX/to-overseer.jsonl"
  assert_eq "$RC=${OUT%% id=*}" "2=lane-mail: sent item=KEN-1" "$route: the original receipt survives a journal failure"
  ORIGINAL="${OUT#*id=}"
  ORIGINAL="${ORIGINAL%% *}"
  if [ "$route" = delivery-id ]; then
    REPEATED="delivery-repeated=reply:note id=$ORIGINAL"
  else
    REPEATED="duplicate id=$ORIGINAL"
  fi
  for retry in 1 2; do
    lm "${ANSWER[@]}"
    assert_eq "$RC=$ERR" "2=lane-mail: $REPEATED" "$route: retry $retry names the original receipt"
  done
  assert_eq "$(jq -s -c 'map([.id, has("re_delivery_id")])' <"$TARGET")" "[[\"$ORIGINAL\",false]]" \
    "$route: the recipient keeps one reply with no copied owner delivery id"
  assert_eq "$(jq -cS . "$BOX/to-overseer.jsonl")" "$(jq -cS . "$TARGET")" "$route: the local record holds the exact recipient reply once"
  lm events --item overseer --box to-lane
  assert_eq "$(sed -n '/^{/p' <<<"$OUT" | jq -r '.answered // false')" true "$route: the recovered reply clears the note"
done

# An envelope planted in a lane's mailbox carrying the identity that lane's own
# overseer send writes, so only the field a case is about differs. `from` is
# the repository name, which for a checkout with no kendex.toml and no origin
# is the directory name `new_lane` built it under.
plant_directive() { # ID AT TEXT
  mkdir -p "$LANE/tmp/lane-mail/KEN-1"
  jq -cn --arg id "$1" --arg at "$2" --arg from "overseer:${LANE##*/}" --arg text "$3" \
    '{id: $id, kind: "directive", at: $at, from: $from, text: $text}' \
    >> "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl"
}
stamp() { # SECONDS-FROM-NOW
  jq -rn --argjson t "$(( $(date -u +%s) + $1 ))" '$t | todate'
}

# More than a minute apart is a second message, not a retry. The envelope is
# planted with a stamp two minutes back, so the case costs no wall clock.
OLD_AT="$(stamp -120)"
new_lane receipt_window
plant_directive older "$OLD_AT" 'Hold the PR.'
lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Hold the PR.')"
assert_eq "$RC=${OUT%% id=*}" "0=lane-mail: sent item=KEN-1" \
  "an envelope the mailbox has held for more than a minute is sent again"

# A provider whose clock runs ahead of the sender's stamps a line in the
# future. No send is a retry of a line written after it, so it still lands.
new_lane receipt_future
plant_directive ahead "$(stamp 120)" 'Hold the PR.'
lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Hold the PR.')"
assert_eq "$RC=${OUT%% id=*}" "0=lane-mail: sent item=KEN-1" \
  "an envelope stamped ahead of the sender's clock is no line this send repeats"

# Two copies inside the window: the refusal names the one a retry would sit
# beside, which is the later of them.
new_lane receipt_latest
plant_directive earlier "$(stamp -30)" 'Hold the PR.'
plant_directive later "$(stamp -10)" 'Hold the PR.'
lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Hold the PR.')"
assert_eq "$RC=$ERR" "2=lane-mail: duplicate id=later" \
  "the refusal names the most recent copy, never an older one behind it"

# The cursor moves only past what an inbox hands over. A read that finds
# nothing new leaves the file as it was, and a --receipts read lists the
# cursor no further than the lines it listed. QUIET is whether the second
# inbox left the cursor file's inode alone; CLAMPED the receipts line under a
# cursor planted past the file's end.
cursor_lane() { # NAME
  new_lane "$1"
  LANE_MAIL_BIN="$LANE_MAIL" lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'First.')"
  LANE_MAIL_BIN="${LANE_MAIL_BIN:-$LANE_MAIL}" lm inbox --item KEN-1
  ls -i "$LANE/tmp/lane-mail/KEN-1/to-lane.cursor" > "$TMP_ROOT/inode.before"
  lm inbox --item KEN-1
  QUIET="$(ls -i "$LANE/tmp/lane-mail/KEN-1/to-lane.cursor" | cmp -s - "$TMP_ROOT/inode.before" && echo kept || echo rewritten)"
  printf '5\n' > "$LANE/tmp/lane-mail/KEN-1/to-lane.cursor"
  lm drain --item KEN-1 --root "$LANE" --after 0 --receipts
  CLAMPED="$(grep '^receipts ' <<<"$OUT" | sed 's/ first=.*//')"
}
# A cursor above 0 over a listing of no line: the append-only file was read
# short, so the receipts line says missed rather than clamping to 0.
empty_listing() { # NAME
  new_lane "$1"
  mkdir -p "$LANE/tmp/lane-mail/KEN-1"
  printf '3\n' > "$LANE/tmp/lane-mail/KEN-1/to-lane.cursor"
  lm drain --item KEN-1 --root "$LANE" --after 0 --receipts
  EMPTY_LISTING="$RC=$(grep '^receipts ' <<<"$OUT" | sed 's/ first=.*//')"
}
empty_listing receipts_empty_listing
assert_eq "$EMPTY_LISTING" "0=receipts cursor=missed count=0" \
  "drain --receipts reports a cursor over a listing of no line as missed"
# A lane that read its directive, whose cursor then reads as not there beside
# the lock that read left, as a hosted cursor read that misses once does:
# pending refuses rather than list the directive the lane read as unread.
missed_pending() { # NAME
  new_lane "$1"
  LANE_MAIL_BIN="$LANE_MAIL" lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Read already.')"
  LANE_MAIL_BIN="$LANE_MAIL" lm inbox --item KEN-1
  rm -- "${LANE:?}/tmp/lane-mail/KEN-1/to-lane.cursor"
  lm pending --item KEN-1 --root "$LANE"
  MISSED_PENDING="$RC=$ERR lock=$([ -e "$LANE/tmp/lane-mail/KEN-1/to-lane.cursor.lock" ] && echo kept || echo gone)"
  MISSED_PENDING+=" listed=$(jq -rs 'map(select(.kind == "directive")) | length' <<<"$OUT")"
}
missed_pending pending_missed
assert_eq "$MISSED_PENDING" "2=lane-mail: mail-read-failed=KEN-1 cursor=missed lock=kept listed=0" \
  "pending refuses a cursor read that missed and lists nothing"
cursor_lane inbox_quiet
assert_eq "$QUIET" "kept" "an inbox that hands nothing over leaves the cursor file alone"
assert_eq "$CLAMPED" "receipts cursor=1 count=1" "drain --receipts lists the cursor no further than the lines it read"
lm inbox --item KEN-1 --after 1
assert_eq "$RC=$ERR" "2=lane-mail: option-unknown=--after" "inbox takes no --after: the cursor is its one position"
lm inbox --item KEN-1 --receipts
assert_eq "$RC=$ERR" "2=lane-mail: option-unknown=--receipts" "--receipts is drain's alone"

new_lane receipts_after
BOX="$LANE/tmp/lane-mail/overseer"
mkdir -p "$BOX"
printf '%s\n' '{"kind":"answer","id":"old-reply","re":"answered"}' '{"kind":"notice","id":"new-note"}' > "$BOX/to-overseer.jsonl"
printf '%s\n' '{"kind":"directive","id":"answered"}' '{"kind":"directive","id":"unanswered"}' > "$BOX/to-lane.jsonl"
lm drain --item overseer --after 1 --receipts --check-unseen
assert_eq "$RC=$ERR=$OUT" $'0==count=2 first=old-reply\n{"kind":"notice","id":"new-note","line":2}\nreceipts cursor=0 count=2 first=answered\n2 unanswered ' \
  "the saved count limits outbound output while an older reply still suppresses its receipt"

# An answer the lane read, then a directive: the answer's line is on the
# cursor's scale, so pending lists the directive as unread.
answered_lane() { # NAME
  new_lane "$1"
  LANE_MAIL_BIN="$LANE_MAIL" lm ask --item KEN-1 --file "$(text q 'Merge now?')"
  LANE_MAIL_BIN="$LANE_MAIL" lm send --item KEN-1 --root "$LANE" --re "${OUT#id=}" --file "$(text a 'Merge it.')"
  LANE_MAIL_BIN="$LANE_MAIL" lm inbox --item KEN-1
  LANE_MAIL_BIN="$LANE_MAIL" lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Unread.')"
  lm pending --item KEN-1 --root "$LANE"
  PENDING_DIRECTIVE="$(jq -r 'select(.kind == "directive") | .text' <<<"$OUT")"
}
answered_lane pending_after_answer
assert_eq "$PENDING_DIRECTIVE" "Unread." "pending lists a directive past an answer the lane read"

# The inbox cursor under --peek, --ack and a plain read, one row per sequence.
# cursor_steps runs OPS in a fresh lane, each step a word: d sends a directive
# and h a halt, both carrying their line number as text; cN plants cursor N; p
# peeks; aN acknowledges N; r reads. STEPS records each inbox step: its first
# stderr line, then for p the header count, the cursor and the texts printed,
# for aN the exit and the cursor, for r the texts printed. tN sets the clock
# to epoch N; x compacts and records its exit and counts; e reads the
# surviving directives from the event history, after acknowledgment too.
cursor_steps() { # NAME OPS
  local op line=0 box
  new_lane "$1"
  box="$LANE/tmp/lane-mail/KEN-1"
  STEPS=""
  for op in $2; do
    case "$op" in
      d | h)
        line=$((line + 1))
        LANE_MAIL_BIN="$LANE_MAIL" clock_lm send --item KEN-1 --root "$LANE" \
          "$([ "$op" = h ] && echo --halt || echo --directive)" --file "$(text d "$line")"
        ;;
      t*) printf '%s\n' "${op#t}" >"$STUB_CLOCK" ;;
      x)
        ORCH_RECORD_RETENTION_DAYS=5 SLACK_THREAD_DAYS=5 \
          LANE_MAIL_BIN="$LANE_MAIL" clock_lm compact --item KEN-1 --root "$LANE"
        STEPS+=" x:$RC:$OUT"
        ;;
      e)
        lm events --item KEN-1 --box to-lane
        STEPS+=" e:$RC:$(tail -n +2 <<<"$OUT" | jq -r '"\(.text)=\(.halt // false)"' | paste -sd, -)"
        ;;
      c*) printf '%s\n' "${op#c}" >"$box/to-lane.cursor" ;;
      p)
        lm inbox --item KEN-1 --peek
        STEPS+=" p:$ERR:$(count_line):$(cat "$box/to-lane.cursor"):$(tail -n +2 <<<"$OUT" | jq -r '.text' | paste -sd, -)"
        ;;
      a*)
        lm inbox --item KEN-1 --ack "${op#a}"
        STEPS+=" $op:$ERR:$RC:$(cat "$box/to-lane.cursor")"
        ;;
      r)
        lm inbox --item KEN-1
        STEPS+=" r:$ERR:$(jq -r '.text' <<<"$OUT" | paste -sd, -)"
        ;;
    esac
  done
  STEPS="${STEPS# }"
}
# NAME | OPS | STEPS | what the row holds
CURSOR_ROWS=(
  "plain_ack|d p a1|p::count=1:0:1 a1::0:1|an --ack at the line count moves the cursor and prints no notice"
  "stale_ack|d p d r a1|p::count=1:0:1 r::1,2 a1::0:2|an --ack older than the cursor never moves it back, and one at the line count lowers nothing"
  "over_ack|d a2 d r|a2:lane-mail: ack-clamped=1 asked=2:0:1 r::2|an --ack past the lines present stops at them, so a line that lands later is still handed over"
  "halt_clamp|d h d a5|a5:lane-mail: ack-clamped=1 asked=5:0:1|an --ack past the lines present names the count it acknowledged, the line before an unread halt"
  "compact_halt|t946684800 d d r t1790870400 h d x p a4 r|r::1,2 x:0:compacted item=KEN-1 to-lane=2 to-overseer=0 p::count=4:2:3,4 a4::0:2 r::3,4|after compaction an --ack at the logical count stops before the unread halt"
  "compact_standing_halt|t946684800 d h r t1790870400 x e h t946684801 d r t1790870400 x e|r::1,2 x:0:compacted item=KEN-1 to-lane=1 to-overseer=0 e:0:2=true r::3,4 x:0:compacted item=KEN-1 to-lane=1 to-overseer=0 e:0:3=true,4=false|compaction keeps an acknowledged halt and keeps its later lift when an older halt survives"
  "peek_lowers|d c2 p d p r p|p:lane-mail: cursor-lowered=1 was=2:count=1:1: p::count=2:1:2 r::2 p::count=2:2:|a peek brings a cursor past the lines present down to them before any --ack, so a line that lands later is handed over"
  "ack_lowers|d c3 d a1 r|a1:lane-mail: cursor-lowered=1 was=3:0:1 r::2|an --ack lowers a cursor past the lines present to the count acknowledged, not to a line that landed after the peek"
)
# cursor_control NAME — the row NAME's OPS run under the current mutant.
cursor_control() {
  local row ops
  for row in "${CURSOR_ROWS[@]}"; do
    [ "${row%%|*}" = "$1" ] || continue
    IFS='|' read -r _ ops _ <<<"$row"
    cursor_steps "control_$1" "$ops"
    return 0
  done
  echo "lane-mail.sh: cursor-row=$1 missing" >&2
  exit 1
}
for row in "${CURSOR_ROWS[@]}"; do
  IFS='|' read -r name ops steps why <<<"$row"
  LANE_MAIL_BIN="$LANE_MAIL" cursor_steps "inbox_$name" "$ops"
  assert_eq "$STEPS" "$steps" "$why"
done

new_lane concurrent
for i in 1 2 3 4 5 6 7 8; do
  printf 'parallel %s\n' "$i" > "$TMP_ROOT/p-$i.txt"
  (cd "$LANE" && "$LANE_MAIL" notice --item KEN-1 --file "$TMP_ROOT/p-$i.txt") &
done
wait
BOX="$LANE/tmp/lane-mail/KEN-1"
assert_eq "$(awk 'END { print NR }' < "$BOX/to-overseer.jsonl")" "8" "eight parallel writers leave eight lines"
assert_eq "$(jq -c -R '(fromjson? // empty) | select(type == "object")' < "$BOX/to-overseer.jsonl" | awk 'END { print NR }')" \
  "8" "every line a parallel writer left parses"
lm drain --item KEN-1 --root "$LANE" --after 0
assert_eq "$(count_line)" "count=8" "drain counts every line the parallel writers left"

new_lane partial
lm notice --item KEN-1 --file "$(text n 'whole')"
BOX="$LANE/tmp/lane-mail/KEN-1"
printf '{"id":"half","kind":"notice","at":"t","text":"trunc' >> "$BOX/to-overseer.jsonl"
lm drain --item KEN-1 --root "$LANE" --after 0
assert_eq "$(count_line)" "count=1" "a partial last line is not counted"
assert_eq "$(tail -n +2 <<<"$OUT" | jq -r '.text')" "whole" "a partial last line is left unread"
printf '"}\n' >> "$BOX/to-overseer.jsonl"
lm drain --item KEN-1 --root "$LANE" --after 1
assert_eq "$(tail -n +2 <<<"$OUT" | jq -r '.id')" "half" "the line reads once its writer finishes it"

# A writer killed inside its printf leaves a fragment; the envelope that
# follows must land whole rather than be glued to it.
new_lane interrupted
lm notice --item KEN-1 --file "$(text n 'whole')"
printf '{"id":"half","kind":"notice"' >> "$LANE/tmp/lane-mail/KEN-1/to-overseer.jsonl"
lm ask --item KEN-1 --file "$(text q 'after the fragment')"
lm drain --item KEN-1 --root "$LANE" --after 0
assert_eq "$(tail -n +2 <<<"$OUT" | jq -rs 'map(.text) | join(",")')" "whole,after the fragment" \
  "an envelope appended after an interrupted one is read whole"

# A damaged line at logical line 8 of both files, an envelope at 9, and the
# lane's cursor at 7: each reader that would pass line 8 stops in front of it.
# Line 8 is the damage itself, or a killed writer's fragment that the line 9
# send closes through mailbox_terminate. In the passed world, the overseer's
# mailbox, both boxes' consumers already stand past the damage, as after an
# upgrade over a fragment an older writer closed unmarked: to-lane.cursor at
# 9, and to-overseer.seen at 9 from the Jarvis read. The lane-passed world is
# that mailbox before any Jarvis read: the lane's cursor stands past the damage
# and the overseer's own count does not, so each box's floor is its own count.
WORLD_ITEM=""
damaged_world() { # NAME damaged|damaged-wait|torn|passed|lane-passed
  local box i kind
  new_lane "$1"
  WORLD_ITEM=KEN-1
  case $2 in passed | lane-passed) WORLD_ITEM=overseer ;; esac
  box="$LANE/tmp/lane-mail/$WORLD_ITEM"
  mkdir -p "$box"
  for i in 1 2 3 4 5 6 7; do
    kind=notice
    [ "$2:$i" != damaged-wait:1 ] || kind=ask
    printf '{"id":"n%s","kind":"%s","at":"2026-11-26T00:00:00Z","text":"n%s"}\n' "$i" "$kind" "$i" >> "$box/to-overseer.jsonl"
    printf '{"id":"d%s","kind":"directive","at":"2026-11-26T00:00:00Z","text":"d%s"}\n' "$i" "$i" >> "$box/to-lane.jsonl"
  done
  printf '7\n' > "$box/to-lane.cursor"
  if [ "$2" != torn ]; then
    printf '{"id":"lost","kind":"directive"\n' | tee -a "$box/to-overseer.jsonl" >> "$box/to-lane.jsonl"
    printf '{"id":"n9","kind":"notice","at":"2026-11-26T00:00:00Z","text":"n9"}\n' >> "$box/to-overseer.jsonl"
    printf '{"id":"a9","kind":"answer","re":"n1","at":"2026-11-26T00:00:00Z","text":"a9"}\n' >> "$box/to-lane.jsonl"
    case $2 in passed | lane-passed) printf '9\n' > "$box/to-lane.cursor" ;; esac
    if [ "$2" = passed ]; then
      lm events --item overseer --root "$LANE" --box to-overseer --after 9 --mark-read
      assert_eq "$RC=$(cat "$box/to-overseer.seen")" "0=9" "the passed world's Jarvis read saves its count"
    fi
  else
    printf '{"id":"half","kind":"directive"' | tee -a "$box/to-overseer.jsonl" >> "$box/to-lane.jsonl"
    lm notice --item KEN-1 --file "$(text n9 'n9')"
    lm send --item KEN-1 --root "$LANE" --re n1 --file "$(text a9 'a9')"
  fi
}
# The header a read printed, then the text of each envelope it handed over;
# drain's receipts section is left out.
damaged_shown() {
  jq -R -r 'if startswith("count=") then . elif startswith("{") then fromjson | .text else empty end' <<<"$OUT" |
    tr '\n' ' ' | sed 's/ $//'
}
# COMMAND | WORLD | RC=ERR=SHOWN, @BOX@ naming the mailbox | the cursor after
DAMAGED_ROWS=(
  "events --box to-lane --after 7|damaged|2=lane-mail: envelope-invalid path=@BOX@/to-lane.jsonl line=8=|7"
  "events --box to-overseer --after 7|damaged|2=lane-mail: envelope-invalid path=@BOX@/to-overseer.jsonl line=8=|7"
  "drain --after 7|damaged|2=lane-mail: envelope-invalid path=@BOX@/to-overseer.jsonl line=8=|7"
  "inbox|damaged|2=lane-mail: envelope-invalid path=@BOX@/to-lane.jsonl line=8=|7"
  "inbox --peek|damaged|2=lane-mail: envelope-invalid path=@BOX@/to-lane.jsonl line=8=|7"
  "inbox --ack 9|damaged|2=lane-mail: envelope-invalid path=@BOX@/to-lane.jsonl line=8=|7"
  "wait --id n1 --timeout 1|damaged-wait|2=lane-mail: envelope-invalid path=@BOX@/to-lane.jsonl line=8=|7"
  "events --box to-lane --after 8|damaged|0==count=9 first=d1 a9|7"
  "drain --after 8|damaged|0==count=9 first=n1 n9|7"
  "events --box to-lane --after 7|torn|0==count=9 first=d1 a9|7"
  "drain --after 7|torn|0==count=9 first=n1 n9|7"
  "inbox|torn|0==a9|9"
  "drain --after 0 --receipts|passed|0==count=9 first=n1 n1 n2 n3 n4 n5 n6 n7 n9|9"
  "drain --after 9 --receipts --check-unseen|passed|0==count=9 first=n1|9"
  "events --box to-overseer --after 0|passed|0==count=9 first=n1 n1 n2 n3 n4 n5 n6 n7 n9|9"
  "events --box to-lane --after 0|passed|0==count=9 first=d1 d1 d2 d3 d4 d5 d6 d7 a9|9"
  "drain --after 0|lane-passed|2=lane-mail: envelope-invalid path=@BOX@/to-overseer.jsonl line=8=|9"
  "events --box to-overseer --after 0|lane-passed|2=lane-mail: envelope-invalid path=@BOX@/to-overseer.jsonl line=8=|9"
)
DAMAGED_SERIAL=0
for row in "${DAMAGED_ROWS[@]}"; do
  IFS='|' read -r cmd world want cursor <<<"$row"
  DAMAGED_SERIAL=$((DAMAGED_SERIAL + 1))
  damaged_world "damaged_$DAMAGED_SERIAL" "$world"
  BOX="$LANE/tmp/lane-mail/$WORLD_ITEM"
  read -r -a args <<<"$cmd"
  lm "${args[@]}" --item "$WORLD_ITEM" --root "$LANE"
  assert_eq "$RC=$ERR=$(damaged_shown)" "${want//@BOX@/$BOX}" \
    "$world line 8, $cmd: a read stops in front of damage and reads past a closed fragment"
  assert_eq "$(cat "$BOX/to-lane.cursor")" "$cursor" "$world line 8, $cmd: the cursor moves only past lines read"
done

# The Jarvis mark under --count saves the count its caller names, the count of
# a read taken before later lines landed, below the snapshot's three lines; a
# count past the snapshot is refused and the earlier mark of 1 stands.
# COUNT | RC=ERR=SEEN
MARK_COUNT_ROWS=(
  "2|0==2"
  "4|2=lane-mail: count-invalid=4 count=3=1"
)
for row in "${MARK_COUNT_ROWS[@]}"; do
  IFS='|' read -r count want <<<"$row"
  new_lane "mark_count_$count"
  BOX="$LANE/tmp/lane-mail/overseer"
  mkdir -p "$BOX"
  for i in 1 2 3; do
    printf '{"id":"n%s","kind":"notice","to":"owner","at":"2026-11-26T00:00:00Z","text":"n%s"}\n' "$i" "$i" >> "$BOX/to-overseer.jsonl"
  done
  printf '1\n' > "$BOX/to-overseer.seen"
  lm events --item overseer --root "$LANE" --box to-overseer --after 0 --mark-read --count "$count"
  assert_eq "$RC=$ERR=$(cat "$BOX/to-overseer.seen")" "$want" "--mark-read --count $count saves a named count, never one past the snapshot's"
done

# compact --set-aside is the repair: the damaged lines leave both files with
# their text kept beside them, created private whatever the umask, their
# logical numbers stay, and every reader then reads past them. A compact
# without it moves no reader. Both run on the fixture's own day, so retention
# removes none of its rows.
damaged_world damaged_repair damaged
BOX="$LANE/tmp/lane-mail/KEN-1"
printf '1795651200\n' >"$STUB_CLOCK"
ORCH_RECORD_RETENTION_DAYS=5 SLACK_THREAD_DAYS=5 clock_lm compact --item KEN-1 --root "$LANE"
lm events --item KEN-1 --root "$LANE" --box to-lane --after 7
assert_eq "$RC=$ERR" "2=lane-mail: envelope-invalid path=$BOX/to-lane.jsonl line=8" \
  "a compact without --set-aside leaves the damaged line in front of the reader"
DAMAGED_UMASK="$(umask)"
cp -- "$BOX/to-overseer.jsonl" "$TMP_ROOT/pre-repair-outbox"
umask 022
ORCH_RECORD_RETENTION_DAYS=5 SLACK_THREAD_DAYS=5 clock_lm compact --item KEN-1 --root "$LANE" --set-aside
umask "$DAMAGED_UMASK"
assert_eq "$RC=$OUT=$(grep -c '^lane-mail: set-aside=' "$TMP_ROOT/err")" \
  "0=compacted item=KEN-1 to-lane=0 to-overseer=0 set-aside=2=2" \
  "compact --set-aside counts the lines it set aside and names each file it set them aside in"
for file in to-overseer to-lane; do
  assert_eq "$(jq -c . "$BOX/$file.jsonl.set-aside")" '{"line":8,"text":"{\"id\":\"lost\",\"kind\":\"directive\""}' \
    "the set-aside $file line keeps its logical number and its text"
  assert_eq "$(ls -l -- "$BOX/$file.jsonl.set-aside" | cut -c1-10)" "-rw-------" \
    "the set-aside $file file is readable by its owner alone under umask 022"
done
# A mailbox absent at ROOT, as a hosted lane's is on the control machine,
# holds nothing to repair: the repair refuses rather than answer zero.
lm compact --item KEN-1 --root "$TMP_ROOT/absent-root" --set-aside
assert_eq "$RC=$ERR=$OUT" "2=lane-mail: mailbox-missing=$TMP_ROOT/absent-root/tmp/lane-mail/KEN-1=" \
  "compact --set-aside refuses a mailbox that is not there"
lm events --item KEN-1 --root "$LANE" --box to-lane --after 7
assert_eq "$RC=$ERR=$(damaged_shown)" "0==count=9 first=d1 a9" "events reads past a set-aside line with its numbering kept"
lm drain --item KEN-1 --root "$LANE" --after 7
assert_eq "$RC=$ERR=$(damaged_shown)" "0==count=9 first=n1 n9" "drain reads past a set-aside line with its numbering kept"
lm inbox --item KEN-1
assert_eq "$RC=$ERR=$(damaged_shown)=$(cat "$BOX/to-lane.cursor")" "0==a9=9" "inbox reads past a set-aside line and moves its cursor"

lm drain --item KEN-1 --after 9 --receipts --check-unseen
assert_eq "$RC=$ERR=$(damaged_shown)" "0==count=9 first=n1" "a receipt read at the saved count accepts the repair"
cp -- "$TMP_ROOT/pre-repair-outbox" "$BOX/to-overseer.jsonl"
mv -- "$BOX/to-overseer.jsonl.numbering" "$TMP_ROOT/repaired-numbering"
lm drain --item KEN-1 --after 9 --receipts
assert_eq "$RC=$ERR=$(damaged_shown)" "0==count=9 first=n1" "the restored outbox keeps the first id and logical count"
lm drain --item KEN-1 --after 9 --receipts --check-unseen
assert_eq "$RC=$ERR=$OUT" "2=lane-mail: envelope-invalid path=$BOX/to-overseer.jsonl line=8=" \
  "a receipt read at the saved count refuses the restored damage"

new_lane restart
lm ask --item KEN-1 --file "$(text q 'first')"
FIRST="${OUT#id=}"
lm ask --item KEN-1 --file "$(text q 'second')"
lm drain --item KEN-1 --root "$LANE" --after 0
assert_eq "$(head -n 1 <<<"$OUT")" "count=2 first=$FIRST" "the drain header names the id the mailbox opens with"
SAVED="$(count_line)"
SAVED="${SAVED#count=}"
assert_eq "$SAVED" "2" "the first drain reports the count a receiver saves"
lm ask --item KEN-1 --file "$(text q 'third')"
lm drain --item KEN-1 --root "$LANE" --after "$SAVED"
assert_eq "$(tail -n +2 <<<"$OUT" | jq -rs 'map(.text) | join(",")')" "third" \
  "a drain from the saved cursor loses nothing and duplicates nothing"
lm send --item KEN-1 --root "$LANE" --re "$FIRST" --file "$(text a 'done')"
lm drain --item KEN-1 --root "$LANE" --after 0
assert_eq "$(tail -n +2 <<<"$OUT" | jq -rs 'map(.text) | join(",")')" "second,third" \
  "a drain skips an ask to-lane.jsonl already answers"
lm pending --item KEN-1 --root "$LANE"
assert_eq "$(jq -rs 'map(.text) | join(",")' <<<"$OUT")" "second,third" \
  "pending lists every unanswered ask and no notice"
lm notice --item KEN-1 --file "$(text n 'fyi')"
lm pending --item KEN-1 --root "$LANE"
assert_eq "$(jq -rs 'map(.kind) | unique | join(",")' <<<"$OUT")" "ask" "pending lists asks alone"

# Swapping an ask and a notice changes where a saved cursor falls, even when
# the ask's reply hides it from both drains. Use fixed IDs for the rows
# written by notice, ask and send so the line is the only output difference.
positioned_drains() {
  new_lane drain_positions
  git -C "$LANE" config gc.auto 0
  git -C "$LANE" config maintenance.auto false
  local item box notice ask expected_line positions
  local -a middle
  notice='{"id":"middle","kind":"notice"}'
  ask='{"id":"answered","kind":"ask"}'
  for expected_line in 2 3; do
    item="KEN-$expected_line"
    box="$LANE/tmp/lane-mail/$item"
    middle=("$notice" "$ask")
    if [ "$expected_line" -eq 3 ]; then
      middle=("$ask" "$notice")
    fi
    mkdir -p "$box"
    printf '%s\n' '{"id":"first","kind":"notice"}' "${middle[@]}" '{"id":"open","kind":"ask"}' > "$box/to-overseer.jsonl"
    printf '%s\n' '{"id":"reply","kind":"answer","re":"answered"}' > "$box/to-lane.jsonl"
    lm drain --item "$item" --root "$LANE" --after 0
    positions="$(tail -n +2 <<<"$OUT" | jq -cs 'map([.id, .line])')"
    assert_eq "$RC=$ERR=$positions" "0==[[\"first\",1],[\"middle\",$expected_line],[\"open\",4]]" \
      "a drain preserves the notice at line $expected_line across an answered ask"
  done
}
positioned_drains

# The watch's batch directive records its forwarded rows' kinds and options
# in the envelope, apart from its text. The option on any other send, and
# any other shape, is refused before an append.
new_lane forwarded
FORWARDED='[{"kind":"ask","options":false},{"kind":"notice","options":true}]'
lm send --item overseer --directive --forwarded "$FORWARDED" --file "$(text d 'Batch.')"
assert_eq "$RC $(jq -c '[.kind, .forwarded, .text]' < "$LANE/tmp/lane-mail/overseer/to-lane.jsonl")" \
  "0 [\"directive\",$FORWARDED,\"Batch.\"]" \
  "a batch directive carries its forwarded rows in the envelope and its text alone in text"
while IFS='|' read -r refusal value args; do
  # shellcheck disable=SC2086 # the row's own option words
  lm send $args --forwarded "$value" --file "$(text d 'Batch.')"
  assert_eq "$RC ${ERR%%=*} $(wc -l < "$LANE/tmp/lane-mail/overseer/to-lane.jsonl" | tr -d ' ')" \
    "2 lane-mail: $refusal 1" "--forwarded $value with [$args] is refused $refusal before an append"
done <<'ROWS'
option-unknown|[{"kind":"ask","options":true}]|--item KEN-1 --directive
option-unknown|[{"kind":"ask","options":true}]|--item overseer --data watch
forwarded-invalid|[]|--item overseer --directive
forwarded-invalid|[{"kind":"ask"}]|--item overseer --directive
forwarded-invalid|[{"kind":"ask","options":"yes"}]|--item overseer --directive
forwarded-invalid|[{"kind":"ask","options":true,"text":"Ship?"}]|--item overseer --directive
forwarded-invalid|{"kind":"ask","options":true}|--item overseer --directive
forwarded-invalid|ask|--item overseer --directive
ROWS

# The peer channel: two repositories, each an overseer of its own. `new_lane`
# builds a checkout under TMP_ROOT, so a peer named by its bare name is the
# sibling layout the resolution assumes.
new_lane peer_b
PEER_B="$LANE"
new_lane peer_a
lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Own lane.')"
assert_eq "$(jq -r '.from' < "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl")" "overseer:peer_a" \
  "an overseer's send to its own lane carries the repository it came from"
lm send --item overseer --directive --file "$(text d 'Owner note.')"
assert_eq "$(jq -r '.from' < "$LANE/tmp/lane-mail/overseer/to-lane.jsonl")" "owner" \
  "a send into the overseer's own mailbox is the owner's"
# No hook halts an overseer, and the watch acknowledges this mailbox with
# --ack, which stops short of an unread halt: one would stand for good.
overseer_halt() {
  lm send --item overseer --halt --file "$(text d 'Stop.')"
  HALT_SENT="$RC=$ERR lines=$(wc -l < "$LANE/tmp/lane-mail/overseer/to-lane.jsonl" | tr -d ' ')"
}
overseer_halt
assert_eq "$HALT_SENT" "2=lane-mail: option-conflict=--item=overseer,--halt lines=1" \
  "a halt into the overseer mailbox is refused before any append"

lm peer ask --repo peer_b --file "$(text q 'Do you own KEN-9?')" --options yes,no
PEER_ASK="${OUT#id=}"
assert_eq "$RC=${OUT%%=*}" "0=id" "peer ask prints the id it appended"
assert_eq "$(jq -r '.id + " " + .from + " " + .kind + " " + .text' < "$PEER_B/tmp/lane-mail/overseer/to-lane.jsonl")" \
  "$PEER_ASK overseer:peer_a ask Do you own KEN-9?" \
  "peer ask lands in the peer's overseer mailbox under one id, naming the repository that sent it"
lm pending --item overseer
assert_eq "$(jq -r 'select(.kind == "ask") | .id' <<<"$OUT")" "$PEER_ASK" "the asker's own pending owes the peer's answer"
# The other half of pending: what was sent to this mailbox and not yet read,
# judged by its cursor, so a read takes it off the list.
assert_eq "$(jq -r 'select(.kind == "directive") | .text' <<<"$OUT")" "Owner note." \
  "pending lists a directive the mailbox's cursor has not passed"
clock_lm wait --item overseer --id "$PEER_ASK" --timeout 1 --interval 1
assert_eq "$RC=$ERR=$SLEPT" "124=lane-mail: timeout=$PEER_ASK=1" "wait polls for an unanswered peer ask"

# The peer answers from its own checkout, naming the asker by path.
PEER_A="$LANE"
LANE="$PEER_B"
# An answer joins its ask only through the whole id. A truncated one, the
# epoch an overseer once sent alone, and one never received are refused
# before either append: the asker's mailbox and the answerer's record hold
# what they held.
peer_answer_files() {
  cat -- "$PEER_A/tmp/lane-mail/overseer/to-lane.jsonl"
  printf -- '--\n'
  cat -- "$PEER_B/tmp/lane-mail/overseer/to-overseer.jsonl" 2>/dev/null || printf 'absent\n'
}
for re in "${PEER_ASK%%-*}" 1790000000-1-1; do
  before="$(peer_answer_files)"
  lm peer send --repo "$PEER_A" --re "$re" --file "$(text a 'It is ours.')"
  assert_eq "$RC=$ERR" "2=lane-mail: ref-unknown=$re" "peer send --re $re, no line this overseer received, is refused"
  assert_eq "$(peer_answer_files)" "$before" "the refused peer answer $re lands on neither side"
done
PEER_REPLY="$(text a 'It is ours.')"
PEER_JOURNAL="$PEER_B/tmp/lane-mail/overseer/to-overseer.jsonl"
touch "$PEER_JOURNAL"
chmod 400 "$PEER_JOURNAL"
lm peer send --repo "$PEER_A" --re "$PEER_ASK" --file "$PEER_REPLY"
chmod 600 "$PEER_JOURNAL"
assert_eq "$RC=$(jq -rs 'map(select(.kind == "answer")) | .[0] | .from + " " + .re + " " + .text' \
  < "$PEER_A/tmp/lane-mail/overseer/to-lane.jsonl")" \
  "2=overseer:peer_b $PEER_ASK It is ours." "peer send lands before reporting an unwritable local answer record"
assert_eq "${OUT%% id=*}" "lane-mail: sent item=overseer" "peer send prints the receipt send prints"
PEER_REPLY_ID="${OUT#*id=}"
PEER_REPLY_ID="${PEER_REPLY_ID%% *}"
lm peer send --repo "$PEER_A" --re "$PEER_ASK" --file "$PEER_REPLY"
assert_eq "$RC=$ERR" "2=lane-mail: duplicate id=$PEER_REPLY_ID" "a peer reply retry keeps the original receipt id"
lm peer send --repo "$PEER_A" --re "$PEER_ASK" --file "$PEER_REPLY"
assert_eq "$(jq -r 'select(.kind == "answer") | .id' < "$PEER_A/tmp/lane-mail/overseer/to-lane.jsonl")" "$PEER_REPLY_ID" \
  "a peer reply retry leaves one delivered answer"
assert_eq "$(jq -cS . "$PEER_JOURNAL")" \
  "$(jq -cS 'select(.kind == "answer")' "$PEER_A/tmp/lane-mail/overseer/to-lane.jsonl")" \
  "peer reply retries recover the original delivered answer once"
lm events --item overseer --box to-lane
assert_eq "$(sed -n '/^{/p' <<<"$OUT" | jq -r --arg id "$PEER_ASK" 'select(.id == $id) | .answered // false')" true \
  "the recovered peer answer clears the note in the unread reader"
LANE="$PEER_A"
lm pending --item overseer
assert_eq "$RC=$(jq -c 'select(.kind == "ask")' <<<"$OUT")" "0=" "the answered peer ask is no longer pending"
# The overseer's watch reads its peer answer through inbox.
lm inbox --item overseer
assert_eq "$(jq -rs 'map(.kind) | join(",")' <<<"$OUT")" "directive,answer" \
  "inbox hands the overseer its own note and the peer's answer"
lm wait --item overseer --id "$PEER_ASK" --timeout 5 --interval 1
assert_eq "$RC=$OUT" "0=It is ours." "a restarted wait still finds an answer the inbox read"
lm pending --item overseer
assert_eq "$RC=$OUT" "0=" "a directive the inbox has read is no longer pending"
lm ask --item KEN-1 --file "$(text q 'Lane question.')"
lm send --item KEN-1 --root "$PEER_A" --re "${OUT#id=}" --file "$(text a 'Lane answer.')"
lm inbox --item KEN-1
assert_eq "$RC=$(jq -rs 'map(.kind) | unique | join(",")' <<<"$OUT")" "0=answer,directive" \
  "a lane inbox includes its unread answer"

lm send --item KEN-1 --root "$PEER_B" --directive --file "$(text d 'Not yours.')"
assert_eq "$RC=$ERR" "2=lane-mail: lane-foreign=$PEER_B" \
  "a send into a lane another repository owns is refused"
assert_eq "$([ -e "$PEER_B/tmp/lane-mail/KEN-1/to-lane.jsonl" ] && echo written || echo untouched)" "untouched" \
  "the refused send leaves the foreign lane's mailbox unwritten"
# The overseer mailbox is judged with the lanes: a --root into another
# repository's overseer mailbox is the cross-repository write `peer` owns.
lm send --item overseer --root "$PEER_B" --directive --file "$(text d 'Not yours either.')"
assert_eq "$RC=$ERR" "2=lane-mail: lane-foreign=$PEER_B" \
  "a send into another repository's overseer mailbox is refused"
assert_eq "$(jq -rs 'map(.text) | join(",")' < "$PEER_B/tmp/lane-mail/overseer/to-lane.jsonl")" \
  "Do you own KEN-9?" "the refused overseer send left the peer's mailbox holding only the peer ask"

# An inbound peer ask stays on the receiver's plain pending read, read or not,
# until its `peer send --re` answers it. --to and --due read only the asks this
# overseer sent, so the owner report and relay never see it.
new_lane peer_d
PEER_D="$LANE"
new_lane peer_c
PEER_C="$LANE"
lm peer ask --repo "$PEER_D" --file "$(text q 'Is KEN-7 yours?')"
INBOUND_ASK="${OUT#id=}"
LANE="$PEER_D"
lm inbox --item overseer
LANE="$PEER_C"
lm peer send --repo "$PEER_D" --file "$(text d 'Peer note.')"
LANE="$PEER_D"
lm peer ask --repo "$PEER_C" --file "$(text q 'Own ask.')"
lm pending --item overseer
assert_eq "$RC=$(jq -r '.kind + " " + .text' <<<"$OUT" | tr '\n' '|')" \
  "0=ask Own ask.|ask Is KEN-7 yours?|directive Peer note.|" \
  "pending lists a read inbound peer ask beside the own ask and the unread peer directive"
assert_eq "$(jq -r --arg id "$INBOUND_ASK" 'select(.id == $id) | .at | length > 0' <<<"$OUT")" true \
  "the listed inbound ask carries its id and time"
for row in "--to owner" "--to peer" "--due"; do
  # shellcheck disable=SC2086
  lm pending --item overseer $row
  assert_eq "$RC=$(jq -r --arg id "$INBOUND_ASK" 'select(.id == $id) | .id' <<<"$OUT")" "0=" \
    "pending $row lists no inbound ask"
done
lm peer send --repo "$PEER_C" --re "$INBOUND_ASK" --file "$(text a 'Yes.')"
lm pending --item overseer
assert_eq "$RC=$(jq -r '.kind + " " + .text' <<<"$OUT" | tr '\n' '|')" \
  "0=ask Own ask.|directive Peer note.|" \
  "the answered inbound ask leaves pending; the own ask and the peer directive stay"
LANE="$PEER_A"

# A peer root is its repository's main checkout. A directory that is no
# checkout would open a mailbox no watch reads, and a path inside a peer would
# open a second one beside it.
lm peer send --repo "$TMP_ROOT" --file "$(text d 'Nowhere.')"
assert_eq "$RC=$ERR" "2=lane-mail: repo-unresolved=$TMP_ROOT" \
  "a peer root that is no checkout is refused"
assert_eq "$([ -e "$TMP_ROOT/tmp/lane-mail" ] && echo written || echo untouched)" "untouched" \
  "the refused peer send opened no mailbox under it"
# A peer is another repository. Aimed at the caller's own, `peer ask` would
# put both sides of an exchange in one mailbox. The refusal names the resolved
# root, which mktemp may reach through a link, so the row resolves it too.
new_lane self_target
SELF_ROOT="$(cd "$LANE" && pwd -P)"
lm peer send --repo "$LANE" --file "$(text d 'To myself.')"
assert_eq "$RC=$ERR" "2=lane-mail: repo-self=$SELF_ROOT" \
  "a peer target resolving to the caller's own checkout is refused"
assert_eq "$([ -e "$LANE/tmp/lane-mail" ] && echo written || echo untouched)" "untouched" \
  "and the refused self-target opened no mailbox"
LANE="$PEER_A"

lm peer send --repo "$PEER_B/.agents/skills/orch" --file "$(text d 'Inside the peer.')"
assert_eq "$RC=$(jq -rs 'map(.text) | last' < "$PEER_B/tmp/lane-mail/overseer/to-lane.jsonl")" \
  "0=Inside the peer." "a path inside a peer resolves to that peer's main checkout"

# The repeat rule on the peer side, and the sender field that keeps two
# overseers writing one mailbox from silencing each other.
new_lane peer_c
PEER_C="$LANE"
LANE="$PEER_A"
lm peer send --repo peer_b --file "$(text d 'Both of us.')"
LANE="$PEER_C"
lm peer send --repo peer_b --file "$(text d 'Both of us.')"
PEER_C_SENT="${OUT#*id=}"
PEER_C_SENT="${PEER_C_SENT%% *}"
assert_eq "$RC=$(jq -rs 'map(select(.text == "Both of us.")) | map(.from) | join(",")' \
  < "$PEER_B/tmp/lane-mail/overseer/to-lane.jsonl")" "0=overseer:peer_a,overseer:peer_c" \
  "two overseers writing one mailbox with the same words both land"
lm peer send --repo peer_b --file "$(text d 'Both of us.')"
assert_eq "$RC=$ERR" "2=lane-mail: duplicate id=$PEER_C_SENT" \
  "a peer send repeating its own envelope inside a minute is refused"
lm peer ask --repo peer_b --file "$(text q 'Retry the question?')"
PEER_ASK_ID="${OUT#id=}"
lm peer ask --repo peer_b --file "$(text q 'Retry the question?')"
assert_eq "$RC=$ERR" "2=lane-mail: duplicate id=$PEER_ASK_ID" \
  "a peer ask repeats against the mailbox it joins before recording itself"
assert_eq "$(jq -rs 'map(select(.text == "Both of us.")) | length' \
  < "$PEER_B/tmp/lane-mail/overseer/to-lane.jsonl")" "2" \
  "and the peer's mailbox still holds only the two that landed"

# A peer ask lands in the same mailbox a later peer send is judged against, so
# the kind and the choices an ask carries are what keep the two apart.
lm peer ask --repo peer_b --file "$(text q 'Same words.')" --options a,b
lm peer send --repo peer_b --file "$(text d 'Same words.')"
assert_eq "$RC=$(jq -rs 'map(select(.text == "Same words.")) | map(.kind) | join(",")' \
  < "$PEER_B/tmp/lane-mail/overseer/to-lane.jsonl")" "0=ask,directive" \
  "an ask and a directive of the same words are two messages, and both land"
LANE="$PEER_A"

# The delivered ID still lets the caller wait when the peer holds the ask
# but the caller could not save its own copy.
chmod 000 "$PEER_A/tmp/lane-mail/overseer/to-overseer.jsonl"
lm peer ask --repo peer_b --file "$(text q 'Recorded nowhere?')"
UNRECORDED="$RC=${OUT%%=*}"
UNRECORDED_ID="${OUT#id=}"
chmod 644 "$PEER_A/tmp/lane-mail/overseer/to-overseer.jsonl"
assert_eq "$UNRECORDED" "2=id" "a peer ask whose own record fails still prints the id the peer now holds"
assert_eq "$(jq -rs 'last | [.id, .kind, .text] | join(" ")' < "$PEER_B/tmp/lane-mail/overseer/to-lane.jsonl")" \
  "$UNRECORDED_ID ask Recorded nowhere?" "the peer holds the delivered ask under that ID"
clock_lm wait --item overseer --id "$UNRECORDED_ID" --timeout 1 --interval 1
assert_eq "$RC=$ERR=$OUT=$SLEPT" "124=lane-mail: timeout=$UNRECORDED_ID==1" \
  "the overseer polls for a reply to the delivered ask that could not be recorded locally"

# The repository name is the identity every peer message carries, and TOML
# spells a string two ways. A value in neither spelling falls through to the
# origin URL rather than reaching that identity mangled.
peer_name() { # TOML-VALUE TEXT -> the from the peer received
  printf '[marketplace]\nname = %s\n' "$1" > "$PEER_A/kendex.toml"
  lm peer send --repo peer_b --file "$(text d "$2")"
  rm -f -- "${PEER_A:?}/kendex.toml"
  jq -rs 'map(.from) | last' < "$PEER_B/tmp/lane-mail/overseer/to-lane.jsonl"
}
assert_eq "$(peer_name "'quoted-peer'" 'Literal string.')" "overseer:quoted-peer" \
  "a literal-string name is read as written"
assert_eq "$(peer_name '"basic-peer"' 'Basic string.')" "overseer:basic-peer" \
  "a basic-string name is read as written"
assert_eq "$(peer_name 'bare-peer' 'Neither spelling.')" "overseer:peer_a" \
  "a value in neither spelling falls through rather than arriving mangled"
# A basic string processes escapes and this parse decodes none, so one holding
# a backslash is a value it cannot read. A literal string processes no escapes,
# so the same character there is read as written.
assert_eq "$(peer_name '"peer\u002Da"' 'Escaped basic string.')" "overseer:peer_a" \
  "a basic-string name holding an escape falls through rather than arriving mangled"
assert_eq "$(peer_name "'lit\eral'" 'Literal backslash.')" "overseer:lit-eral" \
  "a literal-string name holding a backslash is read as written"

# Shaped input: every lane option a peer verb does not take, refused under the
# spelling the caller typed rather than dropped.
for row in "--after 5" "--peek" "--ack 1" "--timeout 3" "--interval 2" "--id abc" "--item KEN-1" "--root $PEER_B" "--directive"; do
  # shellcheck disable=SC2086
  lm peer send --repo peer_b $row --file "$(text d 'x')"
  assert_eq "$RC=$ERR" "2=lane-mail: option-unknown=${row%% *}" \
    "peer send refuses ${row%% *}, the spelling the caller typed"
done
lm peer ask --repo peer_b --re some-id --file "$(text q 'x')"
assert_eq "$RC=$ERR" "2=lane-mail: option-unknown=--re" "peer ask refuses --re, which only peer send takes"
lm peer send --repo peer_b --options a,b --file "$(text d 'x')"
assert_eq "$RC=$ERR" "2=lane-mail: option-unknown=--options" "peer send refuses choices, which only peer ask takes"

# With no own root there is nowhere correct for the caller's record or for a
# bare --repo name, so a peer verb refuses before it writes either. The row
# asserts its own premise: a cwd git claims would make it vacuous.
NOGIT="$TMP_ROOT/nogit"
mkdir -p "$NOGIT"
NOGIT_STATE="$(git -C "$NOGIT" rev-parse --show-toplevel 2>/dev/null && echo in-a-repo || echo outside-any-repo)"
LANE="$NOGIT"
lm peer ask --repo "$PEER_B" --file "$(text q 'From nowhere.')"
assert_eq "$NOGIT_STATE=$RC=$ERR" "outside-any-repo=2=lane-mail: root-unresolved=." \
  "a peer verb from outside any checkout is refused"
assert_eq "$([ -e "$NOGIT/tmp" ] && echo written || echo untouched)" "untouched" \
  "and writes no record beside the directory it ran in"
LANE="$PEER_A"

new_lane refusals
lm ask --item ../escape --file "$(text q 'x')"
assert_eq "$RC=$ERR" "2=lane-mail: item-invalid=../escape" "an item outside its alphabet never reaches a path"
lm ask --item KEN-1 --file "$TMP_ROOT/absent.txt"
assert_eq "$RC=$ERR" "2=lane-mail: file-unreadable=$TMP_ROOT/absent.txt resolved=$TMP_ROOT/absent.txt" "an unreadable message file is refused"
lm ask --item KEN-1
assert_eq "$RC=$ERR" "2=lane-mail: option-required=--file" "ask requires its message file"
lm wait --item KEN-1
assert_eq "$RC=$ERR" "2=lane-mail: option-required=--id" "wait requires the ask it waits on"
lm drain --item KEN-1 --root "$LANE"
assert_eq "$RC=$ERR" "2=lane-mail: after-invalid=<unset>" "drain requires the cursor it reads from"
lm send --item KEN-1 --root "$LANE" --re x --directive --file "$(text a 'x')"
assert_eq "$RC=$ERR" "2=lane-mail: option-conflict=--re,--directive" "a send is an answer or a directive, never both"
lm drain --item KEN-1 --host --after 0
assert_eq "$RC=$ERR" "2=lane-mail: option-required=--root" "a hosted read needs the lane's own root"
lm summon --item KEN-1
assert_eq "$RC=$ERR" "2=lane-mail: verb-invalid=summon" "an unknown command is refused"
new_lane unreadable
lm notice --item KEN-1 --file "$(text n 'x')"
chmod 000 "$LANE/tmp/lane-mail/KEN-1/to-overseer.jsonl"
lm drain --item KEN-1 --root "$LANE" --after 0
chmod 644 "$LANE/tmp/lane-mail/KEN-1/to-overseer.jsonl"
assert_eq "$RC=$ERR" "2=lane-mail: file-unreadable=$LANE/tmp/lane-mail/KEN-1/to-overseer.jsonl" \
  "a mailbox that cannot be read is refused, never reported as empty"
# The overseer folder in three states, through each read a watch makes: absent
# and holding only its read marker read empty; a folder the reader cannot
# search is refused, never an empty mailbox, whatever the Python. The store's
# own diagnostic precedes the keyed line, so the row looks for that line.
for row in 'absent|0=count=0 first=' 'marker|0=count=0 first=' 'unsearchable|2=lane-mail: file-unreadable='; do
  IFS='|' read -r state want <<<"$row"
  new_lane "overseer_$state"
  box="$LANE/tmp/lane-mail/overseer"
  [ "$state" = absent ] || { mkdir -p "$box"; printf '0\n' >"$box/to-overseer.seen"; }
  [ "$state" != unsearchable ] || { chmod 000 "$box"; want="$want$box"; }
  for read in 'drain --after 0 --receipts' 'events --box to-overseer --after 0' 'events --box to-lane --after 0'; do
    # shellcheck disable=SC2086
    lm $read --item overseer
    got="$RC=$(head -n 1 <<<"$OUT")"
    [ "$RC" -eq 0 ] || got="$RC=$(grep -Fx -m 1 "lane-mail: file-unreadable=$box" "$TMP_ROOT/err" || true)"
    assert_eq "$got" "$want" "an overseer folder $state reads as the row says through $read"
  done
  [ "$state" != unsearchable ] || chmod 755 "$box"
done

# Every local mailbox component, planted as a symlink or as the wrong kind of
# file, is refused before any verb reads or writes through it. UNSAFE is the
# exit status and keyed line, UNSAFE_PATH the component planted.
unsafe_inbox() { # KIND COMPONENT — relative to tmp/lane-mail, empty for tmp/lane-mail itself
  local mail
  new_lane unsafe
  mail="$LANE/tmp/lane-mail"
  rm -rf -- "${mail:?}" "$TMP_ROOT/away"
  mkdir -p -- "$mail/KEN-1" "$TMP_ROOT/away"
  : > "$TMP_ROOT/away/file"
  UNSAFE_PATH="$mail${2:+/$2}"
  rm -rf -- "${UNSAFE_PATH:?}"
  case "$1:$2" in
    link: | link:KEN-1) ln -s "$TMP_ROOT/away" "$UNSAFE_PATH" ;;
    link:*) ln -s "$TMP_ROOT/away/file" "$UNSAFE_PATH" ;;
    kind:KEN-1) : > "$UNSAFE_PATH" ;;
    kind:*) mkdir -- "$UNSAFE_PATH" ;;
  esac
  lm inbox --item KEN-1 --root "$LANE"
  UNSAFE="$RC=$ERR"
}
for row in link: link:KEN-1 link:KEN-1/to-overseer.jsonl link:KEN-1/to-lane.jsonl link:KEN-1/to-lane.cursor \
  link:KEN-1/to-lane.cursor.lock link:KEN-1/to-lane.watch link:KEN-1/to-lane.jsonl.numbering \
  link:KEN-1/to-overseer.jsonl.numbering kind:KEN-1/to-lane.jsonl.numbering kind:KEN-1 kind:KEN-1/to-lane.jsonl; do
  component="${row#*:}"
  unsafe_inbox "${row%%:*}" "$component"
  assert_eq "$UNSAFE" "2=lane-mail: mailbox-unsafe=$UNSAFE_PATH" \
    "a ${row%%:*} planted at tmp/lane-mail${component:+/$component} is refused before any read or write"
done
# The inverse: tmp itself linked elsewhere, as a worktree setup may make it.
new_lane tmp_linked
mkdir -p -- "$TMP_ROOT/shared-tmp"
ln -s "$TMP_ROOT/shared-tmp" "$LANE/tmp"
lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'Through a linked tmp.')"
lm inbox --item KEN-1 --root "$LANE"
assert_eq "$RC=$(jq -r '.text' <<<"$OUT")" "0=Through a linked tmp." "a tmp directory linked elsewhere still carries the mailbox"

# One spelling per lane, in the two states that decide it. The lane opens its own
# mailbox lower case and the overseer sends to the upper-case name: a send that
# would open the second folder is refused, and a send to a folder already there
# is not, which is how a pair an earlier launcher left is drained and cleared.
# Fields: whether the upper-case folder is planted, the exit and first stderr
# line, the directives that folder then holds, and the row's name. A row plants
# that folder rather than opening it, because opening one is what the tool
# refuses. The count is what the verb decided: a refusal writes none, and a send
# that goes through writes one, into the folder it names rather than the lane's.
if [ "${CASE_SENSITIVE:?}" -eq 1 ]; then
  for row in 'no|2=lane-mail: item-case-variant=KEN-1|0|opening the second spelling is refused' \
    'yes|0=|1|a send to a spelling already there is not refused'; do
    IFS='|' read -r plant want held name <<<"$row"
    new_lane "case_variant_$plant"
    lm notice --item ken-1 --file "$(text lane 'lane side')"
    [ "$plant" = no ] || mkdir -p -- "$LANE/tmp/lane-mail/KEN-1"
    lm send --item KEN-1 --root "$LANE" --directive --file "$(text overseer 'overseer side')"
    COUNT=0
    [ ! -f "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl" ] ||
      COUNT="$(awk 'END { print NR }' < "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl")"
    assert_eq "$RC=$ERR=$COUNT" "$want=$held" "$name"
  done
else
  printf '  skip  the one-spelling rule: this filesystem is case-insensitive, so the second name is the first mailbox\n'
fi

# A command leaves no work directory behind on a host with no flock, which is
# every stock macOS. There file-lock.sh takes a mkdir mutex, and the mutex arm
# arms its own EXIT trap over lane-mail's; the trap the caller re-arms after
# the lock is what still removes the work directory. The PATH below is the
# commands lane-mail names, minus flock, so the mutex arm is the one that runs.
FLOCKLESS_BIN="$TMP_ROOT/no-flock-bin"
mkdir -p "$FLOCKLESS_BIN"
for command_name in bash sh python3 cat tail printf mkdir mv rm rmdir date jq awk sed git \
  tr head sleep cp ln wc sort grep dirname basename touch chmod id uname getent; do
  command_path="$(command -v "$command_name" 2>/dev/null)" || continue
  ln -sfn "$command_path" "$FLOCKLESS_BIN/$command_name"
done
# `mktemp -d` with no template reads TMPDIR on GNU and a shared /tmp on BSD, so
# on macOS the work directory this case counts lands where nothing can count
# it. This one gives that form the template BSD asks for, under the TMPDIR the
# case sets, and passes every other call through. Where the directory goes is
# all it decides; whether it is removed is what the case is about, and the row
# below pins the premise so a platform that moves it says so itself.
FLOCKLESS_MKTEMP="$(command -v mktemp)"
cat > "$FLOCKLESS_BIN/mktemp" <<STUB
#!/bin/sh
if [ "\$#" -eq 1 ] && [ "\$1" = -d ]; then
  exec "$FLOCKLESS_MKTEMP" -d "\${TMPDIR:-/tmp}/tmp.XXXXXXXXXX"
fi
exec "$FLOCKLESS_MKTEMP" "\$@"
STUB
chmod +x "$FLOCKLESS_BIN/mktemp"
FLOCKLESS_PROBE_DIR="$TMP_ROOT/no-flock-probe"
mkdir -p "$FLOCKLESS_PROBE_DIR"
FLOCKLESS_PROBE="$(env TMPDIR="$FLOCKLESS_PROBE_DIR" PATH="$FLOCKLESS_BIN" mktemp -d)"
assert_eq "${FLOCKLESS_PROBE#$FLOCKLESS_PROBE_DIR/}" "${FLOCKLESS_PROBE##*/}" \
  "a work directory lands under the TMPDIR this case counts"
# What one command on that PATH exits with, and how many work directories
# it leaves under a TMPDIR of its own.
flockless_leftovers() { # NAME SCRIPT ARGS...
  local rc=0 dir="$TMP_ROOT/no-flock-tmp-$1"
  shift
  mkdir -p "$dir"
  FLOCKLESS_OUT="$(cd "$LANE" && env TMPDIR="$dir" PATH="$FLOCKLESS_BIN" \
    "$@" 2>"$TMP_ROOT/flockless.err")" || rc=$?
  FLOCKLESS="$rc=$(ls "$dir" | wc -l | tr -d ' ')"
}
new_lane flockless_cleanup
flockless_leftovers real "$LANE_MAIL" notice --item KEN-1 --file "$(text n 'no flock on this host')"
assert_eq "$(env PATH="$FLOCKLESS_BIN" sh -c 'command -v flock >/dev/null 2>&1 && echo present || echo absent')=$FLOCKLESS" \
  "absent=0=0" "a local write where flock is absent leaves no work directory behind"

# A held cursor mutex drives the real lock retry loop to failure. Its naps
# have no bearing on cleanup, so the fixture removes only those naps.
FLOCKLESS_SLEEP="$(command -v sleep)"
rm -- "$FLOCKLESS_BIN/sleep"
cat > "$FLOCKLESS_BIN/sleep" <<STUB
#!/bin/sh
if [ "\$#" -eq 1 ] && [ "\$1" = 0.1 ]; then
  exit 0
fi
exec "$FLOCKLESS_SLEEP" "\$@"
STUB
chmod +x "$FLOCKLESS_BIN/sleep"

for row in wait:success inbox:success wait:failure inbox:failure; do
  CLEANUP_VERB="${row%%:*}"
  CLEANUP_RESULT="${row#*:}"
  CLEANUP_EXPECT=0
  [ "$CLEANUP_RESULT" != failure ] || CLEANUP_EXPECT=2
  for variant in real control; do
    # Successful inbox cleanup already existed; only changed paths mutate.
    [[ "$CLEANUP_VERB:$variant" != inbox:control ]] || continue
    CLEANUP_SCRIPT="$LANE_MAIL"
    if [ "$variant" = control ]; then
      CLEANUP_SCRIPT="$(mutant_scripts "mutants/cleanup-${row/:/-}" lane-mail)/lane-mail" || exit 1
      if [ "$CLEANUP_RESULT" = success ]; then
        mutate_file "$CLEANUP_SCRIPT" $'\n        trap lm_cleanup EXIT\n        lm_cursor_read' \
          $'\n        if false; then trap lm_cleanup EXIT; fi\n        lm_cursor_read'
      else
        CLEANUP_INDENT='    '
        [ "$CLEANUP_VERB" != wait ] || CLEANUP_INDENT='        '
        CLEANUP_OLD=$'\n'"${CLEANUP_INDENT}"'orch_take_lock 9 "$CURSOR.lock" 30 || { trap lm_cleanup EXIT; refuse lock-failed "$CURSOR.lock"; }'
        CLEANUP_NEW=$'\n'"${CLEANUP_INDENT}"'orch_take_lock 9 "$CURSOR.lock" 30 || { if false; then trap lm_cleanup EXIT; fi; refuse lock-failed "$CURSOR.lock"; }'
        mutate_file "$CLEANUP_SCRIPT" "$CLEANUP_OLD" "$CLEANUP_NEW"
      fi
    fi
    new_lane "cleanup_${row/:/_}_$variant"
    lm ask --item KEN-1 --file "$(text cleanup-ask 'Cleanup question')"
    assert_eq "$RC" 0 "$row $variant: the shipped ask succeeds"
    CLEANUP_ASK="${OUT#id=}"
    lm send --item KEN-1 --root "$LANE" --re "$CLEANUP_ASK" --file "$(text cleanup-answer 'Cleanup answer')"
    assert_eq "$RC" 0 "$row $variant: the shipped send answers the ask"
    CLEANUP_MUTEX="$LANE/tmp/lane-mail/KEN-1/to-lane.cursor.lock.d"
    [ "$CLEANUP_RESULT" != failure ] || mkdir "$CLEANUP_MUTEX"
    CLEANUP_ARGS=("$CLEANUP_VERB" --item KEN-1)
    [ "$CLEANUP_VERB" != wait ] || CLEANUP_ARGS+=(--id "$CLEANUP_ASK" --timeout 1 --interval 1)
    flockless_leftovers "${row/:/-}-$variant" "$CLEANUP_SCRIPT" "${CLEANUP_ARGS[@]}"
    if [ "$variant" = real ]; then
      assert_eq "$FLOCKLESS" "$CLEANUP_EXPECT=0" "$row: no-flock cursor locking leaves no work directory" "$TMP_ROOT/flockless.err"
    else
      CLEANUP_ASSERT_RC=0
      (FAIL=0; assert_eq "$FLOCKLESS" "$CLEANUP_EXPECT=0" "$row: no-flock cursor locking leaves no work directory"; \
        [ "$FAIL" -eq 0 ]) >"$TMP_ROOT/cleanup-control.out" || CLEANUP_ASSERT_RC=$?
      assert_eq "$CLEANUP_ASSERT_RC" 1 "$row: removing cleanup makes the leak assertion fail"
      assert_eq "$FLOCKLESS" "$CLEANUP_EXPECT=1" "$row: the control retains a work directory with the same command status"
    fi
    if [ "$CLEANUP_RESULT" = failure ]; then
      assert_file_contains "$TMP_ROOT/flockless.err" "lane-mail: lock-failed=${CLEANUP_MUTEX%.d}" \
        "$row $variant: refusal names the cursor lock"
      if [ -d "$CLEANUP_MUTEX" ]; then
        pass "$row $variant: cleanup preserves another holder's mutex"
      else
        fail "$row $variant: cleanup removed another holder's mutex"
      fi
    else
      if [ "$CLEANUP_VERB" = wait ]; then
        assert_eq "$FLOCKLESS_OUT" 'Cleanup answer' "$row $variant: wait returns the shipped answer"
      else
        assert_eq "$(jq -r '.text' <<<"$FLOCKLESS_OUT")" 'Cleanup answer' "$row: inbox returns the shipped answer"
      fi
      if [ -d "$CLEANUP_MUTEX" ]; then
        fail "$row $variant: the command retained its cursor mutex"
      else
        pass "$row $variant: the command releases its cursor mutex"
      fi
    fi
  done
done

# The remote root exists nowhere on this disk, so a case that silently fell
# back to the local root would read an empty mailbox instead.
new_lane hosted
REMOTE_ROOT=/srv/lane/ken-1
REMOTE_DISK="$TMP_ROOT/remote"
mkdir -p "$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/KEN-1"
# The `.git` file git writes into a linked worktree it registers: the lane's
# worktree stands, so a hosted send may write its mailbox.
printf 'gitdir: /srv/clone/.git/worktrees/ken-1\n' > "$REMOTE_DISK$REMOTE_ROOT/.git"
printf '{"id":"remote-ask","kind":"ask","at":"t","text":"Hosted question"}\n' \
  > "$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/KEN-1/to-overseer.jsonl"
STUB_LOG="$TMP_ROOT/host.log"
: > "$STUB_LOG"
HOST_ENV=()
host_lm() { # ARGS... — HOST_ENV adds stub knobs
  RC=0
  OUT="$(cd "$LANE" && env ORCH_LANE_HOST="$FIXTURE_HOST" LANE_HOST_STUB_LOG="$STUB_LOG" \
    LANE_HOST_STUB_DIR="$REMOTE_DISK" LANE_HOST_STUB_LIB="$REPO_ROOT/skills/mailbox/scripts/lib" \
    ${HOST_ENV[@]+"${HOST_ENV[@]}"} \
    "${LANE_MAIL_BIN:-$LANE_MAIL}" "$@" 2>"$TMP_ROOT/err")" || RC=$?
  ERR="$(head -n 1 "$TMP_ROOT/err")"
  HOST_ENV=()
}

# An append that dies adds nothing: the provider stages the bytes beside the
# target and reaches the file only once they have all arrived.
append_survives() { # sets SURVIVED to the text the remote mailbox still holds
  local box="$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/KEN-5/to-lane.jsonl"
  mkdir -p "${box%/*}"
  printf '{"id":"kept","kind":"directive","at":"t","text":"kept"}\n' > "$box"
  HOST_ENV=(LANE_HOST_STUB_APPEND_FAIL=1)
  host_lm send --item KEN-5 --root "$REMOTE_ROOT" --host --directive --file "$(text d 'new')"
  SURVIVED="$(jq -rs 'map(.text) | join(",")' < "$box" 2>/dev/null)" || SURVIVED=gone
}

# Two writers on one hosted mailbox, each in its OWN checkout, which is what
# two overseers of two repositories are. Nothing on either sender's disk can
# serialize them: a lock one takes at home is a lock the other never opens, so
# the lock the provider takes where the file is, is the only thing keeping both
# lines. The stub delay makes the overlap a fact rather than a hope: it is
# longer than any startup skew between two children of one loop.
race_peer_sends() {
  local n
  mkdir -p "$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/overseer"
  : > "$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/overseer/to-lane.jsonl"
  printf 'first\n' > "$TMP_ROOT/first.txt"
  printf 'second\n' > "$TMP_ROOT/second.txt"
  for n in first second; do
    (cd "$TMP_ROOT/racer_$n" && env ORCH_LANE_HOST="$FIXTURE_HOST" LANE_HOST_STUB_LOG="$STUB_LOG" \
      LANE_HOST_STUB_DIR="$REMOTE_DISK" LANE_HOST_STUB_APPEND_DELAY=1 LANE_HOST_STUB_PUT_DELAY=1 \
      LANE_HOST_STUB_LIB="$REPO_ROOT/skills/mailbox/scripts/lib" \
      OVERSEE_WATCH_STATE_DIR="$TMP_ROOT/racer_$n/state" \
      "$LANE_MAIL" peer send --repo "$REMOTE_ROOT" --host --file "$TMP_ROOT/$n.txt" >/dev/null) &
  done
  wait
  RACED="$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/overseer/to-lane.jsonl"
}

# What the raced file holds: both texts, or `lost`. A write that replaces the
# file instead of appending drops a line, and two writers sharing no lock tear
# each other's bytes so that nothing parses. The lock rules out each, so the
# assertion is the guarantee rather than one of the ways it breaks.
raced_texts() {
  jq -rs 'map(.text) | sort | join(",")' < "$RACED" 2>/dev/null || printf 'lost'
}

# The lock the provider takes, observed without a race, because a race only
# ever samples one interleaving. The holder takes the mailbox's own lock
# through the same orch_take_lock the library calls, so a hosted send cannot
# write while it is held and lands once the holder lets go. LIB is the library
# the fixture appends through, the real one unless the control hands a mutant.
held_hosted_send() { # LIB — sets HELD to the line counts during and after
  local box="$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/overseer/to-lane.jsonl" during send_pid
  mkdir -p -- "${box%/*}"
  : > "$box"
  rm -f -- "${TMP_ROOT:?}/held.taken" "${TMP_ROOT:?}/held.release"
  printf 'while the lock is held\n' > "$TMP_ROOT/held.txt"
  hold_lock "$box" held &
  await_marker "$TMP_ROOT/held.taken" || { HELD="holder-never-took-the-lock"; return 0; }
  (cd "$TMP_ROOT/racer_first" && env ORCH_LANE_HOST="$FIXTURE_HOST" LANE_HOST_STUB_LOG="$STUB_LOG" \
    LANE_HOST_STUB_DIR="$REMOTE_DISK" LANE_HOST_STUB_LIB="$1" \
    OVERSEE_WATCH_STATE_DIR="$TMP_ROOT/racer_first/state" \
    "$LANE_MAIL" peer send --repo "$REMOTE_ROOT" --host --file "$TMP_ROOT/held.txt" >/dev/null 2>&1) &
  send_pid=$!
  sleep 2
  during="$(awk 'END { print NR + 0 }' < "$box")"
  : > "$TMP_ROOT/held.release"
  wait "$send_pid" || true
  wait
  HELD="$during/$(awk 'END { print NR + 0 }' < "$box")"
}

host_lm drain --item KEN-1 --root "$REMOTE_ROOT" --host --after 0
assert_eq "$RC=$(count_line)" "0=count=1" "a hosted drain counts the remote mailbox"
assert_eq "$(tail -n +2 <<<"$OUT" | jq -r '.text')" "Hosted question" "a hosted drain reads the lane's own host"
assert_eq "$(grep -c -- "$REMOTE_ROOT/tmp/lane-mail/KEN-1/to-overseer.jsonl $" "$STUB_LOG")" "1" \
  "the hosted read names the remote path in the transport's call log"
host_lm send --item KEN-1 --root "$REMOTE_ROOT" --host --re remote-ask --file "$(text a 'Hosted answer.')"
assert_eq "$RC" "0" "a hosted send exits 0"
HOSTED_ID="${OUT#*id=}"
HOSTED_ID="${HOSTED_ID%% *}"
assert_eq "$OUT" "lane-mail: sent item=KEN-1 id=$HOSTED_ID bytes=14 monitor=none" \
  "and prints the whole receipt, no monitor standing where the lane's host holds no watch record"
assert_eq "$HOSTED_ID" "$(jq -r '.id' < "$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/KEN-1/to-lane.jsonl")" \
  "whose id is the envelope the transport appended"
assert_eq "$(jq -r '.text' < "$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/KEN-1/to-lane.jsonl")" \
  "Hosted answer." "a hosted send writes through the transport to the remote mailbox"
host_lm drain --item KEN-1 --root "$REMOTE_ROOT" --host --after 0
assert_eq "$(tail -n +2 <<<"$OUT")" "" "a hosted drain skips the ask its hosted answer already answers"
assert_eq "$(grep -c -- "append --item KEN-1" "$STUB_LOG")" "1" "the hosted send crosses lane-host append once"
assert_eq "$(grep -c -- "put --item KEN-1" "$STUB_LOG")" "0" "and never put, which would replace the whole mailbox"

# The provider judges the repeat under the lock on the remote file.
host_lm send --item KEN-1 --root "$REMOTE_ROOT" --host --re remote-ask --file "$(text a 'Hosted answer.')"
assert_eq "$RC=$ERR" "2=lane-mail: duplicate id=$HOSTED_ID" \
  "a hosted repeat is refused against the mailbox its own transport reads"
assert_eq "$(grep -c -- "append --item KEN-1" "$STUB_LOG")" "2" "the second append call judges the repeat without adding a row"

# A fresh watch record on the lane's host is a monitor polling there. The
# sender's own disk holds none, so a receipt judged there reads no monitor.
hosted_live_send() { # sets RC, OUT and LIVE_ID
  local box="$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/LIVE-1" at=""
  rm -rf -- "$box"
  mkdir -p -- "$box"
  at="$(date -u +%s)"
  printf 'at=%s interval=5\n' "$at" > "$box/to-lane.watch"
  host_lm send --item LIVE-1 --root "$REMOTE_ROOT" --host --directive --file "$(text d 'Hosted directive.')"
  LIVE_ID="$(jq -r '.id' < "$box/to-lane.jsonl")"
}
hosted_live_send
assert_eq "$RC=$OUT" "0=lane-mail: sent item=LIVE-1 id=$LIVE_ID bytes=17 monitor=live" \
  "a hosted send reads a fresh watch record on the lane's host as a live monitor"

# A provider that wrote the line and still has something to say, a bell that
# did not ring, says it on stderr with exit 0. The send passes that on whole and
# is otherwise the send it would have been.
# item|the provider's stderr after its append lands
hosted_append_stderr_rows() {
  local provider="$TMP_ROOT/warning-host" row item warning id
  {
    printf '#!%s\n' "$BASH"
    printf 'fixture=%q\n' "$FIXTURE_HOST"
    cat <<'PROVIDER'
"$fixture" "$@" || exit $?
[ "$1" != append ] || [ -z "$APPEND_WARNING" ] || printf '%s\n' "$APPEND_WARNING" >&2
PROVIDER
  } > "$provider"
  chmod +x "$provider"
  for row in \
    'WARNED-1|provider: bell=failed item=WARNED-1'$'\n''the line landed' \
    'QUIET-1|'; do
    item="${row%%|*}" warning="${row#*|}"
    HOST_ENV=(ORCH_LANE_HOST="$provider" APPEND_WARNING="$warning")
    host_lm send --item "$item" --root "$REMOTE_ROOT" --host --directive --file "$(text d 'Ring.')"
    id="$(jq -r '.id' < "$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/$item/to-lane.jsonl")"
    assert_eq "$RC=$OUT" "0=lane-mail: sent item=$item id=$id bytes=5 monitor=none" \
      "$item: a landed hosted send exits 0 with its receipt alone on stdout"
    assert_eq "$(cat "$TMP_ROOT/err"; printf .)" "${warning:+$warning$'\n'}." \
      "$item: its stderr is what the provider printed, and nothing else"
  done
}
hosted_append_stderr_rows

# A send the provider refused prints no receipt, so silence and a landed send
# are never the same screen.
HOST_ENV=(LANE_HOST_STUB_NO_APPEND=1)
host_lm send --item KEN-7 --root "$REMOTE_ROOT" --host --directive --file "$(text d 'never landed')"
assert_eq "$RC=$OUT" "2=" "a hosted send the provider refused prints no receipt"

# A hosted mailbox that cannot be read is one no send can be judged against,
# so the send stops at the read rather than appending an unjudged line. Only
# the watch record's read fails, so the ask the answer names is found and the
# send reaches the monitor read the receipt takes before its append.
HOST_ENV=(LANE_HOST_STUB_CAT_STATUS=1 LANE_HOST_STUB_CAT_PATH="$REMOTE_ROOT/tmp/lane-mail/KEN-1/to-lane.watch")
host_lm send --item KEN-1 --root "$REMOTE_ROOT" --host --re remote-ask --file "$(text a 'Unjudged.')"
assert_eq "$RC=$ERR=$OUT" "2=lane-mail: mail-read-failed=KEN-1=" \
  "a hosted send whose mailbox read failed is refused, with no receipt"
assert_eq "$(jq -rs 'map(select(.text == "Unjudged.")) | length' \
  < "$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/KEN-1/to-lane.jsonl")" "0" \
  "and nothing of it reached the remote mailbox"
assert_eq "$(grep -c -- "append --item KEN-1" "$STUB_LOG")" "2" "and the failed monitor read crossed no further append"

# A provider predating the verb fails it. The send refuses and names the verb;
# reading the mailbox and putting it back is what loses a line, so no write
# falls back to it.
HOST_ENV=(LANE_HOST_STUB_NO_APPEND=1)
host_lm send --item KEN-3 --root "$REMOTE_ROOT" --host --directive --file "$(text d 'no verb here')"
assert_eq "$RC=$ERR" "2=lane-mail: host-append=KEN-3" \
  "a provider without the append verb refuses the hosted send"
assert_eq "$(grep -c -- "put --item KEN-3" "$STUB_LOG")" "0" "and nothing falls back to a put"

# A host out of reach is not a provider declining a write it never saw. The
# send probes it exactly as a read does, so the operator gets the key that says
# to start or relaunch the host, and the state it is in.
HOST_ENV=(LANE_HOST_STUB_STATUS=4)
host_lm send --item KEN-3 --root "$REMOTE_ROOT" --host --directive --file "$(text d 'no host')"
assert_eq "$RC=$ERR" "2=lane-mail: host-unreachable=KEN-3 state=unknown" \
  "a hosted send whose host cannot be reached is refused as unreachable, with its state"

# A hosted send that arrives before the launch creates the lane's worktree
# refuses and writes nothing, so the launch's worktree create finds the item
# path free: a root that is not there on the host, and one standing with no
# `.git`, a path git never registered. The provider's append would make the
# root; a local --root that is not there is refused as root-not-checkout.
# root|state of the root before the send
worktree_absent_rows() {
  local row root before made
  for row in \
    "/srv/lane/ken-8|absent" \
    "/srv/lane/ken-9|unregistered"; do
    IFS='|' read -r root before <<<"$row"
    made="$REMOTE_DISK$root"
    rm -rf -- "$made"
    [ "$before" = absent ] || mkdir -p -- "$made"
    host_lm send --item KEN-8 --root "$root" --host --directive --file "$(text d 'Too early.')"
    assert_eq "$RC=$ERR=$OUT" "2=lane-mail: worktree-absent=KEN-8 root=$root=" \
      "hosted $before root: the send refuses, naming the item and its root"
    assert_eq "$([ -e "$made/tmp" ] || [ -L "$made/tmp" ] && echo written || echo untouched)" untouched \
      "hosted $before root: nothing is made under the lane root"
    [ "$before" != absent ] ||
      assert_eq "$([ -e "$made" ] || [ -L "$made" ] && echo made || echo free)" free \
        "hosted $before root: the item path stays free for the worktree create"
  done
  assert_eq "$(grep -c -- 'append --item KEN-8' "$STUB_LOG" || :)" 0 \
    "no refused hosted send reaches the provider's append"
}
worktree_absent_rows
# A host that answers and a mailbox that is not there yet is an empty read; a
# host that does not answer is refused, since the transport reports one status
# for both and a silent lane is not the safe reading.
host_lm drain --item KEN-2 --root "$REMOTE_ROOT" --host --after 0
assert_eq "$RC=$(count_line)" "0=count=0" "a hosted lane that has not opened its mailbox reads empty"
HOST_ENV=(LANE_HOST_STUB_STATUS=4)
host_lm drain --item KEN-2 --root "$REMOTE_ROOT" --host --after 0
assert_eq "$RC=$ERR" "2=lane-mail: host-unreachable=KEN-2 state=unknown" \
  "a host that cannot be reached is refused, and the refusal names the state it could not act on"

# A call the runtime refused at its per-home bound ran no provider, so it is
# neither an empty mailbox nor a host out of reach: the read refuses
# `host-busy`, exit 69. This suite's own shell holds the one slot of a cap of
# 1, under the start the runtime reads for it. The new HOME moves the slots
# alone: the runtime's binary cache stays this suite's, since a cache under it
# is empty and the wrapper's build lines would lead the refused read's stderr.
BUSY_HOME="$TMP_ROOT/busy-home"
RUNTIME_CACHE="$(. "$REPO_ROOT/skills/agent-runtime/scripts/lib/key.sh" && agent_runtime_cache)"
mkdir -p "$BUSY_HOME/.cache/orch/host-slots/short"
printf 'lstart:%s' "$(LC_ALL=C TZ=UTC ps -o lstart= -p $$)" > "$BUSY_HOME/.cache/orch/host-slots/short/slot.$$.held"
HOST_ENV=(HOME="$BUSY_HOME" AGENT_RUNTIME_CACHE="$RUNTIME_CACHE"
  ORCH_LANE_HOST_SHORT_MAX_CALLS=1 ORCH_LANE_HOST_SHORT_BUSY_WAIT_SECS=0)
host_lm drain --item KEN-1 --root "$REMOTE_ROOT" --host --after 0
rm -f -- "$BUSY_HOME/.cache/orch/host-slots/short/slot.$$.held"
assert_eq "$RC=$ERR=$(grep -c '^orch-runtime: host-busy count=1 cap=1 verb=cat item=KEN-1$' "$TMP_ROOT/err")" \
  "69=lane-mail: host-busy=KEN-1=1" \
  "a hosted read the runtime refused at its bound exits 69, naming the runtime's line" "$TMP_ROOT/err"


# A hosted mailbox directory that is a symlink is refused by the provider behind
# cat, which lane-mail reads as a failed read, never as an empty mailbox.
mkdir -p -- "$TMP_ROOT/away-remote"
ln -s "$TMP_ROOT/away-remote" "$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/KEN-6"
host_lm drain --item KEN-6 --root "$REMOTE_ROOT" --host --after 0
assert_eq "$RC=$ERR=$(grep -c "mailbox-component path=$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/KEN-6\$" "$TMP_ROOT/err")" \
  "2=lane-mail: mail-read-failed=KEN-6=1" "a hosted mailbox directory that is a symlink is refused, never read as empty"

# A read that fails is one of three things, and only the exit code and the
# probe tell them apart.
host_lm drain --item KEN-9 --root "$REMOTE_ROOT" --host --after 0
assert_eq "$RC=$(count_line)" "0=count=0" "a remote file that is not there drains as an empty mailbox"
HOST_ENV=(LANE_HOST_STUB_CAT_STATUS=1)
host_lm drain --item KEN-1 --root "$REMOTE_ROOT" --host --after 0
assert_eq "$RC=$ERR" "2=lane-mail: mail-read-failed=KEN-1" \
  "a read that failed for any other reason is refused, never reported as empty"

# The fixture lists TEST-1 as `hosted`, and a failed touch is what asks.
HOST_ENV=(LANE_HOST_STUB_TOUCH_STATUS=1)
host_lm drain --item TEST-1 --root "$REMOTE_ROOT" --host --after 0
assert_eq "$RC=$ERR" "2=lane-mail: host-unreachable=TEST-1 state=hosted" \
  "an unreachable host's refusal carries the state its provider reports"

# A drain starts with to-lane.jsonl. No prior cat or probe has proved this host.
while IFS='|' read -r label cat_status host_status expected; do
  HOST_ENV=(LANE_HOST_STUB_CAT_STATUS="$cat_status" LANE_HOST_STUB_STATUS="$host_status")
  host_lm drain --item KEN-2 --root "$REMOTE_ROOT" --host --after 0 --receipts
  assert_eq "$RC=$ERR=$OUT" "2=lane-mail: $expected=" \
    "$label refuses before it prints an empty mailbox"
done <<'READ_FAILURES'
read-error|1|0|mail-read-failed=KEN-2
transport-error|255|0|mail-read-failed=KEN-2
all-verbs-exit-2|0|2|host-unreachable=KEN-2 state=unknown
READ_FAILURES

# A successful mailbox read proves a missing numbering sidecar and cursor.
PROOF_BOX="$REMOTE_DISK$REMOTE_ROOT/tmp/lane-mail/PROOF-1"
mkdir -p "$PROOF_BOX"
: > "$PROOF_BOX/to-lane.jsonl"
: > "$STUB_LOG"
HOST_ENV=(LANE_HOST_STUB_TOUCH_STATUS=2)
host_lm drain --item PROOF-1 --root "$REMOTE_ROOT" --host --after 0 --receipts
assert_eq "$RC=$(grep -c '^touch ' "$STUB_LOG" || :)" "0=0" \
  "a successful cat proves later absent files without a touch"

# SSH can fail between the mailbox read and its numbering read. Earlier
# success cannot classify that later transport error as a readable host.
numbering_read_error() {
  : > "$STUB_LOG"
  HOST_ENV=(LANE_HOST_STUB_CAT_STATUS=255
    LANE_HOST_STUB_CAT_PATH="$REMOTE_ROOT/tmp/lane-mail/PROOF-1/to-lane.jsonl.numbering"
    LANE_HOST_STUB_TOUCH_STATUS=1)
  host_lm drain --item PROOF-1 --root "$REMOTE_ROOT" --host --after 0 --receipts
}
numbering_read_error
assert_eq "$RC=$ERR=$OUT" "2=lane-mail: host-unreachable=PROOF-1 state=unknown=" \
  "a transport failure after a successful mailbox read still refuses an unreachable host"
assert_eq "$(grep -c '^touch ' "$STUB_LOG" || :)" "1" \
  "a later numbering read error takes a fresh host probe"

# A transfer that dies partway adds nothing, and the send says so.
new_lane hosted_append
append_survives
assert_eq "$SURVIVED" "kept" "an append that dies partway adds nothing"
assert_eq "$RC=$ERR" "2=lane-mail: host-append=KEN-5" "and the send says the append failed"

# A peer ask records itself only once the peer has it. Both files are
# append-only and pending filters on answered ids alone, so a record written
# before a delivery that refused would owe an answer to a question the peer
# never received, and every retry would add another.
new_lane peer_undelivered
HOST_ENV=(LANE_HOST_STUB_APPEND_FAIL=1)
host_lm peer ask --repo "$REMOTE_ROOT" --host --file "$(text q 'Never delivered?')"
assert_eq "$RC=$ERR" "2=lane-mail: host-append=overseer" "a peer ask whose delivery fails refuses"
lm pending --item overseer
assert_eq "$RC=$OUT" "0=" \
  "and leaves the asker's pending empty rather than owed an answer the peer never saw"

new_lane racer_first
new_lane racer_second
race_peer_sends
assert_eq "$(raced_texts)" "first,second" \
  "two peers on separate checkouts racing on one hosted overseer mailbox both land"

# The lock itself, which a race can only sample: while the mailbox's own lock
# is held, the hosted send writes nothing, and it lands when the hold ends.
held_hosted_send "$REPO_ROOT/skills/mailbox/scripts/lib"
assert_eq "$HELD" "0/1" "a hosted send waits on the mailbox lock and lands when it is free"

# The library's own two outcomes, driven for real: a lock another writer holds,
# and a directory that cannot be written. Three callers read these codes, so
# each is pinned where it is produced. The wait is one second because what is
# under test is which outcome comes back, not how long a caller waits.
new_lane library_codes
LIB_BOX="$LANE/box.jsonl"
: > "$LIB_BOX"
rm -f -- "${TMP_ROOT:?}/libcode.taken" "${TMP_ROOT:?}/libcode.release"
hold_lock "$LIB_BOX" libcode &
LIB_RC=0
if await_marker "$TMP_ROOT/libcode.taken"; then
  ( . "$REPO_ROOT/skills/mailbox/scripts/lib/file-lock.sh"
    . "$REPO_ROOT/skills/mailbox/scripts/lib/mailbox-append.sh"
    mailbox_append_locked "$LIB_BOX" 1 <<<'{"id":"blocked"}' ) 2>/dev/null || LIB_RC=$?
else
  LIB_RC=holder-never-took-the-lock
fi
: > "$TMP_ROOT/libcode.release"
wait
assert_eq "$LIB_RC=$(awk 'END { print NR + 0 }' < "$LIB_BOX")" "3=0" \
  "the library reports 3 for a lock another writer holds, and adds nothing"

mkdir -p -- "$LANE/sealed"
chmod 500 "$LANE/sealed"
LIB_RC=0
( . "$REPO_ROOT/skills/mailbox/scripts/lib/file-lock.sh"
  . "$REPO_ROOT/skills/mailbox/scripts/lib/mailbox-append.sh"
  mailbox_append_locked "$LANE/sealed/box.jsonl" 1 <<<'{"id":"nowhere"}' ) 2>/dev/null || LIB_RC=$?
chmod 700 "$LANE/sealed"
assert_eq "$LIB_RC" "2" "the library reports 2 for a mailbox it could not open"

# mutant NAME OLD NEW — a private lane-mail with OLD, which occurs once,
# replaced by NEW, beside links to the shipped rest; LANE_MAIL_BIN runs it.
mutant() {
  local dir
  dir="$(mutant_scripts "mutants/$1" lane-mail)" || exit 1
  mutate_file "$dir/lane-mail" "$2" "$3"
  LANE_MAIL_BIN="$dir/lane-mail"
}
# Mutate the shared locked reader beside the shipped shell and libraries.
mutant_reader() {
  local dir
  dir="$(mutant_scripts "mutants/$1" lib/lane-mail-store.py)" || exit 1
  mutate_file "$dir/lib/lane-mail-store.py" "$2" "$3"
  LANE_MAIL_BIN="$dir/lane-mail"
}

# A real send --halt must survive an interrupted plain inbox. The first byte
# is the barrier: the unread payload then exceeds the pipe's capacity. Keep
# each killed early-advance control beside repeated unmodified cases.
mutant_reader inbox-before-delivery '    if deliver == "1":' \
  '    if deliver == "1":
        if result["cursor"] is not None:
            put_line(cursor, result["cursor"])'
DELIVERY_MUTANT="$LANE_MAIL_BIN"
DELIVERY_COUNT=yes
[[ -n "${BASHPID:-}" ]] || DELIVERY_COUNT=no
for delivery_mode in term pipe; do
  DELIVERY_STABLE=0
  DELIVERY_KILLED=0
  for delivery_variant in stable-1 stable-2 stable-3 stable-4 stable-5 control \
    stable-6 stable-7 stable-8 stable-9 stable-10; do
    new_lane "delivery_${delivery_mode}_$delivery_variant"
    DELIVERY_SCRIPT="$LANE_MAIL"
    [ "$delivery_variant" != control ] || DELIVERY_SCRIPT="$DELIVERY_MUTANT"
    DELIVERY_RC=0
    python3 "$REPO_ROOT/skills/mailbox/tests/lib/mail-read-cases.py" "$DELIVERY_SCRIPT" \
      "$LANE" "$BASH" "delivery-$delivery_mode" "$DELIVERY_COUNT" \
      >"$TMP_ROOT/delivery.out" 2>"$TMP_ROOT/delivery.err" \
      || DELIVERY_RC=$?
    if [ "$delivery_variant" = control ]; then
      DELIVERY_FAIL_BEFORE="$FAIL"
      assert_eq "$DELIVERY_RC" 1 "$delivery_mode: advancing before delivery kills the interruption assertion" \
        "$TMP_ROOT/delivery.err"
      assert_file_contains "$TMP_ROOT/delivery.err" 'AssertionError: delivery-before-cursor' \
        "$delivery_mode: the control fails at cursor advancement during delivery"
      [ "$FAIL" -ne "$DELIVERY_FAIL_BEFORE" ] || DELIVERY_KILLED=1
    else
      assert_eq "$DELIVERY_RC" 0 "$delivery_mode $delivery_variant: interrupted delivery retains unread halt" \
        "$TMP_ROOT/delivery.err"
      DELIVERY_OUT="$(cat "$TMP_ROOT/delivery.out")"
      assert_eq "${DELIVERY_OUT%% starts=*}" \
        "delivery $delivery_mode: cursor=0 retry_halt=1 delivered_cursor=1 empty_retry=1" \
        "$delivery_mode $delivery_variant: retry and successful delivery preserve cursor semantics"
      [ "$DELIVERY_COUNT" = no ] || assert_le "${DELIVERY_OUT##* starts=}" 8 \
        "$delivery_mode $delivery_variant: plain inbox includes normal root resolution within eight starts"
      printf '%s\n' "$DELIVERY_OUT"
      [ "$DELIVERY_RC" -ne 0 ] || DELIVERY_STABLE=$((DELIVERY_STABLE + 1))
    fi
  done
  printf 'delivery evidence: mode=%s mutation=%s/1 stability=%s/10\n' \
    "$delivery_mode" "$DELIVERY_KILLED" "$DELIVERY_STABLE"
done
unset LANE_MAIL_BIN

# mutant_lib NAME OLD NEW — the same for lib/mailbox-append.sh, a rule
# `scripts/lib` owns that a mutant of lane-mail itself cannot reach. MUTANT_LIB
# is the library for a provider fixture, MUTANT_LIB_BIN the shipped lane-mail
# linked beside it, which sources the mutated library.
mutant_lib() {
  local dir
  dir="$(mutant_scripts "mutants/$1" lib/mailbox-append.sh)" || exit 1
  mutate_file "$dir/lib/mailbox-append.sh" "$2" "$3"
  MUTANT_LIB="$dir/lib"
  MUTANT_LIB_BIN="$dir/lane-mail"
}

mutant first_missing_without_proof \
  'if [ "$rc" -ne 2 ] || [ "$LM_HOST_ANSWERED" -eq 0 ]; then lm_host_answers; fi' \
  'if [ "$rc" -ne 2 ]; then lm_host_answers; fi'
HOST_ENV=(LANE_HOST_STUB_STATUS=2)
host_lm drain --item KEN-2 --root "$REMOTE_ROOT" --host --after 0 --receipts
assert_eq "$RC=$(count_line)" "0=count=0" \
  "control: without the first probe an unreachable host reads as empty"
unset LANE_MAIL_BIN

mutant later_error_without_probe \
  'if [ "$rc" -ne 2 ] || [ "$LM_HOST_ANSWERED" -eq 0 ]; then lm_host_answers; fi' \
  'if [ "$LM_HOST_ANSWERED" -eq 0 ]; then
  if [ "$rc" -ne 2 ] || [ "$LM_HOST_ANSWERED" -eq 0 ]; then lm_host_answers; fi
  fi'
numbering_read_error
assert_eq "$RC=$ERR=$OUT" "2=lane-mail: mail-read-failed=PROOF-1=" \
  "control: skipping a later error probe gives an unreachable host the read-failed key"
assert_eq "$(grep -c '^touch ' "$STUB_LOG" || :)" "0" \
  "control: the later error probe is absent after a successful read"
unset LANE_MAIL_BIN

# The hosted worktree-absent guard removed fails the rows it holds.
worktree_absent_control() {
  local rc=0
  # shellcheck disable=SC2016  # the script's own text, never expanded here.
  mutant worktree-absent-hosted \
    '[ "$LM_FETCH_ABSENT" -eq 0 ] || REFUSE_EXTRA="root=$ROOT" refuse worktree-absent "$ITEM"' ':'
  ( FAIL=0; worktree_absent_rows; [[ "$FAIL" -eq 0 ]] ) >"$TMP_ROOT/worktree-absent-control.out" || rc=$?
  assert_eq "$rc" 1 "control: without the hosted guard the worktree-absent rows fail"
  unset LANE_MAIL_BIN
}
worktree_absent_control

# The overseer answer through the cursor-backed read the watch makes, from
# the start of PEER_A's mailbox: its peek hands the peer's answer over.
overseer_peek_answers() {
  rm -f -- "${PEER_A:?}/tmp/lane-mail/overseer/to-lane.cursor"
  lm inbox --item overseer --peek
  PEEK_ANSWERS="$RC=$(tail -n +2 <<<"$OUT" | jq -rs 'map(select(.kind == "answer")) | length')"
}
LANE="$PEER_A"
LANE_MAIL_BIN="$LANE_MAIL" overseer_peek_answers
assert_eq "$PEEK_ANSWERS" "0=1" "an overseer inbox --peek hands over the peer's answer"

# A mailbox file the lane can read and cannot write: the guard reads it, and
# the append is what fails.
new_lane local_receipt
mkdir -p "$LANE/tmp/lane-mail/KEN-1"
: > "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl"
chmod 444 "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl"
lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'never landed')"
chmod 644 "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl"
LOCAL_SEND="$RC=$ERR=${OUT%% id=*}"
assert_eq "$LOCAL_SEND" "2=lane-mail: write-failed=$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl=" \
  "a local send whose append could not write refuses under its own key first, and prints no receipt"

# The two codes the library returns and the two refusals lane-mail turns them
# into. A library copy returns each code at its first line, so the mapping is
# pinned without waiting out lane-mail's own thirty seconds on a held lock; the
# codes themselves are produced for real earlier in this file.
for row in '3|lock-failed' '2|write-failed'; do
  CODE="${row%%|*}"
  KEY="${row#*|}"
  mutant_lib "returns-$CODE" 'exec 9>>"$1" || return 2' "return $CODE"
  new_lane "decode_$CODE"
  LANE_MAIL_BIN="$MUTANT_LIB_BIN" lm notice --item KEN-1 --root "$LANE" --file "$(text n 'decoded')"
  assert_eq "$RC=$ERR" "2=lane-mail: $KEY=$LANE/tmp/lane-mail/KEN-1/to-overseer.jsonl" \
    "the library's $CODE is refused as $KEY"
done

# The same two codes as the provider reports them. lane-mail's host-append
# refusal sends the operator to the provider's own line for the cause, so what
# that line says is the whole diagnosis: a writer holding the mailbox, or a
# disk it could not write.
for row in '3|lock-timeout' '2|write-failed'; do
  CODE="${row%%|*}"
  WORD="${row#*|}"
  mutant_lib "hosted-returns-$CODE" 'exec 9>>"$1" || return 2' "return $CODE"
  new_lane "hosted_decode_$CODE"
  HOST_ENV=(LANE_HOST_STUB_LIB="$MUTANT_LIB")
  host_lm send --item KEN-4 --root "$REMOTE_ROOT" --host --directive --file "$(text d 'decoded')"
  assert_eq "$RC=$ERR=$(grep -c "append-failed path=.* reason=$WORD\$" "$TMP_ROOT/err")" \
    "2=lane-mail: host-append=KEN-4=1" \
    "a hosted append ending in $CODE reaches the operator as reason=$WORD"
done

# The must-fail controls, one per surface: drain, inbox, pending, wait, send,
# peer send, peer ask, and the library's mailbox_append_locked, which the rows
# above call directly. Each mutant is a private copy of one file beside links
# to the shipped rest (lane-mail resolves its lock library, the transport and
# the checkout judge beside itself), and removes one behaviour.

mutant unchecked-root 'if [ -z "$top" ] || [ "$canonical" != "$top" ]; then' \
  'if false && { [ -z "$top" ] || [ "$canonical" != "$top" ]; }; then'
LANE="$TMP_ROOT/root-lane"
ROOT_ASSERT_RC=0
( FAIL=0; root_subdir; [ "$FAIL" -eq 0 ] ) >"$TMP_ROOT/root-control.out" || ROOT_ASSERT_RC=$?
assert_eq "$ROOT_ASSERT_RC" 1 "control: removing the checkout check fails the same refusal assertions"
assert_eq "$(jq -r '.text' "$LANE/tmp/lane-mail/tmp/lane-mail/KEN-1/to-overseer.jsonl")" 'Which checkout?' \
  "control: the old root behavior writes the question where no overseer reads"

# shellcheck disable=SC2016  # Mutations use literal production text.
mutant checked-reads 'ask | notice | send | resolve | present | peer | peer-receive)' \
  'ask | notice | send | resolve | present | peer | peer-receive | pending | drain | inbox | events | watch | wait)'
LANE="$TMP_ROOT/root-lane"
ROOT_ASSERT_RC=0
( FAIL=0; root_reads; [ "$FAIL" -eq 0 ] ) >"$TMP_ROOT/read-root-control.out" || ROOT_ASSERT_RC=$?
assert_eq "$ROOT_ASSERT_RC" 1 'control: applying checkout validation to reads fails the same read-root assertions'

# shellcheck disable=SC2016  # Mutations use literal production text.
mutant checked-compact 'ask | notice | send | resolve | present | peer | peer-receive)' \
  'ask | notice | send | resolve | present | compact | peer | peer-receive)'
ROOT_ASSERT_RC=0
( FAIL=0; root_compact; [ "$FAIL" -eq 0 ] ) >"$TMP_ROOT/compact-root-control.out" || ROOT_ASSERT_RC=$?
assert_eq "$ROOT_ASSERT_RC" 1 'control: applying checkout validation to compact fails the same outside-Git assertion'

new_lane control_wait_cursor
LANE_MAIL_BIN="$LANE_MAIL" lm ask --item KEN-1 --file "$(text q 'Read once?')"
WAIT_ID="${OUT#id=}"
LANE_MAIL_BIN="$LANE_MAIL" lm send --item KEN-1 --root "$LANE" --re "$WAIT_ID" --file "$(text a 'Once.')"
mutant wait-cursor-frozen '        [ "$SEEN" -ge "$ANSWER_AT" ] || lm_cursor_write "$ANSWER_AT"' '        :'
lm wait --item KEN-1 --id "$WAIT_ID" --timeout 5 --interval 1
assert_eq "$RC=$OUT" "0=Once." "control: the wait still returns its answer with its cursor frozen"
LANE_MAIL_BIN="$LANE_MAIL" lm inbox --item KEN-1
assert_eq "$RC=$(jq -r '.text' <<<"$OUT")" "0=Once." \
  "control: without wait advancing the cursor the inbox repeats its answer"

new_lane control_partial
LANE_MAIL_BIN="$LANE_MAIL" lm notice --item KEN-1 --file "$(text n 'whole')"
LANE_MAIL_BIN="$LANE_MAIL" lm ask --item KEN-1 --file "$(text q 'q')" >/dev/null
printf '{"id":"half","kind":"notice","at":"t","text":"trunc' >> "$LANE/tmp/lane-mail/KEN-1/to-overseer.jsonl"
mutant_reader partial-consumed 'rows = [line + b"\n" for line in raw[:end].split(b"\n")[:-1]]' 'rows = raw.splitlines(keepends=True)'
lm drain --item KEN-1 --root "$LANE" --after 0
assert_eq "$RC=$ERR" "2=lane-mail: envelope-invalid path=$LANE/tmp/lane-mail/KEN-1/to-overseer.jsonl line=3" \
  "control: without the terminated-prefix rule the half-written line is read, as damage"

new_lane control_cursor
LANE_MAIL_BIN="$LANE_MAIL" lm send --item KEN-1 --root "$LANE" --directive --file "$(text d 'twice')"
mutant_reader inbox-cursor-frozen 'os.replace(scratch, path)' 'pass'
lm inbox --item KEN-1
assert_eq "$(jq -r '.text' <<<"$OUT")" "twice" "control: the frozen-cursor mutant still hands the line over once"
lm inbox --item KEN-1
assert_eq "$(jq -r '.text' <<<"$OUT")" "twice" \
  "control: without the cursor advance a second inbox hands the same line over again"

mutant_reader ack-unclamped '([($in.ack // $in.lane.count), $in.lane.count] | min)' '($in.ack // $in.lane.count)'
cursor_control over_ack
assert_eq "$STEPS" "a2:lane-mail: ack-clamped=2 asked=2:0:2 r::" \
  "control: without the line-count clamp an --ack past the lines present hides the line that lands later"

mutant_reader ack-notice-early 'clamped: (if $in.ack != null and $in.ack > $in.lane.count then $ack else null end)' 'clamped: (if $in.ack != null and $in.ack > $in.lane.count then $in.lane.count else null end)'
cursor_control halt_clamp
assert_eq "$STEPS" "a5:lane-mail: ack-clamped=3 asked=5:0:1" \
  "control: a notice taking the line count names a count the halt clamp did not acknowledge"

mutant_reader ack-physical-halt '{line: $box.numbers[$i], envelope: .}' '{line: $box.numbers[$i], physical: ($i + 1), envelope: .}'
mutate_file "${LANE_MAIL_BIN%/*}/lib/lane-mail-store.py" 'select(.line > $in.seen and .envelope.halt == true) | .line - 1] | first)' 'select(.physical > $in.seen and .envelope.halt == true) | .physical - 1] | first)'
cursor_control compact_halt
assert_eq "$STEPS" "r::1,2 x:0:compacted item=KEN-1 to-lane=2 to-overseer=0 p::count=4:2:3,4 a4::0:4 r::" \
  "control: physical halt positions let --ack consume a compacted unread halt"

mutant_reader peek-kept-high 'elif $in.peek then if $in.seen > $in.lane.count then $in.lane.count else null end' 'elif $in.peek then null'
mutate_file "${LANE_MAIL_BIN%/*}/lib/lane-mail-store.py" 'lowered: (if ($in.peek or $in.ack != null) and $in.seen > $in.lane.count then $ack else null end)' 'lowered: null'
cursor_control peek_lowers
assert_eq "$STEPS" "p::count=1:2: p::count=2:2: r:: p::count=2:2:" \
  "control: without the peek's lowering a cursor past the lines present hides the line that lands later"

mutant_reader ack-kept-high 'if $in.seen > $in.lane.count or $ack > $in.seen then $ack else null end' 'if $ack > $in.seen then $ack else null end'
mutate_file "${LANE_MAIL_BIN%/*}/lib/lane-mail-store.py" 'lowered: (if ($in.peek or $in.ack != null) and $in.seen > $in.lane.count then $ack else null end)' 'lowered: null'
cursor_control ack_lowers
assert_eq "$STEPS" "a1::0:3 r::" \
  "control: without the --ack's lowering a cursor past the lines present hides the line that lands later"

mutant_reader ack-lowered-to-count 'lowered: (if ($in.peek or $in.ack != null) and $in.seen > $in.lane.count then $ack else null end)' 'lowered: (if ($in.peek or $in.ack != null) and $in.seen > $in.lane.count then $in.lane.count else null end)'
mutate_file "${LANE_MAIL_BIN%/*}/lib/lane-mail-store.py" 'if $in.seen > $in.lane.count or $ack > $in.seen then $ack else null end' 'if $in.seen > $in.lane.count then $in.lane.count elif $ack > $in.seen then $ack else null end'
cursor_control ack_lowers
assert_eq "$STEPS" "a1:lane-mail: cursor-lowered=2 was=3:0:2 r::" \
  "control: an --ack lowering to the line count marks read a line that landed after the peek"

mutant_reader ack-notice-at-count 'clamped: (if $in.ack != null and $in.ack > $in.lane.count then $ack else null end)' 'clamped: (if $in.ack != null and $in.ack >= $in.lane.count then $ack else null end)'
cursor_control plain_ack
assert_eq "$STEPS" "p::count=1:0:1 a1:lane-mail: ack-clamped=1 asked=1:0:1" \
  "control: a notice at an --ack equal to the line count names a clamp that did not happen"

mutant_reader peek-lower-refuses 'if peek != "1":
                print(f"error\x1fwrite-failed\x1f{cursor}\x1f")
                return
            lowered = None' 'raise SystemExit(2)'
unwritable_peek control_peek_unwritable_high 3
assert_eq "$UNWRITABLE_PEEK" "2===3=" \
  "control: a peek whose lowering refuses where it cannot land exits 2, and the hooks refuse every tool call"
LANE_MAIL_BIN=""

mutant_reader directives-alone 'elif $in.directives then [$lane[] | select(.line > $seen and .envelope.kind == "directive"' 'elif $in.directives then [$lane | map(select(.envelope.kind == "directive")) | to_entries[] | select(.key + 1 > $seen) | .value | select(true'
answered_lane control_pending_answer
assert_eq "$PENDING_DIRECTIVE" "" "control: directive lines numbered alone drop an unread directive from pending"

new_lane control_deadline
LANE_MAIL_BIN="$LANE_MAIL" lm ask --item KEN-1 --file "$(text q 'Deadline?')"
OVERSHOOT_ID="${OUT#id=}"
mutant interval-overshoots '[ "$LEFT" -ge "$NAP" ] || NAP="$LEFT"' ':'
clock_lm wait --item KEN-1 --id "$OVERSHOOT_ID" --timeout 1 --interval 5
assert_eq "$RC=$SLEPT" "124=5" "control: without the cap the wait sleeps the whole interval past its deadline"

mutant unowned-send '    { [ -n "$LANE_ROOT" ] && [ "$LANE_ROOT" = "$OWN_ROOT" ]; } || refuse lane-foreign "$1"' '    :'
LANE="$PEER_A"
lm send --item KEN-1 --root "$PEER_B" --directive --file "$(text d 'Not yours.')"
assert_eq "$RC=$(jq -r '.text' < "$PEER_B/tmp/lane-mail/KEN-1/to-lane.jsonl")" "0=Not yours." \
  "control: without the ownership rule the same send writes the foreign lane"

new_lane control_inbox_answer
LANE_MAIL_BIN="$LANE_MAIL" lm notice --item KEN-1 --file "$(text n 'ready: KEN-1')"
RE_NOTICE="$(jq -r '.id' < "$LANE/tmp/lane-mail/KEN-1/to-overseer.jsonl")"
LANE_MAIL_BIN="$LANE_MAIL" lm send --item KEN-1 --root "$LANE" --re "$RE_NOTICE" --file "$(text a 'GO.')"
mutant_reader inbox-drops-answer '+ [$lane[] | select(.line > $in.seen)' '+ [$lane[] | select(.line > $in.seen and .envelope.kind != "answer")'
lm inbox --item KEN-1
assert_eq "$RC=$OUT" "0=" \
  "control: excluding answers from inbox loses the answer to a notice"

mutant self-allowed '[ "$ROOT" != "$OWN_ROOT" ] || refuse repo-self "$ROOT"' ':'
new_lane control_self_target
lm peer send --repo "$LANE" --file "$(text d 'To myself.')"
assert_eq "$RC=$(jq -r '.text' < "$LANE/tmp/lane-mail/overseer/to-lane.jsonl")" "0=To myself." \
  "control: without the self-target rule a caller writes its own overseer mailbox as a peer"

# lane-mail prints the id at two sites, so this substitution is scoped to the
# peer ask's record block and asserted by the count it leaves: one of two.
RECORD_FIRST="$(mutant_scripts mutants/record-first lane-mail)/lane-mail" || exit 1
assert_eq "$(grep -c -F "printf 'id=%s" "$RECORD_FIRST")" "2" "control finds the two id prints in lane-mail"
sed -i.bak '/PEER_VERB" = ask/,/^    fi$/ s@^      printf @      : @' "$RECORD_FIRST"
assert_eq "$(grep -c -F "printf 'id=%s" "$RECORD_FIRST")" "1" "control removed the peer ask's id print alone"
LANE="$PEER_A"
chmod 000 "$PEER_A/tmp/lane-mail/overseer/to-overseer.jsonl"
LANE_MAIL_BIN="$RECORD_FIRST" lm peer ask --repo peer_b --file "$(text q 'No id?')"
RECORD_FIRST_OUT="$RC=$OUT"
chmod 644 "$PEER_A/tmp/lane-mail/overseer/to-overseer.jsonl"
assert_eq "$RECORD_FIRST_OUT" "2=" \
  "control: with the id behind the record a delivered ask leaves the caller nothing to wait on"
LANE_MAIL_BIN=""

# One overseer can ask two repositories the same question. Its own records
# track delivered ids, not whether the second recipient repeats the first.
mutant guarded-bookkeeping 'lm_append_local "$TO_OVERSEER" "$LINE" :' 'lm_append_local "$TO_OVERSEER" "$LINE"'
CROSS_PEER_MUTANT="$LANE_MAIL_BIN"
for row in original control; do
  new_lane "${row}_cross_peer"
  LANE_MAIL_BIN="$LANE_MAIL"
  [ "$row" != control ] || LANE_MAIL_BIN="$CROSS_PEER_MUTANT"
  IDS=""; CODES=""
  for peer in "$PEER_B" "$PEER_C"; do
    lm peer ask --repo "$peer" --file "$(text q 'Who owns this work?')"
    IDS="${IDS:+$IDS }${OUT#id=}"
    CODES="${CODES:+$CODES }$RC"
    assert_eq "${OUT#id=}" "$(jq -rs 'last.id' < "$peer/tmp/lane-mail/overseer/to-lane.jsonl")" \
      "$row: each peer receives its ask under the printed id"
  done
  lm pending --item overseer --to peer
  PENDING_IDS="$(jq -rs 'map(.id) | join(" ")' <<<"$OUT")"
  if [ "$row" = original ]; then
    assert_eq "$CODES" "0 0" "identical asks to two peers both return success"
    assert_eq "$RC=$PENDING_IDS" "0=$IDS" "both delivered peer asks remain pending"
  else
    assert_eq "$CODES" "0 2" "control: judging bookkeeping refuses the second delivered ask"
    assert_eq "$RC=$PENDING_IDS" "0=${IDS%% *}" "control: the second delivered ask is absent from pending"
  fi
done
LANE_MAIL_BIN=""

mutant_lib unlocked 'if ! orch_take_lock 9 "$1" "$2"; then' 'if false; then'
held_hosted_send "$MUTANT_LIB"
assert_eq "$HELD" "1/1" \
  "control: without the lock the hosted send writes while another writer holds it"

# Compaction archives on this host, and prune later removes its state folder.
# The archive cannot sit in that folder even when the mailbox is elsewhere.
new_lane unsafe_archive
printf '946684800\n' > "$STUB_CLOCK"
clock_lm send --item KEN-1 --root "$LANE" --directive --file "$(text old 'Keep these bytes.')"
lm inbox --item KEN-1
before="$(cat "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl")"
printf '1790870400\n' > "$STUB_CLOCK"
ORCH_STATE_DIR="$TMP_ROOT/retention-state" ORCH_ARCHIVE_ROOT="$TMP_ROOT/retention-state/archives" \
  ORCH_RECORD_RETENTION_DAYS=5 SLACK_THREAD_DAYS=5 clock_lm compact --item KEN-1 --root "$LANE"
assert_eq "$RC $ERR overlap=$(grep -c '^orch-runtime: archive-root-overlap ' "$TMP_ROOT/err" || :)" \
  "2 lane-mail: archive-failed=$LANE/tmp/lane-mail/KEN-1 overlap=1" \
  'compaction refuses an archive inside the configured state folder, with the runtime'\''s refusal as its cause'
assert_eq "$(cat "$LANE/tmp/lane-mail/KEN-1/to-lane.jsonl")" "$before" \
  'a refused compaction archive keeps the expired message bytes'

# The count label on a worker's own engine terminal. The stand-in for the
# engine's program logs each call with the mailbox lines and the mutex it saw,
# and prints on both streams what must reach neither.
LABEL_SOCKET="$TMP_ROOT/hc.sock"
mkdir -p "$TMP_ROOT/label-hc" "$TMP_ROOT/label-core" "$TMP_ROOT/label-none" "$TMP_ROOT/label-uutils"
cat >"$TMP_ROOT/label-hc/hc" <<'HC'
#!/usr/bin/env bash
echo label-noise
echo label-noise >&2
box="$PWD/tmp/lane-mail/KEN-1/to-overseer.jsonl"
seen="lines=$(awk 'END { print NR }' "$box") mutex=$([ -d "$box.d" ] && echo 1 || echo 0)"
case "$LABEL_MODE" in
  fail) exit 1 ;;
  hang*)
    perl -MFcntl=:flock -e '$SIG{TERM} = "IGNORE"; open(F, ">>", $ARGV[0]) or die; flock(F, LOCK_EX) or die; syswrite(F, "held\n"); sleep 30' "$LABEL_LOG/alive" &
    wait ;;
  # The first caller lets a later one pass it, where no lock stops that one.
  yield)
    if mkdir "$LABEL_LOG/first" 2>/dev/null; then
      for ((turn = 0; turn < ${LABEL_TURNS:-6}; turn++)); do
        [ ! -s "$LABEL_LOG/calls" ] || break
        sleep 0.05
      done
    fi ;;
esac
printf '%s %s %s\n' "$HC_SOCKET" "$*" "$seen" >>"$LABEL_LOG/calls"
HC
chmod +x "$TMP_ROOT/label-hc/hc"
cp "$TMP_ROOT/label-hc/hc" "$TMP_ROOT/label-core/herdr-core"
# `timeout -s KILL LIMIT COMMAND...` as uutils coreutils runs it: it leads a
# group of its own, and at the limit it kills the command alone.
cat >"$TMP_ROOT/label-uutils/timeout" <<'TIMEOUT'
#!/usr/bin/env python3
import os, subprocess, sys
os.setpgid(0, 0)
command = subprocess.Popen(sys.argv[4:], close_fds=False)
try:
    sys.exit(command.wait(float(sys.argv[3])))
except subprocess.TimeoutExpired:
    command.kill()
    sys.exit(124)
TIMEOUT
chmod +x "$TMP_ROOT/label-uutils/timeout"
# The file a bound socket leaves; no server stays behind it.
(cd "$TMP_ROOT" && python3 -c 'import socket; socket.socket(socket.AF_UNIX).bind("hc.sock")')
# No engine program of the machine that runs the suite is ever reached.
LABEL_PATH=""
while IFS= read -r -d : dir; do
  [ -e "$dir/hc" ] || [ -e "$dir/herdr-core" ] || LABEL_PATH="$LABEL_PATH:$dir"
done <<<"$PATH:"

# A worker that runs the suite passes its own folder on, and `unset` on the
# local below would only uncover it.
unset KENDEX_LANE_ORIGIN
labelled() { # ARGS... - lm in an engine terminal, as the lane's own worker
  local -x KENDEX_LANE_ORIGIN="${LABEL_ORIGIN-$LANE}"
  [ -n "$KENDEX_LANE_ORIGIN" ] || unset KENDEX_LANE_ORIGIN
  HC_TERMINAL_ID="${LABEL_ID-t7}" HC_TERMINAL_SOCKET="${LABEL_AT-$LABEL_SOCKET}" TMUX_PANE="${LABEL_PANE-}" \
    LANE_MAIL_BIN="${LANE_MAIL_BIN:-$LANE/.agents/skills/mailbox/scripts/lane-mail}" \
    PATH="${LABEL_BIN:-$TMP_ROOT/label-hc}$LABEL_PATH" lm "$@"
}
export LABEL_LOG="" LABEL_MODE=ok
label_lane() { # NAME [SKILLS_DIR]
  new_lane "$1"
  rm -- "$LANE/.agents/skills/mailbox/scripts"
  if [ "${2:-}" != none ]; then
    local installed="$LANE/${2:-.agents/skills}/mailbox"
    mkdir -p "$installed"
    cp -R "$REPO_ROOT/.agents/skills/mailbox/." "$installed"
  fi
  LABEL_LOG="$TMP_ROOT/$1-label"
  mkdir "$LABEL_LOG"
  : >"$LABEL_LOG/calls"
}
label_calls() { sed "s|^$LABEL_SOCKET ||" "$LABEL_LOG/calls"; }
label_last() { sed -n 's/.* mail-out=\([0-9]*\) .*/count=\1/p' "$LABEL_LOG/calls" | tail -n 1; }
label_note() { text "label-$1" "Label message $1."; }
label_clock() { python3 -c 'import time; print(int(time.time() * 1000))'; }

for first in inbox 'inbox --peek'; do
  label_lane "label-first-${first##* }"
  # shellcheck disable=SC2086 # the row is a verb and its option.
  labelled $first --item KEN-1
  assert_eq "$RC=$(label_calls)" '0=label t7 mail-out=0 lines=0 mutex=0' \
    "$first: a worker that has written nothing has a zero label from its first read"
  labelled inbox --item KEN-1
  labelled inbox --peek --item KEN-1
  assert_eq "$(label_calls)" 'label t7 mail-out=0 lines=0 mutex=0' "$first: later reads set no label"
done
labelled notice --item KEN-1 --file "$(label_note 1)"
labelled ask --item KEN-1 --file "$(label_note 2)"
labelled ask --item KEN-1 --delivery-id label-key --file "$(label_note 3)"
labelled ask --item KEN-1 --delivery-id label-key --file "$(label_note 3)"
assert_eq "$RC=$(label_calls)" "2=label t7 mail-out=0 lines=0 mutex=0
label t7 mail-out=1 lines=1 mutex=0
label t7 mail-out=2 lines=2 mutex=0
label t7 mail-out=3 lines=3 mutex=0" 'each written message is labelled after its line, and a refused repeat is not'
label_lane label-read-late
lm notice --item KEN-1 --file "$(label_note 1)"
labelled inbox --item KEN-1
assert_eq "$(label_calls)" 'label t7 mail-out=1 lines=1 mutex=0' 'a first read labels the messages already written'
label_lane label-core-program
LABEL_BIN="$TMP_ROOT/label-core" labelled notice --item KEN-1 --file "$(label_note 1)"
assert_eq "$(label_calls)" 'label t7 mail-out=1 lines=1 mutex=0' 'herdr-core sets the label where hc is absent'

# Where flock is absent the mutex directory carries the same hold.
for verb in notice inbox; do
  label_lane "label-mutex-$verb"
  mutate_file "$LANE/.agents/skills/mailbox/scripts/lib/file-lock.sh" \
    'if command -v flock >/dev/null 2>&1; then' 'if false; then'
  args=()
  [ "$verb" = inbox ] || args=(--file "$(label_note 1)")
  labelled "$verb" --item KEN-1 ${args[@]+"${args[@]}"}
  assert_eq "$RC=$(sed 's/.* //' "$LABEL_LOG/calls")=$(find "$LANE/tmp/lane-mail" -name '*.d')" '0=mutex=1=' \
    "$verb without flock: the mutex is held through the label and released after it"
done

# What fails to land changes nothing the caller reads: no program, a refusing
# one, a hanging one under the machine's `timeout` and under uutils', and a
# first read whose lock another reader keeps. The least of three delays judges
# the second, so a loaded runner's own pauses do not.
for mode in none fail hang hang-uutils held; do
  LABEL_BIN=""
  [ "$mode" != none ] || LABEL_BIN="$TMP_ROOT/label-none"
  [ "$mode" != hang-uutils ] || LABEL_BIN="$TMP_ROOT/label-uutils:$TMP_ROOT/label-hc"
  args=(notice --item KEN-1 --file "$(label_note 1)")
  [ "$mode" != held ] || args=(inbox --item KEN-1)
  delay=""
  for turn in 1 2 3; do
    label_lane "label-$mode-$turn-plain"
    start="$(label_clock)"
    lm "${args[@]}"
    between="$(label_clock)"
    plain="$RC $OUT $(cat "$TMP_ROOT/err")"
    label_lane "label-$mode-$turn"
    LABEL_FILE="$LANE/tmp/lane-mail/KEN-1/to-overseer.jsonl"
    if [ "$mode" = held ]; then
      mkdir -p "${LABEL_FILE%/*}"
      lm notice --item KEN-1 --file "$(label_note 1)"
      # Both lock mechanisms, so the row holds with and without flock.
      mkdir "$LABEL_FILE.d"
      exec 8<"$LABEL_FILE"
      ! command -v flock >/dev/null || flock 8
      again="$(label_clock)"
      labelled "${args[@]}" 8<&-
      spent=$(($(label_clock) - again - (between - start)))
      exec 8<&-
      rmdir "$LABEL_FILE.d"
    else
      LABEL_MODE="$mode" labelled "${args[@]}"
      spent=$(($(label_clock) - between - (between - start)))
    fi
    # A plain half slower than the labelled one is no delay.
    [ "$spent" -ge 0 ] || spent=0
    [ -n "$delay" ] && [ "$delay" -le "$spent" ] || delay="$spent"
    case "$mode" in hang* | held) ;; *) break ;; esac
  done
  assert_eq "$(sed 's/[0-9]*-[0-9]*-[0-9]*/ID/' <<<"$RC $OUT $(cat "$TMP_ROOT/err")")" \
    "$(sed 's/[0-9]*-[0-9]*-[0-9]*/ID/' <<<"$plain")" "$mode: the exit code, receipt and streams match a run with no terminal"
  assert_eq "$(jq -r .text "$LABEL_FILE")=$(label_calls)" 'Label message 1.=' \
    "$mode: the message stands and no label lands"
  case "$mode" in
    hang* | held) assert_le "$delay" 1000 "$mode: the label step delays the command by at most one second" ;;
  esac
  # The mailbox lock is free at once. A killed holder keeps its own lock until
  # it gets a CPU to exit on, so that one is waited for, for less than its sleep.
  [ "${mode%-uutils}" != hang ] || assert_eq "$(cat "$LABEL_LOG/alive")=$(python3 -c '
import fcntl, signal, sys
fcntl.flock(open(sys.argv[1]), fcntl.LOCK_EX | fcntl.LOCK_NB)
signal.alarm(10)
fcntl.flock(open(sys.argv[2]), fcntl.LOCK_EX)
print("free")' "$LABEL_FILE" "$LABEL_LOG/alive")" 'held=free' \
    "$mode: a stopped label leaves no process of its group and no mailbox lock"
done
LABEL_BIN=""

# An empty origin is the lane's own folder, `none` a caller without the variable.
while IFS='|' read -r name id at item verb pane origin copy count place; do
  label_lane "label-$name-$verb" "$place"
  LABEL_FILE="$LANE/tmp/lane-mail/$item/to-overseer.jsonl"
  case "$origin" in '') origin="$LANE" ;; none) origin="" ;; esac
  render="$LANE/${place:-.agents/skills}/mailbox"
  program="$render/scripts/lane-mail"
  case "$copy" in
    older | mixed)
      older="$program"
      if [ "$copy" = mixed ]; then
        older="$LANE/.github/skills/mailbox/scripts/lane-mail"
        mkdir -p "${older%/*}"
      else
        program="$LANE_MAIL"
      fi
      # Stand-in for the checkout's older executable, which sets no label.
      printf '#!/usr/bin/env bash\nexit 0\n' >"$older"
      chmod +x "$older" ;;
    linked)
      ln -s lane-mail "$render/scripts/linked-mail"
      ln -s "$render/scripts" "$LABEL_LOG/scripts"
      [ -L "$render/scripts/linked-mail" ] && [ -L "$LABEL_LOG/scripts" ] || exit 1
      program="$LABEL_LOG/scripts/linked-mail" ;;
    escape)
      rm -- "$program"
      ln -s "$LANE_MAIL" "$program"
      [ -L "$program" ] ;;
    native | outside)
      native="$LANE/.github/skills/mailbox"
      mkdir -p "$native"
      cp -R "$REPO_ROOT/.agents/skills/mailbox/." "$native"
      program="$native/scripts/lane-mail"
      [ "$copy" != outside ] || program="$LANE_MAIL" ;;
    source)
      mkdir -p "$LANE/skills"
      cp -R "$REPO_ROOT/skills/mailbox" "$LANE/skills/mailbox"
      program="$LANE/skills/mailbox/scripts/lane-mail" ;;
    user) program="$LANE_MAIL" ;;
  esac
  args=() stands=""
  case "$verb" in
    inbox) ;;
    peek) verb=inbox; args=(--peek) ;;
    *) args=(--file "$(label_note 1)"); stands='Label message 1.' ;;
  esac
  [ "$verb:$item" != notice:overseer ] || args+=(--to owner)
  calls=""
  [ -z "$count" ] || calls="label t7 mail-out=$count lines=$count mutex=0"
  LABEL_ID="$id" LABEL_AT="$at" LABEL_PANE="$pane" LABEL_ORIGIN="$origin" \
    LANE_MAIL_BIN="$program" labelled "$verb" --item "$item" ${args[@]+"${args[@]}"}
  assert_eq "$RC=$(label_calls)=$([ ! -e "$LABEL_FILE" ] || jq -r .text "$LABEL_FILE")" "0=$calls=$stands" \
    "$name $verb: the label and mailbox reflect the caller"
done <<ROWS
no-terminal||$LABEL_SOCKET|KEN-1|notice
no-socket|t7||KEN-1|notice
socket-gone|t7|$TMP_ROOT/gone.sock|KEN-1|notice
socket-gone-read|t7|$TMP_ROOT/gone.sock|KEN-1|inbox
overseer|t7|$LABEL_SOCKET|overseer|notice
overseer-read|t7|$LABEL_SOCKET|overseer|inbox
tmux-pane|t7|$LABEL_SOCKET|KEN-1|notice|%0
no-origin|t7|$LABEL_SOCKET|KEN-1|notice||none
other-origin|t7|$LABEL_SOCKET|KEN-1|notice||$TMP_ROOT/label-first-inbox
outside-copy|t7|$LABEL_SOCKET|KEN-1|inbox|||older
outside-copy|t7|$LABEL_SOCKET|KEN-1|notice|||older
outside-current|t7|$LABEL_SOCKET|KEN-1|notice|||outside|1
mixed-copies|t7|$LABEL_SOCKET|KEN-1|notice|||mixed
own-render|t7|$LABEL_SOCKET|KEN-1|inbox|||rendered|0
own-render|t7|$LABEL_SOCKET|KEN-1|notice|||rendered|1
own-link|t7|$LABEL_SOCKET|KEN-1|inbox|||linked|0
own-link|t7|$LABEL_SOCKET|KEN-1|notice|||linked|1
own-source|t7|$LABEL_SOCKET|KEN-1|inbox|||source|0
own-source|t7|$LABEL_SOCKET|KEN-1|notice|||source|1
outside-native|t7|$LABEL_SOCKET|KEN-1|peek|||older||.claude/skills
own-native|t7|$LABEL_SOCKET|KEN-1|inbox|||native|0
own-native|t7|$LABEL_SOCKET|KEN-1|notice|||native|1
native-link-outside|t7|$LABEL_SOCKET|KEN-1|inbox|||escape|0|.claude/skills
user-install|t7|$LABEL_SOCKET|KEN-1|inbox|||user|0|none
user-install|t7|$LABEL_SOCKET|KEN-1|notice|||user|1|none
ROWS

# The first holder's label waits for the second's to pass it. Under the
# mailbox lock it cannot, so the higher count is the one that stays.
for row in 'notice 2' 'inbox 1'; do
  verb="${row% *}"
  label_lane "label-race-$verb"
  args=()
  [ "$verb" = inbox ] || args=(--file "$(label_note 1)")
  (LABEL_MODE=yield labelled "$verb" --item KEN-1 ${args[@]+"${args[@]}"}) &
  for ((turn = 0; turn < 200; turn++)); do
    [ ! -d "$LABEL_LOG/first" ] || break
    sleep 0.05
  done
  LABEL_MODE=yield labelled notice --item KEN-1 --file "$(label_note 2)"
  wait "$!"
  assert_eq "$([ -d "$LABEL_LOG/first" ] && echo met)=$(label_last)" "met=count=${row#* }" \
    "$verb beside a writer: the higher count is the one that stays"
done

label_lane label-compact
labels=""
for turn in 1 2 3; do labelled notice --item KEN-1 --file "$(label_note "$turn")"; done
LABEL_FILE="$LANE/tmp/lane-mail/KEN-1/to-overseer.jsonl"
label_match() { # the label and drain's count
  lm drain --item KEN-1 --root "$LANE" --after 0
  labels="$labels $(label_last):$(count_line)"
}
label_match
jq -c 'if .text == "Label message 3." then . else .at = "2000-01-01T00:00:00Z" end' "$LABEL_FILE" >"$TMP_ROOT/label-aged"
cat "$TMP_ROOT/label-aged" >"$LABEL_FILE"
ORCH_RECORD_RETENTION_DAYS=5 SLACK_THREAD_DAYS=5 labelled compact --item KEN-1 --root "$LANE"
assert_eq "$RC=$(awk 'END { print NR }' "$LABEL_FILE")=$(label_last)=$(label_calls | awk 'END { print NR }')" 0=1=count=3=3 \
  'the compaction drops lines and sets no label'
label_match
labelled notice --item KEN-1 --file "$(label_note 4)"
label_match
assert_eq "$labels" ' count=3:count=3 count=3:count=3 count=4:count=4' \
  'the label equals the count drain prints before a compaction, after it and after the next message'
printf 'torn\n' >"$LABEL_FILE.numbering"
labelled notice --item KEN-1 --file "$(label_note 5)"
assert_eq "$RC=$(tail -n 1 "$LABEL_FILE" | jq -r .text)=$(label_last)" '0=Label message 5.=count=4' \
  'an unreadable numbering record sets no lower label'

# C-locale Bash tracing can carry raw bytes beside its ASCII PID records.
RAW_COUNT_DIR="$TMP_ROOT/raw-trace-count"
mkdir -p "$RAW_COUNT_DIR"
printf '+count:123: comparison \357\\273\n+count:124: exec git\n' >"$RAW_COUNT_DIR/trace"
printf 'w 124 git\n' >"$RAW_COUNT_DIR/external"
cp "$REPO_ROOT/skills/orch/tests/lib/process-count.py" "$TMP_ROOT/strict-process-count.py"
mutate_file "$TMP_ROOT/strict-process-count.py" 'errors="surrogateescape"' 'errors="strict"'
for half in before after; do
  for repeat in 1 2 3 4 5; do
    assert_eq "$(python3 "$REPO_ROOT/skills/orch/tests/lib/process-count.py" count "$RAW_COUNT_DIR")" 2 \
      "$half control: raw trace bytes preserve both counted starts ($repeat)"
  done
  if [[ "$half" == before ]]; then
    raw_rc=0
    python3 "$TMP_ROOT/strict-process-count.py" count "$RAW_COUNT_DIR" >"$RAW_COUNT_DIR/out" 2>"$RAW_COUNT_DIR/err" || raw_rc=$?
    assert_eq "$raw_rc" 1 'control: strict trace decoding rejects the raw-byte workload'
    raw_type=0
    [[ "$(cat "$RAW_COUNT_DIR/err")" != *UnicodeDecodeError* ]] || raw_type=1
    assert_eq "$raw_type" 1 'control: the raw-byte failure is the decoder exception'
  fi
done

# One instrument counts the Bash processes and PATH commands for these verbs.
# The captured fixture bytes include the explicit decision subtype for older owner asks.
source "$REPO_ROOT/skills/orch/tests/lib/process-count.sh"
READ_COUNT=yes
[[ -n "${BASHPID:-}" ]] || READ_COUNT=no
python3 "$REPO_ROOT/skills/mailbox/tests/lib/mail-read-cases.py" "$LANE_MAIL" \
  "$TMP_ROOT/read-cases" "$BASH" "$READ_COUNT" >"$TMP_ROOT/read-results"
while IFS= read -r row; do
  IFS= read -r result
  IFS= read -r processes
  assert_eq "$result" 'stdout=1 exit=1 key=1' "$row preserves the base output, exit and keyed refusal"
  READ_LIMIT="${row##* limit=}"
  if [[ "$READ_LIMIT" == 8 ]]; then
    [[ "$READ_COUNT" == no ]] || assert_le "$processes" 8 "$row starts at most eight processes"
  else
    [[ "$READ_COUNT" == no ]] || assert_le "$processes" "$READ_LIMIT" "$row stays within the accepted owner lookup count"
  fi
  printf 'read evidence: %s processes=%s %s\n' "$row" "$processes" "$result"
done <"$TMP_ROOT/read-results"

# The added startup work reaches the common fast-read path. Its drain control
# keeps the captured output and exceeds the same cap the full reader battery
# asserts. Default-root coverage stays in that production battery.
READ_MUTANT="$(mutant_scripts read-cost/orch lane-mail)/lane-mail"
ln -s "$REPO_ROOT/skills/worktree" "${READ_MUTANT%/scripts/lane-mail}/../worktree"
mutate_file "$READ_MUTANT" '  READ_BOX="$BOX"' '  WORK_DIR="$(mktemp -d "$TMP_ROOT/lane-mail.XXXXXX")"; date -u +%s >/dev/null; jq -n null >/dev/null; jq -n null >/dev/null; READ_BOX="$BOX"'
python3 "$REPO_ROOT/skills/mailbox/tests/lib/mail-read-cases.py" "$READ_MUTANT" \
  "$TMP_ROOT/read-control" "$BASH" "$READ_COUNT" startup-control >"$TMP_ROOT/read-control-results"
while IFS= read -r row; do
  IFS= read -r result
  IFS= read -r processes
  assert_eq "$result" 'stdout=1 exit=1 key=1' "control: $row keeps output while adding per-file cost"
  READ_LIMIT="${row##* limit=}"
  if [[ "$READ_LIMIT" == 8 ]]; then
    [[ "$READ_COUNT" == no ]] || assert_le 9 "$processes" "control: $row rejects the old per-file cost"
  else
    [[ "$READ_COUNT" == no ]] || assert_le "$((READ_LIMIT + 1))" "$processes" "control: $row rejects startup work above the accepted count"
  fi
  printf 'read control: %s processes=%s\n' "$row" "$processes"
done <"$TMP_ROOT/read-control-results"

printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
