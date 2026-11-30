# shellcheck shell=bash
# The rules a mailbox obeys wherever the file sits: the lane's own disk through
# `lane-mail`, a provider's host through `orch-runtime host append`, and the fixture
# that models a provider. One owner for each, because a drift in where a line
# ends glues two envelopes together or hands over half of one, and a drift in
# the lock loses a line whenever two writers meet.
#
# Sourced, never executed, after lib/file-lock.sh, whose orch_take_lock and
# orch_release_lock this uses; the envelope class alone takes no lock. Bash
# 3.2-safe, like its callers.

# Whether FILE ends on a complete line: 0 when its last byte is a newline and
# when it is empty, 1 when a writer left a fragment there, 2 when it could not
# be read. Both sides of a mailbox ask this, the writer before it appends and
# the reader before it hands lines over, and a one-sided answer is how the two
# come apart: the writer glues two envelopes together, or the reader emits a
# partial line or drops a whole one.
mailbox_line_complete() { # FILE
  local last
  [ -s "$1" ] || return 0
  # `&&`, not `;`: a substitution reports its last command, so `tail; printf x`
  # reports the printf, and a read that failed would answer as a fragment.
  # The `printf x` guard stays, because the substitution strips the very
  # newline this compares against.
  last="$(tail -c 1 -- "$1" && printf x)" || return 2
  [ "$last" != "$(printf '\nx')" ] || return 0
  return 1
}

# Whether a newline-terminated mailbox line is damage a reader must stop at:
# neither an envelope (a JSON object) nor a fragment mailbox_terminate closed,
# which carries mailbox_torn_mark at its end. The writer marks with this rule
# and every lane-mail reader refuses with it, so the two cannot come apart on
# which line is a killed writer's and which is damage. The mark opens with
# U+001E, a control character JSON allows nowhere, so a marked line never
# parses, whatever the fragment before it held.
# shellcheck disable=SC2034  # read by the scripts that source this.
MAILBOX_LINE_JQ='def mailbox_torn_mark: "\u001etorn";
def mailbox_line_invalid:
  (endswith(mailbox_torn_mark) | not)
  and (((fromjson? // null) | type) != "object");
'

# A writer killed inside its write leaves a line with no newline of its own.
# Closing it lets the envelope that follows land whole instead of being glued
# to it and both lost. A fragment that is not already a whole envelope is
# closed with mailbox_torn_mark, so readers skip it as a killed writer's line
# rather than refusing it as damage; one that parses is closed as it stands
# and read as the envelope it is. The caller holds the lock on FILE; the
# append here is its own open, which the kernel places at the end exactly as
# the caller's descriptor would.
mailbox_terminate() { # FILE
  local complete=0 mark
  mailbox_line_complete "$1" || complete=$?
  [ "$complete" -ne 0 ] || return 0
  [ "$complete" -eq 1 ] || return 1
  mark="$(tail -n 1 -- "$1" |
    jq -j -R "$MAILBOX_LINE_JQ"'if mailbox_line_invalid then mailbox_torn_mark else "" end')" || return 1
  printf '%s\n' "$mark" >>"$1" || return 1
}

# The `at` stamp as epoch seconds, null where it does not parse: the one
# parse every reader of a stamp shares, prefixed to its jq program.
MAILBOX_TIME_JQ='def at_epoch: try (strptime("%Y-%m-%dT%H:%M:%SZ") | mktime) catch null;'

# The destination's most recent whole-envelope repeat within a minute. Both
# lane-mail and a provider's append verb call this under the destination's own lock.
# Deadline offsets stay equal on a retry even when its timestamp advances.
# The envelope crosses a file, not argv: a message can exceed one argument's
# kernel limit. Raw provider appends that are not envelopes remain raw bytes.
mailbox_duplicate_id() { # FILE ENVELOPE_FILE
  jq -r -R --rawfile sent "$2" "$MAILBOX_TIME_JQ"'
    def content:
      if has("deadline") then
        (.deadline | at_epoch) as $deadline | (.at | at_epoch) as $stamp
        | if $deadline != null and $stamp != null then
            .deadline = ($deadline - $stamp)
          else . end
      else . end | del(.id, .at);
    ($sent | fromjson? // empty | objects) as $candidate
    | ($candidate.at | at_epoch) as $now
    | ($candidate | content) as $want
    | (fromjson? // empty) | objects
    | select(content == $want)
    | (.at | at_epoch) as $at
    | select($now != null and $at != null and ($now - $at) >= 0 and ($now - $at) <= 60)
    | .id | strings' <"$1" |
    awk '{ last = $0 } END { if (NR > 0) print last }'
}

# Add stdin's bytes to FILE under a lock on FILE itself, which every writer of
# it on that disk opens. A lock anywhere else is one writer's own: two writers
# holding separate locks both read the file and the second write loses the
# first one's line. FILE is created when it is not there, under whatever umask
# the caller set, and an unterminated last line is closed first.
#
# GUARD, where given, is a function run as `GUARD FILE` under the lock after
# the terminator and before the append: a check-and-append that is one
# operation, so a line whose right to land depends on what the file already
# holds, a delivery id or an ask's one resolution, is judged against the file
# it joins and never against a copy another writer has moved on from. The
# guard returns 1 for an expected refusal, 2 for a read failure, and 3 for a
# write failure. Its diagnostics stay on stderr.
#
# ENVELOPE_FILE, where given, names the candidate bytes on stdin. The minute
# repeat check runs under this same lock and prints `duplicate id=FIRST` on
# stderr when it refuses. Delivery-id and resolution callers use GUARD alone.
#
# Exit 3 when the lock could not be taken within WAIT_SECONDS, 2 when a write
# failed, 4 when the guard refused, 5 when its read failed. These need different repairs, a writer
# holding the mailbox, a disk or permission failure, a line already there, so
# every caller turns the number into its own word before anyone reads it:
# lane-mail into lock-failed, write-failed and the guard's key, the provider
# and the fixture into lock-timeout and write-failed.
mailbox_append_locked() { # FILE WAIT_SECONDS [GUARD [ENVELOPE_FILE]]: bytes on stdin
  local duplicate="" guard_rc=0
  exec 9>>"$1" || return 2
  if ! orch_take_lock 9 "$1" "$2"; then
    exec 9>&-
    return 3
  fi
  if ! mailbox_terminate "$1"; then
    exec 9>&-
    orch_release_lock
    return 2
  fi
  if [ -n "${4:-}" ]; then
    if ! duplicate="$(mailbox_duplicate_id "$1" "$4")"; then
      exec 9>&-
      orch_release_lock
      return 2
    fi
    if [ -n "$duplicate" ]; then
      printf 'duplicate id=%s\n' "$duplicate" >&2
      exec 9>&-
      orch_release_lock
      return 4
    fi
  fi
  if [ -n "${3:-}" ]; then
    "$3" "$1" || guard_rc=$?
  fi
  if [ "$guard_rc" -ne 0 ]; then
    exec 9>&-
    orch_release_lock
    case "$guard_rc" in
      1) return 4 ;;
      3) return 2 ;;
      *) return 5 ;;
    esac
  fi
  if ! cat >&9; then
    exec 9>&-
    orch_release_lock
    return 2
  fi
  exec 9>&-
  orch_release_lock
}

# The class of an envelope in the overseer's own to-lane.jsonl, as a jq
# definition a caller puts ahead of its filter, so the writer that checks a
# reply's --ref and the watch that reports the line judge one rule: `data`
# is a data notice, whoever its `from` names, so it is never an owner note; a
# `close` is a resolution; `resolution` is an owner answer carrying `by`, a
# pre-1.3 closing answer with no closes field included; a `peer` line names
# another repository's overseer in `from`; an `owner-note` names owner or no
# sender; and a `stray` is an owner answer missing the `by` field every
# owner-answer writer supplies.
# shellcheck disable=SC2034  # read by the scripts that source this.
MAILBOX_CLASS_JQ='def overseer_mail_class:
  if .kind == "data" then "data"
  elif .kind == "resolution" then "close"
  elif .kind == "answer" and (.by | type) == "string" then "resolution"
  elif ((.from // "") | . != "" and . != "owner") then "peer"
  elif .kind == "answer" then "stray"
  else "owner-note" end;
def owner_response:
  .kind == "answer" and (.by != "default" or .answer_source != "resolve");
# Outbound mail records replies after delivery. Exact ids let a reply clear
# its own note without acknowledging earlier notes above the read cursor.
def mailbox_answers:
  reduce (.[] | if .kind == "notice" and .to == "owner" then .ref
                elif .kind == "answer" then .re else empty end
                | strings | select(length > 0)) as $id ({}; .[$id] = true);
'

# The separate destination opt-in controls the ask-issue projection. Old
# configuration reads only retained comment aliases during the cutover.
owner_tracker_settings() { # MAILBOX SCRIPT DIRECTORY [ROOT]
  local root="${2:-}"
  OWNER_TRACKER_SETTINGS_CAUSE=settings-unreadable
  OWNER_TRACKER_EMAIL=""
  OWNER_TRACKER_LABEL=""
  OWNER_PROJECTION=0
  # shellcheck source=kendex-env.sh
  # shellcheck source=common-root.sh
  . "$1/lib/kendex-env.sh" && . "$1/lib/common-root.sh" || return 1
  [ -n "$root" ] || root="$(mailbox_common_root .)" || return 1
  kendex_load_project_env "$root" -- ORCH_OWNER_EMAIL KENDEX_USER_EMAIL ORCH_OWNER_ASK_LABEL \
    LINEAR_OWNER_ASK_TEAM LINEAR_OWNER_ASK_PROJECT || return 1
  OWNER_TRACKER_EMAIL="${ORCH_OWNER_EMAIL:-${KENDEX_USER_EMAIL:-}}"
  OWNER_TRACKER_LABEL="${ORCH_OWNER_ASK_LABEL:-}"
  OWNER_TRACKER_SETTINGS_CAUSE=settings-unset
  if [ -n "${LINEAR_OWNER_ASK_TEAM:-}${LINEAR_OWNER_ASK_PROJECT:-}" ]; then
    OWNER_PROJECTION=1
  fi
  return 0
}

# Both mailbox readers fold the private records onto the ask each names before
# selecting asks or cursors: posting evidence, and a reservation, which makes a
# standing owner ask reserved as `--reserved` makes one at ask time, so every
# reader of the folded ask judges the one `reserved` field.
OWNER_TRACKER_JQ="$MAILBOX_TIME_JQ"'def owner_private:
  .kind == "tracker-posted" or .kind == "tracker-failed" or .kind == "reservation" or .kind == "replacement"
    or .kind == "owner-presentation" or .kind == "owner-presented" or .kind == "owner-delivered"
    or .kind == "owner-projection"
    or .kind == "owner-clarification" or .kind == "owner-legacy-alias"
    or .kind == "owner-import-status" or .kind == "owner-legacy-settlement";
def owner_tracker_public:
  select(owner_private | not);
def owner_ask_reserved($private):
  if .kind == "ask" and .to == "owner"
    and (.id as $id | any($private[]; .kind == "reservation" and .re == $id))
  then .reserved = true else . end;
def owner_tracker_record($outcomes):
  if .kind == "ask" and .to == "owner" then
    .id as $id
    | .ask_type //= "decision"
    | ([$outcomes[] | select(.kind == "owner-projection" and .re == $id)] | last) as $projection
    | if $projection != null then
        .projection = $projection.projection
        | if .origin == null then .origin = $projection.origin | .origin_inferred = true else . end
        | if .identity == null and .projection.binding.origin_issue_id != null then
            .identity = {identifier: (.projection.binding.origin_identifier // .issue), uuid: .projection.binding.origin_issue_id}
          else . end
      else . end
    | ([$outcomes[] | select(.kind == "owner-import-status" and .re == $id)] | last | .cause) as $import_cause
    | if $import_cause == null then . else .projection.import_cause = $import_cause end
    | [$outcomes[] | select(.kind == "owner-clarification" and .re == $id) | .clarification] as $clarifications
    | if $clarifications == [] then . else
        .clarification = ($clarifications | max_by(.at))
        | .clarification_receipts = ([$clarifications[] | select(.restored == true) | .delivery_id] | unique)
      end
    | (first($outcomes[] | select(.kind == "owner-legacy-alias" and .re == $id) | .comment) // null) as $alias
    | if $alias != null then .legacy_comment = $alias else . end
    | (first($outcomes[] | select(.kind == "owner-legacy-settlement" and .re == $id) | .legacy_settlement) // null) as $settlement
    | if $settlement != null then .legacy_settlement = $settlement else . end
    | (first($outcomes[] | select(.re == $id and .kind == "owner-presentation")) // null) as $claim
    | if $claim != null then .presentation = {presenter: $claim.presenter, at: $claim.at, reserved: $claim.reserved} else . end
  else . end
  | if .presentation != null then
      .id as $id
      | ([$outcomes[] | select(.re == $id and .kind == "owner-presented")] | last) as $post
      | if $post != null then .presentation += {thread: $post.thread, thread_ts: $post.thread_ts} else . end
    elif .kind == "directive" and .parent.envelope != null then
      .id as $id
      | if any($outcomes[]; .re == $id and .kind == "owner-delivered")
        then .owner_delivered = true else . end
    else . end
  | if .kind == "ask" and .to == "owner" and .issue != null then
    . as $ask | ([$outcomes[] | select(.re == $ask.id and .issue == $ask.issue and (.kind == "tracker-posted" or .kind == "tracker-failed"))] | last) as $record
    | .tracker_posted = (if $record == null then (.tracker_posted // false) else $record.kind == "tracker-posted" end)
    | if $record != null then del(.tracker_pending) else . end
    | if $record.tracker_label != null then .tracker_label = $record.tracker_label else . end
    | if $record.tracker_comment != null then .tracker_comment = $record.tracker_comment else . end
    | if $record.tracker_action_line == false then .tracker_action_line = false else . end
    | if $record.kind == "tracker-failed" then .tracker_cause = $record.cause else . end
  else . end
  | if .kind == "ask" and .to == "owner" then
      . as $ask | ([$outcomes[] | select(.kind == "replacement" and .re == $ask.id)] | last) as $replacement
    | if $replacement != null then .replacement = $replacement.outcome else . end
    | if .projection_requested == true or .projection.key != null or .tracker_posted == true or .tracker_pending == true
         or .tracker_comment != null or .legacy_comment != null or .tracker_cause != null then
        .owner_tracker_bound = true
      else . end
    else . end;
# A read folds through this index, built in one pass over its rows, so each
# row reads only the private records naming it and the read costs its rows
# plus its private records, not their product. Records keep file order under
# each key. The key is the JSON text of `re`, so a row finds exactly the
# records whose `re` equals its `id`, an absent one included.
def owner_private_by_re:
  reduce (.[] | select(owner_private)) as $row ({}; .[$row.re | tojson] += [$row]);
def owner_tracker_fold($by_re):
  owner_tracker_public
  | ($by_re[.id | tojson] // []) as $own
  | owner_tracker_record($own)
  | owner_ask_reserved($own);
def owner_tracker_release_at:
  (.at | at_epoch) + 300;
def owner_tracker_snapshot($now):
  select(.tracker_pending != true or owner_tracker_release_at <= $now) | del(.tracker_pending);'

OWNER_ANSWER_QUESTION_JQ='def owner_answer_question($reserved):
  {text, options, recommend, deadline, reserved: $reserved, draft, ask_type, do, evidence}
  | with_entries(select(.value != null));'
# The old question comment keeps its original ask ID even after replacement
# or resolution. A failed publication may still have left its comment behind.
OWNER_QUESTION_JQ='
def owner_legacy_unconfirmed:
  .tracker_cause != null or .tracker_pending == true;
def owner_questions:
  map(select(.kind == "ask" and .to == "owner")) as $asks
  | [$asks[] | select(.tracker_posted == true or .tracker_cause != null
      or .tracker_comment != null or .legacy_comment != null or .tracker_pending == true)
      | {comment: (.tracker_comment // .legacy_comment), ask: .id, issue,
         recover: owner_legacy_unconfirmed,
         item: {ref: (.identity.identifier // .issue), uuid: .identity.uuid}}] as $own
  | $own + ([$asks[] | (.replaces // [])[]
        | select((.tracker_comment | type) == "string")
        | select(.id as $id | any($asks[]; .id == $id))
        | {comment: .tracker_comment, ask: .id, issue: .identity.identifier,
           item: {ref: .identity.identifier, uuid: .identity.uuid}}]
      | unique_by(.comment))
  | unique_by(if .comment == null then .ask else .comment end);

def owner_question_parent($rows; $questions):
  def follow($left):
    . as $row | .parent_id as $parent
    | if $parent == null or $parent == "" or $left == 0 then null
      elif $questions | has($parent) then $parent
      elif $rows[$parent] == null or $rows[$parent].created_at >= $row.created_at then null
      else $rows[$parent] | follow($left - 1) end;
  follow($rows | length);'

# The refs among REF... that Linear answered it holds no issue for: the
# `missing` list a refused `issues bulk-get` or `comments bulk-list` closes
# its stderr with (comments --help), whose identifiers are in upper case
# (linear_issue_refs), each printed as the caller gave it. Returns 1 where
# the stderr in ERROR_FILE holds no such list, or one naming a ref not given:
# the read failed some other way, and whether the issue exists is unknown.
owner_tracker_missing() { # ERROR_FILE REF...
  local error="$1"
  shift
  jq -Rrn --args '$ARGS.positional as $refs
    | [inputs | fromjson? | objects | .missing | arrays] | last
    | if . == null or length == 0 or any(.[]; type != "string") then error("unread") else . end
    | . as $missing
    | if all($missing[]; . as $name | any($refs[]; . == $name or ascii_upcase == $name)) then . else error("unread") end
    | $refs[] | select(. as $ref | any($missing[]; . == $ref or . == ($ref | ascii_upcase)))' \
    "$@" <"$error" 2>/dev/null
}
