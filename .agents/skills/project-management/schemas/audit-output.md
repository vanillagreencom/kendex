# Audit Output Schema

Returned inline by `tpm-audit.md` and written by the caller to `tmp/audit-project-YYYYMMDD-HHMMSS.json`, `tmp/audit-team-YYYYMMDD-HHMMSS.json`, `tmp/audit-issues-YYYYMMDD-HHMMSS.json`, `tmp/audit-single-YYYYMMDD-HHMMSS.json`, or `tmp/audit-project-order-YYYYMMDD-HHMMSS.json`. The fleet proposal sweep returns issue-mode output inline, and the overseer writes it under `tmp/`.

## Common Fields

```json
{
  "mode": "project|team|issue|single|project-order",
  "generated": "ISO timestamp",
  "worktree": "path",
  "tracker": {"type": "linear|github", "repository": "owner/repo"},
  "projects_analyzed": [{"id": "uuid", "name": "string", "scope": "summary"}],
  "contracts": [{"id": "[ISSUE_ID]", "target": "...", "creates": [], "consumes": [], "problem": "..."}]
}
```

- `tracker` echoes the resolved execution tracker. `repository` is github-only.
- In github mode `projects_analyzed` is empty and every project-placement field is null or omitted.

## Label Contract

- `create_fields.labels[]` is the complete set to pass to create after preflight.
- A label finding on an existing issue names its operation (`add`, `replace_category`, or explicit full replacement).
- `agent` and `agent_label` are derived fields, never sufficient for mutation.
- All labels are issue labels.
- `create_fields.reach`, `create_fields.supersession` and `create_fields.review_born` are required on every `create`, and `create_fields.symptom` on a `review_born` create at priority 2. An output missing one is invalid.
- A proposal-backed create also requires `create_fields.source`, which must agree with `review_born`.
- Where each value comes from is [tpm-audit](../workflows/tpm-audit.md) § 10 or [proposal-sweep](../workflows/proposal-sweep.md) § 2.

## PROJECT Mode

Mode `team` uses this same shape with `project: null`: its input set is the whole team rather than one project.

- A per-issue findings row carries its issue and no project.
- The project-scoped arrays name their own: `wrong_project[]` in `from`/`to`, `project_dependency_issues[]` in `from_project`/`to_project`, `project_recommendations[]` in its project fields, and `architecture_gaps[].project_placement` for a gap.
- A consumer needing a project for a per-issue finding reads it from the issue.

```json
{
  "mode": "project",
  "project": {"id": "uuid", "name": "string"},
  "summary": {"total_issues": 0, "created": 0, "closed": 0, "relations_to_add": 0, "relations_to_remove": 0,
              "priority_misalignment": 0, "agent_mismatch": 0, "label_cooccurrence": 0, "duplicates": 0,
              "obsolete": 0, "hierarchy_changes": 0, "wrong_project": 0, "combinations": 0,
              "ready_to_schedule": 0, "declined": 0, "project_needed": 0, "project_findings": 0,
              "architecture_gaps": {"critical": 0, "required": 0, "research": 0},
              "project_recommendations": {"new_projects": 0, "reopen_projects": 0}},
  "findings": {"project_dependency_issues": [], "add_relations": [], "remove_relations": [],
               "priority_misalignment": [], "agent_mismatch": [], "label_cooccurrence": [],
               "duplicates": [], "obsolete": [], "wrong_project": [], "hierarchy": [], "combine": [],
               "ready_to_schedule": [], "architecture_gaps": [], "project_recommendations": [], "declined": [],
               "project_needed": [], "project_findings": []},
  "analysis": ["markdown notes"]
}
```

| Array | Fields |
|-------|--------|
| `add_relations[]` | `from`, `rel`, `to`, `reason` |
| `remove_relations[]` | `from`, `rel`, `to`, `uuid`, `reason` |
| `priority_misalignment[]` | `id`, `title`, `current`, `should_be`, `reason` |
| `agent_mismatch[]` | `id`, `title`, `current`, `should_be`, `reason`, `signals[]` |
| `label_cooccurrence[]` | `id`, `title`, `present`, `missing`, `reason` |
| `duplicates[]` | `keep`, `remove`, `reason` |
| `obsolete[]` | `issue`, `reason`, `confidence`, `evidence` = `{completed_by[], files_verified[], deliverables_checked[]}` or `{decision_eliminated: true, decision_ref, eliminated_pattern}` or `{below_bar: true, test, who_hits_it}` |
| `wrong_project[]` | `issue`, `title`, `from`, `to`, `to_id`, `reason` |
| `hierarchy[]` | `action` (`make_parent`\|`make_child`\|`bundle`\|`update_parent_desc`\|`close_parent`), `issue`\|`issues[]`, `parent`\|`children[]`\|`new_parent_title`, `reason` |
| `combine[]` | `target`, `absorb[]`, `reason` |
| `ready_to_schedule[]` | `id`, `title`, `cleared_blockers[]`, `reason` |
| `declined[]` | `title`, `reason` |
| `project_dependency_issues[]` | `from_project`, `to_project`, `current_relation`, `should_be`, `reason` |
| `project_needed[]` | `issue`\|`index`, `title`, `name`, `kind`, `initiative`, `admits`, `ends_when`, `reason` |
| `project_findings[]` | A `projects audit` finding, as that command prints it |

- `agent_mismatch[]` implies `replace_category: agent`.
- `label_cooccurrence[]` implies `add`.
- `hierarchy[]`: `close_parent` names a non-terminal parent whose children are all Done or Canceled. A parent with an open child never takes it.
- `declined[]`: `reason` is one line naming the creation-bar test it failed.
- `project_needed[]` names the project an item needs when [project-map.md § Routing](../references/project-map.md#routing) routes it to `project_needed`. `ends_when` is null for a standing project.
- `project_findings[]` holds each finding that maps to no other array ([project-map.md § Audit](../references/project-map.md#audit)).

`wrong_project[].to` is a project from `projects audit`'s `projects[]` and `to_id` its id; a `from` of null is an item with no project.

**`ready_to_schedule[]`** is a scheduling signal only — an active issue whose blockers are all Done or Cancelled.

**`analysis[]`** holds non-actionable observations only; anything actionable must use a structured field.

**`architecture_gaps[]`**:

```json
{
  "component": "string",
  "category": "critical|required|research",
  "reasoning": "2-4 sentences",
  "architecture_ref": "file:lines",
  "module_path": "path",
  "implementation_status": "missing|stubbed|partial",
  "evidence": {"struct_exists": false, "functions_stubbed": [], "todos_found": []},
  "blocked_issues": ["[ISSUE_ID]"],
  "project_placement": {"target_project": "string", "target_project_id": "uuid|null", "rationale": "string", "requires_reopen": false},
  "recommended_issue": {"title": "...", "priority": "1-4", "estimate": "1-5", "blocks": [], "labels": ["agent:[TYPE]", "[DOMAIN_LABEL]"]}
}
```

`recommended_issue.labels[]` is the full issue-label set, not just an agent label.

**`project_recommendations[]`** holds one of:

- `create_project` with `name`, `description`, `rationale`, `gaps_to_include[]`, `suggested_state`, `priority`, `initiative{}`, `dependencies{}`.
- `reopen_project` with `project`, `project_id`, `current_state`, `target_state`, `rationale`, `gaps_requiring_reopen[]`.

## ISSUE Mode

Mode `single` uses this shape ([tpm-audit](../workflows/tpm-audit.md) § 14). A proposed filing returns exactly one `issues[]` row.

A Triage batch returns `source: "triage"` and accounts for every input index and identifier exactly once:

- `issues[]` has one row per input still in Triage. It can be empty when all inputs have departed.
- `departed[]` lists `{index, identifier, state}` for inputs verified outside Triage.
- An unread input refuses the whole analysis.

- A `create` populates `supersedes[]` with the filing's confirmed entries.
- An identifier absent from the open-titles read is reported as not touched in `reason` and omitted from that array.

```json
{
  "mode": "issue",
  "approved_at_plan_gate": false,
  "proposal_sources": [{"index": 1, "tracker": "linear|github", "repository": "owner/repo|null", "issue": "PROJ-123|issue-123", "comment_id": "id", "comment_url": "url|null", "comment_author": "login", "source": "review", "source_repository": "owner/repo", "source_pr": "owner/repo#123", "source_commit": null}],
  "summary": {"total_input": 0, "create": 0, "valid": 0, "skip": 0, "expand": 0, "update": 0,
              "supersede": 0, "superseded": 0, "combine": 0, "cancel": 0},
  "issues": [
    {
      "index": 1,
      "identifier": "[ISSUE_ID] or null",
      "title": "Issue title",
      "action": "valid|create|skip|expand|update|supersede|combine|cancel",
      "reapprove": false,
      "target": "[OTHER_ISSUE_ID] or null",
      "project": {"current": "Name or null", "recommended": "Name", "recommended_id": "uuid"},
      "contract": {"target": "...", "creates": [], "consumes": [], "problem": "..."},
      "add_relations": {"blocks": [], "blocked_by": [], "related": []},
      "remove_relations": [{"rel": "...", "target": "[ISSUE_ID]", "uuid": "...", "reason": "..."}],
      "priority_misalignment": {"current": 3, "should_be": 1, "reason": "..."},
      "agent_mismatch": {"current": "...", "should_be": "...", "signals": [], "reason": "..."},
      "label_cooccurrence": {"present": "[signals]", "missing": "design", "reason": "..."},
      "label_updates": [{"mode": "add", "category": "domain", "labels": ["design"], "reason": "..."}],
      "hierarchy": {"action": "none|make_child", "parent": "[ISSUE_ID]|#N|null"},
      "create_fields": {
        "source": "required for proposal-backed creates",
        "description": "Issue body summary",
        "recommendation": "* Requirements bullets",
        "reach": "the user action, run, check, or shipped producer that arrives at the defect — the producer the item's impact names, or the run that produced a structural entry",
        "supersession": "superseded [ISSUE_ID]; re-scoped [ISSUE_ID]: transferred scope, or none found; searched: [TERMS]",
        "review_born": false,
        "symptom": "review_born at priority 2 only — the run, user, or red check that already showed it",
        "regressed_by": [123],
        "location": "path or component",
        "estimate": 3,
        "priority": 2,
        "agent_label": "agent:[TYPE]",
        "labels": ["agent:[TYPE]", "[DOMAIN_LABEL]", "[WORKFLOW_LABEL]"],
        "is_bundle_parent": false,
        "source_path": "tmp/roadmaps/roadmap-feature.md"
      },
      "supersedes": [{"identifier": "[ISSUE_ID]", "title": "...", "reason": "Scope fully covered by this issue", "when": "now"}],
      "obsolete": {"evidence": {}, "confidence": 100},
      "reason": "Summary explanation"
    }
  ]
}
```

`supersedes[].when` is `now`, `partial`, or `at-completion`, with execution owned by [audit-issues § 7.2](../workflows/audit-issues.md#72-execute-approved-creations-and-cancellations).

- An entry without `when` retains the existing full-supersession behavior (`now`).
- A partial entry's `reason` names the scope transferred and the remainder to retain.

`create_fields.supersession` is the filing's supersession record, written from the comparison that admitted it ([tpm-audit](../workflows/tpm-audit.md) § 6.1 and § 14).

- It holds one entry per open item the filing supersedes, duplicates or re-scopes: the action, then the identifier, as `superseded [ISSUE_ID]`, `duplicate [ISSUE_ID]` or `re-scoped [ISSUE_ID]`.
- Entries are separated by `;`, each optionally followed by a short note without `;`.
- With no such item it is `none found; searched: [TERMS]`, naming the terms that comparison searched.
- audit-issues § 7.2 writes it as the body's `**Supersession**:` line, and `issues create` refuses a body without one.

`proposal_sources[]` is present only for [proposal-sweep](../workflows/proposal-sweep.md) output. It maps each proposal row to its authorized tracker comment, preserved author, original `Source:` value, and merged source PR or landed source commit.

- `source` must match `create_fields.source`.
- `repository` and `comment_url` are required for GitHub and null for Linear.
- Linear receives a parent reply.
- GitHub receives a new issue comment that cites `comment_url`.
- Cancellation-sweep rows have no proposal source.

`source_repository` is required for both trackers and echoes the brief's `Source repository`.

- Each entry carries exactly one non-null source reference: `source_pr` from `Source PR:` for a merged PR, or `source_commit` from `Source commit:` for a commit verified on the fetched base branch.
- The other field is null or omitted.
- The source PR or commit belongs to `source_repository`.

| Action | Meaning |
|--------|---------|
| `valid` | Correctly configured; relation corrections only |
| `create` | Create a new issue |
| `skip` | Do not create — a duplicate exists, the scope is covered, or it failed the creation bar |
| `expand` / `update` | Widen or correct an existing issue |
| `supersede` | Cancel the existing issue, create a replacement |
| `combine` | Absorb into an existing issue |
| `cancel` | Cancel — obsolete |

### Project placement for create rows

When a `create` routes to `project_needed`, set `project.recommended: null` and add a top-level `project_needed[]` row in the [PROJECT mode shape](#project-mode), keyed by its index. Audit-issues holds a new filing. An existing Triage acceptance moves to Backlog and reports the missing project.

### Triage fields

For Triage, `create` accepts the row's existing identifier and `skip` proposes a decline. A duplicate names its kept issue in `target`. Every other decline gives a reason and a null target. The wrapper sets intake authority and the effective action.

On any row the owner could keep, supply the fields in the [Label Contract](#label-contract) and apply [Project placement for create rows](#project-placement-for-create-rows). Also supply:

- `create_fields.location` holds the repository-verified Location missing from the mirror.
- `create_fields.work_brief` holds the fleet-authored outcome, Location, Expected delta, Requirements and Done-when criteria for an outside contribution.

For each Triage row, `create_fields.opening` is a Markdown string with the quoted Story and Why this matters blocks from [the issue description template](../templates/issue-description-template.md) rule 6. Return compliant blocks verbatim. Supply both replacement blocks if either fails.

### Common issue-row rules

`approved_at_plan_gate` and `reapprove` travel together (roadmap-create § 4.2, audit-issues § 6):

- The top-level flag binds the file to a same-session plan-gate approval.
- `reapprove: true` marks an entry changed since.
- A normalizer that drops one must drop both.
- Both default false/absent outside roadmap-create.

Other row rules:

- Every `skip` carries a one-line `reason` naming the duplicate, the covering issue, or the creation-bar test it failed.
- `create_fields.labels[]` is required for `create`.
- `label_updates[].final_labels[]` is required when `mode` is `replace_all`.
- A `label_cooccurrence.missing` with no `label_updates[]` entry is treated as `mode: add` for that label's category.

A `Post-merge:` box in `create_fields.description` follows [filing.md](../references/filing.md) § Done when and writes its deadline as `Deadline: +Nh`, the form both `issues create` and `issues complete` accept.

### Hierarchy Field

| `hierarchy.action` | `hierarchy.parent` | Meaning |
|--------------------|--------------------|---------|
| `none` | null | Independent issue |
| `make_child` | `[ISSUE_ID]` | Sub-issue of an existing issue |
| `make_child` | `#N` | Sub-issue of issue #N in this batch |
| `make_child` | null | Sub-issue of the input's `parent_issue` |

- A parent created or promoted this way is a container: no requirements, no pull request, and the one Done-when box of [parent-issue-template.md](../templates/parent-issue-template.md).
- A run files a parent, a `create` with `create_fields.is_bundle_parent: true`, only for the parts of one deliverable accepted as one thing ([filing.md](../references/filing.md) § Group by project or label, never by parent), never for a run's subject.
- Which creates are children, of an existing issue or of a bundle parent in the same batch, is [tpm-audit § 7.1](../workflows/tpm-audit.md#71-identify-candidates).

## PROJECT-ORDER Mode

```json
{
  "mode": "project-order",
  "generated": "ISO timestamp",
  "initiatives": [{"id": "uuid", "name": "Platform MVP"}],
  "projects_analyzed": [
    {
      "id": "uuid", "name": "string",
      "state": "backlog|planned|started|completed|paused",
      "initiative": "Platform MVP",
      "current_sort_order": -5000,
      "current_position_in_state": 3,
      "layer": 1,
      "deliverables": ["Message queue"],
      "consumes": ["Foundation types"],
      "analysis": "2-3 sentence architectural rationale"
    }
  ],
  "recommended_order": [{"position": 1, "project_id": "uuid", "name": "string", "initiative": "...", "layer": 0, "target_state": "planned", "new_sort_order": -10000}],
  "reorder": [{"project_id": "uuid", "name": "string", "current_state": "backlog", "target_state": "backlog",
               "current_position_in_state": 3, "recommended_position_in_state": 1,
               "current_sort_order": -5000, "new_sort_order": -10000, "rationale": "..."}],
  "complete_candidates": [{"id": "uuid", "name": "string", "unblocks": ["Project X"], "ends_when_evidence": "string|null"}],
  "complete_held": [{"id": "uuid", "name": "string", "ends_when": "string|null"}],
  "recommended_next": {"id": "uuid or null", "name": "string or null", "rationale": "...", "blocked_by_active": {"id": "uuid", "name": "string"} | null},
  "summary": {"projects_analyzed": 0, "reorder_needed": 0, "projects_to_complete": 0, "projects_ready": 0}
}
```

- `layer` is the architectural position: 0 foundation (no dependencies), 1 core infrastructure, 2 features, 3 integration and testing, 4 polish and release.
- `sort_order` is relative **within one state column only**. Compute positions and spacing per column.

`recommended_order[]` is diagnostic: it records the § 11 step 3 ordering in full. The caller executes `reorder[]`, `complete_candidates[]`, and `recommended_next` — never this array.

- `ends_when_evidence` states what shows a deliverable's `ends_when` holds, and is null for a project whose `kind` is null.
- `complete_candidates[]` and `complete_held[]` hold started projects with no open item left ([project-map.md § Project kinds](../references/project-map.md#project-kinds)).
- `complete_held[]` lists each such deliverable without that evidence, with its `ends_when` (null when its content states none). The caller reports it and never completes it ([project-map.md § Project kinds](../references/project-map.md#project-kinds)).

`recommended_next.blocked_by_active` is the started project that holds activation, the active project of [project-map.md § Project kinds](../references/project-map.md#project-kinds) that this run does not complete, and null when none does.

- A standing project is never in it.
- The caller activates `recommended_next` only when this field is null.
