#!/usr/bin/env bash
# env-first GitHub token loading: which token each entry point ends up using
# and whether resolving it called `op` (one table), then the loader's own
# refusals, the prologue sanitizer's bound, and the two exit-125 collisions.
set -euo pipefail

# The invoking shell's real auth env must not reach the cases below — every
# token each case sees is injected by the case itself, and so is any record
# of a validation that accepted one.
unset GH_TOKEN GITHUB_TOKEN GH_BOT_TOKEN KENDEX_GITHUB_VALIDATED_TOKEN

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/gh-stub.sh
source "$TEST_DIR/lib/gh-stub.sh"
gh_stub_isolate_auth
REPO_ROOT="$(cd "$TEST_DIR/../../.." && pwd)"
TMP_ROOT="$(mktemp -d)"
trap 'rm -rf "$TMP_ROOT"' EXIT

PASS=0
FAIL=0

assert_eq() {
  local got="$1" want="$2" name="$3"
  if [[ "$got" == "$want" ]]; then
    PASS=$((PASS + 1))
    printf '  ok    %s\n' "$name"
  else
    FAIL=$((FAIL + 1))
    printf '  FAIL  %s\n        expected: %s\n        got:      %s\n' "$name" "$want" "$got"
  fi
}

assert_contains() {
  local haystack="$1" needle="$2" name="$3"
  if [[ "$haystack" == *"$needle"* ]]; then
    PASS=$((PASS + 1))
    printf '  ok    %s\n' "$name"
  else
    FAIL=$((FAIL + 1))
    printf '  FAIL  %s\n        wanted: %s\n        got:    %s\n' "$name" "$needle" "$haystack"
  fi
}

mkdir -p "$TMP_ROOT/repo" "$TMP_ROOT/bin"
git -C "$TMP_ROOT/repo" init -q

cat > "$TMP_ROOT/bin/op" <<EOF
#!/usr/bin/env bash
set -euo pipefail
printf 'op called: %s\n' "\$*" >>"$TMP_ROOT/op.calls"
# Lets a case give op an exit status of its own, 125 included.
[[ -z "\${STUB_OP_EXIT:-}" ]] || exit "\$STUB_OP_EXIT"
if [[ "\${1:-}" == "read" && "\${2:-}" == "op://vault/github/bot" ]]; then
  printf '%s\n' 'ghs_RESOLVED123'
  exit 0
fi
# A vault item pointing at the wrong field: op answers, with no token in it.
if [[ "\${1:-}" == "read" && "\${2:-}" == "op://vault/github/garbage" ]]; then
  printf '%s\n' 'this-is-not-a-github-token'
  exit 0
fi
exit 1
EOF
chmod +x "$TMP_ROOT/bin/op"

cat > "$TMP_ROOT/bin/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

[[ -z "${STUB_GH_CALLS:-}" ]] || printf '%s\n' "$*" >>"$STUB_GH_CALLS"

# Lets a case give gh an exit status of its own, 125 included, for the calls
# that carry a token. The keyring probe runs with both names unset and is
# unaffected, so a case can fail the token check and still reach it.
if [[ -n "${STUB_GH_TOKEN_EXIT:-}" && -n "${GH_TOKEN:-}${GITHUB_TOKEN:-}" ]]; then
  exit "$STUB_GH_TOKEN_EXIT"
fi
# The first STUB_GH_TOKEN_TIMEOUTS calls that carry a token end as the bound
# ends a killed one, status 124, counted in STUB_GH_KILLED.
if [[ -n "${STUB_GH_TOKEN_TIMEOUTS:-}" && -n "${GH_TOKEN:-}${GITHUB_TOKEN:-}" ]]; then
  killed=$(( $(cat "$STUB_GH_KILLED" 2>/dev/null || echo 0) + 1 ))
  echo "$killed" >"$STUB_GH_KILLED"
  [[ "$killed" -gt "$STUB_GH_TOKEN_TIMEOUTS" ]] || exit 124
fi

_token_ok() {
  local tok="${GH_TOKEN:-${GITHUB_TOKEN:-}}"
  if [[ -n "$tok" ]]; then
    [[ "$tok" == "ghs_ROUTERBOT123" || "$tok" == "gho_DIRECT456" || "$tok" == "ghs_APPTOKEN" || "$tok" == "dtn_PLACEHOLDER" || "$tok" == "dtn_APPPLACEHOLDER" ]]
    return
  fi
  [[ "${STUB_KEYRING_OK:-0}" == "1" ]]
}

# What gh prints when a GitHub App installation token asks for something only
# a user or a granted permission reaches. A dtn_APP value is a sandbox
# placeholder the proxy swaps for an installation token.
_integration_403() {
  [[ " $* " != *' --include '* ]] || printf 'HTTP/2.0 403 Forbidden\r\nContent-Type: application/json\r\n\r\n'
  echo '{"message":"Resource not accessible by integration","status":"403"}'
  echo "gh: Resource not accessible by integration (HTTP 403)" >&2
  exit 1
}

# What gh 2.103.3 prints for a keyring sign-in it cannot use, by
# STUB_KEYRING_STATE: none stored, or one GitHub no longer accepts.
_keyring_refused() {
  case "${STUB_KEYRING_STATE:-}" in
    absent) echo "You are not logged into any GitHub hosts. To log in, run: gh auth login" >&2 ;;
    invalid) printf '%s\n' "X Failed to log in to github.com account test-user (keyring)" \
      "  - The token in keyring is invalid." >&2 ;;
    *) echo "auth failed" >&2 ;;
  esac
  exit 1
}

case "${1:-}" in
  auth)
    if [[ "${2:-}" == "status" ]]; then
      _token_ok || _keyring_refused
      echo "Logged in"
      exit 0
    fi
    ;;
  api)
    if [[ "${2:-}" == "user" ]]; then
      if [[ "${GH_TOKEN:-}" == ghp_THROTTLED ]]; then
        printf 'HTTP/2.0 403 Forbidden\r\nX-Ratelimit-Remaining: 0\r\n\r\n{"message":"API rate limit exceeded"}\n'
        echo 'gh: API rate limit exceeded (HTTP 403)' >&2
        exit 1
      fi
      [[ "${GH_TOKEN:-}" != ghs_APP* && "${GH_TOKEN:-}" != dtn_APP* ]] || _integration_403 "$@"
      _token_ok || {
        [[ " $* " != *' --include '* ]] || printf 'HTTP/2.0 401 Unauthorized\r\nContent-Type: application/json\r\n\r\n{"message":"Bad credentials"}\n'
        echo "HTTP 401: Bad credentials" >&2
        exit 1
      }
      echo "test-user"
      exit 0
    fi
    if [[ "${2:-}" == "installation/repositories" ]]; then
      # A case can have the bound kill the installation's endpoint alone.
      [[ -z "${STUB_GH_INSTALLATION_TIMEOUT:-}" ]] || exit 124
      _token_ok || _integration_403 "$@"
      echo 24
      exit 0
    fi
    if [[ "${2:-}" == "repos/test-owner/test-repo/labels/test-label" ]]; then
      _token_ok || { echo "HTTP 401: Bad credentials" >&2; exit 1; }
      echo '{"name":"test-label"}'
      exit 0
    fi
    if [[ "${2:-}" == "repos/test-owner/test-repo/issues/42/labels" ]]; then
      _token_ok || { echo "HTTP 401: Bad credentials" >&2; exit 1; }
      echo "updated"
      exit 0
    fi
    ;;
  repo)
    if [[ "${2:-}" == "view" ]]; then
      _token_ok || { echo "HTTP 401: Bad credentials" >&2; exit 1; }
      echo 'test-owner/test-repo'
      exit 0
    fi
    ;;
  pr)
    if [[ "${2:-}" == "view" ]]; then
      _token_ok || { echo "HTTP 401: Bad credentials" >&2; exit 1; }
      echo '{"number":42,"state":"OPEN"}'
      exit 0
    fi
    if [[ "${2:-}" == "edit" ]]; then
      _token_ok || { echo "HTTP 401: Bad credentials" >&2; exit 1; }
      echo "updated"
      exit 0
    fi
    ;;
  issue)
    if [[ "${2:-}" == "view" ]]; then
      _token_ok || { echo "HTTP 401: Bad credentials" >&2; exit 1; }
      echo '{"number":42}'
      exit 0
    fi
    if [[ "${2:-}" == "edit" ]]; then
      _token_ok || { echo "HTTP 401: Bad credentials" >&2; exit 1; }
      echo "updated"
      exit 0
    fi
    ;;
esac
printf 'unexpected gh call: %s\n' "$*" >&2
exit 1
EOF
chmod +x "$TMP_ROOT/bin/gh"

# load_via <lib> <call> [NAME=value...]: <call> in a fresh shell that
# sourced <lib>, under the given environment, from the project directory.
load_via() {
  local lib="$1" call="$2"
  shift 2
  (cd "$TMP_ROOT/repo" && PATH="$TMP_ROOT/bin:$PATH" env "$@" bash -c '
    set -euo pipefail
    source "'"$REPO_ROOT"'/skills/github/scripts/lib/'"$lib"'"
    '"$call"'
  ')
}
load_token() { load_via github-api.sh load_bot_token "$@"; }
# The default ladder, as the orch waiters read it through their own lib.
load_default() { load_via gh-auth.sh 'kendex_github_load_token "$PWD"' "$@"; }

# --- the token-precedence table ------------------------------------------------
# Which token each entry point ends up using, and whether resolving it called
# `op`. A row is `label|world|entry|rc|out|op`:
#   world  `file:<name>` the project .env.local (see project_file), `env:N=V`
#          the caller's environment, `keyring` a gh that accepts keyring auth,
#          `settings:dup` a kendex.settings.toml the loader refuses
#   entry  token (load_bot_token through the library), default
#          (kendex_github_load_token's default ladder, the orch waiters' path),
#          label-add and label-remove (the command scripts directly), or
#          router:<subcommand>, router:bot-token-json for bot-token's JSON
#   out    the entry point's stdout, reduced: a token as it stands, `NAME=token`
#          for load_bot_token, a pr-view answer as `pr=<number>`, an error
#          answer as `status=<status>`
#   op     how many times the row called `op`
project_file() {
  case "$1" in
    bot-op) printf 'GH_BOT_TOKEN=op://vault/github/bot\n' ;;
    user-op) printf 'GH_TOKEN=op://vault/github/user\n' ;;
    user-op+bot-op) printf 'GH_TOKEN=op://vault/github/user\nGH_BOT_TOKEN=op://vault/github/bot\n' ;;
    bot-router) printf 'GH_BOT_TOKEN=ghs_ROUTERBOT123\n' ;;
    bot-file) printf 'GH_BOT_TOKEN=ghs_FILEBOT123\n' ;;
    no-token) printf '# no GitHub token\n' ;;
    -) ;;
    *) echo "UNKNOWN-FILE: $1" >&2; exit 2 ;;
  esac
}

W_ENV=()
W_FILE=-
W_SETTINGS=0
build_world() {
  local w
  W_ENV=()
  W_FILE=-
  W_SETTINGS=0
  for w in "$@"; do
    case "$w" in
      file:*) W_FILE="${w#file:}" ;;
      env:*) W_ENV+=("${w#env:}") ;;
      keyring) W_ENV+=("STUB_KEYRING_OK=1") ;;
      settings:dup) W_SETTINGS=1 ;;
      -) ;;
      *) echo "UNKNOWN-WORD: $w" >&2; exit 2 ;;
    esac
  done
  rm -f "$TMP_ROOT/repo/.env.local" "$TMP_ROOT/repo/kendex.settings.toml" "$TMP_ROOT/op.calls"
  [[ "$W_FILE" == - ]] || project_file "$W_FILE" >"$TMP_ROOT/repo/.env.local"
  [[ "$W_SETTINGS" == 0 ]] || printf '[env]\nDUP = "a"\nDUP = "b"\n' >"$TMP_ROOT/repo/kendex.settings.toml"
}

run_entry() {
  local entry="$1" rc=0 out
  local -a cmd
  case "$entry" in
    token) out=$(load_token ${W_ENV[@]+"${W_ENV[@]}"} 2>/dev/null) || rc=$? ;;
    default) out=$(load_default ${W_ENV[@]+"${W_ENV[@]}"} 2>/dev/null) || rc=$? ;;
  esac
  if [[ "$entry" == token || "$entry" == default ]]; then
    printf 'rc=%s out=%s op=%s' "$rc" "$(out_text "$out")" "$(op_calls)"
    return
  fi
  case "$entry" in
    label-add) cmd=("$REPO_ROOT/skills/github/scripts/commands/label-add.sh" 42 test-label) ;;
    label-remove) cmd=("$REPO_ROOT/skills/github/scripts/commands/label-remove.sh" 42 test-label) ;;
    router:pr-edit-body) cmd=("$REPO_ROOT/skills/github/scripts/github.sh" -C "$TMP_ROOT/repo" pr-edit-body 42 --body-file "$TMP_ROOT/pr-body.md") ;;
    router:pr-view) cmd=("$REPO_ROOT/skills/github/scripts/github.sh" -C "$TMP_ROOT/repo" pr-view --json "number,state") ;;
    pr-view) cmd=("$REPO_ROOT/skills/github/scripts/commands/pr-view.sh" --json "number,state") ;;
    router:bot-token) cmd=("$REPO_ROOT/skills/github/scripts/github.sh" -C "$TMP_ROOT/repo" bot-token --format=text) ;;
    router:bot-token-json) cmd=("$REPO_ROOT/skills/github/scripts/github.sh" -C "$TMP_ROOT/repo" bot-token) ;;
    router:*) cmd=("$REPO_ROOT/skills/github/scripts/github.sh" -C "$TMP_ROOT/repo" "${entry#router:}" 42 test-label) ;;
    *) echo "UNKNOWN-ENTRY: $entry" >&2; exit 2 ;;
  esac
  out=$( (cd "$TMP_ROOT/repo" && PATH="$TMP_ROOT/bin:$PATH" env ${W_ENV[@]+"${W_ENV[@]}"} "${cmd[@]}" 2>/dev/null) ) || rc=$?
  printf 'rc=%s out=%s op=%s' "$rc" "$(out_text "$out")" "$(op_calls)"
}

# A JSON answer renders as its own field; anything else stands as it is.
out_text() {
  local number status
  number="$(jq -r '.number // empty' <<<"$1" 2>/dev/null || true)"
  [[ -z "$number" ]] || { printf 'pr=%s' "$number"; return; }
  status="$(jq -r '.status // empty' <<<"$1" 2>/dev/null || true)"
  [[ -z "$status" ]] || { printf 'status=%s' "$status"; return; }
  printf '%s' "${1:--}"
}
# BSD wc right-aligns its count in a fixed-width field, so the blanks come off.
op_calls() {
  [[ -f "$TMP_ROOT/op.calls" ]] || { printf '0'; return; }
  wc -l <"$TMP_ROOT/op.calls" | tr -d ' '
}

run_table() {
  local title="$1" rows="$2" n=0 label world entry rc out op got row field
  echo "=== $title ==="
  while IFS= read -r row; do
    [[ -n "$row" ]] || continue
    IFS='|' read -r label world entry rc out op <<<"$row"
    for field in "$label" "$world" "$entry" "$rc" "$out" "$op"; do
      [[ -n "$field" ]] || { printf 'a row with an empty field asserts nothing: %s\n' "$row" >&2; exit 1; }
    done
    n=$((n + 1))
    # shellcheck disable=SC2086
    build_world $world
    got="$(run_entry "$entry")"
    # A rendering aid for writing rows; the run is refused after the loop.
    if [[ "${GITHUB_TABLE_PROBE:-}" == 1 ]]; then
      printf '%s => %s\n' "$label" "$got"
      continue
    fi
    assert_eq "$got" "rc=$rc out=$out op=$op" "$label"
  done <<<"$rows"
  [[ "$((PASS + FAIL))" -gt 0 ]] || { echo "no row was asserted (a probe run renders rows instead)" >&2; exit 2; }
}

printf '%s\n' 'body text' >"$TMP_ROOT/pr-body.md"
run_table "which token wins, and what it costs" "\
a resolved GH_TOKEN beats an op reference in the project file, without calling op|file:bot-op env:GH_TOKEN=ghp_ENV123|token|0|GH_TOKEN=ghp_ENV123|0
a resolved GITHUB_TOKEN does too|file:bot-op env:GITHUB_TOKEN=gho_ENV456|token|0|GITHUB_TOKEN=gho_ENV456|0
a resolved GH_BOT_TOKEN does too|file:bot-op env:GH_BOT_TOKEN=ghs_ENVBOT789|token|0|GH_BOT_TOKEN=ghs_ENVBOT789|0
the bot token outranks the user token for the bot loader|file:bot-op env:GH_TOKEN=ghp_USER123 env:GH_BOT_TOKEN=ghs_BOT123|token|0|GH_BOT_TOKEN=ghs_BOT123|0
the router reports a resolved GH_BOT_TOKEN configured|file:bot-op env:GH_BOT_TOKEN=ghs_ROUTERBOT123|router:bot-token|0|configured (GH_BOT_TOKEN)|0
the router names the GH_BOT_TOKEN reference it resolved, not the GH_TOKEN it copied it into|file:no-token env:GH_BOT_TOKEN=op://vault/github/bot|router:bot-token-json|0|{\"configured\": true, \"valid\": true, \"source\": \"GH_BOT_TOKEN\"}|1
the router names GH_TOKEN as the source when no GH_BOT_TOKEN is set|file:no-token env:GH_TOKEN=dtn_PLACEHOLDER|router:bot-token-json|0|{\"configured\": true, \"valid\": true, \"source\": \"GH_TOKEN\"}|0
the router promotes GH_BOT_TOKEN over GITHUB_TOKEN|file:bot-op env:GH_BOT_TOKEN=ghs_ROUTERBOT123 env:GITHUB_TOKEN=gho_OTHERUSER|router:pr-view|0|pr=42|0
an inherited GH_BOT_TOKEN outranks the project's own GH_TOKEN reference|file:user-op+bot-op env:GH_BOT_TOKEN=ghs_ROUTERBOT123|router:pr-view|0|pr=42|0
a direct GITHUB_TOKEN outranks an unresolved GH_TOKEN, which is never resolved|file:bot-op env:GH_TOKEN=op://vault/github/user env:GITHUB_TOKEN=gho_DIRECT456|router:pr-view|0|pr=42|0
an unresolved GH_TOKEN is attempted once, then the keyring answers|file:user-op keyring|router:pr-view|0|pr=42|1
label-add takes the same fallback|file:user-op keyring env:GH_TOKEN=op://vault/github/user|label-add|0|updated|1
label-remove takes it for GITHUB_TOKEN too|file:user-op keyring env:GITHUB_TOKEN=op://vault/github/user|label-remove|0|updated|1
pr-edit-body takes it through the router|file:no-token keyring env:GH_TOKEN=op://vault/github/user|router:pr-edit-body|0|updated|1
a direct project token reaches label-add without op|file:bot-router|label-add|0|updated|0
and label-remove|file:bot-router|label-remove|0|updated|0
and label-add through the router|file:bot-router|router:label-add|0|updated|0
and label-remove through the router|file:bot-router|router:label-remove|0|updated|0
a selected GH_BOT_TOKEN gh rejects is an auth error, not a keyring fallback|file:no-token keyring env:GH_BOT_TOKEN=ghs_BADBOT|router:pr-view|3|status=auth_error|0
a project op reference resolves when no environment token exists|file:bot-op|token|0|GH_BOT_TOKEN=ghs_RESOLVED123|1
a direct project token beats an inherited op reference, which is never resolved|file:bot-file env:GH_TOKEN=op://vault/github/main|token|0|GH_BOT_TOKEN=ghs_FILEBOT123|0
a resolved name later in the ladder beats an unresolved one before it|file:no-token env:GH_TOKEN=op://vault/github/user env:GITHUB_TOKEN=gho_DIRECT456|token|0|GITHUB_TOKEN=gho_DIRECT456|0
a reference op cannot resolve leaves the bot token unconfigured, never a raw op:// value, having tried once|file:no-token env:GH_BOT_TOKEN=op://vault/github/missing|token|0|-|1
the default ladder reads GITHUB_TOKEN when it is the only name set|file:no-token env:GITHUB_TOKEN=gho_ONLYTHIS456|default|0|gho_ONLYTHIS456|0
a refused settings file does not discard the token the environment supplied|file:no-token settings:dup env:GH_TOKEN=ghp_GOODENV111|default|0|ghp_GOODENV111|0
an op reference in the environment still lets the file's direct token win, unresolved|file:bot-file env:GH_TOKEN=op://vault/github/user|default|0|ghs_FILEBOT123|0
a vault value that is not a token is refused, never handed on|file:no-token env:GH_TOKEN=op://vault/github/garbage|default|1|-|1
the default ladder takes GH_TOKEN over GH_BOT_TOKEN, where the bot loader takes the bot|file:no-token env:GH_TOKEN=ghp_USER123 env:GH_BOT_TOKEN=ghs_BOT123|default|0|ghp_USER123|0
an installation token refused on the user endpoint as an integration passes on its installation's own|file:no-token env:GH_TOKEN=ghs_APPTOKEN|router:pr-view|0|pr=42|0
an installation token refused as an integration on both endpoints is an auth error|file:no-token env:GH_TOKEN=ghs_APPDENIED|router:pr-view|3|status=auth_error|0
a value with no known prefix that authenticates is selected|file:no-token env:GH_TOKEN=dtn_PLACEHOLDER|default|0|dtn_PLACEHOLDER|0
"
rm -f "$TMP_ROOT/repo/.env.local" "$TMP_ROOT/repo/kendex.settings.toml"

# --- what one read asks GitHub ------------------------------------------------
# The router validates the token it selects once, and the command script it
# execs reuses that result, so a read costs one validation and its own
# request. A row is `label|world|entry|rc|out|requests`, the first five as in
# the table above and requests the gh calls in order: `user` and
# `installation` the two validation endpoints, `keyring` the keyring probe,
# `pr-view` the read itself.
requests() {
  local out="" line kind
  while IFS= read -r line; do
    case "$line" in
      "api user --include --jq .login") kind=user ;;
      "api installation/repositories --include --jq .total_count") kind=installation ;;
      "auth status") kind=keyring ;;
      "pr view "*) kind=pr-view ;;
      *) kind="other:$line" ;;
    esac
    out="$out,$kind"
  done <"$TMP_ROOT/requests.calls"
  [[ -n "$out" ]] && printf '%s' "${out#,}" || printf -- '-'
}
echo "=== what one read asks GitHub ==="
while IFS='|' read -r label world entry rc out want; do
  [[ -n "$label" ]] || continue
  for field in "$world" "$entry" "$rc" "$out" "$want"; do
    [[ -n "$field" ]] || { printf 'a row with an empty field asserts nothing: %s\n' "$label" >&2; exit 1; }
  done
  # shellcheck disable=SC2086
  build_world $world
  W_ENV+=("STUB_GH_CALLS=$TMP_ROOT/requests.calls")
  : >"$TMP_ROOT/requests.calls"
  got="$(run_entry "$entry")"
  assert_eq "${got% op=*} requests=$(requests)" "rc=$rc out=$out requests=$want" "$label"
done <<<"\
an installation placeholder through the router is validated once, then read|file:no-token env:GH_TOKEN=dtn_APPPLACEHOLDER|router:pr-view|0|pr=42|user,installation,pr-view
an installation token through the router is too|file:no-token env:GH_TOKEN=ghs_APPTOKEN|router:pr-view|0|pr=42|user,installation,pr-view
a placeholder the user endpoint accepts costs that one request|file:no-token env:GH_TOKEN=dtn_PLACEHOLDER|router:pr-view|0|pr=42|user,pr-view
an invalid placeholder is asked again by the command and fails closed|file:no-token env:GH_TOKEN=dtn_BADPLACEHOLDER|router:pr-view|3|status=auth_error|user,user,keyring,user
a refused value two names hold is asked once by the router|file:no-token env:GH_TOKEN=dtn_BADPLACEHOLDER env:GITHUB_TOKEN=dtn_BADPLACEHOLDER|router:pr-view|3|status=auth_error|user,user,keyring,user
an installation token both endpoints refuse is not recorded, so the keyring answers|file:no-token keyring env:GH_TOKEN=ghs_APPDENIED|router:pr-view|0|pr=42|user,installation,keyring,keyring,pr-view
a command run directly validates the value itself|file:no-token env:GH_TOKEN=dtn_APPPLACEHOLDER|pr-view|0|pr=42|user,installation,pr-view
a recorded validation of another value does not stand for this one|file:no-token env:GH_TOKEN=dtn_APPPLACEHOLDER env:KENDEX_GITHUB_VALIDATED_TOKEN=dtn_OTHERVALUE|pr-view|0|pr=42|user,installation,pr-view
"

# The op-retry project-env load stays best-effort (|| true) for token
# ABSENCE, but its stderr is open: a refused settings load must surface the
# loader's ::error instead of a bare no-token failure blaming auth.
rm -f "$TMP_ROOT/repo/.env.local"
printf '[env]\nDUP = "a"\nDUP = "b"\n' > "$TMP_ROOT/repo/kendex.settings.toml"
rc=0
output=$( (cd "$TMP_ROOT/repo" && PATH="$TMP_ROOT/bin:$PATH" bash -c '
  source "'"$REPO_ROOT"'/skills/github/scripts/lib/gh-auth.sh"
  kendex_github_load_token "$PWD"
') 2>"$TMP_ROOT/load-refused.err" ) || rc=$?
assert_eq "$rc" "1" "a refused settings load still reports no token (absence stays best-effort)"
if grep -q "assigned more than once" "$TMP_ROOT/load-refused.err"; then
  PASS=$((PASS + 1))
  printf '  ok    the refused settings load surfaces its diagnostic on the no-token path\n'
else
  FAIL=$((FAIL + 1))
  printf '  FAIL  the refused settings load surfaces its diagnostic on the no-token path\n        stderr: %s\n' "$(cat "$TMP_ROOT/load-refused.err")"
fi
rm -f "$TMP_ROOT/repo/kendex.settings.toml"

# A token assigned BEFORE the bad line must not be selected off the partial
# read: the loader stops before .env.local, so the stale committed token
# would beat the personal override that outranks it. On a FAILED load no
# project-file token is picked up at all — keyring/env auth decides.
printf '[env]\nGH_TOKEN = "ghp_PartialCommitted111"\nDUP = "a"\nDUP = "b"\n' > "$TMP_ROOT/repo/kendex.settings.toml"
printf 'GH_TOKEN=ghp_LocalOverride222\n' > "$TMP_ROOT/repo/.env.local"
rc=0
output=$( (cd "$TMP_ROOT/repo" && PATH="$TMP_ROOT/bin:$PATH" bash -c '
  source "'"$REPO_ROOT"'/skills/github/scripts/lib/gh-auth.sh"
  kendex_github_load_token "$PWD"
') 2>"$TMP_ROOT/partial-token.err" ) || rc=$?
assert_eq "$rc" "1" "a FAILED load selects no project token (a partial read would invert precedence)"
assert_eq "$output" "" "no token from the partial read escapes kendex_github_load_token"
if grep -q "assigned more than once" "$TMP_ROOT/partial-token.err"; then
  PASS=$((PASS + 1))
  printf '  ok    the partial-read bail keeps the loader diagnostic on stderr\n'
else
  FAIL=$((FAIL + 1))
  printf '  FAIL  the partial-read bail keeps the loader diagnostic on stderr\n        stderr: %s\n' "$(cat "$TMP_ROOT/partial-token.err")"
fi

# Through github-api.sh's load_bot_token (the pr-create/pr-merge path,
# both errexit callers) a REJECTED load is a loud failure, never an empty
# not-configured success: empty means "mutate as the current user", and a
# settings defect must not switch the GitHub identity.
rc=0
output=$(load_token 2>"$TMP_ROOT/partial-bot.err") || rc=$?
assert_eq "$rc" "1" "load_bot_token fails LOUD on a rejected settings load (no current-user fallback)"
assert_eq "$output" "" "no token text escapes the rejected load"
if grep -q "assigned more than once" "$TMP_ROOT/partial-bot.err"; then
  PASS=$((PASS + 1))
  printf '  ok    load_bot_token keeps the loader diagnostic on stderr\n'
else
  FAIL=$((FAIL + 1))
  printf '  FAIL  load_bot_token keeps the loader diagnostic on stderr\n        stderr: %s\n' "$(cat "$TMP_ROOT/partial-bot.err")"
fi
if grep -q "refusing the current-user fallback" "$TMP_ROOT/partial-bot.err"; then
  PASS=$((PASS + 1))
  printf '  ok    the refusal names the identity fallback it is preventing\n'
else
  FAIL=$((FAIL + 1))
  printf '  FAIL  the refusal names the identity fallback it is preventing\n        stderr: %s\n' "$(cat "$TMP_ROOT/partial-bot.err")"
fi
rm -f "$TMP_ROOT/repo/kendex.settings.toml" "$TMP_ROOT/repo/.env.local"

# The prologue sanitizer runs ahead of every subcommand, and its checks are
# bounded. A bound the runner cannot read answers 125 having invoked nothing —
# not the 124 the timeout arm reads — and the keyring probe under the same
# bound answers 125 too, so the function could reach its unconditional
# `return 0` with gh never called: an auth guard reporting a token sound
# having looked at nothing, and a bad token surviving into every later call.
sanitize_run() { # env-assignment... — writes sanitize.calls and sanitize.err
  : >"$TMP_ROOT/sanitize.calls"
  (cd "$TMP_ROOT/repo" && PATH="$TMP_ROOT/bin:$PATH" \
    env STUB_GH_CALLS="$TMP_ROOT/sanitize.calls" STUB_KEYRING_OK=1 \
      GH_TOKEN=ghp_BADENV "$@" bash -c '
        source "'"$REPO_ROOT"'/skills/github/scripts/lib/gh-auth.sh"
        kendex_github_sanitize_gh_env
      ') 2>"$TMP_ROOT/sanitize.err"
}
gh_reached() { [[ -s "$TMP_ROOT/sanitize.calls" ]] && echo invoked || echo silent; }

sanitize_run
assert_eq "$(gh_reached)" "invoked" "a readable bound puts the token in front of gh"
assert_contains "$(cat "$TMP_ROOT/sanitize.err")" \
  "unsetting them and using gh keyring auth" \
  "and a token gh rejects is dropped for the keyring, out loud"

sanitize_run KENDEX_GITHUB_AUTH_TIMEOUT=2.55
assert_eq "$(gh_reached)" "silent" "an unreadable bound reaches no gh call at all"
assert_contains "$(cat "$TMP_ROOT/sanitize.err")" "'2.55'" \
  "and the run names the bound it could not read rather than passing silently"

# 125 is also gh's own to return. The runner hands the wrapped command's
# status back unchanged, so reading 125 as proof the bound was unreadable
# tells an operator to fix a setting that is fine and leaves the token
# unchecked on a failure that was really gh's.
sanitize_run STUB_GH_TOKEN_EXIT=125
assert_contains "$(cat "$TMP_ROOT/sanitize.err")" \
  "unsetting them and using gh keyring auth" \
  "a gh that exits 125 under a readable bound is an ordinary auth failure"

# gh-auth-ladder, the credential a long-running reader starts under: a check
# the bound killed (124) says nothing against the env token, so the ladder
# asks it once more, and only once, before it drops the token. The sanitize
# check ahead of it meets the first killed check and keeps the token.
ladder_run() { # TIMEOUTS — the exit status and the token checks gh answered
  local rc=0
  : >"$TMP_ROOT/ladder.calls"
  rm -f "$TMP_ROOT/ladder.killed"
  (cd "$TMP_ROOT/repo" && PATH="$TMP_ROOT/bin:$PATH" \
    env STUB_GH_CALLS="$TMP_ROOT/ladder.calls" STUB_GH_TOKEN_TIMEOUTS="$1" \
      STUB_GH_KILLED="$TMP_ROOT/ladder.killed" GH_TOKEN=dtn_PLACEHOLDER \
      bash "$REPO_ROOT/skills/github/scripts/gh-auth-ladder" --project "$TMP_ROOT/repo") \
    >"$TMP_ROOT/ladder.out" 2>"$TMP_ROOT/ladder.err" || rc=$?
  printf 'rc=%s checks=%s' "$rc" "$(grep -c '^api user' "$TMP_ROOT/ladder.calls")"
}
assert_eq "$(ladder_run 2)|$(head -1 "$TMP_ROOT/ladder.out")" "rc=0 checks=3|GH_TOKEN=dtn_PLACEHOLDER" \
  "the ladder asks an env token the bound killed once more, and selects it"
assert_eq "$(ladder_run 3)|$(tail -1 "$TMP_ROOT/ladder.err")" \
  "rc=2 checks=3|gh-auth-ladder: auth-failed service=github env=unreadable bot-token=absent" \
  "a re-ask the bound kills too drops the token, never asked a third time"

# The ladder's refusal, its last line, names each source it tried with the
# class of that source's failure, the keyring only where it was asked, and
# never a value, an account or what GitHub answered.
ladder_refusal() { # env-assignment... — the exit status and the last line on stderr
  local rc=0
  (cd "$TMP_ROOT/repo" && PATH="$TMP_ROOT/bin:$PATH" env "$@" \
      bash "$REPO_ROOT/skills/github/scripts/gh-auth-ladder" --project "$TMP_ROOT/repo") \
    >"$TMP_ROOT/ladder.out" 2>"$TMP_ROOT/ladder.err" || rc=$?
  printf 'rc=%s|%s' "$rc" "$(tail -1 "$TMP_ROOT/ladder.err")"
}
ladder_said() { # the planted values and answers the ladder's stderr repeats
  grep -o -E 'ghp_[A-Z0-9]+|dtn_[A-Z]+|op://[a-z/]+|test-user|Bad credentials|not accessible|not logged|is invalid' \
    "$TMP_ROOT/ladder.err" | sort -u | tr '\n' ' '
}
assert_eq "$(ladder_refusal GH_TOKEN=ghp_REVOKED111 STUB_KEYRING_STATE=absent)|$(ladder_said)" \
  "rc=2|gh-auth-ladder: auth-failed service=github env=expired keyring=absent bot-token=absent|" \
  "an env token GitHub answers 401 is expired, a keyring with no sign-in absent"
assert_eq "$(ladder_refusal GH_TOKEN=ghp_THROTTLED STUB_KEYRING_STATE=absent)|$(ladder_said)" \
  "rc=2|gh-auth-ladder: auth-failed service=github env=unreadable keyring=absent bot-token=absent|" \
  "a throttled credential gives the watch no expired-token renewal instruction"
assert_eq "$(ladder_refusal GH_TOKEN=dtn_APPDENIED STUB_KEYRING_STATE=invalid GH_BOT_TOKEN=op://vault/github/missing)|$(ladder_said)" \
  "rc=2|gh-auth-ladder: auth-failed service=github env=refused keyring=expired bot-token=unreadable|" \
  "a token both endpoints answer 403 is refused, an invalid keyring expired, an unresolved reference unreadable"
assert_eq "$(ladder_refusal GH_TOKEN=dtn_APPDENIED STUB_GH_INSTALLATION_TIMEOUT=1 STUB_KEYRING_STATE=absent)|$(ladder_said)" \
  "rc=2|gh-auth-ladder: auth-failed service=github env=unreadable bot-token=absent|" \
  "an installation token whose own endpoint the bound kills is unreadable, not refused"
assert_eq "$(ladder_refusal STUB_KEYRING_STATE=invalid GH_BOT_TOKEN=ghp_BOTREVOKED)|$(ladder_said)" \
  "rc=2|gh-auth-ladder: auth-failed service=github env=absent keyring=expired bot-token=expired|" \
  "with no env token the keyring is asked silently, and a bot token GitHub answers 401 is expired"
assert_eq "$(ladder_refusal GH_BOT_TOKEN=dtn_BOTREFUSED STUB_KEYRING_STATE=absent)|$(ladder_said)" \
  "rc=2|gh-auth-ladder: auth-failed service=github env=absent keyring=absent bot-token=expired|" \
  "a bot value the selection's own check refuses keeps that check's class, not absent"
file_bot_refused() {
  printf 'GH_BOT_TOKEN=dtn_APPDENIED\n' > "$TMP_ROOT/repo/.env.local"
  assert_eq "$(ladder_refusal STUB_KEYRING_STATE=absent)|$(ladder_said)" \
    "rc=2|gh-auth-ladder: auth-failed service=github env=absent keyring=absent bot-token=refused|" \
    "a refused bot token from the project's private env file keeps its class"
  rm -f "$TMP_ROOT/repo/.env.local"
}
file_bot_refused
assert_eq "$(ladder_refusal GH_BOT_TOKEN=op://vault/github/garbage STUB_KEYRING_STATE=absent)|$(ladder_said)" \
  "rc=2|gh-auth-ladder: auth-failed service=github env=absent keyring=absent bot-token=expired|" \
  "a resolved reference GitHub refuses keeps the check's class"
printf '[env]\nDUP = "a"\nDUP = "b"\n' > "$TMP_ROOT/repo/kendex.settings.toml"
assert_eq "$(ladder_refusal STUB_KEYRING_STATE=absent)|$(grep -c 'assigned more than once' "$TMP_ROOT/ladder.err")" \
  "rc=2|gh-auth-ladder: auth-failed service=github env=absent keyring=absent bot-token=unreadable|1" \
  "env files that cannot be read leave the bot token unreadable, the loader's diagnostic ahead of the refusal"
rm -f "$TMP_ROOT/repo/kendex.settings.toml"

# The same collision on the op side. The status is what github-api.sh branches
# on, so calling op's own 125 a bad setting suppresses the "Run: op signin"
# advice for a resolution that really was attempted and really did fail.
op_error_type() { # env-assignment... — the resolver's error type on stdout
  (cd "$TMP_ROOT/repo" && PATH="$TMP_ROOT/bin:$PATH" env "$@" bash -c '
      source "'"$REPO_ROOT"'/skills/github/scripts/lib/gh-auth.sh"
      kendex_github_resolve_op_reference_to_var "op://vault/github/bot" "GitHub token" tok || true
      printf "%s" "${KENDEX_GITHUB_TOKEN_ERROR_TYPE:-}"
    ') 2>/dev/null
}

assert_eq "$(op_error_type STUB_OP_EXIT=125)" "token_resolution_failed" \
  "an op that exits 125 under a readable bound is an ordinary resolution failure"
assert_eq "$(op_error_type KENDEX_GITHUB_OP_TIMEOUT=2.55)" "token_resolution_bad_timeout" \
  "and an unreadable KENDEX_GITHUB_OP_TIMEOUT still names the setting it named before"

echo
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
