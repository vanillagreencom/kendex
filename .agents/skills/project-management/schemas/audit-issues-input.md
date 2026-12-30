# Audit Issues Input Schema

Input file for `audit-issues --issues` and `audit-issues --single`, written by the caller at `[worktree-path]/tmp/audit-{source}-YYYYMMDD-HHMMSS.json`. A `--single` file holds one proposed item or a nonempty batch of existing Triage items and no `hierarchy_contract` ([tpm-audit](../workflows/tpm-audit.md) § 14).

```json
{
  "source": "review|pr-comments|local-review|research-complete|roadmap-create|oversee|triage",
  "parent_issue": "PROJ-456",
  "in_pr_bundle": true,
  "tracker": {"type": "linear|github", "repository": "owner/repo"},
  "worktree": "/path/to/worktree",
  "blocked_issues": ["PROJ-456"],
  "research_issue": "PROJ-123",
  "research_ref": "tmp/plans/research/PROJ-123/findings.md",
  "decision_ref": "D017",
  "hierarchy_contract": {
    "mode": "decompose-under-parent",
    "parent_issue": "PROJ-456",
    "child_indexes": [1, 2],
    "sequencing": [{"blocker": 1, "blocked": 2, "reason": "core types before consumers"}]
  },
  "items": [
    {
      "index": 1,
      "title": "Issue title",
      "location": "file.rs (`fn_name`)",
      "description": "2-3 sentences: what and why",
      "impact": "who hits this, on what real path",
      "symptom": "the run, user, or red check that already showed it",
      "regressed_by": [123],
      "recommendation": "* Bullet-list requirements, each actionable",
      "priority": 2,
      "estimate": 2,
      "labels": ["agent:[TYPE]", "[DOMAIN_LABEL]", "[WORKFLOW_LABEL]"],
      "category": "issue",
      "found_by": "agent-name",
      "origin": "suggestion|escalated|skipped|planned|discovered",
      "blocks_items": [2],
      "blocked_by_items": [],
      "blocks_issues": ["PROJ-301"],
      "blocked_by_issues": [],
      "supersedes": [{"identifier": "PROJ-240", "reason": "Replacement covers the old scope", "when": "at-completion"}]
    }
  ]
}
```

## Fields

| Field | Required | Description |
|-------|----------|-------------|
| `source` | Yes | Calling workflow name, one of the values above |
| `parent_issue` | Yes | The issue being worked on, as a hierarchy hint |
| `in_pr_bundle` | No | Whether `parent_issue` is the caller's in-PR bundle root |
| `tracker` | No | Execution tracker context — see § Tracker |
| `worktree` | Yes | Worktree path for code analysis |
| `blocked_issues` | No | Issue IDs the research unblocks |
| `research_issue` | No | The research issue itself |
| `research_ref`, `decision_ref` | No | Findings path and decision reference |
| `hierarchy_contract` | No | Binding decomposition directive — see § Hierarchy Contract |
| `items[]` | Yes | Items to audit |

- `source`: which sources are review-born, and what that sets, is [tpm-audit](../workflows/tpm-audit.md) § 10.
- `parent_issue`: null for an existing-issue batch.
- `in_pr_bundle`:
  - `true` only where the caller marks `parent_issue` its in-PR bundle root and works the `make_child` items filed under it in that issue's own PR.
  - orch review-pr § 8 on Linear is one caller, and single mode is another ([tpm-audit § 14](../workflows/tpm-audit.md#14-single-item-mode) step 5).
  - Absent is `false`.
  - What it changes is [tpm-audit § 7.1](../workflows/tpm-audit.md#71-identify-candidates).
- `research_issue`: every `create` gets a `related` relation back to it.

### Item Fields

An existing-issue entry is `{"index": 1, "identifier": "PROJ-123"}` (or `issue-N` for GitHub).

- Its index is sequential and 1-based.
- The TPM resolves the identifier through [tpm-audit § 1.4](../workflows/tpm-audit.md#14-fetch-input-issues), retaining the index and identifier in its output.
- The proposed-item fields below do not apply to that entry.
- In `--single` with `source: "triage"`, set `tracker.type: "linear"` and `parent_issue: null` and supply only existing-issue entries.

| Field | Required | Description |
|-------|----------|-------------|
| `index` | Yes | Sequential, 1-based |
| `title` | Yes | [issue-description-template.md](../templates/issue-description-template.md) rule 6 |
| `location` | Yes | File path |
| `description` | Yes | 2-3 sentences: what and why |
| `impact` | Before create | Who hits this, on what real path |
| `symptom` | P2 review items | The run, user, or red check that already showed it |
| `regressed_by` | No | Numbers of the pull requests that caused the defect |
| `recommendation` | Yes | Bullet-list requirements |
| `priority` | Yes | 1-4 |
| `estimate` | Yes | 1-5 points |
| `labels` | Before create | Full issue-label set |
| `category` | Yes | Always `issue` |
| `found_by` | Yes | Agent that identified it |
| `origin` | Yes | `suggestion`, `escalated`, `skipped`, `planned`, or `discovered` |
| `blocks_items` / `blocked_by_items` | No | Indexes of other items in this batch |
| `blocks_issues` / `blocked_by_issues` | No | Existing issue IDs |
| `supersedes` | No | Structured form of the filer's `Supersedes:` line |

- `location`: **never line numbers**. Name the function or struct.
- `description`:
  - It becomes the issue body.
  - For an owner directive, add `## Owner directive (verbatim)` and below it the template's quote line: the one sentence of the owner's text that states the ask, byte for byte, and its source ([issue-description-template.md](../templates/issue-description-template.md) `[DIRECTIVE_SOURCE]`). A GitHub filing whose full text no message holds also carries the fenced full text that note names.
  - Fence literal text containing `##` lines so they remain content, not the next heading.
- `impact`: the reviewer skill's `review-finding` field on a `category: "issue"` suggestion. On a blocker, an escalated item, or a Discovered Work bullet no artifact carries it, and the caller writes it from the finding.
- `symptom`:
  - No artifact carries it, so the caller writes it from the finding.
  - Required where a review-born source files at priority 2.
- `regressed_by`:
  - Known from a revert, a bisect or the run that showed it.
  - Renders the template's `**Regressed-by**` line.
  - Empty on a review-born item that cites its source PR: a source is not a cause.
- `recommendation`: becomes the requirements section.
- `labels`: validated against live inventory and project taxonomy before creation.
- `category`: fix items never reach the audit.
- `origin`:
  - `escalated` is an item no dev round resolved: a blocker dev could not fix, or an item outstanding at the review cycle cap.
  - `skipped` is an item dev deliberately skipped.
- `blocks_issues` / `blocked_by_issues`: confirm identifiers per [tpm-audit § 14](../workflows/tpm-audit.md#14-single-item-mode) in single mode.
- `supersedes`:
  - Entries carry `identifier`, `reason`, and `when` (`now`, `partial`, or `at-completion`).
  - `now` cancels after creation.
  - `partial` re-scopes the named item to its remainder.
  - `at-completion` records the strict description block below for the completion close, and an ordinary related link for readers.
  - Confirm identifiers per [tpm-audit § 14](../workflows/tpm-audit.md#14-single-item-mode) in single mode.
  - `Related:` prose acts on nothing.

### Completion block

The filing renders only confirmed `when: at-completion` entries into the replacement issue's description, with this exact heading and one line per entry:

```markdown
**Supersedes**:

- PROJ-240 (at-completion): Replacement covers the old scope
```

`issues complete` reads this block from its existing description read.

- An exact entry names an issue identifier and a nonblank one-line reason.
- On Done, it reads each open named item's pending children before commenting and cancelling it.
- Open children require an explicit disposition: the command reports their identifiers and leaves the parent uncancelled.
- Required-effect failures stay nonzero after the replacement reaches Done, preserving the transition result and a structured retry without summary flags.
- Repeating completion on that Done replacement resumes the same effects.
- A malformed line is reported and skipped.
- Neither `Related:` prose nor an ordinary related relation grants cancellation authority.

## Tracker

`tracker` fixes the execution tracker for the whole audit. A caller that already resolved one must set it.

| Field | Required | Description |
|-------|----------|-------------|
| `type` | Yes when the block is present | `linear` or `github` |
| `repository` | github only | `owner/repo` |

- An existing-issue batch must set `tracker` explicitly. It has no parent hint.
- Without the block for proposed items, audit-issues infers the tracker from `parent_issue`: an `issue-N` form ID means `github` (repository resolved with `gh repo view` in the worktree), otherwise `linear`.
- GitHub mode must not require Linear reads, session status, project inventory, or Linear mutation commands.

## Hierarchy Contract

`hierarchy_contract` is a **binding directive, not a hint**: placement for the covered items is fixed by the producer and the TPM's duplicate and hierarchy inference is bypassed for them. `parent_issue` and `blocked_issues` alone are hints.

| Field | Required | Description |
|-------|----------|-------------|
| `mode` | Yes | Only `"decompose-under-parent"` is defined |
| `parent_issue` | Yes | The blocked implementation issue that becomes the coordination-only parent |
| `child_indexes` | Yes | The `items[].index` values covered — one per domain sub-issue |
| `sequencing` | No | `{blocker, blocked, reason}` between covered items, by index |

- `parent_issue` is never a research issue.
- Items `child_indexes` does not list (`origin: "discovered"` refactors) are audited normally.
- `sequencing` is emitted as `blocks` relations between the created children.

In `decompose-under-parent` mode, `parent_issue` is the blocked implementation issue (also listed in `blocked_issues`), converted into the coordination-only parent of the new domain children. For every item in `child_indexes`:

- MUST be created as a sub-issue of `hierarchy_contract.parent_issue`, in the parent's project: `action: "create"` with `hierarchy: {"action": "make_child", "parent": [hierarchy_contract.parent_issue]}`.
- MUST NOT be resolved to `skip`, `update`, `expand`, or `combine` by duplicate or overlap analysis.
- `parent_issue` is coordination-only.

What the analysis must do to satisfy these: [tpm-audit.md](../workflows/tpm-audit.md) § 7.0.

## Building from Review Findings

Set top-level `tracker` from the caller's resolved tracker (plus `repository` for GitHub).

**Suggestions** (`category=issue`):

- Write `title` under [issue-description-template.md](../templates/issue-description-template.md) rule 6, not from the finding's title.
- Map field for field: `location`, `description`, `recommendation`, `priority`, `estimate`, and `labels` when provided.
- Labels not provided are completed through the taxonomy before create.
- `found_by` is the reporting agent.
- `origin` is `"suggestion"`.

**Escalated and skipped items** from the orchestrator's workflow state use the same mapping, with the entry's `outcome` field deciding the origin:

| `outcome` | `origin` |
|---|---|
| `"blocked"` | `"escalated"` |
| absent | `"escalated"` |
| `"skipped"` | `"skipped"` |

**Discovered work** from dev completion summaries:

- Map the bullet text to `description`, and write `title` under the same rule.
- Map `estimate: N` to `estimate` (default 2).
- Infer `priority` from the type (bug 2, tech-debt 3, enhancement 4).
- Infer `labels` from the taxonomy and source context.
- Set `origin: "discovered"`.

**Drop handoff markers first.** A Discovered Work bullet matching `^-\s+(handoff_to_submit_pr|handoff_to_merge_pr|current_workflow_action):\s` belongs to a later step of the current PR workflow; never map one into an item.

Every item still faces the creation bar in `tpm-audit.md` § 10.1.
