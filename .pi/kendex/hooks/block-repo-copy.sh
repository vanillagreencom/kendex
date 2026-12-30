#!/usr/bin/env bash
# ---
# name: block-repo-copy
# event: PreToolUse
# matcher: Bash
# description: Block a copy (cp, rsync, tar, git clone) whose source names a `.git` or `target` path component and whose destination is under /tmp, /var/tmp or $TMPDIR. Suggests reading the source in place or building a minimal fixture.
# summary: Stops a copy of a repository's `.git` folder or build output into a temporary folder, which can fill the disk. Suggests reading the source where it sits instead.
# safety: Temp destinations are commonly RAM-backed tmpfs; a multi-gigabyte tree copy fills the filesystem and every process writing there then fails with ENOSPC. One regex over the raw command decides, in the order the words stand, so nothing is resolved, expanded or stat-ed: a source whose last path component IS `.git` or `target` is expensive by construction, and a destination spelled under a temp root is scratch. Both edges of that component are tested, so a word merely ending in one — a `…/bar.git` clone URL, a `build-target` directory — is not it. A source reached through a variable, and a repository named only by its working-tree path, are not seen; neither is a `tar -czf DEST SRC`, which spells the destination before the source. The reading runs the other way too: the three parts count wherever they stand, a quoted string and a comment tail included, so a read-only command spelling out a copy is refused as the copy it is not. Every refusal opens with `block-repo-copy: <key>=<value>`; what a command this hook runs writes is captured at the site and replayed under that line, so nothing precedes the key. Missing tools or unreadable payload produce one keyed warning and allow the call.
# ---
# kendex: a pi-hooks carrier before 0.19.3 names no registration, so this
# render reads it from the path the registry spawned (docs/adapters/pi.md).
if [ -z "${KENDEX_HOOK_SCOPE+set}${KENDEX_HOOK_ROOT+set}" ]; then
  kendex_hook_at=${BASH_SOURCE[0]-}
  kendex_hook_tail='/kendex/hooks/block-repo-copy.sh'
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
# line is the contract a reader parses, `block-repo-copy: <key>=<value>`: a
# stable key for the condition and the value acted on — the missing tool, why
# the payload could not be read, or the copy verb the command spelled. The
# English explanation and the alternatives follow on later lines.
# The keyed line stands first, at position 1. What a command this hook runs
# wrote is captured where the hook reads it and passed here as the cause, so
# it is replayed under the key rather than ahead of it.
refuse() { # KEY VALUE [CAUSE]
  printf 'block-repo-copy: %s=%s\n' "$1" "$2" >&2
  case "$1=$2" in
    missing-tools=*)
      echo "the commands ${2//,/, } are required to read the hook payload and are not on PATH; this check is unavailable" >&2
      ;;
    payload=invalid-json)
      echo "the hook payload is not valid JSON, or names a command that is not a string; this check is unavailable" >&2
      ;;
    refused=*)
      echo "Refusing a copy of a repository or build tree into scratch space." >&2
      echo "  command: $COMMAND" >&2
      echo >&2
      echo "A source whose last component is .git or target is large by construction, and" >&2
      echo "temp/scratch filesystems are commonly RAM-backed tmpfs — the copy can fill the" >&2
      echo "filesystem, after which every process writing there fails with ENOSPC." >&2
      echo >&2
      echo "Do one of these instead:" >&2
      echo "  - Read the source in place. Reading does not mutate it, so no copy is needed" >&2
      echo "    to leave it unchanged." >&2
      echo "  - Build a MINIMAL synthetic fixture:" >&2
      echo '      d=$(mktemp -d); mkdir -p "$d/repo/.git" "$d/repo/target"; touch "$d/repo/f"' >&2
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
# and a command this hook has not read cannot be shown not to be the copy. The value
# names every one of them the PATH is missing, in the order checked.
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

# The whole rule, in the order the words stand: a copy verb, then a word whose
# last path component is `.git` or `target`, then a destination under a temp
# root. ENDERS says where one command ends and the next begins. How far a scan
# may REACH once inside one is the separate question RUN and GAP answer, and
# both are derived from ENDERS, so the two answers cannot drift apart:
#
#   ENDERS    the characters that END one command here: `;`, `&` and a
#             newline. The pipe is deliberately NOT one of them, because
#             `tar -cf - SRC | tar -xf - -C DEST` is one copy written across a
#             pipe and the scan has to reach the destination on its far side.
#   CROSSABLE any character but ENDERS — the ordinary text a scan crosses to
#             get from one part of the copy to the next.
#   JOIN      the two newlines that do NOT end a command: one a backslash
#             escapes, and one standing after a pipe. Each binds the words on
#             either side of it into ONE command, so a copy wrapped over two
#             lines — how a long tar or rsync is normally written — is one copy
#             still. It SEPARATES those words as well: it stands between them
#             the way a GAP does, and it is the only separator left when the
#             continuation is not indented.
#   RUN       CROSSABLE or JOIN, repeated: everything one command may hold
#             between two of its own words. A BARE newline is in neither half,
#             so three unrelated commands on three lines are three commands.
#   GAP       the whitespace standing between two words of ONE command:
#             horizontal whitespace and nothing else, since the only
#             whitespace character in ENDERS is the newline.
#
# END_EDGE answers a different question and is NOT derived from ENDERS: where
# the destination WORD ends, not where a command does. Every character that is
# not part of a path answers it — the pipe ENDERS leaves out on purpose, a
# subshell's closing parenthesis, the newline that is still whitespace here —
# so it is stated as the negation of PATH_CHAR, what a path may hold. That way
# a separator nobody has named yet ends the word without being listed.
#
# Both edges of the marker component are tested and both carry a case: the
# `/?` and quote-or-GAP after it are what keep it last, so `target/debug/kendex`
# — one binary out of a build tree — is not a tree copy; the optional RUN
# ending in a slash, quote or GAP before it is what makes it a component of its
# own, so a `…/bar.git` clone URL and a `build-target` directory are not the
# marker. That run is OPTIONAL because the one mandatory separator after the
# verb is itself the left edge when the marker is the first operand, as in
# `git clone .git /tmp/scratch`; requiring a second separator there would let a
# whole local clone through. The run before the destination is what keeps the
# destination a word of its own, so `/home/tmp/x` is not `/tmp`. Every one of
# those separators but the marker's RIGHT edge takes a JOIN as well as its own
# class, because a binding newline is where a word ends when a wrapped line is
# not indented, and without them the same copy reaches different verdicts for
# its indentation alone. That right edge does not, and must not: a backslash
# there has no blank before it, so bash removes the continuation and joins the
# two words into one operand — `cp -r repo/.git\` and `/tmp/x` on the next line
# is `cp -r repo/.git/tmp/x`, which names no destination and copies nothing.
#
# The shell tokenizer this replaced resolved every operand and stat-ed it for
# marker directories, to catch a source spelled as a working-tree path or
# reached through a variable. Those are not seen here, and that is the trade:
# it is the frozen lexical-scanner class, and a finding of that shape against
# this file is declined, not patched.
# The ampersand leads so this string does not spell bash 4's case fall-through
# operator, which tools/bash32-lint flags in string data too. A bracket
# expression carries no order, so the set below is the set named above.
ENDERS='&;'$'\n'
CROSSABLE="[^${ENDERS}]"
# BLANK is the class name as it is spelled INSIDE a bracket expression, so the
# one definition serves a class of its own and a member of a larger one.
BLANK='[:blank:]'
GAP="[${BLANK}]"
# The backslash is doubled twice over: once for the double quotes, once for the
# regex, so this alternative is a literal backslash or a literal pipe followed
# by the newline it binds.
JOIN="(\\\\|\\|[${BLANK}]*)"$'\n'
RUN="(${CROSSABLE}|${JOIN})*"
QUOTES="\"'"
QUOTE="[${QUOTES}]"
VERB="(cp|rsync|tar|git${GAP}+clone)"
LEFT_EDGE="[/${QUOTES}${BLANK}]"
RIGHT_EDGE="[${QUOTES}${BLANK}]"
# Every character in this class is one that stops ending the word, so this guard
# fails closed by holding only what a row can bind: the alnum run that makes
# `/tmpfoo` a different directory, and the slash a path continues with. Only
# the FIRST character after the temp root is ever consulted, so a member is
# provable one row at a time — punctuation was cut rather than carried
# untested, and the `/tmp-old` it costs is a row in the stated limits.
PATH_CHAR='[:alnum:]/'
END_EDGE="[^${PATH_CHAR}]"
MARKER='(\.git|target)'
DEST='(/tmp|/var/tmp|\$\{TMPDIR\}|\$TMPDIR)'
BLOCK_RE="(^|[^[:alnum:]_.-])${VERB}(${GAP}|${JOIN})(${RUN}(${LEFT_EDGE}|${JOIN}))?${MARKER}/?${RIGHT_EDGE}(${RUN}(${GAP}|${JOIN}))?${QUOTE}?${DEST}(/|${END_EDGE}|\$)"

if [[ ! $COMMAND =~ $BLOCK_RE ]]; then
  exit 0
fi

# VERB is the second group of the pattern above and the only one that carries
# a copy verb, so the first line names the verb that matched. The value is a
# finite set a reader matches on, so the two-word alternative is normalised to
# one blank: the command may spell `git   clone` or a tab, and its own
# whitespace is not part of the verb. First word and last word, taken from the
# match itself, so the set is not written down a second time.
VERB_HIT=${BASH_REMATCH[2]}
case "$VERB_HIT" in
  *[[:space:]]*) VERB_HIT="${VERB_HIT%%[[:space:]]*} ${VERB_HIT##*[[:space:]]}" ;;
esac
refuse refused "$VERB_HIT"
