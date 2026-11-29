#!/usr/bin/env bash
# Tests for the orch-env effective-setting reader.
#
# orch-env VAR_NAME DEFAULT prints the effective value of a kendex [env]
# setting with the standard precedence (process env > kendex.settings.toml
# [env] > supplied default). With a numeric default, a non-numeric effective
# value falls back to the default so workflow cycle bounds always get a
# usable number. Workflows use it to read CI_FIX_MAX_CYCLES (default 6).
#
# It also applies the ORCH_USER_MODE composition: a composed autonomy key the
# ladder leaves unset takes the mode's value, `ask` under `engineer` (the mode
# of a ladder that names none) and its unattended value under `ceo`, never the
# caller's default. ../references/communication-modes.md § Composition
# is the table; this suite pins the script that applies it. The same script
# resolves the mode itself, so a ladder value that file does not define reads
# back as `engineer` here rather than as itself.
# Inputs: skills/dev/references/validation.md

set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/git-env.sh"

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$TEST_DIR/../../.." && pwd)"
TMP_ROOT="$(mktemp -d)"
trap 'rm -rf "$TMP_ROOT"' EXIT

ORCH_ENV="$REPO_ROOT/skills/orch/scripts/orch-env"
# shellcheck source=lib/assertions.sh
source "$TEST_DIR/lib/assertions.sh"

echo "=== orch-env effective-setting reader ==="

# Isolated project roots: orch-env resolves the project from the cwd's git
# toplevel, so each scenario gets its own repo with no kendex settings noise.
proj_bare="$TMP_ROOT/proj-bare"
git init -q "$proj_bare"

proj_settings="$TMP_ROOT/proj-settings"
git init -q "$proj_settings"
cat > "$proj_settings/kendex.settings.toml" <<'TOML'
[env]
CI_FIX_MAX_CYCLES = "4"
TOML

proj_bad="$TMP_ROOT/proj-bad"
git init -q "$proj_bad"
cat > "$proj_bad/kendex.settings.toml" <<'TOML'
[env]
CI_FIX_MAX_CYCLES = "many"
TOML

# Test 1: nothing set anywhere -> the supplied default.
got="$(cd "$proj_bare" && env -u CI_FIX_MAX_CYCLES "$ORCH_ENV" CI_FIX_MAX_CYCLES 6)"
assert_eq "$got" "6" "prints the supplied default when the setting is unset"

# Test 2: kendex.settings.toml [env] value wins over the default.
got="$(cd "$proj_settings" && env -u CI_FIX_MAX_CYCLES "$ORCH_ENV" CI_FIX_MAX_CYCLES 6)"
assert_eq "$got" "4" "settings-file value overrides the default"

# Test 3: process env wins over the settings file.
got="$(cd "$proj_settings" && CI_FIX_MAX_CYCLES=9 "$ORCH_ENV" CI_FIX_MAX_CYCLES 6)"
assert_eq "$got" "9" "process env overrides the settings-file value"

# Test 4: non-numeric settings value with a numeric default -> default.
got="$(cd "$proj_bad" && env -u CI_FIX_MAX_CYCLES "$ORCH_ENV" CI_FIX_MAX_CYCLES 6)"
assert_eq "$got" "6" "non-numeric settings value falls back to the numeric default"

# Test 5: non-numeric env override with a numeric default -> default.
got="$(cd "$proj_bare" && CI_FIX_MAX_CYCLES=abc "$ORCH_ENV" CI_FIX_MAX_CYCLES 6)"
assert_eq "$got" "6" "non-numeric env value falls back to the numeric default"

# Test 6: non-numeric defaults pass any value through unchanged.
got="$(cd "$proj_bad" && env -u CI_FIX_MAX_CYCLES "$ORCH_ENV" CI_FIX_MAX_CYCLES auto)"
assert_eq "$got" "many" "non-numeric default does not enforce numeric values"

# Test 7: usage errors exit 2.
set +e
(cd "$proj_bare" && "$ORCH_ENV" CI_FIX_MAX_CYCLES >/dev/null 2>"$TMP_ROOT/args.err")
missing_arg_code=$?
(cd "$proj_bare" && "$ORCH_ENV" 'bad-name!' 6 >/dev/null 2>"$TMP_ROOT/name.err")
bad_name_code=$?
set -e
assert_eq "$missing_arg_code" "2" "missing DEFAULT argument exits 2"
assert_eq "$bad_name_code" "2" "invalid variable name exits 2"
assert_eq "$(sed -n '1p' "$TMP_ROOT/args.err")" "orch-env: argument-count count=1" "missing operand identifies the count"
assert_eq "$(sed -n '1p' "$TMP_ROOT/name.err")" "orch-env: invalid-name name=bad-name!" "invalid variable identifies the name"

# --- ORCH_USER_MODE composition --------------------------------------------
#
# Each row runs with the composed key and the mode cleared from the process
# environment, so only the project's settings file and the script's own mapping
# can answer.

proj_mode="$TMP_ROOT/proj-mode"
git init -q "$proj_mode"
printf '[env]\n' > "$proj_mode/kendex.settings.toml"

proj_override="$TMP_ROOT/proj-override"
git init -q "$proj_override"
cat > "$proj_override/kendex.settings.toml" <<'TOML'
[env]
ORCH_USER_MODE = "ceo"
ORCH_MERGE_AUTONOMY = "ask"
COMMUNICATION_TECHNICAL = "on"
TOML

proj_engineer="$TMP_ROOT/proj-engineer"
git init -q "$proj_engineer"
cat > "$proj_engineer/kendex.settings.toml" <<'TOML'
[env]
ORCH_USER_MODE = "engineer"
TOML

# Test 8: a ladder that names no mode is in the mode that asks, whatever
# unattended value the caller passes as its default.
got="$(cd "$proj_mode" && env -u ORCH_USER_MODE -u ORCH_DECISION_MODE "$ORCH_ENV" ORCH_DECISION_MODE auto-recommended)"
assert_eq "$got" "ask" "a silent ladder asks for the decision mode"
got="$(cd "$proj_mode" && env -u ORCH_USER_MODE -u ORCH_MERGE_AUTONOMY "$ORCH_ENV" ORCH_MERGE_AUTONOMY auto)"
assert_eq "$got" "ask" "a silent ladder asks for merge consent"
got="$(cd "$proj_mode" && env -u ORCH_USER_MODE -u PM_CREATE_AUTONOMY "$ORCH_ENV" PM_CREATE_AUTONOMY auto)"
assert_eq "$got" "ask" "a silent ladder asks for issue creation"
got="$(cd "$proj_mode" && env -u ORCH_USER_MODE "$ORCH_ENV" ORCH_USER_MODE engineer)"
assert_eq "$got" "engineer" "a silent ladder reads back as engineer"

# Test 8b: ceo composes each autonomy key over the caller default.
got="$(cd "$proj_mode" && env -u ORCH_DECISION_MODE ORCH_USER_MODE=ceo "$ORCH_ENV" ORCH_DECISION_MODE ask)"
assert_eq "$got" "auto-recommended" "ceo composes the decision mode over the caller default"
got="$(cd "$proj_mode" && env -u ORCH_MERGE_AUTONOMY ORCH_USER_MODE=ceo "$ORCH_ENV" ORCH_MERGE_AUTONOMY ask)"
assert_eq "$got" "auto" "ceo composes merge autonomy over the caller default"
got="$(cd "$proj_mode" && env -u PM_CREATE_AUTONOMY ORCH_USER_MODE=ceo "$ORCH_ENV" PM_CREATE_AUTONOMY ask)"
assert_eq "$got" "auto" "ceo composes issue-creation autonomy over the caller default"

# Test 9: composition reaches composed keys only.
got="$(cd "$proj_mode" && env -u CI_FIX_MAX_CYCLES ORCH_USER_MODE=ceo "$ORCH_ENV" CI_FIX_MAX_CYCLES 6)"
assert_eq "$got" "6" "an uncomposed key keeps the caller default under ceo"

# Test 10: a key the settings ladder sets wins over the composed value.
got="$(cd "$proj_override" && env -u ORCH_USER_MODE -u ORCH_MERGE_AUTONOMY "$ORCH_ENV" ORCH_MERGE_AUTONOMY auto)"
assert_eq "$got" "ask" "an explicit settings value outranks the composed value"

# Test 11: engineer asks for every composed key over an unattended caller default.
got="$(cd "$proj_engineer" && env -u ORCH_USER_MODE -u ORCH_DECISION_MODE "$ORCH_ENV" ORCH_DECISION_MODE auto-recommended)"
assert_eq "$got" "ask" "engineer asks for the decision mode"
got="$(cd "$proj_engineer" && env -u ORCH_USER_MODE -u PM_CREATE_AUTONOMY "$ORCH_ENV" PM_CREATE_AUTONOMY auto)"
assert_eq "$got" "ask" "engineer asks for issue creation"

# Test 12: the mode is matched exactly, so anything but `ceo` takes the engineer
# path. The producer is a person editing kendex.settings.toml by hand, and the
# example file offers `ceo | engineer`, so a miscased value is the reachable one.
got="$(cd "$proj_mode" && env -u PM_CREATE_AUTONOMY ORCH_USER_MODE=CEO "$ORCH_ENV" PM_CREATE_AUTONOMY auto)"
assert_eq "$got" "ask" "an unrecognized mode is treated as engineer"

# Test 13: reading the autonomy mode directly matches the composition.
got="$(cd "$proj_mode" && ORCH_USER_MODE=CEO "$ORCH_ENV" ORCH_USER_MODE engineer)"
assert_eq "$got" "engineer" "an unrecognized mode reads back as engineer"

# The inverse: a mode communication-modes.md does define survives the same read.
# The caller default is the other mode, so a pass-through of DEFAULT answers
# differently from the ladder's own value.
got="$(cd "$proj_override" && env -u ORCH_USER_MODE "$ORCH_ENV" ORCH_USER_MODE engineer)"
assert_eq "$got" "ceo" "a defined mode the ladder sets reads back unchanged"

# Oversee reads Technical separately from the fleet's autonomy mode.
got="$(cd "$proj_engineer" && env -u COMMUNICATION_TECHNICAL "$ORCH_ENV" COMMUNICATION_TECHNICAL off)"
assert_eq "$got" "off" "Technical defaults to off under engineer autonomy"
got="$(cd "$proj_override" && env -u COMMUNICATION_TECHNICAL "$ORCH_ENV" COMMUNICATION_TECHNICAL off)"
assert_eq "$got" "on" "a project can choose Technical on under ceo autonomy"
got="$(cd "$proj_override" && COMMUNICATION_TECHNICAL=off "$ORCH_ENV" COMMUNICATION_TECHNICAL off)"
assert_eq "$got" "off" "the environment can turn Technical off"
got="$(cd "$proj_override" && COMMUNICATION_TECHNICAL=yes "$ORCH_ENV" COMMUNICATION_TECHNICAL off)"
assert_eq "$got" "off" "an unlisted Technical value takes the default"

# Overseer startup reads ORCH_OVERSEER_LANES through orch-env. A consumer
# setting left by the removed train must refuse that unrelated read too.
for row in \
  'environment|/consumer' 'environment|' \
  'settings|/consumer' 'settings|' \
  'nested|/consumer' 'nested|' \
  'private|/consumer' 'private|' \
  'named-private|/consumer' 'named-private|'; do
  source_kind="${row%%|*}"
  configured="${row#*|}"
  project="$TMP_ROOT/retired-$source_kind-${configured:+value}"
  mkdir -p "$project/.kendex"
  git init -q "$project"
  git -C "$project" config gc.auto 0
  git -C "$project" config maintenance.auto false
  retired_env=(env -i GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" "PATH=$PATH" "HOME=$TMP_ROOT")
  case "$source_kind" in
    environment) retired_env+=("ORCH_CONSUMER_REPOS=$configured") ;;
    settings) printf '[env]\nORCH_CONSUMER_REPOS = "%s"\n' "$configured" > "$project/kendex.settings.toml" ;;
    nested) printf '[env]\nORCH_CONSUMER_REPOS = "%s"\n' "$configured" > "$project/.kendex/settings.toml" ;;
    private) printf 'ORCH_CONSUMER_REPOS="%s"\n' "$configured" > "$project/.env.local" ;;
    named-private)
      printf '[env]\nKENDEX_ENV_FILE = "private.env"\n' > "$project/kendex.settings.toml"
      printf 'ORCH_CONSUMER_REPOS="%s"\n' "$configured" > "$project/private.env"
      ;;
  esac
  status=0
  got="$(cd "$project" && "${retired_env[@]}" "$ORCH_ENV" ORCH_OVERSEER_LANES 3 2>"$TMP_ROOT/retired.err")" || status=$?
  diagnostic=''
  IFS= read -r diagnostic < "$TMP_ROOT/retired.err" || true
  assert_eq "$status|$got|$diagnostic" '1||orch-env: retired-setting key=ORCH_CONSUMER_REPOS' \
    "retired setting from $source_kind is refused, including empty values ($configured)"
done

got="$(cd "$proj_bare" && env -i GIT_CEILING_DIRECTORIES="$GIT_CEILING_DIRECTORIES" "PATH=$PATH" "HOME=$TMP_ROOT" "$ORCH_ENV" ORCH_OVERSEER_LANES 3)"
assert_eq "$got" "3" "overseer startup succeeds when the retired key is absent"

# Publication callers consume this typed setting through the shared reader.
while IFS='|' read -r value want_rc want; do
  status=0
  got="$(cd "$proj_bare" && env ORCH_DELIVERY="$value" "$ORCH_ENV" ORCH_DELIVERY pr 2>"$TMP_ROOT/delivery.err")" || status=$?
  assert_eq "$status|$got" "$want_rc|$want" "delivery setting=$value"
done <<'ROWS'
pr|0|pr
push-base|0|push-base
|0|pr
push-main|1|
ROWS
got="$(cd "$proj_bare" && env -u ORCH_DELIVERY "$ORCH_ENV" ORCH_DELIVERY pr)"
assert_eq "$got" pr 'unset delivery uses pull requests'

# An Apple change in a consumer with a renamed workflow runs the configured
# command. Execute the payload from the Apple gate, which dev gives its job runner.
proj_apple="$TMP_ROOT/proj-apple"
git init -q -b main "$proj_apple"
git -C "$proj_apple" config gc.auto 0
git -C "$proj_apple" config maintenance.auto false
mkdir -p "$proj_apple"/{.agents/skills,.github/workflows,bin,ios}
ln -s "$REPO_ROOT/skills/orch" "$proj_apple/.agents/skills/orch"
cat > "$proj_apple/kendex.settings.toml" <<'TOML'
[env]
ORCH_APPLE_WORKFLOW = ".github/workflows/consumer-apple.yml"
DEV_APPLE_TEST_CMD = "./bin/consumer-apple-test .github/workflows/consumer-apple.yml"
TOML
printf 'name: Consumer Apple tests\n' > "$proj_apple/.github/workflows/consumer-apple.yml"
cat > "$proj_apple/bin/consumer-apple-test" <<'BASH'
#!/usr/bin/env bash
set -euo pipefail
git cat-file -e "main:$1"
[[ $(git show :ios/App.swift) == 'let build = 2' ]]
printf '%s\n' 'run=consumer-42'
exit "${2:-0}"
BASH
cat > "$proj_apple/bin/fleet-mac-run" <<'BASH'
#!/usr/bin/env bash
printf '%s\n' 'run=fleet-42'
BASH
chmod +x "$proj_apple/bin/consumer-apple-test" "$proj_apple/bin/fleet-mac-run"
printf 'let build = 1\n' > "$proj_apple/ios/App.swift"
git -C "$proj_apple" add .github kendex.settings.toml bin ios
git -C "$proj_apple" -c user.name=Fixture -c user.email=fixture@example.com commit -qm base
git -C "$proj_apple" checkout -qb work
printf 'let build = 2\n' > "$proj_apple/ios/App.swift"
git -C "$proj_apple" add ios/App.swift

apple_payload=$(awk '
  /^## Apple gate$/ { in_gate = 1; next }
  /^## / && in_gate { exit }
  /^```bash$/ && in_gate { in_payload = 1; next }
  /^```$/ && in_payload { exit }
  in_payload { print }
' "$REPO_ROOT/skills/dev/references/validation.md")
while IFS=';' read -r command want_status name; do
  apple_env=(env -i "PATH=$proj_apple/bin:$PATH" "HOME=$TMP_ROOT")
  [[ -z "$command" ]] || apple_env+=("DEV_APPLE_TEST_CMD=$command")
  status=0
  got="$(cd "$proj_apple" && "${apple_env[@]}" bash -ec "$apple_payload")" || status=$?
  assert_eq "$status|$got" "$want_status|run=consumer-42" "$name"
done <<'ROWS'
;0;Apple gate runs the consumer command on the staged Apple change
./bin/consumer-apple-test .github/workflows/consumer-apple.yml 23 | cat;23;Apple gate preserves runner failure through a successful formatter
ROWS

printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
