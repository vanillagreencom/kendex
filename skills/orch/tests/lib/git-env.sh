#!/usr/bin/env bash
# The git environment every orch suite must not inherit. Sourced as the first
# thing each suite does, before it builds a fixture or invokes a script.
#
# GIT_DIR, GIT_COMMON_DIR, GIT_WORK_TREE and GIT_INDEX_FILE outrank
# `git -C <path>`, so a suite that inherits them builds its fixtures inside the
# caller's repository instead of its own sandbox. The suite still prints
# `pass: N  fail: 0` and exits 0 while its commits land in the wrong repository
# and that repository's index is left carrying deletions of fixture paths, so
# the corruption is silent. ../git-env-isolation.test.sh demonstrates the
# misdirected writes.
#
# All four go together. Clearing GIT_DIR alone leaves GIT_WORK_TREE pointing
# the work tree elsewhere, which turns the same inheritance into an abort
# naming the wrong cause ("not inside a git work tree").
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

# Lane state and host settings must resolve inside each suite's fixtures.
unset ORCH_STATE_DIR ORCH_LANE_HOST

# A suite that a worker runs in its engine terminal inherits these, and
# lane-mail would label that terminal with a fixture mailbox's count.
unset HC_TERMINAL_ID HC_TERMINAL_SOCKET HC_SOCKET

# A scratch directory inside a checkout must not discover that checkout.
# Recompute the ceiling when a nested suite sets its own TMPDIR, rather than
# retaining its caller's search boundary.
export GIT_CEILING_DIRECTORIES="${TMPDIR:-/tmp}"
