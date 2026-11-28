#!/usr/bin/env bash
# ---
# name: dev-stop-check
# event: SubagentStop
# matcher:
# description: Blocks a subagent's stop while a validation run it started is still going, naming the `orch-runtime validate entry --wait --run-dir <run dir>` command to run next, because a subagent whose turn has ended is not woken when the run ends and its round is left with a verdict on disk and no commit. Reads the subagent's own transcript from the payload's `agent_transcript_path` when that key is present, otherwise `transcript_path`. Claude Code Bash and direct Codex shell calls identify the worktree from the literal absolute `--worktree` operand of `orch-runtime validate entry` at a shell command head. Hosted Codex requires a completed native execution record for a single Bash invocation of that command, with an optional leading environment assignment and the orch `state=started` receipt for its run. A shell that yields before native command completion has no such receipt available to this hook. The run must be the one orch's `orch-runtime validate entry --live --worktree` reports there. A stop whose transcript names no such worktree, a worktree since removed, or no run still going passes silently. On `stop_hook_active` true, the harness's continued stop, a live run passes with an `abandoned=<run dir>` notice only where the transcript holds this hook's last hold for that run and no `orch-runtime validate entry --wait --run-dir <that run dir>` call after it, the run dir read as the worktree is; every other live run is held as on a first stop. The harness records each hold in the transcript, so each further hold costs the subagent one bounded wait and the stops cannot spin. An `orch-runtime` that cannot say whether a run is going holds the stop at exit 2 with its own words, and on a continued stop is reported at exit 0 instead; where its runtime is not built for its sources the hook calls it not at all, starts its build through orch's `scripts/setup --detach` and holds or reports the stop the same way with that setup's line. The `orch-runtime` read comes from this hook's own install; a missing reader, a transcript that cannot be read and a missing tool are reported under their own key at exit 0, since the subagent can do nothing about them. Not run on copilot: its subagentStop names the lead's transcript, not the subagent's, so the worktree a subagent validated in cannot be read. Not run on pi: Pi 1.0.0's extension `types.ts` has no subagent event. Not run on gemini: it has no SubagentStop event. Not run on antigravity: it has no SubagentStop event.
# summary: Stops a coding agent from finishing while the validation run it started is still going, and hands it the command that waits for the verdict.
# safety: Reads the payload and the subagent's transcript, runs `git rev-parse` in the session's directory, and runs orch's `orch-runtime validate entry --live`, which reads the worktree's run directories and the process table; it writes nothing, except that where that runtime is not built for its sources, read through agent-runtime's `lib/key.sh`, it runs orch's `scripts/setup --detach` instead, which starts the build in the background. jq is required to read the payload. Exit 2 is one of three holds: a run still going, naming the run and the `--wait` command that ends the block; an `orch-runtime` that cannot answer, naming the worktree and that reader's own words, or the detached setup's line where its runtime is not built; and a payload that cannot be read or is not JSON, naming neither. Every line opens with `dev-stop-check: <key>=<value>`; what a command this hook runs writes is captured at the site and replayed under that line.
# timeout: 30
# harnesses: [claude, codex, opencode, cursor]
# requires-skills: [orch]
# ---

set -euo pipefail

# Paths are matched by byte ranges below.
export LC_ALL=C

# What the lines name, empty until each is known.
TRANSCRIPT_FIELD=""
TRANSCRIPT=""
WORKTREE=""
ACTIVE=""

# Every line this hook writes, and the only place its text lives. The first
# line is `dev-stop-check: <key>=<value>`; the English follows it, and then the
# cause a command this hook ran wrote, captured at the site.
message() { # KEY VALUE [DETAIL]
  {
    printf 'dev-stop-check: %s=%s\n' "$1" "$2"
    case "$1" in
      missing-tools)
        echo "the commands ${2//,/, } are required to read the hook payload and the transcript and are not on PATH, so this stop was not checked for a validation run still going"
        ;;
      payload)
        echo "the hook payload could not be read, or a field it reads is not a string; refusing rather than skipping the check"
        ;;
      transcript)
        echo "the payload's $TRANSCRIPT_FIELD [$TRANSCRIPT] could not be read, so this stop was not checked for a validation run still going"
        ;;
      reader)
        echo "orch's orch-runtime is not installed with this hook, so this stop was not checked for a validation run still going; install the orch skill in the same scope"
        ;;
      running)
        echo "the validation run you started in $WORKTREE is still going. A subagent whose turn has ended is not woken when it ends, so its verdict would reach nobody and the round would be left uncommitted. Wait for it, repeating while it prints state=running:"
        printf '%s validate entry --wait --run-dir %s\n' "$READER" "$2"
        echo "then finish the round from the verdict it prints."
        ;;
      abandoned)
        echo "the validation run you started in $WORKTREE is still going, and this stop was already held for it with no --wait call on it since, so it passes: the run's verdict reaches nobody and the round is left uncommitted until it is recovered."
        ;;
      unread)
        printf 'orch-runtime validate entry could not say whether a validation run is still going in %s. If you started one there, wait for it with %s validate entry --wait --run-dir <the run-dir its state=started line printed>' "$2" "$READER"
        if [ "$ACTIVE" = true ]; then echo .; else echo '; otherwise stop again.'; fi
        ;;
    esac
    [ -z "${3:-}" ] || printf '%s\n' "$3"
  } >&2
}

refuse() { # KEY VALUE [DETAIL]
  message "$@"
  exit 2
}

# A gap the subagent cannot close is reported, never held: a refusal it can do
# nothing about would hold every stop (hooks/AGENTS.md).
notice() { # KEY VALUE [DETAIL]
  message "$@"
  exit 0
}

MISSING=""
for dependency in jq git cat awk; do
  command -v "$dependency" >/dev/null 2>&1 || MISSING="$MISSING,$dependency"
done
[ -z "$MISSING" ] || notice missing-tools "${MISSING#,}"

INPUT=$(cat 2>&1) || refuse payload unreadable "$INPUT"

# The transcript is the subagent's own: Claude Code and Codex send it as
# `agent_transcript_path` beside a `transcript_path` naming the parent
# session's, and Codex sends the key null for a thread with no rollout, which
# reads as empty and is reported below.
FIELDS=$(printf '%s' "$INPUT" | jq -r '
  def str($v): if $v == null then "" elif ($v | type) == "string" then $v else error("not a string") end;
  (if has("agent_transcript_path") then "agent_transcript_path" else "transcript_path" end) as $field |
  [$field, str(.[$field]), (.stop_hook_active == true | tostring)] | @tsv' 2>/dev/null) ||
  refuse payload invalid-json
TAB=$'\t'
TRANSCRIPT_FIELD=${FIELDS%%"$TAB"*}
REST=${FIELDS#*"$TAB"}
TRANSCRIPT=${REST%%"$TAB"*}
ACTIVE=${REST#*"$TAB"}

if [ ! -r "$TRANSCRIPT" ] || [ ! -f "$TRANSCRIPT" ]; then
  notice transcript unreadable
fi

# Codex SubagentStop supplies the child transcript path with no tool history.
# Nested Bash PostToolUse has the command and result earlier, but reaching
# SubagentStop through it requires persisting that result for the worker.
# See https://learn.chatgpt.com/docs/hooks#tool-calls-from-code-mode.
# The Codex 0.172.0 hosted probe recorded the completed CommandExecution
# item below. A shell that yields before command completion has no such
# record yet. The outer JavaScript and its output can contain arbitrary text.
# Keep the transcript line number even for multiline shell source, so waits
# and holds can be compared in their original order.
transcript_paths() { # worktree | wait | hold
  local found
  found=$(jq -nr --arg kind "$1" '
    def shell_calls:
      if .type == "assistant" then
        .message.content | arrays | .[] |
        select(.type == "tool_use" and .name == "Bash") | .input.command | strings | [., null]
      elif .type == "response_item" then
        .payload | select(.type == "function_call" and .name == "exec_command") |
        .arguments | strings | fromjson? | .cmd | strings | [., null]
      elif .type == "event_msg" then
        .payload | select(.type == "item_completed") | .item |
        select(.type == "CommandExecution" and .source == "unified_exec_startup") |
        . as $execution | .command | arrays | select(length == 3 and
          (.[0] | strings | test("(^|/)bash$")) and (.[1] | IN("-lc", "-c"))) |
        .[2] | strings | [., $execution]
      else empty end;

    # Read literal shell words and flat lists without evaluating the source.
    # Quoted and escaped operators stay inside words. Unknown shell syntax
    # gives no evidence, so nested source cannot supply a command head.
    def token:
      match("\\A(?<space>[ \t]+)|\\A(?<comment>#[^\n]*)|"
        + "\\A(?<redirect>[0-9]*(?:<<<|<<-|<<|<&|>&|>>|<>|>\\||[<>])|[&]>{1,2})|"
        + "\\A(?<separator>[&;|()\n])|"
        + "\\A(?<word>(?:\u0027[^\u0027]*\u0027|\"(?:[^\"\\\\$`]|\\\\[\\s\\S]|\\$(?![({]))*\""
        + "|\\\\[\\s\\S]|\\$(?![({\u0027\"])|[^ \t\n&;|()<>\u0027\"\\\\$`])+)|"
        + "\\A(?<unknown>[\\s\\S])")
      | .captures[] | select(.string != null);
    def unquote:
      if test("^(?:\u0027[^\u0027]*\u0027|\"[^\"]*\")\\z") then .[1:-1] else . end;
    def skip_here($documents):
      reduce $documents[] as [$delimiter, $strip_tabs] (.;
        (if . == null then null
        else split("\n") |
          map(if $strip_tabs then sub("^\t+"; "") else . end) |
          index($delimiter) as $delimiter_index |
          if $delimiter_index == null then null else $delimiter_index + 1 end
        end) as $lines |
        if $lines == null then null else split("\n")[$lines:] | join("\n") end);
    def commands($native):
      {rest: ., words: [], commands: [], documents: [], redirect: null, depth: 0, unknown: false}
      | until(.rest == "" or .unknown;
          (.rest | token) as $tok |
          .rest |= .[($tok.length):] |
          if $tok.name == "space" or $tok.name == "comment" then .
          elif $tok.name == "word" then
            if .redirect != null then
              if (.redirect | test("^[0-9]*<<-?$")) then
                .documents += [[($tok.string | unquote), (.redirect | endswith("-"))]]
              else . end | .redirect = null
            elif .words == [] and ($tok.string | test("^[a-zA-Z_][a-zA-Z_0-9]*\\+?=")) then .
            elif .words == [] and ($tok.string | IN("{", "}", "if", "while", "until",
              "for", "select", "case", "function", "coproc", "[[")) then .unknown = true
            else .words += [($tok.string | unquote)] end
          elif $tok.name == "redirect" and .redirect == null then .redirect = $tok.string
          elif $tok.name != "separator" or .redirect != null or
            ($native and $tok.string != "\n") then .unknown = true
          elif $tok.string == "(" and .words != [] then .unknown = true
          else
            if $tok.string == "(" then .depth += 1
            elif $tok.string == ")" then .depth -= 1
            else . end |
            .commands += [.words] | .words = [] |
            if $tok.string == "\n" and .documents != [] then
              .documents as $documents | .rest |= skip_here($documents) |
              .unknown = (.rest == null) | .documents = []
            else . end
          end)
      | select(.unknown == false and .redirect == null and .documents == [] and .depth == 0)
      | (.commands + [.words] | map(select(length > 0)))
      | select($native == false or length == 1) | .[];
    def path:
      strings | select(test("^/[^[:space:]\"\u0027\\\\&;|()<>$`*?\\[{}]+\\z"));
    # Codex combines stderr and stdout here. An orch setup or option notice
    # can precede the start receipt. Follow, inspection and refusal results
    # lack the receipt with matching run-dir, log and sentinel paths.
    def started_run:
      strings | capture("(?:\\A|\\n)state=started run-dir=(?<dir>[^[:space:]]+)"
        + " log=\\k<dir>/log sentinel=\\k<dir>/exit(?: |\\n|\\z)") | .dir | path;
    def command_path($execution):
      select((.[0] | strings | test("(^|/)orch-runtime$")) and .[1:3] == ["validate", "entry"])
      | .[3:]
      | if $kind == "worktree" then
          index("--worktree") as $flag | select($flag != null) |
          (.[$flag + 1] | path) as $worktree |
          if $execution == null then
            select(all(.[]; IN("--help", "-h", "--live", "--stop", "--record") | not)) | [$worktree]
          else
            $execution.aggregated_output | started_run | [$worktree, .]
          end
        else
          index("--wait") as $wait | index("--run-dir") as $flag |
          select($wait != null and $flag != null and $wait < $flag) | .[$flag + 1] | path | [.]
        end;
    foreach inputs as $record (0; . + 1;
      . as $line | $record |
      (if $kind == "hold" then
        tojson | match("dev-stop-check: running=(/[^[:space:]\"\\\\]+)"; "g") |
        .captures[0].string | path | [.]
      else shell_calls as [$source, $execution] |
        $source | select(contains("orch-runtime")) |
        commands($execution != null) | command_path($execution)
      end)
      | ([$line] + .) | join(" "))' "$TRANSCRIPT" 2>&1) || {
      printf '%s\n' "$found"
      return 2
    }
  [ -n "$found" ] || return 1
  printf '%s\n' "$found"
}

# The last transcript line giving PATH for KIND, 0 for none, or
# transcript_paths' failure and its words.
last_line() { # KIND PATH
  local found rc=0
  found=$(transcript_paths "$1") || rc=$?
  case "$rc" in
    0) printf '%s\n' "$found" | awk -v path="$2" '$2 == path { at = $1 } END { print at + 0 }' ;;
    1) echo 0 ;;
    *)
      printf '%s\n' "$found"
      return "$rc"
      ;;
  esac
}

# Every worktree with start evidence, newest first and each once. Legacy
# Bash calls can name just the worktree (Claude can record an output file
# when the call times out). A hosted native start also names its exact run.
rc=0
MENTIONS=$(transcript_paths worktree) || rc=$?
case "$rc" in
  0) ;;
  1) exit 0 ;;
  *) notice transcript unread "$MENTIONS" ;;
esac
WORKTREES=$(printf '%s\n' "$MENTIONS" | awk '{ seen[NR] = $2 }
  END { for (i = NR; i > 0; i--) if (!done[seen[i]]++) print seen[i] }')

unset GIT_DIR GIT_WORK_TREE GIT_COMMON_DIR GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES
ROOT=$(git rev-parse --show-toplevel 2>/dev/null) || ROOT=""

# orch-runtime comes from this hook's own install, by the walk
# hooks/lane-mail-check.sh owns for its reader, copied here since each hook is
# installed as one file: from the hook's physical directory
# up five levels, stopping at the open repository's root and after the home
# directory, each level's `skills/` and shared `.agents/skills/` tree; then the
# home's shared tree, for a harness root moved out of the home; then the
# repository's own copy, only where this hook is installed in that repository.
SCRIPT=orch/scripts/orch-runtime
case "${BASH_SOURCE[0]}" in
  */*) HOOK_DIR=${BASH_SOURCE[0]%/*} ;;
  *) HOOK_DIR=. ;;
esac
HOOK_DIR=$(cd -P -- "$HOOK_DIR" 2>/dev/null && pwd -P) || HOOK_DIR=""
HOME_DIR=$(cd -P -- "${HOME:-/}" 2>/dev/null && pwd -P) || HOME_DIR=""
AT=$HOOK_DIR
READER=""
LEVELS=0
while [ -n "$AT" ] && [ "$LEVELS" -lt 5 ] && [ "$AT" != "$ROOT" ] && [ "$AT" != / ]; do
  for candidate in "$AT/skills/$SCRIPT" "$AT/.agents/skills/$SCRIPT"; do
    if [ -x "$candidate" ]; then
      READER=$candidate
      break
    fi
  done
  { [ -z "$READER" ] && [ "$AT" != "$HOME_DIR" ]; } || break
  AT=${AT%/*}
  [ -n "$AT" ] || AT=/
  LEVELS=$((LEVELS + 1))
done
if [ -z "$READER" ] && [ -n "$HOME_DIR" ] && [ "$HOME_DIR" != "$ROOT" ] \
  && [ -x "$HOME_DIR/.agents/skills/$SCRIPT" ]; then
  READER="$HOME_DIR/.agents/skills/$SCRIPT"
fi
if [ -z "$READER" ] && [ -n "$ROOT" ] && [ -x "$ROOT/.agents/skills/$SCRIPT" ]; then
  case "$HOOK_DIR" in
    "$ROOT"/*) READER="$ROOT/.agents/skills/$SCRIPT" ;;
  esac
fi
[ -n "$READER" ] || notice reader "${HOOK_DIR:-unlocatable}"

# unbuilt: 0 where the program READER runs for its sources is absent, read
# as the wrapper reads it, through agent-runtime's lib/key.sh beside the
# wrapper's physical directory; hooks/lane-mail-check.sh owns this read,
# copied here since each hook is installed as one file. The wrapper builds an
# absent program in the foreground where cargo is on PATH, past this hook's
# timeout, so an unbuilt runtime's build is started detached instead. A read
# that fails leaves the call to the wrapper, which says why.
unbuilt() (
  here=$(cd -- "${READER%/*}" 2>/dev/null && pwd -P) || exit 1
  key_lib=$here/../../agent-runtime/scripts/lib/key.sh
  [ -r "$key_lib" ] || exit 1
  refuse() { exit 1; }
  # shellcheck source=/dev/null
  . "$key_lib"
  runtime=$(cd -- "$here/../runtime" 2>/dev/null && pwd -P) || exit 1
  key=$(agent_runtime_key "$runtime" 2>/dev/null) || exit 1
  [ ! -x "$(agent_runtime_cache)/bin/orch-runtime-$key" ]
)
JUDGED=""

while IFS= read -r WORKTREE; do
  # A worktree since removed holds no run directory, so no run to wait on.
  [ -d "$WORKTREE" ] || continue
  if [ -z "$JUDGED" ] && unbuilt; then
    BUILD=$("${READER%/*}/setup" --detach 2>&1) || :
    [ "$ACTIVE" != true ] || notice unread "$WORKTREE" "$BUILD"
    refuse unread "$WORKTREE" "$BUILD"
  fi
  JUDGED=1
  rc=0
  LIVE=$("$READER" validate entry --live --worktree "$WORKTREE" 2>&1) || rc=$?
  case "$rc" in
    0) ;;
    1) continue ;;
    *)
      # A continued stop is not held again on what the subagent cannot change.
      [ "$ACTIVE" != true ] || notice unread "$WORKTREE" "$LIVE"
      refuse unread "$WORKTREE" "$LIVE"
      ;;
  esac
  RUN_DIR=${LIVE#run-dir=}
  RUN_DIR=${RUN_DIR% pid=*}
  # The live run can be newer than the worker's hosted start in this tree.
  if ! printf '%s\n' "$MENTIONS" | awk -v tree="$WORKTREE" -v run="$RUN_DIR" '
    $2 == tree && (NF == 2 || $3 == run) { matched = 1; exit }
    END { exit !matched }'; then
    continue
  fi
  [ "$ACTIVE" = true ] || refuse running "$RUN_DIR"
  # A continued stop lets the run go only where this hook already held it and
  # no --wait call on it came after, so a subagent that stops without waiting
  # is let go and each further hold costs it one bounded wait. The harness
  # records the hold in the subagent's transcript, Claude Code as a user
  # message, Codex as a hook prompt, on one line with the --wait command it
  # names, which a wait on that line therefore does not follow; a hold another
  # hook made counts as none of this hook's.
  HELD=$(last_line hold "$RUN_DIR") || notice transcript unread "$HELD"
  WAITED=$(last_line wait "$RUN_DIR") ||
    notice transcript unread "$WAITED"
  { [ "$HELD" -gt 0 ] && [ "$WAITED" -le "$HELD" ]; } || refuse running "$RUN_DIR"
  notice abandoned "$RUN_DIR"
done <<EOF
$WORKTREES
EOF
