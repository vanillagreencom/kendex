#!/bin/bash
# Linear GraphQL API - Issue Operations
# Usage: issues.sh <action> [options]

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Help is answered before the libraries load: common.sh loads the repo's
# settings and .env.local and resolves API auth, and help needs neither.
show_help() {
    cat <<'EOF'
Issue Operations

Usage: issues.sh <action> [options]

Actions:
  list           List issues with filters
  get            Get an issue with its children to three levels and pending_count
  bulk-get       Get several issues with full relations, by identifier or UUID
  description-history  Read an issue's description and its complete edit history
  bulk-update    Update multiple issues with the same changes
  create         Create a new issue
  update         Update an existing issue
  archive        Archive an issue (soft delete, restorable via UI)
  trash          Move issue to trash (recoverable for 30 days)
  delete         Alias for trash
  list-relations List issue relations (blocking/blocked-by)
  add-relation   Create a relation between issues
  remove-relation Delete an issue relation

Workflow Actions (composite operations for dev):
  activate       Claim issue in its Active role (--agent applies agent:<name> label).
                 With KENDEX_USER_EMAIL set, an issue nobody is assigned is
                 assigned to that person in the same mutation. One keyed
                 stderr line and the JSON "assignee" field say what happened:
                 assignee-set assignee=<name> (set), assignee-kept
                 assignee=<name> (kept; an existing assignee is never
                 replaced), assignee-skipped cause=unset or
                 assignee-skipped cause=unknown-email email=<email> (skipped)
  block          Block issue: require a relation, attempt to post a comment
  unblock        Unblock issue: remove label + comment
  complete       Complete issue: optional summary, then Done or post-merge Verifying
                 (--done-when-met ticks verified boxes in the description
                 or in the fleet's Triage contract comment)
  validate-completion  Pre-merge check: state + summary comment
                 (--include-children-of <ID> for bundles; --container when the
                 target is a container parent closing after its children)

Default bound issue policy: with LINEAR_TEAM set, update, bulk-update, activate, block,
unblock, complete, archive and trash|delete refuse an issue of another team
before any write, with
`linear: refused=cross-team action=<verb> issue=<ID> team=<KEY>
own-team=<KEY> route=peer-mail`. Reads and relations, like comments, reach
every team. With LINEAR_TEAM unset they run and print
`linear: cross-team-guard=inactive action=<verb> cause=no-team`.

Output Formats (list; get and bulk-get take the formats their sections name):
  --format=safe         Flat, null-safe array (DEFAULT)
  --format=compact      Minimal fields for workflow routing (no description/url/timestamps)
  --format=ids          Newline-separated identifiers only
  --format=table        Human-readable table
  --format=raw          Original GraphQL structure

List Options:
  --label <name>        Filter by label (e.g., "backend"); repeat to require
                        every named label
  --labels <a,b,c>      Comma-separated labels, every one required (ANDs with
                        --label)
  --state <name>        Filter by one state name or a comma-separated list
  --state-exact <name>  Filter by one literal name, including commas
  --project <name>      Filter by project name
  --project-id <uuid>   Filter by project ID
  --team <ref>          Filter by team key or name (no default; omit = all teams)
  --assignee <name|me|email>  Filter by assignee; addresses match exactly, ignoring case
  --updated-since <Nd>  Filter by updated date (e.g., "7d")
  --created-since <Nd|UTC>  Filter by created date; UTC is YYYY-MM-DDTHH:MM:SSZ
  --completed-since <Nd|UTC>  Filter by the time the issue entered a completed
                        status, in the --created-since form
  --canceled-since <Nd|UTC>  Filter by the time the issue entered a canceled or
                        duplicate status, in the --created-since form
  --select <name>      full (default), triage (identity, creation, completion
                        and cancellation times), or owed
                        (priority, state, labels, blockers, verification and
                        container facts).
                        triage and owed use safe output and pages of 250.
  --limit <n>           Max results (default: 75); a larger value spans pages,
                        and a read that leaves rows unread says so on stderr
  --max                 Fetch every page; a chain left open at the page cap
                        or failed partway refuses with no output
  --search <terms>      Filter by title/description substring, server-side and
                        case-insensitive; pipe-separated terms are OR'd.
  --all-projects        Every project in one read (no project filter; each
                        row carries its project name). Not with --project
  --no-project          Only issues with no project. Not with --project or
                        --all-projects
  --include-archived    Include archived issues
  --with-relations      Include blocking info (use --format=raw for analyzed output)
  --inventory <file>    Answer from one audit pass's team inventory: read FILE
                        when it exists, else read the team's every issue in
                        every state to its last page into FILE. Needs --team
                        and --max; takes only --state/--state-exact, --all-projects, --select
                        full and --format beside them, and refuses any other
                        option before a read. A FILE that is unreadable,
                        malformed, another team's or read with other fields
                        refuses inventory-unread and lists nothing.
                        Supply the team UUID for offline replay. A team key
                        or name resolves through Linear. With custom roles,
                        also supply LINEAR_TEAM as a UUID or use that same
                        team reference in --team.

Get:
  issues.sh get <id>    Get by UUID or identifier (PROJ-42)
  --format <fmt>        safe (default) | compact | raw

Bulk Get:
  issues.sh bulk-get <id1> <id2> ...   Get multiple issues with relations
  issues.sh bulk-get --stdin           Read identifiers from stdin (one per line)
  --format <fmt>                      safe (default) | compact | ids | raw
                                      raw includes refs from the normalized
                                      inputs to their current identifiers

Bulk Update:
  issues.sh bulk-update <id1> <id2> ... [update-options]
  issues.sh bulk-update --stdin [update-options]
  (Shared update options apply to all issues; --attach-uploaded, --delegate,
  --clear-delegate, --clear-assignee, --description-file and --format are
  update-only)

Create Options:
  --title <text>        Issue title (required)
  --team <ref>          Team key or name (default: $LINEAR_TEAM; required when unset);
                        another team than $LINEAR_TEAM is refused
  --description <text>  Issue description
  --description-file <path>  Read description from file (preferred for markdown)
  --label(s) <a,b,c>    Comma-separated label names
  --project <name|uuid> Project (name or UUID, auto-resolved)
  --state <name>        Initial state by name (default: the team's backlog state)
  --priority <0-4>      Priority: 0=None, 1=Urgent, 2=High, 3=Normal, 4=Low
  --estimate <1-5>      Effort estimate (points)
  --assignee <name|me|email|id>  Assignee: a name matches as a substring, an
                        address (anything with @) matches a user's whole
                        email, case-insensitively, and a user id is looked
                        up as given; a miss refuses. An app user is refused
                        (ASSIGNEE_IS_APP) unless it is the API key's own user:
                        an agent goes in --delegate
  --delegate <name|me|email|id>  The agent working the issue, Linear's
                        delegate, matched as --assignee is; the assignee stays
                        the accountable person. Refused before any write: a
                        person (DELEGATE_NOT_APP) and an app whose install
                        lacks app:assignable (DELEGATE_NOT_ASSIGNABLE)
  --parent <id>         Parent issue ID (creates sub-issue)
  --milestone <name|uuid> Project milestone (a name needs --project; a UUID does not)
  --cycle <id>          Cycle (sprint) ID
  --attach <path>       Upload a file to Linear and attach it (repeatable).
                        Images (png/jpg/jpeg/gif/webp/svg) embed into the
                        description as ![name](assetUrl); other files become
                        Linear attachments (attachmentCreate) on the created
                        issue. Composes with --description/--description-file.
                        Missing/unreadable paths refuse before any API call;
                        an attachment failure after the create reports the
                        created identifier and exits non-zero. The JSON
                        response carries attachments_requested whenever
                        records were requested; attachments lists them as
                        {url, repo_path} only when every attachmentCreate
                        succeeded, and stays empty on a partial failure.
  --format=ids          Print ONLY the created issue identifier (for capture;
                        default output is the full JSON create response)
  --no-agent-label      Permit a deliberate bare create (e.g. intake
                        mirroring) in a project that declares its agent-label
                        taxonomy. When LINEAR_AGENT_LABELS is set in
                        kendex.settings.toml [env], create refuses without an
                        agent:* label from that set: an unlabeled issue is
                        invisible to agent routing. Route normal issue
                        creation as linear SKILL.md § Issue Creation Routing
                        sets out.

  --review-born         This create came from a review finding, which is what
                        subjects it to the `Symptom:` half of the bar below.

  Reach guard: unless LINEAR_REQUIRE_REACH is set empty in kendex.settings.toml
  [env], create refuses a description with no `Reached by:` line, and a
  `--review-born --priority 2` one with no `Symptom:`; a placeholder or null
  token (TBD, n/a, none, -) counts as no line. Rule: project-management
  references/filing.md, § Name what reaches it.
  It also refuses a description with no `Supersession:` record: each matched
  open item as `superseded`, `duplicate` or `re-scoped` with its identifier,
  entries separated by `;`, or `none found; searched: <terms>`. Template:
  project-management templates/issue-description-template.md.
  Under the same key, create, update --description/--description-file,
  and bulk-update --description refuse a checkbox outside "## Done when",
  naming its line and text, and a Post-merge Done-when box whose
  release trigger names no repository or whose Deadline is invalid. They
  also refuse when the body does not open with nonempty quoted blocks starting
  with `> **Story:**` then `> **Why this matters:**`, after any optional owner
  action line (`**Name, what you do:** ...`), with an unquoted blank line
  between the blocks and before the first heading, if any. A header line over
  500 characters prints one `linear: advisory=issue-header-length line=N
  length=N` line on stderr, and the write proceeds. An opening with a code span,
  file path, flag, file name, snake_case or camelCase word refuses with
  `issue-opening-code` and the affected line. Write the sentence in everyday
  words for a non-engineer. Remove code formatting from ordinary words and
  replace code-shaped words with plain descriptions. A Slack message ts, mailbox
  id or UTC time stamp in the opening
  still prints an `issue-opening-detail` advisory. These checks read only the
  opening.
  Unfilled placeholders count as empty. Authors and reviewers
  judge the prose. Update judges the body after it reads the issue: a body
  equal to the stored one apart from a leading owner action line is checked
  for code in its quoted opening and for the action line's length.

  Label taxonomy: where the repository declares one (project-management
  references/labels.md, plus LINEAR_AGENT_LABELS), create, update --labels,
  bulk-update --labels and activate refuse a label it does not declare,
  naming the label and the taxonomy file. The taxonomy check does not refuse
  an undeclared label the issue already carries. Create also refuses a
  declared label Linear does not have, where with no taxonomy it skips that
  label with a warning.

  Project: --project takes a project UUID as given, or a name, which resolves
  to the one project of that name in the issue's team that takes issues
  (every state but completed and canceled); a name matching none or several
  refuses. No write checks the project's Admits line: placement is the
  filing rule in project-management references/project-map.md § Routing,
  and `projects audit` reports an item a project does not admit.

Update Options:
  --state <name>        New state. Update and bulk-update refuse completed-type
                        states with open Done-when boxes or checked boxes that
                        lack a nonblank Evidence: line indented directly below.
                        Refusals list the boxes with fix=issues complete.
  --label(s) <a,b,c>    Replace the whole label set (comma-separated).
                        Read current labels, apply the intended change, then
                        pass the full final set.
  --title <text>        New title
  --description <text>  New description. Empty text clears it with
                        LINEAR_REQUIRE_REACH empty; otherwise the opening
                        and stored-body owner-action rules above apply.
  --description-file <path>  Read new description from file (preferred for markdown)
  --synced-description  Allow update/bulk-update/complete to write a description
                        shared with a GitHub issue by Linear sync, including
                        image appends and completion checklist/evidence edits.
                        Otherwise refused before any upload or write.
  --project <name|uuid> Move to project (name or UUID, auto-resolved)
  --priority <0-4>      Priority: 0=None, 1=Urgent, 2=High, 3=Normal, 4=Low
  --estimate <0-5>      Effort estimate (points); 0 clears the estimate (unset)
  --clear-estimate      Clear the estimate (unset; e.g. coordination parents = no estimate)
  --assignee <name|me|email|id>  Change assignee (matched and judged as on create)
  --clear-assignee     Remove the assignee
  --delegate <name|me|email|id>  Change the delegate (judged as on create)
  --clear-delegate     Remove the delegate
  --parent <id>         Set parent issue (convert to sub-issue)
  --remove-parent       Remove parent (convert to top-level issue)
  --milestone <name|uuid> Set project milestone (a name resolves in --project,
                        else the issue's own project)
  --cycle <id>          Set cycle (sprint) ID
  --clear-cycle         Remove cycle assignment
  --attach <path>       Upload a file to Linear and attach it (repeatable).
                        Images embed as ![name](assetUrl) appended to the
                        description being written (with no --description on
                        this update, appended to the existing description);
                        other files become Linear attachments. --attach alone
                        is a valid update. Partial failures after the update
                        report the identifier and exit non-zero. An
                        attach-only update answers with the same
                        attachments_requested and attachments fields as
                        issues create.
  --attach-uploaded <file>  Bind retained non-image {url, repo_path} pairs from
                        a nonempty JSON array. No original files are required
                        and these records perform no fileUpload or PUT.
                        The entire file is captured before any API call;
                        URLs require https://uploads.linear.app/ and a
                        nonempty path, without query/fragment or private
                        uploadUrl/headers. Queue delimiters are refused.
                        Given at most once; may combine with --attach for
                        remaining uploads.
  --sort-order <float>  Manual sort position (lower = higher; parent/standalone only)
  --post-merge-at <UTC> The merged PR's mergedAt (YYYY-MM-DDTHH:MM:SSZ), as on
                        complete; bulk-update applies it to every named issue.
                        Each open merge-triggered Deadline: +Nh in the new
                        description, or in the stored one when this update
                        writes none, is written as its end time, as complete
                        writes it, and the native due date counts from that
                        end. Writing the stored body is a description write.
                        Required when an update sets or keeps Verifying with
                        an open merge-relative deadline.
  --format <fmt>        Output format for the updated issue: safe | compact | ids |
                        raw. When omitted, emits the mutation summary
                        ({success, identifier, url, data}) as before. An
                        attach-only update runs no issueUpdate and ignores
                        this flag: it answers with its own object, which has
                        the attachment fields and no data key.

Attachment failures on create/update:
  A failed upload returns success:false, pending_attachments (completed
  non-image {url, repo_path} pairs), failed_path and remaining_files: images
  uploaded but not yet embedded, then the failed and unattempted suffix, in
  request order. partial is true when pending records or such images exist.
  A failed upload sends no issueCreate or issueUpdate: create makes no issue
  and update writes none of its field changes.
  Failed attachmentCreate returns the attempted non-image set as retryable
  pending_attachments, with partial:true and empty confirmed attachments.
  Both failures retain their nonzero status and safe stderr cause, and return
  JSON even with --format.
  Resume a failed upload with issues update ID, repeating the original update
  options, --attach for each of remaining_files, and --attach-uploaded FILE
  holding .pending_attachments only when that array is nonempty (an empty
  array is refused). After a failed create upload, first create the issue
  with its original options and no --attach, then resume on its ID. Resume a
  failed attachmentCreate with issues update ID --attach-uploaded FILE holding
  its .pending_attachments; same issue/URL pairs may be retried.
  Caller-retained pairs establish no upload provenance. This does not recover
  failed issueCreate/issueUpdate mutations or historical URLs absent from
  retained output.

Relation Options (add-relation):
  --blocks <id>         This issue blocks another
  --blocked-by <id>     This issue is blocked by another
  --related <id>        Mark as related
  --duplicate <id>      Mark as duplicate
  --peer-rule-violation remove-relation: allow structural repair of a relation
                        that violates the selected blocking policy

Activate Options:
  --format <fmt>       Output format: ids (identifier only); default is JSON.
  --agent <name>        Apply the exclusive agent:<name> issue label together
                        with the transition to the team's Active role (replaces any existing
                        agent:* label, preserves other labels). Fails without
                        changing state when the label does not exist.
  The Active role must resolve to a started Linear state.

Complete Options:
  On Done, exact at-completion entries under **Supersedes**: are commented
  and canceled. Malformed entries are reported and skipped; related links
  and Related prose grant no cancellation authority.
  Pending children require disposition before cancellation. Failed required
  effects exit nonzero even after Done, preserving the transition result and
  structured supersession-incomplete retry options without summary flags.
  --retry-supersession  Retry the supersession effects of an already-Done
                        issue. Use this option alone.
  --format <fmt>        Output format: ids (identifier only); default is JSON.
  --summary <text>       Post a summary comment, then apply the checklist state
  --summary-file <path>  Read the summary from a file (preferred for markdown)
  --post-merge-at <UTC>  Use the merged PR's mergedAt (YYYY-MM-DDTHH:MM:SSZ).
                        Refuse open branch-provable boxes. Set Verifying after
                        merge when a post-merge box remains open, otherwise Done.
                        Without this option, open post-merge boxes keep the
                        current started state; any other current state refuses.
                        Each Post-merge box names reading, Where, Why after
                        merge, Trigger and Deadline on one line. A missing
                        Trigger means merge. Trigger accepts merge, a UTC time
                        at or after merge, or release OWNER/REPO TAG-GLOB.
                        Deadline is +Nh, N from 1 through 72, counted from
                        the trigger: mergedAt, the stated time, or the first
                        matching publication after merge. In a repository
                        where the item merged, that release must contain its
                        latest merge commit. A merge or time trigger also
                        takes a UTC deadline at most 72 hours after it.
                        Every completion reads the checklist, with or without
                        this option. Open branch boxes not waived, and open
                        boxes outside "## Done when", refuse. Post-merge
                        boxes follow the phase above. Ticked boxes require a
                        nonblank Evidence: line indented directly below them.
                        A reading with a comparator (<=, >=, <, >, =) before
                        a number is numeric and names its figure and unit:
                        "p95 create latency <= 300 ms". Any other reading is
                        an outcome check, its text the pass condition.
                        A box that is met is ticked with its evidence. A
                        failed or inconclusive reading is never ticked. An
                        open post-merge box keeps the item Verifying.
  --done-when-met <all|N[,N...]>
                         Tick the "## Done when" checklist boxes the caller
                         verified as met. A description tick and state share
                         one issue update. A GitHub-synced item can instead
                         use its Triage contract comment with the fleet app
                         credential or the verified Location binding's user
                         credential. The comment edit is confirmed before the
                         state update. Two checklist sources refuse. Boxes
                         are numbered from 1 in section order, checked ones included; "all"
                         ticks every box. A box not named stays unchecked. A
                         number past the section's last box refuses before
                         any write. The section runs from its "## Done when"
                         line to the next "## " heading. The call refuses
                         before any write if it recognizes no checklist box;
                         normalize the heading to "## Done when". The
                         result's "done_when_checked" counts the boxes this
                         call ticked.
  --done-when-waived <N[,N...]>
                         Retire open boxes, branch or post-merge, an
                         authorized person dropped. Each box's evidence-file
                         line names the authority and the reason. The box
                         keeps its text as "- Waived: ..." with a "Reason:"
                         line, is never ticked, and holds no state: Done
                         follows once every other box is met or retired.
  --done-when-superseded <N[,N...]>
                         Retire open post-merge boxes another item now holds.
                         Each box's evidence-file line is "N: ID CRITERION",
                         CRITERION being the box's own reading, the text
                         after "Post-merge: " up to "; Where:". The
                         replacement must be another item, live (not
                         canceled, duplicate, archived or trashed), and hold
                         CRITERION under its Done when as a box or as a
                         post-merge box's reading, or the call refuses with
                         done-when-transfer-unread. The box
                         keeps its text as "- Superseded: ..." with a
                         "Replacement:" line.
  --done-when-failed <N[,N...]>
                         Retire open post-merge boxes with recorded failures
                         and repair items. Each evidence-file line is
                         "N: REPAIR_ID REASON". The repair must be another
                         live or Done item (not canceled, duplicate, archived
                         or trashed), or the call refuses. The box keeps its
                         text as "- Failed: ..." with "Repair:" and "Reason:"
                         lines, and is never ticked.

                         A box takes one disposition. "--done-when-met all"
                         takes no retirement beside it.
                         A retired box keeps its number, so later boxes keep
                         theirs. Replaying the same retirement preserves the
                         record and rechecks a failed box's repair. Any other
                         selection of a retired box refuses with
                         done-when-retirement.
  --evidence-file <path>  Evidence for --done-when-met, one N: text line per box,
                         and the text of each retired box.
                         Writes each Evidence: line with the tick and state.
                         Also repairs evidence on selected already-ticked boxes.
  --expected-description-file <path>
                         Refuse when the description read for the checklist
                         differs from the exact file contents.
  --approved-triage-file <path>
                         Use the fleet-approved mirror checklist and its
                         attributed proof. This leaves the synced body intact.
  --record-evidence-only  Record explicitly numbered met boxes and their
                         evidence, leaving the issue state and other boxes
                         as they are. Requires an evidence-file line for
                         each selection. Use without summary, retirement,
                         or --post-merge-at options.
  Complete resolves the team's Done role to a completed state and its
  Verifying role to a started state. Supersession requires the target team's
  Canceled role to resolve to a canceled state.
  The comment is posted BEFORE the state transition; if posting fails the issue
  state is unchanged. Text lacking a "Completion Summary"/"Bundle Complete"
  marker is prefixed with a "## Completion Summary" heading so
  validate-completion detects it.

Validate-Completion:
  Pre-merge validation. Session-root issues (positional targets) are expected
  in the Active or Review role. The Done role fails state_ok because managed
  session roots stay pre-merge until PR merge. This pre-merge state rule applies
  ONLY to the session root, not to expanded bundle children. A session root
  also fails ok when its checklist metadata fails the completion parser
  before merge; the row's errors list each box number, rule and box text.
  Bundle children expanded via --include-children-of pass in the Done role,
  or in a started state outside the Verifying role
  when the shared checklist parser proves every branch box and every checked
  box has evidence. A started child needs a checklist; post-merge boxes are
  optional. Open branch work, an open box outside "## Done when", or invalid
  post-merge metadata fails state_ok.
  Children with the canceled state type are excluded. Each validated
  issue must also have a comment containing "Completion Summary" or
  "Bundle Complete", without regard to letter case.
  --container marks the positional target as a CONTAINER parent — a parent
  whose children are each worked as their own PR unit, with the container
  closing when its last child is Done or Canceled. The container's state passes for any live state (canceled
  fails closed) and needs no pre-posted summary: `issues complete --summary`
  posts it at completion time. Its expanded children must each be Done with
  a summary. all_ok answers "every row validated"; whether the container may
  close, and the remedy for each refusal, is container-close's decision. The
  container's row reports the facts that decision reads:
  `child_box`, the number of its "Every child Done or cancelled" box or null,
  which the closer ticks; `container_open_boxes`, every other box still open
  or missing its Evidence line; `errors`; and `has_summary`. They do not gate
  its `ok`.
  No merge time is needed.
  The flag fails closed:
  it requires exactly one issue ID plus --include-children-of naming that
  same issue, and errors (exit 1) when the bundle has no children — a leaf
  cannot validate as a container. With every child canceled the result
  carries the container's row alone. A child of a container
  validates alone as its own session root. Use it only for containers;
  the review audit's in-PR bundle uses the default bundle-child contract above,
  and --container refuses its root, whose safe read reports `in_pr_bundle`
  true. A container with no Done-when checklist can complete.

Examples:
  # Basic operations
  issues.sh list --label "backend" --state "Todo"
  issues.sh get PROJ-42
  issues.sh create --title "New task" --labels "backend,priority:high" --description-file body.md
  issues.sh create --title "Bundle" --project "Phase 2" --description-file body.md --format=ids  # identifier only
  issues.sh update PROJ-42 --state "In Progress"
  issues.sh archive PROJ-42

  # Parent/sub-issues
  issues.sh create --title "Sub-task" --parent PROJ-42 --description-file body.md
  issues.sh update PROJ-43 --parent PROJ-42
  issues.sh update PROJ-43 --remove-parent

  # Issue relations
  issues.sh list-relations PROJ-42
  issues.sh add-relation PROJ-42 --blocks PROJ-43
  issues.sh add-relation PROJ-42 --blocked-by PROJ-41
  issues.sh remove-relation PROJ-42 --blocks PROJ-43      # By issue + flag (mirrors add-relation)
  issues.sh remove-relation <relation-uuid>             # By UUID

  # Cycle (sprint) assignment
  issues.sh update PROJ-42 --cycle 864d7ea0-2347-4048-80cd-5be977d904e4
  issues.sh update PROJ-42 --clear-cycle

  # Estimate (1-5 real points; clear for coordination-only parents)
  issues.sh update PROJ-42 --estimate 3
  issues.sh update PROJ-42 --clear-estimate      # Unset estimate (coordination parent)
  issues.sh update PROJ-42 --estimate 0          # Alias for --clear-estimate

  # Bulk operations (reduces API calls)
  issues.sh list --project-id <uuid> --with-relations   # Single query with all relations
  issues.sh bulk-get PROJ-184 PROJ-185 PROJ-186 PROJ-187    # Multiple issues with full details

  # Workflow actions (dev shortcuts)
  issues.sh activate PROJ-42 --agent rust        # Active role + agent:rust label
  issues.sh block PROJ-42 --by PROJ-41 --reason "Need market data types first"
  issues.sh unblock PROJ-43                      # Clear an external blocker
  issues.sh complete PROJ-42                     # Mark done
  issues.sh complete PROJ-42 --summary-file tmp/completion-summary-PROJ-42.md  # Summary comment, then done
  issues.sh complete PROJ-42 --done-when-met all --evidence-file proof.txt
  issues.sh complete PROJ-42 --done-when-met 1,3 --evidence-file proof.txt
  issues.sh validate-completion PROJ-42 --include-children-of PROJ-42  # In-PR bundle validation
  issues.sh validate-completion PROJ-42 --include-children-of PROJ-42 --container  # Container close facts (container-close decides)

  # Bundle operations (single API call)

  # Search/filter
  issues.sh list --state Todo --search "market_data|order_book"  # Title/description contains either term (server-side)
EOF
}

case "${1:-help}" in
    help|--help|-h) show_help; exit 0 ;;
esac

# The help scan covers every argv position — enumerating positions is how
# this class leaks — but skips the value an option consumes, so a --title
# or --summary of '--help' stays data.
_help_takes_value() {
    case "$1" in
        --agent | --assignee | --attach | --blocked-by | --blocks | --by | \
            --cycle | --delegate | --description | --description-file | --duplicate | \
            --estimate | --format | --include-children-of | --inventory | --label | \
            --labels | --limit | --milestone | --parent | --priority | \
            --project | --reason | --related | --search | --sort-order | \
            --state | --status | --state-exact | --summary | --summary-file | --team | \
            --title) return 0 ;;
        *) return 1 ;;
    esac
}
_want_help=""
_skip_value=""
for _arg in "$@"; do
    if [ -n "$_skip_value" ]; then
        _skip_value=""
        continue
    fi
    case "$_arg" in
        --help | -h) _want_help=1; break ;;
        --*) if _help_takes_value "$_arg"; then _skip_value=1; fi ;;
    esac
done
if [ -n "$_want_help" ]; then
    show_help
    exit 0
fi
unset _want_help _skip_value _arg

source "$SCRIPT_DIR/../lib/common.sh"
source "$SCRIPT_DIR/../lib/attachments.sh"

read_description_file() {
    local description_file="$1"
    if [[ -z "$description_file" ]]; then
        echo '{"error": "--description-file requires a non-empty path argument"}' >&2
        return 1
    fi
    if [[ ! -r "$description_file" ]]; then
        echo "{\"error\": \"--description-file path not readable: $description_file\"}" >&2
        return 1
    fi
    description=$(<"$description_file")
}

# An inventory answers only the reads the audit pass makes of it: one team,
# every page, state names and the full selection. Any other option would need a
# filter Linear applies and this list does not, so it refuses before any read.
# Usage: list_inventory_scope WITH_RELATIONS SEARCH_GIVEN SELECTION FILTER_ARGS...
list_inventory_scope() {
    local option="" team=false
    [[ "$1" == false ]] || option=--with-relations
    [[ "$2" == false ]] || option=--search
    [[ "$3" == full ]] || option=--select
    shift 3
    while [[ -z "$option" && $# -gt 0 ]]; do
        case "$1" in
        --team | --state | --status | --state-exact)
            [[ "$1" != --team ]] || team=true
            # parse_filter refuses a missing value; skip whatever follows.
            shift
            [[ $# -eq 0 ]] || shift
            ;;
        --all-projects) shift ;;
        --*) option="$1" ;;
        *) shift ;;
        esac
    done
    if [[ -z "$option" && "$LINEAR_LIST_BOUND" != all ]]; then option=--max; fi
    if [[ -z "$option" && "$team" == false ]]; then option=--team; fi
    [[ -n "$option" ]] || return 0
    jq -cn --arg option "$option" '{error: ("inventory-unsupported option=" + $option + ": issues list --inventory takes --team and --max, and only --state/--state-exact, --all-projects, --select full and --format beside them")}' >&2
    return 1
}

list_issues() {
    local with_relations="false"
    local selection=full page=$ISSUE_FULL_PAGE fields inventory=""
    linear_list_reset
    local search_pattern=""
    local search_given="false"
    local args=()
    FORMAT="${DEFAULT_FORMAT}"

    while [ $# -gt 0 ]; do
        case "$1" in
        --with-relations)
            with_relations="true"
            ;;
        --select)
            linear_require_option_value "$@" || return 1
            selection="$2"
            shift
            ;;
        --max)
            linear_list_option --max
            ;;
        --inventory)
            linear_inventory_option "$@" || return 1
            inventory="$2"
            shift
            ;;
        --format)
            # A following option token is a missing value, not a format:
            # otherwise `--format --search x` eats --search as the format
            # and silently drops the filter.
            if [ $# -lt 2 ] || [ "${2#--}" != "$2" ]; then
                echo '{"error": "--format requires a value"}' >&2
                return 1
            fi
            FORMAT="$2"
            shift
            ;;
        --format=*)
            FORMAT="${1#--format=}"
            ;;
        --search)
            # A following option token is a missing value, not a term:
            # `--search --state Todo` must refuse, not search for
            # "--state" and drop the state filter. An intentional
            # option-like term can still use --search='--like-this'.
            if [ $# -lt 2 ] || [ "${2#--}" != "$2" ]; then
                echo '{"error": "--search requires a value"}' >&2
                return 1
            fi
            search_given="true"
            search_pattern="$2"
            shift
            ;;
        --search=*)
            search_given="true"
            search_pattern="${1#--search=}"
            ;;
        *)
            args+=("$1")
            ;;
        esac
        shift
    done

    # A given-but-empty pattern must refuse, not degrade to an unfiltered
    # list: the dedupe preflight reads "rows came back" as "search ran".
    # Emptiness is judged by the SAME jq normalization that builds the
    # filter below — tr sees bytes, so a multibyte Unicode space (U+00A0)
    # would pass a tr check and then normalize into an empty or-clause.
    if [ "$search_given" = "true" ]; then
        term_count=$(jq -rn --arg pattern "$search_pattern" '
            $pattern | split("|")
                | map(gsub("^[[:space:]]+|[[:space:]]+$"; ""))
                | map(select(length > 0)) | length')
        if [ "$term_count" = "0" ]; then
            echo '{"error": "--search requires a non-empty value"}' >&2
            return 1
        fi
    fi

    if [[ -n "$inventory" ]]; then
        list_inventory_scope "$with_relations" "$search_given" "$selection" ${args[@]+"${args[@]}"} || return 1
    fi
    local FILTER_TEAM_REF
    parse_filter ${args[@]+"${args[@]}"} || return 1
    linear_require_format "$selection" full triage owed || return 1
    [[ "$selection" == full ]] || linear_require_format "$FORMAT" safe || return 1
    case "$selection" in
    triage) fields='identifier createdAt completedAt canceledAt'; page=250 ;;
    owed)
        fields='id identifier title description priority state { name type } parent { identifier } createdAt
labels { pageInfo { hasNextPage endCursor } nodes { name } }
'"$ISSUE_BLOCKED_BY_FIELDS"
        page=250
        ;;
    full)
        fields=$ISSUE_LIST_FIELDS
        if [[ "$FORMAT" == raw ]]; then
            fields="$fields
syncedWith { metadata { ... on ExternalEntityInfoGithubMetadata { owner repo number } } }"
        fi
        ;;
    esac

    # Server-side search: pipe-separated terms, each matched as a
    # case-insensitive substring of title or description via Linear's
    # IssueFilter. Top-level filter fields AND with the or-clause, so
    # --state/--project/... still narrow the result.
    if [ -n "$search_pattern" ]; then
        # Terms are trimmed so "a | b" matches "a"/"b", not " b" — and
        # whitespace-only fragments are dropped, never matched broadly.
        FILTER_JSON=$(jq -cn --arg pattern "$search_pattern" --argjson base "$FILTER_JSON" '
            ($pattern | split("|")
                | map(gsub("^[[:space:]]+|[[:space:]]+$"; ""))
                | map(select(length > 0))) as $terms |
            $base + {or: [$terms[] |
                {title: {containsIgnoreCase: .}},
                {description: {containsIgnoreCase: .}}]}')
    fi

    local query
    query='
    query ListIssues($filter: IssueFilter, $first: Int, $includeArchived: Boolean, $after: String) {
        issues(filter: $filter, first: $first, includeArchived: $includeArchived, after: $after) {
            pageInfo { hasNextPage endCursor }
            nodes {
'"$fields"'
            }
        }
    }'

    local result variables team_id="" retained_inventory=""
    variables="{\"filter\": $FILTER_JSON, \"includeArchived\": $INCLUDE_ARCHIVED_JSON}"
    if [[ -n "$inventory" ]]; then
        if [[ -e "$inventory" || -L "$inventory" ]]; then
            retained_inventory="$inventory"
        fi
        team_id=$(jq -r '.team.id.eq' <<<"$FILTER_JSON") || return 1
        # The state filter Linear would apply, on the rows the read returns
        # with no project state, so each format prints what the live read does.
        result=$(linear_inventory "$inventory" "$team_id" |
            jq -c --argjson filter "$FILTER_JSON" '
                ($filter.state.name // null) as $state
                | {issues: {pageInfo: {hasNextPage: false, endCursor: null}, nodes: [.[]
                    | select($state == null or .state.name == $state.eq or (.state.name | IN(($state.in // [])[])))
                    | if .project != null then .project |= del(.state) else . end]}}') || return 1
    else
        result=$(linear_list_read "$query" "$variables" issues "$page") || return 1
    fi

    if [[ "$selection" != triage && ( "$FORMAT" == safe || "$FORMAT" == compact ) ]]; then
        linear_scope_workflow_roles "$retained_inventory" "$FILTER_TEAM_REF" "$team_id" || return 1
    fi
    if [[ "$selection" == triage ]]; then
        jq '[.issues.nodes[] | {id: .identifier, created_at: .createdAt,
          completed_at: (.completedAt // ""), canceled_at: (.canceledAt // "")}]' <<<"$result"
        return
    elif [[ "$selection" == owed ]]; then
        jq "$ISSUE_RELATION_JQ"'[.issues.nodes[] | {id: .identifier, title, description,
          in_pr_bundle: issue_in_pr_bundle(.description), owner_ask: issue_owner_ask, priority, state: .state.name, state_type: .state.type, parent_id: (.parent.identifier // ""),
          created_at: .createdAt, blocked_by_open: issue_blocked_by_open_ids(.inverseRelations.nodes),
          blocked_by_verifying: issue_blocked_by_verifying_ids(.inverseRelations.nodes),
          blocked_by: issue_blocked_by_ids(.inverseRelations.nodes), blocked_by_launch: issue_blocked_by_launch_ids(.inverseRelations.nodes), labels: [(.labels.nodes // [])[] | .name]}]' <<<"$result"
        return
    fi

    # Apply output format
    case "$FORMAT" in
    compact)
        format_issues_list_compact "$result"
        ;;
    raw)
        # --with-relations with raw outputs analyzed format (legacy behavior)
        if [ "$with_relations" = "true" ]; then
            echo "$result" | jq "$ISSUE_RELATION_JQ"'{
                    unblocked: [.issues.nodes[] |
                        select(issue_blocked_by_open_relations(.inverseRelations.nodes) | length == 0) |
                        {id: .identifier, title, agent: ([.labels.nodes[].name | select(startswith("agent:"))] | first // "none"), priority}
                    ],
                    blocked: [.issues.nodes[] |
                        select(issue_blocked_by_open_relations(.inverseRelations.nodes) | length > 0) |
                        {id: .identifier, title, agent: ([.labels.nodes[].name | select(startswith("agent:"))] | first // "none"), priority,
                         blocked_by: issue_blocked_by_open_ids(.inverseRelations.nodes)}
                    ]
                }'
        else
            linear_public_result "$result"
        fi
        ;;
    ids)
        format_issues_ids "$result"
        ;;
    table)
        format_issues_table "$result"
        ;;
    safe | *)
        format_issues_list "$result"
        ;;
    esac
}

bulk_get_issues() {
    local identifiers=()
    local from_stdin="false"
    FORMAT="${DEFAULT_FORMAT}"

    # Parse arguments
    while [[ $# -gt 0 ]]; do
        case "$1" in
        --stdin)
            from_stdin="true"
            shift
            ;;
        --format)
            FORMAT="$2"
            shift 2
            ;;
        --format=*)
            FORMAT="${1#--format=}"
            shift
            ;;
        --)
            shift
            break
            ;;
        -*)
            echo "{\"error\": \"Unknown option: $1. Run --help for valid options.\"}" >&2
            return 1
            ;;
        *)
            identifiers+=("$1")
            shift
            ;;
        esac
    done

    # Read from stdin if requested
    if [ "$from_stdin" = "true" ]; then
        while IFS= read -r line || [ -n "$line" ]; do
            [ -n "$line" ] && identifiers+=("$line")
        done
    fi

    linear_require_format "$FORMAT" safe compact ids raw || return 1

    local refs
    refs=$(linear_issue_refs refs ${identifiers[@]+"${identifiers[@]}"}) || return 1

    local fields='
                id
                identifier
                title
                description
                state { name type }
                assignee { name email }
                project { id name }
                projectMilestone { id name }
                cycle { id name number }
                team { name }
                labels { pageInfo { hasNextPage endCursor } nodes { name } }
                priority
                estimate
                sortOrder
                url
                createdAt
                updatedAt
                archivedAt
                trashed
                parent { id identifier title }
                children { pageInfo { hasNextPage endCursor } nodes { id identifier title state { name type } } }
'"$ISSUE_RELATION_FIELDS"

    local result
    result=$(linear_issue_refs_read "$fields" "$refs") || return 1
    result=$(jq -c '{issues: {nodes: .nodes}, refs}' <<<"$result") || return 1

    if [[ "$FORMAT" == safe || "$FORMAT" == compact ]]; then
        linear_scope_workflow_roles || return 1
    fi

    # Apply output format
    case "$FORMAT" in
    compact)
        format_issues_list_compact "$result"
        ;;
    raw)
        linear_public_result "$result"
        ;;
    ids)
        format_issues_ids "$result"
        ;;
    safe | *)
        format_issues_list "$result"
        ;;
    esac
}

bulk_update_issues() {
    local identifiers=()
    local from_stdin="false"
    local update_args=()
    local attach_paths=()
    local description="" description_set="false" state="" project=""
    local description_write="false"
    local synced_description="false"
    local merge_at=""

    # Separate issue IDs from update options
    while [[ $# -gt 0 ]]; do
        case "$1" in
        --stdin)
            from_stdin="true"
            shift
            ;;
        --state | --status | --labels | --label | --title | --description | --project | --parent | --milestone | --priority | --estimate | --assignee | --cycle | --sort-order | --attach | --post-merge-at)
            # These are update options - collect with their values
            # (--attach re-uploads per issue: Linear assets are issue-agnostic
            # but each issue gets its own embed/attachment)
            [[ "$1" != --project ]] || project="$2"
            if [[ "$1" == --post-merge-at ]]; then
                require_post_merge_stamp "${2-}" || return 1
                merge_at="$2"
            fi
            update_args+=("$1" "$2")
            [[ "$1" != --state && "$1" != --status ]] || state="$2"
            [[ "$1" != --attach ]] || attach_paths+=("$2")
            if [[ "$1" == --description ]]; then
                description="$2"
                description_set="true"
            fi
            shift 2
            ;;
        --state=* | --status=* | --labels=* | --label=* | --title=* | --description=* | --project=* | --parent=* | --milestone=* | --priority=* | --estimate=* | --assignee=* | --cycle=* | --sort-order=* | --attach=* | --post-merge-at=*)
            # Support --key=value syntax (AI agents often use this)
            local _key="${1%%=*}" _val="${1#*=}"
            [[ "$_key" != --project ]] || project="$_val"
            if [[ "$_key" == --post-merge-at ]]; then
                require_post_merge_stamp "$_val" || return 1
                merge_at="$_val"
            fi
            update_args+=("$_key" "$_val")
            [[ "$_key" != --state && "$_key" != --status ]] || state="$_val"
            [[ "$_key" != --attach ]] || attach_paths+=("$_val")
            if [[ "$_key" == --description ]]; then
                description="$_val"
                description_set="true"
            fi
            shift
            ;;
        --synced-description)
            synced_description="true"
            update_args+=("$1")
            shift
            ;;
        --remove-parent | --clear-cycle | --clear-estimate)
            update_args+=("$1")
            shift
            ;;
        --)
            shift
            break
            ;;
        -*)
            echo "{\"error\": \"Unknown option: $1. Run --help for valid options.\"}" >&2
            return 1
            ;;
        *)
            identifiers+=("$1")
            shift
            ;;
        esac
    done

    # Read from stdin if requested
    if [ "$from_stdin" = "true" ]; then
        while IFS= read -r line || [ -n "$line" ]; do
            [ -n "$line" ] && identifiers+=("$line")
        done
    fi

    if [ ${#identifiers[@]} -eq 0 ]; then
        echo '{"error": "No issue identifiers provided"}' >&2
        return 1
    fi

    if [ ${#update_args[@]} -eq 0 ]; then
        echo '{"error": "No update options provided. Example: bulk-update PROJ-1 PROJ-2 --state \"Backlog\""}' >&2
        return 1
    fi
    # --attach: refuse unreadable paths before any API call.
    if [ ${#attach_paths[@]} -gt 0 ]; then
        attach_preflight_files "${attach_paths[@]}" || return 1
    fi
    description_write=$(issue_description_write "$description_set" ${attach_paths[@]+"${attach_paths[@]}"}) || return 1
    # Each issue's update repeats this check against its stored body and prints
    # its own advisories; this pass keeps only a refusal, before any write.
    if [[ "$description_set" == "true" ]]; then
        local shape_refusal
        shape_refusal=$(require_issue_header_shape "$description" 2>&1 >/dev/null) || {
            printf '%s\n' "$shape_refusal" >&2
            return 1
        }
    fi
    linear_guard_issue_team bulk-update "${identifiers[@]}" || return 1

    # Preflight state, merge deadlines and projects before the first write.
    # A milestone or label lookup can still fail in the per-issue write loop.
    # The bound guard pins every issue to LINEAR_TEAM when one is set, and
    # issue_project_id keeps each team's result for the update_issue subshells.
    local own_team_id="" check_merge_stamp=false allow_absent=false
    local absent_targets=() target id
    if [[ -z "$merge_at" ]]; then
        check_merge_stamp=true
        linear_scope_workflow_roles || return 1
        # The added deadline-only read preserves per-item failures on absence.
        if [[ -z "$state" && -z "$project" && ( "$description_write" == false || "$synced_description" == true ) ]]; then
            allow_absent=true
        fi
    fi
    if [[ -n "$project" && -n "$DEFAULT_TEAM" && "${LINEAR_ISSUE_TEAM_POLICY:-bound}" == bound ]]; then
        linear_own_team || return 1
        own_team_id=$(jq -r '.id' <<<"$LINEAR_OWN_TEAM") || return 1
    fi
    # A merge time writes a stored body whose deadline it resolves, so it
    # takes the synced-description check below for each issue it changes.
    if [[ "$check_merge_stamp" == true || -n "$state" || -n "$project" || ( ( "$description_write" == true || -n "$merge_at" ) && "$synced_description" == false ) ]]; then
        local preflight_failed=0 issue_result effective_description team_id issue_write stored_body materialized
        for target in "${!identifiers[@]}"; do
            id="${identifiers[$target]}"
            issue_result=""
            if [[ "$check_merge_stamp" == true || -n "$state" || -z "$own_team_id" || "$description_write" == true || -n "$merge_at" ]] &&
                ! issue_result=$(get_issue "$id" --format=raw "$allow_absent"); then
                preflight_failed=1
                continue
            fi
            if [[ "$allow_absent" == true ]] && jq -e 'has("issue") and .issue == null' <<<"$issue_result" >/dev/null; then
                absent_targets[$target]=true
                continue
            fi
            if [[ "$check_merge_stamp" == true ]]; then
                require_bulk_deadline_fields "$id" "$issue_result" "$state" "$description_set" || return 1
            fi
            issue_write="$description_write"
            if [[ "$issue_write" == false && -n "$merge_at" ]]; then
                read_stored_issue_description "$issue_result" stored_body || return 1
                materialized=$(done_when_materialize "$stored_body" "$merge_at") || return 1
                [ -z "$materialized" ] || issue_write=true
            fi
            require_unsynced_description "$id" "$issue_result" "$issue_write" "$synced_description" || preflight_failed=1
            if [[ -n "$state" || "$check_merge_stamp" == true ]]; then
                effective_description="$description"
                if [[ "$description_set" != true ]]; then
                    read_stored_issue_description "$issue_result" effective_description || return 1
                fi
                if [[ -n "$state" ]]; then
                    resolve_issue_update_state "$issue_result" "$state" "$effective_description" "" "$check_merge_stamp" >/dev/null || preflight_failed=1
                else
                    require_verifying_merge_stamp "$issue_result" "$effective_description" || preflight_failed=1
                fi
            fi
            if [ -n "$project" ]; then
                team_id="$own_team_id"
                [ -n "$team_id" ] || team_id=$(jq -r '.issue.team.id // empty' <<<"$issue_result") || return 1
                issue_project_id "$project" "$team_id" "$id" || return 1
            fi
        done
        [ "$preflight_failed" = 0 ] || return 1
    fi

    # Process each issue
    local results=()
    local success_count=0
    local fail_count=0

    # update_issue writes advisory warnings to stderr on its success path (the
    # sub-issue sort-order note, a skipped label). Merging those into the
    # captured stdout would break the .success parse and report a committed
    # update as a failure, so stderr is captured aside: relayed as a warning
    # when the update succeeded, folded into the error report when it did not.
    local stderr_file
    stderr_file=$(mktemp)

    for target in "${!identifiers[@]}"; do
        id="${identifiers[$target]}"
        local result
        local update_rc=0
        : >"$stderr_file"
        if [[ "${absent_targets[$target]-}" == true ]]; then
            result=$(issue_not_found "$id") || return 1
            update_rc=1
        elif result=$(update_issue "$id" "${update_args[@]}" 2>"$stderr_file"); then
            update_rc=0
        else
            update_rc=$?
        fi

        local stderr_text
        stderr_text=$(cat "$stderr_file")

        local success
        success=$(echo "$result" | jq -r '.success // false' 2>/dev/null || echo "false")

        if [ "$update_rc" -eq 0 ] && [ "$success" = "true" ]; then
            ((++success_count))
            [ -n "$stderr_text" ] && printf '%s\n' "$stderr_text" >&2
            results+=("$(echo "$result" | jq -c '{identifier, success: true}')")
        else
            ((++fail_count))
            local detail="$result"
            if [ -n "$stderr_text" ]; then
                detail="${detail:+$detail
}$stderr_text"
            fi
            if [ -z "$detail" ]; then
                detail="update_issue exited with status $update_rc without output"
            fi
            results+=("$(jq -cn --arg identifier "$id" --arg error "$detail" --argjson exit_code "$update_rc" \
                '{identifier: $identifier, success: false, exit_code: $exit_code, error: $error}')")
        fi
    done
    rm -f "$stderr_file"

    # Output summary
    rm -f "$stderr_file"

    local results_json
    results_json=$(printf '%s\n' "${results[@]}" | jq -s '.')
    jq -n \
        --argjson success "$([ "$fail_count" -eq 0 ] && echo true || echo false)" \
        --argjson partial "$([ "$success_count" -gt 0 ] && [ "$fail_count" -gt 0 ] && echo true || echo false)" \
        --argjson updated "$success_count" \
        --argjson failed "$fail_count" \
        --argjson results "$results_json" \
        '{success: $success, partial: $partial, updated: $updated, failed: $failed, results: $results}'

    if [ "$fail_count" -gt 0 ]; then
        return 1
    fi
}

issue_not_found() {
    jq -cn --arg id "$1" '{error: ("Issue not found: " + $id)}'
}

# A full issue read can fail on a nested entity. Only a not-found Issue
# on the identity-only query confirms absence of the requested issue.
confirm_issue_absence() {
    local answer status=0
    answer=$(graphql_query 'query IssueIdentity($id: String!) { issue(id: $id) { id } }' "$1" 2>&1) || status=$?
    [[ "$status" == 2 ]] || return 1
    jq -es 'length == 1 and .[0].error == "Entity not found: Issue"' <<<"$answer" >/dev/null
}

# An internal bulk read marks confirmed absence with a null issue.
issue_read() {
    local variables result status=0 allow_absent="${3:-false}"
    variables=$(jq -cn --arg id "$2" '{id: $id}') || return 1
    result=$(graphql_query "$1" "$variables") || status=$?
    if [[ "$status" != 0 ]]; then
        if [[ "$allow_absent" == true && "$status" == 2 ]] && confirm_issue_absence "$variables"; then
            printf '%s\n' '{"issue":null}'
            return 0
        fi
        return 1
    fi
    if ! jq -e '
        if type == "object" and (.issue | type) == "object"
        then .issue.id | type == "string" and length > 0
        else false end' <<<"$result" >/dev/null; then
        if [[ "$allow_absent" == true ]]; then
            jq -cn --arg issue "$2" '{error: "bulk-issue-unreadable", issue: $issue}' >&2
        else
            issue_not_found "$2" >&2
        fi
        return 1
    fi
    printf '%s\n' "$result"
}

# The commands' own read of the issue they act on: its fields, direct
# children and relations, raw or safe.
# Usage: get_issue ID [--format=raw|safe] [ALLOW_ABSENT]
get_issue() {
    # Read by lib/pages.sh when a children connection is left open.
    local LINEAR_ISSUE_CHILD_MODE=brief LINEAR_CHILD_DEPTH=1
    local issue_id="$1" result allow_absent="${3:-false}"
    FORMAT="${DEFAULT_FORMAT}"
    shift
    case "${1:-}" in
    --format=*) FORMAT="${1#--format=}" ;;
    esac
    linear_require_format "$FORMAT" safe raw || return 1

    result=$(issue_read '
        query GetIssue($id: String!) {
            issue(id: $id) {
                id
                identifier
                title
                description
                state { name type }
                assignee { name email }
                delegate { name email }
                project { id name }
                projectMilestone { id name }
                cycle { id name number }
                team { id name }
                labels { pageInfo { hasNextPage endCursor } nodes { name } }
                priority
                estimate
                sortOrder
                url
                branchName
                createdAt
                updatedAt
                archivedAt
                trashed
                syncedWith { metadata { ... on ExternalEntityInfoGithubMetadata { owner repo number } } }
                parent { id identifier title }
                children { pageInfo { hasNextPage endCursor } nodes { id identifier title state { name } } }
'"$ISSUE_RELATION_FIELDS"'
            }
        }' "$issue_id" "$allow_absent") || return 1

    case "$FORMAT" in
    raw) linear_public_result "$result" ;;
    safe) linear_scope_workflow_roles && format_issue_single "$result" ;;
    esac
}

# `issues get ID`: the item and its children to three levels, each with its
# own fields and relations; safe flattens the children with their depth and
# counts the open ones.
get_issue_bundle() {
    # Read by lib/pages.sh when a children connection is left open.
    local LINEAR_ISSUE_CHILD_MODE=bundle LINEAR_CHILD_DEPTH=3
    local issue_id="" result
    FORMAT="${DEFAULT_FORMAT}"

    while [[ $# -gt 0 ]]; do
        case "$1" in
        --format)
            linear_require_option_value "$@" || return 1
            FORMAT="$2"
            shift 2
            ;;
        --format=*)
            FORMAT="${1#--format=}"
            shift
            ;;
        -*)
            echo "{\"error\": \"Unknown option: $1. Run --help for valid options.\"}" >&2
            return 1
            ;;
        *)
            if [ -n "$issue_id" ]; then
                echo '{"error": "issues get reads one issue; read several with issues bulk-get"}' >&2
                return 1
            fi
            issue_id="$1"
            shift
            ;;
        esac
    done

    linear_require_format "$FORMAT" safe compact raw || return 1

    result=$(issue_read '
        query GetIssueWithBundle($id: String!) {
            issue(id: $id) {
                id
                identifier
                title
                description
                state { name type }
                assignee { name email }
                delegate { name email }
                project { id name }
                projectMilestone { id name }
                cycle { id name number }
                team { id name }
                labels { pageInfo { hasNextPage endCursor } nodes { name } }
                priority
                estimate
                sortOrder
                url
                branchName
                createdAt
                updatedAt
                dueDate
                archivedAt
                trashed
                parent { id identifier title }
'"$ISSUE_RELATION_FIELDS"'
                children {
                    pageInfo { hasNextPage endCursor }
                    nodes {
                        id identifier title description
                        state { name type }
                        assignee { name }
                        labels { pageInfo { hasNextPage endCursor } nodes { name } }
                        priority estimate
                        parent { identifier }
'"$ISSUE_RELATION_FIELDS"'
                        children {
                            pageInfo { hasNextPage endCursor }
                            nodes {
                                id identifier title description
                                state { name type }
                                assignee { name }
                                labels { pageInfo { hasNextPage endCursor } nodes { name } }
                                priority estimate
                                parent { identifier }
'"$ISSUE_RELATION_FIELDS"'
                                children {
                                    pageInfo { hasNextPage endCursor }
                                    nodes {
                                        id identifier title description
                                        state { name type }
                                        assignee { name }
                                        labels { pageInfo { hasNextPage endCursor } nodes { name } }
                                        priority estimate
                                        parent { identifier }
'"$ISSUE_RELATION_FIELDS"'
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }' "$issue_id") || return 1

    case "$FORMAT" in
    raw) linear_public_result "$result" ;;
    compact) linear_scope_workflow_roles && format_issue_compact "$result" ;;
    safe) linear_scope_workflow_roles && format_issue_with_bundle "$result" ;;
    esac
}

# Agent-routing guard. A create with no agent:* label lands
# invisible to agent routing — no labels, project, or routing — while the CLI
# prints a URL that looks like success. When the project declares its
# agent-label set (LINEAR_AGENT_LABELS in kendex.settings.toml [env],
# comma- or space-separated), refuse a bare create before any API call.
# An undeclared/empty set keeps the guard off; --no-agent-label opts a
# single deliberate bare create out (e.g. intake mirroring).
require_agent_routing_label() {
    local labels="$1" opt_out="$2"
    local declared="${LINEAR_AGENT_LABELS:-}"
    [ -n "$declared" ] || return 0
    [ "$opt_out" = "1" ] && return 0

    local declared_names=()
    IFS=', ' read -ra declared_names <<<"$declared"

    # Supplied labels split on commas only — label names may contain spaces.
    local supplied_names=()
    [ -n "$labels" ] && IFS=',' read -ra supplied_names <<<"$labels"

    local supplied declared_name agent_matched=0 unknown_agent=""
    for supplied in ${supplied_names[@]+"${supplied_names[@]}"}; do
        kendex_trim supplied "$supplied"
        [ -n "$supplied" ] || continue
        local is_declared=0
        for declared_name in ${declared_names[@]+"${declared_names[@]}"}; do
            if [ "$supplied" = "$declared_name" ]; then
                is_declared=1
                break
            fi
        done
        if [ "$is_declared" = "1" ]; then
            agent_matched=1
        elif [[ "$supplied" == agent:* ]]; then
            unknown_agent="${unknown_agent:+$unknown_agent, }$supplied"
        fi
    done

    # A typoed agent label would otherwise be warn-and-skipped by
    # resolve_label_id, creating an unrouted issue that looks routed.
    if [ -n "$unknown_agent" ]; then
        jq -cn --arg unknown "$unknown_agent" --arg declared "$declared" \
            '{error: ("Unknown agent label(s): " + $unknown + " - not in this project declared agent-label set (LINEAR_AGENT_LABELS in kendex.settings.toml [env]): " + $declared + ". Label resolution silently skips unknown names, so this would create an issue that is invisible to agent routing. Fix the label name, or pass --no-agent-label for a deliberate bare create.")}' >&2
        return 1
    fi
    if [ "$agent_matched" != "1" ]; then
        jq -cn --arg declared "$declared" \
            '{error: ("Refusing to create an unrouted issue: this project declares an agent-label taxonomy (LINEAR_AGENT_LABELS in kendex.settings.toml [env]) and no agent:* label was supplied. An issue created without one gets no agent routing - the create would print a URL and look like success while the issue sits invisible to every agent. Route tracked issue creation through the TPM pipeline (project-management skill), which owns labels, project, priority, and relations. Direct create is for exceptions only: pass --labels with one of [" + $declared + "], or --no-agent-label for a deliberate bare create (e.g. intake mirroring).")}' >&2
        return 1
    fi
    return 0
}

# The Linear id each --project ref of this invocation resolved to, keyed by
# "TEAM_ID:REF": a ref resolved in one team says nothing of another. A
# `$(...)` subshell inherits it, so bulk-update fills it before its
# update_issue subshells and each finds its issue's team there.
declare -A LINEAR_ISSUE_PROJECT_IDS=()
ISSUE_PROJECT_ID=""

# Set ISSUE_PROJECT_ID to the Linear id of --project REF for ISSUE, an
# existing issue of team TEAM_ID: the project resolve_project_id places it in.
# A name resolves only in the issue's team, so an issue whose team is unknown
# refuses one; a UUID needs no team. Call it in the command's own shell, not
# `$(...)`, so the result is kept.
# Usage: issue_project_id REF TEAM_ID ISSUE || return 1
issue_project_id() {
    local ref="$1" team_id="$2" issue="$3" key="$2:$1" id
    if [[ -n "${LINEAR_ISSUE_PROJECT_IDS[$key]:-}" ]]; then
        ISSUE_PROJECT_ID="${LINEAR_ISSUE_PROJECT_IDS[$key]}"
        return 0
    fi
    if [[ -z "$team_id" && ! "$ref" =~ $LINEAR_UUID_PATTERN ]]; then
        jq -cn --arg issue "$issue" '{code: "ISSUE_TEAM_MISSING", issue: $issue, error: ("Issue team missing: " + $issue)}' >&2
        return 1
    fi
    id=$(resolve_project_id "$ref" "$team_id" place) || return 1
    [ -n "$id" ] || return 1
    LINEAR_ISSUE_PROJECT_IDS[$key]="$id"
    ISSUE_PROJECT_ID="$id"
}

# Create pending non-image attachments on an issue that already exists.
# Entries are "assetUrl<TAB>title" strings from the upload loop. A failure
# leaves missing bindings on the existing issue. Keep the first failure's
# status and diagnostic; the caller publishes the whole attempted set as
# retryable pairs. Replaying a pair that did land is safe because Linear's
# attachmentCreate "creates a new attachment, or updates existing if the same
# `url` and `issueId` is used" (Linear SDK schema documentation,
# github.com/linear/linear packages/sdk/src/_generated_documents.graphql).
# Usage: apply_pending_attachments <uuid> <identifier> <entry>...
apply_pending_attachments() {
    local issue_uuid="$1" issue_identifier="$2"
    shift 2
    local failed=0 entry attachment_status
    for entry in "$@"; do
        local pending_url="${entry%%$'\t'*}"
        local pending_name="${entry#*$'\t'}"
        attachment_status=0
        if [[ -z "$issue_uuid" ]]; then
            attachment_status=1
        else
            attach_create_issue_attachment "$issue_uuid" "$pending_url" "$pending_name" || attachment_status=$?
        fi
        if [ "$attachment_status" -ne 0 ]; then
            jq -cn --arg id "${issue_identifier:-$issue_uuid}" --arg name "$pending_name" --arg url "$pending_url" \
                '{error: ("attachmentCreate failed for " + $name + " on issue " + $id + " - the issue exists but this attachment is missing (uploaded asset: " + $url + ")"), identifier: $id, partial: true}' >&2
            [ "$failed" -ne 0 ] || failed=$attachment_status
        fi
    done
    return "$failed"
}

# Render pending attachment entries as the {url, repo_path} array that both
# the create response and the attach-only update response publish. Entries are
# the "assetUrl<TAB>title" strings from the upload loop, kept in request order.
# Usage: pending_attachments_json <entry>...
pending_attachments_json() {
    local rendered='[]' entry
    for entry in "$@"; do
        rendered=$(jq -cn --argjson prior "$rendered" \
            --arg url "${entry%%$'\t'*}" --arg repo_path "${entry#*$'\t'}" \
            '$prior + [{url: $url, repo_path: $repo_path}]') || return 1
    done
    printf '%s' "$rendered"
}

# Upload every --attach path, embedding images into the description variable
# of the caller and queueing non-images for apply_pending_attachments.
# Usage: upload_attach_paths <path>...
# Caller contract: `description` and `attach_pending` are the CALLER's
# variables (description grows ![name](assetUrl) embeds; attach_pending grows
# "assetUrl<TAB>filename" entries). A failed upload returns its status and
# the reusable non-image queue. An uploaded image lives only in the caller's
# description until that is written, which a failed batch never does, so its
# path goes back into remaining_files ahead of the failed suffix.
upload_attach_paths() {
    local attach_path attach_info upload_status pending_json remaining_json
    local attach_sep=$'\n\n'
    local unwritten_images=()
    while [ "$#" -gt 0 ]; do
        attach_path="$1"
        upload_status=0
        attach_info=$(attach_upload_file "$attach_path") || upload_status=$?
        if [ "$upload_status" -ne 0 ]; then
            # Bash before 4.4 treats an empty "${a[@]}" as unbound under set -u.
            pending_json=$(pending_attachments_json ${attach_pending[@]+"${attach_pending[@]}"}) || return "$upload_status"
            remaining_json=$(jq -cn --args '$ARGS.positional' -- \
                ${unwritten_images[@]+"${unwritten_images[@]}"} "$@") || return "$upload_status"
            jq -cn --argjson pending "$pending_json" --argjson remaining "$remaining_json" \
                --argjson unwritten "${#unwritten_images[@]}" --arg failed_path "$attach_path" \
                '{success: false, partial: ($pending | length > 0 or $unwritten > 0), pending_attachments: $pending,
                  remaining_files: $remaining, failed_path: $failed_path}' || return "$upload_status"
            return "$upload_status"
        fi
        local attach_url attach_name attach_type
        attach_url=$(echo "$attach_info" | jq -r '.assetUrl')
        attach_name=$(echo "$attach_info" | jq -r '.filename')
        attach_type=$(echo "$attach_info" | jq -r '.contentType')
        if [[ "$attach_type" == image/* ]]; then
            local attach_label
            attach_label="$(attach_markdown_label "$attach_name")"
            description="${description:+${description}${attach_sep}}![${attach_label}](${attach_url})"
            unwritten_images+=("$attach_path")
        else
            local attach_title
            attach_title=$(attach_issue_title "$attach_path") || return 1
            attach_pending+=("${attach_url}"$'\t'"${attach_title}")
        fi
        shift
    done
}

create_issue() {
    local title=""
    local team=""
    local description=""
    local description_file=""
    local labels=""
    local project=""
    local state=""
    local priority=""
    local assignee=""
    local delegate=""
    local parent=""
    local milestone=""
    local cycle=""
    local estimate=""
    local requested_parent_id=""
    local output_format=""
    local no_agent_label=0
    local review_born=0
    local attach_paths=()
    local attach_pending=()

    while [[ $# -gt 0 ]]; do
        case "$1" in
        --title)
            title="$2"
            shift 2
            ;;
        --attach)
            if [ -z "${2-}" ]; then
                echo '{"error": "--attach requires a path argument"}' >&2
                return 1
            fi
            attach_paths+=("$2")
            shift 2
            ;;
        --attach=*)
            attach_paths+=("${1#*=}")
            shift
            ;;
        --format)
            output_format="$2"
            shift 2
            ;;
        --format=*)
            output_format="${1#--format=}"
            shift
            ;;
        --team)
            team="$2"
            shift 2
            ;;
        --description)
            description="$2"
            shift 2
            ;;
        --description-file)
            description_file="$2"
            shift 2
            ;;
        --labels | --label)
            labels="${labels:+$labels,}$2"
            shift 2
            ;;
        --project)
            project="$2"
            shift 2
            ;;
        --state | --status)
            linear_require_option_value "$@" || return 1
            state="$2"
            if [ -z "$state" ]; then
                printf '{"error":"--state requires a nonempty value"}\n' >&2
                return 1
            fi
            shift 2
            ;;
        --priority)
            priority="$2"
            shift 2
            ;;
        --estimate)
            estimate="$2"
            shift 2
            ;;
        --assignee)
            assignee="$2"
            shift 2
            ;;
        --delegate)
            delegate="$2"
            shift 2
            ;;
        --parent)
            parent="$2"
            shift 2
            ;;
        --parent=*)
            parent="${1#*=}"
            shift
            ;;
        --milestone)
            milestone="$2"
            shift 2
            ;;
        --cycle)
            cycle="$2"
            shift 2
            ;;
        --no-agent-label)
            no_agent_label=1
            shift
            ;;
        --review-born)
            review_born=1
            shift
            ;;
        --)
            shift
            break
            ;;
        -*)
            echo "{\"error\": \"Unknown option: $1. Run --help for valid options.\"}" >&2
            return 1
            ;;
        *) break ;;
        esac
    done

    if [[ -n "$description" && -n "$description_file" ]]; then
        echo '{"error": "--description and --description-file are mutually exclusive"}' >&2
        return 1
    fi
    if [[ -n "$description_file" ]]; then
        read_description_file "$description_file"
    fi

    # Resolve the team target; creating an issue without one is refused here,
    # before any API call.
    linear_set_team_target "$team"
    linear_require_team_target || return 1

    if [ -z "$title" ]; then
        echo '{"error": "Required: --title"}' >&2
        return 1
    fi

    # Normalize the label list ONCE, before the guard: split on commas, trim
    # each name, drop empties, rejoin. The guard and the resolver below must
    # see identical tokens — the guard trimming a copy while the resolver got
    # the raw " agent:rust" made the natural "bug, agent:rust" input pass the
    # guard and then be warn-skipped by resolution: an unrouted create that
    # looked routed.
    if [ -n "$labels" ]; then
        local normalized_labels="" raw_label_name
        local raw_label_names=()
        IFS=',' read -ra raw_label_names <<<"$labels"
        for raw_label_name in "${raw_label_names[@]}"; do
            kendex_trim raw_label_name "$raw_label_name"
            [ -n "$raw_label_name" ] || continue
            normalized_labels="${normalized_labels:+$normalized_labels,}$raw_label_name"
        done
        labels="$normalized_labels"
    fi

    require_agent_routing_label "$labels" "$no_agent_label" || return 1
    # The taxonomy judges label writes only: a create with no labels never
    # reads it, so an unreadable one does not stop a label-less create.
    local declared=""
    if [[ -n "$labels" ]]; then
        declared=$(linear_declared_labels) || return 1
        linear_require_declared_labels "$labels" || return 1
    fi
    require_issue_reach "$description" "$priority" "$review_born" || return 1
    require_issue_header_shape "$description" || return 1

    # --attach: refuse unreadable paths before ANY API call, which is what
    # `--help` promises, so this stays ahead of the resolvers below. Images
    # embed into the description; other files become Linear attachments on
    # the created issue after the create (attachmentCreate needs its id).
    if [ ${#attach_paths[@]} -gt 0 ]; then
        attach_preflight_files "${attach_paths[@]}" || return 1
    fi

    # The first request: the checks above need none, so they refuse first.
    linear_guard_create_team "$team" || return 1

    # The same team id scopes project names, labels and the issue mutation.
    local team_id
    team_id=$(resolve_team_id "$LINEAR_TEAM_TARGET") || return 1

    # Resolve --project and --milestone BEFORE uploading: each can still
    # refuse — an unknown project, a milestone name with no project, an
    # ambiguous one, a failed lookup — and a refusal after the upload strands
    # the asset in Linear storage with no issue referencing it. The ids they
    # yield are what the input below carries.
    local project_id=""
    if [ -n "$project" ]; then
        project_id=$(resolve_project_id "$project" "$team_id" place) || return 1
        if [ -z "$project_id" ]; then
            return 1
        fi
    fi
    local milestone_id=""
    if [ -n "$milestone" ]; then
        milestone_id=$(resolve_milestone_id "$milestone" "$project_id")
        if [ -z "$milestone_id" ]; then
            return 1
        fi
    fi

    # A miss refuses here, before the upload, so an unknown assignee leaves
    # no orphaned asset behind.
    local assignee_id="" delegate_id=""
    if [ -n "$assignee" ]; then
        assignee_id=$(resolve_assignee_id "$assignee") || return 1
    fi
    if [ -n "$delegate" ]; then
        delegate_id=$(resolve_assignee_id "$delegate" Delegate) || return 1
    fi

    # Handle labels (warn + skip on miss per label — EXCEPT agent:* labels:
    # the routing guard's promise is routed-or-refused, so an agent label
    # that fails to resolve, e.g. one declared in LINEAR_AGENT_LABELS but
    # since deleted in Linear, must fail the create rather than silently
    # produce an unrouted issue that already passed the guard. Under a
    # declared label taxonomy every miss refuses: a declared label can be
    # committed before it is created, and skipping it would report success
    # for an issue missing a label its taxonomy requires)
    local label_ids=() applied_labels=""
    if [ -n "$labels" ]; then
        IFS=',' read -ra label_names <<<"$labels"
        for label_name in "${label_names[@]}"; do
            local label_id label_rc=0
            label_id=$(resolve_label_id "$label_name" team-id "$team_id") || label_rc=$?
            case "$label_rc" in
            0)
                label_ids+=("\"$label_id\"")
                applied_labels="${applied_labels:+$applied_labels,}$label_name"
                ;;
            1)
                echo "Warning: Label not found: '$label_name'" >&2
                if [[ "$label_name" == agent:* ]] && [ -n "${LINEAR_AGENT_LABELS:-}" ]; then
                    # Hard-fail only under a declared taxonomy — undeclared repos
                    # keep the historical warn-and-skip for every label.
                    jq -cn --arg label "$label_name" \
                        '{error: ("Agent label failed to resolve in Linear: " + $label + " - refusing to create an issue that would look routed but is not. Create the label in Linear (or fix LINEAR_AGENT_LABELS), then retry.")}' >&2
                    return 1
                fi
                if [ -n "$declared" ]; then
                    linear_label_message declared-missing "$label_name" >&2
                    return 1
                fi
                echo "Skipped label '$label_name' — not found; the create proceeds without it" >&2
                ;;
            *)
                # The lookup failed, so whether the label exists is unknown.
                # Skipping it here is the warn-and-skip path for a label proved
                # absent, which this is not.
                jq -cn --arg label "$label_name" \
                    '{error: ("Label lookup failed for " + $label + " - refusing the create rather than dropping a label that may well exist")}' >&2
                return 1
                ;;
            esac
        done
    fi

    local state_id=""
    if [ -n "$state" ]; then
        state_id=$(resolve_state_id "$state" "$team_id") || return 1
    else
        state_id=$(resolve_backlog_state_id "$LINEAR_TEAM_TARGET" "$team_id") || return 1
    fi

    # Uploads run only after the routing guard and the resolvers above.
    if [ ${#attach_paths[@]} -gt 0 ]; then
        upload_attach_paths "${attach_paths[@]}" || return $?
    fi

    # Build input object - use jq for proper JSON escaping
    # printf, not `echo -n`: `echo -n "-n"` prints nothing, so a title or
    # description of exactly -n/-e/-E became an empty string server-side.
    local escaped_title
    escaped_title=$(printf '%s' "$title" | jq -Rs '.')
    local input_parts=("\"title\": $escaped_title")

    input_parts+=("\"teamId\": \"$team_id\"")

    if [ -n "$description" ]; then
        local escaped_desc due_date
        escaped_desc=$(curl_config_quote "$description") || return 1
        input_parts+=("\"description\": $escaped_desc")
        due_date=$(done_when_due_date "$description") || return 1
        [ -z "$due_date" ] || input_parts+=("\"dueDate\": $due_date")
    fi
    if [ -n "$priority" ]; then
        linear_require_pattern --priority "$priority" '^[0-4]$' "an integer 0-4" || return 1
    fi
    if [ -n "$estimate" ]; then
        linear_require_pattern --estimate "$estimate" '^[0-9]+(\.[0-9]+)?$' "a non-negative number" || return 1
        input_parts+=("\"estimate\": $estimate")
    fi

    # Resolved above, before the attachment upload.
    if [ ${#label_ids[@]} -gt 0 ]; then
        local label_json
        label_json=$(
            IFS=,
            echo "[${label_ids[*]}]"
        )
        input_parts+=("\"labelIds\": $label_json")
    fi

    # Resolved above, before the attachment upload.
    if [ -n "$project_id" ]; then
        input_parts+=("\"projectId\": \"$project_id\"")
    fi

    if [ -n "$state_id" ]; then
        input_parts+=("\"stateId\": \"$state_id\"")
    fi

    # Resolved above, before the attachment upload.
    if [ -n "$assignee_id" ]; then
        input_parts+=("\"assigneeId\": \"$assignee_id\"")
    fi
    if [ -n "$delegate_id" ]; then
        input_parts+=("\"delegateId\": \"$delegate_id\"")
    fi

    # Handle parent (for sub-issues) - resolve identifier to UUID
    if [ -n "$parent" ]; then
        local parent_id
        if ! parent_id=$(resolve_issue_id "$parent") || [ -z "$parent_id" ]; then
            echo "{\"error\": \"Parent issue not found: $parent\"}" >&2
            return 1
        fi
        requested_parent_id="$parent_id"
        input_parts+=("\"parentId\": \"$requested_parent_id\"")
    fi

    # Resolved above, before the attachment upload.
    if [ -n "$milestone_id" ]; then
        input_parts+=("\"projectMilestoneId\": \"$milestone_id\"")
    fi

    # Handle cycle (sprint)
    if [ -n "$cycle" ]; then
        linear_require_pattern --cycle "$cycle" "$LINEAR_UUID_PATTERN" "a cycle UUID" || return 1
        input_parts+=("\"cycleId\": \"$cycle\"")
    fi

    if [[ ${#label_ids[@]} -gt 0 ]]; then
        local priority_labels
        priority_labels=$(jq -cn --arg labels "$applied_labels" '$labels | split(",")') || return 1
        priority=$(linear_issue_priority "$priority" 0 "$priority_labels" "$description")
    fi
    [[ -z "$priority" ]] || input_parts+=("\"priority\": $priority")

    local input_json
    input_json=$(
        IFS=,
        echo "{${input_parts[*]}}"
    )

    local mutation="
    mutation CreateIssue(\$input: IssueCreateInput!) {
        issueCreate(input: \$input) {
            success
            issue {
                $ISSUE_RETURN_FIELDS
            }
        }
    }"

    local result
    result=$(graphql_query "$mutation" "{\"input\": $input_json}")
    # graphql_query treats any HTTP-200 payload as a completed request — a
    # payload-level rejection (issueCreate.success == false) must fail HERE,
    # before anything downstream claims a created issue or attaches uploads
    # to whatever object a failed payload happened to include.
    if [ "$(echo "$result" | jq -r '.issueCreate.success // false')" != "true" ]; then
        echo "$result" | jq -c '{error: "issueCreate was rejected (success != true) - no issue was created; uploaded files (if any) were not attached", data: (.issueCreate // {})}' >&2
        return 1
    fi
    local created_issue
    created_issue=$(echo "$result" | jq '.issueCreate.issue // empty')
    if [[ -n "$requested_parent_id" ]]; then
        if [[ -z "$created_issue" || "$created_issue" = "null" ]]; then
            jq -nc --arg parent "$parent" \
                '{error: "Issue created but response omitted issue object; cannot verify requested parent " + $parent}' >&2
            return 1
        fi

        local created_parent_id
        created_parent_id=$(echo "$created_issue" | jq -r '.parent.id // empty')
        if [ "$created_parent_id" != "$requested_parent_id" ]; then
            local child_issue_id
            child_issue_id=$(echo "$created_issue" | jq -r '.id // empty')
            if [ -z "$child_issue_id" ]; then
                jq -nc --arg parent "$parent" \
                    '{error: "Issue created but response omitted child id; cannot verify requested parent " + $parent}' >&2
                return 1
            fi

            local parent_fix_mutation="
            mutation EnsureIssueParent(\$id: String!, \$input: IssueUpdateInput!) {
                issueUpdate(id: \$id, input: \$input) {
                    success
                    issue {
                        $ISSUE_RETURN_FIELDS
                    }
                }
            }"
            local parent_fix_variables
            parent_fix_variables=$(jq -cn --arg id "$child_issue_id" --arg parentId "$requested_parent_id" \
                '{id: $id, input: {parentId: $parentId}}')
            local parent_fix_result
            if ! parent_fix_result=$(graphql_query "$parent_fix_mutation" "$parent_fix_variables"); then
                jq -nc --arg child "$child_issue_id" --arg parent "$parent" \
                    '{error: "Issue " + $child + " was created, but Linear did not attach parent " + $parent + " during create and the follow-up repair failed"}' >&2
                return 1
            fi

            local updated_issue
            updated_issue=$(echo "$parent_fix_result" | jq '.issueUpdate.issue // empty')
            local updated_parent_id
            updated_parent_id=$(echo "$updated_issue" | jq -r '.parent.id // empty')
            if [ "$updated_parent_id" != "$requested_parent_id" ]; then
                jq -nc --arg child "$child_issue_id" --arg parent "$parent" \
                    '{error: "Issue " + $child + " was created, but parent " + $parent + " could not be verified after follow-up repair"}' >&2
                return 1
            fi

            result=$(echo "$parent_fix_result" | jq -c '{issueCreate: {success: (.issueUpdate.success // false), issue: .issueUpdate.issue}}')
            created_issue="$updated_issue"
        fi
    fi
    # Non-image --attach files: attachmentCreate against the created issue.
    # The issue already exists here, so a failure must surface the created
    # identifier AND exit non-zero — never a zero exit with a silent gap.
    local attach_failed=0
    if [ ${#attach_pending[@]} -gt 0 ]; then
        if [[ -n "$created_issue" && "$created_issue" != "null" ]]; then
            local created_uuid created_identifier
            created_uuid=$(echo "$created_issue" | jq -r '.id // empty')
            created_identifier=$(echo "$created_issue" | jq -r '.identifier // empty')
            apply_pending_attachments "$created_uuid" "$created_identifier" \
                "${attach_pending[@]}" || attach_failed=$?
        else
            echo '{"error": "Issue was created but the response omitted the issue object; uploaded files could not be attached", "partial": true}' >&2
            attach_failed=1
        fi
    fi
    local normalized
    normalized=$(normalize_mutation_response "$result" "issueCreate" "issue")
    # The create response is the immediate proof that each non-image record
    # landed. Report the requested count and, when
    # every attachmentCreate succeeded, the records themselves; a partial
    # failure leaves the list empty rather than claiming a missing record.
    local attach_record_count=${#attach_pending[@]}
    if [ "$attach_record_count" -gt 0 ]; then
        local created_attachments='[]'
        local created_pending
        created_pending=$(pending_attachments_json "${attach_pending[@]}") || return 1
        [ "$attach_failed" != "0" ] || created_attachments="$created_pending"
        # Pretty, like normalize_mutation_response: the create response has one
        # shape whether or not --attach was passed.
        normalized=$(echo "$normalized" | jq --argjson count "$attach_record_count" \
            --argjson attachments "$created_attachments" \
            '. + {attachments_requested: $count, attachments: $attachments}') || return 1
        if [ "$attach_failed" -ne 0 ]; then
            normalized=$(jq --argjson pending "$created_pending" \
                '. + {success: false, partial: true, pending_attachments: $pending}' <<<"$normalized") || return "$attach_failed"
        fi
    fi
    # --format=ids mirrors the query-command contract: print ONLY the created
    # identifier (one per line, nothing else) so workflows can capture it
    # deterministically. Any other/absent format keeps the default JSON output.
    if [[ "$output_format" == "ids" && "$attach_failed" == "0" ]]; then
        echo "$normalized" | jq -r '.identifier // empty'
    else
        echo "$normalized"
    fi
    return "$attach_failed"
}

pending_issue_descendants() {
    local issue_result="$1" issue_id
    local frontier next_frontier child_parent children descendants seen
    issue_id=$(jq -r '.issue.identifier' <<<"$issue_result") || return 1
    # Terminal ancestors can still contain open work. Keep every unfiltered
    # frontier until the whole subtree is read, as dependencies.md requires.
    frontier="$issue_id"
    descendants='[]'
    seen=$(jq -c '[.issue.identifier]' <<<"$issue_result") || return 1
    while [ -n "$frontier" ]; do
        next_frontier=""
        while IFS= read -r child_parent; do
            children=$(list_children "$child_parent") || return 1
            children=$(jq -c --argjson seen "$seen" \
                '.issue.children.nodes | map({id: .identifier, state_type: .state.type})
                | unique_by(.id) | map(select(.id as $id | $seen | index($id) | not))' <<<"$children") || return 1
            descendants=$(jq -c --argjson children "$children" '. + $children' <<<"$descendants") || return 1
            seen=$(jq -c --argjson children "$children" '. + ($children | map(.id))' <<<"$seen") || return 1
            children=$(jq -r '.[].id' <<<"$children") || return 1
            if [ -n "$children" ]; then
                next_frontier="${next_frontier:+$next_frontier$'\n'}$children"
            fi
        done <<<"$frontier"
        frontier="$next_frontier"
    done
    jq -r "$STATE_TYPE_CLOSED_JQ"'.[] | select(.state_type | state_type_closed | not) | .id' <<<"$descendants"
}

# Assign in the caller's shell so command substitution cannot trim the body.
read_stored_issue_description() {
    local body_with_sentinel
    body_with_sentinel=$(jq -r '(.issue.description // "") + "."' <<<"$1") || return 1
    printf -v "$2" '%s' "${body_with_sentinel%.}"
}

# Only the actual target state and body can establish that the batch is safe.
require_bulk_deadline_fields() {
    local id="$1" issue_result="$2" state="$3" description_set="$4"
    if ! jq -e --arg state "$state" --argjson description_set "$description_set" "$LINEAR_WORKFLOW_ROLES_JQ"'
        def nonempty: type == "string" and length > 0;
        .issue
        | ($state != "" or ((.state.name | nonempty) and (.state.type | nonempty)))
          and ($description_set
            or ($state == "" and (issue_matches_role("verifying") | not))
            or (has("description") and (.description | type | IN("string", "null"))))
          and (workflow_scope == "" or (.team.id | nonempty))' <<<"$issue_result" >/dev/null; then
        jq -cn --arg issue "$id" '
            {error: "bulk-deadline-input-unreadable", issue: $issue,
             fix: "Read the issue state, team and description before retrying."}' >&2
        return 1
    fi
}

# Judge an update's resulting state and body before it can write or upload.
# A relative deadline on an open merge-triggered box needs the caller's merge time.
require_verifying_merge_stamp() {
    local issue_result="$1" description="$2" parsed="${3-}" state="${4-}" state_type="${5-}"
    local verifying
    verifying=$(jq -r --arg name "$state" --arg type "$state_type" "$LINEAR_WORKFLOW_ROLES_JQ"'
        .issue | if $name != "" then .state = {$name, $type} else . end
        | issue_matches_role("verifying")' <<<"$issue_result") || return 1
    [[ "$verifying" == true ]] || return 0
    if [[ -z "$parsed" ]]; then
        parsed=$(done_when_parse "$description" '[]') || return 1
    fi

    local boxes
    boxes=$(jq -c '[.errors[].box] as $invalid
        | [.boxes[] | select(.post_merge and (.checked | not) and .retired == null
            and .trigger_kind == "merge" and .deadline_hours != null and .deadline_end == null)
          | .number | select(. as $number | ($invalid | index($number)) == null)]' <<<"$parsed") || return 1
    [[ "$boxes" != '[]' ]] || return 0
    jq -c --argjson boxes "$boxes" \
        '{error: "post-merge-timestamp-required", issue: .issue.identifier, boxes: $boxes,
          fix: "Pass --post-merge-at with the UTC merge or push timestamp."}' <<<"$issue_result" >&2
    return 1
}

# Both update routes use the description that will be written. Completion can
# therefore tick verified boxes and set Done in one mutation, without a bypass.
# FLT-1168 reached update from Verifying with an open post-merge box.
resolve_issue_update_state() {
    local issue_result="$1" state="$2" description="$3" state_role="${4:-}"
    local check_merge_stamp="${5:-false}" expected_type="" expected
    if [[ -n "$state_role" ]]; then
        expected=$(jq -ce --arg role "$state_role" "$LINEAR_WORKFLOW_ROLES_JQ"'
            .issue | record_workflow_roles.states[$role]' <<<"$issue_result") || return 1
        expected_type=$(jq -er '.type' <<<"$expected") || return 1
        [[ -n "$state" ]] || state=$(jq -er '.name' <<<"$expected") || return 1
    fi
    local issue_id team_id resolved parsed open_boxes missing_evidence_boxes outside_lines errors state_type closing pending_children
    issue_id=$(jq -r '.issue.identifier' <<<"$issue_result") || return 1
    team_id=$(jq -r '.issue.team.id // empty' <<<"$issue_result") || return 1
    if [ -z "$team_id" ]; then
        jq -cn --arg issue "$issue_id" '{error: ("Issue team id missing: " + $issue)}' >&2
        return 1
    fi
    if ! resolved=$(resolve_state_id "$state" "$team_id" raw) && [[ -z "$expected_type" ]]; then
        return 1
    fi
    state_type=$(jq -r '.type // empty' <<<"$resolved") || return 1
    if [[ -n "$expected_type" && "$state_type" != "$expected_type" ]]; then
        jq -cn --arg issue "$issue_id" --arg team "$team_id" --arg state "$state" \
            --arg expected "$expected_type" --arg actual "$state_type" \
            '{error: "workflow-state-type", issue: $issue, team_id: $team, state: $state,
              expected_type: $expected, actual_type: (if $actual == "" then null else $actual end)}' >&2
        return 1
    fi
    # Every closing type but completed (Canceled, Duplicate) closes the parent
    # without judging its children; completed is held by its checklist below.
    closing=$(jq -r "$STATE_TYPE_CLOSED_JQ"'(.type // "") | state_type_closed and . != "completed"' <<<"$resolved") || return 1
    if [ "$closing" = true ]; then
        pending_children=$(pending_issue_descendants "$issue_result") || return 1
        if [ -n "$pending_children" ]; then
            if [[ "$state_role" == canceled ]]; then
                jq -cn --arg issue "$issue_id" --arg children "$pending_children" \
                    '{error: "supersession-children", issue: $issue, children: ($children | split("\n")),
                      remedy: "Disposition the open children before retrying completion."}' >&2
            else
                printf 'linear: refused=open-children issue=%s children=%s fix=detach-or-cancel-children\n' "$issue_id" "${pending_children//$'\n'/,}" >&2
                printf 'Keep a child with issues update CHILD --remove-parent, or authorize, comment and cancel each child before its parent.\n' >&2
            fi
            return 1
        fi
    fi
    parsed=$(done_when_parse "$description" '[]') || return 1
    if [[ "$check_merge_stamp" == true ]]; then
        require_verifying_merge_stamp "$issue_result" "$description" "$parsed" "$state" "$state_type" || return 1
    fi
    # The completion answer `issues complete` reads decides; the keys below
    # only name its cause.
    if ! jq -e '.completion_state == "Done"' <<<"$parsed" >/dev/null; then
        open_boxes=$(jq -c '[.boxes[] | select(.checked | not) | .number]' <<<"$parsed") || return 1
        missing_evidence_boxes=$(jq -c '.missing_evidence_boxes' <<<"$parsed") || return 1
        outside_lines=$(jq -c '[.outside_boxes[] | select(.checked | not) | .line]' <<<"$parsed") || return 1
        if [ -z "$state_type" ]; then
            printf 'linear: refused=state-type-unavailable issue=%s state=%s\n' "$issue_id" "$state" >&2
            return 1
        fi
        if [ "$state_type" = completed ]; then
            if [ "$open_boxes" != '[]' ]; then
                printf 'linear: refused=done-when-open issue=%s open_boxes=%s fix=issues complete\n' "$issue_id" "$open_boxes" >&2
                return 1
            fi
            if [ "$missing_evidence_boxes" != '[]' ]; then
                printf 'linear: refused=done-when-evidence issue=%s missing_evidence_boxes=%s fix=issues complete\n' "$issue_id" "$missing_evidence_boxes" >&2
                return 1
            fi
            if [ "$outside_lines" != '[]' ]; then
                printf 'linear: refused=done-when-outside issue=%s outside_lines=%s fix=issues complete\n' "$issue_id" "$outside_lines" >&2
                return 1
            fi
            errors=$(jq -c '.errors' <<<"$parsed") || return 1
            printf 'linear: refused=post-merge-checklist issue=%s errors=%s fix=issues complete\n' "$issue_id" "$errors" >&2
            return 1
        fi
    fi
    jq -r '.id' <<<"$resolved"
}

# Uploads use this same content-type classifier when deciding which files
# append embeds to the description rather than creating separate attachments.
issue_description_write() {
    local description_set="$1" content_type path
    shift
    if [ "$description_set" = true ]; then
        printf 'true\n'
        return 0
    fi
    for path in "$@"; do
        content_type=$(attach_upload_content_type "$path") || return 1
        case "$content_type" in
        image/*) printf 'true\n'; return 0 ;;
        esac
    done
    printf 'false\n'
}

# Linear's GitHub sync propagates description writes to the linked issue.
# Classify the internal write read without extending the public bundle format.
require_unsynced_description() {
    local issue_id="$1" issue_result="$2" description_write="$3" consent="$4" formatted links
    [[ "$description_write" == true && "$consent" == false ]] || return 0
    formatted=$(jq -c '{github_sync: [(.issue.syncedWith // [])[] | (.metadata // {})
        | select(.owner and .repo and .number)
        | "\(.owner | ascii_downcase)/\(.repo | ascii_downcase)#\(.number)"]}' <<<"$issue_result") || return 1
    links=$(jq -r '(.github_sync // []) | join(",")' <<<"$formatted") || return 1
    if [ -n "$links" ]; then
        printf 'linear: refused=synced-description issue=%s github=%s override=--synced-description\n' "$issue_id" "$links" >&2
        return 1
    fi
}

update_issue() {
    write_issue_update false "" "$@"
}

# The one merge time every post-merge writer reads: the merged pull request's
# mergedAt, in the UTC form the Done-when parser judges deadlines against.
require_post_merge_stamp() {
    jq -en --arg stamp "$1" '
        $stamp | select(test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$"))
        | fromdateiso8601 | select(todateiso8601 == $stamp)' >/dev/null 2>&1 || {
        jq -cn '{error: "post-merge-timestamp", option: "--post-merge-at"}' >&2
        return 1
    }
}

write_issue_update() {
    # Composite actions resolve their role transition before any dependent
    # comment or field write. Literal updates resolve it below as usual.
    local completing="$1" state_id="$2" issue_id="$3"
    shift 3
    local merge_at=""

    local state=""
    local labels=""
    local title=""
    local description=""
    local description_set="false"
    local description_file=""
    local synced_description="false"
    local project=""
    local priority=""
    local assignee=""
    local parent=""
    local remove_parent="false"
    local milestone=""
    local cycle=""
    local clear_cycle="false"
    local estimate=""
    local clear_estimate="false"
    local clear_labels="false"
    local clear_assignee="false"
    local delegate="" clear_delegate="false"
    local sort_order=""
    local output_format=""
    local attach_paths=()
    local attach_pending=()
    local attach_uploaded="" attach_uploaded_set=false

    while [[ $# -gt 0 ]]; do
        case "$1" in
        --attach-uploaded | --attach-uploaded=*)
            # One retained file per call: a second would silently replace the first.
            if [ "$attach_uploaded_set" = true ]; then
                echo '{"code":"ATTACH_UPLOADED_INVALID","error":"--attach-uploaded may be given once; merge retained arrays into one file"}' >&2
                return 1
            fi
            if [[ "$1" == --attach-uploaded=* ]]; then
                attach_uploaded="${1#*=}"
                shift
            elif [ -z "${2-}" ]; then
                echo '{"code":"ATTACH_UPLOADED_INVALID","error":"--attach-uploaded requires a JSON array file"}' >&2
                return 1
            else
                attach_uploaded="$2"
                shift 2
            fi
            attach_uploaded_set=true
            ;;
        --attach)
            if [ -z "${2-}" ]; then
                echo '{"error": "--attach requires a path argument"}' >&2
                return 1
            fi
            attach_paths+=("$2")
            shift 2
            ;;
        --attach=*)
            attach_paths+=("${1#*=}")
            shift
            ;;
        --format)
            output_format="$2"
            shift 2
            ;;
        --format=*)
            output_format="${1#--format=}"
            shift
            ;;
        --state | --status)
            state="$2"
            shift 2
            ;;
        --state=* | --status=*)
            state="${1#*=}"
            shift
            ;;
        --labels | --label)
            labels="${labels:+$labels,}$2"
            shift 2
            ;;
        --labels=* | --label=*)
            labels="${labels:+$labels,}${1#*=}"
            shift
            ;;
        --title)
            title="$2"
            shift 2
            ;;
        --title=*)
            title="${1#*=}"
            shift
            ;;
        --description)
            description="$2"
            description_set="true"
            shift 2
            ;;
        --description=*)
            description="${1#*=}"
            description_set="true"
            shift
            ;;
        --synced-description)
            synced_description="true"
            shift
            ;;
        --description-file)
            description_file="$2"
            shift 2
            ;;
        --description-file=*)
            description_file="${1#*=}"
            shift
            ;;
        --project)
            project="$2"
            shift 2
            ;;
        --project=*)
            project="${1#*=}"
            shift
            ;;
        --parent)
            parent="$2"
            shift 2
            ;;
        --parent=*)
            parent="${1#*=}"
            shift
            ;;
        --remove-parent)
            remove_parent="true"
            shift
            ;;
        --milestone)
            milestone="$2"
            shift 2
            ;;
        --milestone=*)
            milestone="${1#*=}"
            shift
            ;;
        --priority)
            priority="$2"
            shift 2
            ;;
        --priority=*)
            priority="${1#*=}"
            shift
            ;;
        --estimate)
            estimate="$2"
            shift 2
            ;;
        --estimate=*)
            estimate="${1#*=}"
            shift
            ;;
        --clear-estimate)
            clear_estimate="true"
            shift
            ;;
        --clear-assignee)
            clear_assignee="true"
            shift
            ;;
        --clear-delegate)
            clear_delegate="true"
            shift
            ;;
        --clear-labels)
            clear_labels="true"
            shift
            ;;
        --assignee)
            assignee="$2"
            shift 2
            ;;
        --assignee=*)
            assignee="${1#*=}"
            shift
            ;;
        --delegate)
            delegate="$2"
            shift 2
            ;;
        --delegate=*)
            delegate="${1#*=}"
            shift
            ;;
        --cycle)
            cycle="$2"
            shift 2
            ;;
        --cycle=*)
            cycle="${1#*=}"
            shift
            ;;
        --clear-cycle)
            clear_cycle="true"
            shift
            ;;
        --sort-order)
            sort_order="$2"
            shift 2
            ;;
        --sort-order=*)
            sort_order="${1#*=}"
            shift
            ;;
        --post-merge-at)
            linear_require_option_value "$@" || return 1
            merge_at="$2"
            require_post_merge_stamp "$merge_at" || return 1
            shift 2
            ;;
        --post-merge-at=*)
            merge_at="${1#*=}"
            require_post_merge_stamp "$merge_at" || return 1
            shift
            ;;
        --)
            shift
            break
            ;;
        -*)
            echo "{\"error\": \"Unknown option: $1. Run --help for valid options.\"}" >&2
            return 1
            ;;
        *) break ;;
        esac
    done

    if [[ "$description_set" == "true" && -n "$description_file" ]]; then
        echo '{"error": "--description and --description-file are mutually exclusive"}' >&2
        return 1
    fi
    if [[ -n "$description_file" ]]; then
        read_description_file "$description_file"
        description_set="true"
    fi

    # Caller-retained pending_attachments are ordinary input. Capture the
    # entire array before any API work, then consume only that captured value.
    if [ "$attach_uploaded_set" = true ]; then
        local retained_queue retained_entry
        if [[ ! -f "$attach_uploaded" || ! -r "$attach_uploaded" ]] ||
            ! retained_queue=$(jq -ers '
                def field: type == "string" and length > 0 and (explode | all(. != 0 and . != 9 and . != 10 and . != 13));
                if length == 1 and (.[0] | type == "array" and length > 0 and all(.[];
                    type == "object" and keys == ["repo_path", "url"]
                    and (.repo_path | field) and (.url | field
                        and startswith("https://uploads.linear.app/")
                        and length > ("https://uploads.linear.app/" | length)
                        and (test("[?#]") | not))))
                then .[0] | map(.url + "\t" + .repo_path) | join("\n")
                else error("invalid retained attachment array") end' -- "$attach_uploaded" 2>/dev/null); then
            jq -cn --arg path "$attach_uploaded" \
                '{code: "ATTACH_UPLOADED_INVALID", path: $path, error: "--attach-uploaded requires a readable nonempty array of {url, repo_path} pairs with unsigned uploads.linear.app URLs and no queue delimiters"}' >&2
            return 1
        fi
        while IFS= read -r retained_entry; do
            attach_pending+=("$retained_entry")
        done <<<"$retained_queue"
    fi
    # --attach: refuse unreadable paths before any API call.
    if [ ${#attach_paths[@]} -gt 0 ]; then
        attach_preflight_files "${attach_paths[@]}" || return 1
    fi
    linear_guard_issue_team update "$issue_id" || return 1
    local check_merge_stamp=false
    if [[ "$completing" == false && -z "$state_id" && -z "$merge_at" ]]; then
        check_merge_stamp=true
    fi
    if [[ "$check_merge_stamp" == true || "$output_format" == safe || "$output_format" == compact ]]; then
        linear_scope_workflow_roles || return 1
    fi

    local input_parts=()

    # Get issue to find its team for state and label lookup - use raw format
    local issue_result
    issue_result=$(get_issue "$issue_id" --format=raw) || return 1
    local description_write
    description_write=$(issue_description_write "$description_set" ${attach_paths[@]+"${attach_paths[@]}"}) || return 1
    local stored_description=""
    if [[ "$check_merge_stamp" == true || "$description_write" == true || "$completing" == true ||
        -n "$state" || -n "$merge_at" || ${#LINEAR_TAXONOMY_RENDERS[@]} -gt 0 ]]; then
        read_stored_issue_description "$issue_result" stored_description || return 1
    fi
    # Judge an owner action line against the stored body it was placed on.
    if [[ "$description_set" == true ]]; then
        require_issue_header_shape "$description" "$stored_description" || return 1
    fi
    # A date counted from the merge is written with its end in the body, so a
    # later write without the merge time still sees the check that set it.
    if [ -n "$merge_at" ]; then
        local materialize_from="$stored_description" materialized
        [ "$description_set" != true ] || materialize_from="$description"
        materialized=$(done_when_materialize "$materialize_from" "$merge_at") || return 1
        if [ -n "$materialized" ]; then
            description="${materialized%.}"
            description_set=true
            description_write=true
        fi
    fi
    require_unsynced_description "$issue_id" "$issue_result" "$description_write" "$synced_description" || return 1
    local team_name team_id
    team_name=$(echo "$issue_result" | jq -r '.issue.team.name // empty')
    # The issue names its own team by id: a state resolves under that id, never
    # through a name lookup that a team key can make ambiguous.
    team_id=$(echo "$issue_result" | jq -r '.issue.team.id // empty')
    # The scope a milestone name resolves in when --project is absent: the
    # issue is already in a project, and asking for --project to name the one
    # it is in would move it to satisfy a lookup.
    local issue_project_id
    issue_project_id=$(echo "$issue_result" | jq -r '.issue.project.id // empty')

    local effective_description="$stored_description"
    [[ "$description_set" != true ]] || effective_description="$description"
    if [[ -n "$state" ]]; then
        state_id=$(resolve_issue_update_state "$issue_result" "$state" "$effective_description" "" "$check_merge_stamp") || return 1
    elif [[ "$check_merge_stamp" == true ]]; then
        require_verifying_merge_stamp "$issue_result" "$effective_description" || return 1
    fi
    [[ -z "$state_id" ]] || input_parts+=("\"stateId\": \"$state_id\"")

    # Same rule as the label resolution below, applied to the pure argument
    # check: a combination that can only be refused must be refused before any
    # upload, or the refusal strands the uploaded asset in Linear storage.
    if [ "$clear_assignee" = "true" ] && [ -n "$assignee" ]; then
        echo '{"error": "Use either --assignee or --clear-assignee"}' >&2
        return 1
    fi
    if [ "$clear_delegate" = "true" ] && [ -n "$delegate" ]; then
        echo '{"error": "Use either --delegate or --clear-delegate"}' >&2
        return 1
    fi
    if [ "$clear_labels" = "true" ] && [ -n "$labels" ]; then
        echo '{"error": "Use either --labels <names> or --clear-labels, not both"}' >&2
        return 1
    fi
    # Resolved before the attachment upload below, for the reason the label
    # resolution states: an unknown project, a milestone name with no project,
    # an ambiguous one and a failed lookup all still refuse, and a refusal
    # after the upload strands the asset in Linear storage.
    local project_id=""
    if [ -n "$project" ]; then
        issue_project_id "$project" "$team_id" "$issue_id" || return 1
        project_id="$ISSUE_PROJECT_ID"
    fi
    local milestone_id=""
    if [ -n "$milestone" ]; then
        milestone_id=$(resolve_milestone_id "$milestone" "${project_id:-$issue_project_id}")
        if [ -z "$milestone_id" ]; then
            return 1
        fi
    fi

    # Resolve --labels BEFORE any attachment upload: an unresolvable label
    # refuses the whole update below, and an upload done first would strand
    # orphaned assets in Linear storage (the create path pre-resolves its
    # refusal-capable labels for the same reason).
    local resolved_label_json=""
    if [ "$clear_labels" != "true" ] && [ -n "$labels" ]; then
        if [ -z "$team_name" ]; then
            jq -cn --arg issue "$issue_id" '{error: ("Issue team missing: " + $issue)}' >&2
            return 1
        fi
        # Activation and unblock reach here too. Both rebuild the set from
        # the issue's own labels, keeping labels they do not apply or remove.
        local kept_labels
        kept_labels=$(jq -c '[.issue.labels.nodes[]?.name]' <<<"$issue_result") || return 1
        linear_require_declared_labels "$labels" "$kept_labels" || return 1
        IFS=',' read -ra label_names <<<"$labels"
        local label_ids=()
        for label_name in "${label_names[@]}"; do
            local label_id label_rc=0
            # --labels replaces the whole set, so neither a miss nor a failed
            # lookup may drop a name and send a partial replacement.
            label_id=$(resolve_label_id "$label_name" team-name "$team_name") || label_rc=$?
            if [ "$label_rc" = 1 ]; then
                jq -cn --arg team "$team_name" --arg label "$label_name" \
                    '{error: ("Label not found for team " + ($team | tojson) + ": " + ($label | tojson))}' >&2
            fi
            [ "$label_rc" = 0 ] || return 1
            label_ids+=("\"$label_id\"")
        done
        if [ ${#label_ids[@]} -eq 0 ]; then
            jq -cn --arg labels "$labels" \
                '{error: ("No requested label resolved (" + $labels + ") - refusing to send an empty label set, which would clear every label on the issue. Use --clear-labels to do that deliberately.")}' >&2
            return 1
        fi
        resolved_label_json=$(
            IFS=,
            echo "[${label_ids[*]}]"
        )
    fi

    # A miss refuses here, before the upload, so an unknown assignee leaves
    # no orphaned asset behind.
    local assignee_id="" delegate_id=""
    if [ -n "$assignee" ]; then
        assignee_id=$(resolve_assignee_id "$assignee") || return 1
    fi
    if [ -n "$delegate" ]; then
        delegate_id=$(resolve_assignee_id "$delegate" Delegate) || return 1
    fi

    # Upload --attach files. Image embeds append to the description being
    # written; when this update does not itself rewrite the description,
    # seed it from the issue's current one so the embed is an append, not a
    # wipe. Non-images queue for attachmentCreate after the update.
    if [ ${#attach_paths[@]} -gt 0 ]; then
        if [[ "$description_set" == false && "$description_write" == true ]]; then
            description="$stored_description"
        fi
        upload_attach_paths "${attach_paths[@]}" || return $?
    fi

    if [ -n "$title" ]; then
        local escaped_title
        escaped_title=$(printf '%s' "$title" | jq -Rs '.')
        input_parts+=("\"title\": $escaped_title")
    fi
    # An owner close can clear the last description line. Empty means clear
    # only when the caller supplied it; attachment embeds also write a body.
    local due_date=""
    if [[ "$description_set" == "true" || -n "$description" ]]; then
        local escaped_desc
        escaped_desc=$(curl_config_quote "$description") || return 1
        input_parts+=("\"description\": $escaped_desc")
        due_date=$(done_when_due_date "$description" "$merge_at") || return 1
        if [[ -z "$due_date" && -n "$stored_description" ]]; then
            local previous_due_date
            previous_due_date=$(done_when_due_date "$stored_description" "$merge_at") || return 1
            # Clear only a date previously supplied by an open check.
            [ -z "$previous_due_date" ] || due_date=null
        fi
    elif [[ "$completing" == true || -n "$merge_at" ]]; then
        due_date=$(done_when_due_date "$stored_description" "$merge_at") || return 1
    fi
    [ -z "$due_date" ] || input_parts+=("\"dueDate\": $due_date")
    if [ -n "$priority" ]; then
        linear_require_pattern --priority "$priority" '^[0-4]$' "an integer 0-4" || return 1
    fi

    # Handle estimate. Real estimates are 1-5; Linear represents "no estimate" as
    # null. Clear the estimate via --clear-estimate or the --estimate 0 alias
# (this keeps coordination-only parents out of the estimate-0 format).
    if [ "$clear_estimate" = "true" ] && [ -n "$estimate" ] && [ "$estimate" != "0" ]; then
        echo '{"error": "Use either --estimate <1-5> or --clear-estimate, not both"}' >&2
        return 1
    elif [ "$clear_estimate" = "true" ] || [ "$estimate" = "0" ]; then
        input_parts+=("\"estimate\": null")
    elif [ -n "$estimate" ]; then
        if [[ "$estimate" =~ ^[1-5]$ ]]; then
            input_parts+=("\"estimate\": $estimate")
        else
            echo '{"error": "Invalid --estimate: must be an integer 1-5 (use 0 or --clear-estimate to unset)"}' >&2
            return 1
        fi
    fi

    # Sort order only meaningful on parent/standalone issues (sub-issues render under parent)
    if [ -n "$sort_order" ]; then
        local parent_id
        parent_id=$(echo "$issue_result" | jq -r '.issue.parent.identifier // empty')
        if [ -n "$parent_id" ]; then
            echo "WARN: $issue_id is a sub-issue of $parent_id — sort order has no effect on sub-issues" >&2
        fi
        linear_require_pattern --sort-order "$sort_order" '^-?[0-9]+(\.[0-9]+)?$' "a number" || return 1
        input_parts+=("\"sortOrder\": $sort_order")
    fi

    # --labels REPLACES the issue's label set, so a name that does not become an
    # id is not a skipped label — it is a label removed from the issue. A failed
    # lookup (rc 2) leaves that unknowable, and resolving nothing at all would
    # send an empty array, stripping every label while reporting success.
    # --clear-labels is the only way to ask for that.
    if [ "$clear_labels" = "true" ]; then
        # The --labels conflict was refused before the upload, above.
        input_parts+=("\"labelIds\": []")
    elif [ -n "$labels" ]; then
        # Resolved (or refused) above, before the attachment upload.
        input_parts+=("\"labelIds\": $resolved_label_json")
    fi

    # Resolved above, before the attachment upload.
    if [ -n "$project_id" ]; then
        input_parts+=("\"projectId\": \"$project_id\"")
    fi

    # Resolved above, before the attachment upload.
    if [ -n "$assignee_id" ]; then
        input_parts+=("\"assigneeId\": \"$assignee_id\"")
    fi
    if [ -n "$delegate_id" ]; then
        input_parts+=("\"delegateId\": \"$delegate_id\"")
    fi
    if [ "$clear_assignee" = "true" ]; then
        input_parts+=('"assigneeId": null')
    fi
    if [ "$clear_delegate" = "true" ]; then
        input_parts+=('"delegateId": null')
    fi

    # Handle parent (set or remove) - resolve identifier to UUID
    if [ "$remove_parent" = "true" ]; then
        input_parts+=("\"parentId\": null")
    elif [ -n "$parent" ]; then
        local parent_id
        parent_id=$(resolve_issue_id "$parent")
        if [ -z "$parent_id" ]; then
            echo "{\"error\": \"Parent issue not found: $parent\"}" >&2
            return 1
        fi
        input_parts+=("\"parentId\": \"$parent_id\"")
    fi

    # Resolved above, before the attachment upload.
    if [ -n "$milestone_id" ]; then
        input_parts+=("\"projectMilestoneId\": \"$milestone_id\"")
    fi

    # Handle cycle (sprint)
    if [ "$clear_cycle" = "true" ] && [ -n "$cycle" ]; then
        echo '{"error": "Use either --cycle or --clear-cycle, not both"}' >&2
        return 1
    elif [ "$clear_cycle" = "true" ]; then
        input_parts+=("\"cycleId\": null")
    elif [ -n "$cycle" ]; then
        linear_require_pattern --cycle "$cycle" "$LINEAR_UUID_PATTERN" "a cycle UUID" || return 1
        input_parts+=("\"cycleId\": \"$cycle\"")
    fi

    if [ ${#input_parts[@]} -eq 0 ] && [ -z "$priority" ] && [ ${#attach_pending[@]} -eq 0 ]; then
        echo '{"error": "No update options provided"}' >&2
        return 1
    fi

    # Attach-only update (non-image --attach, no field changes): there is
    # nothing to send through issueUpdate, so skip the mutation and only
    # create the attachments against the resolved issue.
    if [ ${#input_parts[@]} -eq 0 ] && [ -z "$priority" ]; then
        local attach_only_uuid attach_only_identifier attach_only_url
        attach_only_uuid=$(echo "$issue_result" | jq -r '.issue.id // empty')
        attach_only_identifier=$(echo "$issue_result" | jq -r '.issue.identifier // empty')
        attach_only_url=$(echo "$issue_result" | jq -r '.issue.url // empty')
        local attach_only_failed=0
        apply_pending_attachments "$attach_only_uuid" "$attach_only_identifier" \
            "${attach_pending[@]}" || attach_only_failed=$?
        local attachments_json='[]'
        local pending_json
        pending_json=$(pending_attachments_json "${attach_pending[@]}") || return 1
        [ "$attach_only_failed" != "0" ] || attachments_json="$pending_json"
        jq -cn --arg identifier "$attach_only_identifier" --arg url "$attach_only_url" \
            --argjson ok "$([ "$attach_only_failed" = "0" ] && echo true || echo false)" \
            --argjson count "${#attach_pending[@]}" \
            --argjson attachments "$attachments_json" \
            --argjson pending "$pending_json" \
            '{success: $ok, identifier: $identifier, url: (if $url == "" then null else $url end), attachments_requested: $count, attachments: $attachments}
             + (if $ok then {} else {partial: true, pending_attachments: $pending} end)'
        return "$attach_only_failed"
    fi

    if [[ "$clear_labels" != true && ${#LINEAR_TAXONOMY_RENDERS[@]} -gt 0 ]]; then
        local priority_labels current_priority
        priority_labels=$(jq -c --arg labels "$labels" '
            if $labels == "" then [.issue.labels.nodes[]?.name] else $labels | split(",") end' <<<"$issue_result") || return 1
        current_priority=$(jq -r '.issue.priority // 0' <<<"$issue_result") || return 1
        [[ "$description_set" != true && -z "$description" ]] || effective_description="$description"
        priority=$(linear_issue_priority "$priority" "$current_priority" "$priority_labels" "$effective_description")
    fi
    [[ -z "$priority" ]] || input_parts+=("\"priority\": $priority")

    local input_json
    input_json=$(
        IFS=,
        echo "{${input_parts[*]}}"
    )

    local mutation="
    mutation UpdateIssue(\$id: String!, \$input: IssueUpdateInput!) {
        issueUpdate(id: \$id, input: \$input) {
            success
            issue {
                $ISSUE_RETURN_FIELDS
            }
        }
    }"

    local result
    result=$(graphql_query "$mutation" "{\"id\": \"$issue_id\", \"input\": $input_json}")
    # Payload-level rejection (issueUpdate.success == false) must fail HERE —
    # falling through would report the pre-update issue and still attach
    # queued uploads to an issue the rejected update never touched.
    if [ "$(echo "$result" | jq -r '.issueUpdate.success // false')" != "true" ]; then
        echo "$result" | jq -c --arg id "$issue_id" '{error: ("issueUpdate was rejected (success != true) for " + $id + " - nothing was updated; uploaded files (if any) were not attached"), data: (.issueUpdate // {})}' >&2
        return 1
    fi
    local normalized
    normalized=$(normalize_mutation_response "$result" "issueUpdate" "issue")
    # Output format. Default (no --format) preserves the historical mutation
    # summary so existing callers that parse .success/.identifier/.data keep
    # working. When --format is passed explicitly, emit the updated issue in the
    # documented read format (safe is the README default), consistent with the
    # query actions. `safe`/`compact` reuse the shared formatters by wrapping the
    # mutation's issue in {issue: ...}; a response that omitted the issue object
    # falls back to the mutation summary.
    local wrapped_issue
    wrapped_issue=$(jq '.issueUpdate.issue | select(. != null) | {issue: .}' <<<"$result") || return 1
    local attach_failed=0
    if [ ${#attach_pending[@]} -gt 0 ]; then
        local attach_target_uuid attach_target_identifier updated_attachments
        attach_target_uuid=$(jq -r '.issue.id // empty' <<<"$issue_result") || return 1
        attach_target_identifier=$(jq -r '.issue.identifier // empty' <<<"$issue_result") || return 1
        apply_pending_attachments "$attach_target_uuid" "$attach_target_identifier" \
            "${attach_pending[@]}" || attach_failed=$?
        updated_attachments=$(pending_attachments_json "${attach_pending[@]}") || return 1
        if [ "$attach_failed" -ne 0 ]; then
            normalized=$(jq -c --argjson count "${#attach_pending[@]}" --argjson pending "$updated_attachments" \
                '. + {success: false, partial: true, attachments_requested: $count, attachments: [], pending_attachments: $pending}' <<<"$normalized") || return "$attach_failed"
            echo "$normalized"
            return "$attach_failed"
        fi
    fi
    case "$output_format" in
    safe)
        if [[ -n "$wrapped_issue" ]]; then
            format_issue_single "$wrapped_issue"
        else
            echo "$normalized"
        fi
        ;;
    compact)
        if [[ -n "$wrapped_issue" ]]; then
            format_issue_compact "$wrapped_issue"
        else
            echo "$normalized"
        fi
        ;;
    ids)
        echo "$normalized" | jq -r '.identifier // empty'
        ;;
    raw)
        linear_public_result "$result"
        ;;
    "" | *)
        output_format=""
        ;;
    esac

    if [ -z "$output_format" ]; then
        if [ ${#attach_pending[@]} -gt 0 ]; then
            normalized=$(jq -c --argjson count "${#attach_pending[@]}" \
                --argjson attachments "$updated_attachments" \
                '. + {attachments_requested: $count, attachments: $attachments}' <<<"$normalized") || return 1
        fi
        echo "$normalized"
    fi
}

# IssueArchivePayload.success reports the request was processed, not that the
# entity mutated — Linear answers success=true even when the archive/trash
# no-ops server-side. Trust only the returned entity: require the
# marker field on it, and fail with
# a nonzero exit otherwise so a silent no-op can never look like success.
confirm_archive_mutation() {
    local result="$1"
    local operation="$2"
    local marker_filter="$3"
    local action="$4"
    local issue_ref="$5"
    local issue_id="$6"

    if ! echo "$result" | jq -e --arg op "$operation" \
        '.[$op].success == true and .[$op].entity != null and (.[$op].entity | '"$marker_filter"')' >/dev/null 2>&1; then
        echo "$result" | jq -c --arg op "$operation" --arg action "$action" --arg ref "$issue_ref" --arg id "$issue_id" \
            '{error: ($action + " not confirmed for " + $ref + " (resolved id: " + $id + "): " + $op + " returned success=\(.[$op].success // false) but the response entity does not confirm it — treat the issue as still active"), data: (.[$op] // {})}' >&2
        return 1
    fi

    normalize_mutation_response "$result" "$operation" "entity"
}

archive_issue() {
    local issue_ref="$1"
    shift || true
    linear_guard_issue_team archive "$issue_ref" || return 1

    # Resolve identifier to UUID (required for archive mutation)
    local issue_id
    issue_id=$(resolve_issue_id "$issue_ref")
    if [ -z "$issue_id" ]; then
        echo "{\"error\": \"Issue not found: $issue_ref\"}" >&2
        return 1
    fi

    local mutation='
    mutation ArchiveIssue($id: String!) {
        issueArchive(id: $id) {
            success
            entity { id identifier url archivedAt trashed }
        }
    }'
    local result
    result=$(graphql_query "$mutation" "{\"id\": \"$issue_id\"}")
    confirm_archive_mutation "$result" "issueArchive" '.archivedAt != null' "archive" "$issue_ref" "$issue_id"
}

trash_issue() {
    local issue_ref="$1"
    shift || true
    linear_guard_issue_team trash "$issue_ref" || return 1

    # Resolve identifier to UUID (required for delete mutation)
    local issue_id
    issue_id=$(resolve_issue_id "$issue_ref")
    if [ -z "$issue_id" ]; then
        echo "{\"error\": \"Issue not found: $issue_ref\"}" >&2
        return 1
    fi

    # Linear's issueDelete moves to trash (recoverable for 30 days)
    local mutation='
    mutation TrashIssue($id: String!) {
        issueDelete(id: $id) {
            success
            entity { id identifier url archivedAt trashed }
        }
    }'
    local result
    result=$(graphql_query "$mutation" "{\"id\": \"$issue_id\"}")
    confirm_archive_mutation "$result" "issueDelete" '.trashed == true' "trash" "$issue_ref" "$issue_id"
}

# The direct children of an issue with their states, raw: the supersession
# walks a superseded issue's subtree one level at a time.
# Usage: list_children ID
list_children() {
    # Read by lib/pages.sh when a children connection is left open.
    local LINEAR_ISSUE_CHILD_MODE=direct LINEAR_CHILD_DEPTH=1
    local variables result
    variables=$(jq -cn --arg id "$1" '{id: $id}') || return 1
    result=$(graphql_query '
        query GetChildren($id: String!) {
            issue(id: $id) {
                id
                identifier
                title
                children {
                    pageInfo { hasNextPage endCursor }
                    nodes {
                        id
                        identifier
                        title
                        state { name type }
                        assignee { name }
                        priority
                        estimate
                        createdAt
                    }
                }
            }
        }' "$variables") || return 1
    linear_public_result "$result"
}

list_relations() {
    local issue_id=""
    FORMAT="${DEFAULT_FORMAT}"

    # Parse arguments
    while [[ $# -gt 0 ]]; do
        case "$1" in
        --format)
            FORMAT="$2"
            shift 2
            ;;
        --format=*)
            FORMAT="${1#--format=}"
            shift
            ;;
        *)
            issue_id="$1"
            shift
            ;;
        esac
    done

    if [ -z "$issue_id" ]; then
        echo '{"error": "Issue ID required"}' >&2
        return 1
    fi

    linear_require_format "$FORMAT" safe raw || return 1

    local query='
    query GetRelations($id: String!) {
        issue(id: $id) {
            id
            identifier
            title
'"$ISSUE_RELATION_FIELDS"'
        }
    }'

    local variables
    variables=$(jq -cn --arg id "$issue_id" '{id: $id}') || return 1
    local result
    result=$(graphql_query "$query" "$variables") || return 1

    # Apply output format
    case "$FORMAT" in
    raw)
        linear_public_result "$result"
        ;;
    safe)
        format_relations_list "$result"
        ;;
    esac
}

# The owner-ask projection owns its issue's state and relations. An outgoing
# `blocks` relation from the ask that its binding does not name fails the ask's
# import in commands/owner-ask.sh (relation-binding-conflict), which stops
# importing its answers; any other relation, of any kind on either side, is
# refused as policy. Activation and every relation write refuse it before any
# write.
# Usage: refuse_owner_ask ISSUE_READ ISSUE_REF, ISSUE_READ holding .issue.
refuse_owner_ask() {
    local owner_ask
    owner_ask=$(jq -r "$ISSUE_RELATION_JQ"'.issue | issue_owner_ask' <<<"$1") || return 1
    if [[ "$owner_ask" == true ]]; then
        printf 'linear: refused=owner-ask issue=%s\n' "$2" >&2
        return 1
    fi
}

# One side of a relation write: its UUID, refused for an owner-ask issue.
relation_issue_id() {
    local result
    result=$(issue_read 'query GetIssue($id: String!) { issue(id: $id) { id description } }' "$1") || return 1
    refuse_owner_ask "$result" "$1" || return 1
    jq -r '.issue.id' <<<"$result"
}

add_relation() {
    local issue_ref="$1"
    shift

    local blocks=""
    local blocked_by=""
    local related=""
    local duplicate=""

    while [[ $# -gt 0 ]]; do
        case "$1" in
        --blocks)
            blocks="$2"
            shift 2
            ;;
        --blocked-by)
            blocked_by="$2"
            shift 2
            ;;
        --related)
            related="$2"
            shift 2
            ;;
        --duplicate)
            duplicate="$2"
            shift 2
            ;;
        --)
            shift
            break
            ;;
        -*)
            echo "{\"error\": \"Unknown option: $1. Run --help for valid options.\"}" >&2
            return 1
            ;;
        *) break ;;
        esac
    done

    local issue_id
    issue_id=$(relation_issue_id "$issue_ref") || return 1

    local relation_type=""
    local related_issue_uuid=""
    local other_ref=""

    if [ -n "$blocks" ]; then
        # This issue blocks another: create relation type "blocks" with this as issueId
        relation_type="blocks"
        other_ref="$blocks"
    elif [ -n "$blocked_by" ]; then
        # This issue is blocked by another: create relation type "blocks" with other as issueId
        # Swap: the blocker is the issueId, this issue is relatedIssueId
        relation_type="blocks"
        other_ref="$blocked_by"
        # Will swap after resolving
    elif [ -n "$related" ]; then
        relation_type="related"
        other_ref="$related"
    elif [ -n "$duplicate" ]; then
        relation_type="duplicate"
        other_ref="$duplicate"
    else
        echo '{"error": "Required: --blocks, --blocked-by, --related, or --duplicate"}' >&2
        return 1
    fi

    related_issue_uuid=$(relation_issue_id "$other_ref") || return 1

    # For blocked-by, swap the IDs (blocker becomes issueId)
    if [ -n "$blocked_by" ]; then
        local temp="$issue_id"
        issue_id="$related_issue_uuid"
        related_issue_uuid="$temp"
    fi

    # issue-validation.sh owns the blocking-level rule and the query facts.
    if [ "$relation_type" = "blocks" ]; then
        local policy child_fields=""
        policy=$(linear_blocking_policy) || return 1
        [[ "$policy" != planning ]] || child_fields="$BLOCKING_CHILD_FIELDS"
        local validation_query="
        query ValidateBlocking(\$id1: String!, \$id2: String!) {
            issue1: issue(id: \$id1) { id $BLOCKING_PARENT_FIELDS }
            issue2: issue(id: \$id2) { id $BLOCKING_PARENT_FIELDS $child_fields }
        }"
        local validation_result
        validation_result=$(graphql_query "$validation_query" "{\"id1\": \"$issue_id\", \"id2\": \"$related_issue_uuid\"}") || return 1

        local facts nodes
        nodes=$(jq -c '{blocker: .issue1, blocked: .issue2}' <<<"$validation_result") || return 1
        facts=$(blocking_level_facts "$nodes" "$policy") || return 1
        if ! blocking_level_ok "$facts" "$policy"; then
            local violation_message
            violation_message=$(blocking_level_violation_message "$facts") || return 1
            printf '%s\n' "$violation_message" >&2
            return 1
        fi
    fi

    local mutation='
    mutation CreateRelation($input: IssueRelationCreateInput!) {
        issueRelationCreate(input: $input) {
            success
            issueRelation {
                id
                type
                issue { identifier title }
                relatedIssue { identifier title }
            }
        }
    }'

    local input="{\"issueId\": \"$issue_id\", \"relatedIssueId\": \"$related_issue_uuid\", \"type\": \"$relation_type\"}"
    local result
    local query_rc=0
    result=$(graphql_query "$mutation" "{\"input\": $input}") || query_rc=$?
    # Linear already holding this relation is idempotent success, not a
    # rejection — graphql_query reports it as already_exists.
    if [ "$(echo "$result" | jq -r '.already_exists // false' 2>/dev/null)" = "true" ]; then
        echo '{"success": true, "already_exists": true}'
        return 0
    fi
    # A payload-level rejection must fail here. Printing the normalized
    # {success: false} object and returning 0 let callers — block_issue among
    # them — report a blocked issue that carries no blocking relation.
    if [ "$(echo "$result" | jq -r '.issueRelationCreate.success // false' 2>/dev/null)" != "true" ]; then
        # Every graphql_query failure path reports on stderr and leaves stdout
        # empty. Piping that into jq would emit a parse error and no rejection
        # message at all, so the two causes are reported separately.
        local payload
        payload=$(echo "$result" | jq -c '.issueRelationCreate // {}' 2>/dev/null) || payload=""
        if [ -z "$result" ] || [ -z "$payload" ]; then
            jq -cn --arg type "$relation_type" --argjson rc "$query_rc" --arg raw "$result" \
                '{error: ("issueRelationCreate returned no usable response (graphql_query exit " + ($rc | tostring) + ") - no " + $type + " relation was created; see the preceding error"), raw: $raw}' >&2
            return 1
        fi
        jq -cn --argjson data "$payload" \
            '{error: "issueRelationCreate was rejected (success != true) - no relation was created", data: $data}' >&2
        return 1
    fi
    local normalized
    normalized=$(normalize_mutation_response "$result" "issueRelationCreate" "issueRelation")
    echo "$normalized"
}

# Completed and canceled blockers are history. A structural repair ($2)
# may remove that history only for a violation of the selected policy.
refuse_completed_blocker() {
    local relation blocker facts nodes policy issue_fields=identifier related_fields=""
    if [[ "$2" == true ]]; then
        policy=$(linear_blocking_policy) || return 1
        issue_fields="$BLOCKING_PARENT_FIELDS"
        local child_fields=""
        [[ "$policy" != planning ]] || child_fields="$BLOCKING_CHILD_FIELDS"
        related_fields="relatedIssue { $BLOCKING_PARENT_FIELDS $child_fields }"
    fi
    relation=$(graphql_query "query RelationBlocker(\$id: String!) { issueRelation(id: \$id) { type issue { state { name type } $issue_fields } $related_fields } }" \
        "$(jq -cn --arg id "$1" '{id: $id}')") || return 1
    blocker=$(jq -r "$ISSUE_RELATION_JQ"'.issueRelation | select(.type == "blocks" and (.issue | issue_is_open | not)) | "blocker=\(.issue.identifier) state=\(.issue.state.name)"' <<<"$relation") || return 1
    [ -n "$blocker" ] || return 0
    if [ "$2" = "true" ]; then
        nodes=$(jq -c '.issueRelation | {blocker: .issue, blocked: .relatedIssue}' <<<"$relation") || return 1
        facts=$(blocking_level_facts "$nodes" "$policy") || return 1
        local status=0
        blocking_level_ok "$facts" "$policy" || status=$?
        [[ "$status" -ne 1 ]] || return 0
    fi
    echo "linear: refused=completed-blocker $blocker section=\"linear references/writes.md § Blocked Label vs Issue Relations\"" >&2
    return 1
}

remove_relation() {
    local first_arg="$1"
    shift || true

    # Check if first arg is a UUID (direct relation ID) or issue reference
    if [[ "$first_arg" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$ ]]; then
        # Direct UUID: delete by relation ID
        local relation_id="$first_arg"
        refuse_completed_blocker "$relation_id" "$([ "${1:-}" != --peer-rule-violation ] || echo true)" || return 1
        local mutation='
        mutation DeleteRelation($id: String!) {
            issueRelationDelete(id: $id) {
                success
            }
        }'
        local result
        result=$(graphql_query "$mutation" "{\"id\": \"$relation_id\"}")
        normalize_mutation_response "$result" "issueRelationDelete" "issueRelation"
        return
    fi

    # Issue reference with flags: find and delete the matching relation
    local issue_ref="$first_arg"
    local blocks=""
    local blocked_by=""
    local related=""
    local duplicate=""
    local peer_rule_violation=""

    while [[ $# -gt 0 ]]; do
        case "$1" in
        --peer-rule-violation)
            peer_rule_violation="true"
            shift
            ;;
        --blocks)
            blocks="$2"
            shift 2
            ;;
        --blocked-by)
            blocked_by="$2"
            shift 2
            ;;
        --related)
            related="$2"
            shift 2
            ;;
        --duplicate)
            duplicate="$2"
            shift 2
            ;;
        --)
            shift
            break
            ;;
        -*)
            echo "{\"error\": \"Unknown option: $1. Run --help for valid options.\"}" >&2
            return 1
            ;;
        *) break ;;
        esac
    done

    # Resolve the main issue ID
    local issue_id
    issue_id=$(resolve_issue_id "$issue_ref")
    if [ -z "$issue_id" ]; then
        echo "{\"error\": \"Issue not found: $issue_ref\"}" >&2
        return 1
    fi

    local relation_type=""
    local other_ref=""
    local search_inverse="false"

    if [ -n "$blocks" ]; then
        relation_type="blocks"
        other_ref="$blocks"
    elif [ -n "$blocked_by" ]; then
        relation_type="blocks"
        other_ref="$blocked_by"
        search_inverse="true" # Look in inverseRelations
    elif [ -n "$related" ]; then
        relation_type="related"
        other_ref="$related"
    elif [ -n "$duplicate" ]; then
        relation_type="duplicate"
        other_ref="$duplicate"
    else
        echo '{"error": "Required: UUID or --blocks, --blocked-by, --related, or --duplicate"}' >&2
        return 1
    fi

    # Resolve the other issue identifier
    local other_identifier
    other_identifier=$(echo "$other_ref" | tr '[:lower:]' '[:upper:]')

    # Query relations to find the matching one
    local query='
    query GetRelations($id: String!) {
        issue(id: $id) {
            id
'"$ISSUE_RELATION_FIELDS"'
        }
    }'
    local result
    result=$(graphql_query "$query" "{\"id\": \"$issue_id\"}") || return 1

    # Find the relation ID
    local relation_id=""
    if [ "$search_inverse" = "true" ]; then
        # Search in inverseRelations (other issue blocks this one)
        relation_id=$(echo "$result" | jq -r --arg type "$relation_type" --arg other "$other_identifier" '
            .issue.inverseRelations.nodes[] | select(.type == $type and .issue.identifier == $other) | .id' | head -n1)
    else
        # Search in relations (this issue blocks/relates to other)
        relation_id=$(echo "$result" | jq -r --arg type "$relation_type" --arg other "$other_identifier" '
            .issue.relations.nodes[] | select(.type == $type and .relatedIssue.identifier == $other) | .id' | head -n1)
    fi

    if [ -z "$relation_id" ] || [ "$relation_id" = "null" ]; then
        echo "{\"error\": \"Relation not found: $issue_ref ${relation_type} $other_ref\"}" >&2
        return 1
    fi

    refuse_completed_blocker "$relation_id" "$peer_rule_violation" || return 1
    # Delete the relation
    local mutation='
    mutation DeleteRelation($id: String!) {
        issueRelationDelete(id: $id) {
            success
        }
    }'
    result=$(graphql_query "$mutation" "{\"id\": \"$relation_id\"}")
    normalize_mutation_response "$result" "issueRelationDelete" "issueRelation"
}

# =============================================================================
# COMPOSITE ACTIONS - Workflow shortcuts combining multiple operations
# =============================================================================

# Activate an issue in its team workflow.
# Usage: activate_issue CC-XXX [--agent <name>]
# --agent applies the exclusive agent:<name> issue label in the same
# issueUpdate mutation as the state change. The label is validated before any
# mutation, so an unknown agent fails without touching issue state.
#
# KENDEX_USER_EMAIL, the person operating this checkout, becomes the assignee
# of an issue nobody is assigned, in that same mutation. Every outcome lets the
# activation proceed; a failed issue read, users lookup or update fails it and
# reports no outcome. Each outcome is one keyed line on stderr after the
# mutation lands, with the JSON "assignee" field beside it:
#   assignee-set assignee=NAME                    "set"
#   assignee-kept assignee=NAME                   "kept"     (never replaced)
#   assignee-skipped cause=unset                  "skipped"
#   assignee-skipped cause=unknown-email email=E  "skipped"
activate_issue() {
    local issue_id="$1"
    shift

    local agent=""
    local output_format=""
    while [[ $# -gt 0 ]]; do
        case "$1" in
        --format)
            linear_require_option_value "$@" || return 1
            output_format="$2"
            linear_require_format "$output_format" ids || return 1
            shift 2
            ;;
        --format=*)
            output_format="${1#*=}"
            linear_require_format "$output_format" ids || return 1
            shift
            ;;
        --agent)
            if [[ -n "${2:-}" && ! "$2" =~ ^- ]]; then
                agent="$2"
                shift 2
            else
                echo "{\"error\": \"--agent requires a value (e.g., --agent iced)\"}" >&2
                return 1
            fi
            ;;
        --)
            shift
            break
            ;;
        -*)
            echo "{\"error\": \"Unknown option: $1. Run --help for valid options.\"}" >&2
            return 1
            ;;
        *) break ;;
        esac
    done

    linear_guard_issue_team activate "$issue_id" || return 1

    local agent_label=""
    if [ -n "$agent" ]; then
        agent_label="agent:$agent"
    fi

    local user_email="${KENDEX_USER_EMAIL:-}" issue_result
    issue_result=$(get_issue "$issue_id" --format=raw) || return 1
    refuse_owner_ask "$issue_result" "$issue_id" || return 1

    linear_scope_workflow_roles || return 1
    local state_id description
    description=$(jq -r '.issue.description // ""' <<<"$issue_result") || return 1
    state_id=$(resolve_issue_update_state "$issue_result" "" "$description" active) || return 1
    local update_args=()
    if [ -n "$agent" ]; then
        # Agent labels are exclusive: replace any existing agent:* label and
        # preserve all other labels (--labels replaces the full set).
        local final_labels
        final_labels=$(echo "$issue_result" | jq -r --arg agent_label "$agent_label" \
            '[.issue.labels.nodes[].name | select(startswith("agent:") | not)] + [$agent_label] | join(",")')
        update_args+=(--labels "$final_labels")
    fi

    local assignee_state assignee_line current_assignee=null
    if [ -n "$user_email" ]; then
        current_assignee=$(jq -c '.issue.assignee' <<<"$issue_result") || return 1
    fi
    if [ -z "$user_email" ]; then
        assignee_state="skipped"
        assignee_line="assignee-skipped cause=unset"
    elif [ "$current_assignee" != "null" ]; then
        assignee_state="kept"
        assignee_line="assignee-kept assignee=$(jq -r '.name // ""' <<<"$current_assignee")"
    else
        local user
        user=$(find_user_by_email "$user_email") || return 1
        if [ -z "$user" ]; then
            assignee_state="skipped"
            assignee_line="assignee-skipped cause=unknown-email email=$user_email"
        else
            local user_id
            user_id=$(jq -r '.id' <<<"$user") || return 1
            assignee_state="set"
            assignee_line="assignee-set assignee=$(jq -r '.name' <<<"$user")"
            # The id, not the address: the update resolves and judges the
            # person by id, with no second email search.
            update_args+=(--assignee "$user_id")
        fi
    fi

    # One mutation carries the state, the label set and the assignee.
    local update_result
    update_result=$(write_issue_update false "$state_id" "$issue_id" ${update_args[@]+"${update_args[@]}"}) || return 1
    local update_success
    update_success=$(echo "$update_result" | jq -r '.success // false')

    if [ "$update_success" != "true" ]; then
        echo "$update_result"
        return 1
    fi

    printf '%s\n' "$assignee_line" >&2
    if [ "$output_format" = "ids" ]; then
        echo "$update_result" | jq -r '.identifier // empty'
        return 0
    fi
    local identifier
    identifier=$(echo "$update_result" | jq -r '.identifier // empty')
    jq -cn --arg identifier "$identifier" --arg agent "$agent" --arg assignee "$assignee_state" \
        '{success: true, identifier: $identifier, action: "activated"}
        + (if $agent == "" then {} else {agent: $agent} end)
        + {assignee: $assignee}'
}

# Block an issue: require a blocked-by relation and attempt to post a comment
# Usage: block_issue CC-XXX --by CC-YYY [--reason "text"]
block_issue() {
    local issue_id="$1"
    shift

    local blocker=""
    local reason=""
    while [[ $# -gt 0 ]]; do
        case "$1" in
        --by)
            blocker="$2"
            shift 2
            ;;
        --reason)
            reason="$2"
            shift 2
            ;;
        --)
            shift
            break
            ;;
        -*)
            echo "{\"error\": \"Unknown option: $1. Run --help for valid options.\"}" >&2
            return 1
            ;;
        *) break ;;
        esac
    done

    if [ -z "$blocker" ]; then
        echo '{"error": "Required: --by <blocker-issue>"}' >&2
        return 1
    fi
    linear_guard_issue_team block "$issue_id" || return 1

    local issue_result identifier
    issue_result=$(issue_read 'query GetIssue($id: String!) { issue(id: $id) { id identifier } }' "$issue_id") || return 1
    identifier=$(jq -er '.issue.identifier | strings | select(length > 0)' <<<"$issue_result") || return 1

    add_relation "$issue_id" --blocked-by "$blocker" >/dev/null || return 1

    # Post blocking comment
    local comment_body="BLOCKED: Waiting for $blocker."
    [ -n "$reason" ] && comment_body="BLOCKED: Waiting for $blocker. $reason"

    # Comment is secondary - don't fail the whole operation if it fails
    "$BASH" "$SCRIPT_DIR/comments.sh" create "$issue_id" --body "$comment_body" >/dev/null 2>&1 || true

    jq -cn --arg identifier "$identifier" --arg blocker "$blocker" \
        '{success: true, identifier: $identifier, action: "blocked", blocked_by: $blocker}'
}

# Unblock an issue: remove blocked label, post comment
# Usage: unblock_issue CC-XXX
unblock_issue() {
    local issue_id="$1"
    linear_guard_issue_team unblock "$issue_id" || return 1

    # Get current labels and remove "blocked"
    local issue_result
    issue_result=$(get_issue "$issue_id" --format=raw) || return 1
    linear_scope_workflow_roles || return 1
    local current_labels
    current_labels=$(jq -r "$LINEAR_WORKFLOW_ROLES_JQ"'.issue | record_workflow_roles.labels.blocked as $blocked
        | [.labels.nodes[].name | select(. != $blocked)] | join(",")' <<<"$issue_result") || return 1

    # Update labels (removing blocked)
    local update_result
    if [ -n "$current_labels" ]; then
        update_result=$(update_issue "$issue_id" --labels "$current_labels")
    else
        # `blocked` was the only label: ask for the set to be emptied outright.
        update_result=$(update_issue "$issue_id" --clear-labels)
    fi

    local update_success
    update_success=$(echo "$update_result" | jq -r '.success // false')

    if [ "$update_success" != "true" ]; then
        echo "$update_result"
        return 1
    fi

    # Post unblocked comment
    local comment_body="Unblocked. Resuming work."

    # Comment is secondary - don't fail the whole operation if it fails
    "$BASH" "$SCRIPT_DIR/comments.sh" create "$issue_id" --body "$comment_body" >/dev/null 2>&1 || true

    # Return combined result
    local identifier
    identifier=$(echo "$update_result" | jq -r '.identifier // empty')
    echo "{\"success\": true, \"identifier\": \"$identifier\", \"action\": \"unblocked\"}"
}

# Required effects after Done stay retryable through the same completion verb.
# The filing cannot decide the disposition of children added before completion.
supersession_comment_exists() {
    local id="$1" target="$2" result variables diagnostics status=0
    variables=$(jq -cn --arg id "$id" '{id:$id}') || return 2
    diagnostics=$({
        result=$(graphql_query 'query SupersessionComment($id: String!) { comment(id: $id) { id issue { id } } }' "$variables") || case $? in
            2) exit 1 ;;
            *) exit 2 ;;
        esac
        jq -e --arg id "$id" --arg target "$target" '
            if has("comment") and .comment == null then false
            elif .comment.id == $id and .comment.issue.id == $target then true
            else error("unreadable comment identity") end' <<<"$result" >/dev/null || case $? in
                1) exit 1 ;;
                *) exit 2 ;;
            esac
    } 2>&1) || status=$?
    # An absent comment permits the write. Only unread lookups report a failure.
    if [ "$status" -ne 1 ] && [ -n "$diagnostics" ]; then
        printf '%s\n' "$diagnostics" >&2
    fi
    return "$status"
}

confirm_supersession_comment() {
    local replacement="$1" replacement_id="$2" target="$3" target_id="$4" id status=0 diagnostics
    id=$(linear_effect_uuid kendex-supersession "$replacement_id" "$target_id") || return 1
    supersession_comment_exists "$id" "$target_id" || status=$?
    case "$status" in
        0) return 0 ;;
        1) ;;
        *) return 1 ;;
    esac
    if diagnostics=$({ "$BASH" "$SCRIPT_DIR/comments.sh" create "$target" --id "$id" --body "Superseded by $replacement." |
        jq -e '.success == true' >/dev/null; } 2>&1); then
        [ -z "$diagnostics" ] || printf '%s\n' "$diagnostics" >&2
        return 0
    fi
    # A confirmed comment no longer owes a write. Its lost reply must not
    # become the cause of a later cancellation refusal.
    if supersession_comment_exists "$id" "$target_id"; then
        return 0
    fi
    [ -z "$diagnostics" ] || printf '%s\n' "$diagnostics" >&2
    return 1
}

complete_superseded_issues() {
    local replacement="$1" description="$2" replacement_id="$3"
    local superseded_ids=()
    local supersedes_block=0 supersedes_line
    local supersedes_entry='^- ([A-Z][A-Z0-9]*-[1-9][0-9]*) \(at-completion\):[[:blank:]]+[^[:blank:]].*$'
    while IFS= read -r supersedes_line || [ -n "$supersedes_line" ]; do
        supersedes_line=${supersedes_line%$'\r'}
        if [ "$supersedes_line" = '**Supersedes**:' ]; then
            supersedes_block=1
        elif [ "$supersedes_block" -gt 0 ]; then
            if [ -z "$supersedes_line" ]; then
                [ "$supersedes_block" -ne 2 ] || supersedes_block=0
            elif [[ "$supersedes_line" =~ ^# || "$supersedes_line" =~ ^\*\* ]]; then
                supersedes_block=0
            elif [[ "$supersedes_line" =~ $supersedes_entry ]]; then
                superseded_ids+=("${BASH_REMATCH[1]}")
                supersedes_block=2
            else
                jq -cn --arg issue "$replacement" --arg line "$supersedes_line" \
                    '{warning: "supersedes-malformed", issue: $issue, line: $line}' >&2
                supersedes_block=2
            fi
        fi
    done <<<"$description"
    local superseded_id superseded_result superseded_terminal superseded_closed disposition_result disposition_status target_id
    local target_description state_id
    for superseded_id in ${superseded_ids[@]+"${superseded_ids[@]}"}; do
        if ! superseded_result=$(get_issue "$superseded_id" --format=raw); then
            jq -cn --arg issue "$superseded_id" '{error: "supersession-read", issue: $issue}' >&2
            return 1
        fi
        superseded_terminal=$(jq -er '.issue.state.type | strings' <<<"$superseded_result") || return 1
        superseded_closed=$(jq -nr --arg type "$superseded_terminal" "$STATE_TYPE_CLOSED_JQ"'$type | state_type_closed') || return 1
        if [ "$superseded_closed" = true ]; then
            continue
        fi
        linear_guard_issue_team complete "$superseded_id" || return 1
        target_description=$(jq -r '.issue.description // ""' <<<"$superseded_result") || return 1
        state_id=$(resolve_issue_update_state "$superseded_result" "" "$target_description" canceled) || return 1
        target_id=$(jq -er '.issue.id | strings | select(length > 0)' <<<"$superseded_result") || return 1
        if ! confirm_supersession_comment "$replacement" "$replacement_id" "$superseded_id" "$target_id"; then
            jq -cn --arg issue "$superseded_id" '{error: "supersession-comment", issue: $issue}' >&2
            return 1
        fi
        disposition_status=0
        disposition_result=$(write_issue_update false "$state_id" "$superseded_id") || disposition_status=$?
        if [ "$disposition_status" -ne 0 ] || ! jq -e '.success == true' <<<"$disposition_result" >/dev/null; then
            jq -cn --arg issue "$superseded_id" --argjson status "$disposition_status" \
                '{error: "supersession-cancel", operation: "issueUpdate", issue: $issue, exit: $status}' >&2
            return 1
        fi
    done
}

retry_issue_supersession() {
    local issue="$1" result replacement description parsed identity
    linear_guard_issue_team complete "$issue" || return 1
    result=$(get_issue "$issue" --format=raw) || return 1
    if ! jq -e '.issue.state.type == "completed"' <<<"$result" >/dev/null; then
        jq -cn --arg issue "$issue" '{error: "supersession-retry-not-done", issue: $issue}' >&2
        return 1
    fi
    replacement=$(jq -er '.issue.identifier' <<<"$result") || return 1
    identity=$(jq -er '.issue.id | strings | select(length > 0)' <<<"$result") || return 1
    description=$(jq -r '(.issue.description // "") + "."' <<<"$result") || return 1
    parsed=$(done_when_parse "${description%.}" '[]') || return 1
    if ! jq -e '.completion_state == "Done"' <<<"$parsed" >/dev/null; then
        jq -cn --arg issue "$issue" '{error: "supersession-checklist-unsettled", issue: $issue}' >&2
        return 1
    fi
    linear_scope_workflow_roles || return 1
    complete_superseded_issues "$replacement" "${description%.}" "$identity" || return 1
    jq -c '.issue | {success: true, identifier, state: .state.name}' <<<"$result"
}

triage_completion_comment() {
    local issue="$1" uuid="$2" rows reply decision=null reader="$SCRIPT_DIR/../../../orch/scripts/orch-runtime"
    if [[ -x "$reader" ]]; then
        if reply=$("$reader" state get --fleet "/triage_decisions/$issue" 2>/dev/null); then
            decision=$(jq -c 'if .ok == true and (.result | has("value")) then .result.value
                else error("done-when-triage-decision-unread") end' <<<"$reply") || return 1
        elif ! jq -e '.refusal.key == "record-missing"' <<<"$reply" >/dev/null; then
            jq -cn --arg issue "$issue" '{error: "done-when-triage-decision-unread", issue: $issue}' >&2
            return 1
        fi
    fi
    # Read the same comments as the watch, retaining the attribution prefix
    # and trailing newline so the rewrite can preserve the full stored body.
    rows=$("$BASH" "$SCRIPT_DIR/comments.sh" bulk-list "$issue" --format=raw) || return 1
    jq -ce --arg issue "$issue" --arg uuid "$uuid" --argjson decision "$decision" "$COMMENT_ATTRIBUTION_JQ"'
        def refuse($key): {error: $key, issue: $issue} | halt_error(1);
        def named: type == "string" and test("\\S");
        ($decision.launch // null) as $binding
        | if $decision != null and ($decision.uuid != $uuid or $decision.phase != "verified") then
            refuse("done-when-triage-decision-unverified")
          elif $binding != null and ($binding.kind != "location" or (all($binding.line, $binding.comment, $binding.author; named) | not)) then
            refuse("done-when-triage-binding-unread")
          else . end
        | .[$issue] | if type == "array" then . else refuse("done-when-comment-list-unread") end
        | map({id, body, createdAt, user_id: .user.id,
            author: (if has("botActor") then
                if .botActor == null then .user.id else .botActor.id end
                else null end), human: (has("botActor") and .botActor == null), bot: .botActor.id}) as $rows
        | ($rows | map(select((.body | unattributed | split("\n")[0]) == "Triage contract:"
            and ($binding == null or (.id == $binding.comment and .author == $binding.author))))) as $contracts
        | ($rows | map(select(.body | unattributed | startswith("Triage contract amendment:")))) as $amendments
        | (if ($contracts | length) > 1 then refuse("done-when-comment-ambiguous")
          elif $contracts == [] and ($binding != null or $amendments != []) then refuse("done-when-comment-unread")
          else $contracts[0] end) as $contract
        | if $contract == null then {} else $contract + {
            bound: ($binding != null),
            checklist: ($contract.body | unattributed),
            amended: any($amendments[]; .createdAt > $contract.createdAt
                and (.author == null or .author == $contract.author))
          } end' <<<"$rows"
}

write_triage_completion_comment() {
    local issue="$1" uuid="$2" source="$3" tick="$4" current expected variables
    current=$(triage_completion_comment "$issue" "$uuid") || return 1
    if [[ "$current" != "$source" ]]; then
        jq -cn --arg issue "$issue" '{error: "done-when-comment-changed", issue: $issue}' >&2
        return 1
    fi
    expected=$(jq -cs '.[0] as $old | .[1].description as $new | $old
        | .body = (($old.body | rtrimstr($old.checklist)) + $new) | .checklist = $new' \
        <<<"$source"$'\n'"$tick") || return 1
    [[ "$expected" != "$source" ]] || return 0
    # The generic comment editor appends a newline. Keep the exact parsed body.
    variables=$(jq -c '{id, input: {body}}' <<<"$expected") || return 1
    graphql_query 'mutation UpdateComment($id: String!, $input: CommentUpdateInput!) {
        commentUpdate(id: $id, input: $input) { success comment { id } }
    }' "$variables" >/dev/null || return 1
    if ! current=$(triage_completion_comment "$issue" "$uuid") || [[ "$current" != "$expected" ]]; then
        jq -cn --arg issue "$issue" '{error: "done-when-comment-readback", issue: $issue}' >&2
        return 1
    fi
}

approved_triage_binding() {
    local file="$1" issue="$2" approval digest
    approval=$(jq -ce --argjson issue "$issue" '
        def named: type == "string" and test("\\S");
        select(all([.uuid, .ask, .answer, .body, .repo, .verification.actor][]; named))
        | select(.verification.kind == "bot" or .verification.kind == "user")
        | select(.verification.digest | type == "string" and test("^[0-9a-f]{64}$"))
        | . as $a
        | select($a.uuid == $issue.id and any($issue.syncedWith[]?.metadata;
              (([.owner, .repo] | join("/")) | ascii_downcase) == ($a.repo | ascii_downcase)
              and .number == $a.number))
    ' "$file") || {
        jq -cn '{error: "approved-triage-binding-unverified"}' >&2
        return 1
    }
    if command -v sha256sum >/dev/null 2>&1; then
        digest=$(jq -j '.body' <<<"$approval" | sha256sum) || return 1
    else
        digest=$(jq -j '.body' <<<"$approval" | shasum -a 256) || return 1
    fi
    if [[ "${digest%% *}" != "$(jq -r '.verification.digest' <<<"$approval")" ]]; then
        jq -cn '{error: "approved-triage-checklist-changed"}' >&2
        return 1
    fi
    jq -c '. + {marker: ("Approved Triage checklist: " + ({uuid, ask, answer, digest: .verification.digest} | tojson))}' <<<"$approval"
}

# Recover the trusted verification events for this exact immutable checklist.
# An event contributes only numbered dispositions and its proof, so independent
# verified writes can be replayed in any order. Conflicting dispositions hold.
approved_triage_progress() {
    local issue="$1" approval="$2" comments
    comments=$("$BASH" "$SCRIPT_DIR/comments.sh" bulk-list "$issue" --format=safe) || return 1
    jq -ce --arg id "$issue" --argjson approved "$approval" '
        def proof: type == "object"
            and (.merged_at | type == "string")
            and (.boxes | type == "object"
                and all(to_entries[]; (.key | test("^[1-9][0-9]*$"))
                  and (.value.action | IN("met", "waived", "failed", "superseded"))
                  and (.value.evidence | type == "string" and test("\\S"))));
        .[$id] | select(type == "array")
        | [.[] | select(has("bot_actor_id") and
              (if $approved.verification.kind == "bot" then .bot_actor_id == $approved.verification.actor
               else .bot_actor_id == null and .user_id == $approved.verification.actor end))
            | (.body | split("\n")) as $lines
            | select($lines[0] == "## Verification" and $lines[2] == $approved.marker)
            | {id, record: ($lines[3] | ltrimstr("Proof: ") | fromjson
                  | if proof then . else error("approved-triage-proof-invalid") end)}]
        | reduce .[] as $event ({boxes:{}, merged_at:"", records:{}};
            .records[$event.id] = $event.record
            | $event.record as $r
            | if $r.merged_at == "" then .
              elif .merged_at == "" or .merged_at == $r.merged_at then .merged_at = $r.merged_at
              else error("approved-triage-merge-conflict") end
            | reduce ($r.boxes | to_entries[]) as $b (.;
                if .boxes[$b.key] == null then .boxes[$b.key] = $b.value
                elif .boxes[$b.key].action == $b.value.action
                  and ($b.value.action == "met" or .boxes[$b.key].evidence == $b.value.evidence) then .
                else error("approved-triage-proof-conflict") end))
    ' <<<"$comments"
}

approved_triage_body() {
    local approval="$1" progress="$2" body met retire evidence merged
    body=$(jq -r '.body + "."' <<<"$approval") || return 1
    met=$(jq -c '[.boxes | to_entries[] | select(.value.action == "met") | .key | tonumber]' <<<"$progress") || return 1
    retire=$(jq -c '.boxes | with_entries(select(.value.action != "met") | .value = .value.action)' <<<"$progress") || return 1
    evidence=$(jq -c '.boxes | map_values(.evidence)' <<<"$progress") || return 1
    merged=$(jq -r '.merged_at' <<<"$progress") || return 1
    done_when_parse "${body%.}" "$met" "$merged" "$evidence" "$retire" |
        jq -ce 'select(.missing == [] and .errors == []) | .description + "."'
}

approved_triage_read() {
    local issue="$1" file="$2" row approval progress body parsed
    row=$(get_issue "$issue" --format=raw) || return 1
    approval=$(approved_triage_binding "$file" "$(jq -c '.issue' <<<"$row")") || return 1
    progress=$(approved_triage_progress "$issue" "$approval") || return 1
    body=$(approved_triage_body "$approval" "$progress" | jq -er '.') || return 1
    parsed=$(done_when_parse "${body%.}" '[]') || return 1
    jq -c --argjson progress "$progress" '{description, completion_state, merged_at: $progress.merged_at}' <<<"$parsed"
}

approved_triage_record() {
    local issue="$1" approval="$2" prior="$3" stamp="$4" met="$5" retire="$6" proof="$7"
    local patch reply comment_id checked marker cause
    patch=$(jq -ce --arg at "$stamp" --argjson met "$met" --argjson retire "$retire" \
        --argjson proof "$proof" '
        .boxes as $old
        | ($met | map({key: tostring, value: "met"}) | from_entries) + $retire
        | with_entries(.key as $n | .value as $action | $proof[$n] as $evidence
            | if $old[$n] != null and $old[$n].action != $action then error("approved-triage-proof-conflict")
              elif $evidence == null and $old[$n].action == $action then empty
              elif ($evidence | type) != "string" or ($evidence | test("\\S") | not) then error("approved-triage-proof-missing")
              else .value = {action:$action, evidence:$evidence} end
            | select($old[$n] != .value))
        | {boxes: ., merged_at: $at}
    ' <<<"$prior") || return 1
    if jq -e --argjson prior "$prior" '.boxes == {} and (.merged_at == "" or .merged_at == $prior.merged_at)' <<<"$patch" >/dev/null; then
        return 0
    fi
    marker=$(jq -r '.marker' <<<"$approval") || return 1
    reply=$("$BASH" "$SCRIPT_DIR/comments.sh" create "$issue" \
        --body "## Verification"$'\n\n'"${marker}"$'\n'"Proof: ${patch}") || return 1
    comment_id=$(jq -er 'select(.success == true) | .data.comment.id | strings | select(test("\\S"))' <<<"$reply") || return 1
    if ! checked=$(approved_triage_progress "$issue" "$approval"); then
        cause=readback-unread
    elif jq -e --arg id "$comment_id" --argjson patch "$patch" '
        .records[$id] == $patch and (.boxes as $boxes |
          all($patch.boxes | to_entries[]; $boxes[.key].action == .value.action))
        and ($patch.merged_at == "" or .merged_at == $patch.merged_at)
    ' <<<"$checked" >/dev/null; then
        return 0
    else
        cause=readback-unmatched
    fi
    jq -cn --arg issue "$issue" --arg id "$comment_id" --arg cause "$cause" \
        '{error: "approved-triage-proof-committed", issue: $issue, comment_id: $id, cause: $cause}' >&2
    return 1
}

# Complete an issue from its checklist and recorded evidence.
# Usage: complete_issue CC-XXX [--summary <text> | --summary-file <path>] [--done-when-met <all|N[,N...]>]
# The summary comment is posted BEFORE the state transition so a failed post
# never yields a Done issue without a completion summary. Unknown or trailing
# arguments, and a Done-when box number the description does not hold, are
# rejected before any mutation; orch's merge-pr completion step numbers the
# boxes it passes from the description it read. Ticked boxes ride the
# issueUpdate that sets Done, from a description read just before the comment
# post: an edit landing between that read and the update is overwritten.
complete_issue() {
    local issue_id="$1"
    shift
    if [[ $# -eq 1 && $1 == --retry-supersession ]]; then
        retry_issue_supersession "$issue_id"
        return $?
    fi

    local usage="issues.sh complete <issue-id> [--summary <text> | --summary-file <path>] [--done-when-met <all|N[,N...]>] [--done-when-waived <N[,N...]>] [--done-when-superseded <N[,N...]>] [--done-when-failed <N[,N...]>] [--evidence-file <path>] [--expected-description-file <path>] [--approved-triage-file <path>] [--post-merge-at <UTC>] [--record-evidence-only] [--synced-description]"
    local synced_description="false"
    local summary=""
    local summary_file=""
    local done_when_met=""
    local done_when_waived=""
    local done_when_superseded=""
    local done_when_failed=""
    local post_merge_at=""
    local evidence_file="" expected_description_file="" record_evidence_only=false approved_file=""
    local output_format=""
    while [[ $# -gt 0 ]]; do
        case "$1" in
        --format)
            linear_require_option_value "$@" || return 1
            output_format="$2"
            linear_require_format "$output_format" ids || return 1
            shift 2
            ;;
        --format=*)
            output_format="${1#*=}"
            linear_require_format "$output_format" ids || return 1
            shift
            ;;
        --synced-description)
            synced_description="true"
            shift
            ;;
        --record-evidence-only)
            record_evidence_only=true
            shift
            ;;
        --expected-description-file)
            linear_require_option_value "$@" || return 1
            expected_description_file="$2"
            shift 2
            ;;
        --approved-triage-file)
            linear_require_option_value "$@" || return 1
            approved_file="$2"
            shift 2
            ;;
        --evidence-file)
            linear_require_option_value "$@" || return 1
            evidence_file="$2"
            shift 2
            ;;
        --evidence-file=*)
            evidence_file="${1#*=}"
            [ -n "$evidence_file" ] || return 1
            shift
            ;;
        --post-merge-at)
            linear_require_option_value "$@" || return 1
            post_merge_at="$2"
            shift 2
            ;;
        --post-merge-at=*)
            post_merge_at="${1#*=}"
            [ -n "$post_merge_at" ] || return 1
            shift
            ;;
        --done-when-met)
            if [[ -n "${2:-}" && ! "$2" =~ ^- ]]; then
                done_when_met="$2"
                shift 2
            else
                echo '{"error": "--done-when-met requires all or a box number list"}' >&2
                return 1
            fi
            ;;
        --done-when-met=*)
            done_when_met="${1#*=}"
            if [ -z "$done_when_met" ]; then
                echo '{"error": "--done-when-met requires all or a box number list"}' >&2
                return 1
            fi
            shift
            ;;
        --done-when-waived | --done-when-superseded | --done-when-failed)
            if [[ ! "${2:-}" =~ ^[1-9][0-9]{0,3}(,[1-9][0-9]{0,3})*$ ]]; then
                jq -cn --arg flag "$1" --arg value "${2:-}" '{error: ($flag + " takes comma-separated box numbers from 1, got: " + $value)}' >&2
                return 1
            fi
            case "$1" in
                --done-when-waived) done_when_waived="$2" ;;
                --done-when-superseded) done_when_superseded="$2" ;;
                --done-when-failed) done_when_failed="$2" ;;
            esac
            shift 2
            ;;
        --summary)
            if [[ -n "${2:-}" && ! "$2" =~ ^- ]]; then
                summary="$2"
                shift 2
            else
                echo '{"error": "--summary requires a text value"}' >&2
                return 1
            fi
            ;;
        --summary=*)
            summary="${1#*=}"
            if [ -z "$summary" ]; then
                echo '{"error": "--summary requires a text value"}' >&2
                return 1
            fi
            shift
            ;;
        --summary-file)
            if [[ -n "${2:-}" && ! "$2" =~ ^- ]]; then
                summary_file="$2"
                shift 2
            else
                echo '{"error": "--summary-file requires a path argument"}' >&2
                return 1
            fi
            ;;
        --summary-file=*)
            summary_file="${1#*=}"
            if [ -z "$summary_file" ]; then
                echo '{"error": "--summary-file requires a path argument"}' >&2
                return 1
            fi
            shift
            ;;
        -*)
            jq -cn --arg arg "$1" --arg usage "$usage" '{error: ("Unknown option: " + $arg + ". Usage: " + $usage)}' >&2
            return 1
            ;;
        *)
            jq -cn --arg arg "$1" --arg usage "$usage" '{error: ("Unexpected argument: " + $arg + ". Usage: " + $usage)}' >&2
            return 1
            ;;
        esac
    done

    if [[ -n "$summary" && -n "$summary_file" ]]; then
        echo '{"error": "--summary and --summary-file are mutually exclusive"}' >&2
        return 1
    fi
    if [[ -n "$summary_file" ]]; then
        if [[ ! -r "$summary_file" ]]; then
            echo "{\"error\": \"--summary-file path not readable: $summary_file\"}" >&2
            return 1
        fi
        summary=$(<"$summary_file")
        if [ -z "$summary" ]; then
            echo "{\"error\": \"--summary-file is empty: $summary_file\"}" >&2
            return 1
        fi
    fi

    local met_json=""
    if [ "$done_when_met" = "all" ]; then
        met_json='"all"'
    elif [[ "$done_when_met" =~ ^[1-9][0-9]{0,3}(,[1-9][0-9]{0,3})*$ ]]; then
        met_json=$(jq -cn --arg list "$done_when_met" '$list | split(",") | map(tonumber)') || return 1
    elif [ -n "$done_when_met" ]; then
        jq -cn --arg value "$done_when_met" \
            '{error: ("--done-when-met takes all or comma-separated box numbers from 1, got: " + $value)}' >&2
        return 1
    fi
    # A retired box is never ticked: one box takes one disposition.
    local retire_json='{}'
    if [[ -n "$done_when_waived$done_when_superseded$done_when_failed" ]]; then
        retire_json=$(jq -cn --arg waived "$done_when_waived" --arg superseded "$done_when_superseded" \
            --arg failed "$done_when_failed" --argjson met "${met_json:-[]}" '
            [{waived: $waived, superseded: $superseded, failed: $failed} | to_entries[]
                | .key as $kind | .value | select(. != "") | split(",")[] | {key: ., value: $kind}] as $selections
            | ($selections | from_entries) as $retire
            | if ($retire | length) != ($selections | length) or $met == "all" or any($met[]; tostring | in($retire))
              then null else $retire end') || return 1
        if [ "$retire_json" = null ]; then
            jq -cn '{error: "done-when-disposition-overlap", fix: "Name each box in one of --done-when-met, --done-when-waived, --done-when-superseded and --done-when-failed."}' >&2
            return 1
        fi
    fi
    if [ -n "$post_merge_at" ]; then
        require_post_merge_stamp "$post_merge_at" || return 1
    fi
    if [[ "$record_evidence_only" == true ]] &&
        [[ -z "$done_when_met" || "$done_when_met" == all || -z "$evidence_file" ||
           -n "$summary$post_merge_at" || "$retire_json" != '{}' ]]; then
        jq -cn '{error: "done-when-evidence-only-options"}' >&2
        return 1
    fi
    linear_guard_issue_team complete "$issue_id" || return 1

    local evidence_json='{}'
    if [ -n "$evidence_file" ]; then
        if [[ ( -z "$met_json" && "$retire_json" == '{}' ) || ! -r "$evidence_file" ]]; then
            jq -cn '{error: "done-when-evidence-file"}' >&2
            return 1
        fi
        evidence_json=$(jq -Rsn '
            reduce (inputs | gsub("\r\n"; "\n") | split("\n")[] | select(length > 0)) as $line ({};
                (($line | capture("^(?<box>[1-9][0-9]*):[ \t]*(?<text>\\S.*)$")) // error("done-when-evidence-file")) as $proof
                | if has($proof.box) then error("done-when-evidence-file")
                  else .[$proof.box] = $proof.text end)' <"$evidence_file" 2>/dev/null) || {
            jq -cn '{error: "done-when-evidence-file"}' >&2
            return 1
        }
    fi
    local completion_phase completion_state completion_role state_id="" already_done=false ticked_description=""
    local update_args=()
    local done_when_checked=""
    local issue_result description tick missing_count box_count approval="" prior="" prior_merge
    local contract="" contract_body contract_tick contract_id viewer identifier uuid outside other_tick='{}'
    issue_result=$(get_issue "$issue_id" --format=raw) || return 1
    # The sentinel keeps a trailing newline the substitution would strip.
    description=$(jq -r '(.issue.description // "") + "."' <<<"$issue_result") || return 1
    if [[ -n "$approved_file" ]]; then
        if [[ -n "$expected_description_file" || "$synced_description" == true ]]; then
            jq -cn '{error: "approved-triage-description-options"}' >&2
            return 1
        fi
        approval=$(approved_triage_binding "$approved_file" "$(jq -c '.issue' <<<"$issue_result")") || return 1
        if ! jq -e '.issue | .trashed != true and .archivedAt == null and
            (.state.type | type == "string" and (IN("canceled", "duplicate") | not))' <<<"$issue_result" >/dev/null; then
            jq -cn '{error: "approved-triage-mirror-closed"}' >&2
            return 1
        fi
        prior=$(approved_triage_progress "$issue_id" "$approval") || return 1
        description=$(approved_triage_body "$approval" "$prior" | jq -er '.') || return 1
        prior_merge=$(jq -er '.merged_at' <<<"$prior") || return 1
        if [[ -n "$prior_merge" && -n "$post_merge_at" && "$prior_merge" != "$post_merge_at" ]]; then
            jq -cn '{error: "approved-triage-merge-conflict"}' >&2
            return 1
        fi
        post_merge_at="${post_merge_at:-$prior_merge}"
        if [[ "$met_json" == '"all"' ]]; then
            met_json=$(done_when_parse "${description%.}" '[]' | jq -c '[.boxes[].number]') || return 1
            [[ "$met_json" != '[]' ]] || met_json=''
        fi
    fi
    if [ -n "$expected_description_file" ]; then
        local expected
        if ! expected=$(cat -- "$expected_description_file" && printf .); then
            jq -cn '{error: "done-when-description-snapshot-unread"}' >&2
            return 1
        fi
        if [[ "$expected" != "$description" ]]; then
            jq -cn '{error: "done-when-description-changed"}' >&2
            return 1
        fi
    fi
    tick=$(done_when_parse "${description%.}" "${met_json:-[]}" "$post_merge_at" "$evidence_json" "$retire_json") || return 1
    if [[ -z "$approval" ]] && jq -e 'any(.issue.syncedWith[]?.metadata; .owner and .repo and .number)' <<<"$issue_result" >/dev/null; then
        identifier=$(jq -er '.issue.identifier' <<<"$issue_result") || return 1
        uuid=$(jq -er '.issue.id | strings | select(length > 0)' <<<"$issue_result") || return 1
        contract=$(triage_completion_comment "$identifier" "$uuid") || return 1
        contract_body=$(jq -r '(.checklist // "") + "."' <<<"$contract") || return 1
        contract_tick=$(done_when_parse "${contract_body%.}" "${met_json:-[]}" "$post_merge_at" "$evidence_json" "$retire_json") || return 1
        if jq -e '.amended' <<<"$contract" >/dev/null; then
            jq -cn --arg issue "$identifier" '{error: "done-when-comment-amended", issue: $issue}' >&2
            return 1
        elif jq -e '.boxes == []' <<<"$contract_tick" >/dev/null; then
            contract=""
            other_tick="$contract_tick"
        else
            if jq -e '.boxes != []' <<<"$tick" >/dev/null; then
                jq -cn --arg issue "$identifier" '{error: "done-when-checklist-conflict", issue: $issue}' >&2
                return 1
            fi
            contract_id=$(jq -er '.id | strings | select(length > 0)' <<<"$contract") || return 1
            viewer=$(graphql_query 'query { viewer { id } }' '{}') || return 1
            # Linear has returned fleet comments as both botActor and, for
            # legacy app comments, an explicit null botActor plus app user ID.
            if ! jq -es --arg auth "$LINEAR_AUTH_KIND" '
                    .[0] as $c | .[1].viewer.id as $actor
                    | ($actor | type == "string" and length > 0) and $c.author == $actor
                    and (($auth | IN("app", "app-token")) or ($auth == "api-key" and $c.bound and $c.human))
                ' <<<"$contract"$'\n'"$viewer" >/dev/null; then
                jq -cn --arg issue "$identifier" --arg id "$contract_id" \
                    '{error: "done-when-comment-author-unverified", issue: $issue, comment_id: $id}' >&2
                return 1
            fi
            other_tick="$tick"
            tick="$contract_tick"
        fi
    fi
    # An explicit selection cannot authorize completion without a recognized
    # box: callers also file noncanonical Done-when headings in Linear.
    box_count=$(jq '.boxes | length' <<<"$tick") || return 1
    if [[ -n "$met_json" && "$box_count" -eq 0 ]]; then
        jq -cn --arg id "$issue_id" \
            '{error: "done-when-checklist-missing", issue: $id, fix: "Provide checklist boxes under ## Done when. Issue state unchanged."}' >&2
        return 1
    fi
    missing_count=$(jq '.missing | length' <<<"$tick") || return 1
    if [ "$missing_count" -ne 0 ]; then
        jq -c --arg id "$issue_id" \
            '{error: ("Done-when box not found in " + $id + ": " + (.missing | map(tostring) | join(",")) + ". Issue state unchanged."), missing}' <<<"$tick" >&2
        return 1
    fi
    if [ "$record_evidence_only" = true ]; then
        if ! jq -e --argjson met "$met_json" --argjson evidence "$evidence_json" '
            (.errors | length) == 0 and all($met[]; tostring as $number | $evidence | has($number))
        ' <<<"$tick" >/dev/null; then
            jq -cn '{error: "done-when-evidence-only-invalid"}' >&2
            return 1
        fi
        if [[ -n "$approval" ]]; then
            approved_triage_record "$issue_id" "$approval" "$prior" "" "${met_json:-[]}" "$retire_json" "$evidence_json" || return 1
        elif jq -e '.changed' <<<"$tick" >/dev/null; then
            if [[ -n "$contract" ]]; then
                write_triage_completion_comment "$identifier" "$uuid" "$contract" "$tick" || return 1
            else
                ticked_description=$(jq -r '.description + "."' <<<"$tick") || return 1
                local proof_result proof_args=(--description "${ticked_description%.}")
                [ "$synced_description" != true ] || proof_args+=(--synced-description)
                proof_result=$(LINEAR_REQUIRE_REACH='' write_issue_update true "" "$issue_id" "${proof_args[@]}") || return 1
                jq -e '.success == true' <<<"$proof_result" >/dev/null || return 1
            fi
        fi
        if [ "$output_format" = ids ]; then
            jq -r '.issue.identifier' <<<"$issue_result"
        else
            done_when_checked=$(jq '.ticked' <<<"$tick") || return 1
            jq -c --argjson checked "$done_when_checked" '
                .issue | {success: true, identifier, action: "recorded-evidence",
                          state: .state.name, done_when_checked: $checked}
            ' <<<"$issue_result"
        fi
        return
    fi
    # An item filed before the write check can hold an open box no completion
    # reader numbers; it holds both Done and Verifying until it is moved.
    outside=$(jq -cs '[.[] | .outside_boxes[]? | select(.checked | not) | {line, text}]' <<<"$tick"$'\n'"$other_tick") || return 1
    if [[ "$outside" != '[]' ]]; then
        jq -cn --arg id "$issue_id" --argjson boxes "$outside" \
            '{error: "done-when-outside", issue: $id, $boxes,
              fix: "Move each box under ## Done when. Issue state unchanged."}' >&2
        return 1
    fi
    completion_phase=$(jq -r '.completion_state // ""' <<<"$tick") || return 1
    if [ -z "$completion_phase" ]; then
        jq -c '{error: "post-merge-checklist", errors, unmet_branch_boxes, missing_evidence_boxes}' <<<"$tick" >&2
        return 1
    fi
    # Checklist proof does not establish a merge. Keep the development phase
    # until the existing post-merge route supplies its merge timestamp.
    linear_scope_workflow_roles || return 1
    case "$completion_phase" in
        Done) completion_role=done ;;
        Verifying) completion_role=verifying ;;
        *) return 1 ;;
    esac
    completion_state=$(jq -r --arg role "$completion_role" "$LINEAR_WORKFLOW_ROLES_JQ"'
        .issue | record_workflow_roles.states[$role].name' <<<"$issue_result") || return 1
    if [[ "$completion_phase" == Verifying && -z "$post_merge_at" ]]; then
        completion_state=$(jq -er "$LINEAR_WORKFLOW_ROLES_JQ"'
            .issue | record_workflow_roles.states.verifying.type as $type |
            .state | select(.type == $type) | .name | strings | select(length > 0)' <<<"$issue_result") || {
            jq -cn --arg id "$issue_id" '{error: "completion-phase", id: $id, fix: "issues complete --post-merge-at"}' >&2
            return 1
        }
    fi
    # A superseded criterion stays an obligation until its replacement holds it
    # as a Done-when box: read the transfer back before retiring the box here.
    # The transferred criterion is the retired box's own reading, so a wrong
    # box number cannot retire one obligation on another's transfer.
    # Linear resolves a moved issue's historical identifier, so only the stable
    # id tells the source from its replacement or repair.
    local targets target target_id target_result target_valid transfer_description transfer_checklist source_uuid
    source_uuid=$(jq -er '.issue.id | strings' <<<"$issue_result") || return 1
    targets=$(jq -c '.retirement_targets[]?' <<<"$tick") || return 1
    while IFS= read -r target; do
        [ -n "$target" ] || continue
        target_id=$(jq -r '.replacement // .repair' <<<"$target") || return 1
        target_result=$(get_issue "$target_id" --format=raw) || return 1
        target_valid=$(jq -c --arg source "$source_uuid" '.issue | .id != $source and .trashed != true and .archivedAt == null
            and (.state.type | type == "string" and (IN("canceled", "duplicate") | not))' <<<"$target_result") || return 1
        if [ "$target_valid" = true ] && jq -e '.kind == "superseded"' <<<"$target" >/dev/null; then
            transfer_description=$(jq -r '.issue.description // ""' <<<"$target_result") || return 1
            transfer_checklist=$(done_when_parse "$transfer_description" '[]') || return 1
            target_valid=$(jq -c --argjson transfer "$target" '$transfer.criterion == $transfer.source
                and any(.boxes[]; .text == $transfer.criterion or .reading == $transfer.criterion)' <<<"$transfer_checklist") || return 1
        fi
        if [ "$target_valid" != true ]; then
            jq -cn --arg issue "$issue_id" --argjson target "$target" \
                '$target | {issue: $issue, box} + if .kind == "failed" then
                    {error: "done-when-repair-unread", repair, fix: "Name a live or Done repair item. Issue state unchanged."}
                  else {error: "done-when-transfer-unread", replacement,
                    fix: "Name the reading of this box as the criterion, and a live replacement item whose Done when holds it as a box. Issue state unchanged."} end' >&2
            return 1
        fi
    done <<<"$targets"
    if [ -n "$met_json" ]; then
        done_when_checked=$(jq '.ticked' <<<"$tick") || return 1
    fi
    ticked_description="$description"
    [[ -z "$contract" ]] || ticked_description="$contract_body"
    if jq -e '.changed' <<<"$tick" >/dev/null; then
        ticked_description=$(jq -r '.description + "."' <<<"$tick") || return 1
        if [[ -z "$approval$contract" ]]; then
            require_unsynced_description "$issue_id" "$issue_result" true "$synced_description" || return 1
            update_args+=(--description "${ticked_description%.}")
        fi
    fi

    [ "$synced_description" != true ] || update_args+=(--synced-description)
    if [[ -n "$post_merge_at" && -z "$approval$contract" ]]; then
        update_args+=(--post-merge-at "$post_merge_at")
    fi
    if [[ "$completion_phase" == Done ]] && jq -e '.issue.state.type == "completed"' <<<"$issue_result" >/dev/null && ! jq -e '.changed' <<<"$tick" >/dev/null; then
        already_done=true
        completion_state=$(jq -r '.issue.state.name' <<<"$issue_result") || return 1
    else
        state_id=$(resolve_issue_update_state "$issue_result" "$completion_state" "${ticked_description%.}" "$completion_role") || return 1
    fi

    if [[ -n "$approval" ]]; then
        approved_triage_record "$issue_id" "$approval" "$prior" "$post_merge_at" "${met_json:-[]}" "$retire_json" "$evidence_json" || return 1
    elif [[ -n "$contract" ]] && jq -e '.changed' <<<"$tick" >/dev/null; then
        write_triage_completion_comment "$identifier" "$uuid" "$contract" "$tick" || return 1
    fi

    if [ -n "$summary" ]; then
        # validate-completion detects the summary by these markers; prefix the
        # canonical heading when the caller's text carries neither.
        if [[ "$summary" != *"Completion Summary"* && "$summary" != *"Bundle Complete"* ]]; then
            summary="## Completion Summary"$'\n\n'"$summary"
        fi

        # Post the comment first: a posting failure must leave state unchanged
        local comment_result=""
        local comment_rc=0
        set +e
        comment_result=$("$BASH" "$SCRIPT_DIR/comments.sh" create "$issue_id" --body "$summary")
        comment_rc=$?
        set -e
        if [ "$comment_rc" -ne 0 ] || [ "$(echo "$comment_result" | jq -r '.success // false')" != "true" ]; then
            echo "{\"error\": \"Completion summary comment failed for $issue_id. Issue state unchanged.\"}" >&2
            return 1
        fi
    fi

    local update_result
    local update_rc=0
    if [[ "$already_done" == true ]]; then
        update_result=$(jq -c '{success: true, identifier: .issue.identifier, already_done: true}' <<<"$issue_result") || return 1
    elif [[ -n "$approval$contract" ]]; then
        update_result=$(write_issue_update false "$state_id" "$source_uuid") || update_rc=$?
    else
        set +e
        # Ticks and evidence preserve the filed body's headers: an issue filed
        # before the header-shape bar still completes.
        update_result=$(LINEAR_REQUIRE_REACH='' write_issue_update true "$state_id" "$issue_id" ${update_args[@]+"${update_args[@]}"})
        update_rc=$?
        set -e
    fi

    local update_success
    update_success=$(echo "$update_result" | jq -r '.success // false')

    if [ "$update_rc" -ne 0 ] || [ "$update_success" != "true" ]; then
        if [ -n "$summary" ]; then
            # The retry drops only the summary options: the comment is posted,
            # and the Done-when boxes still ride the update that sets Done.
            local retry="'issues.sh complete $issue_id"
            [ "$synced_description" != true ] || retry+=" --synced-description"
            if [ -n "$done_when_met" ]; then
                retry+=" --done-when-met $done_when_met"
            fi
            if [ -n "$done_when_waived" ]; then
                retry+=" --done-when-waived $done_when_waived"
            fi
            if [ -n "$done_when_superseded" ]; then
                retry+=" --done-when-superseded $done_when_superseded"
            fi
            if [ -n "$done_when_failed" ]; then
                retry+=" --done-when-failed $done_when_failed"
            fi
            if [ -n "$evidence_file" ]; then
                retry+=" --evidence-file $evidence_file"
            fi
            if [ -n "$expected_description_file" ]; then
                local quoted_path
                printf -v quoted_path '%q' "$expected_description_file"
                retry+=" --expected-description-file $quoted_path"
            fi
            if [[ -n "$approved_file" ]]; then
                local quoted_approval
                printf -v quoted_approval '%q' "$approved_file"
                retry+=" --approved-triage-file $quoted_approval"
            fi
            if [ -n "$post_merge_at" ]; then
                retry+=" --post-merge-at $post_merge_at"
            fi
            jq -cn --arg retry "$retry'" --arg state "$completion_state" \
                '{error: ("State transition to " + $state + " failed after the summary comment was posted. Rerun " + $retry + " without summary flags to avoid a duplicate comment.")}' >&2
        fi
        if [ -n "$update_result" ]; then
            echo "$update_result"
        fi
        return 1
    fi

    # Only the filing's explicit block grants cancellation authority. Related
    # links are informational, and a Verifying item has not completed yet.
    if [[ "$completion_phase" == Done && -z "$approval" ]]; then
        local replacement
        replacement=$(jq -er '.issue.identifier' <<<"$issue_result") || return 1
        if ! complete_superseded_issues "$replacement" "${description%.}" "$source_uuid"; then
            printf '%s\n' "$update_result"
            jq -cn --arg issue "$replacement" --arg state "$completion_state" \
                '{error: "supersession-incomplete", issue: $issue, state: $state, already_done: true,
                  retry: {resource: "issues", action: "complete", issue: $issue, options: ["--retry-supersession"]}}' >&2
            return 1
        fi
    fi

    if [ "$output_format" = "ids" ]; then
        echo "$update_result" | jq -r '.identifier // empty'
        return 0
    fi
    identifier=$(echo "$update_result" | jq -r '.identifier // empty')
    jq -cn --arg identifier "$identifier" --arg summary "$summary" --arg checked "$done_when_checked" --arg state "$completion_state" \
        '{success: true, identifier: $identifier, action: "completed", state: $state}
         + (if $summary != "" then {summary_posted: true} else {} end)
         + (if $checked != "" then {done_when_checked: ($checked | tonumber)} else {} end)'
}

# Validate issue completion against its workflow role and summary comment.
# Usage: validate_completion CC-XXX [CC-YYY ...]
#        validate_completion CC-XXX --include-children-of CC-XXX
#        validate_completion CC-XXX --include-children-of CC-XXX --container
# Supports multiple issues for bundle validation. With --container the
# positional targets are container parents (each child is its own PR unit and
# the container closes LAST): any live state passes, canceled fails closed,
# and no pre-posted summary is required.
validate_completion() {
    local issue_ids=()
    # Roles parallel issue_ids: positional targets are managed session roots
    # (container parents under --container); bundle-expanded children (below)
    # are bundle sub-issues.
    local roles=()
    local include_children_of=""
    local container_mode="false"

    # Parse arguments
    while [[ $# -gt 0 ]]; do
        case "$1" in
        --include-children-of)
            include_children_of="$2"
            shift 2
            ;;
        --include-children-of=*)
            include_children_of="${1#--include-children-of=}"
            shift
            ;;
        --container)
            container_mode="true"
            shift
            ;;
        *)
            issue_ids+=("$1")
            roles+=("session-root")
            shift
            ;;
        esac
    done

    if [ ${#issue_ids[@]} -eq 0 ]; then
        echo '{"error": "At least one issue ID required"}' >&2
        return 1
    fi

    # --container reports the facts a container's close reads, so it fails
    # CLOSED on any invocation that cannot read them: exactly one positional target,
    # a paired --include-children-of naming that same target, and (checked
    # after expansion below) at least one child. The flag may appear after
    # the positionals, so the role is assigned post-parse.
    if [ "$container_mode" = "true" ]; then
        if [ ${#issue_ids[@]} -ne 1 ]; then
            echo '{"error": "--container requires exactly one issue ID"}' >&2
            return 1
        fi
        if [ -z "$include_children_of" ] || [ "$include_children_of" != "${issue_ids[0]}" ]; then
            echo "{\"error\": \"--container requires --include-children-of naming the same issue (got target '${issue_ids[0]}', expansion '${include_children_of:-none}')\"}" >&2
            return 1
        fi
        roles[0]="container"
    fi

    # If --include-children-of specified, fetch the bundle and expand its
    # Completed children must remain in the validation set. An in-PR bundle
    # child can also carry verified branch work into post-merge verification.
    # Only CANCELED children are excluded: abandoned work can never be "Done",
    # is not a pending gap, and including it would permanently fail any bundle
    # that legitimately canceled a sub-issue.
    if [ -n "$include_children_of" ]; then
        local bundle
        if ! bundle=$(get_issue_bundle "$include_children_of" --format=safe); then
            echo "{\"error\": \"Failed to fetch bundle for: $include_children_of\"}" >&2
            return 1
        fi
        if [ -z "$bundle" ]; then
            echo "{\"error\": \"Failed to fetch bundle for: $include_children_of\"}" >&2
            return 1
        fi
        # Container fail-closed, part 1b: the review audit's in-PR bundle
        # root is one work item, the OPPOSITE contract — validating it under
        # the permissive container role would skip the session root's
        # pre-merge state and summary checks. Reject it instead of silently
        # reclassifying.
        if [ "$container_mode" = "true" ] && [ "$(jq -r '.in_pr_bundle == true' <<<"$bundle")" = true ]; then
            echo "{\"error\": \"--container fail-closed: $include_children_of is an in-PR bundle root (in_pr_bundle) — it validates with plain validate-completion, never as a container\"}" >&2
            return 1
        fi
        # Container fail-closed, part 2: a bundle with no child at all proves
        # nothing about its children — a leaf mistakenly validated as a
        # container must error, not pass. Every child canceled leaves the
        # parent's row alone, so container-close reads its open boxes before
        # it sets the parent Canceled.
        if [ "$container_mode" = "true" ] && [ "$(jq -r '.children | length' <<<"$bundle")" = 0 ]; then
            echo "{\"error\": \"--container fail-closed: no children found under $include_children_of\"}" >&2
            return 1
        fi
        local child_ids
        child_ids=$(echo "$bundle" | jq -r '[.children[] | select(.state_type != "canceled") | .id] | .[]' 2>/dev/null)
        for child_id in $child_ids; do
            issue_ids+=("$child_id")
            if [ "$container_mode" = true ]; then
                roles+=("container-child")
            else
                roles+=("bundle-child")
            fi
        done
    fi

    local results="[]"
    local all_ok="true"

    linear_scope_workflow_roles || return 1
    local i
    for i in "${!issue_ids[@]}"; do
        local issue_id="${issue_ids[$i]}"
        local role="${roles[$i]}"
        # Get issue state
        local issue
        issue=$(get_issue "$issue_id" --format=raw | jq -c '.issue') || return 1
        local state state_type parent_id workflow_roles
        state=$(jq -r '.state.name // ""' <<<"$issue") || return 1
        state_type=$(jq -r '.state.type // ""' <<<"$issue") || return 1
        parent_id=$(jq -r '.parent.identifier // ""' <<<"$issue") || return 1
        workflow_roles=$(linear_workflow_roles "$issue") || return 1

        # Check for Completion Summary comment
        local comments
        # A failed read is not "no summary": the check fails closed on it.
        comments=$("$BASH" "$SCRIPT_DIR/comments.sh" list "$issue_id") || return 1
        local has_summary
        has_summary=$(echo "$comments" | jq 'any(.[]; .body | test("Completion Summary|Bundle Complete"; "i"))')

        local result description
        description=$(jq -r '(.description // "") + "."' <<<"$issue") || return 1
        result=$(build_completion_validation_result "$issue_id" "$state" "$parent_id" "$has_summary" "$role" "$state_type" "${description%.}" "$workflow_roles") || return 1

        if [ "$(echo "$result" | jq -r '.ok')" != "true" ]; then
            all_ok="false"
        fi

        # A row with many checklist errors can exceed the argument limit.
        results=$(jq -s '.[0] + [.[1]]' <<<"$results"$'\n'"$result") || return 1
    done

    echo "$results" | jq --argjson all_ok "$all_ok" '{results: ., all_ok: $all_ok}'
}

description_history() {
    local query='query BoxDescriptionHistory($id: String!, $after: String) {
      issue(id: $id) {
        createdAt description
        history(first: 50, after: $after, orderBy: createdAt, includeArchived: true) {
          nodes { createdAt updatedAt updatedDescription }
          pageInfo { hasNextPage endCursor }
        }
      }
    }'
    local variables
    variables=$(jq -cn --arg id "$1" '{id: $id}') || return 1
    graphql_pages "$query" "$variables" issue.history
}

# `<action> --help` prints usage and exits 0. A MISSING identifier is a caller
# bug, not a help request: printing usage and exiting 0 for it reported success
# for a write that never ran, so an unset shell variable in a caller's
# `issues complete "$ID"` read as a completed issue.
require_issue_ref() {
    local action="$1" first="${2:-}"
    case "$first" in
    --help | -h)
        show_help
        exit 0
        ;;
    esac
    if [ -z "$first" ]; then
        jq -cn --arg action "$action" \
            '{error: ("issues " + $action + " requires an issue identifier (e.g. PROJ-42)")}' >&2
        exit 1
    fi
}

main() {
    # Main routing
    action="${1:-help}"
    shift || true

    case "$action" in
    list)
        list_issues "$@"
        ;;
    get)
        require_issue_ref get "${1:-}"
        if [[ "${2:-}" == --approved-triage-file ]]; then
            [[ $# -eq 3 && -n "$3" ]] || return 1
            approved_triage_read "$1" "$3"
        else
            get_issue_bundle "$@"
        fi
        ;;
    description-history)
        require_issue_ref description-history "${1:-}"
        description_history "$@"
        ;;
    bulk-get)
        bulk_get_issues "$@"
        ;;
    bulk-update)
        require_issue_ref bulk-update "${1:-}"
        bulk_update_issues "$@"
        ;;
    create)
        create_issue "$@"
        ;;
    update)
        require_issue_ref update "${1:-}"
        update_issue "$@"
        ;;
    archive)
        require_issue_ref archive "${1:-}"
        archive_issue "$@"
        ;;
    trash | delete)
        require_issue_ref trash "${1:-}"
        trash_issue "$@"
        ;;
    list-relations | relations)
        require_issue_ref list-relations "${1:-}"
        list_relations "$@"
        ;;
    add-relation)
        require_issue_ref add-relation "${1:-}"
        add_relation "$@"
        ;;
    remove-relation)
        require_issue_ref remove-relation "${1:-}"
        remove_relation "$@"
        ;;
    # Composite workflow actions
    activate)
        require_issue_ref activate "${1:-}"
        activate_issue "$@"
        ;;
    block)
        require_issue_ref block "${1:-}"
        block_issue "$@"
        ;;
    unblock)
        require_issue_ref unblock "${1:-}"
        unblock_issue "$@"
        ;;
    complete)
        require_issue_ref complete "${1:-}"
        complete_issue "$@"
        ;;
    validate-completion)
        require_issue_ref validate-completion "${1:-}"
        validate_completion "$@"
        ;;
    move)
        echo "Error: 'move' is not an action. To move an issue to a different project:" >&2
        echo "  linear.sh issues update [ISSUE_ID] --project \"Target Project\"" >&2
        exit 1
        ;;
    comment)
        echo "Error: Comments are a separate resource. Use:" >&2
        echo "  linear.sh comments create [ISSUE_ID] --body \"Your comment\"" >&2
        echo "  linear.sh comments list [ISSUE_ID]" >&2
        exit 1
        ;;
    view | show)
        echo "Error: Unknown action '$action' — supported issue lookups:" >&2
        echo "  linear.sh issues get [ISSUE_ID]" >&2
        echo "  linear.sh issues bulk-get [ISSUE_ID_1] [ISSUE_ID_2]   # live state (post-mutation verification)" >&2
        exit 1
        ;;
    *)
        echo "Error: Unknown action '$action'" >&2
        echo "Run 'issues.sh --help' for usage." >&2
        exit 1
        ;;
    esac
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
