#!/usr/bin/env bash
# The world every tools/guard suite starts from: a seeded repository that
# passes a guard run as it stands. It carries a demo skill with every render
# in step, an agent rendered to all three harness directories, a demo hook
# rendered to two of them (the real tree's hook sets differ), a hook test that
# renders nowhere, a temporary-fixture test that predates rooted(), the
# directories tools/bash32-lint scans and the tools/ tree tools/bash32-parse
# adds to them. A suite plants its own defects and comes
# back here with reset_world. Sourced after the suite's `set -euo pipefail`
# and git-variable preamble; what a suite reads from here:
#   R                        the world; GUARD, REPO, REAL_GIT, REAL_AWK, TMP
#   run_guard [VAR=VALUE...] guard in the world, --full under FULL_GUARD=1;
#                            sets OUT and RC
#   GUARD_TEST_ENV           optional explicit child environment options
#   mutant_guard SED-EXPR    stage a guard copy with the edit applied; false
#                            when the edit changed nothing
#   run_mutant               the copy at commit time; sets OUT and RC
#   reset_world              the seeded commit, an empty index, a clean tree
#   entry_points_executable [DIR]  the bit on each staged entry point
#                            tools/exec-bits names in DIR, R by default
#   suite_report PATH        the runner's report line in OUT for the shell
#                            suite at PATH, empty where it did not run
#   ok / bad                 the tally in PASS and FAIL
# The guard runs shell suites through skills/orch/tests/run-all.sh, which reds
# a suite that prints no row, so each suite a world plants prints one.
# The fixture build below is unchecked line by line and stands on errexit.
# Inputs: kendex.settings.toml
set -euo pipefail

GUARD_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$GUARD_LIB_DIR/../../.." && pwd)"
GUARD="$REPO/tools/guard"
REAL_GIT="$(command -v git)"
REAL_AWK="$(command -v awk)"
TMP="$(mktemp -d)" || { echo "guard-world: mktemp -d failed" >&2; exit 1; }
mkdir -p "$TMP/nohooks"
trap 'rm -rf "$TMP"' EXIT

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf '  ok    %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf '  FAIL  %s\n        %s\n' "$1" "${2:-}"; }

R="$TMP/repo"
# Copied runners ask the CI owner about their suites. These neutral worlds
# have no checkout CLI; the environment contract suite installs the real
# owner in its own world to exercise both query results.
guard_fixture_suite_environment() { # ROOT
  mkdir -p "$1/tools"
  cat > "$1/tools/ci-job-set" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[ "${1-}" = --suite-kendex ] || exit 2
printf 'none\n'
SH
  chmod +x "$1/tools/ci-job-set"
}
# tools/exec-bits refuses a skill script, skill test or hook test staged at
# 100644. A world that plants one stages it, then calls this to give every
# file the real tool names the bit on disk and in the index, so the roster
# stays the tool's alone.
entry_points_executable() { # [DIR] — the world R when omitted
  local dir="${1:-$R}" listed p status=0
  listed="$(cd "$dir" && "$REPO/tools/exec-bits")" || status=$?
  [ "$status" -le 1 ] || { echo "guard-world: exec-bits=$status dir=$dir" >&2; exit 2; }
  while IFS= read -r p; do
    [ -n "$p" ] || continue
    chmod +x "$dir/$p"
    git -C "$dir" update-index --chmod=+x -- "$p"
  done < <(printf '%s\n' "$listed" | sed -n 's/^not executable in git: //p')
}
mkdir -p "$R/.claude" "$R/tools"
guard_fixture_suite_environment "$R"
mkdir -p "$R/crates/core/tests"
git -C "$R" init -q
git -C "$R" symbolic-ref HEAD refs/heads/main
git -C "$R" config user.email test@example.com
git -C "$R" config user.name test
printf '[]\n' >"$R/.kendex-generated.json"
git -C "$R" config core.hooksPath "$TMP/nohooks"
printf '# fixture\n' >"$R/AGENTS.md"
cat >"$R/kendex.toml" <<'TOML'
schema = 7
[bot-instructions]
schema = 1
[bot-instructions.repo]
name = "fixture"
summary = "A repository for guard checks."
TOML
printf '%s\n' \
  'fn existing_fixture() {' \
  '    let tmp = tempfile::tempdir().unwrap();' \
  '    drop(tmp);' \
  '}' >"$R/crates/core/tests/existing_temp.rs"
# A crate tools/rust-reads places, which every guard run reads.
printf '[package]\nname = "kendex-core"\n\n[lints]\nworkspace = true\n' >"$R/crates/core/Cargo.toml"
# The bash32-lint lane runs on every pass and resolves its exception entries
# and its hand-named roster entries against the repository it runs in, so the
# fixture derives each rather than copying a list that goes stale with it. An
# exception directory holds no shell file; a roster one dies without one.
# -E on the exception read, because `\|` alternation inside `\(...\)` is a GNU
# BRE extension: BSD sed reads it as a literal bar, so the loop below creates
# no exception directory and every guard pass dies in the bash32-lint lane.
while IFS= read -r e; do
  mkdir -p "$R/$e" && printf 'not shell\n' >"$R/$e/README.md"
done < <(sed -nE 's#^NO_(SCAN|SHELL)="(.*)"$#\2#p' "$REPO/tools/bash32-lint" | tr ' ' '\n' | grep .)
while IFS= read -r e; do
  mkdir -p "$R/$e" && printf '#!/usr/bin/env bash\necho rostered\n' >"$R/$e/rostered.sh"
done < <(sed -n 's#^  set -- \(.*\)$#\1#p' "$REPO/tools/bash32-lint" | tr ' ' '\n' | grep -v '[*]')
# tools/ is the covered set tools/bash32-parse adds to that roster, and a
# covered directory holding no shell file is a refusal there as it is here.
printf '#!/usr/bin/env bash\necho tooled\n' >"$R/tools/demo-tool.sh"
# The render carries no tests/: a skill's suites are never rendered.
mkdir -p "$R/skills/demo/scripts" "$R/skills/demo/tests" \
  "$R/.agents/skills/demo/scripts" \
  "$R/agents" "$R/.claude/agents" "$R/.codex/agents" "$R/.pi/agents"
printf '#!/usr/bin/env bash\necho demo\n' >"$R/skills/demo/scripts/demo.sh"
printf '#!/usr/bin/env bash\necho "pass: 1   fail: 0"\n' >"$R/skills/demo/tests/demo.test.sh"
printf '#!/usr/bin/env bash\necho accented\n' >"$R/skills/demo/scripts/frappé.sh"
cp "$R/skills/demo/scripts/demo.sh" "$R/.agents/skills/demo/scripts/demo.sh"
cp "$R/skills/demo/scripts/frappé.sh" "$R/.agents/skills/demo/scripts/frappé.sh"
# The agent takes its own name: the settings file declares agents and hooks
# as changelog packages, and one name may have only one package file.
printf '# scout agent\n' >"$R/agents/scout.md"
printf '# scout agent render\n' >"$R/.claude/agents/scout.md"
printf 'name = "scout"\n' >"$R/.codex/agents/scout.toml"
printf '# scout agent render\n' >"$R/.pi/agents/scout.md"
mkdir -p "$R/hooks/tests" "$R/.claude/hooks" "$R/.codex/hooks" "$R/.pi/kendex/hooks"
printf '#!/usr/bin/env bash\necho hooked\n' >"$R/hooks/demo.sh"
printf '#!/usr/bin/env bash\necho "pass: 1   fail: 0"\n' >"$R/hooks/tests/demo.test.sh"
cp "$R/hooks/demo.sh" "$R/.claude/hooks/demo.sh"
cp "$R/hooks/demo.sh" "$R/.codex/hooks/demo.sh"
printf '#!/usr/bin/env bash\necho other\n' >"$R/.pi/kendex/hooks/other.sh"
# The command-safety policy lane reads the Quickshell example in the
# repository's own doc; the world carries the real one so every guard run has
# it, and the real settings file the other lanes read.
mkdir -p "$R/docs/authoring"
cp "$REPO/kendex.settings.toml" "$R/kendex.settings.toml"
cp "$REPO/docs/authoring/command-safety.md" "$R/docs/authoring/command-safety.md"
git -C "$R" add -A
entry_points_executable
git -C "$R" commit -q -m fixture
SEED="$(git -C "$R" rev-parse HEAD)"

# The guard's one runner call names a suite <tree>--<base>, or <base> where
# the call held one battery, so the bare form stands for PATH only where that
# battery is PATH's tree.
suite_report() { # PATH
  local base=${1##*/} tree=${1%/tests/*} call want
  base=${base%.sh}
  want="suite=${tree##*/}--$base"
  call="$(sed -n 's#^=== skills/orch/tests/run-all.sh ##p' <<<"$OUT")"
  case " $call " in
    *" --battery "*" --battery "*) ;;
    *" --battery $tree/tests "*) want="suite=$base" ;;
  esac
  awk -v want="$want" '$1 == want' <<<"$OUT"
}

reset_world() { # — the seeded commit, an empty index and a clean tree
  git -C "$R" reset -q --hard "$SEED"
  git -C "$R" clean -qfd
}

# The space bounds every guard run takes, low enough that no host's free space
# refuses a row that is not about space; a row about space overrides them.
GUARD_TEST_BOUNDS=(GUARD_MIN_FREE_GB=1 GUARD_EXHAUSTED_FREE_MB=1)
run_guard() { # [VAR=VALUE...] — sets OUT and RC
  OUT=""
  RC=0
  args=()
  [ "${FULL_GUARD:-0}" -eq 0 ] || args+=(--full)
  OUT="$(cd "$R" && env ${GUARD_TEST_ENV[@]+"${GUARD_TEST_ENV[@]}"} "${GUARD_TEST_BOUNDS[@]}" "$@" "$GUARD" ${args[@]+"${args[@]}"} 2>&1 </dev/null)" || RC=$?
}

# A mutant is a copy of guard with one edit, run in place of it: it removes
# one check and expects the planted defect to pass, proving the red beside it
# came from that check and not from a neighbour. The copy sits beside a copy
# of each sibling tool guard runs and under a link to the package tree,
# because guard resolves its sibling tools and the packages next to itself.
ln -s "$REPO/.agents" "$TMP/.agents"
ln -s "$REPO/skills" "$TMP/skills"
ln -s "$R/tools" "$TMP/tools"
MUTANT_TOOLS="$TMP/mutant-tools"
mkdir -p "$MUTANT_TOOLS"
cp "$REPO/tools/bash32-lint" "$MUTANT_TOOLS/bash32-lint"
cp "$REPO/tools/exec-bits" "$MUTANT_TOOLS/exec-bits"
cp "$REPO/tools/bash32-parse" "$MUTANT_TOOLS/bash32-parse"
cp "$REPO/tools/test-roster" "$MUTANT_TOOLS/test-roster"
cp "$REPO/tools/shipped-refs" "$MUTANT_TOOLS/shipped-refs"
cp "$REPO/tools/retired-refs" "$MUTANT_TOOLS/retired-refs"
cp "$REPO/tools/ci-job-set" "$MUTANT_TOOLS/ci-job-set"
cp "$REPO/tools/macos-test-contracts" "$REPO/tools/macos-test-contracts.json" "$MUTANT_TOOLS/"
cp "$REPO/tools/rust-reads" "$MUTANT_TOOLS/rust-reads"
cp -R "$REPO/tools/lib" "$MUTANT_TOOLS/lib"
mutant_guard() { # SED-EXPR — stage a guard copy with that edit applied
  sed "$1" "$GUARD" >"$MUTANT_TOOLS/guard"
  chmod +x "$MUTANT_TOOLS/guard"
  ! cmp -s "$GUARD" "$MUTANT_TOOLS/guard"
}
run_mutant() { # — sets OUT and RC
  OUT=""
  RC=0
  OUT="$(cd "$R" && env ${GUARD_TEST_ENV[@]+"${GUARD_TEST_ENV[@]}"} "$MUTANT_TOOLS/guard" 2>&1 </dev/null)" || RC=$?
}
