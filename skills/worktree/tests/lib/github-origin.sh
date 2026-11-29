# shellcheck shell=bash
# Keep Git operations local while the configured origin identifies the
# repository the gh stub serves.
fixture_github_origin() { # CHECKOUT BARE_ORIGIN
  local checkout="$1" bare="$2" url=https://github.com/acme/widgets.git
  git -C "$checkout" config "url.$bare.insteadOf" "$url" &&
    git -C "$checkout" remote add origin "$url"
}

# A PATH with fixture tools and no gh, even when the runner has it installed.
fixture_path_without_gh() { # BIN_DIRECTORY [ADDITIONAL_TOOL_TO_OMIT]
  local bin="$1" tool="" tool_path=""
  mkdir -p "$bin"
  for tool in bash sh git grep sed awk cat cut tr sort uniq wc head tail find ln rm rmdir \
              mkdir mv cp ls readlink realpath dirname basename mktemp date id \
              hostname ps kill sleep touch chmod stat printf env flock jq paste ssh; do
    [[ "$tool" != "${2:-}" ]] || continue
    tool_path="$(command -v "$tool" 2>/dev/null || true)"
    [[ -z "$tool_path" ]] || ln -sf "$tool_path" "$bin/$tool"
  done
}
