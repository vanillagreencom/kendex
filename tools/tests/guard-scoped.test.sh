#!/usr/bin/env bash
# Direct launch coverage stays local; production caller coverage stays in CI.
# Inputs: tools/guard, tools/ci-job-set, .github/workflows/skill-tests.yml
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$TEST_DIR/lib/guard-world.sh"

final_publication_coverage() {
  local base head_tree context="$TMP/final-context.json" paths run workflow marker
  local trace="$TMP/final-invocations" fixture_bin="$TMP/final-bin" real_cargo real_uname expected expected_local
  local platform hosted_rows="$TMP/hosted-cargo-rows" hosted_matrix read_kind native docs linux_manifest darwin_manifest
  local manifest expected_test local_tests mutation control mutant_tests coverage
  reset_world
  real_cargo=$(command -v cargo)
  real_uname=$(command -v uname)
  mkdir -p "$fixture_bin" "$R/.github/workflows" "$R/crates/core/src" "$R/crates/cli/tests" "$R/tools/tests" \
    "$R/crates/fixture-ui/src" "$R/crates/fixture-ui/tests" "$R/skills/commit-guards/scripts/lib" \
    "$R/skills/commit-guards/docs" \
    "$R/skills/orch/runtime/src" "$R/skills/orch/tests/rust" "$R/.agents/skills/orch/runtime/src" \
    "$R/skills/slack/tests" "$R/pi-extensions/pi-hooks" "$R/pi-extensions/pi-questions" "$R/pi-extensions/uncovered"
  cp "$REPO/.github/workflows/skill-tests.yml" "$R/.github/workflows/"
  printf '[workspace]\nresolver = "2"\nmembers = ["crates/core", "crates/cli", "crates/fixture-ui"]\n' >"$R/Cargo.toml"
  printf '[package]\nname = "kendex-cli"\nversion = "0.1.0"\n\n[lints]\nworkspace = true\n' >"$R/crates/cli/Cargo.toml"
  printf '\n[workspace.lints.rust]\n' >>"$R/Cargo.toml"
  printf 'fn main() {}\n' >"$R/crates/cli/tests/cli_smoke.rs"
  printf '\n[[test]]\nname = "cli_smoke"\npath = "tests/cli_smoke.rs"\n' >>"$R/crates/cli/Cargo.toml"
  cat >>"$R/crates/core/Cargo.toml" <<'TOML'
[[test]]
name = "existing_temp"
path = "tests/existing_temp.rs"
TOML
  printf 'pub fn fixture() {}\n' >"$R/crates/core/src/lib.rs"
  printf '\nlet root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pi-extensions/uncovered");\n' >>"$R/crates/core/tests/existing_temp.rs"
  cat >>"$R/crates/core/src/lib.rs" <<'RUST'
#[test]
fn package_docs() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/commit-guards/docs");
    assert!(dir.is_dir());
}
RUST
  cat >"$R/crates/fixture-ui/Cargo.toml" <<'TOML'
[package]
name = "kendex-app"
version = "0.1.0"
[lints]
workspace = true
[[test]]
name = "integration"
path = "tests/integration.rs"
TOML
  printf '#[cfg(target_os = "linux")]\n#[test]\nfn linux_unit_test() {}\n' >"$R/crates/fixture-ui/src/lib.rs"
  cat >"$R/crates/fixture-ui/tests/integration.rs" <<'RUST'
#[test]
fn bundled_guards() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/commit-guards");
    assert!(root.is_dir());
    assert!(!include_str!("../../../skills/commit-guards/scripts/lib/compile-input.txt").is_empty());
}

#[test]
fn reads_one_package_doc() {
    let doc = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/commit-guards/docs/one.md");
    assert!(doc.is_file());
}
RUST
  printf '# Commit Guards\n' >"$R/skills/commit-guards/SKILL.md"
  printf '#!/usr/bin/env bash\n' >"$R/skills/commit-guards/scripts/lib/skill-roots.sh"
  printf 'compile input\n' >"$R/skills/commit-guards/scripts/lib/compile-input.txt"
  printf '# One package doc\n' >"$R/skills/commit-guards/docs/one.md"
  cat >"$R/skills/orch/runtime/Cargo.toml" <<'TOML'
[package]
name = "fixture-runtime"
version = "0.1.0"
[workspace]
[[test]]
name = "validate"
path = "../tests/rust/validate.rs"
TOML
  printf 'pub fn fixture() {}\n' >"$R/skills/orch/runtime/src/lib.rs"
  cp "$R/skills/orch/runtime/Cargo.toml" "$R/.agents/skills/orch/runtime/Cargo.toml"
  cp "$R/skills/orch/runtime/src/lib.rs" "$R/.agents/skills/orch/runtime/src/lib.rs"
  printf 'fn fixture() {}\n' >"$R/skills/orch/tests/rust/validate.rs"
  # The docs-only row leaves Bash lint local.
  printf '#!/usr/bin/env bash\n:\n' >"$R/skills/orch/tests/fixture-helper.bash"
  printf '#!/usr/bin/env bash\nprintf "shell\\n" >>"$TRACE"\necho "pass: 1 fail: 0"\n' >"$R/skills/demo/tests/demo.test.sh"
  printf '\nFIXTURE_SCOPED_KEY = "a"\n' >>"$R/kendex.settings.toml"
  printf '[env]\nFIXTURE_SCOPED_KEY = "a"\n' >"$R/skills/slack/kendex.settings.toml.example"
  printf '#!/usr/bin/env bash\nprintf "scoped shell\\n" >>"$TRACE"\necho "pass: 1 fail: 0"\n' >"$R/skills/slack/tests/settings.test.sh"
  printf '#!/usr/bin/env bash\n# Inputs: kendex.settings.toml\nprintf "settings tool\\n" >>"$TRACE"\necho "pass: 1 fail: 0"\n' >"$R/tools/tests/settings.test.sh"
  printf '#!/usr/bin/env bash\nprintf "partition %%s\\n" "$*" >>"$TRACE"\necho "pass: 1 fail: 0"\n' >"$R/tools/tests/orch-shard-partition.test.sh"
  printf '{"scripts":{"test":"fixture"}}\n' >"$R/pi-extensions/pi-questions/package.json"
  printf '{"scripts":{"test":"fixture","test:ci":"fixture"}}\n' >"$R/pi-extensions/uncovered/package.json"
  cp "$R/pi-extensions/uncovered/package.json" "$R/pi-extensions/pi-hooks/package.json"
  printf 'fixture\n' >"$R/pi-extensions/pi-hooks/fixture.ts"
  printf 'fixture\n' >"$R/pi-extensions/pi-questions/fixture.ts"
  printf 'fixture\n' >"$R/pi-extensions/uncovered/fixture.ts"
  cat >"$fixture_bin/cargo" <<'SH'
#!/usr/bin/env bash
case "$1" in metadata | read-manifest) exec "$REAL_CARGO" "$@" ;; esac
if [ "$*" = 'clippy --version' ]; then exit 0; fi
printf 'cargo %s\n' "$*" >>"$TRACE"
SH
  cat >"$fixture_bin/npm" <<'SH'
#!/usr/bin/env bash
if [ "$1" = --version ]; then echo fixture; exit 0; fi
printf 'npm %s %s\n' "${PWD##*/}" "$*" >>"$TRACE"
SH
  cat >"$fixture_bin/uname" <<'SH'
#!/usr/bin/env bash
if [ "$*" = -s ] && [ -n "$FIXTURE_HOST_OS" ]; then
  printf '%s\n' "$FIXTURE_HOST_OS"
else
  exec "$REAL_UNAME" "$@"
fi
SH
  chmod +x "$fixture_bin/cargo" "$fixture_bin/npm" "$fixture_bin/uname"
  git -C "$R" add -A
  entry_points_executable
  git -C "$R" commit -qm 'final coverage fixture'
  base=$(git -C "$R" rev-parse HEAD)
  for marker in crates/core/src/lib.rs skills/orch/tests/rust/validate.rs skills/demo/tests/demo.test.sh \
    pi-extensions/pi-hooks/fixture.ts pi-extensions/pi-questions/fixture.ts pi-extensions/uncovered/fixture.ts; do
    printf '\n' >>"$R/$marker"
  done
  # The scoped settings rule reaches Slack through its declared key, which
  # the hosted path reaches only through the tools suite's direct input note.
  sed 's/^FIXTURE_SCOPED_KEY = "a"$/FIXTURE_SCOPED_KEY = "b"/' "$R/kendex.settings.toml" >"$TMP/final-settings.toml"
  mv "$TMP/final-settings.toml" "$R/kendex.settings.toml"
  git -C "$R" commit -qam 'final coverage candidate'
  final_fixture_context() {
    head_tree=$(git -C "$R" rev-parse 'HEAD^{tree}')
    paths=$(git -C "$R" diff --no-renames --name-only "$base" HEAD --)
    jq -n --arg base "$base" --arg tree "$head_tree" --arg paths "$paths" '
      {version: 1, purpose: "final-publication", base: $base, tree: $tree,
       change_class: "standard", paths: ($paths | split("\n"))}' >"$context"
  }
  final_fixture_run() { # [PLATFORM] [GUARD] [DOCS_ONLY]
    final_fixture_context
    : >"$trace"
    RC=0
    OUT=$(cd "$R" && PATH="$fixture_bin:$PATH" REAL_CARGO="$real_cargo" TRACE="$trace" \
      REAL_UNAME="$real_uname" FIXTURE_HOST_OS="${1:-}" DEV_VALIDATE_SCOPED=true DEV_VALIDATE_MODE=ci \
      DEV_VALIDATE_CI_EVENT=merge_group DEV_VALIDATE_CI_ADMISSION=admitted DEV_VALIDATE_CLASS=standard \
      DEV_VALIDATE_DOCS_ONLY="${3:-false}" DEV_VALIDATE_MERGE_GROUP_CONTEXT="$context" \
      "${2:-$GUARD}" --selection --range "$base" 2>&1) || RC=$?
    run=$(LC_ALL=C sort "$trace")
  }
  expected_local=$'cargo tree -p kendex-core -e normal\nnpm pi-hooks run test:ci\nnpm uncovered run test:ci\nscoped shell'
  for platform in Linux Darwin; do
    expected=$expected_local
    if [ "$platform" = Darwin ]; then
      expected=$(LC_ALL=C sort <<EOF
$expected_local
cargo clippy --manifest-path crates/core/Cargo.toml --all-targets --quiet
cargo clippy --manifest-path crates/core/Cargo.toml --quiet -- -D clippy::too_many_lines
cargo clippy --all-targets --locked --manifest-path skills/orch/runtime/Cargo.toml -- -D warnings
EOF
      )
    fi
    final_fixture_run "$platform"
    if [ "$RC" -eq 0 ] && [ "$run" = "$expected" ]; then
      ok "final publication on $platform keeps uncovered rows and uses hosted formatting and same-platform Clippy"
    else
      bad "final publication on $platform keeps uncovered rows and uses hosted formatting and same-platform Clippy" "rc=$RC trace=$run out=$OUT"
    fi
  done

  # The hosted docs selector keeps explicit file readers. The local rule
  # also selects directory readers, which keeps core owed for docs/one.md.
  while IFS='|' read -r read_kind marker native docs linux_manifest darwin_manifest; do
    git -C "$R" reset -q --hard "$base"
    printf '# changed\n' >>"$R/$marker"
    git -C "$R" commit -qam "$read_kind candidate"
    : >"$hosted_rows"
    (cd "$R" && CHANGE_CLASS=standard DOCS_ONLY="$docs" CHANGE_BASE="$base" CHANGED_PATHS="$marker" \
      EVENT=merge_group GITHUB_OUTPUT="$hosted_rows" "$REPO/tools/ci-job-set") >"$TMP/hosted-cargo.log" 2>&1
    hosted_matrix=$(sed -n 's/^cargo_linux_matrix=//p' "$hosted_rows")
    for platform in Linux Darwin; do
      case "$platform" in Linux) manifest=$linux_manifest ;; Darwin) manifest=$darwin_manifest ;; esac
      [ "$manifest" != skip ] || continue
      expected_test=${manifest:+cargo test --manifest-path $manifest --quiet}
      final_fixture_run "$platform" "$GUARD" "$docs"
      local_tests=$(sed -n '/^cargo test /p' <<<"$run")
      if [ "$RC" -eq 0 ] && [ "$local_tests" = "$expected_test" ] && grep -qx "cargo_macos=$native" "$hosted_rows" &&
        jq -e '.include == [{crate: "kendex-app", targets: ["--test", "integration"]}]' <<<"$hosted_matrix" >/dev/null; then
        ok "final publication applies $read_kind Rust coverage on $platform"
      else
        bad "final publication applies $read_kind Rust coverage on $platform" "rc=$RC matrix=$hosted_matrix trace=$run out=$OUT"
      fi
    done
    case "$read_kind" in
      'runtime read')
        control='must-fail: removing manifest coverage brings back the hosted crate'
        mutation='/^      if (index(ENVIRON\["COVERED_TEST_MANIFESTS"\], /d'
        mutant_tests='cargo test --manifest-path crates/fixture-ui/Cargo.toml --quiet' ;;
      'uncovered crate')
        control='must-fail: blanket manifest coverage drops the uncovered crate'
        mutation='s/^      if (index(ENVIRON\["COVERED_TEST_MANIFESTS"\], .*$/      if (ENVIRON["COVERED_TEST_MANIFESTS"] != "\\n") next/'
        mutant_tests='' ;;
      *) continue ;;
    esac
    if mutant_guard "$mutation"; then
      final_fixture_run Linux "$MUTANT_TOOLS/guard" "$docs"
      local_tests=$(sed -n '/^cargo test /p' <<<"$run")
      if [ "$RC" -eq 0 ] && [ "$local_tests" = "$mutant_tests" ]; then
        ok "$control"
      else
        bad "$control" "rc=$RC trace=$run out=$OUT"
      fi
    else
      bad "$control" 'the mutation changed nothing'
    fi
  done <<'ROWS'
runtime read|skills/commit-guards/scripts/lib/skill-roots.sh|false|false||crates/fixture-ui/Cargo.toml
compiled include|skills/commit-guards/scripts/lib/compile-input.txt|true|false||
uncovered crate|skills/commit-guards/docs/one.md|false|true|crates/core/Cargo.toml|skip
ROWS

  git -C "$R" reset -q --hard "$base"
  cat >>"$R/crates/core/src/lib.rs" <<'RUST'
#[test]
fn checkout_skills() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
    assert!(dir.is_dir());
}
RUST
  git -C "$R" commit -qam 'focused core reader fixture'
  coverage=$(cd "$R" && PATH="$fixture_bin:$PATH" REAL_CARGO="$real_cargo" REAL_UNAME="$real_uname" \
    FIXTURE_HOST_OS=Linux TRACE="$trace" CHANGE_CLASS=trivial DOCS_ONLY=true SKILL_MARKDOWN_RENDER_PROOF=true \
    CHANGE_BASE="$base" CHANGED_PATHS=skills/commit-guards/SKILL.md EVENT=merge_group "$REPO/tools/ci-job-set" --guard-coverage)
  if jq -e '.test_roster and (.workspace_tests | not) and .workspace_test_manifests == []' <<<"$coverage" >/dev/null; then
    ok 'a focused core row gives no whole-crate coverage'
  else
    bad 'a focused core row gives no whole-crate coverage' "$coverage"
  fi

  git -C "$R" reset -q --hard "$base"
  printf '\n' >>"$R/tools/tests/orch-shard-partition.test.sh"
  git -C "$R" commit -qam 'shell partition candidate'
  final_fixture_run
  if [ "$RC" -eq 0 ] && [ "$run" = 'partition --cargo-only' ]; then
    ok 'final publication runs only the uncovered half of the partition suite'
  else
    bad 'final publication runs only the uncovered half of the partition suite' "rc=$RC trace=$run out=$OUT"
  fi

  # A workflow condition that cannot be projected must stop before local
  # execution. This mutation lives in the fixture checkout.
  workflow="$R/.github/workflows/skill-tests.yml"
  awk '/name: pi-questions suite/ { seen++; print; getline; sub(/matrix.shard/, "matrix.dynamic") }
    { print }
    END { if (seen != 1) exit 1 }' "$workflow" >"$TMP/final-workflow.yml"
  mv "$TMP/final-workflow.yml" "$workflow"
  git -C "$R" commit -qam 'unread Pi coverage condition'
  final_fixture_run
  if [ "$RC" -ne 0 ] && [ -z "$run" ] && grep -qx 'guard: merge-group-coverage=selection-refused' <<<"$OUT"; then
    ok 'final publication refuses an unread hosted row before local work'
  else
    bad 'final publication refuses an unread hosted row before local work' "rc=$RC trace=$run out=$OUT"
  fi
  reset_world
}

if [ "${1-}" = --final-publication ]; then
  final_publication_coverage
  printf '\npass: %s   fail: %s\n' "$PASS" "$FAIL"
  [ "$FAIL" -eq 0 ]
  exit
fi

mkdir -p "$R/skills/orch/scripts" "$R/skills/orch/tests/lib" "$R/tools/tests"
printf '#!/usr/bin/env bash\nlaunch_status=0\n' > "$R/skills/orch/scripts/launcher"
printf 'source "$PWD/skills/orch/scripts/launcher"\n' > "$R/skills/orch/scripts/dispatcher"
printf 'source "$PWD/skills/orch/scripts/launcher"\n' > "$R/skills/orch/tests/lib/launch.sh"
for row in 'direct|scripts/launcher' 'helper|tests/lib/launch.sh' 'indirect|scripts/dispatcher'; do
  IFS='|' read -r name input <<<"$row"
  printf 'source "$PWD/skills/orch/%s"\nprintf "%s\\n" >> "$SUITE_LOG"\nexit "$launch_status"\n' "$input" "$name" > "$R/skills/orch/tests/$name.sh"
done
printf 'printf "named\\n" >> "$SUITE_LOG"\n' > "$R/skills/orch/tests/launcher.test.sh"
git -C "$R" config gc.auto 0
git -C "$R" config maintenance.auto false
# run-all.sh reds a suite that exits 0 with no row; a nonzero exit still reds.
for f in "$R"/skills/orch/tests/*.sh; do
  { printf 'echo "pass: 1   fail: 0"\n'; cat "$f"; } > "$f.rowed" && mv "$f.rowed" "$f"
done
git -C "$R" add -A
entry_points_executable
git -C "$R" commit -qm launch
BASE="$(git -C "$R" rev-parse HEAD)"
SUITE_LOG="$TMP/suites"

ci_runs_checks_and_suites() { # GUARD
  printf '# changed\n' >> "$R/skills/orch/scripts/launcher"
  printf 'fn ci_defect() {\n let tmp = tempfile::tempdir().unwrap();\n drop(tmp);\n}\n' >> "$R/crates/core/tests/existing_temp.rs"
  : > "$SUITE_LOG"
  RC=0
  OUT="$(cd "$R" && DEV_VALIDATE_SCOPED=true DEV_VALIDATE_MODE=ci SUITE_LOG="$SUITE_LOG" "$1" --selection --range "$BASE" 2>&1)" || RC=$?
  git -C "$R" checkout -q -- skills/orch/scripts/launcher crates/core/tests/existing_temp.rs
  [ "$RC" -eq 1 ] && [ "$(sort "$SUITE_LOG" | tr '\n' ' ')" = 'direct helper named ' ] \
    && grep -qx 'guard: unrooted-fixture=1' <<<"$OUT" \
    && grep -qx 'validate: lanes=scoped-suites selection=subset' <<<"$OUT"
}
ci_runs_checks_and_suites "$GUARD" \
  && ok 'ci scoped validation runs the selected suites and preserves scan failures' \
  || bad 'ci scoped validation runs the selected suites and preserves scan failures' "rc=$RC out=$OUT"

launch_selection() { # SCOPED STATUS GUARD
  printf '#!/usr/bin/env bash\nlaunch_status=%s\n# changed\n' "$2" > "$R/skills/orch/scripts/launcher"
  : > "$SUITE_LOG"
  RC=0
  OUT="$(cd "$R" && DEV_VALIDATE_SCOPED="$1" SUITE_LOG="$SUITE_LOG" "$3" --selection --range "$BASE" 2>&1)" || RC=$?
  SELECTED="$(sort "$SUITE_LOG" | tr '\n' ' ')"
}
for status in 0 1; do
  launch_selection true "$status" "$GUARD"
  [ "$RC" -eq "$status" ] && [ "$SELECTED" = 'direct helper named ' ] \
    && ok "launcher scoped fixture returns status $status with direct, named and helper coverage" \
    || bad "launcher scoped fixture returns status $status with direct, named and helper coverage" "rc=$RC selected=$SELECTED out=$OUT"
done

# Restore main's reach without removing any file text or input references.
# The same launch diff then executes every suite in this fixture's orch tree.
if mutant_guard '/^  if \[ "\$scoped_only" -eq 1 \] \&\& \[ "\${3:-reader}" != changed \]; then$/,/^  fi$/d'; then
  launch_selection true 0 "$MUTANT_TOOLS/guard"
  [ "$RC" -eq 0 ] && [ "$SELECTED" = 'direct helper indirect named ' ] \
    && ok 'control: main reach selects the full launch fixture and breaks the direct-only assertion' \
    || bad 'control: main reach selects the full launch fixture and breaks the direct-only assertion' "rc=$RC selected=$SELECTED out=$OUT"
else
  bad 'control changes the scoped reach'
fi

# Normal range selection still includes the production caller. This is the
# mapper CI already owns, not the local scoped branch above.
printf '#!/usr/bin/env bash\nlaunch_status=0\n# changed\n' > "$R/skills/orch/scripts/launcher"
: > "$SUITE_LOG"
RC=0
OUT="$(cd "$R" && SUITE_LOG="$SUITE_LOG" "$GUARD" --range "$BASE" 2>&1)" || RC=$?
[ "$RC" -eq 0 ] && [ "$(sort "$SUITE_LOG" | tr '\n' ' ')" = 'direct helper indirect named ' ] \
  && ok 'normal range retains full production caller coverage' \
  || bad 'normal range retains full production caller coverage' "rc=$RC out=$OUT"

# A skill doc and its render, each read by a suite outside the skill: tools/
# reads the source, the orch consumer tree reads the render. tools/ also reads
# skills/AGENTS.md, Markdown in no skill package. The real tools/ci-job-set
# answers which trees the merge group runs: tools/ and orch in their shards,
# so a scoped run seeds neither reader of a skill doc.
mkdir -p "$R/skills/demo/references" "$R/.agents/skills/demo/references"
printf '# Guide\n' > "$R/skills/demo/references/guide.md"
cp "$R/skills/demo/references/guide.md" "$R/.agents/skills/demo/references/guide.md"
printf '# Skills\n' > "$R/skills/AGENTS.md"
printf 'cat "$PWD/skills/demo/references/guide.md" >/dev/null\nprintf "doc-source\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' > "$R/tools/tests/doc-source.sh"
printf 'cat "$PWD/skills/AGENTS.md" >/dev/null\nprintf "doc-outside\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' > "$R/tools/tests/doc-outside.sh"
printf 'cat "$PWD/.agents/skills/demo/references/guide.md" >/dev/null\nprintf "doc-render\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' > "$R/skills/orch/tests/doc-render.sh"
git -C "$R" add -A
entry_points_executable
git -C "$R" commit -qm docs
BASE="$(git -C "$R" rev-parse HEAD)"
doc_change() { # [script|outside]: edit the doc pair, and launcher or skills/AGENTS.md too
  printf '# Guide\nchanged\n' > "$R/skills/demo/references/guide.md"
  cp "$R/skills/demo/references/guide.md" "$R/.agents/skills/demo/references/guide.md"
  case "${1:-}" in
    script) printf '#!/usr/bin/env bash\nlaunch_status=0\n# beside docs\n' > "$R/skills/orch/scripts/launcher" ;;
    outside) printf '# Skills\nchanged\n' > "$R/skills/AGENTS.md" ;;
  esac
  : > "$SUITE_LOG"
}
doc_selection() { # GUARD: the scoped selection's selected-suite lines in PLAN
  RC=0
  OUT="$(cd "$R" && DEV_VALIDATE_SCOPED=true SUITE_LOG="$SUITE_LOG" "$1" --selection --range "$BASE" 2>&1)" || RC=$?
  PLAN="$(sed -n 's/^guard-note: selected-suite=//p' <<<"$OUT" | sort | tr '\n' ' ')"
  SELECTED="$(sort "$SUITE_LOG" | tr '\n' ' ')"
}
doc_change
doc_selection "$GUARD"
[ "$RC" -eq 0 ] && [ "$PLAN" = '' ] && [ "$SELECTED" = '' ] \
  && ok 'scoped: a skill doc and its render select no reader the merge group runs' \
  || bad 'scoped: a skill doc and its render select no reader the merge group runs' "rc=$RC plan=$PLAN selected=$SELECTED out=$OUT"
doc_change outside
doc_selection "$GUARD"
[ "$RC" -eq 0 ] && [ "$PLAN" = 'tools/tests/doc-outside.sh ' ] \
  && ok 'scoped: Markdown outside a skill package still selects its reader' \
  || bad 'scoped: Markdown outside a skill package still selects its reader' "rc=$RC plan=$PLAN out=$OUT"
git -C "$R" checkout -q -- skills/AGENTS.md
# An unread --suite-shards answer seeds each tree as on main, with its note.
cp "$GUARD" "$MUTANT_TOOLS/guard"
printf '#!/usr/bin/env bash\nexit 3\n' > "$MUTANT_TOOLS/ci-job-set"
chmod +x "$MUTANT_TOOLS/ci-job-set"
doc_change
doc_selection "$MUTANT_TOOLS/guard"
[ "$RC" -eq 0 ] && [ "$PLAN" = 'skills/orch/tests/doc-render.sh tools/tests/doc-source.sh ' ] \
  && grep -qx 'guard-note: merge-group-shards=unread tree=tools' <<<"$OUT" \
  && ok 'scoped: an unread shard answer seeds the skill doc readers' \
  || bad 'scoped: an unread shard answer seeds the skill doc readers' "rc=$RC plan=$PLAN out=$OUT"
cp "$REPO/tools/ci-job-set" "$MUTANT_TOOLS/ci-job-set"
doc_change script
doc_selection "$GUARD"
[ "$RC" -eq 0 ] && [ "$SELECTED" = 'direct helper named ' ] \
  && ok 'scoped: a script beside the docs still selects its own suites' \
  || bad 'scoped: a script beside the docs still selects its own suites' "rc=$RC selected=$SELECTED out=$OUT"
git -C "$R" checkout -q -- skills/orch/scripts/launcher
doc_change
RC=0
OUT="$(cd "$R" && SUITE_LOG="$SUITE_LOG" "$GUARD" --range "$BASE" 2>&1)" || RC=$?
[ "$RC" -eq 0 ] && [ "$(sort "$SUITE_LOG" | tr '\n' ' ')" = 'doc-render doc-source ' ] \
  && ok 'normal range runs both doc readers' \
  || bad 'normal range runs both doc readers' "rc=$RC out=$OUT"
git -C "$R" checkout -q -- skills/demo .agents/skills/demo

# .kendex-generated.json, read as data by a tools/ suite and an orch suite. A
# scoped run reads the rows the range changed: skill Markdown rows alone
# select no suite the merge group runs, and any other changed row, or a side
# that is no list of paths, maps the file as today.
jq -n '[".agents/skills/demo/SKILL.md", ".agents/skills/demo/kendex.settings.toml.example",
  ".agents/skills/demo/references/guide.md", ".agents/skills/demo/scripts/tool", ".claude/skills/demo"]' \
  > "$R/.kendex-generated.json"
printf 'cat "$PWD/.kendex-generated.json" >/dev/null\nprintf "inventory-reader\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' > "$R/tools/tests/inventory-reader.sh"
printf 'cat "$PWD/.kendex-generated.json" >/dev/null\nprintf "inventory-orch\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' > "$R/skills/orch/tests/inventory-orch.sh"
git -C "$R" add -A
entry_points_executable
git -C "$R" commit -qm inventory
BASE="$(git -C "$R" rev-parse HEAD)"
ORCH_READER='skills/orch/tests/inventory-orch.sh '
READERS="${ORCH_READER}tools/tests/inventory-reader.sh "
inventory_change() { # JQ-FILTER: rewrite the inventory through the filter
  git -C "$R" show "$BASE:.kendex-generated.json" | jq "$1" > "$R/.kendex-generated.json"
  : > "$SUITE_LOG"
}
for row in \
  'markdown rows added;. + [".agents/skills/demo/references/new.md"] | sort;' \
  'a markdown row removed;map(select(. != ".agents/skills/demo/references/guide.md"));' \
  'a script row added;. + [".agents/skills/demo/scripts/extra"] | sort;reader' \
  'a settings row removed;map(select(. != ".agents/skills/demo/kendex.settings.toml.example"));reader' \
  'an agent render row added;. + [".claude/agents/demo.md"] | sort;reader' \
  'a markdown and a non-Markdown render row added;. + [".agents/skills/demo/references/new.md", ".claude/skills/other"] | sort;reader' \
  'a side that is no list of paths;{rows: .};reader'; do
  IFS=';' read -r name filter expected <<<"$row"
  if [ -n "$expected" ]; then expected=$READERS; else expected=''; fi
  inventory_change "$filter"
  doc_selection "$GUARD"
  [ "$RC" -eq 0 ] && [ "$PLAN" = "$expected" ] \
    && ok "scoped inventory: $name" \
    || bad "scoped inventory: $name" "rc=$RC plan=$PLAN expected=$expected out=$OUT"
done
for filter in '. + [".agents/skills/demo/references/new.md"] | sort' '. + [".agents/skills/demo/scripts/extra"] | sort'; do
  inventory_change "$filter"
  RC=0
  OUT="$(cd "$R" && SUITE_LOG="$SUITE_LOG" "$GUARD" --range "$BASE" 2>&1)" || RC=$?
  [ "$RC" -eq 0 ] && [ "$(sort "$SUITE_LOG" | tr '\n' ' ')" = 'inventory-orch inventory-reader ' ] \
    && ok "normal range runs the inventory readers: $filter" \
    || bad "normal range runs the inventory readers: $filter" "rc=$RC out=$OUT"
done
git -C "$R" checkout -q -- .kendex-generated.json

# Python test programs directly under a skill's tests/, as skills/jarvis
# keeps them: each suite wrapper runs one by path. mod_test.py names the
# module and the script pytool by path; importer_test.py and from_test.py
# import mod_test by module name; other_test.py names another module of the
# same scripts/lib/ folder.
mkdir -p "$R/skills/pyreach/scripts/lib" "$R/skills/pyreach/tests"
printf '#!/usr/bin/env bash\nexec python3 "${0%%/*}/lib/mod.py"\n' > "$R/skills/pyreach/scripts/pyreach"
printf 'VALUE = 1\n' > "$R/skills/pyreach/scripts/lib/mod.py"
printf '#!/usr/bin/env bash\n:\n' > "$R/skills/pyreach/scripts/pytool"
printf 'VALUE = 2\n' > "$R/skills/pyreach/scripts/lib/other.py"
printf 'SOURCE = "skills/pyreach/scripts/lib/mod.py"\nTOOL = "skills/pyreach/scripts/pytool"\n' > "$R/skills/pyreach/tests/mod_test.py"
printf 'SOURCE = "skills/pyreach/scripts/lib/other.py"\n' > "$R/skills/pyreach/tests/other_test.py"
printf 'import mod_test\n' > "$R/skills/pyreach/tests/importer_test.py"
printf 'from mod_test import SOURCE\n' > "$R/skills/pyreach/tests/from_test.py"
for name in mod other importer from; do
  printf 'python3 -B "$PWD/skills/pyreach/tests/%s_test.py"\nprintf "%s\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' "$name" "$name" \
    > "$R/skills/pyreach/tests/$name-wrapper.sh"
done
git -C "$R" add -A
entry_points_executable
git -C "$R" commit -qm python-tests
BASE="$(git -C "$R" rev-parse HEAD)"
PY_SELECTED='skills/pyreach/tests/from-wrapper.sh skills/pyreach/tests/importer-wrapper.sh skills/pyreach/tests/mod-wrapper.sh '
python_change() { # PATH: append to PATH, then take the scoped selection
  printf '# changed\n' >> "$R/$1"
  : > "$SUITE_LOG"
  doc_selection "$GUARD"
  git -C "$R" checkout -q -- "$1"
}
for path in skills/pyreach/scripts/lib/mod.py skills/pyreach/scripts/pytool skills/pyreach/tests/mod_test.py; do
  python_change "$path"
  [ "$RC" -eq 0 ] && [ "$PLAN" = "$PY_SELECTED" ] && [ "$SELECTED" = 'from importer mod ' ] \
    && ok "scoped: $path selects the wrappers of the Python tests naming or importing it" \
    || bad "scoped: $path selects the wrappers of the Python tests naming or importing it" "rc=$RC plan=$PLAN selected=$SELECTED out=$OUT"
done
# Normal range follows the same Python imports to the three reading
# wrappers. The unrelated wrapper stays outside that reach.
python_range() { # PATH: append to PATH, then run the normal range
  printf '# changed\n' >> "$R/$1"
  : > "$SUITE_LOG"
  RC=0
  OUT="$(cd "$R" && SUITE_LOG="$SUITE_LOG" "$GUARD" --range "$BASE" 2>&1)" || RC=$?
  SELECTED="$(sort "$SUITE_LOG" | tr '\n' ' ')"
  git -C "$R" checkout -q -- "$1"
}
for path in skills/pyreach/tests/mod_test.py skills/pyreach/scripts/pytool; do
  python_range "$path"
  [ "$RC" -eq 0 ] && [ "$SELECTED" = 'from importer mod ' ] \
    && ok "normal range: $path runs the wrappers that name it or import its reader" \
    || bad "normal range: $path runs the wrappers that name it or import its reader" "rc=$RC selected=$SELECTED out=$OUT"
done

# kendex.settings.toml in a scoped run: each changed [env] key seeds the
# suites naming it. skills/settings declares FIXTURE_READ_KEY and holds its
# reader and a suite writing a settings file of its own; skills/area
# declares FIXTURE_AREA_KEY, commented out, and no test of it names the key;
# no example declares FIXTURE_LOOSE_KEY. skills/second-opinion declares its
# reviewer key family alone, and no test of it names a key. skills/keyed has
# an example render and a test module naming FIXTURE_OLD_KEY, which both
# copies declare, and FIXTURE_NEW_KEY, which neither declares yet. tools/
# holds a copier noting the file alone and one noting it first in a comma list. Every
# key a row edits is appended here, never one of the copied live file.
printf '\nFIXTURE_READ_KEY = "a"\nFIXTURE_AREA_KEY = "b"\nFIXTURE_LOOSE_KEY = "c"\nSECOND_OPINION_FIXTURE_CMD = "d"\n' >> "$R/kendex.settings.toml"
mkdir -p "$R/skills/settings/tests" "$R/skills/area/tests" "$R/skills/second-opinion/tests"
printf '[env]\n# keys: SECOND_OPINION_<NAME>_CMD SECOND_OPINION_<NAME>_MODEL\n' > "$R/skills/second-opinion/kendex.settings.toml.example"
printf '[env]\nFIXTURE_READ_KEY = "a"\n' > "$R/skills/settings/kendex.settings.toml.example"
printf '[env]\n# FIXTURE_AREA_KEY = "b"\n' > "$R/skills/area/kendex.settings.toml.example"
printf 'grep -q FIXTURE_READ_KEY "$PWD/kendex.settings.toml"\nprintf "reader\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' > "$R/skills/settings/tests/reader.sh"
printf 'own=$(mktemp -d)\nprintf "[env]\\nOWN = \\"1\\"\\n" > "$own/kendex.settings.toml"\nrm -rf "$own"\nprintf "writer\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' > "$R/skills/settings/tests/writer.sh"
printf '# Inputs: skills/settings/kendex.settings.toml.example\nprintf "example-noted\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' > "$R/skills/settings/tests/example-noted.sh"
for name in one two; do
  printf 'printf "%s\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' "$name" > "$R/skills/area/tests/$name.sh"
  printf 'printf "review-%s\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' "$name" > "$R/skills/second-opinion/tests/$name.sh"
done
mkdir -p "$R/skills/keyed/tests/lib" "$R/.agents/skills/keyed"
printf '[env]\nFIXTURE_OLD_KEY = "a"\n' > "$R/skills/keyed/kendex.settings.toml.example"
cp "$R/skills/keyed/kendex.settings.toml.example" "$R/.agents/skills/keyed/kendex.settings.toml.example"
printf 'KEYS = ("FIXTURE_OLD_KEY", "FIXTURE_NEW_KEY")\n' > "$R/skills/keyed/tests/lib/world.py"
printf 'python3 -B "$PWD/skills/keyed/tests/lib/world.py"\nprintf "keyed-reader\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' > "$R/skills/keyed/tests/reader.sh"
printf 'printf "keyed-other\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' > "$R/skills/keyed/tests/other.sh"
printf '# Inputs: kendex.settings.toml\ncat "$PWD/kendex.settings.toml" >/dev/null\nprintf "copy\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' > "$R/tools/tests/settings-copy.sh"
printf '# Inputs: kendex.settings.toml, skills/demo/scripts/demo.sh\nprintf "listed\\n" >> "$SUITE_LOG"\necho "pass: 1   fail: 0"\n' > "$R/tools/tests/settings-listed.sh"
git -C "$R" add -A
entry_points_executable
git -C "$R" commit -qm settings
BASE="$(git -C "$R" rev-parse HEAD)"
settings_change() { # CHANGE: one edit of the settings world, then a clean SUITE_LOG
  case "$1" in
    read-key) sed -i.bak 's/^FIXTURE_READ_KEY = "a"$/FIXTURE_READ_KEY = "z"/' "$R/kendex.settings.toml" ;;
    area-key) sed -i.bak 's/^FIXTURE_AREA_KEY = "b"$/FIXTURE_AREA_KEY = "z"/' "$R/kendex.settings.toml" ;;
    loose-key) sed -i.bak 's/^FIXTURE_LOOSE_KEY = "c"$/FIXTURE_LOOSE_KEY = "z"/' "$R/kendex.settings.toml" ;;
    family-key) sed -i.bak 's/^SECOND_OPINION_FIXTURE_CMD = "d"$/SECOND_OPINION_FIXTURE_CMD = "z"/' "$R/kendex.settings.toml" ;;
    foreign-table) printf '[other]\nFIXTURE_READ_KEY = "z"\n' >> "$R/kendex.settings.toml" ;;
    comment) printf '# changed\n\n' >> "$R/kendex.settings.toml" ;;
    noted-example) printf '# changed\n' >> "$R/skills/settings/kendex.settings.toml.example" ;;
    named-example-key | unnamed-example-key)
      key=FIXTURE_NEW_KEY
      [ "$1" = named-example-key ] || key=FIXTURE_UNNAMED_KEY
      for example in skills/keyed .agents/skills/keyed; do
        printf '%s = "b"\n' "$key" >> "$R/$example/kendex.settings.toml.example"
      done
      ;;
    changed-example-value)
      for example in skills/keyed .agents/skills/keyed; do
        printf '[env]\nFIXTURE_OLD_KEY = "z"\n' > "$R/$example/kendex.settings.toml.example"
      done
      ;;
  esac
  rm -f "$R/kendex.settings.toml.bak"
  [ -n "$(git -C "$R" status --porcelain)" ] || { bad "settings fixture change $1 changed nothing"; }
  : > "$SUITE_LOG"
}
KEY_READERS='skills/settings/tests/reader.sh tools/tests/settings-copy.sh tools/tests/settings-listed.sh '
PATH_READERS='skills/settings/tests/reader.sh skills/settings/tests/writer.sh tools/tests/settings-copy.sh tools/tests/settings-listed.sh '
NOTED='tools/tests/settings-copy.sh tools/tests/settings-listed.sh '
for row in \
  "a changed key selects its reader and the noted copiers, not a suite writing its own file|read-key|$KEY_READERS" \
  "a declared key no test of its tree names selects that tree's whole set|area-key|skills/area/tests/one.sh skills/area/tests/two.sh $NOTED" \
  "a key of a declared family selects that tree's whole set, not the file's path readers|family-key|skills/second-opinion/tests/one.sh skills/second-opinion/tests/two.sh $NOTED" \
  "a changed key no example declares maps the file by path|loose-key|$PATH_READERS" \
  "a foreign table maps the file by path|foreign-table|$PATH_READERS" \
  "comments and blank lines select only the noted copiers|comment|$NOTED" \
  "a prose-comment example change selects the suite noting it|noted-example|skills/settings/tests/example-noted.sh " \
  "an example and its render adding a key a test module names select its reader|named-example-key|skills/keyed/tests/reader.sh " \
  "an example and its render adding a key no test names select the tree's whole set|unnamed-example-key|skills/keyed/tests/other.sh skills/keyed/tests/reader.sh " \
  "an example and its render changing a named key's value select its reader|changed-example-value|skills/keyed/tests/reader.sh "; do
  IFS='|' read -r name change expected <<<"$row"
  settings_change "$change"
  doc_selection "$GUARD"
  [ "$RC" -eq 0 ] && [ "$PLAN" = "$expected" ] \
    && ok "scoped settings: $name" \
    || bad "scoped settings: $name" "rc=$RC plan=$PLAN expected=$expected out=$OUT"
  git -C "$R" checkout -q -- .
done
# Unscoped, the same key change maps the file by path as before.
settings_change read-key
RC=0
OUT="$(cd "$R" && SUITE_LOG="$SUITE_LOG" "$GUARD" --range "$BASE" 2>&1)" || RC=$?
[ "$RC" -eq 0 ] && [ "$(sort "$SUITE_LOG" | tr '\n' ' ')" = 'copy listed reader writer ' ] \
  && ok 'normal range maps a settings key change by path' \
  || bad 'normal range maps a settings key change by path' "rc=$RC out=$OUT"
git -C "$R" checkout -q -- .
# A key with no named test reader can select more locally than by path.
settings_change area-key
REACH="$(cd "$R" && printf 'kendex.settings.toml\n' | "$GUARD" --suite-reach 2>"$TMP/settings-reach.err")"
doc_selection "$GUARD"
[ "$RC" -eq 0 ] && [[ $PLAN == *'skills/area/tests/one.sh '*'skills/area/tests/two.sh '* ]] \
  && ! grep -q '^skills/area/tests/' <<<"$REACH" \
  && ok 'settings gap: the scoped declared-key fallback exceeds the unscoped path reach' \
  || bad 'settings gap: the scoped declared-key fallback exceeds the unscoped path reach' "rc=$RC plan=$PLAN reach=$REACH out=$OUT"
git -C "$R" checkout -q -- .
# Control: reading the settings file by path again selects the writer.
if mutant_guard '/^  if \[ -n "\${2-}" \]; then$/,/^  fi$/d'; then
  settings_change read-key
  doc_selection "$MUTANT_TOOLS/guard"
  [ "$RC" -eq 0 ] && [ "$PLAN" = "$PATH_READERS" ] \
    && ok 'control: the path seed selects the writer and breaks the key row' \
    || bad 'control: the path seed selects the writer and breaks the key row' "rc=$RC plan=$PLAN out=$OUT"
  git -C "$R" checkout -q -- .
else
  bad 'control changes the settings seed'
fi
# Control: without the settings-example role, its render is a path of no role.
if mutant_guard '/^    skills\/\*:kendex\.settings\.toml\.example)$/,/^      ;;$/d'; then
  settings_change named-example-key
  doc_selection "$MUTANT_TOOLS/guard"
  [ "$RC" -eq 0 ] && [ "$PLAN" = 'skills/keyed/tests/other.sh skills/keyed/tests/reader.sh ' ] \
    && grep -qx 'guard-note: suites=all reason=unidentified path=.agents/skills/keyed/kendex.settings.toml.example' <<<"$OUT" \
    && ok 'control: the render read by path selects the whole set and breaks the example key row' \
    || bad 'control: the render read by path selects the whole set and breaks the example key row' "rc=$RC plan=$PLAN out=$OUT"
  git -C "$R" checkout -q -- .
else
  bad 'control changes the example key queries'
fi
# Control: comparing only which keys the example declares misses a value change.
if mutant_guard 's/settings_declared --lines/settings_declared -/'; then
  settings_change changed-example-value
  doc_selection "$MUTANT_TOOLS/guard"
  [ "$RC" -eq 0 ] && [ -z "$PLAN" ] \
    && ok 'control: comparing declared keys alone selects no suite and breaks the value row' \
    || bad 'control: comparing declared keys alone selects no suite and breaks the value row' "rc=$RC plan=$PLAN out=$OUT"
  git -C "$R" checkout -q -- .
else
  bad 'control changes the example line comparison'
fi

# A real cancellation must also name suites in batteries not yet entered.
# Each phase holds on its FIFO; the parent sends TERM only once its
# non-blocking writer open proves a holder is there, then releases the hold.
printf 'source "$PWD/skills/orch/scripts/launcher"\nread -r line < "$FIFO"\n' > "$R/skills/orch/tests/direct.sh"
printf '# Inputs: skills/orch/scripts/launcher\nprintf "later\\n" >> "$SUITE_LOG"\n' > "$R/tools/tests/later.sh"
mkdir -p "$R/skills/github/scripts/lib" "$TMP/serial-bin"
cp "$REPO/skills/orch/tests/run-all.sh" "$R/skills/orch/tests/run-all.sh"
cp "$REPO/skills/orch/tests/lib/git-env.sh" "$R/skills/orch/tests/lib/git-env.sh"
cp "$REPO/skills/orch/tests/lib/suite-process.sh" "$R/skills/orch/tests/lib/suite-process.sh"
cp "$REPO/skills/github/scripts/lib/group-leader.sh" "$R/skills/github/scripts/lib/group-leader.sh"
printf '# Inputs: skills/orch/scripts/launcher\nif [ "$PHASE" = standalone ]; then read -r line < "$FIFO"; fi\nprintf "pass: 1 fail: 0\\n"\n' > "$R/hooks/tests/startup.sh"
printf '#!/bin/sh\necho 1\n' > "$TMP/serial-bin/nproc"
chmod +x "$TMP/serial-bin/nproc"
git -C "$R" add -A
entry_points_executable
git -C "$R" commit -qm cancellation
BASE="$(git -C "$R" rev-parse HEAD)"
printf '# changed\n' >> "$R/skills/orch/scripts/launcher"
CANCEL="$TMP/cancel"
mkdir -p "$CANCEL/tools" "$CANCEL/skills/orch/tests/lib" "$CANCEL/skills/github/scripts/lib"
cp -R "$MUTANT_TOOLS/." "$CANCEL/tools/"
cp "$GUARD" "$CANCEL/tools/guard"
ln -s "$REPO/.agents" "$CANCEL/.agents"
cp "$REPO/skills/orch/tests/run-all.sh" "$CANCEL/skills/orch/tests/"
cp "$REPO/skills/orch/tests/lib/"{git-env,suite-process}.sh "$CANCEL/skills/orch/tests/lib/"
cp "$REPO/skills/github/scripts/lib/group-leader.sh" "$CANCEL/skills/github/scripts/lib/"
if python3 - "$R" "$CANCEL/tools/guard" "$BASE" "$TMP" <<'PY'
import errno
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

repo, guard, base, scratch = sys.argv[1:]
runner = Path(guard).parent.parent / "skills/orch/tests/run-all.sh"
runner_text = runner.read_text()
# The phase holds below rewrite the runner. They are harness, not a change
# under test: a changed run-all.sh selects its tree's whole set.
subprocess.run(["git", "update-index", "--skip-worktree", "skills/orch/tests/run-all.sh"], cwd=repo, check=True)
grace = int(next(line.split("=", 1)[1] for line in runner_text.splitlines()
                 if line.startswith("STOP_GRACE=")))
packages = ["pi-extensions/startup", "pi-extensions/z-later"]
for name in packages:
  package = Path(repo) / name
  package.mkdir(parents=True, exist_ok=True)
  (package / "package.json").write_text('{"scripts":{"test":"fixture"}}\n')
subprocess.run(["git", "add", "pi-extensions"], cwd=repo, check=True)
npm = Path(scratch) / "serial-bin/npm"
npm.write_text('''#!/usr/bin/env bash
if [ "$1" = --version ]; then
  if [ "$PHASE" != npm-probe ]; then echo fixture; exit 0; fi
elif [ "$PHASE" = npm-later ]; then
  [ "${PWD##*/}" = z-later ] || exit 0
elif [ "$PHASE" != npm ]; then
  exit 0
fi
read -r line < "$FIFO"
''')
npm.chmod(0o755)
shell_suites = ["skills/orch/tests/direct.sh", "skills/orch/tests/helper.sh",
                "skills/orch/tests/launcher.test.sh", "tools/tests/later.sh"]
hooks = ["hooks/tests/startup.sh"]
complete_plan = [*hooks, *packages, *shell_suites]
# Each row stops a different execution state. The fallback consumes these
# machine-read suite paths, including later package batteries.
for phase, expected in (
    ("npm", [*hooks, packages[1], *shell_suites]),
    ("npm-probe", [*hooks, *packages, *shell_suites]),
    ("npm-later", [*hooks, *shell_suites]),
    ("loading", [*hooks, *shell_suites]),
    ("running", ["orch--helper", "orch--launcher.test", "tools--later"]),
):
  fifo = Path(scratch) / (phase + "-hold")
  os.mkfifo(fifo)
  text = runner_text
  if phase == "loading":
    # The runner owns the TERM trap this row reads, so its hold ignores TERM:
    # the signal stays pending in the runner until the parent releases the
    # hold, the worst order a hold entered around the signal can take. The
    # pool call holds, not the .test.mjs suite's direct run before it. The
    # hold names its pid before it opens the FIFO, so the parent ends it with
    # KILL once TERM is sent: the stop then rests on the runner's handling of
    # TERM alone, not on the hold seeing the FIFO's end of file.
    marker = 'source "$(dirname "${BASH_SOURCE[0]}")/lib/git-env.sh"'
    assert text.count(marker) == 1
    text = text.replace(marker, 'case "$*" in --battery*) sh -c \'trap "" TERM; echo $$ > "$FIFO.pid"; read -r line < "$FIFO"\' ;; esac\n' + marker)
  runner.write_text(text)
  env = dict(os.environ, DEV_VALIDATE_SCOPED="true", FIFO=str(fifo), PHASE=phase,
             PATH=str(Path(scratch) / "serial-bin") + os.pathsep + os.environ["PATH"])
  process = subprocess.Popen([guard, "--selection", "--range", base], cwd=repo, env=env,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                             start_new_session=True)
  writer = None
  try:
    deadline = time.monotonic() + 20
    while writer is None:
        try:
            writer = os.open(fifo, os.O_WRONLY | os.O_NONBLOCK)
        except OSError as error:
            if error.errno != errno.ENXIO:
                raise
            if process.poll() is not None:
                raise AssertionError("guard ended before the phase held its FIFO: " + process.communicate()[0])
            assert time.monotonic() < deadline, "phase hold deadline"
            time.sleep(0.01)
    os.killpg(process.pid, signal.SIGTERM)
    if phase == "loading":
        # The open writer keeps the hold blocked on the FIFO, so this pid is
        # still the hold's and no other process can have taken it.
        os.kill(int(Path(str(fifo) + ".pid").read_text()), signal.SIGKILL)
    os.close(writer)
    writer = None
    # The row asserts the cancelled output and exit code, not the stop time, so a loaded runner gets a margin.
    try:
        output, _ = process.communicate(timeout=grace + 20)
    except subprocess.TimeoutExpired as error:
        # Name what outlived the stop, so a recurrence shows which process held it.
        table = subprocess.run(["ps", "-A", "-o", "pid=,ppid=,pgid=,stat=,command="],
                               capture_output=True, text=True).stdout.splitlines()
        alive = [row for row in table if row.split()[2:3] == [str(process.pid)]]
        seen = error.output.decode() if isinstance(error.output, bytes) else error.output or ""
        raise AssertionError("stop outlived %ss in %s; alive:\n%s\noutput:\n%s"
                             % (error.timeout, phase, "\n".join(alive), seen)) from None
    assert process.returncode == 143, output
    selected = [line.removeprefix("guard-note: selected-suite=") for line in output.splitlines()
                if line.startswith("guard-note: selected-suite=")]
    assert selected == complete_plan, output
    unstarted = [line for line in output.splitlines() if line.startswith("unstarted suite=")]
    if phase not in ("running", "loading"):
        queued = [line.removeprefix("guard-note: unstarted-suite=") for line in output.splitlines()
                  if line.startswith("guard-note: unstarted-suite=")]
        assert queued == expected, output
        assert not unstarted, output
    else:
        assert unstarted == ["unstarted suite=" + name for name in expected], output
        assert not any(line.startswith("guard-note: unstarted-suite=") for line in output.splitlines()), output
    print("pass: guard cancellation " + phase)
  finally:
    if writer is not None:
        os.close(writer)
    if process.poll() is None:
        os.killpg(process.pid, signal.SIGKILL)
        process.wait()
PY
then ok 'guard cancellation reports queued suites during loading, npm and execution'
else bad 'guard cancellation reports queued suites during loading, npm and execution'
fi

reset_world
runtime_dir=skills/demo/runtime
mkdir -p "$R/$runtime_dir/src" "$R/.agents/$runtime_dir/src" "$TMP/ci-runtime-bin"
printf '[package]\nname = "demo-runtime"\nversion = "0.1.0"\n[workspace]\n' >"$R/$runtime_dir/Cargo.toml"
printf 'fn main() {}\n' >"$R/$runtime_dir/src/main.rs"
cp "$R/$runtime_dir/Cargo.toml" "$R/.agents/$runtime_dir/Cargo.toml"
cp "$R/$runtime_dir/src/main.rs" "$R/.agents/$runtime_dir/src/main.rs"
git -C "$R" add -- "$runtime_dir" ".agents/$runtime_dir"
git -C "$R" commit -qm 'standalone runtime fixture'
runtime_base="$(git -C "$R" rev-parse HEAD)"
printf '\n' >>"$R/$runtime_dir/src/main.rs"
printf '\n' >>"$R/.agents/$runtime_dir/src/main.rs"
cat >"$TMP/ci-runtime-bin/cargo" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[ "${1:-}" = clippy ] && [ "${2:-}" != --version ] || exit 0
while [ "$#" -gt 0 ] && [ "$1" != --manifest-path ]; do shift; done
manifest="$2"
target="${CARGO_TARGET_DIR:-${manifest%/*}/target}"
build="${CARGO_BUILD_BUILD_DIR:-$target}"
mkdir -p -- "$target" "$build"
printf 'compiled\n' >"$target/target-marker"
printf 'compiled\n' >"$build/build-marker"
SH
chmod +x "$TMP/ci-runtime-bin/cargo"
RC=0
OUT="$(cd "$R" && env -u CARGO_TARGET_DIR -u CARGO_BUILD_BUILD_DIR \
  PATH="$TMP/ci-runtime-bin:$PATH" DEV_VALIDATE_SCOPED=true DEV_VALIDATE_MODE=ci \
  "$GUARD" --selection --range "$runtime_base" 2>&1)" || RC=$?
[ "$RC" -eq 0 ] && [ -f "$R/target/skill-runtimes/$runtime_dir/target-marker" ] \
  && [ -f "$R/target/skill-runtimes/$runtime_dir/build-marker" ] \
  && [ ! -e "$R/$runtime_dir/target" ] \
  && ok 'scoped CI compiles a standalone runtime outside the scanned skill tree' \
  || bad 'scoped CI compiles a standalone runtime outside the scanned skill tree' "rc=$RC out=$OUT"

final_publication_coverage
printf '\npass: %s   fail: %s\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
