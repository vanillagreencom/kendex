#!/usr/bin/env bash
# `worktree create --reuse/--restack --replay`, the policy-blocked twin of the
# rebase engine: ordered plain cherry-picks that must leave the same rebased
# history, pause into the same guarded state with the same controls, and
# record the same pinned push authorization and the same rebase map. One
# table, a row per scenario, on the same step vocabulary and renderer as
# worktree_create_restack.sh.
# Every row's command runs behind a PATH shim that fails any git invocation
# carrying a `rebase` argument, so rebase porcelain anywhere under the tool
# reds the row: passing execution policies that reject `git rebase` is the
# point of the engine.
set -euo pipefail
# The fixture sets its default branch without a GitHub settings read.
export WORKTREE_DEFAULT_BRANCH=main
# A pre-commit hook exports GIT_DIR and GIT_INDEX_FILE, which point every git
# call below at the real repository; -C overrides neither.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
unset COMMIT_GUARDS_CHANGELOG_PATHS

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/messages.sh
source "$TEST_DIR/lib/messages.sh"
# shellcheck source=lib/github-origin.sh
source "$TEST_DIR/lib/github-origin.sh"
WORKTREE_SCRIPT="${WORKTREE_SCRIPT:-$(cd "$TEST_DIR/.." && pwd)/scripts/worktree}"
SETTINGS_LIB="$(cd "$TEST_DIR/../../commit-guards/scripts/lib" && pwd)/settings.sh"
TMP_ROOT="$(mktemp -d)" || { echo "worktree_restack_replay: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "worktree_restack_replay: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "worktree_restack_replay: scratch=resolve-failed" >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT

mkdir -p "$TMP_ROOT/bin"
# The forge, answered from the row's own fixture file at $GH_STUB_STATE: line
# one the merged pull request's head oid, line two its number, line three its
# merge commit. No file is a branch no merged pull request carries, which is
# every row that does not build one. --state is honoured because the script
# asks two different questions of this command: ownership discovery asks for
# OPEN pull requests and must never be handed a merged row as though the
# branch were owned.
cat >"$TMP_ROOT/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
state="${GH_STUB_STATE:-}"
head=""; number=""; commit=""
if [[ "$state" != "" && -f "$state" ]]; then
  { read -r head || true; read -r number || true; read -r commit || true; } <"$state"
fi
want_state=""
prev=""
for arg in "$@"; do
  [[ "$prev" != "--state" ]] || want_state="$arg"
  prev="$arg"
done
case "${1:-}:${2:-}" in
  pr:list) [[ "$head" != "" && "$want_state" == merged ]] && printf '%s %s\n' "$head" "$number" ;;
  pr:view) printf '%s\n' "$commit" ;;
esac
exit 0
STUB
chmod +x "$TMP_ROOT/bin/gh"
export PATH="$TMP_ROOT/bin:$PATH"

# The real git, resolved before the shim goes ahead of it.
REAL_GIT="$(command -v git)"
mkdir -p "$TMP_ROOT/norebase"
cat >"$TMP_ROOT/norebase/git" <<STUB
#!/usr/bin/env bash
for arg in "\$@"; do
  if [[ "\$arg" == rebase ]]; then
    echo "rebase porcelain invoked under --replay: git \$*" >&2
    exit 97
  fi
done
exec "$REAL_GIT" "\$@"
STUB
chmod +x "$TMP_ROOT/norebase/git"
NOREBASE_PATH="$TMP_ROOT/norebase:$PATH"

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
  printf 'orig\n' >"$repo/other.txt"
  git -C "$repo" add file.txt other.txt
  git -C "$repo" commit -q -m base
  printf 'WORKTREE_BASE_DIR="../trees"\n' >"$repo/.env.local"
}

# A main+origin pair whose issue worktree was created through the script.
make_pair() {
  make_repo "$MAIN"
  git init -q --bare "$ROOT/origin.git"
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

# A tool step of the fixture runs behind the same shim as the row's command.
tool() {
  (cd "$MAIN" && PATH="$NOREBASE_PATH" "$WORKTREE_SCRIPT" "$@" >/dev/null 2>&1) || true
}

remote_oid() {
  git --git-dir="$ROOT/origin.git" rev-parse -q --verify "refs/heads/$ISSUE" 2>/dev/null || true
}

# An outsider's commit on top of the remote branch: the tree it already has,
# a parent the local branch never saw as a tip.
external_commit() {
  local old="" tree=""
  old="$(remote_oid)"
  tree="$(git --git-dir="$ROOT/origin.git" rev-parse "${old}^{tree}")"
  GIT_AUTHOR_NAME=External GIT_AUTHOR_EMAIL=external@example.com \
    GIT_COMMITTER_NAME=External GIT_COMMITTER_EMAIL=external@example.com \
    git --git-dir="$ROOT/origin.git" commit-tree "$tree" -p "$old" -m 'external movement'
}

# The paused engine's state directory: the cherry-pick sequencer for a replay,
# the rebase directories for the engine this suite must never reach.
paused_state_dir() {
  local state path
  for state in sequencer rebase-merge rebase-apply; do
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
    # The issue worktree and origin/main edit the same line of file.txt, so
    # a replay genuinely conflicts.
    conflict)
      make_pair
      commit_wt file.txt feature
      commit_main file.txt main-side
      ;;
    # The conflict world, where the main checkout commits a settings key the
    # issue branch moves.
    settings-conflict)
      make_repo "$MAIN"
      printf '[env]\nCOMMIT_GUARDS_CHANGELOG_PATHS = "main-value"\n' >"$MAIN/kendex.settings.toml"
      git -C "$MAIN" add kendex.settings.toml
      git -C "$MAIN" commit -q -m 'main: settings'
      git init -q --bare "$ROOT/origin.git"
      fixture_github_origin "$MAIN" "$ROOT/origin.git"
      git -C "$MAIN" push -q -u origin main
      (cd "$MAIN" && "$WORKTREE_SCRIPT" create "$ISSUE" >/dev/null 2>&1)
      printf '[env]\nCOMMIT_GUARDS_CHANGELOG_PATHS = "branch-value"\n' >"$WT/kendex.settings.toml"
      git -C "$WT" add kendex.settings.toml
      git -C "$WT" add kendex.settings.toml
      commit_wt file.txt feature
      commit_main file.txt main-side
      ;;
    # The issue branch is published and main advanced on a file it never
    # touched: a replay is clean.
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
    # An unpublished branch with one commit behind an advanced main.
    plain)
      make_pair
      commit_wt fix.txt fix
      commit_main main-advanced.txt advanced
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
    publish) git -C "$WT" push -q origin "HEAD:refs/heads/$ISSUE" ;;
    replay) tool create "$ISSUE" --reuse --replay ;;
    restack-replay) tool create "$ISSUE" --restack --replay ;;
    continue) tool restack continue "$ISSUE" ;;
    push) tool push "$ISSUE" ;;
    resolve)
      printf 'resolved\n' >"$WT/file.txt"
      git -C "$WT" add file.txt
      ;;
    dirty) printf 'uncommitted\n' >>"$WT/file.txt" ;;
    # A merge commit in the range: history an ordered cherry-pick cannot represent.
    merge)
      git -C "$WT" checkout -q -b side
      commit_wt side.txt side
      git -C "$WT" checkout -q "$ISSUE"
      git -C "$WT" merge -q --no-ff --no-edit side
      git -C "$WT" branch -q -D side
      ;;
    second) commit_wt second.txt second ;;
    raw-checkout) git -C "$WT" checkout -f "$ISSUE" >/dev/null 2>&1 ;;
    raw-quit) git -C "$WT" cherry-pick --quit ;;
    raw-abort) git -C "$WT" cherry-pick --abort ;;
    move-remote)
      EXTERNAL="$(external_commit)"
      git --git-dir="$ROOT/origin.git" update-ref "refs/heads/$ISSUE" "$EXTERNAL"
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
  PRE="" PRE1="" BASE="" END="" EXTERNAL=""
  GH_STUB_STATE="$ROOT/gh-state"
  export GH_STUB_STATE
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
  elif [[ "$oid" == "$END" ]]; then printf 'end'
  elif [[ "$oid" == "$(git -C "$WT" rev-parse HEAD)" ]]; then printf 'head'
  else printf '%s' "$oid"
  fi
}

# Paths and commits by their names. Git's own push report is not the tool's
# clause and is dropped. The lines the tool relays from git under its "git:"
# prefix collapse to one marker, their wording being git's, except a line
# naming the conflicting path: that the relay names the path is the tool's
# own contract. A literal semicolon is escaped before the lines are joined
# on it.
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
  elif git -C "$WT" merge-base --is-ancestor "$BASE" "$head"; then printf 'rebased'
  else printf 'other'
  fi
}

restack_keys() {
  local marker="" key value out="" repository=""
  marker="$(head -n 1 "$(paused_state_dir)/kendex-restack-token" 2>/dev/null || true)"
  while IFS=' ' read -r key value; do
    [[ -n "$key" ]] || continue
    key="${key#kendex-restack.}"
    case "$key" in
      expectedremoteoid) key=expected; value="$(oid_name "$value")" ;;
      publicationrepository)
        repository="$(cd -- "$ROOT/origin.git" && pwd -P)" || return 1
        repository="$(printf '%s' "$repository" | git -C "$WT" hash-object --stdin)" || return 1
        if [[ "$value" == "local:$repository" ]]; then value=origin; fi
        ;;
      originalhead) key=orig; value="$(oid_name "$value")" ;;
      baseoid) key=base; value="$(oid_name "$value")" ;;
      mappedhead) key=mapped; value="$(oid_name "$value")" ;;
      authorizedhead) key=authorized; value="$(oid_name "$value")" ;;
      statetoken)
        key=token
        if [[ -n "$marker" && "$marker" == "$value" ]]; then value=bound; else value=unbound; fi
        ;;
    esac
    out="$out,$key:$value"
  done <<<"$(git -C "$WT" config --worktree --get-regexp '^kendex-restack\.' 2>/dev/null || true)"
  printf '%s' "${out:-,-}" | cut -c2-
}

# engine is the paused state directory's owner: replay for the cherry-pick
# sequencer, rebase for the rebase engine, none when nothing is paused.
state() {
  local engine=none branch ref ahead dirty tree paused
  if paused="$(paused_state_dir)"; then
    case "$paused" in
      */sequencer) engine=replay ;;
      *) engine=rebase ;;
    esac
  fi
  branch="$(git -C "$WT" branch --show-current)"
  ahead="$(git -C "$WT" rev-list --count "$BASE..HEAD" 2>/dev/null || true)"
  dirty="$(git -C "$WT" status --porcelain | paste -s -d ',' -)"
  tree="$(git -C "$WT" ls-tree -r --name-only HEAD | while read -r name; do
    body="$(git -C "$WT" cat-file -p "HEAD:$name")"
    printf '%s:%s,' "$name" "${body%%$'\n'*}"
  done)"
  ref="$(git -C "$WT" rev-parse -q --verify "refs/heads/$ISSUE" 2>/dev/null || true)"
  printf 'engine=%s branch=%s head=%s ref=%s ahead=%s dirty=%s tree=%s restack=%s remote=%s map=%s' \
    "$engine" "${branch:-detached}" "$(worktree_head)" "$(oid_name "$ref")" "${ahead:--}" \
    "${dirty:--}" "${tree%,}" "$(restack_keys)" "$(oid_name "$(remote_oid)")" "$(restack_map)"
}

# The command runs from the main checkout behind the no-rebase shim.
run() {
  local -a argv
  local rc=0
  read -r -a argv <<<"$1"
  (cd "$MAIN" && PATH="$NOREBASE_PATH" "$WORKTREE_SCRIPT" "${argv[@]}" >"$ROOT/out" 2>"$ROOT/err") || rc=$?
  printf 'rc=%s out=%s err=%s %s' "$rc" \
    "$(alias_text <"$ROOT/out")" "$(alias_text <"$ROOT/err")" "$(state)"
}

# --- the expected text ----------------------------------------------------------
# Each spec word expands to the tool's whole message for that terminal path.

# The map a completed replay appends to the worktree's own git dir for
# orch's `record-push` to consume. Absent is the answer for every path
# that rewrote nothing, so every row pins it.
restack_map() {
  local path=""
  path="$(git -C "$WT" rev-parse --git-path kendex-rebase-map 2>/dev/null)" || { printf -- '-'; return; }
  [[ "$path" == /* ]] || path="$WT/$path"
  if [[ ! -e "$path" ]]; then printf -- '-'; return; fi
  alias_text <"$path"
}

# The map lines one replay reports, by shape. The same text appears twice: on
# stderr under the replay's count record, and under that replay's own hop in
# the pending map file the worktree's git dir carries. A shape's leading digit
# is how many pre-replay commits the count record names.
map_lines() {
  case "$1" in
    -) printf -- '-' ;;
    1) printf 'rebase-map: <pre> <head>' ;;
    2d) printf 'rebase-map: <pre~1> dropped;rebase-map: <pre> <head>' ;;
    # Not a hop: the write-ahead record a rewrite leaves until its map is
    # durable or the rewrite is unwound, naming the head it started from.
    unmapped) printf 'rebase-unmapped: <pre>' ;;
    unmapped-head) printf 'rebase-unmapped: <head>' ;;
    unmapped-head1) printf 'rebase-unmapped: <head~1>' ;;
    *) printf 'UNKNOWN-MAP-SPEC:%s' "$1" ;;
  esac
}

# The map file's whole content: a '+'-joined list of hop shapes, each opening
# with its own boundary line, which `record-push` applies in order.
map_file_text() {
  local spec="$1"
  case "$spec" in
    -) printf -- '-' ;;
    *+*) printf '%s;%s' "$(map_file_text "${spec%%+*}")" "$(map_file_text "${spec#*+}")" ;;
    unmapped*) map_lines "$spec" ;;
    *) printf 'rebase-hop:;%s' "$(map_lines "$spec")" ;;
  esac
}

restore_lines() {
  printf '%s' "To restore the pre-restack branch: <worktree> restack abort \"<wt>\";Recorded branch: topic"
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
    dirty) printf 'worktree-replay-dirty: <wt>' ;;
    merges) printf 'worktree-replay-merges: <wt>' ;;
    aborted) printf 'worktree-replay-failed: <wt>' ;;
    unrebased) printf 'worktree-reuse-unrebased: <wt>' ;;
    paused) printf 'worktree-replay-conflicts: <wt>' ;;
    refusal:*) printf 'worktree-restack-state: path=<wt> reason=%s' "${spec#refusal:}" ;;
    unreattachable) printf 'worktree-restack-reattach-failed: <wt>' ;;
    remote-moved) printf 'worktree-restack-remote-moved: origin/topic' ;;
    lease-rejected) printf 'worktree-push-rejected: origin/topic' ;;
    bare-flag) printf 'worktree-replay-mode-required: --replay' ;;
    reuse-merged) printf 'worktree-reuse-merged: <base>' ;;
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
    *) printf 'UNKNOWN-OUT-SPEC:%s' "$1" ;;
  esac
}

# --- the rows ---------------------------------------------------------------------
# label|fixture|command|rc|out|err|state
ROWS='a clean replay rewrites the branch onto the moved base and authorizes its exact head|clean|create topic --reuse --replay|0|wt|map:1|engine=none branch=topic head=rebased ref=head ahead=1 dirty=- tree=feature.txt:feature,file.txt:orig,main-advanced.txt:advanced,other.txt:orig restack=remote:origin,branch:topic,expected:pre,mapped:head,authorized:head remote=pre map=1
push after a clean replay publishes the head with the original lease|clean replay|push topic|0|-|skip-rebase|engine=none branch=topic head=end ref=end ahead=1 dirty=- tree=feature.txt:feature,file.txt:orig,main-advanced.txt:advanced,other.txt:orig restack=- remote=end map=1
a dirty tree is refused before any mutation|clean dirty|create topic --reuse --replay|1|-|dirty|engine=none branch=topic head=pre ref=pre ahead=1 dirty= M file.txt tree=feature.txt:feature,file.txt:orig,other.txt:orig restack=- remote=pre map=-
a merge commit in the range is refused and routed to the rebase engine|clean merge|create topic --reuse --replay|1|-|merges|engine=none branch=topic head=end ref=end ahead=3 dirty=- tree=feature.txt:feature,file.txt:orig,other.txt:orig,side.txt:side restack=- remote=pre map=-
--reuse --replay over a conflict aborts back to the pre-replay branch and names both recovery paths|conflict|create topic --reuse --replay|1|-|aborted|engine=none branch=topic head=pre ref=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
--keep-on-conflict over a conflicting replay aborts it and hands the tree back on its pre-replay branch|conflict|create topic --reuse --replay --keep-on-conflict|76|wt|unrebased|engine=none branch=topic head=pre ref=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
--reuse --replay on a merged branch refuses rather than replaying the merged work onto its own squash|conflict merged-pr|create topic --reuse --replay|1|-|reuse-merged|engine=none branch=topic head=pre ref=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
--restack --replay over a published branch pauses the sequencer with a bound token and the branch unmoved|conflict publish|create topic --restack --replay|1|-|paused|engine=replay branch=detached head=base ref=pre ahead=0 dirty=UU file.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:pre,publicationrepository:origin,publicationref:refs/heads/topic,orig:pre,base:base,pending:true,token:bound,mode:replay remote=pre map=unmapped
--restack --replay over an unpublished branch pauses with no remote lease|conflict|create topic --restack --replay|1|-|paused|engine=replay branch=detached head=base ref=pre ahead=0 dirty=UU file.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:-,publicationrepository:origin,publicationref:refs/heads/topic,orig:pre,base:base,pending:true,token:bound,mode:replay remote=- map=unmapped
continue completes the resolved replay and authorizes its exact head|conflict publish restack-replay resolve|restack continue topic|0|completed|map:1|engine=none branch=topic head=rebased ref=head ahead=1 dirty=- tree=file.txt:resolved,other.txt:orig restack=remote:origin,branch:topic,expected:pre,publicationrepository:origin,publicationref:refs/heads/topic,mapped:head,authorized:head remote=pre map=1
push after a completed replay publishes the rewritten head|conflict publish restack-replay resolve continue|push topic|0|-|skip-rebase|engine=none branch=topic head=end ref=end ahead=1 dirty=- tree=file.txt:resolved,other.txt:orig restack=- remote=end map=1
skip drops the represented commit and replays the refresh-only commit|merged restack-replay|restack skip topic|0|completed|map:2d|engine=none branch=topic head=rebased ref=head ahead=1 dirty=- tree=file.txt:already merged plus main follow-up,other.txt:orig,refresh-only.txt:refresh only restack=remote:origin,branch:topic,expected:pre,publicationrepository:origin,publicationref:refs/heads/topic,mapped:head,authorized:head remote=pre map=2d
abort restores the pre-replay branch and clears the record|conflict restack-replay|restack abort topic|0|aborted|-|engine=none branch=topic head=pre ref=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
continue with HEAD checked out onto the branch is refused|conflict second restack-replay raw-checkout|restack continue topic|1|-|refusal:replay-mismatch|engine=replay branch=topic head=end ref=end ahead=2 dirty=- tree=file.txt:feature,other.txt:orig,second.txt:second restack=remote:origin,branch:topic,expected:-,publicationrepository:origin,publicationref:refs/heads/topic,orig:end,base:base,pending:true,token:bound,mode:replay remote=- map=unmapped-head
abort with HEAD checked out onto the branch restores it|conflict second restack-replay raw-checkout|restack abort topic|0|aborted|-|engine=none branch=topic head=end ref=end ahead=2 dirty=- tree=file.txt:feature,other.txt:orig,second.txt:second restack=- remote=- map=-
abort after a hand cherry-pick quit refuses to force the checkout over the unmerged index|conflict restack-replay raw-quit|restack abort topic|1|-|unreattachable|engine=none branch=detached head=base ref=pre ahead=0 dirty=UU file.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:-,publicationrepository:origin,publicationref:refs/heads/topic,orig:pre,base:base,pending:true,token:unbound,mode:replay remote=- map=unmapped
abort after a hand cherry-pick abort clears the orphaned record and reattaches the branch|conflict restack-replay raw-abort|restack abort topic|0|cleared|-|engine=none branch=topic head=pre ref=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=- map=-
remote movement while paused refuses continue and leaves the replay paused|conflict publish restack-replay resolve move-remote|restack continue topic|1|-|remote-moved|engine=replay branch=detached head=base ref=pre ahead=0 dirty=M  file.txt tree=file.txt:main-side,other.txt:orig restack=remote:origin,branch:topic,expected:pre,publicationrepository:origin,publicationref:refs/heads/topic,orig:pre,base:base,pending:true,token:bound,mode:replay remote=external map=unmapped
abort stays available after remote movement|conflict publish restack-replay resolve move-remote|restack abort topic|0|aborted|-|engine=none branch=topic head=pre ref=pre ahead=1 dirty=- tree=file.txt:feature,other.txt:orig restack=- remote=external map=-
remote movement after authorization fails the exact lease|clean replay move-remote|push topic|1|-|skip-rebase+lease-rejected|engine=none branch=topic head=end ref=end ahead=1 dirty=- tree=feature.txt:feature,file.txt:orig,main-advanced.txt:advanced,other.txt:orig restack=remote:origin,branch:topic,expected:pre,mapped:end,authorized:end remote=external map=1
--replay without an engine to modify is refused|plain|create topic --replay|1|-|bare-flag|engine=none branch=topic head=pre ref=pre ahead=1 dirty=- tree=file.txt:orig,fix.txt:fix,other.txt:orig restack=- remote=- map=-
'

echo "=== worktree create --replay (the policy-blocked restack engine) ==="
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
  # The state column's trailing map= carries a hop-shape list, expanded here
  # from the same renderer the err column's map: spec draws its lines from.
  want_state="${want_state% map=*} map=$(map_file_text "${want_state##* map=}")"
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
echo "=== must-fail control: with the keep cut, a conflicting --keep-on-conflict replay fails ==="

# The row above pins that --keep-on-conflict hands a conflicting replay's tree
# back. The defect planted here is the replay arm's call to the keep exit, on a
# private package copy: the same replay then fails as a plain one does.
build keep-mutant conflict
mkdir -p "$ROOT/pkg"
cp -R "$(cd "$TEST_DIR/.." && pwd)" "$ROOT/pkg/worktree"
keep_mutant="$ROOT/pkg/worktree/scripts/worktree"
assert_eq "$(grep -c 'keep_unrebased_worktree replay "\$CONFLICT_FILES"$' "$keep_mutant")" "1" \
  "control finds the replay arm's keep exit"
sed -i.bak 's/keep_unrebased_worktree replay "\$CONFLICT_FILES"$/: "keep cut"/' "$keep_mutant"
rm -f -- "${keep_mutant:?}.bak"
assert_eq "$(grep -c 'keep_unrebased_worktree replay "\$CONFLICT_FILES"$' "$keep_mutant")" "0" \
  "control cuts it only in its private copy"
keep_mutant_rc=0
(cd "$MAIN" && PATH="$NOREBASE_PATH" "$keep_mutant" create "$ISSUE" --reuse --replay --keep-on-conflict \
  >"$ROOT/keep-mutant.out" 2>"$ROOT/keep-mutant.err") || keep_mutant_rc=$?
assert_eq "$keep_mutant_rc" "1" "control: the mutant fails the replay it should have kept"
assert_eq "$(grep -c '^worktree-reuse-unrebased: ' "$ROOT/keep-mutant.err" || true)" "0" \
  "control: the mutant never reports the kept tree"

echo
echo "=== restack continue runs the commit hooks under the branch's committed settings ==="

# The commit-msg hook is the commit-guards resolver, which reads an exported
# key ahead of the tree's committed settings. The control cuts the scrub from
# the replay continue in a private package copy, made beside a copy of
# commit-guards as the shipped script stands beside it.
settings_read() { # SCRIPT WORLD
  build "$2" settings-conflict publish restack-replay resolve
  cat >"$MAIN/.git/hooks/commit-msg" <<HOOK
#!/usr/bin/env bash
set -euo pipefail
source "$SETTINGS_LIB"
gg_setting COMMIT_GUARDS_CHANGELOG_PATHS built-in-default >"$ROOT/hook.read"
HOOK
  chmod +x "$MAIN/.git/hooks/commit-msg"
  local rc=0
  (cd "$MAIN" && PATH="$NOREBASE_PATH" "$1" restack continue "$ISSUE" >"$ROOT/out" 2>&1) || rc=$?
  printf 'rc=%s read=%s' "$rc" "$(cat "$ROOT/hook.read" 2>/dev/null || printf -- -)"
}
assert_eq "$(settings_read "$WORKTREE_SCRIPT" settings-fixed)" "rc=0 read=branch-value" \
  "the replay continue's commit-msg hook reads the branch's value, not the main checkout's"
mkdir -p "$TMP_ROOT/settings-pkg"
cp -R "$(cd "$TEST_DIR/.." && pwd)" "$TMP_ROOT/settings-pkg/worktree"
cp -R "$(cd "$TEST_DIR/../.." && pwd)/commit-guards" "$TMP_ROOT/settings-pkg/commit-guards"
settings_mutant="$TMP_ROOT/settings-pkg/worktree/scripts/worktree"
sed -i.bak 's/(GIT_EDITOR=true without_committed_settings git -C "\$WT_PATH" cherry-pick --continue/(GIT_EDITOR=true git -C "$WT_PATH" cherry-pick --continue/' "$settings_mutant"
rm -f -- "${settings_mutant:?}.bak"
assert_eq "$(grep -c 'without_committed_settings git -C "\$WT_PATH" cherry-pick --continue' "$settings_mutant")" "0" \
  "control cuts the scrub only in its private copy"
assert_eq "$(settings_read "$settings_mutant" settings-mutant)" "rc=0 read=main-value" \
  "must-fail: with the scrub cut, the hook reads the main checkout's value"

offline_replay_case() {
  local mount="$1" action="$2" actual="" expected="" repair_help="" private_dir="" config="" recorded=""
  local cleanup_rc=0 recovery_rc=0 want_rc=0 want_unowned=""
  build "offline-$mount" conflict restack-replay
  # Pause first, then land the original head without changing the paused base.
  git -C "$MAIN" merge -q --no-ff --no-edit -s ours "refs/heads/$ISSUE"
  git -C "$MAIN" push -q origin main
  git -C "$MAIN" merge-base --is-ancestor "refs/heads/$ISSUE" origin/main
  git -C "$MAIN" branch --no-track unowned "$PRE"
  [[ -n "$(paused_state_dir)" && -z "$(git -C "$WT" branch --show-current)" ]]
  private_dir="$(git -C "$WT" rev-parse --absolute-git-dir)"
  case "$mount" in
    relative)
      repair_help="$(git worktree repair -h 2>&1 || true)"
      if [[ "$repair_help" != *relative-paths* ]]; then
        printf '%s\n' 'skip: Git lacks relative worktree registrations'
        return 0
      fi
      git -C "$MAIN" worktree repair --relative-paths "$WT"
      recorded="$(cat -- "$private_dir/gitdir")"
      [[ "$recorded" == ../* ]] || return 2
      ;;
    unreadable)
      config="$private_dir/config.worktree"
      chmod 000 -- "$config"
      if [[ -r "$config" ]]; then
        chmod 600 -- "$config"
        printf '%s\n' 'skip: caller can read owner-unreadable files'
        return 0
      fi
      want_rc=1
      want_unowned="$PRE refs/heads/unowned"
      ;;
  esac
  git -C "$MAIN" worktree lock --reason portable "$WT"
  mv -- "$WT" "$ROOT/portable"
  if [[ "$mount" == empty ]]; then
    # An empty mountpoint can discover the repository above it.
    make_repo "${WT%/*}"
    mkdir -- "$WT"
    [[ "$(git -C "$WT" rev-parse --show-toplevel)" == "${WT%/*}" ]]
  else
    [[ ! -e "$WT" ]]
  fi
  (cd "$MAIN" && PATH="$NOREBASE_PATH" "$WORKTREE_SCRIPT" cleanup >"$ROOT/cleanup.out" 2>"$ROOT/cleanup.err") || cleanup_rc=$?
  if [[ "$mount" == unreadable ]]; then chmod 600 -- "$config"; fi
  assert_eq "$(git -C "$MAIN" show-ref --verify "refs/heads/$ISSUE" 2>/dev/null || true)" "$PRE refs/heads/$ISSUE" \
    "$mount mountpoint: cleanup keeps the original ref of the locked replay"
  assert_eq "$cleanup_rc:$(git -C "$MAIN" show-ref --verify refs/heads/unowned 2>/dev/null || true)" "$want_rc:$want_unowned" \
    "$mount mountpoint: cleanup handles the unowned merged ref according to read availability"
  if [[ "$mount" == empty ]]; then rmdir -- "$WT"; fi
  mv -- "$ROOT/portable" "$WT"
  case "$action" in
    abort) expected="$PRE" ;;
    continue)
      step resolve
      expected="$END"
      ;;
  esac
  (cd "$MAIN" && PATH="$NOREBASE_PATH" "$WORKTREE_SCRIPT" restack "$action" "$ISSUE" >"$ROOT/recovery.out" 2>"$ROOT/recovery.err") || recovery_rc=$?
  case "$action" in
    abort) actual="$(git -C "$WT" rev-parse HEAD)" ;;
    continue) actual="$(git -C "$WT" rev-parse HEAD^)" ;;
  esac
  assert_eq "$recovery_rc:$(git -C "$WT" branch --show-current):$actual" "0:$ISSUE:$expected" \
    "$mount mountpoint: guarded $action reattaches the replay after remount"
}

echo "=== cleanup with a locked worktree offline during replay ==="
offline_replay_case absent abort
offline_replay_case empty continue
offline_replay_case relative abort
offline_replay_case unreadable abort

echo
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
