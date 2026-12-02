# The thing kendex writes is the thing it reads

Read before changing project resolution, the worktree guard or in-place packages.

## The approach

Resolve the project independently of the caller's checkout. A linked worktree can resolve a project above it, so the write guard must compare both locations. An in-place package keeps its source tree under the person's control. Kendex owns its harness links, its project-instructions block and its record.

## Why

A lane can write to the wrong checkout if project resolution alone grants permission. Treating the in-place source as a render can turn a person's edit into a conflict or allow kendex to take over their files.

## Rules

- Do resolve the project a bare verb writes from the working directory through `project_root_from` in `crates/core/src/discover.rs`. A marker inside a worktree makes that folder a project without requiring a manifest.
- Do guard the project-writing commands selected by [`writing_scopes`](../../crates/cli/src/commands/lane_refresh.rs). Compare the actual caller with its resolved write destination before bootstrap can write. Global scope, reads and previews pass. The capability query must also remain free of bootstrap writes.
- Do refuse a project-scope `refresh`, `apply`, `updates --apply` or `update-pi` from a marked lane worktree unless the caller passes `--lane-refresh`; `crates/core/src/lane.rs` reads the marker the orch skill's `lane-marker` writes. The CLI also checks the `KENDEX_LANE_ORIGIN` launch root that the orch runtime's lane launch exports inside local and hosted lane shells, so changing directory into main does not hide the invoking lane.
- Do decide once whether a tree is the source, where the artifact is built in `crates/core/src/engine/desired_skill.rs`; a copy delivered elsewhere from an in-place declaration is a render like any other.
- Do take `--project-path PATH` as the explicit project target for the verbs that accept it. A linked caller needs `--lane-refresh` to write another checkout with `refresh`, `apply`, `updates --apply` or `update-pi`; that flag overrides both the marked-lane and cross-checkout checks. Other guarded project-writing verbs require a caller in the destination checkout.
- Never let a record own an in-place source tree: no edit hold, take-over or removal reaches it, and `refresh`, `check` and `verify` compare the links, the block and the entry point alone.

## The canonical example

Use [`lane_refresh.rs`](../../crates/cli/src/commands/lane_refresh.rs) when adding a project-writing verb. Resolve the destination through the owner dispatch uses. The [CLI guard suite](../../crates/cli/tests/lane_refresh.rs) checks that a refusal leaves the project and first-run records untouched.

## Revisit when

A lane starts through a route that does not preserve its launch root.

## Not governed

What a lane may write in its worktree beyond kendex's own verbs: the orch skill. How a render is compared with its source: [engine.md § The generated-file inventory](engine.md#the-generated-file-inventory).
