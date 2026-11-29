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
status=0
unproved="$(WORKTREE_DEFAULT_BRANCH=missing "$SUMMARY" -C "$clone_repo" 2>"$SANDBOX/err")" || status=$?
assert_eq "a local branch cannot prove an unfetched configured remote base" "1" "$status"
assert_eq "an unproved default emits no successful summary" "" "$unproved"

git_c "$clone_repo" remote set-head origin --delete
printf '[env]\nWORKTREE_DEFAULT_BRANCH = ""\n' >"$clone_repo/kendex.settings.toml"
status=0
unproved="$("$SUMMARY" -C "$clone_repo" 2>"$SANDBOX/err")" || status=$?
assert_eq "origin/main existing does not prove the default without origin/HEAD" "1" "$status"
assert_eq "missing origin/HEAD emits no successful summary" "" "$unproved"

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
