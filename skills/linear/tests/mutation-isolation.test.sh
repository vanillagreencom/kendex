#!/usr/bin/env bash
# bash-runtime: 4
# The per-mutation verdict of tests/must-fail-controls.sh, driven against a
# synthetic one-suite skill rather than this one.
#
# Why a fixture and not this skill's own roster: every control there reddens
# the assertion each of its mutations names, so none of these verdicts is ever
# reached by a run over skills/linear and deleting any of them would leave the
# whole roster green. The fixture is the only place a control that fails the
# rule is constructible.
#
#   - a control whose every mutation reddens the assertion it named exits 0, so
#     a case here cannot pass by always reporting a finding
#   - a mutation that names an assertion its own run did not redden is WRONG,
#     which is what refuses a mutation reddening only a harness verdict from
#     tests/lib/assert.sh: those carry the same FAIL: prefix as an assertion
#   - two mutations naming one assertion is SHARED, and a mutation naming none
#     is NOEXPECT: the other two ways a mutation stops answering for itself
#   - an expectation with no mutation after it is NOEXPECT too, and names
#     itself: nothing claims it, so nothing checks it
#   - a mutation the suite survived is GREEN, and a run the timeout killed is
#     TIMEOUT, both named by number
#   - a control that edits its copy outside a numbered mutation is UNGATED:
#     that edit rides every pass uncounted, and a suite writing a scratch file
#     inside its own copy is not that
#   - a suite with no control file is MISSING, one failing from its unmutated
#     copy is UNSTAGED, a control declaring no mutation is NOOP, and a
#     mutation whose line the file lacks is BADCTRL
#   - under UNSTAGED the runner prints the assertion the suite failed on, so
#     the committer reads it there rather than in a second run
#   - a control is judged once every mutation's run is in, so one whose first
#     mutation finishes after its last is judged on that first mutation
#   - a job that finishes frees its slot for the next while the others run on,
#     so a third mutation starts while the first is still waiting for it
#
# One table. A row names the fixture, the control it writes, the cap, what it
# keeps of the run, and the run's verdict block: the exit status, the key,
# suite and mutation number of every verdict line the runner printed, and its
# tally. A verdict whose branch is
# disabled falls through to another verdict, which is a different line, so
# every row is reddened by the mutation of its own branch;
# tests/roster-orphan.test.sh pins that a failing control fails the run and is
# counted.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/assert.sh
source "$SCRIPT_DIR/lib/assert.sh"
source "$SCRIPT_DIR/lib/control-runner.sh"
assert_tmpdir TMP
# Two slots on any machine: the `late` row's first mutation waits on its
# second, which a single slot would never start, and the `refill` row's first
# waits on its third, which a third slot would start without a refill.
export CONTROL_JOBS=2

# A one-suite skill over four values and an inert fifth file. Two of its claims
# share a prefix, so a control naming the shorter one is refused unless the
# match is whole-line. The suite reports
# a failed claim the way tests/lib/assert.sh does, since that prefix is what
# the runner reads a mutation's failures out of.
# `fixture ROOT residue` makes the suite's own run write a scratch file inside
# its copy of the skill, the way a cache or lock suite does; `fixture ROOT
# broken` ships a value the suite fails on before any mutation.
# FIXTURE_SUITE_CAP holds the suite cap the fixture's runner copy applies.
fixture() {
    local root="$1" mode="${2:-}"
    mkdir -p "$root/scripts" "$root/tests/controls"
    printf 'A=1\n' >"$root/scripts/a.sh"
    if [ "$mode" = broken ]; then
        printf 'A=2\n' >"$root/scripts/a.sh"
    fi
    if [ "$mode" = slow ]; then
        # Longer than the 1-second mutation cap, well inside the suite cap.
        printf 'A=1\nsleep 2\n' >"$root/scripts/a.sh"
    fi
    if [ "$mode" = baseline-term-ignore ]; then
        # The timer bounds a runner whose baseline has no deadline; the copy's
        # suite cap must kill the suite before the timer finishes on its own.
        printf 'A=1\ntrap "" TERM\nsleep 4\n' >"$root/scripts/a.sh"
    fi
    if [ "$mode" = baseline-exit ]; then
        printf 'A=1\nexit 7\n' >"$root/scripts/a.sh"
    fi
    if [ "$mode" = residue ]; then
        # shellcheck disable=SC2016  # the expansion belongs to the written script
        printf 'A=1\n: >"$(dirname "${BASH_SOURCE[0]}")/.alpha-scratch"\n' \
            >"$root/scripts/a.sh"
    fi
    printf 'B=1\n' >"$root/scripts/b.sh"
    printf 'C=1\n' >"$root/scripts/c.sh"
    printf 'E=1\n' >"$root/scripts/e.sh"
    printf 'INERT=1\n' >"$root/scripts/inert.sh"
    cat >"$root/tests/alpha.test.sh" <<'SUITE'
#!/usr/bin/env bash
set -uo pipefail
D="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
for v in a b c e; do
    # shellcheck disable=SC1090
    . "$D/../scripts/$v.sh"
done
rc=0
if [ "$A" != 1 ]; then echo "FAIL: a is one" >&2; rc=1; fi
if [ "$B" != 1 ]; then echo "FAIL: b is one" >&2; rc=1; fi
if [ "$C" != 1 ]; then echo "FAIL: c is one" >&2; rc=1; fi
if [ "$E" != 1 ]; then echo "FAIL: a is one with fallback" >&2; rc=1; fi
exit "$rc"
SUITE
    control_runner_install "$root"
    FIXTURE_SUITE_CAP="$(awk -F= '/^SUITE_TIMEOUT=[1-9][0-9]*$/ { print $2; n++ } END { exit n != 1 }' "$root/tests/must-fail-controls.sh")" || exit 2
    if [ "$mode" = baseline-term-ignore ]; then
        # A 1-second suite cap in this copy of the runner, so its baseline
        # crosses the cap without waiting for the default hang guard.
        FIXTURE_SUITE_CAP=1
        awk '/^SUITE_TIMEOUT=[1-9][0-9]*$/ { $0 = "SUITE_TIMEOUT=1"; n++ } { print } END { exit n != 1 }' \
            "$root/tests/must-fail-controls.sh" >"$root/tests/must-fail-controls.sh.new" &&
            mv "$root/tests/must-fail-controls.sh.new" "$root/tests/must-fail-controls.sh" || {
            printf 'mutation-isolation: suite-cap=unedited file=[%s]\n' "$root/tests/must-fail-controls.sh" >&2
            exit 2
        }
    fi
}

# control NAME ROOT — the control each case writes for the fixture's suite,
# every mutation against the file as it ships.
control() {
    local body
    # shellcheck disable=SC2016  # the ungated expansion belongs to the written control
    case "$1" in
    # Neither mutation reddens the other's assertion.
    clean) body='control_expect "a is one"
control_replace scripts/a.sh 1 '"'"'A=1'"'"' '"'"'A=2'"'"'
control_expect "b is one"
control_replace scripts/b.sh 1 '"'"'B=1'"'"' '"'"'B=2'"'"'' ;;
    # The second mutation leaves both values alone and reddens the suite with
    # one of the verdicts assert.sh prints when it refuses a suite outright:
    # the same FAIL: prefix an assertion carries, not the assertion it named.
    misnamed) body='control_expect "a is one"
control_replace scripts/a.sh 1 '"'"'A=1'"'"' '"'"'A=2'"'"'
control_expect "b is one"
control_replace scripts/b.sh 1 '"'"'B=1'"'"' \
    '"'"'B=1; echo "FAIL: the suite ended with background job(s) still running: 4242" >&2; exit 1'"'"'' ;;
    # Both reddened something, and the second claims what the first answers
    # for; asked of the expectations before either runs.
    shared) body='control_expect "a is one"
control_replace scripts/a.sh 1 '"'"'A=1'"'"' '"'"'A=2'"'"'
control_expect "a is one"
control_replace scripts/b.sh 1 '"'"'B=1'"'"' '"'"'B=2'"'"'' ;;
    # Declare nothing and there is nothing to check.
    unnamed) body='control_expect "a is one"
control_replace scripts/a.sh 1 '"'"'A=1'"'"' '"'"'A=2'"'"'
control_replace scripts/b.sh 1 '"'"'B=1'"'"' '"'"'B=2'"'"'' ;;
    # The second mutation lands on a file the suite never reads: the tree
    # changes, and on its own copy it proves nothing. On one copy with the
    # first mutation it would ride that one's failures into an ok line.
    green) body='control_expect "a is one"
control_replace scripts/a.sh 1 '"'"'A=1'"'"' '"'"'A=2'"'"'
control_expect "b is one"
control_replace scripts/inert.sh 1 '"'"'INERT=1'"'"' '"'"'INERT=2'"'"'' ;;
    # The first mutation leaves the suite passing, and finishes only once the
    # runner has recorded the second's status, three levels above its copy:
    # the runner then has the last mutation in and the first still out.
    late) body='control_expect "a is one"
control_replace scripts/a.sh 1 '"'"'A=1'"'"' '"'"'A=1; until [ -e "$D/../../../mutation2.rc" ]; do sleep 0.05; done'"'"'
control_expect "b is one"
control_replace scripts/b.sh 1 '"'"'B=1'"'"' '"'"'B=2'"'"'' ;;
    # Three mutations on two slots, and the first finishes only once the
    # runner has recorded the third's status: the third starts only in the
    # slot the second frees while the first still runs. A runner waiting out
    # both before launching again never starts it, and the first runs to the
    # cap.
    refill) body='control_expect "a is one"
control_replace scripts/a.sh 1 '"'"'A=1'"'"' '"'"'A=1; until [ -e "$D/../../../mutation3.rc" ]; do sleep 0.05; done'"'"'
control_expect "b is one"
control_replace scripts/b.sh 1 '"'"'B=1'"'"' '"'"'B=2'"'"'
control_expect "c is one"
control_replace scripts/c.sh 1 '"'"'C=1'"'"' '"'"'C=2'"'"'' ;;
    # The run reddens on the clock rather than on the mutation.
    capped) body='control_expect "a is one"
control_replace scripts/a.sh 1 '"'"'A=1'"'"' '"'"'A=1; sleep 2'"'"'' ;;
    capped-term-ignore) body='control_expect "a is one"
control_replace scripts/a.sh 1 '\''A=1'\'' '\''A=1; trap "" TERM; sleep 4'\''' ;;
    # Duplicate and unrelated FAIL lines cannot complete the wanted set.
    # Once both wanted names print, the remaining timer work is unused.
    early) body='control_expect "a is one"
control_expect "b is one"
control_replace tests/alpha.test.sh 1 '\''exit "$rc"'\'' \
    '\''echo "FAIL: a is one"; echo "FAIL: a is one"; echo "FAIL: unrelated"; echo "FAIL: b is one"; sleep 2; exit 1'\''' ;;
    # A control is arbitrary bash with CONTROL_ROOT set: this one writes under
    # it directly, so the edit rides the counting pass and every mutation pass.
    ungated) body='control_expect "a is one"
printf '"'"'B=9\n'"'"' >"$CONTROL_ROOT/scripts/b.sh"
control_replace scripts/a.sh 1 '"'"'A=1'"'"' '"'"'A=2'"'"'' ;;
    # Two mutations naming what their runs redden, then an expectation no
    # mutation follows: nothing drains it and the next pass truncates it.
    trailing) body='control_expect "a is one"
control_replace scripts/a.sh 1 '"'"'A=1'"'"' '"'"'A=2'"'"'
control_expect "b is one"
control_replace scripts/b.sh 1 '"'"'B=1'"'"' '"'"'B=2'"'"'
control_expect "c is one"' ;;
    # Reddens only the suite's fourth claim, whose text starts with its first,
    # and names the shorter: a substring match would read that as proof.
    prefix) body='control_expect "a is one"
control_replace scripts/e.sh 1 '"'"'E=1'"'"' '"'"'E=2'"'"'' ;;
    # No control file for alpha; a second suite with its own control keeps
    # the roster non-empty, which is where a missing control is a verdict
    # rather than the runner refusing an empty directory.
    missing)
        cat >"$2/tests/beta.test.sh" <<'SUITE'
#!/usr/bin/env bash
D="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck disable=SC1091
. "$D/../scripts/b.sh"
if [ "$B" != 1 ]; then echo "FAIL: b is one" >&2; exit 1; fi
SUITE
        printf '%s\n' 'control_expect "b is one"' \
            "control_replace scripts/b.sh 1 'B=1' 'B=2'" >"$2/tests/controls/beta.control.sh"
        return 0 ;;
    # A control that declares no mutation.
    empty) body='# nothing declared' ;;
    # A mutation whose line the file does not hold.
    badctrl) body='control_expect "a is one"
control_replace scripts/a.sh 1 '"'"'A=7'"'"' '"'"'A=2'"'"'' ;;
    esac
    printf '%s\n' "$body" >"$2/tests/controls/alpha.control.sh"
}

# run FIXTURE CONTROL CAP KEEP — a fresh fixture (`plain`; `residue`, whose
# suite writes a scratch file inside its own copy; or `broken`), the named
# control, the runner under CAP seconds (`-` for its default). RUN_RESULT holds
# the status, verdicts and tally on one line. RUN_LOG holds the full output for
# the baseline check. KEEP `detail` also retains the verdict's indented output.
run() {
    local root="$TMP/$2-$1" rc=0 keep
    case "$4" in
    verdicts) keep='^(ok|WRONG|SHARED|NOEXPECT|GREEN|TIMEOUT|UNGATED|UNSTAGED|ORPHAN|MISSING|NOOP|BADCTRL) |controls, ' ;;
    detail) keep='^(ok|WRONG|SHARED|NOEXPECT|GREEN|TIMEOUT|UNGATED|UNSTAGED|ORPHAN|MISSING|NOOP|BADCTRL) |controls, |^ {9}\| ' ;;
    *) printf 'mutation-isolation: keep=unknown value=[%s]\n' "$4" >&2; exit 2 ;;
    esac
    fixture "$root" "$1"
    control "$2" "$root"
    if [ "$3" = "-" ]; then
        bash "$root/tests/must-fail-controls.sh" >"$root.log" 2>&1 || rc=$?
    else
        CONTROL_TIMEOUT="$3" bash "$root/tests/must-fail-controls.sh" >"$root.log" 2>&1 || rc=$?
    fi
    RUN_LOG="$root.log"
    RUN_RESULT="rc=$rc;$(grep -E "$keep" "$RUN_LOG" | tr -s ' ' | awk '
        $1 ~ /^(ok|[A-Z]+)$/ && $2 ~ /[.]test[.]sh$/ {
            mutation = match($0, / mutation [0-9]+/) ? substr($0, RSTART, RLENGTH) : ""
            print $1 " " $2 mutation; next
        }
        { print }' | paste -sd';' -)"
}

# --- the table -----------------------------------------------------------------
# label|fixture|control|cap|keep|baselines|expect
ROWS='
a control whose mutations each redden what they named exits 0|plain|clean|-|verdicts|alpha.test.sh:0|rc=0;ok alpha.test.sh;1 controls, 0 failing, 0 orphaned
the misnamed report names the mutation and the assertion|plain|misnamed|-|verdicts|alpha.test.sh:0|rc=1;WRONG alpha.test.sh mutation 2;1 controls, 1 failing, 0 orphaned
the shared report names the assertion|plain|shared|-|verdicts|alpha.test.sh:0|rc=1;SHARED alpha.test.sh;1 controls, 1 failing, 0 orphaned
the unnamed report names the mutation|plain|unnamed|-|verdicts|alpha.test.sh:0|rc=1;NOEXPECT alpha.test.sh mutation 2;1 controls, 1 failing, 0 orphaned
the green report names its suite|plain|green|-|verdicts|alpha.test.sh:0|rc=1;GREEN alpha.test.sh mutation 2;1 controls, 1 failing, 0 orphaned
a control whose first mutation finishes last is judged on it|plain|late|-|verdicts|alpha.test.sh:0|rc=1;GREEN alpha.test.sh mutation 1;1 controls, 1 failing, 0 orphaned
a slot one job frees is refilled while another still runs|plain|refill|10|verdicts|alpha.test.sh:0|rc=1;GREEN alpha.test.sh mutation 1;1 controls, 1 failing, 0 orphaned
the timeout report names the mutation and the cap|plain|capped|1|verdicts|alpha.test.sh:0|rc=1;TIMEOUT alpha.test.sh mutation 1;1 controls, 1 failing, 0 orphaned
the mutation cap kills a suite that ignores TERM|plain|capped-term-ignore|1|verdicts|alpha.test.sh:0|rc=1;TIMEOUT alpha.test.sh mutation 1;1 controls, 1 failing, 0 orphaned
a mutation stops after all wanted names redden before the cap|plain|early|1|verdicts|alpha.test.sh:0|rc=0;ok alpha.test.sh;1 controls, 0 failing, 0 orphaned
the ungated report says what it refuses|plain|ungated|-|verdicts|alpha.test.sh:0|rc=1;UNGATED alpha.test.sh;1 controls, 1 failing, 0 orphaned
the residue a suite writes in its own copy is not read as the edit of its control|residue|clean|-|verdicts|alpha.test.sh:0|rc=0;ok alpha.test.sh;1 controls, 0 failing, 0 orphaned
the trailing report names the expectation nothing claims|plain|trailing|-|verdicts|alpha.test.sh:0|rc=1;NOEXPECT alpha.test.sh;1 controls, 1 failing, 0 orphaned
the prefix report names the assertion the mutation did not redden|plain|prefix|-|verdicts|alpha.test.sh:0|rc=1;WRONG alpha.test.sh mutation 1;1 controls, 1 failing, 0 orphaned
a suite with no control file is reported missing|plain|missing|-|verdicts|beta.test.sh:0|rc=1;MISSING alpha.test.sh;ok beta.test.sh;2 controls, 1 failing, 0 orphaned
a suite failing from its unmutated copy proves nothing under mutation|broken|clean|-|verdicts|alpha.test.sh:1|rc=1;UNSTAGED alpha.test.sh;1 controls, 1 failing, 0 orphaned
the unstaged report shows the assertion the suite failed on|broken|clean|-|detail|alpha.test.sh:1|rc=1;UNSTAGED alpha.test.sh; | FAIL: a is one; | FAIL: a is one;1 controls, 1 failing, 0 orphaned
a baseline slower than the mutation cap runs under the suite cap|slow|capped|1|verdicts|alpha.test.sh:0|rc=1;TIMEOUT alpha.test.sh mutation 1;1 controls, 1 failing, 0 orphaned
the baseline cap kills a suite that ignores TERM|baseline-term-ignore|clean|10|verdicts|alpha.test.sh:137|rc=1;UNSTAGED alpha.test.sh;1 controls, 1 failing, 0 orphaned
the baseline failure report names its exit status|baseline-exit|clean|-|verdicts|alpha.test.sh:7|rc=1;UNSTAGED alpha.test.sh;1 controls, 1 failing, 0 orphaned
a control declaring no mutation changed nothing|plain|empty|-|verdicts|alpha.test.sh:0|rc=1;NOOP alpha.test.sh;1 controls, 1 failing, 0 orphaned
a mutation whose line the file lacks did not apply|plain|badctrl|-|verdicts|alpha.test.sh:0|rc=1;BADCTRL alpha.test.sh mutation 1;1 controls, 1 failing, 0 orphaned
'

# expect is the last field, so the `|` a detail line carries stays in it.
while IFS='|' read -r label fix ctl cap keep baselines expect; do
    [ -n "$label" ] || continue
    run "$fix" "$ctl" "$cap" "$keep"
    assert_eq "$label" "$RUN_RESULT" "$expect"
    # CI triage reads these machine fields. Ignore elapsed values while
    # checking their format, each baseline status, and exactly-once delivery.
    # Every baseline runs under its runner copy's suite cap, whatever CAP is.
    baseline_output="$(awk -v cap="cap=${FIXTURE_SUITE_CAP}s" '
        /^BASELINE / {
            if (NF != 5 || $3 !~ /^elapsed=[0-9]+s$/ || $4 !~ /^exit=[0-9]+$/ || $5 != cap) {
                print "invalid-baseline"; next
            }
            sub(/^exit=/, "", $4)
            print $2 ":" $4
        }
    ' "$RUN_LOG")"
    assert_eq "$label: baseline output" "$baseline_output" "$baselines"
    if [[ "$fix" = baseline-term-ignore || "$ctl" = capped-term-ignore ]]; then
        cap_output=$(sed -n '/^SUITE_CAP /p' "$RUN_LOG")
        assert_matches "$label: KILL exit reports the cap and grace" "$cap_output" \
            '^SUITE_CAP suite=alpha.test.sh elapsed=[0-9]+s cap=1s grace=1s exit=137$'
        # CI consumes SUITE_CAP directly, before ordered BASELINE delivery.
        cap_order=$(awk '/^SUITE_CAP / { cap=NR } /^BASELINE / { base=NR } END { print (cap > 0 && cap < base) }' "$RUN_LOG")
        assert_eq "$label: cap diagnostic bypasses ordered output" "$cap_order" 1
    fi
done <<<"$ROWS"

