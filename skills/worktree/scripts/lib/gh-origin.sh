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

# The publication route also proves the transport's effective service.
# Its SSH answer includes the peer and port the caller pins in Git.
kendex_github_url_candidate() { # URL [publication]
  local url="$1" mode="${2:-}" host="" slug="" ssh_config="" line="" rc=0
  local login="" peer_port="" proxy="" ssh_peer=""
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
  if [[ "$scheme" == ssh && ( "$mode" == publication || ! "$host" =~ $public_ssh ) ]] && command -v ssh >/dev/null 2>&1; then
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
      case "$line" in
        'hostname '*) ssh_peer="${line#hostname }" ;;
        'port '*) peer_port="${line#port }" ;;
        'user '*) login="${line#user }" ;;
        'proxycommand '*|'proxyjump '*)
          [[ "${line#* }" == none ]] || proxy=present ;;
      esac
    done <<<"$ssh_config"
    if [[ -z "$ssh_peer" ]]; then
      printf 'ssh -G did not return a hostname\n' >&2
      return 2
    fi
    host="$ssh_peer"
  fi
  # IP literals remain native Git destinations.
  [[ "$host" =~ $hostname && ! "$host" =~ $ipv4 ]] || return 1
  host="$(LC_ALL=C tr '[:upper:]' '[:lower:]' <<<"$host")" || return 2
  if [[ "$mode" == publication ]]; then
    case "$scheme" in
      https)
        [[ ( -z "$port" || "$port" == :443 ) && "$host" != ssh.github.com ]] || return 1 ;;
      ssh)
        [[ "$login" == git && -z "$proxy" ]] || return 1
        if [[ "$host" == ssh.github.com ]]; then
          [[ "$peer_port" == 443 ]] || return 1
          printf 'github.com/%s %s %s\n' "$slug" "$host" "$peer_port"
        else
          [[ "$peer_port" == 22 ]] || return 1
          printf '%s/%s %s %s\n' "$host" "$slug" "$host" "$peer_port"
        fi
        return ;;
      *) return 1 ;;
    esac
  fi
  [[ "$host" != ssh.github.com ]] || host=github.com
  printf '%s/%s\n' "$host" "$slug"
}
