#!/usr/bin/env bash
# Tests for the dev-stop-check hook.
#
# The hook blocks a subagent's stop while a validation run it started is still
# going: the worktree comes from an `orch-runtime validate entry ... --worktree`
# command in the subagent's own transcript, and whether a run there is still
# going comes from orch's `orch-runtime validate entry --live`, run from the
# hook's own install. A continued stop lets a live run go only where the hook
# held that run and no `--wait` call on it came after.
# Each row installs the hook beside the orch scripts in one of the layouts a
# project or global install takes, hands it a SubagentStop payload, and pins
# the exit status, the keyed first line and, for a refusal naming a run, the
# exact `--wait` command under it.
#
# The worktrees are fixtures: one whose run directory names a pid still
# running with a run child's argv, one whose run has its verdict, one whose
# pid has exited, one with no run at all. Transcripts carry the command the
# way Claude Code records a Bash call that outlasted its timeout (the call,
# then a result naming only the background output file), the way a Codex
# rollout records a direct exec_command call and a hosted code-mode command
# execution, and the way each harness records a stop this hook held.
#
# HOOK_UNDER_TEST overrides the script under test so the must-fail controls
# (a planted copy per rule) run against these same rows.
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
HOOK="${HOOK_UNDER_TEST:-$(cd "$TEST_DIR/.." && pwd)/dev-stop-check.sh}"
ORCH="$(cd "$TEST_DIR/../../skills/orch" && pwd)"
# The reader runs orch's built runtime from the caller's cache, which the
# rows' own homes do not hold.
# shellcheck source=../../skills/agent-runtime/scripts/lib/key.sh
. "$TEST_DIR/../../skills/agent-runtime/scripts/lib/key.sh"
RUNTIME_CACHE="$(agent_runtime_cache)"

PASS=0
FAIL=0
TMP_ROOT="$(mktemp -d)" || { echo "dev-stop-check: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "dev-stop-check: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "dev-stop-check: scratch=resolve-failed" >&2; exit 1; }
PLANTED=""
GONE_PID=""
cleanup() {
  if [ -n "$GONE_PID" ]; then
    kill -TERM "$GONE_PID" 2>/dev/null || :
    wait "$GONE_PID" 2>/dev/null || :
  fi
  if [ -n "$PLANTED" ]; then
    kill -TERM "$PLANTED" 2>/dev/null || :
    wait "$PLANTED" 2>/dev/null || :
  fi
  # A detached build an unbuilt row started holds its claim until it ends.
  local n=0
  while [ "$n" -lt 120 ] && [ -n "$(find "$TMP_ROOT/cache.unbuilt/build" -maxdepth 2 -name '*.lock' 2>/dev/null)" ]; do
    sleep 0.25
    n=$((n + 1))
  done
  rm -rf -- "${TMP_ROOT:?}"
}
trap cleanup EXIT
ERR_FILE="$TMP_ROOT/stderr"
OUT_FILE="$TMP_ROOT/stdout"
BASH_BIN="$(command -v bash)"
# shellcheck source=lib/assert.sh
. "$TEST_DIR/lib/assert.sh"
# shellcheck source=lib/first-line.sh
. "$TEST_DIR/lib/first-line.sh"

# The session's directory, outside any repository, as a lead session started
# elsewhere would be: the worktree comes from the transcript alone.
RUN_DIR="$TMP_ROOT/cwd"
mkdir -p "$RUN_DIR" "$TMP_ROOT/home"

# --- The worktrees ----------------------------------------------------------
# The runtime creates job.err before its start record. An attached runner
# holds the run by its owner's pid and start identity until a verdict lands.
plant_run() { # WORKTREE [RUN-ID] -> the run directory
  local dir="$1/tmp/dev-validate-${2:-planted}"
  mkdir -p "$dir"
  : >"$dir/job.err"
  printf 'worktree=%s\nstart=1769600000\nquiet-secs=660\npoll-secs=30\nclass=standard\ndocs-only=false\nvalidate-mode=full\nvalidate-base=\nhead=%040d\n' "$1" 0 >"$dir/start"
  printf '%s' "$dir"
}
record_runner() { # RUN-DIR PID
  local start
  start="$(LC_ALL=C TZ=UTC ps -o lstart= -p "$2")"
  [ -n "$start" ] || { echo 'dev-stop-check: child=identity-unreadable' >&2; exit 1; }
  printf 'runner=attached\npid=%s\nstart=lstart:%s\nline=runner=attached\n' "$2" "$start" >"$1/runner"
  printf '%s\n' "$2" >"$1/pid"
}
WT_LIVE="$TMP_ROOT/wt.live"
RUN_LIVE="$(plant_run "$WT_LIVE")"
# The input pipe keeps the child alive through every row and control.
# The ready pipe confirms it has started before its identity is read.
mkfifo "$TMP_ROOT/live-input" "$TMP_ROOT/live-ready"
exec 8<>"$TMP_ROOT/live-input"
perl -e '$| = 1; print "ready\n"; while (<STDIN>) {}' -- planted --child --run-dir "$RUN_LIVE" \
  <"$TMP_ROOT/live-input" >"$TMP_ROOT/live-ready" 2>/dev/null &
PLANTED=$!
IFS= read -r READY <"$TMP_ROOT/live-ready"
[ "$READY" = ready ] || { echo 'dev-stop-check: child=unready' >&2; exit 1; }
record_runner "$RUN_LIVE" "$PLANTED"
WT_DONE="$TMP_ROOT/wt.done"
RUN_DONE="$(plant_run "$WT_DONE")"
record_runner "$RUN_DONE" "$PLANTED"
printf 'guard-exit=0 at=2026-10-06T15:02:00Z\n' >"$RUN_DONE/exit"
RUN_PREVIOUS="$(plant_run "$WT_LIVE" previous)"
record_runner "$RUN_PREVIOUS" "$PLANTED"
printf 'guard-exit=0 at=2026-10-06T15:02:00Z\n' >"$RUN_PREVIOUS/exit"
WT_GONE="$TMP_ROOT/wt.gone"
RUN_GONE="$(plant_run "$WT_GONE")"
perl -e '$| = 1; print "ready\n"; while (<STDIN>) {}' \
  <"$TMP_ROOT/live-input" >"$TMP_ROOT/live-ready" 2>/dev/null &
GONE_PID=$!
IFS= read -r READY <"$TMP_ROOT/live-ready"
[ "$READY" = ready ] || { echo 'dev-stop-check: child=unready' >&2; exit 1; }
record_runner "$RUN_GONE" "$GONE_PID"
kill -TERM "$GONE_PID"
wait "$GONE_PID" 2>/dev/null || :
GONE_PID=""
WT_EMPTY="$TMP_ROOT/wt.empty"
mkdir -p "$WT_EMPTY/tmp"
WT_REMOVED="$TMP_ROOT/wt.removed"

# --- The transcripts ---------------------------------------------------------
# A shell command as each harness records it, encoded by jq as the harness
# encodes it: Claude Code's Bash tool_use input in its JSON line, and Codex's
# exec_command arguments, a JSON string of their own inside the rollout's.
recorded() { # HARNESS COMMAND [HOSTED-OUTPUT [HOSTED-EXIT]]
  case "$1" in
    claude) jq -cn --arg c "$2" \
      '{type: "assistant", message: {content: [{type: "tool_use", name: "Bash", input: {command: $c, timeout: 600000}}]}}' ;;
    codex) jq -cn --arg c "$2" --arg w "$RUN_DIR" \
      '{type: "response_item", payload: {type: "function_call", name: "exec_command", arguments: ({cmd: $c, workdir: $w} | tojson)}}' ;;
    # Native event from the Codex CLI 0.172.0 KEN-5963 hosted probe. The tool
    # returned state=running with exit 3, recorded as "failed" in this event.
    # MEM-526 comment 8cb0ff0f records the same launcher and early finish.
    hosted) jq -cn --arg c "$2" --arg output "${3:-}" --argjson exit "${4:-3}" \
      '{type: "event_msg", payload: {type: "item_completed", item: {type: "CommandExecution",
        command: ["/bin/bash", "-lc", $c], parsed_cmd: [{type: "unknown", cmd: $c}],
        source: "unified_exec_startup", status: (if $exit == 0 then "completed" else "failed" end),
        exit_code: $exit, aggregated_output: $output}}}' ;;
  esac
}
claude_call() { # WORKTREE — a Bash call that outlasted its timeout
  recorded claude ".agents/skills/orch/scripts/orch-runtime validate entry --worktree $1"
  printf '{"type":"user","message":{"content":[{"type":"tool_result","content":"Command did not complete within its 600s timeout and was moved to the background (ID: b1). Output is being written to: %s/task.output. You will be notified when it completes."}]}}\n' "$TMP_ROOT"
}
codex_call() { # WORKTREE — an exec_command call in a rollout
  recorded codex ".agents/skills/orch/scripts/orch-runtime validate entry --validate-mode range --base abc123 --worktree $1"
}
hosted_started() { # RUN-DIR — the start receipt in the native exit-3 result
  printf 'state=started run-dir=%s log=%s/log sentinel=%s/exit quiet-secs=660 poll-secs=1 memory-bound=7710285824 rule=host class=standard docs-only=false\nstate=running elapsed-secs=2 run-dir=%s\n' "$1" "$1" "$1" "$1"
}
hosted_call() { # WORKTREE RUN-DIR — the launcher from the hosted validation probe
  recorded hosted "DEV_VALIDATE_CMD='printf \"%s\\n\" KEN5963_NATIVE_PROBE; sleep 9' .agents/skills/orch/scripts/orch-runtime validate entry --reproduce --no-private-env --worktree \"$1\" --budget 1 --poll 1" "$(hosted_started "$2")"
}
hosted_wait() { # RUN-DIR [finished] — the launcher and result of a native wait
  local output rc=3
  if [ "${2:-}" = finished ]; then
    rc=0
    output=$(printf 'state=done guard-exit=0 at=2026-11-28T18:36:11Z validate=pass run-dir=%s log=%s/log\n' "$1" "$1")
  else
    output="state=running elapsed-secs=2 run-dir=$1"
  fi
  recorded hosted ".agents/skills/orch/scripts/orch-runtime validate entry --wait --run-dir $1 --budget 1" "$output" "$rc"
}
claude_wait() { # RUN-DIR — the --wait call a hold names
  recorded claude ".agents/skills/orch/scripts/orch-runtime validate entry --wait --run-dir $1"
  printf '{"type":"user","message":{"content":[{"type":"tool_result","content":"state=running elapsed-secs=540 run-dir=%s"}]}}\n' "$1"
}
claude_hold() { # RUN-DIR — a stop this hook held, its text naming the --wait call
  printf '{"type":"user","message":{"role":"user","content":"Stop hook feedback:\\n[bash .claude/hooks/dev-stop-check.sh]: dev-stop-check: running=%s\\nthe validation run you started is still going.\\n%s/.claude/skills/orch/scripts/orch-runtime validate entry --wait --run-dir %s\\nthen finish the round from the verdict it prints.\\n"},"isMeta":true}\n' "$1" "$TMP_ROOT" "$1"
}
codex_hold() { # RUN-DIR
  printf '{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"dev-stop-check: running=%s\\nthe validation run you started is still going.\\n%s/.codex/skills/orch/scripts/orch-runtime validate entry --wait --run-dir %s\\nthen finish the round from the verdict it prints.\\n"}]}}\n' "$1" "$TMP_ROOT" "$1"
}
transcript() { # NAME CONTENT
  printf '%s' "$2" >"$TMP_ROOT/transcript.$1.jsonl"
}
transcript live-claude "$(claude_call "$WT_LIVE")"
transcript live-codex "$(codex_call "$WT_LIVE")"
transcript held "$(claude_call "$WT_LIVE"; claude_hold "$RUN_LIVE")"
transcript held-waited "$(claude_call "$WT_LIVE"; claude_hold "$RUN_LIVE"; claude_wait "$RUN_LIVE")"
# A rerun: the first run was held and waited for, and the second, started
# after a fix, has never been held.
transcript rerun "$(claude_call "$WT_LIVE"; claude_hold "$WT_LIVE/tmp/dev-validate-first"
  claude_wait "$WT_LIVE/tmp/dev-validate-first"; claude_call "$WT_LIVE")"
transcript waited-held "$(claude_call "$WT_LIVE"; claude_wait "$RUN_LIVE"; claude_hold "$RUN_LIVE")"
transcript done "$(claude_call "$WT_DONE")"
transcript gone "$(claude_call "$WT_GONE")"
transcript empty "$(claude_call "$WT_EMPTY")"
transcript removed "$(claude_call "$WT_REMOVED")"
transcript live-then-done "$(claude_call "$WT_LIVE"; claude_call "$WT_DONE")"
# The skill text a subagent loads names the command with a placeholder, never
# a path.
transcript none '{"type":"user","message":{"content":[{"type":"tool_result","content":"Run the BARE command .agents/skills/orch/scripts/orch-runtime validate entry --worktree [WORKTREE_PATH] in the foreground"}]}}'

# Read tools and hook feedback can quote a real command and live path.
# Only the shell calls recorded() emits establish an executed start or wait.
READ_COMMAND=".agents/skills/orch/scripts/orch-runtime validate entry --worktree $WT_LIVE"
READ_WAIT=".agents/skills/orch/scripts/orch-runtime validate entry --wait --run-dir $RUN_LIVE"
transcript live-hosted "$(hosted_call "$WT_LIVE" "$RUN_LIVE")"
# Codex 0.172.0 full-mode probe with a carried base: combined output puts the
# option notice before the exit-3 start and running lines.
transcript live-hosted-after-notice "$(recorded hosted \
  "DEV_VALIDATE_CMD='printf \"%s\\n\" KEN5963_PREFACE_PROBE; sleep 9' $READ_COMMAND --reproduce --no-private-env --validate-mode full --base 47005e9 --budget 1 --poll 1" \
  "$(printf 'validate: option-ignored option=--base validate-mode=full\n'; hosted_started "$RUN_LIVE")")"
transcript done-hosted "$(hosted_call "$WT_DONE" "$RUN_DONE")"
transcript hosted-previous "$(hosted_call "$WT_LIVE" "$RUN_PREVIOUS")"
transcript hosted-refused "$(recorded hosted "$READ_COMMAND" "orch-runtime-validate-entry: run-live run-dir=$RUN_LIVE" 2)"
transcript hosted-follow "$(recorded hosted "$READ_COMMAND --wait --run-id dev-validate-planted" "state=running elapsed-secs=2 run-dir=$RUN_LIVE")"
transcript hosted-inspect "$(recorded hosted "$READ_COMMAND --resolve-mode" 'validate-mode=full' 0)"
transcript hosted-held "$(hosted_call "$WT_LIVE" "$RUN_LIVE"; codex_hold "$RUN_LIVE")"
transcript hosted-held-waited "$(hosted_call "$WT_LIVE" "$RUN_LIVE"; codex_hold "$RUN_LIVE"
  hosted_wait "$RUN_LIVE")"
transcript hosted-held-waited-other "$(hosted_call "$WT_LIVE" "$RUN_LIVE"; codex_hold "$RUN_LIVE"
  hosted_wait "$RUN_PREVIOUS" finished)"
transcript hosted-waited-held "$(hosted_call "$WT_LIVE" "$RUN_LIVE"; hosted_wait "$RUN_LIVE"
  codex_hold "$RUN_LIVE")"
START_RECEIPT=$(hosted_started "$RUN_LIVE")
transcript hosted-outer-only "$(jq -cn --arg c "$READ_COMMAND" --arg result "$START_RECEIPT" '
  {type: "response_item", payload: {type: "custom_tool_call", name: "exec",
    input: ("text(await tools.exec_command(" + ({cmd: $c} | tojson) + "))")}},
  {type: "response_item", payload: {type: "custom_tool_call_output", output: $result}}')"
transcript hosted-argument "$(recorded hosted "printf '%s\\n' '$START_RECEIPT' '$READ_COMMAND'" "$START_RECEIPT" 0)"
transcript hosted-skipped "$(recorded hosted "false && $READ_COMMAND")"
transcript hosted-help "$(recorded hosted "$READ_COMMAND --help")"
transcript hosted-comment "$(recorded hosted "true # $READ_COMMAND")"
transcript hosted-heredoc "$(recorded hosted "cat <<'EOF'
$READ_COMMAND
EOF")"
transcript hosted-wait-argument "$(hosted_call "$WT_LIVE" "$RUN_LIVE"; codex_hold "$RUN_LIVE"
  recorded hosted "printf '%s\\n' $READ_WAIT")"
transcript legacy-here-string-start "$(recorded claude "cat <<< 'input'
$READ_COMMAND")"
transcript legacy-here-string-data "$(recorded claude "cat <<< '$READ_COMMAND'
.agents/skills/orch/scripts/orch-runtime validate entry --worktree $WT_DONE")"
for harness in claude codex; do
  case "$harness" in
    claude)
      READ_RECORDS=$(jq -cn --arg c "$READ_COMMAND" '
        {type: "assistant", message: {content: [{type: "tool_use", name: "Read", input: {file_path: "/source.txt"}}]}},
        {type: "user", message: {content: [{type: "tool_result", content: $c}]}}')
      READ_WAIT_RECORD=$(jq -cn --arg c "$READ_WAIT" '
        {type: "user", message: {content: [{type: "tool_result", content: $c}]}}')
      ;;
    codex)
      READ_RECORDS=$(jq -cn --arg c "$READ_COMMAND" '
        {type: "response_item", payload: {type: "function_call", name: "read_file", arguments: ({cmd: $c} | tojson)}},
        {type: "response_item", payload: {type: "function_call_output", output: $c}}')
      READ_WAIT_RECORD=$(jq -cn --arg c "$READ_WAIT" '
        {type: "response_item", payload: {type: "function_call_output", output: $c}}')
      ;;
  esac
  transcript "read-$harness" "$READ_RECORDS"
  transcript "argument-$harness" "$(recorded "$harness" "printf '%s\\n' $READ_COMMAND")"
  transcript "held-read-wait-$harness" "$(recorded "$harness" "$READ_COMMAND"; "${harness}_hold" "$RUN_LIVE")
$READ_WAIT_RECORD"
done
transcript prose "$(jq -cn --arg c "$READ_COMMAND" '{type: "assistant", message: {content: $c}}')"
transcript hold-only "$(claude_hold "$RUN_LIVE")"

# --- The installs ------------------------------------------------------------
# `orch` lays the hook beside the real orch skill, `bare` installs the hook
# alone, and `failing` beside an orch-runtime that cannot answer, each
# under `.claude/`. `shared` installs it under `.codex/` beside the shared
# `.agents/skills` tree, run from outside the repository. `codex` is that
# install in a repository the session runs in, whose root `skills/` holds a
# orch-runtime that cannot answer, as a catalog checkout holds orch's
# source, which the walk stops short of. `global` installs it under a harness
# root moved out of the home (CODEX_HOME elsewhere), beside the home's shared
# tree. `unbuilt` is the `orch` install on a host with cargo whose runtime
# cache holds no build, where the hook starts the build through the real
# setup's --detach and answers its line; the planted cargo fails at once, so
# every build there ends within the row.
world_hook() { # WORLD -> the hook's path
  case "$1" in
    shared | codex) printf '%s' "$TMP_ROOT/world.$1/.codex/hooks/dev-stop-check.sh" ;;
    global) printf '%s' "$TMP_ROOT/harness.global/hooks/dev-stop-check.sh" ;;
    *) printf '%s' "$TMP_ROOT/world.$1/.claude/hooks/dev-stop-check.sh" ;;
  esac
}
world_reader() { # WORLD -> the orch-runtime the hook should name
  case "$1" in
    shared | codex) printf '%s' "$TMP_ROOT/world.$1/.agents/skills/orch/scripts/orch-runtime" ;;
    global) printf '%s' "$TMP_ROOT/home.global/.agents/skills/orch/scripts/orch-runtime" ;;
    *) printf '%s' "$TMP_ROOT/world.$1/.claude/skills/orch/scripts/orch-runtime" ;;
  esac
}
world_home() { # WORLD
  case "$1" in
    global) printf '%s' "$TMP_ROOT/home.global" ;;
    *) printf '%s' "$TMP_ROOT/home" ;;
  esac
}
world_cwd() { # WORLD
  case "$1" in
    codex) printf '%s' "$TMP_ROOT/world.codex" ;;
    *) printf '%s' "$RUN_DIR" ;;
  esac
}
stub_reader() { # PATH — an orch-runtime that cannot answer
  mkdir -p "${1%/*}"
  printf '#!/usr/bin/env bash\necho "orch-runtime: stub cannot read" >&2\nexit 2\n' >"$1"
  chmod +x "$1"
}
install_world() { # NAME
  local world="$TMP_ROOT/world.$1" hook reader
  hook="$(world_hook "$1")"
  reader="$(world_reader "$1")"
  mkdir -p "${hook%/*}"
  case "$1" in
    orch | shared | global | unbuilt)
      mkdir -p "${reader%/orch/scripts/orch-runtime}"
      ln -s "$ORCH" "${reader%/scripts/orch-runtime}"
      ;;
    failing) stub_reader "$reader" ;;
    codex)
      git init -q "$world"
      mkdir -p "$world/.agents/skills"
      ln -s "$ORCH" "$world/.agents/skills/orch"
      stub_reader "$world/skills/orch/scripts/orch-runtime"
      ;;
  esac
}
for world in orch bare failing shared codex global unbuilt; do
  install_world "$world"
done
mkdir -p "$TMP_ROOT/cache.unbuilt"
world_cache() { # WORLD
  case "$1" in
    unbuilt) printf '%s' "$TMP_ROOT/cache.unbuilt" ;;
    *) printf '%s' "$RUNTIME_CACHE" ;;
  esac
}

# A PATH holding only the named tools, for the rows that take one away.
farm() { # NAME TOOL...
  local dir="$TMP_ROOT/farm.$1" tool
  shift
  mkdir -p "$dir"
  for tool in "$@"; do
    ln -s "$(command -v "$tool")" "$dir/$tool"
  done
  printf '%s' "$dir"
}
FARM_NO_JQ="$(farm no-jq git cat awk)"
FARM_NONE="$(farm none)"
# agent-runtime's planted cargo, first on PATH for the unbuilt rows, so a
# build the hook or its reader starts runs no real build.
FARM_CARGO="$TMP_ROOT/farm.cargo"
mkdir -p "$FARM_CARGO"
ln -s "$TEST_DIR/../../skills/agent-runtime/tests/setup/cargo" "$FARM_CARGO/cargo"

payload() { # AGENT-TRANSCRIPT PARENT-TRANSCRIPT ACTIVE
  jq -cn --arg a "$1" --arg p "$2" --argjson active "$3" \
    '{session_id: "s1", hook_event_name: "SubagentStop", agent_type: "runtime", agent_id: "a1",
      transcript_path: $p, agent_transcript_path: $a, stop_hook_active: $active}'
}

run_hook() { # WORLD PAYLOAD [PATH]
  local hook home cwd cache
  hook="$(world_hook "$1")"
  home="$(world_home "$1")"
  cwd="$(world_cwd "$1")"
  cache="$(world_cache "$1")"
  cp "$HOOK" "$hook"
  set +e
  if [ -n "${3:-}" ]; then
    (cd "$cwd" && env -i HOME="$home" PWD="$cwd" PATH="$3" AGENT_RUNTIME_CACHE="$cache" \
      GIT_CEILING_DIRECTORIES="$TMP_ROOT" "$BASH_BIN" "$hook" <<<"$2") >"$OUT_FILE" 2>"$ERR_FILE"
  else
    (cd "$cwd" && env HOME="$home" AGENT_RUNTIME_CACHE="$cache" GIT_CEILING_DIRECTORIES="$TMP_ROOT" \
      "$BASH_BIN" "$hook" <<<"$2") >"$OUT_FILE" 2>"$ERR_FILE"
  fi
  rc=$?
  set -e
}

# The payload a row names: `agent:<transcript>` sends that transcript as the
# subagent's with a parent transcript naming no command, `parent:<transcript>`
# the reverse, `bare:<transcript>` that transcript as transcript_path with no
# agent_transcript_path key, `active:<transcript>` the subagent's with
# stop_hook_active true, and `raw:<json>` the text itself.
payload_of() { # SPEC
  local name="${1#*:}" none="$TMP_ROOT/transcript.none.jsonl"
  case "$1" in
    agent:*) payload "$TMP_ROOT/transcript.$name.jsonl" "$none" false ;;
    parent:*) payload "$none" "$TMP_ROOT/transcript.$name.jsonl" false ;;
    bare:*) jq -cn --arg t "$TMP_ROOT/transcript.$name.jsonl" \
      '{hook_event_name: "SubagentStop", transcript_path: $t, stop_hook_active: false}' ;;
    active:*) payload "$TMP_ROOT/transcript.$name.jsonl" "$none" true ;;
    raw:*) printf '%s' "$name" ;;
  esac
}

# A row: label|world|path|payload|rc|first|under
#   path   `-` this host's PATH, `no-jq` or `none` a farm of tools
#   first  the whole first line of stderr, `-` for silence
#   under  `wait` where the exact --wait command for the live run stands on
#          a line of its own, `cause` where the reader's own words stand under
#          the first line, `-` where neither is asserted
CONTROL_STOP_LABELS=""
stop_rows() {
  local row label world path spec rc_want first_want under got extra
  while IFS='|' read -r label world path spec rc_want first_want under; do
    [ -n "$label" ] || continue
    if [ -n "$CONTROL_STOP_LABELS" ]; then
      case $'\n'"$CONTROL_STOP_LABELS"$'\n' in
        *$'\n'"$label"$'\n'*) ;;
        *) continue ;;
      esac
    fi
    if [ "${COLLECT_LIVE_ROWS:-0}" = 1 ] && [ "$first_want" = "dev-stop-check: running=$RUN_LIVE" ]; then
      LIVE_STOP_LABELS+=("$label")
    fi
    case "$path" in
      -) run_hook "$world" "$(payload_of "$spec")" ;;
      no-jq) run_hook "$world" "$(payload_of "$spec")" "$FARM_NO_JQ" ;;
      none) run_hook "$world" "$(payload_of "$spec")" "$FARM_NONE" ;;
      cargo) run_hook "$world" "$(payload_of "$spec")" "$FARM_CARGO:$PATH" ;;
    esac
    extra=""
    case "$under" in
      wait) grep -Fxq -- "$(world_reader "$world") validate entry --wait --run-dir $RUN_LIVE" "$ERR_FILE" && extra=" under=wait" || extra=" under=none" ;;
      cause) grep -Fxq -- "orch-runtime: stub cannot read" "$ERR_FILE" && extra=" under=cause" || extra=" under=none" ;;
      setup) grep -Eq -- "^orch-runtime-setup: runtime-(building|unbuilt) " "$ERR_FILE" && extra=" under=setup" || extra=" under=none" ;;
    esac
    if [ "$first_want" = - ] && { [ -s "$OUT_FILE" ] || [ -s "$ERR_FILE" ]; }; then
      extra="$extra output=present"
    fi
    got="rc=$rc first=$(first_line)$extra"
    want="rc=$rc_want first=$first_want"
    [ "$under" = - ] || want="$want under=$under"
    assert_eq "$got" "$want" "$label"
  done <<ROWS
a live run named by a Claude Code call that outlasted its timeout is refused|orch|-|agent:live-claude|2|dev-stop-check: running=$RUN_LIVE|wait
a live run named by a Codex exec_command call is refused|orch|-|agent:live-codex|2|dev-stop-check: running=$RUN_LIVE|wait
a hosted Codex command execution holds the stop for its live run|codex|-|agent:live-hosted|2|dev-stop-check: running=$RUN_LIVE|wait
a hosted Codex start after an option notice holds for its live run|codex|-|agent:live-hosted-after-notice|2|dev-stop-check: running=$RUN_LIVE|wait
a hosted Codex run with its verdict passes|codex|-|agent:done-hosted|0|-|-
an earlier hosted start does not hold on a later live run in the same worktree|codex|-|agent:hosted-previous|0|-|-
a hosted refusal does not attach the worker to the live run|codex|-|agent:hosted-refused|0|-|-
following another seat does not attach the worker to the live run|codex|-|agent:hosted-follow|0|-|-
hosted mode inspection does not attach the worker to the live run|codex|-|agent:hosted-inspect|0|-|-
a hosted Codex hold with no wait passes with an abandoned notice|codex|-|active:hosted-held|0|dev-stop-check: abandoned=$RUN_LIVE|-
a hosted Codex wait after the hold holds again|codex|-|active:hosted-held-waited|2|dev-stop-check: running=$RUN_LIVE|wait
a hosted wait on a finished run does not renew a hold for the live run|codex|-|active:hosted-held-waited-other|0|dev-stop-check: abandoned=$RUN_LIVE|-
a hosted Codex wait before the hold does not hold again|codex|-|active:hosted-waited-held|0|dev-stop-check: abandoned=$RUN_LIVE|-
hosted execution in the parent transcript passes silently|codex|-|parent:live-hosted|0|-|-
outer code-mode input and output alone pass silently|codex|-|agent:hosted-outer-only|0|-|-
hosted shell arguments naming a validation command pass silently|codex|-|agent:hosted-argument|0|-|-
a hosted command behind a conditional is not proven to have run|codex|-|agent:hosted-skipped|0|-|-
hosted validation help does not imply a start|codex|-|agent:hosted-help|0|-|-
a hosted shell comment naming a validation command passes silently|codex|-|agent:hosted-comment|0|-|-
hosted shell heredoc data naming a validation command passes silently|codex|-|agent:hosted-heredoc|0|-|-
hosted shell arguments naming a wait do not count as a wait after the hold|codex|-|active:hosted-wait-argument|0|dev-stop-check: abandoned=$RUN_LIVE|-
Claude Read output naming a live worktree passes silently|orch|-|agent:read-claude|0|-|-
Codex read output naming a live worktree passes silently|orch|-|agent:read-codex|0|-|-
Claude Bash arguments naming a validation command pass silently|orch|-|agent:argument-claude|0|-|-
direct Codex shell arguments naming a validation command pass silently|orch|-|agent:argument-codex|0|-|-
a legacy start after a here-string still holds on the live run|orch|-|agent:legacy-here-string-start|2|dev-stop-check: running=$RUN_LIVE|wait
a legacy here-string holding a validation command is data|orch|-|agent:legacy-here-string-data|0|-|-
prose naming a live worktree passes silently|orch|-|agent:prose|0|-|-
hold feedback alone is not a command|orch|-|agent:hold-only|0|-|-
Claude output naming a wait after a hold is not an executed wait|orch|-|active:held-read-wait-claude|0|dev-stop-check: abandoned=$RUN_LIVE|-
Codex output naming a wait after a hold is not an executed wait|orch|-|active:held-read-wait-codex|0|dev-stop-check: abandoned=$RUN_LIVE|-
a live run is found past a newer worktree whose run has finished|orch|-|agent:live-then-done|2|dev-stop-check: running=$RUN_LIVE|wait
a payload without agent_transcript_path reads transcript_path|orch|-|bare:live-claude|2|dev-stop-check: running=$RUN_LIVE|wait
the parent's transcript is not the subagent's|orch|-|parent:live-claude|0|-|-
a continued stop with no wait since the hold lets the live run go|orch|-|active:held|0|dev-stop-check: abandoned=$RUN_LIVE|-
a continued stop on a run this hook never held is held|orch|-|active:rerun|2|dev-stop-check: running=$RUN_LIVE|wait
a continued stop after a wait since the hold is held again|orch|-|active:held-waited|2|dev-stop-check: running=$RUN_LIVE|wait
a wait before the last hold does not hold again|orch|-|active:waited-held|0|dev-stop-check: abandoned=$RUN_LIVE|-
a continued stop with no run going passes|orch|-|active:done|0|-|-
a run with its verdict passes|orch|-|agent:done|0|-|-
a run whose child is gone passes|orch|-|agent:gone|0|-|-
a worktree with no run passes|orch|-|agent:empty|0|-|-
a worktree since removed passes|orch|-|agent:removed|0|-|-
a transcript naming no worktree passes|orch|-|agent:none|0|-|-
a reader that cannot answer is refused with its words|failing|-|agent:live-claude|2|dev-stop-check: unread=$WT_LIVE|cause
a reader that cannot answer on a continued stop is reported, not held|failing|-|active:live-claude|0|dev-stop-check: unread=$WT_LIVE|cause
a reader whose runtime is not built holds the stop with its setup line|unbuilt|cargo|agent:live-claude|2|dev-stop-check: unread=$WT_LIVE|setup
a reader whose runtime is not built on a continued stop is reported, not held|unbuilt|cargo|active:live-claude|0|dev-stop-check: unread=$WT_LIVE|setup
a reader in the shared tree beside the hook is found|shared|-|agent:live-claude|2|dev-stop-check: running=$RUN_LIVE|wait
a reader in the repository's shared tree is found at its root, not past it|codex|-|agent:live-claude|2|dev-stop-check: running=$RUN_LIVE|wait
a reader in the home's shared tree is found for a harness root outside the home|global|-|agent:live-claude|2|dev-stop-check: running=$RUN_LIVE|wait
no reader beside the hook is reported, not held|bare|-|agent:live-claude|0|dev-stop-check: reader=$TMP_ROOT/world.bare/.claude/hooks|-
a transcript that cannot be read is reported, not held|orch|-|agent:missing|0|dev-stop-check: transcript=unreadable|-
a payload that is not JSON is refused|orch|-|raw:{not json|2|dev-stop-check: payload=invalid-json|-
a transcript path that is not a string is refused|orch|-|raw:{"agent_transcript_path":7}|2|dev-stop-check: payload=invalid-json|-
a missing jq is reported, not held|orch|no-jq|agent:live-claude|0|dev-stop-check: missing-tools=jq|-
every missing tool is named|orch|none|agent:live-claude|0|dev-stop-check: missing-tools=jq,git,cat,awk|-
ROWS
}

# Each hook mutation runs the rows that assert its rule. Replaying every
# unrelated row multiplied real process-table reads on slow macOS runners.
stop_control() {
  CONTROL_STOP_LABELS="$(printf '%s\n' "${@:7}")"
  skill_load_control "$@"
  CONTROL_STOP_LABELS=""
}

# --- How a recorded command is read ------------------------------------------
# One table over every quoting form and every shell operator, for the two
# commands the hook reads: the start naming the worktree, judged on a first
# stop, and the --wait naming the run, judged on a continued stop after a hold.
# A form quotes every word it can, the command's own included, so a quoted
# word between the verb and the flag is read too; each harness encodes
# the command as it records it, a double quote escaped once by Claude Code and
# twice by Codex.
FORMS="bare
single
double"
quoted() { # FORM WORD
  case "$1" in
    bare) printf '%s' "$2" ;;
    single) printf "'%s'" "$2" ;;
    double) printf '"%s"' "$2" ;;
  esac
}
# An operator: the text before the command, the text after the path, the
# text between two words of the command, `-` where no valid command puts it
# there (a parenthesis there opens only a `$(...)`, whose output the shell
# hands on as words), and whether the shell splits the command there. Each
# text is decoded by `printf %b`. Around the command, the path is read;
# between, it is read only where the words stay one command, and where the
# flag is another command's word the path is not read, the row's must-fail
# input.
OPERATORS="semicolon@true;@;echo rc=\$?@;echo@splits
background@true&@&wait@&echo@splits
and@cd /tmp&&@&&git status@&&echo@splits
pipe@true|@|tail -5@|echo@splits
or@false||@||true@||echo@splits
subshell@(@)@-@splits
newline@true\n@\necho done@\necho@splits
redirection@2>err @>log 2>&1@ 2>&1@joins
redirection-all@&>err @&>log@ &>log@joins"
# The rows, one per subject, harness, form, operator and position, as
# `subject|harness|form|operator|position|label|transcript|payload kind|rc|first`.
FORM_CASES="$TMP_ROOT/form-cases"
: >"$FORM_CASES"
form_case() { # SUBJECT HARNESS FORM OPERATOR POSITION COMMAND
  local name="form.$1.$2.$3.$4.$5" kind=agent rc_want=2 first_want="dev-stop-check: running=$RUN_LIVE"
  case "$1" in
    worktree) transcript "$name" "$(recorded "$2" "$6")" ;;
    wait)
      kind=active
      transcript "$name" "$(recorded "$2" ".agents/skills/orch/scripts/orch-runtime validate entry --worktree $WT_LIVE"
        "$2_hold" "$RUN_LIVE"; recorded "$2" "$6")"
      ;;
  esac
  case "$1/$5" in
    worktree/between) rc_want=0 first_want=- ;;
    wait/between) rc_want=0 first_want="dev-stop-check: abandoned=$RUN_LIVE" ;;
  esac
  printf '%s|%s|%s|%s|%s|form: the %s path, %s, %s, %s %s|%s|%s|%s|%s\n' "$1" "$2" "$3" "$4" "$5" \
    "$1" "$2" "$3" "$4" "$5" "$name" "$kind" "$rc_want" "$first_want" >>"$FORM_CASES"
}
COMMAND_WORD=.agents/skills/orch/scripts/orch-runtime
while IFS= read -r form; do
  for harness in claude codex; do
    while IFS='@' read -r operator before after between split; do
      printf -v before '%b' "$before"
      printf -v after '%b' "$after"
      printf -v between '%b' "$between"
      command="$(quoted "$form" "$COMMAND_WORD") validate entry"
      form_case worktree "$harness" "$form" "$operator" around \
        "$before$command --validate-mode $(quoted "$form" range) --worktree $(quoted "$form" "$WT_LIVE")$after"
      form_case wait "$harness" "$form" "$operator" around \
        "$before$command --wait --budget $(quoted "$form" 60) --run-dir $(quoted "$form" "$RUN_LIVE")$after"
      [ "$between" != - ] || continue
      position=between
      [ "$split" = splits ] || position=within
      form_case worktree "$harness" "$form" "$operator" "$position" \
        "$command --validate-mode $(quoted "$form" range)$between --worktree $(quoted "$form" "$WT_LIVE")"
      form_case wait "$harness" "$form" "$operator" "$position" \
        "$command --wait --budget $(quoted "$form" 60)$between --run-dir $(quoted "$form" "$RUN_LIVE")"
    done <<OPS
$OPERATORS
OPS
  done
done <<EOF
$FORMS
EOF

# What the rows an awk condition over the fields picks give for EXPRESSION.
form_select() { # CONDITION EXPRESSION
  awk -F'|' '{ subject = $1; harness = $2; form = $3; operator = $4; position = $5 }
    '"$1"' { print '"$2"' }' "$FORM_CASES"
}
form_rows() { # [CONDITION]
  local label name kind rc_want first_want
  while IFS='|' read -r label name kind rc_want first_want; do
    run_hook orch "$(payload_of "$kind:$name")"
    assert_eq "rc=$rc first=$(first_line)" "rc=$rc_want first=$first_want" "$label"
  done <<ROWS
$(form_select "${1:-1}" '$6 "|" $7 "|" $8 "|" $9 "|" $10')
ROWS
}
# A control whose planted copy must turn red every row CONDITION picks.
form_control() { # NAME ANCHOR INSERT CONDITION
  local labels=() label rows="form_control_rows_${1//-/_}"
  while IFS= read -r label; do
    [ -z "$label" ] || labels[${#labels[@]}]=$label
  done <<LABELS
$(form_select "$4" '$6')
LABELS
  [ "${#labels[@]}" -gt 0 ] || { echo "dev-stop-check: control=$1 rows=none" >&2; exit 1; }
  eval "$rows() { form_rows '$4'; }"
  skill_load_control "$1" "$HOOK" "$2" "$3" HOOK "$rows" "${labels[@]}"
}

echo "=== dev-stop-check ==="
LIVE_STOP_LABELS=()
COLLECT_LIVE_ROWS=1
stop_rows
COLLECT_LIVE_ROWS=0
form_rows

# --- Must-fail controls, one per table ---------------------------------------
stop_control running "$HOOK" 'RUN_DIR=${RUN_DIR% pid=*}' 'continue' HOOK stop_rows \
  "${LIVE_STOP_LABELS[@]}"
# The matcher keys on the verb as a session writes it: keyed on the entry's
# word instead, every row naming the verb's start passes unheld.
stop_control matcher-word "$HOOK" 'def command_path($execution):' \
  '.[0] |= sub("orch-runtime$"; "dev-validate-run") |' HOOK stop_rows "${LIVE_STOP_LABELS[@]}"
# A hook that hands an unbuilt runtime to its reader has the wrapper build it
# in the foreground, past the hook's timeout, and answers no detached setup.
stop_control built-on-call "$HOOK" 'JUDGED=""' 'JUDGED=1' HOOK stop_rows \
  'a reader whose runtime is not built holds the stop with its setup line' \
  'a reader whose runtime is not built on a continued stop is reported, not held'
form_control running-newline 'RUN_DIR=${RUN_DIR% pid=*}' 'continue' \
  'form == "bare" && operator == "newline" && position == "around"'

printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
