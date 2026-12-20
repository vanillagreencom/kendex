#!/usr/bin/env bash
# bash-runtime: 3.2
# Tests for completion validation of parented session roots.
#
# completion_expected_state() must not return "Done" for every issue with a parent,
# so a decomposition child run as the managed top-level session (kept In Review
# until PR merge per orch's start-worktree workflow, step 5.3) failed validate-completion's
# state_ok gate. The lib now keys the expected state on an explicit call-site
# "role":
#   - bundle-child : a sub-issue processed under its parent session -> expects Done.
#   - session-root : the managed top-level issue (parented or not) -> expects a
#                    pre-merge managed state (In Progress OR In Review).
#
# This exercises the pure function lib directly (no network). The unguarded lib
# fails the case-2 assertions below (a parented session root in In Review/In
# Progress yielded state_ok=false).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/assert.sh
source "$SCRIPT_DIR/lib/assert.sh"
LIB="$SCRIPT_DIR/../scripts/lib/issue-validation.sh"

# shellcheck disable=SC1090
source "$LIB"

# assert_result LABEL WANT_STATE_OK WANT_OK -- <args to build_completion_validation_result>
# Defensive against a build failure (e.g. a unguarded signature mismatch): a
# nonzero/invalid result is recorded as a clean failure rather than aborting.
assert_result() {
	local label="$1" want_state_ok="$2" want_ok="$3"
	shift 3

	local out rc=0 got_state_ok got_ok
	# The lib is sourced into this suite, so its status comes from run_output:
	# a command substitution in a `||` operand suspends the errexit the lib
	# relies on, and a signature mismatch would report success.
	run_output out rc build_completion_validation_result "$@" 2>/dev/null
	if [[ $rc -ne 0 || -z "$out" ]]; then
		out='{}'
	fi

	# Use has() rather than `// "ERR"` — jq's // treats boolean false as empty.
	got_state_ok=$(echo "$out" | jq -r 'if has("state_ok") then (.state_ok | tostring) else "ERR" end')
	got_ok=$(echo "$out" | jq -r 'if has("ok") then (.ok | tostring) else "ERR" end')

	assert_eq "$label" "state_ok=$got_state_ok ok=$got_ok" "state_ok=$want_state_ok ok=$want_ok"
}

# Args order: issue_id state parent_id has_summary role

# --- Case 1: bundled sub-issue (validated as a child under a parent session) ---
# Still expects Done.
assert_result "case1 bundle-child Done"       true  true  "CC-C1" "Done"      "CC-PARENT" "true" "bundle-child" "completed"
assert_result "case1 bundle-child In Review"  false false "CC-C1" "In Review" "CC-PARENT" "true" "bundle-child" "started"
assert_result "case1 bundle-child In Progress" false false "CC-C1" "In Progress" "CC-PARENT" "true" "bundle-child" "started"

# --- Case 2: managed session-root issue WITH a parent ---
# Accepts the pre-merge managed state instead of forcing Done.
assert_result "case2 parented root In Review"   true  true  "CC-R1" "In Review"   "CC-PARENT" "true" "session-root" "started"
assert_result "case2 parented root In Progress" true  true  "CC-R1" "In Progress" "CC-PARENT" "true" "session-root" "started"
assert_result "case2 parented root Backlog"     false false "CC-R1" "Backlog"     "CC-PARENT" "true" "session-root" "backlog"
assert_result "case2 parented root Todo"        false false "CC-R1" "Todo"        "CC-PARENT" "true" "session-root" "unstarted"

renamed_completion_states() {
    local roles foreign_roles
    export LINEAR_STATE_ACTIVE=Building LINEAR_STATE_REVIEW='Peer check' LINEAR_STATE_DONE=Shipped LINEAR_WORKFLOW_TEAM_ID=local
    roles=$(linear_workflow_roles '{"team":{"id":"local"}}')
    foreign_roles=$(linear_workflow_roles '{"team":{"id":"foreign"}}')
    assert_result "renamed review accepts a parented session root" true true CC-R1 "Peer check" CC-PARENT true session-root started "" "$roles"
    assert_result "the former review name cannot pass on the configured team" false false CC-R1 "In Review" CC-PARENT true session-root started "" "$roles"
    assert_result "the default review name passes on another team" true true CC-R1 "In Review" CC-PARENT true session-root started "" "$foreign_roles"
    assert_result "a container child can finish in the renamed state" true true CC-R1 Shipped CC-PARENT true container-child completed "" "$roles"
    while IFS='|' read -r role name type wanted; do
        assert_result "$role checks type $type for $name" "$wanted" "$wanted" \
            CC-R1 "$name" CC-PARENT true "$role" "$type" "" "$roles"
    done <<'ROWS'
session-root|Building|started|true
session-root|Building|unstarted|false
session-root|Building||false
session-root|Peer check|started|true
session-root|Peer check|unstarted|false
session-root|Peer check||false
container-child|Shipped|completed|true
container-child|Shipped|unstarted|false
container-child|Shipped||false
bundle-child|Shipped|completed|true
bundle-child|Shipped|unstarted|false
bundle-child|Shipped||false
ROWS
    unset LINEAR_STATE_ACTIVE LINEAR_STATE_REVIEW LINEAR_STATE_DONE
    LINEAR_WORKFLOW_TEAM_ID=""
}
renamed_completion_states

# --- Case 3: managed session-root issue WITHOUT a parent ---
assert_result "case3 standalone root In Progress" true  true  "CC-R2" "In Progress" "" "true" "session-root" "started"
assert_result "case3 standalone root In Review"   true  true  "CC-R2" "In Review"   "" "true" "session-root" "started"
# A session root is pre-merge, so Done is NOT an accepted pre-merge state.
assert_result "case3 standalone root Done"        false false "CC-R2" "Done"        "" "true" "session-root" "completed"
assert_result "case3 standalone root Backlog"     false false "CC-R2" "Backlog"     "" "true" "session-root" "backlog"

# --- Case 4: ok is true only when state_ok AND has_summary ---
assert_result "case4 state ok but no summary"  true  false "CC-R3" "In Review" "" "false" "session-root" "started"
assert_result "case4 summary but bad state"    false false "CC-R3" "Backlog"   "" "true"  "session-root" "backlog"
assert_result "case4 state ok and summary"     true  true  "CC-R3" "In Review" "" "true"  "session-root" "started"
assert_result "case4 bundle child ok"          true  true  "CC-C2" "Done"      "CC-PARENT" "true"  "bundle-child" "completed"

# --- Case 5: container role (bundle parent completing LAST) ---
# Args order gains a 6th value: state_type. A container never runs as a
# session, so any live state passes regardless of name, the summary is not
# required (it is posted by `issues complete` at completion time), and only a
# canceled container — or one with no state_type evidence — fails closed.
assert_result "case5 container Todo, no summary"     true  true  "CC-P1" "Todo"        "" "false" "container" "unstarted"
assert_result "case5 container Backlog, no summary"  true  true  "CC-P1" "Backlog"     "" "false" "container" "backlog"
assert_result "case5 container In Progress"          true  true  "CC-P1" "In Progress" "" "false" "container" "started"
assert_result "case5 container already Done"         true  true  "CC-P1" "Done"        "" "false" "container" "completed"
assert_result "case5 container canceled fails"       false false "CC-P1" "Canceled"    "" "false" "container" "canceled"
assert_result "case5 container missing state_type fails closed" false false "CC-P1" "Todo" "" "false" "container" ""

# --- Case 6: a session root's post-merge metadata ---
# The root passes only when its checklist already parses, so a box the
# post-merge `issues complete` refuses fails before submission. Each row:
# label, Trigger and Deadline fields of box 2, want ok, want errors.
ROOT_BRANCH_BOX='Branch: the change lands'
ROOT_POST_PREFIX='Post-merge: the job concluded success; Where: the run list; Why after merge: it runs on main'
while IFS='|' read -r label fields want_ok want_rule; do
	post_box="$ROOT_POST_PREFIX; $fields"
	description=$(printf '## Done when\n\n- [ ] %s\n- [ ] %s\n' "$ROOT_BRANCH_BOX" "$post_box")
	if [[ -n "$want_rule" ]]; then
		want_errors=$(jq -cn --arg rule "$want_rule" --arg text "$post_box" '[{box: 2, rule: $rule, text: $text}]')
	else
		want_errors='[]'
	fi
	out=''
	rc=0
	run_output out rc build_completion_validation_result CC-R4 "In Review" "" true session-root started "$description" 2>/dev/null
	got=$(jq -c '{state_ok, ok, errors}' <<<"$out" 2>/dev/null) || got=unreadable
	assert_eq "case6 $label" "rc=$rc $got" \
		"rc=0 $(jq -cn --argjson ok "$want_ok" --argjson errors "$want_errors" '{state_ok: true, ok: $ok, errors: $errors}')"
done <<'ROWS'
release trigger without a repository|Trigger: TLK-151 release; Deadline: +24h|false|post-merge-fields
deadline past the window|Deadline: +100h|false|post-merge-window
merge trigger in the window|Trigger: merge; Deadline: +24h|true|
absolute deadline before any merge time|Deadline: 2026-11-20T00:00:00Z|true|
release trigger with a repository|Trigger: release acme/tool v1.*; Deadline: +24h|true|
ROWS

# --- Case 7: a session root with a checklist larger than Linux's single-argument limit ---
description=$(jq -nr '"## Done when\n\n" +
    ([range(100) | "- [ ] Branch: verify step \(.) " + ("detail " * 128) + "\n"] | join(""))')
checklist=$(done_when_parse "$description" '[]')
checklist_bytes=$(printf '%s' "$checklist" | wc -c)
assert "case7 parsed checklist exceeds 128 KiB ($checklist_bytes bytes)" test "$checklist_bytes" -gt 131072

run_output out rc build_completion_validation_result CC-R5 "In Review" CC-PARENT true session-root started "$description"
got=$(jq -cS '.' <<<"$out" 2>/dev/null) || got=unreadable
assert_eq "case7 large checklist returns a session-root verdict" "rc=$rc $got" \
    'rc=0 {"errors":[],"has_summary":true,"id":"CC-R5","ok":true,"state":"In Review","state_ok":true,"state_type":"started"}'
