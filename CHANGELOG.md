# Changelog

Notable changes, per [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

Each change lands as a fragment under `changelog.d/`, per [changelog.d/README.md](changelog.d/README.md), and the fragments are collated here at release. An entry states the outcome for a consumer, a migration note inline on a **Breaking:** change, and credit (`— thanks @name`) when the change came from an outside contributor.

## [Unreleased]

## [1.30.0] - 2026-12-17

### Added

- Copilot and Pi selector hints accept family names such as `copilot:opus`, `anthropic/opus` and `github-copilot/sol` without a release number. Pi child agent files continue to use the account's available models for Anthropic family requests.

## [1.29.0] - 2026-12-17

### Fixed

- Codex and Copilot launch preferences, second-opinion commands, and agent bindings can follow model classes. The class defaults are GPT 6.3 Astra for top, GPT 6.2 Sol for standard, GPT 6 Luna for light, and GPT 6.1 Terra for fast. Exact pins stay in effect, and compatible project model-class overrides take precedence over the table at launch. The Claude-only default lets a complete controller account check reach the existing headroom-reset wait when no account has room and a reset is near.

## [1.28.0] - 2026-12-16

### Fixed

- Agent installs now use declared skill assignments, role restrictions, delegation targets, prompts and settings. An omitted model inherits the session model. Kendex adds `AGENTS.md` to Gemini's context files only when the repository requests it. Pi leaves full subagent tool availability to the runtime and keeps declared tool denies. Forking an edited older Claude Code or Pi agent leaves the file intact and refuses if it would restore tool access and Kendex cannot determine who denied it.

  You do: For Pi, update pi-agents-tmux to 3.7.0 or later. To keep values that Kendex previously added, declare them explicitly. In a catalog, use `[role-skills]` for skill assignments by role, `[role-policy.<harness>.<role>]` for role restrictions and delegation targets, and top-level `agent-prompt-prefix` for the catalog-wide prompt prefix. In a project, use `[agent-skills]` for skill assignments and set the per-agent `prompt-prefix`, `role-deny-tools`, `deny-tools` and `allowed-subagents` under `[agent-frontmatter.<harness>.<agent>]` as supported by the harness. Set the model in the agent's `model:` field. Set any prior `pane`, `background`, `sandbox-default`, `nickname-candidates`, `mode`, `reasoning-summary`, `text-verbosity` or `include-custom-instructions` values under `[agent-frontmatter.<harness>.<agent>]` for the harness that uses them. For Gemini context, set `gemini-agents-context = true` under `[install]` in your project manifest. If Kendex refuses to fork an older agent because it cannot verify who denied a tool, keep a copy of your edits and re-create the agent from its source.
- Hosted refresh recognizes when GitHub repository settings has no review files to render and still accepts the older bot-instructions result.
- Consumer refresh sends renders that change scripts or other code, including the adopted refresh workflow, through the rolling pull request. The pull request follows the consumer repository's approval and CI rules. The landing token no longer requests Workflows write. Renders limited to Markdown, kendex manifests, JSON settings outside harness registries, the lock file and the generated-file inventory can land directly when the existing landing conditions are met, including an empty merge queue.
- `kendex project list --json` starts fewer Git processes when checking registered worktrees.
- Fork edited Pi reviewers that used the old implicit role rules and Pi planners that used the old default model when Kendex can verify their previous render. The fork keeps verified tool restrictions still present in the edit.
- Pi helpers keep the parent model when class selection finds neither a usable explicit class override nor an available class member from the parent's provider and maker. The model resolver also honors consumer-configured refusals before an inherited or explicit model starts.

## [1.27.1] - 2026-12-07

### Fixed

- Consumer refresh publishes and arms its rolling pull request when the default branch's merge queue is busy, so the update can merge without another refresh run.

### Security

- The kendex app and CLI build with serde_json 1.0.157, which fixes JSON validation skipped when reading a raw value from a map (RUSTSEC-2026-0649) and a stack overflow when parsing deeply nested untrusted JSON (RUSTSEC-2026-0650).

## [1.27.0] - 2026-12-03

### Added

- `kendex verify --allow-record-trails` accepts older install record hashes for entries unchanged from the base revision whose renders already match their sources. Use it with `--json --base REV --at-record` to keep the typed `record-trails` evidence and all other verification checks.

### Changed

- Consumer refresh loads its environment checks, published-head proof and retired settings list from the release checkout. GitHub repository settings carries the shell settings reader used by both its own commands and refresh. [KEN-2363](https://linear.app/vanillagreen/issue/KEN-2363)

  You do: nothing.

### Removed

- The GitHub platform report retires four old setting names. This ends the 1.24.0 promise to support those four names until 2.0. Jarvis, the item owner, approved the exception in note 1795994704. The removal follows migration of fleet, vg, talk, vsys, hyprtrade and hyprtrade-io. The old `review-gate/scripts/validate-standard.sh` command still warns and forwards to github-repository-settings. [KEN-5693](https://linear.app/vanillagreen/issue/KEN-5693)

  You do: In the `[env]` table of `kendex.settings.toml`, rename `REVIEW_GATE_STANDARD_CONTEXTS` to `GITHUB_STANDARD_CONTEXTS`, `REVIEW_GATE_STANDARD_QUEUE_BYPASS` to `GITHUB_STANDARD_QUEUE_BYPASS`, `REVIEW_GATE_STANDARD_CHECKS_BYPASS` to `GITHUB_STANDARD_CHECKS_BYPASS`, and `REVIEW_GATE_STANDARD_LAND_BYPASS` to `GITHUB_STANDARD_LAND_BYPASS` wherever you set them.

### Fixed

- Consumer refresh can finish on a slower runner without hitting a fixed 30-minute job limit.
- Hosted refresh and CI can render and verify review files for a declared github-repository-settings installation without setting it up in each checkout. Removing the successor preserves review files while bot-instructions remains installed. [KEN-6179](https://linear.app/vanillagreen/issue/KEN-6179)
- On Linux and macOS, stopping `kendex update-pi` now stops npm and its subprocesses. The installed Pi package stays in place if the update is interrupted during npm.

## [1.26.0] - 2026-12-02

### Added

- `kendex project settings set KEY VALUE` writes one setting a package installed in the project declares into its `kendex.settings.toml`, and changes nothing else there. It refuses a key no package declares, a credential, a value a declaration's `# values:` line leaves out, a value the loaders would refuse, and a project whose private env file the shared loader refuses. It answers in JSON with the value written and the value the project's files now hand the package scripts, naming the file it comes from.

### Changed

- The github-repository-settings package now carries the review-file renderer beside the GitHub settings report. The bot-instructions package keeps rendering your review files, and while no review mode is set, github-repository-settings renders and checks through an installed bot-instructions package. The bot-instructions package retires after every consumer has declared the successor and chosen a mode.

  You do: Before bot-instructions retires, add or keep `[skills.github-repository-settings]` and set `GITHUB_STANDARD_BOT_REVIEW` under `[env]` in `kendex.settings.toml` in the same change, using `on` for GitHub bot files or `off` for local review.

### Fixed

- `kendex check` and refresh plans stop warning about settings that installed package templates omit.
- The `kendex check` terminal report summarizes items waiting for the next refresh in one line. Use `--verbose` to see the individual items.
- Keep third-party agent names and labels when they match a retired name from the official Kendex catalog.
- Consumer refresh pull requests use a merge method allowed by the repository’s GitHub settings.
- `kendex verify` passes an installation whose render already matches its changed source, and fails only the install record for it. With `--base` and `--at-record`, a record whose entries are unchanged from the base revision and trail only such renders is reported in the `record-trails` state, which still fails the run.
- Pi delegation keeps targeting a legacy agent that refresh preserves and switches to the current name when the old agent is removed or renamed locally.

## [1.25.0] - 2026-11-28

### Added

- Consumer refresh reports retired settings from the rendered catalog and names the kendex changes in its pull request or direct landing commit.
- Every Pi hook kendex installs names its install, project or global, to a pi-hooks carrier older than 0.19.3, which names none. `ui-copy-note` reads its skills from that install today. Where `PI_CODING_AGENT_DIR` points at a project's `.pi`, one hook file is both installs, and such a carrier cannot say which one started it. In that project `ui-copy-note` then reports `kendex-hook-scope-overlap`, names pi-hooks 0.19.3 and skips its note. Every other kendex hook finds its install from its own path and runs as before. A catalog hook that reads that install declares `reads-registration: true`. In that project such a hook exits 2 under the same key, unless its `safety` line opens `Advisory reader.`.

  You do: if `ui-copy-note` reports `kendex-hook-scope-overlap`, update pi-hooks to 0.19.3 or later, or point `PI_CODING_AGENT_DIR` at a directory outside the project.

### Changed

- A consumer refresh whose render rewrites the refresh caller `.github/workflows/kendex-refresh.yml` now lands through the landing app with no pull request, CI run or review, like any other proved render. The shared workflow requests Workflows write beside Contents write for the landing token, since GitHub refuses an app's push that changes a workflow file without it. A landing app or installation that lacks Workflows write fails the mint, and every update keeps the rolling pull request.

  You do: give the landing app Workflows read and write in its settings, and accept the new permission on each installation.

- With neither compatibility override set, the shared refresh classifier can now mark eligible kendex manifest, JSON settings, or Markdown changes as `trivial` regardless of line count. Changes to catalog sources or the manifest that selects them, kendex locks, harness registries, and paths configured for standard review still take the standard route. An otherwise trivial range keeps the standard route when it cannot verify a changed inventoried render.

- The shared refresh classifier counts Cargo lockfile lines separately when it can verify that the lock belongs to the changed workspace manifest. Its diagnostics distinguish a path outside the render inventory from an inventory it could not read.
- The shared refresh classifier derives CI lane eligibility from workflow inputs and commands, including runner dependencies, and from declared path claims. A refusal to verify a generated file beside ordinary Markdown keeps CI lanes eligible.

### Removed

- Consumer refresh no longer skips the render on a run whose inputs match a saved record. Every scheduled, dispatched and manual Refresh kendex run takes the full refresh path, and no run saves the current-inputs record artifact. The shared release workflow no longer outputs `route`, and the shipped caller template no longer reads it and grants its token only the permissions its jobs use: Actions write for the release job and Contents read for the refresh job.

  You do: nothing

### Fixed

- When a source changed since its last comparison, `kendex check` offers a manual rerun when needed. The suggested command checks the same project and leaves its install record untouched.
- In a copy that follows its default branch and is behind origin's, `kendex check` now names `git pull --ff-only` instead of `kendex refresh` for a package that reads behind, where origin's copy records that package at another commit. The pull brings that record, and a refresh would write a record the copy must not commit. The check offers the pull only where it settles the line: the checkout is on the default branch, has no commits of its own, and its install record is the committed one. Otherwise it keeps naming the refresh. Where the report names the pull, its `Next:` step is that pull, not a project refresh: the refresh rewrites the install record, and git then refuses the pull. Where kendex cannot tell which fix applies, because git cannot answer or origin's copy of the install record cannot be read, the line names neither and says so, and `kendex check --verbose` shows the cause. The check reads only what this clone last fetched. In `kendex check --json`, this fix carries the remedy verb `pull`.
- When a catalog has yet to be downloaded, kendex names `kendex source refresh` as the fix.
- A consumer refresh whose render would land through the landing app but meets a busy merge queue no longer opens a pull request. The run prints `refresh-land=skipped value=queued` and `refresh-state=deferred reason=queued`. A later refresh run that meets an empty queue lands the render with no pull request, CI run or review, where the repository's rulesets take the landing push.
- Retained refresh drafts link to an oversized catalog report only when the linked commit contains the report from the current run.
- The shared v1 consumer refresh workflow's classifier honors `HARNESS_CI_TRIVIAL_SETTINGS` and `HARNESS_CI_TRIVIAL_MAX_LINES` from the target branch's committed settings and warns when it uses either override. Remove the overrides to use the current trivial defaults, and use `HARNESS_CI_STANDARD_PATHS` for paths that still need standard review.
- Update download errors report the correct attempt count across curl versions.
- Warnings about unfetched installed versions carry a typed `source-refresh` remedy in the desktop bindings. The Updates page and `kendex updates` render the existing advice from the drift report's shared templates.

## [1.24.0] - 2026-11-24

### Changed

- `kendex project list --json` includes every registration when Git cannot classify a folder. The affected folder has a `git-unclassified` state and a `cause` field with the Git error.

### Deprecated

- The opt-in GitHub platform report moves to github-repository-settings. The old review-gate path and settings warn through the 1.23 release window and remain supported until 2.0. The retired app, environment and secrets keys are ignored. review-gate now installs github-repository-settings; whether it or bot-instructions renders the review files depends on whether a project receives it only through review-gate or lists it directly or through a bundle, as the migration guide's table sets out.

  You do: Update the report command and settings using the [GitHub platform checks migration guide](https://github.com/vanillagreencom/kendex/blob/main/skills/github-repository-settings/references/platform-checks.md#migration-from-review-gate).

### Removed

- Consumer refresh drops the compatibility it kept for consumers moving to the shared refresh workflow. The review-gate refresh template and writer template, the `workflows/retire-consumer-writer.md` removal guide, `refresh/adopt-refresh.sh --retire-writer` and its `refresh-warning=legacy-writer` warning are removed, and adoption no longer writes an inventory record for `.github/workflows/kendex-refresh.yml`. Every consumer runs the shared caller and no consumer run prints the warning, so this lands one minor release after the last consumer moved, under the consumer refresh exception in the release standard. `.agents/skills/review-gate/scripts/install-latest.sh` still warns and forwards until 2.0.

  You do: nothing if `.github/workflows/kendex-refresh.yml` calls `vanillagreencom/kendex/.github/workflows/refresh-consumer.yml@v1`; otherwise run `refresh/adopt-refresh.sh` from a kendex release checkout in the consumer root and commit the workflow it writes.

### Fixed

- A consumer refresh whose `kendex verify` fails only on declarations the consumer's own manifest withholds, such as a hook whose required companion a `harnesses` line leaves out, now opens or updates its rolling pull request as a draft that names each finding and the manifest line it comes from, and arms and lands nothing until verify passes; the next refresh after the fix marks it ready. Any other verify failure still stops the run with no pull request.
- `kendex add --harness` no longer narrows a package another installed package that is switched on requires below the tools that requirer runs on: the added pin keeps those tools, and the add says so, so the next refresh keeps the requirer and every hook that needs it, such as the lane-mail hooks after `kendex add --hook lane-mail-prompt --harness copilot`.
- `kendex check` and `kendex updates` now name the fix when a pulled install record names a catalog version this machine has not fetched: `kendex source refresh`, which fetches the catalog and writes nothing in the project. Before, the line only said that the next source refresh would try again. After a pull changes the install record, the next check reads the package again instead of offering the refresh the old record called for, also where the pulled manifest has no enabled source left. In `kendex check --json`, this fix carries the remedy verb `source-refresh`. `kendex updates` now prints every warning's fix under it, as `kendex refresh` does.
- A consumer refresh whose render drops a path from the lock's emitted paths, such as a pruned package or a removed or renamed per-file agent, hook or command, no longer lands on the default branch directly. It keeps the rolling pull request instead, which merges under the consumer's own rules, and the run prints `refresh-land=skipped value=path-removed`. A render that removes a file inside a package the lock still emits lands as before.

## [1.23.0] - 2026-11-20

### Added

- A consumer refresh's Consumer settings section now names the setting that replaces a renamed one, such as `AGENT_RUNTIME_ACCOUNT_MAX_PCT` for `ORCH_LANE_MAX_PCT`, beside the row that reports the old name as retired.
- Refresh and `kendex check` flag saved settings that match a package default. They also flag undeclared keys when verified package templates establish that no installation declares them. Add `# keep-default` after a value to keep an intentional default match without a notice.

### Changed

- Automatic package updates skip a consumer when its lock records rule out every changed package. Shared inputs, incomplete package comparisons and missing or unreadable lock evidence keep delivery. An unreadable dispatch receipt leaves delivery to the daily refresh. A full Refresh kendex run from this release adopts the updated caller. A dispatch with a clear gate can then use one runner job.

  You do: nothing
- A consumer refresh whose committed settings scan fails now names the file it read, `refresh-error=settings-extraction value=<checkout>/kendex.settings.toml`, instead of the checkout's `.agents/skills/orch` folder.

### Removed

- The consumer refresh no longer checks the controller preference. Its pull request and run summary carry no `## Settings` section for refused or deprecated preference entries, and its run log no longer prints `refresh-settings=orch-absent` or a `preference-deprecated` line. A controller start or succession refuses an invalid entry where the runtime reads it, with `preference-invalid entry=…`. `## Consumer settings` still names retired settings.

### Fixed

- A review-file package that arrives only because another package requires it no longer takes the repository's review files over from an armed bot-instructions. bot-instructions keeps rendering and checking them, so `kendex verify` and the commit offer still catch drift, and `kendex apply` and `kendex refresh` name the pending setup. An add or apply without `--allow-repo-effects` that installs the new package while bot-instructions stays in charge commits nothing and names that setup, in a main checkout, a linked work tree and a fresh repository alike, so a yes to the setup after the commit offer no longer leaves the review files changed after a reported commit. That run names one step, the new package's setup: a linked work tree no longer asks to set bot-instructions up there first, bot-instructions is not named as a second package to set up, and where the add or apply brings both, the setup kendex asks for after the commit offer is the new package's alone. The held offer points to that question only for a package it will ask about, and to the package page for any other. Where the manifest has no `[bot-instructions]` table, the new package renders nothing, so the add or apply commits. A table added to `kendex.toml` but left out of the commit still holds it when the add or apply can set the package up after its commit offer. Set the new package up on its package page, or add the requiring package, or apply a hand-written declaration of it, with `--allow-repo-effects`, to move the files to it. That add or apply runs the setup once, before its commit offer, so its commit carries the new package's files, and the offer still sets up any other package it brings that holds the commit. Where it brings bot-instructions too, only the new package is set up, and a setup that fails is not run again at the commit offer.
- Accept the safety finding on the launch flag table of the agent-runtime skill's runtime, which emits `--dangerously-skip-permissions` only for a caller's bypass permission intent.
- A skill that ships a crate built in place is read and rendered without the build tool's output: a directory holding a `CACHEDIR.TAG` with the Cache Directory Tagging Specification's signature, such as Cargo's `target/`, is left out at every depth of a skill, so a large binary there no longer makes the skill unreadable, and a `build/` or `target/` an author wrote by hand stays content.
- The `dependencies.commands` floor check runs a command at the path it was found on PATH instead of resolving its symlink first, so a toolchain proxy such as rustup's `cargo` reports the proxied tool's version and `kendex check` no longer warns that `cargo` is below its floor on a rustup install.
- The safety score reads a Rust file's comments, its `#[cfg(test)]` code and the Rust files under a package's test directory as naming a switch, not using it, and so reads the operands a shell test compares with `[`, `[[` or `test`, so a test's data or a doc comment no longer counts as turning permission prompts off; a string literal in shipped Rust code still does.

## [1.22.2] - 2026-11-18

### Changed

- Model classes prefer GPT-6.2 Sol for `standard` and GPT-6.2 Astra for `top` on Codex, Copilot CLI and Pi when the harness advertises them. Older available releases remain usable.

  You do: in `kendex.toml`, update copied `model-bindings.codex` and `model-bindings.copilot` entries or explicit model pins to `gpt-6.2-sol` and `gpt-6.2-astra`; removing these static bindings inherits the session model.
- Pushes repeat no content checks from pre-commit or range checks owned by merge-group CI; only explicitly enabled binary growth checks remain at pre-push.

### Removed

- Remove the blanket lint-suppression spelling check and Rust bare-allow count ratchet from commit-guards. A dispatcher call or setting naming `suppression-ban` now warns and skips it.

  You do: remove `suppression-ban` from `COMMIT_GUARDS_CHECKS` and stop calling its script directly; nothing replaces it.

### Fixed

- `kendex add --allow-repo-effects` no longer prints a render-skipped instruction for a package it sets up in the same run.
- Arm every new rolling install-record head for the merge queue, including when another pull request is queued, and fail the run if arming fails.
- Give paginated consumer refresh input reads more time to finish within a shared read budget that leaves time for the full-refresh fallback, and report each read’s duration and the failed proof and exception when a read cannot complete.

## [1.22.1] - 2026-11-16

### Fixed

- Guard help now documents the three exit statuses for checking hook arming and the exit-status taxonomy for the other guard verbs.
- Hourly refreshes can skip idle work in repositories with more than 1,000 runs in their older refresh history.
- Templates keep folder catalogs distinct, including folders whose names differ only by `.git`, and preserve the selected catalog's kind and declaring scope. Older templates keep unique catalog matches, including native Windows folder paths; ambiguous matches remain visible and unresolved. Older relative folder references resolve correctly, adding the same package keeps one member even before subscribing, targeted removal keeps members from other catalogs even when removing an older unsubscribed entry, and disabled destination catalogs refuse installation before any template files change. Operations that need no catalog declarations work even when an unrelated project's manifest cannot be read.

  You do: save an ambiguous older template member again from its catalog.

## [1.22.0] - 2026-11-15

### Added

- Jarvis satellites can retain matched answers and forward within one explicitly confirmed live session. Individual forwards remain unchanged on every version.

  You do: send session-scoped records only to the kendex version carrying this change.

### Changed

- CI installs kendex through harness-ci's sole release installer. Managed CI, catalog checks and the retained writer use the new source and rendered paths. Release selection and credential isolation stay the same. The old review-gate entry point forwards with a migration warning until the next major release. Consumer-refresh compatibility files remain available.

  You do: refresh the installed harness-ci and review-gate packages through your existing refresh workflow, then change custom installer calls from `.agents/skills/review-gate/scripts/install-latest.sh` to `.agents/skills/harness-ci/scripts/install-latest.sh` (source checkouts use `skills/harness-ci/scripts/install-latest.sh`).
- `kendex marketplace check` refuses a settings template key that starts with `_kendex_`, the prefix the shell settings loader keeps for its own variables, and the app offers no field for one: every load of a file holding such a key fails. The Bash loader also refuses assignments to integer, array or name-reference destinations so settings values stay data, with a file, line and key diagnostic.

  You do: rename any template key that starts with `_kendex_`, and use ordinary scalar variables for settings destinations.
- `kendex.toml` moves to schema 8. Skills kendex forks, adopts or installs from a template's `shared-copy` member record `links = "shared-tree"`, and so does a package kept on unsubscribe when it came from a path catalog or from a fetched catalog whose recorded delivered places agree. A template's plain copy, and a kept package whose delivered places nothing records, stay untagged. A template saves a converted skill as a `shared-copy` member. A local or in-place skill declared without the key installs exactly as before; a path-catalog skill never carries the key, and its links are converted from its catalog folder at every place it installs. A kendex older than this release refuses a schema 8 manifest and a template index holding a `shared-copy` member, leaving both files unchanged.

  You do: upgrade kendex on every machine that applies this project or uses your templates; the next apply rewrites `kendex.toml` to schema 8 itself.

### Fixed

- Changed rendered files and hook registrations now replace each file atomically, keeping its permission bits so readers see complete contents during apply. On Unix, replacement temporaries start owner-only to protect retained private configuration.
- Keep folder marketplaces whose names differ by `.git` separate in marketplace cards and saved bookmarks.
- Relative links in skills from a path catalog reach the same file once installed, at the shared tree and at every tool's copy, and keep reaching it after the skill is kept on unsubscribe, adopted, forked or imported into a catalog. A skill saved in a template reads its links from the shared tree of whichever scope installs it. Adopting or keeping a personal skill under a linked `~/.agents` preserves its shared-tree link spelling. Links within a skill, to sibling skills or already reaching their target keep every byte. A link whose target lies outside the project, the catalog it is imported into or, for a personal skill, the volume holding home keeps its spelling and warns in plain words, at install and from the command that moved it, in the terminal, with its fix and its `agent-link-unrepresentable` or `skill-link-kept` code beneath it, and in the desktop app, where an import lists them on its result and every other move shows one notification per link. In the desktop app, an unsubscribe whose call fails before it answers now closes and says the result is unknown, since it may already have landed, where it showed a refusal before.
- Accept GitHub App installation tokens in `KENDEX_GITHUB_TOKEN` during installation.
- Keep the rolling install-record pull request out of a busy merge queue, and exclude its own entry when deciding whether the record can land.
- `update-pi` fetches each remote catalog its packages come from before it compares or installs them, so one run installs the release the catalog names now. When a catalog cannot be fetched, or no longer has the branch or tag its packages name, the run reports them as not evaluated with that cause, leaves them as installed and exits with an error, instead of reporting an older cached release as updated or up to date, or the package as unsupplied or not installed.
- Hourly consumer refresh checks skip the second runner when their shared input proof finds no work, while still releasing stuck environment gates.

  You do: from each consumer checkout, run the new kendex release checkout’s `refresh/adopt-refresh.sh` to enable the job skip.

## [1.21.0] - 2026-11-12

### Added

- `kendex project settings` shows where the saved settings of the projects on Projects differ: each value, the projects that hold it and the file it comes from. It reads the private env file, both settings files and the package default, never shows a credential, names each project it cannot read, and changes no file.
- `kendex update-pi` takes `--project-path PATH`, as `refresh` and `apply` do, registers the project it names after the update, and, like them, refuses a project write from a marked lane worktree or into another checkout unless `--lane-refresh` is passed; `kendex check` run in a linked worktree names it with the main checkout's path. A personal Pi package the named project already holds is not installed a second time by `update-pi` or by `refresh`, whether or not the project ends up on the projects list, since Pi would load it twice.
- `kendex project list --json` prints the projects list as one JSON array, each entry giving the registered folder exactly, its state (`ok`, `folder-not-found`, `not-a-folder` or `unreadable`) and, where the folder's own git repository is checked out there as a linked worktree, the main checkout. A linked worktree that only encloses the folder's repository, such as one holding a submodule, is not reported. A program can now tell a folder whose name holds a newline, or ends like a worktree note, from the folder the plain rows would show it as. Where git cannot say whether a folder is a worktree, the command fails and names the folder. The plain rows are unchanged.
- `kendex source refresh --in-use` refreshes only the sources the scope's installed packages and bundles come from and the sources its install record names, leaving any other subscription alone; one of them that was never fetched and cannot be reached still fails the run.
- The repository is a Nix flake that builds the kendex CLI on x86_64 and aarch64 Linux, so a Nix configuration can install the command or declare it as a dependency at a pinned commit. Catalog and registry operations need no separately installed Git or curl. `kendex update` leaves a command in the Nix store in place and names the Nix route that moves it; the desktop app's update card names Nix as the command's installer.
- `install.sh` takes a GitHub token in `KENDEX_GITHUB_TOKEN` and then looks up and downloads the release through `api.github.com` as that token's user, so an install or update keeps working while GitHub refuses anonymous downloads. The token goes to `api.github.com` alone, never into curl's arguments or the installer's output, and a `.curlrc` does not apply to the requests that carry it; a refused token stops the install with `github-token-rejected` instead of falling back to anonymous requests. Without the variable, or with it empty, the installer sends the same anonymous requests as before, and it does not read `GH_TOKEN` or `GITHUB_TOKEN`.
- A skill's `SKILL.md` can name hooks from its own catalog under `dependencies.hooks`, and installing the skill installs each hook, with its settings entry, on the skill's tools that the hook's own `harnesses` line names. A hook you kept removed or declared off stays that way, and the skill warns that it is missing. The package page lists these hooks with the skill's other dependencies. The docs-writing skill uses it, so a repository that installs docs-writing gets the docs-writing-note hook on its next refresh.
- `kendex refresh` offers to remove a settings comment block left with no key under it when its bytes are exactly a block a package template seeded, from the template now or the one installed before. It lists each removal and asks: `--yes` accepts, and declining, or a run with no terminal and no `--yes`, keeps the comments while the rest of the refresh still writes. Consumer-written comments and comments above a live key are never touched.
- Repository setup transfers the configuration effect to its selected package while keeping the previous package installed. A failed install restores the previous effect and arming record under the existing setup consent.
- `verify` accepts `--project-path PATH` to check an unregistered checkout, using the same project target as `apply` and leaving the projects list unchanged. Its note on a package not yet in the install record, and its prune or remove advice, name that checkout. Its `remedy:` data and `update-pi` details name only the scope, so run those from inside the checkout.
- Verify JSON includes each recorded installation's source identity alongside its emitted positions, so tools can distinguish catalog renders from project-owned in-place content.

### Changed

- Install records use compact format 12, storing shared installation and removal facts once instead of repeating them for each entry. kendex still reads format 11 and preserves its offline removal evidence. Older kendex builds cannot read format 12.

  You do: nothing (migrated on apply)
- `kendex remove`, `kendex update` and `kendex update-pi` now draw in a terminal like `refresh` and `apply`, with colour and a mark on each line for what it needs from you; a pipe, `NO_COLOR` and `TERM=dumb` still get plain lines. `kendex remove` asks about what nothing needs anymore with one key, `s` to remove it too or Enter to keep it, and the question names only what a yes removes, then counts and lists the changes it adds. A leftover the sweep keeps, such as one you edited, is not named. With no terminal and neither `--sweep` nor `--no-sweep`, `kendex remove --scope all` now stops before any scope is written, where before it wrote the scopes ahead of the one that needed the answer. It stops only where the sweep would change something: a leftover the sweep would keep anyway, such as one you edited, no longer needs either flag. In plain output, a `kendex remove` warning now prints as `refresh` prints it, naming the tool where it has one and adding a `  fix:` line where it has a fix. When `kendex update-pi` cannot save the install record for one place, it goes on to the other places, counts every package it installed in its closing line, still offers the commit, and then exits with the error. Before, it stopped at that place, with no closing count and no commit offer. A commit offer that fails is named beside the run's other failures, not in their place. A drift snapshot that will not derive is now a warning, as in `refresh`, not the run's error, so a run with no other failure exits 0. `kendex update-pi`'s plain warning that a project could not be registered now starts with `! warning: `. Where the locale is not UTF-8, `kendex update` prints `updating <old> -> <new>` with an ASCII arrow. In a terminal, the closing line of `kendex remove`, `refresh`, `apply` and `add` puts the project folder whole on its own line under the outcome. In a terminal, a file path in a line kendex writes itself no longer splits across lines: a path that does not fit starts a new line and stays whole, so you can copy it, for example the folders `kendex update-pi` names when Pi loads a second copy of a package; an error's own text, another program's lines, such as diff lines, and the settings file `kendex project settings` names after `from` still break where they meet the edge of the terminal.

  You do: in a script that runs `kendex remove` with no terminal, pass `--sweep` or `--no-sweep`.
- `kendex project`, `kendex source`, `kendex marketplace` and `kendex check --catalog` now draw their lists, outcomes, warnings and checks in colour with status marks on a terminal, as the other converted commands do. A pipe, `NO_COLOR`, `TERM=dumb` and `--json` print the same text as before, apart from the two changes below. A source or subscription change, or an unsubscribe that keeps its packages, now says what it changed before it names a step after the change that failed. Before, that failure hid a change that was already written. When `kendex marketplace submit` refuses, it now says first that it did not submit because some checks did not pass, a check it could not read included, and then tells you to fix the checks marked above and submit again. Before, it named only the rows marked ✗ and offered `--dry-run` as a second step. On a terminal, a table no longer breaks a word or a name in the middle, and these lists keep each path whole; a row too wide for the terminal runs past its edge.
- `kendex apply` and `kendex refresh` name `update-pi` for every declared Pi package whose installed copy or install record does not match its declaration, which their own write does not install and which Pi does not already load from the other scope: `settle-with=update-pi scope=project` (or `scope=global`) beside the packages and, where nothing else is left and `update-pi` can read every declared package, `finish-with=update-pi` with the same scope on the closing line, each with the project when `--project-path` named it. A package `refresh` leaves for `update-pi` because its install runs a process is named the same way, and the refresh still exits clean. Before, `apply` and such a `refresh` closed the scope as up to date. A declared package neither the run's write nor `update-pi` settles (one Pi already loads from the other scope, one whose install record names another source, one whose source would not resolve, one whose copy or record would not compare) is listed under `left unsettled` with why, the run does not close as up to date, and neither `update-pi` nor the take-over is named as the scope's finish beside it. While a package is left for `update-pi`, the take-over is not named as the scope's finish either, since it does not install it. A Pi extension filter the same run writes is settled by that run: it does not hold back `finish-with=update-pi`, and `kendex refresh` no longer reports it as a failure after writing it. `kendex check`, and the session hook that runs it, draws one line for each declared Pi package from the same answer `apply` reads, judged as `check` runs and never from the last `kendex updates` evaluation: `update-pi` where `apply` leaves the package for it, and the reason with no fix where neither settles it. So `check` comes out clean only where `apply` leaves no Pi package, and after the person removes the copy Pi loaded from the other scope, restores a source, or moves a pin, it names `update-pi` at once. A muted update no longer silences that line: `kendex updates` lists it marked `[ignored]`, as before, the app keeps it out of its update list, and a pin is the way to hold a package. `kendex updates` warns about a package `update-pi` leaves instead of offering it as an update.

  You do: to keep a muted Pi package at the version it has, run `kendex pin pi-extension <name> <version>` instead of relying on the mute.
- `kendex refresh` and `kendex apply` recover a version 10 project lock in their own write, with no hand move: the old record moves to `.kendex-lock.v10.json` under the same consent as the rest of the plan, renders whose bytes match it are replaced at the declared revision, and every other file stays a conflict. Where `.kendex-lock.v10.json` already holds the same record, as a checkout back to a commit from before an earlier recovery leaves it, the recovery goes on and leaves that file as it is; a link at the lock path, or a different record aside, still refuses and says why. A Pi package whose source moved on since the old record installed it is updated by the same refresh, under its consent, where the installed copy still matches that record; an edited copy is left as it is. The recovery's own write offers no repository effect again for a package the old record carried; one it leaves on a conflict the take-over replaces has its effect offered when the take-over installs it, as every install into a checkout does. Packages the old record lists that `kendex.toml` no longer declares stay as unmanaged files. Where one take-over settles every conflict left, in any scope, the conflicts section and the closing line name it as `finish-with=apply replace-unmanaged` in place of a command line, adding `allow-repo-effects` when it installs a package with a repository effect and the project when `--project-path` named it, and `kendex check` names the same take-over for each unmanaged copy the plan it ran measured, and `kendex apply --plan` where it read an earlier check's verdicts; beside a hand edit or a conflict the take-over cannot settle, each conflict keeps its own way out and no scope-wide take-over is named. `kendex check` reports a version 10 lock a refresh can recover as needing that refresh, exiting 1 instead of 2, and one the recovery would refuse, a project with no readable `kendex.toml` to rebuild from among them, as a scope it could not check, with the reason.

  You do: nothing (migrated on apply)
- Apply, refresh, verify and commit offers select the declared GitHub repository settings effect before bot-instructions. A selected owner that is not set up runs no renderer or automatic checker. Apply and refresh name its setup step when skipping a render; commit offers name it when missing setup holds the commit.

  You do: Set up the GitHub repository settings package in each checkout after adopting its repository effects.
- review-gate no longer sets up or checks the review-secret environment and the review app's installation: `provision-environment.sh` and `validate-standard.sh --environment-only` are removed, the standard report drops its app, environment and secret-placement rows, and the refresh report lists `REVIEW_GATE_STANDARD_APP`, `REVIEW_GATE_STANDARD_ENVIRONMENT` and `REVIEW_GATE_STANDARD_SECRETS` among a consumer's retired settings. Refresh adoption still checks the caller's environment before it changes any file.

  You do: Delete those three keys from `kendex.settings.toml`, and set up the review-secret environment and the app installation with your organization's own tooling.
- Commit offers find bot-instructions review files through the package's `render --discover` listing instead of its preview, so a hand-written file at a generated path stays out of the offer whatever the preview does with it. A project whose installed bot-instructions copy predates `render --discover` still gets its offer from the older preview.
- An installed copy of a skill now carries one frontmatter key set for every tool: `name`, `description`, `license`, `compatibility`, `metadata`, `allowed-tools`, `argument-hint`, `user-invocable`, `disable-model-invocation` and `repo-effects`. `dependencies`, `summary`, `tags` and other keys stay in the catalog, where install, `kendex check`, the Library, fork and import read them. `metadata` keeps its string values, quoted. Where a skill writes no `compatibility`, the copy states its required commands as one. `kendex check` reads a skill's command declarations from its source at the installed revision, and reports a source it cannot read, or one it has no time left to read, as could-not-check. An in-place skill keeps its authored file. The first plan after this release reports every copied skill whose catalog frontmatter carries a key the copy cuts, or `metadata` the copy re-quotes, as having newer content, and refresh rewrites it. A safety finding in a copied skill's `SKILL.md` body, in a plan or the available-package preview, is cited at its line in the catalog file, the line `kendex check --catalog` cites, where the project's own instructions leave the body as published. A finding inside the cut frontmatter is cited with no line number. Fork and import of an edited copy put the cut keys back from the catalog file at the revision named by the install record that wrote the copy, the same record for every tool that reads a shared copy, and the Library reads a copy's summary and tags at that record's revision. A fork refuses, and import lists the edited copy as not importable, where no install record names the copy, the copy's install record names no installed path (a record written before kendex recorded install positions, kept since because the copy was edited), a repository source's record names no commit, the source now reads another catalog than the record names, that file cannot be read, or either frontmatter does not parse. Comparing an install with a catalog version reads that version's `SKILL.md` with the copy's description bound and key set, so the keys a copy leaves out show no difference.

  You do: nothing (migrated on apply)
- Removal now uses recorded dependency ancestry to keep the same items removed when a catalog is unavailable, including dependencies of hooks withheld from a tool. Lock version 11 gains optional `requirerProvenance` facts. Older writers discard them, and older verification can reject the new serialization. Removal refuses when a legacy or rewritten record lacks the ancestry needed to decide whether a requirer stays, when a local edit holds an item or its record is marked as one a hold kept as it was, by a local edit, even one since undone, or by a catalog that would not read, and no record roots it while the read cannot account for every declaration (a catalog, item or set it could not read, or a dependency it could not satisfy), and when a set carries an item declared from another catalog and the record holds no reading of that set, as is always so for a local folder catalog's set. Otherwise, where no reading roots an item and the read cannot account for every declaration, removal keeps the item removed when its record names a requirer or set that stays, as before.

  You do: if removal reports missing provenance, follow the step it names: `step=apply`, apply with the catalog readable using a build that records requirer provenance, removing what it reports left over, and retry; `step=resolve-edit`, resolve the local edit to the item it names or apply with `--discard-edits`, with the catalog readable, and retry; `step=retry-readable`, retry the removal once the catalogs as they sit now, which can differ from the revisions the record holds, account for every declaration, starting with the causes the refusal names; and if it reports a set's reading missing, retry while that set's catalog is readable and still carries the item, or remove the set with it.
- A consumer refresh lands a render its own run committed on the default branch, with no pull request, where the optional `KENDEX_LAND_APP_ID` and `KENDEX_LAND_APP_PRIVATE_KEY` pair in the `kendex` environment mints a token, every project takes its packages from kendex's catalog at `main` alone, the merge queue holds no entry, and the branch's rulesets let that token push. Every other refresh, and a push a ruleset refuses, keeps the rolling pull request. The adopted refresh caller forwards the new pair, and adoption refuses repository or organization Actions copies of it.

  You do: nothing (migrated on apply)

### Fixed

- Required agents' assigned skills keep independent dependency revisions, retain their own installed revisions during locked writes and recorded verification, and update without refreshing the assigning agent; fresh assignments install the same revisions in either agent order.
- Required agents bring assigned skills to missing tools even when another item already installs the skill elsewhere. Explicit skill tool restrictions stay in force and produce one warning per agent and missing skill.
- Agent rendering preserves Markdown link and image labels that look like file citations, while rebasing their destinations and standalone citations.
- Desktop app builds no longer leave generated Tauri schemas marked as changed in Git.
- `kendex check` recognizes skills installed through dependencies or bundles for agent assignments, including inherited reviewer assignments, without asking you to add them again, and still asks for a skill missing on any tool a bundle also installs the agent on.
- `kendex check` no longer reports an optional commit-guards installation as needing attention before local adoption; missing helpers after recorded adoption and unreadable state remain findings.
- Hook plans describe disabled installations and registration removal to match the actions apply performs.
- The background refresh now removes the drift snapshot and copies memo of a project whose folder was deleted, and copies memos an older kendex wrote, so kendex's drift data folder no longer grows with every project you remove.
- Avoid repeated project-change scans when startup reads the same project list again.
- Returning to an installed package you already opened shows its Files tab from the answers it already read, without reading the package or its place again. A write, a source fetch, a rescan, a window refocus, a newly installed commit or a different place or installation still reads the current files, and a read that failed is asked again.
- Each git call and other tool kendex runs returns as soon as the tool finishes, instead of waiting at least 10 ms, so sync, planning, apply and checks that make many git calls finish sooner in the app and the CLI.
- An agent a skill requires through `dependencies.agents` now installs with the skills its catalog assigns to it. A consumer `[agent-skills]` row for the agent replaces that assignment with the row's skills from the same catalog. An assigned skill the scope already holds keeps its own declaration and revision. kendex switches on a held skill that another item brought in switched off, while the agent is on. A skill you declared off stays off.
- Managed Jarvis sessions receive the context handoff mark without registering as a repository overseer, including Copilot sessions using SDK context readings. Registered overseers retain their existing turn-end checks.
- A project folder whose `.git` file names a git directory that no longer exists, a linked worktree whose main checkout was moved or deleted, is no longer read as a folder outside any repository. A command that asks git about such a folder, one that writes the project, `check` or `project list --json`, now reports that git could not read it, naming the missing git directory, where before it skipped the repository's own checks as if there were none. kendex also names a main checkout whose name holds a newline whole, in `project list` and when it sets a repository up from its main checkout, where before it named the folder the name's first line spells. A worktree added from a bare repository is no longer said to be a worktree of that repository's git directory: `project list` reads it as a worktree with no main checkout.

  You do: in the main checkout run `git worktree repair <folder>`, or, where that checkout is gone, delete the folder's `.git` file.
- Lane selection derives an unmeasured session rate from use since the window reset. Fleet can use accounts with session room after a recent reset.
- Hourly consumer refresh no longer re-renders on every run in the 24 hours after a refresh pull request merges. Once a full run records current inputs, later runs in that window skip the render while the inputs stay current and no rolling pull request is open, and still answer review threads on the merged pull request. Before it classifies a pull request with an unanswered or unresolved automatic review thread, the run refreshes only the sources that pull request head's packages come from and the sources its install record names, through `kendex source refresh --in-use`. A run that skips the render saves no current record.
- `kendex refresh` on a machine that never fetched the project's sources now also fetches each subscription the committed install record names, even one no installed package uses, so the `apply` and `verify` that follow pass instead of failing the record row because that source's mirror cannot serve its revision. A subscription the record does not name is still not fetched.
- CI can recognize declared product-text Markdown files outside the default documentation paths while preserving the checks that claim those files.

  You do: to opt in, set `HARNESS_CI_DOCS_PATHS` to a space-separated string of exact Markdown paths under `[env]` in your default branch's `kendex.settings.toml`, keep each file claimed by its checking lane in `.github/ci-lanes.conf`, and gate those checks through the shared `lanes` and per-lane outputs.
- Claude lane picks use the host's measured weekly headroom when a token-route home has no local credential file.
- A first `kendex add` that names a repository this computer never downloaded, such as `kendex add vanillagreencom/kendex --bundle jarvis` on a new computer, downloads it and installs instead of refusing. `kendex source refresh --global` now downloads the default catalog when your personal setup has no manifest yet, so refreshing repairs a "has not been downloaded yet" refusal.
- Report skill dependency declarations as incomplete when a non-UTF-8 SKILL.md prevents reading them.
- On a terminal, `kendex show --files` keeps each file path on one line, including a path that holds a space, so you can copy it. Before, a long path with a space broke across two lines. Piped output does not change.
- On a color terminal, `kendex refresh` titles the list of changes it wrote with their count instead of drawing the title as one more finished change, and keeps each written location on one line, a location with a space in it included. The line at the top of a run keeps a long project folder on one line under the command name instead of breaking it inside a folder name.
- `install.sh` tries a release download again when GitHub answers 408, 429, 500, 502, 503 or 504, up to eight tries 10 s apart, whatever exit code curl reports, so a short GitHub release-download error no longer fails an install. Each retry prints `download-retry=<status>`; a 404 or a refused connection still fails at once.
- Removing an item that a readable folder-catalog set no longer carries now succeeds without removing the set. Unreadable or missing sets still refuse the removal, as do still-listed members the catalog can no longer account for. If another declared carrier cannot be read, the removal stays recorded even for an item captured only in a dependency's install record, so repairing that carrier cannot restore it.
- Session checks show superseded source comparisons as pending with their evaluation age, without counting them as attention. Pending comparisons stay non-clean with exit 1; unreadable current comparisons keep every distinct cause visible with exit 2, and refresh requests no longer imply that refresh is running.
- Remove a Pi package's leftover instructions during apply after Pi has already removed its registration and package directory.
- Automatic consumer refreshes skip commits and pull requests when only project lock records change, and publish the current locks with the next content change.
- `kendex refresh` asks once about a Pi package update and the writes after it: the question lists every change it counts, the run asks again only about a change it did not list, the closing line names the changes it made, and a write stays reported when a later step fails. In the app, an update, version change, removal, switch on or off, file replacement, fork or "Manage these files" whose step after the write fails no longer reports the write as refused: the app says the change and then names the step that failed, before it offers the commit. "Install as new package" whose answer was lost on its way no longer reads as refused with the name dialog still open, which could install the package twice: the app says it could not tell whether the install finished and shows what is on disk. The commit offer now draws a blocked state as a failure in the terminal and the app, and the app offers the same commit choices as the terminal, each naming the branch or pull request it changes.
- Automatic consumer refresh now leaves an unchanged published head and its existing arm or hold untouched. A run that publishes no new head defers automatic merge and queue admission, including after an earlier failed merge group.
- Catalog checks cite a root skill as `SKILL.md:<line>` without a leading slash, while nested skill citations retain their catalog path.

### Security

- Update the app updater's TLS dependency to rustls 0.23.46 for the grouped security fixes.
- Update the desktop app updater's dependencies to use a patched ZIP library while retaining signed update and digest verification.
- Update the UI development dependency Vite to 8.2.4 to fix Windows editor command escaping (GHSA-698v-4r3x-3vcv).

## [1.20.0] - 2026-10-18

### Added

- Automatic consumer refresh can update declared projects inside one checkout through `KENDEX_REFRESH_PROJECTS`. Their renders enter the same refresh pull request.

  You do: set `KENDEX_REFRESH_PROJECTS` in the root `kendex.settings.toml` `[env]` table to the project paths separated by semicolons, such as `"packaging/jarvis-home;another/project"`.
- `tier-model claude --model WORD` returns a managed-launch family alias without runtime context and applies consumer model-class overrides. An override for another provider refuses with `unsupported-managed-model`.

### Fixed

- Pi engineer agents omit scout from their default delegates when the consumer does not install scout for Pi. Body-only forks preserve that list. Explicit delegate overrides keep their configured values.
- Refresh adoption accepts a kendex release checkout inside the consumer without recording its temporary template path in the generated-file inventory.
- Hourly consumer refresh skips checkout, installation and app token creation when its saved inputs remain current and no rolling pull request needs review work. Consumers with other catalogs or revision overrides keep full update checks.

  You do: adopt the current refresh caller to enable the input check's read permissions.
- Refresh can commit updated bot-instructions package files when the offered commit has no bot-instructions configuration. Prior manifest edits left out of that commit do not bypass its setup requirement.

## [1.19.2] - 2026-10-16

### Changed

- Pi shadow tests and CLI presentation fixtures no longer name an unrelated package source.

### Fixed

- Pi extension updates keep the installed version and its commands when npm fails. Missing declared command files are reported as files the package publisher must ship, while the package and its other commands install.

## [1.19.1] - 2026-10-15

### Fixed

- Changes to the validation runner and restack validation gate require standard review, even for small edits.
- Personal-account consumers can adopt shared refresh with their required repository and environment checks. Organization consumers retain organization-secret checks. The shared token request omits organization permissions for personal accounts.

## [1.19.0] - 2026-10-14

### Added

- Catalogs can declare their minimum kendex version; an older engine refuses incompatible revisions before rendering or installing their packages. Multi-scope installation commands and verification check every selected scope first. Manual and session checks settle records per scope; report-only withholds project records and permits global settlement. Collections check subscriptions and snapshots before the first step, and remaining recorded revisions within each step. Pi extensions use the same minimum. Historical incompatible packages can still be removed when the remaining readings are compatible.
- Skills can declare external commands with their purpose, minimum version and package names. Install and check report missing required commands and show notices for optional commands or unreadable versions. Checks include in-place sources and existing copies with absent or unreadable install records. Version floors accept leading blank lines in command output. Legacy live copies without frontmatter declare no commands. Accepted copies keep the renderer's text repair.
- Hooks can declare Claude Code's `PostModelSwitch` event to act when a session's model changes.

### Changed

- Consumer refresh reads compatible package changes from main at the next hourly refresh after their merge. The CLI still comes from the release selected by v1. A catalog that needs a newer CLI uses the release catalog and reports why packages wait.

  You do: nothing
- App preferences can be shared through dotfiles. Registered projects, harness roots, and terms acceptance move to `machine.toml` beside `settings.toml`. Existing settings migrate on the first unprivileged read. A run acting as root reads the existing settings without migration.

  You do: exclude `machine.toml` and the adjacent `.lock` files from shared dotfiles; keep `settings.toml` tracked.

### Fixed

- Manual and session checks leave every selected scope's install record unchanged when any selected catalog requires a newer kendex version. A compatibility read that exceeds the shared session deadline also leaves every selected record unchanged.
- Claude project settings default to automatic model switching after a safeguard flag when an enabled Claude installation registers settings there. User changes and deletions remain. An unchanged default that kendex inserted stays while any enabled Claude installation remains, including retained installations whose catalog is unavailable. It leaves after the last enabled Claude installation leaves.
- Collection installs replace members recorded below the catalog minimum in either repository order and refuse incompatible retained revisions before writing. Snapshot holds apply only to explicit collection members and preserve automatic skills' revision choices. Shared plan previews name every new subscription.
- Claude projects with only skills or agents receive the automatic model-switch default. Generated inventory and verification include the scope-owned settings position. Verification recognizes unchanged removal of engine-owned settings files. User settings, layout and deletions remain intact. An unreadable settings document leaves unrelated installations available and fails record verification with its cause. Clones without an install record release unproved settings inventory rows.
- Releases verify the collation pull request's changelog.d snapshot and tag its first merge when later program fragments fit the version. The version check uses that merge's policy, so later main settings cannot change the decision. Incompatible fragments stop the release and name the required version level.
- Session reports that contain only command notices now end with a notice outcome line.
- Install plugin-registry skills from the repository root and from declared skill folders, using their plugin-qualified names. Read each default item list once per physical plugin source directory and share it across aliases. Catalog checks fail for every refused skill declaration, including colliding folder names and individual skill paths that name the plugin root. Repeated skill declarations count toward the catalog's skill limit.
- Agents reference required namespaced skills by their installed directory names in Claude Code, Codex, Copilot CLI and Pi.
- Skills with long descriptions install across harnesses. Kendex cuts each delivered copy's description at a sentence or word boundary within 1024 characters and preserves the publisher's file and the skill body.

### Changed













- Publishing checks pending program fragments under the selected merge's policy and version level; independent package release history does not block it. The kendex release workflow owns its fixed changelog.d collation-head check.













- Consumer refreshes that change bot review instructions can install the verifier and prove the render class. Each changed file still requires ownership proof.











































































## [1.18.0] - 2026-10-13

### Added

- Install and apply warn when an agent requires a skill the scope does not install. The warning names the agent and skill and explains how to install the skill or remove the assignment.
- kendex lists projects that have an older `kendex.toml` after a successful run in a terminal, with the command to upgrade each.
- A manifest's `[shared-text]` table names a paragraph once, and `{{shared-text:NAME}}` places it in any skill's `[skill-instructions]` entry, so a policy that reaches some skills and not others is written once and edited in one place.

### Changed

- The `fast` model class now renders to Claude's `haiku` alias, Haiku 5.5 on the Anthropic API. It previously rendered `sonnet` with a fallback warning. Runtime selection still excludes Haiku 4.5 and older.

  You do: nothing (migrated on apply).

### Fixed

- Agent links and citations resolve from each harness's installed file, including agents from remote catalogs and captured local forks.


- Signed local bundle instructions use a dedicated signing env file containing only the Tauri signing pair as 1Password references. Release signing stays in CI. Login environments and literal keys in files that skill scripts load are unsupported signing sources.
- A refresh never records a source commit older than the one the project's install record already names for that source. A release build refreshing a project that a main build last refreshed keeps the newer commit, so the refresh changes only renders and `verify --at-record --base` passes.
- Version releases build a selected merged commit through the reviewed main workflow. Release signing and AUR publication use the main-only environment.
- The stable release procedure requires the Jarvis session or owner to move the release's major tag and verify its target after publication, so consumer refresh uses that release. A tag that already names a newer release stays there.

### Changed








- Stop installing bare-cd for Codex and Pi because each shell call starts a fresh process.








- Installing bot-instructions into a repository with no `[bot-instructions]` table now succeeds, and verification succeeds with an empty owned-file report. Render and check write no bot files there. Adopt still refuses, and a stranded bot file still fails the orphan check.











































- Document the Jarvis update command and its CLI test: refresh updates the rendered skill while preserving your instructions, own skills, memory and state files.




































































































- Consumers check for kendex changes every hour instead of every 6 hours. A `kendex-refresh` dispatch still starts a run at once. Consumers take the new caller through their next refresh.









































## [1.17.0] - 2026-10-11

### Added

- A run can select the default catalog's revision with `KENDEX_CATALOG_REV`. A source's declared revision takes precedence.

### Changed









- Keep refresh pull requests in the render class when their only manifest change increases the top-level schema by one, including schema-only refreshes after head verification. Other manifest edits still require configuration review.
- CI setup documentation describes how the trusted refresh caller selects the engine release.



















- Consumer refreshes render the default catalog at the installed release tag when the source has no declared revision. A declared revision takes precedence.
- Consumer CI installs the release selected by its refresh caller. The refresh engine and verifier use the same version while a newer release waits for the major tag move.




## [1.16.0] - 2026-10-11

### Added

- Skills can declare `dependencies.agents` in `SKILL.md` to install and render required agents on selected harnesses that support them at the install scope. Package previews show required agents and their install state. Unsupported tools get a warning while the skill installs. Refresh updates the list, and removal with a sweep keeps agents also added by name.

### Changed
















- Consumer refresh CI guidance states when a render proof covers the bot-instructions check and keeps CodeQL, launcher or script tests, and other guard jobs running.































- Consumer refresh merges its published head directly when the base branch has no rules or protection, so GitHub's auto-merge refusal no longer fails the run.
















## [1.15.0] - 2026-10-10

### Added

- Bind agent model classes to native models on Codex and Copilot with `[model-bindings.<harness>]` in `kendex.toml`. This requires manifest format 7. kendex rewrites a schema 6 personal or project `kendex.toml` to `schema = 7` on apply, refresh and install, with comments kept.

  You do: nothing (migrated on apply)

### Changed

- `kendex update` prints the release notes link after it installs.
- Older supported personal and project manifests are rewritten to the current schema on apply, refresh, install and any write. Comments, layout and line endings stay in place. CLI apply, refresh, install and update, and app apply and editor save, show a note for each migrated file with the schema change and the changelog link. Other writes also migrate the file and may show no note. Read-only commands and plan preview leave the file unchanged.
- Pi sessions on any provider resolve model classes from each model's family. Gateway and bridge helpers can select their requested class. Providers that list both Claude and GPT models prefer the session model's vendor.

### Fixed

- Refuse project refreshes from marked lanes after they change directory into the main checkout; `--lane-refresh` still permits refresh lanes.

### Changed









- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.frontend]` in the consumer manifest. This override wins over the source.









- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.iced]` in the consumer manifest. This override wins over the source.























- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.maintainer]` in the consumer manifest. This override wins over the source.
















- Reduce settings-load shell work when the parent exports many variables.










- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.planner]` in the consumer manifest. This override wins over the source.











- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.researcher]` in the consumer manifest. This override wins over the source.



- Consumer refresh pull requests carry the root manifest schema edit before refresh when the engine's schema is one above the committed value.

- Consumer refresh uses the fetched default-branch tip when the branch advances after checkout, instead of stopping with `refresh-error=default-moved`.
- Consumer refresh merges a clean pull request on its pushed head when GitHub refuses the auto-merge request.



- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.reviewer-arch]` in the consumer manifest. This override wins over the source.


- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.reviewer-correctness]` in the consumer manifest. This override wins over the source.


- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.reviewer-doc]` in the consumer manifest. This override wins over the source.


- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.reviewer-error]` in the consumer manifest. This override wins over the source.


- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.reviewer-perf]` in the consumer manifest. This override wins over the source.


- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.reviewer-quality]` in the consumer manifest. This override wins over the source.


- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.reviewer-safety]` in the consumer manifest. This override wins over the source.


- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.reviewer-security]` in the consumer manifest. This override wins over the source.


- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.reviewer-test]` in the consumer manifest. This override wins over the source.







- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.runtime]` in the consumer manifest. This override wins over the source.


- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.rust]` in the consumer manifest. This override wins over the source.


- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.scout]` in the consumer manifest. This override wins over the source.











- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.swift]` in the consumer manifest. This override wins over the source.


- To keep the old behavior, set `model = "inherit"` under `[agent-frontmatter.<harness>.tpm]` in the consumer manifest. This override wins over the source.




## [1.14.4] - 2026-10-10

### Fixed

- Pi package updates install runtime dependencies from a shipped package lock. An invalid new dev dependency no longer stops a locked install.
- Linked worktrees now refuse cross-checkout project writes for guarded commands, including refresh, apply, and applying updates. The CLI answers the hook's capability question before startup writes so an independently updated hook can require this protection.

### Changed


- Worktree advisories require one plain bare kendex call and its installed CLI project-write protection.










## [1.14.3] - 2026-10-09













## [1.14.2] - 2026-10-09

### Changed


- Consumer refreshes can prove adopted callers with preserved environment and secret mappings as render changes. Edits outside the accepted configuration still require standard review and product checks.







- Refresh caller instructions describe the mappings adoption preserves and cite the adoption contract for accepted mappings.

## [1.14.1] - 2026-10-09

### Changed




























- Consumer scheduled refresh, manual refresh and the `kendex-refresh` event receiver remain available.
- Consumer refresh settings reports keep model selection in the consumer's model and provider configuration.







## [1.14.0] - 2026-10-09

### Added

- A catalog declares its agents' role policy in `kendex.toml` under `[role-policy.<claude|pi>.<role>]`: the tools each role loses (`deny-tools`) and, for Pi, the agents it may delegate to (`allowed-subagents`). Once declared, a role the table leaves out implies nothing. A catalog that declares none renders as before: only planners ask the user, reviewers write no Pi tasks, and Pi engineers delegate to `scout`.

### Fixed

- Keep catalog role permissions and delegates after agent forks and source detach, and preserve explicit Pi delegation denies.
- Keep carried agent permission lists when users clear an optional Customize field or leave an unchanged list input.
- Rendered agent files no longer end with a blank line when additional instructions have trailing whitespace.
- Applying a scope clears revision conflicts caused by recorded commits while it keeps unrelated packages at their recorded revisions.
- Safety scoring treats literal shell case patterns as mentions and still reports bypass commands in arm bodies and other source languages.
- Read and edit single-line TOML literal settings in the desktop app, keeping backslashes and valid quote delimiters. Private credential file selection also accepts these settings.
- Settings pickers distinguish literal backslashes and double quotes from whitespace and empty values.

### Changed






































- Accept single-line TOML literal strings in project settings. Preserve backslashes as text so a valid literal no longer blocks settings reads.










- Consumer refresh accepts a declared protected environment with a complete `KENDEX_APP_ID` / `KENDEX_APP_PRIVATE_KEY` or `FLEET_GH_APP_ID` / `FLEET_GH_APP_PRIVATE_KEY` pair. Adoption preserves its environment and fixed mappings. Existing FLEET callers remain accepted; legacy secret-name inputs are ignored.
- Environment data errors report the exception type without printing input values. Failed adoption reads terminate explicitly.
- Accept single-line TOML literal strings in project settings. Preserve backslashes as text so a valid literal no longer blocks settings reads.
- Consumer refresh adoption refuses repository and organization Actions copies of its fixed credentials. Outside values cannot replace or complete the protected environment's pair, including credentials for optional upstream issue reporting.




















## [1.13.0] - 2026-10-09

### Added

- A project adds its own text to a package command with `[command-instructions]` in its manifest, keyed by command name or `all`. Every tool's copy of the command carries that text above the publisher's body, which keeps updating, so keeping a paragraph no longer means copying the command.

### Fixed

- `kendex adopt` defaults to enabled harnesses that support the item's kind in the chosen scope, and refuses when none can receive it. The README and command help explain the project skill directory move and distinguish symlink delivery from copy delivery.
- Apply follows a removed package or set revision and a changed source revision after discarding local edits. Held packages keep their recorded revision choices across tool changes and Pi operations. Existing install records keep their earlier holds until refresh records revision choices.
- Catalogs with CRLF line endings reuse one source hash across AI tools and read Git line-ending metadata once per source tree during planning. Overlapping catalogs keep separate source identities.
- A skill or command whose frontmatter closes with YAML's `...` keeps that frontmatter first when project instructions are added, instead of having the instructions block written above it.
- A skill, agent or command named `all` renders the project's `all` instructions once, instead of once as everyone's text and again as its own.
- Keep recorded hooks armed when their installed files and required companions remain available under conflicting revisions. Withhold new wrappers and wrappers whose required files are missing.
- Pi refresh prompts distinguish installs from updates and identify project or user packages. Declining a scope leaves it unchanged, keeps earlier project results, and permits later user updates. Duplicate-package notices explain why Pi cannot start and let you choose which copy to keep.
- Plans, removal messages, verification remedies and editor saves in source-catalog projects name `kendex-local.toml`, where the project's declarations are stored. Existing custom hooks keep their recorded source identity when refreshed, changed or disabled.

### Changed


- With `codex = false` in a configured `[bot-instructions.bots]` table, `render`, `check` and `adopt` now report an `orphan` finding for each `## Code Review Rules` section of `AGENTS.md` that opens with this package's marker, however many such headings there are; before, a marked section under a second heading went unreported while Codex still loaded it.
- A manifest with no `[bot-instructions]` table no longer hides the bot files this package rendered: `render`, `check` and `adopt` name each marked file or `AGENTS.md` region still in the tree as an `orphan` finding, under any number of `## Code Review Rules` headings, and refuse as `unconfigured` only when none remains, with a second `bot-instructions: renders=none` line that says so.









- Prove refreshes in partial clones, identify a missing source commit with its fetch remedy, and verify adopted refresh callers against their pinned released template.
























## [1.12.2] - 2026-10-08

### Fixed

- Keep source revision changes pending for installed packages that an unrelated add preserves, so a later apply can update them.
- Verification can compare generated review-bot files through a trusted checker supplied for that run. Consumer refresh can prove Copilot instruction changes without running code from the checked branch. Nested projects exclude checker code and tool directories from their enclosing Git worktree, including Windows paths of different lengths.
- Keep installed dependency paths in the generated-file inventory and commit offer when an add leaves a pending installation-method change unapplied.
- Adding a package keeps unrelated installed packages and shared dependency files unchanged. It keeps their file records for verification and commit ownership. It refuses dependency version conflicts across coding tools before writing, with the conflicting package and both source commits. It also refuses an install position occupied by another retained package. The first project Pi output style also keeps global Pi instructions.
- Refresh, Updates and Library reuse each catalog snapshot's receipt validation within one operation instead of hashing the full catalog for each package.

### Changed


- The checker can report verified regular output files for refresh classification, including disabled installations, and refuses output links.














- Refreshes that only regenerate Copilot instructions can classify as rendered changes after the trusted checker verifies them.
- Generated-file refreshes keep the render class with released kendex verifiers that lack `--bot-instructions-from`. Whole Copilot instruction ownership requires a verifier that supports the option.
















- Changes to the trusted bot-instructions checker require the merge queue and full checks because that checker can grant the rendered-change classification.










- The consumer refresh workflow requests checks for kendex changes every 6 hours after adoption. Merges into kendex no longer dispatch a refresh. GitHub can delay, drop or disable scheduled runs. Run the catalog's dispatch workflow by hand when a fix cannot wait.
- Consumer refreshes publish an unmeasured standard class through full review and CI instead of stopping before publication.















## [1.12.1] - 2026-10-08

### Changed

- The session-start drift report now gives each section's item count with one example, then one outcome line, and the next step where a refresh applies. It no longer shows a package check that the next background refresh repeats, and it shows no git commands, commit hashes or git error output. `kendex check --verbose` and `--json` keep those details, and `kendex updates --verbose` shows the technical cause under each warning. `kendex check` no longer says "all clear" while a check still waits on that refresh, and comparisons saved by an older kendex are made again after the upgrade.

### Removed

- The `skill-load-check` and `skill-load-record` hooks are retired and leave the `workflow` bundle. Edits and Linear commands are no longer held until a transcript shows a skill loaded, and a session is no longer refused when the load rule, the transcript or the payload cannot be read. `kendex refresh --prune` removes both hooks and their entries; `KENDEX_SKILL_LOAD_RULES` and `KENDEX_SKILL_LOAD_HOOK` are no longer read.

### Fixed

- Refresh keeps existing root and nested `CLAUDE.md` imports when it drops their generated-path records, so Claude Code sessions that need the imports can still read the project's instructions.
- `kendex check --catalog` reports, as an advisory, a link in a file the render ships that points at a skill's top-level `tests/`, `evals/` or `DEVELOPMENT.md`, which no install receives, and a `github.com` link to the catalog's own source whose file is gone or whose `#heading` anchor names no heading, reading a branch name with `/` through the checkout's own refs and decoding escaped paths and anchors.
- Remove the safety allowance for the installer command retired from harness-ci.
- `kendex verify` on a kept retired item whose installed files are gone or edited now names the item's kind, and `--global` for a personal-setup item, in the removal it suggests, as it does for a left-over item, so following it no longer also removes a live item of another kind with the same name.
- `apply`, `refresh` and `updates --apply` with `--project-path` no longer add a linked git worktree, or a repository nested in one, to your projects, so removing the worktree leaves no stale entry in the app's Projects list or `kendex project list`; the run prints a `worktree-not-listed=PATH` line instead, and `kendex project add PATH` still lists a worktree you want to keep.

### Changed


- In a linked worktree, `install-git-hooks` writes nothing and reports whether the main checkout armed the hooks, exiting 1 when it has not. The `core.hooksPath` notice points to the setting's owner.







- Correct Claude Code instruction guidance: kendex writes no CLAUDE.md and leaves existing root and nested imports with the project.


- Consumer refresh CI publishes the measured change class and skips product jobs after render proof. New generated files reach that proof through a prerequisite-only candidate. CI installs the latest released engine instead of a fixed older build.




























- Consumer refreshes waive product CI after render proof.

- Consumer refresh disarms an armed rolling pull request before it pushes a new head, so the old arm cannot merge that head before its review; a disarm GitHub refuses stops the run.


















## [1.12.0] - 2026-10-07

### Added

- `kendex tier-model --json` carries a `warning` field with the model-resolution line the plain output prints, so a caller logs that line and does not rebuild it.
- Lock version refusals print a keyed version pair and path so callers can detect old or unversioned records without parsing English.

### Changed



- `kendex check` in a linked worktree that carries its own manifest offers `kendex update-pi --scope project` as a fix that runs there. In a worktree whose project is the main checkout's, every fix that writes it, `--project-path` forms included, is marked as the main checkout's refresh owner's to run there, and the next step says so; `kendex apply --plan` and `kendex updates` still run where you are.

### Removed

- Remove generated CLAUDE.md imports now that Claude Code reads AGENTS.md itself. Before Claude Code v2.1.277, add a CLAUDE.md that imports AGENTS.md.

### Fixed

- Catalog checks expose bundle names for upgrade checks that detect removed or renamed bundles.
- Session checks clear outdated source errors after a fetch and refresh saved package results when another lane updates the shared mirror.
- Edited hook removal advice names the discard-edits option and preserves copies still requested or required on other coding tools.
- `install.sh` finds the latest release through the github.com releases redirect instead of the GitHub API, so a host whose anonymous API quota is spent still installs.
- `kendex marketplace unsubscribe` with `--remove-packages` or `--keep-packages`, `kendex source add`, `kendex marketplace subscribe`, `kendex drift-hook`, and in the app Unsubscribe, a save in the editor and switching on package checks no longer move other sources' packages to the newest catalog commit. Those packages stay at the commit `.kendex-lock.json` records, and the package-check confirmation no longer counts those catalog changes as waiting work. The app's Customize tab shows each skill's settings and defaults at that same commit, the one its save writes against.
- `kendex verify` fails a declared bundle its catalog neither offers nor retires, naming the bundle and the bundles the catalog offers; a retired bundle still passes with its notice.
- Apply, Replace, installs and fork changes keep other catalog packages at recorded revisions. Add applies explicit source revision or repository edits to that source's installed packages.
- Unsubscribing a marketplace transfers packages a surviving bundle carries to that bundle's source, so later audits avoid a source conflict in both remove and keep modes.
- Consumer refresh gives a first mirror clone a longer timeout and one retry after a stalled or failed transfer.
- pi-hooks: Codemode scripts retain structured tool output when PostToolUse hooks add context.

- `kendex remove --keep-declaration` leaves kendex.toml untouched in a project whose kendex.toml still names an agent by a retired name. Before, the run renamed that setting and dropped the removed item's declaration while printing "kendex.toml unchanged".
- `kendex remove` records a removal that has nothing installed to take: a declaration a refresh withheld leaves kendex.toml, a dependency already taken off disk with `--keep-declaration` is written to `[suppressed]`, and an optional extra chosen by hand is taken back. Before, it printed "Nothing removed" and the next refresh installed the item.
- Pi package updates report unresolved sources and unreadable manifests as not evaluated, update other packages, and exit with an error.
- Verification names scoped refresh actions for stale packages and missing recorded commits. JSON keeps version 1 with optional action metadata. Base revision failures carry no refresh action.



### Changed





- Stop stamping a package version into the generated-file marker, so two changes to the package no longer conflict on every marker line; a refresh rewrites only that line.










- `install-git-hooks --check` compares script checksums.





















































- Classify unowned and partially owned render paths as measured standard changes so consumers run full checks.



































- The Pi carrier recovery text says `update-pi` is refused only in a linked worktree with no manifest of its own.






















- Consumer refresh calls the shared release workflow. Refresh scripts and checks run from that release checkout, so a stale consumer copy cannot block a released fix.
- A consumer refresh run stuck waiting on the `kendex` environment gate no longer stops every later refresh: the next run force-cancels one that has waited past 30 minutes, re-reading each run just before the cancel and skipping one no longer waiting. The new release job takes the `actions: write` permission.
- Publish refresh pull requests when new generated files accompany unowned bot instructions. Failed reads still stop publication.
- Consumer refresh waits for the pushed commit before auto-merge and confirms its merge state. Pull request text explains when refresh leaves auto-merge unarmed.
































## [1.11.0] - 2026-10-06

### Added



- `kendex show` and the desktop package pages name the tools each package runs on, with a hook's reasons; `kendex index --json` lists its `unsupported`, `advisory` and `fallback` tools.
- `kendex refresh --locked` re-renders at the catalog commits `.kendex-lock.json` records, so a project-only change moves no catalog.
- Refresh removes leftovers nothing declares and keeps an installed item its catalog retires (`[retired]`) with a notice; `refresh --prune` removes it, its declaration and unedited adopted workflows.
- A hook that requires an item its catalog retired is withheld on each tool it requires that item on, with a warning naming the item and carrying its migration.
- `kendex add`, `apply` and `remove` with `--allow-repo-effects` and `--commit`, `--push` or `--pull-request` now set up a package that holds the commit and commit its render in the same run.
- `kendex remove --kind KIND` removes only the item of that kind, leaving a same-named item of another kind installed.

### Changed

- A `kendex.toml` still declaring `[hooks.doc-drift-check]` refreshes and applies: the hook stays installed with one notice line opening `doc-drift-check: `, and `kendex refresh --prune` removes it.

- At project scope, a Copilot hook file left with no hooks after a disable or removal goes to the trash instead of keeping only its version line.
- Deleting or editing one package's table in `kendex.toml` and running `kendex apply` now changes only that package, even when the catalog mirror has moved past the commits `.kendex-lock.json` records. `kendex refresh` is the command that brings packages current; `kendex source refresh` followed by `kendex apply` no longer does.

### Removed

- The `doc-drift-check` hook is retired. `kendex remove doc-drift-check --scope project --sweep` removes its entry and files in one change; a rolling refresh sweeps a hand-deleted entry.

### Fixed

- Catalog CI also refreshes an install of the caller's base catalog: dropping or renaming a package that catalog shipped now fails until a released kendex retires it; keep a stub.
- `kendex add` and `kendex apply` run without a terminal now exit 3 when a package you named, a member of a bundle or collection you named, or a package one of those requires, is skipped on conflict, such as files kendex did not write in its place or a package no tool can render, and name each such package on a `skipped-on-conflict=` line. A package held back only by your own edits, one its catalog retired, or a copy a retired bundle keeps, leaves the exit as it was. The rest of the install is still written: `kendex apply --replace-unmanaged` installs a skipped package when every conflict is files it can replace, and each conflict line names the way out for the rest.

- `kendex verify` and `kendex refresh` no longer count a `__pycache__` or `.pytest_cache` folder in an installed skill as an edit.
- `install.sh --version main-build-N-A-SHA` installs that main build from its own feed, not a missing `v`-prefixed tag, and records its command on the main channel.
- kendex 1.10.1 refreshes again with `[hooks.doc-drift-check]` declared; the hook runs no check. `kendex remove doc-drift-check --scope project --sweep` removes the entry and its files.
- The rolling kendex refresh pull request removes the unedited files of a declaration deleted from kendex.toml by hand, so `kendex verify` passes on it.
- `kendex remove` holds every package it does not name at the catalog commit `.kendex-lock.json` records, so removing one package no longer re-renders the rest at the newest catalog.
- `kendex refresh` fails on a declared bundle its catalog no longer offers and keeps its members and what they require; a catalog can retire a bundle under `[retired.bundles]`.
- `kendex enable`/`disable`, the app's switch and `kendex source enable`/`disable`/`remove` hold packages they do not name at the commit `.kendex-lock.json` records.
- `kendex refresh --locked`, `remove`, `enable`, `disable` and the source switches fetch a recorded commit a switched-on source lacks here, and read the newest catalog only where it is gone.
- `kendex refresh --prune` prints one line for each retired item, naming the catalog that retired it, saying what this prune does with the item, and ending with the replacement the catalog gives. Its removal preview gives the retirement as the reason.
- The retired-item notice, verify's left-over remedy and the session drift report's removal for an item gone from its source or left without a kendex.toml name the item's kind, so they no longer take a same-named item of another kind; the notice and verify name `--global` for a personal-setup item, and verify names only the removal for an edited left-over that refresh holds.
- `kendex verify` fails a retired item kept installed when its files, or a Pi package's, were deleted or edited by hand, and says to remove it by name or refresh with `--prune`; before, it passed while the tool still registered the missing hook. A plain `kendex refresh` still passes on it, whatever its kind.
- A retired hook kept installed no longer runs alone beside a requiring hook that refresh withholds: where its installed copy requires that hook, both go together, and removing either one by name takes the other. A withheld requirer you edited stays as an edit conflict, with the retired hook it runs with, until the retired hook is removed by name; and `kendex verify` names the withholding and its fix instead of `kendex apply records it`.

### Security

- TLS connections use rustls 0.23.45, which rejects TLS 1.3 handshake messages sent across encryption levels (GHSA-2mjx-qc3c-rqvc).

### Changed


- `render` now removes each marked file the TOML no longer produces, and a manifest with no `[bot-instructions]` table is refused as `unconfigured`.







































- A `:queue` lane in `.github/ci-lanes.conf` skips matching pull requests and runs in the merge queue they go to, once they and the default branch carry a kendex refresh reading it.
- `HARNESS_CI_QUEUE_SELECTOR` names a repository command whose listed merge-group jobs make a change queue-only, so it merges through the queue rather than the admin route.
- harness-ci's change classifier no longer classes a diff under `docs/plans/` as trivial at any size; a docs-only diff past `HARNESS_CI_TRIVIAL_MAX_LINES` measures like any other.























































- The kendex refresh pull request lists retired settings and defaults and unset or unreadable queue settings, and flags Fable or Astra pins even without orch.
- The consumer refresh pull request lists each retired item the refresh removed, with the catalog's migration; a retired copy the refresh holds stops the run as a conflict.
- The consumer refresh passes --prune when the installed kendex offers it, so items the catalog retired leave the consumer in the refresh pull request.
- A consumer refresh pull request that changes the bot-instructions package now carries its render, so the consumer's bot-instructions check passes.
- The consumer refresh workflow reads only open refresh pull requests and those merged in the last 24 hours, so it no longer spends the app's API quota on every merged one.





- The description names the removal the drift report prints for an item gone from its source, `kendex remove --kind <kind> <name>`, with `--global` in a global section.


















## [1.10.1] - 2026-10-05

### Changed

- Gemini projects' install record gains a `shims` entry. A `kendex verify` pinned to an earlier build fails the record row until the pin moves to this release.



### Fixed

- Commit and restore keep your own keys in `.gemini/settings.json`. Dropping Gemini removes its `context.fileName` entry where a project has no `.git` of its own and after a broken file is fixed.
- `kendex verify` fails the record row when `.kendex-lock.json` no longer carries the Gemini shim kendex keeps, or still carries one kendex no longer keeps; the next apply writes the record again.


## [1.10.0] - 2026-10-05

### Added

- `kendex add --setting KEY=VALUE` writes a declared project setting into `kendex.settings.toml`; a key the file already assigns keeps its value.
- commit-guards declares `COMMAND_SAFETY_DENY_PATTERN`, so the Customize tab and `kendex add --setting` can set the command-safety hook's pattern.


### Changed

- Installing `lane-mail-check` also installs `session-start-row`, `session-end-row` and `stop-failure-row`, so the fleet overseer reads session rows.
- `session-start-row`, `session-end-row` or `stop-failure-row` pinned to fewer harnesses than `lane-mail-check`, or removed, now withholds `lane-mail-check` there; widen the pin or restore the hook.
- Commit-guards refusals in an unarmed clone name the tracked installer before `kendex guard install`. Re-arm each clone once: until then, hook checks report the helper outdated.
- A consumer refresh pull request of any change class now arms auto-merge and merges once its required approval, thread resolution and checks pass. Before, only `render` armed.


### Fixed






## [1.9.0] - 2026-10-04

### Added

- On Pi, the session-end-row and stop-failure-row hooks now install and run

### Changed



### Fixed


- `kendex add` and the app picker keep declared tools and packages, `--commit` commits every file the run wrote unless it held your edits, and dropping a tool retires its shims and emptied files.
- `kendex update --git` and `install.sh --git` refuse a main build older than the installed release instead of moving a stable install back a version.
- The shared refresh caller maps `FLEET_GH_APP_ID` and `FLEET_GH_APP_PRIVATE_KEY` to its same-named secrets. A v1.8.0 caller stops at the token step: fix it by hand or run the adopter by hand.

- Pi apply now removes a project `APPEND_SYSTEM.md` that is blank or holds only inherited global text, and a global style change no longer fails beside the last project package removal.
- Pi projects retain global instructions after combined apply. Blockless installs keep the global prompt. Prompt links, non-files, and Pi directory links outside the project block package changes.
- `kendex verify --at-record` asks the install record for the dependencies each held package required at its recorded commit, not for ones its catalog added since.

## [1.8.0] - 2026-10-04

### Added




- On Codex, the reviewer-stop-check and session-end-row hooks now install and run; session-end-row times out after 3 seconds instead of 30 on every harness, the longest Codex runs a session-end hook.
- Consumers can call the shared workflow `refresh-consumer.yml@v1`, which runs the refresh from the release that tag names.

### Changed






- A consumer refresh run whose push GitHub refuses because the merge queue holds the rolling branch ends as deferred, not as a push error.
- A consumer refresh run ends as deferred, before it refreshes, when its open rolling pull request is already queued, merged or closed.

### Fixed

- The installer accepts pinned versions with or without the leading v.
- Adoption leaves no `harnesses` list it writes or grows to exactly the default tools (Antigravity keeps a hook's), and `kendex verify` judges custom, switched-off and chained hook pins.
- A Pi package that is off, through its declaration or its own `enabled` setting, no longer adds its instructions to `APPEND_SYSTEM.md`.
- kendex reads a project-installed Pi package's `enabled` setting from your user settings, then the project's, so a user-level off writes no `APPEND_SYSTEM.md` block there.
- Main-channel builds finish during frequent merges, so machines that follow main can receive completed builds.





- Disabling a Pi package Pi already turned off removes its `APPEND_SYSTEM.md` instructions, and the next `apply` or `refresh` follows the package's own `enabled` setting.
- A Pi output style no longer reads as stale after a Pi package update.
- Main builds keep all platform targets until publication finishes, so later pushes cannot cancel a pending target in the active build.
- Disabled hooks with declared companions pass strict verification after apply.

### Security



## [1.7.0] - 2026-10-03

### Added



- `kendex verify --json --base REV` prints `base_owned`, the files and trees the base record owned whole, and a refresh whose only deletions are those renders classifies `render`.
- On Codex, kendex now registers `SubagentStop` and `SessionEnd` hooks for every agent in `hooks.json`; before, a custom hook on these events was advisory prose and a package hook installed nothing.
- Pi hooks: `SessionEnd` runs on session shutdown and `StopFailure` on a run that ends in error, through the pi-hooks carrier (0.18.0 or later).
- On Copilot, the doc-drift-check, reviewer-stop-check, session-start-row and session-end-row hooks now install and run.

- Model classes resolve through the CLI and Pi. Unknown access or capacity keeps the native default. Exact pins survive rendering; project class overrides apply to global agents.



### Changed

- doc-limits: only an `AGENTS.md` or `SKILL.md` over its limit fails; other documents warn. The growth margin is gone: `--against` warns and does nothing until 2.0.


- The kendex-refresh and harness-ci CI templates run on the `CI_RUNNER_2V` variable (organization or repository) when it is set, and on `ubuntu-latest` otherwise.


### Fixed

- Non-render consumer refresh pull requests name the overseer or a maintainer as the merger through the merge queue after review and CI pass.











- review-gate: a consumer refresh no longer fails `Argument list too long` on a busy refresh pull request; `refresh-reviews.sh` gives jq the thread and comment documents on stdin.


- second-opinion: an external Claude review that ends with no review text records Claude's terminal reason in its `.failed.json` cause and exits 5.


- A non-render consumer refresh whose rolling pull request is already queued, merged or closed defers and exits 0 instead of failing the scheduled run.


## [1.6.0] - 2026-10-03

### Added




- The kendex refresh pull request, or the run summary when no render changed, lists each committed setting that pins Fable or Astra under Deprecated models, as a warning.
- harness-ci: with `HARNESS_CI_QUEUE_PATHS` unset, every change stays queue-only and the classifier prints one warning to set it in `[env]` to the repository's CI inputs, or empty for none.


- Release checks refuse, from 1.0, a patch version bump whose release holds an Added or Breaking entry and a minor bump whose release holds a Breaking entry, naming the first such entry.

- `kendex verify` names each hook whose `harnesses` pin keeps it off a default tool or names one it excludes; agent and skill adoption and the drift-check install write no pin equal to the default.

### Changed




### Deprecated






### Fixed

- The warning for a legacy catalog agent name says compatibility remains until the next major release, no longer through 1.4.x.
- A finding kendex accepts in its own packages stays accepted after an edit elsewhere in its file, including one that moves its line; an edit to the line itself still shows the finding again.
- A consumer refresh whose only refused path is a retired rendered file now opens its pull request for review instead of stopping; removing a shared hook, MCP server or plugin entry still stops.












- A lane launched with `open-terminal --lane-refresh` is told at session start that `kendex refresh` and `kendex apply` run there with `--lane-refresh`, not that they never run.

- A Slack owner ask that carries a draft now shows the draft's recipient and medium, and its full text exactly as typed with no link or Markdown rendered in it.
- `kendex verify --base` no longer reports a hook, MCP server or plugin registry as hand-edited after one of its hooks, servers or plugins is retired.
- A running Slack relay loads new code by itself after `kendex apply` or `kendex refresh` updates the slack skill, and reads its settings again; `listen --status` shows the running code as `code=`.






### Security



## [1.5.1] - 2026-10-02

### Fixed


- Since 1.5.0, verify names `kendex source refresh` when a source mirror lacks a recorded commit, including stale render rows; the 1.5.0 notes missed it.





## [1.5.0] - 2026-10-02

### Upgrading

- 1.4.0 removed review-gate's `validate.sh`, `review-writer.sh` and `review-policy`; drop every CI call to them.
- Run `kendex refresh`, then `.agents/skills/review-gate/scripts/adopt-refresh.sh --retire-writer`; remove required check `Review gate` before the resulting PR merges.
- A consumer still on a refresh-consumer workflow from before 1.4.0 can stop on a standard-class first render: push one `kendex/refresh` render by hand and merge its pull request.

### Added

- List and toggle Copilot's built-in MCP servers per scope. Enable or disable installed packages from the CLI with `kendex enable` and `kendex disable`.
- Set KENDEX_REAL_HOME to an absolute path for a portable home on Linux, macOS and Windows, including global toggle and verify operations.


- Install one output style per scope in Claude Code and Pi. Show safety findings, preserve user selections and unowned Pi blocks, and repair owned Pi edits with named discard.

- Add the xcode-run skill to install a manual Mac workflow for Xcode builds, tests and simulator screenshots with one downloadable log and PNG artifact.

### Changed

- Consumer refresh reports the exact engine version in its rolling pull request or current-run summary. The review-gate writer installs the latest release from its immutable installer commit.

- Claude Code agent rendering replaces the haiku tier with sonnet and reports one warning per run. KEN-2466 removes this substitution.

### Fixed




- Shared CLI package commands accept output-style. Their kind help and unknown-kind choices include output-style while keeping existing aliases.

- List Copilot's built-in servers and switch them on or off per scope. Enable or disable any installed package from the CLI.
- Git hook checks no longer emit a stray Broken pipe error when a helper program has changed.
- Keep skill-load-check on Claude, Codex and Pi when skill-load-record is limited to Copilot. Hook headers can limit companion requirements with requires-on.




- Consumer refresh preserves edited renders and stops before workflow adoption or publication instead of discarding the edits.
- Consumer refresh preserves hand-edited workflows and accepts exact historical shipped workflows even without an adoption record.
- Homebrew and Arch release packages install kendex 1.4.0.

- Windows add and subscription commands use the catalog directory name for native local paths instead of including the parent directories.


- Consumer refresh resolves outdated automatic review threads without filing them upstream. Live findings on paths no single package claims stay open for the consumer to answer.




- Pi package removal resolves bin link targets with platform path components before it checks package ownership.
- Pi extension toggles work globally and per project without removing package files or other settings. Install and update keep disabled extensions off. Verification detects changed filters.
- Pi package removal deletes owned bin links when Windows uses different path prefixes or a link uses a relative target. Links to other packages stay in place.
- Pi package disable and disabled-package updates refuse to erase a saved extension selection. Enable and ordinary updates keep the selected extensions.
- Consumer refresh defers refused pushes when its rolling pull request is queued, armed, merged or closed, or its branch was deleted. Other push failures still fail.
- Keep skill-load checks installed with released engines. Refuse render classification for deletions without trusted whole-file ownership proof.



- Template installs reject combined output-style declarations before writing any group, including copied styles and disabled declarations.

### Security





## [1.4.0] - 2026-10-01

### Added






- Project-scope `refresh`, `apply` without `--plan`, and `updates --apply` refuse writes in marked lane worktrees, including Windows worktrees. Refresh lanes can pass `--lane-refresh` to proceed.
- Major release checks require a named Breaking entry for the app and Pi packages; all release channels use one version and migration standard.


### Changed

- The install lock lists rendered agent, command and hook files, not shared settings or registries. Apply and refresh keep declared Pi packages when clearing old file inventory.
- **Breaking:** Update subscriptions and routes: generalist to maintainer; engineer to runtime.

- Skill-load checks now support Codex and run by default on Claude, Copilot, Pi and Codex. Explicit opt-outs remain unchanged.



### Removed


- **Breaking:** GitHub approvals and thread resolution replace the custom review status. Remove the retired status from required checks before consumer refresh removes its workflow.

### Fixed

- Old consumer refresh scripts can open their update pull request. Automatic refresh keeps the retired writer until explicit trusted removal. Its retained template findings are accepted.
- Hooks install required skills and companions together. Invalid harness IDs withhold callers. Skill removals stay removed. Hand-installed skill checks report dependency gaps without blocking.
- Commit guard checks report an outdated hook helper after a pulled render and name the installer to run from the main checkout.






- Catalog CI checks references after installation, including hooks and scripts.
- Project refresh, apply and package updates refuse writes to a marked lane from a nested Git checkout unless you pass `--lane-refresh`.

- Consumer refresh uses the latest released kendex with read-only API authentication. Catalog CI checks declared hook delivery and honors caller advisory policy.



- Preserve authored legacy agent labels in in-place skills while updating labels in managed instructions and rendered copies.



- Read deprecated numeric overseer preferences with a warning until the next minor release, and show refused or deprecated preferences in consumer refresh pull requests.


- Consumer refresh accepts legacy catalog agent names, keeps local agent names and customizations, updates agent labels, and reports affected settings. Compatibility remains through 1.4.x.
- Copilot hook updates replace older commands for the same script instead of running both. Hooks for other scripts stay unchanged.


- Refresh removes recorded agents no longer declared in the selected scope, so agent renames do not need a separate remove before verification.
- Refresh reports each Pi package that only needs npm install as a notice naming `kendex update-pi`. These notices no longer fail refresh. Other Pi drift still fails.
- Homebrew and Arch packages install kendex 1.3.0. Review-gate workflows use its released CLI and an installer pinned to the release commit.

- kendex update retries failed release downloads without retaining partial bytes, supports older system curl, and names the actual attempts in the error.

### Security


- Pi batch children pass through tool-call guards, so commands refused by pi-hooks cannot run through `tool_batch`. pi-tool-renderer requires Pi 0.99.0 or later; upgrade Pi before use.

## [1.3.0] - 2026-09-30

### Added





- CLI: `kendex hooks-off` names the Copilot settings file or `--hook-document` that turns hooks off













### Changed




- The review-gate consumer refresh and writer templates pin the kendex v1.2.0 release and fetch its installer at the commit v1.2.0 names.


- Skill renders, `kendex check --catalog`, the package preview and `kendex diff` leave out top-level `tests/`, `evals/` and `DEVELOPMENT.md`; the next refresh deletes old rendered copies.



- `kendex verify` warns, and exits 0, where a project ignores a path an installed agent declares as tracked output; `--strict` still fails the run on it.
- **Breaking:** harness-ci reads every change as queue-only until the base commit's `[env]` sets `HARNESS_CI_QUEUE_PATHS`; set it empty for none.










- **Breaking:** `skill-load-check` runs on Copilot CLI; the `workflow` bundle adds `skill-load-record`. A scope that names the check alone must add that hook, or every guarded Copilot call is refused.












### Removed




### Fixed


- A catalog hook's preToolUse refusal on GitHub Copilot now shows the model its reason, not just `hook exited with code 2`. Run `kendex apply` in each project and `kendex apply --global` to update.
- Copilot CLI no longer runs the hook scripts kendex installs for Claude Code, so a hook installed for both runs once there and a Claude-only one stays off Copilot; a command-declared hook still runs.
- A hook matcher installed for Copilot names every tool its hooks are matched against, so a hook on `Write`, `Read`, `Edit` or `Bash` fires on `create`, `view`, `apply_patch` and `powershell` too.
- `kendex verify` passes a hook that runs only on tools the project does not install on, and passes with no install record when every package the project declares is such a hook.
- A command run below your home directory no longer takes a marked folder above home for its project. The walk up stops at home; a `.kendex-lock.json` at home still makes home the project.







- A linked worktree is now judged by its own commit guards. `kendex check` reports them unverified until `kendex guard install` in the main checkout re-arms them.
- Packages pages rows while keeping all results and selections. Safety previews stop queuing for rows you leave. Catalog reads share requests and offer a retry when they fail.
- Hook and Pi session-start reports state the lane install rule and replace kendex fix advice with a drift-item count. Main-checkout reports stay unchanged.
- Rolling consumer refreshes replace hand-edited renders when every conflict is a known edit hold, and list the held items in the pull request body.
- Catalog checks and verification report failed delivery when a named harness cannot run a hook event. Intentional exclusions, advisory hooks, and unrelated skill reporting stay unchanged.




- `kendex updates` reuses its update report when it records the session-start snapshot, so listing updates no longer evaluates each package twice.
- Updates reads only current and latest version details instead of complete package histories. Versions keeps its full history.
- Consumer refreshes open pull requests at any measured class. Only render arms auto-merge; other classes show the classifier cause and path for maintainer review.


- Refresh records supported hook copies when another harness cannot run the catalog event, warns for that harness, and keeps verification current for the rest of the install.
- Pi's native session-start check sends `kendex-drift` only to lead sessions, not delegated children. Registered `SessionStart` hook output (`kendex-hook`) remains unchanged.


- Updates reflects package version changes, source fetches and project settings changes without a manual check or window refocus.
- Returning to Updates keeps the current rows without repeating the background read. Startup reads them once. Check for updates and refreshes after changes or window focus still run.

### Security




## [1.2.0] - 2026-09-28

### Added

- harness-ci: change-class reuses a passing run of the same tree, pull request to merge group to push, for all lanes under `covers-all-lanes` with no lane list, or each lane marked `:event-uniform`.
- orch: the lane-mail hooks run on Copilot CLI: a lane reads its overseer's mail at session start, each prompt and its turn end, is shown it after each tool call, and stops at a halt.
- `kendex verify` fails a project ignoring a `tracked-outputs:` path of an agent it installs, naming the rule; catalog checks warn.



- `kendex check --report-only` leaves the project's install record as it is and reports each missing row with its path and hashes, or its settings file; every session drift hook runs it.
- A hook can run on Claude Code's `StopFailure` event, which fires when a turn ends on an API error such as a usage limit.

### Changed


- The review-gate consumer refresh and writer templates pin the kendex v1.1.0 release instead of a main build.


### Fixed



- A `repo-effects` declaration carrying a key this kendex does not read, from a newer catalog or a typo, now reads and its disclosure names the key; `kendex refresh` no longer fails over it.

- The review-gate consumer refresh and writer templates pin kendex main-build-299, whose repo-effects reader accepts the current catalog; main-build-261 refused every consumer refresh.

- `kendex check` no longer writes `.kendex-lock.json` off the default branch; a matching render there is reported as not in the install record.
- `kendex verify` counts failed shim, arming, record, inventory and adopted workflow rows on its closing line; a stale copy's row names both hashes and the adoption step.
- The review-gate writer and refresh templates fetch the kendex installer at the commit the release tag names, so a moved tag cannot run another installer before their credentialed steps.

## [1.1.0] - 2026-09-27

### Added


- `kendex harness-paths` prints, as JSON, every project path kendex's harness adapters read and whether each harness reads it as a root, a catalog, a registry or an instruction file.

- The Customize tab takes your email address as `KENDEX_USER_EMAIL`


- harness-ci: lanes declared in `.github/ci-lanes.conf` get one change-class verdict each, and `aggregate-needs --lane` accepts a job's skip where its own lane verdict stood it down.
- Verify checks adopted workflow copies against their declared package templates and records template hashes in the generated-file inventory.
- Refresh installed kendex packages through a scheduled GitHub workflow that keeps one rolling pull request and uses an app token for auto-merge.

### Changed

- `kendex refresh`, `apply` and `add` list conflicts first, then only packages with a finding or an unread rule; `refresh` says when detail was folded, and `--verbose` shows it.
- A commit refused by the pre-commit check now leads with the failing check's findings; at a terminal the rest of the output is one choice away.
- In a linked work tree, a skipped bot-instructions render names the main checkout that set it up, and the CLI offers to set it up in this work tree too.
- The session-start check's remedies for a linked worktree with its own `kendex.toml` are the bare verbs; only the main checkout's project is named with `--project-path`.


- `kendex check` on a terminal shows colour-coded sections, one symbol per item with its fix beneath, and a verdict; pipes, `NO_COLOR` and `TERM=dumb` get plain lines.
- The harness-ci and review-gate workflow templates pin kendex main build 250, whose `kendex verify` takes `--at-record`.
- The change classifier always passes `kendex verify --at-record`; a kendex without it answers `standard` for render diffs: an older CI pin, and v1.0.1 on PATH in dev-validate-run and pr-merge.
- At a terminal, most write consents, the commit offer and the tool and delivery questions of `add` take one key; Escape cancels. `remove` and `add` into a new folder still ask for a typed yes.


- harness-ci: the change-class action publishes `lanes` and `lanes_cause`, and the CI template forwards `lanes` rather than naming classes, so a docs-only diff runs no lane at any size.
- Copilot agents: a tier alias no longer writes `model: auto`, so the agent runs the session's model, and every agent sets `include-custom-instructions: true` to read AGENTS.md.
- CLI setup, sign-in and problem reports use the shared terminal style. Help opens with a command description before usage and options.
- Package inspection reports use terminal colours, status marks, links and wrapping. Package lists fit the terminal width. Plain reports and file output keep their existing format.
- Refresh, apply and add use terminal colours, status marks and wrapped lines for warnings, planned writes and repository change disclosures. Plain output stays unchanged.

### Removed



### Fixed

- A hook whose `env` table sets `PATH` now starts its script: `bash` is found under the launching `PATH` first, and under the declared one only when the launching one has none.
- orch: an edit to `resolve-base-branch` or `lib/kendex-env.sh`, which the micro-tier measurement resolves its range and settings through, is refused the narrow classes.
- A refresh no longer offers a commit the pre-commit check will refuse over stale bot-instructions files; it offers their setup or leaving them as diffs, and still offers a commit that check passes.
- `kendex apply` keeps a hook, agent or command moved to a catalog that refuses or skips it on a tool, and reports the conflict and why, instead of trashing it.
- An edited hook companion that another hook still requires now names applying with edits discarded as its remedy, so following it no longer withholds that hook on every tool.
- The safety scan no longer marks a package down for a switch its tests hand to stubs, a lookalike letter quoted in code or a test corpus, or a function named like `eval`.
- Editing an in-place skill no longer turns `refresh`, `check` or `verify` red or moves the record, after one refresh re-records it; `apply` writes only its project-instructions block.
- An in-place skill whose `SKILL.md` is not valid UTF-8 is refused where its own tree would be written, so `apply` never writes replacement characters into it; a copy of it still installs and removes.
- With a kendex whose `verify` takes `--at-record`, a render pull request the catalog moved past since its push is classed `render`, checked at the commits its install record names.
- `kendex source` verbs, `refresh --stale` included, take `--global` and `--scope` and work outside every project; a script no longer needs to change into `~/.config/kendex` first.
- A hook with an empty matcher is now written with no `matcher` key, and apply rewrites an existing `"matcher": ""`, so Copilot CLI stops ignoring `.claude/settings.json`.

## [1.0.1] - 2026-09-26

### Added

- A `--project-path` that is no kendex project root is refused before anything is planned.
- Naming a project with `apply`, `refresh` or `updates --apply` puts it on your projects list, even where the packages it declares were all up to date.
- Naming a folder under a temporary path with `apply`, `refresh` or `updates --apply` is refused unless `--throwaway` is passed; `apply --plan` and a bare `updates` listing are not asked.
- A folder that declares nothing, a run that failed without writing, an `apply --plan` and a bare `updates` listing leave your projects list alone, even where `--project-path` names it.
- `refresh`, `apply` and `updates` take `--project-path PATH`: the run reads and writes that project, not the one the command was typed in.


- `kendex verify --json` prints each checked row with the positions it occupies, and a refresh that re-renders installed items of any kind now classifies as a render.
- `kendex check` names a Pi extension a project declares that the global manifest declares too: Pi will not start with one registered twice, so keep the global declaration and drop the project's.
- An apply, refresh, remove or update-pi drops trash entries older than `KENDEX_TRASH_KEEP_DAYS` days (30) or past `KENDEX_TRASH_KEEP_MB` MB (512); `kendex trash` lists and empties it.
- The safety scan sets aside a finding kendex accepted in its own package, for a copy installed from kendex's own catalog at the exact file text; any other source or an edit flags it again.

- The `.deb`, `.rpm` and Windows setup install the `kendex` command on the PATH with the app; the macOS app carries it inside the bundle. A command inside the app updates with the app.
- On first launch the macOS app offers once, when no `kendex` command is installed, to link `/usr/local/bin/kendex` to the command inside the app through one administrator prompt; Settings keeps it.

- Install only the `kendex` command with `install.sh --cli-only` (`curl -fsSL https://kendex.ai/install.sh | sh -s -- --cli-only`), on Linux as well as macOS.

### Changed

- A linked git worktree with its own `kendex.toml` is a project of its own: `project list` marks it a worktree of its checkout, and the session-start check names it wherever the verb takes it.
- The commit offer drops the push where a GitHub branch's rules require a pull request, naming why; a push GitHub still refuses for that reason prints the commands that open one.
- `kendex verify` closes non-zero when a declared package has no install-record entry, the unmanaged-copy state included: an install skipped on a conflict leaves its declaration as a gap.

- The Terms of Service now state the trash's automatic deletion; the Terms and the Privacy Policy are at version 2, effective 25 September 2026, and the app and the CLI ask for acceptance once more.
- In a project that keeps an install record, `kendex apply` records every source the plan reads, so `kendex verify` fails the record row until the next apply.

- A Homebrew kendex-cli 5.x install now upgrades to 1.0.0 through `brew upgrade`. The cask has no version scheme, so it says to uninstall the app and the kendex-cli formula, then reinstall.

### Removed

- The Windows `.msi` is no longer built or published; the NSIS setup `.exe` is the Windows download.


### Fixed



- The safety scan no longer flags a switch a shell script only names in a comment or printed message; kendex's guards scan clean, and a run closes on `safety: clean` or `not fully checked on safety`.


- Companions are judged as the plan writes them: a wrapper is withheld where its declared judge is not; a rebind reports the conflict; a companion that only removed wrappers need goes too.
- A Pi package counts as one package across every name it has shipped under, so `update-pi` now blocks a cross-scope duplicate where one scope names it currently and the other by an earlier name.

- `kendex verify` holds every recorded source and set to a fresh read: an entry that differs, or one it cannot read fresh, fails the record row until an apply or a source refresh puts it right.

- Version 10 recovery works across retries and outside Git, updates renders, retires old hook registrations, keeps hand edits, ignores the recovery backup, and shows exact steps in the desktop.
- No git call kendex makes runs the `core.fsmonitor` command a repository names in its own config; a catalog checkout kendex reads cannot run code through it.
- The installed audit reads every adapter's view of one skill tree as the row that wrote it, and a hand copy elsewhere as nobody's, so an accepted finding is set aside only where kendex wrote.
- A plan no longer starts a git process per source file when no file has CRLF line endings: `kendex refresh` of the kendex repository drops from about 90 s to about 5 s.

- The trash pass after an apply, refresh, remove, update-pi or desktop action no longer walks every kept entry: each size is recorded once in `sizes.json`, so a large trash no longer slows every run.
- Every desktop action that moves a copy into the trash now brings the trash within its bounds, as the CLI does, so an app-only install no longer keeps every removed copy for good.
- A render leaves an in-place skill source directory unchanged, and reports a missing link as a refresh instead of offering to take over the source.
- The session drift report names each package whose source comparison is missing or outdated, gives the age of that comparison, and ends with a refresh command for the reported scope.
- `kendex check` reads the current manifest only, groups missing installs by package, shows every row when run by hand, and prints the command for each repair it supports.


- The desktop app in the Arch `kendex` and `kendex-git` packages opens its interface; it showed a connection error for `localhost:5273`.
- The Linux `.deb` and `.rpm` carry a description, a Development menu category and a git dependency; the Arch `kendex-bin` package carries the license file.
- `kendex --version` from the Arch `kendex-git` and `kendex-cli-git` packages shows the built commit, and the Linux `.deb` names a maintainer with an address.
- Foreground refreshes and installs now wait for a source download already running in another kendex process instead of reporting every package as unfetched.

## [1.0.0] - 2026-09-22

### Added


- A package header may carry `summary`, the line the Packages tab shows and searches and `kendex index` exports; without one the description stands in.
- A package that changes the repository beyond kendex's own folders says so at install and waits for a yes, for that run alone. Declining installs it unarmed; a terminal needs `--allow-repo-effects`.
- The app asks the same: installing such a package from a marketplace or bundle shows what it changes, writes and how to undo it, with its own Apply. `kendex apply` asks for a hand-declared one too.
- `kendex remove <name> --keep-declaration` takes the files away and leaves kendex.toml untouched, so the next `kendex refresh` installs what it declares again. No manifest restore needed.
- The app says when a release is out and offers the action that fits how it was installed: Update now on a direct install, the package manager's own command on a managed one, release notes otherwise.
- `kendex update` brings the desktop app along on a direct install, and on a
  package-manager install prints that manager's update command instead of
  replacing files it does not own.
- Problems now lists a declared package whose place already holds files kendex did not write, with the ways out: keep those files, or install what kendex.toml asks for and send them to the trash.

- The foot of the app's sidebar names the kendex.ai account you are signed in to, says Offline when the server could not be reached, and offers Sign in or Sign in again. Clicking opens Settings.
- Settings > Account names the kendex.ai account and offers Sign out; it reads Offline when the server could not be reached, and asks for a fresh sign-in when the credential was rejected, saying why.

- New optional `harness-ci` skill: a classifier answering whether a CI diff touches only the kendex render trees, so heavy lanes stand down. It ships the script and tests; the workflow step is yours.

- Installing asks where it goes: the app and `kendex add` offer every supported tool, yours pre-checked, plus symlink or copy delivery. `--harness`, `--all-harnesses` and `--method` do it flag-only.
- `kendex adopt hook <event>:<matcher>:<script>` manages a hook you registered yourself: the script moves into `.agents/hooks` and kendex takes over that one registration, leaving other entries alone.
- Registering a project reports what it already holds that nothing manages,
  instead of leaving it to be found on a later visit to the Library.
- The app backend checks for new kendex releases at most once every six hours
  and stores the last result plus preferences for the upcoming notice controls.
- Moving an existing repo onto kendex works now: `kendex adopt` keeps files
  already on disk as they are, and `kendex apply --replace-unmanaged`
  installs over them (the old copies go to the trash).
- The app has its own icon — the `x` from the kendex wordmark, at every size
  the desktop, dock, and installer use.
- Releases ship for Intel Macs and arm64 Linux alongside Apple silicon,
  x86_64 Linux, and Windows; every install channel picks the right build.
- App zoom, 50%–200%: Settings buttons or `Ctrl`/`Cmd` `+` `-` `0`,
  remembered across launches. Also the fix for fractional display scales.
- Marketplaces › Community: browse a listed marketplace's packages, READMEs,
  files, and safety findings before subscribing; subscribing continues from
  the same page.
- `kendex guard install` arms the growth-guards shims in `.git/hooks` instead
  of setting `core.hooksPath`, so an armed repository gates commits with no
  kendex binary present.
- `kendex check` reports whether a project's commit hooks are armed.
- New install channels: `curl -fsSL https://kendex.ai/install.sh | sh`,
  Homebrew (`kendex`, `kendex-cli`), and the AUR (`kendex-bin`, `kendex`,
  `kendex-git`).

- The Updates page says when it last reached your sources — "Last checked 3h ago" under the title and beside "Everything is up to date" — so a standing read offline no longer passes for a fresh check.
- The commit offer names the declaration it cannot commit. Where an action changed your `kendex.toml`, the offer says the commit leaves that file out and asks you to commit it yourself.
- Project cards and project views carry a Review changes line when kendex has written files there that are not committed. It opens one page to read the changes, commit them, or put them back.

- `bot-instructions`: render, check and adopt review-bot files from shared doctrine and the manifest's `[bot-instructions]` table.





- A catalog package's page and the install picker name what it requires and offer its optional dependencies; My Library says which package a dependency arrived with.



- Antigravity hooks: a hook installs into `hooks.json` under its own name at either scope, with its matcher in Antigravity's tool names, and the scan reads the registry back.
- Antigravity CLI (`agy`) is a supported harness: agents and skills install at both scopes, MCP servers and plugins are shown read-only, and hooks are not yet supported.
- MCP servers install on Antigravity in `mcp_config.json` at both scopes, a remote endpoint written as `serverUrl`, switched off on the entry's `disabled`.
- MCP servers install on Codex as `[mcp_servers.<name>]` tables in `config.toml` at both scopes through a comment-preserving edit, switched off with `enabled = false`.
- MCP servers install on Cursor in `mcp.json` at both scopes, in the shape Cursor reads, with the remove-and-restore toggle Claude Code's file has.
- Commands install on OpenCode as `commands/<name>.md` at both scopes, with the rename toggle and removal every managed kind has.
- MCP servers install on OpenCode under `mcp.<name>` in the scope's config file at both scopes, switch off on the entry's `enabled`, and an SSE declaration is refused for OpenCode with the reason.
- Commands install on Pi as prompt templates (`prompts/<name>.md`) at both scopes, with the rename toggle and removal every managed kind has.
- The desktop app registers the `kendex://` scheme on macOS, Linux and Windows, so a marketplace or package link opens in the app; a link it cannot follow shows why on the marketplace list.


- A place card on Projects, and My Library narrowed to an empty place, offer "Add packages to <place>". Browsing from there remembers the place, so the install opens on it.
- A packages table gives each row a checkbox: tick several and one Install opens the same guided flow, with "Everything here" beside your selection on a marketplace page.
- Out-of-date packages show wherever the package or its place is: Home counts them, a place's card counts its own, and a My Library row is marked "Update available".
- The commit dialog opens each file kendex wrote, a project's skill links included, so you can read the change before deciding what to do with it.
- A diff of a file whose bytes are not all text says so, so nothing is approved that was never shown.
- A package's page reports its repository setup per project — active, not active, needs repair, could not check or unavailable — with Set up, Repair and Check again, from a check the package declares.
- Name another private env file on a package's Customize tab and saving records it as `KENDEX_ENV_FILE`, which both package loaders read. The choice saves on its own, with no key typed alongside it.
- Credentials saved in Customize go to the project's private env file — `.env.local` unless `KENDEX_ENV_FILE` names another, read from the same settings layers the packages read it from.
- A package declares the credentials it reads in a `[secrets]` table, and Customize configures them: a masked field per key, saying whether one is stored and which file it goes to.
- Change folder… is on every project's menu, and `kendex project reconnect --from <old> --to <new>` does the same from the shell.
- A project whose folder moved offers Locate folder: point it at the folder it is in now, and it keeps the packages and files already there.
- Hooks can declare a summary beside their description, the plain line a person browsing reads.

- commit-guards arms a third git hook, `pre-push`: a breach a rebase replayed in is refused. It runs the checks a push can scope and names the ones it skips. Re-arm each clone once.

- `kendex tier-model <harness> <rank>` prints the model a tier-ladder rank names

- A `[hooks.<name>]` declaration takes an `env` table, and kendex sets each entry for that hook's script in the command it registers.








- `kendex-cli-git` on the AUR: the kendex command alone, built from the latest commit, with none of the desktop app's dependencies.


- A tagged release candidate publishes as a pre-release, and a build that is itself a candidate takes its updates from the candidate channel in both the app and `kendex update`.
- The app asks you to accept its Terms of Service and Privacy Policy when it first opens; the command line says so on its first run. The version and date are recorded on this computer.
- `add`, `apply`, `check`, `refresh`, `remove` and `verify` frame and group their output on a terminal and close on what they did; others keep plain lines. `KENDEX_UI=plain|pretty` forces either.
- `kendex marketplace check` reads a package's `kendex.settings.toml.example` the way a consumer's shell reads it, naming each defect with its line. TOML syntax errors surface one per run.
- Plans and audits carry one note per settings key that installed packages ship with different defaults, naming every package, every default, and the one that would be seeded. Agreement stays silent.
- A skill's Customize tab lists the settings it declares, with the author's explainer and the package default, and saves them into the project's `kendex.settings.toml`.

- A package's page has a Projects tab: a card per project it is installed in, with when it landed there, its own Update, and a Remove that leaves the other projects alone.


- `kendex version-compare <a> <b>` says where the first version stands against the second under SemVer precedence: newer, same, or older.
- `kendex bookmark` lists, shows, saves, forgets and installs saved marketplace items, over the same saved list the app reads.
- Bookmarks: save a package or curated set from a repository or folder marketplace in My Library. A saved item opens its own page and installs through the ordinary install; saving changes no project.
- Add the code-scrub command to audit merged pull requests for unused code, duplicate logic, excess scope and unmet issue requirements.

- After a write into a git project, kendex offers to commit the files it wrote, commit and push, or open a pull request; the CLI also takes `--commit`, `--push`, `--pull-request` and `--leave`.


- `apply`, `refresh` and `verify` manage instruction shims: a `CLAUDE.md` importing every tracked `AGENTS.md` for Claude Code, and `context.fileName` in `.gemini/settings.json` for Gemini.
- `kendex marketplace check` refuses a `# required` marker alone on a comment line, where it marks nothing, in any case and inside anything but letters and digits. It counts after a value only.
- Add `kendex update --git` and `install.sh --git` to install and follow authenticated, ordered builds from the main branch. Each install resolves one immutable set of prebuilt downloads.



- A settings template can declare the values a key takes, on one `# values: a | b | c` line. Customize offers a picker over them, and `kendex marketplace check` refuses a list nothing can pick from.
- `kendex template` lists, shows, creates, edits, installs and deletes saved package selections, and registering a project can fill it from one.
- Templates: save a group of packages in My Library and install it into any project. Create one from a marketplace selection, or from a project's own packages, leaving that project unchanged.

### Changed

- The version number restarts at 1.0.0 after the vstack 5.x line. A 5.x install on the release channel, the Homebrew formula or cask, or install.sh is offered no update and is reinstalled fresh.
- The Arch packages carry an epoch, so pacman upgrades a 5.x machine in place; the rolling main channel orders by build number, so a 5.x main build is still offered the newer one.





- **Breaking:** settings values are single-line double-quoted strings with no
  `"` or `\`; any other shape, a duplicate key, or an unparseable table header
  fails the load. Rewrite an offending value.
- **Breaking:** kendex no longer reads the pre-2.0 mutable clone in the source cache. Nothing has written that layout since 2.0; a scope whose only copy is there reads Pending until a refresh.




- **Breaking:** a `core.hooksPath` naming a directory answers "could not determine" from `kendex guard check`; the stand-down prints where git says it is set, then says to clear it there and arm.
- **Breaking:** hooks are armed only when the marker is in both hook files, both are executable and `core.hooksPath` is unset. `guard install` stands down under any value. New: `kendex guard check`.
- **Breaking:** `guard uninstall` disarms the repository. Every work tree and nested project shares one set of commit hooks, so an uninstall from any of them takes the hooks for all.

- The `review-gate` writer workflow copies verbatim: no per-repo values left. Adopted copies drop each `default_branch || 'branch'` fallback; an optional check-run name enables `check_run` events.


- A project's skills work on clone: every tool but Claude Code reads `.agents/skills` directly, and Claude's link is relative now, so both commit. Existing installs converge on the next refresh.
- Committed symlinks need Developer Mode on Windows; without it, install with
  `--method copy`, which gives every tool a real tree of its own.
- kendex says when your own rules ignore `.agents` or `.kendex-lock.json`, naming what a teammate who clones the repository loses until that line goes.
- Managing a project skill moves it to `.agents/skills/<name>` and leaves the path its tool read as a link. That tree is the content of record, so refresh never rewrites what you wrote.
- Every package surface shows its safety score in a circle with the findings behind it: the package page, the Updates table and the page you install from. Nothing asks you to review or dismiss one.
- Content kendex did not install is counted on its place's card under
  Projects and taken on from there. The Library and Home no longer mention
  it — nothing is wrong with a file kendex did not write.
- `kendex update` reads schema 1 feeds, legacy feeds with no schema included. Current is a no-op; a release-channel downgrade needs `--force`, and the rolling main channel refuses one outright.
- A newer feed, or a forced current or older feed, with no binary for your target exits 0 with release notes and changes nothing.
- Updates: a package you edited can't be updated over; its row offers **Install as new package**, which keeps your copy under a name you choose and installs the newest version beside it.
- `add`, `apply`, `refresh` and `check --catalog` print one safety block: the score, then a line per finding — severity, what the rule matched, where. Every package scores now; no fix line under one.
- A package an update could not touch — a copy you edited by hand, files in the
  way — is now named as held back in the app instead of reported as updated.
- The `kendex updates` listing marks the same row "edited on disk — keep it as your own copy, or discard the edits".
- Updating or holding one package no longer brings the scope's other following packages along: the Updates page, a package page, or `kendex pin`. `kendex refresh` still updates everything.
- `kendex refresh` ends on a ledger — `refreshed N changes · skipped K items on conflict · flagged M items on safety` — each outcome naming a next step. A run whose installs were all blocked says so.
- One conflict prints once, naming every tool it blocks and every position it
  sits at, plus how the files in the way compare with the catalog — identical,
  or which files differ.
- A hook that skips a tool now points at the hook's own `harnesses:` line in the
  catalog, and skills that require each other read `installing dev also installs
  orch, reviewer (required)`.
- **Breaking:** in `kendex check --json` a not-yet-evaluated line has `"class": "unevaluated"` where it had `"class": "unknown"`. A parser matching that field exhaustively must accept the new value.

- **Breaking:** `index --json` is schema 2: the `checked.held_back` and `checked.warned` counts and each package's `safety.verdict` are gone, replaced by `checked.findings`.
- **Breaking:** the default Homebrew formula installs the app; CLI-only
  moved to `kendex-cli`. Migrate with `brew uninstall kendex && brew
  install vanillagreencom/kendex/kendex-cli`.
- Commit checks moved into the git pre-commit hook, which also runs rust-fmt,
  rust-clippy, and biome; kendex's harness hook refuses `--no-verify` and
  hook-skipping git config.
- **Breaking:** `KENDEX_PRE_COMMIT_RUST_CLIPPY` is gone. Set `enabled = false` under `[guards.rust-clippy]` in `kendex.settings.toml`; a custom command moves to `KENDEX_GUARD_PRE_COMMIT_LOCAL`.
- The safety check reads every file to its last byte (it stopped at 512 KB or 200 files), so large packages can show findings that were always there; unreadable ones report "Not fully checked".
- Safety scores say what they are: automated checks, not reviews —
  beside every score, dot, and the About tab's wording.
- A safety finding's message names what it fired on, never where.
- The Updates page is one row per package, expanding to a row per place. "Update automatically" is now **Follow source**; nothing applies on its own, and `kendex updates` names the place on each line.

- The `dangerous-commands` check no longer reads a shell `case` pattern
  list as a command, ending false flags on skills that parse command lines.

- `kendex init --kind skill` scaffolds now say what a SKILL.md body is for:
  commands and rules, never internals.
- Polish: project cards open that project's library, links into My Library land on a clean filter strip, the app uses the Geist typeface, and dialogs ask in the words of the button that opened them.
- `kendex updates` lists an install edited on disk, marked `[edited on disk …]`, even with nothing newer, so it agrees with the app's Home about the same scope.
- My Library rows no longer carry a customization legend, icon colour or "Customized in" line; the package page's header is the one place that says where a package is customized.
- Installing the session-start drift hook over a declaration that was switched off switches it back on, so a yes to the note is a yes to it running.
- Adding a project says only that it was added. The start-of-session note for agents is offered on the project's card in plain words, with its state shown there.
- The offer to commit follows the action you just took: it names what that action changed, appears only where that action wrote, and can commit only that work rather than everything waiting.
- The project card's start-of-session note is now Package checks: a factual state read per coding tool, an info button explaining the check, and a confirmation listing every file the setup writes.

- Multi-paragraph review-rule additions render as nested bullets in AGENTS.md. Other bot files retain their paragraph format.
- **Breaking:** move review-bot settings to `[bot-instructions]` in the effective manifest. Prefix each child table with `bot-instructions.`. Remove the separate bot configuration file and re-render.
- A git older than 2.41 is refused with one sentence: what this host's git answered, that kendex needs git 2.41 or newer to write a checkout, and to install a newer git.
- `kendex report` stamps the source commit and rendered hash the lock recorded for the reported asset into the issue marker, so triage can date a report; an undated asset stamps `unlocked`.
- **Breaking:** the updater signing key rotated. An install of an earlier build cannot verify releases signed with the new key — reinstall once from kendex.ai.






- A changed entry of a `kendex.toml` list keeps any key kendex does not model only while the entries around it fix which slot was its own; two changes side by side do not, and the key goes.
- An update, a version switch and a Follow source flip each say one thing: the tool whose copy went to the trash, else the tool whose copy was left as it is, else that the action landed.
- Forking an edited rendered agent now keeps that rendering's body text instead of translating its harness vocabulary back to the catalog's wording.

- A Customize save that refuses after a leaving package's uninstaller has already run now reports it as a failure naming what ran; the reload is offered where the refusal has nothing to report.
- Deleting a package no longer waits on the read that names where to install it again: the note appears once that read lands, and Delete is live from the start.


- The `report` command no longer appears in general help or bundled package instructions; owners can still invoke it directly.
- The marketplace About tab is a profile: author, license, homepage, when it last changed, what it holds. Repository and homepage are links; Packages dates, sorts and says where each is installed.
- A marketplace's on/off switch per project moved from its page header to that page's Projects tab, and Check for updates moved from each subscription's menu to the Marketplaces page header.
- Marketplaces: Subscribed lists one card per marketplace naming the places that hold it, Packages sorts by name, Community is a card grid, and Subscribe says what it does.
- The take-over confirmation says in one sentence that kendex moves the files and each tool goes on reading them at the same path.


- On Claude Code a model tier is a pin: `opus` renders as `opus`, not `inherit`. Say `inherit` to follow the session model.
- A model of the wrong shape for a harness or an effort level it does not accept is refused at render, and an `[agent-frontmatter]` key a harness never renders is a manifest finding.
- kendex no longer lists `~/.codex/prompts`, a directory Codex stopped reading in 0.118; a Codex command is a skill.
- **Breaking:** `growth-guards` is now `commit-guards` and `size-ratchet` is now `doc-limits`; keys are `COMMIT_GUARDS_*` and `DOC_LIMITS_*`. Rename declarations and keys, then run `kendex apply`.

- A marketplace's Projects tab now lists the places that install from it and opens one. Switching a marketplace off in a place, and dropping it from a place, moved to that place's card on Projects.
- `kendex source list`, `enable` and `disable` say what they do to the packages installed from a source rather than to its declaration.
- "Scan a folder" is now "Find existing projects", and says before you choose a folder that it only searches for existing setup. Choosing a folder starts the search; a typed path has its own action.
- Installing asks what and where in one place: which packages, then which places — personally, one project, several, or all projects. One Install per surface replaces the four pickers and buttons.
- After an install, kendex names every place the packages landed in, names any that refused, and offers the way to the place that now has them.
- "Subscribe and install" on a marketplace row now subscribes you personally and then asks the same what-and-where questions every other install asks, so those packages can go into a project.
- Every Update on the Updates page shows what would change before it writes — one package, one place's worth, or everything.
- The Updates table's package name opens that package, and the place beside it opens what is installed there.
- A marketplace page has no Projects tab. Each package and each curated set names the places it is installed in and opens them; the source's location, its alias and those places are on About.
- Curated-set cards open from anywhere on the card. The name, the description and the counts read as three steps, and the Open button beside the name is gone.
- A row, card or chip that names a thing now opens it, by click or by Enter, everywhere in the app; a safety score opens the package's Safety tab. Open buttons that repeated the container are gone.
- The Shared files chip now names the files several harnesses read and what changing one costs; Forked, Bundled with, and a harness row's folder, version and count badges say what they are too.
- Comparing package versions, previewing an update and reading your own edits all open the same full-height panel over the page, and closing it leaves you where you were.
- Every screen that lists files draws one tree with folders you can open and close, and the file or its diff beside it: the package page's new Files tab, the marketplace page, and the commit dialog.
- A package's Overview reads top to bottom — where it came from, whether your harnesses load it, its version, then its README — and its files moved to a Files tab of their own.
- The update review shows what an update changes in the same file tree and diff as the rest of the app, with the two versions named above it.
- Home, Projects, Settings and Problems use plain words: a harness is never a tool, a package is removed rather than deleted, and the status bar says when kendex last scanned.
- Marketplaces and the install dialog use plain words: a harness is never a tool, a named group of packages is a bundle, and this computer is never this machine. A name clash names no origin.
- Templates and bookmarks use plain words in the app and the CLI. Creating a template says kendex copies packages it does not manage and leaves the project's files alone.
- The Library, package pages, package checks and Updates use plain words, and switching on package checks no longer promises the check runs once other waiting changes install.
- Customize, Harnesses, project changes and the commit offer use plain words: automatic agent skills name no marketplace, and a package whose files are edited on disk is no longer marked Customized.
- The terminal uses the app's words and names no marketplace where a package may be your own. It states what --clobber and a failed refresh do, and a no at a write question writes nothing.
- Save on the Customize tab now shows which files the edits on the page land in, grouped by file, before it writes one.
- Installing into a folder that is not a project yet asks first and makes it one, instead of refusing until a tool directory is created by hand. Your home directory is not one of those folders.
- A hook's command and an MCP server's endpoint moved to the package's details, under what each kind calls them.
- My Library rows and the package page show what a package's author says it does, not the command a hook or an MCP server runs.
- Hovering or focusing a package name shows its summary, with More opening the package page when the author wrote more than fits.
- Library search reads the same words the marketplace search reads, so one query finds a package in both.
- An MCP file another program left empty is no longer a problem where the scope that writes it declares and records no server. One that will not parse or read, or lacks a managed server, still is.
- The desktop app sorts what it shows into problems, decisions, notices and updates. Problems and the footer hold only what needs action; Home's notices and updates can be dismissed.
- A failed scan or update check, missing installed files and an unreadable project folder show red on every screen, and a decision waiting on you shows orange.






- bot-instructions: `[bot-instructions.repo] code_review_path` names the rendered doctrine file, which must sit directly under `.github/instructions/`.
- bot-instructions: an `AGENTS.md` § Code Review Rules region longer than its directive line is a finding — `adopt` reports it under `agents-region`, `check` under `drift`, `render` replaces it.
- bot-instructions: `.github/copilot-instructions.md` points at `.github/instructions/code-review.md` rather than restating five blocks, and CodeRabbit reads it through `code_guidelines`.
- bot-instructions: the review doctrine renders to one file per repository, `.github/instructions/code-review.md` by default, and the `AGENTS.md` § Code Review Rules region is one line pointing at it.
- **Breaking:** the install record is version 11. Commit `.kendex-lock.json`; machine fields move to `.cache/kendex/lock-local.json`. Move a version 10 project lock to `.kendex-lock.v10.json`, then run `kendex apply`; renders matching that old record are updated, while every mismatch remains a conflict.
- An older record is refused by name, never upgraded in place.
- A clone or a cleared cache must run `kendex apply` before forking an agent that requires skills.
- `kendex check` records a matching committed render silently and reports a differing one as stale, once per state under one session-hook deadline; a copy whose file vanished is never recorded.
- On Arch, `kendex` and `kendex-git` now install the desktop app as well as the command, and update guidance names the package that owns the install instead of guessing it.
- kendex lists a loose `.mts`, `.mjs`, `.cts` or `.cjs` module under a Pi root's `extensions/` as a pi extension, beside the `.ts` and `.js` files it already showed.

- The app's **Update now** updates a `kendex` command an installer recorded, wherever it sits. Where another owns it or it needs permissions the app lacks, the card names what moves it instead.

- CLI stdout is byte-identical for all verbs. On stderr `apply` and `add` close on the outcome ledger, `remove` heads its ops `changes:`, `check` on a needs-attention line and `verify` on its verdict.
- Keeping an edited agent as your own now reads its marketplace: the copy comes from the published file, so its `description:` and `tags:` come from there too.
- Update all now brings each place current in one pass instead of one per row, so a project with several packages behind updates settles in a single apply.
- The install record says where each bundle sits: the source it was read from, that source's repository, and the commit the set is held at.
- An older kendex refuses a record this version wrote, so do not go back. Update every install sharing the project.
- **Breaking:** a global skill installs into `~/.agents/skills/<name>`, the tree Codex, OpenCode, Pi, Gemini and Copilot read; Claude Code and Antigravity link at it. Reinstall global skills once.

- **Breaking:** `check --catalog --json` and `marketplace mine --json` are schema 3: the held-back and warned counts go, replaced by `safety_findings` on check and `safetyFindings` on mine.
- In schema 3 a finding's `file` is a path to open and its line is in `line`, part of the finding's identity. Read `line`, never split `file`.
- Taking over a skill kendex did not install reads as one action: "Manage these files" on the row, a confirmation naming the move and saying nothing is deleted, then Proceed, not a red "Keep them".
- A package's safety check has its own Safety score tab, with the score on the tab beside the words. Overview opens on the package itself rather than on the check's findings.

- The package page's `Remove…` is now `Delete`, and its dialog names every project the package goes from and the marketplace to install it from again.
- A My Library row shows its customization mark when you hover the package name, so a package's description sits directly under the name at rest.


- **Breaking:** installing a package from a git repository needs git 2.41 or newer. Ubuntu 22.04, Debian 12 and the command line tools of Xcode 16 and earlier ship older ones — install a current git.

- **Breaking:** kendex reads only the format it writes. Move a refused lock file aside, keep it, and apply again: it is the only record naming a pi `hooks/` or `hooks.json` beside its root.
- **Breaking:** a `kendex.toml` from another version is refused and left exactly as written. Move it aside and declare again, copying from the file you moved.
- **Breaking:** a pi hook left in the older layout beside a scope root is no longer enforced: the carrier runs `kendex/hooks/<name>.sh` alone. Install the item fresh to have it guard again.
- A place the safety check could not read now says so, instead of showing the score from the last reading that worked. Scores are dated by when the check last ran, not per place.
- Marketplace switches, Unsubscribe and Turn on no longer wait on a fresh subscription read: they act, and the engine refuses anything the rows turned out to be wrong about.
- Creating a marketplace refuses when the containing folder does not exist, naming it, instead of making it. Importing refuses two selections whose copies would land on each other, naming both.
- `kendex fork` and its rename refuse any kind but a skill or an agent, naming the kind. Hooks, commands, MCP servers, plugins and Pi extensions have no fork path.
- A forked item's frontmatter `name` line is rewritten whole, so a trailing comment on that line does not survive the copy.
- A conflict listing no longer offers `kendex apply --replace-unmanaged` where the plan shows an item the sweep would refuse on. Each item's own way out is unchanged.
- `--replace-unmanaged` refuses the whole run when an item it swept up has a conflict replacing cannot settle, naming each blocked item and what blocks it. Nothing is planned or written.

- Pi now enforces the kendex hooks: `pi-hooks` spawns the rendered `.pi/kendex/hooks/*.sh` scripts instead of its own copies, so Claude, Codex and Pi run the same bytes.


- `kendex check` relays growth-guards' own commit-hook verdict when it has one, and only where `.git/hooks` holds an install's helper. kendex reads no hook file; the stranded-shim report is gone.

- A Mine folder whose GitHub remote is spelled with `www.`, mixed case or a trailing slash now resolves as the repository it is, so it can be submitted like any other.
- **Breaking:** a hook selector spelling `planner` now gates every `role: planner` agent, and no rename rewrites it. Renaming a roleless `planner` agent drops its gate, so declare the role first.
- **Breaking:** the visible-pane default follows `role: planner`, not the name, so an agent named `planner` with no role now renders in the background. Declare the role.
- **Breaking:** Claude, Pi and OpenCode withhold the question tool by `role: planner`, not by the name `planner`, so a rename changes no tool. Declare the role on a `planner` agent that has none.

- The `kendex` command an installer records is identified by its path alone, and Update now no longer refuses a command that changed under the card: it installs and says what became of it.
- harness-ci's `harness-only` reads the manifest header shape kendex writes, and carves every skill path when a manifest says `in-place` on a line it cannot tie to a name.


- A four-space-indented ``` at the top level no longer protects the text below it: markdown reads that indent as a code block whose one line is the backticks, not as an open fence.
- Text inside a raw HTML block is left as authored, tool references included. A blank line ends a `<div>` or `<details>`; `<pre>`, `<script>` and `<!-- -->` end at their own closing marker.
- Changelog checks accept edits to combined release notes. Fragment validation remains; collation checks its destination before writing.

- Hook and rendering notices start with stable reason keys, escaped values and the source of hook exclusions, followed by their English explanation.






- Preflight names checks that cannot run because an optional tool is unavailable. Its final result lists skipped lanes while preserving the existing exit status.


- Where packages ship one key with different defaults and your `kendex.settings.toml` already sets it, the note says your line is what your scripts read, not a default none of them reads.
- **Breaking:** a settings template may write nothing after a value but `# required`. A trailing comment now fails `kendex marketplace check` — move it into the comment block above the key.
- `kendex refresh` writes nothing into `kendex.settings.toml`. An `add` seeds the arriving skill's `# required` keys; a save from the app writes the key it names. A key you delete stays deleted.

- **Breaking:** `changelog-entries --collate` folds the changelog fragments in at release, replacing the removed `changelog-collate` tool and the `--list` output it read.

- `kendex apply` manages a marked `.gitignore` block for the `tmp/` folder, install ledger, and cache in Git projects.






### Removed

- **Breaking:** vstack-era installs are not migrated. Install fresh and remove by hand the `vstack-hooks` directory (or `kendex-hooks`, from an earlier 5.x), its `core.hooksPath` and the v1 settings.
- **Breaking:** the growth-guards package's scripts are the only check
  engine: `kendex guard` keeps `run`, `install` and `uninstall`, and drops
  the per-check verbs, `repair`, and `import-v1`.
- **Breaking:** `[guards]` tables in `kendex.settings.toml` are gone —
  delete them and keep the `GROWTH_GUARDS_*` / `SIZE_RATCHET_*` keys the
  package reads. Repos that never converted need no change.
- `KENDEX_DRIFT_HOOK_AVAILABLE` and the pi-hooks `sessionDriftAvailable` setting
  are gone: both passed `--no-available`, a flag `kendex check` never had, so
  turning them off broke every session start.
- **Breaking:** safety is advisory: nothing holds an install or update back.
  The app's Review & apply page, `kendex findings`/`dismiss`/`decisions` and
  `apply --allow-unsafe` are gone.
- **Breaking:** kendex.toml's `[safety-overrides]` and `[safety-reviews]`
  records decide nothing and are no longer read. The next apply removes both
  tables from the file.
- Run `kendex remove trading-design --scope all` wherever it is installed, or drop its `[skills.trading-design]` entries and apply.
- **Breaking:** nothing reads the old vstack names: the files, the `vstack2` directories, the repository redirect, the alias binary, `kendex import`. Rename them to `kendex` or reinstall the scope.
- **Breaking:** `--scope` takes `project`, `global` or `all` only; the v1
  aliases `p`/`local`, `g`/`user` and `both`/`*` are gone. `-g` still means
  global.






- **Breaking:** A skill found only at its own pinned revision, not at the one its source points at, can no longer be assigned to an agent; pin the source there too. Other pins need no change.
- The browser mock backend (`VITE_MOCK`) is gone; the app is exercised in the real window.





- The Updates page's Follow source column and Held tag are gone. A package's own page holds it at a version, through its version picker.

- **Breaking:** the `post-edit-lint` hook and Pi's `postEditLint` setting are gone, so no `.rs` write runs clippy. Run `kendex refresh`, or `kendex remove post-edit-lint` if you declared the hook.
- A pi `hooks/` or `hooks.json` beside a scope root is unmanaged: kendex reads, writes, scans, lists and removes nothing there, `kendex remove` included. Yours to look at and move aside.
- The `auto-update-check` setting. No toggle exposed it, so hand-editing it to false was the only way to set it, and that no longer stops the check; the key is ignored now rather than refused.
- **Breaking:** `kendex marketplace browse --community` is gone; it only reported that the community directory is not built yet. Browse a subscription by name instead.







- `install-git-hooks` no longer rewrites the shebang of a hook it wrote earlier: a hook under an interpreter it cannot verify is refused. **Breaking:** delete that hook and re-run the installer.

### Fixed


- A blocked declaration now names every position its take-over empties. A
  tree read through a tool's own link sits at two, and `apply --plan` named
  one while `--replace-unmanaged` moved both.
- `kendex adopt` is no longer offered for an item whose tools hold copies that differ. Capture refuses those, so the suggestion named a command that always failed; the offer asks what the verb asks.
- In the app, a row you just settled no longer comes back. A machine-wide
  check that started before the change and landed after it overwrote the
  newer reading, and kept it for the freshness window.
- `kendex report --skill` files against kendex, like `--agent` and `--hook`
  already did; a skill installed from anywhere else still files against your
  own repo.
- `kendex report --upstream` takes a GitHub repo spelled any way — shorthand,
  https URL or `git@` — and files against it when your lock records the asset
  from that repo.

- `kendex remove`, and any CLI apply, refresh or unsubscribe that drops a
  package, runs its declared uninstaller before the files go, so dropping
  `growth-guards` disarms the commit hooks.
- A refresh cuts opencode.json's `kendex-hook-` `instructions` rows to what it renders now, so a row kendex wrote leaves with its render. Other rows are untouched; pre-rename rows go by hand once.
- Removing a skill whose harness copies are only partly present now finishes. A copy already gone, or a link whose target was, failed the move to the trash and rolled the removal back on every retry.
- harness-ci's `harness-only` reads manifests at the selected head and answers `false` for a diff touching an in-place skill or `.agents/hooks` script: project source no longer stands CI lanes down.


- The Library's From column says "Your own" for a skill adopted in place; it read as a marketplace with no repository. The Mine import inventory reads such a skill's bytes from the tree it sits in.
- `kendex fork` refuses an item that is already yours — `local`, or a skill
  adopted `in-place`, whose tree of record a fork would quietly demote to a
  render of a hidden copy.





- `kendex refresh` says when this clone's `info/exclude` ignores `.agents`, as it did for `.gitignore`, from any linked worktree too. That rule hides the tree from git status, so nothing commits it.
- The lock records each skill's tree and links. **Breaking:** redo an install an older kendex made by hand: refresh, remove that scope's lock file and the trees and links kendex wrote, then apply.
- On macOS the commit hooks were written but never made executable, so git
  ignored both and an armed repository gated nothing. `guard install` reports
  armed only when the bit is really there.
- `guard` verbs run from a linked worktree find the package under the same
  project path in the main checkout, not only at its top level.
- `kendex guard` relays the package's summary line on stdout and its warnings
  on stderr, instead of putting both on stdout.
- A `growth-guards` package inside the work tree, beside a git directory kept
  there, is no longer resolved as the main checkout's copy and run as the
  repository's commit gate.
- A `core.hooksPath` whose value ends in a newline no longer makes `--check`
  inspect a different directory and report the repository as armed.
- Under `--separate-git-dir`, the generated git-hook helper no longer runs a
  `growth-guards` package sitting beside the external git directory.
- A directory name containing a single quote can no longer inject shell into
  the generated git-hook helper, which could make every commit pass unchecked.
- The commit chain finds its gates in a project whose directory name ends in a newline. The path was truncated, so a gate that would have failed the commit was reported as not installed.
- The commit chain finds its sibling gates in a kendex project that sits
  below the git top level; they were skipped as not installed, so a gate
  that would have failed the commit reported nothing.
- `kendex check` no longer reports commit-hook drift at a project whose only
  `growth-guards` item is an agent of that name rather than the skill.
- The guard verbs work in a checkout whose path is not valid UTF-8 or
  contains a newline; they used to report a path that does not exist.
- The `harness-ci` wiring guide covers a lane that reads a path family beside
  the render verdict; the single-gate condition it shipped skipped that lane
  whenever the classifying job died.
- A commit hook that lost its execute bit no longer reads as armed. Git
  skips such a hook silently, so the harness gate stood aside for a gate
  that ran nothing and the commit went through unchecked.
- The growth-guards `--check` reads an install whose `pre-commit` or
  `commit-msg` script is missing or not executable as not armed — that state
  blocks every commit.

- The guard verbs run the package's scripts through `sh` on Windows, where
  `#!` lines are not honoured, instead of failing to start.
- The growth-guards `--check` reads an empty `core.hooksPath` as hooks
  switched off, rather than measuring the repository root in its place.

- A hook of your own that mentions a guard marker mid-line is left alone: no longer refused, rewritten or reported as a stale shim. A line that ENDS with the marker is still the installer's own.
- A blocked commit is told to run `kendex guard install`, which restores the
  helper, instead of `kendex refresh`, which does not.
- The guard verbs find the package under the project's own root, so a kendex
  project below the git top level is no longer reported as having none.


- OpenCode, Gemini, and Copilot agent renders list required skills at
  `.agents/skills/…` — the tree those tools read — instead of per-tool
  directories a default install no longer writes.

- Simultaneous app and CLI account calls share one token refresh, so they no
  longer invalidate the sign-in by rotating the same refresh token twice.
- Registry refresh timeouts and rate limits no longer sign the machine out;
  the app or CLI keeps the credential and can retry.
- A package's Follow source switch moves at once, on or off, instead of freezing the Updates table for the seconds its write takes. Rows in other places stay live; the flipped package's place waits.
- `kendex adopt` and the app's keep refuse a path-shaped name and a symlinked destination, so neither trashes a directory outside the tool's folder. A namespaced skill is kept from one directory.
- `kendex check` exits 1, not 2, when packages await re-evaluation, so the session-start report no longer opens with "kendex check could not run". `kendex drift-hook` reinstalls the changed script.
- A hook found in a settings file is safety-checked on its own entry, not the whole file: a `permissions.ask` guard naming `mkfs` no longer flags every hook beside it, and one carrying it scores.
- A project reached through a symlinked path no longer misreports an
  editor save conflict as a plain failure or loses package update
  timelines to a "history could not be read" warning.

- A pi-hooks carrier registered through a scoped path such as
  `./packages/@vanillagreen/pi-hooks` no longer draws the false "nothing
  will run it" warning from `kendex apply`.

- Customize › Customized packages lists every package you changed at that location, hand-edited and forked ones included, so it matches the Library's "Customized in" mark instead of settings alone.
- macOS builds are Developer ID signed and notarized: installing from any
  channel no longer ends in "kendex is damaged" or an `xattr -cr` workaround.

- A settings or `kendex.toml` save from a copy something else wrote since — another window, a resize, the CLI — no longer puts the older file back: it is refused and retried, or offered Reload.
- A refused apply's rollback keeps the hand edit that refused it — a
  `kendex.toml` change landing mid-apply — instead of restoring the older
  copy over it.
- The Library works from the keyboard: each package name is a button, so Tab reaches it and Enter opens it. Dragging across text to copy it no longer opens anything, in any list or card.


- An apply is no longer refused as "scope is busy" while nothing else runs: locks release when an apply finishes instead of waiting on a file a just-launched program held open. Same for downloads.
- Home's Installed tile counts what the Library counts — packages, not
  per-harness copies — so the tile and the table it opens agree.
- A harness's name on the Harnesses page opens the Library showing
  everything that harness has, the way a project's name already does; the
  count badges still narrow to one kind each.
- Home answers a failed scan: the page says why and offers Scan again, and a later failure keeps the last figures, labeled as the last kendex could check. The status footer stops saying "Up to date".
- Updates and Marketplaces say when a check failed and offer a retry; rows kept from an earlier check are headed as last-checked, and acting on stale rows waits for a good check.
- Overlapping reads land in order: a slow early read cannot overwrite a fresher answer, changes apply in the order made, and a change that fails midway re-reads instead of showing old rows as current.
- Codex reads the same skill as every other tool: the invented 8 KB
  SKILL.md split is gone (Codex has no such limit), and old `details.md`
  splits are cleaned up on the next apply.
- Everywhere the app says a package is customized it now says where
  ("Customized in vg · 1 of 3 places"), and a place the app has not read
  no longer passes as untouched.
- A debug build keeps its own home and cannot touch your real setup —
  the `lock.json was written by a newer kendex` surprise. Opt out
  deliberately with `KENDEX_REAL_HOME=1`.
- Items blocked by files already on disk no longer deadlock, half-install or misreport: apply names the files and both ways out, and `apply --plan` and `verify` count what they skipped.
- Pi no longer halts every session start in a managed project: kendex's Pi hooks moved out of Pi's reserved `hooks/` directory, and refresh migrates an existing install, moving only what kendex wrote.
- `kendex apply` and `kendex refresh` print what they cannot change and
  why, instead of "nothing to do".
- The Linux app draws at the right size on HiDPI Wayland (native client, X11 fallback; `KENDEX_GDK_BACKEND` chooses inside the AppImage), and the menu entry carries the window class and icon sizes.
- On Linux, a helper command that outlived its time limit can no longer
  take unrelated processes down with it.
- Concurrent saves can no longer leave a settings, manifest, lock, or
  snapshot file half-written.
- An agent renders only the skills it actually has; a removed reviewer
  skill no longer comes back on every apply.
- A marketplace package's preview scores what installing would write.
- An unreadable catalog's own bytes are shown escaped, never written to
  the terminal.
- `kendex adopt` binds an adopted item to the tools that were actually
  reading it, not the scope's full defaults.
- Symlinked repository paths read as catalogs again.


- "How a marketplace repo works" can be read from the keyboard.
- Match marketplace pages and the Community list against subscriptions by repository identity on any host, and keep two Windows drives declaring the same folder path as two marketplaces.

- Say why the Settings page, the version it shows, and the marketplace authoring guide could not be read, instead of a blank page or a loading skeleton.
- Keep Pi extension records after partial updates, honor pinned revisions, and route app reports when an install record is unreadable.

- Keep Name, Kind, Safety and Status on screen in the Packages table at every window width, giving up the other columns by priority as the window narrows.
- A config file several surfaces read is warned about once, so Home, Problems and the footer count one broken file as one.
- Home's Needs attention rows say what is wrong and what to do: the edited row names each package and opens the Library narrowed to them; an unreadable config file gets a row and a Problems card.
- A skill read through a tool's link to a shared tree is warned about once, and the Library's edited facet keeps the rows a failed re-check left behind instead of waiting on it.
- The package header and the Customize page read the rows a failed update re-check kept, as the Library and Home do, so a fork or edit is never shown on one page and unknown on the next.
- The Customize page's place chips keep their marks after a failed re-check that kept its rows, the same rule the Library and the package header read.
- Setting up a project's package checks refuses a registered folder that is gone, naming the path, instead of rebuilding it as a project-shaped folder. The card offers nothing until it is found.
- Tell one installed file from another by what the scan read, so a tool's two roots and an import name the same file, and a package page says what it is waiting on.
- Keep a package and a same-named file nobody installed apart: each opens its own page and carries its own origin. A copy a tool stores as another kind keeps its Remove.
- Open the row you clicked: a package and a same-named file nobody installed no longer open each other's page. Counts wait for the check behind them, and say so when it fails.
- Keep a package installed for several tools at once one package, and keep an unrecorded file's page from saving another package's settings.
- Two files nobody installed that only share a name are two Library rows, each opening its own page, while one file several tools read stays one row.
- Tell installations apart by the file each one is, so a package and a stranger sharing its name never take each other's origin, page, tabs or actions.
- Read every package's origin, places, actions and counts from the record that claimed the file and the scan on screen, so nothing shows another package's state or an older answer.
- Credit a hook registration to the package only in the file its install wrote, and keep an unrecorded row's page from reading or writing the declared package beside it.
- A page about a file nobody installed no longer reads or changes a package that shares its name, and counts wait for a check that answers about the scan on screen.
- Show one Library row per installed package, whatever each tool stores it as. A hook installed for six tools was six rows reading "Not managed"; it is one row now, under its own type.
- Give a repository's own pre-commit hooks the git a plain commit gives them when kendex commits: their glob pathspecs match their files again, and `git check-ignore` answers instead of exiting 128.
- Say that a marketplace's Packages tab is still reading while its read is out, instead of stating that the marketplace offers no packages before anything has read it.
- Say that a subscribed marketplace has not been downloaded yet on its Bundles, Packages and About tabs, naming Check for updates, instead of reporting that first state as a read failure.
- A marketplace's Packages tab counts an installed hook in the places holding it, and no longer credits a catalog name to an unrelated package whose registration happens to share it.
- The Updates page says when nothing is installed and when no check has run, instead of calling both up to date, and keeps the check wherever a scan could not read the whole machine.
- My Library's Installed table now drops its lower-value columns on a narrow window instead of running the health dot off the right edge; they come back as the window widens.
- Pressing a greyed-out button inside a row or card that opens something, such as Update while an update runs, now does nothing instead of opening the package page.
- Stop Home's edited-packages row from promising to keep or discard the edits; those choices belong to the package's own page.
- Say on a bundle page and a package page that the marketplace hasn't been downloaded yet, as a plain line rather than a read error, instead of showing the engine's refresh error for that first state.
- Say on the Library's Packages tab that a subscribed marketplace hasn't been downloaded yet, naming Check for updates, instead of counting it among the marketplaces kendex couldn't read.
- Say on an installed package's Files tab and Overview that its source hasn't been downloaded yet, in the header's words, instead of calling that first state a failed read.
- Show no installed count on Home, My Library or a project card after a failed update check, nor on a card whose place it missed; Home and My Library say why. Count packages whose files are missing.
- A narrowed My Library row takes its Where cell, its missing-files badges, its source and its click from the places that narrowing shows. Fork badges still name every place a package is forked in.
- A Library row for a package whose files were deleted shows its description and is found by a search of that text, read from the install record as an installed row's is.
- `kendex refresh` installs and records a declared Pi package with no install record, files matching its source and no `npm install`, once confirmed, asking again about anything that adds to its plan.
- Codex/OpenCode: opus → `gpt-5.6-sol`, fable → `gpt-6-astra`, sonnet → `gpt-5.6-terra`, haiku → `gpt-5.6-luna`. Pi: same sonnet/haiku ids under `openai-codex/`; opus/fable inherit.
- The commit offer after a refresh no longer reports a rebase in progress on a checkout holding only a leftover `REBASE_HEAD`, and its line names the rebase directory it found.



- `kendex check` no longer records a hook, MCP server or plugin whose settings entry was removed, broken or moved from under it after the deep pass proved it, so `kendex apply` does not put it back.


- Report and library ownership work without a readable lock. Verification keeps record errors visible, and record-existing recovery preserves matching renders even when CI metadata is absent.

- CI derives generated files from the kendex writer inventory, so carrier extension source and unrecorded code always run product checks.
- Pi updates preserve source ownership under the scope writer lock, and verification checks recorded package bytes for drift.






- Count packages, not installations, on the Harnesses and Projects kind badges, so a badge's number is the number of rows in the Library view its click opens.
- Cite a planned install's safety findings at the catalog file the bytes came from, not at a destination nothing has written yet; the line comes too, where the install is a verbatim copy.
- The macOS app opened from Finder runs on the login shell's `PATH`, so it finds the git a person installed to clear the 2.41 floor; a login shell that stalls no longer holds the launch.
- Bot instruction checks leave installed package files unchanged, so kendex verification does not report Python caches as local edits.


- Library, Browse, Updates, package details, Customize, Marketplaces, Sources, the report dialog, `kendex apply`, and `kendex remove` now show malformed record errors.
- A check and the writes that change what it reports now wait for each other, and one write runs at a time, so a check answering mid-write no longer puts the old rows back.

- Pi resolves the project the way `kendex` does before rendering, so a session in a subdirectory gets the same guards. `PI_CODING_AGENT_DIR` is used only when root-anchored.


- **Breaking:** `import --json` is schema 2. An empty `hash` is a failed read only where `problem` is null. A set `problem` names bytes a catalog cannot store. Import refuses a Codex TOML agent.


- Refuse agent forks and hide fork actions when a harness cannot render their access settings, instead of recording a fork that may widen access.
- The catalog's bundles installed nothing, and `kendex marketplace new` scaffolded the same mistake: members belong under `agents`/`skills`/`hooks` lists, not a `members` key.
- The marketplace Bundles tab lists every curated set the catalog declares, including ones whose members it no longer offers. A pending read shows a loading line and a failed one shows its error.
- A marketplace page opened for a repository outside GitHub no longer sits on a disabled "Checking subscriptions…" forever; it offers Subscribe once the subscription list has been read.

- `kendex check --catalog` fails a `[bundles.<name>]` body with a key kendex does not read, `add --bundle` refuses a set the catalog offers no member of, and apply keeps what such a catalog installed.

- The package page names a source no fetch has downloaded yet and drops the Try again beside it, instead of reporting a failed read that re-reading cannot lift.
- The package page's file list says when its read did not land and offers it again, instead of drawing a package with no files.



- A read no longer fails because kendex could not write or delete its cache. A full or read-only home costs a re-fetch next time instead of an error, and an expired sign-in still says so.
- The account now says so when the failure is on your machine — a refused credential lock, a full disk, a second kendex holding it. It used to read as "Offline", blaming a directory nothing had asked.
- An update, discard, fork or install-beside whose apply fails re-reads the machine like one that landed, so Home and the audit stop counting copies its uninstallers removed.
- The Library's From column and a marketplace's Installed in column keep the newest read of where each copy came from, so an older read answering late no longer puts a pre-install answer back.


- A failed install, subscribe, repository change, source toggle, unsubscribe, editor save or audit action re-reads the machine like one that landed, so Home and the audit stop counting removed copies.






- `kendex apply` keeps what a catalog installed when nothing declares it now and the catalog will not read, is gone, or is off — one declared by name included — and the plan names that catalog.
- `kendex add --bundle` refuses a set whose members land on none of the tools the install targets, naming the set and the tools, instead of recording an install that puts nothing on disk.
- Catalog checks report set members the catalog does not offer and fail the check with the set and member names.
- A `[bundles]` table, set body, member list or description written in a shape the reader will not read is that catalog's breakage instead of sets and members that silently go missing.
- Saving in the editor, installing a package, applying a repository effect, or checking your submissions now shows why when the app cannot reach its engine, instead of quietly going idle.
- A Pi hook on `PostToolUse`, `Stop`, `TaskCompleted` or `SessionStart` runs: kendex registered it and reported it enforced while the pi-hooks carrier dispatched tool calls alone.
- A project hook for Codex, Gemini, Copilot, Pi or Antigravity finds its script when it runs, so it works in a project with no git repository or below the git top level. Pi needs pi-hooks 0.10.0.

- A curated set's tool picker opens before any member is ticked, offering every tool the set could install to, and Install all is held back when that picker is emptied by hand.
- Installing into a project from a personal marketplace whose alias the project already uses for a different repository is refused instead of silently rebinding the project's subscription.
- An agent's rendered Required Skills list is preceded by a blank line, so the render passes the markdown format lane every harness reads it under.
- `kendex add --pi-extension` names the real path (declare the package in `kendex.toml`, then `kendex update-pi`) instead of saying support is coming.
- The CLAUDE.md shim is written beside a project's own AGENTS.md files only; an AGENTS.md inside a harness render tree such as a rendered skill gets none.
- A hook's advisory instruction file (OpenCode, Cursor) renders one paragraph per line with blank lines between, so a fresh install passes the md-format lane.

- A person's edit to a Pi agent's `effort` key survives a fork instead of reverting to the publisher's value.
- A Pi agent whose model inherits the session now renders its effort as an `effort` key, which `pi-agents-tmux` passes to the child as `--thinking`; before, the effort was dropped with the model id.


- Hold the marketplace Install buttons back when narrowing the tools on offer leaves nothing picked, rather than installing to no tool and reporting success; a hidden tool returns with its offer.
- Agents install for Antigravity at the global root alone, the one `agy` reads: a project declaration now says Antigravity cannot hold one there rather than writing a file nothing reads.
- The commit-guards installer refuses to arm from a linked work tree, where it would point every commit in the repository at scripts that vanish with that tree; run it from the main checkout.
- Adding a project says "Adding project…" while the write is out, refuses a second press, and closes as soon as the project is registered rather than waiting for the whole machine to be read.
- Going back out of a browse begun for one project no longer leaves that project selected, so the next install does not quietly target it.
- Switching tabs while browsing for a project keeps that project, so the install still opens on it.
- A new project card says "Checking installed packages…" while its contents are read, and "Project added; package check failed" with a Try again if that read fails. Zero is never shown unchecked.
- A package that changes the repository asks about it after the install has said what happened, instead of interrupting a multi-place run with a second window.
- An install whose files landed says so even when kendex cannot read the place back afterwards, and names what it could not read beside that place, instead of reporting that the install failed.
- An install into several places says which places took everything, which took only some of it, and which refused — with the reason each refusal gave, beside the place that gave it.
- The commit offer lists what a project holds now, not what an earlier write left, so a commit can no longer take files the offer never showed you.
- The questions after an install come one at a time and in order: what was installed where, then anything a package changes in the repository, then what to do with the files kendex wrote.
- A folder search always reports: what it found, what is already added, that nothing matched with an offer to add the folder itself, or why the folder could not be read with a Try again.
- Installing a package from a marketplace table offers its optional extras, the same as installing it from its own page.
- Searching a folder kendex cannot read says so, with the reason, instead of reporting that the folder holds no projects.
- An update review left open while kendex re-reads now follows what it reads, and waits for the changes to be on screen before it writes.
- A folder marketplace is titled by the name its catalogue declares, with Local folder and its path, so a checkout subscribed as `.` never reads as a marketplace called `.`, read or not yet read.
- A marketplace's card, page, curated sets, packages and the breadcrumb above them show one name: the one its catalogue declares, else what its source resolves to, read or not yet read.
- A package with no README says so on its Overview instead of showing whichever of its files came first.
- The commit dialog compares the bytes git will commit, so a checkout that converts line endings no longer shows every line of a file as changed.
- The commit dialog never reads a file through a folder replaced by a link, and it opens both halves when an update replaces a file with a folder of the same name, either way round.
- The commit dialog reads the file you opened, not another whose name its own name would match as a pattern.
- The commit dialog says when it could not read a file rather than drawing it as one the commit deletes, and it opens a file in a project with no commit yet.
- The commit dialog reads only the files kendex wrote whole, never the configuration files it edits one key in, and it names a permission change the commit carries even when the text changes too.
- Installing into a project from the command line adds that folder to your projects, so the app shows it and its packages without a second command.
- Naming a project through a link and a `..` reaches the project at that path, instead of a sibling of the link that could be another project entirely.
- A project reached through a linked folder reconnects under the name you type for it, and the line after a reconnect says a folder is clean only where a read actually covered it.
- A place's marketplaces dialog closes when its folder stops being readable, instead of leaving writes aimed at a folder kendex can no longer open.
- A project card whose folder could not be read no longer opens that place, so the Library cannot draw it as an empty project and offer to install into it.
- A project whose folder kendex cannot read says so, instead of reporting "Nothing from kendex yet" and offering to add a start-of-session note to a folder that is not there.
- Picking a folder with no kendex record in it says exactly that, rather than claiming nothing is installed there.
- A place is offered for an install only where a scan actually opened its folder, so a project added since the last scan is never treated as one kendex has read.
- Reconnecting a project leaves nothing behind pointing at the folder it came from: no page to go back to, no read still landing, no question waiting.
- A read that fails after a reconnect leaves the new folder saying it could not be checked, instead of the card reading as a project with nothing in it.
- A reconnect is kept when a settings read lands around it, instead of the card going back to the folder the project left with the new one already recorded.
- Picking the folder a project already points at says what is recorded there when something else owns it, instead of only that the project already points there.
- A project whose recorded folder now has a link standing where it was is still reconnected and still removed by naming that folder, instead of being reported as one kendex never registered.
- `kendex project reconnect` takes a relative folder name for a project whose folder has moved, the way the other project commands do.
- Removing a project from the list drops the questions kendex was still holding about files in its folder.
- Home says to restore access to a project folder it could not read, instead of sending you to point the project at a folder it never left.
- A project folder that could not be read is told apart from one that is gone, a folder kendex cannot open included, and a place it has not read takes no install.
- A template holding a bundle and a plugin under one name is refused as one contested name before anything is written, instead of installing the first and refusing the second part-way.
- `kendex verify` fails and `kendex refresh` says so when a package kendex armed here reports its effect not in force, or its check cannot be taken, naming how to arm it again where that applies.
- A template install or a collection add on a fresh machine reuses the seeded kendex subscription instead of refusing it as a duplicate.
- The app's Refresh on a fresh machine fetches the kendex marketplace the Marketplaces page already lists, so a template install no longer waits on a subscription nothing could refresh.
- A first launch lists the kendex marketplace as subscribed instead of refusing Subscribe as a duplicate, and a project's first write no longer adds a second kendex subscription.
- An install no tool it would be declared for can take is refused before the manifest gains a declaration, and the guided install's Install button stays off with no tool found on this machine.
- A hook, command or MCP server installs by name from the local source, so a template carrying one installs every member; a template install that refused names what it wrote, or that nothing went in.
- An installed package whose file was deleted outside kendex no longer reads as healthy: Home, the Library and the package page say so, and the package page offers Repair.
- Head the commit window with what is uncommitted in the project, the way the terminal does, instead of attributing every pending file to the action just run.

- A refused push or pull request ends on git's or gh's own refusal rather than on a hook's output, with the hook's lines kept above it.
- A package whose rendering was deleted outside kendex keeps its row in My Library, marked missing files with Repair, and a place's kind badges count it, instead of both dropping it.
- A template, collection or `project add --template` install refused before it writes leaves no subscription, local copy, declaration or projects-list entry behind.
- `.kendex-generated.json` lists one path per line, sorted, so a merge conflict between branches adding renders is bounded to the lines holding those entries, not the whole set on one line.
- Removing a harness clears stale shared skill records without false edit conflicts. Held replacement installations protect shared files, and edited files retain ownership records.
- A non-interactive refresh checks every selected scope before it writes, and reports prepared warnings and findings before it refuses missing consent.
- `kendex refresh` over a fresh clone checked out with CRLF line endings (`core.autocrlf=true`, the Git for Windows default) leaves `git status` clean instead of reporting kendex's files modified.
- Show a shortened path or name in full in a tooltip that stays open while the pointer moves over it or keyboard focus rests on it, and give screen readers the full value.

- `apply` and `remove` take an undeclared Pi extension whole: settings entry, append-system block, bin links, package directory and record; refresh reports the orphan instead of refusing.
- A Copilot hook with an empty matcher is registered without a `matcher` key, so it runs on every tool instead of being skipped.






- Windows installs and later clones use one portable identity for rendered text, including first Pi package installs, removals across CRLF and LF checkouts, and a refresh over an uncommitted render.

- Armed app and CLI updates refresh bot instructions. Commit and restore preserve other AGENTS.md edits. Unarmed updates run no package code and show setup guidance. App errors show findings first.
- Restore a Pi package registration during refresh when its installed files and lock record are still current.

- `kendex update-pi` and the session drift check name a second copy of a managed Pi package under either `extensions/` directory Pi loads, once per run, with the paths to move.
- Cap the source cache: each marketplace keeps the snapshots its locks name plus the newest three (`KENDEX_SOURCE_CACHE_KEEP`), and a command-line refresh says how many older ones it removed.

- A dependency two items share stays on while either is on: switching one hook or skill off no longer parks a companion the other still runs.
- A hook names the hooks it cannot work without: declaring `lane-mail-check` alone installs its two wrappers, and a wrapper is left out or removed wherever its judge will not run, naming both.
- An edit to a package you forked is the fork's own content now: apply keeps the files, folds them into the fork, and stops reporting a conflict it offered no way out of.
- The plan names each item and where its write lands, following a symlinked harness directory. A write leaving the project is refused, and a rollback puts bytes back only in the file they came from.


- Renaming a fork now writes the new name into the package's own file, so the renamed skill or agent installs instead of being refused at the next apply for calling itself by its old name.
- Keeping or renaming an edited agent no longer hands back denied access, drops its skills, hooks or a section, or changes what others render. It refuses a name it cannot hold or another agent uses.
- Switching a package's version, and turning Follow source back on, now say when the copy on disk was held back instead of reporting an update that never reached the files.
- Updating a package a bundle also carries now moves that package alone — the bundle and its other members stay on the version they were installed from.
- Keeping a plain-named skill no longer deletes the namespaced skills stored under that name; it is refused, naming what is stored there.
- A globally installed agent is told to read its required skills from the directory they are installed in. It named its harness's own directory, where the default delivery no longer writes them.
- The warning that a command installed as a skill is offered by other tools names every tool that reads the directory it landed in, not Pi alone.
- Forking, diffing or updating a skill installed with `method = "copy"` reads that tool's own copy. It could read a same-named skill out of the shared tree instead, or find nothing at all.
- A skill whose shared rendering is refused no longer reports that the other tools reading that directory can see it; nothing is installed there to see.

- Mine now says when it could not check your submissions, instead of reporting every marketplace as never submitted and offering to submit work already in review.
- An expired sign-in now reads as expired everywhere instead of quietly signing you out: a submit that meets one stops offering the submit, and the submissions poll no longer hides it.
- Signing in as another account no longer shows the previous account's name, or reports its sign-in as expired. An identity read belongs to one sign-in.
- A sign-in the server rejects is removed from the credential store, so `kendex login` signs you in again instead of telling you to log out first. If the removal fails, the CLI says what to run.
- macOS: Update now works on a Homebrew cask install, and the app relaunches into the new version instead of exiting. It refused the symlinked `/Applications/kendex.app` launch path before.
- A refresh no longer deletes another project's files. **Breaking:** a record naming a path outside its project is refused; delete the lock, then apply to reinstall.
- A keychain that will not release the sign-in now says so, in the app and in `kendex login`. It used to report the community directory as unreachable, sending you to check a working network.
- Settings seeding no longer misplaces a key — inside a multiline value or array, in a second `[env]`, or beside an `[[env]]` it cannot join — and reads a quoted key as the key it is.
- Forking in place, and keeping a marketplace's packages when you unsubscribe, now refuse a symlink inside `.kendex-local` that would have put the copy outside the project rather than in it.
- Forking an agent from a rendering that says tool names in its own harness's words keeps the words the catalog published it in, wherever the capture can still tell which line is which.
- A forked or kept agent keeps the skills it was rendered with; if the scope stops offering one, kendex refuses and names it rather than dropping the agent's Required Skills section.

- A package page's mark now answers for the package everywhere, as its Library row does. The Customize tab marks which places and settings hold your changes, and names the skills an agent gets.
- Codex now loads the agents kendex renders for it. Every one carried a `tags` key Codex rejects, so it ignored all of them and warned at launch.
- Forking an agent takes off exactly what the next render writes again — nothing of the person's or the publisher's own prose, and nothing left behind to stand twice.
- Forking or renaming an agent onto a name that drops a built-in tool deny is refused, on every declared tool. Catalog settings carry; a fork needs one known revision across them, so refresh first.
- A settings-template value spanning several lines now seeds whole, instead of an unterminated line that stopped `kendex.settings.toml` parsing. A value nothing closes is named, not written.




- The package page follows an update started on its Projects tab, its buttons name the place they act on, a failed read says so with a retry, and a package with nothing to read stays quiet.

- The safety score no longer flags a dangerous switch a document writes in a code span, so a README or SKILL.md explaining one scores clean. The switch written as code still counts.
- Windows: `kendex add`, `refresh` and `apply` no longer fail with "Access is denied" before changing anything, so packages can be installed there at all.
- On Windows, hook commands and the uninstaller line a package prints are spelled with `/`, so a shell runs them; a root whose plain spelling names the same folder no longer shows as `\\?\C:\...`.
- A skill only a pinned revision carries is available again, and one two pins disagree over is not: an agent's Required Skills row, and a fork of that agent, now match what the plan installs.
- The desktop app can now update a `kendex` command installed before kendex recorded which file it had installed; running the command writes that record.
- On Windows, a package a harness installs is now one kendex verbs can find, a project skill's link reaches the tree it names, and a package's history and its origin read the same as everywhere else.


- Adopting a plain skill no longer deletes an item a declared catalog stores deeper under that name: the adoption is refused and names what is stored.
- A catalog checks out the same bytes on every machine: its own `.gitattributes` no longer converts line endings or runs a smudge filter, and the mirror kendex clones carries no host git template.
- After an elevated `kendex update`, the next run of that command tells the app which bytes are installed, so the sidebar keeps offering to update it instead of falling silent.
- A code span's reach in the safety score is the block markdown gives it: a fence, thematic break or HTML block ends it, a lazily quoted or indented continuation does not. Cached scores refresh.
- On Windows, a refusal that names the item already stored in a name's slot spells its path with `/` instead of `\`.
- On Windows, the three adopt refusals that name where an item was expected spell that path with `/` instead of `\`.

- Skill audits read markdown with a full parser: a switch a table row keeps out of a code span now scores as a live use, and one behind a list indent or autolink no longer does.

- `kendex check` no longer reports a repository's armed git hooks as unverifiable from a linked worktree, or from a checkout whose path contains an apostrophe.
- `kendex verify` and `kendex check` now answer inside a git worktree, and `kendex refresh` there works on the worktree: a lock copied in from the main checkout reads against the tree it sits in.




- A version switch or Follow change that fails now re-reads the package. It could leave the old version on screen as settled, over a manifest the failed attempt had already moved.

- Names and paths off a catalog or a scanned folder reach the terminal as their own characters wherever the CLI prints them. `kendex show --file` and `--readme` still print a file as its own lines.


- `kendex.toml` is edited in place. Adding, forking, adopting and detaching change the keys they name, so the comments, blank lines and key order you wrote stay where you put them.
- The Copilot mark now takes its harness colour in the app, instead of rendering black.
- Importing a skill or agent under a new name writes that name into the copy's own declaration instead of landing a package named something else, and refuses where the file carries no frontmatter.
- Pi now runs every `PreToolUse` hook kendex installs for it, custom ones included, not three built-in guards. Needs pi-hooks 0.9.0: `pi install npm:@vanillagreen/pi-hooks`.

- `refresh` and `apply` write back the install record a scope declaring only Pi extensions lost. **Breaking:** `verify` exits non-zero on a scope that declares items and has no install record.
- A tool reference between backticks in two different table cells is now reworded for the reader's harness. The cells are separate blocks, so markdown never quoted it, but it used to pass through.
- A rendered agent body keeps every byte of a code sample that sits in an indented block or in a backtick span closing on a later line; the prose rewrite used to edit tool names inside both.
- `install.sh` installs the kendex command on macOS. Its elevated write passed `install -D`, a flag the mac's `install` reads as taking an operand, so the install exited instead.
- The Marketplaces page and the Customize page no longer go blank when drawn before the settings read lands: reading the project list re-rendered the window until it crashed.
- Switching Follow back on now re-reads the scan and the audit behind its own apply, so the machine inventory and the scores stop answering for the bytes the flip replaced.

- An agent requiring a skill installed with `method = "copy"` is told to read it from the directory that copy wrote, not the shared tree a copy never writes.
- A hook that names no harness in its `harnesses` line no longer installs on Antigravity, whose hook payload is not the shape such a hook reads; the plan notes the skip.


- Count what a failed collection install already wrote: a step that subscribed or pinned before it failed now reports those changes in the closing ledger instead of none of them.
- A command installed as a skill no longer warns that another tool offers it when that tool's loader would reject the installed name.

- The note saying which other tools already see an installed skill no longer names a tool whose loader would reject the skill's name.
- Refresh removes departed harness renders. OpenCode hook removal clears generated Bash permissions and trashes empty settings files while keeping user settings.

- Gemini commands now expand the arguments you type: a command body's `$ARGUMENTS` is written into the Gemini prompt as `{{args}}`, which Gemini reads.
- Gemini CLI is detected by its `~/.gemini/settings.json`, so a machine with only Antigravity installed no longer reads as having Gemini CLI too.
- CI stops treating a file as generated when the last rendered package becomes in-place source.
- CI runs product checks for new generated-path claims, and refused writes no longer grant generated ownership to user files.
- Refresh keeps committed inventory entries for skipped items.
- Refresh replaces stale Codex and Pi hook commands and removes duplicate handlers after a command template changes.
- Installer notices and errors start with stable keys and values. Invalid version options report option errors before a download starts.

- A dependency landing in a place whose lock can't be read now says its standing isn't known, instead of reading "not offered here", and the install picker won't let you ask for it.
- A place whose lock kendex can't read no longer hides packages or blanks Updates: rows read "Not known" even from cache, pages there offer no install — a redirected one isn't checked — and say so.
- A Problems card names the place and which of its files kendex couldn't read, stops calling a Personal problem a project's, and sets the error in body colour with its steps at body size.
- An install or subscription is judged against the place it lands in: its records, a name already taken there, and that place's added instructions. A problem somewhere else no longer blocks it.
- Long folder paths no longer push the Install and Create template dialogs past the window edge; the folders shorten and the buttons stay in view.
- In a narrow window, each row of a marketplace's package list still says how many places hold the package, under its name, and opens those places.
- A template's page lines its breadcrumb up with its title.
- Pressing a row's tick box in a marketplace's package list or in Bookmarks selects the row instead of opening the package, so Install selected and Add to template appear.
- The Updates page counts the places its updates are in, not its rows, and the update review says "Update 1 package?" for one package in several places.
- Skill installs and content hashes exclude tool caches at every directory depth, while nested skills can still publish authored build directories.
- Removing a package from the app now runs its declared uninstaller first, so the repository is disarmed before its scripts go, and the action says what ran.
- Group matching safety results across harnesses and avoid repeat audits of identical content during refresh.
- Your git's line-ending configuration no longer decides what a package installs; on Windows it added a carriage return to every line. Reading your own repository is unchanged.
- A catalog checked out before the line-ending fix is rebuilt after you upgrade, so the fix reaches what your cache already holds and not only what you download next.
- A `# required` key you have not set is named even where kendex cannot write `kendex.settings.toml` at all — something else in its place, or `[[env]]` in the file. It was dropped in silence there.




- Check recommends apply for missing recorded files so renamed packages do not cause a repeated refresh request.

- Ownership routing checks every observed copy and accepts short Pi names. Pi check previews now refuse the same source conflicts as updates.
- Ownership stays within each observed harness. Record-only recovery rejects unresolved declarations and post-preview edits while accepting ordinary notices.
- Package pages keep the author's summary when a recorded copy is missing, using only that place's record.
- Installing from a personal folder marketplace into a project reads the folder the marketplace was declared as, not a folder of the same name inside the project.



- `kendex refresh` now updates a Pi extension whose source changed while its installed copy is unedited, instead of failing until `kendex update-pi` runs.
- A Pi extension you disabled in the Pi extension manager stays disabled after `kendex update-pi` or `kendex refresh` reinstalls its package.
- Pi reports share byte and completion checks. Check directs repairs to update-pi; refresh reports packages it cannot repair. Failed dependency installs stay pending until a retry completes.
- Commands find the nearest project marked by kendex.toml even before it has a lock file or generated directories.

- Refresh reports final Pi safety and conflicts once, confirms its writes, and closes settled writes with commit handling, counts, and a drift snapshot on refusal or cancellation.

- A package script kendex has just written now starts even while kendex itself still holds the file open: the start is retried within the call's time limit instead of failing with "Text file busy".
- The CLI refuses a project in a temporary folder (`/tmp`, `$TMPDIR`, `.scratch`) unless `--throwaway` is passed; Home's line for a folder not found offers pointing it elsewhere or removing it.

### Security

- kendex adds the `.gitignore` entry for a project's private env file before writing the first credential into it, rather than alongside.
- A credential typed in Customize is written to the project's private env file and nowhere else: never `kendex.settings.toml`, a plan description, a displayed diff, an error, a log or a commit offer.
- On Windows the private env file is created with an access-control list naming your account alone, never the folder's; a save whose list cannot be applied is refused, naming the failing step.
- `kendex update` verifies the desktop app download against the signature the release publishes, and refuses a mismatch rather than installing it. The installed app and CLI are left as they were.
- `kendex update` verifies the kendex command it downloads, not only the app: an altered binary is refused and the installed command left alone. `KENDEX_UPDATE_FEED` is honored in debug builds only.
- **Breaking:** A lock records which project wrote it, so a refresh no longer trashes a checkout nested inside the project. Existing locks are refused: delete `.kendex-lock.json` and apply again.
- The executables a Pi extension declares, and the system text it appends, now have to sit inside the package. A path reaching outside is refused the same way on every platform.
- `kendex update` and the app's Update button hold each download to the release's signed record of what it published for this target, so a real signature over another release's binary is refused.
- The update card no longer offers `sudo kendex update` for a `kendex` command it cannot write: the installer instead, or the download page where there is none. Neither is held to the release key.
- A run with root privilege writes no `kendex` record file, so a `sudoers` policy keeping `HOME` cannot point a root write at a path the invoking account owns. The next unprivileged run records it.
- Arming git hooks for one kendex project in a repository no longer lets a second project in that same repository run its own commit guards under that consent.




Releases before 1.0.0 (the vstack-era numbering up to 5.0.1) are not listed here; their history is in git.

[Unreleased]: https://github.com/vanillagreencom/kendex/compare/v1.30.0..HEAD
[1.30.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.30.0
[1.29.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.29.0
[1.28.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.28.0
[1.27.1]: https://github.com/vanillagreencom/kendex/releases/tag/v1.27.1
[1.27.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.27.0
[1.26.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.26.0
[1.25.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.25.0
[1.24.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.24.0
[1.23.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.23.0
[1.22.2]: https://github.com/vanillagreencom/kendex/releases/tag/v1.22.2
[1.22.1]: https://github.com/vanillagreencom/kendex/releases/tag/v1.22.1
[1.22.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.22.0
[1.21.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.21.0
[1.20.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.20.0
[1.19.2]: https://github.com/vanillagreencom/kendex/releases/tag/v1.19.2
[1.19.1]: https://github.com/vanillagreencom/kendex/releases/tag/v1.19.1
[1.19.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.19.0
[1.18.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.18.0
[1.17.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.17.0
[1.16.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.16.0
[1.15.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.15.0
[1.14.4]: https://github.com/vanillagreencom/kendex/releases/tag/v1.14.4
[1.14.3]: https://github.com/vanillagreencom/kendex/releases/tag/v1.14.3
[1.14.2]: https://github.com/vanillagreencom/kendex/releases/tag/v1.14.2
[1.14.1]: https://github.com/vanillagreencom/kendex/releases/tag/v1.14.1
[1.14.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.14.0
[1.13.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.13.0
[1.12.2]: https://github.com/vanillagreencom/kendex/releases/tag/v1.12.2
[1.12.1]: https://github.com/vanillagreencom/kendex/releases/tag/v1.12.1
[1.12.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.12.0
[1.11.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.11.0
[1.10.1]: https://github.com/vanillagreencom/kendex/releases/tag/v1.10.1
[1.10.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.10.0
[1.9.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.9.0
[1.8.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.8.0
[1.7.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.7.0
[1.6.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.6.0
[1.5.1]: https://github.com/vanillagreencom/kendex/releases/tag/v1.5.1
[1.5.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.5.0
[1.4.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.4.0
[1.3.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.3.0
[1.2.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.2.0
[1.1.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.1.0
[1.0.1]: https://github.com/vanillagreencom/kendex/releases/tag/v1.0.1
[1.0.0]: https://github.com/vanillagreencom/kendex/releases/tag/v1.0.0
