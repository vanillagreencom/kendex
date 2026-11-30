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
ln -s /github.com/owner/repo "$lane/programs/repo"
ln -s "$selector_repo" "$lane/programs/main"
ln -s "$selector_repo" "$lane/programs/worktree"

cat >"$TMP_ROOT/bin/lane-gh" <<'EOF_GH'
#!/usr/bin/env bash
set -euo pipefail
[[ "${GH_TOKEN:-}" == "$(cat "$STUB_EXPECTED_APP")" ]] || { echo 'fixture: credential rejected' >&2; exit 1; }
[[ -z "${STUB_FORGE_LOG:-}" ]] || printf '%s\n' "${1:-}" >>"$STUB_FORGE_LOG"
case "$1 $2" in
  api\ *)
    while [[ "$#" -gt 0 ]]; do
      if [[ "$1" == --input ]]; then
        if [[ "$2" == - ]]; then cat; else cat -- "$2"; fi >"${STUB_INPUT_LOG:-/dev/null}"
        break
      fi
      shift
    done
    echo 1 ;;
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
      printf 'git version %s\n' "${STUB_GIT_VERSION:-2.56.1}"; exit ;;
    push|fetch|ls-remote)
      [[ "${2:-}" != --get-url ]] || break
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
path=owner/repo.git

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
  cd "$selector_repo"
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
  GIT_ALLOW_PROTOCOL=file git -C "$selector_repo" "$@"
)
assert_lane() { # LABEL STATUS OUTPUT ARGS...
  local label="$1" want="$2|$3" actual rc=0
  shift 3
  actual="$(lane_git_result "$@" 2>&1)" || rc=$?
  assert_eq "$rc|$actual" "$want" "$label"
}
plain=https://github.com/owner/repo.git
ssh_origin=git@github.com:owner/repo.git
git -C "$selector_repo" remote set-url origin "$plain"
git -C "$selector_repo" remote add cachy git@cachy:fixture/repo.git
git -C "$selector_repo" remote add upstream https://github.com/upstream/repo.git
LANE_VERIFY_PUSH_URL="$plain" assert_lane 'px13 HTTPS origin and unused cachy' 0 'App credential accepted' push origin HEAD
git -C "$selector_repo" remote set-url origin "$ssh_origin"
LANE_VERIFY_PUSH_URL="$plain" assert_lane 'home SSH origin uses the scoped HTTPS conversion' 0 'App credential accepted' push origin HEAD
jarvis_global="$TMP_ROOT/jarvis.gitconfig"
git config --file "$jarvis_global" 'url.https://github.com/.insteadOf' 'git@github.com:'
GIT_CONFIG_GLOBAL="$jarvis_global" LANE_VERIFY_PUSH_URL="$plain" assert_lane 'jarvis global SSH-to-HTTPS rewrite' 0 'App credential accepted' push origin HEAD
GIT_CONFIG_GLOBAL="$jarvis_global" assert_lane 'an explicit prune alias can read the bound origin' 0 'App credential accepted' \
  -c "url.$plain.insteadOf=kendex-origin-push:" ls-remote kendex-origin-push:
STUB_GIT_VERSION=2.43.0 LANE_TEST_TARGET=other assert_lane 'native cachy fetch keeps the native route on old Git' 0 'native SSH' fetch cachy
GIT_CONFIG_GLOBAL="$jarvis_global" STUB_GIT_VERSION=2.43.0 assert_lane 'older Git refuses a valid App route' 1 \
  'github-lane-auth: refused=git-proactive-auth-unavailable found-git=2.43.0 required-git=2.46' fetch origin

origin_refusal='github-lane-auth: refused=origin-not-plain cause='
assert_lane 'explicit URL publication cannot select a repository' 1 'github-lane-auth: refused=publication-remote-not-origin' push "$plain" HEAD
assert_lane 'explicit cachy publication is refused' 1 'github-lane-auth: refused=publication-remote-not-origin' push cachy HEAD
assert_lane 'GitHub upstream does not get the App' 1 'github-lane-auth: refused=explicit-target-not-origin' fetch upstream
assert_lane 'a native fetch set cannot accidentally include GitHub' 1 'github-lane-auth: refused=mixed-remotes' fetch --all
assert_lane 'a trailing multiple option still refuses the fetch set' 1 'github-lane-auth: refused=mixed-remotes' fetch origin --multiple cachy
assert_lane 'a short multiple option still refuses a mixed group' 1 'github-lane-auth: refused=mixed-remotes' fetch -vm cachy origin
assert_lane 'the value of refmap cannot hide an unbound remote' 1 'github-lane-auth: refused=explicit-target-not-origin' fetch --refmap '' upstream
assert_lane 'the value of negotiation-tip cannot hide an unbound remote' 1 'github-lane-auth: refused=explicit-target-not-origin' fetch --negotiation-tip HEAD upstream
git -C "$selector_repo" remote add archive "$TMP_ROOT/native-archive.git"
git -C "$selector_repo" config remotes.native 'cachy archive'
git -C "$selector_repo" config remotes.mixed 'cachy origin'
LANE_TEST_TARGET=other assert_lane 'native-only fetch group uses the native route' 0 'native SSH' fetch native
LANE_TEST_TARGET=other assert_lane 'multiple native destinations use the native route' 0 'native SSH' fetch --multiple cachy archive
assert_lane 'configured mixed group refuses before the App' 1 'github-lane-auth: refused=mixed-remotes' fetch mixed
assert_lane 'configured fetch.all refuses a mixed set' 1 'github-lane-auth: refused=mixed-remotes' -c fetch.all=true fetch
LANE_TEST_TARGET=other assert_lane 'fetch all skips excluded GitHub remotes and stays native' 0 'native SSH' \
  -c remote.origin.skipFetchAll=true -c remote.upstream.skipFetchAll=true fetch --all
assert_lane 'a non-shell Git alias cannot bypass dispatch' 1 'github-lane-auth: refused=network-alias' -c alias.pub=push pub origin HEAD
branch="$(git -C "$selector_repo" branch --show-current)"
assert_lane 'the implicit branch pushRemote cannot select cachy' 1 'github-lane-auth: refused=publication-remote-not-origin' \
  -c "branch.$branch.pushRemote=cachy" -c remote.pushDefault=origin push
assert_lane 'a command-scoped URL reset is outside the contract' 1 "${origin_refusal}url-list" \
  -c remote.origin.url= -c "remote.origin.url=$ssh_origin" fetch origin
assert_lane 'QA reset configuration refuses before App transport' 1 "${origin_refusal}url-list" \
  -c remote.origin.url=/fixture/old -c remote.origin.url= -c "remote.origin.url=$ssh_origin" fetch origin
assert_lane 'a push URL is outside the contract' 1 "${origin_refusal}pushurl" -c "remote.origin.pushurl=$plain" fetch origin
assert_lane 'a GitHub mirror is outside the contract' 1 "${origin_refusal}rewritten" \
  -c "url.$TMP_ROOT/inactive.git.insteadOf=$ssh_origin" fetch origin
assert_lane 'a rewritten origin cannot select a different GitHub repo' 1 "${origin_refusal}rewritten" \
  -c "url.https://github.com/other/place.git.insteadOf=$ssh_origin" fetch origin
include="$TMP_ROOT/origin.inc"
git config --file "$include" remote.origin.url "$plain"
assert_lane 'an included second origin URL is outside the contract' 1 "${origin_refusal}url-list" -c "include.path=$include" fetch origin
git -C "$selector_repo" config extensions.worktreeConfig true
git -C "$selector_repo" config --worktree remote.origin.fetch '+refs/heads/*:refs/remotes/origin/*'
assert_lane 'worktree-scoped origin settings are outside the contract' 1 "${origin_refusal}worktree-config" fetch origin
git -C "$selector_repo" config --worktree --unset-all remote.origin.fetch
# The native HTTPS test below exercises the actual named origin.
git -C "$selector_repo" remote set-url origin "$plain"

echo "=== confined App use requires the live origin and proved API repository ==="
mkdir -p "$TMP_ROOT/credential-read-probe"
real_cat="$(command -v cat)"
cat >"$TMP_ROOT/credential-read-probe/cat" <<'READ_PROBE'
#!/usr/bin/env bash
for arg; do
  if [[ "$arg" == "$STUB_TOKEN_PATH" ]]; then printf 'read\n' >>"$STUB_READ_LOG"; fi
done
exec "$STUB_REAL_CAT" "$@"
READ_PROBE
chmod +x "$TMP_ROOT/credential-read-probe/cat"

route_call() ( # MODE ARGS...
  local mode="$1"; shift
  cd "$selector_repo"
  export STUB_EXPECTED_APP="$TMP_ROOT/expected-app"
  export STUB_TOKEN_PATH="$TMP_ROOT/projected-app" STUB_REAL_CAT="$real_cat"
  export STUB_FORGE_LOG="$TMP_ROOT/route-forge" STUB_READ_LOG="$TMP_ROOT/route-token"
  export STUB_INPUT_LOG="$TMP_ROOT/route-input"
  if [[ "$mode" == confined || "$mode" == outside ]]; then
    lane_app_env
    export PATH="$TMP_ROOT/credential-read-probe:$PATH"
    if [[ "$mode" == outside ]]; then
      mkdir -p "$TMP_ROOT/outside"
      cd "$TMP_ROOT/outside"
      export GIT_CEILING_DIRECTORIES="$TMP_ROOT"
    fi
    "$lane/scripts/lane-bin/gh" "$@"
  else
    unset AGENT_RUNTIME_CONFINED ORCH_LANE_GH_TOKEN_FILE
    GH_TOKEN="$(cat "$STUB_EXPECTED_APP")" || exit 1
    export GH_TOKEN
    "$TMP_ROOT/bin/lane-gh" "$@"
  fi
)

assert_route_refused() { # LABEL KEY ARGS...
  local label="$1" key="$2" status=0
  shift 2
  : >"$TMP_ROOT/route-token"
  : >"$TMP_ROOT/route-forge"
  route_call confined "$@" >"$TMP_ROOT/route-out" 2>"$TMP_ROOT/route-err" || status=$?
  assert_eq "$status|$(cat "$TMP_ROOT/route-token")|$(cat "$TMP_ROOT/route-forge")" "1||" "$label refuses before App use"
  assert_eq "$(cat "$TMP_ROOT/route-err")" "github-lane-auth: refused=$key" "$label keeps the typed refusal"
}

paired_route() { # LABEL KEY ARGS...
  local label="$1" key="$2" status=0
  shift 2
  assert_route_refused "$label" "$key" "$@"
  route_call native "$@" >"$TMP_ROOT/route-out" 2>"$TMP_ROOT/route-err" || status=$?
  assert_eq "$status|$(cat "$TMP_ROOT/route-forge")" '0|api' "$label reaches the native forge with the same arguments"
}

bound_query='query Watch($owner:String!,$name:String!,$endCursor:String) {
  repository(owner:$owner,name:$name) {
    pullRequests(first:50,after:$endCursor) { nodes {...PR} pageInfo{endCursor hasNextPage} }
  }
} fragment PR on PullRequest { number }'
static_query='query { repository(name:"repo", owner:"owner") { name } }'
id_query='query($ids:[ID!]!){nodes(ids:$ids){id}}'
thread_mutation='mutation($id:ID!){resolveReviewThread(input:{threadId:$id}){thread{id}}}'
queue_mutation='mutation($id:ID!){dequeuePullRequest(input:{id:$id}){mergeQueueEntry{id}}}'
jq -nc --arg query "$bound_query" '{query:$query,variables:{owner:"owner",name:"repo"}}' >"$TMP_ROOT/bound-graphql.json"
jq -nc --arg query "$id_query" '{query:$query,variables:{ids:["fixture-suite"]}}' >"$TMP_ROOT/opaque-graphql.json"
jq -nc --arg query "$bound_query" '{query:$query,variables:{owner:"other",name:"repo"}}' >"$TMP_ROOT/foreign-graphql.json"
assert_eq "$(route_call confined api --method GET --hostname github.com 'https://api.github.com/repos/owner/repo')" 1 \
  "options-first HTTPS REST uses only the bound origin"
assert_eq "$(route_call confined api --method POST --input "$TMP_ROOT/bound-graphql.json" 'repos/{owner}/{repo}/issues')" 1 \
  "bound REST keeps the input argument"
assert_eq "$(route_call confined api -f "query=$bound_query" -F 'owner={owner}' -F 'name={repo}' graphql)" 1 \
  "GraphQL flags expand the bound repository regardless of order"
assert_eq "$(route_call confined api graphql -f "query=$static_query")" 1 \
  "a static repository GraphQL query is admitted"
assert_eq "$(route_call confined api --input "$TMP_ROOT/bound-graphql.json" graphql)" 1 \
  "a proved GraphQL JSON file is admitted"
assert_eq "$(cat "$TMP_ROOT/route-input")" "$(cat "$TMP_ROOT/bound-graphql.json")" \
  "the authenticated request retains the inspected JSON"
assert_eq "$(route_call confined api --input - --paginate graphql <"$TMP_ROOT/bound-graphql.json")" 1 \
  "a proved GraphQL stdin request can use pagination"
assert_eq "$(route_call outside api 'repos/{owner}/{repo}')" 1 \
  "a call outside Git uses the live launch pair"
paired_route 'unbound installation endpoint' credential-repository-unproved api installation/repositories
paired_route 'unproved account REST' credential-repository-unproved api --method GET user
paired_route 'other workflow source REST' credential-repository api --hostname=github.com -XGET repos/source/workflows/commits/main
paired_route 'opaque CheckSuite JSON' credential-repository-unproved api --input "$TMP_ROOT/opaque-graphql.json" graphql
paired_route 'opaque CheckRun flags' credential-repository-unproved api -f "query=$id_query" -f 'ids[]=fixture-check' graphql
paired_route 'opaque timeline and review pagination' credential-repository-unproved api graphql \
  -f 'query=query($id:ID!){node(id:$id){id}}' -f 'id=fixture-review'
paired_route 'opaque thread mutation' credential-repository-unproved api graphql -f "query=$thread_mutation" -f 'id=fixture-thread'
paired_route 'opaque queue mutation' credential-repository-unproved api graphql -f "query=$queue_mutation" -f 'id=fixture-pr'
assert_route_refused 'wrong GraphQL body repository' credential-repository-unproved api --input "$TMP_ROOT/foreign-graphql.json" graphql
assert_route_refused 'two GraphQL root selections' credential-repository-unproved api graphql \
  -f 'query={repository(owner:"owner",name:"repo"){id} node(id:"fixture"){id}}'
assert_route_refused 'a second GraphQL repository in a fragment' credential-repository-unproved api graphql \
  -f 'query={repository(owner:"owner",name:"repo"){owner{...Other}}} fragment Other on RepositoryOwner{repository(name:"other"){id}}'
assert_route_refused 'API path crossing the repository' credential-repository-unproved api \
  https://api.github.com/repos/owner/repo/%2e%2e/%2e%2e/source/workflows
assert_route_refused 'foreign API host option' credential-host api --hostname other.example repos/owner/repo
assert_route_refused 'runtime PR from another repository' credential-repository pr view 7 --repo other/repo
assert_route_refused 'helper path for another repository' credential-target auth git-credential get <<'REQUEST'
protocol=https
host=github.com
path=other/repo.git

REQUEST
route_prior="$("$REAL_GIT" -C "$selector_repo" remote get-url origin)"
"$REAL_GIT" -C "$selector_repo" remote set-url origin https://github.com/owner/changed.git
assert_route_refused 'direct gh after a live origin change' origin-identity-changed api repos/owner/repo
assert_route_refused 'auth probe after a live origin change' origin-identity-changed api 'repos/{owner}/{repo}'
assert_route_refused 'helper after a live origin change' origin-identity-changed auth git-credential get <<'REQUEST'
protocol=https
host=github.com
path=owner/repo.git

REQUEST
assert_lane 'Git refuses the changed origin before helper' 1 'github-lane-auth: refused=origin-identity-changed' fetch --refmap '' origin
"$REAL_GIT" -C "$selector_repo" remote set-url origin "$route_prior"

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
  gh_stub_lane_bind "$native_root/kendex-lane-github" "$native_root/git" "$TMP_ROOT/bin/lane-gh" "$STUB_EXPECTED_APP" github.com/owner/repo "$selector_repo" || exit 1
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
                "push", "origin", "HEAD",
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
