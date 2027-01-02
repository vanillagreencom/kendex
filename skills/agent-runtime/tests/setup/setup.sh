#!/usr/bin/env bash
# Surface: the agent-runtime setup route and its wrapper. Inputs:
# skills/agent-runtime/scripts/**, skills/agent-runtime/runtime/Cargo.toml,
# runtime/Cargo.lock, runtime/src/**, skills/agent-runtime/tests/setup/wrapper-timeout.py,
# skills/agent-runtime/tests/setup/rustup, skills/orch/**.
#
# The planted cargo beside this suite, first on PATH, records its argv and
# writes a small executable where a real build would, so no row compiles
# anything. The package under
# test is a copy of scripts/ beside a copy of the runtime inputs, in scratch;
# AGENT_RUNTIME_UNDER_TEST names another package directory whose scripts/ are
# copied instead, which is how a control runs a mutated setup.
set -euo pipefail
ROOT="$(cd -- "${BASH_SOURCE[0]%/*}/../../../.." && pwd -P)"
# shellcheck source=../../../orch/tests/lib/assertions.sh
. "$ROOT/skills/orch/tests/lib/assertions.sh"
TMP_ROOT="$(mktemp -d)" || { echo 'agent-runtime-setup: scratch=mktemp-failed' >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo 'agent-runtime-setup: scratch=not-a-directory' >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo 'agent-runtime-setup: scratch=resolve-failed' >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT

SRC="$ROOT/skills/agent-runtime"
PKG="$TMP_ROOT/pkg"
mkdir -p "$PKG/runtime" "$TMP_ROOT/bin"
cp -R "${AGENT_RUNTIME_UNDER_TEST:-$SRC}/scripts" "$PKG/scripts"
cp -p "$SRC/runtime/Cargo.toml" "$SRC/runtime/Cargo.lock" "$PKG/runtime/"
cp -R "$SRC/runtime/src" "$PKG/runtime/src"
SETUP="$PKG/scripts/setup"
WRAPPER="$PKG/scripts/agent-runtime"

export FAKE_CARGO_BUILD="$SRC/tests/setup/cargo"
cat >"$TMP_ROOT/bin/cargo" <<'SHIM'
#!/usr/bin/env bash
set -eu
[ -n "${CARGO_TARGET_DIR:-}" ] || exec "$FAKE_CARGO_BUILD" "$@"
args=("$@")
while [ "$1" != --manifest-path ]; do shift; done
runtime="${2%/*}"
release="$CARGO_TARGET_DIR/release"
mkdir -p "$release/deps" "$release/build" "$release/.fingerprint" "$release/incremental"
: >"$CARGO_TARGET_DIR/.rustc_info.json"
: >"$release/deps/object.rlib"
: >"$release/build/output"
: >"$release/.fingerprint/mark"
: >"$release/incremental/mark"
"$FAKE_CARGO_BUILD" "${args[@]}"
for artifact in "$release"/*; do
  [ -f "$artifact" ] && [[ "$artifact" != *.d ]] || continue
  printf '%s: %s/src/main.rs %s/src/lib.rs\n' "$artifact" "${runtime// /\\ }" "${runtime// /\\ }" >"$artifact.d"
done
SHIM
chmod 755 "$TMP_ROOT/bin/cargo"
ln -s "$SRC/tests/setup/rustup" "$TMP_ROOT/bin/rustup"
ln -s "$SRC/tests/setup/rustup" "$TMP_ROOT/bin/rustc"
export FAKE_TOOLCHAINS=1.96.1
# A caller under `rustup run` would otherwise choose the planted toolchain.
unset RUSTUP_TOOLCHAIN
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
unset DAYTONA_SANDBOX_ID
# Setup reads the home directory's skills when pruning: a scratch home.
export HOME="$TMP_ROOT/home"
export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share" XDG_STATE_HOME="$HOME/.local/state" XDG_CACHE_HOME="$HOME/.cache"
mkdir -p "$HOME"
# The planted kendex answers `project list --json` from FAKE_KENDEX_REGISTRY,
# or exits FAKE_KENDEX_EXIT.
cat >"$TMP_ROOT/bin/kendex" <<'SHIM'
#!/bin/sh
[ "$*" = 'project list --json' ] || exit 97
[ "${FAKE_KENDEX_EXIT:-0}" -eq 0 ] || exit "$FAKE_KENDEX_EXIT"
cat "$FAKE_KENDEX_REGISTRY"
SHIM
chmod 755 "$TMP_ROOT/bin/kendex"
export FAKE_KENDEX_REGISTRY="$TMP_ROOT/registry.json"
printf '[]\n' >"$FAKE_KENDEX_REGISTRY"

# chmod as BSD reads its arguments, first on PATH for every row, so a Linux
# run fails the placement a macOS one fails: getopt(3) stops at the first
# non-option, which is the mode, and a `--` after it is a file operand. BSD
# reports it, still changes the real operands and exits 1; so does the shim.
REAL_CHMOD="$(command -v chmod)"
cat >"$TMP_ROOT/bin/chmod" <<SHIM
#!/bin/sh
n=\$#; i=0; phase=opts; bad=0
while [ "\$i" -lt "\$n" ]; do
  arg=\$1; shift; i=\$((i + 1))
  case "\$phase" in
    opts) case "\$arg" in
      --) phase=mode; continue ;;
      -[RfhvHLP]*) set -- "\$@" "\$arg"; continue ;;
      *) phase=files; set -- "\$@" "\$arg"; continue ;;
    esac ;;
    mode) phase=files; set -- "\$@" "\$arg"; continue ;;
    files) if [ "\$arg" = "--" ]; then bad=1; echo "chmod: --: No such file or directory" >&2; continue; fi; set -- "\$@" "\$arg" ;;
  esac
done
"$REAL_CHMOD" "\$@"; rc=\$?
[ "\$bad" -eq 0 ] || exit 1
exit "\$rc"
SHIM
"$REAL_CHMOD" 755 "$TMP_ROOT/bin/chmod"
export REAL_PATH="$PATH"
export PATH="$TMP_ROOT/bin:$PATH"
: >"$TMP_ROOT/probe-after"
: >"$TMP_ROOT/probe-before"
RC=0
chmod 755 -- "$TMP_ROOT/probe-after" 2>/dev/null || RC=$?
assert_eq "$RC" 1 'premise: the chmod shim fails a -- after the mode, as BSD chmod does'
RC=0
chmod -- 755 "$TMP_ROOT/probe-before" || RC=$?
assert_eq "$RC" 0 'premise: the chmod shim passes a -- before the mode to the real chmod'
export FAKE_CARGO_LOG="$TMP_ROOT/cargo.log"
: >"$FAKE_CARGO_LOG"

# The second caller acknowledges when it reaches the claim mutation guard.
REAL_MKDIR="$(command -v mkdir)"
REAL_RM="$(command -v rm)"
REAL_MV="$(command -v mv)"
REAL_LN="$(command -v ln)"
export REAL_MKDIR REAL_RM REAL_MV REAL_LN
cat >"$TMP_ROOT/bin/mkdir" <<'SHIM'
#!/bin/sh
status=0
"$REAL_MKDIR" "$@" || status=$?
case "$*" in
  *.lock.update)
    if [ -n "${SETUP_CLAIM_WAIT_MARK:-}" ]; then : >"$SETUP_CLAIM_WAIT_MARK"; fi
    # One false success for a standing guard, then a mark at the next request.
    if [ -n "${SETUP_FALSE_MKDIR:-}" ]; then
      if [ -e "$SETUP_FALSE_MKDIR" ]; then
        : >"$SETUP_FALSE_MKDIR.again"
      elif [ "$status" -ne 0 ] && [ -d "$2" ]; then
        : >"$SETUP_FALSE_MKDIR"
        status=0
      fi
    fi
    ;;
esac
exit "$status"
SHIM
# The caller's rm can be a wrapper that finds itself on PATH to reach the next
# rm, so it runs on the PATH it came from: on a row's closed PATH the next rm is
# this shim again.
cat >"$TMP_ROOT/bin/rm" <<'SHIM'
#!/bin/sh
hold=
case "$*" in
  *.owner*.lock) hold=${SETUP_REAP_HOLD:-} ;;
  *.cargo) hold=${SETUP_TRIM_HOLD:-} ;;
esac
if [ -n "$hold" ]; then
  : >"$hold.ready"
  i=0
  while [ -e "$hold" ] && [ "$i" -lt 150 ]; do
    sleep 0.1
    i=$((i + 1))
  done
fi
PATH="$REAL_PATH" exec "$REAL_RM" "$@"
SHIM
cat >"$TMP_ROOT/bin/mv" <<'SHIM'
#!/bin/sh
if [ "${SETUP_DENY_HANDOFF:-0}" -eq 1 ] && [ "$#" -eq 4 ] && [ "${4##*/}" = .owner ]; then
  printf '%s\n' 'fixture: cannot replace private owner' >&2
  exit 1
fi
exec "$REAL_MV" "$@"
SHIM
cat >"$TMP_ROOT/bin/ln" <<'SHIM'
#!/bin/sh
case "${4:-}" in
  */.owner)
    if [ -n "${SETUP_UPDATE_HOLD:-}" ]; then
      callback=$(ps -o ppid= -p "$$" | tr -d '[:space:]')
      updater=$(ps -o ppid= -p "$callback" | tr -d '[:space:]')
      printf '%s\n' "$updater" >"$SETUP_UPDATE_HOLD.pid"
      : >"$SETUP_UPDATE_HOLD.ready"
      i=0
      while [ -e "$SETUP_UPDATE_HOLD" ] && [ "$i" -lt 150 ]; do
        sleep 0.1
        i=$((i + 1))
      done
      exit 1
    fi
    ;;
  *.lock.update/claim)
    if [ "${SETUP_DENY_CLAIM_LINK:-0}" -eq 1 ]; then
      printf '%s\n' 'fixture: cannot create staged claim' >&2
      exit 1
    fi
    ;;
  *.lock.update/mirror)
    hold=${SETUP_HANDOFF_HOLD:-}
    if [ -n "$hold" ] && [ -e "$hold" ]; then
      : >"$hold.ready"
      i=0
      while [ -e "$hold" ] && [ "$i" -lt 150 ]; do
        sleep 0.1
        i=$((i + 1))
      done
    fi
    ;;
esac
case "${2:-}" in
  */bin/.setup.*/*)
    hold=${SETUP_PUBLISH_HOLD:-}
    if [ -n "$hold" ]; then
      : >"$hold.ready"
      i=0
      while [ -e "$hold" ] && [ "$i" -lt 100 ]; do
        sleep 0.1
        i=$((i + 1))
      done
      [ ! -e "$hold" ] || exit 1
    fi
    ;;
esac
exec "$REAL_LN" "$@"
SHIM
chmod 755 "$TMP_ROOT/bin/mkdir" "$TMP_ROOT/bin/rm" "$TMP_ROOT/bin/mv" "$TMP_ROOT/bin/ln"

run() { # CACHE CMD ARGS... — stdout to $OUT, stderr to $ERR, status to $RC
  local cache="$1"
  shift
  RC=0
  AGENT_RUNTIME_CACHE="$cache" "$@" >"$TMP_ROOT/out" 2>"$TMP_ROOT/err" || RC=$?
  OUT="$(cat "$TMP_ROOT/out")"
  ERR="$(cat "$TMP_ROOT/err")"
}
calls() { wc -l <"$FAKE_CARGO_LOG" | tr -d ' '; }
key_of() { # OUT — the key the success line names
  local line="$1"
  line="${line#*key=}"
  printf '%s' "${line%% *}"
}

until_gone() { # PATH, a file or a symlink
  local n=0
  while [ -e "$1" ] || [ -L "$1" ]; do
    n=$((n + 1))
    [ "$n" -lt 100 ] || return 1
    sleep 0.1
  done
}

claim_update_recovery() {
  local signal="$1" killed_status="$2" mode="${3:-}"
  local cache="$TMP_ROOT/cache-update-$signal" hold="$TMP_ROOT/update-hold-$signal" key guard pid updater
  local before status=0 retry_status=0 expected
  key="$(bash -c '. "$1"; agent_runtime_key "$2"' _ "$PKG/scripts/lib/key.sh" "$PKG/runtime")"
  guard="$cache/build/agent-runtime/$key.lock.update"
  before="$(calls)"
  : >"$hold"
  SETUP_UPDATE_HOLD="$hold" AGENT_RUNTIME_CACHE="$cache" "$SETUP" >"$TMP_ROOT/holder.out" 2>"$TMP_ROOT/holder.err" &
  pid=$!
  # The holder is the shell executing with_claim_update. Its callback is
  # blocked inside take_claim before the shim creates the first claim link.
  if ! await_marker "$hold.ready" || ! read -r updater <"$hold.pid" ||
    [ "$(ps -o ppid= -p "$updater" | tr -d '[:space:]')" != "$pid" ]; then
    rm -- "$hold"
    wait "$pid" || :
    fail 'claim update: the launched setup reaches the claim callback' "$TMP_ROOT/holder.err"
    return
  fi
  kill -s "$signal" "$updater"
  wait "$pid" || status=$?
  assert_eq "$status" "$killed_status" "claim update ($signal): the update holder was stopped inside the callback"
  if [ "$mode" != dead-only ]; then
    run "$cache" "$SETUP"
    assert_eq "$RC|$ERR|$(calls)" "1|agent-runtime-setup: claim-update-timeout path=$guard|$before" \
      "claim update ($signal): a surviving callback keeps the guard held after the updater dies"
  fi
  # The shim exits without writing a claim. There is no cleanup from the
  # killed updater. Two contenders must share one successful build.
  rm -- "$hold"
  [ -d "$guard" ] || fail "claim update ($signal): the stopped holder left its guard"
  AGENT_RUNTIME_CACHE="$cache" "$SETUP" >"$TMP_ROOT/update-retry.out" 2>"$TMP_ROOT/update-retry.err" &
  pid=$!
  run "$cache" "$SETUP"
  wait "$pid" || retry_status=$?
  expected="agent-runtime-setup: key=$key binary=$cache/bin/agent-runtime-$key"
  assert_eq "$RC|$retry_status|$OUT|$(cat "$TMP_ROOT/update-retry.out")|$(calls)" \
    "0|0|$expected|$expected|$((before + 1))" \
    "claim update ($signal): the next setups recover the dead holder and build once" "$TMP_ROOT/err"
  if [ -d "$guard" ]; then fail "claim update ($signal): the finished build releases its guard"; fi
}

claim_update_unknown_holder() {
  local state="$1" cache="$TMP_ROOT/cache-update-$1" key guard before
  local diagnostic=holder=unknown
  key="$(bash -c '. "$1"; agent_runtime_key "$2"' _ "$PKG/scripts/lib/key.sh" "$PKG/runtime")"
  guard="$cache/build/agent-runtime/$key.lock.update"
  mkdir -p -- "$guard"
  before="$(calls)"
  if [ "$state" = perl-startup ]; then
    # Hide flock even on hosts that install it. Apply PERL5OPT only to the
    # lease interpreter, since macOS can use Perl to compute the SHA digest.
    local without_flock="$TMP_ROOT/no-flock-bin" real_perl tool found
    real_perl="$(command -v perl)"
    mkdir -- "$without_flock"
    for tool in awk bash cargo cat cut date find mkdir sha256sum shasum sleep sort wc; do
      if found="$(command -v "$tool")"; then ln -s "$found" "$without_flock/$tool"; fi
    done
    cat >"$without_flock/perl" <<'SHIM'
#!/bin/sh
PERL5OPT=-MKendex::Fixture::MissingModule exec "$SETUP_TEST_PERL" "$@"
SHIM
    chmod 755 "$without_flock/perl"
    : >"$guard/.flock"
    SETUP_TEST_PERL="$real_perl" PATH="$without_flock" run "$cache" "$SETUP"
    diagnostic="$diagnostic cause=lease-unavailable"
    [ -f "$guard/.flock" ] || fail 'claim update (perl-startup): the lease marker remains'
  else
    run "$cache" "$SETUP"
  fi
  assert_eq "$RC|$(calls)" "1|$before" "claim update ($state): an unverified guard refuses the build"
  assert_contains "$ERR" "claim-update-timeout path=$guard $diagnostic fix=" \
    "claim update ($state): the refusal identifies the unverified guard and recovery step"
  [ -d "$guard" ] || fail "claim update ($state): the guard is left for manual recovery"
}

# mkdir in uutils before 0.11.0 can report success for a guard another start
# holds. The first start's worker stands in its publish handoff, between its
# two staged links, when the second start gets that answer.
claim_update_false_mkdir() {
  local cache="$TMP_ROOT/cache-false-mkdir" build="$TMP_ROOT/false-build" hold="$TMP_ROOT/false-hold" lie="$TMP_ROOT/false-mkdir"
  local key log pid before expected status=0
  key="$(bash -c '. "$1"; agent_runtime_key "$2"' _ "$PKG/scripts/lib/key.sh" "$PKG/runtime")"
  log="$cache/build/agent-runtime/$key.log"
  expected="agent-runtime-setup: key=$key binary=$cache/bin/agent-runtime-$key"
  before="$(calls)"
  : >"$build"
  FAKE_CARGO_HOLD="$build" SETUP_HANDOFF_HOLD="$hold" run "$cache" "$SETUP" --detach
  await_marker "$build.pid" || fail 'claim update (false mkdir): the first start reaches Cargo' "$TMP_ROOT/err"
  : >"$hold"
  rm -- "$build"
  await_marker "$hold.ready" || fail 'claim update (false mkdir): the first start works inside its guard' "$log"
  SETUP_FALSE_MKDIR="$lie" AGENT_RUNTIME_CACHE="$cache" "$SETUP" >"$TMP_ROOT/false-out" 2>"$TMP_ROOT/false-err" &
  pid=$!
  await_marker "$lie.again" || fail 'claim update (false mkdir): the second start asks for the guard again' "$TMP_ROOT/false-err"
  rm -- "$hold"
  wait "$pid" || status=$?
  until_gone "$cache/build/agent-runtime/$key.lock" ||
    fail 'claim update (false mkdir): the first start releases its claim' "$log"
  assert_eq "$status|$(cat "$TMP_ROOT/false-out")|$(tail -n 1 "$log")|$(calls)" "0|$expected|$expected|$((before + 1))" \
    'claim update (false mkdir): both starts end with the same program from one Cargo call' "$log"
}

# After a false mkdir answer the holder can finish and remove its guard: as
# mkdir returns, or once the start has the directory open and calls TOOL.
# With blind, the start's shell gets the macOS answer: no directory is the one
# on /dev/fd/N. With replaced, another start makes its guard at once.
claim_update_guard_gone() { # TOOL [blind|replaced]
  local tool="$1" mode="${2:-}" row="$1${2:+, $2}" bin="$TMP_ROOT/gone-$1${2:-}-bin"
  local cache="$TMP_ROOT/cache-gone-$1${2:-}" gone="$TMP_ROOT/gone-$1${2:-}" bash_env=""
  local key guard before real
  # A host can lack flock: macOS ships none, though a Mac can have one installed.
  real="$(command -v "$tool")" || return 0
  key="$(bash -c '. "$1"; agent_runtime_key "$2"' _ "$PKG/scripts/lib/key.sh" "$PKG/runtime")"
  guard="$cache/build/agent-runtime/$key.lock.update"
  mkdir -p -- "$guard" "$bin"
  if [ "$tool" != mkdir ]; then
    # The other provider answers nothing, so TOOL alone judges the directory.
    printf '#!/bin/sh\nexit 1\n' >"$bin/flock"
    printf '#!/bin/sh\nexit 1\n' >"$bin/perl"
  fi
  case "$mode" in
    blind)
      bash_env="$bin/bash-env"
      cat >"$bash_env" <<'SHIM'
[() {
  case "${2:-}:${3:-}" in -ef:/dev/fd/*) return 1 ;; esac
  builtin [ "$@"
}
SHIM
      ;;
    replaced)
      # Perl answers only on a host whose shell cannot compare descriptors.
      printf '#!/bin/sh\n[ / -ef /dev/fd/8 ] 8</ && exit 1\nexec "%s" "$@"\n' "$(command -v perl)" >"$bin/perl"
      ;;
  esac
  cat >"$bin/$tool" <<'SHIM'
#!/bin/sh
end_holder() {
  [ ! -e "$GONE_MARK" ] || { rm -- "$GONE_MARK" && rmdir -- "$GONE_GUARD" || return
    [ "$GONE_MODE" != replaced ] || "$REAL_MKDIR" -- "$GONE_GUARD"; }
}
case "${0##*/}:$*" in
  mkdir:*.lock.update) "$GONE_TOOL" "$@" || exit $?; end_holder; exit ;;
  flock:* | perl:*.lock.update) end_holder ;;
esac
exec "$GONE_TOOL" "$@"
SHIM
  chmod -- 755 "$bin"/*
  : >"$gone"
  before="$(calls)"
  GONE_TOOL="$real" GONE_MARK="$gone" GONE_GUARD="$guard" GONE_MODE="$mode" BASH_ENV="$bash_env" \
    SETUP_FALSE_MKDIR="$gone.lie" PATH="$bin:$PATH" run "$cache" "$SETUP"
  if [ -e "$gone" ]; then fail "claim update (gone at $row): the guard was removed under the start"; fi
  if [ "$mode" = replaced ]; then
    assert_eq "$RC|$(calls)" "1|$before" "claim update (gone at $row): the start stays out of the other start's guard"
    assert_contains "$ERR" "claim-update-timeout path=$guard" \
      "claim update (gone at $row): the start waits its turn for that guard"
    [ -d "$guard" ] || fail "claim update (gone at $row): the other start's guard stays"
    return
  fi
  assert_eq "$RC|$OUT|$(calls)" "0|agent-runtime-setup: key=$key binary=$cache/bin/agent-runtime-$key|$((before + 1))" \
    "claim update (gone at $row): the start makes its own guard and builds" "$TMP_ROOT/err"
}

claim_update_shared() {
  local tool
  claim_update_false_mkdir
  for tool in mkdir flock perl; do claim_update_guard_gone "$tool"; done
  claim_update_guard_gone flock blind
  claim_update_guard_gone flock replaced
}

claim_update_cases() {
  claim_update_recovery KILL 137
  claim_update_recovery TERM 143
  claim_update_unknown_holder legacy
  claim_update_unknown_holder perl-startup
  claim_update_shared
}

if [ "${1:-}" = claim-update ]; then
  case "${2:-}" in
    dead-only) claim_update_recovery KILL 137 dead-only ;;
    term) claim_update_recovery TERM 143 ;;
    perl-startup) claim_update_unknown_holder perl-startup ;;
    shared) claim_update_shared ;;
    *) claim_update_cases ;;
  esac
  exit "$((FAIL != 0))"
fi

concurrent_placement() {
  local cache="$TMP_ROOT/cache-race" hold="$TMP_ROOT/race-hold" claim="$TMP_ROOT/race-wait" reap="$TMP_ROOT/race-reap"
  local pid waiter key before status=0 waiter_status=0
  before="$(calls)"
  key="$(bash -c '. "$1"; agent_runtime_key "$2"' _ "$PKG/scripts/lib/key.sh" "$PKG/runtime")"
  mkdir -p "$cache/build/agent-runtime"
  ln -s '1 1200' "$cache/build/agent-runtime/$key.lock"
  : >"$hold"
  : >"$reap"
  SETUP_REAP_HOLD="$reap" FAKE_CARGO_HOLD="$hold" AGENT_RUNTIME_CACHE="$cache" "$SETUP" >"$TMP_ROOT/race-out" 2>"$TMP_ROOT/race-err" &
  pid=$!
  await_marker "$reap.ready" || fail 'concurrent setup: the first caller reaches stale claim removal'
  SETUP_CLAIM_WAIT_MARK="$claim" AGENT_RUNTIME_CACHE="$cache" "$SETUP" >"$TMP_ROOT/wait-out" 2>"$TMP_ROOT/wait-err" &
  waiter=$!
  await_marker "$claim" || fail 'concurrent setup: the second setup reaches the held claim'
  rm -- "$reap"
  await_marker "$hold.pid" || fail 'concurrent setup: the first caller builds under the replacement claim'
  # An older detached reader can remove the public status link. The current
  # owner still holds the private target.
  rm -- "$cache/build/agent-runtime/$key.lock"
  run "$cache" "$SETUP" --detach
  assert_eq "$RC|$OUT" "0|agent-runtime-setup: runtime-building key=$key log=$cache/build/agent-runtime/$key.log" \
    'concurrent setup: detached setup sees the live foreground build'
  rm -- "$hold"
  wait "$pid" || status=$?
  wait "$waiter" || waiter_status=$?
  assert_eq "$status|$waiter_status|$(cat "$TMP_ROOT/race-out")|$(cat "$TMP_ROOT/wait-out")" \
    "0|0|agent-runtime-setup: key=$key binary=$cache/bin/agent-runtime-$key|agent-runtime-setup: key=$key binary=$cache/bin/agent-runtime-$key" \
    'concurrent setup: both foreground callers get the same binary' "$TMP_ROOT/wait-err"
  assert_eq "$(calls)" "$((before + 1))" 'concurrent setup: the claim prevents a second Cargo call before trim'
}

until_args() { # PID PREFIX
  local n=0
  until [[ "$(ps -p "$1" -ww -o args= 2>/dev/null || :)" == "$2"* ]]; do
    n=$((n + 1))
    [ "$n" -lt 100 ] || return 1
    sleep 0.1
  done
}

prune_before_cargo() {
  local cache="$TMP_ROOT/cache-prune-order" project="$TMP_ROOT/prune-project"
  local registry="$TMP_ROOT/prune-registry.json" hold="$TMP_ROOT/prune-cargo"
  local publish_hold="$TMP_ROOT/prune-publish"
  local builds="$cache/build/agent-runtime" unused key pid status=0 before mode
  local FAKE_CARGO_LOG="$TMP_ROOT/prune-cargo.log"
  export FAKE_CARGO_LOG
  : >"$FAKE_CARGO_LOG"
  unused="$(printf '%064d' 1)"
  mkdir -p "$project/skills/agent-runtime" "$builds/$unused/.cargo" "$builds/$unused/release" "$cache/bin"
  ln -s "$PKG/runtime" "$project/skills/agent-runtime/runtime"
  printf '[{"state":"ok","folder":"%s"}]\n' "$project" >"$registry"
  printf '#!/bin/sh\n' >"$TMP_ROOT/unused-binary"
  chmod -- 755 "$TMP_ROOT/unused-binary"
  cp -p "$TMP_ROOT/unused-binary" "$cache/bin/agent-runtime-$unused"
  printf 'agent-runtime: %s/src/main.rs\n' "$TMP_ROOT/gone" >"$TMP_ROOT/unused-dep-info"
  cp "$TMP_ROOT/unused-dep-info" "$builds/$unused/release/agent-runtime.d"
  : >"$builds/$unused/.cargo/old-output"

  : >"$hold"
  FAKE_KENDEX_REGISTRY="$registry" FAKE_CARGO_HOLD="$hold" FAKE_CARGO_EXIT=1 AGENT_RUNTIME_CACHE="$cache" \
    "$SETUP" >"$TMP_ROOT/prune-out" 2>"$TMP_ROOT/prune-err" &
  pid=$!
  await_marker "$hold.pid" || fail 'prune order: setup reaches fixture Cargo'
  if [ ! -e "$builds/$unused" ]; then
    pass 'prune order: the unused build folder is gone when Cargo starts'
  else
    fail 'prune order: the unused build folder is gone when Cargo starts'
  fi
  if [ ! -e "$cache/bin/agent-runtime-$unused" ]; then
    pass 'prune order: the unused binary is gone when Cargo starts'
  else
    fail 'prune order: the unused binary is gone when Cargo starts'
  fi
  rm -- "$hold"
  wait "$pid" || status=$?
  assert_eq "$status|$(cat "$TMP_ROOT/prune-out")" '1|' 'prune order: Cargo fails without publishing a new binary'

  # Fleet can install the desired binary ahead of setup while unused build
  # output remains.
  key="$(bash -c '. "$1"; agent_runtime_key "$2"' _ "$PKG/scripts/lib/key.sh" "$PKG/runtime")"
  cp -p "$TMP_ROOT/unused-binary" "$cache/bin/agent-runtime-$key"
  before="$(calls)"
  for mode in foreground detached; do
    cp -p "$TMP_ROOT/unused-binary" "$cache/bin/agent-runtime-$unused"
    mkdir -p "$builds/$unused/release" "$builds/$unused/.cargo"
    cp "$TMP_ROOT/unused-dep-info" "$builds/$unused/release/agent-runtime.d"
    : >"$builds/$unused/.cargo/old-output"
    set --
    [ "$mode" != detached ] || set -- --detach
    FAKE_KENDEX_REGISTRY="$registry" run "$cache" "$SETUP" "$@"
    assert_eq "$RC|$OUT|$ERR|$(calls)" "0|agent-runtime-setup: key=$key binary=$cache/bin/agent-runtime-$key||$before" \
      "prune order: cached $mode setup returns the binary without Cargo"
    if [ ! -e "$builds/$unused" ] && [ ! -e "$cache/bin/agent-runtime-$unused" ] &&
      [ -x "$cache/bin/agent-runtime-$key" ] && [ -f "$builds/$key/.cargo/release/deps/object.rlib" ]; then
      pass "prune order: cached $mode setup retires the unused key and keeps the current key"
    else
      fail "prune order: cached $mode setup retires the unused key and keeps the current key"
    fi
  done

  # A detached build can serve a read through an older binary while Cargo runs.
  rm -- "$cache/bin/agent-runtime-$key" "$hold.pid"
  cp -p "$TMP_ROOT/unused-binary" "$cache/bin/agent-runtime-$unused"
  mkdir -p "$builds/$unused/release"
  cp "$TMP_ROOT/unused-dep-info" "$builds/$unused/release/agent-runtime.d"
  : >"$hold"
  : >"$publish_hold"
  FAKE_KENDEX_REGISTRY="$registry" FAKE_CARGO_HOLD="$hold" SETUP_PUBLISH_HOLD="$publish_hold" \
    run "$cache" "$SETUP" --detach
  await_marker "$hold.pid" || fail 'prune order: detached setup reaches fixture Cargo'
  if [ -x "$cache/bin/agent-runtime-$unused" ]; then
    pass 'prune order: a detached build keeps the older binary while Cargo runs'
  else
    fail 'prune order: a detached build keeps the older binary while Cargo runs'
  fi
  rm -- "$hold"
  await_marker "$publish_hold.ready" || fail 'prune order: detached setup reaches binary publication'
  if [ ! -e "$cache/bin/agent-runtime-$key" ] && [ -x "$cache/bin/agent-runtime-$unused" ]; then
    pass 'prune order: the older binary is available immediately before detached publication'
  else
    fail 'prune order: the older binary is available immediately before detached publication'
  fi
  rm -- "$publish_hold"
  until_gone "$builds/$key.lock" || fail 'prune order: detached setup completes'
  if [ -x "$cache/bin/agent-runtime-$key" ] && [ ! -e "$cache/bin/agent-runtime-$unused" ] &&
    [ ! -e "$builds/$unused" ]; then
    pass 'prune order: detached setup retires the old key after placing the replacement'
  else
    fail 'prune order: detached setup retires the old key after placing the replacement'
  fi
}

# A package as its folder holds it, uncommitted changes included, without the
# runtime's build output, which can be gigabytes. A tar may stop reading at the
# archive's end marker while the writer still sends padding, so cat takes the rest.
copy_package() {
  mkdir -p "$2"
  tar -C "$1" --exclude ./runtime/target -cf - . | { tar -C "$2" -xf - && cat >/dev/null; }
}

# Each copy runs against a reader that stops after one block and succeeds, so
# only the writer can fail it.
copy_package_early_reader() (
  tar() {
    case " $* " in
      *' -xf '*) dd bs=512 count=1 of=/dev/null 2>/dev/null ;;
      *) command tar "$@" ;;
    esac
  }
  copy_package "$1" "$TMP_ROOT/early-reader"
)

hosted_prune() {
  local source="$TMP_ROOT/hosted-source" clone="$TMP_ROOT/hosted clone" lane="$TMP_ROOT/hosted-worktree"
  local cache="$TMP_ROOT/cache-hosted-prune" name package runtime old old_key key lane_key output before fixture_key
  local running_key running_binary running_build runner foreign_key foreign_binary foreign_build dep_info
  local unread_path denied_cache denied_path denied_dep_info
  local agent_setup="$clone/.agents/skills/agent-runtime/scripts/setup"
  local orch_setup="$clone/.agents/skills/orch/scripts/setup"
  local -a protected_bins=() protected_builds=()
  old_key="$(printf '%064d' 1)"

  if copy_package_early_reader "$ROOT/skills/orch"; then
    pass 'package copy: a reader that stops early does not fail the writer'
  else
    fail 'package copy: a reader that stops early does not fail the writer'
  fi
  if copy_package_early_reader "$TMP_ROOT/absent" 2>"$TMP_ROOT/err"; then
    fail 'package copy: a missing source folder fails the copy'
  else
    pass 'package copy: a missing source folder fails the copy'
  fi

  mkdir -p "$cache/bin"
  copy_package "${AGENT_RUNTIME_UNDER_TEST:-$SRC}" "$source/.agents/skills/agent-runtime"
  copy_package "$ROOT/skills/orch" "$source/.agents/skills/orch"
  git -C "$source" init -q
  git -C "$source" config gc.auto 0
  git -C "$source" config maintenance.auto false
  git -C "$source" add -f .agents/skills
  git -C "$source" -c user.name=fixture -c user.email=fixture@example.invalid commit -q -m fixture
  git clone -q --no-hardlinks -c gc.auto=0 -c maintenance.auto=false "$source" "$clone"
  git -C "$clone" worktree add -q --detach "$lane"
  printf '// linked worktree uses a different runtime\n' >>"$lane/.agents/skills/agent-runtime/runtime/src/lib.rs"

  output=""
  for name in agent-runtime orch-runtime; do
    package="$name"
    [ "$name" != orch-runtime ] || package=orch
    runtime="$clone/.agents/skills/$package/runtime"
    key="$(bash -c '. "$1"; agent_runtime_key "$2"' _ "$PKG/scripts/lib/key.sh" "$runtime")"
    lane_key="$(bash -c '. "$1"; agent_runtime_key "$2"' _ "$PKG/scripts/lib/key.sh" "$lane/.agents/skills/$package/runtime")"
    if [ "$key" = "$lane_key" ]; then fail "hosted prune: the linked worktree has its own $name key"; fi
    old="$cache/build/$name/$old_key"
    mkdir -p "$old/release" "$cache/build/$name/$key" "$cache/build/$name/$lane_key/release"
    for fixture_key in "$old_key" "$key" "$lane_key"; do
      printf '#!/bin/sh\n' >"$cache/bin/$name-$fixture_key"
      chmod -- 755 "$cache/bin/$name-$fixture_key"
    done
    protected_bins+=("$cache/bin/$name-$key" "$cache/bin/$name-$lane_key")
    protected_builds+=("$cache/build/$name/$key" "$cache/build/$name/$lane_key")
    printf '%s: %s/src/main.rs\n' "$name" "${runtime// /\\ }" >"$old/release/$name.d"
    printf '%s: %s/.agents/skills/%s/runtime/src/main.rs\n' "$name" "$lane" "$package" \
      >"$cache/build/$name/$lane_key/release/$name.d"
    output="${output:+$output$'\n'}$name-setup: key=$key binary=$cache/bin/$name-$key"
  done

  old="$cache/build/agent-runtime/$old_key"
  run "$cache" "$agent_setup"
  assert_contains "$ERR" 'prune-skipped cause=checkout-unrecorded' 'hosted prune: a local unrecorded clone skips the census'
  DAYTONA_SANDBOX_ID=fixture FAKE_KENDEX_EXIT=1 run "$cache" "$agent_setup"
  assert_contains "$ERR" 'prune-skipped cause=projects-unread' 'hosted prune: Daytona still requires a readable project list'
  foreign_key="$(printf '%064d' 3)"
  foreign_binary="$cache/bin/agent-runtime-$foreign_key"
  foreign_build="$cache/build/agent-runtime/$foreign_key"
  dep_info="$foreign_build/release/agent-runtime.d"
  mkdir -p "$foreign_build/release"
  cp -p "$cache/bin/agent-runtime-$old_key" "$foreign_binary"
  printf 'agent-runtime: %s/.agents/skills/agent-runtime/runtime/src/main.rs\n' "$source" >"$dep_info"
  DAYTONA_SANDBOX_ID=fixture run "$cache" "$agent_setup"
  assert_contains "$ERR" "prune-skipped cause=checkout-unrecorded runtime=$source" \
    "hosted prune: another clone's dep-info still vetoes cleanup"
  if [ "$(id -u)" -ne 0 ]; then
    for unread_path in "$dep_info" "$foreign_build/release" "$foreign_build"; do
      denied_cache="$cache-denied-${unread_path##*/}"
      cp -R "$cache" "$denied_cache"
      denied_path="$denied_cache/${unread_path#"$cache"/}"
      denied_dep_info="$denied_cache/${dep_info#"$cache"/}"
      chmod -- 000 "$denied_path"
      DAYTONA_SANDBOX_ID=fixture run "$denied_cache" "$agent_setup"
      chmod -- u+rwX "$denied_path"
      assert_eq "$RC|$ERR" "0|agent-runtime-setup: prune-skipped cause=dep-info-unread path=$denied_dep_info" \
        "hosted prune: access denied at ${unread_path#"$foreign_build"/} identifies the dep-info path"
      if [ -x "$denied_cache/bin/agent-runtime-$old_key" ] && [ -d "$denied_cache/${old#"$cache"/}" ]; then
        pass "hosted prune: access denied at ${unread_path#"$foreign_build"/} preserves the other binary and build"
      else
        fail "hosted prune: access denied at ${unread_path#"$foreign_build"/} preserves the other binary and build"
      fi
    done
  fi
  rm -- "$dep_info"
  protected_bins+=("$foreign_binary")
  protected_builds+=("$foreign_build")

  running_key="$(printf '%064d' 2)"
  running_binary="$cache/bin/agent-runtime-$running_key"
  running_build="$cache/build/agent-runtime/$running_key"
  cp -p "$cache/bin/agent-runtime-$old_key" "$running_binary"
  mkdir -p "$running_build/release"
  cp "$old/release/agent-runtime.d" "$running_build/release/agent-runtime.d"
  bash -c 'exec -a "$1" sleep 30' _ "$running_binary" &
  runner=$!
  until_args "$runner" "$running_binary" || fail 'hosted prune: a process is running under a superseded cache key'

  before="$(calls)"
  DAYTONA_SANDBOX_ID=fixture run "$cache" "$orch_setup"
  assert_eq "$RC|$OUT|$ERR|$(calls)" "0|$output||$before" 'hosted prune: orch setup reuses both keys with no Cargo'
  if [ -x "$running_binary" ] && [ -d "$running_build" ]; then
    pass 'hosted prune: setup keeps the superseded key while its process is running'
  else
    fail 'hosted prune: setup keeps the superseded key while its process is running'
  fi
  kill "$runner" 2>/dev/null || :
  wait "$runner" 2>/dev/null || :
  for name in agent-runtime orch-runtime; do
    if [ ! -e "$cache/build/$name/$old_key" ] && [ ! -e "$cache/bin/$name-$old_key" ]; then
      pass "hosted prune: the unrecorded Daytona clone retires unused $name output and binary"
    else
      fail "hosted prune: the unrecorded Daytona clone retires unused $name output and binary"
    fi
  done
  for fixture_key in "${protected_bins[@]}"; do
    if [ ! -x "$fixture_key" ]; then fail 'hosted prune: setup keeps each checkout binary' "$fixture_key"; fi
  done
  for fixture_key in "${protected_builds[@]}"; do
    if [ ! -d "$fixture_key" ]; then fail 'hosted prune: setup keeps each checkout build folder' "$fixture_key"; fi
  done
}

if [ "${1:-}" = placement-race ]; then
  concurrent_placement
  exit "$((FAIL != 0))"
fi
if [ "${1:-}" = prune-order ]; then
  prune_before_cargo
  exit "$((FAIL != 0))"
fi
if [ "${1:-}" = hosted-prune ]; then
  hosted_prune
  exit "$((FAIL != 0))"
fi

CACHE="$TMP_ROOT/cache"

build_tree() (
  cd -- "$1" && find . -mindepth 1 -print | LC_ALL=C sort
)

until_group_exits() { # PGID
  local group="$1" active n=0
  [ -n "$group" ] || return 1
  while :; do
    active="$(ps -A -o pgid= -o stat= | awk -v group="$group" '$1 == group && $2 !~ /^Z/ { print $1 }')" || return 1
    [ -n "$active" ] || return 0
    n=$((n + 1))
    [ "$n" -lt 100 ] || return 1
    sleep 0.1
  done
}

source_drift() {
  local cache="$TMP_ROOT/cache-changing-detach" project="$TMP_ROOT/drift-checkout"
  local registry="$TMP_ROOT/drift-registry.json" hold="$TMP_ROOT/change-hold"
  local runtime="$project/skills/agent-runtime/runtime" key old_target cargo_group
  mkdir -p "${runtime%/*}"
  cp -R "$PKG/runtime" "$runtime"
  # The process census also sees other suites and installed runtimes.
  printf '// Private source-drift fixture %s\n' "${TMP_ROOT##*/}" >>"$runtime/src/lib.rs"
  printf '[{"folder":"%s","state":"ok","worktree":null}]\n' "$project" >"$registry"
  key="$(bash -c '. "$1"; agent_runtime_key "$2"' _ "$PKG/scripts/lib/key.sh" "$runtime")"
  old_target="$cache/build/agent-runtime/$key"
  : >"$hold"
  FAKE_KENDEX_REGISTRY="$registry" FAKE_CARGO_HOLD="$hold" run "$cache" "$SETUP" --detach --runtime "$runtime"
  await_marker "$hold.pid" || fail 'detach: the changing checkout reaches Cargo'
  read -r _ cargo_group <"$hold.pid"
  printf '// changed during Cargo\n' >>"$runtime/src/lib.rs"
  rm -- "$hold"
  # The worker removes .lock before its keyed cleanup commands exit. They
  # still count as users until the detached process group has stopped.
  until_group_exits "$cargo_group" || { fail 'detach: the changing checkout finished claim cleanup'; return; }
  if [ ! -e "$cache/bin/agent-runtime-$key" ] && [ ! -e "$old_target.failed" ]; then
    pass 'detach: a source change leaves the old key unpublished and available for retry'
  else
    fail 'detach: a source change leaves the old key unpublished and available for retry'
  fi
  assert_contains "$(cat "$old_target.log")" "agent-runtime-setup: sources-changed key=$key" \
    'detach: a source change records the mismatch in the build log'
  mkdir -p "$old_target/release"
  printf 'legacy executable\n' >"$old_target/release/agent-runtime"
  FAKE_KENDEX_REGISTRY="$registry" run "$cache" "$SETUP" --runtime "$runtime"
  assert_eq "$RC" 0 'prune: the updated checkout builds successfully' "$TMP_ROOT/err"
  assert_eq "$(build_tree "$old_target")" "$(printf './release\n./release/agent-runtime\n')" \
    'prune: source drift retires the abandoned private target and preserves legacy output'
}

if [ "${1:-}" = source-drift ]; then
  source_drift
  exit "$((FAIL != 0))"
fi

bounded_setup() { # SETUP ARGS...
  python3 - "$@" <<'PY'
import subprocess
import sys

try:
    raise SystemExit(subprocess.call(sys.argv[1:], timeout=4))
except subprocess.TimeoutExpired:
    raise SystemExit(124)
PY
}

# --- first setup builds once and places the keyed binary ------------------
# Under the chmod shim above: a placement whose chmod puts `--` after the
# mode fails here with place-failed.
run "$CACHE" "$SETUP"
assert_eq "$RC" 0 'first setup exits 0' "$TMP_ROOT/err"
KEY="$(key_of "$OUT")"
assert_eq "${#KEY}" 64 'the key is one sha256 hex'
case "$KEY" in *[!0-9a-f]*) fail 'the key is lower-case hex' "$KEY" ;; *) pass 'the key is lower-case hex' ;; esac
assert_eq "$OUT" "agent-runtime-setup: key=$KEY binary=$CACHE/bin/agent-runtime-$KEY" 'setup prints the one machine line'
if [ -x "$CACHE/bin/agent-runtime-$KEY" ]; then pass 'the keyed binary is executable'; else fail 'the keyed binary is executable'; fi
assert_eq "$(calls)" 1 'one cargo call'
assert_contains "$(cat "$FAKE_CARGO_LOG")" "build --release --locked --manifest-path $PKG/runtime/Cargo.toml" 'cargo builds the locked release of the package manifest'
assert_not_contains "$(cat "$FAKE_CARGO_LOG")" '--offline' 'no --offline without the flag'
assert_eq "$(ls -A "$CACHE/bin")" "agent-runtime-$KEY" 'bin/ holds the binary and no temporary'
assert_eq "$(build_tree "$CACHE/build/agent-runtime/$KEY")" "$(printf './release\n./release/agent-runtime.d\n')" \
  'setup keeps only dep-info in the successful build folder'

# --- the same key again builds nothing ------------------------------------
run "$CACHE" "$SETUP"
assert_eq "$RC" 0 'repeated setup exits 0' "$TMP_ROOT/err"
assert_eq "$OUT" "agent-runtime-setup: key=$KEY binary=$CACHE/bin/agent-runtime-$KEY" 'repeated setup prints the same line'
assert_eq "$(calls)" 1 'repeated setup calls cargo no second time'
if [ "${1:-}" = trim ]; then
  exit "$((FAIL != 0))"
fi

LEGACY_CACHE="$TMP_ROOT/cache-legacy-placement"
LEGACY_RELEASE="$LEGACY_CACHE/build/agent-runtime/$KEY/release"
mkdir -p "$LEGACY_RELEASE/deps"
printf 'legacy executable\n' >"$LEGACY_RELEASE/agent-runtime"
run "$LEGACY_CACHE" "$SETUP"
assert_eq "$RC" 0 'legacy overlap: current setup places its own build' "$TMP_ROOT/err"
assert_eq "$(cat "$LEGACY_RELEASE/agent-runtime")" 'legacy executable' \
  'legacy overlap: old setup can still read its release executable before placement'
assert_eq "$(build_tree "$LEGACY_CACHE/build/agent-runtime/$KEY")" \
  "$(printf './release\n./release/agent-runtime\n./release/agent-runtime.d\n./release/deps\n')" \
  'legacy overlap: only the current private Cargo target goes'

if [ "$(id -u)" -ne 0 ]; then
  DENIED="$TMP_ROOT/cache-no-search"
  mkdir -p "$DENIED/build/agent-runtime"
  chmod 600 "$DENIED/build/agent-runtime"
  run "$DENIED" bounded_setup "$SETUP"
  chmod 700 "$DENIED/build/agent-runtime"
  assert_eq "$RC" 1 'setup returns an error for a cache directory without search permission'
  assert_contains "$ERR" 'agent-runtime-setup: cache-unwritable' 'setup reports the denied cache operation'
fi

RC=0
python3 -B "$SRC/tests/setup/wrapper-timeout.py" "$WRAPPER" "$PKG/scripts/lib/key.sh" "$TMP_ROOT" 2>"$TMP_ROOT/err" || RC=$?
assert_eq "$RC" 0 'wrapper timeout during a build leaves the keyed binary ready' "$TMP_ROOT/err"
if [ "${1:-}" = wrapper-timeout ]; then
  exit "$((FAIL != 0))"
fi

claim_update_cases
concurrent_placement

# --- --offline reaches cargo ----------------------------------------------
run "$TMP_ROOT/cache-offline" "$SETUP" --offline
assert_eq "$RC" 0 'offline setup exits 0' "$TMP_ROOT/err"
assert_contains "$(tail -n 1 "$FAKE_CARGO_LOG")" 'build --release --locked --offline' '--offline passes to cargo'
assert_eq "$(key_of "$OUT")" "$KEY" 'the key is the inputs, not the cache or flags'

# --- one changed source byte is another key -------------------------------
printf '\n' >>"$PKG/runtime/src/lib.rs"
run "$TMP_ROOT/cache-changed" "$SETUP"
assert_eq "$RC" 0 'setup after a source change exits 0' "$TMP_ROOT/err"
KEY2="$(key_of "$OUT")"
if [ "$KEY2" != "$KEY" ]; then pass 'a changed source byte changes the key'; else fail 'a changed source byte changes the key' "$KEY2"; fi
if [ -x "$TMP_ROOT/cache-changed/bin/agent-runtime-$KEY2" ]; then pass 'the new key gets its own binary'; else fail 'the new key gets its own binary'; fi
# Put the byte back: the rows below speak of KEY.
cp -p "$SRC/runtime/src/lib.rs" "$PKG/runtime/src/lib.rs"

# --- the wrapper execs the keyed binary, and builds a missing one ----------
run "$CACHE" "$WRAPPER" inspect --record r.json
assert_eq "$RC" 0 'wrapper exits with the binary' "$TMP_ROOT/err"
assert_eq "$OUT" 'fake-binary argv=inspect --record r.json' 'wrapper hands every argument to the keyed binary'

# A PATH holding every tool the wrapper and the setup read but cargo.
NOCARGO="$TMP_ROOT/no-cargo-bin"
mkdir -p "$NOCARGO"
for tool in awk bash cat chmod cut date find ln mkdir mktemp mv readlink rm rmdir sh sha256sum shasum sleep sort tr wc; do
  if found="$(command -v "$tool")"; then ln -s "$found" "$NOCARGO/$tool"; fi
done
before="$(calls)"
RC=0
OUT="$(PATH="$NOCARGO" AGENT_RUNTIME_CACHE="$TMP_ROOT/cache-empty" "$WRAPPER" version 2>"$TMP_ROOT/err")" || RC=$?
expected_err="$(printf '%s\n' \
  "agent-runtime: setup-required key=$KEY run=$PKG/scripts/setup" \
  "agent-runtime-fetch: fetch-unavailable cause=tool-missing tool=gh artifact=agent-runtime-$KEY")"
assert_eq "$RC|$(cat "$TMP_ROOT/err")|$OUT|$(calls)" "69|$expected_err||$before" \
  'wrapper with no cargo or gh exits 69, prints both diagnostics in order, and writes no reply or new cargo call'
if [ ! -e "$TMP_ROOT/cache-empty" ]; then pass 'wrapper with no cargo writes no cache'; else fail 'wrapper with no cargo writes no cache'; fi

# The checkout moves to new runtime sources by a plain fast-forward, as a
# person's or an automation's pull moves it, and the next call answers.
MOVED="$TMP_ROOT/moved"
mkdir -p "$MOVED"
cp -R "$PKG/scripts" "$PKG/runtime" "$MOVED/"
git -C "$MOVED" init -q -b main
git -C "$MOVED" config gc.auto 0
git -C "$MOVED" config maintenance.auto false
git -C "$MOVED" add -A
git -C "$MOVED" -c user.name=fixture -c user.email=fixture@example.invalid commit -q -m base
git -C "$MOVED" checkout -q -b topic
printf '// moved\n' >>"$MOVED/runtime/src/lib.rs"
git -C "$MOVED" -c user.name=fixture -c user.email=fixture@example.invalid commit -q -am moved
git -C "$MOVED" checkout -q main
MC="$TMP_ROOT/cache-moved"
run "$MC" "$MOVED/scripts/setup"
assert_eq "$RC|$(key_of "$OUT")" "0|$KEY" 'premise: the checkout before the move holds the program for its key' "$TMP_ROOT/err"
git -C "$MOVED" merge -q --ff-only topic
before="$(calls)"
run "$MC" "$MOVED/scripts/agent-runtime" version
MOVED_KEY="$(key_of "$(grep '^agent-runtime-setup: key=' "$TMP_ROOT/err")")"
assert_eq "$RC|$OUT|$(calls)" "0|fake-binary argv=version|$((before + 1))" \
  'after a fast-forward past a runtime change the next call builds once and answers' "$TMP_ROOT/err"
assert_eq "$(head -n 1 "$TMP_ROOT/err")" "agent-runtime: setup-building key=$MOVED_KEY run=$MOVED/scripts/setup" \
  'the call names the runtime and key it builds on its first stderr line'
if [ "$MOVED_KEY" != "$KEY" ] && [ -x "$MC/bin/agent-runtime-$MOVED_KEY" ]; then pass 'the build placed the moved sources'"'"' own key'; else fail 'the build placed the moved sources'"'"' own key' "$MOVED_KEY"; fi

# A build that fails ends the call with the setup's refusal, last on stderr.
printf '// failing\n' >>"$MOVED/runtime/src/lib.rs"
FAKE_CARGO_EXIT=1 run "$MC" "$MOVED/scripts/agent-runtime" version
assert_eq "$RC|$OUT" '69|' 'a call whose build fails exits 69 with no reply'
case "$(head -n 1 "$TMP_ROOT/err")" in
  "agent-runtime: setup-building key="*" run=$MOVED/scripts/setup") pass 'a call whose build fails names the build first' ;;
  *) fail 'a call whose build fails names the build first' "$ERR" ;;
esac
case "${ERR##*$'\n'}" in
  'agent-runtime-setup: build-failed status=1 key='*) pass "the setup's refusal is the call's last stderr line" ;;
  *) fail "the setup's refusal is the call's last stderr line" "$ERR" ;;
esac

# --- a failed build leaves bin/ empty --------------------------------------
FAKE_CARGO_EXIT=1 run "$TMP_ROOT/cache-failed" "$SETUP"
assert_eq "$RC" 1 'failed build exits 1'
assert_contains "$ERR" "agent-runtime-setup: build-failed status=1 key=$KEY" 'failed build refuses with its key'
assert_contains "$ERR" 'fake cargo: build failed' "cargo's stderr passes through"
assert_eq "$OUT" '' 'failed build prints no success line'
assert_eq "$(ls -A "$TMP_ROOT/cache-failed/bin")" '' 'bin/ holds nothing after a failed build'

# --- a caller's lower pin does not choose the build's toolchain -----------
PIN="$TMP_ROOT/pinned"
mkdir -p "$PIN"
printf '[toolchain]\nchannel = "1.94.0"\n' >"$PIN/rust-toolchain.toml"
cd "$PIN"
FAKE_TOOLCHAINS='1.94.0 1.98.1' run "$PIN" cargo build --manifest-path "$PKG/runtime/Cargo.toml"
assert_contains "$ERR" 'rustc 1.94.0 is not supported' "premise: cargo in the pinned directory refuses the caller's toolchain"
FAKE_TOOLCHAINS='1.94.0 1.98.1' run "$TMP_ROOT/cache-pinned" "$SETUP"
assert_eq "$RC" 0 'setup under a lower pin builds on a toolchain at the rust-version' "$TMP_ROOT/err"
before="$(calls)"
FAKE_TOOLCHAINS=1.94.0 run "$TMP_ROOT/cache-old" "$SETUP"
assert_eq "$RC|$ERR|$(calls)" "1|agent-runtime-setup: toolchain-missing rust-version=1.96 key=$KEY fix=rustup toolchain install 1.96|$before" 'setup without such a toolchain refuses, names the install and builds nothing'
FAKE_TOOLCHAINS='' run "$TMP_ROOT/cache-unlisted" "$SETUP"
assert_eq "$RC" 0 'a rustup that lists no toolchain, as under an isolated HOME, leaves the build to cargo' "$TMP_ROOT/err"
cd "$ROOT"

# --- a dependent crate is keyed on its inputs and its dependency's ----------
# A crate that declares this runtime by path, laid out as orch's runtime is
# beside agent-runtime's: dep/runtime beside runtime, the dependency two
# levels up. The dev-dependency path points nowhere: a key that read it
# would refuse inputs-missing.
DEP="$PKG/dep/runtime"
mkdir -p "$DEP/src"
cat >"$DEP/Cargo.toml" <<'TOML'
[package]
name = "dep-runtime"
version = "0.1.0"
edition = "2024"

[[bin]]
name = "dep-runtime"
path = "src/main.rs"

[dependencies]
agent-runtime = { path = "../../runtime" }
serde = "1"

[dev-dependencies]
fixture = { path = "../nowhere" }
TOML
printf 'fn main() {}\n' >"$DEP/src/main.rs"
printf '# fake lock\n' >"$DEP/Cargo.lock"
DEP_CACHE="$TMP_ROOT/cache-dep"
run "$DEP_CACHE" "$SETUP" --runtime "$DEP" --name dep-runtime
assert_eq "$RC" 0 'setup of a dependent crate exits 0' "$TMP_ROOT/err"
DEP_KEY="$(key_of "$OUT")"
assert_eq "${#DEP_KEY}" 64 'the dependent key is one sha256 hex'
if [ "$DEP_KEY" != "$KEY" ]; then pass 'the dependent crate has its own key'; else fail 'the dependent crate has its own key' "$DEP_KEY"; fi
assert_eq "$OUT" "dep-runtime-setup: key=$DEP_KEY binary=$DEP_CACHE/bin/dep-runtime-$DEP_KEY" 'the line and the binary carry the name'
assert_contains "$(tail -n 1 "$FAKE_CARGO_LOG")" "--manifest-path $DEP/Cargo.toml" 'cargo builds the named crate'
if [ -x "$DEP_CACHE/bin/dep-runtime-$DEP_KEY" ]; then pass 'the named binary is executable'; else fail 'the named binary is executable'; fi
if [ -d "$DEP_CACHE/build/dep-runtime/$DEP_KEY" ]; then pass 'the build lands under the name and the key'; else fail 'the build lands under the name and the key'; fi
before="$(calls)"
run "$DEP_CACHE" "$SETUP" --runtime "$DEP" --name dep-runtime
assert_eq "$(key_of "$OUT")|$(calls)" "$DEP_KEY|$before" 'the same inputs give the same key and no build'

printf '\n' >>"$PKG/runtime/src/lib.rs"
run "$TMP_ROOT/cache-dep-changed" "$SETUP" --runtime "$DEP" --name dep-runtime
assert_eq "$RC" 0 'setup after a dependency change exits 0' "$TMP_ROOT/err"
if [ "$(key_of "$OUT")" != "$DEP_KEY" ]; then pass 'a changed byte in the dependency changes the dependent key'; else fail 'a changed byte in the dependency changes the dependent key' "$DEP_KEY"; fi
cp -p "$SRC/runtime/src/lib.rs" "$PKG/runtime/src/lib.rs"

printf '\n' >>"$DEP/src/main.rs"
run "$TMP_ROOT/cache-dep-own" "$SETUP" --runtime "$DEP" --name dep-runtime
assert_eq "$RC" 0 'setup after an own-source change exits 0' "$TMP_ROOT/err"
if [ "$(key_of "$OUT")" != "$DEP_KEY" ]; then pass 'a changed byte in the dependent crate changes its key'; else fail 'a changed byte in the dependent crate changes its key' "$DEP_KEY"; fi
printf 'fn main() {}\n' >"$DEP/src/main.rs"

run "$DEP_CACHE" "$SETUP" --runtime "$DEP" --name dep-runtime
assert_eq "$(key_of "$OUT")" "$DEP_KEY" 'the restored inputs give the first key again'

# --- a runtime that is not there, and a manifest that cannot be read -------
before="$(calls)"
run "$TMP_ROOT/cache-missing" "$SETUP" --runtime "$PKG/nowhere" --name dep-runtime
assert_eq "$RC" 1 'a missing runtime exits 1'
assert_eq "$ERR" "dep-runtime-setup: runtime-missing runtime=$PKG/nowhere" 'a missing runtime refuses by name'
assert_eq "$OUT|$(calls)" "|$before" 'a missing runtime prints no line and builds nothing'
if [ "$(id -u)" -ne 0 ]; then
  chmod 000 "$DEP/Cargo.toml"
  run "$TMP_ROOT/cache-unreadable" "$SETUP" --runtime "$DEP" --name dep-runtime
  chmod 644 "$DEP/Cargo.toml"
  assert_eq "$RC" 1 'an unreadable manifest exits 1'
  assert_eq "$ERR" "dep-runtime-setup: manifest-unreadable path=$DEP/Cargo.toml" 'an unreadable manifest refuses by path'
  assert_eq "$OUT|$(calls)" "|$before" 'an unreadable manifest prints no line and builds nothing'
else
  echo 'note: running as root, so no file is unreadable; the manifest-unreadable rows did not run'
fi

# --- the default cache root is XDG --------------------------------------
RC=0
env -u AGENT_RUNTIME_CACHE XDG_CACHE_HOME="$TMP_ROOT/xdg" "$SETUP" >"$TMP_ROOT/out" 2>"$TMP_ROOT/err" || RC=$?
assert_eq "$RC" 0 'setup under XDG_CACHE_HOME exits 0' "$TMP_ROOT/err"
assert_eq "$(cat "$TMP_ROOT/out")" "agent-runtime-setup: key=$KEY binary=$TMP_ROOT/xdg/kendex/agent-runtime/bin/agent-runtime-$KEY" 'the default cache is kendex/agent-runtime under XDG_CACHE_HOME'

# --- before Cargo, setup removes build output no key uses -------------------
prune_before_cargo
hosted_prune
# One cache holding a key of each kind setup tells apart, then a build of the
# package's key from a registered copy of the package, since a build from a
# checkout no record names removes nothing. The registered checkouts beside
# it: a repository and its linked
# worktree, a folder in no repository (a source catalog's skills/ layout),
# beside the home directory. The unregistered ones: a runtime a cargo is
# building now, and a hosted lane's clone for the row after. Each holds the
# package's runtime one comment off, so each resolves to a key of its own.
# Every finished build's dep-info names a checkout that is gone unless a row
# says otherwise.
PC="$TMP_ROOT/cache-prune"
PB="$PC/build/agent-runtime"
mkdir -p "$PB" "$PC/bin"
hex() { printf '%064d' 0 | tr 0 "$1"; }
placed() { printf '#!/bin/sh\n' >"$PC/bin/agent-runtime-$1" && chmod -- 755 "$PC/bin/agent-runtime-$1"; }
built_from() { # KEY RUNTIME — the dep-info cargo leaves, a space escaped as `\ `
  local escaped="${2// /\\ }"
  printf '%s: %s/src/main.rs %s/src/lib.rs %s/skills/other/runtime/src/lib.rs\n' \
    "$PB/$1/release/agent-runtime" "$escaped" "$escaped" "$TMP_ROOT/dependency" >"$PB/$1/release/agent-runtime.d"
}
built() { mkdir -p "$PB/$1/release" && : >"$PB/$1.log" && placed "$1" && built_from "$1" "$TMP_ROOT/gone/$1"; }
runtime_copy() { # DEST MARK
  mkdir -p "$1"
  cp -p "$PKG/runtime/Cargo.toml" "$PKG/runtime/Cargo.lock" "$1/"
  cp -R "$PKG/runtime/src" "$1/src"
  printf '// %s\n' "$2" >>"$1/src/lib.rs"
}
key_at() { bash -c 'refuse() { exit 1; }; . "$1"; agent_runtime_key "$2"' _ "$SRC/scripts/lib/key.sh" "$1"; }
REPO="$TMP_ROOT/checkouts/repo"
LANE="$TMP_ROOT/checkouts/lane"
PLAIN="$TMP_ROOT/checkouts/plain"
PACKAGE="$TMP_ROOT/checkouts/package/skills/agent-runtime/runtime"
CLONE="$TMP_ROOT/lane host/clone/.agents/skills/agent-runtime/runtime"
BUILDING="$TMP_ROOT/building/.agents/skills/agent-runtime/runtime"
mkdir -p "$REPO"
git -C "$REPO" init -q
git -C "$REPO" config gc.auto 0
git -C "$REPO" config maintenance.auto false
runtime_copy "$REPO/.agents/skills/agent-runtime/runtime" repo
git -C "$REPO" add -A
git -C "$REPO" -c user.name=fixture -c user.email=fixture@example.invalid commit -q -m fixture
git -C "$REPO" worktree add -q -b lane "$LANE"
printf '// lane\n' >>"$LANE/.agents/skills/agent-runtime/runtime/src/lib.rs"
# A copy delivery: the tool's own directory holds a copy, not a link.
runtime_copy "$REPO/.claude/skills/agent-runtime/runtime" copy
runtime_copy "$PLAIN/skills/agent-runtime/runtime" plain
mkdir -p "$PACKAGE"
cp -p "$PKG/runtime/Cargo.toml" "$PKG/runtime/Cargo.lock" "$PACKAGE/"
cp -R "$PKG/runtime/src" "$PACKAGE/src"
runtime_copy "$HOME/.agents/skills/agent-runtime/runtime" home
runtime_copy "$HOME/.pi/agent/skills/agent-runtime/runtime" pi
runtime_copy "$CLONE" clone
runtime_copy "$BUILDING" building
printf '[{"folder":"%s","state":"ok","worktree":null},{"folder":"%s","state":"ok","worktree":null},{"folder":"%s","state":"ok","worktree":null},{"folder":"%s","state":"folder-not-found","worktree":null}]\n' \
  "$REPO" "$PLAIN" "$TMP_ROOT/checkouts/package" "$TMP_ROOT/gone" >"$FAKE_KENDEX_REGISTRY"
assert_eq "$(key_at "$PACKAGE")" "$KEY" 'premise: the registered copy of the package resolves to its key'
run "$PC" "$SETUP" --runtime "$REPO/.agents/skills/agent-runtime/runtime"
assert_eq "$RC" 0 'prune: setup builds a checkout key that still has a user' "$TMP_ROOT/err"
REPO_KEY="$(key_of "$OUT")"
: >"$PB/$REPO_KEY.log"
run "$PC" "$SETUP" --runtime "$PLAIN/skills/agent-runtime/runtime"
assert_eq "$RC" 0 'prune: setup builds a key before its checkout changes' "$TMP_ROOT/err"
UNUSED="$(key_of "$OUT")"
: >"$PB/$UNUSED.log"
: >"$PB/$UNUSED.told-0-build-failed"
printf '// plain checkout moves to another key\n' >>"$PLAIN/skills/agent-runtime/runtime/src/lib.rs"
LANE_KEY="$(key_at "$LANE/.agents/skills/agent-runtime/runtime")"
COPY_KEY="$(key_at "$REPO/.claude/skills/agent-runtime/runtime")"
PLAIN_KEY="$(key_at "$PLAIN/skills/agent-runtime/runtime")"
HOME_KEY="$(key_at "$HOME/.agents/skills/agent-runtime/runtime")"
PI_KEY="$(key_at "$HOME/.pi/agent/skills/agent-runtime/runtime")"
CLONE_KEY="$(key_at "$CLONE")"
BUILDING_KEY="$(key_at "$BUILDING")"
CHECKOUT_KEYS="$REPO_KEY $LANE_KEY $COPY_KEY $PLAIN_KEY $HOME_KEY $PI_KEY $BUILDING_KEY"
# shellcheck disable=SC2086 # the keys, one word each
assert_eq "$(printf '%s\n' "$KEY" $CHECKOUT_KEYS "$CLONE_KEY" | grep -c -E '^[0-9a-f]{64}$' | tr -d ' ')|$(printf '%s\n' "$KEY" $CHECKOUT_KEYS "$CLONE_KEY" | sort -u | wc -l | tr -d ' ')" '9|9' 'premise: each checkout resolves to a key of its own'
for checkout_key in $CHECKOUT_KEYS; do
  case "$checkout_key" in
    "$BUILDING_KEY" | "$REPO_KEY") ;;
    *) built "$checkout_key" ;;
  esac
done
# A finished build whose dep-info names no source proves no builder.
UNRECORDED="$(hex 3)"
built "$UNRECORDED"
: >"$PB/$UNRECORDED/release/agent-runtime.d"
FAILED="$(hex 1)"
mkdir -p "$PB/$FAILED"
printf 'build-failed\n' >"$PB/$FAILED.failed"
: >"$PB/$FAILED.log"
# A failed detached build that a setup without --detach is building again:
# no claim, a .failed record, and a cargo naming the runtime's manifest.
mkdir -p "$PB/$BUILDING_KEY"
printf 'build-failed\n' >"$PB/$BUILDING_KEY.failed"
bash -c 'exec -a "cargo build --release --locked --manifest-path $1/Cargo.toml" sleep 30' _ "$BUILDING" &
cargo_pid=$!
until_args "$cargo_pid" "cargo build --release --locked --manifest-path $BUILDING/Cargo.toml" ||
  fail 'premise: the running cargo shows its manifest path'
STALE="$(hex 2)"
built "$STALE"
ln -s '1 1200' "$PB/$STALE.lock"
LOCKED="$(hex b)"
built "$LOCKED"
sleep 30 &
holder=$!
ln -s "$(date +%s) 1200 $holder" "$PB/$LOCKED.lock"
# A legacy builder can take the public claim after the private owner dies.
ln -s '1 1200' "$PB/$LOCKED/.owner"
RUNNING="$(hex c)"
built "$RUNNING"
# A placed program runs with its path as argv[0], as the wrapper's exec
# leaves it.
bash -c 'exec -a "$1" sleep 30' _ "$PC/bin/agent-runtime-$RUNNING" &
runner=$!
until_args "$runner" "$PC/bin/agent-runtime-$RUNNING" || fail 'premise: the running program shows its path as argv[0]'
# Installed from elsewhere on a host with no cargo: a binary, and only the
# .log and .told-* its detached setup leaves under build/.
FLEET="$(hex d)"
placed "$FLEET"
printf 'agent-runtime-setup: cargo-missing key=%s\n' "$FLEET" >"$PB/$FLEET.log"
: >"$PB/$FLEET.told-0123-cargo-missing"
FLIGHT="$(hex e)"
mkdir -p "$PB/$FLIGHT/release"

# A narrow COLUMNS, as a terminal or harness exports it, ends a cut ps line
# well inside the running program's key.
COLUMNS=40 run "$PC" "$SETUP" --runtime "$PACKAGE"
assert_eq "$RC|$OUT|$ERR" "0|agent-runtime-setup: key=$KEY binary=$PC/bin/agent-runtime-$KEY|" 'prune: the build passes with its one line and no diagnostic'
expected_bin=""
for k in "$KEY" $CHECKOUT_KEYS "$UNRECORDED" "$LOCKED" "$RUNNING" "$FLEET"; do
  [ "$k" = "$BUILDING_KEY" ] || expected_bin="$expected_bin
agent-runtime-$k"
done
assert_eq "$(ls -A "$PC/bin" | sort)" "$(printf '%s\n' "$expected_bin" | sed '/^$/d' | sort)" 'prune: bin/ keeps the built, checkout, unrecorded, claimed, running and installed keys alone'
expected_build="$KEY
$BUILDING_KEY
$BUILDING_KEY.failed
$FLIGHT
$FLEET.log
$FLEET.told-0123-cargo-missing
$LOCKED
$LOCKED.log
$LOCKED.lock
$RUNNING
$RUNNING.log
$UNRECORDED
$UNRECORDED.log"
for k in $CHECKOUT_KEYS; do
  [ "$k" = "$BUILDING_KEY" ] || expected_build="$expected_build
$k
$k.log"
done
assert_eq "$(ls -A "$PB" | sort)" "$(printf '%s\n' "$expected_build" | sort)" 'prune: build/ loses the unused, failed and lost-claim keys whole, the builds in flight kept'
kill "$holder" "$runner" "$cargo_pid" 2>/dev/null || :
wait "$holder" "$runner" "$cargo_pid" 2>/dev/null || :

# A key built from a checkout that stands outside every recorded one, as a
# hosted lane's clone does, shows the host holds checkouts its record misses:
# another clone can share a key the dep-info names for this one alone, so
# nothing goes, not even a key no checkout holds.
PC="$TMP_ROOT/cache-prune-clone"
PB="$PC/build/agent-runtime"
mkdir -p "$PB" "$PC/bin"
run "$PC" "$SETUP" --runtime "$CLONE"
assert_eq "$RC|$(key_of "$OUT")" "0|$CLONE_KEY" 'prune: setup builds an unrecorded checkout key' "$TMP_ROOT/err"
: >"$PB/$CLONE_KEY.log"
built "$UNUSED"
run "$PC" "$SETUP" --runtime "$PACKAGE"
assert_eq "$RC|$OUT|$ERR" "0|agent-runtime-setup: key=$KEY binary=$PC/bin/agent-runtime-$KEY|agent-runtime-setup: prune-skipped cause=checkout-unrecorded runtime=$CLONE" 'prune: a binary built in an unrecorded checkout passes the build and names the skip'
assert_eq "$(ls -A "$PC/bin" | sort | tr '\n' ' ')|$(ls -A "$PB" | sort | tr '\n' ' ')" "$(printf '%s\n' "agent-runtime-$KEY" "agent-runtime-$CLONE_KEY" "agent-runtime-$UNUSED" | sort | tr '\n' ' ')|$(printf '%s\n' "$KEY" "$CLONE_KEY" "$CLONE_KEY.log" "$UNUSED" "$UNUSED.log" | sort | tr '\n' ' ')" 'prune: a binary built in an unrecorded checkout removes nothing'

# A build from a checkout no record names, as a hosted lane's clone builds,
# shows the same: nothing goes.
PC="$TMP_ROOT/cache-prune-unrecorded"
PB="$PC/build/agent-runtime"
mkdir -p "$PB" "$PC/bin"
built "$UNUSED"
run "$PC" "$SETUP"
assert_eq "$RC|$OUT|$ERR" "0|agent-runtime-setup: key=$KEY binary=$PC/bin/agent-runtime-$KEY|agent-runtime-setup: prune-skipped cause=checkout-unrecorded runtime=$PKG/runtime" 'prune: a build from an unrecorded checkout passes and names the skip'
assert_eq "$(ls -A "$PC/bin" | sort | tr '\n' ' ')|$(ls -A "$PB" | sort | tr '\n' ' ')" "$(printf '%s\n' "agent-runtime-$KEY" "agent-runtime-$UNUSED" | sort | tr '\n' ' ')|$(printf '%s\n' "$KEY" "$UNUSED" "$UNUSED.log" | sort | tr '\n' ' ')" 'prune: a build from an unrecorded checkout removes nothing'

# A project list that does not read proves nothing unused: nothing goes.
PC="$TMP_ROOT/cache-prune-unread"
PB="$PC/build/agent-runtime"
mkdir -p "$PB" "$PC/bin"
built "$UNUSED"
FAKE_KENDEX_EXIT=1 run "$PC" "$SETUP"
assert_eq "$RC|$OUT|$ERR" "0|agent-runtime-setup: key=$KEY binary=$PC/bin/agent-runtime-$KEY|agent-runtime-setup: prune-skipped cause=projects-unread" 'prune: an unread project list passes the build and names the skip'
assert_eq "$(ls -A "$PC/bin" | sort | tr '\n' ' ')|$(ls -A "$PB" | sort | tr '\n' ' ')" "$(printf '%s\n' "agent-runtime-$KEY" "agent-runtime-$UNUSED" | sort | tr '\n' ' ')|$(printf '%s\n' "$KEY" "$UNUSED" "$UNUSED.log" | sort | tr '\n' ' ')" 'prune: an unread project list removes nothing'
printf '[]\n' >"$FAKE_KENDEX_REGISTRY"

# --- --detach: the build a caller that must answer starts beside itself ----
# A turn end on a computer whose runtime is unbuilt (a pull, a cleared
# cache, an edited runtime) starts the build here and answers at once. The
# rows hold a build in flight with the cargo hold, and wait on files with a
# bound, ten seconds each.
until_there() { # PATH
  local n=0
  while [ ! -e "$1" ]; do
    n=$((n + 1))
    [ "$n" -lt 100 ] || return 1
    sleep 0.1
  done
}
MAIL="$TMP_ROOT/mailbox"
mkdir -p "$MAIL"
HOLD="$TMP_ROOT/hold"
building_line() { printf 'agent-runtime-setup: runtime-building key=%s log=%s/build/agent-runtime/%s.log' "$KEY" "$1" "$KEY"; }
unbuilt_line() { printf 'agent-runtime-setup: runtime-unbuilt cause=%s key=%s log=%s/build/agent-runtime/%s.log' "$2" "$KEY" "$1" "$KEY"; }

# Bash prints its own job-control lines while it starts a job: on macOS a
# forked child whose setpgid is refused, anywhere a fork that fails. These
# rows plant both in each place that starts a build under `set -m`. The plant
# is a DEBUG trap, since a `set` function would take `set --` from its caller.
JOB_NOTE="$TMP_ROOT/job-note.bash"
cat >"$JOB_NOTE" <<'PLANT'
set -T
trap 'case "$BASH_COMMAND" in
  "set -m" | "set +m") echo "child setpgid (1 to 1): Operation not permitted" >&2 ;;
esac' DEBUG
PLANT
# Bash 5 retries a refused fork for fifteen seconds, so these two callers run
# beside the rows below and are read after them.
FORK_DENIED="$TMP_ROOT/fork-denied.bash"
cat >"$FORK_DENIED" <<'PLANT'
set -T
trap 'case "$BASH_COMMAND" in "set -m") trap - DEBUG; ulimit -Su 1 ;; esac' DEBUG
PLANT
fork_denied_start() {
  BASH_ENV="$FORK_DENIED" AGENT_RUNTIME_CACHE="$TMP_ROOT/cache-fork-setup" \
    "$SETUP" --detach >"$TMP_ROOT/fork-setup.out" 2>"$TMP_ROOT/fork-setup.err" &
  FORK_SETUP_PID=$!
  BASH_ENV="$FORK_DENIED" AGENT_RUNTIME_CACHE="$TMP_ROOT/cache-fork-wrapper" \
    "$WRAPPER" version >"$TMP_ROOT/fork-wrapper.out" 2>"$TMP_ROOT/fork-wrapper.err" &
  FORK_WRAPPER_PID=$!
}
fork_denied_told() {
  local log="$TMP_ROOT/cache-fork-setup/build/agent-runtime/$KEY.log" status=0
  # Setup's cleanup forks too, so the shell can end with its own status.
  if wait "$FORK_SETUP_PID"; then fail 'job start: setup whose build cannot fork fails'; fi
  assert_eq "$(cat "$TMP_ROOT/fork-setup.out")|$(sed -n 1p "$TMP_ROOT/fork-setup.err")" \
    "|agent-runtime-setup: build-start-failed key=$KEY operation=fork log=$log" \
    'job start: setup whose build cannot fork tells its caller first' "$TMP_ROOT/fork-setup.err"
  assert_contains "$(cat "$log")" 'fork: ' "job start: the named log holds the shell's own words"
  wait "$FORK_WRAPPER_PID" || status=$?
  assert_eq "$status|$(cat "$TMP_ROOT/fork-wrapper.out")|$(cat "$TMP_ROOT/fork-wrapper.err")" \
    "69||$(printf '%s\n' "agent-runtime: setup-building key=$KEY run=$SETUP" \
      "agent-runtime: setup-start-failed key=$KEY operation=fork run=$SETUP")" \
    'job start: a wrapper whose build cannot fork tells its caller last and exits 69'
}
job_start() {
  local cache="$TMP_ROOT/cache-job-setup" hold="$TMP_ROOT/job-hold" tools="$TMP_ROOT/no-gh-bin"
  local pid group caller status=0
  : >"$hold"
  RC=0
  # The substitution ends once no process holds either of its caller's streams.
  OUT="$(BASH_ENV="$JOB_NOTE" FAKE_CARGO_HOLD="$hold" AGENT_RUNTIME_CACHE="$cache" "$SETUP" --detach 2>&1)" || RC=$?
  assert_eq "$RC|$OUT" "0|$(building_line "$cache")" "job start: setup keeps the shell's job-control lines from its caller"
  until_there "$hold.pid" || fail 'job start: the detached build reached cargo'
  read -r pid group <"$hold.pid"
  if kill -0 "$pid" 2>/dev/null; then
    pass "job start: the detached build holds neither of its caller's output streams"
  else
    fail "job start: the detached build holds neither of its caller's output streams"
  fi
  kill -HUP -- "-$group" || fail 'job start: the detached build takes the hangup'
  rm -- "${hold:?}"
  until_gone "$cache/build/agent-runtime/$KEY.lock" || fail 'job start: the hung-up build released its claim'
  if [ -x "$cache/bin/agent-runtime-$KEY" ]; then
    pass 'job start: a detached build ignores a hangup'
  else
    fail 'job start: a detached build ignores a hangup'
  fi

  # No published build can stand in for the held one.
  mkdir -- "$tools"
  printf '#!/bin/sh\nexit 1\n' >"$tools/gh"
  chmod -- 755 "$tools/gh"
  rm -- "${hold:?}.pid"
  : >"$hold"
  PATH="$tools:$PATH" BASH_ENV="$JOB_NOTE" FAKE_CARGO_HOLD="$hold" AGENT_RUNTIME_CACHE="$TMP_ROOT/cache-job-wrapper" \
    "$WRAPPER" version >"$TMP_ROOT/out" 2>"$TMP_ROOT/err" &
  caller=$!
  until_there "$hold.pid" || fail "job start: the wrapper's build reached cargo"
  read -r pid group <"$hold.pid"
  kill -HUP -- "-$group" || fail "job start: the wrapper's build takes the hangup"
  rm -- "${hold:?}"
  wait "$caller" || status=$?
  assert_eq "$status|$(cat "$TMP_ROOT/out")" '0|fake-binary argv=version' \
    "job start: the wrapper's build ignores a hangup and the wrapper answers" "$TMP_ROOT/err"
  assert_not_contains "$(cat "$TMP_ROOT/err")" 'child setpgid' \
    "job start: the wrapper keeps the shell's job-control lines from its caller"
}
if [ "$(id -u)" -ne 0 ]; then
  fork_denied_start
else
  echo 'note: running as root, so no process limit binds; the refused-fork rows did not run'
fi
job_start
if [ "${1:-}" = job-start ]; then
  [ -z "${FORK_SETUP_PID:-}" ] || fork_denied_told
  exit "$((FAIL != 0))"
fi

# One build per key: the caller holding a mailbox is held while the build it
# started runs, returns while it runs (a harness reads its hook's output to
# its end), and a second caller starts nothing. The build is outside the
# caller's process group, so a signal to the hook's group misses it.
DC="$TMP_ROOT/cache-detach"
: >"$HOLD"
before="$(calls)"
RC=0
OUT="$(FAKE_CARGO_HOLD="$HOLD" AGENT_RUNTIME_CACHE="$DC" "$SETUP" --detach --hold "$MAIL" 2>"$TMP_ROOT/err")" || RC=$?
assert_eq "$RC|$OUT" "3|$(building_line "$DC")" 'detach: a caller holding a mailbox is held while the build it started runs' "$TMP_ROOT/err"
until_there "$HOLD.pid" || fail 'detach: the build reached cargo'
read -r cargo_pid cargo_group <"$HOLD.pid"
if kill -0 "$cargo_pid" 2>/dev/null; then pass 'detach: the caller returned while its build runs'; else fail 'detach: the caller returned while its build runs'; fi
own_group="$(ps -o pgid= -p "$$" | tr -d ' ')"
if [ "$cargo_group" != "$own_group" ]; then pass "detach: the build runs outside the caller's process group"; else fail "detach: the build runs outside the caller's process group" "$cargo_group"; fi
FAKE_CARGO_HOLD="$HOLD" run "$DC" "$SETUP" --detach --hold "$MAIL"
assert_eq "$RC|$OUT" "3|$(building_line "$DC")" 'detach: a second caller is held while the build runs'
# The first build stays held while a second, were one started, keys the
# sources and reaches cargo: three seconds, ten times what that takes.
n=0
while [ "$(calls)" -lt "$((before + 2))" ] && [ "$n" -lt 30 ]; do
  n=$((n + 1))
  sleep 0.1
done
assert_eq "$(calls)" "$((before + 1))" 'detach: a second caller while a build runs starts no second build'
rm -f "$HOLD"
until_gone "$DC/build/agent-runtime/$KEY.lock" || fail 'detach: the build released its claim'
run "$DC" "$SETUP" --detach --hold "$MAIL"
assert_eq "$RC|$OUT" "0|agent-runtime-setup: key=$KEY binary=$DC/bin/agent-runtime-$KEY" 'detach: a built key passes with the success line'
assert_eq "$(calls)" "$((before + 1))" 'detach: a built key starts nothing'

# A root with no mailbox passes silently, and a caller naming no hold (the
# row, usage and compact arms) passes with the line; both start the build.
DC="$TMP_ROOT/cache-quiet"
before="$(calls)"
run "$DC" "$SETUP" --detach --hold "$TMP_ROOT/no-mailbox"
assert_eq "$RC|$OUT|$(cat "$TMP_ROOT/err")" '0||' 'detach: a root with no mailbox passes silently'
until_gone "$DC/build/agent-runtime/$KEY.lock" || fail 'detach: the quiet build ended'
assert_eq "$(calls)" "$((before + 1))" 'detach: a root with no mailbox still starts the build'
DC="$TMP_ROOT/cache-record"
TRIM_HOLD="$TMP_ROOT/trim-hold"
: >"$TRIM_HOLD"
trim_start="$(date +%s)"
SETUP_TRIM_HOLD="$TRIM_HOLD" run "$DC" "$SETUP" --detach --cap 4
assert_eq "$RC|$OUT" "0|$(building_line "$DC")" 'detach: a caller with no hold passes with the building line'
await_marker "$TRIM_HOLD.ready" || fail 'detach: the placed build reaches the trim barrier'
# Cross the real preparation deadline while the successful worker is in trim.
while [ "$(($(date +%s) - trim_start))" -le 5 ]; do sleep 0.1; done
if [ -L "$DC/build/agent-runtime/$KEY.lock" ]; then
  pass 'detach: the claim survives the preparation deadline during trim'
else
  fail 'detach: the claim survives the preparation deadline during trim'
fi
rm -- "$TRIM_HOLD"
until_gone "$DC/build/agent-runtime/$KEY.lock" || fail 'detach: the record build ended'
if [ -x "$DC/bin/agent-runtime-$KEY" ]; then pass 'detach: a caller with no hold still builds'; else fail 'detach: a caller with no hold still builds'; fi
assert_eq "$(build_tree "$DC/build/agent-runtime/$KEY")" "$(printf './release\n./release/agent-runtime.d\n')" \
  'detach: successful setup retains only dep-info after the preparation deadline'

# A mutable checkout may change after setup selects a key, even while Cargo
# is running. The completed executable must stay unpublished for that key.
source_drift

if [ "$(id -u)" -ne 0 ]; then
  DC="$TMP_ROOT/cache-start-read-only-log"
  CLAIM="$DC/build/agent-runtime/$KEY"
  mkdir -p "${CLAIM%/*}"
  printf 'prior diagnostic\n' >"$CLAIM.log"
  chmod 444 "$CLAIM.log"
  for builder_path in "$PATH" "$NOCARGO"; do
    PATH="$builder_path" run "$DC" "$SETUP" --detach
    assert_eq "$RC|$OUT" '1|' 'detach: a read-only log refuses before announcing a build'
    assert_contains "$ERR" "agent-runtime-setup: cache-unwritable path=$CLAIM.log" \
      'detach: the refusal identifies the read-only log'
    if [ -L "$CLAIM.lock" ] || [ -L "$CLAIM/.owner" ]; then
      fail 'detach: log refusal releases both claim records'
    else
      pass 'detach: log refusal releases both claim records'
    fi
  done

  DC="$TMP_ROOT/cache-start-staging-denied"
  CLAIM="$DC/build/agent-runtime/$KEY"
  mkdir -p "$DC/bin"
  chmod 500 "$DC/bin"
  run "$DC" "$SETUP" --detach
  chmod 700 "$DC/bin"
  assert_eq "$RC|$OUT" '1|' 'detach: denied staging refuses before announcing a build'
  assert_contains "$ERR" "agent-runtime-setup: place-failed path=$DC/bin" \
    'detach: the refusal identifies the staging directory'
  if [ -L "$CLAIM.lock" ] || [ -L "$CLAIM/.owner" ]; then
    fail 'detach: staging refusal releases both claim records'
  else
    pass 'detach: staging refusal releases both claim records'
  fi
fi

DC="$TMP_ROOT/cache-start-handoff-denied"
CLAIM="$DC/build/agent-runtime/$KEY"
SETUP_DENY_HANDOFF=1 run "$DC" "$SETUP" --detach
assert_eq "$RC|$OUT" '1|' 'detach: an owner replacement failure refuses before announcing a build'
assert_contains "$ERR" "agent-runtime-setup: cache-unwritable path=$CLAIM/.owner operation=mv" \
  'detach: a failed handoff identifies the owner replacement'
if [ -L "$CLAIM.lock" ] || [ -L "$CLAIM/.owner" ] || [ -f "$CLAIM.failed" ]; then
  fail 'detach: a synchronous handoff refusal releases both claims and records no new failure'
else
  pass 'detach: a synchronous handoff refusal releases both claims and records no new failure'
fi

DC="$TMP_ROOT/cache-start-fetch-only-handoff-denied"
CLAIM="$DC/build/agent-runtime/$KEY"
mkdir -p "${CLAIM%/*}"
printf 'build-failed\n' >"$CLAIM.failed"
printf 'previous Cargo error\n\n' >"$CLAIM.log"
cp "$CLAIM.failed" "$TMP_ROOT/prior.failed"
cp "$CLAIM.log" "$TMP_ROOT/prior.log"
PATH="$NOCARGO" SETUP_DENY_CLAIM_LINK=1 run "$DC" "$SETUP" --detach --fetch --retry-build
assert_eq "$RC|$OUT" '1|' 'detach: a fetch-only staging failure refuses before announcing a build'
assert_contains "$ERR" "agent-runtime-setup: cache-unwritable path=$CLAIM.lock.update/claim operation=ln" \
  'detach: a fetch-only handoff refusal identifies the failed staging link'
PATH="$NOCARGO" SETUP_DENY_CLAIM_LINK=1 run "$DC" bash -euc '
  . "$1"
  agent_runtime_wait_read "$2" "$3" "$4" agent-runtime
' -- "$PKG/scripts/lib/key.sh" "$DC/bin/agent-runtime-$KEY" "$SETUP" "$PKG/runtime"
assert_eq "$RC|$OUT" '69|' 'exact-key reader reports the refused fetch-only handoff'
assert_contains "$ERR" "setup detail: agent-runtime-setup: cache-unwritable path=$CLAIM.lock.update/claim operation=ln" \
  'exact-key reader relays the new startup error'
SETUP_DENY_CLAIM_LINK=1 run "$DC" "$SETUP" --detach --fetch --retry-build
assert_eq "$RC|$OUT" '1|' 'detach: a Cargo-enabled retry refuses before announcing a build'
assert_contains "$ERR" "agent-runtime-setup: cache-unwritable path=$CLAIM.lock.update/claim operation=ln" \
  'detach: a Cargo-enabled retry identifies the failed claim link'
if cmp -s "$CLAIM.failed" "$TMP_ROOT/prior.failed" && cmp -s "$CLAIM.log" "$TMP_ROOT/prior.log" &&
  [ ! -L "$CLAIM.lock" ] && [ ! -L "$CLAIM/.owner" ]; then
  pass 'detach: refused retries preserve both previous records and release both claims'
else
  fail 'detach: refused retries preserve both previous records and release both claims'
fi

# A failed build holds a mailbox once per root and cause, then passes; it is
# never started again by --detach, and a setup without it clears the record.
FAILED_TREE="$(printf '%s\n' ./.rustc_info.json ./release ./release/.fingerprint ./release/.fingerprint/mark \
  ./release/build ./release/build/output ./release/deps ./release/deps/object.rlib \
  ./release/incremental ./release/incremental/mark)"
DC="$TMP_ROOT/cache-failed-detach"
before="$(calls)"
FAKE_CARGO_EXIT=1 run "$DC" "$SETUP" --detach --hold "$MAIL"
assert_eq "$RC|$OUT" "3|$(building_line "$DC")" 'detach: the failing build is held while it runs'
until_gone "$DC/build/agent-runtime/$KEY.lock" || fail 'detach: the failed build released its claim'
assert_eq "$(build_tree "$DC/build/agent-runtime/$KEY/.cargo")" "$FAILED_TREE" 'detach: failure keeps the entire Cargo target'
assert_eq "$(cat "$DC/build/agent-runtime/$KEY.failed")" build-failed 'detach: failure keeps its recorded cause'
FAKE_CARGO_EXIT=1 run "$DC" "$SETUP" --detach --hold "$MAIL"
assert_eq "$RC|$OUT" "3|$(unbuilt_line "$DC" build-failed)" 'detach: a failed build holds a mailbox once with its cause'
FAKE_CARGO_EXIT=1 run "$DC" "$SETUP" --detach --hold "$MAIL"
assert_eq "$RC|$OUT" "0|$(unbuilt_line "$DC" build-failed)" 'detach: the next caller of a failed build passes'
assert_eq "$(calls)" "$((before + 1))" 'detach: a failed build is not started again'
assert_contains "$(cat "$DC/build/agent-runtime/$KEY.log")" "agent-runtime-setup: build-failed status=1 key=$KEY" "detach: the log holds the build's own refusal"
mkdir -p "$TMP_ROOT/other-mailbox"
run "$DC" "$SETUP" --detach --hold "$TMP_ROOT/other-mailbox"
assert_eq "$RC" 3 'detach: another root is held once for the same failure'
run "$DC" "$SETUP"
assert_eq "$RC" 0 'detach: a setup without --detach builds the failed key' "$TMP_ROOT/err"
assert_eq "$(ls -A "$DC/build/agent-runtime" | grep -c '\.failed$' || :)" 0 'detach: successful retry clears the failure'
assert_eq "$(ls -A "$DC/build/agent-runtime" | grep -c '\.told-')" 2 'detach: successful retry keeps the failure notices'
assert_contains "$(cat "$DC/build/agent-runtime/$KEY.log")" "agent-runtime-setup: build-failed status=1 key=$KEY" \
  'detach: successful foreground retry keeps the prior build log'

# A build past its cap is ended, its group with it, and read as unbuilt. The
# cap is four seconds: the clock is whole seconds, and the build keys the
# sources before it reaches cargo, which must be running when the cap ends it.
DC="$TMP_ROOT/cache-capped"
: >"$HOLD"
rm -f "$HOLD.pid"
FAKE_CARGO_HOLD="$HOLD" run "$DC" "$SETUP" --detach --cap 4 --hold "$MAIL"
assert_eq "$RC" 3 'detach: a capped build is held while it runs'
until_there "$HOLD.pid" || fail 'detach: the capped build reached cargo'
until_gone "$DC/build/agent-runtime/$KEY.lock" || fail 'detach: the capped build released its claim'
assert_eq "$(build_tree "$DC/build/agent-runtime/$KEY/.cargo")" "$FAILED_TREE" 'detach: the cap keeps the entire Cargo target'
assert_eq "$(cat "$DC/build/agent-runtime/$KEY.failed")" build-capped 'detach: the cap keeps its recorded cause'
if [ -f "$DC/build/agent-runtime/$KEY.log" ]; then pass 'detach: the cap keeps the build log'; else fail 'detach: the cap keeps the build log'; fi
read -r cargo_pid cargo_group <"$HOLD.pid"
n=0
while kill -0 "$cargo_pid" 2>/dev/null && [ "$n" -lt 20 ]; do n=$((n + 1)); sleep 0.1; done
if kill -0 "$cargo_pid" 2>/dev/null; then fail 'detach: the cap ends the build with its group'; else pass 'detach: the cap ends the build with its group'; fi
rm -f "$HOLD"
run "$DC" "$SETUP" --detach --hold "$MAIL"
assert_eq "$RC|$OUT" "3|$(unbuilt_line "$DC" build-capped)" 'detach: a capped build holds a mailbox once'

# A claim past its cap is read as unbuilt while its process still lives, and
# a claim whose build is gone with no record was lost.
DC="$TMP_ROOT/cache-claims"
mkdir -p "$DC/build/agent-runtime"
sleep 30 &
live=$!
ln -s "1 5 $live" "$DC/build/agent-runtime/$KEY.lock"
before="$(calls)"
run "$DC" "$SETUP" --detach --hold "$MAIL"
assert_eq "$RC|$OUT" "3|$(unbuilt_line "$DC" build-capped)" 'detach: a claim past its cap reads unbuilt while its process lives'
run "$DC" bounded_setup "$SETUP"
assert_eq "$RC" 1 'foreground: a claim with a live PID past its cap refuses without hanging'
assert_contains "$ERR" "agent-runtime-setup: build-capped key=$KEY" 'foreground: an expired live claim reports its cap'
assert_eq "$(readlink -- "$DC/build/agent-runtime/$KEY.lock")" "1 5 $live" 'foreground: an expired live claim remains owned'
kill "$live"
wait "$live" 2>/dev/null || :
run "$DC" "$SETUP" --detach --hold "$MAIL"
assert_eq "$RC|$OUT" "3|$(unbuilt_line "$DC" build-lost)" 'detach: a claim whose process is gone with no record is lost'
assert_eq "$(calls)|$(cat "$DC/build/agent-runtime/$KEY.failed")" "$before|build-lost" 'detach: a lost build is recorded and not started again'
if [ -L "$DC/build/agent-runtime/$KEY.lock" ]; then fail 'detach: the lost claim is removed'; else pass 'detach: the lost claim is removed'; fi
DC="$TMP_ROOT/cache-untaken"
mkdir -p "$DC/build/agent-runtime"
ln -s "1 1200" "$DC/build/agent-runtime/$KEY.lock"
run "$DC" "$SETUP" --detach --hold "$MAIL"
assert_eq "$RC|$OUT" "3|$(unbuilt_line "$DC" build-lost)" 'detach: a claim no build took within its grace is lost'

# No cargo: the caller is told once, nothing is recorded, and a later cargo
# builds, on the PATH without cargo the wrapper rows use.
DC="$TMP_ROOT/cache-no-cargo"
RC=0
OUT="$(PATH="$NOCARGO" AGENT_RUNTIME_CACHE="$DC" "$SETUP" --detach --hold "$MAIL" 2>"$TMP_ROOT/err")" || RC=$?
assert_eq "$RC|$OUT" "3|$(unbuilt_line "$DC" cargo-missing)" 'detach: a computer with no cargo holds a mailbox once' "$TMP_ROOT/err"
RC=0
OUT="$(PATH="$NOCARGO" AGENT_RUNTIME_CACHE="$DC" "$SETUP" --detach --hold "$MAIL" 2>"$TMP_ROOT/err")" || RC=$?
assert_eq "$RC" 0 'detach: the next caller with no cargo passes'
run "$DC" "$SETUP" --detach --hold "$MAIL"
assert_eq "$RC|$OUT" "3|$(building_line "$DC")" 'detach: once cargo is there the build starts'
until_gone "$DC/build/agent-runtime/$KEY.lock" || fail 'detach: the late build ended'

# --hold and --cap belong to --detach; a cap is a positive whole number.
run "$TMP_ROOT/cache-usage" "$SETUP" --hold "$MAIL"
assert_eq "$RC|$ERR" '1|agent-runtime-setup: usage argument=--hold|--cap wanted=--detach' '--hold without --detach is refused'
run "$TMP_ROOT/cache-usage" "$SETUP" --detach --cap 0
assert_eq "$RC|$ERR" '1|agent-runtime-setup: usage argument=--cap wanted=SECONDS got=0' 'a cap of zero is refused'

[ -z "${FORK_SETUP_PID:-}" ] || fork_denied_told

printf '\n%s passed, %s failed\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
