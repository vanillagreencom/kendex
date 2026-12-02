# D018: GitHub enforces review requirements and the package keeps review operations

[← Decision Index](INDEX.md)

**Date**: 2026-09-30

**Status**: Active (lanes-app kendex/refresh heads with passing render proof → D023, overseer emergency merge → D029, environment provisioning and the report's app and environment rows → D031, the organization-standard report's owner → D036)

**Research**: [KEN-2067](https://linear.app/vanillagreen/issue/KEN-2067/review-gate-map-every-gate-behaviour-to-a-github-ruleset-or-repository); the design note is attached to that issue

**Supersedes**: [D003](D003-one-merge-path.md) in part, the required review status and the review-finding answer contract; [D013](D013-admin-merge-green-prs.md) in part, the approval and required review status

**Decision**: GitHub's organization pull-request rule requires an approval and review-thread resolution. It dismisses stale approvals on push. Copilot reviews each push, and its approvals count toward merge. Repository required checks leave out the retired review status and bind each remaining context to its reporting app. Remove the review engine and its settings. This decision originally kept the multi-PR watcher, organization-standard report, environment provisioning and consumer refresh in the package. The overseer app approves only the current head, after internal review passes with no open blocker and the approval wait expires. This decision originally granted the overseer app a pull-request-mode bypass on the required-checks and merge-queue rulesets for an emergency merge when a required check could not pass. The notice had to name the pull request, head, broken check and reason. The Status line records the later exceptions and changes.

**Why**: GitHub enforces the same head binding, stale-approval dismissal and thread resolution without a separately published status, and every served pull-request repository has Copilot approvals. The watcher and the standard report answer questions GitHub does not report for the organization.

**Rejected**: Keeping the review engine beside the platform rules: two judges of one head.

**Revisit when**: A served repository cannot use Copilot approvals or GitHub rulesets, or GitHub stops counting Copilot approvals toward merge requirements.
