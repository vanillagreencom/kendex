# D008: Unbound Copilot classes inherit and repository instructions follow declarations

[← Decision Index](INDEX.md)

**Date**: 2026-09-27

**Status**: Active

**Research**: [KEN-1937](https://linear.app/vanillagreen/issue/KEN-1937/prove-copilot-package-compatibility-and-enable-early-review-work)

**Decision**: A Copilot model class without a binding resolves like `inherit`: the agent runs on the session model. A consumer `[model-bindings.copilot]` binding writes the class's native selector without a compatibility warning. Pass an explicit per-agent model ID through as written. Omit `reasoningEffort`. [copilot.rs](../../crates/core/src/render/agent/copilot.rs) writes `include-custom-instructions` when the catalog or project declares it. [D021](D021-runtime-model-classes.md) owns the class table.

**Why**: Copilot ranks an agent file's `model` above the launch's `--model`, so an automatic class pin would silently override the operator's choice. A consumer that binds a class explicitly chooses that its agents outrank the launch model. A Copilot subagent reads repository instructions when its file enables them. The owner directed Kendex to render declared package settings in answer 1797321056-1728256-922. [KEN-6574 design record 1](https://linear.app/vanillagreen/issue/KEN-6574/kendex-renders-each-package-as-its-author-defined-it-adding-nothing-of#comment-be6d3413) records the instructions amendment, implemented in [kendex#8185](https://github.com/vanillagreencom/kendex/pull/8185).

**Rejected**: Mapping unbound classes to Copilot's current Claude ids: still outranks the launch's model without a consumer choice, and an id the account lacks may not load. Writing the instructions flag automatically would override the catalog or project owner's choice.

**Revisit when**: Copilot changes the precedence of the launch's `--model` and the agent file's model, or a subagent with no `reasoningEffort` is measured running at Copilot's default effort rather than the session's.
