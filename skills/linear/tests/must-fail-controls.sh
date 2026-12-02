#!/usr/bin/env bash
#
# Runs every suite's must-fail control.
#
# A control breaks the one behaviour its suite claims to cover, in a copy of
# the skill, and the suite must go red naming the assertion that covers it. A
# suite with no control is a failure here: an untested control is an untested
# suite. So is a control no suite owns: nothing runs it, so the mutation it
# describes is never applied and the behaviour it claims to prove is unproven.
#
# Every mutation a control declares is staged and run on its own copy, and it
# names the assertion it must redden, whole: the name is matched against one
# line of the suite's output, not searched for inside it, so a control naming
# a prefix of an assertion is naming an assertion the suite does not have.
# Every declared assertion belongs to
# exactly one mutation, and that mutation's own run must redden it. A mutation
# applied alongside others reports as proof of whatever they broke; one that
# reddened on a harness verdict rather than on the assertion it named proves
# nothing at all; and one with no assertion left to claim, because every one it
# reddens is already another mutation's, has nothing to say for itself. One
# rule refuses all three.
#
# What it does not refuse is a mutation whose failures happen to sit inside
# another's under an assertion nobody else claims. Refusing that would take
# legitimate evidence with it: the inner mutation can be the only one that
# reddens the case it claims.
#
#   skills/linear/tests/must-fail-controls.sh                     # all
#   skills/linear/tests/must-fail-controls.sh estimate-clear      # one, by stem

set -uo pipefail

TESTS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SKILL_DIR="$(cd "$TESTS_DIR/.." && pwd)"
CONTROLS_DIR="$TESTS_DIR/controls"
# CONTROL_TIMEOUT caps mutation runs only. The unmutated baseline keeps the
# suite cap, so a fixture that caps a slow mutation does not cap its baseline.
# This backstop kills hung suite processes. Passing baselines took up to 57 s
# on GitHub Actions job 142348549223, so 60 s left too little room for load.
SUITE_TIMEOUT=300
MUTATION_TIMEOUT="${CONTROL_TIMEOUT:-$SUITE_TIMEOUT}"
SUITE_KILL_GRACE=1
source "$TESTS_DIR/../../orch/tests/lib/suite-process.sh" || exit 2
# Cap diagnostics must reach CI even while an earlier roster entry is pending.
exec 5>&2

# Jobs run concurrently, one control's checks or one of its mutations each, so
# a control with many mutations spreads over every slot: each job stages its
# own copy of the skill and control files, so no two share anything writable.
CONTROL_JOBS="${CONTROL_JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)}"

WORK="$(mktemp -d)"
trap 'rm -rf -- "${WORK:?}"' EXIT
# With CONTROL_TRACE naming a file, each level's TERM handler below appends a
# line on entry, so a stop that never reached a suite names the level it
# missed; tests/interrupt.test.sh reads it. Bash 3.2 has no EPOCHREALTIME, so
# there the time is `-` and the file's order alone orders the entries.
trace_term() { # EVENT
	[[ -n ${CONTROL_TRACE:-} ]] || return 0
	printf '%s %s\n' "${EPOCHREALTIME:--}" "$1" >>"$CONTROL_TRACE" || true
}

# An interrupted run signals the control jobs it launched, and only the pids
# it recorded when it launched them: every lane on this machine runs these
# same suites out of its own worktree, so an argv match would reach theirs
# too. Bash ignores INT in the async children of a shell without job control,
# so Ctrl-C never reaches them on its own; TERM does, and each level passes it
# down: the job to its body (run_job), then timed_suite to its owned tree.
# A body stopped between suite
# runs dies at once, leaving a copy or diff already started to finish on its
# own.
# One trap each, so the code a wrapper reads says which signal arrived: an
# interrupt and a kill are the same cleanup but not the same event.
trap 'kill -TERM ${PIDS[@]+"${PIDS[@]}"} 2>/dev/null; exit 130' INT
trap 'trace_term "runner TERM pid=$$ jobs=[${PIDS[*]-}]"; kill -TERM ${PIDS[@]+"${PIDS[@]}"} 2>/dev/null; exit 143' TERM

# --- control vocabulary -----------------------------------------------------
# A control script runs with CONTROL_ROOT pointing at its own copy of the
# skill. Every mutation is checked for having landed: a replacement that
# matches nothing, or matches a different number of lines than declared, aborts
# the control instead of reporting a green suite as proof of anything.

die() {
	printf 'must-fail-controls: %s\n' "$*" >&2
	exit 2
}

# A junk width otherwise reaches the slot predicate, where Bash 4.4 and newer
# abort on the unbound name mid-roster and 4.0 through 4.2 read it as 0 and
# wait for a slot no job will free. The digit count is part of the grammar:
# 19 digits or more is past what signed 64-bit shell arithmetic holds, and the
# predicate compares against the wrap, which waits the same way when it lands
# at or below zero.
[[ "$CONTROL_JOBS" =~ ^[1-9][0-9]{0,17}$ ]] ||
	die "CONTROL_JOBS must be a positive integer, got: $CONTROL_JOBS"

# Each job writes its launch number here as it finishes, so the runner blocks
# on a read until a slot frees instead of waiting out a whole batch: `wait -n`
# would do the same, but this skill supports Bash 4.0 and newer (README
# § Setup) and `wait -n` arrived in 4.3. Opened read-write so neither end
# blocks the open.
{ mkfifo "$WORK/done" && exec 3<>"$WORK/done"; } ||
	die "cannot open the job completion pipe in $WORK"

control_die() {
	printf 'control %s: %s\n' "$CONTROL_NAME" "$*" >&2
	exit 2
}

# Mutations are numbered in the order the control applies them, and the runner
# sources the control once per mutation, applying only the one numbered
# CONTROL_MUTATION_ONLY. Zero applies none, which is how the runner counts them
# before it starts. Each mutation therefore lands on a pristine copy, so a
# control cannot chain one onto the line another leaves behind: write every
# mutation against the file as it ships.
CONTROL_MUTATION_ONLY=0
CONTROL_MUTATION_INDEX=0
CONTROL_COUNT_FILE=""
CONTROL_PENDING_FILE=""

# Numbers this mutation, claims the expectations declared since the last one,
# and answers whether this run applies it. The count and expectation files
# carry both back out of the control's subshell.
control_mutation_wanted() {
	CONTROL_MUTATION_INDEX=$((CONTROL_MUTATION_INDEX + 1))
	printf '%s\n' "$CONTROL_MUTATION_INDEX" >"$CONTROL_COUNT_FILE"
	if [[ -s "$CONTROL_PENDING_FILE" ]]; then
		sed "s/^/$CONTROL_MUTATION_INDEX	/" "$CONTROL_PENDING_FILE" \
			>>"$CONTROL_EXPECT_FILE"
		: >"$CONTROL_PENDING_FILE"
	fi
	[[ "$CONTROL_MUTATION_INDEX" -eq "$CONTROL_MUTATION_ONLY" ]]
}

# control_expect STRING — the assertion the next mutation must redden. Name the
# assertion description, so a suite reddening on a prior, unrelated check —
# or on one of the harness verdicts in tests/lib/assert.sh, which carry the
# same FAIL: prefix — is not mistaken for a working mutation.
#
# The expectation belongs to the mutation declared after it, which is where
# every control already puts it. Two mutations may not name the same assertion:
# one of them would be leaning on what the other answers for.
control_expect() {
	printf '%s\n' "$1" >>"$CONTROL_PENDING_FILE"
}

# control_replace FILE COUNT OLD REPLACEMENT — replace exactly COUNT whole lines
# equal to OLD. Whole-line and literal: no pattern syntax to mis-escape.
control_replace() {
	local rel="$1" want="$2" old="$3" new="$4"
	local path="$CONTROL_ROOT/$rel" hits=0 line out=""

	control_mutation_wanted || return 0

	[[ -f "$path" ]] || control_die "no such file: $rel"
	[[ "$old" != "$new" ]] || control_die "$rel: replacement is identical to the original"

	while IFS= read -r line || [[ -n "$line" ]]; do
		if [[ "$line" == "$old" ]]; then
			hits=$((hits + 1))
			out+="$new"$'\n'
		else
			out+="$line"$'\n'
		fi
	done <"$path"

	[[ "$hits" -eq "$want" ]] ||
		control_die "$rel: matched $hits lines, declared $want, for: $old"

	printf '%s' "$out" >"$path"
}

# control_append FILE TEXT — add TEXT as a final line.
control_append() {
	local path="$CONTROL_ROOT/$1"
	control_mutation_wanted || return 0
	[[ -f "$path" ]] || control_die "no such file: $1"
	printf '%s\n' "$2" >>"$path"
}

# control_write FILE TEXT — replace FILE's whole content.
control_write() {
	local path="$CONTROL_ROOT/$1"
	control_mutation_wanted || return 0
	[[ -f "$path" ]] || control_die "no such file: $1"
	printf '%s\n' "$2" >"$path"
}

# --- runner -----------------------------------------------------------------

# Indexed by launch number. A pid is dropped once its job has been waited
# for, so the interrupt traps never signal a number the system has since given
# to someone else's process.
PIDS=()
JOBS=()
LAUNCHED=0
RUNNING=0
SELECTED=()
NEXT=0
FAILURES=0

# launch JOB COMMAND... — COMMAND in the background once a slot is free.
launch() {
	local job="$1" n="$LAUNCHED"
	shift
	while [[ "$RUNNING" -ge "$CONTROL_JOBS" ]]; do
		settle
	done
	JOBS[n]="$job"
	run_job "$n" "$@" &
	PIDS[n]="$!"
	LAUNCHED=$((LAUNCHED + 1))
	RUNNING=$((RUNNING + 1))
}

# run_job N COMMAND... — COMMAND logging to job N's log, then N on the
# completion pipe, exiting with COMMAND's status. COMMAND runs in a subshell
# of its own, so a job that exits, or dies on a signal, still announces itself
# rather than leaving the runner blocked on a line that never comes. One line
# is one write, well under the pipe's atomic size, so lines never interleave.
# The subshell runs in the background so that a TERM the runner sends this job
# interrupts the wait and is passed on; a subshell starts with default traps,
# so the body does not inherit this one.
run_job() {
	local n="$1" body="" rc
	shift
	trap 'trace_term "job TERM body=[$body]"; [[ -z $body ]] || kill -TERM "$body" 2>/dev/null' TERM
	("$@") >"$WORK/${JOBS[n]}.log" 2>&1 3>&- &
	body=$!
	wait "$body"
	rc=$?
	printf '%s\n' "$n" >&3
	return "$rc"
}

# Wait for the next job to finish, record its status, then print what it
# completed.
#
# Printing here rather than after the last job is what a run killed by CI,
# a wrapper timeout or Ctrl-C leaves behind: the verdicts already reached.
settle() {
	local n
	read -r -u 3 n || die "the job completion pipe closed"
	wait "${PIDS[n]}"
	printf '%s\n' "$?" >"$WORK/${JOBS[n]}.rc"
	unset 'PIDS[n]' 'JOBS[n]'
	RUNNING=$((RUNNING - 1))
	flush
}

# Wait out every running job; the mutations need the checks' counts.
drain() {
	while [[ "$RUNNING" -gt 0 ]]; do
		settle
	done
}

# Print each verdict in roster order up to the first not yet in. Jobs finish
# in any order, so a control is in only once every one of its mutations is.
# A control scores once, printing its lowest-numbered failing mutation.
flush() {
	local stem n k log
	while [[ "$NEXT" -lt ${#SELECTED[@]} ]]; do
		stem="${SELECTED[NEXT]}"
		[[ -f "$WORK/$stem.rc" ]] || return 0
		log="$WORK/$stem.log"
		if [[ "$(cat "$WORK/$stem.rc")" -eq 0 ]]; then
			n="$(cat "$WORK/$stem.count")"
			for ((k = 1; k <= n; k++)); do
				[[ -f "$WORK/$stem/mutation$k.rc" ]] || return 0
			done
			sed -n '/^BASELINE /p' "$WORK/$stem.log"
			for ((k = 1; k <= n; k++)); do
				sed -n '/^MUTATION /p' "$WORK/$stem/mutation$k.log"
			done
			log=""
			for ((k = n; k >= 1; k--)); do
				[[ "$(cat "$WORK/$stem/mutation$k.rc")" -eq 0 ]] ||
					log="$WORK/$stem/mutation$k.log"
			done
		fi
		if [[ -n "$log" ]]; then
			sed '/^MUTATION /d' "$log"
			FAILURES=$((FAILURES + 1))
		else
			printf 'ok       %s.test.sh\n' "$stem"
		fi
		NEXT=$((NEXT + 1))
	done
}

# timed_suite CAP ROOT SUITE OUT [WANTED]: SUITE run under CAP seconds, with its
# output in OUT and unmatched names returned in WANTED. Mutations stop once
# every name in WANTED has reddened:
# later suite work cannot change that evidence and can exhaust the CI bound.
# A job stopped mid-run tears down its tree and ends there rather than
# going on to stage a copy under a scratch the runner has removed.
timed_suite() {
	local cap=$1
	shift
	local pid="" rc line i remaining=0 stopped=0 capped=0 started=$SECONDS tree fragment="" consumed
	local STOP_GRACE=$SUITE_KILL_GRACE
	local -a wanted=()
	trap 'trace_term "timed_suite TERM suite=[$pid]"; if [[ -n $pid ]]; then tree="$(tree_of "$pid")"; stop_tree "$tree"; fi; exit 143' TERM
	if [[ "$#" -eq 4 ]]; then
		while IFS= read -r line; do
			wanted+=("$line")
			remaining=$((remaining + 1))
		done <"$4"
		[[ "$remaining" -gt 0 ]] || die "no wanted assertions for $2"
	fi
	: >"$3"
	# uutils 0.10.0 kills the suite root but fails its group KILL, leaving
	# descendants holding a streaming pipe. The shared tree owner bounds both
	# their lifetime and this reader; regular-file EOF never waits on a child.
	bash "$1/tests/$2" >"$3" 2>&1 &
	pid=$!
	exec 4<"$3"
	while :; do
		consumed=0
		if [[ "$#" -eq 4 ]] && IFS= read -r -u 4 line; then
			line="$fragment$line"
			fragment=""
			for i in "${!wanted[@]}"; do
				if [[ "$line" == "FAIL: ${wanted[i]}" ]]; then
					unset 'wanted[i]'
					remaining=$((remaining - 1))
				fi
			done
			if [[ "$remaining" -eq 0 ]]; then
				stopped=1
				tree="$(tree_of "$pid")"
				stop_tree "$tree"
				break
			fi
			consumed=1
		else
			fragment+="${line:-}"
		fi
		line=""
		if [[ "$(jobs -pr)" != "$pid" ]]; then
			[[ "$consumed" -eq 1 ]] && continue
			break
		fi
		if [[ "$SECONDS" -ge "$((started + cap))" ]]; then
			capped=1
			tree="$(tree_of "$pid")"
			stop_tree "$tree"
			break
		fi
		[[ "$consumed" -eq 1 ]] || sleep 0.05
	done
	exec 4<&-
	wait "$pid"
	rc=$?
	trap - TERM
	if [[ "$capped" -eq 1 ]]; then
		[[ "$rc" -eq 137 ]] || rc=124
		printf 'SUITE_CAP suite=%s elapsed=%ss cap=%ss grace=%ss exit=%s\n' \
			"$2" "$((SECONDS - started))" "$cap" "$SUITE_KILL_GRACE" "$rc" >&5
	fi
	if [[ "$#" -eq 4 ]]; then
		if [[ "$remaining" -gt 0 ]]; then
			printf '%s\n' "${wanted[@]}" >"$4" || die "cannot record unmatched assertions for $2"
		else
			: >"$4" || die "cannot record unmatched assertions for $2"
		fi
	fi
	[[ "$stopped" -eq 0 ]] || return 1
	return "$rc"
}

# stage_copy ROOT — a fresh, unmutated copy of the skill at ROOT, with each
# package beside the skill linked beside the copy, as an install lays them
# out: a suite that runs a sibling's program, such as orch's launch reader,
# runs the one it runs from the source tree, and the runner's own orch lib is
# among them. Controls mutate only the copy, so no sibling is written.
stage_copy() {
	local parent="${1%/*}" package
	mkdir -p "$parent"
	cp -R "$SKILL_DIR" "$1"
	for package in "$SKILL_DIR"/../*/; do
		package="${package%/}"
		[[ "$package" -ef "$SKILL_DIR" ]] || ln -s "$package" "$parent/${package##*/}"
	done
}

# apply_control ROOT ONLY — source the control against ROOT, applying only
# mutation number ONLY (0 applies none and just counts them). The control runs
# in a subshell so a mutation that failed to land ends that control, not the
# whole run. Its mutation is on disk; only the expectations and the mutation
# count need carrying back out.
#
# One expectation file per pass only because passes run concurrently:
# control_expect is ungated, so every pass writes the same set.
apply_control() {
	CONTROL_ROOT="$1"
	CONTROL_MUTATION_ONLY="$2"
	: >"$CONTROL_EXPECT_FILE"
	: >"$CONTROL_COUNT_FILE"
	: >"$CONTROL_PENDING_FILE"
	(
		set -euo pipefail
		CONTROL_MUTATION_INDEX=0
		# shellcheck disable=SC1090
		source "$CONTROL_PATH"
	)
}

# fail_names OUTPUT — the assertion descriptions the suite reddened, one per
# line, in the order it printed them. `FAIL: ` is what tests/lib/assert.sh
# prints for a failed assertion, and also what it prints for the harness
# verdicts that refuse a suite outright, which is why a mutation is measured
# against the assertion it named rather than against the set being non-empty.
fail_names() {
	printf '%s\n' "$1" | sed -n 's/^FAIL: //p'
}

# prepare_one SUITE STEM — a control's checks before its mutations run.
prepare_one() {
	local suite="$1" stem="$2"
	local control="$CONTROLS_DIR/$stem.control.sh"
	local root="$WORK/$stem/linear"
	local mutations k shared trailing out rc started cap_note snapshot="$WORK/$stem/staged"

	if [[ ! -f "$control" ]]; then
		printf 'MISSING  %-52s no controls/%s.control.sh\n' "$suite" "$stem"
		return 1
	fi

	stage_copy "$root"

	# The suite must be green from the staged copy, or its redness under
	# mutation proves nothing about the mutation.
	# Under the verdict go every line fail_names reads out of the suite's
	# output, then the output's last 40 lines. assert.sh prints a failed
	# assertion's detail after its FAIL: line, so a tail alone can hold
	# detail and no FAIL: line.
	started=$SECONDS
	timed_suite "$SUITE_TIMEOUT" "$root" "$suite" "$WORK/$stem/suite.out"
	rc=$?
	printf 'BASELINE %-52s elapsed=%ss exit=%s cap=%ss\n' "$suite" "$((SECONDS - started))" "$rc" "$SUITE_TIMEOUT"
	out="$(<"$WORK/$stem/suite.out")" || die "cannot read the output of $suite"
	if [[ "$rc" -ne 0 ]]; then
		cap_note=""
		[[ "$rc" -ne 124 && "$rc" -ne 137 ]] || cap_note="; hit the ${SUITE_TIMEOUT}s suite cap"
		printf 'UNSTAGED %-52s suite fails from an unmutated copy (exit %s%s)\n' "$suite" "$rc" "$cap_note"
		{
			fail_names "$out" | sed 's/^/FAIL: /'
			printf '%s\n' "$out" | tail -n 40
		} | sed 's/^/         | /'
		return 1
	fi

	# What the copy holds now, the suite's own residue included: a suite that
	# writes a scratch or a lock file under its own tree is doing its job,
	# and the source is not what this copy should be measured against once
	# it has run. Taken here rather than before that run for the same
	# reason: a snapshot older than the residue reports the residue.
	cp -R "$root" "$snapshot"

	# A pass that applies nothing, for the expectations and the count.
	CONTROL_NAME="$stem"
	CONTROL_PATH="$control"
	CONTROL_COUNT_FILE="$WORK/$stem.count"
	CONTROL_EXPECT_FILE="$WORK/$stem.expect"
	CONTROL_PENDING_FILE="$WORK/$stem.pending"
	if ! apply_control "$root" 0; then
		printf 'BADCTRL  %-52s control did not apply cleanly\n' "$suite"
		return 1
	fi

	# A control is arbitrary bash with CONTROL_ROOT set, so an edit made
	# outside the numbered helpers lands on the counting pass and on every
	# mutation pass alike: never counted, never isolated, never diffed
	# against. Nothing about the copy proves it stayed pristine, so this
	# asks it, against the snapshot taken a moment ago rather than against
	# the source: the only thing to have touched the copy since is the pass
	# that applies no mutation, so any difference is the control's.
	#
	# An unconditional edit, which is what an author writes by mistake. An
	# edit a control makes only while a mutation is being applied leaves
	# this pass clean and lands in the mutation passes, where the NOOP check
	# expects a difference and nothing attributes it to a helper. Refusing
	# that needs attribution this runner does not have, and it is not
	# claimed anywhere.
	if ! diff -rq "$snapshot" "$root" >/dev/null 2>&1; then
		printf 'UNGATED  %-52s control edits its copy outside a numbered mutation\n' \
			"$suite"
		return 1
	fi
	mutations="$(cat "$WORK/$stem.count")"
	mutations="${mutations:-0}"

	if [[ "$mutations" -eq 0 ]]; then
		printf 'NOOP     %-52s control changed nothing\n' "$suite"
		return 1
	fi
	# An expectation is claimed by the mutation declared after it, so one with
	# no mutation after it is claimed by nothing: control_mutation_wanted
	# never drains it and the next pass truncates it. Named here, since
	# declaring the expectation after its mutation reads naturally and is
	# what this roster did until they were bound to each other.
	trailing="$(cat "$CONTROL_PENDING_FILE")"
	if [[ -n "$trailing" ]]; then
		printf 'NOEXPECT %-52s an expectation follows the last mutation and names none: %s\n' \
			"$suite" "$(printf '%s' "$trailing" | sed -n 1p)"
		return 1
	fi
	for ((k = 1; k <= mutations; k++)); do
		if ! grep -q "^$k	" "$CONTROL_EXPECT_FILE"; then
			printf 'NOEXPECT %-52s mutation %d names no assertion\n' "$suite" "$k"
			return 1
		fi
	done
	# Two mutations naming one assertion is the same failure the per-mutation
	# check catches, one step removed: whichever of them the other's redness
	# already accounts for is not evidence, and asking each in isolation
	# cannot see it.
	shared="$(cut -f2- "$CONTROL_EXPECT_FILE" | LC_ALL=C sort | uniq -d)"
	if [[ -n "$shared" ]]; then
		printf 'SHARED   %-52s two mutations name one assertion: %s\n' \
			"$suite" "$(printf '%s' "$shared" | head -n 1)"
		return 1
	fi
}

# mutate_one SUITE STEM K... — each mutation K of a control prepare_one passed.
mutate_one() {
	local suite="$1" stem="$2" root out rc k want started
	shift 2
	CONTROL_NAME="$stem"
	CONTROL_PATH="$CONTROLS_DIR/$stem.control.sh"

	# Every mutation gets a copy no suite has run in, mutation 1 included:
	# the counting pass's copy is the one the green check ran the suite out
	# of, and residue left there would read as the mutation to the NOOP
	# check below and would put mutation 1's failures on a different footing
	# from the sets they are measured against.
	for k; do
		root="$WORK/$stem/mutation$k/linear"
		CONTROL_COUNT_FILE="$root.count"
		CONTROL_EXPECT_FILE="$root.expect"
		CONTROL_PENDING_FILE="$root.pending"
		stage_copy "$root"
		if ! apply_control "$root" "$k"; then
			printf 'BADCTRL  %-52s mutation %d did not apply cleanly\n' "$suite" "$k"
			return 1
		fi
		if diff -rq "$SKILL_DIR" "$root" >/dev/null 2>&1; then
			printf 'NOOP     %-52s mutation %d changed nothing\n' "$suite" "$k"
			return 1
		fi

		grep "^$k	" "$CONTROL_EXPECT_FILE" | cut -f2- >"$root.wanted" ||
			die "cannot read wanted assertions for $suite mutation $k"
		started=$SECONDS
		timed_suite "$MUTATION_TIMEOUT" "$root" "$suite" "$root.out" "$root.wanted"
		rc=$?
		# CI triage reads this beside BASELINE to hold every suite run
		# under the cap.
		printf 'MUTATION %-52s mutation=%d elapsed=%ss exit=%s cap=%ss\n' \
			"$suite" "$k" "$((SECONDS - started))" "$rc" "$MUTATION_TIMEOUT"
		out="$(<"$root.out")" || die "cannot read the output of $suite"
		if [[ "$rc" -eq 0 ]]; then
			printf 'GREEN    %-52s suite passed with mutation %d, its only break\n' \
				"$suite" "$k"
			return 1
		fi
		# A killed run reddened on the clock, not on the mutation, and it
		# names nothing. Reported as the kill rather than left to the
		# check below, which would say the mutation did not redden its
		# assertion and send its author looking at the mutation.
		if [[ "$rc" -eq 124 || "$rc" -eq 137 ]]; then
			printf 'TIMEOUT  %-52s mutation %d hit the %ss cap having measured nothing\n' \
				"$suite" "$k" "$MUTATION_TIMEOUT"
			return 1
		fi
		# The whole verdict on a mutation: its own run reddened the
		# assertion it named. A run that reddened on a harness verdict
		# instead, or on nothing the suite could name, fails here alike;
		# a mutation with no assertion of its own to claim failed
		# earlier, where the expectations were read.
		while IFS= read -r want; do
			printf 'WRONG    %-52s mutation %d did not redden: %s\n' \
				"$suite" "$k" "$want"
			printf '%s\n' "$out" | sed 's/^/         | /'
			return 1
		done <"$root.wanted"
	done
}

main() {
	local -a wanted=("$@") stems=()
	timeout --version || die "cannot read the timeout implementation"
	local suite_path control_path suite stem want k total=0 orphans=0

	for suite_path in "$TESTS_DIR"/*.test.sh; do
		stems+=("$(basename "$suite_path" .test.sh)")
	done
	[[ ${#stems[@]} -gt 0 ]] || die "no suites in $TESTS_DIR"

	# The roster is read whole whatever the selection: a targeted run must
	# not be green while a control sits in the directory unrun.
	for control_path in "$CONTROLS_DIR"/*.control.sh; do
		[[ -f "$control_path" ]] || die "no controls in $CONTROLS_DIR"
		stem="$(basename "$control_path" .control.sh)"
		if [[ " ${stems[*]} " != *" $stem "* ]]; then
			printf 'ORPHAN   %-52s no %s.test.sh owns it\n' \
				"controls/$stem.control.sh" "$stem"
			orphans=$((orphans + 1))
		fi
	done

	# A run that selected nothing is not a clean run: a mistyped stem would
	# otherwise report "0 controls, 0 failing" and exit 0.
	for want in ${wanted[@]+"${wanted[@]}"}; do
		if [[ " ${stems[*]} " != *" $want "* ]]; then
			die "no such suite: $want.test.sh"
		fi
	done

	for stem in "${stems[@]}"; do
		suite="$stem.test.sh"
		if [[ ${#wanted[@]} -gt 0 ]] && [[ " ${wanted[*]} " != *" $stem "* ]]; then
			continue
		fi
		total=$((total + 1))
		SELECTED+=("$stem")
		launch "$stem" prepare_one "$suite" "$stem"
	done
	drain
	for stem in ${SELECTED[@]+"${SELECTED[@]}"}; do
		[[ "$(cat "$WORK/$stem.rc")" -eq 0 ]] || continue
		for ((k = 1; k <= $(cat "$WORK/$stem.count"); k++)); do
			launch "$stem/mutation$k" mutate_one "$stem.test.sh" "$stem" "$k"
		done
	done
	drain

	[[ "$total" -gt 0 ]] || die "selection matched no suites"

	printf '\n%d controls, %d failing, %d orphaned\n' \
		"$total" "$FAILURES" "$orphans"
	# The row skills/orch/tests/run-all.sh counts: tools/guard pools this
	# battery with the tree's suites, and that runner reds a rowless pass.
	printf 'pass: %d   fail: %d\n' "$((total - FAILURES))" "$((FAILURES + orphans))"
	[[ "$FAILURES" -eq 0 && "$orphans" -eq 0 ]]
}

main "$@"
