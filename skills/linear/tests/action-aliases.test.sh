#!/usr/bin/env bash
# bash-runtime: 4
# Legacy Linear callers use these aliases for issue relations and project dependencies.
# Inputs: skills/linear/scripts/linear.sh, skills/linear/scripts/commands/issues.sh,
# skills/linear/scripts/commands/projects.sh, skills/linear/scripts/lib/

set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/assert.sh
source "$SCRIPT_DIR/lib/assert.sh"
SKILL_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
assert_tmpdir TMP_ROOT

mkdir -p "$TMP_ROOT/.agents/skills" "$TMP_ROOT/bin"
cp -R "$SKILL_DIR" "$TMP_ROOT/.agents/skills/linear"
git -C "$TMP_ROOT" init -q
git -C "$TMP_ROOT" config gc.auto 0
git -C "$TMP_ROOT" config maintenance.auto false
cd -- "$TMP_ROOT"

cat >"$TMP_ROOT/bin/curl" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
config="$(cat)"
payload="$(sed -n 's/^data = //p' <<<"$config" | jq -r)"
query="$(jq -r '.query' <<<"$payload")"
variables="$(jq -c '.variables' <<<"$payload")"

case "$query" in
*"GetRelations"*)
  if [[ "$(jq -r '.id' <<<"$variables")" != PROJ-42 ]]; then
    printf '%s' '{"errors":[{"message":"unexpected issue id"}]}___HTTP_CODE___200'
    exit 0
  fi
  printf '%s' '{"data":{"issue":{"identifier":"PROJ-42","title":"Current","relations":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"id":"rel-1","type":"blocks","relatedIssue":{"id":"issue-43","identifier":"PROJ-43","title":"Downstream","state":{"name":"Todo"}}}]},"inverseRelations":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"id":"rel-2","type":"blocks","issue":{"id":"issue-41","identifier":"PROJ-41","title":"Upstream","state":{"name":"In Progress"}}}]}}}}___HTTP_CODE___200'
  ;;
*"projects(filter: {name: {eq: \$name}}"*)
  if [[ "$(jq -r '.name' <<<"$variables")" != 'Project "Quoted"' ]]; then
    printf '%s' '{"errors":[{"message":"unexpected project name"}]}___HTTP_CODE___200'
    exit 0
  fi
  printf '%s' '{"data":{"projects":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"id":"project-1"}]}}}___HTTP_CODE___200'
  ;;
*"GetProjectDependencies"*)
  if [[ "$(jq -r '.id' <<<"$variables")" != "project-1" ]]; then
    printf '%s' '{"errors":[{"message":"dependencies query did not use resolved project id"}]}___HTTP_CODE___200'
    exit 0
  fi
  printf '%s' '{"data":{"project":{"id":"project-1","name":"Project \"Quoted\"","relations":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"id":"dep-1","type":"dependency","anchorType":"project","relatedAnchorType":"project","relatedProject":{"id":"project-0","name":"Foundation","state":"started","progress":0.5}}]},"inverseRelations":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"id":"dep-2","type":"dependency","anchorType":"project","relatedAnchorType":"project","project":{"id":"project-2","name":"Followup","state":"planned","progress":0}}]}}}}___HTTP_CODE___200'
  ;;
*)
  printf '%s' '{"errors":[{"message":"unexpected query"}]}___HTTP_CODE___200'
  ;;
esac
SH
chmod +x "$TMP_ROOT/bin/curl"

run_alias() {
  env -i PATH="$TMP_ROOT/bin:$PATH" HOME="$TMP_ROOT" \
    XDG_CONFIG_HOME="$TMP_ROOT/config" XDG_DATA_HOME="$TMP_ROOT/data" \
    XDG_STATE_HOME="$TMP_ROOT/state" XDG_CACHE_HOME="$TMP_ROOT/cache" \
    LINEAR_API_KEY_OVERRIDE=test-token \
    "$BASH" .agents/skills/linear/scripts/linear.sh "$@" --format=safe
}

run_output issues_out issues_rc run_alias issues relations PROJ-42
assert_eq "issues relations alias exits zero" "$issues_rc" 0
assert_jq "issues relations alias routes to the canonical relation list" \
  "$issues_out" '.blocks[0].id == "PROJ-43" and .blocked_by[0].id == "PROJ-41"'

run_output projects_out projects_rc run_alias projects dependencies 'Project "Quoted"'
assert_eq "projects dependencies alias exits zero" "$projects_rc" 0
assert_jq "projects dependencies alias routes to the canonical dependency list" \
  "$projects_out" '.name == "Project \"Quoted\"" and .blocked_by[0].name == "Foundation" and .blocks[0].name == "Followup"'
