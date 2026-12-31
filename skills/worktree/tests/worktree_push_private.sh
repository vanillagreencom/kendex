#!/usr/bin/env bash
# `worktree push` sends nothing from a checkout whose git directory holds the
# private mark, in each form of the command and whatever the repository. It
# stops before the first GitHub read, a rewrite or a send record. Origin's
# pre-receive hook records each push it takes, and the gh stub each call.
set -euo pipefail
# A pre-commit hook exports GIT_DIR and GIT_INDEX_FILE, which point every git
# call below at the real repository; -C overrides neither.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
unset WORKTREE_DEFAULT_BRANCH BOT_REMOTE_NAME

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORKTREE_SCRIPT="$(cd "$TEST_DIR/.." && pwd)/scripts/worktree"
TMP_ROOT="$(mktemp -d)" || { echo "worktree_push_private: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "worktree_push_private: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "worktree_push_private: scratch=resolve-failed" >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT

PASS=0
FAIL=0
assert_eq() { # GOT WANT NAME
  if [[ "$1" == "$2" ]]; then
    PASS=$((PASS + 1))
    printf '  ok    %s\n' "$3"
  else
    FAIL=$((FAIL + 1))
    printf '  FAIL  %s\n        expected: %s\n        got:      %s\n' "$3" "$2" "$1"
  fi
}

mkdir -p "$TMP_ROOT/bin" "$TMP_ROOT/main"
# A private GitHub repository, for a caller that asks.
cat >"$TMP_ROOT/bin/gh" <<STUB
#!/usr/bin/env bash
printf '%s\n' "\$*" >>"$TMP_ROOT/gh.log"
case "\$*" in
  *defaultBranchRef*) printf 'main\n' ;;
  *isPrivate*|*visibility*) printf '{"isPrivate":true,"visibility":"PRIVATE"}\n' ;;
esac
STUB
chmod +x "$TMP_ROOT/bin/gh"
export PATH="$TMP_ROOT/bin:$PATH"

MAIN="$TMP_ROOT/main"
git -C "$MAIN" init -q -b main
git init -q --bare "$TMP_ROOT/origin.git"
for repo in "$MAIN" "$TMP_ROOT/origin.git"; do
  git -C "$repo" config gc.auto 0
  git -C "$repo" config maintenance.auto false
done
git -C "$MAIN" config user.email test@example.com
git -C "$MAIN" config user.name Test
git -C "$MAIN" config commit.gpgsign false
printf 'WORKTREE_BASE_DIR="../trees"\n' >"$MAIN/.env.local"
printf '.env.local\n' >"$MAIN/.gitignore"
git -C "$MAIN" add .gitignore
git -C "$MAIN" commit -q -m base
git -C "$MAIN" remote add origin "$TMP_ROOT/origin.git"
git -C "$MAIN" push -q -u origin main
(cd "$MAIN" && WORKTREE_DEFAULT_BRANCH=main "$WORKTREE_SCRIPT" create topic >/dev/null 2>&1)
WT="$TMP_ROOT/trees/topic"
printf 'work\n' >"$WT/work"
git -C "$WT" add work
git -C "$WT" commit -q -m work
# The base moves, so a push that got as far as its rebase would show it.
git -C "$MAIN" commit -q --allow-empty -m moved
git -C "$MAIN" push -q origin main
git -C "$MAIN" remote set-url origin https://github.com/example/private.git
git -C "$MAIN" config "url.$TMP_ROOT/origin.git.insteadOf" https://github.com/example/private.git
cat >"$TMP_ROOT/origin.git/hooks/pre-receive" <<HOOK
#!/usr/bin/env bash
cat >>"$TMP_ROOT/pushes"
HOOK
chmod +x "$TMP_ROOT/origin.git/hooks/pre-receive"
MARK="$(git -C "$WT" rev-parse --absolute-git-dir)/lane-private"
HEAD_OID="$(git -C "$WT" rev-parse HEAD)"

# NAME ARGS...: the push stops on the mark and changes nothing.
stopped() {
  local name="$1" err="" rc=0
  shift
  : >"$TMP_ROOT/gh.log"
  err="$(cd "$MAIN" && "$WORKTREE_SCRIPT" push "$WT" "$@" 2>&1 >/dev/null)" || rc=$?
  assert_eq "$rc $(grep -c '^worktree-push-private: ' <<<"$err" || true)" "1 1" "$name stops on the mark"
  assert_eq "$(cat "$TMP_ROOT/pushes" 2>/dev/null || true)" "" "$name sends nothing"
  assert_eq "$(cat "$TMP_ROOT/gh.log")" "" "$name asks GitHub nothing"
  assert_eq "$(git -C "$WT" rev-parse HEAD)" "$HEAD_OID" "$name keeps the head"
}

printf 'private\n' >"$MARK"
stopped "a branch push"
stopped "a push without a rebase" --no-rebase
stopped "a preserved head" --preserve-head
stopped "a delivery preparation" --prepare-base
stopped "a delivery" --to-base "$(git -C "$MAIN" rev-parse HEAD)"
stopped "a checkpoint" --checkpoint-ref refs/heads/recovery/topic-save-1 "$HEAD_OID" --record-attempt "$TMP_ROOT/attempt"
assert_eq "$(jq -r .phase "$TMP_ROOT/attempt")" preparing "a stopped attempt records no send"

rm -- "${MARK:?}"
mkdir "$MARK"
stopped "a mark that is a directory"
rmdir "$MARK"
ln -s absent "$MARK"
stopped "a mark that is a dangling link"
rm -- "${MARK:?}"
: >"$MARK"
if [[ "$(id -u)" != 0 ]]; then
  chmod 000 "$MARK"
  stopped "a mark that cannot be read"
  chmod 600 "$MARK"
fi

rc=0
(cd "$MAIN" && WORKTREE_DEFAULT_BRANCH=main "$WORKTREE_SCRIPT" push "$WT" >/dev/null 2>"$TMP_ROOT/err") || rc=$?
assert_eq "$rc" 0 "an empty mark holds nothing: $(cat "$TMP_ROOT/err")"
assert_eq "$(grep -c refs/heads/topic "$TMP_ROOT/pushes" || true)" 1 "the push after it publishes"
assert_eq "$("$WORKTREE_SCRIPT" push --help | grep -cx 'Managed attempt capability: lane-private-v1\.')" 1 "push --help states the check"

printf 'pass: %d fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
