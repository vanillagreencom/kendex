#!/usr/bin/env bash
# bash-runtime: 4
# Tests for issues create/update --description-file parsing without the real API.

set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/assert.sh
source "$SCRIPT_DIR/lib/assert.sh"
SKILL_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
assert_tmpdir TMP_ROOT

mkdir -p "$TMP_ROOT/.agents/skills" "$TMP_ROOT/bin"
cp -R "$SKILL_DIR" "$TMP_ROOT/.agents/skills/linear"
# The CLI resolves its project from git rev-parse --show-toplevel, so the
# fixture is a repository of its own.
git -C "$TMP_ROOT" init -q -b main
git -C "$TMP_ROOT" config gc.auto 0
git -C "$TMP_ROOT" config maintenance.auto false

# Mocked curl: routes by GraphQL operation, logs each request payload for assertions.
cat >"$TMP_ROOT/bin/curl" <<'SH'
#!/usr/bin/env bash
config="$(cat)"
if [[ "$config" == *'upload-file = '* ]]; then
  printf '200'
  exit 0
fi
payload="$(sed -n 's/^data = //p' <<<"$config" | jq -r)"
query="$(jq -r '.query' <<<"$payload")"
variables="$(jq -c '.variables' <<<"$payload")"
printf '%s\n' "$payload" >> "${CURL_PAYLOAD_LOG:?}"

issue_json='{"id":"issue-uuid","identifier":"PROJ-1","title":"t","description":"d","state":{"name":"Todo","type":"unstarted"},"assignee":null,"project":null,"projectMilestone":null,"cycle":null,"parent":null,"team":{"key":"PROJ","name":"Claude"},"labels":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[]},"priority":3,"estimate":null,"sortOrder":1.0,"url":"https://linear.app/test/issue/PROJ-1","createdAt":"2026-07-03T00:00:00Z","updatedAt":"2026-07-03T00:00:00Z","archivedAt":null,"trashed":null,"relations":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[]},"inverseRelations":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[]}}'

case "$query" in
*"fileUpload("*)
  printf '%s' '{"data":{"fileUpload":{"success":true,"uploadFile":{"uploadUrl":"https://uploads.linear.app/put/shot.png","assetUrl":"https://uploads.linear.app/asset/shot.png","headers":[]}}}}___HTTP_CODE___200'
  ;;
*"teams(filter:"*)
  printf '%s' '{"data":{"teams":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"id":"team-uuid","key":"PROJ","name":"Claude"}]}}}___HTTP_CODE___200'
  ;;
*"query GetState("*|*"query GetBacklogState("*)
  printf '%s' '{"data":{"workflowStates":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"id":"state-backlog","type":"backlog"}]}}}___HTTP_CODE___200'
  ;;
*"issueCreate(input:"*)
  printf '%s' "{\"data\":{\"issueCreate\":{\"success\":true,\"issue\":$issue_json}}}___HTTP_CODE___200"
  ;;
*"issueUpdate(id:"*)
  printf '%s' "{\"data\":{\"issueUpdate\":{\"success\":true,\"issue\":$issue_json}}}___HTTP_CODE___200"
  ;;
*"issue(id:"*)
  printf '%s' "{\"data\":{\"issue\":$issue_json}}___HTTP_CODE___200"
  ;;
*)
  printf '%s' '{"errors":[{"message":"unexpected query"}]}___HTTP_CODE___200'
  ;;
esac
SH
chmod +x "$TMP_ROOT/bin/curl"

LINEAR="$TMP_ROOT/.agents/skills/linear/scripts/linear.sh"

# Multiline markdown with backticks and quotes that must survive verbatim.
desc_file="$TMP_ROOT/description.md"
cat >"$desc_file" <<'MD'
## Plan

Use `foo_bar()` and preserve "quoted" values exactly.

- item one
- item two
MD

# --- create with --description-file --------------------------------------------
create_log="$TMP_ROOT/create-payloads.jsonl"
: >"$create_log"
create_rc=0
create_out="$(cd "$TMP_ROOT" && PATH="$TMP_ROOT/bin:$PATH" LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=PROJ LINEAR_REQUIRE_REACH= CURL_PAYLOAD_LOG="$create_log" \
  bash "$LINEAR" issues create --title "New task" --team Claude --description-file "$desc_file" 2>&1)" || create_rc=$?
assert_eq "issues create --description-file exits zero" "$create_rc" 0

assert_jq "issues create --description-file reports the created issue" \
  "$create_out" '.success == true and .identifier == "PROJ-1"'
assert "the issueCreate payload carries the markdown description verbatim" \
  jq -s -e '
    any(.[];
      (.query | contains("issueCreate"))
      and (.variables.input.description | contains("## Plan"))
      and (.variables.input.description | contains("`foo_bar()`"))
      and (.variables.input.description | contains("\"quoted\""))
      and (.variables.input.description | contains("- item one")))
  ' "$create_log"

# --- update with --description-file --------------------------------------------
update_log="$TMP_ROOT/update-payloads.jsonl"
: >"$update_log"
update_rc=0
update_out="$(cd "$TMP_ROOT" && PATH="$TMP_ROOT/bin:$PATH" LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=PROJ LINEAR_REQUIRE_REACH= CURL_PAYLOAD_LOG="$update_log" \
  bash "$LINEAR" issues update PROJ-1 --description-file "$desc_file" 2>&1)" || update_rc=$?
assert_eq "issues update --description-file exits zero" "$update_rc" 0

assert_jq "issues update --description-file reports success" "$update_out" '.success == true'
assert "the issueUpdate payload carries the markdown description verbatim" \
  jq -s -e '
    any(.[];
      (.query | contains("issueUpdate"))
      and (.variables.input.description | contains("## Plan"))
      and (.variables.input.description | contains("`foo_bar()`"))
      and (.variables.input.description | contains("\"quoted\"")))
  ' "$update_log"

# --- helper: a command must fail with an expected stderr substring --------------
assert_fails() {
  local label="$1" expected="$2"
  shift 2
  local err_file="$TMP_ROOT/err.txt" rc=0
  (cd "$TMP_ROOT" && PATH="$TMP_ROOT/bin:$PATH" LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=PROJ LINEAR_REQUIRE_REACH= \
    CURL_PAYLOAD_LOG="$TMP_ROOT/refusal-payloads.jsonl" bash "$LINEAR" "$@") >"$TMP_ROOT/out.txt" 2>"$err_file" || rc=$?

  assert_ne "$label: exits nonzero" "$rc" 0
  assert_file_contains "$label" "$err_file" "$expected"
}

# --- mutual exclusivity (create + update) --------------------------------------
assert_fails "create refuses --description with --description-file" "mutually exclusive" \
  issues create --title "New task" --team Claude --description inline --description-file "$desc_file"
assert_fails "update refuses --description with --description-file" "mutually exclusive" \
  issues update PROJ-1 --description inline --description-file "$desc_file"

# --- unreadable / missing path errors (create + update) ------------------------
assert_fails "create refuses an unreadable --description-file" "not readable" \
  issues create --title "New task" --team Claude --description-file "$TMP_ROOT/does-not-exist.md"
assert_fails "update refuses an unreadable --description-file" "not readable" \
  issues update PROJ-1 --description-file "$TMP_ROOT/does-not-exist.md"

# An owner close supplies an empty inline description when no body remains.
# With the filing guard off, an empty file clears it; an omitted option keeps it.
empty_file="$TMP_ROOT/empty.md"
: >"$empty_file"
printf 'PNGDATA' >"$TMP_ROOT/shot.png"
for form in absent inline equals file file-equals nonempty empty-image absent-image; do
  args=()
  case "$form" in
    absent) args=(--title renamed) ;;
    inline) args=(--description "") ;;
    equals) args=(--description=) ;;
    file) args=(--description-file "$empty_file") ;;
    file-equals) args=(--description-file="$empty_file") ;;
    nonempty) args=(--description $'Engineering body.\n\n') ;;
    empty-image) args=(--description "" --attach "$TMP_ROOT/shot.png") ;;
    absent-image) args=(--attach "$TMP_ROOT/shot.png") ;;
  esac
  log="$TMP_ROOT/$form.jsonl"
  : >"$log"
  rc=0
  (cd "$TMP_ROOT" && env -i HOME="$TMP_ROOT" PATH="$TMP_ROOT/bin:$PATH" \
    LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=PROJ LINEAR_REQUIRE_REACH= CURL_PAYLOAD_LOG="$log" \
    bash "$LINEAR" issues update PROJ-1 "${args[@]}") >"$TMP_ROOT/$form.out" 2>"$TMP_ROOT/$form.err" || rc=$?
  assert_eq "$form description update succeeds" "$rc" 0
  case "$form" in
    absent) rule='has("description") | not' ;;
    nonempty) rule='.description == "Engineering body.\n\n"' ;;
    empty-image) rule='.description == "![shot.png](https://uploads.linear.app/asset/shot.png)"' ;;
    absent-image) rule='.description == "d\n\n![shot.png](https://uploads.linear.app/asset/shot.png)"' ;;
    *) rule='has("description") and .description == ""' ;;
  esac
  assert "$form description update sends the requested value" jq -s -e \
    '[.[] | select(.query | contains("issueUpdate")) | .variables.input] | length == 1 and (.[0] | '"$rule"')' "$log"
done
log="$TMP_ROOT/empty-conflict.jsonl"
: >"$log"
rc=0
(cd "$TMP_ROOT" && env -i HOME="$TMP_ROOT" PATH="$TMP_ROOT/bin:$PATH" \
  LINEAR_API_KEY_OVERRIDE=test-token LINEAR_TEAM=PROJ LINEAR_REQUIRE_REACH= CURL_PAYLOAD_LOG="$log" \
  bash "$LINEAR" issues update PROJ-1 --description "" --description-file "$desc_file") \
  >"$TMP_ROOT/empty-conflict.out" 2>"$TMP_ROOT/empty-conflict.err" || rc=$?
assert_ne "update refuses empty --description with --description-file: exits nonzero" "$rc" 0
assert "empty description conflict sends no issue update" jq -s -e \
  'all(.[]; .query | contains("issueUpdate") | not)' "$log"
