# shellcheck shell=bash
# Settings resolution for the commit-guards check family. Sourced (not
# executed) by every scripts/* check.
#
# The canonical parser lives in skills/github-repository-settings/scripts/lib/settings.sh.
# Vendoring it lets commit-guards run when installed on its own. Hook lanes
# read tracked settings from the Git index to check each commit against its
# staged policy.
#
# Resolution order for every key read through gg_setting (the COMMIT_GUARDS_*
# family):
#   1. explicit environment — a SET variable wins even when set to the empty
#      string, so a caller can force "explicitly empty";
#   2. .env.local (KEY=value, quotes optional — parsed, never sourced);
#   3. .kendex/settings.toml, then the repo's committed kendex.settings.toml
#      (the [env] table's sole `KEY = "value"` assignment; an explicit
#      COMMIT_GUARDS_SETTINGS_FILE consults only itself);
#   4. the built-in default passed by the caller.
# A `.env` file is never read.
#
# COMMIT_GUARDS_SETTINGS_FILE=/dev/null is the force-defaults handle and means
# NO settings source at all: layers 2-3 are skipped whole, leaving explicit
# environment variables and the built-in defaults.
#
# The parser reads the [env] table only, and inside it accepts flat
# single-line basic strings with no `"` or `\`, or literal strings with no
# apostrophe inside — the kendex settings contract, read identically by every
# kendex resolver. An assignment outside [env] belongs to another tool and
# is ignored; a key re-assigned inside [env], or a value in any other
# shape, fails loud below. It fails every read from that file, whichever key
# the caller asked for: every kendex resolver refuses the same file whole,
# so a reader that answered past the bad line would act on a file the rest
# of the toolchain rejects. A value in another shape is named by file, line
# and key (settings-string=FILE:LINE:KEY) so the refusal says what to rewrite.
#
# The caller cds to the repo root before resolving, so the default settings
# path is relative.

# Extract the value of one parsed dotenv assignment (text after `KEY=`).
# Quoted values end at the FIRST closing delimiter — dotenv/shell
# semantics; an embedded delimiter would need escaping, which this parser
# does not support — so a quote inside a trailing comment can never leak
# into the value: KEY="500" # say "ceiling" assigns 500. Anything else
# after the closing quote (an adjacent segment like KEY="tools/base".tsv)
# is a shape this parser cannot read and fails NONZERO — truncating it
# would silently load the wrong value. Unquoted values end at the first
# whitespace: KEY=500 # ceiling assigns 500.
set -euo pipefail

# This settings reader also loads alone, so it sources its message emitter
# itself.
gg_settings_lib="${BASH_SOURCE[0]%/*}"
[ "$gg_settings_lib" != "${BASH_SOURCE[0]}" ] || gg_settings_lib=.
# shellcheck source=messages.sh
source "$gg_settings_lib/messages.sh"
unset gg_settings_lib

gg_dotenv_value() { # RAW — value on stdout; nonzero on an unsupported shape
  local val="$1" rest
  case "$val" in
    \"*\"*)
      val="${val#\"}"
      rest="${val#*\"}"
      val="${val%%\"*}"
      ;;
    \'*\'*)
      val="${val#\'}"
      rest="${val#*\'}"
      val="${val%%\'*}"
      ;;
    *)
      printf '%s' "${val%%[[:space:]]*}"
      return 0
      ;;
  esac
  # Only whitespace, or whitespace followed by a #comment, may follow the
  # closing quote. An ADJACENT # (KEY="abc"#def) is not a comment in shell
  # semantics — it is an adjacent segment, and truncating it would load an
  # unintended value, so it fails like any other unsupported shape.
  case "$rest" in
    "") printf '%s' "$val"; return 0 ;;
    [[:space:]]*)
      rest="${rest#"${rest%%[![:space:]]*}"}"
      case "$rest" in
        "" | "#"*) printf '%s' "$val"; return 0 ;;
      esac
      ;;
  esac
  return 1
}

# A source is skipped only when it is ABSENT. A path that exists as
# something else — directory, FIFO, socket, device — fails -f exactly like
# an absent one, and a symlink that does not resolve fails -e as well as -f,
# so -L is what sees it at all: either shape would skip a configured source
# with nothing said and let a lower-precedence value decide. The /dev/null
# force-defaults handle never reaches here — gg_setting answers it before any
# source is consulted.
gg_settings_usable() { # PATH — 0 = readable-shaped or absent; 1 + ::error otherwise
  { [ -e "$1" ] || [ -L "$1" ]; } || return 0
  [ ! -f "$1" ] || return 0
  if [ ! -e "$1" ]; then
    gg_message settings-symlink "$1" "settings source is a symlink that does not resolve (dangling target, cycle, or over-long chain); a source is skipped only when it is absent" >&2
  else
    gg_message settings-regular "$1" "settings source exists but is not a regular file (directory, FIFO, socket or device); a source is skipped only when it is absent" >&2
  fi
  return 1
}

# Lexically normalize a repo-relative path: drop empty and `.` segments, and
# let `..` pop the segment before it. Pure string surgery — no symlink
# resolution, Bash 3.2-safe. The index records canonical paths, so a source
# named `sub/../kendex.settings.toml` is the same entry as
# `kendex.settings.toml` and has to probe, and materialize, as that one. A
# `..` with nothing left to pop ACCUMULATES rather than vanishing, so a path
# that really does leave the repository stays visible as one to the caller.
gg_settings_normalize_path() { # PATH — normalized path on stdout ("" when it cancels out)
  local rest="$1" out="" seg
  while [ -n "$rest" ]; do
    seg="${rest%%/*}"
    if [ "$seg" = "$rest" ]; then rest=""; else rest="${rest#*/}"; fi
    case "$seg" in
      "" | ".") ;;
      "..")
        case "$out" in
          "" | ".." | */..) out="${out:+$out/}.." ;;
          */*) out="${out%/*}" ;;
          *) out="" ;;
        esac
        ;;
      *) out="${out:+$out/}$seg" ;;
    esac
  done
  printf '%s' "$out"
}

# With GG_SETTINGS_FROM_INDEX=1 a TRACKED settings source is read from the
# INDEX, a source staged for DELETION governs as absent, and an untracked one
# (a personal .env.local) is the worktree copy, which is all there is. A
# tracked SYMLINK fails loud: its index blob is the target name, not settings,
# and parsing that would resolve every key to its built-in default.
# GG_SETTINGS_INDEX_DIR holds the materialized copies; the caller owns it.
gg_settings_source() { # FILE — the path to actually read; nonzero + ::error on failure
  local file="$1" copy="" status=0 entry="" norm="" head_status=0 tree_status=0 tmp=""
  if [ "${GG_SETTINGS_FROM_INDEX:-0}" != "1" ] || [ -z "${GG_SETTINGS_INDEX_DIR:-}" ]; then
    printf '%s' "$file"
    return 0
  fi
  # An ABSOLUTE path is never an index entry, and git refuses such a pathspec
  # with the same 128 an operational failure returns — so it is answered here,
  # before the probes below: the worktree copy is all it ever has.
  case "$file" in
    /*)
      printf '%s' "$file"
      return 0
      ;;
  esac
  # Everything else is judged by what it NORMALIZES to, not by whether it
  # spells a `..`: `sub/../kendex.settings.toml` is the committed settings
  # file, and treating any `..` as an escape read it from the worktree — the
  # unstaged-edit bypass the hook lane exists to close. Only a path that still
  # leaves the repository once normalized (or cancels out to nothing) keeps
  # the worktree copy, and it keeps the ORIGINAL spelling, which is what the
  # caller's own file tests and diagnostics name.
  norm="$(gg_settings_normalize_path "$file")"
  case "$norm" in
    "" | ".." | "../"*)
      printf '%s' "$file"
      return 0
      ;;
  esac
  file="$norm"
  # --error-unmatch reserves exit 1 for the one expected answer, "the index
  # has no such path"; every other nonzero status is a FAILING git, not a
  # measurement. Reading them alike let an operational failure pass for
  # "untracked", which resolved the key from the worktree copy or the
  # built-in default — a committed policy silently swapped for a looser one,
  # admitting a commit its own configuration rejects.
  git ls-files --error-unmatch -- ":(literal)$file" >/dev/null 2>&1 || status=$?
  case "$status" in
    0) ;;
    1)
      # The HEAD probe is classified like the index probe above: cat-file -e
      # exits 128 both for "no such path" and for an operational failure, so
      # a bare probe read a broken git as "never tracked" and let a
      # recreated worktree copy authorize staged content. An unborn HEAD
      # carries nothing by definition (rev-parse reserves exit 1 for it).
      git rev-parse --verify --quiet HEAD >/dev/null 2>&1 || head_status=$?
      case "$head_status" in
        0)
          # ls-tree, never cat-file -e: with rev:path syntax git answers
          # "no such path in HEAD" with the same 128 an operational failure
          # returns, so only ls-tree (exit 0, empty output for an absent
          # path) can tell the two apart.
          entry="$(git ls-tree HEAD -- ":(literal)$file" 2>/dev/null)" || tree_status=$?
          if [ "$tree_status" -ne 0 ]; then
            gg_message settings-head-query "$file:$tree_status" "could not probe HEAD while resolving a setting (git ls-tree exit $tree_status); refusing to treat it as untracked" >&2
            return 1
          fi
          case "${entry:+tracked}" in
            tracked)
              printf '%s' "$GG_SETTINGS_INDEX_DIR/settings.absent"
              return 0
              ;;
            *) ;;
          esac
          ;;
        1) ;;
        *)
          gg_message settings-head-resolve "$file:$head_status" "could not resolve HEAD while resolving a setting (git rev-parse exit $head_status); refusing to treat it as untracked" >&2
          return 1
          ;;
      esac
      printf '%s' "$file"
      return 0
      ;;
    *)
      gg_message settings-index-query "$file:$status" "could not query the index while resolving a setting (git ls-files exit $status); refusing to treat it as untracked" >&2
      return 1
      ;;
  esac
  # `ls-files -s` exits 0 whether or not the path matches, so a nonzero status
  # is a failing invocation and gets the same refusal — an unread mode would
  # let the symlink shape below through to the silent resolve-to-default it
  # exists to prevent.
  status=0
  entry="$(git ls-files -s -- ":(literal)$file" 2>/dev/null)" || status=$?
  if [ "$status" -ne 0 ]; then
    gg_message settings-index-mode "$file:$status" "could not read its index mode while resolving a setting (git ls-files exit $status)" >&2
    return 1
  fi
  case "${entry%% *}" in
    120000)
      gg_message settings-index-symlink "$file" "tracked as a symlink; staged settings resolution cannot read through it" >&2
      return 1
      ;;
  esac
  # Percent-encode the path into the cache name: '/' and '.' both collapsing
  # to '_' let distinct sources alias one another, and the first one
  # materialized would then answer for the rest. '%' is escaped first, so the
  # mapping is reversible and collision-free.
  copy="$GG_SETTINGS_INDEX_DIR/settings.$(printf '%s' "$file" | sed -e 's/%/%25/g' -e 's|/|%2F|g' -e 's/[.]/%2E/g')"
  if [ ! -f "$copy" ]; then
    # Write-then-rename inside the cache directory. A direct redirect onto
    # $copy leaves a TRUNCATED cache behind an interrupt, and the next run
    # reads it as the complete staged copy — resolving keys to wrong or empty
    # values, which for a key naming a check to run means the check runs
    # nowhere while the chain still reports OK.
    tmp="$copy.$$.part"
    if ! git show ":0:$file" >"$tmp" 2>/dev/null; then
      rm -f -- "$tmp"
      gg_message settings-index-read "$file" "could not read the staged copy while resolving a setting" >&2
      return 1
    fi
    if ! mv -- "$tmp" "$copy"; then
      rm -f -- "$tmp"
      gg_message settings-materialize "$file" "could not materialize the staged copy while resolving a setting" >&2
      return 1
    fi
  fi
  printf '%s' "$copy"
}

# A UTF-8 byte-order mark is neither whitespace nor `[` nor a key character
# to any reader here, so a BOM-prefixed first line silently misfiles the
# header or assignment it hides. Refuse the source whole, same discipline
# as the header rule. Read via stdin so the path is never an operand.
# LABEL is the path the refusal names: the configured source, never the
# staged copy gg_settings_source materialized into a cache deleted on exit.
# The first line answers without a program. read drops NUL bytes, which could
# move a later mark to the front, so head confirms a mark before it refuses.
gg_bom_guard() { # FILE [LABEL] — 0 = no leading BOM; 1 + ::error otherwise
  local first=""
  IFS= read -r first < "$1" 2>/dev/null || :
  [[ $first == $'\357\273\277'* ]] || return 0
  if [ "$(head -c 3 < "$1" 2>/dev/null)" = $'\357\273\277' ]; then
    gg_message settings-bom "${2:-$1}" "file starts with a UTF-8 byte-order mark; remove it (the first header or assignment would otherwise be misread)" >&2
    return 1
  fi
}

# One read discipline for every settings probe: grep exits 0/1 are
# measurements, anything else is an unreadable source and fails loud —
# falling through to a lower-precedence layer would silently change the
# resolved value.
gg_settings_grep() { # REGEX FILE [LABEL] — matching lines on stdout; 1 = no match
  local status=0
  grep -E -- "$1" "$2" || status=$?
  if [ "$status" -gt 1 ]; then
    gg_message settings-grep "${3:-$2}:$status" "unreadable while resolving a setting (grep exit $status)" >&2
    return 2
  fi
  return "$status"
}

# The [env] table's lines. A table header is a lone [name] on its own line
# (whitespace tolerated); a `[`-leading line in ANY other shape is a
# configuration error — headers decide which assignments load, so
# `[env] # comment` passing as content hides the whole table behind silent
# defaults, and a quoted or doubled header after [env] leaves foreign keys
# reading as [env] keys. Lines before the first header belong to no table.
# The source is fed on stdin, never as an operand: awk parses an operand
# containing `=` as a variable assignment and would read no input while the
# resolver silently returns defaults. awk failing to read the source is an
# unreadable source and fails loud, same discipline as gg_settings_grep.
# Every refusal names LABEL, as gg_bom_guard does.
gg_env_table() { # FILE [LABEL] — [env]-table lines on stdout; 1 + ::error on a
                 # malformed header or leading BOM; 2 + ::error when unreadable
  local status=0
  gg_bom_guard "$1" "${2:-$1}" || return 1
  awk -v src="${2:-$1}" -v check="${GG_CHECK:-commit-guards}" '
    /^[[:space:]]*\[/ && !/^[[:space:]]*\[[A-Za-z0-9_.-]+\][[:space:]]*$/ {
      printf "%s: settings-header=%s:%d\n  unsupported table header shape (a header is a lone [name] on its own line, with no comment and no second bracket)\n", check, src, NR > "/dev/stderr"
      exit 3
    }
    /^[[:space:]]*\[/ {
      header = $0
      gsub(/^[[:space:]]+|[[:space:]]+$/, "", header)
      in_env = (header == "[env]")
      next
    }
    # The COMPLETE table is validated, not only the requested key: the
    # kendex-env.sh loader refuses a duplicate or non-contract assignment
    # anywhere in [env], and this family must refuse the same files. Its
    # silent skips are mirrored exactly too: lines with no = and keys that
    # are not plain identifiers pass through unread, never as errors.
    in_env {
      l = $0
      sub(/\r$/, "", l)
      if (l ~ /^[[:space:]]*$/ || l ~ /^[[:space:]]*#/) { print; next }
      if (l !~ /=/) { print; next }
      key = l
      sub(/^[[:space:]]*/, "", key)
      sub(/[[:space:]]*=.*$/, "", key)
      if (key !~ /^[A-Za-z_][A-Za-z0-9_]*$/) { print; next }
      if (key in seen) {
        printf "%s: settings-duplicate=%s:%s\n  Each key must be unique in the table.\n", check, src, key > "/dev/stderr"
        exit 3
      }
      seen[key] = 1
      value = l
      sub(/^[^=]*=[[:space:]]*/, "", value)
      sub(/[[:space:]]+$/, "", value)
      # The value is FILE:LINE:KEY: the table is refused whole, so the key
      # that fails can be one the caller never asked for, and the line is
      # what the person fixing the file needs to find it.
      if (value !~ /^"[^"\\]*"[[:space:]]*(#.*)?$/ &&
          value !~ /^\047[^\047]*\047[[:space:]]*(#.*)?$/) {
        printf "%s: settings-string=%s:%d:%s\n  %s on line %d is not a supported single-line basic or literal string; every read of this file fails until it is rewritten.\n", check, src, NR, key, key, NR > "/dev/stderr"
        exit 3
      }
      print
    }
  ' < "$1" || status=$?
  [ "$status" -ne 3 ] || return 1
  if [ "$status" -ne 0 ]; then
    gg_message settings-awk "${2:-$1}:$status" "unreadable while resolving a setting (awk exit $status)" >&2
    return 2
  fi
}

# The lines of TEXT that assign NAME, the ones grep finds, in the caller's
# `matches`. BEFORE and AFTER are the EREs that may stand on either side of
# the name. Every locale's grep reads printable ASCII and ASCII whitespace the
# same way. A byte outside them can be whitespace in one locale and an
# unreadable character in another, so a line that could be an assignment and
# holds one leaves the answer to grep.
# Where the host lacks the caller's locale, Bash warns as this function returns
# and puts LC_ALL back. Only a redirection on the call covers that moment, so
# each call discards stderr: a caller that captures it would read the warning
# as part of a value.
gg_settings_lines() { # NAME TEXT BEFORE AFTER — 0 = found; 1 = none; 2 = ask grep
  local LC_ALL=C nl=$'\n' text=$'\n'"$2" re line
  re="${nl}([^[:graph:]${nl}]*$3$1$4=[^${nl}]*)(${nl}.*)?\$"
  matches=""
  while [[ $text =~ $re ]]; do
    line="${BASH_REMATCH[1]}"
    text="${BASH_REMATCH[${#BASH_REMATCH[@]}-1]}"
    [[ $line != *[![:print:][:space:]]* ]] || return 2
    matches="${matches:+$matches$nl}$line"
  done
  [ -n "$matches" ]
}

# The loaded dotenv layer (.env.local): the LAST matching KEY= line wins
# (shell-sourcing semantics), optional surrounding quotes stripped. Parsed,
# never sourced. 0 = value on stdout; 1 = this layer assigns nothing;
# 2 = the layer is unusable and resolution must fail loud.
gg_dotenv_layer() { # NAME
  local name="$1" src="${GG_SETTINGS_LOADED[1]}" file=".env.local" val matches="" status=2
  [ -n "$src" ] || return 1
  if [ "${GG_SETTINGS_LOADED[2]}" = text ]; then
    status=0
    gg_settings_lines "$name" "${GG_SETTINGS_LOADED[3]}" "(export[^[:graph:]"$'\n'"]+)?" "" 2>/dev/null || status=$?
  fi
  if [ "$status" -eq 2 ]; then
    status=0
    matches="$(gg_settings_grep "^[[:space:]]*(export[[:space:]]+)?${name}=" "$src" "$file")" || status=$?
    [ "$status" -le 1 ] || return 2
  fi
  matches="${matches##*$'\n'}"
  [ -n "$matches" ] || return 1
  if ! val="$(gg_dotenv_value "${matches#*=}")"; then
    gg_message settings-dotenv "$file:$name" "unsupported syntax for $name (a quoted value must end at its closing quote, optionally followed by a comment)" >&2
    return 2
  fi
  printf '%s' "$val"
}

# The sources gg_settings_load parsed, held for this process alone: the
# context they were read in, .env.local's path, how to read it and its text,
# then one label and [env] table per TOML source. Loaded means more than one
# element, which an inherited variable can never supply, and sourcing this
# file forgets what an earlier load held.
unset GG_SETTINGS_LOADED
GG_SETTINGS_LOADED=()

# What a load answers for: the directory the relative source paths start in,
# and the settings that select or redirect a source.
gg_settings_context() { # sets the caller's `context`
  context="$PWD"$'\n'"${COMMIT_GUARDS_SETTINGS_FILE:-}"$'\n'"${GG_SETTINGS_FROM_INDEX:-0}"$'\n'"${GG_SETTINGS_INDEX_DIR:-}"
}

# A traced load or lookup can expand unrelated values from a whole source.
# Keep the cache in the caller's process and restore tracing on error too.
gg_settings_untraced() { # READER [ARG...]
  local status=0
  { set +x; } 2>/dev/null
  "$@" || status=$?
  { set -x; } 2>/dev/null
  return "$status"
}

# Every applicable source, validated and parsed once. A caller that reads
# several keys runs this in its own process before the $(gg_setting ...)
# substitutions, which then share it; without it, each gg_setting loads for
# itself. On a failure nothing is held, so a caller can discard this
# diagnostic: the next gg_setting meets the same fault and reports it.
#
# Every TOML source is validated BEFORE any source answers: kendex-env
# validates before its parent-env skip, and a malformed committed file must
# fail identically whatever the session exports or .env.local says — an
# override must never let a broken file pass silently. An explicit
# COMMIT_GUARDS_SETTINGS_FILE consults only itself (set-but-EMPTY is unset:
# "" names no file), and /dev/null selects no sources at all, so nothing is
# checked for it.
gg_settings_load() { # 0 = loaded; 1 + ::error on an unusable source
  case $- in *x*) gg_settings_untraced gg_settings_load; return ;; esac
  local file src table text="" kind="" context
  local -a loaded
  GG_SETTINGS_LOADED=()
  gg_settings_context
  loaded=("$context" "" "" "")
  if [ "${COMMIT_GUARDS_SETTINGS_FILE:-}" != "/dev/null" ]; then
    if [ -n "${COMMIT_GUARDS_SETTINGS_FILE:-}" ]; then
      set -- "$COMMIT_GUARDS_SETTINGS_FILE"
    else
      set -- ".kendex/settings.toml" "kendex.settings.toml"
    fi
    for file in "$@"; do
      src="$(gg_settings_source "$file")" || return 1
      gg_settings_usable "$src" || return 1
      [ -f "$src" ] || continue
      # This shell's own stderr is closed to its notice on a NUL byte, which
      # a caller that captures stderr would read as part of a value.
      { table="$(gg_env_table "$src" "$file" 2>&3)" || return 1; } 3>&2 2>/dev/null
      loaded[${#loaded[@]}]="$file"
      loaded[${#loaded[@]}]="$table"
    done
    # The dotenv layer is probed for usability too: an exported key must
    # not mask a broken .env.local (directory, dangling symlink, BOM,
    # unreadable bytes) — every PRESENT source fails loud, the clause the
    # generic loader honors before re-asserting process values.
    src="$(gg_settings_source ".env.local")" || return 1
    gg_settings_usable "$src" || return 1
    if [ -f "$src" ]; then
      gg_bom_guard "$src" .env.local || return 1
      if [ ! -r "$src" ]; then
        gg_message settings-permission .env.local "unreadable while resolving a setting (permission denied)" >&2
        return 1
      fi
      # A read that stops at a NUL byte, or that gives nothing from a file
      # with a size, is not the file: grep reads that one for each key.
      kind='text'
      if IFS= read -r -d '' text < "$src"; then kind='grep'; fi
      if [ -z "$text" ] && [ -s "$src" ]; then kind='grep'; fi
      loaded[1]="$src" loaded[2]="$kind" loaded[3]="$text"
    fi
  fi
  GG_SETTINGS_LOADED=("${loaded[@]}")
}

gg_setting() { # NAME DEFAULT — resolved value on stdout; nonzero + ::error on
               # a present-but-unparseable assignment (callers must propagate)
  case $- in *x*) gg_settings_untraced gg_setting "$@"; return ;; esac
  local name="$1" default="$2" val file table status matches="" quote context at asked="" shape
  # The name is interpolated into ERE patterns below; constrain it to the
  # identifier shape every real key has, so a metacharacter can neither
  # misgrep nor inject pattern syntax.
  case "$name" in
    "" | [0-9]* | *[!A-Za-z0-9_]*)
      gg_message settings-key "$name" "invalid key name '$name' (shell identifier shape required: [A-Za-z_][A-Za-z0-9_]*)" >&2
      return 1
      ;;
  esac
  # Sources loaded for this context answer; otherwise this call loads its own
  # and forgets them, so a caller that never loads reads each time.
  gg_settings_context
  if [ "${#GG_SETTINGS_LOADED[@]}" -le 1 ] || [ "${GG_SETTINGS_LOADED[0]}" != "$context" ]; then
    local -a GG_SETTINGS_LOADED
    gg_settings_load || return 1
  fi
  # Indirect expansion, not eval: a non-literal NAME must never become code.
  # ${!name+x} tests set-ness of the variable NAMED by $name (Bash 3.2-safe).
  if [ -n "${!name+x}" ]; then
    printf '%s' "${!name}"
    return 0
  fi
  # /dev/null is the force-defaults handle: it selects NO settings source at
  # all, so the dotenv layer around the settings files is skipped with it.
  # Skipping only the TOML layer left .env.local still deciding, so a caller
  # asking for built-in defaults got whatever the repository's env file
  # happened to say.
  if [ "${COMMIT_GUARDS_SETTINGS_FILE:-}" = "/dev/null" ]; then
    printf '%s' "$default"
    return 0
  fi
  # Standard project layering: .env.local beats the committed settings.
  status=0
  val="$(gg_dotenv_layer "$name")" || status=$?
  [ "$status" -ne 2 ] || return 1
  if [ "$status" -eq 0 ]; then
    printf '%s' "$val"
    return 0
  fi
  # Nested project settings override the root file (the standard loader
  # order).
  for ((at=4; at<${#GG_SETTINGS_LOADED[@]}; at+=2)); do
    file="${GG_SETTINGS_LOADED[at]}"
    table="${GG_SETTINGS_LOADED[at+1]}"
    # A matched assignment can set an empty value. Command substitution
    # trims the last newline, and each matched line contains the name.
    status=0
    gg_settings_lines "$name" "$table" "" "[^[:graph:]"$'\n'"]*" 2>/dev/null || status=$?
    [ "$status" -ne 1 ] || continue
    if [ "$status" -eq 2 ]; then
      asked=1 status=0
      matches="$(grep -E -- "^[[:space:]]*${name}[[:space:]]*=" <<<"$table")" || status=$?
      [ "$status" -le 1 ] || return 1
      [ "$status" -eq 0 ] || continue
    fi
    if [[ "$matches" == *$'\n'* ]]; then
      gg_message settings-duplicate "$file:$name" "$name is assigned more than once in [env] (each key must be unique in the table)" >&2
      return 1
    fi
    # awk skips a line whose key it cannot read, and the substitution that
    # holds its output drops NUL bytes, so a line awk never checked can match
    # here. Every match is checked, by grep where grep found the line.
    shape="^[[:space:]]*${name}[[:space:]]*=[[:space:]]*(\"[^\"\\\\]*\"|'[^']*')[[:space:]]*(#.*)?\$"
    status=0
    if [ -n "$asked" ]; then
      grep -Eq -- "$shape" <<<"$matches" || status=1
    else
      [[ $matches =~ $shape ]] || status=1
    fi
    if [ "$status" -ne 0 ]; then
      gg_message settings-string "$file:$name" "unsupported syntax for $name (expected a single-line basic string with no '\"' or '\\', or a literal string with no apostrophe inside)" >&2
      return 1
    fi
    val="${matches#*=}"
    val="${val#"${val%%[![:space:]]*}"}"
    quote="${val:0:1}"
    val="${val:1}"
    printf '%s' "${val%%"$quote"*}"
    return 0
  done
  printf '%s' "$default"
}
