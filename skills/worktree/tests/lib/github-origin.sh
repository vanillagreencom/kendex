# shellcheck shell=bash
# Keep Git operations local while the configured origin identifies the
# repository the gh stub serves.
fixture_github_origin() { # CHECKOUT BARE_ORIGIN
  local checkout="$1" bare="$2" url=https://github.com/acme/widgets.git
  git -C "$checkout" config "url.$bare.insteadOf" "$url" &&
    git -C "$checkout" remote add origin "$url"
}
