#!/bin/bash
# Linear GraphQL API - Comment Operations
# Usage: comments.sh <action> [options]

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

show_help() {
    cat << 'EOF'
Comment Operations

Usage: comments.sh <action> [options]

Actions:
  list       List comments on an issue
  bulk-list  List the comments of several issues in one read
  bulk-get   Read comment URLs by comment ID
  proof-get  Read one comment by UUID, including body, issue and author
  owner-questions --id ASK  Read the legacy comment ID for a retained mailbox ask
  create     Create a new comment
  react COMMENT_ID --emoji NAME  Add your reaction to a comment
  update  Update an existing comment
  delete  Delete a comment

List:
  comments.sh list <issue-id>
                        Every comment of the issue: a list past one page
                        takes further requests. In the safe format (and
                        bulk-list's) a body reads without the attribution
                        line create opens it with: the body its caller
                        posted. --format=raw keeps the stored body.

Bulk List:
  comments.sh bulk-list <ID1> <ID2> ... [--stdin] [--format=safe|raw]
                        One object keyed by identifier, each value that
                        issue's comment list ([] when it has none). Issues
                        are read 50 to a request; an issue whose comments
                        run past one page, or an identifier that request
                        leaves unanswered, takes further requests. An
                        identifier Linear has no issue for refuses the whole
                        read with a `missing` list; a lookup that fails any
                        other way (a quota, a 5xx) fails it with no
                        `missing`. --stdin reads one identifier per line.

Bulk Get:
  comments.sh bulk-get <COMMENT_ID> ...
                        One object keyed by comment ID, with a url field in
                        each value. Absent comments have no entry.

Create Options:
  --body <text>         Comment body (required unless --body-file or --attach is set)
  --body-file <path>    Read comment body from file (preferred for markdown)
  --parent <id>         Parent comment ID for replies
  --no-attribution      Post the body as supplied, with no attribution line
  --id <uuid>           The new comment's own ID, a UUID v4 the caller mints.
                        Linear keeps an ID unique, so a create resent after an
                        unconfirmed answer cannot post a second comment; read
                        `comments proof-get UUID` to learn whether the first
                        one landed
  --attach <path>       Upload a file to Linear and reference it in the body
                        (repeatable). Images embed as ![name](assetUrl); other
                        files append a [name](assetUrl) markdown link. Composes
                        with --body/--body-file; missing/unreadable paths
                        refuse before any API call.
  Every created body opens with the line
    > Posted by Agent: NAME, Model: MODEL, Effort: EFFORT
  and a blank line. Each value is what orch's `orch-runtime session` reads
  for the caller's bound lane or controller: the agent from its launch,
  the model from the session, and the effort from the session or its launch.
  A value it does not read is unknown. A body that already opens with such
  a line has it replaced.
  --no-attribution leaves both out.

React:
  comments.sh react <comment-id> --emoji <name>
                        Adds the emoji as the caller to the comment through
                        Linear's reactionCreate. Linear returns the caller's
                        existing reaction where it already stands, so a
                        repeat adds none. Exits nonzero unless Linear
                        answers success.

Update Options:
  --body <text>         New comment body (required unless --body-file is set)
  --body-file <path>    Read new comment body from file
  --attach <path>       Upload a file and append its link to the replacement
                        body (repeatable). Include any links to keep in the body.

Examples:
  comments.sh list PROJ-42
  comments.sh create PROJ-42 --body "Starting work on this task"
  comments.sh create PROJ-42 --body-file tmp/comment.md
  comments.sh create PROJ-42 --body "See capture" --attach tmp/screenshot.png
  comments.sh update <comment-id> --body "Updated comment text"
  comments.sh delete <comment-id>
EOF
}
case "${1:-help}" in
    help|--help|-h) show_help; exit 0 ;;
    owner-questions) LINEAR_SKIP_API_KEY_RESOLUTION=1 ;;
esac

source "$SCRIPT_DIR/../lib/common.sh"
source "$SCRIPT_DIR/../lib/attachments.sh"

# Ruling UUIDs flip the high bit, outside this reserved question prefix.
readonly OWNER_QUESTION_PREFIX=a54c6f77-50d1

owner_question_id() {
    local hash hash_command=(shasum -a 256)
    if command -v sha256sum >/dev/null 2>&1; then hash_command=(sha256sum); fi
    hash=$(printf '%s' "$1" | "${hash_command[@]}") || return 1
    printf '%s-4%s-8%s-%s\n' "$OWNER_QUESTION_PREFIX" "${hash:0:3}" "${hash:3:3}" "${hash:6:12}"
}

read_body_file() {
    local body_file="$1"
    if [[ -z "$body_file" ]]; then
        echo '{"error": "--body-file requires a non-empty path argument"}' >&2
        return 1
    fi
    if [[ ! -r "$body_file" ]]; then
        echo "{\"error\": \"--body-file path not readable: $body_file\"}" >&2
        return 1
    fi
    body=$(<"$body_file")
}

list_comments() {
    local issue_id=""
    FORMAT="${DEFAULT_FORMAT}"

    # Parse arguments
    while [[ $# -gt 0 ]]; do
        case "$1" in
            --format) FORMAT="$2"; shift 2 ;;
            --format=*) FORMAT="${1#--format=}"; shift ;;
            *) issue_id="$1"; shift ;;
        esac
    done

    if [ -z "$issue_id" ]; then
        echo '{"error": "Issue ID required"}' >&2
        return 1
    fi

    local query='
    query ListComments($issueId: String!) {
        issue(id: $issueId) {
            id
            comments {
                pageInfo { hasNextPage endCursor }
                nodes {
                    id
                    body
                    createdAt
                    updatedAt
                    user { name email }
                    user { id }
                    parent { id }
                    url
                }
            }
        }
    }'

    local variables
    variables=$(jq -cn --arg id "$issue_id" '{issueId: $id}') || return 1
    local result
    result=$(graphql_query "$query" "$variables") || return 1

    # Apply output format
    case "$FORMAT" in
        raw)
            linear_public_result "$result"
            ;;
        safe|*)
            format_comments_list "$result"
            ;;
    esac
}

# The comments of several issues, keyed by identifier, read 50 issues to a
# request; archived issues are included, since their comments still answer a
# history read.
bulk_list_comments() {
    local identifiers=() line
    FORMAT="${DEFAULT_FORMAT}"

    while [[ $# -gt 0 ]]; do
        case "$1" in
        --stdin)
            while IFS= read -r line || [[ -n "$line" ]]; do [[ -n "$line" ]] && identifiers+=("$line"); done
            shift
            ;;
        --format)
            linear_require_option_value "$@" || return 1
            FORMAT="$2"
            shift 2
            ;;
        --format=*)
            FORMAT="${1#--format=}"
            shift
            ;;
        -*)
            echo "{\"error\": \"Unknown option: $1. Run --help for valid options.\"}" >&2
            return 1
            ;;
        *)
            [[ -n "$1" ]] && identifiers+=("$1")
            shift
            ;;
        esac
    done

    linear_require_format "$FORMAT" safe raw || return 1

    # The output is keyed by identifier, so a UUID refuses too.
    local id_json
    id_json=$(linear_issue_refs identifiers ${identifiers[@]+"${identifiers[@]}"}) || return 1

    local fields='
                id
                identifier
                comments {
                    pageInfo { hasNextPage endCursor }
                    nodes {
                        id
                        body
                        createdAt
                        updatedAt
                        user { name email }
                        user { id }
                        botActor { id }
                        parent { id }
                        url
                    }
                }'
    local result
    result=$(linear_issue_refs_read "$fields" "$id_json") || return 1

    local listing
    listing=$(jq -s --arg format "$FORMAT" "$COMMENT_SAFE_JQ$OWNER_RULING_JQ"'
        .[0] as $ids | .[1].refs as $refs
        | (.[1].nodes | map({key: .identifier, value: .comments.nodes}) | from_entries) as $read
        | reduce $ids[] as $i ({}; .[$i] = $read[$refs[$i]])
        | if $format == "raw" then . else map_values(map(
            (if has("botActor") and (.botActor == null or (.botActor.id | type == "string" and length > 0))
              then {bot_actor_id: .botActor.id} else {} end) as $actor
            | comment_safe + $actor | .ruling = owner_ruling)) end' <<<"$id_json"$'\n'"$result") || return 1
    if [[ "$FORMAT" == raw ]]; then
        printf '%s\n' "$listing"
    else
        flag_owner_ask_outcomes "$listing"
    fi
}

# A legacy mailbox may read an outcome on its waiting item under the same
# credential as an owner reply. Only the adapter's immutable ID proves it.
flag_owner_ask_outcomes() {
    local listing="$1" comments verified
    comments=$(jq -c '[.[][]]' <<<"$listing") || return 1
    verified=$(linear_owner_ask_outcome_ids "$comments") || return 1
    jq -cs '.[1] as $verified | .[0] |
      map_values(map(if .id as $id | $verified | index($id) != null then .owner_ask_outcome = true else . end))
    ' <<<"$listing"$'\n'"$verified"
}

bulk_get_comments() {
    if [[ $# -eq 0 ]]; then
        printf '{}\n'
        return
    fi
    local query='query BulkGetComments($filter: CommentFilter!, $first: Int!, $after: String) {
        comments(filter: $filter, first: $first, after: $after, includeArchived: true) {
            pageInfo { hasNextPage endCursor }
            nodes { id url }
        }
    }'
    local variables result
    variables=$(jq -cn --args '{filter: {id: {in: $ARGS.positional}}}' -- "$@") || return 1
    result=$(LINEAR_LIST_BOUND=all linear_list_read "$query" "$variables" comments) || return 1
    jq -c '.comments.nodes | map({key: .id, value: {url}}) | from_entries' <<<"$result"
}

# A complete empty result is the only confirmation that the UUID is absent.
# Keep the stored body, issue and both actor fields for exact readback.
proof_get_comment() {
    if [[ $# -ne 1 || ! "$1" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$ ]]; then
        jq -cn '{error: "verification-comment-uuid-invalid"}' >&2
        return 1
    fi
    local query='query VerificationComment($filter: CommentFilter!, $first: Int!, $after: String) {
        comments(filter: $filter, first: $first, after: $after, includeArchived: true) {
            pageInfo { hasNextPage endCursor }
            nodes { id body issue { id } user { id } botActor { id } }
        }
    }'
    local variables result
    variables=$(jq -cn --arg id "$1" '{filter:{id:{eq:$id}}}') || return 1
    result=$(LINEAR_LIST_BOUND=all linear_list_read "$query" "$variables" comments) || return 1
    jq -ce --arg id "$1" '
        .comments.nodes | select(type == "array")
        | if length == 0 then {status:"absent"}
          elif length == 1 and .[0].id == $id
            and (.[0] | has("botActor") and has("user")
              and (.issue.id | type == "string" and length > 0)
              and (.body | type == "string"))
          then {status:"found", comment: .[0]}
          else error("verification-comment-unread") end
    ' <<<"$result"
}

# The old publisher could leave a comment after an unconfirmed write. A
# retained ask can recover that reply alias with its original comment UUID.
owner_questions() {
    if [[ "$#" -eq 2 && "$1" == --id && -n "$2" ]]; then
        local question
        question=$(owner_question_id "$2") || return 1
        jq -n --arg id "$question" '$id'
    else
        printf '%s\n' 'comments owner-questions: pass --id ASK for a retained legacy reply alias' >&2
        return 1
    fi
}

# The line a new comment opens with, naming who posts it, read once per post
# through orch's `orch-runtime session`: the bound lane or controller's
# session model, recorded effort and launch name. A model requested at
# launch alone does not identify the model that ran. A Claude Code subagent
# shares its lane's session, so its comment names the lane session's model.
comment_attribution() {
    local reader="$SCRIPT_DIR/../../../orch/scripts/orch-runtime" lines="" line
    local agent=unknown model=unknown effort=unknown
    if [[ -x "$reader" ]]; then
        # Exit 1 (a member unrecorded) and 2 (no session bound, a read failed)
        # still print the lines that answer.
        lines=$("$reader" session 2>/dev/null) || true
    fi
    while IFS= read -r line; do
        [[ "$line" =~ ^(agent|model|effort)=([^[:space:]]+)\ source=(session|launch)$ ]] || continue
        case "${BASH_REMATCH[1]}:${BASH_REMATCH[3]}" in
            agent:launch) agent="${BASH_REMATCH[2]}" ;;
            model:session) model="${BASH_REMATCH[2]}" ;;
            effort:session|effort:launch) effort="${BASH_REMATCH[2]}" ;;
        esac
    done <<<"$lines"
    printf '> Posted by Agent: %s, Model: %s, Effort: %s' "$agent" "$model" "$effort"
}

# Each upload becomes a Markdown link in the body. Finish every upload
# before the caller sends the comment mutation.
append_comment_attachments() {
    local text="$1" attach_path attach_info attach_sep=$'\n\n'
    shift
    for attach_path in "$@"; do
        attach_info=$(attach_upload_file "$attach_path") || return 1
        local attach_url attach_name attach_type attach_label
        attach_url=$(jq -er '.assetUrl' <<<"$attach_info") || return 1
        attach_name=$(jq -er '.filename' <<<"$attach_info") || return 1
        attach_type=$(jq -er '.contentType' <<<"$attach_info") || return 1
        attach_label=$(attach_markdown_label "$attach_name") || return 1
        if [[ "$attach_type" == image/* ]]; then
            text="${text:+${text}${attach_sep}}![${attach_label}](${attach_url})"
        else
            text="${text:+${text}${attach_sep}}[${attach_label}](${attach_url})"
        fi
    done
    printf '%s' "$text"
}

create_comment() {
    local issue_id="$1"
    shift

    local body=""
    local body_file=""
    local parent_id=""
    local attributed=1
    local comment_id=""
    local attach_paths=()

    while [[ $# -gt 0 ]]; do
        case "$1" in
            --body) body="$2"; shift 2 ;;
            --body-file) body_file="$2"; shift 2 ;;
            --parent) parent_id="$2"; shift 2 ;;
            --no-attribution) attributed=0; shift ;;
            --id) comment_id="$2"; shift 2 ;;
            --attach)
                if [ -z "${2-}" ]; then
                    echo '{"error": "--attach requires a path argument"}' >&2
                    return 1
                fi
                attach_paths+=("$2")
                shift 2
                ;;
            --attach=*) attach_paths+=("${1#*=}"); shift ;;
            --) shift; break ;;
            -*) echo "{\"error\": \"Unknown option: $1. Run --help for valid options.\"}" >&2; return 1 ;;
            *) break ;;
        esac
    done

    if [[ -n "$body" && -n "$body_file" ]]; then
        echo '{"error": "--body and --body-file are mutually exclusive"}' >&2
        return 1
    fi
    if [[ -n "$body_file" ]]; then
        read_body_file "$body_file"
    fi
    local comment_issue_id="$issue_id"
    # Resolve the item before uploading files so a failed lookup cannot
    # strand files without a comment to link them.
    if [ ${#attach_paths[@]} -gt 0 ]; then
        attach_preflight_files "${attach_paths[@]}" || return 1
        local issue_result
        issue_result=$(graphql_query 'query GetIssue($id: String!) { issue(id: $id) { id } }' \
            "$(jq -cn --arg id "$issue_id" '{id: $id}')") || return 1
        comment_issue_id=$(jq -er '.issue.id | strings | select(length > 0)' <<<"$issue_result") || {
            jq -cn --arg id "$issue_id" '{error: ("Issue not found: " + $id)}' >&2
            return 1
        }
    fi

    if [ -z "$body" ] && [ ${#attach_paths[@]} -eq 0 ]; then
        echo '{"error": "Required: --body, --body-file, or --attach"}' >&2
        return 1
    fi

    local attribution=""
    [[ "$attributed" -eq 0 ]] || attribution=$(comment_attribution)

    if [ ${#attach_paths[@]} -gt 0 ]; then
        body=$(append_comment_attachments "$body" "${attach_paths[@]}") || return 1
    fi

    # Escape body for JSON (handle newlines and quotes), under the one
    # attribution line, which replaces any copy the caller wrote.
    local escaped_body
    if [[ "$attributed" -eq 1 ]]; then
        escaped_body=$(echo "$body" | jq -Rs --arg line "$attribution" \
            "$COMMENT_ATTRIBUTION_JQ"'$line + "\n\n" + unattributed')
    else
        escaped_body=$(printf '%s\n' "$body" | jq -Rs '.')
    fi

    local input_parts=("\"issueId\": \"$comment_issue_id\"" "\"body\": $escaped_body")

    [ -n "$parent_id" ] && input_parts+=("\"parentId\": \"$parent_id\"")
    [ -n "$comment_id" ] && input_parts+=("\"id\": $(jq -Rn --arg id "$comment_id" '$id')")

    local input_json
    input_json=$(IFS=,; echo "{${input_parts[*]}}")

    local mutation='
    mutation CreateComment($input: CommentCreateInput!) {
        commentCreate(input: $input) {
            success
            comment {
                id
                body
                createdAt
                updatedAt
                user { name email }
                issue { identifier updatedAt }
            }
        }
    }'

    local result
    result=$(graphql_query "$mutation" "{\"input\": $input_json}") || return 1
    normalize_mutation_response "$result" "commentCreate" "comment"
}

react_comment() {
    local comment_id="$1" emoji="" variables result
    shift
    while [[ $# -gt 0 ]]; do
        case "$1" in
            --emoji) linear_require_option_value "$@" || return 1; emoji="$2"; shift 2 ;;
            *) echo "{\"error\": \"Unknown option: $1. Run --help for valid options.\"}" >&2; return 1 ;;
        esac
    done
    [[ -n "$emoji" ]] || { echo '{"error": "Required: --emoji"}' >&2; return 1; }
    local mutation='mutation ReactComment($input: ReactionCreateInput!) {
        reactionCreate(input: $input) { success reaction { id emoji } }
    }'
    variables=$(jq -cn --arg comment "$comment_id" --arg emoji "$emoji" '{input: {commentId: $comment, emoji: $emoji}}') || return 1
    result=$(graphql_query "$mutation" "$variables") || return 1
    if ! jq -e '.reactionCreate.success == true' <<<"$result" >/dev/null 2>&1; then
        jq -cn --arg comment "$comment_id" '{error: "reaction-unconfirmed", comment: $comment}' >&2
        return 1
    fi
    normalize_mutation_response "$result" "reactionCreate" "reaction"
}

update_comment() {
    local comment_id="$1"
    shift

    local body=""
    local body_file=""
    local attach_paths=()

    while [[ $# -gt 0 ]]; do
        case "$1" in
            --body) body="$2"; shift 2 ;;
            --body-file) body_file="$2"; shift 2 ;;
            --attach)
                if [ -z "${2-}" ]; then
                    echo '{"error": "--attach requires a path argument"}' >&2
                    return 1
                fi
                attach_paths+=("$2")
                shift 2
                ;;
            --attach=*) attach_paths+=("${1#*=}"); shift ;;
            --) shift; break ;;
            -*) echo "{\"error\": \"Unknown option: $1. Run --help for valid options.\"}" >&2; return 1 ;;
            *) break ;;
        esac
    done

    if [[ -n "$body" && -n "$body_file" ]]; then
        echo '{"error": "--body and --body-file are mutually exclusive"}' >&2
        return 1
    fi
    if [[ -n "$body_file" ]]; then
        read_body_file "$body_file"
    fi

    if [ -z "$body" ]; then
        echo '{"error": "Required: --body or --body-file"}' >&2
        return 1
    fi

    if [ ${#attach_paths[@]} -gt 0 ]; then
        attach_preflight_files "${attach_paths[@]}" || return 1
        body=$(append_comment_attachments "$body" "${attach_paths[@]}") || return 1
    fi

    local mutation='
    mutation UpdateComment($id: String!, $input: CommentUpdateInput!) {
        commentUpdate(id: $id, input: $input) {
            success
            comment {
                id
                body
                createdAt
                updatedAt
                user { name email }
                issue { identifier updatedAt }
            }
        }
    }'

    local variables result
    variables=$(printf '%s\n' "$body" | jq -cRs --arg id "$comment_id" '{id: $id, input: {body: .}}') || return 1
    result=$(graphql_query "$mutation" "$variables") || return 1
    normalize_mutation_response "$result" "commentUpdate" "comment"
}

delete_comment() {
    local comment_id="$1"

    local mutation='
    mutation DeleteComment($id: String!) {
        commentDelete(id: $id) {
            success
        }
    }'

    local result
    result=$(graphql_query "$mutation" "{\"id\": \"$comment_id\"}")
    normalize_mutation_response "$result" "commentDelete" "comment"
}

# Main routing
action="${1:-help}"
shift || true

# No action here takes the configured-team gate: create addresses its issue,
# and update and delete address an existing comment by its ID.

case "$action" in
    list)
        if [ -z "${1:-}" ]; then
            echo '{"error": "Usage: comments.sh list <issue-id>"}' >&2
            exit 1
        fi
        list_comments "$@"
        ;;
    bulk-list)
        bulk_list_comments "$@"
        ;;
    bulk-get)
        bulk_get_comments "$@"
        ;;
    proof-get)
        proof_get_comment "$@"
        ;;
    owner-questions)
        owner_questions "$@"
        ;;
    create)
        if [ -z "${1:-}" ]; then
            echo '{"error": "Usage: comments.sh create <issue-id> --body \"...\""}' >&2
            exit 1
        fi
        create_comment "$@"
        ;;
    react)
        if [ -z "${1:-}" ]; then
            echo '{"error": "Usage: comments.sh react <comment-id> --emoji <name>"}' >&2
            exit 1
        fi
        react_comment "$@"
        ;;
    update)
        if [ -z "${1:-}" ]; then
            echo '{"error": "Usage: comments.sh update <comment-id> --body \"...\""}' >&2
            exit 1
        fi
        update_comment "$@"
        ;;
    delete)
        if [ -z "${1:-}" ]; then
            echo '{"error": "Usage: comments.sh delete <comment-id>"}' >&2
            exit 1
        fi
        delete_comment "$1"
        ;;
    help|--help|-h)
        show_help
        ;;
    *)
        echo "Error: Unknown action '$action'" >&2
        echo "Run 'comments.sh --help' for usage." >&2
        exit 1
        ;;
esac
