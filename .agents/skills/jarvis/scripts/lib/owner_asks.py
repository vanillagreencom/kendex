"""The main home's owner-ask pages and action deltas, never a source replica."""

import base64
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from contextlib import ExitStack, contextmanager, nullcontext
import datetime
import hashlib
from itertools import zip_longest
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from urllib.parse import urlsplit

import forward
import watch

# VGS replaces one page per view. Its 15-second child bound leaves one
# second here for a structured failure to reach that caller.
CALL_SECONDS = 14
# Slack gives its configured command ten seconds including launch and capture.
# Leave time to report which source reached its deadline.
RENDER_SECONDS = 8
# A satellite keeps this share of its own deadline for the SSH connect, the
# main's start and the answer's return, and gives the main the rest, so the
# main answers with its own cause first. The trip, run on 2026-11-23
# through host_call to a real sshd and jarvis-session
# with a near-zero main budget, took 0.42 s on loopback. Behind a proxy that
# delayed each direction, it took 1.2 s at a 100 ms round trip and 2.8 s at
# 300 ms. Counting the TCP handshake the proxy skips, a trip costs 0.42 s plus
# about 8.8 round trips, so this share holds to about a 180 ms round trip. A
# slower trip reports as main-slow.
TRANSPORT_SECONDS = 2
# Leave time to collect the child refusal before the outer deadline. The SSH
# route also needs time to start the destination command and return its result.
LOCAL_LOCK_MARGIN = 1
REMOTE_LOCK_MARGIN = 2
# Leave time after origin discovery to send the answers that can proceed.
DELIVERY_WRITE_MARGIN = 2
PAGE_ROWS = 32
PAGE_BYTES = 16 * 1024
# This result is the stdout of the command configured for Slack /asks and
# Home. Leave room under the relay's configured-command capture bound.
RENDER_BYTES = 48 * 1024
# Leave space for rows and counts on the page and in Slack.
UNREAD_WARNINGS = 8
UNREAD_WARNING_CHARS = 160
RENDER_HEADER = "kendex-owner-asks-v1\n"
# Stderr carries the phase boundaries so stdout remains the mailbox record stream.
READ_PHASES = {"ssh-start": "the SSH session startup", "login-shell": "sudo and the login shell",
               "package-start": "the mailbox reader startup", "mailbox-read": "the mailbox read"}
READ_PHASE_PREFIX = "owner-asks: phase="
READ_TIMING_PREFIX = "owner-asks: read-timing="
# Slack /asks and Home show what still waits on the owner.
RENDER_VIEWS = ("active", "snoozed")
PAGE_READING = ("revision", "observedAt", "activeCount", "snoozedCount")
OWNER_TASK_ISSUE_LABEL = "Owner Task issue"
ANSWER_REVIEW_STATUS = "The asker is reviewing your answer."
# An active or snoozed list page may carry unreadPlaces beside unread, with one to nine distinct names
# of at most 64 printable characters. If absent, use unread.
PAGE_ROW_FIELDS = {
    "id": "Stable opaque identity",
    "revision": "Revision of the containing page",
    "kind": "jarvis-ask or fleet-approval",
    "what": "Decision text or task action with any required evidence, shortened for a linked request preview when needed",
    "askedBy": "Original author, with id and name. The name is '<repository> overseer' or 'Jarvis'",
    "askedAt": "Original request time",
    "link": "HTTP conversation link with label and url, or null",
    "threadRef": "Opaque conversation reference. Not in the answered view",
    "state": "open, checking or snoozed; answered in the answered view",
    "snoozedUntil": "Snooze time, or null. Not in the answered view",
    "actions": "Available actions with allowed and reason for each. Not in the answered view",
    # Optional row fields.
    "links": "Nonempty list of HTTP conversation links with kind (slack, linear or other), label and url; absent means no links",
    "askType": "decision or task; omitted decisions default to decision",
    "title": "Request preview title for an ask with a confirmed issue",
    "summary": "Reading text for a confirmed issue, or optional deadline for an unbound request",
    "statusText": "Clarification, approval instructions, answer review or an unconfirmed link",
    "waitsOn": "owner or asker in the active and snoozed views; read an absent value as owner",
    "answer": ("The owner's last accepted Reply or Done: text and at, when the main accepted it. Text is shortened "
               "past ANSWER_CHARS, and further, or the field left out, where the row cannot fit a page whole. "
               "In the answered view, his last answer from any channel, with channel"),
}
# The row's copy of the owner's words is a preview, so one answer cannot fill
# a page by itself. The page bound is kept in OwnerAsks.page, which shortens
# or drops the copy of a row that cannot fit a page whole.
ANSWER_CHARS = 1000
# The answered view's record lives in owner-asks.json, which every list and
# action reads whole under the home's lock and rewrites whole whenever it
# changes, so its size is paid on each call. Each kept answer holds at most
# ANSWER_CHARS of the question and of the reply; an older decision stays in
# its own conversation.
ANSWERED_ROWS = 100
ANSWERED_SECONDS = 30 * 24 * 60 * 60
# The question fields an answered row keeps from the row it was asked in.
ANSWERED_FIELDS = ("id", "kind", "what", "askedBy", "askedAt", "link", "links", "askType", "title", "summary")
# The delivery identity of an owner answer names its channel, except whether
# a console answer came from the main or a satellite, which the main records
# when it accepts the request. The console's answers carry this prefix
# (Sources.answer). The Slack relay keys each owner message with its
# channel:ts, matched as the slack package's relay matches it.
CONSOLE_DELIVERY = "owner-ask-"
SLACK_DELIVERY = re.compile(r"[CDG][A-Z0-9]+:[0-9]+\.[0-9]+")
# Both first pages reuse one collection, including when it is partial.
COLLECTION_SECONDS = 60
# The watch's change record could not be read, so no saved collection is
# known to postdate the last change.
CHANGES_UNREAD = object()
# A Done click is the owner's claim. The delegate who reads it decides
# completion, so the claim says so where the delegate reads it.
DONE_CLAIM = "Done claim; delegate verification is still required."
DELIVERY_UNCONFIRMED = "Delivery is not confirmed; retry with the same request identity and text."
PRESENTATION_HELD = "Mailbox retention is unproved. Use the manual owner-ask route."
LOCK_REFUSAL = '{"mailbox-refusal":"lock-failed"}'
LOCK_EXPIRY = '{"mailbox-refusal":"lock-failed","deadline-expired":true}'
DIAGNOSTIC_LOCK = threading.Lock()
# The caller's mailbox code over each root's data. Each registered root
# answers one record and each distinct mailbox one read, so the caller can
# prove the read complete. jq carries every path and payload as a JSON
# string: the line framing never meets a path's own bytes, and jq -c leaves
# U+2028/U+2029 raw in strings, so each record ends at LF only.
# Pending owns membership because an owner answer can leave a question open.
# The outward read carries the original snapshot header and the evidence that
# joins an ask to its tracker comment or records a replacement. Action
# rechecks compare this projection, including the header's logical count and
# first id. Presentation delivery also reads inward events for close receipts.
# Mailboxes are read side by side and joined in root order. A list can use
# successful reads while actions require the complete pass.
MAILBOX_READS = ("lock_refusal=" + shlex.quote(LOCK_REFUSAL) + "\n"
                 + "lock_expiry=" + shlex.quote(LOCK_EXPIRY) + "\n"
                 + "slack_delivery=" + shlex.quote(r"\A" + SLACK_DELIVERY.pattern + r"\z") + "\n"
                 + "timing_prefix=" + shlex.quote(READ_TIMING_PREFIX) + "\n") + r"""set -euo pipefail
mail=$1
lock_deadline=$2
if [ "$3" = relative ]; then
  # Host clocks have different origins. Start one local lock deadline for
  # all reads before probing roots, not another deadline for each verb.
  lock_deadline="$(python3 -I -c 'import sys, time; print(time.clock_gettime_ns(getattr(time, "CLOCK_UPTIME_RAW", time.CLOCK_MONOTONIC)) + int(sys.argv[1]))' "$lock_deadline")"
fi
shift 3
. "${mail%/*}/lib/common-root.sh"
work="$(mktemp -d)"
# A relative TMPDIR names scratch in this checkout, before read_mail changes directory.
case "$work" in /*) ;; *) work="$PWD/$work" ;; esac
# A failed join exits with reads still running: reap them before their files go.
trap 'wait; rm -rf -- "${work:?}"' EXIT
contains_root() {
  local wanted=$1 candidate
  shift
  for candidate in "$@"; do
    [ "$wanted" != "$candidate" ] || return 0
  done
  return 1
}
root_failure() {
  local status=$1
  if [ "${saved_paths:-false}" = false ] && [ "$probe" = false ]; then
    cat -- "$work/probe" >&2
    exit "$status"
  fi
  jq -cn --arg root "$root" --argjson status "$status" --rawfile stderr "$work/probe" \
    --arg missing "$present" \
    '{registered: $root, mailbox: null, missing: ($missing == "missing"), failure: {status: $status, stdout: "", stderr: $stderr}}'
}
seen=()
probed=()
read_timing() {
  local root=${2:-} stamp
  if [ "$timing_clock" = uptime ]; then
    IFS=' ' read -r stamp _ 2>/dev/null </proc/uptime || stamp=
  else
    stamp="$(python3 -I -c 'import time; print("%.9f" % time.clock_gettime(getattr(time, "CLOCK_UPTIME_RAW", time.CLOCK_MONOTONIC)))' 2>/dev/null)" || stamp=
  fi
  root=${root//%/%25}
  root=${root//$'\n'/%0A}
  root=${root//$'\r'/%0D}
  printf '%s%s %s %s %s\n' "$timing_prefix" "$1" "${stamp:--}" "${3:--}" "$root" >&2 || :
}
if [ "${collection_timing:-false}" = true ]; then
  # Keep one host clock for the whole batch, even if a later timing read fails.
  timing_clock=python
  if [ -r /proc/uptime ]; then timing_clock=uptime; fi
  read_timing roots-start
fi
for root in "$@"; do
  probe=false
  if [ "${probe_count:-0}" -gt 0 ]; then
    probe=true
    probe_count=$((probe_count - 1))
  fi
  present=
  if [ ! -d "$root" ] && { [ "$probe" = true ] || contains_root "$root" ${allow_missing[@]+"${allow_missing[@]}"}; }; then
    # A stale presentation path can have moved. An unreadable path cannot
    # establish absence, even though test -d is false in both cases.
    present="$(python3 -I -c 'import os, sys
try:
    os.stat(sys.argv[1])
except FileNotFoundError:
    print("missing")' "$root" 2>"$work/probe")" || { root_failure "$?"; continue; }
    if [ "$present" = missing ] && { [ "$probe" = true ] || contains_root "$root" ${canonical_only[@]+"${canonical_only[@]}"}; }; then
      jq -cn --arg root "$root" '{registered: $root, mailbox: null}'
      continue
    fi
  fi
  # Only a work tree holds an overseer mailbox; lane-mail refuses
  # root-unresolved elsewhere. rev-parse answers true there and false in git
  # metadata with no work tree, a bare or .git directory. Outside every
  # repository it dies with 128, git's status for every fatal error, so that
  # outcome is known only by the first line of its untranslated die text.
  # Git's trace variables, GIT_TRACE and every GIT_TRACE_* and GIT_TRACE2*
  # name in git(1) § Debugging, can print to stderr ahead of the die text.
  status=0
  inside="$(for name in $(compgen -e); do case $name in (GIT_TRACE*) unset "$name" ;; esac; done
    LC_ALL=C git -C "$root" rev-parse --is-inside-work-tree 2>"$work/probe")" || status=$?
  first=
  IFS= read -r first <"$work/probe" || true
  case "$status:$inside:$first" in
    0:true:*) ;;
    0:false:* | '128::fatal: not a git repository (or any '*)
      jq -cn --arg root "$root" '{registered: $root, mailbox: null}'
      continue ;;
    *)
      root_failure 1
      continue ;;
  esac
  # The sentinel keeps a path's own trailing line feeds; the function adds one.
  common="$(mailbox_common_root "$root" 2>"$work/probe" && printf .)" || { root_failure "$?"; continue; }
  [ ! -s "$work/probe" ] || cat -- "$work/probe" >&2
  common="${common%.}"
  common="${common%$'\n'}"
  if [ "$probe" = true ] && [ "$common" != "$root" ] && contains_root "$root" ${probe_canonical_only[@]+"${probe_canonical_only[@]}"}; then
    jq -cn --arg root "$root" '{registered: $root, mailbox: null}'
    continue
  fi
  jq -cn --arg root "$root" --arg mailbox "$common" '{registered: $root, mailbox: $mailbox}'
  if [ "$probe" = true ]; then
    probed+=("$common")
    continue
  fi
  if [ -n "${selected_root:-}" ] && [ "$common" != "$selected_root" ]; then
    continue
  fi
  if [ "$common" != "$root" ] && contains_root "$root" ${canonical_only[@]+"${canonical_only[@]}"}; then
    continue
  fi
  if contains_root "$common" ${skip_roots[@]+"${skip_roots[@]}"} ${probed[@]+"${probed[@]}"}; then
    continue
  fi
  slot=0 shared=false
  for known in ${seen[@]+"${seen[@]}"}; do
    if [ "$known" = "$common" ]; then
      shared=true
      break
    fi
    slot=$((slot + 1))
  done
  if [ "${save_events:-false}" = true ]; then
    event_wanted "$root" >>"$work/$slot.wanted"
  fi
  if [ "$shared" = false ]; then
    seen+=("$common")
  fi
done
if [ "${collection_timing:-false}" = true ]; then read_timing roots-end; fi
# The reads are process starts, CPU work, so the host's online CPUs bound
# how many run at once. A host that cannot count them reads one at a time.
limit="$(getconf _NPROCESSORS_ONLN 2>/dev/null)" || limit=1
case $limit in '' | *[!0-9]* | 0) limit=1 ;; esac
pids=()
joined=0
# The next read in root order, waited for and printed, or its failure.
join_next() {
  local status=0 joined_job="$work/$joined"
  wait "${pids[$joined]}" || status=$?
  if [ "$status" != 0 ] && [ "${partial:-false}" = true ]; then
    local receipt=/dev/null
    [ ! -f "$joined_job.refusal" ] || receipt="$joined_job.refusal"
    jq -cn --arg root "${seen[$joined]}" --argjson status "$status" \
      --rawfile stderr "$joined_job.err" --rawfile stdout "$receipt" \
      '{root: $root, failure: {status: $status, stdout: $stdout, stderr: $stderr}}'
  else
    cat -- "$joined_job.err" >&2
    if [ "$status" != 0 ]; then
      [ ! -f "$joined_job.refusal" ] || cat -- "$joined_job.refusal"
      exit "$status"
    fi
    cat -- "$joined_job.out"
  fi
  if [ "${collection_timing:-false}" = true ]; then read_timing output "${seen[$joined]}"; fi
  joined=$((joined + 1))
}
# Only the failed lane-mail child can supply a lock refusal. Frame it
# separately from inherited stderr such as git tracing and SSH warnings.
read_mail() {
  local status=0
  set -- "$@" --lock-deadline-ns "$lock_deadline"
  # Other programs resolve PATH from the caller's working directory.
  (cd -- "$common" && "$BASH" "$mail" "$@") 2>"$job.read.err" || status=$?
  [ ! -s "$job.read.err" ] || cat -- "$job.read.err" >&2
  if [ "$status" = 2 ] && grep -q '^lane-mail: lock-failed=' "$job.read.err"; then
    if [ "$(tail -n 1 "$job.read.err")" = 'lane-mail: lock-deadline-expired' ]; then
      printf '%s\n' "$lock_expiry" >"$job.refusal"
    else
      printf '%s\n' "$lock_refusal" >"$job.refusal"
    fi
  fi
  return "$status"
}
started=0
for common in ${seen[@]+"${seen[@]}"}; do
  if [ "$((started - joined))" -ge "$limit" ]; then
    join_next
  fi
  job="$work/$started"
  (
    if [ "${collection_timing:-false}" = true ]; then
      read_timing start "$common" 2>&9
      trap 'read_timing finish "$common" "$?" 2>&9' EXIT
    fi
    paired=/dev/null pending=/dev/null outward=/dev/null inward=/dev/null
    if [ "${save_events:-false}" = true ]; then
      event_cursor to-overseer
      outward_count=$saved_count outward_first=$saved_first
      inward_cursor=outward
      if [ "${include_closes:-false}" = true ]; then inward_cursor=to-lane; fi
      if [ "${read_answers:-false}" = true ]; then inward_cursor=answers; fi
      event_cursor "$inward_cursor"
      {
        printf '%s\n' "$inward_cursor" "$outward_count" "$outward_first" "$saved_count" "$saved_first"
        while IFS= read -r ask; do printf '%s\n' "$ask"; done <"$job.wanted"
      } >"$job.request"
      paired="$job.paired"
      read_mail owner-evidence --item overseer --root "$common" --file "$job.request" >"$paired"
    else
      pending="$job.pending" outward="$job.outward"
      read_mail pending --item overseer --root "$common" --to owner >"$pending"
      read_mail events --item overseer --root "$common" --box to-overseer >"$outward"
      if [ "${include_closes:-false}" = true ]; then
        inward="$job.inward"
        read_mail events --item overseer --root "$common" --box to-lane >"$inward"
      fi
      # A whole read needs the answer box only where an owner ask exists.
      if [ "${read_answers:-false}" = true ] && [ "$inward" = /dev/null ]; then
        owner_asked="$(jq -Rn 'any(inputs | select(startswith("{")) | fromjson; .kind == "ask" and .to == "owner")' \
          "$pending" "$outward")"
        if [ "$owner_asked" = true ]; then
          inward="$job.inward"
          read_mail events --item overseer --root "$common" --box to-lane >"$inward"
        fi
      fi
    fi
    jq -cn --arg root "$common" --rawfile pending "$pending" --rawfile outward "$outward" --rawfile inward "$inward" \
      --rawfile paired "$paired" --argjson read_answers "${read_answers:-false}" \
      --arg slack_delivery "$slack_delivery" \
      --argjson include_closes "${include_closes:-false}" --argjson save_events "${save_events:-false}" \
      'def envelopes($text): $text | split("\n")[] | select(startswith("{")) | fromjson;
       def owner_row:
          select(.to == "owner" and (.kind == "ask" or (.kind == "notice" and .presentation.route != null)))
          | with_entries(select((.key | IN("id", "kind", "origin", "presentation"))
              or (($include_closes or $save_events) and (.key | IN("projection", "clarification")))))
          | if .presentation then del(.presentation.question) else . end;
       (if $save_events then ($paired | fromjson) else {pending: $pending, outward: $outward, inward: $inward} end) as $mail
       | $mail.pending as $pending | $mail.outward as $outward | $mail.inward as $inward
       | (if $read_answers then $inward else "" end) as $answers
       | {root: $root, pending: $pending,
        outward: ($outward | split("\n")
          | [.[0], (.[1:][] | select(length > 0) | fromjson | owner_row | tojson), ""]
          | join("\n"))}
       | if $include_closes then
           .closes = (reduce ($inward | split("\n") | .[1:][] | select(length > 0) | fromjson
                              | select(.mail_class == "close")) as $close
                            ({}; .[$close.re] = ($close | {id, replaced_by, by, answer_id})))
         else . end
       # Keep the last envelope for display and the newest reply from each
       # clock for ordering evidence. A copy: answer repeats its home copy.
       | if $answers != "" then
           (reduce ([envelopes($outward)] + [envelopes($pending)] | .[]
                    | select(.kind == "ask" and .to == "owner" and (.id | type) == "string")) as $ask
              ({}; .[$ask.id] = $ask)) as $asks
           | .answered = [reduce (envelopes($answers)
                 | select(.kind == "answer" and .sender == "owner" and (.re | type) == "string"
                          and $asks[.re] != null and ((.delivery_id // "") | startswith("copy:") | not))) as $answer
                 ({}; ($answer.delivery_id // "" | if test($slack_delivery) then split(":")[1] | tonumber else null end) as $sent
                  | .[$answer.re] |= (
                      .answer = ($answer | {text, at, delivery_id})
                      | if $sent == null then .other = ($answer | {at, delivery_id})
                        elif .slack == null or $sent >= .slack.sent then
                          .slack = ($answer | {at, delivery_id, sent: $sent})
                        else . end))
               | to_entries[]
               | {ask: $asks[.key], answer: .value.answer,
                  replies: ([.value.slack, .value.other] | map(select(. != null) | {at, delivery_id}))}]
         else . end
       | if $save_events then
           .eventRead = {outwardAfter: $mail.outwardAfter, inwardAfter: $mail.inwardAfter, inwardHeader: $mail.inwardHeader,
             open: (if $mail.outwardAfter == "" then []
                    else [$pending | split("\n")[] | select(length > 0) | fromjson | owner_row] end)}
         else . end'
  ) 9>&2 >"$job.out" 2>"$job.err" &
  pids+=("$!")
  started=$((started + 1))
done
while [ "$joined" -lt "$started" ]; do
  join_next
done
"""
# The owner's answer to one mailbox ask, through the caller's lane-mail as the
# destination account. The text arrives on stdin, after a host's command and
# closure. lane-mail names its sender's repository from its working folder,
# so it alone runs inside the checkout, from a subshell; mktemp, cat and the
# trap's rm resolve their names outside it.
MAILBOX_ANSWER = r"""set -euo pipefail
mail=$1
root=$2
verb=$3
shift 3
note="$(mktemp)"
trap 'rm -f -- "${note:?}"' EXIT
cat >"$note"
(cd -- "$root" && exec "$BASH" "$mail" "$verb" --item overseer --root "$root" --file "$note" "$@")
"""
MAILBOX_CALL = r"""set -euo pipefail
mail=$1
root=$2
verb=$3
shift 3
cd -- "$root"
exec "$BASH" "$mail" "$verb" --item overseer "$@"
"""
# The repo being inspected supplies no orch runtime. Locally the caller's
# sibling orch package owns the read. The caller sends key.sh, its own
# build key and its read generation so the destination can select a cached
# reader without access to the caller's sources.
# The runtime asks each live watch's own bound mailbox program, the one that
# compacts the mailbox, whether it keeps reply bindings.
ORIGIN_RETENTION = r"""set -euo pipefail
root=$2
runtime=$3
if [ -z "$runtime" ]; then
  case "${HOME:-}" in /*) ;; *) exit 2 ;; esac
  cd -- "$HOME"
  . "${1%/mailbox/scripts/lane-mail}/agent-runtime/scripts/lib/key.sh"
  runtime="$(agent_runtime_cache)/bin/orch-runtime-$4"
  if [ ! -f "$runtime" ] || [ ! -x "$runtime" ]; then
    if [ -z "$5" ] || ! runtime="$(agent_runtime_older_reader "$runtime" orch-runtime "$5")"; then
      printf 'jarvis: runtime-absent=orch-runtime-%s\n' "$4" >&2
      exit 69
    fi
  fi
fi
exec "$runtime" --no-private-env watch retention --mail-root "$root"
"""
RETENTION_FILES = (*watch.MAILBOX_FILES, "agent-runtime/scripts/lib/key.sh")
# The caller's orch runtime build key and read generation.
RUNTIME_IDENTITY = r"""set -euo pipefail
refuse() { printf 'jarvis: runtime-key=%s\n' "$*" >&2; exit 1; }
. "$1"
agent_runtime_key "$2"
# The exact build key suffices when the source has no read generation.
agent_runtime_read_generation "$2" || :
"""
# lane-mail's refusals of an answer to an ask closed, or compacted after closing.
CLOSED = re.compile(r"lane-mail: (?:resolved-already|ask-unknown)=")
PRESENTATION_ID = re.compile(r"jarvis-[0-9a-f]{64}")
# A reply comment by the identity the main minted for it. Linear's
# Query.comment "returns an error if no accessible comment matches", which
# linear.sh graphql exits 2 for.
COMMENT_READ = "query OwnerReply($id: String!) { comment(id: $id) { id parent { id } issue { id } } }"
REACHED = "owner-asks: main-reached"
MAIN = '''set -euo pipefail
printf '%%s\\n' %(reached)s >&2
cd -- "$1"
home=$1
budget=$2
shift 2
exec env JARVIS_OWNER_ASK_MAIN=1 JARVIS_OWNER_ASK_BUDGET="$budget" "$BASH" .agents/skills/jarvis/scripts/jarvis-session owner-asks "$@" --home "$home"
''' % {"reached": shlex.quote(REACHED)}


class Unavailable(ValueError):
    """The source or consistency evidence needed for an answer is unread.

    FIELDS join the public unavailable result, for the caller's next step."""
    def __init__(self, cause, diagnostic=None, fields=None, *, interrupted=None):
        super().__init__(cause)
        self.diagnostic = diagnostic
        self.fields = fields or {}
        self.interrupted = interrupted


class DeliveryTrace:
    """Track delivery timing and attribute errors to their own attempt."""

    def __init__(self):
        self.started = time.monotonic()
        self.deadline = None
        self.origin_deadline = None
        self.timed_out = False
        self.steps = []
        self.ssh_reads = []
        self.lock = threading.Lock()

    def record(self, step, destination, started, ended, deadline):
        with self.lock:
            self.steps.append((step, destination, started, ended, deadline))

    def record_ssh(self, destination, phases, ended, deadline):
        with self.lock:
            self.ssh_reads.append((destination, phases, ended, deadline))

    @contextmanager
    def step(self, step, destination, deadline, *, started=None):
        if started is None:
            started = time.monotonic()
        try:
            yield
        except (Unavailable, watch.Failure, OSError) as error:
            # One pass shares its timeline across destination workers. The
            # error carries the step until the caller builds its result row.
            if not hasattr(error, "delivery_step"):
                error.delivery_step = step
            record = error.diagnostic if isinstance(error, Unavailable) else getattr(error, "record", None)
            if (record or {}).get("key", [])[1:2] == ["timeout"]:
                self.timed_out = True
            raise
        finally:
            self.record(step, destination, started, time.monotonic(), deadline)

    @staticmethod
    def undelivered(item, error, fallback_step):
        # Receipt validation can fail after the timed command returned.
        row = {"id": item, "cause": str(error), "step": fallback_step}
        while error is not None:
            row["step"] = getattr(error, "delivery_step", row["step"])
            error = error.__cause__
        return row

    def report(self):
        ended = time.monotonic()
        timed_out = self.timed_out or (self.deadline is not None and ended >= self.deadline)
        # The home load check uses a confirmed pass's phase timings.
        if not timed_out and os.environ.get("JARVIS_OWNER_ASK_TRACE") != "1":
            return

        def offset(stamp):
            return None if stamp is None else round(stamp - self.started, 6)

        steps = [{"step": step, "destination": dest, "start_s": offset(start),
                  "duration_s": round(end - start, 6), "deadline_s": offset(deadline)}
                 for step, dest, start, end, deadline in self.steps]
        for dest, phases, ended_at, deadline in self.ssh_reads:
            steps.extend({"step": step, "destination": dest, "start_s": offset(start),
                          "duration_s": round(end - start, 6), "subprocess_deadline_s": offset(deadline)}
                         for step, start, end in mailbox_phases(phases, ended_at))
        steps.sort(key=lambda row: row["start_s"])
        record = "timeout" if timed_out else "timing"
        print("jarvis-session: owner-asks-" + record + "=" + encoded({
            "deadline_s": offset(self.deadline), "origin_deadline_s": offset(self.origin_deadline),
            "duration_s": offset(ended), "steps": steps,
        }), file=sys.stderr)


class CollectionTrace(DeliveryTrace):
    def __init__(self, deadline):
        super().__init__()
        self.deadline = deadline
        self.mailbox_reads = []
        self.root_scans = []
        self.failure_timing = None

    def offset(self, stamp):
        return None if stamp is None else round(stamp - self.started, 6)

    @staticmethod
    def seconds(start, end):
        return round(end - start, 6) if start is not None and end is not None and end >= start else None

    def record_mailboxes(self, destination, marks):
        # Stderr is observed independently of the ordered stdout frames. A
        # finished worker may still be waiting behind another mailbox's output.
        phases = marks.pop("", {})
        with self.lock:
            if "roots-start" in phases:
                received, start, _ = phases["roots-start"]
                _, finish, _ = phases.get("roots-end", (None, None, None))
                self.root_scans.append({"step": "resolve-mailbox-roots", "destination": destination,
                                        "start_s": self.offset(received), "seconds": self.seconds(start, finish)})
            for root, times in marks.items():
                if "start" not in times:
                    continue
                received, start, _ = times["start"]
                _, finish, status = times.get("finish", (None, None, None))
                output_received, output, _ = times.get("output", (None, None, None))
                self.mailbox_reads.append({"destination": destination, "root": root, "start_received_s": self.offset(received),
                                           "seconds": self.seconds(start, finish), "exit_status": status,
                                           "output_received_s": self.offset(output_received), "output_wait_s": self.seconds(finish, output)})

    def results(self, failed):
        steps = [(step, dest, start, end) for step, dest, start, end, _ in self.steps]
        for dest, phases, ended, _ in self.ssh_reads:
            steps.extend((step, dest, start, end) for step, start, end in mailbox_phases(phases, ended))
        phases = [{"step": step, "destination": dest, "start_s": self.offset(start), "seconds": round(end - start, 6)}
                  for step, dest, start, end in steps] + self.root_scans
        operation = "owner-asks-read-timing"
        record = redacted({"deadline_s": self.offset(self.deadline), "duration_s": self.offset(time.monotonic()),
                           "steps": sorted(phases, key=lambda row: row["start_s"]),
                           "mailboxes": sorted(self.mailbox_reads, key=lambda row: row["start_received_s"])}, operation)
        if failed:
            self.failure_timing = record
        else:
            print("jarvis-session: " + operation + "=" + encoded(record), file=sys.stderr)


def source_failure(operation, destination, error, *, mailbox_read=False):
    record = dict(watch.failure(operation, error).record, destination=destination)
    if mailbox_read and record["key"][1:] == ["refusal", "lock-failed"]:
        record["phase"] = "mailbox-lock-wait"
        return Unavailable("The request could not acquire the mailbox lock at " + destination + ".", record)
    if mailbox_read and record["key"][1] == "timeout":
        step = READ_PHASES.get(record.get("phase"), operation)
        interrupted = error.__cause__ if isinstance(error, watch.Failure) else error
        return Unavailable("The request reached its deadline during " + step + " at " + destination + ".", record,
                           interrupted=interrupted)
    return Unavailable("The required " + operation + " evidence at " + destination + " could not be read.", record)


def mailbox_lock_refusal(result):
    return result.returncode == 2 and result.stdout.rsplit("\n", 2)[-2:] in (
        [LOCK_REFUSAL, ""], [LOCK_EXPIRY, ""])


def read_marker(phase):
    return "echo " + shlex.quote(READ_PHASE_PREFIX + phase) + " >&2"


def read_phase(line):
    phase = line[len(READ_PHASE_PREFIX):]
    return phase if line.startswith(READ_PHASE_PREFIX) and phase in READ_PHASES else None


def mailbox_phases(phases, ended):
    ends = [*phases.values(), ended][1:]
    for (step, start), end in zip(phases.items(), ends):
        yield step, min(start, ended), min(end, ended)


def timed_mailbox_read(argv, data, operation, timeout, *, trace=None, destination=None, cwd=None):
    start = time.monotonic()
    deadline = start + timeout
    phases = {"ssh-start": start} if cwd is None else {}
    marks = {}
    stopped = threading.Event()
    with tempfile.TemporaryFile(mode="w+") as stderr:
        # The regular file lets the observer finish even if an SSH helper still holds stderr.
        def observe():
            offset = 0
            partial = b""
            size = None
            while True:
                if size is None and stopped.wait(0.01):
                    size = os.fstat(stderr.fileno()).st_size
                if size is not None and offset == size:
                    return
                count = min(65536, size - offset) if size is not None else 65536
                chunk = os.pread(stderr.fileno(), count, offset)
                offset += len(chunk)
                *lines, partial = (partial + chunk).split(b"\n")
                for line in lines:
                    line = line.decode(errors="replace")
                    phase = read_phase(line)
                    if phase is not None and "mailbox-read" not in phases:
                        phases.setdefault(phase, time.monotonic())
                    if isinstance(trace, CollectionTrace) and line.startswith(READ_TIMING_PREFIX):
                        fields = line[len(READ_TIMING_PREFIX):].split(" ", 3)
                        if len(fields) == 4:
                            step, stamp, status, root = fields
                            root = root.replace("%0D", "\r").replace("%0A", "\n").replace("%25", "%")
                            stamp = float(stamp) if re.fullmatch(r"[0-9]{1,16}(\.[0-9]{1,12})?", stamp) else None
                            status = int(status) if re.fullmatch("[0-9]{1,3}", status) else None
                            marks.setdefault(root, {})[step] = (time.monotonic(), stamp, status)

        with ThreadPoolExecutor(max_workers=1) as observer:
            watching = observer.submit(observe)
            expired = None
            try:
                options = {"cwd": cwd} if cwd is not None else {}
                result = subprocess.run(argv, input=data, text=True, stdout=subprocess.PIPE, stderr=stderr, **options,
                                        timeout=max(0, deadline - time.monotonic()))
            except subprocess.TimeoutExpired as error:
                end = min(time.monotonic(), deadline)
                result = expired = error
            else:
                if trace is not None:
                    end = time.monotonic()
            finally:
                stopped.set()
            watching.result()
        if trace is not None:
            trace.record_ssh(destination, phases, end, deadline)
            if isinstance(trace, CollectionTrace):
                trace.record_mailboxes(destination, marks)
        stderr.seek(0)
        result.stderr = "\n".join(line for line in stderr.read().split("\n")
                                  if read_phase(line) is None and not line.startswith(READ_TIMING_PREFIX))
        if expired is not None:
            failure = watch.failure(operation, expired)
            if phases:
                elapsed = {step: round(finish - begin, 3) for step, begin, finish in mailbox_phases(phases, end)}
                failure.record.update(phase=next(reversed(phases)), elapsed_seconds=elapsed)
            raise failure from expired
        return result


def diagnostic_record(error, operation, **context):
    record = error.diagnostic if isinstance(error, Unavailable) else watch.failure(operation, error).record
    if record is None:
        if not context:
            return
        record = watch.failure(operation, error).record
    return redacted({**context, **record}, operation)


def redacted(record, operation):
    # Dependency diagnostics can quote private-file values. Redact inherited
    # credentials and the shared shipped value patterns before any emission.
    try:
        lines = (watch.LIB.parents[2] / "orch/references/secret-value.ere").read_text().splitlines()
        patterns = [line for line in lines if line.strip() and not line.lstrip().startswith("#")]
        if len(patterns) != 1:
            raise ValueError("secret-pattern-invalid")
        pattern = re.compile(patterns[0], re.I | re.M)
        secrets = [value for name, value in os.environ.items() if value and
                   any(word in name.upper() for word in ("TOKEN", "SECRET", "PASSWORD", "API_KEY"))]

        def sanitized(value):
            if isinstance(value, dict):
                return {key: sanitized(item) for key, item in value.items()}
            if isinstance(value, list):
                return [sanitized(item) for item in value]
            if isinstance(value, str):
                for secret in secrets:
                    value = value.replace(secret, "[redacted]")
                return pattern.sub("[redacted]", value)[:2048]
            return value

        return sanitized(record)
    except (OSError, ValueError, re.error):
        return {"key": [operation, "diagnostic-redaction-unavailable"], "detail": "unavailable"}


def print_diagnostic(record):
    with DIAGNOSTIC_LOCK:
        print("jarvis-session: owner-asks-failure=" + encoded(record), file=sys.stderr)


def unread_warnings(failures, limit=UNREAD_WARNINGS):
    warnings = []
    for record in failures[:limit]:
        operation, *cause = record["key"]
        destination = record.get("destination", "Unknown destination")
        step = record.get("phase", operation)
        reason = " ".join(part for part in cause if part != "None")
        warning = f"{destination} · {step} · {reason}"
        roots = [record["root"]] if "root" in record else record.get("roots", [])
        unchecked = record.get("unchecked_roots", [])
        names, counts = [], []
        for paths, prefix, noun in ((roots, "", "unread mailbox root"),
                                    (unchecked, "unchecked registrations ", "unchecked registration")):
            if paths:
                names.append(prefix + ", ".join(display_path(path) for path in paths))
                counts.append(f"{len(paths)} {noun}" + ("s" if len(paths) != 1 else ""))
        if names:
            suffix = " · " + " · ".join(names)
            if len(warning) + len(suffix) > UNREAD_WARNING_CHARS:
                suffix = " · " + " · ".join(counts)
            warning = warning[:UNREAD_WARNING_CHARS - len(suffix)] + suffix
        warnings.append(warning[:UNREAD_WARNING_CHARS])
    omitted, unchecked = 0, 0
    for record in failures[len(warnings):]:
        unknown = len(record.get("unchecked_roots", []))
        omitted += len(record.get("roots", [])) or int("root" in record or not unknown)
        unchecked += unknown
    counts = []
    if omitted:
        counts.append(f"{omitted} more unread sources")
    if unchecked:
        counts.append(f"{unchecked} more unchecked " + ("registration" if unchecked == 1 else "registrations"))
    if counts:
        # vgshell reads the first field as the route, so this summary has no field separator.
        warnings.append(" and ".join(counts))
    return warnings


def unread_places(destinations, control):
    names = {}
    for destination in destinations:
        host = destination.removeprefix("ssh:")
        if destination == "local":
            name = "Jarvis main"
        elif host == control:
            name = "the control computer"
        else:
            alias = host.rsplit("@", 1)[-1]
            name = "".join(char for char in alias if char.isprintable())[:64]
        if name:
            names[name] = None
        if len(names) == 9:
            break
    return list(names)


def diagnostic(error, operation, **context):
    record = diagnostic_record(error, operation, **context)
    if record is not None:
        print_diagnostic(record)


def encoded(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


def rendered_row(row, observed):
    minutes = max(0, int((observed - instant(row["askedAt"])) / 60))
    if minutes < 1:
        age = "just now"
    elif minutes < 60:
        age = f"{minutes}m ago"
    elif minutes < 24 * 60:
        age = f"{minutes // 60}h ago"
    else:
        age = f"{minutes // (24 * 60)}d ago"
    rendered = {"question": row.get("title", row["what"]), "summary": row.get("summary", ""),
                "age": age, "asker": row["askedBy"]["name"],
                "link": row["link"], "status": row.get("statusText", ""),
                "state": row["state"]}
    if row.get("links"):
        rendered["links"] = row["links"]
    return rendered


def digest(value):
    return hashlib.sha256(encoded(value).encode()).hexdigest()


def instant(value):
    if not isinstance(value, str) or "T" not in value:
        raise ValueError("instant")
    result = datetime.datetime.fromisoformat(value.replace("Z", "+00:00"))
    if result.tzinfo is None:
        raise ValueError("offset")
    return result.timestamp()


def iso(now):
    return datetime.datetime.fromtimestamp(now, datetime.timezone.utc).isoformat()


def printable(value):
    return isinstance(value, str) and bool(value) and value.isprintable()


def http(value):
    return isinstance(value, str) and urlsplit(value).scheme in ("http", "https") and bool(urlsplit(value).netloc)


def tracker_reply_parent(route):
    # An outstanding request recorded by the old sender keeps its destination.
    return route["question"] if "question" in route else route["thread"]


class Sources:
    """The one owner of every owner-ask source read and answer.

    Each command is the caller's own package code with the caller's settings,
    run as the destination's account. A destination supplies data alone: its
    project registry and each root's mailbox files. Linear runs on the main,
    beside the caller's credentials.

    An answer goes where its ask was read, so no credential crosses machines.
    A mailbox ask's answer is data in the destination's own mailbox, written
    with no credential; whatever carries it further, that destination's own
    relay or tracker mirror, runs there with its own settings. A tracker item
    is one the main's own Linear credential read, so the same credential
    replies in the same workspace."""

    def __init__(self, session, settings):
        self.session, self.settings = session, settings
        self.origin_deadline = None
        self.trace = None
        self.control_events = None
        # Each file set is encoded at its first host read; a host read sends it once per destination and collect.
        self.closures = {}

    def call(self, target, root, package, script, args=(), shell_args=(), data=None, check=True,
             files=watch.MAILBOX_FILES, mailbox_read=False, step=None):
        """The command's result; DATA is its stdin, after a host's command and FILES' closure."""
        operation = package + "/" + script
        place = target.key + (":" + str(root) if root is not None else "")
        name = package + "/scripts/" + script
        try:
            if target.host:
                if files not in self.closures:
                    with self.step("encode-package", target.key):
                        self.closures[files] = watch.package_files(files)
                closure = self.closures[files]
                # Keep the closure out of the login shell's quoting: fish
                # turns \\ inside single quotes into \. Bash leaves the
                # stream after the bootstrap command's line for that command. With
                # DATA, the closure rides fd 3 inside the command and DATA
                # follows it, the command's own stdin.
                if data is None:
                    command, payload = watch.remote_command(closure, name, args, stdin=True, shell_args=shell_args)
                    shell = read_marker("package-start") + " && exec bash -s" if mailbox_read else "bash -s"
                    argv = watch.host_args(target, shell)
                    if mailbox_read:
                        if target.user:
                            argv[-1] = read_marker("login-shell") + " && " + argv[-1]
                        argv[-1] = "sh -c " + shlex.quote(argv[-1])
                    data = command + "\n" + payload
                else:
                    command, _ = watch.remote_command(closure, name, args, shell_args=shell_args)
                    argv = watch.host_args(target, "bash -s")
                    data = command + data
            else:
                argv = [self.session.env["JARVIS_BASH"], *shell_args, watch.LIB.parents[2] / name, *args]
            # The same clock read starts the timing and spends the call's budget.
            with self.bounded(step or operation, target.key, operation, place) as timeout:
                if mailbox_read and (target.host or isinstance(self.trace, CollectionTrace)):
                    timing = {"trace": self.trace, "destination": target.key} if self.trace is not None else {}
                    if not target.host:
                        timing["cwd"] = self.session.home
                        argv = list(map(str, argv))
                    result = timed_mailbox_read(argv, data=data, operation=operation, timeout=timeout, **timing)
                else:
                    result = watch.run(argv, None if target.host else self.session.home, data,
                                       operation=operation, timeout=timeout)
                if check and result.returncode:
                    if mailbox_read and mailbox_lock_refusal(result):
                        if self.trace is not None and result.stdout.endswith(LOCK_EXPIRY + "\n"):
                            self.trace.timed_out = True
                        raise watch.Failure(operation, "refusal", "lock-failed", result.stderr.strip())
                    raise watch.child_failure(operation, result)
            return result
        except (OSError, watch.Failure) as error:
            raise source_failure(operation, place, error, mailbox_read=mailbox_read) from error

    def effective_deadline(self):
        deadline = self.session.deadline
        if self.origin_deadline is not None:
            deadline = min(deadline, self.origin_deadline)
        return deadline

    def step(self, step, destination):
        if self.trace is None:
            return nullcontext()
        return self.trace.step(step, destination, self.effective_deadline())

    @contextmanager
    def bounded(self, step, destination, operation, place):
        if self.trace is None:
            yield self.remaining(operation, place)
            return
        started = time.monotonic()
        with self.trace.step(step, destination, self.effective_deadline(), started=started):
            yield self.remaining(operation, place, now=started)

    def remaining(self, operation=None, destination=None, *, now=None):
        deadline = self.effective_deadline()
        remaining = deadline - (time.monotonic() if now is None else now)
        if remaining <= 0:
            if self.trace is not None:
                self.trace.timed_out = True
            if operation is not None:
                error = watch.Failure(operation, "timeout", None, "The deadline elapsed before the step started.")
                raise source_failure(operation, destination, error, mailbox_read=operation == "mailbox/lane-mail")
            raise Unavailable("The request read reached its deadline.")
        return remaining

    def caller(self, package, script, args=()):
        """A read on the main with the caller home's settings: Linear and tracker settings."""
        local = watch.Destination("local", None, None)
        result = self.call(local, self.session.home, package, script, args)
        try:
            return json.loads(result.stdout)
        except ValueError as error:
            raise source_failure(package + "/" + script, "local:" + self.session.home, error) from error

    def registered(self, target):
        """Every folder the destination's registry names, all in state ok."""
        try:
            roots = []
            with self.bounded("project-list", target.key, "project-list", target.key) as timeout:
                entries = watch.destination_projects(target, timeout=timeout)
                for entry in entries:
                    if entry.state != "ok":
                        detail = f"{entry.folder}: {entry.cause}" if entry.cause else entry.folder
                        raise watch.Failure("project-list", "registration-unreadable", entry.state, detail)
                    roots.append(entry.folder)
        except watch.Failure as error:
            raise source_failure("project-list", target.key, error) from error
        return roots

    @staticmethod
    def event_cursors(history, wanted):
        cases = []
        for root, boxes in history.items():
            for box, field in (("to-overseer", "outward"), ("to-lane", "inward"), ("answers", "answers")):
                if field in boxes and (field != "answers" or boxes[field].get("replyTiming") is True):
                    count, first = watch.mailbox_header(boxes[field]["header"])
                    cases.append(f'{shlex.quote(box + ":" + root)}) saved_count={count} saved_first={shlex.quote(first)} ;;')
        asks = [f"{shlex.quote(root)}) printf '%s\\n' {shlex.join(ids)} ;;" for root, ids in (wanted or {}).items()]
        return ('save_events=true\nevent_cursor() {\n  saved_count= saved_first=\n  case "$1:$common" in\n'
                + "\n".join(cases) + '\n  esac\n}\nevent_wanted() {\n  case "$1" in\n'
                + "\n".join(asks) + "\n  esac\n}\n")

    @staticmethod
    def resume_events(read, previous):
        evidence = read.pop("eventRead")
        outward = read["outward"]
        if evidence["outwardAfter"]:
            rows = {row["id"]: row for row in previous["outward"]["rows"]}
            # Pending includes private updates folded onto earlier ask lines.
            rows.update((row["id"], row) for row in evidence["open"])
            rows.update((row["id"], row) for row in outward["rows"])
            outward["rows"] = list(rows.values())
        history = dict(previous, outward=outward)
        if "closes" in read:
            if watch.mailbox_header(evidence["inwardHeader"]) is None:
                raise ValueError("mailbox-inward-header")
            if evidence["inwardAfter"]:
                read["closes"] = {**previous["inward"]["closes"], **read["closes"]}
            history["inward"] = {"header": evidence["inwardHeader"], "closes": read["closes"]}
        elif "answered" in read:
            if watch.mailbox_header(evidence["inwardHeader"]) is None:
                raise ValueError("mailbox-inward-header")
            history["answers"] = {"header": evidence["inwardHeader"], "replyTiming": True}
        return history

    def mailboxes(self, target, roots, *, include_closes=False, selected_root=None, allow_missing=None,
                  canonical_only=(), saved=None, partial=False, pending=None, wanted=None, answers=False):
        """Owner-ask evidence from each distinct overseer mailbox, in one call per destination."""
        if not roots:
            return []
        saved = saved or {}
        future, probe_roots, probe_canonical_only = pending if pending is not None else (None, (), ())
        paths = [*probe_roots, *roots]
        history = self.control_events if target.host and target.host == self.settings.get("JARVIS_CONTROL_HOST") else None
        prior = history.copy() if history is not None else None
        with self.bounded("prepare-mailboxes", target.key, "mailbox/lane-mail", target.key) as remaining:
            if target.host:
                script = read_marker("mailbox-read") + "\n" + MAILBOX_READS
                deadline_ns = int(max(0, remaining - REMOTE_LOCK_MARGIN) * 1_000_000_000)
                clock = "relative"
            else:
                script = MAILBOX_READS
                # The session clock can have a process-local origin on macOS.
                # Give lane-mail an OS-clock deadline without restarting its budget.
                now_ns = time.clock_gettime_ns(getattr(time, "CLOCK_UPTIME_RAW", time.CLOCK_MONOTONIC))
                deadline_ns = now_ns + int(max(0, remaining - LOCAL_LOCK_MARGIN) * 1_000_000_000)
                clock = "absolute"
            closes = "true" if include_closes else "false"
            script = (f"collection_timing={'true' if isinstance(self.trace, CollectionTrace) else 'false'}\n"
                      f"include_closes={closes}\nselected_root={shlex.quote(selected_root or '')}\n"
                      f"saved_paths={'true' if allow_missing is not None else 'false'}\n"
                      f"allow_missing=({shlex.join(allow_missing or ())})\n"
                      f"canonical_only=({shlex.join(canonical_only)})\n"
                      f"partial={'true' if partial else 'false'}\n"
                      f"read_answers={'true' if answers else 'false'}\n"
                      f"probe_count={len(probe_roots)}\n"
                      f"probe_canonical_only=({shlex.join(probe_canonical_only)})\n"
                      f"skip_roots=({shlex.join(saved)})\n" + script)
            if prior is not None:
                script = self.event_cursors(prior, wanted) + script
        timeout = None
        try:
            result = self.call(target, None, "mailbox", "lane-mail", [deadline_ns, clock, *paths],
                               shell_args=["-c", script, "owner-asks"], mailbox_read=True, step="read-mailboxes")
        except Unavailable as error:
            if not partial or (error.diagnostic or {}).get("key", [])[1:2] != ["timeout"]:
                raise
            timeout = error
            unchecked = [root for root in dict.fromkeys(roots) if root not in saved]
            capture = error.interrupted if isinstance(error.interrupted, subprocess.TimeoutExpired) else None
        try:
            # A deadline may cut the last frame in the middle of an encoded character.
            if timeout:
                output = (capture.output or b"") if capture is not None else b""
                stdout = output.rpartition(b"\n")[0].decode()
                stderr = capture.stderr if capture is not None else None
            else:
                stdout, stderr = result.stdout, result.stderr
            if isinstance(stderr, bytes):
                stderr = stderr.decode(errors="replace")
            records = [json.loads(line) for line in stdout.split("\n") if line]
            answers = [record for record in records if "registered" in record]
            reads = [record for record in records if "registered" not in record]
            registered = [answer["registered"] for answer in answers]
            # Payload frames can start only after the full registration scan.
            if records != answers + reads or registered != (paths[:len(answers)] if timeout and not reads else paths):
                raise ValueError("mailbox-roots")
            # An unresolvable saved path has no payload in this checkout
            # layout. Its failure belongs to the direct read, not the registry.
            probed = {answer["mailbox"] for answer in answers[:len(probe_roots)]}
            answers = answers[len(probe_roots):]
            aliases = {}
            for answer in answers:
                canonical, path = answer["mailbox"], answer["registered"]
                if (canonical is not None and (selected_root is None or canonical == selected_root)
                        and (path not in canonical_only or canonical == path)):
                    aliases.setdefault(canonical, []).append(path)
            if len(registered) < len(paths):
                checked = {answer["registered"] for answer in answers if "failure" not in answer}
                timeout.diagnostic.update(roots=[root for root in aliases if root not in saved],
                                          unchecked_roots=[root for root in unchecked if root not in checked])
                raise timeout
            overlap = aliases.keys() & probed
            expected = [root for root in aliases if root not in saved and root not in overlap]
            if [read["root"] for read in reads] != (expected[:len(reads)] if timeout else expected):
                raise ValueError("mailbox-reads")
            updates = {}
            for read in reads:
                if "failure" in read:
                    continue
                root = read["root"]
                try:
                    read["outward"] = self.events(read["outward"])
                    if prior is not None:
                        updates[root] = self.resume_events(read, prior.get(root, {}))
                except (ValueError, TypeError, KeyError) as error:
                    failure = source_failure("mailbox/lane-mail", target.key, error)
                    failure.diagnostic["root"] = root
                    if not partial:
                        raise failure from error
                    read["failure"] = failure
            if overlap:
                _, direct, direct_failure = future.result()
                if direct_failure is not None:
                    raise direct_failure
                if not overlap.issubset(direct):
                    raise ValueError("direct-mailbox-roots")
                saved = {**saved, **{root: direct[root] for root in overlap}}
            records = {**saved, **{read["root"]: read for read in reads}}
            reads = [records[root].copy() if root in records else {"root": root, "failure": timeout} for root in aliases]
            own = next((answer["mailbox"] for answer in answers if answer["registered"] == self.session.home), None)
            for read in reads:
                read["own"] = not target.host and read["root"] == own
                read["aliases"] = aliases[read["root"]]
            # Path failures have no canonical root to cache. Keep them in the
            # result so a bad saved checkout cannot discard healthy siblings.
            reads.extend({"root": answer["registered"], "aliases": [answer["registered"]], "own": False,
                          "probe_failed": True, "missing": answer["missing"], "failure": answer["failure"]}
                         for answer in answers if "failure" in answer)
            for read in reads:
                if "failure" in read:
                    failure = read["failure"]
                    if timeout is not None and failure is timeout:
                        refusal = Unavailable(str(timeout), dict(timeout.diagnostic, root=read["root"]))
                        refusal.__cause__ = timeout
                        read["failure"] = refusal
                        continue
                    if isinstance(failure, Unavailable):
                        continue
                    operation = "mailbox/lane-mail"
                    child = subprocess.CompletedProcess([], failure["status"], failure["stdout"], failure["stderr"])
                    error = (watch.Failure(operation, "refusal", "lock-failed", child.stderr.strip())
                             if mailbox_lock_refusal(child) else watch.child_failure(operation, child))
                    if self.trace is not None and child.stdout == LOCK_EXPIRY + "\n":
                        self.trace.timed_out = True
                    refusal = source_failure(operation, target.key, error, mailbox_read=True)
                    detail = "\n".join(filter(None, ((stderr or "").strip(), error.record["detail"])))
                    refusal.diagnostic.update(root=read["root"], detail=detail)
                    read["failure"] = refusal
            if history is not None:
                history.update(updates)
        except Unavailable:
            raise
        except (ValueError, TypeError, KeyError) as error:
            if timeout:
                timeout.diagnostic["unchecked_roots"] = unchecked
                raise timeout from error
            raise source_failure("mailbox/lane-mail", target.key, error) from error
        if timeout and not reads:
            raise timeout
        return reads

    @staticmethod
    def events(text):
        lines = text.split("\n")
        if watch.mailbox_header(lines[0]) is None:
            raise Unavailable("The original mailbox read is incomplete.")
        return {"header": lines[0], "rows": [json.loads(line) for line in lines[1:] if line]}

    def read_roots(self, target):
        roots = self.registered(target)
        if not target.host and self.session.home not in roots:
            roots.append(self.session.home)
        return roots

    def destination(self, target, *, include_closes=False, presentation_read=None, partial=False, answers=False):
        mailboxes, failures = [], []
        roots = self.read_roots(target)
        saved = pending = None
        if roots and presentation_read is not None:
            future, _, _ = presentation_read
            failure = None
            if future.done():
                _, saved, failure = future.result()
            if target.host == self.settings.get("JARVIS_CONTROL_HOST", "") and (saved is None or failure is not None):
                # Both calls resolve live Git paths and assume a checkout is
                # not retargeted during the pass. A probe reads no payload.
                # Only canonical overlaps await the direct result.
                pending = presentation_read
        records = self.mailboxes(target, roots, include_closes=include_closes, saved=saved, partial=partial,
                                 pending=pending, answers=answers)
        for record in records:
            if "failure" in record:
                if not partial:
                    raise record["failure"]
                failures.append((record["failure"], record["own"]))
            else:
                mailboxes.append(self.shaped(target, record, record["own"], read_threads=not include_closes))
        return mailboxes, failures

    def shaped(self, target, record, own, *, read_threads=True):
        try:
            mailbox = {"destination": target.key, "root": record["root"],
                       "asks": [json.loads(line) for line in record["pending"].split("\n") if line],
                       "own": own, "outward": record["outward"]}
        except (ValueError, TypeError, KeyError, AttributeError) as error:
            raise source_failure("mailbox/lane-mail", target.key, error) from error
        if "closes" in record:
            mailbox["closes"] = record["closes"]
            mailbox["aliases"] = record["aliases"]
        if "answered" in record:
            mailbox["answered"] = record["answered"]
        if own and read_threads:
            mailbox["relay_threads"] = self.home_threads(mailbox["outward"])
        return mailbox

    def located(self, target, root, *, include_closes=False):
        """Read only ROOT's payload. A linked registration can name the canonical ROOT."""
        roots = self.read_roots(target)
        candidates = [root] if root in roots else roots
        selected_root = root if root not in roots else None
        return next((record for record in self.mailboxes(target, candidates, include_closes=include_closes,
                                                        selected_root=selected_root)
                     if root == record["root"] or root in record["aliases"]), None)

    def reread(self, mailbox):
        """MAILBOX, an entry of a saved collection, read again alone; None
        where no declared destination's registration resolves to its root.
        None decides no membership: a checkout moved to a new registered
        path keeps its asks under their origin. A read of the root alone
        cannot tell whether the home resolves to the same mailbox, so the
        collection's own flag stands."""
        target = self.declared(mailbox["destination"])
        if mailbox["own"] and target is not None:
            own = self.home_mailbox(target)
            return own if own is not None and own["root"] == mailbox["root"] else None
        record = None if target is None else self.located(target, mailbox["root"])
        return None if record is None else self.shaped(target, record, mailbox["own"])

    def home_mailbox(self, local):
        """The main's own mailbox can be read even if its project registry refuses."""
        return next((self.shaped(local, record, True)
                     for record in self.mailboxes(local, [self.session.home])), None)

    def home_threads(self, outward, *, required=False):
        if required or any((row.get("presentation") or {}).get("thread_ts") for row in outward["rows"]):
            try:
                return self.caller("slack", "slack", ["listen", "--root", self.session.home, "--presentation-threads"])
            except Unavailable as error:
                if required:
                    raise
                diagnostic(error, "owner-asks-presentation-threads")
        return {}

    def collect(self, requests=(), *, partial=False, include_closes=False, presentation_reads=None, answers=False):
        targets = watch.destinations(self.settings)
        presentation_reads = presentation_reads or {}
        mailboxes, failures = [], []
        home_unread, failed_reads = False, 0
        with ThreadPoolExecutor(max_workers=len(targets)) as pool:
            reads = [pool.submit(self.destination, target, include_closes=include_closes,
                                 presentation_read=presentation_reads.get(target.key), partial=partial, answers=answers)
                     for target in targets]
            for target, read in zip(targets, reads):
                try:
                    observed, unread = read.result()
                except Unavailable as error:
                    if not partial:
                        raise
                    failures.append((target.key, error))
                    failed_reads += 1
                    if target.key == "local" and len(targets) > 1:
                        try:
                            own = self.home_mailbox(target)
                        except Unavailable:
                            home_unread = True
                        else:
                            if own is not None:
                                mailboxes.append(own)
                                for key in ("roots", "unchecked_roots"):
                                    if error.diagnostic and key in error.diagnostic:
                                        error.diagnostic[key] = [root for root in error.diagnostic[key]
                                                                 if root not in (self.session.home, own["root"])]
                else:
                    mailboxes.extend(observed)
                    failed_reads += bool(unread and not observed)
                    for error, own in unread:
                        failures.append((target.key, error))
                        home_unread |= own
        if isinstance(self.trace, CollectionTrace):
            self.trace.results(bool(failures))
        if failed_reads == len(targets):
            for destination, error in failures[1:]:
                diagnostic(error, "owner-asks-read", destination=destination)
            raise failures[0][1]
        source = {"mailboxes": mailboxes}
        if failures:
            source["failedDestinations"] = list(dict.fromkeys(destination for destination, _ in failures))
            source["unreadMailboxes"] = [[destination, (error.diagnostic or {}).get("root")]
                                         for destination, error in failures]
            source["readFailures"] = [diagnostic_record(error, "owner-asks-read", destination=destination)
                                      for destination, error in failures]
        if home_unread:
            source["homeUnread"] = True
        return source

    def deliver(self, route, body, key, retry):
        """Add BODY to the conversation ROUTE names once per KEY: True once it
        stands there, False where the mailbox ask closed first. Unavailable
        while the outcome is unknown, which a retry with KEY settles."""
        try:
            if route["source"] == "mailbox":
                return self.answer(route, body, key)
            # A retry recorded before the list migration keeps its original destination.
            return self.reply(route, body, key, retry)
        except (Unavailable, ValueError, TypeError, KeyError) as error:
            raise Unavailable(DELIVERY_UNCONFIRMED, error.diagnostic if isinstance(error, Unavailable)
                              else watch.failure("owner-asks-delivery", error).record) from error

    def answer(self, route, body, key, delivery=None):
        # lane-mail judges a repeated delivery id under the mailbox lock and
        # names the answer that landed, before it judges closure. Reply and
        # Done carry the owner's own text from the console, so the answer
        # records the owner as its sender.
        if delivery is None:
            delivery = CONSOLE_DELIVERY + key
        args = ["--re", route["ask"], "--delivery-id", delivery, "--sender", "owner"]
        if key is None and route.get("presenter"):
            args += ["--presenter", route["presenter"]]
        target = self.target(route["destination"])
        result = self.mailbox(target, route["root"], "send", args, data=body, check=False)
        if watch.send_receipt(result, delivery):
            return True
        if result.returncode == 2 and CLOSED.match(result.stderr):
            return False
        raise source_failure("mailbox/lane-mail", target.key + ":" + route["root"], watch.child_failure("mailbox/lane-mail", result))

    def declared(self, key):
        return next((target for target in watch.destinations(self.settings) if target.key == key), None)

    def target(self, key):
        target = self.declared(key)
        if target is None:
            raise Unavailable("The ask's destination is no longer declared.")
        return target

    def mailbox(self, target, root, verb, args=(), data=None, check=True):
        script = MAILBOX_CALL if data is None else MAILBOX_ANSWER
        return self.call(target, root, "mailbox", "lane-mail", [root, verb, *args],
                         shell_args=["-c", script, "owner-asks"], data=data, check=check,
                         step="lane-mail/" + verb if self.trace is not None else None)

    def runtime_identity(self):
        packages = watch.LIB.parents[2]
        with self.step("runtime-key", "local"):
            identity = watch.checked([self.session.env["JARVIS_BASH"], "-c", RUNTIME_IDENTITY, "owner-asks",
                                      packages / "agent-runtime/scripts/lib/key.sh", packages / "orch/runtime"],
                                     self.session.home, operation="owner-asks-runtime-key",
                                     timeout=self.remaining()).strip()
        match = re.fullmatch(r"([0-9a-f]{64})(?:\n([0-9]+))?", identity)
        if match is None:
            raise watch.Failure("owner-asks-runtime-key", "invalid-identity", "", identity)
        return match.group(1), match.group(2) or ""

    def require_retention(self, target, root, held):
        """Prove ROOT's watches keep the reply binding, else raise the presentation
        hold, its public result carrying HELD."""
        operation = "owner-asks-retention"
        context = {"destination": target.key, "root": root}
        try:
            if target.host:
                runtime = ""
                key, generation = self.runtime_identity()
            else:
                runtime = str(watch.LIB.parents[2] / "orch/scripts/orch-runtime")
                key, generation = "", ""
            result = self.call(target, root, "mailbox", "lane-mail", [root, runtime, key, generation],
                               shell_args=["-c", ORIGIN_RETENTION, "owner-asks"], check=False,
                               files=RETENTION_FILES)
        except watch.Failure as error:
            raise Unavailable(PRESENTATION_HELD, dict(error.record, **context), held) from error
        except Unavailable as error:
            raise Unavailable(PRESENTATION_HELD, error.diagnostic, held) from error
        if result.returncode:
            record = watch.child_failure(operation, result).record
            if record["key"] == [operation, "refusal", "runtime-absent"]:
                held = dict(held, missingRuntime="orch-runtime-" + key)
            raise Unavailable(PRESENTATION_HELD, dict(record, **context), held)
        try:
            reply = json.loads(result.stdout)
            proof = reply["result"]
            inventory, retention, causes = proof["inventory"], proof["retention"], proof["causes"]
            if (reply["ok"] is not True or inventory not in ("complete", "incomplete")
                    or retention not in ("proved", "unproved") or not isinstance(causes, list)
                    or not all(isinstance(cause, str) for cause in causes)):
                raise ValueError("invalid retention proof")
        except (ValueError, TypeError, KeyError) as error:
            raise Unavailable(PRESENTATION_HELD, dict(context, key=[operation, "invalid-reply"]), held) from error
        if inventory != "complete" or retention != "proved":
            raise Unavailable(PRESENTATION_HELD, dict(context, key=[operation, "unproved"],
                                                      inventory=inventory, causes=causes), held)

    def reserve_original(self, target, root, ask_id):
        try:
            self.mailbox(target, root, "reserve", ["--id", ask_id])
        except Unavailable as error:
            if (error.diagnostic or {}).get("key") == ["mailbox/lane-mail", "refusal", "resolved-already"]:
                raise Unavailable("The original owner ask is already closed.", error.diagnostic) from error
            raise

    def present(self, destination, root, ask_id, reserved=False):
        """Claim the original ask and send one notice from the home relay."""
        target = self.target(destination)
        record = self.located(target, root)
        if record is None:
            raise Unavailable("The original owner mailbox is not registered on this destination.")
        root, pending = record["root"], record["pending"]
        original = next((row for row in map(json.loads, filter(None, pending.split("\n")))
                         if row["id"] == ask_id), None)
        if original is None:
            # Pending omits closed asks. The mailbox reserve operation can
            # report whether this ask already closed or is unknown.
            if reserved:
                self.reserve_original(target, root, ask_id)
            raise Unavailable("The original owner ask is unavailable.")
        home, local = self.session.home, self.target("local")
        presenter = "jarvis-" + digest([original.get("origin") or [destination, root], ask_id, home])

        def apply_reservation(claim):
            if (reserved or (claim or {}).get("reserved")) and not original.get("reserved"):
                self.reserve_original(target, root, ask_id)
                original["reserved"] = True

        receipt = original.get("presentation")
        status = None
        if receipt is not None:
            status = self.presentation_status(target, root, ask_id, receipt, original.get("origin"))
            if receipt["presenter"] != presenter:
                return {"v": 1, "kind": "already-presented", **status}
        confirmed = status is not None and status["delivery"] == "confirmed"
        if not confirmed:
            delivery_id = original.get("delivery_id")
            if isinstance(delivery_id, str) and forward.SPOKEN_ASK.fullmatch(delivery_id):
                raise Unavailable("This spoken question stays in its original mailbox. "
                                  "If Slack is unavailable, open the owner's console.")
            # A held ask goes to the owner as a copy in the home's own mailbox,
            # whose source_ref names this original's row, so the list shows one.
            held = {"sourceRef": encoded(ask_identity(destination, root, original))}
            try:
                self.require_retention(target, root, held)
                if target.host or root != home:
                    self.require_retention(local, home, held)
            except Unavailable:
                # The mailbox checks closure when reserving, even if pending
                # already showed a reservation. A manual copy needs an open ask.
                if reserved:
                    self.reserve_original(target, root, ask_id)
                raise
        if receipt is None:
            apply_reservation(None)
            args = ["--id", ask_id, "--presenter", presenter]
            if reserved:
                args.append("--reserved")
            receipt = json.loads(self.mailbox(target, root, "present", args).stdout)
        if receipt["presenter"] == presenter:
            apply_reservation(receipt)
        if not confirmed:
            status = self.presentation_status(target, root, ask_id, receipt, original.get("origin"))
        if receipt["presenter"] != presenter or status["delivery"] == "confirmed":
            return {"v": 1, "kind": "already-presented", **status}
        # Linear needs the successor's claim before the mailbox can close the predecessor.
        predecessor = self.replacement_parent(target, root, original)
        route = {"destination": destination, "root": root, "ask": ask_id}
        if original.get("origin"):
            route["origin"] = original["origin"]
        notice = {"route": route, "question": original}
        if predecessor:
            notice["ref"] = predecessor
        self.mailbox(local, home, "present", ["--id", presenter, "--presenter", presenter], data=encoded(notice))
        return {"v": 1, "kind": "presented", **status}

    def replacement_parent(self, target, root, original):
        replaces = original.get("replaces") or []
        if not replaces:
            return None
        mailbox, error = self.read_presentation_mailbox(target, root)
        if error is not None:
            raise error
        if mailbox is None:
            raise Unavailable("The replacement's originating mailbox could not be read.")
        predecessor = replaces[0]["id"]
        close = mailbox["closes"].get(predecessor)
        if close is None:
            raise Unavailable("The replacement is waiting for the original ask to close.")
        if close.get("replaced_by") != original["id"]:
            return None
        earlier = {row["replaced_by"]: ask for ask, row in mailbox["closes"].items() if row.get("replaced_by")}
        for ask in replacement_lineage(predecessor, earlier):
            previous = mailbox["asks"].get(ask) or {}
            receipt = previous.get("presentation") or {}
            if PRESENTATION_ID.fullmatch(receipt.get("presenter", "")):
                return receipt["presenter"]
        return None

    def presentation_status(self, target, root, ask_id, receipt, origin=None):
        presenter = receipt["presenter"]
        thread = None
        if presenter.startswith("slack:"):
            if not target.host:
                witnesses = self.home_threads({"rows": [{"presentation": receipt}]})
                binding = matching_thread(receipt, witnesses.get(ask_id))
                thread = binding["url"] if binding else None
        else:
            try:
                home = self.session.home
                outward = self.events(self.mailbox(self.target("local"), home, "events", ["--box", "to-overseer"]).stdout)
                mailbox = {"destination": "local", "root": home, "own": True, "outward": outward,
                           "relay_threads": self.home_threads(outward)}
                links = presentation_links([mailbox])
                thread = links.get((origin, ask_id, presenter)) or links.get((target.key, root, ask_id, presenter))
            except Unavailable as error:
                diagnostic(error, "owner-asks-presentation-threads")
        return {"presentation": {"presenter": presenter, "at": receipt["at"]}, "thread": thread,
                "delivery": "confirmed" if thread else "unconfirmed"}

    def deliver_presented(self):
        local, home = self.target("local"), self.session.home
        outgoing = self.events(self.mailbox(local, home, "events", ["--box", "to-overseer"]).stdout)["rows"]
        incoming = self.events(self.mailbox(local, home, "events", ["--box", "to-lane"]).stdout)["rows"]
        originals = {row["id"]: row["presentation"] for row in outgoing
                     if row["kind"] == "notice" and (row.get("presentation") or {}).get("route")}
        replies = []
        for reply in incoming:
            parent = reply.get("parent") or {}
            notice = parent.get("envelope")
            if (notice in originals and reply["kind"] == "directive" and reply.get("from") == "owner"
                    and parent.get("author") == "bot" and reply.get("delivery_id") and not reply.get("owner_delivered")):
                replies.append((notice, reply))
        queued = {notice for notice, _ in replies}
        settled = {row["ref"] for row in outgoing if row.get("owner_followup") in ("resolution", "replacement")}
        pending = {key: presentation for key, presentation in originals.items()
                   if key in queued or (key not in settled and PRESENTATION_ID.fullmatch(key))}
        # Only the readers have the earlier cutoff. A verified mailbox can
        # receive its answer while unrelated readers still have work.
        origins = Sources(self.session, self.settings)
        origins.origin_deadline = self.session.deadline - DELIVERY_WRITE_MARGIN
        origins.trace = self.trace
        origins.control_events = self.control_events
        if self.trace is not None:
            self.trace.origin_deadline = origins.origin_deadline
        verified, refused, remaining, undelivered = {}, set(), replies, []
        writers, jobs = {}, []
        with ExitStack() as stack:
            for routes, unread in origins.presented_routes(pending):
                verified.update(routes)
                refused.update(item["id"] for item in unread)
                undelivered.extend(unread)
                ready, remaining = ready_replies(remaining, pending, verified, refused)
                for destination, batch in ready.items():
                    if destination not in writers:
                        writers[destination] = stack.enter_context(ThreadPoolExecutor(max_workers=1))
                    jobs.append(writers[destination].submit(self.deliver_verified, local, home, batch))
        sent_ids = set()
        for job in jobs:
            sent, failed = job.result()
            sent_ids.update(sent)
            undelivered.extend(failed)
        delivered = [reply["id"] for _, reply in replies if reply["id"] in sent_ids]
        with self.step("presented-outcomes", "local"):
            outcomes, bindings, failures = self.presented_outcomes(local, home, verified, outgoing)
        return {"v": 1, "kind": "deliveries", "delivered": delivered, "undelivered": undelivered + failures,
                "followups": outcomes, "bindings": bindings}

    def deliver_verified(self, local, home, replies):
        delivered, undelivered = [], []
        for notice, reply, (presentation, ask, close) in replies:
            if ask is None:
                route = presentation["route"]
                diagnostic(watch.Failure("owner-asks-deliver", "closed", "original-ask-missing",
                                         "The closed original ask is absent from the mailbox."),
                           "owner-asks-deliver", presentation=notice, reply=reply["id"],
                           destination=route["destination"] + ":" + route["root"])
                continue
            route = dict(presentation["route"], presenter=presentation["presenter"])
            delivery = reply["delivery_id"]
            step = "lane-mail/send"
            try:
                if not self.answer(route, reply["text"], None, delivery):
                    raise Unavailable("The original ask is unavailable.")
                step = "lane-mail/present"
                self.mailbox(local, home, "present", ["--id", reply["id"], "--owner-delivered"])
                delivered.append(reply["id"])
            except Unavailable as error:
                diagnostic(error, "owner-asks-deliver", presentation=notice, reply=reply["id"],
                           destination=route["destination"] + ":" + route["root"])
                # A proved close quiets the warning. The queued reply still
                # needs an origin receipt before the home marks it delivered.
                if not close or not (route.get("origin") or PRESENTATION_ID.fullmatch(notice)):
                    undelivered.append(DeliveryTrace.undelivered(reply["id"], error, step))
        return delivered, undelivered

    def presented_routes(self, notices):
        groups, missing = {}, {}
        for notice, presentation in notices.items():
            route = presentation["route"]
            roots = groups.setdefault(route["destination"], {})
            roots.setdefault(route["root"], []).append((notice, presentation))
        # Roots on one destination share its worker. A slow SSH or registry
        # read cannot spend another destination's chance to read its origins.
        with ThreadPoolExecutor(max_workers=len(groups) + 1) as pool:
            direct = {}
            for destination, roots in groups.items():
                stable = [root for root, group in roots.items() if any(p["route"].get("origin") for _, p in group)]
                canonical = [root for root in stable if all(p["route"].get("origin") for _, p in roots[root])]
                future = pool.submit(self.read_presentation_groups, destination, roots, stable, canonical)
                direct[destination] = (future, list(roots), canonical)
            reads = {future for future, _, _ in direct.values()}
            lookup = candidates = lookup_error = None
            while reads:
                done, reads = wait(reads, return_when=FIRST_COMPLETED)
                for read in done:
                    observed, unread = {}, []
                    if read is lookup:
                        try:
                            records = lookup.result()["mailboxes"]
                        except Unavailable as error:
                            lookup_error = error
                        else:
                            candidates = {
                                (record["destination"], record["root"]): presentation_mailbox(record["destination"], record, record["outward"])
                                for record in records
                            }
                    else:
                        observed, unread = self.presentation_readings(read.result()[0], missing)
                    if missing and lookup is None:
                        lookup = pool.submit(self.collect, include_closes=True, presentation_reads=direct)
                        reads.add(lookup)
                    if candidates is not None or lookup_error is not None:
                        for notice, (place, failure) in missing.items():
                            if candidates is not None:
                                mailbox, ask = moved_presentation(notices[notice], place, candidates)
                                if mailbox is not None or failure is None:
                                    observed[notice] = (mailbox, ask)
                                    continue
                            error = lookup_error or failure
                            diagnostic(error, "owner-asks-origin", presentation=notice, destination=":".join(place))
                            step = "read-mailboxes" if lookup_error is not None else "locate-mailbox"
                            unread.append(DeliveryTrace.undelivered(notice, error, step))
                        missing.clear()
                    if observed or unread:
                        resolved, unavailable = self.resolved_presentations(notices, observed)
                        yield resolved, unread + unavailable

    @staticmethod
    def presentation_readings(groups, missing):
        observed, unread = {}, []
        for destination, root, group, stable, legacy in groups:
            for notice, presentation in group:
                has_origin = bool(presentation["route"].get("origin"))
                evidence, failure = stable if has_origin else legacy
                ask = presentation_ask(evidence, presentation) if evidence else None
                key = (failure.diagnostic or {}).get("key", []) if failure else []
                terminal = key[1:2] == ["timeout"] or key == ["mailbox/lane-mail", "refusal", "lock-failed"]
                if has_origin and ask is None and not terminal:
                    missing[notice] = ((destination, root), failure)
                elif failure is not None:
                    diagnostic(failure, "owner-asks-origin", presentation=notice, destination=destination + ":" + root)
                    unread.append(DeliveryTrace.undelivered(notice, failure, "locate-mailbox"))
                else:
                    observed[notice] = (evidence, ask)
        return observed, unread

    @staticmethod
    def resolved_presentations(notices, observed):
        resolved, unread = {}, []
        for notice, (mailbox, ask) in observed.items():
            presentation = notices[notice]
            route = presentation["route"]
            close = mailbox["closes"].get(route["ask"]) if mailbox else None
            if ask is None and not close:
                error = Unavailable("The original owner mailbox could not be uniquely located.")
                unread.append(DeliveryTrace.undelivered(notice, error, "locate-mailbox"))
                continue
            route = dict(route, destination=mailbox["destination"], root=mailbox["root"])
            if close and close.get("replaced_by"):
                following = {key: row.get("replaced_by") for key, row in mailbox["closes"].items()}
                successors = list(replacement_lineage(close["replaced_by"], following))
                terminal = mailbox["asks"].get(successors[-1]) or {}
                terminal_close = mailbox["closes"].get(successors[-1])
                close = dict(close, successors=successors, terminal_closed=terminal_close is not None,
                             terminal_withdrawn=bool(terminal_close and terminal_close.get("by") == "explicit"
                                                     and not terminal_close.get("answer_id")),
                             terminal_presentation=terminal.get("presentation") or {},
                             terminal_issue=((terminal.get("projection") or {}).get("binding") or {}).get("url"))
            resolved[notice] = (dict(presentation, route=route), ask, close)
        return resolved, unread

    def read_presentation_groups(self, destination, roots, stable_roots, canonical_only):
        target = self.declared(destination)
        records, failure = [], None
        if target is not None:
            wanted = {root: [presentation["route"]["ask"] for _, presentation in group]
                      for root, group in roots.items()}
            try:
                with self.step("locate-mailbox", destination):
                    records = self.mailboxes(target, list(roots), include_closes=True, allow_missing=stable_roots,
                                             canonical_only=canonical_only, partial=True, wanted=wanted)
            except Unavailable as error:
                failure = error
        by_path = {path: record for record in records for path in record["aliases"]}
        saved = {record["root"]: record for record in records if not record.get("probe_failed")}
        groups = []
        for root, group in roots.items():
            # The original ask and presenter bind the saved canonical path.
            # A redirected path needs registration proof before it can move a stable route.
            record = by_path.get(root)
            legacy = self.presentation_evidence(destination, record) if record is not None else (None, failure)
            stable = (None, None) if record is not None and (record["root"] != root or record.get("missing")) else legacy
            groups.append((destination, root, group, stable, legacy))
        return groups, saved, failure

    def read_presentation_mailbox(self, target, root):
        try:
            with self.step("locate-mailbox", target.key):
                record = self.located(target, root, include_closes=True)
        except Unavailable as error:
            return None, error
        return self.presentation_evidence(target.key, record) if record is not None else (None, None)

    def presentation_evidence(self, destination, record):
        if "failure" in record:
            return None, record["failure"]
        try:
            return presentation_mailbox(destination, record, record["outward"]), None
        except (ValueError, TypeError, KeyError, AttributeError) as error:
            return None, source_failure("mailbox/lane-mail", destination, error)

    def presented_outcomes(self, local, home, notices, outgoing):
        sent = {row["id"] for row in outgoing}
        confirmed, bindings, unconfirmed = [], [], []

        def follow_up(key, outcomes):
            for kind, event, text in outcomes:
                event_key = digest([kind, event])
                followup_id = key + "-" + event_key
                if followup_id in sent:
                    continue
                try:
                    result = self.mailbox(local, home, "present", ["--id", key, "--presenter", key],
                                          data=encoded({"event": {"id": event_key, "kind": kind, "text": text}}))
                    if json.loads(result.stdout)["id"] != followup_id:
                        raise Unavailable("The home mailbox did not confirm the follow-up.")
                    confirmed.append(followup_id)
                except (Unavailable, ValueError, KeyError) as error:
                    diagnostic(error, "owner-asks-followups", presentation=key, followup=kind,
                               destination="local:" + home)
                    if kind != "resolution":
                        unconfirmed.append(DeliveryTrace.undelivered(key, error, "lane-mail/present"))

        successors = {key: [presentation_route_key(dict(presentation["route"], ask=ask))
                            for ask in close["successors"]]
                      for key, (presentation, _, close) in notices.items() if close and close.get("successors")}
        successor_keys = {route for routes in successors.values() for route in routes}
        successor_rows, open_rows = [], []
        for row in outgoing:
            if row["id"] in notices and not notices[row["id"]][2]:
                open_rows.append(row)
            if successor_keys:
                route = (row.get("presentation") or {}).get("route")
                if route and presentation_route_key(route) in successor_keys:
                    successor_rows.append(row)
        read_error = None
        try:
            observed = self.home_threads({"rows": open_rows + successor_rows}, required=bool(successor_rows))
        except Unavailable as error:
            observed, read_error = {}, error
            diagnostic(error, "owner-asks-presentation-threads")
        skipped_presentations = set(observed.get("skipped", ()))
        replacements, skipped = {}, set()
        for row in successor_rows:
            presentation = row["presentation"]
            route_key = presentation_route_key(presentation["route"])
            binding = matching_thread(presentation, observed.get(row["id"]))
            if row["id"] in skipped_presentations and not presentation.get("thread_ts") and not presentation.get("thread"):
                skipped.add(route_key)
            else:
                replacements[route_key] = binding["url"] if binding else None
        for key, (presentation, ask, close) in notices.items():
            if not PRESENTATION_ID.fullmatch(key):
                continue
            if close:
                routes = successors.get(key, [])
                retained = any(route in replacements for route in routes)
                if read_error is not None and retained:
                    unconfirmed.append(DeliveryTrace.undelivered(key, read_error, "slack/slack"))
                    continue
                url = next((replacements[route] for route in routes if replacements.get(route)), None)
                replacement_skipped = False
                if routes and url is None and not retained:
                    replacement_skipped = close["terminal_closed"] and routes[-1] in skipped
                    terminal = close["terminal_presentation"]
                    route = presentation["route"]
                    origin = route.get("origin") or [route["destination"], route["root"]]
                    local_presenter = "jarvis-" + digest([origin, close["successors"][-1], home])
                    other_presenter = terminal.get("presenter", local_presenter) != local_presenter
                    if close["terminal_closed"] or other_presenter:
                        issue = close.get("terminal_issue")
                        url = issue if http(issue) else ""
                follow_up(key, presentation_outcomes(ask, close, presentation, url, replacement_skipped=replacement_skipped))
                continue
            binding = matching_thread(presentation, observed.get(key))
            original = ask.get("presentation") or {}
            if binding and (original.get("thread"), original.get("thread_ts")) != (binding["url"], binding["ts"]):
                try:
                    route = presentation["route"]
                    target = self.target(route["destination"])
                    result = self.mailbox(target, route["root"], "present", ["--id", ask["id"], "--presenter", key,
                                          "--thread-url", binding["url"], "--thread-ts", binding["ts"]])
                    saved = json.loads(result.stdout)
                    if (saved["thread"], saved["thread_ts"]) != (binding["url"], binding["ts"]):
                        raise Unavailable("The originating mailbox did not confirm the Slack thread.")
                    bindings.append(ask["id"])
                except (Unavailable, ValueError, KeyError) as error:
                    diagnostic(error, "owner-asks-bindings")
                    unconfirmed.append(DeliveryTrace.undelivered(key, error, "lane-mail/present"))
            follow_up(key, presentation_outcomes(ask, None, presentation))
        return confirmed, bindings, unconfirmed

    def reply(self, route, body, key, retry):
        # KEY is the comment's own id, Linear's CommentCreateInput.id ("The
        # identifier in UUID v4 format"), unique per entity, so a resend after
        # an unanswered create cannot post twice; a retry reads it first.
        local = watch.Destination("local", None, None)
        parent = tracker_reply_parent(route)
        if retry:
            read = self.call(local, None, "linear", "linear.sh",
                             ["graphql", "--query", COMMENT_READ, "--variables", encoded({"id": key})], check=False)
            if read.returncode == 0:
                comment = json.loads(read.stdout)["comment"]
                if (comment["id"] != key or comment["issue"]["id"] != route["issueUuid"]
                        or (comment["parent"] or {}).get("id") != parent):
                    raise Unavailable("The reply identity names another comment.")
                return True
            if read.returncode != 2:
                raise source_failure("linear/linear.sh", "local", watch.child_failure("linear/linear.sh", read))
        with tempfile.NamedTemporaryFile(mode="w", dir=self.session.path.parent, suffix=".md") as file:
            file.write(body)
            file.flush()
            # The text is the owner's own, as the mailbox answer's from=owner
            # says on the other route: no agent attribution line opens it.
            result = self.call(local, None, "linear", "linear.sh", ["comments", "create", route["issueUuid"], "--parent", parent,
                                                                    "--id", key, "--no-attribution", "--body-file", file.name])
        created = json.loads(result.stdout)
        if created["success"] is not True or created["data"]["comment"]["id"] != key:
            raise Unavailable("The tracker did not confirm the reply.")
        return True


def matching(read):
    """READ's result where two runs of it match."""
    first, second = read(), read()
    if digest(first) != digest(second):
        raise Unavailable("The request sources changed during the read; refresh from the first page.")
    return second


def presentation_mailbox(destination, record, outward):
    return {"destination": destination, "root": record["root"], "closes": record["closes"],
            "aliases": record["aliases"],
            "asks": {row["id"]: row for row in outward["rows"] if row["kind"] == "ask"}}


def presentation_ask(mailbox, presentation):
    route = presentation["route"]
    ask = mailbox["asks"].get(route["ask"])
    origin = route.get("origin")
    if ask is None or not origin:
        return ask
    presenter = (ask.get("presentation") or {}).get("presenter")
    return ask if (ask.get("origin"), presenter) == (origin, presentation["presenter"]) else None


def moved_presentation(presentation, place, candidates):
    matches = [(candidate, presentation_ask(candidate, presentation)) for candidate in candidates.values()]
    matches = [(candidate, ask) for candidate, ask in matches if ask is not None]
    if len(matches) == 1:
        return matches[0]
    if matches:
        return None, None
    destination, root = place
    mailbox = next((candidate for candidate in candidates.values()
                    if candidate["destination"] == destination and (root == candidate["root"] or root in candidate["aliases"])), None)
    # A compacted ask can leave only a close at its registered path. A
    # retained ask with the same ID and a different binding disproves it.
    if mailbox is not None and presentation["route"]["ask"] not in mailbox["asks"]:
        return mailbox, None
    return None, None


def ready_replies(replies, pending, verified, refused):
    """Take verified replies in queue order without passing an earlier reply for the same mailbox."""
    ready, waiting = {}, []
    blocked, unread_legacy = set(), set()
    for notice, reply in replies:
        if notice in refused:
            continue
        saved = pending[notice]["route"]
        keys = {(saved["destination"], saved["root"])}
        if saved.get("origin"):
            keys.add(("origin", saved["origin"]))
        reading = verified.get(notice)
        if reading is not None:
            presentation, ask, _ = reading
            route = presentation["route"]
            destination = route["destination"]
            keys.add((destination, route["root"]))
            if ask and ask.get("origin"):
                keys.add(("origin", ask["origin"]))
            if keys.isdisjoint(blocked) and destination not in unread_legacy:
                ready.setdefault(destination, []).append((notice, reply, reading))
                continue
        elif not saved.get("origin"):
            # A legacy saved path may resolve to a linked checkout's common
            # root on this destination. Keep its place until that read ends.
            unread_legacy.add(saved["destination"])
        blocked.update(keys)
        waiting.append((notice, reply))
    return ready, waiting


def replacement_lineage(ask, links):
    seen = set()
    while ask and ask not in seen:
        yield ask
        seen.add(ask)
        ask = links.get(ask)


def presentation_outcomes(ask, close, presentation, replacement_url=None, *, replacement_skipped=False):
    if close:
        if not close.get("replaced_by"):
            if close.get("by") == "default":
                text = "The deadline passed. The recommended answer was used."
            elif close.get("answer_id"):
                text = "This ask is complete."
            else:
                text = "The asker withdrew this question. No answer is needed."
            yield "resolution", close["id"], text
        elif replacement_url is not None:
            withdrawn = replacement_skipped and close["terminal_withdrawn"]
            if replacement_url:
                text = f"This ask was replaced by [the new question]({replacement_url})."
                if withdrawn:
                    text += " The new question was withdrawn."
            elif withdrawn:
                text = "This ask was replaced, then the new question was withdrawn."
            elif replacement_skipped:
                text = "This ask was replaced by a newer question that closed before it was posted."
            else:
                text = "This ask was replaced by a newer question."
            yield "replacement", close["id"], text
        return
    clarification = ask.get("clarification") or {}
    if clarification.get("delivery_id") and clarification.get("text"):
        yield "clarification", clarification["delivery_id"], clarification["text"]
    current = (ask.get("projection") or {}).get("binding") or {}
    posted = ((presentation["question"].get("projection") or {}).get("binding") or {}).get("url")
    if current.get("url") != posted and http(current.get("url")):
        yield "issue", current["issue_id"], f"[{OWNER_TASK_ISSUE_LABEL}]({current['url']})"


def matching_thread(presentation, binding):
    if binding and (binding["ts"], binding["presenter"]) == (
            presentation.get("thread_ts"), presentation.get("presenter")):
        return binding
    return None


def presentation_route_key(route):
    return ((route["origin"], route["ask"]) if route.get("origin")
            else (route["destination"], route["root"], route["ask"]))


def presentation_links(mailboxes):
    links = {}
    for mailbox in mailboxes:
        for row in mailbox["outward"]["rows"]:
            presentation = row.get("presentation") or {}
            presenter = presentation.get("presenter", "")
            binding = matching_thread(presentation, mailbox.get("relay_threads", {}).get(row["id"]))
            if not binding:
                continue
            route = presentation.get("route")
            if row["kind"] == "ask" and presenter.startswith("slack:"):
                key = mailbox["destination"], mailbox["root"], row["id"], presenter
            elif mailbox["own"] and row["kind"] == "notice" and route:
                key = (*presentation_route_key(route), presenter)
            else:
                continue
            links[key] = binding["url"]
    return links


def typed_link(link):
    kind = {"Slack thread": "slack", OWNER_TASK_ISSUE_LABEL: "linear"}.get(link["label"], "other")
    return dict(link, kind=kind)


def restore_saved_links(row):
    """Normalize links retained by older versions of the question reader."""
    for link in [row["link"], *(row.get("links") or ())]:
        if link and link["label"] == "Ask issue":
            link["label"] = OWNER_TASK_ISSUE_LABEL
    if not row.get("links"):
        row.pop("links", None)
        if row["link"]:
            row["links"] = [typed_link(row["link"])]


def fit(value, limit):
    return value if len(value) <= limit else value[:limit - 1].rstrip() + "…"


def ask_readings(mailboxes):
    # One jq process for the collection, using the installed mailbox package.
    asks = [ask for mailbox in mailboxes for ask in mailbox["asks"]]
    if not asks:
        return iter(())
    formatter = Path(__file__).resolve().parents[3] / "mailbox/scripts/lib"
    operation = "mailbox/owner-ask-text"
    try:
        result = watch.run(["jq", "-ce", "-L", str(formatter),
                            'include "owner-ask-text"; map(owner_ask_text((.projection.binding.url // "") != ""))'],
                           data=encoded(asks), operation=operation, timeout=RENDER_SECONDS)
        if result.returncode:
            raise watch.child_failure(operation, result)
        readings = json.loads(result.stdout)
        if not isinstance(readings, list):
            raise ValueError("invalid formatter response")
    except (watch.Failure, ValueError) as error:
        raise Unavailable("Could not read the owner requests.", source_failure(operation, "local", error).diagnostic) from error
    if len(readings) != len(asks):
        error = watch.Failure(operation, "incomplete", None, f"Expected {len(asks)} readings, received {len(readings)}.")
        raise Unavailable("Could not load all owner requests.", source_failure(operation, "local", error).diagnostic)
    return iter(readings)


def ask_identity(destination, root, ask):
    """The owner-list identity of mailbox ASK: its recorded origin and id, else its place and id."""
    origin = ask.get("origin") if not ask.get("origin_inferred") else None
    return ["mailbox", origin, ask["id"]] if origin else ["mailbox", destination, root, ask["id"]]


def display_path(path):
    return "".join(char if char.isprintable() else ascii(char)[1:-1] for char in path)


def asker(mailbox):
    """The name the owner knows an ask in MAILBOX by. Every owner ask is from
    an overseer, so the envelope's `from` cannot tell them apart: the home's
    own overseer is Jarvis, and any other is its repository's, named by the
    last segment of the root. A folder name may hold any character but a
    slash, so each non-printable one is shown as its Python escape: the name
    is for display, and the root itself still keys the identity and the
    route."""
    if mailbox.get("own"):
        return "Jarvis"
    segment = mailbox["root"].rpartition("/")[2]
    return display_path(segment) + " overseer"


def asker_names(source, pinned=None):
    """The asker name of each ask outside the home's own mailbox, by its
    encoded identity. A name in PINNED stands: an ask with a recorded origin
    keeps its identity when its checkout moves, and the page revision digests
    the name, so the name the main first read for an ask stays until the ask
    closes."""
    pinned = pinned or {}
    names = {}
    for mailbox in source["mailboxes"]:
        if not mailbox.get("own"):
            for ask in mailbox["asks"]:
                ref = encoded(ask_identity(mailbox["destination"], mailbox["root"], ask))
                names[ref] = pinned.get(ref) or asker(mailbox)
    return names


def home_copy_refs(source):
    return {ask["source_ref"] for mailbox in source["mailboxes"] if mailbox.get("own")
            for ask in mailbox["asks"] if isinstance(ask.get("source_ref"), str)}


def source_rows(source, names=None):
    """Rows, answer routes and exceptional answer requirements, all by identity.
    NAMES, from asker_names, names each ask outside the home's own mailbox."""
    rows, routes, answer_requirements = {}, {}, {}
    def add(identity, kind, what, author, at, link, thread, route):
        instant(at)
        if (not printable(author["id"]) or not printable(author["name"])
                or link is not None and not http(link["url"])):
            raise Unavailable("An original request author or conversation link is not confirmed.")
        key = digest(identity)
        if key in rows:
            raise Unavailable("The request source contains an ambiguous duplicate identity.")
        rows[key] = {"id": key, "kind": kind, "what": what, "askedBy": author, "askedAt": at,
                     "link": link, "threadRef": digest(thread)}
        routes[key] = route
        return key

    presented_threads = presentation_links(source["mailboxes"])
    # An open copy in the home's own mailbox replaces the original its
    # source_ref names. Another mailbox's asks hide nothing from the owner.
    copied = home_copy_refs(source) | set(source.get("knownHomeCopies", ()))
    # A copy in the home's own mailbox asks the original's question, so it
    # names the original's asker while that original is in the read.
    names = asker_names(source) if names is None else names
    readings = ask_readings(source["mailboxes"])
    for mailbox in source["mailboxes"]:
        destination, root = mailbox["destination"], mailbox["root"]
        for ask in mailbox["asks"]:
            reading = next(readings)
            presentation = ask.get("presentation") or {}
            projection = ask.get("projection") or {}
            issue_url = (projection.get("binding") or {}).get("url")
            reserved = ask.get("reserved") or ask.get("draft")
            if not (mailbox.get("own") or presentation or reserved or issue_url):
                continue
            presenter = presentation.get("presenter")
            thread = (presented_threads.get((ask.get("origin"), ask["id"], presenter))
                      or presented_threads.get((destination, root, ask["id"], presenter)))
            link = {"label": "Slack thread", "url": thread} if thread else None
            if not reserved and issue_url:
                link = {"label": OWNER_TASK_ISSUE_LABEL, "url": issue_url}
            identity = ask_identity(destination, root, ask)
            if encoded(identity) in copied:
                continue
            route = {"source": "mailbox", "destination": destination, "root": root, "ask": ask["id"]}
            ask_type = ask.get("ask_type", "decision")
            what = reading["body"]
            if not mailbox.get("own"):
                name = names[encoded(identity)]
            elif isinstance(ask.get("source_ref"), str):
                name = names.get(ask["source_ref"], asker(mailbox))
            else:
                name = asker(mailbox)
            key = add(identity, "fleet-approval" if ask.get("draft") else "jarvis-ask",
                      what, {"id": ask["from"], "name": name}, ask["at"], link, identity, route)
            row = rows[key]
            # lane-mail folds the confirmed owner-projection receipt onto the
            # originating ask. Reserved approval keeps its Slack link even
            # when that receipt names an issue (including a completed issue).
            links = [typed_link({"label": label, "url": url})
                     for label, url in (("Slack thread", thread), (OWNER_TASK_ISSUE_LABEL, issue_url)) if http(url)]
            if links:
                row["links"] = links
            row["askType"] = ask_type
            if issue_url:
                row["title"], row["summary"] = reading["title"], what
            elif "summary" in reading:
                row["summary"] = reading["summary"]
            clarification = ask.get("clarification") or {}
            cause = clarification.get("cause")
            if reserved or cause == "closed-without-answer":
                answer_requirements[key] = (reserved, clarification if cause == "closed-without-answer" else None)
            if cause == "closed-without-answer":
                row["statusText"] = "Please say what you decided or did."
            elif cause == "awaiting-answer-review":
                row["statusText"] = ANSWER_REVIEW_STATUS
            if reserved:
                if not thread:
                    status = "The Slack approval thread is unconfirmed. Wait for the asker to read back the exact action."
                elif ask.get("draft") or "yes" in (ask.get("options") or ()):
                    status = "Type yes in the Slack thread after the asker reads back the exact action."
                else:
                    status = "Reply in the Slack thread with one of the offered options."
                row["statusText"] = " ".join(filter(None, (row.get("statusText"), status)))
            elif "statusText" not in row:
                if projection.get("cause"):
                    row["statusText"] = "The Owner Task issue is unconfirmed. " + str(projection["cause"])
                elif presentation and not thread and not issue_url:
                    row["statusText"] = "The Slack thread is unconfirmed."
    return rows, routes, answer_requirements


def answer_channel(delivery):
    """The channel an owner answer came through, named by its delivery identity."""
    delivery = delivery if isinstance(delivery, str) else ""
    if delivery.startswith(CONSOLE_DELIVERY):
        return "console"
    if SLACK_DELIVERY.fullmatch(delivery):
        return "slack"
    if delivery.startswith("linear:"):
        return "linear"
    return "other"


def reply_stamp(at, delivery):
    # The relay's channel:ts carries send time. The envelope's at records ingestion.
    sent_at = float(delivery.split(":", 1)[1]) if answer_channel(delivery) == "slack" else instant(at)
    return {"at": sent_at, "delivery": delivery}


def displayed_reply(record):
    return reply_stamp(record["row"]["answer"]["at"], record["delivery"])


def reply_stamps(record):
    # Older kept entries have only the displayed envelope.
    return record.get("replyStamps") or [displayed_reply(record)]


def answer_qualifies(reply, reserved, closed):
    if reply is None or (reserved and answer_channel(reply["delivery"]) != "slack"):
        return False
    return closed is None or (bool(closed.get("at")) and reply["at"] > instant(closed["at"]))


def answered_question(row):
    """What an answered row keeps of the row its question was asked in."""
    question = {key: row[key] for key in ANSWERED_FIELDS if key in row}
    question["what"] = fit(question["what"], ANSWER_CHARS)
    if "summary" in question:
        question["summary"] = fit(question["summary"], ANSWER_CHARS)
    return question


def found_answers(source, pinned):
    """The display row and reply timing evidence for each owner ask read with answers."""
    asked = {"mailboxes": [dict(mailbox, asks=[pair["ask"] for pair in mailbox.get("answered", ())])
                           for mailbox in source["mailboxes"]]}
    answers = {(mailbox["destination"], mailbox["root"], pair["ask"]["id"]): pair
               for mailbox in source["mailboxes"] for pair in mailbox.get("answered", ())}
    # A home copy names its original's asker, which this read or an earlier one holds.
    names = {**pinned, **asker_names(source, pinned), **asker_names(asked, pinned)}
    rows, routes, _ = source_rows(asked, names)
    found = []
    for key, row in rows.items():
        route = routes[key]
        pair = answers[route["destination"], route["root"], route["ask"]]
        answer = pair["answer"]
        instant(answer["at"])
        delivery = answer["delivery_id"]
        displayed = dict(answered_question(row), answer={"text": fit(answer["text"], ANSWER_CHARS),
                         "at": answer["at"], "channel": answer_channel(delivery)})
        replies = [reply_stamp(reply["at"], reply["delivery_id"]) for reply in pair.get("replies", ())]
        found.append((key, {"delivery": delivery, "row": displayed}, replies))
    return found


def keep_answers(state, found, now):
    """Merge FOUND, from found_answers, into the kept answers and bound them
    by ANSWERED_ROWS and ANSWERED_SECONDS: True where the record changed.

    The displayed row keeps its ingestion order. Its routing evidence can
    outlive a display replacement inside the same bounded entry."""
    kept = state.get("answered", {})
    before = encoded(kept)
    for record in kept.values():
        restore_saved_links(record["row"])
    for key, incoming, replies in found:
        held = kept.get(key)
        display = incoming
        if held is not None and ((held["delivery"] and held["delivery"] == incoming["delivery"])
                                 or instant(held["row"]["answer"]["at"]) > instant(incoming["row"]["answer"]["at"])):
            display = held
        displayed = displayed_reply(display)
        candidates = [displayed, displayed_reply(incoming), *replies]
        if held is not None:
            prior = reply_stamps(held)
            # A replay of the direct console delivery has the mailbox's clock.
            known = {reply["delivery"]: reply for reply in (displayed_reply(held), *prior) if reply["delivery"]}
            candidates[1:1] = prior
            candidates = [known.get(reply["delivery"], reply) for reply in candidates]
        newest = {}
        for reply in candidates:
            slack = answer_channel(reply["delivery"]) == "slack"
            if slack not in newest or reply["at"] > newest[slack]["at"]:
                newest[slack] = reply
        stamps = list(newest.values())
        if stamps != [displayed]:
            display["replyStamps"] = stamps
        else:
            display.pop("replyStamps", None)
        kept[key] = display
    recent = sorted((item for item in kept.items() if now - instant(item[1]["row"]["answer"]["at"]) <= ANSWERED_SECONDS),
                    key=lambda item: instant(item[1]["row"]["answer"]["at"]), reverse=True)
    state["answered"] = dict(recent[:ANSWERED_ROWS])
    return encoded(state["answered"]) != before


def answered_view(state, revision):
    """The kept answers, newest answer first."""
    rows = sorted((record["row"] for record in state.get("answered", {}).values()),
                  key=lambda row: (-instant(row["answer"]["at"]), row["id"]))
    return [dict(row, revision=revision, state="answered") for row in rows]


class OwnerAsks:
    def __init__(self, session, sources, clock=time.time):
        self.session, self.sources, self.clock = session, sources, clock

    def read(self):
        try:
            state = json.loads(self.session.path.read_text())
        except FileNotFoundError:
            state = {"v": 1, "home": self.session.home, "homeId": str(uuid.uuid4()), "sequence": 0, "deltas": {}, "requests": {}}
            self.session.write(state)
        if (not isinstance(state, dict) or state.get("v") != 1 or state.get("home") != self.session.home or not printable(state.get("homeId"))
                or type(state.get("sequence")) is not int or not isinstance(state.get("deltas"), dict)
                or not isinstance(state.get("requests"), dict) or not isinstance(state.get("pageSnapshots", {}), dict)
                or not isinstance(state.get("askers", {}), dict) or not isinstance(state.get("answered", {}), dict)
                or not isinstance(state.get("collection", {}), dict) or not isinstance(state.get("partialCollection", {}), dict)):
            raise Unavailable("The main home's owner-action record could not be read.")
        if "tracker" in state.get("collection", {}).get("source", {}):
            state.pop("collection", None)
            state.pop("pageSnapshots", None)
        partial = state.get("partialCollection", {}).get("source", {})
        if partial and "failedDestinations" not in partial:
            state.pop("partialCollection", None)
            state.pop("pageSnapshots", None)
        return state

    def current(self, state, source):
        pinned = state.get("askers", {})
        names = asker_names(source, pinned)
        rows, routes, answer_requirements = source_rows(source, names)
        now = self.clock()
        # Kept answers age out of their bound without a new answer.
        changed = keep_answers(state, (), now)
        # A complete read alone owns membership: an ask it no longer returns
        # was closed, compacted after closing, or sits in a root or on a host
        # no longer read.
        if "partialCollection" not in state:
            closed_keys = [key for key in state["deltas"] if key not in rows]
            for key in closed_keys:
                del state["deltas"][key]
            changed |= bool(closed_keys)
        else:
            names = {**pinned, **names}
        if names != pinned:
            state["askers"] = names
            changed = True
        if changed:
            self.session.write(state)
        own_roots = {mailbox["root"] for mailbox in source["mailboxes"] if mailbox["own"]}
        for key, row in rows.items():
            delta = state["deltas"].get(key, {})
            shown, until = self.shown(delta, now)
            if "answer" in delta:
                row["answer"] = delta["answer"]
            checking = delta.get("answer") if delta.get("checking") else None
            kept = state["answered"].get(key)
            reserved, closed = answer_requirements.get(key, (False, None))
            newest = max(reply_stamps(kept), key=lambda reply: (
                reply["at"], answer_channel(reply["delivery"]) != "slack")) if kept else None
            answered = answer_qualifies(newest, reserved, closed) or (
                checking is not None and answer_qualifies(reply_stamp(checking["at"], None), reserved, closed))
            row["waitsOn"] = "asker" if answered else "owner"
            if reserved and answered:
                row["statusText"] = ANSWER_REVIEW_STATUS
            route = routes[key]
            own = route["destination"] == "local" and route["root"] in own_roots
            allowed = not source.get("homeUnread") or own
            reason = "" if allowed else "The main home's copy status is unreadable. Refresh before acting."
            row.update(state=shown, snoozedUntil=until,
                       actions={action: {"allowed": allowed, "reason": reason} for action in ("reply", "done", "later")})
        # The revision digests what the rows and kept answers show, not the
        # raw read: a source change no row shows, such as a comment that asks
        # nothing, leaves every walk in progress reading on.
        displayed = {key: {"delivery": record["delivery"], "row": record["row"]}
                     for key, record in state["answered"].items()}
        revision = digest([state["homeId"], state["sequence"], rows, displayed])
        for row in rows.values():
            row["revision"] = revision
        return rows, routes, revision, now

    @staticmethod
    def shown(delta, now):
        """A row's state and snooze time from its delta: a live snooze, else an owner answer, else open."""
        until = delta.get("until")
        if until is not None and instant(until) > now:
            return "snoozed", until
        return "checking" if delta.get("checking") else "open", None

    def changes(self):
        """The watch's owner-ask change record as read now: its text, None where no watch wrote one, or CHANGES_UNREAD."""
        try:
            return self.session.path.with_name(watch.OWNER_ASKS_CHANGED).read_text()
        except FileNotFoundError:
            return None
        except (OSError, UnicodeError) as error:
            diagnostic(error, "owner-asks-changes")
            return CHANGES_UNREAD

    @staticmethod
    def remember(state, source, at, changes, *, older_complete=False):
        """Save source, read at AT, as the last collection. changes is the change record read before that read began."""
        collection = {"at": at, "source": source, "changes": None if changes is CHANGES_UNREAD else changes}
        if not source.get("homeUnread") and not older_complete:
            state["homeCopyRefs"] = sorted(home_copy_refs(source))
        if source.get("failedDestinations"):
            state["partialCollection"] = collection
        else:
            state["collection"] = collection
            if not older_complete:
                state.pop("partialCollection", None)

    @staticmethod
    def forget(state):
        complete = state.pop("collection", None)
        partial = state.pop("partialCollection", None)
        return complete is not None or partial is not None

    @staticmethod
    def saved(state, name="collection"):
        saved = state.get(name)
        if saved is not None and all("own" in mailbox for mailbox in saved["source"]["mailboxes"]):
            return saved
        return None

    def collection(self, state):
        """The last complete collection while it is young enough, else a new one.

        Every caller holds the home's lock, so a first page that waits on a
        running complete collection takes its result here. A change record that moved
        after a collection began ends that collection's window. A partial collection
        requires a fresh read of the registered sources to establish membership."""
        saved = self.saved(state, "partialCollection") or self.saved(state)
        changes = self.changes()
        if (saved is not None and not saved["source"].get("failedDestinations")
                and 0 <= self.clock() - saved["at"] < COLLECTION_SECONDS
                and changes is not CHANGES_UNREAD and saved.get("changes") == changes):
            return saved
        source = self.sources.collect(state["requests"].values(), partial=True, answers=True)
        # The answers ride this read alone: the saved collection keeps none.
        found = found_answers(source, state.get("askers", {}))
        for mailbox in source["mailboxes"]:
            mailbox.pop("answered", None)
        keep_answers(state, found, self.clock())
        if source.get("homeUnread"):
            previous = self.saved(state)
            source["knownHomeCopies"] = state.get("homeCopyRefs", sorted(home_copy_refs(previous["source"])) if previous else [])
        at = self.clock()
        self.remember(state, source, at, changes)
        self.session.write(state)
        return {"source": source, "at": at}

    def page(self, state, view, cursor, *, collection=None, report_failures=True, listing=True):
        snapshots = state.setdefault("pageSnapshots", {})
        offset = 0
        if cursor is None:
            if collection is None:
                collection = self.collection(state)
            source = collection["source"]
            rows, _, revision, _ = self.current(state, source)
            ordered = sorted(rows.values(), key=lambda row: (instant(row["askedAt"]), row["id"]))
            views = {"active": [row for row in ordered if row["state"] != "snoozed"],
                     "snoozed": [row for row in ordered if row["state"] == "snoozed"],
                     "answered": answered_view(state, revision)}
            # The revision digests every row, so a cursor bound to it reads
            # the same rows from any refresh that finds the same revision.
            snapshot = {"sequence": state["sequence"], "revision": revision, "observedAt": iso(collection["at"]),
                        "activeCount": len(views["active"]), "snoozedCount": len(views["snoozed"]),
                        "rows": views[view],
                        "readFailures": source.get("readFailures", []),
                        "failedDestinations": source.get("failedDestinations", [])}
        else:
            try:
                decoded = json.loads(base64.urlsafe_b64decode(cursor.encode()).decode())
                snapshot = snapshots[view]
                if (decoded[:3] != [state["homeId"], snapshot["revision"], view] or len(decoded) != 4
                        or snapshot["sequence"] != state["sequence"]
                        or type(decoded[3]) is not int or not 0 < decoded[3] < len(snapshot["rows"])):
                    raise ValueError("cursor")
                offset = decoded[3]
            except (ValueError, TypeError, UnicodeError, IndexError, KeyError):
                raise Unavailable("The page cursor is stale or invalid; refresh from the first page.",
                                  fields={"reason": "stale-cursor"})

        selected = snapshot["rows"]
        if cursor is not None:
            for row in selected[offset:offset + PAGE_ROWS]:
                restore_saved_links(row)
        failures = snapshot.get("readFailures", [])

        def without_waits(page):
            return dict(page, rows=[{key: value for key, value in row.items() if key != "waitsOn"} for row in page["rows"]])

        def result(end):
            next_cursor = (base64.urlsafe_b64encode(encoded([state["homeId"], snapshot["revision"], view, end]).encode()).decode()
                           if end < len(selected) else None)
            page = {"v": 1, "homeId": state["homeId"], "revision": snapshot["revision"], "observedAt": snapshot["observedAt"],
                    "activeCount": snapshot["activeCount"], "snoozedCount": snapshot["snoozedCount"], "rows": selected[offset:end],
                    "nextCursor": next_cursor, "complete": next_cursor is None}
            # Slack shares the page walk and keeps its existing row budget.
            return page if listing else without_waits(page)

        def fits(page):
            return len(encoded(page).encode()) + 1 <= PAGE_BYTES

        def compact_decision(page):
            rows = page["rows"]
            if len(rows) == 1 and rows[0].get("askType") == "decision":
                return dict(page, rows=[{key: value for key, value in rows[0].items() if key != "askType"}])
            return page

        def fit_text(page, text, replace):
            row, kept = page["rows"][0], None
            low, high = 1, len(text) - 1
            while low <= high:
                limit = (low + high) // 2
                candidate = dict(page, rows=[replace(row, fit(text, limit))])
                if fits(candidate):
                    kept, low = candidate, limit + 1
                else:
                    high = limit - 1
            return kept

        end = min(offset + PAGE_ROWS, len(selected))
        page = result(end)
        while not fits(page) and end > offset:
            end -= 1
            page = result(end)
        if end == offset < len(selected):
            # Give the full request and its links priority over the answer
            # preview and the redundant default decision type.
            page = without_waits(result(offset + 1))
            row = page["rows"][0]
            if not fits(page) and "answer" in row:
                kept = fit_text(page, row["answer"]["text"],
                                lambda row, text: dict(row, answer=dict(row["answer"], text=text)))
                page = kept or dict(page, rows=[{key: value for key, value in row.items() if key != "answer"}])
            if not fits(page):
                page = compact_decision(page)
            if not fits(page) and "summary" in row and "title" not in row:
                # An unbound deadline is optional when the full request needs the space.
                page = dict(page, rows=[{key: value for key, value in page["rows"][0].items() if key != "summary"}])
            if not fits(page) and row.get("links"):
                # A confirmed conversation carries the full request when
                # even the compact row has room only for a preview.
                def shorten(row, text):
                    return dict(row, what=text, **({"summary": text} if "title" in row else {}))
                page = fit_text(page, row["what"], shorten) or page
            if fits(page):
                end = offset + 1
        if end == offset and offset < len(selected) or not fits(page):
            raise Unavailable("An individual owner ask exceeds the page byte limit.")
        if failures:
            for limit in range(min(UNREAD_WARNINGS, len(failures)), -1, -1):
                page["unread"] = unread_warnings(failures, limit)
                if fits(page):
                    break
                without_waiting = without_waits(page)
                if fits(without_waiting):
                    page = without_waiting
                    break
            else:
                compact = compact_decision(without_waits(page))
                if fits(compact):
                    page = compact
                else:
                    del page["unread"]
        if listing and view != "answered" and "unread" in page and snapshot.get("failedDestinations"):
            places = unread_places(snapshot["failedDestinations"], self.sources.settings.get("JARVIS_CONTROL_HOST"))
            candidate = dict(page, unreadPlaces=places)
            if places and fits(candidate):
                page = candidate
        if cursor is None:
            # A snapshot of the same revision holds the same rows, so one
            # this refresh would not save still serves a walk in progress.
            retained = {name: previous for name, previous in snapshots.items()
                        if previous["revision"] == snapshot["revision"]}
            if not page["complete"]:
                retained[view] = snapshot
            if retained != snapshots:
                state["pageSnapshots"] = retained
                self.session.write(state)
        if report_failures:
            for failure in failures:
                print_diagnostic(failure)
        return page

    def render(self, state):
        """Walk the active and snoozed views at one reading and bound only whole rows."""
        collection = self.collection(state)
        pages = {view: self.page(state, view, None, collection=collection, report_failures=view == "active", listing=False)
                 for view in RENDER_VIEWS}
        reading = {key: pages["active"][key] for key in PAGE_READING}
        observed = instant(reading["observedAt"])
        rows = []
        document = {**reading, "rows": rows}
        failures = collection["source"].get("readFailures", [])
        if failures:
            document["unread"] = unread_warnings(failures)
        remaining = RENDER_BYTES - len((RENDER_HEADER + encoded(document) + "\n").encode())
        def walk(view, page):
            while True:
                if any(page[key] != value for key, value in reading.items()):
                    raise Unavailable("The owner-ask reading changed during the page walk. Open it again.")
                yield from ((view, row) for row in page["rows"])
                if page["complete"]:
                    break
                page = self.page(state, view, page["nextCursor"], report_failures=False, listing=False)

        # Share the command's byte budget between the two views. All pages
        # still have to agree, even after no further rows fit.
        for pair in zip_longest(*(walk(view, page) for view, page in pages.items())):
            for view, row in filter(None, pair):
                rendered = {"id": row["id"], "view": view, **rendered_row(row, observed)}
                size = len(encoded(rendered).encode()) + bool(rows)
                if size <= remaining:
                    rows.append(rendered)
                    remaining -= size
        return document

    def observed(self, state, key):
        """The observation an action on row KEY is judged at, as (at, source, older_complete, changes).

        Each mailbox read costs its own time, so two reads of every registered
        root can outlast the action's deadline. The revision covers every row,
        so the row's own mailbox, read again twice alike, replaces its entry
        in the last collection, which keeps its time and change record: no
        other mailbox was read again. Without a saved collection holding the
        row, or where no registration resolves to the row's root any more,
        every source is read. If a partial list omitted a destination, an action from an
        earlier page can still prove its saved route there."""
        partial = self.saved(state, "partialCollection")
        latest = partial["source"] if partial else None
        unread = set()
        if latest:
            places = latest.get("unreadMailboxes", [(dest, None) for dest in latest["failedDestinations"]])
            unread = {tuple(place) for place in places}

        def omitted(item):
            destination, root = item["destination"], item["root"]
            return (destination, root) in unread or (destination, None) in unread

        for saved in filter(None, (partial, self.saved(state))):
            mailboxes = saved["source"]["mailboxes"]
            route = source_rows(saved["source"])[1].get(key)
            older_complete = partial is not None and saved is not partial
            if route is None or (older_complete and not omitted(route)):
                continue
            index = next((index for index, mailbox in enumerate(mailboxes)
                          if (mailbox["destination"], mailbox["root"]) == (route["destination"], route["root"])), None)
            if index is not None:
                mailbox = matching(lambda: self.sources.reread(mailboxes[index]))
                if mailbox is not None:
                    source = dict(saved["source"], mailboxes=mailboxes[:index] + [mailbox] + mailboxes[index + 1:])
                    if older_complete:
                        # Keep recent evidence and borrow only unread mailboxes.
                        seen = {(item["destination"], item["root"]) for item in latest["mailboxes"]}
                        old = [item for item in source["mailboxes"] if omitted(item)
                               and (item["destination"], item["root"]) not in seen
                               and (not item["own"] or latest.get("homeUnread"))]
                        source["mailboxes"] = latest["mailboxes"] + old
                        if latest.get("homeUnread") and not mailbox["own"]:
                            source.update(homeUnread=True, knownHomeCopies=latest.get("knownHomeCopies", []))
                    return saved["at"], source, older_complete, saved.get("changes")
            break
        changes = self.changes()
        return self.clock(), matching(lambda: self.sources.collect(state["requests"].values())), False, changes

    def receipt(self, request, kind, state, cause=""):
        return {"v": 1, "requestId": request["requestId"], "kind": kind, "state": state, "cause": cause}

    def act(self, state, action, key, request):
        payload = {"action": action, "id": key, "request": request}
        previous = state["requests"].get(request["requestId"])
        if previous is not None:
            if previous["payload"] != payload:
                return self.receipt(request, "refused", None, "This request identity already names different content.")
            if previous["receipt"] is not None:
                return previous["receipt"]
            # A saved delivery whose outcome is unknown. Its own delivery
            # identity settles it; the revision it was sent at has moved on.
            return self.deliver(state, previous, retry=True)
        at, source, older_complete, changes = self.observed(state, key)
        # A current action reading can supply the next first page. A check
        # from an older page leaves the newer partial collection in place.
        self.remember(state, source, at, changes, older_complete=older_complete)
        rows, routes, revision, now = self.current(state, source)
        row = rows.get(key)

        def settle(kind, shown, cause=""):
            receipt = self.receipt(request, kind, shown, cause)
            state["requests"][request["requestId"]] = {"payload": payload, "receipt": receipt}
            self.session.write(state)
            return receipt

        if row is None:
            return settle("refused", None, "This ask is no longer open in the canonical source.")
        if request["expectedRevision"] != revision:
            return settle("refused", row["state"], "The ask list changed; refresh it before acting.")
        if not row["actions"][action]["allowed"]:
            return settle("refused", row["state"], row["actions"][action]["reason"])
        if action == "later":
            try:
                if instant(request.get("until")) <= now:
                    raise ValueError("past")
            except (ValueError, TypeError, OverflowError):
                return settle("refused", row["state"], "Choose a future absolute time with a timezone offset.")
            state["sequence"] += 1
            state["deltas"][key] = dict(state["deltas"].get(key, {}), until=request["until"])
            return settle("accepted", "snoozed")
        text = request.get("text", "")
        if not isinstance(text, str) or action == "reply" and not text.strip():
            return settle("refused", row["state"], "Write the reply text for the original conversation.")
        body = DONE_CLAIM + ("\n\n" + text if text.strip() else "") if action == "done" else text
        entry = {"payload": payload, "receipt": None, "route": routes[key], "body": body, "key": str(uuid.uuid4()),
                 "question": answered_question(row)}
        state["requests"][request["requestId"]] = entry
        # The intent is durable before the external effect: a crash between
        # the send and its receipt leaves a retry with the same identity.
        self.session.write(state)
        return self.deliver(state, entry, retry=False)

    def deliver(self, state, entry, retry):
        payload = entry["payload"]
        key, request = payload["id"], payload["request"]
        delivered = self.sources.deliver(entry["route"], entry["body"], entry["key"], retry)
        # Only a new read shows what the delivery settled, or that the ask had closed.
        self.forget(state)
        # The question waits beside an unconfirmed send alone; the settled
        # entry stays only as the retry receipt.
        question = entry.pop("question", None)
        if not delivered:
            entry["receipt"] = self.receipt(request, "refused", "closed",
                                            "This ask is closed in its mailbox, so this request added nothing to it.")
        else:
            # A Reply or Done leaves the ask open in its mailbox. The answer
            # replaces any snooze, and the delta keeps checking and the owner's
            # words until a complete read omits the row: the asker closed it.
            # A Later meanwhile snoozes the row and keeps both.
            state["sequence"] += 1
            answer = {"text": fit(request.get("text", ""), ANSWER_CHARS), "at": iso(self.clock())}
            state["deltas"][key] = {"checking": True, "answer": answer}
            # A delivery saved by an earlier version carries no question; the
            # next read with answers finds its answer in the mailbox.
            if question is not None:
                # The main runs with this set only for a satellite's call.
                channel = "another-computer" if os.environ.get("JARVIS_OWNER_ASK_MAIN") else "console"
                record = {"delivery": CONSOLE_DELIVERY + entry["key"], "row": dict(question, answer=dict(answer, channel=channel))}
                keep_answers(state, [(key, record, ())], self.clock())
            entry["receipt"] = self.receipt(request, "accepted", "checking")
        self.session.write(state)
        return entry["receipt"]


def main(args, session_type, refusal_type):
    trace = DeliveryTrace() if args.action == "deliver" else None
    collection_trace = None
    try:
        session = session_type(args.home)
        session.path = session.path.with_name("owner-asks.json")
        # A main called by a satellite stops at the satellite's budget for it.
        limit = RENDER_SECONDS if args.action == "render" else CALL_SECONDS
        budget = float(os.environ.get("JARVIS_OWNER_ASK_BUDGET", limit))
        started = time.monotonic()
        session.deadline = started + min(limit, budget)
        if trace is not None:
            trace.deadline = session.deadline
            trace.record("session-init", "local", trace.started, started, None)
        with trace.step("settings", "local", session.deadline, started=started) if trace else nullcontext():
            settings = watch.config(session.env["JARVIS_BASH"], session.home)
            role = watch.role(settings)
        data = sys.stdin.read() if args.action not in ("list", "render", "deliver", "present") else None
        if role.kind == "invalid":
            raise Unavailable("The main-home setting is invalid.")
        if role.kind == "satellite":
            if os.environ.get("JARVIS_OWNER_ASK_MAIN"):
                raise Unavailable("The selected main is configured as a satellite.")
            started = time.monotonic()
            argv = ["%.3f" % (session.deadline - started - TRANSPORT_SECONDS), args.action]
            if args.action == "list":
                argv += ["--view", args.view]
                if args.cursor is not None:
                    argv += ["--cursor", args.cursor]
            elif args.action == "present":
                argv += ["--id", args.id, "--destination", args.destination, "--root", args.root]
                if args.reserved:
                    argv += ["--reserved"]
            elif args.action not in ("render", "deliver"):
                argv += ["--id", args.id]
            with trace.step("main-home", "ssh:" + role.dest, session.deadline, started=started) if trace else nullcontext():
                cause, result = forward.host_call(role, session.deadline, MAIN, argv, data, reached=REACHED)
                if trace is not None and cause != "ok" and result in ("timeout", "budget-spent"):
                    trace.timed_out = True
            if cause != "ok":
                place = role.dest + ":" + role.home
                failure = source_failure("main-home", place, watch.Failure("main-home", "transport", cause, result))
                if cause == forward.MAIN_SLOW:
                    raise Unavailable("The main home at " + place + " did not answer before the satellite's deadline.",
                                      failure.diagnostic)
                raise failure
            # The main prints the same bounded public response. No local
            # copy of its state or interpretation of its receipt is kept.
            sys.stdout.write(result.stdout)
            sys.stderr.write(result.stderr.replace(REACHED + "\n", "", 1))
            return result.returncode
        owner = OwnerAsks(session, Sources(session, settings))
        if trace is not None:
            owner.sources.trace = trace
        elif args.action in ("list", "render"):
            collection_trace = owner.sources.trace = CollectionTrace(session.deadline)
        with ExitStack() as stack:
            with trace.step("session-lock", "local", session.deadline) if trace else nullcontext():
                stack.enter_context(session.locked())
            state = None
            control = settings.get("JARVIS_CONTROL_HOST")
            resume = bool(control and args.action in ("list", "render", "deliver"))
            if resume:
                with owner.sources.step("read-owner-state", "local"):
                    state = owner.read()
                target = [control, settings.get("JARVIS_CONTROL_USER") or None]
                cached = state.get("controlMailboxEvents", {})
                previous = cached.get("boxes") if isinstance(cached, dict) and cached.get("target") == target else None
                if not isinstance(previous, dict):
                    previous = {}
                owner.sources.control_events = previous.copy()
                # A refreshed page's usual write saves its mailbox evidence.
                state["controlMailboxEvents"] = {"target": target, "boxes": owner.sources.control_events}
            if args.action == "present":
                result = owner.sources.present(args.destination, args.root, args.id, args.reserved)
                state = owner.read()
                if owner.forget(state):
                    session.write(state)
            elif args.action == "deliver":
                with owner.sources.step("deliver-presented", "local"):
                    result = owner.sources.deliver_presented()
                changed = result["delivered"] or result["followups"] or result["bindings"]
                if changed or (resume and previous != owner.sources.control_events):
                    with owner.sources.step("update-owner-state", "local"):
                        if state is None:
                            state = owner.read()
                        if changed:
                            owner.forget(state)
                        session.write(state)
            elif args.action == "list":
                if state is None:
                    state = owner.read()
                result = owner.page(state, args.view, args.cursor)
            elif args.action == "render":
                result = owner.render(state if state is not None else owner.read())
            else:
                state = owner.read()
                request = json.loads(data)
                if not isinstance(request, dict) or not printable(request.get("requestId")) or not printable(request.get("expectedRevision")):
                    raise Unavailable("The action needs a printable request identity and revision.")
                result = owner.act(state, args.action, args.id, request)
        if args.action == "render":
            print(RENDER_HEADER + encoded(result))
        else:
            print(encoded(result))
        return int(bool(result.get("undelivered")))
    except (OSError, ValueError, TypeError, KeyError, RuntimeError, OverflowError, watch.DestinationRefusal, refusal_type) as error:
        diagnostic(error, "owner-asks-" + args.action)
        cause = str(error) if isinstance(error, Unavailable) else "The owner-ask operation could not read its required evidence."
        fields = error.fields if isinstance(error, Unavailable) else {}
        print(encoded({**fields, "v": 1, "kind": "unavailable", "cause": cause}))
        return 1
    finally:
        if trace is not None:
            trace.report()
        if collection_trace is not None and collection_trace.failure_timing is not None:
            # A bounded stderr capture must retain the root warnings before timings.
            print_diagnostic({"key": ["owner-asks-read", "timing"], "read_timing": collection_trace.failure_timing})
