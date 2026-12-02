# D008: Unbound Copilot classes inherit and every agent carries repository rules

[← Decision Index](INDEX.md)

**Date**: 2026-09-27

**Status**: Active

**Research**: [KEN-1937](https://linear.app/vanillagreen/issue/KEN-1937/prove-copilot-package-compatibility-and-enable-early-review-work)

**Decision**: A Copilot model class without a binding resolves like `inherit`: the agent runs on the session model. A consumer `[model-bindings.copilot]` binding writes the class's native selector without a compatibility warning. Pass an explicit per-agent model ID through as written. Omit `reasoningEffort`. Every rendered Copilot agent carries `include-custom-instructions: true` through [copilot.rs](../../crates/core/src/render/agent/copilot.rs). [D021](D021-runtime-model-classes.md) owns the class table.

**Why**: Copilot ranks an agent file's `model` above the launch's `--model`, so an automatic class pin would silently override the operator's choice. A consumer that binds a class explicitly chooses that its agents outrank the launch model. A Copilot subagent reads no `AGENTS.md` unless its file says so, and every kendex agent works under the repository's rules.

**Rejected**: Mapping unbound classes to Copilot's current Claude ids: still outranks the launch's model without a consumer choice, and an id the account lacks may not load. Writing the instructions flag for reviewer agents only: a per-agent flag is one more thing to keep in step.

**Revisit when**: Copilot changes the precedence of the launch's `--model` and the agent file's model, or a subagent with no `reasoningEffort` is measured running at Copilot's default effort rather than the session's.
