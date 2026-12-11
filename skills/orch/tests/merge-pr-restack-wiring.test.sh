#!/usr/bin/env bash
# Execute the workflow's shell commands and typed requests against a real
# worktree. The restack and submit callers must bind proof to the pushed
# head, record a second run after a push-time rewrite without publishing
# twice, and refuse a merge or submit when proof is missing.
# Inputs: skills/change-scope/references/, skills/change-scope/scripts/, skills/commit-guards/scripts/, skills/worktree/scripts/.
# orch-runtime validate entry runs change-scope's harness-only, whose
# library and references the runtime never names.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/git-env.sh"
TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$TEST_DIR/../../.." && pwd)"
RESTACK_DOC="$REPO_ROOT/skills/orch/workflows/merge-pr-restack.md"
# shellcheck source=lib/assertions.sh
source "$TEST_DIR/lib/assertions.sh"
TMP_ROOT="$(mktemp -d)" || { echo "merge-pr-restack-wiring: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "merge-pr-restack-wiring: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "merge-pr-restack-wiring: scratch=resolve-failed" >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT

RUNTIME="$REPO_ROOT/skills/orch/scripts/orch-runtime"
INSTALL=(CHANGE_SCOPE_PATHS_CLI="$REPO_ROOT/skills/change-scope/scripts/harness-only")
BASE_READ='resolve-base-branch [WT_PATH]'
RESOLVE='orch-runtime validate entry --resolve-mode --worktree [WT_PATH]'
SKIP='orch-runtime validate entry --restack-check --worktree [WT_PATH] --base origin/[BASE_BRANCH]'
RANGE='orch-runtime validate entry --worktree [WT_PATH] --validate-mode range --base origin/[BASE_BRANCH]'
RECORD='orch-runtime validate entry --record --run-dir [RUN_DIR]'
HEAD_READ='.result.attempt | select(.outcome'
LIVE='^[[:space:]]*(\\[MAIN_REPO_ROOT\\]/|jq -er )'

# command_at DOC NEEDLE — `LINE<tab>COMMAND` for the first live command line
# holding NEEDLE, or nothing.
command_at() {
  awk -v needle="$2" -v live="$LIVE" '
    $0 ~ live && index($0, needle) > 0 {
      sub(/^[[:space:]]+/, ""); printf "%d\t%s\n", NR, $0; exit
    }
  ' "$1"
}

echo "=== the live commands execute: the range run passes and step 3's head read matches its record ==="
# A worktree whose base branch origin/main sits one commit behind HEAD, with a
# full battery and a range command that each write their own marker outside
# the worktree.
# install_skills WT — link the skills the runtime's validation reads from the
# project's install (`.agents/skills/<name>`) to this checkout's own, kept out
# of git's view of the worktree.
install_skills() {
  local name
  mkdir -p "$1/.agents/skills"
  for name in orch github change-scope harness-ci; do
    [[ ! -d "$REPO_ROOT/skills/$name" ]] || ln -s "$REPO_ROOT/skills/$name" "$1/.agents/skills/$name"
  done
  printf '.agents/\n' >> "$(git -C "$1" rev-parse --path-format=absolute --git-path info/exclude)"
}

make_worktree() { # NAME
  local wt="$TMP_ROOT/$1"
  git init -q -b ken-1 "$wt"
  git -C "$wt" config gc.auto 0
  git -C "$wt" config maintenance.auto false
  git -C "$wt" -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m base
  git -C "$wt" update-ref refs/remotes/origin/main HEAD
  git -C "$wt" -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m branch
  {
    printf '[env]\n'
    printf 'DEV_VALIDATE_CMD = "touch %s"\n' "$TMP_ROOT/$1-full-ran"
    printf 'DEV_VALIDATE_RANGE_CMD = "printf %%s $DEV_VALIDATE_BASE > %s"\n' "$TMP_ROOT/$1-range-ran"
  } > "$wt/kendex.settings.toml"
  printf 'kendex.settings.toml\ntmp/\n' >> "$(git -C "$wt" rev-parse --path-format=absolute --git-path info/exclude)"
  install_skills "$wt"
  printf '%s\n' "$wt"
}

# live DOC NEEDLE WT BASE_BRANCH RUN_DIR — run the document's command with its
# placeholders filled, under an environment carrying none of the caller's
# DEV_VALIDATE_* settings, the worktree skill's push stood in by
# $NETWORK_PUSH. The fixture repository links this checkout's skills where an
# install puts them, and the program an install's settings name is named
# here from this checkout. The range run polls every second rather than the
# default, which changes when its wait notices the end and nothing it runs.
live() {
  local line
  line="$(command_at "$1" "$2")"
  [[ -n "$line" ]] || { printf 'live: no live command holds %s\n' "$2" >&2; return 1; }
  line="${line#*$'\t'}"
  line="${line//\[MAIN_REPO_ROOT\]\/.agents\/skills\/orch\/scripts\//$REPO_ROOT/skills/orch/scripts/}"
  line="${line//\[WT_PATH\]/$3}"
  line="${line//\[BASE_BRANCH\]/$4}"
  line="${line//\[RESTACK_BASE\]/${RESTACK_BASE_PIN:--}}"
  line="${line//\[RUN_DIR\]/$5}"
  line="${line//\[PUSH_REPLY\]/$5}"
  line="${line//\[ISSUE\]/KEN-1}"
  [[ "$2" != "$RANGE" && "$2" != *'--validate-mode ci'* ]] || line="$line --poll 1"
  (cd "$3" && env -u DEV_VALIDATE_CMD -u DEV_VALIDATE_RANGE_CMD -u DEV_VALIDATE_BASE \
    -u DEV_VALIDATE_CLASS -u DEV_VALIDATE_DOCS_ONLY -u DEV_VALIDATE_PATHS -u WORKTREE_DEFAULT_BRANCH \
    -u ORCH_STATE_DIR -u ORCH_PR_ORDER "${INSTALL[@]}" WORKTREE_CLI="$NETWORK_PUSH" "$BASH" -c "set -u; $line")
}

# request_of DOC FILE — the JSON the document's sentence writes to FILE with
# the harness file tool, or nothing.
request_of() {
  awk -v file="$2" '
    BEGIN { lead = "`" file "` with the harness file tool as `" }
    { at = index($0, lead) }
    at > 0 { rest = substr($0, at + length(lead)); print substr(rest, 1, index(rest, "`") - 1); exit }
  ' "$1"
}

# op_live DOC NAME WT RUN_DIR — write the request the document names for
# [WT_PATH]/tmp/NAME-[ISSUE].json, then run the fence that sends it.
op_live() {
  local request
  request="$(request_of "$1" "[WT_PATH]/tmp/$2-[ISSUE].json")"
  [[ -n "$request" ]] || { printf 'op_live: no request for %s\n' "$2" >&2; return 1; }
  request="${request//\[WT_PATH\]/$3}"
  request="${request//\[ISSUE\]/KEN-1}"
  request="${request//\[RUN_DIR\]/$4}"
  request="${request//\[RESTACK_HEAD\]/${RESTACK_HEAD_PIN:--}}"
  request="${request//\[RESTACK_BASE\]/${RESTACK_BASE_PIN:--}}"
  request="${request//\[ATTEMPT_ID\]/${RESTACK_ATTEMPT_ID:--}}"
  request="${request//\[EXPECTED_REF\]/${RESTACK_EXPECTED_REF:--}}"
  mkdir -p "$3/tmp"
  printf '%s\n' "$request" > "$3/tmp/$2-KEN-1.json"
  live "$1" "orch-runtime op --item [ISSUE] --request [WT_PATH]/tmp/$2-[ISSUE].json" "$3" - "$4"
}

# state_read WT POINTER JQ — the item record's value at POINTER under WT/tmp,
# filtered by JQ.
state_read() {
  "$RUNTIME" --state-dir "$1/tmp" state get --item KEN-1 "$2" | jq -c "$3"
}

fixture_failed() { echo "merge-pr-restack-wiring: fixture=failed step=$1" >&2; exit 1; }

NETWORK_PUSH="$TMP_ROOT/network-push"
printf '%s\n' "$REPO_ROOT/skills/worktree/scripts/worktree" > "$TMP_ROOT/worktree-reader"
cat > "$NETWORK_PUSH" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
if [[ "$1" == push-read-trusted ]]; then
  read -r reader < "${BASH_SOURCE[0]%/*}/worktree-reader"
  exec "$reader" "$@"
fi
[[ "$1" == push ]]
wt="$2"
shift 2
receipt=
candidate=
while [[ $# -gt 0 ]]; do
  case "$1" in
    --record-attempt) [[ $# -ge 2 && -z "$receipt" ]] || exit 2; receipt="$2"; shift 2 ;;
    --set-upstream) shift ;;
    --publish-candidate)
      [[ $# -ge 3 && -z "$candidate" ]] || exit 2
      [[ "$2" == "$(git -C "$wt" rev-parse HEAD)" && "$3" == "$(git -C "$wt" rev-parse origin/main)" ]] || exit 2
      candidate="$2"
      shift 3
      ;;
    *) exit 2 ;;
  esac
done
[[ -n "$receipt" ]]
if [[ "${NETWORK_PUSH_REWRITE:-}" == 1 ]]; then
  printf 'push\n' >> "$wt/tmp/network-pushes"
  old="$(git -C "$wt" rev-parse HEAD)"
  git -C "$wt" -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m push-rewrite
  new="$(git -C "$wt" rev-parse HEAD)"
  map="$(git -C "$wt" rev-parse --path-format=absolute --git-path kendex-rebase-map)"
  printf 'rebase-hop:\nrebase-map: %s %s\n' "$old" "$new" > "$map"
fi
origin="$wt/tmp/fixture-origin.git"
if [[ ! -d "$origin" ]]; then
  git init -q --bare "$origin"
  git -C "$origin" config gc.auto 0
  git -C "$origin" config maintenance.auto false
fi
head="$(git -C "$wt" rev-parse HEAD)"
ref="$(git -C "$wt" symbolic-ref HEAD)"
jq -cn --arg head "$head" --arg ref "$ref" --arg origin "$origin" --argjson publisher "$$" \
  '{version:1,phase:"sending",publisher:$publisher,repositories:[$origin],observations:[],ref:$ref,head:$head,lease:null,before:""}' > "$receipt"
git -C "$wt" push -q "$origin" "${candidate:-$head}:$ref"
SH
chmod +x "$NETWORK_PUSH"

# Step 2's live-round request over a fix round whose record stands with no
# receipt beside it, the record the runtime's round stamp writes.
ROUND_WT="$(make_worktree live-round)" || fixture_failed live-round-worktree
"$RUNTIME" --state-dir "$ROUND_WT/tmp" state init --item KEN-1 --worktree "$ROUND_WT" >/dev/null || fixture_failed live-round-state
"$RUNTIME" --state-dir "$ROUND_WT/tmp" state set --item KEN-1 /dev_round_id r1 >/dev/null || fixture_failed live-round-id
"$RUNTIME" round --text stamp --worktree "$ROUND_WT" --issue KEN-1 --round-id r1 --item 1 'fix the parser' 'the parser suite' >/dev/null || fixture_failed live-round-stamp
round_rc=0
ROUND_OUT="$(op_live "$RESTACK_DOC" restack-live-round "$ROUND_WT" -)" || round_rc=$?
assert_eq "$round_rc $(jq -r '.result.live_round' <<<"$ROUND_OUT")" '3 r1' \
  "step 2's live-round request answers exit 3 naming the fix round in flight"
# Step 2's route over the fixture, each command as the document writes it.
WT="$(make_worktree range)" || fixture_failed worktree
BASE="$(live "$RESTACK_DOC" "$BASE_READ" "$WT" - -)" || fixture_failed base-read
MODE="$(live "$RESTACK_DOC" "$RESOLVE" "$WT" "$BASE" -)" || fixture_failed resolve-mode
OUT="$(live "$RESTACK_DOC" "$RANGE" "$WT" "$BASE" -)" || true
VERDICT="$(sed -n 's/^state=done .*\(validate=[A-Za-z-]*\).*$/\1/p' <<<"$OUT")"
RUN_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$OUT")"
RECORD_LINE="$(live "$RESTACK_DOC" "$RECORD" "$WT" "$BASE" "$RUN_DIR")" || fixture_failed record
RECORDED_HEAD="$(sed -n 's/^.* head=\([^ ]*\) .*$/\1/p' <<<"$RECORD_LINE")"

assert_eq "mode=${MODE#validate-mode=} verdict=$VERDICT record=${RECORD_LINE%% *}" \
  "mode=range verdict=validate=pass record=validate-mode=range" \
  "with DEV_VALIDATE_RANGE_CMD set the restack resolves range, runs the range command to a pass and records range"
assert_eq "$(cat "$TMP_ROOT/range-range-ran" 2>/dev/null || echo absent)" \
  "$(git -C "$WT" rev-parse origin/main)" \
  "the range command ran against the commit origin/[BASE_BRANCH] names"
assert_eq "$([[ -e "$TMP_ROOT/range-full-ran" ]] && echo ran || echo absent)" "absent" \
  "and the full battery did not run in its place"

# The document's push over the rebase map a restack leaves, with the real
# record-push and only the worktree skill's push stood in.
"$RUNTIME" --state-dir "$WT/tmp" state init --item KEN-1 --worktree "$WT" >/dev/null || fixture_failed state
MAP_FILE="$(git -C "$WT" rev-parse --git-path kendex-rebase-map)"
[[ "$MAP_FILE" == /* ]] || MAP_FILE="$WT/$MAP_FILE"
printf 'rebase-hop:\nrebase-map: %s %s\n' "$(git -C "$WT" rev-parse HEAD~1)" "$RECORDED_HEAD" > "$MAP_FILE"
op_live "$RESTACK_DOC" restack-push "$WT" "$RUN_DIR" > "$TMP_ROOT/push.out" || fixture_failed push
assert_eq "$(state_read "$WT" /stages '.result.value | map({kind,reason,run_dir})')" \
  "[{\"kind\":\"validate\",\"reason\":\"restack\",\"run_dir\":\"$RUN_DIR\"}]" \
  'the document push records its actual range run as the restack stage'
# head_check DOC REPLY — `same` when the document's publication reply reader
# prints the head= of the range run's record; `differs` otherwise.
head_check() {
  local now
  now="$(live "$1" "$HEAD_READ" "$WT" - "$2")" || fixture_failed head-read
  [[ -n "$RECORDED_HEAD" && "$now" == "$RECORDED_HEAD" ]] && echo same || echo differs
}

assert_eq "$(head_check "$RESTACK_DOC" "$TMP_ROOT/push.out")" "same" \
  "step 3's publication reply names the head the range run recorded"
echo '=== a push-time rewrite records both real range runs without another push ==='
"$RUNTIME" --state-dir "$WT/tmp" state set --item KEN-1 /stages '[]' /validate_rounds '[]' >/dev/null
printf 'rebase-hop:\nrebase-map: %s %s\n' "$(git -C "$WT" rev-parse HEAD~1)" "$RECORDED_HEAD" > "$MAP_FILE"
NETWORK_PUSH_REWRITE=1 op_live "$RESTACK_DOC" restack-push "$WT" "$RUN_DIR" > "$TMP_ROOT/rewrite-push.out" || fixture_failed rewrite-push
assert_eq "$(head_check "$RESTACK_DOC" "$TMP_ROOT/rewrite-push.out")" differs 'the document head check detects the head rewritten during the push'
assert_eq "$(state_read "$WT" /stages '.result.value | map(.run_dir)')" \
  "[\"$RUN_DIR\"]" 'the first run is recorded against its pre-push head'
OUT="$(live "$RESTACK_DOC" "$RANGE" "$WT" "$BASE" -)" || true
assert_eq "$(sed -n 's/^state=done .*\(validate=[A-Za-z-]*\).*$/\1/p' <<<"$OUT")" validate=pass 'the rewritten head passes the real second range run'
POST_RUN_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$OUT")"
POST_LINE="$(live "$RESTACK_DOC" "$RECORD" "$WT" "$BASE" "$POST_RUN_DIR")" || fixture_failed post-record-read
RECORDED_HEAD="$(sed -n 's/^.* head=\([^ ]*\) .*$/\1/p' <<<"$POST_LINE")"
assert_eq "$(head_check "$RESTACK_DOC" "$TMP_ROOT/rewrite-push.out")" same 'the second record read binds the current pushed head'
printf 'rebase-unmapped: %s\n' "$RECORDED_HEAD" > "$MAP_FILE"
op_live "$RESTACK_DOC" restack-stage "$WT" "$POST_RUN_DIR" > "$TMP_ROOT/post-record.out" || fixture_failed post-record
assert_eq "$(state_read "$WT" /stages '.result.value | map(.run_dir)')" \
  "[\"$RUN_DIR\",\"$POST_RUN_DIR\"]" 'the stage request records the second run against the rewritten head'
assert_eq "$(cat "$WT/tmp/network-pushes")" push 'recording the second run never publishes again'
# The restack's real mode read and CI command use the same required-context
# owner. This branch changes shell source so the classifier covers it.
CI_WT="$(make_worktree ci-restack)" || fixture_failed ci-worktree
# A declared queue path lets the real classifier prove this shell change has
# no queue work. Undeclared queue paths cannot prove PR coverage, and the
# queue list is read only under the per-push opt-back's reason.
printf 'HARNESS_CI_PER_PUSH_REASON = "restack suite"\nHARNESS_CI_QUEUE_PATHS = "queued/**"\n' >> "$CI_WT/kendex.settings.toml"
git -C "$CI_WT" add -f kendex.settings.toml
git -C "$CI_WT" -c user.name=t -c user.email=t@example.com commit -q -m coverage
git -C "$CI_WT" update-ref refs/remotes/origin/main HEAD
# Policy variations exercise the workflow order without adding a settings
# change to the classifier's snapshot.
git -C "$CI_WT" update-index --skip-worktree kendex.settings.toml
printf '#!/bin/sh\nprintf changed\\n\n' > "$CI_WT/check.sh"
git -C "$CI_WT" add check.sh
git -C "$CI_WT" -c user.name=t -c user.email=t@example.com commit -q -m source
printf 'DEV_VALIDATE_CI_CONTEXT = "CI"\n' >> "$CI_WT/kendex.settings.toml"
mkdir -p "$TMP_ROOT/ci-bin"
cat > "$TMP_ROOT/ci-bin/gh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
case "$1:$2" in
  repo:view) printf 'o/r\n'; exit 0 ;;
esac
case "$2" in
  status) exit 0 ;;
  user) printf '{"login":"fixture"}\n' ;;
  view)
    base=${SUBMIT_FIXTURE_BASE:-main}
    if [[ -n "${SUBMIT_FIXTURE_RETARGET:-}" ]]; then
      if [[ -f "$SUBMIT_FIXTURE_RETARGET" ]]; then
        base=uncovered
      elif [[ "$*" == *--json\ baseRefName,state ]]; then
        # The mode read sees the former base, then the PR is retargeted
        # without changing its head.
        touch "$SUBMIT_FIXTURE_RETARGET"
      fi
    fi
    jq -cn --arg base "$base" --arg head "${SUBMIT_FIXTURE_HEAD:-}" \
      '{number:42,state:"OPEN",baseRefName:$base,headRefOid:$head}' ;;
  'repos/o/r/rules/branches/main?per_page=100&page=1')
    printf '[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"CI"}]}},{"type":"merge_queue"}]\n' ;;
  'repos/o/r/rules/branches/other?per_page=100&page=1')
    printf '[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"CI"},{"context":"other-only"}]}},{"type":"merge_queue"}]\n' ;;
  'repos/o/r/rules/branches/uncovered?per_page=100&page=1') printf '[]\n' ;;
  'repos/o/r/rules/branches/unreadable?per_page=100&page=1') printf 'gh: HTTP 503\n' >&2; exit 1 ;;
  'repos/o/r/branches/main'|'repos/o/r/branches/uncovered'|'repos/o/r/branches/other') printf '{"name":"main","commit":{"sha":"0000000000000000000000000000000000000000","commit":{"committer":{"date":"2026-01-01T00:00:00Z"}}},"protected":true,"protection":{"enabled":true,"required_status_checks":{"enforcement_level":"off","contexts":[],"checks":[]}}}\n' ;;
  *) exit 9 ;;
esac
SH
chmod +x "$TMP_ROOT/ci-bin/gh"
CONFLICT_WT="$TMP_ROOT/conflict-restack"
cp -R "$CI_WT" "$CONFLICT_WT"
CI_COMMAND='orch-runtime validate entry --worktree [WT_PATH] --validate-mode ci --base origin/[BASE_BRANCH] --restack'
CI_RESOLVED="$(PATH="$TMP_ROOT/ci-bin:$PATH" live "$RESTACK_DOC" "$RESOLVE" "$CI_WT" main -)" || fixture_failed ci-resolve
assert_eq "$CI_RESOLVED" validate-mode=ci 'a covered restack resolves to pending CI'
CI_OUT="$(PATH="$TMP_ROOT/ci-bin:$PATH" live "$RESTACK_DOC" "$CI_COMMAND" "$CI_WT" main -)" || fixture_failed ci-start
CI_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$CI_OUT")"
CI_RECORD="$(live "$RESTACK_DOC" "$RECORD" "$CI_WT" main "$CI_DIR")" || fixture_failed ci-record
CI_HEAD="$(git -C "$CI_WT" rev-parse HEAD)"
assert_contains "$CI_RECORD" 'validate-mode=ci selection=unreported verdict=pending' 'restack records pending proof, not a local pass'
assert_contains "$CI_RECORD" "head=$CI_HEAD" 'restack CI record binds the restacked head'

echo '=== conflict validation gates the shipped publication request ==='
CI_BASE="$(git -C "$CONFLICT_WT" rev-parse origin/main)"
"$RUNTIME" --state-dir "$CONFLICT_WT/tmp" state init --item KEN-1 --worktree "$CONFLICT_WT" >/dev/null || fixture_failed conflict-state
printf 'conflict\n' > "$CONFLICT_WT/tmp/restack-conflict-KEN-1"
cat >> "$CONFLICT_WT/kendex.settings.toml" <<'TOML'
DEV_VALIDATE_SELECTION_CMD = 'if test "$DEV_VALIDATE_SCOPED" = true; then echo "validate: lanes=worker selection=subset"; test -f tmp/worker-clean; else echo selection=subset; fi'
TOML
# Bind the arguments from the conflict command and request in the workflow.
# The needle omits the last flag so the row still executes if that flag drops.
CONFLICT_COMMAND='orch-runtime validate entry --worktree [WT_PATH] --validate-mode ci --base [RESTACK_BASE] --restack'
for worker in before-red red green; do
  if [[ "$worker" == red ]]; then
    rm -- "$CONFLICT_WT/tmp/worker-clean"
  else
    touch "$CONFLICT_WT/tmp/worker-clean"
  fi
  run_rc=0
  CONFLICT_OUT="$(RESTACK_BASE_PIN="$CI_BASE" PATH="$TMP_ROOT/ci-bin:$PATH" live "$RESTACK_DOC" "$CONFLICT_COMMAND" "$CONFLICT_WT" main -)" || run_rc=$?
  CONFLICT_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$CONFLICT_OUT")"
  # Force the completed runs into the same second and give the earlier pass
  # the greater directory name. The next fresh pass still has its real start.
  if [[ "$worker" != green ]]; then
    tie_name=dev-validate-tied-z-pass
    [[ "$worker" != red ]] || tie_name=dev-validate-tied-a-red
    awk '/^start=/ {print "start=1"; n++; next} {print} END {if (n != 1) exit 1}' \
      "$CONFLICT_DIR/start" > "$CONFLICT_DIR/start.tied"
    mv -- "$CONFLICT_DIR/start.tied" "$CONFLICT_DIR/start"
    mv -- "$CONFLICT_DIR" "$CONFLICT_WT/tmp/$tie_name"
    CONFLICT_DIR="$CONFLICT_WT/tmp/$tie_name"
  fi
  CONFLICT_RECORD="$(live "$RESTACK_DOC" "$RECORD" "$CONFLICT_WT" main "$CONFLICT_DIR")" || fixture_failed conflict-record
  if [[ "$worker" == before-red ]]; then
    assert_eq "$run_rc" 0 'the candidate has an earlier passing worker run'
    assert_contains "$CONFLICT_RECORD" 'lanes=worker selection=subset verdict=pending' 'the earlier run leaves CI pending'
    continue
  fi
  ordinary="$(PATH="$TMP_ROOT/ci-bin:$PATH" live "$RESTACK_DOC" "$CI_COMMAND" "$CONFLICT_WT" main -)" || fixture_failed conflict-ordinary
  ordinary_dir="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$ordinary")"
  ordinary_record="$(live "$RESTACK_DOC" "$RECORD" "$CONFLICT_WT" main "$ordinary_dir")" || fixture_failed conflict-ordinary-record
  assert_contains "$ordinary_record" 'verdict=pending' 'ordinary pending CI can follow the conflict run'
  if [[ "$worker" == green ]]; then
    wrong_rc=0
    wrong_push="$(RESTACK_HEAD_PIN="$CI_HEAD" RESTACK_BASE_PIN="$CI_HEAD" op_live "$RESTACK_DOC" restack-conflict-push "$CONFLICT_WT" "$CONFLICT_DIR")" || wrong_rc=$?
    assert_eq "$wrong_rc $(jq -r '.refusal.key' <<<"$wrong_push")" \
      '1 restack-conflict-validation' 'the passing run cannot authorize a different candidate base'
  fi
  pinned_rc=0
  PINNED_OUT="$(RESTACK_HEAD_PIN="$CI_HEAD" RESTACK_BASE_PIN="$CI_BASE" op_live "$RESTACK_DOC" restack-conflict-push "$CONFLICT_WT" "$CONFLICT_DIR")" || pinned_rc=$?
  if [[ "$worker" == red ]]; then
    assert_contains "$CONFLICT_RECORD" 'lanes=worker selection=subset verdict=FAILING' 'the worker fails in the same recorded second as the earlier pass'
    ordinary_rc=0
    ordinary_push="$(op_live "$RESTACK_DOC" restack-push "$CONFLICT_WT" -)" || ordinary_rc=$?
    assert_eq "$run_rc $pinned_rc $ordinary_rc $(jq -r '.refusal.key' <<<"$PINNED_OUT") $(jq -r '.refusal.key' <<<"$ordinary_push")" \
      '1 1 1 restack-conflict-validation restack-conflict-validation' 'the failed worker run blocks both candidate publication and ordinary resubmission'
    # review-cycle.md's ordinary handoff uses a checkpoint with no round.
    checkpoint_rc=0
    checkpoint_push="$(jq -cn --arg worktree "$CONFLICT_WT" \
      '{op:"record-push",mode:"checkpoint",worktree:$worktree,args:["--set-upstream"]}')" || fixture_failed conflict-checkpoint-request
    checkpoint_out="$(cd "$CONFLICT_WT" && WORKTREE_CLI="$NETWORK_PUSH" "$RUNTIME" \
      op --item KEN-1 --request-json "$checkpoint_push")" || checkpoint_rc=$?
    assert_eq "$checkpoint_rc $(jq -r '.refusal.key' <<<"$checkpoint_out")" \
      '1 restack-conflict-validation' 'the ordinary handoff checkpoint also blocks the failed worker run'
    assert_eq "$([[ -e "$CONFLICT_WT/tmp/fixture-origin.git" ]] && echo sent || echo absent)" absent 'the refused requests never reach transport'
  else
    assert_eq "$run_rc $pinned_rc" '0 0' 'the worker pass permits candidate publication'
    assert_contains "$CONFLICT_RECORD" 'lanes=worker selection=subset verdict=pending' 'worker execution leaves required CI pending'
    assert_eq "$(git -C "$CONFLICT_WT/tmp/fixture-origin.git" rev-parse refs/heads/ken-1)" "$CI_HEAD" 'the remote receives the checked head'
    assert_eq "$(state_read "$CONFLICT_WT" /stages '.result.value | map({run_dir, scoped: .proof.scoped})')" \
      "[{\"run_dir\":\"$CONFLICT_DIR\",\"scoped\":true}]" 'the restack stage records the scoped run over the ordinary CI run'
  fi
done

echo '=== a moved base can inherit the conflict pass after a clean restack ==='
candidate_op() {
  RESTACK_HEAD_PIN="$REUSE_HEAD" RESTACK_BASE_PIN="$REUSE_BASE" op_live "$RESTACK_DOC" "$1" "$REUSE_WT" -
}

reuse_receipt() { # WT HEAD BASE RUN_DIR
  local block
  block="$(awk '
    /^   ```bash/ {code=1; block=""; next}
    /^   ```/ {if (code && block ~ /REUSE_SKIPS=/) {printf "%s", block; exit}; code=0}
    code {sub(/^   /, ""); block=block $0 "\n"}
  ' "$RESTACK_DOC")"
  [[ -n "$block" ]] || return 2
  block="${block//.agents\/skills\/orch\/scripts\/orch-runtime/$RUNTIME}"
  block="${block//\[ISSUE\]/KEN-1}"
  block="${block//\[RESTACK_HEAD\]/$2}"
  block="${block//\[RESTACK_BASE\]/$3}"
  block="${block//\[RUN_DIR\]/$4}"
  (cd "$1" && env -u ORCH_STATE_DIR "$BASH" -euo pipefail -c "$block")
}

CHANGELOG_HEADER=$'# Changelog\n\n## Unreleased\n\n- first\n'
for expected_proof in pending complete; do
  REUSE_WT="$TMP_ROOT/conflict-reuse-$expected_proof"
  cp -R "$CI_WT" "$REUSE_WT"
  "$RUNTIME" --state-dir "$REUSE_WT/tmp" state init --item KEN-1 --worktree "$REUSE_WT" >/dev/null || fixture_failed reuse-state
  expected_mode=range
  if [[ "$expected_proof" == pending ]]; then
    expected_mode=ci
    cat >> "$REUSE_WT/kendex.settings.toml" <<'TOML'
DEV_VALIDATE_SELECTION_CMD = 'if test "$DEV_VALIDATE_SCOPED" = true; then echo "validate: lanes=worker selection=subset"; else echo selection=subset; fi'
TOML
  fi
  git -C "$REUSE_WT" config user.name t
  git -C "$REUSE_WT" config user.email t@example.com
  git -C "$REUSE_WT" config commit.gpgsign false
  if [[ "$expected_proof" == pending ]]; then
    git -C "$REUSE_WT" update-index --no-skip-worktree kendex.settings.toml
    git -C "$REUSE_WT" add kendex.settings.toml
    git -C "$REUSE_WT" commit -qm 'declare the worker selector'
  fi
  if [[ "$expected_proof" == complete ]]; then
    ln -s "$REPO_ROOT/skills/commit-guards" "$REUSE_WT/.agents/skills/commit-guards"
    git -C "$REUSE_WT" checkout -qb changelog-base origin/main
    printf '%s' "$CHANGELOG_HEADER" > "$REUSE_WT/CHANGELOG.md"
    git -C "$REUSE_WT" add CHANGELOG.md
    git -C "$REUSE_WT" commit -qm 'add the changelog'
    git -C "$REUSE_WT" update-ref refs/remotes/origin/main HEAD
    git -C "$REUSE_WT" checkout -q ken-1
    git -C "$REUSE_WT" rebase -q origin/main
    printf '%s- branch\n' "$CHANGELOG_HEADER" > "$REUSE_WT/CHANGELOG.md"
    git -C "$REUSE_WT" add CHANGELOG.md
    git -C "$REUSE_WT" commit -qm 'record the branch entry'
  fi
  PRIOR_BASE="$(git -C "$REUSE_WT" rev-parse origin/main)"
  PRIOR_HEAD="$(git -C "$REUSE_WT" rev-parse HEAD)"
  REUSE_MARKER="$REUSE_WT/tmp/restack-conflict-KEN-1"
  printf 'conflict\n' > "$REUSE_MARKER"
  prior="$(RESTACK_BASE_PIN="$PRIOR_BASE" PATH="$TMP_ROOT/ci-bin:$PATH" live "$RESTACK_DOC" "$CONFLICT_COMMAND" "$REUSE_WT" main -)" || fixture_failed reuse-original-validation
  PRIOR_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$prior")"
  printf 'conflict %s\n' "$PRIOR_HEAD" > "$REUSE_MARKER"
  if [[ "$expected_proof" == complete ]]; then
    # A failed validation at the same tree predates the passing worker.
    # The worker supersedes it even when the base advance is an empty commit.
    previous_red="$REUSE_WT/tmp/dev-validate-0-previous-red"
    cp -R "$PRIOR_DIR" "$previous_red"
    awk '/^start=/ {print "start=1"; n++; next}
      {print} END {if (n != 1) exit 1}' "$PRIOR_DIR/start" > "$previous_red/start"
    printf 'guard-exit=1 at=1970-01-01T00:00:01Z\n' > "$previous_red/exit"
    printf 'started-at=1970-01-01T00:00:01Z\nended-at=1970-01-01T00:00:01Z\nseconds=0\n' > "$previous_red/timing"
    red_stage="$(op_live "$RESTACK_DOC" restack-stage "$REUSE_WT" "$previous_red")" || fixture_failed reuse-earlier-failure
    [[ "$(jq -r '.result.stage' <<<"$red_stage")" == "$previous_red" ]] || fixture_failed reuse-earlier-failure-stage
  fi
  run_dirs_before="$(find "$REUSE_WT/tmp" -name 'dev-validate-*' -type d | sort)"
  if [[ "$expected_proof" == complete ]]; then
    reuse_exact="$(RESTACK_HEAD_PIN="$PRIOR_HEAD" RESTACK_BASE_PIN="$PRIOR_BASE" op_live "$RESTACK_DOC" restack-conflict-check "$REUSE_WT" -)" || fixture_failed fallback-exact
    assert_eq "$(jq -r '.result.validation | [.status, .run_dir] | @tsv' <<<"$reuse_exact")" \
      "$(printf 'exact\t%s' "$PRIOR_DIR")" 'a fresh exact range fallback is available with CI declared'
    reuse_settings="$REUSE_WT/kendex.settings.toml"
    cp -- "$reuse_settings" "$REUSE_WT/tmp/exact-settings"
    printf 'DEV_VALIDATE_FINDING_PREFIX = "new-guard: "\n' >> "$reuse_settings"
    stale_exact="$(RESTACK_HEAD_PIN="$PRIOR_HEAD" RESTACK_BASE_PIN="$PRIOR_BASE" op_live "$RESTACK_DOC" restack-conflict-check "$REUSE_WT" -)" || fixture_failed stale-exact
    assert_eq "$(jq -r '.result.validation.status' <<<"$stale_exact")" owed \
      'an exact fallback owes validation after its finding prefix changes'
    cp -- "$REUSE_WT/tmp/exact-settings" "$reuse_settings"
  fi
  git -C "$REUSE_WT" checkout -qb unrelated origin/main
  if [[ "$expected_proof" == pending ]]; then
    printf 'advanced\n' > "$REUSE_WT/unrelated.txt"
    git -C "$REUSE_WT" add unrelated.txt
  fi
  git -C "$REUSE_WT" commit -qm 'advance independently' --allow-empty
  git -C "$REUSE_WT" update-ref refs/remotes/origin/main HEAD
  git -C "$REUSE_WT" checkout -q ken-1
  git -C "$REUSE_WT" rebase -q origin/main
  REUSE_HEAD="$(git -C "$REUSE_WT" rev-parse HEAD)"
  REUSE_BASE="$(git -C "$REUSE_WT" rev-parse origin/main)"
  if [[ "$expected_proof" == complete ]]; then
    [[ "$(git -C "$REUSE_WT" rev-parse "${PRIOR_HEAD}^{tree}")" == "$(git -C "$REUSE_WT" rev-parse 'HEAD^{tree}')" ]] ||
      fixture_failed reuse-same-tree
  fi
  if [[ "$expected_proof" == pending ]]; then
    TIED_DIR="$REUSE_WT/tmp/dev-validate-0-tied-reuse"
    for evidence in unanchored absent failed tied-red tied-base; do
      printf 'conflict %s\n' "$PRIOR_HEAD" > "$REUSE_MARKER"
      case "$evidence" in
        unanchored) printf 'conflict\n' > "$REUSE_MARKER" ;;
        absent) mv -- "$PRIOR_DIR" "$REUSE_WT/tmp/held-source-run" ;;
        failed|tied-red)
          cp -R "$PRIOR_DIR" "$TIED_DIR"
          sed 's/^guard-exit=0 /guard-exit=1 /' "$PRIOR_DIR/exit" > "$TIED_DIR/exit"
          if [[ "$evidence" == failed ]]; then
            mv -- "$PRIOR_DIR" "$REUSE_WT/tmp/held-source-run"
          fi
          ;;
        tied-base)
          cp -R "$PRIOR_DIR" "$TIED_DIR"
          awk -v base="$PRIOR_HEAD" '/^restack-conflict-base=/ {print "restack-conflict-base=" base; n++; next}
            {print} END {if (n != 1) exit 1}' "$PRIOR_DIR/start" > "$TIED_DIR/start"
          ;;
      esac
      candidate_rc=0
      candidate_out="$(candidate_op restack-conflict-push)" || candidate_rc=$?
      assert_eq "$candidate_rc $(jq -r '.refusal.key' <<<"$candidate_out")" \
        '1 restack-conflict-validation' "a candidate with $evidence evidence cannot reach transport"
      [[ ! -d "$TIED_DIR" ]] || mv -- "$TIED_DIR" "$REUSE_WT/tmp/held-$evidence-run"
      [[ ! -d "$REUSE_WT/tmp/held-source-run" ]] || mv -- "$REUSE_WT/tmp/held-source-run" "$PRIOR_DIR"
    done
    assert_eq "$([[ -d "$REUSE_WT/tmp/fixture-origin.git" ]] && echo sent || echo absent)" absent 'no refused candidate attempted a send'
  else
    reuse_settings="$REUSE_WT/kendex.settings.toml"
    ci_probe="$(candidate_op restack-conflict-check)" || fixture_failed fallback-ci-probe
    assert_eq "$(jq -r '.result.validation.status' <<<"$ci_probe")" owed 'range reuse with declared CI owes fresh validation'
    candidate_rc=0
    candidate_out="$(candidate_op restack-conflict-push)" || candidate_rc=$?
    assert_eq "$candidate_rc $(jq -r '.refusal.key' <<<"$candidate_out")" \
      '1 restack-conflict-validation' 'range reuse with declared CI cannot publish the rewritten head'
    cp -- "$reuse_settings" "$REUSE_WT/tmp/declared-ci-settings"
    awk '!/^DEV_VALIDATE_CI_CONTEXT = /' "$reuse_settings" > "$REUSE_WT/tmp/local-range-settings"
    mv -- "$REUSE_WT/tmp/local-range-settings" "$reuse_settings"
    cp -- "$reuse_settings" "$REUSE_WT/tmp/validated-range-settings"
    awk '/^DEV_VALIDATE_RANGE_CMD = / {print "DEV_VALIDATE_RANGE_CMD = \"true\""; n++; next}
      {print} END {if (n != 1) exit 1}' "$reuse_settings" > "$REUSE_WT/tmp/changed-range-settings"
    mv -- "$REUSE_WT/tmp/changed-range-settings" "$reuse_settings"
    candidate_rc=0
    candidate_out="$(candidate_op restack-conflict-push)" || candidate_rc=$?
    assert_eq "$candidate_rc $(jq -r '.refusal.key' <<<"$candidate_out")" \
      '1 restack-conflict-validation' 'a changed range command requires fresh validation'
    mv -- "$REUSE_WT/tmp/validated-range-settings" "$reuse_settings"
  fi

  probe="$(candidate_op restack-conflict-check)" || fixture_failed reuse-probe
  assert_eq "$(jq -r '.result.validation | [.status, .head, .run_dir] | @tsv' <<<"$probe")" \
    "$(printf 'reused\t%s\t%s' "$PRIOR_HEAD" "$PRIOR_DIR")" 'the clean retry selects the original verified worker run'
  reuse_push="$(candidate_op restack-conflict-push)" || fixture_failed reuse-publication
  assert_eq "$(jq -r '.result | [.attempt.outcome, .attempt.commit, .stage] | @tsv' <<<"$reuse_push")" \
    "$(printf 'confirmed\t%s\t%s' "$REUSE_HEAD" "$PRIOR_DIR")" 'the pinned new head publishes and names its original run'
  assert_eq "$(state_read "$REUSE_WT" /restack_skips '.result.value | last | [.head, .validated_head]')" \
    "[\"$REUSE_HEAD\",\"$PRIOR_HEAD\"]" 'the item records the skip for the rewritten head'
  reuse_tree="$(git -C "$REUSE_WT" rev-parse 'HEAD^{tree}')"
  if [[ "$expected_proof" == pending ]]; then
    PROOF_WT="$TMP_ROOT/linked-proof"
    git -C "$REUSE_WT" worktree add -qb linked-proof "$PROOF_WT" "$REUSE_HEAD"
    awk '/^DEV_VALIDATE_SELECTION_CMD = / {print "DEV_VALIDATE_SELECTION_CMD = \"echo selection=all\""; n++; next}
      {print} END {if (n != 1) exit 1}' "$PROOF_WT/kendex.settings.toml" > "$TMP_ROOT/linked-settings"
    mv -- "$TMP_ROOT/linked-settings" "$PROOF_WT/kendex.settings.toml"
    git -C "$PROOF_WT" add kendex.settings.toml
    git -C "$PROOF_WT" commit -qm 'declare a different selector'
  fi
  for need in restack submit; do
    reuse_proof="$(cd "$REUSE_WT" && "$RUNTIME" --state-dir "$REUSE_WT/tmp" read-proof --item KEN-1 --need "$need" --head "$REUSE_HEAD" --tree "$reuse_tree" --base "$REUSE_BASE")" || fixture_failed reuse-proof
    assert_eq "$(jq -r '.result | [.proof, .skip.head, .rows[0].run_dir, .rows[0].mode] | @tsv' <<<"$reuse_proof")" \
      "$(printf '%s\t%s\t%s\t%s' "$expected_proof" "$REUSE_HEAD" "$PRIOR_DIR" "$expected_mode")" "$need reads the reused $expected_mode validation as $expected_proof for the published head"
    if [[ "$expected_proof" == pending ]]; then
      linked_proof="$(cd "$PROOF_WT" && "$RUNTIME" --state-dir "$REUSE_WT/tmp" read-proof --item KEN-1 --need "$need" --head "$REUSE_HEAD" --tree "$reuse_tree" --base "$REUSE_BASE")" || fixture_failed linked-proof
      assert_eq "$(jq -r '.result | [.proof, .skip.head, .rows[0].run_dir, .rows[0].mode] | @tsv' <<<"$linked_proof")" \
        "$(printf 'pending\t%s\t%s\tci' "$REUSE_HEAD" "$PRIOR_DIR")" "$need reads pending from the linked checkout with a different tracked selector"
    fi
  done
  assert_eq "$(find "$REUSE_WT/tmp" -name 'dev-validate-*' -type d | sort)" "$run_dirs_before" 'the probe, publication and proof reads start no new validation run'
  if [[ "$expected_proof" == pending ]]; then
    pending_path="$(git -C "$REUSE_WT" rev-parse --path-format=absolute --git-path kendex-restack-validation)"
    [[ ! -e "$pending_path" ]] || fixture_failed reuse-pending-cleared
    reuse_attempt="$(jq -er '.result.attempt.id' <<<"$reuse_push")"
    reuse_ref="$(git -C "$REUSE_WT" symbolic-ref HEAD)"
    git -C "$REUSE_WT" remote add origin "$REUSE_WT/tmp/fixture-origin.git"
    retry="$(RESTACK_ATTEMPT_ID="$reuse_attempt" RESTACK_EXPECTED_REF="$reuse_ref" candidate_op restack-push-retry)" || {
      printf '%s\n' "$retry" >&2
      fixture_failed reuse-retry
    }
    assert_eq "$(jq -r '.result | [.attempt.id, .attempt.outcome, .attempt.commit, .stage] | @tsv' <<<"$retry")" \
      "$(printf '%s\tconfirmed\t%s\t' "$reuse_attempt" "$REUSE_HEAD")" 'the confirmed retry names the same publication after the sidecar is gone'
    assert_eq "$(reuse_receipt "$REUSE_WT" "$REUSE_HEAD" "$REUSE_BASE" "$PRIOR_DIR")" true \
      'the documented recovery verifies the original run after a confirmed retry'
    receipt_rc=0
    reuse_receipt "$REUSE_WT" "$REUSE_HEAD" "$PRIOR_BASE" "$PRIOR_DIR" >/dev/null || receipt_rc=$?
    assert_eq "$receipt_rc" 1 'the recovery rejects a different pinned base'
    continue
  fi

  cp -- "$REUSE_WT/kendex.settings.toml" "$REUSE_WT/tmp/local-range-settings"
  cp -- "$REUSE_WT/tmp/declared-ci-settings" "$REUSE_WT/kendex.settings.toml"
  for need in restack submit; do
    ci_proof="$(cd "$REUSE_WT" && "$RUNTIME" --state-dir "$REUSE_WT/tmp" read-proof --item KEN-1 --need "$need" --head "$REUSE_HEAD" --tree "$reuse_tree" --base "$REUSE_BASE")" || fixture_failed fallback-ci-proof
    assert_eq "$(jq -r '.result | [.proof, .lacks.mode] | @tsv' <<<"$ci_proof")" \
      "$(printf 'missing\tci')" "$need cannot complete from a range skip with declared CI"
  done
  mv -- "$REUSE_WT/tmp/local-range-settings" "$REUSE_WT/kendex.settings.toml"

  git -C "$REUSE_WT" checkout -q unrelated
  printf '%s- base\n' "$CHANGELOG_HEADER" > "$REUSE_WT/CHANGELOG.md"
  git -C "$REUSE_WT" add CHANGELOG.md
  git -C "$REUSE_WT" commit -qm 'record the base entry'
  git -C "$REUSE_WT" update-ref refs/remotes/origin/main HEAD
  git -C "$REUSE_WT" checkout -q ken-1
  rebase_rc=0
  git -C "$REUSE_WT" rebase -q origin/main 2>"$TMP_ROOT/reuse-conflict.err" || rebase_rc=$?
  assert_eq "$rebase_rc $(git -C "$REUSE_WT" diff --name-only --diff-filter=U)" '1 CHANGELOG.md' 'the new changelog entry requires a conflict resolution'
  printf '%s- base\n- branch\n' "$CHANGELOG_HEADER" > "$REUSE_WT/CHANGELOG.md"
  git -C "$REUSE_WT" add CHANGELOG.md
  GIT_EDITOR=true git -C "$REUSE_WT" rebase --continue >"$TMP_ROOT/reuse-continue.out" || fixture_failed reuse-hunk-continue
  REUSE_HEAD="$(git -C "$REUSE_WT" rev-parse HEAD)"
  REUSE_BASE="$(git -C "$REUSE_WT" rev-parse origin/main)"
  changelog_skip="$(live "$RESTACK_DOC" "$SKIP" "$REUSE_WT" main -)" || fixture_failed ordinary-changelog-skip
  assert_contains "$changelog_skip" 'restack=skip condition=version-only' 'the ordinary comparison excuses the combined changelog entries'
  hunk_rc=0
  hunk_out="$(candidate_op restack-conflict-push)" || hunk_rc=$?
  assert_eq "$hunk_rc $(jq -r '.refusal.key' <<<"$hunk_out")" '1 restack-conflict-validation' 'the changed resolution cannot reuse the old pass'
  printf 'conflict\n' > "$REUSE_MARKER"
  hunk_run="$(RESTACK_BASE_PIN="$REUSE_BASE" PATH="$TMP_ROOT/ci-bin:$PATH" live "$RESTACK_DOC" "$CONFLICT_COMMAND" "$REUSE_WT" main -)" || fixture_failed reuse-hunk-validation
  HUNK_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$hunk_run")"
  git -C "$REUSE_WT/tmp/fixture-origin.git" update-ref -d refs/heads/ken-1
  hunk_push="$(candidate_op restack-conflict-push)" || fixture_failed reuse-hunk-publication
  assert_eq "$(jq -r '.result | [.attempt.outcome, .attempt.commit, .stage] | @tsv' <<<"$hunk_push")" \
    "$(printf 'confirmed\t%s\t%s' "$REUSE_HEAD" "$HUNK_DIR")" 'the fresh pass authorizes publication of the new resolution'
done

echo '=== conflict reuse requires the current full command ==='
REUSE_WT="$(make_worktree conflict-full-command)" || fixture_failed reuse-full-worktree
full_settings="$REUSE_WT/kendex.settings.toml"
mkdir -p "$REUSE_WT/tmp"
awk '!/^DEV_VALIDATE_RANGE_CMD = /' "$full_settings" > "$REUSE_WT/tmp/full-settings"
mv -- "$REUSE_WT/tmp/full-settings" "$full_settings"
git -C "$REUSE_WT" config user.name t
git -C "$REUSE_WT" config user.email t@example.com
git -C "$REUSE_WT" config commit.gpgsign false
printf 'echo resolved\n' > "$REUSE_WT/guide.sh"
git -C "$REUSE_WT" add guide.sh
git -C "$REUSE_WT" commit -qm 'record the branch resolution'
"$RUNTIME" --state-dir "$REUSE_WT/tmp" state init --item KEN-1 --worktree "$REUSE_WT" >/dev/null || fixture_failed reuse-full-state
PRIOR_HEAD="$(git -C "$REUSE_WT" rev-parse HEAD)"
PRIOR_BASE="$(git -C "$REUSE_WT" rev-parse origin/main)"
printf 'conflict\n' > "$REUSE_WT/tmp/restack-conflict-KEN-1"
original_full="$(RESTACK_BASE_PIN="$PRIOR_BASE" live "$RESTACK_DOC" "$CONFLICT_COMMAND" "$REUSE_WT" main -)" || fixture_failed reuse-full-worker
PRIOR_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$original_full")"
full_record="$(live "$RESTACK_DOC" "$RECORD" "$REUSE_WT" main "$PRIOR_DIR")" || fixture_failed reuse-full-record
assert_eq "$(sed -n 's/^validate-mode=\([^ ]*\).* verdict=\([^ ]*\).*/\1 \2/p' <<<"$full_record")" \
  'full pass' 'the original conflict worker passed the full command'
printf 'conflict %s\n' "$PRIOR_HEAD" > "$REUSE_WT/tmp/restack-conflict-KEN-1"
git -C "$REUSE_WT" checkout -qb full-upstream origin/main
printf 'echo independent\n' > "$REUSE_WT/unrelated.sh"
git -C "$REUSE_WT" add unrelated.sh
git -C "$REUSE_WT" commit -qm 'advance upstream independently'
git -C "$REUSE_WT" update-ref refs/remotes/origin/main HEAD
git -C "$REUSE_WT" checkout -q ken-1
git -C "$REUSE_WT" rebase -q origin/main
REUSE_HEAD="$(git -C "$REUSE_WT" rev-parse HEAD)"
REUSE_BASE="$(git -C "$REUSE_WT" rev-parse origin/main)"
full_probe="$(candidate_op restack-conflict-check)" || fixture_failed reuse-full-probe
assert_eq "$(jq -r '.result.validation | [.status, .run_dir] | @tsv' <<<"$full_probe")" \
  "$(printf 'reused\t%s' "$PRIOR_DIR")" 'the clean candidate can reuse the current full command'
awk '/^DEV_VALIDATE_CMD = / {print "DEV_VALIDATE_CMD = \"false\""; n++; next}
  {print} END {if (n != 1) exit 1}' "$full_settings" > "$REUSE_WT/tmp/changed-full-settings"
mv -- "$REUSE_WT/tmp/changed-full-settings" "$full_settings"
full_probe="$(candidate_op restack-conflict-check)" || fixture_failed changed-full-probe
assert_eq "$(jq -r '.result.validation.status' <<<"$full_probe")" owed 'a changed full command needs fresh validation'
full_rc=0
full_push="$(candidate_op restack-conflict-push)" || full_rc=$?
assert_eq "$full_rc $(jq -r '.refusal.key' <<<"$full_push")" '1 restack-conflict-validation' \
  'the changed full command prevents publication before transport'
assert_eq "$([[ -d "$REUSE_WT/tmp/fixture-origin.git" ]] && echo sent || echo absent)" absent 'the full refusal reaches no transport'

echo '=== direct proof covers the committed snapshot from a staged docs run ==='
STAGED_DOCS_WT="$(make_worktree staged-docs)" || fixture_failed staged-docs-worktree
cat >> "$STAGED_DOCS_WT/kendex.settings.toml" <<'TOML'
DEV_VALIDATE_SELECTION_CMD = 'echo "validate: lanes=docs-worker selection=subset"'
TOML
git -C "$STAGED_DOCS_WT" config user.name t
git -C "$STAGED_DOCS_WT" config user.email t@example.com
git -C "$STAGED_DOCS_WT" config commit.gpgsign false
printf '# A staged guide\n' > "$STAGED_DOCS_WT/guide.md"
git -C "$STAGED_DOCS_WT" add guide.md
staged_head="$(git -C "$STAGED_DOCS_WT" rev-parse HEAD)"
staged_tree="$(git -C "$STAGED_DOCS_WT" write-tree)"
staged_base="$(git -C "$STAGED_DOCS_WT" rev-parse origin/main)"
"$RUNTIME" --state-dir "$STAGED_DOCS_WT/tmp" state init --item KEN-1 --worktree "$STAGED_DOCS_WT" >/dev/null || fixture_failed staged-docs-state
staged_docs="$(live "$RESTACK_DOC" "$RANGE" "$STAGED_DOCS_WT" main -)" || fixture_failed staged-docs-validation
staged_dir="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$staged_docs")"
staged_docs_record="$(live "$RESTACK_DOC" "$RECORD" "$STAGED_DOCS_WT" main "$staged_dir")" || fixture_failed staged-docs-record
assert_contains "$staged_docs_record" 'validate-mode=docs' 'the ordinary dev run validated the staged docs'
assert_contains "$staged_docs_record" 'scoped=true' 'the staged docs run used the selector'
staged_stage="$(op_live "$RESTACK_DOC" restack-stage "$STAGED_DOCS_WT" "$staged_dir")" || fixture_failed staged-docs-stage
[[ "$(jq -r '.result.stage' <<<"$staged_stage")" == "$staged_dir" ]] || fixture_failed staged-docs-stage
git -C "$STAGED_DOCS_WT" commit -qm 'commit the validated staged docs'
staged_candidate="$(git -C "$STAGED_DOCS_WT" rev-parse HEAD)"
[[ "$staged_candidate" != "$staged_head" && "$(git -C "$STAGED_DOCS_WT" rev-parse 'HEAD^{tree}')" == "$staged_tree" ]] ||
  fixture_failed staged-docs-tree
for need in restack submit; do
  staged_proof="$(cd "$STAGED_DOCS_WT" && "$RUNTIME" --state-dir "$STAGED_DOCS_WT/tmp" read-proof --item KEN-1 --need "$need" --head "$staged_candidate" --tree "$staged_tree" --base "$staged_base")" || fixture_failed staged-docs-proof
  assert_eq "$(jq -r '.result | [.proof, .rows[0].head, .rows[0].tree] | @tsv' <<<"$staged_proof")" \
    "$(printf 'complete\t%s\t%s' "$staged_head" "$staged_tree")" "$need accepts the staged docs pass after its identical tree is committed"
done

echo '=== a rewritten candidate can carry ordinary docs evidence ==='
for docs_case in code ordinary scoped; do
  REUSE_WT="$(make_worktree "conflict-docs-$docs_case")" || fixture_failed reuse-docs-worktree
  if [[ "$docs_case" == scoped ]]; then
    cat >> "$REUSE_WT/kendex.settings.toml" <<'TOML'
DEV_VALIDATE_SELECTION_CMD = 'if [ "$DEV_VALIDATE_SCOPED" = true ] && grep -Fxq "docs/restack-replay-fixture.md" "$DEV_VALIDATE_PATHS"; then echo "fixture: selector rejects the renamed Markdown path"; exit 1; fi; echo "validate: lanes=docs-worker selection=subset"'
TOML
  else
    printf 'DEV_VALIDATE_TEXT_CMD = "true"\n' >> "$REUSE_WT/kendex.settings.toml"
  fi
  git -C "$REUSE_WT" config user.name t
  git -C "$REUSE_WT" config user.email t@example.com
  git -C "$REUSE_WT" config commit.gpgsign false
  git -C "$REUSE_WT" checkout -qb docs-upstream origin/main
  printf '%s\n' '# Guide' '' 'Base text' > "$REUSE_WT/guide.md"
  git -C "$REUSE_WT" add guide.md
  git -C "$REUSE_WT" commit -qm 'add guide'
  git -C "$REUSE_WT" update-ref refs/remotes/origin/main HEAD
  git -C "$REUSE_WT" checkout -q ken-1
  git -C "$REUSE_WT" rebase -q origin/main
  printf '\nResolved text\n' >> "$REUSE_WT/guide.md"
  git -C "$REUSE_WT" add guide.md
  git -C "$REUSE_WT" commit -qm 'resolve guide text'
  "$RUNTIME" --state-dir "$REUSE_WT/tmp" state init --item KEN-1 --worktree "$REUSE_WT" >/dev/null || fixture_failed reuse-docs-state
  PRIOR_HEAD="$(git -C "$REUSE_WT" rev-parse HEAD)"
  PRIOR_BASE="$(git -C "$REUSE_WT" rev-parse origin/main)"
  printf 'conflict\n' > "$REUSE_WT/tmp/restack-conflict-KEN-1"
  prior="$(RESTACK_BASE_PIN="$PRIOR_BASE" live "$RESTACK_DOC" "$CONFLICT_COMMAND" "$REUSE_WT" main -)" || fixture_failed reuse-docs-validation
  PRIOR_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$prior")"
  docs_record="$(live "$RESTACK_DOC" "$RECORD" "$REUSE_WT" main "$PRIOR_DIR")" || fixture_failed reuse-docs-record
  assert_contains "$docs_record" 'validate-mode=docs' "the $docs_case fixture starts from a passing docs worker"
  if [[ "$docs_case" == scoped ]]; then
    assert_contains "$docs_record" 'scoped=true' 'the original docs worker used the scoped selector'
  fi
  stage="$(op_live "$RESTACK_DOC" restack-stage "$REUSE_WT" "$PRIOR_DIR")" || fixture_failed reuse-docs-stage
  [[ "$(jq -r '.result.stage' <<<"$stage")" == "$PRIOR_DIR" ]] || fixture_failed reuse-docs-stage
  printf 'conflict %s\n' "$PRIOR_HEAD" > "$REUSE_WT/tmp/restack-conflict-KEN-1"

  if [[ "$docs_case" == scoped ]]; then
    git -C "$REUSE_WT" checkout -q docs-upstream
    git -C "$REUSE_WT" commit -qm 'advance the base with an empty commit' --allow-empty
    git -C "$REUSE_WT" update-ref refs/remotes/origin/main HEAD
    git -C "$REUSE_WT" checkout -q ken-1
    git -C "$REUSE_WT" rebase -q origin/main
    REUSE_HEAD="$(git -C "$REUSE_WT" rev-parse HEAD)"
    REUSE_BASE="$(git -C "$REUSE_WT" rev-parse origin/main)"
    same_tree="$(git -C "$REUSE_WT" rev-parse 'HEAD^{tree}')"
    [[ "$REUSE_HEAD" != "$PRIOR_HEAD" && "$same_tree" == "$(git -C "$REUSE_WT" rev-parse "${PRIOR_HEAD}^{tree}")" ]] ||
      fixture_failed scoped-conflict-same-tree
    for skip_state in absent recorded; do
      if [[ "$skip_state" == recorded ]]; then
        skip_json="$(jq -cn --arg head "$REUSE_HEAD" --arg prior "$PRIOR_HEAD" --arg base "$REUSE_BASE" --arg run "$PRIOR_DIR" \
          '[{head:$head,validated_head:$prior,condition:"no-conflict",paths:[],conflict:{base:$base,run_dir:$run}}]')"
        "$RUNTIME" --state-dir "$REUSE_WT/tmp" state set --item KEN-1 /restack_skips "$skip_json" >/dev/null || fixture_failed scoped-conflict-same-tree-skip
      fi
      for need in restack submit; do
        same_proof="$(cd "$REUSE_WT" && "$RUNTIME" --state-dir "$REUSE_WT/tmp" read-proof --item KEN-1 --need "$need" --head "$REUSE_HEAD" --tree "$same_tree" --base "$REUSE_BASE")" || fixture_failed scoped-conflict-same-tree-proof
        assert_eq "$(jq -r '.result.proof' <<<"$same_proof")" missing \
          "$need still owes scoped docs proof after an equal-tree conflict rewrite with the skip $skip_state"
      done
    done
  fi

  git -C "$REUSE_WT" checkout -q docs-upstream
  docs_path=script.sh
  if [[ "$docs_case" != code ]]; then
    docs_path=docs/restack-replay-fixture.md
    mkdir -p "$REUSE_WT/docs"
  fi
  git -C "$REUSE_WT" mv guide.md "$docs_path"
  git -C "$REUSE_WT" commit -qm 'move the resolved guide'
  git -C "$REUSE_WT" update-ref refs/remotes/origin/main HEAD
  git -C "$REUSE_WT" checkout -q ken-1
  git -C "$REUSE_WT" rebase -q origin/main
  REUSE_HEAD="$(git -C "$REUSE_WT" rev-parse HEAD)"
  REUSE_BASE="$(git -C "$REUSE_WT" rev-parse origin/main)"
  assert_eq "$(git -C "$REUSE_WT" diff --name-only "$REUSE_BASE" "$REUSE_HEAD")" "$docs_path" \
    'the clean replay applies the resolution at the renamed path'
  run_dirs_before="$(find "$REUSE_WT/tmp" -name 'dev-validate-*' -type d | sort)"
  probe="$(candidate_op restack-conflict-check)" || fixture_failed reuse-docs-probe
  if [[ "$docs_case" == ordinary ]]; then
    assert_eq "$(jq -r '.result.validation | [.status, .run_dir] | @tsv' <<<"$probe")" \
      "$(printf 'reused\t%s' "$PRIOR_DIR")" 'the ordinary docs command covers the renamed Markdown file'
    docs_push="$(candidate_op restack-conflict-push)" || fixture_failed reuse-docs-push
    assert_eq "$(jq -r '.result | [.attempt.outcome, .attempt.commit, .stage] | @tsv' <<<"$docs_push")" \
      "$(printf 'confirmed\t%s\t%s' "$REUSE_HEAD" "$PRIOR_DIR")" 'the docs candidate publishes with the original ordinary run'
    expected_docs_proof=complete
  else
    assert_eq "$(jq -r '.result.validation.status' <<<"$probe")" owed "the $docs_case replay owes fresh validation"
    docs_rc=0
    docs_push="$(candidate_op restack-conflict-push)" || docs_rc=$?
    assert_eq "$docs_rc $(jq -r '.refusal.key' <<<"$docs_push")" '1 restack-conflict-validation' \
      "the $docs_case replay cannot publish with the earlier docs pass"
    assert_eq "$([[ -d "$REUSE_WT/tmp/fixture-origin.git" ]] && echo sent || echo absent)" absent 'the docs refusal reaches no transport'

    # A skip saved by the earlier writer must still pass the current proof reader.
    skip_json="$(jq -cn --arg head "$REUSE_HEAD" --arg prior "$PRIOR_HEAD" --arg base "$REUSE_BASE" --arg run "$PRIOR_DIR" \
      '[{head:$head,validated_head:$prior,condition:"no-conflict",paths:[],conflict:{base:$base,run_dir:$run}}]')"
    "$RUNTIME" --state-dir "$REUSE_WT/tmp" state set --item KEN-1 /restack_skips "$skip_json" >/dev/null || fixture_failed reuse-docs-skip
    expected_docs_proof=missing
  fi
  reuse_tree="$(git -C "$REUSE_WT" rev-parse 'HEAD^{tree}')"
  for need in restack submit; do
    docs_proof="$(cd "$REUSE_WT" && "$RUNTIME" --state-dir "$REUSE_WT/tmp" read-proof --item KEN-1 --need "$need" --head "$REUSE_HEAD" --tree "$reuse_tree" --base "$REUSE_BASE")" || fixture_failed reuse-docs-proof
    assert_eq "$(jq -r '.result.proof' <<<"$docs_proof")" "$expected_docs_proof" "$need reads the $docs_case replay as $expected_docs_proof"
  done
  assert_eq "$(find "$REUSE_WT/tmp" -name 'dev-validate-*' -type d | sort)" "$run_dirs_before" \
    'the docs probe, publication request and proof reads start no run'

  if [[ "$docs_case" == scoped ]]; then
    fresh_rc=0
    fresh="$(RESTACK_BASE_PIN="$REUSE_BASE" live "$RESTACK_DOC" "$CONFLICT_COMMAND" "$REUSE_WT" main -)" || fresh_rc=$?
    fresh_dir="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$fresh")"
    fresh_record="$(live "$RESTACK_DOC" "$RECORD" "$REUSE_WT" main "$fresh_dir")" || fixture_failed reuse-scoped-docs-fresh
    assert_eq "$fresh_rc $(sed -n 's/^validate-mode=\([^ ]*\).* verdict=\([^ ]*\).*/\1 \2/p' <<<"$fresh_record")" \
      '1 docs FAILING' 'the fresh scoped docs worker fails on the renamed Markdown path'
    assert_file_contains "$fresh_dir/log" 'fixture: selector rejects the renamed Markdown path' \
      'the fresh run received the candidate path in its selection'
  fi
done

echo '=== guarded restack reports the exact base across a conflict and retry ==='
assert_contains "$(command_at "$RESTACK_DOC" 'worktree create [ISSUE] --restack')" \
  '--report-disposition' 'the workflow requests the base on create'
assert_contains "$(command_at "$RESTACK_DOC" 'worktree restack continue')" \
  '--report-disposition' 'the workflow requests the base on continue'
BASE_MAIN="$TMP_ROOT/base-main"
BASE_WT="$TMP_ROOT/base-wt"
BASE_ORIGIN="$TMP_ROOT/base-origin"
WORKTREE="$REPO_ROOT/skills/worktree/scripts/worktree"
git init -q --bare "$BASE_ORIGIN"
git -C "$BASE_ORIGIN" config gc.auto 0
git -C "$BASE_ORIGIN" config maintenance.auto false
git init -q -b main "$BASE_MAIN"
git -C "$BASE_MAIN" config gc.auto 0
git -C "$BASE_MAIN" config maintenance.auto false
git -C "$BASE_MAIN" config commit.gpgsign false
git -C "$BASE_MAIN" config user.name t
git -C "$BASE_MAIN" config user.email t@example.com
git -C "$BASE_MAIN" commit -q --allow-empty -m base
git -C "$BASE_MAIN" branch develop
git -C "$BASE_MAIN" remote add origin "$BASE_ORIGIN"
git -C "$BASE_MAIN" push -q origin main develop
git -C "$BASE_MAIN" remote set-head origin main
git -C "$BASE_MAIN" worktree add -qb ken-1 "$BASE_WT"
printf 'worker\n' > "$BASE_WT/conflict.rs"
git -C "$BASE_WT" add conflict.rs
git -C "$BASE_WT" commit -qm worker
git -C "$BASE_MAIN" checkout -q develop
printf 'upstream\n' > "$BASE_MAIN/conflict.rs"
git -C "$BASE_MAIN" add conflict.rs
git -C "$BASE_MAIN" commit -qm upstream
git -C "$BASE_MAIN" push -q origin develop
git -C "$BASE_MAIN" checkout -q main
base_rc=0
(cd "$BASE_MAIN" && WORKTREE_DEFAULT_BRANCH=develop "$WORKTREE" create KEN-1 --restack --report-disposition) \
  >"$TMP_ROOT/base-pause.out" 2>"$TMP_ROOT/base-pause.err" || base_rc=$?
assert_eq "$base_rc $(git -C "$BASE_WT" diff --name-only --diff-filter=U)" '1 conflict.rs' 'the restack pauses on develop although origin/HEAD names main'
printf 'resolved\n' > "$BASE_WT/conflict.rs"
git -C "$BASE_WT" add conflict.rs
(cd "$BASE_MAIN" && "$WORKTREE" restack continue "$BASE_WT" --report-disposition) \
  >"$TMP_ROOT/base-continue.out" 2>"$TMP_ROOT/base-continue.err" || fixture_failed base-continue
assert_eq "$(sed -n 's/^restack-base: //p' "$TMP_ROOT/base-continue.err")" \
  "$(git -C "$BASE_MAIN" rev-parse develop)" 'continue reports the original pinned default commit'
git -C "$BASE_MAIN" checkout -q develop
git -C "$BASE_MAIN" commit -q --allow-empty -m advanced
git -C "$BASE_MAIN" push -q origin develop
git -C "$BASE_MAIN" checkout -q main
(cd "$BASE_MAIN" && WORKTREE_DEFAULT_BRANCH=develop "$WORKTREE" create KEN-1 --restack --report-disposition) \
  >"$TMP_ROOT/base-retry.out" 2>"$TMP_ROOT/base-retry.err" || fixture_failed base-retry
assert_eq "$(sed -n 's/^restack-base: //p' "$TMP_ROOT/base-retry.err")" \
  "$(git -C "$BASE_MAIN" rev-parse develop)" 'a clean retry reports the advanced base commit'
assert_eq "$(cat "$TMP_ROOT/base-retry.out")" "$BASE_WT" 'the clean create still returns the worktree path on stdout'

# A docs-only branch resolves docs at the restack's base, and the document's
# range start runs it as docs to a pass: no CI read, so no gh stands in.
DOCS_WT="$(make_worktree docs-restack)" || fixture_failed docs-worktree
printf 'note\n' > "$DOCS_WT/note.md"
git -C "$DOCS_WT" add note.md
git -C "$DOCS_WT" -c user.name=t -c user.email=t@example.com commit -q -m note
printf 'DEV_VALIDATE_SELECTION_CMD = "echo selection=subset"\n' >> "$DOCS_WT/kendex.settings.toml"
DOCS_RESOLVED="$(live "$RESTACK_DOC" "$RESOLVE" "$DOCS_WT" main -)" || fixture_failed docs-resolve
assert_eq "$DOCS_RESOLVED" validate-mode=docs 'a docs-only restack resolves docs'
DOCS_OUT="$(live "$RESTACK_DOC" "$RANGE" "$DOCS_WT" main -)" || true
DOCS_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$DOCS_OUT")"
DOCS_RECORD="$(live "$RESTACK_DOC" "$RECORD" "$DOCS_WT" main "$DOCS_DIR")" || fixture_failed docs-record
assert_eq "$(sed -n 's/^state=done .*\(validate=[A-Za-z-]*\).*$/\1/p' <<<"$DOCS_OUT") ${DOCS_RECORD%% *}" \
  'validate=pass validate-mode=docs' "the document's range start runs a docs-only head as docs to a pass"

SUBMIT_DOC="$REPO_ROOT/skills/orch/workflows/submit-pr.md"
# The publisher's trusted checkout, apart from every worker worktree: its
# installed runtime reads the proof the worker's runs left in the item's
# record.
PUBLISHER="$TMP_ROOT/publisher"
git init -q -b main "$PUBLISHER"
install_skills "$PUBLISHER"
submit_fence() { # NEEDLE
  awk -v needle="$1" '
    /^[[:space:]]*```bash/ {inside=1; block=""; next}
    /^[[:space:]]*```/ && inside {if (index(block, needle)) {printf "%s", block; found=1; exit} inside=0}
    inside {block=block $0 ORS}
    END {if (!found) exit 2}
  ' "$SUBMIT_DOC"
}

submit_ci_fence() { # NEEDLE
  local block
  block="$(submit_fence "$1")" || return 2
  block="${block//\[BASE_BRANCH_FROM_PREVIOUS_COMMAND\]/main}"
  block="${block//\[PUBLISHER_ROOT\]/$PUBLISHER}"
  block="${block//\[WORKTREE_PATH\]/$CI_WT}"
  block="${block//\[PR_NUMBER\]/42}"
  block="${block//\[ISSUE_ID\]/KEN-1}"
  printf '%s\n' "$block"
}

submit_ci_fences() { # NEEDLES...
  local needle
  for needle in "$@"; do
    submit_ci_fence "$needle" || return 2
  done
}

run_submit_ci() { # BLOCK LIVE_BASE LIVE_HEAD RETARGET REPLY PRIOR_MODE
  (cd "$CI_WT" && env -u ORCH_PR_ORDER -u DEV_VALIDATE_CI_CONTEXT "${INSTALL[@]}" \
    PATH="$TMP_ROOT/ci-bin:$PATH" ORCH_STATE_DIR="$CI_WT/tmp" \
    SUBMIT_HEAD="$CI_HEAD" SUBMIT_VALIDATE_MODE="$6" SUBMIT_CI_BASE= SUBMIT_CI_REPLY="$5" \
    SUBMIT_FIXTURE_BASE="$2" SUBMIT_FIXTURE_HEAD="$3" SUBMIT_FIXTURE_RETARGET="$4" \
    "$BASH" -euo pipefail -c "$1")
}

# Exercise the actual submit guard for the empty required-set results of
# verify-pr. Pending validation may come from a dev receipt or submit's run.
submit_empty_check() { # SOURCE MODE VERDICT
  local block binding reply mode="$2"
  block="$(submit_fence 'SUBMIT_CI_EMPTY=')" || return 2
  if [[ "$1" == run ]]; then
    binding="$(submit_fence 'SUBMIT_VALIDATE_RECORD=')" || return 2
    binding="${binding//.agents\/skills\/orch\/scripts\//$REPO_ROOT/skills/orch/scripts/}"
    binding="${binding//\[RUN_DIR\]/$CI_DIR}"
    block="$binding"$'\n'"$block"
    mode=
  fi
  reply="$(jq -cn --arg verdict "$3" '{result:{status:"complete",verdict:$verdict,checks:[]}}')" || return 2
  # The record read runs the built runtime from its cache, which
  # AGENT_RUNTIME_CACHE names, else XDG_CACHE_HOME, else HOME's ~/.cache; an
  # empty value falls through to the next.
  env -i PATH="$PATH" HOME="$HOME" AGENT_RUNTIME_CACHE="${AGENT_RUNTIME_CACHE-}" XDG_CACHE_HOME="${XDG_CACHE_HOME-}" \
    SUBMIT_CANDIDATE_HEAD="$CI_HEAD" SUBMIT_VALIDATE_MODE="$mode" SUBMIT_CI_REPLY="$reply" "$BASH" -euc "$block"
}
for verdict in none pass; do
  for source in receipt run; do
    empty_rc=0
    submit_empty_check "$source" ci "$verdict" 2> "$TMP_ROOT/submit-empty.err" || empty_rc=$?
    assert_eq "$empty_rc $(sed -n 's/^submit-pr: ci-uncovered cause=//p' "$TMP_ROOT/submit-empty.err")" \
      '1 no-required-ci' "a pending ci $source blocks submit on an empty $verdict verdict"
  done
  empty_rc=0
  submit_empty_check receipt full "$verdict" || empty_rc=$?
  assert_eq "$empty_rc" 0 "completed local validation admits an empty $verdict verdict"
done

# Execute the live coverage block before the workflow's actual arm command.
# Only GitHub's mutation is replaced, so the read still uses ci_admission.
SUBMIT_ARM="$TMP_ROOT/submit-arm"
cat >"$SUBMIT_ARM" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$*"
SH
chmod +x "$SUBMIT_ARM"
submit_arm_check() { # LIVE_BASE HEAD RETARGET
  local coverage arm
  coverage="$(submit_ci_fence 'submit_ci_identity()')" || return 2
  arm="$(submit_ci_fence 'pr-merge [PR_NUMBER] --auto --expected-head [HEAD_SHA]')" || return 2
  arm="${arm//.agents\/skills\/github\/scripts\/github.sh/$SUBMIT_ARM}"
  arm="${arm//\[HEAD_SHA\]/$CI_HEAD}"
  run_submit_ci "$coverage"$'\n'"$arm" "$1" "$2" "$3" '' ci
}
for scenario in covered retargeted unreadable retarget-during-read moved-head; do
  base=main head="$CI_HEAD" retarget= arm_rc=0
  case "$scenario" in
    covered) expected="0 -C $CI_WT pr-merge 42 --auto --expected-head $CI_HEAD" ;;
    retargeted) base=uncovered; expected='1 live-ci-coverage-unconfirmed' ;;
    unreadable) base=unreadable; expected='1 live-ci-coverage-unconfirmed' ;;
    retarget-during-read) retarget="$TMP_ROOT/submit-retargeted"; expected='1 live-pr-coverage-unconfirmed' ;;
    moved-head) head="$(git -C "$CI_WT" rev-parse HEAD^)"; expected='1 live-pr-coverage-unconfirmed' ;;
  esac
  arm_output="$(submit_arm_check "$base" "$head" "$retarget" 2> "$TMP_ROOT/submit-arm.err")" || arm_rc=$?
  arm_cause="$(sed -n 's/^submit-pr: ci-uncovered cause=//p' "$TMP_ROOT/submit-arm.err")"
  assert_eq "$arm_rc ${arm_output:-$arm_cause}" "$expected" "the $scenario PR can arm only with live CI coverage on the validated head"
done

# Route a settled required check through both post-wait fences. A stable
# retarget to the other covered base would also resolve to CI, but that
# branch's requirements were never checked by the waiter.
POSTWAIT="$(submit_ci_fences 'verification-head-unproved' 'SUBMIT_CI_BASE=' 'submit_ci_identity()')" || fixture_failed post-wait-fences
POSTWAIT+=$'\n''printf "merge-admitted %s %s\n" "$SUBMIT_HEAD" "$SUBMIT_VALIDATE_MODE"'
submit_ci_reply() { # VERIFIED_HEAD
  jq -cn --arg head "$1" '{result:{head:$head,base:"main",status:"complete",verdict:"pass",checks:[{name:"CI",bucket:"pass"}]}}'
}
SUBMIT_REPLY="$(submit_ci_reply "$CI_HEAD")"
for base in main other; do
  if [[ "$base" == main ]]; then
    expected="0 merge-admitted $CI_HEAD ci"
  else
    expected='1 live-pr-coverage-unconfirmed'
  fi
  post_rc=0
  post_output="$(run_submit_ci "$POSTWAIT" "$base" "$CI_HEAD" '' "$SUBMIT_REPLY" ci 2> "$TMP_ROOT/submit-post.err")" || post_rc=$?
  post_cause="$(sed -n 's/^submit-pr: ci-uncovered cause=//p' "$TMP_ROOT/submit-post.err")"
  assert_eq "$post_rc ${post_output:-$post_cause}" "$expected" "post-wait coverage binds the verifier's base when live base is $base"
done

# Simulate a workflow-owned replacement commit. An unsolicited verdict for
# it cannot move the binding. The replacement's recorded validation can.
"$RUNTIME" --state-dir "$CI_WT/tmp" state init --item KEN-1 --worktree "$CI_WT" >/dev/null || fixture_failed replacement-state
printf '# replacement\n' >> "$CI_WT/check.sh"
git -C "$CI_WT" add check.sh
git -C "$CI_WT" -c user.name=t -c user.email=t@example.com commit -q -m replacement
REPLACEMENT_HEAD="$(git -C "$CI_WT" rev-parse HEAD)"
SUBMIT_REPLY="$(submit_ci_reply "$REPLACEMENT_HEAD")"
post_rc=0
run_submit_ci "$POSTWAIT" main "$REPLACEMENT_HEAD" '' "$SUBMIT_REPLY" full 2> "$TMP_ROOT/submit-post.err" || post_rc=$?
assert_eq "$post_rc $(sed -n 's/^submit-pr: ci-uncovered cause=//p' "$TMP_ROOT/submit-post.err")" \
  '1 verification-head-unproved' 'a replacement verdict alone cannot update accepted validation'

REPLACEMENT_OUT="$(PATH="$TMP_ROOT/ci-bin:$PATH" live "$RESTACK_DOC" "$CI_COMMAND" "$CI_WT" main -)" || fixture_failed replacement-validation
REPLACEMENT_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$REPLACEMENT_OUT")"
STAGE="$(op_live "$RESTACK_DOC" restack-stage "$CI_WT" "$REPLACEMENT_DIR")" || fixture_failed replacement-stage
[[ "$(jq -r '.result.stage' <<<"$STAGE")" == "$REPLACEMENT_DIR" ]] || fixture_failed replacement-stage-recorded
REFRESH="$(submit_ci_fences 'SUBMIT_CANDIDATE_HEAD=' 'read-proof --item' '<<<"$SUBMIT_PROOF")" || exit 1' 'SUBMIT_HEAD="$SUBMIT_CANDIDATE_HEAD"')" || fixture_failed replacement-fences
post_rc=0
post_output="$(run_submit_ci "$REFRESH"$'\n'"$POSTWAIT" main "$REPLACEMENT_HEAD" '' "$SUBMIT_REPLY" full)" || post_rc=$?
assert_eq "$post_rc $post_output" "0 merge-admitted $REPLACEMENT_HEAD ci" 'the accepted replacement proof updates both the head and validation mode'
echo '=== a declared selector publishes only on a worker pass the installed reader answers ==='
# A worker worktree whose candidate declares a selector; the publisher's
# checkout declares none. A publisher whose reader predates worker_pass
# answers every pending row without it.
GATE_WT="$TMP_ROOT/worker-gate"
cp -R "$CI_WT" "$GATE_WT"
rm -rf -- "${GATE_WT:?}/tmp"
"$RUNTIME" --state-dir "$GATE_WT/tmp" state init --item KEN-1 --worktree "$GATE_WT" >/dev/null || fixture_failed gate-state
cat >> "$GATE_WT/kendex.settings.toml" <<'TOML'
DEV_VALIDATE_SELECTION_CMD = 'if test "$DEV_VALIDATE_SCOPED" = true; then echo "validate: lanes=worker selection=subset"; echo ran >> tmp/gate-selected; else echo selection=subset; fi'
TOML
STALE_PUBLISHER="$TMP_ROOT/stale-publisher"
git init -q -b main "$STALE_PUBLISHER"
mkdir -p "$STALE_PUBLISHER/.agents/skills/orch/scripts"
printf '#!/usr/bin/env bash\nset -o pipefail\n"%s" "$@" | jq -c "del(.result.rows[]?.worker_pass)"\n' \
  "$REPO_ROOT/skills/orch/scripts/orch-runtime" > "$STALE_PUBLISHER/.agents/skills/orch/scripts/orch-runtime"
printf '#!/usr/bin/env bash\nexec "%s" "$@"\n' "$REPO_ROOT/skills/orch/scripts/orch-env" > "$STALE_PUBLISHER/.agents/skills/orch/scripts/orch-env"
chmod +x "$STALE_PUBLISHER/.agents/skills/orch/scripts/orch-runtime" "$STALE_PUBLISHER/.agents/skills/orch/scripts/orch-env"
GATE_HEAD="$(git -C "$GATE_WT" rev-parse HEAD)"
GATE_TREE="$(git -C "$GATE_WT" rev-parse 'HEAD^{tree}')"
GATE_BASE="$(git -C "$GATE_WT" rev-parse origin/main)"
gate_env() { # COMMAND... — run in the worker worktree with no caller DEV_VALIDATE_* settings
  (cd "$GATE_WT" && env -u ORCH_PR_ORDER -u DEV_VALIDATE_CI_CONTEXT -u DEV_VALIDATE_SELECTION_CMD \
    -u DEV_VALIDATE_CMD -u DEV_VALIDATE_RANGE_CMD "${INSTALL[@]}" PATH="$TMP_ROOT/ci-bin:$PATH" \
    ORCH_STATE_DIR="$GATE_WT/tmp" "$@")
}
# submit_gate PUBLISHER — § 1.1's candidate, proof gate and mode binding as
# submit-pr.md writes them, read by PUBLISHER's installed runtime.
submit_gate() {
  local block needle fence
  block=
  for needle in 'SUBMIT_CANDIDATE_HEAD=' 'read-proof --item' '<<<"$SUBMIT_PROOF")" || exit 1' 'SUBMIT_HEAD="$SUBMIT_CANDIDATE_HEAD"'; do
    fence="$(submit_fence "$needle")" || return 2
    block+="$fence"$'\n'
  done
  block="${block//\[BASE_BRANCH_FROM_PREVIOUS_COMMAND\]/main}"
  block="${block//\[PUBLISHER_ROOT\]/$1}"
  block="${block//\[WORKTREE_PATH\]/$GATE_WT}"
  block="${block//\[ISSUE_ID\]/KEN-1}"
  gate_env "$BASH" -euo pipefail -c "$block"$'\n''printf "admitted %s %s\n" "$SUBMIT_HEAD" "$SUBMIT_VALIDATE_MODE"'
}
# restack_gate PUBLISHER — merge-pr-restack.md's clean restack worker gate.
restack_gate() {
  local block
  block="$(awk '
    /^[[:space:]]*```bash/ {inside=1; block=""; next}
    /^[[:space:]]*```/ && inside {if (index(block, "RESTACK_WORKER_PROOF=")) {printf "%s", block; found=1; exit} inside=0}
    inside {block=block $0 ORS}
    END {if (!found) exit 2}
  ' "$RESTACK_DOC")" || return 2
  block="${block//\[MAIN_REPO_ROOT\]/$1}"
  block="${block//\[ISSUE\]/KEN-1}"
  block="${block//\[RESTACK_TREE\]/$GATE_TREE}"
  block="${block//\[RESTACK_HEAD\]/$GATE_HEAD}"
  block="${block//\[RESTACK_BASE\]/$GATE_BASE}"
  gate_env "$BASH" -euo pipefail -c "$block" >/dev/null
}
# A CI-only pending row at the exact tree: the clean restack record.
GATE_PENDING="$(PATH="$TMP_ROOT/ci-bin:$PATH" live "$RESTACK_DOC" "$CI_COMMAND" "$GATE_WT" main -)" || fixture_failed gate-pending
GATE_PENDING_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$GATE_PENDING")"
op_live "$RESTACK_DOC" restack-stage "$GATE_WT" "$GATE_PENDING_DIR" >/dev/null || fixture_failed gate-pending-stage
gate_rc=0
submit_gate "$PUBLISHER" >/dev/null 2>&1 || gate_rc=$?
assert_eq "$gate_rc" 1 'a CI-only pending row cannot publish a declared selector candidate'
gate_rc=0
restack_gate "$PUBLISHER" || gate_rc=$?
assert_eq "$gate_rc" 1 'a CI-only pending row cannot publish a declared selector restack'
# The worker's admitted run, started as the validation-only round's brief
# names it.
GATE_ROUND="$("$RUNTIME" --state-dir "$GATE_WT/tmp" op --item KEN-1 --request-json '{"op":"begin-round","kind":"dev"}' | jq -er '.result.report.round_id')" || fixture_failed gate-round
GATE_RUN_ID="$("$RUNTIME" --state-dir "$GATE_WT/tmp" op --item KEN-1 --request-json "$(jq -cn --arg round "$GATE_ROUND" '{op:"record-validation-admission",round_id:$round}')" | jq -er '.result.report.run_id')" || fixture_failed gate-admission
GATE_START="$(submit_fence 'validate entry --worktree [WORKTREE_PATH] --validate-mode ci --base [PUBLISH_BASE] --run-id [RUN_ID]')" || fixture_failed gate-start-fence
GATE_START="${GATE_START//.agents\/skills\/orch\/scripts\//$REPO_ROOT/skills/orch/scripts/}"
GATE_START="${GATE_START//\[WORKTREE_PATH\]/$GATE_WT}"
GATE_START="${GATE_START//\[PUBLISH_BASE\]/$GATE_BASE}"
GATE_START="${GATE_START//\[RUN_ID\]/$GATE_RUN_ID}"
GATE_RUN="$(gate_env "$BASH" -euo pipefail -c "${GATE_START%$'\n'} --poll 1")" || fixture_failed gate-worker-run
GATE_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\) .*$/\1/p' <<<"$GATE_RUN")"
assert_contains "$(live "$RESTACK_DOC" "$RECORD" "$GATE_WT" main "$GATE_DIR")" 'verdict=pending' 'the admitted worker run leaves required CI pending'
assert_eq "$(cat "$GATE_WT/tmp/gate-selected")" ran 'the admitted worker run executes the candidate selector once'
gate_rc=0
GATE_OUT="$(submit_gate "$PUBLISHER")" || gate_rc=$?
assert_eq "$gate_rc $GATE_OUT" "0 admitted $GATE_HEAD ci" "the installed reader's worker pass publishes the exact candidate"
gate_rc=0
restack_gate "$PUBLISHER" || gate_rc=$?
assert_eq "$gate_rc" 0 "the installed reader's worker pass publishes the exact restacked tree"
assert_eq "$(cat "$GATE_WT/tmp/gate-selected")" ran 'publication reads the pass without running the selector again'
gate_rc=0
submit_gate "$STALE_PUBLISHER" >/dev/null 2>&1 || gate_rc=$?
assert_eq "$gate_rc" 1 'a publisher whose reader predates worker_pass holds the candidate'
gate_rc=0
restack_gate "$STALE_PUBLISHER" || gate_rc=$?
assert_eq "$gate_rc" 1 'a publisher whose reader predates worker_pass holds the restack'
echo '=== step 3 proof: the block prints the reader reply and holds a missing answer ==='
# merge_proof DOC WT [merge|submit] — run DOC's restack proof block for the
# pushed HEAD of WT, reached by the merge caller (steps 1-4) or by
# submission's steps the submit workflow names, which push first; prints the
# block's output, then merge-admitted where it exits 0.
merge_proof() {
  local block doc="$1" wt="$2" first=0 last=9 range published
  if [[ "${3:-merge}" == submit ]]; then
    range="$(sed -n '/worktree-push-base-conflict/ {s/.*steps \([0-9]\)-\([0-9]\).*/\1 \2/p;}' "$SUBMIT_DOC" | head -n 1)"
    [[ "$range" =~ ^[0-9]\ [0-9]$ ]] || return 2
    read -r first last <<<"$range"
    op_live "$doc" restack-push "$wt" - > "$TMP_ROOT/submit-push.out" || return $?
    published="$(live "$doc" "$HEAD_READ" "$wt" - "$TMP_ROOT/submit-push.out")" || return $?
  else
    published="$(git -C "$wt" rev-parse HEAD)" || return $?
  fi
  block="$(awk -v first="$first" -v last="$last" '
    /^[0-9]+\. / {step=$1+0}
    /^   ```bash/ {inside=1; block=""; next}
    /^   ```/ && inside {if (step >= first && step <= last && index(block, "RESTACK_SKIPS=")) {printf "%s", block; exit} inside=0}
    inside {block=block $0 ORS}
  ' "$doc")"
  [[ -n "$block" ]] || return 2
  block="${block//.agents\/skills\/orch\/scripts\//$REPO_ROOT/skills/orch/scripts/}"
  block="${block//\[STATE_KEY\]/KEN-1}"
  block="${block//\[PREPARED_HEAD\]/$published}"
  block="${block//\[WORKTREE_PATH\]/$wt}"
  block="${block//\[BASE_BRANCH\]/main}"
  (cd "$wt" && env -u ORCH_STATE_DIR -u DEV_VALIDATE_CI_CONTEXT -u DEV_VALIDATE_SELECTION_CMD \
    -u ORCH_PR_ORDER "${INSTALL[@]}" WORKTREE_CLI="$NETWORK_PUSH" "$BASH" -euo pipefail -c "$block"$'\n''echo merge-admitted')
}
# record_skip WT LINE — the skip a restack check's line names, recorded on the
# item through the runtime's restack-skip step.
record_skip() {
  local head condition validated paths entry request
  head="$(sed -n 's/.* head=\([^ ]*\).*/\1/p' <<<"$2")"
  condition="$(sed -n 's/.* condition=\([^ ]*\).*/\1/p' <<<"$2")"
  validated="$(sed -n 's/.* validated-head=\([^ ]*\).*/\1/p' <<<"$2")"
  paths="$(sed -n 's/.* paths=\([^ ]*\).*/\1/p' <<<"$2")"
  [[ -n "$head" && -n "$validated" ]] || fixture_failed proof-skip
  entry="$1/tmp/restack-skip-KEN-1.json"
  jq -n --arg head "$head" --arg condition "$condition" --arg validated "$validated" --arg paths "$paths" \
    '{head: $head, condition: $condition, validated_head: $validated, paths: (if $paths == "none" then [] else ($paths | split(",")) end)}' \
    > "$entry" || fixture_failed proof-skip-entry
  request="$(jq -cn --arg file "$entry" '{op: "record-pr-progress", step: "restack-skip", file: $file}')" ||
    fixture_failed proof-skip-request
  "$RUNTIME" --state-dir "$1/tmp" op --item KEN-1 --request-json "$request" >/dev/null || fixture_failed proof-skip-write
}
PROOF_WT="$TMP_ROOT/proof"
git init -q -b ken-1 "$PROOF_WT"
git -C "$PROOF_WT" config gc.auto 0
git -C "$PROOF_WT" config maintenance.auto false
printf 'base\n' > "$PROOF_WT/base.txt"
git -C "$PROOF_WT" add base.txt
git -C "$PROOF_WT" -c user.name=t -c user.email=t@example.com commit -q -m base
git -C "$PROOF_WT" update-ref refs/remotes/origin/main HEAD
printf 'branch\n' > "$PROOF_WT/branch.txt"
git -C "$PROOF_WT" add branch.txt
git -C "$PROOF_WT" -c user.name=t -c user.email=t@example.com commit -q -m branch
# A full battery that fails while the marker stands, so one declaration
# records both a pass and a later failure.
printf '[env]\nDEV_VALIDATE_CMD = "test ! -e %s"\nDEV_VALIDATE_TIMEOUT_SECS = "20"\n' "$TMP_ROOT/proof-fail" > "$PROOF_WT/kendex.settings.toml"
printf 'kendex.settings.toml\ntmp/\n' >> "$(git -C "$PROOF_WT" rev-parse --path-format=absolute --git-path info/exclude)"
install_skills "$PROOF_WT"
"$RUNTIME" --state-dir "$PROOF_WT/tmp" state init --item KEN-1 --worktree "$PROOF_WT" >/dev/null || fixture_failed proof-state
OUT="$(cd "$PROOF_WT" && env -u DEV_VALIDATE_CI_CONTEXT -u ORCH_PR_ORDER "${INSTALL[@]}" "$RUNTIME" validate entry --worktree "$PROOF_WT" --poll 1)" || fixture_failed proof-pass
VALIDATED_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\).*/\1/p' <<<"$OUT")"
op_live "$RESTACK_DOC" restack-stage "$PROOF_WT" "$VALIDATED_DIR" > "$TMP_ROOT/proof-stage.out" || fixture_failed proof-stage
[[ "$(jq -r '.result.stage' "$TMP_ROOT/proof-stage.out")" == "$VALIDATED_DIR" ]] || fixture_failed proof-stage-recorded
# Move the base and restack the branch onto it, then record the skip the
# real check prints for the restacked head.
git -C "$PROOF_WT" checkout -qb base-update origin/main
printf 'base changed\n' > "$PROOF_WT/base-next.txt"
git -C "$PROOF_WT" add base-next.txt
git -C "$PROOF_WT" -c user.name=t -c user.email=t@example.com commit -q -m base-update
git -C "$PROOF_WT" update-ref refs/remotes/origin/main HEAD
git -C "$PROOF_WT" checkout -q ken-1
git -C "$PROOF_WT" -c user.name=t -c user.email=t@example.com rebase -q origin/main
SKIP_LINE="$(live "$RESTACK_DOC" "$SKIP" "$PROOF_WT" main -)" || fixture_failed proof-skip-check
record_skip "$PROOF_WT" "$SKIP_LINE"
for route in merge submit; do
  proof_rc=0
  OUT="$(merge_proof "$RESTACK_DOC" "$PROOF_WT" "$route")" || proof_rc=$?
  assert_eq "$proof_rc ${OUT##*$'\n'} $(head -n 1 <<<"$OUT" | jq -r '.result.proof, .result.skip.head' | paste -sd ' ' -)" \
    "0 merge-admitted complete $(git -C "$PROOF_WT" rev-parse HEAD)" \
    "the $route route prints a complete reply through the restacked head's skip and admits the merge"
done
# A later run at the restacked tree that did not pass, recorded by the same
# stage request, voids the skip's proof.
touch "$TMP_ROOT/proof-fail"
OUT="$(cd "$PROOF_WT" && env -u DEV_VALIDATE_CI_CONTEXT -u ORCH_PR_ORDER "${INSTALL[@]}" "$RUNTIME" validate entry --worktree "$PROOF_WT" --poll 1)" || true
FAILED_DIR="$(sed -n 's/^state=started run-dir=\([^ ]*\).*/\1/p' <<<"$OUT")"
op_live "$RESTACK_DOC" restack-stage "$PROOF_WT" "$FAILED_DIR" > "$TMP_ROOT/proof-failed-stage.out" || fixture_failed proof-failed-stage
[[ "$(jq -r '.result.stage' "$TMP_ROOT/proof-failed-stage.out")" == "$FAILED_DIR" ]] || fixture_failed proof-failed-recorded
proof_rc=0
OUT="$(merge_proof "$RESTACK_DOC" "$PROOF_WT")" || proof_rc=$?
assert_eq "$proof_rc $(jq -r '.result.proof, .result.lacks.tree' <<<"$OUT" | paste -sd ' ' -)" \
  "1 missing $(git -C "$PROOF_WT" rev-parse 'HEAD^{tree}')" \
  'a later failure at the restacked tree voids the skip: the block prints the missing reply and holds the merge'
# A record the reader cannot decode: the reader refuses with its reply on
# stdout, which the block prints before it hands back with the status.
"$RUNTIME" --state-dir "$PROOF_WT/tmp" state set --item KEN-1 /stages '"unreadable"' >/dev/null || fixture_failed proof-unreadable
proof_rc=0
OUT="$(merge_proof "$RESTACK_DOC" "$PROOF_WT")" || proof_rc=$?
assert_eq "$proof_rc $(jq -r '.ok' <<<"$OUT")" '1 false' 'a refused proof read prints its reply and hands back with its status'
echo
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
