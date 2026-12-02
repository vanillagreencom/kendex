# Declare, diff, apply

Read before changing planning, apply, the manifest, the lock, ownership, take-over, forks, the generated-file inventory, verification, workflow adoption, tracked outputs, or the commit, push or pull-request offer that follows a write.

## The approach

The desktop app and CLI share one engine in `crates/core`. The manifest records intent. The lock records provenance, including the source and hash of each render. A scan reads the current installation without becoming a source of state. The engine compares the scan with the declaration and applies the difference.

One scope is either global or one project root. An installation is one source item on one harness in one scope. A fork rebinds a declaration to the local source. Adopt keeps an existing file and changes the declaration to match. Take-over keeps the declaration and moves the existing file to the trash.

The generated-file inventory records what can be compared against declared content. Use the lock's recorded positions to prove write ownership. The [generated-file inventory rules](#the-generated-file-inventory) cover adopted workflows. The [repository-effects rules](repo-effects.md) cover proof from a published standalone checker.

## Why

Intent in one declared file can be diffed, reviewed and committed, and a clone holding the manifest and the lock reproduces the setup. A lock that records provenance makes a reinstall a no-op, a cross-source name collision a refusal and an update a comparison. A scan that is only a view keeps the disk from becoming a second source of truth that drifts from the declaration.

CI and the commit offer need a committed list of candidate renders. Verification proves their content against declarations, including bot files the package checker reports outside that list. Keeping that list a record and not a licence stops a stale inventory, or one a branch rewrote, from authorizing a write over a person's file. The adopted-workflow exception writes nothing and moves only bytes the leaving package's own tree vouches for, so a stale record cannot take a person's edit.

A write that also committed would turn every apply into a commit the person did not review, in a repository kendex did not create. Leaving the files as diffs as a first-class answer lets a person apply, look and decide.

## Rules

The [engine invariant suite](../../crates/core/tests/invariants.rs) checks rules 1 to 8. Review holds rules with no named check.

1. Do replace a generated artifact only under its ownership rule. An edited install is a conflict with two exits, adopt or take-over. An edited fork may carry the edit back to its local source when that source still matches the last apply and can preserve the edit. The [fork tests](../../crates/core/tests/edits_and_forks/) check the exception.
2. A removal the person made is never re-added, and a value the person set is never clobbered.
3. A content hash covers every input that shapes the artifact: the source bytes and every manifest section that reaches the render.
4. Do keep provenance for every installed kind. A same-source reinstall does nothing, a cross-source collision names the original source and a fork explicitly rebinds to local. Unsubscribe transfers a shared member to the surviving bundle's resolved source and preserves its installed hash. For unsubscribe with keep, copy source-form bytes before changing intent. Keep the subscription closure exact and preserve a skill's relative links when its delivered positions agree. Keep refuses a conflicting local target and edited packages except MCP servers. The [unsubscribe tests](../../crates/core/tests/unsubscribe_keep.rs) and [detach source capture](../../crates/core/src/engine/detach/capture.rs) own those checks. Read-only report and verify may compare matching declaration and render bytes when the lock is unavailable, with the lock failure visible.
5. Enable and disable are lossless: a file-backed kind toggles by rename, a kind inside a shared config file by a structured edit that keeps every unrelated key.
6. Never overwrite or delete an unmanaged file. Prove ownership with the lock's recorded positions. For recoverable version 10 project records, accept only a matching hash at the declared position. An adopted workflow leaves only under the [inventory rule](#the-generated-file-inventory). A foreign symlink is a conflict. Keep a person's link at shared configs and manifests. Response-style shared files refuse links and bind the write to the observed regular file. The [output-style suite](../../crates/core/tests/output_styles.rs) checks that boundary.
7. Do make an apply transactional. Revalidate observed hashes before mutation, journal the old bytes and roll back on failure. Recovery must be safe to repeat. An empty plan writes no journal. Write a production manifest through apply with the hash of the bytes read as a precondition. Give each atomic write its own temporary file. A project plan must refuse a missing root. Follow the [trash rules](trash.md) for removal.
8. One writer per scope: every apply holds an OS-level scope lock keyed off the canonical root, and a busy scope is a refusal.
9. kendex never stages, commits or resets in a repository it did not create, beyond the explicit offer under [§ The commit offer](#the-commit-offer). Review holds this rule; no test does.
10. In-place edits are byte-faithful: an edit changes the keys it names and nothing else, newline included, and a file it cannot read is refused. The one exception, a repositioned list entry losing keys the model does not carry, is stated at `crates/core/src/manifest/fold.rs`. `crates/core/tests/byte_faithful.rs` holds it.
11. Do validate before mutation. Refusal preserves the manifest, lock and install tree byte for byte. Preview validates the render with the target harness's loader rules. Judge a subscription an install needs in the same plan as the add. Plan every scope of a combined CLI apply before any write, then replan projects under the same refusal options. The [collection CLI suite](../../crates/cli/tests/collection_cli.rs) and [project-target suite](../../crates/cli/tests/project_path_target.rs) check those boundaries.
12. Verification compares content, not provenance: an artifact kendex cannot compare is reported uncompared, never as passing. A hook's `harnesses` pin that leaves out a tool kendex would write the hook to, or names a tool the hook excludes, is a `notice` row; the engine's skip decision, `EngineReport::pinned_hooks`, is its one source, and the run stays clean, `--strict` included. `crates/cli/tests/verify_hook_pins.rs` holds it.
13. Every external process goes through one hardened constructor in `crates/core/src/process/`, with git's redirecting environment cleared, every prompt path closed and a timeout on every call. A raw `Command::new` elsewhere fails the `raw-command-new` lane of `tools/guard`.
14. One spelling per path and per artifact: a root is canonicalized on entry and never re-spelled, and the names are `kendex.toml`, `.kendex-lock.json`, `kendex.settings.toml` and `KENDEX_*`; no older product name is read anywhere.
15. A manifest read migrates a supported older schema in memory through the step table. The plan or the next write persists it once, with comments and layout kept. Every schema bump ships its step. A file no step rewrites is refused and left byte for byte. Never keep the old form working beside the current form. Lock reads decode expanded v11 and compact v12 into one model without writing; the next authorized write persists v12. Earlier locks remain refused except for the existing v10 project recovery.
16. Claude Code reads `AGENTS.md` itself. kendex writes no `CLAUDE.md`. Former whole-file shims stay with the project for sessions that still need imports; refresh drops their generated-path records without reading or removing the files. Personal files and symlinks at these positions stay untouched. The old `.claude/CLAUDE.md` link to the root `AGENTS.md` retires. Gemini keeps its `context.fileName` key; a missing or stale key is drift. `crates/core/tests/instruction_shims.rs` holds it.
17. A credential a package declares under `[secrets]` is written only to the project's private env file, created owner-readable, never to `kendex.settings.toml`, and only after the rule that makes git ignore it is written.
18. Do present the verb and its parameters as data. Keep pasteable commands in the fixed [drift report](../../crates/core/src/drift/report.rs) and [navigation](../../crates/core/src/drift/report/render.rs) templates or in owner-authorized notices.
19. Do keep recorded revisions for `refresh --locked` where records agree with the declaration and each other. Fetch a missing recorded commit when available. Resolve a declaration at its source revision when the commit cannot be recovered, its known selector changed or its dependency or set revisions disagree. A legacy unknown selector remains held until refresh records it. Keep unrelated pins held. Unlocked refresh brings catalogs current, add keeps installed dependency revisions and verify at record keeps the recorded pins. The [locked refresh](../../crates/cli/tests/refresh_locked.rs), [locked apply](../../crates/cli/tests/apply_locked.rs) and [dependency pin](../../crates/core/tests/package_pins/hook_requires.rs) suites check this rule.
20. A render's on-disk identity leaves out the tool caches `source_read::TOOL_CACHES` names at every depth, so a cached render still reads as the bytes kendex wrote; `.git`, `node_modules` and `.venv` inside a render stay the person's and keep the edit hold. `crates/core/tests/edits_and_forks/tool_caches.rs` holds it.
21. A hook registration is reconciled, not added to: `engine::item_record` records what a hook registered, a catalog moving it retires the recorded entry where the document still holds it, and an entry the record cannot name with certainty is the person's to keep. A hook removal on empty input creates no registry. `crates/core/tests/hook_records.rs`, `crates/core/tests/hook_removal.rs` and `crates/core/src/configedit/tests.rs::hook_removals_preserve_an_absent_registry` hold it.
22. Do report an unsupported event on a catalog hook's declared harness as failed delivery. Land supported copies and leave the declaration incomplete. Record-only recovery requires a complete declaration audit and matching read preconditions. A custom hook may instead fall back to advisory prose with a warning. The [hook promises](../../crates/core/tests/hook_promises.rs), [migration](../../crates/core/tests/migration.rs) and [custom hook](../../crates/core/tests/custom_hooks.rs) suites check the distinction.
23. Permission intent is typed as `Unspecified | AllowOnly | DenyExtra`; it survives parse and merge and reaches every renderer. A manifest `deny-tools` only narrows the intent. An `allow-tools` override replaces it and may widen it, since it is the person's explicit choice (`crates/core/src/render/permission.rs::PermissionIntent::effective`). When a renderer refuses the intent, apply removes the older, wider rendering (`crates/core/tests/permissions.rs`).
24. Do keep a plugin item's namespaced identity in the manifest, lock and UI. Use the harness name rule for the disk spelling. Refuse both declarations when they land on one file. Only agents, commands and skills may carry a plugin segment. The [command name](../../crates/core/tests/command_names.rs) and [plugin registry](../../crates/core/tests/plugin_registry.rs) suites check this rule.
25. One pass, `engine/posture.rs`, writes `.gitignore` per plan, before the writes it protects; a second writer would bind to bytes the first replaced. The managed block excludes only per-machine state, never a repository document and never the lock, which is committed. Whether a repository carries the project, for this pass, is git's answer, never a `.git` marker, so a project nested in a larger checkout is covered. The tests in `crates/core/src/engine/posture.rs` and `crates/core/tests/secret_storage.rs` hold it.
26. In a project, a tool leaving the list takes back what kendex wrote for it there: its renders go as for any removal, and a JSON or TOML configuration file the removals leave holding nothing goes to the trash, with the directories they empty (`apply::Plan::prune_emptied`), except a TOML file still holding the person's comments. Codex's `[features] hooks = true` stays, since kendex cannot tell it from the person's own setting. At the personal scope nothing is retired or pruned beyond the removals, since a tool's own settings file can be what marks it installed. `crates/cli/tests/install_ux/dropping.rs`, `crates/core/src/configedit/tests.rs::a_document_a_removal_empties_is_retired` and `::a_toml_document_a_removal_empties_is_retired` hold it.

Never derive manifest state from what is on disk, and never write a second copy of a decision another module owns: the capability table and hook delivery are [harnesses.md](harnesses.md), the generated-paths set is `GeneratedPaths`, under [§ The generated-file inventory](#the-generated-file-inventory).

### The generated-file inventory

- Do let [`GeneratedPaths`](../../crates/core/src/engine/generated_paths.rs) own the inventory. Keep records for retained installs from both the committed and pending inventory until removal or prune. Include declared workflow adoptions.
- Do leave a skill's top-level `tests/`, `evals/` and `DEVELOPMENT.md` out of every render; `SealedSource::rendered_item` is the one reading of which files an install holds, and an edit to one of those entries moves no hash.
- Do keep the shared refresh caller outside the inventory. The [adopter](merge-rail.md) checks it against shipped history. Verify other adopted workflows against the template's source bytes at the declared revision or the recorded commit under `--at-record`. An edited installed template cannot attest a workflow. Refresh never rewrites or restores an adopted workflow.
- Do take an adopted workflow out with its package: where the package leaves the install record and the copy still holds the bytes of the template in the package's tree, the copy goes to the trash and its record leaves the inventory; an edited copy stays, and verify keeps failing it. A tree one tool drops while the package stays is no leaving. While a retired package stays installed, its adopted workflow is held to the template in that package's tree.
- Do keep an invalid inventory's bytes: apply cannot erase an adoption declaration it could not read.
- Do read `.kendex-generated.json` at both endpoints in CI, from the render plan, with in-place sources and Pi carrier payloads outside it.
- Do keep committed renders at the bytes their sources render. The `own_renders` check compares planned writes with the committed inventory. The install record stays as `main` holds it, per [D007](../decisions/D007-lock-record-on-main.md).
- Never write the inventory from a consumer of it: a consumer reads the list and compares, as `crates/core/src/engine/generated_paths/own_inventory.rs` reads kendex's own inventory against a fresh render of the catalog.
- Never add a path to the inventory by hand except in a worktree, where `kendex refresh` would re-render the whole tree: there the entry is added sorted, one per line, and `cargo test -p kendex-core --lib own_inventory` judges it.
- Never treat a listed path as owned whole where `GeneratedPaths::beside` names it: the manifest, `kendex.settings.toml`, `.gitignore` and the shared edit targets are written into, never replaced.

### The commit offer

After a write, offer commit, commit and push, or commit on a branch and open a pull request. Leaving the files as diffs is the default and completes the write successfully.

- Do commit only what the action wrote. Let [the deletion rule](../../crates/core/src/commit_offer/paths.rs) decide which deleted paths the committed inventory owns whole. If the committed lock is unreadable or unavailable, claim only deletions the on-disk lock proves are whole-file renders. Name an unproved deletion and leave it unstaged.
- Do carry a file kendex does not own whole, the manifest, `kendex.settings.toml`, `.gitignore` and the shared edit targets, only where the action changed it from a clean state; `Scan::carried` in `crates/core/src/commit_offer/mod.rs` is the one answer every count, list and commit reads.
- Do run the commit through `git commit`, so the repository's own hooks run on it, and hand a refusal from git, a hook or `gh` to the person in that program's own words, whole.
- Do hold the offer where an armed package says the commit would carry its files stale, per [repo-effects.md](repo-effects.md), and offer its setup instead. For configuration effects, use that document's selected owner for both reported paths and the check; the superseded package runs no check.
- Do ask at most once per run per project.
- Do build a new surface for the offer on `Scan` in `crates/core/src/commit_offer/`: it reads `Scan` and formats, and decides nothing.
- Never undo a commit: no revert, no moving a branch ref backwards, no reset, no stash. The one working-tree write, `restore` in `crates/core/src/commit_offer/restore.rs`, puts named paths back to what the last commit holds and touches no ref and no index.
- Never let a setting, a flag or a state commit, push or open a pull request without a choice in this run.

## The canonical example

Follow [the add operation](../../crates/core/src/engine/ops/add.rs) for a new writing verb. Plan from the declaration, bind mutations to the observed bytes and use the transactional apply path.

## Revisit when

A harness stores state kendex cannot render from a declaration, so a scan would have to become state, or a second product has to read the manifest and the lock and the versioned-format refusal of rule 15 blocks it.

A project's workflow needs kendex's writes committed with no person present, such as a consumer refresh, and that run has no surface to choose on. The [consumer workflow](merge-rail.md) owns this case for refreshes.

A reader needs to know what kendex wrote at a commit no checkout holds, or a package adopts a file that no template hash can attest.

## Not governed

What a lock row holds and who records it on `main`: [D001](../decisions/D001-portable-lock.md) and [D007](../decisions/D007-lock-record-on-main.md). The trash's bounds: [trash.md](trash.md). Each harness's paths and formats, and which bytes a render holds: [harnesses.md](harnesses.md). Whether a package's files are stale: the package's own checker, under [repo-effects.md](repo-effects.md).
