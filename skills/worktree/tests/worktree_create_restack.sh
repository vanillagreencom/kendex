#!/usr/bin/env bash
# `worktree create --reuse/--restack` over a rebase conflict, the guarded
# restack controls that follow a pause, and the push authorization a completed
# restack leaves behind. A row's fixture is a
# word list of steps that builds a fresh main+origin pair with its issue
# worktree and drives it to the state under test; the command then runs from
# the main checkout, and the row pins its exit status, its stdout, the tool's
# own stderr, and the worktree's state afterwards: the engine, the branch,
# the head, the commits ahead of origin/main, the index, every tracked file
# with its first line, the restack record, the remote ref and the rebase map
# the restack left in the worktree for orch's `record-push`.
set -euo pipefail
# The fixture sets its default branch without a GitHub settings read.
export WORKTREE_DEFAULT_BRANCH=main
export MSYS=winsymlinks:nativestrict
# A pre-commit hook exports GIT_DIR and GIT_INDEX_FILE, which point every git
# call below at the real repository; -C overrides neither.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
# A hosted lane exports its own state directory. Fixture readers must resolve
# their own checkout's state rather than the lane's workflow records.
unset ORCH_STATE_DIR

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/messages.sh
source "$TEST_DIR/lib/messages.sh"
# shellcheck source=lib/github-origin.sh
source "$TEST_DIR/lib/github-origin.sh"
# shellcheck source=lib/session-harness.sh
source "$TEST_DIR/lib/session-harness.sh"
PACKAGE_DIR="$(cd "$TEST_DIR/.." && pwd)"
WORKTREE_SCRIPT="${WORKTREE_SCRIPT:-$PACKAGE_DIR/scripts/worktree}"
TMP_ROOT="$(mktemp -d)" || { echo "worktree_create_restack: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "worktree_create_restack: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "worktree_create_restack: scratch=resolve-failed" >&2; exit 1; }
trap 'session_harness_stop_all; rm -rf -- "${TMP_ROOT:?}"' EXIT

# The forge, answered from the row's own fixture file at $GH_STUB_STATE: line
# one the merged pull request's head oid, line two its number, line three its
# merge commit. No file is a branch no merged pull request carries, which is
# every row that does not build one. GH_STUB_FAIL=1 is the network or auth
# error that leaves the lookup unable to answer at all.
#
# --state is honoured because the script asks two different questions of this
# command: ownership discovery asks for OPEN pull requests and must never be
# handed a merged row as though the branch were owned.
mkdir -p "$TMP_ROOT/bin"
cat >"$TMP_ROOT/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
if [[ "${GH_STUB_FAIL:-0}" == 1 ]]; then
  echo "gh: could not reach api.github.com" >&2
  exit 1
fi
if [[ -n "${PARK_ORIGIN:-}" ]]; then
  case "$1:$2" in
    pr:list)
      if [[ " $* " == *" --state open "* ]]; then
        [[ "${PARK_CASE:-}" != open ]] || printf '42\thttps://github.com/acme/widgets/pull/42\n'
        exit 0
      fi
      ;;
    api:--hostname)
      [[ "$3:$4:$5:$6" == github.com:--method:POST:repos/acme/widgets/git/refs ]]
      [[ "$7:$9" == -f:-f && "${8#ref=}" == refs/heads/recovery/* && "${10}" == sha=* ]]
      printf 'create\n' >>"$PARK_ORIGIN/../park-events"
      [[ "${PARK_CASE:-}" != readback ]] || exit 0
      git --git-dir="$PARK_ORIGIN" update-ref "${8#ref=}" "${10#sha=}" ""
      exit
      ;;
  esac
fi
state="${GH_STUB_STATE:-}"
[[ -n "$state" && -f "$state" ]] || exit 0
head=""; number=""; commit=""
{ read -r head || true; read -r number || true; read -r commit || true; } <"$state"
want_state=""
prev=""
for arg in "$@"; do
  [[ "$prev" != "--state" ]] || want_state="$arg"
  prev="$arg"
done
case "${1:-}:${2:-}" in
  pr:list) [[ "$want_state" == merged ]] && printf '%s %s\n' "$head" "$number" ;;
  pr:view) printf '%s\n' "$commit" ;;
esac
exit 0
STUB
chmod +x "$TMP_ROOT/bin/gh"
PARK_REAL_GIT="$(command -v git)"
export PARK_REAL_GIT
cat >"$TMP_ROOT/bin/git" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
# Recover-park binds the GitHub URL before transport. Once bound, route that
# endpoint to the real bare repository for Git reads and guarded writes.
if [[ -n "${PARK_ORIGIN:-}" && "$*" == *"remote get-url "*"--all origin" ]]; then
  case "${PARK_CASE:-}:$*" in
    split:*" --push "*) printf '%s\n' https://github.com/acme/other.git ;;
    *) printf '%s\n' https://github.com/acme/widgets.git ;;
  esac
  exit 0
fi
args=("$@")
if [[ -n "${PARK_ORIGIN:-}" ]]; then
  for i in "${!args[@]}"; do
    case "${args[i]}" in
      https://github.com/acme/widgets.git/kendex-worktree-push-*)
        [[ "$*" != *' ls-remote --get-url '* ]] || break
        args[i]="$PARK_ORIGIN"
        if [[ "$*" == *' ls-remote '* && "${args[i+1]:-}" == refs/heads/recovery/* && "$i" -eq $(($# - 2)) ]]; then
          printf 'readback\n' >>"$PARK_ORIGIN/../park-events"
        fi
        if [[ "${PARK_CASE:-}" == race && "$*" == *' push '* && "${args[i+1]:-}" == :refs/heads/topic ]]; then
          # Move after readback and before Git advertises the branch. The
          # ordinary receive-pack old-OID check alone cannot catch this move.
          "$PARK_REAL_GIT" --git-dir="$PARK_ORIGIN" update-ref refs/heads/topic "$PARK_NEW_OID"
          printf 'move\n' >>"$PARK_ORIGIN/../park-events"
        fi
        ;;
    esac
  done
fi
exec "$PARK_REAL_GIT" "${args[@]}"
STUB
chmod +x "$TMP_ROOT/bin/git"
export PATH="$TMP_ROOT/bin:$PATH"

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
PRE=""        # the branch tip the world was built with, before any tool step
PRE1=""       # that tip's parent
BASE=""       # origin/main at the end of the fixture
END=""        # HEAD at the end of the fixture
EXTERNAL=""   # a commit an outsider pushed to the remote branch
UNEXPECTED="" # a local rewrite no restack authorized
RESTACKED=""  # the head a completed restack authorized before a rewrite replaced it
AMENDED=""    # the authorized head's replacement before a second restack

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
  # A second tracked file no rebase here touches, so a step can dirty the
  # worktree without touching the conflicting path.
  printf 'orig\n' >"$repo/other.txt"
  git -C "$repo" add file.txt other.txt
  git -C "$repo" commit -q -m base
  printf 'WORKTREE_BASE_DIR="../trees"\n' >"$repo/.env.local"
}

# A main+origin pair whose issue worktree was created through the script.
make_pair() {
  make_repo "$MAIN"
  git init -q --bare "$ROOT/origin.git"
  git -C "$ROOT/origin.git" config gc.auto 0
  git -C "$ROOT/origin.git" config maintenance.auto false
  fixture_github_origin "$MAIN" "$ROOT/origin.git"
  git -C "$MAIN" push -q -u origin main
  (cd "$MAIN" && "$WORKTREE_SCRIPT" create "$ISSUE" >/dev/null 2>&1)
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

# A tracked name whose last byte opens a two-byte UTF-8 sequence. It sorts
# last, where a UTF-8 read of the park's name list drops it.
PARK_INCOMPLETE_NAME=$'z\xC3'

park_file() {
  printf '%s\n' "$1" line2 line3 line4 line5 line6 line7 line8 "$2"
}

park_duplicate_file() {
  printf '%s\n' begin pre1 pre2 pre3 "$1" post1 post2 post3 middle pre1 pre2 pre3 parked post1 post2 post3 end
}

build_park() {
  local variant="${1:-}" park
  make_pair
  if [[ "$variant" == duplicate ]]; then
    park_duplicate_file before >"$WT/file.txt"
  else
    park_file before bottom >"$WT/file.txt"
  fi
  if [[ "$variant" == metadata ]]; then
    printf 'binary.dat binary\n' >"$WT/.gitattributes"
    printf 'before\n' >"$WT/binary.dat"
    printf 'mode\n' >"$WT/mode.txt"
    git -C "$WT" add .gitattributes binary.dat mode.txt
  fi
  if [[ "$variant" == submodule ]]; then
    # A gitlink stores only an id. Blob ids keep the tree column readable.
    printf '[submodule "sub"]\n\tpath = sub\n\turl = ./sub\n\tignore = all\n' >"$WT/.gitmodules"
    mkdir "$WT/sub"
    git -C "$WT" add .gitmodules
    git -C "$WT" update-index --add --cacheinfo "160000,$(printf 'old\n' | git -C "$WT" hash-object -w --stdin),sub"
  fi
  git -C "$WT" commit -qam 'park predecessor'
  case "$variant" in
    insertion) { printf '%s\n' "${2:-inserted}"; park_file before bottom; } >"$WT/file.txt" ;;
    duplicate) park_duplicate_file parked >"$WT/file.txt" ;;
    newline) { printf '%s\n' parked line2 line3 line4 line5 line6 line7 line8; printf 'lowered'; } >"$WT/file.txt" ;;
    deletion) park_file parked lowered | sed 5d >"$WT/file.txt" ;;
    revert) printf 'orig\n' >"$WT/file.txt" ;;
    *) park_file parked lowered >"$WT/file.txt" ;;
  esac
  if [[ "$variant" == metadata ]]; then
    printf 'parked\n' >"$WT/binary.dat"
    chmod +x "$WT/mode.txt"
    git -C "$WT" add -u
    git -C "$WT" update-index --chmod=+x -- mode.txt
    git -C "$WT" rm -q other.txt
  fi
  printf 'feature\n' >"$WT/feature.txt"
  git -C "$WT" add file.txt feature.txt
  [[ "$variant" != mode ]] || git -C "$WT" update-index --chmod=+x -- other.txt
  [[ "$variant" != removal ]] || git -C "$WT" rm -q other.txt
  if [[ "$variant" == incomplete-utf8 ]]; then
    printf 'parked\n' >"$WT/$PARK_INCOMPLETE_NAME"
    git -C "$WT" add -- "$PARK_INCOMPLETE_NAME"
  fi
  [[ "$variant" != submodule ]] ||
    git -C "$WT" update-index --cacheinfo "160000,$(printf 'new\n' | git -C "$WT" hash-object -w --stdin),sub"
  git -C "$WT" commit -qm 'park'
  git -C "$WT" push -q origin HEAD
  park="$(git -C "$WT" rev-parse HEAD)"
  git -C "$WT" reset -q --mixed HEAD^
  if [[ "$variant" == metadata ]]; then
    git -C "$WT" add -u
    git -C "$WT" update-index --chmod=+x -- mode.txt
  fi
  git -C "$WT" commit -qam 'rebuilt deletions and replacements'
  commit_wt feature.txt feature
  commit_main main-advanced.txt advanced
  # The same contract as the installed pre-push guard: deletions can run,
  # and a branch push must offer this worktree's HEAD.
  mkdir -p "$ROOT/hooks"
  cat >"$ROOT/hooks/pre-push" <<'HOOK'
#!/usr/bin/env bash
set -eu
while read -r source oid target expected; do
  if [[ "$source" == '(delete)' ]]; then
    printf 'delete %s %s\n' "$target" "$expected" >>"$PARK_ORIGIN/../park-events"
  else
    [[ "$oid" == "$(git rev-parse HEAD)" ]] || exit 1
  fi
done
HOOK
  chmod +x "$ROOT/hooks/pre-push"
  git -C "$WT" config core.hooksPath "$ROOT/hooks"
  PRE="$park"
  PRE1="$(git -C "$WT" rev-parse "$park^")"
  PARK_ORIGIN="$ROOT/origin.git"
  export PARK_ORIGIN
}

tool() {
  (cd "$MAIN" && "$WORKTREE_SCRIPT" "$@" >/dev/null 2>&1) || true
}

remote_oid() {
  git --git-dir="$ROOT/origin.git" rev-parse -q --verify "refs/heads/$ISSUE" 2>/dev/null || true
}

# An outsider's commit on top of the remote branch: the tree it already has,
# or that tree with the named file added, and a parent the local branch never
# saw as a tip.
external_commit() {
  local old="" tree="" file="${1:-}" blob=""
  old="$(remote_oid)"
  tree="$(git --git-dir="$ROOT/origin.git" rev-parse "${old}^{tree}")"
  if [[ -n "$file" ]]; then
    blob="$(printf 'cloud\n' | git --git-dir="$ROOT/origin.git" hash-object -w --stdin)"
    tree="$({ git --git-dir="$ROOT/origin.git" ls-tree "$tree"; printf '100644 blob %s\t%s\n' "$blob" "$file"; } |
      git --git-dir="$ROOT/origin.git" mktree)"
  fi
  GIT_AUTHOR_NAME=External GIT_AUTHOR_EMAIL=external@example.com \
    GIT_COMMITTER_NAME=External GIT_COMMITTER_EMAIL=external@example.com \
    git --git-dir="$ROOT/origin.git" commit-tree "$tree" -p "$old" -m 'external movement'
}

paused_state_dir() {
  local state path
  for state in rebase-merge rebase-apply; do
    path="$(git -C "$WT" rev-parse --git-path "$state" 2>/dev/null)" || continue
    [[ "$path" == /* ]] || path="$WT/$path"
    if [[ -d "$path" ]]; then
      printf '%s\n' "$path"
      return 0
    fi
  done
  return 1
}

# The step vocabulary. The first word of a fixture builds the world; the
# rest drive it.
step() {
  case "$1" in
    park) build_park ;;
    park-insert) build_park insertion ;;
    park-insert-shortened)
      build_park insertion $'inserted\nsecond'
      commit_wt file.txt "$(printf 'inserted\n'; park_file before bottom)"
      ;;
    park-insert-neighbor)
      build_park insertion $'inserted\nsecond'
      commit_wt file.txt "$(printf 'neighboring\ninserted\n'; park_file before bottom)"
      ;;
    park-insert-replacement)
      build_park insertion $'inserted\nsecond'
      commit_wt file.txt "$(printf 'inserted\nreplacement\n'; park_file before bottom)"
      ;;
    park-insert-after-drop) commit_wt file.txt "$(printf 'inserted\nunrelated\n'; park_file before bottom)" ;;
    park-insert-unwitnessed)
      build_park insertion $'inserted\nsecond'
      git -C "$WT" reset -q --hard "$PRE1"
      commit_wt file.txt "$(printf 'inserted\nreplacement\nextra\n'; park_file before bottom)"
      commit_wt file.txt "$(printf 'inserted\nreplacement\n'; park_file before bottom)"
      commit_wt feature.txt feature
      ;;
    park-duplicate)
      build_park duplicate
      git -C "$WT" reset -q --hard "$PRE1"
      commit_wt file.txt "$(park_duplicate_file unrelated)"
      commit_wt feature.txt feature
      ;;
    park-independent)
      build_park newline
      git -C "$WT" reset -q --hard "$PRE1"
      commit_wt feature.txt feature
      git -C "$WT" checkout "$PRE" -- file.txt
      git -C "$WT" commit -qm 'rebuild parked replacements'
      ;;
    park-deletion) build_park deletion ;;
    park-deletion-restored) commit_wt file.txt "$(park_file parked lowered)" ;;
    park-deletion-replaced)
      build_park deletion
      git -C "$WT" reset -q --hard "$PRE1"
      commit_wt file.txt "$(park_file parked lowered | sed 's/^line5$/line5 # keep enabled/')"
      commit_wt feature.txt feature
      ;;
    park-feature-edited) commit_wt feature.txt edited ;;
    park-mode) build_park mode ;;
    park-submodule) build_park submodule ;;
    # The park reverts the predecessor's edit. Only main, merged as a second
    # parent, and the base under the predecessor still hold that content.
    park-revert-merged)
      build_park revert
      git -C "$WT" reset -q --hard "$PRE1"
      commit_wt feature.txt feature
      git -C "$WT" merge -q -s ours --no-edit main
      ;;
    park-missing-newline-proof)
      build_park newline
      git -C "$WT" reset -q --hard "$PRE1"
      commit_wt file.txt "$(park_file parked lowered)"
      commit_wt feature.txt feature
      ;;
    park-metadata) build_park metadata ;;
    # The rebuild omits the parked file, and the command runs under the
    # locale whose read would drop its name.
    park-incomplete-utf8)
      build_park incomplete-utf8
      rm -- "${WT:?}/$PARK_INCOMPLETE_NAME"
      FIXTURE_LC_ALL=C.UTF-8
      ;;
    park-removal-directory)
      build_park removal
      mkdir "$WT/other.txt"
      commit_wt other.txt/child child
      ;;
    # The park reverts the predecessor's edit. The branch holds the reverted
    # bytes, but reaches the predecessor only through a merged side commit.
    park-revert-side-merge)
      build_park revert
      git -C "$WT" reset -q --hard "$PRE1^"
      commit_wt feature.txt feature
      git -C "$WT" merge -q -s ours --no-edit \
        "$(git -C "$WT" commit-tree "$PRE1^{tree}" -p "$PRE1" -m 'side commit after the predecessor')"
      ;;
    park-foreign-lease|park-own-lease)
      local lease_owner=other
      # orch claims the lease with the issue in the caller's spelling.
      [[ "$1" != park-own-lease ]] || lease_owner=TOPIC
      session_harness_start "$ROOT/harness" claude
      session_harness_run "$ROOT/harness" "$MAIN" "$PACKAGE_DIR/scripts/worktree-session-guard" \
        claim "$WT" --owner "$lease_owner" --session
      ;;
    park-live)
      FIXTURE_LIVE_RUNTIME="$ROOT/live-runtime"
      printf '#!/usr/bin/env bash\nprintf "%%s\\n" "run-dir=/runs/dev-validate-1 pid=4242"\n' >"$FIXTURE_LIVE_RUNTIME"
      chmod +x "$FIXTURE_LIVE_RUNTIME"
      ;;
    park-no-github)
      local fixture_package
      fixture_package="$(cd -- "$(dirname -- "$WORKTREE_SCRIPT")/.." && pwd -P)"
      cp -R "$fixture_package" "$ROOT/worktree"
      FIXTURE_WORKTREE_SCRIPT="$ROOT/worktree/scripts/worktree"
      ;;
    park-adjacent) commit_wt file.txt "$(park_file neighboring bottom)" ;;
    park-missing)
      git -C "$WT" reset -q --hard "$PRE1"
      commit_wt feature.txt feature
      ;;
    park-predecessor-missing)
      git -C "$WT" reset -q --soft "$PRE1^"
      git -C "$WT" commit -qm 'rebuilt without the predecessor'
      ;;
    park-replaced) commit_wt file.txt "$(park_file replacement lowered)" ;;
    park-restored) commit_wt file.txt "$(park_file parked bottom)" ;;
    park-race)
      EXTERNAL="$(external_commit cloud.txt)"
      PARK_CASE=race PARK_NEW_OID="$EXTERNAL"
      export PARK_CASE PARK_NEW_OID
      ;;
    park-retry|park-collision)
      local saved="$PRE"
      [[ "$1" != park-collision ]] || saved="$PRE1"
      git --git-dir="$PARK_ORIGIN" update-ref "refs/heads/recovery/topic-park-${PRE:0:12}" "$saved"
      ;;
    park-*) PARK_CASE="${1#park-}"; export PARK_CASE ;;
    # The issue worktree and origin/main edit the same line of file.txt, so
    # a reuse rebase genuinely conflicts.
    conflict)
      make_pair
      commit_wt file.txt feature
      commit_main file.txt main-side
      ;;
    # The issue branch is published and main advanced on a file it never
    # touched: a reuse rebase is clean.
    clean)
      make_pair
      commit_wt feature.txt feature
      git -C "$WT" push -q origin "HEAD:refs/heads/$ISSUE"
      commit_main main-advanced.txt advanced
      ;;
    # The first issue commit is already represented on main with a further
    # edit; a refresh-only commit follows it. A skip drops the represented
    # commit whatever the index holds, so no row resolves it first.
    merged)
      make_pair
      commit_wt file.txt 'already merged'
      commit_wt refresh-only.txt 'refresh only'
      git -C "$WT" push -q origin "HEAD:refs/heads/$ISSUE"
      commit_main file.txt 'already merged plus main follow-up'
      ;;
    # A branch published at its creation tip, as a cloud launch pushes it
    # before the session's own commits land on the remote from another
    # machine (move-remote): this tree is an ancestor of its remote.
    cloud)
      make_pair
      git -C "$WT" push -q origin "HEAD:refs/heads/$ISSUE"
      ;;
    # An unpublished branch with one commit behind an advanced main.
    plain)
      make_pair
      commit_wt fix.txt fix
      commit_main main-advanced.txt advanced
      ;;
    # The branch already contains the advanced main, so a reuse or restack
    # rebases nothing and rewrites no commit.
    contained)
      make_pair
      commit_main main-advanced.txt advanced
      git -C "$WT" merge -q --ff-only origin/main
      commit_wt fix.txt fix
      ;;
    advance-origin)
      git clone -q --branch main -- "$ROOT/origin.git" "$ROOT/upstream"
      git -C "$ROOT/upstream" config gc.auto 0
      git -C "$ROOT/upstream" config maintenance.auto false
      printf 'upstream\n' >"$ROOT/upstream/upstream.txt"
      git -C "$ROOT/upstream" add upstream.txt
      git -C "$ROOT/upstream" -c user.name=Upstream -c user.email=upstream@example.com -c commit.gpgsign=false commit -q -m 'advance main'
      git -C "$ROOT/upstream" push -q origin main
      ;;
    offline-origin) mv -- "$ROOT/origin.git" "$ROOT/origin.offline" ;;
    secondary-work)
      git init -q --bare "$ROOT/secondary.git"
      git -C "$ROOT/secondary.git" config gc.auto 0
      git -C "$ROOT/secondary.git" config maintenance.auto false
      git -C "$MAIN" remote add secondary "$ROOT/secondary.git"
      EXTERNAL="$(external_commit cloud.txt)"
      git --git-dir="$ROOT/origin.git" push -q "$ROOT/secondary.git" "$EXTERNAL:refs/heads/$ISSUE"
      ;;
    offline-secondary) mv -- "$ROOT/secondary.git" "$ROOT/secondary.offline" ;;
    # Two branch commits under one subject, main landing the first one's patch:
    # the restack rewrites the branch and its map cannot say which of the pair
    # survived, so the completion refuses.
    twins)
      make_pair
      printf 'a\n' >"$WT/twin-a.txt"
      git -C "$WT" add twin-a.txt
      git -C "$WT" commit -q -m 'twin subject'
      printf 'b\n' >"$WT/twin-b.txt"
      git -C "$WT" add twin-b.txt
      git -C "$WT" commit -q -m 'twin subject'
      printf 'a\n' >"$MAIN/twin-a.txt"
      git -C "$MAIN" add twin-a.txt
      git -C "$MAIN" commit -q -m 'main: twin-a'
      git -C "$MAIN" push -q origin main
      ;;
    # The forge says this branch's work already landed: a pull request whose
    # head is the branch's exact tip merged into main as the commit main now
    # carries. This is the squash-merge state, where ancestry alone reports
    # merged work as pending forever.
    merged-pr)
      { git -C "$WT" rev-parse HEAD
        printf '42\n'
        git -C "$MAIN" rev-parse origin/main
      } >"$ROOT/gh-state"
      ;;
    gh-fail) GH_STUB_FAIL=1; export GH_STUB_FAIL ;;
    publish) git -C "$WT" push -q origin "HEAD:refs/heads/$ISSUE" ;;
    restack) tool create "$ISSUE" --restack ;;
    reuse) tool create "$ISSUE" --reuse ;;
    continue) tool restack continue "$ISSUE" ;;
    skip) tool restack skip "$ISSUE" ;;
    push) tool push "$ISSUE" ;;
    push-other)
      local push_rc=0 authorization
      authorization="$(restack_keys)"
      mkdir -p "$ROOT/hooks"
      printf '#!/bin/sh\nprintf "pre-push: result=1\\n"\nexit 1\n' >"$ROOT/hooks/pre-push"
      chmod +x "$ROOT/hooks/pre-push"
      git -C "$WT" config core.hooksPath "$ROOT/hooks"
      (cd "$MAIN" && "$WORKTREE_SCRIPT" push "$ISSUE" >"$ROOT/refused.out" 2>"$ROOT/refused.err") || push_rc=$?
      assert_eq "$push_rc" "1" "the unrelated pre-push hook refuses A"
      assert_eq "$(message_records <"$ROOT/refused.err" | grep '^worktree-push-hook-rejected:')" \
        "worktree-push-hook-rejected: origin/topic" "A reaches the unrelated hook"
      assert_eq "$(restack_keys)" "$authorization" "the refused push keeps A authorization"
      rm -- "$ROOT/hooks/pre-push"
      git -C "$WT" checkout -q -b interim origin/main
      push_rc=0
      (cd "$MAIN" && "$WORKTREE_SCRIPT" push "$ISSUE" >"$ROOT/interim.out" 2>"$ROOT/interim.err") || push_rc=$?
      assert_eq "$push_rc" "0" "B pushes from the same worktree"
      assert_eq "$(git --git-dir="$ROOT/origin.git" rev-parse refs/heads/interim)" \
        "$(git -C "$WT" rev-parse HEAD)" "B reaches the remote"
      git -C "$WT" checkout -q "$ISSUE"
      ;;
    retry-restack)
      local restack_rc=0
      if [[ -z "$RESTACKED" ]]; then
        RESTACKED="$(git -C "$WT" rev-parse HEAD)"
      fi
      (cd "$MAIN" && "$WORKTREE_SCRIPT" create "$ISSUE" --restack >"$ROOT/retry.out" 2>"$ROOT/retry.err") || restack_rc=$?
      assert_eq "$restack_rc" "0" "the second guarded restack succeeds"
      assert_eq "$(message_records <"$ROOT/retry.err" | grep '^worktree-restack-remote-uncontained:' || true)" \
        "" "the second guarded restack accepts the remote proof"
      ;;
    resolve)
      printf 'resolved\n' >"$WT/file.txt"
      git -C "$WT" add file.txt
      ;;
    amend-restack|amend-again)
      local content=amended
      [[ "$1" != amend-again ]] || content='amended again'
      RESTACKED="$(git -C "$WT" rev-parse HEAD)"
      printf '%s\n' "$content" >"$WT/file.txt"
      git -C "$WT" commit -qa --amend --no-edit
      AMENDED="$(git -C "$WT" rev-parse HEAD)"
      ;;
    lose-rebase-map)
      local map_file=""
      map_file="$(git -C "$WT" rev-parse --path-format=absolute --git-path kendex-rebase-map)"
      rm -- "$map_file"
      ;;
    legacy-authorization)
      git -C "$WT" config --worktree --unset-all kendex-restack.mappedHead
      ;;
    # The record of a paused restack from before token binding.
    unbind)
      git -C "$WT" config --worktree --unset-all kendex-restack.pending
      git -C "$WT" config --worktree --unset-all kendex-restack.stateToken
      rm -f "$(paused_state_dir)/kendex-restack-token"
      ;;
    tamper-token) printf 'tampered\n' >"$(paused_state_dir)/kendex-restack-token" ;;
    wrong-branch) git -C "$WT" config --worktree kendex-restack.branch unrelated-branch ;;
    advance-main) commit_main main-advanced-twice.txt 'advanced twice' ;;
    # Main takes the branch's commits as they stand, by fast-forward, so a
    # later restack has no branch commit of its own to replay.
    land)
      git -C "$WT" push -q origin "HEAD:refs/heads/main"
      git -C "$MAIN" fetch -q origin main
      git -C "$MAIN" merge -q --ff-only origin/main
      ;;
    dirty-other) printf 'edited after staging\n' >"$WT/other.txt" ;;
    raw-abort) git -C "$WT" rebase --abort ;;
    raw-quit) git -C "$WT" rebase --quit ;;
    raw-checkout) git -C "$WT" checkout -f "$ISSUE" >/dev/null 2>&1 ;;
    commit-later) commit_wt later.txt later ;;
    move-remote)
      EXTERNAL="$(external_commit)"
      git --git-dir="$ROOT/origin.git" update-ref "refs/heads/$ISSUE" "$EXTERNAL"
      ;;
    # The cloud session's own work reaching the remote branch: a commit that
    # changes the tree, which a cherry-pick replay cannot take as empty.
    cloud-push)
      EXTERNAL="$(external_commit cloud.txt)"
      git --git-dir="$ROOT/origin.git" update-ref "refs/heads/$ISSUE" "$EXTERNAL"
      ;;
    local-rewrite)
      RESTACKED="$(git -C "$WT" rev-parse HEAD)"
      UNEXPECTED="$(git -C "$WT" commit-tree "$(git -C "$WT" rev-parse 'origin/main^{tree}')" -p origin/main -m 'unexpected local rewrite')"
      git -C "$WT" reset -q --hard "$UNEXPECTED"
      ;;
    amend-unrelated)
      git -C "$WT" commit -q --amend --allow-empty -m 'amended unrelated local rewrite'
      ;;
    prune-reset)
      git -C "$WT" reflog delete 'HEAD@{1}'
      ;;
    bad-mkdirs) printf 'WORKTREE_MKDIRS="../outside"\n' >>"$MAIN/.env.local" ;;
    # A repository outside this one carrying the tool's keys; the row's
    # target and state are the outsider.
    foreign)
      WT="$ROOT/outsider"
      git init -q -b main "$WT"
      git -C "$WT" config user.email test@example.com
      git -C "$WT" config user.name Test
      printf 'outside\n' >"$WT/file.txt"
      git -C "$WT" add file.txt
      git -C "$WT" commit -q -m base
      git -C "$WT" config extensions.worktreeConfig true
      git -C "$WT" config --worktree kendex-restack.pending true
      git -C "$WT" config --worktree kendex-restack.branch main
      git -C "$WT" config --worktree kendex-restack.originalHead "$(git -C "$WT" rev-parse HEAD)"
      PRE="$(git -C "$WT" rev-parse HEAD)"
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
  PRE="" PRE1="" BASE="" END="" EXTERNAL="" UNEXPECTED="" RESTACKED="" AMENDED=""
  FIXTURE_LIVE_RUNTIME="" FIXTURE_WORKTREE_SCRIPT="" FIXTURE_LC_ALL=""
  GH_STUB_STATE="$ROOT/gh-state"
  export GH_STUB_STATE
  unset GH_STUB_FAIL PARK_ORIGIN PARK_CASE PARK_NEW_OID
  for word in "$@"; do
    step "$word"
    if [[ -z "$PRE" ]]; then
      PRE="$(git -C "$WT" rev-parse HEAD)"
      PRE1="$(git -C "$WT" rev-parse -q --verify 'HEAD~1' 2>/dev/null || true)"
    fi
  done
  BASE="$(git -C "$MAIN" rev-parse origin/main)"
  END="$(git -C "$WT" rev-parse HEAD)"
}

# --- rendering ------------------------------------------------------------------

oid_name() {
  local oid="$1"
  if [[ -z "$oid" ]]; then printf -- '-'
  elif [[ "$oid" == "$PRE" ]]; then printf 'pre'
  elif [[ "$oid" == "$BASE" ]]; then printf 'base'
  elif [[ -n "$EXTERNAL" && "$oid" == "$EXTERNAL" ]]; then printf 'external'
  elif [[ -n "$UNEXPECTED" && "$oid" == "$UNEXPECTED" ]]; then printf 'unexpected'
  elif [[ -n "$RESTACKED" && "$oid" == "$RESTACKED" ]]; then printf 'restacked'
  elif [[ "$oid" == "$(git -C "$WT" rev-parse HEAD)" ]]; then printf 'head'
  elif [[ "$oid" == "$END" ]]; then printf 'end'
  else printf '%s' "$oid"
  fi
}

# Paths and commits by their names. Git's own push report (the remote's
# path, the ref line, the rejection, its hint) is not the tool's clause and
# is dropped. The lines the tool relays from git under its "git:" prefix
# collapse to one marker, their wording being git's, except a line naming
# the conflicting path: that the relay names the path is the tool's own
# contract ("the paths Git names above"). A literal semicolon is escaped
# before the lines are joined on it.
alias_text() {
  local head head1
  head="$(git -C "$WT" rev-parse HEAD)"
  head1="$(git -C "$WT" rev-parse -q --verify 'HEAD~1' 2>/dev/null || printf 'NONE')"
  message_records |
  sed \
    -e "s|$WT|<wt>|g" \
    -e "s|$ROOT|<root>|g" \
    -e "s|$WORKTREE_SCRIPT|<worktree>|g" \
    -e "s|$head1|<head~1>|g" \
    -e "s|$head|<head>|g" \
    -e "s|${PRE1:-NONE}|<pre~1>|g" \
    -e "s|$PRE|<pre>|g" \
    -e "s|$END|<end>|g" \
    -e "s|$BASE|<base>|g" \
    -e "s|${EXTERNAL:-NONE}|<external>|g" \
    -e "s|${UNEXPECTED:-NONE}|<unexpected>|g" \
    -e "s|${RESTACKED:-NONE}|<restacked>|g" \
    -e "s|${AMENDED:-NONE}|<amended>|g" \
    -e '/^To <root>\/origin\.git$/d' \
    -e '/^error: failed to push/d' \
    -e '/^hint: /d' \
    -e "/^branch '.*' set up to track/d" \
    -e '/^ [!*+] /d' \
    -e '/^   [0-9a-f][0-9a-f]*\.\.[0-9a-f][0-9a-f]* /d' \
    -e 's|^  git: .*file\.txt.*|  git:<file.txt>|' \
    -e 's/^  git: .*/  git:.../' \
    -e 's/;/\\;/g' |
    awk 'BEGIN { prev = "" } { if ($0 ~ /^  git:/ && prev == $0) next; prev = $0; print }' |
    paste -s -d ';' -
}

worktree_head() {
  local head
  head="$(git -C "$WT" rev-parse HEAD)"
  if [[ "$head" == "$PRE" ]]; then printf 'pre'
  elif [[ "$head" == "$BASE" ]]; then printf 'base'
  elif [[ "$head" == "$END" ]]; then printf 'end'
  elif [[ -n "$EXTERNAL" && "$head" == "$EXTERNAL" ]]; then printf 'external'
  elif git -C "$WT" merge-base --is-ancestor "$BASE" "$head"; then printf 'rebased'
  else printf 'other'
  fi
}

restack_keys() {
  local marker="" key value out="" authorized=""
  marker="$(head -n 1 "$(paused_state_dir)/kendex-restack-token" 2>/dev/null || true)"
  authorized="$(git -C "$WT" config --worktree --get kendex-restack.authorizedHead 2>/dev/null || true)"
  while IFS=' ' read -r key value; do
    [[ -n "$key" ]] || continue
    key="${key#kendex-restack.}"
    case "$key" in
      expectedremoteoid) key=expected; value="$(oid_name "$value")" ;;
      originalhead) key=orig; value="$(oid_name "$value")" ;;
      baseoid) key=base; value="$(oid_name "$value")" ;;
      authorizedhead) key=authorized; value="$(oid_name "$value")" ;;
      # The consumption rows exercise the attestation. A mismatched or orphan
      # field still appears in the state and fails the row.
      mappedhead) [[ -n "$authorized" && "$authorized" == "$value" ]] && continue ;;
      statetoken)
        key=token
        if [[ -n "$marker" && "$marker" == "$value" ]]; then value=bound; else value=unbound; fi
        ;;
    esac
    out="$out,$key:$value"
  done <<<"$(git -C "$WT" config --worktree --get-regexp '^kendex-restack\.' 2>/dev/null || true)"
  printf '%s' "${out:-,-}" | cut -c2-
}

# The map a completed restack appends to the worktree's own git dir for
# orch's `record-push` to consume. Absent is the answer for every path
# that rewrote nothing, so every row pins it.
restack_map() {
  local path=""
  path="$(git -C "$WT" rev-parse --git-path kendex-rebase-map 2>/dev/null)" || { printf -- '-'; return; }
  [[ "$path" == /* ]] || path="$WT/$path"
  if [[ ! -e "$path" ]]; then printf -- '-'; return; fi
  alias_text <"$path"
}

state() {
  local engine=none branch ahead dirty tree
  paused_state_dir >/dev/null && engine=rebase
  branch="$(git -C "$WT" branch --show-current)"
  ahead="$(git -C "$WT" rev-list --count "$BASE..HEAD" 2>/dev/null || true)"
  dirty="$(git -C "$WT" status --porcelain | paste -s -d ',' -)"
  tree="$(git -C "$WT" ls-tree -r --name-only HEAD | while read -r name; do
    body="$(git -C "$WT" cat-file -p "HEAD:$name")"
    printf '%s:%s,' "$name" "${body%%$'\n'*}"
  done)"
  printf 'engine=%s branch=%s head=%s ahead=%s dirty=%s tree=%s restack=%s remote=%s map=%s' \
    "$engine" "${branch:-detached}" "$(worktree_head)" "${ahead:--}" "${dirty:--}" "${tree%,}" \
    "$(restack_keys)" "$(oid_name "$(remote_oid)")" "$(restack_map)"
}

# The command runs from the main checkout.
run() {
  local -a argv
  local rc=0 i attempt="" lease=""
  read -r -a argv <<<"$1"
  for i in "${!argv[@]}"; do
    case "${argv[i]}" in
      @outsider) argv[i]="$ROOT/outsider" ;;
      @wt) argv[i]="$WT" ;;
      @attempt) attempt="$ROOT/push-attempt.json"; argv[i]="$attempt" ;;
      @park) argv[i]="$PRE" ;;
    esac
  done
  (cd "$MAIN" && { [[ -z "$FIXTURE_LC_ALL" ]] || export LC_ALL="$FIXTURE_LC_ALL"; } && ORCH_RUNTIME_BINARY="${FIXTURE_LIVE_RUNTIME:-${ORCH_RUNTIME_BINARY:-}}" \
    "${FIXTURE_WORKTREE_SCRIPT:-$WORKTREE_SCRIPT}" "${argv[@]}" >"$ROOT/out" 2>"$ROOT/err") || rc=$?
  printf 'rc=%s out=%s err=%s ' "$rc" "$(alias_text <"$ROOT/out")" "$(alias_text <"$ROOT/err")"
  if [[ -n "$attempt" ]]; then
    lease="$(jq -r '.lease // empty' "$attempt")" || return 1
    printf 'lease=%s ' "$(oid_name "$lease")"
  fi
  state
}

# --- the expected text ----------------------------------------------------------
# Each spec word expands to the tool's whole message for that terminal path.





# The map lines one restack reports, by shape. The same text appears twice: on
# stderr under the restack's count record, and under that restack's own hop in
# the pending map file the worktree's git dir carries for
# orch's `record-push`. A shape's leading digit is how many pre-restack
# commits the count record names.
map_lines() {
  case "$1" in
    -) printf -- '-' ;;
    1) printf 'rebase-map: <pre> <head>' ;;
    1d) printf 'rebase-map: <pre> dropped' ;;
    1e) printf 'rebase-map: <end> <head>' ;;
    1p) printf 'rebase-map: <pre> <end>' ;;
    # The first hop after main took its head and advanced past it.
    1l) printf 'rebase-map: <pre> <head~1>' ;;
    # Not a hop: the record a refusing restack leaves so a later push refuses
    # too, naming the head it rewrote from.
    unmapped) printf 'rebase-unmapped: <pre>' ;;
    unmapped-head) printf 'rebase-unmapped: <head>' ;;
    unmapped-head1) printf 'rebase-unmapped: <head~1>' ;;
    1r) printf 'rebase-map: <pre> <restacked>' ;;
    1s) printf 'rebase-map: <restacked> <head>' ;;
    1a) printf 'rebase-map: <amended> <head>' ;;
    1x) printf 'rebase-map: <external> <head>' ;;
    2d) printf 'rebase-map: <pre~1> dropped;rebase-map: <pre> <head>' ;;
    2x) printf 'rebase-map: <pre> <head~1>;rebase-map: <end> <head>' ;;
    *) printf 'UNKNOWN-MAP-SPEC:%s' "$1" ;;
  esac
}

# The map file's whole content: a '+'-joined list of hop shapes, each opening
# with its own boundary line. Two hops is a worktree restacked twice before one
# push, which `record-push` must apply in order rather than as one map.
map_file_text() {
  local spec="$1"
  case "$spec" in
    -) printf -- '-' ;;
    *+*) printf '%s;%s' "$(map_file_text "${spec%%+*}")" "$(map_file_text "${spec#*+}")" ;;
    unmapped*) map_lines "$spec" ;;
    *) printf 'rebase-hop:;%s' "$(map_lines "$spec")" ;;
  esac
}

err_text() {
  local spec="$1" shape=""
  case "$spec" in
    *+*) printf '%s;%s' "$(err_text "${spec%%+*}")" "$(err_text "${spec#*+}")" ;;
    -) printf '' ;;
    map:*)
      shape="${spec#map:}"
      printf 'worktree-rebase-count: %s;%s' "${shape%%[a-z]*}" "$(map_lines "$shape")"
      ;;
    skip-rebase) printf 'worktree-rebase-skipped: topic' ;;
    fetch-failed) printf 'worktree-ownership-fetch-failed: origin' ;;
    reuse-merged) printf 'worktree-reuse-merged: <base>' ;;
    merge-unverified) printf 'worktree-merge-unverified: topic' ;;
    reuse-dirty) printf 'worktree-reuse-dirty: <wt>' ;;
    fast-forward) printf 'worktree-reuse-fast-forward: origin/topic' ;;
    fast-forward-base) printf 'worktree-reuse-fast-forward: origin/main' ;;
    skipped-remote:*) printf 'worktree-remote-unreachable: %s' "${spec#skipped-remote:}" ;;
    paused) printf 'worktree-rebase-conflicts: <wt>' ;;
    aborted) printf 'worktree-rebase-failed: <wt>' ;;
    unrebased) printf 'worktree-reuse-unrebased: <wt>' ;;
    restack-not-contained) printf 'worktree-restack-remote-uncontained: origin/topic' ;;
    park-content) printf 'worktree-park-content-unproved: <pre>' ;;
    park-foreign) printf 'worktree-lease-foreign: <wt>;worktree-guard-owner-conflict: path=<wt> owner=other;worktree-guard-lease-session-held: path=<wt> state=live' ;;
    park-live) printf 'worktree-resume-held: path=<wt> cause=run-live' ;;
    park-no-github) printf 'worktree-park-github-unavailable: github' ;;
    park-moved) printf 'worktree-park-remote-moved: origin/topic' ;;
    park-open) printf 'worktree-park-pr-open: topic' ;;
    park-unread) printf 'worktree-pr-query-failed: topic;worktree-park-pr-unread: topic' ;;
    park-split) printf 'worktree-park-origin-unbound: topic' ;;
    park-collision) printf 'worktree-park-ref-changed: topic' ;;
    park-readback) printf 'worktree-park-save-unverified: refs/heads/recovery/topic-park-%s' "${PRE:0:12}" ;;
    park-race) printf 'worktree-park-retire-unconfirmed: refs/heads/recovery/topic-park-%s' "${PRE:0:12}" ;;
    keep-mode) printf 'worktree-keep-mode-required: --keep-on-conflict' ;;
    refusal:*) printf 'worktree-restack-state: path=<wt> reason=%s' "${spec#refusal:}" ;;
    conflicts) printf 'worktree-restack-conflicts: file.txt' ;;
    unstaged) printf 'worktree-restack-unstaged: other.txt' ;;
    orphan-moved) printf 'worktree-restack-orphan-moved: <wt>' ;;
    unreattachable) printf 'worktree-restack-reattach-failed: <wt>' ;;
    remote-moved) printf 'worktree-restack-remote-moved: origin/topic' ;;
    setup-warning) printf 'worktree-config-path-invalid: WORKTREE_MKDIRS=../outside;worktree-restack-setup-failed: <wt>' ;;
    ambiguous) printf 'worktree-rebase-map-ambiguous: twin subject' ;;
    map-unreadable) printf 'worktree-restack-map-unreadable: <wt>' ;;
    pending-standing) printf 'worktree-rebase-pending-standing: <pre>' ;;
    lease-rejected) printf 'worktree-push-rejected: origin/topic' ;;
    not-contained) printf 'worktree-push-remote-uncontained: origin/topic' ;;
    *) printf 'UNKNOWN-ERR-SPEC:%s' "$spec" ;;
  esac
}

out_text() {
  case "$1" in
    -) printf '' ;;
    wt) printf '<wt>' ;;
    completed) printf 'worktree-restack-complete: <wt>' ;;
    aborted) printf 'worktree-restack-aborted: <wt>' ;;
    cleared) printf 'worktree-restack-cleared: <wt>' ;;
    park) printf 'worktree-park-recovered: recovery/topic-park-%s' "${PRE:0:12}" ;;
    *) printf 'UNKNOWN-OUT-SPEC:%s' "$1" ;;
  esac
}

# --- the rows ---------------------------------------------------------------------
# label|fixture|command|rc|out|err|state
ROWS='--reuse over a conflict aborts the rebase and names both recovery paths|conflict|create topic --reuse|1|-|aborted|engine=none branch=topic head=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
--keep-on-conflict over a conflict aborts the rebase and hands the tree back on its pre-rebase head|conflict|create topic --reuse --keep-on-conflict|76|wt|unrebased|engine=none branch=topic head=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
guarded reuse refuses a paused restack and preserves the conflict|conflict restack|create topic --reuse --keep-on-conflict|76|wt|refusal:pending-restack+unrebased|engine=rebase branch=detached head=base ahead=0 dirty=UU file.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:-,orig:pre,base:base,pending:true,token:bound remote=- map=unmapped
guarded dirty reuse refuses when a separate clone advanced origin past the cached base|contained dirty-other advance-origin|create topic --reuse --keep-on-conflict|76|wt|reuse-dirty+unrebased|engine=none branch=topic head=pre ahead=1 dirty= M other.txt tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced,other.txt:orig restack=- remote=- map=-
guarded dirty reuse refuses when origin cannot be fetched|contained dirty-other offline-origin|create topic --reuse --keep-on-conflict|1|-|fetch-failed|engine=none branch=topic head=pre ahead=1 dirty= M other.txt tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced,other.txt:orig restack=- remote=- map=-
guarded reuse fast-forwards a clean published branch with no commits beyond main|cloud advance-main|create topic --reuse --keep-on-conflict --keep-published|0|wt|fast-forward-base|engine=none branch=topic head=base ahead=0 dirty=- tree=file.txt:orig,main-advanced-twice.txt:advanced twice,other.txt:orig restack=- remote=pre map=-
guarded reuse keeps the published head when a secondary with its own work is unavailable|cloud advance-main secondary-work offline-secondary|create topic --reuse --keep-on-conflict --keep-published|0|wt|skipped-remote:secondary|engine=none branch=topic head=pre ahead=0 dirty=- tree=file.txt:orig,other.txt:orig restack=- remote=pre map=-
--keep-on-conflict with --restack is refused before any mutation, even beside --reuse|conflict|create topic --reuse --restack --keep-on-conflict|1|-|keep-mode|engine=none branch=topic head=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
--keep-on-conflict without --reuse is refused before any mutation|conflict|create topic --keep-on-conflict|1|-|keep-mode|engine=none branch=topic head=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
a merged branch is kept as it stands and rebased by nothing|conflict merged-pr|create topic --reuse|0|wt|reuse-merged|engine=none branch=topic head=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
--restack on a merged branch refuses rather than pausing in a conflict with its own merge|conflict merged-pr|create topic --restack|1|-|reuse-merged|engine=none branch=topic head=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
a merge lookup that cannot answer is recorded and the rebase still runs|conflict gh-fail|create topic --reuse|1|-|merge-unverified+aborted|engine=none branch=topic head=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
--restack over a published branch pauses in the conflict with a bound token|conflict publish|create topic --restack|1|-|paused|engine=rebase branch=detached head=base ahead=0 dirty=UU file.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:pre,orig:pre,base:base,pending:true,token:bound remote=pre map=unmapped
--restack over an unpublished branch pauses with no remote lease|conflict|create topic --restack|1|-|paused|engine=rebase branch=detached head=base ahead=0 dirty=UU file.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:-,orig:pre,base:base,pending:true,token:bound remote=- map=unmapped
a paused restack from before token binding is refused|conflict publish restack unbind|restack continue topic|1|-|refusal:pending-marker-missing|engine=rebase branch=detached head=base ahead=0 dirty=UU file.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:pre,orig:pre,base:base remote=pre map=unmapped
a tampered sequencer token is refused|conflict publish restack tamper-token|restack continue topic|1|-|refusal:token-mismatch|engine=rebase branch=detached head=base ahead=0 dirty=UU file.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:pre,orig:pre,base:base,pending:true,token:unbound remote=pre map=unmapped
a record naming another branch is refused|conflict publish restack wrong-branch|restack skip topic|1|-|refusal:rebase-mismatch|engine=rebase branch=detached head=base ahead=0 dirty=UU file.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:unrelated-branch,expected:pre,orig:pre,base:base,pending:true,token:bound remote=pre map=unmapped
continue over an unresolved conflict reports the conflict, not unstaged changes|conflict restack|restack continue topic|1|-|conflicts|engine=rebase branch=detached head=base ahead=0 dirty=UU file.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:-,orig:pre,base:base,pending:true,token:bound remote=- map=unmapped
continue over a clean index with unstaged changes names them and offers no skip|conflict restack resolve dirty-other|restack continue topic|1|-|unstaged|engine=rebase branch=detached head=base ahead=0 dirty=M  file.txt, M other.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:-,orig:pre,base:base,pending:true,token:bound remote=- map=unmapped
continue completes the resolved restack and authorizes its exact head|conflict publish restack resolve|restack continue topic|0|completed|map:1|engine=none branch=topic head=rebased ahead=1 dirty=- tree=file.txt:resolved,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:head remote=pre map=1
an unpublished completion leaves no push authorization|conflict restack resolve|restack continue topic|0|completed|map:1|engine=none branch=topic head=rebased ahead=1 dirty=- tree=file.txt:resolved,other.txt:orig restack=- remote=- map=1
push after a completed restack publishes the head with the original lease|conflict publish restack resolve continue|push topic|0|-|skip-rebase|engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:resolved,other.txt:orig restack=- remote=head map=1
push of B preserves A authorization after a hook refusal so A can restack and publish|conflict publish restack resolve continue push-other advance-main retry-restack|push topic|0|-|skip-rebase|engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:resolved,main-advanced-twice.txt:advanced twice,other.txt:orig restack=- remote=head map=1r+1s
push after amending a resolved restack can prove a legacy authorization from its map|conflict publish restack resolve continue legacy-authorization amend-restack|push topic --record-attempt @attempt|0|-|skip-rebase|lease=pre engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:amended,other.txt:orig restack=- remote=head map=1r
a resolved and amended restack can restack again and push with the original lease|conflict publish restack resolve continue amend-restack advance-main retry-restack|push topic --record-attempt @attempt|0|-|skip-rebase|lease=pre engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:amended,main-advanced-twice.txt:advanced twice,other.txt:orig restack=- remote=head map=1r+1a
a resolved and amended restack can restack and push after map consumption|conflict publish restack resolve continue amend-restack lose-rebase-map advance-main retry-restack amend-again lose-rebase-map|push topic --record-attempt @attempt|0|-|skip-rebase|lease=pre engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:amended again,main-advanced-twice.txt:advanced twice,other.txt:orig restack=- remote=head map=-
push after amending a resolved restack keeps the old lease when the remote moves|conflict publish restack resolve continue amend-restack cloud-push|push topic --record-attempt @attempt|1|-|skip-rebase+lease-rejected|lease=pre engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:amended,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:restacked remote=external map=1r
restack after amending a resolved restack refuses new remote work and keeps the prior record|conflict publish restack resolve continue amend-restack cloud-push advance-main|create topic --restack|1|-|restack-not-contained|engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:amended,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:restacked remote=external map=1r
restack refuses an amend of an unrelated reset and keeps the prior record|clean restack local-rewrite amend-unrelated advance-main|create topic --restack|1|-|restack-not-contained|engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:orig,main-advanced.txt:advanced,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:restacked remote=pre map=1r
restack refuses an amend when a pruned reset hides its predecessor|clean restack local-rewrite amend-unrelated prune-reset advance-main|create topic --restack|1|-|restack-not-contained|engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:orig,main-advanced.txt:advanced,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:restacked remote=pre map=1r
push after amending a resolved restack requires map evidence|conflict publish restack resolve continue legacy-authorization amend-restack lose-rebase-map|push topic|1|-|not-contained|engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:amended,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:restacked remote=pre map=-
a completed restack cannot be controlled again|conflict publish restack resolve continue push|restack continue topic|1|-|refusal:no-paused-state|engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:resolved,other.txt:orig restack=- remote=head map=1
skip over a conflict drops that commit and completes|conflict publish restack|restack skip topic|0|completed|map:1d|engine=none branch=topic head=base ahead=0 dirty=- tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:base remote=pre map=1d
skip drops the represented commit and replays the refresh-only commit|merged restack|restack skip topic|0|completed|map:2d|engine=none branch=topic head=rebased ahead=1 dirty=- tree=file.txt:already merged plus main follow-up,other.txt:orig,refresh-only.txt:refresh only restack=remote:origin,branch:topic,expected:pre,authorized:head remote=pre map=2d
abort restores the pre-restack branch and clears the record|conflict publish restack|restack abort topic|0|aborted|-|engine=none branch=topic head=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=pre map=-
a clean restack authorizes its rewritten head|clean|create topic --restack|0|wt|map:1|engine=none branch=topic head=rebased ahead=1 dirty=- tree=feature.txt:feature,file.txt:orig,main-advanced.txt:advanced,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:head remote=pre map=1
a clean restack over a two-commit branch maps every rewritten commit|clean commit-later|create topic --restack|0|wt|map:2x|engine=none branch=topic head=rebased ahead=2 dirty=- tree=feature.txt:feature,file.txt:orig,later.txt:later,main-advanced.txt:advanced,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:head remote=pre map=2x
a second clean restack rewrites the authorized head and keeps the lease|clean restack advance-main|create topic --restack|0|wt|map:1e|engine=none branch=topic head=rebased ahead=1 dirty=- tree=feature.txt:feature,file.txt:orig,main-advanced-twice.txt:advanced twice,main-advanced.txt:advanced,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:head remote=pre map=1p+1e
continue on a record whose rebase was aborted by hand is refused|conflict restack raw-abort|restack continue topic|1|-|refusal:no-paused-state|engine=none branch=topic head=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=remote:origin,branch:topic,expected:-,orig:pre,base:base,pending:true,token:unbound remote=- map=unmapped-head
abort on a record whose rebase was aborted by hand clears the record|conflict restack raw-abort|restack abort topic|0|cleared|-|engine=none branch=topic head=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
abort on a record whose branch moved after the hand abort is refused|conflict restack raw-abort commit-later|restack abort topic|1|-|orphan-moved|engine=none branch=topic head=end ahead=2 dirty=- tree=file.txt:feature,later.txt:later,other.txt:orig restack=remote:origin,branch:topic,expected:-,orig:pre,base:base,pending:true,token:unbound remote=- map=unmapped-head1
continue with HEAD checked out off the recorded base is refused|conflict restack raw-checkout|restack continue topic|1|-|refusal:base-mismatch|engine=rebase branch=topic head=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=remote:origin,branch:topic,expected:-,orig:pre,base:base,pending:true,token:bound remote=- map=unmapped-head
abort with HEAD checked out off the recorded base restores the branch|conflict restack raw-checkout|restack abort topic|0|aborted|-|engine=none branch=topic head=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
abort after a hand quit refuses to force the checkout over the unmerged index|conflict restack raw-quit|restack abort topic|1|-|unreattachable|engine=none branch=detached head=base ahead=0 dirty=UU file.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:-,orig:pre,base:base,pending:true,token:unbound remote=- map=unmapped
a foreign repository carrying the keys is refused and untouched|conflict foreign|restack abort @outsider|1|-|refusal:unregistered|engine=none branch=main head=pre ahead=- dirty=- tree=file.txt:outside restack=pending:true,branch:main,orig:pre remote=- map=-
remote movement while paused refuses continue and leaves the remote alone|conflict publish restack resolve move-remote|restack continue topic|1|-|remote-moved|engine=rebase branch=detached head=base ahead=0 dirty=M  file.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:pre,orig:pre,base:base,pending:true,token:bound remote=external map=unmapped
abort succeeds under a setup config that no longer applies|conflict publish restack resolve move-remote bad-mkdirs|restack abort topic|0|aborted|setup-warning|engine=none branch=topic head=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=external map=-
remote movement after authorization fails the exact lease|clean restack move-remote|push topic|1|-|skip-rebase+lease-rejected|engine=none branch=topic head=end ahead=1 dirty=- tree=feature.txt:feature,file.txt:orig,main-advanced.txt:advanced,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:head remote=external map=1
a local rewrite is not covered by prior authorization|clean restack local-rewrite|push topic|1|-|not-contained|engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:orig,main-advanced.txt:advanced,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:restacked remote=pre map=1r
a rebuilt park is saved before the guarded retire, restack and republish|park|recover-park topic @park|0|park|-|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=- map=-
a later commit that replaces a rebuilt parked line is refused|park park-replaced|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=4 dirty=- tree=feature.txt:feature,file.txt:replacement,other.txt:orig restack=- remote=pre map=-
a rebuilt pure insertion survives at its original location|park-insert|recover-park topic @park|0|park|-|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:inserted,other.txt:orig restack=- remote=- map=-
a later commit that drops one line of a two-line park insertion is refused|park-insert-shortened|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=4 dirty=- tree=feature.txt:feature,file.txt:inserted,other.txt:orig restack=- remote=pre map=-
an unrelated insertion cannot mask an earlier drop|park-insert-shortened park-insert-after-drop|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=5 dirty=- tree=feature.txt:feature,file.txt:inserted,other.txt:orig restack=- remote=pre map=-
a replacement block never committed with the parked text cannot prove it|park-insert-unwitnessed|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=4 dirty=- tree=feature.txt:feature,file.txt:inserted,other.txt:orig restack=- remote=pre map=-
a neighboring insertion cannot mask a drop in the same commit|park-insert-neighbor|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=4 dirty=- tree=feature.txt:feature,file.txt:neighboring,other.txt:orig restack=- remote=pre map=-
a later replacement within a rebuilt multiline insertion is refused|park-insert-replacement|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=4 dirty=- tree=feature.txt:feature,file.txt:inserted,other.txt:orig restack=- remote=pre map=-
a duplicate outside the park span cannot prove recovery|park-duplicate|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:begin,other.txt:orig restack=- remote=pre map=-
park edits can be rebuilt independently in different commits|park-independent|recover-park topic @park|0|park|-|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=- map=-
a rebuilt park deletion recovers|park-deletion|recover-park topic @park|0|park|-|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=- map=-
a later commit that restores a parked deletion is refused|park-deletion park-deletion-restored|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=4 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
a replacement line cannot prove a parked deletion|park-deletion-replaced|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
a later edit of a rebuilt parked new file is refused|park park-feature-edited|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=4 dirty=- tree=feature.txt:edited,file.txt:parked,other.txt:orig restack=- remote=pre map=-
a rebuild without the parked mode change is refused|park-mode|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
an ignore-all submodule setting cannot hide a gitlink the rebuild kept at its old pointer|park-submodule|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=3 dirty=- tree=.gitmodules:[submodule "sub"],feature.txt:feature,file.txt:parked,other.txt:orig,sub:old restack=- remote=pre map=-
a parked revert reached only through a merged parent or the base is refused|park-revert-merged|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:before,other.txt:orig restack=- remote=pre map=-
a rebuild that omits a parked name ending mid-character is refused under a UTF-8 locale|park-incomplete-utf8|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
a directory at a path the park deleted is refused|park-removal-directory|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=4 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt/child:child restack=- remote=pre map=-
a head holding the park is refused when it reaches the predecessor only through a merged side commit|park-revert-side-merge|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=4 dirty=- tree=feature.txt:feature,file.txt:orig,other.txt:orig restack=- remote=pre map=-
a newline cannot prove a park that lacked a final newline|park-missing-newline-proof|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
exact binary, mode and deletion changes carry a park|park-metadata|recover-park topic @park|0|park|-|engine=none branch=topic head=end ahead=3 dirty=- tree=.gitattributes:binary.dat binary,binary.dat:parked,feature.txt:feature,file.txt:parked,mode.txt:mode restack=- remote=- map=-
a live foreign lease refuses park recovery by path|park park-foreign-lease|recover-park @wt @park|75|-|park-foreign|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
an owning lane lease that spells the issue in upper case admits park recovery|park park-own-lease|recover-park @wt @park|0|park|-|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=- map=-
active validation refuses park recovery|park park-live|recover-park topic @park|75|-|park-live|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
standalone park recovery names its missing GitHub skill|park park-no-github|recover-park topic @park|1|-|park-no-github|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
a neighboring edit cannot prove a dropped park insertion|park-insert park-adjacent|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=4 dirty=- tree=feature.txt:feature,file.txt:neighboring,other.txt:orig restack=- remote=pre map=-
a park with only its added file rebuilt is refused|park park-missing|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=2 dirty=- tree=feature.txt:feature,file.txt:before,other.txt:orig restack=- remote=pre map=-
a rebuilt park without its predecessor is refused|park park-predecessor-missing|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=1 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
a later commit that restores one park hunk is refused|park park-restored|recover-park topic @park|1|-|park-content|engine=none branch=topic head=end ahead=4 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
a rebuilt park with an open PR is refused|park park-open|recover-park topic @park|1|-|park-open|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
a rebuilt park is kept when GitHub cannot read PRs|park gh-fail|recover-park topic @park|1|-|park-unread|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
a rebuilt park refuses a tip already advanced on origin|park cloud-push|recover-park topic @park|1|-|park-moved|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=external map=-
a rebuilt park refuses a push destination distinct from the forge|park park-split|recover-park topic @park|1|-|park-split|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
a retry reuses the exact saved park ref|park park-retry|recover-park topic @park|0|park|-|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=- map=-
a conflicting saved ref is kept and blocks retirement|park park-collision|recover-park topic @park|1|-|park-collision|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
an unverified ref create leaves the remote park branch alone|park park-readback|recover-park topic @park|1|-|park-readback|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=pre map=-
movement during the delete keeps both the backup and the new remote work|park park-race|recover-park topic @park|1|-|park-race|engine=none branch=topic head=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:parked,other.txt:orig restack=- remote=external map=-
clean reuse rebases onto the advanced main and prints the path|plain|create topic --reuse|0|wt|map:1|engine=none branch=topic head=rebased ahead=1 dirty=- tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced,other.txt:orig restack=- remote=- map=1
--keep-on-conflict over a clean rebase rebases as --reuse does|plain|create topic --reuse --keep-on-conflict|0|wt|map:1|engine=none branch=topic head=rebased ahead=1 dirty=- tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced,other.txt:orig restack=- remote=- map=1
--keep-on-conflict over uncommitted work on a head without the advanced main hands the tree back unrebased|plain dirty-other|create topic --reuse --keep-on-conflict|76|wt|reuse-dirty+unrebased|engine=none branch=topic head=pre ahead=1 dirty= M other.txt tree=file.txt:orig,fix.txt:fix,other.txt:orig restack=- remote=- map=-
--keep-on-conflict over a clean tree at its published head rebases it onto the advanced main|clean|create topic --reuse --keep-on-conflict|0|wt|map:1|engine=none branch=topic head=rebased ahead=1 dirty=- tree=feature.txt:feature,file.txt:orig,main-advanced.txt:advanced,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:head remote=pre map=1
--keep-on-conflict over uncommitted work on a head that contains main exits 0|contained dirty-other|create topic --reuse --keep-on-conflict|0|wt|reuse-dirty|engine=none branch=topic head=pre ahead=1 dirty= M other.txt tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced,other.txt:orig restack=- remote=- map=-
reuse over a clean tree behind its remote fast-forwards to the remote and keeps that head unrebased over the advanced main|cloud move-remote advance-main|create topic --reuse|0|wt|fast-forward|engine=none branch=topic head=external ahead=1 dirty=- tree=file.txt:orig,other.txt:orig restack=- remote=external map=-
reuse over a clean tree at its published head keeps it unrebased over the advanced main|clean|create topic --reuse|0|wt|-|engine=none branch=topic head=pre ahead=1 dirty=- tree=feature.txt:feature,file.txt:orig,other.txt:orig restack=- remote=pre map=-
--reuse --replay over a clean tree behind its remote fast-forwards to the remote, then replays onto the advanced main|cloud cloud-push advance-main|create topic --reuse --replay|0|wt|fast-forward+map:1x|engine=none branch=topic head=rebased ahead=1 dirty=- tree=cloud.txt:cloud,file.txt:orig,main-advanced-twice.txt:advanced twice,other.txt:orig restack=remote:origin,branch:topic,expected:external,authorized:head remote=external map=1x
--restack over a clean tree behind its remote fast-forwards to the remote, then rebases onto the advanced main|cloud move-remote advance-main|create topic --restack|0|wt|fast-forward+map:1x|engine=none branch=topic head=rebased ahead=1 dirty=- tree=file.txt:orig,main-advanced-twice.txt:advanced twice,other.txt:orig restack=remote:origin,branch:topic,expected:external,authorized:head remote=external map=1x
dirty reuse refreshes the worktree without rebasing its uncommitted work|plain dirty-other|create topic --reuse|0|wt|reuse-dirty|engine=none branch=topic head=pre ahead=1 dirty= M other.txt tree=file.txt:orig,fix.txt:fix,other.txt:orig restack=- remote=- map=-
--restack with nothing to rebase is a no-op|plain reuse|create topic --restack|0|wt|-|engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced,other.txt:orig restack=- remote=- map=1
a restack over a base the branch already contains rewrites nothing and leaves no map|contained|create topic --restack|0|wt|-|engine=none branch=topic head=pre ahead=1 dirty=- tree=file.txt:orig,fix.txt:fix,main-advanced.txt:advanced,other.txt:orig restack=- remote=- map=-
a restack of a branch with no commits onto an advanced main moves it and leaves no map|cloud advance-main|create topic --restack|0|wt|-|engine=none branch=topic head=base ahead=0 dirty=- tree=file.txt:orig,main-advanced-twice.txt:advanced twice,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:base remote=pre map=-
a restack that replays no commit after a live hop adds no hop|clean restack land advance-main|create topic --restack|0|wt|-|engine=none branch=topic head=base ahead=0 dirty=- tree=feature.txt:feature,file.txt:orig,main-advanced-twice.txt:advanced twice,main-advanced.txt:advanced,other.txt:orig restack=remote:origin,branch:topic,expected:pre,authorized:base remote=pre map=1l
a restack whose map cannot be derived records the rewrite for a later push to refuse on|twins|create topic --restack|1|-|ambiguous+map-unreadable|engine=none branch=topic head=rebased ahead=1 dirty=- tree=file.txt:orig,other.txt:orig,twin-a.txt:a,twin-b.txt:b restack=- remote=- map=unmapped
a second rewrite refuses while the first one is still unresolved|twins restack advance-main|create topic --reuse|1|-|pending-standing|engine=none branch=topic head=end ahead=1 dirty=- tree=file.txt:orig,other.txt:orig,twin-a.txt:a,twin-b.txt:b restack=- remote=- map=unmapped
'

echo "=== worktree create reuse rebase-conflict recovery ==="
n=0
while IFS='|' read -r label fixture command rc out err want_state; do
  [[ -n "$label$fixture$command$rc$out$err$want_state" ]] || continue
  n=$((n + 1))
  # shellcheck disable=SC2086
  build "row-$n" $fixture
  # The state column's trailing map= carries a hop-shape list, expanded here
  # from the same renderer the err column's map: spec draws its lines from.
  want_state="${want_state% map=*} map=$(map_file_text "${want_state##* map=}")"
  assert_eq "$(run "$command")" "rc=$rc out=$(out_text "$out") err=$(err_text "$err") $want_state" "$label"
  if [[ "${command%% *}" == recover-park ]]; then
    backup_ref="refs/heads/recovery/topic-park-${PRE:0:12}"
    backup_oid="$(git --git-dir="$PARK_ORIGIN" rev-parse -q --verify "$backup_ref" || true)"
    park_events="$(cat "$ROOT/park-events" 2>/dev/null || true)"
    delete_event="delete refs/heads/topic $PRE"
    case "$fixture:$err" in
      'park park-retry:-')
        assert_eq "$backup_oid" "$PRE" "$label keeps the existing backup"
        assert_eq "$park_events" "readback"$'\n'"$delete_event" "$label does not recreate the ref"
        ;;
      *:-)
        assert_eq "$backup_oid" "$PRE" "$label saves the full park SHA"
        assert_eq "$park_events" "create"$'\n'"readback"$'\n'"$delete_event" "$label reads back before the hook runs"
        ;;
      *:park-race)
        assert_eq "$backup_oid" "$PRE" "$label saves the full park SHA"
        assert_eq "$park_events" "create"$'\n'"readback"$'\n'"move" "$label never sends a stale deletion"
        ;;
      *:park-collision)
        assert_eq "$backup_oid" "$PRE1" "$label leaves a distinct backup untouched"
        assert_eq "$park_events" "" "$label makes no remote write"
        ;;
      *:park-readback)
        assert_eq "$backup_oid" "" "$label observes a missing backup"
        assert_eq "$park_events" "create"$'\n'"readback" "$label never starts the delete"
        ;;
      *)
        assert_eq "$backup_oid" "" "$label creates no backup"
        assert_eq "$park_events" "" "$label makes no remote write"
        ;;
    esac
    case "$fixture" in *' park-foreign-lease'|*' park-own-lease') session_harness_stop "$ROOT/harness" ;; esac
    if [[ "$fixture" == park ]]; then
      park_rc=0
      (cd "$MAIN" && "$WORKTREE_SCRIPT" create topic --restack && "$WORKTREE_SCRIPT" push topic) >"$ROOT/park-followup" 2>&1 || park_rc=$?
      [[ "$park_rc" == 0 ]] || cat "$ROOT/park-followup"
      assert_eq "$park_rc" 0 "the next guarded restack and push succeed"
      assert_eq "$(remote_oid)" "$(git -C "$WT" rev-parse HEAD)" "the branch publishes the rewritten local head"
    fi
  fi
done <<<"$ROWS"

# Activity admission belongs to reuse, before either remote fast-forward or
# base restack. An absent orch remains a supported standalone installation.
# Copy the package, never its dependencies.
saved_activity_script="$WORKTREE_SCRIPT"
mkdir -p "$TMP_ROOT/activity-packages"
cp -R "$PACKAGE_DIR" "$TMP_ROOT/activity-packages/worktree"
WORKTREE_SCRIPT="$TMP_ROOT/activity-packages/worktree/scripts/worktree"
build activity-standalone plain
standalone_rc=0
(cd "$MAIN" && "$WORKTREE_SCRIPT" create topic --restack >"$ROOT/out" 2>"$ROOT/err") || standalone_rc=$?
assert_eq "$standalone_rc" 0 "without orch: standalone restack still succeeds"
mkdir -p "$TMP_ROOT/activity-packages/orch/scripts"
build activity-partial-orch plain
partial_orch_rc=0
(cd "$MAIN" && "$WORKTREE_SCRIPT" create topic --reuse >"$ROOT/out" 2>"$ROOT/err") || partial_orch_rc=$?
assert_eq "$partial_orch_rc" 0 "partial orch without activity readers: reuse still succeeds"

# The live reader beside the copy answers `validate entry --live --worktree W`
# with the replies `orch-runtime validate entry --help` documents: a held run
# as `run-dir=DIR pid=N` with exit 0, an unreadable run with pid=0, no live run
# as the line live=none with exit 1, and a runtime setup has not built as exit
# 69. orch's own validate suite holds the runtime to those replies. Any other
# argv exits 64, so an idle row also proves the call's shape.
LIVE_READER="$TMP_ROOT/activity-packages/orch/scripts/orch-runtime"
live_reader() { # EXIT LINE ; the reader prints LINE, none for '-', and exits EXIT
  local print=":"
  [[ "$2" == - ]] || print="printf '%s\\n' '$2'"
  printf '#!/bin/bash\n[ "$1 $2 $3 $4" = "validate entry --live --worktree" ] && [ -n "${5:-}" ] || exit 64\n%s\nexit %s\n' \
    "$print" "$1" >"$LIVE_READER"
  chmod +x "$LIVE_READER"
}
activity_rows() {
  local row code line flags want cause before rc
  while IFS='|' read -r row code line flags want cause; do
    live_reader "$code" "$line"
    build "activity-$row" plain
    before="$(git -C "$WT" rev-parse HEAD)"
    rc=0
    # shellcheck disable=SC2086
    (cd "$MAIN" && "$WORKTREE_SCRIPT" create topic $flags >"$ROOT/out" 2>"$ROOT/err") || rc=$?
    assert_eq "$rc" "$want" "$row: activity admission exit"
    if [[ "$want" == 75 ]]; then
      assert_eq "$(git -C "$WT" rev-parse HEAD)" "$before" "$row: held branch stays at its head"
      assert_eq "$(sed -n 's/^worktree-resume-held: //p' "$ROOT/err")" \
        "path=$WT cause=$cause" "$row: structured hold cause"
    else
      assert_eq "$(git -C "$WT" merge-base --is-ancestor origin/main HEAD && echo based)" based \
        "$row: idle branch reaches the base"
    fi
  done <<'ACTIVITY'
run-relaunch|0|run-dir=/runs/dev-validate-1 pid=4242|--reuse --keep-on-conflict|75|run-live
run-restack|0|run-dir=/runs/dev-validate-1 pid=4242|--restack|75|run-live
unreadable-run|0|run-dir=/runs/dev-validate-1 pid=0|--reuse|75|run-live
idle-reuse|1|live=none|--reuse|0|-
idle-restack|1|live=none|--restack|0|-
failed-read|2|-|--restack|75|activity-unreadable
setup-required|69|-|--reuse|75|activity-unreadable
exit1-without-idle-line|1|-|--reuse|75|activity-unreadable
exit1-other-line|1|live=some|--reuse|75|activity-unreadable
ACTIVITY
}
activity_rows

# A runtime that runs this package names itself in ORCH_RUNTIME_BINARY and is
# asked in place of the reader beside the copy, here one setup has not built:
# the named runtime's live=none admits, and a named runtime that cannot start
# holds rather than leaving the tree unasked.
live_reader 1 live=none
mv "$LIVE_READER" "$TMP_ROOT/named-runtime"
live_reader 69 -
build activity-named-runtime plain
named_rc=0
(cd "$MAIN" && ORCH_RUNTIME_BINARY="$TMP_ROOT/named-runtime" "$WORKTREE_SCRIPT" create topic --reuse >"$ROOT/out" 2>"$ROOT/err") || named_rc=$?
assert_eq "$named_rc" 0 "named runtime: its live=none admits over the unbuilt reader beside the copy"
build activity-named-runtime-absent plain
named_before="$(git -C "$WT" rev-parse HEAD)"
named_rc=0
(cd "$MAIN" && ORCH_RUNTIME_BINARY="$TMP_ROOT/absent-runtime" "$WORKTREE_SCRIPT" create topic --reuse >"$ROOT/out" 2>"$ROOT/err") || named_rc=$?
assert_eq "$named_rc" 75 "named runtime that cannot start: the reuse is held"
assert_eq "$(git -C "$WT" rev-parse HEAD)" "$named_before" "named runtime that cannot start: held branch stays at its head"
assert_eq "$(sed -n 's/^worktree-resume-held: //p' "$ROOT/err")" \
  "path=$WT cause=activity-unreadable" "named runtime that cannot start: structured hold cause"

# Must-fail control: suppress only the refusal, preserving its matched text.
python3 - "$WORKTREE_SCRIPT" <<'CONTROL'
from pathlib import Path
import sys
p = Path(sys.argv[1])
s = p.read_text()
old = 'if [[ -n "$activity_cause" ]]; then'
assert s.count(old) == 1
changed = s.replace(old, 'if false; then # ' + old)
assert changed != s
p.write_text(changed)
CONTROL
build activity-control plain
control_head="$(git -C "$WT" rev-parse HEAD)"
control_rc=0
(cd "$MAIN" && "$WORKTREE_SCRIPT" create topic --restack >"$ROOT/out" 2>"$ROOT/err") || control_rc=$?
assert_eq "$control_rc" 0 "activity control: skipped refusal allows restack"
assert_eq "$([[ "$(git -C "$WT" rev-parse HEAD)" != "$control_head" ]] && echo moved)" moved \
  "activity control: held-head assertion rejects skipped refusal"
WORKTREE_SCRIPT="$saved_activity_script"

echo
echo "=== retained rebase state before detach relays subprocess output ==="

# Git's reference-transaction hook rejects the detach after rebase creates
# its metadata, allowing the earlier ownership fetch to finish. The hook's
# bytes are the subprocess-result contract here, independent of Git's wording.
retained_output() {
  local label="$1" rc=0 observed=no action
  build "$label" clean
  mkdir -p "$ROOT/hooks"
  cat >"$ROOT/hooks/reference-transaction" <<'HOOK'
#!/bin/sh
if [ "$1" = prepared ] && [ -d "$(git rev-parse --git-path rebase-merge)" ]; then
  printf 'fixture-rebase-output: detach rejected\n' >&2
  exit 1
fi
HOOK
  chmod +x "$ROOT/hooks/reference-transaction"
  git -C "$WT" config core.hooksPath "$ROOT/hooks"
  (cd "$MAIN" && "$WORKTREE_SCRIPT" create "$ISSUE" --restack >"$ROOT/out" 2>"$ROOT/err") || rc=$?
  assert_eq "$rc" 1 "$label: the restack fails"
  assert_eq "$(git -C "$WT" rev-parse HEAD)" "$PRE" "$label: HEAD never detached"
  assert_eq "$(git -C "$WT" branch --show-current)" "$ISSUE" "$label: branch identity remains"
  assert_eq "$(git -C "$WT" diff --name-only --diff-filter=U)" "" "$label: no unmerged path"
  assert_eq "$(restack_keys)" 'remote:origin,branch:topic,expected:pre,orig:pre,base:base,pending:true,token:bound' "$label: retained metadata binds the token without push authorization"
  assert_eq "$(message_records <"$ROOT/err")" "worktree-rebase-conflicts: $WT" "$label: recovery diagnostic remains"
  grep -Fxq '  fixture-rebase-output: detach rejected' "$ROOT/err" && observed=yes
  rm -- "$ROOT/hooks/reference-transaction"
  for action in continue skip; do
    rc=0
    (cd "$MAIN" && "$WORKTREE_SCRIPT" restack "$action" "$ISSUE" >"$ROOT/out" 2>"$ROOT/err") || rc=$?
    assert_eq "$rc" 1 "$label: $action refuses the original head off the recorded base"
    assert_eq "$(message_records <"$ROOT/err")" "worktree-restack-state: path=$WT reason=base-mismatch" "$label: $action keeps the base guard"
  done
  rc=0
  (cd "$MAIN" && "$WORKTREE_SCRIPT" restack abort "$ISSUE" >"$ROOT/out" 2>"$ROOT/err") || rc=$?
  assert_eq "$rc" 0 "$label: guarded abort succeeds"
  assert_eq "$(git -C "$WT" rev-parse HEAD)" "$PRE" "$label: abort preserves the original head"
  assert_eq "$(restack_keys)" - "$label: abort clears authorization"
  assert_eq "$observed" "$2" "$label: captured subprocess output is observed"
}
retained_output retained-output yes

saved_script="$WORKTREE_SCRIPT"
mkdir -p "$TMP_ROOT/output-control"
cp -R "$PACKAGE_DIR" "$TMP_ROOT/output-control/worktree"
WORKTREE_SCRIPT="$TMP_ROOT/output-control/worktree/scripts/worktree"
output_line='sed '\''s/^/  /'\'' <<<"$REBASE_OUTPUT" >&2'
assert_eq "$(grep -cF "$output_line" "$WORKTREE_SCRIPT")" 2 "output control finds both captured-output relays"
F="$output_line" T=": # $output_line" perl -0pi -e 's/\Q$ENV{F}\E/$ENV{T}/g' -- "$WORKTREE_SCRIPT"
assert_eq "$(grep -cF ": # $output_line" "$WORKTREE_SCRIPT")" 2 "output control changes only its private copy"
retained_output retained-output-control no
WORKTREE_SCRIPT="$saved_script"

# HEAD blobs cannot detect an unstaged edit discarded by unshadow. Compare the
# disk, raw index, flags, refs and standing rewrite state independently.
configured_restack_case() {
  local kind="$1" name="$2" rc=0 index_path="" map_path="" before="" after=""
  local -a command=(--restack)
  build "$name" plain
  mkdir -p "$MAIN/.agents" "$WT/.agents"
  commit_main .agents/engine.md original
  commit_wt .agents/engine.md original
  printf 'WORKTREE_SYMLINKS=".agents"\n' >>"$MAIN/.env.local"
  if [[ "$kind" == contained ]]; then git -C "$WT" merge -q --no-edit origin/main; fi
  if [[ "$kind" == fast-forward ]]; then step publish; step cloud-push; fi
  if [[ "$kind" == staged ]]; then
    printf 'staged\n' >"$WT/.agents/engine.md"
    git -C "$WT" add .agents/engine.md
  fi
  if [[ "$kind" == deleted ]]; then rm -- "${WT:?}/.agents/engine.md"
  else printf 'unstaged user bytes\n' >"$WT/.agents/engine.md"; fi
  if [[ "$kind" == replay ]]; then command=(--restack --replay); fi
  index_path="$(git -C "$WT" rev-parse --git-path index)"
  map_path="$(git -C "$WT" rev-parse --git-path kendex-rebase-map)"
  cp -- "$index_path" "$ROOT/index-before"
  git -C "$WT" config --worktree kendex-restack.pending false
  printf 'rebase-unmapped: %s\n' "$(git -C "$WT" rev-parse HEAD)" >"$map_path"
  cp -- "$map_path" "$ROOT/map-before"
  before="$(git -C "$WT" ls-files -v --stage; git -C "$WT" rev-parse HEAD; git -C "$WT" branch --show-current; git -C "$WT" config --worktree --get-regexp '^kendex-restack\.')"
  (cd "$MAIN" && "$WORKTREE_SCRIPT" create "$ISSUE" "${command[@]}" >"$ROOT/out" 2>"$ROOT/err") || rc=$?
  assert_eq "$rc" 1 "$kind: explicit dirty restack refuses"
  local refusal=worktree-restack-dirty
  if [[ "$kind" == replay ]]; then refusal=worktree-replay-dirty; fi
  assert_eq "$(message_records <"$ROOT/err")" "$refusal: $WT" "$kind: the dirty-tree admission refuses"
  if [[ "$kind" == deleted ]]; then
    assert_eq "$([[ ! -e "$WT/.agents/engine.md" ]] && printf absent)" absent "$kind: deletion stays absent"
  else
    assert_eq "$(cat "$WT/.agents/engine.md")" 'unstaged user bytes' "$kind: unstaged disk bytes stay"
  fi
  after="$(git -C "$WT" ls-files -v --stage; git -C "$WT" rev-parse HEAD; git -C "$WT" branch --show-current; git -C "$WT" config --worktree --get-regexp '^kendex-restack\.')"
  assert_eq "$after" "$before" "$kind: index entries, flags, head, branch and restack keys stay"
  assert_eq "$(cmp -s -- "$index_path" "$ROOT/index-before" && printf same)" same "$kind: raw index bytes stay"
  assert_eq "$(cmp -s -- "$map_path" "$ROOT/map-before" && printf same)" same "$kind: standing rewrite map stays"
}

for configured_kind in edit staged deleted contained fast-forward replay; do
  configured_restack_case "$configured_kind" "configured-$configured_kind"
done

# Only the edit row runs against this copy. Its assertion must see the index
# bytes actually replace the planted user edit, not merely another refusal.
configured_control="$TMP_ROOT/configured-control"
cp -R -- "$PACKAGE_DIR" "$configured_control"
configured_mutant="$configured_control/scripts/worktree"
configured_links="$configured_control/scripts/lib/links.sh"
for mutation in dirty comparison symlink unlink; do
  case "$mutation" in
    dirty) file="$configured_mutant"; from='  if [[ "$verdict" != clean ]]; then'; to='  if false && [[ "$verdict" != clean ]]; then' ;;
    comparison) file="$configured_links"; from='    if [[ "$operation" == check && ! -L "$wt/$path" ]]; then'; to='    if false && [[ "$operation" == check && ! -L "$wt/$path" ]]; then' ;;
    symlink) file="$configured_links"; from='    [[ -L "$wt/$path" ]] || continue'; to='    [[ -L "$wt/$path" ]] || :' ;;
    unlink) file="$configured_links"; from='    if ! rm -f "$wt/$path" 2>/dev/null; then'; to='    if [[ -L "$wt/$path" ]] && ! rm -f "$wt/$path" 2>/dev/null; then' ;;
  esac
  [[ ! -L "$file" && "$(grep -cFx -- "$from" "$file")" == 1 ]] || { echo 'configured control: match is not unique' >&2; exit 2; }
  F="$from" T="$to" awk '{ if ($0 == ENVIRON["F"]) print ENVIRON["T"]; else print }' "$file" >"$file.edit"
  ! cmp -s -- "$file" "$file.edit" || { echo 'configured control: no change' >&2; exit 2; }
  cat -- "$file.edit" >"$file"
  rm -- "${file:?}.edit"
done
saved_configured_script="$WORKTREE_SCRIPT"
WORKTREE_SCRIPT="$configured_mutant"
if (FAIL=0; configured_restack_case edit configured-lost-work; [[ "$FAIL" -gt 0 ]]); then
  PASS=$((PASS + 1)); echo '  ok    configured row rejects destructive restack'
else
  FAIL=$((FAIL + 1)); echo '  FAIL  configured row accepted destructive restack'
fi
assert_eq "$(cat "$TMP_ROOT/configured-lost-work/trees/topic/.agents/engine.md")" original 'control reaches actual loss of unstaged bytes'
WORKTREE_SCRIPT="$saved_configured_script"

# A pushed handoff is prepared before main changes the shared file. The next
# preparation aborts; guarded restack must retain the original remote lease.
# The contained row reaches the fold without a rebase. A foreign head is
# introduced either before admission or after preparation.
# The plain row publishes directly after the fold.
prepared_recovery() {
  local kind="$1" rc=0 original="" prepared="" expected="" authorized="" restored=""
  local retry_key="" restack_key="" continued="-" published="-" lease="-"
  build "$2" cloud
  commit_wt file.txt feature
  commit_wt second.txt second
  step publish
  original="$(remote_oid)"
  [[ "$kind" == contained ]] || commit_main main-advanced.txt advanced
  if [[ "$kind" == unadmitted ]]; then
    step cloud-push
    git -C "$WT" fetch -q origin "+refs/heads/$ISSUE:refs/remotes/origin/$ISSUE" || return 1
  fi
  (cd "$MAIN" && "$WORKTREE_SCRIPT" push "$ISSUE" --prepare-base >"$ROOT/prepare.out" 2>"$ROOT/prepare.err") || rc=$?
  prepared="$(git -C "$WT" rev-parse HEAD)"
  expected="$(git -C "$WT" config --worktree --get kendex-restack.expectedRemoteOid || true)"
  authorized="$(git -C "$WT" config --worktree --get kendex-restack.authorizedHead || true)"
  case "$expected" in "$original") expected=original ;; "") expected=absent ;; *) expected=other ;; esac
  case "$authorized" in "$prepared") authorized=prepared ;; "") authorized=absent ;; *) authorized=other ;; esac
  printf 'prepare=%s expected=%s authorized=%s remote=%s' "$rc" "$expected" "$authorized" \
    "$([[ "$(remote_oid)" == "$original" ]] && echo original || echo foreign)"
  if [[ "$kind" == plain ]]; then
    printf ' retry=- restored=- restack=-'
  else
    if [[ "$kind" == foreign ]]; then step cloud-push; fi
    commit_main file.txt main-side
    rc=0
    (cd "$MAIN" && "$WORKTREE_SCRIPT" push "$ISSUE" --prepare-base >"$ROOT/retry.out" 2>"$ROOT/retry.err") || rc=$?
    retry_key="$(message_records <"$ROOT/retry.err" | cut -d: -f1 | grep '^worktree-push-rebase-failed$' || true)"
    restored="$([[ "$(git -C "$WT" rev-parse HEAD)" == "$prepared" ]] && echo yes || echo no)"
    printf ' retry=%s:%s restored=%s' "$rc" "$retry_key" "$restored"
    rc=0
    (cd "$MAIN" && "$WORKTREE_SCRIPT" create "$ISSUE" --restack >"$ROOT/recover.out" 2>"$ROOT/recover.err") || rc=$?
    restack_key="$(message_records <"$ROOT/recover.err" | cut -d: -f1 | grep -E '^worktree-(rebase-conflicts|restack-remote-uncontained)$' || true)"
    printf ' restack=%s:%s' "$rc" "$restack_key"
  fi
  if [[ "$restack_key" == worktree-rebase-conflicts ]]; then
    step resolve
    continued=0
    (cd "$MAIN" && "$WORKTREE_SCRIPT" restack continue "$ISSUE" >"$ROOT/continue.out" 2>"$ROOT/continue.err") || continued=$?
  fi
  if [[ "$kind" == plain || "$restack_key" == worktree-rebase-conflicts ]]; then
    published=0
    (cd "$MAIN" && GIT_TRACE="$ROOT/push.trace" "$WORKTREE_SCRIPT" push "$ISSUE" >"$ROOT/publish.out" 2>"$ROOT/publish.err") || published=$?
    lease=no
    if grep -qF -- "--force-with-lease=refs/heads/$ISSUE:$original" "$ROOT/push.trace"; then lease=original; fi
    [[ "$(remote_oid)" != "$(git -C "$WT" rev-parse HEAD)" ]] || published="$published:head"
  fi
  printf ' continue=%s publish=%s lease=%s\n' "$continued" "$published" "$lease"
}

echo
echo "=== prepared handoff recovery retains exactly its admitted remote head ==="
prepared_good='prepare=0 expected=original authorized=prepared remote=original retry=1:worktree-push-rebase-failed restored=yes restack=1:worktree-rebase-conflicts continue=0 publish=0:head lease=original'
prepared_foreign='prepare=0 expected=original authorized=prepared remote=original retry=1:worktree-push-rebase-failed restored=yes restack=1:worktree-restack-remote-uncontained continue=- publish=- lease=-'
prepared_unadmitted='prepare=0 expected=absent authorized=absent remote=foreign retry=1:worktree-push-rebase-failed restored=yes restack=1:worktree-restack-remote-uncontained continue=- publish=- lease=-'
prepared_plain='prepare=0 expected=original authorized=prepared remote=original retry=- restored=- restack=- continue=- publish=0:head lease=original'
PREPARED_ROWS='rebase
contained
foreign
unadmitted
plain'
for prepared_kind in $PREPARED_ROWS; do
  case "$prepared_kind" in
    foreign) prepared_want="$prepared_foreign" ;;
    unadmitted) prepared_want="$prepared_unadmitted" ;;
    plain) prepared_want="$prepared_plain" ;;
    *) prepared_want="$prepared_good" ;;
  esac
  assert_eq "$(prepared_recovery "$prepared_kind" "prepared-$prepared_kind")" "$prepared_want" \
    "$prepared_kind: preparation, conflict recovery and publication use only the admitted head"
done

# Must-fail control: a private copy that removes preparation admission. The
# checks must detect the defect.
saved_script="$WORKTREE_SCRIPT"
mkdir -p "$TMP_ROOT/prepared-control"
cp -R "$PACKAGE_DIR" "$TMP_ROOT/prepared-control/worktree"
WORKTREE_SCRIPT="$TMP_ROOT/prepared-control/worktree/scripts/worktree"
prepared_from='remote_ref_lease_oid "$WT_PATH" "$REMOTE" "$CURRENT_BRANCH" 2>/dev/null || true'
prepared_to=": # $prepared_from"
assert_eq "$(grep -cF "$prepared_from" "$WORKTREE_SCRIPT" || true)" 1 "admission: control matches one admission check"
F="$prepared_from" T="$prepared_to" awk '
  { i = index($0, ENVIRON["F"]); if (i) $0 = substr($0, 1, i - 1) ENVIRON["T"] substr($0, i + length(ENVIRON["F"])); print }
' "$WORKTREE_SCRIPT" >"$WORKTREE_SCRIPT.edit"
cat "$WORKTREE_SCRIPT.edit" >"$WORKTREE_SCRIPT"
rm -- "$WORKTREE_SCRIPT.edit"
assert_eq "$(grep -cF "$prepared_to" "$WORKTREE_SCRIPT" || true)" 1 "admission: private copy changed"
prepared_got="$(prepared_recovery rebase prepared-control)"
assert_eq "$([[ "$prepared_got" != "$prepared_good" ]] && echo rejected || echo accepted)" rejected \
  "admission: recovery result detects the planted defect"
WORKTREE_SCRIPT="$saved_script"

echo
echo "=== must-fail control: with the emission cut, a completed restack records nothing ==="

# Every row above pins what a completed restack reports and what it leaves in
# the worktree. The defect planted here is the emission call itself, on a
# private package copy: the same rebase still happens, and the map that the
# rows above assert is then gone from both channels.
build map-mutant clean
mkdir -p "$ROOT/pkg"
cp -R "$PACKAGE_DIR" "$ROOT/pkg/worktree"
mutant_script="$ROOT/pkg/worktree/scripts/worktree"
assert_eq "$(grep -c 'emit_restack_rebase_map "\$WT_PATH"' "$mutant_script")" "3" \
  "control finds every restack map emission to remove"
sed -i.bak 's/emit_restack_rebase_map "\$WT_PATH"/: "no map"/' "$mutant_script"
rm -f "$mutant_script.bak"
assert_eq "$(grep -c 'emit_restack_rebase_map "\$WT_PATH"' "$mutant_script")" "0" \
  "control removes them only from its private copy"
mutant_rc=0
(cd "$MAIN" && "$mutant_script" create "$ISSUE" --restack >"$ROOT/mutant.out" 2>"$ROOT/mutant.err") || mutant_rc=$?
assert_eq "$mutant_rc" "0" "control: the mutant completes the same restack"
assert_eq "$(worktree_head)" "rebased" "control: the mutant rewrote the branch"
assert_eq "$(grep -c '^rebase-map: ' "$ROOT/mutant.err" || true)" "0" \
  "control: the mutant reports no map"
assert_eq "$(restack_map)" "$(map_lines unmapped)" \
  "control: with no emission to clear it, the mutant leaves the write-ahead record standing"

echo
echo "=== a rewrite whose record cannot be written never starts ==="

# The record is what a later push refuses on, so a restack that cannot write it
# must not rewrite anything: there would be no way to refuse the publish
# afterwards. A directory at the file's own path is what makes the write fail.
build map-unwritable clean
claim_key="$(printf '%s' "$ISSUE" | git -C "$MAIN" hash-object --stdin)"
legacy_claim="$MAIN/.git/kendex-worktree-claim-$claim_key.lock"
claim_lock="$MAIN/.git/kendex/lane-data/${legacy_claim##*/}"
rm -f -- "$claim_lock"
mkdir -p "$ROOT/legacy-bin"
cat >"$ROOT/legacy-bin/flock" <<EOF
#!/usr/bin/env bash
if [[ "\$1" == -x && \$# == 2 ]]; then
  printf '%s\n' attempted >>"$ROOT/legacy-flock.called"
  exec $(command -v flock) -x -n "\$2"
fi
exec $(command -v flock) "\$@"
EOF
chmod +x "$ROOT/legacy-bin/flock"
# Hold the mutex exactly where an older checkout takes it. The shim makes
# lock contention return immediately so the refusal proves which lock blocked.
exec 7>>"$legacy_claim"
flock -x 7
legacy_rc=0
(cd "$MAIN" && PATH="$ROOT/legacy-bin:$PATH" "$WORKTREE_SCRIPT" create "$ISSUE" --restack \
  >"$ROOT/legacy.out" 2>"$ROOT/legacy.err") || legacy_rc=$?
exec 7>&-
assert_eq "rc=$legacy_rc attempt=$(cat "$ROOT/legacy-flock.called" 2>/dev/null || true) current=$([[ -e "$claim_lock" ]] && echo opened || echo untouched)" \
  "rc=1 attempt=attempted current=untouched" "restack meets the legacy holder before opening the new claim lock"
map_path="$(git -C "$WT" rev-parse --git-path kendex-rebase-map)"
[[ "$map_path" == /* ]] || map_path="$WT/$map_path"
mkdir -p "$map_path"
unwritable_head="$(git -C "$WT" rev-parse HEAD)"
unwritable_rc=0
(cd "$MAIN" && "$WORKTREE_SCRIPT" create "$ISSUE" --restack \
  >"$ROOT/unwritable.out" 2>"$ROOT/unwritable.err") || unwritable_rc=$?
assert_eq "$unwritable_rc" "1" "a restack whose record cannot be written fails"
assert_eq "$([[ -f "$claim_lock" ]] && echo yes || echo no)" yes \
  "restack takes its claim lock in the writable lane data folder"
assert_eq "$(grep '^worktree-rebase-pending-unrecorded:' "$ROOT/unwritable.err" | sed "s|$WT|<wt>|")" \
  "worktree-rebase-pending-unrecorded: <wt>" "the refusal names the worktree it could not record in"
assert_eq "$(git -C "$WT" rev-parse HEAD)" "$unwritable_head" "the branch was never rewritten"
assert_eq "$(restack_keys)" "-" "the refused restack leaves no push authorization"

echo
echo "=== a landing reuse over a cloud-pushed head leaves nothing that blocks its removal ==="

# A claude-cloud item's landing lane reuses the tree the cloud session pushed
# to, merges that remote head and removes the tree; a relaunch before the
# merge reuses it again, at that head. Each reuse is the one every launch and
# relaunch asks. No reuse may leave a rebase map, which remove refuses on, and
# the tree's tip must be the merged head, so the branch goes with it.
build handoff cloud move-remote advance-main
for handoff_reuse in first relaunch; do
  handoff_got="$(run "create topic --reuse --keep-on-conflict --keep-published")"
  assert_eq "${handoff_got%% out=*}" "rc=0" "the landing $handoff_reuse reuse hands the tree back at 0"
done
step merged-pr
handoff_rc=0
(cd "$MAIN" && "$WORKTREE_SCRIPT" remove "$ISSUE" >"$ROOT/handoff.out" 2>"$ROOT/handoff.err") || handoff_rc=$?
assert_eq "$handoff_rc" "0" "the landing removal succeeds"
assert_eq "$(message_records <"$ROOT/handoff.err" | grep -c '^worktree-remove-rebase-map: ' || true)" "0" \
  "the landing removal meets no rebase map"
assert_eq "$(message_records <"$ROOT/handoff.err" | grep -c '^worktree-branch-deleted: topic$' || true)" "1" \
  "the landing removal deletes the merged branch"
assert_eq "$([[ -e "$WT" ]] && echo present || echo absent)" "absent" "the landing removal removes the tree"

echo
echo "=== must-fail control: with the kept-head arm's state clause cut, a reuse rebases ==="

# The rows above pin that a plain --reuse of a tree at its published head
# keeps that head. The tree here was already fast-forwarded by one reuse, so
# it stands at that head, the fixture's end, with nothing left to
# fast-forward. The defect planted is the arm's state clause, on a private
# package copy: the --reuse then rebases and leaves the map the landing
# removal refuses on.
kept_arm='elif [[ "$RESTACK" != true && "$REPLAY" != true && ( "$KEEP_ON_CONFLICT" != true || "$KEEP_PUBLISHED" == true ) && -n "$REUSE_EXPECTED_OID" && "$REUSE_HEAD_OID" == "$REUSE_EXPECTED_OID" ]]'
kept_cut='elif [[ "$RESTACK" != true && "$REPLAY" != true && ( "$KEEP_ON_CONFLICT" != true || "$KEEP_PUBLISHED" == true ) && -n "$REUSE_EXPECTED_OID" && "$REUSE_HEAD_OID" == "" ]]'
build kept-mutant cloud cloud-push advance-main reuse
mkdir -p "$ROOT/pkg"
cp -R "$PACKAGE_DIR" "$ROOT/pkg/worktree"
kept_mutant="$ROOT/pkg/worktree/scripts/worktree"
assert_eq "$(grep -cF "$kept_arm" "$kept_mutant" || true)" "1" "control finds the kept-head arm"
F="$kept_arm" T="$kept_cut" perl -0pi -e 's/\Q$ENV{F}\E/$ENV{T}/' -- "$kept_mutant"
assert_eq "$(grep -cF "$kept_arm" "$kept_mutant" || true)" "0" "control cuts the clause only in its private copy"
kept_got="$(WORKTREE_SCRIPT="$kept_mutant" run "create topic --reuse")"
assert_eq "${kept_got%% *}" "rc=0" "control: the mutant completes the reuse"
assert_eq "$(worktree_head)" "rebased" "control: the mutant rebases the kept head"
assert_eq "$(restack_map)" "$(map_file_text 1e)" "control: the mutant leaves a map"
# The tip a merge of the remote head would leave, so the removal's refusal is
# the map's alone.
{ printf '%s\n42\n' "$(git -C "$WT" rev-parse HEAD)"; git -C "$MAIN" rev-parse origin/main; } >"$ROOT/gh-state"
kept_remove_rc=0
(cd "$MAIN" && "$WORKTREE_SCRIPT" remove "$ISSUE" >"$ROOT/kept-remove.out" 2>"$ROOT/kept-remove.err") || kept_remove_rc=$?
assert_eq "$kept_remove_rc" "1" "control: the removal follows the map"
assert_eq "$(message_records <"$ROOT/kept-remove.err" | grep -c '^worktree-remove-rebase-map: ' || true)" "1" \
  "control: the removal refuses on the map alone"

echo
echo "=== must-fail control: with an exit's keep check cut, --keep-on-conflict hands a kept tree back at 0 ==="

# The rows above pin exit 76 for a dirty tree without the base. The defect
# planted is that exit's call of the check, on a private package copy: the
# tree comes back at 0 with no notice, which a caller reading the exit takes
# for a rebased tree.
keep_control() { # LABEL FIXTURE CHECK_CALL
  local label="$1" fixture="$2" call="$3" mutant got
  # shellcheck disable=SC2086
  build "keep-$label" $fixture
  mkdir -p "$ROOT/pkg"
  cp -R "$PACKAGE_DIR" "$ROOT/pkg/worktree"
  mutant="$ROOT/pkg/worktree/scripts/worktree"
  assert_eq "$(F="$call" perl -0ne 'print scalar(() = /\Q$ENV{F}\E/g)' -- "$mutant")" "1" "$label control finds its exit's check"
  F="$call" perl -0pi -e '$t = $ENV{F}; $t =~ s/report_reused_worktree$/report_created_worktree; exit 0/; s/\Q$ENV{F}\E/$t/' -- "$mutant"
  assert_eq "$(F="$call" perl -0ne 'print scalar(() = /\Q$ENV{F}\E/g)' -- "$mutant")" "0" "$label control cuts it only in its private copy"
  got="$(WORKTREE_SCRIPT="$mutant" run "create topic --reuse --keep-on-conflict")"
  assert_eq "${got%% out=*}" "rc=0" "$label control: the mutant hands the kept tree back at 0"
  assert_eq "$(message_records <"$ROOT/err" | grep -c '^worktree-reuse-unrebased: ' || true)" "0" \
    "$label control: the mutant names no unrebased tree"
}
keep_control dirty "plain dirty-other" 'skipped the rebase." >&2
        report_reused_worktree'

echo
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
