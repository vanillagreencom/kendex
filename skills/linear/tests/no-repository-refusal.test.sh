#!/usr/bin/env bash
# bash-runtime: 4
# KEN-1193: outside a checkout, issues list used to exit with Git's bare 128
# before Linear could return its JSON error. Help is available outside a checkout.
# Inputs: skills/linear/scripts/linear.sh, skills/linear/scripts/commands/issues.sh,
# skills/linear/scripts/lib/common.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/assert.sh
source "$SCRIPT_DIR/lib/assert.sh"
SKILL_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
LINEAR="$SKILL_DIR/scripts/linear.sh"
assert_tmpdir TMP_ROOT
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)"

# A pre-commit hook exports GIT_DIR and GIT_INDEX_FILE, which point every git
# call below back at the real repository and make the fixture read as one.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
NOREPO="$TMP_ROOT/norepo"
mkdir -p "$NOREPO"
# The scratch root is under TMPDIR, which on a developer box can sit inside a
# checkout; the ceiling stops rev-parse's upward search at the fixture's own
# parent so "outside a repository" is what the fixture actually is.
export GIT_CEILING_DIRECTORIES="$TMP_ROOT"

run_status probe_status git -C "$NOREPO" rev-parse --show-toplevel >"$TMP_ROOT/probe" 2>&1
if [[ "$probe_status" -ne 128 ]]; then
	probe="$(cat "$TMP_ROOT/probe")"
	assert_stop "the no-repository fixture is outside a git repository" "Git exited $probe_status" "$probe"
fi

run_outside() {
	cd -- "$NOREPO"
	env -i PATH="$PATH" HOME="$TMP_ROOT" GIT_CEILING_DIRECTORIES="$TMP_ROOT" \
		XDG_CONFIG_HOME="$TMP_ROOT/config" XDG_DATA_HOME="$TMP_ROOT/data" \
		XDG_STATE_HOME="$TMP_ROOT/state" XDG_CACHE_HOME="$TMP_ROOT/cache" \
		"$BASH" "$LINEAR" "$@"
}

run_output out status run_outside issues list 2>"$TMP_ROOT/norepo.err"
err=$(cat "$TMP_ROOT/norepo.err")
assert_eq "a subcommand run outside a git repository exits 1" "$status" 1
assert_eq "it prints nothing on stdout" "$out" ""
assert_contains "the refusal names the directory it could not resolve a repository from" \
	"$err" "$NOREPO"
assert_jq "the refusal is a JSON error" \
	"$err" '.error | type == "string"'

run_output out status run_outside --help
assert_eq "--help still exits 0 outside a git repository" "$status" 0
assert_ne "--help still prints output there" "$out" ""
