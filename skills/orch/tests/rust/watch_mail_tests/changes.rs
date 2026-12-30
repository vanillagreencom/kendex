use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use agent_runtime::clock::Clock;
use orch_runtime::watch::baseline::{Cadences, Row};
use orch_runtime::watch::{self, EventLog, Produced, wake};

use super::{
    Baseline, Change, Duty, Event, FakeClock, ITEM, MailDuty, Tick, Value, World, directive, hold,
    isolated_row, json, notice, secs, world_of, write_executable,
};

const B: &str = "KEN-2";
const FOREIGN: &str = "FLT-1";
const CAPS: &str = "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\tpane=verb";

/// Where a row's isolated child names the cuts it left unjudged. The parent
/// prints them, since it shows a child's own output only when the row fails.
static SKIPPED: OnceLock<PathBuf> = OnceLock::new();

/// [`isolated_row`], with the child's unjudged cuts in this run's output.
fn timed_row(name: &str) -> bool {
    let notes = |pid: u32| {
        Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("{}.{pid}.skipped", name.replace("::", "-")))
    };
    let own = notes(std::process::id());
    let read = || match fs::read(&own) {
        Ok(text) => {
            fs::remove_file(&own).unwrap();
            text
        }
        Err(e) => {
            assert_eq!(e.kind(), ErrorKind::NotFound, "{}", own.display());
            Vec::new()
        }
    };
    // An earlier process of the same number can have left one.
    read();
    if isolated_row(name) {
        SKIPPED
            .set(notes(std::os::unix::process::parent_id()))
            .unwrap();
        return true;
    }
    std::io::stderr().write_all(&read()).unwrap();
    false
}

/// Say that `cut` went unjudged because its report was late.
fn skip(cut: &str) {
    let mut notes = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(SKIPPED.get().unwrap())
        .unwrap();
    writeln!(notes, "check-skipped cause=late-report cut={cut}").unwrap();
}

#[derive(Debug, Clone, Copy)]
enum Sequence {
    Dropped,
    Repeated,
    Reordered,
    SilentEnd,
    RestartBeforeRecord,
    WorkerExitAndRestart,
    FailedRead,
    TwoWorkers,
    MailDuringDisconnect,
    Reconnect,
    LostConnection,
    AfterCleanCut,
    IdleDuringQuietMail,
    NamedAgain,
    ForeignName,
    NamedWorkersOnly,
}

impl Sequence {
    fn name(self) -> &'static str {
        match self {
            Self::Dropped => "dropped report",
            Self::Repeated => "repeated report",
            Self::Reordered => "reordered report",
            Self::SilentEnd => "silent end of the source",
            Self::RestartBeforeRecord => "restart between read and record",
            Self::WorkerExitAndRestart => "worker exit and restart",
            Self::FailedRead => "failed read beside another worker's success",
            Self::TwoWorkers => "mail to two workers at the same time",
            Self::MailDuringDisconnect => "mail during a disconnect",
            Self::Reconnect => "reconnect",
            Self::LostConnection => "lost connection",
            Self::AfterCleanCut => "mail after a clean cut",
            Self::IdleDuringQuietMail => "a worker becomes idle while mail stays unread",
            Self::NamedAgain => "a tmux worker named again at the same position",
            Self::ForeignName => "a foreign repository's worker",
            Self::NamedWorkersOnly => "only workers without counted heartbeats",
        }
    }
}

struct Comparison {
    world: World,
    clock: FakeClock,
    mail: MailDuty,
    wake: watch::Body<'static>,
    provider: Value,
    started: bool,
    /// Whether the last prefetch left the watch time to take its report,
    /// judged by when the provider ended. Past one of the real-time limits
    /// the watch puts on the calls (`watch/hosted.rs`) it may rightly read
    /// every mailbox at that cut, so a row judges which mailboxes the report
    /// spared only where this holds. The decisions are the same on either
    /// path and are judged always.
    on_time: bool,
}

impl Comparison {
    fn new(advertise: bool, items: &[&str]) -> Self {
        let client = hold();
        let mut world = world_of(&client, 20, items);
        world.settings.lane_mail_cli = world.script(
            "count-mail",
            &format!(
                "#!/bin/sh\nif [ -n \"${{LANE_HOST_READ_DIR:-}}\" ]; then printf 'read\\n' >> '{}'; fi\nexec '{}' \"$@\"\n",
                world.root.join("client.calls").display(),
                client.display(),
            ),
        );
        let provider = world.root.join("provider");
        write_executable(&provider, include_str!("provider.py"));
        let mut fleet: Value =
            serde_json::from_slice(&fs::read(&world.paths.state).unwrap()).unwrap();
        fleet["overseer"] = Value::Null;
        for (lane, item) in fleet["lanes"].as_array_mut().unwrap().iter_mut().zip(items) {
            lane["kind"] = json!("ssh");
            lane["host"] = json!(provider);
            lane["launch_attempt"] = json!(format!("launch-lane:{item}:a1"));
            fs::write(
                world.box_file(item, "session-rows.jsonl"),
                "{\"event\":\"Stop\"}\n",
            )
            .unwrap();
        }
        fs::write(&world.paths.state, serde_json::to_vec(&fleet).unwrap()).unwrap();
        Baseline {
            cadences: Some(Cadences {
                mail_secs: 20,
                interval_secs: 240,
                max_loops: 25,
            }),
            ..Baseline::default()
        }
        .store(&world.paths.baseline)
        .unwrap();
        Self {
            mail: world.duty(),
            wake: wake::body(&world.paths.state, &world.settings),
            world,
            clock: FakeClock::new(),
            provider: json!({"capabilities": CAPS, "advertise": advertise, "working": false}),
            started: false,
            on_time: true,
        }
    }

    fn report(&mut self, position: &str, complete: bool, items: &[&str]) {
        self.provider["report"] = json!({
            "position": position,
            "complete": complete,
            "as_of": self.clock.wall_secs(),
            "items": items,
        });
    }

    fn notice(&self, item: &str, id: &str) {
        self.world
            .plant(item, "to-overseer.jsonl", &notice(id, item, id));
    }

    fn directive(&self, item: &str, id: &str) {
        self.world.plant(
            item,
            "to-lane.jsonl",
            &directive(id, "2026-01-29T15:20:00Z", id),
        );
    }

    fn running(&self, running: bool) {
        let mut fleet: Value =
            serde_json::from_slice(&fs::read(&self.world.paths.state).unwrap()).unwrap();
        fleet["lanes"][0]["status"] = json!(if running { "running" } else { "stopped" });
        if running {
            fleet["lanes"][0]["launch_attempt"] = json!("launch-lane:KEN-1:a2");
        }
        fs::write(&self.world.paths.state, serde_json::to_vec(&fleet).unwrap()).unwrap();
    }

    fn write_report(&self) {
        fs::write(
            self.world.root.join("provider.json"),
            serde_json::to_vec(&self.provider).unwrap(),
        )
        .unwrap();
    }

    fn snapshot_calls(&self) -> usize {
        fs::read_to_string(self.world.root.join("provider.calls"))
            .unwrap_or_default()
            .lines()
            .filter(|verb| *verb == "read-many")
            .count()
    }

    fn snapshot_files(&self) -> String {
        fs::read_to_string(self.world.root.join("provider.files")).unwrap_or_default()
    }

    fn turn(&mut self, baseline: &Baseline) -> Produced {
        self.mail
            .run(&Tick {
                duty: Duty::Mail,
                now: self.clock.now(),
                wall: self.clock.wall_secs(),
                baseline,
                clock: &self.clock,
            })
            .unwrap()
    }

    fn prefetch(&mut self) {
        self.write_report();
        let baseline = self.world.baseline();
        self.on_time = true;
        if self.started {
            let record = self.world.root.join("provider.ended");
            if let Err(e) = fs::remove_file(&record) {
                assert_eq!(e.kind(), ErrorKind::NotFound);
            }
            let (asked, wall) = (Instant::now(), SystemTime::now());
            self.turn(&baseline);
            let waited = asked.elapsed();
            self.on_time = match fs::read(&record) {
                Ok(record) => {
                    let record: Value = serde_json::from_slice(&record).unwrap();
                    assert_eq!(record["scripted"], json!(true), "the provider failed");
                    let wall = wall.duration_since(UNIX_EPOCH).unwrap().as_secs_f64();
                    // A provider that ended in the first half of the
                    // report's two-second limit left the watch as long again
                    // to read it.
                    waited < secs(2) || record["at"].as_f64().unwrap() - wall < 1.0
                }
                // The capability question before it has one second.
                Err(e) => {
                    assert_eq!(e.kind(), ErrorKind::NotFound);
                    waited < secs(1)
                }
            };
        }
        self.clock.pass(secs(1));
    }

    /// Save the position a late report carried, so the next cut starts from
    /// the position it starts from when the report is taken.
    fn save_late_position(&self) {
        if self.on_time {
            return;
        }
        let report = &self.provider["report"];
        let mut baseline = self.world.baseline();
        baseline.apply(Change::Set {
            kind: "mail-source".into(),
            identity: self.world.root.join("provider").display().to_string(),
            value: json!({
                "position": report["position"],
                "as_of": report["as_of"],
                "fallback": false,
            })
            .to_string(),
        });
        baseline.store(&self.world.paths.baseline).unwrap();
    }

    fn pass(&mut self, wake_before_commit: bool, lose_mail_commit: bool) -> Observation {
        self.write_report();
        let prior = self.world.baseline();
        let mail = self.turn(&prior);
        let mail_lines = lines(&mail);
        if !lose_mail_commit {
            self.commit(Duty::Mail, mail, prior.clone());
        }
        let recorded = self.world.baseline();
        let wake_inputs = if wake_before_commit {
            &prior
        } else {
            &recorded
        };
        let wake_snapshot = wake_inputs
            .rows
            .iter()
            .filter(|row| row.kind == wake::UNREAD_KIND)
            .cloned()
            .collect();
        let wake = (self.wake)(&Tick {
            duty: Duty::Wake,
            now: self.clock.now(),
            wall: self.clock.wall_secs(),
            baseline: wake_inputs,
            clock: &self.clock,
        })
        .unwrap();
        let wake_lines = lines(&wake);
        self.commit(Duty::Wake, wake, recorded);
        if lose_mail_commit {
            self.mail = self.world.duty();
            self.wake = wake::body(&self.world.paths.state, &self.world.settings);
        }
        self.started = !lose_mail_commit;
        let stored = self.world.baseline();
        let sent = fs::read_to_string(self.world.root.join("provider.sent")).unwrap_or_default();
        let mut marks: Value = fs::read(wake::record_path(&self.world.paths.state))
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
            .unwrap_or(Value::Null);
        if let Some(marks) = marks.get_mut("marks").and_then(Value::as_object_mut) {
            for mark in marks.values_mut() {
                mark["provider"]["host"] = json!("fake-provider");
            }
        }
        Observation {
            mail: mail_lines,
            wake: wake_lines,
            wake_snapshot,
            sent: sent
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect(),
            marks,
            stored: stored
                .rows
                .into_iter()
                .filter(|row| {
                    matches!(
                        row.kind.as_str(),
                        "lane-mail" | "directive" | wake::UNREAD_KIND
                    )
                })
                .collect(),
            deadlines: watch::status(&self.world.paths).unwrap().due,
        }
    }

    fn commit(&self, duty: Duty, produced: Produced, mut baseline: Baseline) {
        EventLog::open(&self.world.paths.log)
            .unwrap()
            .append(&produced.events)
            .unwrap();
        for change in produced.changes {
            baseline.apply(change);
        }
        baseline.apply(Change::Pass {
            duty,
            at: self.clock.wall_secs(),
        });
        baseline.store(&self.world.paths.baseline).unwrap();
    }
}

#[derive(Debug, PartialEq)]
struct Observation {
    mail: Vec<String>,
    wake: Vec<String>,
    wake_snapshot: Vec<Row>,
    sent: Vec<(String, String)>,
    marks: Value,
    stored: Vec<Row>,
    deadlines: BTreeMap<Duty, u64>,
}

fn lines(produced: &Produced) -> Vec<String> {
    produced
        .events
        .iter()
        .filter(|event| {
            // Provider transport diagnostics describe which path was used.
            // The comparison holds each decision that route leaves behind.
            matches!(
                event,
                Event::LaneNotice { .. }
                    | Event::DirectiveRead { .. }
                    | Event::DirectiveUnread { .. }
                    | Event::IdleUnread { .. }
                    | Event::WakeDelivered { .. }
                    | Event::WakeUnconfirmed { .. }
                    | Event::WakeLimit { .. }
                    | Event::Payload { .. }
            )
        })
        .map(Event::render)
        .collect()
}

/// The passes, the snapshot calls after each, and whether each one's report
/// came on time.
fn run(sequence: Sequence, advertise: bool) -> (Vec<Observation>, Vec<usize>, Vec<bool>) {
    let mut world = Comparison::new(advertise, &[ITEM, B]);
    world.report("a:0", true, &[]);
    world.pass(false, false);
    world.clock.pass(secs(19));
    world.report("a:0", true, &[]);
    if matches!(sequence, Sequence::LostConnection) {
        world.provider["report"]["as_of"] = json!(super::WALL + 5);
    }
    world.prefetch();
    let mut observed = vec![world.pass(false, false)];
    let mut snapshots = vec![world.snapshot_calls()];
    let mut on_time = vec![world.on_time];
    world.save_late_position();
    for pass in 1..=3 {
        world.clock.pass(secs(19));
        world.report("a:1", true, &[]);
        match (sequence, pass) {
            (Sequence::NamedAgain | Sequence::ForeignName | Sequence::NamedWorkersOnly, 1) => {
                world.notice(ITEM, "hello");
                let items: &[&str] = match sequence {
                    Sequence::NamedWorkersOnly => &[ITEM, B],
                    Sequence::ForeignName => &[ITEM, FOREIGN],
                    _ => &[ITEM],
                };
                world.report("a:1", true, items);
            }
            (Sequence::NamedAgain, 2 | 3) => {
                if pass == 2 {
                    world.notice(ITEM, "second");
                }
                world.report("a:1", true, &[ITEM]);
            }
            (Sequence::ForeignName, 2 | 3) => world.report("a:2", true, &[FOREIGN]),
            (Sequence::NamedWorkersOnly, 2 | 3) => {
                if pass == 2 {
                    world.notice(B, "other");
                }
                // With no counted heartbeat the freshly emitted report
                // uses its answer time, even when its position is unchanged.
                world.report("a:1", true, &[ITEM, B]);
            }
            (Sequence::Dropped, 1) => {
                world.notice(ITEM, "hello");
                world.provider["report"] = json!("dropped");
            }
            (Sequence::Dropped, 2) => world.report("a:1", true, &[ITEM]),
            (Sequence::Repeated | Sequence::Reordered, 2) => {
                world.notice(B, "second");
                if matches!(sequence, Sequence::Repeated) {
                    world.report("a:1", true, &[ITEM]);
                    world.provider["report"]["since"] = json!("a:0");
                } else {
                    world.report("a:0", true, &[]);
                }
            }
            (Sequence::Repeated | Sequence::Reordered, 3) => world.report("a:2", true, &[B]),
            (Sequence::SilentEnd, 1 | 2) => {
                if pass == 1 {
                    world.notice(ITEM, "hello");
                }
                world.provider["report"]["as_of"] = json!(world.clock.wall_secs() - 35);
            }
            (Sequence::WorkerExitAndRestart, 1) => {
                world.running(false);
                world.report("a:1", true, &[ITEM]);
            }
            (Sequence::WorkerExitAndRestart, 2) => {
                world.running(true);
                world.notice(ITEM, "hello");
            }
            (Sequence::FailedRead, 1) => {
                world.notice(ITEM, "hello");
                world.notice(B, "other");
                fs::write(world.world.box_file(ITEM, "to-lane.cursor"), "broken\n").unwrap();
                world.report("a:1", true, &[B, ITEM]);
            }
            (Sequence::FailedRead, 2) => {
                fs::remove_file(world.world.box_file(ITEM, "to-lane.cursor")).unwrap();
            }
            (Sequence::TwoWorkers, 1) => {
                for (item, id) in [(ITEM, "hello"), (B, "other")] {
                    world.notice(item, id);
                    world.directive(item, id);
                }
                world.report("a:1", true, &[B, ITEM]);
            }
            (Sequence::MailDuringDisconnect | Sequence::Reconnect, 1) => {
                world.notice(ITEM, "hello");
                world.report("a:1", false, &[]);
            }
            (Sequence::Reconnect, 2) => {
                world.notice(ITEM, "second");
                world.report("b:0", false, &[]);
            }
            (Sequence::Reconnect, 3) => world.report("b:0", true, &[]),
            (Sequence::LostConnection, 1 | 2) => {
                // The last heartbeat is 35 seconds old at the first cut
                // and 55 seconds old at the next ordinary cut.
                if pass == 2 {
                    world.notice(ITEM, "hello");
                }
                world.report("a:0", true, &[]);
                world.provider["report"]["as_of"] = json!(super::WALL + 5);
            }
            (Sequence::IdleDuringQuietMail, 1) => {
                world.notice(ITEM, "hello");
                world.world.plant(
                    ITEM,
                    "to-lane.jsonl",
                    &directive("hello", "2026-01-29T15:15:50Z", "hello"),
                );
                world.provider["working"] = json!(true);
                world.report("a:1", true, &[ITEM]);
            }
            (Sequence::IdleDuringQuietMail, 2) => world.provider["working"] = json!(false),
            (Sequence::AfterCleanCut, 2) => world.report("a:2", true, &[ITEM]),
            (Sequence::Repeated | Sequence::Reordered, 1) => {
                world.notice(ITEM, "hello");
                world.report("a:1", true, &[ITEM]);
            }
            (Sequence::RestartBeforeRecord, 1) => {
                world.notice(ITEM, "hello");
                world.directive(ITEM, "hello");
                world.report("a:1", true, &[ITEM]);
            }
            _ => {}
        }
        let before = matches!(sequence, Sequence::TwoWorkers) && pass == 1;
        let crash = matches!(sequence, Sequence::RestartBeforeRecord) && pass == 1;
        let expected_reads: Option<&[&str]> = match (sequence, pass) {
            (Sequence::NamedAgain, _) | (Sequence::ForeignName, 1) => Some(&[ITEM]),
            (Sequence::ForeignName, _) => Some(&[]),
            (Sequence::NamedWorkersOnly, _) => Some(&[ITEM, B]),
            _ => None,
        };
        let expected_reads = expected_reads.filter(|_| advertise);
        let before_files = expected_reads.map(|_| world.snapshot_files().len());
        world.prefetch();
        observed.push(world.pass(before, crash));
        snapshots.push(world.snapshot_calls());
        on_time.push(world.on_time);
        // The replayed report of the next cut is stale only against this
        // cut's position.
        if matches!(sequence, Sequence::Repeated | Sequence::Reordered) && pass == 1 {
            world.save_late_position();
        }
        if expected_reads.is_some() && !world.on_time {
            skip(&format!("{} at pass {pass}", sequence.name()));
        } else if let Some((expected, offset)) = expected_reads.zip(before_files) {
            let requests = world.snapshot_files();
            assert_eq!(
                requests[offset..].lines().collect::<BTreeSet<_>>(),
                expected.iter().copied().collect::<BTreeSet<_>>(),
                "{} at pass {pass}",
                sequence.name(),
            );
            let baseline = world.world.baseline();
            let host = world.world.root.join("provider");
            let source: Value =
                serde_json::from_str(baseline.get("mail-source", host.to_str().unwrap()).unwrap())
                    .unwrap();
            assert_eq!(
                source["fallback"],
                json!(false),
                "{} at pass {pass}",
                sequence.name()
            );
            assert_eq!(
                source["as_of"],
                world.provider["report"]["as_of"],
                "{} at pass {pass}",
                sequence.name()
            );
        }
        if matches!(sequence, Sequence::AfterCleanCut) && pass == 1 {
            world.notice(ITEM, "hello");
        }
    }
    (observed, snapshots, on_time)
}

#[test]
fn a_change_report_preserves_the_mail_and_wake_decisions_at_the_same_cut() {
    if !timed_row("changes::a_change_report_preserves_the_mail_and_wake_decisions_at_the_same_cut")
    {
        return;
    }
    for sequence in [
        Sequence::Dropped,
        Sequence::Repeated,
        Sequence::Reordered,
        Sequence::SilentEnd,
        Sequence::RestartBeforeRecord,
        Sequence::WorkerExitAndRestart,
        Sequence::FailedRead,
        Sequence::TwoWorkers,
        Sequence::MailDuringDisconnect,
        Sequence::Reconnect,
        Sequence::LostConnection,
        Sequence::AfterCleanCut,
        Sequence::IdleDuringQuietMail,
        Sequence::NamedAgain,
        Sequence::ForeignName,
        Sequence::NamedWorkersOnly,
    ] {
        let (full, ..) = run(sequence, false);
        let (reports, snapshots, on_time) = run(sequence, true);
        assert_eq!(full, reports, "{}", sequence.name());
        assert!(
            reports.iter().any(|pass| pass
                .mail
                .iter()
                .any(|line| line == "EVENT lane-notice KEN-1 hello")),
            "{} did not exercise mail",
            sequence.name()
        );
        if matches!(sequence, Sequence::TwoWorkers) {
            assert_eq!(reports[1].mail[0], "EVENT lane-notice KEN-1 hello");
            assert_eq!(reports[1].mail[2], "EVENT lane-notice KEN-2 other");
            assert!(reports[1].wake_snapshot.is_empty());
            assert!(reports[1].sent.is_empty());
            assert_eq!(
                reports[2]
                    .sent
                    .iter()
                    .map(|(item, _)| item.as_str())
                    .collect::<Vec<_>>(),
                [ITEM, B]
            );
        }
        if matches!(sequence, Sequence::Repeated | Sequence::Reordered) {
            assert!(reports[1].wake_snapshot.is_empty());
            assert!(
                reports[2]
                    .mail
                    .iter()
                    .any(|line| line == "EVENT lane-notice KEN-2 second")
            );
            assert_eq!(
                snapshots[2],
                snapshots[1] + 1,
                "{} fallback",
                sequence.name()
            );
        }
        if matches!(sequence, Sequence::IdleDuringQuietMail) {
            assert!(reports[1].sent.is_empty());
            assert_eq!(reports[2].sent.len(), 1);
            assert!(
                reports[2]
                    .mail
                    .iter()
                    .any(|line| line.starts_with("EVENT directive-unread KEN-1 hello "))
            );
        }
        if matches!(sequence, Sequence::LostConnection | Sequence::AfterCleanCut) {
            if on_time[1] {
                assert_eq!(snapshots[1], snapshots[0], "{} quiet cut", sequence.name());
            } else {
                skip(&format!("{} quiet cut", sequence.name()));
            }
            assert_eq!(
                snapshots[2],
                snapshots[1] + 1,
                "{} next cut",
                sequence.name()
            );
        }
        if matches!(sequence, Sequence::FailedRead | Sequence::AfterCleanCut) {
            assert!(
                !reports[1]
                    .mail
                    .iter()
                    .any(|line| line == "EVENT lane-notice KEN-1 hello")
            );
            assert!(
                reports[2]
                    .mail
                    .iter()
                    .any(|line| line == "EVENT lane-notice KEN-1 hello")
            );
            assert_eq!(
                reports[2].deadlines[&Duty::Mail] - reports[1].deadlines[&Duty::Mail],
                20
            );
        }
    }
}

#[test]
fn a_missing_report_is_recovered_on_the_fixed_full_read() {
    if !timed_row("changes::a_missing_report_is_recovered_on_the_fixed_full_read") {
        return;
    }
    let mut world = Comparison::new(true, &[ITEM]);
    world.report("a:0", true, &[]);
    world.pass(false, false);
    world.clock.pass(secs(19));
    world.report("a:0", true, &[]);
    world.prefetch();
    world.pass(false, false);
    world.save_late_position();
    world.notice(ITEM, "unreported");
    let mut notices = 0;
    for elapsed in (40..=320).step_by(20) {
        world.clock.pass(secs(19));
        world.report("a:0", true, &[]);
        world.prefetch();
        assert_eq!(world.clock.elapsed(), secs(elapsed));
        let snapshots = world.snapshot_calls();
        let pass = world.pass(false, false);
        let said = pass
            .mail
            .iter()
            .filter(|line| *line == "EVENT lane-notice KEN-1 unreported")
            .count();
        // The fixed full read needs no report. It says the notice unless a
        // late report's own read did.
        let fixed = elapsed == 300;
        if world.on_time || fixed {
            assert_eq!(
                said,
                usize::from(fixed && notices == 0),
                "notice at {elapsed}s"
            );
            assert_eq!(
                world.snapshot_calls() - snapshots,
                usize::from(fixed),
                "snapshots at {elapsed}s",
            );
        } else {
            skip(&format!("missing report at {elapsed}s"));
        }
        notices += said;
    }
    assert_eq!(notices, 1);
}

#[test]
fn a_provider_with_change_reports_still_answers_the_original_capability_reader() {
    if !isolated_row(
        "changes::a_provider_with_change_reports_still_answers_the_original_capability_reader",
    ) {
        return;
    }
    let mut world = Comparison::new(true, &[ITEM]);
    world.report("a:0", true, &[]);
    world.write_report();
    let host = world.world.root.join("provider");
    let line =
        orch_runtime::provider::capabilities(host.to_str().unwrap(), secs(100), "mail").unwrap();
    assert_eq!(line.kind, "ssh");
    assert_eq!(line.files, orch_runtime::watch::hosted::Files::Verb);
}

#[test]
#[allow(
    clippy::print_stderr,
    reason = "the workload reports observed call counts when run with output enabled"
)]
fn twenty_quiet_workers_for_ten_minutes_count_provider_starts_and_reads() {
    if !timed_row("changes::twenty_quiet_workers_for_ten_minutes_count_provider_starts_and_reads") {
        return;
    }
    let items: Vec<_> = (1..=20).map(|item| format!("KEN-{item}")).collect();
    let items: Vec<_> = items.iter().map(String::as_str).collect();
    let counts = |advertise| {
        let mut world = Comparison::new(advertise, &items);
        world.report("a:0", true, &[]);
        assert!(world.pass(false, false).mail.is_empty());
        let read = |world: &Comparison, file| {
            fs::read_to_string(world.world.root.join(file)).unwrap_or_default()
        };
        let count = |world: &Comparison| {
            let calls = read(world, "provider.calls");
            let verb = |verb| calls.lines().filter(|call| *call == verb).count();
            [
                verb("watch-changes"),
                verb("read-many"),
                read(world, "provider.files").lines().count(),
                read(world, "client.calls").lines().count(),
            ]
        };
        let mut late = 0;
        for elapsed in (20..=600).step_by(20) {
            let before = count(&world);
            world.clock.pass(secs(19));
            world.report("a:0", true, &[]);
            if advertise {
                world.prefetch();
            } else {
                // The reference watch does no change-source negotiation.
                world.clock.pass(secs(1));
            }
            assert!(world.pass(false, false).mail.is_empty());
            if !advertise {
                continue;
            }
            if world.on_time {
                let after = count(&world);
                // The first report fixes a position, and the full read has
                // its own time.
                let expected = if [20, 300, 600].contains(&elapsed) {
                    [1, 1, 120, 1]
                } else {
                    [1, 0, 0, 0]
                };
                assert_eq!(
                    std::array::from_fn(|n| after[n] - before[n]),
                    expected,
                    "at {elapsed}s"
                );
            } else {
                late += 1;
                skip(&format!("twenty quiet workers at {elapsed}s"));
            }
            if elapsed == 20 {
                world.save_late_position();
            }
        }
        let [_, batch, files, clients] = count(&world);
        let starts = read(&world, "provider.calls").lines().count();
        ((starts, batch, files, clients), late)
    };
    let (full, _) = counts(false);
    let (reports, late) = counts(true);
    assert_eq!(full, (31, 31, 3720, 31));
    if late == 0 {
        assert_eq!(reports, (35, 4, 480, 4));
    } else {
        skip("twenty quiet workers in total");
    }
    eprintln!(
        "provider starts, snapshot calls, file requests, mailbox reader starts: full={full:?} reports={reports:?}"
    );
}

#[test]
fn directive_repeats_credit_time_only_when_the_receipt_read_succeeds() {
    if !isolated_row("changes::directive_repeats_credit_time_only_when_the_receipt_read_succeeds") {
        return;
    }
    let mut world = Comparison::new(false, &[ITEM]);
    world.report("a:0", true, &[]);
    world.world.plant(
        ITEM,
        "to-lane.jsonl",
        &directive("standing", "2026-01-29T15:10:00Z", "standing"),
    );
    let cursor = world.world.box_file(ITEM, "to-lane.cursor");
    for at in [0, 20, 40, 60, 80, 100, 120] {
        if at != 0 {
            world.clock.pass(secs(20));
        }
        if at == 40 {
            fs::write(&cursor, "invalid\n").unwrap();
        } else if at == 60 {
            fs::remove_file(&cursor).unwrap();
        }
        let pass = world.pass(false, false);
        let repeated = pass
            .mail
            .iter()
            .any(|line| line.starts_with("EVENT directive-unread KEN-1 standing "));
        assert_eq!(repeated, at == 0 || at == 120, "at {at}: {pass:?}");
        if at == 40 {
            assert_eq!(
                world.world.baseline().get("directive", ITEM),
                Some("0 1:20000ms standing"),
            );
        }
    }
}

#[test]
fn a_standing_busy_host_reports_by_elapsed_time_and_retries_each_turn() {
    if !isolated_row("changes::a_standing_busy_host_reports_by_elapsed_time_and_retries_each_turn")
    {
        return;
    }
    use orch_runtime::provider::{self, Dispatch};
    let mut world = Comparison::new(false, &[ITEM]);
    let home = world.world.root.join("dispatch-home");
    let settings = super::hold_host_slots(&home);
    provider::install(Dispatch::read(|key| {
        settings
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
    }));
    world.report("a:0", true, &[]);
    world.write_report();
    for (elapsed, expected) in [(0, false), (20, false), (60, true)] {
        world.clock.pass(secs(elapsed));
        let baseline = world.world.baseline();
        let pass = world.turn(&baseline);
        assert_eq!(
            pass.failed
                .as_deref()
                .is_some_and(|cause| cause.contains("host-busy")),
            expected,
            "{pass:?}",
        );
        world.commit(Duty::Mail, pass, baseline);
    }
    let short = home.join(".cache/orch/host-slots/short");
    let slot = fs::read_dir(&short)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("slot.")
        })
        .unwrap();
    fs::remove_file(slot).unwrap();
    world.clock.pass(secs(20));
    let baseline = world.world.baseline();
    let pass = world.turn(&baseline);
    world.commit(Duty::Mail, pass, baseline);
    assert_eq!(world.snapshot_calls(), 1);
}

#[test]
fn a_failed_publication_reply_keeps_its_quiet_mailbox_due() {
    if !isolated_row("changes::a_failed_publication_reply_keeps_its_quiet_mailbox_due") {
        return;
    }
    let mut world = Comparison::new(true, &[ITEM]);
    let mut fleet: Value =
        serde_json::from_slice(&fs::read(&world.world.paths.state).unwrap()).unwrap();
    fleet["lanes"][0]["repo"] = json!("o/r");
    fs::write(&world.world.paths.state, fleet.to_string()).unwrap();
    world.report("a:0", true, &[]);
    world.pass(false, false);
    world.clock.pass(secs(19));
    world.report("a:0", true, &[]);
    world.prefetch();
    world.pass(false, false);
    let request = json!({
        "kind": "shared-publication",
        "item": ITEM,
        "repo": "o/r",
        "ref": "refs/heads/ken-1",
        "head": "a".repeat(40),
        "transport": {"kind": "branch"},
    });
    world.world.plant(ITEM, "to-overseer.jsonl", &json!({
        "id":"publication-1", "kind":"ask", "from":ITEM, "at":"2026-01-29T15:20:20Z", "text":request.to_string(),
    }));
    let prior = world
        .world
        .baseline()
        .get("lane-mail", ITEM)
        .map(str::to_owned);
    let initial_snapshots = world.snapshot_calls();
    for (pass, changed) in [(1, &[ITEM][..]), (2, &[][..])] {
        world.clock.pass(secs(19));
        world.report("a:1", true, changed);
        world.prefetch();
        let baseline = world.world.baseline();
        let produced = world.turn(&baseline);
        assert!(
            produced
                .failed
                .as_deref()
                .is_some_and(|cause| cause.contains("ask=publication-1")),
            "{produced:?}"
        );
        world.commit(Duty::Mail, produced, baseline);
        assert_eq!(
            world.world.baseline().get("lane-mail", ITEM),
            prior.as_deref()
        );
        assert_eq!(world.snapshot_calls(), initial_snapshots + pass);
    }
}

#[test]
fn a_publication_omitted_from_every_report_passes_the_push_guard_at_the_full_read() {
    if !isolated_row(
        "changes::a_publication_omitted_from_every_report_passes_the_push_guard_at_the_full_read",
    ) {
        return;
    }
    use std::process::Stdio;

    let mut world = Comparison::new(true, &[ITEM]);
    let root = &world.world.root;
    let checkout = root.join("worker");
    let git_dir = root.join(".git");
    let origin = "https://github.com/o/r.git";
    super::registered_worktree(root, &checkout, Some(origin));
    let head = super::program("git")
        .current_dir(&checkout)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(head.status.success(), "{}", super::stderr(&head));
    let head = String::from_utf8(head.stdout).unwrap();
    let head = head.trim();
    let fleet_path = &world.world.paths.state;
    let mut fleet: Value = serde_json::from_slice(&fs::read(fleet_path).unwrap()).unwrap();
    fleet["lanes"][0]["repo"] = json!("o/r");
    fleet["lanes"][0]["mail_root"] = json!(checkout);
    fs::write(fleet_path, fleet.to_string()).unwrap();
    fs::create_dir_all(git_dir.join("lane-launch")).unwrap();
    fs::write(git_dir.join("lane-launch/ken-1.json"), "{}").unwrap();
    fs::create_dir_all(git_dir.join("lane-mail")).unwrap();
    fs::write(
        git_dir.join("lane-mail/ken-1"),
        format!("{}\n", checkout.display()),
    )
    .unwrap();

    world.world.settings.lane_mail_cli = super::lane_mail().to_path_buf();
    world.mail = world.world.duty();
    let ready = root.join("publication-asked");
    let mail = world.world.script(
        "publisher-mail",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = ask ]; then '{}' \"$@\" && touch '{}'\nelse exec '{}' \"$@\"\nfi\n",
            super::lane_mail().display(), ready.display(), super::lane_mail().display(),
        ),
    );
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    world.clock.pass(secs(now - world.clock.wall_secs() - 40));
    let pass = |world: &mut Comparison| {
        world.report("a:0", true, &[]);
        world.write_report();
        let baseline = world.world.baseline();
        let produced = world.turn(&baseline);
        assert!(produced.failed.is_none(), "{produced:?}");
        world.commit(Duty::Mail, produced, baseline);
        world.started = true;
    };
    for elapsed in [0, 20, 40] {
        if elapsed != 0 {
            world.clock.pass(secs(19));
            world.report("a:0", true, &[]);
            world.prefetch();
        }
        pass(&mut world);
    }

    let request = json!({
        "op":"record-push", "mode":"check-shared", "worktree":checkout,
        "send":{"head":head,"ref":"refs/heads/lane","repositories":[origin],
                "destination":"origin","transport":{"kind":"branch"}},
    });
    let mut publisher = super::Owned(
        super::isolated()
            .current_dir(&checkout)
            .env("LANE_MAIL_CLI", mail)
            .env("ORCH_WATCH_MAIL_INTERVAL", "20")
            .args(["op", "--item", ITEM, "--request-json", &request.to_string()])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    super::await_hold(&mut publisher.0, &ready, "publication ask");
    let snapshots = world.snapshot_calls();
    for elapsed in (60..=300).step_by(20) {
        world.clock.pass(secs(19));
        world.report("a:0", true, &[]);
        world.prefetch();
        pass(&mut world);
        assert_eq!(
            world.snapshot_calls(),
            snapshots + usize::from(elapsed == 300),
            "at {elapsed}s"
        );
    }
    let mut response = String::new();
    std::io::Read::read_to_string(publisher.0.stdout.as_mut().unwrap(), &mut response).unwrap();
    let result: Value =
        serde_json::from_str(&response).unwrap_or_else(|e| panic!("{e}: {response}"));
    assert!(publisher.0.wait().unwrap().success(), "{result}");
    assert_eq!(result["result"]["head"], head, "{result}");
}
