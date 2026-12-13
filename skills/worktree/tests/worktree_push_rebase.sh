#!/usr/bin/env bash
# Inputs: skills/commit-guards/scripts/
# `worktree push`: the auto-rebase and its skip, the rebase map, the argument
# parser, the target resolution, the force-with-lease expectation and the git
# invocation it delegates: one table, a row per scenario. A row's fixture is a
# word list of steps that builds a fresh main+origin pair with its issue
# worktree and drives it to the state under test; the command then runs from
# the main checkout (or the worktree, for the rows that push by issue ID from
# inside one), and the row pins its exit status, its stdout, the tool's own
# stderr, and what is left: the head, the commits ahead of origin/main, every
# tracked file with its first line, each remote's branch ref, the upstream
# the branch tracks, the shape and first line of a configured local settings
# file when the row names one, the force-with-lease authorization the worktree
# carries, and the push argv when a shim captured it.
set -euo pipefail
# The fixtures' origin is a local path that names no GitHub repository, so
# the suite names the default branch.
export WORKTREE_DEFAULT_BRANCH=main
# A pre-commit hook exports GIT_DIR and GIT_INDEX_FILE, which point every git
# call below at the real repository; -C overrides neither.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/messages.sh
source "$TEST_DIR/lib/messages.sh"
PACKAGE_DIR="$(cd "$TEST_DIR/.." && pwd)"
WORKTREE_SCRIPT="${WORKTREE_SCRIPT:-$PACKAGE_DIR/scripts/worktree}"
TMP_ROOT="$(mktemp -d)" || { echo "worktree_push_rebase: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "worktree_push_rebase: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "worktree_push_rebase: scratch=resolve-failed" >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT

mkdir -p "$TMP_ROOT/bin"
cat >"$TMP_ROOT/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
case "${1:-}:${2:-}" in
  pr:list) ;;
esac
STUB
chmod +x "$TMP_ROOT/bin/gh"
export PATH="$TMP_ROOT/bin:$PATH"
REAL_GIT="$(command -v git)"

PASS=0
FAIL=0

assert_eq() {
  local got="$1" want="$2" name="$3"
  if [[ "$got" == "$want" ]]; then
    PASS=$((PASS + 1))
    printf '  ok    %s\n' "$name"
  else
    FAIL=$((FAIL + 1))
    printf '  FAIL  %s\n        expected: %s\n        got:      %s\n' "$name" "$want" "$got"
  fi
}

# --- fixtures -----------------------------------------------------------------
# Every row's world lives under its own ROOT: the main checkout at ROOT/main,
# the bare origin at ROOT/origin.git, the issue worktree at ROOT/trees/topic.

ISSUE=topic
ROOT=""
MAIN=""
WT=""
BASE=""       # origin/main at the end of the fixture
END=""        # HEAD at the end of the fixture
END1=""       # HEAD~1 at the end of the fixture
END2=""       # HEAD~2 at the end of the fixture, where the branch has one
EXTERNAL=""   # a commit an outsider pushed to the remote branch
PUBLISHED=""  # the remote branch OID a completed push left the branch at
PRE=""        # HEAD before a rewrite the fixture itself ran
UNMAPPED=""   # the head a refusing push rewrote the branch from
ROW_SCRIPT="" # the package copy a row runs instead of the script under test
ROW_PATH=""   # a PATH prefix holding a row's git shim
ROW_CWD=""    # the directory a row's command runs from, when not the main checkout
SEED=""       # the source checkout for a true standalone clone fixture
LOCAL_LINK="" # the WORKTREE_SYMLINKS entry whose shape and contents a row pins
REMOTE_FILE="" # content the collaborator amendment rows must preserve

make_repo() {
  local repo="$1"
  mkdir -p "$repo"
  git -C "$repo" init -q -b main
  git -C "$repo" config user.email test@example.com
  git -C "$repo" config user.name Test
  git -C "$repo" config commit.gpgsign false
  git -C "$repo" config gc.auto 0
  git -C "$repo" config maintenance.auto false
  printf 'orig\n' >"$repo/file.txt"
  git -C "$repo" add file.txt
  git -C "$repo" commit -q -m base
  printf 'WORKTREE_BASE_DIR="../trees"\n' >"$repo/.env.local"
}

# A main+origin pair whose issue worktree was created through the script.
make_pair() {
  make_repo "$MAIN"
  git init -q --bare "$ROOT/origin.git"
  git -C "$MAIN" remote add origin "$ROOT/origin.git"
  git -C "$MAIN" push -q -u origin main
  (cd "$MAIN" && "$WORKTREE_SCRIPT" create "$ISSUE" >/dev/null 2>&1)
}

make_pair_with_lock() {
  make_repo "$MAIN"
  printf 'base-lock\n' >"$MAIN/.kendex-lock.json"
  git -C "$MAIN" add .kendex-lock.json
  git -C "$MAIN" commit -q -m 'base: portable lock'
  printf 'WORKTREE_COPIES=".kendex-lock.json"\n' >>"$MAIN/.env.local"
  git init -q --bare "$ROOT/origin.git"
  git -C "$MAIN" remote add origin "$ROOT/origin.git"
  git -C "$MAIN" push -q -u origin main
  (cd "$MAIN" && "$WORKTREE_SCRIPT" create "$ISSUE" >/dev/null 2>&1)
}

# A clone of origin holding no worktrees: its own checkout is both the source
# and the destination of worktree setup. $1 is the `.env.local` body the row
# needs, which decides which configured shape acts on that checkout.
make_standalone_clone() {
  SEED="$ROOT/seed"
  make_repo "$SEED"
  printf 'base-lock\n' >"$SEED/.kendex-lock.json"
  git -C "$SEED" add .kendex-lock.json
  git -C "$SEED" commit -q -m 'base: portable lock'
  git init -q --bare "$ROOT/origin.git"
  git -C "$SEED" remote add origin "$ROOT/origin.git"
  git -C "$SEED" push -q -u origin main
  git --git-dir="$ROOT/origin.git" symbolic-ref HEAD refs/heads/main
  git clone -q "$ROOT/origin.git" "$MAIN"
  git -C "$MAIN" config user.email test@example.com
  git -C "$MAIN" config user.name Test
  git -C "$MAIN" config commit.gpgsign false
  git -C "$MAIN" switch -q -c "$ISSUE"
  printf '%s\n' "$1" >"$MAIN/.env.local"
  printf 'local-only\n' >"$MAIN/local.txt"
  printf 'local-settings\n' >"$MAIN/settings.local"
  printf 'local.txt\nsettings.local\n' >>"$MAIN/.git/info/exclude"
  WT="$MAIN"
  ROW_CWD="$MAIN"
}

# A main+origin pair whose main checkout carries an untracked local settings file
# that WORKTREE_SYMLINKS hands to the worktree. The link `create` laid down is
# removed, so the worktree enters the row with that entry unrepaired.
make_pair_with_local_link() {
  make_repo "$MAIN"
  printf 'local-settings\n' >"$MAIN/settings.local"
  printf 'WORKTREE_SYMLINKS="settings.local"\n' >>"$MAIN/.env.local"
  git init -q --bare "$ROOT/origin.git"
  git -C "$MAIN" remote add origin "$ROOT/origin.git"
  git -C "$MAIN" push -q -u origin main
  (cd "$MAIN" && "$WORKTREE_SCRIPT" create "$ISSUE" >/dev/null 2>&1)
  rm -f -- "${WT:?}/settings.local"
  LOCAL_LINK=settings.local
}

commit_main() {
  local file="$1" content="$2"
  printf '%s\n' "$content" >"$MAIN/$file"
  git -C "$MAIN" add "$file"
  git -C "$MAIN" commit -q -m "main: $file"
  git -C "$MAIN" push -q origin main
}

commit_wt() {
  local file="$1" content="$2"
  printf '%s\n' "$content" >"$WT/$file"
  git -C "$WT" add "$file"
  git -C "$WT" commit -q -m "wt: $file"
}

# A branch commit under an explicit subject, so a row can give two commits
# one subject between them.
commit_wt_subject() {
  local file="$1" content="$2" subject="$3"
  printf '%s\n' "$content" >"$WT/$file"
  git -C "$WT" add "$file"
  git -C "$WT" commit -q -m "$subject"
}

tool() {
  (cd "$MAIN" && "${ROW_SCRIPT:-$WORKTREE_SCRIPT}" "$@" >/dev/null 2>&1) || true
}

remote_oid() {
  git --git-dir="$ROOT/$1.git" rev-parse -q --verify "refs/heads/$ISSUE" 2>/dev/null || true
}

fixture_repository_id() { # BARE REPOSITORY
  local path hash
  path="$(cd -P -- "$1" && pwd)" || return 1
  hash="$(printf '%s' "$path" | git -C "$MAIN" hash-object --stdin)" || return 1
  printf 'local:%s\n' "$hash"
}

# An outsider's commit on top of the remote branch: the tree it already has,
# a parent the local branch never saw as a tip.
external_commit() {
  local old="" tree=""
  old="$(remote_oid origin)"
  if [[ -z "$old" ]]; then
    echo "FIXTURE: no remote branch to move in $ROOT" >&2
    exit 2
  fi
  tree="$(git --git-dir="$ROOT/origin.git" rev-parse "${old}^{tree}")"
  GIT_AUTHOR_NAME=External GIT_AUTHOR_EMAIL=external@example.com \
    GIT_COMMITTER_NAME=External GIT_COMMITTER_EMAIL=external@example.com \
    git --git-dir="$ROOT/origin.git" commit-tree "$tree" -p "$old" -m 'external movement'
}

# A git ahead of the real one on PATH. `race` moves the remote branch to an
# outsider's commit the first time the tool runs a rebase, after the lease
# was captured. `capture` records the argv of the tool's push and answers
# success without a remote (the rows with a GitHub URL for a remote).
# `record` records the same argv and then performs the push, for a row that
# pins the lease expectation a real push carried.
git_shim() {
  local fail_repo="" race_verb=""
  mkdir -p "$ROOT/bin"
  case "$1" in
    race | race-push)
      race_verb=rebase
      [[ "$1" != race-push ]] || race_verb=push
      cat >"$ROOT/bin/git" <<EOF
#!/usr/bin/env bash
set -euo pipefail
for arg in "\$@"; do
  if [[ "\$arg" == "$race_verb" && ! -e "$ROOT/raced" ]]; then
    touch "$ROOT/raced"
    "$REAL_GIT" --git-dir="$ROOT/origin.git" update-ref "refs/heads/$ISSUE" "$EXTERNAL"
    break
  fi
done
exec "$REAL_GIT" "\$@"
EOF
      ;;
    capture)
      cat >"$ROOT/bin/git" <<EOF
#!/usr/bin/env bash
set -euo pipefail
for arg in "\$@"; do
  if [[ "\$arg" == push ]]; then
    printf '%s\n' "\$*" >"$ROOT/push.args"
    exit 0
  fi
done
exec "$REAL_GIT" "\$@"
EOF
      ;;
    record)
      cat >"$ROOT/bin/git" <<EOF
#!/usr/bin/env bash
set -euo pipefail
for arg in "\$@"; do
  if [[ "\$arg" == push ]]; then
    printf '%s\n' "\$*" >"$ROOT/push.args"
    break
  fi
done
exec "$REAL_GIT" "\$@"
EOF
      ;;
    tracking-fails)
      cat >"$ROOT/bin/git" <<EOF
#!/usr/bin/env bash
set -euo pipefail
for arg in "\$@"; do
  [[ "\$arg" != branch.topic.remote ]] || exit 23
done
exec "$REAL_GIT" "\$@"
EOF
      ;;
    item-read-timeout|item-read-v0|item-ancestry-unsupported)
      cat >"$ROOT/bin/git" <<EOF
#!/usr/bin/env bash
set -euo pipefail
args=()
for arg in "\$@"; do
  if [[ "$1" == item-ancestry-unsupported && "\$arg" == --no-lazy-fetch ]]; then
    exit 129
  fi
  if [[ "\$arg" == protocol.version=2 ]]; then
    [[ "$1" != item-read-timeout ]] || exit 124
    [[ "$1" != item-read-v0 ]] || arg=protocol.version=0
  fi
  args+=("\$arg")
done
exec "$REAL_GIT" "\${args[@]}"
EOF
      ;;
    # A git that cannot reach origin for the default branch: the fetch of
    # refs/heads/main fails as an unreachable or rate-limited remote does,
    # leaving origin/main wherever it last was.
    base-fetch-fails)
      cat >"$ROOT/bin/git" <<EOF
#!/usr/bin/env bash
set -euo pipefail
saw_fetch=false
for arg in "\$@"; do
  [[ "\$arg" != fetch ]] || saw_fetch=true
  if [[ "\$saw_fetch" == true && "\$arg" == +refs/heads/main:* ]]; then
    echo 'fatal: unable to access origin: The requested URL returned error: 429' >&2
    exit 128
  fi
done
exec "$REAL_GIT" "\$@"
EOF
      ;;
    # A git whose trial merge cannot run: merge-tree exits 2, git's status
    # for a merge it could not attempt.
    merge-tree-fails | diff-tree-fails)
      cat >"$ROOT/bin/git" <<EOF
#!/usr/bin/env bash
set -euo pipefail
for arg in "\$@"; do
  [[ "\$arg" != "${1%-fails}" ]] || exit 2
done
exec "$REAL_GIT" "\$@"
EOF
      ;;
    index-unreadable-wt|index-unreadable-main)
      if [[ "$1" == index-unreadable-wt ]]; then
        fail_repo="$WT"
      else
        fail_repo="$MAIN"
      fi
      cat >"$ROOT/bin/git" <<EOF
#!/usr/bin/env bash
set -euo pipefail
repo="" saw_ls=false saw_lock=false previous=""
for arg in "\$@"; do
  [[ "\$previous" == -C ]] && repo="\$arg"
  [[ "\$arg" == ls-files ]] && saw_ls=true
  [[ "\$arg" == ':(literal).kendex-lock.json' ]] && saw_lock=true
  previous="\$arg"
done
if [[ "\$repo" == "$fail_repo" && "\$saw_ls" == true && "\$saw_lock" == true ]]; then
  exit 3
fi
exec "$REAL_GIT" "\$@"
EOF
      ;;
  esac
  chmod +x "$ROOT/bin/git"
  ROW_PATH="$ROOT/bin"
}

# A pre-push hook publishing the commit-guards message protocol the tool
# reads: `pre-push: <key>=<value>` lines, a completed run ending in
# `pre-push: result=<code>`. One writer for every transcript a row needs,
# since what separates them is the verdict line, the exit status, and whether
# a consumer's own half spoke under a clean lane verdict — the shape the
# installer leaves in a repository that already had a pre-push hook. An empty
# verdict leaves the transcript with keyed lines and none.
arm_pre_push_hook() { # VERDICT-LINE-OR-EMPTY EXIT [CONSUMER-STDERR-LINE]
  mkdir -p "$MAIN/.git/hooks"
  cat >"$MAIN/.git/hooks/pre-push" <<HOOK
#!/usr/bin/env bash
cat >/dev/null
printf 'pre-push: step=all\n'
${1:+printf '$1\n'}
${3:+printf '$3\n' >&2}
exit $2
HOOK
  chmod +x "$MAIN/.git/hooks/pre-push"
}

# The step vocabulary. The first word of a fixture builds the world; the
# rest drive it.
step() {
  case "$1" in
    pair) make_pair ;;
    pair-lock) make_pair_with_lock ;;
    standalone-clone) make_standalone_clone 'WORKTREE_COPIES=".kendex-lock.json local.txt"' ;;
    # The same clone under the configured shape that destroys a local settings
    # file: a symlink entry whose source is its own destination.
    standalone-clone-link)
      make_standalone_clone 'WORKTREE_SYMLINKS="settings.local"'
      LOCAL_LINK=settings.local
      ;;
    # The third shape that writes into its own source: a relative entry whose
    # configured path is a real file in the checkout being pushed.
    standalone-clone-relative)
      make_standalone_clone 'WORKTREE_RELATIVE_SYMLINKS="settings.local=../elsewhere"'
      LOCAL_LINK=settings.local
      ;;
    pair-local-link) make_pair_with_local_link ;;
    # The issue worktree is registered outside the configured trees base:
    # the layout an app that owns worktree creation leaves.
    outside)
      make_repo "$MAIN"
      git init -q --bare "$ROOT/origin.git"
      git -C "$MAIN" remote add origin "$ROOT/origin.git"
      git -C "$MAIN" push -q -u origin main
      printf 'WORKTREE_BASE_DIR="../registry-trees"\n' >"$MAIN/.env.local"
      # Something sits at the configured path, so only the current checkout
      # can answer the ID: the registered-branch fallback would take this.
      mkdir -p "$ROOT/registry-trees/$ISSUE"
      WT="$ROOT/app-worktrees/$ISSUE"
      git -C "$MAIN" worktree add -q -b "$ISSUE" "$WT" main
      ROW_CWD="$WT"
      ;;
    # The remote is a GitHub URL nothing here can reach; the push is captured.
    github)
      make_repo "$MAIN"
      git -C "$MAIN" remote add origin git@github.com:owner/repo.git
      git -C "$MAIN" worktree add -q -b "$ISSUE" "$WT" main
      git_shim capture
      ;;
    # The issue worktree and origin/main edit the same line of file.txt, and
    # the worktree merged origin/main and resolved it: origin/main is an
    # ancestor of the branch, and a rebase would replay the resolved edit.
    merged)
      commit_wt file.txt feature
      commit_main file.txt main-side
      git -C "$WT" fetch -q origin
      git -C "$WT" merge origin/main >/dev/null 2>&1 || true
      printf 'merged\n' >"$WT/file.txt"
      git -C "$WT" add file.txt
      git -C "$WT" commit -q -m 'merge origin/main'
      ;;
    advance) commit_main main-advanced.txt advanced ;;
    advance2) commit_main main-advanced2.txt advanced2 ;;
    clone-advance)
      printf 'advanced\n' >"$SEED/main-advanced.txt"
      git -C "$SEED" add main-advanced.txt
      git -C "$SEED" commit -q -m 'main: advanced'
      git -C "$SEED" push -q origin main
      git -C "$MAIN" fetch -q origin main
      ;;
    # Main advances on origin from another clone, so the main checkout's
    # origin/main still names the base the branch was cut from.
    advance-unseen)
      git clone -q -b main "$ROOT/origin.git" "$ROOT/other"
      printf 'elsewhere\n' >"$ROOT/other/main-elsewhere.txt"
      git -C "$ROOT/other" add main-elsewhere.txt
      git -C "$ROOT/other" -c user.email=test@example.com -c user.name=Test -c commit.gpgsign=false \
        commit -q -m 'main: advanced elsewhere'
      git -C "$ROOT/other" push -q origin main
      ;;
    unreachable-submodule)
      make_repo "$ROOT/submodule"
      git -C "$MAIN" -c protocol.file.allow=always submodule add -q "$ROOT/submodule" deps
      git -C "$MAIN/deps" config gc.auto 0
      git -C "$MAIN/deps" config maintenance.auto false
      git -C "$MAIN" commit -qm 'base: add submodule'
      git -C "$MAIN" push -q origin main
      git -C "$MAIN/deps" remote set-url origin "$ROOT/unreachable.git"
      git -C "$MAIN" config fetch.recurseSubmodules true
      ;;
    repeated-base)
      cat >"$MAIN/repeated.txt" <<'EOF'
first block
ctx1
ctx2
ctx3
target=old
ctx4
ctx5
ctx6
separator
second block
ctx1
ctx2
ctx3
target=old
ctx4
ctx5
ctx6
end
EOF
      git -C "$MAIN" add repeated.txt
      git -C "$MAIN" commit -q -m 'base repeated blocks'
      git -C "$MAIN" push -q origin main
      git -C "$WT" merge --ff-only origin/main >/dev/null
      ;;
    repeated-fix)
      sed '5s/old/new/' "$MAIN/repeated.txt" >"$WT/repeated.txt"
      git -C "$WT" add repeated.txt
      git -C "$WT" commit -q -m 'change first repeated block'
      REMOTE_FILE=repeated.txt
      ;;
    same-file-base)
      printf 'base appended\n' >>"$MAIN/repeated.txt"
      git -C "$MAIN" add repeated.txt
      git -C "$MAIN" commit -q -m 'base changes another line in the same file'
      git -C "$MAIN" push -q origin main
      ;;
    fix) commit_wt fix.txt fix ;;
    string-fix)
      commit_wt fix.txt 'message = "ab"'
      REMOTE_FILE=fix.txt
      ;;
    repeat-fix)
      git -C "$WT" rm -q fix.txt
      git -C "$WT" commit -q -m 'remove fix'
      commit_wt fix.txt fix
      ;;
    fix2) commit_wt fix2.txt fix2 ;;
    lock-fix) commit_wt .kendex-lock.json branch-lock ;;
    main-lock-untracked) git -C "$MAIN" rm -q --cached .kendex-lock.json ;;
    setup-fails)
      printf 'WORKTREE_COPIES="copy-parent/copied.txt"\n' >>"$MAIN/.env.local"
      mkdir -p "$MAIN/copy-parent"
      printf 'copy-source\n' >"$MAIN/copy-parent/copied.txt"
      commit_wt copy-parent blocked
      ;;
    # The branch's patch that main lands independently under another subject.
    dup) commit_wt dup.txt dup ;;
    dup-main) commit_main dup.txt dup ;;
    # Two branch commits under one subject.
    twins)
      commit_wt_subject twin-a.txt a 'twin subject'
      commit_wt_subject twin-b.txt b 'twin subject'
      ;;
    # Main lands the first twin's patch under its own subject, so the rebase
    # drops one of the pair and the subject they share says nothing about
    # which one it was.
    twins-main) commit_main twin-a.txt a ;;
    # The push that rewrites the branch and then refuses, because its map
    # cannot be derived. It leaves the record a later push must refuse on;
    # UNMAPPED is the head it rewrote from.
    unmapped-push)
      UNMAPPED="$(git -C "$WT" rev-parse HEAD)"
      tool push "$ISSUE" --set-upstream
      ;;
    # The guarded restack's own map refusal: it leaves the record standing and
    # clears the authorization it prepared, so the rewrite carries none.
    restack-unmapped) tool create "$ISSUE" --restack ;;
    # What a killed rewrite leaves: the record is written before git touches a
    # commit, so a death anywhere between that write and the map reaching disk
    # leaves exactly this. The rebase is run by hand here, because the window
    # the record covers is the one no process survives to report.
    killed-rewrite)
      UNMAPPED="$(git -C "$WT" rev-parse HEAD)"
      printf '%s %s\n' 'rebase-unmapped:' "$UNMAPPED" \
        >"$(git -C "$WT" rev-parse --absolute-git-dir)/kendex-rebase-map"
      git -C "$WT" rebase origin/main >/dev/null 2>&1
      ;;
    # What an unmapped push's refusal tells the operator to do once every
    # recorded SHA is reconciled: remove the record it left.
    remove-record)
      record_dir="$(git -C "$WT" rev-parse --absolute-git-dir)"
      rm -f -- "${record_dir:?}/kendex-rebase-map"
      ;;
    publish)
      tool push "$ISSUE" --set-upstream
      PUBLISHED="$(remote_oid origin)"
      ;;
    # The round this item is about: a push that rebases the branch and is then
    # refused by a pre-push lane. The rewrite stands and the remote does not
    # move, so the retry meets a lease expectation its own branch no longer
    # contains. The hook is disarmed afterwards, as a lane disarms it by
    # fixing what the lane named, so the retry reaches the push.
    refused-rebase)
      PRE="$(git -C "$WT" rev-parse HEAD)"
      arm_pre_push_hook 'pre-push: result=1' 1
      tool push "$ISSUE"
      rm -f -- "${MAIN:?}/.git/hooks/pre-push"
      ;;
    # Main lands a file the branch also adds, so the next push's rebase
    # conflicts; that push aborts it and refuses.
    conflict-main) commit_main fix2.txt main-side ;;
    conflicted-push) tool push "$ISSUE" ;;
    # The manual resolution that conflicting push names: merge the default
    # branch and settle the conflict, building on the head the branch holds.
    merge-main)
      git -C "$WT" fetch -q origin
      git -C "$WT" merge origin/main >/dev/null 2>&1 || true
      printf 'merged\n' >"$WT/fix2.txt"
      git -C "$WT" add fix2.txt
      git -C "$WT" commit -q -m 'merge origin/main'
      ;;
    # A rewrite made outside the tool, which authorizes nothing: the branch
    # holds the remote's commits under new SHAs and no record says so.
    hand-rebase) git -C "$WT" rebase origin/main >/dev/null 2>&1 ;;
    move-remote)
      EXTERNAL="$(external_commit)"
      git --git-dir="$ROOT/origin.git" update-ref "refs/heads/$ISSUE" "$EXTERNAL"
      ;;
    # A collaborator amends the published string after the local bare rebase.
    amend-string | amend-location)
      git clone -q -b "$ISSUE" "$ROOT/origin.git" "$ROOT/collaborator"
      git -C "$ROOT/collaborator" config gc.auto 0
      git -C "$ROOT/collaborator" config maintenance.auto false
      if [[ "$1" == amend-string ]]; then
        printf 'message = "a b"\n' >"$ROOT/collaborator/fix.txt"
      else
        git -C "$ROOT/collaborator" show HEAD^:repeated.txt | sed '14s/old/new/' >"$ROOT/collaborator/repeated.txt"
      fi
      git -C "$ROOT/collaborator" add "$REMOTE_FILE"
      git -C "$ROOT/collaborator" -c user.email=test@example.com -c user.name=Test -c commit.gpgsign=false \
        commit -q --amend --no-edit
      git -C "$ROOT/collaborator" push -q --force-with-lease origin "$ISSUE"
      EXTERNAL="$(remote_oid origin)"
      ;;
    # The main checkout fetched the remote branch after the outsider moved it.
    observe) git -C "$MAIN" fetch -q origin "+refs/heads/$ISSUE:refs/remotes/origin/$ISSUE" ;;
    race) EXTERNAL="$(external_commit)"; git_shim race ;;
    race-push) EXTERNAL="$(external_commit)"; git_shim race-push ;;
    record-push) git_shim record ;;
    merge-tree-fails) git_shim merge-tree-fails ;;
    diff-tree-fails) git_shim diff-tree-fails ;;
    base-fetch-fails) git_shim base-fetch-fails ;;
    index-unreadable-wt) git_shim index-unreadable-wt ;;
    index-unreadable-main) git_shim index-unreadable-main ;;
    # An outsider published the branch before this checkout ever fetched it:
    # the first push's empty lease must refuse rather than overwrite.
    foreign)
      EXTERNAL="$(GIT_AUTHOR_NAME=External GIT_AUTHOR_EMAIL=external@example.com \
        GIT_COMMITTER_NAME=External GIT_COMMITTER_EMAIL=external@example.com \
        git --git-dir="$ROOT/origin.git" commit-tree \
          "$(git --git-dir="$ROOT/origin.git" rev-parse 'refs/heads/main^{tree}')" \
          -p refs/heads/main -m 'external branch')"
      git --git-dir="$ROOT/origin.git" update-ref "refs/heads/$ISSUE" "$EXTERNAL"
      ;;
    bot-remote)
      git init -q --bare "$ROOT/bot.git"
      git -C "$MAIN" remote add bot "$ROOT/bot.git"
      printf 'BOT_REMOTE_NAME="bot"\n' >>"$MAIN/.env.local"
      ;;
    broken-remote)
      git -C "$MAIN" remote add broken "$ROOT/missing.git"
      printf 'BOT_REMOTE_NAME="broken"\n' >>"$MAIN/.env.local"
      ;;
    # The four transcripts the classifier has to tell apart, one hook each.
    # A refusal carrying its verdict; one that never reaches a verdict, the
    # shape the commit-guards lane's collection refusals exit in; a clean run,
    # after which anything the remote rejects is the remote's to explain; and
    # a composed hook, whose lane half is clean and whose consumer half then
    # refuses on its own, the shape the installer leaves in a repository that
    # already had a pre-push hook.
    hook-refuses) arm_pre_push_hook 'pre-push: result=1' 1 ;;
    hook-aborts) arm_pre_push_hook '' 1 ;;
    hook-passes) arm_pre_push_hook 'pre-push: result=0' 0 ;;
    hook-composed) arm_pre_push_hook 'pre-push: result=0' 1 'consumer-hook: refused' ;;
    # The rows table's must-fail world: a package copy with the hook-refusal
    # arm cut out, so a refusal this tool can read reaches the last arm instead
    # of its own record.
    unfixed-hook)
      step standalone
      step hook-refuses
      sed -i.bak 's/if push_output_refused_by_hook .*; then/if false; then/' "$ROW_SCRIPT"
      rm -f "$ROW_SCRIPT.bak"
      grep -q 'if false; then' "$ROW_SCRIPT" || {
        echo "FIXTURE: the hook-arm edit matched nothing in $ROW_SCRIPT" >&2
        exit 2
      }
      ;;
    # A copy of the package alone, or beside a sibling GitHub package whose
    # helper marks the git invocation it owns.
    standalone)
      mkdir -p "$ROOT/pkg"
      cp -R "$PACKAGE_DIR" "$ROOT/pkg/worktree"
      ROW_SCRIPT="$ROOT/pkg/worktree/scripts/worktree"
      ;;
    # A GitHub whose rules for main hold a merge queue, beside a
    # required-status-checks rule that demands an up-to-date branch or not.
    # The stub answers the rules read through the caller's own --jq and logs
    # every gh call, so a row sees the policy the push reads and how often.
    # `rules-fail` is the same GitHub with the rules read failing,
    # `strict-here` a GitHub where the checkout's own repository demands an
    # up-to-date branch while any repository GH_REPO names does not, and
    # `queue-auth` the queue GitHub answering for the credential first, as
    # lib/gh-credential.sh does.
    queue | queue-auth | queue-strict | rules-fail | strict-here)
      credential_lib=":"
      [[ "$1" != queue-auth ]] || credential_lib="source $(printf %q "$TEST_DIR/lib/gh-credential.sh")"
      queue_strict=false
      [[ "$1" != queue-strict ]] || queue_strict=true
      here_only=false
      [[ "$1" != strict-here ]] || here_only=true
      rules_exit=0
      [[ "$1" != rules-fail ]] || rules_exit=1
      mkdir -p "$ROOT/bin"
      : >"$ROOT/gh.calls"
      cat >"$ROOT/bin/gh" <<EOF
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "\$*" >>"$ROOT/gh.calls"
$credential_lib
[[ "$rules_exit" == 0 ]] || { echo 'gh: HTTP 502' >&2; exit $rules_exit; }
strict=$queue_strict
if [[ "$here_only" == true ]]; then
  strict=true
  [[ -z "\${GH_REPO:-}" ]] || strict=false
fi
jq_filter="" prev=""
for a in "\$@"; do
  [[ "\$prev" != --jq ]] || jq_filter="\$a"
  prev="\$a"
done
case "\${1:-}:\${2:-}" in
  api:repos/*/rules/branches/main)
    jq -r "\$jq_filter" <<<'[{"type":"merge_queue","parameters":{}},{"type":"required_status_checks","parameters":{"strict_required_status_checks_policy":'"\$strict"'}}]'
    ;;
esac
EOF
      chmod +x "$ROOT/bin/gh"
      ROW_PATH="$ROOT/bin"
      ;;
    # A lane environment that names another repository.
    inherited-repo) ROW_GH_REPO=other/repository ;;
    # A record the checkout already holds, for a branch that is not main.
    other-record)
      printf 'other strict\n' >"$(git -C "$WT" rev-parse --absolute-git-dir)/kendex-base-policy"
      ;;
    # The base-rules record's must-fail world: a package copy whose record
    # answers for any branch.
    unfixed-branch-key)
      step standalone
      mutant="$ROOT/pkg/worktree/scripts/lib/base-reading.sh"
      mutant_from='"$cache_key queue" | "$cache_key strict" | "$cache_key no-queue")'
      mutant_to='*" queue" | *" strict" | *" no-queue")'
      [[ "$(grep -cF -- "$mutant_from" "$mutant")" == 1 ]] || {
        echo "FIXTURE: the $1 arm was not unique in $mutant" >&2
        exit 2
      }
      F="$mutant_from" T="$mutant_to" awk '
        BEGIN { f = ENVIRON["F"]; t = ENVIRON["T"] }
        { i = index($0, f); if (i) $0 = substr($0, 1, i - 1) t substr($0, i + length(f)); print }
      ' "$mutant" >"$mutant.edit"
      cat -- "$mutant.edit" >"$mutant"
      rm -f -- "${mutant:?}.edit"
      grep -qF -- "$mutant_to" "$mutant" || {
        echo "FIXTURE: the $1 edit matched nothing in $mutant" >&2
        exit 2
      }
      ;;
    with-helper)
      step standalone
      mkdir -p "$ROOT/pkg/github/scripts/lib"
      printf 'kendex_github_git() {\n  git -c kendex.test-github-helper=loaded "$@"\n}\n' >"$ROOT/pkg/github/scripts/lib/gh-auth.sh"
      ;;
    *)
      echo "UNKNOWN-STEP: $1" >&2
      exit 2
      ;;
  esac
}

build() {
  local word
  ROOT="$TMP_ROOT/$1"
  shift
  MAIN="$ROOT/main"
  WT="$ROOT/trees/$ISSUE"
  BASE="" END="" END1="" END2="" EXTERNAL="" PUBLISHED="" PRE=""
  UNMAPPED="" ROW_SCRIPT="" ROW_PATH="" ROW_CWD="" SEED="" ROW_GH_REPO=""
  LOCAL_LINK="" REMOTE_FILE=""
  for word in "$@"; do
    step "$word"
  done
  BASE="$(git -C "$MAIN" rev-parse -q --verify origin/main 2>/dev/null || git -C "$MAIN" rev-parse main)"
  END="$(git -C "$WT" rev-parse HEAD)"
  END1="$(git -C "$WT" rev-parse HEAD~1)"
  END2="$(git -C "$WT" rev-parse -q --verify 'HEAD~2' 2>/dev/null || true)"
}

# --- rendering ------------------------------------------------------------------

oid_name() {
  local oid="$1"
  if [[ -z "$oid" ]]; then printf -- '-'
  elif [[ "$oid" == "$BASE" ]]; then printf 'base'
  elif [[ "$oid" == "$END" ]]; then printf 'end'
  elif [[ -n "$EXTERNAL" && "$oid" == "$EXTERNAL" ]]; then printf 'external'
  elif [[ -n "$PUBLISHED" && "$oid" == "$PUBLISHED" ]]; then printf 'published'
  elif [[ "$oid" == "$(git -C "$WT" rev-parse HEAD)" ]]; then printf 'head'
  else printf '%s' "$oid"
  fi
}

# Paths and commits by their names. Git's own push report (the remote's
# path, the ref lines, the rejection, its hint) is not the tool's clause and
# is dropped. A literal semicolon is escaped before the lines are joined on
# it; usage text is cut at its first line.
alias_text() {
  local head head1
  head="$(git -C "$WT" rev-parse HEAD)"
  head1="$(git -C "$WT" rev-parse HEAD~1)"
  sed \
    -e "s|$WT|<wt>|g" \
    -e "s|$ROOT|<root>|g" \
    -e "s|${ROW_SCRIPT:-$WORKTREE_SCRIPT}|<worktree>|g" \
    -e "s|${END2:-NONE}|<end~2>|g" \
    -e "s|$END1|<end~1>|g" \
    -e "s|$END|<end>|g" \
    -e "s|$head1|<head~1>|g" \
    -e "s|$head|<head>|g" \
    -e "s|${EXTERNAL:-NONE}|<external>|g" \
    -e "s|${PUBLISHED:-NONE}|<published>|g" \
    -e "s|${PRE:-NONE}|<pre>|g" \
    -e "s|${UNMAPPED:-NONE}|<unmapped>|g" \
    -e '/^To <root>\/[a-z]*\.git$/d' \
    -e '/^To git@github\.com/d' \
    -e '/^error: failed to push/d' \
    -e '/^hint: /d' \
    -e "/^branch '.*' set up to track/d" \
    -e '/^ [!*+] /d' \
    -e '/^   [0-9a-f][0-9a-f]*\.\.[0-9a-f][0-9a-f]* /d' \
    -e 's/;/\\;/g' |
    awk '/^Usage: / { print; exit } { print }' |
    paste -s -d ';' -
}

worktree_head() {
  local head
  head="$(git -C "$WT" rev-parse HEAD)"
  if [[ "$head" == "$END" ]]; then printf 'end'
  elif git -C "$WT" merge-base --is-ancestor "$BASE" "$head"; then printf 'rebased'
  else printf 'other'
  fi
}

# The worktree-private record a rewrite leaves standing until its map is
# durable or the rewrite is unwound. Every row pins it, so an ordinary push
# clearing its own record is what stops one being left behind to refuse the
# next push.
pending_record() {
  local path=""
  path="$(git -C "$WT" rev-parse --git-path kendex-rebase-map 2>/dev/null)" || { printf -- '-'; return; }
  [[ "$path" == /* ]] || path="$WT/$path"
  [[ -e "$path" ]] || { printf -- '-'; return; }
  message_records <"$path" | alias_text
}

# The configured local settings entry after the command: `file:<first line>`
# when the checkout still holds its own regular file, `link:<target>` when
# setup laid a symlink there, `absent` when nothing is at the path. A
# same-checkout pass that links the entry onto itself reads as a link whose
# target is the path itself, with the contents gone.
local_link_state() {
  local path=""
  [[ -n "$LOCAL_LINK" ]] || return 0
  path="$WT/$LOCAL_LINK"
  if [[ -L "$path" ]]; then
    printf ' local=link:%s' "$(readlink "$path" | sed -e "s|$WT|<wt>|" -e "s|$ROOT|<root>|")"
  elif [[ -f "$path" ]]; then
    printf ' local=file:%s' "$(sed -n '1p' "$path")"
  else
    printf ' local=absent'
  fi
}

# The force-with-lease authorization the worktree carries: the remote branch it
# names, the remote OID it pins the lease to, the local head it authorizes, and
# `:pending` while a rewrite's half of it is still open, `-` where no field is
# recorded. Every row pins it, so a push that lands and leaves its
# authorization behind — waving through a later divergence nothing rewrote —
# is a row that changed, and so is a refusal that leaves a cancelled rewrite's
# pending half behind.
auth_state() {
  local remote branch expected authorized pending
  remote="$(git -C "$WT" config --worktree --get kendex-restack.remote 2>/dev/null || true)"
  branch="$(git -C "$WT" config --worktree --get kendex-restack.branch 2>/dev/null || true)"
  expected="$(git -C "$WT" config --worktree --get kendex-restack.expectedRemoteOid 2>/dev/null || true)"
  authorized="$(git -C "$WT" config --worktree --get kendex-restack.authorizedHead 2>/dev/null || true)"
  pending="$(git -C "$WT" config --worktree --get kendex-restack.pending 2>/dev/null || true)"
  if [[ -z "$remote$branch$expected$authorized$pending" ]]; then
    printf -- '-'
    return
  fi
  printf '%s/%s:%s:%s%s' "${remote:--}" "${branch:--}" "$(oid_name "$expected")" "$(oid_name "$authorized")" \
    "${pending:+:pending}"
}

state() {
  local ahead tree remotes="" name push="-" lock_state="" lock_clean=clean remote_content=""
  ahead="$(git -C "$WT" rev-list --count "$BASE..HEAD" 2>/dev/null || true)"
  tree="$(git -C "$WT" ls-tree -r --name-only HEAD | while read -r name; do
    body="$(git -C "$WT" cat-file -p "HEAD:$name")"
    printf '%s:%s,' "$name" "${body%%$'\n'*}"
  done)"
  for name in origin bot; do
    [[ -d "$ROOT/$name.git" ]] && remotes="$remotes,$name:$(oid_name "$(remote_oid "$name")")"
  done
  [[ -f "$ROOT/push.args" ]] && push="$(alias_text <"$ROOT/push.args")"
  if [[ -f "$WT/.kendex-lock.json" ]]; then
    git -C "$WT" diff --quiet -- .kendex-lock.json || lock_clean=dirty
    lock_state=" lock=$(sed -n '1p' "$WT/.kendex-lock.json"):$lock_clean"
  fi
  if [[ -n "$REMOTE_FILE" ]]; then
    if [[ "$REMOTE_FILE" == repeated.txt ]]; then
      git --git-dir="$ROOT/origin.git" show "refs/heads/$ISSUE:$REMOTE_FILE" >"$ROOT/remote-file-after"
      if cmp -s "$ROOT/remote-file-before" "$ROOT/remote-file-after"; then
        remote_content=' remote-bytes=unchanged'
      else
        remote_content=' remote-bytes=changed'
      fi
    else
      remote_content=" remote-content=$(git --git-dir="$ROOT/origin.git" show "refs/heads/$ISSUE:$REMOTE_FILE")"
    fi
  fi
  printf 'head=%s ahead=%s tree=%s remote=%s upstream=%s push=%s%s%s%s auth=%s map=%s' \
    "$(worktree_head)" "${ahead:--}" "${tree%,}" "${remotes:-,-}" \
    "$(git -C "$WT" config "branch.$ISSUE.remote" 2>/dev/null || printf -- '-')" "$push" "$lock_state" \
    "$(local_link_state)" "$remote_content" "$(auth_state)" "$(pending_record)"
}

# The command runs from the main checkout (or the row's directory) under the
# row's PATH prefix and script; @wt names the worktree's path and @base the
# base observed at fixture setup.
run() {
  if [[ "$REMOTE_FILE" == repeated.txt ]]; then
    git --git-dir="$ROOT/origin.git" show "refs/heads/$ISSUE:$REMOTE_FILE" >"$ROOT/remote-file-before"
  fi
  local -a argv
  local rc=0 i
  read -r -a argv <<<"$1"
  for i in "${!argv[@]}"; do
    [[ "${argv[i]}" == @wt ]] && argv[i]="$WT"
    [[ "${argv[i]}" == @base ]] && argv[i]="$BASE"
    [[ "${argv[i]}" == @empty ]] && argv[i]=""
  done
  local -a env_pre=()
  [[ -z "$ROW_GH_REPO" ]] || env_pre=(env "GH_REPO=$ROW_GH_REPO")
  if [[ "${argv[0]}" == original-authorized ]]; then
    # The script already supports sourcing through its read-only path command.
    # Exercise the restack caller with the original head, not a second judge.
    (cd "$MAIN"; source "${ROW_SCRIPT:-$WORKTREE_SCRIPT}" path probe >/dev/null
      restack_original_head_authorized "$WT" "$(remote_oid origin)" "$END" true
    ) >"$ROOT/out" 2>"$ROOT/err" || rc=$?
  else
    (cd "${ROW_CWD:-$MAIN}" && PATH="${ROW_PATH:+$ROW_PATH:}$PATH" ${env_pre[@]+"${env_pre[@]}"} "${ROW_SCRIPT:-$WORKTREE_SCRIPT}" "${argv[@]}" >"$ROOT/out" 2>"$ROOT/err") || rc=$?
  fi
  printf 'rc=%s out=%s err=%s %s' "$rc" \
    "$(message_records <"$ROOT/out" | alias_text)" "$(message_records <"$ROOT/err" | alias_text)" "$(state | sed 's/remote=,/remote=/')"
}

# --- the expected text ----------------------------------------------------------
# Each spec word expands to the tool's whole message for that terminal path.

err_text() {
  local spec="$1"
  case "$spec" in
    *+*) printf '%s;%s' "$(err_text "${spec%%+*}")" "$(err_text "${spec#*+}")" ;;
    -) printf '' ;;
    skip-rebase) printf 'worktree-rebase-skipped: topic' ;;
    skip-queue) printf 'worktree-rebase-skipped-queue: topic' ;;
    base-conflict) printf 'worktree-push-base-conflict: topic' ;;
    base-fetch-failed) printf 'worktree-push-base-fetch-failed: origin/main' ;;
    expected-base-moved) printf 'worktree-push-candidate-base-conflict: origin/main' ;;
    map:*) printf 'worktree-rebase-count: %s' "${spec#map:}" ;;
    ambiguous) printf 'worktree-rebase-map-ambiguous: twin subject' ;;
    unmapped) printf 'worktree-push-rebase-unmapped: <end>' ;;
    unmapped-retry) printf 'worktree-push-rebase-unmapped: <unmapped>' ;;
    # The same refusal where the rewritten head is the published tip.
    unmapped-published) printf 'worktree-push-rebase-unmapped: <published>' ;;
    unknown:*) printf 'worktree-push-option-unknown: %s' "${spec#unknown:}" ;;
    two:*) printf 'worktree-push-target-count: 2' ;;
    empty) printf 'worktree-push-target-empty: target' ;;
    lease-rejected) printf 'worktree-push-rejected: origin/topic' ;;
    rebase-failed) printf 'worktree-push-rebase-failed: topic' ;;
    hook-rejected) printf 'worktree-push-hook-rejected: origin/topic' ;;
    push-failed) printf 'worktree-push-failed: origin/topic' ;;
    not-contained) printf 'worktree-push-remote-uncontained: origin/topic' ;;
    fetch-failed) printf 'worktree-remote-fetch-failed: broken/topic' ;;
    copy-failed:*) printf 'worktree-copy-failed: <wt>/%s' "${spec#copy-failed:}" ;;
    index-read-wt) printf 'worktree-index-read-failed: <wt>:.kendex-lock.json' ;;
    index-read-main) printf 'worktree-index-read-failed: <root>/main:.kendex-lock.json' ;;
    *) printf 'UNKNOWN-ERR-SPEC:%s' "$spec" ;;
  esac
}

# What the worktree's map file holds: either the record a rewrite leaves until
# its map is durable, named by the head it covers, or the hop each mapped
# rewrite wrote there, in order, whose lines are the ones it also printed.
map_text() {
  case "$1" in
    *+*) printf '%s;%s' "$(map_text "${1%%+*}")" "$(map_text "${1#*+}")" ;;
    -) printf -- '-' ;;
    end) printf 'rebase-unmapped: <end>' ;;
    unmapped) printf 'rebase-unmapped: <unmapped>' ;;
    published) printf 'rebase-unmapped: <published>' ;;
    hop:*) printf 'rebase-hop:;%s' "$(out_text "${1#hop:}")" ;;
    *) printf 'UNKNOWN-MAP-SPEC:%s' "$1" ;;
  esac
}

out_text() {
  case "$1" in
    republished) printf 'worktree-republished-after-rewrite: remote_oid=<published>' ;;
    republished-map1) printf '%s;%s' "$(out_text map1)" "$(out_text republished)" ;;
    -) printf '' ;;
    usage) printf 'worktree-help: push' ;;
    map1) printf '%s' "rebase-map: <end> <head>" ;;
    map2) printf '%s' "rebase-map: <end~1> <head~1>;rebase-map: <end> <head>" ;;
    # The map a rewrite the FIXTURE ran left behind: its old SHAs are the
    # commits the branch carried before that rewrite, the published tip among
    # them, and its new ones are where the row finds the branch.
    map2-pre) printf '%s' "rebase-map: <published> <end~1>;rebase-map: <pre> <end>" ;;
    # The same map once a merge commit has gone on top of that rewrite.
    map2-pre-merged) printf '%s' "rebase-map: <published> <end~2>;rebase-map: <pre> <end~1>" ;;
    map-dropped) printf '%s' "rebase-map: <end~1> dropped;rebase-map: <end> <head>" ;;
    map-group) printf '%s' "rebase-map: <end~2> <head~1>;rebase-map: <end~1> <head>;rebase-map: <end> dropped" ;;
    *) printf 'UNKNOWN-OUT-SPEC:%s' "$1" ;;
  esac
}

# --- the rows ---------------------------------------------------------------------
# label|fixture|command|rc|out|err|state
# Guarded publication uses the real Git config reader and local commit graph.
# The shim never delegates a send. It compares the plan at Git's boundary,
# and services base reads exclusively from the local bare fixture.
bound_transport_shims() {
  mkdir -p "$ROOT/bin"
  cat >"$ROOT/bin/git" <<'GIT'
#!/usr/bin/env bash
set -euo pipefail
prefix=()
args=("$@")
for arg in "$@"; do
  if [[ -n "$BOUND_MARKER" && "$arg" == *"$BOUND_MARKER"* ]]; then
    touch "$BOUND_ROOT/credential-argument"
    exit 128
  fi
done
while [[ "${1:-}" == -* ]]; do
  case "$1" in
    -C|-c|--git-dir|--work-tree|--namespace) prefix+=("$1" "$2"); shift 2 ;;
    *) prefix+=("$1"); shift ;;
  esac
done
case "${1:-}" in
  fetch)
    refs=()
    for arg in "$@"; do
      case "$arg" in
        +refs/heads/*:*|refs/heads/*:*) refs+=("$arg") ;;
      esac
    done
    [[ ${#refs[@]} -gt 0 ]] || exit 128
    printf '%s\n' "${refs[@]}" >>"$BOUND_ROOT/fetch.refs"
    GIT_ALLOW_PROTOCOL=file exec "$BOUND_REAL_GIT" ${prefix[@]+"${prefix[@]}"} fetch \
      --no-recurse-submodules --no-tags "$BOUND_ROOT/origin.git" "${refs[@]}"
    ;;
  ls-remote)
    # --get-url is a config-only read. A lease probe sees an absent topic.
    [[ "${2:-}" != --get-url ]] || exec "$BOUND_REAL_GIT" "${args[@]}"
    exit 0
    ;;
  push)
    touch "$BOUND_ROOT/send-planned"
    if [[ -n "$BOUND_MARKER" ]]; then
      # Model a child diagnostic containing userinfo without a real send.
      printf 'fatal: fixture rejected https://%s@github.com/admitted/repo.git\n' "$BOUND_MARKER" >&2
      exit 128
    fi
    printf '%s\n' "$@" >>"$BOUND_ROOT/send.argv"
    shift
    while [[ "${1:-}" == -* ]]; do shift; done
    target="$1"
    printf '%s\n' "$target" >>"$BOUND_ROOT/send.targets"
    if urls="$("$BOUND_REAL_GIT" ${prefix[@]+"${prefix[@]}"} remote get-url --push --all "$target" 2>/dev/null)"; then
      printf '%s\n' "$urls" >>"$BOUND_ROOT/send.urls"
    else
      "$BOUND_REAL_GIT" ${prefix[@]+"${prefix[@]}"} remote -v |
        awk -F '\t' -v remote="$target" '$1 == remote && $2 ~ / \(push\)$/ {
          sub(/ \(push\)$/, "", $2); print $2
        }' >>"$BOUND_ROOT/send.urls"
    fi
    exit 0
    ;;
  send-pack|receive-pack|upload-pack|submodule|clone) exit 128 ;;
esac
GIT_ALLOW_PROTOCOL=file exec "$BOUND_REAL_GIT" "${args[@]}"
GIT
  cat >"$ROOT/bin/gh" <<'GH'
#!/usr/bin/env bash
set -euo pipefail
case "${1:-}:${2:-}" in
  repo:view) printf 'checkout/repo\n' ;;
  api:repos/admitted/repo) printf 'admitted/repo\n' >>"$BOUND_ROOT/default.lookups"; printf 'release\n' ;;
  api:repos/checkout/repo) printf 'checkout/repo\n' >>"$BOUND_ROOT/default.lookups"; printf 'main\n' ;;
  api:repos/*/rules/branches/*) printf '[]\n' ;;
  auth:status) exit 0 ;;
  *) exit 1 ;;
esac
GH
  cat >"$ROOT/bin/ssh" <<'SSH'
#!/usr/bin/env bash
# The equivalent SSH address is admitted through a config-only read.
[[ "${1:-}" == -G && "${!#}" == github.com ]] || exit 128
printf 'hostname github.com\nport 22\nuser git\n'
SSH
  chmod +x "$ROOT/bin/git" "$ROOT/bin/gh" "$ROOT/bin/ssh"
}

run_bound_candidate() (
  cd "$MAIN"
  unset GH_TOKEN GITHUB_TOKEN GH_BOT_TOKEN GH_HOST GH_REPO ORCH_GH_READ_TOKEN_FILE ORCH_LANE_GH_MODE
  if [[ "$1" == lookup ]]; then unset WORKTREE_DEFAULT_BRANCH; else export WORKTREE_DEFAULT_BRANCH="$1"; fi
  shift
  export PATH="$ROOT/bin:$PATH" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_ALLOW_PROTOCOL=file
  export KENDEX_GITHUB_GIT_HTTPS_FALLBACK=never
  export BOUND_ROOT="$ROOT" BOUND_REAL_GIT="$REAL_GIT" BOUND_MARKER="$bound_marker"
  export GIT_TRACE="$ROOT/trace" GIT_TRACE2_EVENT="$ROOT/trace.events"
  "$WORKTREE_SCRIPT" push "$WT" "$@" >"$ROOT/bound.out" 2>"$ROOT/bound.err"
)

bound_refusal() { # KEY STATUS CASE
  assert_eq "$2" 1 "$3: guard refused"
  assert_eq "$(sed -n "s/^$1: .*/$1/p" "$ROOT/bound.err")" "$1" "$3: named refusal"
  assert_eq "$(test ! -e "$ROOT/send-planned" || printf planned)" "" "$3: no send planned"
}

echo '=== guarded publication transport binding ==='
for bound_case in unproved equivalent mandatory-base lookup explicit-ref credentials; do
  GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_ALLOW_PROTOCOL=file build "bound-$bound_case" pair fix
  bound_transport_shims
  bound_marker=""
  bound_branch=main
  bound_args=(--publish-candidate "$END" "$BASE")
  case "$bound_case" in
    unproved)
      git -C "$MAIN" config remote.origin.receivepack fixture-unproved-receiver
      ;;
    equivalent)
      git -C "$MAIN" remote set-url origin https://github.com/admitted/repo.git
      git -C "$MAIN" remote set-url --push origin fixture-push:endpoint
      git -C "$MAIN" config url.git@github.com:admitted/repo.insteadOf fixture-push:endpoint
      # Git applies one rewrite to the configured URL. A new send must not
      # pass the effective result back through this second rewrite.
      git -C "$MAIN" config url.git@github.com:checkout/repo.insteadOf git@github.com:admitted/repo
      ;;
    mandatory-base)
      git init -q --bare "$ROOT/bot.git"
      git -C "$MAIN" config --add remote.origin.pushurl "$ROOT/origin.git"
      git -C "$MAIN" config --add remote.origin.pushurl fixture-bot:push
      git -C "$MAIN" config "url.$ROOT/bot.git.insteadOf" fixture-bot:push
      ;;
    lookup)
      git -C "$MAIN" remote set-url origin https://github.com/checkout/repo.git
      git -C "$MAIN" config url.https://github.com/admitted/repo.git.insteadOf https://github.com/checkout/repo.git
      git --git-dir="$ROOT/origin.git" update-ref refs/heads/release "$BASE"
      git --git-dir="$ROOT/origin.git" update-ref refs/heads/stable "$BASE"
      bound_branch=lookup
      ;;
    explicit-ref)
      git -C "$MAIN" config push.followTags true
      git -C "$MAIN" config push.recurseSubmodules on-demand
      ;;
    credentials)
      bound_marker="fixture-userinfo-$$"
      git -C "$MAIN" remote set-url --push origin "https://$bound_marker@github.com/admitted/repo.git"
      git -C "$MAIN" remote set-url origin https://github.com/admitted/repo.git
      bound_args+=(--record-attempt "$ROOT/attempt.json")
      ;;
  esac
  bound_rc=0
  run_bound_candidate "$bound_branch" "${bound_args[@]}" || bound_rc=$?
  case "$bound_case" in
    unproved) bound_refusal worktree-push-base-destination-unread "$bound_rc" "$bound_case" ;;
    equivalent)
      assert_eq "$bound_rc" 0 "$bound_case: equivalent GitHub repository accepted"
      assert_eq "$(cat "$ROOT/send.urls")" git@github.com:admitted/repo "$bound_case: Git uses the checked push endpoint"
      assert_eq "$(grep -cFx origin "$ROOT/send.targets" || true)" 0 "$bound_case: send uses binding without resolving origin again"
      ;;
    mandatory-base)
      bound_refusal worktree-push-base-destination-mismatch "$bound_rc" candidate
      bound_rc=0
      run_bound_candidate main --to-base "$BASE" --expect-repository "$(fixture_repository_id "$ROOT/origin.git")" \
        --expect-base-ref refs/remotes/origin/main || bound_rc=$?
      bound_refusal worktree-push-base-destination-mismatch "$bound_rc" prepared-base
      ;;
    lookup)
      assert_eq "$bound_rc" 0 "$bound_case: publication succeeds after lookup"
      assert_eq "$(cat "$ROOT/default.lookups")" admitted/repo "$bound_case: branch read names the fetch repository"
      assert_eq "$(sed -n 's/^+\{0,1\}refs\/heads\/\([^:]*\):.*/\1/p' "$ROOT/fetch.refs" | sort -u)" release "$bound_case: fetch uses the branch looked up"
      : >"$ROOT/default.lookups"
      : >"$ROOT/fetch.refs"
      bound_rc=0
      run_bound_candidate stable "${bound_args[@]}" || bound_rc=$?
      assert_eq "$bound_rc" 0 "$bound_case: explicit branch can publish"
      assert_eq "$(cat "$ROOT/default.lookups")" "" "$bound_case: explicit branch skips default lookup"
      assert_eq "$(sed -n 's/^+\{0,1\}refs\/heads\/\([^:]*\):.*/\1/p' "$ROOT/fetch.refs" | sort -u)" stable "$bound_case: fetch uses explicit branch"
      ;;
    explicit-ref)
      assert_eq "$bound_rc" 0 "$bound_case: guarded send accepted"
      assert_eq "$(grep -E '^[0-9a-f]+:refs/' "$ROOT/send.argv" || true)" "$END:refs/heads/$ISSUE" "$bound_case: exact admitted ref"
      assert_eq "$(grep -Ec '^--(no-recurse-submodules|recurse-submodules=no)$' "$ROOT/send.argv" || true)" 1 "$bound_case: Git cannot send submodules"
      assert_eq "$(grep -cFx -- --no-follow-tags "$ROOT/send.argv" || true)" 1 "$bound_case: Git cannot follow tags"
      ;;
    credentials)
      bound_refusal worktree-push-base-destination-credential "$bound_rc" "$bound_case"
      bound_leak=none
      for observed in bound.out bound.err attempt.json trace trace.events; do
        if [[ -f "$ROOT/$observed" ]] && grep -qF -- "$bound_marker" "$ROOT/$observed"; then
          bound_leak="$observed"
          break
        fi
      done
      [[ ! -e "$ROOT/credential-argument" ]] || bound_leak=git-argument
      assert_eq "$bound_leak" none "$bound_case: synthetic userinfo stays out of observable output"
      ;;
  esac
  assert_eq "$(remote_oid origin)" "" "$bound_case: fixture branch did not move"
  assert_eq "$(git --git-dir="$ROOT/origin.git" rev-parse refs/heads/main)" "$BASE" "$bound_case: fixture base did not move"
done

ROWS='a branch that already contains origin/main is pushed unrebased, with no map|pair merged|push @wt --set-upstream|0|-|skip-rebase|head=end ahead=2 tree=file.txt:merged remote=origin:end upstream=origin push=- auth=- map=-
a behind branch is rebased onto the advanced base and the map pairs each rewritten commit by position|pair advance fix fix2|push @wt --set-upstream|0|map2|map:2|head=rebased ahead=2 tree=file.txt:orig,fix.txt:fix,fix2.txt:fix2,main-advanced.txt:advanced remote=origin:head upstream=origin push=- auth=- map=hop:map2
a configured copy leaves a linked worktree branch lock under Git ownership|pair-lock advance fix lock-fix|push @wt --set-upstream|0|map2|map:2|head=rebased ahead=2 tree=.kendex-lock.json:branch-lock,file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:head upstream=origin push=- lock=branch-lock:clean auth=- map=hop:map2
a failed worktree index read refuses the copy and preserves the branch lock|pair-lock advance fix lock-fix main-lock-untracked index-unreadable-wt|push @wt --set-upstream|1|map2|map:2+index-read-wt|head=rebased ahead=2 tree=.kendex-lock.json:branch-lock,file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:- upstream=- push=- lock=branch-lock:clean auth=- map=hop:map2
a failed main index read refuses the copy and preserves the branch lock|pair-lock advance fix lock-fix index-unreadable-main|push @wt --set-upstream|1|map2|map:2+index-read-main|head=rebased ahead=2 tree=.kendex-lock.json:branch-lock,file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:- upstream=- push=- lock=branch-lock:clean auth=- map=hop:map2
a true standalone clone ignores its stale committed-lock copy setting and pushes after rebase|standalone-clone clone-advance fix lock-fix|push @wt --set-upstream|0|map2|map:2|head=rebased ahead=2 tree=.kendex-lock.json:branch-lock,file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:head upstream=origin push=- lock=branch-lock:clean auth=- map=hop:map2
a main-checkout push that rebases leaves its configured local settings file a regular file|standalone-clone-link clone-advance fix lock-fix|push @wt --set-upstream|0|map2|map:2|head=rebased ahead=2 tree=.kendex-lock.json:branch-lock,file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:head upstream=origin push=- lock=branch-lock:clean local=file:local-settings auth=- map=hop:map2
a main-checkout push that rebases leaves a configured relative-symlink path a regular file|standalone-clone-relative clone-advance fix lock-fix|push @wt --set-upstream|0|map2|map:2|head=rebased ahead=2 tree=.kendex-lock.json:branch-lock,file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:head upstream=origin push=- lock=branch-lock:clean local=file:local-settings auth=- map=hop:map2
a linked-worktree push relinks its configured local settings file after the rebase|pair-local-link advance fix fix2|push @wt --set-upstream|0|map2|map:2|head=rebased ahead=2 tree=file.txt:orig,fix.txt:fix,fix2.txt:fix2,main-advanced.txt:advanced remote=origin:head upstream=origin push=- local=link:<root>/main/settings.local auth=- map=hop:map2
a setup failure after a successful rebase leaves the map durable and does not push|pair advance fix setup-fails|push @wt --set-upstream|1|map2|map:2+copy-failed:copy-parent/copied.txt|head=rebased ahead=2 tree=copy-parent:blocked,file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:- upstream=- push=- auth=- map=hop:map2
--no-rebase pushes the behind branch where it stands|pair advance fix|push @wt --set-upstream --no-rebase|0|-|-|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:end upstream=origin push=- auth=- map=-
an unknown flag is a usage error that pushes and rebases nothing|pair advance fix|push @wt --no-rebse|1|-|unknown:--no-rebse|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
flags before the target still make the trailing positional the pushed tree, not the checkout|pair advance fix|push --no-rebase --set-upstream @wt|0|-|-|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:end upstream=origin push=- auth=- map=-
push --help, the advertised recovery, prints the push usage|pair fix|push --help|0|usage|-|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
a second positional is a usage error|pair fix|push @wt topic|1|-|two:<wt>'"'"' and '"'"'topic|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
an empty positional is refused, not resolved to the current checkout|pair fix|push @empty|1|-|empty|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
an empty positional before a real one is still refused|pair fix|push @empty @wt|1|-|empty|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
an empty positional after a real one is a duplicate, not a silent second target|pair fix|push @wt @empty|1|-|two:<wt>'"'"' and '"'"'|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
a commit whose patch main already landed is dropped by the rebase and mapped as dropped|pair dup fix dup-main|push @wt --set-upstream|0|map-dropped|map:2|head=rebased ahead=1 tree=dup.txt:dup,file.txt:orig,fix.txt:fix remote=origin:head upstream=origin push=- auth=- map=hop:map-dropped
commits sharing one subject, partly dropped, refuse the push rather than guess which survived|pair twins twins-main|push @wt --set-upstream|1|-|ambiguous+unmapped|head=rebased ahead=1 tree=file.txt:orig,twin-a.txt:a,twin-b.txt:b remote=origin:- upstream=- push=- auth=- map=end
a push after an unmapped rewrite refuses on its record rather than publishing it|pair twins twins-main unmapped-push|push @wt --set-upstream|1|-|unmapped-retry|head=end ahead=1 tree=file.txt:orig,twin-a.txt:a,twin-b.txt:b remote=origin:- upstream=- push=- auth=- map=unmapped
a rewrite killed before its map reached disk still refuses the next push|pair advance fix killed-rewrite|push @wt --set-upstream|1|-|unmapped-retry|head=end ahead=1 tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:- upstream=- push=- auth=- map=unmapped
a whole subject group that survives beside a dropped commit still maps|pair twins dup dup-main|push @wt --set-upstream|0|map-group|map:3|head=rebased ahead=2 tree=dup.txt:dup,file.txt:orig,twin-a.txt:a,twin-b.txt:b remote=origin:head upstream=origin push=- auth=- map=hop:map-group
an issue ID names the current checkout when it is an issue worktree outside the trees base|outside fix|push TOPIC --no-rebase|0|-|-|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:end upstream=origin push=- auth=- map=-
a first push by issue ID creates the remote branch and sets its upstream|pair fix|push TOPIC --set-upstream|0|-|skip-rebase|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:end upstream=origin push=- auth=- map=-
an unobserved remote branch is not overwritten by a first push|pair fix foreign|push TOPIC --set-upstream|1|-|skip-rebase+lease-rejected|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:external upstream=- push=- auth=- map=-
a rebased push over a published branch replaces the remote under its lease|pair fix publish advance fix2|push TOPIC|0|map2|map:2|head=rebased ahead=2 tree=file.txt:orig,fix.txt:fix,fix2.txt:fix2,main-advanced.txt:advanced remote=origin:head upstream=origin push=- auth=- map=hop:map2
a remote moved after the lease was captured is not overwritten, and the rewrite it authorized stands for the retry|pair fix publish advance fix2 race|push TOPIC|1|map2|map:2+lease-rejected|head=rebased ahead=2 tree=file.txt:orig,fix.txt:fix,fix2.txt:fix2,main-advanced.txt:advanced remote=origin:external upstream=origin push=- auth=origin/topic:published:head map=hop:map2
a remote already observed to diverge is refused before any rebase|pair fix publish move-remote observe fix2|push TOPIC|1|-|not-contained|head=end ahead=2 tree=file.txt:orig,fix.txt:fix,fix2.txt:fix2 remote=origin:external upstream=origin push=- auth=- map=-
a lease fetch that fails for a reason other than a missing branch aborts the push|pair fix broken-remote|push TOPIC|1|-|fetch-failed|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
the configured bot remote takes the lease and the push|pair bot-remote fix publish advance fix2|push TOPIC|0|map2|map:2|head=rebased ahead=2 tree=file.txt:orig,fix.txt:fix,fix2.txt:fix2,main-advanced.txt:advanced remote=origin:-,bot:head upstream=bot push=- auth=- map=hop:map2
the package alone pushes through plain git|github fix standalone|push TOPIC --no-rebase --set-upstream|0|-|-|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=- upstream=- push=-C <wt> push -u origin HEAD:refs/heads/topic auth=- map=-
a sibling GitHub helper, when present, owns the git invocation|github fix with-helper|push TOPIC --no-rebase --set-upstream|0|-|-|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=- upstream=- push=-c kendex.test-github-helper=loaded -C <wt> push -u origin HEAD:refs/heads/topic auth=- map=-
a pre-push hook refusal is named as one, not as a force-with-lease conflict|pair fix hook-refuses|push TOPIC --set-upstream|1|-|skip-rebase+hook-rejected|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
must-fail: with the hook arm cut, the same refusal loses its own record|pair fix unfixed-hook|push TOPIC --set-upstream|1|-|skip-rebase+push-failed|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
keyed lines that never reach a verdict are a refusal too, the shape a hook aborts in|pair fix hook-aborts|push TOPIC --set-upstream|1|-|skip-rebase+hook-rejected|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
a clean hook leaves the remote its own rejection to explain, under the lease record|pair fix foreign hook-passes|push TOPIC --set-upstream|1|-|skip-rebase+lease-rejected|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:external upstream=- push=- auth=- map=-
a composed hook whose consumer half refuses under a clean lane verdict is not a lease conflict|pair fix hook-composed|push TOPIC --set-upstream|1|-|skip-rebase+push-failed|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
a push the pre-push chain refused after its rebase is retried, and publishes under the same lease with no second rebase|pair fix publish advance fix2 refused-rebase record-push|push TOPIC|0|-|skip-rebase|head=end ahead=2 tree=file.txt:orig,fix.txt:fix,fix2.txt:fix2,main-advanced.txt:advanced remote=origin:end upstream=origin push=-C <wt> push --force-with-lease=refs/heads/topic:<published> origin HEAD auth=- map=hop:map2-pre
a remote that moved between the refused push and its retry is still refused|pair fix publish advance fix2 refused-rebase move-remote observe|push TOPIC|1|-|not-contained|head=end ahead=2 tree=file.txt:orig,fix.txt:fix,fix2.txt:fix2,main-advanced.txt:advanced remote=origin:external upstream=origin push=- auth=origin/topic:published:end map=hop:map2-pre
a default branch that advanced between the refused push and its retry is rebased onto again, and publishes under the first lease|pair fix publish advance fix2 refused-rebase advance2 record-push|push TOPIC|0|map2|map:2|head=rebased ahead=2 tree=file.txt:orig,fix.txt:fix,fix2.txt:fix2,main-advanced.txt:advanced,main-advanced2.txt:advanced2 remote=origin:head upstream=origin push=-C <wt> push --force-with-lease=refs/heads/topic:<published> origin HEAD auth=- map=hop:map2-pre+hop:map2
a rebase conflict after a refused push drops its own pending half and keeps what that push authorized|pair fix publish advance fix2 refused-rebase conflict-main|push TOPIC|1|-|rebase-failed|head=end ahead=2 tree=file.txt:orig,fix.txt:fix,fix2.txt:fix2,main-advanced.txt:advanced remote=origin:published upstream=origin push=- auth=origin/topic:published:end map=hop:map2-pre
once that conflict is resolved by a merge, the earlier authorization publishes it under the same lease|pair fix publish advance fix2 refused-rebase conflict-main conflicted-push merge-main record-push|push TOPIC|0|-|skip-rebase|head=end ahead=3 tree=file.txt:orig,fix.txt:fix,fix2.txt:merged,main-advanced.txt:advanced remote=origin:end upstream=origin push=-C <wt> push --force-with-lease=refs/heads/topic:<published> origin HEAD auth=- map=hop:map2-pre-merged
a published branch whose rewrite went unmapped still refuses on its record, its authorization finalized|pair twins publish twins-main unmapped-push|push TOPIC|1|-|unmapped-published|head=end ahead=1 tree=file.txt:orig,twin-a.txt:a,twin-b.txt:b remote=origin:published upstream=origin push=- auth=origin/topic:published:end map=published
a restack whose map was refused leaves no authorization, and its record refuses the push before the lease names a republish|pair twins publish twins-main restack-unmapped|push TOPIC|1|-|unmapped-published|head=end ahead=1 tree=file.txt:orig,twin-a.txt:a,twin-b.txt:b remote=origin:published upstream=origin push=- auth=- map=published
a published branch whose rewrite went unmapped publishes under the same lease once its record is removed|pair twins publish twins-main unmapped-push remove-record record-push|push TOPIC|0|-|skip-rebase|head=end ahead=1 tree=file.txt:orig,twin-a.txt:a,twin-b.txt:b remote=origin:end upstream=origin push=-C <wt> push --force-with-lease=refs/heads/topic:<published> origin HEAD auth=- map=-
a bare rebase of a pushed branch is republished under the observed lease|pair fix publish advance hand-rebase record-push|push TOPIC|0|republished|skip-rebase|head=end ahead=1 tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:end upstream=origin push=-C <wt> push --force-with-lease=refs/heads/topic:<published> origin HEAD auth=- map=-
a bare rewrite also republishes when the base needs a further rebase|pair fix publish advance hand-rebase advance2 record-push|push TOPIC|0|republished-map1|map:1|head=rebased ahead=1 tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced,main-advanced2.txt:advanced2 remote=origin:head upstream=origin push=-C <wt> push --force-with-lease=refs/heads/topic:<published> origin HEAD auth=- map=hop:map1
a bare rebase cannot publish over remote work the branch lacks|pair fix publish advance hand-rebase move-remote observe record-push|push TOPIC|1|-|not-contained|head=end ahead=1 tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:external upstream=origin push=- auth=- map=-
an amended string is remote work even when only whitespace differs|pair string-fix publish advance hand-rebase amend-string observe record-push|push TOPIC|1|-|not-contained|head=end ahead=1 tree=file.txt:orig,fix.txt:message = "ab",main-advanced.txt:advanced remote=origin:external upstream=origin push=- remote-content=message = "a b" auth=- map=-
restack accepts an original head with a unique exact changed-file match|pair fix publish advance hand-rebase|original-authorized|0|-|-|head=end ahead=1 tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:published upstream=origin push=- auth=- map=-
restack refuses an original head that lacks the amended remote string|pair string-fix publish advance hand-rebase amend-string observe|original-authorized|1|-|-|head=end ahead=1 tree=file.txt:orig,fix.txt:message = "ab",main-advanced.txt:advanced remote=origin:external upstream=origin push=- remote-content=message = "a b" auth=- map=-
repeated local changes cannot prove which commit holds remote work|pair fix publish advance hand-rebase repeat-fix|push TOPIC|1|-|not-contained|head=end ahead=3 tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:published upstream=origin push=- auth=- map=-
a repeated-block edit republishes after an unrelated base update|pair repeated-base repeated-fix publish advance hand-rebase|push TOPIC|0|republished|skip-rebase|head=end ahead=1 tree=file.txt:orig,main-advanced.txt:advanced,repeated.txt:first block remote=origin:end upstream=origin push=- remote-bytes=unchanged auth=- map=-
a moved edit in repeated blocks preserves all collaborator file bytes|pair repeated-base repeated-fix publish advance hand-rebase amend-location observe record-push|push TOPIC|1|-|not-contained|head=end ahead=1 tree=file.txt:orig,main-advanced.txt:advanced,repeated.txt:first block remote=origin:external upstream=origin push=- remote-bytes=unchanged auth=- map=-
restack refuses an original head with the edit in a different repeated block|pair repeated-base repeated-fix publish advance hand-rebase amend-location observe|original-authorized|1|-|-|head=end ahead=1 tree=file.txt:orig,main-advanced.txt:advanced,repeated.txt:first block remote=origin:external upstream=origin push=- remote-bytes=unchanged auth=- map=-
a same-file base update refuses an unproved bare rewrite|pair repeated-base repeated-fix publish same-file-base hand-rebase record-push|push TOPIC|1|-|not-contained|head=end ahead=1 tree=file.txt:orig,repeated.txt:first block remote=origin:published upstream=origin push=- remote-bytes=unchanged auth=- map=-
a failed exact change comparison refuses before publication|pair fix publish advance hand-rebase diff-tree-fails|push TOPIC|1|-|not-contained|head=end ahead=1 tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:published upstream=origin push=- auth=- map=-
a remote move after the rewrite check is refused by the pinned lease|pair fix publish advance hand-rebase race-push|push TOPIC|1|-|skip-rebase+lease-rejected|head=end ahead=1 tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:external upstream=origin push=- auth=- map=-
a behind branch on a merge-queue base that merges cleanly is pushed where it stands|pair queue advance fix|push @wt --set-upstream|0|-|skip-queue|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:end upstream=origin push=- auth=- map=-
a branch on a merge-queue base that conflicts is refused toward the restack, with nothing rebased or pushed|pair queue fix2 conflict-main|push @wt --set-upstream|1|-|base-conflict|head=end ahead=1 tree=file.txt:orig,fix2.txt:fix2 remote=origin:- upstream=- push=- auth=- map=-
a merge-queue base whose rules demand an up-to-date branch keeps the rebase|pair queue-strict advance fix fix2|push @wt --set-upstream|0|map2|map:2|head=rebased ahead=2 tree=file.txt:orig,fix.txt:fix,fix2.txt:fix2,main-advanced.txt:advanced remote=origin:head upstream=origin push=- auth=- map=hop:map2
a rules read that fails keeps the rebase|pair rules-fail advance fix|push @wt --set-upstream|0|map1|map:1|head=rebased ahead=1 tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:head upstream=origin push=- auth=- map=hop:map1
a trial merge that cannot run keeps the rebase|pair queue advance fix merge-tree-fails|push @wt --set-upstream|0|map1|map:1|head=rebased ahead=1 tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:head upstream=origin push=- auth=- map=hop:map1
an inherited GH_REPO does not stand for the checkout, whose strict rule keeps the rebase|pair strict-here inherited-repo advance fix|push @wt --set-upstream|0|map1|map:1|head=rebased ahead=1 tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:head upstream=origin push=- auth=- map=hop:map1
a failed base fetch refuses the push rather than reading the branch against the stale base|pair fix advance-unseen base-fetch-fails|push @wt --set-upstream|1|-|base-fetch-failed|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
an ordinary push refuses a fetched base past the expected tip before rebase or send|pair fix advance-unseen|push @wt --expect-base @base|1|-|expected-base-moved|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
a pinned base fetch succeeds when a populated submodule origin is unreachable|pair fix unreachable-submodule|push @wt --expect-base @base --no-rebase|0|-|-|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:end upstream=origin push=- auth=- map=-
on a merge-queue base, a failed base fetch refuses rather than reading a stale clean merge|pair queue advance fix advance-unseen base-fetch-fails|push @wt --set-upstream|1|-|base-fetch-failed|head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:- upstream=- push=- auth=- map=-
'

echo "=== worktree push ==="
n=0
while IFS= read -r row; do
  [[ -n "$row" ]] || continue
  IFS='|' read -r label fixture command rc out err want_state <<<"$row"
  for field in "$label" "$fixture" "$command" "$rc" "$out" "$err" "$want_state"; do
    [[ -n "$field" ]] || { printf 'a row with an empty field asserts nothing: %s\n' "$row" >&2; exit 1; }
  done
  n=$((n + 1))
  # shellcheck disable=SC2086
  build "row-$n" $fixture
  # The state column's trailing map= carries a shape word for the record.
  want_state="${want_state% map=*} map=$(map_text "${want_state##* map=}")"
  # A rendering aid for writing rows: prints what each row produces instead of
  # asserting it. A run that asserted no row is refused after the loop.
  if [[ "${WORKTREE_TABLE_PROBE:-}" == 1 ]]; then
    printf '%s => %s\n' "$label" "$(run "$command")"
    continue
  fi
  assert_eq "$(run "$command")" "rc=$rc out=$(out_text "$out") err=$(err_text "$err") $want_state" "$label"
done <<<"$ROWS"
[[ "$((PASS + FAIL))" -gt 0 ]] || { echo "no row was asserted (a probe run renders rows instead)" >&2; exit 2; }

echo
echo "=== a checkout reads its base's rules once ==="

# The first push reads GitHub's rules for main and keeps the answer in the
# worktree's git dir. A read that failed is not kept, so the next push asks
# again; no single edit reddens that row, because the record is neither
# written for it nor read back as an answer. A record answers only for the
# branch it names. The control is a package copy whose record answers for any
# branch, which asks GitHub never.
cache_n=0
for cache_case in 'a failed read is not kept, so the second push asks GitHub again|pair rules-fail advance fix|2' \
  'a record for another branch does not answer for main|pair queue other-record advance fix|1' \
  'must-fail: with the record answering for any branch, main never asks GitHub|pair queue other-record advance fix unfixed-branch-key|0'; do
  IFS='|' read -r cache_label cache_world cache_want <<<"$cache_case"
  cache_n=$((cache_n + 1))
  # shellcheck disable=SC2086
  build "cache-$cache_n" $cache_world
  run "push @wt --set-upstream" >/dev/null
  commit_main main-advanced2.txt advanced2
  run "push @wt" >/dev/null
  assert_eq "$(grep -c '/rules/branches/' "$ROOT/gh.calls" || true)" "$cache_want" "$cache_label"
done

build guarded-local-policy pair queue advance fix
run "push @wt --expect-base @base" >/dev/null
assert_eq "$(grep -c '/rules/branches/' "$ROOT/gh.calls" || true)" 0 "a bound local repository does not ask a forge for base policy"
assert_eq "$(git -C "$WT" rev-parse HEAD^):$(remote_oid origin)" "$BASE:$(git -C "$WT" rev-parse HEAD)" \
  "a guarded local push rebases onto its bound base and sends the resulting head"

echo
echo "=== the base policy read takes the user ladder for every caller ==="

# The read applies the github skill's user-ladder pair inside its own
# substitution, so a stale GH_TOKEN yields to the keyring login whoever calls
# it. A first push to the bot remote, which holds no tracking ref, fetches it
# for the lease under the HTTPS fallback before the base policy is read: the
# queue answer skips the rebase. A bare shell that defines none of the worktree
# script's readers, as orch's base-freshness is, reads the same queue. The
# control is a package copy whose policy read lacks the pair: gh reads the
# stale token, finds the policy unverified, and the push rebases.
policy_credential() { # NAME SCRIPT
  build "policy-credential-$1" pair bot-remote queue-auth advance fix
  : >"$ROOT/credential.log"
  printf '%s rules=%s' \
    "$(export GH_TOKEN=ghp_stale KENDEX_GITHUB_GIT_HTTPS_FALLBACK=always GH_CREDENTIAL_LOG="$ROOT/credential.log"
      unset GITHUB_TOKEN GH_BOT_TOKEN
      ROW_SCRIPT="$2" run "push @wt --set-upstream")" \
    "$(awk '$2 == "api" && $3 ~ /\/rules\/branches\// { print $1 }' "$ROOT/credential.log" | paste -s -d , -)"
}
policy_bare_shell() { # NAME LIB
  build "policy-bare-$1" pair queue-auth fix
  : >"$ROOT/credential.log"
  printf 'policy=%s rules=%s' \
    "$(env -u GITHUB_TOKEN -u GH_BOT_TOKEN GH_TOKEN=ghp_stale GH_CREDENTIAL_LOG="$ROOT/credential.log" PATH="$ROW_PATH:$PATH" \
      bash -c 'source "$1"; declare -F github_read github_read_auth >&2 && exit 3; base_policy_read "$2" main; printf %s "$BASE_POLICY"' \
      policy-bare "$2" "$WT")" \
    "$(awk '$2 == "api" && $3 ~ /\/rules\/branches\// { print $1 }' "$ROOT/credential.log" | paste -s -d , -)"
}
assert_eq "$(policy_credential real "$WORKTREE_SCRIPT")" \
  "rc=0 out= err=worktree-rebase-skipped-queue: topic head=end ahead=1 tree=file.txt:orig,fix.txt:fix remote=origin:-,bot:end upstream=bot push=- auth=- map=- rules=keyring" \
  "a first push to the bot remote reads the base policy with the keyring login a stale GH_TOKEN yields to"
assert_eq "$(policy_bare_shell real "$PACKAGE_DIR/scripts/lib/base-reading.sh")" "policy=queue rules=keyring" \
  "a shell with no worktree reader reads the queue policy with the keyring login a stale GH_TOKEN yields to"

mkdir -p "$TMP_ROOT/policy-auth-mutant"
cp -R "$PACKAGE_DIR" "$TMP_ROOT/policy-auth-mutant/worktree"
cp -R "$PACKAGE_DIR/../github" "$TMP_ROOT/policy-auth-mutant/github"
policy_auth_mutant="$TMP_ROOT/policy-auth-mutant/worktree/scripts/lib/base-reading.sh"
assert_eq "$(grep -cE '^      kendex_github_(apply_selected_auth_token user|sanitize_gh_env) ' "$policy_auth_mutant")" "2" \
  "control: the policy read's user-ladder pair occurs once each"
sed -i.bak -E 's/^      kendex_github_(apply_selected_auth_token user|sanitize_gh_env) .*/      :/' "$policy_auth_mutant"
assert_eq "$(grep -cE '^      kendex_github_(apply_selected_auth_token user|sanitize_gh_env) ' "$policy_auth_mutant" || true):$(cmp -s "$policy_auth_mutant.bak" "$policy_auth_mutant" && printf unchanged || printf changed)" "0:changed" \
  "control: cutting the pair changes the library and leaves neither call"
rm -f -- "${policy_auth_mutant:?}.bak"
assert_eq "$(policy_credential mutant "$TMP_ROOT/policy-auth-mutant/worktree/scripts/worktree")" \
  "rc=0 out=rebase-map: <end> <head> err=worktree-rebase-count: 1 head=rebased ahead=1 tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced remote=origin:-,bot:head upstream=bot push=- auth=- map=rebase-hop:;rebase-map: <end> <head> rules=ghp_stale" \
  "must-fail: a push whose policy read lacks the pair takes the stale GH_TOKEN, reads the policy unverified and rebases"
echo
echo "=== rewrite recovery keeps shell syntax in the branch name inert ==="

# Git and PR authors can produce a branch name holding shell syntax. The
# owning push passes the name as data through Git's lease and refspec.
build quoted pair fix
quoted_branch='topic$(touch${IFS}pwned)'
git -C "$WT" branch -m "$quoted_branch"
(cd "$MAIN" && "$WORKTREE_SCRIPT" push "$WT" --set-upstream >/dev/null 2>&1)
commit_main main-advanced.txt advanced
git -C "$WT" rebase -q origin/main
quoted_rc=0
(cd "$MAIN" && "$WORKTREE_SCRIPT" push "$WT" >/dev/null 2>"$ROOT/quoted.err") || quoted_rc=$?
assert_eq "$quoted_rc:$([[ -e "$MAIN/pwned" || -e "$WT/pwned" ]] && printf ran || printf inert)" "0:inert" \
  "the owning push runs nothing from the branch name"
assert_eq "$(git --git-dir="$ROOT/origin.git" rev-parse -q --verify "refs/heads/$quoted_branch" 2>/dev/null || true)" \
  "$(git -C "$WT" rev-parse HEAD)" "and publishes the branch under its own name"

echo
echo "=== a record that cannot be cleared stops before the push ==="

# The record is cleared once the map is on disk, and a clear that cannot be
# performed would publish a branch whose record then refuses every push after
# it. The denial is built so the writes before it still succeed: the map file
# already exists and stays writable, so appending the record and the hop works,
# while the read-only git dir stops the clear, which has to create a temporary
# file beside it. chmod mode bits do not bind root, so the case is probed and
# skipped visibly where it cannot take effect.
build uncleared pair advance fix
uncleared_git_dir="$(git -C "$WT" rev-parse --absolute-git-dir)"
: >"$uncleared_git_dir/kendex-rebase-map"
chmod a-w "$uncleared_git_dir"
if touch "$uncleared_git_dir/.write-probe" 2>/dev/null; then
  rm -f "$uncleared_git_dir/.write-probe"
  chmod u+w "$uncleared_git_dir"
  printf '  skip  %s\n' "uncleared-record case: chmod a-w does not deny writes here (running as root?)"
else
  uncleared_rc=0
  (cd "$MAIN" && "$WORKTREE_SCRIPT" push "$WT" --set-upstream \
    >"$ROOT/uncleared.out" 2>"$ROOT/uncleared.err") || uncleared_rc=$?
  chmod u+w "$uncleared_git_dir"
  assert_eq "$uncleared_rc" "1" "a record that cannot be cleared fails the push"
  assert_eq "$(grep '^worktree-rebase-pending-uncleared:' "$ROOT/uncleared.err" | sed "s|$WT|<wt>|")" \
    "worktree-rebase-pending-uncleared: <wt>" "the refusal names the worktree whose record still stands"
  assert_eq "$(remote_oid origin)" "" "the branch was never published"
  assert_eq "$(grep -c '^rebase-unmapped: ' "$uncleared_git_dir/kendex-rebase-map" || true)" "1" \
    "and the record it could not clear is still there"
fi

echo
from_main() { (cd "$MAIN" && "$WORKTREE_SCRIPT" "$@"); }

echo "=== bound publication evidence ==="
fixture_guard="$PACKAGE_DIR/../commit-guards/scripts/pre-push"

build bound-target-fresh pair fix
git clone -q --bare -c gc.auto=0 -c maintenance.auto=false -- "$ROOT/origin.git" "$ROOT/mirror.git"
git -C "$MAIN" commit -q --allow-empty -m mirror-only
mirror_base="$(git -C "$MAIN" rev-parse HEAD)"
git -C "$MAIN" push -q "$ROOT/mirror.git" "$mirror_base:refs/heads/main"
git -C "$WT" fetch -q "$ROOT/mirror.git" '+refs/heads/main:refs/remotes/origin/main'
target="$(from_main publication-target "$WT" prepare-base)"
assert_eq "$(jq -r .base_oid <<<"$target")" "$BASE" 'target judges the bound origin base after a mirror writes the shared tracking ref'

build bound-target-default pair fix
git --git-dir="$ROOT/origin.git" update-ref refs/heads/release "$BASE"
git --git-dir="$ROOT/origin.git" symbolic-ref HEAD refs/heads/release
git -C "$MAIN" symbolic-ref refs/remotes/origin/HEAD refs/remotes/origin/main
git -C "$MAIN" update-ref refs/remotes/origin/release "$BASE"
target="$(unset WORKTREE_DEFAULT_BRANCH; from_main publication-target "$WT" prepare-base)"
assert_eq "$(jq -r .base_ref <<<"$target")" refs/remotes/origin/release 'bound default follows live remote HEAD'
git --git-dir="$ROOT/origin.git" update-ref --no-deref HEAD "$BASE"
rc=0
(unset WORKTREE_DEFAULT_BRANCH; from_main publication-target "$WT" prepare-base >"$ROOT/target.out" 2>"$ROOT/target.err") || rc=$?
assert_eq "$rc:$(sed -n 's/^\(worktree-default-branch-unknown\): .*/\1/p' "$ROOT/target.err")" \
  '1:worktree-default-branch-unknown' 'detached remote HEAD requires an explicit base setting'

build bound-target-unreadable pair fix
mkdir -p "$ROOT/bin"
cat >"$ROOT/bin/git" <<SH
#!/usr/bin/env bash
set -euo pipefail
if [[ "\$*" == *' show-ref --verify --hash refs/worktree/kendex/push-base/'* ]]; then
  : >"$ROOT/read-ref"
  exit 128
fi
exec "$REAL_GIT" "\$@"
SH
chmod +x "$ROOT/bin/git"
rc=0
PATH="$ROOT/bin:$PATH" from_main publication-target "$WT" prepare-base >"$ROOT/target.out" 2>"$ROOT/target.err" || rc=$?
[[ -f "$ROOT/read-ref" ]] || { echo 'The fetch did not reach its private ref read.' >&2; exit 2; }
remaining="$(git -C "$MAIN" for-each-ref --format='%(refname)' refs/worktree/kendex/push-base)" || exit 2
assert_eq "$rc:$remaining" '1:' 'an unread snapshot refuses and releases the fetched private ref'

build prepared-full-ref pair fix
git -C "$MAIN" tag origin/main "$END"
rc=0
prep="$(from_main push "$WT" --prepare-base 2>"$ROOT/prepare.err")" || rc=$?
base_before="$(sed -n 's/^prepared-base: .* before=\([^ ]*\) .*/\1/p' <<<"$prep")"
assert_eq "$rc:$base_before" "0:$BASE" 'standalone preparation uses the full bound base tracking ref'

for reselection in matched other-repo other-ref; do
  build "standalone-$reselection" pair fix
  prep="$(from_main push "$WT" --prepare-base 2>"$ROOT/prepare.err")"
  prepared_repo="$(sed -n 's/^prepared-base: .* repository=\([^ ]*\) .*/\1/p' <<<"$prep")"
  prepared_ref="$(sed -n 's/^prepared-base: .* base_ref=\([^ ]*\)$/\1/p' <<<"$prep")"
  send_repo="$ROOT/origin.git"
  send_ref=main
  case "$reselection" in
    other-repo)
      send_repo="$ROOT/other.git"
      git clone -q --bare -c gc.auto=0 -c maintenance.auto=false -- "$ROOT/origin.git" "$send_repo"
      git -C "$MAIN" remote set-url origin "$send_repo"
      ;;
    other-ref)
      send_ref=release
      git --git-dir="$send_repo" update-ref "refs/heads/$send_ref" "$BASE"
      export WORKTREE_DEFAULT_BRANCH="$send_ref"
      ;;
  esac
  rc=0
  if [[ "$reselection" == matched ]]; then
    from_main push "$WT" --to-base "$BASE" >"$ROOT/without-proof.out" 2>"$ROOT/without-proof.err" || rc=$?
    assert_eq "$rc:$(git --git-dir="$send_repo" rev-parse refs/heads/main)" "1:$BASE" 'standalone send requires the prepared binding'
    rc=0
  fi
  from_main push "$WT" --to-base "$BASE" --expect-repository "$prepared_repo" --expect-base-ref "$prepared_ref" \
    >"$ROOT/send.out" 2>"$ROOT/send.err" || rc=$?
  export WORKTREE_DEFAULT_BRANCH=main
  if [[ "$reselection" == matched ]]; then
    assert_eq "$rc:$(git --git-dir="$send_repo" rev-parse "refs/heads/$send_ref")" "0:$(git -C "$WT" rev-parse HEAD)" 'prepared identity admits the bound send'
  else
    assert_eq "$rc:$(git --git-dir="$send_repo" rev-parse "refs/heads/$send_ref")" "1:$BASE" "$reselection: same OID cannot replace prepared repository or branch"
  fi
done

build hosted-reuse-binding pair fix
git -C "$MAIN" merge -q --ff-only topic
printf 'first\nkeep a\nkeep b\nkeep c\nkeep d\nlast\n' >"$MAIN/file.txt"
git -C "$MAIN" commit -qam 'rebase fixture base'
git -C "$MAIN" push -q origin main
git -C "$WT" merge -q --ff-only origin/main
sed 's/^first$/published/' "$WT/file.txt" >"$ROOT/edited"
mv -- "$ROOT/edited" "$WT/file.txt"
git -C "$WT" commit -qam 'published same-file edit'
git -C "$WT" push -q -u origin HEAD:refs/heads/topic
commit_wt note.txt unpublished
sed 's/^last$/advanced/' "$MAIN/file.txt" >"$ROOT/edited"
mv -- "$ROOT/edited" "$MAIN/file.txt"
git -C "$MAIN" commit -qam 'upstream disjoint same-file edit'
git -C "$MAIN" push -q origin main
from_main create "$ISSUE" --hosted --reuse --keep-on-conflict --keep-published >"$ROOT/reuse.log" 2>&1
rc=0
from_main push "$WT" --expect-base "$(git -C "$MAIN" rev-parse origin/main)" >"$ROOT/push.log" 2>&1 || rc=$?
assert_eq "$rc:$(remote_oid origin)" "0:$(git -C "$WT" rev-parse HEAD)" 'hosted reuse keeps a publishable bound same-file rewrite lease'

for hook_row in unchanged-base item-oversized unverified-base; do
  build "native-hook-$hook_row" pair fix
  git -C "$MAIN" merge -q --ff-only topic
  git -C "$WT" config core.hooksPath "$ROOT/hooks"
  mkdir -p "$ROOT/hooks"
  dd if=/dev/zero of="$MAIN/base.bin" bs=2048 count=1 2>/dev/null
  git -C "$MAIN" add base.bin
  git -C "$MAIN" commit -qm 'existing oversized base file'
  git -C "$MAIN" push -q origin main
  git -C "$WT" merge -q --ff-only origin/main
  hook_base="$(git -C "$WT" rev-parse HEAD)"
  if [[ "$hook_row" == item-oversized ]]; then
    dd if=/dev/zero of="$WT/change.bin" bs=2048 count=1 2>/dev/null
    git -C "$WT" add change.bin
    git -C "$WT" commit -qm 'new oversized file'
  else
    commit_wt change.md small
  fi
  cat >"$ROOT/hooks/pre-push" <<HOOK
#!/usr/bin/env bash
set -euo pipefail
printf '%s\\n' 'fixture-transport: endpoint=https://fixture-user:fixture-password@example.invalid/repo' >&2
exec "$fixture_guard" "\$@"
HOOK
  chmod +x "$ROOT/hooks/pre-push"
  rc=0
  hook_options=(--expect-base "$hook_base")
  if [[ "$hook_row" == unverified-base ]]; then hook_options=(--no-rebase --record-attempt "$ROOT/attempt.json"); fi
  COMMIT_GUARDS_CHECKS=byte-ceiling COMMIT_GUARDS_BYTE_CEILING_KB=1 from_main push "$WT" "${hook_options[@]}" \
    >"$ROOT/push.out" 2>"$ROOT/push.err" || rc=$?
  case "$hook_row" in
    unchanged-base)
      assert_eq "$rc:$(remote_oid origin)" "0:$(git -C "$WT" rev-parse HEAD)" 'native hook accepts the unchanged oversized file in its verified base'
      ;;
    item-oversized)
      assert_eq "$rc:$(remote_oid origin)" '1:' 'native hook still blocks the new oversized item file'
      assert_eq "$(sed -n 's/^  git: byte-ceiling: oversized=\(change\.bin\):.*/\1/p' "$ROOT/push.err")" change.bin 'bound refusal relays the actionable hook record'
      assert_eq "$(grep -c 'fixture-password' "$ROOT/push.err" || true)" 0 'bound refusal omits credential-bearing diagnostic'
      ;;
    unverified-base)
      assert_eq "$rc:$(remote_oid origin)" '1:' 'without a verified base the native hook checks the whole tree'
      assert_eq "$(sed -n 's/^  git: byte-ceiling: oversized=\(base\.bin\):.*/\1/p' "$ROOT/push.err")" base.bin 'whole-tree refusal names the base fixture file'
      ;;
  esac
  remaining="$(git -C "$WT" for-each-ref --format='%(refname)' refs/remotes | sed -n '/^refs\/remotes\/kendex-publication-/p')" || exit 2
  assert_eq "$remaining" '' "$hook_row: temporary tracking ref is released"
done

echo
# Base transport never changes the already-validated head. The remote base
# can advance before the final fetch or during pre-push hook execution.
for race in success before-fetch during-push message-control; do
  build "base-$race" pair fix
  fold_expected_message="$(git -C "$WT" show -s --format=%B HEAD)"
  commit_wt second.txt second
  fold_tree="$(git -C "$WT" rev-parse 'HEAD^{tree}')"
  fold_old="$(git -C "$WT" rev-list "$BASE..HEAD")"
  fold_script="$WORKTREE_SCRIPT"
  fold_options=()
  if [[ "$race" != during-push ]]; then
    fold_expected_message=$'feat(ROOT-1): deliver the complete item\n\nDelivered both phases.\n\nReviewed-by: Reviewer <review@example.com>'
    printf '%s\n' "$fold_expected_message" >"$MAIN/message file"
    fold_options=(--message-file 'message file')
  fi
  if [[ "$race" == message-control ]]; then
    mkdir -p "$TMP_ROOT/fold-message-control"
    cp -R "$PACKAGE_DIR" "$TMP_ROOT/fold-message-control/worktree"
    cp -R "$PACKAGE_DIR/../github" "$TMP_ROOT/fold-message-control/github"
    fold_script="$TMP_ROOT/fold-message-control/worktree/scripts/worktree"
    assert_eq "$(grep -cF 'FOLD_MESSAGE=(-F "$PUSH_MESSAGE_FILE")' "$fold_script")" 1 "control: one supplied-message selection"
    sed -i.bak 's/FOLD_MESSAGE=(-F "$PUSH_MESSAGE_FILE")/FOLD_MESSAGE=(-C "$FOLD_FIRST")/' "$fold_script"
    assert_eq "$(cmp -s "$fold_script.bak" "$fold_script" && printf unchanged || printf changed)" changed "control: the supplied-message selection changed"
  fi
  prepared="$(cd "$MAIN" && "$fold_script" push "$WT" --prepare-base ${fold_options[@]+"${fold_options[@]}"} 2>"$ROOT/prepare.err")"
  prepared_before="$(sed -n 's/^prepared-base: .* before=\([^ ]*\) .*/\1/p' <<<"$prepared")"
  prepared_repo="$(sed -n 's/^prepared-base: .* repository=\([^ ]*\) .*/\1/p' <<<"$prepared")"
  prepared_ref="$(sed -n 's/^prepared-base: .* base_ref=\([^ ]*\)$/\1/p' <<<"$prepared")"
  prepared_head="$(git -C "$WT" rev-parse HEAD)"
  assert_eq "$(git -C "$WT" rev-parse 'HEAD^{tree}')" "$fold_tree" "$race: folding preserves the delivered tree"
  assert_eq "$(remote_oid origin)" "" "$race: preparation publishes no item branch"
  assert_eq "$(git --git-dir="$ROOT/origin.git" rev-parse main)" "$BASE" "$race: preparation publishes no base commit"
  while IFS= read -r fold_commit; do
    assert_eq "$(grep -Fx "rebase-map: $fold_commit $prepared_head" <<<"$prepared")" "rebase-map: $fold_commit $prepared_head" "$race: each item commit maps to the fold"
  done <<<"$fold_old"
  if [[ "$race" == message-control ]]; then
    control_message="$(git -C "$WT" show -s --format=%B HEAD)"
    control_detected=false
    [[ "$control_message" == "$fold_expected_message" ]] || control_detected=true
    assert_eq "$control_detected" true "must-fail: ignoring the message file rejects the supplied-message assertion"
    continue
  fi
  assert_eq "$(git -C "$WT" show -s --format=%B HEAD)" "$fold_expected_message" "$race: the selected message and trailers reach the prepared commit"
  if [[ "$race" == success ]]; then
    (cd "$MAIN" && "$WORKTREE_SCRIPT" push "$WT" --to-base "$prepared_before" \
      --expect-repository "$prepared_repo" --expect-base-ref "$prepared_ref" >"$ROOT/out" 2>"$ROOT/err")
    assert_eq "$(git --git-dir="$ROOT/origin.git" rev-parse main)" "$prepared_head" "linear publication lands the prepared commit"
    assert_eq "$(git -C "$WT" rev-parse HEAD)" "$prepared_head" "linear publication keeps the validated head"
    assert_eq "$(git -C "$WT" show -s --format=%P HEAD)" "$BASE" "linear publication retains the expected base parent"
    continue
  fi
  if [[ "$race" == before-fetch ]]; then
    commit_main advanced.txt advanced
    want_key=worktree-push-base-conflict
  else
    printf 'race\n' > "$MAIN/race"
    git -C "$MAIN" add race
    git -C "$MAIN" commit -qm race
    race_head="$(git -C "$MAIN" rev-parse HEAD)"
    # Transfer the object without updating the base before advertisement.
    git -C "$MAIN" push -q origin HEAD:refs/heads/race-object
    cat > "$MAIN/.git/hooks/pre-push" <<SH
#!/usr/bin/env bash
set -euo pipefail
git --git-dir="$ROOT/origin.git" update-ref refs/heads/main "$race_head"
SH
    chmod +x "$MAIN/.git/hooks/pre-push"
    want_key=worktree-push-base-rejected
  fi
  race_rc=0
  (cd "$MAIN" && GIT_TRACE="$ROOT/trace" "$WORKTREE_SCRIPT" push "$WT" --to-base "$prepared_before" \
    --expect-repository "$prepared_repo" --expect-base-ref "$prepared_ref" >"$ROOT/out" 2>"$ROOT/err") || race_rc=$?
  assert_eq "$race_rc" 1 "$race: base race refuses transport"
  assert_eq "$(grep "^$want_key:" "$ROOT/err" | cut -d: -f1)" "$want_key" "$race: keyed restack refusal"
  assert_eq "$(git -C "$WT" rev-parse HEAD)" "$prepared_head" "$race: transport does not rebase after validation"
  assert_eq "$(git --git-dir="$ROOT/origin.git" rev-parse main)" "$(git -C "$MAIN" rev-parse HEAD)" "$race: remote update is preserved"
  assert_eq "$(grep -c -- '--force' "$ROOT/trace" || true)" 0 "$race: no force argument reaches Git"
done

for branch_case in absent landed ancestral divergent moved denied push-url rewrites retargeted-origin alias legacy timeout grafted no-local-proof; do
  build "base-item-$branch_case" pair fix
  base_item_head="$(git -C "$WT" rev-parse HEAD)"
  base_remote="$ROOT/origin.git"
  item_before=""
  item_after=""
  case "$branch_case" in
    landed)
      item_before="$base_item_head"
      git -C "$MAIN" update-ref refs/remotes/origin/topic "$BASE"
      ;;
    ancestral) item_before="$BASE" ;;
    divergent|moved)
      git -C "$MAIN" commit -q --allow-empty -m 'remote-only work'
      item_after="$(git -C "$MAIN" rev-parse HEAD)"
      if [[ "$branch_case" == divergent ]]; then
        item_before="$item_after"
      else
        item_before="$base_item_head"
        git -C "$MAIN" push -q origin "$item_after:refs/heads/other-item"
        cat >"$MAIN/.git/hooks/pre-push" <<SH
#!/usr/bin/env bash
while read -r local_ref local_oid remote_ref remote_oid; do
  if [[ "\$local_ref" == '(delete)' && "\$remote_ref" == refs/heads/topic ]]; then
    git --git-dir="$base_remote" update-ref refs/heads/topic "$item_after" "$item_before" || exit 1
  fi
done
SH
        chmod +x "$MAIN/.git/hooks/pre-push"
      fi
      ;;
    denied)
      item_before="$base_item_head"
      item_after="$item_before"
      git --git-dir="$base_remote" config receive.denyDeletes true
      ;;
    push-url)
      item_before="$base_item_head"
      git -C "$MAIN" remote set-url --push origin "$base_remote"
      git -C "$MAIN" remote set-url origin "file://$base_remote"
      ;;
    rewrites)
      git -C "$WT" push -q "$base_remote" "$base_item_head:refs/heads/topic"
      git init -q --bare "$ROOT/other-origin.git"
      git -C "$MAIN" remote set-url --push origin item-fixture:origin
      git -C "$MAIN" config "url.$base_remote.insteadOf" item-fixture:origin
      git -C "$MAIN" config --add "url.$base_remote.insteadOf" item-fixture:fetch
      git -C "$MAIN" config "url.$ROOT/other-origin.git.insteadOf" "$base_remote"
      git -C "$MAIN" remote set-url origin item-fixture:fetch
      ;;
    retargeted-origin)
      item_before="$base_item_head"
      other_remote="$ROOT/other-origin.git"
      git init -q --bare "$other_remote"
      git --git-dir="$other_remote" config gc.auto 0
      git --git-dir="$other_remote" config maintenance.auto false
      GIT_ALLOW_PROTOCOL=file git -C "$WT" push -q "$other_remote" "$item_before:refs/heads/topic"
      # Only the bound repository advertises the ref. Both repositories have
      # the same tip, so using origin again for deletion can satisfy the lease.
      git --git-dir="$other_remote" config uploadpack.hideRefs refs/heads/topic
      cat >"$MAIN/.git/hooks/pre-push" <<SH
#!/usr/bin/env bash
set -euo pipefail
while read -r local_ref local_oid remote_ref remote_oid; do
  if [[ "\$remote_ref" == refs/heads/main ]]; then
    git -C "$WT" remote set-url --push origin "$other_remote"
  fi
done
SH
      chmod +x "$MAIN/.git/hooks/pre-push"
      ;;
    alias|legacy)
      git --git-dir="$base_remote" symbolic-ref refs/heads/topic refs/heads/main
      item_after="$base_item_head"
      if [[ "$branch_case" == legacy ]]; then
        git_shim item-read-v0
      fi
      ;;
    timeout)
      item_before="$base_item_head"
      item_after="$item_before"
      git_shim item-read-timeout
      ;;
    no-local-proof)
      item_before="$base_item_head"
      item_after="$item_before"
      git_shim item-ancestry-unsupported
      ;;
    grafted)
      item_before="$(git -C "$MAIN" commit-tree 'HEAD^{tree}' -m 'independent remote history')"
      item_after="$item_before"
      git -C "$MAIN" replace --graft "$BASE" "$item_before"
      ;;
  esac
  if [[ -n "$item_before" ]]; then
    # Push by URL so no local origin/topic tracking ref is written.
    git -C "$WT" push -q "$base_remote" "$item_before:refs/heads/topic"
  fi
  if ! git --no-lazy-fetch --version >/dev/null 2>&1; then
    item_after="$(remote_oid origin)"
    [[ "$branch_case" != alias && "$branch_case" != legacy ]] || item_after="$base_item_head"
  fi
  (cd "$MAIN" && GIT_ALLOW_PROTOCOL=file PATH="${ROW_PATH:+$ROW_PATH:}$PATH" \
    "$WORKTREE_SCRIPT" push "$WT" --to-base "$BASE" --expect-repository "$(fixture_repository_id "$base_remote")" \
      --expect-base-ref refs/remotes/origin/main >"$ROOT/out" 2>"$ROOT/err")
  assert_eq "$(remote_oid origin)" "$item_after" "$branch_case: item branch in the bound repository after cleanup"
  assert_eq "$(git --git-dir="$base_remote" rev-parse refs/heads/main)" "$base_item_head" "$branch_case: the base contains the delivered commit"
  assert_eq "$(sed -n 's/^pushed-base: .* commit=\([^ ]*\) .*/\1/p' "$ROOT/out")" "$base_item_head" "$branch_case: delivery keeps its success receipt"
  if [[ "$branch_case" == retargeted-origin ]]; then
    assert_eq "$(git -C "$WT" remote get-url --push origin)" "$other_remote" "$branch_case: named origin changed during the base send"
    assert_eq "$(remote_oid other-origin)" "$base_item_head" "$branch_case: cleanup preserves the identical tip in the other repository"
  fi
  if [[ "$branch_case" == timeout ]]; then
    assert_eq "$(grep '^worktree-push-base-item-read-failed:' "$ROOT/err")" \
      'worktree-push-base-item-read-failed: origin/topic status=124' 'cleanup timeout is reported apart from delivery'
  fi
done

for base_checkout in default detached; do
  build "base-item-$base_checkout" pair fix
  if [[ "$base_checkout" == detached ]]; then
    git -C "$MAIN" switch -q --detach
  fi
  git -C "$MAIN" commit -q --allow-empty -m 'not an item checkout'
  checkout_rc=0
  (cd "$MAIN" && "$WORKTREE_SCRIPT" push "$MAIN" --to-base "$BASE" --expect-repository "$(fixture_repository_id "$ROOT/origin.git")" \
    --expect-base-ref refs/remotes/origin/main >"$ROOT/out" 2>"$ROOT/err") || checkout_rc=$?
  assert_eq "$checkout_rc" 1 "$base_checkout: publishing requires an item branch"
  assert_eq "$(git --git-dir="$ROOT/origin.git" rev-parse refs/heads/main)" "$BASE" "$base_checkout: origin base is preserved"
done

for merge_base in contained advanced control; do
  build "prepare-merge-$merge_base" pair fix
  git -C "$MAIN" switch -q -c release "$BASE"
  git -C "$MAIN" commit -q --allow-empty -m release
  merge_side="$(git -C "$MAIN" rev-parse HEAD)"
  git -C "$MAIN" switch -q main
  git -C "$WT" merge -q -s ours --no-ff release -m 'retain release ancestry'
  merge_head="$(git -C "$WT" rev-parse HEAD)"
  commit_wt docs.txt docs
  merge_before="$(git -C "$WT" rev-parse HEAD)"
  merge_script="$WORKTREE_SCRIPT"
  if [[ "$merge_base" == advanced ]]; then
    commit_main advanced.txt advanced
  elif [[ "$merge_base" == control ]]; then
    mkdir -p "$TMP_ROOT/merge-control"
    cp -R "$PACKAGE_DIR" "$TMP_ROOT/merge-control/worktree"
    cp -R "$PACKAGE_DIR/../github" "$TMP_ROOT/merge-control/github"
    merge_script="$TMP_ROOT/merge-control/worktree/scripts/worktree"
    assert_eq "$(grep -cF 'if [[ "$BASE_PREPARE_MERGES" != 0 ]]; then' "$merge_script")" 1 "control: one merge-range refusal"
    sed -i.bak 's/if \[\[ "$BASE_PREPARE_MERGES" != 0 \]\]; then/if false; then/' "$merge_script"
    assert_eq "$(cmp -s "$merge_script.bak" "$merge_script" && printf unchanged || printf changed)" changed "control: the merge-range refusal changed"
  fi
  merge_rc=0
  (cd "$MAIN" && "$merge_script" push "$WT" --prepare-base >"$ROOT/out" 2>"$ROOT/err") || merge_rc=$?
  if [[ "$merge_base" == control ]]; then
    assert_eq "$merge_rc:$(git -C "$WT" show -s --format=%P HEAD)" "0:$BASE" \
      "must-fail: without refusal preparation replaces the merge range with one parent"
    continue
  fi
  assert_eq "$merge_rc" 1 "$merge_base: preparation refuses a merge-containing range"
  assert_eq "$(git -C "$WT" rev-parse HEAD)" "$merge_before" "$merge_base: refusal preserves the item head"
  assert_eq "$(git -C "$WT" show -s --format=%P HEAD)" "$merge_head" "$merge_base: the docs commit still follows the merge"
  assert_eq "$(git -C "$WT" show -s --format=%P "$merge_head")" "$END $merge_side" "$merge_base: both expected merge parents remain"
  assert_eq "$(git -C "$WT" status --porcelain)" "" "$merge_base: refusal leaves the tree and index clean"
  assert_eq "$(remote_oid origin)" "" "$merge_base: refusal publishes no item branch"
  assert_eq "$(git --git-dir="$ROOT/origin.git" rev-parse main)" "$(git -C "$MAIN" rev-parse HEAD)" "$merge_base: refusal preserves the remote base"
done

fold_authorization_snapshot() {
  local config="" status=0
  config="$(git -C "$WT" config --worktree --get-regexp '^kendex-restack\.')" || status=$?
  [[ "$status" == 0 || "$status" == 1 ]] || return "$status"
  LC_ALL=C sort <<<"$config"
}

for fold_history in unpublished published authorized unread; do
  build "fold-refused-$fold_history" pair fix
  commit_wt second.txt second
  if [[ "$fold_history" == published || "$fold_history" == authorized ]]; then
    git -C "$WT" push -q origin "HEAD:refs/heads/$ISSUE"
  fi
  if [[ "$fold_history" == authorized ]]; then
    commit_main advanced.txt advanced
    (cd "$MAIN" && "$WORKTREE_SCRIPT" create "$ISSUE" --restack >"$ROOT/restack.out" 2>"$ROOT/restack.err")
  fi
  fold_before="$(git -C "$WT" rev-parse HEAD)"
  fold_authorization="$(fold_authorization_snapshot)"
  fold_remote="$(remote_oid origin)"
  fold_options=()
  if [[ "$fold_history" == unread ]]; then
    fold_options=(--message-file "$ROOT/absent-message")
  else
    cat > "$MAIN/.git/hooks/pre-commit" <<'SH'
#!/usr/bin/env bash
exit 23
SH
    chmod +x "$MAIN/.git/hooks/pre-commit"
  fi
  fold_rc=0
  (cd "$MAIN" && "$WORKTREE_SCRIPT" push "$WT" --prepare-base ${fold_options[@]+"${fold_options[@]}"} >"$ROOT/out" 2>"$ROOT/err") || fold_rc=$?
  assert_eq "$fold_rc" 1 "$fold_history: a normal commit hook can refuse the fold"
  assert_eq "$(git -C "$WT" rev-parse HEAD)" "$fold_before" "$fold_history: a refused fold restores the item branch head"
  assert_eq "$(git -C "$WT" status --porcelain)" "" "$fold_history: a refused fold preserves the original work"
  fold_after_authorization="$(fold_authorization_snapshot)"
  assert_eq "$fold_after_authorization" "$fold_authorization" \
    "$fold_history: a refused fold restores the prior authorization"
  assert_eq "$(remote_oid origin)" "$fold_remote" "$fold_history: a refused fold preserves the remote branch"
  assert_eq "$(git --git-dir="$ROOT/origin.git" rev-parse main)" "$(git -C "$MAIN" rev-parse HEAD)" \
    "$fold_history: a refused fold publishes nothing"
done

echo "=== fixed candidate publication keeps declared history and native admission ==="
# Each input is produced by a caller holding a validated candidate or by
# concurrent Git activity. The control removes only the declared-base check;
# native containment still passes, so the stale declaration must detect it.
for candidate_case in first tracked explicit-upstream head-mismatch stale-base uncontained-base fetch-failed remote-work race equivalence authorized unmapped detached default claim short missing incompatible tracking-failed base-control; do
  candidate_world='pair fix fix2'
  case "$candidate_case" in
    tracked|explicit-upstream) candidate_world='pair fix publish fix2' ;;
    remote-work) candidate_world='pair fix publish fix2 move-remote observe' ;;
    race) candidate_world='pair fix publish fix2 race-push' ;;
    equivalence) candidate_world='pair fix publish advance hand-rebase fix2' ;;
    authorized) candidate_world='pair fix publish advance refused-rebase fix2' ;;
    unmapped) candidate_world='pair twins publish twins-main unmapped-push' ;;
  esac
  # shellcheck disable=SC2086
  build "candidate-$candidate_case" $candidate_world
  candidate_head="$(git -C "$WT" rev-parse HEAD)"
  candidate_base="$BASE"
  candidate_declared_head="$candidate_head"
  candidate_declared_base="$candidate_base"
  candidate_remote_before="$(remote_oid origin)"
  candidate_script="$WORKTREE_SCRIPT"
  candidate_options=()
  candidate_rc_want=1
  candidate_key=worktree-push-candidate-conflict
  candidate_tracking=origin
  case "$candidate_case" in
    first) git_shim record; candidate_rc_want=0 ;;
    tracked)
      git -C "$WT" config "branch.$ISSUE.remote" origin
      git -C "$WT" config "branch.$ISSUE.merge" refs/heads/other
      candidate_rc_want=0 ;;
    explicit-upstream)
      step bot-remote
      git -C "$MAIN" remote set-url bot "$ROOT/origin.git"
      candidate_options=(-u)
      candidate_tracking=bot
      candidate_rc_want=0 ;;
    head-mismatch) candidate_declared_head="$BASE" ;;
    stale-base|base-control)
      commit_main advanced.txt advanced
      git -C "$WT" merge -q --no-edit origin/main
      candidate_head="$(git -C "$WT" rev-parse HEAD)"
      candidate_declared_head="$candidate_head"
      candidate_key=worktree-push-candidate-base-conflict
      if [[ "$candidate_case" == base-control ]]; then
        step standalone
        candidate_script="$ROW_SCRIPT"
        candidate_from='"$oid" != "$expected_oid"'
        candidate_to='"$oid" != "$oid"'
        assert_eq "$(grep -cF "$candidate_from" "$candidate_script")" 1 "control: one declared-base comparison"
        F="$candidate_from" T="$candidate_to" awk '
          BEGIN { f = ENVIRON["F"]; t = ENVIRON["T"] }
          { i = index($0, f); if (i) $0 = substr($0, 1, i - 1) t substr($0, i + length(f)); print }
        ' "$candidate_script" >"$candidate_script.edit"
        cat "$candidate_script.edit" >"$candidate_script"
        assert_eq "$(grep -cF "$candidate_to" "$candidate_script")" 1 "control: the declared-base comparison changed"
        candidate_rc_want=0
      fi ;;
    uncontained-base)
      step queue
      commit_main advanced.txt advanced
      candidate_declared_base="$(git -C "$MAIN" rev-parse HEAD)"
      candidate_key=worktree-push-candidate-base-conflict ;;
    fetch-failed) git_shim base-fetch-fails; candidate_key=worktree-push-base-fetch-failed ;;
    remote-work) candidate_key=worktree-push-remote-uncontained ;;
    race) candidate_key=worktree-push-rejected ;;
    equivalence|authorized) candidate_rc_want=0 ;;
    unmapped) candidate_key=worktree-push-rebase-unmapped ;;
    detached) git -C "$WT" switch -q --detach; candidate_key=worktree-push-candidate-branch ;;
    default) WT="$MAIN"; candidate_head="$(git -C "$WT" rev-parse HEAD)"; candidate_declared_head="$candidate_head"; candidate_key=worktree-push-candidate-branch ;;
    claim) git -C "$WT" config --worktree kendex-worktree.checkoutMode claim; candidate_key=worktree-push-candidate-checkout ;;
    short) candidate_declared_head="${candidate_head:0:12}"; candidate_key=worktree-push-candidate-identities ;;
    missing) candidate_declared_base=""; candidate_key=worktree-push-candidate-identities ;;
    incompatible) candidate_options=(--no-rebase); candidate_key=worktree-push-candidate-options ;;
    tracking-failed) git_shim tracking-fails; candidate_key=worktree-push-candidate-tracking-failed ;;
  esac
  candidate_tree="$(git -C "$WT" rev-parse 'HEAD^{tree}')"
  candidate_parents="$(git -C "$WT" show -s --format=%P HEAD)"
  candidate_rc=0
  (cd "$MAIN" && PATH="${ROW_PATH:-$TMP_ROOT/bin}:$PATH" "$candidate_script" push "$WT" \
    --publish-candidate "$candidate_declared_head" "$candidate_declared_base" ${candidate_options[@]+"${candidate_options[@]}"} \
    >"$ROOT/candidate.out" 2>"$ROOT/candidate.err") || candidate_rc=$?
  assert_eq "$candidate_rc" "$candidate_rc_want" "$candidate_case: publication result"
  assert_eq "$(git -C "$WT" rev-parse HEAD)" "$candidate_head" "$candidate_case: candidate head unchanged"
  assert_eq "$(git -C "$WT" rev-parse 'HEAD^{tree}')" "$candidate_tree" "$candidate_case: candidate tree unchanged"
  assert_eq "$(git -C "$WT" show -s --format=%P HEAD)" "$candidate_parents" "$candidate_case: candidate parents unchanged"
  assert_eq "$(grep -c '^rebase-map:' "$ROOT/candidate.out" || true)" 0 "$candidate_case: no rewrite map"
  if [[ "$candidate_rc_want" == 0 || "$candidate_case" == tracking-failed ]]; then
    assert_eq "$(remote_oid origin)" "$candidate_head" "$candidate_case: exact declared candidate published"
    if [[ "$candidate_case" != tracking-failed ]]; then
      assert_eq "$(git -C "$WT" config "branch.$ISSUE.remote")" "$candidate_tracking" "$candidate_case: tracking remote"
      candidate_merge="refs/heads/$ISSUE"
      [[ "$candidate_case" != tracked ]] || candidate_merge=refs/heads/other
      assert_eq "$(git -C "$WT" config "branch.$ISSUE.merge")" "$candidate_merge" "$candidate_case: tracking merge"
      assert_eq "$(auth_state)" - "$candidate_case: successful publication consumes authorization"
    fi
    if [[ "$candidate_case" == first ]]; then
      candidate_send="$(cat "$ROOT/push.args")"
      candidate_pinned=false
      if [[ "$candidate_send" == *" --force-with-lease=refs/heads/$ISSUE: "* &&
            "$candidate_send" == *" $candidate_head:refs/heads/$ISSUE" ]]; then
        candidate_pinned=true
      fi
      assert_eq "$candidate_pinned" true "first: transport pins the declared OID and absent destination"
    fi
  else
    assert_eq "$(grep "^$candidate_key:" "$ROOT/candidate.err" | cut -d: -f1)" "$candidate_key" "$candidate_case: typed refusal"
    candidate_remote_want="$candidate_remote_before"
    [[ "$candidate_case" != race ]] || candidate_remote_want="$EXTERNAL"
    assert_eq "$(remote_oid origin)" "$candidate_remote_want" "$candidate_case: remote work preserved"
  fi
  if [[ "$candidate_case" == tracking-failed ]]; then
    assert_eq "$(grep "^$candidate_key:" "$ROOT/candidate.err" | cut -d: -f1)" "$candidate_key" "tracking failure reports publication already succeeded"
  elif [[ "$candidate_case" == base-control ]]; then
    assert_eq "$candidate_rc:$(remote_oid origin)" "0:$candidate_head" "must-fail: stale-base refusal assertion detects the changed comparison"
  fi
done

printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
