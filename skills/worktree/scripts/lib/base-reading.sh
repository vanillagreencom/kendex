#!/usr/bin/env bash
# Whether a branch that does not contain its base needs a rebase before it is
# pushed or reviewed. A base whose merge queue rebuilds every group on the
# current base, and whose rules demand no up-to-date branch, needs the branch
# only to merge cleanly onto it; every other base needs the branch to contain
# it. `worktree push` and orch's `base-freshness` both ask here, so the push
# and the review gate cannot read one branch two ways.
#
# Sourced by scripts/worktree and by orch/scripts/base-freshness. Needs git,
# and gh and jq for the rules read; either one missing reads `unverified`.

# Sets BASE_POLICY to the merge rule GitHub reports for BRANCH, from the
# effective branch rules (organization and repository rulesets together):
#   queue       a merge_queue rule, and no required_status_checks rule that
#               demands an up-to-date branch
#   strict      a required_status_checks rule demands an up-to-date branch
#   no-queue    no merge_queue rule
#   unverified  the read failed
# A definite answer is kept in the checkout's own git dir as
# `kendex-base-policy`, keyed by repository and BRANCH for guarded publication. An
# unverified read is not kept, and a cache that cannot be written only costs
# the next call another read. The repository is the one gh resolves from WT:
# an inherited GH_REPO or GITHUB_REPOSITORY outranks the working directory for
# gh, so both come off, or another repository's policy would stand for this
# checkout's base. The read takes the github skill's user ladder, the pair
# that skill's gh-auth.sh owns, applied inside the read's own substitution so
# every caller chooses alike and no caller's environment keeps the choice: a
# GH_TOKEN or GITHUB_TOKEN GitHub refuses yields to a working keyring login.
# With no github skill beside this one, gh reads the caller's environment.
base_policy_read() { # WT BRANCH [BOUND_REPOSITORY]
  local wt="$1" branch="$2" repository="${3:-}" cache="" line="" uri="" rules="" auth_lib=""
  local cache_key="$2" repo_path='{owner}/{repo}'
  BASE_POLICY=unverified
  case "$repository" in
    '') ;;
    local:*) BASE_POLICY=no-queue; return 0 ;;
    github.com/*) cache_key="$repository $branch"; repo_path="${repository#github.com/}" ;;
    *) return 0 ;;
  esac
  cache="$(git -C "$wt" rev-parse --git-path kendex-base-policy 2>/dev/null)" || cache=""
  [[ -z "$cache" || "$cache" == /* ]] || cache="$wt/$cache"
  if [[ -n "$cache" && -f "$cache" ]] && IFS= read -r line <"$cache"; then
    case "$line" in
      "$cache_key queue" | "$cache_key strict" | "$cache_key no-queue")
        BASE_POLICY="${line##* }"
        return 0
        ;;
    esac
  fi
  command -v gh >/dev/null 2>&1 || return 0
  uri="$(jq -rn --arg v "$branch" '$v | @uri' 2>/dev/null)" || return 0
  auth_lib="$(dirname -- "${BASH_SOURCE[0]}")/../../../github/scripts/lib/gh-auth.sh"
  rules="$(
    cd -- "$wt" || exit 1
    if [[ -n "$repository" ]]; then export GH_HOST=github.com; fi
    if ! declare -F kendex_github_apply_selected_auth_token >/dev/null 2>&1 && [[ -f "$auth_lib" ]]; then
      # shellcheck source=../../../github/scripts/lib/gh-auth.sh
      source "$auth_lib"
    fi
    if declare -F kendex_github_apply_selected_auth_token >/dev/null 2>&1; then
      kendex_github_apply_selected_auth_token user >/dev/null 2>&1 || true
      kendex_github_sanitize_gh_env >/dev/null 2>&1
    fi
    env -u GH_REPO -u GITHUB_REPOSITORY gh api "repos/$repo_path/rules/branches/$uri" --paginate \
      --jq '.[] | select(.type == "merge_queue" or .type == "required_status_checks") | "\(.type) \(.parameters.strict_required_status_checks_policy // false)"' 2>/dev/null
  )" || return 0
  case $'\n'"$rules"$'\n' in
    *$'\nrequired_status_checks true\n'*) BASE_POLICY=strict ;;
    *$'\nmerge_queue '*) BASE_POLICY=queue ;;
    *) BASE_POLICY=no-queue ;;
  esac
  [[ -z "$cache" ]] || printf '%s %s\n' "$cache_key" "$BASE_POLICY" 2>/dev/null >"$cache" || true
}

# Sets MERGE_TRIAL to how the commit THEIRS merges onto the commit OURS, by a
# trial merge that writes objects alone, no ref, index or file:
#   clean      MERGE_TRIAL_TREE names the tree the merge wrote
#   conflicts  the merge conflicts
#   failed     the trial could not run
# GIT... is the git command the trial runs as, such as `git -C WT`.
# With --paths, stream Git's NUL-delimited output instead of setting
# MERGE_TRIAL_TREE. The caller still checks MERGE_TRIAL before reading it.
# https://git-scm.com/docs/git-merge-tree/2.41.0#_output
merge_trial() { # OURS THEIRS [--paths] GIT...
  local ours="$1" theirs="$2" out="" rc=0
  shift 2
  MERGE_TRIAL_TREE=""
  local -a options=(--write-tree)
  local paths=false
  if [[ "$1" == --paths ]]; then
    paths=true
    options+=(-z --name-only)
    shift
  fi
  set -- "$@" merge-tree "${options[@]}" "$ours" "$theirs"
  if [[ "$paths" == true ]]; then
    "$@" || rc=$?
  else
    out="$("$@" 2>/dev/null)" || rc=$?
  fi
  case "$rc" in
    0) MERGE_TRIAL=clean; MERGE_TRIAL_TREE="${out%%$'\n'*}" ;;
    1) MERGE_TRIAL=conflicts ;;
    *) MERGE_TRIAL=failed ;;
  esac
}

# Sets BASE_READING to what the branch at WT's HEAD needs against BASE_REF,
# the remote-tracking ref of BRANCH, and BASE_POLICY as base_policy_read left
# it (empty when the branch already contains the base and no read ran):
#   contained       BASE_REF is already in the branch
#   merges-cleanly  queue policy, and a trial merge onto BASE_REF is clean
#   conflicts       queue policy, and that trial merge conflicts
#   trial-failed    queue policy, and the trial merge could not run
#   behind          any other policy
# Only contained and merges-cleanly let the branch go without a rebase.
base_reading() { # WT BRANCH BASE_REF [BOUND_REPOSITORY]
  local wt="$1" branch="$2" base_ref="$3"
  BASE_POLICY=""
  if git -C "$wt" merge-base --is-ancestor "$base_ref" HEAD 2>/dev/null; then
    BASE_READING=contained
    return 0
  fi
  base_policy_read "$wt" "$branch" "${4:-}"
  if [[ "$BASE_POLICY" != queue ]]; then
    BASE_READING=behind
    return 0
  fi
  merge_trial "$base_ref" HEAD git -C "$wt"
  case "$MERGE_TRIAL" in
    clean) BASE_READING=merges-cleanly ;;
    conflicts) BASE_READING=conflicts ;;
    *) BASE_READING=trial-failed ;;
  esac
}
