#!/usr/bin/env bash
# `worktree create` against active work: the ownership guards, the option
# parsing and `--base <default>` as one table, then the concurrent claim.
# Inputs: skills/worktree/scripts/worktree skills/github/scripts/lib/gh-repo.sh
set -euo pipefail
# The fixtures name their default branch without probing the API.
export WORKTREE_DEFAULT_BRANCH=main
# A pre-commit hook exports GIT_DIR and GIT_INDEX_FILE, which point every git
# call below at the real repository; -C overrides neither.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/messages.sh
source "$TEST_DIR/lib/messages.sh"
PACKAGE_DIR="$(cd "$TEST_DIR/.." && pwd)"
WORKTREE_SCRIPT="${WORKTREE_SCRIPT:-$PACKAGE_DIR/scripts/worktree}"
TMP_ROOT="$(mktemp -d)" || { echo "worktree_create_active_guard: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "worktree_create_active_guard: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "worktree_create_active_guard: scratch=resolve-failed" >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT
# The real git, resolved before any row puts a stub ahead of it on PATH.
REAL_GIT="$(command -v git)"
CASE="${1:-all}"
[[ "$CASE" == all || "$CASE" == native-ownership || "$CASE" == forge-selection ]] || exit 2

PASS=0
FAIL=0

assert_eq() {
  local got="$1" want="$2" name="$3"
  if [[ "$got" == "$want" ]]; then
    PASS=$((PASS + 1))
    printf '  ok    %s\n' "$name"
  else
    FAIL=$((FAIL + 1))
    printf '  FAIL  %s\n        expected: %s\n        got:      %s\n' "$name" "$want" "$got"
  fi
}

# A checkout with a bare origin, the sibling trees/ base, and a `gh` stub that
# answers `pr list` from GH_STATE (an open PR #42 when open-pr exists, a
# failure when fail-gh does, a pause when slow-gh does) and `pr view` from the
# stored document pr-42.json, or a failure when fail-gh exists. With gh-hint
# present every answer comes with the hint gh 2.105.0 writes to stderr on
# success.
make_repo() {
  local root="$1"
  mkdir -p "$root/main" "$root/bin" "$root/gh-state"
  git -C "$root/main" init -q -b main
  git -C "$root/main" config user.email test@example.com
  git -C "$root/main" config user.name Test
  git -C "$root/main" config commit.gpgsign false
  git -C "$root/main" config gc.auto 0
  git -C "$root/main" config maintenance.auto false
  printf 'base\n' >"$root/main/base.txt"
  git -C "$root/main" add base.txt
  git -C "$root/main" commit -q -m base
  printf 'WORKTREE_BASE_DIR="../trees"\n' >"$root/main/.env.local"
  printf '.env.local\n' >>"$root/main/.git/info/exclude"
  git init -q --bare "$root/origin.git"
  git -C "$root/origin.git" config gc.auto 0
  git -C "$root/origin.git" config maintenance.auto false
  git -C "$root/main" config "url.$root/origin.git.insteadOf" https://github.com/fixture/repo.git
  git -C "$root/main" remote add origin https://github.com/fixture/repo.git
  git -C "$root/main" push -q -u origin main

  cat >"$root/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
# --state is honoured: the script asks this command two different questions,
# for OPEN pull requests as an ownership signal and for MERGED ones as the
# proof a squash-merged branch is not rebasable. This fixture's branch has no
# merged pull request, so the merged query answers nothing.
want_state=""
selected_repo=""
prev=""
for arg in "$@"; do
  [[ "$prev" != "--state" ]] || want_state="$arg"
  [[ "$prev" != "--repo" ]] || selected_repo="$arg"
  prev="$arg"
done
if [[ -f "${GH_STATE:?}/gh-hint" ]]; then
  printf 'hint: if you need to wait for this pull request to be reviewed, merged, or closed\n' >&2
fi
case "${1:-}:${2:-}" in
  auth:status)
    # gh 2.45 predates auth status JSON (introduced in 2.81).
    # https://github.com/cli/cli/releases/tag/v2.81.0
    if [[ -f "${GH_STATE:?}/legacy-gh" && "$*" == *" --json "* ]]; then
      printf '%s\n' 'unknown flag: --json' >&2
      exit 1
    fi
    if [[ -f "${GH_STATE:?}/auth-unreadable" ]]; then exit 43; fi
    if [[ -f "$GH_STATE/enterprise" && "$*" == *" --hostname enterprise.example "* ]]; then
      printf '%s\n' '{"hosts":{"enterprise.example":[]}}'
    else
      printf '%s\n' '{"hosts":{}}'
    fi
    ;;
  config:get)
    # The host-specific user key is absent on an unconfigured host.
    # https://github.com/cli/cli/blob/v2.45.0/pkg/cmd/config/get/get.go#L48-L71
    [[ "$*" == "config get user --host "* ]] || exit 1
    if [[ -f "${GH_STATE:?}/auth-unreadable" ]]; then exit 43; fi
    if [[ -f "$GH_STATE/enterprise" && "$5" == enterprise.example ]]; then
      printf 'fixture-user\n'
      exit 0
    fi
    exit 1
    ;;
  pr:list)
    if [[ -f "${GH_STATE:?}/fail-gh" ]]; then
      printf 'simulated gh failure\n' >&2
      exit 42
    fi
    if [[ -f "${GH_STATE:?}/slow-gh" ]]; then
      sleep 0.2
    fi
    if [[ "$want_state" == open && -f "${GH_STATE:?}/gh-default" ]]; then
      selected_repo="${selected_repo:-${GH_REPO:-${GITHUB_REPOSITORY:-$(cat "$GH_STATE/gh-default")}}}"
      if [[ "$selected_repo" != github.com/fixture/repo ]]; then
        printf '43\thttps://github.com/other/foreign/pull/43\n'
        exit 0
      fi
    fi
    if [[ "$want_state" == open && -f "${GH_STATE:?}/open-pr" ]]; then
      if [[ -f "$GH_STATE/expected-repo" && "$selected_repo" != "$(<"$GH_STATE/expected-repo")" ]]; then
        exit 44
      fi
      printf '42\thttps://example.test/pull/42\n'
    fi
    ;;
  pr:view)
    # `pr view <n> --json <fields> -q <query>`: the stored document is the
    # field set gh returns, and the query runs over it.
    if [[ -f "${GH_STATE:?}/fail-gh" ]]; then
      printf 'simulated gh failure\n' >&2
      exit 42
    fi
    shift 3
    query=""
    while [[ $# -gt 0 ]]; do
      case "$1" in
        -q | --jq) query="$2"; shift 2 ;;
        *) shift ;;
      esac
    done
    jq -r "$query" "${GH_STATE:?}/pr-42.json"
    ;;
esac
STUB
  cat >"$root/bin/ssh" <<'STUB'
#!/bin/bash
case "$*" in
  "-G github-fixture"|"-G ssh://git@github-fixture"|"-G ssh://git@github-qualified:2222")
    printf 'hostname github.com\n'
    ;;
  "-G github-qualified") printf 'hostname github-qualified\n' ;;
  *) exit 1 ;;
esac
STUB
  chmod +x "$root/bin/gh" "$root/bin/ssh"
}

# --- create against active work: one table -------------------------------------
# A row builds its own checkout from a step word list, runs one `create` line
# from the main checkout under the row's environment, and pins the exit
# status, stdout (usage text by its first line), stderr whole, and what is
# left: the main checkout's branch, head and dirty files, the per-worktree
# config, every directory under the trees base with its registration, branch
# and head, the local branches beside main, and the topic worktree's dirty
# files.

ROOT=""
MAIN=""
TREES_DIR=""
WT=""
PRE=""
END=""
ROW_ENV=()
ROW_PATH=""

# Create the topic worktree through the script itself, so its shape is the
# one `create` leaves rather than a hand-built approximation.
fixture_create() {
  (cd "$MAIN" && env PATH="$ROOT/bin:$PATH" GH_STATE="$ROOT/gh-state" "$WORKTREE_SCRIPT" create "$@" >/dev/null 2>"$ROOT/fixture.err") && return 0
  echo "FIXTURE: create $* failed: $(cat "$ROOT/fixture.err")" >&2
  exit 2
}

step() {
  case "$1" in
    # The bare world: the checkout and its origin, nothing else.
    -) ;;
    wt) fixture_create topic ;;
    # The topic branch has a commit of its own and is published.
    push)
      printf 'feature\n' >"$WT/feature.txt"
      git -C "$WT" add feature.txt
      git -C "$WT" commit -q -m feature
      git -C "$WT" push -q -u origin topic
      ;;
    # A commit of its own, never pushed, and an uncommitted file beside it.
    local-work)
      printf 'local commit\n' >"$WT/local.txt"
      git -C "$WT" add local.txt
      git -C "$WT" commit -q -m 'unpublished local work'
      printf 'dirty\n' >"$WT/dirty.txt"
      ;;
    # main moves on after the topic branch, so a restack would rebase.
    advance)
      printf 'main advance\n' >"$MAIN/main-advance.txt"
      git -C "$MAIN" add main-advance.txt
      git -C "$MAIN" commit -q -m 'advance main'
      git -C "$MAIN" push -q origin main
      ;;
    remote-advance:*)
      remote_clone "${1#remote-advance:}"
      printf 'remote source\n' > "$ROOT/remote-work/added.txt"
      git -C "$ROOT/remote-work" add added.txt
      git -C "$ROOT/remote-work" commit -qm remote
      git -C "$ROOT/remote-work" push -q origin "${1#remote-advance:}"
      ;;
    # Another clone merges the branch into main and pushes, so the main
    # checkout's origin/main predates the merge.
    remote-merge:*)
      remote_clone main
      git -C "$ROOT/remote-work" merge -q --no-ff -m "merge ${1#remote-merge:}" "origin/${1#remote-merge:}"
      git -C "$ROOT/remote-work" push -q origin main
      ;;
    open-pr) touch "$ROOT/gh-state/open-pr" ;;
    pr-json)
      printf '{"headRefName":"topic","headRefOid":"%s","isCrossRepository":false}\n' \
        "$(git -C "$MAIN" rev-parse origin/topic)" >"$ROOT/gh-state/pr-42.json"
      ;;
    lock) git -C "$MAIN" worktree lock --reason 'owner session is active' "$WT" ;;
    # The checkout and its local branch are gone; only the remote and the PR remain.
    dropped)
      git -C "$MAIN" worktree remove "$WT"
      git -C "$MAIN" branch -D topic >/dev/null
      ;;
    # A branch on the remote only.
    remote:*) remote_only "${1#remote:}" ;;
    # A second remote that cannot be reached, or one that holds the branch.
    flaky-remote) git -C "$MAIN" remote add flaky "$ROOT/does-not-exist.git" ;;
    second:*)
      git init -q --bare -b main "$ROOT/second.git"
      git -C "$MAIN" remote add second "$ROOT/second.git"
      git -C "$MAIN" branch "${1#second:}" main
      git -C "$MAIN" push -q second "${1#second:}"
      git -C "$MAIN" branch -D "${1#second:}" >/dev/null
      ;;
    no-origin) git -C "$MAIN" remote remove origin ;;
    git-only) git -C "$MAIN" remote set-url origin "$ROOT/origin.git" ;;
    other-forge)
      git -C "$MAIN" config --add "url.$ROOT/origin.git.insteadOf" https://gitlab.com/fixture/repo.git
      git -C "$MAIN" remote set-url origin https://gitlab.com/fixture/repo.git
      ;;
    legacy-gh) touch "$ROOT/gh-state/legacy-gh" ;;
    no-gh)
      ROW_PATH="$ROOT/no-gh"
      mkdir -p "$ROW_PATH"
      local tool tool_path
      for tool in awk bash basename cat chmod cmp cp cut date diff dirname env find flock git \
                  git-receive-pack git-upload-pack grep head hostname id jq ln ls mkdir mktemp mv paste \
                  ps python3 readlink realpath rm rmdir sed sh sleep sort ssh stat tail touch tr uname uniq wc; do
        tool_path="$(command -v "$tool" 2>/dev/null)" || continue
        [[ "$tool_path" != /* ]] || ln -s "$tool_path" "$ROW_PATH/$tool"
      done
      ;;
    provider:*)
      local url host=github.com
      case "${1#provider:}" in
        mixed-case) url=https://GitHub.com/fixture/repo.git ;;
        www) url=https://www.github.com/fixture/repo.git ;;
        https-port) url=https://github.com:443/fixture/repo.git ;;
        ssh-port) url=ssh://git@github.com:22/fixture/repo.git ;;
        ssh-public) url=ssh://git@ssh.github.com:443/fixture/repo.git ;;
        git-plus-ssh) url=git+ssh://git@github.com/fixture/repo.git ;;
        ssh-plus-git) url=ssh+git://git@github.com/fixture/repo.git ;;
        ssh-alias) url=git@github-fixture:fixture/repo.git ;;
        qualified-alias) url=ssh://git@github-qualified:2222/fixture/repo.git ;;
        enterprise)
          host=enterprise.example
          url=https://enterprise.example/fixture/repo.git
          touch "$ROOT/gh-state/enterprise"
          ;;
        enterprise-selected)
          host=enterprise.example
          url=https://enterprise.example/fixture/repo.git
          ROW_ENV+=("GH_HOST=enterprise.example")
          ;;
        unread)
          url=https://enterprise.example/fixture/repo.git
          touch "$ROOT/gh-state/auth-unreadable"
          ;;
      esac
      git -C "$MAIN" config --add "url.$ROOT/origin.git.insteadOf" "$url"
      git -C "$MAIN" remote set-url origin "$url"
      printf '%s/fixture/repo\n' "$host" >"$ROOT/gh-state/expected-repo"
      ;;
    # A local branch beside main with a commit of its own.
    local:*) own_branch "${1#local:}" ;;
    # A local branch at main's head, holding nothing main lacks.
    stale:*) git -C "$MAIN" branch "${1#stale:}" main ;;
    drop-local:*) git -C "$MAIN" branch -D "${1#drop-local:}" >/dev/null ;;
    # A local branch pushed to origin and kept.
    publish:*) git -C "$MAIN" push -q origin "${1#publish:}" ;;
    # The topic branch checked out in the main checkout itself.
    main-checkout) git -C "$MAIN" checkout -q -b topic ;;
    main-dirty)
      printf 'changed base\n' >>"$MAIN/base.txt"
      printf 'staged\n' >"$MAIN/staged.txt"
      git -C "$MAIN" add staged.txt
      printf 'untracked\n' >"$MAIN/untracked.txt"
      ;;
    # A worktree for another branch, published.
    other-wt)
      fixture_create other
      git -C "$TREES_DIR/other" push -q -u origin other
      ;;
    # The target directory exists with no .git: a concurrent or interrupted creator.
    orphan)
      mkdir -p "$WT"
      printf 'keep\n' >"$WT/owner-marker"
      ;;
    # The trees base inside the checkout, where `git -C` could search upward.
    in-repo)
      printf 'WORKTREE_BASE_DIR="trees"\n' >"$MAIN/.env.local"
      TREES_DIR="$MAIN/trees"
      WT="$TREES_DIR/topic"
      ;;
    fail-gh) touch "$ROOT/gh-state/fail-gh" ;;
    gh-hint) touch "$ROOT/gh-state/gh-hint" ;;
    redirect-gh)
      printf '%s\n' github.com/other/foreign >"$ROOT/gh-state/gh-default"
      ROW_ENV+=("GH_REPO=other/foreign" "GITHUB_REPOSITORY=another/foreign")
      ;;
    # A git whose every `fetch` fails, ahead of the real one on the row's PATH.
    fail-fetch)
      cat >"$ROOT/bin/git" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
for arg in "$@"; do
  if [[ "$arg" == "fetch" ]]; then
    printf 'simulated fetch failure\n' >&2
    exit 42
  fi
done
exec "${GIT_REAL:?}" "$@"
STUB
      chmod +x "$ROOT/bin/git"
      ROW_ENV+=(GIT_REAL="$REAL_GIT")
      ;;
    # A git whose every `merge-base` fails: an ancestry that cannot be read.
    fail-ancestry)
      cat >"$ROOT/bin/git" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
for arg in "$@"; do
  if [[ "$arg" == "merge-base" ]]; then
    printf 'simulated merge-base failure\n' >&2
    exit 128
  fi
done
exec "${GIT_REAL:?}" "$@"
STUB
      chmod +x "$ROOT/bin/git"
      ROW_ENV+=(GIT_REAL="$REAL_GIT")
      ;;
    bad-origin) git -C "$MAIN" remote set-url origin "$ROOT/missing-origin.git" ;;
    bot) ROW_ENV+=(BOT_NAME=robot BOT_EMAIL=robot@example.test) ;;
    *)
      echo "UNKNOWN-STEP: $1" >&2
      exit 2
      ;;
  esac
}

# A commit main lacks, made without touching the main checkout's tree.
own_branch() {
  git -C "$MAIN" branch "$1" "$(git -C "$MAIN" commit-tree -p main -m "work on $1" 'main^{tree}')"
}

remote_clone() {
  git clone -q -b "$1" "$ROOT/origin.git" "$ROOT/remote-work"
  git -C "$ROOT/remote-work" config user.name Test
  git -C "$ROOT/remote-work" config user.email test@example.com
  git -C "$ROOT/remote-work" config commit.gpgsign false
  git -C "$ROOT/remote-work" config gc.auto 0
  git -C "$ROOT/remote-work" config maintenance.auto false
}

remote_only() {
  own_branch "$1"
  git -C "$MAIN" push -q origin "$1"
  git -C "$MAIN" branch -D "$1" >/dev/null
}

build() {
  local word
  ROOT="$TMP_ROOT/$1"
  shift
  MAIN="$ROOT/main"
  TREES_DIR="$ROOT/trees"
  WT="$TREES_DIR/topic"
  ROW_ENV=("GH_HOST=")
  ROW_PATH=""
  make_repo "$ROOT"
  for word in "$@"; do step "$word"; done
  PRE="$(topic_head)"
  END="$(git -C "$MAIN" rev-parse HEAD)"
}

# The topic branch's head: the registered worktree's, else the remote's, else
# none. A bare directory is never asked, since `git -C` would search upward
# from it and answer for the main checkout.
topic_head() {
  if [[ -e "$WT/.git" ]]; then
    git -C "$WT" rev-parse HEAD 2>/dev/null || { echo "FIXTURE: the topic worktree at $WT has no readable HEAD" >&2; exit 2; }
  else
    git -C "$MAIN" rev-parse origin/topic 2>/dev/null || true
  fi
}

# An oid by name: main's head at fixture end, the topic head the row was
# built with, or other.
head_alias() {
  local oid="$1"
  if [[ "$oid" == "$END" ]]; then
    printf 'end'
  elif [[ "$oid" == "$PRE" ]]; then
    printf 'pre'
  else
    printf 'other'
  fi
}

# main=<branch>@<head>/<porcelain> cfg=<extensions.worktreeConfig> trees=<dir:reg@branch@head|dir:dir[file:line]>,... branches=<beside main> dirty=<topic porcelain>
state() {
  local trees="" name dir dirty branches main_dirty
  for dir in "$TREES_DIR"/*; do
    [[ -e "$dir" ]] || continue
    name="${dir##*/}"
    if git -C "$MAIN" worktree list --porcelain | grep -qxF "worktree $dir"; then
      trees="$trees,$name:reg@$(git -C "$dir" branch --show-current)@$(head_alias "$(git -C "$dir" rev-parse HEAD)")"
    else
      trees="$trees,$name:dir[$(for f in "$dir"/* "$dir"/.[!.]*; do [[ -e "$f" ]] || continue; printf '%s:%s' "${f##*/}" "$(head -1 "$f" 2>/dev/null || printf dir)"; done)]"
    fi
  done
  branches="$(git -C "$MAIN" for-each-ref --format='%(refname)' refs/heads | sed 's|^refs/heads/||' | grep -vx main | paste -s -d ',' -)"
  dirty=""
  [[ -e "$WT/.git" ]] && dirty="$(git -C "$WT" status --porcelain | paste -s -d ',' -)"
  main_dirty="$(git -C "$MAIN" status --porcelain | paste -s -d ',' -)"
  printf 'main=%s@%s/%s cfg=%s trees=%s branches=%s dirty=%s' \
    "$(git -C "$MAIN" branch --show-current)" "$(head_alias "$(git -C "$MAIN" rev-parse HEAD)")" "${main_dirty:-clean}" \
    "$(git -C "$MAIN" config --get extensions.worktreeConfig 2>/dev/null || printf '%s' -)" \
    "${trees#,}" "${branches:--}" "${dirty:--}"
}

# Paths by their names; stdout is cut at its first Usage line, which pins
# which usage text printed without pinning the help body.
alias_text() {
  message_records |
  { if [[ "${1:-}" == usage ]]; then sed '/^Usage: /q'; else cat; fi; } |
    sed -e "s|${PRE:-<no-pre>}|<pre>|g" -e "s|$WT|<topic>|g" -e "s|$TREES_DIR/other|<other>|g" -e "s|$MAIN|<main>|g" -e "s|$ROOT|<root>|g" -e "s|$WORKTREE_SCRIPT|<worktree>|g" \
      -e 's/;/\\;/g' | paste -s -d ';' -
}

run() {
  local -a argv
  local rc=0 row_path="${ROW_PATH:-$ROOT/bin:$PATH}"
  read -r -a argv <<<"$1"
  if [[ -n "$ROW_PATH" ]] && PATH="$row_path" command -v gh >/dev/null; then
    printf 'FIXTURE: gh is on the no-gh fixture PATH\n' >&2
    return 2
  fi
  (cd "$MAIN" && env PATH="$row_path" GH_STATE="$ROOT/gh-state" ${ROW_ENV[@]+"${ROW_ENV[@]}"} "$WORKTREE_SCRIPT" ${argv[@]+"${argv[@]}"} >"$ROOT/out" 2>"$ROOT/err") || rc=$?
  printf 'rc=%s out=%s err=%s %s' "$rc" "$(alias_text usage <"$ROOT/out")" "$(alias_text <"$ROOT/err")" "$(state)"
}

out_text() {
  case "$1" in
    -) printf '' ;;
    topic) printf '<topic>' ;;
    other) printf '<other>' ;;
    usage) printf 'worktree-help: create' ;;
    *) printf 'UNKNOWN-OUT-SPEC:%s' "$1" ;;
  esac
}

# The implicit-reuse refusal of the topic worktree for an issue, with the
# lines its state adds: `clean|dirty`, `up` (a tracking upstream) or `noup`,
# `pr` (the open PR), `lock`.

# The duplicate-branch refusal for a branch with a signal: `pr`, `local`, or
# `remote`.

err_text() {
  local spec branch signal
  case "$1" in
    -) printf '' ;;
    implicit:*) printf 'worktree-worktree-owned: <topic>' ;;
    dup:*) spec="${1#dup:}"; branch="${spec%:*}"; signal="${spec##*:}"
      case "$signal" in pr) signal=pr ;; local) signal=local ;; remote|second) signal=remote ;; esac
      printf 'worktree-branch-owned: branch=%s source=%s' "$branch" "$signal" ;;
    main-checkout) printf 'worktree-branch-main-owned: topic' ;;
    transfer-mismatch) printf 'worktree-transfer-branch-mismatch: expected=other actual=topic' ;;
    incomplete) printf 'worktree-path-incomplete: <topic>' ;;
    gh-fail) printf 'worktree-pr-query-failed: topic' ;;
    provider-unread) printf 'worktree-github-selection-unreadable: <main>' ;;
    pr-missing) printf 'worktree-pr-branch-missing: 42' ;;
    fetch-fail) printf 'worktree-ownership-fetch-failed: origin' ;;
    *+*) err_text "${1%%+*}"; printf ';'; err_text "${1#*+}" ;;
    skipped-remote:*) printf 'worktree-remote-unreachable: %s' "${1#skipped-remote:}" ;;
    no-origin) printf 'worktree-origin-required: origin' ;;
    remote-fail) printf 'worktree-ownership-query-failed: origin' ;;
    unknown-option) printf 'worktree-create-option-unknown: --bogus' ;;
    in-base:*) spec="${1#in-base:}"; printf 'worktree-branch-in-base: branch=topic source=%s tip=<pre>' "${spec/both/local+origin}" ;;
    default-branch) printf 'worktree-branch-default: main' ;;
    *) printf 'UNKNOWN-ERR-SPEC:%s' "$1" ;;
  esac
}

# label|fixture (- for the bare world)|command|rc|out|err|state
ROWS='
a published, locked, PR-backed worktree refuses implicit reuse with every signal and moves nothing|wt push advance open-pr lock|create topic|75|-|implicit:topic:clean,up,pr,lock|main=main@end/clean cfg=true trees=topic:reg@topic@pre branches=topic dirty=-
--reuse adopts the owned branch and keeps it at its published head over the advanced main|wt push advance open-pr|create topic --reuse|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@topic@pre branches=topic dirty=-
an open PR still owns the branch after its checkout is dropped|wt push open-pr dropped|create topic|75|-|dup:topic:pr|main=main@end/clean cfg=true trees= branches=- dirty=-
--pr checks the PR head out for inspection|wt push open-pr dropped pr-json|create topic --pr 42|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@topic@pre branches=topic dirty=-
dirty, unpublished local work is ownership on its own|wt local-work|create topic|75|-|implicit:topic:dirty,noup|main=main@end/clean cfg=true trees=topic:reg@topic@pre branches=topic dirty=?? dirty.txt
a remote branch one commit ahead of main is ownership with no PR and no checkout|remote:topic|create topic|75|-|dup:topic:remote|main=main@end/clean cfg=- trees= branches=- dirty=-
an origin branch main already contains is no claim: the issue branch starts from main|stale:topic publish:topic drop-local:topic advance|create topic|0|topic|in-base:origin|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-
a local and origin branch main already contains is no claim: the local branch moves to main|stale:topic publish:topic advance|create topic|0|topic|in-base:both|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-
a branch merged into origin/<default> after the last fetch is no claim: containment is read after the fetch|local:topic publish:topic remote-merge:topic|create topic|0|topic|in-base:both|main=main@end/clean cfg=true trees=topic:reg@topic@other branches=topic dirty=-
--base <default> takes the same rule: an origin branch main already contains is no claim|stale:topic publish:topic drop-local:topic advance|create topic --base main|0|topic|in-base:origin|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-
a contained local branch still yields to origin work main lacks|stale:topic publish:topic advance remote-advance:topic|create topic|75|-|dup:topic:remote|main=main@end/clean cfg=- trees= branches=topic dirty=-
an ancestry that cannot be read keeps a contained branch a claim|stale:topic publish:topic drop-local:topic advance fail-ancestry|create topic|75|-|dup:topic:remote|main=main@end/clean cfg=- trees= branches=- dirty=-
an unreachable secondary remote is skipped with a warning and the claim proceeds|flaky-remote|create topic|0|topic|skipped-remote:flaky+skipped-remote:flaky|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-
a branch on a reachable secondary remote is ownership, naming that remote|flaky-remote second:topic|create topic|75|-|skipped-remote:flaky+dup:topic:second|main=main@end/clean cfg=- trees= branches=- dirty=-
no origin remote at all refuses before any write|no-origin|create topic|1|-|no-origin|main=main@end/clean cfg=- trees= branches=- dirty=-
an unregistered target directory is preserved, not replaced|orphan|create topic|75|-|incomplete|main=main@end/clean cfg=- trees=topic:dir[owner-marker:keep] branches=- dirty=-
--reuse of an unregistered target inside the checkout registers nothing and keeps its bytes|in-repo orphan|create topic --reuse|75|-|incomplete|main=main@end/?? trees/ cfg=- trees=topic:dir[owner-marker:keep] branches=- dirty=-
--from another ref keeps a branch main already contains a claim: that ref can be the branch itself|stale:topic publish:topic drop-local:topic advance|create topic --from topic|75|-|dup:topic:remote|main=main@end/clean cfg=- trees= branches=- dirty=-
BOT_NAME/<id> as a local branch is a candidate|local:robot/topic bot|create topic|75|-|dup:robot/topic:local|main=main@end/clean cfg=- trees= branches=robot/topic dirty=-
BOT_NAME/<id> on the remote is a candidate|remote:robot/topic bot|create topic|75|-|dup:robot/topic:remote|main=main@end/clean cfg=- trees= branches=- dirty=-
a failed PR query is uncertainty: nothing is created|fail-gh|create topic|1|-|gh-fail|main=main@end/clean cfg=- trees= branches=- dirty=-
a Git-only origin can claim a branch without a GitHub response|git-only fail-gh|create topic|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-
a branch on a different forge still owns its work through Git|other-forge fail-gh remote:topic|create topic|75|-|dup:topic:remote|main=main@end/clean cfg=- trees= branches=- dirty=-
a GitLab origin can claim a branch with gh 2.45 installed|other-forge legacy-gh|create topic|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-
a GitLab origin can claim a branch without gh installed|other-forge no-gh|create topic|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-
a foreign repository selected by gh cannot claim a branch on origin|redirect-gh|create topic|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-
a mixed-case GitHub authority retains an open PR claim|provider:mixed-case open-pr|create topic|75|-|dup:topic:pr|main=main@end/clean cfg=- trees= branches=- dirty=-
the public www.github.com alias retains an open PR claim|provider:www legacy-gh open-pr|create topic|75|-|dup:topic:pr|main=main@end/clean cfg=- trees= branches=- dirty=-
a GitHub HTTPS URL with a port retains an open PR claim|provider:https-port open-pr|create topic|75|-|dup:topic:pr|main=main@end/clean cfg=- trees= branches=- dirty=-
a GitHub SSH URL with a port retains an open PR claim|provider:ssh-port open-pr|create topic|75|-|dup:topic:pr|main=main@end/clean cfg=- trees= branches=- dirty=-
the public GitHub SSH endpoint retains an open PR claim|provider:ssh-public open-pr|create topic|75|-|dup:topic:pr|main=main@end/clean cfg=- trees= branches=- dirty=-
the git+ssh transport retains an open PR claim|provider:git-plus-ssh open-pr|create topic|75|-|dup:topic:pr|main=main@end/clean cfg=- trees= branches=- dirty=-
the ssh+git transport retains an open PR claim|provider:ssh-plus-git open-pr|create topic|75|-|dup:topic:pr|main=main@end/clean cfg=- trees= branches=- dirty=-
an SSH alias resolving to GitHub retains an open PR claim|provider:ssh-alias open-pr|create topic|75|-|dup:topic:pr|main=main@end/clean cfg=- trees= branches=- dirty=-
an SSH alias matched by user and port retains an open PR claim|provider:qualified-alias open-pr|create topic|75|-|dup:topic:pr|main=main@end/clean cfg=- trees= branches=- dirty=-
an authenticated Enterprise origin retains an open PR claim without GH_HOST|provider:enterprise open-pr|create topic|75|-|dup:topic:pr|main=main@end/clean cfg=- trees= branches=- dirty=-
an Enterprise host selected by GH_HOST holds creation when PRs are unread|provider:enterprise-selected fail-gh|create topic|1|-|gh-fail|main=main@end/clean cfg=- trees= branches=- dirty=-
an unread provider selection holds branch creation|provider:unread open-pr|create topic|1|-|provider-unread|main=main@end/clean cfg=- trees= branches=- dirty=-
a hint on stderr beside an empty PR query is no open PR: the claim proceeds|gh-hint|create topic|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-
an open PR read beside a hint on stderr still owns the branch|wt push open-pr dropped gh-hint|create topic|75|-|dup:topic:pr|main=main@end/clean cfg=true trees= branches=- dirty=-
--pr reads the PR head beside a hint on stderr|wt push open-pr dropped pr-json gh-hint|create topic --pr 42|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@topic@pre branches=topic dirty=-
a failed PR head read creates nothing|wt push open-pr dropped fail-gh|create topic --pr 42|1|-|pr-missing|main=main@end/clean cfg=true trees= branches=- dirty=-
a failed final fetch stops before any mutation|fail-fetch|create topic|1|-|fetch-fail|main=main@end/clean cfg=- trees= branches=- dirty=-
an unreachable origin stops before the claim lock|bad-origin|create topic|1|-|remote-fail|main=main@end/clean cfg=- trees= branches=- dirty=-
--help prints usage and creates nothing|-|create --help|0|usage|-|main=main@end/clean cfg=- trees= branches=- dirty=-
-h prints usage and creates nothing|-|create -h|0|usage|-|main=main@end/clean cfg=- trees= branches=- dirty=-
an option-looking issue id is refused before it becomes a path|-|create --bogus|1|-|unknown-option|main=main@end/clean cfg=- trees= branches=- dirty=-
an unknown flag after the id creates neither branch nor worktree|-|create topic --bogus|1|-|unknown-option|main=main@end/clean cfg=- trees= branches=- dirty=-
a positional branch name is accepted beside the id|-|create topic custom-branch-name|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@custom-branch-name@end branches=custom-branch-name dirty=-
--base <default> with no prior work checks out a new issue branch on origin/<default>|-|create topic --base main|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-
--base origin/<default> does the same|-|create topic --base origin/main|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-
a positional work branch named as the default branch is refused loudly|-|create topic main|1|-|default-branch|main=main@end/clean cfg=- trees= branches=- dirty=-
--base <default> for an owned issue still refuses, naming the issue worktree (the registered worktree stops it before --base is read; the row guards the composite #1034 regression)|wt|create topic --base main|75|-|implicit:topic:clean,noup|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-
the topic branch checked out in the main checkout blocks the id without offering --reuse|main-checkout|create topic|75|-|main-checkout|main=topic@end/clean cfg=- trees= branches=topic dirty=-
--transfer moves a clean local-only branch out of the main checkout|main-checkout|create topic --transfer topic|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-
--transfer moves staged, unstaged and untracked changes with the local branch|main-checkout main-dirty|create topic --transfer topic|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty= M base.txt,A  staged.txt,?? untracked.txt
--transfer refuses a branch other than the main checkout branch|main-checkout|create topic --transfer other|1|-|transfer-mismatch|main=topic@end/clean cfg=- trees= branches=topic dirty=-
a local branch literally named origin/<default> keeps its ownership checks|local:origin/main|create topic origin/main|75|-|dup:origin/main:local|main=main@end/clean cfg=- trees= branches=origin/main dirty=-
a non-default --base with a live worktree refuses with that worktree|wt push|create other --base topic|75|-|implicit:other:clean,up|main=main@end/clean cfg=true trees=topic:reg@topic@pre branches=topic dirty=-
a non-default --base of an unclaimed remote branch checks that branch out|remote:feature|create other --base feature|0|other|-|main=main@end/clean cfg=true trees=other:reg@feature@other branches=feature dirty=-
a non-default --base fast-forwards a stale local inspection branch with its full source|local:feature publish:feature remote-advance:feature|create topic --base feature|0|topic|-|main=main@end/clean cfg=true trees=topic:reg@feature@other branches=feature dirty=-
'

echo "=== create against active work ==="
n=0
while IFS= read -r row; do
  [[ -n "$row" ]] || continue
  IFS='|' read -r label fixture command rc out err want_state <<<"$row"
  case "$CASE:$fixture" in
    all:*|native-ownership:git-only*|native-ownership:other-forge*|native-ownership:redirect-gh|forge-selection:provider:*) ;;
    *) continue ;;
  esac
  for field in "$label" "$fixture" "$command" "$rc" "$out" "$err" "$want_state"; do
    [[ -n "$field" ]] || { printf 'a row with an empty field asserts nothing: %s\n' "$row" >&2; exit 1; }
  done
  n=$((n + 1))
  # shellcheck disable=SC2086
  build "row-$n" $fixture
  # A rendering aid for writing rows: prints what each row produces instead of
  # asserting it. A run that asserted no row is refused after the loop.
  if [[ "${WORKTREE_TABLE_PROBE:-}" == 1 ]]; then
    printf '%s => %s\n' "$label" "$(run "$command")"
    continue
  fi
  assert_eq "$(run "$command")" "rc=$rc out=$(out_text "$out") err=$(err_text "$err") $want_state" "$label"
done <<<"$ROWS"
[[ "$((PASS + FAIL))" -gt 0 ]] || { echo "no row was asserted (a probe run renders rows instead)" >&2; exit 2; }

if [[ "$CASE" == all || "$CASE" == forge-selection ]]; then
  mkdir -p "$TMP_ROOT/library-missing"
  cp -R "$PACKAGE_DIR" "$TMP_ROOT/library-missing/worktree"
  build missing-provider open-pr
  assert_eq "$(WORKTREE_SCRIPT="$TMP_ROOT/library-missing/worktree/scripts/worktree" run 'create topic')" \
    'rc=1 out= err=worktree-github-selection-unreadable: <main> main=main@end/clean cfg=- trees= branches=- dirty=-' \
    "a GitHub origin holds creation when the required library is missing"
fi
if [[ "$CASE" != all ]]; then
  [[ "$FAIL" -eq 0 ]]
  exit $?
fi

# --- a failed gh read's diagnostic -----------------------------------------------
# The err column above pins the keyed record alone; gh's stderr is the
# explanation under it, so these rows pin the lines after the record.
echo "=== a failed gh read's diagnostic carries gh's stderr ==="
while IFS='|' read -r label fixture command; do
  [[ -n "$label" ]] || continue
  n=$((n + 1))
  # shellcheck disable=SC2086
  build "row-$n" $fixture
  run "$command" >/dev/null
  assert_eq "$(grep -cx '  simulated gh failure' "$ROOT/err" || true)" 1 "$label"
done <<'DIAG_ROWS'
the open-PR query|fail-gh|create topic
the PR head read|wt push open-pr dropped fail-gh|create topic --pr 42
DIAG_ROWS

# --- the surviving-branch advice ------------------------------------------------
# The err column above pins the keyed record alone; the advice under it is
# plain text, so these rows pin that tail, the script path aliased. `base` is
# the one line --base works for; the `routes` tails name the routes for a
# branch not on origin and carry no `pass --base` line, that row's control.
advice_tail() {
  sed -n '/^Inspect or monitor the existing work/,$p' "$ROOT/err" | sed -e '1d' -e "s|$WORKTREE_SCRIPT|<worktree>|g" | paste -s -d ';' -
}

advice_text() {
  case "$1" in
    base) printf 'To check out that branch intentionally, pass --base topic.' ;;
    routes) printf "Branch 'topic' is not on origin, so --base cannot check it out. Either:;  push it first:            git push -u origin topic; then <worktree> create topic --base topic;  from the main checkout:   git switch topic; then <worktree> create topic --transfer topic" ;;
    remote-routes) printf "Branch 'topic' is not on origin, so --base cannot check it out. Either:;  fetch it first:           git fetch second topic:topic;  push it first:            git push -u origin topic; then <worktree> create topic --base topic;  from the main checkout:   git switch topic; then <worktree> create topic --transfer topic" ;;
    *) printf 'UNKNOWN-ADVICE-SPEC:%s' "$1" ;;
  esac
}

# label|fixture|rc|advice
ADVICE_ROWS='
a local branch not on origin gets the push and transfer routes|local:topic|75|routes
a local branch that is also on origin gets --base|local:topic publish:topic|75|base
a branch only on origin gets --base|remote:topic|75|base
a branch only on a reachable secondary remote gets the not-on-origin routes|flaky-remote second:topic|75|remote-routes
'

echo "=== the surviving-branch advice ==="
while IFS= read -r row; do
  [[ -n "$row" ]] || continue
  IFS='|' read -r label fixture rc advice <<<"$row"
  n=$((n + 1))
  # shellcheck disable=SC2086
  build "row-$n" $fixture
  assert_eq "$(run "create topic" | sed 's/ out=.*//') $(advice_tail)" "rc=$rc $(advice_text "$advice")" "$label"
done <<<"$ADVICE_ROWS"

# Each not-on-origin route the advice names, followed: fetch and push from
# the secondary remote to --base, and the main checkout to --transfer.
build follow-push second:topic
git -C "$MAIN" fetch -q second topic:topic
git -C "$MAIN" push -q -u origin topic
assert_eq "$(run "create topic --base topic")" "rc=0 out=<topic> err= main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-" \
  "the push route from the not-on-origin advice ends in a worktree on the branch"
build follow-transfer local:topic
git -C "$MAIN" switch -q topic
assert_eq "$(run "create topic --transfer topic")" "rc=0 out=<topic> err= main=main@end/clean cfg=true trees=topic:reg@topic@other branches=topic dirty=-" \
  "the main-checkout route from the not-on-origin advice ends in a worktree on the branch"

# The help delivers copyable commands for a verified squash merge whose
# worktree and remote branch are gone but whose local branch is still a claim.
echo "=== follow-up after a squash merge ==="
for verb in create remove; do
  help_output="$("$WORKTREE_SCRIPT" "$verb" --help)"
  assert_eq "$(sed -n '/^    git branch /p; /^    worktree create /p' <<<"$help_output")" \
    $'    git branch -m topic topic-archive\n    worktree create topic' "$verb help gives the squash follow-up commands"
done

build squash-follow-up wt push
remote_clone main
git -C "$ROOT/remote-work" merge --squash origin/topic >/dev/null
git -C "$ROOT/remote-work" commit -qm 'squash topic'
squash_tip="$(git -C "$ROOT/remote-work" rev-parse HEAD)"
squash_ancestry_rc=0
git -C "$ROOT/remote-work" merge-base --is-ancestor "$PRE" "$squash_tip" || squash_ancestry_rc=$?
[[ "$squash_ancestry_rc" == 1 ]] || { echo 'FIXTURE: expected a squash commit with no ancestry to topic' >&2; exit 2; }
git -C "$ROOT/remote-work" push -q origin main :topic
git -C "$MAIN" worktree remove "$WT"
assert_eq "$(run 'remove topic' | sed 's/ out=.*//') $(git -C "$MAIN" rev-parse refs/heads/topic)" \
  "rc=0 $PRE" 'remove leaves the local tip when the worktree is already gone'
assert_eq "$(run 'create topic')" "rc=75 out= err=$(err_text dup:topic:local) main=main@end/clean cfg=true trees= branches=topic dirty=-" \
  'the squash-merged local branch still claims the issue before the rename'
git -C "$MAIN" branch -m topic topic-archive
assert_eq "$(run 'create topic')" 'rc=0 out=<topic> err= main=main@end/clean cfg=true trees=topic:reg@topic@other branches=topic,topic-archive dirty=-' \
  'the help route creates a fresh worktree for the same issue'
assert_eq "$(git -C "$WT" rev-parse HEAD) $(git -C "$MAIN" rev-parse refs/heads/topic-archive)" \
  "$squash_tip $PRE" 'the fresh worktree starts at the remote squash commit and the archive retains the old tip'

# A checkout-free create is a new tree, not a destructive conversion of
# existing work. The cloud launcher produces this option on a fresh claim.
echo "=== checkout-free create ==="
for row in \
  'claim|-|create topic --no-checkout|topic' \
  'from|-|create topic --from main --no-checkout|topic'; do
  IFS='|' read -r name fixture command branch <<<"$row"
  # shellcheck disable=SC2086
  build "checkout-$name" $fixture
  run "$command" > "$ROOT/result"
  assert_eq "$(sed 's/ out=.*//' "$ROOT/result") branch=$(git -C "$WT" symbolic-ref --short HEAD) source=$([[ -e "$WT/base.txt" ]] && echo yes || echo no) claim=$(cat "$(git -C "$WT" rev-parse --absolute-git-dir)/kendex-issue")" \
    "rc=0 branch=$branch source=no claim=topic" "a $name create omits the source checkout and keeps its issue record"
done

for row in \
  'reuse|wt|--reuse' \
  'restack|wt|--restack' \
  'transfer|main-checkout|--transfer topic' \
  'base|local:feature publish:feature remote-advance:feature|--base feature' \
  'pr|wt push dropped pr-json|--pr 42'; do
  IFS='|' read -r name fixture options <<<"$row"
  # shellcheck disable=SC2086
  build "checkout-invalid-$name" $fixture
  before="$(state)"
  assert_eq "$(run "create topic --no-checkout $options")" \
    "rc=1 out= err=worktree-checkout-mode-invalid: --no-checkout $before" \
    "a checkout-free create refuses $name without changing existing work"
done

mkdir -p "$TMP_ROOT/checkout-mutant"
cp -R "$PACKAGE_DIR" "$TMP_ROOT/checkout-mutant/worktree"
cp -R "$PACKAGE_DIR/../github" "$TMP_ROOT/checkout-mutant/github"
# The existing-work guard is one rule shared by the incompatible modes.
python3 - "$TMP_ROOT/checkout-mutant/worktree/scripts/worktree" <<'PY'
from pathlib import Path
import sys
path = Path(sys.argv[1])
old = 'if [[ "$CHECKOUT" == false && ( "$REUSE" == true || "$RESTACK" == true || -n "$TRANSFER" || -n "$BASE" || -n "$PR" ) ]]; then'
text = path.read_text()
assert text.count(old) == 1
path.write_text(text.replace(old, 'if false; then'))
PY
build checkout-mode-control wt
WORKTREE_ORIGINAL="$WORKTREE_SCRIPT"
WORKTREE_SCRIPT="$TMP_ROOT/checkout-mutant/worktree/scripts/worktree"
assert_eq "$(run 'create topic --no-checkout --reuse' | sed 's/ out=.*//')" "rc=0" \
  "control: without the existing-work guard a checkout-free create accepts reuse"
WORKTREE_SCRIPT="$WORKTREE_ORIGINAL"

echo "=== a remote-work claim becomes a local checkout ==="
claim_landing_row() { # NAME OPTIONS WORK
  local name="$1" options="$2" work="$3" local_head="" cloud_head="" result
  build "landing-$name"
  printf 'WORKTREE_SYMLINKS=".env.local"\n' >> "$MAIN/.env.local"
  fixture_create topic --no-checkout
  git -C "$WT" push -qu origin topic
  case "$work" in
    cloud)
      git clone -q -b topic "$ROOT/origin.git" "$ROOT/cloud"
      git -C "$ROOT/cloud" config user.name Test
      git -C "$ROOT/cloud" config user.email test@example.com
      git -C "$ROOT/cloud" config commit.gpgsign false
      git -C "$ROOT/cloud" config gc.auto 0
      git -C "$ROOT/cloud" config maintenance.auto false
      printf 'cloud work\n' > "$ROOT/cloud/cloud.txt"
      git -C "$ROOT/cloud" add cloud.txt
      git -C "$ROOT/cloud" commit -qm cloud
      git -C "$ROOT/cloud" push -q origin topic
      cloud_head="$(git -C "$ROOT/cloud" rev-parse HEAD)"
      ;;
    local | restack)
      printf 'local commit\n' > "$WT/local.txt"
      git -C "$WT" add local.txt
      git -C "$WT" commit -qm local
      local_head="$(git -C "$WT" rev-parse HEAD)"
      if [[ "$work" == restack ]]; then step advance; fi
      ;;
    dirty | dirty-advance)
      printf 'user base\n' > "$WT/base.txt"
      printf 'staged\n' > "$WT/staged.txt"
      git -C "$WT" add staged.txt
      printf 'unstaged\n' >> "$WT/staged.txt"
      printf 'untracked\n' > "$WT/untracked.txt"
      local_head="$(git -C "$WT" rev-parse HEAD)"
      if [[ "$work" == dirty-advance ]]; then step advance; fi
      ;;
    staged-delete) git -C "$WT" rm -q --cached base.txt ;;
    checkout-delete)
      run 'create topic --reuse' > "$ROOT/first"
      rm "$WT/base.txt"
      ;;
  esac
  result="$(run "create topic $options")"
  LANDING_RESULT="$(sed 's/ out=.*//' <<<"$result") mode=$(git -C "$WT" config --worktree --get kendex-worktree.checkoutMode) setup=$([[ -L "$WT/.env.local" ]] && echo yes || echo no)"
  case "$work" in
    cloud) LANDING_RESULT+=" head=$([[ "$(git -C "$WT" rev-parse HEAD)" == "$cloud_head" ]] && echo cloud || echo stale) source=$(cat "$WT/base.txt" 2>/dev/null || true) cloud=$(cat "$WT/cloud.txt" 2>/dev/null || true)" ;;
    local) LANDING_RESULT+=" head=$([[ "$(git -C "$WT" rev-parse HEAD)" == "$local_head" ]] && echo local || echo changed) source=$(cat "$WT/base.txt" 2>/dev/null || true) local=$(cat "$WT/local.txt")" ;;
    restack) LANDING_RESULT+=" base=$(git -C "$WT" merge-base --is-ancestor origin/main HEAD && echo contained || echo stale) source=$(cat "$WT/base.txt" 2>/dev/null || true) local=$(cat "$WT/local.txt") advanced=$(cat "$WT/main-advance.txt" 2>/dev/null || true)" ;;
    dirty) LANDING_RESULT+=" base=$(cat "$WT/base.txt") staged=$(git -C "$WT" show :staged.txt) working=$(paste -sd, "$WT/staged.txt") untracked=$(cat "$WT/untracked.txt")" ;;
    dirty-advance) LANDING_RESULT+=" err=$(alias_text <"$ROOT/err") head=$([[ "$(git -C "$WT" rev-parse HEAD)" == "$local_head" ]] && echo kept || echo changed) base=$(cat "$WT/base.txt") staged=$(git -C "$WT" show :staged.txt) working=$(paste -sd, "$WT/staged.txt") untracked=$(cat "$WT/untracked.txt")" ;;
    staged-delete) LANDING_RESULT+=" source=$([[ -e "$WT/base.txt" ]] && echo yes || echo no) deletion=$(git -C "$WT" diff --cached --name-status)" ;;
    checkout-delete) LANDING_RESULT+=" source=$([[ -e "$WT/base.txt" ]] && echo yes || echo no) deletion=$(git -C "$WT" diff --name-status)" ;;
  esac
}

for row in \
  'cloud|--reuse|cloud|head=cloud source=base cloud=cloud work' \
  'local|--reuse|local|head=local source=base local=local commit' \
  'dirty|--reuse|dirty|base=user base staged=staged working=staged,unstaged untracked=untracked' \
  'staged-delete|--reuse|staged-delete|source=no deletion=D\tbase.txt' \
  'checkout-delete|--reuse|checkout-delete|source=no deletion=D\tbase.txt' \
  'restack|--restack|restack|base=contained source=base local=local commit advanced=main advance' \
  'replay|--restack --replay|restack|base=contained source=base local=local commit advanced=main advance'; do
  IFS='|' read -r name options work expected <<< "$row"
  claim_landing_row "$name" "$options" "$work"
  assert_eq "$LANDING_RESULT" "rc=0 mode=checkout setup=yes $(printf '%b' "$expected")" \
    "$name materializes and provisions the claim while preserving user work"
done

# The admission after materialization is a claim's only dirty-tree refusal
# before a restack or replay rewrites the branch.
for row in \
  'dirty-restack|--restack|worktree-restack-dirty' \
  'dirty-replay|--restack --replay|worktree-replay-dirty'; do
  IFS='|' read -r name options refusal <<< "$row"
  claim_landing_row "$name" "$options" dirty-advance
  assert_eq "$LANDING_RESULT" "rc=1 mode=checkout setup=no err=$refusal: <topic> head=kept base=user base staged=staged working=staged,unstaged untracked=untracked" \
    "$name refuses a dirty materialized claim and keeps its head and user work"
done

mkdir -p "$TMP_ROOT/claim-admission-mutant"
cp -R "$PACKAGE_DIR" "$TMP_ROOT/claim-admission-mutant/worktree"
cp -R "$PACKAGE_DIR/../github" "$TMP_ROOT/claim-admission-mutant/github"
python3 - "$TMP_ROOT/claim-admission-mutant/worktree/scripts/worktree" <<'PY'
from pathlib import Path
import sys
path = Path(sys.argv[1])
old = '\n          require_clean_restack "$WT_PATH" || exit 1\n'
text = path.read_text()
assert text.count(old) == 1
path.write_text(text.replace(old, '\n          : # claim admission disabled\n'))
PY
WORKTREE_SCRIPT="$TMP_ROOT/claim-admission-mutant/worktree/scripts/worktree"
claim_landing_row admission-control '--restack --replay' dirty-advance
assert_eq "${LANDING_RESULT%% *} ${LANDING_RESULT#* err=* head=}" "rc=0 changed base=user base staged=staged working=staged,unstaged untracked=untracked" \
  "control: without the claim admission a dirty replay rewrites the branch"
WORKTREE_SCRIPT="$WORKTREE_ORIGINAL"

python3 - "$TMP_ROOT/checkout-mutant/worktree/scripts/worktree" <<'PY'
from pathlib import Path
import sys
path = Path(sys.argv[1])
old = 'materialize_worktree_claim "$WT_PATH" || exit 1'
text = path.read_text()
assert text.count(old) == 1
path.write_text(text.replace(old, ': # materialization disabled'))
PY
WORKTREE_SCRIPT="$TMP_ROOT/checkout-mutant/worktree/scripts/worktree"
claim_landing_row control --reuse cloud
assert_eq "$LANDING_RESULT" "rc=0 mode=checkout setup=yes head=stale source=base cloud=" \
  "control: skipping claim materialization misses the remote cloud commit"
WORKTREE_SCRIPT="$WORKTREE_ORIGINAL"

# --- the concurrent claim -------------------------------------------------------
# Two claimers both pass their read-only preliminary discovery (the gh stub
# pauses so they overlap). The repository-local issue lock makes exactly one
# add; the waiter reruns the final checks and exits 75 without a duplicate
# mutation. Which one wins is not deterministic, so this stays beside the table.
build concurrent
touch "$ROOT/gh-state/slow-gh"
set +e
(cd "$MAIN" && env PATH="$ROOT/bin:$PATH" GH_STATE="$ROOT/gh-state" "$WORKTREE_SCRIPT" create topic >"$ROOT/a.out" 2>"$ROOT/a.err") &
race_pid_a=$!
(cd "$MAIN" && env PATH="$ROOT/bin:$PATH" GH_STATE="$ROOT/gh-state" "$WORKTREE_SCRIPT" create TOPIC >"$ROOT/b.out" 2>"$ROOT/b.err") &
race_pid_b=$!
wait "$race_pid_a"
race_code_a=$?
wait "$race_pid_b"
race_code_b=$?
set -e
race_codes="$race_code_a:$race_code_b"
[[ "$race_codes" == "75:0" ]] && race_codes="0:75"
assert_eq "$race_codes $(state)" "0:75 main=main@end/clean cfg=true trees=topic:reg@topic@end branches=topic dirty=-" \
  "a concurrent claim makes one registered worktree and one active-work exit"

echo
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
