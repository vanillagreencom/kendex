#!/usr/bin/env bash
# bash-runtime: 4
# Surface: native dueDate in reads and write payloads, and large update results.
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/lib/assert.sh"
assert_tmpdir TMP_ROOT
mkdir -p "$TMP_ROOT/.agents/skills" "$TMP_ROOT/bin"
cp -R "$SCRIPT_DIR/.." "$TMP_ROOT/.agents/skills/linear"
git -C "$TMP_ROOT" init -q -b main
git -C "$TMP_ROOT" config gc.auto 0
git -C "$TMP_ROOT" config maintenance.auto false

cat >"$TMP_ROOT/bin/curl" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
IFS= read -r -d '' config || true
if [[ "$config" == *'upload-file = '* ]]; then
  printf '200'
  exit 0
fi
data="${config#*$'\n'data = }"
reply=$(jq -j '
  def connection($items): {nodes:$items, pageInfo:{hasNextPage:false,endCursor:null}};
  # Root absence matches the live response recorded by issues-bulk-get.test.sh.
  def not_found($entity; $path): {errors:[{message:("Entity not found: " + $entity),
    path:$path, extensions:{type:"invalid input", code:"INPUT_ERROR", statusCode:400,
      userError:true, userPresentableMessage:("Could not find referenced " + $entity + ".")}}], data:null};
  {id:"team-uuid", key:"CC", name:"Claude"} as $team
  | . as $sent | fromjson | .query as $query | .variables as $v
  | ($v.id // "CC-1") as $id
  | ($query | contains("query IssueIdentity(")) as $identity
  | {id:$id, identifier:$id, title:"item", team:$team,
     description:(if $id == "CC-1" then env.STORED_BODY
       elif $id == "CC-3" then ("x" * 180000) else "No checklist." end),
     state:{name:(env.STORED_STATE // "Verifying"),type:"started"}, labels:connection([]), children:connection([]),
     relations:connection([]), inverseRelations:connection([]),
     syncedWith:(if env.SYNCED == "yes" then [{metadata:{owner:"Test",repo:"Test",number:1}}] else [] end)} as $issue
  | (if ($query | test("^\\s*mutation")) or $identity then $sent + "\n" else empty end),
    ((if ($query | contains("teams(filter:")) then {teams:connection([$team])}
      elif ($query | contains("workflowStates(filter:")) then
        {workflowStates:connection([{id:$v.name,type:(if $v.name == "Done" then "completed"
          elif $v.name == "Backlog" then "backlog" else (env.TARGET_STATE_TYPE // "started") end)}])}
      elif ($query | contains("query IssueRefs(")) then
        {issues:connection([$issue + {comments:connection([])}])}
      elif ($query | contains("issue(id:")) then
        if $identity then {issue:{id:$id}}
        elif $id == "CC-413" then {issue:null}
        elif $id == "CC-405" then {}
        elif $id == "CC-406" then {issue:($issue | del(.id))}
        elif $id == "CC-407" then {issue:($issue | del(.state))}
        elif $id == "CC-408" then {issue:($issue | .description = false)}
        else {issue:($issue | if $query | test("\\bdueDate\\b") then .dueDate = "2026-12-31" else . end)}
        end
      elif ($query | contains("issueCreate(input:")) then {issueCreate:{success:true,issue:$issue}}
      elif ($query | contains("issueUpdate(id:")) then {issueUpdate:{success:true,issue:($issue |
        if $id == "CC-3" then .title = $v.input.title else . end)}}
      elif ($query | contains("fileUpload(")) then {fileUpload:{success:true,
        uploadFile:{uploadUrl:"https://uploads.linear.app/put",assetUrl:"https://uploads.linear.app/shot.png",headers:[]}}}
      elif ($query | contains("commentCreate(input:")) then {commentCreate:{success:true,comment:{id:"comment-uuid",issue:{identifier:$id}}}}
      else error("unexpected operation: " + $query) end)
      | {data:.}
      | if $id == "CC-404" then not_found("Issue"; ["issue"])
        elif $id == "CC-409" and ($identity | not) then not_found("WorkflowState"; ["issue", "state"])
        elif $id == "CC-410" and ($identity | not) then not_found("Issue"; ["issue", "parent"])
        elif $id == "CC-411" and $identity then {errors:[{message:"fixture identity unavailable"}],data:null}
        elif $id == "CC-412" and $identity then not_found("WorkflowState"; ["issue"])
        elif $id == "CC-411" or $id == "CC-412" then not_found("Issue"; ["issue"])
        else . end
      | tojson), "___HTTP_CODE___200"
' <<<"${data%%$'\n'*}")
if [[ "$reply" == *$'\n'* ]]; then
  printf '%s\n' "${reply%%$'\n'*}" >>"${LOG:?}"
  reply="${reply#*$'\n'}"
fi
printf '%s' "$reply"
SH
chmod +x "$TMP_ROOT/bin/curl"

prefix=$'> **Story:** The owner checks a change.\n\n> **Why this matters:** The due date shows when it ends.\n\n## Done when'
check='Post-merge: Check usage; Where: service; Why after merge: live use'
absolute="$prefix"$'\n'"- [ ] $check; Deadline: 2026-10-03T01:00:00Z"
anchored="$prefix"$'\n'"- [ ] $check; Trigger: 2026-10-02T23:00:00Z; Deadline: +2h"
release_box="- [ ] $check; Trigger: release test/test v*; Deadline: +1h"
release="$prefix"$'\n'"$release_box"
release_image="$release"$'\n\n![shot.png](https://uploads.linear.app/shot.png)'
release_owner=$'**Owner, what you do:** Review the change.\n\n'"$release"
final_relative="$prefix"$'\n'"- [ ] $check; Trigger: merge; Deadline: +2h"
relative="$final_relative"$'\n'"- [ ] $check; Deadline: +1h"
merge_box="- [ ] $check; Trigger: merge; Deadline: +72h"
merge_relative="$prefix"$'\n'"$merge_box"
merge_relative_crlf="${merge_relative//$'\n'/$'\r\n'}"$'\r\n'
checked_branch_then_merge="$prefix"$'\n- [x] Read the branch output.\n  Evidence: observed result\n'"$merge_box"
merge_materialized="$prefix"$'\n'"- [ ] $check; Trigger: merge; Deadline: 2026-10-04T23:30:00Z"
merge_ticked="${merge_relative/\[ \]/[x]}"$'\n  Evidence: observed result'
merge_waived="${merge_relative/\[ \]/Waived:}"$'\n  Reason: observed result'
invalid_relative="${merge_relative/+72h/+73h}"
materialized="$prefix"$'\n'"- [ ] $check; Trigger: merge; Deadline: 2026-10-02T01:30:00Z"$'\n'"- [ ] $check; Deadline: 2026-10-02T00:30:00Z"
earliest="- [ ] $check; Deadline: 2026-10-02T02:00:00Z"
checked_earlier="- [x] $check; Deadline: 2026-10-02T00:30:00Z"$'\n  Evidence: already read'
mixed="$absolute"$'\n'"$earliest"$'\n'"$checked_earlier"
mixed_release="$mixed"$'\n'"$release_box"
ticked_mixed="$absolute"$'\n'"${earliest/\[ \]/[x]}"$'\n  Evidence: observed result\n'"$checked_earlier"
ordinary="$prefix"$'\n- [ ] Read the branch output.'
ticked="${absolute/\[ \]/[x]}"$'\n  Evidence: observed result'
ticked_relative="${final_relative/\[ \]/[x]}"$'\n  Evidence: observed result'
# The four-byte character straddles jq 1.7.1's raw-input boundary.
waive_prefix='- [ ] Post-merge: Check usage '
printf -v waive_padding '%*s' "$((4092 - ${#waive_prefix}))" ''
waive_body="$prefix"$'\n'"$waive_prefix${waive_padding// /x}😀; Where: service; Why after merge: live use; Deadline: 2026-10-03T01:00:00Z"
waived="${waive_body/\[ \]/Waived:}"$'\n  Reason: observed result'
printf '%s\n' '1: observed result' '2: observed result' >"$TMP_ROOT/evidence"
printf 'PNGDATA' >"$TMP_ROOT/shot.png"
log="$TMP_ROOT/requests"

# A single write per issue must hold the expected body/state and dueDate.
while IFS='|' read -r name verb stored body after state date other_date; do
  : >"$log"
  args=(issues "$verb")
  # The stub reports a GitHub sync for every synced- row; a synced-ok- row writes no description, so the guard lets it through.
  synced=no refusal= initial_state=Verifying target_type=started verifying_state= expected_box=1
  case "$name" in
    synced-ok-*) synced=yes ;;
    synced-*) synced=yes refusal=synced-description ;;
    refuse-verifying-*) refusal=post-merge-timestamp-required ;;
  esac
  case "$name" in
    update-unanchored|refuse-verifying-entry|refuse-verifying-bulk-entry|update-verifying-entry-merged|update-nonstarted-verifying)
      initial_state="In Progress" ;;
    refuse-verifying-field) expected_box=2 ;;
    refuse-verifying-custom) initial_state="Checking Live" verifying_state="Checking Live" ;;
  esac
  [[ "$name" != update-nonstarted-verifying ]] || target_type=unstarted
  case "$verb" in
    create) args+=(--title item --no-agent-label) ;;
    bulk-update)
      if [[ "$name" == refuse-verifying-bulk-* ]]; then
        args+=(CC-2 CC-1)
      else
        args+=(CC-1 CC-2)
      fi ;;
    *) args+=(CC-1) ;;
  esac
  case "$name" in
    refuse-verifying-entry|refuse-verifying-bulk-entry|update-verifying-entry-merged|update-nonstarted-verifying)
      args+=(--state Verifying) ;;
  esac
  # A -merged row writes with the merge time complete is given below.
  [[ "$name" != *-merged ]] || args+=(--post-merge-at 2026-10-01T23:30:00Z)
  if [[ "$verb" == complete ]]; then
    args+=(--post-merge-at 2026-10-01T23:30:00Z)
    case "$name" in
      tick-earliest) args+=(--done-when-met 2 --evidence-file "$TMP_ROOT/evidence") ;;
      tick-final-relative) args+=(--done-when-met 1 --evidence-file "$TMP_ROOT/evidence") ;;
      waive-final) args+=(--done-when-waived 1 --evidence-file "$TMP_ROOT/evidence") ;;
      synced-materialization) args+=(--summary proof) ;;
    esac
  elif [[ "$body" == image ]]; then
    args+=(--attach "$TMP_ROOT/shot.png")
  elif [[ "$body" == omitted ]]; then
    [[ "$name" == *-entry || "$name" == *-entry-merged || "$name" == update-nonstarted-verifying ]] || args+=(--title changed)
  elif [[ "$name" == *verifying-body* ]]; then
    printf '%s' "${!body}" >"$TMP_ROOT/description"
    args+=(--description-file "$TMP_ROOT/description")
  else
    args+=(--description "${!body}")
  fi
  rc=0
  (cd "$TMP_ROOT" && PATH="$TMP_ROOT/bin:$PATH" LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=CC LINEAR_REQUIRE_REACH= \
    LOG="$log" STORED_BODY="${!stored}" SYNCED="$synced" STORED_STATE="$initial_state" \
    TARGET_STATE_TYPE="$target_type" LINEAR_STATE_VERIFYING="$verifying_state" "$BASH" "$TMP_ROOT/.agents/skills/linear/scripts/linear.sh" "${args[@]}") >"$TMP_ROOT/out" 2>"$TMP_ROOT/err" || rc=$?
  if [[ -n "$refusal" ]]; then
    assert_ne "$name refuses" "$rc" 0
    if [[ "$refusal" == synced-description ]]; then
      assert_file_contains "$name names the description guard" "$TMP_ROOT/err" 'linear: refused=synced-description'
    else
      assert "$name gives the timestamp remedy" jq -es --argjson box "$expected_box" '
        any(.[]; .error == "post-merge-timestamp-required" and .issue == "CC-1"
          and .boxes == [$box] and (.fix | contains("--post-merge-at")))' "$TMP_ROOT/err"
    fi
    assert_not "$name sends no mutation" test -s "$log"
    continue
  fi
  assert_eq "$name succeeds" "$rc" 0
  count=1
  [[ "$verb" != bulk-update ]] || count=2
  expected_body=''
  [[ "$after" == omitted ]] || expected_body="${!after}"
  assert "$name writes the checklist and native date together" jq -se \
    --arg verb "$verb" --arg date "$date" --arg other_date "$other_date" --arg state "$state" \
    --arg after "$after" --arg body "$expected_body" --argjson count "$count" '
    def due($expected): if $expected == "omitted" then has("dueDate") | not
      elif $expected == "null" then has("dueDate") and .dueDate == null else .dueDate == $expected end;
    map(select(.query | contains("fileUpload(") | not))
    | length == $count and all(.[];
      (.query | contains(if $verb == "create" then "issueCreate(" else "issueUpdate(" end))
      and (.variables.id as $id | .variables.input
           | due(if $id == "CC-2" then $other_date else $date end)
             and (.stateId // "") == $state
             and (if $after == "omitted" then has("description") | not else .description == $body end)))' "$log"
done <<'ROWS'
create-minimum|create|ordinary|mixed_release|mixed_release|Backlog|2026-10-02
create-undated|create|ordinary|release|release|Backlog|omitted
update-date|update|mixed|anchored|anchored||2026-10-03
update-unanchored|update|absolute|relative|relative||null
update-ticked|update|absolute|ticked|ticked||null
update-independent|update|ordinary|ordinary|ordinary||omitted
update-release-attachment|update|release|image|release_image||omitted
update-release-owner|update|release|release_owner|release_owner||omitted
update-fields|update|mixed|omitted|omitted||omitted
refuse-verifying-body|update|ordinary|merge_relative|omitted||omitted
refuse-verifying-entry|update|merge_relative|omitted|omitted||omitted
refuse-verifying-field|update|checked_branch_then_merge|omitted|omitted||omitted
refuse-verifying-bulk-entry|bulk-update|merge_relative_crlf|omitted|omitted||omitted
refuse-verifying-bulk-retained|bulk-update|merge_relative_crlf|omitted|omitted||omitted
refuse-verifying-upload|update|merge_relative|image|omitted||omitted
refuse-verifying-custom|update|merge_relative|omitted|omitted||omitted
update-verifying-body-merged|update|ordinary|merge_relative|merge_materialized||2026-10-04
update-verifying-entry-merged|update|merge_relative|omitted|merge_materialized|Verifying|2026-10-04
update-nonstarted-verifying|update|merge_relative|omitted|omitted|Verifying|omitted
update-verifying-ticked|update|merge_relative|merge_ticked|merge_ticked||omitted
update-verifying-waived|update|merge_relative|merge_waived|merge_waived||omitted
update-verifying-invalid-relative-field|update|invalid_relative|omitted|omitted||omitted
update-relative-merged|update|ordinary|merge_relative|merge_materialized||2026-10-04
update-stored-relative-merged|update|merge_relative|omitted|merge_materialized||2026-10-04
update-ticked-relative-merged|update|merge_relative|merge_ticked|merge_ticked||null
synced-update-merged|update|merge_relative|omitted|omitted||omitted
bulk-date|bulk-update|mixed|anchored|anchored||2026-10-03|2026-10-03
bulk-relative-merged|bulk-update|ordinary|merge_relative|merge_materialized||2026-10-04|2026-10-04
synced-bulk-merged|bulk-update|merge_relative|omitted|omitted||omitted|omitted
bulk-removal|bulk-update|absolute|ordinary|ordinary||null|omitted
bulk-historical|bulk-update|ticked|ordinary|ordinary||omitted|omitted
complete-unchanged|complete|absolute|omitted|omitted|Verifying|2026-10-03
synced-ok-complete-unchanged|complete|absolute|omitted|omitted|Verifying|2026-10-03
complete-unchanged-release|complete|release|omitted|omitted|Verifying|omitted
complete-materializes|complete|relative|omitted|materialized|Verifying|2026-10-02
complete-materializes-window-end|complete|merge_relative|omitted|merge_materialized|Verifying|2026-10-04
tick-earliest|complete|mixed|omitted|ticked_mixed|Verifying|2026-10-03
tick-final-relative|complete|final_relative|omitted|ticked_relative|Done|null
waive-final|complete|waive_body|omitted|waived|Done|null
synced-materialization|complete|relative|omitted|omitted||omitted
ROWS

# The deadline-only preflight distinguishes a confirmed absent target from
# an unreadable one. Put the writable issue first to detect any early write.
while IFS='|' read -r name target identity_reads diagnostic; do
  args=(issues bulk-update CC-2 "$target" --title changed)
  case "$name" in
    absent-before-deadline) args+=(CC-1) ;;
    absent-with-state) args+=(--state Verifying) ;;
  esac
  : >"$log"
  rc=0
  (cd "$TMP_ROOT" && PATH="$TMP_ROOT/bin:$PATH" LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM= \
    LOG="$log" STORED_BODY="$merge_relative_crlf" SYNCED=no \
    "$BASH" "$TMP_ROOT/.agents/skills/linear/scripts/linear.sh" "${args[@]}") >"$TMP_ROOT/out" 2>"$TMP_ROOT/err" || rc=$?
  assert_ne "$name reports failure" "$rc" 0
  assert "$name uses only the root identity for confirmation" jq -se \
    --arg id "$target" --argjson reads "$identity_reads" '
      [.[] | select(.query | contains("query IssueIdentity("))]
      | length == $reads and all(.[]; .variables == {id:$id}
          and (.query | gsub("\\s"; "") | . == "queryIssueIdentity($id:String!){issue(id:$id){id}}"))' "$log"
  if [[ "$name" == confirmed-absent ]]; then
    assert "$name retains the ordered partial result" jq -e '
      .success == false and .partial == true and .updated == 1 and .failed == 1
      and .results == [{identifier:"CC-2",success:true},
        {identifier:"CC-404",success:false,exit_code:1,error:("{\"error\":\"Issue not found: CC-404\"}")}]' "$TMP_ROOT/out"
    assert "$name writes only the present issue" jq -se '
      [.[] | select(.query | test("^\\s*mutation"))]
      | length == 1 and .[0].variables.id == "CC-2" and (.[0].query | contains("issueUpdate("))' "$log"
  else
    assert_file_contains "$name names the failed preflight" "$TMP_ROOT/err" "$diagnostic"
    assert "$name sends no mutation" jq -se 'all(.[]; .query | test("^\\s*mutation") | not)' "$log"
  fi
done <<'ROWS'
confirmed-absent|CC-404|1|
absent-with-state|CC-404|0|Entity not found: Issue
unknown-issue-field|CC-405|0|bulk-issue-unreadable
missing-issue-id|CC-406|0|bulk-issue-unreadable
missing-retained-state|CC-407|0|bulk-deadline-input-unreadable
malformed-description|CC-408|0|bulk-deadline-input-unreadable
graphql-other-entity|CC-409|1|Entity not found: WorkflowState
graphql-nested-issue|CC-410|1|Entity not found: Issue
unreadable-identity|CC-411|1|Entity not found: Issue
other-entity-identity|CC-412|1|Entity not found: Issue
unconfirmed-null|CC-413|0|bulk-issue-unreadable
absent-before-deadline|CC-404|1|post-merge-timestamp-required
ROWS

while IFS='|' read -r verb id format filter; do
  : >"$log"
  args=(issues "$verb" "$id" --format "$format")
  [[ "$verb" != update ]] || args+=(--title changed)
  rc=0
  (cd "$TMP_ROOT" && PATH="$TMP_ROOT/bin:$PATH" LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=CC \
    LOG="$log" STORED_BODY="$ordinary" SYNCED=no \
    "$BASH" "$TMP_ROOT/.agents/skills/linear/scripts/linear.sh" "${args[@]}") >"$TMP_ROOT/out" 2>"$TMP_ROOT/err" || rc=$?
  assert_eq "$verb $format succeeds" "$rc" 0
  if [[ "$rc" != 0 ]]; then cat "$TMP_ROOT/err"; fi
  assert "$verb $format prints the expected result" jq -es "length == 1 and (.[0] | $filter)" "$TMP_ROOT/out"
  if [[ "$verb" == update ]]; then
    assert "the large stored issue writes only the title" jq -se '
      length == 1 and (.[0].query | contains("issueUpdate("))
      and .[0].variables == {id:"CC-3",input:{title:"changed"}}' "$log"
  fi
done <<'ROWS'
update|CC-3|safe|.id == "CC-3" and .title == "changed" and (.description | length) == 180000
get|CC-1|safe|.due_date == "2026-12-31"
get|CC-1|compact|.due_date == "2026-12-31"
get|CC-1|raw|.issue.dueDate == "2026-12-31"
ROWS
