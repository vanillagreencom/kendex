#!/bin/bash
# Cross-PR verification: merge simulation + auto-detected build/test
# Usage: verify-lib.sh verify_prs [PR_NUM...]
#
# Auto-detects project type and runs appropriate build/test commands.
# Override with GH_VERIFY_CMD env var or a verify.sh in project root.

set -euo pipefail

PROJECT_ROOT="$(git rev-parse --show-toplevel 2>/dev/null || echo "")"
VERIFY_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# Git with gh's credentials for a GitHub SSH remote or URL.
GIT_AUTH="$VERIFY_LIB_DIR/../git-https-auth"

# Colors for progress output (stderr)
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[0;33m'
BLUE='\033[0;34m'
NC='\033[0m'

# Global state
VERIFY_DIR=""
TEMP_BRANCH=""
VERIFY_ROOT=""
BRANCH_OWNED=false
WORKTREE_ADD_ATTEMPTED=false
VERIFY_CLONE=false
START_TIME=""
STEP=0
TOTAL_STEPS=4
RESULTS_JSON=""

init_results() {
    RESULTS_JSON=$(jq -n '{
        mode: "verify",
        verified_at: (now | strftime("%Y-%m-%dT%H:%M:%SZ")),
        duration_seconds: 0,
        prs: [],
        merge: { success: false, conflicts: [] },
        builds: {},
        tests: {},
        can_batch_merge: false,
        issues: [],
        merge_order: [],
        detected_stacks: []
    }')
}

progress() {
    local msg="$1"
    ((STEP++)) || true
    echo -e "${BLUE}[$STEP/$TOTAL_STEPS]${NC} $msg" >&2
}

progress_ok() { echo -e "  ${GREEN}✓${NC} $1" >&2; }
progress_fail() { echo -e "  ${RED}✗${NC} $1" >&2; }
progress_skip() { echo -e "  ${YELLOW}⊘${NC} $1" >&2; }

add_issue() {
    local severity="$1" type="$2" description="$3" recommendation="${4:-}"
    RESULTS_JSON=$(echo "$RESULTS_JSON" | jq \
        --arg sev "$severity" --arg type "$type" \
        --arg desc "$description" --arg rec "$recommendation" \
        '.issues += [{severity: $sev, type: $type, description: $desc, recommendation: $rec}]')
}

update_result() {
    local path="$1" value="$2"
    RESULTS_JSON=$(echo "$RESULTS_JSON" | jq "$path = $value")
}

# Fetch REF until FETCH_HEAD is OID, the commit gh names for it. Each
# configured remote is tried first, over the transport and host the user
# already reaches it by (an SSH origin, a GitHub Enterprise remote), then the
# repository's own URL as gh reported it. Only a fetch that delivers OID
# counts, so a fork or another host serving the same ref name never does.
fetch_verified() { # URL REF OID
    local url="$1" ref="$2" oid="$3" candidate source sources git_prefix=()
    if [ "$VERIFY_CLONE" = true ]; then
        # The source repository owns the remotes and the working directory
        # for relative remote URLs. The clone owns FETCH_HEAD and all writes.
        sources=$(git -C "$PROJECT_ROOT" remote) || sources=""
        git_prefix=(-C "$PROJECT_ROOT" "--git-dir=$VERIFY_DIR/.git" "--work-tree=$VERIFY_DIR")
    else
        sources=$(git remote) || sources=""
    fi
    for candidate in $sources "$url"; do
        source=$candidate
        if [ "$VERIFY_CLONE" = true ] && [ "$candidate" != "$url" ]; then
            source=$(git -C "$PROJECT_ROOT" remote get-url "$candidate") || continue
        fi
        if GIT_TERMINAL_PROMPT=0 "$GIT_AUTH" ${git_prefix[@]+"${git_prefix[@]}"} fetch --quiet "$source" "$ref" 2>/dev/null &&
           [ "$(git rev-parse --verify --quiet 'FETCH_HEAD^{commit}')" = "$oid" ]; then
            if [ "$VERIFY_CLONE" = false ] || verified_tree_local "$oid"; then
                return 0
            fi
            # A shared alternate can contain the fetched commit while still
            # promising its blobs. Re-fetch from the same verified source
            # without negotiating from those incomplete objects.
            if GIT_TERMINAL_PROMPT=0 "$GIT_AUTH" "${git_prefix[@]}" fetch --quiet --refetch "$source" "$ref" 2>/dev/null &&
               [ "$(git rev-parse --verify --quiet 'FETCH_HEAD^{commit}')" = "$oid" ] &&
               verified_tree_local "$oid"; then
                return 0
            fi
        fi
    done
    return 1
}

verified_tree_local() { # OID
    git ls-tree -r --format='%(objecttype) %(objectname)' "$1" |
        awk '$1 == "blob" { print $2 }' |
        GIT_NO_LAZY_FETCH=1 git cat-file --batch-check |
        awk '$2 != "blob" { failed=1 } END { exit failed }'
}

verify_clone() {
    local key value status
    git clone --quiet --shared --no-checkout -- "$PROJECT_ROOT" "$VERIFY_DIR" || return 1
    # The linked verification checkout inherited the repository's identity.
    for key in user.name user.email user.signingkey commit.gpgsign gpg.format; do
        status=0
        value=$(git -C "$PROJECT_ROOT" config --get "$key") || status=$?
        case "$status" in
            0) git -C "$VERIFY_DIR" config --local "$key" "$value" || return 1 ;;
            1) ;;
            *) return 1 ;;
        esac
    done
}

# Git's own spelling of VERIFY_DIR, printed when Git can name it. Git records
# a checkout under the real path it resolves, which Git for Windows writes as
# C:/..., while `pwd -P` under its MSYS bash gave /tmp/...; so the inventory
# is matched against Git's answer, not the shell's. A directory with no .git
# file holds no checkout Git can answer for, and prints nothing.
verify_dir_git_spelling() {
    [ -f "$VERIFY_DIR/.git" ] || return 0
    git -C "$VERIFY_DIR" rev-parse --show-toplevel
}

cleanup() {
    local exit_code="${1:-$?}" registered="" record git_spelling
    trap - EXIT INT TERM
    # Leave the checkout before Git removes it: Windows holds a process's cwd.
    if ! cd -- "$PROJECT_ROOT"; then
        echo "verify-cleanup: operation=project-directory root=[$VERIFY_ROOT] branch=[$TEMP_BRANCH] worktree=[$VERIFY_DIR]" >&2
        [ "$exit_code" -ne 0 ] || exit_code=1
        exit "$exit_code"
    fi
    # A failed add can still register the checkout. Git's documented NUL
    # inventory (available before our Git 2.41 minimum) decides its teardown;
    # an unread inventory or failed removal grants no raw-deletion fallback.
    if [ "$WORKTREE_ADD_ATTEMPTED" = true ]; then
        if ! git -C "$PROJECT_ROOT" worktree list --porcelain -z >"$VERIFY_ROOT/worktrees"; then
            echo "verify-cleanup: operation=inventory root=[$VERIFY_ROOT] branch=[$TEMP_BRANCH] worktree=[$VERIFY_DIR]" >&2
            [ "$exit_code" -ne 0 ] || exit_code=1
            exit "$exit_code"
        fi
        # An unknown spelling keeps the scratch: removing it could strand a
        # registration this run cannot name.
        if ! git_spelling=$(verify_dir_git_spelling); then
            echo "verify-cleanup: operation=identity root=[$VERIFY_ROOT] branch=[$TEMP_BRANCH] worktree=[$VERIFY_DIR]" >&2
            [ "$exit_code" -ne 0 ] || exit_code=1
            exit "$exit_code"
        fi
        while IFS= read -r -d '' record; do
            case "$record" in
                "worktree $VERIFY_DIR") registered="$VERIFY_DIR" ;;
                "worktree $git_spelling") [ -z "$git_spelling" ] || registered="$git_spelling" ;;
            esac
        done <"$VERIFY_ROOT/worktrees"
        if [ -n "$registered" ]; then
            if ! git -C "$PROJECT_ROOT" worktree remove --force "$registered"; then
                echo "verify-cleanup: operation=worktree-remove root=[$VERIFY_ROOT] branch=[$TEMP_BRANCH] worktree=[$VERIFY_DIR]" >&2
                [ "$exit_code" -ne 0 ] || exit_code=1
                exit "$exit_code"
            fi
        fi
    fi
    if [ "$BRANCH_OWNED" = true ]; then
        if ! git -C "$PROJECT_ROOT" branch -D "$TEMP_BRANCH" >&2; then
            echo "verify-cleanup: operation=branch-delete branch=[$TEMP_BRANCH]" >&2
            [ "$exit_code" -ne 0 ] || exit_code=1
        fi
    fi
    if [ -n "$VERIFY_ROOT" ]; then
        if ! rm -rf -- "$VERIFY_ROOT"; then
            echo "verify-cleanup: operation=scratch-remove root=[$VERIFY_ROOT]" >&2
            [ "$exit_code" -ne 0 ] || exit_code=1
        fi
    fi
    exit "$exit_code"
}

output_results() {
    local end_time duration all_builds_ok all_tests_ok can_merge
    end_time=$(date +%s)
    duration=$((end_time - START_TIME))

    all_builds_ok=$(echo "$RESULTS_JSON" | jq '[.builds[]] | all(.success)')
    all_tests_ok=$(echo "$RESULTS_JSON" | jq '[.tests[]] | if length == 0 then true else all(.success) end')
    can_merge=$(echo "$RESULTS_JSON" | jq --argjson b "$all_builds_ok" --argjson t "$all_tests_ok" \
        '.merge.success and $b and $t')

    RESULTS_JSON=$(echo "$RESULTS_JSON" | jq \
        --argjson dur "$duration" --argjson cm "$can_merge" \
        '.duration_seconds = $dur | .can_batch_merge = $cm')
    echo "$RESULTS_JSON"
}

# ── Stack Detection ──────────────────────────────────────────────────

detect_package_manager() {
    local dir="$1"
    if [ -f "$dir/pnpm-lock.yaml" ]; then echo "pnpm"
    elif [ -f "$dir/bun.lockb" ] || [ -f "$dir/bun.lock" ]; then echo "bun"
    elif [ -f "$dir/yarn.lock" ]; then echo "yarn"
    else echo "npm"
    fi
}

# Whether a Cargo manifest declares `[profile.agent]`: prints `agent` when it
# does, nothing otherwise. A declaration is a parsed table, never a grep
# hit; a comment or a string can spell the header without declaring it.
RUST_AGENT_PROFILE_PY='import sys, tomllib
with open(sys.argv[1], "rb") as fh:
    profiles = tomllib.load(fh).get("profile")
print("agent" if isinstance(profiles, dict) and "agent" in profiles else "")
'

# The build and test commands for one Rust manifest, as `build|test`. A
# workspace that declares an `agent` profile is smoke-built on it, since a
# lane asking whether the tree compiles and its tests pass has no use for
# the link-time optimization release pays. Cargo reads profiles from the
# root manifest only, so the manifest that names the stack is the one read.
# The reader is python3 with tomllib; a host without one, or a manifest that
# does not parse, keeps the release commands, which build the same tree
# slower, and leave a broken manifest for cargo to report.
rust_stack_commands() {
    local manifest="$1"
    local declared
    declared=$(python3 -c "$RUST_AGENT_PROFILE_PY" "$manifest" 2>/dev/null) || declared=""
    if [ "$declared" = "agent" ]; then
        printf 'cargo build --profile agent|cargo test --profile agent'
    else
        printf 'cargo build --release|cargo test --release'
    fi
}

# Detect all build/test stacks in the project.
# Each detection returns: name, build_cmd, test_cmd, cwd (relative to verify dir)
detect_stacks() {
    local dir="$1"
    local stacks=()

    # Rust: workspace and single crate build and test identically from the root.
    if [ -f "$dir/Cargo.toml" ]; then
        stacks+=("rust|$(rust_stack_commands "$dir/Cargo.toml")|.")
    else
        # Check for Cargo.toml in immediate subdirs (monorepo without workspace)
        for sub in "$dir"/*/Cargo.toml; do
            [ -f "$sub" ] || continue
            local subdir
            subdir=$(dirname "$sub")
            local reldir="${subdir#"$dir"/}"
            stacks+=("rust:$reldir|$(rust_stack_commands "$sub")|$reldir")
        done
    fi

    # Node.js
    if [ -f "$dir/package.json" ]; then
        local pm
        pm=$(detect_package_manager "$dir")
        local has_build has_test
        has_build=$(jq -r '.scripts.build // empty' "$dir/package.json" 2>/dev/null)
        has_test=$(jq -r '.scripts.test // empty' "$dir/package.json" 2>/dev/null)
        local build_cmd="${pm} run build"
        local test_cmd="${pm} run test"
        [ -z "$has_build" ] && build_cmd=""
        [ -z "$has_test" ] && test_cmd=""
        if [ -n "$build_cmd" ] || [ -n "$test_cmd" ]; then
            stacks+=("node:$pm|${build_cmd}|${test_cmd}|.")
        fi
    fi

    # Go
    if [ -f "$dir/go.mod" ]; then
        stacks+=("go|go build ./...|go test ./...|.")
    fi

    # Python
    if [ -f "$dir/pyproject.toml" ] || [ -f "$dir/setup.py" ] || [ -f "$dir/setup.cfg" ]; then
        local test_cmd="python -m pytest"
        [ -f "$dir/tox.ini" ] && test_cmd="tox"
        stacks+=("python||${test_cmd}|.")
    fi

    # Makefile fallback (only if no other stack detected)
    if [ ${#stacks[@]} -eq 0 ] && [ -f "$dir/Makefile" ]; then
        local has_build has_test
        has_build=$(grep -q '^build:' "$dir/Makefile" 2>/dev/null && echo "yes" || echo "")
        has_test=$(grep -q '^test:' "$dir/Makefile" 2>/dev/null && echo "yes" || echo "")
        local build_cmd="" test_cmd=""
        [ -n "$has_build" ] && build_cmd="make build"
        [ -n "$has_test" ] && test_cmd="make test"
        if [ -n "$build_cmd" ] || [ -n "$test_cmd" ]; then
            stacks+=("make|${build_cmd}|${test_cmd}|.")
        fi
    fi

    printf '%s\n' "${stacks[@]}"
}

# Run a single stack's build and test commands
run_stack() {
    local stack_spec="$1"
    local verify_dir="$2"

    local name build_cmd test_cmd cwd
    IFS='|' read -r name build_cmd test_cmd cwd <<< "$stack_spec"

    local work_dir="$verify_dir"
    [ "$cwd" != "." ] && work_dir="$verify_dir/$cwd"

    # Build
    if [ -n "$build_cmd" ]; then
        local start_time end_time duration output
        start_time=$(date +%s)
        if output=$(cd "$work_dir" && eval "$build_cmd" 2>&1); then
            end_time=$(date +%s)
            duration=$((end_time - start_time))
            RESULTS_JSON=$(echo "$RESULTS_JSON" | jq \
                --arg name "$name" --argjson dur "$duration" \
                '.builds[$name] = {success: true, duration_seconds: $dur, error: null}')
            progress_ok "$name build (${duration}s)"
        else
            end_time=$(date +%s)
            duration=$((end_time - start_time))
            # `grep -m 5` caps the summary and `tr` reads to EOF, so no stage
            # closes on a writer: `| head -5` SIGPIPEs grep, and the 141
            # pipefail puts on this unguarded assignment kills the branch
            # wherever errexit is live. `|| true` covers a no-match,
            # which is a blank summary and not a failure to record one.
            # The clip keeps the summary out of argv: `grep -m 5` caps the
            # line COUNT and not the bytes, one minified bundler or linker
            # line clears MAX_ARG_STRLEN (128KB) on its own, and the kernel
            # refuses an argv string that long — jq exits 126 with nothing on
            # stdout, and the record this branch exists to write is the one
            # lost.
            local error_summary
            error_summary=$(grep -m 5 -E "^error|^Error|FAILED" <<<"$output" | tr '\n' ' ' || true)
            error_summary="${error_summary:0:2000}"
            RESULTS_JSON=$(echo "$RESULTS_JSON" | jq \
                --arg name "$name" --argjson dur "$duration" --arg err "$error_summary" \
                '.builds[$name] = {success: false, duration_seconds: $dur, error: $err}')
            add_issue "high" "${name}_build_failed" "$name build failed: $error_summary"
            progress_fail "$name build (${duration}s)"
            return 1
        fi
    fi

    # Test
    if [ -n "$test_cmd" ]; then
        local start_time end_time duration output
        start_time=$(date +%s)
        if output=$(cd "$work_dir" && eval "$test_cmd" 2>&1); then
            end_time=$(date +%s)
            duration=$((end_time - start_time))
            RESULTS_JSON=$(echo "$RESULTS_JSON" | jq \
                --arg name "$name" --argjson dur "$duration" \
                '.tests[$name] = {success: true, duration_seconds: $dur, error: null}')
            progress_ok "$name tests (${duration}s)"
        else
            end_time=$(date +%s)
            duration=$((end_time - start_time))
            # Same SIGPIPE and argv shapes as the build branch above, same fix.
            local error_summary
            error_summary=$(grep -m 5 -E "^failures:|FAILED|^error|^FAIL" <<<"$output" | tr '\n' ' ' || true)
            error_summary="${error_summary:0:2000}"
            RESULTS_JSON=$(echo "$RESULTS_JSON" | jq \
                --arg name "$name" --argjson dur "$duration" --arg err "$error_summary" \
                '.tests[$name] = {success: false, duration_seconds: $dur, error: $err}')
            add_issue "high" "${name}_tests_failed" "$name tests failed: $error_summary"
            progress_fail "$name tests (${duration}s)"
            return 1
        fi
    fi
}

# ── Main: Merge Simulation + Build/Test ──────────────────────────────

verify_prs() {
    local pr_nums=("$@")

    if [ ${#pr_nums[@]} -lt 2 ]; then
        jq -n '{mode: "verify", error: "Need at least 2 PRs for verification", can_batch_merge: false}'
        exit 1
    fi

    START_TIME=$(date +%s)
    init_results

    RESULTS_JSON=$(echo "$RESULTS_JSON" | jq --argjson order \
        "$(printf '%s\n' "${pr_nums[@]}" | jq -R . | jq -s 'map(tonumber)')" \
        '.merge_order = $order')

# Create verification worktree
    progress "Creating verification worktree..."

    # The PR numbers come from the repository `gh pr list` selects, host
    # included (GH_REPO and GH_HOST, then gh's default, then the remotes),
    # which a fork's origin is not. `gh pr view` selects the same one; its PR
    # URL names that host and repository, and gh names every commit fetched.
    local pr_url host owner name repo_url base_json base_ref base_oid
    local configured_base="${WORKTREE_DEFAULT_BRANCH:-}"
    local base_query base_field
    local base_label="${configured_base:-the default branch}"
    local base_args=()
    pr_url=$(gh pr view "${pr_nums[0]}" --json url --jq .url 2>/dev/null) || pr_url=""
    host="${pr_url#https://}"
    host="${host%%/*}"
    name="${pr_url#https://"$host"/}"
    name="${name%/pull/"${pr_nums[0]}"}"
    owner="${name%%/*}"
    name="${name#*/}"
    if [ -z "$host" ] || [ -z "$owner" ] || [ -z "$name" ] \
        || [ "$pr_url" != "https://$host/$owner/$name/pull/${pr_nums[0]}" ] || [ "$name" != "${name%%/*}" ]; then
        add_issue "high" "repository_unresolved" "Failed to resolve the repository PR #${pr_nums[0]} belongs to"
        output_results
        exit 1
    fi
    repo_url="https://$host/$owner/$name.git"
    if [ -n "$configured_base" ]; then
        # Read the exact configured branch from the same repository as the PRs.
        # https://docs.github.com/en/graphql/reference/repos#repository
        base_query='query($owner:String!,$name:String!,$ref:String!){repository(owner:$owner,name:$name){ref(qualifiedName:$ref){name target{oid}}}}'
        base_field=ref
        base_args=(-f "ref=refs/heads/$configured_base")
    else
        base_query='query($owner:String!,$name:String!){repository(owner:$owner,name:$name){defaultBranchRef{name target{oid}}}}'
        base_field=defaultBranchRef
    fi
    if ! base_json=$(gh api --hostname "$host" graphql -f owner="$owner" -f name="$name" \
            -f query="$base_query" ${base_args[@]+"${base_args[@]}"}); then
        add_issue "high" "baseline_query_failed" "GitHub could not read $base_label in $host/$owner/$name"
        output_results
        exit 1
    fi
    if ! base_ref=$(jq -er --arg field "$base_field" '.data.repository[$field].name | strings' <<<"$base_json") \
        || ! base_oid=$(jq -er --arg field "$base_field" '.data.repository[$field].target.oid | strings' <<<"$base_json") \
        || { [ -n "$configured_base" ] && [ "$base_ref" != "$configured_base" ]; } \
        || ! git check-ref-format "refs/heads/$base_ref" \
        || ! [[ "$base_oid" =~ ^([0-9a-f]{40}|[0-9a-f]{64})$ ]]; then
        add_issue "high" "baseline_ref_unproved" "GitHub returned no verified ref for $base_label in $host/$owner/$name"
        output_results
        exit 1
    fi
    local scratch_base="${TMPDIR:-/tmp}"
    if [ "${AGENT_RUNTIME_CONFINED:-}" = 1 ]; then
        VERIFY_CLONE=true
        scratch_base="$PROJECT_ROOT/tmp"
    elif ! fetch_verified "$repo_url" "refs/heads/$base_ref" "$base_oid"; then
        add_issue "high" "baseline_fetch_failed" "Could not fetch $base_ref at $base_oid from $host/$owner/$name"
        output_results
        exit 1
    fi

    local candidate
    if ! candidate=$(mktemp -d "$scratch_base/gh-verify-XXXXXXXX"); then
        add_issue "high" "worktree_failed" "Failed to acquire verification scratch"
        output_results
        exit 1
    fi
    VERIFY_ROOT="$candidate"
    trap cleanup EXIT
    trap 'cleanup 130' INT
    trap 'cleanup 143' TERM
    if [ ! -d "$VERIFY_ROOT" ] || [ -L "$VERIFY_ROOT" ]; then
        add_issue "high" "worktree_failed" "Invalid verification scratch directory"
        output_results
        exit 1
    fi
    if ! VERIFY_ROOT=$(cd -- "$candidate" && pwd -P); then
        VERIFY_ROOT="$candidate"
        add_issue "high" "worktree_failed" "Failed to resolve verification scratch"
        output_results
        exit 1
    fi
    VERIFY_DIR="$VERIFY_ROOT/worktree"
    TEMP_BRANCH="verify/cross-check-${VERIFY_ROOT##*/}"
    if [ "$VERIFY_CLONE" = true ]; then
        if ! verify_clone || ! cd -- "$VERIFY_DIR"; then
            add_issue "high" "worktree_failed" "Failed to create verification clone"
            output_results
            exit 1
        fi
        if ! fetch_verified "$repo_url" "refs/heads/$base_ref" "$base_oid"; then
            add_issue "high" "baseline_fetch_failed" "Could not fetch $base_ref at $base_oid from $host/$owner/$name"
            output_results
            exit 1
        fi
        if ! git checkout --quiet -b "$TEMP_BRANCH" "$base_oid"; then
            add_issue "high" "worktree_failed" "Failed to check out the verified base"
            output_results
            exit 1
        fi
        progress_ok "Verification clone ready"
    else
        # Non-forcing creation proves ref ownership separately from a partial add.
        if ! git branch "$TEMP_BRANCH" "$base_oid" --quiet 2>/dev/null; then
            add_issue "high" "worktree_failed" "Failed to acquire verification branch"
            output_results
            exit 1
        fi
        BRANCH_OWNED=true
        WORKTREE_ADD_ATTEMPTED=true
        if ! git worktree add "$VERIFY_DIR" "$TEMP_BRANCH" --quiet 2>/dev/null; then
            add_issue "high" "worktree_failed" "Failed to create verification worktree"
            output_results
            exit 1
        fi
        cd "$VERIFY_DIR"
        progress_ok "Worktree created"
    fi

# Merge PRs sequentially
    progress "Merging PRs sequentially..."

    local all_merged=true pr_num pr_json pr_base head_oid
    for pr_num in "${pr_nums[@]}"; do
        echo -e "  Merging PR #$pr_num..." >&2

        if ! pr_json=$(gh pr view "$pr_num" --repo "$host/$owner/$name" --json headRefOid,baseRefName) \
            || ! pr_base=$(jq -er '.baseRefName | strings | select(length > 0)' <<<"$pr_json"); then
            add_issue "high" "pr_base_unreadable" "Could not read the target branch for PR #$pr_num, expected $base_ref"
            all_merged=false
            break
        fi
        if [ "$pr_base" != "$base_ref" ]; then
            add_issue "high" "pr_base_mismatch" "PR #$pr_num targets $pr_base, expected $base_ref"
            all_merged=false
            break
        fi
        if ! head_oid=$(jq -er '.headRefOid | strings | select(length > 0)' <<<"$pr_json") \
            || ! fetch_verified "$repo_url" "refs/pull/$pr_num/head" "$head_oid"; then
            add_issue "high" "pr_fetch_failed" "Failed to fetch the head gh reports for PR #$pr_num"
            all_merged=false
            break
        fi

        if ! git merge "$head_oid" --no-edit -m "Merge PR #$pr_num for verification" >&2; then
            # Captured whole, then windowed in-shell, for the reason the two
            # summary branches above carry: `| head -10` closing on
            # git leaves a 141 on an assignment errexit takes the branch down
            # for, and this branch is the one that reports the conflict.
            local conflicts conflict_files diff_status=0
            conflicts=$(git diff --name-only --diff-filter=U 2>/dev/null) || diff_status=$?
            if [ "$diff_status" -gt 1 ]; then
                conflict_files="could not list conflicted paths (git diff exited $diff_status)"
            else
                conflict_files=$(head -n 10 <<<"$conflicts" | tr '\n' ', ' | sed 's/,$//')
            fi
            add_issue "high" "merge_conflict" "PR #$pr_num conflicts: $conflict_files" "Merge earlier PRs first, then rebase #$pr_num"
            git merge --abort 2>/dev/null || true
            all_merged=false
            break
        fi

        RESULTS_JSON=$(echo "$RESULTS_JSON" | jq --argjson num "$pr_num" '.prs += [{number: $num, merged: true}]')
        progress_ok "PR #$pr_num merged"
    done

    update_result '.merge.success' "$all_merged"

    if [ "$all_merged" != "true" ]; then
        echo -e "\n${RED}Merge simulation failed — skipping build/test${NC}" >&2
        output_results
        exit 0
    fi

# Detect and run stacks
    progress "Detecting project stacks..."

    # Check for explicit override first
    if [ -n "${GH_VERIFY_CMD:-}" ]; then
        progress_ok "Using GH_VERIFY_CMD override"
        local start_time end_time duration
        start_time=$(date +%s)
        if output=$(eval "$GH_VERIFY_CMD" 2>&1); then
            end_time=$(date +%s)
            duration=$((end_time - start_time))
            RESULTS_JSON=$(echo "$RESULTS_JSON" | jq --argjson dur "$duration" \
                '.builds["custom"] = {success: true, duration_seconds: $dur, error: null}')
            progress_ok "Custom verify (${duration}s)"
        else
            end_time=$(date +%s)
            duration=$((end_time - start_time))
            # `tail` reads a here-string and the summary is clipped before
            # it reaches argv, the two shapes the run_stack branches above
            # carry. These two have no `|| true` caller to absorb a failure:
            # errexit takes verify_prs down before output_results, and
            # pr-cross-check.sh execs this file, so the whole --verify run
            # ends with no JSON and no message.
            local error_summary
            error_summary=$(tail -5 <<<"$output" | tr '\n' ' ')
            error_summary="${error_summary:0:2000}"
            RESULTS_JSON=$(echo "$RESULTS_JSON" | jq --argjson dur "$duration" --arg err "$error_summary" \
                '.builds["custom"] = {success: false, duration_seconds: $dur, error: $err}')
            add_issue "high" "custom_verify_failed" "Custom verify failed: $error_summary"
            progress_fail "Custom verify (${duration}s)"
        fi
        output_results
        exit 0
    fi

    # Check for project-level verify.sh
    if [ -f "$VERIFY_DIR/verify.sh" ]; then
        progress_ok "Found verify.sh in project root"
        local start_time end_time duration
        start_time=$(date +%s)
        if output=$(cd "$VERIFY_DIR" && bash verify.sh 2>&1); then
            end_time=$(date +%s)
            duration=$((end_time - start_time))
            RESULTS_JSON=$(echo "$RESULTS_JSON" | jq --argjson dur "$duration" \
                '.builds["custom"] = {success: true, duration_seconds: $dur, error: null}')
            progress_ok "verify.sh (${duration}s)"
        else
            end_time=$(date +%s)
            duration=$((end_time - start_time))
            # Same here-string and clip as the branch above, and the same
            # reason it matters more here than in run_stack.
            local error_summary
            error_summary=$(tail -5 <<<"$output" | tr '\n' ' ')
            error_summary="${error_summary:0:2000}"
            RESULTS_JSON=$(echo "$RESULTS_JSON" | jq --argjson dur "$duration" --arg err "$error_summary" \
                '.builds["custom"] = {success: false, duration_seconds: $dur, error: $err}')
            add_issue "high" "verify_script_failed" "verify.sh failed: $error_summary"
            progress_fail "verify.sh (${duration}s)"
        fi
        output_results
        exit 0
    fi

    # Auto-detect
    local stacks
    stacks=$(detect_stacks "$VERIFY_DIR")

    if [ -z "$stacks" ]; then
        progress_skip "No build system detected — merge-only verification"
        output_results
        exit 0
    fi

    local stack_names=()
    while IFS= read -r stack_spec; do
        [ -z "$stack_spec" ] && continue
        local name
        name="${stack_spec%%|*}"
        stack_names+=("$name")
    done <<< "$stacks"

    RESULTS_JSON=$(echo "$RESULTS_JSON" | jq --argjson stacks "$(printf '%s\n' "${stack_names[@]}" | jq -R . | jq -s .)" \
        '.detected_stacks = $stacks')

    progress_ok "Detected: ${stack_names[*]}"

# Build and test each stack
    progress "Building and testing..."

    while IFS= read -r stack_spec; do
        [ -z "$stack_spec" ] && continue
        run_stack "$stack_spec" "$VERIFY_DIR" || true  # Continue other stacks on failure
    done <<< "$stacks"

    echo -e "\n${GREEN}✓ Verification complete${NC}" >&2
    output_results
}

# Entry point. Guarded the way commands/ci-logs.sh guards its own, so a suite can
# source this file for one function instead of driving verify_prs end to end;
# pr-cross-check.sh only ever execs it, so dispatch is unchanged.
#
# The sourcing contract: this file sets `errexit`, `nounset` and `pipefail` on
# the sourcing shell, and at source time resolves PROJECT_ROOT through git and
# assigns VERIFY_LIB_DIR, GIT_AUTH, RESULTS_JSON,
# VERIFY_DIR, VERIFY_ROOT, TEMP_BRANCH, BRANCH_OWNED,
# WORKTREE_ADD_ATTEMPTED, START_TIME, STEP, TOTAL_STEPS
# and RED/GREEN/YELLOW/BLUE/NC. Beyond those, the functions keep no `local`
# discipline, so a sourcer must not rely on ANY unprefixed name surviving a
# call to one — including ordinary lowercase names a driver reaches for.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    case "${1:-}" in
        verify_prs)
            shift
            verify_prs "$@"
            ;;
        *)
            echo "Usage: verify-lib.sh verify_prs [PR_NUM...]" >&2
            exit 1
            ;;
    esac
fi
