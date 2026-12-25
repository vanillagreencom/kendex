#!/usr/bin/env bash
# Run the shared installer against release/commit API fixtures and a recording
# installer. The real jq judges API payloads; curl is the network boundary.
# Inputs: refresh/tests/lib/sandbox.sh, skills/github-repository-settings/tests/lib/workflow-edit.sh,
# skills/review-gate/scripts/install-latest.sh, skills/change-scope/scripts/lib/change-scope.sh.
set -euo pipefail
TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
HARNESS_DIR="$(cd "$TEST_DIR/.." && pwd)"
REFRESH_DIR="$(cd "$HARNESS_DIR/../../refresh" && pwd)"
TMP="$(mktemp -d)" || { echo 'install-latest-test: scratch=mktemp-failed' >&2; exit 1; }
[[ -d $TMP && ! -L $TMP ]] || { echo "install-latest-test: scratch=not-a-directory value=[$TMP]" >&2; exit 1; }
TMP="$(cd -- "$TMP" && pwd -P)" || { echo 'install-latest-test: scratch=resolve-failed' >&2; exit 1; }
trap 'rm -rf -- "${TMP:?}"' EXIT
. "$REFRESH_DIR/tests/lib/sandbox.sh"
. "$SKILLS_DIR/github-repository-settings/tests/lib/workflow-edit.sh"
# The install suite supplies its recording curl in TMP/bin. Each run starts
# with an explicit environment and empty records, including for controls.
# INSTALL_ARGS holds the installer's command-line arguments, empty by default.
INSTALL_ARGS=()
run_install_latest() { # SCRIPT RELEASE COMMIT FAIL_AT INSTALL_RC [GITHUB_ASSIGNMENT GH_ASSIGNMENT PIN TAGS]
  local script="$1" release="$2" commit="$3" fail_at="$4" install_rc="$5"
  local github_env="${6:-}" gh_env="${7:-}" token_env=()
  local pin="${8:-}" tags="${9:-}" checkout="${11:-$TMP/installer-checkout}"
  local entry="${10:-harness-ci}"
  if [ -z "${11:-}" ]; then
    mkdir -p "$checkout/.agents/skills/review-gate/scripts" "$checkout/.agents/skills/harness-ci/scripts/lib" "$checkout/.github/workflows"
    cp -- "$installer" "$checkout/.agents/skills/harness-ci/scripts/install-latest.sh"
    cp -- "$script" "$checkout/.agents/skills/$entry/scripts/install-latest.sh"
    cp "$HARNESS_DIR/scripts/lib/change-class.sh" "$checkout/.agents/skills/harness-ci/scripts/lib/"
    mkdir -p "$checkout/.agents/skills/change-scope/scripts/lib"
    cp "$SKILLS_DIR/change-scope/scripts/lib/change-scope.sh" "$checkout/.agents/skills/change-scope/scripts/lib/"
    rm -f "${checkout:?}/.github/workflows/kendex-refresh.yml"
  fi
  if [ -n "$pin" ]; then
    printf '    uses: vanillagreencom/kendex/.github/workflows/refresh-consumer.yml@%s\n' "$pin" >"$checkout/.github/workflows/kendex-refresh.yml"
  fi
  INSTALL_TOKENS=("${github_env#*=}" "${gh_env#*=}")
  [ -z "$github_env" ] || token_env+=("$github_env")
  [ -z "$gh_env" ] || token_env+=("$gh_env")
  : >"$TMP/calls"
  : >"$TMP/transport"
  : >"$TMP/github-path"
  rm -f "$TMP/install-log" "$TMP/install-env"
  rm -rf -- "${TMP:?}/.local"
  OUT="" RC=0
  OUT="$(env -i PATH="$TMP/bin:$PATH" HOME="$TMP" \
    CALLS="$TMP/calls" TRANSPORT_LOG="$TMP/transport" INSTALL_LOG="$TMP/install-log" INSTALL_ENV="$TMP/install-env" \
    GITHUB_PATH="$TMP/github-path" RELEASE="$release" COMMIT="$commit" TAGS="$tags" FAIL_AT="$fail_at" INSTALL_RC="$install_rc" \
    REAL_CURL="${real_curl:-}" RETRY_SITE="${retry_site:-}" HTTP_STATUS="${retry_status:-}" HTTP_FAILURES="${retry_failures:-}" \
    ${token_env[@]+"${token_env[@]}"} bash "$checkout/.agents/skills/$entry/scripts/install-latest.sh" \
    ${INSTALL_ARGS[@]+"${INSTALL_ARGS[@]}"} 2>&1)" || RC=$?
}

# One assertion holds the transport, installer arguments, environment and
# path record together. Controls use the same assertion as the success rows.
install_latest_matches() { # VERSION SHA API_AUTHORIZATION [PIN]
  local version="$1" sha="$2" authorization="$3" pin="${4:-}" calls transport arguments environment github_path token expected_calls expected_transport
  calls="$(cat "$TMP/calls")" || return 1
  transport="$(cat "$TMP/transport")" || return 1
  arguments="$(cat "$TMP/install-log")" || return 1
  environment="$(cat "$TMP/install-env")" || return 1
  github_path="$(cat "$TMP/github-path")" || return 1
  if [ -n "$pin" ]; then
    expected_calls="https://api.github.com/repos/vanillagreencom/kendex/commits/$pin
https://github.com/vanillagreencom/kendex.git
https://raw.githubusercontent.com/vanillagreencom/kendex/$sha/install.sh"
    expected_transport="https://api.github.com/repos/vanillagreencom/kendex/commits/$pin|$authorization|unset|unset
https://github.com/vanillagreencom/kendex.git||unset|unset
https://raw.githubusercontent.com/vanillagreencom/kendex/$sha/install.sh||unset|unset"
  else
    expected_calls="https://api.github.com/repos/vanillagreencom/kendex/releases/latest
https://api.github.com/repos/vanillagreencom/kendex/commits/$version
https://raw.githubusercontent.com/vanillagreencom/kendex/$sha/install.sh"
    expected_transport="https://api.github.com/repos/vanillagreencom/kendex/releases/latest|$authorization|unset|unset
https://api.github.com/repos/vanillagreencom/kendex/commits/$version|$authorization|unset|unset
https://raw.githubusercontent.com/vanillagreencom/kendex/$sha/install.sh||unset|unset"
  fi
  [ "$calls" = "$expected_calls" ] && [ "$transport" = "$expected_transport" ] || return 1
  [ "$arguments" = "--version $version --cli-only" ] && [ "$environment" = 'unset|unset' ] &&
    [ "$github_path" = "$TMP/.local/bin" ] || return 1
  for token in "${INSTALL_TOKENS[@]}"; do
    [ -n "$token" ] || continue
    case "$OUT" in *"$token"*) return 1 ;; esac
  done
  return 0
}

mkdir -p "$TMP/bin"
cat >"$TMP/install-body" <<'INSTALL'
printf '%s\n' "$*" >"$INSTALL_LOG"
printf '%s|%s\n' "${GITHUB_TOKEN-unset}" "${GH_TOKEN-unset}" >"$INSTALL_ENV"
exit "$INSTALL_RC"
INSTALL
cat >"$TMP/bin/curl" <<'CURL'
#!/usr/bin/env bash
set -euo pipefail
url= header= output=
native_args=("$@")
while [ "$#" -gt 0 ]; do
  case "$1" in
    -fsSL|--retry-all-errors) shift ;;
    --retry|--retry-delay|--retry-max-time|--max-time) shift 2 ;;
    -H) header="$2"; shift 2 ;;
    -o) output="$2"; shift 2 ;;
    https://*) [ -z "$url" ] || exit 2; url="$1"; shift ;;
    *) exit 2 ;;
  esac
done
printf '%s\n' "$url" >>"$CALLS"
printf '%s|%s|%s|%s\n' "$url" "$header" "${GITHUB_TOKEN-unset}" "${GH_TOKEN-unset}" >>"$TRANSPORT_LOG"
case "$url" in
  */releases/latest) site=release; body="$RELEASE" ;;
  */commits/*) site=commit; body="$COMMIT" ;;
  */install.sh)
    [ -n "$output" ]
    site=installer
    body="$(cat "$HOME/install-body")"
    ;;
  *) exit 2 ;;
esac
if [ "$site" = "$RETRY_SITE" ]; then
  exec python3 "$HOME/curl-http.py" "$url" "$body" "${native_args[@]}"
fi
if [ -n "$output" ]; then
  printf '%s\n' "$body" >"$output"
else
  printf '%s\n' "$body"
fi
[ "$FAIL_AT" != "$site" ] || exit 22
CURL
chmod +x "$TMP/bin/curl"
cat >"$TMP/bin/git" <<'GIT'
#!/usr/bin/env bash
set -euo pipefail
[ "$1 $2" = 'ls-remote --tags' ] && [ "$#" -eq 3 ] || exit 2
printf '%s\n' "$3" >>"$CALLS"
printf '%s||%s|%s\n' "$3" "${GITHUB_TOKEN-unset}" "${GH_TOKEN-unset}" >>"$TRANSPORT_LOG"
printf '%b\n' "$TAGS"
[ "$FAIL_AT" != tags ] || exit 22
GIT
chmod +x "$TMP/bin/git"
installer="$HARNESS_DIR/scripts/install-latest.sh"

# Send actual HTTP responses to curl. The wrapper replaces only the selected
# request's URL and keeps its flags and all existing transport records.
cat >"$TMP/curl-http.py" <<'PY'
from http.server import BaseHTTPRequestHandler, HTTPServer
import os
from pathlib import Path
import subprocess
import sys
from threading import Thread

url, body, *curl_args = sys.argv[1:]
requests = Path.home() / "requests"
status = int(os.environ["HTTP_STATUS"])
failures = int(os.environ["HTTP_FAILURES"])


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        attempts = len(requests.read_text().splitlines())
        with requests.open("a") as log:
            log.write(f"{self.path}\n")
        if failures < 0 or attempts < failures:
            self.send_error(status)
        else:
            payload = body.encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

    def log_message(self, *_):
        pass


with HTTPServer(("127.0.0.1", 0), Handler) as server:
    local_url = f"http://127.0.0.1:{server.server_port}/fixture"
    worker = Thread(target=server.serve_forever, kwargs={"poll_interval": 0.01})
    worker.start()
    try:
        args = [local_url if arg == url else arg for arg in curl_args]
        result = subprocess.run([os.environ["REAL_CURL"], *args], timeout=30)
    finally:
        server.shutdown()
        worker.join()
sys.exit(result.returncode)
PY

retry_rows() {
  local real_curl retry_site retry_status retry_failures requests expected key
  local sha=0123456789abcdef0123456789abcdef01234567
  real_curl="$(command -v curl)" || { bad 'retry fixture needs curl'; return; }
  for retry_site in release commit installer; do
    while IFS='|' read -r retry_status retry_failures expected; do
      : >"$TMP/requests"
      run_install_latest "$installer" '{"tag_name":"v7.8.9"}' "{\"sha\":\"$sha\"}" '' 0 \
        GITHUB_TOKEN=fixture-read-token GH_TOKEN=fixture-app-token
      requests="$(wc -l <"$TMP/requests")"
      if [ "$retry_failures" = 1 ]; then
        key="kendex-install: version=v7.8.9 commit=$sha"
        if [ "$RC" = 0 ] && [ "$requests" -eq "$expected" ] && grep -qxF -- "$key" <<<"$OUT" &&
            install_latest_matches v7.8.9 "$sha" 'Authorization: Bearer fixture-read-token'; then
          ok "$retry_site recovers from HTTP $retry_status on request $expected"
        else
          bad "$retry_site recovery (exit=$RC requests=$requests)" "$OUT"
        fi
      else
        key="kendex-install: cause=$retry_site-read"
        if [ "$RC" = 1 ] && [ "$requests" -eq "$expected" ] && grep -qxF -- "$key" <<<"$OUT" &&
            [ ! -e "$TMP/install-log" ] && [ ! -s "$TMP/github-path" ]; then
          ok "$retry_site refuses HTTP $retry_status after $expected request(s)"
        else
          bad "$retry_site HTTP $retry_status refusal (exit=$RC requests=$requests)" "$OUT"
        fi
      fi
    done <<'RETRY_CASES'
503|1|2
503|-1|3
401|-1|1
404|-1|1
RETRY_CASES
  done
}

# The CLI catalog test supplies a real package installation. Reuse the
# transport assertion against that payload without copying its dependencies.
if [ "${1:-}" = --installed ]; then
  [ "$#" = 2 ] && [ -d "$2" ] || exit 2
  installed="$(cd -- "$2" && pwd -P)"
  for entry in harness-ci review-gate; do
    if [ "$entry" = review-gate ] && [ ! -e "$installed/.agents/skills/review-gate/scripts/install-latest.sh" ]; then
      continue
    fi
    if [ ! -x "$installed/.agents/skills/$entry/scripts/install-latest.sh" ]; then
      bad "installed $entry installer is not executable"
      continue
    fi
    run_install_latest '' '{"tag_name":"v7.8.9"}' \
      '{"sha":"0123456789abcdef0123456789abcdef01234567"}' '' 0 '' '' '' '' "$entry" "$installed"
    if [ "$RC" = 0 ] && install_latest_matches v7.8.9 0123456789abcdef0123456789abcdef01234567 ''; then
      ok "installed $entry executes the delivered release installer and its library"
    else
      bad "installed $entry release delivery" "$OUT"
    fi
  done
  printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
  [ "$FAIL" -eq 0 ]
  exit
fi
[ "$#" = 0 ] || exit 2
retry_rows
while IFS='|' read -r name release commit fail_at install_rc expected key github_env gh_env authorization pin tags selected; do
  run_install_latest "$installer" "$release" "$commit" "$fail_at" "$install_rc" "$github_env" "$gh_env" "$pin" "$tags"
  if [ "$RC" = "$expected" ] && grep -qF -- "$key" <<<"$OUT"; then
    ok "$name"
  else
    bad "$name (exit=$RC)" "$OUT"
  fi
  if [ "$expected" = 0 ]; then
    version="$(jq -r .tag_name <<<"$release")" || { bad "$name: unreadable tag fixture"; continue; }
    version="${selected:-$version}"
    sha="$(jq -r .sha <<<"$commit")" || { bad "$name: unreadable commit fixture"; continue; }
    if install_latest_matches "$version" "$sha" "$authorization" "$pin"; then
      ok "$name: release selection, API authorization and installer isolation"
    else
      bad "$name: API transport, installer record or output differs"
    fi
  elif [ "$fail_at" != run ] && [ -e "$TMP/install-log" ]; then
    bad "$name: a failed dependency still executed the installer"
  fi
done <<'CASES'
no refresh caller uses latest release|{"tag_name":"v7.8.9","target_commitish":"main"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}||0|0|kendex-install: version=v7.8.9 commit=0123456789abcdef0123456789abcdef01234567
empty workflow token|{"tag_name":"v7.8.9"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}||0|0|kendex-install: version=v7.8.9|GITHUB_TOKEN=||
app token alone is ignored|{"tag_name":"v7.8.9"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}||0|0|kendex-install: version=v7.8.9||GH_TOKEN=fixture-app-token|
workflow token authorizes both API reads|{"tag_name":"v7.8.9"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}||0|0|kendex-install: version=v7.8.9|GITHUB_TOKEN=fixture-read-token||Authorization: Bearer fixture-read-token
workflow token wins over app token|{"tag_name":"v7.8.9"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}||0|0|kendex-install: version=v7.8.9|GITHUB_TOKEN=fixture-read-token|GH_TOKEN=fixture-app-token|Authorization: Bearer fixture-read-token
a later release|{"tag_name":"v7.8.10"}|{"sha":"abcdef0123456789abcdef0123456789abcdef01"}||0|0|kendex-install: version=v7.8.10 commit=abcdef0123456789abcdef0123456789abcdef01
release read fails|{"tag_name":"v7.8.9"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}|release|0|1|kendex-install: cause=release-read
release version missing|{}|{}||0|1|kendex-install: cause=release-version
release version malformed|{"tag_name":"../main"}|{}||0|1|kendex-install: cause=release-version
commit read fails|{"tag_name":"v7.8.9"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}|commit|0|1|kendex-install: cause=commit-read
commit SHA missing|{"tag_name":"v7.8.9"}|{}||0|1|kendex-install: cause=commit-sha
commit SHA malformed|{"tag_name":"v7.8.9"}|{"sha":"main"}||0|1|kendex-install: cause=commit-sha
installer read fails|{"tag_name":"v7.8.9"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}|installer|0|1|kendex-install: cause=installer-read
installer exits nonzero|{"tag_name":"v7.8.9"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}|run|3|1|kendex-install: cause=installer-run
caller before major tag moves|{"tag_name":"v1.16.0"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}||0|0|kendex-install: version=v1.15.0|GITHUB_TOKEN=fixture-read-token|GH_TOKEN=fixture-app-token|Authorization: Bearer fixture-read-token|v1|0123456789abcdef0123456789abcdef01234567 refs/tags/v1.15.0\nabcdef0123456789abcdef0123456789abcdef01 refs/tags/v1.16.0|v1.15.0
annotated stable tag with peeled commit first|{"tag_name":"v1.16.0"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}||0|0|kendex-install: version=v1.15.0||||v1|0123456789abcdef0123456789abcdef01234567 refs/tags/v1.15.0^{}\nabcdef0123456789abcdef0123456789abcdef01 refs/tags/v1.15.0|v1.15.0
annotated stable tag with object first|{"tag_name":"v1.16.0"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}||0|0|kendex-install: version=v1.15.0||||v1|abcdef0123456789abcdef0123456789abcdef01 refs/tags/v1.15.0\n0123456789abcdef0123456789abcdef01234567 refs/tags/v1.15.0^{}|v1.15.0
no stable tag on caller commit|{"tag_name":"v1.16.0"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}||0|1|kendex-install: cause=release-tags||||v1|0123456789abcdef0123456789abcdef01234567 refs/tags/v1.15.0-rc.1\n0123456789abcdef0123456789abcdef01234567 refs/tags/v2.15.0
multiple stable tags on caller commit|{"tag_name":"v1.16.0"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}||0|1|kendex-install: cause=release-tags||||v1|0123456789abcdef0123456789abcdef01234567 refs/tags/v1.15.0\n0123456789abcdef0123456789abcdef01234567 refs/tags/v1.15.1
caller tag read fails|{"tag_name":"v1.16.0"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}|tags|0|1|kendex-install: cause=tags-read||||v1|0123456789abcdef0123456789abcdef01234567 refs/tags/v1.15.0
caller needs major tag|{"tag_name":"v1.16.0"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}||0|1|kendex-install: cause=caller-ref||||main|
CASES

# Asking for usage reads no network and writes nothing; any other argument
# refuses before the first read. Every row runs against release fixtures a
# full install would succeed on.
arguments_hold() { # SCRIPT ARGS EXPECTED_RC KEY
  read -r -a INSTALL_ARGS <<<"$2"
  run_install_latest "$1" '{"tag_name":"v7.8.9"}' \
    '{"sha":"0123456789abcdef0123456789abcdef01234567"}' '' 0
  INSTALL_ARGS=()
  [ "$RC" = "$3" ] && [ -n "$OUT" ] && [ ! -s "$TMP/calls" ] && [ ! -s "$TMP/github-path" ] &&
    [ ! -e "$TMP/install-log" ] && [ ! -e "$TMP/.local" ] || return 1
  [ -z "$4" ] || grep -qxF -- "$4" <<<"$OUT"
}
ARGUMENT_ROWS='help|--help|0|
short help|-h|0|
unknown argument|--version|1|kendex-install: cause=invalid-arguments
help with another argument|--help v7.8.9|1|kendex-install: cause=invalid-arguments'
while IFS='|' read -r name args expected key; do
  if arguments_hold "$installer" "$args" "$expected" "$key"; then
    ok "arguments: $name changes nothing"
  else
    bad "arguments: $name (exit=$RC)" "$OUT"
  fi
done <<<"$ARGUMENT_ROWS"
# Control: without the argument check every row runs the full install.
sandbox
file_edit "$DIR" .agents/skills/harness-ci/scripts/install-latest.sh 1 '^if \[ "\$#" -gt 0 \]; then' \
  's/^if .*; then/if false; then/'
while IFS='|' read -r name args expected key; do
  if ! arguments_hold "$DIR/.agents/skills/harness-ci/scripts/install-latest.sh" "$args" "$expected" "$key"; then
    ok "control: ignored arguments fail the $name row"
  else
    bad "control: ignored arguments passed the $name row" "$OUT"
  fi
done <<<"$ARGUMENT_ROWS"

# Existing external callers retain the old public entry point until 2.0.
run_install_latest "$SKILLS_DIR/review-gate/scripts/install-latest.sh" '{"tag_name":"v7.8.9"}' \
  '{"sha":"0123456789abcdef0123456789abcdef01234567"}' '' 0 '' '' '' '' review-gate
if [ "$RC" = 0 ] && install_latest_matches v7.8.9 0123456789abcdef0123456789abcdef01234567 '' &&
    [ "$(grep -c '^kendex-install: warning=deprecated-path replacement=.agents/skills/harness-ci/scripts/install-latest.sh$' <<<"$OUT")" = 1 ]; then
  ok 'legacy entry forwards to the sole installer with one structured migration warning'
else
  bad 'legacy entry lost selection or its migration warning' "$OUT"
fi

# Keep both selection branches but bypass the caller, as the base did.
sandbox
file_edit "$DIR" .agents/skills/harness-ci/scripts/install-latest.sh 2 '^if \[ -e "\$caller" \]; then' \
  's/; then/ \&\& false; then/'
run_install_latest "$DIR/.agents/skills/harness-ci/scripts/install-latest.sh" '{"tag_name":"v1.16.0"}' \
  '{"sha":"0123456789abcdef0123456789abcdef01234567"}' '' 0 '' '' v1 \
  '0123456789abcdef0123456789abcdef01234567 refs/tags/v1.15.0'
if [ "$RC" = 0 ] && [ "$(cat "$TMP/install-log")" = '--version v1.16.0 --cli-only' ] &&
    ! install_latest_matches v1.15.0 0123456789abcdef0123456789abcdef01234567 '' v1; then
  ok 'control: latest selects v1.16.0 and fails the caller-selected release assertion'
else
  bad 'control: the latest-release defect was not detected' "$OUT"
fi

# Preserve selection while bypassing one rule at a time.
while IFS='|' read -r name pin tags fail_at match edit; do
  sandbox
  file_edit "$DIR" .agents/skills/harness-ci/scripts/install-latest.sh 1 "$match" "$edit"
  run_install_latest "$DIR/.agents/skills/harness-ci/scripts/install-latest.sh" '{"tag_name":"v1.16.0"}' \
    '{"sha":"0123456789abcdef0123456789abcdef01234567"}' "$fail_at" 0 '' '' "$pin" "$tags"
  if [ "$RC" = 0 ]; then
    ok "control: bypassed $name fails its refusal row assertion"
  else
    bad "control: $name did not reach the incorrect success" "$OUT"
  fi
done <<'CALLER_CONTROLS'
major tag rule|main|0123456789abcdef0123456789abcdef01234567 refs/tags/v.15.0||^  \[\[ \$pin |s/\^v\[0-9\]+\$/^.*$/
tag transfer status|v1|0123456789abcdef0123456789abcdef01234567 refs/tags/v1.15.0|tags|^    fail tags-read |s/^    fail /    : fail /
exactly one stable tag|v1|0123456789abcdef0123456789abcdef01234567 refs/tags/v1.15.0\n0123456789abcdef0123456789abcdef01234567 refs/tags/v1.15.1||^      if \(count == 1\)|s/count == 1/count > 0/
matching major stable grammar|v1|0123456789abcdef0123456789abcdef01234567 refs/tags/v2.15.0||^      if \(name !~|s/if (name !~/if (0 \&\& name !~/
CALLER_CONTROLS

# Control: keep the install command text but pass a different version. The
# success row's installer arguments must detect this production defect.
sandbox
file_edit "$DIR" .agents/skills/harness-ci/scripts/install-latest.sh 1 '^env .* sh .*--version "\$version" --cli-only' \
  's/--version "\$version"/--version latest/'
run_install_latest "$DIR/.agents/skills/harness-ci/scripts/install-latest.sh" '{"tag_name":"v7.8.9"}' \
  '{"sha":"0123456789abcdef0123456789abcdef01234567"}' '' 0
if [ "$RC" = 0 ] && ! install_latest_matches v7.8.9 0123456789abcdef0123456789abcdef01234567 ''; then
  ok 'control: a changed installed version fails the success row assertion'
else
  bad 'control: installed-version mutation was not detected'
fi
# Each dependency status is its own refusal. Preserve its diagnostic text
# but make its fail call inert. A response followed by a failed transfer is
# still a failed read, even when its body happens to contain valid JSON.
while IFS='|' read -r key fail_at install_rc; do
  sandbox
  file_edit "$DIR" .agents/skills/harness-ci/scripts/install-latest.sh 1 "^ *fail $key " \
    "s/^ *fail $key /  : fail $key /"
  run_install_latest "$DIR/.agents/skills/harness-ci/scripts/install-latest.sh" '{"tag_name":"v7.8.9"}' \
    '{"sha":"0123456789abcdef0123456789abcdef01234567"}' "$fail_at" "$install_rc"
  if [ "$RC" = 0 ]; then
    ok "control: inert $key refusal fails its dependency row assertion"
  else
    bad "control: $key did not reach the incorrect success"
  fi
done <<'CONTROLS'
release-read|release|0
commit-read|commit|0
installer-read|installer|0
installer-run|run|3
CONTROLS

# The producer's tag and SHA grammar are two independent rules. Keep their
# select expressions but bypass each condition on one invalid response.
while IFS='|' read -r field release commit match; do
  sandbox
  file_edit "$DIR" .agents/skills/harness-ci/scripts/install-latest.sh 1 "$match" \
    's/select(type ==/select(true or type ==/'
  run_install_latest "$DIR/.agents/skills/harness-ci/scripts/install-latest.sh" "$release" "$commit" '' 0
  if [ "$RC" = 0 ]; then
    ok "control: bypassed $field grammar fails its malformed-response assertion"
  else
    bad "control: $field grammar did not reach the incorrect success" "$OUT"
  fi
done <<'GRAMMARS'
tag|{"tag_name":"../main"}|{"sha":"0123456789abcdef0123456789abcdef01234567"}|^  version=.*jq
commit|{"tag_name":"v7.8.9"}|{"sha":"main"}|^sha=
GRAMMARS
sandbox
file_edit "$DIR" .agents/skills/harness-ci/scripts/install-latest.sh 1 '^  printf .*GITHUB_PATH' \
  's/^  printf /  : printf /'
run_install_latest "$DIR/.agents/skills/harness-ci/scripts/install-latest.sh" '{"tag_name":"v7.8.9"}' \
  '{"sha":"0123456789abcdef0123456789abcdef01234567"}' '' 0
if [ "$RC" = 0 ] && ! install_latest_matches v7.8.9 0123456789abcdef0123456789abcdef01234567 ''; then
  ok 'control: an inert GitHub path write fails the success row assertion'
else
  bad 'control: GitHub path mutation was not detected'
fi

# The workflow token and the app token have different owners. These mutants
# retain the API/download/install commands but break one token boundary.
while IFS='|' read -r name github_env gh_env authorization match edit; do
  sandbox
  file_edit "$DIR" .agents/skills/harness-ci/scripts/install-latest.sh 1 "$match" "$edit"
  run_install_latest "$DIR/.agents/skills/harness-ci/scripts/install-latest.sh" '{"tag_name":"v7.8.9"}' \
    '{"sha":"0123456789abcdef0123456789abcdef01234567"}' '' 0 "$github_env" "$gh_env"
  if [ "$RC" = 0 ] && ! install_latest_matches v7.8.9 0123456789abcdef0123456789abcdef01234567 "$authorization"; then
    ok "control: $name fails the transport assertion"
  else
    bad "control: $name was not detected" "$OUT"
  fi
done <<'TOKEN_CONTROLS'
missing API authorization|GITHUB_TOKEN=fixture-read-token|GH_TOKEN=fixture-app-token|Authorization: Bearer fixture-read-token|^  if .*GITHUB_TOKEN|s/; then/ \&\& false; then/
empty token sends authorization|GITHUB_TOKEN=|||^  if .*GITHUB_TOKEN|s/-n /-z /
app token authorizes API reads|GITHUB_TOKEN=fixture-read-token|GH_TOKEN=fixture-app-token|Authorization: Bearer fixture-read-token|^    args\+=|s/\$GITHUB_TOKEN/\$GH_TOKEN/
authorization reaches raw download|GITHUB_TOKEN=fixture-read-token|GH_TOKEN=fixture-app-token|Authorization: Bearer fixture-read-token|^env .* curl .*raw.githubusercontent|s/curl /curl -H "Authorization: Bearer $GITHUB_TOKEN" /
credentials reach raw download|GITHUB_TOKEN=fixture-read-token|GH_TOKEN=fixture-app-token|Authorization: Bearer fixture-read-token|^env .* curl .*raw.githubusercontent|s/env -u GH_TOKEN -u GITHUB_TOKEN /env /
workflow token reaches installer|GITHUB_TOKEN=fixture-read-token|GH_TOKEN=fixture-app-token|Authorization: Bearer fixture-read-token|^env .* sh |s/-u GITHUB_TOKEN //
app token reaches installer|GITHUB_TOKEN=fixture-read-token|GH_TOKEN=fixture-app-token|Authorization: Bearer fixture-read-token|^env .* sh |s/-u GH_TOKEN //
workflow token reaches logs|GITHUB_TOKEN=fixture-read-token|GH_TOKEN=fixture-app-token|Authorization: Bearer fixture-read-token|^printf .*version=%s|s/"\$version" "\$sha"/"$version" "$sha"; printf "%s" "$GITHUB_TOKEN"/
TOKEN_CONTROLS
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
