#!/usr/bin/env bash
# Behavioral tests for base-freshness — the ../workflows/start-worktree.md § 1 review-cycle
# gate. A reused worktree can sit many commits behind origin, and a review
# cycle with no fetch on that path evaluates a stale base. The helper must
# FETCH origin (a
# stale remote-tracking ref is not evidence), report ahead/behind of HEAD vs
# the resolved base branch, and exit 0 fresh / 4 stale / 1 unverifiable. On a
# merge-queue base with no up-to-date rule, fresh is a clean trial merge
# rather than behind = 0, and the JSON names the reading that decided it.
#
# Bash 3.2 compatible.

set -uo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/git-env.sh"

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=../../github/tests/lib/gh-stub.sh
source "$TEST_DIR/../../github/tests/lib/gh-stub.sh"
gh_stub_isolate_auth
REPO_ROOT="$(cd "$TEST_DIR/../../.." && pwd)"
TMP_ROOT="$(mktemp -d)"
trap 'rm -rf "$TMP_ROOT"' EXIT

BF="$REPO_ROOT/skills/orch/scripts/base-freshness"

# shellcheck source=lib/assertions.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib/assertions.sh"

# GitHub's branch rules come from a gh stub: STUB_RULES is the rules array
# the base's read answers through its own --jq, none when unset, and `fail`
# makes that read exit 1, so no case reaches the real GitHub.
mkdir -p "$TMP_ROOT/bin"
cat >"$TMP_ROOT/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
jq_filter="" prev=""
for a in "$@"; do
  [[ "$prev" != --jq ]] || jq_filter="$a"
  prev="$a"
done
case "${1:-}:${2:-}" in
  api:installation/repositories|api:'repos/{owner}/{repo}') echo 1 ;;
  api:repos/*/rules/branches/*)
    if [[ -n "${STUB_POLICY_LOG:-}" ]]; then printf '%s\n' "$2" >>"$STUB_POLICY_LOG"; fi
    [[ "${STUB_RULES:-}" != refused ]] || { echo 'gh: Resource not accessible by integration (HTTP 403)' >&2; exit 1; }
    [[ "${STUB_RULES:-}" != fail ]] || { echo 'gh: HTTP 502' >&2; exit 1; }
    jq -r "$jq_filter" <<<"${STUB_RULES:-[]}"
    ;;
esac
STUB
chmod +x "$TMP_ROOT/bin/gh"
export PATH="$TMP_ROOT/bin:$PATH"

commit_upstream() {
  local msg="$1"
  printf '%s\n' "$msg" >>"$UPSTREAM/log.txt"
  git -C "$UPSTREAM" add log.txt
  git -C "$UPSTREAM" commit -q -m "$msg"
}

# Sandbox: an upstream repo pushed to a bare origin, and a clone standing in
# for the reused issue worktree.
UPSTREAM="$TMP_ROOT/upstream"
ORIGIN="$TMP_ROOT/origin.git"
WT="$TMP_ROOT/worktree"

mkdir -p "$UPSTREAM"
git -C "$UPSTREAM" init -q -b main
git -C "$UPSTREAM" config user.email test@example.com
git -C "$UPSTREAM" config user.name Test
git -C "$UPSTREAM" config commit.gpgsign false
commit_upstream base
# -b main pins the bare repo's HEAD; without it the clone below checks out
# whatever ambient init.defaultBranch names, which differs across machines.
git init -q --bare -b main "$ORIGIN"
git -C "$UPSTREAM" remote add origin "$ORIGIN"
git -C "$UPSTREAM" push -q -u origin main

git clone -q "$ORIGIN" "$WT"
git -C "$WT" config user.email test@example.com
git -C "$WT" config user.name Test
git -C "$WT" config commit.gpgsign false
git -C "$WT" checkout -q -b issue-42

echo "=== base-freshness review-cycle gate ==="

# Fresh: worktree branch is at origin/main.
set +e
out="$(env -u WORKTREE_DEFAULT_BRANCH "$BF" "$WT" 2>"$TMP_ROOT/err")"
code=$?
set -e
assert_eq "$code" "0" "fresh worktree exits 0"
assert_eq "$(printf '%s' "$out" | jq -r '.behind')" "0" "fresh worktree reports behind = 0"
assert_eq "$(printf '%s' "$out" | jq -r '.fresh')" "true" "fresh worktree reports fresh = true"
assert_eq "$(printf '%s' "$out" | jq -r '.branch')" "issue-42" "JSON carries the current branch"
assert_eq "$(printf '%s' "$out" | jq -r '.base_branch')" "main" "JSON carries the resolved base branch"

# Stale: origin/main advances AFTER the clone. The worktree's remote-tracking
# ref points at the tip before the advance, so a nonzero `behind` here proves
# the helper fetched rather than trusting local refs.
commit_upstream upstream-1
commit_upstream upstream-2
git -C "$UPSTREAM" push -q origin main
git -C "$WT" commit -q --allow-empty -m local-work

set +e
out="$(env -u WORKTREE_DEFAULT_BRANCH "$BF" "$WT" 2>"$TMP_ROOT/err")"
code=$?
set -e
assert_eq "$code" "4" "stale worktree exits 4"
assert_eq "$(printf '%s' "$out" | jq -r '.behind')" "2" "stale worktree reports commits behind origin base (fetch happened)"
assert_eq "$(printf '%s' "$out" | jq -r '.ahead')" "1" "stale worktree still reports local commits ahead"
assert_eq "$(printf '%s' "$out" | jq -r '.fresh')" "false" "stale worktree reports fresh = false"

# Rebase clears staleness: after rebasing onto the fetched base (what
# `worktree create <ID> --restack` does), the gate must pass.
git -C "$WT" rebase -q origin/main >/dev/null 2>&1
set +e
out="$(env -u WORKTREE_DEFAULT_BRANCH "$BF" "$WT" 2>"$TMP_ROOT/err")"
code=$?
set -e
assert_eq "$code" "0" "rebased worktree exits 0"
assert_eq "$(printf '%s' "$out" | jq -r '.behind')" "0" "rebased worktree reports behind = 0"

# A merge-queue base with no up-to-date rule: behind is no longer stale by
# itself. A branch that merges cleanly onto the fetched base is fresh, one
# that conflicts is stale, and a strict rule keeps behind > 0 stale. Each case
# starts from its own branch off the old base and drops the checkout's policy
# record, so the rules the case names are the ones read.
QUEUE_RULES='[{"type":"merge_queue","parameters":{}},{"type":"required_status_checks","parameters":{"strict_required_status_checks_policy":false}}]'
STRICT_RULES='[{"type":"merge_queue","parameters":{}},{"type":"required_status_checks","parameters":{"strict_required_status_checks_policy":true}}]'
OLD_BASE="$(git -C "$WT" rev-parse origin/main~2)"
# A git whose trial merge cannot run, for the `trial-fails` script column.
mkdir -p "$TMP_ROOT/gitshim"
REAL_GIT="$(command -v git)"
cat >"$TMP_ROOT/gitshim/git" <<SHIM
#!/usr/bin/env bash
for arg in "\$@"; do
  [[ "\$arg" != merge-tree ]] || exit 2
done
exec "$REAL_GIT" "\$@"
SHIM
chmod +x "$TMP_ROOT/gitshim/git"
# label|script|rules|file the branch commits|exit|behind|policy|reading|fresh
while IFS='|' read -r q_label q_script q_rules q_file q_code q_behind q_policy q_reading q_fresh; do
  [[ -n "$q_label" ]] || continue
  git -C "$WT" checkout -q -B "queue-case" "$OLD_BASE"
  printf 'branch-side\n' >"$WT/$q_file"
  git -C "$WT" add "$q_file"
  git -C "$WT" commit -q -m "branch: $q_file"
  rm -f -- "$WT/.git/kendex-base-policy"
  q_path="$PATH"
  [[ "$q_script" != trial-fails ]] || q_path="$TMP_ROOT/gitshim:$PATH"
  set +e
  out="$(PATH="$q_path" STUB_RULES="$q_rules" env -u WORKTREE_DEFAULT_BRANCH "$BF" "$WT" 2>"$TMP_ROOT/err")"
  code=$?
  set -e
  assert_eq "$code:$(printf '%s' "$out" | jq -r '"\(.behind) \(.policy) \(.reading) \(.fresh)"')" \
    "$q_code:$q_behind $q_policy $q_reading $q_fresh" "$q_label"
done <<ROWS
a behind branch that merges cleanly onto a merge-queue base is fresh|real|$QUEUE_RULES|branch-only.txt|0|2|queue|merges-cleanly|true
a branch that conflicts with a merge-queue base is stale|real|$QUEUE_RULES|log.txt|4|2|queue|conflicts|false
a strict up-to-date rule keeps a behind branch stale|real|$STRICT_RULES|branch-only.txt|4|2|strict|behind|false
a base with no queue keeps a behind branch stale|real|[]|branch-only.txt|4|2|no-queue|behind|false
a rules read that fails keeps a behind branch stale|real|fail|branch-only.txt|4|2|unverified|behind|false
a trial merge that cannot run keeps a behind branch stale|trial-fails|$QUEUE_RULES|branch-only.txt|4|2|queue|trial-failed|false
ROWS
git -C "$WT" checkout -q issue-42
rm -f -- "$WT/.git/kendex-base-policy"

# Git identifies the fetch and push endpoints independently. The policy
# fixture redirects only the actual GitHub fetch to the bare repo.
git -C "$WT" checkout -q queue-case
printf 'main queue\n' >"$WT/.git/kendex-base-policy"
printf 'ghs_synthetic-base-reader\n' >"$TMP_ROOT/projected"
cat >"$TMP_ROOT/bin/lane-git" <<'STUB'
#!/usr/bin/env bash
args=("$@")
while [[ "${1:-}" == -C || "${1:-}" == -c ]]; do shift 2; done
case "${1:-}:${2:-}" in
  version:*) echo 'git version 2.56.1'; exit 0 ;;
  remote:get-url)
    if [[ "${STUB_UNREAD_PUSH:-0}" == 1 ]]; then
      for arg in "$@"; do [[ "$arg" != --push ]] || exit 73; done
    fi ;;
  fetch:*)
    if [[ "${GIT_TERMINAL_PROMPT:-}" == 0 ]]; then
      echo app >>"$STUB_FETCH_LOG"
      exec "$REAL_GIT" -C "$STUB_WT" fetch --no-tags --no-recurse-submodules "$STUB_ORIGIN" "${args[${#args[@]}-1]}"
    fi
    echo native >>"$STUB_FETCH_LOG" ;;
esac
exec "$REAL_GIT" "${args[@]}"
STUB
chmod +x "$TMP_ROOT/bin/lane-git"
confined_read() (
  export REAL_GIT STUB_WT="$WT" STUB_ORIGIN="$ORIGIN" STUB_POLICY_LOG="$TMP_ROOT/policy-log" STUB_FETCH_LOG="$TMP_ROOT/fetch-log"
  local repo=github.com/fixture/repo
  [[ "$1" != native ]] || repo=native
  gh_stub_lane_bind "$TMP_ROOT/kendex-lane-github-$1" "$TMP_ROOT/bin/lane-git" "$TMP_ROOT/bin/gh" "$TMP_ROOT/projected" "$repo" "$WT" || exit 1
  GIT_ALLOW_PROTOCOL=file GH_HOST=foreign.example GH_REPO=foreign.example/other/repo GITHUB_REPOSITORY=other/repo \
    STUB_RULES="$2" WORKTREE_DEFAULT_BRANCH=main "$BF" "$WT"
)
github_url=https://github.com/fixture/repo.git
git -C "$WT" config url.https://github.com/.insteadOf lane-https:
git -C "$WT" config --add "url.$ORIGIN.insteadOf" lane-push:fixture/repo.git
git -C "$WT" config url.https://github.com/.pushInsteadOf lane-push:
git -C "$WT" config url.https://github.com/other/repo.git.insteadOf https://github.com/fixture/conflict.git
while IFS='|' read -r name remote push unreadable rules transport code_want api key; do
  git -C "$WT" config --unset-all "url.$ORIGIN.insteadOf" "^$github_url$" || true
  [[ "$name" != mirror ]] || git -C "$WT" config --add "url.$ORIGIN.insteadOf" "$github_url"
  git -C "$WT" config --replace-all remote.origin.url "${remote//NATIVE/$ORIGIN}"
  git -C "$WT" config --unset-all remote.origin.pushurl || true
  case "$push" in
    -) ;;
    reset-native|reset-github)
      git -C "$WT" config --add remote.origin.pushurl https://github.com/cleared/repo.git
      git -C "$WT" config --add remote.origin.pushurl ''
      effective_push="$ORIGIN"
      if [[ "$push" == reset-github ]]; then
        git -C "$WT" config --add remote.origin.pushurl lane-https:fixture/repo.git
        effective_push="$github_url"
      fi
      assert_eq "$(git -C "$WT" remote get-url --push --all origin)" "$effective_push" "$name: native Git chooses the post-reset push list" ;;
    reset-fetch)
      git -C "$WT" config --replace-all remote.origin.url https://github.com/cleared/repo.git
      git -C "$WT" config --add remote.origin.url ''
      git -C "$WT" config --add remote.origin.url "$ORIGIN"
      assert_eq "$(git -C "$WT" remote get-url --all origin)" "$ORIGIN" "$name: native Git chooses the post-reset fetch list" ;;
    multiline) git -C "$WT" config remote.origin.pushurl $'lane-https:fixture/repo.git\nfixture' ;;
    *) git -C "$WT" config remote.origin.pushurl "$push" ;;
  esac
  : >"$TMP_ROOT/policy-log"
  : >"$TMP_ROOT/fetch-log"
  code=0
  out="$(STUB_UNREAD_PUSH="$unreadable" confined_read "$name" "$rules" 2>"$TMP_ROOT/err")" || code=$?
  assert_eq "$code|$(cat "$TMP_ROOT/fetch-log")|$(cat "$TMP_ROOT/policy-log")" "$code_want|$transport|$api" \
    "$name: selected fetch transport and explicit policy endpoint"
  if [[ "$code_want" == 4 ]]; then
    assert_eq "$(jq -r '[.policy, .reading, .fresh] | join(" ")' <<<"$out")" "no-queue behind false" "$name: native stale result"
  else
    assert_eq "$out" "" "$name: unreadable policy yields no freshness result"
    assert_contains "$(cat "$TMP_ROOT/err")" "$key" "$name: original refusal is preserved"
  fi
done <<'ROWS'
native|NATIVE|-|0|refused|native|4||-
public-https|https://github.com/fixture/repo.git|-|0|refused|app|1|repos/fixture/repo/rules/branches/main|Resource not accessible by integration (HTTP 403)
public-ssh|git@github.com:fixture/repo.git|-|0|refused|app|1|repos/fixture/repo/rules/branches/main|Resource not accessible by integration (HTTP 403)
mirror|https://github.com/fixture/repo.git|-|0|refused||1||refused=origin-not-plain cause=rewritten
fetch-alias|lane-https:fixture/repo.git|-|0|refused||1||refused=origin-not-plain cause=rewritten
push-url|NATIVE|lane-https:fixture/repo.git|0|refused||1||refused=origin-not-plain cause=pushurl
push-rewrite|lane-push:fixture/repo.git|-|0|refused||1||refused=origin-not-plain cause=rewritten
push-reset-native|NATIVE|reset-native|0|refused||1||refused=origin-not-plain cause=pushurl
push-reset-github|NATIVE|reset-github|0|refused||1||refused=origin-not-plain cause=pushurl
fetch-reset-native|NATIVE|reset-fetch|0|refused||1||refused=origin-not-plain cause=url-list
invalid-record|NATIVE|multiline|0|refused||1||refused=origin-not-plain cause=pushurl
ambiguous|https://github.com/fixture/conflict.git|-|0|refused||1||refused=origin-not-plain cause=rewritten
unreadable-push|NATIVE|-|1|refused||1||refused=origin-not-plain cause=unreadable
ROWS
assert_eq "$(cat "$WT/.git/kendex-base-policy")" 'main queue' "confined origins leave the non-lane policy cache alone"
git -C "$WT" config --replace-all remote.origin.url "$ORIGIN"
git -C "$WT" checkout -q issue-42
rm -f -- "${WT:?}/.git/kendex-base-policy"

# WORKTREE_DEFAULT_BRANCH overrides the resolved base (resolve-base-branch
# integration): compare against origin/trunk instead of origin/main.
git -C "$UPSTREAM" checkout -q -b trunk
commit_upstream trunk-only
git -C "$UPSTREAM" push -q origin trunk
git -C "$UPSTREAM" checkout -q main

set +e
out="$(WORKTREE_DEFAULT_BRANCH=trunk "$BF" "$WT" 2>"$TMP_ROOT/err")"
code=$?
set -e
assert_eq "$code" "4" "WORKTREE_DEFAULT_BRANCH base is honored (stale vs trunk)"
assert_eq "$(printf '%s' "$out" | jq -r '.base_branch')" "trunk" "JSON reports the overridden base branch"
assert_eq "$(printf '%s' "$out" | jq -r '.behind')" "1" "behind counted against the overridden base"

# Unverifiable: fetch failure must exit 1 (never 0) so the workflow stops
# instead of reviewing an unknown base.
git -C "$WT" remote set-url origin "$TMP_ROOT/missing.git"
set +e
out="$(env -u WORKTREE_DEFAULT_BRANCH "$BF" "$WT" 2>"$TMP_ROOT/err")"
code=$?
set -e
err="$(cat "$TMP_ROOT/err")"
assert_eq "$code" "1" "fetch failure exits 1"
assert_eq "$(sed -n '1p' "$TMP_ROOT/err")" "base-freshness: fetch-failed ref=origin/main" "fetch failure starts with the stable condition"
assert_contains "$err" "$TMP_ROOT/missing.git" "fetch failure keeps the tool detail after the header"

# No origin remote at all is equally unverifiable.
git -C "$WT" remote remove origin
set +e
"$BF" "$WT" >/dev/null 2>"$TMP_ROOT/err"
code=$?
set -e
err="$(cat "$TMP_ROOT/err")"
assert_eq "$code" "1" "missing origin remote exits 1"
assert_contains "$err" "base-freshness: missing-remote path=$WT remote=origin" "missing origin remote is named in the error"

printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
