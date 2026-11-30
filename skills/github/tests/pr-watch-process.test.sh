#!/usr/bin/env bash
# Process cost of the shipped watcher, with its pre-batch implementation as
# the must-fail control. Both consume the same offline PR rows and clock.
# The fixture is the original script from 50e8d04bb, before KEN-3891.
set -euo pipefail
TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# macOS CI deliberately runs Bash 3.2 to prove consumer compatibility.
# Its shell has no distinct subshell PIDs; the Linux leg owns this count.
if [[ -z "${BASHPID:-}" ]] || ((BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] < 401)); then
  printf 'rowless: process-count unavailable=bash-pid-tracing shell=%s\n' "$BASH_VERSION"
  exit 0
fi
. "$TEST_DIR/lib/pr-watch-fixture.sh"
. "$SKILL_ROOT/../orch/tests/lib/process-count.sh"

COUNT_DIR="$TMP_ROOT/count"
PATH="$TMP_ROOT/bin:$PATH" process_count_install "$COUNT_DIR" pr-watch.sh
mkdir -p "$TMP_ROOT/before/lib"
cp "$TEST_DIR/fixtures/pr-watch-before.txt" "$TMP_ROOT/before/pr-watch.sh"
cp "$TMP_ROOT/scripts/lib/refresh-identity.sh" "$TMP_ROOT/before/lib/"
# The original sourced two review-gate libraries. Every pass here gives
# --awaiting-after and reads healthy GitHub answers, so it reaches neither
# the settings reader nor a diagnostic.
printf '%s\n' 'rg_message() { exit 70; }' >"$TMP_ROOT/before/lib/diagnostics.sh"
printf '%s\n' 'rg_setting() { exit 70; }' >"$TMP_ROOT/before/lib/settings.sh"
chmod +x "$TMP_ROOT/before/pr-watch.sh"
ORDINARY_SETTINGS="$TMP_ROOT/ordinary-settings.toml"
printf '[env]\nPR_REVIEW_WAIT_SECS = "900"\n' >"$ORDINARY_SETTINGS"

pass_cost() { # PRS [PAGES] [MODE] [SETTINGS] sets COST, GH_CALLS, JQ_CALLS, OUT
  local rows n settings_env="" flags=(--awaiting-after 60)
  rows="$(jq -cn --argjson n "$1" --argjson r "$(pr_row 1)" '[range(1; $n + 1) as $i | $r | .number = $i]')"
  if [[ "${3:-}" == named ]]; then
    for ((n=1; n <= $1; n++)); do flags+=("$n"); done
  fi
  if [[ "${4:-}" == published ]]; then
    settings_env=";STUB_POLICY_REPO=acme/widgets;STUB_ROOT_SETTINGS=$ORDINARY_SETTINGS"
  fi
  process_count_reset "$COUNT_DIR"
  run_watch "PATH=$COUNT_DIR/bin:$TMP_ROOT/bin:$PATH;BASH_ENV=$COUNT_DIR/bash-env;STUB_OPEN_PRS=$rows;STUB_DECISION=REVIEW_REQUIRED;STUB_HEAD_DATE=$OLD;STUB_THREADS_PAGES=${2:-1}$settings_env" "${flags[@]}"
  assert_eq "$RC $(grep -c "$(printf '\tawaiting-stale\t')" <<<"$OUT" || true)" "1 $1" "$1 stale PRs print $1 lines"
  [[ -s "$COUNT_DIR/existing" && -s "$COUNT_DIR/trace" ]] || { printf 'process-count: missing-watcher-trace\n' >&2; exit 1; }
  COST="$(process_count_total "$COUNT_DIR")"
  GH_CALLS="$(process_count_total "$COUNT_DIR" gh)"
  JQ_CALLS="$(process_count_total "$COUNT_DIR" jq)"
  printf 'pass evidence: watch=%s prs=%s pages=%s mode=%s settings=%s births=%s gh=%s jq=%s\n' \
    "${WATCH_BIN#"$TMP_ROOT"/}" "$1" "${2:-1}" "${3:-list}" "${4:-absent}" "$COST" "$GH_CALLS" "$JQ_CALLS"
}

echo '=== repository policy and thread-page costs are independent of PR count ==='
for settings in absent published; do
  policy_reductions=0
  [[ "$settings" != published ]] || policy_reductions=1
  for route in 'list 1' 'named 1' 'list 2'; do
    read -r mode pages <<<"$route"
    for prs in 2 8 16; do
      pass_cost "$prs" "$pages" "$mode" "$settings"
      [[ "$prs" != 2 ]] || BASE_COST="$COST"
      workload="$mode $settings: $prs PRs with $pages thread page(s)"
      assert_eq "$COST" "$BASE_COST" "$workload starts as many processes as 2 PRs"
      assert_eq "$GH_CALLS" "$pages" "$workload uses one gh call per shared page"
      assert_eq "$JQ_CALLS" "$((pages + policy_reductions))" "$workload adds at most one repository policy reduction"
    done
  done
done

echo '=== original watcher grows with PRs on the same fixture ==='
for prs in 2 8 16; do
  WATCH_BIN="$LIVE_WATCH"
  pass_cost "$prs"
  LIVE_OUT="$OUT"
  WATCH_BIN="$TMP_ROOT/before/pr-watch.sh"
  pass_cost "$prs"
  assert_eq "$OUT" "$LIVE_OUT" "$prs PRs preserve the original attention records byte for byte"
  if [[ "$prs" == 2 ]]; then
    BEFORE_COST="$COST"
  else
    control_rc=0
    (FAIL=0; assert_eq "$COST" "$BEFORE_COST" 'original watcher keeps process cost flat' >/dev/null; [[ "$FAIL" -eq 0 ]]) || control_rc=$?
    assert_eq "$control_rc" 1 "must-fail: the original watcher grows at $prs PRs"
  fi
done

printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
