#!/usr/bin/env bash
# ---
# name: block-argv-kill
# event: PreToolUse
# matcher: Bash
# description: Refuse a command that kills processes by name or by argv pattern (`pkill`, `killall`), whatever flags follow. On a machine where several agents share one checkout and its worktrees, a pattern that matches a tool's name matches every lane running that tool, the caller's own shell included when its command line holds the pattern. Route the stop to the process owner and the job or service manager that started it. For a manual stop, the owner must use a retained process handle or a host-native stop that verifies the original launch identity at the point of signaling. Use the host process tools for diagnostics. A saved PID can refer to a different process even when the working directory matches. Leave the process running if the owner cannot verify its identity. Inside a tmux session (`TMUX` set), also refuse a `tmux kill-server` or `kill-session` that names no `-S` or `-L` socket: tmux then takes the server `TMUX` names, or under `env -u TMUX` its default socket, and either can be the server the caller's own session runs in, so the stop can end that session or others on it. Names `env -u TMUX tmux -S PATH` before the verb and tells the caller to keep the stop's own arguments after it. Inside an engine terminal (`AGENT_RUNTIME_TERMINAL` or `HC_TERMINAL_ID` set), also refuse an `hc server stop` or `hc server restart` that names no other core: hc then takes the core `HC_SOCKET`, its config file or its default names, which there is the caller's own, so the command acts on the caller's own terminal and every other terminal that core holds. Names `HC_SOCKET=PATH hc server <verb>`, PATH being the socket of the core the caller started. `hc exec` is read as a wrapper: its program and arguments meet these rules as a command of their own.
# summary: Stops a command that kills processes by name, which on a machine running several agents stops every lane using that tool; inside tmux, a tmux stop that names no socket; and inside an engine terminal, an `hc server stop` or `restart` that names no other core. The last two can act on the server or core your own session runs on, so the refusal asks you to name the one you started, and for a kill by name to have the process owner stop the process.
# safety: For the name rule, one regex over the raw command decides: a `pkill` or `killall` word between two word edges, wherever in the command it stands, a path prefix, a quote or a substitution around it included. Reading the word wherever it stands refuses a harmless command that merely spells it, an echo or a heredoc line included, and that is the accepted cost: it fails closed, so it stalls one command rather than ending another lane's run. A word is seen only where the command already spells it: a spelling the shell assembles from quotes or escapes (`p\kill`, `p'kill'`) is not seen here and reaches the shell, the frozen lexical-scanner class every guard in this directory declares. `kill`, `pgrep` and `ps` are not read, so the same hazard spelled as `kill $(pgrep -f …)` or `pgrep -f … | xargs kill` passes; the rule is the two verbs and the remedy directs the caller to the process owner. The tmux rule holds only while `TMUX` is set in the hook's environment, which the harness inherits from its pane. Each simple command, split at `;`, `&`, `|`, parentheses, backquotes and newlines, is read word by word: after a `tmux` word, its flags and the arguments of `-c`, `-f`, `-L`, `-S` and `-T`, then its command word; `kill-server` or `kill-session` there is refused unless a `-L` or `-S` flag came first; an `env -u TMUX` before `tmux` does not lift it, because tmux then takes its default socket. The command word ends the scan of its simple command, so the split is what finds a stop after an earlier tmux command on the same line. The same reading refuses `echo tmux kill-server`, and does not see a stop chained after `\;`, an abbreviated command name, a tmux the shell assembles at run time or one a script file runs. Missing tools or unreadable payload produce one keyed warning and allow the call. Every refusal opens with `block-argv-kill: <key>=<value>`; what a command this hook runs writes is captured at the site and replayed under that line, so nothing precedes the key. The engine rule holds only while `AGENT_RUNTIME_TERMINAL` or `HC_TERMINAL_ID` is set in the hook's environment. It splits the command as the tmux rule does; after an `hc` word, its flags, then `server` and its flags, `stop` or `restart` is refused unless an `HC_SOCKET=PATH` word came first in that simple command whose PATH is nonempty, contains no `$` or quote after the hook trims any leading and trailing quote from the word, opens with no `~`, and is not the socket `HC_TERMINAL_SOCKET` names, by spelling or by file. After `hc exec`, its flags and the values of `--on`, `--cwd`, `--env` and `--timeout` are skipped and the words after them are read afresh as a command, where an `HC_SOCKET=PATH` before `hc exec` does not reach them and that exec's own `--env HC_SOCKET=PATH` does. The same reading refuses `echo hc server stop` and does not see an `hc` under another name, such as the `herdr-core` binary it links to.
# timeout: 10
# ---
# kendex: a pi-hooks carrier before 0.19.3 names no registration, so this
# render reads it from the path the registry spawned (docs/adapters/pi.md).
if [ -z "${KENDEX_HOOK_SCOPE+set}${KENDEX_HOOK_ROOT+set}" ]; then
  kendex_hook_at=${BASH_SOURCE[0]-}
  kendex_hook_tail='/kendex/hooks/block-argv-kill.sh'
  kendex_hook_scope=''
  case ${kendex_hook_at//\\//} in
    */.pi"$kendex_hook_tail") kendex_hook_scope=project ;;
    *"$kendex_hook_tail") kendex_hook_scope=global ;;
  esac
  if [ "$kendex_hook_scope" = project ]; then
    kendex_hook_win=''
    case ${OSTYPE-} in msys* | cygwin* | win32*) kendex_hook_win=1 ;; esac
    kendex_hook_home=${HOME-}
    [ -z "$kendex_hook_win" ] || kendex_hook_home=${USERPROFILE-}
    kendex_hook_rest=${PI_CODING_AGENT_DIR-}
    kendex_hook_rest=${kendex_hook_rest#"${kendex_hook_rest%%[![:space:]]*}"}
    kendex_hook_rest=${kendex_hook_rest%"${kendex_hook_rest##*[![:space:]]}"}
    case $kendex_hook_rest in
      '~') kendex_hook_rest=$kendex_hook_home ;;
      '~/'*) kendex_hook_rest=$kendex_hook_home/${kendex_hook_rest:2} ;;
    esac
    kendex_hook_rest=${kendex_hook_rest//\\//}
    kendex_hook_lead=''
    if [ -z "$kendex_hook_win" ]; then
      case $kendex_hook_rest in /*) ;; *) kendex_hook_rest='' ;; esac
    else
      case $kendex_hook_rest in
        [A-Za-z]:/*) kendex_hook_lead=${kendex_hook_rest:0:2} kendex_hook_rest=${kendex_hook_rest:2} ;;
        //[!/]*/[!/]*) kendex_hook_lead=/ ;;
        *) kendex_hook_rest='' ;;
      esac
    fi
    kendex_hook_global=''
    if [ -n "$kendex_hook_rest" ]; then
      while [ -n "$kendex_hook_rest" ]; do
        kendex_hook_part=${kendex_hook_rest%%/*}
        case $kendex_hook_rest in */*) kendex_hook_rest=${kendex_hook_rest#*/} ;; *) kendex_hook_rest='' ;; esac
        case $kendex_hook_part in
          '' | .) ;;
          ..) kendex_hook_global=${kendex_hook_global%/*} ;;
          *) kendex_hook_global=$kendex_hook_global/$kendex_hook_part ;;
        esac
      done
      kendex_hook_global=$kendex_hook_lead${kendex_hook_global:-/}
    fi
    kendex_hook_pi=${kendex_hook_at//\\//}
    kendex_hook_pi=${kendex_hook_pi%"$kendex_hook_tail"}
    if [ -n "$kendex_hook_global" ] && [ "$kendex_hook_global" = "$kendex_hook_pi" ]; then
      kendex_hook_scope=global
      kendex_hook_project=${kendex_hook_pi%/.pi}
      case $kendex_hook_project in '' | [A-Za-z]:) kendex_hook_project=$kendex_hook_project/ ;; esac
      # The carrier's project: config.ts::walkProjectRoot from its cwd.
      kendex_hook_here=$(pwd -P 2>/dev/null) || kendex_hook_here=''
      while [ -n "$kendex_hook_here" ]; do
        [ ! -f "$kendex_hook_here/.kendex-lock.json" ] || break
        if [ "$kendex_hook_here" -ef "$kendex_hook_home" ]; then
          kendex_hook_here=''
          break
        fi
        for kendex_hook_marker in .claude .codex .opencode .cursor .pi .agents .gemini; do
          [ ! -d "$kendex_hook_here/$kendex_hook_marker" ] || break 2
        done
        case $kendex_hook_here in
          */?*)
            kendex_hook_here=${kendex_hook_here%/*}
            kendex_hook_here=${kendex_hook_here:-/}
            ;;
          *) kendex_hook_here='' ;;
        esac
      done
      if [ -n "$kendex_hook_here" ] && [ "$kendex_hook_here" -ef "$kendex_hook_project" ]; then
        kendex_hook_scope=both
      fi
    else
      kendex_hook_tail=/.pi$kendex_hook_tail
    fi
  fi
  case $kendex_hook_scope in
    project | global)
      kendex_hook_root=${kendex_hook_at:0:${#kendex_hook_at}-${#kendex_hook_tail}}
      case ${kendex_hook_root//\\//} in
        '') kendex_hook_root=${kendex_hook_at:0:1} ;;
        [A-Za-z]:) kendex_hook_root+=${kendex_hook_at:2:1} ;;
      esac
      case ${kendex_hook_root//\\//} in
        /* | [A-Za-z]:/*) export KENDEX_HOOK_SCOPE=$kendex_hook_scope KENDEX_HOOK_ROOT="$kendex_hook_root" ;;
      esac
      ;;
  esac
  unset kendex_hook_at kendex_hook_tail kendex_hook_scope kendex_hook_win kendex_hook_home \
    kendex_hook_rest kendex_hook_lead kendex_hook_global kendex_hook_part kendex_hook_pi \
    kendex_hook_project kendex_hook_here kendex_hook_marker kendex_hook_root
fi

set -euo pipefail
trap 'rc=$?; case $rc in 0 | 2) ;; *) refuse exit "$rc" ;; esac' EXIT

# The command as it was read, empty until the reader has it: the refusal quotes
# it, and a refusal can be reached before it is set.
COMMAND=""
# Every line this hook writes, and the only place its text lives. The first
# line is the contract a reader parses, `block-argv-kill: <key>=<value>`: a
# stable key for the condition and the value acted on — the missing tool, why
# the payload could not be read, or the verb the command spelled. The English
# explanation and the remedy follow on later lines.
# The keyed line stands first, at position 1. What a command this hook runs
# wrote is captured where the hook reads it and passed here as the cause, so
# it is replayed under the key rather than ahead of it.
refuse() { # KEY VALUE [CAUSE]
  printf 'block-argv-kill: %s=%s\n' "$1" "$2" >&2
  case "$1=$2" in
    missing-tools=*)
      echo "the commands ${2//,/, } are required to read the hook payload and are not on PATH; this check is unavailable" >&2
      ;;
    payload=unreadable)
      echo "the hook payload could not be read from stdin; this check is unavailable" >&2
      ;;
    payload=empty)
      echo "the hook payload is empty, which would read as an absent command; this check is unavailable" >&2
      ;;
    payload=invalid-json)
      echo "the hook payload is not valid JSON, or names a command that is not a string; this check is unavailable" >&2
      ;;
    refused=*)
      printf 'block-argv-kill: fix=ask-process-owner-to-stop\n' >&2
      echo "refusing a kill by process name or argv pattern:" >&2
      echo "  $COMMAND" >&2
      echo "On a shared machine the pattern matches every lane running that tool, and the caller's own shell when its command line holds the pattern." >&2
      echo "The owner can stop the process through the job or service manager that started it." >&2
      echo "For a manual stop, the owner must use a retained process handle or a host-native stop that verifies the original launch identity at the point of signaling." >&2
      echo "Use the host's process tools for diagnostics. A saved PID can refer to a different process even when the working directory matches." >&2
      echo "Leave the process running if the owner cannot verify its identity." >&2
      ;;
    tmux-socket=*)
      # One text for every refused input: the word reading cannot tell which
      # server tmux will choose or what a verb's flags end, so no line here
      # names an effect one input may not have, and the remedy re-spells none
      # of the command's words, which the split may have cut mid-redirect.
      printf 'block-argv-kill: fix=env -u TMUX tmux -S PATH %s\n' "$2" >&2
      echo "refusing a tmux stop that names no server:" >&2
      echo "  $COMMAND" >&2
      echo "This command names no server, so tmux chooses one: the server TMUX names, or with TMUX unset its default socket." >&2
      echo "Either can be the server your own session runs in, and a stop there ends your session or others on it." >&2
      echo "Name the server you started instead:" >&2
      echo "  env -u TMUX tmux -S PATH $2    PATH is the socket you gave tmux -S when you started it" >&2
      echo "  tmux -L NAME $2                NAME is the socket name you gave tmux -L" >&2
      echo "Keep the stop's own tmux arguments, such as -t TARGET or -a, after $2." >&2
      ;;
    hc-core=*)
      printf 'block-argv-kill: fix=HC_SOCKET=PATH hc server %s\n' "$2" >&2
      echo "refusing an engine server $2 that names no other core:" >&2
      echo "  $COMMAND" >&2
      echo "This command names no core, so hc takes the one HC_SOCKET, its config file's socket or its default names, and inside an engine terminal that is the core your own session runs on." >&2
      echo "A $2 there acts on your own terminal and on every other terminal that core holds." >&2
      echo "Name the core you started instead:" >&2
      echo "  HC_SOCKET=PATH hc server $2    PATH is the socket of the core you started, not the one your terminal runs on" >&2
      echo "Leave your own core to the person or service that runs it." >&2
      ;;
  esac
  # The cause a command this hook ran wrote, captured at the site and replayed
  # here: under the keyed line, never ahead of it.
  [ -z "${3:-}" ] || printf '%s\n' "$3" >&2
  case "$1" in
    refused | tmux-socket | hc-core | path) exit 2 ;;
    *)
      echo "Check skipped. Repair the hook installation, tools or payload adapter; retry the command." >&2
      exit 0 ;;
  esac
}

# jq is the only JSON reader. Without it the hook cannot check the command.
# The value names every dependency missing from PATH, in the order checked.
MISSING=""
for dependency in jq cat; do
  command -v "$dependency" >/dev/null 2>&1 || MISSING="$MISSING,$dependency"
done
[ -z "$MISSING" ] || refuse missing-tools "${MISSING#,}"

# cat's words are captured, not left to precede the refusal: on failure the
# substitution holds what it wrote, and the refusal replays it under the keyed
# line. A cat that succeeds is silent, so the payload is not mixed with a
# diagnostic on the passing side.
INPUT=$(cat 2>&1) || refuse payload unreadable "$INPUT"
# An empty payload is no payload: jq reads nothing from it and says nothing,
# which would pass as an absent command.
case "$INPUT" in
  *[![:space:]]*) ;;
  *) refuse payload empty ;;
esac

# A payload that does not parse, or that names a command which is not a
# string, produces a warning and allows the call. An absent command is the empty
# string and passes. The command is read where each harness carries it:
# `tool_input.command` (Claude Code, Codex, Gemini CLI and the Pi carrier), a
# bare `command`, or Copilot's `toolArgs.command`, whose `toolArgs` arrives as
# an object or as one JSON-encoded string. The null tests are spelled out
# because jq's `//` reads `false` as absent, and `false` is not a command
# either.
COMMAND=$(printf '%s' "$INPUT" \
  | jq -er 'def copilot: .toolArgs
             | if . == null then null elif type == "string" then fromjson else . end
             | if . == null then null elif type == "object" then .command else error end;
           if .tool_input.command != null then .tool_input.command
           elif .command != null then .command
           elif copilot != null then copilot
           else "" end
           | if type == "string" then . else error end' 2>/dev/null) ||
  refuse payload invalid-json

# The word between two edges: the ends of the command or any character an
# identifier cannot hold, so `/usr/bin/pkill`, `"pkill"` and `$(which pkill)`
# are the verb and `unpkill`, `pkill-wrapper` and `killall.log` are not. `=~`
# runs without REG_NEWLINE, so the edge classes admit a newline and a verb on
# the second line of a multi-line call is found; `^` alone would not reach it.
KILL_RE='(^|[^[:alnum:]_.-])(pkill|killall)($|[^[:alnum:]_.-])'

# The verb the command spelled is the second group of the regex above, the
# only one that carries it, so the first line names what was matched.
if [[ $COMMAND =~ $KILL_RE ]]; then
  refuse refused "${BASH_REMATCH[2]}"
fi

# With neither -S nor -L, tmux takes its server from $TMUX before TMUX_TMPDIR
# (tmux 3.7c, run recorded on KEN-4601), so inside a tmux session a stop that
# names no server reaches the caller's own: lane FLT-1418 ended on
# `TMUX_TMPDIR=$d tmux kill-server`. Unsetting TMUX names no server either:
# tmux then takes `${TMUX_TMPDIR:-/tmp}/tmux-UID/default`, the socket a plain
# `tmux` launch uses, which can be the caller's own. Only -L or -S names one.
# Each simple command, split at ; & | ( ) backquote and newline, is read word
# by word: tmux's flags, the argument each of -c -f -L -S -T takes, then its
# command word, which ends the scan of that simple command.
tmux_unnamed_stop() { # -> STOP_VERB set; status 0 when a stop names no server
  local segments=$COMMAND nl=$'\n' sep segment word i tmux_seen named want_arg
  local -a words
  for sep in ';' '&' '|' '(' ')' '`'; do segments=${segments//"$sep"/$nl}; done
  while IFS= read -r segment; do
    read -ra words <<<"$segment"
    tmux_seen=0 named=0 want_arg=0 i=0
    while [ "$i" -lt "${#words[@]}" ]; do
      word=${words[i]#[\"\']}
      word=${word%[\"\']}
      i=$((i + 1))
      if [ "$tmux_seen" = 0 ]; then
        case "$word" in tmux | */tmux) tmux_seen=1 ;; esac
      elif [ "$want_arg" = 1 ]; then
        want_arg=0
      elif [[ $word == -?* ]]; then
        [[ ! $word =~ ^-[2CDhlNuvV]*[LS] ]] || named=1
        [[ ! $word =~ ^-[2CDhlNuvV]*[cfLST]$ ]] || want_arg=1
      else
        case "$word" in
          kill-server | kill-session)
            if [ "$named" = 0 ]; then
              STOP_VERB=$word
              return 0
            fi ;;
        esac
        break
      fi
    done
  done <<<"$segments"
  return 1
}

# $TMUX is the hook's own environment, which the harness inherits from the
# pane the session runs in; unset, the caller's session runs on no tmux server
# for a stop to end.
if [ -n "${TMUX:-}" ] && tmux_unnamed_stop; then
  refuse tmux-socket "$STOP_VERB"
fi

# hc takes its core from HC_SOCKET, else the `socket` its config file names,
# else its HC_SESSION default (herdr-core 0.1.21 paths.rs, the order
# agent-runtime's host module reads), and `hc server` takes no core option.
# Inside an engine terminal that selection is the caller's own core, so a
# server stop or restart that names no other core acts on the caller's own
# terminal. Only an `HC_SOCKET=PATH` word in the same simple command names
# another, and only as a literal path that is not the socket Herdr handed the
# caller's terminal. `hc exec` runs its ARGV, with no shell, on the core's
# own environment and its `--env` pairs, so its words are read as a command of
# their own: an HC_SOCKET outside it does not reach them, and its own
# `--env HC_SOCKET=PATH` does.
names_other_core() { # PATH; status 0 when PATH is a literal socket other than the caller's
  case "$1" in '' | *'$'* | '~'* | *\"* | *\'*) return 1 ;; esac
  [ -n "${HC_TERMINAL_SOCKET:-}" ] || return 0
  [ "$1" != "$HC_TERMINAL_SOCKET" ] && ! [ "$1" -ef "$HC_TERMINAL_SOCKET" ]
}
hc_own_core_stop() { # -> HC_VERB set; status 0 when a server stop or restart names no other core
  local segments=$COMMAND nl=$'\n' sep segment word state named
  local -a words
  for sep in ';' '&' '|' '(' ')' '`'; do segments=${segments//"$sep"/$nl}; done
  while IFS= read -r segment; do
    read -ra words <<<"$segment"
    state=scan named=0
    for word in ${words[@]+"${words[@]}"}; do
      word=${word#[\"\']}
      word=${word%[\"\']}
      case "$state:$word" in
        scan:hc | scan:*/hc) state=hc ;;
        scan:HC_SOCKET=*) named=0; ! names_other_core "${word#HC_SOCKET=}" || named=1 ;;
        scan:*) ;;
        hc:server) state=server ;;
        hc:exec) state='exec' named=0 ;;
        hc:-*) ;;
        hc:*) break ;;
        server:stop | server:restart)
          [ "$named" = 1 ] || { HC_VERB=$word; return 0; }
          break ;;
        server:-*) ;;
        server:*) break ;;
        exec-env:*)
          state='exec'
          case "$word" in HC_SOCKET=*) named=0; ! names_other_core "${word#HC_SOCKET=}" || named=1 ;; esac ;;
        exec-value:*) state='exec' ;;
        exec:--env) state=exec-env ;;
        exec:--env=HC_SOCKET=*) named=0; ! names_other_core "${word#--env=HC_SOCKET=}" || named=1 ;;
        exec:--on | exec:--cwd | exec:--timeout) state=exec-value ;;
        exec:-*) ;;
        exec:*) case "$word" in hc | */hc) state=hc ;; *) state=scan ;; esac ;;
      esac
    done
  done <<<"$segments"
  return 1
}

# AGENT_RUNTIME_TERMINAL is the core and address a runtime launch recorded,
# the one mark that still names the core once confinement removes
# HC_TERMINAL_SOCKET; HC_TERMINAL_ID is the address Herdr hands every
# terminal, a session started by hand included. With neither, the caller's
# session runs on no core for a stop to end.
if [ -n "${AGENT_RUNTIME_TERMINAL:-}${HC_TERMINAL_ID:-}" ] && hc_own_core_stop; then
  refuse hc-core "$HC_VERB"
fi
