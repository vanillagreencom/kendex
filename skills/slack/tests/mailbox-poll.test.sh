#!/usr/bin/env bash
# Surface: relay mailbox reads and projection memory. Inputs: skills/slack/scripts/lib/**,
# skills/mailbox/scripts/lib/** and skills/slack/tests/lib/**.
# Fake time drives the real worker loop. The control restores the existing
# events subprocess path and fails the same idle-process assertion.
set -uo pipefail
. "$(dirname "$0")/lib/harness.sh"

sk_fake_start
while IFS='|' read -r mode transport format; do
  ROOT="$(sk_new_root "$transport-$mode-$format")"
  sk_bind "$ROOT"
  assert_eq "$RC" 0 "$mode: one root binds before measurement"
  if [ "$transport" = eyes ]; then
    sk_poll "$ROOT"
    CH="$(sk_channel "$ROOT")"
    sk_inject "$CH" U001 'Unread directive.' >/dev/null
    sk_poll "$ROOT"
    assert_eq "$RC" 0 "$mode: an unread directive waits at eyes before measurement"
  fi
  if [ "$mode" = subprocess ]; then
    sk_mutant poll-subprocess mailbox.py '        rows, _ = self\._read_events\(stream=True\)' '        code, out, err = self._run("events", "--item", "overseer")\n        if code != 0:\n            raise Refusal("lane-mail-failed", err.strip())\n        rows = [json.loads(raw) for raw in out.splitlines() if raw.strip()]'
  fi
  PROBE_RC=0
  RESULT="$(env -i PATH="$PATH" HOME="$SK_TMP/home" LANG=C PYTHONDONTWRITEBYTECODE=1 \
    GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" \
    SLACK_ORCH_DIR="$SK_ROOT/skills/orch" SLACK_BOT_TOKEN="$SK_TOKEN" \
    SLACK_OWNERS="$OWNERS" SLACK_API_URL="$SK_URL" \
    python3 "$SK_ROOT/skills/slack/tests/lib/mailbox_poll_probe.py" "${SK_BIN%/*}/lib" "$ROOT" "$transport")" || PROBE_RC=$?
  assert_eq "$PROBE_RC" 0 "$mode: the real relay runs a complete fake minute with no new mail"
  printf 'mailbox-poll: mode=%s transport=%s result=%s\n' "$mode" "$transport" "$RESULT"
  STARTS="$(jq -r .lane_mail_starts <<<"$RESULT")"
  if [ "$mode" = production ]; then
    assert_eq "$STARTS" 0 'idle relay starts no lane-mail subprocess in a fake minute'
  else
    sk_assert_red "$STARTS" 0 'control: the previous events subprocess path fails the idle-process assertion'
  fi
  sk_bin_reset
done <<'ROWS'
production|idle|current
subprocess|idle|current
production|reconnect|current
subprocess|reconnect|current
production|eyes|current
subprocess|eyes|current
ROWS

ROOT="$(sk_new_root snapshot)" || exit 1
sk_bind "$ROOT"
assert_eq "$RC" 0 'snapshot: one root binds before probing'
PROBE_RC=0
RESULT="$(env -i PATH="$PATH" HOME="$SK_TMP/home" LANG=C PYTHONDONTWRITEBYTECODE=1 \
  GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" \
  SLACK_ORCH_DIR="$SK_ROOT/skills/orch" SLACK_BOT_TOKEN="$SK_TOKEN" \
  SLACK_OWNERS="$OWNERS" SLACK_API_URL="$SK_URL" \
  python3 "$SK_ROOT/skills/slack/tests/lib/mailbox_poll_probe.py" "${SK_BIN%/*}/lib" "$ROOT" snapshot)" || PROBE_RC=$?
assert_eq "$PROBE_RC" 0 'snapshot: failed numbering does not seed; a retired snapshot closes after its last reader'
assert_eq "$RESULT" '{"numbering_refusal": true, "retired_connection_closed": true, "unchanged_body_reads": 0}' \
  'snapshot: unchanged routing reads no unrelated bodies'

projection_peak() {
  local mode="$1" scale="$2" root result probe_rc=0
  root="$(sk_new_root "projection-$mode-$scale")" || return 1
  sk_bind "$root"
  [ "$RC" -eq 0 ] || return 1
  if [ "$mode" = retained-list ]; then
    sk_store_mutant "$root" 'return (rows if stream else list(rows)), receipt' 'return list(rows), receipt' || return 1
  fi
  result="$(env -i PATH="$PATH" HOME="$SK_TMP/home" LANG=C PYTHONDONTWRITEBYTECODE=1 \
    GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" \
    SLACK_ORCH_DIR="$SK_ROOT/skills/orch" SLACK_BOT_TOKEN="$SK_TOKEN" \
    SLACK_OWNERS="$OWNERS" SLACK_API_URL="$SK_URL" \
    python3 "$SK_ROOT/skills/slack/tests/lib/mailbox_poll_probe.py" "${SK_BIN%/*}/lib" "$root" projection "$scale")" || probe_rc=$?
  [ "$probe_rc" -eq 0 ] || return "$probe_rc"
  printf 'mailbox-poll: projection=%s scale=%s result=%s\n' "$mode" "$scale" "$result" >&2
  printf '%s\n' "$result"
}

for mode in streaming retained-list; do
  SMALL="$(projection_peak "$mode" 1)" || exit 1
  LARGE="$(projection_peak "$mode" 2)" || exit 1
  # Allow up to 4 MiB of process-start and page-cache variance, not growth
  # proportional to the added 16 MiB of history.
  VERDICT="$(jq -cn --argjson small "$SMALL" --argjson large "$LARGE" '
    if ($small.history_bytes <= 0 or $large.history_bytes != 2 * $small.history_bytes
        or $small.sum_peak_bytes <= 0 or $large.sum_peak_bytes <= 0) then error("invalid peak report")
    else (([$small.sum_peak_bytes, $large.sum_peak_bytes] | max) < 128 * 1048576)
      and ($large.sum_peak_bytes - $small.sum_peak_bytes <= 4 * 1048576) end')" || exit 1
  if [ "$mode" = retained-list ]; then
    sk_assert_red "$VERDICT" true 'control: retaining the whole projection fails the peak regression'
  else
    assert_eq "$VERDICT" true 'two changed-mailbox polls match the CLI, stay under 128 MiB and stay flat when history doubles'
  fi
done

sk_summary
