# D036: github-repository-settings owns the opt-in GitHub platform report

[← Decision Index](INDEX.md)

**Date**: 2026-11-21

**Status**: Active

**Research**: [KEN-2358](https://linear.app/vanillagreen/issue/KEN-2358) records the move. The owner assigned repository configuration to github-repository-settings in the KEN-2332 plan (sign-off 1790816341). On 2026-11-21 Jarvis answered ask 1795249212-985091-10358 under the owner's delegation. The answer called for one short record of the approved move and confirmed it reversed no standing choice. Jarvis approved ending support for the four old keys after consumer migration in note 1795994704 of 2026-11-29. [KEN-5693](https://linear.app/vanillagreen/issue/KEN-5693) records that approval.

**Supersedes**: [D018](D018-platform-review-requirements.md) in part, the organization-standard report's owner; [D031](D031-organization-tooling-owns-review-secrets.md) in part, the organization-standard report's owner

**Decision**: github-repository-settings owns the opt-in organization-standard report, its standard and its settings. The compatibility window for required-context and bypass-actor settings ends after the consumer migrations. The report reads `GITHUB_STANDARD_CONTEXTS`, `GITHUB_STANDARD_QUEUE_BYPASS`, `GITHUB_STANDARD_CHECKS_BYPASS` and `GITHUB_STANDARD_LAND_BYPASS` for those values. D018 and D031 keep every other part.

**Why**: The approved plan makes github-repository-settings the owner of a repository's GitHub configuration, and the report reads that configuration. review-gate keeps consumer refresh.

**Rejected**: Keeping the report in review-gate, which would leave repository settings with two owning packages.

**Revisit when**: github-repository-settings stops owning repository configuration, or the report gains a row that reads something other than GitHub settings.
