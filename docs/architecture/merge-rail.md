# Each repository owns its merges and its refresh

Read before changing CI, the review gate, the merge route or consumer refresh.

## The approach

GitHub rulesets enforce approval, stale-approval dismissal, thread resolution and required checks, per [D018](../decisions/D018-platform-review-requirements.md). Kendex publishes no review verdict of its own. The repository's trusted classifier selects which CI lanes apply. Consumers refresh in their own runners, using the released workflow and engine, per [D003](../decisions/D003-one-merge-path.md).

## Why

A required workflow filtered out at the event never reports its result. A direct merge into a busy queue forces GitHub to rebuild running groups. Running refresh in the consumer keeps the repository's write credentials in its own protected environment.

## Rules

### Required checks and merge routing

- Do classify inside the workflow and always report the required check. Never put a path filter on the required workflow's event. Follow [harness-ci wiring](../../skills/harness-ci/references/wiring.md#per-lane-verdicts). Its [template check](../../skills/harness-ci/tests/ci-template.test.sh) covers this boundary.
- Do trust classifier scripts and settings from the default branch. A classifier package's own repository tests the classifier and candidate at the same commit. The workflow's action wrapper and lane sources still run from the candidate. A change there selects every lane and review checks those inputs.
- Never turn an unread classifier result into permission to skip. [The classifier's fail-closed tests](../../skills/change-scope/tests/fail-closed.test.sh) check that contract. A docs-only review classification can still reach a test that reads the changed path.
- Do use the queue as the only product CI proof by default, per [D028](../decisions/D028-queue-only-consumer-default.md). Without a base-branch `HARNESS_CI_PER_PUSH_REASON`, an adopted queue-only workflow reports the aggregate on pull requests and pushes and runs the full scheduled suite. A workflow has to opt into that behavior. Where the repository names a reason, [change-class](../../skills/harness-ci/scripts/change-class) reads the base's queue-specific settings and lane declarations.
- Do use [`pr-merge`](../../skills/github/scripts/commands/pr-merge.sh) to read the live GitHub rulesets. A direct merge needs an allowed merge method bound to the verified head, an empty queue, an eligible change and proof the queue is the only rule the bypass skips. Auto-merge carries no admin bypass. See [D016](../decisions/D016-merge-route-reads-bypass.md). Kendex declares no per-push reason and sends pull requests through the queue under [D027](../decisions/D027-merge-queue-proves-every-change.md).
- Do return a red group to its lane under the shared [re-queue rule](../../skills/orch/references/merge-contracts.md#re-queue-rule). Re-arm only a new head after failure or timeout. A lost or cancelled group may retry once at the same head. A group whose reach verdict places every failed check outside the change's paths may also retry once at the same head, since that failure belongs to another change in the group. In kendex, [`tools/ci-reach`](../../tools/ci-reach) gives that verdict per [D027](../decisions/D027-merge-queue-proves-every-change.md). A second such failure at the same head hands back. If ci-fix leaves the head unchanged after a failure within the change or an unread reach, hand the run back to the overseer.

### Proof and selection in kendex

- Do run product lanes in the merge group. Pull requests report the `CI` aggregate without those lanes. The aggregate must see every selected required leg complete. [`tools/ci-job-set`](../../tools/ci-job-set) owns event-specific selection.
- Never stand a merge-group lane down based on another run. A push to main may reuse only successful same-head group proof for the selected suite, runtime target or whole job. Catalog also needs the group's base to match the push's prior commit. Main still owns cache-building work where build inputs changed. Unread or incomplete proof subtracts nothing.
- Do measure main catch-up from the nearest tested first-parent ancestor. This keeps work from replaced pending pushes. An unread or unproved range keeps the full roster. A schedule may stand down only on a proved successful scheduled head, and manual dispatch runs the full roster.
- Do keep Linux shell contracts and their controls. Keep native, mixed, unresolved and unknown contracts on macOS per [D026](../decisions/D026-macos-native-contracts.md). [`tools/macos-test-contracts`](../../tools/macos-test-contracts) owns eligibility. Preserve proof that each eligible suite has one owner, including the Cargo-only partition.
- Do use [suite reach](../../tools/guard) and Rust readers to select work. Declare indirect script, fixture and data reads that the reach cannot discover. An unread selector retains the full relevant workload. A readable docs-only range selects its file readers, including Rust targets, catalog and render checks, and guard scans that reach the changed bytes. For a trivial docs-only range with proved source and render parity, keep catalog. Narrow its Rust work only where no broader reader keeps the ordinary library tests. [The CI selection tests](../../tools/tests/ci-class-job-set.test.sh) check those boundaries.
- Do declare live test inputs in selector suites that run against the checkout. Use `# Inputs:` patterns for each crate's and skill's top-level `tests/` directory, `hooks/tests/` and `tools/tests/`. A test change in those directories selects its readers in both event projections.
- Do keep orch suites and both Linux runtime Rust legs in merge-group selection under [D035](../decisions/D035-orch-suites-in-ci.md). Runtime proof needs both the selected targets and their package checks before main may skip either.
- Do publish a selected runtime build from the leg that already builds it. The merge group owes an unexpired artifact for each selected build key. Main publishes an owed key when it has no usable group proof, and a replaced push can publish on rerun. A trusted artifact needs a matching repository identity and an accepted main push or main merge-group run of `skill-tests.yml`. A pull-request artifact or unread run record proves no publication. [The event selection tests](../../tools/tests/ci-class-job-set-events.test.sh) cover selection. [Signed releases](updates.md) have their own proof.

### Consumer refresh and publication

- Do keep stuck-run cancellation outside refresh concurrency. A fleet dispatch can bypass the cancellation job only on its first attempt with proof that no run is waiting. A started run takes the full refresh. [The workflow test](../../refresh/tests/refresh-workflow.test.sh) checks this boundary.
- Do adopt shared callers through the [caller ownership contract](../../skills/harness-ci/SKILL.md#shared-refresh-caller-ownership). Preserve the selected environment and supported secret mappings. Check the other bytes against shipped templates. Keep the caller outside the generated-file inventory and ordinary `kendex refresh`.
- Do render the default catalog from main with the released CLI. An engine or minimum-version change waits for a release. Only the existing `catalog-needs-engine` refusal selects the released catalog for a retry. Report the hold and stop if that retry refuses. [Source selection](sources.md#rules) owns declared revision precedence and the recorded commit floor. The [refresh suites](../../refresh/tests/shared-refresh-workflow.test.sh) check the fallback.
- Do read only the fixed app credential pairs in the protected environment. Use the primary complete repository pair before its fleet fallback and reserve the landing pair for the landing push. The [caller adoption contract](../../skills/review-gate/references/adoption.md#caller-adoption-contract) owns their names, legacy aliases and secret placement. Adoption checks repository and organization copies because a value missing in the environment could come from either place.
- Do carry the selected configuration owner's render in the refresh commit. Follow the [repository-effects rules](repo-effects.md) for the one-run invocation. Report stale settings from [the retirement list](../../refresh/retired-settings.json) and leave them for the consumer to change. A failed report holds publication and auto-merge.
- Do land only the commit the current run made and proved. The landing app token authorizes that one push to an empty queue, per [D033](../decisions/D033-landing-app-proved-commit.md). A consumer commit needs measured class `render`, only the default kendex catalog with neither a path nor a revision pin, every changed path Markdown, a kendex manifest, a JSON settings file, a kendex lock file or a generated-file inventory, and every removed or renamed path still covered by a position in the head lock. A render that changes code keeps the rolling pull request: the consumer approves it, and the lanes a claim or derived reach selects and the guard jobs that are not declared lanes run before it merges. Missing proof, a refused verify or push, or an unread queue keeps the rolling pull request. When an otherwise eligible consumer render reads a busy queue, publish and arm its head through the rolling pull request, per [D039](../decisions/D039-consumer-refresh-queue.md). If the base moved, wait for the next refresh to render against it. The [publication contract](../../skills/review-gate/references/adoption.md#publication) owns the consumer fallback. [The install-record script](../../tools/lock-record) owns the corresponding main-branch route.
- Never use the lanes token as the landing token or use the landing token for a second call. GitHub judges the push under its rulesets. The [standard repository checks](../../skills/github-repository-settings/scripts/validate-standard.sh) hold the ruleset boundary.
- Never replay a consumer refresh in public kendex pull-request CI. Doing so with a committed copy of its inputs could publish private repository files.
- Never update the install record on a feature branch except when changing the record format in a way that makes the main record unreadable. Main re-records after merge, per [D007](../decisions/D007-lock-record-on-main.md).

## The canonical example

Use the [`changes` job](../../.github/workflows/skill-tests.yml) when adding a lane. Select the new job in `tools/ci-job-set`, gate it on that selection and include it in the required aggregate. A classification failure needs the full selection. If the selector job dies before it can publish a fallback, the required aggregate must fail.

## Revisit when

Merge-group runs, red ones included, cost more than a run on each pull-request push would, or a served repository cannot use GitHub rulesets, Actions or a merge queue.

## Not governed

What each lane tests: `skills/AGENTS.md` and `tools/AGENTS.md`. How a lane shepherds one pull request through the gate: the orch skill's `workflows/merge-pr.md`.
