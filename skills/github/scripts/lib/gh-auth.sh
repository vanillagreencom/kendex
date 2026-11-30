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

_GH_AUTH_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=bounded.sh
source "$_GH_AUTH_LIB_DIR/bounded.sh"
unset _GH_AUTH_LIB_DIR

kendex_github_lane_auth() {
  [[ "${AGENT_RUNTIME_CONFINED:-}" == 1 && "${ORCH_LANE_GH_TOKEN_FILE+x}" ]]
}

# The mount supplies these links even when a local proof clears the
# command environment. They hold paths only.
kendex_github_lane_bindings() {
  local program_dir="$1" name="$2"
  KENDEX_LANE_REAL_PROGRAM="$(readlink -- "$program_dir/$name")" &&
    [[ "$KENDEX_LANE_REAL_PROGRAM" == /* && -x "$KENDEX_LANE_REAL_PROGRAM" ]] &&
    ORCH_LANE_GH_TOKEN_FILE="$(readlink -- "$program_dir/token")" &&
    [[ "$ORCH_LANE_GH_TOKEN_FILE" == /* ]] || {
      echo 'github-lane-auth: refused=bindings-unavailable' >&2
      return 1
    }
  export AGENT_RUNTIME_CONFINED=1 ORCH_LANE_GH_TOKEN_FILE
}

kendex_github_lane_token() {
  local file="${ORCH_LANE_GH_TOKEN_FILE:-}" token
  if [[ ! -f "$file" || -L "$file" ]] || ! token="$(cat -- "$file")"; then
    echo 'github-lane-auth: refused=token-unreadable' >&2
    return 1
  fi
  if [[ ! "$token" =~ ^ghs_[^[:space:]]+$ ]]; then
    echo 'github-lane-auth: refused=expected-installation-token' >&2
    return 1
  fi
  printf '%s\n' "$token"
}

kendex_github_lane_check() {
  kendex_github_run_bounded "${KENDEX_GITHUB_AUTH_TIMEOUT:-10}"     gh api installation/repositories --hostname github.com --jq '.total_count' >/dev/null
}

kendex_github_has_env_token() {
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
# With no selection, it is the variable the check read: GH_TOKEN, which gh
# prefers, else GITHUB_TOKEN.
_kendex_github_validate_token() { # SECONDS STDOUT_FILE STDERR_FILE
  local auth_timeout="$1" stdout_file="$2" stderr_file="$3" status=0 detail=""
  local token="${GH_TOKEN:-${GITHUB_TOKEN:-}}" source=GITHUB_TOKEN
  [[ -z "${GH_TOKEN:-}" ]] || source=GH_TOKEN
  if [[ -n "$token" && "$token" == "${KENDEX_GITHUB_VALIDATED_TOKEN:-}" ]]; then
    return 0
  fi
  _kendex_github_api_probe "$auth_timeout" "$stdout_file" "$stderr_file" user '.login' || status=$?
  if [[ "$status" -ne 0 ]] && detail="$(<"$stderr_file")" && _kendex_github_is_integration_refusal "$detail"; then
    status=0
    _kendex_github_api_probe "$auth_timeout" "$stdout_file" "$stderr_file" installation/repositories '.total_count' || status=$?
  fi
  if [[ "$status" -ne 0 ]]; then
    _kendex_github_record_auth_failure "${KENDEX_GITHUB_SELECTED_TOKEN_SOURCE:-$source}" "$status" "$_KENDEX_GITHUB_API_FAILURE"
    return "$status"
  fi
  export KENDEX_GITHUB_VALIDATED_TOKEN="$token"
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
  [[ "$2" -ne 124 ]] || failure=timeout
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
# else, no status line included, unknown. A rate-limited 403 is unknown: the
# credential is valid and only throttled. GitHub's rate-limit documentation
# marks the primary limit by `x-ratelimit-remaining: 0`, and a secondary limit
# by a `retry-after` header when present, else by an error message naming it.
_kendex_github_api_probe() { # SECONDS STDOUT_FILE STDERR_FILE ENDPOINT QUERY
  local raw status=0 line head_bytes=0 code="" limited=0
  _KENDEX_GITHUB_API_FAILURE=unknown
  raw="$(mktemp)" || return 1
  kendex_github_run_bounded_capture "$1" "$raw" "$3" gh api "$4" --include --jq "$5" || status=$?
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
  case "$code" in
    401) _KENDEX_GITHUB_API_FAILURE=rejected_credential ;;
    403) [[ "$limited" -eq 1 ]] || _KENDEX_GITHUB_API_FAILURE=permission_refusal ;;
    5[0-9][0-9]) _KENDEX_GITHUB_API_FAILURE=server_failure ;;
  esac
  return "$status"
}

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

kendex_github_token_auth_status() {
  kendex_github_has_env_token || return 1
  local stderr_file status=0
  stderr_file="$(mktemp)" || return 1
  _kendex_github_validate_token "${KENDEX_GITHUB_AUTH_TIMEOUT:-10}" /dev/null "$stderr_file" || status=$?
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
  if kendex_github_lane_auth; then
    kendex_github_lane_check
    return
  fi
  local auth_timeout="${KENDEX_GITHUB_AUTH_TIMEOUT:-10}"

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
    kendex_github_run_bounded_capture "$auth_timeout" "$stdout_file" "$stderr_file"       gh api installation/repositories --hostname github.com --jq '.total_count' || {
        local status=$?
        _kendex_github_record_auth_failure ORCH_LANE_GH_TOKEN_FILE "$status" unknown
        return "$status"
      }
    return 0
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

kendex_github_keyring_auth_status() {
  if kendex_github_lane_auth; then
    kendex_github_lane_check
    return
  fi
  local auth_timeout="${KENDEX_GITHUB_AUTH_TIMEOUT:-10}" output="" status=0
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

kendex_github_sanitize_gh_env() {
  if kendex_github_lane_auth; then
    unset GH_TOKEN GITHUB_TOKEN GH_BOT_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN
    kendex_github_lane_check
    return
  fi
  command -v gh >/dev/null 2>&1 || return 0
  [[ -z "${GH_TOKEN:-}${GITHUB_TOKEN:-}" ]] && return 0
  local auth_status=0
  # A bound the runner cannot read means gh is never asked, and the check then
  # says nothing about the token. Asked of the reader here, not inferred from
  # a 125, which is the wrapped command's own status just as often.
  #
  # It reports and leaves the trust decision where it was: a diagnostic, not a
  # fail-closed control. The keyring probe below runs under the same unreadable
  # bound and could not have succeeded, and refusing outright would break all
  # 24 subcommands on a typo. What it adds is which setting went unchecked.
  if ! kendex_github_bound_ticks "${KENDEX_GITHUB_AUTH_TIMEOUT:-10}" >/dev/null; then
    echo "Warning: KENDEX_GITHUB_AUTH_TIMEOUT is '${KENDEX_GITHUB_AUTH_TIMEOUT:-10}', not a number of seconds to one decimal place; GH_TOKEN/GITHUB_TOKEN went unchecked." >&2
    return 0
  fi
  if kendex_github_auth_status; then
    return 0
  else
    auth_status=$?
  fi
  # 124 is gh invoked and killed at the deadline: nothing against the token.
  [[ "$auth_status" -eq 124 ]] && return 0
  if [[ "${KENDEX_GITHUB_SELECTED_TOKEN_SOURCE:-}" == "GH_BOT_TOKEN" ]]; then
    return 0
  fi
  if kendex_github_keyring_auth_status; then
    echo "Warning: GH_TOKEN/GITHUB_TOKEN failed gh auth; unsetting them and using gh keyring auth." >&2
    unset GH_TOKEN GITHUB_TOKEN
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
    # This selector returns an environment variable containing a token.
    # The lane dispatcher owns the credential and never exports it here.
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

kendex_github_select_auth_token() {
  local var_name=""
  kendex_github_select_auth_token_source "${1:-default}" var_name || return 1
  printf '%s' "${!var_name}"
}

kendex_github_apply_selected_auth_token() {
  local token="" selected_var="" resolved=""

  unset KENDEX_GITHUB_SELECTED_TOKEN_SOURCE
  if kendex_github_lane_auth; then
    unset GH_TOKEN GITHUB_TOKEN GH_BOT_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN
    return 0
  fi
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

# Print MODE's token from the caller's environment, else from the project's
# env files. Finding none, it returns 1 with a token-load failure of `absent`
# or `unreadable`, or the authentication record of a value GitHub refused.
kendex_github_load_token() {
  local project_root="${1:?kendex_github_load_token: project_root required}"
  local mode="${2:-default}"
  local token=""
  local resolved=""
  local selected=""
  local load_status=0

  if kendex_github_lane_auth; then
    KENDEX_GITHUB_TOKEN_LOAD_FAILURE=absent
    return 1
  fi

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
      if ! kendex_github_select_auth_token "$mode"; then
        printf '%s' "${KENDEX_GITHUB_TOKEN_AUTH_FAILURE:-}"
        exit 1
      fi
    ) || {
      load_status=$?
      if [[ "$load_status" -eq 1 && -n "$token" ]]; then
        KENDEX_GITHUB_TOKEN_AUTH_FAILURE="$token"
      fi
      token=""
    }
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

  printf '%s' "$token"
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

# The installed entry points use the bound path even when their caller is a
# native helper that has changed PATH.
kendex_github_lane_git_program() {
  local git_path="${ORCH_LANE_GIT_DISPATCHER:-}"
  if [[ "$git_path" != /* || ! -x "$git_path" ]]; then
    echo 'github-lane-auth: refused=bindings-unavailable' >&2
    return 1
  fi
  printf '%s\n' "$git_path"
}

# Native Git chooses the longest pushInsteadOf match on the original
# operand. Without a match it uses insteadOf, as for reads.
_kendex_github_lane_push_url() {
  local input="$1" record prefix replacement candidate selected="" longest=-1 tied=0 config_status=""
  shift
  while IFS= read -r -d '' record; do
    if [[ "$record" != *$'\n'* ]]; then
      config_status="$record"
      break
    fi
    prefix="${record#*$'\n'}"
    [[ "$input" == "$prefix"* && "${#prefix}" -ge "$longest" ]] || continue
    replacement="${record%%$'\n'*}"
    replacement="${replacement#url.}"
    replacement="${replacement%.pushinsteadof}"
    candidate="$replacement${input#"$prefix"}"
    if [[ "${#prefix}" -gt "$longest" ]]; then
      longest="${#prefix}" selected="$candidate" tied=0
    elif [[ "$candidate" != "$selected" ]]; then
      tied=1
    fi
  done < <(
    local status=0
    git "$@" config --null --get-regexp '^url\..+\.pushinsteadof$' 2>/dev/null || status=$?
    printf '%s\0' "$status"
  )
  [[ "$tied" -eq 0 && ( "$config_status" == 0 || "$config_status" == 1 ) ]] || return 1
  if [[ "$longest" -ge 0 ]]; then
    printf '%s\n' "$selected"
  else
    git "$@" ls-remote --get-url -- "$input"
  fi
}

# Git 2.46 can ask the lane's helper before libcurl consults ambient netrc.
_kendex_github_lane_git_requires_proactive_auth() {
  local version found=unknown
  version="$(git version)" || return
  if [[ "$version" =~ ^git\ version\ ([0-9]+)\.([0-9]+) ]] &&
    (( BASH_REMATCH[1] > 2 || (BASH_REMATCH[1] == 2 && BASH_REMATCH[2] >= 46) ))
  then
    return 0
  fi
  if [[ "$version" =~ ^git\ version\ ([0-9]+\.[0-9]+(\.[0-9]+)?) ]]; then
    found="${BASH_REMATCH[1]}"
  fi
  printf 'github-lane-auth: refused=git-proactive-auth-unavailable found-git=%s required-git=2.46\n' "$found" >&2
  return 1
}

# Preserve Git's working directory and command-scope config for every lookup.
_kendex_github_lane_git() (
  unset GH_TOKEN GITHUB_TOKEN GH_BOT_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN
  local -a prefix=() operation=() targets=() locations=() rewrites=() auth=()
  local verb target arg options=1 multiple=0 all="" branch="" remotes="" remote="" status=0
  while [[ "$#" -gt 0 ]]; do
    case "$1" in
      -C|-c|--git-dir|--work-tree|--namespace|--config-env)
        [[ "$#" -ge 2 ]] || break
        prefix+=("$1" "$2"); shift 2 ;;
      --exec-path=*)
        if [[ "${1#*=}" != "$GIT_EXEC_PATH" ]]; then
          echo 'github-lane-auth: refused=conflicting-git-exec-path' >&2
          return 1
        fi
        shift ;;
      -*) prefix+=("$1"); shift ;;
      *) break ;;
    esac
  done
  case "${1:-}" in
    push|fetch|pull|ls-remote|clone) ;;
    *) git ${prefix[@]+"${prefix[@]}"} "$@"; return ;;
  esac
  verb="$1"; operation=("$@"); shift
  local repo_option="" repo_location=-1 position
  while [[ "$#" -gt 0 ]]; do
    arg="$1"; shift
    position=$((${#operation[@]} - $# - 1))
    if [[ "$options" -eq 1 ]]; then
      case "$arg" in
        --) options=0; continue ;;
        -h|--help|--get-url) git ${prefix[@]+"${prefix[@]}"} "${operation[@]}"; return ;;
        --all) [[ "$verb" != fetch ]] || all=1; continue ;;
        --no-all) [[ "$verb" != fetch ]] || all=0; continue ;;
        --multiple) [[ "$verb" != fetch ]] || multiple=1; continue ;;
        --repo=*) repo_option="${arg#*=}"; repo_location="$position"; continue ;;
        --repo) repo_option="${1:-}"; repo_location=$((position + 1)); shift; continue ;;
        --receive-pack|--exec|--upload-pack|--server-option|--jobs|-j|-o|-u|--origin|-b|--branch|--depth|--deepen|--shallow-since|--shallow-exclude|--filter|--reference|--reference-if-able|--separate-git-dir|--template|--config)
          # -u is --set-upstream on push, and --upload-pack on ls-remote.
          [[ "$arg" == -u && "$verb" == push ]] || { [[ "$#" -gt 0 ]] && shift; }
          continue ;;
        -*) continue ;;
      esac
    fi
    targets+=("$arg")
    locations+=("$position")
    [[ "$multiple" -eq 1 ]] || break
  done

  if [[ -z "${targets[0]+x}" && -n "$repo_option" ]]; then
    targets+=("$repo_option")
    locations+=("$repo_location")
  fi
  if [[ "$verb" == fetch && -z "$all" && -z "${targets[0]+x}" ]]; then
    all="$(git ${prefix[@]+"${prefix[@]}"} config --type=bool --get fetch.all)" || all=""
    if [[ "$all" == true ]]; then all=1; else all=0; fi
  fi
  if [[ "${all:-0}" -eq 1 || -z "${targets[0]+x}" ]]; then
    remotes="$(git ${prefix[@]+"${prefix[@]}"} remote)" || return
    if [[ "${all:-0}" -eq 1 ]]; then
      while IFS= read -r remote; do
        [[ -n "$remote" ]] || continue
        local skip
        skip="$(git ${prefix[@]+"${prefix[@]}"} config --type=bool --get "remote.$remote.skipFetchAll")" || skip=""
        [[ "$skip" == true ]] || targets+=("$remote")
      done <<<"$remotes"
    else
      branch="$(git ${prefix[@]+"${prefix[@]}"} symbolic-ref --quiet --short HEAD 2>/dev/null)" || branch=""
      if [[ "$verb" == push ]]; then
        if [[ -n "$branch" ]]; then
          remote="$(git ${prefix[@]+"${prefix[@]}"} config --get "branch.$branch.pushRemote")" || remote=""
        fi
        if [[ -z "$remote" ]]; then
          remote="$(git ${prefix[@]+"${prefix[@]}"} config --get remote.pushDefault)" || remote=""
        fi
      fi
      if [[ -z "$remote" && -n "$branch" ]]; then
        remote="$(git ${prefix[@]+"${prefix[@]}"} config --get "branch.$branch.remote")" || remote=""
      fi
      if [[ -z "$remote" ]]; then
        remote=origin
        [[ -z "$remotes" || "$remotes" == *$'\n'* ]] || remote="$remotes"
      fi
      targets+=("$remote")
    fi
  fi

  if [[ "$verb" == fetch ]]; then
    local group
    local -a fetch_targets=() fetch_locations=() members=()
    local i=0 member
    for target in ${targets[@]+"${targets[@]}"}; do
      # A configured remote takes precedence over a group of the same name.
      if ! git ${prefix[@]+"${prefix[@]}"} remote get-url -- "$target" >/dev/null 2>&1 &&
        group="$(git ${prefix[@]+"${prefix[@]}"} config --get-all "remotes.$target" 2>/dev/null)"
      then
        while IFS=$' \t' read -r -a members; do
          for member in ${members[@]+"${members[@]}"}; do
            fetch_targets+=("$member")
            fetch_locations+=(-1)
          done
        done <<<"$group"
      else
        fetch_targets+=("$target")
        fetch_locations+=("${locations[i]:--1}")
      fi
      i=$((i + 1))
    done
    targets=(${fetch_targets[@]+"${fetch_targets[@]}"})
    locations=(${fetch_locations[@]+"${fetch_locations[@]}"})
  fi

  local identity url urls raw raw_url canon before after selected explicit convert slot index=0 github=0 other=0
  local public_url='(^|[@/])([Ss][Ss][Hh]\.)?[Gg][Ii][Tt][Hh][Uu][Bb]\.[Cc][Oo][Mm]\.?[:/]'
  local -a lookup=() named_lookup=() canonical=() retained=()
  # clone treats its operand as a URL, even when run inside a checkout.
  for target in ${targets[@]+"${targets[@]}"}; do
    position="${locations[index]:--1}"
    index=$((index + 1))
    explicit=1
    selected="$target"
    lookup=(ls-remote --get-url -- "$target")
    named_lookup=(remote get-url)
    if [[ "$verb" == push ]]; then
      named_lookup+=(--push --all)
    fi
    named_lookup+=(-- "$target")
    if [[ "$verb" != clone ]] && git ${prefix[@]+"${prefix[@]}"} "${named_lookup[@]}" >/dev/null 2>&1; then
      explicit=0
      lookup=("${named_lookup[@]}")
      raw=""
      if [[ "$verb" == push ]]; then
        raw="$(git ${prefix[@]+"${prefix[@]}"} config --get-all "remote.$target.pushurl")" || raw=""
      fi
      if [[ -z "$raw" ]]; then
        raw="$(git ${prefix[@]+"${prefix[@]}"} config --get-all "remote.$target.url")" || raw=""
      fi
    else
      raw="$target"
    fi
    if [[ "$verb" == push && "$explicit" -eq 1 ]]; then
      urls="$(_kendex_github_lane_push_url "$target" ${prefix[@]+"${prefix[@]}"} 2>/dev/null)" || urls=""
    else
      urls="$(git ${prefix[@]+"${prefix[@]}"} "${lookup[@]}" 2>/dev/null)" || urls=""
    fi
    if [[ -z "$urls" ]]; then
      echo 'github-lane-auth: refused=remote-unreadable' >&2
      return 1
    fi
    canonical=() retained=()
    convert=0
    while IFS= read -r url; do
      [[ -n "$url" ]] || continue
      status=0
      identity="$(kendex_github_url_candidate "$url" 2>/dev/null)" || status=$?
      case "$status:$identity" in
        0:github.com/*)
          case "$url" in
            http://*|git://*|https://*@*)
              echo 'github-lane-auth: refused=unsafe-remote' >&2
              return 1 ;;
          esac
          if [[ "$github" -eq 0 ]]; then
            _kendex_github_lane_git_requires_proactive_auth || return
            github=1
          fi
          canon="https://$identity.git"
          raw_url="${raw%%$'\n'*}"
          if [[ "$url" != "$canon" ]]; then
            if [[ "$explicit" -eq 0 && "$verb" == push ]]; then
              convert=1
            elif [[ "$explicit" -eq 1 && "$position" -ge 0 ]]; then
              # A command-scope alias can already own this entire operand.
              # Replace the URL operand and check its actual rewrite, while
              # preserving the names of configured remotes for Git tracking.
              case "${operation[position]}" in
                --repo=*) operation[position]="--repo=$canon" ;;
                *) operation[position]="$canon" ;;
              esac
              selected="$canon"
              lookup=(ls-remote --get-url -- "$canon")
            else
              [[ -n "$raw_url" ]] || return 1
              rewrites+=(-c "url.$canon.insteadOf=$raw_url")
            fi
            raw_url=""
          fi
          canonical+=("$canon")
          retained+=("$raw_url")
          ;;
        0:*) other=1 ;;
        1:)
          if [[ "$url" =~ $public_url ]]; then
            echo 'github-lane-auth: refused=unsafe-remote' >&2
            return 1
          fi
          other=1
          ;;
        *) echo 'github-lane-auth: refused=remote-unreadable' >&2; return 1 ;;
      esac
      if [[ "$raw" == *$'\n'* ]]; then
        raw="${raw#*$'\n'}"
      else
        raw=""
      fi
    done <<<"$urls"
    if [[ "$github" -eq 1 && "$other" -eq 1 ]]; then
      echo 'github-lane-auth: refused=mixed-remotes' >&2
      return 1
    fi
    if [[ -n "${canonical[0]+x}" ]]; then
      if [[ "$convert" -eq 1 ]]; then
        # Override the push URLs only when the effective set needs conversion.
        # A working alias can keep its spelling when it resolves the same
        # without pushInsteadOf, which explicit push URLs disable.
        rewrites+=(-c "remote.$target.pushurl=")
        for slot in "${!canonical[@]}"; do
          canon="${canonical[slot]}" raw_url="${retained[slot]}"
          if [[ -n "$raw_url" ]] &&
            after="$(git ${prefix[@]+"${prefix[@]}"} ls-remote --get-url -- "$raw_url" 2>/dev/null)" && [[ "$after" == "$canon" ]]
          then
            canon="$raw_url"
          fi
          rewrites+=(-c "remote.$target.pushurl=$canon")
        done
      fi
      before="$(printf '%s\n' "${canonical[@]}")"
      if [[ "$verb" == push && "$explicit" -eq 1 ]]; then
        after="$(_kendex_github_lane_push_url "$selected" ${prefix[@]+"${prefix[@]}"} ${rewrites[@]+"${rewrites[@]}"} 2>/dev/null)" || after=""
      else
        after="$(git ${prefix[@]+"${prefix[@]}"} ${rewrites[@]+"${rewrites[@]}"} "${lookup[@]}" 2>/dev/null)" || after=""
      fi
      if [[ "$after" != "$before" ]]; then
        echo 'github-lane-auth: refused=unverified-https-rewrite' >&2
        return 1
      fi
    fi
  done
  if [[ "$github" -eq 0 ]]; then
    git ${prefix[@]+"${prefix[@]}"} "${operation[@]}"
    return
  fi

  local http_config value
  local http_scope='^http\..+\.(cookiefile|emptyauth|extraheader|followredirects|proactiveauth)$'
  status=0
  http_config="$(git ${prefix[@]+"${prefix[@]}"} config --name-only --get-regexp "$http_scope")" || status=$?
  [[ "$status" -le 1 ]] || return "$status"
  auth=(-c credential.helper= -c 'credential.helper=!"$KENDEX_LANE_GH_DISPATCHER" auth git-credential'
    -c http.extraHeader= -c http.cookieFile= -c http.emptyAuth=false
    -c http.proactiveAuth=basic -c http.followRedirects=false -c protocol.ssh.allow=never)
  while IFS= read -r key; do
    case "${key##*.}" in
      emptyauth|followredirects) value=false ;;
      proactiveauth) value=basic ;;
      cookiefile|extraheader) value="" ;;
      *) continue ;;
    esac
    auth+=(-c "$key=$value")
  done <<<"$http_config"
  GIT_TRACE_REDACT=1 GIT_ASKPASS=false GIT_TERMINAL_PROMPT=0 git ${prefix[@]+"${prefix[@]}"} ${rewrites[@]+"${rewrites[@]}"} "${auth[@]}" "${operation[@]}"
)

kendex_github_git() {
  local work_dir rewrite arg git_command="" skip_value=0 read_https=0 rewrite_ssh=0
  local -a git_args=()
  if kendex_github_lane_auth; then
    if ! declare -F _kendex_github_lane_pinned_git >/dev/null; then
      local lane_git
      lane_git="$(kendex_github_lane_git_program)" || return
      "$lane_git" "$@"
      return
    fi
    _kendex_github_lane_git "$@"
    return
  fi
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
