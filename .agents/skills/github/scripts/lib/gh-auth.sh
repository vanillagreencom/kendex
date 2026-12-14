#!/usr/bin/env bash
# Shared GitHub auth helpers for kendex skill scripts.
#
# Source this file; do not execute it directly.

kendex_github_is_resolved_token() {
  local token="${1:-}"
  [[ -n "$token" && "$token" != op://* ]] || return 1
  if [[ "$token" =~ ^gh[pours]_ ]] || [[ "$token" =~ ^github_pat_ ]]; then
    return 0
  fi
  # Any other value, such as a sandbox placeholder a proxy swaps for the real
  # token at egress, counts only when it authenticates. The validation records
  # an accepted value, so a later probe of it asks gh nothing; a refused one is
  # kept for this shell alone, so a second name holding it asks nothing either.
  # The prefix lasts for the call, and gh prefers GH_TOKEN.
  [[ "${_KENDEX_GITHUB_REFUSED_TOKEN:-}" != "$token" ]] || return 1
  if GH_TOKEN="$token" kendex_github_token_auth_status; then
    return 0
  fi
  _KENDEX_GITHUB_REFUSED_TOKEN="$token"
  return 1
}
# Never inherited: these records describe probes this shell ran.
unset _KENDEX_GITHUB_REFUSED_TOKEN KENDEX_GITHUB_TOKEN_AUTH_FAILURE KENDEX_GITHUB_KEYRING_STATE
unset _KENDEX_GITHUB_VALIDATED_HOST
unset _KENDEX_GITHUB_SERVICE_FAILURE

_GH_AUTH_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=bounded.sh
source "$_GH_AUTH_LIB_DIR/bounded.sh"
unset _GH_AUTH_LIB_DIR

kendex_github_lane_auth() {
  # Only the trusted worker launcher sets ORCH_LANE_GH_MODE. A stray worker
  # value in a member environment routes its push through the worker dispatcher.
  [[ "${ORCH_LANE_GH_MODE:-}" == worker ]]
}

kendex_github_lane_refuse() {
  printf 'github-lane-auth: refused=%s\n' "$1" >&2
  return 1
}

# The installation token form Fleet writes to a lane's token file.
_kendex_github_installation_token() {
  [[ "$1" =~ ^ghs_[a-zA-Z0-9_.=-]+$ ]]
}

kendex_github_lane_token() (
  set +x
  local file="${ORCH_LANE_GH_TOKEN_FILE:-}" token=""
  [[ "$file" == /* ]] || { kendex_github_lane_refuse token-path-missing; return; }
  [[ -f "$file" && ! -L "$file" && -r "$file" ]] || { kendex_github_lane_refuse token-unreadable; return; }
  # A successful read finds a NUL. At EOF read retains all bytes, including
  # an optional terminating LF, so malformed records cannot be truncated.
  if { IFS= read -r -d '' token <"$file"; } 2>/dev/null || ! _kendex_github_installation_token "${token%$'\n'}"; then
    kendex_github_lane_refuse expected-installation-token
    return
  fi
  printf '%s\n' "${token%$'\n'}"
)

# A confined local lane keeps the token its launch read in GH_TOKEN, and
# ORCH_LANE_GH_TOKEN_FILE names the file Fleet's renewer replaces. Every
# kendex GitHub command sources this file before it starts gh, Git or the
# bounded runner, so the file's current token here reaches each of them and
# every child they start. A command that outlives a renewal keeps the token
# it read. An unset or unreadable file keeps the launch token and its
# existing diagnostics. A caller that unset GH_TOKEN, as the keyring fallback
# does, gets none back, and the selection the router exports stands for the
# commands it starts. The hosted worker's dispatcher reads the file itself.
_kendex_github_refresh_lane_token() {
  local token
  [[ -n "${ORCH_LANE_GH_TOKEN_FILE:-}" && -z "${KENDEX_GITHUB_SELECTED_TOKEN_SOURCE:-}" ]] &&
    _kendex_github_installation_token "${GH_TOKEN:-}" && ! kendex_github_lane_auth || return 0
  token="$(kendex_github_lane_token 2>/dev/null)" || return 0
  export GH_TOKEN="$token"
}
_kendex_github_refresh_lane_token

kendex_github_lane_git_program() {
  local program="${ORCH_LANE_GIT_DISPATCHER:-}"
  [[ "$program" == /* && -x "$program" ]] || { kendex_github_lane_refuse git-dispatcher-unavailable; return; }
  printf '%s\n' "$program"
}

kendex_github_lane_gh_program() {
  local program="${ORCH_LANE_GH_DISPATCHER:-}" selected
  selected="$(type -P gh)" || selected=""
  [[ "$program" == /* && -x "$program" && "$selected" -ef "$program" ]] ||
    { kendex_github_lane_refuse gh-dispatcher-unavailable; return; }
  printf '%s\n' "$program"
}

kendex_github_lane_clear_auth() {
  unset GH_TOKEN GITHUB_TOKEN GH_BOT_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN
  unset KENDEX_GITHUB_VALIDATED_TOKEN KENDEX_GITHUB_SELECTED_TOKEN_SOURCE GH_DEBUG DEBUG
}

kendex_github_lane_clear_proxy() {
  unset HTTP_PROXY HTTPS_PROXY ALL_PROXY NO_PROXY http_proxy https_proxy all_proxy no_proxy
}

kendex_github_lane_probe() {
  local status=0 program
  program="$(kendex_github_lane_gh_program)" || return
  _kendex_github_api_probe "$1" "$2" "$3" installation/repositories '.total_count' "$program" || status=$?
  if [[ "$status" -ne 0 ]]; then
    _kendex_github_record_auth_failure ORCH_LANE_GH_TOKEN_FILE "$status" "$_KENDEX_GITHUB_API_FAILURE"
  fi
  return "$status"
}

kendex_github_has_env_token() { # [HOST]
  if [[ -n "${1:-}" ]] && ! kendex_github_cloud_host "$1"; then
    [[ -n "${GH_ENTERPRISE_TOKEN:-}${GITHUB_ENTERPRISE_TOKEN:-}" ]]
    return
  fi
  [[ -n "${GH_TOKEN:-}${GITHUB_TOKEN:-}" ]]
}

# The one validation of the env token, behind both status checks. gh runs in
# this shell, so the bounded runner's signal forwarding reaches it. A GitHub
# App installation token has no user, so `gh api user` answers it 403 naming
# the integration. That answer alone is asked again of the installation's own
# endpoint; every other failure, a timeout included, keeps its status.
#
# An accepted value is exported as KENDEX_GITHUB_VALIDATED_TOKEN, so a later
# check of that same value, in this shell or in the command script the
# github.sh router execs, asks gh nothing. Any other value, a refused one
# included, is asked again.
#
# A failed check leaves its record (_kendex_github_record_auth_failure). The
# source is the router's exported selection, since once the router copies a
# selection into GH_TOKEN that name no longer says where the value came from.
# With no selection, it is the variable gh prefers for the selected host.
_kendex_github_validate_token() { # SECONDS STDOUT_FILE STDERR_FILE [HOST]
  local auth_timeout="$1" stdout_file="$2" stderr_file="$3" status=0 detail=""
  local hostname="${4:-}"
  local token="${GH_TOKEN:-${GITHUB_TOKEN:-}}" source=GITHUB_TOKEN
  if [[ -n "$hostname" ]] && ! kendex_github_cloud_host "$hostname"; then
    token="${GH_ENTERPRISE_TOKEN:-${GITHUB_ENTERPRISE_TOKEN:-}}"
    source=GITHUB_ENTERPRISE_TOKEN
    [[ -z "${GH_ENTERPRISE_TOKEN:-}" ]] || source=GH_ENTERPRISE_TOKEN
  else
    [[ -z "${GH_TOKEN:-}" ]] || source=GH_TOKEN
  fi
  if [[ -n "$token" && "$token" == "${KENDEX_GITHUB_VALIDATED_TOKEN:-}" &&
    "$hostname" == "${_KENDEX_GITHUB_VALIDATED_HOST:-}" ]]; then
    return 0
  fi
  _kendex_github_api_probe "$auth_timeout" "$stdout_file" "$stderr_file" user '.login' gh "$hostname" || status=$?
  if [[ "$status" -ne 0 ]] && detail="$(<"$stderr_file")" && _kendex_github_is_integration_refusal "$detail"; then
    status=0
    _kendex_github_api_probe "$auth_timeout" "$stdout_file" "$stderr_file" installation/repositories '.total_count' gh "$hostname" || status=$?
  fi
  if [[ "$status" -ne 0 ]]; then
    _kendex_github_record_auth_failure "${KENDEX_GITHUB_SELECTED_TOKEN_SOURCE:-$source}" "$status" "$_KENDEX_GITHUB_API_FAILURE"
    return "$status"
  fi
  _KENDEX_GITHUB_VALIDATED_HOST="$hostname"
  export KENDEX_GITHUB_VALIDATED_TOKEN="$token"
}

_kendex_github_keep_service_failure() { # CATEGORY
  case "$1" in
    server_failure | timeout) : "${_KENDEX_GITHUB_SERVICE_FAILURE:=$1}" ;;
  esac
}

# The record of the last failed credential check in this shell, for the
# person who repairs the credential: KENDEX_GITHUB_AUTH_SOURCE is the source
# tried (GH_TOKEN, GITHUB_TOKEN, GH_BOT_TOKEN or keyring) and
# KENDEX_GITHUB_AUTH_FAILURE its category (rejected_credential,
# permission_refusal, server_failure, timeout or unknown). Neither holds the
# token or gh's output. 124 is the bounded runner's kill at the deadline;
# any other failure takes CATEGORY. pr-view reports both.
_kendex_github_record_auth_failure() { # SOURCE STATUS CATEGORY
  local failure="$3"
  # Keep the existing auth error categories read by the GitHub commands.
  [[ "$failure" != rate_limited ]] || failure=unknown
  [[ "$2" -ne 124 ]] || failure=timeout
  _kendex_github_keep_service_failure "$failure"
  KENDEX_GITHUB_AUTH_SOURCE="$1"
  KENDEX_GITHUB_AUTH_FAILURE="$failure"
  [[ "$1" == keyring ]] || KENDEX_GITHUB_TOKEN_AUTH_FAILURE="$failure"
}

# Run `gh api ENDPOINT --jq QUERY` under the bound with --include, which gh's
# manual documents as printing the response's status line and headers ahead
# of the body; the stderr gh prints for a failed call is not documented.
# STDOUT_FILE takes the body alone, the bytes gh prints without --include
# (measured on gh 2.102.0), so a caller's detail is unchanged.
#
# _KENDEX_GITHUB_API_FAILURE takes the category of the status: 401
# rejected_credential, 403 permission_refusal, 5xx server_failure, anything
# else, no status line included, unknown. A throttle has its own category
# because it does not judge the credential. GitHub's rate-limit documentation
# marks the primary limit by `x-ratelimit-remaining: 0`, and a secondary limit
# by a `retry-after` header when present, else by an error message naming it.
_kendex_github_api_probe() { # SECONDS STDOUT_FILE STDERR_FILE ENDPOINT QUERY [CLIENT [HOST]]
  local raw status=0 line head_bytes=0 code="" limited=0
  local -a host_args=()
  [[ -z "${7:-}" ]] || host_args=(--hostname "$7")
  _KENDEX_GITHUB_API_FAILURE=unknown
  _KENDEX_GITHUB_API_HTTP_STATUS=""
  raw="$(mktemp)" || return 1
  kendex_github_run_bounded_capture "$1" "$raw" "$3" "${6:-gh}" api "$4" --include --jq "$5" ${host_args[@]+"${host_args[@]}"} || status=$?
  # ${#line} counts bytes for the body's offset only in the C locale; set
  # after gh runs, so gh keeps the caller's locale.
  local LC_ALL=C
  {
    if IFS= read -r line && [[ "$line" =~ ^HTTP/[0-9.]+\ ([0-9][0-9][0-9]) ]]; then
      code="${BASH_REMATCH[1]}"
      head_bytes=$((${#line} + 1))
      while IFS= read -r line; do
        head_bytes=$((head_bytes + ${#line} + 1))
        line="${line%$'\r'}"
        [[ -n "$line" ]] || break
        case "$line" in
          [Rr][Ee][Tt][Rr][Yy]-[Aa][Ff][Tt][Ee][Rr]:*) limited=1 ;;
          [Xx]-[Rr][Aa][Tt][Ee][Ll][Ii][Mm][Ii][Tt]-[Rr][Ee][Mm][Aa][Ii][Nn][Ii][Nn][Gg]:\ 0) limited=1 ;;
        esac
      done
    fi
  } <"$raw"
  if ! tail -c "+$((head_bytes + 1))" "$raw" >"$2"; then
    [[ "$status" -ne 0 ]] || status=1
  fi
  if [[ "$code" == 403 && "$limited" -eq 0 ]] && grep -qi 'secondary rate limit' "$raw"; then
    limited=1
  fi
  rm -f -- "$raw"
  _KENDEX_GITHUB_API_HTTP_STATUS="$code"
  case "$code" in
    401) _KENDEX_GITHUB_API_FAILURE=rejected_credential ;;
    403)
      if [[ "$limited" -eq 1 ]]; then
        _KENDEX_GITHUB_API_FAILURE=rate_limited
      else
        _KENDEX_GITHUB_API_FAILURE=permission_refusal
      fi ;;
    429) _KENDEX_GITHUB_API_FAILURE=rate_limited ;;
    5[0-9][0-9]) _KENDEX_GITHUB_API_FAILURE=server_failure ;;
  esac
  [[ "$status" != 124 ]] || _KENDEX_GITHUB_API_FAILURE=timeout
  return "$status"
}

# orch's protected launcher consumes this record and compares the assignment.
# Project no response text besides the typed fields in a successful list.
kendex_github_lane_probe_record() ( # DISPATCHER
  local scratch category=probe_unavailable diagnostic
  if scratch="$(mktemp -d)"; then
    trap 'rm -rf -- "$scratch"' EXIT
    # Launch probes can run before the lane has any owned config backing.
    if ! command -v jq >/dev/null || ! mkdir "$scratch/config"; then
      printf '{"status":"probe_unavailable"}\n'
      return 1
    fi
    export ORCH_LANE_GH_CONFIG_DIR="$scratch/config"
    if _kendex_github_api_probe 10 "$scratch/body" "$scratch/diagnostic" 'installation/repositories?per_page=2' '.' "$1"; then
      if [[ "$_KENDEX_GITHUB_API_HTTP_STATUS" == 200 ]] && jq -ecs '
        select(length == 1) | .[0]
        | select((.total_count | type) == "number" and (.repositories | type) == "array")
        | select(.total_count >= 0 and .total_count == (.total_count | floor))
        | {status:"ok", total_count, repositories: [.repositories[].full_name]}
        | select(all(.repositories[]; type == "string" and test("^[A-Za-z0-9-]+/[A-Za-z0-9._-]+$")))
      ' "$scratch/body" 2>/dev/null; then
        return 0
      fi
      category=malformed_response
    else
      category="$_KENDEX_GITHUB_API_FAILURE"
      if [[ "$category" == unknown && -z "$_KENDEX_GITHUB_API_HTTP_STATUS" && -f "$scratch/diagnostic" ]]; then
        diagnostic="$(<"$scratch/diagnostic")"
        case "$diagnostic" in
          'github-lane-auth: refused=token-path-missing'|'github-lane-auth: refused=token-unreadable') category=token_unreadable ;;
          'github-lane-auth: refused=expected-installation-token') category=malformed_token ;;
          'github-lane-auth: refused='*) category=probe_unavailable ;;
          *) category=transport_failure ;;
        esac
      fi
    fi
  fi
  printf '{"status":"%s"}\n' "$category"
  return 1
)

# gh's answer to an installation token on an endpoint only a user reaches.
_kendex_github_is_integration_refusal() { # GH_OUTPUT
  [[ "$1" == *"HTTP 403"* && "$1" == *"Resource not accessible by integration"* ]]
}

# Print who TOKEN acts as, for a person reading the log: its `gh api user`
# login, "GitHub App installation" for an installation token, or "unverified"
# when the lookup fails any other way, a timeout included.
kendex_github_token_identity() { # TOKEN
  local output="" status=0
  output="$(GH_TOKEN="$1" kendex_github_run_bounded "${KENDEX_GITHUB_AUTH_TIMEOUT:-10}" gh api user --jq '.login' 2>&1)" || status=$?
  if [[ "$status" -eq 0 && -n "$output" ]]; then
    printf '%s' "$output"
  elif _kendex_github_is_integration_refusal "$output"; then
    printf 'GitHub App installation'
  else
    printf 'unverified'
  fi
}

kendex_github_token_auth_status() { # [HOST]
  kendex_github_has_env_token "${1:-}" || return 1
  local stderr_file status=0
  stderr_file="$(mktemp)" || return 1
  _kendex_github_validate_token "${KENDEX_GITHUB_AUTH_TIMEOUT:-10}" /dev/null "$stderr_file" "${1:-}" || status=$?
  rm -f -- "$stderr_file"
  return "$status"
}

kendex_github_token_auth_status_capture() {
  local auth_timeout="$1"
  local stdout_file="$2"
  local stderr_file="$3"

  kendex_github_has_env_token || return 1
  _kendex_github_validate_token "$auth_timeout" "$stdout_file" "$stderr_file"
}

kendex_github_auth_status() {
  local auth_timeout="${KENDEX_GITHUB_AUTH_TIMEOUT:-10}"

  if kendex_github_lane_auth; then
    local program
    program="$(kendex_github_lane_gh_program)" || return
    kendex_github_run_bounded "$auth_timeout" "$program" api installation/repositories --silent
    return
  fi

  if kendex_github_has_env_token; then
    kendex_github_token_auth_status
    return $?
  fi

  kendex_github_run_bounded "$auth_timeout" gh auth status >/dev/null
}

kendex_github_auth_status_capture() {
  local auth_timeout="$1"
  local stdout_file="$2"
  local stderr_file="$3"

  if kendex_github_lane_auth; then
    kendex_github_lane_probe "$auth_timeout" "$stdout_file" "$stderr_file"
    return
  fi

  if kendex_github_has_env_token; then
    kendex_github_token_auth_status_capture "$auth_timeout" "$stdout_file" "$stderr_file"
    return $?
  fi

  # gh auth status documents its exit status, and its `--json hosts` output a
  # state and a message per account, but no HTTP status. So a keyring record
  # names a timeout and leaves every other cause unknown.
  kendex_github_run_bounded_capture "$auth_timeout" "$stdout_file" "$stderr_file" gh auth status || {
    local status=$?
    _kendex_github_record_auth_failure keyring "$status" unknown
    return "$status"
  }
}

kendex_github_keyring_auth_status() { # [HOST]
  if kendex_github_lane_auth; then
    kendex_github_auth_status
    return
  fi
  local auth_timeout="${KENDEX_GITHUB_AUTH_TIMEOUT:-10}" output="" status=0 hostname="${1:-}"
  if [[ -n "$hostname" ]]; then
    # gh api uses the host's active login. gh auth status can also fail
    # for an inactive account, even when limited to one hostname.
    GH_TOKEN='' GITHUB_TOKEN='' GH_ENTERPRISE_TOKEN='' GITHUB_ENTERPRISE_TOKEN='' \
      _kendex_github_api_probe "$auth_timeout" /dev/null /dev/null user '.login' gh "$hostname" || status=$?
    [[ "$status" -ne 0 ]] || return 0
    _kendex_github_record_auth_failure keyring "$status" "$_KENDEX_GITHUB_API_FAILURE"
    KENDEX_GITHUB_KEYRING_STATE="$KENDEX_GITHUB_AUTH_FAILURE"
    [[ "$status" -ne 4 ]] || KENDEX_GITHUB_KEYRING_STATE=no_login
    return "$status"
  fi
  output="$(kendex_github_run_bounded "$auth_timeout" env -u GH_TOKEN -u GITHUB_TOKEN gh auth status 2>&1)" || status=$?
  [[ "$status" -ne 0 ]] || return 0
  _kendex_github_record_auth_failure keyring "$status" unknown
  # gh auth status has no HTTP response. Its CLI diagnostics distinguish a
  # missing sign-in from a stored token gh calls invalid, without exposing it.
  KENDEX_GITHUB_KEYRING_STATE=unknown
  if [[ "$status" -eq 124 ]]; then
    KENDEX_GITHUB_KEYRING_STATE=timeout
  else
    case "$output" in
      *"not logged into any"*) KENDEX_GITHUB_KEYRING_STATE=no_login ;;
      *" is invalid."*) KENDEX_GITHUB_KEYRING_STATE=invalid_token ;;
    esac
  fi
  return "$status"
}

kendex_github_resolve_op_reference_to_var() {
  local ref="${1:?kendex_github_resolve_op_reference: ref required}"
  local label="${2:-GitHub token}"
  local out_var="${3:?kendex_github_resolve_op_reference: output var required}"
  local op_timeout="${KENDEX_GITHUB_OP_TIMEOUT:-10}"
  local op_output="" op_status=0

  if ! command -v op >/dev/null 2>&1; then
    export KENDEX_GITHUB_TOKEN_ERROR_TYPE="token_resolution_unavailable"
    export KENDEX_GITHUB_TOKEN_ERROR="${label} is a 1Password reference but 'op' CLI is not available"
    return 1
  fi

  # Asked of the runner's own reader before anything runs: the runner hands
  # back the wrapped command's status unchanged, so an op exiting 125 under a
  # good bound is indistinguishable from a bound it could not read. Nothing is
  # invoked here, so this is a resolution never attempted, and it carries its
  # own status because token_resolution_unavailable means op is absent and
  # github-api.sh branches on that to say install it. Three call sites read it:
  # two here, both dropping the token silently, and github-api.sh.
  if ! kendex_github_bound_ticks "$op_timeout" >/dev/null; then
    echo "Warning: KENDEX_GITHUB_OP_TIMEOUT is '${op_timeout}', not a number of seconds to one decimal place; ${label} was never resolved." >&2
    export KENDEX_GITHUB_TOKEN_ERROR_TYPE="token_resolution_bad_timeout"
    export KENDEX_GITHUB_TOKEN_ERROR="KENDEX_GITHUB_OP_TIMEOUT is '${op_timeout}', not a number of seconds to one decimal place, so ${label} was never resolved"
    return 1
  fi

  op_output=$(kendex_github_run_bounded "$op_timeout" op read "$ref" 2>&1) || op_status=$?

  if [[ "$op_status" -eq 0 && -n "$op_output" ]]; then
    printf -v "$out_var" '%s' "$op_output"
    return 0
  fi

  case "$op_status" in
    124)
      export KENDEX_GITHUB_TOKEN_ERROR_TYPE="token_resolution_timeout"
      export KENDEX_GITHUB_TOKEN_ERROR="Timed out resolving ${label} 1Password reference after ${op_timeout}s"
      ;;
    *)
      export KENDEX_GITHUB_TOKEN_ERROR_TYPE="token_resolution_failed"
      export KENDEX_GITHUB_TOKEN_ERROR="Failed to resolve ${label} 1Password reference"
      ;;
  esac
  if [[ -n "$op_output" ]]; then
    # Clipped in-shell, and clipped BEFORE flattening: `| head -c 500`
    # SIGPIPEs `printf` past the pipe buffer, and pipefail turns that into a
    # 141 the sourcing caller's errexit acts on — this file sets no mode of
    # its own. Clipping first also keeps the quadratic `${var//…}` over 500
    # characters rather than the whole output; newline for space is one
    # character for one, so the order does not change the text.
    local detail="${op_output:0:500}"
    export KENDEX_GITHUB_TOKEN_ERROR_DETAIL="${detail//$'\n'/ }"
  fi
  return 1
}

kendex_github_sanitize_gh_env() { # [HOST]
  if kendex_github_lane_auth; then
    kendex_github_lane_clear_auth
    kendex_github_lane_gh_program >/dev/null
    return
  fi
  command -v gh >/dev/null 2>&1 || return 0
  local hostname="${1:-}" auth_status=0 names=GH_TOKEN/GITHUB_TOKEN
  kendex_github_has_env_token "$hostname" || return 0
  if [[ -n "$hostname" ]] && ! kendex_github_cloud_host "$hostname"; then
    names=GH_ENTERPRISE_TOKEN/GITHUB_ENTERPRISE_TOKEN
  fi
  # A bound the runner cannot read means gh is never asked, and the check then
  # says nothing about the token. Asked of the reader here, not inferred from
  # a 125, which is the wrapped command's own status just as often.
  #
  # It reports and leaves the trust decision where it was: a diagnostic, not a
  # fail-closed control. The keyring probe below runs under the same unreadable
  # bound and could not have succeeded, and refusing outright would break all
  # 24 subcommands on a typo. What it adds is which setting went unchecked.
  if ! kendex_github_bound_ticks "${KENDEX_GITHUB_AUTH_TIMEOUT:-10}" >/dev/null; then
    echo "Warning: KENDEX_GITHUB_AUTH_TIMEOUT is '${KENDEX_GITHUB_AUTH_TIMEOUT:-10}', not a number of seconds to one decimal place; $names went unchecked." >&2
    return 0
  fi
  if kendex_github_token_auth_status "$hostname"; then
    return 0
  else
    auth_status=$?
  fi
  # 124 is gh invoked and killed at the deadline: nothing against the token.
  [[ "$auth_status" -eq 124 ]] && return 0
  if [[ "${KENDEX_GITHUB_SELECTED_TOKEN_SOURCE:-}" == "GH_BOT_TOKEN" ]]; then
    return 0
  fi
  if kendex_github_keyring_auth_status "$hostname"; then
    echo "Warning: $names failed gh auth; unsetting them and using gh keyring auth." >&2
    unset GH_TOKEN GITHUB_TOKEN
    [[ -z "$hostname" ]] || unset GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN
    export KENDEX_GITHUB_AUTH_FALLBACK="keyring"
  fi
  return 0
}

# Set OUT_VAR to the name of the variable MODE's ladder selects: the first
# holding a resolved token, else the first holding a 1Password reference. It
# assigns rather than prints, so its probe runs in the caller's shell and the
# validation that probe records outlives the call. OUT_VAR stays as it was
# when nothing is selected, and never takes a name starting `_select_`.
kendex_github_select_auth_token_source() { # MODE OUT_VAR
  local _select_mode="${1:-default}"
  local _select_out="${2:?kendex_github_select_auth_token_source: output var required}"
  local -a _select_order
  local _select_var _select_token

  if kendex_github_lane_auth; then
    return 1
  fi

  case "$_select_mode" in
    bot) _select_order=(GH_BOT_TOKEN GH_TOKEN GITHUB_TOKEN) ;;
    bot-only) _select_order=(GH_BOT_TOKEN) ;;
    router) _select_order=(GH_TOKEN GH_BOT_TOKEN GITHUB_TOKEN) ;;
    user) _select_order=(GH_TOKEN GITHUB_TOKEN) ;;
    *) _select_order=(GH_TOKEN GITHUB_TOKEN GH_BOT_TOKEN) ;;
  esac

  for _select_var in "${_select_order[@]}"; do
    _select_token="${!_select_var:-}"
    if KENDEX_GITHUB_SELECTED_TOKEN_SOURCE="$_select_var" kendex_github_is_resolved_token "$_select_token"; then
      printf -v "$_select_out" '%s' "$_select_var"
      return 0
    fi
  done

  for _select_var in "${_select_order[@]}"; do
    _select_token="${!_select_var:-}"
    if [[ "$_select_token" == op://* ]]; then
      printf -v "$_select_out" '%s' "$_select_var"
      return 0
    fi
  done

  return 1
}

kendex_github_apply_selected_auth_token() {
  local token="" selected_var="" resolved=""

  unset KENDEX_GITHUB_SELECTED_TOKEN_SOURCE
  kendex_github_select_auth_token_source "${1:-default}" selected_var || return 1
  token="${!selected_var}"

  if [[ "$token" == op://* ]]; then
    if ! kendex_github_resolve_op_reference_to_var "$token" "GitHub token" resolved; then
      unset GH_TOKEN GITHUB_TOKEN
      return 1
    fi
    token="$resolved"
  fi

  if kendex_github_is_resolved_token "$token"; then
    export GH_TOKEN="$token"
    unset GITHUB_TOKEN
    export KENDEX_GITHUB_SELECTED_TOKEN_SOURCE="$selected_var"
    return 0
  fi

  return 1
}

kendex_github_load_project_env_preserving_caller() {
  local project_root="$1"
  [[ -n "$project_root" ]] || return 0
  if kendex_github_lane_auth; then
    kendex_github_lane_clear_auth
    return
  fi

  local caller_gh_token_set="${GH_TOKEN+x}"
  local caller_gh_token="${GH_TOKEN:-}"
  local caller_github_token_set="${GITHUB_TOKEN+x}"
  local caller_github_token="${GITHUB_TOKEN:-}"
  local caller_gh_bot_token_set="${GH_BOT_TOKEN+x}"
  local caller_gh_bot_token="${GH_BOT_TOKEN:-}"
  local lib_dir

  lib_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
  # shellcheck source=kendex-env.sh
  source "$lib_dir/kendex-env.sh"
  # shellcheck source=settings-names.sh
  source "$lib_dir/settings-names.sh"
  local load_status=0
  kendex_load_project_env "$project_root" -- "${github_settings_names[@]}" || load_status=$?
  if [[ "$load_status" -ne 0 ]]; then
    # A FAILED load supplies no token: the loader stops before .env.local,
    # so a value exported ahead of the bad line would beat the personal
    # override that outranks it. Its ::error stays on stderr; caller-held
    # values come back below.
    unset GH_TOKEN GITHUB_TOKEN GH_BOT_TOKEN
  fi

  if [[ -n "$caller_gh_token_set" ]]; then
    export GH_TOKEN="$caller_gh_token"
  fi
  if [[ -n "$caller_github_token_set" ]]; then
    export GITHUB_TOKEN="$caller_github_token"
  fi
  if [[ -n "$caller_gh_bot_token_set" ]]; then
    export GH_BOT_TOKEN="$caller_gh_bot_token"
  fi
  return "$load_status"
}

# Load MODE's token from the caller's environment, else the project's env
# files. With OUT_VAR, assign it in this shell so the caller also keeps the
# probe records. Without OUT_VAR, print it. On failure return 1 and retain
# the load or authentication failure.
kendex_github_load_token() { # PROJECT [MODE [OUT_VAR]]
  local project_root="${1:?kendex_github_load_token: project_root required}"
  local mode="${2:-default}"
  local token=""
  local resolved=""
  local selected=""
  local load_status=0

  unset KENDEX_GITHUB_TOKEN_LOAD_FAILURE KENDEX_GITHUB_TOKEN_AUTH_FAILURE
  if kendex_github_select_auth_token_source "$mode" selected; then
    token="${!selected}"
  fi
  if [[ -z "$token" || "$token" == op://* ]]; then
    token=$(
      set +u
      local lib_dir
      lib_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
      # shellcheck source=kendex-env.sh
      # || true keeps token absence best-effort, but stderr stays open: the
      # loader can refuse a malformed settings file, and discarding its
      # ::error leaves a bare no-token failure blaming auth for a settings
      # defect. A FAILED load emits NO token (exit the subshell empty): a
      # value exported ahead of the bad line would beat the .env.local
      # override the ladder promises wins.
      source "$lib_dir/kendex-env.sh" >/dev/null || true
      kendex_load_project_env "$project_root" -- GH_TOKEN GH_BOT_TOKEN GITHUB_TOKEN >/dev/null || exit 3
      if kendex_github_select_auth_token_source "$mode" selected; then
        printf 'service=%s\n%s' "${_KENDEX_GITHUB_SERVICE_FAILURE:-}" "${!selected}"
        exit 0
      fi
      printf 'service=%s\n%s' "${_KENDEX_GITHUB_SERVICE_FAILURE:-}" "${KENDEX_GITHUB_TOKEN_AUTH_FAILURE:-}"
      exit 1
    ) || load_status=$?
    if [[ "$token" == service=* ]]; then
      local service="${token#service=}"
      _kendex_github_keep_service_failure "${service%%$'\n'*}"
      # Command substitution drops the separator when there is no value.
      token=""
      [[ "$service" != *$'\n'* ]] || token="${service#*$'\n'}"
    fi
    if [[ "$load_status" -ne 0 ]]; then
      if [[ "$load_status" -eq 1 && -n "$token" ]]; then
        KENDEX_GITHUB_TOKEN_AUTH_FAILURE="$token"
      fi
      token=""
    fi
  fi

  if [[ -z "$token" ]]; then
    if [[ "$load_status" -eq 3 ]]; then
      KENDEX_GITHUB_TOKEN_LOAD_FAILURE=unreadable
    else
      [[ -n "${KENDEX_GITHUB_TOKEN_AUTH_FAILURE:-}" ]] || KENDEX_GITHUB_TOKEN_LOAD_FAILURE=absent
    fi
    return 1
  fi
  if [[ "$token" == op://* ]]; then
    if kendex_github_resolve_op_reference_to_var "$token" "GitHub token" resolved; then
      token="$resolved"
    else
      KENDEX_GITHUB_TOKEN_LOAD_FAILURE=unreadable
      return 1
    fi
    # Select already checked any value it returned; only a resolved one is new.
    if ! kendex_github_is_resolved_token "$token"; then
      [[ -n "${KENDEX_GITHUB_TOKEN_AUTH_FAILURE:-}" ]] || KENDEX_GITHUB_TOKEN_LOAD_FAILURE=unreadable
      return 1
    fi
  fi

  if [[ -n "${3:-}" ]]; then
    printf -v "$3" '%s' "$token"
  else
    printf '%s' "$token"
  fi
}

kendex_github_git_url_is_github_ssh() {
  local url="${1:-}"
  case "$url" in
    git@github.com:*|git@github-*:*)
      return 0
      ;;
    ssh://git@github.com/*|ssh://git@github.com:*/*|ssh://git@github-*/*|ssh://git@github-*:*)
      return 0
      ;;
  esac
  return 1
}

# The URL form gh and actions/checkout write for an HTTPS clone.
kendex_github_git_url_is_github_https() {
  case "${1:-}" in
    https://github.com/*)
      return 0
      ;;
  esac
  return 1
}

kendex_github_git_args_have_url_matching() { # PREDICATE ARGS...
  local predicate="$1" arg
  shift
  for arg in "$@"; do
    if "$predicate" "$arg"; then
      return 0
    fi
  done
  return 1
}

kendex_github_git_work_dir_from_args() {
  local cwd="$PWD"
  local value

  while [[ $# -gt 0 ]]; do
    case "$1" in
      -C)
        shift
        [[ $# -gt 0 ]] || break
        value="$1"
        if [[ "$value" == /* ]]; then
          cwd="$value"
        else
          cwd="$cwd/$value"
        fi
        shift
        ;;
      -C*)
        value="${1#-C}"
        if [[ "$value" == /* ]]; then
          cwd="$value"
        else
          cwd="$cwd/$value"
        fi
        shift
        ;;
      -c|--git-dir|--work-tree|--namespace)
        shift
        [[ $# -gt 0 ]] || break
        shift
        ;;
      --)
        shift
        break
        ;;
      -*)
        shift
        ;;
      *)
        break
        ;;
    esac
  done

  printf '%s\n' "$cwd"
}

kendex_github_git_repo_has_remote_matching() { # REPO PREDICATE
  local repo="${1:-.}" predicate="$2"
  local remotes remote url

  git -C "$repo" rev-parse --git-dir >/dev/null 2>&1 || return 1
  remotes="$(git -C "$repo" remote 2>/dev/null || true)"
  [[ -n "$remotes" ]] || return 1

  while IFS= read -r remote; do
    [[ -n "$remote" ]] || continue

    while IFS= read -r url; do
      [[ -n "$url" ]] || continue
      if "$predicate" "$url"; then
        return 0
      fi
    done < <(git -C "$repo" remote get-url --all "$remote" 2>/dev/null || true)

    while IFS= read -r url; do
      [[ -n "$url" ]] || continue
      if "$predicate" "$url"; then
        return 0
      fi
    done < <(git -C "$repo" remote get-url --push --all "$remote" 2>/dev/null || true)
  done <<<"$remotes"

  return 1
}

kendex_github_git_should_use_https_fallback() {
  local mode="${KENDEX_GITHUB_GIT_HTTPS_FALLBACK:-auto}"
  local work_dir

  case "$mode" in
    never|false|off|0)
      return 1
      ;;
    always|true|on|1)
      return 0
      ;;
    auto|"")
      ;;
    *)
      echo "Warning: Unknown KENDEX_GITHUB_GIT_HTTPS_FALLBACK='$mode'; using auto." >&2
      ;;
  esac

  if kendex_github_git_args_have_url_matching kendex_github_git_url_is_github_ssh "$@"; then
    return 0
  fi

  work_dir="$(kendex_github_git_work_dir_from_args "$@")"
  kendex_github_git_repo_has_remote_matching "$work_dir" kendex_github_git_url_is_github_ssh
}

# A read-token session whose target is already HTTPS github.com. Its call
# goes through gh's helper whatever the SSH fallback mode, which governs SSH
# rewriting only.
kendex_github_git_should_use_read_token() {
  local work_dir
  [[ -n "${ORCH_GH_READ_TOKEN_FILE:-}" ]] || return 1
  if kendex_github_git_args_have_url_matching kendex_github_git_url_is_github_https "$@"; then
    return 0
  fi
  work_dir="$(kendex_github_git_work_dir_from_args "$@")"
  kendex_github_git_repo_has_remote_matching "$work_dir" kendex_github_git_url_is_github_https
}

kendex_github_git_https_auth_available() {
  command -v gh >/dev/null 2>&1 || return 1
  kendex_github_apply_selected_auth_token router >/dev/null 2>&1 || true
  kendex_github_sanitize_gh_env || true
  kendex_github_auth_status
}

kendex_github_git_collect_https_rewrites() {
  local work_dir="$1"
  shift

  printf '%s\n' 'git@github.com:'
  printf '%s\n' 'ssh://git@github.com/'
  printf '%s\n' 'ssh://git@github.com:22/'
  printf '%s\n' 'ssh://git@github.com:443/'

  local arg remote url host
  for arg in "$@"; do
    if [[ "$arg" =~ ^git@(github[^:]*): ]]; then
      printf 'git@%s:\n' "${BASH_REMATCH[1]}"
    elif [[ "$arg" =~ ^ssh://git@(github[^/:]*)(:[0-9]+)?/ ]]; then
      host="${BASH_REMATCH[1]}"
      printf 'ssh://git@%s/\n' "$host"
      printf 'ssh://git@%s:22/\n' "$host"
      printf 'ssh://git@%s:443/\n' "$host"
    fi
  done

  if git -C "$work_dir" rev-parse --git-dir >/dev/null 2>&1; then
    while IFS= read -r remote; do
      [[ -n "$remote" ]] || continue
      while IFS= read -r url; do
        [[ -n "$url" ]] || continue
        if [[ "$url" =~ ^git@(github[^:]*): ]]; then
          printf 'git@%s:\n' "${BASH_REMATCH[1]}"
        elif [[ "$url" =~ ^ssh://git@(github[^/:]*)(:[0-9]+)?/ ]]; then
          host="${BASH_REMATCH[1]}"
          printf 'ssh://git@%s/\n' "$host"
          printf 'ssh://git@%s:22/\n' "$host"
          printf 'ssh://git@%s:443/\n' "$host"
        fi
      done < <(
        {
          git -C "$work_dir" remote get-url --all "$remote" 2>/dev/null || true
          git -C "$work_dir" remote get-url --push --all "$remote" 2>/dev/null || true
        } | awk 'NF && !seen[$0]++'
      )
    done < <(git -C "$work_dir" remote 2>/dev/null || true)
  fi
}

kendex_github_git() {
  if kendex_github_lane_auth; then
    local lane_git path_git
    lane_git="$(kendex_github_lane_git_program)" || return
    if declare -F git >/dev/null; then
      # Worktree installs a deadline wrapper around the PATH executable.
      # Keep its bound only after verifying that executable is the dispatcher.
      path_git="$(type -P git)" || path_git=""
      [[ "$path_git" -ef "$lane_git" ]] || { kendex_github_lane_refuse git-dispatcher-unavailable; return; }
      git "$@"
    else
      "$lane_git" "$@"
    fi
    return
  fi
  local work_dir rewrite arg git_command="" skip_value=0 read_https=0 rewrite_ssh=0
  local -a git_args=()
  if kendex_github_git_should_use_read_token "$@"; then
    read_https=1
  fi
  # A read-token HTTPS target asks gh nothing first: fleet's gh entry
  # (/opt/fleet/lib/gh-read/gh, the FLT-1529 contract) reads the token file
  # and refuses when it cannot, so the call fails rather than fall back to
  # another credential. Nothing in this tree reads that file.
  if kendex_github_git_should_use_https_fallback "$@"; then
    if [[ "$read_https" -eq 1 ]] || kendex_github_git_https_auth_available; then
      rewrite_ssh=1
    fi
  fi
  if [[ "$rewrite_ssh" -eq 1 || "$read_https" -eq 1 ]]; then
    git_args=(-c credential.helper= -c credential.helper='!gh auth git-credential')
    for arg in "$@"; do
      if [[ "$skip_value" -eq 1 ]]; then
        skip_value=0
        continue
      fi
      case "$arg" in
        -C|-c|--git-dir|--work-tree|--namespace) skip_value=1 ;;
        -*) ;;
        *) git_command="$arg"; break ;;
      esac
    done
    if [[ "$git_command" == push ]]; then
      # Fleet owns file validation; an empty push selector must refuse there.
      # Bind only the helper child so hooks and later reads keep read access.
      git_args=(-c credential.helper= -c credential.helper='!ORCH_GH_READ_TOKEN_FILE="$ORCH_GH_PUSH_TOKEN_FILE" gh auth git-credential')
    fi
  fi
  if [[ "$rewrite_ssh" -eq 1 ]]; then
    work_dir="$(kendex_github_git_work_dir_from_args "$@")"
    while IFS= read -r rewrite; do
      [[ -n "$rewrite" ]] || continue
      git_args+=(-c "url.https://github.com/.insteadOf=$rewrite")
    done < <(kendex_github_git_collect_https_rewrites "$work_dir" "$@" | awk 'NF && !seen[$0]++')
  fi
  # Every call given the helper reaches https://github.com/, an SSH remote
  # through the rewrites. A read-token session reaches it through gh alone:
  # an inherited extraheader, such as an admin's copied Authorization header,
  # is sent ahead of any helper. An empty http.extraHeader resets git's
  # header list (git-config); at this URL scope it also outranks an inherited
  # header scoped as widely.
  if [[ "$rewrite_ssh" -eq 1 || "$read_https" -eq 1 ]]; then
    if [[ -n "${ORCH_GH_READ_TOKEN_FILE:-}" ]]; then
      git_args+=(-c http.https://github.com/.extraheader=)
    fi
    # Git tries askpass before the terminal when the helper refuses.
    GIT_ASKPASS=false GIT_TERMINAL_PROMPT=0 git "${git_args[@]}" "$@"
  else
    git "$@"
  fi
}
