#!/usr/bin/env bash
# Tests for tools/ci-reach: each failed merge-group check answered within or
# outside the change's selection by the real tools/ci-job-set over this
# checkout, no answer for a check no job maps to, and a refused selection
# refused.
set -euo pipefail

# A suite running from inside a git hook inherits GIT_DIR, GIT_COMMON_DIR,
# GIT_WORK_TREE and GIT_INDEX_FILE, which would resolve ROOT to the hook's
# repository instead of this one.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/ci-job-set-world.sh
. "$TEST_DIR/lib/ci-job-set-world.sh"

REACH="$ROOT/tools/ci-reach"
# A suite belongs to orch-rest; its change selects that shard and the lanes
# every measured class runs, without selecting UI or orch-state.
suite_change=skills/orch/tests/resolve-base-branch.sh
# An install record selects no suite shard, the cheapest selection a measured
# class makes: the rows whose answer turns on ci-reach's CI rule alone use it.
install_record=.kendex-lock.json

reach() { # CLASS PATHS NAMES — the answer lines, then `exit=N`
  local status=0 out
  printf '%s\n' "$2" >"$TMP/paths$ROW_TAG"
  out="$(QUEUE_REACH_CLASS="$1" QUEUE_REACH_DOCS_ONLY=false QUEUE_REACH_PATHS="$TMP/paths$ROW_TAG" \
    "$REACH" <<<"$3" 2>"$TMP/err$ROW_TAG")" || status=$?
  printf '%s\nexit=%s' "$out" "$status"
}
row() { # DESC EXPECTED CLASS PATHS NAMES
  check "$1" "$2" "$(reach "$3" "$4" "$5")"
}
refused_row() {
  check "a class the selector refuses is refused" "${nl}exit=2" "$(reach bogus "$suite_change" "$orch_rest")"
  if grep -q '^ci-reach: cause=selection-refused' "$TMP/err$ROW_TAG" &&
    grep -q '^ci-job-set: cause=unknown-class' "$TMP/err$ROW_TAG"; then
    ok "the refusal names the selector's cause"
  else
    bad "the refusal names the selector's cause ($(cat "$TMP/err$ROW_TAG"))"
  fi
}

nl='
'
orch_rest="Skill suites shard (orch-rest, ubuntu-latest)"
oversee="Skill suites shard (orch-state, ubuntu-latest)"
ui="UI (vitest, tsc, biome)"
macos="macOS cargo kendex-core"
bot="Bot instructions"
unmapped="Classify the diff"
mac_rest="Skill suites shard (orch-rest, macos-latest)"
mac_mail="Skill suites shard (mailbox, macos-latest)"
# Every merge group runs Preflight and Markdown, so a failure of either is
# within whatever the change selects, and so is CI beside it.
preflight="Preflight (diff-scoped deterministic checks)"
markdown="Markdown (shape + references)"

# Each row runs the real tools/ci-job-set once, so the rows run beside each
# other.
row_spawn row "each check answered by its lane or shard, CI by the others" \
  "within $orch_rest${nl}outside $ui${nl}outside $oversee${nl}within $bot${nl}outside $macos${nl}within $mac_rest${nl}outside $mac_mail${nl}within CI${nl}exit=0" \
  micro "$suite_change" "$orch_rest$nl$ui$nl$oversee$nl$bot$nl$macos$nl$mac_rest$nl$mac_mail$nl$unmapped${nl}CI"
row_spawn row "a crate source change selects its macOS Cargo check" \
  "within $macos${nl}exit=0" micro crates/core/src/lib.rs "$macos"
row_spawn row "Cargo check names follow their crate in the selected Linux matrix" \
  "within Cargo kendex-core (Linux)${nl}outside Cargo kendex-app (Linux)${nl}exit=0" \
  small "skills/orch/SKILL.md$nl.agents/skills/orch/SKILL.md" "Cargo kendex-core (Linux)${nl}Cargo kendex-app (Linux)"
row_spawn row "an install record selects no suite shard, and CI is outside where every other failed check is" \
  "outside $orch_rest${nl}outside $oversee${nl}outside CI${nl}exit=0" \
  micro "$install_record" "$orch_rest$nl$oversee${nl}CI"
row_spawn row "Preflight and Markdown are within every change, and CI beside them" \
  "within $preflight${nl}within $markdown${nl}outside $oversee${nl}within CI${nl}exit=0" \
  micro "$install_record" "$preflight$nl$markdown$nl$oversee${nl}CI"
row_spawn row "no answer for a check no job maps to, nor for CI beside it" \
  "${nl}exit=0" micro "$install_record" "$unmapped${nl}CI"
row_spawn row "no answer for CI alone" "${nl}exit=0" micro "$install_record" CI
row_spawn refused_row
rows_join

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
