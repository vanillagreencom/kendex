# KEN-5878 orch scratch integration

The scratch archive remains based on `3be29eb015c298ad76cac3b205651a40e0470e5b`. Both patches pass Git's applicability check against the archive index. The real checkout and its index remain unchanged.

- Orch patch SHA-256 `5eacdfbf2490491025c0c9e9acfcd380ad5264a798c612278569bbbbfe554e2b`. [Orch patch](gen173-journal-orch-ready.diff) [Changed paths](gen173-journal-orch-changed.txt)
- Updated agent-runtime patch SHA-256 `ac4ce935f6c34aa25a36c66c7dd0134b7579fa56a7eb7f2d2e693db65d91c879`. This incorporates the already proved backend and the two newly authorized read-only host boundaries in `host/mod.rs`. [Backend patch](gen173-journal-backend-with-reads.diff) [Previous backend proof](gen173-journal-backend-proof.md)

## Implemented paths

- A Herdr controller opener and its companion keep the named mailbox without resolving an ambient tmux socket. The job and reconciliation continue through the saved phase host. A watch starting beside a new or already recorded Herdr controller accepts the mailbox reach. Existing tmux lane launches and watches retain their socket requirements.
- The exact Herdr controller reader checks core, local address, guarded label and foreground around one screen capture. The normal watch health, wall, and successor path consumes that screen alongside the existing tmux callback. Unread proof supplies neither a replacement screen nor proof of retirement. The watcher and successor cases use the existing typed expected target in the journal request.
- A provider resume row on Herdr now includes the existing immutable wake binding, generation, and native lookup. The same ledger handles mail, follow, and provider resume, using the versioned agent-runtime deliver command to act. An overseer receipt does not create a lane socket requirement.
- An inherited managed address routes its initial SessionStart row before publication. A bound managed hook can use the existing controller turn-end path only when the published native session and the saved kernel foreground's ancestry agree. The hook never needs access to the core socket. Without that ancestry proof, the address routes preliminary rows only. The fixtures cover the same inherited address presented by an unrelated process and stale/repeated provider resume rows.

## Remaining compile dependencies

The scratch all-target check reports diagnostics in exactly these six held consumers. No hold was edited here, apart from the explicitly authorized scratch-only dispatcher hunk described below.

- `skills/orch/runtime/src/effects/close.rs` at 1551 still projects the flat launch pane.
- `skills/orch/runtime/src/effects/launch.rs` at 829–835, 1125, 2041–2044, 2597, 2675–2678 and 2815 still constructs or projects the old opening or published fields. Its existing opening reconciliation must also handle the new guarded Herdr phase without dropping its obligations.
- `skills/orch/runtime/src/effects/lane_operation.rs` at 1870–1873 still constructs an old launch fixture.
- `skills/orch/runtime/src/ops/lane.rs` at 2194 and 4691–4706 still projects the old launch pane and constructs the old opened fixture.
- `skills/orch/runtime/src/state.rs` at 977 and 1804–1811 still reads a flat launch and in-flight controller. Keep its existing tmux call contract and add the actual saved Herdr relation.
- `skills/orch/runtime/src/watch/hosted.rs` at 3410–3424 still projects flat launch and opened keys while validating the hosted mailbox root.

The compiler cannot reach the orch binaries or integration targets while these library errors remain. The new managed row and stale provider resume fixtures are source drafts awaiting that build. The held `skills/orch/tests/rust/watch_observe.rs` remains unchanged. The watcher retains its existing Pass and Readers interfaces. [Initial diagnostics](gen173-journal-orch-01-baseline.log) [Current diagnostics](gen173-journal-orch-final-check.json)

Both scratch package formatting checks passed. After the new read-only host methods, agent-runtime also passed all-target Clippy, its 325 library tests, and the live mixed hand-over fixture. [Backend check](gen173-journal-orch-04-backend-check.log)

## Integration sequence

1. Port the backend patch with the orchard consumer work after all shared paths are released. Re-read the newly landed ownership and phase call sites before replay.
2. Replay the scratch `skills/orch/runtime/src/main.rs` hunk on #7722's merged dispatcher. It defers the socket requirement until the watch knows its record and selected host. Preserve the named mailbox check.
3. Convert the six listed consumers and replay every paired source/render change together. Run orch formatting, compilation and all-target Clippy, then the controller, wake, and watcher test targets against the integrated tree. Use the original controller and wake owners throughout.
4. Required merge-group CI and macOS execution remain open. The scratch package runs supply no branch validation verdict.
