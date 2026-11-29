# shellcheck shell=bash
# The fleet App login used by orch's reading-worker results.
# Orch reads this literal assignment as data.
FLEET_APP_LOGIN='vanillagreen-fleet-lanes[bot]'

# Print the consumer's branch and REST app login on separate lines. The
# common checkout supplies policy for this repository even if the caller is
# in a linked worktree. Other watched repositories have no local policy here.
watch_refresh_policy() {
  local common_dir base_checkout checkout_repo
  local REVIEW_GATE_REFRESH_BRANCH='' REVIEW_GATE_REFRESH_AUTHOR=''
  local _kendex_parent_env_name_set=''
  local keys=(-- REVIEW_GATE_REFRESH_BRANCH REVIEW_GATE_REFRESH_AUTHOR)

  common_dir="$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" || return 0
  [[ "$common_dir" == */.git ]] || return 0
  base_checkout="${common_dir%/.git}"
  checkout_repo="$(kendex_github_origin_slug "$base_checkout")" || return 0
  shopt -s nocasematch
  [[ "$checkout_repo" == "$1" ]] || return 0
  shopt -u nocasematch

  # Orch's refresh identity keys come from the base checkout's settings.
  kendex_load_settings_file "$base_checkout/kendex.settings.toml" "${keys[@]}" || return 1
  kendex_load_settings_file "$base_checkout/.kendex/settings.toml" "${keys[@]}" || return 1
  [[ -n "$REVIEW_GATE_REFRESH_BRANCH" && -n "$REVIEW_GATE_REFRESH_AUTHOR" ]] || return 0
  printf '%s\n%s\n' "$REVIEW_GATE_REFRESH_BRANCH" "$REVIEW_GATE_REFRESH_AUTHOR"
}

# Missing named arguments leave the refresh route disabled.
REFRESH_IDENTITY_JQ='$ARGS.named as $policy
  | ($policy.refresh_branch // "") != ""
  and ($policy.refresh_author // "") != ""
  and .head.ref == $policy.refresh_branch
  and .user.login == $policy.refresh_author and .user.type == "Bot"'
