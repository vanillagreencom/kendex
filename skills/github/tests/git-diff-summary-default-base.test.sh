#!/usr/bin/env bash
# The project policy or Git's recorded origin/HEAD selects the fetched
# branch. Unproved defaults refuse, and an explicit base still wins.
#
# Run: bash skills/github/tests/git-diff-summary-default-base.test.sh
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE WORKTREE_DEFAULT_BRANCH

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$TEST_DIR/../../.." && pwd)"
SUMMARY="$REPO_ROOT/skills/github/scripts/git-diff-summary"

SANDBOX="$(mktemp -d -t gh-diff-summary-base-XXXXXX)"
PASS=0
FAIL=0

cleanup() { rm -rf "$SANDBOX" 2>/dev/null || true; }
trap cleanup EXIT

assert_eq() {
    local label="$1" expected="$2" actual="$3"
    if [ "$expected" = "$actual" ]; then
        printf '  PASS: %s\n' "$label"
        PASS=$((PASS + 1))
    else
        printf '  FAIL: %s\n    expected: %s\n    actual:   %s\n' "$label" "$expected" "$actual" >&2
        FAIL=$((FAIL + 1))
    fi
}

assert_base_refusal() {
    local label="$1" reason="$2" repo="$3" status=0 output diagnostic
    output="$("$SUMMARY" -C "$repo" 2>"$SANDBOX/err")" || status=$?
    diagnostic="$(sed -n 's/^git-diff-summary: \(base-[^:]*\):.*/\1/p' "$SANDBOX/err")"
    assert_eq "$label" "status=1 output= reason=$reason" "status=$status output=$output reason=$diagnostic"
}

git_c() {
    local repo="$1"
    shift
    git -C "$repo" "$@"
}

init_repo() {
    local repo="$1"
    mkdir -p "$repo"
    git_c "$repo" init -q -b main
    git_c "$repo" config user.email test@example.com
    git_c "$repo" config user.name test
    git_c "$repo" config commit.gpgsign false
    git_c "$repo" config gc.auto 0
    git_c "$repo" config maintenance.auto false
    printf 'base\n' > "$repo/README.md"
    git_c "$repo" add README.md
    git_c "$repo" commit -q -m init
}

# Fixture: origin advances main with unrelated commits after the clone's local
# main was created; the clone fetches (remote-tracking refs are current) but
# never fast-forwards local main, then branches off origin/main.
origin_repo="$SANDBOX/origin"
init_repo "$origin_repo"

clone_repo="$SANDBOX/clone"
git clone -q "$origin_repo" "$clone_repo"
git_c "$clone_repo" config user.email test@example.com
git_c "$clone_repo" config user.name test
git_c "$clone_repo" config commit.gpgsign false
git_c "$clone_repo" config gc.auto 0
git_c "$clone_repo" config maintenance.auto false

printf 'unrelated 1\n' > "$origin_repo/unrelated1.txt"
printf 'unrelated 2\n' > "$origin_repo/unrelated2.txt"
git_c "$origin_repo" add unrelated1.txt unrelated2.txt
git_c "$origin_repo" commit -q -m "unrelated work on main"

git_c "$clone_repo" fetch -q origin
git_c "$clone_repo" checkout -q -b feature origin/main
printf 'feature\n' > "$clone_repo/feature.txt"
git_c "$clone_repo" add feature.txt
git_c "$clone_repo" commit -q -m "feature change"

default_json="$($SUMMARY -C "$clone_repo")"
assert_eq "default base uses origin default branch, not stale local main" \
    "1" "$(jq -r '.files_changed' <<<"$default_json")"
assert_eq "unrelated origin/main files excluded from scope" \
    '["feature.txt"]' "$(jq -c '[.domains[].files[]] | sort' <<<"$default_json")"

explicit_json="$($SUMMARY -C "$clone_repo" main)"
assert_eq "explicit base argument still respected (stale local main widens scope)" \
    "3" "$(jq -r '.files_changed' <<<"$explicit_json")"

# Keep origin/HEAD on main, but make the selected branch diverge and the
# feature descend from it. The consumer's settings win over origin/HEAD.
git_c "$origin_repo" switch -q -c release
printf 'release work\n' >"$origin_repo/release.txt"
printf '[env]\nWORKTREE_DEFAULT_BRANCH = "release"\n' >"$origin_repo/kendex.settings.toml"
git_c "$origin_repo" add release.txt kendex.settings.toml
git_c "$origin_repo" commit -q -m release
git_c "$clone_repo" fetch -q origin
git_c "$clone_repo" rebase -q origin/release
configured_json="$("$SUMMARY" -C "$clone_repo")"
assert_eq "configured base excludes unrelated release work" \
    '["feature.txt"]' "$(jq -c '[.domains[].files[]] | sort' <<<"$configured_json")"
explicit_json="$("$SUMMARY" -C "$clone_repo" origin/main)"
assert_eq "an explicit base takes precedence over project settings" \
    '["feature.txt","kendex.settings.toml","release.txt"]' "$(jq -c '[.domains[].files[]] | sort' <<<"$explicit_json")"

git_c "$clone_repo" branch missing origin/release
WORKTREE_DEFAULT_BRANCH=missing assert_base_refusal \
    "a local branch cannot prove an unfetched configured remote base" base-unavailable "$clone_repo"
git_c "$clone_repo" tag refs/remotes/origin/missing origin/main
WORKTREE_DEFAULT_BRANCH=missing assert_base_refusal \
    "a lookalike tag cannot prove the missing remote ref" base-unavailable "$clone_repo"
git_c "$clone_repo" symbolic-ref refs/remotes/origin/alias refs/heads/missing
WORKTREE_DEFAULT_BRANCH=alias assert_base_refusal \
    "a symbolic alias cannot substitute a local branch for the fetched base" base-unavailable "$clone_repo"
git_c "$clone_repo" symbolic-ref --delete refs/remotes/origin/alias

printf '[env]\nWORKTREE_DEFAULT_BRANCH = ""\n' >"$clone_repo/kendex.settings.toml"
git_c "$clone_repo" remote set-head origin release
recorded_json="$("$SUMMARY" -C "$clone_repo")"
assert_eq "recorded origin/HEAD selects release with origin/main present" \
    '["feature.txt"]' "$(jq -c '[.domains[].files[]] | sort' <<<"$recorded_json")"
WORKTREE_DEFAULT_BRANCH=HEAD assert_base_refusal \
    "configured HEAD is an alias rather than a branch" base-unavailable "$clone_repo"
git_c "$clone_repo" remote set-head origin --delete
assert_base_refusal "origin/main existing does not prove the default without origin/HEAD" \
    base-unavailable "$clone_repo"

# A renamed clone still has fetched branch evidence. Leave the local copy
# at main so using that copy widens the requested review scope.
git_c "$clone_repo" branch release origin/main
git_c "$clone_repo" remote rename origin upstream
renamed_json="$(WORKTREE_DEFAULT_BRANCH=release "$SUMMARY" -C "$clone_repo")"
assert_eq "a renamed remote supplies its fetched branch over a stale local branch" \
    '["feature.txt"]' "$(jq -c '[.domains[].files[]] | sort' <<<"$renamed_json")"
git_c "$clone_repo" remote add mirror "$origin_repo"
git_c "$clone_repo" fetch -q mirror
WORKTREE_DEFAULT_BRANCH=release assert_base_refusal \
    "multiple remotes without origin require an explicit base" base-remote-ambiguous "$clone_repo"
explicit_json="$(WORKTREE_DEFAULT_BRANCH=release "$SUMMARY" -C "$clone_repo" upstream/release)"
assert_eq "an explicit base still works with multiple possible remotes" \
    '["feature.txt"]' "$(jq -c '[.domains[].files[]] | sort' <<<"$explicit_json")"
git_c "$clone_repo" remote rename upstream origin
configured_json="$(WORKTREE_DEFAULT_BRANCH=release "$SUMMARY" -C "$clone_repo")"
assert_eq "origin remains the configured base remote when a mirror is present" \
    '["feature.txt"]' "$(jq -c '[.domains[].files[]] | sort' <<<"$configured_json")"

# No remote at all: a configured local branch supplies the base.
local_repo="$SANDBOX/local-only"
init_repo "$local_repo"
git_c "$local_repo" checkout -q -b feature
printf 'feature\n' > "$local_repo/feature.txt"
git_c "$local_repo" add feature.txt
git_c "$local_repo" commit -q -m "feature change"
local_json="$(WORKTREE_DEFAULT_BRANCH=main "$SUMMARY" -C "$local_repo")"
assert_eq "remoteless repo uses the configured local base" \
    '["feature.txt"]' "$(jq -c '[.domains[].files[]] | sort' <<<"$local_json")"

printf '\npass: %d   fail: %d\n' "$PASS" "$FAIL"
if [ "$FAIL" -ne 0 ]; then exit 1; fi
