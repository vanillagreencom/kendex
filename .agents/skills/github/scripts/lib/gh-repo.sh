# shellcheck shell=bash
#
# The repository a kendex script reads and writes, resolved in one place.
#
# Source this file; do not execute it directly.

# The owner/name a checkout's origin remote names where that remote is a
# github.com URL, printed with no validation of its segments; exit 1 for a
# checkout with no origin, one git cannot read, or an origin on another host.
kendex_github_origin_slug() { # PROJECT_ROOT
  local origin_url origin_status=0 fields host slug
  origin_url=$(git -C "$1" remote get-url origin 2>/dev/null) || origin_status=$?
  # git answers 2 for "no such remote" — a checkout with no origin. Any
  # other status means git could not answer at all, most often because the
  # project root is no repository. Neither resolves anything, and the
  # caller refuses on that rather than falling back to a repository
  # nobody named.
  [ "$origin_status" -eq 0 ] || return 1
  fields=$(kendex_github_url_fields "$origin_url") || return 1
  IFS=$'\t' read -r _ host _ slug <<<"$fields"
  [ "$host" = github.com ] && [[ "$slug" =~ ^[^/]+/[^/]+$ ]] || return 1
  printf '%s\n' "$slug"
}

# The host and repository worktree can use for checkout-local PR proof.
# Git's configured origin selects the repository even when insteadOf uses a
# different fetch transport. Exit 0 prints host/owner/repo, 1 is native Git,
# and 2 prints the reason the selection is unread.
# https://git-scm.com/docs/git-remote
# https://cli.github.com/manual/gh_help_environment
kendex_github_checkout_repo() { # PROJECT_ROOT
  local origins origin fields kind host destination slug ssh_config alias_host status=0
  origins=$(git -C "$1" config --get-all remote.origin.url) || status=$?
  case "$status" in
    0) ;;
    1) return 1 ;; # Git config's absent key status.
    *) printf 'could not read remote.origin.url (git config exited %s)\n' "$status"; return 2 ;;
  esac
  origin="${origins%%$'\n'*}"
  fields=$(kendex_github_url_fields "$origin") || return 1
  IFS=$'\t' read -r kind host destination slug <<<"$fields"
  # SSH aliases are resolved from effective OpenSSH config without connecting.
  # https://man.openbsd.org/ssh#G
  if [ "$kind" = ssh ] && [ "$host" != github.com ] && command -v ssh >/dev/null 2>&1; then
    if ! ssh_config=$(ssh -G "$destination" 2>/dev/null) \
        || ! alias_host=$(awk '$1 == "hostname" && NF == 2 { print $2; found=1; exit } END { if (!found) exit 1 }' <<<"$ssh_config") \
        || ! alias_host=$(kendex_github_normalize_host "$alias_host"); then
      printf 'could not read effective SSH hostname for %s\n' "$host"
      return 2
    fi
    host="$alias_host"
  fi

  status=0
  kendex_github_host_selected "$host" || status=$?
  case "$status" in
    0) ;;
    1) return 1 ;;
    *) printf 'could not read GitHub host configuration for %s\n' "$host"; return 2 ;;
  esac
  if ! [[ "$slug" =~ ^[A-Za-z0-9-]+/[A-Za-z0-9._-]+$ && "${slug#*/}" != "." && "${slug#*/}" != ".." ]]; then
    printf 'could not read a GitHub repository name from origin on %s\n' "$host"
    return 2
  fi
  printf '%s/%s\n' "$host" "$slug"
}

kendex_github_host_selected() { # HOST
  local host="$1" configured_host="" user status=0
  [ "$host" != github.com ] || return 0
  if [ -n "${GH_HOST:-}" ]; then
    configured_host=$(kendex_github_normalize_host "$GH_HOST") || configured_host=""
  fi
  [ "$host" != "$configured_host" ] || return 0
  command -v gh >/dev/null 2>&1 || return 1
  # Login records an active user for the host. This local config read does
  # not use environment tokens or require a live authentication check.
  # https://github.com/cli/cli/blob/v2.45.0/internal/config/config.go#L394-L422
  # https://github.com/cli/cli/blob/v2.45.0/pkg/cmd/config/get/get.go#L48-L71
  user=$(kendex_github_run_bounded "${KENDEX_GITHUB_AUTH_TIMEOUT:-10}" \
    gh config get user --host "$host" 2>/dev/null) || status=$?
  case "$status" in
    0) [ -n "$user" ] ;;
    1) return 1 ;; # No local user signal for this host.
    *) return 2 ;;
  esac
}

kendex_github_normalize_host() {
  local host
  [[ "$1" =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] || return 1
  host=$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]') || return 1
  case "$host" in
    www.github.com|ssh.github.com) host=github.com ;;
  esac
  printf '%s\n' "$host"
}

# Git's URL and scp-like forms. Only the authority can select the forge.
# https://git-scm.com/docs/git-clone#_git_urls
# https://github.com/git/git/blob/v2.53.0/connect.c#L687-L699
kendex_github_url_fields() { # URL
  local url="$1" kind authority host path destination=-
  case "$url" in
    *://*)
      kind="${url%%://*}"
      path="${url#*://}"
      [[ "$path" == */* ]] || return 1
      authority="${path%%/*}"
      path="${path#*/}"
      ;;
    [A-Za-z]:[\\/]*|*::*|/*|./*|../*) return 1 ;;
    *:*)
      kind=ssh
      authority="${url%%:*}"
      path="${url#*:}"
      ;;
    *) return 1 ;;
  esac
  case "$kind" in
    ssh|git+ssh|ssh+git) kind=ssh; destination="ssh://$authority" ;;
    git|http|https) ;;
    *) return 1 ;;
  esac
  authority="${authority##*@}"
  host="${authority%%:*}"
  host=$(kendex_github_normalize_host "$host") || return 1
  printf '%s\t%s\t%s\t%s\n' "$kind" "$host" "$destination" "${path%.git}"
}

# Resolve the owner/name slug every `gh --repo` argument and `repos/<slug>/`
# API path carries, so one value decides which repository a command reads and
# which one it mutates.
#
# GH_REPO wins. `gh repo view` resolves from the working directory and ignores
# GH_REPO (gh 2.100), unlike `gh pr view` and the rest, so a caller acting on
# another repository's PR from this checkout would otherwise be handed this
# checkout's repository — and one command would split its read and its write
# across two repositories.
# With GH_REPO unset, the working directory answers: `gh repo view` first, then
# the origin remote for a checkout gh cannot resolve.
#
# Arguments: the project root whose origin remote the fallback reads.
# Stdout: the resolved slug, or the rejected candidate on exit 2.
# Exit: 0 resolved, 1 nothing resolved, 2 resolved to something that is not
# owner/name — two segments of the characters GitHub issues for an owner and a
# repository name, around a single slash.
kendex_github_resolve_gh_repo() {
  local project_root="${1:?kendex_github_resolve_gh_repo: project_root required}"
  local repo owner name

  if [ -n "${GH_REPO:-}" ]; then
    repo="$GH_REPO"
  else
    repo=$(gh repo view --json nameWithOwner -q .nameWithOwner 2>/dev/null || true)
    if [ -z "$repo" ]; then
      repo=$(kendex_github_origin_slug "$project_root") || return 1
    fi
  fi

  [ -n "$repo" ] || return 1
  printf '%s\n' "$repo"
  # Each segment must be what GitHub issues, judged on its own: a class over
  # the whole slug admits the quote, semicolon, dollar, backtick, ampersand,
  # pipe and parenthesis, or a segment made only of dots. label-add and
  # get_repo_info's callers interpolate the value into `repos/<slug>/…`,
  # where `.` and `..` are path segments a client or server may normalise
  # rather than refuse, and orch's scripts hand it to `gh`. A checkout's
  # tracked settings file exports GH_REPO, so the value reaches here from the
  # repository.
  owner="${repo%%/*}"
  name="${repo#*/}"
  # One slash, and nothing before or after it that GitHub would not issue. A
  # login carries alphanumerics and hyphens and never a dot, which is what
  # refuses `./repo`; neither class admits a slash, so a third segment is
  # refused by the name check.
  [ "$repo" = "$owner/$name" ] || return 2
  [[ "$owner" =~ ^[A-Za-z0-9-]+$ ]] || return 2
  [[ "$name" =~ ^[A-Za-z0-9._-]+$ ]] || return 2
  # A repository name may carry dots but is never only dots. Bash has no
  # negative lookahead, so this is its own test rather than part of the class.
  [[ "$name" =~ ^[.]+$ ]] && return 2
  return 0
}
