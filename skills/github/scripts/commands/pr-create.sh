#!/bin/bash
# Create PR as bot account with safety checks
# Usage: pr-create [--title TITLE] [--body BODY | --body-file PATH] [--base BASE] [--head HEAD] [--draft] [--dry-run]
#
# Prefer --body-file for any PR body that may contain Markdown backticks,
# heredoc fences, or shell metacharacters. Passing such content via --body
# is unsafe when the caller built the value with an unquoted heredoc and the
# backticks command-substitute before reaching this script.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Source shared library for bot auth selection (also sets PROJECT_ROOT)
# shellcheck disable=SC1091
source "$SCRIPT_DIR/../lib/github-api.sh"

show_help() {
    cat << 'EOF'
Create PR as bot account with safety checks

Usage: pr-create [options]

Options:
  --title TITLE    PR title (default: last commit message)
  --body BODY      PR body (inline; unsafe for Markdown with backticks)
  --body-file PATH PR body read from a file (preferred for any non-trivial body)
  --base BASE      Base branch (default: WORKTREE_DEFAULT_BRANCH when set,
                   else the repository's default branch on GitHub; a
                   checkout with no GitHub repository refuses:
                   pr-create: base=unresolved root=<dir>)
  --head HEAD      Head branch (default: current branch)
  --label LABEL    Add label (repeatable: --label foo --label bar)
  --draft          Create as draft PR
  --force          Create even when the pre-create checks below fail — you
                   can end up with a PR from the base branch or an
                   empty/unpushed branch
  --dry-run        Show what would be created without creating
  --creation-record PATH  Claim this absolute record directory once before create
  --creation-repo OWNER/REPO  Explicit GitHub repository for a recorded create
  --read-creation-record PATH  Read that attempt's outcome without creating

Safety Checks (run by default):
  1. The head branch is not the base branch
  2. Head branch has commits ahead of base
  3. Branch has been pushed to remote

The command uses GH_BOT_TOKEN from project config/secrets to create PRs as the bot account.
If token is not configured, falls back to current user's gh authentication.

Examples:
  # Inline body (only safe for simple, backtick-free strings)
  github.sh pr-create --title "feat: Add feature" --body "Simple summary line"

  # Body from file (safe for full Markdown with backticks/code fences)
  cat > tmp/pr-body.md <<'MD'
  ## Summary
  - Added `WindowKind` enum.
  - Validation: \`cargo test\` + \`./tools/validate\`.
MD
  github.sh pr-create --title "feat: Add feature" --body-file tmp/pr-body.md

  github.sh pr-create --draft --label needs-qa  # Draft PR with a triage label
  github.sh pr-create --dry-run  # Preview without creating
EOF
}

# The record belongs to this invocation. A retry reads it and never starts
# another GitHub command under the same claim. Even a nonzero gh exit can
# follow creation; only the pre-dispatch trap can attest to refusal.
read_creation() {
    local record="$1" line url="" urls=0
    if [[ -f "$record/refused" && ! -e "$record/dispatched" ]]; then
        printf 'refused\n'
        return
    fi
    if [[ -f "$record/dispatched" && -r "$record/stdout" ]]; then
        while IFS= read -r line; do
            if [[ "$line" =~ ^https://github\.com/[[:alnum:]_.-]+/[[:alnum:]_.-]+/pull/[1-9][0-9]*$ ]]; then
                url="$line"
                urls=$((urls + 1))
            fi
        done < "$record/stdout"
        if [ "$urls" -eq 1 ]; then
            printf 'created %s\n' "$url"
            return
        fi
    fi
    if [[ -f "$record/authentication-refused" && -f "$record/dispatched" ]]; then
        printf 'refused\n'
        return
    fi
    if [[ -e "$record" || -L "$record" ]]; then
        printf 'pending\n'
    else
        printf 'unstarted\n'
    fi
}

creation_record=""
record_refusal() {
    if [ ! -e "$creation_record/dispatched" ]; then
        : > "$creation_record/refused"
    fi
}

# Run safety checks
run_safety_checks() {
    local head="$1"
    local base="$2"
    local all_passed=true

    echo "Running safety checks..." >&2

    # 1. Check the head is not the base itself
    if [ "$head" = "$base" ]; then
        echo "  ✗ ERROR: Cannot create PR from the base branch $base into itself" >&2
        echo "    Create a feature branch first: git checkout -b feature/my-feature" >&2
        all_passed=false
    else
        echo "  ✓ Head branch is not the base branch $base" >&2
    fi

    # 2. Check branch has commits ahead of the base the PR will actually
    #    target: the REMOTE base. Counting against local $base inflates the
    #    number when local $base is stale (behind origin/$base), reporting
    #    already-merged commits as "ahead".
    local base_ref="$base" base_label="local $base (origin tracking ref unavailable; count may be stale)"
    local fetch_status=0
    if kendex_github_lane_auth; then
        kendex_github_git fetch --quiet origin "$base" || return
    else
        git fetch --quiet origin "$base" 2>/dev/null || fetch_status=$?
    fi
    if git rev-parse --verify --quiet "origin/$base" >/dev/null 2>&1; then
        base_ref="origin/$base"
        base_label="origin/$base"
        if [ "$fetch_status" -ne 0 ]; then
            base_label="cached origin/$base (fetch failed; count may be stale)"
        fi
    elif [ "$fetch_status" -ne 0 ]; then
        base_label="local $base (fetch failed; count may be stale)"
    fi
    local ahead ahead_source=""
    ahead=$(git rev-list --count "$base_ref..$head" 2>/dev/null || echo "0")
    [ "$base_ref" = "origin/$base" ] || ahead_source=" source=local"
    if [ "$ahead" = "0" ]; then
        printf 'No-commits-ahead: base=%s count=%s%s\n' \
            "$base_ref" "$ahead" "$ahead_source" >&2
        echo "  ✗ ERROR: No commits ahead of $base_label" >&2
        all_passed=false
    else
        printf 'Commits-ahead: base=%s count=%s%s\n' \
            "$base_ref" "$ahead" "$ahead_source" >&2
        echo "  ✓ $ahead commit(s) ahead of $base_label" >&2
    fi

    # 3. Check branch is pushed
    local remote_ref remote_status=0
    if kendex_github_lane_auth; then
        remote_ref=$(kendex_github_git ls-remote --heads origin "$head") || return
    else
        remote_ref=$(git ls-remote --heads origin "$head" 2>/dev/null) || remote_status=$?
    fi
    if [ "$remote_status" -ne 0 ]; then
        echo "  ⚠ WARNING: Could not check whether the branch is pushed to origin" >&2
    elif [ -z "$remote_ref" ]; then
        echo "  ⚠ WARNING: Branch not pushed to origin" >&2
        echo "    Run: git push -u origin $head" >&2
        echo "    If GH_TOKEN/GITHUB_TOKEN is an unresolved op:// reference, run: env -u GH_TOKEN -u GITHUB_TOKEN git push -u origin $head" >&2
        # Don't fail - gh pr create can push
    else
        echo "  ✓ Branch exists on remote" >&2
    fi

    if [ "$all_passed" = true ]; then
        echo "All safety checks passed." >&2
        return 0
    else
        echo "Safety checks failed. Use --force to override." >&2
        return 1
    fi
}

main() {
    local title="" body="" body_file="" base="" head="" draft=false dry_run=false force=false
    local creation_repo=""
    local body_set=false body_file_set=false
    local -a labels=()

    while [ $# -gt 0 ]; do
        case "$1" in
            --title) title="$2"; shift 2 ;;
            --body) body="$2"; body_set=true; shift 2 ;;
            --body-file) body_file="$2"; body_file_set=true; shift 2 ;;
            --base) base="$2"; shift 2 ;;
            --head) head="$2"; shift 2 ;;
            --creation-repo) creation_repo="$2"; shift 2 ;;
            --label) labels+=("$2"); shift 2 ;;
            --draft) draft=true; shift ;;
            --force) force=true; shift ;;
            --dry-run) dry_run=true; shift ;;
            --help|-h) show_help; exit 0 ;;
            *) echo "Unknown option: $1" >&2; exit 1 ;;
        esac
    done

    if [ -n "$creation_record" ]; then
        if [[ ! "$creation_repo" =~ ^[[:alnum:]_.-]+/[[:alnum:]_.-]+$ ||
              -z "$base" || -z "$head" || "$dry_run" = true ]]; then
            echo "Error: recorded create requires --creation-repo, --base and --head and creates a live PR." >&2
            exit 1
        fi
    elif [ -n "$creation_repo" ]; then
        echo "Error: --creation-repo requires --creation-record as the first option." >&2
        exit 1
    fi

    # Track flag presence separately from value so empty arguments fail loudly
    # (`--body-file ""` must not be silently ignored).
    if [ "$body_set" = true ] && [ "$body_file_set" = true ]; then
        echo "Error: --body and --body-file are mutually exclusive. Pick one." >&2
        exit 1
    fi
    if [ "$body_file_set" = true ]; then
        if [ -z "$body_file" ]; then
            echo "Error: --body-file requires a non-empty path argument." >&2
            exit 1
        fi
        if [ ! -f "$body_file" ]; then
            echo "Error: --body-file path not found: $body_file" >&2
            exit 1
        fi
    fi

    # Default title to last commit message
    if [ -z "$title" ]; then
        title=$(git log -1 --format=%s)
    fi

    # Default head to current branch. A detached HEAD yields an empty name,
    # which would otherwise reach `gh pr create --head ""` as an opaque failure.
    if [ -z "$head" ]; then
        head=$(git branch --show-current)
        if [ -z "$head" ]; then
            echo "Error: HEAD is detached; pass --head <branch> or check out a branch." >&2
            exit 1
        fi
    fi

    # The repository's default branch where --base names none; the reader
    # prints its own first line when GitHub does not answer.
    if [ -z "$base" ]; then
        local base_rc=0
        base=$(kendex_github_default_branch "${PROJECT_ROOT:-$PWD}") || base_rc=$?
        case "$base_rc" in
            0) ;;
            3)
                echo "pr-create: base=unresolved root=${PROJECT_ROOT:-$PWD}" >&2
                echo "  The checkout names no GitHub repository to read a default branch from; pass --base or set WORKTREE_DEFAULT_BRANCH." >&2
                exit 1
                ;;
            *) exit 1 ;;
        esac
    fi

    # Run safety checks unless --force
    if [ "$force" = false ]; then
        if ! run_safety_checks "$head" "$base"; then
            exit 1
        fi
    else
        echo "⚠ WARNING: --force specified, skipping safety checks" >&2
    fi

    local auth_mode auth_source auth_token
    select_bot_auth

    if [ "$dry_run" = true ]; then
        local token_status="not configured (will use current user)"
        [ "$auth_mode" = current-user ] || token_status="configured"
        local body_preview="(none)"
        if [ "$body_file_set" = true ]; then
            body_preview="(from file: $body_file)"
        elif [ "$body_set" = true ]; then
            body_preview="$body"
        fi
        echo ""
        echo "Would create PR:"
        echo "  Title: $title"
        echo "  Body: $body_preview"
        echo "  Base: $base"
        echo "  Head: $head"
        echo "  Labels: ${labels[*]:-(none)}"
        echo "  Draft: $draft"
        echo "  Token: $token_status"
        exit 0
    fi

    # Build gh command. Prefer --body-file when supplied so callers can avoid
    # shell-interpolation hazards entirely (gh reads the file verbatim).
    local -a cmd=(gh pr create --title "$title" --base "$base" --head "$head")
    if [ -n "$creation_repo" ]; then
        cmd+=(--repo "github.com/$creation_repo")
    fi
    if [ "$body_file_set" = true ]; then
        cmd+=(--body-file "$body_file")
    elif [ "$body_set" = true ]; then
        cmd+=(--body "$body")
    fi
    # Guarded expansion: an empty array is an unbound variable under `set -u`
    # in Bash 3.2, which is still the system shell on macOS.
    for label in ${labels[@]+"${labels[@]}"}; do cmd+=(--label "$label"); done
    [ "$draft" = true ] && cmd+=(--draft)

    if [ "$auth_mode" = token ]; then
        local identity
        identity=$(kendex_github_token_identity "$auth_token")
        echo "Using $auth_source as $identity" >&2
        export GH_TOKEN="$auth_token"
    elif [ "$auth_mode" != managed ]; then
        echo "Warning: GH_BOT_TOKEN not configured, using current user" >&2
    fi
    if [ -z "$creation_record" ]; then
        "${cmd[@]}"
        return
    fi
    # Keep stdout even if the caller disappears. A newline-terminated URL is
    # gh's creation response, separate from any editable PR data read later.
    : > "$creation_record/dispatched"
    local status=0
    "${cmd[@]}" > "$creation_record/stdout" || status=$?
    # gh exits 4 when authentication is required before the create command
    # runs. Read a retained creation URL first if the command printed one.
    if [ "$status" -eq 4 ]; then
        : > "$creation_record/authentication-refused"
    fi
    read_creation "$creation_record"
    return "$status"
}

case "${1:-}" in
    --read-creation-record)
        if [[ $# != 2 || "$2" != /* ]]; then
            echo "Error: --read-creation-record requires one absolute path." >&2
            exit 1
        fi
        read_creation "$2"
        exit
        ;;
    --creation-record)
        if [[ $# -lt 2 || "$2" != /* ]]; then
            echo "Error: --creation-record requires an absolute path." >&2
            exit 1
        fi
        creation_record="$2"
        shift 2
        if ! (umask 077 && mkdir -- "$creation_record"); then
            read_creation "$creation_record"
            exit 1
        fi
        trap record_refusal EXIT
        ;;
esac

main "$@"
