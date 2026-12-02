#!/usr/bin/env bash
# Behavioral tests for run-all.sh's worker pool and its per-suite report.
# The battery runs its suites `nproc` at a time, prints one
# `start suite=<name>` line as each starts, and prints each suite's
# output whole under its header followed by one
# `suite=<name> seconds=<n> pass=<n> fail=<n>` line. One
# `total suites=<n> seconds=<n> pass=<n> fail=<n>` line follows the last
# suite, and the `<tree> tests:` verdict follows the total, <tree> being
# the name of the battery directory's parent, with one `  - <name>` line per
# red suite on a red run. Every run below is a sandbox holding a copy of
# run-all.sh and suites written here, with `nproc` stubbed on PATH, so the
# real scheduler runs over suites whose outcome and timing the case
# controls.
#
# Surfaces:
#   1. the report — each suite's start line comes once, before its output;
#      each summary shape a suite prints becomes that suite's pass and fail
#      counts, the last summary line winning, a suite that prints the
#      opt-out line stays green with no row, a suite's seconds cover its
#      own run, and a green battery exits 0
#   2. a red suite — the run exits 1, names the suite in the FAILED block,
#      prints its stdout and stderr whole under its header, and its line
#      never reads fail=0; one row per way a suite goes red, a suite that
#      exits 0 with no row among them, with the control that removes that
#      rule
#   3. the worker count — at least 2 suites overlap when nproc reports 2,
#      and exactly 4 where nproc cannot answer; at 1 no two overlap; a count
#      that is not a number refuses
#   4. the ALONE list — each suite run-all.sh names there starts only when
#      no other suite runs, and no suite starts while it runs
#   5. a signal — SIGINT or SIGHUP to the runner's process group, or SIGTERM
#      to the runner alone, ends the run and the suite it was running
#   6. a name filter — a bare one selects each suite whose name holds it,
#      one written `=name` that suite alone, and `!` rejects either way
#   7. caller lane state — an ORCH_STATE_DIR the caller set never reaches a
#      suite, which still sets its own
#   8. --battery — the suites of the directory it names run in place of the
#      runner's own, and the verdict line names that directory's tree
#   9. --alone — with --battery, the suites it names run alone, a suite
#      sharing a name with one in the runner's own ALONE list runs pooled,
#      and a name no suite file in the battery answers to refuses the run
#      before any suite starts
#  10. the bounds — one table, a row for each rule run-all.sh's header states
#      for the suite guard and RUN_ALL_DEADLINE_EPOCH, each with the
#      control that plants a defect in that rule alone; and a bound that is
#      not a number refuses
#  11. budget warnings: passing suite and job reports retain exit 0,
#      caller thresholds and margin arithmetic determine warnings, invalid
#      inputs refuse before launch, batteries emit no partial job reports,
#      and the final job mode runs no suites; each rule has a must-fail control
#  12. the process reads — the walk lists every process below a root over
#      synthetic tables, a held child reads live and a held zombie ended,
#      each with its control; every battery above holds the runner's own
#      files alone, so each run proves it starts, stops and reports with no
#      other package's library
#
# Bash 3.2 compatible.

set -uo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/git-env.sh"

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRATCH_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/run-all-parallel.XXXXXX")" ||
  { echo "mktemp failed" >&2; exit 1; }
# The fixture runner in flight (§ 5 and § 10's run_bounded) that this file
# has not reaped yet, and the pid file its suite writes. The runner leads a
# process group of its own and the suite may too, out of reach of a signal to
# this file's group, so whatever ends this file kills both, by group and by
# pid, and no fixture outlives it.
LIVE_RUNNER=""
LIVE_PIDFILE=""
stop_fixture() {
  local suite_pid=""
  [ -z "$LIVE_PIDFILE" ] || suite_pid="$(cat "$LIVE_PIDFILE" 2>/dev/null)"
  [ -z "$LIVE_RUNNER" ] || kill -KILL -- "-$LIVE_RUNNER" 2>/dev/null
  [ -z "$suite_pid" ] || kill -KILL -- "-$suite_pid" "$suite_pid" 2>/dev/null
}
trap 'stop_fixture; rm -rf -- "${SCRATCH_ROOT:?}"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
# Copied runners resolve github two directories above their battery.
TMP_ROOT="$SCRATCH_ROOT/fixture/tests"
mkdir -p "$TMP_ROOT"

# shellcheck source=lib/assertions.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib/assertions.sh"
source "$TEST_DIR/lib/growth-state.sh"
source "$TEST_DIR/lib/suite-process.sh"

# Waits on RUNNER, a fixture runner this file started as its own group's
# leader, under a deadline of this file's own, since a defect in the stop can
# leave the runner running: RC is its status, or hung where the deadline ended
# it. The 40 seconds clear the runner's STOP_GRACE of 10 and a row's own
# teardown. A hung runner's tree and each PID named print before the KILL to
# its group, so its red row shows what held it; a suite or holder the runner no
# longer parents is reached only by its PID.
wait_runner() { # RUNNER [PID...]
  local runner="$1" until=$((SECONDS + 40)) pids
  shift
  while kill -0 "$runner" 2>/dev/null && [ "$SECONDS" -lt "$until" ]; do sleep 0.1; done
  RC=0
  if kill -0 "$runner" 2>/dev/null; then
    pids="$({ tree_of "$runner"; printf '%s\n' "$@"; } | awk '$1 != "" && !seen[$1]++ { printf "%s%s", sep, $1; sep = "," }')"
    printf 'hung runner=%s pids=%s\n' "$runner" "$pids"
    ps -o pid,pgid,stat,command -p "$pids"
    kill -KILL -- "-$runner" 2>/dev/null
    wait "$runner" 2>/dev/null
    RC=hung
  else
    wait "$runner" 2>/dev/null || RC=$?
  fi
  LIVE_RUNNER=""
}

# A fresh battery directory holding run-all.sh, its process library and no
# suites, github's group leader at its path beside the battery's tree, and
# DIR.tmp for its TMPDIR. Nothing of orch's scripts is copied: the runner
# starts, stops and reports its suites without them.
battery() { # DIR
  mkdir -p "$1/lib" "$1.tmp"
  cp "$TEST_DIR/run-all.sh" "$1/run-all.sh"
  cp "$TEST_DIR/lib/suite-process.sh" "$1/lib/suite-process.sh"
  printf '#!/usr/bin/env bash\n:\n' >"$1/lib/git-env.sh"
  mkdir -p "$1/../../github/scripts/lib"
  cp "$TEST_DIR/../../github/scripts/lib/group-leader.sh" "$1/../../github/scripts/lib/group-leader.sh"
}

# A suite that prints BODY, if any, then ERR, if any, to stderr, and exits
# STATUS.
suite() { # DIR NAME STATUS BODY [ERR]
  {
    printf '#!/usr/bin/env bash\n'
    [[ -z "$4" ]] || printf 'printf "%%s\\n" %q\n' "$4"
    [[ -z "${5:-}" ]] || printf 'printf "%%s\\n" %q >&2\n' "$5"
    printf 'exit %s\n' "$3"
  } >"$1/$2.sh"
}

# The green roster: one suite per summary shape, and the counts it reports.
GREEN_NAMES=(shape-colon shape-words shape-short shape-unittest shape-libtest shape-rowless)
GREEN_BODIES=(
  $'pass: 1   fail: 9\npass: 3   fail: 0'
  'Results: 4 passed, 0 failed'
  'container-close: 5 pass, 0 fail'
  $'Ran 6 tests in 0.1s\n\nOK'
  'test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'
  'rowless: this host lacks what the suite measures'
)
GREEN_WANT=('pass=3 fail=0' 'pass=4 fail=0' 'pass=5 fail=0' 'pass=6 fail=0' 'pass=7 fail=0' 'pass=0 fail=0')

green_battery() { # DIR
  local i=0
  battery "$1"
  while [ "$i" -lt "${#GREEN_NAMES[@]}" ]; do
    suite "$1" "${GREEN_NAMES[i]}" 0 "${GREEN_BODIES[i]}"
    i=$((i + 1))
  done
}

# Runs a battery with nproc answering NPROC (`fail` makes it exit 1), the
# settings in its environment and each ARG after `--` on its command line, and
# leaves the combined output in $OUT and the exit status in $RC.
run_battery() { # DIR NPROC [VAR=VALUE]... [-- ARG...]
  local dir="$1" stub="$1.bin" settings=()
  mkdir -p "$stub"
  if [[ "$2" == fail ]]; then
    printf '#!/usr/bin/env bash\nexit 1\n' >"$stub/nproc"
  else
    printf '#!/usr/bin/env bash\necho %s\n' "$2" >"$stub/nproc"
  fi
  chmod +x "$stub/nproc"
  shift 2
  while [ "$#" -gt 0 ] && [ "$1" != -- ]; do
    settings+=("$1")
    shift
  done
  [ "$#" -eq 0 ] || shift
  RC=0
  OUT="$(env -i GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" PATH="$stub:$PATH" HOME="$HOME" TMPDIR="$dir.tmp" ${settings[@]+"${settings[@]}"} \
    bash "$dir/run-all.sh" "$@" 2>&1)" || RC=$?
}

started_of() { # the suites $OUT names a start line for, one a line, in start order
  printf '%s\n' "$OUT" | sed -n 's/^start suite=//p'
}

line_of() { # NAME ; that suite's report line, seconds masked
  printf '%s\n' "$OUT" | sed -n "s/^suite=$1 seconds=[0-9][0-9]* /suite=$1 seconds=N /p"
}

failed_of() { # the FAILED block's names, sorted and space-joined
  printf '%s\n' "$OUT" | sed -n 's/^  - //p' | sort | tr '\n' ' '
}

echo "=== 1. the report: every summary shape is a count, and green exits 0 ==="
B="$TMP_ROOT/green"
green_battery "$B"
run_battery "$B" 3
assert_eq "$RC" 0 "a green battery exits 0"
i=0
while [ "$i" -lt "${#GREEN_NAMES[@]}" ]; do
  assert_eq "$(line_of "${GREEN_NAMES[i]}")" "suite=${GREEN_NAMES[i]} seconds=N ${GREEN_WANT[i]}" \
    "${GREEN_NAMES[i]} reports ${GREEN_WANT[i]}"
  assert_eq "$(printf '%s\n' "$OUT" | awk -v s="start suite=${GREEN_NAMES[i]}" -v h="──── ${GREEN_NAMES[i]} ────" '
      $0 == s { n++; if (!head) before++ } $0 == h { head = 1 }
      END { print "starts=" n + 0 " before-header=" before + 0 }')" "starts=1 before-header=1" \
    "${GREEN_NAMES[i]} prints one start line, before its output"
  i=$((i + 1))
done
assert_eq "$(printf '%s\n' "$OUT" | sed -n 's/^total suites=6 seconds=[0-9][0-9]* /total suites=6 seconds=N /p')" \
  "total suites=6 seconds=N pass=25 fail=0" "the total line counts every suite and sums its counts"
assert_eq "$(ls -A "$B.tmp")" "" "the run removes the directory that held suite output"

# The lower bound is the suite's own sleep; load only makes it longer.
B="$TMP_ROOT/timed"
battery "$B"
printf '#!/usr/bin/env bash\nsleep 2\necho "pass: 1   fail: 0"\n' >"$B/timed.sh"
run_battery "$B" 3
secs="$(printf '%s\n' "$OUT" | sed -n 's/^suite=timed seconds=\([0-9][0-9]*\) .*/\1/p')"
assert_eq "rc=$RC at-least-2=$([ "${secs:-0}" -ge 2 ] && echo yes || echo "no ($secs)")" \
  "rc=0 at-least-2=yes" "a suite that sleeps 2s reports seconds of at least 2"

echo "=== 2. a red suite fails the run, under its own name ==="
RED_NAMES=(red-counted red-uncounted red-crash red-unittest red-no-rows)
RED_STATUS=(1 1 3 1 0)
RED_BODIES=(
  'pass: 2   fail: 1'
  'pass: 2   fail: 0'
  ''
  $'Ran 5 tests in 0.1s\n\nFAILED (failures=1, errors=1)'
  'no summary at all'
)
# red-counted also writes to stderr, which lands under its header after its
# stdout.
RED_ERR=('stderr-marker' '' '' '' '')
# The cause line the runner prints between a suite's output and its line.
RED_CAUSE=('' '' '' '' 'run-all.sh: no-rows suite=red-no-rows')
RED_WANT=('pass=2 fail=1' 'pass=2 fail=1' 'pass=0 fail=1' 'pass=3 fail=2' 'pass=0 fail=1')
i=0
while [ "$i" -lt "${#RED_NAMES[@]}" ]; do
  name="${RED_NAMES[i]}"
  B="$TMP_ROOT/$name"
  green_battery "$B"
  suite "$B" "$name" "${RED_STATUS[i]}" "${RED_BODIES[i]}" "${RED_ERR[i]}"
  want_body="${RED_BODIES[i]}"
  [[ -z "${RED_ERR[i]}" ]] || want_body+=$'\n'"${RED_ERR[i]}"
  [[ -z "${RED_CAUSE[i]}" ]] || want_body+=$'\n'"${RED_CAUSE[i]}"
  # A controlled report duration crosses the enabled margin warning. The
  # existing red fixtures still own their status and parsed failure count.
  mutate_file "$B/run-all.sh" 'report "$base" "$status" "$((SECONDS - SLOT_START[k]))"' 'report "$base" "$status" 721'
  variants=row
  [ "$i" -ne 0 ] || variants='row control'
  for variant in $variants; do
    if [ "$variant" = control ]; then
      mutate_file "$B/run-all.sh" 'if [[ "$2" == 0 && -z "${4:-}" && "$fail" == 0 ]]; then' \
        'if [[ "$2" == 0 && -z "${4:-}" && "$fail" == 0 ]] || true; then'
    fi
    run_battery "$B" 3 RUN_ALL_SUITE_SECS=900 RUN_ALL_REVIEW_SECS=1 RUN_ALL_MARGIN_PERCENT=125 \
      RUN_ALL_JOB_SECS=900 "RUN_ALL_JOB_STARTED_EPOCH=$(date +%s)" \
      GITHUB_RUN_ID=202 GITHUB_RUN_ATTEMPT=2 RUNNER_OS=macOS RUN_ALL_SHARD=orch-state
    warnings="$(awk -v s="suite=$name" '/^::warning::run-all-budget / {for (i=1; i<=NF; i++) if ($i==s) n++} END {print n+0}' <<<"$OUT")"
    if [ "$variant" = row ]; then
      assert_eq "rc=$RC failed=$(failed_of)" "rc=1 failed=$name " "$name: the run exits 1 and names only it"
      assert_eq "$(line_of "$name")" "suite=$name seconds=N ${RED_WANT[i]}" "$name reports ${RED_WANT[i]}"
      assert_eq "$(printf '%s\n' "$OUT" | awk -v h="──── $name ────" -v t="suite=$name " \
        '$0 == h { on = 1; next } on && index($0, t) == 1 { exit } on')" "$want_body" \
        "$name: its stdout and stderr are printed whole under its header"
      assert_eq "$warnings" 0 "$name emits no passing-suite budget annotation"
    else
      CONTROL_RC=0
      ( assert_eq "$warnings" 0 "$name passing-only annotation oracle"; [ "$FAIL" -eq 0 ] ) >"$B/control.out" || CONTROL_RC=$?
      assert_eq "rc=$RC warnings=$warnings oracle=$CONTROL_RC" 'rc=1 warnings=1 oracle=1' "$name control rejects a budget annotation on failure"
    fi
  done
  i=$((i + 1))
done

# Control: without the no-rows rule the suite that ran no row reads green.
B="$TMP_ROOT/no-rows-control"
battery "$B"
suite "$B" red-no-rows 0 'no summary at all'
mutate_file "$B/run-all.sh" 'elif [[ "$pass" == 0 && "$fail" == 0 && "$rowless" == 0 ]]; then' \
  'elif false && [[ "$pass" == 0 && "$fail" == 0 && "$rowless" == 0 ]]; then'
run_battery "$B" 3
assert_eq "rc=$RC $(line_of red-no-rows)" 'rc=0 suite=red-no-rows seconds=N pass=0 fail=0' \
  "control: without the no-rows rule a suite that ran no row reads green"

echo "=== 3. the worker count ==="
# Each suite NAME appends `start NAME` and, a second later, `end NAME` to the
# file $EV names, so that file's order is the order suites started and
# finished in.
event_suites() { # DIR NAME...
  local dir="$1" name
  shift
  for name in "$@"; do
    printf '#!/usr/bin/env bash\necho "start %s" >>"$EV"\nsleep 1\necho "end %s" >>"$EV"\necho "pass: 1   fail: 0"\n' \
      "$name" "$name" >"$dir/$name.sh"
  done
}

# Each meet-* suite marks itself started, then waits for all MEET_N to have
# started; it passes only when that many run at once.
meet_battery() { # DIR COUNT
  local i=1
  battery "$1"
  mkdir -p "$1.meet"
  while [ "$i" -le "$2" ]; do
    cat >"$1/meet-$i.sh" <<'EOF'
#!/usr/bin/env bash
touch "$MEET_DIR/${0##*/}"
tick=0
while :; do
  set -- "$MEET_DIR"/*
  [ "$#" -ge "$MEET_N" ] && { echo 'pass: 1   fail: 0'; exit 0; }
  tick=$((tick + 1))
  [ "$tick" -le $((MEET_SECS * 10)) ] || { echo 'pass: 0   fail: 1'; exit 1; }
  sleep 0.1
done
EOF
    i=$((i + 1))
  done
}

# NPROC|SUITES|WAIT SECONDS|EXPECTED
WORKER_ROWS='2|2|60|rc=0 failed=
fail|4|60|rc=0 failed=
1|2|2|rc=1 failed=meet-1 '
while IFS='|' read -r nproc count secs want; do
  B="$TMP_ROOT/meet-$nproc-$count"
  meet_battery "$B" "$count"
  run_battery "$B" "$nproc" MEET_DIR="$B.meet" MEET_N="$count" MEET_SECS="$secs"
  assert_eq "rc=$RC failed=$(failed_of)" "$want" \
    "nproc $nproc runs $count waiting suites: $want"
done <<<"$WORKER_ROWS"

# The most suites the event file shows running at once, which can only be
# fewer than the runner had, so it bounds the cap from above whatever the
# host's load; the fallback row above bounds it from below.
B="$TMP_ROOT/cap"
battery "$B"
event_suites "$B" ev-1 ev-2 ev-3 ev-4 ev-5 ev-6
run_battery "$B" fail EV="$B.ev"
most="$(awk '$1 == "start" { if (++n > m) m = n } $1 == "end" { n-- } END { print m + 0 }' "$B.ev")"
assert_eq "rc=$RC at-most-4=$([ "$most" -le 4 ] && echo yes || echo "no ($most)")" \
  "rc=0 at-most-4=yes" "nproc fail runs six suites at most 4 at once"

B="$TMP_ROOT/junk"
green_battery "$B"
run_battery "$B" x
assert_eq "rc=$RC $(printf '%s\n' "$OUT" | sed -n '1s/ printed.*//p')" "rc=1 run-all.sh: nproc" \
  "a worker count that is not a number refuses before any suite runs"

echo "=== 4. a suite in the ALONE list runs by itself ==="
# The shipped list is empty: no suite holds a window the pool could break.
# The runner under test names one.
ALONE_NAMES=solo-4
B="$TMP_ROOT/alone"
battery "$B"
mutate_file "$B/run-all.sh" $'ALONE=(\n)' $'ALONE=(\n  solo-4\n)'
event_suites "$B" pool-1 pool-2 pool-3 $ALONE_NAMES
run_battery "$B" 4 EV="$B.ev"
verdicts="$(printf '%s\n' "$ALONE_NAMES" | awk -v ev="$B.ev" '
  NR == FNR { alone[$1] = 1; order[++k] = $1; next }
  $1 == "start" { seen[$2] = 1; if (active > 0 && ($2 in alone)) bad[$2] = 1; if (solo != "") bad[solo] = 1
                  active++; if ($2 in alone) solo = $2; next }
  $1 == "end" { active--; if ($2 == solo) solo = "" }
  END { for (i = 1; i <= k; i++) printf "%s=%s ", order[i],
          !(order[i] in seen) ? "missing" : (order[i] in bad) ? "overlapped" : "alone" }
' - "$B.ev")"
want="$(printf '%s\n' "$ALONE_NAMES" | awk '{printf "%s=alone ", $1}')"
assert_eq "rc=$RC $verdicts" "rc=0 $want" "every ALONE suite runs with no other suite beside it"

echo "=== 5. a signal that ends the run ends its suites ==="
# The runner leads its own process group here (set -m), so a group signal
# never reaches this file; perl sets SIGINT back to its default, as a shell
# started with it ignored could not trap it. The suite writes its pid and
# blocks, so only the runner can end it. Its holder is a TERM-ignoring loop.
# TERM goes to the runner alone, the case the group does not cover.
# SIGNAL|TARGET|EXPECTED RUNNER STATUS
SIGNAL_ROWS='INT|group|130
TERM|runner|143
HUP|group|129'
for variant in normal hup-unhandled kill-skipped; do
while IFS='|' read -r sig target want; do
  [[ "$variant" != hup-unhandled || "$sig" == HUP ]] || continue
  B="$TMP_ROOT/signal-$variant-$sig"
  battery "$B"
  if [[ "$variant" == hup-unhandled ]]; then
    mutate_file "$B/run-all.sh" "trap 'stop_suites; exit 129' HUP" "trap 'exit 129' HUP"
  elif [[ "$variant" == kill-skipped ]]; then
    mutate_file "$B/lib/suite-process.sh" '  signal_tree KILL "$1"' '  :'
  fi
  cat >"$B/block.sh" <<'SH'
#!/usr/bin/env bash
echo "$$" >"$PIDFILE"
bash -c 'trap "" TERM; echo "$$" >"$HOLDERFILE"; while :; do sleep 0.1; done' &
wait
SH
  mkdir -p "$B.bin"
  printf '#!/usr/bin/env bash\necho 2\n' >"$B.bin/nproc"
  chmod +x "$B.bin/nproc"
  set -m
  perl -e '$SIG{INT} = "DEFAULT"; exec @ARGV or die "exec: $!"' env -i GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" PATH="$B.bin:$PATH" HOME="$HOME" \
    TMPDIR="$B.tmp" PIDFILE="$B.pid" HOLDERFILE="$B.holder" bash "$B/run-all.sh" >"$B.out" 2>&1 &
  runner=$!
  LIVE_RUNNER=$runner LIVE_PIDFILE="$B.pid"
  set +m
  tick=0
  until { [ -s "$B.pid" ] && [ -s "$B.holder" ]; } || [ "$tick" -ge 100 ]; do sleep 0.1; tick=$((tick + 1)); done
  suite_pid="$(cat "$B.pid" 2>/dev/null)"
  holder_pid="$(cat "$B.holder" 2>/dev/null)"
  holder_start=""
  [ -z "$holder_pid" ] || holder_start="$(started_at "$holder_pid")" || holder_start=""
  if [ "$target" = group ]; then kill -"$sig" -- "-$runner"; else kill -"$sig" "$runner"; fi
  wait_runner "$runner" "$suite_pid" "$holder_pid"
  # A suite orphaned by the runner's exit stays visible until it is reaped.
  tick=0
  while kill -0 "$suite_pid" 2>/dev/null && [ "$tick" -lt 50 ]; do sleep 0.1; tick=$((tick + 1)); done
  state=gone
  [ -n "$suite_pid" ] || state=never-started
  holder_state=gone
  [ -n "$holder_start" ] || holder_state=never-started
  if [ -n "$holder_start" ] && [ "$(started_at "$holder_pid")" = "$holder_start" ]; then
    holder_state=alive
  fi
  # The pid names this row's suite only while it runs, so a red row's survivor
  # is killed here and a pid proven gone is never signalled.
  if [ -n "$suite_pid" ] && kill -0 "$suite_pid" 2>/dev/null; then
    state=alive
  fi
  if [[ "$state" == alive || "$holder_state" == alive ]]; then
    kill -KILL -- "-$suite_pid" 2>/dev/null
  fi
  LIVE_PIDFILE=""
  expected="rc=$want suite=gone holder=gone"
  [[ "$variant" != hup-unhandled ]] || expected="rc=$want suite=alive holder=alive"
  [[ "$variant" != kill-skipped ]] || expected="rc=$want suite=gone holder=alive"
  assert_eq "rc=$RC suite=$state holder=$holder_state" "$expected" \
    "$variant: SIG$sig to the $target preserves suite teardown"
done <<<"$SIGNAL_ROWS"
done

# A suite must be able to install its own INT and QUIT handlers. Bash cannot
# recover either signal if an asynchronous parent passed it as ignored.
echo "=== suite signal handlers survive the asynchronous launch ==="
for variant in normal signals-ignored; do
  B="$TMP_ROOT/suite-signals-$variant"
  battery "$B"
  for sig in INT QUIT; do
    printf '#!/usr/bin/env bash\ntrap "echo pass: 1 fail: 0; exit 0" %s\nkill -%s "$$"\nexit 1\n' "$sig" "$sig" > "$B/$sig.sh"
  done
  if [[ "$variant" == signals-ignored ]]; then
    mutate_file "$B/run-all.sh" '"${KENDEX_GROUP_LEADER[@]}" bash' 'bash'
  fi
  run_battery "$B" 2
  expected='rc=0 red='
  [[ "$variant" != signals-ignored ]] || expected='rc=1 red=INT QUIT '
  assert_eq "rc=$RC red=$(failed_of)" "$expected" \
    "$variant: suites can handle their own INT and QUIT"
done

echo "=== 6. a name filter selects by substring, or by whole name written =name ==="
B="$TMP_ROOT/filter"
battery "$B"
for name in lanes lanes_context other; do suite "$B" "$name" 0 'pass: 1   fail: 0'; done
# FILTERS|SUITES THAT START, sorted
FILTER_ROWS='=lanes|lanes
lanes|lanes lanes_context
!=lanes|lanes_context other
=lanes =other|lanes other'
while IFS='|' read -r filters want; do
  # shellcheck disable=SC2086 # the row's filters, split on purpose
  run_battery "$B" 2 -- $filters
  started="$(started_of | sort | tr '\n' ' ')"
  assert_eq "rc=$RC started=$started" "rc=0 started=$want " "the filters $filters start $want"
done <<<"$FILTER_ROWS"

echo "=== 7. caller lane state never replaces fixture state ==="
B="$TMP_ROOT/state"
battery "$B"
mkdir -p "$B/tmp" "$B.planted"
printf '{"marker":"fixture"}\n' >"$B/tmp/workflow-state-oversee.json"
printf '{"marker":"caller"}\n' >"$B.planted/workflow-state-oversee.json"
# Bash 3.2 does not apply errexit to [[ ... ]]; each assertion exits explicitly.
# The planted suite reads the fleet record where a state reader resolves it:
# under ORCH_STATE_DIR where one is set, else the checkout's tmp.
printf '#!/usr/bin/env bash\nset -euo pipefail\ncd -- "$(dirname "$0")"\n[[ "$(jq -r .marker "${ORCH_STATE_DIR:-tmp}/workflow-state-oversee.json")" == fixture ]] || exit 1\nexport ORCH_STATE_DIR="$PLANTED"\n[[ "$(jq -r .marker "${ORCH_STATE_DIR:-tmp}/workflow-state-oversee.json")" == caller ]] || exit 1\necho "pass: 2   fail: 0"\n' \
  >"$B/state.sh"
run_battery "$B" 1 ORCH_STATE_DIR="$B.planted" PLANTED="$B.planted"
assert_eq "$RC" 0 "the suite reads fixture state and can set its own ORCH_STATE_DIR"
mutate_file "$B/run-all.sh" 'unset ORCH_STATE_DIR' ': ORCH_STATE_DIR'
run_battery "$B" 1 ORCH_STATE_DIR="$B.planted" PLANTED="$B.planted"
assert_eq "rc=$RC failed=$(failed_of)" "rc=1 failed=state " "control: inherited lane state fails the fixture assertion"

echo "=== 8. --battery runs another directory's suites and names its tree ==="
B="$TMP_ROOT/multi-runner/tests"
battery "$B"
FIRST="$TMP_ROOT/first-tree/tests"
SECOND="$TMP_ROOT/second-tree/tests"
mkdir -p "$FIRST" "$SECOND"
suite "$FIRST" shared 0 'pass: 2   fail: 0'
suite "$SECOND" shared 1 'pass: 3   fail: 1'
multi_result() {
  printf 'rc=%s first=%s second=%s failed=%s' "$RC" \
    "$(line_of first-tree--shared)" "$(line_of second-tree--shared)" "$(failed_of)"
}
run_battery "$B" 2 -- --battery "$FIRST" --battery "$SECOND"
MULTI_WANT='rc=1 first=suite=first-tree--shared seconds=N pass=2 fail=0 second=suite=second-tree--shared seconds=N pass=3 fail=1 failed=second-tree--shared '
assert_eq "$(multi_result)" "$MULTI_WANT" \
  'multiple batteries preserve each source, report and failure under a unique name'
mutate_file "$B/run-all.sh" 'suite_args=("$suite_file")' \
  'suite_file="${SUITE_FILES[0]}"; suite_args=("$suite_file")'
run_battery "$B" 2 -- --battery "$FIRST" --battery "$SECOND"
CONTROL_RC=0
( assert_eq "$(multi_result)" "$MULTI_WANT" 'multiple battery source oracle'; [ "$FAIL" -eq 0 ] ) >"$B/control.out" || CONTROL_RC=$?
assert_eq "$CONTROL_RC" 1 'control: replacing the second battery source turns the same assertions red'

B="$TMP_ROOT/multi-meet/tests"
meet_battery "$B" 2
mkdir -p "$FIRST" "$SECOND"
cp "$B/meet-1.sh" "$FIRST/meet-1.sh"
cp "$B/meet-2.sh" "$SECOND/meet-2.sh"
rm -- "$FIRST/shared.sh" "$SECOND/shared.sh"
run_battery "$B" 2 MEET_DIR="$B.meet" MEET_N=2 MEET_SECS=60 \
  -- --battery "$FIRST" --battery "$SECOND"
assert_eq "rc=$RC failed=$(failed_of)" 'rc=0 failed=' \
  'suites in different batteries meet in the same worker pool'

B="$TMP_ROOT/runner-parent/tests"
battery "$B"
suite "$B" home-suite 0 'pass: 1   fail: 0'
OTHER="$TMP_ROOT/other-tree/tests"
mkdir -p "$OTHER"
suite "$OTHER" other-suite 0 'pass: 2   fail: 0'
battery_verdict() { # — what ran and the verdict line, from $OUT
  printf 'rc=%s started=%s verdict=%s' "$RC" "$(started_of | tr '\n' ' ')" \
    "$(printf '%s\n' "$OUT" | sed -n 's/^\(.* tests: .*\)$/\1/p')"
}
run_battery "$B" 2 -- --battery "$OTHER"
assert_eq "$(battery_verdict)" "rc=0 started=other-suite  verdict=other-tree tests: all 1 file(s) passed" \
  "--battery runs that directory's suites, none of the runner's own, and names its tree"
mutate_file "$B/run-all.sh" 'TEST_DIR="$(cd "$2" && pwd)" || exit 1' ':'
run_battery "$B" 2 -- --battery "$OTHER"
assert_eq "$(battery_verdict)" "rc=0 started=home-suite  verdict=runner-parent tests: all 1 file(s) passed" \
  "control: with the directory left unread the runner's own suites run"

echo "=== 9. --battery runs alone the suites its --alone names, and no others ==="
# Under one worker the start order is the run order: the pooled suites by
# name, then the alone ones. The other tree holds a suite named for one in the
# runner's own ALONE list.
O="${ALONE_NAMES%%$'\n'*}"
OTHER="$TMP_ROOT/alone-tree/tests"
mkdir -p "$OTHER"
for name in aaa-alone mmm-alone "$O" zzz-pool; do suite "$OTHER" "$name" 0 'pass: 1   fail: 0'; done
alone_order() { # DIR [FROM TO] ; start order of a fresh runner in DIR, FROM edited to TO
  battery "$1"
  mutate_file "$1/run-all.sh" $'ALONE=(\n)' $'ALONE=(\n  '"$O"$'\n)'
  [ "$#" -lt 3 ] || mutate_file "$1/run-all.sh" "$2" "$3"
  run_battery "$1" 1 -- --battery "$OTHER" --alone aaa-alone --alone mmm-alone
  printf 'rc=%s started=%s' "$RC" "$(started_of | tr '\n' ' ')"
}
assert_eq "$(alone_order "$TMP_ROOT/alone-runner/tests")" "rc=0 started=$O zzz-pool aaa-alone mmm-alone " \
  "--alone runs each suite it names after the rest, and the runner's own ALONE name runs pooled"
# The runner compares resolved file paths, so plant isolation after resolution.
assert_eq "$(alone_order "$TMP_ROOT/alone-keep/tests" '    TEST_DIRS+=("$TEST_DIR")' '    TEST_DIRS+=("$TEST_DIR"); ALONE+=("$TEST_DIR/'"$O"'.sh")')" "rc=0 started=zzz-pool aaa-alone mmm-alone $O " \
  "control: the runner's own list kept holds back the other tree's same-named suite"
assert_eq "$(alone_order "$TMP_ROOT/alone-drop/tests" 'ALONE+=("$TEST_DIR/$2.sh")' ':')" "rc=0 started=aaa-alone mmm-alone $O zzz-pool " \
  "control: --alone left unread runs every suite pooled"
# A stale --alone name, one left behind when its suite moved to another
# battery, isolates nothing; the runner refuses it by key instead of pooling
# the suite it meant. The row is a function so a control can run it alone.
alone_missing_row() { # RUNNER_DIR
  battery "$1"
  run_battery "$1" 1 -- --battery "$OTHER" --alone aaa-alone --alone no-such-suite
  assert_eq "rc=$RC started=$(started_of | tr '\n' ' ')refusal=$(printf '%s\n' "$OUT" | sed -n 's/^\(run-all.sh: alone-missing suite=[^ ]* \)battery=.*/\1/p')" \
    "rc=1 started=refusal=run-all.sh: alone-missing suite=no-such-suite " \
    "--alone naming no suite file refuses by key before any suite starts"
}
alone_missing_row "$TMP_ROOT/alone-missing/tests"

echo "=== 10. a suite past its bound is stopped and reported under its own name ==="
# Batteries, each run on one worker. suite-clock: three suites on a clock
# that advances only at suite launch, to 0, 10 and 20 seconds, each held until
# the runner has checked its bound, so no wall-clock read, sleep or poll
# decides which suite a bound stops. clock: three suites that sleep two
# seconds, then pass. trapped: one suite that prints a row, then loops until TERM,
# on which it exits 0. hang: the hang the bound exists for, one suite that
# prints a row, then blocks on a child that set up its own process group and
# ignores TERM, as GNU timeout does once it has sent its signal and while it
# waits on a command that never ends; the child writes its pid, and the suite's
# EXIT trap marks that TERM came before KILL.
bound_battery() { # DIR KIND
  local name
  battery "$1"
  case "$2" in
    suite-clock|suite-elapsed)
      # Advance only at suite launch. Release each suite after the runner
      # checks its bound, so host scheduling cannot decide the control.
      mutate_file "$1/run-all.sh" 'started=$SECONDS' $'unset SECONDS\nSECONDS=0\nstarted=$SECONDS'
      mutate_file "$1/run-all.sh" '      SLOT_START[k]=$SECONDS' $'      SECONDS=$((next * 10))\n      SLOT_START[k]=$SECONDS'
      if [ "$2" = suite-elapsed ]; then
        # Advance each held suite beyond the short mark before release.
        mutate_file "$1/run-all.sh" '    base="${SLOT[k]}"' \
          $'    base="${SLOT[k]}"\n    if [ -n "$base" ]; then SECONDS=$((SLOT_START[k] + 2)); fi'
      fi
      mutate_file "$1/run-all.sh" '    if [ -n "$base" ] && ! kill -0 "${SLOT_PID[k]}" 2>/dev/null; then' \
        $'    if [ -n "$base" ]; then\n      touch "$TEST_DIR/$base.release"\n      wait "${SLOT_PID[k]}"\n    fi\n    if [ -n "$base" ] && ! kill -0 "${SLOT_PID[k]}" 2>/dev/null; then'
      for name in c1 c2 c3; do
        printf '#!/usr/bin/env bash\nwhile [ ! -f "%s/%s.release" ]; do sleep 0.1; done\necho "pass: 1   fail: 0"\n' "$1" "$name" >"$1/$name.sh"
      done
      ;;
    clock)
      for name in c1 c2 c3; do
        printf '#!/usr/bin/env bash\nsleep 2\necho "pass: 1   fail: 0"\n' >"$1/$name.sh"
      done
      ;;
    trapped)
      printf '#!/usr/bin/env bash\ntrap "exit 0" TERM\necho "pass: 1   fail: 0"\necho ok-before-hang\nwhile :; do sleep 1; done\n' >"$1/trapped.sh"
      ;;
    hang)
      cat >"$1/hang.sh" <<'EOF'
#!/usr/bin/env bash
trap 'echo cleaned >"$MARK"' EXIT
echo ok-before-hang
perl -e 'setpgrp(0, 0); $SIG{TERM} = "IGNORE"; open my $f, ">", $ENV{PIDFILE} or die; print $f "$$\n"; close $f; exec "sleep", "1000" or die'
EOF
      ;;
    *) echo "bound_battery: no battery named '$2'" >&2; exit 1 ;;
  esac
}

# Runs DIR's battery on one worker with each VAR=VALUE in its environment, and
# under wait_runner's deadline: $OUT and $RC as run_battery leaves them,
# RC=hung where that deadline ended the run, and CHILD the hung child's state
# once the run is over, alive, gone or never-started. A child still alive is
# killed here; one gone is never signalled, since its pid may by now name
# another process.
run_bounded() { # DIR [VAR=VALUE]...
  local dir="$1" runner child
  shift
  mkdir -p "$dir.bin"
  printf '#!/usr/bin/env bash\necho 1\n' >"$dir.bin/nproc"
  chmod +x "$dir.bin/nproc"
  set -m
  env -i GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" PATH="$dir.bin:$PATH" HOME="$HOME" TMPDIR="$dir.tmp" "$@" \
    PIDFILE="$dir.pid" MARK="$dir.mark" bash "$dir/run-all.sh" >"$dir.out" 2>&1 &
  runner=$!
  LIVE_RUNNER=$runner LIVE_PIDFILE="$dir.pid"
  set +m
  wait_runner "$runner"
  OUT="$(cat "$dir.out")"
  child="$(cat "$dir.pid" 2>/dev/null)"
  CHILD=never-started
  if [ -n "$child" ]; then
    CHILD=gone
    if kill -0 "$child" 2>/dev/null; then
      CHILD=alive
      kill -KILL "$child" 2>/dev/null
    fi
  fi
  LIVE_PIDFILE=""
}

# One line for a bounded run: its status, the red suites, each stop in report
# order as NAME:BOUND:DETAIL:LAST from its keyed line and the `last line:` after
# it, the hung child's state and the cleanup mark.
bound_outcome() { # DIR
  printf 'rc=%s red=%s stops=%s child=%s mark=%s' "$RC" "$(failed_of | sed 's/ $//')" \
    "$(printf '%s\n' "$OUT" | awk '
      $1 == "run-all.sh:" && ($2 == "suite-timeout" || $2 == "run-deadline") && $3 ~ /^suite=/ {
        stop = substr($3, 7) ":" $2 ":" $4; getline; sub(/^last line: /, "")
        printf "%s%s:%s", sep, stop, $0; sep = " "
      }')" \
    "$CHILD" "$(cat "$1.mark" 2>/dev/null)"
}

# The defect each control plants in its copy of run-all.sh, by name, as
# mutate_file FROM and TO pairs.
GATE='{ [ -z "$DEADLINE" ] || [ "$SECONDS" -lt "$DEADLINE" ]; }'
edit_of() { # NAME
  case "$1" in
    suite-from-run) EDIT=('SLOT_DUE[k]=$((SECONDS + SUITE_HANG_SECS))' 'SLOT_DUE[k]=$((started + SUITE_HANG_SECS))') ;;
    hang-from-warning) EDIT=('SUITE_HANG_SECS="${RUN_ALL_SUITE_HANG_SECS-$SUITE_SECS}"' 'SUITE_HANG_SECS="$SUITE_SECS"') ;;
    warning-from-hang) EDIT=('budget_warning "$1" "$3" "$SUITE_SECS"' 'budget_warning "$1" "$3" "$SUITE_HANG_SECS"') ;;
    deadline-from-suite) EDIT=('SLOT_DUE[k]=$DEADLINE' 'SLOT_DUE[k]=$((SECONDS + DEADLINE - started))' "$GATE" '{ :; }') ;;
    deadline-always) EDIT=('if [ -n "$DEADLINE" ] && { [ -z "${SLOT_DUE[k]}" ] || [ "$DEADLINE" -le "${SLOT_DUE[k]}" ]; }; then' 'if [ -n "$DEADLINE" ]; then') ;;
    local-default) EDIT=('SUITE_SECS="${RUN_ALL_SUITE_SECS:-}"' 'SUITE_SECS="${RUN_ALL_SUITE_SECS:-1}"') ;;
    later-wins) EDIT=('[ "$DEADLINE" -le "${SLOT_DUE[k]}" ]' '[ "$DEADLINE" -ge "${SLOT_DUE[k]}" ]') ;;
    stop-skipped) EDIT=('      stop_overdue "$k"' '      :') ;;
    gate-removed) EDIT=("$GATE" '{ :; }') ;;
    unstarted-green) EDIT=('report "${SUITES[next]}" none 0 unstarted' 'report "${SUITES[next]}" 0 0') ;;
    term-skipped) EDIT=('  signal_tree TERM "$1"' '  :') ;;
    kill-skipped) EDIT=('  signal_tree KILL "$1"' '  :') ;;
    tree-root-only) EDIT=('table="$(ps -A -o pid= -o ppid= 2>/dev/null)" || table=""' 'table=""') ;;
    red-by-status) EDIT=('[[ "$2" != 0 || -n "${4:-}" ]]' '[[ "$2" != 0 ]]') ;;
    last-dropped) EDIT=('SLOT_LAST[$1]="$(awk' 'SLOT_LAST[$1]="$(: awk') ;;
    *) echo "edit_of: no edit named '$1'" >&2; exit 1 ;;
  esac
}

# Every rule run-all.sh's header states for the bounds, one row each: the
# battery and settings that reach the rule, the outcome they give, the defect
# planted in that rule alone, and the outcome under it. A setting written
# VAR=+N is the time N seconds after its run starts. An outcome is a pattern.
# Rows sharing a battery and settings with no `+` share one run of the
# unmutated runner. The suite-clock rows set each bound to 15, between the
# second suite's launch at 10 and the third's at 20. A suite bound counted from
# the run start then stops the third suite alone. The deadline reaches
# run-all.sh as two whole-second wall-clock reads, this file's and the
# runner's, which run-all.sh offsets by its own SECONDS: it lands at 15, or up
# to a second earlier and earlier again by any delay between this file's read
# and the runner's start, so it stays past 10 while that delay is under four
# seconds.
# RULE|BATTERY|SETTINGS|OUTCOME|CONTROL|CONTROL OUTCOME
BOUND_ROWS='the suite bound counts from the suite own start, so a suite that starts late keeps its whole bound|suite-clock|RUN_ALL_SUITE_SECS=15|rc=0 red= stops= child=never-started mark=|suite-from-run|rc=1 red=c3 stops=c3:suite-timeout:seconds=15:none child=never-started mark=
a passing suite can cross its warning mark before its hang guard|suite-elapsed|RUN_ALL_SUITE_SECS=1 RUN_ALL_SUITE_HANG_SECS=15|rc=0 red= stops= child=never-started mark= warnings=c1:2:1 c2:2:1 c3:2:1|hang-from-warning|rc=1 red=c1 c2 c3 stops=c1:suite-timeout:seconds=1:none c2:suite-timeout:seconds=1:none c3:suite-timeout:seconds=1:none child=never-started mark= warnings=
passing suite warnings use the advisory mark rather than the hang guard|suite-elapsed|RUN_ALL_SUITE_SECS=1 RUN_ALL_SUITE_HANG_SECS=15|rc=0 red= stops= child=never-started mark= warnings=c1:2:1 c2:2:1 c3:2:1|warning-from-hang|rc=0 red= stops= child=never-started mark= warnings=
the override stops a hung suite at its own limit|suite-elapsed|RUN_ALL_SUITE_SECS=15 RUN_ALL_SUITE_HANG_SECS=1|rc=1 red=c1 c2 c3 stops=c1:suite-timeout:seconds=1:none c2:suite-timeout:seconds=1:none c3:suite-timeout:seconds=1:none child=never-started mark= warnings=|hang-from-warning|rc=0 red= stops= child=never-started mark= warnings=
the deadline counts from the run start, so a suite that starts late gets only the time left|suite-clock|RUN_ALL_DEADLINE_EPOCH=+15|rc=1 red=c3 stops=c3:run-deadline:started=yes:none child=never-started mark=|deadline-from-suite|rc=0 red= stops= child=never-started mark=
a suite still running at the deadline is stopped|suite-clock|RUN_ALL_DEADLINE_EPOCH=+15|rc=1 red=c3 stops=c3:run-deadline:started=yes:none child=never-started mark=|stop-skipped|rc=0 red= stops= child=never-started mark=
with neither bound set, as on a local run, no suite is stopped|clock||rc=0 red= stops= child=never-started mark=|local-default|rc=1 red=c1 c2 c3 stops=c1:suite-timeout:seconds=1:none c2:suite-timeout:seconds=1:none c3:suite-timeout:seconds=1:none child=never-started mark=
a suite still running at its bound is stopped|clock|RUN_ALL_SUITE_SECS=1|rc=1 red=c1 c2 c3 stops=c1:suite-timeout:seconds=1:none c2:suite-timeout:seconds=1:none c3:suite-timeout:seconds=1:none child=never-started mark=|stop-skipped|rc=0 red= stops= child=never-started mark=
with both bounds set and the suite bound the earlier, the suite bound stops the suite|trapped|RUN_ALL_SUITE_SECS=2 RUN_ALL_DEADLINE_EPOCH=+5|rc=1 red=trapped stops=trapped:suite-timeout:seconds=2:ok-before-hang child=never-started mark=|deadline-always|rc=1 red=trapped stops=trapped:run-deadline:started=yes:ok-before-hang child=never-started mark=
with both bounds set and the deadline the earlier, the deadline stops the suite|trapped|RUN_ALL_SUITE_SECS=6 RUN_ALL_DEADLINE_EPOCH=+3|rc=1 red=trapped stops=trapped:run-deadline:started=yes:ok-before-hang child=never-started mark=|later-wins|rc=1 red=trapped stops=trapped:suite-timeout:seconds=6:ok-before-hang child=never-started mark=
no suite starts once the deadline has passed|clock|RUN_ALL_DEADLINE_EPOCH=+0|rc=1 red=c1 c2 c3 stops=c1:run-deadline:started=no:none c2:run-deadline:started=no:none c3:run-deadline:started=no:none child=never-started mark=|gate-removed|rc=1 red=c1 c2 c3 stops=c1:run-deadline:started=yes:none c2:run-deadline:started=yes:none c3:run-deadline:started=yes:none child=never-started mark=
a suite the deadline left unstarted reports red|clock|RUN_ALL_DEADLINE_EPOCH=+0|rc=1 red=c1 c2 c3 stops=c1:run-deadline:started=no:none c2:run-deadline:started=no:none c3:run-deadline:started=no:none child=never-started mark=|unstarted-green|rc=1 red=c1 c2 c3 stops= child=never-started mark=
the stop sends TERM first, which the suite cleanup runs on|hang|RUN_ALL_SUITE_SECS=2|rc=1 red=hang stops=hang:suite-timeout:seconds=2:ok-before-hang child=gone mark=cleaned|term-skipped|rc=1 red=hang stops=hang:suite-timeout:seconds=2:ok-before-hang child=gone mark=
the stop sends KILL after the grace to a process that ignores TERM|hang|RUN_ALL_SUITE_SECS=2|rc=1 red=hang stops=hang:suite-timeout:seconds=2:ok-before-hang child=gone mark=cleaned|kill-skipped|rc=1 red=hang stops=hang:suite-timeout:seconds=2:ok-before-hang child=alive mark=cleaned
the stop reaches every process under the suite, one that left its process group included|hang|RUN_ALL_SUITE_SECS=2|rc=1 red=hang stops=hang:suite-timeout:seconds=2:ok-before-hang child=gone mark=cleaned|tree-root-only|rc=1 red=hang stops=hang:suite-timeout:seconds=2:ok-before-hang child=alive mark=cleaned
a stopped suite that exits 0 on the stop still reports red|trapped|RUN_ALL_SUITE_SECS=2|rc=1 red=trapped stops=trapped:suite-timeout:seconds=2:ok-before-hang child=never-started mark=|red-by-status|rc=0 red= stops=trapped:suite-timeout:seconds=2:ok-before-hang child=never-started mark=
the stop names the row the suite printed last|trapped|RUN_ALL_SUITE_SECS=2|rc=1 red=trapped stops=trapped:suite-timeout:seconds=2:ok-before-hang child=never-started mark=|last-dropped|rc=1 red=trapped stops=trapped:suite-timeout:seconds=2:none child=never-started mark='
n=0
shared=""
shared_outcome=""
shared_warnings=""
while IFS='|' read -r rule kind settings want edit control_want; do
  n=$((n + 1))
  for variant in row control; do
    if [ "$variant" = row ] && [ -n "$shared" ] && [ "$kind $settings" = "$shared" ]; then
      got="$shared_outcome"
      red_warnings="$shared_warnings"
    else
      B="$TMP_ROOT/bound-$n-$variant"
      bound_battery "$B" "$kind"
      if [ "$variant" = control ]; then
        edit_of "$edit"
        e=0
        while [ "$e" -lt "${#EDIT[@]}" ]; do
          case "$edit" in
            term-skipped | kill-skipped | tree-root-only) owner="$B/lib/suite-process.sh" ;;
            *) owner="$B/run-all.sh" ;;
          esac
          mutate_file "$owner" "${EDIT[e]}" "${EDIT[e + 1]}"
          e=$((e + 2))
        done
      fi
      args=()
      for setting in $settings; do
        case "$setting" in *=+*) setting="${setting%%=*}=$(($(date +%s) + ${setting#*=+}))" ;; esac
        args+=("$setting")
      done
      run_bounded "$B" ${args[@]+"${args[@]}"} RUN_ALL_REVIEW_SECS=1 RUN_ALL_MARGIN_PERCENT=125 \
        RUN_ALL_JOB_SECS=900 "RUN_ALL_JOB_STARTED_EPOCH=$(date +%s)" \
        GITHUB_RUN_ID=202 GITHUB_RUN_ATTEMPT=2 RUNNER_OS=macOS RUN_ALL_SHARD=orch-state
      got="$(bound_outcome "$B")"
      if [ "$kind" = suite-elapsed ]; then
        warnings="$(awk '
          /^::warning::run-all-budget / {
            for (i = 1; i <= NF; i++) {
              if ($i ~ /^suite=/) suite = substr($i, 7)
              if ($i ~ /^seconds=/) seconds = substr($i, 9)
              if ($i ~ /^bound=/) bound = substr($i, 7)
            }
            if (suite != "job") print suite ":" seconds ":" bound
          }
        ' <<<"$OUT" | sort | paste -sd ' ' -)"
        got="$got warnings=$warnings"
      fi
      red_warnings="$(awk '
        $1 ~ /^suite=/ && $4 != "fail=0" { red[$1] = 1 }
        /^::warning::run-all-budget / {
          for (i = 1; i <= NF; i++) if ($i ~ /^suite=/) warnings[$i]++
        }
        END { for (suite in red) n += warnings[suite]; print n + 0 }
      ' <<<"$OUT")"
      if [ "$variant" = row ]; then
        case "$settings" in
          *=+*) shared="" ;;
          *) shared="$kind $settings"; shared_outcome="$got"; shared_warnings="$red_warnings" ;;
        esac
      fi
    fi
    if [ "$variant" = row ]; then
      expect="$want" name="$rule"
      assert_eq "$red_warnings" 0 "$rule: failed or stopped suites emit no passing-suite budget annotation"
    else
      expect="$control_want" name="control, $edit: $rule fails"
    fi
    # shellcheck disable=SC2053 # the outcome is a pattern
    if [[ "$got" == $expect ]]; then
      pass "$name"
    else
      fail "$name" "expected: $expect"
      printf '        got:      %s\n' "$got"
    fi
  done
done <<<"$BOUND_ROWS"

# SETTING|REFUSAL PREFIX
JUNK_ROWS='RUN_ALL_SUITE_SECS=x|run-all.sh: RUN_ALL_SUITE_SECS
RUN_ALL_DEADLINE_EPOCH=x|run-all.sh: RUN_ALL_DEADLINE_EPOCH'
while IFS='|' read -r setting want; do
  B="$TMP_ROOT/junk-${setting%%=*}"
  green_battery "$B"
  run_battery "$B" 2 "$setting"
  assert_eq "rc=$RC $(printf '%s\n' "$OUT" | sed -n '1s/ is.*//p') started=$(started_of | tr '\n' ' ')" \
    "rc=1 $want started=" "${setting%%=*} that is not a number refuses before any suite runs"
done <<<"$JUNK_ROWS"

# The private production function judges synthetic durations at each boundary.
# The full runner below proves its suite and job reports call that function.
budget_of() { # RUNNER SECONDS CAP REVIEW PERCENT
  (
    REVIEW_SECS="$4" RUN_ALL_MARGIN_PERCENT="$5"
    GITHUB_RUN_ID=202 GITHUB_RUN_ATTEMPT=2 RUNNER_OS=macOS RUN_ALL_SHARD=orch-state
    eval "$(sed -n '/^budget_warning() {/,/^}/p' "$1")"
    budget_warning slow "$2" "$3"
  )
}
B="$TMP_ROOT/budget"
battery "$B"
for row in \
  'linux-at-review|300|900|300|125|quiet' \
  'linux-over-review|301|900|300|125|quiet' \
  'mac-at-review|600|1800|600|125|quiet' \
  'mac-over-review|601|1800|600|125|quiet' \
  'at-margin|720|900|1000|125|quiet' \
  'over-margin|721|900|1000|125|warning' \
  'local-policy-absent|883|900||125|quiet'; do
  IFS='|' read -r name seconds cap review percent expected <<<"$row"
  got="$(budget_of "$B/run-all.sh" "$seconds" "$cap" "$review" "$percent")"
  want=""
  if [ "$expected" = warning ]; then
    want="::warning::run-all-budget run=202 attempt=2 os=macOS shard=orch-state suite=slow seconds=$seconds bound=$cap review=$review margin-percent=$percent action=investigate-cause"
  fi
  assert_eq "$got" "$want" "$name annotation the orch watch consumes"
done

# Restore the unchanged review rule, or drop the margin or annotation. Each
# control drives the same budget oracle that the orch watch consumes.
for row in 'review-only|301|900|300|125' 'margin|721|900|1000|125' 'annotation|721|900|300|125'; do
  IFS='|' read -r rule seconds cap review percent <<<"$row"
  cp "$B/run-all.sh" "$B/control"
  case "$rule" in
    review-only) mutate_file "$B/control" \
      'if [ "$(( $2 * RUN_ALL_MARGIN_PERCENT ))" -gt "$(( $3 * 100 ))" ]; then' \
      'if [ "$2" -gt "$REVIEW_SECS" ] || [ "$(( $2 * RUN_ALL_MARGIN_PERCENT ))" -gt "$(( $3 * 100 ))" ]; then' ;;
    margin) mutate_file "$B/control" '[ "$(( $2 * RUN_ALL_MARGIN_PERCENT ))" -gt "$(( $3 * 100 ))" ]' '[ "$(( $2 * RUN_ALL_MARGIN_PERCENT ))" -gt "$(( $3 * 100 ))" ] && false' ;;
    annotation) mutate_file "$B/control" "printf '::warning::run-all-budget" "printf '::notice::run-all-budget" ;;
  esac
  got="$(budget_of "$B/control" "$seconds" "$cap" "$review" "$percent")"
  want="::warning::run-all-budget run=202 attempt=2 os=macOS shard=orch-state suite=slow seconds=$seconds bound=$cap review=$review margin-percent=$percent action=investigate-cause"
  [ "$rule" != review-only ] || want=""
  CONTROL_RC=0
  ( assert_eq "$got" "$want" "$rule budget oracle"; [ "$FAIL" -eq 0 ] ) >"$B/control.out" || CONTROL_RC=$?
  assert_eq "$CONTROL_RC" 1 "$rule control turns budget oracle red"
done

printf '#!/usr/bin/env bash\necho "pass: 1   fail: 0"\n' >"$B/slow.sh"
mutate_file "$B/run-all.sh" 'report "$base" "$status" "$((SECONDS - SLOT_START[k]))"' 'report "$base" "$status" 721'
run_battery "$B" 1 RUN_ALL_SUITE_SECS=900 RUN_ALL_REVIEW_SECS=1 RUN_ALL_MARGIN_PERCENT=125 \
  RUN_ALL_JOB_SECS=900 "RUN_ALL_JOB_STARTED_EPOCH=$(date +%s)" \
  GITHUB_RUN_ID=202 GITHUB_RUN_ATTEMPT=2 RUNNER_OS=macOS RUN_ALL_SHARD=orch-state
assert_eq "rc=$RC $(awk '/^::warning::run-all-budget / { for (i=1; i<=NF; i++) if ($i ~ /^suite=/) print $i }' <<<"$OUT" | sort | tr '\n' ' ')" \
  'rc=0 suite=slow ' 'green battery warns only for its completed suite'
mutate_file "$B/run-all.sh" 'budget_warning "$1" "$3" "$SUITE_SECS"' ': "$1" "$3" "$SUITE_SECS"'
run_battery "$B" 1 RUN_ALL_SUITE_SECS=900 RUN_ALL_REVIEW_SECS=1 RUN_ALL_MARGIN_PERCENT=125 \
  RUN_ALL_JOB_SECS=900 "RUN_ALL_JOB_STARTED_EPOCH=$(date +%s)"
CONTROL_RC=0
( assert_eq "$(awk '/^::warning::run-all-budget .*suite=slow / { n++ } END { print n+0 }' <<<"$OUT")" 1 'runner annotation oracle'; [ "$FAIL" -eq 0 ] ) >"$B/control.out" || CONTROL_RC=$?
assert_eq "rc=$RC oracle=$CONTROL_RC" 'rc=0 oracle=1' 'control drops suite annotation and keeps runner green'

# GitHub's shared step anchor can run several batteries in one job. These
# completion epochs are controlled lifecycle inputs, not performance data.
B="$TMP_ROOT/final-job"
battery "$B"
mkdir -p "$B.bin"
printf '#!/usr/bin/env bash\n[ "$JOB_TEST_EPOCH" != unread ] || exit 1\nprintf "%%s\\n" "$JOB_TEST_EPOCH"\n' >"$B.bin/date"
chmod +x "$B.bin/date"
printf '#!/usr/bin/env bash\nprintf "ran\\n" >>"${REPORT_SUITE_TRACE:?}"\necho "pass: 1   fail: 0"\n' >"$B/green.sh"
TRACE="$B/trace"
: >"$TRACE"
for epoch in 1310 1321 1333; do
  run_battery "$B" 1 JOB_TEST_EPOCH="$epoch" REPORT_SUITE_TRACE="$TRACE" \
    RUN_ALL_REVIEW_SECS=300 RUN_ALL_MARGIN_PERCENT=125 RUN_ALL_JOB_SECS=900 \
    RUN_ALL_JOB_STARTED_EPOCH=1000 RUN_ALL_SHARD=linear RUNNER_OS=Linux \
    GITHUB_RUN_ID=202 GITHUB_RUN_ATTEMPT=2
  assert_eq "rc=$RC starts=$(started_of) jobs=$(awk '/^::warning::run-all-budget .*suite=job / {n++} END {print n+0}' <<<"$OUT")" \
    'rc=0 starts=green jobs=0' "battery completion $epoch reports no partial job time"
done
JOB_WARNING='::warning::run-all-budget run=202 attempt=2 os=Linux shard=linear suite=job seconds=721 bound=900 review=300 margin-percent=125 action=investigate-cause'
for row in 'review-boundary|1300|300|0|' 'review-only|1333|300|0|' 'margin-boundary|1720|300|0|' "final-warning|1721|300|0|$JOB_WARNING" 'local-policy-absent|unread||0|' 'clock-unread|unread|300|1|'; do
  IFS='|' read -r name epoch review want_rc want <<<"$row"
  run_battery "$B" 1 JOB_TEST_EPOCH="$epoch" REPORT_SUITE_TRACE="$TRACE" \
    RUN_ALL_REVIEW_SECS="$review" RUN_ALL_MARGIN_PERCENT=125 RUN_ALL_JOB_SECS=900 \
    RUN_ALL_JOB_STARTED_EPOCH=1000 RUN_ALL_SHARD=linear RUNNER_OS=Linux \
    GITHUB_RUN_ID=202 GITHUB_RUN_ATTEMPT=2 -- --report-job
  got="$(awk '/^::warning::run-all-budget /' <<<"$OUT")"
  assert_eq "rc=$RC starts=$(started_of) trace=$(awk 'END {print NR}' "$TRACE") evidence=$got" \
    "rc=$want_rc starts= trace=3 evidence=$want" "$name final job mode runs no suites"
done
for rule in job-warning no-launch arguments partial; do
  cp "$TEST_DIR/run-all.sh" "$B/run-all.sh"
  args=(--report-job) expected="rc=0 starts= evidence=$JOB_WARNING"
  case "$rule" in
    job-warning) mutate_file "$B/run-all.sh" 'budget_warning job "$((now - RUN_ALL_JOB_STARTED_EPOCH))" "$RUN_ALL_JOB_SECS"' ': job "$((now - RUN_ALL_JOB_STARTED_EPOCH))" "$RUN_ALL_JOB_SECS"' ;;
    no-launch) mutate_file "$B/run-all.sh" $'  exit 0\nfi\n\nSELECT=()' $'  shift\nfi\n\nSELECT=()' ;;
    arguments) mutate_file "$B/run-all.sh" "[ \"\$#\" -eq 1 ] || { echo 'run-all.sh: job-report-arguments'" "[ \"\$#\" -ge 1 ] || { echo 'run-all.sh: job-report-arguments'"; args+=(=green); expected='rc=1 starts= evidence=' ;;
    partial) mutate_file "$B/run-all.sh" $'if [[ ${#FAIL_FILES[@]} -eq 0 ]]; then\n' $'if [[ ${#FAIL_FILES[@]} -eq 0 ]]; then\n  now="$(date +%s)"\n  budget_warning job "$((now - RUN_ALL_JOB_STARTED_EPOCH))" "$RUN_ALL_JOB_SECS"\n'; args=(); expected='rc=0 starts=green evidence=' ;;
  esac
  run_battery "$B" 1 JOB_TEST_EPOCH=1721 REPORT_SUITE_TRACE="$TRACE" \
    RUN_ALL_REVIEW_SECS=300 RUN_ALL_MARGIN_PERCENT=125 RUN_ALL_JOB_SECS=900 \
    RUN_ALL_JOB_STARTED_EPOCH=1000 RUN_ALL_SHARD=linear RUNNER_OS=Linux \
    GITHUB_RUN_ID=202 GITHUB_RUN_ATTEMPT=2 -- ${args[@]+"${args[@]}"}
  CONTROL_RC=0
  ( assert_eq "rc=$RC starts=$(started_of) evidence=$(awk '/^::warning::run-all-budget /' <<<"$OUT")" "$expected" "$rule final-job oracle"; [ "$FAIL" -eq 0 ] ) >"$B/control.out" || CONTROL_RC=$?
  assert_eq "$CONTROL_RC" 1 "$rule control turns final-job oracle red"
done

B="$TMP_ROOT/budget-input"
green_battery "$B"
for setting in RUN_ALL_REVIEW_SECS=0 RUN_ALL_MARGIN_PERCENT=x RUN_ALL_JOB_SECS=0 RUN_ALL_JOB_STARTED_EPOCH=; do
  run_battery "$B" 1 RUN_ALL_REVIEW_SECS=1 RUN_ALL_MARGIN_PERCENT=125 \
    RUN_ALL_JOB_SECS=900 "RUN_ALL_JOB_STARTED_EPOCH=$(date +%s)" "$setting"
  assert_eq "rc=$RC started=$(started_of | tr '\n' ' ')" 'rc=1 started=' "$setting refuses before suites start"
done
mutate_file "$B/run-all.sh" "'' | *[!0-9]* | 0*) echo \"run-all.sh: budget-input value=\$value\"" "__unreachable__) echo \"run-all.sh: budget-input value=\$value\""
run_battery "$B" 1 RUN_ALL_REVIEW_SECS=0 RUN_ALL_MARGIN_PERCENT=125 \
  RUN_ALL_JOB_SECS=900 "RUN_ALL_JOB_STARTED_EPOCH=$(date +%s)"
CONTROL_RC=0
( assert_eq "rc=$RC started=$(started_of | tr '\n' ' ')" 'rc=1 started=' 'budget-input oracle'; [ "$FAIL" -eq 0 ] ) >"$B/control.out" || CONTROL_RC=$?
assert_eq "rc=$RC oracle=$CONTROL_RC" 'rc=0 oracle=1' 'control permits invalid timing policy and turns refusal oracle red'

echo "=== 12. the process reads: the walk below a suite and a held process's identity ==="
# Synthetic `pid ppid` rows as `ps -A -o pid= -o ppid=` prints them. 400 and
# 401 name each other, as a table read mid-reparent can.
PROC_TABLE='    1     0
  100     1
  101   100
  102   100
  201   101
  301   201
  150     1
  151   150
  400   401
  401   400'
# ROOT|EVERY PROCESS BELOW IT, sorted
WALK_ROWS='100|101 102 201 301
150|151
301|
400|401'
walk_outcome() { # LIBRARY
  local root want got
  while IFS='|' read -r root want; do
    got="$( (source "$1"; tree_below "$PROC_TABLE" "$root") | sort -n | tr '\n' ' ')"
    printf '%s=[%s] ' "$root" "${got% }"
  done <<<"$WALK_ROWS"
  printf 'unread=[%s]' "$( (source "$1"; tree_below '' 100) )"
}
WALK_WANT="$(while IFS='|' read -r root want; do printf '%s=[%s] ' "$root" "$want"; done <<<"$WALK_ROWS")unread=[]"

# A child this file holds reads live with its start. A zombie, a child its
# parent has exited without reaping, reads ended: its pid is held, so no later
# process can be handed it while the row reads it.
identity_outcome() { # LIBRARY NAME
  (
    source "$1"
    held="$TMP_ROOT/zombie-$2.pid"
    child="" parent=""
    trap '[ -z "$child$parent" ] || kill -KILL $child $parent 2>/dev/null' EXIT
    sleep 1000 &
    child=$!
    rc=0
    start="$(started_at "$child")" || rc=$?
    live="$rc:${start:+read}"
    kill -KILL "$child" 2>/dev/null
    wait "$child" 2>/dev/null
    child=""
    perl -e 'defined(my $pid = fork) or die "fork: $!"; exit 0 unless $pid;
      open my $f, ">", $ARGV[0] or die; print $f "$pid\n"; close $f; sleep 1000' "$held" &
    parent=$!
    tick=0
    until [ -s "$held" ] || [ "$tick" -ge 100 ]; do sleep 0.1; tick=$((tick + 1)); done
    zombie="$(cat "$held" 2>/dev/null)"
    rc=unread
    tick=0
    while [ -n "$zombie" ] && [ "$tick" -lt 100 ]; do
      rc=0
      started_at "$zombie" >/dev/null || rc=$?
      [ "$rc" -eq 0 ] || break
      sleep 0.1
      tick=$((tick + 1))
    done
    kill -KILL "$parent" 2>/dev/null
    wait "$parent" 2>/dev/null
    parent=""
    printf 'live=%s zombie=%s' "$live" "$rc"
  )
}

assert_eq "$(walk_outcome "$TEST_DIR/lib/suite-process.sh")" "$WALK_WANT" \
  "the walk lists every process below the root at any depth and no other, and a cycle ends"
assert_eq "$(identity_outcome "$TEST_DIR/lib/suite-process.sh" row)" 'live=0:read zombie=1' \
  "a held child reads live with its start, and a zombie reads ended"

# CONTROL|TEXT|MUTANT TEXT
PROCESS_CONTROLS='walk|seen[child[j]] = 1; queue[++n] = child[j]; print child[j]|print child[j]
identity|    Z*) return 1 ;;|    Z*) ;;'
while IFS='|' read -r control old new; do
  P="$TMP_ROOT/process-$control"
  mkdir -p "$P"
  cp "$TEST_DIR/lib/suite-process.sh" "$P/suite-process.sh"
  mutate_file "$P/suite-process.sh" "$old" "$new"
  if [ "$control" = walk ]; then
    got="$(walk_outcome "$P/suite-process.sh")" want="$WALK_WANT"
  else
    got="$(identity_outcome "$P/suite-process.sh" control)" want='live=0:read zombie=1'
  fi
  CONTROL_RC=0
  ( assert_eq "$got" "$want" "$control oracle"; [ "$FAIL" -eq 0 ] ) >"$P/control.out" || CONTROL_RC=$?
  assert_eq "$CONTROL_RC" 1 "control, $control: the mutant process read turns its row red"
done <<<"$PROCESS_CONTROLS"

echo
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
