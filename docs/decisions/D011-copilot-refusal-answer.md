# D011: A Copilot hook refusal reaches the model through the registered command, not the hook

[← Decision Index](INDEX.md)

**Date**: 2026-09-28

**Status**: Active

**Research**: [KEN-1976](https://linear.app/vanillagreen/issue/KEN-1976/copilot-supported-hook-refusals-lose-the-guard-diagnostic-in-model)

**Decision**: The Copilot registration for every scripted catalog hook runs the script and captures its output. If the script exits 2 with stderr and stdout has only whitespace or is empty, the command puts that stderr in `permissionDecisionReason` in a deny object on stdout. Keep the script's exit status. Other stdout passes through unchanged, including a hook's own Copilot answer. Register a `[[custom-hooks]]` command as written. `copilot_answer` in [targets.rs](../../crates/core/src/engine/targets.rs) wraps every event using POSIX `sh` and `awk`.

**Why**: Copilot hands the model only `hook exited with code 2` and sends stderr to its debug log, but shows the model the reason of a deny object on stdout. One owner in the registration covers every catalog hook, a hook added later included, and a hook refusing because `jq` is missing still gets its reason through.

**Rejected**: A shared library each hook sources, or an adapter script delivered beside the hooks: every guard changes, or a new artifact to install and remove, for work the command string already does. Exit 0 with the deny object: a Copilot that ignored the object would then allow the call.

**Revisit when**: Copilot carries stderr into the tool result, or documents a preToolUse field other than `permissionDecisionReason` for the model-visible reason.
