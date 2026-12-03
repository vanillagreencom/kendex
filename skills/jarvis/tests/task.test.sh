#!/usr/bin/env bash
# Linux only (tools/macos-test-contracts.json): no Jarvis computer runs macOS.
# Surface: task launch, completion and cleanup in the managed session.
# Inputs: skills/jarvis/scripts/, skills/jarvis/tests/task_test.py,
# skills/orch/scripts/, skills/orch/tests/lib/lane-host-ssh-tests.py, skills/mailbox/scripts/,
# skills/orch/tests/fixtures/tier-model/, skills/orch/tests/fixtures/oversee-watch/,
# skills/jarvis/tests/fixtures/, skills/orch/runtime/, skills/agent-runtime/scripts/,
# skills/agent-runtime/runtime/.
set -euo pipefail
ROOT="$(cd -- "${BASH_SOURCE[0]%/*}/../../.." && pwd -P)"
export JARVIS_TEST_BASH="$BASH"
if [ "${WORKER_NAMESPACE_EVIDENCE_SUITE:-}" = skills/jarvis/tests/task.test.sh ]; then
  set -- --verbose "$@"
fi
exec python3 -B "$ROOT/skills/jarvis/tests/task_test.py" "$@"
