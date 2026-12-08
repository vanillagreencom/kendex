#!/usr/bin/env bash
# bash-runtime: 4
# Description writes propagate through Linear's syncedWith GitHub links.
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/lib/assert.sh"
SKILL_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
assert_tmpdir TMP_ROOT
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)"
mkdir -p "$TMP_ROOT/.agents/skills" "$TMP_ROOT/bin"
cp -R "$SKILL_DIR" "$TMP_ROOT/.agents/skills/linear"
git -C "$TMP_ROOT" init -q -b main
git -C "$TMP_ROOT" config gc.auto 0
git -C "$TMP_ROOT" config maintenance.auto false
cat >"$TMP_ROOT/bin/curl" <<'CURL'
#!/usr/bin/env bash
set -euo pipefail
config=$(cat)
if [[ "$config" == *'upload-file = '* ]]; then
  printf '%s\n' '{"query":"mutation UploadBytes"}' >>"${CURL_PAYLOAD_LOG:?}"
  printf '200'
  exit 0
fi
payload=$(sed -n 's/^data = //p' <<<"$config" | jq -r)
query=$(jq -r '.query' <<<"$payload")
printf '%s\n' "$payload" >>"${CURL_PAYLOAD_LOG:?}"
issue=$(jq -cn --arg id "$(jq -r '.variables.id // "PROJ-1"' <<<"$payload")" --arg mode "$SYNC_MODE" --arg form "$CASE_FORM" '
  {id: $id, identifier: $id, title: "Reporter title",
   description: (if $form == "completion" then "## Done when\n- [ ] read" else "Reporter body" end),
   team: {id: "7d1e4b2a-9c3f-4a68-b5e0-2f8c6d1a9e47", key: "PROJ", name: "Project"},
   state: {name: "Todo", type: "unstarted"}, labels: {nodes: [], pageInfo: {hasNextPage: false}},
   relations: {nodes: [], pageInfo: {hasNextPage: false}},
   inverseRelations: {nodes: [], pageInfo: {hasNextPage: false}},
   syncedWith: (if $mode == "synced" and $id != "PROJ-0" then
     [{metadata: {owner: "Reporter", repo: "Project", number: 42}}]
     elif $mode == "other" then [{metadata: {}}]
     elif $mode == "null" then null else [] end)}
  | if $mode == "absent" then del(.syncedWith) else . end')
if [[ "$CASE_FORM" == approved ]]; then
  issue=$(jq -c --arg uuid "$APPROVED_UUID" '.id = $uuid | .identifier = "PROJ-1"
      | .description = "## Done when\n- [x] Outside replacement\n  Evidence: outsider"' <<<"$issue")
fi
case "$query" in
  *'fileUpload('*) result=$(jq -cn --arg filename "$(jq -r '.variables.filename' <<<"$payload")" '
    {fileUpload: {success: true, uploadFile: {uploadUrl: "https://uploads.linear.app/put", assetUrl: ("https://uploads.linear.app/" + $filename), headers: []}}}') ;;
  *'attachmentCreate('*) result='{"attachmentCreate":{"success":true,"attachment":{"id":"attachment-id"}}}' ;;
  *'commentCreate(input:'*)
    if [[ "$CASE_FORM" == approved ]]; then
      comment=$(jq -c --arg id "proof-$(wc -l <"$APPROVED_COMMENTS" | tr -d ' ')" '
        {id:$id, body:.variables.input.body, botActor:{id:"proof-app"}, user:{id:"fleet-user"}, issue:{identifier:"PROJ-1"}}' <<<"$payload")
      printf '%s\n' "$comment" >>"$APPROVED_COMMENTS"
      result=$(jq -cn --argjson comment "$comment" '{commentCreate:{success:true,comment:$comment}}')
    else
      result='{"commentCreate":{"success":true,"comment":{"id":"comment-id","body":"summary","user":{"name":"Test"},"issue":{"identifier":"PROJ-1"}}}}'
    fi ;;
  *'query IssueRefs('*'comments {'*)
    [[ "$query" == *'user { id }'* && "$query" == *'botActor { id }'* ]]
    result=$(jq -cn --argjson issue "$issue" --slurpfile comments "$APPROVED_COMMENTS" '
      {issues:{nodes:[$issue + {comments:{nodes:$comments[:1],pageInfo:{hasNextPage:true,endCursor:"proof-next"}}}],
        pageInfo:{hasNextPage:false}}}') ;;
  *'query ContinueConnection('*'comments(first:'*)
    [[ "$query" == *'user { id }'* && "$query" == *'botActor { id }'* ]]
    jq -e --arg uuid "$APPROVED_UUID" '.variables.id == $uuid and .variables.after == "proof-next"' <<<"$payload" >/dev/null
    if [[ "$PROOF_READBACK" == failed-page ]] && jq -se 'any(.[]; .id == "proof-2")' "$APPROVED_COMMENTS" >/dev/null; then
      printf '%s' '{"errors":[{"message":"fixture proof continuation unread"}]}___HTTP_CODE___200'
      exit 0
    fi
    result=$(jq -cn --arg uuid "$APPROVED_UUID" --arg mode "$PROOF_READBACK" --slurpfile comments "$APPROVED_COMMENTS" '
      {issue:{id:$uuid,comments:{pageInfo:{hasNextPage:false},nodes:[$comments[1:][] |
        if .id != "proof-2" then .
        elif $mode == "wrong-actor" then .botActor.id = "other-app"
        elif $mode == "different-id" then .id = "other-id"
        elif $mode == "different-evidence" then .body |= (split("\n")
          | map(if startswith("Proof: ") then "Proof: " + (ltrimstr("Proof: ") | fromjson
            | .boxes["2"].evidence = "different deployment observation" | tojson) else . end)
          | join("\n"))
        else . end]}}}') ;;
  *'query IssueRefs('*)
    if [[ "$query" != *'syncedWith { metadata { ... on ExternalEntityInfoGithubMetadata { owner repo number } } }'* ]]; then
      issue=$(jq -c 'del(.syncedWith)' <<<"$issue")
    fi
    result=$(jq -cn --argjson issue "$issue" '{issues:{nodes:[$issue], pageInfo:{hasNextPage:false}}}') ;;
  *'workflowStates(filter:'*)
    result='{"workflowStates":{"nodes":[{"id":"state-done","type":"completed"}],"pageInfo":{"hasNextPage":false}}}'
    if [[ "$CASE_FORM" == approved && "$payload" == *Verifying* ]]; then
      result='{"workflowStates":{"nodes":[{"id":"state-verifying","type":"started"}],"pageInfo":{"hasNextPage":false}}}'
    fi ;;
  *'issueUpdate(id:'*) result=$(jq -cn --argjson issue "$issue" '{issueUpdate: {success: true, issue: $issue}}') ;;
  *'issue(id:'*) result=$(jq -cn --argjson issue "$issue" '{issue: $issue}') ;;
  *) printf '%s' '{"errors":[{"message":"unexpected operation"}]}___HTTP_CODE___200'; exit 0 ;;
esac
jq -cn --argjson data "$result" '{data: $data}'
printf '___HTTP_CODE___200'
CURL
chmod +x "$TMP_ROOT/bin/curl"
printf 'Replacement body' >"$TMP_ROOT/body.md"
printf 'PNGDATA' >"$TMP_ROOT/shot.png"
printf 'Document' >"$TMP_ROOT/note.txt"
printf '1: read in fixture\n' >"$TMP_ROOT/evidence.txt"
LINEAR="$TMP_ROOT/.agents/skills/linear/scripts/linear.sh"
# One input contract: omitted/empty/replaced descriptions, sync and override.
while IFS='|' read -r name action mode form override expected; do
  [[ -z "${SYNC_DESCRIPTION_CASE:-}" || "$SYNC_DESCRIPTION_CASE" == "$name" ]] || continue
  args=(issues "$action")
  if [[ "$action" == bulk-update ]]; then args+=(PROJ-0 PROJ-1); else args+=(PROJ-1); fi
  case "$form" in
    inline) args+=(--description 'Replacement body') ;;
    equals) args+=(--description='Replacement body') ;;
    empty) args+=(--description=) ;;
    file) args+=(--description-file "$TMP_ROOT/body.md") ;;
    file-equals) args+=(--description-file="$TMP_ROOT/body.md") ;;
    image) args+=(--attach "$TMP_ROOT/shot.png") ;;
    document) args+=(--attach "$TMP_ROOT/note.txt") ;;
    completion) args+=(--done-when-met all --evidence-file "$TMP_ROOT/evidence.txt" --summary report) ;;
    completion-fields) args+=(--summary report) ;;
    fields)
      args+=(--title renamed --remove-parent)
      [[ "$action" != update ]] || args+=(--clear-labels)
      ;;
  esac
  [[ "$override" != yes ]] || args+=(--synced-description)
  log="$TMP_ROOT/requests"
  : >"$log"
  rc=0
  (cd "$TMP_ROOT" && env -i HOME="$TMP_ROOT" XDG_CONFIG_HOME="$TMP_ROOT/config" \
    XDG_DATA_HOME="$TMP_ROOT/data" XDG_STATE_HOME="$TMP_ROOT/state" XDG_CACHE_HOME="$TMP_ROOT/cache" \
    PATH="$TMP_ROOT/bin:$PATH" LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM= LINEAR_REQUIRE_REACH= \
    CURL_PAYLOAD_LOG="$log" SYNC_MODE="$mode" CASE_FORM="$form" "$BASH" "$LINEAR" "${args[@]}") \
    >"$TMP_ROOT/out" 2>"$TMP_ROOT/err" || rc=$?
  if [[ "$expected" == refuse ]]; then
    assert_ne "$name refuses" "$rc" 0
    # This keyed line is the command's machine-readable refusal contract.
    assert_file_contains "$name names link and override" "$TMP_ROOT/err" \
      'linear: refused=synced-description issue=PROJ-1 github=reporter/project#42 override=--synced-description'
    assert "$name writes nothing" jq -se 'all(.[]; (.query | test("^\\s*mutation") | not))' "$log"
  else
    assert_eq "$name succeeds" "$rc" 0
    count=1
    [[ "$action" != bulk-update ]] || count=2
    case "$form" in
      document) rule='has("description") | not'; count=0 ;;
      image) rule='.description == "Reporter body\n\n![shot.png](https://uploads.linear.app/shot.png)"' ;;
      completion) rule='.stateId == "state-done" and (.description | contains("- [x] read\n  Evidence: read in fixture"))' ;;
      completion-fields) rule='.stateId == "state-done" and (has("description") | not)' ;;
      fields) rule='has("description") | not' ;;
      empty) rule='has("description") and .description == ""' ;;
      *) rule='.description == "Replacement body"' ;;
    esac
    if [[ "$form" == document ]]; then
      bindings=1
      [[ "$action" != bulk-update ]] || bindings=2
      assert "$name binds separate attachments" jq -se \
        '[.[] | select(.query | contains("attachmentCreate"))] | length == '"$bindings" "$log"
    fi
    assert "$name sends requested fields" jq -se \
      '[.[] | select(.query | contains("issueUpdate")) | .variables.input] | length == '"$count"' and all(.[]; '"$rule"')' "$log"
  fi
done <<'ROWS'
image-refuse|update|synced|image|no|refuse
image-flagged|update|synced|image|yes|pass
bulk-image-refuse|bulk-update|synced|image|no|refuse
bulk-image-flagged|bulk-update|synced|image|yes|pass
document|update|synced|document|no|pass
bulk-document|bulk-update|synced|document|no|pass
completion-refuse|complete|synced|completion|no|refuse
completion-flagged|complete|synced|completion|yes|pass
completion-unsynced|complete|none|completion|no|pass
completion-fields|complete|synced|completion-fields|no|pass
inline-refuse|update|synced|inline|no|refuse
equals-refuse|update|synced|equals|no|refuse
empty-refuse|update|synced|empty|no|refuse
file-refuse|update|synced|file|no|refuse
file-equals-refuse|update|synced|file-equals|no|refuse
bulk-refuse|bulk-update|synced|inline|no|refuse
bulk-equals-refuse|bulk-update|synced|equals|no|refuse
flagged|update|synced|inline|yes|pass
flagged-file|update|synced|file|yes|pass
flagged-bulk|bulk-update|synced|inline|yes|pass
unsynced|update|none|inline|no|pass
unsynced-bulk|bulk-update|none|inline|no|pass
null-sync|update|null|inline|no|pass
null-sync-bulk|bulk-update|null|inline|no|pass
absent-sync|update|absent|inline|no|pass
absent-sync-bulk|bulk-update|absent|inline|no|pass
other-sync|update|other|inline|no|pass
fields|update|synced|fields|no|pass
bulk-fields|bulk-update|synced|fields|no|pass
ROWS

if [[ -z "${SYNC_DESCRIPTION_CASE:-}" || "$SYNC_DESCRIPTION_CASE" == approved ]]; then
  approval="$TMP_ROOT/approval.json"
  uuid=11111111-1111-4111-8111-111111111111
  checklist=$'## Done when\n- [ ] Prove the approved branch\n- [ ] Post-merge: verify deployed behavior; Where: fixture; Why after merge: deployment; Trigger: merge; Deadline: +48h'
  if command -v sha256sum >/dev/null 2>&1; then
    digest=$(printf '%s' "$checklist" | sha256sum)
  else
    digest=$(printf '%s' "$checklist" | shasum -a 256)
  fi
  jq -cn --arg uuid "$uuid" --arg body "$checklist" --arg digest "${digest%% *}" '
    {uuid:$uuid, ask:"ask-approved", answer:"answer-approved", body:$body,
      repo:"reporter/project", number:42, verification:{kind:"bot", actor:"proof-app", digest:$digest}}
  ' >"$approval"
  comments="$TMP_ROOT/approved-comments"
  jq -c '
    ("Approved Triage checklist: " + ({uuid, ask, answer, digest:.verification.digest} | tojson)) as $marker
    | {id:"forged", botActor:null, user:{id:"fleet-user"}, body:("## Verification\n\n" + $marker +
        "\nProof: " + ({boxes:{"1":{action:"met",evidence:"outsider"}},merged_at:""} | tojson))}
  ' "$approval" >"$comments"
  log="$TMP_ROOT/approved-requests"
  : >"$log"
  approved_linear() (
    cd "$TMP_ROOT"
    env -i HOME="$TMP_ROOT" XDG_CONFIG_HOME="$TMP_ROOT/config" XDG_DATA_HOME="$TMP_ROOT/data" \
      XDG_STATE_HOME="$TMP_ROOT/state" XDG_CACHE_HOME="$TMP_ROOT/cache" PATH="$TMP_ROOT/bin:$PATH" \
      LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM= LINEAR_REQUIRE_REACH= SYNC_MODE=synced \
      CASE_FORM=approved APPROVED_UUID="$uuid" APPROVED_COMMENTS="$comments" CURL_PAYLOAD_LOG="$log" \
      PROOF_READBACK="${readback_mode:-readable}" "$BASH" "$LINEAR" issues "$@"
  )
  raw=$(approved_linear bulk-get PROJ-1 --format=raw)
  assert_jq "raw bulk issue carries GitHub sync identity" "$raw" '
    .issues.nodes[0].syncedWith == [{metadata:{owner:"Reporter",repo:"Project",number:42}}]'
  safe=$(approved_linear bulk-get PROJ-1 --format=safe)
  assert_jq "safe bulk issue does not expose sync metadata" "$safe" 'length == 1 and (.[0] | has("syncedWith") or has("github_sync") | not)'
  readback=$(approved_linear get PROJ-1 --approved-triage-file "$approval")
  assert_jq "approved read excludes the edited body and same-user forgery" "$readback" \
    '(.description | contains("- [ ] Prove the approved branch")) and (.description | contains("Outside replacement") or contains("outsider") | not)'
  rc=0
  approved_linear complete PROJ-1 --approved-triage-file "$approval" 2>"$TMP_ROOT/err" || rc=$?
  assert_ne "approved branch proof remains required" "$rc" 0
  assert_file_contains "missing approved proof is reported" "$TMP_ROOT/err" 'post-merge-checklist'
  assert "edited checklist cannot authorize a write" jq -se 'all(.[]; (.query | test("^\\s*mutation") | not))' "$log"

  printf '%s\n' '1: tested approved branch' >"$TMP_ROOT/approved-branch-proof"
  printf '%s\n' '2: observed approved deployment' >"$TMP_ROOT/approved-live-proof"
  merge_at=2026-12-01T10:00:00Z
  branch_args=(complete PROJ-1 --approved-triage-file "$approval" --post-merge-at "$merge_at"
    --done-when-met 1 --evidence-file "$TMP_ROOT/approved-branch-proof")
  approved_linear "${branch_args[@]}" >/dev/null
  approved_linear "${branch_args[@]}" >/dev/null
  assert "retry keeps one attributed branch proof" jq -se '[.[] | select(.botActor.id == "proof-app")] | length == 1' "$comments"
  cp -- "$comments" "$TMP_ROOT/branch-comments"
  live_args=(complete PROJ-1 --approved-triage-file "$approval" --done-when-met 2
    --evidence-file "$TMP_ROOT/approved-live-proof")
  approved_linear "${live_args[@]}" >/dev/null
  readback=$(approved_linear get PROJ-1 --approved-triage-file "$approval")
  assert_jq "both approved proof rows survive live reread" "$readback" '
    .merged_at == "2026-12-01T10:00:00Z" and
    (.description | contains("Evidence: tested approved branch") and contains("Evidence: observed approved deployment"))'
  assert "mirror completion wire mutations carry state only" jq -se '
    [.[] | select(.query | contains("issueUpdate")) | .variables.input]
    | length == 3 and .[0] == {stateId:"state-verifying"} and .[-1] == {stateId:"state-done"}' "$log"

  for readback_mode in failed-page wrong-actor different-id different-evidence; do
    cp -- "$TMP_ROOT/branch-comments" "$comments"
    : >"$log"
    cause=readback-unmatched
    args=("${live_args[@]}")
    case "$readback_mode" in
      failed-page) cause=readback-unread ;;
      wrong-actor) args+=(--record-evidence-only) ;;
    esac
    rc=0
    approved_linear "${args[@]}" >"$TMP_ROOT/out" 2>"$TMP_ROOT/err" || rc=$?
    assert_eq "$readback_mode leaves completion unresolved" "$rc" 1
    receipt=$(jq -Rsc '[split("\n")[] | fromjson? | select(.error == "approved-triage-proof-committed")]' "$TMP_ROOT/err")
    assert "$readback_mode reports exactly the acknowledged comment and cause" jq -e --arg cause "$cause" '
      . == [{error:"approved-triage-proof-committed",issue:"PROJ-1",comment_id:"proof-2",cause:$cause}]' <<<"$receipt"
    if [[ "$readback_mode" == failed-page ]]; then
      assert_file_contains "receipt preserves the failed continuation diagnostic" "$TMP_ROOT/err" 'fixture proof continuation unread'
    fi
    assert "$readback_mode writes one comment and no issue state or description" jq -se '
      [.[] | select(.query | test("^\\s*mutation")) | .query | test("commentCreate")] == [true]' "$log"

    readback=$(readback_mode=readable approved_linear get PROJ-1 --approved-triage-file "$approval")
    assert_jq "$readback_mode reconciles by reading the attributed later page" "$readback" '
      .completion_state == "Done" and (.description | contains("Evidence: observed approved deployment"))'
    readback_mode=readable approved_linear complete PROJ-1 --approved-triage-file "$approval" >/dev/null
    assert "$readback_mode reconciles state only without another comment" jq -se '
      [.[] | select(.query | test("^\\s*mutation")) | {comment:(.query | test("commentCreate")),input:.variables.input}]
      | length == 2 and .[0].comment and .[1] == {comment:false,input:{stateId:"state-done"}}' "$log"
  done
fi
