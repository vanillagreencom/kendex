use std::cell::Cell;
use std::io;

use agent_runtime::process::{CommandLine, Identity, Row};
use agent_runtime::reading::Reading;
use serde_json::json;

use super::read_with;

#[test]
fn incomplete_command_reads_report_the_outcome_and_hold_retention_unless_gone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let pid = std::process::id() + 1;
    // Jarvis's owner-ask refusal includes the inventory's reported causes.
    let cause = format!("watch-command-unreadable pid={pid}");
    let live = Reading::Live(Identity {
        pid,
        start: "ticks:47373".into(),
    });
    let command_error = io::Error::from_raw_os_error(13);
    let io_error = format!("{cause} command-line=io-error command-line-cause={command_error}");
    let cases = [
        (None, Reading::Gone, "complete", "proved", json!([])),
        (
            Some(CommandLine::Empty),
            live.clone(),
            "incomplete",
            "unproved",
            json!([format!(
                "{cause} command-line=empty identity=Live start=ticks:47373"
            )]),
        ),
        (
            Some(CommandLine::Unreadable(command_error)),
            live,
            "incomplete",
            "unproved",
            json!([format!("{io_error} identity=Live start=ticks:47373")]),
        ),
        (
            Some(CommandLine::Unreadable(io::Error::from_raw_os_error(2))),
            Reading::Gone,
            "complete",
            "proved",
            json!([]),
        ),
        (
            None,
            Reading::Unreadable {
                cause: "stat-unreadable",
            },
            "incomplete",
            "unproved",
            json!([format!(
                "{cause} command-line=missing-row identity=Unreadable identity-cause=stat-unreadable"
            )]),
        ),
    ];
    for (command, identity, inventory, retention, causes) in cases {
        let listed = Cell::new(false);
        let commands_read = Cell::new(false);
        let launch_read = Cell::new(false);
        let proof = read_with(
            &root,
            |words| {
                assert_eq!(words, ["orch-runtime", "watch", "run"]);
                launch_read.set(true);
                None
            },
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
                let mut rows: Vec<_> = command.into_iter().map(|command| (pid, command)).collect();
                rows.push((
                    pid + 1,
                    CommandLine::Arguments(vec![
                        "orch-runtime".into(),
                        "watch".into(),
                        "run".into(),
                    ]),
                ));
                Ok(rows)
            },
            |candidate| {
                assert!(commands_read.get());
                assert!(launch_read.get());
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
