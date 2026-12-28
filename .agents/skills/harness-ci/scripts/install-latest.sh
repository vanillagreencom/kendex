#!/usr/bin/env bash
# The commits API resolves tags, including annotated tags. target_commitish
# can name a branch, so release selection never reads it.
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: install-latest.sh [--help]

Installs the stable kendex release CLI into $HOME/.local/bin. A checkout with
a refresh caller installs the one stable tag on the commit the caller's major
tag names; any other checkout installs releases/latest. GITHUB_TOKEN, when set,
authorizes the GitHub API reads alone. Under GitHub Actions, $GITHUB_PATH
gains $HOME/.local/bin.

Success prints `kendex-install: version=TAG commit=SHA` on stdout. A failure
prints `kendex-install: cause=KEY` on stderr, then English that is not parsed,
and exits 1. --help changes nothing and reads nothing from the network.
USAGE
}

fail() {
  printf 'kendex-install: cause=%s\n%s\n' "$1" "$2" >&2
  exit 1
}
# Read the arguments before any path, network or file effect, so asking for
# usage installs nothing.
if [ "$#" -gt 0 ]; then
  if [ "$#" -eq 1 ] && { [ "$1" = --help ] || [ "$1" = -h ]; }; then
    usage
    exit 0
  fi
  fail invalid-arguments "install-latest.sh takes no arguments but --help, got: $*"
fi
repo=vanillagreencom/kendex
# Bound server-supplied Retry-After delays and the last attempt separately.
# https://curl.se/docs/manpage.html#--retry-max-time
# Leave HTTP errors out of curl's transfer errors so 401 and 404 do not retry.
curl_args=(-sSL --retry 3 --retry-all-errors --retry-max-time 15 --max-time 10)
fetch() { # curl invocation with a file output so retries can discard partial bodies
  local status rc=0 stderr="$TMP/curl.stderr"
  status="$("$@" -w '%{http_code}' 2>"$stderr")" || rc=$?
  if [ -s "$stderr" ]; then
    # The catalog check reads curl's DNS and connection prefixes as the final outcome.
    case "$rc" in
      6|7) cat "$stderr" >&2 ;;
      *) sed 's/^curl: ([67]) /Earlier attempt: &/' "$stderr" >&2 ;;
    esac
  fi
  [ "$rc" -eq 0 ] || return 1
  if [ "$status" != 200 ]; then
    printf 'kendex-install: http-status=%s\n' "$status" >&2
    return 1
  fi
}
# Only the supplied read-only workflow token authorizes API reads. GH_TOKEN
# may hold an app credential and must not reach any download or installer.
github_api() { # repository-relative API path, output file
  local args=("${curl_args[@]}")
  if [ -n "${GITHUB_TOKEN:-}" ]; then
    args+=(-H "Authorization: Bearer $GITHUB_TOKEN")
  fi
  fetch env -u GH_TOKEN -u GITHUB_TOKEN curl "${args[@]}" "https://api.github.com/repos/$repo/$1" -o "$2"
}
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)" ||
  fail checkout-read 'Could not find the trusted installer checkout.'
skills_dir="$(cd "$script_dir/../.." && pwd)" ||
  fail checkout-read 'Could not find the installed skills directory.'
checkout="${skills_dir%/skills}"
checkout="${checkout%/.agents}"
[ -r "$skills_dir/harness-ci/scripts/lib/change-class.sh" ] ||
  fail caller-library 'The required harness-ci path library is unavailable.'
. "$skills_dir/harness-ci/scripts/lib/change-class.sh"
caller="$checkout/$HARNESS_CI_REFRESH_CALLER"
TMP="$(mktemp -d)" || fail scratch 'Could not create the installer directory.'
trap 'rm -rf -- "${TMP:?}"' EXIT
if [ -e "$caller" ]; then
  pin="$(sed -n 's|^    uses: vanillagreencom/kendex/\.github/workflows/refresh-consumer\.yml@\(v[0-9][0-9]*\)$|\1|p' "$caller")" ||
    fail caller-read 'Could not read the trusted refresh caller.'
  [[ $pin =~ ^v[0-9]+$ ]] ||
    fail caller-ref 'The refresh caller must name one major tag.'
else
  github_api releases/latest "$TMP/release.json" ||
    fail release-read 'Could not read the latest release.'
  version="$(jq -er '.tag_name | select(type == "string" and test("^v[0-9]+\\.[0-9]+\\.[0-9]+$"))' "$TMP/release.json")" ||
    fail release-version 'The latest release has no stable version tag.'
  pin="$version"
fi
github_api "commits/$pin" "$TMP/commit.json" ||
  fail commit-read 'Could not resolve the released tag to its commit.'
sha="$(jq -er '.sha | select(type == "string" and test("^[0-9a-f]{40}$"))' "$TMP/commit.json")" ||
  fail commit-sha 'The released tag has no commit SHA.'
if [ -e "$caller" ]; then
  tags="$(env -u GH_TOKEN -u GITHUB_TOKEN git ls-remote --tags "https://github.com/$repo.git")" ||
    fail tags-read 'Could not list the kendex tags.'
  # refresh-consumer.yml owns installation in its workflow. This standalone
  # installer uses the same rule: prefer peeled commits and require one tag.
  version="$(awk -v major="${pin#v}" -v sha="$sha" '
    { name = $2; sub(/^refs\/tags\//, "", name); peeled = sub(/\^\{\}$/, "", name)
      if (name !~ ("^v" major "\\.[0-9]+\\.[0-9]+$")) next
      if (peeled || !(name in commit)) commit[name] = $1 }
    END { for (name in commit) if (commit[name] == sha) { tag = name; count++ }
      if (count == 1) print tag; else exit 1 }' <<<"$tags")" ||
    fail release-tags 'The refresh commit must carry exactly one stable tag for its major version.'
fi
# Save the complete download before execution. A failed transfer must never
# execute a partial installer or fall back to another version.
fetch env -u GH_TOKEN -u GITHUB_TOKEN curl "${curl_args[@]}" "https://raw.githubusercontent.com/$repo/$sha/install.sh" -o "$TMP/install.sh" ||
  fail installer-read 'Could not fetch the installer at the released commit.'
# install.sh picks a bin directory from PATH. Put the user directory first
# so CI never needs sudo and both callers know which binary they received.
mkdir -p "$HOME/.local/bin"
export PATH="$HOME/.local/bin:$PATH"
env -u GH_TOKEN -u GITHUB_TOKEN sh "$TMP/install.sh" --version "$version" --cli-only ||
  fail installer-run 'The released installer failed.'
if [ -n "${GITHUB_PATH:-}" ]; then
  printf '%s\n' "$HOME/.local/bin" >>"$GITHUB_PATH"
fi
printf 'kendex-install: version=%s commit=%s\n' "$version" "$sha"
