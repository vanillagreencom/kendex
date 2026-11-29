#!/usr/bin/env bash
# `cleanup` and `remove` against squash-merged branches: one table, a row per
# scenario. A squash merge rewrites the branch into a separate commit, so
# ancestry reports every merged worktree as pending and the forge's merged
# pull request is the only proof left; a lookup that cannot answer is not a
# merge, a pull request merged elsewhere (another base, a fork, a redirected
# repository) is not a merge here, and a branch whose tip is not the head the
# pull request merged is kept with its work.
#
# A row's fixture is a word list of steps building a fresh checkout with an
# issue worktree at trees/topic; the gh column is the answer the stub gives;
# the command runs from the main checkout; the row pins the exit status,
# stdout, stderr whole and what is left (the worktree, its index, the branch
# tip, a second worktree, and a rewrite map, registration, and lease where the
# row has them).
set -euo pipefail
# The fixture sets its default branch without a GitHub settings read.
export WORKTREE_DEFAULT_BRANCH=main
# A pre-commit hook exports GIT_DIR and GIT_INDEX_FILE, which point every git
# call below at the real repository; -C overrides neither.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/messages.sh
source "$TEST_DIR/lib/messages.sh"
# shellcheck source=lib/github-origin.sh
source "$TEST_DIR/lib/github-origin.sh"
PACKAGE_DIR="$(cd "$TEST_DIR/.." && pwd)"
WORKTREE_SCRIPT="${WORKTREE_SCRIPT:-$PACKAGE_DIR/scripts/worktree}"
GUARD_SCRIPT="$PACKAGE_DIR/scripts/worktree-session-guard"

TMP_ROOT="$(mktemp -d)" || { echo "worktree_cleanup_merged_pr: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "worktree_cleanup_merged_pr: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "worktree_cleanup_merged_pr: scratch=resolve-failed" >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT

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

# `gh pr list --state merged --head <branch> --base <default>` answers from
# GH_MERGED_PRS, a newline-separated "<branch> <base> <head-oid> <number>
# <cross-repo 0|1>" table, printed back in the
# `--jq '.[] | "\(.headRefOid) \(.number)"'` shape the script asks for.
#
# The stub honours every filter, because each one guards a forced delete: the
# oid column makes a name-only match visible, a row is answered only when the
# query asked for merged pull requests on the base it names, a cross-repository
# row is answered only when the query did not ask to exclude them, and a query
# carrying a GH_REPO redirect is answered for that OTHER repository. Dropping
# any of them from the implementation has to fail a row here.
#
# GH_FAIL=1 makes the query fail the way a network or auth error does.
# GH_STDERR_NOISE=1 prints gh's routine chatter on stderr beside a good answer.
# GH_NOISE=1 puts that chatter on STDOUT, where it contaminates the answer.
# FAIL_REGISTRATION_HEAD=1 makes the registration metadata read fail after Git
# has already enumerated the worktree. lib/gh-credential.sh answers for the
# credential first.
REAL_HEAD="$(command -v head)" || exit 2
mkdir -p "$TMP_ROOT/bin"
{
  printf '#!/usr/bin/env bash\nset -uo pipefail\nsource %q\n' "$TEST_DIR/lib/gh-credential.sh"
  cat <<'STUB'
if [[ "${GH_FAIL:-0}" == "1" ]]; then
  echo "gh: could not reach api.github.com" >&2
  exit 1
fi
if [[ "${GH_STDERR_NOISE:-0}" == "1" ]]; then
  echo "A new release of gh is available: 2.40.0 -> 2.63.2" >&2
fi
if [[ "${GH_NOISE:-0}" == "1" ]]; then
  echo "A new release of gh is available: 2.40.0 -> 2.63.2"
fi
branch=""
base=""
state=""
jq_expr=""
json_fields=""
prev=""
for arg in "$@"; do
  case "$prev" in
    --head) branch="$arg" ;;
    --base) base="$arg" ;;
    --state) state="$arg" ;;
    --json) json_fields="$arg" ;;
    --jq) jq_expr="$arg" ;;
  esac
  prev="$arg"
done
# An unfiltered query is not the query under test: answer nothing rather than
# letting a row pass on a filter the implementation stopped sending.
[[ "$state" == "merged" ]] || exit 0
# A redirected query answers for the repository it was pointed at, not this
# checkout. GH_REDIRECT_OID is that other repository's same-named branch.
if [[ "${GH_REPO:-}" != github.com/acme/widgets || "${GH_HOST:-}" != github.com || -n "${GITHUB_REPOSITORY:-}" ]]; then
  printf '%s %s\n' "${GH_REDIRECT_OID:-0000000}" 999
  exit 0
fi
excludes_forks=0
case "$json_fields:$jq_expr" in
  *isCrossRepository*:*isCrossRepository*) excludes_forks=1 ;;
esac
while read -r want want_base oid number cross; do
  [[ -n "$want" ]] || continue
  [[ "$want" == "$branch" ]] || continue
  [[ -z "$base" || "$want_base" == "$base" ]] || continue
  [[ "$excludes_forks" == 1 && "${cross:-0}" == 1 ]] && continue
  printf '%s %s\n' "$oid" "$number"
done <<<"${GH_MERGED_PRS:-}"
exit 0
STUB
} >"$TMP_ROOT/bin/gh"
chmod +x "$TMP_ROOT/bin/gh"
cat >"$TMP_ROOT/bin/head" <<STUB
#!/usr/bin/env bash
set -euo pipefail
target=""
for arg in "\$@"; do target="\$arg"; done
if [[ "\${FAIL_REGISTRATION_HEAD:-0}" == 1 && "\$target" == */worktrees/*/gitdir ]]; then
  exit 1
fi
exec "$REAL_HEAD" "\$@"
STUB
chmod +x "$TMP_ROOT/bin/head"
export PATH="$TMP_ROOT/bin:$PATH"

# A git that fails `worktree list` and passes everything else through.
mkdir -p "$TMP_ROOT/failgit"
cat >"$TMP_ROOT/failgit/git" <<STUB
#!/usr/bin/env bash
set -uo pipefail
prev=""
for arg in "\$@"; do
  if [[ "\$prev" == "worktree" && "\$arg" == "list" ]]; then
    echo "fatal: not a git repository (stubbed failure)" >&2
    exit 128
  fi
  prev="\$arg"
done
exec "$(command -v git)" "\$@"
STUB
chmod +x "$TMP_ROOT/failgit/git"

# A PATH holding every tool the script reaches for EXCEPT gh: shadowing gh is
# impossible, `command -v` answers from PATH alone. bash and sh are on the
# list so a shebang resolved through PATH keeps working.
mkdir -p "$TMP_ROOT/nogh"
for tool in bash sh git grep sed awk cat cut tr sort uniq wc head tail find ln rm rmdir \
            mkdir mv cp ls readlink realpath dirname basename mktemp date id \
            hostname ps kill sleep touch chmod stat printf env flock jq paste; do
  tool_path="$(command -v "$tool" 2>/dev/null || true)"
  [[ -n "$tool_path" ]] && ln -sf "$tool_path" "$TMP_ROOT/nogh/$tool"
done

# --- fixtures -----------------------------------------------------------------

ROOT=""
MAIN=""
WT=""
OTHER=""
TIP=""     # topic's tip at the end of the fixture
MERGED=""  # the tip the squash merge landed, when a later commit moved past it
ROW_PATH=""
ROW_ENV=()
MAP_FILE=""
MAP_EXPECTED=""
LEASE_EXPECTED=""

make_repo() {
  mkdir -p "$MAIN"
  git -C "$MAIN" init -q -b main
  git -C "$MAIN" config user.email test@example.com
  git -C "$MAIN" config user.name Test
  git -C "$MAIN" config commit.gpgsign false
  git -C "$MAIN" config gc.auto 0
  git -C "$MAIN" config maintenance.auto false
  printf 'base\n' >"$MAIN/base.txt"
  git -C "$MAIN" add base.txt
  git -C "$MAIN" commit -q -m base
  printf 'WORKTREE_BASE_DIR="../trees"\n' >"$MAIN/.env.local"
  git init -q --bare "$ROOT/origin.git"
  fixture_github_origin "$MAIN" "$ROOT/origin.git"
  git -C "$MAIN" push -q -u origin main
}

# A branch with one commit of its own, checked out in its own worktree.
# Nothing lands on main, so it is unmerged by both proofs until squashed.
add_branch_tree() {
  local name="$1"
  git -C "$MAIN" worktree add -q -b "$name" "$ROOT/trees/$name" main
  printf '%s\n' "$name" >"$ROOT/trees/$name/$name.txt"
  git -C "$ROOT/trees/$name" add "$name.txt"
  git -C "$ROOT/trees/$name" commit -q -m "$name: work"
}

step() {
  local map_old="" map_new=""
  case "$1" in
    tree)
      make_repo
      add_branch_tree topic
      ;;
    git-only) git -C "$MAIN" remote set-url origin "$ROOT/origin.git" ;;
    merge)
      git -C "$MAIN" merge -q --no-ff -m 'merge topic' topic
      git -C "$MAIN" push -q origin main
      ;;
    # Land the branch's content on main as a separate commit, exactly as a
    # squash merge does: the branch tip stays outside main's history forever.
    squash)
      printf 'topic\n' >"$MAIN/topic.txt"
      git -C "$MAIN" add topic.txt
      git -C "$MAIN" commit -q -m 'topic: work (squashed)'
      git -C "$MAIN" push -q origin main
      MERGED="$(git -C "$MAIN" rev-parse refs/heads/topic)"
      if ! git -C "$MAIN" cat-file -e origin/main:topic.txt; then
        echo "FIXTURE: the squash did not land on origin/main" >&2
        exit 2
      fi
      # Ancestry must genuinely fail, or a row proves nothing about the
      # pull-request lookup: it would pass on the ancestry arm alone.
      if git -C "$MAIN" merge-base --is-ancestor topic origin/main; then
        echo "FIXTURE: the squashed branch is an ancestor of origin/main" >&2
        exit 2
      fi
      ;;
    other) add_branch_tree other; OTHER="$ROOT/trees/other" ;;
    # The second tree squash-merged the same way, after `other`.
    squash-other)
      printf 'other\n' >"$MAIN/other.txt"
      git -C "$MAIN" add other.txt
      git -C "$MAIN" commit -q -m 'other: work (squashed)'
      git -C "$MAIN" push -q origin main
      if git -C "$MAIN" merge-base --is-ancestor other origin/main; then
        echo "FIXTURE: the squashed other branch is an ancestor of origin/main" >&2
        exit 2
      fi
      ;;
    follow-up)
      printf 'follow-up\n' >"$WT/followup.txt"
      git -C "$WT" add followup.txt
      git -C "$WT" commit -q -m 'topic: follow-up work'
      ;;
    scratch) printf 'uncommitted\n' >"$WT/scratch.txt" ;;
    detach) git -C "$WT" checkout -q --detach ;;
    drop-ref) git -C "$MAIN" update-ref -d refs/heads/topic ;;
    map)
      MAP_FILE="$(git -C "$WT" rev-parse --git-path kendex-rebase-map)" || exit 2
      map_old="$(git -C "$WT" rev-parse HEAD^)" || exit 2
      map_new="$(git -C "$WT" rev-parse HEAD)" || exit 2
      MAP_EXPECTED="rebase-hop:
rebase-map: $map_old $map_new"
      printf '%s\n' "$MAP_EXPECTED" >"$MAP_FILE"
      ;;
    lease)
      "$GUARD_SCRIPT" claim "$WT" --owner topic >/dev/null
      LEASE_EXPECTED=topic
      ;;
    # `git branch -d` accepts a branch merged into its configured upstream;
    # the tracking it sets is what the row's remove must not decide on.
    upstream)
      git -C "$WT" push -q -u origin topic
      if ! git -C "$MAIN" branch --format='%(refname:short) %(upstream:short)' | grep -qx 'topic origin/topic'; then
        echo "FIXTURE: the pushed branch does not track origin/topic" >&2
        exit 2
      fi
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
  WT="$ROOT/trees/topic"
  OTHER="" TIP="" MERGED="" ROW_PATH="$PATH" MAP_FILE="" MAP_EXPECTED="" LEASE_EXPECTED=""
  ROW_ENV=()
  for word in "$@"; do step "$word"; done
  TIP="$(git -C "$MAIN" rev-parse --verify --quiet refs/heads/topic || true)"
  [[ -n "$MERGED" && "$MERGED" != "$TIP" ]] || MERGED=""
}

# The gh column: what the stub answers, as environment for the run.
gh_env() {
  case "$1" in
    none) ;;
    merged) ROW_ENV=("GH_MERGED_PRS=topic main $TIP 42") ;;
    merged-old) ROW_ENV=("GH_MERGED_PRS=topic main $MERGED 42") ;;
    side-base) ROW_ENV=("GH_MERGED_PRS=topic feature-x $TIP 42") ;;
    fork) ROW_ENV=("GH_MERGED_PRS=topic main $TIP 42 1") ;;
    redirect) ROW_ENV=("GH_REPO=someone-else/other-repo" "GH_HOST=other.example" "GITHUB_REPOSITORY=someone-else/other-repo" "GH_REDIRECT_OID=$TIP") ;;
    fail) ROW_ENV=("GH_FAIL=1") ;;
    stale-keyring) ROW_ENV=("GH_TOKEN=ghp_stale" "GH_MERGED_PRS=topic main $TIP 42") ;;
    stale-keyring-both)
      ROW_ENV=("GH_TOKEN=ghp_stale" "GH_MERGED_PRS=topic main $TIP 42
other main $(git -C "$MAIN" rev-parse refs/heads/other) 43")
      ;;
    stale-no-keyring) ROW_ENV=("GH_TOKEN=ghp_stale" "GH_KEYRING=none" "GH_MERGED_PRS=topic main $TIP 42") ;;
    noise-out) ROW_ENV=("GH_NOISE=1") ;;
    noise-err) ROW_ENV=("GH_STDERR_NOISE=1" "GH_MERGED_PRS=topic main $TIP 42") ;;
    registration-fail) ROW_ENV=("FAIL_REGISTRATION_HEAD=1" "GH_MERGED_PRS=topic main $TIP 42") ;;
    no-gh) ROW_PATH="$TMP_ROOT/nogh" ;;
    failing-git) ROW_PATH="$TMP_ROOT/failgit:$PATH" ;;
    *)
      echo "UNKNOWN-GH-SPEC: $1" >&2
      exit 2
      ;;
  esac
}

# --- rendering ------------------------------------------------------------------

# Paths and commits by their names; a literal semicolon is escaped before the
# lines are joined on it.
alias_text() {
  message_records |
  sed -e "s|$WT|<wt>|g" -e "s|${OTHER:-NONE}|<other>|g" -e "s|${MAP_FILE:-NONE}|<map>|g" \
    -e "s|$MAIN|<main>|g" \
    -e "s|$WORKTREE_SCRIPT|<worktree>|g" -e "s|${TIP:-NONE}|<tip>|g" -e "s|${MERGED:-NONE}|<merged>|g" \
    -e 's/;/\\;/g' |
    paste -s -d ';' -
}

state() {
  local tree=absent dirty="-" branch=absent other="-" oid="" map="" map_contents="" registered="" registrations="" lease="" lease_json="" lease_suffix=""
  if [[ -e "$WT" ]]; then
    tree=present
    dirty="$(git -C "$WT" status --porcelain | paste -s -d ',' -)"
  fi
  oid="$(git -C "$MAIN" rev-parse --verify --quiet refs/heads/topic || true)"
  if [[ -n "$oid" && "$oid" == "$TIP" ]]; then branch=tip
  elif [[ -n "$oid" ]]; then branch="$oid"
  fi
  if [[ -n "$OTHER" ]]; then
    other=absent
    [[ -e "$OTHER" ]] && other=present
  fi
  if [[ -n "$MAP_FILE" ]]; then
    map=gone
    if [[ -f "$MAP_FILE" ]]; then
      map=changed
      map_contents="$(cat -- "$MAP_FILE")" || return 1
      [[ "$map_contents" == "$MAP_EXPECTED" ]] && map=intact
    fi
    registered=absent
    registrations="$(git -C "$MAIN" worktree list --porcelain)" || return 1
    grep -qxF -- "worktree $WT" <<<"$registrations" && registered=present
    if [[ -n "$LEASE_EXPECTED" ]]; then
      lease=gone
      if lease_json="$("$GUARD_SCRIPT" status "$WT" --repo "$MAIN" 2>/dev/null)"; then
        lease="$(jq -r '.owner // "unknown"' <<<"$lease_json")" || return 1
      fi
      lease_suffix=" lease=$lease"
    fi
    printf 'tree=%s dirty=%s branch=%s other=%s map=%s registered=%s%s' "$tree" "${dirty:--}" "$branch" "$other" "$map" "$registered" "$lease_suffix"
    return
  fi
  printf 'tree=%s dirty=%s branch=%s other=%s' "$tree" "${dirty:--}" "$branch" "$other"
}

run() {
  local -a argv
  local rc=0 i
  read -r -a argv <<<"$1"
  for i in "${!argv[@]}"; do
    [[ "${argv[i]}" == @topic ]] && argv[i]="$WT"
  done
  (cd "$MAIN" && env PATH="$ROW_PATH" ${ROW_ENV[@]+"${ROW_ENV[@]}"} "$WORKTREE_SCRIPT" "${argv[@]}" >"$ROOT/out" 2>"$ROOT/err") || rc=$?
  printf 'rc=%s out=%s err=%s %s' "$rc" "$(alias_text <"$ROOT/out")" "$(alias_text <"$ROOT/err")" "$(state)"
}

# --- the expected text ----------------------------------------------------------

MANUAL='  After verifying it is safe, delete manually with: git -C "<main>" branch -D "topic"'


out_text() {
  case "$1" in
    -) printf '' ;;
    cleaned) printf 'worktree-cleaned: <wt>' ;;
    removed) printf 'worktree-removed: <wt>' ;;
    *) printf 'UNKNOWN-OUT-SPEC:%s' "$1" ;;
  esac
}

err_text() {
  case "$1" in
    -) printf '' ;;
    other-unmerged) printf 'worktree-cleanup-unmerged: <other>' ;;
    keyring) printf 'worktree-github-auth: fallback=keyring' ;;
    unmerged|moved) printf 'worktree-cleanup-unmerged: <wt>' ;;
    undetermined:*) printf 'worktree-cleanup-merge-unverified: <wt>' ;;
    detached) printf 'worktree-cleanup-detached: <wt>' ;;
    no-ref) printf 'worktree-cleanup-branch-missing: topic' ;;
    map) printf 'worktree-cleanup-rebase-map: <map>' ;;
    registration) printf 'worktree-cleanup-registration-unreadable: <wt>' ;;
    enumeration-failed) printf 'worktree-cleanup-enumeration-failed: 128' ;;
    deleted) printf 'worktree-branch-deleted: topic' ;;
    kept-unmerged|kept-moved|kept-undetermined:*) printf 'worktree-branch-delete-failed: topic' ;;
    *) printf 'UNKNOWN-ERR-SPEC:%s' "$1" ;;
  esac
}

# --- the rows ---------------------------------------------------------------------
# label|fixture|gh|command|rc|out|err|state
ROWS='
cleanup collects the squash-merged worktree on the merged pull request and names the one it keeps|tree squash other|merged|cleanup|0|cleaned|other-unmerged|tree=absent dirty=- branch=absent other=present
a lookup that fails keeps the worktree and says the status could not be determined|tree squash|fail|cleanup|0|-|undetermined:gh: could not reach api.github.com |tree=present dirty=- branch=tip other=-
a stale GH_TOKEN yields to the keyring login, which proves the squash merge|tree squash|stale-keyring|cleanup|0|cleaned|keyring|tree=absent dirty=- branch=absent other=-
a stale GH_TOKEN with no keyring login keeps the worktree as undetermined, not unmerged|tree squash|stale-no-keyring|cleanup|0|-|undetermined:HTTP 401|tree=present dirty=- branch=tip other=-
gh chatter on stdout is an unreadable answer, not a row that did not match|tree squash|noise-out|cleanup|0|-|undetermined:gh returned a row this cannot read: A new release of gh is available: 2.40.0 -> 2.63.2|tree=present dirty=- branch=tip other=-
a missing gh keeps the worktree and is named|tree squash|no-gh|cleanup|0|-|undetermined:gh is not installed|tree=present dirty=- branch=tip other=-
a detached worktree is named, not passed over|tree detach|none|cleanup|0|-|detached|tree=present dirty=- branch=tip other=-
a worktree whose branch ref is gone is named|tree drop-ref|none|cleanup|0|-|no-ref|tree=present dirty=A  base.txt,A  topic.txt branch=absent other=-
gh chatter on stderr neither disables the proof nor counts as a row|tree squash other|noise-err|cleanup|0|cleaned|other-unmerged|tree=absent dirty=- branch=absent other=present
a registration lookup failure is nonzero and preserves the worktree, branch, registration, and map|tree squash map|registration-fail|cleanup|1|-|registration|tree=present dirty=- branch=tip other=- map=intact registered=present
a non-empty rebase map precedes stale lease release and keeps every record|tree squash map lease|merged|cleanup --stale --ttl-minutes 0|0|-|map|tree=present dirty=- branch=tip other=- map=intact registered=present lease=topic
a branch past its merged pull request is kept with its work|tree squash follow-up scratch|merged-old|cleanup|0|-|moved|tree=present dirty=?? scratch.txt branch=tip other=-
a pull request merged into another base collects nothing|tree|side-base|cleanup|0|-|unmerged|tree=present dirty=- branch=tip other=-
a fork pull request does not vouch for this branch|tree|fork|cleanup|0|-|unmerged|tree=present dirty=- branch=tip other=-
a GH_REPO redirect does not answer for this checkout|tree|redirect|cleanup|0|-|unmerged|tree=present dirty=- branch=tip other=-
a Git-only origin keeps a squash tip even if gh could claim that exact tip|tree squash git-only|redirect|cleanup|0|-|unmerged|tree=present dirty=- branch=tip other=-
a Git-only origin collects a topic in the native Git history|tree merge git-only|fail|cleanup|0|cleaned|-|tree=absent dirty=- branch=absent other=-
a failed enumeration is not a clean sweep|tree|failing-git|cleanup|1|-|enumeration-failed|tree=present dirty=- branch=tip other=-
remove keeps a branch past its merged pull request|tree squash follow-up scratch|merged-old|remove @topic|1|removed|kept-moved|tree=absent dirty=- branch=tip other=-
remove deletes a squash-merged branch on the merged pull request|tree squash|merged|remove @topic|0|removed|deleted|tree=absent dirty=- branch=absent other=-
remove keeps an unmerged branch|tree|none|remove @topic|1|removed|kept-unmerged|tree=absent dirty=- branch=tip other=-
remove keeps a branch merged only into its own upstream|tree upstream|none|remove @topic|1|removed|kept-unmerged|tree=absent dirty=- branch=tip other=-
remove tells an unanswered lookup apart from a proven-unmerged branch|tree squash|fail|remove @topic|1|removed|kept-undetermined:gh: could not reach api.github.com |tree=absent dirty=- branch=tip other=-
remove keeps the branch when a stale GH_TOKEN has no keyring login to yield to|tree squash|stale-no-keyring|remove @topic|1|removed|kept-undetermined:HTTP 401|tree=absent dirty=- branch=tip other=-
'

echo "=== cleanup and remove against squash-merged branches ==="
n=0
while IFS='|' read -r label fixture gh command rc out err want_state; do
  [[ -n "$label$fixture$gh$command$rc$out$err$want_state" ]] || continue
  n=$((n + 1))
  # shellcheck disable=SC2086
  build "row-$n" $fixture
  gh_env "$gh"
  assert_eq "$(run "$command")" "rc=$rc out=$(out_text "$out") err=$(err_text "$err") $want_state" "$label"
done <<<"$ROWS"

# Two squash-merged trees under a stale GH_TOKEN beside a keyring login, with
# WORKTREE_DEFAULT_BRANCH answering before any GitHub read: the credential is
# chosen once for the run, at the first merge lookup, so one fallback record
# and one probe of each credential however many lookups follow. `probes` lists
# the gh calls that are not pull-request reads, `reads` the credential each
# pull-request read used.
echo "=== the read credential is chosen once per run ==="
auth_once() { # NAME SCRIPT
  build "auth-once-$1" tree squash other squash-other
  gh_env stale-keyring-both
  ROW_ENV+=("GH_CREDENTIAL_LOG=$ROOT/credential.log")
  : >"$ROOT/credential.log"
  printf '%s probes=%s reads=%s' "$(WORKTREE_SCRIPT="$2" run cleanup)" \
    "$(awk '$2 != "pr" { print $1, $2, $3 }' "$ROOT/credential.log" | paste -s -d , -)" \
    "$(awk '$2 == "pr" { print $1 }' "$ROOT/credential.log" | paste -s -d , -)"
}
assert_eq "$(auth_once real "$WORKTREE_SCRIPT")" \
  "rc=0 out=worktree-cleaned: <other>;worktree-cleaned: <wt> err=worktree-github-auth: fallback=keyring tree=absent dirty=- branch=absent other=absent probes=ghp_stale api user,keyring auth status reads=keyring,keyring" \
  "two squash-merged trees under a stale GH_TOKEN take one credential choice for the run"

# The cleanup fetch runs before any GitHub read, WORKTREE_DEFAULT_BRANCH
# answering the branch, and under the HTTPS fallback its git call takes the
# router's credential, GH_BOT_TOKEN. The merge read after it still takes the
# user ladder from the environment the run started with: GITHUB_TOKEN's value.
echo "=== a git call's credential stays with that call ==="
auth_after_git() { # NAME SCRIPT
  build "auth-after-git-$1" tree squash
  gh_env merged
  ROW_ENV+=("GITHUB_TOKEN=ghp_user" "GH_BOT_TOKEN=ghp_bot" "KENDEX_GITHUB_GIT_HTTPS_FALLBACK=always" \
    "GH_CREDENTIAL_LOG=$ROOT/credential.log")
  : >"$ROOT/credential.log"
  printf '%s reads=%s' "$(unset GH_TOKEN; WORKTREE_SCRIPT="$2" run cleanup)" \
    "$(awk '$2 == "pr" { print $1 }' "$ROOT/credential.log" | paste -s -d , -)"
}
assert_eq "$(auth_after_git real "$WORKTREE_SCRIPT")" \
  "rc=0 out=worktree-cleaned: <wt> err= tree=absent dirty=- branch=absent other=- reads=ghp_user" \
  "the merge read after a fetch under the HTTPS fallback takes GITHUB_TOKEN, not the bot token"

# must-fail: the git wrapper run in the script's shell leaves the router's
# GH_TOKEN there, and the merge read takes the bot token.
mkdir -p "$TMP_ROOT/git-auth-mutant"
cp -R "$PACKAGE_DIR" "$TMP_ROOT/git-auth-mutant/worktree"
cp -R "$PACKAGE_DIR/../github" "$TMP_ROOT/git-auth-mutant/github"
git_auth_mutant="$TMP_ROOT/git-auth-mutant/worktree/scripts/worktree"
assert_eq "$(grep -cx -- 'git_with_github_https_auth() (' "$git_auth_mutant")" "1" \
  "control: the git wrapper's subshell body opens once"
sed -i.bak -e 's/^git_with_github_https_auth() ($/git_with_github_https_auth() {/' \
  -e '/^git_with_github_https_auth() {$/,/^)$/ s/^)$/}/' "$git_auth_mutant"
assert_eq "$(cmp -s "$git_auth_mutant.bak" "$git_auth_mutant" && printf unchanged || printf changed)" "changed" \
  "control: running the git wrapper in the script's shell changes the script"
rm -f -- "${git_auth_mutant:?}.bak"
assert_eq "$(auth_after_git mutant "$git_auth_mutant")" \
  "rc=0 out=worktree-cleaned: <wt> err= tree=absent dirty=- branch=absent other=- reads=ghp_bot" \
  "must-fail: a git wrapper in the script's shell hands the merge read the bot token"

# must-fail: a merge lookup run in a subshell would choose the credential
# there and forget it; the choice refuses instead, and the lookup it fails
# keeps the tree as undetermined.
mkdir -p "$TMP_ROOT/subshell-mutant"
cp -R "$PACKAGE_DIR" "$TMP_ROOT/subshell-mutant/worktree"
cp -R "$PACKAGE_DIR/../github" "$TMP_ROOT/subshell-mutant/github"
subshell_mutant="$TMP_ROOT/subshell-mutant/worktree/scripts/worktree"
# shellcheck disable=SC2016 # the script's own text, not expanded
subshell_line='        merged_pr_for_branch "$BRANCH" || CLEANUP_MERGE_RC=$?'
assert_eq "$(grep -cxF -- "$subshell_line" "$subshell_mutant")" "1" \
  "control: the cleanup merge lookup occurs once"
sed -i.bak 's/^        merged_pr_for_branch "\$BRANCH" || CLEANUP_MERGE_RC=\$?$/        ( merged_pr_for_branch "$BRANCH" ) || CLEANUP_MERGE_RC=$?/' "$subshell_mutant"
assert_eq "$(cmp -s "$subshell_mutant.bak" "$subshell_mutant" && printf unchanged || printf changed)" "changed" \
  "control: running the lookup in a subshell changes the script"
rm -f -- "${subshell_mutant:?}.bak"
assert_eq "$(auth_once subshell "$subshell_mutant")" \
  "rc=0 out= err=worktree-github-auth-subshell: merged_pr_for_branch main;worktree-cleanup-merge-unverified: <other>;worktree-github-auth-subshell: merged_pr_for_branch main;worktree-cleanup-merge-unverified: <wt> tree=present dirty=- branch=tip other=present probes= reads=" \
  "must-fail: a merge lookup in a subshell refuses its credential choice"

build "map-control" tree squash map
gh_env merged
cp -R "$PACKAGE_DIR" "$ROOT/map-mutant"
map_mutant="$ROOT/map-mutant/scripts/worktree"
assert_eq "$(grep -cF 'if [[ -s "$CLEANUP_MAP_FILE" ]]; then' "$map_mutant")" "1" \
  "control: the cleanup map skip arm occurs once"
sed -i.bak '/^[[:space:]]*if \[\[ -s "\$CLEANUP_MAP_FILE" \]\]; then$/,/^[[:space:]]*fi$/ s/^[[:space:]]*continue$/        : "mutant falls through"/' "$map_mutant"
assert_eq "$(cmp -s "$map_mutant.bak" "$map_mutant" && printf unchanged || printf changed)" "changed" \
  "control: removing the cleanup map preservation changes the script"
rm -f "$map_mutant.bak"
assert_eq "$(grep -cF 'worktree_message cleanup-rebase-map' "$map_mutant")" "1" \
  "control: the map mutant keeps the matched diagnostic"
assert_eq "$(WORKTREE_SCRIPT="$map_mutant" run cleanup)" \
  "rc=0 out=worktree-cleaned: <wt> err=worktree-cleanup-rebase-map: <map> tree=absent dirty=- branch=absent other=- map=gone registered=absent" \
  "control: the map preservation expectation rejects an arm that falls through"

local_branch_case() {
  local case_name="$1" branch=topic/merged.v1 ref="" tip="" moved="" source="" rc=0
  local linked="" probe_dir="" observed_source=""
  local -a config_scope=()
  ROOT="$TMP_ROOT/local-$case_name"
  MAIN="$ROOT/main"
  ref="refs/heads/$branch"
  make_repo
  tip="$(git -C "$MAIN" rev-parse origin/main)"
  git -C "$MAIN" branch --track "$branch" origin/main >/dev/null
  case "$case_name" in
    changed-tip)
      moved="$(git -C "$MAIN" commit-tree 'HEAD^{tree}' -p "$tip" -m 'branch advanced')"
      mkdir "$ROOT/bin"
      # Move the ref once the candidate snapshot exists, before its deletion.
      cat >"$ROOT/bin/git" <<STUB
#!/usr/bin/env bash
set -euo pipefail
if [[ "\$*" == "-C $MAIN worktree list --porcelain -z" ]]; then
  "$(command -v git)" -C "$MAIN" update-ref "$ref" "$moved" "$tip"
  printf 'moved\n' >"$ROOT/moved"
fi
exec "$(command -v git)" "\$@"
STUB
      chmod +x "$ROOT/bin/git"
      (cd "$MAIN" && PATH="$ROOT/bin:$PATH" "$WORKTREE_SCRIPT" cleanup) >"$ROOT/out" 2>"$ROOT/err" || rc=$?
      assert_eq "$(cat "$ROOT/moved")" moved "the fixture moves the candidate after the ancestry snapshot"
      assert_eq "$rc:$(git -C "$MAIN" rev-parse --verify "$ref" 2>/dev/null || true):$(git -C "$MAIN" config "branch.$branch.remote" || true):$(git -C "$MAIN" config "branch.$branch.merge" || true)" \
        "1:$moved:origin:refs/heads/main" "a changed candidate keeps its ref and both upstream settings"
      ;;
    config-lock)
      : >"$MAIN/.git/config.lock"
      (cd "$MAIN" && "$WORKTREE_SCRIPT" cleanup) >"$ROOT/out" 2>"$ROOT/err" || rc=$?
      assert_eq "$rc:$(git -C "$MAIN" rev-parse --verify "$ref" 2>/dev/null || true):$(git -C "$MAIN" config "branch.$branch.remote" || true):$(git -C "$MAIN" config "branch.$branch.merge" || true)" \
        "1:$tip:origin:refs/heads/main" "a refused config write keeps the candidate with its tracking intact"
      rm -- "$MAIN/.git/config.lock"
      rc=0
      (cd "$MAIN" && "$WORKTREE_SCRIPT" cleanup) >"$ROOT/out" 2>"$ROOT/err" || rc=$?
      assert_eq "$rc:$(git -C "$MAIN" show-ref --verify "$ref" 2>/dev/null || true)" "0:" \
        "releasing the config lock lets cleanup prune the candidate"
      if git -C "$MAIN" branch --no-track "$branch" origin/main; then
        assert_eq "$(git -C "$MAIN" for-each-ref --format='%(refname:short) %(upstream)' "$ref")" "$branch " \
          "the recreated branch has no upstream"
      else
        assert_eq failed recreated "the pruned branch name can be recreated"
      fi
      ;;
    included-config|worktree-config|branch-conditional|worktree-conditional)
      source="$ROOT/tracking.conf"
      config_scope=(--file "$source")
      case "$case_name" in
        included-config) git -C "$MAIN" config --add include.path "$source" ;;
        worktree-config)
          source="$MAIN/.git/config.worktree"
          git -C "$MAIN" config extensions.worktreeConfig true
          config_scope=(--worktree)
          ;;
        branch-conditional)
          git -C "$MAIN" config --add "includeIf.onbranch:$branch.path" "$source"
          probe_dir="$MAIN"
          ;;
        worktree-conditional)
          linked="$ROOT/linked"
          git -C "$MAIN" worktree add -q --detach "$linked" "$tip"
          git -C "$MAIN" config --add "includeIf.worktree:$linked.path" "$source"
          probe_dir="$linked"
          ;;
      esac
      git -C "$MAIN" config "${config_scope[@]}" "branch.$branch.remote" origin
      git -C "$MAIN" config "${config_scope[@]}" "branch.$branch.merge" refs/heads/main
      if [[ -n "$probe_dir" ]]; then
        observed_source="$(git -C "$MAIN" config --show-origin "branch.$branch.remote")"
        [[ "$observed_source" != *"$source"* ]] || return 2
        if [[ "$case_name" == branch-conditional ]]; then git -C "$MAIN" switch -q "$branch"; fi
        observed_source="$(git -C "$probe_dir" config --show-origin "branch.$branch.remote")"
        if [[ "$case_name" == branch-conditional ]]; then
          git -C "$MAIN" switch -q main
        elif [[ "$case_name" == worktree-conditional && "$observed_source" != *"$source"* ]]; then
          printf '%s\n' 'skip: Git does not activate worktree conditional includes'
          return 0
        fi
        [[ "$observed_source" == *"$source"* ]] || return 2
      fi
      (cd "$MAIN" && "$WORKTREE_SCRIPT" cleanup) >"$ROOT/out" 2>"$ROOT/err" || rc=$?
      assert_eq "$rc:$(git -C "$MAIN" show-ref --verify "$ref" 2>/dev/null || true):$(git -C "$MAIN" config --local "branch.$branch.remote" || true)" \
        "1:$tip $ref:origin" "$case_name: unretirable tracking keeps the branch and its common config"
      assert_eq "$(grep -cF "$source" "$ROOT/err" || true)" 1 "$case_name: the refusal identifies the tracking source"
      ;;
    missing-perl)
      # The restricted PATH built above excludes Perl as well as gh.
      git -C "$MAIN" branch --no-track unowned "$tip"
      (cd "$MAIN" && PATH="$TMP_ROOT/nogh" "$WORKTREE_SCRIPT" cleanup) >"$ROOT/out" 2>"$ROOT/err" || rc=$?
      assert_eq "$rc:$(grep -c '^worktree-cleanup-local-prune-unavailable:' "$ROOT/err" || true)" "1:1" \
        "missing Perl reports one dependency refusal"
      assert_eq "$(git -C "$MAIN" show-ref --verify "$ref" refs/heads/unowned)" "$tip $ref"$'\n'"$tip refs/heads/unowned" \
        "missing Perl preserves both candidates"
      ;;
  esac
}

# A gitdir condition that holds only while the linked worktree is registered
# reaches the branch's settings through a relative include, beside an include
# of a file that does not exist. Cleanup runs once that worktree is gone,
# beside a merged branch no config file names. The
# summary reads the branches and common settings cleanup left, then the
# upstream a recreated branch and linked worktree see.
conditional_reuse_case() { # NAME SCRIPT
  local branch=topic/merged.v1 ref="" tip="" linked="" git_dir="" rc=0 tracking="" left="" common=""
  ROOT="$TMP_ROOT/conditional-$1"
  MAIN="$ROOT/main"
  ref="refs/heads/$branch"
  linked="$ROOT/linked"
  tracking="$ROOT/conf/tracking.conf"
  make_repo
  tip="$(git -C "$MAIN" rev-parse origin/main)"
  git -C "$MAIN" branch --track "$branch" origin/main >/dev/null
  git -C "$MAIN" branch --no-track unowned "$tip"
  git -C "$MAIN" worktree add -q "$linked" "$branch"
  git_dir="$(git -C "$linked" rev-parse --absolute-git-dir)"
  mkdir "$ROOT/conf"
  printf '[include]\n\tpath = tracking.conf\n\tpath = absent.conf\n' >"$ROOT/conf/conditional.conf"
  printf '[branch "%s"]\n\tremote = origin\n\tmerge = refs/heads/main\n' "$branch" >"$tracking"
  git -C "$MAIN" config --add "includeIf.gitdir:$git_dir.path" "$ROOT/conf/conditional.conf"
  if [[ "$(git -C "$linked" config --show-origin "branch.$branch.remote")" != *"$tracking"* ||
        "$(git -C "$MAIN" config --show-origin "branch.$branch.remote")" == *"$tracking"* ]]; then
    printf 'fixture=condition-not-linked-only'
    return 0
  fi
  git -C "$MAIN" worktree remove "$linked"
  (cd "$MAIN" && "$2" cleanup) >"$ROOT/out" 2>"$ROOT/err" || rc=$?
  left="$(git -C "$MAIN" for-each-ref --format='%(refname:short)' refs/heads/ | paste -s -d , -)"
  common="$(git -C "$MAIN" config --local "branch.$branch.remote" || true)"
  if ! git -C "$MAIN" show-ref --verify --quiet "$ref"; then
    git -C "$MAIN" branch --no-track "$branch" origin/main
  fi
  git -C "$MAIN" worktree add -q "$linked" "$branch"
  if [[ "$(git -C "$linked" rev-parse --absolute-git-dir)" != "$git_dir" ]]; then
    printf 'fixture=registration-moved'
    return 0
  fi
  printf 'rc=%s branches=%s common=%s sources=%s upstream=%s' "$rc" "$left" "$common" \
    "$(grep -cF "$tracking" "$ROOT/err" || true)" \
    "$(git -C "$linked" for-each-ref --format='%(upstream:short)' "$ref")"
}

native_branch_case() {
  local operation="$1" ref="" private_dir="" old="" base="" rebase_help="" rc=0 branch=topic reset_rc=0
  local -a refs=()
  ROOT="$TMP_ROOT/native-$operation"
  MAIN="$ROOT/main"
  if [[ "$operation" == bisect-hex ]]; then
    branch="$(printf 'a%.0s' {1..64})"
    GIT_DEFAULT_HASH=sha1 make_repo
  else
    make_repo
  fi
  WT="$ROOT/trees/$branch"
  add_branch_tree "$branch"
  if [[ "$operation" == bisect* ]]; then git -C "$WT" commit --allow-empty -qm 'topic: follow-up'; fi
  old="$(git -C "$WT" rev-parse HEAD)"
  git -C "$MAIN" branch --no-track unowned main
  printf 'main conflict\n' >"$MAIN/topic.txt"
  git -C "$MAIN" add topic.txt
  git -C "$MAIN" commit -qm 'main conflicts with topic'
  base="$(git -C "$MAIN" rev-parse HEAD)"
  private_dir="$(git -C "$WT" rev-parse --absolute-git-dir)"
  case "$operation" in
    rebase)
      rebase_help="$(git rebase -h 2>&1 || true)"
      if [[ "$rebase_help" != *update-refs* ]]; then
        printf '%s\n' 'skip: Git lacks rebase --update-refs'
        return 0
      fi
      git -C "$WT" branch --no-track dependent "$old"
      git -C "$WT" rebase --update-refs "$base" >"$ROOT/rebase" 2>&1 && return 2
      [[ -f "$private_dir/rebase-merge/head-name" && -f "$private_dir/rebase-merge/update-refs" ]] || return 2
      refs=(refs/heads/topic refs/heads/dependent)
      ;;
    bisect|bisect-hex)
      git -C "$WT" bisect start >/dev/null
      git -C "$WT" bisect bad "$old" >/dev/null
      # The bad commit is two steps above this good commit, so Git detaches.
      git -C "$WT" bisect good "$(git -C "$WT" rev-parse "$old^^")" >/dev/null
      [[ "$(cat -- "$private_dir/BISECT_START")" == "$branch" ]] || return 2
      refs=("refs/heads/$branch")
      ;;
  esac
  [[ -z "$(git -C "$WT" branch --show-current)" ]] || return 2
  git -C "$MAIN" merge -q --no-ff --no-edit -s ours "refs/heads/$branch"
  git -C "$MAIN" push -q origin main
  for ref in "${refs[@]}"; do git -C "$MAIN" merge-base --is-ancestor "$ref" origin/main; done
  (cd "$MAIN" && "$WORKTREE_SCRIPT" cleanup) >"$ROOT/out" 2>"$ROOT/err" || rc=$?
  assert_eq "$rc:$(git -C "$MAIN" show-ref --verify refs/heads/unowned 2>/dev/null || true)" "0:" \
    "$operation: cleanup prunes the unrelated merged branch"
  for ref in "${refs[@]}"; do
    assert_eq "$(git -C "$MAIN" show-ref --verify "$ref" 2>/dev/null || true)" "$old $ref" "$operation: cleanup preserves $ref"
  done
  if [[ "$operation" == bisect-hex ]]; then
    git -C "$WT" bisect reset >"$ROOT/reset" 2>&1 || reset_rc=$?
    assert_eq "$reset_rc:$(git -C "$WT" branch --show-current):$(git -C "$WT" rev-parse HEAD)" \
      "0:$branch:$old" "bisect-hex: reset reattaches the original branch at its starting tip"
  fi
}

echo "=== cleanup of merged branches without worktrees ==="
for case_name in changed-tip config-lock included-config worktree-config branch-conditional worktree-conditional missing-perl; do
  local_branch_case "$case_name"
done
assert_eq "$(conditional_reuse_case real "$WORKTREE_SCRIPT")" \
  "rc=1 branches=main,topic/merged.v1 common=origin sources=1 upstream=origin/main" \
  "an inactive conditional include keeps the branch it configures and prunes the one it does not"

# must-fail: a cleanup that ignores inactive conditional includes prunes the
# branch, and the recreated linked worktree reads the stale upstream again.
mkdir -p "$TMP_ROOT/conditional-mutant"
cp -R "$PACKAGE_DIR" "$TMP_ROOT/conditional-mutant/worktree"
cp -R "$PACKAGE_DIR/../github" "$TMP_ROOT/conditional-mutant/github"
conditional_mutant="$TMP_ROOT/conditional-mutant/worktree/scripts/worktree"
assert_eq "$(grep -cxF -- '      if (%roots) {' "$conditional_mutant")" "1" \
  "control: the conditional include walk occurs once"
sed -i.bak 's/^      if (%roots) {$/      if (0) {/' "$conditional_mutant"
assert_eq "$(cmp -s "$conditional_mutant.bak" "$conditional_mutant" && printf unchanged || printf changed)" "changed" \
  "control: skipping the conditional include walk changes the script"
rm -f -- "${conditional_mutant:?}.bak"
assert_eq "$(conditional_reuse_case mutant "$conditional_mutant")" \
  "rc=0 branches=main common= sources=0 upstream=origin/main" \
  "must-fail: a recreated linked worktree reads the upstream of a pruned branch from its conditional include"
native_branch_case rebase
native_branch_case bisect
native_branch_case bisect-hex

echo
printf 'pass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
