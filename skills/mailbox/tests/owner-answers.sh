#!/usr/bin/env bash
# Surface: Linear owner reply aliases and restartable import.
# Inputs: skills/mailbox/scripts/**, skills/mailbox/tests/lib/owner-tracker.py,
# skills/orch/tests/lib/assertions.sh.
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
ROOT="$(cd -- "${BASH_SOURCE[0]%/*}/../../.." && pwd -P)"
mkdir -p "$ROOT/tmp"
# shellcheck source=../../orch/tests/lib/assertions.sh
source "$ROOT/skills/orch/tests/lib/assertions.sh"
rc=0
python3 "$ROOT/skills/mailbox/tests/lib/owner-tracker.py" answers "$ROOT" "$BASH" || rc=$?
assert_eq "$rc" 0 "owner reply import and recovery"
printf '\npass: %s   fail: %s\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
