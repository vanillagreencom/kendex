#!/usr/bin/env bash
# The mkdir fallback: the message it writes for a held lock and the elapsed
# wait limit, and the signal disposition it must never leave a held mutex in.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
# shellcheck source=../../orch/tests/lib/git-env.sh
source "$ROOT/skills/orch/tests/lib/git-env.sh"
# shellcheck source=../../orch/tests/lib/lanes-fixture.sh
source "$ROOT/skills/orch/tests/lib/lanes-fixture.sh"
# shellcheck source=../../orch/tests/lib/assertions.sh
source "$ROOT/skills/orch/tests/lib/assertions.sh"

SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
mkdir -p "$SCRATCH/bin" "$SCRATCH/held.lock.d"
ln -s "$(command -v mkdir)" "$SCRATCH/bin/mkdir"
ln -s "$(command -v rmdir)" "$SCRATCH/bin/rmdir"
rc=0
PATH="$SCRATCH/bin" /bin/bash -c 'source "$1"; orch_take_lock 200 "$2" 0' bash \
  "$ROOT/skills/mailbox/scripts/lib/file-lock.sh" "$SCRATCH/held.lock" >"$SCRATCH/out" 2>"$SCRATCH/err" || rc=$?
assert_eq "$rc" "1" "a held lock times out" "$SCRATCH/err"
assert_eq "$(wc -c <"$SCRATCH/out" | tr -d ' ')" "0" "and prints nothing on stdout"
assert_eq "$(sed -n '1p' "$SCRATCH/err")" "file-lock: lock-timeout lock-file=$SCRATCH/held.lock wait-s=0" \
  "its first stderr line names the lock and the wait limit"

# The operator's escape hatch is a command, so it is run rather than read.
REMEDY="$(sed -n '2p' "$SCRATCH/err" | sed 's/^.*remove it: //')"
[[ -n "$REMEDY" ]] || { printf 'file-lock messages: no remedy on the second stderr line\n' >&2; exit 1; }
eval "$REMEDY"
assert_eq "$([[ -d "$SCRATCH/held.lock.d" ]] && echo held || echo released)" "released" \
  "the printed remedy removes the held mutex"

# A budgeted reader must also stop on a host with no flock. The parent
# holds the mutex for longer than the child can wait, without a timer race.
ln -s "$(command -v python3)" "$SCRATCH/bin/python3"
ln -s "$(command -v sleep)" "$SCRATCH/bin/sleep"
mkdir -- "$SCRATCH/held.lock.d"
python3 - "$ROOT/skills/mailbox/scripts/lib/file-lock.sh" "$SCRATCH/held.lock" "$SCRATCH/bin" <<'PY'
import os
import subprocess
import sys
import time

helper, lock, path = sys.argv[1:]
clock = getattr(time, "CLOCK_UPTIME_RAW", time.CLOCK_MONOTONIC)
deadline = time.clock_gettime_ns(clock) + 200_000_000
result = subprocess.run(["/bin/bash", "-c", 'source "$1"; orch_take_lock 200 "$2" 30 "$3"',
                         "bash", helper, lock, str(deadline)], env=dict(os.environ, PATH=path),
                        capture_output=True, text=True, timeout=2)
assert result.returncode == 1, result
assert result.stderr.startswith(f"file-lock: lock-timeout lock-file={lock} wait-s="), result
assert os.path.isdir(lock + ".d"), "the contender must not remove the holder's mutex"
PY

# A held mutex and the signals a ceiling sends. `renew_token` in `lanes` replaces
# these handlers while a renewal step runs, and what it puts back
# decides whether the mutex survives the ceiling: `trap -` restores the DEFAULT
# disposition, which kills the shell with no trap at all, the EXIT trap
# included. The holder is reached the way `lanes` reaches it, one command
# substitution inside another and blocked in a third, because which of those a
# shell waits in decides whether bash runs its handler.
if command -v timeout > /dev/null 2>&1; then
  NOFLOCK="$SCRATCH/path-without-flock"
  mkdir -p "$NOFLOCK"
  (
    IFS=:
    for d in $PATH; do
      [[ -d "$d" ]] || continue
      ln -s "$d"/* "$NOFLOCK"/ 2> /dev/null || true
    done
  )
  rm -f -- "$NOFLOCK/flock"
  [[ ! -x "$NOFLOCK/flock" ]]

  # RESTORE is what the holder runs after its own window, the one line under
  # test; every other byte of the two runs is identical.
  # The settled state is read through lib/lanes-fixture.sh's `settled_mutex`,
  # the one reading of a reaped lock the suites that bound a renewal share.
  # TRIES is its second argument: the held row below passes a short one, since
  # a row expecting `held` polls to the ceiling whatever the budget.
  reaped_mutex() { # NAME RESTORE [TRIES]
    local lock="$SCRATCH/$1.lock"
    cat > "$SCRATCH/$1.sh" << EOF
set -uo pipefail
. "$ROOT/skills/mailbox/scripts/lib/file-lock.sh"
renew() {
  exec 9> "$lock"
  orch_take_lock 9 "$lock" 30 || exit 1
  $2
  written=\$(sleep 30)
  printf %s "\$written"
}
measure() { local out; out=\$(renew) || return 1; printf %s "\$out"; }
record=\$(measure)
EOF
    PATH="$NOFLOCK" timeout 1 bash "$SCRATCH/$1.sh" > /dev/null 2>&1 || true
    settled_mutex "$lock.d" "${3:-}"
  }

  assert_eq "$(reaped_mutex rearmed orch_arm_lock_signals)" "released" \
    "a holder that re-arms its signal handlers releases the mutex at the ceiling"
  # The inverse, and the must-fail control for the row above it: the same
  # holder clearing the handlers instead of restoring them keeps the mutex,
  # which is the state every later renewal on that file would wait on.
  assert_eq "$(reaped_mutex cleared 'trap - INT TERM' 10)" "held" \
    "must-fail control: a holder that clears them instead keeps the mutex"
else
  printf 'file-lock messages: skip a reaped mutex, this host has no timeout to bound one with\n'
fi

echo
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
