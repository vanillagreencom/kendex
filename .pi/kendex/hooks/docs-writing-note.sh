#!/usr/bin/env bash
# ---
# name: docs-writing-note
# event: PreToolUse
# matcher: Edit|MultiEdit|Write
# description: On the first Markdown edit of a session, hands the session the edited file's docs-writing type and the paths of that type's reference and example, as the commit-guards md-type lane installed in this hook's own scope routes them, once per session. The first line is `docs-writing-note: path=<file> type=<type>`, or `type=unclassified` naming the route table in docs-writing's SKILL.md. Later Markdown edits of the session, any other edit, a git-ignored file and a file outside a repository get nothing. Claude Code Bash edits are detected after successful tool calls by the companion docs-writing-bash-note, from tracked Markdown changes in git, including changes already dirty when the call began. A Claude Code subagent counts as its own session. Codex reports the edit as apply_patch, and the hook reads the patch's Add, Update, Move and Delete headers, excluding deleted files and taking a moved file by its destination; a Codex subagent shares its lead's session. Not run on copilot: preToolUse has no measured additionalContext delivery to the model. Not run on gemini: the BeforeTool edit payload and context delivery are unmeasured. Not run on opencode: it executes no hook commands. Not run on cursor: it reads hooks as advisory prose and executes no edit event. Not run on antigravity: its toolCall.args payload has no tool_input.file_path reader here.
# summary: Points the assistant at the docs-writing rules and example for the first Markdown file it edits in a session. Deleted files need no reminder, and every edit remains allowed.
# safety: Advisory reader. Reads the tool payload. After Bash, reads tracked Markdown status from git; a call with none costs one git read, and an existing session marker costs none. Uses the Pi carrier's registration for its install or runs `git rev-parse` in the session's directory to bound the other harnesses' install walk. Runs only the commit-guards md-type installed with this hook, never one found from the edited path; md-type reads the edited repository's installed docs-writing files as data and runs `git rev-parse` and `git check-ignore` there. Writes one marker file per session under the XDG state directory, and prunes markers older than 30 days. Missing tools, an unreadable payload, a missing judge or an unwritable marker produce a keyed notice at exit 0. Uses additionalContext on stdout because successful stderr does not reach the Claude Code model.
# timeout: 10
# harnesses: [claude, codex, pi]
# requires-skills: [docs-writing]
# requires: [docs-writing-bash-note]
# requires-on: [claude]
# reads-registration: true
# ---
# kendex: a pi-hooks carrier before 0.19.3 names no registration, so this
# render reads it from the path the registry spawned (docs/adapters/pi.md).
if [ -z "${KENDEX_HOOK_SCOPE+set}${KENDEX_HOOK_ROOT+set}" ]; then
  kendex_hook_at=${BASH_SOURCE[0]-}
  kendex_hook_tail='/kendex/hooks/docs-writing-note.sh'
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
  if [ "$kendex_hook_scope" = both ]; then
    printf '%s\n' 'kendex-hook-scope-overlap: hook=docs-writing-note carrier=pi-hooks>=0.19.3' 'The hook did not run, and the call goes ahead: PI_CODING_AGENT_DIR names this project'\''s .pi, so one Pi registry file is both the project'\''s and the global one, and this pi-hooks carrier does not say which registration started the hook. Update pi-hooks to 0.19.3 or later, which names the registration, or point PI_CODING_AGENT_DIR at a directory outside the project.'
    exit 0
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

# A reader failure must never refuse the edit, including an unexpected status.
trap 'status=$?; trap - EXIT; if [ "$status" -ne 0 ]; then notice payload reader-failed; fi; exit 0' EXIT

EVENT=PreToolUse
[ "${1:-}" != post-bash ] || EVENT=PostToolUse
NOTICE_PREFIX=""
notice() { # KEY VALUE [DETAIL]
  local text encoded bs=\\ q='"' octal char escaped
  printf -v text 'docs-writing-note: %s=%s' "$1" "$2"
  [ -z "${3:-}" ] || text="$text"$'\n'"$3"
  [ -z "$NOTICE_PREFIX" ] || text="$NOTICE_PREFIX"$'\n'"$text"
  # Builtins keep the advisory context available when jq is missing or broken.
  encoded=${text//"$bs"/"$bs$bs"}
  encoded=${encoded//"$q"/"$bs$q"}
  for octal in 001 002 003 004 005 006 007 010 011 012 013 014 015 016 017 \
      020 021 022 023 024 025 026 027 030 031 032 033 034 035 036 037; do
    printf -v char '%b' "\\0$octal"
    printf -v escaped '\\u%04x' "0$octal"
    encoded=${encoded//"$char"/$escaped}
  done
  printf '{"hookSpecificOutput":{"hookEventName":"%s","additionalContext":"%s"}}\n' "$EVENT" "$encoded"
}

MISSING=""
for dependency in jq cat; do
  command -v "$dependency" >/dev/null 2>&1 || MISSING="$MISSING,$dependency"
done
[ -z "$MISSING" ] || { notice missing-tools "${MISSING#,}"; exit 0; }

# Parsed fields use jq's stdout. Warnings on a successful read are not fields.
# On failure, return jq's diagnostic to the caller that owns the notice.
jq_result() {
  local diagnostic status
  diagnostic=$(jq "$@" 2>&1 1>&3 3>&-) || {
    status=$?
    printf '%s\n' "$diagnostic"
    return "$status"
  }
} 3>&1

# One jq read of stdin for every field, a unit separator between them. The
# last is the edited file or the patch, marked `ok`. Where jq cannot read the
# payload or that field, the mark is `raw` and the whole payload follows it,
# so jq names the fault in its own words where the field is used. Only after
# jq itself fails does cat say whether stdin could be read at all. Where it
# could, the words of jq are the cause.
FIELDS=$(jq_result -Rrs '
  . as $raw
  | (try (fromjson as $payload
      | [($payload.session_id, $payload.agent_id) | strings | select(length > 0)] as $key
      | [($payload.tool_name | strings) // "", ($key | join(".")), ($payload.cwd | strings) // ""]
      | map(sub("\n+$"; ""))
      | .[0] as $tool
      | . + (try ["ok", ($payload.tool_input
            | if $tool == "apply_patch" then .command
              elif $tool == "Edit" or $tool == "MultiEdit" or $tool == "Write" then .file_path
              else null end | strings) // ""]
          catch ["raw", $raw]))
    catch ["", "", "", "raw", $raw])
  | join("\u001f")') || {
  CAUSE=$(cat 2>&1 >/dev/null) || { notice payload unreadable "$CAUSE"; exit 0; }
  notice reader tool-name "$FIELDS"
  exit 0
}
SEPARATOR=$'\037'
TOOL=${FIELDS%%"$SEPARATOR"*} FIELDS=${FIELDS#*"$SEPARATOR"}
KEY=${FIELDS%%"$SEPARATOR"*} FIELDS=${FIELDS#*"$SEPARATOR"}
BASE=${FIELDS%%"$SEPARATOR"*} FIELDS=${FIELDS#*"$SEPARATOR"}
MARK=${FIELDS%%"$SEPARATOR"*} TARGETS=${FIELDS#*"$SEPARATOR"}
if [ "$MARK:$TOOL" = raw: ]; then
  TOOL=$(jq_result -r '.tool_name | strings | select(length > 0)' <<<"$TARGETS") ||
    { notice reader tool-name "$TOOL"; exit 0; }
  TOOL=""
fi
[ -n "$TOOL" ] || { notice payload invalid-json; exit 0; }

# One reminder per session: a Claude Code subagent carries its own agent_id
# and counts apart; a Codex subagent carries its lead's session_id.
KEY_STATE=ok
case "$KEY" in
  "") KEY_STATE=no-session-id ;;
  .* | *[!A-Za-z0-9._-]*) KEY_STATE=session-id-invalid ;;
esac
STATE_DIR="${XDG_STATE_HOME:-${HOME:-}/.local/state}/kendex/docs-writing-note"
if [ "$KEY_STATE" = ok ] && [ -e "$STATE_DIR/$KEY" ]; then exit 0; fi

# The edited files, one per line. apply_patch names them in its patch
# headers: Codex writes absolute paths there, and a relative one is read
# against the session's directory. A rename is an Update header followed at
# once by a Move header, and the file it leaves is the destination, so the
# pair yields that path alone.
[ -n "$BASE" ] || BASE=$PWD
ROOT=""
case "$TOOL" in
  Bash)
    [ "$EVENT" = PostToolUse ] || { notice payload unknown-tool; exit 0; }
    # Claude's PostToolUse payload names the command, not its outputs:
    # https://code.claude.com/docs/en/hooks#posttooluse-input
    # Porcelain -z preserves spaces/quoting; --no-renames leaves one record
    # per path. No changed Markdown costs one git read, including on unborn
    # branches. Existing dirty tracked docs also qualify for this reminder.
    TARGETS=$(git -C "$BASE" status --porcelain=v1 -z --untracked-files=no --no-renames -- ':(top)*.md' 2>&1 |
      jq_result -Rs '.') || {
      case "$TARGETS" in *"not a git repository"*) exit 0 ;; esac
      notice reader git-status "$TARGETS"; exit 0;
    }
    [ "$TARGETS" != '""' ] || exit 0
    TARGETS=$(jq_result -r 'split("\u0000")[] | select(length > 3) | select(.[0:2] | contains("D") | not) | .[3:]' <<<"$TARGETS") ||
      { notice reader git-status "$TARGETS"; exit 0; }
    [ -n "$TARGETS" ] || exit 0
    ROOT=$(git -C "$BASE" rev-parse --show-toplevel 2>&1) ||
      { notice reader git-root "$ROOT"; exit 0; }
    BASE=$ROOT
    ;;
  Edit | MultiEdit | Write)
    if [ "$MARK" = raw ]; then
      TARGETS=$(jq_result -r '.tool_input.file_path | strings | select(length > 0)' <<<"$TARGETS") ||
        { notice reader target "$TARGETS"; exit 0; }
    fi
    ;;
  apply_patch)
    if [ "$MARK" = raw ]; then
      TARGETS=$(jq_result -r '.tool_input.command | strings' <<<"$TARGETS") ||
        { notice reader target "$TARGETS"; exit 0; }
    fi
    TARGETS=$(printf '%s\n' "$TARGETS" | awk '
      function flush() { if (held != "") { print held; edited = 1 }; held = "" }
      /^\*\*\* Add File: / { flush(); print substr($0, 15); edited = 1; next }
      /^\*\*\* Update File: / { flush(); held = substr($0, 18); next }
      /^\*\*\* Move to: / { held = substr($0, 14); flush(); next }
      /^\*\*\* Delete File: / { flush(); deleted = 1; next }
      { flush() }
      END { flush(); if (deleted && !edited) exit 3 }' 2>&1) ||
      { [ "$?" -ne 3 ] || exit 0; notice reader patch-headers "$TARGETS"; exit 0; }
    ;;
  *) notice payload unknown-tool; exit 0 ;;
esac
[ -n "$TARGETS" ] || { notice payload no-file-path; exit 0; }
TARGET=""
while IFS= read -r candidate; do
  case "$candidate" in
    *.md)
      case "$candidate" in /*) ;; *) candidate="$BASE/$candidate" ;; esac
      TARGET=$candidate
      break
      ;;
  esac
done <<<"$TARGETS"
[ -n "$TARGET" ] || exit 0

# Pi's registration names its own skills. The parent of a global Pi root
# can be an unrelated checkout and cannot supply skills to that install.
HOOK_DIR=${BASH_SOURCE[0]%/*}
NATIVE_ROOT=""
SHARED_ROOT=""
# A registered Codex home can also end in kendex.
install_harness=unknown
case "${KENDEX_HOOK_SCOPE:-}:$HOOK_DIR" in
  :*/kendex/hooks | :kendex/hooks)
    if [[ "$HOOK_DIR" = "${CODEX_HOME:-}/hooks" ||
          ( "${CODEX_HOME:-}" = /* && "$HOOK_DIR" -ef "$CODEX_HOME/hooks" ) ]]; then
      install_harness=codex
    else
      install_harness=pi
    fi
    ;;
esac
case "${KENDEX_HOOK_SCOPE:-}:$install_harness" in
  global:* | project:*)
    HARNESS=pi
    pi_root=${KENDEX_HOOK_ROOT:-}
    if [ -n "$pi_root" ]; then
      if [ "$KENDEX_HOOK_SCOPE" = project ]; then
        NATIVE_ROOT="$pi_root/.pi"
        SHARED_ROOT="$pi_root"
      else
        NATIVE_ROOT="$pi_root"
        SHARED_ROOT=${HOME:-}
      fi
    fi
    ;;
  *:pi) HARNESS=pi ;; # An older Pi carrier supplies no install.
  *)
    # Other harnesses name the marker by the install directory. Their skill
    # walk stops at the repository or home and never uses catalog sources
    # from the repository root.
    HOOK_DIR=$(cd -- "$HOOK_DIR" 2>/dev/null && pwd -P) || HOOK_DIR=""
    case "$HOOK_DIR" in
      */.claude/hooks) HARNESS=claude ;;
      */.codex/hooks | "${CODEX_HOME:-/nonexistent}/hooks") HARNESS=codex ;;
      "") HARNESS=unknown ;;
      *) if [ "$install_harness" = codex ]; then HARNESS=codex; else HARNESS=source; fi ;;
    esac
    HOME_DIR=$(cd -- "${HOME:-/}" 2>/dev/null && pwd -P) || HOME_DIR=""
    [ -n "$ROOT" ] || ROOT=$(git -C "$BASE" rev-parse --show-toplevel 2>/dev/null) || ROOT=""
    ;;
esac
in_scope() { # SKILL — the skill's directory in this hook's install; 1 when none
  local at="$HOOK_DIR" levels=0 candidate
  if [ "$HARNESS" = pi ]; then
    for candidate in "${NATIVE_ROOT:+$NATIVE_ROOT/skills/$1}" "${SHARED_ROOT:+$SHARED_ROOT/.agents/skills/$1}"; do
      if [ -d "$candidate" ]; then
        printf '%s\n' "$candidate"
        return 0
      fi
    done
    return 1
  fi
  [ -n "$at" ] || return 1
  while [ "$levels" -lt 5 ] && [ "$at" != / ]; do
    for candidate in "$at/skills/$1" "$at/.agents/skills/$1"; do
      [ "$at" != "$ROOT" ] || [ "$candidate" = "$at/.agents/skills/$1" ] || continue
      if [ -d "$candidate" ]; then
        printf '%s\n' "$candidate"
        return 0
      fi
    done
    [ "$at" != "$ROOT" ] && [ "$at" != "$HOME_DIR" ] || break
    at=${at%/*}
    [ -n "$at" ] || at=/
    levels=$((levels + 1))
  done
  if [ -n "$HOME_DIR" ] && [ "$HOME_DIR" != "$ROOT" ] && [ -d "$HOME_DIR/.agents/skills/$1" ]; then
    printf '%s\n' "$HOME_DIR/.agents/skills/$1"
    return 0
  fi
  return 1
}

if [ "$KEY_STATE" != ok ]; then
  # With no usable session key the first edit cannot be known, so every
  # Markdown edit gets the route.
  NOTICE_PREFIX="docs-writing-note: payload=$KEY_STATE"
fi

ROUTE=""
ROUTE_STATUS=0
JUDGE=""
if GUARDS=$(in_scope commit-guards); then JUDGE="$GUARDS/scripts/md-type"; fi
# A project docs-writing install can use the user's shared md-type even
# when commit-guards was installed only at global scope.
if [ ! -f "$JUDGE" ] && [ "${KENDEX_HOOK_SCOPE:-}" = project ] &&
   [ -n "${KENDEX_HOOK_ROOT:-}" ] && [ -n "${HOME:-}" ]; then
  JUDGE="$HOME/.agents/skills/commit-guards/scripts/md-type"
fi
if [ -n "$JUDGE" ] && [ -f "$JUDGE" ]; then
  ROUTE=$("$BASH" "$JUDGE" --route "$TARGET" 2>&1) || ROUTE_STATUS=$?
else
  ROUTE_STATUS=judge-missing
fi
route_field() { # KEY — md-type's value for KEY
  local line
  while IFS= read -r line; do
    case "$line" in "md-type: $1="*) printf '%s' "${line#"md-type: $1="}"; return 0 ;; esac
  done <<<"$ROUTE"
  return 1
}
if [ "$ROUTE_STATUS" = 0 ]; then
  case "$(route_field route || true)" in
    ignored | outside-repo) exit 0 ;;
  esac
fi

# The marker is the record of a firing, written by the exclusive create that
# decides the session's one reminder, so a second call racing this one
# prints nothing.
MARKER_NOTE=""
if [ "$KEY_STATE" = ok ]; then
  NOW=$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null) || NOW=unknown
  created=0
  if (umask 077 && mkdir -p -- "$STATE_DIR") 2>/dev/null; then
    if (set -C; printf 'harness=%s session=%s path=%s at=%s\n' "$HARNESS" "$KEY" "$TARGET" "$NOW" >"$STATE_DIR/$KEY") 2>/dev/null; then
      created=1
    elif [ -e "$STATE_DIR/$KEY" ]; then
      exit 0
    fi
  fi
  if [ "$created" -eq 1 ]; then
    find "$STATE_DIR" -type f -mtime +30 -delete 2>/dev/null || MARKER_NOTE="docs-writing-note: marker=prune-failed"
  else
    MARKER_NOTE="docs-writing-note: marker=unwritable"
  fi
fi

ONCE="This note is shown once per session."
[ "$KEY_STATE" = ok ] || ONCE="This note repeats on each Markdown edit, because the payload names no usable session."
if [ "$ROUTE_STATUS" = 0 ] && TYPE=$(route_field type) && REFERENCE=$(route_field reference); then
  EXAMPLE=$(route_field example || true)
  DETAIL="Before you finish this Markdown edit, read $REFERENCE${EXAMPLE:+ and $EXAMPLE}. Check the file against them. $ONCE"
  notice path "$TARGET type=$TYPE" "$DETAIL${MARKER_NOTE:+$'\n'$MARKER_NOTE}"
  exit 0
fi
if [ "$ROUTE_STATUS" = 0 ] && SKILL_FILE=$(route_field skill); then
  notice path "$TARGET type=unclassified" "Before you finish this Markdown edit, find its type in the route table under ## Per file type in $SKILL_FILE, then read that type's reference and example. $ONCE${MARKER_NOTE:+$'\n'$MARKER_NOTE}"
  exit 0
fi

# No route: name why, and send the session to the route table in this
# scope's docs-writing.
SKILL_FILE=""
if DOCS=$(in_scope docs-writing); then SKILL_FILE="$DOCS/SKILL.md"; fi
if [ "$ROUTE_STATUS" = judge-missing ]; then
  KEYED_KEY=judge
  KEYED_VALUE=missing
  CAUSE="The commit-guards md-type lane is not installed in this hook's scope, so the file's type was not classified."
else
  KEYED_KEY=route
  KEYED_VALUE=failed
  CAUSE="md-type --route exited $ROUTE_STATUS:"$'\n'"$ROUTE"
fi
DETAIL="docs-writing-note: path=$TARGET"$'\n'"$CAUSE"$'\n'"Before you finish this Markdown edit, find its type in the route table under ## Per file type in ${SKILL_FILE:-the installed docs-writing SKILL.md}, then read that type's reference and example. $ONCE"
notice "$KEYED_KEY" "$KEYED_VALUE" "$DETAIL${MARKER_NOTE:+$'\n'$MARKER_NOTE}"
exit 0
