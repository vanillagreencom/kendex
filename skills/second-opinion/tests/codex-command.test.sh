#!/usr/bin/env bash
# The built-in Codex target: the argv it receives, where `--disable hooks` keeps
# the project's Codex hooks out of the nested review and -m names the model
# kendex's standard class resolves to, and how its usage-limit refusal is
# recorded.
. "$(dirname "${BASH_SOURCE[0]}")/lib/roster-world.bash"
BASE_EXPECTED=$'exec\n-s\nread-only\n-c\nmodel_reasoning_effort=xhigh\n--ephemeral'
HOOKS_JSON=$'\n--disable\nhooks\n--json'
EXPECTED="$BASE_EXPECTED"$'\n-m\ngpt-6.2-sol'"$HOOKS_JSON"
while IFS='|' read -r row target mode; do
  build "$row" current:none "models:$target"
  # kendex's class table, as `kendex tier-model codex 2` answers it.
  printf '#!/usr/bin/env bash\nprintf "%%s\\n" "$@" >"%s/tier-argv"\nprintf "gpt-6.2-sol\\n"\n' "$ROW" >"$ROW/bin/kendex"
  chmod +x "$ROW/bin/kendex"
  printf '#!/usr/bin/env bash\nprintf "%%s\\n" "$@" >"%s/argv"\nexec "%s/bin/lane-codex" "$@"\n' "$ROW" "$ROW" >"$ROW/bin/codex"
  chmod +x "$ROW/bin/codex"
  want="$EXPECTED"
  want_result=0:pass
  case "$row" in
    default) ;;
    stock-model-label) W_ENV+=(SECOND_OPINION_CODEX_MODEL=codex:standard) ;;
    unresolved) printf '#!/usr/bin/env bash\necho resolver-failed >&2\nexit 1\n' >"$ROW/bin/kendex"; want="$BASE_EXPECTED$HOOKS_JSON" ;;
    version-control) mutate_script "$SO" 'DEFAULT_CODEX_CMD="codex exec -s' 'DEFAULT_CODEX_CMD="codex exec -m gpt-6.1-sol -s' ;;
    env-codex) W_ENV+=("SECOND_OPINION_CODEX_CMD=env -u SO_TEST_UNSET SO_TEST_PREFIX=1 $ROW/bin/codex exec -s read-only -c model_reasoning_effort=xhigh --ephemeral"); want="$BASE_EXPECTED$HOOKS_JSON" ;;
    custom-*)
      W_ENV+=("SECOND_OPINION_MY_MODEL_MODEL=codex" "SECOND_OPINION_MY_MODEL_CMD=$ROW/bin/codex exec -s read-only")
      want=$'exec\n-s\nread-only'
      cat >"$ROW/bin/codex" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
root=${0%/bin/codex}
printf '%s\n' "$@" >"$root/argv"
json=false
for arg in "$@"; do [[ $arg != --json ]] || json=true; done
if $json; then
  reply=$("$root/bin/lane-codex" "$@") || exit $?
  printf '{"type":"thread.started","thread_id":"review"}\n'
  jq -cn --arg text "$reply" '{type:"item.completed",item:{type:"agent_message",text:$text}}'
  printf '{"type":"turn.completed"}\n'
else
  exec "$root/bin/lane-codex" "$@"
fi
SH
      if [[ $mode == quick ]]; then
        printf 'assistant reply\n' >"$ROW/resp-codex"
        want_result='0:assistant reply'
      fi
      ;;
    copilot|opaque)
      program=1copilot
      [[ $row != opaque ]] || program=review-wrapper
      cat >"$ROW/bin/$program" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
root=${0%/bin/*}
printf '%s\n' "$@" >"$root/argv"
printf '%s' "${COPILOT_ALLOW_ALL:-unset}" >"$root/allow-all"
for arg in "$@"; do
  case "$arg" in --disable|--json) exit 1 ;; esac
done
exec "$root/bin/lane-codex" "$@"
SH
      chmod +x "$ROW/bin/$program"
      W_ENV+=("SECOND_OPINION_CODEX_CMD=env COPILOT_ALLOW_ALL=false $program --model gpt-6.1-sol --reasoning-effort medium --silent --no-ask-user --disable-builtin-mcps --available-tools bash view rg glob --deny-tool write")
      want=$'--model\ngpt-6.1-sol\n--reasoning-effort\nmedium\n--silent\n--no-ask-user\n--disable-builtin-mcps\n--available-tools\nbash\nview\nrg\nglob\n--deny-tool\nwrite'
      ;;
  esac
  argv=(review --range HEAD --output "$ROW/out/out.json")
  [[ $mode != quick ]] || argv=(quick 'inspect file.txt')
  rc=0
  env -i HOME="$ROW" PATH="$ROW/bin:$PATH" ${W_ENV[@]+"${W_ENV[@]}"} "$SO" "${argv[@]}" --cwd "$WORK" >"$ROW/stdout" 2>"$ROW/stderr" || rc=$?
  if [[ $mode == quick ]]; then got="$rc:$(cat "$ROW/stdout")"
  else got="$rc:$(jq -r '.verdict' "$ROW/out/out.json" 2>/dev/null || printf missing)"; fi
  assert_eq "$got" "$want_result" "$row delivers the requested $mode answer"
  case "$row" in copilot|opaque) assert_eq "$(cat "$ROW/allow-all")" false "$row keeps configured write restriction" ;; esac
  case "$row" in
    default|stock-model-label) assert_eq "$(cat "$ROW/tier-argv")" $'tier-model\ncodex\n2' "$row resolves standard through the class table" ;;
    unresolved) assert_eq "$(grep -c 'class=standard unresolved target=codex; using harness default' "$ROW/stderr")" 1 "$row emits one fallback notice" ;;
  esac
  if [[ "$row" != *control ]]; then assert_eq "$(cat "$ROW/argv")" "$want" "$row backend argv"; continue; fi
  control_rc=0
  (assert_eq "$(cat "$ROW/argv")" "$EXPECTED" "must-fail: $row"; [[ "$FAIL" -eq 0 ]]) || control_rc=$?
  assert_eq "$control_rc" 1 "$row turns the argv pin red"
done <<'ROWS'
default|codex|review
stock-model-label|codex|review
unresolved|codex|review
version-control|codex|review
env-codex|codex|review
copilot|codex|review
opaque|codex|review
custom-review|my-model|review
custom-quick|my-model|quick
ROWS

# VG-612 and HT-2311 configured Codex without --disable hooks. Human output
# showed their verdict only on stderr before a read-only handoff and Stop loop.
# The writer injects that OS error; the CLI models Codex's documented event
# transport, not the wrapper's parser. The one blocking sleep models an uncleared
# Stop and is bounded by the real wrapper timeout in its owned process group.
while IFS='|' read -r row answer mutation want_rc want_verdict want_hook; do
  build "$row" current:none models:codex timeout:3
  W_ENV+=("SECOND_OPINION_CODEX_CMD=$ROW/bin/codex exec -m gpt-6.1-sol -s read-only -c model_reasoning_effort=high --ephemeral")
  [[ $mutation != failed ]] || W_ENV+=(SO_TEST_CLI_EXIT=1)
  response "$answer" codex >"$ROW/review"
  cat >"$ROW/bin/write-artifact" <<'SH'
#!/usr/bin/env bash
printf 'attempt\n' >"${0%/bin/write-artifact}/write-attempt"
printf 'write=read-only\nRead-only file system\n' >&2
exit 1
SH
  cat >"$ROW/bin/lane-mail-check" <<'SH'
#!/usr/bin/env bash
printf 'blocked\n' >"${0%/bin/lane-mail-check}/stop-hook"
printf 'lane-mail-check: context=600000\n' >&2
exit 2
SH
  cat >"$ROW/bin/codex" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
root=${0%/bin/codex}
[[ ${SO_TEST_CLI_EXIT:-0} == 0 ]] || exec 2>/dev/null
cat >/dev/null
hooks=true; json=false
printf '%s\n' "$@" >"$root/argv"
while [[ $# -gt 0 ]]; do
  if [[ $1 == --disable && ${2:-} == hooks ]]; then hooks=false; fi
  [[ $1 != --json ]] || json=true
  shift
done
if $json; then
  printf '{"type":"thread.started","thread_id":"review"}\n'
  # A tool/prompt echo is never an assistant verdict.
  jq -cn --rawfile text "$root/resp-codex" '{type:"item.completed",item:{type:"command_execution",aggregated_output:$text}}'
  if [[ -s $root/review ]]; then
    jq -cn --rawfile text "$root/review" '{type:"item.completed",item:{type:"agent_message",text:$text}}'
  fi
else
  cat "$root/review" >&2
fi
"$root/bin/write-artifact" || :
if $hooks && ! "$root/bin/lane-mail-check"; then sleep 30; fi
if $json; then
  if [[ ${SO_TEST_CLI_EXIT:-0} == 0 ]]; then printf '{"type":"turn.completed"}\n'
  else printf '{"type":"turn.failed","error":{"message":"upstream error"}}\n'; fi
fi
exit "${SO_TEST_CLI_EXIT:-0}"
SH
  chmod +x "$ROW/bin/codex" "$ROW/bin/write-artifact" "$ROW/bin/lane-mail-check"
  result=$(run review)
  assert_eq "${result%% *}" "rc=$want_rc" "$row exit"
  assert_eq "$(cat "$ROW/write-attempt")" attempt "$row attempted read-only artifact write"
  hook=none
  [[ ! -f "$ROW/stop-hook" ]] || hook=$(cat "$ROW/stop-hook")
  assert_eq "$hook" "$want_hook" "$row Stop hook reach"
  if [[ $want_rc == 0 ]]; then
    assert_eq "$(jq -r '.verdict' "$ROW/out/out.json")" "$want_verdict" "$row printed verdict recorded"
    assert_eq "$(jq -r '.qa_metadata.attempts[0] | .cause == "answered" and .seconds < 3' "$ROW/out/out.json")" true "$row ends before timeout"
    assert_eq "$(grep -A1 -- '^-s$' "$ROW/argv")" $'-s\nread-only' "$row keeps read-only sandbox"
  else
    assert_eq "$(jq -r '.attempts[0].cause' "$ROW/out/out.json.failed.json")" "$want_verdict" "$row preserves failed record"
    assert_eq "$([[ -e "$ROW/out/out.json" ]] && printf present || printf absent)" absent "$row writes no verdict"
    if [[ $mutation == failed ]]; then
      # Codex errors can be stdout events alone. Preserve the original stream,
      # including an earlier assistant answer, without accepting it as a verdict.
      got=$(jq -r '.cause_source == "codex stdout" and (.partial_stdout | contains("\"turn.failed\""))' "$ROW/out/out.json.failed.json")
      assert_eq "$got" true "$row preserves the stdout error events"
    fi
  fi
done <<'ROWS'
override-pass|clean|-|0|pass|none
override-blocker|parse|-|0|action_required|none
no-verdict|empty|-|5|answered|none
nonzero-events|clean|failed|5|exit-1|none
ROWS

# Codex's usage-limit refusal: exit 1, a stderr whose prompt echo fills the
# first 20 lines, then its ERROR: line with a curly apostrophe. The attempt is
# a quota refusal, the run says so, and the record's cause keeps the line.
LIMIT_LINE='ERROR: You’ve hit your usage limit. Visit https://chatgpt.com/settings/usage to purchase more credits or try again at Oct 22nd, 2026 6:30 AM.'
LIMIT_WANT="rc=5 attempts=quota error=[\"$LIMIT_LINE\"]"
build usage-limit current:none models:codex
printf '#!/usr/bin/env bash\ncat >/dev/null\nfor i in $(seq 25); do echo "- Changed files: echoed prompt line $i"; done >&2\nprintf "%%s\\n" %q >&2\nexit 1\n' "$LIMIT_LINE" >"$ROW/bin/codex"
chmod +x "$ROW/bin/codex"
result=$(run review)
got=$(jq -r --arg rc "${result%% *}" '"\($rc) attempts=\([.attempts[].cause] | join(",")) error=\(.cause | split("\n") | map(select(startswith("ERROR:"))) | tojson)"' "$ROW/out/out.json.failed.json")
assert_eq "$got" "$LIMIT_WANT" "a codex usage-limit refusal at exit 1 records quota and keeps its ERROR line"

for row in large-event final-turn-error record-build-failure; do
  build "$row" current:none models:codex
  W_ENV+=("TMPDIR=$ROW")
  cat >"$ROW/bin/codex" <<'SH'
#!/usr/bin/env bash
root=${0%/bin/codex}
cat >/dev/null
cat "$root/events"
cat "$root/log" >&2
exit 1
SH
  chmod +x "$ROW/bin/codex"
  : >"$ROW/events"
  : >"$ROW/log"
  terminal='The provider refused the review.'
  connection='ERROR: connection closed, retrying'
  case "$row" in
    large-event)
      # Write at least one whole event larger than Linux allows in a single argument.
      printf '{"type":"error","message":"%0131073d"}\n' 0 >"$ROW/events"
      ;;
    final-turn-error)
      printf '%s\n' '{"type":"thread.started","thread_id":"review"}' \
        '{"type":"turn.failed","error":{"message":"Earlier turn failed."}}' \
        '{"type":"turn.failed","error":{"message":"The provider refused the review."}}' \
        '{"type":"error","message":"Retrying connection."}' >"$ROW/events"
      printf '%s\n' "$connection" >"$ROW/log"
      ;;
    record-build-failure)
      printf '%s\n' "$connection" >"$ROW/log"
      W_ENV+=("SO_TEST_REAL_JQ=$(type -P jq)")
      cat >"$ROW/bin/jq" <<'SH'
#!/usr/bin/env bash
for arg in "$@"; do
  case "$arg" in *'partial_stdout:'*) exit 7 ;; esac
done
exec "$SO_TEST_REAL_JQ" "$@"
SH
      chmod +x "$ROW/bin/jq"
      ;;
  esac
  result=$(run review)
  assert_eq "${result%% *}" rc=5 "$row exit"
  record="$ROW/out/out.json.failed.json"
  case "$row" in
    large-event)
      got=$(jq -r --rawfile events "$ROW/events" '
        ($events | rtrimstr("\n")) as $event
        | ($event | length) > 131072 and .partial_stdout == $event and .cause == $event
      ' "$record") || got=invalid-record
      assert_eq "$got" true "$row preserves the entire event as both output and fallback cause"
      ;;
    final-turn-error)
      assert_eq "$(jq -r '.cause' "$record")" "$terminal"$'\n'"$connection" "$row gives the last turn failure first"
      assert_eq "$(jq -r '.cause_source' "$record")" 'codex stdout + codex stderr' "$row names both sources"
      assert_eq "$(grep -Fxc -- "$terminal" "$ROW/stderr")" 1 "$row shows the terminal error"
      ;;
    record-build-failure)
      got=$(sed -n '/^{ *$/,/^}$/p' "$ROW/stderr" | jq -r 'has("response") and .response == ""')
      assert_eq "$got" true "$row reports an empty response path"
      assert_eq "$(test -e "$record" && printf present || printf absent)" absent "$row leaves no record"
      assert_eq "$(grep -Fxc -- "$connection" "$ROW/stderr")" 1 "$row still shows the cause"
      ;;
  esac
done

while IFS='|' read -r row model cli_model room_model want_cli want_room; do
  build "$row" current:none models:my-model bin:codex
  printf '#!/usr/bin/env bash\nprintf "%%s\\n" "$@" >"%s/room-argv"\n' "$ROW" >"$ROW/bin/check-room"
  chmod +x "$ROW/bin/check-room"
  cat >"$ROW/bin/kendex" <<'SH'
#!/usr/bin/env bash
case "$*" in
  'tier-model codex --model standard --selector-hint --json') selector=gpt-6.2-sol ;;
  'tier-model copilot --model standard --selector-hint --json') selector=gpt-6.2-sol ;;
  'tier-model claude --model standard --selector-hint --json') selector=opus ;;
  'tier-model claude --model top --selector-hint --json') selector=fable ;;
  *) exit 1 ;;
esac
printf '%s\n' "$*" >>"${0%/bin/kendex}/tier-requests"
printf '{"protocol":"model-resolution-v1","harness":"%s","request":{"tag":"class","class":"%s"},"resolution":{"tag":"native-alias","native_selector":"%s"}}\n' "$2" "$4" "$selector"
SH
  chmod +x "$ROW/bin/kendex"
  W_ENV+=("SECOND_OPINION_MY_MODEL_MODEL=$model"
          "SECOND_OPINION_MY_MODEL_CMD=codex $cli_model"
          "SECOND_OPINION_MY_MODEL_ROOM_CMD=check-room $room_model")
  got="$(run review)"
  assert_eq "${got%% *}" rc=0 "$row delivers a review"
  assert_eq "$(tr '\n' ' ' <"$ROW/argv-codex")" "$want_cli " "$row review argv"
  assert_eq "$(tr '\n' ' ' <"$ROW/room-argv")" "$want_room " "$row room argv"
  case "$row" in
    exact-*) assert_eq "$(test -e "$ROW/tier-requests" && printf called || printf unused)" unused "$row skips class lookup" ;;
    codex-class|copilot-class|claude-top-*)
      if [[ $row == claude-* ]]; then
        family=claude
        W_PS=claude
        make_ps
        W_ENV+=(SECOND_OPINION_CURRENT_MODEL=)
      else
        family=codex
        assert_eq "$(cat "$ROW/tier-requests")" "tier-model ${row%-class} --model standard --selector-hint --json" "$row asks kendex for the named harness"
        W_ENV+=(SECOND_OPINION_CURRENT_MODEL=codex)
      fi
      before=$(count codex)
      got="$(run review)"
      assert_eq "${got%% *}" rc=1 "$row refuses the same model"
      assert_eq "$(grep -c "^→ skipping .* runs the same model as this session ($family)" "$ROW/stderr")" 1 "$row names the actual model family"
      assert_eq "$(count codex)" "$before" "$row skips the reviewer"
      ;;
  esac
done <<'ROWS'
exact-model-token|openai/gpt-6.2-sol|-m {model}|--native-model {model}|-m openai/gpt-6.2-sol|--native-model openai/gpt-6.2-sol
exact-literal-model|openai/gpt-6.2-sol|-m legacy-review|--native-model legacy-room|-m legacy-review|--native-model legacy-room
codex-class|codex:standard|-m {model}|--native-model {model}|-m gpt-6.2-sol|--native-model gpt-6.2-sol
copilot-class||--model=copilot:standard|--native-model {model}|--model=gpt-6.2-sol|--native-model gpt-6.2-sol
claude-class|claude:standard|--model {model}|--native-model claude:standard|--model opus|--native-model opus
claude-top-placeholder|claude:top|--model {model}|--native-model {model}|--model fable|--native-model fable
claude-top-literal||--model claude:top|--native-model {model}|--model fable|--native-model fable
ROWS

build class-resolver-unavailable current:none models:my-model bin:codex
printf '#!/usr/bin/env bash\necho unknown flag --selector-hint >&2\nexit 2\n' >"$ROW/bin/kendex"
chmod +x "$ROW/bin/kendex"
W_ENV+=("SECOND_OPINION_MY_MODEL_MODEL=codex:standard" "SECOND_OPINION_MY_MODEL_CMD=codex -m {model}")
got="$(run review)"
assert_eq "$(grep -c 'class-selector-unresolved request=codex:standard' "$ROW/stderr")" 1 "an old kendex explains why the class is unavailable"
assert_eq "$(test -e "$ROW/argv-codex" && printf invoked || printf absent)" absent "a class lookup failure runs no reviewer"

for scope in reviewer room; do
  build "class-override-incompatible-$scope" current:none models:my-model bin:codex
  cat >"$ROW/bin/kendex" <<'SH'
#!/usr/bin/env bash
printf '%s\n' '{"protocol":"model-resolution-v1","harness":"copilot","request":{"tag":"class","class":"standard"},"resolution":{"tag":"deferred-class","class":"standard","native_selector":null,"diagnostics":[{"code":"incompatible-class-override"}]}}'
SH
  chmod +x "$ROW/bin/kendex"
  if [[ $scope == reviewer ]]; then
    W_ENV+=("SECOND_OPINION_MY_MODEL_MODEL=copilot:standard" "SECOND_OPINION_MY_MODEL_CMD=codex -m {model}")
  else
    W_ENV+=("SECOND_OPINION_MY_MODEL_MODEL=sol" "SECOND_OPINION_MY_MODEL_CMD=codex -m {model}" "SECOND_OPINION_MY_MODEL_ROOM_CMD=true --native-model copilot:standard")
  fi
  got="$(run review)"
  assert_eq "${got%% *}" rc=1 "an incompatible $scope class override leaves the reviewer unavailable"
  assert_eq "$(grep -c "^→ skipping my-model: $scope model class has an incompatible override" "$ROW/stderr")" 1 "the $scope skip names the incompatible override"
  assert_eq "$(test -e "$ROW/argv-codex" && printf invoked || printf absent)" absent "a deferred $scope class executes no reviewer"
done

while read -r tier_mode cwd_form; do
  row="pi-stock-$tier_mode-$cwd_form"
  build "$row" current:none models:pi-copilot-gpt pi:stub runtime:room
  W_ENV+=("SO_TEST_TIER_MODE=$tier_mode" "SO_TEST_ROW=$ROW" "SO_TEST_WORK=$WORK" "TMPDIR=$ROW")
  cat >"$ROW/bin/kendex" <<'SH'
#!/usr/bin/env bash
set -eu
case "$*" in
  'tier-model codex --model standard --selector-hint --table-only --json')
    [[ $PWD == "$SO_TEST_WORK" ]] || exit 1
    printf '%s\n' "$0" >"$SO_TEST_ROW/probe-path"
    [[ $SO_TEST_TIER_MODE == table ]] || exit 2
    printf '%s\n' '{"protocol":"model-resolution-v1","harness":"codex","request":{"tag":"class","class":"standard"},"resolution":{"tag":"native-alias","native_selector":"gpt-test-sol"}}'
    ;;
  'tier-model codex 2')
    [[ $SO_TEST_TIER_MODE == legacy && $PWD == "$KENDEX_REAL_HOME" && -z $(ls -A .) ]] || exit 1
    [[ $0 == "$(cat "$SO_TEST_ROW/probe-path")" ]] || exit 1
    mkdir .kendex
    printf 'marker\n' >.kendex/marker
    printf '%s\n' "$PWD" >"$SO_TEST_ROW/legacy-cwd"
    printf 'gpt-test-sol\n'
    ;;
  *) exit 1 ;;
esac
SH
  chmod +x "$ROW/bin/kendex"
  mkdir -p "$WORK/relative-bin"
  mv "$ROW/bin/kendex" "$WORK/relative-bin/kendex"
  start="$TMP_ROOT"
  cwd_args=()
  case "$cwd_form" in
    absolute) cwd_args=(--cwd "$WORK") ;;
    relative) cwd_args=(--cwd "${WORK##*/}") ;;
    default) start="$WORK" ;;
  esac
  rc=0
  (cd -- "$start" &&
    env -i HOME="$ROW" PATH="relative-bin:$ROW/bin:$PATH" "${W_ENV[@]}" "$SO" \
      review --range HEAD --output "$ROW/out/out.json" ${cwd_args[@]+"${cwd_args[@]}"}) >"$ROW/stdout" 2>"$ROW/stderr" || rc=$?
  assert_eq "$rc" 0 "$row delivers a review"
  assert_eq "$(grep -c -- '--model github-copilot/gpt-test-sol ' "$ROW/pi-argv")" 1 "$row passes the table selector to its reviewer"
  assert_eq "$(grep -c -- '--native-model github-copilot/gpt-test-sol$' "$ROW/runtime-argv")" 1 "$row checks room for the table selector"
  if [[ $tier_mode == legacy ]]; then
    legacy_cwd=$(cat "$ROW/legacy-cwd" 2>/dev/null) || legacy_cwd=""
    cleanup=not-run
    if [[ -n "$legacy_cwd" ]]; then
      cleanup=$(test -e "$legacy_cwd" && printf present || printf absent)
    fi
    assert_eq "$cleanup" absent "$row removes the neutral directory"
  fi
done <<'STOCK_ROWS'
table absolute
table relative
table default
legacy absolute
legacy relative
legacy default
STOCK_ROWS

for row in same-family-room unavailable-reviewer-room unread-reviewer; do
  build "$row" current:codex models:my-model+codex+claude bin:codex cmd:claude=extra
  cat >"$ROW/bin/kendex" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"${0%/bin/kendex}/tier-requests"
exit 2
SH
  chmod +x "$ROW/bin/kendex"
  W_ENV+=("SECOND_OPINION_MY_MODEL_ROOM_CMD=true --native-model codex:standard")
  case "$row" in
    same-family-room) W_ENV+=(SECOND_OPINION_MY_MODEL_MODEL=codex SECOND_OPINION_MY_MODEL_CMD=codex) ;;
    unavailable-reviewer-room) W_ENV+=(SECOND_OPINION_MY_MODEL_MODEL=extra SECOND_OPINION_MY_MODEL_CMD=missing-reviewer-cli) ;;
    unread-reviewer)
      W_ENV+=("SECOND_OPINION_MODELS=my-model claude" SECOND_OPINION_MY_MODEL_MODEL=codex:standard SECOND_OPINION_MY_MODEL_CMD=codex)
      got="$(run review)"
      assert_eq "${got%% *}" rc=1 "$row refuses an unverified session identity"
      assert_eq "$(grep -c '^→ skipping session: could not verify model codex against the roster' "$ROW/stderr")" 1 "$row reports the unread reviewer identity"
      W_ENV+=("SECOND_OPINION_MODELS=my-model codex claude")
      ;;
  esac
  got="$(run review)"
  assert_eq "${got%% *}" rc=0 "$row permits the known cross-model reviewer"
  assert_eq "$(jq -r '.qa_metadata.attempts[0].name' "$ROW/out/out.json")" claude "$row runs the available reviewer"
  if [[ $row != unread-reviewer ]]; then
    assert_eq "$(test -e "$ROW/tier-requests" && printf called || printf unused)" unused "$row skips room resolution"
  fi
done

build pi-stock-unresolved current:none models:pi-copilot-gpt pi:stub runtime:room tier:none
got="$(run review)"
assert_eq "${got%% *}" rc=1 'stock GPT on Pi skips an unavailable table selector'
assert_eq "$(grep -c '^→ skipping pi-copilot-gpt: standard GPT selector unavailable' "$ROW/stderr")" 1 'stock GPT on Pi reports the failed lookup'
assert_eq "$(stock_state)" 'pi=- runtime=- seat=none inline=-' 'stock GPT on Pi skips room and review after a failed lookup'

finish
