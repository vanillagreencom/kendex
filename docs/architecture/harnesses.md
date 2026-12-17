# One capability table

Read before changing an adapter, the capability table, rendering, hook delivery or the Pi carrier.

## The approach

An adapter owns one harness's paths and rendering. Core and the UI use one [capability table](../../crates/core/src/harness/caps.rs) to decide what kendex may do on each harness. The [hook delivery judge](../../crates/core/src/hook/delivery.rs) uses the table and maps from the shared [hook vocabulary](../../crates/core/src/hook.rs).

## Why

Harnesses differ in where files go, which hooks they enforce and which names they accept. One table keeps the renderer, validator and UI in agreement. A false claim of support can leave a person relying on a hook their harness does not enforce.

## Rules

- Do read the table; never carry a capability literal in a renderer, validator or page. `crates/core/src/harness/mod.rs` holds the table to what each adapter observes.
- Do use the same hook reach judge for declared support and delivery to an installation. The supported-tools row describes the package declaration. The preview, report and harness card label an advisory delivery. A managed hook may still be advisory. Scope a hook to an agent through native registration in that agent's file, as Claude Code does, or through a registry that identifies the invoking agent from the vendor payload at runtime. The [hook delivery judge](../../crates/core/src/hook/delivery.rs) owns that choice.
- Do read every rendering back through the target harness's own loader rules inside plan preview, and refuse it there with the fix, for that harness alone.
- Do capture an edited agent as a fork from its published file at the installed commit, with the catalog's tables and the person's own overrides (`crates/core/src/engine/fork/agent.rs::capture_agent`); a capture that would lose a restriction the edited file holds, a tool it keeps from the agent or a hook gate on tool use, is refused (`crates/core/src/engine/fork/stated.rs::dropped`). Ordinary rendering reads the selected source revision. The [agent table](../../crates/core/tests/edits_and_forks/agent_tables.rs) and [agent settings](../../crates/core/tests/edits_and_forks/agent_settings.rs) tests check that boundary.
- Do flag a registered project the scan cannot read as a folder, with why; never drop it or read it as empty. `crates/core/src/scan/mod.rs::missing_why` is the one judge every surface asks.
- Do list every project path an adapter reads, with its role, in `project_paths` in `crates/core/src/harness/mod.rs`, and open each settings file through one of those paths. The test there holds every settings reader it names to the list; a reader it does not name is not caught.
- Do claim only the adapter's own namespace: a file belongs to the tool whose namespace it sits in, and a cross-read, such as Copilot reading Claude Code's skills, is an input to effective state, never a second installation.
- Do render skills as per-harness variants deduplicated by content hash; harnesses reading one physical directory form a surface group with one variant validated against every member's loader. The shared tree is `.agents/skills` under the scope's own root, and a harness that reads neither it nor its own directory gets a link onto it.
- Do resolve model classes through `crates/core/src/harness/models.rs` alone, per [D021](../decisions/D021-runtime-model-classes.md) and [D042](../decisions/D042-launch-class-discovery.md). For implicit runtime classes, unknown access or capacity keeps the harness's native default. Managed Codex and Copilot launches pass exact pins to the harness. An explicit class uses a compatible project override first, then the newest eligible release of the requested GPT family in the prepared account's supported inventory. Codex discovery uses the native OpenAI route and treats an unverified gateway list as unread. An unread list uses the table release. A complete list without an eligible family member refuses the class. For named accounts, the account judge verifies standing before inventory and checks room for the selected ID before launch. [Launch outcomes](https://linear.app/vanillagreen/issue/KEN-5278/model-classes-follow-each-familys-newest-served-release-with-no-table#comment-c7ef6c24)
- Do use Claude's native family aliases. An unbound Copilot agent inherits the session model. A consumer binding puts the chosen model in the native agent file, which Copilot gives precedence over the launch model. [D008](../decisions/D008-copilot-agent-model.md)
- Never shim a capability a harness lacks natively; mark it unsupported. Where a vendor stores one kind as another, such as a Codex command stored as a skill, the table names the stored kind and the lock records what was written.
- Never fetch the drift-relaying hook from a catalog: it ships in the binary, per `crates/core/src/drift/hook.rs`, and is still a declared, user-approved install per scope, rendered and removed like any other hook.
- Never let a Pi extension enter a scope through `add`; it rides the `pi-hooks` carrier, and `crates/core/src/pi_ext/state.rs` is the one comparison of a Pi package's state.
- Never read content a tool ships with itself as the person's: `crates/core/src/vendor.rs` reads ownership off the plugin registry a plugin names, and vendor-owned content is scored by nothing and asked about nowhere.
- Do send a Copilot hook refusal to the model through the registered command, per [D011](../decisions/D011-copilot-refusal-answer.md).

## The canonical example

Use [the Cursor adapter](../../crates/core/src/harness/cursor.rs) as the example for a new harness. It declares the harness layout and leaves capability decisions to the table.

## Revisit when

A harness gains a capability the table's closed vocabulary cannot express, or two harnesses stop sharing the hook-event vocabulary so that one mapping no longer serves both.

## Not governed

The [adapter references](../adapters/README.md) own each harness's layout and formats. The [authoring reference](../authoring/README.md) owns what a package may declare.
