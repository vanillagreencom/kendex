#!/usr/bin/env bash
# Tests for the CI ci class job set contract.
# Inputs: crates/+([!/])/tests/*, skills/+([!/])/tests/*, hooks/tests/*, tools/tests/*,
# skills/+([!/])/tests/*.md, skills/+([!/])/tests/*.markdown
# Live checkout rows depend on the reads those tests introduce or remove.
set -euo pipefail

# A suite running from inside a git hook inherits GIT_DIR, GIT_COMMON_DIR,
# GIT_WORK_TREE and GIT_INDEX_FILE, which would resolve ROOT to the hook's
# repository instead of this one.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/ci-job-set-world.sh
. "$TEST_DIR/lib/ci-job-set-world.sh"
# shellcheck source=lib/ci-job-set-reads.sh
. "$TEST_DIR/lib/ci-job-set-reads.sh"

source "$TEST_DIR/lib/ci-job-set-case.sh"

live_test_input_row() { # LABEL PATH DOCS_ONLY EXPECTED (kept|skipped)
  local label="$1" path="$2" docs="$3" expected="$4" selected skips suite
  # The parity call projects both events from this one real checkout read.
  selected="$(SELECT_ARG=--event-parity SELECT_EVENT=merge_group selection micro "$docs" "$path")"
  skips="$(field skipped_suites <<<"$selected")"
  if ! jq -e 'type == "array" and length > 0' <<<"$skips" >/dev/null; then
    bad "$label has a narrowed selection ($selected)"
    return
  fi
  for suite in tools/tests/ci-class-job-set.test.sh tools/tests/ci-class-job-set-events.test.sh \
    tools/tests/ci-class-job-set-queue.test.sh tools/tests/ci-skill-prose.test.sh; do
    check "$label $expected $suite" "$expected" \
      "$(jq -r --arg suite "$suite" 'if index($suite) == null then "kept" else "skipped" end' <<<"$skips")"
  done
  if [ "$expected" = kept ]; then
    check "$label selects the tools shard" true \
      "$(field shards <<<"$selected" | jq 'index("guards-tools") != null')"
  fi
}

live_test_input_rows() { # LABEL or empty for all rows
  local label path suffix docs expected
  # Split the diff inputs so the reach scan does not count this table as a reader.
  while IFS='|' read -r label path suffix docs expected; do
    [ -z "$1" ] || [ "$1" = "$label" ] || continue
    row_spawn live_test_input_row "$label" "$path.$suffix" "$docs" "$expected"
  done <<'ROWS'
publisher|crates/core/tests/quality/publisher|rs|false|kept
jarvis-progress|skills/jarvis/tests/progress_log_test|py|false|kept
hook-test|hooks/tests/block-argv-kill.test|sh|false|kept
tools-test|tools/tests/ci-aggregate.test|sh|false|kept
skill-test-markdown|skills/linear/tests/lib/fixtures/recorded/README|md|true|kept
no-test-input|crates/core/src/author/import/tests/format|rs|false|skipped
ROWS
}
if [ "${1-}" = --live-test-inputs ]; then
  live_test_input_rows "${2-}"
  [ "$ROW_NEXT" -gt 0 ] || { printf 'suite: unknown live test input row %s\n' "$2" >&2; exit 2; }
  rows_join
  [ "$FAIL" -eq 0 ]
  exit
fi
if [ "$#" -eq 0 ]; then live_test_input_rows ''; fi

skill_markdown_row() { # READER (folder|file)
  local reader="$1" world="$TMP/skill-markdown-$1" path=skills/demo/SKILL.md
  local input=skills/demo/ read=read_dir suffix='' expected='[]' got
  mkdir -p "$world"
  cp -R "$READ_WORLD/." "$world/"
  mkdir -p "$world/skills/demo" "$world/tools/tests"
  printf -- '---\nname: demo\n---\n\n# Demo\n' >"$world/$path"
  if [ "$reader" = file ]; then
    input=$path read=read_to_string suffix=/SKILL.md
    expected='["skill-suites-shard","cargo-linux"]'
  fi
  printf '#!/usr/bin/env bash\n# Inputs: %s\n' "$input" >"$world/tools/tests/read-skill.test.sh"
  printf 'fn skill() { std::fs::%s(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/demo%s")).unwrap(); }\n' \
    "$read" "$suffix" >>"$world/crates/demo/src/lib.rs"
  git -C "$world" add -A
  got="$(SELECT_IN="$world" SELECT_JOBS=true SELECT_EVENT=merge_group selection trivial true "$path" | field jobs)"
  check "skill Markdown retains jobs with a $reader input" "$expected" \
    "$(jq -c 'map(select(. == "skill-suites-shard" or . == "cargo-linux"))' <<<"$got")"
}
if [ "${1-}" = --skill-markdown ]; then
  skill_markdown_row "${2:-folder}"
  [ "$FAIL" -eq 0 ]
  exit
fi
# The project planner reads the render, its source and instruction shims.
# The source-only marker also keeps the declaration sweep.
render_row() { # PATHS
  check "the render or declaration proof keeps kendex-core --lib for $1" true \
    "$(SELECT_CARGO_MATRIX=true SELECT_EVENT=merge_group selection trivial true "$1" |
      field cargo_linux_matrix | jq 'any(.include[]; .crate == "kendex-core" and (.targets | index("--lib")))')"
}
render_addition_row() {
  local world="$TMP/render-addition" source="skills/communication/references/ci-new-reference.md"
  local render=".agents/$source"
  git clone -q --shared -c core.hooksPath=/dev/null -c gc.auto=0 -c maintenance.auto=false "$ROOT" "$world"
  [ ! -e "$world/$source" ] && [ ! -e "$world/$render" ] || return 1
  jq -e --arg path "$render" 'index($path) == null' "$world/.kendex-generated.json" >/dev/null
  printf '# A new authored reference\n' >"$world/$source"
  git -C "$world" add -- "$source"
  SELECT_IN="$world" render_row "$source"
}
skill_render_row() { # CASE
  local source=skills/orch/references/watch-delivery.md class=trivial paths got matrix proof=false
  paths="$source"$'\n'".agents/$source"
  case "$1" in
    measured) proof=true ;;
    legacy) proof="" ;;
    inconsistent) class=standard; proof=true ;;
    unproved) class=standard ;;
    mixed) paths="$paths"$'\n'docs/architecture/engine.md ;;
    handwritten) paths="$paths"$'\n'.agents/skills/app-deploy/SKILL.md ;;
    source-only) paths=skills/price-handling/SKILL.md ;;
    render-only) paths="${paths#*$'\n'}"; class=render ;;
    *) exit 2 ;;
  esac
  got="$(SKILL_MARKDOWN_RENDER_PROOF="$proof" SELECT_JOBS=true SELECT_CARGO_MATRIX=true SELECT_ARG=--event-parity \
    SELECT_EVENT=merge_group selection "$class" true "$paths")"
  matrix="$(field cargo_linux_matrix <<<"$got")"
  if [ "$1" = measured ]; then
    check "measured skill renders select the focused Linux core leg" \
      '{"include":[{"crate":"kendex-core","targets":["--lib"],"test_scope":"skill-markdown"}]}' "$matrix"
    check "measured skill renders select the expected merge-group jobs" \
      '["bot-instructions","skill-suites-shard","package-runtimes-linux","runtime-tests","preflight","markdown","cargo-linux","catalog"]' \
      "$(field jobs <<<"$got")"
    check "measured watch documentation retains its shell readers" '' \
      "$(shards_miss '+orch-rest +guards-commit-tail +guards-tools -guards-tools-tail' "$(field shards <<<"$got")")"
    check "measured watch documentation retains its runtime reader" true \
      "$(field rust_targets <<<"$got" | jq 'index("orch/watch_core") != null')"
  else
    check "$1 skill Markdown keeps the normal core library tests" true \
      "$(jq 'any(.include[]; .crate == "kendex-core" and (.targets | index("--lib")) and .test_scope == null)' <<<"$matrix")"
  fi
}
direct_core_read_row() {
  local world="$TMP/direct-core-read" path=skills/demo/SKILL.md render=.agents/skills/demo/SKILL.md got
  cp -R "$READ_WORLD" "$world"
  mkdir -p "$world/skills/demo" "$world/.agents/skills/demo"
  printf -- '---\nname: demo\n---\n\n# Demo\n' >"$world/$path"
  cp "$world/$path" "$world/$render"
  printf '["%s"]\n' "$render" >"$world/.kendex-generated.json"
  printf 'fn skill() { std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../%s")).unwrap(); }\n' \
    "$path" >>"$world/crates/core/src/lib.rs"
  git -C "$world" add -A
  got="$(SKILL_MARKDOWN_RENDER_PROOF=true SELECT_IN="$world" SELECT_CARGO_MATRIX=true \
    SELECT_EVENT=merge_group selection trivial true "$path"$'\n'"$render")"
  check "a direct core library read keeps the ordinary library tests" \
    '{"include":[{"crate":"kendex-core","targets":["--lib"]}]}' "$(field cargo_linux_matrix <<<"$got")"
}
if [ "${1-}" = --render-markdown ]; then
  case "${2-}" in
    addition) render_addition_row ;;
    declaration) render_row skills/price-handling/SKILL.md ;;
    direct-core) direct_core_read_row ;;
    *) skill_render_row "${2-}" ;;
  esac
  [ "$FAIL" -eq 0 ]
  exit
fi

skill_shard_row() { # CASE
  local world="$ROOT" class=trivial docs=true proof=true paths got directory stem
  local docs_cases paths_list=()
  local suite=skills/commit-guards/tests/md-refs.test.sh shards='["guards-commit-tail"]' runtimes=false
  case "$1" in
    reported)
      # The paths from merge-group run 46873546013.
      docs_cases='orch/references oversee-events
orch/references skill-rules
project-management/templates issue-description-template' ;;
    jarvis-reported)
      # The paths from merge-group run 47011445437. progress-log prints the
      # workflow's path and its test names it in a docstring; no Jarvis
      # suite reads it, so the range starts no Jarvis shard.
      docs_cases='jarvis/workflows tasks' ;;
    no-reader)
      docs_cases='communication/references reports' ;;
    runtime)
      world="$SEL_WORLD" class=micro docs=false proof=false
      suite=hooks/tests/policy.test.sh docs_cases=''
      shards='["guards-scans","guards-hooks"]' runtimes=true ;;
    *) return 2 ;;
  esac
  # These are diff inputs, not files the test reads. Building the paths
  # keeps the literal dependency scanner from counting this suite as a reader.
  if [ "$docs" = true ]; then
    while read -r directory stem; do
      paths_list+=("skills/$directory/$stem.md" ".agents/skills/$directory/$stem.md")
    done <<<"$docs_cases"
    paths="$(printf '%s\n' "${paths_list[@]}")"
  else
    paths=$suite
  fi
  got="$(SKILL_MARKDOWN_RENDER_PROOF="$proof" SELECT_IN="$world" SELECT_JOBS=true \
    SELECT_EVENT=merge_group selection "$class" "$docs" "$paths")"
  check "$1 range selects its suite's shard and required whole scans" "$shards" "$(field shards <<<"$got")"
  if [ "$1" = jarvis-reported ]; then
    check "the reported Jarvis prose range starts no macOS shard" '[]' "$(field queue_macos_shards <<<"$got")"
  fi
  check "$1 range keeps the suite in its shard" "$suite" \
    "$(SKIPPED_SUITES="$(field skipped_suites <<<"$got")" "$JOB_SET" --suite-list "$suite")"
  check "$1 range selects the Linux package runtimes for a consuming shard" "$runtimes" \
    "$(field jobs <<<"$got" | jq 'index("package-runtimes-linux") != null')"
}
if [ "${1-}" = --skill-shards ]; then
  skill_shard_row "${2:?expected case}"
  [ "$FAIL" -eq 0 ]
  exit
fi
for kind in reported jarvis-reported no-reader runtime; do
  row_spawn skill_shard_row "$kind"
done
jarvis_shard_row() { # SUITE_NAME MACOS_SHARD_LIST
  local world="$TMP/jarvis-$1" suite="skills/jarvis/tests/$1.test.sh" got
  # Give the selector one reached suite while using the actual workflow's
  # shard declarations. The real Jarvis battery has directory readers.
  cp -R "$READ_WORLD" "$world"
  mkdir -p "$world/${suite%/*}" "$world/.github/workflows"
  cp "$ROOT/.github/workflows/skill-tests.yml" "$world/.github/workflows/"
  printf '#!/usr/bin/env bash\n' >"$world/$suite"
  git -C "$world" add -A
  got="$(SELECT_IN="$world" SELECT_EVENT=merge_group selection micro false "$suite")"
  check "$1 selects its Linux shard and whole scans" '["guards-scans","jarvis"]' "$(field shards <<<"$got")"
  check "$1 selects the macOS shard that runs it" "$2" "$(field queue_macos_shards <<<"$got")"
  if [ "$1" = task ]; then
    got="$(cd "$ROOT/tools" && ../tools/ci-job-set --suite-kendex Linux "$suite")" || got="exit=$?"
    check "the Jarvis checkout query works from the tools directory" checkout "$got"
  fi
}
if [ "${1-}" = --jarvis-shards ]; then
  jarvis_shard_row "${2:?expected suite name}" "${3:?expected macOS shards}"
  [ "$FAIL" -eq 0 ]
  exit
fi
while IFS='|' read -r suite queue; do
  row_spawn jarvis_shard_row "$suite" "$queue"
done <<'ROWS'
session|["guards-hooks"]
succession|["guards-tools"]
controls|["orch-state"]
watch-loop|["orch-state"]
owner-note|["rest"]
task|[]
ROWS
row_spawn skill_markdown_row folder
row_spawn skill_markdown_row file
row_spawn render_addition_row

native_input_row() { # PATH [SHELL_SHARDS]
  local path="$1" got
  got="$(SELECT_EVENT=merge_group selection micro false "$path")"
  check "$path keeps Linux and native Rust jobs" 'true true true' \
    "$(field cargo_linux <<<"$got") $(field cargo_macos <<<"$got") $(field cargo_windows <<<"$got")"
  if [ -n "${2:-}" ]; then
    check "$path keeps its shell selection" "$(shell_lanes <<<"$SHARD_CODE")|" \
      "$(shell_lanes <<<"${got% shards=*}")|$(shards_miss "$2" "$(field shards <<<"$got")")"
  fi
}
# The macOS core leg installs Bun from the pin and its Rust tests run the
# Pi carrier. The CLI also runs the checkout's installer on this host.
row_spawn native_input_row .bun-version +node
row_spawn native_input_row pi-extensions/pi-hooks/extensions/hooks.ts +node
row_spawn native_input_row install".sh"

UNPLACED_LANES="$(lanes both false false false)"
selection_rows=0
while IFS='|' read -r class docs paths want spec; do
  selection_rows=$((selection_rows + 1))
  row_spawn sel_row "selection: $class docs_only=$docs over '$paths'" "$class" "$docs" "$paths" "$want" "$spec"
done <<ROWS
trivial|true|$UNREAD_DOC|$NONE_PROSE|[]
trivial|true|AGENTS.md|$NONE_PROSE|[]
standard|false|crates/core/src/lib.rs|$SHARD_BUILD|+rest
small|false|crates/cli/src/main.rs|$SHARD_BUILD|+rest
micro|false|crates/cli/src/commands/tier_model.rs|$SHARD_BUILD|+refresh +orch-rest +rest +jarvis
micro|false|skills/orch/SKILL.md .agents/skills/orch/SKILL.md|$SHARD_PROSE|+guards-scans +guards-tools
standard|false|skills/orch/SKILL.md .agents/skills/orch/SKILL.md .claude/agents/reviewer.md agents/reviewer.md hooks/AGENTS.md .kendex-generated.json|$SHARD_CODE|+orch-rest
standard|false|skills/orch/SKILL.md .agents/skills/orch/SKILL.md skills/orch/scripts/resolve-base-branch|$SHARD_CODE|+orch-rest
standard|false|skills/orch/SKILL.md .agents/skills/orch/SKILL.md $LOCAL_TOML|$SHARD_CODE|+orch-rest
standard|false|.kendex-generated.json|$SHARD_CODE|*
micro|false|skills/orch/scripts/resolve-base-branch|$SHARD_CODE|$ORCH_ALL +guards-scans +guards-tools +rest
micro|false|skills/agent-runtime/runtime/src/lib.rs|$SHARD_CODE|$ORCH_ALL +rest
micro|false|tools/tests/example.test.sh|$SHARD_CODE|+guards-scans +guards-tools -guards-tools-tail -guards-hooks -guards-hooks-tail $NO_SKILL
micro|false|hooks/lane-mail-check|$SHARD_CODE|+guards-scans +guards-hooks +guards-hooks-tail +guards-tools-tail
micro|false|skills/worktree/scripts/worktree|$SHARD_CODE|+worktree $ORCH_ALL +guards-tools
micro|false|skills/jarvis/scripts/task|$SHARD_CODE|+jarvis -rest
micro|false|.agents/skills/worktree/scripts/worktree|$SHARD_CODE|+worktree $ORCH_ALL -guards-scans
micro|false|skills/mailbox/scripts/lane-mail|$SHARD_CODE|+mailbox $ORCH_ALL +slack +guards-tools
micro|false|skills/linear/scripts/linear.sh|$SHARD_CODE|+linear +linear-controls
micro|false|skills/preflight/scripts/preflight|$SHARD_CODE|+linear -linear-controls +guards-commit
micro|false|skills/doc-limits/scripts/doc-limits|$SHARD_CODE|+rest +guards-commit
micro|false|skills/github/scripts/lib/gh-auth.sh|$SHARD_CODE|+rest +worktree
micro|false|skills/change-scope/scripts/lib/branch-growth.sh|$SHARD_CODE|+rest $ORCH_ALL
micro|false|$SETTINGS_TOML|$SHARD_CODE|+guards-tools
micro|false|$LOCAL_TOML|$SHARD_CODE|+guards-tools
micro|false|$DISCOVER_RS|$SHARD_BUILD|+guards-hooks -guards-hooks-tail +rest
micro|false|.claude/hooks/lane-mail-check|$SHARD_CODE|+guards-hooks +guards-hooks-tail +guards-tools-tail
micro|false|pi-extensions/pi-qol/src/x.ts|$SHARD_CODE|+node -pi-claude-bridge
micro|false|pi-extensions/pi-claude-bridge/src/x.ts|$SHARD_CODE|+node +pi-claude-bridge
micro|false|hooks/block-bare-cd.sh|$SHARD_CODE|+node
micro|false|skills/deep-research/SKILL.md|$SHARD_PROSE|+node
micro|false|$SKILLS_AGENTS|$SHARD_PROSE|+guards-scans
micro|true|$SKILLS_AGENTS|$SHARD_PROSE|-guards-scans
micro|true|skills/orch/scripts/notes.md|$SHARD_PROSE|+guards-scans
micro|false|.github/instructions/code-review.md|$SHARD_PROSE|$ROSTER
micro|false|.github/AGENTS.md skills/orch/scripts/resolve-base-branch|$SHARD_CODE|$ROSTER
micro|true|$UNREAD_DOC CHANGELOG.md|$NONE_PROSE|[]
small|true|$UNREAD_DOC CHANGELOG.md|$NONE_PROSE|[]
standard|true|$UNREAD_DOC CHANGELOG.md|$NONE_PROSE|[]
standard|true|AGENTS.md|$NONE_PROSE|[]
standard|true|CLAUDE.md|$NONE_PROSE|[]
standard|true|GEMINI.md|$NONE_PROSE|[]
standard|true|$UNREAD_LEGAL|$NONE_PROSE|[]
trivial|true|$UNREAD_LEGAL|$NONE_PROSE|[]
trivial|true|README.md|$NONE_PROSE|[]
standard|false|$UNREAD_DOC|$UNPLACED_LANES|$ROSTER
enormous|false|skills/orch/SKILL.md|exit=2 unknown-class class=enormous|
micro|false||exit=2 class-without-paths class=micro|
micro|maybe|skills/orch/SKILL.md|exit=2 invalid-docs-only value=maybe|
ROWS

# The Linear shard can already be selected by other suites. The control
# shard's workflow step must also receive the battery from --suite-list.
linear_row() {
  local suite=skills/linear/tests/must-fail-controls.sh got
  got="$(SELECT_EVENT=merge_group selection micro false skills/linear/scripts/commands/issues.sh)"
  check "a Linear control target alone selects its merge-group shard" '' \
    "$(shards_miss +linear-controls "$(field shards <<<"$got")")"
  check "a Linear control target alone keeps the control battery" "$suite" \
    "$(SKIPPED_SUITES="$(field skipped_suites <<<"$got")" "$JOB_SET" --suite-list "$suite")"
}
row_spawn linear_row
[ "$selection_rows" -ge 39 ] ||
  { echo "the selection table read $selection_rows rows" >&2; exit 1; }

# A docs-set change no reader names runs the always-run jobs alone, whatever
# its class, in a world whose one Rust target resolves every read and where
# each path's job family ran on a docs-blind selection: every shell and
# macOS shard and the Cargo matrix (no reader), the UI tests (ui/) and every
# shard again (the rest of .github/). No such path reaches cargo-lint, the
# Windows lanes or smoke; the jobs line holds them off too. The catalog
# job's docs-only rows are ci-class-job-set-catalog's skill text rows.
# CLASS|PATHS
ALWAYS_RUN='["bot-instructions","preflight","markdown"]'
docs_jobs_row() { # CLASS PATHS
  # shellcheck disable=SC2086 # one path per word
  check "docs-only $1 over '$2' runs the always-run jobs alone" "$ALWAYS_RUN" \
    "$(SELECT_IN="$READ_WORLD" SELECT_JOBS=true SELECT_EVENT=merge_group selection "$1" true "$(printf '%s\n' $2)" | field jobs)"
}
while IFS='|' read -r class paths; do
  row_spawn docs_jobs_row "$class" "$paths"
done <<ROWS
trivial|AGENTS.md
standard|$UNREAD_DOC CLAUDE.md
micro|ui/README.md
trivial|.github/AGENTS.md
ROWS

# A docs-set path a reader names keeps that reader's job: the suite whose
# fixture it is, and the Rust lint and target that compile it in.
suite_read_row() {
  local got
  got="$(SELECT_IN="$SEL_WORLD" SELECT_EVENT=merge_group selection trivial true docs/x/policy.md)"
  check "a docs-only suite fixture keeps its suite's shard" '' \
    "$(shards_miss +guards-hooks "$(field shards <<<"$got")")"
  check "a docs-only suite fixture keeps its suite" hooks/tests/policy.test.sh \
    "$(cd "$SEL_WORLD" && SKIPPED_SUITES="$(field skipped_suites <<<"$got")" "$JOB_SET" --suite-list hooks/tests/policy.test.sh)"
}
include_row() {
  local got
  got="$(SELECT_JOBS=true SELECT_CARGO_MATRIX=true SELECT_EVENT=merge_group selection trivial true docs/authoring/README.md)"
  check "a docs-only include_str! file keeps lint, both native jobs and its Linux target" 'true true true true' \
    "$(field cargo_lint <<<"$got") $(field cargo_macos <<<"$got") $(field cargo_windows <<<"$got") $(field cargo_linux_matrix <<<"$got" |
      jq 'any(.include[]; .crate == "kendex-app" and .targets == ["--lib"])')"
}
unread_docs_row() {
  local got
  got="$(SELECT_CARGO_MATRIX=true SELECT_EVENT=merge_group selection trivial true docs/architecture/engine.md)"
  check "a docs-only architecture page keeps no Cargo target" 'false {"include":[]}' \
    "$(field cargo_linux <<<"$got") $(field cargo_linux_matrix <<<"$got")"
}
row_spawn suite_read_row
row_spawn include_row
row_spawn render_row .agents/skills/code-quality/SKILL.md
row_spawn render_row skills/price-handling/SKILL.md
row_spawn render_row docs/architecture/AGENTS.md
row_spawn unread_docs_row
for kind in measured legacy inconsistent unproved mixed handwritten source-only render-only; do
  row_spawn skill_render_row "$kind"
done
row_spawn direct_core_read_row

# The Rust targets are the reach's: a runtime source runs every target of its
# runtime and of each runtime that path-depends on it, a path a target or the
# runtime runs or reads runs those targets, and a lane source every target.
# What the reach leaves out is held in guard-range's planted runtime.
# PATHS|A TARGET THE LIST HOLDS
target_row() { # PATHS HELD
  local got
  got="$(selection micro false "$(printf '%s\n' $1)" | field rust_targets)"
  check "rust targets over '$1' hold $2" true "$(jq --arg t "$2" 'index($t) != null' <<<"$got")"
}
while IFS='|' read -r paths held; do
  row_spawn target_row "$paths" "$held"
done <<'ROWS'
skills/orch/runtime/src/ops/approve.rs .agents/skills/orch/runtime/src/ops/approve.rs|orch/lib
skills/agent-runtime/runtime/src/lib.rs|orch/lib
skills/orch/scripts/lane-marker|orch/verify
hooks/lane-mail-check.sh|orch/controller
skills/mailbox/scripts/lane-mail|agent-runtime/controller
skills/orch/tests/rust/push.rs|orch/push
tools/ci-job-set|orch/*
ROWS
unplaced_row() {
  check "an unplaced path keeps all skill runtimes" "$(cd "$ROOT" && "$JOB_SET" --all-rust-targets)" \
    "$(selection micro false "$UNREAD_DOC" | field rust_targets)"
}
row_spawn unplaced_row

# The shards are the reach's projection and the skips the rest. The install
# record changes no suite input. The github package's group-leader.sh runs
# the runtime's target that runs it, and a
# path a suite's input note names for a read the scan cannot see runs that
# suite (the required members of the derived reach and of the notes).
# A runtime source runs every Jarvis suite that runs that built runtime.
lock_row() {
  local lock kept_orch
  lock="$(selection micro false .kendex-lock.json)"
  kept_orch="$(cd "$ROOT" && SKIPPED_SUITES="$(field skipped_suites <<<"$lock")" "$JOB_SET" --suite-list skills/orch/tests/*.sh | awk '!/\/run-all\.sh$/' | tr '\n' ' ')"
  check "the install record keeps no orch suite" "" "$kept_orch"
  check "the install record starts no shard" '[]' "$(field shards <<<"$lock")"
}
leader_row() {
  check "group-leader.sh runs the runtime target that runs it" true \
    "$(jq 'index("orch/validate") != null' <<<"$(selection micro false skills/github/scripts/lib/group-leader.sh | field rust_targets)")"
}
row_spawn lock_row
row_spawn leader_row
# PATH|THE SUITES WHOSE NOTES NAME IT
keep_row() { # PATH SUITES
  local skipped suite
  skipped="$(selection micro false "$1" | field skipped_suites)"
  for suite in $2; do
    check "$1 keeps $suite" false "$(jq --arg s "$suite" 'index($s) != null' <<<"$skipped")"
  done
}
while IFS='|' read -r path suites; do
  row_spawn keep_row "$path" "$suites"
done <<'ROWS'
skills/change-scope/references/narrow-change.conf|skills/orch/tests/merge-pr-restack-wiring.test.sh
skills/agent-runtime/scripts/setup|skills/orch/tests/post_merge.sh
skills/mailbox/scripts/lib/file-lock.sh|skills/orch/tests/lane-host-ssh.sh
skills/github/scripts/lib/kendex-env.sh|skills/orch/tests/settings-literal-strings.sh
skills/orch/runtime/src/ops/approve.rs|skills/jarvis/tests/controls.test.sh skills/jarvis/tests/forward.test.sh skills/jarvis/tests/owner-note.test.sh skills/jarvis/tests/owner-unanswered.test.sh skills/jarvis/tests/presence.test.sh skills/jarvis/tests/session.test.sh skills/jarvis/tests/succession-controls.test.sh skills/jarvis/tests/succession.test.sh skills/jarvis/tests/task.test.sh skills/jarvis/tests/watch-loop.test.sh
skills/agent-runtime/runtime/src/context.rs|skills/jarvis/tests/controls.test.sh skills/jarvis/tests/forward.test.sh skills/jarvis/tests/owner-note.test.sh skills/jarvis/tests/owner-unanswered.test.sh skills/jarvis/tests/presence.test.sh skills/jarvis/tests/session.test.sh skills/jarvis/tests/succession-controls.test.sh skills/jarvis/tests/succession.test.sh skills/jarvis/tests/task.test.sh skills/jarvis/tests/watch-loop.test.sh
ROWS

# macOS runs a suite tools/macos-test-contracts.json replaces through its
# replacement, and refuses a selection that keeps the original without it: a
# path whose reach keeps an original keeps each declared replacement too.
# The account judge's source reaches the github package's pr-merge suite and
# not its replacement; at least one declared pair must apply.
account_row() {
  local skipped paired=0 original replacement
  skipped="$(selection micro false skills/agent-runtime/runtime/src/accounts/mod.rs | field skipped_suites)"
  while IFS=' ' read -r original replacement; do
    [ "$(jq --arg s "$original" 'index($s) == null' <<<"$skipped")" = true ] || continue
    paired=$((paired + 1))
    check "a kept $original keeps its replacement $replacement" false \
      "$(jq --arg s "$replacement" 'index($s) != null' <<<"$skipped")"
  done <<<"$(jq -r '.native_replacements | to_entries[] | "\(.key) \(.value)"' "$ROOT/tools/macos-test-contracts.json")"
  if [ "$paired" -ge 1 ]; then
    ok "a declared replacement's original is kept"
  else
    bad "no declared replacement's original is kept, so the pairing went unjudged"
  fi
}
row_spawn account_row
rows_join

# The copy stands beside the suite's reads, so only the planted rule differs.
reads_tools "$TMP/rule"
awk '
  $0 == "      .bun-version) whole=\"$whole node\" ;;" { sub(/whole="\$whole node"/, ":"); n++ }
  { print }
  END { if (n != 1) exit 1 }
' "$JOB_SET" >"$TMP/rule/tools/ci-job-set" ||
  { bad "the Bun-pin control matches one selection rule"; exit 1; }
chmod +x "$TMP/rule/tools/ci-job-set"
! cmp -s "$JOB_SET" "$TMP/rule/tools/ci-job-set" ||
  { bad "the Bun-pin control changes the selector"; exit 1; }
got="$(SELECT_WITH="$TMP/rule/tools/ci-job-set" selection micro false .bun-version)"
case "$got" in
  exit=*) bad "the Bun-pin control runs the selector ($got)" ;;
  *) check "control: omitting the Bun-pin dependency fails its node assertion" \
    'missing=node ' "$(shards_miss +node "$(field shards <<<"$got")")" ;;
esac

# Each declared lane source runs every lane and each declared build name is a
# build input; both lists are read from the scripts and pinned here.
lane_sources() { # SCRIPT — a path per LANE_SOURCES alternative
  sed -n "s/^LANE_SOURCES='^(\(.*\))'\$/\1/p" "$1" | awk '{
    for (i = 1; i <= length($0); i++) { c = substr($0, i, 1); d += (c == "(") - (c == ")")
      if (c == "|" && !d) { alt[++n] = cur; cur = "" } else cur = cur c }; alt[++n] = cur
    for (k = 1; k <= n; k++) { a = alt[k]; gsub(/\\/, "", a); sub(/\$$/, "", a); split("", opt)
      if (match(a, /\([^)]*\)/)) m = split(substr(a, RSTART + 1, RLENGTH - 2), opt, "|")
      else { m = 1; RSTART = length(a) + 1; RLENGTH = 0 }
      for (j = 1; j <= m; j++) print substr(a, 1, RSTART - 1) opt[j] substr(a, RSTART + RLENGTH) (a ~ /\/$/ ? "x" : "") } }'
}
build_names() { # SCRIPT — the names its build list declares
  awk '/^build=\$\(printf/ { on = 1; sub(/.*%s\\n. /, "") } on { last = /\)$/; gsub(/[\\)]/, ""); print; if (last) exit }' "$1" | tr -s ' ' '\n' | grep .
}
SOURCES=".github/workflows/x .github/actions/x tools/ci-job-set tools/ci-aggregate tools/guard tools/rust-reads tools/macos-test-contracts tools/macos-test-contracts.json"
NAMES="crates Cargo.toml Cargo.lock rust-toolchain rust-toolchain.toml .cargo clippy.toml .clippy.toml rustfmt.toml .rustfmt.toml"
pins() { echo "$(echo $(lane_sources "$1"))|$(echo $(build_names "$2"))"; } # JOB-SET READER
check "the declared lists are the pinned sets" "$SOURCES|$NAMES" "$(pins "$JOB_SET" "$ROOT/tools/rust-reads")"
sources="$(lane_sources "$JOB_SET")" names="$(build_names "$ROOT/tools/rust-reads")"
lane_row() { check "lane source $1 runs every lane" "$ALL_ON runtime_rust=true" "$(selection standard false "$1")"; } # PATH
while IFS= read -r p; do row_spawn lane_row "$p"; done <<<"$sources"
rows_join
# A lane source decides which lanes `CI` waits on, so a change to one runs in
# a merge group: harness-ci's change-class answers it queue-only, off the
# `queue` group of change-scope's narrow-change.conf.
while IFS= read -r p; do
  check "lane source $p is queue-only" "queue_only=true inputs=run cause=queue-path path=$p" \
    "$(queue_only_of "$p" | sed 's/ glob=.*//')"
done <<<"$sources"

# Cargo metadata and the source read select targets independently of the
# review classes. This fixture has one reading lib and no shell inputs.
# A path no target reads runs the whole matrix, save in a docs-set change.
while IFS='|' read -r class docs path expected; do
  got="$(SELECT_IN="$READ_WORLD" SELECT_CARGO_MATRIX=true selection "$class" "$docs" "$path")"
  check "workspace reaches over $class docs_only=$docs $path" "$expected" "$(field cargo_linux_matrix <<<"$got")"
done <<'ROWS'
trivial|true|docs/a.md|{"include":[{"crate":"demo","targets":["--lib"]}]}
render|true|docs/a.md|{"include":[{"crate":"demo","targets":["--lib"]}]}
trivial|true|docs/legal/terms.md|{"include":[{"crate":"demo","targets":["--lib"]}]}
trivial|false|docs/other.md|null
trivial|true|docs/other.md|{"include":[]}
ROWS

# Each declared build name is a build input. Read in the fixture checkout,
# where no file names one, so the search adds no further shard.
while IFS= read -r p; do
  [ "$p" != crates ] || p=crates/demo/src/lib.rs
  check "build name $p is a build input" "$(sed 's/ catalog=[^ ]* smoke=[^ ]*//' <<<"$BUILD_ROW runtime_rust=false")" \
    "$(SELECT_IN="$READ_WORLD" selection micro false "$p" | sed 's/ catalog=[^ ]* smoke=[^ ]*//')"
done <<<"$names"
mkdir -p "$TMP/no-crates"
for class in trivial micro; do
  got="$(SELECT_IN="$TMP/no-crates" SELECT_CARGO_MATRIX=true selection "$class" true docs/a.md)"
  check "an unread crate tree keeps workspace tests and compile lanes on $class" 'true true true null true true' \
    "$(field cargo_linux <<<"$got") $(field cargo_macos <<<"$got") $(field cargo_windows <<<"$got") $(field cargo_linux_matrix <<<"$got") $(field cargo_lint <<<"$got") $(field cargo_windows_check <<<"$got")"
done
# The authored and rendered Slack settings paths from kendex#8394.
# Split the diff input so the reach scan does not treat this test as a reader.
slack_settings=skills/slack/kendex.settings.toml".example"
got="$(SELECT_EVENT=merge_group SELECT_ARG=--event-parity SELECT_CARGO_MATRIX=true \
  selection small false "$slack_settings"$'\n'".agents/$slack_settings")"
check "package data keeps Linux and drops the macOS and Windows Rust jobs" 'true false false' \
  "$(field cargo_linux <<<"$got") $(field cargo_macos <<<"$got") $(field cargo_windows <<<"$got")"
check "package data keeps the existing Linux targets" \
  '{"include":[{"crate":"kendex-cli","targets":["--test","catalog_render_lint","--test","integration"]},{"crate":"kendex-core","targets":["--lib","--test","integration"]}]}' \
  "$(field cargo_linux_matrix <<<"$got")"
# A compiled include reaches the compile lane, and a runtime read does not.
check "an included file is a build input" true \
  "$(SELECT_IN="$READ_WORLD" selection micro false assets/x.json | field cargo_lint)"
check "a runtime input leaves the compile lane off" false \
  "$(SELECT_IN="$READ_WORLD" selection micro false tools/x | field cargo_lint)"

# Catalog-check consumes the explicit catalog layout and its control file;
# cli_smoke consumes its compiled CLI, fixture source and build settings.
# The lanes intentionally take the union. Root README is a run-time Rust
# read, which selects cargo but does not change these two jobs.
# The local suite runner consumes this result, without the class selector's
# conservative package unions. An orch suite takes the shard shard_of gives it,
# and orch-rest is a checkout shard.
# Only Linux takes a checkout, at the shard gate and at the orch shard gate;
# the `macos` column marks the one row per gate that also asserts macOS none.
while IFS='|' read -r path shard expected macos; do
  check "suite kendex: Linux $path $shard" "$expected" \
    "$("$ROOT/tools/ci-job-set" --suite-kendex Linux "$path" "$shard")"
  [ "$macos" = macos ] || continue
  check "suite kendex: macOS $path $shard" none \
    "$("$ROOT/tools/ci-job-set" --suite-kendex macOS "$path" "$shard")"
done <<'ROWS'
skills/orch/tests/lane-marker.sh|orch-state|none
skills/orch/tests/tier-model-fixture.sh|orch-rest|checkout|macos
skills/github/tests/pr-view.test.sh||checkout|macos
skills/jarvis/tests/task.test.sh||checkout
refresh/tests/refresh-consumer.test.sh||checkout
skills/harness-ci/tests/change-class.test.sh||checkout
skills/github-repository-settings/tests/settings-parsing.test.sh||checkout
skills/commit-guards/tests/check.test.sh||none
skills/linear/tests/check.test.sh||none
skills/preflight/tests/check.test.sh||none
skills/worktree/tests/check.test.sh||none
skills/slack/tests/check.test.sh||none
skills/mailbox/tests/check.test.sh||none
skills/deep-research/tests/deep-research.test.mjs||none
tools/tests/guard-range.test.sh||none
hooks/tests/check.test.sh||none
ROWS

printf '\n%s passed, %s failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
