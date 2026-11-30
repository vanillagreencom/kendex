#!/usr/bin/env bash
# The default branch the worktree commands read: WORKTREE_DEFAULT_BRANCH when
# set, else the repository's default branch on GitHub, read through the github
# skill beside this package. A checkout with no GitHub repository, and a
# failed GitHub read with a warning, take git's record of origin's HEAD and
# refuse where git holds none. The first table runs `merged`, whose forge
# query carries the default branch as its --base; one `create` then starts a
# tree from GitHub's default branch; a table with no default branch known
# runs the create modes, the reuse and the removal that need none beside
# those that refuse; the last table runs `check`, which reports the default branch's
# unpushed commits, none where only origin holds the branch, and refuses
# where git cannot list them.
set -euo pipefail
# A pre-commit hook exports GIT_DIR and GIT_INDEX_FILE, which point every git
# call below at the real repository; -C overrides neither.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=../../github/tests/lib/gh-stub.sh
source "$TEST_DIR/../../github/tests/lib/gh-stub.sh"
gh_stub_isolate_auth
# shellcheck source=lib/messages.sh
source "$TEST_DIR/lib/messages.sh"
# shellcheck source=lib/github-origin.sh
source "$TEST_DIR/lib/github-origin.sh"
PACKAGE_DIR="$(cd "$TEST_DIR/.." && pwd)"
SKILLS_DIR="$(cd "$PACKAGE_DIR/.." && pwd)"
WORKTREE_SCRIPT="$PACKAGE_DIR/scripts/worktree"
TMP_ROOT="$(mktemp -d)" || { echo "worktree_default_branch: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "worktree_default_branch: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "worktree_default_branch: scratch=resolve-failed" >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT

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

# --- the forge ----------------------------------------------------------------
# GH_SLUG names the repository this stub serves. GH_DEFAULT is its
# default_branch, or FAIL for a read GitHub refuses. Other repos answer
# with the branch named foreign.
# GH_HINT set writes gh 2.105.0's success hint to stderr beside an answer. No
# merged pull request carries any branch.
mkdir -p "$TMP_ROOT/bin"
cat >"$TMP_ROOT/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >>"$GH_LOG"
case "${1:-}:${2:-}" in
  api:installation/repositories|api:'repos/{owner}/{repo}') echo 1 ;;
  pr:list)
    [[ -z "${GH_REPO_LOG:-}" ]] || printf '%s|%s\n' "${GH_HOST:-}" "${GH_REPO:-}" >>"$GH_REPO_LOG" ;;
  api:repos/*)
    if [[ "${GH_HOST:-}" != github.com || "$2" != "repos/$GH_SLUG" ]]; then
      printf 'foreign\n'
    elif [[ "$GH_DEFAULT" == FAIL ]]; then
      echo "gh: Not Found (HTTP 404)" >&2
      exit 1
    else
      [[ -z "${GH_HINT:-}" ]] || echo "hint: if you need to wait for this pull request to be reviewed, merged, or closed" >&2
      printf '%s\n' "$GH_DEFAULT"
    fi
    ;;
esac
exit 0
STUB
chmod +x "$TMP_ROOT/bin/gh"
GH_LOG="$TMP_ROOT/gh.log"

# --- the world ----------------------------------------------------------------
# main and develop on a bare origin, develop one commit past main, and git's
# record of origin's HEAD naming main. `lonely` is the branch `merged` asks
# about.
MAIN="$TMP_ROOT/main"
mkdir -p "$MAIN"
git -C "$MAIN" init -q -b main
git -C "$MAIN" config gc.auto 0
git -C "$MAIN" config maintenance.auto false
git -C "$MAIN" config user.email test@example.com
git -C "$MAIN" config user.name Test
git -C "$MAIN" config commit.gpgsign false
printf 'orig\n' >"$MAIN/file.txt"
git -C "$MAIN" add file.txt
git -C "$MAIN" commit -q -m base
printf 'WORKTREE_BASE_DIR="../trees"\n' >"$MAIN/.env.local"
git init -q --bare "$TMP_ROOT/origin.git"
git -C "$TMP_ROOT/origin.git" config gc.auto 0
git -C "$TMP_ROOT/origin.git" config maintenance.auto false
fixture_github_origin "$MAIN" "$TMP_ROOT/origin.git"
git -C "$MAIN" push -q -u origin main
git -C "$MAIN" checkout -q -b develop
printf 'develop\n' >"$MAIN/file.txt"
git -C "$MAIN" commit -q -am develop
git -C "$MAIN" push -q -u origin develop
DEVELOP="$(git -C "$MAIN" rev-parse develop)"
git -C "$MAIN" checkout -q main
git -C "$MAIN" remote set-head origin main
git -C "$MAIN" branch lonely

# The must-fail controls, one per table: copies of the two packages whose
# worktree script has one whole line replaced, and, where NEXT is given, only
# the copy of that line the line NEXT follows. `read` takes main in place of
# the github skill's answer; `uncalled` cuts check's resolve call;
# `eager-create` resolves whatever create was asked for; `authed` selects the
# GitHub read credential before the override answers.
mutant() { # NAME FROM TO [NEXT]
  local script="$TMP_ROOT/$1/worktree/scripts/worktree" rc=0
  mkdir -p "$TMP_ROOT/$1"
  cp -R "$PACKAGE_DIR" "$TMP_ROOT/$1/worktree"
  cp -R "$SKILLS_DIR/github" "$TMP_ROOT/$1/github"
  F="$2" T="$3" N="${4:-}" awk '
    BEGIN { f = ENVIRON["F"]; t = ENVIRON["T"]; n = ENVIRON["N"] }
    { line[NR] = $0 }
    END {
      for (i = 1; i <= NR; i++) {
        if (line[i] == f && (n == "" || line[i + 1] == n)) { line[i] = t; hits++ }
        print line[i]
      }
      exit hits == 1 ? 0 : 3
    }' "$WORKTREE_SCRIPT" >"$TMP_ROOT/$1.edit" || rc=$?
  assert_eq "$rc" 0 "control: the $1 edit replaced exactly one line"
  cat -- "$TMP_ROOT/$1.edit" >"$script"
}
# shellcheck disable=SC2016 # each line is the script's own text, not expanded
mutant read '        answer="$(github_read worktree_github_default_branch 2>&1)" || rc=$?' '        answer=main'
# shellcheck disable=SC2016 # each line is the script's own text, not expanded
mutant uncalled '    resolve_default_branch || exit 1' '    :' \
  '    # A default branch GitHub names can exist only as origin/NAME, after the'
# shellcheck disable=SC2016 # each line is the script's own text, not expanded
mutant eager-create '    [[ -z "$BRANCH" ]] || resolve_default_branch || exit 1' '    resolve_default_branch || exit 1' \
  '    if [[ -n "$BRANCH" && "$BRANCH" == "$DEFAULT_BRANCH" ]]; then'
# shellcheck disable=SC2016 # each line is the script's own text, not expanded
mutant authed '  if [[ -n "${WORKTREE_DEFAULT_BRANCH:-}" ]]; then' \
  '  github_ownership_repo && github_read_auth; if [[ -n "${WORKTREE_DEFAULT_BRANCH:-}" ]]; then' \
  '    DEFAULT_BRANCH="$WORKTREE_DEFAULT_BRANCH"'

echo "=== confined default branch refusal ==="
git -C "$MAIN" config --unset-all "url.$TMP_ROOT/origin.git.insteadOf"
printf 'ghs_synthetic-default-branch\n' >"$TMP_ROOT/projected"
: >"$GH_LOG"
refusal_rc=0
(
  cd "$MAIN"
  unset WORKTREE_DEFAULT_BRANCH GH_REPO
  gh_stub_lane_bind "$TMP_ROOT/kendex-lane-github" "$(command -v git)" "$TMP_ROOT/bin/gh" "$TMP_ROOT/projected" github.com/acme/widgets || exit 1
  GH_LOG="$GH_LOG" GH_SLUG=acme/widgets GH_DEFAULT=FAIL "$WORKTREE_SCRIPT" merged lonely
) >"$TMP_ROOT/out" 2>"$TMP_ROOT/err" || refusal_rc=$?
assert_eq "$refusal_rc|$(cat "$TMP_ROOT/out")" "2|" "confined default branch refuses instead of using origin/HEAD"
assert_eq "$(grep -cF 'Not Found (HTTP 404)' "$TMP_ROOT/err")" 1 "default branch retains the native App API refusal"
assert_eq "$(grep -c '^pr list ' "$GH_LOG" || true)" 0 "a refused default branch performs no merge lookup"

echo "=== confined default and merge reads share the resolved repository ==="
git -C "$MAIN" config url.https://github.com/.insteadOf lane-https:
while IFS='|' read -r origin_case remote extra push rc_want repo error; do
  git -C "$MAIN" config --replace-all remote.origin.url "${remote//NATIVE/$TMP_ROOT/origin.git}"
  [[ "$extra" == - ]] || git -C "$MAIN" config --add remote.origin.url "$extra"
  git -C "$MAIN" config --unset-all remote.origin.pushurl || true
  [[ "$push" == - ]] || git -C "$MAIN" config remote.origin.pushurl "$push"
  : >"$GH_LOG"
  : >"$TMP_ROOT/repo-log"
  rc=0
  (
    cd "$MAIN"
    unset WORKTREE_DEFAULT_BRANCH
    repo_binding=github.com/acme/widgets
    [[ "$origin_case" != native ]] || repo_binding=native
    gh_stub_lane_bind "$TMP_ROOT/kendex-lane-github-$origin_case" "$(command -v git)" "$TMP_ROOT/bin/gh" "$TMP_ROOT/projected" "$repo_binding" || exit 1
    GIT_ALLOW_PROTOCOL=file GH_HOST=foreign.example GH_REPO=other/place GITHUB_REPOSITORY=other/place \
      GH_LOG="$GH_LOG" GH_REPO_LOG="$TMP_ROOT/repo-log" GH_SLUG=acme/widgets GH_DEFAULT=develop \
      "$WORKTREE_SCRIPT" merged lonely
  ) >"$TMP_ROOT/out" 2>"$TMP_ROOT/err" || rc=$?
  assert_eq "$rc" "$rc_want" "$origin_case: merged result"
  if [[ "$repo" == yes ]]; then
    assert_eq "$(grep -c '^api repos/acme/widgets ' "$GH_LOG" || true)" 1 "$origin_case: explicit repository default branch"
    assert_eq "$(cat "$TMP_ROOT/repo-log")" 'github.com|acme/widgets' "$origin_case: merge lookup is scoped to the same repository"
    assert_eq "$(grep -c '^pr list .*--base develop ' "$GH_LOG" || true)" 1 "$origin_case: merge lookup uses the resolved default branch"
  else
    assert_eq "$(cat "$GH_LOG")" "" "$origin_case: no App or GitHub repository call"
  fi
  if [[ "$error" != - ]]; then
    assert_eq "$(grep -cF "$error" "$TMP_ROOT/err" || true)" 1 "$origin_case: origin refusal survives the reader"
  fi
done <<'ROWS'
https|https://github.com/acme/widgets.git|-|-|1|yes|-
ssh|git@github.com:acme/widgets.git|-|-|1|yes|-
fetch-alias|lane-https:acme/widgets.git|-|-|2|no|refused=origin-not-plain cause=rewritten
push-alias|NATIVE|-|lane-https:acme/widgets.git|2|no|refused=origin-not-plain cause=pushurl
extra-configured|NATIVE|https://github.com/acme/widgets.git|-|2|no|refused=origin-not-plain cause=url-list
native|NATIVE|-|-|1|no|-
ROWS
git -C "$MAIN" config "url.$TMP_ROOT/origin.git.insteadOf" https://github.com/acme/widgets.git

# --- the rows -------------------------------------------------------------------
# Every row runs one verb in the main checkout with the row's environment and
# reports its exit, its stderr records, and how many times GitHub was asked
# for the repository. `-` is an empty field.

records() {
  local text
  text="$(message_records <"$1" | sed "s|$MAIN|<root>|g" | paste -s -d ';' -)" || return 1
  printf '%s' "${text:--}"
}

run_verb() { # SCRIPT ENV_WORDS VERB [ARG...]
  local script="$1" env_words="$2" rc=0
  shift 2
  : >"$GH_LOG"
  case "$env_words" in
    *GH_SLUG=-*) git -C "$MAIN" remote set-url origin "$TMP_ROOT/origin.git" ;;
    *) git -C "$MAIN" remote set-url origin https://github.com/acme/widgets.git ;;
  esac
  [[ "$script" == real ]] && script="$WORKTREE_SCRIPT" || script="$TMP_ROOT/$script/worktree/scripts/worktree"
  # shellcheck disable=SC2086 # the row's environment is words
  (cd "$MAIN" && env -u WORKTREE_DEFAULT_BRANCH -u GH_REPO PATH="$TMP_ROOT/bin:$PATH" GH_LOG="$GH_LOG" $env_words \
    "$script" "$@" >"$TMP_ROOT/out" 2>"$TMP_ROOT/err") || rc=$?
  printf 'rc=%s err=%s reads=%s' "$rc" "$(records "$TMP_ROOT/err")" "$(grep -c '^api repos/' "$GH_LOG" || true)"
}

# label|script|environment|exit|stderr records|GitHub repository reads|the
# --base merged asked the forge about. From the first `no record` row on,
# git holds no record of origin's HEAD.
echo "=== the default branch merged asks the forge about ==="
while IFS='|' read -r label script env_words rc err reads base; do
  [[ -z "$label" ]] && continue
  if [[ "$label" == *"no record"* ]]; then git -C "$MAIN" remote set-head origin -d; fi
  got="$(run_verb "$script" "$env_words" merged lonely)"
  asked="$(sed -n 's/^pr list .*--base \([^ ]*\) .*/\1/p' "$GH_LOG" | paste -s -d , -)"
  assert_eq "$got base=${asked:--}" "rc=$rc err=$err reads=$reads base=$base" "$label"
done <<'ROWS'
GitHub's default branch is the one the forge is asked about|real|GH_SLUG=acme/widgets GH_DEFAULT=develop|1|worktree-unmerged: lonely|1|develop
a hint gh writes to stderr beside the answer leaves GitHub's default branch the answer|real|GH_SLUG=acme/widgets GH_DEFAULT=develop GH_HINT=1|1|worktree-unmerged: lonely|1|develop
must-fail: with the read replaced by main, develop's repository is asked about main|read|GH_SLUG=acme/widgets GH_DEFAULT=develop|1|worktree-unmerged: lonely|0|main
a GH_HOST and GH_REPO naming another server and repository still read this checkout's default branch|real|GH_SLUG=acme/widgets GH_DEFAULT=develop GH_HOST=other.example GH_REPO=other/elsewhere|1|worktree-unmerged: lonely|1|develop
WORKTREE_DEFAULT_BRANCH overrides, and GitHub is not asked|real|GH_SLUG=acme/widgets GH_DEFAULT=develop WORKTREE_DEFAULT_BRANCH=trunk|1|worktree-unmerged: lonely|0|trunk
a default branch GitHub cannot name warns and takes git's record of origin's HEAD|real|GH_SLUG=acme/widgets GH_DEFAULT=FAIL|1|worktree-default-branch-unreadable: <root>;worktree-unmerged: lonely|1|main
a checkout with no GitHub repository takes git's record of origin's HEAD|real|GH_SLUG=- GH_DEFAULT=develop|1|worktree-unmerged: lonely|0|-
a failed GitHub read with no record refuses|real|GH_SLUG=acme/widgets GH_DEFAULT=FAIL|2|worktree-default-branch-unreadable: <root>;worktree-default-branch-unknown: <root>|1|-
a checkout with no GitHub repository and no record refuses|real|GH_SLUG=- GH_DEFAULT=develop|2|worktree-default-branch-unknown: <root>|0|-
ROWS
git -C "$MAIN" remote set-head origin main
git -C "$MAIN" remote set-url origin https://github.com/acme/widgets.git

echo "=== a failed default-branch read names gh's words ==="
got="$(run_verb real "GH_SLUG=acme/widgets GH_DEFAULT=FAIL" merged lonely)"
assert_eq "${got%% *} $(grep -c 'gh: Not Found (HTTP 404)$' "$TMP_ROOT/err" || true)" "rc=1 1" \
  "the unreadable warning carries gh's stderr"

echo "=== create starts from GitHub's default branch ==="
rc=0
(cd "$MAIN" && env -u WORKTREE_DEFAULT_BRANCH -u GH_REPO PATH="$TMP_ROOT/bin:$PATH" GH_LOG="$GH_LOG" \
  GH_SLUG=acme/widgets GH_DEFAULT=develop "$WORKTREE_SCRIPT" create dev1 >"$TMP_ROOT/out" 2>"$TMP_ROOT/err") || rc=$?
assert_eq "$rc" 0 "create exits 0"
assert_eq "$(git -C "$(cat "$TMP_ROOT/out")" rev-parse HEAD 2>/dev/null || true)" "$DEVELOP" \
  "the new tree starts at origin/develop"

# The default-branch read selects its credential first; the setup command
# create runs after it still holds the caller's own GH_TOKEN and GITHUB_TOKEN.
rc=0
: >"$GH_LOG"
# shellcheck disable=SC2016 # the setup command's own shell expands it
(cd "$MAIN" && env -u WORKTREE_DEFAULT_BRANCH -u GH_REPO -u GH_TOKEN -u GH_BOT_TOKEN -u KENDEX_GITHUB_VALIDATED_TOKEN \
  PATH="$TMP_ROOT/bin:$PATH" GH_LOG="$GH_LOG" GH_SLUG=acme/widgets GH_DEFAULT=develop GITHUB_TOKEN=ghp_caller \
  WORKTREE_SETUP_CMD='printf "GH_TOKEN=%s GITHUB_TOKEN=%s" "${GH_TOKEN-<unset>}" "${GITHUB_TOKEN-<unset>}" >"$SETUP_ENV"' \
  SETUP_ENV="$TMP_ROOT/setup-env" "$WORKTREE_SCRIPT" create dev8 >"$TMP_ROOT/out" 2>"$TMP_ROOT/err") || rc=$?
assert_eq "rc=$rc reads=$(grep -c '^api repos/' "$GH_LOG" || true) env=$(cat -- "$TMP_ROOT/setup-env" 2>/dev/null || true)" \
  "rc=0 reads=1 env=GH_TOKEN=<unset> GITHUB_TOKEN=ghp_caller" \
  "the setup command after the default-branch read keeps the caller's tokens"

# label|script|exit|stderr records|verb and arguments, {detached} the path
# of a detached worktree; origin's inspect-a and inspect-b are branches
# --base can inspect; dev7's tree is detached and registered for its issue.
# gh names no GitHub repository and git holds no record of origin's HEAD, so
# no default branch resolves, and only the create modes and the removals that
# read one refuse.
echo "=== with no default branch, only what reads it refuses ==="
git -C "$MAIN" remote set-head origin -d
DETACHED="$TMP_ROOT/trees/detached"
git -C "$MAIN" worktree add -q --detach "$DETACHED" main
REUSED="$TMP_ROOT/trees/dev7"
git -C "$MAIN" worktree add -q --detach "$REUSED" main
printf 'dev7\n' >"$(git -C "$REUSED" rev-parse --absolute-git-dir)/kendex-issue"
git -C "$MAIN" push -q origin main:refs/heads/inspect-a main:refs/heads/inspect-b
while IFS='|' read -r label script rc err args; do
  [[ -z "$label" ]] && continue
  # shellcheck disable=SC2086 # the row's arguments are words
  got="$(run_verb "$script" "GH_SLUG=- GH_DEFAULT=develop" ${args//\{detached\}/$DETACHED})"
  assert_eq "$got" "rc=$rc err=$err reads=0" "$label"
done <<'ROWS'
create --from starts from its own ref|real|0|-|create dev2 --from develop
must-fail: with create resolving eagerly, create --from refuses|eager-create|1|worktree-default-branch-unknown: <root>|create dev3 --from develop
plain create starts from the default branch, so it refuses|real|1|worktree-default-branch-unknown: <root>|create dev4
create --base inspects the named branch without a refusal|real|0|-|create dev5 --base inspect-a
remove of a detached worktree removes it|real|0|-|remove {detached}
remove of a worktree on a branch refuses before anything is removed|real|1|worktree-default-branch-unknown: <root>|remove dev2
--reuse of a detached tree reads no default branch|real|0|-|create dev7 --reuse
ROWS
assert_eq "$([[ -e $DETACHED ]] && echo kept || echo gone)" gone "the detached worktree is gone"
DEV2="$TMP_ROOT/trees/dev2"
assert_eq "$([[ -d $DEV2 ]] && echo kept || echo gone)" kept "the refused removal keeps dev2's tree"
assert_eq "$(git -C "$MAIN" worktree list --porcelain | grep -Fxc "worktree $DEV2" || true)" 1 \
  "the refused removal keeps dev2's tree registered"
git -C "$MAIN" remote set-head origin main

# The main checkout's develop now holds one commit origin/develop lacks, and
# its main none, so only a check that resolved develop reports it unpushed.
git -C "$MAIN" checkout -q develop
printf 'ahead\n' >"$MAIN/file.txt"
git -C "$MAIN" commit -q -am ahead
AHEAD="$(git -C "$MAIN" log -1 --format='%h ahead')"
git -C "$MAIN" checkout -q main
UNPUSHED="{\"uncommitted\": false, \"unpushed\": true, \"unpushed_commits\": [\"$AHEAD\"]}"
CLEAN='{"uncommitted": false, "unpushed": false, "unpushed_commits": []}'
# trunk exists only as origin/trunk, as after the repository's default
# changed; solo exists only in the main checkout.
git -C "$MAIN" push -q origin main:refs/heads/trunk
git -C "$MAIN" branch solo

# label|script|environment|git's record of origin's HEAD (- for none)|exit|
# stderr records|GitHub repository reads|stdout (UNPUSHED, CLEAN or -)
echo "=== check reads the default branch's unpushed commits ==="
while IFS='|' read -r label script env_words record rc err reads out; do
  [[ -z "$label" ]] && continue
  if [[ "$record" == - ]]; then
    git -C "$MAIN" remote set-head origin -d
  else
    git -C "$MAIN" remote set-head origin "$record"
  fi
  [[ "$out" != UNPUSHED ]] || out="$UNPUSHED"
  [[ "$out" != CLEAN ]] || out="$CLEAN"
  got="$(run_verb "$script" "$env_words" check)"
  printed="$(cat -- "$TMP_ROOT/out")"
  assert_eq "$got out=${printed:--}" "rc=$rc err=$err reads=$reads out=$out" "$label"
done <<'ROWS'
GitHub's default branch develop holds the unpushed commit|real|GH_SLUG=acme/widgets GH_DEFAULT=develop|main|0|-|1|UNPUSHED
must-fail: with check's resolve call cut, check reads no branch and refuses the empty range|uncalled|GH_SLUG=acme/widgets GH_DEFAULT=develop|main|1|worktree-unpushed-unreadable: origin/..|0|-
a default branch only origin holds has no unpushed commits in the checkout|real|GH_SLUG=acme/widgets GH_DEFAULT=trunk|main|0|-|1|CLEAN
a local default branch origin lacks refuses|real|GH_SLUG=acme/widgets GH_DEFAULT=solo|main|1|worktree-unpushed-unreadable: origin/solo..solo|1|-
a default branch neither the checkout nor origin holds refuses|real|GH_SLUG=acme/widgets WORKTREE_DEFAULT_BRANCH=trnuk|main|1|worktree-unpushed-unreadable: origin/trnuk..trnuk|0|-
a default branch GitHub cannot name warns and takes git's record of origin's HEAD|real|GH_SLUG=acme/widgets GH_DEFAULT=FAIL|develop|0|worktree-default-branch-unreadable: <root>|1|UNPUSHED
a failed GitHub read with no record refuses|real|GH_SLUG=acme/widgets GH_DEFAULT=FAIL|-|1|worktree-default-branch-unreadable: <root>;worktree-default-branch-unknown: <root>|1|-
ROWS

# label|script|exit|gh calls. WORKTREE_DEFAULT_BRANCH names develop and a
# GH_TOKEN is present, so only credential work ahead of the override reaches
# gh: check reads nothing from GitHub.
echo "=== the override answers before any GitHub credential work ==="
git -C "$MAIN" remote set-head origin main
while IFS='|' read -r label script rc calls; do
  [[ -z "$label" ]] && continue
  got="$(run_verb "$script" "GITHUB_TOKEN= KENDEX_GITHUB_VALIDATED_TOKEN= GH_TOKEN=ghp_fixture GH_SLUG=acme/widgets GH_DEFAULT=trunk WORKTREE_DEFAULT_BRANCH=develop" check)"
  assert_eq "${got%% err=*} calls=$(wc -l <"$GH_LOG" | tr -d ' ') out=$(cat -- "$TMP_ROOT/out")" \
    "rc=$rc calls=$calls out=$UNPUSHED" "$label"
done <<'ROWS'
check with the override set and a GH_TOKEN present asks gh nothing|real|0|0
must-fail: with the credential selected before the override, check asks gh|authed|0|1
ROWS

echo
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
