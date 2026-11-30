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

# Git treats an empty value as a reset of its own list, in config order.
# https://git-scm.com/docs/git-config/2.46.0.html#Documentation/git-config.txt-remoteltnamegturl
_kendex_github_configured_origin_urls() { # ROOT fetch|push
  local record url status="" seen=0
  local -a fetch_urls=() push_urls=()
  while IFS= read -r -d '' record; do
    case "$record" in
      0|1) status="$record"; break ;;
      remote.origin.url$'\n') fetch_urls=(); seen=1 ;;
      remote.origin.pushurl$'\n') push_urls=(); seen=1 ;;
      remote.origin.url$'\n'*) fetch_urls+=("${record#*$'\n'}"); seen=1 ;;
      remote.origin.pushurl$'\n'*) push_urls+=("${record#*$'\n'}"); seen=1 ;;
      *) return 2 ;;
    esac
  done < <(
    local status=0
    git -C "$1" config --null --get-regexp '^remote\.origin\.(url|pushurl)$' 2>/dev/null || status=$?
    printf '%s\0' "$status"
  )
  [[ "$status" == 0 || ( "$status" == 1 && "$seen" == 0 ) ]] || return 2
  if [[ "$2" == push && -n "${push_urls[0]+x}" ]]; then
    fetch_urls=("${push_urls[@]}")
  fi
  for url in ${fetch_urls[@]+"${fetch_urls[@]}"}; do
    # A NUL record can hold a newline, but the effective URL query is line based.
    [[ "$url" != *$'\n'* ]] || return 2
    printf '%s\n' "$url"
  done
}

# Identity for confined worktree API reads. Preserve the forge through a
# native mirror and recognize GitHub through an effective alias. Fetch and
# push each supply their own effective URLs; the dispatchers still judge
# the transport for the operation they actually execute.
# 0 prints github.com/OWNER/NAME, 1 is native or absent, 2 refuses the read.
kendex_github_lane_origin() { # FETCH_ROOT [PUSH_ROOT]
  local fetch_root="$1" push_root="${2:-$1}" root operation source urls configured effective
  local status=0 missing=0 identity="" key="" candidate normalized url
  local -a args
  for operation in fetch push; do
    root="$fetch_root"
    args=(remote get-url --all)
    if [[ "$operation" == push ]]; then
      root="$push_root"
      args+=(--push)
    fi
    if ! configured="$(_kendex_github_configured_origin_urls "$root" "$operation")"; then
      echo 'github-origin: unreadable source=configured' >&2
      return 2
    fi
    status=0
    effective="$(LC_ALL=C git -C "$root" "${args[@]}" -- origin 2>&1)" || status=$?
    if [[ "$status" == 2 && -z "$configured" && "$effective" == "error: No such remote 'origin'" ]]; then
      missing=$((missing + 1))
      continue
    fi
    if [[ "$status" != 0 || -z "$effective" ]]; then
      printf 'github-origin: unreadable source=%s\n' "$operation" >&2
      return 2
    fi
    for source in configured "$operation"; do
      if [[ "$source" == configured ]]; then urls="$configured"; else urls="$effective"; fi
      while IFS= read -r url; do
        status=0
        candidate="$(kendex_github_url_candidate "$url" 2>/dev/null)" || status=$?
        case "$status" in
          0) ;;
          1) continue ;;
          *) printf 'github-origin: unreadable source=%s\n' "$source" >&2; return 2 ;;
        esac
        if [[ "${candidate%%/*}" != github.com ]]; then
          if kendex_github_cloud_host "${candidate%%/*}"; then
            echo 'github-origin: unsupported-app-host' >&2
            return 2
          fi
          continue
        fi
        normalized="$(LC_ALL=C tr '[:upper:]' '[:lower:]' <<<"$candidate")" || return 2
        if [[ -z "$identity" ]]; then
          identity="$candidate" key="$normalized"
        elif [[ "$normalized" != "$key" ]]; then
          echo 'github-origin: ambiguous' >&2
          return 2
        fi
      done <<<"$urls"
    done
  done
  if [[ "$missing" == 1 ]]; then
    echo 'github-origin: unreadable source=effective' >&2
    return 2
  fi
  [[ -n "$identity" ]] || return 1
  printf '%s\n' "$identity"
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
