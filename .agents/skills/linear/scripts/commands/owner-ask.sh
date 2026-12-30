#!/bin/bash
# The mailbox's optional Linear issue projection. Mailbox owns durable receipts.
# GraphQL and jq resolve these expressions after Bash.
# shellcheck disable=SC2016
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

usage() {
    cat <<'HELP'
linear.sh owner-ask reserve|project|recover|events|close|restore|settle-legacy

Each operation takes one JSON document on stdin and returns one on stdout.
Mailbox saves reserve's issue UUID before project makes a request. Project
returns the confirmed issue and blocker bindings. Recover returns those
bindings for an existing issue or null when it is absent. Events reads bound issues
in batches. Close posts the attributed outcome on the originating issue
and verifies Done. Restore reopens a bare close recorded by mailbox.
Settle-legacy confirms a retained resolution under its original comment.

Opt in with LINEAR_OWNER_ASK_TEAM and LINEAR_OWNER_ASK_PROJECT. The owner
is resolved from ORCH_OWNER_EMAIL, or KENDEX_USER_EMAIL when unset.
HELP
}

refuse() {
    printf 'linear-owner-ask: cause=%s action=%s subject=%s\n' "$1" "$action" "${2:-${key:-none}}" >&2
    return 1
}

ask_uuid() {
    local identity origin id
    identity=$(jq -ce 'select((.origin | strings | length) > 0 and (.id | strings | length) > 0)' <<<"$1") ||
        { refuse missing-ask-identity; return 1; }
    origin=$(jq -r '.origin' <<<"$identity") || return 1
    id=$(jq -r '.id' <<<"$identity") || return 1
    linear_effect_uuid kendex-owner-ask-issue "$origin" "$id"
}

check_key() {
    local expected
    expected=$(ask_uuid "$1") || return 1
    jq -e --arg key "$expected" '.key == $key' <<<"$1" >/dev/null ||
        refuse mismatched-issue-reservation "$expected"
}

# Entity not found is distinct from transport/auth failures in common.sh.
read_by_id() {
    local entity="$1" id="$2" fields="$3" variables result rc=0
    variables=$(jq -cn --arg id "$id" '{id: $id}') || return 1
    result=$(graphql_query "query OwnerAskRead(\$id: String!) { $entity(id: \$id) { $fields } }" "$variables") || rc=$?
    if [[ "$rc" == 2 ]]; then
        printf 'null\n'
    elif [[ "$rc" == 0 ]]; then
        jq -c --arg entity "$entity" 'if has($entity) then .[$entity] else error("missing entity field") end' <<<"$result"
    else
        return 1
    fi
}

# Always read back a write, including a lost response or a duplicate from a
# competing writer. The shared transport never retries an unanswered mutation.
write_once() {
    local mutation="$1" input="$2"
    graphql_request "$mutation" "$input" >/dev/null || true
}

destination() {
    local team project owner variables info states
    team=$(resolve_team_id "$LINEAR_OWNER_ASK_TEAM") || return 1
    project=$(resolve_project_id "$LINEAR_OWNER_ASK_PROJECT" "$team" place) || return 1
    owner=$(find_user_by_email "$owner_email") || return 1
    owner=$(jq -er '.id | strings | select(length > 0)' <<<"$owner") ||
        { refuse owner-unavailable; return 1; }
    variables=$(jq -cn --arg team "$team" --arg project "$project" '{teamRef: $team, team: $team, project: $project}') || return 1
    info=$(graphql_query 'query OwnerAskDestination($teamRef: String!, $team: ID!, $project: ID!) {
      team(id: $teamRef) { id organization { id } defaultIssueState { id type } states(first: 50) {
        pageInfo { hasNextPage endCursor }
        nodes { id name type position }
      }}
      projects(filter: {id: {eq: $project}, accessibleTeams: {some: {id: {eq: $team}}}}, first: 2) {
        pageInfo { hasNextPage endCursor }
        nodes { id state }
      }
    }' "$variables") || return 1
    states=$(jq -ce --arg team "$team" --arg project "$project" "$LINEAR_PROJECT_OPEN_JQ$STATE_TYPE_CLOSED_JQ"'
      select(.team.id == $team and (.team.organization.id | strings | length) > 0)
      | select(.projects.pageInfo.hasNextPage == false and
          ([.projects.nodes[] | select(.id == $project and project_takes_issues)] | length == 1))
      | .team
      | (.states.nodes | map(select(.type == "completed"))) as $done
      | (if ($done | length) == 1 then $done[0] else ($done | map(select(.name == "Done")) | if length == 1 then .[0] else null end) end) as $done
      | (if .defaultIssueState != null and (.defaultIssueState.type | state_type_closed | not) then .defaultIssueState
         else (.states.nodes | map(select(.type == "unstarted")) | sort_by(.position) | first) end) as $open
      | select(($open.id | strings | length) > 0 and ($done.id | strings | length) > 0)
      | {workspace_id: .organization.id, open_state_id: $open.id, done_state_id: $done.id}' <<<"$info") ||
        { refuse destination-project-or-states-unavailable; return 1; }
    jq -c --arg team "$team" --arg project "$project" --arg owner "$owner" \
        '. + {team_id: $team, project_id: $project, owner_id: $owner}' <<<"$states"
}

readonly ISSUE_ASK_FIELDS='id identifier url title description archivedAt trashed team { id organization { id } } project { id } assignee { id } state { id type } createdAt'
readonly ISSUE_ASK_ATTACHMENTS='attachments { pageInfo { hasNextPage endCursor } nodes { id url title } }'

binding_verified() {
    jq -es --arg key "$key" --argjson archived "${3:-false}" "$ISSUE_RELATION_JQ"'
      .[0] as $binding | .[1] as $issue
      | ($issue | issue_owner_ask) and $issue.id == $key and $issue.id == $binding.issue_id
        and $issue.team.id == $binding.team_id and $issue.team.organization.id == $binding.workspace_id
        and $issue.project.id == $binding.project_id and $issue.assignee.id == $binding.owner_id
        and ($archived or $issue.archivedAt == null) and $issue.trashed != true
        and ($issue.state.id | strings | length) > 0
        and ($issue.state.type | strings | length) > 0
        and ($issue.url | strings | startswith("https://"))
    ' <<<"$1"$'\n'"$2" >/dev/null
}

binding_matches() {
    binding_verified "$@" || refuse issue-binding-conflict
}

read_projection() {
    local issue
    issue=$(read_by_id issue "$key" "$ISSUE_ASK_FIELDS") || return 1
    binding_matches "$1" "$issue" || return 1
    printf '%s\n' "$issue"
}

draft_issue() {
    local env="$1" formatter="$SCRIPT_DIR/../../../mailbox/scripts/lib"
    [[ -r "$formatter/owner-ask-text.jq" ]] || { refuse owner-ask-formatter-unavailable; return 1; }
    jq -ces -L "$formatter" --arg key "$key" --arg marker "$OWNER_ASK_MARKER" --argjson pictures "${2:-[]}" '
      include "owner-ask-text";
      .[1] as $env | .[0]
      | .picture_markdown = $pictures | owner_ask_text(true) as $reading
      | {input: {id: $key, title: $reading.title,
         teamId: $env.team_id, assigneeId: $env.owner_id, projectId: $env.project_id, stateId: $env.open_state_id,
         description: ([
           $reading.body,
           (.reference | ask_present | "Source reference: " + .),
           ("`" + $marker + $key + "`")
         ] | join("\n\n"))}}' <<<"$request"$'\n'"$env" || refuse invalid-ask-text
}

draft_pictures() (
    local variables="$1" scratch fallback status=0 elapsed="${_KENDEX_OWNER_ASK_ELAPSED:-0}" budget
    local skill="$SCRIPT_DIR/../../.." helper pattern check manifest
    helper="$skill/mailbox/scripts/lib/owner-ask-pictures.py"
    pattern="$skill/orch/references/secret-value.ere"
    if ! fallback=$(jq -cs '{pictures:.[0].pictures, question:(.[1].input | .title + "\n" + .description)}' \
        <<<"$request"$'\n'"$variables" | python3 -B "$helper" check-question "$pattern" 2>&1); then
        if [[ "$fallback" == secret-value ]]; then
            printf 'linear-owner-ask: picture-gate=secret-value\n' >&2
        else
            printf 'linear-owner-ask: picture-gate=unavailable\n' >&2
        fi
        jq -c '[.pictures | keys[] | "Picture \(. + 1) is unavailable."]' <<<"$request"
        return
    fi
    if ! scratch=$(mktemp -d); then printf '%s\n' "$fallback"; return; fi
    trap 'rm -rf -- "${scratch:?}"' EXIT
    # The watch bounds the entire owner-answers pass to 60 seconds. Share the
    # first 30 with all picture work, leaving the rest for issues and replies.
    [[ "$elapsed" =~ ^[0-9]{1,6}$ ]] || elapsed=0
    budget=$((30 - 10#$elapsed - SECONDS))
    if (( budget > 0 )); then
        check="$skill/mailbox/scripts/lane-mail"
        (cd -- "$PROJECT_ROOT" && manifest=$(jq -c '.pictures' <<<"$request") &&
            python3 -B "$helper" within-budget "$budget" "$BASH" -c '
            source "$1"
            source "$SCRIPT_DIR/../lib/common.sh"
            source "$SCRIPT_DIR/../lib/attachments.sh"
            upload_picture_rows "$2" "$3" "$4" "$5"
        ' _ "$SCRIPT_DIR/owner-ask.sh" "$helper" "$pattern" "$scratch" "$check" <<<"$manifest") || status=$?
    else
        status=124
    fi
    shopt -s nullglob
    jq -cs --argjson fallback "$fallback" --arg status "$status" '
      reduce .[] as $picture ($fallback; .[$picture.index] = $picture.markdown)
      | if $status == "124" then . + ["The picture upload time limit elapsed."] else . end' "$scratch"/result-*.json </dev/null
)

upload_picture_rows() (
    local helper="$1" pattern="$2" scratch="$3" check="$4" rows line index name caption path upload url label text
    rows=$(python3 -B "$helper" stage "$pattern" "$scratch" "$check") || return 1
    jq -c '.[]' <<<"$rows" >"$scratch/pictures" || return 1
    # Reuse each slot as soon as its worker exits, even if an earlier upload stalls.
    { mkfifo "$scratch/slots" && exec 3<>"$scratch/slots"; } || return 1
    printf '\n\n\n\n' >&3 || return 1
    while IFS= read -r line; do
        IFS= read -r -u 3 || return 1
        (
            trap 'printf "\n" >&3' EXIT
            index=$(jq -er '.index' <<<"$line") || return 1
            name=$(jq -r '.name' <<<"$line") || return 1
            caption=$(jq -r '.caption // ""' <<<"$line") || return 1
            path=$(jq -r '.staged // ""' <<<"$line") || return 1
            label=$(attach_markdown_label "$name") || return 1
            if [[ -n "$path" ]] && upload=$(attach_upload_file "$path") &&
                url=$(jq -er '.assetUrl | strings | select(test("^https://[^[:space:]<>()]+$"))' <<<"$upload"); then
                text="![$label]($url)${caption:+$'\n\n'$caption}"
                # The deadline may cut a write short. Only publish complete rows.
                jq -cn --argjson index "$index" --arg markdown "$text" '{index:$index,markdown:$markdown}' >"$scratch/result-$index.tmp" &&
                    mv -- "$scratch/result-$index.tmp" "$scratch/result-$index.json"
            fi
        ) &
    done <"$scratch/pictures"
    wait
)

read_waiting() {
    local values refs=() ref rows workspace
    values=$(jq -rs '
      .[0] as $request | .[1] as $binding
      | [($binding.origin_issue_id // $request.issue // empty), ($request.blocked_refs // [])[]]
      | if all(.[]; type == "string" and test("\\S") and (test("[\\r\\n]") | not))
        then unique[] else error("invalid waiting reference") end' <<<"$request"$'\n'"$1") || return 1
    if [[ -z "$values" ]]; then
        printf '{"nodes":[],"refs":{}}\n'
        return 0
    fi
    while IFS= read -r ref; do
        refs+=("$ref")
    done <<<"$values"
    values=$(linear_issue_refs refs "${refs[@]}") || return 1
    rows=$(linear_issue_refs_read "id identifier trashed team { organization { id } } $ISSUE_BLOCKED_BY_FIELDS" "$values") || return 1
    workspace=$(jq -er '.workspace_id' <<<"$1") || return 1
    jq -ce --arg key "$key" --arg workspace "$workspace" '
      select(all(.nodes[]; .id != $key and .trashed != true and .team.organization.id == $workspace))
    ' <<<"$rows" || refuse waiting-issue-conflict
}

relation_match() {
    local waiting="$1" target="$2"
    jq -c --arg key "$key" --arg target "$target" "$ISSUE_RELATION_JQ"'
      [.nodes[] | select(.id == $target) | issue_blocked_by_relations(.inverseRelations.nodes)[] | select(.issue.id == $key)]
      | if length > 1 then error("duplicate owner ask blocking relation") else first // false end
      ' <<<"$waiting"
}

conversation_link() {
    local expected="$1" previous="$2" issue="$3" url pinned found
    url=$(jq -r '.url | strings | select(test("^https://[^<>[:space:]]+$"))' <<<"$request") || return 1
    pinned=$(jq -r '.conversation.url // empty' <<<"$previous") || return 1
    if [[ -n "$pinned" && -n "$url" && "$pinned" != "$url" ]]; then
        refuse conversation-binding-conflict
        return 1
    fi
    url="${pinned:-$url}"
    if [[ -z "$url" ]]; then
        printf 'null\n'
        return 0
    fi
    found=$(jq -c --arg url "$url" 'first(.attachments.nodes[] | select(.url == $url) | {id,url}) // null' <<<"$issue") || return 1
    if [[ "$found" == null ]]; then
        # Linear makes the URL unique per issue (linear.app/developers/attachments).
        # Read the exact issue and URL after an uncertain response.
        attach_create_issue_attachment "$key" "$url" 'Owner conversation' || true
        issue=$(read_by_id issue "$key" "$ISSUE_ASK_FIELDS $ISSUE_ASK_ATTACHMENTS") || return 1
        binding_matches "$expected" "$issue" || return 1
        found=$(jq -c --arg url "$url" 'first(.attachments.nodes[] | select(.url == $url) | {id,url}) // null' <<<"$issue") || return 1
    fi
    jq -ce 'select(.id | strings | length > 0)' <<<"$found" || refuse conversation-link-unconfirmed
}

project() {
    local expected previous issue variables waiting desired row target relation relation_id conversation pictures receipts='[]' fresh=false
    expected=$(destination) || return 1
    expected=$(jq -c --arg key "$key" '. + {key: $key, issue_id: $key}' <<<"$expected") || return 1
    previous=$(jq -c '.binding // {}' <<<"$request") || return 1
    jq -es '.[0] as $previous | .[1] as $expected
      | if ($previous.issue_id // null) != null
        then all(["key","issue_id","owner_id","team_id","project_id","workspace_id"][]; $previous[.] == $expected[.])
        else true end' <<<"$previous"$'\n'"$expected" >/dev/null || { refuse destination-binding-conflict; return 1; }
    issue=$(read_by_id issue "$key" "$ISSUE_ASK_FIELDS $ISSUE_BLOCKS_FIELDS $ISSUE_ASK_ATTACHMENTS") ||
        { refuse issue-read-unavailable; return 1; }
    if [[ "$issue" == null ]]; then
        if jq -e '.issue_id != null' <<<"$previous" >/dev/null; then refuse bound-issue-missing; return 1; fi
        if [[ "$action" == recover ]]; then
            printf 'null\n'
            return 0
        fi
        fresh=true
    else
        binding_matches "$expected" "$issue" || return 1
    fi
    # Read all waiting issues before creating a projection, then verify both
    # sides of every relation. This leaves the waiting issue's fields alone.
    waiting=$(read_waiting "$(jq -cs '.[0] + (.[1] | {workspace_id})' <<<"$previous"$'\n'"$expected")") || return 1
    if [[ "$fresh" == true ]]; then
        variables=$(draft_issue "$expected") || return 1
        if jq -e '.pictures | type == "array" and length > 0' <<<"$request" >/dev/null; then
            pictures=$(draft_pictures "$variables") || return 1
            variables=$(draft_issue "$expected" "$pictures") || return 1
        fi
        write_once 'mutation OwnerAskCreate($input: IssueCreateInput!) { issueCreate(input: $input) { success } }' "$variables"
        issue=$(read_by_id issue "$key" "$ISSUE_ASK_FIELDS $ISSUE_BLOCKS_FIELDS $ISSUE_ASK_ATTACHMENTS") || return 1
        [[ "$issue" != null ]] || { refuse issue-create-unconfirmed; return 1; }
        binding_matches "$expected" "$issue" || return 1
    fi
    desired=$(jq -c '[.nodes[].id]' <<<"$waiting") || return 1
    jq -e --argjson desired "$desired" "$ISSUE_RELATION_JQ"'
      all(issue_blocks_relations(.relations.nodes)[]; .relatedIssue.id as $id | $desired | index($id) != null)
    ' <<<"$issue" >/dev/null || { refuse unexpected-blocked-issue; return 1; }
    while IFS= read -r target; do
        [[ -n "$target" ]] || continue
        relation_id=$(linear_effect_uuid kendex-owner-ask-block "$key" "$target") || return 1
        relation=$(relation_match "$waiting" "$target") || return 1
        if [[ "$relation" == false ]]; then
            variables=$(jq -cn --arg id "$relation_id" --arg ask "$key" --arg target "$target" \
                '{input:{id:$id, type:"blocks", issueId:$ask, relatedIssueId:$target}}') || return 1
            write_once 'mutation OwnerAskBlock($input: IssueRelationCreateInput!) { issueRelationCreate(input: $input) { success } }' "$variables"
        elif ! jq -e --arg id "$relation_id" '.id == $id' <<<"$relation" >/dev/null; then
            refuse relation-binding-conflict "$target"
            return 1
        fi
        receipts=$(jq -c --arg target "$target" --arg id "$relation_id" '. + [{issue_id:$target,id:$id}]' <<<"$receipts") || return 1
    done <<<"$(jq -r '.[]' <<<"$desired")"
    if [[ "$receipts" != '[]' ]]; then
        waiting=$(read_waiting "$(jq -cs '.[0] + (.[1] | {workspace_id})' <<<"$previous"$'\n'"$expected")") || return 1
        issue=$(read_by_id issue "$key" "$ISSUE_ASK_FIELDS $ISSUE_BLOCKS_FIELDS $ISSUE_ASK_ATTACHMENTS") || return 1
        binding_matches "$expected" "$issue" || return 1
        jq -es --arg key "$key" "$ISSUE_RELATION_JQ"'
          .[0] as $issue | .[1] as $waiting | .[2]
          | all(.[]; . as $receipt
            | any(($issue | issue_blocks_relations(.relations.nodes))[];
                .id == $receipt.id and .relatedIssue.id == $receipt.issue_id)
              and any($waiting.nodes[] | select(.id == $receipt.issue_id) | issue_blocked_by_relations(.inverseRelations.nodes)[];
                .id == $receipt.id and .issue.id == $key and (.issue | issue_is_open) == ($issue | issue_is_open)))
        ' <<<"$issue"$'\n'"$waiting"$'\n'"$receipts" >/dev/null || { refuse blocker-write-unconfirmed; return 1; }
    fi
    row=$(jq -cs '
      .[0] as $request | .[1] as $previous | .[2] as $waiting
      | ($previous.origin_issue_id // $request.issue // null) as $origin
      | if $origin == null then {origin_issue_id:null,origin_identifier:null}
        else ($waiting.refs[$origin] // $waiting.refs[$origin | ascii_upcase]) as $ref
        | first($waiting.nodes[] | select(.identifier == $ref)
          | {origin_issue_id:.id,origin_identifier:.identifier}) // error("origin issue unavailable") end' \
        <<<"$request"$'\n'"$previous"$'\n'"$waiting") || return 1
    conversation=$(conversation_link "$expected" "$previous" "$issue") || return 1
    jq -ces --argjson relations "$receipts" --argjson origin "$row" --argjson conversation "$conversation" '
      .[0] + (.[1] | {url, identifier, state_id: .state.id, state_type: .state.type}) +
      {relations:$relations,conversation:$conversation} + $origin
      + (.[2] | {completed,outcome_id} | with_entries(select(.value != null)))
      ' <<<"$expected"$'\n'"$issue"$'\n'"$previous"
}

events() {
    local entries entry ids rows issue outcome waiting_ids waiting='{"nodes":[],"missing":[]}' cause checked comments all_outcomes
    entries=$(jq -ce '.bindings | select(type == "array" and (length == (map(.key) | unique | length)))' <<<"$request") ||
        { refuse invalid-event-bindings; return 1; }
    ids=$(jq -ce '
      map(.key) | select(all(.[]; strings | test("\\A[0-9a-f-]{36}\\z")))
    ' <<<"$entries") || { refuse invalid-event-issue-id; return 1; }
    if [[ "$ids" == '[]' ]]; then
        printf '{"events":[],"bindings":[],"failures":[]}\n'
        return 0
    fi
    local read_fields out='[]'
    # The shared pager uses this selection on the continuation too.
    # shellcheck disable=SC2034
    local LINEAR_OWNER_ASK_COMMENTS=1
    read_fields="$ISSUE_ASK_FIELDS $ISSUE_BLOCKS_FIELDS $ISSUE_ASK_ATTACHMENTS
       comments(first: 15) { pageInfo { hasNextPage endCursor } nodes { $(linear_connection_fields issue comments) } }
       history(first: 15) { pageInfo { hasNextPage endCursor } nodes { $(linear_connection_fields issue history) } }"
    rows=$(linear_issue_refs_read "$read_fields" "$ids" report-missing) || return 1
    comments=$(jq -c '[.nodes[].comments.nodes[]]' <<<"$rows") || return 1
    all_outcomes=$(linear_owner_ask_outcome_ids "$comments") || return 1
    waiting_ids=$(jq -c '[.[].binding.relations[]?.issue_id] | unique' <<<"$entries") || return 1
    if [[ "$waiting_ids" != '[]' ]]; then
        waiting=$(linear_issue_refs_read "id identifier trashed team { organization { id } } $ISSUE_BLOCKED_BY_FIELDS" "$waiting_ids" report-missing) || return 1
    fi
    while IFS= read -r entry; do
        [[ -n "$entry" ]] || continue
        key=$(jq -er '.key' <<<"$entry") || return 1
        check_key "$entry" || return 1
        issue=$(jq -c --arg key "$key" 'first(.nodes[] | select(.id == $key)) // null' <<<"$rows") || return 1
        cause=""
        if [[ "$issue" == null ]]; then
            jq -e --arg key "$key" '.missing | index($key) != null' <<<"$rows" >/dev/null || return 1
            cause="bound-issue-missing"
        else
            checked=0
            binding_verified "$(jq -c '.binding' <<<"$entry")" "$issue" "$(jq -c '.resolved == true' <<<"$entry")" || checked=$?
            case "$checked" in
                0) ;;
                1) cause="issue-binding-conflict" ;;
                *) return "$checked" ;;
            esac
        fi
        if [[ -n "$cause" ]]; then
            out=$(jq -cs --arg cause "$cause" '.[0] + [{failure:(.[1] | {origin,id,key,cause:$cause,subject:.key})}]' \
                <<<"$out"$'\n'"$entry") || return 1
            continue
        fi
        outcome=$(linear_effect_uuid kendex-owner-ask-outcome "$key") || return 1
        out=$(jq -ces --arg outcome "$outcome" "$ISSUE_RELATION_JQ$STATE_TYPE_CLOSED_JQ"'
          def event($entry; $issue; $owner; $kind; $text):
              if (.id | type == "string") and (.createdAt | type == "string") and ($text | type == "string")
              then {origin:$entry.origin, id:$entry.id, key:$entry.key, issue:$issue.id,
                idempotency_key:("linear:" + .id), source_id:.id, actor:$owner, text:$text, at:.createdAt, kind:$kind}
              else error("owner event has unreadable metadata") end;
          .[1] as $entry | .[2] as $issue | $entry.binding.owner_id as $owner
          | ($entry.binding.relations // []) as $expected
          | (issue_blocks_relations($issue.relations.nodes)
             | map({id,issue_id:.relatedIssue.id})) as $actual
          | (.[3].nodes | map(select(.id as $id | any($expected[]; .issue_id == $id)))) as $waiting
          | [$waiting[] | .id as $target | issue_blocked_by_relations(.inverseRelations.nodes)[]
              | select(.issue.id == $issue.id) | {id,issue_id:$target}] as $inverse
          | ([.[3].missing[] as $gone | select(any($expected[]; .issue_id == $gone)) | $gone] | first) as $missing
          | ((if $missing != null then {cause:"blocked-issue-missing",subject:$missing}
              elif ($actual - $expected) != [] or ($inverse - $expected) != []
                or ($actual | unique_by(.issue_id) | length) != ($actual | length)
                or ($inverse | unique_by(.issue_id) | length) != ($inverse | length)
                or any($waiting[]; .trashed == true or .team.organization.id != $entry.binding.workspace_id)
              then {cause:"relation-binding-conflict",subject:$issue.id} else null end)) as $edge_failure
          | .[4] as $outcomes
          | [$issue.comments.nodes[] | select(.user.id == $owner and .botActor == null and .id != $outcome)
              | select(.id as $id | $outcomes | index($id) == null)] as $comments
          | ($issue.history.nodes | map(select(.toStateId != null)) | sort_by(.createdAt)) as $transitions
          | ($edge_failure //
              if ($entry.binding.completed == true and $issue.state.id != $entry.binding.done_state_id)
                or ($entry.resolved != true and ($issue.state.type | state_type_closed)
                    and ($issue.state.type != "completed"
                      or ($transitions | last | .actorId != $owner or .botActor != null or .toStateId != $issue.state.id)))
              then {cause:"state-binding-conflict",subject:$issue.id} else null end) as $failure
          | ($entry.binding.conversation.url // null) as $conversation
          | ($conversation != null and (any($issue.attachments.nodes[]; .url == $conversation) | not)) as $link_missing
          | .[0] + [if $failure != null then {failure:($entry | {origin,id,key} + $failure)} else {
            binding: ($entry | .binding += ($issue | {state_id:.state.id,state_type:.state.type,url,identifier})
                      | .needs_project = (($expected - $actual) != [] or ($expected - $inverse) != [] or $link_missing)),
            events: [
              ($comments[] | event($entry; $issue; $owner; "comment"; .body)),
              (if $entry.resolved == true then empty else
                $transitions | to_entries[] | .key as $position | .value
                | select(.actorId == $owner and .botActor == null
                    and (.toStateId == $entry.binding.done_state_id or .toState.type == "completed"))
                | . as $close
                | ($position == ($transitions | length) - 1 and .toStateId == $issue.state.id) as $current
                | ([$transitions[:$position][] | select(.toState.type != null and (.toState.type | state_type_closed | not))]
                    | last | .createdAt // $issue.createdAt // "") as $opened
                | event($entry; $issue; $owner; "bare_close"; ("Owner Task on " + $issue.identifier + ": what did you decide or do when you moved this issue to Done?"))
                  + {current:$current, candidate_ids: [$comments[] | select(.createdAt >= $opened
                     and ($current or .createdAt <= $close.createdAt)) | "linear:" + .id]}
               end)
            ]} end]' <<<"$out"$'\n'"$entry"$'\n'"$issue"$'\n'"$waiting"$'\n'"$all_outcomes") ||
            { refuse event-binding-conflict; return 1; }
    done <<<"$(jq -c '.[]' <<<"$entries")"
    jq -c '{bindings: map(.binding // empty), failures: map(.failure // empty),
        events: ([.[].events[]?] | sort_by((.kind == "bare_close"), .at, .source_id))}' <<<"$out"
}

check_bound() {
    local binding="$1" org
    org=$(graphql_request 'query OwnerAskWorkspace { organization { id } }' '{}') || return 1
    jq -es '.[0].workspace_id == .[1].organization.id and (.[0].workspace_id | strings | length) > 0' \
        <<<"$binding"$'\n'"$org" >/dev/null || refuse workspace-binding-conflict
}

set_state() {
    local binding="$1" target="$2" issue="$3" variables
    if ! jq -e --arg target "$target" '.state.id == $target' <<<"$issue" >/dev/null; then
        variables=$(jq -cn --arg id "$key" --arg state "$target" '{id:$id,input:{stateId:$state}}') || return 1
        write_once 'mutation OwnerAskState($id: String!, $input: IssueUpdateInput!) {
          issueUpdate(id: $id, input: $input) { success }
        }' "$variables"
        issue=$(read_projection "$binding") || return 1
        jq -e --arg target "$target" '.state.id == $target' <<<"$issue" >/dev/null ||
            { refuse state-write-unconfirmed "$target"; return 1; }
    fi
    printf '%s\n' "$issue"
}

confirm_outcome() {
    local input="$1" id comment
    id=$(jq -er '.input.id' <<<"$input") || return 1
    comment=$(read_by_id comment "$id" 'id body parent { id } issue { id }') || return 1
    if [[ "$comment" == null ]]; then
        write_once 'mutation OwnerAskOutcome($input: CommentCreateInput!) { commentCreate(input: $input) { success } }' "$input"
        comment=$(read_by_id comment "$id" 'id body parent { id } issue { id }') || return 1
    fi
    # A retry can find an outcome written before the label changed.
    jq -es "$OWNER_RULING_JQ"'
      def clean: gsub("\r\n"; "\n") | sub("\n+\\z"; "");
      .[0].input as $input | .[1] | .id == $input.id and .issue.id == $input.issueId and .parent.id == $input.parentId
        and ((.body | strings | clean) as $actual | ($input.body | clean) as $expected
          | $actual == $expected
            or $actual == ($expected | sub("\\A(?<prefix>[^\n]+\n\n)Owner Task outcome "; "\(.prefix)Owner ask outcome "))
            or ($input.parentId != null and (.body | ruling_body)))
      ' <<<"$input"$'\n'"$comment" >/dev/null || refuse outcome-write-unconfirmed-or-conflicting "$id"
}

settle_legacy() {
    local ref parent source original id input
    ref=$(jq -er '.issue | strings | select(length > 0)' <<<"$request") || { refuse missing-legacy-source; return 1; }
    parent=$(jq -er '.comment | strings | select(length > 0)' <<<"$request") || { refuse missing-legacy-comment; return 1; }
    id=$(jq -ern --arg parent "$parent" "$OWNER_RULING_JQ"'$parent | ruling_id') ||
        { refuse invalid-legacy-comment "$parent"; return 1; }
    source=$(resolve_issue_id "$ref") || { refuse unreadable-legacy-source "$ref"; return 1; }
    original=$(read_by_id comment "$parent" 'id parent { id } issue { id trashed }') || return 1
    jq -e --arg id "$parent" --arg source "$source" '
      .id == $id and .parent == null and .issue.id == $source and .issue.trashed != true
      ' <<<"$original" >/dev/null || { refuse legacy-comment-binding-conflict "$parent"; return 1; }
    input=$(jq -ce --arg id "$id" --arg source "$source" --arg parent "$parent" '
      def nonempty: strings | select(test("\\S"));
      (.outcome | nonempty) as $outcome | (.actor | nonempty) as $actor
      | {input: {id:$id, issueId:$source, parentId:$parent,
         body:("This question closed on its answer.\n\nOwner Task outcome (reported by " + $actor + "):\n\n" + $outcome)}}
      ' <<<"$request") || { refuse missing-outcome-text-or-attribution; return 1; }
    confirm_outcome "$input" || return 1
    jq -cn --arg parent "$parent" --arg id "$id" '{comment_id:$parent,outcome_id:$id}'
}

close() {
    local binding issue source outcome_id=null input status target
    binding=$(jq -ce '.binding' <<<"$request") || return 1
    check_bound "$binding" || return 1
    issue=$(read_projection "$binding") || return 1
    if jq -e '.state.type == "canceled" or .state.type == "duplicate"' <<<"$issue" >/dev/null; then
        refuse close-state-conflict
        return 1
    fi
    source=$(jq -r '.origin_issue_id // empty' <<<"$binding") || return 1
    if [[ -n "$source" ]]; then
        local source_row
        source_row=$(read_by_id issue "$source" 'id identifier trashed team { organization { id } }') || return 1
        jq -es '.[0].origin_issue_id == .[1].id and .[1].trashed != true and .[0].workspace_id == .[1].team.organization.id' \
            <<<"$binding"$'\n'"$source_row" >/dev/null || { refuse unreadable-origin-issue "$source"; return 1; }
        binding=$(jq -ces '.[0] + {origin_identifier:.[1].identifier}' <<<"$binding"$'\n'"$source_row") || return 1
        outcome_id=$(linear_effect_uuid kendex-owner-ask-outcome "$key") || return 1
        input=$(jq -ce --arg id "$outcome_id" --arg source "$source" --arg marker "$OWNER_ASK_OUTCOME_MARKER$key -->" '
          def nonempty: strings | select(test("\\S"));
          (.outcome | nonempty) as $outcome | (.actor | nonempty) as $actor
          | {input: {id:$id, issueId:$source, body:($marker + "\n\nOwner Task outcome (reported by " + $actor + "):\n\n" + $outcome)}}
          ' <<<"$request") || { refuse missing-outcome-text-or-attribution; return 1; }
        confirm_outcome "$input" || return 1
    fi
    target=$(jq -er '.done_state_id | strings | select(length > 0)' <<<"$binding") || return 1
    status=$(set_state "$binding" "$target" "$issue") || return 1
    jq -e '.state.type == "completed"' <<<"$status" >/dev/null || { refuse completion-state-conflict; return 1; }
    jq -ces --arg outcome "$outcome_id" '.[0] + (.[1] | {state_id:.state.id,state_type:.state.type,url,identifier})
      + {outcome_id:(if $outcome == "null" then null else $outcome end),completed:true}' <<<"$binding"$'\n'"$status"
}

restore() {
    local binding issue history event previous status
    binding=$(jq -ce '.binding' <<<"$request") || return 1
    check_bound "$binding" || return 1
    issue=$(read_projection "$binding") || return 1
    # An event concurrent with a later human move can only restore the exact
    # close it recorded. Replaying after our own reopen returns the live state.
    if jq -e '.state.type == "completed"' <<<"$issue" >/dev/null; then
        event=$(jq -er '.event_id | strings | ltrimstr("linear:")' <<<"$request") || return 1
        history=$(read_by_id issue "$key" \
            "id history(first: 25) { pageInfo { hasNextPage endCursor } nodes { $(linear_connection_fields issue history) } }") || return 1
        previous=$(jq -ers --arg event "$event" '
          .[0] as $binding | .[1].state.id as $state | .[2].history.nodes
          | map(select(.toStateId != null)) | sort_by(.createdAt) | last
          | select(.id == $event and .actorId == $binding.owner_id and .botActor == null and .toStateId == $state)
          | if .fromState != null and (.fromState.type | IN("completed", "canceled", "duplicate") | not) then .fromState.id
            else $binding.open_state_id end
          ' <<<"$binding"$'\n'"$issue"$'\n'"$history") || { refuse restore-state-conflict "$event"; return 1; }
        status=$(set_state "$binding" "$previous" "$issue") || return 1
    elif jq -e "$STATE_TYPE_CLOSED_JQ"'.state.type | state_type_closed' <<<"$issue" >/dev/null; then
        refuse restore-state-conflict
        return 1
    else
        status="$issue"
    fi
    jq -ces '.[0] + (.[1] | {state_id:.state.id,state_type:.state.type,url,identifier}) + {restored:true}' <<<"$binding"$'\n'"$status"
}

# The bounded picture worker reuses these functions inside its own process.
[[ "${BASH_SOURCE[0]}" == "$0" ]] || return 0
action="${1:-help}"
case "$action" in
    help|--help|-h) usage; exit 0 ;;
    reserve|project|recover|events|close|restore|settle-legacy) ;;
    *) usage >&2; exit 1 ;;
esac
if [[ "$#" != 1 ]]; then usage >&2; exit 1; fi
request=$(jq -ces 'if length == 1 and (.[0] | type == "object") then .[0] else error("expected one request object") end') || exit 1
if [[ "$action" == reserve ]]; then
    # Reservation uses the same UUID derivation without loading credentials.
    # shellcheck source=../lib/formatters.sh
    source "$SCRIPT_DIR/../lib/formatters.sh"
    key=$(ask_uuid "$request") || exit 1
    jq -cn --arg key "$key" '{key:$key}'
    exit
fi

# shellcheck source=../lib/common.sh
source "$SCRIPT_DIR/../lib/common.sh"
# shellcheck source=../lib/attachments.sh
source "$SCRIPT_DIR/../lib/attachments.sh"
if [[ "$action" == settle-legacy ]]; then
    settle_legacy
    exit
fi
[[ "$action" == events ]] || check_key "$request" || exit 1
key=$(jq -r '.key // empty' <<<"$request") || exit 1
owner_email="${ORCH_OWNER_EMAIL:-${KENDEX_USER_EMAIL:-}}"
if [[ -z "${LINEAR_OWNER_ASK_TEAM:-}" || -z "${LINEAR_OWNER_ASK_PROJECT:-}" || -z "$owner_email" ]]; then
    refuse destination-unconfigured
    exit 1
fi
case "$action" in
    recover) project ;;
    *) "$action" ;;
esac
