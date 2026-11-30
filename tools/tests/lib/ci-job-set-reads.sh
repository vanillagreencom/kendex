#!/usr/bin/env bash
# The checkout reads of the tools/ci-job-set suites, made once per suite run.
#
# A selection spends most of its time in `tools/guard --suite-reach` and
# `tools/rust-reads`, and a suite asks hundreds of selections over a handful
# of checkouts, most of them the same read of the same checkout again.
# reads_tools DIR fills DIR/tools with the selector's siblings as
# tools/ci-job-set finds them beside itself, a byte copy of the selector
# included, where guard and rust-reads are recorders: each runs the real
# tool once per key and answers a repeat from that run's output, error
# stream and status. The key is the tool, its arguments, the standard input
# a reach reads, the working directory, the GIT_ environment and the
# checkout's state: HEAD, the index and the working tree's changes to it.
# The key leaves out the rest of the environment, PATH and the variables
# and configuration cargo reads for rust-reads among it, and ignored files:
# no row of these suites varies them within a run. A row that varies them,
# or plants a fault in guard or rust-reads, writes its own copy over the
# recorder. A checkout git cannot read, or one with an untracked file the
# key cannot see, runs the real tool every time. The records live in the
# suite's TMP and go with it, so the shipped selection keeps nothing
# between calls.
#
# Sourced after ci-job-set-world.sh, it points JOB_SET at such a copy, so
# every selection the suite makes, and every planted copy it takes of
# JOB_SET, reads through the recorders.
READS_RECORDS="$TMP/reads-records"
mkdir -p "$READS_RECORDS"
reads_recorder() { # TOOL STDIN — the recorder of $ROOT/tools/TOOL; STDIN `stdin` keys its standard input
  printf '#!/usr/bin/env bash\nset -uo pipefail\nreal=%q records=%q stdin=%q\n' \
    "$ROOT/tools/$1" "$READS_RECORDS" "$2"
  cat <<'RECORDER'
input=/dev/null
if [ "$stdin" = stdin ]; then
  input="$(mktemp "$records/in.XXXXXX")" && cat >"$input" || exit 70
fi
# ls-files answers for the directory it runs in, so the checkout state is
# read from the top.
if ! top="$(git rev-parse --show-toplevel 2>/dev/null)" ||
  ! untracked="$(git -C "$top" ls-files -o --exclude-standard 2>/dev/null)" || [ -n "$untracked" ] ||
  ! key="$( {
    printf '%s\0' "$real" "$PWD" "$@"
    env | LC_ALL=C grep '^GIT_' | LC_ALL=C sort
    git -C "$top" rev-parse -q --verify HEAD
    git -C "$top" ls-files -s -z && git -C "$top" diff --no-ext-diff --binary && cat -- "$input"
  } 2>/dev/null | git hash-object --stdin)"; then
  exec "$real" "$@" <"$input"
fi
record="$records/$key"
# Rows run beside each other, so one caller at a time holds the key's lock
# and the first to find no status records it. A holder that dies drops the
# lock with its exit, and the next one records the key itself. The real tool
# runs without the lock's descriptor, so nothing it leaves running holds it.
if [ ! -f "$record.status" ]; then
  exec 9>"$record.lock" && flock 9 || exit 70
  if [ ! -f "$record.status" ]; then
    status=0
    "$real" "$@" <"$input" >"$record.out.$$" 2>"$record.err.$$" 9>&- || status=$?
    mv -f -- "$record.out.$$" "$record.out" && mv -f -- "$record.err.$$" "$record.err" &&
      printf '%s\n' "$status" >"$record.status.$$" && mv -f -- "$record.status.$$" "$record.status" || exit 70
  fi
  exec 9>&-
fi
cat -- "$record.out" && cat -- "$record.err" >&2 || exit 70
exit "$(cat -- "$record.status")"
RECORDER
}
reads_tools() { # DIR
  mkdir -p "$1/tools"
  cp -R "$ROOT/tools/lib" "$1/tools/"
  cp "$ROOT/tools/ci-job-set" "$ROOT/tools/macos-test-contracts" "$ROOT/tools/macos-test-contracts.json" "$1/tools/"
  [ -L "$1/skills" ] || ln -s "$ROOT/skills" "$1/skills"
  reads_recorder guard stdin >"$1/tools/guard"
  reads_recorder rust-reads '' >"$1/tools/rust-reads"
  chmod +x "$1/tools/guard" "$1/tools/rust-reads"
}
reads_tools "$TMP/reads"
JOB_SET="$TMP/reads/tools/ci-job-set"
