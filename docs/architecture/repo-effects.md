# A package that changes a repository runs under a licence

Read before changing repository effects, the arming record, a package's declared checks, or the hold on the commit offer.

## The approach

A package may declare a checkout effect outside its own render, such as review instructions or Git hooks. Kendex discovers the package and relays its declared commands and verdicts. The repository owns permission to run the code, and the package owns the rules it checks.

## Why

A repository clone must get its own consent to run catalog code. A checkout-local arming record keeps a person's setup choice with that checkout. Lending that choice to another clone could run code the person never approved there. One configuration owner prevents two packages from rendering or checking the same files.

## Rules

### Consent for a checkout

- Do run package commands as declared. Use a local arming record or the consent for that invocation. An unarmed apply, refresh or check names setup and leaves package code idle. The commit offer can take a setup through the consent rules below.
- Do keep the arming record per worktree. A linked worktree may offer setup using the main checkout's armed package, but still needs its own record. A global install grants no repository consent.
- Never run installed package code from a session hook or a check in an unarmed repository. The exception is commit-guards in a cloud clone with `CLAUDE_CODE_REMOTE=true` and committed SessionStart registration, per [D022](../decisions/D022-cloud-session-hook-arming.md). That exception covers the hook installer alone.
- Do allow an explicit one-run invocation without arming. In consumer refresh, [`kendex bot-instructions-render`](../../crates/cli/src/commands/bot_instructions_render.rs) renders the selected package after staging, with no credentials. The protected environment admits only the default branch, and the manifest must configure the effect. The invocation reports an absent or unconfigured package and writes no record. The [refresh suite](../../refresh/tests/refresh-consumer.test.sh) checks that route.
- Do use `verify --github-repository-settings-from` for the current package's checker and `verify --bot-instructions-from` for an older standalone installation. The latter accepts the current package's standalone-compatible inner launcher or a trusted copy of the older checker. Keep the checker, its launch working directory and its tool directories outside the checked worktree, or outside the project when it has no worktree. Run beside the canonical checker through the [trusted launcher](../../crates/core/src/process/programs.rs) and pass the checked project as an argument. This keeps child executable lookup outside the checked project. Read the checked installation's doctrine as data. The current package's proof also reads the committed review mode. Verification grants whole-file ownership only for files the selected checker compares. It grants no arming or shared-region ownership.

### Ownership of configuration output

- Do select the configuration package once through [`bot_instructions.rs`](../../crates/core/src/bot_instructions.rs). Prefer the successor with repository effects when installed directly or through a bundle. A successor installed only as a dependency needs its own arming record here or in the main checkout to displace an installed predecessor. An unarmed selected owner names setup during an ordinary apply or refresh. The one-run renderer and the trusted verifier can use the selected owner's output without an arming record.
- Do transfer ownership through core setup with disclosure and consent. Keep the predecessor declaration readable for retirement and recovery. Direct package commands can read the worktree's arming inventory but cannot arm or disarm it.
- Do preserve the selected installer's unmanaged-file gate on ordinary renders and one-run refreshes. Use the declared uninstaller for removal and failed-install cleanup, including marked writes before arming. Read surviving installation presence from the removal plan even if the predecessor declares no repository effects. Preserve its shared markers and require redirection when the marked review pointer targets the departing installation. An armed predecessor can recover a failed transfer by rendering current inputs. Report the actual recovery result on refusal.
- Do render through the selected owner after a project apply, including an empty plan. Add its reported whole files and regions to the same action's commit offer. Its checker covers the superseded renderer dependency where it remains an input. Preserve every byte outside an owned `AGENTS.md` region.
- Do use the [selected output mode](../../skills/github-repository-settings/schemas/renders.md#local-output) for direct and staged checks. A staged check reads the effective manifest and tracked settings from the offered index.

### The hold on a commit offer

- Do ask the selected configuration owner's staged checker and each other armed package's staged checker about the candidate index. Leave the repository's index alone. A stale or unread verdict, or a changed package needing setup, holds the offer under [the engine rules](engine.md#the-commit-offer).
- Do read an unarmed package's `configured-by` table from the offered commit's effective manifest. An absent table clears its setup hold unless the action's walkthrough can set up the package using a table in the working tree. A full staged check still refuses marked orphan files.
- Do apply the pending-successor hold only when the current add or apply brought the configuration successor and leaves its setup to the [post-offer walkthrough](../../crates/cli/src/commands/engine_common.rs). Read the successor from package selection. If its configuration calls for a hold under the rule above, name only the successor's setup, including when the selected predecessor is unarmed. The hold itself runs no setup.
- Do accept `--allow-repo-effects` as consent for setup on a commit choice with add, apply or remove. Add and apply also use explicit consent to set up the successor configuration package they bring before rendering. Without a commit choice, the offer sets nothing up. Keep a predecessor installed alongside its successor out of the setup walkthrough. The [refresh and offer checks](../../crates/core/tests/bot_instructions_refresh.rs) cover configuration ownership and holds.

Commits use the repository's committed commit-guards scripts regardless of the tool that makes the commit. The [hook contract](../../skills/commit-guards/references/hooks-and-settings.md) owns the pre-commit staged-check rule. Review holds the checkout and consent boundaries where no check is named.

## The canonical example

Use [the declared effect](../../crates/core/src/repo_effects/declaration.rs) as the entry point for a package effect. Kendex reads the declaration and the checkout's consent before it runs the package's command.

## Revisit when

A harness or git itself gains a per-clone consent record kendex could read instead of writing its own, or another package needs to run at a moment no arming record and no one-run invocation can license.

## Not governed

What each package's checker judges: that package's own `CHECKS.md` or `--help`. What the offer commits: [engine.md § The commit offer](engine.md#the-commit-offer).
