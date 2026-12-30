#!/usr/bin/env bash
# ---
# name: block-unsafe-rm
# event: PreToolUse
# matcher: Bash
# requires: [command-safety]
# description: Block plain rm on shared directory roots, globs directly under them, child paths with . or .. segments, and paths that start with a variable that may expand empty. Keep a private mktemp directory and remove it in the same shell call. Not run on antigravity: its required command-safety companion does not name antigravity, whose payload is toolCall.args.
# summary: Stops plain rm on shared directory roots, their direct globs or child paths with . or .. segments, and paths that start with a variable that may be empty. The refusal gives a safe cleanup pattern.
# safety: The operand scan checks plain rm. It excludes git rm, including commands with global Git options. Git rejects empty path arguments and paths outside the repository. Only a raw refusal starts the boundary parser. Masking requires one complete simple command whose words are literal: safe unquoted bytes, single-quoted text, or double-quoted text without expansions or escapes. A quoted-delimiter heredoc is data for cat with an optional literal output file. Python with a lone dash or a literal quoted -c program, with no other arguments or redirections, must also pass one closed string-program grammar: unprefixed string literals, assignments to names holding strings, string replacement with string arguments, and builtin print of a string. Only previously assigned string names may be read. Process starts, dynamic code, arbitrary calls or aliases, imports, other interpreters and all unknown Python syntax keep the original raw scan. Only whitespace may follow the command or closing delimiter. Inline or file programs with heredoc stdin, expanded words, multiple commands or heredocs, and all unproved syntax keep the original scan. The scan refuses plain rm on TMPDIR, TMP, TEMP, AGENT_TMPDIR or HOME roots, globs directly under them, and child paths containing . or .. segments, regardless of flags, including `${NAME:?…}`. Literal operands are compared as text against nonempty hook environment values, with trailing slashes ignored; no filesystem reads or glob expansion occur. Named child paths without . or .. segments pass this check. The empty-variable check refuses `$NAME`, `${NAME}` and `${NAME:-…}` roots; `${NAME:?…}` passes it. A redirection target is not an operand. This is not a full shell evaluator: aliases such as `D=$TMPDIR`, `${!NAME}`, cd followed by relative rm, split command names and line continuations can escape it. Every refusal opens with `block-unsafe-rm: <key>=<value>`; captured command output follows that line. Missing tools or unreadable payload produce one keyed warning and allow the call.
# ---
# kendex: a pi-hooks carrier before 0.19.3 names no registration, so this
# render reads it from the path the registry spawned (docs/adapters/pi.md).
if [ -z "${KENDEX_HOOK_SCOPE+set}${KENDEX_HOOK_ROOT+set}" ]; then
  kendex_hook_at=${BASH_SOURCE[0]-}
  kendex_hook_tail='/kendex/hooks/block-unsafe-rm.sh'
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
# line is the contract a reader parses, `block-unsafe-rm: <key>=<value>`: a
# stable key for the condition and the value acted on — the missing tool, why
# the payload could not be read, or the shape refused. The English explanation
# and the rewrites follow on later lines.
# The keyed line stands first, at position 1. What a command this hook runs
# wrote is captured where the hook reads it and passed here as the cause, so
# it is replayed under the key rather than ahead of it.
refuse() { # KEY VALUE [CAUSE]
  printf 'block-unsafe-rm: %s=%s\n' "$1" "$2" >&2
  case "$1=$2" in
    missing-tools=*)
      echo "the commands ${2//,/, } are required to read the hook payload and are not on PATH; this check is unavailable" >&2
      ;;
    payload=invalid-json)
      echo "the hook payload is not valid JSON, or names a command that is not a string; this check is unavailable" >&2
      ;;
    refused=shared-root)
      echo "This rm targets a shared root, its direct glob, or a child path with . or .. segments:" >&2
      echo "  $COMMAND" >&2
      echo 'The :? guard proves only that the variable is not empty.' >&2
      echo 'Keep d=$(mktemp -d) and remove "${d:?}" in the same shell call.' >&2
      ;;
    refused=recursive-rm)
      echo "This rm is on a path rooted at a variable that may be empty:" >&2
      echo "  $COMMAND" >&2
      echo "With the variable empty, the path collapses and the rm can remove from /." >&2
      echo "In Claude Code, the critical-path check prompts for a glob or trailing slash directly under such a variable;" >&2
      echo "that prompt waits two minutes in bypassPermissions mode, then denies the call." >&2
      echo "Rewrite so the path cannot collapse to / — either form is accepted:" >&2
      echo "  rm -- \"\${NAME:?}/file\"      (bash aborts if NAME is unset or empty)" >&2
      echo "  rm -- /absolute/literal/path" >&2
      echo "Keep the flags from your original command." >&2
      ;;
  esac
  # The cause a command this hook ran wrote, captured at the site and replayed
  # here: under the keyed line, never ahead of it.
  [ -z "${3:-}" ] || printf '%s\n' "$3" >&2
  case "$1" in
    refused | path) exit 2 ;;
    *)
      echo "Check skipped. Repair the hook installation, tools or payload adapter; retry the command." >&2
      exit 0 ;;
  esac
}

# jq is the only reader of the payload. Without it the command cannot be read,
# and a command this hook has not read cannot be shown to name a path that
# stays inside the working tree. jq leads so the world with no tools at all
# names it.
MISSING=""
for dependency in jq cat; do
  command -v "$dependency" >/dev/null 2>&1 || MISSING="$MISSING,$dependency"
done
[ -z "$MISSING" ] || refuse missing-tools "${MISSING#,}"

# jq reads the payload from stdin itself. Only after it fails does cat say
# whether stdin could be read at all, in its own words.
#
# A payload that does not parse, or that names a command which is not a
# string, produces a warning and allows the call. An absent command is the empty
# string and passes. The command is read where each harness carries it:
# `tool_input.command` (Claude Code, Codex, Gemini CLI and the Pi carrier), a
# bare `command`, or Copilot's `toolArgs.command`, whose `toolArgs` arrives as
# an object or as one JSON-encoded string. The null tests are spelled out
# because jq's `//` reads `false` as absent, and `false` is not a command
# either.
COMMAND=$(jq -er 'def copilot: .toolArgs
             | if . == null then null elif type == "string" then fromjson else . end
             | if . == null then null elif type == "object" then .command else error end;
           if .tool_input.command != null then .tool_input.command
           elif .command != null then .command
           elif copilot != null then copilot
           else "" end
           | if type == "string" then . else error end' 2>/dev/null) || {
  CAUSE=$(cat 2>&1 >/dev/null) || refuse payload unreadable "$CAUSE"
  refuse payload invalid-json
}

# These hooks ship as standalone scripts; command-safety's receiver decision
# depends on its environment-evidence parser and is not a callable interface.
# Keep the word/body boundary and the closed Python data grammar here, leaving
# the operand rules below alone. Both inline and stdin programs use this judge.
python_data_program() {
  # Only literal strings and previously assigned strings have a proved type.
  # The only calls are builtin print and str.replace with string arguments.
  # All other calls (process starts, dynamic code, aliases and unknown APIs),
  # imports, attributes, string prefixes and unrecognized grammar fail closed.
  # Tokenize the whole body once with jq, never scan shrinking shell suffixes.
  jq -en --arg program "$1" '
    def token: .tokens[.i];
    def take($value):
      if token.value == $value then .i += 1 else error("syntax") end;
    def atom:
      if token.kind == "string" then
        until(token.kind != "string"; .i += 1)
      elif token.kind == "name" and .strings[token.value] == true then .i += 1
      else error("unproved string") end;
    def expression:
      atom | until(token.value != ".";
        take(".") | take("replace") | take("(") | atom |
        take(",") | atom | take(")"));
    def statement:
      if token.kind == "name" and .tokens[.i + 1].value == "=" then
        token.value as $name | .i += 2 | expression | .strings[$name] = true
      elif token.value == "print" and .strings.print != true then
        .i += 1 | take("(") | expression | take(")")
      else expression end;
    # Triple quotes precede short strings. Escapes stay inside their string;
    # interpolation prefixes, comments and every unlisted byte remain gaps.
    [ $program | match(
      "(?<string>\"\"\"(?:[^\"\\\\]|\\\\[^\\r]|\"(?!\"\"))*\"\"\"|\u0027\u0027\u0027(?:[^\u0027\\\\]|\\\\[^\\r]|\u0027(?!\u0027\u0027))*\u0027\u0027\u0027|\"(?:[^\"\\\\\\r\\n]|\\\\[^\\r\\n])*\"|\u0027(?:[^\u0027\\\\\\r\\n]|\\\\[^\\r\\n])*\u0027)|(?<space>[ \\t]+)|(?<end>[;\\n])|(?<name>[A-Za-z_][A-Za-z0-9_]*)|(?<punct>[=.,()])";
      "g") ] as $matches |
    if ([$matches[].string] | join("")) != $program then false
    else
      {tokens: [$matches[] | .captures[] | select(.string != null) |
        {kind: .name, value: .string} | select(.kind != "space")],
       i: 0, strings: {}} |
      until(.i >= (.tokens | length);
        if token.kind == "end" then .i += 1
        else statement |
          if token == null or token.kind == "end" then . else error("tail") end
        end) | true
    end
  ' >/dev/null 2>&1
}

command_regions() {
  local LC_ALL=C
  local text=$1 i=0 n=${#1} c next value quoted remaining span op=""
  local delimiter="" strip_tabs=0 output="" line tabs found="" receiver count
  local program="" body_start body_end
  local words=() word_quotes=()
  # Mask only one complete simple data command. A literal word consists of
  # safe unquoted bytes, single-quoted bytes, or double-quoted bytes with no
  # expansion or escaping. Anything else leaves the whole raw scan intact.
  while [ "$i" -lt "$n" ]; do
    c=${text:$i:1}; next=${text:$((i + 1)):1}
    case "$c" in
      ' ' | $'\t') i=$((i + 1)); continue ;;
      $'\n') i=$((i + 1)); break ;;
      '<' | '>')
        [ -z "$op" ] || return 1
        op=$c; i=$((i + 1))
        if [ "$c$next" = '<<' ]; then
          op='<<'; i=$((i + 1))
          if [ "${text:$i:1}" = '-' ]; then op='<<-'; i=$((i + 1)); fi
        elif [ "$c" != '>' ]; then return 1; fi
        continue ;;
    esac
    value=""; quoted=""
    while [ "$i" -lt "$n" ]; do
      c=${text:$i:1}
      case "$c" in
        ' ' | $'\t' | $'\n' | '<' | '>') break ;;
        "'")
          remaining=${text:$((i + 1))}
          [[ $remaining == *"'"* ]] || return 1
          span=${remaining%%"'"*}
          value=$value$span; quoted=1; i=$((i + ${#span} + 2)) ;;
        '"')
          remaining=${text:$((i + 1))}
          [[ $remaining == *'"'* ]] || return 1
          span=${remaining%%'"'*}
          # These bytes are literal inside ordinary double quotes. The
          # positive class excludes every shell expansion and escape opener.
          [[ $span =~ ^[^\$\`\\]*$ ]] || return 1
          value=$value$span; quoted=1; i=$((i + ${#span} + 2)) ;;
        '\')
          next=${text:$((i + 1)):1}
          [[ $next =~ ^[A-Za-z0-9_./:=+-]$ ]] || return 1
          value=$value$next; quoted=1; i=$((i + 2)) ;;
        [A-Za-z0-9_./:=+-]) value=$value$c; i=$((i + 1)) ;;
        *) return 1 ;;
      esac
    done
    if [ -n "$op" ]; then
      case "$op" in
        '>') [ -z "$output" ] && [ -n "$value" ] || return 1; output=$value ;;
        '<<' | '<<-')
          [ -z "$delimiter" ] && [ -n "$quoted" ] || return 1
          [[ $value =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]] || return 1
          delimiter=$value
          [ "$op" != '<<-' ] || strip_tabs=1 ;;
      esac
      op=""
    else
      count=${#words[@]}; words[$count]=$value; word_quotes[$count]=$quoted
    fi
  done
  [ -z "$op" ] && [ "${#words[@]}" -gt 0 ] || return 1
  receiver=${words[0]##*/}; count=${#words[@]}
  # Inline programs leave stdin for the program to consume or pass to exec.
  # Heredoc masking therefore requires a stdin-program invocation, never an
  # inline or file program. cat may write one literal file, but no later
  # command can consume it in this masking grammar.
  case "$receiver" in
    cat) [ "$count" -eq 1 ] && [ -n "$delimiter" ] || return 1 ;;
    python | python3)
      [ -z "$output" ] || return 1
      if [ -n "$delimiter" ]; then
        [ "$count" -eq 2 ] && [ "${words[1]}" = '-' ] || return 1
      else
        [ "$count" -eq 3 ] && [ -n "${word_quotes[2]}" ] || return 1
        [ "${words[1]}" = '-c' ] || return 1
        program=${words[2]}
      fi ;;
    *) return 1 ;;
  esac
  if [ -n "$delimiter" ]; then
    # Consume each body as one byte-locale line stream, including its closing
    # delimiter. Only whitespace may follow the complete data command.
    body_start=$i
    while IFS= read -r line; do
      body_end=$i
      i=$((i + ${#line})); [ "$i" -ge "$n" ] || i=$((i + 1))
      tabs=$line
      if [ "$strip_tabs" = 1 ]; then
        while [[ $tabs == $'\t'* ]]; do tabs=${tabs#$'\t'}; done
      fi
      if [ "$tabs" = "$delimiter" ]; then found=1; break; fi
    done <<< "${text:$i}"
    [ -n "$found" ] || return 1
    program=${text:$body_start:$((body_end - body_start))}
  fi
  remaining=${text:$i}
  [[ $remaining =~ ^[[:space:]]*$ ]] || return 1
  if [ "$receiver" != cat ]; then
    python_data_program "$program" || return 1
  fi
  COMMAND=""
}

# The whole rule, built from named parts so each one is readable on its own.
# The parts count WHEREVER they stand in the command. There is no
# command-position test: one was tried, and a hand-written list of the keywords
# that may precede an rm is an enumeration of shell grammar — every revision of
# it named fewer members than it missed, and `if`, `while`, `until`, `!` and
# `time` all carried a real variable-rooted recursive rm straight past it.
# ENDERS is what remains of that reading: it says where one command ends and
# the next begins, so GAP and SKIP exclude it and a scan never REACHES out of
# the command it began in.
#
#   ENDERS    the characters that END one command: `;`, `&`, `|` and a newline.
#             The newline is one of them because the words of the next line are
#             not this rm's operands.
#   RM_EDGE   what may stand immediately left of the `rm`: the start of the
#             command, or any character an identifier cannot hold, so
#             `confirm -rf $X` is one word and not this hook's rm. It is a word
#             boundary and nothing more — bash's `=~` runs without REG_NEWLINE,
#             so `^` alone would never reach line two of a multi-line call, and
#             a newline is one of the characters this admits.
#   ROOT      an operand rooted in a variable that may expand empty: `$NAME`,
#             `${NAME}`, `${NAME:-…}`. `${NAME:?…}` aborts on empty and is the
#             accepted rewrite for a non-shared root; the
#             identifier test is what keeps `${X+x:?}` — an unset-guarded
#             ALTERNATIVE whose text merely contains :? — on the refused side.
#             A leading double quote is peeled, since quoting does not stop an
#             empty expansion; a single-quoted run is a literal the shell never
#             expands and is not a variable root.
#   GAP       the whitespace standing between two words of ONE command. It is
#             horizontal whitespace and nothing else, because the only
#             whitespace character in ENDERS is the newline: a gap that crossed
#             one would read the next command's words as this rm's operands.
#   SKIP      crosses words and complete redirections in an agent's Bash call.
#             A redirection's operator and target form one unit, so its target
#             never becomes an operand. Quoted and escaped parts stay inside
#             WORD, including spaces in a target. A redirection may touch a
#             word, but an operand still needs GAP before it. Separators in
#             ENDERS stop the scan outside words and redirections.
#
# Flags do not affect the rule. Shell-assembled command names and line
# continuations remain outside this lexical scan.
# The ampersand leads so this string does not spell bash 4's case fall-through
# operator, which tools/bash32-lint flags in string data too. A bracket
# expression carries no order, so the set below is the set named above.
ENDERS='&;|'$'\n'
# BLANK and SPACE_ANY are the class names as they are spelled INSIDE a bracket
# expression, so the same two definitions serve a class of their own and a
# member of a larger one.
BLANK='[:blank:]'
SPACE_ANY='[:space:]'
GAP="[${BLANK}]"
RM_EDGE='(^|[^[:alnum:]_.-])'
ROOT='"*\$([A-Za-z_]|\{[A-Za-z_][A-Za-z0-9_]*([^:A-Za-z0-9_]|:[^?]))'
CROSSABLE="[^${ENDERS}<>${SPACE_ANY}]"
WORD_PART="[^${ENDERS}<>${SPACE_ANY}\"'\\\\]"
QUOTED_WORD='"([^"\\]|\\.)*"|'"'[^']*'"
ESCAPED_WORD='\\[^'$'\n'']'
WORD="(${WORD_PART}|${QUOTED_WORD}|${ESCAPED_WORD})+"
REDIRECT='([[:digit:]]*|\{[[:alpha:]_][[:alnum:]_]*\})(&>[>]?|[<>]&|>>|<<<|<<-|<<|<>|>\||[<>])'
SKIP="(${GAP}+${WORD}|${GAP}*${REDIRECT}${GAP}*${WORD})*"
UNSAFE_RE="${RM_EDGE}rm${SKIP}${GAP}+${ROOT}"

# Git rejects an empty pathspec and paths outside its repository. Mask only
# its rm verb. Option values can run nested removals before Git sees them,
# so their text and every separator must reach both operand checks.
GIT_RM="(${RM_EDGE}git(${GAP}+(-C|-c|--git-dir|--work-tree|--namespace|--exec-path)${GAP}+${WORD}|${GAP}+-[^${ENDERS}${SPACE_ANY}]*)*${GAP}+)rm($|[${ENDERS}${SPACE_ANY}])"

# The harness has no shared-root ownership check.
# With HOME=/shared/home, rm -rf /shared/home/* is a refused direct glob.
SHARED_NAMES='(TMPDIR|TMP|TEMP|AGENT_TMPDIR|HOME)'
SHARED_CHILD="[^/${ENDERS}<>${SPACE_ANY}]*"
SHARED_DOT="(${SHARED_CHILD}/+)*[\"']*\\.\\.?[\"']*(/+${CROSSABLE}*)?"
SHARED_SLASH="/+[\"']*(${SHARED_CHILD}[*?[]${SHARED_CHILD}/*|${SHARED_DOT})?"
SHARED_BOUNDARY="[\"']*($|[${ENDERS}<>${SPACE_ANY}])"
SHARED_END="[\"']*(${SHARED_SLASH})?${SHARED_BOUNDARY}"
# Apple's regex rejects an empty alternative; an optional suffix accepts none.
SHARED_ROOT="\"*\\\$(${SHARED_NAMES}|\\{${SHARED_NAMES}([^[:alnum:]_}][^}]*)?\\})${SHARED_END}"

rm_reason() {
  local COMMAND=$1 git_prefix git_suffix root_name root_value literal_root literal_end metachar SHARED_RE
  RM_REASON=""
  while [[ $COMMAND =~ $GIT_RM ]]; do
    git_prefix=${BASH_REMATCH[1]}
    git_suffix=${BASH_REMATCH[0]#"$git_prefix"rm}
    COMMAND=${COMMAND/"${BASH_REMATCH[0]}"/"${git_prefix}__${git_suffix}"}
  done

  SHARED_RE="${RM_EDGE}rm${SKIP}${GAP}+${SHARED_ROOT}"
  [[ ! $COMMAND =~ $SHARED_RE ]] || { RM_REASON=shared-root; return 0; }
  for root_name in TMPDIR TMP TEMP AGENT_TMPDIR HOME; do
    root_value=${!root_name-}
    [ -n "$root_value" ] || continue
    while [[ $root_value == */ && $root_value != / ]]; do root_value=${root_value%/}; done
    literal_root=$root_value
    literal_end=$SHARED_END
    if [ "$root_value" = / ]; then literal_root=''; literal_end="${SHARED_SLASH}${SHARED_BOUNDARY}"; fi
    for metachar in '\' '.' '[' ']' '(' ')' '{' '}' '*' '+' '?' '^' '$' '|'; do
      literal_root=${literal_root//"$metachar"/\\"$metachar"}
    done
    SHARED_RE="${RM_EDGE}rm${SKIP}${GAP}+[\"']*${literal_root}${literal_end}"
    [[ ! $COMMAND =~ $SHARED_RE ]] || { RM_REASON=shared-root; return 0; }
  done
  [[ ! $COMMAND =~ $UNSAFE_RE ]] || RM_REASON=recursive-rm
}

# Most tool calls need only the operand judgment. Parse bodies only to prove
# that a raw refusal names data. Unproved syntax retains that original refusal.
rm_reason "$COMMAND"
[ -n "$RM_REASON" ] || exit 0
raw_reason=$RM_REASON
if command_regions "$COMMAND"; then
  rm_reason "$COMMAND"
  [ -n "$RM_REASON" ] || exit 0
  refuse refused "$RM_REASON"
fi
refuse refused "$raw_reason"
