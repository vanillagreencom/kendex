#!/usr/bin/env bash
# Surface: hooks/ux-copy-note.sh.
# Inputs: hooks/ux-copy-note.sh, hooks/tests/lib/assert.sh,
# skills/ux-copy/SKILL.md, .claude/settings.json, .codex/hooks.json.
# A Pi row runs the hook the way the
# pi-hooks carrier spawns it, with the KENDEX_HOOK_SCOPE and KENDEX_HOOK_ROOT
# its registry suite holds the carrier to.
set -euo pipefail
TEST_DIR=$(cd -- "${BASH_SOURCE[0]%/*}" && pwd -P)
CATALOG=$(cd -- "$TEST_DIR/../.." && pwd -P)
HOOK=${HOOK_UNDER_TEST:-$TEST_DIR/../ux-copy-note.sh}
PASS=0 FAIL=0
TMP_ROOT=$(mktemp -d) || { echo 'ux-copy-note: scratch=mktemp-failed' >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo 'ux-copy-note: scratch=not-a-directory' >&2; exit 1; }
TMP_ROOT=$(cd -- "$TMP_ROOT" && pwd -P) || { echo 'ux-copy-note: scratch=resolve-failed' >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT
. "$TEST_DIR/lib/assert.sh"

unset QA_UI_PATHS CODEX_HOME KENDEX_HOOK_SCOPE KENDEX_HOOK_ROOT
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OPTIONAL_LOCKS COPILOT_PROJECT_DIR
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
case "$OSTYPE" in msys* | cygwin*) export MSYS=winsymlinks:nativestrict ;; esac
export HOME="$TMP_ROOT/home" XDG_CONFIG_HOME="$TMP_ROOT/home/config" XDG_DATA_HOME="$TMP_ROOT/home/data"
export USERPROFILE="$HOME"
export XDG_CACHE_HOME="$TMP_ROOT/home/cache" XDG_STATE_HOME="$TMP_ROOT/home/state"
REPO="$TMP_ROOT/project"
FALLBACK="$TMP_ROOT/no-setting"
INSTALL="$TMP_ROOT/install"
GUIDE="$INSTALL/.agents/skills/ux-copy/SKILL.md"
install_skills() { # SKILLS-DIRECTORY
  mkdir -p "$1"
  cp -R -- "$CATALOG/skills/ux-copy" "$1/"
}
mkdir -p "$HOME" "$REPO/shell" "$FALLBACK"
install_skills "$INSTALL/.agents/skills"
git -C "$REPO" init -q
git -C "$REPO" config user.email ux-copy@example.com
git -C "$REPO" config user.name 'UX copy suite'
git -C "$REPO" config gc.auto 0
git -C "$REPO" config maintenance.auto false

edit() { # TOOL CWD PATH SESSION [AGENT]
  jq -cn --arg t "$1" --arg c "$2" --arg p "$3" --arg s "$4" --arg a "${5:-}" \
    '{tool_name:$t,cwd:$c,session_id:$s,agent_id:$a,tool_input:{file_path:$p}}'
}

check() { # ROW HARNESS PAYLOAD FIRST-LINE [DIAGNOSTIC CAUSE]
  local install_dir status=0 context='' first
  case "$2" in
    claude | codex) install_dir="${FIXTURE_INSTALL:-$INSTALL}/.$2/hooks" ;;
    codex-global) install_dir="$CODEX_HOME/hooks" ;;
    codex-relative) install_dir="$FIXTURE_INSTALL/$CODEX_HOME/hooks" ;;
    pi-global) install_dir="$KENDEX_HOOK_ROOT/kendex/hooks" ;;
    pi-project) install_dir="$KENDEX_HOOK_ROOT/.pi/kendex/hooks" ;;
    claude-global) install_dir="$HOME/.claude/hooks" ;;
    unbound) install_dir="$TMP_ROOT/unbound/hooks" ;;
  esac
  mkdir -p "$install_dir"
  cp -- "$HOOK" "$install_dir/ux-copy-note.sh"
  if [ -n "${FIXTURE_COMMAND:-}" ]; then
    (cd -- "$FIXTURE_INSTALL" && "$BASH" -c "$FIXTURE_COMMAND") \
      <<<"$3" >"$TMP_ROOT/stdout" 2>"$TMP_ROOT/stderr" || status=$?
  else
    "$BASH" "$install_dir/ux-copy-note.sh" <<<"$3" >"$TMP_ROOT/stdout" 2>"$TMP_ROOT/stderr" || status=$?
  fi
  if [ -s "$TMP_ROOT/stdout" ]; then
    context=$(jq -ser 'select(length == 1) | .[0].hookSpecificOutput | select(.hookEventName == "PostToolUse") | .additionalContext | strings' "$TMP_ROOT/stdout") || context=invalid-envelope
  fi
  first=${context%%$'\n'*}
  assert_eq "$status" 0 "$1: allows the edit"
  assert_eq "$(cat -- "$TMP_ROOT/stderr")" '' "$1: no hidden diagnostic"
  assert_eq "$first" "$4" "$1: keyed context"
  case "$4" in
    'ux-copy-note: path='*)
      case "${context#*$'\n'}" in *"${EXPECTED_GUIDE:-$GUIDE}"*) first=present ;; *) first=missing ;; esac
      assert_eq "$first" present "$1: installed UX copy route"
      ;;
  esac
  if [ -n "${5:-}" ]; then
    case "${context#*$'\n'}" in *"$5"*) first=present ;; *) first=missing ;; esac
    assert_eq "$first" present "$1: diagnostic cause below key"
  fi
}

session_rows() {
  local XDG_CACHE_HOME="$TMP_ROOT/cache-${HOOK##*/}"
  local row target
  export XDG_CACHE_HOME
  while IFS='|' read -r row target; do
    check "$row leaves the reminder available" claude "$(edit Edit "$REPO" "$target" js)" ''
  done <<'EXCLUDED'
Markdown|guide.md
Documentation directory|docs/index.html
Architecture documentation|docs/architecture/engine.md
Test directory|tests/example.js
Test file|src/example.test.js
EXCLUDED
  while IFS='|' read -r row target; do
    check "First edit of $row" claude "$(edit Edit "$REPO" "$target" "$row")" "ux-copy-note: path=$target"
  done <<'SOURCE'
js|src/labels.js
cli|src/commands.rs
shell|shell/report.sh
legal-terms|docs/legal/terms.md
SOURCE
  check 'same session' claude "$(edit MultiEdit "$REPO" "$REPO/shell/New Panel.qml" js)" ''
  check 'Claude subagent' claude "$(edit MultiEdit "$REPO" "$REPO/shell/New Panel.qml" js child)" 'ux-copy-note: path=shell/New Panel.qml'
}

confined_session_row() {
  local HOME="$TMP_ROOT/confined-home"
  local XDG_CONFIG_HOME="$HOME/config" XDG_DATA_HOME="$HOME/data" XDG_CACHE_HOME="$HOME/cache"
  local XDG_STATE_HOME='' USERPROFILE="$HOME" payload
  export HOME XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME XDG_STATE_HOME USERPROFILE
  mkdir -p "$XDG_CACHE_HOME"
  printf 'not a directory' >"$HOME/.local"
  payload=$(edit Edit "$REPO" shell/Panel.qml confined)
  check 'confined session, first match' claude "$payload" 'ux-copy-note: path=shell/Panel.qml'
  assert_eq "$(jq -r '.hookSpecificOutput.additionalContext | contains("ux-copy-note: marker=unwritable")' "$TMP_ROOT/stdout")" false \
    'confined session: no marker warning'
  check 'confined session, second match' claude "$payload" ''
}

confined_session_row
printf 'not a directory' >"$TMP_ROOT/cache-file"
XDG_CACHE_HOME="$TMP_ROOT/cache-file" check 'unwritable cache' claude \
  "$(edit Edit "$REPO" shell/Panel.qml unwritable-cache)" 'ux-copy-note: path=shell/Panel.qml' 'ux-copy-note: marker=unwritable'
session_rows
printf '[env]\nQA_UI_PATHS = "ui/"\n' >"$REPO/kendex.settings.toml"
check 'project screenshot setting does not suppress the reminder' claude \
  "$(edit Edit "$REPO" src/output.js configured-qa-paths)" 'ux-copy-note: path=src/output.js'
QA_UI_PATHS='ui/' check 'environment screenshot setting does not suppress the reminder' claude \
  "$(edit Edit "$REPO" src/output.js environment-qa-paths)" 'ux-copy-note: path=src/output.js'
check 'Codex direct Write to a text resource' codex "$(edit Write "$REPO" ui/nested/View.txt codex-text)" 'ux-copy-note: path=ui/nested/View.txt'
install_skills "$FALLBACK/.agents/skills"
FIXTURE_INSTALL="$FALLBACK" EXPECTED_GUIDE="$FALLBACK/.agents/skills/ux-copy/SKILL.md" \
  check 'project install with no Git or settings' claude "$(edit Write "$FALLBACK" ui/View.tsx fallback)" 'ux-copy-note: path=ui/View.tsx'
check 'path outside any project' claude \
  "$(edit Edit "$REPO/shell" '../../home/Other.qml' outside)" ''

patch_payload() { # SESSION PATCH-BODY
  jq -cn --arg s "$1" --arg p "$2" --arg c "$REPO" \
    '{tool_name:"apply_patch",cwd:$c,session_id:$s,tool_input:{command:("*** Begin Patch\n"+$p+"\n*** End Patch")}}'
}
move_rows() {
  local XDG_CACHE_HOME="$TMP_ROOT/move-cache-${HOOK##*/}"
  export XDG_CACHE_HOME
  check 'Codex move from a test to an eligible destination' codex "$(
    patch_payload codex-move $'*** Update File: tests/Old.qml\n*** Move to: shell/nested/New Panel.qml'
  )" 'ux-copy-note: path=shell/nested/New Panel.qml'
}
check 'Codex ordinary update' codex "$(
  patch_payload codex-update '*** Update File: shell/Panel.qml'
)" 'ux-copy-note: path=shell/Panel.qml'
add_rows() {
  local XDG_CACHE_HOME="$TMP_ROOT/add-cache-${HOOK##*/}"
  export XDG_CACHE_HOME
  check 'Codex ordinary addition' codex "$(patch_payload codex-add '*** Add File: shell/Added.qml')" \
    'ux-copy-note: path=shell/Added.qml'
}
add_rows
move_rows
check 'Codex skips deletions and a move to a test path' codex "$(
  patch_payload codex-delete $'*** Delete File: shell/Removed.qml\n*** Update File: shell/Old.qml\n*** Move to: tests/Old.qml'
)" ''

check 'malformed payload' claude '{' 'ux-copy-note: reader=payload'
mkdir -p "$FALLBACK/.kendex/settings.toml"
FIXTURE_INSTALL="$FALLBACK" EXPECTED_GUIDE="$FALLBACK/.agents/skills/ux-copy/SKILL.md" \
  check 'unreadable settings do not suppress the reminder' claude \
    "$(edit Edit "$FALLBACK" src/notice.sh bad-setting)" 'ux-copy-note: path=src/notice.sh'
bad_candidate='*** Add File: missing/../Bad.qml'
valid_candidate='*** Add File: shell/Valid.qml'
check 'Codex unreadable path before eligible path' codex \
  "$(patch_payload bad-first "$bad_candidate"$'\n'"$valid_candidate")" \
  'ux-copy-note: path=shell/Valid.qml' 'ux-copy-note: reader=path'
check 'Codex unreadable path after eligible path' codex \
  "$(patch_payload bad-last "$valid_candidate"$'\n'"$bad_candidate")" \
  'ux-copy-note: path=shell/Valid.qml' 'ux-copy-note: reader=path'

NESTED="$REPO/nested"
SIBLING="$TMP_ROOT/sibling"
mkdir -p "$NESTED" "$SIBLING"
git -C "$SIBLING" init -q
touch "$NESTED/kendex.toml"
check 'nested project supplies the path root' claude \
  "$(edit Edit "$REPO" "$NESTED/views/Panel.txt" nested)" 'ux-copy-note: path=views/Panel.txt'
check 'sibling checkout supplies the path root' claude \
  "$(edit Edit "$REPO" "$SIBLING/layouts/Panel.txt" sibling)" 'ux-copy-note: path=layouts/Panel.txt'

mkdir -p "$REPO/docs"
printf 'old\n' >"$REPO/docs/update.md"
printf 'old\n' >"$REPO/shell/tracked.sh"
printf 'unchanged\n' >"$REPO/shell/Unchanged.qml"
git -C "$REPO" add docs/update.md shell/tracked.sh shell/Unchanged.qml
git -C "$REPO" commit -q -m tracked
printf 'new\n' >"$REPO/docs/update.md"
printf 'new\n' >"$REPO/shell/tracked.sh"
touch -t 201001010000 "$REPO/shell/Unchanged.qml"
index_before=$(git -C "$REPO" hash-object .git/index)
BASH_EVENT=$(jq -cn --arg c "$NESTED" '{tool_name:"Bash",cwd:$c,session_id:"bash-edit",tool_input:{command:"true"}}')
check 'Claude Bash skips tracked docs and sees the outer tracked shell edit' claude "$BASH_EVENT" 'ux-copy-note: path=shell/tracked.sh'
assert_eq "$(git -C "$REPO" hash-object .git/index)" "$index_before" 'Claude Bash leaves the Git index unchanged'
cp -- "$REPO/.git/index" "$TMP_ROOT/refreshable-index"
GIT_INDEX_FILE="$TMP_ROOT/refreshable-index" git -C "$REPO" status --porcelain=v1 -z --untracked-files=no --no-renames >/dev/null
refreshed_index=$(git -C "$REPO" hash-object "$TMP_ROOT/refreshable-index")
if [ "$refreshed_index" != "$index_before" ]; then refreshed=yes; else refreshed=no; fi
assert_eq "$refreshed" yes 'ordinary Git status refreshes the planted stale index'
check 'Claude direct edit after Bash is already marked' claude "$(edit Edit "$REPO" shell/Panel.qml bash-edit)" ''
printf 'bad index\n' >"$TMP_ROOT/corrupt-index"
git_status=0
expected_cause=$(GIT_INDEX_FILE="$TMP_ROOT/corrupt-index" LC_ALL=C git --no-optional-locks -C "$REPO" \
  status --porcelain=v1 -z --untracked-files=no --no-renames 2>&1) || git_status=$?
if [ "$git_status" -ne 0 ] && [ -n "$expected_cause" ]; then failed=yes; else failed=no; fi
assert_eq "$failed" yes 'Git emits a cause for the corrupt fixture index'
GIT_INDEX_FILE="$TMP_ROOT/corrupt-index" check 'Claude Bash preserves Git cause' claude \
  "$(jq -c '.session_id = "broken-index"' <<<"$BASH_EVENT")" 'ux-copy-note: reader=git-status' "$expected_cause"

early_parser_failure_row() {
  local bin="$TMP_ROOT/early-parser-bin" cause='jq fixture: status parser stopped before reading'
  mkdir -p "$bin"
  # The writer emits over 2 MiB of NUL records, exceeding the pipe buffer.
  # The parser returns without reading any of them.
  {
    printf '#!%s\n' "$BASH"
    cat <<'FIXTURE_GIT'
if [ "${4:-}" = status ]; then
  for ((record=0; record<8192; record++)); do
    printf ' M shell/nested/%0240d.qml\0' "$record" || exit $?
  done
  exit 0
fi
FIXTURE_GIT
    printf 'exec %q "$@"\n' "$(command -v git)"
  } >"$bin/git"
  printf '#!%s\nif [ "${1:-}" = -Rrs ]; then printf "%%s\\n" %q >&2; exit 5; fi\nexec %q "$@"\n' \
    "$BASH" "$cause" "$(command -v jq)" >"$bin/jq"
  chmod +x "$bin/git" "$bin/jq"
  PATH="$bin:$PATH" check 'Claude Bash names the early parser failure' claude \
    "$(jq -c '.session_id = "early-parser"' <<<"$BASH_EVENT")" 'ux-copy-note: reader=git-porcelain' "$cause"
}
early_parser_failure_row

# A git that warns and still answers: its words are not a path record.
mkdir -p "$TMP_ROOT/warning-git-bin"
printf '#!%s\ncase " $* " in *" status "*) echo "warning: planted" >&2 ;; esac\nexec %q "$@"\n' "$BASH" "$(command -v git)" \
  >"$TMP_ROOT/warning-git-bin/git"
chmod +x "$TMP_ROOT/warning-git-bin/git"
PATH="$TMP_ROOT/warning-git-bin:$PATH" check 'Claude Bash with a git warning' claude \
  "$(jq -c '.session_id = "warning-git"' <<<"$BASH_EVENT")" 'ux-copy-note: path=shell/tracked.sh'
BASH_EVENT=$(jq -c '.session_id = "shell-other"' <<<"$BASH_EVENT")
check 'Codex Bash stays silent' codex "$BASH_EVENT" ''

# Missing git stops only the Claude Bash branch, so an edit later in that
# session still gets the note.
NO_GIT_BIN="$TMP_ROOT/no-git-bin"
mkdir -p "$NO_GIT_BIN"
for tool in jq cat cp mkdir find; do ln -s -- "$(command -v "$tool")" "$NO_GIT_BIN/$tool"; done
no_git_rows() {
  local XDG_CACHE_HOME="$TMP_ROOT/no-git-cache-${HOOK##*/}" PATH="$NO_GIT_BIN"
  export XDG_CACHE_HOME PATH
  check 'Claude Bash without git' claude "$(edit Bash "$REPO" '' no-git)" 'ux-copy-note: missing-tool=git'
  check 'Claude edit after Bash without git, same session' claude \
    "$(edit Edit "$REPO" shell/Panel.qml no-git)" 'ux-copy-note: path=shell/Panel.qml'
}
no_git_rows

RELOCATED="$TMP_ROOT/relocated/kendex"
install_skills "$RELOCATED/skills"
CODEX_HOME="$RELOCATED" EXPECTED_GUIDE="$RELOCATED/skills/ux-copy/SKILL.md" \
  check 'relocated Codex native copy ending in kendex' codex-global \
    "$(edit Edit "$REPO" shell/Panel.qml global-codex)" 'ux-copy-note: path=shell/Panel.qml'
CODEX_HOME="$RELOCATED" EXPECTED_GUIDE="$RELOCATED/skills/ux-copy/SKILL.md" \
  check 'Codex global registration with two matching targets in one patch' codex-global \
    "$(patch_payload codex-two $'*** Add File: shell/First.qml\n*** Update File: ui/Second.tsx')" \
    'ux-copy-note: path=shell/First.qml'
# Git Bash and Cygwin pass a native Windows CODEX_HOME on with its
# backslashes; the hook runs as on that host, its OSTYPE included.
codex_backslash_rows() {
  local XDG_CACHE_HOME="$TMP_ROOT/backslash-cache-${HOOK##*/}" home="$TMP_ROOT/relocated/kendex" command
  export XDG_CACHE_HOME
  printf -v command 'OSTYPE=msys CODEX_HOME=%q bash %q' "${home//\//\\}" "$home/hooks/ux-copy-note.sh"
  CODEX_HOME="$home" FIXTURE_INSTALL="$home" FIXTURE_COMMAND="$command" \
    EXPECTED_GUIDE="$home/skills/ux-copy/SKILL.md" \
    check 'relocated Codex native copy named by a backslash CODEX_HOME' codex-global \
      "$(edit Edit "$REPO" shell/Panel.qml global-codex-backslash)" 'ux-copy-note: path=shell/Panel.qml'
}
codex_backslash_rows
RELOCATED="$SIBLING/codex-global"
install_skills "$SIBLING/.agents/skills"
install_skills "$HOME/.agents/skills"
CODEX_HOME="$RELOCATED" EXPECTED_GUIDE="$HOME/.agents/skills/ux-copy/SKILL.md" \
  check 'relocated global Codex uses its global guide' codex-global \
    "$(edit Edit "$REPO" shell/Panel.qml global-shared)" 'ux-copy-note: path=shell/Panel.qml'
mkdir -p "$TMP_ROOT/dotfiles/claude-home"
ln -s "$TMP_ROOT/dotfiles/claude-home" "$HOME/.claude"
[ -L "$HOME/.claude" ]
EXPECTED_GUIDE="$HOME/.agents/skills/ux-copy/SKILL.md" \
  check 'global Claude dotfiles alias' claude-global \
    "$(edit Edit "$REPO" shell/Panel.qml global-claude)" 'ux-copy-note: path=shell/Panel.qml'

# The carrier's payload has no cwd and an absolute file_path (vocab.ts).
pi_edit() { # PATH SESSION
  jq -cn --arg p "$1" --arg s "$2" '{tool_name:"Edit",session_id:$s,tool_input:{file_path:$p}}'
}
# A Pi global root moved into a checkout is spelled like that checkout's
# project install, and its shared tree holds a different guide.
pi_rows() {
  local XDG_CACHE_HOME="$TMP_ROOT/pi-cache-${HOOK##*/}"
  export XDG_CACHE_HOME
  KENDEX_HOOK_SCOPE=global KENDEX_HOOK_ROOT="$SIBLING/.pi" \
    EXPECTED_GUIDE="$HOME/.agents/skills/ux-copy/SKILL.md" \
    check 'relocated global Pi uses its global guide' pi-global \
      "$(pi_edit "$REPO/shell/Panel.qml" pi-relocated)" 'ux-copy-note: path=shell/Panel.qml'
}
pi_rows
# Pi's native file_path resolves through the Windows drive on these Bash hosts.
case "$OSTYPE" in
  msys* | cygwin*)
    drive_target=$(cygpath -aw "$REPO/ui/Panel.tsx")
    KENDEX_HOOK_SCOPE=global KENDEX_HOOK_ROOT="$SIBLING/.pi" \
      EXPECTED_GUIDE="$HOME/.agents/skills/ux-copy/SKILL.md" \
      check 'Pi edit with a Windows drive path' pi-global \
        "$(pi_edit "$drive_target" pi-drive-path)" 'ux-copy-note: path=ui/Panel.tsx'
    ;;
esac
mkdir -p "$TMP_ROOT/dotfiles/pi-home/agent"
ln -s "$TMP_ROOT/dotfiles/pi-home" "$HOME/.pi"
[ -L "$HOME/.pi" ]
install_skills "$HOME/.pi/agent/skills"
KENDEX_HOOK_SCOPE=global KENDEX_HOOK_ROOT="$HOME/.pi/agent" \
  EXPECTED_GUIDE="$HOME/.pi/agent/skills/ux-copy/SKILL.md" \
  check 'global Pi through a symlinked harness folder' pi-global \
    "$(pi_edit "$REPO/shell/Panel.qml" pi-global-alias)" 'ux-copy-note: path=shell/Panel.qml'
PI_PROJECT="$TMP_ROOT/pi-project"
mkdir -p "$TMP_ROOT/physical-pi" "$PI_PROJECT"
git -C "$PI_PROJECT" init -q
ln -s "$TMP_ROOT/physical-pi" "$PI_PROJECT/.pi"
[ -L "$PI_PROJECT/.pi" ]
install_skills "$PI_PROJECT/.agents/skills"
KENDEX_HOOK_SCOPE=project KENDEX_HOOK_ROOT="$PI_PROJECT" \
  EXPECTED_GUIDE="$PI_PROJECT/.agents/skills/ux-copy/SKILL.md" \
  check 'project Pi through a symlinked harness folder' pi-project \
    "$(pi_edit "$PI_PROJECT/Panel.qml" pi-project)" 'ux-copy-note: path=Panel.qml'

# A relative registration from engine::targets::direct_command cannot
# establish an install identity, even when its path matches a project layout.
for relative_home in rel-codex ./rel-codex/.codex ./rel-codex/.claude; do
  install_skills "$REPO/$relative_home/skills"
  printf -v command 'bash %q' "$relative_home/hooks/ux-copy-note.sh"
  CODEX_HOME="$relative_home" FIXTURE_INSTALL="$REPO" FIXTURE_COMMAND="$command" \
    check "relative Codex home $relative_home cannot establish install identity" codex-relative \
      "$(edit Edit "$REPO" shell/Panel.qml "codex-relative-${relative_home##*/}")" 'ux-copy-note: reader=install-layout'
done

ALIASED="$TMP_ROOT/aliased"
install_skills "$ALIASED/.agents/skills"
for harness in claude codex; do
  mkdir -p "$TMP_ROOT/physical-$harness"
  ln -s "$TMP_ROOT/physical-$harness" "$ALIASED/.$harness"
  [ -L "$ALIASED/.$harness" ]
  case "$harness" in
    claude) registry=.claude/settings.json ;;
    codex) registry=.codex/hooks.json ;;
  esac
  command=$(jq -er '.hooks.PostToolUse[].hooks[] | .command | select(contains("/ux-copy-note.sh"))' "$CATALOG/$registry")
  FIXTURE_INSTALL="$ALIASED" FIXTURE_COMMAND="$command" CLAUDE_PROJECT_DIR="$ALIASED" \
    EXPECTED_GUIDE="$ALIASED/.agents/skills/ux-copy/SKILL.md" \
    check "aliased project $harness registry" "$harness" \
      "$(edit Edit "$ALIASED" Panel.qml "aliased-$harness")" 'ux-copy-note: path=Panel.qml'
done
# A Pi copy run by a carrier that sets no KENDEX_HOOK_SCOPE is unbound for its
# whole session, on every tool call.
unbound_rows() {
  local XDG_CACHE_HOME="$TMP_ROOT/unbound-cache-${HOOK##*/}"
  export XDG_CACHE_HOME
  check 'unbound hook path' unbound "$(edit Edit "$REPO" shell/Panel.qml unbound)" 'ux-copy-note: reader=install-layout'
  check 'unbound hook path, same session' unbound "$(edit Bash "$REPO" '' unbound)" ''
}
unbound_rows

printf 'pass: %s   fail: %s\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
