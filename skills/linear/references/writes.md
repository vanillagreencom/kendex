# Issue writes

Read when attaching a file, recording a relation, setting an option on an issue write, or checking completion before merge.

## Attachments

`issues create`, `issues update`, `comments create`, and `comments update` take repeatable `--attach PATH`.

- Images embed as markdown appended to the description or body being written.
- An `issues update` without `--description` appends the image to the stored description.
- A `comments update` appends the new links to its replacement body. Pass any existing links to keep in that body.
- Other files become issue attachments or comment links.

Issue results report `attachments_requested` and ordered `{url, repo_path}` receipts in `attachments` after all bindings succeed.

- Creates and field updates need default JSON for receipts.
- A successful `--format=ids` create prints only the ID.

A failed `issues create` or `issues update` upload or binding exits nonzero with JSON naming what to resume. `issues --help` gives the resume route. A failed upload writes no issue fields. A failed comment upload exits nonzero with its stderr cause before the comment mutation.

## Blocked Label vs Issue Relations

For a cross-team relation:

1. Select a minted app token through `LINEAR_APP_TOKEN` ([credential selection](authentication.md)).
2. Confirm `credential: "app-token"` with `auth-check`.
3. Check that the actor can access both teams.

For a blocker tracked in Linear, `issues block --by ITEM` requires the blocking relation and attempts to post a comment. The command can succeed if the comment fails. For an external blocker such as a vendor or license, use the blocked label for the issue’s team and leave a comment. [Workflow roles](../SKILL.md#workflow-roles) explains how to select the name. `issues unblock` removes the issue team’s blocked role.

- Under the default `LINEAR_BLOCKING_POLICY=planning`, blocking relations may connect issues with the same direct parent, two top-level issues, or a blocked leaf to an issue outside its ancestors.
- Set `LINEAR_BLOCKING_POLICY=ancestry` to allow cross-parent dependencies, including when the blocked issue has children.
- An ancestor/descendant pair is refused at any depth. Use `--related` for traceability.
- The two issues need not share a project.

A blocking relation whose blocker has the Linear state type `completed` or `canceled` records a satisfied dependency.

- Keep the relation for provenance. Audit valid relations as gates cleared for scheduling.
- `issues remove-relation` refuses to delete this history with `linear: refused=completed-blocker`.
- The structural repair `--peer-rule-violation` can delete this history only when the selected blocking policy finds a violation.

Normalized issue lists, gets and their `children` rows, bulk gets, relation reads, and session status keep each blocking relation in `blocked_by`. They omit blockers with the `completed` or `canceled` state type from `blocked_by_open`.

Safe and compact issue gets and lists, safe child rows, and the `owed` selection carry `blocked_by_launch`. The verifying role comes from the blocker’s team. A blocker in that role drops out of this field unless it is a projected owner ask.

## Owner ask issues

Set `LINEAR_OWNER_ASK_TEAM` and `LINEAR_OWNER_ASK_PROJECT` in the origin's settings to show mailbox asks as Linear issues. The project must accept issues for that team. `ORCH_OWNER_EMAIL`, with `KENDEX_USER_EMAIL` as fallback, selects the assignee independently of the team and project. The destination team's default open state, or its first unstarted state, is the initial state. Completion uses its only completed state or its completed state named Done.

The mailbox owns the ask and records its reserved issue ID before calling `linear.sh owner-ask project`. The adapter reads back the issue, its owner and its native blockers by UUID. The waiting issue keeps its assignee. Repo workers using `issues activate` skip owner ask issues. A confirmed ask issue stays a blocker through its open states. A confirmed conversation URL appears as an issue attachment. The same URL can be added after issue creation when its thread is confirmed.

Call `linear.sh owner-ask --help` for adapter operations. For an outstanding legacy reply alias, compute its comment ID offline with `comments owner-questions --id ASK`, then read the comment and replies with `comments bulk-list` and the issue identifiers. Safe output gives `bot_actor_id` as the automation actor’s ID or explicit null for a human comment. A missing field leaves provenance unconfirmed. Safe output marks `owner_ask_outcome: true` after matching the comment’s immutable ID against the projection named in its body. For a resolved legacy ask, `lane-mail owner-answers` builds the `owner-ask settle-legacy` request from the ask and its recorded original comment. Without that comment, settlement stays pending. The adapter uses the origin’s Linear credential to read back the issue and thread, then confirm the ruling at its reserved reply ID.

## Option Behavior

What each option accepts: `issues --help`.

A fleet-approved mirror checklist is supplied with `issues get ID --approved-triage-file FILE` or `issues complete ID --approved-triage-file FILE`. The file comes from the fleet's verified decision. The adapter checks its Linear UUID, GitHub link and exact body digest. It replays numbered Verification comments from the bound actor, confirms new evidence before completion, and changes state without writing the synced description. The approved file is incompatible with the description replacement flags.

- Resolve literal names using the destination team’s [workflow roles](../SKILL.md#workflow-roles). Use `statuses list --team TEAM` to read its states.
- `issues activate` and post-merge verification require the Active and Verifying roles to resolve to the Linear state type `started`. Completion requires `completed` for the Done role. Supersession requires `canceled` for the Canceled role on the superseded issue's team.

A **name** selects one project on `issues create` / `update` / `bulk-update --project`, `projects list-dependencies`, `milestones --project`, and `initiatives add-project` / `remove-project`.

- Issue creation resolves the name within `LINEAR_TEAM` or `--team`.
- Updates and bulk updates resolve it within each issue's recorded team.
- A canceled project sharing the name loses to the live one. Pass a UUID to reach a canceled project.
- Name **filters** never resolve: `issues list --project` and `documents list --project` match on the name alone, so their results can mix a live project with its canceled twin.

`--labels` REPLACES the whole issue-label set:

1. Fetch the current labels.
2. Compute the final set.
3. Validate it against `labels list --max --format=safe`, which reports `is_group` so parent/group labels can be rejected.
4. Pass the complete set.

- `issues update --labels` and `issues activate --agent` resolve names live against the issue's own team and workspace labels.
- `--clear-labels` is the only way to empty the set.
- `agent:*` labels are mutually exclusive, one per issue. `issues activate` applies them with the active transition (semantics: `issues --help`).
- A "labelIds not exclusive child labels" error means two labels from one exclusive group.

`issues activate` and `--assignee`: `issues --help` § Activate Options, Workflow Actions and Create Options.

On a nonzero `bulk-update` exit, read its JSON before retrying. `partial: true` means some issues already changed, and `results` identifies which.

`issues complete`: `issues --help` § Complete Options.

## validate-completion

The pre-merge check on state plus summary comment: `issues validate-completion`. The expected-state matrix is in `issues --help` § Validate-Completion: session root vs bundle children vs `--container` parents, and the fail-closed flag pairing.
