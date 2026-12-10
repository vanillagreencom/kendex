#!/usr/bin/env bash
# The restack state machine: what a rebase, a replay or a paused restack looks
# like on disk, whether a pending restack record still describes the worktree it
# was written for, and how an orphaned record is reported and cleared.
#
# Sourced by scripts/worktree after lib/messages.sh and lib/kendex-env.sh. The
# push-authorization records these validations read are written by that script.

rebase_in_progress() {
  local wt="$1" state path
  for state in rebase-merge rebase-apply; do
    path="$(git -C "$wt" rev-parse --git-path "$state" 2>/dev/null)" || continue
    [[ "$path" == /* ]] || path="$wt/$path"
    if [[ -d "$path" ]]; then
      return 0
    fi
  done
  return 1
}

restack_rebase_state_dir() {
  local wt="$1" state="" path=""
  for state in rebase-merge rebase-apply; do
    path="$(git -C "$wt" rev-parse --git-path "$state" 2>/dev/null)" || continue
    [[ "$path" == /* ]] || path="$wt/$path"
    if [[ -d "$path" ]]; then
      printf '%s\n' "$path"
      return 0
    fi
  done
  return 1
}

# The replay engine's paused state is Git's cherry-pick sequencer, which lives
# in the worktree-private git dir and records the detach point in its `head`
# file — the same role rebase-merge/onto plays for the rebase engine.
restack_replay_state_dir() {
  local wt="$1" path=""
  path="$(git -C "$wt" rev-parse --git-path sequencer 2>/dev/null)" || return 1
  [[ "$path" == /* ]] || path="$wt/$path"
  [[ -d "$path" ]] || return 1
  printf '%s\n' "$path"
}

replay_in_progress() {
  local wt="$1" path=""
  restack_replay_state_dir "$wt" >/dev/null 2>&1 && return 0
  path="$(git -C "$wt" rev-parse --git-path CHERRY_PICK_HEAD 2>/dev/null)" || return 1
  [[ "$path" == /* ]] || path="$wt/$path"
  [[ -f "$path" ]]
}

restack_paused_state_dir() {
  local wt="$1"
  if [[ "$(restack_state_get "$wt" mode)" == replay ]]; then
    restack_replay_state_dir "$wt"
  else
    restack_rebase_state_dir "$wt"
  fi
}

restack_engine_in_progress() {
  local wt="$1"
  if [[ "$(restack_state_get "$wt" mode)" == replay ]]; then
    replay_in_progress "$wt"
  else
    rebase_in_progress "$wt"
  fi
}

mark_pending_restack_state() {
  local wt="$1" state_dir="" state_token=""
  state_dir="$(restack_paused_state_dir "$wt")" || return 1
  state_token="$(restack_state_get "$wt" stateToken)"
  [[ -n "$state_token" ]] || return 1
  printf '%s\n' "$state_token" >"$state_dir/kendex-restack-token"
}

# Orch reads this worktree-private receipt for the exact head and base of a
# completed guarded restack. Pending receipts carry the paused state's token.
# The body preserves Git's ls-files --unmerged -z records so paths with tabs
# and newlines survive every pause.
restack_candidate_file() {
  local git_dir=""
  git_dir="$(git -C "$1" rev-parse --absolute-git-dir)" || return 1
  printf '%s/kendex-restack-candidate\n' "$git_dir"
}

clear_restack_candidate() {
  local receipt=""
  receipt="$(restack_candidate_file "$1")" || return 1
  rm -f -- "$receipt"
}

# Use Git's untranslated conflict kinds for the receipt. The caller has
# already removed the main checkout's settings from the command environment.
run_restack_git() (
  local guarded="$1"
  shift
  if [[ "$guarded" == true ]]; then
    export LC_ALL=C
  fi
  git "$@"
)

# Take the prior scope out of circulation before Git advances. Only this
# invocation can append the next pause or finalize. A crash between Git
# advancing and the next receipt leaves no scope to authorize a partial run.
take_pending_restack_candidate() (
  local wt="$1" receipt="" token="" scratch="" last_byte=""
  receipt="$(restack_candidate_file "$wt")" || return 1
  [[ -e "$receipt" || -L "$receipt" ]] || return 0
  token="$(restack_state_get "$wt" stateToken)"
  if [[ ! -f "$receipt" || -L "$receipt" || -z "$token" ]] ||
     ! head -n 1 "$receipt" | cmp -s - <(printf 'pending %s\n' "$token"); then
    rm -f -- "$receipt"
    return
  fi
  # Retain an empty body for a Git stop that has no unmerged entries. A
  # truncated final entry must not join the first entry of the next pause.
  if ! last_byte="$(tail -n +2 "$receipt" | tail -c 1 | od -An -tu1)" ||
     [[ -n "$last_byte" && ! "$last_byte" =~ ^[[:space:]]*0$ ]]; then
    rm -f -- "$receipt"
    return
  fi
  scratch="$(mktemp "$receipt.XXXXXX")" || return 1
  if ! mv -f -- "$receipt" "$scratch"; then
    rm -f -- "$scratch"
    return 1
  fi
  printf '%s\n' "$scratch"
)

# Git can relocate an unmerged entry and omit its original path from the
# index, as merge-ort does for file/directory conflicts. Every entry must
# match its path and object in the three trees of the paused pick for the
# unmerged index to describe a usable scope.
restack_conflict_paths_match_stages() {
  local wt="$1" row="" metadata="" path="" picked="" ours="" tree="" object="" oid=""
  while IFS= read -r -d '' row; do
    if [[ -z "$picked" ]]; then
      picked="$(restack_replayed_commit "$wt")" || return 1
      ours="$(git -C "$wt" rev-parse --verify HEAD)" || return 1
    fi
    metadata="${row%%$'\t'*}"
    path="${row#*$'\t'}"
    object="${metadata#* }"
    case "${metadata##* }" in
      1) tree="$picked^" ;;
      2) tree="$ours" ;;
      3) tree="$picked" ;;
      *) return 1 ;;
    esac
    oid="$(git -C "$wt" rev-parse --verify -q "$tree:$path")" || return 1
    [[ "$oid" == "${object% *}" ]] || return 1
  done
}

write_restack_candidate() (
  local wt="$1" header="$2" previous="$3" phase="$4" receipt="" scratch=""
  receipt="$(restack_candidate_file "$wt")" || return 1
  scratch="$(mktemp "$receipt.XXXXXX")" || return 1
  trap 'rm -f -- "$scratch"' EXIT
  printf '%s\n' "$header" >"$scratch" || return 1
  if [[ -n "$previous" ]]; then
    tail -n +2 "$previous" >>"$scratch" || return 1
  fi
  if [[ "$phase" == paused ]]; then
    git -C "$wt" ls-files --unmerged -z | tee -a "$scratch" | restack_conflict_paths_match_stages "$wt" || return 1
  fi
  mv -f -- "$scratch" "$receipt"
)

record_restack_candidate_pause() {
  local wt="$1" output="$2" previous="${3:-}" token=""
  token="$(restack_state_get "$wt" stateToken)"
  # Git can report a structural conflict solely in merge output, even when a
  # different path has usable index stages. Rerere's "Staged" notice means
  # it already removed that path from the unmerged index.
  if [[ -z "$token" ]] ||
     ! tr '\r' '\n' <<<"$output" | awk -v prior="${previous:+yes}" '
     /^Staged / { incomplete = 1 }
     /^CONFLICT/ {
       seen = 1
       if ($0 !~ /^CONFLICT \((content|add\/add|modify\/delete)\): /) incomplete = 1
     } END { exit incomplete || (!seen && prior != "yes") }' ||
     ! write_restack_candidate "$wt" "pending $token" "$previous" paused; then
    restack_candidate_scope_unavailable "$wt" "record the conflict paths"
  fi
}

finish_restack_candidate() {
  local wt="$1" head="$2" base="$3" previous="$4"
  if [[ -z "$head" || "$(git -C "$wt" rev-parse --verify HEAD)" != "$head" ]] ||
     ! write_restack_candidate "$wt" "$head $base" "$previous" complete; then
    restack_candidate_scope_unavailable "$wt" "finalize the conflict paths"
  fi
}

restack_candidate_scope_unavailable() {
  worktree_message restack-candidate-scope-unavailable "$1" "Could not $2 for the guarded restack. Scoped validation is unavailable." >&2
}

# Complete a finished replay: the branch ref moves only after the whole replay
# succeeded, then the worktree reattaches to it. This is the replay engine's
# only branch mutation, shared by the clean create path and restack
# continue/skip completion.
finish_replay_branch_move() {
  local wt="$1" branch="$2" base_oid="$3"
  if ! git -C "$wt" merge-base --is-ancestor "$base_oid" HEAD; then
    worktree_message replay-base-missing "$wt" "Error: Replayed tip in $wt does not contain the recorded base $base_oid; refusing to move '$branch'." >&2
    return 1
  fi
  if ! git -C "$wt" branch -f "$branch" HEAD >/dev/null 2>&1 || \
     ! git -C "$wt" checkout "$branch" >/dev/null 2>&1 || \
     [[ "$(git -C "$wt" branch --show-current 2>/dev/null || true)" != "$branch" ]]; then
    worktree_message replay-attach-failed "$wt" "Error: Could not move '$branch' to the replayed tip and reattach $wt; inspect the worktree." >&2
    return 1
  fi
}

restack_state_refusal() {
  local wt="$1" reason="$2"
  worktree_message restack-state "path=$wt reason=$reason" "$3" >&2
  echo "Only an exact paused state created by 'worktree create <ID> --restack' can be continued, skipped, or aborted." >&2
}

validate_pending_restack_state() {
  local wt="$1" action="${2:-continue}" state_dir="" stored_remote="" stored_branch="" stored_expected=""
  local original_head="" base_oid="" pending="" state_token="" marker_token=""
  local head_name="" rebase_original="" rebase_onto="" mode="" replay_head=""

  if ! is_registered_project_worktree "$wt"; then
    restack_state_refusal "$wt" unregistered "not a registered worktree of this repository"
    return 1
  fi
  mode="$(restack_state_get "$wt" mode)"
  state_dir="$(restack_paused_state_dir "$wt" 2>/dev/null || true)"
  if [[ -z "$state_dir" ]]; then
    restack_state_refusal "$wt" no-paused-state "missing a paused rebase"
    return 1
  fi

  stored_remote="$(restack_state_get "$wt" remote)"
  stored_branch="$(restack_state_get "$wt" branch)"
  stored_expected="$(restack_state_get "$wt" expectedRemoteOid)"
  original_head="$(restack_state_get "$wt" originalHead)"
  base_oid="$(restack_state_get "$wt" baseOid)"
  pending="$(restack_state_get "$wt" pending)"
  state_token="$(restack_state_get "$wt" stateToken)"
  if [[ -z "$stored_remote" || -z "$stored_branch" || -z "$original_head" || -z "$base_oid" ]]; then
    restack_state_refusal "$wt" authorization-missing "missing its tool-created authorization"
    return 1
  fi
  if [[ "$pending" != true ]]; then
    restack_state_refusal "$wt" pending-marker-missing "missing its tool-created pending marker"
    return 1
  fi
  if [[ -z "$state_token" ]]; then
    restack_state_refusal "$wt" token-missing "missing its tool-created state token"
    return 1
  fi
  marker_token="$(head -n 1 "$state_dir/kendex-restack-token" 2>/dev/null || true)"
  if [[ "$marker_token" != "$state_token" ]]; then
    restack_state_refusal "$wt" token-mismatch "missing its matching tool-created state token"
    return 1
  fi
  if ! git -C "$wt" remote get-url "$stored_remote" >/dev/null 2>&1; then
    restack_state_refusal "$wt" remote-missing "bound to a missing remote '$stored_remote'"
    return 1
  fi
  if [[ "$mode" == replay ]]; then
    # Replay analog of the rebase metadata cross-check: the sequencer's head
    # is the detach point (the recorded base) and the branch ref has not moved
    # off the recorded original head — the replay moves it only after the whole
    # range succeeds. Those two pin the state for every action. HEAD being
    # detached is where continue and skip pick onto, so only they require it.
    if [[ ! -f "$state_dir/head" ]]; then
      restack_state_refusal "$wt" sequencer-metadata-missing "missing required Git sequencer metadata"
      return 1
    fi
    replay_head="$(head -n 1 "$state_dir/head" 2>/dev/null || true)"
    if [[ "$replay_head" != "$base_oid" ]] || \
       { [[ "$action" != abort ]] && [[ -n "$(git -C "$wt" branch --show-current 2>/dev/null || true)" ]]; } || \
       [[ "$(git -C "$wt" rev-parse "refs/heads/$stored_branch" 2>/dev/null || true)" != "$original_head" ]]; then
      restack_state_refusal "$wt" replay-mismatch "not the replay recorded by the worktree tool"
      return 1
    fi
  else
    if [[ ! -f "$state_dir/head-name" || ! -f "$state_dir/orig-head" || ! -f "$state_dir/onto" ]]; then
      restack_state_refusal "$wt" rebase-metadata-missing "missing required Git rebase metadata"
      return 1
    fi

    head_name="$(head -n 1 "$state_dir/head-name" 2>/dev/null || true)"
    rebase_original="$(head -n 1 "$state_dir/orig-head" 2>/dev/null || true)"
    rebase_onto="$(head -n 1 "$state_dir/onto" 2>/dev/null || true)"
    if [[ "$head_name" != "refs/heads/$stored_branch" || "$rebase_original" != "$original_head" || "$rebase_onto" != "$base_oid" ]]; then
      restack_state_refusal "$wt" rebase-mismatch "not the rebase recorded by the worktree tool"
      return 1
    fi
  fi
  # continue and skip replay onto the recorded base, so HEAD has to still sit
  # on it. abort unwinds through Git's own paused state, which the cross-check
  # above matched against the record, and its post-conditions verify the
  # restored branch and head: refusing here on HEAD's position alone left the
  # worktree with no guarded exit.
  if ! git -C "$wt" cat-file -e "${original_head}^{commit}" 2>/dev/null || \
     ! git -C "$wt" cat-file -e "${base_oid}^{commit}" 2>/dev/null || \
     { [[ "$action" != abort ]] && ! git -C "$wt" merge-base --is-ancestor "$base_oid" HEAD; }; then
    restack_state_refusal "$wt" base-mismatch "stale or no longer based on its recorded commits"
    return 1
  fi
  if [[ -n "$stored_expected" ]] && ! git -C "$wt" cat-file -e "${stored_expected}^{commit}" 2>/dev/null; then
    restack_state_refusal "$wt" remote-commit-missing "bound to an unavailable remote commit"
    return 1
  fi
  if ! restack_original_head_authorized "$wt" "$stored_expected" "$original_head" "$pending"; then
    restack_state_refusal "$wt" remote-unauthorized "not authorized by its recorded remote branch state"
    return 1
  fi
}

RESTACK_LIVE_EXPECTED_OID=""
validate_pending_restack_remote() {
  local wt="$1" stored_remote="" stored_branch="" stored_expected="" live_expected=""
  stored_remote="$(restack_state_get "$wt" remote)"
  stored_branch="$(restack_state_get "$wt" branch)"
  stored_expected="$(restack_state_get "$wt" expectedRemoteOid)"

  discover_ownership_remote_heads || return 1
  if ! ownership_heads_for_remote "$stored_remote" >/dev/null 2>&1; then
    worktree_message restack-remote-unavailable "$stored_remote" "Error: Could not verify the recorded restack remote '$stored_remote'; refusing to continue or skip." >&2
    return 1
  fi
  live_expected="$(remote_branch_oid_discovered "$stored_remote" "$stored_branch" 2>/dev/null || true)"
  if [[ "$live_expected" != "$stored_expected" ]]; then
    worktree_message restack-remote-moved "$stored_remote/$stored_branch" "Error: Remote '$stored_remote/$stored_branch' changed while the supported restack was paused; refusing to continue or skip." >&2
    echo "Abort the guarded restack before reconciling the moved remote." >&2
    return 1
  fi
  RESTACK_LIVE_EXPECTED_OID="$live_expected"
}

resolve_restack_worktree() {
  local arg="$1"
  if [[ -z "$arg" ]]; then
    printf '%s\n' "$PWD"
  elif [[ "$arg" == */* ]]; then
    printf '%s\n' "$arg"
  else
    worktree_path_for_issue "$arg"
  fi
}

# A hook the calling harness runs is re-read on every event, so a paused
# restack that leaves conflict markers in one hands back a harness that fails
# every tool call and every turn end, and the caller can then neither resolve
# the conflict nor report it. Bash parses and runs a script one command at a
# time, and conflict markers can land anywhere in the hook, above any guard it
# carries included, so Bash stops with a syntax error when it reaches them and
# no check inside the hook can protect it. The restack, which holds the
# conflict list, is the one place that can.
#
# A declaration is any tracked JSON file with a top-level `hooks` object whose
# entries carry a `command` string, the shape .claude/settings.json,
# .codex/hooks.json and .pi/kendex/hooks.json share. Print each word of those
# commands with a leading `$VAR/`, `${VAR}/` or `./` root dropped, so a word
# equal to a repository path names that path, then the libraries and scripts
# those paths source or execute (restack_hook_libraries). The status is non-zero when jq is missing or
# fails, or any git read here or in restack_hook_libraries fails.
restack_hook_words() {
  local wt="$1" rev="" files="" file="" words="" rc=0
  shift
  command -v jq >/dev/null 2>&1 || return 1
  for rev in "$@"; do
    rc=0
    files="$(git -C "$wt" grep -l -F -e '"hooks"' "$rev" -- '*.json')" || rc=$?
    [[ "$rc" -le 1 ]] || return 1
    [[ -n "$files" ]] || continue
    words=""
    while IFS= read -r file; do
      words="$words$(git -C "$wt" cat-file -p "$file" 2>/dev/null |
        jq -r '.hooks? | objects | .. | objects | .command? | strings
          | splits("[\"'"'"' ;(|)&]+")
          | sub("^[$][{]?[A-Za-z_][A-Za-z0-9_]*[}]?/"; "") | sub("^[.]/"; "")
          | select(length > 0)' 2>/dev/null)"$'\n' || return 1
    done <<<"$files"
    printf '%s' "$words"
    restack_hook_libraries "$wt" "$rev" "$words" || return 1
  done
}

# Bash runs a sourced file as it runs the hook, so markers in a library a hook
# sources fail the hook the same way. A `source` or `.` line names a path the
# hook computes at run time, so its target is read from the
# `# shellcheck source=` directive this project's hooks and libraries write
# above every such line. A directive resolves against the sourcing file's
# directory. One that climbs out of it names a tree the hook finds by searching
# its ancestors and .agents/skills, so it resolves to every tracked path ending
# in the directive with its leading `../` dropped.
#
# A script a hook executes, as a command or through an interpreter, fails it
# the same way, and the hook finds that script from a root it computes at run
# time. A script is a tracked executable or a tracked file named for an
# interpreter (.sh, .bash, .py, .js, .mjs, .cjs, .awk); any other file a hook
# names is data it reads. On a line that is not a comment, each `$VAR/<rest>`,
# `${VAR}/<rest>` or `$1/<rest>` word names <rest> at the repository root and
# against the naming file's directory, and a script at either is held. A
# variable inside <rest> takes each literal path the file assigns it
# (`GUARD=worktree/scripts/worktree-session-guard`); one the file assigns no
# such path leaves the word naming nothing. A root that names
# neither, a skills tree the hook finds by searching, resolves as a climbing
# directive does: to every script ending in <rest> with its leading `../`
# dropped, and for a one-segment <rest> to the tracked executables among them
# only, since a bare name like `main.py` names scripts in many trees. A
# trailing comment is read as code; a script it names is held, which costs a
# step. A held script's own libraries and scripts are followed in turn. Print
# each tracked file at REV that the hook paths among WORDS source or execute,
# directly or through another such file.
restack_hook_libraries() {
  local wt="$1" rev="$2" listing="" tracked="" queue="" seen=$'\n' script="" body="" directives="" named="" dir="" scripts="" target="" rc=0
  listing="$(git -C "$wt" ls-tree -r "$rev")" || return 1
  tracked="$(cut -f 2- <<<"$listing")" || return 1
  scripts="$(awk -F '\t' 'substr($1, 1, 6) == "100755" { print "x\t" $2; next }
    $2 ~ /[.](sh|bash|py|js|mjs|cjs|awk)$/ { print "-\t" $2 }' <<<"$listing")" || return 1
  queue="$(grep -F -x -e "$3" <<<"$tracked")" || rc=$?
  [[ "$rc" -le 1 ]] || return 1
  while [[ -n "$queue" ]]; do
    script="${queue%%$'\n'*}"
    if [[ "$queue" == *$'\n'* ]]; then queue="${queue#*$'\n'}"; else queue=""; fi
    if [[ -z "$script" || "$seen" == *$'\n'"$script"$'\n'* ]]; then
      continue
    fi
    seen="$seen$script"$'\n'
    body="$(git -C "$wt" cat-file -p "$rev:$script")" || return 1
    directives="$(sed -n 's/^[[:space:]]*#[[:space:]]*shellcheck[[:space:]].*source=\([^[:space:]]*\).*/\1/p' <<<"$body")" || return 1
    while IFS= read -r target; do
      target="${target#./}"
      [[ -n "$target" ]] || continue
      if [[ "$target" == ../* ]]; then
        while [[ "$target" == ../* ]]; do target="${target#../}"; done
        target="$(awk -v t="$target" '$0 == t || substr($0, length($0) - length(t)) == "/" t' <<<"$tracked")" || return 1
      else
        [[ "$script" != */* ]] || target="${script%/*}/$target"
        target="$(awk -v t="$target" '$0 == t' <<<"$tracked")" || return 1
      fi
      [[ -n "$target" ]] || continue
      printf '%s\n' "$target"
      queue="$queue"$'\n'"$target"
    done <<<"$directives"
    named="$(awk '
      function expand(w,   at, name, n, i, part) {
        at = index(w, "$")
        if (at == 0) { if (w != "") print w; return }
        if (!match(substr(w, at), /^[$][{]?[A-Za-z_][A-Za-z0-9_]*[}]?/)) return
        name = substr(w, at, RLENGTH); gsub(/[${}]/, "", name)
        n = split(val[name], part, SUBSEP)
        for (i = 2; i <= n; i++) expand(substr(w, 1, at - 1) part[i] substr(w, at + RLENGTH))
      }
      { line[NR] = $0 }
      match($0, /^[[:space:]]*((export|readonly|local|declare)[[:space:]]+)?[A-Za-z_][A-Za-z0-9_]*=/) {
        name = substr($0, RSTART, RLENGTH - 1); sub(/^.*[[:space:]]/, "", name)
        v = substr($0, RSTART + RLENGTH)
        if (v ~ /^["\047][A-Za-z0-9._\/-]+["\047]$/) v = substr(v, 2, length(v) - 2)
        if (v ~ /^[A-Za-z0-9._-]*\/[A-Za-z0-9._\/-]*$/) val[name] = val[name] SUBSEP v
      }
      END {
        for (l = 1; l <= NR; l++) {
          $0 = line[l]
          if ($0 ~ /^[[:space:]]*#/) continue
          while (match($0, /[$][{]?([A-Za-z_][A-Za-z0-9_]*|[0-9])[}]?\/([A-Za-z0-9._\/-]|[$][{]?[A-Za-z_][A-Za-z0-9_]*[}]?)+/)) {
            word = substr($0, RSTART, RLENGTH); $0 = substr($0, RSTART + RLENGTH)
            sub(/^[^\/]*\//, "", word); expand(word)
          }
        }
      }' <<<"$body")" || return 1
    [[ -n "$named" ]] || continue
    dir=""
    [[ "$script" != */* ]] || dir="${script%/*}"
    named="$(printf '%s\n\n%s\n' "$named" "$scripts" | awk -v dir="$dir" '
      function norm(p,   n, i, k, part, out) {
        n = split(p, part, "/"); k = 0
        for (i = 1; i <= n; i++) {
          if (part[i] == "" || part[i] == ".") continue
          if (part[i] != "..") { out[++k] = part[i]; continue }
          if (k == 0) return ""
          k--
        }
        p = out[1]
        for (i = 2; i <= k; i++) p = p "/" out[i]
        return p
      }
      !listed && $0 == "" { listed = 1; next }
      !listed { if (!($0 in word)) { word[$0]; words[++n] = $0 }; next }
      { path = substr($0, 3); base = path; sub(/.*\//, "", base)
        run[path]; named[base] = named[base] SUBSEP path
        if (substr($0, 1, 1) == "x") exe[path] }
      END {
        for (i = 1; i <= n; i++) {
          w = words[i]; hit = 0
          if (w in run) { print w; hit = 1 }
          r = norm(dir == "" ? w : dir "/" w)
          if (r != "" && r != w && r in run) { print r; hit = 1 }
          if (hit) continue
          t = w
          while (substr(t, 1, 3) == "../") t = substr(t, 4)
          multi = index(t, "/") > 0
          base = t; sub(/.*\//, "", base)
          c = split(named[base], cand, SUBSEP)
          for (j = 2; j <= c; j++) {
            p = cand[j]
            if (length(p) > length(t) && substr(p, length(p) - length(t)) == "/" t && (multi || p in exe)) print p
          }
        }
      }')" || return 1
    while IFS= read -r target; do
      [[ -n "$target" ]] || continue
      printf '%s\n' "$target"
      queue="$queue"$'\n'"$target"
    done <<<"$named"
  done
}

# Print the commit being replayed, whose cleanly applied changes are in the
# worktree: REBASE_HEAD for the rebase engine, CHERRY_PICK_HEAD for the replay
# engine, resolved through the ref store, which may hold neither as a file. Git
# records one for every pick a conflict stops, so a pick that does not resolve
# to a commit is a failed read and the status is non-zero.
restack_replayed_commit() {
  local wt="$1" pick=REBASE_HEAD
  [[ "$(restack_state_get "$wt" mode)" != replay ]] || pick=CHERRY_PICK_HEAD
  git -C "$wt" rev-parse --verify -q "$pick^{commit}"
}

# The conflicted paths (one per line) that a harness hook declaration names or
# that a named hook sources or executes, read at the pre-restack head the running harness
# loaded, at the paused HEAD, and at the commit being replayed. A git read in
# that discovery that fails, or declarations jq cannot read, make every
# conflicted path a held path: holding an ordinary path costs a step, leaving
# markers in a hook or a file it sources or executes strands the caller.
restack_conflicted_hooks() {
  local wt="$1" conflicts="$2" words="" path="" paused=""
  if ! paused="$(restack_replayed_commit "$wt")" || \
     ! words="$(restack_hook_words "$wt" "$(restack_state_get "$wt" originalHead)" HEAD ${paused:+"$paused"})"; then
    printf '%s\n' "$conflicts"
    return 0
  fi
  [[ -n "$words" ]] || return 0
  while IFS= read -r path; do
    [[ -n "$path" ]] || continue
    if grep -F -x -q -e "$path" <<<"$words"; then
      printf '%s\n' "$path"
    fi
  done <<<"$conflicts"
}

RESTACK_HELD_SUFFIX=.restack-conflict

# The file listing the worktree-relative hook paths this paused restack holds,
# one per line. It lives in Git's paused state directory, so it ends with the
# rebase or replay that wrote it.
restack_held_hooks_file() {
  local state_dir=""
  state_dir="$(restack_paused_state_dir "$1")" || return 1
  printf '%s\n' "$state_dir/kendex-restack-held-hooks"
}

# Hand back a paused restack in which every conflicted hook, and every library
# or script one sources or executes, parses:
# the path takes the new base's side (the replayed commit's when the base
# deleted it), the conflicted file is saved beside it, and the path is recorded
# so continue and skip refuse until that saved copy is consumed. One keyed line
# on stderr names every held path; stdout lists them, one per line.
restack_hold_conflicted_hooks() {
  local wt="$1" conflicts="$2" held="" list="" path="" named=""
  held="$(restack_conflicted_hooks "$wt" "$conflicts")"
  [[ -n "$held" ]] || return 0
  if ! list="$(restack_held_hooks_file "$wt")"; then
    worktree_message restack-hook-hold-failed "$wt" "Error: No paused restack state to record the conflicted hooks, libraries or scripts in; they still hold conflict markers. Finish the restack from a shell the harness does not run in." >&2
    return 1
  fi
  while IFS= read -r path; do
    if { [[ -e "$wt/$path" ]] && ! cp -p -- "$wt/$path" "$wt/$path$RESTACK_HELD_SUFFIX"; } || \
       { ! git -C "$wt" checkout --ours -- "$path" >/dev/null 2>&1 && \
         ! git -C "$wt" checkout --theirs -- "$path" >/dev/null 2>&1; } || \
       ! printf '%s\n' "$path" >>"$list"; then
      worktree_message restack-hook-hold-failed "$path" "Error: Could not hold the conflicted hook, library or script at a parseable side; it may still hold conflict markers. Finish the restack from a shell the harness does not run in." >&2
      return 1
    fi
    named="$named $path"
  done <<<"$held"
  worktree_message restack-hook-held "${named# }" "A harness runs these paths as hooks, or sources or executes them from one, so each now holds one side of the conflict and its conflicted content is saved beside it as <path>$RESTACK_HELD_SUFFIX." >&2
  printf '%s\n' "$held"
}

# The one conflict report every paused restack prints, whether create just
# paused it or continue or skip stopped again: the conflicted paths, the hold
# of the hooks among them, and the steps that resolve each kind.
report_restack_conflicts() {
  local wt="$1" conflicts="$2" held="" ordinary="" path=""
  if [[ -n "$conflicts" ]]; then
    echo "Conflicting files:" >&2
    sed 's/^/  /' <<<"$conflicts" >&2
    held="$(restack_hold_conflicted_hooks "$wt" "$conflicts")" || held=""
  fi
  while IFS= read -r path; do
    [[ -n "$path" ]] || continue
    grep -F -x -q -e "$path" <<<"$held" || ordinary="$ordinary $path"
  done <<<"$conflicts"
  if [[ -n "$ordinary" ]]; then
    echo "Resolve${ordinary}: edit out the conflict markers, then git -C \"$wt\" add <file>." >&2
  fi
  if [[ -n "$held" ]]; then
    echo "Resolve each held path: fix the markers in <path>$RESTACK_HELD_SUFFIX, then replace the path in one step with mv <path>$RESTACK_HELD_SUFFIX <path> && git -C \"$wt\" add <path> && git -C \"$wt\" rm -q --cached --ignore-unmatch -- <path>$RESTACK_HELD_SUFFIX." >&2
    echo "  To keep the held side instead: rm <path>$RESTACK_HELD_SUFFIX && git -C \"$wt\" add <path> && git -C \"$wt\" rm -q --cached --ignore-unmatch -- <path>$RESTACK_HELD_SUFFIX." >&2
    echo "  continue and skip refuse while a saved copy remains. Or finish the restack from a shell the harness does not run in." >&2
  fi
  echo "Then run: $0 restack continue \"$wt\"    (repeat if it stops again)" >&2
  echo "If the resolved commit is empty: $0 restack skip \"$wt\"" >&2
}

# Print the saved copy of each held path that is still in the worktree or in
# the index, one per line. A staged copy counts: the replay engine's
# cherry-pick --continue commits the index whatever the worktree holds, so a
# copy moved away on disk but still staged would land in the branch. A copy
# whose index entry cannot be read counts too.
restack_unconsumed_hook_copies() {
  local wt="$1" list="" path="" copy="" staged=""
  list="$(restack_held_hooks_file "$wt")" || return 0
  [[ -f "$list" ]] || return 0
  while IFS= read -r path; do
    [[ -n "$path" ]] || continue
    copy="$path$RESTACK_HELD_SUFFIX"
    if [[ -e "$wt/$copy" || -L "$wt/$copy" ]] || \
       ! staged="$(git -C "$wt" ls-files -- "$copy")" || [[ -n "$staged" ]]; then
      printf '%s\n' "$copy"
    fi
  done <"$list"
}

# continue and skip would record the held side and drop the branch's own
# version of the held path, so they refuse while any saved copy is unconsumed.
restack_refuse_unconsumed_hooks() {
  local wt="$1" copies=""
  copies="$(restack_unconsumed_hook_copies "$wt")"
  [[ -n "$copies" ]] || return 0
  worktree_message restack-hook-unconsumed "$(paste -s -d ' ' - <<<"$copies")" "Error: A held path's conflicted content is still saved beside it or staged; move each resolved copy over its path, or delete it to keep the held side, then stage the path and unstage the copy with git rm -q --cached --ignore-unmatch -- <copy>, then retry." >&2
  return 1
}

report_paused_restack() {
  local wt="$1" branch="$2" output="$3" conflict_files="" unstaged_files=""
  conflict_files="$(git -C "$wt" diff --name-only --diff-filter=U 2>/dev/null || true)"
  unstaged_files="$(git -C "$wt" diff --name-only 2>/dev/null || true)"
  if [[ -n "$conflict_files" ]]; then
    worktree_message restack-conflicts "$conflict_files" "Restack stopped on conflicts:" >&2
    [[ -n "$output" ]] && sed 's/^/  git: /' <<<"$output" >&2
    report_restack_conflicts "$wt" "$conflict_files"
  elif [[ -n "$unstaged_files" ]]; then
    # Git refuses to continue while a tracked file differs from the index and
    # names merge conflicts whatever the real cause. With nothing unmerged,
    # repeating that sends the resolver back to files already staged, and the
    # empty-commit skip below would drop the commit they just resolved.
    worktree_message restack-unstaged "$unstaged_files" "Restack stopped on unstaged changes, not on unresolved conflicts:" >&2
    [[ -n "$output" ]] && sed 's/^/  git: /' <<<"$output" >&2
    sed 's/^/  /' <<<"$unstaged_files" >&2
    echo "Stage or discard them, then run: $0 restack continue \"$wt\"" >&2
  else
    worktree_message restack-empty "$wt" "The current replayed commit may be empty; inspect it, then run: $0 restack skip \"$wt\"" >&2
    [[ -n "$output" ]] && sed 's/^/  git: /' <<<"$output" >&2
  fi
  echo "To restore the pre-restack branch: $0 restack abort \"$wt\"" >&2
  echo "Recorded branch: $branch" >&2
}

# The tail both abort paths share: drop the pending authorization, release the
# claim lock, and re-apply the setup a paused restack un-shadowed. Only the
# closing message differs.
finish_guarded_restack_abort() {
  local wt="$1" outcome="$2"
  if ! clear_restack_candidate "$wt"; then
    restack_candidate_scope_unavailable "$wt" "clear the previous conflict receipt"
  fi
  cancel_pending_restack_authorization "$wt"
  release_issue_claim_lock
  if ! setup_app_worktree "$wt"; then
    worktree_message restack-setup-failed "$wt" "Warning: Restack was aborted successfully, but worktree setup could not be reapplied. Fix the WORKTREE_* configuration, then run: $0 fix-links '$wt'" >&2
  fi
  worktree_message "restack-$outcome" "$wt"
}

# Git's paused state can be gone while the tool's own record stands: an
# out-of-band 'git rebase --abort' or '--quit', or an abort whose restore check
# refused after Git had already unwound. Nothing can continue or abort a rebase
# that is not running, and every guarded control refuses a missing paused
# state, so abort is the only way to drop that record — without it the exit is
# unsetting the kendex-restack keys by hand. Returns 2 when the record
# is not orphaned after all, for the caller to hand to the guarded controls.
abort_orphaned_restack_record() {
  local wt="$1" branch="" head="" checkout_err=""
  if ! is_registered_project_worktree "$wt"; then
    restack_state_refusal "$wt" unregistered "not a registered worktree of this repository"
    return 1
  fi
  branch="$(restack_state_get "$wt" branch)"
  head="$(restack_state_get "$wt" originalHead)"
  if [[ -z "$branch" || -z "$head" ]]; then
    restack_state_refusal "$wt" authorization-missing "missing its tool-created authorization"
    return 1
  fi
  acquire_issue_claim_lock "$branch" || return 1
  # The lock is what makes the precondition durable. A concurrent
  # 'create <ID> --restack' holds it across the window where it writes the
  # record and starts the rebase, so a sample taken before the lock can name a
  # restack that is live by now, and clearing a live restack's record is not a
  # closed failure. Re-read both under the lock.
  if restack_engine_in_progress "$wt" || [[ "$(restack_state_get "$wt" pending)" != true ]]; then
    release_issue_claim_lock
    return 2
  fi
  if [[ "$(git -C "$wt" rev-parse "refs/heads/$branch" 2>/dev/null || true)" != "$head" ]]; then
    worktree_message restack-orphan-moved "$wt" "Error: No restack is paused in $wt, and '$branch' is no longer at its recorded pre-restack commit $head; refusing to clear the recorded state." >&2
    echo "Something rewrote the branch outside the guarded restack; inspect it before retrying." >&2
    return 1
  fi
  if [[ "$(git -C "$wt" branch --show-current 2>/dev/null || true)" != "$branch" ]] && \
     ! checkout_err="$(git -C "$wt" checkout "$branch" 2>&1)"; then
    worktree_message restack-reattach-failed "$wt" "Error: Could not reattach $wt to '$branch'; the recorded restack state was preserved." >&2
    [[ -n "$checkout_err" ]] && sed 's/^/  git: /' <<<"$checkout_err" >&2
    echo "A 'rebase --quit' or 'cherry-pick --quit' leaves the conflicted index in place: stage or discard the paths Git names above." >&2
    echo "Then re-run: $0 restack abort \"$wt\"" >&2
    return 1
  fi
  finish_guarded_restack_abort "$wt" cleared
}
