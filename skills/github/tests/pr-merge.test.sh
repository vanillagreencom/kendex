#!/usr/bin/env bash
# pr-merge: the --check readiness JSON and its stderr verdict, whose review
# threads are read by check-review-replies alone, the terminal states (a merged or closed PR short-circuits
# every mode, before and after a state lookup that failed once), the guarded
# mutation and its post-call outcomes, the --auto arm's approval gate, the
# retired override flags, the retired merge settings no mode reads, the
# immediate merge's route past a merge queue: --admin where the queue is all
# it would skip and the PR is not queue-only, the queue otherwise, the
# queue-only class read off harness-ci's classifier for the pull request's
# range; and the arm at creation, which arms nothing where that route reads
# admin. The row format and the world words are
# lib/pr-merge-world.sh's.
set -euo pipefail

# shellcheck source=lib/pr-merge-world.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib/pr-merge-world.sh"

# Inject GitHub's queue visibility delay at the API boundary. The shared
# stub still supplies and records every response. Inject the retry clock so
# these rows prove state handling without waiting on real time.
mv "$TMPDIR/bin/gh" "$TMPDIR/bin/gh-response"
cat >"$TMPDIR/bin/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
case "$*" in
    "api graphql"*mergeQueueEntry*)
        if [[ -n "${STUB_QUEUE_VISIBLE_AFTER:-}" ]]; then
            reads=$(awk '/mergeQueueEntry/ { n++ } END { print n+0 }' "$STUB_CALL_LOG")
            if [[ "$reads" -lt "$STUB_QUEUE_VISIBLE_AFTER" ]]; then
                export STUB_POST_IN_QUEUE=false STUB_POST_QUEUE_ENTRY_JSON=null
            fi
        fi
        ;;
esac
exec "${0%/*}/gh-response" "$@"
EOF
command -v sleep >"$TMPDIR/bin/real-sleep"
cat >"$TMPDIR/bin/sleep" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
[[ "$*" != 1 ]] || exit 0
exec "$(cat "${0%/*}/real-sleep")" "$@"
EOF
chmod +x "$TMPDIR/bin/gh" "$TMPDIR/bin/sleep"

# The old-call control waits for a later jq call to prove gh closed the
# request reader. Its marker keeps stderr inside the assertion's lifetime.
native_merge_contract() {
  local WORKFLOW_CHECK="view:state,view:mergeable,checks,view:head,view:reviews"
  command -v jq >"$TMPDIR/bin/real-jq"
  cat >"$TMPDIR/bin/jq" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
real_jq=$(cat "${0%/*}/real-jq")
if [[ -n "${STUB_JQ_REQUEST_MARKER:-}" ]]; then
    if [[ "${1:-}" == -cn && "${2:-}" == --argjson && "${3:-}" == ids ]]; then
        if [[ "${STUB_JQ_REQUEST_ASYNC:-false}" == true ]]; then
            while [[ ! -f "$STUB_JQ_REQUEST_MARKER.released" ]]; do sleep 0.01; done
        fi
        rc=0
        # jq must report EPIPE instead of dying on SIGPIPE on this platform.
        (trap '' PIPE; sleep 0.1; exec "$real_jq" "$@") || rc=$?
        : >"$STUB_JQ_REQUEST_MARKER.done"
        exit "$rc"
    fi
    if [[ -f "$STUB_JQ_REQUEST_MARKER.waiting" ]]; then
        : >"$STUB_JQ_REQUEST_MARKER.released"
        while [[ ! -f "$STUB_JQ_REQUEST_MARKER.done" ]]; do sleep 0.01; done
        rm -f -- "$STUB_JQ_REQUEST_MARKER.waiting" "$STUB_JQ_REQUEST_MARKER.done" "$STUB_JQ_REQUEST_MARKER.released"
    fi
fi
exec "$real_jq" "$@"
EOF
  chmod +x "$TMPDIR/bin/jq"
  mutant_copy workflow-request-pipe '                if ! request=$(jq -cn --argjson ids "$nodes" '\''{query: "query($ids:[ID!]!) { nodes(ids:$ids) { ... on CheckSuite { id databaseId workflowRun { databaseId runAttempt file { path repositoryName repositoryFileUrl viewerCanReadRepository } } } } }", variables:{ids:$ids}}'\'') \' '                if ! files=$(gh api graphql --input <(STUB_JQ_REQUEST_ASYNC=true jq -cn --argjson ids "$nodes" '\''{query: "query($ids:[ID!]!) { nodes(ids:$ids) { ... on CheckSuite { id databaseId workflowRun { databaseId runAttempt file { path repositoryName repositoryFileUrl viewerCanReadRepository } } } } }", variables:{ids:$ids}}'\'') 2>/dev/null) \' lib/ci-run-correlation.sh >/dev/null
  run_table "the native closed request pipe" "\
source metadata that cannot be read refuses|checks:workflow-green workflow:source-unreadable env:STUB_JQ_REQUEST_MARKER=$TMPDIR/workflow-request|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>|check-mutant:workflow-request-pipe
"
  assert_contains "$(cat "$TMPDIR/stderr")" 'jq: error: writing output failed: Broken pipe' 'the old request writer fails on the closed gh input'
}
if [[ "${1-}" == --native ]]; then
  native_merge_contract
  printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
  [[ "$FAIL" -eq 0 ]]
  exit
fi

required_merge_contract() {
  local cases case_json label rules branch checks verdict expected result merge
  cases=$(required_merge_cases | jq -ce '.[]') || return 1
  while IFS= read -r case_json; do
    label=$(jq -er '.name' <<<"$case_json")
    rules=$(jq -c 'if has("rules") then .rules else [] end' <<<"$case_json")
    branch=$(jq -c '.branch' <<<"$case_json")
    checks=$(jq -ce '.checks | map({name: .[0], state: (.[1] | ascii_upcase),
      bucket: (.[1] | if . == "in_progress" then "pending" elif . == "failure" then "fail" else error("unknown check state") end)})' <<<"$case_json")
    verdict=$(jq -er '.expected' <<<"$case_json")
    merge=$(jq -r '.merge // false' <<<"$case_json")
    case "$verdict" in
      pass|none) expected='[true,[]]' ;;
      pending|unreadable) expected='[false,["ci_pending"]]' ;;
      fail) expected='[false,["ci_failed"]]' ;;
      *) return 1 ;;
    esac
    build checks-exit:8 review:none post:MERGED merge-commit:merged-oid
    W_ENV+=("STUB_CHECKS=$checks" "STUB_GATE_RULES=$rules" "STUB_CLASSIC_JSON=$branch")
    [[ "$rules" != null ]] || W_ENV+=(STUB_RULES_EXIT=1)
    [[ "$branch" != null ]] || W_ENV+=(STUB_BRANCH_EXIT=1)
    result=$(run check)
    assert_contains "$result" 'rc=0 out=' "$label returns readiness JSON"
    assert_eq "$(jq -c '[.can_merge, [.issues[] | split(":")[0]]]' <"$TMPDIR/stdout")" \
      "$expected" "$label readiness"
    if [[ "$merge" == true ]]; then
      result=$(run immediate)
      assert_contains "$result" 'rc=0 out=' "$label merges"
      assert_contains "$result" 'merge:squash,graphql:queue' "$label reaches the merge mutation"
    fi
  done <<<"$cases"
}

if [[ "${1-}" != --consumer-notice ]]; then
  required_merge_contract
fi
if [[ "${1-}" == --required-set ]]; then
  printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
  [[ "$FAIL" -eq 0 ]]
  exit
fi

# Drive the production router with both sets of arguments. Keep this fixture
# on the same gh stub and mutation trace as the other merge cases.
consumer_notice_contract() {
  local PR_MERGE="$TMPDIR/notice-router"
  printf '%s\n' '#!/usr/bin/env bash' 'exec "$STUB_GITHUB_ROUTER" pr-merge "$@"' >"$PR_MERGE"
  chmod +x "$PR_MERGE"

  local hyprtrade=vanillagreencom/hyprtrade other=example/other
  local notice="- Consumer notice for $hyprtrade: after the refresh that carries this change, a lane publishes a selector-declaring change only on the worker's admitted result for the exact tree. It no longer publishes on a CI-only pending row. A pull request whose round has no such result takes the validation-only publication round before its push, and a micro item escapes to the next tier. You do: nothing; the refresh installs the reader and the workflow text together. Notice not sent yet."
  local receipt="- Consumer notice receipt for $hyprtrade: recipient=$hyprtrade id=1796976200-123-2345 at=2026-12-11T08:03:20Z"
  local fallback="- Consumer notice receipt for $hyprtrade: recipient=jarvis id=1796976260-123-2346 at=2026-12-11T08:04:20Z"
  local callers='## Callers'
  local none='Consumer notice: none needed.'
  printf '%s\n' '## Summary' '- Update the merge command.' >"$TMPDIR/no-callers"
  printf '%s\n' "$callers" '' '## Test Plan' "$none" >"$TMPDIR/empty-callers"
  printf '%s\n' "$callers" '- The search found no consumer notice declarations.' "$none" >"$TMPDIR/no-notice"
  printf '%s\n' "$callers" "- $none No caller breaks, and consumers need no action." >"$TMPDIR/legacy-no-notice"
  printf '%s\n' "$callers" "$notice" >"$TMPDIR/unsent"
  local pre_notice="- Consumer notice for $hyprtrade: action-before-merge=yes Upgrade the reader first."
  local post_notice="- Consumer notice for $hyprtrade: action-before-merge=no Refresh after merge."
  printf '%s\n' "$callers" "$pre_notice" >"$TMPDIR/pre-unsent"
  printf '%s\n' "$callers" "$post_notice" >"$TMPDIR/post-unsent"
  printf '%s\n' "$callers" "$post_notice" "- Consumer notice for $other: action-before-merge=yes Upgrade first." >"$TMPDIR/mixed-unsent"
  printf '%s\n' "$callers" "$post_notice" "$pre_notice" >"$TMPDIR/conflicting"
  printf '%s\n' "$callers" "${post_notice/action-before-merge=no/action-before-merge=unknown}" >"$TMPDIR/unknown-timing"
  printf '%s\n' "$callers" "- Consumer notice for $hyprtrade: action-before-merge=no" >"$TMPDIR/empty-post"
  printf '%s\n' "$callers" \
    '- Consumer notice to Fleet:' \
    "  - Sent: not yet. The kendex overseer relays it to Fleet's overseer before this is armed." >"$TMPDIR/legacy-unsent"
  printf '%s\n' "$callers" "$none" "$notice" >"$TMPDIR/none-and-unsent"
  printf '%s\n' "$callers" "$notice" "$receipt" >"$TMPDIR/delivered"
  printf '%s\n' "$callers" "$notice" "- Consumer notice for $other: Consumer change." "$receipt" >"$TMPDIR/one-of-two"
  printf '%s\n' "$callers" "$notice" "- Consumer notice for $other: Consumer change." "$fallback" >"$TMPDIR/one-of-two-jarvis"
  printf '%s\n' "$callers" "$notice" '## Test Plan' "$receipt" >"$TMPDIR/wrong-section"
  printf '%s\n' "$callers" "$notice" "${receipt/recipient=$hyprtrade/recipient=$other}" >"$TMPDIR/wrong-recipient"
  printf '%s\n' "$callers" "$notice" "${receipt/id=1796976200-123-2345/id=pending}" >"$TMPDIR/bad-id"
  printf '%s\n' "$callers" "$notice" "${receipt/2026-12-11T08:03:20Z/2026-12-11}" >"$TMPDIR/bad-time"
  printf '%s\n' "$callers" "$notice" "${receipt/08:03:20Z/08:03:21Z}" >"$TMPDIR/time-mismatch"
  printf '%s\n' "$callers" "$notice" "$receipt reader=offline" >"$TMPDIR/offline"
  printf '%s\n' "$callers" "$notice" "$fallback reader=offline" >"$TMPDIR/jarvis-offline"
  printf '%s\n' "$callers" "$notice" "$receipt reader=offline" "$fallback" >"$TMPDIR/fallback"
  jq -cn --arg head "$RANGE_HEAD" '{headRefOid:$head,body:null}' >"$TMPDIR/snapshot-no-body"
  printf '%s\n' '{"headRefOid":null,"body":null}' >"$TMPDIR/snapshot-no-head-or-body"

  local label fixture argv rc err call_trace result world
  local missing='pr-merge: consumer-notice-receipt-missing pr=123'
  local missing_hyprtrade="$missing consumer=$hyprtrade recipient=$hyprtrade"
  local format="pr-merge: consumer-notice-format pr=123 expected=$none or - Consumer notice for OWNER/REPO: NOTICE"
  local direct="--expected-head+$RANGE_HEAD"
  local queue="--auto+--queue+$direct"
  local done='MERGED PR #123'
  local merged="$PRE,merge:squash,graphql:queue"
  local queued='QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note'
  while IFS='|' read -r label fixture argv rc err call_trace; do
    world=post:MERGED
    if [[ "$argv" == "$queue" ]]; then world=post-queue; fi
    build checks:ci-required "head:$RANGE_HEAD" "$world" merge-commit:merged-oid
    if [[ "$fixture" == snapshot-* ]]; then W_ENV+=("STUB_PR_SNAPSHOT_FILE=$TMPDIR/$fixture"); fi
    result=$(STUB_GITHUB_ROUTER="$GITHUB" STUB_PR_BODY_FILE="$TMPDIR/$fixture" run "with:$argv")
    assert_eq "$result" "rc=$rc out=- err=$err calls=$call_trace auth=<unset>" "$label"
  done <<EOF
an unsent consumer notice from the incident blocks the direct attempt|unsent|$direct|1|$missing_hyprtrade|$PRE
an unsent consumer notice from the incident blocks the explicit queue arm|unsent|$queue|1|$missing_hyprtrade|$PRE
a consumer that must act first blocks the direct attempt|pre-unsent|$direct|1|$missing_hyprtrade|$PRE
a consumer that must act first blocks the explicit queue arm|pre-unsent|$queue|1|$missing_hyprtrade|$PRE
a final notice is sent after the direct merge|post-unsent|$direct|0|$done|$merged
a final notice needs no receipt at explicit queue arm|post-unsent|$queue|75|$queued|$PRE,merge:squash:auto,graphql:queue
a deferred notice leaves the required pre-merge recipient outstanding|mixed-unsent|$direct|1|$missing consumer=$other recipient=$other|$PRE
a deferred declaration cannot suppress another required notice for the same consumer|conflicting|$direct|1|$missing_hyprtrade|$PRE
an unknown timing field keeps the receipt required|unknown-timing|$direct|1|$missing_hyprtrade|$PRE
a deferred declaration without notice text keeps the receipt required|empty-post|$direct|1|$missing_hyprtrade|$PRE
the unsent Fleet notice from kendex#8040 blocks the direct attempt|legacy-unsent|$direct|1|$format|$PRE
the unsent Fleet notice from kendex#8040 blocks the explicit queue arm|legacy-unsent|$queue|1|$format|$PRE
a body without Callers reaches the merge call|no-callers|$direct|0|$done|$merged
an empty Callers section needs a declaration|empty-callers|$direct|1|$format|$PRE
the canonical no-notice declaration reaches the merge call|no-notice|$direct|0|$done|$merged
the historical no-notice declaration from kendex#7892 reaches the merge call|legacy-no-notice|$direct|0|$done|$merged
the no-notice declaration leaves a named consumer awaiting its receipt|none-and-unsent|$direct|1|$missing_hyprtrade|$PRE
a confirmed receipt lets the exact-head merge proceed|delivered|$direct|0|$done|$merged
a confirmed receipt lets the explicit queue arm proceed|delivered|$queue|75|$queued|$PRE,merge:squash:auto,graphql:queue
one recipient's receipt leaves the other recipient outstanding|one-of-two|$direct|1|$missing consumer=$other recipient=$other|$PRE
a Jarvis-only receipt for one consumer leaves the other consumer outstanding|one-of-two-jarvis|$direct|1|$missing consumer=$other recipient=$other|$PRE
a receipt after the next section cannot satisfy the notice|wrong-section|$direct|1|$missing_hyprtrade|$PRE
a receipt to another consumer cannot satisfy the notice|wrong-recipient|$direct|1|$missing_hyprtrade|$PRE
a placeholder message ID cannot satisfy the notice|bad-id|$direct|1|$missing_hyprtrade|$PRE
an incomplete receipt timestamp cannot satisfy the notice|bad-time|$direct|1|$missing_hyprtrade|$PRE
a timestamp for a different message cannot satisfy the notice|time-mismatch|$direct|1|$missing_hyprtrade|$PRE
an offline consumer receipt leaves Jarvis delivery outstanding|offline|$direct|1|$missing consumer=$hyprtrade recipient=jarvis|$PRE
an offline Jarvis-only receipt leaves Jarvis delivery outstanding|jarvis-offline|$direct|1|$missing consumer=$hyprtrade recipient=jarvis|$PRE
the recorded Jarvis delivery satisfies the consumer notice|fallback|$direct|0|$done|$merged
a failed guarded snapshot read refuses at the head lookup|failed-snapshot|$direct|1|BLOCKED PR #123|$PRE
an unreadable live body with a guarded head blocks the merge|snapshot-no-body|$direct|1|pr-merge: consumer-notice-body-unreadable pr=123|$PRE
an unreadable head comes before an unreadable body|snapshot-no-head-or-body|$direct|1|BLOCKED PR #123|$PRE
EOF

  printf '%s\n' "$callers" "$post_notice" "$receipt" >"$TMPDIR/post-direct"
  printf '%s\n' "$callers" "$post_notice" "$receipt reader=offline" >"$TMPDIR/post-offline"
  printf '%s\n' "$callers" "$post_notice" "$receipt reader=offline" "$fallback" >"$TMPDIR/post-fallback"
  printf '%s\n' "$callers" "$post_notice" "$receipt reader=offline" "$fallback reader=offline" >"$TMPDIR/post-fallback-offline"
  local retry_receipt="- Consumer notice receipt for $hyprtrade: recipient=$hyprtrade id=1796976261-123-2347 at=2026-12-11T08:04:21Z"
  printf '%s\n' "$callers" "$post_notice" "$fallback reader=offline" "$retry_receipt" >"$TMPDIR/post-direct-retry"
  printf '%s\n' "$callers" "$post_notice" "$fallback reader=offline" "$receipt" >"$TMPDIR/post-direct-retry-early"
  printf '%s\n' "$callers" "$post_notice" "$fallback" "- Consumer notice for $other: action-before-merge=no Refresh after merge." >"$TMPDIR/post-two"
  local merged_at=2026-12-11T08:03:20Z
  local script="${GITHUB%/*}/commands/pr-merge.sh"
  while IFS='|' read -r label fixture timestamp rc err; do
    jq -cn --rawfile body "$TMPDIR/$fixture" --arg at "$timestamp" '{body:$body,merged_at:$at}' >"$TMPDIR/post-snapshot"
    result=0
    "$script" 123 --check-consumer-notices <"$TMPDIR/post-snapshot" >"$TMPDIR/post-out" 2>"$TMPDIR/post-err" || result=$?
    assert_eq "$result|$(cat "$TMPDIR/post-err")|$(cat "$TMPDIR/post-out")" "$rc|$err|" "$label"
  done <<EOF
deferred receipt outstanding after merge|post-unsent|$merged_at|1|$missing_hyprtrade
pre-merge declaration takes priority for the same consumer|conflicting|$merged_at|0|
receipt at merge time completes delivery|post-direct|$merged_at|0|
receipt before merge is insufficient|post-direct|2026-12-11T08:03:21Z|1|$missing_hyprtrade
offline append still owes Jarvis|post-offline|$merged_at|1|$missing consumer=$hyprtrade recipient=jarvis
both confirmed fallback receipts complete delivery|post-fallback|$merged_at|0|
offline Jarvis receipt still owes fallback|post-fallback-offline|$merged_at|1|$missing consumer=$hyprtrade recipient=jarvis
confirmed direct receipt completes retry after offline Jarvis|post-direct-retry|$merged_at|0|
earlier direct receipt leaves offline Jarvis fallback outstanding|post-direct-retry-early|2026-12-11T08:03:21Z|1|$missing consumer=$hyprtrade recipient=jarvis
another deferred destination remains outstanding|post-two|$merged_at|1|$missing consumer=$other recipient=$other
unreadable merge time refuses|post-direct|unknown|1|pr-merge: consumer-notice-body-unreadable pr=123
EOF
}

consumer_notice_contract
if [[ "${1-}" == --consumer-notice ]]; then
  printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
  [[ "$FAIL" -eq 0 ]]
  exit
fi

# ci-classify-refusal and orch merge-pr consume the unknown: issue prefix.
# The cause field distinguishes GitHub's UNKNOWN answer from an unreadable read.
printf '\n \t\ngh: Server Error (HTTP 502)\nsecond diagnostic\n' >"$TMPDIR/mergeable.err"
UNKNOWN_OPEN="state=OPEN mergeable=UNKNOWN at=-"
READ_FAILED="unknown: cause=read-failed gh: Server Error (HTTP 502); retry, or arm with --auto"
run_table "the mergeable read" "\
a failed mergeable read keeps its first nonblank stderr line|checks:ci-required env:STUB_MERGEABLE_EXIT=1 env:STUB_MERGEABLE_STDERR_FILE=$TMPDIR/mergeable.err|check|0|merge=false transient=true $UNKNOWN_OPEN runs=- issues=[$READ_FAILED] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
a failed mergeable read refuses the immediate merge with no mutation|checks:ci-required env:STUB_MERGEABLE_EXIT=1 env:STUB_MERGEABLE_STDERR_FILE=$TMPDIR/mergeable.err|immediate|1|-|BLOCKED PR #123;unknown: cause=read-failed|calls=$CHECK,graphql:queue auth=<unset>
a real UNKNOWN answer names computing|checks:ci-required env:STUB_MERGEABLE=UNKNOWN|check|0|merge=false transient=true $UNKNOWN_OPEN runs=- issues=[unknown: cause=computing GitHub still computing mergeable status; retry, or arm with --auto] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
a silent mergeable failure names gh and its exit code|checks:ci-required env:STUB_MERGEABLE_EXIT=4|check|0|merge=false transient=true $UNKNOWN_OPEN runs=- issues=[unknown: cause=read-failed gh pr view exited 4 with no diagnostic; retry, or arm with --auto] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
an invalid successful mergeable answer is an unreadable read|checks:ci-required env:STUB_MERGEABLE=null|check|0|merge=false transient=true $UNKNOWN_OPEN runs=- issues=[unknown: cause=read-failed gh pr view returned invalid mergeable answer 'null'; retry, or arm with --auto] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
"

# orch merge-pr consumes exit 75 and the queued line to keep the active entry.
COMPUTING_REFUSAL='BLOCKED PR #123;unknown: cause=computing'
QUEUED_UNKNOWN='QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note'
run_table "unknown mergeability on a queued PR" "\
a queued computing PR keeps its entry without a mutation|checks:ci-required post-queue env:STUB_MERGEABLE=UNKNOWN|immediate|75|-|$QUEUED_UNKNOWN|calls=$CHECK,graphql:queue auth=<unset>
a queued PR keeps its entry when the mergeable read fails|checks:ci-required post-queue env:STUB_MERGEABLE_EXIT=1 env:STUB_MERGEABLE_STDERR_FILE=$TMPDIR/mergeable.err|immediate|75|-|$QUEUED_UNKNOWN|calls=$CHECK,graphql:queue auth=<unset>
a queue entry alone proves enrollment while computing|checks:ci-required post-entry env:STUB_MERGEABLE=UNKNOWN|immediate|75|-|$QUEUED_UNKNOWN|calls=$CHECK,graphql:queue auth=<unset>
a matching expected head keeps its queue entry|checks:ci-required post-queue head:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa env:STUB_MERGEABLE=UNKNOWN|with:--expected-head+aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa|75|-|$QUEUED_UNKNOWN|calls=$CHECK,graphql:queue auth=<unset>
a different expected head stays blocked|checks:ci-required post-queue head:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa env:STUB_MERGEABLE=UNKNOWN|with:--expected-head+bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb|1|-|$COMPUTING_REFUSAL|calls=$CHECK,graphql:queue auth=<unset>
an unqueued computing PR stays blocked|checks:ci-required env:STUB_MERGEABLE=UNKNOWN|immediate|1|-|$COMPUTING_REFUSAL|calls=$CHECK,graphql:queue auth=<unset>
a queued conflict stays blocked without a queue read|checks:ci-required post-queue env:STUB_MERGEABLE=CONFLICTING|immediate|1|-|BLOCKED PR #123;conflicts:|calls=$CHECK auth=<unset>
computing plus changes requested stays blocked without a queue read|checks:ci-required post-queue review:CHANGES_REQUESTED env:STUB_MERGEABLE=UNKNOWN|immediate|1|-|BLOCKED PR #123;unknown: cause=computing;changes_requested:|calls=$CHECK auth=<unset>
a failed queue read cannot prove enrollment|checks:ci-required post-queue graphql:fail env:STUB_MERGEABLE=UNKNOWN|immediate|1|-|$COMPUTING_REFUSAL|calls=$CHECK,graphql:queue,view:post auth=<unset>
both snapshot reads failing cannot prove enrollment|checks:ci-required post-queue graphql:fail post-view-fail env:STUB_MERGEABLE=UNKNOWN|immediate|1|-|$COMPUTING_REFUSAL|calls=$CHECK,graphql:queue,view:post auth=<unset>
a closed snapshot cannot keep a queue entry|checks:ci-required post-queue post:CLOSED env:STUB_MERGEABLE=UNKNOWN|immediate|1|-|$COMPUTING_REFUSAL|calls=$CHECK,graphql:queue auth=<unset>
"

# gh 2.105.0's `gh pr view` opens this block on stderr on a successful read.
printf 'hint: if you need to wait for this pull request to be reviewed, merged, or closed\n' >"$TMPDIR/review-hint.err"
run_table "the readiness check" "\
pending checks block, transiently, one issue naming each|checks:pending2 checks-exit:8|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Cross-Platform (PENDING), Linux Integration (IN_PROGRESS)] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
a failed check blocks permanently|checks:failed|check|0|merge=false transient=false $OPEN runs=- issues=[ci_failed: Lint (FAILURE)] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
a red check the base branch does not require blocks nothing and is named as a warning|checks:optional-red required:Lint|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[ci_optional_failed: CodeQL (FAILURE)] $KEYS|mergeable;head-run: none|calls=$CHECK auth=<unset>
a red required context still blocks|checks:optional-red required:CodeQL|check|0|merge=false transient=false $OPEN runs=- issues=[ci_failed: CodeQL (FAILURE)] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
a classic protection context supplies the required set too|checks:optional-red classic:Lint|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[ci_optional_failed: CodeQL (FAILURE)] $KEYS|mergeable;head-run: none|calls=$CHECK auth=<unset>
the legacy classic contexts array supplies it as well as checks[]|checks:optional-red classic-contexts:Lint|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[ci_optional_failed: CodeQL (FAILURE)] $KEYS|mergeable;head-run: none|calls=$CHECK auth=<unset>
a ruleset rule that gates on no check keeps the required set readable|checks:optional-red rule-type:pull_request|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[ci_optional_failed: CodeQL (FAILURE)] $KEYS|mergeable;head-run: none|calls=$CHECK auth=<unset>
an unknown rule type keeps the all-check fallback|checks:optional-red rule-type:future_check_gate|check|0|merge=false transient=false $OPEN runs=- issues=[ci_failed: CodeQL (FAILURE)] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
a Copilot review rule demands a review, not a check, so the required set stands|checks:optional-red rule-type:copilot_code_review|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[ci_optional_failed: CodeQL (FAILURE)] $KEYS|mergeable;head-run: none|calls=$CHECK auth=<unset>
a ruleset read that errors discards the contexts classic protection did supply|checks:optional-red classic:Lint rules:fail|check|0|merge=false transient=false $OPEN runs=- issues=[ci_failed: CodeQL (FAILURE)] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
a branch-protection read that errors discards the contexts the ruleset did supply|checks:optional-red required:Lint branch:fail|check|0|merge=false transient=false $OPEN runs=- issues=[ci_failed: CodeQL (FAILURE)] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
a required context that registered no check is pending, never a pass|checks:unregistered required:Lint|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Lint (missing)] warnings=[ci_optional_failed: CodeQL (FAILURE)] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
an empty rollup with a required context is pending, not unconfigured|checks:none required:Lint|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Lint (missing)] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
an empty rollup on a base that requires nothing stays unconfigured|checks:none repo:no-rule|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[ci_unconfigured: No status checks configured] $KEYS|mergeable;head-run: none|calls=$CHECK auth=<unset>
an optional check still running blocks nothing either|checks:optional-pending checks-exit:8 required:Lint|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$CHECK auth=<unset>
a branch answer carrying no protection object is unreadable, so every check counts|checks:optional-red required:Lint repo:no-protection|check|0|merge=false transient=false $OPEN runs=- issues=[ci_failed: CodeQL (FAILURE)] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
pending and failed together are not transient, both named|checks:mixed checks-exit:8|check|0|merge=false transient=false $OPEN runs=- issues=[ci_pending: Unit Tests (IN_PROGRESS);ci_failed: Lint (FAILURE)] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
success and skipped checks merge with no issue|checks:pass-skip|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$CHECK auth=<unset>
a superseded run's cancelled jobs are not failures: only the current run's pending check blocks, transiently|checks:superseded-pending checks-exit:8|check|0|merge=false transient=true $OPEN runs=29099680623 issues=[ci_pending: Changes (IN_PROGRESS)] warnings=[] $KEYS|blocked;head-run: 29099680623|calls=$CHECK auth=<unset>
a job the current run re-created and passed is not blocked by the old run's cancelled copy|checks:superseded-replaced|check|0|merge=true transient=false $OPEN runs=29099680623 issues=[] warnings=[] $KEYS|mergeable;head-run: 29099680623|calls=$CHECK auth=<unset>
the current run's own cancellation is a failure|checks:current-cancel checks-exit:8|check|0|merge=false transient=false $OPEN runs=29099680623 issues=[ci_failed: Integration (CANCELLED)] warnings=[] $KEYS|blocked;head-run: 29099680623|calls=$CHECK auth=<unset>
a clean run: the verdict is mergeable and head-run names the scoped run|checks:clean-run|check|0|merge=true transient=false $OPEN runs=29099680623 issues=[] warnings=[] $KEYS|mergeable;head-run: 29099680623|calls=$CHECK auth=<unset>
a commit status with no workflow supplies its own run id|checks:status-only checks-exit:8|check|0|merge=false transient=true $OPEN runs=29099700000 issues=[ci_pending: CI Required (PENDING)] warnings=[] $KEYS|blocked;head-run: 29099700000|calls=$CHECK auth=<unset>
a changes-requested reviewDecision blocks permanently|checks:ci-required review:CHANGES_REQUESTED|check|0|merge=false transient=false $OPEN runs=- issues=[changes_requested: Reviewer requested changes] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
a changes-requested latest review blocks when the decision does not say so|checks:ci-required review:REVIEW_REQUIRED review-latest:CHANGES_REQUESTED|check|0|merge=false transient=false $OPEN runs=- issues=[changes_requested: Reviewer requested changes] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
a PR with no approval is named not_approved, a warning that blocks nothing here|checks:ci-required review:REVIEW_REQUIRED|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[not_approved: Review status is 'REVIEW_REQUIRED'] $KEYS|mergeable;head-run: none|calls=$CHECK auth=<unset>
an approving latest review clears not_approved where the decision is empty|checks:ci-required review:none review-latest:APPROVED|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$CHECK auth=<unset>
a review read whose gh writes a hint to stderr on success still reads the review|checks:ci-required env:STUB_REVIEW_STDERR_FILE=$TMPDIR/review-hint.err|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$CHECK auth=<unset>
a native-approved PR whose decline names no mechanism is blocked by the live reply check|checks:ci-required replies:unreasoned|check|0|merge=false transient=false $OPEN runs=- issues=[review_replies: unreasoned-decline count=1] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
two failing reply rules join into one issue, each rule line kept|checks:ci-required replies:two|check|0|merge=false transient=false $OPEN runs=- issues=[review_replies: untracked-claim count=1; unreasoned-decline count=1] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
a reply check that cannot read the threads blocks, naming its refusal|checks:ci-required replies:fail|check|0|merge=false transient=false $OPEN runs=- issues=[review_replies_unread: check-review-replies: read-failed pr=123] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
a merged PR reports its state and timestamp, no issues, no check fetched|state:MERGED merged-at|check|0|merge=false transient=false state=MERGED mergeable=UNKNOWN at=2026-08-15T09:41:12Z runs=- issues=[] warnings=[] $KEYS|merged;head-run: none|calls=view:state auth=<unset>
a closed PR reports its state, no issues|state:CLOSED|check|0|merge=false transient=false state=CLOSED mergeable=UNKNOWN at=- runs=- issues=[] warnings=[] $KEYS|closed;head-run: none|calls=view:state auth=<unset>
a missing PR is not_found|pr:missing|check|0|merge=false transient=false state=UNKNOWN mergeable=UNKNOWN at=- runs=- issues=[not_found: PR #123 not found] warnings=[] $KEYS|blocked;head-run: none|calls=view:state auth=<unset>
GitHub's own missing-PR wording is not_found too|state-err:graphql-notfound|check|0|merge=false transient=false state=UNKNOWN mergeable=UNKNOWN at=- runs=- issues=[not_found: PR #123 not found] warnings=[] $KEYS|blocked;head-run: none|calls=view:state auth=<unset>
an auth failure is gh_error with its diagnostic, never not_found|state-err:401|check|0|merge=false transient=false state=UNKNOWN mergeable=UNKNOWN at=- runs=- issues=[gh_error: gh: Bad credentials (HTTP 401)] warnings=[] $KEYS|blocked;head-run: none|calls=view:state auth=<unset>
a rate limit keeps its diagnostic|state-err:ratelimit|check|0|merge=false transient=false state=UNKNOWN mergeable=UNKNOWN at=- runs=- issues=[gh_error: API rate limit exceeded for user ID 1.] warnings=[] $KEYS|blocked;head-run: none|calls=view:state auth=<unset>
a silent failure names gh and its exit code|state-err:silent4|check|0|merge=false transient=false state=UNKNOWN mergeable=UNKNOWN at=- runs=- issues=[gh_error: gh pr view exited 4 with no diagnostic] warnings=[] $KEYS|blocked;head-run: none|calls=view:state auth=<unset>
"

# Required workflow names come from its head run's check suite, not its file
# name or display name. An unfinished run has only partial job evidence.
WORKFLOW_CHECK="view:state,view:mergeable,checks,view:head,view:reviews"
run_table "required workflows" "\
a required-workflows rule with unreadable parameters refuses|checks:workflow-green rule-type:workflows|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$CHECK auth=<unset>
a required workflow adds its checks while red CodeQL stays optional|checks:workflow-optional-red workflow:matched|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[ci_optional_failed: CodeQL (FAILURE)] $KEYS|mergeable;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
an unfinished matched workflow with successful registered jobs holds the required workflow|checks:workflow-optional-red workflow:in-progress|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
later run and check pages supply required workflow evidence|checks:workflow-optional-red workflow:paged|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[ci_optional_failed: CodeQL (FAILURE)] $KEYS|mergeable;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
the required workflow own red check blocks|checks:workflow-required-red workflow:matched|check|0|merge=false transient=false $OPEN runs=- issues=[ci_failed: Request review (FAILURE)] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a required workflow job absent from the rollup stays pending|checks:optional-red workflow:matched|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Request review (missing)] warnings=[ci_optional_failed: CodeQL (FAILURE)] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a failed workflow-run read refuses the merge|checks:workflow-optional-red workflow:runs-fail|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a failed workflow check-suite read refuses the merge|checks:workflow-optional-red workflow:checks-fail|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a required workflow without a head run holds the required workflow|checks:workflow-optional-red workflow:missing|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a second required workflow without a head run holds the required workflow|checks:workflow-optional-red workflow:second-missing|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
an incomplete run collection refuses the merge|checks:workflow-optional-red workflow:partial-runs|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
an incomplete check collection refuses the merge|checks:workflow-optional-red workflow:partial-checks|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
another workflow path supplies no required workflow evidence|checks:workflow-optional-red workflow:wrong-path|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
another head supplies no required workflow evidence|checks:workflow-optional-red workflow:wrong-head|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
another execution repository supplies no required workflow evidence|checks:workflow-optional-red workflow:wrong-repository|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
an empty workflow check suite holds the required workflow|checks:workflow-green workflow:empty-checks|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a source workflow executes in the consumer repository while CodeQL is pending|checks:workflow-optional-pending checks-exit:8 workflow:cross-repository|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a source workflow executes in the consumer repository while CodeQL is queued|checks:workflow-optional-queued checks-exit:8 workflow:cross-repository|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
an unnameable rule cannot hide an active required workflow|checks:workflow-green workflow:unnameable-active|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
unreadable classic protection cannot hide unreadable required workflow evidence|checks:workflow-green workflow:runs-fail branch:fail|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
an unnameable rule retains all-check fallback after required work passes|checks:workflow-optional-pending workflow:unnameable-completed|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: CodeQL (IN_PROGRESS)] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
an active required workflow holds even when all visible jobs are green|checks:workflow-green workflow:in-progress|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a pending required job holds the merge|checks:workflow-required-pending checks-exit:8 workflow:in-progress|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
unreadable required run evidence refuses with every visible job green|checks:workflow-green workflow:runs-fail|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a completed run without a conclusion refuses green jobs|checks:workflow-green workflow:unreadable-result|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a failed required workflow holds green jobs|checks:workflow-green workflow:failed|check|0|merge=false transient=false $OPEN runs=- issues=[ci_failed: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a newer successful run replaces a failed required run|checks:workflow-green workflow:newer-success|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
an older active run cannot hold its completed replacement|checks:workflow-green workflow:older-active|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a successful rerun under an older ID replaces a failed newer run|checks:workflow-green workflow:rerun-success|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
an older failed run finishing later cannot replace the newer successful run|checks:workflow-green workflow:older-finished-late|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a missing source file refuses|checks:workflow-green workflow:source-null|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a same-path local run cannot prove either source definition|checks:workflow-green workflow:source-repository-collision|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
an unreadable documented source lookup refuses|checks:workflow-green workflow:source-lookup-unreadable|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a source name with the wrong repository ID cannot prove the rule|checks:workflow-green workflow:source-id-mismatch|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a proven pin cannot satisfy another pin in the same source|checks:workflow-green workflow:source-pin-collision|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a different source ref cannot prove the required revision|checks:workflow-green workflow:source-ref-collision|check|0|merge=false transient=true $OPEN runs=- issues=[ci_pending: Required workflow] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a pinned source definition passes in its consumer|checks:workflow-green workflow:source-pinned|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
two distinct refs at the same source pin lack unambiguous proof|checks:workflow-green workflow:source-same-pin-refs|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
older runs cannot supply the missing ref identity at the same pin|checks:workflow-green workflow:source-same-pin-ref-runs|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
identical definitions share their proved execution|checks:workflow-green workflow:source-duplicate|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a source ref URL proves its configured ref|checks:workflow-green workflow:source-ref|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
an unreadable source revision refuses|checks:workflow-green workflow:source-revision-unreadable|check|0|merge=false transient=true $OPEN runs=- issues=[ci_fetch_failed: Required workflow evidence unavailable] warnings=[] $KEYS|blocked;head-run: none|calls=$WORKFLOW_CHECK auth=<unset>
a failed optional job with a required job name stays optional|checks:workflow-same-failure workflow:same-name|check|0|merge=true transient=false $OPEN runs=500,600 issues=[] warnings=[ci_optional_failed: Request review (FAILURE)] $KEYS|mergeable;head-run: 500,600|calls=$WORKFLOW_CHECK auth=<unset>
a pending optional job with a required job name stays optional|checks:workflow-same-pending checks-exit:8 workflow:same-name|check|0|merge=true transient=false $OPEN runs=500,600 issues=[] warnings=[] $KEYS|mergeable;head-run: 500,600|calls=$WORKFLOW_CHECK auth=<unset>
a queued optional job with a required job name stays optional|checks:workflow-same-queued checks-exit:8 workflow:same-name|check|0|merge=true transient=false $OPEN runs=500,600 issues=[] warnings=[] $KEYS|mergeable;head-run: 500,600|calls=$WORKFLOW_CHECK auth=<unset>
"
native_merge_contract

# orch merge-pr consumes the outcome and exit code to keep the arm active.
echo '=== post-call queue visibility ==='
while IFS='|' read -r label world expected_rc expected_outcome; do
  # shellcheck disable=SC2086
  build $world
  result="$(run auto)"
  outcome="$(sed -n '/^QUEUED IN MERGE QUEUE /p; /^BLOCKED /p' "$TMPDIR/stderr")"
  assert_eq "${result%% out=*} $outcome" "rc=$expected_rc $expected_outcome" "$label"
done <<'EOF'
a delayed queue entry keeps the arm|checks:ci-required post-entry env:STUB_QUEUE_VISIBLE_AFTER=1|75|QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED
an entry visible on the first read keeps the arm|checks:ci-required post-entry|75|QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED
EOF

WORKFLOW_HEAD=737bce791577e140436490e0fed5751bb5144a61
run_table "required workflows at the exact merge head" "\
optional pending CodeQL permits the exact-head merge|head:$WORKFLOW_HEAD checks:workflow-optional-pending checks-exit:8 workflow:cross-repository post:MERGED merge-commit:merged-oid|with:--expected-head+$WORKFLOW_HEAD+--keep-branch|0|-|MERGED PR #123|calls=$WORKFLOW_CHECK,view:head,merge:squash,graphql:queue auth=<unset>
optional queued CodeQL permits the exact-head merge|head:$WORKFLOW_HEAD checks:workflow-optional-queued checks-exit:8 workflow:cross-repository post:MERGED merge-commit:merged-oid|with:--expected-head+$WORKFLOW_HEAD+--keep-branch|0|-|MERGED PR #123|calls=$WORKFLOW_CHECK,view:head,merge:squash,graphql:queue auth=<unset>
an unfinished required run holds the exact-head merge with green jobs|head:$WORKFLOW_HEAD checks:workflow-green workflow:in-progress|with:--expected-head+$WORKFLOW_HEAD+--keep-branch|1|-|BLOCKED PR #123;ci_pending:|calls=$WORKFLOW_CHECK auth=<unset>
unreadable required run evidence refuses the exact-head merge with green jobs|head:$WORKFLOW_HEAD checks:workflow-green workflow:runs-fail|with:--expected-head+$WORKFLOW_HEAD+--keep-branch|1|-|BLOCKED PR #123;ci_fetch_failed:|calls=$WORKFLOW_CHECK auth=<unset>
"

# GitHub's approval cannot read what a review reply says, so the readiness
# check runs check-review-replies live.
run_table "the merge path" "\
a failed check without --auto is blocked|checks:failed|immediate|1|-|BLOCKED PR #123;ci_failed:|calls=$CHECK auth=<unset>
a native-approved PR with a bad disposition is not merged|checks:ci-required replies:unreasoned post:MERGED merge-commit:merged-oid|immediate|1|-|BLOCKED PR #123;review_replies:|calls=$CHECK auth=<unset>
a red optional check does not stop the merge, and is named on the way|checks:optional-red required:Lint post:MERGED merge-commit:merged-oid|immediate|0|-|warning ci_optional_failed:;MERGED PR #123|calls=$PRE,merge:squash,graphql:queue auth=<unset>
the router promotes the bot token for the mutation and the snapshot|checks:ci-required require-token post:MERGED merge-commit:merged-oid env:GH_BOT_TOKEN=ghp_test_token|router:--squash|0|-|MERGED PR #123|calls=user,$PRE,user,merge:squash,graphql:queue auth=ghp_test_token
a prepared head that drifted fails before arming|checks:ci-required head:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa|expected:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb|1|-|BLOCKED PR #123|calls=$PRE auth=<unset>
an active queue entry after --auto is success-pending, exit 75, volatile|checks:ci-required head:28132e9b990a595417f79f4e213b4e984bf676fd post-entry require-token env:GH_BOT_TOKEN=ghp_test_token|auto|75|-|QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note|calls=$PRE,user,merge:squash:auto,graphql:queue auth=<unset>+ghp_test_token
--auto refuses where auto-merge is off: nothing mutated|checks:ci-required repo:no-auto|auto|1|-|arm: no-merge-gate=allow_auto_merge repo=owner/repo|calls=$PRE auth=<unset>
the refusal is the first stderr line, ahead of the checks' warnings|checks:none repo:no-auto|auto|1|-|arm: no-merge-gate=allow_auto_merge repo=owner/repo|calls=$PRE auth=<unset>
a base branch with slashes is URL-encoded in the gate reads and arms|checks:ci-required post-auto base:release/foo/bar|auto|75|-|AUTO-MERGE ENABLED PR #123;volatile-note|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
classic auto-merge is success-pending, exit 75, volatile|checks:ci-required post-auto|auto|75|-|AUTO-MERGE ENABLED PR #123;volatile-note|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
an immediate merge whose snapshot is MERGED exits 0|checks:ci-required post:MERGED merge-commit:merged-oid|auto|0|-|MERGED PR #123|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
OPEN, unqueued and unarmed after a zero exit is blocked|checks:ci-required|auto|1|-|BLOCKED PR #123|calls=$PRE,merge:squash:auto,graphql:queue,graphql:queue,graphql:queue auth=<unset>
a snapshot on a newer head fails closed|checks:ci-required head:guarded-head post-head:newer-unreviewed-head post-queue|auto|1|-|BLOCKED PR #123|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
a merge whose both post-merge reads fail is blocked, never a success|checks:ci-required merge-commit:merged-oid graphql:fail post-view-fail|immediate|1|-|BLOCKED PR #123|calls=$PRE,merge:squash,graphql:queue,view:post,graphql:queue,view:post,graphql:queue,view:post auth=<unset>
the REST fallback keeps classic auto-merge when the queue query fails|checks:ci-required graphql:fail post-auto|auto|75|-|AUTO-MERGE ENABLED PR #123;volatile-note|calls=$PRE,merge:squash:auto,graphql:queue,view:post auth=<unset>
a second --auto on a queued PR: gh's already-queued failure, the snapshot's entry wins|checks:ci-required head:already-queued-head merge-fail:already-queued post-queue|auto|75|-|QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
a genuine merge failure with no proof stays blocked|checks:ci-required merge-fail:policy|auto|1|-|BLOCKED PR #123|calls=$PRE,merge:squash:auto,graphql:queue,graphql:queue,graphql:queue auth=<unset>
a failed CLI is still a success when the exact-head snapshot is MERGED|checks:ci-required merge-fail:transport post:MERGED merge-commit:merged-oid|immediate|0|-|MERGED PR #123|calls=$PRE,merge:squash,graphql:queue auth=<unset>
"

# The --auto arm's gate. GitHub merges an armed PR the moment its required
# checks pass unless a ruleset requires an approval, on that approval past
# open threads unless one requires thread resolution, and on an approval of
# an earlier head unless one dismisses stale approvals on push, so the arm is
# made only where the base's pull_request rules, one or several, meet every
# row of merge_gate_gap's rule shape. --auto defers every readiness blocker
# to that gate but the reply check's, which no GitHub rule holds.

ARMED="AUTO-MERGE ENABLED PR #123;volatile-note|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>"
NO_APPROVAL="arm: no-merge-gate=required_approval repo=owner/repo|calls=$PRE auth=<unset>"
NO_THREADS="arm: no-merge-gate=required_thread_resolution repo=owner/repo|calls=$PRE auth=<unset>"
NO_STALE="arm: no-merge-gate=dismiss_stale_reviews repo=owner/repo|calls=$PRE auth=<unset>"
UNVERIFIED="arm: no-merge-gate=unverified repo=owner/repo|calls=$PRE auth=<unset>"
mutant_copy rest-auto '    allow=$(with_token "$token" kendex_github_auto_merge_allowed) || allow=""' '    allow=$(with_token "$token" gh api '\''repos/{owner}/{repo}'\'' --jq '\''.allow_auto_merge'\'' 2>/dev/null) || allow=""' >/dev/null
run_table "the approval gate" "\
a REST response missing auto-merge still reaches the ruleset gate|checks:ci-required repo:pushless queue:SQUASH approvals:0/true/true|auto|1|-|merge-route: queue cause=queue-ruleset-mixed ruleset=null rule=pull_request;$NO_APPROVAL|mutant:rest-auto:--auto+--keep-branch
a REST response missing auto-merge arms with GraphQL true|checks:ci-required repo:pushless queue:SQUASH post-auto|auto|75|-|merge-route: queue cause=queue-ruleset-mixed ruleset=null rule=required_status_checks;$ARMED
GraphQL false refuses even when REST would allow auto-merge|checks:ci-required env:STUB_AUTO_MERGE_JSON=false|auto|1|-|arm: no-merge-gate=allow_auto_merge repo=owner/repo|calls=$PRE auth=<unset>
a failed GraphQL setting read refuses|checks:ci-required env:STUB_AUTO_MERGE_EXIT=1|auto|1|-|$UNVERIFIED
a null GraphQL setting refuses|checks:ci-required env:STUB_AUTO_MERGE_JSON=null|auto|1|-|$UNVERIFIED
a string true GraphQL setting refuses|checks:ci-required env:STUB_AUTO_MERGE_JSON=\"true\"|auto|1|-|$UNVERIFIED
a base requiring 1 approval, thread resolution and stale dismissal arms|checks:ci-required post-auto approvals:1/true/true|auto|75|-|$ARMED
a base requiring 2 approvals, thread resolution and stale dismissal arms|checks:ci-required post-auto approvals:2/true/true|auto|75|-|$ARMED
a base requiring 0 approvals refuses, naming the repository: nothing mutated|checks:ci-required post-auto approvals:0/true/true|auto|1|-|$NO_APPROVAL
a base with no pull_request rule refuses the same way|checks:ci-required post-auto repo:no-rule|auto|1|-|$NO_APPROVAL
a classic required check is no approval: it refuses|checks:ci-required post-auto repo:classic|auto|1|-|$NO_APPROVAL
two rules each requiring 0 approvals refuse, whatever their flags|checks:ci-required post-auto approvals:0/true/true,0/false/false|auto|1|-|$NO_APPROVAL
a base requiring an approval but not thread resolution refuses: nothing mutated|checks:ci-required post-auto approvals:1/false/true|auto|1|-|$NO_THREADS
a base keeping approvals past a push refuses: nothing mutated|checks:ci-required post-auto approvals:1/true/false|auto|1|-|$NO_STALE
the approval from one rule and thread resolution from another arm together|checks:ci-required post-auto approvals:1/false/true,0/true/true|auto|75|-|$ARMED
stale dismissal from another rule than the approval arms too|checks:ci-required post-auto approvals:1/true/false,0/false/true|auto|75|-|$ARMED
a pull_request rule whose count is missing is unverified, never a gate|checks:ci-required post-auto approvals:null/true/true|auto|1|-|$UNVERIFIED
a pull_request rule whose thread flag is missing is unverified, never a gate|checks:ci-required post-auto approvals:1/null/true|auto|1|-|$UNVERIFIED
a pull_request rule whose stale flag is missing is unverified, never a gate|checks:ci-required post-auto approvals:1/true/null|auto|1|-|$UNVERIFIED
a missing value in a rule beside a complete one is still unverified|checks:ci-required post-auto approvals:1/true/true,0/true/null|auto|1|-|$UNVERIFIED
a ruleset read that fails refuses before an arm|checks:ci-required post-auto rules:fail|auto|1|-|pr-merge: merge-method-unreadable cause=rules|calls=$PRE auth=<unset>
--auto arms a PR whose required check is still pending: GitHub holds it|checks:pending2 checks-exit:8 post-auto classic:Cross-Platform approvals:1/true/true|auto|75|-|$ARMED
--auto defers no reply-check blocker, which no GitHub rule holds an armed PR on|checks:ci-required replies:unreasoned post-auto approvals:1/true/true|auto|1|-|BLOCKED PR #123;review_replies:|calls=$CHECK auth=<unset>
--auto refuses a reply check that reached no verdict as well|checks:ci-required replies:fail post-auto approvals:1/true/true|auto|1|-|BLOCKED PR #123;review_replies_unread:|calls=$CHECK auth=<unset>
--auto refuses a PR whose state both lookups failed to read: its replies went unread|checks:ci-required state-err:401 post-auto approvals:1/true/true|auto|1|-|BLOCKED PR #123;gh_error:|calls=view:state,view:state auth=<unset>
the same pending PR on a base requiring 0 approvals refuses before any mutation|checks:pending2 checks-exit:8 post-auto classic:Cross-Platform approvals:0/true/true|auto|1|-|$NO_APPROVAL
the immediate merge reads no approval rule: a base requiring 0 still merges|checks:ci-required post:MERGED merge-commit:merged-oid approvals:0/true/true|immediate|0|-|MERGED PR #123|calls=$PRE,merge:squash,graphql:queue auth=<unset>
"

run_table "the terminal states" "\
--auto on a merged PR exits 0 with the timestamp: no check, no mutation|state:MERGED merged-at|auto|0|-|ALREADY MERGED PR #123 2026-08-15T09:41:12Z|calls=view:state auth=<unset>
the immediate merge on a merged PR|state:MERGED merged-at|immediate|0|-|ALREADY MERGED PR #123 2026-08-15T09:41:12Z|calls=view:state auth=<unset>
no mergedAt: the bare line|state:MERGED|auto|0|-|ALREADY MERGED PR #123|calls=view:state auth=<unset>
a closed PR is a distinct refusal, exit 1|state:CLOSED|auto|1|-|CLOSED (not merged) PR #123|calls=view:state auth=<unset>
a failed state lookup blocks the merge with its real cause|state-err:401|immediate|1|-|BLOCKED PR #123;gh_error:|calls=view:state,view:state auth=<unset>
a state resolved only on the retry still short-circuits --auto, the lookup retried not cached|state:MERGED merged-at state-err:once|auto|0|-|ALREADY MERGED PR #123 2026-08-15T09:41:12Z|calls=view:state,view:state auth=<unset>
a closed PR found on the retry keeps its line|state:CLOSED state-err:once|auto|1|-|CLOSED (not merged) PR #123|calls=view:state,view:state auth=<unset>
the immediate mode on a retry-resolved state|state:MERGED merged-at state-err:once|immediate|0|-|ALREADY MERGED PR #123 2026-08-15T09:41:12Z|calls=view:state,view:state auth=<unset>
an open PR still merges, its state read once|checks:ci-required post:MERGED merge-commit:merged-oid|immediate|0|-|MERGED PR #123|calls=$PRE,merge:squash,graphql:queue auth=<unset>
a token whose user lookup fails any other way still merges, under that token|checks:ci-required post:MERGED merge-commit:merged-oid env:GH_TOKEN=ghp_REVOKED|immediate|0|-|MERGED PR #123|calls=$PRE,user,merge:squash,graphql:queue auth=ghp_REVOKED
"

# On a base whose rules hold no merge_queue rule, the default world, no route
# is read and no mode passes --admin: GitHub enrolls the PR, so the only
# merge these rows can cause is the queue's own. The retired merge settings
# are read by no mode: a set key changes nothing.
run_table "the merge queue and the retired settings" "\
on a queue base --auto enrolls the PR and passes no --admin|checks:ci-required post-queue|auto|75|-|QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
a partial post-merge answer is no outcome: the pr-view fallback decides|checks:ci-required post-graphql:partial post-auto|auto|75|-|AUTO-MERGE ENABLED PR #123;volatile-note|calls=$PRE,merge:squash:auto,graphql:queue,view:post auth=<unset>
the admin-credential verb is gone: refused before any call|-|admin-credential|1|-|-|calls=- auth=-
the admin request is gone: refused before any call|-|admin|1|-|-|calls=- auth=-
the router passes --admin to the same refusal|-|router:--admin|1|-|-|calls=- auth=-
the force override is gone: refused before any call|-|force|1|-|-|calls=- auth=-
the router passes --force to the same refusal|-|router:--force|1|-|-|calls=- auth=-
a set ORCH_MERGE_BYPASS no longer refuses: the immediate merge runs|checks:ci-required post:MERGED merge-commit:merged-oid env:ORCH_MERGE_BYPASS=fast-path|immediate|0|-|MERGED PR #123|calls=$PRE,merge:squash,graphql:queue auth=<unset>
a set ORCH_ADMIN_MERGE_GH_CONFIG_DIR no longer refuses --check|checks:ci-required env:ORCH_ADMIN_MERGE_GH_CONFIG_DIR=/home/dev/.config/gh-admin|check|0|merge=true transient=false $OPEN runs=- issues=[] warnings=[] $KEYS|mergeable;head-run: none|calls=$CHECK auth=<unset>
a key in kendex.settings.toml [env] no longer refuses the direct call|checks:ci-required post-queue cwd:toml|auto|75|-|QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
a key in kendex.settings.toml [env] no longer refuses through the router|checks:ci-required post-queue|router-in:toml|75|-|QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
"

# The merge route reads the queue-only class off harness-ci's change-class
# beside the scripts tree pr-merge runs from. So the route rows run pr-merge.sh out of a
# mirror of the scripts tree: real directories holding a symlink per file,
# with the mirror's own harness-ci sibling written as the stub. Production
# resolution is untouched: a run from the real tree still reaches the shipped
# classifier.
mirror_tree() { # DEST SKILL
  local dest="$1" skill="$2" f d
  while IFS= read -r f; do
    d=""
    d=$(dirname -- "$f") || exit 2
    mkdir -p "$dest/skills/$skill/scripts/$d"
    ln -s "$REPO_ROOT/skills/$skill/scripts/$f" "$dest/skills/$skill/scripts/$f"
  done < <(cd "$REPO_ROOT/skills/$skill/scripts" && find . -type f | sed 's|^\./||')
}
MIRROR="$TMPDIR/tree"
mirror_tree "$MIRROR" github
MIRROR_PR_MERGE="$MIRROR/skills/github/scripts/commands/pr-merge.sh"
[[ -f "$MIRROR_PR_MERGE" ]] || { echo "mirror is missing pr-merge.sh" >&2; exit 2; }
mkdir -p "$MIRROR/skills/harness-ci/scripts"
cat >"$MIRROR/skills/harness-ci/scripts/change-class" <<'EOF'
#!/usr/bin/env bash
# The shipped classifier's contract. A measured class needs
# --event pull_request, so a call without it is the wiring error the real
# classifier exits 2 on; stdout is one change_class=<class> line and nothing
# else. The caller must also pass --base and --head with the pull request's
# base and head, and --repo with the checkout it runs in: a call missing a
# flag or carrying the wrong value fails instead of answering, so dropping one
# from the caller is caught. With no STUB_CLASS it answers nothing at all.
[[ -n "${STUB_CLASS:-}" ]] || exit 1
event="" base="" head="" repo="" prev=""
for a in "$@"; do
  case "$prev" in
    --event) event="$a" ;; --base) base="$a" ;; --head) head="$a" ;; --repo) repo="$a" ;;
  esac
  prev="$a"
done
[[ "$event" == pull_request ]] || { echo "change-class: cause=missing-event option=--event" >&2; exit 2; }
[[ "$base" == "${STUB_EXPECT_BASE:-base-oid}" ]] || { echo "change-class: bad --base '$base'" >&2; exit 3; }
[[ "$head" == "${STUB_EXPECT_HEAD:?STUB_EXPECT_HEAD unset}" ]] || { echo "change-class: bad --head '$head'" >&2; exit 3; }
[[ "$repo" == "." ]] || { echo "change-class: bad --repo '$repo'" >&2; exit 3; }
# The queue-only line, where the row names one, then the class line.
[[ -z "${STUB_QUEUE_LINE:-}" ]] || printf 'queue-only: %s\n' "$STUB_QUEUE_LINE" >&2
printf 'class: class=%s measured=true cause=stub\n' "$STUB_CLASS" >&2
printf 'change_class=%s\n' "$STUB_CLASS"
EOF
chmod +x "$MIRROR/skills/harness-ci/scripts/change-class"

# A github skill installed without harness-ci, run on this PATH less every
# directory holding a change-class, with the world's stub bin ahead of it:
# no classifier is found beside the scripts tree or on PATH.
CLASSLESS="$TMPDIR/classless-tree"
mirror_tree "$CLASSLESS" github
CLASSLESS_PR_MERGE="$CLASSLESS/skills/github/scripts/commands/pr-merge.sh"
[[ -f "$CLASSLESS_PR_MERGE" && ! -e "$CLASSLESS/skills/harness-ci" ]] || { echo "the classless mirror is malformed" >&2; exit 2; }
CLASSLESS_PATH="$TMPDIR/bin"
IFS=: read -r -a path_dirs <<<"$PATH"
for path_dir in "${path_dirs[@]}"; do
  [[ -x "$path_dir/change-class" ]] || CLASSLESS_PATH+=":$path_dir"
done

# The immediate merge reads the route under the merge's token: every queue
# ruleset holding the queue rule alone and answering a bypass, every other
# ruleset answering never, no classic protection, an accepted method a direct
# merge allows, and a PR that is not queue-only take --admin, with that
# method. The control for each admin row is the no-bypass row beside it, whose trace names the queue's --auto merge; a failed read, the queue-only
# class and a class nothing could read keep the queue too. Every --auto
# attempt reads the route and refuses admin unless the queue is explicit. Every queue route passes --auto, since the gh
# stub refuses a merge on a queue base that passes neither --auto nor --admin,
# as GitHub does.

ROUTE_PRE="$PRE,graphql:entries,view:range"
QUEUED="QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note"
run_table "the merge route past the queue" "\
a token that may always bypass the queue ruleset admin-merges a PR that is not queue-only|checks:ci-required queue-rule:always route:false post:MERGED merge-commit:merged-oid|immediate-classified|0|-|merge-route: admin cause=queue-bypass-safe ruleset=20569265 bypass=always;$QUEUE_FALSE;MERGED PR #123|calls=$ROUTE_PRE,merge:squash:admin,graphql:queue auth=<unset>
a pull-request-mode bypass admin-merges too|checks:ci-required queue-rule:pull_requests_only route:false post:MERGED merge-commit:merged-oid|immediate-classified|0|-|merge-route: admin cause=queue-bypass-safe ruleset=20569265 bypass=pull_requests_only;$QUEUE_FALSE;MERGED PR #123|calls=$ROUTE_PRE,merge:squash:admin,graphql:queue auth=<unset>
an occupied base queue skips the classifier and joins behind its entries|checks:ci-required queue-rule:always queue-entries:1 route:false post-queue|immediate-classified|75|-|merge-route: queue cause=queue-occupied;$QUEUED|calls=$PRE,graphql:entries,merge:squash:auto,graphql:queue auth=<unset>
an empty base queue still admin-merges|checks:ci-required queue-rule:always queue-entries:0 route:false post:MERGED merge-commit:merged-oid|immediate-classified|0|-|merge-route: admin cause=queue-bypass-safe ruleset=20569265 bypass=always;$QUEUE_FALSE;MERGED PR #123|calls=$ROUTE_PRE,merge:squash:admin,graphql:queue auth=<unset>
a failed base queue read skips the classifier and takes the queue|checks:ci-required queue-rule:always queue-entries:fail route:false post-queue|immediate-classified|75|-|merge-route: queue cause=queue-unreadable;$QUEUED|calls=$PRE,graphql:entries,merge:squash:auto,graphql:queue auth=<unset>
a missing base queue count takes the queue|checks:ci-required queue-rule:always queue-entries:null route:false post-queue|immediate-classified|75|-|merge-route: queue cause=queue-unreadable;$QUEUED|calls=$PRE,graphql:entries,merge:squash:auto,graphql:queue auth=<unset>
a nonwhole base queue count takes the queue|checks:ci-required queue-rule:always queue-entries:0.5 route:false post-queue|immediate-classified|75|-|merge-route: queue cause=queue-unreadable;$QUEUED|calls=$PRE,graphql:entries,merge:squash:auto,graphql:queue auth=<unset>
a token that may never bypass takes the queue, naming the ruleset and its answer|checks:ci-required queue-rule:never route:false post-queue|immediate-classified|75|-|merge-route: queue cause=no-bypass ruleset=20569265 bypass=never;QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
a ruleset answer with no bypass field takes the queue|checks:ci-required queue-rule:absent route:false post-queue|immediate-classified|75|-|merge-route: queue cause=no-bypass ruleset=20569265 bypass=absent;QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
a failed ruleset read takes the queue and names the ruleset|checks:ci-required queue-rule:fail route:false post-queue|immediate-classified|75|-|merge-route: queue cause=ruleset-unreadable ruleset=20569265;QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
the bypass is read under the merge's own token|checks:ci-required queue-rule:always route:false post:MERGED merge-commit:merged-oid require-token env:GH_BOT_TOKEN=ghp_test_token|immediate-classified|0|-|merge-route: admin cause=queue-bypass-safe ruleset=20569265 bypass=always;$QUEUE_FALSE;MERGED PR #123|calls=$ROUTE_PRE,user,merge:squash:admin,graphql:queue auth=<unset>+ghp_test_token
a queue-only PR takes the queue whatever the token may bypass, naming the path that made it|checks:ci-required queue-rule:always route:true post-queue|immediate-classified|75|-|merge-route: queue cause=queue-only;$QUEUE_TRUE;QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note|calls=$ROUTE_PRE,merge:squash:auto,graphql:queue auth=<unset>
Done-when fixture: a PR opened before its base marked a lane it changes takes the queue, its base moved|checks:ci-required queue-rule:always mark-moved post-queue|immediate|75|-|merge-route: queue cause=queue-only;cause=base-moved recorded=$MARK_OPENED tip=$MARK_TIP;$QUEUED|calls=$ROUTE_PRE,merge:squash:auto,graphql:queue auth=<unset>
a PR whose base marked a lane it changes and dropped the mark since it opened takes the queue, its base moved|checks:ci-required queue-rule:always mark-transient post-queue|immediate|75|-|merge-route: queue cause=queue-only;cause=base-moved recorded=$MARK_OPENED tip=$UNMARK_TIP;$QUEUED|calls=$ROUTE_PRE,merge:squash:auto,graphql:queue auth=<unset>
a PR whose recorded base is still the unmarked tip admin-merges, the shipped classifier reading that tip|checks:ci-required queue-rule:always mark-unmoved post:MERGED merge-commit:merged-oid|immediate|0|-|merge-route: admin cause=queue-bypass-safe ruleset=20569265 bypass=always;queue_only=false inputs=declared cause=no-queue-path;MERGED PR #123|calls=$ROUTE_PRE,merge:squash:admin,graphql:queue auth=<unset>
a classifier that prints no queue-only line reads queue-only, its stderr replayed|checks:ci-required queue-rule:always route:- post-queue|immediate-classified|75|-|merge-route: queue cause=queue-only;cause=classifier-unreadable;class: class=standard measured=true cause=stub;QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note|calls=$ROUTE_PRE,merge:squash:auto,graphql:queue auth=<unset>
a classifier that fails reads queue-only|checks:ci-required queue-rule:always route:fail post-queue|immediate-classified|75|-|merge-route: queue cause=queue-only;cause=classifier-exit-1;QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note|calls=$ROUTE_PRE,merge:squash:auto,graphql:queue auth=<unset>
an unreadable pull request range reads queue-only|checks:ci-required queue-rule:always route:range-fail post-queue|immediate-classified|75|-|merge-route: queue cause=queue-only;cause=range-unreadable;QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note|calls=$ROUTE_PRE,merge:squash:auto,graphql:queue auth=<unset>
no classifier beside the scripts tree or on PATH reads queue-only|checks:ci-required queue-rule:always post-queue|immediate-classless|75|-|merge-route: queue cause=queue-only;cause=classifier-absent;QUEUED IN MERGE QUEUE PR #123 — queueState=QUEUED;volatile-note|calls=$PRE,graphql:entries,merge:squash:auto,graphql:queue auth=<unset>
two merge-queue rulesets the token may bypass admin-merge, both named|checks:ci-required queue-two:always,pull_requests_only route:false post:MERGED merge-commit:merged-oid|immediate-classified|0|-|merge-route: admin cause=queue-bypass-safe ruleset=20569265,20569266 bypass=always,pull_requests_only;$QUEUE_FALSE;MERGED PR #123|calls=$ROUTE_PRE,merge:squash:admin,graphql:queue auth=<unset>
a second merge-queue ruleset the token may not bypass takes the queue, naming it|checks:ci-required queue-two:always,never route:false post-queue|immediate-classified|75|-|merge-route: queue cause=no-bypass ruleset=20569266 bypass=never;$QUEUED|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
a merge-queue ruleset holding another rule takes the queue, naming the rule|checks:ci-required queue-rule:always queue-mixed route:false post-queue|immediate-classified|75|-|merge-route: queue cause=queue-ruleset-mixed ruleset=20569265 rule=pull_request;$QUEUED|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
another ruleset the token may bypass takes the queue, naming it and its answer|checks:ci-required queue-rule:always other-bypass:pull_requests_only route:false post-queue|immediate-classified|75|-|merge-route: queue cause=other-bypass ruleset=24148610 bypass=pull_requests_only;$QUEUED|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
another ruleset answering no bypass field takes the queue|checks:ci-required queue-rule:always other-bypass:absent route:false post-queue|immediate-classified|75|-|merge-route: queue cause=other-bypass ruleset=24148610 bypass=absent;$QUEUED|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
classic branch protection takes the queue|checks:ci-required queue-rule:always protection:on route:false post-queue|immediate-classified|75|-|merge-route: queue cause=classic-protection;$QUEUED|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
a protection answer with no enabled field takes the queue|checks:ci-required queue-rule:always protection:unknown route:false post-queue|immediate-classified|75|-|merge-route: queue cause=protection-unreadable;$QUEUED|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
a head that moved between the head read and the class read takes the queue, naming both|checks:ci-required queue-rule:always route:false head-moved:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb post-queue|immediate-classified|75|-|merge-route: queue cause=queue-only;cause=head-moved classified=$RANGE_HEAD pinned=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb;$QUEUED|calls=$ROUTE_PRE,merge:squash:auto,graphql:queue auth=<unset>
the arm at creation on an unapproved PR arms nothing where the route reads admin, the route its first stderr line|checks:none queue-rule:always route:false post-entry review:none|auto-classified|1|-|merge-route: admin cause=queue-bypass-safe ruleset=20569265 bypass=always;$QUEUE_FALSE|calls=$ROUTE_PRE auth=<unset>
the arm at creation arms where the route reads queue|checks:none queue-rule:never route:false post-entry|auto-classified|75|-|merge-route: queue cause=no-bypass ruleset=20569265 bypass=never;warning ci_unconfigured:;$QUEUED|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
the arm at creation arms where the base holds no merge queue, naming no route|checks:ci-required post-auto|auto|75|-|AUTO-MERGE ENABLED PR #123;volatile-note|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
the arm at creation arms where the queue ruleset cannot be read, naming the read|checks:ci-required queue-rule:fail route:false post-entry|auto-classified|75|-|merge-route: queue cause=ruleset-unreadable ruleset=20569265;$QUEUED|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
the admin route merges with a method a direct merge allows, not the queue's|checks:ci-required queue-rule:always queue-rule-method:MERGE methods:squash route:false post:MERGED merge-commit:merged-oid|immediate-classified|0|-|merge-route: admin cause=queue-bypass-safe ruleset=20569265 bypass=always;$QUEUE_FALSE;MERGED PR #123|calls=$ROUTE_PRE,merge:squash:admin,graphql:queue auth=<unset>
a direct merge allowing none of the accepted methods takes the queue with the queue's method, naming both sets|checks:ci-required queue-rule:always queue-rule-method:MERGE methods:squash route:false post-queue|classified-with:--merge|75|-|merge-route: queue cause=direct-method allowed=squash accepted=merge;$QUEUED|calls=$PRE,merge:merge:auto,graphql:queue auth=<unset>
direct-merge methods that cannot be read take the queue, naming the read|checks:ci-required queue-rule:always repo:pushless route:false post-queue|immediate-classified|75|-|merge-route: queue cause=direct-method-unreadable read=settings;$QUEUED|calls=$PRE,merge:squash:auto,graphql:queue auth=<unset>
--auto refuses an admin route without arming or merging|checks:ci-required queue-rule:always route:false post-entry|auto-classified|1|-|merge-route: admin cause=queue-bypass-safe ruleset=20569265 bypass=always;$QUEUE_FALSE|calls=$ROUTE_PRE auth=<unset>
--auto --queue explicitly queues an admin-eligible PR, never passing --admin|checks:ci-required queue-rule:always route:false post-entry|classified-with:--auto+--queue|75|-|merge-route: queue cause=explicit-queue ruleset=20569265 bypass=always;$QUEUE_FALSE;$QUEUED|calls=$ROUTE_PRE,merge:squash:auto,graphql:queue auth=<unset>
--queue without --auto is refused before any call|-|with:--queue|1|-|-|calls=- auth=-
"

echo
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
