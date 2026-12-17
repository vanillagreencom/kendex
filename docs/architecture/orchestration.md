# Orchestration, execution and mail have separate owners

Read before changing what orch, agent-runtime or mailbox does for another, or adding a call between them: a launch, a stop, a delivery into a session, a write to an item or fleet record, a mail send, read or cursor move.

## The approach

Three packages run agent work on a repository. Each owns one kind of state.

- orch owns the work. It decides how item and fleet records change, including whether to admit, launch, wake, hold or close a lane.
- agent-runtime owns session identity and host actions. It builds and confines the harness command and starts, delivers to and stops sessions by identity. Its [stop policy](../../skills/agent-runtime/runtime/src/stop.rs) classifies a stop and maps it to an action. Orch and Jarvis supply the caller's account and routing context.
- mailbox owns the messages. [`lane-mail`](../../skills/mailbox/scripts/lane-mail) writes every box, judges every delivery key and moves every read cursor.

Keep the dependency direction in the package declarations. Orch requires agent-runtime and mailbox. Agent-runtime's crate depends on neither orch nor mailbox. Mailbox can run alone and invokes the other packages' programs only on paths that need them.

## Why

Each owner keeps a truth the others act on. orch's records say what is open, owned and finished, so an overseer or the scheduler never acts on a guess. agent-runtime's recorded identities say which processes a stop may signal. A stop by process name or by a pid alone can signal a process the session does not own. mailbox's cursor says what a reader has seen. A cursor moved before the answer that carries the lines is written loses those lines.

One owner per truth also keeps each package usable alone. A caller with no repository workflow uses agent-runtime: `second-opinion` picks an account through `agent-runtime accounts pick`. Owner questions and notices work with mailbox installed alone, because mailbox writes no orch state.

## Rules

- Do decide in an orch transition and act in an effect. A transition under `ops/` persists the intent beside the record change it judges, and never runs the effect. The effect records what it observed. One intent per target may be open, and a repeated request reconciles it. A crash between the decision and the act leaves an intent to re-observe, never a second effect.
- Do record before an act that cannot be taken back: the launch phase before the window opens and before each wait, the wake's mark before it types, the owed directive before a session send.
- Do check account standing before class inventory or hosted account provisioning, and judge room for the resolved model before the start. Local inventory uses the prepared harness credential and the launch confinement with the repository-token grant omitted. Write the resolved class model to the intent when the launch is ready to open its pane or ask the host to start the harness. Keep the attempted ID through pending and failed outcomes and publish it as the model on confirmation. A failed start keeps its own cause. The overseer can name a specific model on a new launch. [D042](../decisions/D042-launch-class-discovery.md)
- Do reach the host from orch only through agent-runtime's operation handle, `agent_runtime::effects::Operation`. `skills/orch/runtime/src/effects/lane_operation.rs::fn open` opens it. `skills/orch/runtime/clippy.toml` lists agent-runtime's tmux, process, session, trust, job and record primitives and `std::process::Command` as disallowed methods. The `skill-tests` workflow runs `cargo clippy --all-targets -- -D warnings` on each package runtime. It refuses an ordinary call of a listed method outside the functions that carry a reviewed allowance. A new acting function in agent-runtime joins that list in the same change.
- Do let orch choose the launch parameters. Let agent-runtime build the command. orch picks the harness, account, model and brief. `skills/orch/runtime/src/effects/grants.rs` derives what the harness may write, including which seat entries the wrapper shares. Never put a harness flag on a command line, read a harness's session files or compose a stop outside agent-runtime. `skills/agent-runtime/runtime/src/launch.rs::pub fn build` is the one command builder. It wraps the command in the confinement `confine.rs` derives from those grants.
- Do change an item record or a lane only in an orch transition. agent-runtime's journal writes an intent's frame and no member that frame does not own. The arm orch passes, `skills/orch/runtime/src/ops/mod.rs::fn engine_outcome_arm`, moves the lane an outcome moves.
- Do reach mail only by running `lane-mail`. Orch uses `skills/orch/runtime/src/mailbox.rs::pub struct Mailbox`. Use the [agent-runtime notice route](../../skills/agent-runtime/runtime/src/effects/job.rs) for controller notices. Jarvis controller failures go to its own inbox as data, keyed to the intent on replay. Kendex overseers keep the owner notice route. Decode a refusal as a refusal, never as an empty mailbox. Never write a box line or move a cursor from either runtime. Orch's mail duty reads a cursor file where `lane-mail` keeps it, and never moves it.
- Never let mailbox write orch state. `skills/orch/runtime/src/send.rs` records a send orch must record as owed before `lane-mail` runs, and stamps it from the receipt the program prints. `skills/mailbox/tests/alone.sh` runs the mailbox with no orch installed.

Review holds each rule that names no list, workflow or test.

## The canonical example

For a validation end notice to a lane without a session channel, use the [keyed mailbox directive in `send_notice`](../../skills/orch/runtime/src/send.rs). Orch records what it owes and mailbox deduplicates delivery. Agent-runtime wakes the idle pane with an instruction to read its mailbox. The [turn-end hook](../../skills/orch/runtime/src/turnend/mod.rs) acknowledges the lines after it writes and flushes the output carrying them. Failed output and [Copilot prompts](../../skills/orch/runtime/src/turnend/mail.rs) leave the lines unread. A caller that delivers context itself receives the acknowledgement command to run after delivery. For the checkout's overseer mailbox, the hook and that command both run `lane-mail inbox --ack` under the fleet record's lock, `<fleet>.lock`, and only while the record still binds the session with no transfer open, so a note that lands during a hand-over stays unread for the successor. `lane-mail` never takes that lock.

For a lane with a session channel, use the keyed session send in the same sender. Reconcile repeated requests against its send record.

## Revisit when

A second caller needs to move an item record or a lane without orch, or a harness carries messages natively, so that a delivery can no longer point at `lane-mail`.

## Not governed

What a turn end answers and when the watch wakes a lane: orch's own decisions, held by its tests under `skills/orch/tests/rust/`. The runtime's stack, storage and tests: [skills/orch/DEVELOPMENT.md](../../skills/orch/DEVELOPMENT.md).
