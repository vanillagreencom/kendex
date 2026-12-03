#!/usr/bin/env bash
# Inputs: skills/agent-runtime/runtime/, skills/agent-runtime/scripts/, skills/github/scripts/,
# skills/github/tests/git-https-auth.test.sh, skills/mailbox/scripts/, skills/worktree/scripts/,
# skills/orch/scripts/lane-host-worker.
# lib/lane-host-ssh-tests.py copies or runs these from paths it builds on
# its package's parent, reads the scan cannot see.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/git-env.sh"
if [ "${WORKER_NAMESPACE_EVIDENCE_SUITE:-}" = skills/orch/tests/lane-host-ssh.sh ]; then
  set -- --verbose "$@"
fi
python3 "$(dirname "${BASH_SOURCE[0]}")/lib/lane-host-ssh-tests.py" "$@"
