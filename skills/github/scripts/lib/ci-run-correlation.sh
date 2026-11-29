#!/usr/bin/env bash
# Shared CI check-rollup scoping for the PR merge/wait path.
#
# One implementation, sourced by every github command that reads check runs,
# so no two of them disagree about which run is current. tools/guard refuses
# a command that grows a local copy.

# Scope a `gh pr checks` array to the current authoritative substantive run per
# workflow, so checks from a SUPERSEDED run are not read as current failures.
# `gh pr checks` is already the rollup for the PR's current head; the run ids in
# each Actions link correlate duplicate contexts on that head.
#
# A later dispatch is not automatically authoritative. Approval-gated CI can
# receive a COMMENTED review event after the APPROVED one, and that later run is
# an intentional all-SKIPPED no-op while the earlier approved run is still live.
# So per workflow, select the latest run holding at least one non-skipped check,
# falling back to the latest all-skipped run only when no substantive run exists.
#
# "Latest" is NOT run-id order: a rerun starts another attempt under the ORIGINAL
# run id, so a re-executed attempt can carry a LOWER run id than a run dispatched
# between the original attempt and the rerun. Order instead by when the checks
# actually RAN — greatest [latest check `startedAt`, run id]. Time ordering
# applies ONLY when every run in the workflow group is settled (no pending check)
# and carries a usable `startedAt`; otherwise ordering falls back to run id.
# That keeps the in-flight case — a queued newer run with no timestamps yet, which
# must not lose to a completed older one — on the fail-closed path.
#
# A required workflow's bound run is kept whatever its rank, beside the run
# the ranking picks. Arg 1 is required_contexts' evidence: the runs it bound
# (`workflows[].runs[].id`, or `failed_runs`) were chosen by
# `latest_workflow_attempt`, the ordering the merge gate relies on, and the
# requirement matches that run's checks by link. Dropping the bound run when
# another run of its workflow executed later would report the bound job
# missing; dropping the ranked pick would hide that later run's red checks,
# which still block under `all_checks` and warn as optional otherwise. Without
# bound runs (the default [], or pending or unreadable evidence) a workflow
# keeps its ranked pick alone.
#
# Custom commit statuses (for example `CI Required`) link to an Actions run but
# have an empty `workflow`. When such a status points at a run ranking BEFORE the
# authoritative one for its workflow, and that authoritative run has no failures,
# rewrite the stale status to EXPECTED: it stays pending until the newer run
# publishes its own. A newer failed/cancelled run stays a terminal failure, and a
# replacement status that never arrives hits the normal waiter timeout. The
# comparison reuses the run-selection ordering, so "stale" and "not
# authoritative" cannot drift apart.
#
# Checks with no parseable run id in `link` (external contexts, default-setup
# `.../runs/<CHECK_RUN_ID>` links, older gh output with no link) are always kept,
# deduped by name keeping the latest `startedAt`.

# Shared jq preamble: the run-id extraction, the check-bucket taxonomy, and
# the run-scope reduction, exported as one string so every consumer (this
# scoping, pr-merge's classification and head_runs, ci-classify-refusal's
# diagnosis) prepends the SAME definitions —
# a local `def bucket`/`def runid` copy is the drift this library exists to
# kill, and tools/guard refuses one.
# `red` is the failed/cancelled bucket test, and `required_only($req)` asks
# whether the base branch requires this context or workflow check — the one definition
# of "this check can block", shared by pr-merge's classification and
# ci-classify-refusal's `fail:` lines so the two cannot contradict each other
# about the same check. `$req` is a parameter rather than a `$required`
# global so a program that never filters need not declare one.
# `runid` maps a check to its Actions run id (number) or null. `head_runs`
# (input: a SCOPED check array) names the run ids a classification was scoped
# to: every run the scoped checks link to — authoritative workflow runs and
# custom commit statuses alike, so a status failure on a mixed head names its
# run beside the workflow's instead of vanishing behind it. The one exclusion
# is a status held EXPECTED: its link names the superseded run the rewrite
# just retired, which must not read as current scope.
# An old run finishing later does not replace a newer run. Reruns keep their
# original id, so a later attempt can replace it through its execution time.
COPILOT_REVIEW_CHECK_NAME='copilot-pull-request-reviewer'
CI_RUN_JQ_DEFS='
  def is_review_check: .name == "'"$COPILOT_REVIEW_CHECK_NAME"'";
  def latest_workflow_attempt:
    max_by(.id) as $newest
    | map(select(.id == $newest.id or ((.run_attempt // 1) > 1
        and ((.run_started_at // .updated_at // "") > ($newest.run_started_at // $newest.updated_at // "")))))
    | max_by([(.run_started_at // .updated_at // ""), .id]);
  def runid:
    (.link // "")
    | ((capture("/actions/runs/(?<r>[0-9]+)")? | .r) // null)
    | (if . == null then null else tonumber end);
  def bucket:
    (.bucket // (
      if (.state == "SUCCESS") then "pass"
      elif (.state == "SKIPPED") then "skipping"
      elif ((.state // "") | IN("PENDING", "QUEUED", "IN_PROGRESS", "WAITING", "REQUESTED", "EXPECTED")) then "pending"
      elif (.state == "CANCELLED") then "cancel"
      else "fail"
      end
    ));
  def head_runs:
    [.[]
     | select(((.workflow // "") != "") or ((.state // "") != "EXPECTED"))
     | runid
     | select(. != null)]
    | unique;
  def red:
    (bucket != "pass") and (bucket != "skipping") and (bucket != "pending");
  # Arrays remain the classic-context interface. Workflow evidence is never
  # flattened into that interface: Actions permits jobs to share names.
  def requirement_set($req):
    if ($req | type) == "array" then
      {contexts: $req, workflows: [], all_checks: (($req | length) == 0)}
    else {contexts: [], workflows: [], all_checks: false, failed_runs: []} + $req end;
  def required_only($req):
    . as $check | requirement_set($req) as $requirements
    | $requirements.all_checks == true
      or (($requirements.contexts | index($check.name)) != null)
      or any($requirements.workflows[]?.runs[]?.checks[]?; .link == $check.link)
      or any($requirements.failed_runs[]?; . == ($check | runid));
  def missing_required($req):
    . as $checks | requirement_set($req) as $requirements
    | ([$requirements.contexts[] | . as $name
        | select(all($checks[]; .name != $name)) | {name: $name}]
       + [$requirements.workflows[]?.runs[]?.checks[]? | . as $member
          | select(all($checks[]; .link != $member.link))])
    | unique | map(. + {name: (.name + " (missing)"), state: "EXPECTED", bucket: "pending"});
'

scope_current_run() {
  jq -c --argjson req "${1:-[]}" "$CI_RUN_JQ_DEFS"'
    def status_target:
      ((.link // "") | test("/actions/runs/[0-9]+/?$"));
    # Go renders a missing timestamp as its zero value; treat that as unknown.
    def started:
      (.startedAt // "")
      | if . == "0001-01-01T00:00:00Z" then "" else . end;
    map(. + {
      "_runid": runid,
      "_bucket": bucket,
      "_status_target": status_target,
      "_started": started
    })
    | ([.[] | select(._runid == null)]) as $norun
    | ([.[] | select(._runid != null and ((.workflow // "") != ""))]) as $jobs
    | ([.[] | select(._runid != null and ((.workflow // "") == ""))]) as $run_statuses
    | ($jobs
        | group_by(.workflow)
        | map(
            group_by(._runid)
            | map({
                workflow: (.[0].workflow // ""),
                runid: .[0]._runid,
                checks: .,
                substantive: any(.[]; ._bucket != "skipping"),
                pending: any(.[]; ._bucket == "pending"),
                last_start: ([.[] | ._started] | max // ""),
                failed: ([.[] | select((._bucket != "pass") and (._bucket != "skipping") and (._bucket != "pending"))] | length)
              })
            # Rank by when the run last executed, tiebroken by run id — but only
            # when every run here is settled and timestamped. Otherwise rank by
            # run id alone.
            | (if all(.[]; (.pending | not) and (.last_start != ""))
               then map(.rank = [.last_start, .runid])
               else map(.rank = ["", .runid])
               end)
          )) as $ranked_groups
    | (requirement_set($req) | [.workflows[]?.runs[]?.id, .failed_runs[]?]) as $bound
    | ($ranked_groups
        | map(
            (map(select(.runid | IN($bound[])))) as $bound_runs
            | (map(select(.substantive))) as $substantive
            | (if ($substantive | length) > 0 then $substantive else . end
               | max_by(.rank)) as $pick
            | $bound_runs + [$pick | select(.runid | IN($bound[]) | not)]
          )
        | add // []) as $selected_runs
    | ($ranked_groups | add // []) as $all_runs
    | ($selected_runs | map(.checks) | add // []) as $scoped_jobs
    | ($run_statuses
        | group_by(.name)
        | map(max_by(._runid))) as $latest_statuses
    | ($latest_statuses
        | map(
            . as $status
            | ([$jobs[]
                | select(._runid == $status._runid)
                | .workflow]
                | unique
                | .[0] // "") as $source_workflow
            | ([$all_runs[]
                | select(.workflow == $source_workflow and .runid == $status._runid)]
                | .[0]) as $status_run
            # A selected run is current, so a status linking one is never stale.
            | ([$selected_runs[]
                | select(.workflow == $source_workflow
                         and $status_run != null
                         and ($status._runid | IN($selected_runs[].runid) | not)
                         and .rank > $status_run.rank)]
                | .[0]) as $newer_run
            | if ($status._status_target
                  and $source_workflow != ""
                  and $newer_run != null
                  and $newer_run.failed == 0) then
                .state = "EXPECTED"
                | .bucket = "pending"
                | ._bucket = "pending"
              else
                .
              end
          )) as $scoped_statuses
    | ($norun | group_by(.name) | map(sort_by(.startedAt // "") | last)) as $norun_deduped
    | ($scoped_jobs + $scoped_statuses + $norun_deduped)
    | map(del(._runid, ._bucket, ._status_target, ._started))
  '
}

# Fetch the `gh pr checks` rollup for a PR (arg 1), startedAt included —
# scope_current_run orders runs by it. gh exits 8 while checks are pending
# but still prints usable JSON, so any valid array on stdout is
# authoritative regardless of the exit status. The answer is stdout alone:
# gh can write a hint to stderr on success, as 2.105.0 does. A non-array
# answer returns 1, prints nothing on stdout and puts gh's stderr on stderr.
# Arg 2, when given, is the owner/name the PR lives in, as
# required_contexts takes it; without it gh resolves the repository from
# the working directory. A subshell, so the scratch file's trap leaves the
# caller's traps alone. errors is not local: bash 3.2 drops a function's
# locals before an exit inside a command substitution runs the EXIT trap.
fetch_checks_rollup() (
  local out repo="${2:-}" repo_arg=()
  if [ -n "$repo" ]; then
    repo_arg=(--repo "$repo")
  fi
  if ! errors=$(mktemp); then
    printf 'fetch_checks_rollup: scratch=mktemp-failed pr=%s\n' "$1" >&2
    exit 1
  fi
  trap 'rm -f -- "$errors"' EXIT
  out=$(gh pr checks "$1" ${repo_arg[@]+"${repo_arg[@]}"} --json name,state,bucket,link,startedAt,workflow 2>"$errors") || true
  if ! jq -e 'type == "array"' >/dev/null 2>&1 <<<"$out"; then
    cat <"$errors" >&2
    exit 1
  fi
  printf '%s\n' "$out"
)

# Classify a raw (already-validated) `gh pr checks` rollup in one pass:
# compact the snapshot, scope it, name the run scope, and join the pending/
# failed check names into issue text. Emits one JSON object
#   {checks, head_runs, pending, failed, optional_failed}
# where `checks` is the compacted raw rollup — the single snapshot consumers
# re-scope — and the other three are ", "-joined display strings. Names are
# cleaned of newlines: check names are chosen by fork PRs and third-party
# check apps, and a newline inside one would forge a standalone entry in the
# line-oriented output built from these strings.
#
# Arg 1 is required_contexts' complete evidence object; the scoping keeps the
# workflow runs it bound. Classic names and workflow check links remain
# separate. Red optional checks block nothing.
# A bare array as the argument names classic contexts alone; [] counts every check.
#
# A required context the scoped rollup carries no check for is `pending` as
# `<context> (missing)`. GitHub waits for every required context to report,
# so a rollup that simply lacks one is not a rollup with nothing to wait for;
# reading the scoped checks alone would answer "mergeable" while GitHub still
# blocks. A context present only in a superseded run counts as missing for the
# same reason: the authoritative run has not published it.
classify_checks_rollup() {
  local raw scoped required="${1:-[]}"
  raw=$(jq -c .) || return 1
  scoped=$(echo "$raw" | scope_current_run "$required") || return 1
  jq -cn --argjson raw "$raw" --argjson scoped "$scoped" --argjson required "$required" "$CI_RUN_JQ_DEFS"'
    def clean: tostring | gsub("[\r\n\t]"; " ");
    def shown: (.name | clean) + " (" + .state + ")";
    {
      checks: $raw,
      head_runs: ($scoped | head_runs),
      pending: (([$scoped[] | select((bucket == "pending") and required_only($required)) | shown]
                 + [($scoped | missing_required($required))[] | .name | clean])
                | join(", ")),
      failed: ([$scoped[] | select(red and required_only($required)) | shown] | join(", ")),
      optional_failed: ([$scoped[] | select(red and (required_only($required) | not)) | shown] | join(", "))
    }'
}

# The base branch's required status-check contexts, read from
# its ruleset and classic-protection endpoints. GitHub merges a PR whose
# non-required checks are red, so these names are what the CI gate may block
# on. Other unreadable protection and unnameable rule types keep the all-check
# fallback. A known required workflow needs its own readable outcome.
#
# An empty classic list counts only when the branch answer actually carried a
# `protection` object. GitHub omits that key from the branch payload for a
# caller without push access, and a missing key parses cleanly and exits 0, so
# reading it as "nothing required" would narrow the set to the ruleset
# contexts alone under a read-only token.
#
# The ruleset read also refuses on a rule type it cannot account for. Only
# `required_status_checks` names its contexts; the types listed in the filter
# below gate the ref, its commits, its files or its reviews and put nothing in
# the check rollup. `pull_request` is the review gate among them: it demands a
# REVIEW and, where set, resolved threads, which GitHub enforces itself and
# never reports as a check on the head. `copilot_code_review`
# only requests a review and gates no merge at all. Required workflows resolve
# their source definitions and consumer check identities below. Scanning,
# quality, coverage and license rules gate on results GitHub enforces
# separately from status checks. An unrecognized type may gate on a check
# this reader cannot identify, so it keeps the all-check fallback.
# Rule types: https://docs.github.com/en/rest/repos/rules#get-rules-for-a-branch
# Scanning: https://docs.github.com/en/code-security/concepts/code-scanning/merge-protection
RULESET_CONTEXTS_JQ='
  [
    "branch_name_pattern", "code_coverage", "code_quality", "code_scanning",
    "commit_author_email_pattern",
    "commit_message_pattern", "committer_email_pattern",
    "copilot_code_review", "creation",
    "deletion", "file_extension_restriction", "file_path_restriction",
    "license_compliance_scanning", "max_file_path_length", "max_file_size", "merge_queue",
    "non_fast_forward", "pull_request", "required_deployments",
    "required_linear_history", "required_signatures",
    "required_status_checks", "tag_name_pattern", "update", "workflows"
  ] as $accounted
  | if type == "array" then .[] else {type: "invalid-response"} end
  | (.type // "") as $type
  | (select(($accounted | index($type)) == null) | "unnameable:" + $type)
  , (select($type == "required_status_checks")
     | .parameters.required_status_checks
     | if type == "array" and all(.[]; (.context | type == "string" and length > 0))
       then .[] | "ctx:" + .context
       else "unnameable:required_status_checks" end)
  , (select($type == "workflows")
     | if (.parameters.workflows | type) == "array" and (.parameters.workflows | length) > 0
       then .parameters.workflows[] | "workflow:" + tojson
       else "unreadable:workflows" end)'
# Both reads yield one line per rule: `ctx:<context>` for a context a ruleset
# or classic protection names, `workflow:<json>` for a required workflow,
# `unnameable:<type>` for a ruleset rule gating
# on a check it does not name. Unreadable workflow parameters refuse.
# Ready evidence holds classic contexts, distinct workflow definitions with
# their consumer runs and check links, and all_checks for fallback protection.
# Failed evidence holds failed_runs so a caller can rerun the bound workflow.
# Other unnameable rules retain the all-check fallback. Required workflows instead hold as pending, failed or unreadable;
# their partial job rollup cannot prove that the required run passed.
# Arg 2, when given, is the owner/name the PR lives in; without it gh resolves
# the repository from the working directory, as pr-merge relies on.
# Arg 3 binds workflow evidence to a caller's checks snapshot head.
required_contexts() {
    local pr_num="$1" repo="${2:-}" base="" rules="" classic="" branch_json=""
    local path="{owner}/{repo}" repo_arg=() fallback=false
    local head="${3:-}" runs workflow checks resolved repo_id evidence state
    local source sources source_names definition definitions revision source_repo source_sha candidates nodes request files matched bindings='[]' claimed_runs='[]' run suite
    if [ -n "$repo" ]; then
        path="$repo"
        repo_arg=(--repo "$repo")
    fi
    if ! base=$(gh pr view "$pr_num" ${repo_arg[@]+"${repo_arg[@]}"} --json baseRefName --jq '.baseRefName' 2>/dev/null) || [ -z "$base" ] \
        || ! base=$(jq -nr --arg v "$base" '$v | @uri') \
        || ! rules=$(gh api "repos/$path/rules/branches/$base" --paginate --jq "$RULESET_CONTEXTS_JQ" 2>/dev/null); then
        echo '{"state":"ready","contexts":[],"workflows":[],"all_checks":true}'
        return 0
    fi
    if ! branch_json=$(gh api "repos/$path/branches/$base" 2>/dev/null) \
        || ! classic=$(jq -er '
            def array_field($key):
                if has($key) then .[$key] | if type == "array" then . else error("unreadable " + $key) end else [] end;
            .protection
            | if type != "object" or (has("enabled") and (.enabled | type) != "boolean") then error("unreadable protection")
              elif has("required_status_checks") then .required_status_checks
                | if type != "object" then error("unreadable status checks")
                  else array_field("contexts") + [array_field("checks")[] | .context] end
              else [] end
            | map(if type == "string" and length > 0 then "ctx:" + . else error("unreadable context") end)
            | join("\n")' <<<"$branch_json" 2>/dev/null) \
        || grep -q '^unnameable:' <<<"$rules"; then
        fallback=true
    fi
    if grep -q '^unreadable:workflows' <<<"$rules"; then
        echo '{"state":"unreadable","contexts":[]}'
        return 0
    fi
    if grep -q '^workflow:' <<<"$rules"; then
        if ! definitions=$(jq -R -s -c '[split("\n")[] | select(startswith("workflow:")) | ltrimstr("workflow:") | fromjson] | unique[]' <<<"$rules"); then
            echo '{"state":"unreadable","contexts":[]}'
            return 0
        fi
        if { [ -z "$head" ] && ! head=$(gh pr view "$pr_num" ${repo_arg[@]+"${repo_arg[@]}"} --json headRefOid --jq '.headRefOid' 2>/dev/null); } \
            || [ -z "$head" ] \
            || ! repo_id=$(gh api "repos/$path" --jq '.id' 2>/dev/null) \
            || ! jq -e 'type == "number" and . > 0 and . == floor' >/dev/null 2>&1 <<<"$repo_id" \
            || ! revision=$(jq -nr --arg v "$head" '$v | @uri') \
            || ! runs=$(gh api "repos/$path/actions/runs?head_sha=$revision&per_page=100" --paginate --slurp 2>/dev/null) \
            || ! runs=$(jq -ce '
                [.[].workflow_runs[]] as $runs
                | if length > 0 and ($runs | length) < 1000 and all(.[]; (.workflow_runs | type) == "array" and .total_count == ($runs | length))
                  then $runs else error("incomplete workflow runs") end' <<<"$runs" 2>/dev/null); then
            echo '{"state":"unreadable","contexts":[]}'
            return 0
        fi
        while IFS= read -r workflow; do
            # The rules API names the source identity; the run repository
            # binds execution to the consumer. Validate each independently.
            if ! jq -e '
                (.repository_id | type == "number" and . > 0 and . == floor)
                and (.path | type == "string" and length > 0)' >/dev/null 2>&1 <<<"$workflow"; then
                echo '{"state":"unreadable","contexts":[]}'
                return 0
            fi
            if ! candidates=$(jq -ce --argjson workflow "$workflow" --arg head "$head" --argjson repo_id "$repo_id" '
                [.[] | select((.path | split("@")[0]) == $workflow.path and .head_sha == $head
                              and .repository.id == $repo_id)]
                | if all(.[]; (.id | type) == "number" and (.check_suite_node_id | type) == "string"
                              and (.check_suite_node_id | length) > 0) then . else error("unreadable run identity") end' <<<"$runs" 2>/dev/null); then
                echo '{"state":"unreadable","contexts":[]}'
                return 0
            fi
            nodes=$(jq -c 'map(.check_suite_node_id) | unique' <<<"$candidates") || return 1
            matched='[]'
            if [ "$nodes" != '[]' ]; then
                # gh can fail before reading input; finish the writer first.
                if ! request=$(jq -cn --argjson ids "$nodes" '{query: "query($ids:[ID!]!) { nodes(ids:$ids) { ... on CheckSuite { id databaseId workflowRun { databaseId runAttempt file { path repositoryName repositoryFileUrl viewerCanReadRepository } } } } }", variables:{ids:$ids}}') \
                    || ! files=$(gh api graphql --input - <<<"$request" 2>/dev/null) \
                    || ! files=$(jq -ce --slurpfile candidates <(printf '%s\n' "$candidates") '
                        if (.errors // [] | length) > 0 or (.data.nodes | type) != "array" then error("unreadable workflow files") else .data.nodes end
                        | . as $nodes
                        | [$candidates[0][] | . as $run
                           | ([$nodes[] | select(.id == $run.check_suite_node_id)] | if length == 1 then .[0] else error("missing workflow file") end) as $suite
                           | $suite.workflowRun as $execution
                           | $execution.file as $file
                           | if $suite.databaseId != $run.check_suite_id or $execution.databaseId != $run.id
                                or $execution.runAttempt != ($run.run_attempt // 1)
                                or $file.viewerCanReadRepository != true
                                or ($file.path | type) != "string" or ($file.repositoryName | type) != "string"
                                or ($file.repositoryFileUrl | type) != "string"
                                or ($file.repositoryName | test("^[^/]+/[^/]+$") | not)
                             then error("unreadable source proof") else $suite end]' <<<"$files" 2>/dev/null) \
                    || ! source_names=$(jq -r 'map(.workflowRun.file.repositoryName) | unique_by(ascii_downcase)[]' <<<"$files"); then
                    echo '{"state":"unreadable","contexts":[]}'
                    return 0
                fi
                sources='[]'
                # WorkflowRun.file.repositoryName supplies owner/name, not a
                # short name. The documented repository lookup returns its ID:
                # https://docs.github.com/en/rest/repos/repos#get-a-repository
                # https://docs.github.com/en/graphql/reference/actions#workflowrunfile
                while IFS= read -r source_repo; do
                    if ! source=$(gh api "repos/$source_repo" 2>/dev/null) \
                        || ! source=$(jq -ce --arg name "$source_repo" '
                            select((.id | type == "number" and . > 0 and . == floor)
                                   and (.full_name | type) == "string"
                                   and (.full_name | ascii_downcase) == ($name | ascii_downcase))' <<<"$source" 2>/dev/null); then
                        echo '{"state":"unreadable","contexts":[]}'
                        return 0
                    fi
                    sources=$(jq -cn --argjson sources "$sources" --argjson source "$source" '$sources + [$source]') || return 1
                done <<<"$source_names"
                if ! source=$(jq -ce --argjson rule "$workflow" '
                    map(select(.id == $rule.repository_id))
                    | if length > 1 then error("ambiguous source repository") else .[0] // {} end' <<<"$sources" 2>/dev/null); then
                    echo '{"state":"unreadable","contexts":[]}'
                    return 0
                fi
                if [ "$source" != '{}' ]; then
                    if ! definition=$(jq -ce --argjson rule "$workflow" '
                            select((.full_name | type) == "string" and (.full_name | test("^[^/]+/[^/]+$")))
                            | {rule: $rule, repository: .full_name,
                               revision: ($rule.sha // $rule.ref // .default_branch)}
                            | select((.rule.path | type) == "string" and (.rule.path | length) > 0
                                     and (.revision | type) == "string" and (.revision | length) > 0)' <<<"$source" 2>/dev/null) \
                        || ! source_repo=$(jq -r '.repository' <<<"$definition") \
                        || ! revision=$(jq -r '.revision | @uri' <<<"$definition"); then
                        echo '{"state":"unreadable","contexts":[]}'
                        return 0
                    fi
                    source_sha=$(jq -r '.rule.sha // ""' <<<"$definition") || return 1
                    if [ -z "$source_sha" ]; then
                        if ! source_sha=$(gh api "repos/$source_repo/commits/$revision" --jq '.sha' 2>/dev/null) \
                            || ! jq -en --arg sha "$source_sha" '$sha | test("^[0-9a-fA-F]{40}$")' >/dev/null 2>&1; then
                            echo '{"state":"unreadable","contexts":[]}'
                            return 0
                        fi
                    fi
                    if ! matched=$(jq -ce --slurpfile candidates <(printf '%s\n' "$candidates") --argjson definition "$definition" --argjson claimed_runs "$claimed_runs" --arg sha "$source_sha" '
                        . as $nodes
                        | [$candidates[0][] | . as $run
                           | ([$nodes[] | select(.id == $run.check_suite_node_id)] | .[0]) as $suite
                           | $suite.workflowRun.file as $file
                           | select($file.path == $definition.rule.path
                                    and ($file.repositoryName | ascii_downcase) == ($definition.repository | ascii_downcase)
                                    and ($file.repositoryFileUrl ==
                                         ("https://github.com/" + $definition.repository + "/blob/" + $sha + "/" + $definition.rule.path)
                                         or (($definition.rule.sha // "") == "" and $file.repositoryFileUrl ==
                                             ("https://github.com/" + $definition.repository + "/blob/" + $definition.revision + "/" + $definition.rule.path))))
                           # Metadata that matches distinct definitions cannot
                           # identify which one ran. Include older attempts in
                           # this claim so freshness cannot reuse them as proof.
                           | if ($claimed_runs | index($run.id)) != null then error("ambiguous source definition") else . end
                           | $run]' <<<"$files" 2>/dev/null); then
                        echo '{"state":"unreadable","contexts":[]}'
                        return 0
                    fi
                fi
            fi
            # Select freshness only among executions that prove this complete
            # definition. A run for another source or pin satisfies none of it.
            if ! evidence=$(jq -ce "$CI_RUN_JQ_DEFS"'
                group_by(.workflow_id) | map(latest_workflow_attempt)
                | if length == 0 or any(.[]; .status != "completed") then {state: "pending"}
                  elif any(.[]; (.conclusion | IN("success", "neutral", "skipped", "failure", "cancelled", "timed_out", "action_required", "startup_failure", "stale")) | not)
                    or any(.[]; (.check_suite_id | type != "number" or . <= 0)) then {state: "unreadable"}
                  elif any(.[]; (.conclusion | IN("success", "neutral", "skipped")) | not) then {state: "failed", failed_runs: [ .[] | select((.conclusion | IN("success", "neutral", "skipped")) | not) | .id ]}
                  else {state: "ready", runs: map({id, suite_id: .check_suite_id})} end
            ' <<<"$matched" 2>/dev/null); then
                echo '{"state":"unreadable","contexts":[]}'
                return 0
            fi
            state=$(jq -r '.state' <<<"$evidence") || return 1
            if [ "$state" != ready ]; then
                jq -c '{state, contexts: []} + (if .state == "failed" then {failed_runs} else {} end)' <<<"$evidence"
                return 0
            fi
            claimed_runs=$(jq -cn --argjson claimed "$claimed_runs" --slurpfile matched <(printf '%s\n' "$matched") '$claimed + [$matched[0][].id] | unique') || return 1
            resolved='[]'
            while IFS= read -r run; do
                suite=$(jq -r '.suite_id' <<<"$run") || return 1
                if ! checks=$(gh api "repos/$path/check-suites/$suite/check-runs?per_page=100" --paginate --slurp 2>/dev/null) \
                    || ! checks=$(jq -ce '
                        [.[].check_runs[]] as $checks
                        | if length > 0 and all(.[]; (.check_runs | type) == "array" and .total_count == ($checks | length))
                             and all($checks[]; (.name | type) == "string" and (.name | length) > 0
                                     and (.html_url | type) == "string" and (.html_url | length) > 0)
                          then $checks | map({name, link: .html_url})
                          else error("incomplete workflow checks") end' <<<"$checks" 2>/dev/null); then
                    echo '{"state":"unreadable","contexts":[]}'
                    return 0
                fi
                if [ "$checks" = '[]' ]; then
                    echo '{"state":"pending","contexts":[]}'
                    return 0
                fi
                resolved=$(jq -cn --argjson resolved "$resolved" --argjson run "$run" --argjson checks "$checks" '$resolved + [$run + {checks: $checks}]') || return 1
            done < <(jq -c '.runs[]' <<<"$evidence")
            bindings=$(jq -cn --argjson bindings "$bindings" --argjson definition "$definition" --argjson runs "$resolved" \
                --argjson repository_id "$repo_id" --arg head "$head" '$bindings + [{definition: $definition.rule, consumer: {repository_id: $repository_id, head: $head}, runs: $runs}]') || return 1
        done <<<"$definitions"
    fi
    printf '%s\n%s\n' "$rules" "$classic" | jq -R -s -c --argjson workflows "$bindings" --argjson fallback "$fallback" '
        (split("\n") | map(select(startswith("ctx:")) | ltrimstr("ctx:")) | unique) as $contexts
        | {state: "ready", contexts: $contexts, workflows: $workflows,
           all_checks: $fallback}'
}

# The `head-run: <ids>` line for a --check JSON (stdin): the run ids the CI
# classification was scoped to, "none" when no run-correlated checks exist.
CHECK_HEAD_RUN_LINE_JQ='"head-run: " + (.head_runs // [] | if length == 0 then "none" else map(tostring) | join(",") end)'
check_head_run_line() {
  jq -r "$CHECK_HEAD_RUN_LINE_JQ"
}

# Reduce a --check JSON (stdin) to its one-word verdict plus the head-run:
# line — the stderr contract of pr-merge --check. Terminal lifecycle states
# outrank the check answer.
check_verdict_lines() {
  jq -r '
    (if .state == "MERGED" then "merged"
     elif .state == "CLOSED" then "closed"
     elif .can_merge == true then "mergeable"
     else "blocked"
     end),
    '"$CHECK_HEAD_RUN_LINE_JQ"
}
