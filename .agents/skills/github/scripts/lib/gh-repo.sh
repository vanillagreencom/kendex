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
  IFS=$'\t' read -r _ host slug <<<"$fields"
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
  local origins origin fields kind host slug ssh_config alias_host status=0
  origins=$(git -C "$1" config --get-all remote.origin.url) || status=$?
  case "$status" in
    0) ;;
    1) return 1 ;; # Git config's absent key status.
    *) printf 'could not read remote.origin.url (git config exited %s)\n' "$status"; return 2 ;;
  esac
  origin="${origins%%$'\n'*}"
  fields=$(kendex_github_url_fields "$origin") || return 1
  IFS=$'\t' read -r kind host slug <<<"$fields"
  # SSH aliases are resolved from effective OpenSSH config without connecting.
  # https://man.openbsd.org/ssh#G
  if [ "$kind" = ssh ] && [ "$host" != github.com ] && command -v ssh >/dev/null 2>&1; then
    if ! ssh_config=$(ssh -G "$host" 2>/dev/null) \
        || ! alias_host=$(awk '$1 == "hostname" && NF == 2 { print tolower($2); found=1; exit } END { if (!found) exit 1 }' <<<"$ssh_config"); then
      printf 'could not read effective SSH hostname for %s\n' "$host"
      return 2
    fi
    host="$alias_host"
    [ "$host" != ssh.github.com ] || host=github.com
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
  local host="$1" configured_host answer
  configured_host=$(printf '%s' "${GH_HOST:-}" | tr '[:upper:]' '[:lower:]') || return 2
  case "$host" in
    github.com|github.localhost|?*.ghe.com|"$configured_host") return 0 ;;
  esac
  command -v gh >/dev/null 2>&1 || return 1
  # An exact unknown host returns an empty map before gh attempts any query.
  # Known GitHub Enterprise hosts are listed even when authentication is bad.
  # https://github.com/cli/cli/blob/v2.102.0/pkg/cmd/auth/status/status.go#L186-L233
  answer=$(kendex_github_run_bounded "${KENDEX_GITHUB_AUTH_TIMEOUT:-10}" \
    gh auth status --active --hostname "$host" --json hosts 2>/dev/null) || return 2
  answer=$(jq -er --arg host "$host" '.hosts | objects | has($host) | tostring' <<<"$answer") || return 2
  [ "$answer" = true ]
}

# Git's URL and scp-like forms. Only the authority can select the forge.
# https://git-scm.com/docs/git-clone#_git_urls
kendex_github_url_fields() { # URL
  local url="$1" kind authority host path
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
  case "$kind" in ssh|git|http|https) ;; *) return 1 ;; esac
  authority="${authority##*@}"
  host="${authority%%:*}"
  [[ "$host" =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] || return 1
  host=$(printf '%s' "$host" | tr '[:upper:]' '[:lower:]') || return 1
  printf '%s\t%s\t%s\n' "$kind" "$host" "${path%.git}"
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
