# shellcheck shell=bash
# Source of the origin parser vendored by standalone worktree installations.
# gh-repo-resolve.test.sh checks the vendored bytes.

kendex_github_valid_slug() { # OWNER/NAME
  [[ "$1" =~ ^[A-Za-z0-9-]+/[A-Za-z0-9._-]+$ && "${1#*/}" == *[!.]* ]]
}

# The GitHub CLI shares these hosts' GH_TOKEN / GITHUB_TOKEN namespace.
# https://cli.github.com/manual/gh_help_environment
kendex_github_cloud_host() { # HOST
  case "$1" in github.com|*.ghe.com|github.localhost) return 0 ;; esac
  return 1
}

kendex_github_lane_auth() {
  if [[ "${AGENT_RUNTIME_CONFINED:-}" == 1 && "${ORCH_LANE_GH_TOKEN_FILE+x}" ]]; then
    return 0
  fi
  # A cleared child environment can retain the launcher's dispatch PATH.
  local dispatcher
  dispatcher="$(type -P git)" || return 1
  case "$dispatcher" in
    */kendex-lane-github/scripts/lane-bin/git|*/kendex-lane-github/programs/git-exec/git)
      [[ -L "${dispatcher%/*}/../../programs/token" ]] ;;
    *) return 1 ;;
  esac
}

# Read Git's origin and print HOST/OWNER/NAME for a repository-shaped URL.
# 1 means absent or inapplicable. 2 prints an unreadable operation on stderr.
# configured keeps the forge identity through transport rewrites. effective
# serves the offline resolver whose existing callers read the transport URL.
kendex_github_origin_candidate() { # ROOT configured|effective
  local root="$1" mode="$2" url="" rc=0
  local operation="" absent=""
  case "$mode" in
    configured)
      operation='git config --get-all remote.origin.url'
      absent=1
      url="$(git -C "$root" config --get-all remote.origin.url 2>&1)" || rc=$?
      ;;
    effective)
      operation='git remote get-url origin'
      absent=2
      url="$(LC_ALL=C git -C "$root" remote get-url origin 2>&1)" || rc=$?
      ;;
    *) printf 'unknown origin read mode: %s\n' "$mode" >&2; return 2 ;;
  esac
  if [[ "$rc" != 0 ]]; then
    if [[ "$rc" == "$absent" ]]; then
      [[ -z "$url" || ( "$mode" == effective && "$url" == *"No such remote 'origin'" ) ]] && return 1
    fi
    printf '%s failed (exit %s): %s\n' "$operation" "$rc" "$url" >&2
    return 2
  fi
  kendex_github_url_candidate "${url%%$'\n'*}"
}

kendex_github_origin_refuse() {
  printf 'github-lane-auth: refused=origin-not-plain cause=%s\n' "$1" >&2
  return 2
}

# Return github.com/OWNER/NAME, native, or a typed refusal for a URL.
# The transport uses the same question for secondary read-only destinations.
kendex_github_url_role() {
  local identity status=0
  local public='(^|[@/])([Ss][Ss][Hh]\.)?[Gg][Ii][Tt][Hh][Uu][Bb]\.[Cc][Oo][Mm]\.?[:/]'
  identity="$(kendex_github_url_candidate "$1" 2>/dev/null)" || status=$?
  case "$status:$identity" in
    0:github.com/*)
      case "$1" in
        http://*|git://*|https://*@*|*$'\t'*|*$'\n'*) kendex_github_origin_refuse unsafe-url; return ;;
      esac
      printf '%s\n' "$identity" ;;
    0:*)
      if kendex_github_cloud_host "${identity%%/*}"; then
        kendex_github_origin_refuse unsupported-host
      else
        printf 'native\n'
      fi ;;
    1:)
      if [[ "$1" =~ $public ]]; then kendex_github_origin_refuse unsafe-url; else printf 'native\n'; fi ;;
    *) kendex_github_origin_refuse unreadable ;;
  esac
}

# Read with the Git command's own global options. An absent origin is a
# native/local checkout only when Git confirms that origin does not exist.
# No URL is included in refusals. The caller consumes the fields in scope.
kendex_github_plain_origin() { # GIT_GLOBAL_OPTIONS...
  local record status=0 count=0 config scopes raw="" path effective_fetch effective_push
  while IFS= read -r -d '' record; do
    case "$record" in
      0|1) config="$record"; break ;;
      remote.origin.pushurl$'\n'*) kendex_github_origin_refuse pushurl; return ;;
      remote.origin.url$'\n'*) raw="${record#*$'\n'}"; count=$((count + 1)) ;;
      *) kendex_github_origin_refuse unreadable; return ;;
    esac
  done < <(
    git "$@" config --null --get-regexp '^remote\.origin\.(url|pushurl)$' 2>/dev/null || status=$?
    printf '%s\0' "$status"
  )
  case "${config:-}:$count" in
    1:0|0:1) ;;
    0:*) kendex_github_origin_refuse url-list; return ;;
    *) kendex_github_origin_refuse unreadable; return ;;
  esac
  if [[ "$count" == 1 && ( -z "$raw" || "$raw" == *$'\n'* ) ]]; then
    kendex_github_origin_refuse url-list; return
  fi
  scopes="$(git "$@" config --show-scope --name-only --get-regexp '^remote\.origin\.' 2>/dev/null)" || status=$?
  if [[ "$status" != 0 && "$status" != 1 ]]; then kendex_github_origin_refuse unreadable; return; fi
  if [[ $'\n'"$scopes" == *$'\nworktree\t'* ]]; then kendex_github_origin_refuse worktree-config; return; fi
  local fetch_status=0 push_status=0
  effective_fetch="$(LC_ALL=C git "$@" remote get-url --all -- origin 2>&1)" || fetch_status=$?
  effective_push="$(LC_ALL=C git "$@" remote get-url --push --all -- origin 2>&1)" || push_status=$?
  if [[ "$count" == 0 && "$fetch_status:$push_status" == 2:2 &&
    "$effective_fetch" == "error: No such remote 'origin'" && "$effective_push" == "$effective_fetch" ]]; then
    KENDEX_PLAIN_RAW="" KENDEX_PLAIN_REPO=native KENDEX_PLAIN_HTTPS="" KENDEX_PLAIN_FETCH="" KENDEX_PLAIN_PUSH=""
    return 0
  fi
  if [[ "$fetch_status:$push_status" != 0:0 ]]; then kendex_github_origin_refuse unreadable; return; fi
  if [[ "$count" != 1 || -z "$effective_fetch" || -z "$effective_push" ||
    "$effective_fetch" == *$'\n'* || "$effective_push" == *$'\n'* ]]; then
    kendex_github_origin_refuse url-list; return
  fi
  KENDEX_PLAIN_RAW="$raw" KENDEX_PLAIN_FETCH="$effective_fetch" KENDEX_PLAIN_PUSH="$effective_push" KENDEX_PLAIN_HTTPS=""
  KENDEX_PLAIN_REPO="$(kendex_github_url_role "$raw")" || return 2
  if [[ "$KENDEX_PLAIN_REPO" == native ]]; then
    if [[ "$(kendex_github_url_role "$effective_fetch")" != native || "$(kendex_github_url_role "$effective_push")" != native ]]; then
      kendex_github_origin_refuse rewritten; return
    fi
    return 0
  fi
  case "$raw" in
    *://*) path="${raw#*://}"; path="${path#*/}" ;;
    *:*) path="${raw#*:}" ;;
    *) kendex_github_origin_refuse unsafe-url; return ;;
  esac
  KENDEX_PLAIN_HTTPS="https://github.com/$path"
  # Git's URL resolution can preserve the raw URL or choose precisely the
  # HTTPS destination the lane would choose itself. Never replay a rewrite.
  if [[ ( "$effective_fetch" != "$raw" && "$effective_fetch" != "$KENDEX_PLAIN_HTTPS" ) ||
        ( "$effective_push" != "$raw" && "$effective_push" != "$KENDEX_PLAIN_HTTPS" ) ]]; then
    kendex_github_origin_refuse rewritten
  fi
}

# Both checkouts must agree before one supplies the base and the other
# publishes. Use the same proof before launch, without a GitHub credential.
kendex_github_launch_origin() ( # ROOT [PEER]
  local root="$1" peer="${2:-$1}" raw repo
  kendex_github_plain_origin -C "$root" || return 2
  raw="$KENDEX_PLAIN_RAW" repo="$KENDEX_PLAIN_REPO"
  if [[ "$peer" != "$root" ]]; then
    kendex_github_plain_origin -C "$peer" || return 2
    if [[ "$raw" != "$KENDEX_PLAIN_RAW" || "$repo" != "$KENDEX_PLAIN_REPO" ]]; then
      kendex_github_origin_refuse checkout-mismatch; return
    fi
  fi
  printf '%s\n' "$repo"
)

# The launcher owns this read-only link alongside the pinned executables.
kendex_github_bound_repo() {
  local programs="${1:-}" dispatcher binding
  if [[ -z "$programs" ]]; then
    dispatcher="${ORCH_LANE_GIT_DISPATCHER:-}"
    [[ -n "$dispatcher" ]] || dispatcher="$(type -P git)"
    programs="${dispatcher%/*}/../../programs"
  fi
  binding="$(readlink -- "$programs/repo" 2>/dev/null)" || binding=""
  if [[ "$binding" == /native ]] || { [[ "$binding" == /github.com/* ]] && kendex_github_valid_slug "${binding#/github.com/}"; }; then
    printf '%s\n' "${binding#/}"
  else
    echo 'github-lane-auth: refused=bindings-unavailable' >&2
    return 2
  fi
}

kendex_github_lane_origin() { # ROOT [PEER]
  local repo bound
  repo="$(kendex_github_launch_origin "$@")" || return 2
  bound="$(kendex_github_bound_repo)" || return 2
  if [[ "$repo" != "$bound" ]]; then
    echo 'github-lane-auth: refused=origin-identity-changed' >&2
    return 2
  fi
  [[ "$repo" != native ]] || return 1
  printf '%s\n' "$repo"
}

# GitHub CLI calls outside Git use the verified launch pair. A different
# checkout is an actual selection and cannot silently fall back to the pair.
kendex_github_live_cli_origin() { # PROGRAMS
  local programs="$1" main="" topic="" checkout="" status=0
  main="$(readlink -- "$programs/main" 2>/dev/null)" || main=""
  topic="$(readlink -- "$programs/worktree" 2>/dev/null)" || topic=""
  if [[ "$main" != /* || "$topic" != /* || ! -d "$main" || ! -d "$topic" ]]; then
    echo 'github-lane-auth: refused=bindings-unavailable' >&2
    return 2
  fi
  checkout="$(LC_ALL=C git rev-parse --show-toplevel 2>&1)" || status=$?
  case "$status:$checkout" in
    "0:$main"|"0:$topic"|128:"fatal: not a git repository"*) ;;
    0:*) echo 'github-lane-auth: refused=origin-identity-changed' >&2; return 2 ;;
    *) kendex_github_origin_refuse unreadable; return ;;
  esac
  kendex_github_launch_origin "$main" "$topic"
}

# Print the normalized identity of one selected Git URL.
kendex_github_url_candidate() { # URL
  local url="$1" host="" slug="" ssh_config="" line="" rc=0
  local uri='^(https?|ssh|git)://([^/@]*@)?([A-Za-z0-9][A-Za-z0-9.-]*)(:[0-9]+)?/(.+)$'
  local scp='^([^/@:]+@)?([A-Za-z0-9][A-Za-z0-9.-]*):([^/].*)$'
  local hostname='^[A-Za-z0-9][A-Za-z0-9.-]*$'
  local ipv4='^[0-9]+(\.[0-9]+){3}$'
  local public_ssh='^([Ss][Ss][Hh]\.)?[Gg][Ii][Tt][Hh][Uu][Bb]\.[Cc][Oo][Mm]$'
  local scheme="" user="" port=""
  local ssh_options=()
  if [[ "$url" =~ $uri ]]; then
    scheme="${BASH_REMATCH[1]}" host="${BASH_REMATCH[3]}" slug="${BASH_REMATCH[5]}"
    user="${BASH_REMATCH[2]}" port="${BASH_REMATCH[4]}"
  elif [[ "$url" =~ $scp ]]; then
    scheme=ssh host="${BASH_REMATCH[2]}" slug="${BASH_REMATCH[3]}"
    user="${BASH_REMATCH[1]}"
    # Git treats a drive-qualified path as local on Windows.
    [[ "$url" != [A-Za-z]:* ]] || return 1
  else
    return 1
  fi
  slug="${slug%/}"
  slug="${slug%.git}"
  kendex_github_valid_slug "$slug" || return 1

  # The canonical public GitHub endpoints already establish forge identity.
  # A Git transport wrapper can work there without supporting ssh -G.
  # OpenSSH evaluates other SSH hosts with the remote user and port.
  # Git can use a transport rewrite when OpenSSH is absent.
  # https://man.openbsd.org/ssh
  if [[ "$scheme" == ssh && ! "$host" =~ $public_ssh ]] && command -v ssh >/dev/null 2>&1; then
    # OpenSSH can expand the remote login into a local Match exec command.
    if [[ -n "$user" && ! "${user%@}" =~ ^[A-Za-z0-9_][A-Za-z0-9._-]*$ ]]; then
      printf 'origin has an unsupported SSH login for %s\n' "$host" >&2
      return 2
    fi
    rc=0
    [[ -z "$user" ]] || ssh_options+=(-l "${user%@}")
    [[ -z "$port" ]] || ssh_options+=(-p "${port#:}")
    ssh_config="$(ssh -G -T ${ssh_options[@]+"${ssh_options[@]}"} -- "$host" 2>&1)" || rc=$?
    if [[ "$rc" != 0 ]]; then
      printf 'ssh -G for %s failed (exit %s): %s\n' "$host" "$rc" "$ssh_config" >&2
      return 2
    fi
    while IFS= read -r line; do
      [[ "$line" == 'hostname '* ]] || continue
      host="${line#hostname }"
      break
    done <<<"$ssh_config"
    if [[ "$line" != 'hostname '* || -z "$host" ]]; then
      printf 'ssh -G did not return a hostname\n' >&2
      return 2
    fi
  fi
  # IP literals remain native Git destinations.
  [[ "$host" =~ $hostname && ! "$host" =~ $ipv4 ]] || return 1
  host="$(LC_ALL=C tr '[:upper:]' '[:lower:]' <<<"$host")" || return 2
  host="${host%.}"
  [[ "$host" != ssh.github.com ]] || host=github.com
  printf '%s/%s\n' "$host" "$slug"
}
