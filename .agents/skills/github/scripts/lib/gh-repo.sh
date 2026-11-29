# shellcheck shell=bash
#
# The repository a kendex script reads and writes, resolved in one place.
#
# Source this file; do not execute it directly.

# The owner/name a checkout's origin remote names where that remote is a
# github.com URL, printed with no validation of its segments; exit 1 for a
# checkout with no origin, one git cannot read, or an origin on another host.
kendex_github_origin_slug() { # PROJECT_ROOT
  local origin_url origin_status=0
  origin_url=$(git -C "$1" remote get-url origin 2>/dev/null) || origin_status=$?
  # git answers 2 for "no such remote" — a checkout with no origin. Any
  # other status means git could not answer at all, most often because the
  # project root is no repository. Neither resolves anything, and the
  # caller refuses on that rather than falling back to a repository
  # nobody named.
  [ "$origin_status" -eq 0 ] || return 1
  kendex_github_url_slug "$origin_url" github.com
}

# The host and repository worktree can use for checkout-local PR proof.
# Git's configured origin selects the repository even when insteadOf uses a
# different fetch transport. GH_HOST can identify a GitHub Enterprise host.
# https://git-scm.com/docs/git-remote
# https://cli.github.com/manual/gh_help_environment
kendex_github_checkout_repo() { # PROJECT_ROOT
  local origins origin slug host=github.com
  origins=$(git -C "$1" config --get-all remote.origin.url 2>/dev/null) || return 1
  origin="${origins%%$'\n'*}"
  if ! slug=$(kendex_github_url_slug "$origin" "$host"); then
    host="${GH_HOST:-}"
    [ -n "$host" ] && slug=$(kendex_github_url_slug "$origin" "$host") || return 1
  fi
  printf '%s/%s\n' "$host" "$slug"
}

kendex_github_url_slug() { # URL HOST
  local qualified repo
  # The expected host must sit where a hostname sits: at the start of the URL,
  # right after the scheme, or right after userinfo that carries no "/".
  # A leading `.*` would accept the string anywhere, so an origin such as
  # https://gitlab.example/group/github.com/owner/repo resolves to
  # owner/repo and kendex reads and writes GitHub with the operator's
  # token for a checkout that is not on GitHub at all.
  #
  # Capture owner/repo greedily, then strip a trailing ".git" explicitly.
  # GNU sed / POSIX ERE has no non-greedy quantifier, so a
  # `[^/]+?(\.git)?$` pattern would greedily swallow ".git" into the slug.
  # Do the suffix strip with bash parameter expansion instead — portable
  # for both SSH (git@github.com:owner/repo.git) and HTTPS origins, with
  # or without ".git", and safe for repo names that merely contain the
  # substring "git".
  qualified=$(printf '%s' "$1" \
    | sed -nE 's#^([A-Za-z][A-Za-z0-9+.-]*://)?([^/@]*@)?([^/:]+)[:/]+([^/]+/[^/]+)$#\3/\4#p') || return 1
  [ "${qualified%%/*}" = "$2" ] || return 1
  repo="${qualified#*/}"
  repo="${repo%.git}"
  [ -n "$repo" ] || return 1
  printf '%s\n' "$repo"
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
