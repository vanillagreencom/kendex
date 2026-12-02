#!/bin/bash
# Extract issue ID from PR branch name
# Usage: pr-issue <PR_NUMBER>

set -euo pipefail

show_help() {
    cat << 'EOF'
Extract issue ID from PR branch name

Usage: pr-issue <PR_NUMBER> [--format=safe|text]

Extracts issue ID from a PR's head branch name using a configurable pattern.
Returns empty string if no issue ID found.

Environment:
  GH_ISSUE_PATTERN   Regex for issue ID extraction (default: '[A-Z]+-[0-9]+')

Options:
  --format=safe   JSON output (default): {"issue": "ABC-150", "branch": "..."}
  --format=text   Plain text output: ABC-150

Examples:
  github.sh pr-issue 42               # JSON: {"issue": "ABC-150", "branch": "..."}
  github.sh pr-issue 42 --format=text # Plain: ABC-150

Branch patterns matched (default pattern):
  user/abc-150          → ABC-150
  user/abc-150/feature  → ABC-150
  abc-150-description   → ABC-150
  issue-42              → issue-42
EOF
}

# Also called by orch's git-context and round prune through --branch-name
# or --canonical-id. No match prints nothing. Invalid patterns fail.
extract_issue_id() {
    local input="$1" scope="$2" pattern="${3:-${GH_ISSUE_PATTERN:-[A-Z]+-[0-9]+}}"
    local id lower status
    if [[ "$scope" == --canonical-id ]]; then
        pattern="^($pattern)$"
    fi
    shopt -s nocasematch
    if [[ "$input" =~ $pattern ]]; then
        id="${BASH_REMATCH[0]}"
        [[ -n "$id" ]] || return 0
    else
        # [[ =~ ]] returns 2 for an invalid ERE and 1 for no match.
        # shellcheck disable=SC2319
        status=$?
        if [[ "$status" == 2 ]]; then
            printf 'pr-issue: invalid-pattern pattern=%s\n' "$pattern" >&2
            return 2
        fi
        return 0
    fi
    lower="$(printf '%s' "$id" | tr '[:upper:]' '[:lower:]')" || return 2
    case "$lower" in
        issue-*) printf '%s\n' "$lower" ;;
        *) printf '%s\n' "$id" | tr '[:lower:]' '[:upper:]' ;;
    esac
}

main() {
    local pr_num="" format="safe"

    case "${1:-}" in
        --branch-name|--canonical-id)
            extract_issue_id "${2:-}" "$1" "${3:-}"
            return $?
            ;;
    esac

    while [ $# -gt 0 ]; do
        case "$1" in
            --format=*) format="${1#--format=}"; shift ;;
            --help|-h) show_help; exit 0 ;;
            [0-9]*) pr_num="$1"; shift ;;
            *) echo "Error: Unknown option: $1" >&2; exit 1 ;;
        esac
    done

    if [ -z "$pr_num" ]; then
        echo "Error: PR number required" >&2
        exit 1
    fi

    # Get branch name from PR
    local branch
    branch=$(gh pr view "$pr_num" --json headRefName --jq '.headRefName' 2>/dev/null) || {
        echo "Error: PR #$pr_num not found" >&2
        exit 1
    }

    local issue
    issue="$(extract_issue_id "$branch" --branch-name)"

    case "$format" in
        safe|json)
            jq -n --arg issue "$issue" --arg branch "$branch" '{issue: $issue, branch: $branch}'
            ;;
        text)
            echo "$issue"
            ;;
        *)
            echo "Error: Unknown format: $format. Use: safe, text" >&2
            exit 1
            ;;
    esac
}

main "$@"
