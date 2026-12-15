#!/usr/bin/env bash
# Tests for kendex-env.sh project-config precedence.
#
# Contract (highest to lowest priority):
#   parent-process env > .env.local > .kendex/settings.toml >
#   kendex.settings.toml > user env.toml > default
# A `.env` file is never read. The TOML reader loads the [env] table only;
# a duplicate key inside [env], a value outside the contract grammar
# (single-line basic with no `"` or `\`, or literal with no apostrophe), or a `[`-leading line that
# is not a lone [name] header, fails the load.
#
# Parent values win over every project file. For other keys, `.env.local` stays
# above both settings files.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/git-env.sh"

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LIB="$(cd "$TEST_DIR/.." && pwd)/scripts/lib/kendex-env.sh"
TMP_ROOT="$(mktemp -d)" || { echo "kendex-env-precedence: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "kendex-env-precedence: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "kendex-env-precedence: scratch=resolve-failed" >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT
export KENDEX_REAL_HOME="$TMP_ROOT/home"
# mutant_scripts and mutate_file, the two halves of the stdout control.
# shellcheck source=lib/growth-state.sh
source "$TEST_DIR/lib/growth-state.sh"

# shellcheck source=lib/assertions.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib/assertions.sh"

echo "=== kendex-env precedence ==="

user_precedence() { # LIB
  local KENDEX_REAL_HOME="$TMP_ROOT/user-home"
  export KENDEX_REAL_HOME
  local config project="$TMP_ROOT/user-project" rung expected selected
  case "$OSTYPE" in
    linux*) config="$KENDEX_REAL_HOME/.config" ;;
    darwin*) config="$KENDEX_REAL_HOME/Library/Application Support" ;;
    *) return 0 ;;
  esac
  mkdir -p "$config/kendex/user-settings" "$project/.kendex"
  printf '[env]\nS_USER_LADDER = "user"\nS_USER_UNASKED = "unasked"\nKENDEX_ENV_FILE = "other.env"\n' > "$config/kendex/user-settings/env.toml"
  printf 'S_USER_LADDER=wrong-private\n' > "$project/other.env"
  while IFS='|' read -r rung expected; do
    case "$rung" in
      root) printf '[env]\nS_USER_LADDER = "root"\n' > "$project/kendex.settings.toml" ;;
      nested) printf '[env]\nS_USER_LADDER = "nested"\n' > "$project/.kendex/settings.toml" ;;
      private) printf 'S_USER_LADDER=private\n' > "$project/.env.local" ;;
    esac
    assert_eq "$(
      unset S_USER_LADDER S_USER_UNASKED KENDEX_ENV_FILE
      if [[ "$rung" == caller ]]; then
        export S_USER_LADDER=caller
      elif [[ "$rung" == empty ]]; then
        export S_USER_LADDER=
      fi
      # shellcheck source=/dev/null
      source "$1"
      kendex_load_project_env "$project" selected -- S_USER_LADDER KENDEX_ENV_FILE || exit 1
      printf '%s|%s|%s|%s' "${S_USER_LADDER-unset}" "$selected" "${S_USER_UNASKED-unset}" "${KENDEX_ENV_FILE-unset}"
    )" "$expected|.env.local|unset|unset" "user settings precedence: $rung"
  done <<'ROWS'
user|user
root|root
nested|nested
private|private
caller|caller
empty|
ROWS
  # A Linux caller's absolute XDG config takes priority over its home fallback.
  if [[ "$OSTYPE" == linux* ]]; then
    assert_eq "$(
      unset KENDEX_REAL_HOME KENDEX_ENV_FILE S_USER_LADDER
      export HOME="$TMP_ROOT" XDG_CONFIG_HOME="$config"
      export XDG_DATA_HOME="$HOME/data" XDG_STATE_HOME="$HOME/state" XDG_CACHE_HOME="$HOME/cache"
      # shellcheck source=/dev/null
      source "$1"
      kendex_load_project_env "$TMP_ROOT" -- S_USER_LADDER || exit 1
      printf '%s' "${S_USER_LADDER-unset}"
    )" user "user settings from absolute XDG config"
  fi
  assert_eq "$(
    unset S_USER_LADDER
    export AGENT_RUNTIME_CONFINED=1 KENDEX_LANE_USER_SETTINGS_FILE=
    # shellcheck source=/dev/null
    source "$1"
    kendex_load_project_env "$TMP_ROOT" -- S_USER_LADDER || exit 1
    printf '%s' "${S_USER_LADDER-unset}"
  )" unset "a confined launch with no user settings location keeps that absence"
  chmod 000 "$config/kendex"
  if [[ ! -x "$config/kendex" ]]; then
    local error rc=0
    error="$(
      unset KENDEX_ENV_FILE
      # shellcheck source=/dev/null
      source "$1"
      kendex_load_project_env "$TMP_ROOT" -- S_USER_LADDER 2>&1
    )" || rc=$?
    assert_eq "$rc|${error%%$'\n'*}" "1|kendex-env: unreadable arg1=$config/kendex/user-settings/env.toml" \
      "inaccessible user directory refuses the empty-project load"
  fi
  chmod 700 "$config/kendex"
}
user_precedence "$LIB"

# Shared project root for scenarios 1 and 2. The .env file is a planted
# control: its FOO must never surface, and its QUX must stay unset.
PROJ="$TMP_ROOT/proj"
mkdir -p "$PROJ/.kendex"
printf 'FOO="from-dotenv"\nQUX="only-in-dotenv"\n' > "$PROJ/.env"
# Indented header, indented key, and trailing spaces on both — a shape the
# loader accepts only because it trims every line, and the fixture that
# makes the trim's RESULT load-bearing rather than just its call: lose the
# assignment (a shadowed out-var, a fork) and `  [env]  ` stops reading as
# a header, so the whole table is silently dropped and scenario 1's FOO is
# unset. Written with printf so the trailing runs survive an editor.
printf '  [env]  \n  FOO = "from-settings"  \nBAR = "bar-settings"\n' > "$PROJ/kendex.settings.toml"
printf '[env]\nBAR = "bar-nested"\n' > "$PROJ/.kendex/settings.toml"
printf 'BAZ="from-local"\n' > "$PROJ/.env.local"

# Scenario 1: no parent values -> settings apply, .kendex beats the root
# file, .env.local applies, and nothing from .env surfaces.
set +e
s1_out=$(
  set -euo pipefail
  source "$LIB"
  kendex_load_project_env "$PROJ" -- FOO BAR BAZ QUX
  printf '%s|%s|%s|%s\n' "$FOO" "$BAR" "$BAZ" "${QUX-unset}"
)
s1_code=$?
set -e
assert_eq "$s1_code" "0" "scenario 1 loads without error"
assert_eq "$s1_out" "from-settings|bar-nested|from-local|unset" "scenario 1: settings apply, .kendex/settings.toml wins over the root file, .env.local applied, .env ignored"

# Scenario 2: parent FOO exported -> parent wins over the settings files;
# a key the parent did not set (BAR) is still taken from settings.
set +e
s2_out=$(
  set -euo pipefail
  export FOO=from-parent
  source "$LIB"
  kendex_load_project_env "$PROJ" -- FOO BAR
  printf '%s|%s\n' "$FOO" "$BAR"
)
s2_code=$?
set -e
assert_eq "$s2_code" "0" "scenario 2 loads without error"
assert_eq "$s2_out" "from-parent|bar-nested" "scenario 2: parent env wins over project files; other settings keys still applied"

# Scenario 3: parent GH_ISSUE_PATTERN must survive a conflicting lowercase
# pattern in project settings.
PROJ3="$TMP_ROOT/proj3"
mkdir -p "$PROJ3"
cat > "$PROJ3/kendex.settings.toml" <<'TOML'
[env]
GH_ISSUE_PATTERN = "cc-[0-9]+"
TOML
set +e
s3_out=$(
  set -euo pipefail
  export GH_ISSUE_PATTERN='CC-[0-9]+'
  source "$LIB"
  kendex_load_project_env "$PROJ3" -- GH_ISSUE_PATTERN
  printf '%s\n' "$GH_ISSUE_PATTERN"
)
s3_code=$?
set -e
assert_eq "$s3_code" "0" "scenario 3 loads without error"
assert_eq "$s3_out" 'CC-[0-9]+' "scenario 3: parent GH_ISSUE_PATTERN wins over conflicting settings"

# Scenario 4: standalone-call safety. kendex_load_settings_file must work in a
# fresh subshell with no parent-env snapshot, without erroring under
# set -u, and still set a fresh key.
STANDALONE="$TMP_ROOT/standalone.toml"
cat > "$STANDALONE" <<'TOML'
[env]
FRESH_KEY = "fresh-val"
TOML
set +e
s4_out=$(
  set -euo pipefail
  source "$LIB"
  kendex_load_settings_file "$STANDALONE" -- FRESH_KEY
  printf '%s\n' "$FRESH_KEY"
)
s4_code=$?
set -e
assert_eq "$s4_code" "0" "scenario 4: standalone settings load does not error without a snapshot"
assert_eq "$s4_out" "fresh-val" "scenario 4: standalone settings load sets a fresh key"

# The parent check must not repeat its exported-name walk for each settings key.
# Keep the full load trace; FUNCNAME limits the bound to the parent check.
TRACE_PROJ="$TMP_ROOT/trace-project"
mkdir -p "$TRACE_PROJ/.kendex"
printf '[env]\n' > "$TRACE_PROJ/kendex.settings.toml"
for ((i = 1; i <= 100; i++)); do
  printf 'KENDEX_TRACE_KEY_%s = "root-value"\n' "$i" >> "$TRACE_PROJ/kendex.settings.toml"
done
printf '[env]\nNESTED_PARENT = "nested-file"\nNESTED_FILE = "nested-value"\n' > "$TRACE_PROJ/.kendex/settings.toml"
printf 'PRIVATE_PARENT=private-file\nPRIVATE_FILE=private-value\n' > "$TRACE_PROJ/.env.local"
LINEAR_SCRIPTS="$(mutant_scripts linear-parent-check lib/kendex-env.sh)" || exit 1
mutate_file "$LINEAR_SCRIPTS/lib/kendex-env.sh" \
  '  [[ "${_kendex_parent_env_name_set-}" == *" $1 "* ]]' \
  '  local name="$1" snapshot_name
  for snapshot_name in ${_kendex_parent_env_names[@]+"${_kendex_parent_env_names[@]}"}; do
    [[ "$snapshot_name" == "$name" ]] && return 0
  done
  return 1'

for variant in production base-control; do
  trace_lib="$LIB"
  [[ "$variant" != base-control ]] || trace_lib="$LINEAR_SCRIPTS/lib/kendex-env.sh"
  parent_counts=()
  full_counts=()
  for extra_names in 100 400; do
    trace="$TMP_ROOT/$variant-$extra_names.trace"
    # A fresh environment prevents the first load's exports from entering the next snapshot.
    trace_result=$(env -i PATH="$PATH" "$BASH" --noprofile --norc -c '
      set -euo pipefail
      source "$1"
      export KENDEX_TRACE_KEY_1=parent-root KENDEX_TRACE_KEY_100_SUFFIX=prefix-only
      export NESTED_PARENT=parent-nested PRIVATE_PARENT=parent-private
      for ((i = 1; i <= $3; i++)); do export "KENDEX_EXTRA_$i=extra"; done
      exec 9> "$4"
      BASH_XTRACEFD=9
      PS4="+"'\''${FUNCNAME[0]:-main}: '\''
      # Bash 3.2 has no BASH_XTRACEFD; the same descriptor captures its stderr trace.
      { set -x; kendex_load_project_env "$2" -- KENDEX_TRACE_KEY_1 KENDEX_TRACE_KEY_100 \
        NESTED_PARENT NESTED_FILE PRIVATE_PARENT PRIVATE_FILE; set +x; } 2>&9
      printf "%s|%s|%s|%s|%s|%s\n" "$KENDEX_TRACE_KEY_1" "$KENDEX_TRACE_KEY_100" \
        "$NESTED_PARENT" "$NESTED_FILE" "$PRIVATE_PARENT" "$PRIVATE_FILE"
    ' kendex-env-trace "$trace_lib" "$TRACE_PROJ" "$extra_names" "$trace")
    assert_eq "$trace_result" "parent-root|root-value|parent-nested|nested-value|parent-private|private-value" \
      "$variant: $extra_names extra exports preserve parent precedence and load unexported keys"
    # macOS awk rejects kendex_bom_guard's backslash-escaped BOM bytes in a UTF-8 locale.
    parent_count=$(LC_ALL=C awk '/^\++kendex_parent_env_has: / { count++ } END { print count+0 }' "$trace")
    full_count=$(wc -l < "$trace")
    assert_le 1 "$parent_count" "$variant: parent check appears in the trace"
    parent_counts+=("$parent_count")
    full_counts+=("$full_count")
  done
  parent_growth=$((parent_counts[1] - parent_counts[0]))
  full_growth=$((full_counts[1] - full_counts[0]))
  printf 'trace: variant=%s added-names=300 parent-lines=%s,%s parent-growth=%s full-lines=%s,%s full-growth=%s\n' \
    "$variant" "${parent_counts[0]}" "${parent_counts[1]}" "$parent_growth" \
    "${full_counts[0]}" "${full_counts[1]}" "$full_growth"
  growth_status=pass
  [[ "$parent_growth" -le "$((4 * 300))" ]] || growth_status=fail
  expected_growth=pass
  if [[ "$variant" == base-control ]]; then
    expected_growth=fail
    assert_le "$((100 * 300))" "$parent_growth" "control: the base name walk exceeds the growth bound"
  fi
  assert_eq "$growth_status" "$expected_growth" "$variant: parent-check growth bound"
done

# Scenario 5: only the [env] table loads. A top-level assignment and one
# under another table belong to other tools; the trailing comment on a
# loaded value is dropped, and an explicit empty value is a real assignment.
PROJ5="$TMP_ROOT/proj5"
mkdir -p "$PROJ5"
cat > "$PROJ5/kendex.settings.toml" <<'TOML'
TOPLEVEL = "not-config"
[other]
IN_OTHER = "not-config"
[env]
COMMENTED = "kept"   # the comment is not part of the value
EMPTIED = ""
TOML
set +e
s5_out=$(
  set -euo pipefail
  export EMPTIED=parent-had-it
  source "$LIB"
  kendex_load_project_env "$PROJ5" -- TOPLEVEL IN_OTHER COMMENTED EMPTIED
  printf '%s|%s|%s|%s\n' "${TOPLEVEL-unset}" "${IN_OTHER-unset}" "$COMMENTED" "$EMPTIED"
)
s5_code=$?
set -e
assert_eq "$s5_code" "0" "scenario 5 loads without error"
assert_eq "$s5_out" "unset|unset|kept|parent-had-it" "scenario 5: only [env] loads, comments are stripped, parent set-ness holds"

# Scenario 5b: the same explicit empty value IS the assignment when the
# parent does not set the key — set-but-empty after the load, never unset
# and never a fallthrough to some other layer.
set +e
s5b_out=$(
  set -euo pipefail
  source "$LIB"
  kendex_load_project_env "$PROJ5" -- EMPTIED
  printf '%s|%s\n' "${EMPTIED+isset}" "${EMPTIED-unset}"
)
s5b_code=$?
set -e
assert_eq "$s5b_code" "0" "scenario 5b loads without error"
assert_eq "$s5b_out" "isset|" "scenario 5b: an explicit empty value is a real set-but-empty assignment when no parent value exists"

# Scenario 6: contract violations fail the load instead of resolving on a
# reinterpreted file. Each shape must exit nonzero with an ::error naming
# the key — a loader that silently skipped or leniently decoded any of them
# turns this scenario red.
PROJ6="$TMP_ROOT/proj6"
mkdir -p "$PROJ6"
s6_case() { # NAME CONTENT EXPECT_SUBSTRING [EXPORT_ASSIGNMENT]
  local name="$1" content="$2" want="$3" exported="${4:-}" code=0 err
  printf '%s\n' "$content" > "$PROJ6/kendex.settings.toml"
  set +e
  err=$(
    set -euo pipefail
    [[ -z "$exported" ]] || export "$exported"
    source "$LIB"
    kendex_load_project_env "$PROJ6" 2>&1 >/dev/null
  )
  code=$?
  set -e
  if [[ "$code" -ne 0 && "$err" == *"$want"* ]]; then
    pass "scenario 6: $name fails the load"
  else
    fail "scenario 6: $name fails the load" "code=$code err=$err"
  fi
}
s6_case "a duplicate key inside [env]" $'[env]\nDUP = "a"\nDUP = "b"' "kendex-env: duplicate-key file=$PROJ6/kendex.settings.toml key=DUP"
# The malformed-file checks run BEFORE the parent-env skip: a parent export
# of the same key must not turn a refused file into a loadable one.
s6_case "a duplicate key the parent also exports" $'[env]\nDUP = "a"\nDUP = "b"' "kendex-env: duplicate-key file=$PROJ6/kendex.settings.toml key=DUP" "DUP=parent-value"
# `seen` spans the whole file, not one section run: re-entering [env]
# through another table is the same ambiguity as two adjacent lines.
s6_case "a duplicate split across re-entered [env] sections" $'[env]\nDUP = "a"\n[other]\nX = "x"\n[env]\nDUP = "b"' "kendex-env: duplicate-key file=$PROJ6/kendex.settings.toml key=DUP"
s6_case "an apostrophe inside a literal value" $'[env]\nSQ = \x27can\x27t\x27' "kendex-env: value-syntax file=$PROJ6/kendex.settings.toml key=SQ"
s6_case "an array value" $'[env]\nARR = ["a", "b"]' "kendex-env: value-syntax file=$PROJ6/kendex.settings.toml key=ARR"
s6_case "a backslash in the value" $'[env]\nBS = "a\\b"' "kendex-env: value-syntax file=$PROJ6/kendex.settings.toml key=BS"
s6_case "an unquoted value" $'[env]\nUNQ = bare' "kendex-env: value-syntax file=$PROJ6/kendex.settings.toml key=UNQ"
# Headers are held to the same fail-loud standard: a `[`-leading line the
# reader cannot parse hides ([env] with a trailing comment) or leaks (a
# quoted foreign header after [env]) whole tables if it passes as content.
s6_case "a commented [env] header" $'[env] # comment\nHIDDEN = "x"' "kendex-env: table-header file=$PROJ6/kendex.settings.toml lineno="
s6_case "a quoted foreign header after [env]" $'[env]\nGOOD = "y"\n["notes"]\nLEAK = "z"' "kendex-env: table-header file=$PROJ6/kendex.settings.toml lineno="
# Scenario 8: a source is skipped only when ABSENT. A present-but-unusable
# source (directory, dangling symlink, unreadable file) fails the load
# loud, naming the path — silently treating it as absent would let a
# lower-precedence value decide, the same fail-open the rg/gg/sr resolver
# family refuses.
s8_case() { # NAME STAGE EXPECT_SUBSTRING — STAGE runs inside the project dir
  local name="$1" stage="$2" want="$3" code=0 err proj="$TMP_ROOT/proj8"
  rm -rf "$proj"
  mkdir -p "$proj"
  ( cd "$proj" && eval "$stage" )
  set +e
  err=$(
    set -euo pipefail
    source "$LIB"
    kendex_load_project_env "$proj" 2>&1 >/dev/null
  )
  code=$?
  set -e
  if [ "$code" -ne 0 ] && case "$err" in *"$want"*) true ;; *) false ;; esac; then
    pass "scenario 8: $name fails the load and names the path"
  else
    fail "scenario 8: $name fails the load and names the path" "code=$code stderr: $err"
  fi
}
s8_case "a DIRECTORY at .env.local" 'mkdir .env.local' "kendex-env: not-file arg1=$TMP_ROOT/proj8/.env.local"
s8_case "a DANGLING SYMLINK at kendex.settings.toml" 'ln -s missing.toml kendex.settings.toml' "kendex-env: unresolved-link arg1=$TMP_ROOT/proj8/kendex.settings.toml"
s8_case "a DIRECTORY at .kendex/settings.toml" 'mkdir -p .kendex/settings.toml' "kendex-env: not-file arg1=$TMP_ROOT/proj8/.kendex/settings.toml"
if [ "$(id -u)" -eq 0 ]; then
  printf '  skip  scenario 8: unreadable-source pin needs a non-root reader (chmod 000 cannot deny root)\n'
else
  s8_case "an UNREADABLE kendex.settings.toml" 'printf "[env]\nX = \"y\"\n" > kendex.settings.toml && chmod 000 kendex.settings.toml' "kendex-env: unreadable arg1=$TMP_ROOT/proj8/kendex.settings.toml"
fi

# Scenario 9: the per-line path forks no subshell. A wrapper delegating to
# the real kendex_trim records two things per call. $BASH_SUBSHELL is the
# direct measure — a fork raises it, and no variable can carry that back
# out of the fork, so each call appends its depth relative to the loader's
# own frame to a file; every recorded depth is 0 or a call ran inside a
# subshell, wherever in the loop the fork was introduced. The call count is
# the second: it is exact, so ONE call site rewritten as a command
# substitution is caught by the increment lost with its subshell. Seven for
# a three-line file — every line trimmed, plus the key trim and the
# kendex_decode_value trim for each of the two assignments.
PROJ9="$TMP_ROOT/proj9"
mkdir -p "$PROJ9"
printf '[env]\nK1 = "v1"\nK2 = "v2"\n' > "$PROJ9/kendex.settings.toml"
S9_LEVELS="$TMP_ROOT/s9-subshell-levels"
: > "$S9_LEVELS"
set +e
s9_out=$(
  set -euo pipefail
  source "$LIB"
  trim_body="$(declare -f kendex_trim)"
  eval "_kendex_trim_real${trim_body#kendex_trim}"
  S9_BASE=$BASH_SUBSHELL
  kendex_trim() {
    TRIM_CALLS=$((TRIM_CALLS + 1))
    printf '%s\n' "$((BASH_SUBSHELL - S9_BASE))" >> "$S9_LEVELS"
    _kendex_trim_real "$@"
  }
  TRIM_CALLS=0
  kendex_load_settings_file "$PROJ9/kendex.settings.toml" -- K1 K2
  printf '%s|%s|%s\n' "$TRIM_CALLS" "$K1" "$K2"
)
s9_code=$?
set -e
assert_eq "$s9_code" "0" "scenario 9 loads without error"
assert_eq "$s9_out" "7|v1|v2" "scenario 9: every kendex_trim call the loader makes is visible in its own shell, none lost to a command substitution"
assert_eq "$(sort -u "$S9_LEVELS" | paste -sd, -)" "0" "scenario 9: every kendex_trim call runs at the loader's own subshell depth, none inside a fork"

# Scenario 10: which private env file the loader reads. .env.local unless
# KENDEX_ENV_FILE names another, and the named path never leaves the
# project — a path the project did not mean to name would load somebody
# else's values into this shell.
#
# The app writes the same key when a person names a private file, so this
# is where the two sides meet: it also pins that a value the app writes,
# single-quoted, comes back out byte for byte.
PROJ10="$TMP_ROOT/proj10"
mkdir -p "$PROJ10"
printf '%s\n' "SECRET='kept-local'" > "$PROJ10/.env.local"
# The second line is exactly what the app writes for a value carrying the
# characters a shell would otherwise act on. Written through %s so this
# file's own printf leaves the backslash alone.
printf '%s\n' "SECRET='kept-chosen'" "LITERAL='a b#c\"d\\e'" > "$PROJ10/.env.secrets"

s10_load() { # SETTINGS_BODY NAME -> the SECRET the loader exports
  (
    unset -v SECRET LITERAL KENDEX_ENV_FILE
    printf '%s' "$1" > "$PROJ10/kendex.settings.toml"
    # shellcheck source=/dev/null
    source "$LIB"
    kendex_load_project_env "$PROJ10" -- SECRET LITERAL >/dev/null 2>&1 || { echo "REFUSED"; exit 0; }
    printf '%s|%s\n' "${SECRET:-}" "${LITERAL:-}"
  )
}

assert_eq "$(s10_load '')" "kept-local|" "scenario 10: no key names .env.local"
assert_eq \
  "$(s10_load '[env]
KENDEX_ENV_FILE = ".env.secrets"
')" \
  'kept-chosen|a b#c"d\e' \
  "scenario 10: KENDEX_ENV_FILE names the file, and a single-quoted value reads back byte for byte"

# Every spelling that could reach outside the project fails the load loud
# rather than resolving on the default: a source the project did not mean
# to name is one this shell would load.
s10_refuses() { # PATH NAME
  local err code
  set +e
  err=$(
    unset -v KENDEX_ENV_FILE
    printf '[env]\nKENDEX_ENV_FILE = "%s"\n' "$1" > "$PROJ10/kendex.settings.toml"
    # shellcheck source=/dev/null
    source "$LIB"
    kendex_load_project_env "$PROJ10" 2>&1 >/dev/null
  )
  code=$?
  set -e
  if [[ "$code" -ne 0 && "$err" == *"kendex-env: private-env-path arg1=$1"* ]]; then
    pass "scenario 10: $2 fails the load and names the path"
  else
    fail "scenario 10: $2 fails the load and names the path" "code=$code stderr: $err"
  fi
}
s10_refuses "/etc/passwd" "an ABSOLUTE path"
s10_refuses "../outside.env" "a LEADING .. segment"
s10_refuses "a/../../outside.env" "a NESTED .. segment"
s10_refuses "C:keys.env" "a DRIVE COLON"

# Spelling is only half the guarantee. A name with no `..` in it reads a
# file anywhere at all when a directory on the way is a link out of the
# project.
s10_link_refuses() { # NAME REASON — plants the shape, then expects the named refusal
  local err code
  set +e
  err=$(
    unset -v KENDEX_ENV_FILE
    printf '[env]\nKENDEX_ENV_FILE = "%s"\n' "$1" > "$PROJ10/kendex.settings.toml"
    # shellcheck source=/dev/null
    source "$LIB"
    kendex_load_project_env "$PROJ10" 2>&1 >/dev/null
  )
  code=$?
  set -e
  if [[ "$code" -ne 0 && "$err" == *"kendex-env: $2 arg1=$1"* ]]; then
    pass "scenario 10: $1 fails the load as $2"
  else
    fail "scenario 10: $1 fails the load as $2" "code=$code stderr: $err"
  fi
}

OUTSIDE10="$TMP_ROOT/outside10"
mkdir -p "$OUTSIDE10"
printf '%s\n' "SECRET='not-this-project'" > "$OUTSIDE10/stolen.env"
ln -s "$OUTSIDE10" "$PROJ10/linked"
s10_link_refuses "linked/stolen.env" "private-env-outside"

# The file ITSELF being a link is the project's own layout and still
# loads: a git worktree links .env.local back to its main checkout so
# every worktree shares one credential file, and refusing that would stop
# every package in every worktree. The line the guard draws is the
# configured NAME reaching out, not the directory's own contents.
printf '%s\n' "SECRET='kept-through-link'" > "$OUTSIDE10/shared.env"
ln -s "$OUTSIDE10/shared.env" "$PROJ10/linked.env"
assert_eq \
  "$(s10_load '[env]
KENDEX_ENV_FILE = "linked.env"
')" \
  'kept-through-link|' \
  "scenario 10: a LINKED private file is the project's own layout and loads"

# A directory inside the project is not a way out, so a nested private
# file still loads: the check refuses an escape, not a subdirectory.
mkdir -p "$PROJ10/keys"
printf '%s\n' "SECRET='kept-nested'" > "$PROJ10/keys/private.env"
assert_eq \
  "$(s10_load '[env]
KENDEX_ENV_FILE = "keys/private.env"
')" \
  'kept-nested|' \
  "scenario 10: a nested private file inside the project still loads"

# A component that exists as a regular file blocks the path: nothing can
# be created under it. Climbing past it would call the path contained and
# then read as absent, so the credential would silently never load.
printf 'X=1\n' > "$PROJ10/blocking"
s10_link_refuses "blocking/private.env" "private-env-blocked"

# The default is held to the same rule, in both directions: a linked
# .env.local loads, and a .env.local reached through a linked directory
# does not. The guard is about the path, never about which of the two
# named the file.
PROJ10B="$TMP_ROOT/proj10b"
mkdir -p "$PROJ10B"
ln -s "$OUTSIDE10/shared.env" "$PROJ10B/.env.local"
s10b_default=$(
  unset -v SECRET KENDEX_ENV_FILE
  # shellcheck source=/dev/null
  source "$LIB"
  kendex_load_project_env "$PROJ10B" -- SECRET >/dev/null 2>&1
  printf '%s\n' "${SECRET:-}"
)
assert_eq "$s10b_default" "kept-through-link" \
  "scenario 10: a LINKED .env.local is the project's own layout and loads"

# A backslash never reaches that check: the settings grammar refuses the
# value first, and refusing it twice would say the grammar was optional.
# Pinned here so the two refusals stay told apart.
set +e
s10_backslash=$(
  unset -v KENDEX_ENV_FILE
  printf '[env]\nKENDEX_ENV_FILE = "keys\\local.env"\n' > "$PROJ10/kendex.settings.toml"
  # shellcheck source=/dev/null
  source "$LIB"
  kendex_load_project_env "$PROJ10" 2>&1 >/dev/null
)
set -e
case "$s10_backslash" in
  *"kendex-env: value-syntax"*"key=KENDEX_ENV_FILE"*)
    pass "scenario 10: a BACKSLASH fails on the value grammar, before the path check" ;;
  *)
    fail "scenario 10: a BACKSLASH fails on the value grammar, before the path check" "stderr: $s10_backslash" ;;
esac

# The caller's environment outranks the project's answer here as it does
# everywhere else: an exported KENDEX_ENV_FILE decides which file loads.
printf '[env]\nKENDEX_ENV_FILE = ".env.secrets"\n' > "$PROJ10/kendex.settings.toml"
s10_parent=$(
  unset -v SECRET
  export KENDEX_ENV_FILE=.env.local
  # shellcheck source=/dev/null
  source "$LIB"
  kendex_load_project_env "$PROJ10" -- SECRET >/dev/null 2>&1
  printf '%s\n' "${SECRET:-}"
)
assert_eq "$s10_parent" "kept-local" "scenario 10: an exported KENDEX_ENV_FILE outranks the project's"

# The file the project's settings select is data, never run: whoever can
# write the checkout must not choose code this caller runs. A row is
# label|file body|loaded as data|loaded by a loader that runs the file. The
# body is printf %b input, MARK the path anything running the file creates.
# A refusal is `refused lineno=N`, the keyed line the loader prints.
RUNS_FILE_SCRIPTS="$(mutant_scripts runs-private-file lib/kendex-env.sh)" || exit 1
mutate_file "$RUNS_FILE_SCRIPTS/lib/kendex-env.sh" \
  '  kendex_read_env_file "$_kendex_project_root/$_kendex_private_file" "$@" || return 1' \
  '  source "$_kendex_project_root/$_kendex_private_file" >&2 || return 1'
mutate_file "$RUNS_FILE_SCRIPTS/lib/kendex-env.sh" '  kendex_assign_env_file || return 1' '  :'
S10_MARK="$TMP_ROOT/private-file-ran"
S10_ROWS='a single-quoted value keeps every byte|S10_VALUE='\''a b"c#d $e'\''|value=a b"c#d $e exported=no ran=no|value=a b"c#d $e exported=no ran=no
an export line exports a double-quoted value|export S10_VALUE="a b#c"|value=a b#c exported=yes ran=no|value=a b#c exported=yes ran=no
a bare word|S10_VALUE=op://vault/item:f@x%+,=-.|value=op://vault/item:f@x%+,=-. exported=no ran=no|value=op://vault/item:f@x%+,=-. exported=no ran=no
square brackets in a login|S10_VALUE=example-app[bot]|value=example-app[bot] exported=no ran=no|value=example-app[bot] exported=no ran=no
pathname patterns in an assignment|S10_VALUE=*?[]|value=*?[] exported=no ran=no|value=*?[] exported=no ran=no
braces in an assignment|S10_VALUE={one,two}|value={one,two} exported=no ran=no|value={one,two} exported=no ran=no
an export line refuses unquoted opening braces|export S10_VALUE={one,two}|refused lineno=1 ran=no|value=two exported=yes ran=no
single quotes keep export braces as data|export S10_VALUE='\''{one,two}'\''|value={one,two} exported=yes ran=no|value={one,two} exported=yes ran=no
hash and history punctuation|S10_VALUE=#!^|value=#!^ exported=no ran=no|value=#!^ exported=no ran=no
non-ASCII text|S10_VALUE=café|value=café exported=no ran=no|value=café exported=no ran=no
literal tilde positions|S10_VALUE=a~:b~|value=a~:b~ exported=no ran=no|value=a~:b~ exported=no ran=no
an empty value|S10_VALUE=|value= exported=no ran=no|value= exported=no ran=no
comments, blank lines and indentation|# note\n\n  S10_VALUE=kept # why|value=kept exported=no ran=no|value=kept exported=no ran=no
a CRLF line ending|S10_VALUE=crlf\r|value=crlf exported=no ran=no|value=crlf<CR> exported=no ran=no
a command|touch MARK|refused lineno=1 ran=no|value=unset exported=no ran=yes
a command after an assignment|S10_VALUE=ok\ntouch MARK|refused lineno=2 ran=no|value=ok exported=no ran=yes
a bare command substitution|S10_VALUE=$(touch MARK)|refused lineno=1 ran=no|value= exported=no ran=yes
a double-quoted command substitution|S10_VALUE="$(touch MARK)"|refused lineno=1 ran=no|value= exported=no ran=yes
a backtick substitution|S10_VALUE=`touch MARK`|refused lineno=1 ran=no|value= exported=no ran=yes
a leading tilde|S10_VALUE=~|refused lineno=1 ran=no|value=HOME exported=no ran=no
a tilde after a colon|S10_VALUE=prefix:~|refused lineno=1 ran=no|value=prefix:HOME exported=no ran=no
a bare parameter expansion|S10_VALUE=$S10_FROM_PARENT|refused lineno=1 ran=no|value=parent-text exported=no ran=no
a literal dollar sign stays outside the unquoted grammar|S10_VALUE=end$|refused lineno=1 ran=no|value=end$ exported=no ran=no
arithmetic expansion|S10_VALUE=$((1+2))|refused lineno=1 ran=no|value=3 exported=no ran=no
quote removal in a bare word|S10_VALUE=a"b"|refused lineno=1 ran=no|value=ab exported=no ran=no
backslash removal|S10_VALUE=a\\b|refused lineno=1 ran=no|value=ab exported=no ran=no
a parameter expansion|S10_VALUE="${S10_FROM_PARENT}"|refused lineno=1 ran=no|value=parent-text exported=no ran=no
an assignment prefixing a command|S10_VALUE=ok touch MARK|refused lineno=1 ran=no|value=unset exported=no ran=yes
an empty assignment prefixing a command|S10_VALUE= touch MARK|refused lineno=1 ran=no|value=unset exported=no ran=yes
a comment touching the closing quote|S10_VALUE='\''v'\''#c|refused lineno=1 ran=no|value=v#c exported=no ran=no
two assignments on one export|export S10_VALUE=1 S10_OTHER=2|refused lineno=1 ran=no|value=1 exported=yes ran=no
a value over two lines|S10_VALUE='\''first\nsecond'\''|refused lineno=1 ran=no|value=first<LF>second exported=no ran=no'

s10_private() { # LIB BODY — the load's observed result
  (
    unset -v KENDEX_ENV_FILE S10_VALUE S10_OTHER
    export S10_FROM_PARENT=parent-text
    rm -f -- "${S10_MARK:?}"
    printf '[env]\nKENDEX_ENV_FILE = "chosen.env"\n' > "$PROJ10/kendex.settings.toml"
    printf '%b\n' "${2//MARK/$S10_MARK}" > "$PROJ10/chosen.env"
    # shellcheck source=/dev/null
    source "$1"
    rc=0
    kendex_load_project_env "$PROJ10" -- S10_VALUE S10_OTHER >/dev/null 2> "$PROJ10/private-err" || rc=$?
    ran=no
    [[ ! -e "$S10_MARK" ]] || ran=yes
    if [[ "$rc" -ne 0 ]]; then
      first=""
      IFS= read -r first < "$PROJ10/private-err" || :
      printf '%s ran=%s\n' "$first" "$ran"
      exit 0
    fi
    value="${S10_VALUE-unset}"
    value="${value//$'\r'/<CR>}"
    value="${value//$'\n'/<LF>}"
    exported=no
    [[ "$(declare -p S10_VALUE 2>/dev/null)" != "declare -x"* ]] || exported=yes
    printf 'value=%s exported=%s ran=%s\n' "$value" "$exported" "$ran"
  )
}

while IFS='|' read -r s10_label s10_body s10_data s10_run; do
  s10_run="${s10_run//HOME/$HOME}"
  s10_data="${s10_data/#refused /kendex-env: private-env-line file=$PROJ10/chosen.env }"
  assert_eq "$(s10_private "$LIB" "$s10_body")" "$s10_data" "scenario 10: $s10_label"
  assert_eq "$(s10_private "$RUNS_FILE_SCRIPTS/lib/kendex-env.sh" "$s10_body")" "$s10_run" \
    "control: a loader that runs the file gives $s10_label its shell meaning"
done <<<"$S10_ROWS"

# The install caller needs the path read, even when that file changes the selector.
PROJ_SELECTED="$TMP_ROOT/selected-private"
mkdir -p "$PROJ_SELECTED"
printf '[env]\nKENDEX_ENV_FILE = "selected.env"\n' > "$PROJ_SELECTED/kendex.settings.toml"
printf '%s\n' 'SECRET=selected-secret' 'KENDEX_ENV_FILE=other.env' > "$PROJ_SELECTED/selected.env"
SELECTED_SCRIPTS="$(mutant_scripts selected-path lib/kendex-env.sh)" || exit 1
mutate_file "$SELECTED_SCRIPTS/lib/kendex-env.sh" \
  '    printf -v "$_kendex_out" '\''%s'\'' "$_kendex_private_file"' \
  '    printf -v "$_kendex_out" '\''%s'\'' "$KENDEX_ENV_FILE"'
for variant in production mutant; do
  selected_lib="$LIB"
  [[ "$variant" != mutant ]] || selected_lib="$SELECTED_SCRIPTS/lib/kendex-env.sh"
  for form in bare output-variable; do
    selected_result=$(
      unset SECRET KENDEX_ENV_FILE
      source "$selected_lib"
      kendex_project_env_supports selected-private-path || exit 1
      if kendex_project_env_supports unknown-capability; then exit 1; fi
      selected_path=unchanged
      if [[ "$form" == bare ]]; then
        kendex_load_project_env "$PROJ_SELECTED" -- SECRET KENDEX_ENV_FILE
      else
        kendex_load_project_env "$PROJ_SELECTED" selected_path -- SECRET KENDEX_ENV_FILE
      fi
      printf '%s|%s\n' "$SECRET" "$selected_path"
    )
    expected_path=unchanged
    if [[ "$form" == output-variable ]]; then
      expected_path=selected.env
      [[ "$variant" != mutant ]] || expected_path=other.env
    fi
    assert_eq "$selected_result" "selected-secret|$expected_path" "$variant: $form preserves loaded values and reports the path read"
  done
done

# A private env file line that would print is refused, never run: no
# consumer that parses stdout sees its words, and each one stops on the
# loader's refusal. A result is status|stdout|first stderr line.
PROJ11="$TMP_ROOT/proj11"
mkdir -p "$PROJ11"
git -C "$PROJ11" init -q
printf '%s\n' 'echo env-file-output' 'KENDEX_STDOUT_TEST=private-value' > "$PROJ11/.env.local"
s11_record() { # NAME COMMAND... — writes NAME's result under PROJ11
  local rc=0 first="" out
  "${@:2}" > "$PROJ11/$1-out" 2> "$PROJ11/$1-err" || rc=$?
  IFS= read -r first < "$PROJ11/$1-err" || :
  out="$(cat "$PROJ11/$1-out")" || return 1
  printf '%s|%s|%s\n' "$rc" "$out" "$first" > "$PROJ11/$1"
}

for variant in production runs-file; do
  scripts="${LIB%/lib/*}"
  refusal="kendex-env: private-env-line file=$PROJ11/.env.local lineno=1"
  expected_loader="1||$refusal"
  expected_value="1||$refusal"
  if [[ "$variant" == runs-file ]]; then
    scripts="$RUNS_FILE_SCRIPTS"
    expected_loader="0||env-file-output"
    expected_value="0|private-value|env-file-output"
  fi
  (
    unset KENDEX_ENV_FILE KENDEX_STDOUT_TEST CODEX_HOME
    cd "$PROJ11"
    # shellcheck source=/dev/null
    source "$scripts/lib/kendex-env.sh"
    s11_record loader kendex_load_project_env "$PROJ11"
    s11_record value "$scripts/orch-env" KENDEX_STDOUT_TEST default
  )
  assert_eq "$(cat "$PROJ11/loader")" "$expected_loader" "$variant: loader result"
  assert_eq "$(cat "$PROJ11/value")" "$expected_value" "$variant: orch-env result"
done

# Scenario 12: a key in either project file never reaches a variable the
# loader keeps its own state in, so a value Bash evaluates as an expression
# runs nothing. A row is label|file|body|production|control|control result:
# file is settings or private, body is printf %b input with MARK the path a
# run creates, and the row runs again against the named control loader. The
# subscript names a set array, so the expression runs under set -u.
# outside-prefix keeps one settings-reader variable outside the reserved
# prefix, as the loader once kept all of them; prefix-open does not refuse
# the prefix.
OUTSIDE_PREFIX_SCRIPTS="$(mutant_scripts outside-prefix lib/kendex-env.sh)" || exit 1
mutate_file "$OUTSIDE_PREFIX_SCRIPTS/lib/kendex-env.sh" \
  '    _kendex_lineno=$((_kendex_lineno + 1))' \
  '    _kendex_lineno=$((_kendex_lineno + 1)) lineno=$((lineno + 1))'
mutate_file "$OUTSIDE_PREFIX_SCRIPTS/lib/kendex-env.sh" \
  ' _kendex_seen=" " _kendex_lineno=0' \
  ' _kendex_seen=" " _kendex_lineno=0 lineno=0'
PREFIX_OPEN_SCRIPTS="$(mutant_scripts prefix-open lib/kendex-env.sh)" || exit 1
mutate_file "$PREFIX_OPEN_SCRIPTS/lib/kendex-env.sh" \
  'kendex_key_usable() { # FILE KEY LINE — 0 = safe assignment destination; 1 + ::error otherwise' \
  'kendex_key_usable() { # FILE KEY LINE — 0 = safe assignment destination; 1 + ::error otherwise
  return 0'
S12_MARK="$TMP_ROOT/loader-variable-ran"
S12_ROWS='a settings key named like a loader counter|settings|lineno = '\''BASH_VERSINFO[$(touch MARK)]'\''\nS12_AFTER = "1"|loaded ran=no|outside-prefix|loaded ran=yes
a settings key in the reserved prefix|settings|_kendex_lineno = '\''BASH_VERSINFO[$(touch MARK)]'\''\nS12_AFTER = "1"|reserved kendex.settings.toml _kendex_lineno ran=no|prefix-open|loaded ran=yes
a private key in the reserved prefix|private|_kendex_parent_env_names='\''a[$(touch MARK)]'\''|reserved .env.local _kendex_parent_env_names ran=no|prefix-open|loaded ran=no'

s12_load() { # LIB PROJECT FILE BODY — the load's observed result
  (
    unset -v KENDEX_ENV_FILE
    rm -f -- "${S12_MARK:?}"
    mkdir "$2"
    if [[ "$3" == settings ]]; then
      printf '[env]\n%b\n' "${4//MARK/$S12_MARK}" > "$2/kendex.settings.toml"
    else
      printf '%b\n' "${4//MARK/$S12_MARK}" > "$2/.env.local"
    fi
    # shellcheck source=/dev/null
    source "$1"
    rc=0
    kendex_load_project_env "$2" -- lineno _kendex_lineno _kendex_parent_env_names S12_AFTER \
      >/dev/null 2> "$2.err" || rc=$?
    ran=no
    [[ ! -e "$S12_MARK" ]] || ran=yes
    if [[ "$rc" -ne 0 ]]; then
      first=""
      IFS= read -r first < "$2.err" || :
      printf '%s ran=%s\n' "$first" "$ran"
    else
      printf 'loaded ran=%s\n' "$ran"
    fi
  )
}

s12_row=0
while IFS='|' read -r s12_label s12_file s12_body s12_want s12_control s12_control_want; do
  s12_row=$((s12_row + 1))
  s12_project="$TMP_ROOT/proj12-$s12_row"
  if [[ "$s12_want" == reserved\ * ]]; then
    read -r _ s12_where s12_key s12_ran <<<"$s12_want"
    s12_want="kendex-env: reserved-key file=$s12_project/$s12_where key=$s12_key $s12_ran"
  fi
  case "$s12_control" in
    outside-prefix) s12_control_lib="$OUTSIDE_PREFIX_SCRIPTS/lib/kendex-env.sh" ;;
    prefix-open) s12_control_lib="$PREFIX_OPEN_SCRIPTS/lib/kendex-env.sh" ;;
    *) fail "scenario 12: $s12_label names a control" "control=$s12_control"; continue ;;
  esac
  assert_eq "$(s12_load "$LIB" "$s12_project" "$s12_file" "$s12_body")" "$s12_want" "scenario 12: $s12_label"
  assert_eq "$(s12_load "$s12_control_lib" "$s12_project-control" "$s12_file" "$s12_body")" "$s12_control_want" \
    "control: the $s12_control loader gives $s12_label its old meaning"
done <<<"$S12_ROWS"

# Scenario 13: destination attributes cannot give literal settings values
# arithmetic or indirect assignment semantics. The control removes only
# the attribute check, retaining the same parser and entry points.
ATTRIBUTES_OPEN_SCRIPTS="$(mutant_scripts attributes-open lib/kendex-env.sh)" || exit 1
mutate_file "$ATTRIBUTES_OPEN_SCRIPTS/lib/kendex-env.sh" \
  '    if [[ "$_kendex_attributes" == *[iaAn]* ]]; then' \
  '    if false; then'
S13_MARK="$TMP_ROOT/attribute-value-ran"
# Probe an optional declare attribute through data: older Bash versions
# parse the same command and refuse the unsupported option in the probe.
s13_reference_attribute=-n
S13_ROWS='private|RANDOM|builtin|refused|ran=yes
private|OPTIND|builtin|refused|ran=yes
settings|RANDOM|builtin|refused|ran=yes
settings|OPTIND|builtin|refused|ran=yes
standalone|OPTIND|builtin|refused|ran=yes
private|S13_INTEGER|integer|refused|ran=yes
settings|S13_INTEGER|integer|refused|ran=yes
private|S13_ARRAY|array|refused|ran=no
settings|S13_ARRAY|array|refused|ran=no
private|S13_REFERENCE|reference|refused|ran=no
settings|S13_REFERENCE|reference|refused|ran=no
private|S13_SCALAR|scalar|loaded|ran=no
settings|S13_SCALAR|scalar|loaded|ran=no
private|S13_INTEGER|parent|loaded|ran=no
settings|S13_INTEGER|parent|loaded|ran=no'
s13_load() { # LIB PROJECT FILE KEY ATTRIBUTES
  (
    unset -v KENDEX_ENV_FILE
    rm -f -- "${S13_MARK:?}"
    mkdir "$2"
    case "$5" in
      integer) declare -i S13_INTEGER=0 ;;
      array) declare -a S13_ARRAY=(original) ;;
      reference) declare "$s13_reference_attribute" S13_REFERENCE=S13_TARGET; S13_TARGET=original ;;
      scalar) S13_SCALAR=original ;;
      parent) declare -ix S13_INTEGER=23 ;;
    esac
    payload='BASH_VERSINFO[$(touch MARK)]'
    payload="${payload//MARK/$S13_MARK}"
    file="$2/.env.local" line=1
    if [[ "$3" == settings ]]; then
      file="$2/kendex.settings.toml" line=2
      printf '[env]\n%s = '\''%s'\''\n' "$4" "$payload" > "$file"
    else
      printf '%s='\''%s'\''\n' "$4" "$payload" > "$file"
    fi
    source "$1"
    rc=0
    if [[ "$3" == standalone ]]; then
      kendex_source_env_file "$file" -- "$4" >"$2.out" 2>"$2.err" || rc=$?
    else
      kendex_load_project_env "$2" -- "$4" >"$2.out" 2>"$2.err" || rc=$?
    fi
    ran=no
    [[ ! -e "$S13_MARK" ]] || ran=yes
    if [[ "$rc" -ne 0 ]]; then
      first=""
      IFS= read -r first < "$2.err" || :
      printf '%s ran=%s\n' "$first" "$ran"
    else
      case "$5" in
        scalar) [[ "$S13_SCALAR" == "$payload" ]] || exit 1 ;;
        reference) [[ "$S13_TARGET" == "$payload" ]] || exit 1 ;;
        array) [[ "${S13_ARRAY[0]}" == "$payload" ]] || exit 1 ;;
        parent) [[ "$S13_INTEGER" == 23 ]] || exit 1 ;;
      esac
      printf 'loaded ran=%s\n' "$ran"
    fi
  )
}
s13_row=0
while IFS='|' read -r s13_file s13_key s13_attributes s13_result s13_control; do
  if [[ "$s13_attributes" == reference ]] &&
     ! (declare "$s13_reference_attribute" S13_REFERENCE=S13_TARGET) 2>/dev/null; then
    continue # Bash 3.2 has no name-reference attribute.
  fi
  s13_row=$((s13_row + 1))
  s13_project="$TMP_ROOT/proj13-$s13_row"
  s13_want='loaded ran=no'
  if [[ "$s13_result" == refused ]]; then
    s13_where=.env.local s13_line=1
    [[ "$s13_file" != settings ]] || { s13_where=kendex.settings.toml; s13_line=2; }
    s13_want="kendex-env: destination-attributes file=$s13_project/$s13_where lineno=$s13_line key=$s13_key ran=no"
  fi
  assert_eq "$(s13_load "$LIB" "$s13_project" "$s13_file" "$s13_key" "$s13_attributes")" "$s13_want" \
    "scenario 13: $s13_file $s13_key $s13_attributes"
  assert_eq "$(s13_load "$ATTRIBUTES_OPEN_SCRIPTS/lib/kendex-env.sh" "$s13_project-control" "$s13_file" "$s13_key" "$s13_attributes")" "loaded $s13_control" \
    "control: $s13_file $s13_key $s13_attributes retains assignment semantics"
done <<<"$S13_ROWS"

# Scenario 14: a load that names no key assigns nothing, and a load that
# names keys assigns those alone, so a name Bash acts on when it holds a
# value is never assigned. PS4 is expanded at every traced command: each row
# turns tracing on in the loader's own caller before the loader runs, with
# the value in the form it was reported in and descriptor 9 opened on a file
# of the row's own. The last row asks for a key holding that value: the trace
# prints it as text and the key holds it as text. A row is
# label|file|names|body|result|control result: names `-` is a load that
# names none, and a row with a control result runs again against the
# prefix-open loader with its asked-key test opened too, which assigns every
# key as a load that named none did before.
mutate_file "$PREFIX_OPEN_SCRIPTS/lib/kendex-env.sh" \
  'kendex_asked() { # KEY — 0 = the running reader assigns KEY' \
  'kendex_asked() { # KEY — 0 = the running reader assigns KEY
  return 0'
S14_FD9="$TMP_ROOT/s14-fd9"
S14_ROWS='PS4 in the settings file, a load that names no key|settings|-|PS4 = '\''$(printf injected >&9)'\''|rc=0 ps4=default asked=unset fd9=empty|rc=0 ps4=planted asked=unset fd9=written
PS4 in the private file, a load that names no key|private|-|PS4='\''$(printf injected >&9)'\''|rc=0 ps4=default asked=unset fd9=empty|rc=0 ps4=planted asked=unset fd9=written
PS4 in the settings file, a load that names another key|settings|S14_ASKED|PS4 = '\''$(printf injected >&9)'\''\nS14_ASKED = "asked"|rc=0 ps4=default asked=asked fd9=empty|-
PS4 in the private file, a load that names another key|private|S14_ASKED|PS4='\''$(printf injected >&9)'\''\nS14_ASKED=asked|rc=0 ps4=default asked=asked fd9=empty|-
an asked key holds the reported value as text under tracing|private|S14_ASKED|S14_ASKED='\''$(printf injected >&9)'\''|rc=0 ps4=default asked=$(printf injected >&9) fd9=empty|-'
s14_load() { # LIB PROJECT FILE NAMES BODY — the load's observed result
  (
    unset -v KENDEX_ENV_FILE S14_ASKED
    : > "$S14_FD9"
    mkdir "$2"
    if [[ "$3" == settings ]]; then
      printf '[env]\n%b\n' "$5" > "$2/kendex.settings.toml"
    else
      printf '%b\n' "$5" > "$2/.env.local"
    fi
    # shellcheck source=/dev/null
    source "$1"
    exec 9> "$S14_FD9"
    rc=0
    {
      set -x
      if [[ "$4" == - ]]; then
        kendex_load_project_env "$2" || rc=$?
      else
        kendex_load_project_env "$2" -- "$4" || rc=$?
      fi
      : traced
      set +x
    } 2> "$2.trace"
    exec 9>&-
    ps4=default
    [[ "$PS4" == "+ " ]] || ps4=planted
    written=empty
    [[ ! -s "$S14_FD9" ]] || written=written
    printf 'rc=%s ps4=%s asked=%s fd9=%s\n' "$rc" "$ps4" "${S14_ASKED-unset}" "$written"
  )
}
s14_row=0
while IFS='|' read -r s14_label s14_file s14_names s14_body s14_want s14_control_want; do
  s14_row=$((s14_row + 1))
  assert_eq "$(s14_load "$LIB" "$TMP_ROOT/proj14-$s14_row" "$s14_file" "$s14_names" "$s14_body")" "$s14_want" \
    "scenario 14: $s14_label"
  [[ "$s14_control_want" != - ]] || continue
  assert_eq "$(s14_load "$PREFIX_OPEN_SCRIPTS/lib/kendex-env.sh" "$TMP_ROOT/proj14-$s14_row-control" "$s14_file" "$s14_names" "$s14_body")" \
    "$s14_control_want" "control: the prefix-open loader assigns $s14_label"
done <<<"$S14_ROWS"

# Scenario 15: a named load judges the lines of the keys it asks for. A
# private line of a key nobody asked for is passed over unread, whatever its
# value; a line with no assignment shape refuses the file for every caller;
# the settings files' grammar is judged whole. A row is
# label|file|names|body|result: names `-` is a load that names none.
JUDGEMENT_FIRST_SCRIPTS="$(mutant_scripts judgement-first lib/kendex-env.sh)" || exit 1
mutate_file "$JUDGEMENT_FIRST_SCRIPTS/lib/kendex-env.sh" \
  '      kendex_asked "$_kendex_env_key" || continue
      kendex_env_line_value _kendex_env_value "${BASH_REMATCH[2]}" "$_kendex_env_form" || _kendex_env_key=""' \
  '      kendex_env_line_value _kendex_env_value "${BASH_REMATCH[2]}" "$_kendex_env_form" || _kendex_env_key=""
      [[ -z "$_kendex_env_key" ]] || kendex_asked "$_kendex_env_key" || continue'
S15_MARK="$TMP_ROOT/judgement-ran"
S15_ROWS='an unasked private value out of the grammar|private|S15_ASKED|S15_OTHER=$(touch MARK)\nS15_ASKED=asked|loaded asked=asked other=unset ran=no
an unasked private value in the grammar|private|S15_ASKED|S15_OTHER=other\nS15_ASKED=asked|loaded asked=asked other=unset ran=no
a private line with no assignment shape|private|S15_ASKED|this is ( not shell\nS15_ASKED=asked|refused .env.local 1 ran=no
an asked private value out of the grammar|private|S15_ASKED|S15_ASKED=$(touch MARK)|refused .env.local 1 ran=no
a load that names no key|private|-|S15_OTHER=$(touch MARK)\nS15_ASKED=asked|loaded asked=unset other=unset ran=no
an unasked settings key|settings|S15_ASKED|S15_OTHER = "other"\nS15_ASKED = "asked"|loaded asked=asked other=unset ran=no
an unasked settings value out of the grammar|settings|S15_ASKED|S15_OTHER = bare\nS15_ASKED = "asked"|syntax kendex.settings.toml S15_OTHER ran=no'
s15_load() { # LIB PROJECT FILE NAMES BODY — the load's observed result
  (
    unset -v KENDEX_ENV_FILE S15_ASKED S15_OTHER
    rm -f -- "${S15_MARK:?}"
    mkdir "$2"
    if [[ "$3" == settings ]]; then
      printf '[env]\n%b\n' "${5//MARK/$S15_MARK}" > "$2/kendex.settings.toml"
    else
      printf '%b\n' "${5//MARK/$S15_MARK}" > "$2/.env.local"
    fi
    # shellcheck source=/dev/null
    source "$1"
    rc=0
    if [[ "$4" == - ]]; then
      kendex_load_project_env "$2" >/dev/null 2> "$2.err" || rc=$?
    else
      kendex_load_project_env "$2" -- "$4" >/dev/null 2> "$2.err" || rc=$?
    fi
    ran=no
    [[ ! -e "$S15_MARK" ]] || ran=yes
    if [[ "$rc" -ne 0 ]]; then
      first=""
      IFS= read -r first < "$2.err" || :
      printf '%s ran=%s\n' "$first" "$ran"
    else
      printf 'loaded asked=%s other=%s ran=%s\n' "${S15_ASKED-unset}" "${S15_OTHER-unset}" "$ran"
    fi
  )
}
s15_row=0
while IFS='|' read -r s15_label s15_file s15_names s15_body s15_want; do
  s15_row=$((s15_row + 1))
  s15_project="$TMP_ROOT/proj15-$s15_row"
  case "$s15_want" in
    refused\ *)
      read -r _ s15_where s15_line s15_ran <<<"$s15_want"
      s15_want="kendex-env: private-env-line file=$s15_project/$s15_where lineno=$s15_line $s15_ran"
      ;;
    syntax\ *)
      read -r _ s15_where s15_key s15_ran <<<"$s15_want"
      s15_want="kendex-env: value-syntax file=$s15_project/$s15_where key=$s15_key $s15_ran"
      ;;
  esac
  assert_eq "$(s15_load "$LIB" "$s15_project" "$s15_file" "$s15_names" "$s15_body")" "$s15_want" "scenario 15: $s15_label"
  if [[ "$s15_row" -eq 1 ]]; then
    assert_eq "$(s15_load "$JUDGEMENT_FIRST_SCRIPTS/lib/kendex-env.sh" "$s15_project-control" "$s15_file" "$s15_names" "$s15_body")" \
      "kendex-env: private-env-line file=$s15_project-control/.env.local lineno=1 ran=no" \
      "control: a loader that judges before it asks refuses the project's own line"
  fi
done <<<"$S15_ROWS"

echo
# Prefix probes and physical path checks retain the loader's output and cwd.
PREFIX_SCRIPTS="$(mutant_scripts startup-prefix lib/kendex-env.sh)" || exit 1
mutate_file "$PREFIX_SCRIPTS/lib/kendex-env.sh" \
  '[[ "$_kendex_prefix" == $'\''\xEF\xBB\xBF'\'' ]]' \
  '[[ "$_kendex_prefix" == prefix-control-disabled ]]'
CWD_SCRIPTS="$(mutant_scripts startup-cwd lib/kendex-env.sh)" || exit 1
mutate_file "$CWD_SCRIPTS/lib/kendex-env.sh" \
  '    _kendex_at="$PWD"
    cd -- "$_kendex_cwd" >/dev/null || return 1' \
  '    _kendex_at="$PWD"
    :'

prefix_load() { # LIB PROJECT
  (
    unset KENDEX_ENV_FILE
    source "$1"
    prefix_cwd="$PWD"
    prefix_selected=unset
    prefix_rc=0
    kendex_load_project_env "$2" prefix_selected >"$2/out" 2>"$2/err" || prefix_rc=$?
    prefix_key=""
    IFS= read -r prefix_key <"$2/err" || :
    prefix_position=kept
    [[ "$PWD" == "$prefix_cwd" ]] || prefix_position=moved
    printf '%s|%s|%s|%s\n' "$prefix_rc" "$prefix_key" "$prefix_position" "$prefix_selected"
  )
}

PREFIX_ROWS='empty|kendex.settings.toml|empty|0
short|kendex.settings.toml|short|0
nul|kendex.settings.toml|nul|0
partial-bom|kendex.settings.toml|partial-bom|0
settings|kendex.settings.toml|settings|0
root-bom|kendex.settings.toml|bom|1
nested-bom|.kendex/settings.toml|bom|1
private-bom|.env.local|bom|1
absent|absent|absent|0'
for half in before after; do
  for repeat in 1 2 3 4 5; do
    while IFS='|' read -r prefix_name prefix_file prefix_content prefix_rc; do
      prefix_root="$TMP_ROOT/prefix-$half-$repeat-$prefix_name"
      mkdir -p "$prefix_root/.kendex"
      case "$prefix_content" in
        empty) : >"$prefix_root/$prefix_file" ;;
        short) printf '#' >"$prefix_root/$prefix_file" ;;
        nul) printf '\000\357\273\277# private or shared settings\n' >"$prefix_root/$prefix_file" ;;
        partial-bom) printf '\357\273' >"$prefix_root/$prefix_file" ;;
        settings) printf '[env]\nPREFIX_LOCAL = "loaded"\n' >"$prefix_root/$prefix_file" ;;
        bom) printf '\357\273\277# private or shared settings\n' >"$prefix_root/$prefix_file" ;;
        absent) ;;
      esac
      prefix_expected='0||kept|.env.local'
      [[ "$prefix_rc" != 1 ]] || prefix_expected="1|kendex-env: byte-order-mark arg1=$prefix_root/$prefix_file|kept|unset"
      assert_eq "$(prefix_load "$LIB" "$prefix_root")" "$prefix_expected" \
        "$half control: $prefix_name preserves prefix and cwd behavior ($repeat)"
    done <<<"$PREFIX_ROWS"
  done
  if [[ "$half" == before ]]; then
    prefix_root="$TMP_ROOT/prefix-before-1-root-bom"
    assert_eq "$(prefix_load "$PREFIX_SCRIPTS/lib/kendex-env.sh" "$prefix_root")" '0||kept|.env.local' \
      'control: the prefix rows reject a loader that accepts a byte-order mark'
    prefix_root="$TMP_ROOT/prefix-before-1-absent"
    assert_eq "$(prefix_load "$CWD_SCRIPTS/lib/kendex-env.sh" "$prefix_root")" '0||moved|.env.local' \
      'control: the cwd rows reject a physical path check that leaves the caller directory'
  fi
done

printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
