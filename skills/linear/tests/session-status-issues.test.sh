#!/usr/bin/env bash
# bash-runtime: 4
# session-status counts the issues its own reads select. The research read
# asks for the research label, completed state and an updatedAt at or after
# the --research-days cut, and every issue it returns is counted. No read asks
# for archived issues, so the archived and trashed issues Linear leaves out by
# default reach no section.
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)" || exit 1
source "$SCRIPT_DIR/lib/assert.sh"
SKILL_DIR="$(cd -- "$SCRIPT_DIR/.." && pwd -P)" || exit 1
assert_tmpdir TMP_ROOT
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || exit 1

mkdir -p "$TMP_ROOT/.agents/skills" "$TMP_ROOT/bin"
git -C "$TMP_ROOT" init -q -b main
cp -R "$SKILL_DIR" "$TMP_ROOT/.agents/skills/linear"

# The clock: N days back from now answers 2026-09-N, so the cut names the day
# count it was asked for (GNU `-d "-N days"`, BSD `-v-Nd`); every other date
# call reaches the system's date.
REAL_DATE=$(command -v date) || { echo 'session-status-issues: date=missing' >&2; exit 1; }
cat >"$TMP_ROOT/bin/date" <<STUB
#!/usr/bin/env bash
if [[ "\$*" =~ -([0-9]+)\ days|-v-([0-9]+)d ]]; then
    printf '2026-09-%02dT12:00:00.000Z\\n' "\$((10#\${BASH_REMATCH[1]}\${BASH_REMATCH[2]}))"
else
    exec "$REAL_DATE" "\$@"
fi
STUB
chmod +x "$TMP_ROOT/bin/date"

# Linear as it pages: an archived row only when the query asks for archived
# rows, as includeArchived defaults to false. One started project. Its open
# issues: KEN-1 and the trashed KEN-2. The research read, answered only for
# its exact filter: KEN-3 and the archived KEN-4. Children of In Review
# parents: KEN-5 and the trashed KEN-6, both under the In Review KEN-7. Each
# request's variables are kept in $CALLS.
cat >"$TMP_ROOT/bin/curl" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
config=$(cat)
payload=$(sed -n 's/^data = //p' <<<"$config" | jq -r)
jq -c '.variables' <<<"$payload" >>"$CALLS"
jq -cj '
def names:
    if $ENV.RENAMED_FIXTURE == "1" then
        {todo: "Ready, queued", research: "Discovery", review: "Peer check", verifying: "Post-release check", perpetual: "Standing"}
    else {todo: "Todo", research: "research", review: "In Review", verifying: "Verifying", perpetual: "perpetual"} end;
def closed: {pageInfo: {hasNextPage: false, endCursor: null}, nodes: []};
def issue($id; $state; $type; $labels; $extra): {id: ("uuid-" + $id), identifier: $id, title: $id, description: "",
    url: "", priority: 2, state: {name: $state, type: $type},
    team: {id: ("team-" + ($id | split("-")[0]))},
    labels: {pageInfo: {hasNextPage: false, endCursor: null}, nodes: ($labels | map({name: .}))},
    project: {id: "p1", name: "Project"}, cycle: null, parent: null, archivedAt: null, trashed: null,
    relations: closed, inverseRelations: closed} + $extra;
def page($rows): {pageInfo: {hasNextPage: false, endCursor: null}, nodes: $rows};
def matches_name($filter; $name):
    if $filter.in != null then $filter.in | index($name) != null
    elif $filter.eq != null then $filter.eq == $name
    else true end;
def matches_roles($f):
    . as $row |
    if $f.or then any($f.or[]; . as $arm | $row | matches_roles($arm))
    else ($f.team.id.eq == null or $f.team.id.eq == .team.id)
        and ($f.team.id.neq == null or $f.team.id.neq != .team.id)
        and matches_name($f.state.name; .state.name)
        and matches_name($f.state.type; .state.type)
        and ($f.labels.name.eq == null or any(.labels.nodes[]; .name == $f.labels.name.eq))
    end;
def parent_ref($id): {id: ("uuid-" + $id), identifier: $id, title: $id};
def local_rows: [
    issue("KEN-1"; names.todo; "unstarted"; ["agent:runtime"]; {}),
    issue("KEN-2"; "Todo"; "unstarted"; ["agent:runtime"]; {archivedAt: "2026-10-01T00:00:00.000Z", trashed: true}),
    issue("KEN-3"; "Done"; "completed"; [names.research]; {project: null}),
    issue("KEN-4"; "Done"; "completed"; ["research"]; {project: null, archivedAt: "2026-10-01T00:00:00.000Z"}),
    issue("KEN-5"; names.todo; "unstarted"; []; {project: null, parent: parent_ref("KEN-7")}),
    issue("KEN-8"; names.verifying; "started"; []; {project: null, parent: parent_ref("KEN-7")}),
    issue("KEN-6"; names.todo; "unstarted"; []; {project: null, parent: parent_ref("KEN-7"),
      archivedAt: "2026-10-01T00:00:00.000Z", trashed: true}),
    issue("KEN-9"; names.verifying; "started"; []; {project: null, parent: parent_ref("KEN-5")}),
    issue("KEN-7"; names.review; "started"; []; {project: null})
] + if $ENV.RENAMED_FIXTURE == "1" then [
    issue("KEN-10"; names.verifying; "unstarted"; []; {project: null, parent: parent_ref("KEN-7")}),
    issue("KEN-11"; names.review; "unstarted"; []; {project: null, parent: parent_ref("KEN-7")}),
    issue("KEN-12"; names.verifying; null; []; {project: null, parent: parent_ref("KEN-5")}),
    issue("KEN-13"; names.todo; "started"; []; {}),
    issue("KEN-14"; names.review; "unstarted"; []; {project: null}),
    issue("KEN-15"; "Backlog"; "backlog"; []; {project: null, parent: parent_ref("KEN-14")})
] else [] end;
def foreign_rows: [
    issue("OPS-1"; "Todo"; "unstarted"; []; {}),
    issue("OPS-2"; "Ready, queued"; "unstarted"; []; {}),
    issue("OPS-3"; "Done"; "completed"; ["research"]; {project: null}),
    issue("OPS-4"; "Done"; "completed"; ["Discovery"]; {project: null}),
    issue("OPS-5"; "In Review"; "started"; []; {project: null}),
    issue("OPS-6"; "Todo"; "unstarted"; []; {project: null, parent: parent_ref("OPS-5")}),
    issue("OPS-7"; "Post-release check"; "started"; []; {project: null, parent: parent_ref("OPS-6")}),
    issue("OPS-8"; "Verifying"; "started"; []; {project: null, parent: parent_ref("OPS-6")}),
    issue("OPS-9"; "Peer check"; "started"; []; {project: null}),
    issue("OPS-10"; "Todo"; "unstarted"; []; {project: null, parent: parent_ref("OPS-9")})
];
def project_label($name; $team):
    {name: $name, team: (if $team then {id: $team} else null end)};
def project($id; $labels): {id: $id, name: ("Project " + $id), description: "", state: "started",
    progress: 0, priority: 1, sortOrder: 1, labels: $labels, relations: closed, inverseRelations: closed};
(local_rows + if $ENV.RENAMED_FIXTURE == "1" then foreign_rows else [] end) as $rows |
.query as $q | .variables.filter as $f | ($q | test("includeArchived: *true")) as $archived |
def label_page($labels):
    page(if $q | contains("name team { id }") then $labels else $labels | map(del(.team)) end);
(
if ($q | test("SessionProjects")) then {data: {projects: page([
    project("p1"; label_page([project_label(names.perpetual; "team-KEN")]))
    ] + if $ENV.RENAMED_FIXTURE == "1" then [
        project("p2"; label_page([project_label("perpetual"; "team-OPS")])),
        project("p3"; label_page([project_label("Standing"; "team-OPS")])),
        project("p4"; label_page([project_label("perpetual"; null)])),
        project("p5"; label_page([project_label("Standing"; null)])),
        project("p6"; (label_page([project_label("Standing"; "team-OPS")]) + {
            pageInfo: {hasNextPage: true, endCursor: "labels-p6"}}))
    ] else [] end)}}
elif ($q | test("ContinueConnection")) and .variables.id == "p6" and .variables.after == "labels-p6" then
    {data: {project: {id: "p6", labels: label_page([project_label("Standing"; "team-KEN")])}}}
elif ($q | test("teams\\(filter:")) then
    {data: {teams: page([{id: "team-KEN", key: "KEN", name: "Kendex"}])}}
elif ($q | test("SessionCycles")) then {data: {cycles: page([])}}
elif ($q | test("ListIssues|SessionIssues")) then {data: {issues: page([
    $rows[] | select(matches_roles($f))
    | select(
        if $f.project != null then .project != null
        elif $f.state.type.eq == "completed" and $f.updatedAt.gte == "2026-09-14T12:00:00.000Z" then .state.type == "completed"
        elif $f.parent.id != null then .parent.id as $id | $f.parent.id.in | index($id) != null
        elif $f.parent != null then .parent.id as $parent | any($rows[]; .id == $parent and matches_roles($f.parent))
        elif $f.id != null then .id as $id | $f.id.in | index($id) != null
        else ($q | test("ListIssues")) end
    )])}}
else {errors: [{message: "unexpected fixture query"}]} end)
| .data |= map_values(if has("nodes") then
    .nodes |= map(select(.archivedAt == null or $archived) | del(.archivedAt, .trashed)) else . end)' <<<"$payload"
printf '___HTTP_CODE___200'
STUB
chmod +x "$TMP_ROOT/bin/curl"

rc=0
: >"$TMP_ROOT/calls"
out=$(cd -- "$TMP_ROOT" && env -i PATH="$TMP_ROOT/bin:$PATH" HOME="$TMP_ROOT" LINEAR_API_KEY_OVERRIDE=test-key \
    CALLS="$TMP_ROOT/calls" "$BASH" .agents/skills/linear/scripts/linear.sh session-status --research-days 14 \
    2>"$TMP_ROOT/err") || rc=$?
assert_eq "session-status succeeds" "$rc" 0
assert_jq "the research read asks for completed research updated since the cut" "$(jq -cs . "$TMP_ROOT/calls")" \
    'map(.filter | select(.labels != null)) == [{labels: {name: {eq: "research"}}, state: {type: {eq: "completed"}},
        updatedAt: {gte: "2026-09-14T12:00:00.000Z"}}]'
assert_eq "the research cut lies --research-days days back" \
    "$(jq -rs 'map(.filter | select(.labels != null) | .updatedAt.gte) | join(",")' "$TMP_ROOT/calls")" \
    2026-09-14T12:00:00.000Z
assert_jq "a research issue the research read returns is counted" "$out" '.research.count == 1'
assert_jq "an archived or trashed project issue reaches no section" "$out" '[.issues.actionable[].id] == ["KEN-1"]'
assert_jq "a trashed pending child is left out of pr_blockers" "$out" '[.pr_blockers[].id] == ["KEN-5"]'

assert_jq "Verifying is absent from development blocker items" "$out" '[.pr_blockers[].id] | index("KEN-8") == null'
assert_jq "Verifying is absent from development blocker child work" "$out" '[.pr_blockers[].children[].id] | index("KEN-9") == null'

cat >"$TMP_ROOT/kendex.settings.toml" <<'TOML'
[env]
LINEAR_TEAM = "KEN"
LINEAR_STATE_TODO = "Ready, queued"
LINEAR_STATE_REVIEW = "Peer check"
LINEAR_STATE_VERIFYING = "Post-release check"
LINEAR_LABEL_RESEARCH = "Discovery"
LINEAR_LABEL_PERPETUAL = "Standing"
TOML

: >"$TMP_ROOT/calls"
rc=0
out=$(cd -- "$TMP_ROOT" && env -i PATH="$TMP_ROOT/bin:$PATH" HOME="$TMP_ROOT" LINEAR_API_KEY_OVERRIDE=test-key \
    CALLS="$TMP_ROOT/calls" RENAMED_FIXTURE=1 "$BASH" .agents/skills/linear/scripts/linear.sh session-status --research-days 14 \
    2>"$TMP_ROOT/err") || rc=$?
assert_eq "session-status with renamed roles succeeds" "$rc" 0
assert_jq "the live filters apply role names on opposite sides of the team boundary" "$(jq -cs . "$TMP_ROOT/calls")" '
    any(.[]; .filter.project and .filter.or == [
        {state: {name: {in: ["Backlog", "Ready, queued", "In Progress", "Peer check"]}, type: {in: ["backlog", "started", "unstarted"]}}, team: {id: {eq: "team-KEN"}}},
        {state: {name: {in: ["Backlog", "Todo", "In Progress", "In Review"]}, type: {in: ["backlog", "started", "unstarted"]}}, team: {id: {neq: "team-KEN"}}}]) and
    any(.[]; .filter.state.type.eq == "completed" and .filter.or == [
        {labels: {name: {eq: "Discovery"}}, team: {id: {eq: "team-KEN"}}},
        {labels: {name: {eq: "research"}}, team: {id: {neq: "team-KEN"}}}]) and
    any(.[]; .filter.parent.or == [
        {state: {name: {eq: "Peer check"}, type: {eq: "started"}}, team: {id: {eq: "team-KEN"}}},
        {state: {name: {eq: "In Review"}, type: {eq: "started"}}, team: {id: {neq: "team-KEN"}}}])'
assert_jq "renamed roles require matching state types in each team" "$out" '
    [.issues.actionable[].id] == ["KEN-1", "OPS-1"] and .research.count == 2 and
    [.pr_blockers[].id] == ["KEN-10", "KEN-11", "KEN-5", "OPS-6"] and
    [.pr_blockers[].children[].id] == ["KEN-12", "OPS-7"]'
assert_jq "project labels use their own team even on another page" "$out" '
    [.projects[] | select(.perpetual) | .id] == ["p1", "p2", "p4", "p6"]'

roles=$(cd -- "$TMP_ROOT" && env -i PATH="$TMP_ROOT/bin:$PATH" HOME="$TMP_ROOT" \
    "$BASH" .agents/skills/linear/scripts/linear.sh workflow-roles)
assert_jq "workflow-roles reports the configured names without tracker credentials" "$roles" '
    .states.todo == "Ready, queued" and .states.review == "Peer check" and
    .labels.research == "Discovery" and .labels.perpetual == "Standing"'

mapped_todo=$(jq -r '.states.todo' <<<"$roles")
while IFS='|' read -r flag name filter ids; do
    : >"$TMP_ROOT/calls"
    out=$(cd -- "$TMP_ROOT" && env -i PATH="$TMP_ROOT/bin:$PATH" HOME="$TMP_ROOT" LINEAR_API_KEY_OVERRIDE=test-key \
        CALLS="$TMP_ROOT/calls" RENAMED_FIXTURE=1 "$BASH" .agents/skills/linear/scripts/linear.sh \
        issues list "$flag" "$name" --format=ids)
    assert_jq "$flag sends the expected GraphQL filter" "$(jq -cs '.[].filter.state.name' "$TMP_ROOT/calls")" ". == $filter"
    assert_eq "$flag returns the matching issues" "$(paste -sd, <<<"$out")" "$ids"
done <<ROWS
--state-exact|$mapped_todo|{"eq":"Ready, queued"}|KEN-1,KEN-5,KEN-13,OPS-2
--state|Todo, In Review|{"in":["Todo","In Review"]}|OPS-1,OPS-5,OPS-6,OPS-10
ROWS

help=$(cd -- "$TMP_ROOT" && env -i PATH="$TMP_ROOT/bin:$PATH" HOME="$TMP_ROOT" \
    "$BASH" .agents/skills/linear/scripts/linear.sh workflow-roles --help)
assert_ne "workflow-roles help is available without credentials" "$help" ""

roles_without_team=$(cd -- "$TMP_ROOT" && env -i PATH="$TMP_ROOT/bin:$PATH" HOME="$TMP_ROOT" LINEAR_TEAM= \
    "$BASH" .agents/skills/linear/scripts/linear.sh workflow-roles)
assert_jq "workflow-roles reports the provider defaults without a configured team" "$roles_without_team" '
    .states.todo == "Todo" and .states.review == "In Review" and
    .labels.research == "research" and .labels.perpetual == "perpetual"'
