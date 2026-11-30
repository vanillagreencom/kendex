# shellcheck shell=bash
#
# The repository a kendex script reads and writes, resolved in one place.
#
# Source this file; do not execute it directly.

# shellcheck source=gh-origin.sh
source "${BASH_SOURCE[0]%/*}/gh-origin.sh" || return

# Public GitHub's owner/name for callers whose API defaults to github.com.
# Exit 1 means inapplicable. Exit 3 carries an unreadable operation on stderr.
kendex_github_origin_slug() { # PROJECT_ROOT
  local candidate="" rc=0
  candidate="$(kendex_github_origin_candidate "$1" effective)" || rc=$?
  case "$rc" in
    0) ;;
    1) return 1 ;;
    *) return 3 ;;
  esac
  [[ "${candidate%%/*}" == github.com ]] || return 1
  printf '%s\n' "${candidate#*/}"
}

# Resolve the owner/name slug every `gh --repo` argument and `repos/<slug>/`
# API path carries, so one value decides which repository a command reads and
# which one it mutates.
#
# In a confined lane, only the current plain origin and its launch binding
# name the repository. Otherwise GH_REPO wins. `gh repo view` ignores
# GH_REPO (gh 2.100), unlike `gh pr view` and the rest, so a caller acting on
# another repository's PR from this checkout would otherwise be handed this
# checkout's repository — and one command would split its read and its write
# across two repositories.
# With GH_REPO unset, the working directory answers: `gh repo view` first, then
# the origin remote for a checkout gh cannot resolve.
#
# Arguments: the project root whose origin remote the fallback reads.
# Stdout: the resolved slug, or the rejected candidate on exit 2.
# Exit: 0 resolved, 1 nothing resolved, 2 invalid owner/name as judged by
# kendex_github_valid_slug, 3 unreadable origin with a diagnostic on stderr.
kendex_github_resolve_gh_repo() {
  local project_root="${1:?kendex_github_resolve_gh_repo: project_root required}"
  local repo status=0

  if kendex_github_lane_auth; then
    repo="$(kendex_github_lane_origin "$project_root")" || status=$?
    case "$status" in
      0) repo="${repo#*/}" ;;
      1) return 1 ;;
      *) return 3 ;;
    esac
  elif [ -n "${GH_REPO:-}" ]; then
    repo="$GH_REPO"
  else
    repo=$(gh repo view --json nameWithOwner -q .nameWithOwner 2>/dev/null || true)
    if [ -z "$repo" ]; then
      repo=$(kendex_github_origin_slug "$project_root") || return "$?"
    fi
  fi

  [ -n "$repo" ] || return 1
  printf '%s\n' "$repo"
  kendex_github_valid_slug "$repo" || return 2
}
