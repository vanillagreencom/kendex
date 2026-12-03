#!/usr/bin/env bash
# Inputs: tools/guard, tools/ci-job-set, tools/macos-test-contracts, tools/macos-test-contracts.json,
# .github/workflows/skill-tests.yml, skills/harness-ci/tests/lib/workflow.sh,
# skills/orch/*, skills/commit-guards/*,
# skills/github/*, skills/deep-research/*, skills/slack/*, skills/bot-instructions/*,
# skills/jarvis/scripts/lib/session-backend.sh, skills/jarvis/scripts/lib/watch.py,
# skills/jarvis/scripts/progress-log, skills/jarvis/scripts/jarvis-section,
# skills/jarvis/tests/consumer-recovery.test.sh, skills/jarvis/tests/section.test.sh,
# skills/jarvis/tests/progress-log.test.sh, skills/jarvis/tests/progress_log_test.py,
# skills/jarvis/tests/command-declarations.test.sh, skills/linear/scripts/lib/issue-validation.sh,
# skills/change-scope/scripts/harness-only,
# skills/change-scope/tests/change-scope.test.sh
# Package selection and PATH are exercised through the production guard and
# battery. The fixture engines model a command added after a release.
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$TEST_DIR/lib/guard-world.sh"

catalog_caller_rows() {
  local workflow="$1" expression command state expected_status expected_stages status stages out
  local caller="$TMP/catalog-caller"
  # shellcheck source=../../skills/harness-ci/tests/lib/workflow.sh
  source "$REPO/skills/harness-ci/tests/lib/workflow.sh"
  expression="$(job_section "$workflow" catalog with | awk '
    /^      suite-command: >-$/ { reading = 1; found++; next }
    reading && /^        / { print substr($0, 9); next }
    { reading = 0 }
    END { exit found != 1 }
  ')" || return 1
  expression="${expression#'${{ '}"
  expression="${expression%' }}'}"
  command="$(gh_eval value '{"github":{"event_name":"merge_group"},"matrix":{"part":"2/2"}}' "$expression" |
    jq -er 'select(type == "string" and length > 0)')" || return 1
  mkdir -p "$caller/tools" "$caller/skills/orch/scripts"
  cat >"$caller/tools/guard" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[[ "$1:$2" == "--released-packages:$HOME/.local/bin/kendex" ]]
[[ ":$PATH:" == *":$HOME/.local/bin:"* ]]
shift 2
if [ "$1" = --list ]; then
  shift
  [[ "$*" == "--part 2/2 --range $CATALOG_BASE" ]]
  printf 'plan\n' >>"$MARKERS"
  case "$TEST_CASE" in
    empty) ;;
    nonempty) printf 'skills/demo/tests/demo.test.sh\n' ;;
    refused) exit 35 ;;
    *) exit 2 ;;
  esac
else
  [[ "$*" == "--part 2/2 --range $CATALOG_BASE" ]]
  printf 'execute\n' >>"$MARKERS"
fi
SH
  cat >"$caller/skills/orch/scripts/setup" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[[ "$AGENT_RUNTIME_CACHE" == "$RUNNER_TEMP/agent-runtime" ]]
printf 'setup\n' >>"$MARKERS"
SH
  chmod +x "$caller/tools/guard" "$caller/skills/orch/scripts/setup"
  cat >"$caller/dependencies" <<'SH'
function /home/linuxbrew/.linuxbrew/bin/brew() {
  case "$*" in
    "install tmux") printf 'tmux-install\n' >>"$MARKERS" ;;
    "--prefix tmux") printf '%s\n' "$PWD" ;;
    *) return 2 ;;
  esac
}
tmux() { [ "$*" = -V ] && printf 'tmux-version\n' >>"$MARKERS"; }
git() { [ "$1:$2:$3" = "diff:--name-only:$CATALOG_BASE" ]; }
SH
  while IFS='|' read -r state expected_status expected_stages; do
    : >"$caller/markers"
    status=0
    # The reusable workflow puts the release bin on PATH before the caller.
    out="$(cd "$caller" && PATH="$HOME/.local/bin:$PATH" MARKERS="$caller/markers" \
      TEST_CASE="$state" CATALOG_BASE=fixture-base RUNNER_TEMP="$caller/runner" \
      "$BASH" -euo pipefail -c '. ./dependencies; '"$command" 2>&1)" || status=$?
    stages="$(paste -sd ' ' "$caller/markers")"
    if [ "$status:$stages" = "$expected_status:$expected_stages" ]; then
      ok "catalog caller with $state plan"
    else
      bad "catalog caller with $state plan" "$status:$stages $out"
    fi
  done <<'ROWS'
empty|0|plan
nonempty|0|plan tmux-install tmux-version setup execute
refused|35|plan
ROWS
}
catalog_caller_rows "${2:-$REPO/.github/workflows/skill-tests.yml}"
if [ "${1-}" = --catalog-caller ]; then
  [ "$FAIL" -eq 0 ]
  exit
fi

git -C "$R" config gc.auto 0
git -C "$R" config maintenance.auto false

mkdir -p "$TMP/released" "$TMP/main" "$R/skills/quiet/tests" "$R/skills/nonconsumer/tests"
# The leg asks the real CI owner which suites a Linux shard gives a kendex;
# guard-world's neutral stub answers none for every suite.
cp "$REPO/tools/ci-job-set" "$REPO/tools/macos-test-contracts" "$REPO/tools/macos-test-contracts.json" "$R/tools/"
for package in deep-research github commit-guards slack bot-instructions; do
  cp -R "$REPO/skills/$package" "$R/skills/$package"
done
printf '#!/bin/sh\nkendex --version >/dev/null\n' > "$R/skills/demo/scripts/demo.sh"
cat > "$TMP/released/kendex" <<'SH'
#!/bin/sh
case "$1" in
  --version) echo 'kendex 1.0.0' ;;
  project) [ "${2-}:${3-}" = list:--json ] || exit 2; printf '[]\n'; printf '1.0.0 project list --json\n' >> "$ENGINE_LOG" ;;
  *) exit 2 ;;
esac
SH
cat > "$TMP/main/kendex" <<'SH'
#!/bin/sh
case "$1" in
  --version) echo 'kendex 1.1.0' ;;
  project) [ "${2-}:${3-}" = list:--json ] || exit 2; printf '[]\n'; printf '1.1.0 project list --json\n' >> "$ENGINE_LOG" ;;
  future-command) exit 0 ;;
  *) exit 2 ;;
esac
SH
chmod +x "$TMP/released/kendex" "$TMP/main/kendex"
printf '#!/bin/sh\nexit 97\n' > "$R/skills/nonconsumer/tests/nonconsumer.test.sh"
cat > "$R/skills/demo/tests/demo.test.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf 'demo\n' >> "$SUITE_LOG"
printf 'pass: 1 fail: 0\n'
SH
cat > "$R/skills/demo/tests/companion.test.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf 'companion\n' >> "$SUITE_LOG"
printf 'pass: 1 fail: 0\n'
SH
mkdir -p "$R/skills/jarvis/scripts/lib" "$R/skills/jarvis/tests" "$R/skills/linear/scripts/lib" \
  "$R/skills/jarvis/workflows" "$R/.agents/skills/jarvis/workflows"
cp "$REPO/skills/jarvis/scripts/progress-log" "$REPO/skills/jarvis/scripts/jarvis-section" "$R/skills/jarvis/scripts/"
cp "$REPO/skills/linear/scripts/lib/issue-validation.sh" "$R/skills/linear/scripts/lib/"
cp "$REPO/skills/jarvis/scripts/lib/watch.py" "$R/skills/jarvis/scripts/lib/"
for suite in command-declarations.test.sh consumer-recovery.test.sh progress-log.test.sh progress_log_test.py section.test.sh; do
  cp "$REPO/skills/jarvis/tests/$suite" "$R/skills/jarvis/tests/"
done
task_workflow=workflows/tasks.md
task_workflows=("$R/skills/jarvis/$task_workflow" "$R/.agents/skills/jarvis/$task_workflow")
for path in "${task_workflows[@]}"; do
  printf '# Task workflow\n' > "$path"
done
cat > "$R/skills/quiet/tests/quiet.test.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf 'untouched\n' >> "$SUITE_LOG"
kendex --version
exit 97
SH
git -C "$R" add -A
entry_points_executable
git -C "$R" commit -qm 'chore: release suite fixtures'
BASE="$(git -C "$R" rev-parse HEAD)"
export SUITE_LOG="$TMP/suite-log"
export ENGINE_LOG="$TMP/engine-log"

run_release() { # BINARY [GUARD [PART [--list]]]
  : > "$SUITE_LOG"
  : > "$ENGINE_LOG"
  RC=0
  local list="${4-}"
  if [ "$list" = --list ]; then
    OUT="$(cd "$R" && CI="${RELEASE_TEST_CI:-false}" PATH="$TMP/main:$PATH" "${2:-$GUARD}" \
      --released-packages "$1" --list ${3:+--part "$3"} --range "$BASE" 2>"$TMP/plan.err")" || RC=$?
  else
    OUT="$(cd "$R" && CI="${RELEASE_TEST_CI:-false}" PATH="$TMP/main:$PATH" "${2:-$GUARD}" \
      --released-packages "$1" ${3:+--part "$3"} --range "$BASE" 2>&1)" || RC=$?
  fi
  RAN="$(sort "$SUITE_LOG" | tr '\n' ' ')"
  ENGINE_CALLS="$(cat "$ENGINE_LOG")"
}

# The merge-group range for #7663 changed this workflow and its render.
# Both progress-log suites reach the program that emits the workflow link.
for path in "${task_workflows[@]}"; do
  printf '\nRevised workflow.\n' >> "$path"
done
git -C "$R" commit -qam 'docs: change the Jarvis task workflow and render'
while IFS='|' read -r part expected; do
  run_release "$TMP/released/kendex" "$GUARD" "$part" --list
  [ "$RC:$RAN:$ENGINE_CALLS" = '0::' ] && [ "$OUT" = "$expected" ] \
    && ok "Jarvis workflow range selects $expected for part $part" \
    || bad "Jarvis workflow range, part $part" "$RC $OUT $(cat "$TMP/plan.err")"
done <<'ROWS'
1/2|skills/jarvis/tests/consumer-recovery.test.sh
2/2|skills/jarvis/tests/progress-log.test.sh
ROWS

# Fail the committed diff inside the classifier while leaving guard's own
# working-tree diff readable. The classifier returns false on that read.
mkdir -p "$TMP/classifier-fault"
cat > "$TMP/classifier-fault/git" <<'SH'
#!/usr/bin/env bash
if [ "${CLASSIFIER_FAULT:-}" = diff ] && [[ " $* " == *' diff --name-only --no-renames '* && ${!#} = HEAD ]]; then
  exit 2
fi
exec "$REAL_GIT" "$@"
SH
cat > "$TMP/classifier-fault/mktemp" <<'SH'
#!/usr/bin/env bash
if [ "${CLASSIFIER_FAULT:-}" = scratch ] && [[ ${2:-} == */kendex-harness-docs.* ]]; then exit 1; fi
exec "$REAL_MKTEMP" "$@"
SH
chmod +x "$TMP/classifier-fault/git" "$TMP/classifier-fault/mktemp"
REAL_MKTEMP=$(command -v mktemp)
for fault in diff scratch; do
  PATH="$TMP/classifier-fault:$PATH" CLASSIFIER_FAULT="$fault" REAL_GIT="$REAL_GIT" REAL_MKTEMP="$REAL_MKTEMP" \
    run_release "$TMP/released/kendex" "$GUARD" 1/2 --list
  [ "$RC:$RAN:$OUT" = '2::' ] && grep -qF 'guard: scan=release-range operation=docs-classification ' "$TMP/plan.err" \
    && ok "a failed classifier $fault refuses a split plan" \
    || bad "a failed classifier $fault refuses a split plan" "$RC $RAN $OUT $(cat "$TMP/plan.err")"
done
git -C "$R" reset -q --hard "$BASE"

# The mixed range keeps the Jarvis suite that declares the Linear validator
# as an input and leaves out its unrelated command declarations.
printf '\n' >> "$R/skills/jarvis/scripts/jarvis-section"
printf '\n' >> "$R/skills/linear/scripts/lib/issue-validation.sh"
git -C "$R" commit -qam 'fix: change Jarvis sections and the Linear validator'
run_release "$TMP/released/kendex" "$GUARD" 1/1 --list
[ "$RC:$RAN" = '0:' ] && grep -qxF 'skills/jarvis/tests/progress-log.test.sh' <<<"$OUT" \
  && grep -qxF 'skills/jarvis/tests/section.test.sh' <<<"$OUT" \
  && ! grep -qxF 'skills/jarvis/tests/command-declarations.test.sh' <<<"$OUT" \
  && ok 'a changed package keeps its cross-package reader' \
  || bad 'a changed package keeps its cross-package reader' "$RC $RAN $OUT $(cat "$TMP/plan.err")"
git -C "$R" reset -q --hard "$BASE"

# A source script or its render keeps its suite. A document without readers selects none.
while IFS='|' read -r path expected; do
  printf '\n' >> "$R/$path"
  run_release "$TMP/released/kendex"
  [ "$RC:${RAN% }" = "0:$expected" ] && ok "suite reach for $path" || bad "suite reach for $path" "$RC $RAN $OUT"
  git -C "$R" reset -q --hard "$BASE"
  git -C "$R" clean -qfd
done <<'ROWS'
skills/demo/scripts/demo.sh|demo
.agents/skills/demo/scripts/demo.sh|demo
skills/demo/README.md|
ROWS

# The mapper can fail after it has accepted a suite from an earlier package.
mkdir -p "$TMP/reach-fault" "$R/skills/alpha/tests"
cat > "$R/skills/alpha/tests/alpha.test.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
kendex --version >/dev/null
printf 'alpha\n' >> "$SUITE_LOG"
printf 'pass: 1 fail: 0\n'
SH
printf '\n' >> "$R/skills/demo/scripts/demo.sh"
cat > "$TMP/reach-fault/awk" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
if [[ ${1:-} == *'function scan_file('* ]]; then
  input=$(cat)
  if [[ $input == *' suite skills/demo/tests/demo.test.sh'* ]]; then
    # A failed read can emit partial output before it exits.
    printf 'N\t0\t/partial\n'
    exit 2
  fi
  exec "$REAL_AWK" "$@" <<< "$input"
fi
exec "$REAL_AWK" "$@"
SH
chmod +x "$TMP/reach-fault/awk"
for part in 1/2 2/2; do
  PATH="$TMP/reach-fault:$PATH" REAL_AWK="$REAL_AWK" run_release "$TMP/released/kendex" "$GUARD" "$part" --list
  [ "$RC:$RAN:$OUT" = '1::' ] && grep -qF 'guard: scan=skills/demo operation=suite-read ' "$TMP/plan.err" \
    && ok "an unread reach refuses to publish split plan $part" \
    || bad "an unread reach refuses to publish split plan $part" "$RC $RAN $OUT $(cat "$TMP/plan.err")"
  PATH="$TMP/reach-fault:$PATH" REAL_AWK="$REAL_AWK" run_release "$TMP/released/kendex" "$GUARD" "$part"
  [ "$RC:$RAN" = '1:' ] && grep -qF 'guard: scan=skills/demo operation=suite-read ' <<<"$OUT" \
    && ok "an unread reach prevents every suite from starting in part $part" \
    || bad "an unread reach prevents every suite from starting in part $part" "$RC $RAN $OUT"
done
PATH="$TMP/reach-fault:$PATH" REAL_AWK="$REAL_AWK" run_release "$TMP/released/kendex"
[ "$RC:$RAN" = '0:alpha companion demo ' ] && grep -qF 'guard-note: suites=all reason=unreadable ' <<<"$OUT" \
  && ok 'an unread reach retains every eligible suite in an unsplit run' \
  || bad 'an unread reach retains every eligible suite in an unsplit run' "$RC $RAN $OUT"
git -C "$R" reset -q --hard "$BASE"
git -C "$R" clean -qfd

# The package rows use whole shipped noncallers, including Node comments and
# shell strings. Positive rows retain actual caller source with short suites
# to observe dispatch. The prose rows cover comments and quoted separators.
while IFS='|' read -r kind input expected engine_expected scan_expected; do
  case "$kind" in
    package) printf '\n' >> "$R/skills/$input/README.md" ;;
    prose)
      cat > "$R/skills/nonconsumer/tests/nonconsumer.test.sh" <<SH
#!/bin/sh
cat <<'HELP'
$input
HELP
$input
exit 97
SH
      ;;
    caller|python-variable)
      mkdir -p "$R/skills/nonconsumer/scripts/lib"
      cp "$REPO/$input" "$R/skills/nonconsumer/scripts/lib/${input##*/}"
      cat > "$R/skills/nonconsumer/tests/nonconsumer.test.sh" <<'SH'
#!/bin/sh
printf 'caller\n' >> "$SUITE_LOG"
printf 'pass: 1 fail: 0\n'
SH
      if [ "$kind" = python-variable ]; then
        # Jarvis's ddd9aa0f0 chose argv before calling checked. Keep the
        # shipped shell caller that sorts before watch.py in the same package.
        cat > "$R/skills/nonconsumer/scripts/lib/watch.py" <<'PY'
def destination_projects(destination, timeout=60):
    if destination.host:
        argv = host_args(destination, "kendex project list --json")
    else:
        argv = ["kendex", "project", "list", "--json"]
    text = checked(argv, operation="project-list", timeout=timeout)
    return text
PY
      fi
      ;;
    empty)
      mkdir -p "$R/skills/nonconsumer/scripts/lib"
      cp "$REPO/$input" "$R/skills/nonconsumer/scripts/lib/${input##*/}"
      ;;
    python)
      mkdir -p "$R/skills/nonconsumer/scripts/lib"
      cp "$REPO/$input" "$R/skills/nonconsumer/scripts/lib/${input##*/}"
      cat > "$R/skills/nonconsumer/tests/nonconsumer.test.sh" <<'SH'
#!/bin/sh
set -eu
python3 -B - "${0%/*}/../scripts/lib/watch.py" <<'PY'
import importlib.util
import sys

spec = importlib.util.spec_from_file_location('watch', sys.argv[1])
watch = importlib.util.module_from_spec(spec)
spec.loader.exec_module(watch)
assert watch.project_roots() == []
PY
printf 'caller\n' >> "$SUITE_LOG"
printf 'pass: 1 fail: 0\n'
SH
      cat > "$R/skills/nonconsumer/tests/companion.test.sh" <<'SH'
#!/bin/sh
printf 'companion\n' >> "$SUITE_LOG"
printf 'pass: 1 fail: 0\n'
SH
      ;;
    *) bad 'unknown selection fixture kind' "$kind"; exit 1 ;;
  esac
  run_release "$TMP/released/kendex"
  matched=1
  [ "$RC:${RAN% }" = "$expected" ] && [ "$ENGINE_CALLS" = "$engine_expected" ] || matched=0
  if [ "$expected" = 0: ]; then
    [[ "$OUT" != *'leg=package-suites package='* ]] || matched=0
  fi
  if [ -n "$scan_expected" ]; then
    [[ $'\n'"$OUT"$'\n' == *$'\n'"guard: scan=$scan_expected"$'\n'* ]] || matched=0
  fi
  [ "$matched" -eq 1 ] && ok "selection $kind: ${input:-no CLI text}" || bad "selection $kind: $input" "$RC $RAN engine=$ENGINE_CALLS $OUT"
  git -C "$R" reset -q --hard "$BASE"
  git -C "$R" clean -qfd
done <<'ROWS'
package|deep-research|0:
package|github|0:
package|commit-guards|0:
package|slack|0:
package|bot-instructions|0:
empty|skills/slack/scripts/lib/__init__.py|0:
empty|skills/bot-instructions/scripts/lib/__init__.py|0:
prose||0:
prose|https://github.com/vanillagreencom/kendex/blob/main/skills/commit-guards/DEVELOPMENT.md#the-pre-push-lane|0:
prose|echo "a title (kendex#537)"|0:
prose|echo "reinstall; kendex refresh"|0:
prose|echo ready # reinstall; kendex refresh|0:
caller|skills/change-scope/tests/change-scope.test.sh|0:caller
python|skills/jarvis/scripts/lib/watch.py|0:caller companion|1.0.0 project list --json
python-variable|skills/jarvis/scripts/lib/session-backend.sh|1:caller||skills/nonconsumer/scripts/lib/watch.py
ROWS

# The existing runner owns which orch suites run alone, through its ALONE
# list. The copy this leg runs names a suite of its own there, whatever the
# list holds, and native dispatch must start it after a pooled suite even
# with a single worker. Its name sorts ahead of the pooled one, so only the
# hold puts it last. No elapsed-time assertion or second isolation list is
# needed.
alone_name=aaa-alone
mkdir -p "$R/skills/orch/tests/lib" "$TMP/native/tools" "$TMP/native/skills/orch" "$TMP/one-worker"
cp "$GUARD" "$TMP/native/tools/guard"
cp "$REPO/skills/orch/tests/run-all.sh" "$R/skills/orch/tests/run-all.sh"
python3 - "$R/skills/orch/tests/run-all.sh" "$alone_name" <<'PY'
from pathlib import Path
import sys
path = Path(sys.argv[1])
source = path.read_text()
needle = '\nALONE=(\n'
assert source.count(needle) == 1
planted = source.replace(needle, needle + '  ' + sys.argv[2] + '\n')
assert planted != source
path.write_text(planted)
PY
cp "$REPO/skills/orch/tests/lib/git-env.sh" "$R/skills/orch/tests/lib/git-env.sh"
cp "$REPO/skills/orch/tests/lib/suite-process.sh" "$R/skills/orch/tests/lib/suite-process.sh"
ln -s "$R/skills/orch/tests" "$TMP/native/skills/orch/tests"
ln -s "$REPO/skills/orch/scripts" "$TMP/native/skills/orch/scripts"
ln -s "$REPO/skills/orch/scripts" "$R/skills/orch/scripts"
ln -s "$REPO/skills/github" "$TMP/native/skills/github"
ln -s "$REPO/skills/commit-guards" "$TMP/native/skills/commit-guards"
for tool in ci-job-set macos-test-contracts macos-test-contracts.json; do
  ln -s "$REPO/tools/$tool" "$TMP/native/tools/$tool"
done
printf '#!/bin/sh\necho 1\n' > "$TMP/one-worker/nproc"
chmod +x "$TMP/one-worker/nproc"
for name in "$alone_name" zzz-pooled; do
  cat > "$R/skills/orch/tests/$name.sh" <<SH
#!/bin/sh
kendex --version >/dev/null
printf '%s\n' '$name' >> "\$SUITE_LOG"
printf 'pass: 1 fail: 0\n'
SH
done
OUT=""
RC=0
PATH="$TMP/one-worker:$PATH" run_release "$TMP/released/kendex" "$TMP/native/tools/guard"
order="$(tr '\n' ' ' < "$SUITE_LOG")"
[ "$RC:$order" = "0:zzz-pooled $alone_name " ] && ok 'orch native dispatch retains runner isolation order' || bad 'orch native dispatch retains runner isolation order' "$RC $order $OUT"

# A caller suite in a shard CI gives a kendex (orch-rest) runs; a suite in
# one CI gives none (orch-state) cannot depend on one and does not.
cp "$GUARD" "$TMP/native/tools/guard"
rm "$R/skills/orch/tests/$alone_name.sh" "$R/skills/orch/tests/zzz-pooled.sh"
for name in zzz-caller zzz-second; do
  cat > "$R/skills/orch/tests/$name.sh" <<SH
#!/bin/sh
printf '%s\n' '$name' >> "\$SUITE_LOG"
[ '$name' != zzz-caller ] || kendex future-command || exit 1
printf 'pass: 1 fail: 0\n'
SH
done
printf '#!/bin/sh\nprintf "lane_zzz\\n" >> "$SUITE_LOG"\nexit 97\n' > "$R/skills/orch/tests/lane_zzz.sh"
run_release "$TMP/released/kendex" "$TMP/native/tools/guard"
[ "$RC" -ne 0 ] && [ "$RAN" = 'zzz-caller zzz-second ' ] && [[ "$OUT" == *'suite=zzz-caller '*'fail=1'* ]] \
  && [[ "$OUT" == *'remedy=release-engine'* ]] && [[ "$OUT" == *'selected-suite=skills/orch/tests/zzz-caller.sh'* ]] \
  && [[ "$OUT" != *'selected-suite=skills/orch/tests/lane_zzz.sh'* ]] && [[ "$OUT" != *'reason=kendex-unread'* ]] \
  && ok 'kendex suites only: the caller fails under the release engine' \
  || bad 'kendex suites only: the caller fails under the release engine' "$RC $RAN $OUT"
run_release "$TMP/main/kendex" "$TMP/native/tools/guard"
[ "$RC:$RAN" = '0:zzz-caller zzz-second ' ] && ok 'kendex suites only: the next engine passes' || bad 'kendex suites only: the next engine passes' "$RC $RAN $OUT"

# The catalog job sets CI=true, and runs the orch suites an offline run does.
RELEASE_TEST_CI=true run_release "$TMP/main/kendex" "$TMP/native/tools/guard"
[ "$RC:$RAN" = '0:zzz-caller zzz-second ' ] \
  && ok 'CI released packages run the orch suites a checkout shard gives a kendex' \
  || bad 'CI released packages run the orch suites a checkout shard gives a kendex' "$RC $RAN $OUT"

# Each part runs its share of the selected suites, and the parts cover them;
# a part with no share runs nothing.
while IFS='|' read -r part expected expected_plan; do
  run_release "$TMP/main/kendex" "$TMP/native/tools/guard" "$part" --list
  [ "$RC:$RAN:$ENGINE_CALLS" = '0::' ] && [ "$OUT" = "${expected_plan// /$'\n'}" ] \
    && ok "plan for part $part matches the execution share without running it" \
    || bad "plan for part $part" "$RC $RAN $OUT"
  run_release "$TMP/main/kendex" "$TMP/native/tools/guard" "$part"
  [ "$RC:$RAN" = "$expected" ] && ok "part $part" || bad "part $part" "$RC $RAN $OUT"
done <<'ROWS'
1/2|0:zzz-caller |skills/orch/tests/zzz-caller.sh
2/2|0:zzz-second |skills/orch/tests/zzz-second.sh
1/1|0:zzz-caller zzz-second |skills/orch/tests/zzz-caller.sh skills/orch/tests/zzz-second.sh
3/3|0:|
ROWS
for part in 0/2 3/2 2 1/x 1/2/3 /2; do
  run_release "$TMP/main/kendex" "$TMP/native/tools/guard" "$part"
  [ "$RC:$RAN" = 2: ] && [[ "$OUT" == "guard: argument=--part=$part"* ]] && ok "part refused: $part" || bad "part refused: $part" "$RC $RAN $OUT"
done

# Unreadable selection evidence runs the whole package, under a note, in an
# unsplit run. A part of a split run fails: its share is of a list the other
# parts may have read.
cp "$GUARD" "$TMP/native/tools/guard"
rm "$TMP/native/tools/ci-job-set"
run_release "$TMP/main/kendex" "$TMP/native/tools/guard"
[ "$RC:$RAN" = '1:lane_zzz zzz-caller zzz-second ' ] && [[ "$OUT" == *'guard-note: suites=all reason=kendex-unread tree=skills/orch'* ]] \
  && ok 'an unread kendex selection runs the whole package' || bad 'an unread kendex selection runs the whole package' "$RC $RAN $OUT"
run_release "$TMP/main/kendex" "$TMP/native/tools/guard" 2/2
[ "$RC:$RAN" = '1:' ] && [[ "$OUT" == *'guard: kendex-unread=skills/orch'* ]] && [[ "$OUT" != *'reason=kendex-unread'* ]] \
  && ok 'an unread kendex selection fails a split part' || bad 'an unread kendex selection fails a split part' "$RC $RAN $OUT"
run_release "$TMP/main/kendex" "$TMP/native/tools/guard" 1/1 --list
[ "$RC:$RAN:$OUT" = '1::' ] && grep -qxF 'guard: kendex-unread=skills/orch' "$TMP/plan.err" \
  && ok 'an unread checkout policy refuses to publish a plan' \
  || bad 'an unread checkout policy refuses to publish a plan' "$RC $RAN $OUT"
ln -s "$REPO/tools/ci-job-set" "$TMP/native/tools/ci-job-set"
git -C "$R" reset -q --hard "$BASE"
git -C "$R" clean -qfd

# This file calls the script behind a variable; testing only the directly
# named demo suite would miss the incompatibility.
mkdir -p "$R/skills/demo/scripts"
printf '#!/bin/sh\nkendex future-command\n' > "$R/skills/demo/scripts/future.sh"
cat > "$R/skills/demo/tests/companion.test.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf 'companion\n' >> "$SUITE_LOG"
script="$(dirname "$0")/../scripts/future.sh"
sh "$script"
printf 'pass: 1 fail: 0\n'
SH
run_release "$TMP/released/kendex"
[ "$RC" -ne 0 ] && [[ "$OUT" == *'version=1.0.0 leg=package-suites package=skills/demo'* ]] \
  && [[ "$OUT" == *'companion.test'* ]] && [[ "$OUT" == *'remedy=release-engine'* ]] \
  && ok 'unreleased command fails with package, suite and engine identified' \
  || bad 'unreleased command fails with package, suite and engine identified' "$RC $OUT"
run_release "$TMP/main/kendex"
[ "$RC:$RAN" = '0:companion ' ] && ok 'selected suite passes with the next engine' || bad 'selected suite passes with the next engine' "$RC $RAN $OUT"

# Must-fail: letting the inherited main engine outrank the supplied release
# turns the same incompatible package green. Keep the export in the copy.
MUTANT="$MUTANT_TOOLS/guard"
python3 - "$GUARD" "$MUTANT" <<'PY'
from pathlib import Path
import sys
source = Path(sys.argv[1]).read_text()
needle = 'export PATH="$release_dir:$PATH"'
assert source.count(needle) == 1
mutant = source.replace(needle, 'export PATH="$PATH:$release_dir"')
assert mutant != source
Path(sys.argv[2]).write_text(mutant)
PY
chmod +x "$MUTANT"
run_release "$TMP/released/kendex" "$MUTANT"
[ "$RC:$RAN" = '0:companion ' ] && ok 'control: main first on PATH hides the incompatibility' || bad 'control: main first on PATH hides the incompatibility' "$RC $RAN $OUT"

printf '\npass: %s fail: %s\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
