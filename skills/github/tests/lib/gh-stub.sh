#!/usr/bin/env bash
# One `gh` fake for the shell suites, answering from files a test stages.
#
# The shell suites each wrote their own `gh` heredoc: a `case` over the
# handful of verbs that suite needed, seeded with whichever identity answers
# its code path asked for — `auth status`, `api user`, `repo view` — and a
# refusal for the rest. The answer sets differ per suite, so the duplication
# was never in them; it was in the scaffolding around them, and in a per-suite
# pile of STUB_* environment knobs that made a scenario something you read by
# tracing which knob a case branch happened to consult.
#
# Here the shape is inverted: the stub has no knowledge of any suite. Install
# and reset seed the three identity probes documented below. A test STAGES
# every other answer, and an unstaged call is refused, so a suite cannot pass
# on a call it never meant the code to make.
#
# Usage, from a test:
#
#   . "$TEST_DIR/lib/gh-stub.sh"
#   gh_stub_install "$TMP/bin"        # writes $TMP/bin/gh, exports STUB_DIR
#   PATH="$TMP/bin:$PATH"
#
#   gh_stub_answer pr-list '[]'                     # every `pr list` call
#   gh_stub_answer_seq api-graphql "$page_one"      # 1st `api graphql` call
#   gh_stub_answer_seq api-graphql "$page_two"      # 2nd, then refused
#   gh_stub_fail repo-view 1 'repository unavailable'
#   gh_stub_calls                                   # the argv of every call
#
# THE VERB is the first two argv words joined by `-`, with the second dropped
# when it is flag-shaped: `auth status` → `auth-status`, `api graphql -f q=…`
# → `api-graphql`, `pr list --state merged` → `pr-list`, `api
# repos/o/r/issues/1/comments` → that whole path after `api-`. When nothing
# is staged under that two-word verb, the FIRST word alone is tried — so
# `gh_stub_answer api '[]'` answers every api path a suite did not name one
# at a time, and staging neither is still a refusal.
#
# THE KEY a verb names is one file stem: the verb's words as written, with
# `/` spelled `%` because a stem is a file name. Two verbs can therefore
# reach one stem — `api-a/b` and `api-a%b` do — so a stem records the verb
# that staged it, and a staging under a second verb is REFUSED rather than
# overwriting the first one's answer without a word. Restaging the same verb
# is how a suite overrides a seeded answer or extends a sequence, and stays.
#
# A VERB IS NOT ALWAYS ENOUGH. Two `api graphql` calls carrying different
# queries are one verb, and answering both the same way would let a suite
# pass with the wrong query on the wire. So a staged verb may carry a
# selector — `api-graphql:mergeQueueEntry` — and the stub takes the first
# selector whose text occurs anywhere in the call's argv, falling back to the
# plain verb. Selectors are tried in the order they were staged.
#
# WHAT THIS DELIBERATELY DOES NOT DO. It does not read GH_TOKEN, GH_REPO or
# any other part of gh's own environment contract, and it does not judge a
# call's flags. A suite whose SUBJECT is which token gh was handed, or which
# filters a command sent, has to see those itself: the assertion is the whole
# point of that suite, and moving it in here would bury it. Those suites read
# `gh_stub_calls` and assert on the argv, or keep a bespoke fake.

# The auth suites set their own fixtures after clearing launcher inputs.
gh_stub_isolate_auth() {
  unset AGENT_RUNTIME_CONFINED KENDEX_LANE_ORIGIN ORCH_LANE_GH_TOKEN_FILE ORCH_LANE_GIT_DISPATCHER
  unset KENDEX_LANE_REAL_PROGRAM KENDEX_LANE_GH_DISPATCHER KENDEX_LANE_GIT_BASH KENDEX_LANE_GIT_LIB
  unset GH_TOKEN GITHUB_TOKEN GH_BOT_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN GH_HOST GH_REPO GITHUB_REPOSITORY
  unset ORCH_GH_READ_TOKEN_FILE ORCH_GH_PUSH_TOKEN_FILE KENDEX_GITHUB_VALIDATED_TOKEN
  unset GIT_EXEC_PATH GIT_CONFIG_COUNT GIT_CONFIG_PARAMETERS GIT_CONFIG_SYSTEM GIT_ASKPASS GIT_TERMINAL_PROMPT SSH_ASKPASS
  export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
  local fixture_dir
  local -a caller_path fixture_path=()
  IFS=: read -r -a caller_path <<<"$PATH"
  for fixture_dir in "${caller_path[@]}"; do
    case "$fixture_dir" in */kendex-lane-github/scripts/lane-bin|*/kendex-lane-github/programs/git-exec) continue ;; esac
    fixture_path+=("$fixture_dir")
  done
  PATH="$(IFS=:; printf '%s' "${fixture_path[*]}")"
}

# Install the launcher layout for synthetic confined rows. The caller
# chooses the two native fixture programs and the projected token path.
gh_stub_lane_bind() { # ALIAS GIT GH TOKEN REPO [MAIN [WORKTREE]]
  local lane="$1" native_git="$2" native_gh="$3" token="$4" repo="$5" exec_path script_dir entry name
  local main="${6:-$PWD}" worktree
  worktree="${7:-$main}"
  script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../scripts" && pwd)" || return
  exec_path="$(env -u GIT_EXEC_PATH "$native_git" --exec-path)" || return
  mkdir -p "$lane/programs/git-exec" "$lane/programs/gh-config" || return
  cp -R "$script_dir" "$lane/" || return
  ln -s "$native_git" "$lane/programs/git" || return
  ln -s "$native_gh" "$lane/programs/gh" || return
  ln -s "$token" "$lane/programs/token" || return
  ln -s "/$repo" "$lane/programs/repo" || return
  ln -s "$main" "$lane/programs/main" || return
  ln -s "$worktree" "$lane/programs/worktree" || return
  for entry in "$exec_path"/*; do
    [[ -e "$entry" ]] || continue
    name="${entry##*/}"
    [[ "$name" != git && "$name" != gh ]] || continue
    ln -s "$entry" "$lane/programs/git-exec/$name" || return
  done
  for name in git gh; do
    ln -s "$lane/scripts/lane-bin/$name" "$lane/programs/git-exec/$name" || return
  done
  export PATH="$lane/scripts/lane-bin:$PATH"
  export AGENT_RUNTIME_CONFINED=1 ORCH_LANE_GH_TOKEN_FILE="$token"
  export ORCH_LANE_GIT_DISPATCHER="$lane/scripts/lane-bin/git"
}

# _gh_stub_seed — stage the three identity answers. Install and reset both
# start from them, so the seeded owner/repo is written in one place.
#
# `repo view` answers the bare slug: the stub does not judge a call's flags, and
# every caller asks for it through the shared resolver, which runs
# `gh repo view --json nameWithOwner -q .nameWithOwner`.
_gh_stub_seed() {
  gh_stub_answer auth-status 'Logged in'
  gh_stub_answer api-user 'test-user'
  gh_stub_answer repo-view 'owner/repo'
}

# gh_stub_install DIR — write DIR/gh and export STUB_DIR beside it.
#
# The three identity answers are seeded because a suite that needs one is not
# asserting on it; restage any of them to say something else.
gh_stub_install() {
  gh_stub_isolate_auth
  local bin="$1"
  mkdir -p "$bin" || return 1
  STUB_DIR="${GH_STUB_DIR:-$bin/../gh-stub}"
  mkdir -p "$STUB_DIR" || return 1
  STUB_DIR="$(cd "$STUB_DIR" && pwd)" || return 1
  export STUB_DIR

  cat >"$bin/gh" <<'STUB' || return 1
#!/usr/bin/env bash
# Written by github/tests/lib/gh-stub.sh. Answers from $STUB_DIR.
set -uo pipefail

[ -n "${STUB_DIR:-}" ] || {
  printf 'gh-stub: STUB_DIR is unset, so nothing could be staged\n' >&2
  exit 70
}

printf '%s\n' "$*" >>"$STUB_DIR/gh.calls"

# The verb: the first word, plus the second when it is not flag-shaped. The
# first word alone is the fallback, so `api` can answer every api path a
# suite did not name one at a time.
verb="${1:-}"
fallback="${1:-}"
if [ "$#" -gt 1 ]; then
  case "${2:-}" in
  -*) ;;
  *) verb="$verb-$2" ;;
  esac
fi

# `/` cannot appear in a staged file's name; the staging helpers spell it the
# same way, so `api repos/o/r/labels` keys on `api-repos%o%r%labels`.
slug() { printf '%s' "$1" | tr '/' '%'; }

argv="$*"

# resolve BASE — the staged stem for BASE, or empty when nothing is staged
# under it. A selector wins over the plain key, in staging order:
# the index holds one `id<TAB>text` line per selector, and the first whose
# text occurs in this call's argv names the answer. The call ordinal is
# counted per resolved stem, so a sequence answers each call once; `.0` is
# the answer for every call and is what gh_stub_answer stages.
resolve() {
  local key="$1" sel_id sel_text n
  if [ -f "$STUB_DIR/$key.selectors" ]; then
    while IFS="$(printf '\t')" read -r sel_id sel_text; do
      [ -n "$sel_id" ] || continue
      case "$argv" in
      *"$sel_text"*)
        key="$key@$sel_id"
        break
        ;;
      esac
    done <"$STUB_DIR/$key.selectors"
  fi
  n=0
  [ -f "$STUB_DIR/$key.count" ] && n="$(cat "$STUB_DIR/$key.count")"
  n=$((n + 1))
  if [ -f "$STUB_DIR/$key.$n.out" ]; then
    printf '%s' "$n" >"$STUB_DIR/$key.count"
    printf '%s' "$STUB_DIR/$key.$n"
  elif [ -f "$STUB_DIR/$key.0.out" ]; then
    printf '%s' "$n" >"$STUB_DIR/$key.count"
    printf '%s' "$STUB_DIR/$key.0"
  fi
}

# known KEY — true when anything at all was staged under KEY. A key that is
# known but has no answer left is a REFUSAL, never a fall-through: a sequence
# that ran out means the code polled once more than the suite said it would,
# and answering that from a broad one-word key would hide it.
known() {
  local stem="$1"
  [ -f "$STUB_DIR/$stem.selectors" ] && return 0
  set -- "$STUB_DIR/$stem".*.out
  [ -f "$1" ]
}

key="$(slug "$verb")"
pick="$(resolve "$key")"
if [ -z "$pick" ] && [ "$fallback" != "$verb" ] && ! known "$key"; then
  pick="$(resolve "$(slug "$fallback")")"
fi

if [ -z "$pick" ]; then
  printf 'gh-stub: nothing staged for %s (argv: %s)\n' "$key" "$argv" >&2
  exit 1
fi

[ -s "$pick.err" ] && cat "$pick.err" >&2
cat "$pick.out"
status=0
[ -f "$pick.status" ] && status="$(cat "$pick.status")"
exit "$status"
STUB
  chmod +x "$bin/gh" || return 1

  : >"$STUB_DIR/gh.calls"
  _gh_stub_seed
}

# _gh_stub_key VERB — the staged-file stem for VERB, registering a selector
# when VERB carries one. Prints the stem.
#
# The stem records the verb that staged it and refuses a second: `api-a/b`
# and `api-a%b` are one stem, and letting the second overwrite the first is
# the fail-open a fake exists to prevent. The same verb restages freely.
_gh_stub_key() {
  local verb="$1" sel="" base id owner
  case "$verb" in
  *:*)
    sel="${verb#*:}"
    verb="${verb%%:*}"
    ;;
  esac
  base="$(printf '%s' "$verb" | tr '/' '%')"
  owner="${STUB_DIR:?}/$base.verb"
  if [ -f "$owner" ] && [ "$(cat "$owner")" != "$verb" ]; then
    printf 'gh-stub: %s already keys on %s; %s would overwrite it\n' \
      "$(cat "$owner")" "$base" "$verb" >&2
    return 1
  fi
  printf '%s' "$verb" >"$owner" || return 1
  [ -n "$sel" ] || {
    printf '%s' "$base"
    return 0
  }
  # A selector's id is its position in the index, so restaging the same
  # selector text reuses its slot instead of shadowing it with a second one.
  id=""
  if [ -f "$STUB_DIR/$base.selectors" ]; then
    id="$(awk -F'\t' -v want="$sel" '$2 == want { print $1; exit }' \
      "$STUB_DIR/$base.selectors")"
  fi
  if [ -z "$id" ]; then
    id=0
    [ -f "$STUB_DIR/$base.selectors" ] &&
      id="$(wc -l <"$STUB_DIR/$base.selectors" | tr -d ' ')"
    id=$((id + 1))
    printf '%s\t%s\n' "$id" "$sel" >>"$STUB_DIR/$base.selectors"
  fi
  printf '%s@%s' "$base" "$id"
}

# gh_stub_answer VERB TEXT — TEXT answers every call of VERB.
gh_stub_answer() {
  local key
  key="$(_gh_stub_key "$1")" || return 1
  rm -f "${STUB_DIR:?}/$key".[0-9]*.out "${STUB_DIR:?}/$key".[0-9]*.err \
    "${STUB_DIR:?}/$key".[0-9]*.status "${STUB_DIR:?}/$key.count"
  printf '%s\n' "$2" >"$STUB_DIR/$key.0.out"
}

# gh_stub_answer_seq VERB TEXT — TEXT answers the NEXT unstaged call of VERB.
# A call past the last staged one is refused, which is what makes "the code
# polled once more than it should have" a failure rather than a repeat.
#
# Staging after a call of VERB has been served starts another sequence:
# the served count and the earlier answers go, and TEXT becomes the first
# answer. A scenario that restages a verb the previous scenario consumed is
# saying "from here, this", and serving the previous scenario's unconsumed
# answer instead would be a suite going green over the wrong response.
gh_stub_answer_seq() {
  local key n=1
  key="$(_gh_stub_key "$1")" || return 1
  if [ -f "${STUB_DIR:?}/$key.count" ]; then
    rm -f "${STUB_DIR:?}/$key".[0-9]*.out "${STUB_DIR:?}/$key".[0-9]*.err \
      "${STUB_DIR:?}/$key".[0-9]*.status "${STUB_DIR:?}/$key.count"
  fi
  rm -f "${STUB_DIR:?}/$key.0.out"
  while [ -f "$STUB_DIR/$key.$n.out" ]; do n=$((n + 1)); done
  printf '%s\n' "$2" >"$STUB_DIR/$key.$n.out"
}

# gh_stub_fail VERB CODE [STDERR [STDOUT]] — VERB exits CODE with both streams.
gh_stub_fail() {
  local key
  key="$(_gh_stub_key "$1")" || return 1
  rm -f "${STUB_DIR:?}/$key".[0-9]*.out "${STUB_DIR:?}/$key".[0-9]*.err \
    "${STUB_DIR:?}/$key".[0-9]*.status "${STUB_DIR:?}/$key.count"
  : >"$STUB_DIR/$key.0.out"
  printf '%s' "$2" >"$STUB_DIR/$key.0.status"
  [ "$#" -lt 3 ] || printf '%s\n' "$3" >"$STUB_DIR/$key.0.err"
  [ "$#" -lt 4 ] || printf '%s\n' "$4" >"$STUB_DIR/$key.0.out"
}

# gh_stub_calls — the argv of every call so far, one per line.
gh_stub_calls() { cat "$STUB_DIR/gh.calls" 2>/dev/null; }

# gh_stub_reset — forget every staged answer and every recorded call, then
# reseed the identity answers. A suite calls this between scenarios so one
# scenario's leftovers cannot answer the next one's calls.
gh_stub_reset() {
  rm -f "${STUB_DIR:?}"/*.out "${STUB_DIR:?}"/*.err "${STUB_DIR:?}"/*.status \
    "${STUB_DIR:?}"/*.count "${STUB_DIR:?}"/*.selectors "${STUB_DIR:?}"/*.verb \
    "${STUB_DIR:?}/gh.calls"
  : >"$STUB_DIR/gh.calls"
  _gh_stub_seed
}
