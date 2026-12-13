#!/usr/bin/env bash
# bash-runtime: 3.2
# A lane whose pull request closes during the merge retires through
# skills/orch/workflows/merge-pr.md § Closed pull request. The suite runs the
# documents' own commands against a lane worktree holding a commit origin
# lacks, with a gh that reads the pull request closed: the queue wait's CI
# reread after `armed_blocked` (the `verify-pr` call of
# skills/orch/references/merge-attempt.md) and the exact-head merge
# command each print the result their route sends to the closed route; the
# closed route's command then pushes the lane's branch before it records the
# stop, and records no stop while origin refuses the push.
# It also checks the PR-number issue lookup commands in submit, CI fix and
# review.
# The queue wait's own `armed_blocked` verdict is queue_watch.rs's to prove;
# this suite starts at the reread that verdict routes to.
# Inputs: skills/github/scripts/, skills/worktree/scripts/, skills/orch/workflows/merge-pr.md,
# skills/orch/workflows/submit-pr.md, skills/orch/workflows/ci-fix.md, skills/orch/workflows/review-pr.md,
# skills/orch/references/merge-attempt.md
# The documents' fences run github's pr-merge, and the closed route's push
# runs the worktree package's push; the suite names neither file itself.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/git-env.sh"
TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$TEST_DIR/../../.." && pwd)"
MERGE_DOC="$REPO_ROOT/skills/orch/workflows/merge-pr.md"
ATTEMPT_DOC="$REPO_ROOT/skills/orch/references/merge-attempt.md"
# shellcheck source=lib/assertions.sh
source "$TEST_DIR/lib/assertions.sh"
TMP_ROOT="$(mktemp -d)" || { echo "merge-pr-closed-retirement: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "merge-pr-closed-retirement: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "merge-pr-closed-retirement: scratch=resolve-failed" >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT

RUNTIME="$REPO_ROOT/skills/orch/scripts/orch-runtime"
WORKTREE_CLI="$REPO_ROOT/skills/worktree/scripts/worktree"
PR=42
CLOSED_LINE="CLOSED (not merged) PR #$PR"

fixture_failed() { echo "merge-pr-closed-retirement: fixture=failed step=$1" >&2; exit 1; }

# fence DOC NEEDLE — the first bash fence in DOC holding NEEDLE, its lines
# unindented.
fence() {
  awk -v needle="$2" '
    /^[[:space:]]*```bash/ {inside=1; block=""; next}
    /^[[:space:]]*```/ && inside {if (index(block, needle)) {printf "%s", block; found=1; exit} inside=0}
    inside {sub(/^[[:space:]]+/, ""); block=block $0 ORS}
    END {if (!found) exit 2}
  ' "$1"
}

# The fake gh supplies the closed pull request and a branch for issue lookup.
mkdir -p "$TMP_ROOT/bin"
cat > "$TMP_ROOT/bin/gh" <<'SH'
#!/usr/bin/env bash
case "$*" in
  "auth status") exit 0 ;;
  "api user --include --jq .login"|"api user --include --jq .login --hostname github.com")
    printf 'HTTP/2 200 OK\n\nfixture\n' ;;
  "api --hostname github.com repos/o/r/pulls/42")
    jq -cn --arg head "$GH_PR_HEAD" --arg ref "${GH_PR_BRANCH:-ken-1}" '{number:42,state:"closed",title:"Fix",body:null,
      merged_at:null,merge_commit_sha:null,author_association:"OWNER",user:null,
      head:{sha:$head,ref:$ref,repo:{full_name:"o/r",owner:{login:"o",type:"User"}}},
      base:{ref:"main",sha:$head}}' ;;
  "pr view 42 --repo o/r --json headRefOid,baseRefName,state")
    jq -cn --arg head "$GH_HEAD" '{headRefOid:$head,baseRefName:"main",state:"CLOSED"}' ;;
  "pr view 42 --json state,mergedAt")
    printf '{"state":"CLOSED","mergedAt":null}\n' ;;
  "pr view 42 --json headRefName --jq .headRefName")
    printf 'topic/ISSUE-1\n' ;;
  *) printf 'gh: no fixture answers: %s\n' "$*" >&2; exit 4 ;;
esac
SH
chmod +x "$TMP_ROOT/bin/gh"
REAL_GIT="$(command -v git)"
PUBLIC_ORIGIN=https://github.com/o/r.git
cat > "$TMP_ROOT/bin/git" <<'SH'
#!/usr/bin/env bash
for arg in "$@"; do
  case "$arg" in
    push|ls-remote) exec "$REAL_GIT" -c "url.$FIXTURE_ORIGIN.insteadOf=$PUBLIC_ORIGIN" "$@" ;;
    get-url) break ;;
  esac
done
exec "$REAL_GIT" "$@"
SH
chmod +x "$TMP_ROOT/bin/git"
FIXTURE_PATH="$TMP_ROOT/bin:$PATH"
FIXTURE_ORIGIN="$TMP_ROOT/lane/origin.git"
export REAL_GIT PUBLIC_ORIGIN FIXTURE_ORIGIN

# lane — a main checkout, its origin, and the lane's worktree on `ken-1`:
# the pull request's head pushed, then one commit origin lacks. The item's
# record stands in the state directory the runtime resolves for the lane,
# `tmp` under the main checkout.
lane() {
  local root="$TMP_ROOT/lane" main wt
  main="$root/main"
  mkdir -p "$main"
  git init -q --bare "$root/origin.git"
  git -C "$root/origin.git" config gc.auto 0
  git -C "$root/origin.git" config maintenance.auto false
  git -C "$main" init -q -b main
  git -C "$main" config gc.auto 0
  git -C "$main" config maintenance.auto false
  git -C "$main" config commit.gpgsign false
  printf '[env]\nWORKTREE_DEFAULT_BRANCH = "main"\nWORKTREE_BASE_DIR = "../trees"\n' > "$main/kendex.settings.toml"
  printf 'tmp/\n.agents\n' > "$main/.gitignore"
  git -C "$main" add .
  git -C "$main" -c user.name=t -c user.email=t@example.com commit -q -m base
  git -C "$main" remote add origin "$root/origin.git"
  git -C "$main" push -q -u origin main
  mkdir -p "$main/.agents/skills"
  ln -s "$REPO_ROOT/skills/orch" "$main/.agents/skills/orch"
  ln -s "$REPO_ROOT/skills/github" "$main/.agents/skills/github"
  wt="$(cd "$main" && PATH="$FIXTURE_PATH" "$WORKTREE_CLI" create KEN-1 | tail -n 1)" || return 1
  [[ -d "$wt" ]] || return 1
  ln -s "$main/.agents" "$wt/.agents"
  mkdir -p "$wt/tmp"
  printf 'feature\n' > "$wt/feature"
  git -C "$wt" add feature
  git -C "$wt" -c user.name=t -c user.email=t@example.com commit -q -m feature
  git -C "$wt" push -q origin HEAD:refs/heads/ken-1
  printf 'fix\n' > "$wt/fix"
  git -C "$wt" add fix
  git -C "$wt" -c user.name=t -c user.email=t@example.com commit -q -m fix
  "$RUNTIME" --state-dir "$main/tmp" state init --item KEN-1 --branch ken-1 --worktree "$wt" >/dev/null || return 1
  printf '%s\n' "$wt"
}

# run_in WT BLOCK — BLOCK from the lane's worktree, as the lane runs it.
run_in() {
  (cd "$1" && env -u ORCH_PR_ORDER -u GH_REPO -u GITHUB_REPOSITORY PATH="$FIXTURE_PATH" \
    WORKTREE_CLI="$WORKTREE_CLI" GH_HEAD="$(git -C "$1" rev-parse HEAD)" "$BASH" -c "set -u; $2")
}

# closed_route WT — the preserve-then-record command of
# skills/orch/workflows/merge-pr.md § Closed pull request, for the lane's own
# item.
closed_route() {
  local block
  block="$(fence "$MERGE_DOC" 'post-pr-stop record --item [STATE_KEY] --name pr-closed-unmerged')" || return 2
  block="${block//\[STATE_KEY\]/KEN-1}"
  block="${block//\[LANE_WORKTREE\]/$1}"
  block="${block//\[PR_NUMBER\]/$PR}"
  block="${block//\[REMAINING\]/merge}"
  block="${block//\[ITEM_DIR\]/$1/tmp}"
  GH_PR_HEAD="$PR_HEAD" run_in "$1" "$block"
}

# state_of WT POINTER — the item record's value at POINTER.
state_of() {
  local common
  common="$(git -C "$1" rev-parse --path-format=absolute --git-common-dir)" || return 1
  "$RUNTIME" --state-dir "${common%/.git}/tmp" state get --item KEN-1 "$2" | jq -c '.result.value'
}

origin_tip() { # WT
  git -C "$1" ls-remote "$FIXTURE_ORIGIN" refs/heads/ken-1 | cut -f1
}

WT="$(lane)" || fixture_failed lane
HEAD_SHA="$(git -C "$WT" rev-parse HEAD)"
PR_HEAD="$(origin_tip "$WT")"
git -C "$WT" remote set-url origin "$PUBLIC_ORIGIN"

echo '=== the queue wait: armed_blocked, then the CI reread finds the PR closed ==='
REREAD="$(fence "$ATTEMPT_DOC" 'op: "verify-pr"')" || fixture_failed verify-pr-fence
REREAD="${REREAD//\[MAIN_REPO_ROOT\]\//}"
REREAD="${REREAD//\[OWNER\/REPO\]/o/r}"
REREAD="${REREAD//\[PR_NUMBER\]/$PR}"
REREAD="${REREAD//\[ITEM_DIR\]/$WT/tmp}"
REREAD="${REREAD//\[STATE_KEY\]/KEN-1}"
rc=0
OUT="$(run_in "$WT" "$REREAD" 2>/dev/null)" || rc=$?
assert_eq "$rc $(jq -r '.refusal.key' <<<"$OUT") $(jq -r '.refusal.fields[] | select(.[0] == "state") | .[1]' <<<"$OUT")" \
  '1 pr-not-open CLOSED' 'the reread refuses pr-not-open with state=CLOSED, which merge-contracts.md routes to the closed route'

echo '=== the exact-head merge command finds the PR closed ==='
ATTEMPT="$(fence "$ATTEMPT_DOC" 'pr-merge [PR_NUMBER] --expected-head [PREPARED_HEAD]')" || fixture_failed merge-fence
ATTEMPT="${ATTEMPT//\[MAIN_REPO_ROOT\]/$WT}"
ATTEMPT="${ATTEMPT//\[PR_NUMBER\]/$PR}"
ATTEMPT="${ATTEMPT//\[PREPARED_HEAD\]/$HEAD_SHA}"
rc=0
run_in "$WT" "$ATTEMPT" > /dev/null 2> "$TMP_ROOT/merge.err" || rc=$?
# skills/orch/references/merge-attempt.md § Exit routing and the `--auto` arm
# of skills/orch/workflows/merge-pr.md key the closed route on this line of
# pr-merge's exit contract.
assert_eq "$rc $(grep -c -x -F -e "$CLOSED_LINE" "$TMP_ROOT/merge.err" || true)" '1 1' \
  'the exact-head merge exits 1 with the line merge-attempt.md routes to the closed route'

echo '=== the closed route pushes the branch before it records the stop ==='
rc=0
GH_PR_BRANCH=ken-2 closed_route "$WT" > "$TMP_ROOT/mismatch.out" 2>&1 || rc=$?
assert_eq "$rc $(jq -r '.result.attempt.outcome' "$TMP_ROOT/mismatch.out") $(origin_tip "$WT") $(state_of "$WT" /post_pr_stop)" \
  "1 not-landed $PR_HEAD null" 'when the closed PR names another branch the route publishes nothing and records no stop'
HOOK="$FIXTURE_ORIGIN/hooks/pre-receive"
printf '#!/bin/sh\nexit 1\n' > "$HOOK"
chmod +x "$HOOK"
rc=0
closed_route "$WT" > "$TMP_ROOT/refused.out" 2>&1 || rc=$?
assert_eq "$([[ $rc -ne 0 ]] && echo refused) $(origin_tip "$WT") $(state_of "$WT" /post_pr_stop)" \
  "refused $PR_HEAD null" 'while origin refuses the push the route records no stop'
rm -f -- "${HOOK:?}"
rc=0
closed_route "$WT" > "$TMP_ROOT/route.out" 2>&1 || rc=$?
assert_eq "$rc $(origin_tip "$WT") $(state_of "$WT" /push_attempt/head)" \
  "0 $HEAD_SHA \"$HEAD_SHA\"" 'the route pushes the lane head origin lacked and records it'
assert_eq "$(state_of "$WT" /post_pr_stop | jq -r '.name, .gate' | paste -sd ' ' -)" \
  'pr-closed-unmerged merge' 'after the push the route records the closed stop'

echo '=== PR-number workflows read lowercase GitHub issue keys ==='
for workflow in submit-pr ci-fix review-pr; do
  lookup="$(fence "$REPO_ROOT/skills/orch/workflows/$workflow.md" 'pr-issue [PR_NUMBER] --format=text')" \
    || fixture_failed "$workflow-lookup-fence"
  lookup="${lookup//\[PR_NUMBER\]/$PR}"
  rc=0
  OUT="$(GH_ISSUE_PATTERN='issue-[0-9]+' run_in "$WT" "$lookup")" || rc=$?
  assert_eq "$rc $OUT" '0 issue-1' "$workflow lookup succeeds with the lowercase GitHub key"
done

echo
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
