#!/usr/bin/env bash
# Pins for lib/settings.sh's gg_setting contract: explicit env > .env.local
# > .kendex/settings.toml > kendex.settings.toml > built-in default, with
# `.env` read by nothing, only the [env] table consulted, the contract value
# grammar (single-line basic with no `"` or `\`, or literal with no apostrophe) enforced loudly over
# the whole table, a malformed lower source failing under a higher override,
# and a source skipped only when it is ABSENT: a directory, a dangling or
# cyclic symlink, or an unreadable file at a source path is a loud refusal,
# never a silent fall-through to the next layer. One table: a world builds
# the directory, the key resolves under ENVS, and a row pins the exit
# status with the value printed and every error line. Every row resolves
# twice, alone and after gg_settings_load, which must change no answer. The
# staged-index
# resolution of a tracked source is index-reads.test.sh's and
# commit-msg-settings.test.sh's.
set -euo pipefail

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SKILL_DIR="$(cd "$TEST_DIR/.." && pwd)"
SETTINGS="$SKILL_DIR/scripts/lib/settings.sh"
# shellcheck source=lib/harness.bash
. "$TEST_DIR/lib/harness.bash"

PASS=0
FAIL=0
assert_eq() { # LABEL EXPECT ACTUAL
  if [ "$2" = "$3" ]; then
    PASS=$((PASS + 1))
    printf '  ok    %s\n' "$1"
  else
    FAIL=$((FAIL + 1))
    printf '  FAIL  %s\n        want: %s\n        got:  %s\n' "$1" "$2" "$3"
  fi
}

# One line for a resolution in the row's world: the exit status, the value
# printed, and every error line joined by ';'. The key and the settings-file
# override are unset first, so only ENVS (comma-separated assignments)
# reach the resolver. MODE `load` parses the sources before the read. Other
# named modes observe the source or trace contract. A shell snippet runs
# between the load and lookup.
K=COMMIT_GUARDS_TP
R=""
resolve() { # ENVS [KEY [MODE]]
  local envs=() rc=0 out="" err=""
  [ -z "$1" ] || IFS=',' read -ra envs <<<"$1"
  out="$(cd "$R" && { unset "$K" COMMIT_GUARDS_SETTINGS_FILE GG_SETTINGS_FROM_INDEX GG_SETTINGS_INDEX_DIR 2>/dev/null; env ${envs[@]+"${envs[@]}"} "$BASH" -c '
    set -euo pipefail
    source "$0"
    case "${2:-}" in
      "") ;;
      count-sources)
        eval "counted_$(declare -f gg_settings_source)"
        gg_settings_source() {
          printf "%s\n" "$1" >> source-probes
          counted_gg_settings_source "$@"
        }
        ;;
      count-tables)
        awk() {
          case "${2:-}" in src=*) printf "%s\n" "$2" >> table-parses ;; esac
          command awk "$@"
        }
        gg_settings_load
        gg_setting COMMIT_GUARDS_OTHER dflt
        printf " "
        ;;
      trace-load | trace-warm)
        trace_state() { case $- in *x*) printf on ;; *) printf off ;; esac; }
        if [ "$2" = trace-warm ]; then gg_settings_load; fi
        PS4="+settings-test: "; set -x
        status=0
        if [ "$2" = trace-load ]; then
          gg_settings_load || status=$?
          printf "load=%s trace=" "$status"; trace_state
          [ "$status" -eq 0 ] || exit "$status"
          printf " "
        fi
        gg_setting "$1" dflt || status=$?
        printf " lookup-trace="; trace_state
        exit "$status"
        ;;
      load) gg_settings_load 2>/dev/null || : ;;
      *) gg_settings_load; eval "$2" ;;
    esac
    gg_setting "$1" dflt
  ' "$SETTINGS" "${2:-$K}" "${3:-}" 2>"$TMP/err"; })" || rc=$?
  # bash names the resolver's own path and line when a redirect inside it is
  # refused; the path and the line number are not the row's to pin.
  err="$(LC_ALL=C awk '/^commit-guards: [a-z-]+=/ { print }' "$TMP/err" | LC_ALL=C paste -sd ';' -)"
  printf 'rc=%s value=%s%s' "$rc" "$out" "${err:+ err=$err}"
}

# World vocabulary: a fresh directory per row, a name used twice refused.
world() { # NAME
  R="$TMP/$1"
  [ ! -e "$R" ] || { echo "harness: world $1 already exists" >&2; exit 2; }
  mkdir -p "$R/.kendex"
}
put() { printf '%b' "$2" >"$R/$1"; } # PATH CONTENT (printf %b)
root() { world "$1"; put kendex.settings.toml '[env]\nCOMMIT_GUARDS_TP = "root"\n'; } # NAME — the root file says root
fx_nested() { root "$1"; put .kendex/settings.toml '[env]\nCOMMIT_GUARDS_TP = "nested"\n'; } # NAME
fx_dotenv() { fx_nested "$1"; put .env.local 'COMMIT_GUARDS_TP=dotenv\n'; } # NAME
fx_dotenv_only() { world dotenv-only; put .env 'COMMIT_GUARDS_TP=from-dotenv\n'; }
toml() { world "$1"; shift; put kendex.settings.toml "$*"; } # NAME CONTENT... — the root file holds CONTENT, the fixture column's words rejoined
fx_backslash() { world backslash; printf '[env]\nCOMMIT_GUARDS_TP = "a\\b"\n' >"$R/kendex.settings.toml"; }
fx_bom() { world bom; printf '\357\273\277[env]\nCOMMIT_GUARDS_TP = "hidden"\n' >"$R/kendex.settings.toml"; }
fx_nul() { world nul; printf '[env]\nCOMMIT_GUARDS_\000TP = "a"b"\n' >"$R/kendex.settings.toml"; }
fx_dir_settings() { root dir-settings; mkdir -p "$R/nonregular.dir"; }
fx_dangling() { root dangling; ln -s missing.toml "$R/dangling.settings.toml"; }
fx_cyclic() { root cyclic; ln -s cycle-b.settings.toml "$R/cycle-a.settings.toml"; ln -s cycle-a.settings.toml "$R/cycle-b.settings.toml"; }
fx_resolving() { root resolving; put link-target.settings.toml '[env]\nCOMMIT_GUARDS_TP = "linked"\n'; ln -s link-target.settings.toml "$R/link.settings.toml"; }
fx_env_dir() { root "$1"; mkdir -p "$R/.env.local"; } # NAME
fx_env_linked() { root env-linked; put target.env 'COMMIT_GUARDS_TP=linked\n'; ln -s target.env "$R/.env.local"; }
fx_nested_linked() { root nested-linked; put target.toml '[env]\nCOMMIT_GUARDS_TP = "linked"\n'; ln -s ../target.toml "$R/.kendex/settings.toml"; }
fx_env_bom() { root env-bom; put .env.local '\0357\0273\0277COMMIT_GUARDS_TP=hidden\n'; }
fx_env_dangling() { root env-dangling; ln -s missing.env "$R/.env.local"; }
dotenv() { root "$1"; shift; put .env.local "$*\n"; } # NAME LINE... — .env.local holds the rejoined words
fx_nested_dup() { root nested-dup; put .kendex/settings.toml '[env]\nCOMMIT_GUARDS_TP = "a"\nCOMMIT_GUARDS_TP = "b"\n'; }
# Bash drops the NUL byte that kept awk from reading the key. An awk that ends
# the line at that byte hands over no assignment.
NUL_WANT='rc=1 value= err=commit-guards: settings-string=kendex.settings.toml:COMMIT_GUARDS_TP'
[ "$(printf 'a\000b\n' | awk '{ print }' | wc -c)" -eq 4 ] || NUL_WANT='rc=0 value=dflt'
ERR_DUP='commit-guards: settings-duplicate=.kendex/settings.toml:COMMIT_GUARDS_TP'

run_rows() { # label | world | envs | expect
  local row label fx envs expect words
  for row in "$@"; do
    IFS='|' read -r label fx envs expect <<<"$row"
    R=""
    read -ra words <<<"$fx"
    "${words[@]}"
    assert_eq "$label" "$expect" "$(resolve "$envs")"
    assert_eq "$label, sources loaded" "$expect" "$(resolve "$envs" "$K" load)"
  done
}

root counted-fallback
put .kendex/settings.toml '[env]\nUNRELATED = "nested"\n'
put .env.local 'UNRELATED=dotenv\n'
result="$(resolve '' "$K" count-sources)"
sources="$(LC_ALL=C sort "$R/source-probes")"
assert_eq "the default fallback resolves each source once and takes the root value" \
  $'rc=0 value=root\n.env.local\n.kendex/settings.toml\nkendex.settings.toml' "$result"$'\n'"$sources"

# Two keys after one load: each present file is parsed once.
root counted-load
put .kendex/settings.toml '[env]\nCOMMIT_GUARDS_OTHER = "nested"\n'
result="$(resolve '' "$K" count-tables)"
tables="$(cat -- "$R/table-parses")"
assert_eq "one load answers two keys from one parse of each file" \
  $'rc=0 value=nested root\nsrc=.kendex/settings.toml\nsrc=kendex.settings.toml' "$result"$'\n'"$tables"

trace_visibility() { # TEXT — report presence without replaying the trace
  local status=0
  LC_ALL=C grep -F -- "$1" "$TMP/err" >/dev/null || status=$?
  case "$status" in 0) printf present ;; 1) printf absent ;; *) printf unreadable ;; esac
}

trace_rows() {
  local layer mode expected answer dummy=unrelated-fixture-value-6731
  for layer in dotenv toml; do
    world "traced-$layer"
    case "$layer" in
      dotenv) printf 'COMMIT_GUARDS_OTHER=%s\nCOMMIT_GUARDS_TP=wanted\n' "$dummy" >"$R/.env.local" ;;
      toml) printf '[env]\nCOMMIT_GUARDS_OTHER = "%s"\nCOMMIT_GUARDS_TP = "wanted"\n' "$dummy" >"$R/kendex.settings.toml" ;;
    esac
    for mode in trace-load trace-warm; do
      expected='rc=0 value='
      [ "$mode" != trace-load ] || expected="$expected"'load=0 trace=on '
      answer=$(resolve '' "$K" "$mode")
      assert_eq "$layer $mode: value and trace state" "${expected}wanted lookup-trace=on" "$answer"
      assert_eq "$layer $mode: unrelated value stays out of the trace" absent "$(trace_visibility "$dummy")"
      assert_eq "$layer $mode: trace switch stays out of stderr" absent "$(trace_visibility 'settings-test: set +x')"
    done
  done
  fx_env_dir traced-load-error
  assert_eq 'failed load preserves keyed diagnostic and tracing' \
    'rc=1 value=load=1 trace=on err=commit-guards: settings-regular=.env.local' "$(resolve '' "$K" trace-load)"
  dotenv traced-lookup-error 'COMMIT_GUARDS_TP="wanted"suffix'
  assert_eq 'failed lookup preserves keyed diagnostic and tracing' \
    'rc=1 value= lookup-trace=on err=commit-guards: settings-dotenv=.env.local:COMMIT_GUARDS_TP' "$(resolve '' "$K" trace-warm)"
}
trace_rows

echo "=== loaded sources answer in their own directory and process alone ==="
root loaded-elsewhere
mkdir "$R/other"
assert_eq "sources loaded in one directory never answer in another" "rc=0 value=dflt" "$(resolve '' "$K" 'cd other')"
assert_eq "a settings file named after the load answers in place of the loaded ones" "rc=0 value=dflt" \
  "$(resolve '' "$K" 'COMMIT_GUARDS_SETTINGS_FILE=absent.settings.toml')"
assert_eq "an inherited variable never answers as loaded sources" "rc=0 value=root" \
  "$(export GG_SETTINGS_LOADED="$R"$'\n\n0\n'; resolve '')"

echo "=== the resolution ladder, one layer at a time; .env is read by nothing ==="
run_rows \
  "no source configured: the built-in default answers|world bare||rc=0 value=dflt" \
  "kendex.settings.toml supplies the value|root root||rc=0 value=root" \
  ".kendex/settings.toml beats kendex.settings.toml|fx_nested nested||rc=0 value=nested" \
  ".env.local beats both settings files|fx_dotenv dotenv||rc=0 value=dotenv" \
  "the explicit environment beats every project file|fx_dotenv explicit|COMMIT_GUARDS_TP=explicit|rc=0 value=explicit" \
  "a SET-but-empty environment value still wins: explicitly empty|fx_dotenv explicit-empty|COMMIT_GUARDS_TP=|rc=0 value=" \
  "a .env assignment is read by nothing and the default answers|fx_dotenv_only||rc=0 value=dflt"

echo "=== only the [env] table is read, and it is validated whole ==="
run_rows \
  "an assignment ABOVE the [env] header is ignored|toml above COMMIT_GUARDS_TP = \"top\"\n[env]\nCOMMIT_GUARDS_OTHER = \"x\"\n||rc=0 value=dflt" \
  "an assignment under an UNRELATED table is ignored|toml unrelated-table [notes]\nCOMMIT_GUARDS_TP = \"elsewhere\"\n||rc=0 value=dflt" \
  "control: the same assignment inside [env] resolves|toml in-env [env]\nCOMMIT_GUARDS_TP = \"in-env\"\n||rc=0 value=in-env" \
  "a trailing comment is dropped from the decoded value, a quote inside it included|toml comment [env]\nCOMMIT_GUARDS_TP = \"kept\" # a \"quoted\" comment\n||rc=0 value=kept" \
  "a key assigned twice inside [env] is a config error naming the key, in the nested file under a good root file|fx_nested_dup||rc=1 value= err=$ERR_DUP" \
  "a backslash in the value is a config error, never decoded|fx_backslash||rc=1 value= err=commit-guards: settings-string=kendex.settings.toml:2:COMMIT_GUARDS_TP" \
  "a NUL byte in a key never lets a value in another shape answer|fx_nul||$NUL_WANT" \
  "a commented [env] header is a config error naming its line, not an invisible table|toml header [env] # comment\nCOMMIT_GUARDS_TP = \"hidden\"\n||rc=1 value= err=commit-guards: settings-header=kendex.settings.toml:1" \
  "a leading byte-order mark is a config error, not a misread first line|fx_bom||rc=1 value= err=commit-guards: settings-bom=kendex.settings.toml" \
  "an unrelated non-contract assignment fails the read|toml unrelated-bare [env]\nUNRELATED = bare\nCOMMIT_GUARDS_TP = \"v\"\n||rc=1 value= err=commit-guards: settings-string=kendex.settings.toml:2:UNRELATED" \
  "an inner double quote in an unrelated value fails the read naming its file, line and key|toml unrelated-quote [env]\nCOMMIT_GUARDS_TP = \"v\"\nUNRELATED = \"a\"b\"\n||rc=1 value= err=commit-guards: settings-string=kendex.settings.toml:3:UNRELATED" \
  "an unrelated duplicated key fails the read|toml unrelated-dup [env]\nUNRELATED = \"a\"\nUNRELATED = \"b\"\nCOMMIT_GUARDS_TP = \"v\"\n||rc=1 value= err=commit-guards: settings-duplicate=kendex.settings.toml:UNRELATED" \
  "an exported value does not mask a malformed settings file|toml masked-dup [env]\nDUP = \"a\"\nDUP = \"b\"\n|COMMIT_GUARDS_TP=explicit|rc=1 value= err=commit-guards: settings-duplicate=kendex.settings.toml:DUP" \
  "an exported value does not mask a DIRECTORY at .env.local|fx_env_dir env-dir-masked|COMMIT_GUARDS_TP=explicit|rc=1 value= err=commit-guards: settings-regular=.env.local"

echo "=== a source is skipped only when it is ABSENT; the overrides that force defaults ==="
run_rows \
  "a SET-but-EMPTY COMMIT_GUARDS_SETTINGS_FILE is unset and reads the default sources|root empty-override|COMMIT_GUARDS_SETTINGS_FILE=|rc=0 value=root" \
  "COMMIT_GUARDS_SETTINGS_FILE=/dev/null forces the built-in default past every source|fx_dotenv devnull|COMMIT_GUARDS_SETTINGS_FILE=/dev/null|rc=0 value=dflt" \
  "an ABSENT explicit settings file falls back to the built-in default|root absent-explicit|COMMIT_GUARDS_SETTINGS_FILE=absent.settings.toml|rc=0 value=dflt" \
  "a DIRECTORY at the settings path is a config error, not a silent default|fx_dir_settings|COMMIT_GUARDS_SETTINGS_FILE=nonregular.dir|rc=1 value= err=commit-guards: settings-regular=nonregular.dir" \
  "a DANGLING symlink at the settings path is a config error|fx_dangling|COMMIT_GUARDS_SETTINGS_FILE=dangling.settings.toml|rc=1 value= err=commit-guards: settings-symlink=dangling.settings.toml" \
  "a CYCLIC symlink at the settings path is a config error|fx_cyclic|COMMIT_GUARDS_SETTINGS_FILE=cycle-a.settings.toml|rc=1 value= err=commit-guards: settings-symlink=cycle-a.settings.toml" \
  "control: a RESOLVING symlink reads its target|fx_resolving|COMMIT_GUARDS_SETTINGS_FILE=link.settings.toml|rc=0 value=linked" \
  "a DIRECTORY at .env.local is a config error where the settings file would have answered|fx_env_dir env-dir||rc=1 value= err=commit-guards: settings-regular=.env.local" \
  "a RESOLVING .env.local symlink reads its target|fx_env_linked||rc=0 value=linked" \
  "a RESOLVING .kendex/settings.toml symlink reads its target|fx_nested_linked||rc=0 value=linked" \
  "a DANGLING .env.local symlink is a config error, not a silent skip|fx_env_dangling||rc=1 value= err=commit-guards: settings-symlink=.env.local" \
  "control: with .env.local absent the settings file answers|root env-absent||rc=0 value=root"

echo "=== the .env.local grammar: last assignment wins, quotes stripped, a comment after the closing quote dropped ==="
run_rows \
  "an export prefix is accepted|dotenv env-export export COMMIT_GUARDS_TP=exported||rc=0 value=exported" \
  "the LAST matching assignment wins|dotenv env-last COMMIT_GUARDS_TP=first\nCOMMIT_GUARDS_TP=last||rc=0 value=last" \
  "double quotes are stripped and a comment after the closing quote dropped|dotenv env-dq COMMIT_GUARDS_TP=\"quoted value\" # comment||rc=0 value=quoted value" \
  "single quotes are stripped|dotenv env-sq COMMIT_GUARDS_TP='single'||rc=0 value=single" \
  "an unquoted value ends at the first whitespace|dotenv env-bare COMMIT_GUARDS_TP=abc def||rc=0 value=abc" \
  "a value outside ASCII is read whole|dotenv env-utf8 COMMIT_GUARDS_TP=caf\0303\0251||rc=0 value=café" \
  "a leading byte-order mark is a config error|fx_env_bom||rc=1 value= err=commit-guards: settings-bom=.env.local" \
  "a segment adjacent to the closing quote is a config error naming the key, not a truncated value|dotenv env-adjacent COMMIT_GUARDS_TP=\"abc\"#def||rc=1 value= err=commit-guards: settings-dotenv=.env.local:COMMIT_GUARDS_TP"
dotenv env-other 'COMMIT_GUARDS_OTHER="abc"def\nCOMMIT_GUARDS_TP=good'
for mode in '' load; do
  assert_eq "a bad line for one key leaves another key its answer${mode:+, sources loaded}" "rc=0 value=good" "$(resolve '' "$K" "$mode")"
  assert_eq "the bad line fails its own key${mode:+, sources loaded}" "rc=1 value= err=commit-guards: settings-dotenv=.env.local:COMMIT_GUARDS_OTHER" \
    "$(resolve '' COMMIT_GUARDS_OTHER "$mode")"
done
assert_eq "a key that is not a shell identifier is refused before any source is read" "rc=1 value= err=commit-guards: settings-key=bad-key" "$(root bad-key; resolve '' bad-key)"

echo "=== an unreadable source fails loud, never falls through ==="
if [ "$(id -u)" -eq 0 ]; then
  printf '  skip  the unreadable-source pins need a non-root reader (chmod 000 cannot deny root)\n'
else
  while IFS='|' read -r file value err; do
    fx_dotenv "unreadable-${file//\//-}"
    [ "$file" != .kendex/settings.toml ] || put .env.local ''
    chmod 000 "$R/$file"
    for mode in '' load; do
      assert_eq "an unreadable $file is a config error${mode:+, sources loaded}: falling through would have read another source" "rc=1 value= err=commit-guards: $err" "$(resolve '' "$K" "$mode")"
    done
    chmod 600 "$R/$file"
    assert_eq "control: the same $file, readable, supplies its value" "rc=0 value=$value" "$(resolve '')"
  done <<'UNREADABLE'
.env.local|dotenv|settings-permission=.env.local
.kendex/settings.toml|nested|settings-awk=.kendex/settings.toml:1
UNREADABLE
fi

printf '\n%s passed, %s failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
