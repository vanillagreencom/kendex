# D042: Resolve launch classes from the launching account's model list

[← Decision Index](INDEX.md)

**Date**: 2026-12-17

**Status**: Active

**Research**: Jarvis answer 1797475016 recorded in [KEN-5278](https://linear.app/vanillagreen/issue/KEN-5278) and the [launch outcomes](https://linear.app/vanillagreen/issue/KEN-5278/model-classes-follow-each-familys-newest-served-release-with-no-table#comment-c7ef6c24).

**Supersedes**: [D021](D021-runtime-model-classes.md) in part, for the order of explicit Codex and Copilot CLI launch class selection.

**Decision**: Core remains the single owner of model classes. In managed Codex and Copilot CLI launches, an exact model pin takes precedence and an explicit class uses its compatible project `model-classes` override first. A confirmed denial of the pinned or overridden model refuses the launch. Otherwise, with no override, core selects the newest eligible release of the requested family from the harness list read under the actual launching account on the launch host. Core uses the table's preferred release only when that list cannot be read. A complete list with no eligible release refuses the class. The launcher records the model it attempts before starting and keeps it on failure. The overseer can manually relaunch with the table release or an exact pin. The launcher performs no automatic retry.

**Why**: The launching account's list lets a class follow new releases in its family without a kendex release or a settings change. A list from another account can give different models. The table supplies a selector when the list is unavailable, so that missing evidence alone does not block a first launch. The current start check reports failure without distinguishing a refusal of a listed model from other startup failures.

**Rejected**: Selecting the preferred table release whenever an override is absent would keep classes on older models until kendex ships a table change. Retrying with another model after any failed start would act on an ambiguous failure.

**Revisit when**: A harness reports a distinct model refusal before work starts.
