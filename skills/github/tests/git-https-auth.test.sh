#!/usr/bin/env bash
# git-https-auth: git runs with a per-process credential helper and HTTPS
# rewrites when the repository's remote is a GitHub SSH URL (scp, ssh:// or
# a host alias) and gh auth holds; an HTTPS or non-GitHub remote, a disabled
# fallback, a failing gh auth or an unreadable auth bound leave git alone,
# the bound named on stderr. Under a read token file an HTTPS github.com
# remote gets the helper with no gh auth probe, and every call reaching
# https://github.com/ an empty extraheader in place of an inherited one.
# Nothing is persisted into the repository.
#
# A row is `label|remote|env|helper|rewrites|header|err`:
#   remote    the repository's origin: `ssh` (git@github.com:), `alias`
#             (git@github-vg-claude:), `sshurl` (ssh://git@github-vg-claude:443/),
#             `https`, `local` (a path)
#   env       `mode:<never|always|bogus>` the fallback mode, `auth:fail`,
#             `token:<t>` an env token gh refuses, `bound:<v>` (the auth
#             bound the caller sets), `read` (ORCH_GH_READ_TOKEN_FILE set),
#             `header` (the global config carries an admin's github.com
#             extraheader, as fleet provisioning copied it), `-` for none
#   helper    credential.helper as the wrapped git sees it, every entry in
#             order: `reset` for the empty entry that drops an ambient
#             helper, `gh` for the gh helper; `-` when unset
#   rewrites  every url.https://github.com/.insteadOf the wrapped git sees,
#             joined by `,`; `-` for none
#   header    the extraheader git resolves for https://github.com/owner/repo.git
#             in the wrapped git, by git's own URL matching: `inherited` for
#             the admin's header, `reset` for the empty value that drops it,
#             `-` when none applies
#   err       stderr's distinct lines: an unreadable bound as `bound=<v>`
#             (the value the refusal names), gh's own line verbatim; `-`
# Every row also pins that the wrapper exited 0 (`rc=0`), that the wrapped
# git ran against the row's repository (`repo=<remote>`: a private config
# value seeded when the repository is built, which a wrapper returning
# without running git cannot produce), and that the repository's own config
# holds no temporary key after the run (`persisted=0` counts
# credential.helper, the rewrite and the extraheader).
set -euo pipefail

# A suite running from inside a git hook inherits GIT_DIR, GIT_COMMON_DIR,
# GIT_WORK_TREE and GIT_INDEX_FILE, which take precedence over `git -C` and
# would configure the real repository; the caller's bound would alter every
# row that sets none.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE KENDEX_GITHUB_AUTH_TIMEOUT KENDEX_GITHUB_GIT_HTTPS_FALLBACK ORCH_GH_READ_TOKEN_FILE ORCH_GH_PUSH_TOKEN_FILE

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/gh-stub.sh
source "$TEST_DIR/lib/gh-stub.sh"
gh_stub_isolate_auth
REPO_ROOT="$(cd "$TEST_DIR/../../.." && pwd)"
GIT_HELPER="$REPO_ROOT/skills/github/scripts/git-https-auth"
mkdir -p "$REPO_ROOT/tmp"
TMP_ROOT="$(mktemp -d "$REPO_ROOT/tmp/git-https-auth.XXXXXX")" || { echo 'git-https-auth: scratch=mktemp-failed' >&2; exit 1; }
[[ -d "$TMP_ROOT" && ! -L "$TMP_ROOT" ]] || { echo 'git-https-auth: scratch=not-a-directory' >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo 'git-https-auth: scratch=resolve-failed' >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT
PASS=0
FAIL=0

assert_eq() {
  local got="$1" want="$2" label="$3"
  if [[ "$got" == "$want" ]]; then
    PASS=$((PASS + 1))
    printf '  ok    %s\n' "$label"
  else
    FAIL=$((FAIL + 1))
    printf '  FAIL  %s\n        want: %s\n        got:  %s\n' "$label" "$want" "$got"
  fi
}

mkdir -p "$TMP_ROOT/bin"
cat >"$TMP_ROOT/bin/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
case "${1:-} ${2:-}" in
  "auth status")
    [[ "${STUB_GH_AUTH_OK:-1}" == 1 ]] || { echo "not logged in" >&2; exit 1; }
    echo "Logged in"; exit 0 ;;
  "auth git-credential")
    [[ -n "${STUB_SELECTOR_LOG:-}" ]] || exit 0
    # Fleet's confirmed selector contract: credential fill refuses an empty
    # or unreadable selected file, even when ambient credentials exist.
    if [[ ! -r "${ORCH_GH_READ_TOKEN_FILE:-}" || ! -s "${ORCH_GH_READ_TOKEN_FILE:-}" ]]; then
      printf 'refused\n' >>"$STUB_SELECTOR_LOG"
      exit 71
    fi
    printf 'credential:%s\n' "$ORCH_GH_READ_TOKEN_FILE" >>"$STUB_SELECTOR_LOG"
    printf 'username=fixture\npassword=synthetic-marker\n'
    exit 0 ;;
  "api user")
    if [[ "${STUB_SELECTOR_HOOK:-}" == 1 ]]; then
      printf 'hook:%s\n' "${ORCH_GH_READ_TOKEN_FILE:-}" >>"$STUB_SELECTOR_LOG"
    fi
    [[ "${STUB_GH_AUTH_OK:-1}" == 1 ]] || { echo "HTTP 401: Bad credentials" >&2; exit 1; }
    echo test-user; exit 0 ;;
esac
printf 'unexpected gh call: %s\n' "$*" >&2
exit 1
EOF
chmod +x "$TMP_ROOT/bin/gh"

printf 'read-token\n' >"$TMP_ROOT/read-token"
printf '[http "https://github.com/"]\n\textraheader = AUTHORIZATION: basic admin\n' >"$TMP_ROOT/inherited.gitconfig"

# --- the repositories ------------------------------------------------------------
repo_of() {
  local repo="$TMP_ROOT/repos/$1"
  [[ -d "$repo" ]] && { printf '%s' "$repo"; return; }
  mkdir -p "$repo"
  git -C "$repo" init -q -b main
  git -C "$repo" config gc.auto 0
  git -C "$repo" config maintenance.auto false
  git -C "$repo" config kendex.probe "$1"
  # An alias, so the probe URL is no argument the wrapper reads.
  git -C "$repo" config alias.probe-header 'config --get-urlmatch http.extraheader https://github.com/owner/repo.git'
  case "$1" in
    ssh) git -C "$repo" remote add origin git@github.com:owner/repo.git ;;
    alias) git -C "$repo" remote add vg-claude git@github-vg-claude:owner/repo.git ;;
    sshurl) git -C "$repo" remote add vg-claude ssh://git@github-vg-claude:443/owner/repo.git ;;
    https) git -C "$repo" remote add origin https://github.com/owner/repo.git ;;
    local) git -C "$repo" remote add origin "$TMP_ROOT/repos/origin.git" ;;
    *) echo "UNKNOWN-REMOTE: $1" >&2; exit 2 ;;
  esac
  printf '%s' "$repo"
}

# --- the world ------------------------------------------------------------------
W_ENV=()
build() {
  local w
  W_ENV=()
  for w in "$@"; do
    case "$w" in
      mode:*) W_ENV+=("KENDEX_GITHUB_GIT_HTTPS_FALLBACK=${w#mode:}") ;;
      auth:fail) W_ENV+=(STUB_GH_AUTH_OK=0) ;;
      token:*) W_ENV+=("GH_TOKEN=${w#token:}") ;;
      bound:*) W_ENV+=("KENDEX_GITHUB_AUTH_TIMEOUT=${w#bound:}") ;;
      read) W_ENV+=("ORCH_GH_READ_TOKEN_FILE=$TMP_ROOT/read-token") ;;
      header) W_ENV+=("GIT_CONFIG_GLOBAL=$TMP_ROOT/inherited.gitconfig") ;;
      -) ;;
      *) echo "UNKNOWN-WORD: $w" >&2; exit 2 ;;
    esac
  done
}

# The wrapped git, asked to list its config: git answers with exit 0 with or
# without the keys, so a wrapper that stops before running git is its own
# status rather than an empty answer.
wrapped() { # repo git-args...
  local repo="$1"
  shift
  PATH="$TMP_ROOT/bin:$PATH" GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null \
    env -u GH_TOKEN -u GITHUB_TOKEN -u GH_BOT_TOKEN ${W_ENV[@]+"${W_ENV[@]}"} \
    "$GIT_HELPER" -C "$repo" "$@" 2>>"$TMP_ROOT/stderr"
}

# The extraheader the wrapped git resolves for the probe URL; get-urlmatch
# exits 1 when no value applies, any other failure is its status.
header_of() { # repo
  local value rc
  value="$(wrapped "$1" probe-header)" && rc=0 || rc=$?
  case "$rc:$value" in
    0:) printf reset ;;
    "0:AUTHORIZATION: basic admin") printf inherited ;;
    1:) printf -- - ;;
    *) printf 'rc=%s:%s' "$rc" "$value" ;;
  esac
}

# Every value of one key in a `config --list` listing, in order.
values_of() { # key
  awk -v key="$1" -F= '$1 == key { print substr($0, length(key) + 2) }'
}

err_text() {
  local line out=""
  [[ -s "$TMP_ROOT/stderr" ]] || { printf -- '-'; return; }
  while IFS= read -r line; do
    case "$line" in
      *"' is not a number of seconds"*) line="${line#*\'}"; out="$out;bound=${line%%\'*}" ;;
      *) out="$out;$line" ;;
    esac
  done < <(sort -u "$TMP_ROOT/stderr")
  printf '%s' "${out#;}"
}

run() { # remote
  local repo listing rc probe helper rewrites header persisted
  repo="$(repo_of "$1")"
  : >"$TMP_ROOT/stderr"
  listing="$(wrapped "$repo" config --list)" && rc=0 || rc=$?
  header="$(header_of "$repo")"
  probe="$(values_of kendex.probe <<<"$listing")"
  helper="$(values_of credential.helper <<<"$listing" | sed -e 's/^$/reset/' -e 's/^!gh auth git-credential$/gh/' | paste -s -d ',' -)"
  rewrites="$(values_of url.https://github.com/.insteadof <<<"$listing" | paste -s -d ',' -)"
  # The repository's own config, read without the wrapper; a failed read is
  # its status, never an empty count.
  if persisted="$(GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null git -C "$repo" config --list)"; then
    persisted="$({ values_of credential.helper <<<"$persisted"; values_of url.https://github.com/.insteadof <<<"$persisted"; values_of http.https://github.com/.extraheader <<<"$persisted"; } | wc -l | tr -d ' ')"
  else
    persisted="unreadable:$?"
  fi
  printf 'rc=%s repo=%s helper=%s rewrites=%s header=%s persisted=%s err=%s' "$rc" "${probe:--}" "${helper:--}" "${rewrites:--}" "$header" "$persisted" "$(err_text)"
}

run_table() {
  local title="$1" rows="$2" label remote env helper rewrites header err got row field before=$((PASS + FAIL))
  echo "=== $title ==="
  while IFS= read -r row; do
    [[ "$row" != "" ]] || continue
    IFS='|' read -r label remote env helper rewrites header err <<<"$row"
    for field in "$label" "$remote" "$env" "$helper" "$rewrites" "$header" "$err"; do
      [[ "$field" != "" ]] || { printf 'a row with an empty field asserts nothing: %s\n' "$row" >&2; exit 1; }
    done
    # shellcheck disable=SC2086
    build $env
    got="$(run "$remote")"
    # A rendering aid for writing rows; the run is refused after the loop.
    if [[ "${GITHUB_TABLE_PROBE:-}" == 1 ]]; then
      printf '%s => %s\n' "$label" "$got"
      continue
    fi
    assert_eq "$got" "rc=0 repo=$remote helper=$helper rewrites=$rewrites header=$header persisted=0 err=$err" "$label"
  done <<<"$rows"
  [[ "$((PASS + FAIL))" -gt "$before" ]] || { echo "no row was asserted (a probe run renders rows instead)" >&2; exit 2; }
}

run_table "the wrapped git's config" "\
a GitHub SSH remote gets the gh helper after a reset and every github.com rewrite, nothing persisted|ssh|-|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/|-|-
a GitHub SSH host alias adds its own rewrite|alias|-|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/,git@github-vg-claude:|-|-
an HTTPS remote stays on plain git, an inherited extraheader reaching it|https|header|-|-|inherited|-
a non-GitHub remote stays on plain git|local|-|-|-|-|-
the fallback can be disabled|ssh|mode:never|-|-|-|-
always forces the fallback on a remote that would not ask for it|https|mode:always|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/|-|-
an unknown fallback mode warns and uses auto|ssh|mode:bogus|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/|-|Warning: Unknown KENDEX_GITHUB_GIT_HTTPS_FALLBACK='bogus'; using auto.
an ssh:// alias remote with a port adds its three rewrites|sshurl|-|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/,ssh://git@github-vg-claude/,ssh://git@github-vg-claude:22/,ssh://git@github-vg-claude:443/|-|-
a failing gh auth leaves the SSH path unchanged, gh's refusal passed through|ssh|auth:fail|-|-|-|not logged in
an unreadable auth bound leaves the SSH path unchanged and names the bound|ssh|bound:2.55|-|-|-|bound=2.55
an env token gh refuses leaves the SSH path unchanged, silently|ssh|token:ghp_stubtoken auth:fail|-|-|-|-
an HTTPS remote under a read token file gets the gh helper and an empty extraheader over the inherited one|https|read header|reset,gh|-|reset|-
a read token file outranks a disabled SSH fallback on an HTTPS remote|https|read header mode:never|reset,gh|-|reset|-
a GitHub SSH remote rewritten under a read token file gets an empty extraheader over the inherited one|ssh|read header|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/|reset|-
always adds the rewrites to a read-token HTTPS remote without probing gh auth|https|read header mode:always auth:fail|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/|reset|-
a read token file leaves a non-GitHub remote on plain git|local|read header|-|-|inherited|-
"

echo "=== the fallback predicate on an explicit URL ==="
explicit="$(
  # shellcheck source=../scripts/lib/gh-auth.sh
  source "$REPO_ROOT/skills/github/scripts/lib/gh-auth.sh"
  if kendex_github_git_should_use_https_fallback ls-remote git@github.com:owner/repo.git; then printf yes; else printf no; fi
)"
assert_eq "$explicit" "yes" "an explicit GitHub SSH URL in the arguments enables the fallback"
explicit="$(
  # shellcheck source=../scripts/lib/gh-auth.sh
  source "$REPO_ROOT/skills/github/scripts/lib/gh-auth.sh"
  if ORCH_GH_READ_TOKEN_FILE="$TMP_ROOT/read-token" kendex_github_git_should_use_read_token -C "$TMP_ROOT" ls-remote https://github.com/owner/repo.git; then printf yes; else printf no; fi
)"
assert_eq "$explicit" "yes" "an explicit HTTPS github.com URL in the arguments takes the read token path"

echo "=== push and read credential selection ==="
REAL_GIT="$(command -v git)"
mkdir -p "$TMP_ROOT/selector-bin" "$TMP_ROOT/control"
# A local transport needs no credential. Ask Git's credential machinery with
# the command's actual config before forwarding to the real local transport,
# which runs the real pre-push hook. No network or Fleet installation is used.
# Contracts: https://git-scm.com/docs/git-credential and
# https://git-scm.com/docs/githooks#_pre_push.
cat >"$TMP_ROOT/selector-bin/git" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
args=("$@")
prefix=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    -C|-c) prefix+=("$1" "$2"); shift 2 ;;
    version|--version)
      if [[ -n "${STUB_GIT_VERSION:-}" ]]; then printf 'git version %s\n' "$STUB_GIT_VERSION"; exit; fi
      break ;;
    push|fetch)
      if [[ "$1" == push ]]; then
        printf 'git:%s prompts:%s:%s\n' "${ORCH_GH_READ_TOKEN_FILE:-}" "${GIT_ASKPASS:-}" "${GIT_TERMINAL_PROMPT:-}" >>"$STUB_SELECTOR_LOG"
      fi
      "$REAL_GIT" "${prefix[@]}" credential fill >/dev/null <<'CREDENTIAL'
protocol=https
host=github.com

CREDENTIAL
      args=("${prefix[@]}" "$1" "$STUB_SELECTOR_REMOTE" "${@:3}")
      break ;;
    *) break ;;
  esac
done
exec "$REAL_GIT" "${args[@]}"
EOF
chmod +x "$TMP_ROOT/selector-bin/git"
cat >"$TMP_ROOT/selector-bin/askpass" <<'EOF'
#!/usr/bin/env bash
printf 'askpass-called\n' >>"$STUB_SELECTOR_LOG"
printf 'synthetic-answer\n'
EOF
chmod +x "$TMP_ROOT/selector-bin/askpass"
git init -q --bare -b main "$TMP_ROOT/repos/origin.git"
git -C "$TMP_ROOT/repos/origin.git" config gc.auto 0
git -C "$TMP_ROOT/repos/origin.git" config maintenance.auto false
selector_repo="$(repo_of local)"
git -C "$selector_repo" remote set-url origin https://github.com/owner/repo.git
git -C "$selector_repo" -c user.name=Fixture -c user.email=fixture@example.invalid commit -q --allow-empty -m fixture
cat >"$selector_repo/.git/hooks/pre-push" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
STUB_SELECTOR_HOOK=1 gh api user >/dev/null
EOF
chmod +x "$selector_repo/.git/hooks/pre-push"
printf 'push-token\n' >"$TMP_ROOT/push token"

selection_result() { # wrapper push-file-state
  local wrapper="$1" state="$2" rc=0
  local -a push_env=()
  case "$state" in
    valid) push_env=("ORCH_GH_PUSH_TOKEN_FILE=$TMP_ROOT/push token") ;;
    absent) ;;
    empty) push_env=(ORCH_GH_PUSH_TOKEN_FILE=) ;;
    invalid) push_env=("ORCH_GH_PUSH_TOKEN_FILE=$TMP_ROOT/missing") ;;
  esac
  : >"$TMP_ROOT/selector.log"
  env -u GH_TOKEN -u GITHUB_TOKEN -u GH_BOT_TOKEN -u ORCH_GH_PUSH_TOKEN_FILE -u GIT_TERMINAL_PROMPT \
    PATH="$TMP_ROOT/selector-bin:$TMP_ROOT/bin:$PATH" REAL_GIT="$REAL_GIT" \
    GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_ASKPASS="$TMP_ROOT/selector-bin/askpass" \
    GH_TOKEN=ambient-marker ORCH_GH_READ_TOKEN_FILE="$TMP_ROOT/read-token" \
    STUB_SELECTOR_REMOTE="$TMP_ROOT/repos/origin.git" \
    KENDEX_GITHUB_GIT_HTTPS_FALLBACK=always STUB_SELECTOR_LOG="$TMP_ROOT/selector.log" \
    ${push_env[@]+"${push_env[@]}"} "$BASH" -c '
      set -euo pipefail
      caller_askpass="$GIT_ASKPASS"
      push_rc=0; fetch_rc=0
      "$1" -C "$2" push origin HEAD >/dev/null 2>&1 || push_rc=$?
      "$1" -C "$2" fetch origin >/dev/null 2>&1 || fetch_rc=$?
      [[ "${GIT_ASKPASS:-}" == "$caller_askpass" && -z "${GIT_TERMINAL_PROMPT+x}" ]]
      printf "push=%s fetch=%s parent=%s\n" "$push_rc" "$fetch_rc" "$ORCH_GH_READ_TOKEN_FILE"
    ' selector "$wrapper" "$selector_repo" || rc=$?
  printf 'shell=%s\n' "$rc"
  cat "$TMP_ROOT/selector.log"
}

expected_selection="push=0 fetch=0 parent=$TMP_ROOT/read-token
shell=0
git:$TMP_ROOT/read-token prompts:false:0
credential:$TMP_ROOT/push token
hook:$TMP_ROOT/read-token
credential:$TMP_ROOT/read-token"
assert_eq "$(STUB_GIT_VERSION=2.43.0 selection_result "$REPO_ROOT/skills/github/scripts/git-https-auth" valid)" \
  "$expected_selection" "on old Git, Fleet push selects the member file while Git, hook, fetch and parent keep the read file"
for state in absent empty invalid; do
  assert_eq "$(selection_result "$REPO_ROOT/skills/github/scripts/git-https-auth" "$state")" "push=128 fetch=0 parent=$TMP_ROOT/read-token
shell=0
git:$TMP_ROOT/read-token prompts:false:0
refused
credential:$TMP_ROOT/read-token" "$state push file refuses without prompting despite valid read and ambient credentials"
done

# Keep the helper and its text; remove only the push selection in a disposable
# source copy. The same assertion must reject that original defect.
cp -R "$REPO_ROOT/skills/github/scripts" "$TMP_ROOT/control/"
python3 - "$TMP_ROOT/control/scripts/lib/gh-auth.sh" <<'PY'
from pathlib import Path
import sys
path = Path(sys.argv[1])
assert not path.is_symlink()
text = path.read_text()
binding = 'ORCH_GH_READ_TOKEN_FILE="$ORCH_GH_PUSH_TOKEN_FILE" '
assert text.count(binding) == 1
changed = text.replace(binding, '')
assert changed != text
path.write_text(changed)
PY
if control="$(assert_eq "$(selection_result "$TMP_ROOT/control/scripts/git-https-auth" valid)" "$expected_selection" 'push selector control'; [[ "$FAIL" -eq 0 ]])"; then
  assert_eq accepted rejected "must-fail control rejects lost push selection"
else
  assert_eq "${control%%$'\n'*}" '  FAIL  push selector control' "must-fail control rejects lost push selection"
fi

echo "=== confined lane dispatch and selected destination ==="
lane="$TMP_ROOT/kendex-lane-github"
mkdir -p "$lane/programs/git-exec"
cp -R "$REPO_ROOT/skills/github/scripts" "$lane/"
ln -s "$TMP_ROOT/projected-app" "$lane/programs/token"

cat >"$TMP_ROOT/bin/lane-gh" <<'EOF_GH'
#!/usr/bin/env bash
set -euo pipefail
[[ "${GH_TOKEN:-}" == "$(cat "$STUB_EXPECTED_APP")" ]] || { echo 'fixture: credential rejected' >&2; exit 1; }
case "$1 $2" in
  'api installation/repositories') echo 1 ;;
  'auth git-credential') printf 'username=fixture\npassword=%s\n' "$GH_TOKEN" ;;
  *) exit 4 ;;
esac
EOF_GH
cat >"$TMP_ROOT/bin/lane-git" <<'EOF_GIT'
#!/usr/bin/env bash
set -euo pipefail
args=("$@") prefix=()
while [[ "$#" -gt 0 ]]; do
  case "$1" in
    -C|-c) prefix+=("$1" "$2"); shift 2 ;;
    version|--version)
      if [[ -n "${STUB_GIT_VERSION:-}" ]]; then printf 'git version %s\n' "$STUB_GIT_VERSION"; exit; fi
      break ;;
    push)
      if [[ -n "${LANE_VERIFY_PUSH_URL:-}" ]]; then
        selection="$("$REAL_GIT" "${prefix[@]}" remote get-url --push --all -- "$2" 2>/dev/null)" ||
          selection="$("$REAL_GIT" "${prefix[@]}" ls-remote --get-url -- "$2")"
        [[ "$selection" == "$LANE_VERIFY_PUSH_URL" ]] || exit 24
      fi
      [[ -z "${GH_TOKEN:-}${GITHUB_TOKEN:-}${GH_BOT_TOKEN:-}" ]]
      if [[ "${LANE_TEST_TARGET:-}" == other ]]; then
        ! "$REAL_GIT" "${prefix[@]}" config --get protocol.ssh.allow >/dev/null
        printf 'native SSH\n'
      else
        [[ "${GIT_ASKPASS:-}" == false && "${GIT_TERMINAL_PROMPT:-}" == 0 ]]
        "$REAL_GIT" "${prefix[@]}" credential fill >/dev/null <<'CREDENTIAL'
protocol=https
host=github.com

CREDENTIAL
        printf 'App credential accepted\n'
      fi
      exit ;;
    *) break ;;
  esac
done
exec "$REAL_GIT" "${args[@]}"
EOF_GIT
chmod +x "$TMP_ROOT/bin/lane-gh" "$TMP_ROOT/bin/lane-git"
ln -s "$TMP_ROOT/bin/lane-gh" "$lane/programs/gh"
ln -s "$TMP_ROOT/bin/lane-git" "$lane/programs/git"

lane_app_env() {
  export PATH="$lane/scripts/lane-bin:$PATH" REAL_GIT
  export AGENT_RUNTIME_CONFINED=1 ORCH_LANE_GH_TOKEN_FILE="$TMP_ROOT/projected-app"
  export ORCH_LANE_GIT_DISPATCHER="$lane/scripts/lane-bin/git"
  export STUB_EXPECTED_APP="$TMP_ROOT/expected-app"
  export GH_TOKEN=synthetic-personal GITHUB_TOKEN=synthetic-secondary GH_BOT_TOKEN=synthetic-bot
}

lane_api_result() (
  source "$REPO_ROOT/skills/github/scripts/lib/github-api.sh"
  lane_app_env
  printf '%s\n' ghs_synthetic-initial >"$ORCH_LANE_GH_TOKEN_FILE"
  cp -- "$ORCH_LANE_GH_TOKEN_FILE" "$STUB_EXPECTED_APP"
  [[ "$(load_bot_token)" == ORCH_LANE_GH_TOKEN_FILE=lane-dispatch ]] || exit 1
  [[ "$("$lane/scripts/gh-auth-ladder" --project "$selector_repo")" == $'GH_TOKEN=\nGITHUB_TOKEN=' ]] || exit 1
  printf '%s\n' ghs_synthetic-renewed >"$TMP_ROOT/app-next"
  cp -- "$TMP_ROOT/app-next" "$STUB_EXPECTED_APP"
  mv -- "$TMP_ROOT/app-next" "$ORCH_LANE_GH_TOKEN_FILE"
  kendex_github_sanitize_gh_env || exit 1
  [[ -z "${GH_TOKEN:-}${GITHUB_TOKEN:-}${GH_BOT_TOKEN:-}" ]] || exit 1
  mv -- "$ORCH_LANE_GH_TOKEN_FILE" "$TMP_ROOT/app-expired"
  ! load_bot_token || exit 1
  ! kendex_github_sanitize_gh_env || exit 1
  ! "$lane/scripts/gh-auth-ladder" --project "$selector_repo" || exit 1
  mv -- "$TMP_ROOT/app-expired" "$ORCH_LANE_GH_TOKEN_FILE"
  printf 'renewed and refused'
)
assert_eq "$(lane_api_result 2>"$TMP_ROOT/lane-api.err")" "renewed and refused" "API and ladder report renewable selection without exporting the App token"
assert_eq "$(grep -c 'refused=token-unreadable' "$TMP_ROOT/lane-api.err")" 3 "API, sanitizer and ladder preserve a missing token refusal"

lane_git_result() (
  lane_app_env
  git -C "$selector_repo" "$@"
)
for endpoint in https://github.com/owner/repo.git https://GitHub.COM/owner/repo.git git@github.com:owner/repo.git ssh://git@ssh.github.com:443/owner/repo.git; do
  assert_eq "$(lane_git_result push "$endpoint" HEAD 2>&1)" "App credential accepted" "explicit $endpoint reaches App HTTPS helper"
done
assert_eq "$(lane_git_result -c 'url.git@github.com:owner/repo.git.insteadOf=publication:target' push publication:target HEAD 2>&1)" \
  "App credential accepted" "an exact command-scope publication alias reaches the same HTTPS helper"
git -C "$selector_repo" remote add upstream https://github.com/upstream/repo.git
git -C "$selector_repo" remote set-url origin git@fixture.invalid:owner/repo.git
assert_eq "$(STUB_GIT_VERSION=2.43.0 LANE_TEST_TARGET=other lane_git_result push origin HEAD 2>&1)" \
  "native SSH" "selected non-GitHub SSH remains native on older Git beside GitHub upstream"
git -C "$selector_repo" remote set-url --push origin ssh://git@ssh.github.com:443/owner/repo.git
assert_eq "$(lane_git_result push origin HEAD 2>&1)" "App credential accepted" "named push uses its own push URL"
git -C "$selector_repo" config --unset-all remote.origin.pushurl
git -C "$selector_repo" config remote.pushDefault origin
branch="$(git -C "$selector_repo" branch --show-current)"
git -C "$selector_repo" config "branch.$branch.pushRemote" upstream
implicit_app_result() {
  local output rc=0
  output="$(lane_git_result push 2>&1)" || rc=$?
  printf '%s|%s' "$rc" "$output"
}
assert_eq "$(implicit_app_result)" "0|App credential accepted" "branch pushRemote selects GitHub over the non-GitHub remote.pushDefault"
git -C "$selector_repo" remote set-url --push origin ssh://git@ssh.github.com:443/owner/repo.git
git -C "$selector_repo" remote set-url --add --push origin git@fixture.invalid:owner/repo.git
assert_eq "$(lane_git_result push origin HEAD 2>&1)" "github-lane-auth: refused=mixed-remotes" "mixed push URLs refuse before Git contacts either target"

# Native Git chooses the longer push-only prefix over another push alias
# and the ordinary fetch alias. The destination is an isolated bare repo.
probe_target=publication:r2/owner/repo.git
native_target="$TMP_ROOT/repos/origin.git"
native_probe="$(
  git -C "$selector_repo" -c "url.$TMP_ROOT/nonexistent/.pushInsteadOf=publication:"     -c "url.$native_target.pushInsteadOf=$probe_target"     -c "url.$TMP_ROOT/also-absent.insteadOf=$probe_target"     push --dry-run --no-verify "$probe_target" HEAD:refs/heads/native-push-rewrite 2>&1
)"
assert_eq "$(grep -cFx "To $native_target" <<<"$native_probe")" 1 "native Git applies the longest push-only prefix to an explicit destination"

git -C "$selector_repo" remote add push-alias "$probe_target"
for destination in push-alias "$probe_target"; do
  assert_eq "$(LANE_VERIFY_PUSH_URL=https://github.com/owner/repo.git lane_git_result     -c 'url.git@fixture.invalid:.pushInsteadOf=publication:'     -c 'url.ssh://git@ssh.github.com:443/.pushInsteadOf=publication:r2/'     push "$destination" HEAD 2>&1)" "App credential accepted" "$destination uses the longest push-only alias through approved HTTPS"
done

canonical_alias=lane-https:owner/repo.git
git -C "$selector_repo" remote add canonical-alias "$canonical_alias"
for destination in canonical-alias "$canonical_alias"; do
  actual="$(LANE_VERIFY_PUSH_URL=https://github.com/owner/repo.git lane_git_result \
    -c 'url.https://github.com/.insteadOf=lane-https:' \
    -c 'url.git@github.com:.insteadOf=https://github.com/' push "$destination" HEAD 2>&1)" && result=0 || result=$?
  assert_eq "$result|$actual" "0|App credential accepted" "$destination preserves the original alias when its effective push URL is canonical HTTPS"
done
git -C "$selector_repo" config --add remote.canonical-alias.pushurl "$canonical_alias"
git -C "$selector_repo" config --add remote.canonical-alias.pushurl git@github.com:second/repo.git
actual="$(LANE_VERIFY_PUSH_URL=$'https://github.com/owner/repo.git\nhttps://github.com/second/repo.git' lane_git_result \
  -c 'url.https://github.com/.insteadOf=lane-https:' \
  -c 'url.git@github.com:owner/.insteadOf=https://github.com/owner/' push canonical-alias HEAD 2>&1)" && result=0 || result=$?
assert_eq "$result|$actual" "0|App credential accepted" "a canonical alias keeps its destination when a second push URL needs conversion"

# Only the local authenticated route checks the native Git version.
actual="$(STUB_GIT_VERSION=2.43.0 lane_git_result \
  -c 'url.git@github.com:.insteadOf=https://github.com/' push upstream HEAD 2>&1)" && result=0 || result=$?
assert_eq "$result|$actual" "1|github-lane-auth: refused=git-proactive-auth-unavailable found-git=2.43.0 required-git=2.46" \
  "authenticated named push reports the Git floor before attempting a conflicting rewrite"
for read in fetch ls-remote; do
  actual="$(STUB_GIT_VERSION=2.43.0 lane_git_result "$read" upstream 2>&1)" && result=0 || result=$?
  assert_eq "$result|$actual" "1|github-lane-auth: refused=git-proactive-auth-unavailable found-git=2.43.0 required-git=2.46"     "$read refuses an old Git before connecting with the valid projected App"
done

echo "=== native Git HTTPS authentication ==="
native_https_row() (
  umask 077
  local native_root="$TMP_ROOT/native-https"
  mkdir -p "$native_root/home"
  export REAL_GIT STUB_EXPECTED_APP="$native_root/app" HOME="$native_root/home"
  printf 'ghs_synthetic-loopback\n' >"$STUB_EXPECTED_APP"
  printf 'machine github.com login ambient password synthetic-netrc\n' >"$HOME/.netrc"
  printf 'github.com\tFALSE\t/\tTRUE\t2147483647\tsession\tsynthetic-cookie\n' >"$native_root/cookies"
  cat >"$native_root/git" <<'GIT'
#!/usr/bin/env bash
if [[ "${1:-}" == version && -n "${STUB_GIT_VERSION:-}" ]]; then
  printf 'git version %s\n' "$STUB_GIT_VERSION"
else
  exec "$REAL_GIT" "$@"
fi
GIT
  chmod +x "$native_root/git"
  gh_stub_lane_bind "$native_root/kendex-lane-github" "$native_root/git" "$TMP_ROOT/bin/lane-gh" "$STUB_EXPECTED_APP" || exit 1
  cat >"$native_root/cert.conf" <<'CERT'
[req]
distinguished_name = subject
prompt = no
x509_extensions = extensions
[subject]
CN = github.com
[extensions]
subjectAltName = DNS:github.com
CERT
  openssl req -x509 -newkey rsa:2048 -nodes -config "$native_root/cert.conf" \
    -days 1 -keyout "$native_root/key" -out "$native_root/cert" >/dev/null 2>&1 || exit 1

  python3 - "$native_root" "$selector_repo" <<'PYTHON'
import base64
import os
from pathlib import Path
import socketserver
import ssl
import subprocess
import sys
import threading

root, repo = map(Path, sys.argv[1:])
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(root / "cert", root / "key")
expected = b"Basic " + base64.b64encode(b"fixture:" + (root / "app").read_bytes().strip())
requests = []

class HTTPSFixture(socketserver.BaseRequestHandler):
    def handle(self):
        requests.append("connect")
        self.request.settimeout(3)
        stream = self.request.makefile("rb")
        line = stream.readline().split()
        if line[:2] != [b"CONNECT", b"github.com:443"]:
            return
        while stream.readline() not in (b"\r\n", b""):
            pass
        self.request.sendall(b"HTTP/1.1 200 Connection established\r\n\r\n")
        with context.wrap_socket(self.request, server_side=True) as transport:
            body = transport.makefile("rb")
            line = body.readline()
            if not line.startswith(b"GET /owner/repo.git/info/refs?service=git-receive-pack "):
                return
            headers = {}
            while (header := body.readline()) not in (b"\r\n", b""):
                name, _, value = header.partition(b":")
                headers[name.lower()] = value.strip()
            requests.append("app" if headers.get(b"authorization") == expected else "unexpected-auth")
            requests.append("cookie" if b"cookie" in headers else "no-cookie")
            transport.sendall(b"HTTP/1.1 404 Fixture complete\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")

with socketserver.TCPServer(("127.0.0.1", 0), HTTPSFixture) as listener:
    worker = threading.Thread(target=listener.serve_forever)
    worker.start()
    try:
        def push(version="", trace=False):
            port = listener.server_address[1]
            env = {
                **os.environ, "GH_TOKEN": "synthetic-ambient",
                "STUB_GIT_VERSION": version, "NO_PROXY": "", "no_proxy": "",
            }
            if trace:
                env.update(GIT_TRACE_CURL=str(root / "curl.trace"), GIT_TRACE_REDACT="0")
            return subprocess.run([
                "git", "-C", str(repo),
                "-c", f"http.proxy=http://127.0.0.1:{port}",
                "-c", f"http.sslCAInfo={root / 'cert'}",
                "-c", f"http.https://github.com/owner/.cookieFile={root / 'cookies'}",
                "-c", "http.https://github.com/owner/.emptyAuth=true",
                "-c", "http.https://github.com/owner/.proactiveAuth=none",
                "-c", "http.https://github.com/owner/.extraHeader=Authorization: Basic synthetic-copy",
                "push", "https://github.com/owner/repo.git", "HEAD",
            ], env=env, capture_output=True, timeout=8, check=False)

        first = push(trace=True)
        assert first.returncode != 0 and b"not found" in first.stderr, "native HTTPS listener was not reached"
        assert requests == ["connect", "app", "no-cookie"], "first HTTPS request used the wrong authentication"
        trace = (root / "curl.trace").read_bytes()
        assert b"authorization: basic <redacted>" in trace.lower()
        assert expected.split()[1] not in trace and (root / "app").read_bytes().strip() not in trace
        print("first request used App and no cookie, trace redacted")

        old = push("2.43.0")
        assert old.returncode != 0 and b"found-git=2.43.0 required-git=2.46" in old.stderr
        assert len(requests) == 3, "old Git connected"
        print("old Git did not connect with a valid App")

        (root / "app").rename(root / "removed")
        missing = push()
        assert missing.returncode != 0 and b"refused=token-unreadable" in missing.stderr
        assert len(requests) == 3, "missing App still opened a connection"
        print("missing App did not connect")
    finally:
        listener.shutdown()
        worker.join()
PYTHON
)
native_result="$(native_https_row)" && native_status=0 || native_status=$?
assert_eq "$native_status|$native_result" $'0|first request used App and no cookie, trace redacted\nold Git did not connect with a valid App\nmissing App did not connect' \
  "native first HTTPS request reaches only App authentication and both refusals make zero connections"

printf '\npass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
