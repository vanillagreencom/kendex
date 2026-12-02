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
# stop. A refused push, a foreign branch or fork and a closed result from
# an alternate repository leave the lane alone. The PR-number workflows
# read the canonical GitHub key when the pattern matches.
# The queue wait's own `armed_blocked` verdict is queue_watch.rs's to prove;
# this suite starts at the reread that verdict routes to.
# Inputs: skills/github/scripts/, skills/worktree/scripts/, skills/orch/workflows/submit-pr.md, skills/orch/workflows/ci-fix.md, skills/orch/workflows/review-pr.md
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
LANE_ITEM=issue-1
FALLBACK_ITEM="pr-$PR"
CLOSED_LINE="CLOSED (not merged) PR #$PR"
unset GH_ISSUE_PATTERN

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

# The fake gh defaults to an alternate repository with the same PR number
# and branch. The origin and the default can report different PR states.
mkdir -p "$TMP_ROOT/bin"
cat > "$TMP_ROOT/bin/gh" <<'SH'
#!/usr/bin/env bash
case "$*" in
  "auth status")
    exit 0 ;;
  "pr list --state open --head issue-1 --limit 1 --json number,url --jq "*)
    exit 0 ;;
  "pr view 42 --repo o/r --json headRefOid,baseRefName,state")
    jq -cn --arg head "$GH_HEAD" '{headRefOid:$head,baseRefName:"main",state:"CLOSED"}' ;;
  "pr view 42 --json state,mergedAt")
    printf '{"state":"CLOSED","mergedAt":null}\n' ;;
  "pr view 42 --repo $GH_EXPECTED_HOST/o/r --json state,headRefName,isCrossRepository")
    jq -cn --arg state "$GH_ORIGIN_STATE" --arg branch "$GH_PR_BRANCH" --argjson fork "$GH_FORK" \
      '{state:$state,headRefName:$branch,isCrossRepository:$fork}' ;;
  "pr view 42 --json state,headRefName,isCrossRepository"|"pr view 42 --repo other.example/other/project --json state,headRefName,isCrossRepository")
    jq -cn --arg branch "$GH_PR_BRANCH" --argjson fork "$GH_FORK" \
      '{state:"CLOSED",headRefName:$branch,isCrossRepository:$fork}' ;;
  "pr view 42 --json headRefName --jq .headRefName")
    printf '%s\n' "$GH_PR_BRANCH" ;;
  *) printf 'gh: no fixture answers: %s\n' "$*" >&2; exit 4 ;;
esac
SH
chmod +x "$TMP_ROOT/bin/gh"
FIXTURE_PATH="$TMP_ROOT/bin:$PATH"

# lane — a main checkout, its origin, and the lane's GitHub issue worktree:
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
  printf '[env]\nWORKTREE_DEFAULT_BRANCH = "main"\nWORKTREE_BASE_DIR = "../trees"\nGH_ISSUE_PATTERN = "ken-[0-9]+"\nGH_REPO = "other/project"\nGH_HOST = "other.example"\n' > "$main/kendex.settings.toml"
  printf 'tmp/\n.agents\n' > "$main/.gitignore"
  git -C "$main" add .
  git -C "$main" -c user.name=t -c user.email=t@example.com commit -q -m base
  # Git transport is local while the configured origin names the forge.
  git -C "$main" config "url.$root/origin.git.insteadOf" https://github.com/o/r.git
  git -C "$main" remote add origin https://github.com/o/r.git
  git -C "$main" push -q -u origin main
  mkdir -p "$main/.agents/skills"
  ln -s "$REPO_ROOT/skills/orch" "$main/.agents/skills/orch"
  ln -s "$REPO_ROOT/skills/github" "$main/.agents/skills/github"
  wt="$(cd "$main" && PATH="$FIXTURE_PATH" "$WORKTREE_CLI" create "$LANE_ITEM" | tail -n 1)" || return 1
  [[ -d "$wt" ]] || return 1
  ln -s "$main/.agents" "$wt/.agents"
  mkdir -p "$wt/tmp"
  printf 'feature\n' > "$wt/feature"
  git -C "$wt" add feature
  git -C "$wt" -c user.name=t -c user.email=t@example.com commit -q -m feature
  git -C "$wt" push -q origin "HEAD:refs/heads/$LANE_ITEM"
  printf 'fix\n' > "$wt/fix"
  git -C "$wt" add fix
  git -C "$wt" -c user.name=t -c user.email=t@example.com commit -q -m fix
  "$RUNTIME" --state-dir "$main/tmp" state init --item "$LANE_ITEM" --branch "$LANE_ITEM" --worktree "$wt" >/dev/null || return 1
  printf '%s\n' "$wt"
}

# run_in WT BLOCK [FORK] [PR_BRANCH] — BLOCK from the lane's worktree.
run_in() {
  (cd "$1" && env -u ORCH_PR_ORDER -u GH_REPO -u GITHUB_REPOSITORY \
    -u GH_TOKEN -u GITHUB_TOKEN -u GH_BOT_TOKEN PATH="$FIXTURE_PATH" \
    WORKTREE_CLI="$WORKTREE_CLI" GH_HEAD="$(git -C "$1" rev-parse HEAD)" \
    GH_PR_BRANCH="${4:-$LANE_ITEM}" GH_FORK="${3:-false}" \
    GH_ORIGIN_STATE="${GH_ORIGIN_STATE:-CLOSED}" \
    GH_EXPECTED_HOST="${GH_EXPECTED_HOST:-github.com}" "$BASH" -c "set -u; $2")
}

# pr_context WT FORK [PR_BRANCH] [LANE_ITEM] [REQUIRED_STATE]
pr_context() {
  local block
  block="$(fence "$MERGE_DOC" 'kendex_github_origin_candidate')" || return 2
  block="${block//\[PR_NUMBER\]/$PR}"
  block="${block//\[MAIN_REPO_ROOT\]/$MAIN}"
  block="${block//\[LANE_ITEM\]/${4-$LANE_ITEM}}"
  block="${block//\[LANE_WORKTREE\]/$1}"
  block="${block//\[REQUIRED_PR_STATE\]/${5-}}"
  run_in "$1" "$block" "$2" "${3:-$LANE_ITEM}"
}

init_context() { # WT JSON
  local block context="$TMP_ROOT/pr-context.json"
  printf '%s\n' "$2" > "$context"
  block="$(fence "$MERGE_DOC" "state init --item \"\$STATE_KEY\" --branch")" || return 2
  block="${block//\[PR_CONTEXT_FILE\]/$context}"
  run_in "$1" "$block"
}

# closed_route WT FORK [PR_BRANCH] — run § 7's live read and its own-lane stop.
closed_route() {
  local block context state_key common item_dir
  context="$(pr_context "$1" "$2" "${3:-$LANE_ITEM}" "$LANE_ITEM" CLOSED)" || return 2
  [[ "$(jq -er '.ownership' <<<"$context")" == own ]] || return 3
  state_key="$(jq -er '.state_key' <<<"$context")" || return 2
  block="$(fence "$MERGE_DOC" 'post-pr-stop record --item [LANE_ITEM] --name pr-closed-unmerged')" || return 2
  common="$(git -C "$1" rev-parse --path-format=absolute --git-common-dir)" || return 2
  item_dir="${common%/.git}/tmp/items/$state_key"
  block="${block//\[LANE_ITEM\]/$LANE_ITEM}"
  block="${block//\[LANE_WORKTREE\]/$1}"
  block="${block//\[REMAINING\]/merge}"
  block="${block//\[ITEM_DIR\]/$item_dir}"
  run_in "$1" "$block"
}

# pr_issue WT DOC — the workflow's live-PR issue lookup, using the fixture gh.
pr_issue() {
  local block
  block="$(fence "$2" 'pr-issue [PR_NUMBER] --format=text')" || return 2
  block="${block//\[PR_NUMBER\]/$PR}"
  run_in "$1" "$block"
}

# state_of WT POINTER — the item record's value at POINTER.
state_of() {
  local common
  common="$(git -C "$1" rev-parse --path-format=absolute --git-common-dir)" || return 1
  "$RUNTIME" --state-dir "${common%/.git}/tmp" state get --item "${3:-$LANE_ITEM}" "$2" | jq -c '.result.value'
}

origin_tip() { # WT
  git -C "$1" ls-remote origin "refs/heads/$LANE_ITEM" | cut -f1
}

WT="$(lane)" || fixture_failed lane
MAIN="$(git -C "$WT" rev-parse --path-format=absolute --git-common-dir)"
MAIN="${MAIN%/.git}"
HEAD_SHA="$(git -C "$WT" rev-parse HEAD)"
PR_HEAD="$(origin_tip "$WT")"

echo '=== the queue wait: armed_blocked, then the CI reread finds the PR closed ==='
REREAD="$(fence "$ATTEMPT_DOC" 'op: "verify-pr"')" || fixture_failed verify-pr-fence
REREAD="${REREAD//\[MAIN_REPO_ROOT\]\//}"
REREAD="${REREAD//\[OWNER\/REPO\]/o/r}"
REREAD="${REREAD//\[PR_NUMBER\]/$PR}"
REREAD="${REREAD//\[ITEM_DIR\]/$WT/tmp}"
REREAD="${REREAD//\[STATE_KEY\]/$LANE_ITEM}"
# Waiter launch takes the last line as argv. A shell assignment in the
# executable position would pass if run as a bare Bash command.
REREAD_REQUEST="${REREAD%$'\n'*}"
REREAD_ARGV="${REREAD##*$'\n'}"
rc=0
OUT="$(run_in "$WT" "$REREAD_REQUEST && command -- $REREAD_ARGV" 2>/dev/null)" || rc=$?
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

echo '=== the closed route uses branch ownership when the issue pattern misses ==='
SUBMIT_DOC="$REPO_ROOT/skills/orch/workflows/submit-pr.md"
assert_eq "$(pr_issue "$WT" "$SUBMIT_DOC")" '' 'the configured pattern misses the GitHub issue'
CONTEXT="$(pr_context "$WT" false 'topic/$literal')" || fixture_failed foreign-context
assert_eq "$(jq -r '.ownership, .state_key' <<<"$CONTEXT" | paste -sd ' ' -)" \
  "foreign $FALLBACK_ITEM" 'a different branch in the same repository stays foreign'
init_context "$WT" "$CONTEXT" > /dev/null || fixture_failed init-context
assert_eq "$(state_of "$WT" /branch "$FALLBACK_ITEM")" '"topic/$literal"' 'state initialization keeps the branch name as data'
assert_eq "$(GH_ISSUE_PATTERN='issue-[0-9]+' pr_context "$WT" true "$LANE_ITEM" '' | jq -r '.issue')" \
  "$LANE_ITEM" 'standalone merge keeps the tracker association for a fork'

"$RUNTIME" --state-dir "$MAIN/tmp" state post-pr-stop record --item "$LANE_ITEM" \
  --name merge-gates-unmet --gate merge --remaining merge --comment-file "$WT/tmp/seed-stop.md" > /dev/null
for pattern in 'ken-[0-9]+' 'issue-[0-9]+'; do
  CONTEXT="$(GH_ISSUE_PATTERN="$pattern" pr_context "$WT" true)" || fixture_failed fork-context
  assert_eq "$(jq -r '.ownership, .state_key' <<<"$CONTEXT" | paste -sd ' ' -)" \
    "foreign $FALLBACK_ITEM" "a same-name fork uses PR state under $pattern"
  rc=0
  GH_ISSUE_PATTERN="$pattern" closed_route "$WT" true > "$TMP_ROOT/fork.out" 2>&1 || rc=$?
  assert_eq "$rc $(origin_tip "$WT") $(state_of "$WT" /post_pr_stop/name)" \
    "3 $PR_HEAD \"merge-gates-unmet\"" "a closed fork leaves the lane stop and origin untouched under $pattern"
done
rc=0
closed_route "$WT" false other-branch > "$TMP_ROOT/other-branch.out" 2>&1 || rc=$?
assert_eq "$rc $(origin_tip "$WT") $(state_of "$WT" /post_pr_stop/name)" \
  "3 $PR_HEAD \"merge-gates-unmet\"" 'a closed PR on another branch cannot retire the lane'
rc=0
closed_route "$WT" null > "$TMP_ROOT/fork-unknown.out" 2>&1 || rc=$?
assert_eq "$rc $(origin_tip "$WT") $(state_of "$WT" /post_pr_stop/name)" \
  "2 $PR_HEAD \"merge-gates-unmet\"" 'an unknown fork flag cannot retire the lane'

echo '=== the lane requires a fresh closed result from its configured origin ==='
readiness="$(GH_ORIGIN_STATE=OPEN pr_context "$WT" false)" || fixture_failed open-origin
assert_eq "$(jq -r '.state, .repository' <<<"$readiness" | paste -sd ' ' -)" \
  'OPEN github.com/o/r' 'the configured origin reports the PR open'
assert_eq "$(GH_ORIGIN_STATE=OPEN pr_context "$WT" false "$LANE_ITEM" '' | jq -r '.state')" \
  CLOSED 'the alternate repository reports the same PR number closed'
rc=0
GH_ORIGIN_STATE=OPEN closed_route "$WT" false > "$TMP_ROOT/open-origin.out" 2>&1 || rc=$?
assert_eq "$rc $(origin_tip "$WT") $(state_of "$WT" /post_pr_stop/name)" \
  "2 $PR_HEAD \"merge-gates-unmet\"" 'the alternate closed result cannot retire the lane'

echo '=== the closed route pushes the branch before it records the lane stop ==='
HOOK="$(git -C "$WT" remote get-url origin)/hooks/pre-receive"
printf '#!/bin/sh\nexit 1\n' > "$HOOK"
chmod +x "$HOOK"
rc=0
closed_route "$WT" false > "$TMP_ROOT/refused.out" 2>&1 || rc=$?
assert_eq "$([[ $rc -ne 0 ]] && echo refused) $(origin_tip "$WT") $(state_of "$WT" /post_pr_stop/name)" \
  "refused $PR_HEAD \"merge-gates-unmet\"" 'while origin refuses the push the earlier stop stays in place'
rm -f -- "${HOOK:?}"
rc=0
closed_route "$WT" false > "$TMP_ROOT/route.out" 2>&1 || rc=$?
assert_eq "$rc $(origin_tip "$WT") $(state_of "$WT" /push_attempt/head)" \
  "0 $HEAD_SHA \"$HEAD_SHA\"" 'the route pushes the lane head origin lacked and records it'
assert_eq "$(state_of "$WT" /post_pr_stop | jq -r '.name, .gate' | paste -sd ' ' -)" \
  'pr-closed-unmerged merge' 'after the push the route records the closed stop'

echo '=== PR-number workflows read canonical GitHub keys ==='
for workflow in submit-pr ci-fix review-pr; do
  assert_eq "$(GH_ISSUE_PATTERN='issue-[0-9]+' pr_issue "$WT" "$REPO_ROOT/skills/orch/workflows/$workflow.md")" \
    "$LANE_ITEM" "$workflow reads the GitHub key in lowercase"
done

git -C "$WT" remote set-url origin https://code.example.test/o/r.git
assert_eq "$(GH_EXPECTED_HOST=code.example.test pr_context "$WT" false | jq -r '.ownership, .repository' | paste -sd ' ' -)" \
  'own code.example.test/o/r' 'the ownership read uses the configured Enterprise host'

echo
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
