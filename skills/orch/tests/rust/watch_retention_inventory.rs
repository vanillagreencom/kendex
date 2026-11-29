use std::cell::Cell;

use agent_runtime::process::{Identity, Row};
use agent_runtime::reading::Reading;
use serde_json::json;

use super::read_with;

#[test]
fn only_gone_runtime_pids_with_missing_arguments_leave_the_inventory_complete() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let pid = std::process::id() + 1;
    let cause = format!("watch-command-unreadable pid={pid}");
    let cases = [
        (Reading::Gone, "complete", "proved", json!([])),
        (
            Reading::Live(Identity {
                pid,
                start: "test-start".into(),
            }),
            "incomplete",
            "unproved",
            json!([cause]),
        ),
        (
            Reading::Unreadable { cause: "stat-io" },
            "incomplete",
            "unproved",
            json!([cause]),
        ),
    ];
    for (identity, inventory, retention, causes) in cases {
        let listed = Cell::new(false);
        let commands_read = Cell::new(false);
        let proof = read_with(
            &root,
            |_| panic!("no command line to parse"),
            || {
                listed.set(true);
                Ok(vec![Row {
                    pid,
                    ppid: 1,
                    pgrp: pid,
                    name: "orch-runtime".into(),
                }])
            },
            || {
                assert!(listed.get());
                commands_read.set(true);
                Ok(Vec::new())
            },
            |candidate| {
                assert!(commands_read.get());
                assert_eq!(candidate, pid);
                identity.clone()
            },
        );
        let reply = serde_json::to_value(proof).unwrap();
        assert_eq!(reply["inventory"], inventory, "{identity:?}: {reply}");
        assert_eq!(reply["retention"], retention, "{identity:?}: {reply}");
        assert_eq!(reply["causes"], causes, "{identity:?}: {reply}");
    }
}
