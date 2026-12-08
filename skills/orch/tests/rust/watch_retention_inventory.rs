use std::cell::Cell;
use std::io;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use agent_runtime::clock::{Clock, SystemClock};
use agent_runtime::process::{CommandLine, Identity, Row};
use agent_runtime::reading::Reading;
use serde_json::{Value, json};

use super::{EXIT_BOUND, read_with};

/// A clock whose sleep passes at once, keeping the time slept.
struct Stepped {
    start: Instant,
    slept: Mutex<Duration>,
}

impl Clock for Stepped {
    fn now(&self) -> Instant {
        self.start + *self.slept.lock().unwrap()
    }

    fn wall(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH
    }

    fn sleep(&self, d: Duration) {
        *self.slept.lock().unwrap() += d;
    }
}

struct Case {
    name: &'static str,
    /// The candidate's command-line reading in the n-th snapshot, `None` for
    /// no row.
    command: Box<dyn Fn(usize) -> Option<CommandLine>>,
    /// The candidate's identity read after the n-th snapshot.
    identity: Box<dyn Fn(usize) -> Reading<Identity>>,
    causes: Value,
    /// Watch-run command lines given to the launch parser.
    launches: usize,
    /// Whether the inventory waited out the reread bound.
    waits: bool,
}

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "the stepped clock starts at the system clock's instant"
)]
fn a_candidate_without_a_command_line_holds_retention_only_while_it_stays_live() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let pid = std::process::id() + 1;
    let watch = pid + 1;
    let live = move || {
        Reading::Live(Identity {
            pid,
            start: "ticks:47373".into(),
        })
    };
    // Jarvis's owner-ask refusal includes the inventory's reported causes.
    let cause = format!("watch-command-unreadable pid={pid}");
    let command_error = io::Error::from_raw_os_error(13);
    let io_error = format!("{cause} command-line=io-error command-line-cause={command_error}");
    let cases = [
        Case {
            name: "exited before the recheck",
            command: Box::new(|_| None),
            identity: Box::new(|_| Reading::Gone),
            causes: json!([]),
            launches: 1,
            waits: false,
        },
        Case {
            name: "exits while its command line is reread",
            command: Box::new(|_| Some(CommandLine::Empty)),
            identity: Box::new(move |n| if n < 2 { live() } else { Reading::Gone }),
            causes: json!([]),
            launches: 1,
            waits: false,
        },
        Case {
            name: "stays live with an empty command line",
            command: Box::new(|_| Some(CommandLine::Empty)),
            identity: Box::new(move |_| live()),
            causes: json!([format!(
                "{cause} command-line=empty identity=Live start=ticks:47373"
            )]),
            launches: 1,
            waits: true,
        },
        Case {
            name: "stays live with an unreadable command line",
            command: Box::new(|_| Some(CommandLine::Unreadable(io::Error::from_raw_os_error(13)))),
            identity: Box::new(move |_| live()),
            causes: json!([format!("{io_error} identity=Live start=ticks:47373")]),
            launches: 1,
            waits: true,
        },
        Case {
            name: "unreadable command line of a gone process",
            command: Box::new(|_| Some(CommandLine::Unreadable(io::Error::from_raw_os_error(2)))),
            identity: Box::new(|_| Reading::Gone),
            causes: json!([]),
            launches: 1,
            waits: false,
        },
        Case {
            name: "unreadable identity",
            command: Box::new(|_| None),
            identity: Box::new(|_| Reading::Unreadable {
                cause: "stat-unreadable",
            }),
            causes: json!([format!(
                "{cause} command-line=missing-row identity=Unreadable identity-cause=stat-unreadable"
            )]),
            launches: 1,
            waits: false,
        },
        Case {
            name: "reread shows a watch run",
            command: Box::new(|n| {
                Some(match n {
                    0 => CommandLine::Empty,
                    _ => CommandLine::Arguments(words(&["orch-runtime", "watch", "run"])),
                })
            }),
            identity: Box::new(move |_| live()),
            causes: json!([]),
            launches: 2,
            waits: false,
        },
        Case {
            name: "reread shows another program",
            command: Box::new(|n| {
                Some(match n {
                    0 => CommandLine::Empty,
                    _ => CommandLine::Arguments(words(&["/usr/bin/id", "-u"])),
                })
            }),
            identity: Box::new(move |_| live()),
            causes: json!([]),
            launches: 1,
            waits: false,
        },
    ];
    for case in cases {
        let name = case.name;
        let listed = Cell::new(false);
        let snapshots = Cell::new(0);
        let launches = Cell::new(0);
        let clock = Stepped {
            start: SystemClock.now(),
            slept: Mutex::new(Duration::ZERO),
        };
        let runtime = |pid| Row {
            pid,
            ppid: 1,
            pgrp: pid,
            name: "orch-runtime".into(),
        };
        let proof = read_with(
            &root,
            |words| {
                assert_eq!(words, ["orch-runtime", "watch", "run"]);
                launches.set(launches.get() + 1);
                None
            },
            || {
                listed.set(true);
                Ok(vec![runtime(pid), runtime(watch)])
            },
            || {
                assert!(listed.get());
                let n = snapshots.get();
                snapshots.set(n + 1);
                let mut rows: Vec<_> = (case.command)(n)
                    .into_iter()
                    .map(|line| (pid, line))
                    .collect();
                rows.push((
                    watch,
                    CommandLine::Arguments(words(&["orch-runtime", "watch", "run"])),
                ));
                Ok(rows)
            },
            |candidate| {
                // Readable launches are inspected before any candidate is rechecked.
                assert!(launches.get() > 0);
                assert_eq!(candidate, pid);
                (case.identity)(snapshots.get() - 1)
            },
            &clock,
        );
        let reply = serde_json::to_value(proof).unwrap();
        let (inventory, retention) = match case.causes.as_array().unwrap().is_empty() {
            true => ("complete", "proved"),
            false => ("incomplete", "unproved"),
        };
        assert_eq!(reply["causes"], case.causes, "{name}: {reply}");
        assert_eq!(reply["inventory"], inventory, "{name}: {reply}");
        assert_eq!(reply["retention"], retention, "{name}: {reply}");
        assert_eq!(launches.get(), case.launches, "{name}");
        let waited = *clock.slept.lock().unwrap() >= EXIT_BOUND;
        assert_eq!(waited, case.waits, "{name}");
    }
}

/// A listed watch whose mailbox folder no longer reads holds retention only
/// while its process still stands: an exited watch is passed over.
#[test]
fn a_watch_whose_mailbox_is_gone_holds_retention_only_while_it_stays_live() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let removed = root.join("removed");
    let watch = std::process::id() + 1;
    let missing = io::Error::from_raw_os_error(2);
    let cause = format!("watch-mailbox-unreadable cause={missing}");
    let rows: [(&str, Reading<Identity>, Value); 3] = [
        ("exited", Reading::Gone, json!([])),
        (
            "live",
            Reading::Live(Identity {
                pid: watch,
                start: "ticks:47381".into(),
            }),
            json!([format!("{cause} pid={watch}")]),
        ),
        (
            "unreadable identity",
            Reading::Unreadable {
                cause: "stat-unreadable",
            },
            json!([format!("{cause} pid={watch}")]),
        ),
    ];
    for (name, identity, causes) in rows {
        let proof = read_with(
            &root,
            |_| {
                Some(super::Launch {
                    mail_root: Some(removed.clone()),
                    ..super::Launch::default()
                })
            },
            || {
                Ok(vec![Row {
                    pid: watch,
                    ppid: 1,
                    pgrp: watch,
                    name: "orch-runtime".into(),
                }])
            },
            || {
                Ok(vec![(
                    watch,
                    CommandLine::Arguments(words(&["orch-runtime", "watch", "run"])),
                )])
            },
            |pid| {
                assert_eq!(pid, watch, "{name}");
                identity.clone()
            },
            &SystemClock,
        );
        let reply = serde_json::to_value(proof).unwrap();
        let held = !causes.as_array().unwrap().is_empty();
        assert_eq!(reply["causes"], causes, "{name}: {reply}");
        assert_eq!(
            reply["watches"].as_array().unwrap().len(),
            usize::from(held),
            "{name}: {reply}"
        );
        let inventory = if held { "incomplete" } else { "complete" };
        assert_eq!(reply["inventory"], inventory, "{name}: {reply}");
    }
}
