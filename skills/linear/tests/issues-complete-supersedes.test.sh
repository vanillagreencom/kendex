#!/usr/bin/env bash
# bash-runtime: 4
# Surface: issues complete's explicit completion supersession contract.
# Inputs: scripts/linear.sh, scripts/commands/issues.sh and scripts/lib/*.
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/lib/assert.sh"
SKILL_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
assert_tmpdir TMP_ROOT
mkdir -p "$TMP_ROOT/.agents/skills" "$TMP_ROOT/bin"
cp -R "$SKILL_DIR" "$TMP_ROOT/.agents/skills/linear"
plant_dispatch_only_commands "$TMP_ROOT/.agents/skills/linear"
git -C "$TMP_ROOT" init -q -b main
git -C "$TMP_ROOT" config gc.auto 0
git -C "$TMP_ROOT" config maintenance.auto false

cat >"$TMP_ROOT/bin/curl" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
payload=$(sed -n 's/^data = //p' | jq -r)
printf '%s\n' "$payload" >>"${PAYLOAD_LOG:?}"
query=$(jq -r '.query' <<<"$payload")
case "$query" in
  *'commentCreate(input:'*)
    if [ "$SCENARIO" = comment-fail ]; then
      printf '%s' '{"data":{"commentCreate":{"success":false}}}'
    else
      input=$(jq '.variables.input' <<<"$payload")
      if jq -e 'has("id")' <<<"$input" >/dev/null; then
        jq -c '{id, issue: {id: .issueId}}' <<<"$input" >"$TRACKER_STATE.comment"
      fi
      if [ "$SCENARIO" = recovered-comment-cancel-fail ]; then
        printf '%s' '{"errors":[{"message":"fixture comment gateway error"}]}___HTTP_CODE___502'
        exit 0
      fi
      jq -cn --argjson input "$input" '{data:{commentCreate:{success:true,comment:{id:($input.id // "comment"),body:$input.body,issue:{identifier:"CC-721"}}}}}'
    fi ;;
  *'comment(id:'*)
    if [ -f "$TRACKER_STATE.comment" ]; then
      jq -c --arg id "$(jq -r '.variables.id' <<<"$payload")" '{data: {comment: (if .id == $id then . else null end)}}' "$TRACKER_STATE.comment"
    elif [ "$SCENARIO" = recovered-comment-cancel-fail ]; then
      printf '%s' '{"errors":[{"message":"Entity not found: Comment"}]}'
    elif [ "$SCENARIO" = comment-lookup-auth-fail ]; then
      printf '%s' '{}___HTTP_CODE___401'
      exit 0
    else
      printf '%s' '{"data":{"comment":null}}'
    fi ;;
  *'workflowStates(filter:'*)
    jq -cn --arg name "$(jq -r '.variables.name' <<<"$payload")" '{data:{workflowStates:{pageInfo:{hasNextPage:false,endCursor:null},nodes:[{id:$name,type:(if $name == "Done" then "completed" elif $name == "Canceled" then "canceled" else "started" end)}]}}}' ;;
  *'teams(filter:'*)
    printf '%s' '{"data":{"teams":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"id":"team","key":"CC","name":"Test"}]}}}' ;;
  *'issueUpdate(id:'*)
    id=$(jq -r '.variables.id' <<<"$payload")
    if [[ ( "$SCENARIO" = retry || "$SCENARIO" = cancel-fail || "$SCENARIO" = synced ) && "$id" = CC-720 ]]; then touch "$TRACKER_STATE.done"; fi
    if [[ ( "$SCENARIO" = *cancel-fail && "$id" = CC-721 ) || "$SCENARIO" = complete-fail ]]; then
      printf '%s' '{"data":{"issueUpdate":{"success":false}}}'
    else
      jq -cn --arg id "$id" '{data:{issueUpdate:{success:true,issue:{id:$id,identifier:$id}}}}'
    fi ;;
  *'issue(id:'*)
    id=$(jq -r '.variables.id' <<<"$payload")
    if [[ "$id" = CC-721 && ( "$SCENARIO" = unreadable-fail || ( "$SCENARIO" = retry && ! -e "$TRACKER_STATE.read" ) ) ]]; then
      touch "$TRACKER_STATE.read"
      printf '%s' '{"data":{"issue":null}}___HTTP_CODE___200'
      exit 0
    fi
    if [[ "$SCENARIO" = deep-read-fail && "$id" = CC-724 ]]; then
      printf '%s' '{"data":{"issue":null}}___HTTP_CODE___200'
      exit 0
    fi
    type=started
    [[ "$id" != CC-720 || ! -e "$TRACKER_STATE.done" ]] || type=completed
    [[ "$SCENARIO" != terminal || "$id" != CC-721 ]] || type=completed
    [[ "$SCENARIO" != terminal-duplicate || "$id" != CC-721 ]] || type=duplicate
    children='[]'
    if [[ "$id" = CC-721 && ( "$SCENARIO" = children-fail || "$SCENARIO" = closed-children ) ]]; then
      child_type=started
      [ "$SCENARIO" != closed-children ] || child_type=completed
      children=$(jq -cn --arg type "$child_type" '[{id:"CC-722",identifier:"CC-722",title:"child",state:{name:"child state",type:$type},children:{pageInfo:{hasNextPage:false,endCursor:null},nodes:[]}}]')
    fi
    if [[ "$SCENARIO" = deep-* ]]; then
      # create/update --parent permits both branches to continue below the
      # recursive reader's three-level window, even under terminal ancestors.
      children=$(jq -cn --arg id "$id" --arg scenario "$SCENARIO" --arg query "$query" '
        def node($id; $type; $children):
          {id:$id,identifier:$id,title:"child",state:{name:"child state",type:$type},
           children:{pageInfo:{hasNextPage:false,endCursor:null},nodes:$children}};
        def trim($depth): if $depth == 0 then del(.children)
          else .children.nodes |= map(trim($depth - 1)) end;
        (if $scenario == "deep-children-fail" then "started" else "completed" end) as $leaf_type
        | node("CC-721"; "started"; [
            node("CC-722"; "completed"; [node("CC-723"; "canceled"; [node("CC-724"; "completed"; [node("CC-725"; $leaf_type; [])])])]),
            node("CC-726"; "canceled"; [node("CC-727"; "completed"; [node("CC-728"; "canceled"; [node("CC-729"; $leaf_type; [])])])])])
        | .children.nodes += [.children.nodes[0]]
        | [recurse(.children.nodes[]?) | select(.id == $id)]
        | if length == 0 then [] else
            (if $query | contains("GetChildrenRecursive") then 3 else 1 end) as $depth
            | .[0] | trim($depth) | .children.nodes end')
    fi
    jq -cn --arg id "$id" --arg type "$type" --argjson children "$children" --rawfile description "$DESCRIPTION_FILE" '{data:{issue:{id:$id,identifier:$id,title:"work",description:$description,state:{name:"In Review",type:$type},team:{id:"team",key:"CC",name:"Test"},children:{pageInfo:{hasNextPage:false,endCursor:null},nodes:$children},relations:{pageInfo:{hasNextPage:false,endCursor:null},nodes:[{id:"fixture-relation",type:"related",relatedIssue:{id:"CC-721",identifier:"CC-721",title:"old",state:{name:"Todo",type:"unstarted"}}},{id:"ordinary",type:"related",relatedIssue:{id:"CC-999",identifier:"CC-999",state:{name:"Todo",type:"unstarted"}}}]},inverseRelations:{pageInfo:{hasNextPage:false,endCursor:null},nodes:[]},syncedWith:[]}}}
      | if env.SCENARIO == "synced" and $id == "CC-720" then
          .data.issue.syncedWith = [{metadata:{owner:"reporter",repo:"project",number:42}}] |
          .data.issue.state.name = (if $type == "completed" then "Done" else "In Review" end)
        else . end' ;;
  *) printf '%s' '{"errors":[{"message":"unexpected fixture query"}]}' ;;
esac
printf '___HTTP_CODE___200'
SH
chmod +x "$TMP_ROOT/bin/curl"

for scenario in done closed-children deep-closed-children related-only malformed held terminal terminal-duplicate comment-fail cancel-fail complete-fail unreadable-fail children-fail deep-children-fail deep-read-fail retry; do
  description="$TMP_ROOT/description"
  printf '%s\n' 'Related: CC-999' '**Supersedes**:' '' '- CC-721 (at-completion): Replaced scope' >"$description"
  case "$scenario" in
    related-only) printf '%s\n' 'Related: CC-721' >"$description" ;;
    malformed) printf '%s\n' '**Supersedes**:' '' '- CC-721 (now): Not completion authority' >"$description" ;;
    held) printf '\n## Done when\n\n- [x] Branch work\n  Evidence: fixture\n- [ ] Post-merge: Exercise deployment; Where: logs; Why after merge: needs deployment; Trigger: merge; Deadline: +24h\n' >>"$description" ;;
  esac
  log="$TMP_ROOT/$scenario.jsonl"
  : >"$log"
  rc=0
  summary_args=()
  [ "$scenario" != retry ] || summary_args=(--summary 'completion fixture')
  (cd "$TMP_ROOT" && PATH="$TMP_ROOT/bin:$PATH" LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=CC \
    PAYLOAD_LOG="$log" DESCRIPTION_FILE="$description" SCENARIO="$scenario" TRACKER_STATE="$TMP_ROOT/$scenario" \
    "$BASH" .agents/skills/linear/scripts/linear.sh issues complete CC-720 "${summary_args[@]}") >"$TMP_ROOT/out" 2>"$TMP_ROOT/err" || rc=$?
  expected_rc=0
  case "$scenario" in *-fail|retry) expected_rc=1 ;; esac
  assert_eq "$scenario returns the completion result" "$rc" "$expected_rc"
  mutations=$(jq -sc '[.[] | select(.query | test("commentCreate|issueUpdate")) | {id:(.variables.input.issueId // .variables.id),state:.variables.input.stateId,body:.variables.input.body}]' "$log")
  case "$scenario" in
    done|closed-children|deep-closed-children)
      assert_jq "$scenario cancels the named item after its replacement completes" "$mutations" 'map({id,state}) == [{id:"CC-720",state:"Done"},{id:"CC-721",state:null},{id:"CC-721",state:"Canceled"}]'
      assert_jq "$scenario comments naming the replacement before cancellation" "$mutations" '.[1].body | contains("CC-720")' ;;
    comment-fail|cancel-fail)
      assert_jq "$scenario reaches the old item comment" "$mutations" '.[1].id == "CC-721" and .[1].state == null'
      if [ "$scenario" = comment-fail ]; then
        assert_jq "failed comment prevents cancellation" "$mutations" 'all(.[]; .state != "Canceled")'
      fi ;;
    *)
      assert_jq "$scenario leaves related items unchanged" "$mutations" 'all(.[]; .id == "CC-720")' ;;
  esac
  if [ "$scenario" = malformed ]; then
    assert "malformed entry reports its structured category" jq -se 'any(.[]; .warning == "supersedes-malformed")' "$TMP_ROOT/err"
  fi
  case "$scenario" in
    comment-fail|cancel-fail|unreadable-fail|children-fail|deep-children-fail|deep-read-fail|retry)
      assert_jq "$scenario preserves the successful transition" "$(cat "$TMP_ROOT/out")" '.success == true and .identifier == "CC-720"'
      diagnostic=$(jq -Rsc '[split("\n")[] | fromjson? | select(.error == "supersession-incomplete")] | last' "$TMP_ROOT/err")
      assert_jq "$scenario reports Done and a file-free retry" "$diagnostic" '.already_done == true and .state == "Done" and .retry == {resource:"issues",action:"complete",issue:"CC-720",options:["--retry-supersession"]}'
      ;;
  esac
  case "$scenario" in
    children-fail) pending='["CC-722"]' ;;
    deep-children-fail) pending='["CC-725","CC-729"]' ;;
    *) pending='' ;;
  esac
  if [ -n "$pending" ]; then
    assert "$scenario names all open descendants for disposition" jq -se --argjson pending "$pending" 'any(.[]; .error == "supersession-children" and .issue == "CC-721" and (.children | sort) == $pending)' "$TMP_ROOT/err"
  fi
  if [ "$scenario" = deep-closed-children ]; then
    assert "terminal descendants are all read before the disposition comment" jq -se '
      .[:(map(.query | contains("commentCreate")) | index(true))]
      | [.[] | select(.query | test("query GetChildren(Recursive)?\\(")) | .variables.id] | sort
      == ["CC-721","CC-722","CC-723","CC-724","CC-725","CC-726","CC-727","CC-728","CC-729"]' "$log"
  fi
  if [ "$scenario" = retry ]; then
    rc=0
    # Retry is the public structured action and options, never summary flags.
    (cd "$TMP_ROOT" && PATH="$TMP_ROOT/bin:$PATH" LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=CC \
      PAYLOAD_LOG="$log" DESCRIPTION_FILE="$description" SCENARIO="$scenario" TRACKER_STATE="$TMP_ROOT/$scenario" \
      "$BASH" .agents/skills/linear/scripts/linear.sh "$(jq -r '.retry.resource' <<<"$diagnostic")" "$(jq -r '.retry.action' <<<"$diagnostic")" "$(jq -r '.retry.issue' <<<"$diagnostic")" "$(jq -r '.retry.options[0]' <<<"$diagnostic")") >"$TMP_ROOT/retry.out" 2>"$TMP_ROOT/retry.err" || rc=$?
    assert_eq "already-Done retry completes required effects" "$rc" 0
    assert "retry posts one source summary and cancels the old item" jq -se '[.[] | select(.query | contains("commentCreate")) | .variables.input.issueId] == ["CC-720", "CC-721"] and any(.[]; .variables.id == "CC-721" and .variables.input.stateId == "Canceled")' "$log"
    assert "already-Done retry does not repeat the transition" jq -se '[.[] | select((.query | contains("issueUpdate")) and .variables.id == "CC-720")] | length == 1' "$log"
  fi
  if [ "$scenario" = cancel-fail ]; then
    assert 'initial cancellation retains the target operation and nested tracker rejection' jq -se '
      any(.[]; .error == "supersession-cancel" and .operation == "issueUpdate" and .issue == "CC-721" and .exit == 1)
      and any(.[]; .data.success == false and (.error | contains("CC-721")))' "$TMP_ROOT/err"
    for attempt in cancel-fail done; do
      rc=0
      (cd "$TMP_ROOT" && PATH="$TMP_ROOT/bin:$PATH" LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=CC \
        PAYLOAD_LOG="$log" DESCRIPTION_FILE="$description" SCENARIO="$attempt" TRACKER_STATE="$TMP_ROOT/$scenario" \
        "$BASH" .agents/skills/linear/scripts/linear.sh issues complete CC-720 --retry-supersession) \
        >"$TMP_ROOT/retry.out" 2>"$TMP_ROOT/retry.err" || rc=$?
      if [ "$attempt" = done ]; then
        assert_eq 'cancellation succeeds after the refusal clears' "$rc" 0
      else
        assert_ne 'cancellation refusal survives a retry' "$rc" 0
        assert 'replayed cancellation retains the target operation and nested tracker rejection' jq -se '
          any(.[]; .error == "supersession-cancel" and .operation == "issueUpdate" and .issue == "CC-721" and .exit == 1)
          and any(.[]; .data.success == false and (.error | contains("CC-721")))' "$TMP_ROOT/retry.err"
      fi
    done
    assert 'replaying cancellation uses the single disposition comment' jq -se \
      '[.[] | select(.query | contains("commentCreate"))] | length == 1 and (.[0].variables.input.id | type == "string")' "$log"
  fi
done

# A synced replacement uses the same live target and valid block as the
# unsynced `done` control. Even consent to write the checklist cannot cancel it.
for consent in no yes; do
  description="$TMP_ROOT/description"
  printf '%s\n' '**Supersedes**:' '' '- CC-721 (at-completion): Replaced scope' >"$description"
  tracker="$TMP_ROOT/synced-$consent"
  log="$tracker.jsonl"
  synced_complete() (
    cd "$TMP_ROOT"
    env -i HOME="$TMP_ROOT" XDG_CONFIG_HOME="$TMP_ROOT/config" XDG_DATA_HOME="$TMP_ROOT/data" \
      XDG_STATE_HOME="$TMP_ROOT/state" XDG_CACHE_HOME="$TMP_ROOT/cache" PATH="$TMP_ROOT/bin:$PATH" \
      LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=CC PAYLOAD_LOG="$log" DESCRIPTION_FILE="$description" \
      SCENARIO=synced TRACKER_STATE="$tracker" "$BASH" .agents/skills/linear/scripts/linear.sh issues complete CC-720 "$@"
  )
  rc=0
  synced_complete --retry-supersession >"$TMP_ROOT/out" 2>"$TMP_ROOT/err" || rc=$?
  assert_eq "synced $consent replay before Done refuses" "$rc" 1
  assert "synced $consent replay preserves the state guard" jq -se \
    'any(.[]; .error == "supersession-retry-not-done" and .issue == "CC-720")' "$TMP_ROOT/err"
  assert "synced $consent replay before Done performs no mutation" jq -se \
    'all(.[]; .query | test("^\\s*mutation") | not)' "$log"

  args=()
  if [[ "$consent" == yes ]]; then
    printf '\n## Done when\n- [ ] A delivery\n' >>"$description"
    printf '1: fixture proof\n' >"$TMP_ROOT/synced-evidence"
    args=(--synced-description --done-when-met 1 --evidence-file "$TMP_ROOT/synced-evidence")
  fi
  synced_complete "${args[@]}" >"$TMP_ROOT/out"
  assert "synced $consent completion writes only its own issue" jq -se --arg consent "$consent" '
    [.[] | select(.query | test("^\\s*mutation")) | .variables] as $writes
    | ($writes | length) == 1 and $writes[0].id == "CC-720" and $writes[0].input.stateId == "Done"
      and ($writes[0].input | if $consent == "yes" then .description | contains("Evidence: fixture proof")
        else has("description") | not end)' "$log"

  # The mirror was edited after completion. Replay still exits before treating
  # the unchecked checklist or the live supersession target as authority.
  if [[ "$consent" == no ]]; then printf '\n## Done when\n- [ ] An outside edit\n' >>"$description"; fi
  : >"$log"
  replay=$(synced_complete --retry-supersession)
  assert_jq "synced $consent replay is a successful no-op" "$replay" '. == {success:true,identifier:"CC-720",state:"Done"}'
  assert "synced $consent replay never reads or mutates the target" jq -se '
    all(.[]; (.query | test("^\\s*mutation") | not) and .variables.id != "CC-721")' "$log"
done

# A retry starts with the stable disposition comment lookup on an already-Done item.
printf '%s\n' '**Supersedes**:' '' '- CC-721 (at-completion): Replaced scope' >"$TMP_ROOT/description"
for scenario in recovered-comment-cancel-fail comment-lookup-auth-fail; do
  log="$TMP_ROOT/$scenario.jsonl"
  : >"$TMP_ROOT/$scenario.done"
  rc=0
  (cd "$TMP_ROOT" && PATH="$TMP_ROOT/bin:$PATH" LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=CC \
    PAYLOAD_LOG="$log" DESCRIPTION_FILE="$TMP_ROOT/description" \
    SCENARIO="$scenario" TRACKER_STATE="$TMP_ROOT/$scenario" \
    "$BASH" .agents/skills/linear/scripts/linear.sh issues complete CC-720 --retry-supersession) \
    >"$TMP_ROOT/retry.out" 2>"$TMP_ROOT/retry.err" || rc=$?
  assert_ne "$scenario refuses the retry" "$rc" 0
  case "$scenario" in
    recovered-comment-cancel-fail)
      assert 'retry confirms the disposition comment before attempting cancellation' jq -se '
        [.[] | select(.query | test("commentCreate|comment\\(id:|issueUpdate"))] as $calls
        | ($calls | length) == 4 and ($calls[0].query | contains("comment(id:"))
          and $calls[1].variables.input.issueId == "CC-721"
          and $calls[2].variables.id == $calls[1].variables.input.id
          and $calls[3].variables.id == "CC-721" and $calls[3].variables.input.stateId == "Canceled"' "$log"
      assert 'retry exposes the cancellation rejection as the cause' jq -Rse '
        (contains("linear-http: write=unconfirmed") | not) and
        (split("\n") | map(fromjson?)
          | (map(select(.error? | strings | startswith("supersession-") | not)) | first
              | .data.success == false and (.error | contains("CC-721")))
            and any(.[]; .error == "supersession-cancel" and .operation == "issueUpdate" and .issue == "CC-721"))' "$TMP_ROOT/retry.err" ;;
    comment-lookup-auth-fail)
      assert 'denied comment lookup stops before either mutation' jq -se '
        any(.[]; (.query | contains("comment(id:")) and (.variables.id | type == "string"))
        and all(.[]; .query | test("commentCreate|issueUpdate") | not)' "$log"
      assert 'retry preserves the authentication error for the denied comment lookup' jq -Rse '
        split("\n") | map(fromjson?)
        | any(.[]; .error == "linear-auth: http=401 credential=api-key")
          and any(.[]; .error == "supersession-comment" and .issue == "CC-721")' "$TMP_ROOT/retry.err" ;;
  esac
done
