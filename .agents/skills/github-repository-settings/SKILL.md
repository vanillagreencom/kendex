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

## Setup

1. Choose `off` or `on` for `GITHUB_STANDARD_BOT_REVIEW` in the `[env]` table of `kendex.settings.toml` at the repository root. `off` selects the library's local output, and `on` selects its full output and the bots the manifest enables. Adoption requires an explicit mode. See [the mode and fallback rules](schemas/renders.md#local-output).
2. Use Set up on this package's desktop page, or run the `kendex add` or `kendex apply` that installs this package with `--allow-repo-effects`, with kendex 1.25.0 or later.

- Local output requires the manifest's `codex` flag and an installed copy of this package inside the checkout.
- The [settings example](kendex.settings.toml.example) declares the setting.
- The selected mode can be checked in a fresh checkout without Set up. See [the mode and fallback rules](schemas/renders.md#local-output).
- This package installs no hosted CI.
- Core selects one owner and never falls back from an unarmed new owner, with one exception. If this package is installed only as another package's dependency, an installed bot-instructions stays the owner until this package's setup runs here or in the main checkout.

## Takeover and removal

- Armed `adopt` takes unmanaged content over and reports divergence. Run `render` after it.
- `retire` removes the shared library's marked review files and the owned region body. It keeps the region's heading and surroundings.
- Core runs the separate declared `setup-retire` operation for package removal and for failed-install cleanup.
  - If bot-instructions remains installed, keep the shared marked outputs. If the marked review region points to this package's doctrine, use Set up on bot-instructions to redirect it before retrying removal. For an older predecessor without repository effects, update it and use Set up, or run its installed `scripts/bot-instructions render` from the project root.
  - If an older kendex cannot confirm whether bot-instructions remains and marked output still exists, update kendex and use Set up on the package that should own review files before retrying.
  - If no predecessor remains, cleanup removes the marked outputs and region, including partial writes made before arming. During a failed transfer, core can keep the markers and re-render through an armed predecessor using current inputs.
- A direct `retire` does not change the arming record.

## Read when

- Before running the read-only GitHub report or migrating its settings from review-gate: [references/platform-checks.md](references/platform-checks.md).
- Before wiring instructions for a vendored tree or a committed kendex render: [references/vendored-paths.md](references/vendored-paths.md).
- Before configuring a new repository: [workflows/add-repository.md](workflows/add-repository.md).

## Renderer

- The launcher runs `scripts/bot-instructions` in the same package. The renderer needs Python 3.11 or newer and uses its standard library.
- The renderer reads the manifest and doctrine, validates the output and replaces only marked files or regions. Run `adopt` to take over hand-written content.
- Output behavior and ownership markers are in [schemas/renders.md](schemas/renders.md). Exit codes and refusal records are in [schemas/validators.md](schemas/validators.md).
- In the source catalog, compare the canonical full render with `scripts/bot-instructions check --repo <checkout> --spec <package>`. For an installed project, the wrapper's `check` selects the configured output mode.
- Use the installed wrapper's `check` or `check --staged` to compare the selected outputs. The trusted CI comparison reads the committed mode and the checked installation's doctrine as data.

## What reads what

| Bot | Reads | Reads from |
|-----|-------|-----------|
| Codex | `AGENTS.md` § Code Review Rules | undocumented |
| Copilot code review | `.github/copilot-instructions.md`, `.github/instructions/**/*.instructions.md`, `AGENTS.md` | the pull request head |
| CodeRabbit | `.coderabbit.yaml`, plus the `knowledge_base.code_guidelines.filePatterns` files | the pull request head |
| Qodo | `.pr_agent.toml`, `best_practices.md`, `REVIEW.md` | the default branch root |
| Macroscope | `.macroscope/ignore.md`, `.macroscope/correctness/*.md`, `.macroscope/check-run-agents/**`, `.macroscope/approvability.md` | the pull request's most recent commit |

- Codex reads the root `AGENTS.md` plus the nearest nested one.
- CodeRabbit reads `.coderabbit.yaml` whole, beneath any organization or workspace global override.
- This package never writes `.macroscope/check-run-agents/**` or `.macroscope/approvability.md`.
- Macroscope reads the default branch for a fork.
- Codex and Copilot reach the doctrine through a pointer to the rendered `code-review.md`, and CodeRabbit through a file reference.
- Which blocks each destination still carries, and why: [schemas/renders.md](schemas/renders.md) § Doctrine routing.
- Vendor caps and read semantics: [references/limits.md](references/limits.md).

## The pieces

- The effective manifest holds `[bot-instructions]`: bots, repo context, cadence, exclusions, path instructions and doctrine overrides.
- Keys, manifest selection and refusals: [schemas/repo-toml.md](schemas/repo-toml.md).
- Validators: [schemas/validators.md](schemas/validators.md).
- In full mode, `[bot-instructions.bots] codex` writes the complete doctrine to `[bot-instructions.repo] code_review_path`, which defaults to `.github/instructions/code-review.md`.
- In full mode, the same flag makes the `AGENTS.md` § Code Review Rules region one directive line naming that file.
- The generator owns only that region of `AGENTS.md` and never creates the file or the heading.
- A repo without the heading:
  1. Adds the heading.
  2. Sets `codex`.
  3. Runs `adopt`.
  4. Runs `render`.
- Region body and bounds: [schemas/renders.md](schemas/renders.md) § `AGENTS.md` § Code Review Rules.
- In full mode, a repo enabling `codex` renders a canary, a line of its own `[bot-instructions.doctrine.append]`, to check whether the bots follow the pointer.
- No script adds one.
- Before choosing that rule or interpreting a comment, read [references/limits.md § GitHub Copilot code review](references/limits.md#github-copilot-code-review).

## Every rendered config excludes the render trees

- A repo enables `[bot-instructions.exclusions] derive_render` or lists every render tree in `[[bot-instructions.exclusions.path]]`.
- Set construction: [schemas/repo-toml.md](schemas/repo-toml.md) § `[bot-instructions.exclusions]`.
- Placement per bot: [schemas/renders.md](schemas/renders.md) § Doctrine routing.

## A pull request changing its own review

- When the default branch's package copy and the pull request tree's copy are byte-identical, run `check` in CI from the default branch's copy, with `--spec` naming the pull request tree's copy.
- When they differ, the pull request upgrades the package, and the default-branch checker cannot reproduce the candidate's render. Run the candidate's copy, and print a warning that the pull request changes the package.
- The package's own source repository always runs the pull request's checker.

## The render inputs

- `kendex.toml`, plus `kendex-local.toml` when the root declares `is_source_catalog = true`.
- `.kendex-generated.json` when `[bot-instructions.exclusions] derive_render` is on.
- The spec copy's doctrine source, default surfaces and routing table.
- `.bot-instructions/coderabbit-schema.json` when CodeRabbit is on.
- The existing `AGENTS.md` when Codex is on.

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
