#!/bin/bash
# GitHub API - Common functions via gh CLI
# Source this file in command scripts

set -euo pipefail

# Configuration
DEFAULT_FORMAT="safe" # safe, raw

# The answer is the command's stdout alone: gh can write a hint to stderr on
# success, as 2.105.0's `gh pr view` does. Stderr reaches the caller only as
# the diagnostic of a failed command or an invalid answer. A subshell, so the
# scratch file's trap leaves the caller's traps alone.
json_or_default() (
    local fallback="$1"
    local expected_type="$2"
    shift 2

    local errors output=""
    if ! errors=$(mktemp); then
        printf 'json_or_default: scratch=mktemp-failed command=%s\n' "$*" >&2
        printf '%s' "$fallback"
        exit 1
    fi
    trap 'rm -f -- "$errors"' EXIT

    if ! output=$("$@" 2>"$errors"); then
        printf 'Command failed: %s\n' "$*" >&2
        if [[ -n "$output" ]]; then
            printf '%s\n' "$output" >&2
        fi
        cat -- "$errors" >&2
        printf '%s' "$fallback"
        exit 1
    fi

    if ! jq -e --arg type "$expected_type" 'type == $type' >/dev/null 2>&1 <<<"$output"; then
        printf 'Invalid JSON response (expected %s): %s\n' "$expected_type" "$*" >&2
        if [[ -n "$output" ]]; then
            printf '%s\n' "$output" >&2
        fi
        cat -- "$errors" >&2
        printf '%s' "$fallback"
        exit 2
    fi

    printf '%s' "$output"
)

# Internal lib directory (underscore prefix avoids overwriting caller's SCRIPT_DIR)
_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# Empty outside a repository. Sourcing must not abort under `set -e`: commands
# that need repo context fail with their own named error, and the project-env
# loader treats an empty root as "no project files".
PROJECT_ROOT="$(git rev-parse --show-toplevel 2>/dev/null || true)"
# shellcheck source=gh-auth.sh
source "$_LIB_DIR/gh-auth.sh"
# shellcheck source=gh-repo.sh
source "$_LIB_DIR/gh-repo.sh"
# shellcheck source=repo-settings.sh
source "$_LIB_DIR/repo-settings.sh"
# shellcheck source=json-error.sh
source "$_LIB_DIR/json-error.sh"

# Get the repository every command built on this lib reads and writes, as
# {"owner":{"login":…},"name":…}. It goes through the shared resolver so
# GH_REPO decides here exactly as it decides for the `gh pr view` and
# `gh issue view` calls the same command makes; a bare `gh repo view` ignores
# GH_REPO and would point the read at this checkout while the write followed
# GH_REPO elsewhere.
get_repo_info() {
    local slug resolve_status=0
    slug=$(kendex_github_resolve_gh_repo "${PROJECT_ROOT:-$PWD}") || resolve_status=$?
    if [ "$resolve_status" -eq 2 ]; then
        github_error "Resolved repository is not owner/name: $slug"
        return 1
    fi
    if [ "$resolve_status" -ne 0 ]; then
        github_error 'Not in a GitHub repository or gh not authenticated'
        return 1
    fi
    jq -cn --arg owner "${slug%%/*}" --arg name "${slug#*/}" \
        '{owner:{login:$owner},name:$name}'
}

# Extract owner from repo info
get_owner() {
    local repo_info="${1:-}"
    if [ -z "$repo_info" ]; then
        repo_info=$(get_repo_info) || return 1
    fi
    echo "$repo_info" | jq -r '.owner.login'
}

# Extract repo name from repo info
get_repo() {
    local repo_info="${1:-}"
    if [ -z "$repo_info" ]; then
        repo_info=$(get_repo_info) || return 1
    fi
    echo "$repo_info" | jq -r '.name'
}

# Collect local branch names for default PR list scoping.
# Shared refs mean branches checked out in linked worktrees also appear here.
get_local_branch_names_json() {
    local branches
    branches=$(git for-each-ref refs/heads --format='%(refname:short)' 2>/dev/null || true)

    if [ -z "$branches" ]; then
        printf '[]'
        return 0
    fi

    printf '%s\n' "$branches" | jq -R . | jq -s 'map(select(length > 0))'
}

# Default PR list scope:
#   1. repo-local branches (plain issue branches like proj-117)
#   2. current user's namespaced branches (user/proj-117)
filter_prs_to_default_scope() {
    local prs_json="$1"
    local gh_user="${2:-}"
    local local_branches_json="${3:-[]}"

    jq \
        --arg gh_user "$gh_user" \
        --argjson local_branches "$local_branches_json" \
        '
        map(
            .headRefName as $head |
            select(
                (($local_branches | index($head)) != null) or
                ($gh_user != "" and ($head | startswith($gh_user + "/")))
            )
        )
        ' <<<"$prs_json"
}

# Check gh CLI authentication
check_gh_auth() {
    if kendex_github_lane_auth; then
        kendex_github_auth_status
        return
    fi
    if kendex_github_has_env_token; then
        return 0
    fi
    if ! kendex_github_keyring_auth_status; then
        github_error 'gh CLI not authenticated. Run: gh auth login'
        return 1
    fi
}

# Execute GraphQL query with error handling and retry
# Usage: graphql_query "query { ... }" '{"var": "value"}'
# Or with -F variables: graphql_query "query($x: Type!) { ... }" -F x="value"
gh_graphql() {
    local query="$1"
    shift
    local max_retries=3
    local retry_delay=1
    local attempt=1

    check_gh_auth || return 1

    while [ $attempt -le $max_retries ]; do
        local response
        local exit_code=0

        # Execute query - capture stdout and stderr separately
        response=$(gh api graphql -f query="$query" "$@" 2>/dev/null) || exit_code=$?

        if [ $exit_code -eq 0 ]; then
            # Check for GraphQL errors
            local errors
            errors=$(echo "$response" | jq -r '.errors // empty' 2>/dev/null)
            if [ -n "$errors" ] && [ "$errors" != "null" ]; then
                local error_type error_msg
                error_type=$(echo "$response" | jq -r '.errors[0].type // ""')
                error_msg=$(echo "$response" | jq -r '.errors[0].message // "Unknown GraphQL error"')

                # Translate common errors
                case "$error_type" in
                NOT_FOUND)
                    github_error 'Not found'
                    ;;
                *)
                    github_error "GraphQL: $error_msg"
                    ;;
                esac
                return 1
            fi
            # Success - return data
            echo "$response" | jq -c '.data'
            return 0
        fi

        # Non-zero exit - check if we got JSON with errors
        if [ -n "$response" ]; then
            local errors
            errors=$(echo "$response" | jq -r '.errors // empty' 2>/dev/null)
            if [ -n "$errors" ] && [ "$errors" != "null" ]; then
                local error_type error_msg
                error_type=$(echo "$response" | jq -r '.errors[0].type // ""')
                error_msg=$(echo "$response" | jq -r '.errors[0].message // "Unknown error"')

                case "$error_type" in
                NOT_FOUND)
                    github_error 'Not found'
                    ;;
                *)
                    github_error "$error_msg"
                    ;;
                esac
                return 1
            fi
        fi

        # Handle HTTP/network errors
        if [ $attempt -lt $max_retries ]; then
            sleep $retry_delay
            retry_delay=$((retry_delay * 2))
            attempt=$((attempt + 1))
            continue
        fi

        github_error 'GitHub API request failed'
        return 1
    done
}

# The identity the selected token acts as, the GraphQL viewer, as
# {login, databaseId}. It answers for a user token and an app installation
# token alike; REST `/user` refuses an installation token. For an
# installation token databaseId is the app's bot account id, the one REST
# writes as `.user.id` on the app's comments and GraphQL on its Bot author.
gh_viewer() {
    local data
    data=$(gh_graphql 'query { viewer { login databaseId } }') || return 1
    jq -c '.viewer' <<<"$data"
}

# True when a captured `gh api` failure is GitHub answering "no such resource".
# For a caller that ACTS on not-found, deciding whether to send its request
# somewhere else rather than only telling the user what went wrong.
#
# Both spellings a 404 reaches a caller by are read, and nothing else: gh
# prints `gh: Not Found (HTTP 404)` to stderr, and the API's own JSON body
# carries `"status": "404"`. A capture can hold either alone. An unanchored
# `Not Found` would also match a repository, branch or label whose name says
# it, and a bare `404` a body that merely mentions the number.
# Usage: gh_error_is_not_found "$captured_output"
gh_error_is_not_found() {
    grep -Eq 'HTTP 404|"status"[[:space:]]*:[[:space:]]*"?404"?' <<<"$1"
}

# Execute REST API call with error handling
# Usage: gh_rest "repos/{owner}/{repo}/pulls/123"
gh_rest() {
    local endpoint="$1"
    shift
    local max_retries=3
    local retry_delay=1
    local attempt=1

    check_gh_auth || return 1

    # Auth may update the caller's environment; isolate only request cleanup.
    (
    local rest_errors
    rest_errors=$(mktemp) || { github_error 'github-rest: category=unknown'; return 1; }
    trap 'rm -f -- "$rest_errors"' EXIT

    while [ $attempt -le $max_retries ]; do
        local response diagnostic
        local exit_code=0

        # gh's debug modes mix successful HTTP traces into stderr evidence.
        # https://cli.github.com/manual/gh_help_environment
        response=$(GH_DEBUG= DEBUG= gh api "$endpoint" "$@" 2>"$rest_errors") || exit_code=$?

        if [ $exit_code -eq 0 ]; then
            echo "$response"
            return 0
        fi

        # gh emits successful pages on stdout before a later page can fail.
        # Its failure diagnostic is on stderr: page bodies are never evidence.
        # https://github.com/cli/cli/blob/trunk/pkg/cmd/api/api.go
        diagnostic=$(cat -- "$rest_errors") || { github_error 'github-rest: category=unknown'; return 1; }
        response="$diagnostic"
        local status="" category=unknown retry=true
        local status_pattern='HTTP(/[0-9.]+)?[[:space:]]+([0-9]{3})'
        local body_status_pattern='"status"[[:space:]]*:[[:space:]]*"?([0-9]{3})'
        if [[ "$response" =~ $status_pattern ]]; then
            status="${BASH_REMATCH[2]}"
        elif [[ "$response" =~ $body_status_pattern ]]; then
            status="${BASH_REMATCH[1]}"
        fi

        # GitHub documents these response signals at:
        # https://docs.github.com/en/rest/using-the-rest-api/troubleshooting-the-rest-api
        # A 403 alone proves neither quota exhaustion nor missing permission.
        case "$status" in
        401) category=authentication; retry=false ;;
        404) category=not-found; retry=false ;;
        403 | 429)
            [ "$status" != 403 ] || retry=false
            case "$response" in
            *"API rate limit exceeded"*) category=primary-rate-limit; retry=true ;;
            *"secondary rate limit"*) category=secondary-rate-limit; retry=true ;;
            *"Resource not accessible by integration"* | *"Resource not accessible by personal access token"*)
                category=permission; retry=false
                ;;
            esac
            if grep -Eiq '^x-ratelimit-remaining:[[:space:]]*0[[:space:]]*$' <<<"$response"; then
                category=primary-rate-limit
                retry=true
            fi
            ;;
        esac
        if [ "$retry" = true ] && [ $attempt -lt $max_retries ]; then
            sleep $retry_delay
            retry_delay=$((retry_delay * 2))
            attempt=$((attempt + 1))
            continue
        fi
        # Callers parse the category; arbitrary failure bodies may carry secrets.
        github_error "github-rest: category=$category"
        return 1
    done
    )
}

# One REST collection, every page merged into one array. `--paginate` prints
# one array per page, so the pages are slurped and added. A read that prints
# no page, as zero bytes do, or a page that is not an array is a broken read
# and never an empty collection: an empty one reads as "nothing there".
# Returns 1 when the read failed, 2 when its pages are malformed.
# Usage: gh_rest_all "repos/{owner}/{repo}/issues/123/comments?per_page=100"
gh_rest_all() {
    local raw
    raw=$(gh_rest "$1" --paginate) || return 1
    jq -s 'if (length > 0) and all(type == "array") then add else error("pages are not arrays") end' <<<"$raw" 2>/dev/null || {
        github_error "Paginated read of $1 returned no page, or a page that is not an array"
        return 2
    }
}

# Check whether a value is already a concrete GitHub token. `op://` references
# are intentionally not considered resolved.
is_resolved_github_token() {
    kendex_github_is_resolved_token "$@"
}

# Load and validate a GitHub auth token from process env or project config/env.
# Supports direct tokens (ghp_*, gho_*, ghu_*, ghs_*, ghr_*, or any value that
# authenticates) and 1Password references (op://...)
# Returns: `NAME=token` on one line, NAME the variable the bot ladder
#          selected, if valid; nothing if not configured/invalid;
#          nonzero on a REJECTED settings load — callers run under errexit,
#          so a malformed settings file fails the operation instead of
#          silently mutating as the current user.
# Outputs: diagnostic messages to stderr
load_bot_token() {
    local token="" token_source="" caller_source="" token_home="the environment"

    kendex_github_select_auth_token_source bot token_source || token_source=""
    if [[ -z "$token_source" || "${!token_source}" == op://* ]]; then
        # Load public settings, then .env.local, only when the process env
        # did not already carry a resolved GitHub token; an unresolved
        # inherited one can still be overridden by project env. A REJECTED
        # load is a loud failure, never an empty not-configured success:
        # pr-create and pr-merge read empty as "mutate as the current user",
        # and a settings defect must not switch the GitHub identity.
        # Genuinely ABSENT configuration loads cleanly and keeps that fallback.
        if ! kendex_github_load_project_env_preserving_caller "$PROJECT_ROOT"; then
            echo "::error::github-api: refusing the current-user fallback on a rejected settings load (fix the settings defect named above)" >&2
            return 1
        fi
        # The load restores every variable the caller set, so a changed
        # selection is one the project files supplied.
        caller_source="$token_source"
        kendex_github_select_auth_token_source bot token_source || token_source=""
        [ "$token_source" = "$caller_source" ] || token_home=".env.local"
    fi

    # Empty token - not configured
    if [ -z "$token_source" ]; then
        return 0
    fi
    token="${!token_source}"

    # Check for 1Password reference
    if [[ "$token" == op://* ]]; then
        local resolved
        if kendex_github_resolve_op_reference_to_var "$token" "$token_source" resolved; then
            token="$resolved"
            # Select already checked any value it returned; only a resolved one is new.
            if ! is_resolved_github_token "$token"; then
                echo "Warning: $token_source has invalid format (expected ghp_*, gho_*, ghu_*, ghs_*, ghr_*, github_pat_*, or a value that authenticates)" >&2
                echo "  Fix: Update $token_home with a valid GitHub token" >&2
                return 0
            fi
        elif [ "${KENDEX_GITHUB_TOKEN_ERROR_TYPE:-}" = "token_resolution_unavailable" ]; then
            echo "Warning: $token_source is a 1Password reference but 'op' CLI not found" >&2
            echo "  Install: https://developer.1password.com/docs/cli/get-started/" >&2
            return 0
        elif [ "${KENDEX_GITHUB_TOKEN_ERROR_TYPE:-}" = "token_resolution_bad_timeout" ]; then
            # op was never asked, so neither install advice nor a sign-in
            # prompt applies; the resolver already named the setting.
            return 0
        else
            echo "Warning: Failed to resolve $token_source 1Password reference. Run: op signin" >&2
            return 0
        fi
    fi

    # The github.sh router copies its resolved selection into GH_TOKEN and
    # records the variable it came from; name that variable, not the copy.
    [ "$token_source" != GH_TOKEN ] || token_source="${KENDEX_GITHUB_SELECTED_TOKEN_SOURCE:-GH_TOKEN}"
    echo "$token_source=$token"
    return 0
}

# Set the caller's local auth_mode, auth_source and auth_token together.
# A managed selection holds no token. Verified gh dispatch reads the current
# Fleet export for each authenticated call.
select_bot_auth() {
    local selection
    auth_mode=current-user auth_source="" auth_token=""
    if kendex_github_lane_auth; then
        auth_mode=managed
        kendex_github_auth_status || return
        auth_source=ORCH_LANE_GH_TOKEN_FILE
        return
    fi
    selection=$(load_bot_token) || return
    if [[ -n "$selection" ]]; then
        auth_mode=token
        auth_source="${selection%%=*}"
        auth_token="${selection#*=}"
    fi
}

# Get formal review verdict from GitHub API (primary source - structured data)
# The bot submits a formal GitHub review (APPROVED/CHANGES_REQUESTED) which is
# the most reliable verdict signal. Falls back to empty string if no formal review.
# Usage: get_formal_review_verdict <PR#> [bot-login]
# Returns: "approved", "changes", or "" (no formal review found)
get_formal_review_verdict() {
    local pr="$1"
    local bot_user="${2:-${GH_BOT_USERNAME:-review-bot[bot]}}"
    local review_state
    review_state=$(gh api "repos/{owner}/{repo}/pulls/$pr/reviews" \
        --jq "[.[] | select(.user.login == \"$bot_user\")] | last | .state // empty" 2>/dev/null || echo "")
    case "$review_state" in
    APPROVED) echo "approved" ;;
    CHANGES_REQUESTED) echo "changes" ;;
    *) echo "" ;;
    esac
}

# Comment bodies that look like bot review output rather than generic
# automation comments (for example Linear linkbacks). Keep this broad enough for
# Claude sticky comments, but narrow enough that unrelated bot comments do not
# get selected as the review summary.
_review_signal_comment_regex() {
    printf '%s' 'Claude finished|View job|### PR Review|### Review Summary|## Review|### Inline|### Recommendation|Recommendation:|Verdict:|Status:'
}

# Review-summary comments can contain terminal verdicts, so no-config fallback
# only accepts known review-bot identities. Custom bots remain supported by
# explicit GH_BOT_USERNAME / --bot paths.
_review_comment_bot_login_regex() {
    printf '%s' '^(claude|claude-code|review-bot|chatgpt-codex-connector)\[bot\]$'
}

# Select a review-summary comment from a preloaded issue comments JSON array.
# Reused by sticky-comment and find-comment so bot-format marker changes live in
# one place. Selection order: View-job marker, review-signal marker, optional
# first candidate fallback.
select_review_summary_comment_from_comments() {
    local comments_json="${1:-[]}"
    local author="${2:-}"
    local allow_known_bot_fallback="${3:-false}"
    local include_first_fallback="${4:-false}"
    local marker_re login_re
    marker_re="$(_review_signal_comment_regex)"
    login_re="$(_review_comment_bot_login_regex)"

    jq -c \
        --arg author "$author" \
        --arg marker_re "$marker_re" \
        --arg login_re "$login_re" \
        --arg allow_known_bot_fallback "$allow_known_bot_fallback" \
        --arg include_first_fallback "$include_first_fallback" '
        def bot_login: (.user.login // "");
        def body_text: (.body // "");
        def is_view_job: (body_text | test("Claude finished|View job"; "i"));
        def is_review_signal($marker_re): (body_text | test($marker_re; "i"));
        def is_known_review_bot($login_re): (bot_login | test($login_re));
        def pick($items; $marker_re; $include_first_fallback):
            (($items | map(select(is_view_job)) | last) //
             ($items | map(select(is_review_signal($marker_re))) | last) //
             (if $include_first_fallback == "true" then ($items | first) else empty end) //
             empty);
        (if $author == "" then . else [.[] | select(bot_login == $author)] end) as $candidates |
        ($candidates | pick(.; $marker_re; $include_first_fallback)) //
        (if $allow_known_bot_fallback == "true" then
            ([.[] | select(is_known_review_bot($login_re))] | pick(.; $marker_re; "false"))
         else empty end)
    ' <<<"$comments_json" 2>/dev/null || true
}

# Select the sticky/review-summary comment for a bot from a preloaded issue
# comments JSON array. When allow_known_bot_fallback is true, fall back only to
# known review-bot identities if the requested/default bot did not post one.
select_sticky_comment_from_comments() {
    local comments_json="${1:-[]}"
    local bot_user="${2:-}"
    local allow_known_bot_fallback="${3:-false}"
    select_review_summary_comment_from_comments "$comments_json" "$bot_user" "$allow_known_bot_fallback" false
}

# Compute the verdict ("pending"|"approved"|"changes") from a sticky/review
# comment body. This intentionally reads verdict-like lines/sections instead of
# grepping the entire body for "changes", since approved Claude summaries can
# contain unrelated text like "Review CI workflow changes".
compute_sticky_verdict_from_body() {
    local body="$1"
    local marker_re verdict_lines has_final_section unchecked
    marker_re="$(_review_signal_comment_regex)"

    # Pull out explicit verdict/status/recommendation lines plus review-summary
    # bodies. Avoid generic checklist/body lines that can mention "changes" as a
    # noun rather than a requested verdict.
    verdict_lines=$(printf '%s\n' "$body" | awk '
        BEGIN { in_summary=0; remaining=0 }
        /^### Review Summary[[:space:]]*$/ { in_summary=1; remaining=8; print; next }
        /^### Recommendation[[:space:]]*$/ { in_summary=1; remaining=8; print; next }
        /^## Review[[:space:]]*$/ { in_summary=1; remaining=8; print; next }
        /^### Inline/ { in_summary=1; remaining=8; print; next }
        in_summary && remaining > 0 { print; remaining--; next }
        /(^|[[:space:]])(Verdict|Status|Recommendation):/ { print; next }
        /(✅|⚠️|❌)/ { print; next }
        /([Cc]hanges requested|[Nn]eeds changes|[Rr]equest changes|[Aa]pproved for merge|[Rr]eady for merge|Review Complete ✅|\*\*[Aa]pproved\*\*)/ { print; next }
    ' || true)

    local change_verdict_lines verdict_directives has_explicit_changes has_warning has_explicit_approval
    # Strip only explicitly negated "changes requested" text before scanning
    # for blockers. Keep the rest of the line so real blockers like
    # "cannot merge" still win over nearby approval text.
    change_verdict_lines=$(printf '%s\n' "$verdict_lines" | sed -E 's/[Nn]o changes requested//g; s/0 changes requested//g; s/[Nn]o blocking changes//g')
    verdict_directives=$(printf '%s\n' "$verdict_lines" | grep -iE '(^|[[:space:]])(Verdict|Status|Recommendation):' || true)
    has_explicit_changes=$(printf '%s\n' "$change_verdict_lines" | grep -ciE '(^|[^[:alnum:]])(changes requested|needs changes|request changes|changes required|not approved|cannot merge|do not merge|blocks merge|blocked)([^[:alnum:]]|$)' || true)
    local change_directives has_bare_directive_changes has_denied_approval has_pending_approval has_bare_directive_approval
    change_directives=$(printf '%s\n' "$verdict_directives" | sed -E 's/[Nn]o changes requested//g; s/0 changes requested//g; s/[Nn]o blocking changes//g')
    has_bare_directive_changes=$(printf '%s\n' "$change_directives" | grep -ciE '(^|[[:space:]])(Verdict|Status|Recommendation):[[:space:]]*(changes|change|needs changes|request changes|changes requested)\b' || true)
    has_denied_approval=$(printf '%s\n' "$verdict_lines" | grep -ciE "\b(do not approve|don't approve|cannot approve|not approved|approval not recommended|not recommend approval|recommend against approval|approval denied|approval rejected|approval withheld|no approval|denied approval|rejected approval|denied|rejected|reject)\b" || true)
    has_pending_approval=$(printf '%s\n' "$verdict_lines" | grep -ciE '\b(not ready for approval|not ready to approve|not yet approved|pending approval|approval pending|awaiting approval|needs approval|requires approval|approval required|required approval)\b' || true)
    has_bare_directive_approval=$(printf '%s\n' "$verdict_directives" | grep -ciE '(^|[[:space:]])(Verdict|Status|Recommendation):[[:space:]]*(✅[[:space:]]*)?(approve|approved)\b' || true)
    has_warning=$(printf '%s\n' "$verdict_lines" | grep -cE '⚠️|❌' || true)
    has_explicit_approval=$(printf '%s\n' "$verdict_lines" | grep -ciE '✅.*approved|approved for merge|ready for merge|Review Complete ✅|\*\*Approved\*\*' || true)

    if [[ $has_explicit_changes -gt 0 || $has_bare_directive_changes -gt 0 || $has_denied_approval -gt 0 || $has_warning -gt 0 ]]; then
        echo "changes"
        return 0
    fi
    if [[ $has_pending_approval -gt 0 ]]; then
        echo "pending"
        return 0
    fi
    if [[ $has_explicit_approval -gt 0 || $has_bare_directive_approval -gt 0 ]]; then
        echo "approved"
        return 0
    fi

    has_final_section=$(printf '%s' "$body" | grep -ciE "$marker_re" || true)
    if [[ $has_final_section -eq 0 ]]; then
        unchecked=$(printf '%s\n' "$body" | grep -c '^[[:space:]]*- \[ \]' || true)
        if [[ $unchecked -gt 0 ]]; then
            echo "pending"
            return 0
        fi
    fi
    echo "pending"
}

# Every page of one GraphQL connection, merged into one JSON array of nodes
# on stdout.
#
#   gh_graphql_connection QUERY PATH LABEL CURSOR [gh_graphql args...]
#
# QUERY declares `$cursor: String` and selects the connection at the jq PATH
# (e.g. `.repository.pullRequest.files`) with `pageInfo { hasNextPage
# endCursor }` and `nodes`. CURSOR is the cursor to start after, empty for the
# first page. LABEL names the connection in diagnostics.
#
# Callers decide whether a PR is clean or a review complete, so a partial list
# must never reach one: a failed page, a malformed response, a hasNextPage
# without a usable cursor, a cursor that does not advance, or a walk past the
# page bound all return 1 and print nothing.
gh_graphql_connection() {
    local query="$1" path="$2" label="$3" cursor="$4"
    shift 4
    local nodes='[]' page page_nodes has_next next_cursor page_count=0
    while :; do
        page_count=$((page_count + 1))
        if [ "$page_count" -gt 1000 ]; then
            github_error "GitHub $label pagination exceeded its safety bound"
            return 1
        fi

        page=$(gh_graphql "$query" "$@" ${cursor:+-F cursor="$cursor"}) || return 1

        if ! jq -e "$path"' as $t
            | (($t | type) == "object")
              and (($t.nodes | type) == "array")
              and (($t.pageInfo.hasNextPage | type) == "boolean")
              and (($t.pageInfo.hasNextPage | not)
                   or ((($t.pageInfo.endCursor | type) == "string")
                       and (($t.pageInfo.endCursor | length) > 0)))
        ' >/dev/null 2>&1 <<<"$page"; then
            github_error "GitHub returned malformed $label pagination data"
            return 1
        fi

        page_nodes=$(jq -c "$path.nodes" <<<"$page") || return 1
        # Both values reach jq on stdin: review bodies in argv can exceed
        # ARG_MAX on macOS while the API response itself is perfectly valid.
        nodes=$(printf '%s\n%s\n' "$nodes" "$page_nodes" | jq -sc '.[0] + .[1]') || return 1

        has_next=$(jq -r "$path.pageInfo.hasNextPage" <<<"$page") || return 1
        [ "$has_next" = "true" ] || break

        next_cursor=$(jq -r "$path.pageInfo.endCursor" <<<"$page") || return 1
        if [ "$next_cursor" = "$cursor" ]; then
            github_error "GitHub $label pagination cursor did not advance"
            return 1
        fi
        cursor="$next_cursor"
    done
    printf '%s\n' "$nodes"
}

# Every reviewThreads page for a PR, merged into one JSON array of thread
# nodes on stdout, with gh_graphql_connection's fail-closed rules.
#
#   gh_graphql_threads OWNER REPO PR NODE_SELECTION
#
# NODE_SELECTION is the GraphQL selection set for a single thread node, so
# each caller asks for the fields it reads and nothing more. GitHub caps one
# reviewThreads page at 100 nodes.
gh_graphql_threads() {
    local owner="$1" repo="$2" pr="$3" node_selection="$4"
    local query='
query($owner: String!, $repo: String!, $pr: Int!, $cursor: String) {
  repository(owner: $owner, name: $repo) {
    pullRequest(number: $pr) {
      reviewThreads(first: 100, after: $cursor) {
        pageInfo { hasNextPage endCursor }
        nodes { '"$node_selection"' }
      }
    }
  }
}'
    gh_graphql_connection "$query" '.repository.pullRequest.reviewThreads' 'review thread' '' \
        -F owner="$owner" -F repo="$repo" -F pr="$pr"
}

# Check if bot token is configured and valid
# Usage: check_bot_token [format]
# format: safe (default), text
check_bot_token() {
    local format="${1:-safe}"
    # shellcheck disable=SC2034 # The selector writes all three output variables.
    local auth_mode auth_source auth_token
    # A read-only status probe keeps its binary contract: a rejected
    # settings load reads as not-configured here rather than aborting —
    # the loud path belongs to the mutating commands.
    select_bot_auth 2>/dev/null || auth_source=""

    case "$format" in
    safe | json | true) # "true" for backward compat with old boolean param
        if [ -n "$auth_source" ]; then
            printf '{"configured": true, "valid": true, "source": "%s"}\n' "$auth_source"
        else
            echo '{"configured": false, "valid": false}'
        fi
        ;;
    text | false) # "false" for backward compat
        if [ -n "$auth_source" ]; then
            echo "configured ($auth_source)"
        else
            echo "not configured"
        fi
        ;;
    *)
        echo "Error: Unknown format: $format. Use: safe, text" >&2
        return 1
        ;;
    esac
}

# Get PR number from current branch
get_current_pr() {
    local pr_json
    pr_json=$(gh pr view --json number 2>/dev/null) || {
        github_error 'No PR found for current branch'
        return 1
    }
    echo "$pr_json" | jq -r '.number'
}

# Resolve PR reference (number, branch, or current)
# Usage: resolve_pr_number "23" or "feature-branch" or ""
resolve_pr_number() {
    local ref="${1:-}"

    if [ -z "$ref" ]; then
        get_current_pr
        return
    fi

    # If numeric, return as-is
    if [[ "$ref" =~ ^[0-9]+$ ]]; then
        echo "$ref"
        return
    fi

    # Try to find PR by branch name
    local pr_json
    pr_json=$(gh pr view "$ref" --json number 2>/dev/null) || {
        github_error "No PR found for: $ref"
        return 1
    }
    echo "$pr_json" | jq -r '.number'
}
