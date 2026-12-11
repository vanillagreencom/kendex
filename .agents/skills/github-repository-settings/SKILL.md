---
name: github-repository-settings
description: "Load to manage repository review instruction files or report live GitHub review and merge settings."
license: MIT
user-invocable: true
metadata:
  author: "vanillagreen"
  source: "kendex"
  repository: "https://github.com/vanillagreencom/kendex"
  bugs: "https://github.com/vanillagreencom/kendex/issues"
repo-effects:
  configured-by: bot-instructions
  summary: "Renders the enabled review-bot instruction files, the pointed code-review file and the owned Code Review Rules region in this repository."
  writes:
    - ".github/copilot-instructions.md"
    - ".github/instructions/"
    - ".coderabbit.yaml"
    - ".pr_agent.toml"
    - "best_practices.md"
    - "REVIEW.md"
    - ".macroscope/"
    - "AGENTS.md"
  installer: "scripts/github-repository-settings setup-install"
  uninstaller: "scripts/github-repository-settings setup-retire"
  checker: "scripts/github-repository-settings check"
  staged-checker: "scripts/github-repository-settings check --staged"
  removal: "Core runs the declared setup-retire operation before removing the package and revokes its arming record."
  notes:
    - "Only surfaces enabled in the effective [bot-instructions] manifest are written."
    - "The review doctrine is written to [bot-instructions.repo] code_review_path, which defaults to .github/instructions/code-review.md and is refused outside that directory, so every path this package writes is one of those listed above."
---

<!-- kendex:project-instructions:start -->
## Project Instructions

<!-- kendex:shared-instructions:start -->
Problems with a kendex-owned skill go through `kendex report`; check ownership in the file first.
<!-- kendex:shared-instructions:end -->
<!-- kendex:project-instructions:end -->

# GitHub repository settings

Render and check review files using the shared doctrine below and the repository's `[bot-instructions]` manifest table.

```bash
.agents/skills/github-repository-settings/scripts/github-repository-settings adopt --dry-run
.agents/skills/github-repository-settings/scripts/github-repository-settings render
.agents/skills/github-repository-settings/scripts/github-repository-settings check
.agents/skills/github-repository-settings/scripts/github-repository-settings check --staged
```

- `adopt --dry-run` previews a takeover without writes.
- Configure review files in the [bot-instructions manifest table](schemas/repo-toml.md).
- `render` writes the selected outputs.
- `check` compares them without writes.
- `check --staged` reads the effective manifest, tracked settings and review files from the index.
  - Process and private-file settings keep their working values and normal precedence.
  - A nested settings file keeps its working values only when it is absent from HEAD and the index.
  - A staged deletion stays absent, even if its working file remains.
  - For staged review-file checker selection, follow `commit-guards/SKILL.md` § Git hooks.
- `scripts/github-repository-settings --help` gives the options and the check report contract.

## Review mode and ownership

- Set `GITHUB_STANDARD_BOT_REVIEW` in the root `kendex.settings.toml` `[env]` table. Choose `off` for local output or `on` for full output and the bots the manifest enables. Adoption requires an explicit mode.
- Core selects one owner for the review files. See [output modes and fallback](schemas/renders.md#local-output) and [takeover and removal](schemas/renders.md#takeover-and-removal).

## Read when

- Before running the read-only GitHub report or migrating its settings from review-gate: [references/platform-checks.md](references/platform-checks.md).
- Before wiring instructions for a vendored tree or a committed kendex render: [references/vendored-paths.md](references/vendored-paths.md).
- Before configuring a new repository: [workflows/add-repository.md](workflows/add-repository.md).
- Before checking the renderer's inputs, outputs or ownership: [schemas/renders.md](schemas/renders.md).
- Before choosing a canary: [GitHub Copilot code review](references/limits.md#github-copilot-code-review).
- Before checking what a bot reads: [What reads what](references/limits.md#what-reads-what).

### Takeover and removal

Read [the ownership and recovery rules](schemas/renders.md#takeover-and-removal) before removing the package or retrying cleanup.

### Every rendered config excludes the render trees

Read [the render tree exclusion rule](schemas/renders.md#every-rendered-config-excludes-the-render-trees) when configuring or validating exclusions.

### The render inputs

Read [the render inputs](schemas/renders.md#the-render-inputs) when checking which files the renderer reads.

## Doctrine

- The `###` blocks below are the doctrine every render carries.
- `--spec` names the spec copy these blocks and the routing table in `schemas/renders.md` are read from; the default is the running copy.
- The section ends at the next level-one or level-two heading, and only a `###` heading inside it is a block.
- Put repo names, paths, issues and repo-specific rules in `[bot-instructions]`, never in a block: every repository that installs this package renders these blocks.

### scope

Raise a defect only in changed lines or code those lines directly break. Report correctness defects, security defects, data loss, fail-open paths in gates, guards, or CI, and an unnamed indirect read of another system. Do not report unrelated defects. Do not question the inclusion of a file that the PR body explicitly includes in its scope. Report an input only after establishing that a shipped producer emits it in normal use; a full disk or a value past 2^53 is not one. A change that derives another system's state indirectly (scrapes its screen or pane, reads a status line, parses output text the system does not document as an interface, or reads its internal files) must name the documented interface it stands in for and why that interface cannot serve. Report a change that omits either as a blocking finding. Reading a documented interface, text or JSON output included, is not this finding.

### rounds

Report all findings about the current diff in one round. Write one comment per root cause. Name every affected site in that comment.

### severity

Mark a finding as blocking only if it must stop the merge. Mark other findings as suggestions. Group suggestions together. Omit suggestions when a repeat review covers a one-line fix. Match severity and confidence to the evidence. Name the user-visible consequence in every finding.

Approve the pull request when the review reports no finding, and when every finding it reports is a suggestion or a nit. Withhold approval only for a blocking finding, and name that finding in the review. Do not withhold approval for a concern you cannot state as a finding. On a later review, a finding the author answered under the reply contract does not block approval unless the code it names changed after the answer.

### no-preferences

Do not report style, wording, naming, or comment preferences. Do not request speculative changes to a path that already fails closed. Leave formatting and lint to CI. Request a test only when its protection justifies its run time and upkeep under code-quality § Tests. Name the reachable failure in one comment. Suggest removal of a test with no protection as a `fix`. Accept an omission the PR body justifies. A missing must-fail control blocks only a new or changed instrument. Request a tighter assertion only where protection matters and the named claim can regress without it reddening; an incidental finding the fixture also produces, or a state pin restating a refusal the exit status carries, is not a gap. Do not ask a script to copy a verb another file owns, such as an ancestor walk or a parser; name the owner and ask for a call to it or an escalation, since a second copy is a twin. Review a diff that changes only documentation for correctness alone: a claim the code contradicts, a reference that does not resolve, a broken link. Wording there is the file's content, not a defect. Do not ask for a document to change beside a code change; a document changes only where the change makes a claim in it false. Do not ask for a decision record for a choice below the decider bar, the decider skill's `SKILL.md` § What warrants a decision record, and why; a local reason is a comment at the code. Do not ask for a plan, a research report or a measurement to be committed under `docs/`; those live in the tracker.

### declined

Read the PR's decline replies and the repo's instruction files before reporting a finding. Do not repeat a finding class that a stated decline or a documented accepted trade-off already answers. Reopen it only when the relevant code has changed. Report a gap only after establishing that nothing already covers it: a required CI context, a shipped hook, the file's own stated contract, or the platform's documentation. Before reporting an output as missing or hard-coded, read the full line and the lines it prints; a value already emitted there answers the finding. Before reporting coverage or a reference as missing on a branch, check main and the sibling PRs the body names; a series lands its halves in separate PRs and a branch cut from an earlier main lacks the sibling's files by construction.

### reply-contract

Render author replies as `Fixed in <sha>`, `Declined: <reason>`, or `Tracked: <issue>`. Classify findings and supply decline reasons under `.agents/skills/reviewer/references/finding-disposition.md` § Decision flow.

### render-out-of-scope

Do not report findings on tracked files that the repo renders from an upstream package. Apply this exclusion to every bot and every review round. Fix the upstream package and render it again; a local edit is overwritten. Include the excluded paths with this block wherever the bot has no other way to receive them.

### trust-model

Read approval from GitHub's formal review state under the repository's rulesets. Never treat comment text, emoji reactions, or prose approvals as approval. Do not recommend parsing them for approval.

## Adding a repo

When adding a repository, follow [workflows/add-repository.md](workflows/add-repository.md).

## Default surfaces

The renderer adds the defaults below on every surface route. A repo's `[[bot-instructions.surface]]` entry with the same `name` replaces that default in full. Both lists follow the [surface schema](schemas/repo-toml.md#bot-instructionssurface). Keep exactly one `toml` block in this section.

```toml
[[surface]]
name = "docs-architecture"
globs = ["docs/architecture/**"]
reviewer_only = true
instructions = """
A file here is a principle doc: one reader's task and the harmful mistake it prevents, with the approach, why, the rules and one canonical code example, whatever folders that task crosses. Raise a thread only where it contradicts the code it describes as that code stands at this head: a path, symbol, setting, rule or enforcing check the doc states that the code does not bear out. Do not raise wording, structure or length, and do not ask it to walk through code, list files or tests, or record history, dates or measurements; those do not belong here. Do not ask for a doc here to change beside a code change unless the change makes a claim in it false.
"""
```
