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
# Inputs: skills/github/scripts/, skills/worktree/scripts/, skills/orch/workflows/submit-pr.md, skills/orch/workflows/ci-fix.md, skills/orch/workflows/review-pr.md, skills/orch/workflows/merge-pr-restack.md, skills/orch/references/publication.md, skills/orch/workflows/review-pr-comments.md, skills/orch/workflows/micro.md, skills/orch/references/merge-contracts.md
# The documents' fences run github's pr-merge, and the closed route's push
# runs the worktree package's push; the suite names neither file itself.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/git-env.sh"
TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$TEST_DIR/../../.." && pwd)"
MERGE_DOC="$REPO_ROOT/skills/orch/workflows/merge-pr.md"
ATTEMPT_DOC="$REPO_ROOT/skills/orch/references/merge-attempt.md"
RESTACK_DOC="$REPO_ROOT/skills/orch/workflows/merge-pr-restack.md"
CI_DOC="$REPO_ROOT/skills/orch/workflows/ci-fix.md"
# shellcheck source=lib/assertions.sh
source "$TEST_DIR/lib/assertions.sh"
TMP_ROOT="$(mktemp -d)" || { echo "merge-pr-closed-retirement: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "merge-pr-closed-retirement: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "merge-pr-closed-retirement: scratch=resolve-failed" >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT

RUNTIME="$REPO_ROOT/skills/orch/scripts/orch-runtime"
WORKTREE_CLI="$REPO_ROOT/skills/worktree/scripts/worktree"
PR=42
ITEM=issue-1
REPOSITORY=github.test/o/r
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

# GitHub reads log their actual destination. Only one PR can change its arm.
mkdir -p "$TMP_ROOT/bin"
cat > "$TMP_ROOT/bin/gh" <<'SH'
#!/usr/bin/env bash
set -eu
case "$*" in
  'api graphql '*mutation*)
    printf 'attempt %s/%s %s\n' "${GH_HOST:-}" "${GH_REPO:-}" "$*" >> "$GH_FIXTURE/attempts" ;;
esac
case "$*" in
  'pr list --repo github.test/o/r --state all --limit 100 --head issue-1 --json number,headRefName,isCrossRepository,state')
    if [[ "${LOOKUP_STATE:-}" == "" ]]; then
      printf '[]\n'
    else
      jq -cn --arg state "$LOOKUP_STATE" '[{number:42,headRefName:"issue-1",isCrossRepository:false,state:$state}]'
    fi ;;
  "pr view 42 --repo github.test/o/r --json number,url,id,state,headRefName,headRefOid,isCrossRepository,autoMergeRequest")
    if [[ "${REFRESH_FAILURE:-}" == 1 ]]; then
      printf 'HTTP 502 publication refresh fixture\n' >&2
      exit 1
    fi
    jq -cn --arg head "$PR_HEAD" --arg state "${FIXTURE_STATE:-CLOSED}" --argjson fork "${FIXTURE_FORK:-false}" \
      '{number:42,url:"https://github.test/o/r/pull/42",id:"PR_42",state:$state,headRefName:"issue-1",headRefOid:$head,isCrossRepository:$fork,autoMergeRequest:null}' ;;
  "pr view 42 --repo github.test/o/r --json id,headRefName,headRefOid,state")
    if [[ "${READINESS_FAILURE:-}" == identity ]]; then
      printf 'HTTP 502 identity fixture\n' >&2
      exit 1
    fi
    jq -cn --arg head "$PR_HEAD" --arg node "${READINESS_NODE:-PR_42}" --arg state "${FIXTURE_STATE:-CLOSED}" \
      '{id:$node,headRefName:"issue-1",headRefOid:$head,state:$state}' ;;
  "pr view 42 --repo o/r --json baseRefName --jq .baseRefName")
    [[ "$GH_HOST/$GH_REPO" == github.test/o/r ]]
    printf 'main\n' ;;
  'api repos/o/r/rules/branches/main --paginate '*)
    [[ "$GH_HOST/$GH_REPO" == github.test/o/r ]]
    printf 'ctx:CI\n' ;;
  'api repos/o/r/branches/main')
    [[ "$GH_HOST/$GH_REPO" == github.test/o/r ]]
    printf '{"protection":{"enabled":true}}\n' ;;
  'pr checks 42 --repo o/r --json name,state,bucket,link,startedAt,workflow')
    [[ "$GH_HOST/$GH_REPO" == github.test/o/r ]]
    printf '[{"name":"CI","state":"FAILURE","bucket":"fail","link":"https://github.test/o/r/actions/runs/314/job/4","startedAt":"2026-01-01T00:00:00Z","workflow":"CI"}]\n' ;;
  'run view 314 --repo o/r --log-failed')
    [[ "$GH_HOST/$GH_REPO" == github.test/o/r ]]
    printf 'network timeout\n' ;;
  'run rerun 314 --repo o/r --failed')
    printf 'rerun %s/%s %s\n' "$GH_HOST" "$GH_REPO" "$*" >> "$GH_FIXTURE/trace"
    [[ "$GH_HOST/$GH_REPO" == github.test/o/r ]] ;;
  'auth status'|'auth status '*)
    exit 0 ;;
  "pr view 42 --repo o/r --json headRefOid,baseRefName,state")
    [[ "$GH_HOST" == github.test ]]
    jq -cn --arg head "$PR_HEAD" '{headRefOid:$head,baseRefName:"main",state:"CLOSED"}' ;;
  "pr view 42 --json state,mergedAt")
    printf 'read %s/%s\n' "$GH_HOST" "$GH_REPO" >> "$GH_FIXTURE/trace"
    if [[ "${READINESS_FAILURE:-}" == lifecycle ]]; then
      printf 'HTTP 502 lifecycle fixture\n' >&2
      exit 1
    fi
    state=MERGED
    [[ "$GH_HOST/$GH_REPO" != github.test/o/r ]] || state="${FIXTURE_STATE:-CLOSED}"
    jq -cn --arg state "$state" '{state:$state,mergedAt:null}' ;;
  "pr view 42 --json headRefName --jq .headRefName")
    printf 'topic/ISSUE-1\n' ;;
  "api graphql --hostname github.test "*'-f owner=o -f repo=r -F number=42')
    if [[ "${ARM_READ_UNREADABLE:-}" == 1 ]]; then
      jq -cn '{errors:[{message:"arm temporarily unreadable"}]}'
      exit 0
    fi
    automatic=null queue=null
    [[ ! -e "$GH_FIXTURE/auto-42" ]] || automatic='{"enabledAt":"now"}'
    [[ ! -e "$GH_FIXTURE/queue-42" ]] || queue='{"position":1}'
    jq -cn --arg node "${ARM_NODE:-PR_42}" --arg head "$PR_HEAD" --arg state "${FIXTURE_STATE:-CLOSED}" \
      --argjson automatic "$automatic" --argjson queue "$queue" \
      '{data:{repository:{pullRequest:{id:$node,number:42,state:$state,headRefOid:$head,headRefName:"issue-1",autoMergeRequest:$automatic,mergeQueueEntry:$queue}}}}' ;;
  'api graphql -f query=mutation($id: ID!)'*'id=PR_42')
    [[ "$GH_HOST/$GH_REPO" == github.test/o/r ]]
    case "$*" in
      *disablePullRequestAutoMerge*)
        verb=disablePullRequestAutoMerge
        rm -f -- "${GH_FIXTURE:?}/auto-42" ;;
      *dequeuePullRequest*)
        verb=dequeuePullRequest
        [[ ! -e "$GH_FIXTURE/auto-42" ]]
        if [[ "${DEQUEUE_REFUSED:-}" == 1 ]]; then
          jq -cn '{errors:[{message:"dequeue refused"}]}'
          exit 0
        fi
        rm -f -- "${GH_FIXTURE:?}/queue-42" ;;
      *) exit 4 ;;
    esac
    printf 'mutate %s/%s PR_42 %s\n' "$GH_HOST" "$GH_REPO" "$verb" >> "$GH_FIXTURE/trace"
    jq -cn --arg verb "$verb" '{data:{($verb):{}}}' ;;
  'api --hostname github.test repos/o/r/compare/'*)
    printf '%s\n' "$4" ;;
  *) printf 'gh: no fixture answers: %s\n' "$*" >&2; exit 4 ;;
esac
SH
chmod +x "$TMP_ROOT/bin/gh"
REAL_GIT="$(command -v git)"
export REAL_GIT
cat > "$TMP_ROOT/bin/git" <<'SH'
#!/usr/bin/env bash
set -eu
if [[ "${FIXTURE_UNREAD_PUSH_SETTINGS:-0}" == 1 && " $* " == *' remote get-url --push --all origin '* ]]; then
  exit 128
fi
if [[ -n "${GH_FIXTURE:-}" ]]; then
  args=("$@")
  for ((i=0; i<$#; i++)); do
    case "${args[i]}" in
      push)
        printf '%s\n' "$*" >> "$GH_FIXTURE/push-attempts"
        if [[ "${FIXTURE_PUSH:-0}" == 1 ]]; then
          # Replace only the remote argument. Real Git applies the supplied
          # flags and refspec to the fixture repository.
          args[$#-2]="$GH_FIXTURE/lane/origin.git"
          if [[ "${FIXTURE_LOST_REPLY:-0}" == 1 ]]; then
            GIT_ALLOW_PROTOCOL=file "$REAL_GIT" "${args[@]}"
            printf 'fixture lost the reply after Git sent the ref\n' >&2
            exit 128
          fi
          GIT_ALLOW_PROTOCOL=file exec "$REAL_GIT" "${args[@]}"
        fi
        ;;
      ls-remote)
        if [[ " $* " == *' --refs '* ]]; then
          printf '%s\n' "$*" >> "$GH_FIXTURE/ref-reads"
          GIT_ALLOW_PROTOCOL=file exec "$REAL_GIT" ls-remote --refs "$GH_FIXTURE/lane/origin.git" "${args[$#-1]}"
        fi
        ;;
    esac
  done
fi
exec "$REAL_GIT" "$@"
SH
chmod +x "$TMP_ROOT/bin/git"
FIXTURE_PATH="$TMP_ROOT/bin:$PATH"

# lane — a main checkout, its origin, and the lane's linked worktree:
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
  ln -s "$REPO_ROOT/skills/worktree" "$main/.agents/skills/worktree"
  wt="$(cd "$main" && PATH="$FIXTURE_PATH" "$WORKTREE_CLI" create "$ITEM" | tail -n 1)" || return 1
  [[ -d "$wt" ]] || return 1
  ln -s "$main/.agents" "$wt/.agents"
  mkdir -p "$wt/tmp"
  printf 'feature\n' > "$wt/feature"
  git -C "$wt" add feature
  git -C "$wt" -c user.name=t -c user.email=t@example.com commit -q -m feature
  git -C "$wt" push -q origin "HEAD:refs/heads/$ITEM"
  printf 'fix\n' > "$wt/fix"
  git -C "$wt" add fix
  git -C "$wt" -c user.name=t -c user.email=t@example.com commit -q -m fix
  "$RUNTIME" --state-dir "$main/tmp" state init --item "$ITEM" --branch "$ITEM" --worktree "$wt" >/dev/null || return 1
  git -C "$main" remote set-url origin "https://$REPOSITORY.git"
  printf 'GH_REPO = "configured/r"\nGH_HOST = "configured.test"\n' >> "$main/kendex.settings.toml"
  printf '%s\n' "$wt"
}

# run_in WT BLOCK — BLOCK from the lane's worktree, as the lane runs it.
run_in() {
  (cd "$1" && env -u ORCH_PR_ORDER PATH="$FIXTURE_PATH" \
    GH_HOST=alternate.test GH_REPO=alternate/r GITHUB_REPOSITORY=other/r \
    GH_FIXTURE="$TMP_ROOT" PR_HEAD="${LIVE_PR_HEAD:-$PR_HEAD}" MERGE_ROOT="$MAIN" STATE_KEY="${FIXTURE_STATE_KEY:-$ITEM}" \
    PUBLICATION_REPOSITORY="$REPOSITORY" PUBLICATION_NUMBER="$PR" \
    PUBLICATION_PR_FILE="${BINDING_OVERRIDE:-$BINDING}" PUBLICATION_CHECKOUT="$WT" \
    LANE_ITEM="${FIXTURE_LANE_ITEM-$ITEM}" LANE_CHECKOUT="$WT" REMAINING=merge ITEM_DIR="$WT/tmp" \
    PRESERVE_REQUEST="$WT/tmp/preserve.json" WORKTREE_CLI="$WORKTREE_CLI" "$BASH" -c "set -u; $2")
}

# closed_route WT — the preserve-then-record command of
# skills/orch/workflows/merge-pr.md § Closed pull request, for the lane's own
# item.
closed_route() {
  local block request
  request="$(fence "$MERGE_DOC" 'publication:{repository,ref,head}')" || return 2
  PUSH_PRESERVE=true PUSH_CHECKOUT="$WT" run_in "$1" "$request" > "$WT/tmp/preserve.json" || return 2
  block="$(fence "$MERGE_DOC" 'post-pr-stop record --item "$STATE_KEY" --name pr-closed-unmerged')" || return 2
  FIXTURE_PUSH=1 run_in "$1" "$block"
}

# state_of WT POINTER — the item record's value at POINTER.
state_of() {
  local common
  common="$(git -C "$1" rev-parse --path-format=absolute --git-common-dir)" || return 1
  "$RUNTIME" --state-dir "${common%/.git}/tmp" state get --item "$ITEM" "$2" | jq -c '.result.value'
}

origin_tip() { # WT
  git -C "$TMP_ROOT/lane/origin.git" rev-parse --verify "refs/heads/$ITEM"
}

WT="$(lane)" || fixture_failed lane
MAIN="$TMP_ROOT/lane/main"
BINDING="$WT/tmp/publication.json"
HEAD_SHA="$(git -C "$WT" rev-parse HEAD)"
PR_HEAD="$(origin_tip)"

test_transport() {
  local rc=0 bound_push
  : > "$TMP_ROOT/push-attempts"
  git -C "$WT" config push.followTags true
  git -C "$WT" -c user.name=t -c user.email=t@example.com tag -a publication-fixture -m fixture
  bound_push='
    "$WORKTREE_CLI" push "$PUBLICATION_CHECKOUT" --no-rebase --record-attempt "$ITEM_DIR/transport.json" \
      --publication-target "$PUBLICATION_REPOSITORY" "refs/heads/$STATE_KEY" "$PR_HEAD"
  '
  FIXTURE_PUSH=1 run_in "$WT" "$bound_push" >"$TMP_ROOT/send.out" 2>"$TMP_ROOT/send.err" || rc=$?
  assert_eq "$rc $(git -C "$TMP_ROOT/lane/origin.git" rev-parse "refs/heads/$ITEM") $(git -C "$TMP_ROOT/lane/origin.git" tag)" \
    "0 $HEAD_SHA " 'guarded Git sends the exact branch and no annotated tag' "$TMP_ROOT/send.err"
  assert_file_contains "$TMP_ROOT/push-attempts" '--no-follow-tags --recurse-submodules=no' 'the single Git command disables tag and submodule expansion'
  assert_file_contains "$TMP_ROOT/push-attempts" " -- https://$REPOSITORY.git/kendex-worktree-push-" 'the push pins an endpoint and bypasses a second origin lookup'
  assert_eq "$(jq -r '[.phase,.publication,.ref,.head, (.repositories | length)] | join(" ")' "$WT/tmp/transport.json")" \
    "sending $REPOSITORY refs/heads/$ITEM $HEAD_SHA 0" 'the receipt records the repository and exact branch commit without endpoint spellings'
  git -C "$WT" remote set-url --push origin "https://github.test:8443/o/r.git"
  : > "$TMP_ROOT/push-attempts"
  rc=0
  FIXTURE_PUSH=1 run_in "$WT" "$bound_push" >/dev/null 2>"$TMP_ROOT/peer.err" || rc=$?
  assert_contains "$(cat "$TMP_ROOT/peer.err")" 'worktree-push-publication-target-unconfirmed:' 'the same hostname on a different port fails the publication guard'
  assert_eq "$rc $(wc -l < "$TMP_ROOT/push-attempts" | tr -d ' ')" '1 0' 'an unproved service receives no push'
  git -C "$WT" config --unset-all remote.origin.pushurl
  local remote="$TMP_ROOT/lane/origin.git" remote_only
  remote_only="$(git -C "$remote" -c user.name=t -c user.email=t@example.com commit-tree "$PR_HEAD^{tree}" -p "$PR_HEAD" -m remote-only)"
  git -C "$remote" update-ref "refs/heads/$ITEM" "$remote_only"
  rc=0
  FIXTURE_PUSH=1 LIVE_PR_HEAD="$remote_only" run_in "$WT" "$bound_push" >/dev/null 2>"$TMP_ROOT/ancestry.err" || rc=$?
  assert_eq "$rc $(wc -l < "$TMP_ROOT/push-attempts" | tr -d ' ')" '1 0' 'unavailable branch history refuses before sending'
  assert_file_contains "$TMP_ROOT/ancestry.err" 'worktree-push-publication-ancestry-unread:' 'unavailable branch history has a distinct diagnosis'
  git -C "$WT" config --unset-all push.followTags
  git -C "$WT" tag -d publication-fixture >/dev/null
  git -C "$TMP_ROOT/lane/origin.git" update-ref "refs/heads/$ITEM" "$PR_HEAD"
}

test_lost_publication() {
  local request command binding reply retry rc=0 received remote="$TMP_ROOT/lane/origin.git"
  binding="$WT/tmp/cross-transport.json"
  request="$WT/tmp/cross-transport-push.json"
  retry="$WT/tmp/cross-transport-retry.json"
  jq '.repository = "github.com/o/r"' "$BINDING" > "$binding"
  git -C "$MAIN" remote set-url origin https://github.com/o/r.git
  git -C "$MAIN" config extensions.worktreeConfig true
  git -C "$WT" config --worktree remote.origin.pushurl ssh://git@ssh.github.com:443/o/r.git
  command="$(fence "$MERGE_DOC" 'publication:{repository,ref,head}')" || fixture_failed cross-transport-fence
  PUSH_CHECKOUT="$WT" PUSH_ARGS='["--no-rebase"]' BINDING_OVERRIDE="$binding" \
    run_in "$WT" "$command" > "$request" || fixture_failed cross-transport-request
  reply="$(REQUEST="$request" FIXTURE_PUSH=1 FIXTURE_LOST_REPLY=1 KENDEX_GITHUB_GIT_HTTPS_FALLBACK=never \
    run_in "$WT" '.agents/skills/orch/scripts/orch-runtime op --item "$STATE_KEY" --request "$REQUEST"')" || rc=$?
  received="$(jq -r '.result.attempt | [.outcome,.publication,.ref,.commit] | join(" ")' <<<"$reply")"
  assert_eq "$rc $received $(origin_tip)" "75 unresolved github.com/o/r refs/heads/$ITEM $HEAD_SHA $HEAD_SHA" \
    'a lost SSH reply leaves the exact landed branch in an unresolved attempt'
  assert_file_contains "$TMP_ROOT/push-attempts" ' -- ssh://git@ssh.github.com:443/' 'the actual send uses the GitHub SSH endpoint on port 443'
  jq -ce --arg worktree "$WT" '.result.attempt | {op:"record-push",mode:"retry",worktree:$worktree,attempt_id:.id,ref}' \
    <<<"$reply" > "$retry" || fixture_failed cross-transport-retry
  git -C "$MAIN" remote set-url origin git@github.com:o/r.git
  git -C "$MAIN" config core.sshCommand 'ssh -oBatchMode=yes'
  rc=0
  reply="$(REQUEST="$retry" KENDEX_GITHUB_GIT_HTTPS_FALLBACK=never run_in "$MAIN"     '.agents/skills/orch/scripts/orch-runtime op --item "$STATE_KEY" --request "$REQUEST"')" || rc=$?
  assert_eq "$rc $(jq -r '.result.attempt.cause' <<<"$reply")" '75 publication-transport-refused'     'same-repository SSH policy refusal remains unresolved with its transport cause'
  git -C "$MAIN" config --unset-all core.sshCommand
  git -C "$MAIN" remote set-url origin https://github.com/o/r.git
  rc=0
  reply="$(REQUEST="$retry" FIXTURE_UNREAD_PUSH_SETTINGS=1 run_in "$MAIN"     '.agents/skills/orch/scripts/orch-runtime op --item "$STATE_KEY" --request "$REQUEST"')" || rc=$?
  assert_eq "$rc $(jq -r '.result.attempt.cause' <<<"$reply")" '75 publication-endpoint-unread'     'a failed effective endpoint read holds recovery with its read cause'
  git -C "$MAIN" update-ref "refs/remotes/origin/$ITEM" "$HEAD_SHA"
  git -C "$remote" update-ref refs/heads/other-publication "$HEAD_SHA"
  git -C "$remote" update-ref "refs/heads/$ITEM" "$PR_HEAD"
  rc=0
  reply="$(REQUEST="$retry" run_in "$MAIN" '.agents/skills/orch/scripts/orch-runtime op --item "$STATE_KEY" --request "$REQUEST"')" || rc=$?
  assert_eq "$rc $(jq -r '.result.attempt | [.outcome,.cause] | join(" ")' <<<"$reply")"     '75 unresolved remote-moved' 'a local tracking ref and a different remote branch cannot settle the moved publication'
  git -C "$remote" update-ref "refs/heads/$ITEM" "$HEAD_SHA"
  reply="$(REQUEST="$retry" run_in "$MAIN" '.agents/skills/orch/scripts/orch-runtime op --item "$STATE_KEY" --request "$REQUEST"')" ||
    fixture_failed cross-transport-recovery
  assert_eq "$(jq -r '.result.attempt | [.outcome,.publication,.ref,.commit] | join(" ")' <<<"$reply")" \
    "confirmed github.com/o/r refs/heads/$ITEM $HEAD_SHA" 'the common HTTPS route settles the same SSH attempt'
  assert_file_contains "$TMP_ROOT/ref-reads" ' -- https://github.com/o/r.git/kendex-worktree-push-' 'recovery reads through the common HTTPS endpoint'
  jq --arg head "$HEAD_SHA" '.head = $head' "$binding" > "$binding.next"
  PUSH_CHECKOUT="$WT" PUSH_ARGS='["--no-rebase","--set-upstream"]' BINDING_OVERRIDE="$binding.next" \
    run_in "$WT" "$command" > "$request" || fixture_failed managed-submit-request
  rc=0
  reply="$(REQUEST="$request" FIXTURE_PUSH=1 KENDEX_GITHUB_GIT_HTTPS_FALLBACK=never run_in "$WT" \
    '.agents/skills/orch/scripts/orch-runtime op --item "$STATE_KEY" --request "$REQUEST"')" || rc=$?
  assert_eq "$rc $(jq -r '.result.attempt.outcome' <<<"$reply")" '0 confirmed' \
    'submit sends the already published head using the binding returned by managed triage'
  git -C "$WT" config --worktree --unset-all remote.origin.pushurl
  git -C "$MAIN" remote set-url origin "https://$REPOSITORY.git"
  git -C "$TMP_ROOT/lane/origin.git" update-ref "refs/heads/$ITEM" "$PR_HEAD"
}

test_submit_refresh() {
  local rc=0 submit_refresh pr_read unarm pass OUT
  local prior="$WT/tmp/submit-bound.json" refresh="$WT/tmp/submit-refresh.json"
  "$RUNTIME" --state-dir "$MAIN/tmp" state post-pr-stop record --item "$ITEM" --name preserved-stop \
    --gate merge --remaining test --comment-file "$WT/tmp/preceding-stop.md" >/dev/null
  pr_read="$(fence "$MERGE_DOC" 'publication-pr-unconfirmed')" || fixture_failed submit-bind-fence
  submit_refresh="$(fence "$REPO_ROOT/skills/orch/workflows/submit-pr.md" 'publication-refresh-unconfirmed')" || fixture_failed submit-refresh-fence
  unarm="$(fence "$RESTACK_DOC" 'read_arm()')" || fixture_failed submit-unarm-fence
  FIXTURE_STATE=OPEN run_in "$WT" "$pr_read" > "$prior" || fixture_failed submit-bind
  touch "$TMP_ROOT/queue-42" "$TMP_ROOT/alternate-42"
  : > "$TMP_ROOT/attempts"
  BINDING_OVERRIDE="$prior" REFRESH_FAILURE=1 FIXTURE_STATE=OPEN PUBLICATION_REFRESH=1 \
    run_in "$WT" "$pr_read" >"$refresh" 2>"$TMP_ROOT/refresh.err" || rc=$?
  local clear
  clear="$(fence "$REPO_ROOT/skills/orch/workflows/review-pr-comments.md" 'TRIAGE_DRY_RUN:-0')" || fixture_failed managed-clear-fence
  TRIAGE_LIFECYCLE=managed ISSUE_ID="$ITEM" run_in "$WT" "$clear" || fixture_failed managed-clear
  assert_eq "$(state_of "$WT" /post_pr_stop | jq -r .name)" preserved-stop \
    'managed triage leaves the stop for its parent publication refresh'
  assert_eq "$rc" '1' 'submit publication refresh fails with HTTP 502'
  assert_file_contains "$TMP_ROOT/refresh.err" 'HTTP 502 publication refresh fixture' 'submit receives the refresh diagnostic'
  rc=0
  PUBLICATION_REFRESH_FILE="$refresh" SUBMIT_HEAD="$PR_HEAD" run_in "$WT" "$submit_refresh" \
    >"$TMP_ROOT/submit.out" 2>"$TMP_ROOT/submit.err" || rc=$?
  assert_eq "$rc $(state_of "$WT" /post_pr_stop | jq -r .name)" '1 preserved-stop' 'failed submit refresh retains the standing stop'
  # The failed-refresh hand-back uses unarm evidence alone and retries the
  # confirmed queue refusal once. The ordinary stop policy is not taken.
  for pass in first retry; do
    rc=0
    OUT="$(BINDING_OVERRIDE="$prior" FIXTURE_STATE=OPEN DEQUEUE_REFUSED=1 run_in "$WT" "$unarm" 2>/dev/null)" || rc=$?
    assert_eq "$rc $OUT $(state_of "$WT" /post_pr_stop | jq -r .name)" '1 queued preserved-stop' "submit $pass retains the stop after confirmed dequeue refusal"
  done
  assert_file_contains "$TMP_ROOT/attempts" 'attempt github.test/o/r' 'failed refresh attempts the bound dequeue'
  assert_eq "$(wc -l < "$TMP_ROOT/attempts" | tr -d ' ') $([[ -e "$TMP_ROOT/queue-42" && -e "$TMP_ROOT/alternate-42" ]] && echo retained)" \
    '2 retained' 'confirmed dequeue refusal leaves the alternate PR alone'
  FIXTURE_STATE=OPEN run_in "$WT" "$pr_read" > "$refresh" || fixture_failed submit-refresh-healthy
  PUBLICATION_REFRESH_FILE="$refresh" SUBMIT_HEAD="$PR_HEAD" run_in "$WT" "$submit_refresh" >/dev/null || fixture_failed submit-clear
  assert_eq "$(state_of "$WT" /post_pr_stop)" null 'a confirmed submit refresh clears the standing stop'
}

echo '=== ownership follows the numbered publication PR ==='
ORIGIN_READ="$(fence "$MERGE_DOC" 'kendex_github_origin_candidate')" || fixture_failed origin-fence
assert_eq "$(run_in "$WT" "$ORIGIN_READ")" "$REPOSITORY" 'publication uses the configured origin'
PR_READ="$(fence "$MERGE_DOC" 'publication-pr-unconfirmed')" || fixture_failed bind-fence
OWNERSHIP="$(fence "$MERGE_DOC" 'ownership=foreign')" || fixture_failed ownership-fence
run_in "$WT" "$PR_READ" > "$BINDING" || fixture_failed publication-bind
OUT="$(GH_ISSUE_PATTERN='KEN-[0-9]+' run_in "$WT" "$OWNERSHIP")" || fixture_failed owner-read
assert_eq "$(jq -r '[.ownership, .state_key] | join(" ")' <<<"$OUT")" \
  'own issue-1' 'the lane owns its closed PR even when the issue pattern misses the branch'
FORK_BINDING="$WT/tmp/fork.json"
FIXTURE_FORK=true run_in "$WT" "$PR_READ" > "$FORK_BINDING" || fixture_failed fork-bind
OUT="$(BINDING_OVERRIDE="$FORK_BINDING" GH_ISSUE_PATTERN='issue-[0-9]+' run_in "$WT" "$OWNERSHIP")" || fixture_failed fork-read
assert_eq "$(jq -r '[.ownership, .state_key] | join(" ")' <<<"$OUT")" \
  'foreign pr-42' 'a same-branch fork does not get the lane item key'

OUT="$(FIXTURE_LANE_ITEM= BINDING_OVERRIDE="$FORK_BINDING" GH_ISSUE_PATTERN='issue-[0-9]+' run_in "$WT" "$OWNERSHIP")" || fixture_failed standalone-fork-read
assert_eq "$(jq -r '[.ownership, .state_key] | join(" ")' <<<"$OUT")"   'foreign pr-42' 'standalone and batch fork candidates use a PR-scoped key'
FORK_STATE_KEY="$(jq -er '.state_key' <<<"$OUT")"

echo '=== readiness keeps the same repository and preserves the standing stop ==='
READINESS="$(fence "$MERGE_DOC" 'publication-readiness-unconfirmed')" || fixture_failed readiness-fence
"$RUNTIME" --state-dir "$MAIN/tmp" state post-pr-stop record --item "$ITEM" --name preserved-stop \
  --gate merge --remaining test --comment-file "$WT/tmp/preceding-stop.md" >/dev/null
rc=0
READINESS_NODE=PR_foreign CLEAR_READY_STOP=1 run_in "$WT" "$READINESS" >/dev/null 2>&1 || rc=$?
assert_eq "$([[ $rc != 0 ]] && printf refused) $(state_of "$WT" /post_pr_stop | jq -r .name)" \
  'refused preserved-stop' 'inconsistent readiness identity preserves the standing stop'
OUT="$(CLEAR_READY_STOP=1 run_in "$WT" "$READINESS" 2>/dev/null)" || fixture_failed readiness
assert_eq "$(jq -r .state <<<"$OUT") $(state_of "$WT" /post_pr_stop | jq -r .name)" \
  'CLOSED preserved-stop' 'readiness confirms closure while leaving the stop intact'
assert_eq "$(awk '/^read/ {print $2}' "$TMP_ROOT/trace")" \
  "$REPOSITORY"$'\n'"$REPOSITORY" 'readiness never checks the alternate repository'
OUT="$(FIXTURE_STATE=OPEN CLEAR_READY_STOP=1 READINESS_FAILURE=lifecycle run_in "$WT" "$READINESS" 2>/dev/null)" \
  || fixture_failed unreadable-readiness
assert_eq "$(jq -r '[.readable, .state, .issues[0]] | join(" ")' <<<"$OUT") $(state_of "$WT" /post_pr_stop | jq -r .name)" \
  'false OPEN gh_error: HTTP 502 lifecycle fixture preserved-stop' 'an unreadable check retains its cause and the standing stop'
OUT="$(FIXTURE_STATE=CLOSED CLEAR_READY_STOP=1 READINESS_FAILURE=identity run_in "$WT" "$READINESS" 2>/dev/null)" \
  || fixture_failed unreadable-readiness-identity
assert_eq "$(jq -r '[.readable, .identity_readable, .state, .issues[-1]] | join(" ")' <<<"$OUT") $(state_of "$WT" /post_pr_stop | jq -r .name)" \
  'false false UNKNOWN publication-identity-read-failed: HTTP 502 identity fixture preserved-stop' \
  'a failed identity re-read returns the safe stop route with the prior stop intact'

echo '=== standalone state and first-publication routes use the bound branch ==='
"$RUNTIME" --state-dir "$MAIN/tmp" state init --item "$FORK_STATE_KEY" --branch "$ITEM" >/dev/null || fixture_failed fork-state
FIXTURE_STATE_KEY="$FORK_STATE_KEY" BINDING_OVERRIDE="$FORK_BINDING" FIXTURE_STATE=OPEN CLEAR_READY_STOP=1 \
  run_in "$WT" "$READINESS" >/dev/null 2>&1 || fixture_failed fork-readiness-state
assert_eq "$(state_of "$WT" /post_pr_stop | jq -r .name)" preserved-stop \
  'standalone fork readiness leaves the owning lane stop intact'
FORK_STOP="$(fence "$REPO_ROOT/skills/orch/references/merge-contracts.md" 'post-pr-stop record --item [STATE_KEY]')" || fixture_failed fork-stop-fence
FORK_STOP="${FORK_STOP//\[STATE_KEY\]/\$STATE_KEY}"
FORK_STOP="${FORK_STOP//\[STOP_NAME\]/pr-closed-unmerged}"
FORK_STOP="${FORK_STOP//\[GATE\]/merge}"
FORK_STOP="${FORK_STOP//\[REMAINING\]/\$REMAINING}"
FORK_STOP="${FORK_STOP//\[ITEM_DIR\]/\$ITEM_DIR}"
FIXTURE_STATE_KEY="$FORK_STATE_KEY" BINDING_OVERRIDE="$FORK_BINDING"   run_in "$WT" "$FORK_STOP" >/dev/null || fixture_failed fork-stop
FORK_STOP_NAME="$("$RUNTIME" --state-dir "$MAIN/tmp" state get --item "$FORK_STATE_KEY" /post_pr_stop/name | jq -er '.result.value')"
assert_eq "$FORK_STOP_NAME $(state_of "$WT" /post_pr_stop | jq -r .name)" 'pr-closed-unmerged preserved-stop'   'a closed batch fork records its own stop and keeps the owning lane stop'
TRIAGE_DOC="$REPO_ROOT/skills/orch/workflows/review-pr-comments.md"
TRIAGE_TARGET="$(fence "$TRIAGE_DOC" triage-publication-checkout-mismatch)" || fixture_failed triage-target-fence
OTHER_WT="$TMP_ROOT/lane/other"
git -C "$MAIN" worktree add -q -b issue-2 "$OTHER_WT" HEAD
OTHER_BINDING="$WT/tmp/other-pr.json"
jq '.branch="issue-2" | .ref="refs/heads/issue-2"' "$BINDING" > "$OTHER_BINDING"
OUT="$(BINDING_OVERRIDE="$OTHER_BINDING" GH_ISSUE_PATTERN='issue-[0-9]+' run_in "$WT" "$TRIAGE_TARGET")" || fixture_failed triage-target
assert_eq "$(jq -r '[.issue_id,.branch,.worktree] | join(" ")' <<<"$OUT")" "issue-2 issue-2 $OTHER_WT" \
  'standalone triage takes the selected PR branch even when invoked in another worktree'
"$RUNTIME" --state-dir "$MAIN/tmp" state init --item issue-2 --branch "$ITEM" >/dev/null || fixture_failed wrong-item-state
rc=0
BINDING_OVERRIDE="$OTHER_BINDING" GH_ISSUE_PATTERN='issue-[0-9]+' run_in "$WT" "$TRIAGE_TARGET" \
  >/dev/null 2>"$TMP_ROOT/triage-state.err" || rc=$?
assert_eq "$rc" 1 'a mismatched state branch refuses before triage can mutate the item'
assert_file_contains "$TMP_ROOT/triage-state.err" 'triage-publication-state-mismatch' 'triage identifies the mismatched state'
DISCOVERY="$(fence "$MERGE_DOC" 'publication-pr-incomplete')" || fixture_failed discovery-fence
OUT="$(PUBLICATION_BRANCH="$ITEM" run_in "$WT" "$DISCOVERY")" || fixture_failed first-submit-lookup
assert_eq "$(jq -r .status <<<"$OUT")" no_pr 'first submit can establish no earlier publication'
OUT="$(LOOKUP_STATE=CLOSED PUBLICATION_BRANCH="$ITEM" run_in "$WT" "$DISCOVERY")" || fixture_failed closed-lookup
assert_eq "$(jq -r '.number' <<<"$OUT")" "$PR" 'a closed PR still binds the handoff or retirement send'
MICRO_REF="$(fence "$REPO_ROOT/skills/orch/workflows/micro.md" 'local_head=$(git -C "$MERGE_ROOT"')" || fixture_failed micro-ref-fence
micro_binding="$WT/tmp/micro-publication.json"
jq --arg head "$HEAD_SHA" '.head=$head' "$BINDING" > "$micro_binding"
rc=0
BINDING_OVERRIDE="$micro_binding" WT_PATH="$MAIN" PUSHED_HEAD="$HEAD_SHA" run_in "$MAIN" "$MICRO_REF" || rc=$?
assert_eq "$rc" 0 'directed micro proves its work ref with main restored to the base'
rc=0
BINDING_OVERRIDE="$micro_binding" WT_PATH="$MAIN" PUSHED_HEAD="$PR_HEAD" run_in "$MAIN" "$MICRO_REF" || rc=$?
assert_eq "$rc" 1 'directed micro refuses a binding for a different published commit'

echo '=== a transient CI rerun uses the shared publication binding ==='
PUBLICATION_DOC="$REPO_ROOT/skills/orch/references/publication.md"
RERUN_CI="$(fence "$PUBLICATION_DOC" 'ci-rerun "$number"')" || fixture_failed rerun-fence
OUT="$(run_in "$WT" "$RERUN_CI")" || fixture_failed rerun
assert_eq "$(awk '/^rerun/ {print $2, $5}' "$TMP_ROOT/trace")" \
  "$REPOSITORY 314" 'the shared rerun selects the bound repository and failed run'

echo '=== a detached worktree unarms only the confirmed PR ==='
UNARM="$(fence "$RESTACK_DOC" 'read_arm()')" || fixture_failed unarm-fence
OPEN_BINDING="$WT/tmp/open.json"
FIXTURE_STATE=OPEN run_in "$WT" "$PR_READ" > "$OPEN_BINDING" || fixture_failed open-bind
git -C "$WT" checkout -q --detach
OUT="$(BINDING_OVERRIDE="$OPEN_BINDING" run_in "$WT" "$OWNERSHIP")" || fixture_failed detached-owner
assert_eq "$(jq -r '.state_key' <<<"$OUT")" "$ITEM" 'the detached lane uses the branch in its workflow state'
touch "$TMP_ROOT/auto-42" "$TMP_ROOT/queue-42" "$TMP_ROOT/attempts"
rc=0
ARM_NODE=PR_foreign BINDING_OVERRIDE="$OPEN_BINDING" FIXTURE_STATE=OPEN \
  run_in "$WT" "$UNARM" >/dev/null 2>&1 || rc=$?
assert_eq "$rc $(awk 'END {print NR+0}' "$TMP_ROOT/attempts")" \
  '2 0' 'an unconfirmed arm target receives no mutation'
rc=0
BINDING_OVERRIDE="$OPEN_BINDING" FIXTURE_STATE=OPEN LIVE_PR_HEAD="$HEAD_SHA" run_in "$WT" "$UNARM" >/dev/null 2>&1 || rc=$?
assert_eq "$rc $(awk 'END {print NR+0}' "$TMP_ROOT/attempts")" \
  '3 0' 'a moved head on the same node needs a refresh before mutation'
REFRESHED="$WT/tmp/refreshed.json"
BINDING_OVERRIDE="$OPEN_BINDING" FIXTURE_STATE=OPEN LIVE_PR_HEAD="$HEAD_SHA" PUBLICATION_REFRESH=1 \
  run_in "$WT" "$PR_READ" > "$REFRESHED" || fixture_failed moved-head-refresh
OUT="$(BINDING_OVERRIDE="$REFRESHED" FIXTURE_STATE=OPEN LIVE_PR_HEAD="$HEAD_SHA" run_in "$WT" "$UNARM")" || fixture_failed unarm
assert_eq "$OUT" 'unarmed' 'detached HEAD does not stop unarm from confirming both removals'
assert_eq "$(awk '{print $2, $NF}' "$TMP_ROOT/attempts")" \
  "$REPOSITORY id=PR_42"$'\n'"$REPOSITORY id=PR_42" 'both attempted mutations name the bound host, repository and node'
assert_eq "$(awk '/^mutate/ {print $4}' "$TMP_ROOT/trace")" \
  $'disablePullRequestAutoMerge\ndequeuePullRequest' 'auto-merge is disabled before dequeuing'
git -C "$WT" checkout -q "$ITEM"
OUT="$(run_in "$WT" "$UNARM")" || fixture_failed closed-unarm
assert_eq "$OUT $(awk '/^mutate/ {count++} END {print count+0}' "$TMP_ROOT/trace")" \
  'unarmed 2' 'the closed stop sends no extra mutation'
touch "$TMP_ROOT/queue-42"
rc=0
OUT="$(BINDING_OVERRIDE="$REFRESHED" FIXTURE_STATE=OPEN LIVE_PR_HEAD="$HEAD_SHA" DEQUEUE_REFUSED=1 run_in "$WT" "$UNARM" 2>/dev/null)" || rc=$?
assert_eq "$rc $OUT" '1 queued' 'a refused dequeue leaves the final read queued'
rc=0
BINDING_OVERRIDE="$REFRESHED" FIXTURE_STATE=OPEN LIVE_PR_HEAD="$HEAD_SHA" ARM_READ_UNREADABLE=1 \
  run_in "$WT" "$UNARM" >/dev/null 2>&1 || rc=$?
assert_eq "$rc $(awk 'END {print NR+0}' "$TMP_ROOT/attempts")" \
  '4 3' 'an unreadable arm read needs a retry without an additional mutation'

echo '=== CI recovery requires a linked worktree on the published branch ==='
RECOVERY="$(fence "$CI_DOC" 'ci-fix: linked-worktree-required')" || fixture_failed ci-worktree-fence
WRONG="$TMP_ROOT/lane/wrong"
git -C "$MAIN" worktree add -q -b issue-1-retry "$WRONG" HEAD
for candidate in "$WRONG" "$WT"; do
  rc=0
  OUT="$(CI_CANDIDATE="$candidate" run_in "$WT" "$RECOVERY" 2>/dev/null)" || rc=$?
  case "$candidate" in
    "$WT") assert_eq "$rc $OUT" "0 $WT" 'the matching linked worktree is admitted' ;;
    "$WRONG") assert_eq "$rc $OUT" '1 ' 'a linked branch from the same issue is refused' ;;
  esac
done
git -C "$WT" checkout -q --detach
git -C "$MAIN" checkout -q "$ITEM"
rc=0
OUT="$(CI_CANDIDATE="$MAIN" run_in "$WT" "$RECOVERY" 2>/dev/null)" || rc=$?
assert_eq "$rc $OUT" '1 ' 'the main checkout is refused even on the published branch'
git -C "$MAIN" checkout -q main
git -C "$WT" checkout -q "$ITEM"

echo '=== restack checks the worktree the CLI will actually change ==='
FRESHNESS_DOC="$REPO_ROOT/skills/orch/workflows/dev-fix.md"
RESTACK_TARGET="$(fence "$FRESHNESS_DOC" 'restack-publication-worktree-mismatch')" || fixture_failed restack-target-fence
OUT="$(ISSUE_ID="$ITEM" WORKTREE_PATH="$WT" run_in "$MAIN" "$RESTACK_TARGET")" || fixture_failed restack-matching-target
assert_eq "$OUT" "$WT" 'restack admits the matching path and publication branch'
git -C "$WT" checkout -q --detach
git -C "$WRONG" checkout -q "$ITEM"
git -C "$WT" checkout -q issue-1-retry
rc=0
OUT="$(ISSUE_ID="$ITEM" WORKTREE_PATH="$WRONG" run_in "$MAIN" "$RESTACK_TARGET" 2>/dev/null)" || rc=$?
assert_eq "$rc $OUT" '1 ' 'the issue path on a different branch cannot restack the caller worktree'
git -C "$WT" checkout -q --detach
git -C "$WRONG" checkout -q issue-1-retry
git -C "$WT" checkout -q "$ITEM"
git -C "$WT" checkout -qb issue-1-temporary
rc=0
OUT="$(ISSUE_ID="$ITEM" WORKTREE_PATH="$WT" run_in "$MAIN" "$RESTACK_TARGET" 2>/dev/null)" || rc=$?
assert_eq "$rc $OUT" '1 ' 'restack refuses the correct path with a different branch'
git -C "$WT" checkout -q "$ITEM"

echo '=== publication checks effective push routing ==='
PUSH_TARGET="$(fence "$MERGE_DOC" 'worktree" push-destination')" || fixture_failed push-target-fence
PUSH_CHECKOUT="$WT" run_in "$WT" "$PUSH_TARGET" || fixture_failed push-target
test_transport
PUBLIC_GITHUB_BINDING="$WT/tmp/public-github.json"
jq '.repository = "github.com/o/r"' "$BINDING" > "$PUBLIC_GITHUB_BINDING"
git -C "$WT" remote set-url origin https://github.com/o/r.git
for route in 'git@github.com:o/r.git' 'ssh://git@ssh.github.com:443/o/r.git'; do
  git -C "$WT" remote set-url --push origin "$route"
  rc=0
  PUSH_CHECKOUT="$WT" BINDING_OVERRIDE="$PUBLIC_GITHUB_BINDING" KENDEX_GITHUB_GIT_HTTPS_FALLBACK=never \
    run_in "$WT" "$PUSH_TARGET" || rc=$?
  assert_eq "$rc" 0 "HTTPS and $route prove the same publication repository"
done
git -C "$WT" config --unset-all remote.origin.pushurl
git -C "$WT" remote set-url origin "https://$REPOSITORY.git"

COMPARE="$(fence "$CI_DOC" 'encoded_base=')" || fixture_failed compare-fence
OUT="$(BASE_REF='topic/$KEEP' GROUP_HEAD="$HEAD_SHA" MERGE_REPO_HOST=github.test MERGE_REPO_SLUG=o/r run_in "$WT" "$COMPARE")" \
  || fixture_failed literal-compare
assert_eq "$OUT" "repos/o/r/compare/topic%2F%24KEEP...$HEAD_SHA" 'the comparison encodes the literal base branch as data'

echo '=== the queue wait: armed_blocked, then the CI reread finds the PR closed ==='
REREAD="$(fence "$ATTEMPT_DOC" 'op: "verify-pr"')" || fixture_failed verify-pr-fence
REREAD="${REREAD//\[MAIN_REPO_ROOT\]\//}"
REREAD="${REREAD//\[OWNER\/REPO\]/o/r}"
REREAD="${REREAD//\[PR_NUMBER\]/$PR}"
REREAD="${REREAD//\[ITEM_DIR\]/$WT/tmp}"
REREAD="${REREAD//\[STATE_KEY\]/$ITEM}"
REREAD="${REREAD//\[MERGE_REPO_HOST\]/github.test}"
rc=0
OUT="$(run_in "$WT" "$REREAD" 2>/dev/null)" || rc=$?
assert_eq "$rc $(jq -r '.refusal.key' <<<"$OUT") $(jq -r '.refusal.fields[] | select(.[0] == "state") | .[1]' <<<"$OUT")" \
  '1 pr-not-open CLOSED' 'the reread refuses pr-not-open with state=CLOSED, which merge-contracts.md routes to the closed route'

echo '=== the exact-head merge command finds the PR closed ==='
ATTEMPT="$(fence "$ATTEMPT_DOC" 'pr-merge [PR_NUMBER] --expected-head [PREPARED_HEAD]')" || fixture_failed merge-fence
ATTEMPT="${ATTEMPT//\[MAIN_REPO_ROOT\]/$WT}"
ATTEMPT="${ATTEMPT//\[PR_NUMBER\]/$PR}"
ATTEMPT="${ATTEMPT//\[MERGE_REPO_HOST\]/github.test}"
ATTEMPT="${ATTEMPT//\[MERGE_REPO_SLUG\]/o/r}"
ATTEMPT="${ATTEMPT//\[PREPARED_HEAD\]/$HEAD_SHA}"
rc=0
run_in "$WT" "$ATTEMPT" > /dev/null 2> "$TMP_ROOT/merge.err" || rc=$?
# skills/orch/references/merge-attempt.md § Exit routing and the `--auto` arm
# of skills/orch/workflows/merge-pr.md key the closed route on this line of
# pr-merge's exit contract.
assert_eq "$rc $(grep -c -x -F -e "$CLOSED_LINE" "$TMP_ROOT/merge.err" || true)" '1 1' \
  'the exact-head merge exits 1 with the line merge-attempt.md routes to the closed route'

echo '=== the closed route pushes the branch before it records the stop ==='
HOOK="$TMP_ROOT/lane/origin.git/hooks/pre-receive"
printf '#!/bin/sh\nexit 1\n' > "$HOOK"
chmod +x "$HOOK"
rc=0
GH_ISSUE_PATTERN='KEN-[0-9]+' closed_route "$WT" > "$TMP_ROOT/refused.out" 2>&1 || rc=$?
assert_eq "$([[ $rc -ne 0 ]] && echo refused) $(origin_tip) $(state_of "$WT" /post_pr_stop | jq -r .name)" \
  "refused $PR_HEAD preserved-stop" 'while origin refuses the push the preceding stop stays intact'
rm -f -- "${HOOK:?}"
rc=0
GH_ISSUE_PATTERN='KEN-[0-9]+' closed_route "$WT" > "$TMP_ROOT/route.out" 2>&1 || rc=$?
assert_eq "$rc $(origin_tip) $(state_of "$WT" /push_attempt/head)" \
  "0 $HEAD_SHA \"$HEAD_SHA\"" 'the route pushes the lane head origin lacked and records it'
assert_eq "$(state_of "$WT" /post_pr_stop | jq -r '.name, .gate' | paste -sd ' ' -)" \
  'pr-closed-unmerged merge' 'after the push the route records the closed stop'

echo '=== a lost SSH send is recovered through the common HTTPS route ==='
git -C "$TMP_ROOT/lane/origin.git" update-ref "refs/heads/$ITEM" "$PR_HEAD"
test_lost_publication

echo '=== submit refresh retains the standing stop on refused dequeue ==='
test_submit_refresh

echo '=== PR-number workflows read lowercase GitHub issue keys ==='
lookup="$(fence "$REPO_ROOT/skills/orch/workflows/submit-pr.md" 'pr-issue --branch-name')" || fixture_failed submit-lookup-fence
OUT="$(PR_BRANCH=issue-1 GH_ISSUE_PATTERN='issue-[0-9]+' run_in "$WT" "$lookup")" || fixture_failed submit-lookup
assert_eq "$OUT" 'issue-1' 'submit extracts the lowercase issue from the bound branch'
lookup="$(fence "$REPO_ROOT/skills/orch/workflows/review-pr.md" 'pr-issue [PR_NUMBER] --format=text')" || fixture_failed review-lookup-fence
lookup="${lookup//\[PR_NUMBER\]/$PR}"
OUT="$(GH_ISSUE_PATTERN='issue-[0-9]+' run_in "$WT" "$lookup")" || fixture_failed review-lookup
assert_eq "$OUT" 'issue-1' 'review reads the lowercase GitHub issue key'

lookup="$(fence "$CI_DOC" 'pr-issue --branch-name')" || fixture_failed ci-lookup-fence
OUT="$(GH_ISSUE_PATTERN='issue-[0-9]+' run_in "$WT" "$lookup")" || fixture_failed ci-lookup
assert_eq "$OUT" 'issue-1' 'standalone CI extracts the issue from the bound branch'
rc=0
BINDING_OVERRIDE="$FORK_BINDING" GH_ISSUE_PATTERN='issue-[0-9]+' run_in "$WT" "$lookup" \
  >/dev/null 2>"$TMP_ROOT/ci-fork.err" || rc=$?
assert_eq "$rc" 1 'a fork cannot select a standalone CI recovery item'
assert_file_contains "$TMP_ROOT/ci-fork.err" 'ci-fix: publication-fork-refused' 'CI refuses the fork before resolving a worktree'


echo
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
