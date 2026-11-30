# shellcheck shell=bash
# The fleet App login used by orch's reading-worker results.
# Orch reads this literal assignment as data.
FLEET_APP_LOGIN='vanillagreen-fleet-lanes[bot]'

# Arguments are the two trusted Git blobs, in settings precedence order.
# Reuse the file parser so the watcher and checkout readers use one grammar.
watch_refresh_policy() (
  REVIEW_GATE_REFRESH_BRANCH='' REVIEW_GATE_REFRESH_AUTHOR=''
  _kendex_parent_env_name_set=''
  keys=(-- REVIEW_GATE_REFRESH_REVIEW REVIEW_GATE_REFRESH_BRANCH REVIEW_GATE_REFRESH_AUTHOR)
  unset REVIEW_GATE_REFRESH_REVIEW

  policy_dir="$(mktemp -d)" || return 1
  [[ -d "$policy_dir" && ! -L "$policy_dir" ]] || return 1
  policy_dir="$(cd -- "$policy_dir" && pwd -P)" || return 1
  trap 'rm -rf -- "${policy_dir:?}"' EXIT
  mkdir "$policy_dir/.kendex" || return 1
  printf '%s' "$1" >"$policy_dir/kendex.settings.toml" || return 1
  printf '%s' "$2" >"$policy_dir/.kendex/settings.toml" || return 1
  kendex_load_settings_file "$policy_dir/kendex.settings.toml" "${keys[@]}" || return 1
  kendex_load_settings_file "$policy_dir/.kendex/settings.toml" "${keys[@]}" || return 1

  case "${REVIEW_GATE_REFRESH_REVIEW-copilot}" in
    copilot) return 0 ;;
    overseer) ;;
    *) printf 'pr-watch: invalid REVIEW_GATE_REFRESH_REVIEW\n' >&2; return 1 ;;
  esac
  if [[ -z "$REVIEW_GATE_REFRESH_BRANCH" || -z "$REVIEW_GATE_REFRESH_AUTHOR" ]]; then
    printf 'pr-watch: overseer refresh policy requires both identity settings\n' >&2
    return 1
  fi
  printf '%s\n%s\n' "$REVIEW_GATE_REFRESH_BRANCH" "$REVIEW_GATE_REFRESH_AUTHOR"
)

# Missing named arguments leave the refresh route disabled.
REFRESH_IDENTITY_JQ='$ARGS.named as $policy
  | ($policy.refresh_branch // "") != ""
  and ($policy.refresh_author // "") != ""
  and .head.ref == $policy.refresh_branch
  and .user.login == $policy.refresh_author and .user.type == "Bot"'
