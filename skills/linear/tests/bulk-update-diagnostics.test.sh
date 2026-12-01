#!/usr/bin/env bash
# bash-runtime: 4
# bulk-update must emit an aggregate diagnostic even when an
# individual issue update exits nonzero under set -e.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/assert.sh
source "$SCRIPT_DIR/lib/assert.sh"
ISSUES_SH="$SCRIPT_DIR/../scripts/commands/issues.sh"

# Bulk preflight reads each issue's team and resulting workflow state.
# The stub supplies these reads so the cases reach result aggregation.

rc=0
out="$(
    LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=CC bash -euo pipefail -c '
        issues_sh="$1"
        # shellcheck disable=SC1090
        source "$issues_sh"
        graphql_request() {
            if [[ "$1" == *"issue(id:"* ]]; then
                local id
                id=$(jq -er ".id" <<<"$2") || return 1
                printf "{\"issue\":{\"id\":\"%s\",\"identifier\":\"%s\",\"team\":{\"id\":\"team-uuid\",\"key\":\"CC\"},\"state\":{\"name\":\"In Progress\",\"type\":\"started\"},\"description\":\"\"}}\n" "$id" "$id"
                return 0
            fi
            [[ "$1" == *"teams(filter:"* ]] || return 1; printf "%s" "{\"teams\":{\"pageInfo\":{\"hasNextPage\":false,\"endCursor\":null},\"nodes\":[{\"id\":\"team-uuid\",\"key\":\"CC\",\"name\":\"Claude\"}]}}"; }

        update_issue() {
            case "$1" in
            CC-519)
                printf "{\"success\":true,\"identifier\":\"CC-519\"}\n"
                ;;
            CC-524)
                printf "{\"error\":\"state not found\"}\n" >&2
                return 1
                ;;
            CC-525)
                return 1
                ;;
            *)
                printf "{\"error\":\"unexpected test id %s\"}\n" "$1" >&2
                return 1
                ;;
            esac
        }

        bulk_update_issues CC-519 CC-524 CC-525 --title Updated
    ' _ "$ISSUES_SH" 2>&1
)" || rc=$?

assert_ne "bulk_update_issues fails when an item fails" "$rc" 0
assert_jq "the aggregate diagnostic names every item and its outcome" "$out" '
    .success == false
    and .partial == true
    and .updated == 1
    and .failed == 2
    and (.results | length) == 3
    and (.results[] | select(.identifier == "CC-519" and .success == true))
    and (.results[] | select(.identifier == "CC-524" and .success == false and (.error | contains("state not found"))))
    and (.results[] | select(.identifier == "CC-525" and .success == false and (.error | contains("without output"))))
'


# A success-path warning on stderr must not flip a committed update to failure.
# update_issue emits advisory warnings while still succeeding (sub-issue
# sort-order note, skipped label); merging them into stdout broke the .success
# parse and reported the committed update as a failure.
warn_rc=0
warn_out="$(
    LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=CC bash -euo pipefail -c '
        issues_sh="$1"
        # shellcheck disable=SC1090
        source "$issues_sh"
        graphql_request() {
            if [[ "$1" == *"issue(id:"* ]]; then
                local id
                id=$(jq -er ".id" <<<"$2") || return 1
                printf "{\"issue\":{\"id\":\"%s\",\"identifier\":\"%s\",\"team\":{\"id\":\"team-uuid\",\"key\":\"CC\"},\"state\":{\"name\":\"In Progress\",\"type\":\"started\"},\"description\":\"\"}}\n" "$id" "$id"
                return 0
            fi
            [[ "$1" == *"teams(filter:"* ]] || return 1; printf "%s" "{\"teams\":{\"pageInfo\":{\"hasNextPage\":false,\"endCursor\":null},\"nodes\":[{\"id\":\"team-uuid\",\"key\":\"CC\",\"name\":\"Claude\"}]}}"; }

        update_issue() {
            printf "WARN: %s is a sub-issue of CC-1 — sort order has no effect on sub-issues\n" "$1" >&2
            printf "Warning: Label not found: '"'"'agent:rust'"'"' (skipped)\n" >&2
            printf "{\"success\":true,\"identifier\":\"%s\"}\n" "$1"
        }

        bulk_update_issues CC-600 CC-601 --title Updated
    ' _ "$ISSUES_SH" 2>/dev/null
)" || warn_rc=$?
warn_err_rc=0
warn_err="$(
    LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=CC bash -euo pipefail -c '
        issues_sh="$1"
        # shellcheck disable=SC1090
        source "$issues_sh"
        graphql_request() {
            if [[ "$1" == *"issue(id:"* ]]; then
                local id
                id=$(jq -er ".id" <<<"$2") || return 1
                printf "{\"issue\":{\"id\":\"%s\",\"identifier\":\"%s\",\"team\":{\"id\":\"team-uuid\",\"key\":\"CC\"},\"state\":{\"name\":\"In Progress\",\"type\":\"started\"},\"description\":\"\"}}\n" "$id" "$id"
                return 0
            fi
            [[ "$1" == *"teams(filter:"* ]] || return 1; printf "%s" "{\"teams\":{\"pageInfo\":{\"hasNextPage\":false,\"endCursor\":null},\"nodes\":[{\"id\":\"team-uuid\",\"key\":\"CC\",\"name\":\"Claude\"}]}}"; }

        update_issue() {
            printf "WARN: %s is a sub-issue of CC-1 — sort order has no effect on sub-issues\n" "$1" >&2
            printf "{\"success\":true,\"identifier\":\"%s\"}\n" "$1"
        }

        bulk_update_issues CC-600 --title Updated
    ' _ "$ISSUES_SH" 2>&1 >/dev/null
)" || warn_err_rc=$?

assert_eq "the warn-only stderr capture exits zero too" "$warn_err_rc" 0

assert_eq "updates that only warned still exit zero" "$warn_rc" 0
assert_jq "a success-path warning is not reported as a failed update" "$warn_out" '
    .success == true
    and .partial == false
    and .updated == 2
    and .failed == 0
    and (.results | map(.success) | all)
'
assert_contains "the success-path warning is relayed to stderr, not swallowed" \
    "$warn_err" "sort order has no effect"

