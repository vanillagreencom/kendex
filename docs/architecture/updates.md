# Nothing installs unless the signed digest names it

Read before changing the release feed, signing, digests or self-replace.

## The approach

Both shells discover updates from a public feed. A signed digest document binds each download to its release and target. For rolling main builds, it also binds the source commit and build number. The updater checks that identity and the download hash before installation.

## Why

An attacker who can serve the feed could offer a genuine older download, or another platform's, and a signature on the download alone would verify it. The digest document is what ties the download to the release the feed claimed.

## Rules

- Do verify every download against the digest document at `crates/core/src/release_digests.rs`; a genuinely signed document for another release or target is refused, as is one the key does not cover.
- Do fail a release lane that produced no signature rather than publish a command no client can verify.
- Do pin one updater key in two places that rotate together, `crates/app/tauri.conf.json` and `crates/core/src/update_feed.rs`, held equal by `crates/app/tests/tauri_config.rs`.
- Do replace a command only where its path is writable and outside a package-manager prefix, and name the manager that owns one: a Homebrew prefix or the Nix store by the prefix alone, a distro prefix by the package pacman, dpkg or rpm names. The card says which.
- Do keep the notice's feed check off the launch path and serialize it across kendex processes. [The update checker](../../crates/core/src/app_update.rs) owns the automatic interval. A manual refresh bypasses that interval. Preserve the last valid document on a bad response. Replace a symlinked cache entry without touching its target.
- Do keep release-only bundle settings in the overlays under `crates/app/release/`, never in `tauri.conf.json`, which tauri-build reads at compile time.
- Do let `inside_the_app` in `crates/core/src/install_channel.rs` be the one judge of a command an installer put inside the desktop app: it is the app's to update, and no verb records it as the installed command.
- Never replace in place a Linux desktop build that is not an AppImage, whatever its permissions: the updater downloads AppImages (`crates/core/src/install_channel.rs`).
- Never let a tagged release read the main channel except through `kendex update --git`. That run, and `install.sh --git` over an installed command, refuse a main build whose version core is behind the installed one. A tagged desktop app never replaces a recorded main command with a release command.
- Never let a privileged macOS command-link write rely on the earlier check. [The link writer](../../crates/core/src/command_link.rs) revalidates the link at the privileged step and protects `/opt/homebrew`.
- Never let a release build honour `KENDEX_UPDATE_FEED`; a debug build alone does.
- Never move the channel pointer backwards: `tools/release-channel-point` changes the pointer only to a newer build. On the main channel it authenticates the current and candidate documents and orders their build numbers; on the candidate channel it only orders their versions.

## The canonical example

`ReleaseDigests` in `crates/core/src/release_digests.rs` verifies the signed release identity and target before its `verify_command` or `verify_app` method checks the download hash. A new download path uses those checks before installing anything.

## Revisit when

The updater key has to rotate while clients pinned to the old key are still in use, or a release channel appears whose builds are not numbered in one sequence.

## Not governed

The [app-deploy skill](../../.agents/skills/app-deploy/SKILL.md) owns release publication. The [packaging reference](../../packaging/README.md) owns the package-manager recipes.
