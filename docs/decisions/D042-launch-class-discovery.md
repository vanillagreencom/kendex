# D042: Resolve new Copilot item-lane classes from the selected seat

[← Decision Index](INDEX.md)

**Date**: 2026-12-17

**Status**: Active

**Research**: Jarvis answer 1797475016 recorded in [KEN-5278](https://linear.app/vanillagreen/issue/KEN-5278) and the [launch outcomes](https://linear.app/vanillagreen/issue/KEN-5278/model-classes-follow-each-familys-newest-served-release-with-no-table#comment-c7ef6c24).

**Supersedes**: [D021](D021-runtime-model-classes.md) in part, for explicit classes on fresh Copilot CLI item lanes.

**Decision**: A fresh Copilot CLI item lane uses a compatible project `model-classes` override first. An incompatible override refuses. With no override, core selects the newest eligible release in the requested family from the selected seat’s model list. The local probe and startup read that seat’s stored login through the existing launch grant. The probe omits the repository credential. An unproved seat or unread list uses the table’s preferred release. A complete list with no eligible release refuses. A new phase after an ended close is a fresh admission. Recovery, relaunch and controller succession use concrete selectors under D021, including the lane’s recorded model for same-model recovery. An exact pin wins. Before startup, orch records the attempted model and keeps it on failure. The overseer can relaunch with an exact pin.

**Why**: A seat can receive a new family release before kendex updates its table. Codex model discovery is unsupported because the model-list RPC and debug listing discard row origin. The same response can contain a bundled model after an inventory refresh fails. Copilot native children and Pi class children whose provider release is unlisted also have no discovery route. [Codex picker projection](https://github.com/openai/codex/blob/rust-v0.178.0/codex-rs/app-server/src/model_catalog.rs#L157-L184) [Codex debug projection](https://github.com/openai/codex/blob/rust-v0.178.0/codex-rs/models-manager/src/manager.rs#L220-L233)

**Rejected**: Selecting the preferred table release whenever an override is absent would keep classes on older models until kendex ships a table change. Retrying with another model after any failed start would act on an ambiguous failure.

**Revisit when**: Codex exposes account catalog provenance, Copilot exposes a model selection interface for native children, Pi lists the served release, or a harness identifies a model refusal before work starts.
