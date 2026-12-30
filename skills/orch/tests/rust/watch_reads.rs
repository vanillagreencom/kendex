//! The tracker and GitHub read duties: each inventory read once per pass
//! through the linear, gh and mailbox fixtures and the github package's
//! reducer reading through that gh, a dependency
//! failure refusing the inventory and never reading as an empty set, the
//! quota receipt holding the tracker reads alone, the recorded watch's
//! answers on its own fixtures, Triage intake, the terminal close, the
//! heartbeat's inputs, and the GitHub duty's split from the tracker's: the
//! reducer pass, the security alerts, the outside contributions, the budget
//! scan, the owner's tracker answers and the due tracker asks. Each row's
//! name carries the defect it catches.
//!
//! Most rows call the duty's body on a hand-built tick and apply what it
//! produced to the baseline themselves, as the runner's `commit` does; the
//! rows that need the runner's threads drive it on the fake clock.
#![allow(
    clippy::disallowed_methods,
    reason = "the rows write the fixtures and records they plant and drive the one fake clock"
)]

#[path = "support.rs"]
mod support;

use agent_runtime::record::{FLEET_FILE_NAME, Locking};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use agent_runtime::clock::Clock;
use agent_runtime::process::Identity;
use agent_runtime::settings::Roots;
use orch_runtime::error::Error;
use orch_runtime::schedule::Duty;
use orch_runtime::settings::{self, Flags as SettingsFlags, Settings};
use orch_runtime::watch::github;
use orch_runtime::watch::heartbeat;
use orch_runtime::watch::tracker::{self, Context, OpenHold, OwedState, Shared, TerminalState};
use orch_runtime::watch::verifying;
use orch_runtime::watch::{
    self, Baseline, Change, Event, Flags, Paths, Produced, Recorded, Runner, Tick,
};
use serde_json::{Value, json};
use support::*;

/// The floor the recorded watch ran with.
const SINCE: &str = "2026-08-15T09:00:00Z";
const SINCE_EPOCH: u64 = 1_786_784_400;

/// One world: a fleet record, the two fixtures' reply maps and logs, and
/// the wrappers that hand each fixture its map.
struct World {
    dir: tempfile::TempDir,
    linear_replies: BTreeMap<String, Value>,
    gh_replies: BTreeMap<String, Value>,
}

impl World {
    fn new() -> World {
        // Alert passes require a token parent that the group cannot write,
        // even when the test runner's umask permits group writes by default.
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let world = World {
            dir,
            linear_replies: BTreeMap::new(),
            gh_replies: BTreeMap::new(),
        };
        world.write_fleet(&json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "lanes": [], "fleet_log": []}));
        // Each fixture is symlinked into the world under the name the duty
        // runs, and reads its map and log beside that name; the github
        // package's reducer runs behind its wrapper there, which a child
        // writes, so no other row's child holds it open (ETXTBSY). Its
        // listing has no answer until a row plants one: the reducer's
        // global failure, which `quiet_audits` answers for the one
        // repository most rows name.
        let fix = fixtures();
        for (name, fixture) in [
            ("linear", "linear-fixture/linear.sh"),
            ("linear-held", "linear-hold/linear.sh"),
            ("gh", "gh/gh"),
        ] {
            std::os::unix::fs::symlink(fix.join(fixture), world.dir.path().join(name)).unwrap();
        }
        real_github_script(&world.dir.path().join("pr-watch"), "pr-watch.sh");
        world.store();
        world
    }

    fn fleet_path(&self) -> PathBuf {
        self.dir.path().join(FLEET_FILE_NAME)
    }

    fn write_fleet(&self, value: &Value) {
        std::fs::write(
            self.fleet_path(),
            serde_json::to_string_pretty(value).unwrap(),
        )
        .unwrap();
    }

    fn fleet(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.fleet_path()).unwrap()).unwrap()
    }

    fn linear(&mut self, key: &str, reply: Value) -> &mut World {
        self.linear_replies.insert(key.to_owned(), reply);
        self.store();
        self
    }

    fn gh(&mut self, path: &str, reply: Value) -> &mut World {
        self.gh_replies.insert(path.to_owned(), reply);
        self.store();
        self
    }

    fn store(&self) {
        std::fs::write(
            self.dir.path().join("linear.json"),
            serde_json::to_string(&self.linear_replies).unwrap(),
        )
        .unwrap();
        std::fs::write(
            self.dir.path().join("gh.json"),
            serde_json::to_string(&self.gh_replies).unwrap(),
        )
        .unwrap();
    }

    /// The fixture's call log, one argv line per call.
    fn linear_calls(&self) -> Vec<String> {
        lines(&self.dir.path().join("linear.log"))
    }

    fn gh_calls(&self) -> Vec<String> {
        lines(&self.dir.path().join("gh.log"))
    }

    /// The comments the fixture was asked to create, in order: each one's
    /// issue, parent (empty for none) and whole body.
    fn posted_comments(&self) -> Vec<(String, String, String)> {
        self.comment_calls()
            .iter()
            .map(|c| {
                let text = |k: &str| c[k].as_str().unwrap().to_owned();
                (text("issue"), text("parent"), text("body"))
            })
            .collect()
    }

    /// Each comment and its original argv, including the body's exact bytes.
    fn comment_calls(&self) -> Vec<Value> {
        lines(&self.dir.path().join("linear-comments.jsonl"))
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// The gh fixture's environment log: `GH_TOKEN=<value> <argv>` per
    /// call, the first line of each entry (a GraphQL query argument spans
    /// lines of its own).
    fn gh_env(&self) -> Vec<String> {
        lines(&self.dir.path().join("gh.env"))
            .into_iter()
            .filter(|l| l.starts_with("GH_TOKEN="))
            .collect()
    }

    /// `repo`'s open pull requests as GitHub answers the reducer's listing.
    fn pulls(&mut self, repo: &str, pulls: Vec<Value>) -> &mut World {
        self.gh_listing(repo, reducer_listing(repo, pulls, Value::Null))
    }

    fn gh_listing(&mut self, repo: &str, listing: Value) -> &mut World {
        let (owner, name) = repo.split_once('/').unwrap();
        self.gh(&format!("graphql pulls owner={owner} name={name}"), listing)
    }

    /// The settings a duty in this world runs under: the fixture as the
    /// tracker, the real mailbox program as the close's, the team,
    /// and the alert pass off (its token file is a row's own plant; with
    /// none the pass prints its credential-unread line). A later `extra`
    /// entry overrides.
    fn settings(&self, extra: &[(&str, &str)]) -> Settings {
        self.settings_with_private_env(extra, false)
    }

    fn settings_with_private_env(&self, extra: &[(&str, &str)], private_env: bool) -> Settings {
        let dir = self.dir.path();
        let roots = Roots {
            project: dir.to_path_buf(),
            common: dir.to_path_buf(),
        };
        let mut env: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
            ("OVERSEE_WATCH_TRACKER".into(), dir.join("linear").into()),
            ("LANE_MAIL_CLI".into(), lane_mail().into()),
            ("LINEAR_TEAM".into(), "kendex".into()),
            ("ORCH_SECURITY_ALERTS".into(), "off".into()),
        ];
        for (k, v) in extra {
            env.push(((*k).into(), (*v).into()));
        }
        settings::load(
            &roots,
            &env,
            &SettingsFlags {
                state_dir: Some(dir.to_path_buf()),
                private_env,
            },
        )
        .unwrap()
    }

    fn context(&self, settings: Settings, since: Option<&str>) -> Context {
        Context {
            fleet: self.fleet_path(),
            settings,
            since: since.map(|_| SINCE_EPOCH),
            gh: self.dir.path().join("gh"),
            repos: Vec::new(),
            locking: Locking::FLOCK,
            nonce: 7,
            owner: Some(agent_runtime::intent::Owner {
                pid: u64::from(std::process::id()),
                start: start_of(std::process::id()),
            }),
            shared: Shared::default(),
        }
    }

    /// The GitHub duty's context: the `--repo` names, the fixtures as `gh`
    /// and the reducer, the slot shared with the tracker duty.
    fn github_context(
        &self,
        settings: Settings,
        since: Option<&str>,
        repos: &[&str],
        shared: Shared,
    ) -> github::Context {
        github::Context {
            fleet: self.fleet_path(),
            settings,
            locking: Locking::FLOCK,
            env: agent_runtime::journal::Env {
                now_secs: SINCE_EPOCH,
                now_nanos: u128::from(SINCE_EPOCH) * 1_000_000_000,
                nonce: 7,
                owner: None,
            },
            since: since.map(|_| SINCE_EPOCH),
            since_iso: since.map(str::to_owned),
            repos: repos.iter().map(|r| (*r).to_owned()).collect(),
            gh: self.dir.path().join("gh"),
            pr_watch: self.dir.path().join("pr-watch"),
            shared,
        }
    }
}

fn lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The statuses every tracker world answers (`linear-stub.sh`'s default).
fn statuses() -> Value {
    json!({"body": [
        {"name": "In Progress", "type": "started"}, {"name": "In Review", "type": "started"},
        {"name": "Verifying", "type": "started"}, {"name": "Todo", "type": "unstarted"},
        {"name": "Backlog", "type": "backlog"}, {"name": "Triage", "type": "triage"},
        {"name": "Done", "type": "completed"}, {"name": "Canceled", "type": "canceled"}
    ]})
}

/// One open item in the owed select's shape.
fn item(
    id: &str,
    created_at: &str,
    state: &str,
    state_type: &str,
    priority: Value,
    blocked_by: &[&str],
) -> Value {
    json!({"id": id, "title": id, "description": "", "in_pr_bundle": false, "priority": priority,
        "state": state, "state_type": state_type, "parent_id": "", "created_at": created_at,
        "blocked_by_open": blocked_by, "blocked_by": blocked_by, "blocked_by_launch": blocked_by,
        "labels": []})
}

/// The open items in the recorded watch's fixture.
fn recorded_open_items() -> Vec<Value> {
    vec![
        item(
            "KEN-1",
            "2026-08-16T00:00:00.000Z",
            "Todo",
            "unstarted",
            json!(2),
            &[],
        ),
        item(
            "KEN-2",
            "2026-08-17T00:00:00Z",
            "In Progress",
            "started",
            json!(1),
            &["KEN-1"],
        ),
        item(
            "KEN-3",
            "2026-08-18T00:00:00Z",
            "Todo",
            "unstarted",
            json!(0),
            &[],
        ),
        item(
            "KEN-4",
            "2026-08-19T00:00:00Z",
            "Backlog",
            "backlog",
            Value::Null,
            &[],
        ),
        item(
            "KEN-5",
            "2026-08-01T00:00:00Z",
            "Todo",
            "unstarted",
            json!(3),
            &[],
        ),
    ]
}

/// A GitHub world where every audit of `repo` answers quiet: the workflow
/// list proves every workflow absent, so the refresh and main-push reads
/// clear and nothing is red; the open pull request and issue lists are
/// empty, so no contribution is outside; no pull request is open to the
/// reducer, so no attention stands. A row plants its own reading over these.
fn quiet_audits(world: &mut World, repo: &str) {
    world.gh(
        &format!("repos/{repo}/actions/workflows?per_page=100&page=1"),
        json!({"body": {"total_count": 0, "workflows": []}}),
    );
    for list in ["pulls", "issues"] {
        world.gh(
            &format!("repos/{repo}/{list}?state=open&per_page=100&page=1"),
            json!({"body": []}),
        );
    }
    world.pulls(repo, Vec::new());
    world.gh(&closed_page(repo, 1), json!({"body": []}));
}

fn closed_page(repo: &str, page: usize) -> String {
    format!("repos/{repo}/pulls?state=closed&sort=updated&direction=desc&per_page=100&page={page}")
}

/// `quiet_audits` for the one repository most rows name.
fn quiet_github(world: &mut World) {
    quiet_audits(world, "owner/repo");
}

/// Run the tracker body once on `baseline` at fake epoch `wall`, apply
/// what it produced as the runner's commit would, and hand back the
/// produced.
fn pass(
    body: &mut watch::Body,
    baseline: &mut Baseline,
    clock: &FakeClock,
    wall: u64,
) -> Result<Produced, Error> {
    pass_as(Duty::Tracker, body, baseline, clock, wall)
}

/// `pass` for the body of `duty`.
fn pass_as(
    duty: Duty,
    body: &mut watch::Body,
    baseline: &mut Baseline,
    clock: &FakeClock,
    wall: u64,
) -> Result<Produced, Error> {
    let tick = Tick {
        duty,
        now: clock.now(),
        wall,
        baseline: &baseline.clone(),
        clock,
    };
    let produced = body(&tick)?;
    for change in produced.changes.clone() {
        baseline.apply(change);
    }
    Ok(produced)
}

fn rendered(produced: &Produced) -> Vec<String> {
    produced.events.iter().map(Event::render).collect()
}

fn set(kind: &str, identity: &str, value: &str) -> Change {
    Change::Set {
        kind: kind.into(),
        identity: identity.into(),
        value: value.into(),
    }
}

/// A dependency failure never becomes an empty or passing inventory. Each
/// row refuses with its cause key and field, and nothing of the pass moves:
/// no line, no row, no call past the failed one.
#[test]
fn an_auth_failure_and_malformed_members_each_refuse_their_inventory() {
    let clock = FakeClock::new();
    // (key, fields the refusal carries, the world's planted defect)
    type Fields = Vec<(&'static str, &'static str)>;
    type Planted = Box<dyn Fn(&mut World)>;
    let rows: Vec<(&str, Fields, Planted)> = vec![
        (
            "tracker-list-failed",
            vec![("read", "statuses")],
            Box::new(|w| {
                w.linear(
                    "statuses list",
                    json!({"exit": 1, "stderr": "linear: auth-failed source=api-key"}),
                );
            }),
        ),
        (
            "tracker-list-invalid",
            vec![("read", "issues"), ("field", "id")],
            Box::new(|w| {
                w.linear("statuses list", statuses());
                w.linear("issues list", json!({"body": [item("KEN 1", "2026-08-16T00:00:00Z", "Todo", "unstarted", json!(2), &[])]}));
            }),
        ),
        (
            "tracker-list-invalid",
            vec![("read", "issues"), ("field", "created_at")],
            Box::new(|w| {
                w.linear("statuses list", statuses());
                w.linear("issues list", json!({"body": [item("KEN-1", "yesterday", "Todo", "unstarted", json!(2), &[])]}));
            }),
        ),
        (
            "tracker-list-invalid",
            vec![("read", "statuses")],
            Box::new(|w| {
                w.linear("statuses list", json!({"body": [{"name": "Todo"}]}));
            }),
        ),
        (
            "tracker-list-failed",
            vec![("read", "issues")],
            Box::new(|w| {
                w.linear(
                    "issues list",
                    json!({"exit": 1, "stderr": "Fixture failure"}),
                );
            }),
        ),
        (
            "github-response-invalid",
            vec![("read", "refresh"), ("field", "conclusion")],
            Box::new(|w| {
                w.linear("statuses list", statuses());
                w.linear("issues list", json!({"body": []}));
                // A completed run whose conclusion is null: a member the
                // judgement cannot read.
                w.gh("repos/owner/repo/actions/workflows/kendex-refresh.yml/runs?status=completed&per_page=2",
                    json!({"body": {"total_count": 1, "workflow_runs": [{"id": 9, "run_attempt": 1, "conclusion": null, "created_at": "2026-10-01T00:00:00Z", "status": "completed", "path": ".github/workflows/kendex-refresh.yml", "head_sha": "0000000000000000000000000000000000000000", "head_branch": "main", "workflow_id": 1, "event": "schedule", "updated_at": "2026-10-01T00:00:00Z", "repository": {"id": 1296269, "full_name": "owner/repo"}, "head_repository": {"id": 1296269, "full_name": "owner/repo"}, "pull_requests": []}]}}));
            }),
        ),
    ];
    for (key, fields, plant) in rows {
        let mut world = World::new();
        world.linear("statuses list", statuses());
        world.linear("issues list", json!({"body": []}));
        world.linear(
            "issues bulk-get",
            json!({"body": {"issues": {"nodes": []}}}),
        );
        quiet_github(&mut world);
        plant(&mut world);
        let settings = world.settings(&[]);
        let ctx = world.context(settings.clone(), Some(SINCE));
        let shared = ctx.shared.clone();
        // A GitHub defect is the GitHub duty's refusal.
        let mut body = if key.starts_with("github") {
            github::body(world.github_context(
                settings,
                Some(SINCE),
                &["owner/repo"],
                shared.clone(),
            ))
        } else {
            tracker::body(ctx)
        };
        let mut baseline = Baseline::default();
        let err = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap_err();
        assert_eq!(err.key(), key, "{key} {fields:?}: {err}");
        let got: Vec<(String, String)> = err.fields();
        for (name, value) in &fields {
            assert!(
                got.iter().any(|(k, v)| k == name && v == value),
                "{key}: field {name}={value} in {got:?}"
            );
        }
        assert_eq!(baseline, Baseline::default(), "{key}: no row moved");
        let latest = shared.lock().unwrap();
        assert!(
            latest.tracker.is_none() && latest.github.is_none(),
            "{key}: no inventory handed over before a refusal"
        );
    }
}

/// The receipt is held as a typed row; while it holds, a pass makes no
/// tracker call and fails nothing, the GitHub reads and the mail duty run
/// on; at the reset the row clears and the tracker is read again.
#[test]
fn the_quota_receipt_holds_tracker_reads_until_its_reset_and_nothing_else() {
    let mut world = World::new();
    let clock = FakeClock::new();
    let reset = clock.wall_secs() + 5000;
    let receipt = json!({"code": "RATELIMITED", "quota": {"limit": "requests", "status": "future",
        "reset": agent_runtime::clock::iso_utc(reset), "reset_epoch": reset}});
    world.linear(
        "statuses list",
        json!({"exit": 1, "stderr": receipt.to_string()}),
    );
    quiet_github(&mut world);
    let settings = world.settings(&[("ORCH_WATCH_MAIL_INTERVAL", "20")]);
    let paths = Paths::of(&world.fleet_path()).unwrap();
    let identity = me();
    let mut runner = Runner::new(
        paths.clone(),
        &clock,
        &settings,
        Flags {
            interval: secs(240),
            max_loops: 25,
            since: Some(SINCE.into()),
            repos: Vec::new(),
            fresh: false,
        },
        identity.clone(),
        Recorded {
            pane: "none".into(),
            script: "/w/orch-runtime".into(),
            cwd: "/w".into(),
        },
    )
    .unwrap();
    let mail = Arc::new(AtomicUsize::new(0));
    let mail_in = mail.clone();
    runner.register(
        Duty::Mail,
        Box::new(move |_: &Tick| {
            mail_in.fetch_add(1, Ordering::SeqCst);
            Ok(Produced::default())
        }),
    );
    let ctx = world.context(settings.clone(), Some(SINCE));
    let shared = ctx.shared.clone();
    runner.register(Duty::Tracker, tracker::body(ctx));
    let ended = run_driven(runner, &clock, &paths, &identity, || {
        clock.await_sleepers(2);
        clock.pass(secs(240));
        let calls_after_first = world.linear_calls().len();
        assert_eq!(calls_after_first, 1, "one refused call");
        // Two long cadences under the hold: no tracker call, mail on.
        for _ in 0..24 {
            clock.pass(secs(20));
        }
        assert_eq!(world.linear_calls().len(), 1, "no tracker call while held");
        assert!(
            mail.load(Ordering::SeqCst) >= 24,
            "mail ran through the hold: {}",
            mail.load(Ordering::SeqCst)
        );
        // The reset passes: the next tracker run reads again.
        let remaining = reset.saturating_sub(clock.wall_secs()) + 240;
        world.linear("statuses list", statuses());
        world.linear("issues list", json!({"body": []}));
        for _ in 0..(remaining / 20 + 1) {
            clock.pass(secs(20));
        }
        assert!(
            world.linear_calls().len() >= 3,
            "the tracker was read again after the reset: {:?}",
            world.linear_calls()
        );
    });
    assert!(ended.is_ok(), "{ended:?}");
    let log = lines(&paths.log);
    assert!(
        !log.iter().any(|l| l.starts_with("EVENT watch-step-failed")),
        "the hold fails nothing: {log:?}"
    );
    let quota_lines: Vec<&String> = log
        .iter()
        .filter(|l| l.starts_with("EVENT tracker-quota "))
        .collect();
    assert_eq!(
        quota_lines,
        vec![&format!(
            "EVENT tracker-quota status=future reset={} limit=requests",
            agent_runtime::clock::iso_utc(reset)
        )],
        "the one limit event, printed when the receipt was taken: {log:?}"
    );
    let baseline = Baseline::load(&paths.baseline).unwrap();
    assert_eq!(
        baseline.get(tracker::QUOTA_ROW, "fleet"),
        None,
        "the row cleared at the reset"
    );
    let latest = shared.lock().unwrap();
    assert!(
        latest.quota.is_none() && latest.tracker.is_some(),
        "the inventory stands after the reset"
    );
}

/// On the real body: the `linear-hold` fixture holds the tracker's first
/// call on a FIFO while the clock passes three mail intervals.
#[test]
fn a_tracker_read_held_on_the_fifo_delays_no_mail_run() {
    let mut world = World::new();
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": []}));
    quiet_github(&mut world);
    let fifo = world.dir.path().join("linear.fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let settings = world.settings(&[
        ("ORCH_WATCH_MAIL_INTERVAL", "20"),
        (
            "OVERSEE_WATCH_TRACKER",
            &world.dir.path().join("linear-held").display().to_string(),
        ),
    ]);
    let clock = FakeClock::new();
    let paths = Paths::of(&world.fleet_path()).unwrap();
    let identity = me();
    let mut runner = Runner::new(
        paths.clone(),
        &clock,
        &settings,
        Flags {
            interval: secs(240),
            max_loops: 25,
            since: None,
            repos: Vec::new(),
            fresh: false,
        },
        identity.clone(),
        Recorded {
            pane: "none".into(),
            script: "/w/orch-runtime".into(),
            cwd: "/w".into(),
        },
    )
    .unwrap();
    let mail = Arc::new(AtomicUsize::new(0));
    let mail_in = mail.clone();
    runner.register(
        Duty::Mail,
        Box::new(move |_: &Tick| {
            mail_in.fetch_add(1, Ordering::SeqCst);
            Ok(Produced::default())
        }),
    );
    runner.register(
        Duty::Tracker,
        tracker::body(world.context(settings.clone(), None)),
    );
    let hold_log = world.dir.path().join("linear-hold.log");
    let ended = run_driven(runner, &clock, &paths, &identity, || {
        clock.await_sleepers(2);
        clock.release(secs(240));
        let deadline = Instant::now() + secs(10);
        while lines(&hold_log).is_empty() || mail.load(Ordering::SeqCst) == 0 {
            assert!(
                Instant::now() < deadline,
                "the tracker never reached its hold"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let settle = Instant::now() + secs(2);
        while clock.sleepers() == 0 && Instant::now() < settle {
            std::thread::sleep(Duration::from_millis(10));
        }
        for _ in 0..3 {
            clock.pass(secs(20));
        }
        let mail_runs = mail.load(Ordering::SeqCst);
        // Release the held read with its line, then wait for the tracker to
        // commit and sleep beside the mail thread.
        std::fs::write(&fifo, b"go\n").unwrap();
        assert!(
            mail_runs >= 4,
            "mail ran at start and at each of three intervals while the tracker was held: {mail_runs}"
        );
        clock.await_sleepers(2);
    });
    assert!(ended.is_ok(), "{ended:?}");
    assert!(
        lines(&hold_log).len() >= 2,
        "the first call held and the next went on: {:?}",
        lines(&hold_log)
    );
    assert!(
        world.linear_calls().len() >= 2,
        "the released read completed: {:?}",
        world.linear_calls()
    );
}

/// An old Triage item remains visible until its state changes or an owner hold stands.
#[test]
fn triage_uses_the_open_inventory_and_current_holds() {
    let mut world = World::new();
    world.linear("statuses list", statuses());
    world.linear(
        "issues list",
        json!({"body": [
            item("KEN-9", "2026-08-19T00:00:00Z", "Backlog", "backlog", json!(2), &[]),
            item("KEN-1", "2026-08-01T00:00:00Z", "Triage", "triage", Value::Null, &[]),
            item("KEN-2", "2026-08-19T00:00:00Z", "Triage", "triage", Value::Null, &[]),
            item("KEN-3", "2026-08-20T00:00:00Z", "Triage", "triage", Value::Null, &[]),
        ]}),
    );
    world.linear(
        "issues bulk-get",
        json!({"body": {"issues": {"nodes": [
            {"identifier": "KEN-9", "state": {"type": "backlog"}, "children": {"nodes": []}}
        ]}}}),
    );
    world.linear(
        "graphql TrackerIdleProbe",
        json!({"body": {"teams": {"nodes": [{"issues": {"nodes": []}}]}}}),
    );
    world.write_fleet(&json!({"issue_id": "oversee", "triaged": [
        {"issue": "KEN-2", "verdict": "held", "reason": "Awaiting decision", "ask": "ask-1"},
        {"issue": "KEN-3", "verdict": "kept", "reason": "Legacy verdict"}
    ]}));
    let clock = FakeClock::new();
    let mut body = tracker::body(world.context(world.settings(&[]), Some(SINCE)));
    let mut baseline = Baseline {
        cadences: Some(watch::baseline::Cadences {
            mail_secs: 20,
            interval_secs: 240,
            max_loops: 25,
        }),
        ..Baseline::default()
    };

    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&first),
        ["EVENT triage KEN-1", "EVENT triage KEN-3"]
    );
    let calls = world.linear_calls();
    let lists: Vec<_> = calls
        .iter()
        .filter(|call| call.starts_with("issues list "))
        .collect();
    assert_eq!(lists.len(), 1, "{calls:?}");
    assert!(lists[0].contains(" --select owed "), "{calls:?}");
    let (_, state_args) = lists[0].split_once(" --state ").unwrap();
    let (states, _) = state_args.split_once(" --").unwrap();
    assert!(
        states.split(',').any(|state| state == "Triage"),
        "{calls:?}"
    );
    assert!(baseline.identities("triage").is_empty());

    world.write_fleet(&json!({"issue_id": "oversee"}));
    let still_triage = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert_eq!(
        rendered(&still_triage),
        [
            "EVENT triage KEN-1",
            "EVENT triage KEN-2",
            "EVENT triage KEN-3"
        ]
    );
    assert_eq!(world.linear_calls().len(), calls.len() + 1);

    world.linear("issues list", json!({"body": []}));
    world.linear(
        "graphql TrackerIdleProbe",
        json!({"body": {"teams": {"nodes": [{"issues": {"nodes": [{"id": "ed7f72df-eab3-4a01-877a-7fa7c1c8296e"}]}}]}}}),
    );
    let gone = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1480).unwrap();
    assert!(rendered(&gone).is_empty());
    assert!(baseline.identities("triage").is_empty());
}

/// Each pass runs the tracker duty through the Linear CLI fixture. The idle
/// row catches a repeated inventory read, and the other rows change just one
/// input that calls for refreshing the slot.
#[test]
fn idle_tracker_pass_probes_and_refreshes_for_changes() {
    const UPPER_TEAM: &str = "AABBCCDD-1122-3344-5566-AABBCCDDEEFF";
    let first = SINCE_EPOCH + 1000;
    let interval = 240;
    let heartbeat = interval * 3;
    for (trigger, elapsed) in [
        ("unchanged", interval),
        ("uppercase-team", interval),
        ("owed", interval),
        ("triage", interval),
        ("running", interval),
        ("preparing", interval),
        ("parked", interval),
        ("parked-stops", interval),
        ("stopped", interval),
        ("connected", interval),
        ("intent", interval),
        ("dequeued", interval),
        ("freshness", heartbeat - interval + 1),
        ("unread", interval),
    ] {
        let mut world = World::new();
        world.linear("statuses list", statuses());
        world.linear("issues list", json!({"body": []}));
        if matches!(trigger, "dequeued" | "parked-stops") {
            let blockers: &[&str] = if trigger == "dequeued" {
                &["EXT-7"]
            } else {
                &[]
            };
            world.linear(
                "issues list",
                json!({"body": [item("KEN-1", "2026-08-16T00:00:00Z", "In Progress", "started", json!(2), blockers)]}),
            );
            world.linear(
                "issues bulk-get",
                json!({"body": {"issues": {"nodes": [
                    {"identifier": "KEN-1", "state": {"type": "started"}, "children": {"nodes": []}}
                ]}}}),
            );
            let fleet = if trigger == "dequeued" {
                json!({"issue_id": "oversee", "launch_queue": ["KEN-1"]})
            } else {
                json!({"issue_id": "oversee", "lanes": [{"item": "KEN-1", "status": "parked"}]})
            };
            world.write_fleet(&fleet);
        }
        if trigger == "connected" {
            world.write_fleet(
                &json!({"issue_id": "oversee", "lanes": [{"item": "EXT-2", "status": "stopped"}]}),
            );
            world.linear(
                "issues bulk-get",
                json!({"body": {"issues": {"nodes": [
                    {"identifier": "EXT-2", "state": {"type": "started"}, "children": {"nodes": []}}
                ]}}}),
            );
        }
        let team = if trigger == "uppercase-team" {
            UPPER_TEAM
        } else {
            "kendex"
        };
        let context = world.context(world.settings(&[("LINEAR_TEAM", team)]), None);
        let shared = context.shared.clone();
        let mut body = tracker::body(context);
        let clock = FakeClock::new();
        let mut baseline = Baseline {
            cadences: Some(watch::baseline::Cadences {
                mail_secs: 20,
                interval_secs: interval,
                max_loops: 3,
            }),
            ..Baseline::default()
        };

        let initial = pass(&mut body, &mut baseline, &clock, first).unwrap();
        assert!(initial.events.is_empty(), "{trigger}");
        {
            let latest = shared.lock().unwrap();
            let inventory = latest.tracker.as_ref().unwrap();
            assert_eq!(inventory.read_at, first);
            if trigger == "parked-stops" {
                let owed: Vec<_> = inventory
                    .owed
                    .iter()
                    .map(|item| (item.id.as_str(), item.lane.as_str()))
                    .collect();
                assert_eq!(owed, [("KEN-1", "parked")]);
            } else {
                assert!(inventory.owed.is_empty(), "{trigger}");
            }
        }
        let initial_calls = world.linear_calls().len();
        let changed = matches!(trigger, "owed" | "triage");
        world.linear(
            "graphql TrackerIdleProbe",
            if trigger == "unread" {
                json!({"body": {"teams": {"nodes": []}}})
            } else if trigger == "connected" {
                json!({"body": {"teams": {"nodes": [{"issues": {"nodes": []}}]},
                    "stopped": {"nodes": [{"id": "ed7f72df-eab3-4a01-877a-7fa7c1c8296e"}]}}})
            } else {
                let issues = if changed {
                    vec![json!({"id": "d2e9416f-19f3-4acf-a783-e705cd9b31a3"})]
                } else {
                    vec![]
                };
                json!({"body": {"teams": {"nodes": [{"issues": {"nodes": issues}}]}}})
            },
        );
        if changed {
            let (state, kind) = if trigger == "triage" {
                ("Triage", "triage")
            } else {
                ("Todo", "unstarted")
            };
            world.linear(
                "issues list",
                json!({"body": [item("KEN-1", "2026-08-16T00:00:00Z", state, kind, json!(2), &[])]}),
            );
        }
        if matches!(trigger, "running" | "preparing" | "parked" | "stopped") {
            world.write_fleet(
                &json!({"issue_id": "oversee", "lanes": [{"item": "KEN-2", "status": trigger}]}),
            );
        }
        if matches!(trigger, "owed" | "triage" | "parked" | "stopped") {
            let (id, kind) = match trigger {
                "owed" => ("KEN-1", "unstarted"),
                "triage" => ("KEN-1", "triage"),
                _ => ("KEN-2", "started"),
            };
            world.linear(
                "issues bulk-get",
                json!({"body": {"issues": {"nodes": [
                    {"identifier": id, "state": {"type": kind}, "children": {"nodes": []}}
                ]}}}),
            );
        }
        if trigger == "intent" {
            world.write_fleet(&json!({"issue_id": "oversee", "intents": [{
                "id": "held", "op": "launch-session", "target": "KEN-2",
                "created_at": "2026-08-16T00:00:00Z", "outcome": "not-started",
                "selection": {"harness": "codex"}
            }]}));
        }
        if trigger == "dequeued" {
            world.write_fleet(&json!({"issue_id": "oversee", "launch_queue": []}));
        }
        if trigger == "parked-stops" {
            world.write_fleet(
                &json!({"issue_id": "oversee", "lanes": [{"item": "KEN-1", "status": "stopped"}]}),
            );
        }

        let now = first + elapsed;
        let next = pass(&mut body, &mut baseline, &clock, now).unwrap();
        let all_calls = world.linear_calls();
        let calls = &all_calls[initial_calls..];
        let unchanged = matches!(trigger, "unchanged" | "uppercase-team");
        if unchanged {
            assert_eq!(calls.len(), 1, "{calls:?}");
        }
        let probe = calls
            .first()
            .is_some_and(|line| line.starts_with("graphql "));
        assert_eq!(
            probe,
            unchanged || matches!(trigger, "owed" | "triage" | "unread" | "connected"),
            "{trigger}: {calls:?}"
        );
        if probe {
            let (query, variables) = calls[0].rsplit_once(" --variables ").unwrap();
            let (_, fields) = query.split_once("teams(").unwrap();
            let (team_args, fields) = fields.split_once(')').unwrap();
            assert!(team_args.contains("filter: $team"), "{query}");
            let (_, issue_args) = fields.split_once("issues(").unwrap();
            let (issue_args, _) = issue_args.split_once(')').unwrap();
            assert!(issue_args.contains("updatedAt: {gte: $since}"), "{query}");
            assert!(issue_args.contains("first: 1"), "{query}");
            assert!(issue_args.contains("includeArchived: true"), "{query}");
            let variables: Value = serde_json::from_str(variables).unwrap();
            assert_eq!(
                variables["since"],
                agent_runtime::clock::iso_utc(first),
                "{trigger}"
            );
            if trigger == "uppercase-team" {
                assert_eq!(variables["team"], json!({"id": {"eq": UPPER_TEAM}}));
            } else {
                assert_eq!(
                    variables["team"],
                    json!({"or": [{"key": {"eq": team}}, {"name": {"eq": team}}]})
                );
            }
            if trigger == "connected" {
                let (_, args) = query.split_once("stopped: issues(").unwrap();
                let (args, directive) = args.split_once(')').unwrap();
                assert!(args.contains("id: {in: $refs}"), "{query}");
                assert!(args.contains("updatedAt: {gte: $since}"), "{query}");
                assert!(args.contains("first: 1"), "{query}");
                assert!(directive.contains("@include(if: $checkStopped)"), "{query}");
                assert_eq!(variables["refs"], json!(["EXT-2"]));
                assert_eq!(variables["checkStopped"], true);
                assert!(
                    calls
                        .iter()
                        .any(|line| line.starts_with("issues bulk-get EXT-2 ")),
                    "{calls:?}"
                );
            }
        }
        let latest = shared.lock().unwrap();
        let inventory = latest.tracker.as_ref().unwrap();
        if unchanged {
            assert_eq!(inventory.read_at, first);
        } else {
            assert!(
                calls.iter().any(|line| line.starts_with("statuses list ")),
                "{trigger}: {calls:?}"
            );
            assert_eq!(inventory.read_at, now, "{trigger}");
        }
        assert!(now + interval - inventory.read_at <= heartbeat, "{trigger}");
        assert_eq!(
            inventory.owed.iter().any(|item| item.id == "KEN-1"),
            matches!(trigger, "owed" | "dequeued" | "parked-stops"),
            "{trigger}"
        );
        assert_eq!(
            next.events
                .iter()
                .any(|event| matches!(event, Event::Triage { id } if id == "KEN-1")),
            trigger == "triage",
            "{trigger}"
        );
    }
}

/// At an unchanged team cutoff, a newly closed GitHub holder still needs
/// live Linear verdicts for its carried items. An unchanged later pass
/// must preserve a standing refusal.
#[test]
fn a_stopped_mixed_lane_checks_its_linear_items_on_a_new_github_close() {
    let clock = FakeClock::new();
    let first = SINCE_EPOCH + 1000;
    for refuse in [false, true] {
        let mut world = World::new();
        world.write_fleet(&json!({"issue_id": "oversee", "lanes": [{
            "item": "issue-7", "tracker": "github", "repo": "owner/repo", "status": "stopped",
            "carried": [{"item": "KEN-7", "tracker": "linear", "at": "2026-08-16T00:00:00Z"}]
        }]}));
        world.linear("statuses list", statuses());
        world.linear("issues list", json!({"body": []}));
        world.linear(
            "issues bulk-get",
            json!({"body": {"issues": {"nodes": [
                {"identifier": "KEN-7", "state": {"type": "canceled"}, "children": {"nodes": []}}
            ]}}}),
        );
        world.linear(
            "graphql TrackerIdleProbe",
            json!({"body": {
                "teams": {"nodes": [{"issues": {"nodes": []}}]}, "stopped": {"nodes": []}
            }}),
        );
        quiet_github(&mut world);
        world.gh(
            "repos/owner/repo/pulls?state=closed&head=owner%3Aissue-7&per_page=100&page=1",
            json!({"body": []}),
        );
        world.gh("search/issues?q=repo%3Aowner%2Frepo%20is%3Apr%20is%3Amerged%20%22issue-7%22%20in%3Atitle%2Cbody&per_page=100&page=1",
            json!({"body": {"total_count": 0, "incomplete_results": false, "items": []}}));
        let issue_path = "repos/owner/repo/issues/7";
        let issue = |state| {
            json!({"body": {"number": 7, "state": state,
            "state_reason": "not_planned", "user": null, "author_association": "NONE"}})
        };
        world.gh(issue_path, issue("open"));
        let settings = if refuse {
            world.settings(&[("ORCH_LANE_CLOSE_SECS", "0")])
        } else {
            world.settings(&[])
        };
        let mut body = tracker::body(world.context(settings, None));
        let mut baseline = Baseline {
            cadences: Some(watch::baseline::Cadences {
                mail_secs: 20,
                interval_secs: 240,
                max_loops: 25,
            }),
            ..Baseline::default()
        };
        assert!(
            pass(&mut body, &mut baseline, &clock, first)
                .unwrap()
                .events
                .is_empty()
        );
        let initial_linear = world.linear_calls().len();
        let initial_github = world
            .gh_calls()
            .iter()
            .filter(|call| call.contains(issue_path))
            .count();
        world.gh(issue_path, issue("closed"));
        let next = pass(&mut body, &mut baseline, &clock, first + 240).unwrap();
        assert_eq!(
            world
                .gh_calls()
                .iter()
                .filter(|call| call.contains(issue_path))
                .count(),
            initial_github + 1
        );
        let calls = world.linear_calls();
        assert!(
            calls[initial_linear..]
                .iter()
                .any(|line| line.starts_with("issues bulk-get KEN-7 "))
        );
        if refuse {
            assert!(
                matches!(next.events.as_slice(), [Event::LaneCloseRefused { item }] if item == "issue-7")
            );
            let held = baseline
                .get(tracker::TERMINAL_CLOSE_ROW, "issue-7")
                .unwrap()
                .to_owned();
            let third = pass(&mut body, &mut baseline, &clock, first + 480).unwrap();
            assert!(third.events.is_empty());
            assert_eq!(world.linear_calls().len(), calls.len() + 1);
            assert_eq!(
                baseline.get(tracker::TERMINAL_CLOSE_ROW, "issue-7"),
                Some(held.as_str())
            );
        } else {
            assert!(
                matches!(next.events.as_slice(), [Event::LaneClosed { item }] if item == "issue-7")
            );
            assert_eq!(world.fleet()["lanes"][0]["status"], "done");
        }
    }
}

/// The recorded watch's answer on the owed world (`recorded/owed.lines`:
/// nine lines with their state, priority and lane). The watch preserves
/// each line's fields, adds the parked lane and uses tracker priority order.
#[test]
fn the_owed_inventory_matches_the_released_recorded_lines() {
    let mut world = World::new();
    let recorded_dir = fixtures().join("released-recorded");
    let fleet: Value = serde_json::from_str(
        &std::fs::read_to_string(recorded_dir.join("owed-state.json")).unwrap(),
    )
    .unwrap();
    let tracker_out: Vec<Value> = serde_json::from_str(
        &std::fs::read_to_string(recorded_dir.join("owed-tracker.json")).unwrap(),
    )
    .unwrap();
    let recorded = lines(&recorded_dir.join("owed.lines"));
    assert_eq!(recorded.len(), 9, "the released watch's nine owed lines");
    // The suite's items carry id, state and priority; the CLI's owed select
    // carries the rest, filled here as the CLI would, and the team's open
    // states filter drops KEN-8 (Done), as the recorded run's `--state` does.
    let items: Vec<Value> = tracker_out
        .iter()
        .filter(|i| i["state"] != "Done")
        .map(|i| {
            let state = i["state"].as_str().unwrap();
            let state_type = if state == "Done" {
                "completed"
            } else {
                "started"
            };
            item(
                i["id"].as_str().unwrap(),
                "2026-09-01T00:00:00Z",
                state,
                state_type,
                i["priority"].clone(),
                &[],
            )
        })
        .collect();
    world.write_fleet(&fleet);
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": items}));
    let nodes: Vec<Value> = tracker_out
        .iter()
        .map(|i| json!({"identifier": i["id"], "state": {"type": "started"}, "children": {"nodes": []}}))
        .collect();
    world.linear(
        "issues bulk-get",
        json!({"body": {"issues": {"nodes": nodes}}}),
    );
    quiet_github(&mut world);
    for lane in fleet["lanes"].as_array().unwrap() {
        let item = lane["item"].as_str().unwrap();
        let branch = item.to_ascii_lowercase();
        world.gh(
            &format!(
                "repos/owner/repo/pulls?state=closed&head=owner%3A{branch}&per_page=100&page=1"
            ),
            json!({"body": []}),
        );
        world.gh(
            &format!("search/issues?q=repo%3Aowner%2Frepo%20is%3Apr%20is%3Amerged%20%22{item}%22%20in%3Atitle%2Cbody&per_page=100&page=1"),
            json!({"body": {"total_count": 0, "incomplete_results": false, "items": []}}),
        );
    }
    let clock = FakeClock::new();
    let settings = world.settings(&[]);
    let ctx = world.context(settings, None);
    let shared = ctx.shared.clone();
    let mut body = tracker::body(ctx);
    let mut baseline = Baseline::default();
    pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    let latest = shared.lock().unwrap();
    let inventory = latest.tracker.as_ref().expect("the inventory");
    let got: Vec<String> = inventory
        .owed
        .iter()
        .map(|o| {
            format!(
                "owed {} state={} priority={} lane={}",
                o.id,
                o.state.word(),
                o.priority,
                o.lane
            )
        })
        .collect();
    let mut recorded_by_id: BTreeMap<_, _> = recorded
        .iter()
        .map(|l| {
            (
                l.split_whitespace().nth(1).unwrap(),
                l.split(" verdict=").next().unwrap(),
            )
        })
        .collect();
    recorded_by_id.insert("KEN-4", "owed KEN-4 state=in-review priority=2 lane=parked");
    let expected = [
        "KEN-11", "KEN-3", "KEN-10", "KEN-12", "KEN-13", "KEN-2", "KEN-4", "KEN-5", "KEN-6",
        "KEN-9",
    ]
    .map(|id| recorded_by_id[id]);
    assert_eq!(got, expected);
    let deliveries: Vec<(String, Option<String>)> = inventory
        .owed
        .iter()
        .map(|o| (o.id.clone(), o.delivery.clone()))
        .collect();
    assert!(
        deliveries.contains(&("KEN-5".into(), Some("pr=15".into()))),
        "{deliveries:?}"
    );
    assert!(
        deliveries.contains(&(
            "KEN-13".into(),
            Some("commit=0123456789abcdef0123456789abcdef01234567".into())
        )),
        "{deliveries:?}"
    );
    assert!(
        deliveries.contains(&("KEN-2".into(), None)),
        "{deliveries:?}"
    );
    assert!(
        inventory.verifying.is_empty(),
        "no Verifying item in the world"
    );
    assert_eq!(
        inventory
            .owed
            .iter()
            .filter(|o| o.state == OwedState::InReview)
            .count(),
        4
    );
}

/// A queue park (KEN-1, its own #7) and a dependency park (KEN-2, until
/// #8) whose pull requests merged, beside a running lane that waits on #8.
fn parked_merge_world() -> World {
    let mut world = World::new();
    world.write_fleet(&json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [
            {"item": "KEN-1", "status": "parked", "parked": {"pr": 7, "repo": "owner/repo", "head": "abc"}},
            {"item": "KEN-2", "status": "parked", "parked": {"until_pr": 8, "repo": "owner/repo", "head": "abc"}},
            {"item": "KEN-3", "status": "running", "pending_pr": {"until_pr": 8, "repo": "owner/repo", "head": "abc"}},
        ]}));
    quiet_github(&mut world);
    let pull = |number, branch| {
        json!({"number": number, "state": "closed", "title": "repair", "body": null,
        "merged_at": "2026-10-01T00:00:00Z", "merge_commit_sha": null, "author_association": "NONE", "user": null,
        "base": {"ref": "main", "sha": "0123456789abcdef0123456789abcdef01234567"},
        "head": {"ref": branch, "sha": "0000000000000000000000000000000000000000", "repo": {"full_name": "owner/repo", "owner": {"login": "owner", "type": "User"}}}})
    };
    world.gh(
        "repos/owner/repo/pulls?state=closed&head=owner%3Aken-1&per_page=100&page=1",
        json!({"body": [pull(7, "ken-1")]}),
    );
    world.gh(
        &closed_page("owner/repo", 1),
        json!({"body": [pull(7, "ken-1")]}),
    );
    world.gh(
        "repos/owner/repo/pulls/8",
        json!({"body": pull(8, "dependency")}),
    );
    world
}

/// The parked-merged events a pass produced, as `(item, pr, repo)`.
fn parked_merged(produced: &Produced) -> Vec<(&str, &str, &str)> {
    produced
        .events
        .iter()
        .filter_map(|event| match event {
            Event::ParkedMerged { item, pr, repo } => {
                Some((item.as_str(), pr.as_str(), repo.as_str()))
            }
            _ => None,
        })
        .collect()
}

const BOTH_PARKED: [(&str, &str, &str); 2] =
    [("KEN-1", "7", "owner/repo"), ("KEN-2", "8", "owner/repo")];

#[test]
fn a_dependency_park_with_an_unread_legacy_phase_holds_in_manual_and_watch_close() {
    if !isolated_row(
        "a_dependency_park_with_an_unread_legacy_phase_holds_in_manual_and_watch_close",
    ) {
        return;
    }
    let mut world = World::new();
    let mut lane = cycle_lane(&world, true);
    lane["item"] = json!("KEN-1");
    lane["status"] = json!("parked");
    lane["parked"] =
        json!({"until_pr": 8, "until_repo": "owner/repo", "repo": "owner/repo", "head": "old"});
    lane["launched_at"] = json!("2026-09-20T11:00:00Z");
    lane["session_since"] = json!("2026-09-20T11:15:00Z");
    lane.as_object_mut().unwrap().remove("phase_since");
    lane.as_object_mut().unwrap().remove("cycle");
    world.write_fleet(&json!({"issue_id": "oversee", "lanes": [lane], "fleet_log": []}));
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": []}));
    world.linear("issues bulk-get", json!({"body": {"issues": {"nodes": [
        {"identifier": "KEN-1", "state": {"type": "completed"}, "description": null, "children": {"nodes": []}}
    ]}}}));
    quiet_github(&mut world);
    world.gh(
        "repos/owner/repo/pulls/8",
        json!({"body": merged_pull(8, "dependency")}),
    );
    world.gh(
        &closed_page("owner/repo", 1),
        json!({"body": [merged_pull(7, "ken-1")]}),
    );
    let dir = world.dir.path();
    let request = dir.join("close.json");
    std::fs::write(
        &request,
        json!({"op": "close-lane", "item": "KEN-1", "mode": "if-terminal"}).to_string(),
    )
    .unwrap();
    let manual = isolated()
        .current_dir(dir)
        .env("PATH", tool_path(&[dir]))
        .env("OVERSEE_WATCH_TRACKER", dir.join("linear"))
        .env("LANE_MAIL_CLI", lane_mail())
        .env("LINEAR_TEAM", "kendex")
        .arg("--state-dir")
        .arg(dir)
        .args(["op", "--fleet", "--request"])
        .arg(request)
        .output()
        .unwrap();
    assert_eq!(
        reply(&manual)["refusal"]["key"],
        "delivery-phase-unread",
        "{}",
        stderr(&manual)
    );
    let clock = FakeClock::new();
    let mut body = tracker::body(world.context(world.settings(&[]), None));
    let mut baseline = Baseline::default();
    let _ = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        baseline.get(tracker::TERMINAL_CLOSE_ROW, "KEN-1"),
        Some("held|delivery-phase-unread")
    );
    assert_eq!(world.fleet()["lanes"][0]["status"], "parked");
    assert!(world.fleet()["intents"].is_null(), "{}", world.fleet());
}

#[test]
fn a_dependency_only_park_finds_its_own_merge_on_the_relaunched_branch() {
    if !isolated_row("a_dependency_only_park_finds_its_own_merge_on_the_relaunched_branch") {
        return;
    }
    use BranchRead::{Merged, Open, Superseded};
    for (recorded, read) in [
        (None, Merged),
        (None, Open),
        (Some(6), Open),
        (Some(6), Merged),
        (None, Superseded),
    ] {
        relaunched_branch_merge(recorded, read);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BranchRead {
    Merged,
    Open,
    Superseded,
}

fn relaunched_branch_merge(recorded: Option<u64>, read: BranchRead) {
    let seen_open = read == BranchRead::Open;
    let closed = closed_page("owner/repo", 1);
    let mut world = World::new();
    quiet_github(&mut world);
    let relaunched_at = "2026-09-20T11:15:00Z";
    let mut dependency = merged_pull(8, "ken-3");
    dependency["merged_at"] = json!(relaunched_at);
    world.gh("repos/owner/repo/pulls/8", json!({"body": dependency}));
    let mut fleet = world.fleet();
    fleet["lanes"] = json!([{
        "item": "KEN-3", "status": "parked", "repo": "owner/repo",
        "host": "cloud", "launched_at": "2026-09-20T11:00:00Z",
        "session_since": "2026-09-20T11:00:00Z",
        "parked": {"until_pr": 8, "until_repo": "owner/repo", "repo": "owner/repo", "head": "parked-head"}
    }]);
    world.write_fleet(&fleet);
    let mut context = world.github_context(
        world.settings(&[("LINEAR_TEAM", "")]),
        None,
        &["owner/repo"],
        Shared::default(),
    );
    let new_attempt = world.dir.path().join("new-attempt.json");
    if read == BranchRead::Superseded {
        // Finish the relaunch inside the branch read, before gh returns the
        // old attempt's merged candidate to the watch.
        let wrapper = world.dir.path().join("gh-with-relaunch");
        write_executable(
            &wrapper,
            format!(
                r#"#!/bin/sh
if [ "${{1-}}" = api ] && [ "${{2-}}" = '{closed}' ]; then
  mv '{new_attempt}' '{fleet}' || exit 1
fi
exec '{gh}' "$@"
"#,
                new_attempt = new_attempt.display(),
                fleet = context.fleet.display(),
                gh = context.gh.display(),
            ),
        );
        context.gh = wrapper;
    }
    let mut body = github::body(context);
    let clock = FakeClock::new();
    let mut baseline = Baseline::default();
    let now = agent_runtime::clock::epoch_secs("2026-09-20T11:30:00Z").unwrap();
    let parked = pass_as(Duty::GitHub, &mut body, &mut baseline, &clock, now).unwrap();
    assert_eq!(parked_merged(&parked), [("KEN-3", "8", "owner/repo")]);
    assert_eq!(baseline.get(github::MERGED_ROW, "KEN-3"), None);

    let mut old_merge = merged_pull(7, "ken-3");
    old_merge["merged_at"] = json!("2026-09-20T11:10:00Z");
    let mut own = merged_pull(9, "ken-3");
    own["head"]["sha"] = json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    let mut first_read = own.clone();
    if seen_open {
        first_read["state"] = json!("open");
        first_read["merged_at"] = Value::Null;
        first_read["author_association"] = json!("OWNER");
    }
    let mut candidates = vec![old_merge, dependency];
    if let Some(number) = recorded {
        let mut closed = merged_pull(number, "ken-3");
        closed["merged_at"] = Value::Null;
        world.gh(
            &format!("repos/owner/repo/pulls/{number}"),
            json!({"body": closed}),
        );
        candidates.push(closed);
    }
    if seen_open {
        world.gh(
            "repos/owner/repo/pulls?state=open&per_page=100&page=1",
            json!({"body": [first_read]}),
        );
    } else {
        candidates.push(first_read);
    }
    world.gh(&closed, json!({"body": candidates}));
    // Relaunch moves the park to pending_pr and refreshes session_since.
    let lane = &mut fleet["lanes"][0];
    lane.as_object_mut().unwrap().remove("parked");
    lane["status"] = json!("running");
    lane["session_since"] = json!(relaunched_at);
    lane["pending_pr"] = json!({"pr": recorded, "until_pr": 8, "until_repo": "owner/repo",
        "repo": "owner/repo", "head": "parked-head"});
    world.write_fleet(&fleet);
    let newer = (read == BranchRead::Superseded).then(|| {
        let mut newer = fleet.clone();
        let lane = &mut newer["lanes"][0];
        lane["session_since"] = json!("2026-09-20T11:31:00Z");
        lane["pending_pr"]["pr"] = json!(10);
        lane["pending_pr"]["head"] = json!("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
        std::fs::write(&new_attempt, newer.to_string()).unwrap();
        newer
    });
    let first = pass_as(Duty::GitHub, &mut body, &mut baseline, &clock, now + 240).unwrap();
    if let Some(newer) = newer {
        assert_eq!(world.fleet(), newer);
        assert!(
            !first
                .events
                .iter()
                .any(|event| matches!(event, Event::Merged { .. }))
        );
        assert_eq!(baseline.get(github::MERGED_ROW, "KEN-3"), None);
        return;
    }
    assert_eq!(
        world.fleet()["lanes"][0]["pending_pr"],
        json!({"pr": 9, "until_pr": 8, "until_repo": "owner/repo", "repo": "owner/repo",
            "head": own["head"]["sha"]})
    );
    world.gh("repos/owner/repo/pulls/9", json!({"body": own}));
    let merged = if seen_open {
        assert!(first.events.is_empty());
        assert_eq!(baseline.get(github::MERGED_ROW, "KEN-3"), None);
        pass_as(Duty::GitHub, &mut body, &mut baseline, &clock, now + 480).unwrap()
    } else {
        first
    };
    assert_eq!(rendered(&merged), ["EVENT merged 9 ken-3 owner/repo"]);
    let merge_at = agent_runtime::clock::epoch_secs("2026-09-20T11:20:00Z").unwrap();
    assert_eq!(
        baseline.get(github::MERGED_ROW, "KEN-3"),
        Some(format!("owner/repo#9@{merge_at}").as_str())
    );
    let standing = pass_as(Duty::GitHub, &mut body, &mut baseline, &clock, now + 720).unwrap();
    assert!(standing.events.is_empty());
}

#[test]
fn parked_merges_fall_back_to_github_only_without_a_linear_team() {
    if !isolated_row("parked_merges_fall_back_to_github_only_without_a_linear_team") {
        return;
    }
    let world = parked_merge_world();
    let both = BOTH_PARKED;
    for (team, verdict, expected) in [
        (Some("kendex"), None, &[][..]),
        (None, None, &both[..]),
        (None, Some(TerminalState::Completed), &[][..]),
        (None, Some(TerminalState::Canceled), &[][..]),
    ] {
        let settings = world.settings(&[("LINEAR_TEAM", team.unwrap_or_default())]);
        assert_eq!(settings.linear_team.as_deref(), team);
        let shared = Shared::default();
        if let Some(verdict) = verdict {
            shared.lock().unwrap().terminal =
                BTreeMap::from([("KEN-1".to_owned(), verdict), ("KEN-2".to_owned(), verdict)]);
        }
        let mut body = github::body(world.github_context(settings, None, &["owner/repo"], shared));
        let clock = FakeClock::new();
        let mut baseline = Baseline::default();
        for (pass, wall) in [
            ("first", SINCE_EPOCH + 1000),
            ("standing", SINCE_EPOCH + 1240),
        ] {
            let produced = pass_as(Duty::GitHub, &mut body, &mut baseline, &clock, wall).unwrap();
            assert_eq!(
                parked_merged(&produced),
                expected,
                "pass={pass} team={team:?} verdict={verdict:?}"
            );
            if pass == "standing" {
                assert!(
                    !produced
                        .events
                        .iter()
                        .any(|event| matches!(event, Event::Merged { .. }))
                );
            }
        }
    }
}

/// On a fleet with a Linear team, the tracker's open verdict for a parked
/// item still labelled `blocked` lets the merge report print, and the
/// report is still printed on the GitHub pass after the label clears,
/// so the overseer can resume the lane then.
#[test]
fn a_parked_merge_is_still_reported_after_the_blocked_label_clears() {
    if !isolated_row("a_parked_merge_is_still_reported_after_the_blocked_label_clears") {
        return;
    }
    let mut world = parked_merge_world();
    let open = |labels: &[&str]| -> Vec<Value> {
        ["KEN-1", "KEN-2"]
            .iter()
            .map(|id| {
                let mut row = item(
                    id,
                    "2026-08-16T00:00:00Z",
                    "In Progress",
                    "started",
                    json!(2),
                    &[],
                );
                row["labels"] = json!(labels);
                row
            })
            .collect()
    };
    world.linear("statuses list", statuses());
    world.linear(
        "issues bulk-get",
        json!({"body": {"issues": {"nodes": [
            {"identifier": "KEN-1", "state": {"type": "started"}, "children": {"nodes": []}},
            {"identifier": "KEN-2", "state": {"type": "started"}, "children": {"nodes": []}}
        ]}}}),
    );
    let ctx = world.context(world.settings(&[]), None);
    let shared = ctx.shared.clone();
    let mut tracker_body = tracker::body(ctx);
    let mut github_body =
        github::body(world.github_context(world.settings(&[]), None, &["owner/repo"], shared));
    let clock = FakeClock::new();
    let mut baseline = Baseline::default();
    for (labels, wall) in [
        (&["blocked"][..], SINCE_EPOCH + 1000),
        (&[][..], SINCE_EPOCH + 1240),
    ] {
        world.linear("issues list", json!({"body": open(labels)}));
        pass(&mut tracker_body, &mut baseline, &clock, wall).unwrap();
        let produced =
            pass_as(Duty::GitHub, &mut github_body, &mut baseline, &clock, wall).unwrap();
        assert_eq!(parked_merged(&produced), BOTH_PARKED, "labels={labels:?}");
    }
}

/// The recorded watch's answer on the merged fixture
/// (`recorded/merged.lines`: #1 on the branch and #2 by title scope; #3 a
/// fork, #4 a mention, #5 before the floor; nothing on the second pass).
/// The two lines print once in the recorded order, from one closed list.
#[test]
fn the_merged_index_matches_the_released_recorded_lines() {
    let mut world = World::new();
    world.write_fleet(&json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [{"item": "KEN-1", "tracker": "linear", "harness": "claude", "window": null, "host": null, "mail_root": "/w/KEN-1", "launched_at": "2026-09-20T00:00:00Z", "status": "stopped"}]}));
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": []}));
    world.linear("issues bulk-get", json!({"body": {"issues": {"nodes": [{"identifier": "KEN-1", "state": {"type": "started"}, "description": "", "children": {"nodes": []}}]}}}));
    quiet_github(&mut world);
    let pull = |number: u64,
                branch: &str,
                owner: &str,
                title: &str,
                body: &str,
                merged_at: &str| {
        json!({"number": number, "state": "closed", "title": title, "body": body, "merged_at": merged_at, "merge_commit_sha": null,
            "author_association": "NONE", "base": {"ref": "main", "sha": "0123456789abcdef0123456789abcdef01234567"}, "user": null,
            "head": {"sha": "0000000000000000000000000000000000000000", "ref": branch, "repo": {"full_name": format!("{owner}/repo"), "owner": {"login": owner, "type": "User"}}}})
    };
    let mut older_head = pull(
        1,
        "ken-1",
        "owner",
        "repair",
        "Closes KEN-1",
        "2026-10-01T00:00:00Z",
    );
    older_head["created_at"] = json!("2026-09-20T00:00:00Z");
    let mut newer_head = pull(6, "ken-1", "owner", "follow-up", "", "2026-10-01T00:00:00Z");
    newer_head["created_at"] = json!("2026-09-21T00:00:00Z");
    world.gh(
        &closed_page("owner/repo", 1),
        json!({"body": [
            pull(4, "other", "owner", "revert KEN-1", "", "2026-10-04T00:00:00Z"),
            pull(3, "ken-1", "fork", "fix(KEN-1): fork", "", "2026-10-03T00:00:00Z"),
            pull(2, "cloud-branch", "owner", "fix(KEN-1): repair", "", "2026-10-02T00:00:00Z"),
            older_head, newer_head,
            pull(5, "ken-1", "owner", "old", "", "2026-08-01T00:00:00Z"),
        ]}),
    );
    let clock = FakeClock::new();
    let settings = world.settings(&[]);
    let shared = Shared::default();
    let mut body =
        github::body(world.github_context(settings, Some(SINCE), &["owner/repo"], shared.clone()));
    let mut baseline = Baseline::default();
    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&first),
        vec![
            "EVENT merged 6 ken-1 owner/repo",
            "EVENT merged 1 ken-1 owner/repo",
            "EVENT merged 2 ken-1 owner/repo"
        ],
        "the released watch's recorded answer"
    );
    assert_eq!(
        baseline.get("merged", "KEN-1"),
        Some("owner/repo#6@1790812800 owner/repo#1@1790812800 owner/repo#2@1790899200")
    );
    let calls = world.gh_calls();
    assert_eq!(
        calls.iter().filter(|c| c.contains("search/issues")).count(),
        0,
        "{calls:?}"
    );
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.contains("pulls?state=closed"))
            .count(),
        1,
        "{calls:?}"
    );
    let second = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert_eq!(
        rendered(&second),
        Vec::<String>::new(),
        "a standing key prints nothing"
    );
    assert_eq!(
        shared
            .lock()
            .unwrap()
            .github
            .as_ref()
            .unwrap()
            .merged
            .get("KEN-1"),
        Some(&vec![
            "owner/repo#6".to_owned(),
            "owner/repo#1".to_owned(),
            "owner/repo#2".to_owned()
        ])
    );
}

/// The tracker duty's terminal close hits the shared search quota. The
/// GitHub duty then publishes every merge and the independent audit line.
#[test]
fn a_github_pass_keeps_merge_and_audit_lines_with_search_quota_spent() {
    let count = |item_count| {
        let mut world = World::new();
        quiet_github(&mut world);
        let mut lanes: Vec<_> = (1..=item_count)
            .map(|n| {
                json!({
                    "item": format!("KEN-{n}"), "tracker": "linear", "repo": "owner/repo",
                    "harness": "claude", "status": "stopped", "mail_root": format!("/w/KEN-{n}"),
                })
            })
            .collect();
        lanes[0] = cycle_lane(&world, false);
        world.write_fleet(&json!({"issue_id": "oversee", "lanes": lanes}));
        world.linear("statuses list", statuses());
        world.linear("issues list", json!({"body": []}));
        let nodes: Vec<_> = (1..=item_count).map(|n| json!({
            "identifier": format!("KEN-{n}"),
            "state": {"type": if n == 1 { "completed" } else { "started" }},
            "description": "## Done when\n- [x] Done\n  Evidence: yes\n", "children": {"nodes": []},
        })).collect();
        world.linear(
            "issues bulk-get",
            json!({"body": {"issues": {"nodes": nodes}}}),
        );
        world.gh(
            "repos/owner/repo/pulls?state=closed&head=owner%3Aken-1&per_page=100&page=1",
            json!({"body": []}),
        );
        world.gh(
            "search/issues?q=repo%3Aowner%2Frepo%20is%3Apr%20is%3Amerged%20%22KEN-1%22%20in%3Atitle%2Cbody%20merged%3A%3E%3D2026-08-15T09%3A00%3A00Z&per_page=100&page=1",
            json!({"exit": 1, "stderr": "gh: API rate limit exceeded for installation ID 123 (HTTP 403)"}),
        );
        world.gh("graphql number=1 cursor=", json!({"exit": 1, "stderr": "gh: API rate limit exceeded for installation ID 123 (HTTP 403)"}));
        installed_cycle_recorder(&world);
        let mut first: Vec<_> = (1000..1100)
            .map(|n| {
                let mut pull = merged_pull(n, "unrelated");
                pull["updated_at"] = json!("2026-10-01T00:00:00Z");
                pull
            })
            .collect();
        for (index, cell) in first.iter_mut().take(item_count - 1).enumerate() {
            let number = index as u64 + 1;
            let mut pull = merged_pull(number, &format!("ken-{number}"));
            pull["updated_at"] = json!("2026-10-01T00:00:00Z");
            *cell = pull;
        }
        // Editing an old merge changes its update order, without changing its merge date.
        first.last_mut().unwrap()["merged_at"] = json!("2026-07-31T00:00:00Z");
        world.gh(&closed_page("owner/repo", 1), json!({"body": first}));
        world.gh(
            &closed_page("owner/repo", 2),
            json!({"body": [
                merged_pull(item_count as u64, &format!("ken-{item_count}"))
            ]}),
        );
        world.gh(
            "repos/owner/repo/issues?state=open&per_page=100&page=1",
            json!({"body": [
                {"number": 501, "state": "open", "title": "outside issue", "body": null,
                "created_at": "2026-09-20T00:00:00Z", "user": null, "author_association": "NONE"}
            ]}),
        );
        let mut baseline = Baseline::default();
        let clock = FakeClock::new();
        let ctx = world.context(world.settings(&[]), Some(SINCE));
        let shared = ctx.shared.clone();
        let mut tracker = tracker::body(ctx);
        pass(&mut tracker, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
        let held = baseline.get(tracker::TERMINAL_CLOSE_ROW, "KEN-1");
        let before = world.gh_calls();
        assert!(
            held.is_some_and(|row| row.starts_with("held|"))
                && before
                    .iter()
                    .any(|call| call.contains("-F number=1 -f gate=")),
            "held={held:?} calls={before:?}"
        );
        assert_eq!(
            before
                .iter()
                .filter(|c| c.contains("search/issues"))
                .count(),
            0,
            "{before:?}"
        );
        let mut body = github::body(world.github_context(
            world.settings(&[]),
            Some(SINCE),
            &["owner/repo"],
            shared,
        ));
        let result = pass_as(
            Duty::GitHub,
            &mut body,
            &mut baseline,
            &clock,
            SINCE_EPOCH + 1000,
        )
        .unwrap();
        let mut expected: Vec<_> = (1..=item_count)
            .map(|n| format!("EVENT merged {n} ken-{n} owner/repo"))
            .collect();
        expected
            .push("EVENT outside-contribution owner/repo#501 kind=issue author=ghost".to_owned());
        assert_eq!(rendered(&result), expected);
        let calls = world.gh_calls();
        let calls = &calls[before.len()..];
        let closed: Vec<_> = calls
            .iter()
            .filter(|c| c.contains("pulls?state=closed"))
            .collect();
        assert_eq!(closed.len(), 2, "{calls:?}");
        assert!(
            calls.iter().all(|call| !call.contains("search/issues")),
            "{calls:?}"
        );
        calls.len()
    };
    assert_eq!(count(1), count(48));
}

#[test]
fn unread_closed_history_keeps_confirmed_merges_and_independent_reads() {
    for (case, malformed, expected_reads) in [("cap", false, 100), ("malformed", true, 2)] {
        let mut world = World::new();
        for repo in ["owner/repo", "other/repo"] {
            quiet_audits(&mut world, repo);
        }
        world.write_fleet(&json!({"issue_id": "oversee", "lanes": [
            {"item": "KEN-1", "repo": "owner/repo", "status": "stopped"},
            {"item": "KEN-2", "repo": "other/repo", "status": "stopped"},
            {"item": "KEN-3", "repo": "owner/repo", "status": "stopped"},
            {"item": "KEN-7", "repo": "owner/repo", "status": "done", "cycle": {"repo": "owner/repo", "pr": 7}},
            {"item": "KEN-8", "repo": "owner/repo", "status": "done", "cycle": {"repo": "owner/repo", "pr": 8}}
        ]}));
        let mut other = merged_pull(2, "ken-2");
        other["head"]["repo"] =
            json!({"full_name": "other/repo", "owner": {"login": "other", "type": "User"}});
        world.gh(&closed_page("other/repo", 1), json!({"body": [other]}));
        let audit = json!({"number": 501, "state": "open", "title": "outside issue", "body": null,
            "created_at": "2026-09-20T00:00:00Z", "user": null, "author_association": "NONE"});
        world.gh(
            "repos/owner/repo/issues?state=open&per_page=100&page=1",
            json!({"body": [audit]}),
        );
        world.gh(
            "repos/owner/repo/pulls/8",
            json!({"body": merged_pull(8, "other-branch")}),
        );
        let mut full: Vec<_> = (1000..1100).map(|n| merged_pull(n, "unrelated")).collect();
        full[0] = merged_pull(1, "ken-1");
        full[1] = merged_pull(7, "other-branch");
        world.gh(&closed_page("owner/repo", 1), json!({"body": full}));
        world.gh(
            &closed_page("owner/repo", 2),
            json!({"body": [{"number": 2}]}),
        );

        let shared = Shared::default();
        shared.lock().unwrap().tracker = Some(tracker::TrackerInventory {
            verifying: ["KEN-7", "KEN-8"]
                .into_iter()
                .map(|id| tracker::VerifyingItem {
                    id: id.to_owned(),
                    created_at: "2026-08-15T00:00:00Z".to_owned(),
                    description: String::new(),
                    priority: "-".to_owned(),
                    container: false,
                    blocked_by_open: Vec::new(),
                })
                .collect(),
            ..tracker::TrackerInventory::default()
        });
        let mut ctx = world.github_context(
            world.settings(&[]),
            None,
            &["owner/repo", "other/repo"],
            shared.clone(),
        );
        let closed_calls = world.dir.path().join("closed-pages.log");
        if !malformed {
            let wrapper = world.dir.path().join("gh-history");
            // Generate full, disjoint later pages without writing a large reply map.
            let later = world.dir.path().join("history-page.json");
            let unrelated: Vec<_> = (1000..1100).map(|n| merged_pull(n, "unrelated")).collect();
            std::fs::write(&later, json!(unrelated).to_string()).unwrap();
            write_executable(
                &wrapper,
                format!(
                    r#"#!/bin/sh
case "${{2-}}" in
  'repos/owner/repo/pulls?state=closed&sort=updated&direction=desc&per_page=100&page='*)
    page=${{2##*page=}}
    echo "$page" >> '{closed_calls}'
    if [ "$page" -gt 1 ]; then
      exec jq --argjson page "$page" 'to_entries | map(.value | .number += 10000 * $page)' '{later}'
    fi
  ;;
esac
exec '{gh}' "$@"
"#,
                    closed_calls = closed_calls.display(),
                    later = later.display(),
                    gh = ctx.gh.display()
                ),
            );
            ctx.gh = wrapper;
        }
        let mut baseline = Baseline::default();
        baseline.apply(set(
            github::MERGED_ROW,
            "KEN-3",
            "owner/repo#30@1790812800 other/repo#31@1790812800",
        ));
        let mut body = github::body(ctx);
        let result = pass_as(
            Duty::GitHub,
            &mut body,
            &mut baseline,
            &FakeClock::new(),
            SINCE_EPOCH + 1000,
        )
        .unwrap();
        assert_eq!(
            rendered(&result),
            [
                "EVENT merged 1 ken-1 owner/repo",
                "EVENT merged 2 ken-2 other/repo",
                "EVENT outside-contribution owner/repo#501 kind=issue author=ghost",
            ],
            "{case}"
        );
        let expected = if malformed {
            "github-response-invalid"
        } else {
            "github-capped"
        };
        assert!(
            result
                .failed
                .is_some_and(|cause| cause.starts_with(&format!("refused {expected}:"))),
            "{case}"
        );
        assert_eq!(
            baseline.get(github::MERGED_ROW, "KEN-3"),
            Some("owner/repo#30@1790812800 history-unread"),
            "{case}"
        );
        assert!(
            baseline
                .get(github::MERGED_ROW, "KEN-1")
                .unwrap()
                .ends_with(" history-unread"),
            "{case}"
        );
        let latest = shared.lock().unwrap();
        let merged = &latest.github.as_ref().unwrap().merged;
        assert_eq!(
            merged.get("KEN-7"),
            Some(&vec!["owner/repo#7".to_owned()]),
            "{case}"
        );
        assert_eq!(
            merged.get("KEN-8"),
            Some(&vec!["owner/repo#8".to_owned()]),
            "{case}"
        );
        let calls = world.gh_calls();
        assert!(
            !calls
                .iter()
                .any(|call| call == "api repos/owner/repo/pulls/7"),
            "{calls:?}"
        );
        assert_eq!(
            calls
                .iter()
                .filter(|call| *call == "api repos/owner/repo/pulls/8")
                .count(),
            1,
            "{calls:?}"
        );
        if malformed {
            assert_eq!(
                calls
                    .iter()
                    .filter(|call| call.contains("owner/repo/pulls?state=closed"))
                    .count(),
                expected_reads,
                "{calls:?}"
            );
        } else {
            let numbers: Vec<_> = (1..=expected_reads).map(|page| page.to_string()).collect();
            assert_eq!(lines(&closed_calls), numbers);
        }
    }
}

#[test]
fn dependency_relaunches_share_candidate_pages() {
    if !isolated_row("dependency_relaunches_share_candidate_pages") {
        return;
    }
    for (count, unread) in [
        (1, None),
        (48, None),
        (1, Some("closed")),
        (1, Some("open")),
    ] {
        let mut world = World::new();
        quiet_github(&mut world);
        let lanes: Vec<_> = (1..=count)
            .map(|n| {
                json!({
                    "item": format!("KEN-{n}"), "status": "running", "repo": "owner/repo",
                    "session_since": "2026-09-20T11:15:00Z",
                    "pending_pr": {"until_pr": 999, "repo": "owner/repo", "head": "old"},
                })
            })
            .collect();
        world.write_fleet(&json!({"issue_id": "oversee", "lanes": lanes}));
        world.gh(
            "repos/owner/repo/pulls/999",
            json!({"body": merged_pull(999, "dependency")}),
        );
        let mut open = merged_pull(100, "ken-1");
        open["state"] = json!("open");
        open["merged_at"] = Value::Null;
        open["author_association"] = json!("OWNER");
        const OPEN: &str = "repos/owner/repo/pulls?state=open&per_page=100&page=1";
        let second = closed_page("owner/repo", 2);
        match unread {
            Some("open") => {
                world.gh(OPEN, json!({"exit": 1, "stderr": "gh: HTTP 502"}));
                world.gh("repos/owner/repo/issues?state=open&per_page=100&page=1", json!({"body": [
                    {"number": 501, "state": "open", "title": "outside issue", "body": null,
                     "created_at": "2026-09-20T00:00:00Z", "user": null, "author_association": "NONE"}
                ]}));
            }
            Some("closed") => {
                world.gh(&second, json!({"exit": 1, "stderr": "gh: HTTP 502"}));
            }
            None => {
                let mut outsider = merged_pull(200, "outside-change");
                outsider["state"] = json!("open");
                outsider["merged_at"] = Value::Null;
                outsider["user"] = json!({"login": "fixture-visitor", "type": "User"});
                world.gh(
                    "repos/owner/repo/collaborators/fixture-visitor/permission",
                    json!({"exit": 1, "stderr": "gh: HTTP 404"}),
                );
                world.gh(OPEN, json!({"body": [open, outsider]}));
            }
            Some(other) => panic!("unknown fixture case {other}"),
        }
        let mut closed: Vec<_> = (1..=count)
            .map(|n| merged_pull(n, &format!("ken-{n}")))
            .collect();
        if unread == Some("closed") {
            closed.extend((101..200).map(|n| merged_pull(n, "other")));
        }
        world.gh(&closed_page("owner/repo", 1), json!({"body": closed}));
        let settings = world.settings(&[]);
        let mut body =
            github::body(world.github_context(settings, None, &["owner/repo"], Shared::default()));
        let mut baseline = Baseline::default();
        baseline.apply(set("outside-contribution", "owner/repo#300", "pr old-head"));
        let original_pending = world.fleet()["lanes"][0]["pending_pr"].clone();
        let result = pass_as(
            Duty::GitHub,
            &mut body,
            &mut baseline,
            &FakeClock::new(),
            SINCE_EPOCH + 1000,
        )
        .unwrap();
        if let Some(unread) = unread {
            let cause = result.failed.as_deref().unwrap();
            let path = if unread == "open" { OPEN } else { &second };
            assert!(
                cause.contains(path) && cause.contains("HTTP 502"),
                "{cause}"
            );
            assert_eq!(world.fleet()["lanes"][0]["pending_pr"], original_pending);
            if unread == "open" {
                assert_eq!(
                    rendered(&result),
                    ["EVENT outside-contribution owner/repo#501 kind=issue author=ghost"]
                );
                assert_eq!(
                    baseline.get("outside-contribution", "owner/repo#300"),
                    Some("pr old-head")
                );
            } else {
                assert!(result.events.is_empty(), "{:?}", rendered(&result));
            }
            assert_eq!(
                world
                    .gh_calls()
                    .iter()
                    .filter(|call| call.contains(OPEN))
                    .count(),
                1
            );
            continue;
        }
        assert!(result.failed.is_none(), "{:?}", result.failed);
        let mut expected: Vec<_> = (2..=count)
            .map(|n| format!("EVENT merged {n} ken-{n} owner/repo"))
            .collect();
        let head = "0".repeat(40);
        expected.push(format!(
            "EVENT outside-contribution owner/repo#200 kind=pr author=fixture-visitor head={head}"
        ));
        assert_eq!(rendered(&result), expected);
        let saved = world.fleet();
        assert_eq!(saved["lanes"][0]["pending_pr"]["pr"], 100);
        for n in 2..=count {
            assert_eq!(saved["lanes"][n as usize - 1]["pending_pr"]["pr"], n);
        }
        let calls = world.gh_calls();
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.contains("/pulls?state=closed"))
                .count(),
            1,
            "{calls:?}"
        );
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.contains("/pulls?state=open"))
                .count(),
            1,
            "{calls:?}"
        );
        assert!(
            calls
                .iter()
                .all(|call| !call.contains("search/issues") && !call.contains("&head=")),
            "{calls:?}"
        );
    }
}

#[test]
fn recorded_only_verifying_landings_start_one_shared_list() {
    for (count, mixed) in [(1, false), (48, false), (3, true)] {
        let mut world = World::new();
        quiet_github(&mut world);
        let lanes: Vec<_> = (1..=count)
            .map(|n| {
                json!({
                    "item": format!("KEN-{n}"), "repo": "owner/repo", "status": "done",
                    "cycle": {"repo": "owner/repo", "pr": n},
                })
            })
            .collect();
        world.write_fleet(&json!({"issue_id": "oversee", "lanes": lanes}));
        let mut page: Vec<_> = (1..=count).map(|n| merged_pull(n, "unrelated")).collect();
        for row in &page {
            world.gh(
                &format!("repos/owner/repo/pulls/{}", row["number"]),
                json!({"body": row}),
            );
        }
        if mixed {
            page[0]["merged_at"] = Value::Null;
            page.pop();
            world.gh(
                "repos/owner/repo/pulls/1",
                json!({"exit": 1, "stderr": "gh: HTTP 502"}),
            );
        }
        page.extend((page.len() as u64..100).map(|n| merged_pull(1000 + n, "other")));
        world.gh(&closed_page("owner/repo", 1), json!({"body": page}));
        let shared = Shared::default();
        shared.lock().unwrap().tracker = Some(tracker::TrackerInventory {
            verifying: (1..=count)
                .map(|n| tracker::VerifyingItem {
                    id: format!("KEN-{n}"),
                    created_at: "2026-08-15T00:00:00Z".to_owned(),
                    description: String::new(),
                    priority: "-".to_owned(),
                    container: false,
                    blocked_by_open: Vec::new(),
                })
                .collect(),
            ..tracker::TrackerInventory::default()
        });
        let ctx = world.github_context(world.settings(&[]), None, &["owner/repo"], shared.clone());
        let result = pass_as(
            Duty::GitHub,
            &mut github::body(ctx),
            &mut Baseline::default(),
            &FakeClock::new(),
            SINCE_EPOCH + 1000,
        )
        .unwrap();
        assert!(result.failed.is_none(), "{:?}", result.failed);
        let latest = shared.lock().unwrap();
        let inventory = latest.github.as_ref().unwrap();
        assert!(inventory.merge_unread.is_empty());
        for n in 1..=count {
            let item = format!("KEN-{n}");
            if mixed && n == 1 {
                assert!(!inventory.merged.contains_key(&item));
            } else {
                assert_eq!(inventory.merged[&item], [format!("owner/repo#{n}")]);
            }
        }
        let calls = world.gh_calls();
        let reads: Vec<_> = calls
            .iter()
            .filter(|call| call.contains("/pulls?state=closed") || call.contains("/pulls/"))
            .map(String::as_str)
            .collect();
        let mut expected = vec![format!("api {}", closed_page("owner/repo", 1))];
        if mixed {
            expected.push("api repos/owner/repo/pulls/3".to_owned());
        }
        assert_eq!(reads, expected, "{calls:?}");
    }
}

/// The Verifying items no live lane carries, through the real tracker,
/// GitHub and verification duties over the `gh` fixture: a bundle child
/// named only by its parent pull request's indented `Closes` line is found
/// by the key search floored at its creation, a prose mention passed over;
/// an item whose lane closed is read by the number and repository its cycle
/// recorded, with no search for it, and so is an item joined to that lane.
/// Each joins the merged index with no
/// `merged` line or row, and its box counts from that merge.
#[test]
fn a_verifying_item_no_live_lane_carries_reads_its_landing() {
    const NOW: u64 = 1_790_899_201;
    const BOX: &str = "## Done when\n- [ ] Post-merge: Read health; Where: service; Why after merge: live release; Deadline: +72h";
    let mut world = World::new();
    world.write_fleet(&json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [{"item": "KEN-1", "tracker": "linear", "repo": "owner/repo", "status": "running"},
        {"item": "KEN-3", "tracker": "linear", "repo": "owner/repo", "harness": "claude", "window": null, "host": null,
            "mail_root": "/w/KEN-3", "launched_at": "2026-09-20T00:00:00Z", "status": "done",
            "cycle": {"pr": 7, "repo": "Owner/Repo"},
            "carried": [{"item": "KEN-4", "tracker": "linear", "at": "2026-09-20T01:00:00Z"}]}]}));
    world.linear("statuses list", statuses());
    let verifying = |id: &str| {
        let mut item = item(
            id,
            "2026-09-20T00:00:00Z",
            "Verifying",
            "started",
            json!(1),
            &[],
        );
        item["description"] = json!(BOX);
        item
    };
    world.linear(
        "issues list",
        json!({"body": [verifying("KEN-1"), verifying("KEN-2"), verifying("KEN-3"), verifying("KEN-4")]}),
    );
    world.linear(
        "issues bulk-get",
        json!({"body": {"issues": {"nodes": [
            {"identifier": "KEN-1", "state": {"type": "started"}, "children": {"nodes": []}},
            {"identifier": "KEN-2", "state": {"type": "started"}, "children": {"nodes": []}},
            {"identifier": "KEN-3", "state": {"type": "started"}, "children": {"nodes": []}},
            {"identifier": "KEN-4", "state": {"type": "started"}, "children": {"nodes": []}}
        ]}}}),
    );
    quiet_github(&mut world);
    let pull = |number: u64, branch: &str, title: &str, body: &str, merged_at: &str| {
        json!({"body": {"number": number, "state": "closed", "title": title, "body": body, "merged_at": merged_at, "merge_commit_sha": null,
            "author_association": "NONE", "base": {"ref": "main", "sha": "0123456789abcdef0123456789abcdef01234567"}, "user": null,
            "head": {"sha": "0000000000000000000000000000000000000000", "ref": branch, "repo": {"full_name": "owner/repo", "owner": {"login": "owner", "type": "User"}}}}})
    };
    let parent = pull(
        9,
        "ken-1",
        "feat(KEN-1): bundle",
        "## Completed Issues\n  - Closes KEN-2 - child\n",
        "2026-10-01T00:00:00Z",
    );
    let note = pull(
        8,
        "claude/notes",
        "chore: notes",
        "Follow-up to KEN-2.",
        "2026-10-01T06:00:00Z",
    );
    let recorded = pull(7, "claude/descriptive", "work", "", "2026-09-30T00:00:00Z");
    let first = pull(10, "ken-1", "work", "", "2026-10-02T00:00:00Z");
    let mut page: Vec<_> = (1000..1100)
        .map(|n| {
            let mut pull = merged_pull(n, "unrelated");
            pull["updated_at"] = json!("2026-10-01T00:30:00Z");
            pull
        })
        .collect();
    page[0] = first["body"].clone();
    page[0]["updated_at"] = json!("2026-10-02T00:00:00Z");
    page[1] = note["body"].clone();
    page[1]["updated_at"] = json!("2026-10-01T06:00:00Z");
    world.gh(&closed_page("owner/repo", 1), json!({"body": page}));
    world.gh(
        &closed_page("owner/repo", 2),
        json!({"body": [parent["body"], recorded["body"]]}),
    );
    world.gh("repos/owner/repo/pulls/9", parent.clone());
    world.gh("repos/owner/repo/pulls/7", recorded);
    world.gh("repos/owner/repo/pulls/10", first);
    let clock = FakeClock::new();
    let settings = world.settings(&[]);
    let ctx = world.context(settings.clone(), None);
    let shared = ctx.shared.clone();
    let mut tracker = tracker::body(ctx);
    let mut github_context =
        world.github_context(settings.clone(), None, &["owner/repo"], shared.clone());
    github_context.since = agent_runtime::clock::epoch_secs("2026-10-01T01:00:00Z");
    let mut github = github::body(github_context);
    let lines_slot = verifying::Lines::default();
    let mut verification = verifying::body(verifying::Context {
        settings: settings.clone(),
        gh: world.dir.path().join("gh"),
        shared: shared.clone(),
        lines: lines_slot.clone(),
    });
    let mut baseline = Baseline::default();
    pass(&mut tracker, &mut baseline, &clock, NOW).unwrap();
    let read = pass_as(Duty::GitHub, &mut github, &mut baseline, &clock, NOW).unwrap();
    assert_eq!(rendered(&read), ["EVENT merged 10 ken-1 owner/repo"]);
    assert_eq!(baseline.identities(github::MERGED_ROW), ["KEN-1"]);
    let merged = shared
        .lock()
        .unwrap()
        .github
        .as_ref()
        .unwrap()
        .merged
        .clone();
    assert_eq!(
        (
            merged.get("KEN-2"),
            merged.get("KEN-3"),
            merged.get("KEN-4")
        ),
        (
            Some(&vec!["owner/repo#9".to_owned()]),
            Some(&vec!["owner/repo#7".to_owned()]),
            Some(&vec!["owner/repo#7".to_owned()])
        ),
        "the joined KEN-4 lands with its lane's pull request: {merged:?}"
    );
    let calls = world.gh_calls();
    let pages: Vec<_> = calls
        .iter()
        .filter(|call| call.contains("pulls?state=closed"))
        .collect();
    assert_eq!(pages.len(), 2, "{calls:?}");
    for (index, call) in pages.iter().enumerate() {
        assert!(
            call.contains(&closed_page("owner/repo", index + 1)),
            "{call}"
        );
    }
    assert!(
        calls.iter().all(|call| !call.contains("search/issues")),
        "{calls:?}"
    );
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        NOW,
    )
    .unwrap();
    let said = lines_slot.lock().unwrap().clone();
    // The deadline counts 72 hours from each merge.
    for (id, deadline) in [
        ("KEN-2", "2026-10-04T00:00:00Z"),
        ("KEN-3", "2026-10-03T00:00:00Z"),
    ] {
        assert!(
            said.iter()
                .any(|l| l.starts_with(&format!("verifying {id} box=1 "))
                    && l.contains(&format!(" deadline={deadline} "))),
            "{id}: {said:?}"
        );
    }

    // Start the watch without a floor. The visible carried and uncarried
    // merges cannot settle their latest-merge boxes when page two fails.
    page[2] = parent["body"].clone();
    page[2]["updated_at"] = json!("2026-10-01T00:45:00Z");
    world.gh(&closed_page("owner/repo", 1), json!({"body": page}));
    world.gh(
        &closed_page("owner/repo", 2),
        json!({"exit": 1, "stderr": "gh: HTTP 502"}),
    );
    let mut github =
        github::body(world.github_context(settings, None, &["owner/repo"], shared.clone()));
    let read = pass_as(Duty::GitHub, &mut github, &mut baseline, &clock, NOW + 60).unwrap();
    assert!(read.failed.is_some_and(|cause| cause.contains("HTTP 502")));
    {
        let latest = shared.lock().unwrap();
        let inventory = latest.github.as_ref().unwrap();
        assert_eq!(
            inventory.merge_unread,
            ["KEN-1".to_owned(), "KEN-2".to_owned()].into()
        );
        assert_eq!(inventory.merged["KEN-1"], ["owner/repo#10", "owner/repo#9"]);
        assert_eq!(inventory.merged["KEN-2"], ["owner/repo#9"]);
        assert_eq!(inventory.merged["KEN-3"], ["owner/repo#7"]);
    }
    let prior = "box=1 deadline=2026-10-04T00:00:00Z read=met";
    baseline.apply(set(verifying::DEADLINE_ROW, "KEN-2", prior));
    let before = world.gh_calls().len();
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        NOW + 60,
    )
    .unwrap();
    assert_eq!(baseline.get(verifying::DEADLINE_ROW, "KEN-2"), Some(prior));
    let said = lines_slot.lock().unwrap();
    assert!(
        said.iter()
            .any(|line| line.starts_with("verifying KEN-3 box=1 ")),
        "{said:?}"
    );
    assert_eq!(
        said.iter()
            .map(String::as_str)
            .filter(
                |line| line.starts_with("verifying KEN-1 ") || line.starts_with("verifying KEN-2 ")
            )
            .collect::<Vec<_>>(),
        [
            "verifying KEN-1 invalid cause=verifying-merge-unread latest merge history is incomplete",
            "verifying KEN-2 invalid cause=verifying-merge-unread latest merge history is incomplete",
        ],
        "{said:?}"
    );
    assert!(
        world.gh_calls()[before..]
            .iter()
            .all(|call| !call.contains("/pulls/9") && !call.contains("/pulls/10"))
    );
}

/// A stopped lane whose item is Done with every box checked gets one
/// `close-owned-resources` request, its line prints and the record reads
/// done; one whose item is Done with an open box stays open; a canceled one
/// closes; a refused close prints its line and is held under its key. A
/// reading lane stays out of the tracker batch so the other items can close,
/// and so does a record keyed outside the tracker's forms, named once a pass.
#[test]
fn a_terminal_item_with_no_recorded_close_gets_one_close_request() {
    let lane = |item: &str| {
        json!({"item": item, "tracker": "linear", "repo": "owner/repo", "harness": "codex", "window": null, "host": null,
            "mail_root": "/srv/lane/x", "status": "stopped", "session_since": "2026-10-09T00:00:00Z"})
    };
    let reading_lane = |item| {
        let mut record = lane(item);
        record.as_object_mut().unwrap().remove("tracker");
        record
    };
    let mut world = World::new();
    world.write_fleet(
        &json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [lane("KEN-1"), lane("KEN-2"), lane("KEN-3"), lane("KEN-4"), lane("KEN-5"),
            reading_lane("verify-KEN-1-box-1"),
            reading_lane("verify-gh-e4f602fb1d01f06eb268feb7e179579ccbdac5ec-1-box-1"),
            reading_lane("X-1-review")]}),
    );
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": []}));
    let open_box = "Intro\n\n## Done when\n- [x] Branch\n  Evidence: yes\n- [ ] Post-merge: Read release; Where: feed; Why after merge: publish; Trigger: release owner/repo v*; Deadline: +24h\n";
    let legacy = "- [ ] Legacy outside box\n\n## Done when\n- [x] Branch\n  Evidence: yes\n\n**Supersedes**:\n- KEN-6 (at-completion): Replaced scope";
    world.linear("issues bulk-get", json!({"body": {"issues": {"nodes": [
        {"identifier": "KEN-1", "state": {"type": "completed"}, "description": "## Done when\n- [x] Done\n", "children": {"nodes": []}},
        {"identifier": "KEN-2", "state": {"type": "completed"}, "description": open_box, "children": {"nodes": []}},
        {"identifier": "KEN-3", "state": {"type": "canceled"}, "description": null, "children": {"nodes": []}},
        {"identifier": "KEN-4", "state": {"type": "started"}, "description": "", "children": {"nodes": []}},
        {"identifier": "KEN-5", "state": {"type": "completed"}, "description": legacy, "children": {"nodes": []}}
    ]}}}));
    quiet_github(&mut world);
    // The head lists and searches of the four items answer nothing.
    for item in ["KEN-1", "KEN-2", "KEN-3", "KEN-4", "KEN-5"] {
        let branch = item.to_ascii_lowercase();
        world.gh(
            &format!(
                "repos/owner/repo/pulls?state=closed&head=owner%3A{branch}&per_page=100&page=1"
            ),
            json!({"body": []}),
        );
        let q = format!(
            "search/issues?q=repo%3Aowner%2Frepo%20is%3Apr%20is%3Amerged%20%22{item}%22%20in%3Atitle%2Cbody&per_page=100&page=1"
        );
        world.gh(
            &q,
            json!({"body": {"total_count": 0, "incomplete_results": false, "items": []}}),
        );
    }
    let clock = FakeClock::new();
    let settings = world.settings(&[]);
    let mut body = tracker::body(world.context(settings, None));
    let mut baseline = Baseline::default();
    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&first),
        vec!["EVENT lane-closed KEN-1", "EVENT lane-closed KEN-3"],
        "Done with every box checked and Canceled close; an open box and a started item stay"
    );
    assert_eq!(
        world
            .linear_calls()
            .iter()
            .find(|c| c.starts_with("issues bulk-get"))
            .map(String::as_str),
        Some("issues bulk-get KEN-1 KEN-2 KEN-3 KEN-4 KEN-5 --format=raw"),
        "the record the tracker refuses stays out of the batch"
    );
    assert_eq!(
        first.failed.as_deref(),
        Some("lane-close-failed item=X-1-review cause=key-not-issue")
    );
    let status = |fleet: &Value, item: &str| {
        fleet["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["item"] == item)
            .unwrap()["status"]
            .clone()
    };
    let fleet = world.fleet();
    assert_eq!(status(&fleet, "KEN-1"), "done");
    assert_eq!(status(&fleet, "KEN-3"), "done");
    assert_eq!(status(&fleet, "KEN-2"), "stopped");
    assert_eq!(status(&fleet, "KEN-4"), "stopped");
    assert_eq!(status(&fleet, "KEN-5"), "stopped");
    assert_eq!(status(&fleet, "X-1-review"), "stopped");
    assert!(
        world
            .linear_calls()
            .iter()
            .all(|call| !call.contains("--retry-supersession"))
    );
    let closes = fleet["intents"].as_array().map_or(0, |i| {
        i.iter().filter(|x| x["op"] == "close-resources").count()
    });
    assert_eq!(closes, 2, "one request per ended item: {fleet}");
    assert_eq!(baseline.get(tracker::TERMINAL_CLOSE_ROW, "KEN-1"), None);
    // The second pass: the closed lanes are no candidates, the open ones
    // are read again and still stay; no second request.
    let done_when_calls = |w: &World| {
        w.linear_calls()
            .iter()
            .filter(|c| c.starts_with("done-when parse"))
            .count()
    };
    assert_eq!(done_when_calls(&world), 3, "one parse per completed item");
    let second = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert_eq!(rendered(&second), Vec::<String>::new());
    let fleet = world.fleet();
    let closes = fleet["intents"].as_array().map_or(0, |i| {
        i.iter().filter(|x| x["op"] == "close-resources").count()
    });
    assert_eq!(closes, 2, "no second request");
    assert_eq!(
        world
            .linear_calls()
            .iter()
            .rfind(|c| c.starts_with("issues bulk-get"))
            .map(String::as_str),
        Some("issues bulk-get KEN-2 KEN-4 KEN-5 --format=raw"),
        "the second pass reads only the lanes still open"
    );
    // A refused close: the mailbox the close asks for unanswered asks
    // refuses, the line prints, the row holds it, the next pass asks again
    // only once the key moves.
    let settings = world.settings(&[]);
    world.linear("issues bulk-get", json!({"body": {"issues": {"nodes": [
        {"identifier": "KEN-2", "state": {"type": "canceled"}, "description": open_box, "children": {"nodes": []}},
        {"identifier": "KEN-4", "state": {"type": "started"}, "description": "", "children": {"nodes": []}},
        {"identifier": "KEN-5", "state": {"type": "completed"}, "description": legacy, "children": {"nodes": []}}
    ]}}}));
    let mut body = tracker::body(world.context(settings, None));
    // The store cannot land the close's write: the state directory admits
    // no new file, so the request is refused where it would persist. The
    // guard gives the mode back however the row ends, so the temporary
    // directory stays removable.
    struct Writable<'a>(&'a Path);
    impl Drop for Writable<'_> {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o755));
        }
    }
    std::fs::set_permissions(world.dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
    let writable = Writable(world.dir.path());
    let third = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1480).unwrap();
    assert_eq!(rendered(&third), vec!["EVENT lane-close-refused KEN-2"]);
    // The row keeps the refusal's cause after its key.
    let row = baseline
        .get(tracker::TERMINAL_CLOSE_ROW, "KEN-2")
        .unwrap_or_default();
    assert!(
        row.strip_prefix("canceled|2026-10-09T00:00:00Z|create-temp on ")
            .is_some_and(|cause| cause.ends_with("Permission denied (os error 13)")),
        "{row}"
    );
    let fourth = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1720).unwrap();
    assert_eq!(
        rendered(&fourth),
        Vec::<String>::new(),
        "a refused close is not asked again under the same key"
    );
    drop(writable);
    assert_eq!(
        world.fleet()["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["item"] == "KEN-2")
            .unwrap()["status"],
        "stopped"
    );
}

/// The orch, github and mailbox packages' scripts installed where the watch
/// runs its steps from (`<project>/.agents/skills/orch/scripts`), the
/// shipped script the in-process cycle recorder starts (the github skill's
/// `github.sh`) behind a wrapper of its name that starts it under the test
/// child's isolation: the world's `gh` fixture first on `PATH`, a fixture
/// token, a scratch home and git's ceiling at the temporary root, so no
/// checkout above the world is read and no real `gh` is reached. The
/// recorder's own `git` reads run in this process, so
/// the world's root holds a `.git` file git refuses (`invalid gitfile
/// format`), which ends its discovery there: no repository above the world
/// is read, fetched or written.
fn installed_cycle_recorder(world: &World) -> PathBuf {
    let skills = world.dir.path().join(".agents/skills");
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    for package in ["orch", "github", "mailbox"] {
        let dest = skills.join(package);
        std::fs::create_dir_all(&dest).unwrap();
        let out = program("cp")
            .arg("-R")
            .arg(repo.join(package).join("scripts"))
            .arg(&dest)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
    }
    std::fs::write(
        world.dir.path().join(".git"),
        "not a repository: git's discovery ends at the world\n",
    )
    .unwrap();
    let scripts = skills.join("orch/scripts");
    let root = std::env::temp_dir();
    let home = root.join("isolated-home");
    std::fs::create_dir_all(&home).unwrap();
    let wrapper = skills.join("github/scripts/github.sh");
    let shipped = wrapper.with_file_name("github.sh.shipped");
    std::fs::rename(&wrapper, &shipped).unwrap();
    write_executable(
        &wrapper,
        format!(
            "#!/bin/sh\nexec env -i PATH='{path}' LANG=C.UTF-8 TMPDIR='{root}' HOME='{home}' GIT_CEILING_DIRECTORIES='{ceiling}' GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GH_TOKEN=fixture-token bash '{shipped}' \"$@\"\n",
            path = tool_path(&[world.dir.path()]),
            root = root.display(),
            // The world's own `.git` ends discovery inside it; the
            // temporary root above it is the ceiling past that.
            ceiling = ceilings(&root).to_string_lossy(),
            home = home.display(),
            shipped = shipped.display(),
        ),
    );
    scripts
}

/// The lanes the cycle row's cases plant: a hosted parked lane as `main`
/// wrote one (only a hosted lane parks), its `host` the fixture provider and its `kind` the one the
/// provider declares, `ssh`, with `mail_root` its root on the host; or a
/// local stopped lane, as a keep-sandbox close leaves one. Both
/// carry the tier, the launch stamp and the repository `main`'s launch
/// recorded.
fn cycle_lane(world: &World, hosted: bool) -> Value {
    let mut lane = json!({"item": "KEN-1", "tracker": "linear", "repo": "owner/repo", "harness": "codex",
        "window": null, "tier": "small", "tier_inputs": {"estimate": 2, "delta": 40, "paths": 3},
        "launched_at": "2026-09-20T08:50:00Z", "session_since": "2026-09-20T08:50:00Z"});
    if hosted {
        let disk = world.dir.path().join("host-disk");
        std::fs::create_dir_all(&disk).unwrap();
        let provider = world.dir.path().join("provider");
        write_executable(
            &provider,
            format!(
                "#!/bin/bash\nexport LANE_HOST_STUB_LOG='{}' LANE_HOST_STUB_DIR='{}'\nexec '{}' \"$@\"\n",
                world.dir.path().join("provider.log").display(),
                disk.display(),
                orch_package().join("tests/fixtures/lane-host").display()
            ),
        );
        lane["host"] = json!(provider.display().to_string());
        lane["kind"] = json!("ssh");
        lane["mail_root"] = json!("/remote/KEN-1");
        lane["status"] = json!("parked");
        lane["parked"] =
            json!({"repo": "owner/repo", "pr": 7, "head": "h2", "at": "2026-09-20T11:30:00Z"});
    } else {
        let mail_root = world.dir.path().join("lane");
        std::fs::create_dir_all(&mail_root).unwrap();
        lane["host"] = json!(null);
        lane["kind"] = json!("local");
        lane["mail_root"] = json!(mail_root.display().to_string());
        lane["status"] = json!("stopped");
    }
    lane
}

fn dirty_close_checkout(world: &World, lane: &mut Value) -> PathBuf {
    let root = world.dir.path().canonicalize().unwrap();
    let repo = root.join("close-project");
    let worktree = root.join("dirty-lane");
    git_checkout(&repo);
    let git = |args: &[&str]| {
        let out = program("git")
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    };
    git(&["config", "gc.auto", "0"]);
    git(&["config", "maintenance.auto", "false"]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=t@t",
        "commit",
        "--allow-empty",
        "-qm",
        "base",
    ]);
    git(&["worktree", "add", "-qb", "lane", worktree.to_str().unwrap()]);
    std::fs::write(worktree.join("draft.txt"), "work in progress\n").unwrap();
    lane["mail_root"] = json!(worktree);
    lane["checkout_common"] = json!(repo.join(".git"));
    worktree
}

/// A merged pull request `number` of `owner/repo` in the shape the merged
/// index reads it.
fn merged_pull(number: u64, branch: &str) -> Value {
    json!({"number": number, "state": "closed", "title": "work", "body": "", "merged_at": "2026-09-20T11:20:00Z", "merge_commit_sha": null,
        "author_association": "NONE", "base": {"ref": "main", "sha": "0123456789abcdef0123456789abcdef01234567"}, "user": null,
        "head": {"sha": "0000000000000000000000000000000000000000", "ref": branch, "repo": {"full_name": "owner/repo", "owner": {"login": "owner", "type": "User"}}}})
}

/// pr-timeline's one GraphQL read of the merged pull request 7, its three
/// selections of `commits` planted under their arguments.
fn timeline_seven() -> Value {
    json!({"body": {"data": {"repository": {"pullRequest": {
        "number": 7, "state": "MERGED", "body": "", "createdAt": "2026-09-20T09:10:00Z", "mergedAt": "2026-09-20T11:20:00Z",
        "author": {"login": "lane-app"}, "headRefName": "", "headRepository": null,
        "mergeCommit": {"__typename": "Commit", "oid": "m1",
            "checkSuites": {"__typename": "CheckSuiteConnection", "pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": []}},
        "commits(first: 1)": {"nodes": [{"commit": {"authoredDate": "2026-09-20T09:00:00Z"}}]},
        "commits(last: 1)": {"nodes": [{"commit": {"__typename": "Commit", "oid": "h2", "committedDate": "2026-09-20T10:10:00Z",
            "status": {"context": {"state": "SUCCESS", "createdAt": "2026-09-20T10:25:00Z"}},
            "checkSuites": {"__typename": "CheckSuiteConnection", "pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": []}}}]},
        "commits(last: 100)": {"totalCount": 0, "nodes": []},
        "reviews": {"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": []},
        "timelineItems": {"pageInfo": {"hasNextPage": false}, "nodes": []}
    }}}}})
}

/// Through the real tracker duty, its cycle recorder and the real
/// `pr-timeline` over the `gh` fixture's GraphQL answer, and for a hosted
/// lane the runtime's provider call to the fixture provider, a table of cases:
///
/// - a hosted parked lane whose item ended at its merge, read ended before
///   the GitHub duty (which runs after the tracker on the shared cadence)
///   has written any `merged` row: the merge read finds its pull request,
///   the cycle is read before the close and written with it, its line said
///   and then `lane-closed`, the record carrying it and the fleet log its
///   row, and the next pass asks nothing;
/// - an earlier pull request's `merged` row standing, written by the
///   GitHub duty's pass before the merge that ended the item: the current
///   merge read finds the lane's own, and the row hides nothing;
/// - two merged pull requests on the item's branch, the lane's parked one
///   the second: that one is recorded, never the other;
/// - a held refused close whose record carries the cycle already: the pass
///   records nothing again and reads no timeline;
/// - a local stopped lane, its merge found in its repository;
/// - a stopped lane that keeps the closed, unmerged pull request from its
///   dependency wait, with a replacement merge heard by both duties;
/// - a released Linear lane, whose record names no `repo` (`main`'s launch
///   recorded none for it), read ended first: its merge is found in the
///   watch's `--repo` names, the repositories the GitHub duty reads;
/// - a hosted stopped lane holding a last notice no pass read: the close
///   reads it from the host before the provider's close and the duty says
///   it as its `lane-notice` line before the close's lines.
#[test]
fn an_ended_lanes_merge_cycle_is_recorded_before_its_close() {
    if !isolated_row("an_ended_lanes_merge_cycle_is_recorded_before_its_close") {
        return;
    }
    let seven: &[u64] = &[7];
    let both: &[u64] = &[5, 7];
    for (case, hosted, merged_row, pulls, cycle, held) in [
        (
            "the tracker reads it ended first",
            true,
            None,
            seven,
            false,
            false,
        ),
        (
            "an earlier pull request's row standing",
            true,
            Some("owner/repo#5"),
            both,
            false,
            false,
        ),
        ("two merged pull requests", true, None, both, false, false),
        (
            "a deferred notice after merge",
            true,
            None,
            seven,
            false,
            false,
        ),
        (
            "a manually closed deferred notice",
            true,
            None,
            seven,
            false,
            false,
        ),
        (
            "a held close, its cycle standing",
            true,
            Some("owner/repo#7"),
            seven,
            true,
            true,
        ),
        ("a local stopped lane", false, None, seven, false, false),
        (
            "a stopped lane's replacement",
            true,
            None,
            seven,
            false,
            false,
        ),
        (
            "a dependency-only park before wake",
            true,
            None,
            seven,
            false,
            false,
        ),
        (
            "a lane with no repo, read ended first",
            true,
            None,
            seven,
            false,
            false,
        ),
        (
            "a hosted stopped lane's last notice",
            true,
            None,
            seven,
            false,
            false,
        ),
    ] {
        let mut world = World::new();
        let mut lane = cycle_lane(&world, hosted);
        let dirty = (!hosted).then(|| dirty_close_checkout(&world, &mut lane));
        let replacement = case == "a stopped lane's replacement";
        let dependency_park = case == "a dependency-only park before wake";
        let pending = json!({"pr": 5, "repo": "owner/repo", "head": "old-head",
            "until_pr": 6, "until_repo": "owner/repo"});
        if replacement {
            // keep-sandbox stops the attempt with its pending row intact.
            lane["status"] = json!("stopped");
            lane.as_object_mut().unwrap().remove("parked");
            lane["pending_pr"] = pending.clone();
        }
        if dependency_park {
            lane["parked"] = json!({
                "repo": "owner/repo", "head": "the-parked-head", "until_pr": 6,
                "until_repo": "owner/repo", "at": "2026-09-20T10:00:00Z",
            });
        }
        let notice = case == "a hosted stopped lane's last notice";
        if notice {
            lane["status"] = json!("stopped");
            lane.as_object_mut().unwrap().remove("parked");
            let mailbox = world
                .dir
                .path()
                .join("host-disk/remote/KEN-1/tmp/lane-mail/KEN-1/to-overseer.jsonl");
            std::fs::create_dir_all(mailbox.parent().unwrap()).unwrap();
            std::fs::write(
                &mailbox,
                "{\"kind\":\"notice\",\"id\":\"n-last\",\"text\":\"result: done\"}\n",
            )
            .unwrap();
        }
        if cycle {
            lane["cycle"] = json!({"pr": 7, "item": "KEN-1"});
        }
        let unnamed = case.starts_with("a lane with no repo");
        if unnamed {
            lane["repo"] = json!(null);
        }
        world.write_fleet(
            &json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
            "lanes": [lane]}),
        );
        world.linear("statuses list", statuses());
        world.linear("issues list", json!({"body": []}));
        world.linear("issues bulk-get", json!({"body": {"issues": {"nodes": [
            {"identifier": "KEN-1", "state": {"type": "completed"}, "description": "## Done when\n- [x] Done\n  Evidence: yes\n", "children": {"nodes": []}}
        ]}}}));
        world.linear("graphql BoxItem", json!({"body": {"issue": {
            "description": "## Done when\n- [x] Done\n  Evidence: yes\n", "state": {"name": "Done", "type": "completed"}
        }}}));
        quiet_github(&mut world);
        // The merged index's reads of the item: its head branch's closed
        // pull requests, the case's merged ones, and its mentions, none.
        let listed: Vec<Value> = pulls.iter().map(|n| merged_pull(*n, "ken-1")).collect();
        world.gh(
            "repos/owner/repo/pulls?state=closed&head=owner%3Aken-1&per_page=100&page=1",
            json!({ "body": listed }),
        );
        world.gh(
            "search/issues?q=repo%3Aowner%2Frepo%20is%3Apr%20is%3Amerged%20%22KEN-1%22%20in%3Atitle%2Cbody&per_page=100&page=1",
            json!({"body": {"total_count": 0, "incomplete_results": false, "items": []}}),
        );
        world.gh(&closed_page("owner/repo", 1), json!({"body": listed}));
        world.gh(
            "repos/owner/repo/pulls/7",
            json!({"body": merged_pull(7, "ken-1")}),
        );
        world.gh("graphql number=7 cursor=", timeline_seven());
        if dependency_park {
            let dependency = merged_pull(6, "ken-1");
            world.gh("repos/owner/repo/pulls/6", json!({"body": dependency}));
            let candidates = json!({"body": [dependency, merged_pull(7, "ken-1")]});
            world.gh(&closed_page("owner/repo", 1), candidates.clone());
            world.gh(
                "repos/owner/repo/pulls?state=all&head=owner%3Aken-1&per_page=100&page=1",
                candidates,
            );
        }
        if replacement {
            let mut closed = merged_pull(5, "ken-1");
            closed["merged_at"] = Value::Null;
            let dependency = merged_pull(6, "ken-1");
            world.gh("repos/owner/repo/pulls/5", json!({"body": closed}));
            world.gh("repos/owner/repo/pulls/6", json!({"body": dependency}));
            world.gh(
                "repos/owner/repo/pulls?state=all&head=owner%3Aken-1&per_page=100&page=1",
                json!({"body": [closed, dependency, merged_pull(7, "ken-1")]}),
            );
            world.gh(
                &closed_page("owner/repo", 1),
                json!({"body": [closed, dependency, merged_pull(7, "ken-1")]}),
            );
            let mut github = github::body(world.github_context(
                world.settings(&[]),
                None,
                &["owner/repo"],
                Shared::default(),
            ));
            let mut merged_index = Baseline::default();
            let first = pass_as(
                Duty::GitHub,
                &mut github,
                &mut merged_index,
                &FakeClock::new(),
                SINCE_EPOCH + 1000,
            )
            .unwrap();
            assert_eq!(
                rendered(&first),
                ["EVENT merged 7 ken-1 owner/repo"],
                "{case}"
            );
            let at = agent_runtime::clock::epoch_secs("2026-09-20T11:20:00Z").unwrap();
            assert_eq!(
                merged_index.get(github::MERGED_ROW, "KEN-1"),
                Some(format!("owner/repo#7@{at}").as_str()),
                "{case}"
            );
            assert_eq!(world.fleet()["lanes"][0]["pending_pr"], pending, "{case}");
        }
        installed_cycle_recorder(&world);
        let clock = FakeClock::new();
        let settings = world.settings(&[]);
        let mut context = world.context(settings, None);
        if unnamed {
            context.repos = vec!["owner/repo".to_owned()];
        }
        let mut body = tracker::body(context);
        let mut baseline = Baseline::default();
        if let Some(row) = merged_row {
            baseline.apply(set(github::MERGED_ROW, "KEN-1", row));
        }
        if held {
            baseline.apply(set(
                tracker::TERMINAL_CLOSE_ROW,
                "KEN-1",
                "completed|2026-09-20T08:50:00Z|close-failed cause=boxes-unsettled",
            ));
        }
        let mut close_at = SINCE_EPOCH + 1000;
        if matches!(
            case,
            "a deferred notice after merge" | "a manually closed deferred notice"
        ) {
            let declaration = "## Callers\n- Consumer notice for consumer/repo: action-before-merge=no Refresh after merge.\n";
            let offline = "- Consumer notice receipt for consumer/repo: recipient=consumer/repo id=1789903200-123-1 at=2026-09-20T11:20:00Z reader=offline\n";
            let early_jarvis = "- Consumer notice receipt for consumer/repo: recipient=jarvis id=1789903199-123-2 at=2026-09-20T11:19:59Z\n";
            let jarvis = "- Consumer notice receipt for consumer/repo: recipient=jarvis id=1789903201-123-3 at=2026-09-20T11:20:01Z\n";
            if case == "a manually closed deferred notice" {
                let dir = world.dir.path().to_owned();
                // The real CLI resolves its project from a checkout. Replace
                // this fixture's deliberate invalid gitfile with an isolated repo.
                std::fs::remove_file(dir.join(".git")).unwrap();
                git_checkout(&dir);
                let request = dir.join("close.json");
                let manual = || {
                    isolated()
                        .current_dir(&dir)
                        .env("PATH", tool_path(&[&dir]))
                        .env("OVERSEE_WATCH_TRACKER", dir.join("linear"))
                        .env("LANE_MAIL_CLI", lane_mail())
                        .env("LINEAR_TEAM", "kendex")
                        .arg("--state-dir")
                        .arg(&dir)
                        .args(["op", "--fleet", "--request"])
                        .arg(&request)
                        .output()
                        .unwrap()
                };
                // No sign-in entry: the ladder selects nothing and the reads
                // run under this process's credential, so the receipt check
                // still judges the unreceipted body.
                world.gh(TERMINAL_BOX_PULL, terminal_pull_with_evidence(declaration));
                let mut asked = json!({"op": "close-lane", "item": "KEN-1", "mode": "if-terminal"});
                for disposal in [false, true] {
                    if disposal {
                        asked["landing"] = json!({"disposed": {
                            "by": "overseer", "id": "d-7", "reason": "fixture boxes disposal",
                            "of": "boxes"
                        }});
                    }
                    std::fs::write(&request, asked.to_string()).unwrap();
                    let denied = manual();
                    assert_eq!(
                        reply(&denied)["refusal"]["key"],
                        "consumer-notice-unsettled",
                        "{}",
                        stderr(&denied)
                    );
                    assert_eq!(world.fleet()["lanes"][0]["status"], "parked");
                    assert!(world.fleet()["intents"].is_null(), "{}", world.fleet());
                    assert!(
                        !lines(&world.dir.path().join("provider.log"))
                            .iter()
                            .any(|call| call.starts_with("stop ") || call.starts_with("close "))
                    );
                }
                world.gh(
                    TERMINAL_BOX_PULL,
                    terminal_pull_with_evidence(&format!("{declaration}{offline}{jarvis}")),
                );
                world.gh("sign-in", json!({"stored": "valid"}));
                let released = manual();
                assert!(released.status.success(), "{}", stderr(&released));
                assert_eq!(world.fleet()["lanes"][0]["status"], "done");
                continue;
            }
            for (text, recipient) in [
                (declaration.to_owned(), "consumer/repo"),
                (format!("{declaration}{offline}{early_jarvis}"), "jarvis"),
            ] {
                world.gh(TERMINAL_BOX_PULL, terminal_pull_with_evidence(&text));
                let first = pass(&mut body, &mut baseline, &clock, close_at).unwrap();
                assert_eq!(rendered(&first), ["EVENT lane-close-refused KEN-1"]);
                let row = baseline.get(tracker::TERMINAL_CLOSE_ROW, "KEN-1").unwrap();
                assert!(row.contains("consumer-notice-unsettled"), "{row}");
                assert!(row.contains(&format!("recipient={recipient}")), "{row}");
                assert_eq!(world.fleet()["lanes"][0]["status"], "parked");
                assert!(
                    !lines(&world.dir.path().join("provider.log"))
                        .iter()
                        .any(|call| call.starts_with("close "))
                );
                close_at += 240;
                let retry = pass(&mut body, &mut baseline, &clock, close_at).unwrap();
                assert!(rendered(&retry).is_empty(), "{:?}", rendered(&retry));
                assert_eq!(world.fleet()["lanes"][0]["status"], "parked");
                close_at += 240;
            }
            world.gh(
                TERMINAL_BOX_PULL,
                terminal_pull_with_evidence(&format!("{declaration}{offline}{jarvis}")),
            );
        }
        let first = pass(&mut body, &mut baseline, &clock, close_at).unwrap();
        let mut said = rendered(&first);
        if notice {
            let mail: Vec<String> = said.drain(..2.min(said.len())).collect();
            assert_eq!(
                mail,
                ["EVENT lane-notice KEN-1 n-last", "  result: done"],
                "{case}: {said:?}"
            );
        }
        let timeline_reads = || {
            world
                .gh_calls()
                .iter()
                .filter(|c| c.contains("-F number=7 -f gate="))
                .count()
        };
        let lane = world.fleet()["lanes"][0].clone();
        if held {
            assert_eq!(said, Vec::<String>::new(), "{case}");
            assert_eq!(timeline_reads(), 0, "{case}: {:?}", world.gh_calls());
            assert_eq!(lane["status"], "parked", "{case}: {lane}");
            continue;
        }
        assert!(
            said[0].starts_with("cycle item=KEN-1 pr=7 "),
            "{case}: {said:?}"
        );
        if let Some(worktree) = dirty {
            assert_eq!(
                &said[1..],
                ["EVENT lane-closed KEN-1", "kept=dirty"],
                "{case}"
            );
            assert_eq!(lane["kept"], "dirty", "{case}: {lane}");
            assert!(worktree.join("draft.txt").is_file());
        } else {
            assert_eq!(&said[1..], ["EVENT lane-closed KEN-1"], "{case}");
        }
        assert_eq!(lane["cycle"]["pr"], json!(7), "{case}: {lane}");
        assert_eq!(lane["cycle"]["repo"], json!("owner/repo"), "{case}: {lane}");
        assert_eq!(lane["status"], "done", "{case}: {lane}");
        let fleet = world.fleet();
        assert!(
            fleet["fleet_log"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["kind"] == "cycle" && row["item"] == "KEN-1"),
            "{case}: {}",
            fleet["fleet_log"]
        );
        // The GitHub duty's pass writes the row the tracker read past.
        baseline.apply(set(github::MERGED_ROW, "KEN-1", "owner/repo#7"));
        let second = pass(&mut body, &mut baseline, &clock, close_at + 240).unwrap();
        assert_eq!(rendered(&second), Vec::<String>::new(), "{case}");
        if case != "a deferred notice after merge" {
            assert_eq!(timeline_reads(), 1, "{case}: {:?}", world.gh_calls());
        }
    }
}

/// Linear's state type `duplicate` (every team holds a state Duplicate of
/// that type) is finished work as `canceled` is: the owed read asks for no
/// Duplicate item, and a hosted parked lane whose item reads `duplicate`
/// gets the terminal verdict and closes as one whose item reads `canceled`.
#[test]
fn a_parked_lane_whose_item_reads_duplicate_closes_as_a_canceled_one() {
    if !isolated_row("a_parked_lane_whose_item_reads_duplicate_closes_as_a_canceled_one") {
        return;
    }
    for kind in ["canceled", "duplicate"] {
        let mut world = World::new();
        world.write_fleet(
            &json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
            "lanes": [cycle_lane(&world, true)]}),
        );
        let mut team = statuses();
        team["body"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name": "Duplicate", "type": "duplicate"}));
        world.linear("statuses list", team);
        world.linear("issues list", json!({"body": []}));
        world.linear("issues bulk-get", json!({"body": {"issues": {"nodes": [
            {"identifier": "KEN-1", "state": {"type": kind}, "description": null, "children": {"nodes": []}}
        ]}}}));
        quiet_github(&mut world);
        world.gh(
            &closed_page("owner/repo", 1),
            json!({"body": [merged_pull(7, "ken-1")]}),
        );
        world.gh(
            "repos/owner/repo/pulls/7",
            json!({"body": merged_pull(7, "ken-1")}),
        );
        world.gh("graphql number=7 cursor=", timeline_seven());
        installed_cycle_recorder(&world);
        let clock = FakeClock::new();
        let mut body = tracker::body(world.context(world.settings(&[]), None));
        let mut baseline = Baseline::default();
        let said = rendered(&pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap());
        assert_eq!(said.len(), 2, "{kind}: {said:?}");
        assert!(
            said[0].starts_with("cycle item=KEN-1 pr=7 "),
            "{kind}: {said:?}"
        );
        assert_eq!(said[1], "EVENT lane-closed KEN-1", "{kind}: {said:?}");
        let lane = world.fleet()["lanes"][0].clone();
        assert_eq!(lane["status"], "done", "{kind}: {lane}");
        let calls = world.linear_calls();
        let owed = calls
            .iter()
            .find(|c| c.starts_with("issues list"))
            .unwrap_or_else(|| panic!("{kind}: {calls:?}"));
        assert!(
            owed.contains(" --state In Progress,In Review,Verifying,Todo,Backlog,Triage --select "),
            "{kind}: {owed}"
        );
    }
}

/// A terminal close whose landing the recorder cannot write is held, never
/// made without its cycle: through the real tracker duty and `pr-timeline`
/// over the `gh` fixture, a hosted parked lane whose item ended at its
/// merge, the timeline unanswered, stays parked with nothing said and its
/// hold under the close's row; the next pass asks the timeline again with
/// the same cause and keeps the row as it was (its line said once); once
/// the timeline answers, the cycle is written with the close.
#[test]
fn a_terminal_close_over_an_unrecorded_landing_is_held_until_its_cycle_records() {
    if !isolated_row("a_terminal_close_over_an_unrecorded_landing_is_held_until_its_cycle_records")
    {
        return;
    }
    let mut world = World::new();
    let lane = cycle_lane(&world, true);
    world.write_fleet(
        &json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [lane]}),
    );
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": []}));
    world.linear("issues bulk-get", json!({"body": {"issues": {"nodes": [
        {"identifier": "KEN-1", "state": {"type": "completed"}, "description": "## Done when\n- [x] Done\n  Evidence: yes\n", "children": {"nodes": []}}
    ]}}}));
    world.linear("graphql BoxItem", json!({"body": {"issue": {
        "description": "## Done when\n- [x] Done\n  Evidence: yes\n", "state": {"name": "Done", "type": "completed"}
    }}}));
    quiet_github(&mut world);
    world.gh(
        &closed_page("owner/repo", 1),
        json!({"body": [merged_pull(7, "ken-1")]}),
    );
    world.gh(
        "repos/owner/repo/pulls/7",
        json!({"body": merged_pull(7, "ken-1")}),
    );
    installed_cycle_recorder(&world);
    let clock = FakeClock::new();
    let mut body = tracker::body(world.context(world.settings(&[]), None));
    let mut baseline = Baseline::default();
    let timeline_reads = || {
        world
            .gh_calls()
            .iter()
            .filter(|c| c.contains("-F number=7 -f gate="))
            .count()
    };
    let held_row = |produced: &Produced| {
        produced.changes.iter().any(|c| {
            matches!(c, Change::Set { kind, identity, .. }
                if kind == tracker::TERMINAL_CLOSE_ROW && identity == "KEN-1")
        })
    };

    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(rendered(&first), Vec::<String>::new());
    assert!(held_row(&first), "the hold is kept under the close's row");
    assert_eq!(world.fleet()["lanes"][0]["status"], "parked");
    let reads = timeline_reads();
    assert!(reads > 0, "{:?}", world.gh_calls());

    let second = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert_eq!(rendered(&second), Vec::<String>::new());
    assert!(!held_row(&second), "the same cause is said once");
    assert!(timeline_reads() > reads, "the held close is asked again");
    assert_eq!(world.fleet()["lanes"][0]["status"], "parked");

    world.gh("graphql number=7 cursor=", timeline_seven());
    let third = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1480).unwrap();
    let said = rendered(&third);
    assert_eq!(
        said.last().map(String::as_str),
        Some("EVENT lane-closed KEN-1"),
        "{said:?}"
    );
    let lane = world.fleet()["lanes"][0].clone();
    assert_eq!(lane["status"], "done", "{lane}");
    assert_eq!(lane["cycle"]["pr"], json!(7), "{lane}");
}

const TERMINAL_BOX_PULL: &str = "repos/owner/repo/pulls/7";

fn terminal_pull_with_evidence(body: &str) -> Value {
    let mut pull = merged_pull(7, "ken-1");
    pull["created_at"] = json!("2026-09-20T09:10:00Z");
    pull["body"] = json!(body);
    json!({"body": pull})
}

fn unchanged_description_history(description: &str) -> Value {
    json!({"body": {"issue": {
        "createdAt": "2026-09-20T08:00:00Z", "description": description,
        "history": {"nodes": [], "pageInfo": {"hasNextPage": false, "endCursor": null}}
    }}})
}

/// A Done item with two branch boxes ticked without evidence. The tracker
/// sees both ticks, and the landing still owes proof for both boxes.
fn terminal_box_world() -> World {
    let mut world = World::new();
    let lane = cycle_lane(&world, true);
    world.write_fleet(
        &json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [lane]}),
    );
    let unevidenced = "## Done when\n\n- [x] first\n- [x] second\n";
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": []}));
    world.linear("issues bulk-get", json!({"body": {"issues": {"nodes": [
        {"identifier": "KEN-1", "state": {"type": "completed"}, "description": unevidenced, "children": {"nodes": []}}
    ]}}}));
    world.linear(
        "graphql BoxItem",
        json!({"body": {"issue": {
            "description": unevidenced, "state": {"name": "Done", "type": "completed"}
        }}}),
    );
    world.linear(
        "issues description-history",
        unchanged_description_history(unevidenced),
    );
    world.linear(
        "issues complete",
        json!({"body": {"success": true, "identifier": "KEN-1", "state": "Done"}}),
    );
    quiet_github(&mut world);
    world.gh(
        &closed_page("owner/repo", 1),
        json!({"body": [merged_pull(7, "ken-1")]}),
    );
    world.gh("graphql number=7 cursor=", timeline_seven());
    installed_cycle_recorder(&world);
    world
}

#[test]
fn terminal_close_refuses_partial_box_evidence_once() {
    if !isolated_row("terminal_close_refuses_partial_box_evidence_once") {
        return;
    }
    let mut world = terminal_box_world();
    world.gh(
        TERMINAL_BOX_PULL,
        terminal_pull_with_evidence("## Done-when evidence\n1: tests/a.rs first_row\n"),
    );
    let clock = FakeClock::new();
    let mut body = tracker::body(world.context(world.settings(&[]), None));
    let mut baseline = Baseline::default();

    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(rendered(&first), ["EVENT lane-close-refused KEN-1"]);
    let row = baseline.get(tracker::TERMINAL_CLOSE_ROW, "KEN-1").unwrap();
    assert!(
        row.starts_with("completed|2026-09-20T08:50:00Z|refused boxes-unsettled:")
            && row.contains(r#"("cause", "evidence-partial")"#),
        "{row}"
    );
    let reads = world.gh_calls();
    assert!(reads.iter().any(|call| call.contains(TERMINAL_BOX_PULL)));
    let provider_log = world.dir.path().join("provider.log");
    let provider_calls = lines(&provider_log);
    assert!(
        !provider_calls
            .iter()
            .any(|call| call.starts_with("stop ") || call.starts_with("close ")),
        "{provider_calls:?}"
    );

    let next = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert!(rendered(&next).is_empty(), "{:?}", rendered(&next));
    assert_eq!(world.gh_calls(), reads, "the close asked GitHub again");
    assert_eq!(lines(&provider_log), provider_calls);
    assert_eq!(world.fleet()["lanes"][0]["status"], "parked");
}

#[test]
fn terminal_close_retries_a_failed_box_evidence_pull_read() {
    if !isolated_row("terminal_close_retries_a_failed_box_evidence_pull_read") {
        return;
    }
    for (read, proof_reads) in [("consumer-notices", 1), ("box-evidence", 2)] {
        let mut world = terminal_box_world();
        world.gh(
        TERMINAL_BOX_PULL,
        terminal_pull_with_evidence(
            "## Done-when evidence\n1: tests/a.rs first_row\n2: tests/a.rs second_row\n## Callers\n- Consumer notice for consumer/repo: action-before-merge=no Refresh after merge.\n- Consumer notice receipt for consumer/repo: recipient=consumer/repo id=1789903200-123-1 at=2026-09-20T11:20:00Z\n",
        ),
    );
        let mut context = world.context(world.settings(&[]), None);
        context.gh = world.dir.path().join("gh-with-evidence-failure");
        // The first direct read rechecks merge proof, the next checks notices,
        // and the third reads checklist evidence. Refuse either owed read once.
        write_executable(
            &context.gh,
            format!(
                r#"#!/bin/sh
root=${{0%/*}}
if [ "$*" = 'api {TERMINAL_BOX_PULL}' ] && [ ! -e "$root/evidence-read-failed" ] &&
    [ "$(grep -Fxc -- "$*" "$root/gh.log" 2>/dev/null || true)" = {proof_reads} ]; then
    touch "$root/evidence-read-failed" || exit 1
    printf '%s\n' 'gh: HTTP 502' >&2
    exit 1
fi
exec "$root/gh" "$@"
"#
            ),
        );
        let clock = FakeClock::new();
        let mut body = tracker::body(context);
        let mut baseline = Baseline::default();

        let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
        let row = baseline.get(tracker::TERMINAL_CLOSE_ROW, "KEN-1").unwrap();
        if read == "consumer-notices" {
            assert_eq!(rendered(&first), ["EVENT lane-close-refused KEN-1"]);
            assert!(
                row.starts_with("held|refused consumer-notice-unsettled:")
                    && row.contains("HTTP 502"),
                "{row}"
            );
        } else {
            assert!(rendered(&first).is_empty(), "{:?}", rendered(&first));
            assert!(
                row.starts_with("held|refused boxes-unsettled:")
                    && row.contains(r#"("cause", "pr-unread")"#),
                "{row}"
            );
        }
        assert_eq!(world.fleet()["lanes"][0]["status"], "parked");
        let provider_calls = lines(&world.dir.path().join("provider.log"));
        assert!(
            !provider_calls
                .iter()
                .any(|call| call.starts_with("stop ") || call.starts_with("close ")),
            "{provider_calls:?}"
        );
        assert!(
            !world
                .linear_calls()
                .iter()
                .any(|call| call.starts_with("issues complete KEN-1 "))
        );

        let said = rendered(&pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap());
        assert_eq!(
            said.last().map(String::as_str),
            Some("EVENT lane-closed KEN-1"),
            "{said:?}"
        );
        assert_eq!(world.fleet()["lanes"][0]["status"], "done");
        assert_eq!(baseline.get(tracker::TERMINAL_CLOSE_ROW, "KEN-1"), None);
        let calls = world.linear_calls();
        let complete = calls
            .iter()
            .find(|c| c.starts_with("issues complete KEN-1 "))
            .unwrap_or_else(|| panic!("no completion: {calls:?}"));
        assert!(complete.contains(" --done-when-met 1,2 "), "{complete}");
    }
}

#[test]
fn terminal_close_retries_unread_checklist_history() {
    if !isolated_row("terminal_close_retries_unread_checklist_history") {
        return;
    }
    const HISTORY: &str = "issues description-history";
    let mut world = terminal_box_world();
    world.gh(
        TERMINAL_BOX_PULL,
        terminal_pull_with_evidence(
            "## Done-when evidence\n1: tests/a.rs first_row\n2: tests/a.rs second_row\n",
        ),
    );
    let history = world.linear_replies[HISTORY].clone();
    world.linear(HISTORY, json!({"exit": 1, "stderr": "Linear HTTP 502"}));
    let clock = FakeClock::new();
    let mut body = tracker::body(world.context(world.settings(&[]), None));
    let mut baseline = Baseline::default();

    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    let row = baseline.get(tracker::TERMINAL_CLOSE_ROW, "KEN-1").unwrap();
    assert!(
        row.starts_with("held|refused boxes-unsettled:")
            && row.contains(r#"("cause", "evidence-history-unread")"#),
        "{row}"
    );
    assert!(rendered(&first).is_empty(), "{:?}", rendered(&first));
    assert_eq!(world.fleet()["lanes"][0]["status"], "parked");
    assert!(
        !world
            .linear_calls()
            .iter()
            .any(|call| call.starts_with("issues complete KEN-1 "))
    );

    world.linear(HISTORY, history);
    let next = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert!(next.events.iter().any(|event| matches!(
        event,
        Event::LaneClosed { item } if item == "KEN-1"
    )));
    assert_eq!(world.fleet()["lanes"][0]["status"], "done");
    assert_eq!(baseline.get(tracker::TERMINAL_CLOSE_ROW, "KEN-1"), None);
    let calls = world.linear_calls();
    let complete = calls
        .iter()
        .find(|call| call.starts_with("issues complete KEN-1 "))
        .unwrap_or_else(|| panic!("no completion: {calls:?}"));
    assert!(complete.contains(" --done-when-met 1,2 "), "{complete}");
}

#[test]
fn a_terminal_close_whose_effect_fails_is_said_refused_not_closed() {
    let harness = Owned::sleep();
    let mut world = World::new();
    world.write_fleet(&json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [{"item": "KEN-3", "tracker": "linear", "repo": "owner/repo", "harness": "claude",
            "window": null, "host": null, "mail_root": "/srv/lane/x", "status": "stopped",
            "session_since": "2026-10-09T00:00:00Z",
            "launch": {"pane": "%7", "server": 41020, "pid": harness.pid(), "start": harness.start()}}]}));
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": []}));
    world.linear("issues bulk-get", json!({"body": {"issues": {"nodes": [
        {"identifier": "KEN-3", "state": {"type": "canceled"}, "description": null, "children": {"nodes": []}}
    ]}}}));
    quiet_github(&mut world);
    world.gh(
        "repos/owner/repo/pulls?state=closed&head=owner%3Aken-3&per_page=100&page=1",
        json!({"body": []}),
    );
    world.gh(
        "search/issues?q=repo%3Aowner%2Frepo%20is%3Apr%20is%3Amerged%20%22KEN-3%22%20in%3Atitle%2Cbody&per_page=100&page=1",
        json!({"body": {"total_count": 0, "incomplete_results": false, "items": []}}),
    );
    // The harness still runs and holds an unanswered ask: the close's
    // effect refuses it and records `failed`, the harness untouched.
    let mailbox = world.dir.path().join("asking-lane-mail");
    write_executable(
        &mailbox,
        "#!/bin/bash\n[ \"${1:-}\" = pending ] && printf '%s\\n' '{\"id\":\"1769700000-9-31\",\"kind\":\"ask\",\"text\":\"which base\"}'\nexit 0\n",
    );
    let mailbox = mailbox.display().to_string();
    let clock = FakeClock::new();
    // A close bound outside its form refuses the close before its intent
    // persists: the pass says it refused, and no intent stands.
    let judged = world.settings(&[
        ("LANE_MAIL_CLI", mailbox.as_str()),
        ("ORCH_LANE_CLOSE_SECS", "0"),
    ]);
    let mut refusing = tracker::body(world.context(judged, None));
    let refused = pass(
        &mut refusing,
        &mut Baseline::default(),
        &clock,
        SINCE_EPOCH + 1000,
    )
    .unwrap();
    assert_eq!(rendered(&refused), vec!["EVENT lane-close-refused KEN-3"]);
    assert_eq!(world.fleet()["intents"], Value::Null, "no intent persisted");
    let settings = world.settings(&[("LANE_MAIL_CLI", mailbox.as_str())]);
    let mut body = tracker::body(world.context(settings, None));
    let mut baseline = Baseline::default();
    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(rendered(&first), vec!["EVENT lane-close-refused KEN-3"]);
    let close = world.fleet()["intents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["op"] == "close-resources")
        .cloned()
        .unwrap();
    assert_eq!(close["outcome"], "failed", "{close}");
    assert!(live(harness.pid()), "the refused close stopped nothing");
}

/// A stopped lane whose own item ended while an item joined to it reads
/// open is not closed: the batch reads the joined item, and the close is
/// asked only once it ended too. The close runs under a bound outside its
/// form, so its asking is seen as its refusal and no intent persists.
#[test]
fn a_lane_carrying_an_open_joined_item_is_not_closed_until_that_item_ends() {
    let mut world = World::new();
    world.write_fleet(
        &json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [{"item": "KEN-3", "tracker": "linear", "repo": "owner/repo", "harness": "claude",
            "window": null, "host": null, "mail_root": "/srv/lane/x", "status": "stopped",
            "session_since": "2026-10-09T00:00:00Z",
            "carried": [{"item": "KEN-7", "tracker": "linear", "at": "2026-10-09T01:00:00Z"}]}]}),
    );
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": []}));
    quiet_github(&mut world);
    world.gh(
        "repos/owner/repo/pulls?state=closed&head=owner%3Aken-3&per_page=100&page=1",
        json!({"body": []}),
    );
    world.gh(
        "search/issues?q=repo%3Aowner%2Frepo%20is%3Apr%20is%3Amerged%20%22KEN-3%22%20in%3Atitle%2Cbody&per_page=100&page=1",
        json!({"body": {"total_count": 0, "incomplete_results": false, "items": []}}),
    );
    let clock = FakeClock::new();
    let batch = |joined: &str| {
        json!({"body": {"issues": {"nodes": [
            {"identifier": "KEN-3", "state": {"type": "canceled"}, "description": null, "children": {"nodes": []}},
            {"identifier": "KEN-7", "state": {"type": joined}, "description": null, "children": {"nodes": []}}
        ]}}})
    };
    for (joined, expected) in [
        ("started", Vec::<&str>::new()),
        ("canceled", vec!["EVENT lane-close-refused KEN-3"]),
    ] {
        world.linear("issues bulk-get", batch(joined));
        let settings = world.settings(&[("ORCH_LANE_CLOSE_SECS", "0")]);
        let mut body = tracker::body(world.context(settings, None));
        let produced = pass(
            &mut body,
            &mut Baseline::default(),
            &clock,
            SINCE_EPOCH + 1000,
        )
        .unwrap();
        assert_eq!(rendered(&produced), expected, "KEN-7 {joined}");
    }
    assert_eq!(world.fleet()["intents"], Value::Null, "no intent persisted");
}

#[test]
fn an_open_terminal_close_the_watch_asked_is_settled_by_its_own_next_pass() {
    if !isolated_row("an_open_terminal_close_the_watch_asked_is_settled_by_its_own_next_pass") {
        return;
    }
    let harness = Owned::sleep();
    // A live process that is no tmux server stands at the recorded server
    // pid: the pane cannot be read, so the close's effect stays open.
    let mut not_a_server = Some(Owned::sleep());
    let server_pid = not_a_server.as_ref().unwrap().pid();
    let mut world = World::new();
    let mut lane = json!({"item": "KEN-3", "tracker": "linear", "repo": "owner/repo", "harness": "claude",
        "window": null, "host": null, "status": "stopped",
        "session_since": "2026-10-09T00:00:00Z",
        "launch": {"pane": "%7", "server": server_pid, "pid": harness.pid(), "start": harness.start()}});
    let worktree = dirty_close_checkout(&world, &mut lane);
    world.write_fleet(
        &json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [lane]}),
    );
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": []}));
    world.linear("issues bulk-get", json!({"body": {"issues": {"nodes": [
        {"identifier": "KEN-3", "state": {"type": "canceled"}, "description": null, "children": {"nodes": []}}
    ]}}}));
    quiet_github(&mut world);
    world.gh(
        "repos/owner/repo/pulls?state=closed&head=owner%3Aken-3&per_page=100&page=1",
        json!({"body": []}),
    );
    world.gh(
        "search/issues?q=repo%3Aowner%2Frepo%20is%3Apr%20is%3Amerged%20%22KEN-3%22%20in%3Atitle%2Cbody&per_page=100&page=1",
        json!({"body": {"total_count": 0, "incomplete_results": false, "items": []}}),
    );
    let mailbox = world.dir.path().join("quiet-lane-mail");
    write_executable(&mailbox, "#!/bin/bash\nexit 0\n");
    let mailbox = mailbox.display().to_string();
    let settings = world.settings(&[("LANE_MAIL_CLI", mailbox.as_str())]);
    let clock = FakeClock::new();
    let mut body = tracker::body(world.context(settings, None));
    let mut baseline = Baseline::default();
    let close = |w: &World| -> Value {
        w.fleet()["intents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["op"] == "close-resources")
            .cloned()
            .unwrap_or(Value::Null)
    };
    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert!(rendered(&first).is_empty(), "{:?}", rendered(&first));
    assert_eq!(close(&world)["outcome"], "unconfirmed", "{}", close(&world));
    // The process at the recorded server pid ends: the pane reads gone, so
    // the watch's own next pass settles its close.
    not_a_server.take();
    let second = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert_eq!(rendered(&second), ["EVENT lane-closed KEN-3", "kept=dirty"]);
    assert_eq!(close(&world)["outcome"], "confirmed", "{}", close(&world));
    assert_eq!(world.fleet()["lanes"][0]["kept"], "dirty");
    assert!(worktree.join("draft.txt").is_file());
}

#[test]
fn tracker_retry_keeps_the_manually_held_delivery_when_a_second_pull_lands() {
    if !isolated_row("tracker_retry_keeps_the_manually_held_delivery_when_a_second_pull_lands") {
        return;
    }
    let mut world = World::new();
    let mut lane = cycle_lane(&world, false);
    let harness = Owned::sleep();
    let inaccessible = Owned::sleep();
    lane["launch"] = json!({
        "pane": "%7", "server": inaccessible.pid(),
        "pid": harness.pid(), "start": harness.start(),
    });
    drop(harness);
    world.write_fleet(&json!({"issue_id": "oversee", "lanes": [lane], "fleet_log": []}));
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": []}));
    let tracker = |verdict| {
        json!({"body": {"issues": {"nodes": [
            {"identifier": "KEN-1", "state": {"type": verdict}, "description": "## Done when\n- [x] Done\n  Evidence: landed\n", "children": {"nodes": []}}
        ]}}})
    };
    world.linear("issues bulk-get", tracker("started"));
    world.linear("graphql BoxItem", json!({"body": {"issue": {
        "description": "## Done when\n- [ ] Branch proof", "state": {"name": "Verifying", "type": "started"}
    }}}));
    quiet_github(&mut world);
    world.gh("graphql number=7 cursor=", timeline_seven());
    world.gh(
        "repos/owner/repo/pulls/7",
        json!({"body": merged_pull(7, "ken-1")}),
    );
    installed_cycle_recorder(&world);
    let dir = world.dir.path();
    std::fs::remove_file(dir.join(".git")).unwrap();
    git_checkout(dir);
    std::os::unix::fs::symlink(dir.join("linear"), dir.join("linear.sh")).unwrap();
    let request = dir.join("close.json");
    std::fs::write(
        &request,
        json!({
            "op": "close-lane", "item": "KEN-1", "delivery": {"pr": {"pr": 7}},
        })
        .to_string(),
    )
    .unwrap();
    let manual = isolated()
        .current_dir(dir)
        .env("PATH", tool_path(&[dir]))
        .env("OVERSEE_WATCH_TRACKER", dir.join("linear"))
        .env("LANE_MAIL_CLI", lane_mail())
        .env("LINEAR_TEAM", "kendex")
        .arg("--state-dir")
        .arg(dir)
        .args(["op", "--fleet", "--request"])
        .arg(request)
        .output()
        .unwrap();
    let manual = reply(&manual);
    assert_eq!(manual["result"]["word"], "unconfirmed", "{manual}");
    let held = &manual["result"]["effect"]["report"]["intent"];
    assert_eq!(held["close"]["ground"], "exited", "{held}");
    assert_eq!(held["held_delivery"]["proof"]["key"]["pr"], 7, "{held}");
    assert!(held["box_gap"]["note"].is_string(), "{held}");
    assert!(held["disposed"].is_null(), "{held}");

    world.gh(
        &closed_page("owner/repo", 1),
        json!({"body": [merged_pull(8, "ken-1")]}),
    );
    let mut baseline = Baseline::default();
    baseline.apply(Change::Set {
        kind: github::MERGED_ROW.to_owned(),
        identity: "KEN-1".to_owned(),
        value: "owner/repo#8@1790000000".to_owned(),
    });
    let settings = world.settings(&[]);
    let clock = FakeClock::new();
    let mut body = tracker::body(world.context(settings, None));
    let open = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert!(rendered(&open).is_empty(), "{:?}", rendered(&open));
    assert_eq!(world.fleet()["intents"][0]["outcome"], "unconfirmed");

    world.linear("issues bulk-get", tracker("completed"));
    world.linear(
        "graphql BoxItem",
        json!({"exit": 1, "stderr": "fixture BoxItem unread"}),
    );
    drop(inaccessible);
    let failed = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert!(
        rendered(&failed)
            .iter()
            .any(|line| line == "EVENT lane-close-refused KEN-1"),
        "{:?}",
        rendered(&failed)
    );
    assert_eq!(world.fleet()["intents"][0]["outcome"], "unconfirmed");
    assert_eq!(world.fleet()["intents"][0]["box_gap"], held["box_gap"]);
    let same = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1480).unwrap();
    assert!(rendered(&same).is_empty(), "{:?}", rendered(&same));
    world.linear(
        "graphql BoxItem",
        json!({"body": {"issue": {
            "description": "## Done when\n- [x] Branch proof\n  Evidence: landed",
            "state": {"name": "Done", "type": "completed"}
        }}}),
    );
    let closed = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1720).unwrap();
    assert!(
        rendered(&closed)
            .iter()
            .any(|line| line == "EVENT lane-closed KEN-1"),
        "{:?}",
        rendered(&closed)
    );
    let fleet = world.fleet();
    assert_eq!(fleet["intents"][0]["id"], held["id"]);
    assert_eq!(fleet["intents"][0]["close"], held["close"]);
    assert_eq!(fleet["intents"][0]["close_attempt"], held["close_attempt"]);
    assert_eq!(fleet["intents"][0]["close_completion"], "completed");
    assert!(fleet["intents"][0]["box_gap"].is_null(), "{fleet}");
    assert_eq!(fleet["lanes"][0]["cycle"]["pr"], 7, "{fleet}");
    assert!(
        world
            .gh_env()
            .iter()
            .all(|line| !line.contains("state=closed&sort=updated"))
    );
}

#[test]
fn terminal_close_retries_supersession_after_completion_writes_done() {
    if !isolated_row("terminal_close_retries_supersession_after_completion_writes_done") {
        return;
    }
    let clock = FakeClock::new();
    for (item, mode, target) in [
        ("KEN-1", "watch", "KEN-2"),
        ("KEN-2", "watch", "KEN-1"),
        ("KEN-2", "close", "KEN-1"),
        ("KEN-1", "close", "KEN-3"),
        ("KEN-1", "if-terminal", "KEN-3"),
    ] {
        let mut world = World::new();
        let mut lane = cycle_lane(&world, false);
        lane["repo"] = Value::Null;
        if item != "KEN-1" || mode != "close" {
            lane["carried"] =
                json!([{"item": "KEN-2", "tracker": "linear", "at": "2026-09-20T08:51:00Z"}]);
        }
        world.write_fleet(&json!({"issue_id": "oversee", "lanes": [lane], "fleet_log": []}));
        let boxes = "## Done when\n- [x] Done\n  Evidence: merged\n";
        let mut nodes: Vec<_> = ["KEN-1", "KEN-2"]
            .into_iter()
            .map(|id| {
                let description = if id == item {
                    format!(
                        "{boxes}\n**Supersedes**:\n\n- {target} (at-completion): Replaced scope\n"
                    )
                } else {
                    boxes.to_owned()
                };
                let state = if id == target { "started" } else { "completed" };
                json!({"identifier": id, "state": {"type": state}, "description": description})
            })
            .collect();
        world.linear("statuses list", statuses());
        world.linear("issues list", json!({"body": []}));
        world.linear(
            "issues bulk-get",
            json!({"body": {"issues": {"nodes": nodes}}}),
        );
        let tracker = world.dir.path().join("completion-tracker");
        write_executable(
            &tracker,
            format!(
                r#"#!/bin/bash
set -eu
root=${{0%/*}}
if [[ "$1 ${{2-}}" == 'issues bulk-get' && -e "$root/tracker-unread" ]]; then
    echo tracker-refused >&2
    exit 1
fi
if [[ '{mode}' == if-terminal && "$*" == 'issues bulk-get KEN-1 --format=raw' ]]; then
    if [[ -e "$root/precheck-read" ]]; then
        touch "$root/duplicate-precheck"
        echo tracker-refused >&2
        exit 1
    fi
    touch "$root/precheck-read"
fi
if [[ "$1 ${{2-}} ${{3-}}" != 'issues complete {item}' ]]; then
    exec "$root/linear" "$@"
fi
case "${{4-}}" in
    '')
        echo started > "$root/superseded-state"
        echo '{{"success":true,"identifier":"{item}"}}'
        echo '{{"error":"supersession-incomplete","issue":"{item}","state":"Done","already_done":true,"retry":{{"resource":"issues","action":"complete","issue":"{item}","options":["--retry-supersession"]}}}}' >&2
        exit 1
        ;;
    --retry-supersession)
        if [[ -e "$root/blocked" ]]; then
            echo '{{"warning":"supersedes-malformed"}}' >&2
            echo '{{"error":"supersession-children","issue":"{target}","children":["KEN-4"]}}' >&2
            exit 1
        fi
        echo canceled > "$root/superseded-state"
        echo '{{"success":true,"identifier":"{item}","state":"Done"}}'
        ;;
    *) exit 2 ;;
esac
"#
            ),
        );
        let original = std::process::Command::new(&tracker)
            .args(["issues", "complete", item])
            .output()
            .unwrap();
        let receipt: Value = serde_json::from_slice(&original.stderr).unwrap();
        assert!(!original.status.success());
        assert_eq!(receipt["error"], "supersession-incomplete");
        assert_eq!(receipt["already_done"], true);
        let blocked = world.dir.path().join("blocked");
        let resource_requested = || {
            world.fleet()["intents"].as_array().is_some_and(|intents| {
                intents
                    .iter()
                    .any(|intent| intent["op"] == "close-resources")
            })
        };
        let superseded_state = || {
            std::fs::read_to_string(world.dir.path().join("superseded-state"))
                .unwrap()
                .trim()
                .to_owned()
        };
        std::fs::write(&blocked, "").unwrap();
        let settings = world.settings(&[("OVERSEE_WATCH_TRACKER", tracker.to_str().unwrap())]);
        if mode == "watch" {
            let context = world.context(settings, None);
            let mut body = tracker::body(context);
            let mut baseline = Baseline::default();
            let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
            assert!(rendered(&first).is_empty(), "{:?}", rendered(&first));
            assert_eq!(world.fleet()["lanes"][0]["status"], "stopped");
            assert_eq!(superseded_state(), "started");
            let held = baseline.get(tracker::TERMINAL_CLOSE_ROW, "KEN-1").unwrap();
            assert!(held.starts_with("retry|supersession|"));
            assert!(
                held.contains("supersession-children") && !held.contains("supersedes-malformed")
            );
            std::fs::remove_file(&blocked).unwrap();
            let second = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
            assert!(rendered(&second).is_empty());
            assert_eq!(world.fleet()["lanes"][0]["status"], "stopped");
            assert!(!resource_requested());
            let observed = superseded_state();
            assert_eq!(observed, "canceled");
            assert_eq!(baseline.get(tracker::TERMINAL_CLOSE_ROW, "KEN-1"), None);
            nodes
                .iter_mut()
                .find(|node| node["identifier"] == target)
                .unwrap()["state"]["type"] = json!(observed);
            world.linear(
                "issues bulk-get",
                json!({"body": {"issues": {"nodes": nodes}}}),
            );
            let third = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1480).unwrap();
            assert_eq!(
                rendered(&third),
                ["EVENT lane-closed KEN-1", "kept=not-a-worktree"]
            );
        } else {
            let request = serde_json::from_value(json!({"item": "KEN-1", "mode": mode})).unwrap();
            let env = agent_runtime::journal::Env {
                now_secs: SINCE_EPOCH + 1240,
                now_nanos: 0,
                nonce: 7,
                owner: world.context(settings.clone(), None).owner,
            };
            let close = || {
                orch_runtime::effects::close_lane(
                    &world.fleet_path(),
                    &request,
                    &settings,
                    &env,
                    Locking::FLOCK,
                    &clock,
                    &world.dir.path().join("gh"),
                )
            };
            if item == "KEN-1" && mode == "close" {
                let unread = world.dir.path().join("tracker-unread");
                std::fs::write(&unread, "").unwrap();
                let error = close().unwrap_err().to_string();
                assert!(
                    error.contains("terminal-supersessions") && error.contains("tracker-refused"),
                    "{error}"
                );
                assert!(!resource_requested());
                std::fs::remove_file(&unread).unwrap();
            }
            let error = close().unwrap_err().to_string();
            assert!(
                error.contains("supersession-unsettled") && error.contains("supersession-children"),
                "{error}"
            );
            assert!(!resource_requested());
            assert_eq!(world.fleet()["lanes"][0]["status"], "stopped");
            std::fs::remove_file(&blocked).unwrap();
            if mode == "if-terminal" {
                assert!(!world.dir.path().join("duplicate-precheck").exists());
                std::fs::remove_file(world.dir.path().join("precheck-read")).unwrap();
            }
            assert_eq!(
                close().unwrap().word,
                orch_runtime::effects::CloseWord::Closed
            );
        }
        assert_eq!(world.fleet()["lanes"][0]["status"], "done");
        assert_eq!(
            std::fs::read_to_string(world.dir.path().join("superseded-state"))
                .unwrap()
                .trim(),
            "canceled"
        );
    }
}

#[test]
fn close_box_disposal_cannot_discard_supersession_after_the_done_write() {
    const PROOF: &str = "## Done-when evidence\n1: merged fixture proof\n";
    const CLAIM: &str = "\n**Supersedes**:\n- KEN-2 (at-completion): Replaced scope\n";
    const ATTEMPT: &str = "launch-session:KEN-1:1789894200-1-fixture";
    for answer in ["receipt", "unanswered"] {
        let mut world = World::new();
        let mut lane = cycle_lane(&world, true);
        lane["status"] = json!("running");
        lane.as_object_mut().unwrap().remove("parked");
        lane["launch_attempt"] = json!(ATTEMPT);
        lane["cycle"] =
            json!({"pr": 7, "repo": "owner/repo", "stamps": {"merged": "2026-09-20T11:20:00Z"}});
        world.write_fleet(&json!({"issue_id": "oversee", "lanes": [lane], "fleet_log": []}));
        let record = world
            .dir
            .path()
            .join("host-disk/remote/KEN-1/tmp/items/KEN-1/workflow-state-KEN-1.json");
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(
            record,
            json!({"closed_out_at": "2026-09-20T11:25:00Z",
                "close_out_attempt": ATTEMPT,
                "close_out_delivery": {"repo": "owner/repo", "pr": 7}
            })
            .to_string(),
        )
        .unwrap();
        world.gh(TERMINAL_BOX_PULL, terminal_pull_with_evidence(PROOF));
        world.gh("sign-in", json!({"stored": "valid"}));
        let skills = world.dir.path().join(".agents/skills");
        std::fs::create_dir_all(&skills).unwrap();
        std::os::unix::fs::symlink(
            orch_package().parent().unwrap().join("github"),
            skills.join("github"),
        )
        .unwrap();
        let description = format!("## Done when\n- [ ] Proof\n{CLAIM}");
        world.linear(
            "issues description-history",
            unchanged_description_history(&description),
        );
        let root = world.dir.path();
        let initialized = program("git")
            .args(["init", "-q"])
            .current_dir(root)
            .output()
            .unwrap();
        assert!(initialized.status.success(), "{}", stderr(&initialized));
        std::fs::write(root.join("open.md"), &description).unwrap();
        let tracker = root.join("completion-tracker");
        write_executable(
            &tracker,
            format!(
                r#"#!/bin/bash
set -eu
root=${{0%/*}}
state=started
name=Verifying
description="$root/open.md"
if [[ -f "$root/done.md" ]]; then
    state=completed
    name=Done
    description="$root/done.md"
fi
refuse_cancel() {{
    printf '%s\n' '{{"error":"issueUpdate was rejected by tracker","data":{{"success":false}}}}' >&2
    printf '%s\n' '{{"error":"supersession-cancel","operation":"issueUpdate","issue":"KEN-2","exit":1}}' >&2
}}
case "$1 ${{2-}}" in
    'issues bulk-get')
        jq -cn --arg type "$state" --rawfile description "$description" \
            '{{issues:{{nodes:[{{identifier:"KEN-1",state:{{type:$type}},description:$description}}]}}}}'
        ;;
    'graphql --query')
        jq -cn --arg type "$state" --arg name "$name" --rawfile description "$description" \
            '{{issue:{{state:{{type:$type,name:$name}},description:$description}}}}'
        ;;
    'issues complete')
        if [[ "$4" == --retry-supersession ]]; then
            touch "$root/replayed"
            refuse_cancel
            exit 1
        fi
        [[ "$4 $6 $7 $8" == '--post-merge-at --done-when-met 1 --evidence-file' ]]
        proof=$(sed -n 's/^1: //p' "$9")
        [[ -n "$proof" ]]
        printf '## Done when\n- [x] Proof\n  Evidence: %s\n\n**Supersedes**:\n- KEN-2 (at-completion): Replaced scope\n' "$proof" > "$root/done.md"
        if [[ '{answer}' == unanswered ]]; then
            printf 'linear-http: write=unconfirmed status=502\n' >&2
        else
            refuse_cancel
            printf '%s\n' '{{"success":true,"identifier":"KEN-1"}}'
            printf '%s\n' '{{"error":"supersession-incomplete","issue":"KEN-1","state":"Done","already_done":true,"retry":{{"resource":"issues","action":"complete","issue":"KEN-1","options":["--retry-supersession"]}}}}' >&2
        fi
        exit 1
        ;;
    *) exec "$root/linear" "$@" ;;
esac
"#
            ),
        );
        let request = root.join("close-request.json");
        std::fs::write(
            &request,
            json!({"op":"close-lane","item":"KEN-1","landing":{"disposed":{
                "by":"overseer","id":"1769700000-9-31","reason":"fixture disposal","of":"boxes"
            }}})
            .to_string(),
        )
        .unwrap();
        let out = isolated()
            .arg("--state-dir")
            .arg(root)
            .args(["op", "--fleet", "--request"])
            .arg(&request)
            .env("OVERSEE_WATCH_TRACKER", &tracker)
            .env("LANE_MAIL_CLI", lane_mail())
            .env("PATH", tool_path(&[root]))
            .current_dir(root)
            .output()
            .unwrap();
        let response = reply(&out);
        assert_eq!(
            response["refusal"]["key"], "supersession-unsettled",
            "{answer}: {response}"
        );
        let cause = response.to_string();
        assert!(
            cause.contains("supersession-cancel")
                && cause.contains("KEN-2")
                && cause.contains("issueUpdate was rejected by tracker"),
            "{answer}: {response}"
        );
        let checklist = std::fs::read_to_string(root.join("done.md")).unwrap();
        assert!(
            checklist.contains("- [x] Proof\n  Evidence: merged fixture proof"),
            "{checklist}"
        );
        assert_eq!(root.join("replayed").exists(), answer == "unanswered");
        let fleet = world.fleet();
        assert_eq!(fleet["lanes"][0]["status"], "running");
        let intent = fleet["intents"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["op"] == "close-resources"))
            .expect("the checklist runs under an admitted close");
        assert_eq!(intent["checklist_pending"], true, "{intent}");
        assert_eq!(intent["held_delivery"]["proof"]["key"]["pr"], 7, "{intent}");
        assert_eq!(intent["outcome"], "not-started", "{intent}");
        let provider_calls = lines(&root.join("provider.log"));
        assert!(
            !provider_calls
                .iter()
                .any(|line| line.starts_with("stop ") || line.starts_with("close ")),
            "{provider_calls:?}"
        );
    }
}

#[test]
fn verification_retries_supersession_after_done_removes_the_item_from_inventory() {
    const NOW: u64 = 1_790_899_201;
    const ROW: &str = "verifying-supersession";
    const JOB: &str = "https://github.com/owner/repo/actions/runs/5/job/77";
    for lose_receipt in [false, true] {
        let mut world = World::new();
        world.gh("repos/owner/repo/actions/jobs/77", json!({"body": {
            "id":77,"run_id":5,"name":"perf","head_sha":"0000000000000000000000000000000000000000",
            "status":"completed","conclusion":"success","started_at":"2026-10-01T10:00:00Z",
            "completed_at":"2026-10-01T10:06:52Z","check_run_url":"https://api.github.com/repos/owner/repo/check-runs/77"
        }}));
        let receipt = json!({"error":"supersession-incomplete","issue":"KEN-1","state":"Done","already_done":true,
            "retry":{"resource":"issues","action":"complete","issue":"KEN-1","options":["--retry-supersession"]}});
        let children =
            json!({"error":"supersession-children","issue":"KEN-2","children":["KEN-3"]});
        world.linear(
            "issues complete",
            json!({"exit":1,"stderr":format!("{children}\n{receipt}\n")}),
        );
        let settings = world.settings(&[]);
        let shared = world.context(settings.clone(), None).shared;
        shared.lock().unwrap().tracker = Some(tracker::TrackerInventory {
            verifying: vec![tracker::VerifyingItem {
                id: "KEN-1".to_owned(),
                created_at: "2026-09-20T00:00:00Z".to_owned(),
                description: format!(
                    "## Done when\n- [ ] Post-merge: job time <= 600 s; Where: {JOB}; Why after merge: runs on main; Deadline: 2026-10-03T00:00:00Z\n\n**Supersedes**:\n- KEN-2 (at-completion): Replaced scope"
                ),
                priority: "-".to_owned(),
                container: false,
                blocked_by_open: Vec::new(),
            }],
            ..tracker::TrackerInventory::default()
        });
        let gh = world.dir.path().join("gh");
        let body = || {
            verifying::body(verifying::Context {
                settings: settings.clone(),
                gh: gh.clone(),
                shared: shared.clone(),
                lines: verifying::Lines::default(),
            })
        };
        let clock = FakeClock::new();
        let mut baseline = Baseline::default();
        pass_as(Duty::Verification, &mut body(), &mut baseline, &clock, NOW).unwrap();
        assert_eq!(baseline.get(ROW, "KEN-1"), Some("armed"));
        assert!(
            !world
                .linear_calls()
                .iter()
                .any(|call| call.starts_with("issues complete"))
        );
        let saved = baseline.clone();
        pass_as(Duty::Verification, &mut body(), &mut baseline, &clock, NOW).unwrap();
        assert!(
            baseline
                .get(ROW, "KEN-1")
                .unwrap()
                .contains("supersession-children")
        );
        assert!(world.linear_calls().iter().any(|call| {
            call.starts_with("issues complete KEN-1 --done-when-met 1 --evidence-file ")
        }));
        if lose_receipt {
            baseline = saved;
        }
        let baseline_path = world.dir.path().join("baseline-restart.json");
        baseline.store(&baseline_path).unwrap();
        let mut baseline = Baseline::load(&baseline_path).unwrap();
        {
            let mut latest = shared.lock().unwrap();
            latest.tracker = Some(tracker::TrackerInventory::default());
            latest.github = Some(github::Inventory {
                merge_unread: ["KEN-1".to_owned()].into(),
                ..github::Inventory::default()
            });
        }
        world.linear(
            "issues complete",
            json!({"exit":1,"stderr":format!("{children}\n")}),
        );
        pass_as(Duty::Verification, &mut body(), &mut baseline, &clock, NOW).unwrap();
        assert!(
            baseline
                .get(ROW, "KEN-1")
                .unwrap()
                .contains("supersession-children")
        );
        world.linear("issues complete", json!({"body":{"success":true}}));
        pass_as(Duty::Verification, &mut body(), &mut baseline, &clock, NOW).unwrap();
        assert_eq!(baseline.get(ROW, "KEN-1"), None);
        assert_eq!(
            world
                .linear_calls()
                .iter()
                .filter(|call| *call == "issues complete KEN-1 --retry-supersession")
                .count(),
            2
        );
    }
}

/// The slot the heartbeat body reads names the open items with no open
/// blocker that no lane holds and the queue does not name, sorted; an item
/// joined to a running lane is held by that lane, unblocked or owed alike.
#[test]
fn the_heartbeat_slot_names_the_open_unblocked_items_no_lane_holds() {
    let mut world = World::new();
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": recorded_open_items()}));
    world.linear(
        "issues bulk-get",
        json!({"body": {"issues": {"nodes": [
            {"identifier": "KEN-1", "state": {"type": "unstarted"}, "children": {"nodes": []}},
            {"identifier": "KEN-2", "state": {"type": "started"}, "children": {"nodes": []}},
            {"identifier": "KEN-3", "state": {"type": "unstarted"}, "children": {"nodes": []}},
            {"identifier": "KEN-4", "state": {"type": "backlog"}, "children": {"nodes": []}},
            {"identifier": "KEN-5", "state": {"type": "unstarted"}, "children": {"nodes": []}}
        ]}}}),
    );
    world.write_fleet(&json!({"issue_id": "oversee", "triaged": [], "launch_queue": ["KEN-5"], "fleet_log": [],
        "lanes": [
            {"item": "KEN-3", "tracker": "linear", "harness": "claude", "window": null, "host": null, "mail_root": "/w/KEN-3", "status": "running",
             "carried": [
                 {"item": "KEN-1", "tracker": "linear", "at": "2026-08-20T00:00:00Z"},
                 {"item": "KEN-2", "tracker": "linear", "at": "2026-08-20T00:00:00Z"}
             ]},
            {"item": "KEN-4", "tracker": "linear", "harness": "claude", "window": null, "host": null, "mail_root": "/w/KEN-4", "status": "done"}
        ]}));
    quiet_github(&mut world);
    world.gh(
        "repos/owner/repo/pulls?state=closed&head=owner%3Aken-3&per_page=100&page=1",
        json!({"body": []}),
    );
    world.gh(
        "search/issues?q=repo%3Aowner%2Frepo%20is%3Apr%20is%3Amerged%20%22KEN-3%22%20in%3Atitle%2Cbody&per_page=100&page=1",
        json!({"body": {"total_count": 0, "incomplete_results": false, "items": []}}),
    );
    let clock = FakeClock::new();
    let settings = world.settings(&[]);
    let ctx = world.context(settings, None);
    let shared = ctx.shared.clone();
    let mut body = tracker::body(ctx);
    let mut baseline = Baseline::default();
    pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    let latest = shared.lock().unwrap();
    let inventory = latest.tracker.as_ref().unwrap();
    assert_eq!(
        inventory.open_unblocked,
        vec!["KEN-4".to_owned()],
        "KEN-1 joined to KEN-3's lane, KEN-2 blocked, KEN-3 held by a lane, KEN-5 queued; a done lane holds nothing"
    );
    assert_eq!(
        inventory.open,
        ["KEN-1", "KEN-2", "KEN-3", "KEN-4", "KEN-5"]
            .into_iter()
            .map(|id| {
                let hold = if id == "KEN-2" {
                    OpenHold::Relation
                } else {
                    OpenHold::Unblocked
                };
                (id.to_owned(), hold)
            })
            .collect::<BTreeMap<_, _>>(),
        "every open item, whatever lane or queue holds it, with KEN-2 held by its blocker"
    );
    assert!(
        inventory.owed.iter().all(|row| row.id != "KEN-2"),
        "KEN-2, in progress, is joined to a running lane: not owed: {:?}",
        inventory.owed.iter().map(|row| &row.id).collect::<Vec<_>>()
    );
}

/// The owed and Verifying reads take the team's state and label names from
/// the linear package's role mapping: in a team that renamed them, its
/// active, review and verification states and its outside-blocker label
/// each read as their role, and the default names read as no role.
#[test]
fn renamed_lifecycle_states_and_the_blocked_label_read_through_the_providers_roles() {
    let mut world = World::new();
    std::fs::write(
        world.dir.path().join("workflow-roles.env"),
        "LINEAR_TEAM=kendex\nLINEAR_STATE_ACTIVE=Doing\nLINEAR_STATE_REVIEW='Under Review'\n\
         LINEAR_STATE_VERIFYING=Checking\nLINEAR_LABEL_BLOCKED=waiting-outside\n",
    )
    .unwrap();
    let at = "2026-08-16T00:00:00Z";
    let labeled = |id: &str, label: &str| {
        let mut row = item(id, at, "Todo", "unstarted", json!(2), &[]);
        row["labels"] = json!([label]);
        row
    };
    let items = vec![
        item("KEN-1", at, "Doing", "started", json!(2), &[]),
        item("KEN-2", at, "Under Review", "started", json!(2), &[]),
        item("KEN-3", at, "Checking", "started", json!(2), &[]),
        item("KEN-4", at, "In Progress", "started", json!(2), &[]),
        item("KEN-5", at, "Verifying", "started", json!(2), &[]),
        labeled("KEN-6", "waiting-outside"),
        labeled("KEN-7", "blocked"),
    ];
    let nodes: Vec<Value> = items
        .iter()
        .map(|row| json!({"identifier": row["id"], "state": {"type": row["state_type"]}, "children": {"nodes": []}}))
        .collect();
    world.linear(
        "statuses list",
        json!({"body": [
            {"name": "Doing", "type": "started"}, {"name": "Under Review", "type": "started"},
            {"name": "Checking", "type": "started"}, {"name": "In Progress", "type": "started"},
            {"name": "Verifying", "type": "started"}, {"name": "Todo", "type": "unstarted"},
            {"name": "Done", "type": "completed"}
        ]}),
    );
    world.linear("issues list", json!({"body": items}));
    world.linear(
        "issues bulk-get",
        json!({"body": {"issues": {"nodes": nodes}}}),
    );
    let ctx = world.context(world.settings(&[]), None);
    let shared = ctx.shared.clone();
    let mut body = tracker::body(ctx);
    pass(
        &mut body,
        &mut Baseline::default(),
        &FakeClock::new(),
        SINCE_EPOCH + 1000,
    )
    .unwrap();
    let latest = shared.lock().unwrap();
    let inventory = latest.tracker.as_ref().unwrap();
    let owed: Vec<(&str, OwedState)> = inventory
        .owed
        .iter()
        .map(|row| (row.id.as_str(), row.state))
        .collect();
    assert_eq!(
        owed,
        [
            ("KEN-1", OwedState::InProgress),
            ("KEN-2", OwedState::InReview),
            ("KEN-7", OwedState::Todo),
        ]
    );
    let verifying: Vec<&str> = inventory
        .verifying
        .iter()
        .map(|row| row.id.as_str())
        .collect();
    assert_eq!(verifying, ["KEN-3"]);
    let label_held: Vec<&str> = inventory
        .open
        .iter()
        .filter(|(_, hold)| **hold == OpenHold::Label)
        .map(|(id, _)| id.as_str())
        .collect();
    assert_eq!(label_held, ["KEN-6"]);
}

/// The heartbeat owes Todo and Backlog items that can start. It owes
/// started items unless the label holds them or a live lane has them.
/// A stopped lane with a label and a completed relation waits on the
/// blocker. A parked lane's saved ask takes effect again when the label
/// clears, or when a relation holds launch. The last column is the
/// `open-unblocked` membership.
#[test]
fn the_heartbeat_applies_selection_holds_and_reports_the_stopped_blocker() {
    let mut world = World::new();
    // id, state, state type, priority, then the row's other fields; the
    // `owed` line expected, or none; whether `open-unblocked` lists it.
    type Row<'a> = (
        &'a str,
        &'a str,
        &'a str,
        Value,
        Value,
        Option<&'a str>,
        bool,
    );
    let rows: Vec<Row> = vec![
        (
            "KEN-1",
            "Todo",
            "unstarted",
            json!(2),
            json!({}),
            Some("state=todo priority=2"),
            true,
        ),
        (
            "KEN-2",
            "Backlog",
            "backlog",
            Value::Null,
            json!({}),
            Some("state=backlog priority=-"),
            true,
        ),
        // A renamed unstarted state is Todo work by its type.
        (
            "KEN-3",
            "Ready",
            "unstarted",
            json!(1),
            json!({}),
            Some("state=todo priority=1"),
            true,
        ),
        (
            "KEN-4",
            "Todo",
            "unstarted",
            json!(1),
            json!({"blocked_by_open": ["KEN-1"], "blocked_by": ["KEN-1"], "blocked_by_launch": ["KEN-1"]}),
            None,
            false,
        ),
        // The label alone: a blocker outside the tracker.
        (
            "KEN-5",
            "Backlog",
            "backlog",
            json!(2),
            json!({"labels": ["skills", "blocked"]}),
            None,
            false,
        ),
        // A completed relation leaves the label in force.
        (
            "KEN-6",
            "Backlog",
            "backlog",
            json!(2),
            json!({"labels": ["blocked"], "blocked_by": ["KEN-99"]}),
            None,
            false,
        ),
        // A Verifying blocker holds no launch.
        (
            "KEN-7",
            "Todo",
            "unstarted",
            json!(3),
            json!({"blocked_by_open": ["KEN-98"], "blocked_by": ["KEN-98"]}),
            Some("state=todo priority=3"),
            true,
        ),
        (
            "KEN-8",
            "Todo",
            "unstarted",
            json!(1),
            json!({}),
            None,
            true,
        ),
        (
            "KEN-9",
            "Todo",
            "unstarted",
            json!(2),
            json!({"parent_id": "KEN-8"}),
            Some("state=todo priority=2"),
            true,
        ),
        (
            "KEN-10",
            "Todo",
            "unstarted",
            json!(2),
            json!({"labels": ["agent:multi"]}),
            None,
            true,
        ),
        (
            "KEN-11",
            "Todo",
            "unstarted",
            json!(1),
            json!({"in_pr_bundle": true}),
            Some("state=todo priority=1"),
            true,
        ),
        // The bundle root's lane works its children.
        (
            "KEN-12",
            "Backlog",
            "backlog",
            json!(1),
            json!({"parent_id": "KEN-11"}),
            None,
            true,
        ),
        (
            "KEN-13",
            "Todo",
            "unstarted",
            json!(1),
            json!({"blocked_by_open": ["KEN-1"], "blocked_by": ["KEN-1"], "blocked_by_launch": ["KEN-1"]}),
            None,
            false,
        ),
        // Its container ancestor holds it, as the Ancestor gate does.
        (
            "KEN-14",
            "Todo",
            "unstarted",
            json!(1),
            json!({"parent_id": "KEN-13"}),
            None,
            true,
        ),
        (
            "KEN-15",
            "In Progress",
            "started",
            json!(2),
            json!({"labels": ["blocked"], "blocked_by_open": ["KEN-1"], "blocked_by": ["KEN-1"], "blocked_by_launch": ["KEN-1"]}),
            Some("state=in-progress priority=2"),
            false,
        ),
        (
            "KEN-16",
            "In Progress",
            "started",
            json!(2),
            json!({}),
            Some("state=in-progress priority=2"),
            true,
        ),
        (
            "KEN-17",
            "Triage",
            "triage",
            json!(1),
            json!({"parent_id": "KEN-16"}),
            None,
            true,
        ),
        // Held two levels up: KEN-14's parent KEN-13 is blocked.
        (
            "KEN-18",
            "Todo",
            "unstarted",
            json!(1),
            json!({"parent_id": "KEN-14"}),
            None,
            true,
        ),
        (
            "KEN-19",
            "Todo",
            "unstarted",
            json!(2),
            json!({"labels": ["blocked"], "blocked_by_open": ["KEN-1"], "blocked_by": ["KEN-1"], "blocked_by_launch": ["KEN-1"]}),
            None,
            false,
        ),
        // The same completed relation without the outside blocker.
        (
            "KEN-20",
            "Backlog",
            "backlog",
            json!(2),
            json!({"blocked_by": ["KEN-99"]}),
            Some("state=backlog priority=2"),
            true,
        ),
        (
            "KEN-21",
            "In Progress",
            "started",
            json!(2),
            json!({"labels": ["blocked"], "blocked_by": ["KEN-99"]}),
            None,
            false,
        ),
        // Verifying is open for verification but holds no launch.
        (
            "KEN-22",
            "Todo",
            "unstarted",
            json!(3),
            json!({"labels": ["blocked"], "blocked_by_open": ["KEN-98"], "blocked_by": ["KEN-98"]}),
            None,
            false,
        ),
        (
            "KEN-23",
            "In Progress",
            "started",
            json!(2),
            json!({"labels": ["blocked"], "blocked_by": ["KEN-99"]}),
            None,
            false,
        ),
        (
            "KEN-24",
            "In Progress",
            "started",
            json!(2),
            json!({"labels": ["blocked"], "blocked_by_open": ["KEN-1"], "blocked_by": ["KEN-1"], "blocked_by_launch": ["KEN-1"]}),
            Some("state=in-progress priority=2"),
            false,
        ),
        (
            "OWNER-1",
            "Todo",
            "unstarted",
            json!(1),
            json!({"owner_ask": true}),
            None,
            false,
        ),
    ];
    let mut items: Vec<Value> = rows
        .iter()
        .map(|(id, state, kind, priority, fields, _, _)| {
            let mut row = item(
                id,
                "2026-08-16T00:00:00Z",
                state,
                kind,
                priority.clone(),
                &[],
            );
            for (key, value) in fields.as_object().unwrap() {
                row[key] = value.clone();
            }
            row
        })
        .collect();
    let nodes: Vec<Value> = items
        .iter()
        .map(|row| {
            let children: Vec<Value> = items
                .iter()
                .filter(|child| child["parent_id"] == row["id"])
                .map(|child| json!({"identifier": child["id"], "state": {"type": child["state_type"]}}))
                .collect();
            json!({"identifier": row["id"], "state": {"type": row["state_type"]},
                "children": {"nodes": children}})
        })
        .collect();
    let mut statuses = statuses();
    statuses["body"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "Ready", "type": "unstarted"}));
    world.linear("statuses list", statuses);
    world.linear("issues list", json!({"body": &items}));
    world.linear(
        "issues bulk-get",
        json!({"body": {"issues": {"nodes": nodes}}}),
    );
    world.write_fleet(&json!({
        "issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [
            {"item": "KEN-21", "tracker": "linear", "status": "stopped"},
            {"item": "KEN-23", "tracker": "linear", "status": "parked",
             "parked": {"head": "abc", "repo": "owner/repo", "at": SINCE, "ask": "a-23"}},
            {"item": "KEN-24", "tracker": "linear", "status": "parked",
             "parked": {"head": "abc", "repo": "owner/repo", "at": SINCE, "ask": "a-24"}}
        ]
    }));
    quiet_github(&mut world);
    let clock = FakeClock::new();
    let ctx = world.context(world.settings(&[]), None);
    let shared = ctx.shared.clone();
    let mut tracker_body = tracker::body(ctx);
    let mut baseline = Baseline::default();
    pass(&mut tracker_body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    let mut heartbeat_body = heartbeat::body(heartbeat::Context {
        settings: world.settings(&[]),
        path: world.fleet_path(),
        max_loops: 25,
        interval: Duration::from_secs(240),
        since: None,
        repos: Vec::new(),
        gh: world.dir.path().join("gh"),
        shared,
        verifying: verifying::Lines::default(),
        locking: Locking::FLOCK,
        nonce: 7,
        owner: None,
    });
    let produced = pass_as(
        Duty::Heartbeat,
        &mut heartbeat_body,
        &mut baseline,
        &clock,
        SINCE_EPOCH + 1000,
    )
    .unwrap();
    let lines = rendered(&produced);
    assert_eq!(
        lines
            .iter()
            .find(|line| line.starts_with("EVENT lane-ended KEN-21 "))
            .map(String::as_str),
        Some("EVENT lane-ended KEN-21 lane=stopped waits=blocker"),
    );
    let owed: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|l| l.starts_with("owed "))
        .collect();
    let mut expected: Vec<_> = rows
        .iter()
        .filter_map(|(id, _, _, priority, _, line, _)| {
            line.map(|line| {
                let lane = if *id == "KEN-24" { "parked" } else { "none" };
                (
                    priority.as_u64().unwrap_or(u64::MAX),
                    *id,
                    format!("owed {id} {line} lane={lane} verdict=queue"),
                )
            })
        })
        .collect();
    expected.sort();
    let expected: Vec<&str> = expected.iter().map(|(_, _, line)| line.as_str()).collect();
    assert_eq!(owed, expected, "{lines:?}");
    let mut unblocked: Vec<&str> = rows.iter().filter(|row| row.6).map(|row| row.0).collect();
    unblocked.sort();
    let line = format!(
        "open-unblocked count={} items={}",
        unblocked.len(),
        unblocked.join(",")
    );
    assert!(lines.contains(&line), "{line}: {lines:?}");

    assert!(
        lines
            .iter()
            .any(|line| line == "EVENT lane-ended KEN-23 lane=parked waits=blocker"),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line == "EVENT lane-ended KEN-24 lane=parked waits=owner"),
        "{lines:?}"
    );

    // Only the fresh tracker read changes. The same parked record still holds its ask.
    items.iter_mut().find(|row| row["id"] == "KEN-23").unwrap()["labels"] = json!([]);
    world.linear("issues list", json!({"body": items}));
    pass(&mut tracker_body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    let produced = pass_as(
        Duty::Heartbeat,
        &mut heartbeat_body,
        &mut baseline,
        &clock,
        SINCE_EPOCH + 1240,
    )
    .unwrap();
    let lines = rendered(&produced);
    assert!(
        lines
            .iter()
            .any(|line| line == "EVENT lane-ended KEN-23 lane=parked waits=owner"),
        "{lines:?}"
    );
}

/// The queued item every launch-queue row reads: an open item of the
/// fleet's team naming `src/a.sh`, no launch blocker, the team read the
/// launch's binding takes, and a quiet `owner/repo` whose open pull request
/// list is empty.
fn queued_world() -> World {
    let mut world = World::new();
    world.linear("teams get", json!({"body": {"key": "KEN"}}));
    world.linear(
        "issues get",
        json!({"body": {"id": "KEN-Q", "uuid": "uuid-KEN-Q", "title": "KEN-Q", "state": "Todo", "state_type": "unstarted",
            "description": "Some text.\n**Location**: `src/a.sh`\n", "labels": [], "children": [],
            "in_pr_bundle": false, "owner_ask": false, "parent_id": "", "blocked_by_launch": [],
            "launch_policy": {"blocked_label": "blocked", "verifying": false}}}),
    );
    quiet_github(&mut world);
    world
}

/// A lane record of `owner/repo` as the launch writes one, its harness
/// the live `process` where one is named.
fn queue_lane(
    world: &World,
    item: &str,
    status: &str,
    process: Option<&Owned>,
    touched: &[&str],
) -> Value {
    let launch = process.map_or(
        Value::Null,
        |p| json!({"pane": "%7", "server": 41020, "pid": p.pid(), "start": p.start()}),
    );
    json!({"item": item, "tracker": "linear", "repo": "owner/repo", "harness": "claude",
        "window": format!("fleet:{item}"),
        "mail_root": world.dir.path().join("w").join(item).display().to_string(),
        "session_since": "2026-01-29T15:00:00Z", "launched_at": "2026-01-29T15:00:00Z",
        "status": status, "launch": launch, "touched": touched})
}

/// The heartbeat over `world` watching `owner/repo`, under the settings
/// `extra` names.
fn queue_heartbeat(world: &World, extra: &[(&str, &str)]) -> watch::Body<'static> {
    heartbeat::body(queue_context(world, extra))
}

fn queue_context(world: &World, extra: &[(&str, &str)]) -> heartbeat::Context {
    heartbeat::Context {
        settings: world.settings(extra),
        path: world.fleet_path(),
        max_loops: 25,
        interval: Duration::from_secs(240),
        since: None,
        repos: vec!["owner/repo".to_owned()],
        gh: world.dir.path().join("gh"),
        shared: Shared::default(),
        verifying: verifying::Lines::default(),
        locking: Locking::FLOCK,
        nonce: 7,
        owner: None,
    }
}

#[test]
fn priority_orders_the_owed_inventory() {
    if !isolated_row("priority_orders_the_owed_inventory") {
        return;
    }
    let mut world = queued_world();
    world.write_fleet(&json!({"issue_id": "oversee", "lanes": [
        queue_lane(&world, "KEN-2", "stopped", None, &["src/b.sh"])
    ]}));
    let items = [
        item("KEN-1", SINCE, "Todo", "unstarted", json!(3), &[]),
        item("KEN-2", SINCE, "In Progress", "started", json!(2), &[]),
        item("KEN-3", SINCE, "Backlog", "backlog", json!(1), &[]),
        item("KEN-4", SINCE, "Todo", "unstarted", json!(2), &[]),
        item("KEN-0", SINCE, "Todo", "unstarted", json!(0), &[]),
    ];
    priority_tracker(&mut world, &items);
    let ctx = world.context(world.settings(&[]), None);
    let shared = ctx.shared.clone();
    pass(
        &mut tracker::body(ctx),
        &mut Baseline::default(),
        &FakeClock::new(),
        SINCE_EPOCH + 1000,
    )
    .unwrap();
    let latest = shared.lock().unwrap();
    let inventory = latest.tracker.as_ref().unwrap();
    let items: Vec<_> = inventory
        .owed
        .iter()
        .map(|item| (item.id.as_str(), item.lane.as_str()))
        .collect();
    assert_eq!(
        items,
        [
            ("KEN-3", "none"),
            ("KEN-2", "stopped"),
            ("KEN-4", "none"),
            ("KEN-1", "none"),
            ("KEN-0", "none")
        ]
    );
}

fn priority_tracker(world: &mut World, items: &[Value]) {
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": items}));
    let nodes: Vec<_> = items.iter().map(|i| json!({"identifier": i["id"], "state": {"type": i["state_type"]}, "children": {"nodes": []}})).collect();
    world.linear(
        "issues bulk-get",
        json!({"body": {"issues": {"nodes": nodes}}}),
    );
}

#[test]
fn priority_queue_outranks_lower_parked_resume() {
    if !isolated_row("priority_queue_outranks_lower_parked_resume") {
        return;
    }
    for (queued, parked_priority, cap, due, parent_held, expected) in [
        (1, 2, "1", true, false, "verdict=outranked by=KEN-Q"),
        (2, 2, "1", true, false, "verdict=queue"),
        (2, 3, "1", true, false, "verdict=outranked by=KEN-Q"),
        (2, 3, "2", true, false, "verdict=queue"),
        (1, 2, "1", false, false, "verdict=queue"),
        (3, 1, "1", false, false, "verdict=queue"),
        (3, 1, "1", true, false, "verdict=queue"),
        (
            3,
            1,
            "1",
            true,
            true,
            "verdict=launch-blocked blockers=KEN-B",
        ),
    ] {
        let mut world = parked_merge_world();
        world.linear("teams get", json!({"body": {"key": "KEN"}}));
        let mut parked = queue_lane(&world, "KEN-8", "parked", None, &["src/b.sh"]);
        parked["parked"] = json!({"until_pr": 8, "until_repo": "owner/repo", "at": SINCE});
        if !due {
            let mut waiting = merged_pull(8, "dependency");
            waiting["state"] = json!("open");
            waiting["merged_at"] = Value::Null;
            world.gh("repos/owner/repo/pulls/8", json!({"body": waiting}));
        }
        parked["checkout"] = json!(world.dir.path());
        world.write_fleet(
            &json!({"issue_id": "oversee", "launch_queue": ["KEN-Q"], "lanes": [parked]}),
        );
        let mut items = vec![
            item("KEN-Q", SINCE, "Todo", "unstarted", json!(queued), &[]),
            item(
                "KEN-8",
                SINCE,
                "In Progress",
                "started",
                json!(parked_priority),
                &[],
            ),
        ];
        if parent_held {
            items[1]["parent_id"] = json!("KEN-P");
            items.push(item(
                "KEN-P",
                SINCE,
                "Todo",
                "unstarted",
                Value::Null,
                &["KEN-B"],
            ));
        }
        let lines = priority_heartbeat(&mut world, &items, cap, false);
        assert_eq!(
            lines
                .iter()
                .filter(|line| *line == "EVENT parked-merged KEN-8 pr=8 repo=owner/repo")
                .count(),
            usize::from(due),
            "{lines:?}"
        );
        let queue_verdict = if due && !parent_held && parked_priority < queued {
            "outranked by=KEN-8"
        } else {
            "ready"
        };
        let ranked: Vec<_> = lines
            .iter()
            .filter(|line| line.starts_with("owed ") || line.starts_with("launch-queue "))
            .collect();
        assert_eq!(ranked.len(), 2, "{lines:?}");
        assert!(
            ranked[usize::from(parked_priority <= queued)]
                .contains(&format!("launch-queue KEN-Q verdict={queue_verdict}")),
            "{lines:?}"
        );
        assert!(
            lines.contains(&format!(
                "owed KEN-8 state=in-progress priority={parked_priority} lane=parked {expected}"
            )),
            "{lines:?}"
        );
    }
}

#[test]
fn priority_resume_outranks_ready_work_after_a_non_merge_release() {
    if !isolated_row("priority_resume_outranks_ready_work_after_a_non_merge_release") {
        return;
    }

    let queue_park = json!({"repo": "owner/repo", "pr": 12, "at": SINCE, "head": HEAD_12});
    let mut ask_park = queue_park.clone();
    ask_park["ask"] = json!("wait-for-answer");
    let mut hold_park = queue_park.clone();
    hold_park["hold"] = json!(true);
    let dependency_park = json!({"until_repo": "owner/repo", "until_pr": 8, "at": SINCE});
    let disarmed = reducer_pull(12, HEAD_12, "APPROVED", false, 0);
    let mut unread = disarmed.clone();
    unread["reviewDecision"] = json!("INVALID");
    let other_pull = reducer_pull(13, HEAD_12, "APPROVED", false, 0);

    for (case, park, pulls, expected) in [
        (
            "disarmed",
            queue_park.clone(),
            vec![disarmed.clone()],
            "outranked by=KEN-8",
        ),
        ("manual ask", ask_park, vec![disarmed.clone()], "ready"),
        ("hold", hold_park, vec![disarmed], "ready"),
        ("unread PR", queue_park.clone(), vec![unread], "ready"),
        ("different PR", queue_park, vec![other_pull], "ready"),
        (
            "closed dependency",
            dependency_park,
            vec![],
            "outranked by=KEN-8",
        ),
    ] {
        let mut world = parked_merge_world();
        world.linear("teams get", json!({"body": {"key": "KEN"}}));
        world.pulls("owner/repo", pulls);
        if case == "closed dependency" {
            let mut closed = merged_pull(8, "dependency");
            closed["merged_at"] = Value::Null;
            world.gh("repos/owner/repo/pulls/8", json!({"body": closed}));
        }
        let mut parked = queue_lane(&world, "KEN-8", "parked", None, &["src/b.sh"]);
        parked["parked"] = park;
        parked["checkout"] = json!(world.dir.path());
        world.write_fleet(
            &json!({"issue_id": "oversee", "launch_queue": ["KEN-Q"], "lanes": [parked]}),
        );
        let items = [
            item("KEN-Q", SINCE, "Todo", "unstarted", json!(3), &[]),
            item("KEN-8", SINCE, "In Progress", "started", json!(2), &[]),
        ];
        let lines = priority_heartbeat(&mut world, &items, "1", false);
        assert!(
            lines.contains(&format!("launch-queue KEN-Q verdict={expected}")),
            "{case}: {lines:?}"
        );
    }
}

#[test]
fn priority_owed_candidate_outranks_only_ready_work_it_can_displace() {
    if !isolated_row("priority_owed_candidate_outranks_only_ready_work_it_can_displace") {
        return;
    }
    let mut unread_state;
    for (case, priority, queued, cap, expected) in [
        ("first", Some(1), Some(3), "1", "outranked by=KEN-9"),
        ("first", Some(2), Some(3), "1", "outranked by=KEN-9"),
        ("equal", Some(2), Some(2), "1", "ready"),
        ("unset queue", Some(4), None, "1", "outranked by=KEN-9"),
        ("unset owed", None, Some(4), "1", "ready"),
        ("two places", Some(2), Some(3), "2", "ready"),
        ("blocked label", Some(2), Some(3), "1", "ready"),
        ("owner ask", Some(2), Some(3), "1", "ready"),
        ("blocker", Some(2), Some(3), "1", "ready"),
        ("unstarted with held parent", Some(1), Some(3), "1", "ready"),
        ("stopped", Some(2), Some(3), "1", "outranked by=KEN-9"),
        ("reserved", Some(2), Some(3), "2", "ready"),
        ("standing sandbox owed", Some(2), Some(3), "2", "ready"),
        (
            "standing sandbox queued",
            Some(2),
            Some(3),
            "1",
            "outranked by=KEN-9",
        ),
        ("standing sandbox SSH", Some(2), Some(3), "2", "ready"),
        ("standing sandbox started", Some(2), Some(3), "2", "ready"),
        ("stopped with own hold", Some(2), Some(3), "1", "ready"),
        ("stopped with held parent", Some(2), Some(3), "1", "ready"),
        ("queued with held parent", Some(2), Some(3), "1", "ready"),
        ("stopped with unread parent", Some(2), Some(3), "1", "ready"),
        ("parent owner binding", Some(2), Some(3), "1", "ready"),
        (
            "unrelated owner binding",
            Some(2),
            Some(3),
            "1",
            "outranked by=KEN-9",
        ),
        ("walled", Some(2), Some(3), "1", "ready"),
        ("excluded", Some(2), Some(3), "1", "ready"),
        ("excluded queued", Some(2), Some(3), "1", "ready"),
        ("account unread", Some(2), Some(3), "1", "ready"),
        ("running", Some(2), Some(3), "2", "ready"),
    ] {
        let mut world = queued_world();
        let running = (case == "running").then(Owned::sleep);
        let queued_resume = matches!(
            case,
            "queued with held parent"
                | "excluded queued"
                | "standing sandbox queued"
                | "standing sandbox SSH"
                | "standing sandbox started"
        );
        let launch_queue = if queued_resume {
            json!(["KEN-Q", "KEN-9"])
        } else {
            json!(["KEN-Q"])
        };
        let lanes = match case {
            "walled"
            | "excluded"
            | "excluded queued"
            | "account unread"
            | "stopped"
            | "reserved"
            | "standing sandbox owed"
            | "standing sandbox queued"
            | "standing sandbox SSH"
            | "standing sandbox started"
            | "parent owner binding"
            | "unrelated owner binding"
            | "stopped with own hold"
            | "stopped with held parent"
            | "queued with held parent"
            | "stopped with unread parent" => {
                let mut stopped = queue_lane(&world, "KEN-9", "stopped", None, &["src/b.sh"]);
                stopped["checkout"] = json!(world.dir.path());
                if matches!(
                    case,
                    "walled" | "excluded" | "excluded queued" | "account unread"
                ) {
                    stopped["account"] = json!(world.dir.path().join("home/.claude"));
                    stopped["model"] = json!("claude-fable-5-1");
                    stopped["effort"] = json!("high");
                }
                if case == "reserved" {
                    stopped["reservation"] =
                        json!({"reason": "resume", "until": "2099-01-01T00:00:00Z"});
                }
                if case.starts_with("standing sandbox") {
                    let provider = world.dir.path().join("sandbox-provider");
                    let state = if case == "standing sandbox SSH" {
                        "hosted"
                    } else {
                        "started"
                    };
                    std::fs::write(
                        &provider,
                        format!(r#"#!/bin/sh
case "$1" in
  capabilities) printf 'kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\tpane=local\n';;
  list) printf 'owner/repo/KEN-9\t{state}\t1h\tlane-9\n';;
  accounts) exit 2;;
  *) exit 1;;
esac
"#),
                    )
                    .unwrap();
                    std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755))
                        .unwrap();
                    stopped["kind"] = json!("ssh");
                    stopped["host"] = json!(provider);
                    stopped["sandbox"] = json!("standing");
                }
                vec![stopped]
            }
            "running" => vec![queue_lane(
                &world,
                "KEN-9",
                "running",
                running.as_ref(),
                &["src/b.sh"],
            )],
            _ => Vec::new(),
        };
        world.write_fleet(
            &json!({"issue_id": "oversee", "launch_queue": launch_queue, "lanes": lanes}),
        );
        let blockers: &[&str] = if matches!(case, "blocker" | "stopped with own hold") {
            &["KEN-B"]
        } else {
            &[]
        };
        let mut owed = item(
            "KEN-9",
            SINCE,
            "In Progress",
            "started",
            json!(priority),
            blockers,
        );
        if case == "unstarted with held parent" {
            owed["state"] = json!("Todo");
            owed["state_type"] = json!("unstarted");
        }
        if case == "blocked label" {
            owed["labels"] = json!(["blocked"]);
        }
        owed["owner_ask"] = json!(case == "owner ask");
        let mut items = vec![
            item("KEN-Q", SINCE, "Todo", "unstarted", json!(queued), &[]),
            owed,
        ];
        if case.ends_with("held parent") || case.ends_with("unread parent") {
            items[1]["parent_id"] = json!("KEN-P");
        }
        if case.ends_with("held parent") {
            items.push(item(
                "KEN-P",
                SINCE,
                "Todo",
                "unstarted",
                Value::Null,
                &["KEN-B"],
            ));
        }
        let owner_settings: &[(&str, &str)] = if case.ends_with("owner binding") {
            items[1]["parent_id"] = json!("KEN-P");
            // The completed projection no longer appears in blocked_by_launch.
            items.push(item("KEN-P", SINCE, "Todo", "unstarted", Value::Null, &[]));
            let owner_box = world.dir.path().join("tmp/lane-mail/overseer");
            std::fs::create_dir_all(&owner_box).unwrap();
            let uuid = if case == "parent owner binding" {
                "uuid-KEN-P"
            } else {
                "uuid-KEN-other"
            };
            let ask = json!({"id":"ask-1","kind":"ask","to":"owner","issue":"old-spelling","text":"May we proceed?"});
            let binding = json!({
                "kind":"owner-projection","re":"ask-1",
                "projection":{
                    "key":"ask-uuid",
                    "binding":{
                        "issue_id":"ask-uuid",
                        "identifier":"OWNER-1",
                        "url":"https://linear.app/test/issue/OWNER-1",
                        "relations":[{"id":"relation-uuid","issue_id":uuid}]
                    }
                }
            });
            std::fs::write(
                owner_box.join("to-overseer.jsonl"),
                format!("{ask}\n{binding}\n"),
            )
            .unwrap();
            &[
                ("LINEAR_OWNER_ASK_TEAM", "OWNER"),
                ("LINEAR_OWNER_ASK_PROJECT", "Owner asks"),
            ]
        } else if case.starts_with("excluded") {
            &[("AGENT_RUNTIME_ACCOUNT_EXCLUDE", "claude")]
        } else if case == "account unread" {
            // The judge's own ground, the fleet's account state, reads as
            // no directory.
            unread_state = world.dir.path().join("account-state-file");
            std::fs::write(&unread_state, "").unwrap();
            &[(
                "AGENT_RUNTIME_ACCOUNT_STATE_DIR",
                unread_state.to_str().unwrap(),
            )]
        } else {
            &[]
        };
        let (ctx, tracker) =
            priority_contexts(&mut world, &items, cap, case == "walled", owner_settings);
        let (lines, failed, baseline) = run_priority_heartbeat(&world, ctx, tracker);
        let account = world.dir.path().join("home/.claude");
        let account = account.display();
        match case {
            "excluded" => {
                assert!(lines.contains(&format!("owed KEN-9 state=in-progress priority=2 lane=stopped verdict=account-excluded account={account} harness=claude")), "{lines:?}");
                assert_eq!(failed, None, "{lines:?}");
            }
            "excluded queued" => {
                assert!(lines.contains(&format!("launch-queue KEN-9 verdict=account-excluded account={account} model=claude-fable-5-1")), "{lines:?}");
                assert_eq!(failed, None, "{lines:?}");
                baseline
                    .store(&Paths::of(&world.fleet_path()).unwrap().baseline)
                    .unwrap();
                let lane = record_priority_surface_launch(&world, "KEN-Q", SINCE_EPOCH + 1000);
                assert_eq!(
                    lane["launch_priority"],
                    json!([{"higher": "KEN-9", "cause": "account"}])
                );
            }
            "blocker" | "unstarted with held parent" => {
                let state = if case == "blocker" {
                    "in-progress"
                } else {
                    "todo"
                };
                let owed: Vec<_> = lines
                    .iter()
                    .filter(|line| line.starts_with("owed KEN-9 "))
                    .collect();
                assert_eq!(
                    owed,
                    [&format!(
                        "owed KEN-9 state={state} priority={} lane=none verdict=held cause=dependency",
                        priority.unwrap()
                    )],
                    "{case}: {lines:?}"
                );
            }
            "account unread" => {
                assert!(lines.contains(&"owed KEN-9 state=in-progress priority=2 lane=stopped verdict=unjudged harness=claude".to_owned()), "{lines:?}");
                let failed = failed.unwrap_or_default();
                assert!(
                    failed.contains("owed-launch-unread item=KEN-9 key=account-unjudged"),
                    "{failed}"
                );
            }
            _ => {}
        }
        assert!(
            lines.contains(&format!("launch-queue KEN-Q verdict={expected}")),
            "{case}: {lines:?}"
        );
        if case == "standing sandbox owed" {
            assert!(
                lines.contains(
                    &"owed KEN-9 state=in-progress priority=2 lane=stopped verdict=queue"
                        .to_owned()
                ),
                "{lines:?}"
            );
        }
        if matches!(
            case,
            "standing sandbox queued" | "standing sandbox SSH" | "standing sandbox started"
        ) {
            assert!(
                lines.contains(&"launch-queue KEN-9 verdict=ready".to_owned()),
                "{case}: {lines:?}"
            );
        }
        if case == "parent owner binding" {
            assert!(lines.contains(&"owed KEN-9 state=in-progress priority=2 lane=stopped verdict=launch-blocked blockers=OWNER-1".to_owned()), "{lines:?}");
        }
        if case == "queued with held parent" {
            assert!(
                lines.contains(
                    &"launch-queue KEN-9 verdict=launch-blocked blockers=KEN-B".to_owned()
                ),
                "{lines:?}"
            );
        }
        if matches!(case, "stopped with own hold" | "stopped with held parent") {
            assert!(lines.contains(&"owed KEN-9 state=in-progress priority=2 lane=stopped verdict=launch-blocked blockers=KEN-B".to_owned()), "{lines:?}");
        }
        if case == "stopped with unread parent" {
            assert!(lines.contains(&"owed KEN-9 state=in-progress priority=2 lane=stopped verdict=unjudged harness=claude".to_owned()), "{lines:?}");
        }
        if case == "walled" {
            assert!(lines.iter().any(|line| line.starts_with("owed KEN-9 state=in-progress priority=2 lane=stopped verdict=dated harness=claude")), "{lines:?}");
        }
        if case == "running" {
            assert!(
                !lines.iter().any(|line| line.starts_with("owed KEN-9 ")),
                "{lines:?}"
            );
        }
    }
}

#[test]
fn priority_heartbeat_names_a_held_urgent_item_when_lower_work_is_ready() {
    if !isolated_row("priority_heartbeat_names_a_held_urgent_item_when_lower_work_is_ready") {
        return;
    }
    let mut world = queued_world();
    world.write_fleet(&json!({"issue_id": "oversee", "launch_queue": ["KEN-Q"]}));
    let mut urgent = item("KEN-1", SINCE, "Todo", "unstarted", json!(1), &[]);
    urgent["labels"] = json!(["blocked"]);
    let lower = item("KEN-Q", SINCE, "Todo", "unstarted", json!(3), &[]);
    let lines = priority_heartbeat(&mut world, &[urgent.clone(), lower], "1", false);
    assert!(
        lines
            .iter()
            .any(|line| line == "launch-queue KEN-Q verdict=ready"),
        "lower work should be ready: {lines:?}"
    );
    assert!(
        lines.iter().any(|line| {
            line.starts_with("owed KEN-1 ") && line.contains("verdict=held cause=blocked-label")
        }),
        "the heartbeat omitted the urgent item's label hold: {lines:?}"
    );

    let lower = item("KEN-2", SINCE, "In Progress", "started", json!(3), &[]);
    let mut reserved = queue_lane(&world, "KEN-2", "stopped", None, &["src/a.sh"]);
    reserved["checkout"] = json!(world.dir.path());
    reserved["reservation"] = json!({"reason": "resume", "until": "2099-01-01T00:00:00Z"});
    for (queue, expected) in [
        (json!(["KEN-2"]), "launch-queue KEN-2 verdict=ready"),
        (
            json!([]),
            "owed KEN-2 state=in-progress priority=3 lane=stopped verdict=queue",
        ),
    ] {
        world.write_fleet(
            &json!({"issue_id": "oversee", "launch_queue": queue, "lanes": [reserved]}),
        );
        let lines = priority_heartbeat(&mut world, &[urgent.clone(), lower.clone()], "1", false);
        assert!(lines.iter().any(|line| line == expected), "{lines:?}");
        assert!(
            lines.iter().any(|line| line.starts_with("owed KEN-1 ")
                && line.ends_with("verdict=held cause=blocked-label")),
            "the heartbeat omitted the urgent hold when lower work could use its reserved place: {lines:?}"
        );
    }
}

#[test]
fn priority_launch_records_the_eligible_higher_item_it_passed_over() {
    if !isolated_row("priority_launch_records_the_eligible_higher_item_it_passed_over") {
        return;
    }
    for replaces in [false, true] {
        check_priority_launch_record(replaces);
    }
}

fn check_priority_launch_record(replaces: bool) {
    let mut world = queued_world();
    let higher = "KEN-1";
    let lower = "KEN-2";
    let checkout = world.dir.path().join("checkout");
    let mut lanes = Vec::new();
    if replaces {
        registered_worktree(
            world.dir.path(),
            &checkout,
            Some("https://github.com/owner/repo.git"),
        );
        let mut reserved = queue_lane(&world, lower, "stopped", None, &["src/b.sh"]);
        reserved["checkout"] = json!(checkout);
        reserved["mail_root"] = json!(checkout);
        reserved["reservation"] = json!({"reason": "resume", "until": "2099-01-01T00:00:00Z"});
        lanes.push(reserved);
    }
    world.write_fleet(&json!({
        "issue_id": "oversee", "launch_queue": [higher, lower], "lanes": lanes, "fleet_log": []
    }));
    let mut urgent = item(higher, SINCE, "Todo", "unstarted", json!(1), &[]);
    urgent["description"] = json!("**Location**: `src/a.sh`\n");
    let (state, state_type) = if replaces {
        ("In Progress", "started")
    } else {
        ("Todo", "unstarted")
    };
    let ordinary = item(lower, SINCE, state, state_type, json!(3), &[]);
    let wall = agent_runtime::clock::epoch_secs(&agent_runtime::clock::now()).unwrap();
    let mut baseline = Baseline::default();
    let (mut heartbeat, mut tracker_body) = {
        let (ctx, tracker) = priority_contexts(&mut world, &[urgent, ordinary], "1", false, &[]);
        (heartbeat::body(ctx), tracker::body(tracker))
    };
    let clock = FakeClock::new();
    pass(&mut tracker_body, &mut baseline, &clock, wall).unwrap();
    let lines = rendered(&queue_pass(
        &world,
        &mut heartbeat,
        &mut baseline,
        &clock,
        wall,
    ));
    if replaces {
        assert!(
            lines
                .iter()
                .any(|line| line == "launch-queue KEN-2 verdict=ready"),
            "{lines:?}"
        );
    } else {
        assert!(
            lines
                .iter()
                .any(|line| line == "launch-queue KEN-1 verdict=ready"),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line == "launch-queue KEN-2 verdict=outranked by=KEN-1"),
            "{lines:?}"
        );
    }

    let root = world.dir.path();
    baseline
        .store(&Paths::of(&world.fleet_path()).unwrap().baseline)
        .unwrap();
    baseline.apply(Change::Pass {
        duty: Duty::Heartbeat,
        at: wall,
    });
    if !replaces {
        registered_worktree(root, &checkout, Some("https://github.com/owner/repo.git"));
    }
    plant_worker_token(root);
    link_private_file(root, &checkout);
    let server = Server::start(root, "fleet");
    let mut runner = support::Runner::new(&server, "stub-confirm");
    runner.tools = Some(root.to_path_buf());
    let runtime = root.join("runtime");
    plant_fleet_token(&runtime, "owner/repo");
    let mut request = launch_request(lower, &checkout);
    request["tracker"] = json!("linear");
    request["repo"] = json!("owner/repo");
    let request_path = root.join("launch-request.json");
    std::fs::write(&request_path, request.to_string()).unwrap();
    let mut command = isolated();
    runner.apply_env(&mut command);
    let tracker_lists = || {
        world
            .linear_calls()
            .iter()
            .filter(|call| call.starts_with("issues list "))
            .count()
    };
    let before = tracker_lists();
    let result = command
        .arg("--state-dir")
        .arg(root)
        .args(["op", "--fleet", "--request"])
        .arg(&request_path)
        .env("XDG_RUNTIME_DIR", runtime)
        .env("OVERSEE_WATCH_TRACKER", root.join("priority-linear"))
        .env("LINEAR_TEAM", "kendex")
        .env("ORCH_OVERSEER_LANES", "1")
        .current_dir(root)
        .output()
        .unwrap();
    let launch = effect_report(&result);
    assert_eq!(launch["intent"]["outcome"], "confirmed", "{launch}");
    assert_eq!(
        tracker_lists(),
        before,
        "launch does not repeat the selection read"
    );
    let fleet = world.fleet();
    let recorded = fleet["intents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|intent| intent["id"] == launch["intent"]["id"])
        .unwrap();
    if replaces {
        assert_eq!(fleet["lanes"][0]["status"], "running", "{fleet}");
        assert_eq!(
            recorded["launch_priority"],
            json!([{"higher": higher, "cause": "worker-limit"}]),
            "the reserved resume lost the higher item's worker-limit cause: {recorded}"
        );
        return;
    }
    assert_eq!(
        recorded["launch_priority"],
        json!([{"higher": higher, "cause": "none"}]),
        "a confirmed launch passed over eligible KEN-1 without a record: {recorded}"
    );
    let next = rendered(&queue_pass(
        &world,
        &mut heartbeat,
        &mut baseline,
        &clock,
        wall + 240,
    ));
    assert!(
        next.iter()
            .any(|line| line == "launch-order wrong-choice item=KEN-2 higher=KEN-1 cause=none"),
        "{next:?}"
    );
    assert_eq!(world.fleet()["lanes"][0]["status"], "running");

    std::fs::write(
        &request_path,
        json!({"op": "record-surface-lane", "step": "create", "lane": {
            "item": "KEN-3", "repo": "owner/repo", "tracker": "linear", "surface": "codex-app",
            "status": "running", "launched_at": agent_runtime::clock::now()
        }})
        .to_string(),
    )
    .unwrap();
    let external = reply(&command.output().unwrap());
    assert_eq!(external["ok"], true, "{external}");
    let fleet = world.fleet();
    assert_eq!(
        fleet["lanes"][1]["launch_priority"],
        json!([{"cause": "unread"}])
    );
}

fn priority_fleet_op(world: &World, request: Value) -> Value {
    let request_file = world.dir.path().join("priority-request.json");
    std::fs::write(&request_file, request.to_string()).unwrap();
    let output = isolated()
        .arg("--state-dir")
        .arg(world.dir.path())
        .args(["op", "--fleet", "--request"])
        .arg(request_file)
        .current_dir(world.dir.path())
        .output()
        .unwrap();
    let answer = reply(&output);
    assert_eq!(answer["ok"], true, "{answer}");
    answer
}

fn record_priority_surface_launch(world: &World, item: &str, at: u64) -> Value {
    priority_fleet_op(
        world,
        json!({"op": "record-surface-lane", "step": "create", "lane": {
            "item": item, "repo": "owner/repo", "tracker": "linear", "surface": "codex-app",
            "status": "running", "launched_at": agent_runtime::clock::iso_utc(at)
        }}),
    );
    world.fleet()["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|lane| lane["item"] == item)
        .unwrap()
        .clone()
}

#[test]
fn priority_surface_launch_advice_follows_the_queue_and_the_launch_stamp() {
    if !isolated_row("priority_surface_launch_advice_follows_the_queue_and_the_launch_stamp") {
        return;
    }
    let at = SINCE_EPOCH + 1000;
    let higher = "KEN-1";
    let lower = "KEN-2";
    for label_released in [false, true] {
        let mut world = queued_world();
        let queue = if label_released {
            vec![lower]
        } else {
            vec![higher, lower]
        };
        world.write_fleet(&json!({"issue_id": "oversee", "launch_queue": queue}));
        let mut urgent = item(higher, SINCE, "Todo", "unstarted", json!(1), &[]);
        urgent["description"] = json!("**Location**: `src/a.sh`\n");
        if label_released {
            urgent["labels"] = json!(["blocked"]);
        }
        let ordinary = item(lower, SINCE, "Todo", "unstarted", json!(3), &[]);
        let (ctx, tracker) = priority_contexts(
            &mut world,
            &[urgent.clone(), ordinary.clone()],
            "1",
            false,
            &[],
        );
        let (lines, _, baseline) = run_priority_heartbeat(&world, ctx, tracker);
        baseline
            .store(&Paths::of(&world.fleet_path()).unwrap().baseline)
            .unwrap();
        if label_released {
            assert!(
                lines.iter().any(|line| line.starts_with("owed KEN-1 ")
                    && line.ends_with("verdict=held cause=blocked-label")),
                "{lines:?}"
            );
            urgent["labels"] = json!([]);
            priority_tracker(&mut world, &[urgent, ordinary]);
            priority_fleet_op(
                &world,
                json!({"op": "record-overseer-ledger", "entry": "launch-queue", "items": [higher, lower]}),
            );
            let lane = record_priority_surface_launch(&world, lower, at + 1);
            assert_eq!(
                lane["launch_priority"],
                json!([{"cause": "unread"}]),
                "new queue invalidates the old label hold: {lane}"
            );
        } else {
            let lane = record_priority_surface_launch(&world, lower, at);
            let previous = json!([{"higher": higher, "cause": "none"}]);
            assert_eq!(lane["launch_priority"], previous, "{lines:?}");
            let file = world.dir.path().join("priority-surface-merge.json");
            let merge = |fields: Value| {
                std::fs::write(&file, fields.to_string()).unwrap();
                priority_fleet_op(
                    &world,
                    json!({"op": "record-surface-lane", "step": "merge", "item": lower, "file": file}),
                );
                world.fleet()["lanes"][0].clone()
            };
            let handoff = merge(json!({"session_id": "successor"}));
            assert_eq!(
                handoff["launch_priority"], previous,
                "ordinary merge should keep the comparison"
            );
            let fresh = merge(json!({"launched_at": agent_runtime::clock::iso_utc(at + 1)}));
            assert_eq!(
                fresh["launch_priority"],
                json!([{"cause": "unread"}]),
                "fresh launch should not inherit an old wrong choice: {fresh}"
            );
        }
    }
}

#[test]
fn priority_only_strictly_higher_candidates_count_against_free_places() {
    if !isolated_row("priority_only_strictly_higher_candidates_count_against_free_places") {
        return;
    }
    let mut world = queued_world();
    world.write_fleet(&json!({"issue_id": "oversee", "launch_queue": ["KEN-Q"], "lanes": []}));
    let lines = priority_heartbeat(
        &mut world,
        &[
            item("KEN-Q", SINCE, "Todo", "unstarted", json!(3), &[]),
            item("KEN-A", SINCE, "Todo", "unstarted", json!(2), &[]),
            item("KEN-Z", SINCE, "Todo", "unstarted", json!(1), &[]),
        ],
        "2",
        false,
    );
    assert!(
        lines.contains(&"launch-queue KEN-Q verdict=outranked by=KEN-Z".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"owed KEN-A state=todo priority=2 lane=none verdict=queue".to_owned()),
        "{lines:?}"
    );
}

#[test]
fn priority_queue_reconsiders_after_the_first_worker_takes_a_shared_file() {
    if !isolated_row("priority_queue_reconsiders_after_the_first_worker_takes_a_shared_file") {
        return;
    }
    let mut world = queued_world();
    let queued = |id, priority| item(id, SINCE, "Todo", "unstarted", json!(priority), &[]);
    let mut second = queued("KEN-A", 2);
    second["description"] = json!("**Location**: `src/b.sh`\n");
    let items = [queued("KEN-Z", 1), second, queued("KEN-Q", 3)];
    world.write_fleet(
        &json!({"issue_id": "oversee", "launch_queue": ["KEN-Z", "KEN-A", "KEN-Q"], "lanes": []}),
    );
    let before = priority_heartbeat(&mut world, &items, "2", false);
    assert!(
        before.contains(&"launch-queue KEN-Z verdict=ready".to_owned()),
        "{before:?}"
    );
    assert!(
        before.contains(&"launch-queue KEN-A verdict=ready".to_owned()),
        "{before:?}"
    );
    assert!(
        before.contains(&"launch-queue KEN-Q verdict=outranked by=KEN-Z".to_owned()),
        "{before:?}"
    );

    let running = Owned::sleep();
    let started = queue_lane(&world, "KEN-Z", "running", Some(&running), &["src/b.sh"]);
    let mut fleet =
        json!({"issue_id": "oversee", "launch_queue": ["KEN-A", "KEN-Q"], "lanes": [started]});
    world.write_fleet(&fleet);
    let after = priority_heartbeat(&mut world, &items, "2", false);
    assert!(
        after.iter().any(
            |line| line.starts_with("launch-queue KEN-A verdict=launch-overlap ")
                && line.contains("holder=KEN-Z")
        ),
        "{after:?}"
    );
    assert!(
        after.contains(&"launch-queue KEN-Q verdict=ready".to_owned()),
        "{after:?}"
    );
    fleet["lanes"][0]["touched"] = json!(["src/z.sh"]);
    world.write_fleet(&fleet);
    let released = priority_heartbeat(&mut world, &items, "2", false);
    let offered = released
        .iter()
        .position(|line| line == "launch-queue KEN-A verdict=ready");
    let lower = released
        .iter()
        .position(|line| line == "launch-queue KEN-Q verdict=outranked by=KEN-A");
    assert!(
        matches!((offered, lower), (Some(a), Some(b)) if a < b),
        "{released:?}"
    );
    assert!(live(running.pid()));
}

#[test]
fn priority_keeps_ready_work_visible_when_ranking_evidence_is_unread() {
    if !isolated_row("priority_keeps_ready_work_visible_when_ranking_evidence_is_unread") {
        return;
    }
    let mut world = queued_world();
    world.write_fleet(&json!({"issue_id": "oversee", "launch_queue": ["KEN-Q"], "lanes": []}));
    let items = [
        item("KEN-U", SINCE, "Todo", "unstarted", json!(1), &[]),
        item("KEN-Q", SINCE, "Todo", "unstarted", json!(3), &[]),
    ];
    let (ctx, tracker) = priority_contexts(&mut world, &items, "1", false, &[]);
    let mut tracker = tracker::body(tracker);
    let mut heartbeat = heartbeat::body(ctx);
    let mut baseline = Baseline::default();
    let clock = FakeClock::new();
    let wall = SINCE_EPOCH + 1000;
    pass(&mut tracker, &mut baseline, &clock, wall).unwrap();
    let observe = |heartbeat: &mut watch::Body<'_>, baseline: &mut Baseline, wall| {
        pass_as(Duty::Heartbeat, heartbeat, baseline, &clock, wall).unwrap()
    };
    let good = rendered(&observe(&mut heartbeat, &mut baseline, wall));
    assert!(good.contains(&"launch-queue KEN-Q verdict=outranked by=KEN-U".to_owned()));
    assert!(
        !good
            .iter()
            .any(|line| line.starts_with("launch-order advisory "))
    );

    let detail = world.dir.path().join("priority-items.json");
    let bytes = std::fs::read(&detail).unwrap();
    let mut rows: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
    rows.retain(|row| row["id"] != "KEN-U");
    std::fs::write(&detail, serde_json::to_vec(&rows).unwrap()).unwrap();
    let unread = observe(&mut heartbeat, &mut baseline, wall);
    assert!(rendered(&unread).contains(&"launch-queue KEN-Q verdict=ready".to_owned()));
    let cause = unread.failed.unwrap();
    assert!(
        cause.contains("owed-launch-unread item=KEN-U key="),
        "{cause}"
    );

    std::fs::write(&detail, bytes).unwrap();
    world.linear("issues list", json!({"body": "unread"}));
    assert!(pass(&mut tracker, &mut baseline, &clock, wall + 240).is_err());
    let stale = rendered(&observe(&mut heartbeat, &mut baseline, wall + 240));
    let advisory = stale
        .iter()
        .position(|line| line == "launch-order advisory cause=ranking-evidence-not-current");
    let ready = stale
        .iter()
        .position(|line| line == "launch-queue KEN-Q verdict=ready");
    let retained = stale
        .iter()
        .position(|line| line.starts_with("owed KEN-U state=todo priority=1 "));
    assert!(
        matches!((advisory, retained, ready), (Some(a), Some(u), Some(q)) if a < u && u < q),
        "{stale:?}"
    );
}

fn priority_contexts(
    world: &mut World,
    items: &[Value],
    cap: &str,
    walled: bool,
    heartbeat_env: &[(&str, &str)],
) -> (heartbeat::Context, tracker::Context) {
    let wall = SINCE_EPOCH + 1000;
    let mut items = items.to_vec();
    for row in &mut items {
        let path = match row["id"].as_str().unwrap() {
            "KEN-Q" => "src/a.sh",
            "KEN-A" => "src/c.sh",
            _ => "src/b.sh",
        };
        row["uuid"] = json!(format!("uuid-{}", row["id"].as_str().unwrap()));
        if row["description"] == "" {
            row["description"] = json!(format!("**Location**: `{path}`\n"));
        }
        row["children"] = json!([]);
        row["launch_policy"] = json!({"blocked_label": "blocked", "verifying": false});
    }
    priority_tracker(world, &items);
    let root = world.dir.path();
    std::fs::write(
        root.join("priority-items.json"),
        serde_json::to_vec(&items).unwrap(),
    )
    .unwrap();
    let tracker = root.join("priority-linear");
    std::fs::write(
        &tracker,
        r#"#!/usr/bin/env bash
here="$(dirname "$0")"
if [ "$1 $2" = 'issues get' ]; then
  exec jq -ce --arg id "$3" '.[] | select(.id == $id)' "$here/priority-items.json"
fi
exec "$here/linear" "$@"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&tracker, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (verdict, headroom) = if walled { ("walled", 0) } else { ("room", 60) };
    let accounts = plant_accounts(
        root,
        root,
        None,
        &[
            json!({"alias": "claude", "harness": "claude", "config_dir": "/home/u/.claude",
            "measured_through": "local", "status": "ok", "verdict": verdict, "headroom_pct": headroom,
            "binding_bucket": "weekly", "binding_resets_at": "2099-01-01T00:00:00Z"}),
            json!({"alias": "other", "harness": "claude", "config_dir": "/home/u/.claude.other",
            "measured_through": "local", "status": "ok", "verdict": "room", "headroom_pct": 60}),
        ],
        wall,
    );
    let mut extra = vec![
        ("ORCH_OVERSEER_LANES", cap),
        ("OVERSEE_WATCH_TRACKER", tracker.to_str().unwrap()),
    ];
    extra.extend(
        accounts
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    );
    let tracker = world.context(world.settings(&extra), None);
    extra.extend_from_slice(heartbeat_env);
    let mut ctx = queue_context(world, &extra);
    ctx.shared = tracker.shared.clone();
    (ctx, tracker)
}

fn priority_heartbeat(world: &mut World, items: &[Value], cap: &str, walled: bool) -> Vec<String> {
    let (ctx, tracker) = priority_contexts(world, items, cap, walled, &[]);
    run_priority_heartbeat(world, ctx, tracker).0
}

/// The release and heartbeat lines of one pass, and the heartbeat's
/// failure and committed comparison rows.
fn run_priority_heartbeat(
    world: &World,
    ctx: heartbeat::Context,
    tracker: tracker::Context,
) -> (Vec<String>, Option<String>, Baseline) {
    let wall = SINCE_EPOCH + 1000;
    let mut baseline = Baseline::default();
    let clock = FakeClock::new();
    pass(&mut tracker::body(tracker), &mut baseline, &clock, wall).unwrap();
    let github = world.github_context(
        ctx.settings.clone(),
        None,
        &["owner/repo"],
        ctx.shared.clone(),
    );
    let release = pass_as(
        Duty::GitHub,
        &mut github::body(github),
        &mut baseline,
        &clock,
        wall,
    )
    .unwrap();
    let result = queue_pass(
        world,
        &mut heartbeat::body(ctx),
        &mut baseline,
        &clock,
        wall,
    );
    let lines = rendered(&release)
        .into_iter()
        .chain(rendered(&result))
        .collect();
    (lines, result.failed, baseline)
}

/// The records and mailboxes of `world`, by path: the fleet record, the
/// item states, the fleet mailbox and the lanes' mail roots.
fn held_bytes(world: &World) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("json" | "jsonl")
            ) {
                out.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    for root in ["items", "tmp", "w"] {
        walk(&world.dir.path().join(root), &mut out);
    }
    out.insert(
        world.fleet_path(),
        std::fs::read(world.fleet_path()).unwrap(),
    );
    out
}

/// One heartbeat pass at `wall`: its `launch-queue` lines, with every
/// record and mailbox byte of `world` the same after it as before.
fn queue_lines(
    world: &World,
    body: &mut watch::Body,
    baseline: &mut Baseline,
    clock: &FakeClock,
    wall: u64,
) -> Vec<String> {
    rendered_queue(&queue_pass(world, body, baseline, clock, wall))
}

fn rendered_queue(produced: &Produced) -> Vec<String> {
    rendered(produced)
        .into_iter()
        .filter(|line| line.starts_with("launch-queue "))
        .collect()
}

fn queue_pass(
    world: &World,
    body: &mut watch::Body,
    baseline: &mut Baseline,
    clock: &FakeClock,
    wall: u64,
) -> Produced {
    let before = held_bytes(world);
    let produced = pass_as(Duty::Heartbeat, body, baseline, clock, wall).unwrap();
    assert_eq!(
        held_bytes(world),
        before,
        "a heartbeat writes no record and sends no mail"
    );
    produced
}

/// The overseer's launch of `item` under the lane cap `cap`, through the
/// executable over the world's fixtures: its refusal key and fields, with
/// nothing written.
fn real_launch_refusal(world: &World, item: &str, cap: &str) -> (String, Vec<(String, String)>) {
    real_launch_refusal_with_brief(world, item, cap, None)
}

fn real_launch_refusal_with_brief(
    world: &World,
    item: &str,
    cap: &str,
    brief: Option<&Path>,
) -> (String, Vec<(String, String)>) {
    let request = world.dir.path().join("launch-request.json");
    let mut body = json!({"op": "launch-lane", "item": item, "tracker": "linear", "repo": "owner/repo",
            "harness": "claude", "mail_root": world.dir.path().display().to_string(),
            "model": "claude-fable-5-1", "class": CLASS, "class_reason": CLASS_REASON});
    if let Some(brief) = brief {
        body["brief_file"] = json!(brief);
    }
    std::fs::write(&request, body.to_string()).unwrap();
    let before = held_bytes(world);
    let out = isolated()
        .arg("--state-dir")
        .arg(world.dir.path())
        .args(["op", "--fleet", "--request"])
        .arg(&request)
        .env(
            "TMUX",
            format!("{},0,0", world.dir.path().join("no-such.sock").display()),
        )
        .env("AGENT_RUNTIME_TMUX_SESSION", "fleet")
        .env("ORCH_OVERSEER_LANES", cap)
        .env("OVERSEE_WATCH_TRACKER", world.dir.path().join("linear"))
        .env("LINEAR_TEAM", "kendex")
        .env("LANE_MAIL_CLI", lane_mail())
        .env("PATH", tool_path(&[world.dir.path()]))
        .current_dir(world.dir.path())
        .output()
        .unwrap();
    let answer = reply(&out);
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(held_bytes(world), before, "a refused launch writes nothing");
    let fields = answer["refusal"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| {
            (
                pair[0].as_str().unwrap().to_owned(),
                pair[1].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    (
        answer["refusal"]["key"].as_str().unwrap().to_owned(),
        fields,
    )
}

enum RetargetAdmission {
    Named,
    NamedReadOnly,
    Implicit,
    ImplicitWithForeignState,
}

/// A narrowed holder's open pull is retargeted before a second lane asks
/// to widen its own admission. Exercise the real locked `admit` command.
fn retargeted_pull_admit(
    placement: RetargetAdmission,
    included: &[&str],
    excluded: &[&str],
    changed: &str,
    requested: &str,
) {
    let mut world = queued_world();
    let root = world.dir.path();
    git_checkout(root);
    github_skill_under(root);
    publication_git(
        root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/owner/repo.git",
        ],
    );
    let state_dir = if matches!(placement, RetargetAdmission::ImplicitWithForeignState) {
        let foreign = root.join("foreign");
        git_checkout(&foreign);
        publication_git(
            &foreign,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/owner/foreign.git",
            ],
        );
        let state = foreign.join("state");
        std::fs::create_dir(&state).unwrap();
        world.gh(
            "repos/owner/foreign/pulls?state=open&per_page=100&page=1",
            json!({"body": []}),
        );
        state
    } else {
        root.to_path_buf()
    };

    let process = Owned::sleep();
    let mut holder = queue_lane(&world, "KEN-H", "running", Some(&process), included);
    let mut asking = queue_lane(
        &world,
        "KEN-W",
        "running",
        Some(&process),
        &["tools/own.sh"],
    );
    if matches!(
        placement,
        RetargetAdmission::Implicit | RetargetAdmission::ImplicitWithForeignState
    ) {
        holder.as_object_mut().unwrap().remove("repo");
        asking.as_object_mut().unwrap().remove("repo");
    }
    let mut pull = merged_pull(7, "ken-h");
    let head = &pull["head"]["sha"];
    holder["paths_narrowed_publication"] =
        json!({"attempt": "prior", "head": head, "base": "prior-base"});
    holder["pending_pr"] = json!({"pr": 7, "repo": "owner/repo", "head": head});
    holder["touched_excluded"] = json!(excluded);
    let mut lanes = vec![holder, asking];
    if matches!(placement, RetargetAdmission::NamedReadOnly) {
        lanes[0]["read_only"] = json!(true);
        let mut writer = queue_lane(
            &world,
            "KEN-N",
            "running",
            Some(&process),
            &["tools/writer.sh"],
        );
        writer["paths_narrowed_publication"] = lanes[0]["paths_narrowed_publication"].clone();
        lanes.push(writer);
    }
    world.write_fleet(&json!({"issue_id": "oversee", "lanes": lanes}));

    pull["state"] = json!("open");
    pull["merged_at"] = Value::Null;
    let valid_files = json!({"body": [{
        "filename": "src/renamed.sh", "previous_filename": changed, "status": "renamed"
    }]});
    let mut listing = vec![pull.clone()];
    for number in 8..15 {
        let mut fork = pull.clone();
        fork["number"] = json!(number);
        // Even the holder's own branch name does not attribute a fork.
        fork["head"]["repo"]["full_name"] = json!(format!("fork-{number}/repo"));
        world.gh(
            &format!("repos/owner/repo/pulls/{number}"),
            json!({"body": fork}),
        );
        listing.push(fork);
    }
    let mut unrelated = pull.clone();
    unrelated["number"] = json!(15);
    unrelated["head"]["ref"] = json!("unrelated");
    world.gh("repos/owner/repo/pulls/15", json!({"body": unrelated}));
    listing.push(unrelated);
    let list_path = "repos/owner/repo/pulls?state=open&per_page=100&page=1";
    let detail_path = "repos/owner/repo/pulls/7";
    let files_path = "repos/owner/repo/pulls/7/files?per_page=100&page=1";
    world.gh(list_path, json!({"body": listing}));
    pull["changed_files"] = json!(1);
    world.gh(detail_path, json!({"body": pull}));
    world.gh(files_path, valid_files);

    let root = world.dir.path().to_path_buf();
    let file = root.join("paths-request.json");
    std::fs::write(
        &file,
        json!({"item": "KEN-W", "paths": [requested]}).to_string(),
    )
    .unwrap();
    let fleet = state_dir.join(FLEET_FILE_NAME);
    if fleet != world.fleet_path() {
        std::fs::copy(world.fleet_path(), &fleet).unwrap();
    }
    let mut world_before = held_bytes(&world);
    let mut expected: Value = serde_json::from_slice(&std::fs::read(&fleet).unwrap()).unwrap();
    let admit = |world: &World| {
        let out = isolated()
            .arg("--state-dir")
            .arg(&state_dir)
            .args(["admit", "--fleet", "--request"])
            .arg(&file)
            .env("PATH", tool_path(&[&root]))
            .current_dir(&root)
            .output()
            .unwrap();
        (reply(&out), world.gh_calls())
    };
    let (answer, calls) = admit(&world);
    let pull_calls = |calls: &[String]| {
        calls
            .iter()
            .filter(|line| line.contains("repos/owner/repo/pulls"))
            .cloned()
            .collect::<Vec<_>>()
    };
    let assert_selected = |calls: &[String]| {
        let calls = pull_calls(calls);
        assert_eq!(calls.len(), 3, "{calls:?}");
        for (call, path) in calls.iter().zip([list_path, detail_path, files_path]) {
            assert!(
                call.split_ascii_whitespace().any(|word| word == path),
                "{calls:?}"
            );
        }
    };
    assert_selected(&calls);
    assert_eq!(
        answer["refusal"]["key"], "launch-overlap",
        "{answer}, {calls:?}"
    );
    let fields = answer["refusal"]["fields"].as_array().unwrap();
    assert!(fields.contains(&json!(["file", requested])), "{answer}");
    assert!(fields.contains(&json!(["holder", "#7"])), "{answer}");
    let before = std::fs::read(&fleet).unwrap();
    expected["lanes"][1]["refused_path_ask"] = json!({"paths": [requested], "in_scope": []});
    assert_eq!(serde_json::from_slice::<Value>(&before).unwrap(), expected);
    if fleet == world.fleet_path() {
        world_before.insert(fleet.clone(), before.clone());
    }
    assert_eq!(
        held_bytes(&world),
        world_before,
        "only the requested paths change in the fleet record"
    );
    if matches!(placement, RetargetAdmission::ImplicitWithForeignState) {
        assert!(
            calls
                .iter()
                .any(|line| line.contains("repos/owner/repo/pulls?state=open")),
            "{calls:?}"
        );
        assert!(
            calls
                .iter()
                .all(|line| !line.contains("repos/owner/foreign/pulls")),
            "{calls:?}"
        );

        publication_git(&root, &["remote", "remove", "origin"]);
        let (unread, calls_after) = admit(&world);
        assert_eq!(unread["refusal"]["key"], "holders-unreadable", "{unread}");
        let fields = unread["refusal"]["fields"].as_array().unwrap();
        assert!(fields.contains(&json!(["read", "repo"])), "{unread}");
        assert!(
            fields.contains(&json!(["repo", root.canonicalize().unwrap()])),
            "{unread}"
        );
        assert!(
            calls_after[calls.len()..]
                .iter()
                .all(|line| !line.contains("/pulls")),
            "{calls_after:?}"
        );
        assert_eq!(
            std::fs::read(&fleet).unwrap(),
            before,
            "an unread checkout keeps the standing admission"
        );
    }
    if matches!(placement, RetargetAdmission::Named) {
        std::fs::write(
            &file,
            json!({"item": "KEN-W", "paths": ["docs/free.md"]}).to_string(),
        )
        .unwrap();
        pull["changed_files"] = json!(2);
        world.gh(detail_path, json!({"body": pull}));
        let (unread, partial_calls) = admit(&world);
        assert_eq!(unread["refusal"]["key"], "holders-unreadable", "{unread}");
        assert!(
            unread["refusal"]["fields"]
                .as_array()
                .unwrap()
                .contains(&json!(["read", "files"])),
            "{unread}"
        );
        assert_eq!(std::fs::read(&fleet).unwrap(), before);
        assert_selected(&partial_calls[calls.len()..]);
        pull["changed_files"] = json!(1);
        world.gh(detail_path, json!({"body": pull}));
        let (allowed, after) = admit(&world);
        assert_eq!(allowed["ok"], true, "{allowed}");
        assert_eq!(
            allowed["result"]["touched"],
            json!(["docs/free.md", "tools/own.sh"]),
            "{allowed}"
        );
        assert_selected(&after[partial_calls.len()..]);
    }
}

#[test]
fn retargeted_pull_refuses_locked_admit_in_the_implicit_fleet_repo() {
    if isolated_row("retargeted_pull_refuses_locked_admit_in_the_implicit_fleet_repo") {
        retargeted_pull_admit(
            RetargetAdmission::Implicit,
            &[],
            &[],
            "src/a.sh",
            "src/a.sh",
        );
    }
}

#[test]
fn retargeted_pull_refuses_locked_admit_with_fleet_state_in_a_foreign_checkout() {
    if isolated_row("retargeted_pull_refuses_locked_admit_with_fleet_state_in_a_foreign_checkout") {
        retargeted_pull_admit(
            RetargetAdmission::ImplicitWithForeignState,
            &[],
            &[],
            "src/a.sh",
            "src/a.sh",
        );
    }
}

#[test]
fn retargeted_pull_refuses_locked_admit_for_a_released_descendant() {
    if isolated_row("retargeted_pull_refuses_locked_admit_for_a_released_descendant") {
        retargeted_pull_admit(
            RetargetAdmission::Named,
            &["src/a/"],
            &["src/a/data"],
            "src/a",
            "src/a/data",
        );
    }
}

#[test]
fn retargeted_pull_of_a_read_only_owner_still_holds_its_files() {
    if isolated_row("retargeted_pull_of_a_read_only_owner_still_holds_its_files") {
        retargeted_pull_admit(
            RetargetAdmission::NamedReadOnly,
            &[],
            &[],
            "src/a.sh",
            "src/a.sh",
        );
    }
}

#[test]
fn queued_security_fix_requires_current_alert_and_link_reads() {
    if !isolated_row("queued_security_fix_requires_current_alert_and_link_reads") {
        return;
    }
    let mut world = queued_world();
    let token = plant_token(&world, "fixture-overseer");
    let enabled = [
        ("ORCH_SECURITY_ALERTS", "on"),
        ("ORCH_SECURITY_ALERT_TOKEN_FILE", token.to_str().unwrap()),
        ("ORCH_EXTERNAL_TRIAGE", "off"),
    ];
    world.write_fleet(&json!({
        "issue_id": "oversee", "lanes": [], "triaged": [], "fleet_log": [],
        "launch_queue": ["KEN-Q"], "alerts_triaged": [{
            "repo": "owner/repo", "kind": "dependabot", "number": 7,
            "verdict": "filed", "item": "KEN-Q", "reason": "Update the dependency."
        }],
    }));
    let mut pull = merged_pull(8, "dependabot/npm_and_yarn/fixture");
    pull["state"] = json!("open");
    pull["merged_at"] = Value::Null;
    pull["changed_files"] = json!(1);
    pull["user"] = json!({"login": "dependabot[bot]", "type": "Bot"});
    world.gh(
        "repos/owner/repo/pulls?state=open&per_page=100&page=1",
        json!({"body": [pull.clone()]}),
    );
    world.gh("repos/owner/repo/pulls/8", json!({"body": pull}));
    world.gh(
        "repos/owner/repo/pulls/8/files?per_page=100&page=1",
        json!({"body": [{"filename": "src/a.sh"}]}),
    );
    let alerts = "repos/owner/repo/dependabot/alerts?state=open&per_page=100";
    let links = "graphql owner=owner name=repo";
    let issues = "repos/owner/repo/issues?state=open&per_page=100&page=1";
    let open_alerts = json!({"body": [{
        "number": 7, "html_url": "https://github.com/owner/repo/security/dependabot/7",
        "dependency": {"package": {"name": "fixture"}, "manifest_path": "src/a.sh"},
        "security_advisory": {"ghsa_id": "GHSA-aaaa-bbbb-cccc", "severity": "high"},
    }]});
    let linked = json!({"body": {"data": {"repository": {"vulnerabilityAlerts": {
        "pageInfo": {"hasNextPage": false, "endCursor": null},
        "nodes": [{"number": 7, "state": "OPEN", "dependabotUpdate": {"pullRequest": {"number": 8, "state": "OPEN"}}}],
    }}}}});
    world.gh(alerts, open_alerts.clone());
    world.gh(links, linked.clone());
    world.gh(
        "repos/owner/repo/code-scanning/alerts?state=open&per_page=100",
        json!({"body": []}),
    );
    world.gh(
        "repos/owner/repo/secret-scanning/alerts?state=open&hide_secret=true&per_page=100",
        json!({"body": []}),
    );
    let mut github = github::body(world.github_context(
        world.settings(&enabled),
        None,
        &["owner/repo"],
        Shared::default(),
    ));
    let mut baseline = Baseline::default();
    let clock = FakeClock::new();
    let mut wall = SINCE_EPOCH + 1000;
    pass_as(Duty::GitHub, &mut github, &mut baseline, &clock, wall).unwrap();
    assert_eq!(baseline.get("bot-fix", "owner/repo#8"), Some("7"));
    baseline
        .store(&Paths::of(&world.fleet_path()).unwrap().baseline)
        .unwrap();
    let mut heartbeat = queue_heartbeat(&world, &enabled);
    assert_eq!(
        queue_lines(&world, &mut heartbeat, &mut baseline, &clock, wall),
        ["launch-queue KEN-Q verdict=ready"]
    );

    let unavailable = json!({"exit": 1, "stderr": "gh: HTTP 502"});
    let overlap = "launch-queue KEN-Q verdict=launch-overlap file=src/a.sh holder=#8";
    world.gh(issues, unavailable.clone());
    for (source, healthy) in [(alerts, open_alerts), (links, linked)] {
        wall += 240;
        world.gh(source, unavailable.clone());
        let prior = baseline.clone();
        let call_start = world.gh_calls().len();
        assert!(
            pass_as(Duty::GitHub, &mut github, &mut baseline, &clock, wall).is_err(),
            "{source}: the later issues read aborts the GitHub duty"
        );
        let calls = world.gh_calls();
        let calls = &calls[call_start..];
        let failed_source = if source == alerts {
            alerts
        } else {
            "vulnerabilityAlerts"
        };
        let security_read = calls
            .iter()
            .position(|call| call.contains(failed_source))
            .unwrap();
        let issue_read = calls.iter().position(|call| call.contains(issues)).unwrap();
        assert!(security_read < issue_read, "{source}: {calls:?}");
        assert_eq!(
            baseline, prior,
            "{source}: no unread marker reached the baseline"
        );
        assert_eq!(
            queue_lines(&world, &mut heartbeat, &mut baseline, &clock, wall),
            [overlap],
            "{source}",
        );
        world.gh(source, healthy);
    }
    let mut disabled = enabled;
    disabled[0].1 = "off";
    let mut heartbeat = queue_heartbeat(&world, &disabled);
    assert_eq!(
        queue_lines(&world, &mut heartbeat, &mut baseline, &clock, wall + 240),
        [overlap]
    );
}

fn publication_git(dir: &Path, args: &[&str]) -> String {
    let out = program("git")
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .args([
            "-c",
            "user.name=Queue Test",
            "-c",
            "user.email=queue@example.org",
            "-c",
            "gc.auto=0",
            "-c",
            "maintenance.auto=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

fn queue_publication_branch(root: &Path, common: &Path) -> (PathBuf, String, String) {
    let worktree = root.join("w/KEN-H");
    std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();
    std::fs::create_dir_all(common).unwrap();
    let main = |args: &[&str]| publication_git(common, args);
    main(&["init", "-q", "--initial-branch=main"]);
    main(&["config", "gc.auto", "0"]);
    main(&["config", "maintenance.auto", "false"]);
    std::fs::write(
        common.join(".git/info/exclude"),
        "/tmp/\n/kendex.settings.toml\n",
    )
    .unwrap();
    main(&["commit", "--allow-empty", "-qm", "base"]);
    let base = main(&["rev-parse", "HEAD"]);
    main(&[
        "worktree",
        "add",
        "-qb",
        "ken-h",
        worktree.to_str().unwrap(),
    ]);
    std::fs::create_dir_all(worktree.join("src")).unwrap();
    std::fs::create_dir_all(worktree.join("tools")).unwrap();
    let git = |args: &[&str]| publication_git(&worktree, args);
    for path in ["src/b.sh", "tools/keep.sh"] {
        std::fs::write(worktree.join(path), "published\n").unwrap();
    }
    git(&["add", "src/b.sh", "tools/keep.sh"]);
    git(&["commit", "-qm", "holder work"]);
    let head = git(&["rev-parse", "HEAD"]);
    let remote = root.join("origin.git");
    git(&["init", "--bare", remote.to_str().unwrap()]);
    publication_git(&remote, &["config", "gc.auto", "0"]);
    publication_git(&remote, &["config", "maintenance.auto", "false"]);
    git(&["remote", "add", "origin", remote.to_str().unwrap()]);
    (worktree, base, head)
}

fn publication_send(repo: &str, base: &str, head: &str) -> Value {
    json!({
        "version": 1, "publisher": 1, "repositories": [format!("https://github.com/{repo}.git")],
        "observations": [null], "ref": "refs/heads/ken-h", "head": head,
        "lease": null, "before": base,
    })
}

const CONNECTED_REF: &str = "repos/owner/published/git/ref/heads/ken-h";

fn publication_ref(world: &mut World, endpoint: &str, head: &str) {
    world.gh(
        endpoint,
        json!({"body": {"ref": "refs/heads/ken-h", "object": {"sha": head}}}),
    );
}

fn connected_publication(
    world: &mut World,
    common: &Path,
    worktree: &Path,
    base: &str,
    head: &str,
) -> (Owned, PathBuf) {
    github_skill_under(world.dir.path());
    std::fs::write(
        worktree.join("kendex.settings.toml"),
        "[env]\nORCH_STATE_DIR = \"connected-state\"\n",
    )
    .unwrap();
    let process = Owned::sleep();
    let mut holder = queue_lane(world, "KEN-H", "running", Some(&process), &["src/"]);
    holder["mail_root"] = json!(worktree);
    holder["repo"] = json!("owner/connected");
    holder["surface"] = json!("tmux");
    holder["tier"] = json!("standard");
    world.write_fleet(&json!({"issue_id": "oversee", "lanes": [holder]}));

    let item = orch_runtime::state::item_path(&common.join("connected-state"), "KEN-H");
    std::fs::create_dir_all(item.parent().unwrap()).unwrap();
    std::fs::write(
        &item,
        json!({
            "dev_round_id": "accepted",
            "stages": [{"kind": "implement", "round_id": "accepted", "start": SINCE_EPOCH + 1,
                "end": SINCE_EPOCH + 2, "outcome": "pass"}],
            "push_attempt": {"id": "connected-push", "state": "confirmed", "mode": "branch",
                "head": head, "hold_base": base, "at": SINCE_EPOCH + 3, "clean_worktree": true,
                "send": publication_send("owner/published", base, head),
                "branch_pull": {"number": 7, "worktree": worktree}},
        })
        .to_string(),
    )
    .unwrap();
    quiet_audits(world, "owner/connected");
    world.gh(
        &format!("repos/owner/connected/compare/{base}...{head}"),
        json!({"body": {"files": [{"filename": "src/b.sh"}, {"filename": "tools/keep.sh"}]}}),
    );
    publication_ref(world, CONNECTED_REF, head);
    (process, item)
}

fn connected_publication_pass(world: &World, root: &Path) -> Produced {
    connected_publication_pass_with_gh(world, root, &root.join("gh"))
}

fn connected_publication_pass_with_gh(world: &World, root: &Path, gh: &Path) -> Produced {
    let mut context = queue_context(world, &[("ORCH_CONNECTED_REPOS", "owner/connected")]);
    context.gh = gh.to_path_buf();
    connected_publication_pass_with_context(context, root)
}

fn connected_publication_pass_with_context(
    mut context: heartbeat::Context,
    root: &Path,
) -> Produced {
    context.settings.roots.project = root.to_path_buf();
    context.repos.push("owner/connected".to_owned());
    pass_as(
        Duty::Heartbeat,
        &mut heartbeat::body(context),
        &mut Baseline::default(),
        &FakeClock::new(),
        SINCE_EPOCH + 1000,
    )
    .unwrap()
}

#[test]
fn a_connected_publication_reads_workflow_state_from_its_common_checkout() {
    const CASE: &str = "a_connected_publication_reads_workflow_state_from_its_common_checkout";
    if !isolated_row(CASE) {
        return;
    }
    let mut world = queued_world();
    let root = world.dir.path().canonicalize().unwrap();
    let common = root.join("connected");
    let (worktree, base, head) = queue_publication_branch(&root, &common);
    publication_git(&worktree, &["push", "origin", "HEAD:refs/heads/ken-h"]);
    let (_process, item) = connected_publication(&mut world, &common, &worktree, &base, &head);
    let original = std::fs::read(&item).unwrap();
    let mut mismatched: Value = serde_json::from_slice(&original).unwrap();
    mismatched["push_attempt"]["branch_pull"]["worktree"] = json!(common);
    std::fs::write(&item, mismatched.to_string()).unwrap();
    assert_connected_hold_without_destination_read(&world, &root);
    std::fs::write(item, original).unwrap();
    let alias = root.join("linked-w");
    std::os::unix::fs::symlink(worktree.parent().unwrap(), &alias).unwrap();
    let mut fleet = world.fleet();
    fleet["lanes"][0]["mail_root"] = json!(alias.join(worktree.file_name().unwrap()));
    world.write_fleet(&fleet);
    let report = connected_publication_pass(&world, &root);
    assert_eq!(
        world.fleet()["lanes"][0]["touched"],
        json!(["src/b.sh"]),
        "{:?}",
        report.failed
    );
    assert!(
        rendered(&report)
            .iter()
            .any(|line| line.starts_with(&format!("launch-hold-narrowed item=KEN-H head={head} ")))
    );
}

#[test]
#[cfg(target_os = "linux")]
fn connected_publication_reads_run_without_the_launch_lock() {
    const CASE: &str = "connected_publication_reads_run_without_the_launch_lock";
    let Some(bin) = std::env::var_os("ORCH_PUBLICATION_PROBE_BIN") else {
        agent_runtime();
        let bin = tempfile::tempdir().unwrap();
        let real_git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("git"))
            .find(|path| path.is_file())
            .unwrap();
        write_executable(
            &bin.path().join("git"),
            format!(
                "#!/bin/sh\n\
                 case \"$*\" in\n\
                   '--no-optional-locks '*\\ status\\ *) '{}' status ;;\n\
                   '--no-optional-locks '*\\ ls-files\\ *) '{}' index ;;\n\
                 esac\n\
                 exec '{}' \"$@\"\n",
                bin.path().join("probe").display(),
                bin.path().join("probe").display(),
                real_git.display(),
            ),
        );
        let out = program(std::env::current_exe().unwrap())
            .args([CASE, "--exact"])
            .env("ORCH_TEST_ISOLATED_ROW", CASE)
            .env("ORCH_PUBLICATION_PROBE_BIN", bin.path())
            .env("PATH", tool_path(&[bin.path()]))
            .output()
            .unwrap();
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            stderr(&out)
        );
        return;
    };
    let bin = PathBuf::from(bin);
    let mut world = queued_world();
    let root = world.dir.path().canonicalize().unwrap();
    let common = root.join("connected");
    let (worktree, base, head) = queue_publication_branch(&root, &common);
    let (_process, _) = connected_publication(&mut world, &common, &worktree, &base, &head);
    let observations = root.join("launch-lock-probes");
    write_executable(
        &bin.join("probe"),
        format!(
            "#!/bin/sh\n\
             result=unavailable\n\
             if flock -n '{}.launch.lock' -c ':'; then result=free; fi\n\
             printf '%s %s\\n' \"$1\" \"$result\" >> '{}'\n",
            world.fleet_path().display(),
            observations.display(),
        ),
    );
    let gh = bin.join("gh-probe");
    write_executable(
        &gh,
        format!(
            "#!/bin/sh\n\
             if [ \"$2\" = '{CONNECTED_REF}' ]; then '{}' destination; fi\n\
             exec '{}' \"$@\"\n",
            bin.join("probe").display(),
            root.join("gh").display(),
        ),
    );
    let report = connected_publication_pass_with_gh(&world, &root, &gh);
    let observed = lines(&observations);
    for operation in ["status", "index", "destination"] {
        let at_read: Vec<_> = observed
            .iter()
            .filter(|line| {
                line.split_once(' ')
                    .is_some_and(|(kind, _)| kind == operation)
            })
            .collect();
        assert!(!at_read.is_empty(), "no lock probe reached {operation}");
        assert!(
            at_read.iter().all(|line| line.ends_with(" free")),
            "launch lock unavailable during {operation}: {at_read:?}"
        );
    }
    assert_eq!(
        world.fleet()["lanes"][0]["touched"],
        json!(["src/b.sh"]),
        "{:?}",
        report.failed
    );
}

fn assert_connected_hold_without_destination_read(world: &World, root: &Path) {
    let report = connected_publication_pass(world, root);
    assert_eq!(
        world.fleet()["lanes"][0]["touched"],
        json!(["src/"]),
        "unproved checkout released its hold: {:?}",
        report.failed
    );
    assert!(
        !world
            .gh_calls()
            .iter()
            .any(|call| call.contains(CONNECTED_REF))
    );
}

#[test]
fn a_connected_publication_keeps_a_replaced_symlink() {
    if !isolated_row("a_connected_publication_keeps_a_replaced_symlink") {
        return;
    }
    let mut world = queued_world();
    let root = world.dir.path().canonicalize().unwrap();
    let common = root.join("connected");
    let (worktree, base, _) = queue_publication_branch(&root, &common);
    let git = |args: &[&str]| publication_git(&worktree, args);
    let link = worktree.join("src/link");
    std::os::unix::fs::symlink("b.sh", &link).unwrap();
    git(&["add", "src/link"]);
    git(&["commit", "-qm", "tracked symlink"]);
    let head = git(&["rev-parse", "HEAD"]);
    git(&["push", "origin", "HEAD:refs/heads/ken-h"]);
    publication_git(&common, &["config", "core.symlinks", "true"]);
    git(&["config", "extensions.worktreeConfig", "true"]);
    git(&["config", "--worktree", "core.symlinks", "false"]);
    std::fs::remove_file(&link).unwrap();
    std::fs::write(link, "b.sh").unwrap();
    let (_process, _) = connected_publication(&mut world, &common, &worktree, &base, &head);
    assert_connected_hold_without_destination_read(&world, &root);
}

#[test]
fn a_connected_publication_keeps_index_entries_git_was_told_not_to_check() {
    if !isolated_row("a_connected_publication_keeps_index_entries_git_was_told_not_to_check") {
        return;
    }
    for flag in ["--assume-unchanged", "--skip-worktree"] {
        let mut world = queued_world();
        let root = world.dir.path().canonicalize().unwrap();
        let common = root.join("connected");
        let (worktree, base, _) = queue_publication_branch(&root, &common);
        let git = |args: &[&str]| publication_git(&worktree, args);
        let link = worktree.join("src/link");
        std::os::unix::fs::symlink("b.sh", &link).unwrap();
        git(&["add", "src/link"]);
        git(&["commit", "-qm", "tracked symlink"]);
        let head = git(&["rev-parse", "HEAD"]);
        git(&["update-index", flag, "src/link"]);
        std::fs::remove_file(&link).unwrap();
        std::fs::write(link, "b.sh").unwrap();
        let (_process, _) = connected_publication(&mut world, &common, &worktree, &base, &head);
        assert_connected_hold_without_destination_read(&world, &root);
    }
}

#[test]
fn a_connected_publication_keeps_other_flagged_entries() {
    if !isolated_row("a_connected_publication_keeps_other_flagged_entries") {
        return;
    }
    for sparse in [false, true] {
        let mut world = queued_world();
        let root = world.dir.path().canonicalize().unwrap();
        let common = root.join("connected");
        let (worktree, base, head) = queue_publication_branch(&root, &common);
        let git = |args: &[&str]| publication_git(&worktree, args);
        if sparse {
            git(&["sparse-checkout", "set", "src"]);
            assert!(!worktree.join("tools/keep.sh").exists());
        } else {
            git(&[
                "-c",
                "core.ignoreStat=true",
                "update-index",
                "--really-refresh",
            ]);
            assert!(git(&["ls-files", "-v", "--", "src/b.sh"]).starts_with("h "));
        }
        let (_process, _) = connected_publication(&mut world, &common, &worktree, &base, &head);
        assert_connected_hold_without_destination_read(&world, &root);
    }
}

#[test]
fn a_connected_publication_releases_a_worktree_managed_tracked_link() {
    const CASE: &str = "a_connected_publication_releases_a_worktree_managed_tracked_link";
    let cli = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../worktree/scripts/worktree");
    if std::env::var_os("ORCH_TEST_ISOLATED_ROW").is_none() {
        agent_runtime();
        let cwd = tempfile::tempdir().unwrap();
        let out = program(std::env::current_exe().unwrap())
            .args([CASE, "--exact"])
            .env("ORCH_TEST_ISOLATED_ROW", CASE)
            .current_dir(cwd.path())
            .output()
            .unwrap();
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            stderr(&out)
        );
        return;
    }
    let mut world = queued_world();
    let root = world.dir.path().canonicalize().unwrap();
    let common = root.join("connected");
    let (worktree, base, head) = queue_publication_branch(&root, &common);
    let link_settings = common.join("kendex.settings.toml");
    let configured = "[env]\nWORKTREE_SYMLINKS = \"src/b.sh\"\n";
    std::fs::write(&link_settings, configured).unwrap();
    std::fs::create_dir(common.join("src")).unwrap();
    std::fs::write(common.join("src/b.sh"), "shared\n").unwrap();
    let out = program(&cli)
        .current_dir(&common)
        .arg("fix-links")
        .arg(&worktree)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(worktree.join("src/b.sh").is_symlink());
    let (_process, _) = connected_publication(&mut world, &common, &worktree, &base, &head);
    std::fs::write(
        root.join(".env.local"),
        format!("WORKTREE_CLI='{}'\n", cli.display()),
    )
    .unwrap();
    let pass = || {
        let extra = [("ORCH_CONNECTED_REPOS", "owner/connected")];
        let mut context = queue_context(&world, &extra);
        context.settings = world.settings_with_private_env(&extra, true);
        assert_eq!(context.settings.worktree_cli, cli);
        connected_publication_pass_with_context(context, &root)
    };
    std::fs::write(&link_settings, "[env]\nWORKTREE_SYMLINKS = \"\"\n").unwrap();
    pass();
    assert_eq!(world.fleet()["lanes"][0]["touched"], json!(["src/"]));
    assert!(
        !world
            .gh_calls()
            .iter()
            .any(|call| call.contains(CONNECTED_REF))
    );
    std::fs::write(link_settings, configured).unwrap();
    let report = pass();
    assert_eq!(
        world.fleet()["lanes"][0]["touched"],
        json!(["src/b.sh"]),
        "{:?}",
        report.failed
    );
}

#[test]
fn a_connected_publication_keeps_a_draft_in_a_deinitialized_submodule() {
    if !isolated_row("a_connected_publication_keeps_a_draft_in_a_deinitialized_submodule") {
        return;
    }
    let mut world = queued_world();
    let root = world.dir.path().canonicalize().unwrap();
    let common = root.join("connected");
    let (worktree, base, _) = queue_publication_branch(&root, &common);
    let git = |args: &[&str]| publication_git(&worktree, args);
    git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        common.to_str().unwrap(),
        "src/module",
    ]);
    git(&["commit", "-qm", "tracked submodule"]);
    let head = git(&["rev-parse", "HEAD"]);
    git(&["push", "origin", "HEAD:refs/heads/ken-h"]);
    git(&["submodule", "deinit", "--", "src/module"]);
    assert!(!worktree.join("src/module/.git").exists());
    let draft = worktree.join("src/module/draft");
    std::fs::write(&draft, "unpublished").unwrap();
    let (_process, _) = connected_publication(&mut world, &common, &worktree, &base, &head);
    assert_connected_hold_without_destination_read(&world, &root);
    std::fs::remove_file(draft).unwrap();
    connected_publication_pass(&world, &root);
    assert_eq!(world.fleet()["lanes"][0]["touched"], json!(["src/b.sh"]));
}

fn connected_nested_submodule(world: &mut World, root: &Path) -> (Owned, PathBuf) {
    let common = root.join("connected");
    let (worktree, base, _) = queue_publication_branch(root, &common);
    let parent = root.join("parent");
    std::fs::create_dir(&parent).unwrap();
    let parent_git = |args: &[&str]| publication_git(&parent, args);
    parent_git(&["init", "-q"]);
    parent_git(&["config", "gc.auto", "0"]);
    parent_git(&["config", "maintenance.auto", "false"]);
    parent_git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        common.to_str().unwrap(),
        "nested",
    ]);
    parent_git(&[
        "config",
        "-f",
        ".gitmodules",
        "submodule.nested.ignore",
        "all",
    ]);
    parent_git(&["add", ".gitmodules"]);
    parent_git(&["commit", "-qm", "tracked nested submodule"]);
    let git = |args: &[&str]| publication_git(&worktree, args);
    git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        parent.to_str().unwrap(),
        "src/module",
    ]);
    git(&["commit", "-qm", "tracked parent submodule"]);
    let head = git(&["rev-parse", "HEAD"]);
    git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "update",
        "--init",
        "--recursive",
    ]);
    let (process, _) = connected_publication(world, &common, &worktree, &base, &head);
    (process, worktree.join("src/module/nested"))
}

#[test]
fn a_connected_publication_keeps_nested_submodule_drafts() {
    if !isolated_row("a_connected_publication_keeps_nested_submodule_drafts") {
        return;
    }
    for deinitialized in [true, false] {
        let mut world = queued_world();
        let root = world.dir.path().canonicalize().unwrap();
        let (_process, nested) = connected_nested_submodule(&mut world, &root);
        if deinitialized {
            publication_git(
                nested.parent().unwrap(),
                &["submodule", "deinit", "--", "nested"],
            );
        }
        assert_eq!(!nested.join(".git").exists(), deinitialized);
        let draft = nested.join("draft");
        std::fs::write(&draft, "unpublished").unwrap();
        assert_connected_hold_without_destination_read(&world, &root);
        std::fs::remove_file(draft).unwrap();
        connected_publication_pass(&world, &root);
        assert_eq!(world.fleet()["lanes"][0]["touched"], json!(["src/b.sh"]));
    }
}

#[test]
fn a_connected_publication_keeps_an_unreadable_submodule_draft() {
    const CASE: &str = "a_connected_publication_keeps_an_unreadable_submodule_draft";
    let Some(bin) = std::env::var_os("ORCH_PUBLICATION_WARNING_BIN") else {
        agent_runtime();
        let bin = tempfile::tempdir().unwrap();
        let git = orch_runtime::ready::on_path("git").unwrap();
        write_executable(
            &bin.path().join("git"),
            format!(
                r#"#!/bin/sh
if [ "${{PWD##*/}}" = nested ]; then
  case " $* " in
    *" --no-optional-locks "*" status "*)
      if [ -f '{bin}/warn-status' ]; then
        printf '%s\n' 'warning: could not open directory unreadable/' >&2
        exit 0
      fi ;;
    *" --no-optional-locks "*" ls-files "*)
      if [ -f '{bin}/warn-index' ]; then
        printf '%s\n' 'warning: index evidence unreadable' >&2
      fi ;;
  esac
fi
exec '{git}' "$@"
"#,
                bin = bin.path().display(),
                git = git.display(),
            ),
        );
        let out = program(std::env::current_exe().unwrap())
            .args([CASE, "--exact"])
            .env("ORCH_TEST_ISOLATED_ROW", CASE)
            .env("ORCH_PUBLICATION_WARNING_BIN", bin.path())
            .env("PATH", tool_path(&[bin.path()]))
            .output()
            .unwrap();
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            stderr(&out)
        );
        return;
    };
    let bin = PathBuf::from(bin);
    let mut world = queued_world();
    let root = world.dir.path().canonicalize().unwrap();
    let (_process, nested) = connected_nested_submodule(&mut world, &root);
    let dir = nested.join("unreadable");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("draft"), "unpublished").unwrap();
    let permissions = std::fs::metadata(&dir).unwrap().permissions();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
    let status_marker = bin.join("warn-status");
    let needs_shim = std::fs::read_dir(&dir).is_ok();
    if needs_shim {
        std::fs::write(&status_marker, "").unwrap();
    }
    let status = connected_publication_pass(&world, &root);
    std::fs::set_permissions(&dir, permissions).unwrap();
    let check = |report: Produced, operation| {
        assert_eq!(
            world.fleet()["lanes"][0]["touched"],
            json!(["src/"]),
            "{operation}"
        );
        assert!(
            !world
                .gh_calls()
                .iter()
                .any(|call| call.contains(CONNECTED_REF))
        );
        assert!(
            report
                .failed
                .unwrap_or_default()
                .contains(&format!("read=worktree-status cause={operation}"))
        );
    };
    check(status, "publication-status");
    if needs_shim {
        std::fs::remove_file(status_marker).unwrap();
    }
    std::fs::remove_file(dir.join("draft")).unwrap();
    std::fs::write(bin.join("warn-index"), "").unwrap();
    check(
        connected_publication_pass(&world, &root),
        "publication-index",
    );
}

#[test]
fn a_connected_publication_requires_every_initialized_childs_recorded_commit() {
    if !isolated_row("a_connected_publication_requires_every_initialized_childs_recorded_commit") {
        return;
    }
    let mut world = queued_world();
    let root = world.dir.path().canonicalize().unwrap();
    let (_process, nested) = connected_nested_submodule(&mut world, &root);
    let git = |args: &[&str]| publication_git(&nested, args);
    let recorded = git(&["rev-parse", "HEAD"]);
    git(&["switch", "--orphan", "unborn"]);
    assert!(git(&["ls-files"]).is_empty());
    assert_connected_hold_without_destination_read(&world, &root);
    git(&["switch", "--detach", &recorded]);
    git(&["commit", "--allow-empty", "-qm", "unpublished child commit"]);
    assert_connected_hold_without_destination_read(&world, &root);
    git(&["switch", "--detach", &recorded]);
    connected_publication_pass(&world, &root);
    assert_eq!(world.fleet()["lanes"][0]["touched"], json!(["src/b.sh"]));
}

#[test]
fn a_connected_publication_respects_checkout_executable_bits_and_the_live_destination() {
    if !isolated_row(
        "a_connected_publication_respects_checkout_executable_bits_and_the_live_destination",
    ) {
        return;
    }
    let mut world = queued_world();
    let root = world.dir.path().canonicalize().unwrap();
    let common = root.join("connected");
    let (worktree, base, _) = queue_publication_branch(&root, &common);
    let git = |args: &[&str]| publication_git(&worktree, args);
    git(&["update-index", "--chmod=+x", "src/b.sh"]);
    git(&["commit", "-qm", "tracked executable"]);
    let head = git(&["rev-parse", "HEAD"]);
    let (_process, item) = connected_publication(&mut world, &common, &worktree, &base, &head);
    let mut workflow: Value = serde_json::from_slice(&std::fs::read(&item).unwrap()).unwrap();
    let attempt = &mut workflow["push_attempt"];
    attempt.as_object_mut().unwrap().remove("branch_pull");
    attempt["send"]["repositories"]
        .as_array_mut()
        .unwrap()
        .push(json!("https://github.com/owner/mirror.git"));
    attempt["send"]["observations"]
        .as_array_mut()
        .unwrap()
        .push(Value::Null);
    std::fs::write(item, workflow.to_string()).unwrap();

    // core.filemode=false models Git's view when a filesystem
    // drops the executable bit. The mode-capable checkout sees the same
    // missing bit as an edit.
    git(&["push", "origin", "HEAD:refs/heads/ken-h"]);
    publication_git(&common, &["config", "core.filemode", "true"]);
    assert_connected_hold_without_destination_read(&world, &root);
    git(&["config", "extensions.worktreeConfig", "true"]);
    git(&["config", "--worktree", "core.filemode", "false"]);
    git(&["update-ref", "refs/remotes/origin/ken-h", &base]);
    let mirror = "repos/owner/mirror/git/ref/heads/ken-h";
    publication_ref(&mut world, mirror, &base);
    connected_publication_pass(&world, &root);
    assert_eq!(world.fleet()["lanes"][0]["touched"], json!(["src/"]));

    publication_ref(&mut world, mirror, &head);
    let report = connected_publication_pass(&world, &root);
    assert_eq!(
        world.fleet()["lanes"][0]["touched"],
        json!(["src/b.sh"]),
        "clean checkout and matching live destination did not release the hold: {:?}",
        report.failed
    );
    assert_eq!(
        world
            .gh_calls()
            .iter()
            .filter(|call| call.contains(mirror))
            .count(),
        2,
        "both live destination tips must be checked"
    );
}

#[test]
fn a_clean_publication_releases_a_running_holders_unused_paths_on_the_next_queue_pass() {
    const CASE: &str =
        "a_clean_publication_releases_a_running_holders_unused_paths_on_the_next_queue_pass";
    if !isolated_row(CASE) {
        return;
    }
    let mut world = queued_world();
    let root = world.dir.path().canonicalize().unwrap();
    let (worktree, base, head) = queue_publication_branch(&root, &root);
    github_skill_under(&root);
    let git = |args: &[&str]| publication_git(&worktree, args);
    let comparison = format!("repos/owner/repo/compare/{base}...{head}");
    let changed =
        json!({"body": {"files": [{"filename": "src/b.sh"}, {"filename": "tools/keep.sh"}]}});
    world.gh(&comparison, changed.clone());

    let process = Owned::sleep();
    let initial = [
        "src/",
        "src/b.sh",
        "tools/carried.sh",
        "tools/keep.sh",
        "tools/unused.sh",
    ];
    let mut holder = queue_lane(&world, "KEN-H", "running", Some(&process), &initial);
    holder["mail_root"] = json!(worktree);
    holder["surface"] = json!("tmux");
    holder["tier"] = json!("standard");
    holder["pending_pr"] = json!({"pr": 7, "repo": "owner/repo", "head": head});
    holder["carried"] = json!([{
        "item": "KEN-J", "at": SINCE, "paths": ["src/b.sh", "tools/carried.sh"],
    }]);
    world.write_fleet(&json!({
        "issue_id": "oversee", "launch_queue": ["KEN-Q"], "lanes": [holder],
    }));
    let item = orch_runtime::state::item_path(&root, "KEN-H");
    std::fs::create_dir_all(item.parent().unwrap()).unwrap();
    let mut workflow = json!({
        "dev_round_id": "accepted",
        "stages": [{
            "kind": "implement", "round_id": "accepted", "start": SINCE_EPOCH + 1,
            "end": SINCE_EPOCH + 2, "outcome": "pass",
        }],
        "push_attempt": {
            "id": "push-first", "state": "confirmed", "mode": "branch", "head": head, "hold_base": base,
            "at": SINCE_EPOCH + 3, "clean_worktree": true,
            "send": publication_send("owner/repo", &base, &head),
        },
    });
    let write_workflow = |value: &Value| {
        std::fs::write(&item, serde_json::to_vec(value).unwrap()).unwrap();
    };
    write_workflow(&workflow);
    let clock = FakeClock::new();
    let mut baseline = Baseline::default();
    let mut context = queue_context(&world, &[("ORCH_OVERSEER_LANES", "4")]);
    context.settings.roots.project.clone_from(&root);
    let mut body = heartbeat::body(context);
    let overlap = ["launch-queue KEN-Q verdict=launch-overlap file=src/a.sh holder=KEN-H"];
    let destination = "repos/owner/repo/git/ref/heads/ken-h";
    publication_ref(&mut world, destination, &base);
    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1000),
        overlap,
    );
    assert_eq!(
        real_launch_refusal(&world, "KEN-Q", "1").0,
        "launch-overlap"
    );

    git(&["push", "origin", "HEAD:refs/heads/ken-h"]);
    publication_ref(&mut world, destination, &head);
    let refusal = format!("hold-evidence-unread head={head} cause=publication-status: fixture");
    let mut refused = workflow.clone();
    let attempt = refused["push_attempt"].as_object_mut().unwrap();
    attempt.remove("clean_worktree");
    attempt.remove("hold_base");
    attempt.insert("hold_evidence_unread".to_owned(), json!(refusal));
    write_workflow(&refused);
    let unread = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1100);
    assert!(unread.failed.unwrap_or_default().contains(&format!(
        "launch-hold-narrow-unread item=KEN-H head={head} read=publisher-proof cause={refusal}"
    )));
    git(&["switch", "--detach", &head]);
    let detached = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1170);
    assert!(
        !detached
            .failed
            .unwrap_or_default()
            .contains("launch-hold-narrow-unread"),
    );
    git(&["switch", "ken-h"]);
    write_workflow(&workflow);

    let scratch = worktree.join("src/wip.sh");
    std::fs::write(&scratch, "unpublished\n").unwrap();
    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1240),
        overlap,
    );
    std::fs::remove_file(&scratch).unwrap();
    let old_workflow = workflow.clone();
    workflow["stages"].as_array_mut().unwrap().push(json!({
        "kind": "dev", "round_id": "new-round", "start": SINCE_EPOCH + 1250,
    }));
    write_workflow(&workflow);
    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1480),
        overlap,
    );
    write_workflow(&old_workflow);
    let original_fleet = world.fleet();
    let mut later_session = original_fleet.clone();
    later_session["lanes"][0]["session_since"] =
        json!(agent_runtime::clock::iso_utc(SINCE_EPOCH + 1481));
    world.write_fleet(&later_session);
    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1700),
        overlap,
    );
    world.write_fleet(&original_fleet);
    let admit = |request: Value| {
        let file = root.join("paths-request.json");
        std::fs::write(&file, serde_json::to_vec(&request).unwrap()).unwrap();
        let out = isolated()
            .arg("--state-dir")
            .arg(&root)
            .args(["admit", "--fleet", "--request"])
            .arg(&file)
            .env("ORCH_OVERSEER_LANES", "4")
            .env("OVERSEE_WATCH_TRACKER", root.join("linear"))
            .env("LINEAR_TEAM", "kendex")
            .env("LANE_MAIL_CLI", lane_mail())
            .env("PATH", tool_path(&[&root]))
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(out.status.success(), "{request}: {}", stderr(&out));
    };
    admit(json!({"item": "KEN-H", "paths": ["tools/readmitted.sh"]}));
    let pass = pass_as(
        Duty::Heartbeat,
        &mut body,
        &mut baseline,
        &clock,
        SINCE_EPOCH + 1720,
    )
    .unwrap();
    assert_eq!(rendered_queue(&pass), ["launch-queue KEN-Q verdict=ready"]);
    let lane = &world.fleet()["lanes"][0];
    let retained = json!([
        "src/b.sh",
        "tools/carried.sh",
        "tools/keep.sh",
        "tools/readmitted.sh"
    ]);
    assert_eq!(lane["touched"], retained);
    assert_eq!(lane["touched_excluded"], json!([]));
    assert!(rendered(&pass).iter().any(|line| {
        line.strip_prefix(&format!(
            "launch-hold-narrowed item=KEN-H head={head} admitted="
        ))
        .and_then(|set| serde_json::from_str::<Value>(set).ok())
            == Some(json!({"include": retained, "exclude": []}))
    }));
    assert_eq!(real_launch_refusal(&world, "KEN-Q", "1").0, "cap-reached");

    admit(json!({"item": "KEN-H", "unjoin": "KEN-J"}));
    let after_unjoin = world.fleet();
    let lane = &after_unjoin["lanes"][0];
    assert_eq!(
        lane["touched"],
        json!(["src/b.sh", "tools/keep.sh", "tools/readmitted.sh"])
    );
    assert!(lane.get("carried").is_none());

    git(&["push", "origin", "HEAD:refs/heads/ken-h"]);
    workflow = old_workflow;
    workflow["push_attempt"]["id"] = json!("push-again");
    workflow["push_attempt"]["at"] = json!(
        lane["paths_admitted_at"]["tools/readmitted.sh"]
            .as_u64()
            .unwrap()
            + 1
    );
    write_workflow(&workflow);
    world.gh(
        &comparison,
        json!({"exit": 1, "stderr": "fixture compare unavailable"}),
    );
    let unread = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1960);
    assert!(unread.failed.unwrap_or_default().contains(&format!(
        "launch-hold-narrow-unread item=KEN-H head={head} read=comparison"
    )));
    assert_eq!(world.fleet()["lanes"][0]["touched"], lane["touched"]);

    world.gh(&comparison, changed);
    let republished = pass_as(
        Duty::Heartbeat,
        &mut body,
        &mut baseline,
        &clock,
        SINCE_EPOCH + 2200,
    )
    .unwrap();
    assert_eq!(
        world.fleet()["lanes"][0]["touched"],
        json!(["src/b.sh", "tools/keep.sh"]),
        "{:?}",
        republished.failed,
    );

    let mut pull = merged_pull(7, "ken-h");
    let pr_base = pull["base"]["sha"].as_str().unwrap().to_owned();
    pull["state"] = json!("open");
    pull["merged_at"] = Value::Null;
    pull["head"]["sha"] = json!(head);
    world.gh(
        "repos/owner/repo/pulls?state=open&per_page=100&page=1",
        json!({"body": [pull.clone()]}),
    );
    pull["changed_files"] = json!(1);
    world.gh("repos/owner/repo/pulls/7", json!({"body": pull.clone()}));
    let pull_files = "repos/owner/repo/pulls/7/files?per_page=100&page=1";
    world.gh(pull_files, json!({"body": [{"filename": "src/b.sh"}]}));
    world.gh(
        &format!("repos/owner/repo/compare/{pr_base}...{head}"),
        json!({"body": {"files": [{"filename": "src/b.sh"}]}}),
    );
    let retargeted = pass_as(
        Duty::Heartbeat,
        &mut body,
        &mut baseline,
        &clock,
        SINCE_EPOCH + 2440,
    )
    .unwrap();
    assert_eq!(
        world.fleet()["lanes"][0]["touched"],
        json!(["src/b.sh"]),
        "{:?}",
        retargeted.failed,
    );

    for (index, files, remaining) in [
        (1, vec!["src/a.sh", "src/b.sh"], vec!["src/b.sh"]),
        (2, vec!["src/a.sh"], vec![]),
    ] {
        let base = format!("{index:040x}");
        pull["base"]["sha"] = json!(base);
        pull["changed_files"] = json!(files.len());
        let changes: Vec<Value> = files.iter().map(|file| json!({"filename": file})).collect();
        world.gh(
            "repos/owner/repo/pulls?state=open&per_page=100&page=1",
            json!({"body": [pull.clone()]}),
        );
        world.gh("repos/owner/repo/pulls/7", json!({"body": pull.clone()}));
        world.gh(pull_files, json!({"body": changes}));
        world.gh(
            &format!("repos/owner/repo/compare/{base}...{head}"),
            json!({"body": {"files": changes}}),
        );
        let report = pass_as(
            Duty::Heartbeat,
            &mut body,
            &mut baseline,
            &clock,
            SINCE_EPOCH + 2440 + index * 240,
        )
        .unwrap();
        assert!(
            rendered_queue(&report)
                .iter()
                .any(|line| line
                    == "launch-queue KEN-Q verdict=launch-overlap file=src/a.sh holder=#7"),
            "{:?}",
            rendered_queue(&report)
        );
        assert_eq!(world.fleet()["lanes"][0]["touched"], json!(remaining));
        let (key, fields) = real_launch_refusal(&world, "KEN-Q", "4");
        assert_eq!(key, "launch-overlap");
        assert!(fields.contains(&("holder".to_owned(), "#7".to_owned())));
    }
}

#[test]
fn a_hosted_publication_requires_the_attached_head_and_exact_remote_ref() {
    const CASE: &str = "a_hosted_publication_requires_the_attached_head_and_exact_remote_ref";
    if !isolated_row(CASE) {
        return;
    }
    if std::env::var("GH_HOST").as_deref() != Ok("github.invalid") {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([CASE, "--exact"])
            .env("GH_HOST", "github.invalid")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            stderr(&out)
        );
        return;
    }
    let mut world = queued_world();
    let root = world.dir.path().to_path_buf();
    github_skill_under(&root);
    let disk = root.join("host-disk");
    let checkout = disk.join("remote/KEN-H");
    let gitdir = "/remote/clone/.git/worktrees/KEN-H";
    let head_path = format!("{gitdir}/HEAD");
    let head = "b".repeat(40);
    let base = "a".repeat(40);
    let record = orch_runtime::state::item_path(&checkout.join("tmp"), "KEN-H");
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::fs::write(checkout.join(".git"), format!("gitdir: {gitdir}\n")).unwrap();
    let on_disk = disk.join(head_path.trim_start_matches('/'));
    std::fs::create_dir_all(on_disk.parent().unwrap()).unwrap();
    std::fs::write(&on_disk, format!("{head}\n")).unwrap();
    std::fs::write(
        record,
        json!({
            "dev_round_id": "accepted",
            "stages": [{"kind": "implement", "round_id": "accepted", "start": SINCE_EPOCH,
                "end": SINCE_EPOCH + 1, "outcome": "pass"}],
            "push_attempt": {"id": "latest", "state": "confirmed", "mode": "branch",
                "head": head, "hold_base": base, "at": SINCE_EPOCH + 2,
                "clean_worktree": true, "send": {
                    "version": 1, "repositories": ["git@github.com:owner/alternate.git"],
                    "head": head, "ref": "refs/heads/ken-h"}},
        })
        .to_string(),
    )
    .unwrap();
    let provider = root.join("provider");
    let unread_flag = root.join("unread-head");
    write_executable(
        &provider,
        format!(
            "#!/bin/bash\nexport LANE_HOST_STUB_DIR='{}' LANE_HOST_STUB_LOG='{}'\nif test -f '{}'; then\n  export LANE_HOST_STUB_CAT_PATH='{head_path}' LANE_HOST_STUB_CAT_STATUS=1 LANE_HOST_STUB_CAT_STATE=fixture-unread\nfi\nexec '{}' \"$@\"\n",
            disk.display(),
            root.join("provider.log").display(),
            unread_flag.display(),
            orch_package().join("tests/fixtures/lane-host").display(),
        ),
    );
    let mut lane = queue_lane(&world, "KEN-H", "running", None, &["src/"]);
    lane["host"] = json!(provider);
    lane["kind"] = json!("ssh");
    lane["mail_root"] = json!("/remote/KEN-H");
    lane["mail_root_confirmed"] = json!(true);
    lane["surface"] = json!("tmux");
    lane["tier"] = json!("standard");
    world.write_fleet(&json!({"issue_id": "oversee", "lanes": [lane]}));
    world.gh(
        &format!("repos/owner/repo/compare/{base}...{head}"),
        json!({"body": {"files": [{"filename": "src/a.sh"}]}}),
    );
    let clock = FakeClock::new();
    let mut baseline = Baseline::default();
    let destination = "repos/owner/alternate/git/ref/heads/ken-h";
    let gh_probe = root.join("gh-host-probe");
    let host_log = root.join("gh-host.log");
    write_executable(
        &gh_probe,
        format!(
            "#!/bin/sh\ncase \"$2\" in\n  '{destination}'|repos/owner/repo/compare/*) printf '%s %s\\n' \"$GH_HOST\" \"$2\" >> '{}';;\nesac\nexec '{}' \"$@\"\n",
            host_log.display(),
            root.join("gh").display(),
        ),
    );
    let mut context = queue_context(&world, &[]);
    context.gh = gh_probe;
    let mut body = heartbeat::body(context);
    let detached = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 240);
    assert!(
        !detached
            .failed
            .unwrap_or_default()
            .contains("launch-hold-narrow-unread")
    );
    std::fs::write(&unread_flag, "").unwrap();
    let unread = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 480);
    let failure = unread.failed.unwrap_or_default();
    assert!(failure.contains(&format!(
        "launch-hold-narrow-unread item=KEN-H head={head} read=worktree-head cause=path={head_path}"
    )), "{failure}");
    assert!(failure.contains("state=fixture-unread"), "{failure}");

    std::fs::remove_file(unread_flag).unwrap();
    std::fs::write(on_disk, "ref: refs/heads/ken-h\n").unwrap();
    let branch = disk.join("remote/clone/.git/refs/heads/ken-h");
    std::fs::create_dir_all(branch.parent().unwrap()).unwrap();
    std::fs::write(branch, format!("{head}\n")).unwrap();
    let ref_reply = |name: &str, oid: &str| json!({"body": {"ref": name, "object": {"type": "commit", "sha": oid}}});
    let saved_ref = "refs/heads/ken-h";
    world.gh(destination, ref_reply(saved_ref, &base));
    let moved = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 720);
    assert!(
        !moved
            .failed
            .unwrap_or_default()
            .contains("launch-hold-narrow-unread")
    );
    world.gh(destination, json!({"exit": 1, "stderr": "gh: HTTP 502"}));
    let unread = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 960);
    assert!(
        unread
            .failed
            .unwrap_or_default()
            .contains("read=push-destination")
    );
    world.gh(destination, json!({"exit": 1, "stderr": "gh: HTTP 404"}));
    let not_found = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1200);
    assert!(
        not_found.failed.unwrap_or_default().contains(
            "remote-ref-unavailable repo=owner/alternate ref=refs/heads/ken-h status=404"
        )
    );
    world.gh(destination, ref_reply("refs/heads/renamed", &head));
    let renamed = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1440);
    assert!(
        !renamed
            .failed
            .unwrap_or_default()
            .contains("launch-hold-narrow-unread")
    );
    assert_eq!(
        world.fleet()["lanes"][0]["touched"],
        json!(["src/"]),
        "a different ref at the saved commit must retain the hold"
    );
    world.gh(
        destination,
        json!({"body": {"object": {"type": "commit", "sha": head}}}),
    );
    let unnamed = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1680);
    let failure = unnamed.failed.unwrap_or_default();
    assert!(
        failure.contains("read=push-destination cause=refused github-response-invalid"),
        "{failure}"
    );
    assert_eq!(world.fleet()["lanes"][0]["touched"], json!(["src/"]));

    world.gh(destination, ref_reply(saved_ref, &head));
    pass_as(
        Duty::Heartbeat,
        &mut body,
        &mut baseline,
        &clock,
        SINCE_EPOCH + 1920,
    )
    .unwrap();
    assert_eq!(world.fleet()["lanes"][0]["touched"], json!(["src/a.sh"]));
    let hosts = lines(&host_log);
    let expected = format!("github.com {destination}");
    let publication_hosts: Vec<_> = hosts
        .iter()
        .filter(|line| line.contains(destination))
        .collect();
    assert_eq!(publication_hosts, vec![&expected; 6]);
    assert!(
        hosts
            .iter()
            .any(|line| line.starts_with("github.invalid repos/owner/repo/compare/"))
    );
}

#[test]
fn queue_reranking_keeps_enqueue_order_until_an_item_leaves() {
    if !isolated_row("queue_reranking_keeps_enqueue_order_until_an_item_leaves") {
        return;
    }
    let world = World::new();
    let mut fleet = world.fleet();
    fleet["launch_queue"] = json!(["KEN-A", "KEN-B"]);
    world.write_fleet(&fleet);
    let call = |args: &[&str]| {
        isolated()
            .arg("--state-dir")
            .arg(world.dir.path())
            .args(args)
            .output()
            .unwrap()
    };
    let expect = |dispatch: Value, age: &[&str]| {
        let fleet = world.fleet();
        assert_eq!(fleet["launch_queue"], dispatch);
        assert_eq!(fleet["launch_queue_age"], json!(age));
    };
    for (dispatch, age) in [
        (
            &["KEN-B", "KEN-A", "KEN-C"][..],
            &["KEN-A", "KEN-B", "KEN-C"][..],
        ),
        (&["KEN-B", "KEN-A"][..], &["KEN-A", "KEN-B"][..]),
        (
            &["KEN-C", "KEN-B", "KEN-A"][..],
            &["KEN-A", "KEN-B", "KEN-C"][..],
        ),
    ] {
        let request =
            json!({"op": "record-overseer-ledger", "entry": "launch-queue", "items": dispatch});
        let out = call(&["op", "--fleet", "--request-json", &request.to_string()]);
        assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
        expect(json!(dispatch), age);
    }
    let out = call(&[
        "state",
        "set",
        "--fleet",
        "/launch_queue",
        r#"["KEN-C","KEN-B"]"#,
    ]);
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
    expect(json!(["KEN-C", "KEN-B"]), &["KEN-B", "KEN-C"]);
    let out = call(&["state", "append", "--fleet", "/launch_queue", "KEN-A"]);
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
    expect(
        json!(["KEN-C", "KEN-B", "KEN-A"]),
        &["KEN-B", "KEN-C", "KEN-A"],
    );

    let out = call(&["state", "set", "--fleet", "/launch_queue_age/0", "KEN-C"]);
    assert_eq!(reply(&out)["refusal"]["key"], "field-owned");
    expect(
        json!(["KEN-C", "KEN-B", "KEN-A"]),
        &["KEN-B", "KEN-C", "KEN-A"],
    );
    let out = call(&["state", "set", "--fleet", "/launch_queue", "null"]);
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
    expect(Value::Null, &[]);
}

#[test]
fn a_heartbeat_names_new_contention_and_a_twelve_hour_single_file_wait() {
    const CASE: &str = "a_heartbeat_names_new_contention_and_a_twelve_hour_single_file_wait";
    if !isolated_row(CASE) {
        return;
    }
    let world = queued_world();
    let tracker = world.dir.path().join("queue-linear");
    write_executable(
        &tracker,
        "#!/bin/bash\nhere=\"$(dirname \"$0\")\"\nif [ \"$1 $2\" = 'issues get' ]; then exec cat \"$here/$3.json\"; fi\nexec \"$here/linear\" \"$@\"\n",
    );
    for (item, file) in [
        ("KEN-Q", "src/a.sh"),
        ("KEN-A", "src/a.sh"),
        ("KEN-B", "src/b.sh"),
        ("KEN-C", "src/a.sh"),
    ] {
        let mut issue = world.linear_replies["issues get"]["body"].clone();
        issue["id"] = json!(item);
        issue["uuid"] = json!(format!("uuid-{item}"));
        issue["description"] = json!(format!("**Location**: `{file}`\n"));
        if item == "KEN-C" {
            issue["blocked_by_launch"] = json!(["KEN-H"]);
        }
        std::fs::write(
            world.dir.path().join(format!("{item}.json")),
            issue.to_string(),
        )
        .unwrap();
    }
    let process = Owned::sleep();
    let mut holder = queue_lane(
        &world,
        "KEN-H",
        "running",
        Some(&process),
        &["src/a.sh", "src/b.sh"],
    );
    holder["pending_pr"] = json!({"pr": 7, "repo": "owner/repo", "head": "abc"});
    let mut fleet = json!({"issue_id": "oversee", "triaged": [], "fleet_log": [],
        "launch_queue": ["KEN-Q"], "lanes": [holder]});
    let clock = FakeClock::new();
    let mut baseline = Baseline::default();
    let context = queue_context(
        &world,
        &[("OVERSEE_WATCH_TRACKER", tracker.to_str().unwrap())],
    );
    let mut body = heartbeat::body(context);
    for (elapsed, queue, expected) in [
        (0, &["KEN-Q"][..], &[][..]),
        (10, &["KEN-Q", "KEN-B"][..], &[][..]),
        (
            60,
            &["KEN-Q", "KEN-B", "KEN-A", "KEN-C"][..],
            &["launch-contention file=src/a.sh holder=KEN-H waiting=KEN-Q,KEN-A oldest=60s"][..],
        ),
        (43_199, &["KEN-Q", "KEN-B"][..], &[][..]),
        (
            43_200,
            &["KEN-Q", "KEN-B"][..],
            &["launch-contention file=src/a.sh holder=KEN-H waiting=KEN-Q oldest=43200s"][..],
        ),
        (
            43_210,
            &["KEN-Q", "KEN-B"][..],
            &[
                "launch-contention file=src/a.sh holder=KEN-H waiting=KEN-Q oldest=43210s",
                "launch-contention file=src/b.sh holder=KEN-H waiting=KEN-B oldest=43200s",
            ][..],
        ),
        (43_211, &[][..], &[][..]),
        (43_212, &["KEN-Q"][..], &[][..]),
    ] {
        fleet["launch_queue"] = json!(queue);
        if elapsed == 60 {
            fleet["lanes"][0]["kind"] = json!("claude-cloud");
            fleet["lanes"][0]["host"] = json!("claude-cloud");
        }
        world.write_fleet(&fleet);
        let pass = queue_pass(
            &world,
            &mut body,
            &mut baseline,
            &clock,
            SINCE_EPOCH + elapsed,
        );
        let verdicts: Vec<_> = queue
            .iter()
            .map(|item| {
                if *item == "KEN-C" {
                    return "launch-queue KEN-C verdict=join-unreachable blockers=KEN-H holder=KEN-H".to_owned();
                }
                let file = if *item == "KEN-B" { "src/b.sh" } else { "src/a.sh" };
                let refusal = if elapsed < 60 { "launch-overlap" } else { "join-unreachable" };
                format!("launch-queue {item} verdict={refusal} file={file} holder=KEN-H")
            })
            .collect();
        let seen: Vec<_> = rendered_queue(&pass)
            .into_iter()
            .map(|line| {
                line.split_once(" route=")
                    .map_or(line.as_str(), |(file, _)| file)
                    .to_owned()
            })
            .collect();
        assert_eq!(seen, verdicts);
        let contention: Vec<_> = rendered(&pass)
            .into_iter()
            .filter(|line| line.starts_with("launch-contention "))
            .collect();
        assert_eq!(contention, expected, "at {elapsed}s");
    }
}

#[test]
fn a_refused_path_ask_waits_for_its_holders() {
    if !isolated_row("a_refused_path_ask_waits_for_its_holders") {
        return;
    }
    let world = queued_world();
    let first_process = Owned::sleep();
    let next_process = Owned::sleep();
    let shared_process = Owned::sleep();
    let mut queued = queue_lane(
        &world,
        "KEN-Q",
        "running",
        None,
        &["docs/owned.md", "src/inherited.sh"],
    );
    queued["in_scope"] = json!(["src/inherited.sh"]);
    queued["carried"] = json!([{"item": "KEN-C", "at": SINCE,
        "paths": ["src/inherited.sh"], "in_scope": ["src/inherited.sh"]}]);
    let first = queue_lane(
        &world,
        "KEN-H",
        "running",
        Some(&first_process),
        &["src/first.sh"],
    );
    let next = queue_lane(
        &world,
        "KEN-N",
        "running",
        Some(&next_process),
        &["src/next.sh"],
    );
    let shared = queue_lane(
        &world,
        "KEN-S",
        "running",
        Some(&shared_process),
        &["src/inherited.sh", "src/shared.sh"],
    );
    let mut fleet = json!({"issue_id": "oversee", "launch_queue": ["KEN-Q"], "lanes": [
        queued, first, shared,
    ]});
    world.write_fleet(&fleet);
    let root = world.dir.path();
    let request = root.join("paths-request.json");
    let admit = |body: Value| {
        std::fs::write(&request, body.to_string()).unwrap();
        reply(
            &isolated()
                .arg("--state-dir")
                .arg(root)
                .args(["admit", "--fleet", "--request"])
                .arg(&request)
                .env("PATH", tool_path(&[root]))
                .current_dir(root)
                .output()
                .unwrap(),
        )
    };
    let refused = admit(json!({"item": "KEN-Q", "paths": ["./src/"],
        "in_scope": ["src/shared.sh"]}));
    assert_eq!(refused["refusal"]["key"], "launch-overlap", "{refused}");
    queued = world.fleet()["lanes"][0].clone();
    assert_eq!(
        queued["touched"],
        json!(["docs/owned.md", "src/inherited.sh"])
    );
    assert_eq!(queued["in_scope"], json!(["src/inherited.sh"]));
    queued["status"] = json!("stopped");

    let mut body = queue_heartbeat(&world, &[("ORCH_OVERSEER_LANES", "6")]);
    let mut baseline = Baseline::default();
    let clock = FakeClock::new();
    let mut check = |elapsed, expected| {
        let rows = queue_lines(
            &world,
            &mut body,
            &mut baseline,
            &clock,
            SINCE_EPOCH + elapsed,
        );
        assert_eq!(rows, [format!("launch-queue KEN-Q verdict={expected}")]);
    };
    // Jarvis consumes this row. A different holder can take a file in the
    // requested directory while the lane is stopped.
    for (elapsed, holder, expected) in [
        (0, &first, "launch-overlap file=src/first.sh holder=KEN-H"),
        (240, &next, "launch-overlap file=src/next.sh holder=KEN-N"),
    ] {
        fleet["lanes"] = json!([queued, shared, holder]);
        world.write_fleet(&fleet);
        check(elapsed, expected);
    }

    // The carrier stopped after unjoining KEN-C, which owned this scope.
    queued["touched"] = json!(["docs/owned.md"]);
    queued["in_scope"] = json!([]);
    queued.as_object_mut().unwrap().remove("carried");
    fleet["lanes"] = json!([queued, shared]);
    world.write_fleet(&fleet);
    check(480, "launch-overlap file=src/inherited.sh holder=KEN-S");

    fleet["lanes"][1]["touched"] = json!(["src/shared.sh"]);
    world.write_fleet(&fleet);
    check(720, "ready");

    // A relaunch can record additional scope while the refused ask stands.
    fleet["lanes"][0]["in_scope"] = json!(["src/newly-scoped.sh"]);
    fleet["lanes"][1]["touched"] = json!(["src/newly-scoped.sh", "src/shared.sh"]);
    world.write_fleet(&fleet);
    check(960, "ready");

    fleet["lanes"][0]["status"] = json!("running");
    fleet["lanes"].as_array_mut().unwrap().push(first);
    world.write_fleet(&fleet);
    let admitted = admit(json!({"item": "KEN-Q", "paths": ["docs/replacement.md"]}));
    assert_eq!(admitted["ok"], true, "{admitted}");
    fleet = world.fleet();
    fleet["lanes"][0]["status"] = json!("stopped");
    world.write_fleet(&fleet);
    check(1200, "ready");
}

/// A queued item a live holder in its review refuses `launch-overlap`
/// reads that refusal on the heartbeat with room under the cap, and reads
/// ready on the first heartbeat after its holder closes: no earlier pass's
/// refusal stands. A running and a parked queue member get no line.
#[test]
fn a_queued_item_refused_by_its_holder_reads_ready_once_the_holder_closes() {
    if !isolated_row("a_queued_item_refused_by_its_holder_reads_ready_once_the_holder_closes") {
        return;
    }
    let mut world = queued_world();
    let root = world.dir.path();
    let tracker = root.join("queue-linear");
    let second = root.join("second-issue.json");
    std::fs::write(
        root.join("workflow-roles.env"),
        "LINEAR_TEAM=kendex\nLINEAR_LABEL_BLOCKED=waiting-outside\n",
    )
    .unwrap();
    std::fs::write(
        &tracker,
        r#"#!/usr/bin/env bash
here="$(dirname "$0")"
case "${1:-} ${2:-} ${3:-}" in
  'issues get KEN-A') exec cat "$here/second-issue.json" ;;
  'issues get KEN-PARENT')
    printf '%s\n' "$*" >> "$here/linear.log"
    exec cat "$here/parent-issue.json" ;;
esac
exec "$here/linear" "$@"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&tracker, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        root.join("parent-issue.json"),
        json!({"id": "KEN-PARENT", "uuid": "uuid-parent", "blocked_by_launch": []}).to_string(),
    )
    .unwrap();
    let second_issue = json!({"id": "KEN-A", "uuid": "uuid-KEN-A", "title": "KEN-A", "state": "Todo", "state_type": "unstarted",
        "description": "**Location**: `src/b.sh`\n", "labels": [], "children": [],
        "in_pr_bundle": false, "owner_ask": false, "parent_id": "KEN-PARENT", "blocked_by_launch": [],
        "launch_policy": {"blocked_label": "waiting-outside", "verifying": false}});
    std::fs::write(&second, second_issue.to_string()).unwrap();
    let mut pull = merged_pull(8, "unowned");
    pull["state"] = json!("open");
    pull["changed_files"] = json!(1);
    let list = "repos/owner/repo/pulls?state=open&per_page=100&page=1";
    let detail = "repos/owner/repo/pulls/8";
    let files = "repos/owner/repo/pulls/8/files?per_page=100&page=1";
    world.gh(list, json!({"body": [pull.clone()]}));
    world.gh(detail, json!({"body": pull}));
    world.gh(files, json!({"body": [{"filename": "src/other.sh"}]}));
    let holder = Owned::sleep();
    let running = Owned::sleep();
    let mut held = queue_lane(&world, "KEN-H", "running", Some(&holder), &["src/a.sh"]);
    held["pending_pr"] = json!({"pr": 7, "repo": "owner/repo", "head": "abc"});
    let mut parked = queue_lane(&world, "KEN-P", "parked", None, &["docs/p.md"]);
    parked["parked"] = json!({"head": "abc", "repo": "owner/repo", "at": SINCE, "ask": "a-p"});
    let mut fleet = json!({"issue_id": "oversee", "triaged": [], "fleet_log": [],
    "launch_queue": ["KEN-F", "KEN-P", "KEN-Q", "KEN-A"],
    "lanes": [
        held,
        queue_lane(&world, "KEN-F", "running", Some(&running), &["docs/f.md"]),
        parked
    ]});
    world.write_fleet(&fleet);
    let clock = FakeClock::new();
    let mut baseline = Baseline::default();
    let context = queue_context(
        &world,
        &[("OVERSEE_WATCH_TRACKER", tracker.to_str().unwrap())],
    );
    context.shared.lock().unwrap().tracker = Some(tracker::TrackerInventory {
        open: [("KEN-A".to_owned(), OpenHold::Label)].into(),
        ..Default::default()
    });
    let mut body = heartbeat::body(context);

    let overlap = "launch-queue KEN-Q verdict=launch-overlap file=src/a.sh holder=KEN-H";
    let first = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1000);
    assert_eq!(
        rendered_queue(&first),
        [overlap, "launch-queue KEN-A verdict=ready"]
    );
    assert!(
        !first
            .failed
            .as_deref()
            .is_some_and(|cause| cause.contains("launch-queue-unread"))
    );
    let (key, fields) = real_launch_refusal(&world, "KEN-Q", "4");
    assert_eq!(key, "launch-overlap", "the launch meets the same holder");
    assert!(
        fields.contains(&("holder".to_owned(), "KEN-H".to_owned())),
        "{fields:?}"
    );
    let mut queued = world.linear_replies["issues get"].clone();
    queued["body"]["parent_id"] = json!("KEN-PARENT");
    world.linear("issues get", queued.clone());
    let mut now_held = second_issue.clone();
    now_held["state"] = json!("Canceled");
    now_held["state_type"] = json!("canceled");
    let before = held_bytes(&world);
    std::fs::write(&second, now_held.to_string()).unwrap();
    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1240),
        [
            overlap,
            "launch-queue KEN-A verdict=item-ineligible cause=selection-terminal"
        ],
        "each pass reads the check again"
    );
    assert_eq!(held_bytes(&world), before);
    let mut labeled = second_issue.clone();
    labeled["labels"] = json!(["waiting-outside"]);
    std::fs::write(&second, labeled.to_string()).unwrap();
    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1360),
        [
            overlap,
            "launch-queue KEN-A verdict=item-ineligible cause=selection-blocked",
        ]
    );
    assert_eq!(held_bytes(&world), before);
    std::fs::write(&second, second_issue.to_string()).unwrap();

    fleet["lanes"][0]["status"] = json!("done");
    fleet["lanes"][0]["launch"] = Value::Null;
    world.write_fleet(&fleet);
    let gh_calls = world.gh_calls().len();
    let linear_calls = world.linear_calls().len();
    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1480),
        [
            "launch-queue KEN-Q verdict=ready",
            "launch-queue KEN-A verdict=ready"
        ],
        "the first pass after the holder closes"
    );
    let pulls: Vec<_> = world
        .gh_calls()
        .into_iter()
        .skip(gh_calls)
        .filter(|call| call.contains("/pulls"))
        .collect();
    assert_eq!(
        pulls,
        [
            format!("api {list}"),
            format!("api {detail}"),
            format!("api {files}")
        ]
    );
    assert_eq!(
        world
            .linear_calls()
            .iter()
            .skip(linear_calls)
            .filter(|call| call.starts_with("teams get"))
            .count(),
        1
    );
    assert_eq!(
        world
            .linear_calls()
            .iter()
            .skip(linear_calls)
            .filter(|call| call.starts_with("issues get KEN-PARENT "))
            .count(),
        1
    );

    queued["body"]["description"] = json!("No Location yet.");
    world.linear("issues get", queued);
    world.linear("comments list", json!({"body": []}));
    let missing = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1600);
    assert_eq!(
        rendered_queue(&missing),
        [
            "launch-queue KEN-Q verdict=touched-unreadable read=location",
            "launch-queue KEN-A verdict=ready",
        ]
    );
    assert!(
        !missing
            .failed
            .as_deref()
            .is_some_and(|cause| cause.contains("launch-queue-unread"))
    );
    world.linear(
        "issues get",
        json!({"stderr": "fixture tracker unavailable", "exit": 1}),
    );
    let unread = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1720);
    assert!(rendered(&unread).windows(2).any(|rows| rows
        == [
            "launch-queue KEN-Q verdict=touched-unreadable read=item",
            "launch-queue KEN-A verdict=ready",
        ]));
    let failed = unread.failed.unwrap_or_default();
    assert!(
        failed.contains("launch-queue-unread item=KEN-Q key=touched-unreadable"),
        "{failed}"
    );
    assert!(failed.contains("fixture tracker unavailable"), "{failed}");

    world.linear(
        "teams get",
        json!({"stderr": "fixture team unavailable", "exit": 1}),
    );
    let binding = queue_pass(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1960);
    let cause = binding.failed.unwrap_or_default();
    assert!(cause.contains("item-repo-unresolved"), "{cause}");
    assert!(cause.contains("fixture team unavailable"), "{cause}");
}

#[test]
fn a_queued_item_waits_for_the_tracker_quota_reset() {
    if !isolated_row("a_queued_item_waits_for_the_tracker_quota_reset") {
        return;
    }
    let world = queued_world();
    let root = world.dir.path();
    let resolver = root.join(".agents/skills/github/scripts/lib/gh-repo.sh");
    std::fs::create_dir_all(resolver.parent().unwrap()).unwrap();
    std::fs::write(
        resolver,
        "kendex_github_resolve_gh_repo() { printf '%s\n' owner/repo; }\n",
    )
    .unwrap();
    let issue = root.join("github-issue.json");
    std::fs::write(
        &issue,
        r#"{"state":"OPEN","body":"**Location**: `src/b.sh`","labels":[]}"#,
    )
    .unwrap();
    let gh = root.join("queue-gh");
    write_executable(
        &gh,
        r#"#!/usr/bin/env bash
here="$(dirname "$0")"
if [ "$*" = 'issue view 7 --repo owner/repo --json body,labels,state' ]; then
  exec cat "$here/github-issue.json"
fi
exec "$here/gh" "$@"
"#,
    );
    let mut fleet =
        json!({"issue_id": "oversee", "launch_queue": ["KEN-Q", "issue-7"], "lanes": []});
    world.write_fleet(&fleet);
    let mut context = queue_context(&world, &[]);
    context.gh = gh;
    let reset = SINCE_EPOCH + 1240;
    context.shared.lock().unwrap().quota = Some(tracker::Quota {
        limit: tracker::QuotaLimit::Requests,
        status: tracker::QuotaStatus::Future,
        reset: agent_runtime::clock::iso_utc(reset),
        reset_epoch: Some(reset),
    });
    let clock = FakeClock::new();
    let mut baseline = Baseline::default();
    let mut body = heartbeat::body(context);
    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1000),
        [
            "launch-queue KEN-Q verdict=tracker-quota-held read=team",
            "launch-queue issue-7 verdict=ready"
        ]
    );
    assert!(world.linear_calls().is_empty());
    std::fs::write(
        &issue,
        r#"{"state":"OPEN","body":"**Location**: `src/b.sh`","labels":[{"name":"blocked"}]}"#,
    )
    .unwrap();
    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1060),
        [
            "launch-queue KEN-Q verdict=tracker-quota-held read=team",
            "launch-queue issue-7 verdict=item-ineligible cause=selection-blocked"
        ]
    );
    assert!(world.linear_calls().is_empty());
    std::fs::write(
        &issue,
        r#"{"state":"OPEN","body":"**Location**: `src/b.sh`","labels":[]}"#,
    )
    .unwrap();
    let active = Owned::sleep();
    let mut holder = queue_lane(&world, "KEN-H", "running", Some(&active), &[]);
    holder.as_object_mut().unwrap().remove("touched");
    fleet["lanes"] = json!([holder]);
    world.write_fleet(&fleet);
    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1120),
        [
            "launch-queue KEN-Q verdict=tracker-quota-held read=team",
            "launch-queue issue-7 verdict=tracker-quota-held read=holder"
        ]
    );
    assert!(world.linear_calls().is_empty());
    fleet["lanes"] = json!([]);
    world.write_fleet(&fleet);
    std::fs::write(
        &issue,
        r#"{"state":"CLOSED","body":"**Location**: `src/b.sh`","labels":[]}"#,
    )
    .unwrap();
    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, reset),
        [
            "launch-queue KEN-Q verdict=ready",
            "launch-queue issue-7 verdict=item-ineligible cause=selection-terminal"
        ]
    );
    assert!(
        world
            .linear_calls()
            .iter()
            .any(|call| call.starts_with("issues get KEN-Q"))
    );
}

#[test]
fn never_launched_queue_items_use_the_first_watched_repo() {
    if !isolated_row("never_launched_queue_items_use_the_first_watched_repo") {
        return;
    }
    let mut world = queued_world();
    quiet_audits(&mut world, "other/repo");
    world.gh(
        "graphql",
        json!({"body":{"data":{"repository(owner:\"owner\", name:\"repo\")":{
            "issue(number:7)":{"url":"https://github.com/owner/repo/issues/7",
            "body":"> **Story:** The item repository keeps its settings.",
            "labels(first:100)":{"nodes":[{"name":"blocked"}],"pageInfo":{"hasNextPage":false}}}
        }}}}),
    );
    let root = world.dir.path();
    let resolver = root.join(".agents/skills/github/scripts/lib/gh-repo.sh");
    std::fs::create_dir_all(resolver.parent().unwrap()).unwrap();
    std::fs::write(
        resolver,
        "kendex_github_resolve_gh_repo() { printf '%s\\n' owner/repo; }\n",
    )
    .unwrap();
    // The blocked issue exists only in the item repository.
    let gh = root.join("queue-gh");
    write_executable(
        &gh,
        r#"#!/usr/bin/env bash
if [ "$*" = 'issue view 7 --repo owner/repo --json body,labels,state' ]; then
  printf '%s\n' '{"state":"OPEN","body":"**Location**: `src/b.sh`","labels":[{"name":"blocked"}]}'
  exit 0
fi
exec "$(dirname "$0")/gh" "$@"
"#,
    );
    world.write_fleet(
        &json!({"issue_id": "oversee", "launch_queue": ["KEN-Q", "issue-7"], "lanes": []}),
    );
    for additional_repos in [&[][..], &["other/repo"][..]] {
        let mut context = queue_context(&world, &[]);
        context
            .repos
            .extend(additional_repos.iter().map(|repo| (*repo).to_owned()));
        context.gh.clone_from(&gh);
        let now = SINCE_EPOCH + 1000;
        assert_eq!(
            queue_lines(
                &world,
                &mut heartbeat::body(context),
                &mut Baseline::default(),
                &FakeClock::new(),
                now,
            ),
            [
                "launch-queue KEN-Q verdict=ready",
                "launch-queue issue-7 verdict=item-ineligible cause=selection-blocked"
            ],
            "additional repositories: {additional_repos:?}"
        );
    }
}

/// Under a full ordinary lane cap the heartbeat names no queued item, as
/// the launch refuses `cap-reached`; once the lane holding the slot parks
/// or closes, its live identity cleared, the next heartbeat reads the same
/// item ready.
#[test]
fn a_cap_refused_queued_item_reads_ready_once_a_lane_parks_or_closes() {
    if !isolated_row("a_cap_refused_queued_item_reads_ready_once_a_lane_parks_or_closes") {
        return;
    }
    let rows: [(&str, Value); 2] = [
        (
            "parked",
            json!({"head": "abc", "repo": "owner/repo", "at": SINCE, "ask": "a-r"}),
        ),
        ("done", Value::Null),
    ];
    for (status, parked) in rows {
        let world = queued_world();
        let running = Owned::sleep();
        let mut fleet = json!({"issue_id": "oversee", "triaged": [], "fleet_log": [],
            "launch_queue": ["KEN-Q"],
            "lanes": [queue_lane(&world, "KEN-R", "running", Some(&running), &["docs/r.md"])]});
        world.write_fleet(&fleet);
        let clock = FakeClock::new();
        let mut baseline = Baseline::default();
        let mut body = queue_heartbeat(&world, &[("ORCH_OVERSEER_LANES", "1")]);

        assert_eq!(
            queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1000),
            Vec::<String>::new(),
            "{status}: no room, no queue line"
        );
        let (key, fields) = real_launch_refusal(&world, "KEN-Q", "1");
        assert_eq!(key, "cap-reached", "{status}: {fields:?}");

        fleet["lanes"][0]["status"] = json!(status);
        fleet["lanes"][0]["launch"] = Value::Null;
        if !parked.is_null() {
            fleet["lanes"][0]["parked"] = parked;
        }
        world.write_fleet(&fleet);
        assert_eq!(
            queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1240),
            vec!["launch-queue KEN-Q verdict=ready".to_owned()],
            "{status}: the next pass after the slot frees"
        );
    }
}

/// A stopped lane keeps its released paths. A done lane's new phase
/// meets the holders using the current item's Location again.
#[test]
fn a_queued_relaunch_keeps_its_exclusions_until_the_lane_is_done() {
    if !isolated_row("a_queued_relaunch_keeps_its_exclusions_until_the_lane_is_done") {
        return;
    }
    let world = queued_world();
    let holder = Owned::sleep();
    let mut held = queue_lane(&world, "KEN-H", "running", Some(&holder), &["src/a.sh"]);
    held["pending_pr"] = json!({"pr": 7, "repo": "owner/repo", "head": "abc"});
    let mut stopped = queue_lane(&world, "KEN-Q", "stopped", None, &["src"]);
    stopped["mail_root"] = json!(world.dir.path());
    stopped["touched_excluded"] = json!(["src/a.sh"]);
    let mut fleet = json!({"issue_id": "oversee", "launch_queue": ["KEN-Q"],
        "lanes": [held, stopped]});
    world.write_fleet(&fleet);
    let clock = FakeClock::new();
    let mut baseline = Baseline::default();
    let mut body = queue_heartbeat(&world, &[]);

    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1000),
        ["launch-queue KEN-Q verdict=ready"]
    );
    fleet["lanes"][1]["status"] = json!("done");
    world.write_fleet(&fleet);
    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1240),
        ["launch-queue KEN-Q verdict=launch-overlap file=src/a.sh holder=KEN-H"]
    );
}

#[test]
fn queued_relaunch_uses_the_items_team_policy_and_typed_state() {
    const CASE: &str = "queued_relaunch_uses_the_items_team_policy_and_typed_state";
    if !isolated_row(CASE) {
        return;
    }
    let mut world = queued_world();
    std::fs::write(
        world.dir.path().join("workflow-roles.env"),
        "LINEAR_TEAM=kendex\nLINEAR_LABEL_BLOCKED=waiting-outside\nLINEAR_STATE_VERIFYING='Post-release check'\n",
    )
    .unwrap();
    // A connected-team item may retain its old identifier after a move.
    let stopped = queue_lane(&world, "KEN-Q", "stopped", None, &["src/a.sh"]);
    world.write_fleet(
        &json!({"issue_id": "oversee", "launch_queue": ["KEN-Q"], "lanes": [stopped]}),
    );
    let clock = FakeClock::new();
    let mut baseline = Baseline::default();
    let mut body = queue_heartbeat(&world, &[]);
    let mut issue = world.linear_replies["issues get"].clone();
    let mut results = Vec::new();
    for (pass, name, kind, labels, policy, verdict) in [
        (
            0,
            "Todo",
            "unstarted",
            &["blocked"][..],
            Some(json!({"blocked_label": "blocked", "verifying": false})),
            "item-ineligible cause=selection-blocked",
        ),
        (
            1,
            "Verifying",
            "started",
            &[][..],
            Some(json!({"blocked_label": "blocked", "verifying": true})),
            "item-ineligible cause=selection-verifying",
        ),
        (
            2,
            "Verifying",
            "unstarted",
            &[][..],
            Some(json!({"blocked_label": "blocked", "verifying": false})),
            "ready",
        ),
        (
            3,
            "Post-release check",
            "unstarted",
            &[][..],
            Some(json!({"blocked_label": "waiting-outside", "verifying": false})),
            "ready",
        ),
        (
            4,
            "Canceled",
            "canceled",
            &[][..],
            Some(Value::Null),
            "item-ineligible cause=selection-terminal",
        ),
        (
            5,
            "Todo",
            "unstarted",
            &[][..],
            Some(Value::Null),
            "touched-unreadable read=item",
        ),
        (
            6,
            "Todo",
            "unstarted",
            &["waiting-outside"][..],
            None,
            "item-ineligible cause=selection-blocked",
        ),
        (7, "Post-release check", "unstarted", &[][..], None, "ready"),
    ] {
        issue["body"]["state"] = json!(name);
        issue["body"]["state_type"] = json!(kind);
        issue["body"]["labels"] = json!(labels);
        match policy {
            Some(policy) => issue["body"]["launch_policy"] = policy,
            None => {
                issue["body"]
                    .as_object_mut()
                    .unwrap()
                    .remove("launch_policy");
            }
        }
        world.linear("issues get", issue.clone());
        let actual = queue_lines(
            &world,
            &mut body,
            &mut baseline,
            &clock,
            SINCE_EPOCH + 1000 + pass * 240,
        );
        let expected = [format!("launch-queue KEN-Q verdict={verdict}")];
        if actual != expected {
            results.push(format!(
                "pass {pass}: {name}/{kind} expected {expected:?}, got {actual:?}"
            ));
        }
    }
    assert!(results.is_empty(), "{}", results.join("\n"));
}

/// A shared path holds a queued item at either tier. A lane carrying its
/// launch blocker can take it if the lane's tier covers the combined paths.
#[test]
fn a_queued_join_checks_the_holders_tier_without_writing() {
    if !isolated_row("a_queued_join_checks_the_holders_tier_without_writing") {
        return;
    }
    let mut world = queued_world();
    git_checkout(world.dir.path());
    for (key, value) in [("gc.auto", "0"), ("maintenance.auto", "false")] {
        let out = program("git")
            .args(["config", key, value])
            .current_dir(world.dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git config {key}: {}", stderr(&out));
    }
    github_skill_under(world.dir.path());
    world.linear(
        "issues get",
        json!({"body": {"id": "KEN-Q", "uuid": "uuid-KEN-Q", "title": "KEN-Q",
            "state": "Todo", "state_type": "unstarted", "description": "Some text.",
            "labels": [], "children": [], "in_pr_bundle": false, "owner_ask": false,
            "parent_id": "", "blocked_by_launch": [],
            "launch_policy": {"blocked_label": "blocked", "verifying": false}}}),
    );
    world.linear(
        "comments list",
        json!({"body": [
            {"created_at": "2026-08-03T00:00:00Z",
             "body": "Triage contract:\n**Location**: `src/a.sh`, `.github/workflows/ci.yml`"},
            {"created_at": "2026-08-01T00:00:00Z",
             "body": "Triage contract:\n**Location**: `docs/old.md`"},
            {"created_at": "2026-08-04T00:00:00Z", "body": "**Location**: `docs/new.md`"}
        ]}),
    );
    let holder = Owned::sleep();
    let mut held = queue_lane(&world, "KEN-H", "running", Some(&holder), &["src/a.sh"]);
    held["mail_root"] = json!(world.dir.path());
    held["tier"] = json!("micro");
    let mut fleet = json!({"issue_id": "oversee", "launch_queue": ["KEN-Q"], "lanes": [held]});
    world.write_fleet(&fleet);
    let paths =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../change-scope/scripts/harness-only");
    let clock = FakeClock::new();
    let mut baseline = Baseline::default();
    let mut body = queue_heartbeat(
        &world,
        &[("CHANGE_SCOPE_PATHS_CLI", paths.to_str().unwrap())],
    );

    let overlap = "launch-queue KEN-Q verdict=launch-overlap file=src/a.sh holder=KEN-H";
    let rows: [(u64, &str, &[&str], &str); 4] = [
        (1000, "micro", &[], overlap),
        (1240, "standard", &[], overlap),
        (
            1480,
            "micro",
            &["KEN-H"],
            "launch-queue KEN-Q verdict=join-tier-narrower holder=KEN-H tier=micro needs=standard",
        ),
        (
            1720,
            "standard",
            &["KEN-H"],
            "launch-queue KEN-Q verdict=ready",
        ),
    ];
    for (elapsed, tier, blockers, expected) in rows {
        fleet["lanes"][0]["tier"] = json!(tier);
        world.write_fleet(&fleet);
        world.linear_replies.get_mut("issues get").unwrap()["body"]["blocked_by_launch"] =
            json!(blockers);
        world.store();
        assert_eq!(
            queue_lines(
                &world,
                &mut body,
                &mut baseline,
                &clock,
                SINCE_EPOCH + elapsed
            ),
            [expected],
        );
    }

    // A synced issue edit cannot add the holder's paths to an approved take-over.
    fleet["lanes"][0]["tier"] = json!("micro");
    fleet["triage_decisions"]["KEN-Q"] = json!({
        "uuid": "uuid-KEN-Q", "phase": "verified",
        "launch": {"kind": "approved", "repo": "owner/repo", "number": 42,
            "ask": "ask-1", "answer": "answer-1", "body": "**Location**: `docs/approved.md`"}
    });
    world.write_fleet(&fleet);
    let item = &mut world.linear_replies.get_mut("issues get").unwrap()["body"];
    item["description"] = json!("**Location**: `src/a.sh`, `.github/workflows/ci.yml`");
    item["blocked_by_launch"] = json!([]);
    world.store();
    assert_eq!(
        queue_lines(&world, &mut body, &mut baseline, &clock, SINCE_EPOCH + 1960),
        ["launch-queue KEN-Q verdict=ready"]
    );
    let brief = world.dir.path().join("edited-launch-brief.md");
    let unapproved = json!({"uuid": "uuid-KEN-Q", "ask": "ask-1", "answer": "answer-1",
        "body": "**Location**: `src/a.sh`"});
    std::fs::write(&brief, format!("Approved Triage scope: {unapproved}\n")).unwrap();
    let (key, fields) = real_launch_refusal_with_brief(&world, "KEN-Q", "4", Some(&brief));
    assert_eq!(key, "touched-unreadable", "{fields:?}");
    assert!(
        fields
            .iter()
            .any(|(name, value)| name == "read" && value == "brief"),
        "{fields:?}"
    );
}

/// The terminal state read of a GitHub-tracked item and a container's
/// Verifying reading, both through the one batch each.
#[test]
fn containers_and_github_tracked_items_are_read_in_their_batches() {
    let mut world = World::new();
    world.linear("statuses list", statuses());
    let mut items = vec![item(
        "KEN-10",
        "2026-09-01T00:00:00Z",
        "In Progress",
        "started",
        json!(1),
        &[],
    )];
    items[0]["in_pr_bundle"] = json!(false);
    world.linear("issues list", json!({"body": items}));
    world.linear(
        "issues bulk-get",
        json!({"body": {"issues": {"nodes": [
            {"identifier": "KEN-10", "state": {"type": "started"}, "children": {"nodes": [
                {"identifier": "KEN-11", "state": {"type": "completed"}},
                {"identifier": "KEN-12", "state": {"type": "canceled"}}]}}
        ]}}}),
    );
    world.write_fleet(&json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [{"item": "issue-7", "tracker": "github", "repo": "Owner/Repo", "harness": "claude", "window": null, "host": null, "mail_root": "/w/issue-7", "status": "stopped", "session_since": "2026-10-09T00:00:00Z"}]}));
    quiet_github(&mut world);
    world.gh(
        "repos/owner/repo/issues/7",
        json!({"body": {"number": 7, "state": "closed", "state_reason": "not_planned", "user": null, "author_association": "NONE"}}),
    );
    world.gh(
        "repos/owner/repo/pulls?state=closed&head=owner%3Aissue-7&per_page=100&page=1",
        json!({"body": []}),
    );
    world.gh("search/issues?q=repo%3Aowner%2Frepo%20is%3Apr%20is%3Amerged%20%22issue-7%22%20in%3Atitle%2Cbody&per_page=100&page=1",
        json!({"body": {"total_count": 0, "incomplete_results": false, "items": []}}));
    let clock = FakeClock::new();
    let settings = world.settings(&[]);
    let ctx = world.context(settings, None);
    let shared = ctx.shared.clone();
    let mut body = tracker::body(ctx);
    let mut baseline = Baseline::default();
    let produced = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&produced),
        vec!["EVENT lane-closed issue-7"],
        "a closed, not-planned issue ends canceled"
    );
    let latest = shared.lock().unwrap();
    let verifying = &latest.tracker.as_ref().unwrap().verifying;
    assert_eq!(verifying.len(), 1);
    assert!(
        verifying[0].container && verifying[0].id == "KEN-10",
        "{verifying:?}"
    );
    assert!(
        latest.tracker.as_ref().unwrap().owed.is_empty(),
        "a container is Verifying, not owed"
    );
    let _ = TerminalState::Open;
}

/// The settings a refusal of a GitHub read leaves alone and the
/// `since-invalid` refusal of a malformed floor are the verb's; here the
/// Baseline change set is checked once for shape: a Set and a Clear from
/// the duty carry the row kinds it owns.
#[test]
fn the_duty_owns_its_row_kinds() {
    assert_eq!(
        tracker::row_kinds(),
        ["tracker-quota", "terminal-close", "owner-ask-mark"]
    );
    assert_eq!(
        github::row_kinds(),
        [
            "merged",
            "parked-until",
            "refresh-failing",
            "main-push-failing",
            "main-schedule-failing",
            "main-workflow-absent",
            "main-push-budget",
            "pr-watch",
            "outside-contribution",
            "security-alert",
            "bot-fix",
            "github-auth",
            "verifying-unjudged"
        ]
    );
}

// --- the GitHub duty's readings and the split -----------------------------

/// The main-push reads of the one repository answer an empty list for
/// every workflow and event (the push read's first page, the scheduled
/// read's newest completed run), so the budget workflow stands and
/// nothing is red.
fn quiet_main(world: &mut World) {
    for workflow in ["skill-tests.yml", "ci.yml"] {
        for query in [
            "event=push&per_page=100&page=1",
            "event=schedule&status=completed&per_page=1",
        ] {
            world.gh(
                &format!("repos/owner/repo/actions/workflows/{workflow}/runs?branch=main&{query}"),
                json!({"body": {"total_count": 0, "workflow_runs": []}}),
            );
        }
    }
}

/// The push read of `skill-tests.yml` on main: its first page with no
/// mark, or every run created at or after `floor`.
fn push_path(floor: Option<&str>) -> String {
    let base = "repos/owner/repo/actions/workflows/skill-tests.yml/runs?branch=main&event=push";
    match floor {
        None => format!("{base}&per_page=100&page=1"),
        Some(floor) => format!("{base}&created=%3E%3D{floor}&per_page=100&page=1"),
    }
}

/// The head a push row's run `id` carries: the id, zero-padded to a sha.
fn push_head(id: u64) -> String {
    format!("{id:040}")
}

/// A push run on main in GitHub's documented shape; `conclusion` is null
/// for a run not completed.
fn push_run(id: u64, created_at: &str, status: &str, conclusion: Option<&str>) -> Value {
    json!({"id": id, "run_attempt": 1, "created_at": created_at, "updated_at": created_at,
        "status": status, "conclusion": conclusion, "event": "push", "head_branch": "main",
        "path": ".github/workflows/skill-tests.yml", "head_sha": push_head(id),
        "workflow_id": 1, "repository": {"id": 1296269, "full_name": "owner/repo"},
        "head_repository": {"id": 1296269, "full_name": "owner/repo"}, "pull_requests": []})
}

/// A world whose main-push reads answer quiet but for `skill-tests.yml`'s
/// push runs, which a row plants, and whose budget workflow has no run.
fn push_world() -> World {
    let mut world = World::new();
    quiet_github(&mut world);
    quiet_main(&mut world);
    world.gh(
        "repos/owner/repo/actions/workflows/skill-tests.yml/runs?per_page=100&page=1",
        json!({"body": {"total_count": 0, "workflow_runs": []}}),
    );
    world
}

/// Plants `runs` as one page at `path`.
fn plant_runs(world: &mut World, path: &str, runs: Vec<Value>) {
    world.gh(
        path,
        json!({"body": {"total_count": runs.len(), "workflow_runs": runs}}),
    );
}

/// Plants run `id`'s one failed job, named `tests`, and its log.
fn plant_red_jobs(world: &mut World, id: u64) {
    let job = id * 10;
    world.gh(
        &format!("repos/owner/repo/actions/runs/{id}/jobs?per_page=100&page=1"),
        json!({"body": {"total_count": 1, "jobs": [{"id": job, "run_id": id, "name": "tests",
            "head_sha": "0000000000000000000000000000000000000000", "status": "completed",
            "conclusion": "failure", "started_at": "2026-08-15T09:00:00Z", "completed_at": "2026-08-15T09:01:00Z",
            "check_run_url": format!("https://api.github.com/repos/owner/repo/check-runs/{job}")}]}}),
    );
    world.gh(
        &format!("repos/owner/repo/actions/jobs/{job}/logs"),
        json!({"text": format!("2026-10-18T00:00:00.0000000Z FAILED: suite-{id}\n")}),
    );
}

/// The `main-push-failing` line a red push run of `skill-tests.yml` prints,
/// its range starting at run `since`'s head, `None` where no green run is
/// known.
fn red_line(id: u64, since: Option<u64>) -> String {
    let since = since.map_or_else(|| "none".to_owned(), push_head);
    format!(
        "EVENT main-push-failing owner/repo workflow=skill-tests.yml event=push run={id} head={} since={since} jobs=[\"tests\"] cause=FAILED: suite-{id}",
        push_head(id)
    )
}

/// A push mark's value: `floor`, the `judged` runs, the `red` run's JSON or
/// `null`, and the run whose head is `green`.
fn push_mark(floor: &str, judged: &str, red: &str, green: Option<u64>) -> String {
    let green = green.map_or_else(|| "null".to_owned(), |id| format!("\"{}\"", push_head(id)));
    format!(r#"{{"floor":"{floor}","judged":{judged},"red":{red},"green":{green}}}"#)
}

/// The alert token file the fleet renews: mode 600, one word.
fn plant_token(world: &World, token: &str) -> PathBuf {
    let path = world.dir.path().join("alert-token");
    std::fs::write(&path, format!("{token}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    path
}

/// The head of the reducer row's pull request 12, and the one a push moves
/// it to.
const HEAD_12: &str = "abcdef0123456789abcdef0123456789abcdef01";
const HEAD_12_PUSHED: &str = "bbbb0000bbbb0000bbbb0000bbbb0000bbbb0000";

/// The reducer pass: the github package's reducer reads the repository
/// `GH_REPO` names, every open pull request, through the `gh` fixture.
#[test]
fn the_reducer_runs_per_repository_with_gh_repo_and_a_rising_edge_is_news_once() {
    let mut world = World::new();
    quiet_github(&mut world);
    world.pulls(
        "owner/repo",
        vec![reducer_pull(12, HEAD_12, "REVIEW_REQUIRED", false, 2)],
    );
    let clock = FakeClock::new();
    let settings = world.settings(&[]);
    let shared = Shared::default();
    let mut body =
        github::body(world.github_context(settings.clone(), None, &["owner/repo"], shared.clone()));
    let mut baseline = Baseline::default();
    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&first),
        Vec::<String>::new(),
        "attention standing on the first pass of a run is the baseline"
    );
    assert_eq!(
        baseline.get("pr-watch", "owner/repo"),
        Some("12\tthreads-open")
    );
    let listings: Vec<String> = world
        .gh_calls()
        .into_iter()
        .filter(|c| c.starts_with("api graphql --paginate -f owner="))
        .collect();
    assert!(
        listings.len() == 1
            && listings[0]
                .starts_with("api graphql --paginate -f owner=owner -f name=repo -f query="),
        "GH_REPO names the repository and the reducer lists every open pull request: {listings:?}"
    );
    let threads_open = "owner/repo\t12\tabcdef01\tthreads-open\t2 unresolved review thread(s)";
    assert_eq!(
        shared.lock().unwrap().github.as_ref().unwrap().pr_watch,
        Some(github::pr_watch_context(1, threads_open, "")),
        "the standing attention reaches the heartbeat's slot"
    );
    // A new kind on the baselined pull request is the event, its line
    // after the event line, prefixed with its repository.
    world.pulls(
        "owner/repo",
        vec![reducer_pull(12, HEAD_12, "CHANGES_REQUESTED", false, 2)],
    );
    let second = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert_eq!(
        rendered(&second),
        vec![
            "EVENT pr-watch rc=1",
            "owner/repo\t12\tabcdef01\tchanges-requested\ta reviewer requested changes (reviewDecision CHANGES_REQUESTED)"
        ]
    );
    let third = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1480).unwrap();
    assert_eq!(
        rendered(&third),
        Vec::<String>::new(),
        "a standing key is not news"
    );
    // The same key under a new head is not news; a key that clears and
    // recurs is.
    world.pulls(
        "owner/repo",
        vec![reducer_pull(
            12,
            HEAD_12_PUSHED,
            "CHANGES_REQUESTED",
            false,
            0,
        )],
    );
    let fourth = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1720).unwrap();
    assert_eq!(rendered(&fourth), Vec::<String>::new());
    assert_eq!(
        baseline.get("pr-watch", "owner/repo"),
        Some("12\tchanges-requested")
    );
    world.pulls(
        "owner/repo",
        vec![reducer_pull(
            12,
            HEAD_12_PUSHED,
            "REVIEW_REQUIRED",
            false,
            1,
        )],
    );
    let fifth = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1960).unwrap();
    assert_eq!(
        rendered(&fifth)[0],
        "EVENT pr-watch rc=1",
        "a cleared key that recurs is news again"
    );
    // An error key on a repository's opening pass preempts the baseline:
    // a review decision outside GitHub's enum is pull request 14's error
    // line, and what `gh` wrote on stderr follows.
    let mut fresh = World::new();
    quiet_github(&mut fresh);
    let head = "aaaa0000aaaa0000aaaa0000aaaa0000aaaa0000";
    let mut listing = reducer_listing(
        "owner/repo",
        vec![
            reducer_pull(12, head, "REVIEW_REQUIRED", false, 2),
            reducer_pull(14, head, "DISMISSED", false, 0),
        ],
        Value::Null,
    );
    listing["stderr"] = json!("warning: GraphQL rate limit at 90%");
    fresh.gh_listing("owner/repo", listing);
    let mut body = github::body(fresh.github_context(
        fresh.settings(&[]),
        None,
        &["owner/repo"],
        Shared::default(),
    ));
    let mut baseline = Baseline::default();
    let opening = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&opening),
        vec![
            "EVENT pr-watch rc=2",
            "owner/repo\t12\taaaa0000\tthreads-open\t2 unresolved review thread(s)",
            "owner/repo\t14\taaaa0000\terror\treview-state read is malformed (GraphQL errors, a missing field, or a value outside the queue or reviewDecision enums)",
            "owner/repo\twarning: GraphQL rate limit at 90%"
        ],
        "an error at start is the event, and the pass's stderr follows"
    );
    // The reducer's global failure: nonzero with no line is a refusal of
    // the pass, never no attention; no row moves. GitHub refuses the
    // listing.
    let mut failing = World::new();
    quiet_github(&mut failing);
    failing.gh(
        "graphql pulls owner=owner name=repo",
        json!({"exit": 1, "stderr": "gh: HTTP 502: Bad Gateway (https://api.github.com/graphql)"}),
    );
    let mut body = github::body(failing.github_context(
        failing.settings(&[]),
        None,
        &["owner/repo"],
        Shared::default(),
    ));
    let mut baseline = Baseline::default();
    let err = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap_err();
    assert_eq!(err.key(), "reducer-failed", "{err}");
    assert!(
        err.fields()
            .contains(&("repo".to_owned(), "owner/repo".to_owned()))
            && err.fields().contains(&("exit".to_owned(), "2".to_owned())),
        "{:?}",
        err.fields()
    );
    assert_eq!(baseline, Baseline::default());
}

/// A published-policy failure leaves its repository's row in place while
/// another repository's new attention reaches the event and baseline.
#[test]
fn unreadable_refresh_policy_does_not_hold_the_fleet_reducer_pass() {
    let mut world = World::new();
    quiet_github(&mut world);
    quiet_audits(&mut world, "owner/consumer");
    world.pulls(
        "owner/repo",
        vec![reducer_pull(12, HEAD_12, "CHANGES_REQUESTED", false, 0)],
    );
    world.gh_listing(
        "owner/consumer",
        reducer_listing(
            "owner/consumer",
            Vec::new(),
            json!({"__typename": "Blob", "text": null, "isBinary": true, "isTruncated": false}),
        ),
    );
    let clock = FakeClock::new();
    let shared = Shared::default();
    let ctx = world.github_context(
        world.settings(&[("ORCH_CONNECTED_REPOS", "owner/repo")]),
        None,
        &["owner/consumer"],
        shared.clone(),
    );
    let mut body = github::body(ctx);
    let mut baseline = Baseline::default();
    baseline.apply(set("pr-watch", "owner/repo", "12\tthreads-open"));
    baseline.apply(set(
        "pr-watch",
        "owner/consumer",
        "13\trefresh-ready:aaaa0000",
    ));

    let produced = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    let events = rendered(&produced);
    let healthy_notice = "owner/repo\t12\tabcdef01\tchanges-requested\ta reviewer requested changes (reviewDecision CHANGES_REQUESTED)";
    let diagnostic =
        "owner/consumer\treview-gate-error=watch-refresh-settings-unreadable value=owner/consumer";
    assert_eq!(events[0], "EVENT pr-watch rc=2");
    assert_eq!(events[1], healthy_notice);
    assert!(events.iter().any(|line| line == diagnostic), "{events:?}");
    assert_eq!(
        baseline.get("pr-watch", "owner/repo"),
        Some("12\tchanges-requested")
    );
    assert_eq!(
        baseline.get("pr-watch", "owner/consumer"),
        Some("13\trefresh-ready:aaaa0000")
    );

    let repeated = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert!(repeated.events.is_empty());
    let inventory = shared.lock().unwrap();
    let context = inventory
        .github
        .as_ref()
        .unwrap()
        .pr_watch
        .as_ref()
        .unwrap();
    assert_eq!(context.rc, 2);
    assert_eq!(context.out, healthy_notice);
    assert!(context.err.lines().any(|line| line == diagnostic));
}

/// The recorded bytes of a merge replay: a rolling refresh has no item, so
/// its `refresh-ready` identity is kept by number once the reducer's line
/// clears, until the pull request merges (one `EVENT merged 1144
/// kendex/refresh <repo>`) or closes unmerged.
#[test]
fn a_refresh_identity_is_kept_until_its_pull_request_merges_once() {
    let repo = "vanillagreencom/hyprtrade";
    let mut world = World::new();
    quiet_audits(&mut world, repo);
    let policy = json!({
        "__typename": "Blob", "isBinary": false, "isTruncated": false,
        "text": "[env]\n\
                 REVIEW_GATE_REFRESH_REVIEW = \"overseer\"\n\
                 REVIEW_GATE_REFRESH_BRANCH = \"kendex/refresh\"\n\
                 REVIEW_GATE_REFRESH_AUTHOR = \"vanillagreen-fleet-lanes[bot]\"\n",
    });
    // The lanes app's refresh head, its CI passed, awaiting review.
    let head = "aaaa0000aaaa0000aaaa0000aaaa0000aaaa0000";
    let mut refresh = reducer_pull(1144, head, "REVIEW_REQUIRED", false, 0);
    refresh["headRefName"] = json!("kendex/refresh");
    refresh["author"] = json!({"login": "vanillagreen-fleet-lanes", "__typename": "Bot"});
    refresh["commits"]["nodes"][0]["commit"]["checkSuites"]["nodes"] = json!([{"checkRuns": {"pageInfo": {"hasNextPage": false},
            "nodes": [{"name": "CI", "status": "COMPLETED", "conclusion": "SUCCESS"}]}}]);
    world.gh_listing(
        repo,
        reducer_listing(repo, vec![refresh.clone()], policy.clone()),
    );
    let clock = FakeClock::new();
    let mut body =
        github::body(world.github_context(world.settings(&[]), None, &[repo], Shared::default()));
    let mut baseline = Baseline::default();
    let ready = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&ready)[0],
        "EVENT pr-watch rc=1",
        "the ready head wakes on the opening pass"
    );
    assert_eq!(
        baseline.get("pr-watch", repo),
        Some("1144\trefresh-ready:aaaa0000")
    );
    // Approved and armed: the reducer's line clears, the pull request is
    // still open.
    refresh["reviewDecision"] = json!("APPROVED");
    refresh["autoMergeRequest"] = json!({"mergeMethod": "SQUASH"});
    world.gh_listing(repo, reducer_listing(repo, vec![refresh], policy));
    let pull = |state: &str, merged_at: Value| {
        json!({"body": {"number": 1144, "state": state, "title": "refresh", "body": "", "merged_at": merged_at, "merge_commit_sha": null,
            "author_association": "NONE", "base": {"ref": "main", "sha": "0123456789abcdef0123456789abcdef01234567"}, "user": null,
            "head": {"sha": "0000000000000000000000000000000000000000", "ref": "kendex/refresh", "repo": {"full_name": "vanillagreencom/hyprtrade", "owner": {"login": "vanillagreencom", "type": "Organization"}}}}})
    };
    world.gh(
        "repos/vanillagreencom/hyprtrade/pulls/1144",
        pull("open", Value::Null),
    );
    let approved = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert_eq!(rendered(&approved), Vec::<String>::new());
    assert_eq!(
        baseline.get("pr-watch", repo),
        Some("1144\trefresh-ready:aaaa0000"),
        "the identity is carried while the pull request is open"
    );
    world.gh(
        "repos/vanillagreencom/hyprtrade/pulls/1144",
        pull("closed", json!("2026-10-20T00:00:00Z")),
    );
    let merged = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1480).unwrap();
    assert_eq!(
        rendered(&merged),
        vec!["EVENT merged 1144 kendex/refresh vanillagreencom/hyprtrade"]
    );
    assert_eq!(
        baseline.get("merged", "kendex/refresh"),
        Some("vanillagreencom/hyprtrade#1144")
    );
    assert_eq!(
        baseline.get("pr-watch", repo),
        Some(""),
        "the identity ends at the merge"
    );
    let after = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1720).unwrap();
    assert_eq!(
        rendered(&after),
        Vec::<String>::new(),
        "the merged line prints once"
    );
    assert_eq!(
        world
            .gh_calls()
            .iter()
            .filter(|c| c.ends_with("pulls/1144"))
            .count(),
        2,
        "the pull request is read by number only while its identity stands"
    );
}

/// The alert pass, the recorded bytes (`LINE_DEPENDABOT pr=12`,
/// `LINE_CODE`, `LINE_SECRET`, the repeats, the unread line).
#[test]
fn security_alerts_are_repeated_until_recorded_and_a_failed_read_is_never_no_alerts() {
    let url = "https://github.com/owner/repo/security";
    let dependabot = json!({"number": 7, "html_url": format!("{url}/dependabot/7"),
        "dependency": {"package": {"ecosystem": "npm", "name": "fast-uri"}, "manifest_path": "ui/package-lock.json", "scope": "runtime"},
        "security_advisory": {"ghsa_id": "GHSA-aaaa-bbbb-cccc", "severity": "high"}});
    let code = json!({"number": 9, "html_url": format!("{url}/code-scanning/9"),
        "rule": {"id": "js/xss", "severity": "error", "security_severity_level": "medium"}});
    let secret = json!({"number": 3, "html_url": format!("{url}/secret-scanning/3"),
        "secret_type": "github_personal_access_token", "validity": "active"});
    let line_dependabot = format!(
        "EVENT security-alert owner/repo kind=dependabot number=7 severity=high package=fast-uri manifest=ui/package-lock.json scope=runtime advisory=GHSA-aaaa-bbbb-cccc url={url}/dependabot/7 pr=12"
    );
    let line_code = format!(
        "EVENT security-alert owner/repo kind=code-scanning number=9 severity=medium rule=js/xss url={url}/code-scanning/9"
    );
    let line_secret = format!(
        "EVENT security-alert owner/repo kind=secret-scanning number=3 rule=github_personal_access_token validity=active url={url}/secret-scanning/3"
    );
    let mut world = World::new();
    quiet_github(&mut world);
    let token = plant_token(&world, "ghs_fixture_overseer");
    world.gh(
        "repos/owner/repo/dependabot/alerts?state=open&per_page=100",
        json!({"body": [dependabot]}),
    );
    world.gh(
        "repos/owner/repo/code-scanning/alerts?state=open&per_page=100",
        json!({"body": [code]}),
    );
    world.gh(
        "repos/owner/repo/secret-scanning/alerts?state=open&hide_secret=true&per_page=100",
        json!({"body": [secret]}),
    );
    world.gh(
        "graphql owner=owner name=repo",
        json!({"body": {"data": {"repository": {"vulnerabilityAlerts": {"pageInfo": {"hasNextPage": false, "endCursor": null},
            "nodes": [{"number": 7, "state": "OPEN", "dependabotUpdate": {"pullRequest": {"number": 12, "state": "OPEN"}}}]}}}}}),
    );
    let settings = world.settings(&[
        ("ORCH_SECURITY_ALERTS", "on"),
        (
            "ORCH_SECURITY_ALERT_TOKEN_FILE",
            &token.display().to_string(),
        ),
    ]);
    let clock = FakeClock::new();
    let shared = Shared::default();
    let mut body =
        github::body(world.github_context(settings, None, &["owner/repo"], shared.clone()));
    let mut baseline = Baseline::default();
    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&first),
        vec![
            line_dependabot.clone(),
            line_code.clone(),
            line_secret.clone()
        ],
        "an open alert of each kind is one line each, the Dependabot one naming its pull request"
    );
    let env = world.gh_env();
    let with_token: Vec<&String> = env
        .iter()
        .filter(|l| l.starts_with("GH_TOKEN=ghs_fixture_overseer "))
        .collect();
    assert_eq!(
        with_token.len(),
        4,
        "the three lists and the link read carry the token: {env:?}"
    );
    assert!(
        with_token
            .iter()
            .all(|l| l.contains("/alerts?") || l.contains("api graphql")),
        "{with_token:?}"
    );
    // The guarantee is that the overseer token reaches the alert reads
    // alone; the runner hands `gh` the caller's environment by contract, so
    // a caller's own `GH_TOKEN` on the other reads is not this row's.
    assert!(
        env.iter()
            .filter(|l| !l.starts_with("GH_TOKEN=ghs_fixture_overseer "))
            .all(|l| !l.contains("ghs_fixture_overseer")),
        "no other read carries the overseer token: {env:?}"
    );
    assert_eq!(
        shared.lock().unwrap().github.as_ref().unwrap().bot_fix,
        BTreeMap::from([("owner/repo#12".to_owned(), "7".to_owned())]),
        "the heartbeat's bot-fix mapping"
    );
    // The next pass, with no verdict recorded, repeats each.
    let second = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert_eq!(
        rendered(&second),
        vec![
            format!("{line_dependabot} report=repeat"),
            format!("{line_code} report=repeat"),
            format!("{line_secret} report=repeat")
        ]
    );
    // A failed Dependabot read: the other lists still reported, its rows
    // standing, its unread line on the second pass it fails and no other.
    world.gh(
        "repos/owner/repo/dependabot/alerts?state=open&per_page=100",
        json!({"exit": 1, "stderr": "gh: Resource not accessible by integration (HTTP 403)"}),
    );
    let third = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1480).unwrap();
    assert_eq!(
        rendered(&third),
        vec![
            format!("{line_code} report=repeat"),
            format!("{line_secret} report=repeat"),
        ],
        "a failed read is never no alerts, and one failure reaches no one"
    );
    assert_eq!(
        baseline.get("security-alert", "owner/repo#dependabot/7"),
        Some("reported"),
        "a failed read keeps its rows"
    );
    assert_eq!(
        baseline.get("bot-fix", "owner/repo#12"),
        Some("7"),
        "and its mapping"
    );
    assert_eq!(
        shared.lock().unwrap().github.as_ref().unwrap().bot_fix,
        BTreeMap::from([("owner/repo#12".to_owned(), "7".to_owned())]),
        "the mapping stands through the outage"
    );
    let fourth = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1720).unwrap();
    assert_eq!(
        rendered(&fourth),
        vec![
            format!("{line_code} report=repeat"),
            format!("{line_secret} report=repeat"),
            "EVENT security-alerts-unread reads=owner/repo/dependabot:permission".to_owned()
        ],
        "a read failing on two consecutive passes is the unread line"
    );
    let standing = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1840).unwrap();
    assert_eq!(
        rendered(&standing),
        vec![
            format!("{line_code} report=repeat"),
            format!("{line_secret} report=repeat")
        ],
        "a standing failure prints no unread line"
    );
    // The read returns: the alert is a repeat, not a first report; the
    // unread row clears.
    world.gh(
        "repos/owner/repo/dependabot/alerts?state=open&per_page=100",
        json!({"body": [dependabot]}),
    );
    let fifth = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1960).unwrap();
    assert_eq!(
        rendered(&fifth)[0],
        format!("{line_dependabot} report=repeat")
    );
    assert_eq!(
        baseline.get("security-alerts-unread", "owner/repo/dependabot"),
        None
    );
    // A verdict recorded for the secret ends its repeats; a reopened alert
    // is news again.
    world.write_fleet(&json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "lanes": [], "fleet_log": [],
        "alerts_triaged": [{"repo": "Owner/Repo", "kind": "secret-scanning", "number": 3, "verdict": "filed"}]}));
    world.gh(
        "repos/owner/repo/code-scanning/alerts?state=open&per_page=100",
        json!({"body": []}),
    );
    let sixth = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 2200).unwrap();
    assert_eq!(
        rendered(&sixth),
        vec![format!("{line_dependabot} report=repeat")]
    );
    assert_eq!(
        baseline.get("security-alert", "owner/repo#secret-scanning/3"),
        None
    );
    world.gh(
        "repos/owner/repo/code-scanning/alerts?state=open&per_page=100",
        json!({"body": [code]}),
    );
    let seventh = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 2440).unwrap();
    assert_eq!(
        rendered(&seventh),
        vec![
            format!("{line_dependabot} report=repeat"),
            line_code.clone()
        ],
        "an alert closed and reopened is a first report again"
    );
    // The link read pages: a pull request linked on the second page links
    // its alert as one on the first does.
    world.gh(
        "graphql owner=owner name=repo",
        json!({"pages": {
            "": {"data": {"repository": {"vulnerabilityAlerts": {"pageInfo": {"hasNextPage": true, "endCursor": "Y3Vyc29yOjE="},
                "nodes": [{"number": 5, "state": "DISMISSED", "dependabotUpdate": null}]}}}},
            "Y3Vyc29yOjE=": {"data": {"repository": {"vulnerabilityAlerts": {"pageInfo": {"hasNextPage": false, "endCursor": "Y3Vyc29yOjI="},
                "nodes": [{"number": 7, "state": "OPEN", "dependabotUpdate": {"pullRequest": {"number": 12, "state": "OPEN"}}}]}}}}
        }}),
    );
    let paged = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 2560).unwrap();
    assert_eq!(
        rendered(&paged),
        vec![
            format!("{line_dependabot} report=repeat"),
            format!("{line_code} report=repeat")
        ],
        "the Dependabot line names the pull request its second page links"
    );
    assert_eq!(
        shared.lock().unwrap().github.as_ref().unwrap().bot_fix,
        BTreeMap::from([("owner/repo#12".to_owned(), "7".to_owned())])
    );
    // The Dependabot list pages by the Link header's cursor, never a page
    // number GitHub refuses: an alert on its second page is reported as one
    // on the first is.
    let later = json!({"number": 8, "html_url": format!("{url}/dependabot/8"),
        "dependency": {"package": {"ecosystem": "npm", "name": "undici"}, "manifest_path": "ui/package-lock.json", "scope": "runtime"},
        "security_advisory": {"ghsa_id": "GHSA-dddd-eeee-ffff", "severity": "low"}});
    world.gh(
        "repos/owner/repo/dependabot/alerts?state=open&per_page=100",
        json!({"pages": [[dependabot], [later]]}),
    );
    let cursor_paged = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 2620).unwrap();
    assert_eq!(
        rendered(&cursor_paged),
        vec![
            format!("{line_dependabot} report=repeat"),
            format!("{line_code} report=repeat"),
            format!(
                "EVENT security-alert owner/repo kind=dependabot number=8 severity=low package=undici manifest=ui/package-lock.json scope=runtime advisory=GHSA-dddd-eeee-ffff url={url}/dependabot/8"
            ),
        ],
        "the alert on the list's second page is a first report"
    );
    // A token the reader refuses: the credential source is unread, its line
    // on the second pass, no alert read runs, and the rows and mapping
    // stand.
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o640)).unwrap();
    let calls_before = world.gh_calls().len();
    let eighth = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 2680).unwrap();
    assert_eq!(rendered(&eighth), Vec::<String>::new());
    let ninth = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 2800).unwrap();
    assert_eq!(
        rendered(&ninth),
        vec!["EVENT security-alerts-unread reads=installation-token:credential"]
    );
    assert!(
        !world.gh_calls()[calls_before..]
            .iter()
            .any(|c| c.contains("/alerts?") || c.contains("vulnerabilityAlerts")),
        "no alert read without a usable token"
    );
    assert_eq!(
        baseline.get("security-alert", "owner/repo#dependabot/7"),
        Some("reported")
    );
    assert_eq!(
        shared.lock().unwrap().github.as_ref().unwrap().bot_fix,
        BTreeMap::from([("owner/repo#12".to_owned(), "7".to_owned())])
    );
}

/// A watch started with no `--repo` audits each lane's repository, and a
/// pass with no repository to read names that on its unread line.
#[test]
fn a_watch_with_no_repo_flag_reports_its_lanes_repository_alerts_or_names_none() {
    let url = "https://github.com/owner/repo/security";
    let dependabot = json!({"number": 168, "html_url": format!("{url}/dependabot/168"),
        "dependency": {"package": {"ecosystem": "npm", "name": "undici"}, "manifest_path": ".github/npm-tests/pi-qol/package-lock.json", "scope": "development"},
        "security_advisory": {"ghsa_id": "GHSA-aaaa-bbbb-cccc", "severity": "high"}});
    let mut world = World::new();
    quiet_github(&mut world);
    world.write_fleet(&json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [{"item": "KEN-1", "tracker": "linear", "repo": "owner/repo", "harness": "claude", "window": null, "host": null, "mail_root": "/w/KEN-1", "status": "stopped"}]}));
    world.gh(
        "repos/owner/repo/pulls?state=closed&head=owner%3Aken-1&per_page=100&page=1",
        json!({"body": []}),
    );
    let token = plant_token(&world, "ghs_fixture_overseer");
    world.gh(
        "repos/owner/repo/dependabot/alerts?state=open&per_page=100",
        json!({"body": [dependabot]}),
    );
    for list in [
        "repos/owner/repo/code-scanning/alerts?state=open&per_page=100",
        "repos/owner/repo/secret-scanning/alerts?state=open&hide_secret=true&per_page=100",
    ] {
        world.gh(list, json!({"body": []}));
    }
    world.gh(
        "graphql owner=owner name=repo",
        json!({"body": {"data": {"repository": {"vulnerabilityAlerts": {"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": []}}}}}),
    );
    let settings = world.settings(&[
        ("ORCH_SECURITY_ALERTS", "on"),
        (
            "ORCH_SECURITY_ALERT_TOKEN_FILE",
            &token.display().to_string(),
        ),
    ]);
    let clock = FakeClock::new();
    let mut body =
        github::body(world.github_context(settings.clone(), None, &[], Shared::default()));
    let mut baseline = Baseline::default();
    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&first),
        vec![format!(
            "EVENT security-alert owner/repo kind=dependabot number=168 severity=high package=undici manifest=.github/npm-tests/pi-qol/package-lock.json scope=development advisory=GHSA-aaaa-bbbb-cccc url={url}/dependabot/168"
        )],
        "the lane's repository is audited with no --repo"
    );
    // No lane and no --repo: no repository to read, named on the second pass.
    world.write_fleet(&json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "lanes": [], "fleet_log": []}));
    let mut body = github::body(world.github_context(settings, None, &[], Shared::default()));
    let mut baseline = Baseline::default();
    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1120).unwrap();
    assert_eq!(rendered(&first), Vec::<String>::new());
    let second = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert_eq!(
        rendered(&second),
        vec!["EVENT security-alerts-unread reads=repositories:none"]
    );
}

#[test]
fn a_security_read_failure_reaches_the_overseer_on_its_second_consecutive_pass_alone() {
    let lists = [
        "repos/owner/repo/dependabot/alerts?state=open&per_page=100",
        "repos/owner/repo/code-scanning/alerts?state=open&per_page=100",
        "repos/owner/repo/secret-scanning/alerts?state=open&hide_secret=true&per_page=100",
    ];
    let code_list = lists[1];
    let link = "graphql owner=owner name=repo";
    let linked = json!({"body": {"data": {"repository": {"vulnerabilityAlerts": {
        "pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": []}}}}});
    // A web page answered with a success status, as GitHub's edge serves one.
    let page = json!({"text": "<!DOCTYPE html>\n<html><head><title>Unicorn! · GitHub</title></head><body></body></html>\n"});
    let mut world = World::new();
    quiet_github(&mut world);
    let token = plant_token(&world, "ghs_fixture_overseer");
    for list in lists {
        world.gh(list, json!({"body": []}));
    }
    world.gh(link, page.clone());
    let settings = world.settings(&[
        ("ORCH_SECURITY_ALERTS", "on"),
        (
            "ORCH_SECURITY_ALERT_TOKEN_FILE",
            &token.display().to_string(),
        ),
    ]);
    let clock = FakeClock::new();
    let mut body =
        github::body(world.github_context(settings, None, &["owner/repo"], Shared::default()));
    // A planted row for a repository the watch no longer reads.
    let mut baseline = Baseline::default();
    baseline.apply(set(
        "security-alerts-unread",
        "gone/repo/dependabot",
        "http-502",
    ));
    let mut wall = SINCE_EPOCH + 1000;
    let mut next = |body: &mut watch::Body, baseline: &mut Baseline| {
        wall += 240;
        rendered(&pass(body, baseline, &clock, wall).unwrap())
    };
    let unread = |reads: &str| vec![format!("EVENT security-alerts-unread reads={reads}")];
    let none: Vec<String> = Vec::new();
    // One failure that the next pass reads clean reaches no one.
    assert_eq!(next(&mut body, &mut baseline), none, "the first failure");
    assert_eq!(
        baseline.get("security-alerts-unread", "gone/repo/dependabot"),
        None,
        "a source naming no watched repository is swept"
    );
    world.gh(link, linked.clone());
    assert_eq!(next(&mut body, &mut baseline), none, "read clean");
    assert_eq!(
        baseline.identities("security-alerts-unread"),
        Vec::<String>::new(),
        "a clean read clears its source"
    );
    // Two consecutive failures print once, named by what came back.
    world.gh(link, page.clone());
    assert_eq!(next(&mut body, &mut baseline), none);
    assert_eq!(
        next(&mut body, &mut baseline),
        unread("owner/repo/dependabot-prs:invalid-html"),
        "a web page in place of data, on its second pass"
    );
    assert_eq!(next(&mut body, &mut baseline), none, "a third failure");
    // Another source failing beside it is named alone, on its own second
    // pass, by gh's exit status.
    world.gh(code_list, json!({"exit": 7, "stderr": "something else"}));
    assert_eq!(next(&mut body, &mut baseline), none);
    assert_eq!(
        next(&mut body, &mut baseline),
        unread("owner/repo/code-scanning:exit-7")
    );
    // A token refused for one pass judges no repository source: their rows
    // stand, and the standing failures are not named again.
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o640)).unwrap();
    assert_eq!(next(&mut body, &mut baseline), none);
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(next(&mut body, &mut baseline), none);
    // A named failure whose cause changes is not named again; its row
    // holds the latest cause.
    world.gh(link, json!({"exit": 1, "stderr": "gh: HTTP 502"}));
    assert_eq!(next(&mut body, &mut baseline), none);
    assert_eq!(
        baseline.get("security-alerts-unread", "owner/repo/dependabot-prs"),
        Some("http-502|reported")
    );
    // Read clean, then failing with a cause that alternates: the second
    // consecutive failure is named, with its own cause.
    world.gh(link, linked.clone());
    assert_eq!(next(&mut body, &mut baseline), none);
    world.gh(link, json!({"exit": 1, "stderr": "gh: HTTP 502"}));
    assert_eq!(next(&mut body, &mut baseline), none);
    world.gh(link, page);
    assert_eq!(
        next(&mut body, &mut baseline),
        unread("owner/repo/dependabot-prs:invalid-html")
    );
    world.gh(link, linked);
    world.gh(code_list, json!({"body": []}));
    assert_eq!(next(&mut body, &mut baseline), none);
    assert_eq!(
        baseline.identities("security-alerts-unread"),
        Vec::<String>::new()
    );
}

/// The contribution pass, the recorded bytes.
#[test]
fn outside_contributions_are_reported_once_and_a_pull_request_again_on_a_new_head() {
    let head_a = "a".repeat(40);
    let head_b = "b".repeat(40);
    let pull = |number: u64, login: &str, kind: &str, association: &str, head: &str| json!({"number": number, "state": "open", "title": "a contribution", "body": null, "merged_at": null, "merge_commit_sha": null, "user": {"login": login, "type": kind}, "author_association": association, "head": {"sha": head, "ref": "contribution", "repo": null}, "base": {"ref": "main", "sha": "0123456789abcdef0123456789abcdef01234567"}});
    let issue = |number: u64, login: &str, kind: &str, association: &str, pr: bool| {
        let mut v = json!({"number": number, "state": "open", "created_at": "2026-08-15T09:00:00Z", "user": {"login": login, "type": kind}, "author_association": association});
        if pr {
            v["pull_request"] = json!({"url": "x"});
        }
        v
    };
    let mut world = World::new();
    quiet_github(&mut world);
    world.gh(
        "repos/owner/repo/pulls?state=open&per_page=100&page=1",
        json!({"body": [
            pull(3100, "fixture-visitor", "User", "CONTRIBUTOR", &head_a),
            pull(3134, "fixture-lanes[bot]", "Bot", "CONTRIBUTOR", &head_a),
            pull(3130, "fixture-admin", "User", "COLLABORATOR", &head_a),
            pull(3126, "private-member", "User", "CONTRIBUTOR", &head_a)
        ]}),
    );
    world.gh(
        "repos/owner/repo/issues?state=open&per_page=100&page=1",
        json!({"body": [
            issue(3100, "fixture-visitor", "User", "CONTRIBUTOR", true),
            issue(3101, "fixture-visitor", "User", "NONE", false),
            issue(3129, "teammate", "User", "MEMBER", false),
            issue(3128, "founder", "User", "OWNER", false),
            issue(3127, "private-member", "User", "CONTRIBUTOR", false),
            {"number": 5, "state": "open", "created_at": "2026-08-15T09:00:00Z", "user": null, "author_association": "NONE"}
        ]}),
    );
    world.gh(
        "repos/owner/repo/collaborators/private-member/permission",
        json!({"body": {"permission": "admin"}}),
    );
    let clock = FakeClock::new();
    let mut body = github::body(world.github_context(
        world.settings(&[]),
        None,
        &["owner/repo"],
        Shared::default(),
    ));
    let mut baseline = Baseline::default();
    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&first),
        vec![
            format!(
                "EVENT outside-contribution owner/repo#3100 kind=pr author=fixture-visitor head={head_a}"
            ),
            "EVENT outside-contribution owner/repo#3101 kind=issue author=fixture-visitor"
                .to_owned(),
            "EVENT outside-contribution owner/repo#5 kind=issue author=ghost".to_owned()
        ],
        "an outside pull request, an outside issue and a deleted account's issue are one event each; the fleet prints nothing"
    );
    let permission_reads = |w: &World| {
        w.gh_calls()
            .iter()
            .filter(|c| c.contains("collaborators/"))
            .count()
    };
    // Every author outside by its own fields is asked once per pass: the
    // visitor once for its two items, the private member, the deleted
    // account.
    assert_eq!(
        permission_reads(&world),
        3,
        "one permission read per repository and login: {:?}",
        world.gh_calls()
    );
    let second = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert_eq!(
        rendered(&second),
        Vec::<String>::new(),
        "already reported, same head"
    );
    assert_eq!(
        permission_reads(&world),
        6,
        "the permissions are read again each pass"
    );
    world.gh(
        "repos/owner/repo/pulls?state=open&per_page=100&page=1",
        json!({"body": [pull(3100, "fixture-visitor", "User", "CONTRIBUTOR", &head_b)]}),
    );
    world.gh(
        "repos/owner/repo/issues?state=open&per_page=100&page=1",
        json!({"body": []}),
    );
    let third = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1480).unwrap();
    assert_eq!(
        rendered(&third),
        vec![format!(
            "EVENT outside-contribution owner/repo#3100 kind=pr author=fixture-visitor head={head_b}"
        )],
        "a pushed head is reported once more"
    );
    assert_eq!(
        baseline.get("outside-contribution", "owner/repo#3101"),
        None,
        "an item that left the list loses its row"
    );
    // A failed list is a refusal of the pass, never an empty list.
    world.gh(
        "repos/owner/repo/issues?state=open&per_page=100&page=1",
        json!({"exit": 1, "stderr": "gh: Server Error (HTTP 502)"}),
    );
    let err = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1720).unwrap_err();
    assert_eq!(err.key(), "outside-list-failed", "{err}");
    assert!(
        err.fields()
            .contains(&("list".to_owned(), "issues".to_owned())),
        "{:?}",
        err.fields()
    );
    assert_eq!(
        baseline.get("outside-contribution", "owner/repo#3100"),
        Some(format!("pr {head_b}").as_str()),
        "a refused pass moves no row"
    );
}

/// The budget scan, the recorded bytes of the event and the row's raw
/// compact JSON.
#[test]
fn the_budget_scan_reports_a_completed_producer_run_once_and_keeps_its_row_bytes() {
    let suite = "run-all-budget run=202 attempt=2 os=Linux shard=orch-state suite=slow seconds=301 bound=900 review=300 margin-percent=125";
    let job = "run-all-budget run=202 attempt=2 os=Linux shard=orch-state suite=job seconds=333 bound=900 review=300 margin-percent=125";
    let event = format!(
        "EVENT main-push-budget owner/repo workflow=skill-tests.yml run=202 warnings=[\"{job}\",\"{suite}\"]"
    );
    let world_for = |event_name: &str, branch: &str| {
        let mut world = World::new();
        quiet_github(&mut world);
        quiet_main(&mut world);
        world.gh(
            "repos/owner/repo/actions/workflows/skill-tests.yml/runs?per_page=100&page=1",
            json!({"body": {"total_count": 1, "workflow_runs": [{"id": 202, "created_at": "2026-10-18T00:00:00Z", "status": "completed", "head_branch": branch, "event": event_name, "path": ".github/workflows/skill-tests.yml", "head_sha": "0000000000000000000000000000000000000000", "conclusion": "success", "workflow_id": 1, "updated_at": "2026-10-18T00:00:00Z", "repository": {"id": 1296269, "full_name": "owner/repo"}, "head_repository": {"id": 1296269, "full_name": "owner/repo"}, "pull_requests": []}]}}),
        );
        world.gh(
            "repos/owner/repo/actions/runs/202/jobs?per_page=100&page=1",
            json!({"body": {"total_count": 2, "jobs": [
                {"id": 902, "run_id": 202, "name": "a", "head_sha": "0000000000000000000000000000000000000000", "status": "completed", "conclusion": "success", "started_at": "2026-10-18T00:00:00Z", "completed_at": "2026-10-18T00:01:00Z", "check_run_url": "https://api.github.com/repos/owner/repo/check-runs/902"},
                {"id": 903, "run_id": 202, "name": "b", "head_sha": "0000000000000000000000000000000000000000", "status": "completed", "conclusion": "success", "started_at": "2026-10-18T00:00:00Z", "completed_at": "2026-10-18T00:01:00Z", "check_run_url": "https://api.github.com/repos/owner/repo/check-runs/903"}]}}),
        );
        world.gh(
            "repos/owner/repo/check-runs/902/annotations?per_page=100&page=1",
            json!({"body": [{"annotation_level": "warning", "message": suite}, {"annotation_level": "warning", "message": job},
                {"annotation_level": "notice", "message": suite}, {"annotation_level": "warning", "message": "another warning"}]}),
        );
        world.gh(
            "repos/owner/repo/check-runs/903/annotations?per_page=100&page=1",
            json!({"body": [{"annotation_level": "warning", "message": suite}]}),
        );
        world
    };
    let clock = FakeClock::new();
    let evidence_reads = |w: &World| {
        w.gh_calls()
            .iter()
            .filter(|c| c.contains("/actions/runs/202") || c.contains("check-runs/"))
            .count()
    };
    let world = world_for("push", "main");
    let mut body = github::body(world.github_context(
        world.settings(&[]),
        None,
        &["owner/repo"],
        Shared::default(),
    ));
    let mut baseline = Baseline::default();
    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&first),
        vec![event.clone()],
        "all producer evidence emits one record"
    );
    assert_eq!(
        baseline.get("main-push-budget", "owner/repo:skill-tests.yml"),
        Some(r#"{"watermark":"2026-10-18T00:00:00Z","seen":[202],"pending":[]}"#),
        "saved state is raw compact JSON"
    );
    assert_eq!(evidence_reads(&world), 3, "{:?}", world.gh_calls());
    let second = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1240).unwrap();
    assert_eq!(
        rendered(&second),
        Vec::<String>::new(),
        "a consumed run makes no evidence read"
    );
    assert_eq!(evidence_reads(&world), 3);
    assert_eq!(
        baseline.get("main-push-budget", "owner/repo:skill-tests.yml"),
        Some(r#"{"watermark":"2026-10-18T00:00:00Z","seen":[202],"pending":[]}"#)
    );
    // A null status, which GitHub documents, is a run not yet judged: it
    // reads as unfinished, no record and no evidence read.
    let mut world = world_for("push", "main");
    world.gh(
        "repos/owner/repo/actions/workflows/skill-tests.yml/runs?per_page=100&page=1",
        json!({"body": {"total_count": 1, "workflow_runs": [{"id": 202, "created_at": "2026-10-18T00:00:00Z", "status": null, "head_branch": "main", "event": "push", "path": ".github/workflows/skill-tests.yml", "head_sha": "0000000000000000000000000000000000000000", "conclusion": null, "workflow_id": 1, "updated_at": "2026-10-18T00:00:00Z", "repository": {"id": 1296269, "full_name": "owner/repo"}, "head_repository": {"id": 1296269, "full_name": "owner/repo"}, "pull_requests": []}]}}),
    );
    let mut body = github::body(world.github_context(
        world.settings(&[]),
        None,
        &["owner/repo"],
        Shared::default(),
    ));
    let mut baseline = Baseline::default();
    let unfinished = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&unfinished),
        Vec::<String>::new(),
        "a null status is no completed run: {:?}",
        baseline.get("main-push-budget", "owner/repo:skill-tests.yml")
    );
    assert_eq!(evidence_reads(&world), 0, "{:?}", world.gh_calls());
    assert_eq!(
        baseline.get("main-push-budget", "owner/repo:skill-tests.yml"),
        Some(r#"{"watermark":"2026-10-18T00:00:00Z","seen":[202],"pending":[202]}"#),
        "the unfinished producer run stays pending"
    );
    for (event_name, branch) in [
        (
            "merge_group",
            "gh-readonly-queue/main/pr-5421-c7012cfbf29daef1a5bc63c0ccf179f23a859bc1",
        ),
        ("schedule", "main"),
        ("workflow_dispatch", "main"),
    ] {
        let world = world_for(event_name, branch);
        let mut body = github::body(world.github_context(
            world.settings(&[]),
            None,
            &["owner/repo"],
            Shared::default(),
        ));
        let mut baseline = Baseline::default();
        let produced = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
        assert_eq!(
            rendered(&produced),
            vec![event.clone()],
            "{event_name} {branch} selects"
        );
    }
    for (event_name, branch) in [
        ("workflow_dispatch", "feature"),
        ("merge_group", "gh-readonly-queue/release/pr-7-abc"),
        ("pull_request", "main"),
    ] {
        let world = world_for(event_name, branch);
        let mut body = github::body(world.github_context(
            world.settings(&[]),
            None,
            &["owner/repo"],
            Shared::default(),
        ));
        let mut baseline = Baseline::default();
        let produced = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
        assert_eq!(
            rendered(&produced),
            Vec::<String>::new(),
            "{event_name} {branch} is no producer"
        );
        assert_eq!(
            evidence_reads(&world),
            0,
            "{event_name} {branch}: no evidence read"
        );
    }
}

/// Each pass reports every push run on main that finished red since the
/// last pass, once, oldest first: a red run behind a green one, and a run
/// that was unfinished at the last pass and finished red behind a newer
/// green one, whose creation time the mark kept as the next search's
/// floor. Each names its head and the head of the last green run before it,
/// which the mark keeps across passes. The first pass, with no mark, judges
/// only the standing run. A failed read refuses the pass and moves no mark.
#[test]
fn every_red_push_run_since_the_last_pass_is_reported_once() {
    let (t1, t2, t3, t4) = (
        "2026-10-18T01:00:00Z",
        "2026-10-18T02:00:00Z",
        "2026-10-18T03:00:00Z",
        "2026-10-18T04:00:00Z",
    );
    let mut world = push_world();
    plant_runs(
        &mut world,
        &push_path(None),
        vec![
            push_run(502, t2, "completed", Some("success")),
            push_run(501, t1, "in_progress", None),
            push_run(500, "2026-10-18T00:00:00Z", "completed", Some("success")),
            push_run(499, "2026-10-17T23:00:00Z", "completed", Some("failure")),
        ],
    );
    let clock = FakeClock::new();
    let mut body = github::body(world.github_context(
        world.settings(&[]),
        None,
        &["owner/repo"],
        Shared::default(),
    ));
    let mut baseline = Baseline::default();
    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&first),
        Vec::<String>::new(),
        "with no mark only the standing run is judged"
    );
    assert_eq!(
        baseline.get("main-push-failing", "owner/repo:skill-tests.yml"),
        Some(push_mark(t1, "[[502,1]]", "null", Some(500)).as_str()),
        "the unfinished run holds the floor, the last green run before it the range's start"
    );
    plant_runs(
        &mut world,
        &push_path(Some(t1)),
        vec![
            push_run(504, t4, "completed", Some("success")),
            push_run(503, t3, "completed", Some("failure")),
            push_run(502, t2, "completed", Some("success")),
            push_run(501, t1, "completed", Some("failure")),
        ],
    );
    plant_red_jobs(&mut world, 501);
    plant_red_jobs(&mut world, 503);
    let second = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 2000).unwrap();
    assert_eq!(
        rendered(&second),
        vec![red_line(501, Some(500)), red_line(503, Some(502))],
        "each red run's range starts at the last green run before it, the mark's before the floor"
    );
    assert_eq!(
        baseline.get("main-push-failing", "owner/repo:skill-tests.yml"),
        Some(push_mark(t4, "[[504,1]]", "null", Some(502)).as_str()),
        "the newest green run stands"
    );
    let jobs_reads = |w: &World| {
        w.gh_calls()
            .iter()
            .filter(|c| c.contains("/jobs"))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        jobs_reads(&world),
        [
            "api repos/owner/repo/actions/runs/501/jobs?per_page=100&page=1",
            "api repos/owner/repo/actions/jobs/5010/logs --allow-escape-sequences",
            "api repos/owner/repo/actions/runs/503/jobs?per_page=100&page=1",
            "api repos/owner/repo/actions/jobs/5030/logs --allow-escape-sequences",
        ],
        "a green run's jobs are never read"
    );
    world.gh(
        &push_path(Some(t4)),
        json!({"exit": 1, "stderr": "gh: Server Error (HTTP 502)"}),
    );
    let before = baseline.clone();
    let err = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 3000).unwrap_err();
    assert_eq!(err.key(), "github-read-failed", "{err}");
    assert_eq!(baseline, before, "a failed read moves no mark");
    let t5 = "2026-10-18T05:00:00Z";
    plant_runs(
        &mut world,
        &push_path(Some(t4)),
        vec![
            push_run(505, t5, "completed", Some("failure")),
            push_run(504, t4, "completed", Some("success")),
        ],
    );
    plant_red_jobs(&mut world, 505);
    let third = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 4000).unwrap();
    assert_eq!(rendered(&third), vec![red_line(505, Some(504))]);
    let red = push_mark(
        t5,
        "[[505,1]]",
        r#"{"run":505,"attempt":1,"jobs":["tests"]}"#,
        Some(504),
    );
    let red = red.as_str();
    assert_eq!(
        baseline.get("main-push-failing", "owner/repo:skill-tests.yml"),
        Some(red)
    );
    plant_runs(
        &mut world,
        &push_path(Some(t5)),
        vec![push_run(505, t5, "completed", Some("failure"))],
    );
    let fourth = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 5000).unwrap();
    assert_eq!(
        rendered(&fourth),
        Vec::<String>::new(),
        "a reported run is not reported again"
    );
    assert_eq!(
        baseline.get("main-push-failing", "owner/repo:skill-tests.yml"),
        Some(red)
    );
    assert_eq!(jobs_reads(&world).len(), 6, "{:?}", jobs_reads(&world));
}

/// A completed run of the refresh workflow in GitHub's documented shape.
fn refresh_run(id: u64, created_at: &str, conclusion: &str) -> Value {
    json!({"id": id, "run_attempt": 1, "created_at": created_at, "updated_at": created_at,
        "status": "completed", "conclusion": conclusion, "event": "schedule", "head_branch": "main",
        "path": ".github/workflows/kendex-refresh.yml", "head_sha": push_head(id),
        "workflow_id": 2, "repository": {"id": 1296269, "full_name": "owner/repo"},
        "head_repository": {"id": 1296269, "full_name": "owner/repo"}, "pull_requests": []})
}

/// One job log the duty cannot read as GitHub sent it is one unread item,
/// never the pass's failure. A log carrying its producer's colour and title
/// sequences, which gh refuses to print without its raw-output option, is
/// read with every control dropped; a log gh fails to answer, or answers
/// 404, leaves the refresh incident's cause `unread`, as no cause is judged
/// over a part of the run's failed jobs. In each the pass's merged line
/// prints beside the refresh line.
#[test]
fn an_unreadable_job_log_is_one_unread_item_and_the_pass_goes_on() {
    let escaped = json!({"text": "2026-10-18T00:00:00.0000000Z \u{1b}[31;1mError: refresh\u{1b}[0m \u{9b}blocked\u{7}\r\n2026-10-18T00:00:01.0000000Z \u{1b}]0;title\u{7}done\n"});
    let readable = json!({"text": "2026-10-18T00:00:00.0000000Z Error: refresh blocked\n"});
    let failed = json!({"exit": 1, "stderr": "gh: Server Error (HTTP 502)"});
    let rows: [(&str, Vec<Option<Value>>, &str); 3] = [
        (
            "colour sequences",
            vec![Some(escaped)],
            "Error: refresh blocked",
        ),
        (
            "a failed read",
            vec![Some(readable.clone()), Some(failed)],
            "unread",
        ),
        ("a 404", vec![Some(readable), None], "unread"),
    ];
    let (t1, t2) = ("2026-10-18T01:00:00Z", "2026-10-18T02:00:00Z");
    for (case, logs, cause) in rows {
        let mut world = World::new();
        world.write_fleet(&json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
            "lanes": [{"item": "KEN-1", "tracker": "linear", "harness": "claude", "window": null, "host": null, "mail_root": "/w/KEN-1", "launched_at": "2026-09-20T00:00:00Z", "status": "stopped"}]}));
        world.linear("statuses list", statuses());
        world.linear("issues list", json!({"body": []}));
        world.linear("issues bulk-get", json!({"body": {"issues": {"nodes": [{"identifier": "KEN-1", "state": {"type": "started"}, "description": "", "children": {"nodes": []}}]}}}));
        quiet_github(&mut world);
        world.gh(
            &closed_page("owner/repo", 1),
            json!({"body": [merged_pull(1, "ken-1")]}),
        );
        let runs = vec![
            refresh_run(701, t2, "failure"),
            refresh_run(700, t1, "failure"),
        ];
        plant_runs(
            &mut world,
            "repos/owner/repo/actions/workflows/kendex-refresh.yml/runs?status=completed&per_page=2",
            runs.clone(),
        );
        plant_runs(
            &mut world,
            "repos/owner/repo/actions/workflows/kendex-refresh.yml/runs?per_page=20",
            runs,
        );
        let jobs: Vec<Value> = (0..logs.len() as u64)
            .map(|i| json!({"id": 7010 + i, "run_id": 701, "name": format!("refresh-{i}"),
                "head_sha": push_head(701), "status": "completed", "conclusion": "failure",
                "started_at": t2, "completed_at": t2,
                "check_run_url": format!("https://api.github.com/repos/owner/repo/check-runs/{}", 7010 + i)}))
            .collect();
        world.gh(
            "repos/owner/repo/actions/runs/701/jobs?per_page=100&page=1",
            json!({"body": {"total_count": jobs.len(), "jobs": jobs}}),
        );
        for (i, log) in logs.into_iter().enumerate() {
            if let Some(log) = log {
                world.gh(
                    &format!("repos/owner/repo/actions/jobs/{}/logs", 7010 + i),
                    log,
                );
            }
        }
        let clock = FakeClock::new();
        let mut body = github::body(world.github_context(
            world.settings(&[]),
            Some(SINCE),
            &["owner/repo"],
            Shared::default(),
        ));
        let mut baseline = Baseline::default();
        let said = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000)
            .unwrap_or_else(|e| panic!("{case}: {e}"));
        assert_eq!(
            rendered(&said),
            vec![
                "EVENT merged 1 ken-1 owner/repo".to_owned(),
                format!(
                    "EVENT refresh-failing owner/repo runs=2 last=701 since={t1} report=initial cause={cause}"
                ),
            ],
            "{case}"
        );
    }
}

/// A cancelled run decides nothing when the watch picks the run that
/// stands: on the first pass the red run behind a cancelled newest one is
/// reported and stands red; a later pass whose only run is cancelled keeps
/// it; a red run behind a cancelled one since the last pass is reported.
#[test]
fn a_cancelled_push_run_is_skipped_when_the_standing_run_is_picked() {
    let (t1, t2, t3, t4) = (
        "2026-10-18T01:00:00Z",
        "2026-10-18T02:00:00Z",
        "2026-10-18T03:00:00Z",
        "2026-10-18T04:00:00Z",
    );
    let mut world = push_world();
    plant_runs(
        &mut world,
        &push_path(None),
        vec![
            push_run(302, t2, "completed", Some("cancelled")),
            push_run(301, t1, "completed", Some("failure")),
        ],
    );
    plant_red_jobs(&mut world, 301);
    let clock = FakeClock::new();
    let shared = Shared::default();
    let mut body = github::body(world.github_context(
        world.settings(&[]),
        None,
        &["owner/repo"],
        shared.clone(),
    ));
    let mut baseline = Baseline::default();
    let first = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    assert_eq!(
        rendered(&first),
        vec![red_line(301, None)],
        "a red run with no green run read before it names no range start"
    );
    let red = push_mark(
        t2,
        "[[302,1]]",
        r#"{"run":301,"attempt":1,"jobs":["tests"]}"#,
        None,
    );
    let red = red.as_str();
    assert_eq!(
        baseline.get("main-push-failing", "owner/repo:skill-tests.yml"),
        Some(red)
    );
    let standing = |shared: &Shared| {
        shared
            .lock()
            .unwrap()
            .github
            .as_ref()
            .map(|g| g.main_failing.clone())
    };
    let tests = BTreeMap::from([(
        "owner/repo:skill-tests.yml".to_owned(),
        r#"["tests"]"#.to_owned(),
    )]);
    assert_eq!(standing(&shared), Some(tests.clone()));
    plant_runs(
        &mut world,
        &push_path(Some(t2)),
        vec![push_run(302, t2, "completed", Some("cancelled"))],
    );
    let second = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 2000).unwrap();
    assert_eq!(rendered(&second), Vec::<String>::new());
    assert_eq!(
        baseline.get("main-push-failing", "owner/repo:skill-tests.yml"),
        Some(red),
        "a cancelled run leaves the red run standing"
    );
    assert_eq!(standing(&shared), Some(tests));
    plant_runs(
        &mut world,
        &push_path(Some(t2)),
        vec![
            push_run(304, t4, "completed", Some("cancelled")),
            push_run(303, t3, "completed", Some("failure")),
            push_run(302, t2, "completed", Some("cancelled")),
        ],
    );
    plant_red_jobs(&mut world, 303);
    let third = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 3000).unwrap();
    assert_eq!(rendered(&third), vec![red_line(303, None)]);
    assert_eq!(
        baseline.get("main-push-failing", "owner/repo:skill-tests.yml"),
        Some(
            push_mark(
                t4,
                "[[304,1]]",
                r#"{"run":303,"attempt":1,"jobs":["tests"]}"#,
                None
            )
            .as_str()
        )
    );
}

/// A marked search that reaches GitHub's bound on a filtered run search
/// may leave runs unread: it refuses, never reads as the whole set.
#[test]
fn a_push_search_at_githubs_bound_is_refused() {
    let floor = "2026-10-18T00:00:00Z";
    let mut world = push_world();
    plant_runs(
        &mut world,
        &push_path(None),
        vec![push_run(1, floor, "completed", Some("success"))],
    );
    let base = "repos/owner/repo/actions/workflows/skill-tests.yml/runs?branch=main&event=push&created=%3E%3D2026-10-18T00:00:00Z";
    for page in 0..10_u64 {
        let runs: Vec<Value> = (0..100)
            .map(|i| push_run(1 + page * 100 + i, floor, "completed", Some("success")))
            .collect();
        world.gh(
            &format!("{base}&per_page=100&page={}", page + 1),
            json!({"body": {"total_count": 1000, "workflow_runs": runs}}),
        );
    }
    let clock = FakeClock::new();
    let mut body = github::body(world.github_context(
        world.settings(&[]),
        None,
        &["owner/repo"],
        Shared::default(),
    ));
    let mut baseline = Baseline::default();
    pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 1000).unwrap();
    let before = baseline.clone();
    let err = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + 2000).unwrap_err();
    assert_eq!(err.key(), "github-capped", "{err}");
    assert_eq!(baseline, before);
}

/// The GitHub duty's refusal leaves the tracker's pass standing, each
/// lane's end read on its own. Through the runner with both duties: every
/// gh read fails, the tracker's triage lines land, the Linear lane whose
/// merges the failed read could not name stays stopped with its close held
/// (its landing unrecorded), the GitHub lane stays stopped with no verdict,
/// the tracker's partial failure is one counted line after its news, and
/// the GitHub duty's failure line names `step=github`.
#[test]
fn a_github_refusal_leaves_the_trackers_triage_line_and_close_intact() {
    let mut world = World::new();
    world.linear("statuses list", statuses());
    let mut open = recorded_open_items();
    open[1] = item(
        "KEN-2",
        "2026-08-17T00:00:00Z",
        "Triage",
        "triage",
        Value::Null,
        &[],
    );
    world.linear("issues list", json!({"body": open}));
    world.linear("issues bulk-get", json!({"body": {"issues": {"nodes": [
        {"identifier": "KEN-1", "state": {"type": "completed"}, "description": "## Done when\n- [x] Done\n  Evidence: yes\n", "children": {"nodes": []}},
        {"identifier": "KEN-2", "state": {"type": "triage"}, "children": {"nodes": []}},
        {"identifier": "KEN-3", "state": {"type": "unstarted"}, "children": {"nodes": []}},
        {"identifier": "KEN-4", "state": {"type": "backlog"}, "children": {"nodes": []}},
        {"identifier": "KEN-5", "state": {"type": "unstarted"}, "children": {"nodes": []}}
    ]}}}));
    world.write_fleet(&json!({"issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [{"item": "KEN-1", "tracker": "linear", "repo": "owner/repo", "harness": "codex", "window": null, "host": null,
            "mail_root": "/srv/lane/x", "status": "stopped", "phase_since": "2026-10-09T00:00:00Z", "session_since": "2026-10-09T00:00:00Z"},
            {"item": "issue-7", "tracker": "github", "repo": "owner/repo", "harness": "claude", "window": null, "host": null,
            "mail_root": "/srv/lane/y", "status": "stopped", "session_since": "2026-10-09T00:00:00Z"}]}));
    // No gh reply at all: every GitHub read is a 404 the workflow list
    // cannot prove absent, the merged index's head list and the GitHub
    // lane's issue among them.
    let settings = world.settings(&[]);
    let clock = FakeClock::new();
    let paths = Paths::of(&world.fleet_path()).unwrap();
    let identity = me();
    let mut runner = Runner::new(
        paths.clone(),
        &clock,
        &settings,
        Flags {
            interval: secs(240),
            max_loops: 25,
            since: Some(SINCE.into()),
            repos: Vec::new(),
            fresh: false,
        },
        identity.clone(),
        Recorded {
            pane: "none".into(),
            script: "/w/orch-runtime".into(),
            cwd: "/w".into(),
        },
    )
    .unwrap();
    let ctx = world.context(settings.clone(), Some(SINCE));
    let shared = ctx.shared.clone();
    runner.register(Duty::Tracker, tracker::body(ctx));
    runner.register(
        Duty::GitHub,
        github::body(world.github_context(settings, Some(SINCE), &["owner/repo"], shared.clone())),
    );
    let ended = run_driven(runner, &clock, &paths, &identity, || {
        clock.await_sleepers(1);
        clock.pass(secs(240));
    });
    assert!(ended.is_ok(), "{ended:?}");
    let log = lines(&paths.log);
    assert_eq!(
        log,
        vec![
            "EVENT triage KEN-2",
            "EVENT watch-step-failed step=tracker count=1",
            "EVENT watch-step-failed step=github count=1"
        ],
        "the tracker's news stands; each refusal is its own counted line"
    );
    let latest = shared.lock().unwrap();
    assert!(
        latest.tracker.is_some(),
        "the tracker's inventory handed over"
    );
    assert!(
        latest.github.is_none(),
        "no GitHub inventory from a refused pass"
    );
    assert_eq!(
        latest.terminal.get("KEN-1"),
        Some(&TerminalState::Completed)
    );
    assert_eq!(
        latest.terminal.get("issue-7"),
        None,
        "a refused read is no verdict"
    );
    let status_of = |item: &str| {
        world.fleet()["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["item"] == item)
            .map(|l| l["status"].clone())
    };
    assert_eq!(
        status_of("issue-7"),
        Some(json!("stopped")),
        "no close for the unread item"
    );
    assert_eq!(
        status_of("KEN-1"),
        Some(json!("stopped")),
        "a landing the merged read could not name holds the Linear lane's close"
    );
}

/// The tracker body reads the item with its blocker, the verification body
/// judges the slot it left: the box is `blocked` and names the blocker,
/// with no deadline event, past its deadline too; once the blocker closes
/// the box is due or overdue and the event fires. The first lines and event
/// are the recorded watch's bytes on the suite's own world.
#[test]
fn an_open_blocker_read_by_the_tracker_holds_the_verifying_box_blocked_until_it_closes() {
    const NOW: u64 = 1_790_899_201; // 2026-10-02T00:00:01Z, `verifying_one`'s clock
    const BOX: &str = "## Done when\n- [ ] Post-merge: Read health; Where: service; Why after merge: live release; Trigger: 2026-10-01T12:00:00Z; Deadline: 2026-10-03T00:00:00Z";
    let recorded = |name: &str| lines(&fixtures().join("released-recorded").join(name));
    let mut world = World::new();
    world.linear("statuses list", statuses());
    let verifying_item = |blockers: &[&str]| {
        let mut item = item(
            "KEN-1",
            "2026-09-20T00:00:00Z",
            "Verifying",
            "started",
            json!(1),
            blockers,
        );
        item["description"] = json!(BOX);
        json!({"body": [item]})
    };
    world.linear("issues list", verifying_item(&["KEN-99"]));
    world.linear(
        "issues bulk-get",
        json!({"body": {"issues": {"nodes": [
            {"identifier": "KEN-1", "state": {"type": "started"}, "children": {"nodes": []}}
        ]}}}),
    );
    let clock = FakeClock::new();
    let settings = world.settings(&[]);
    let ctx = world.context(settings.clone(), None);
    let shared = ctx.shared.clone();
    let mut tracker = tracker::body(ctx);
    let lines_slot = verifying::Lines::default();
    let mut verification = verifying::body(verifying::Context {
        settings,
        gh: world.dir.path().join("gh"),
        shared: shared.clone(),
        lines: lines_slot.clone(),
    });
    let mut baseline = Baseline::default();
    pass(&mut tracker, &mut baseline, &clock, NOW).unwrap();
    assert_eq!(
        shared.lock().unwrap().tracker.as_ref().unwrap().verifying[0].blocked_by_open,
        vec!["KEN-99".to_owned()],
        "the tracker hands the blockers over"
    );
    let produced = pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        NOW,
    )
    .unwrap();
    assert_eq!(
        *lines_slot.lock().unwrap(),
        recorded("verifying-blocked.lines"),
        "a blocked box is the released watch's blocked line"
    );
    assert_eq!(
        rendered(&produced),
        Vec::<String>::new(),
        "a blocker holds due attention"
    );
    assert_eq!(baseline.get("verifying-deadline", "KEN-1"), Some("-"));
    // The blocker closes: the next tracker read carries none, and the box
    // is due, said once.
    world.linear("issues list", verifying_item(&[]));
    pass(&mut tracker, &mut baseline, &clock, NOW).unwrap();
    let produced = pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        NOW,
    )
    .unwrap();
    assert_eq!(
        *lines_slot.lock().unwrap(),
        recorded("verifying-unblocked.lines")
    );
    let mut want = recorded("verifying-unblocked.events");
    want.extend(recorded("verifying-unblocked.lines"));
    assert_eq!(
        rendered(&produced),
        want,
        "closing a blocker raises due attention"
    );
    // Past its deadline the open blocker still holds the box: blocked, no
    // event; once the blocker closes the box is overdue, said once.
    const PAST: &str = "## Done when\n- [ ] Post-merge: Read health; Where: service; Why after merge: live release; Trigger: 2026-10-01T12:00:00Z; Deadline: 2026-10-01T23:00:00Z";
    let past_item = |blockers: &[&str]| {
        let mut body = verifying_item(blockers);
        body["body"][0]["description"] = json!(PAST);
        body
    };
    world.linear("issues list", past_item(&["KEN-99"]));
    pass(&mut tracker, &mut baseline, &clock, NOW).unwrap();
    let produced = pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        NOW,
    )
    .unwrap();
    assert_eq!(
        *lines_slot.lock().unwrap(),
        vec![
            "verifying KEN-1 box=1 trigger=\"2026-10-01T12:00:00Z\" status=blocked deadline=2026-10-01T23:00:00Z blocked_by=KEN-99 reading=\"Read health\" where=\"service\" why=\"live release\""
        ],
        "an open blocker holds a box past its deadline"
    );
    assert_eq!(rendered(&produced), Vec::<String>::new());
    assert_eq!(baseline.get("verifying-deadline", "KEN-1"), Some("-"));
    world.linear("issues list", past_item(&[]));
    pass(&mut tracker, &mut baseline, &clock, NOW).unwrap();
    let produced = pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        NOW,
    )
    .unwrap();
    let overdue = "verifying KEN-1 box=1 trigger=\"2026-10-01T12:00:00Z\" status=overdue deadline=2026-10-01T23:00:00Z blocked_by=- reading=\"Read health\" where=\"service\" why=\"live release\" read=unread cause=no-reader";
    assert_eq!(*lines_slot.lock().unwrap(), vec![overdue]);
    assert_eq!(
        rendered(&produced),
        vec![
            "EVENT verifying-deadline KEN-1 box=1 trigger=\"2026-10-01T12:00:00Z\" status=overdue deadline=2026-10-01T23:00:00Z read=unread",
            overdue
        ],
        "the closed blocker's past deadline is said once"
    );

    let mut mixed = verifying_item(&["FLT-7", "KEN-99"]);
    mixed["body"][0]["blocked_by_verifying"] = json!(["FLT-7", "KEN-99"]);
    mixed["body"][0]["blocked_by_launch"] = json!([]);
    mixed["body"][0]["description"] = json!(format!(
        "{BOX}\n- [ ] Post-merge: Read the result of FLT-7; Where: service; Why after merge: live release; Trigger: 2026-10-01T12:00:00Z; Deadline: 2026-10-03T00:00:00Z"
    ));
    world.linear("issues list", mixed);
    pass(&mut tracker, &mut baseline, &clock, NOW).unwrap();
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        NOW,
    )
    .unwrap();
    let rows = lines_slot.lock().unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(
        rows[0].starts_with("verifying KEN-1 box=1 ")
            && rows[0].contains(" status=due ")
            && rows[0].contains(" blocked_by=- "),
        "{rows:?}"
    );
    assert!(
        rows[1].starts_with("verifying KEN-1 box=2 ")
            && rows[1].contains(" status=blocked ")
            && rows[1].contains(" blocked_by=FLT-7 "),
        "{rows:?}"
    );
}

#[test]
fn a_failed_verification_read_neither_repeats_nor_forgets_a_told_box() {
    const PATH: &str = "repos/owner/repo/actions/jobs/77";
    const DEADLINE: &str = "2026-10-03T00:00:00Z";
    let deadline = agent_runtime::clock::epoch_secs(DEADLINE).unwrap();
    let mut world = World::new();
    world.linear("comments create", json!({"body": {"success": true}}));
    let shared = Shared::default();
    shared.lock().unwrap().tracker = Some(tracker::TrackerInventory {
        read_at: deadline - 60,
        priorities: Default::default(),
        owed: Vec::new(),
        verifying: vec![tracker::VerifyingItem {
            id: "KEN-1".to_owned(),
            created_at: "2026-10-01T00:00:00Z".to_owned(),
            description: format!(
                "## Done when\n- [ ] Post-merge: job time <= 600 s; Where: https://github.com/owner/repo/actions/runs/5/job/77; Why after merge: runs on main; Deadline: {DEADLINE}"
            ),
            priority: "-".to_owned(),
            container: false,
            blocked_by_open: Vec::new(),
        }],
        open_unblocked: Vec::new(),
        open: Default::default(),
        verifying_blockers: Default::default(),
    });
    let job = json!({"body": {"id": 77, "run_id": 5, "name": "perf",
        "head_sha": "0000000000000000000000000000000000000000", "status": "completed",
        "conclusion": "success", "started_at": "2026-10-01T10:00:00Z",
        "completed_at": "2026-10-01T10:15:00Z",
        "check_run_url": "https://api.github.com/repos/owner/repo/check-runs/77"}});
    let unread = json!({"exit": 1, "stderr": "HTTP 500"});
    let gh = world.dir.path().join("gh");
    let context = |settings| verifying::Context {
        settings,
        gh: gh.clone(),
        shared: shared.clone(),
        lines: verifying::Lines::default(),
    };
    let mut body = verifying::body(context(world.settings(&[])));
    let mut baseline = Baseline::default();
    let clock = FakeClock::new();
    for (wall, answer, event_count) in [
        (deadline - 60, &job, 1),
        (deadline - 50, &unread, 0),
        (deadline - 40, &job, 0),
        (deadline, &unread, 0),
        (deadline + 10, &job, 1),
    ] {
        world.gh(PATH, answer.clone());
        let produced = pass_as(Duty::Verification, &mut body, &mut baseline, &clock, wall).unwrap();
        assert_eq!(
            produced
                .events
                .iter()
                .filter(|event| matches!(event, Event::VerifyingDeadline { .. }))
                .count(),
            event_count,
            "deadline events at {wall}: {:?}",
            rendered(&produced)
        );
        assert_eq!(
            world
                .linear_calls()
                .iter()
                .filter(|call| call.starts_with("comments create KEN-1 --body-file "))
                .count(),
            1,
            "ruling comments at {wall}"
        );
    }
    let parser_tools = world.dir.path().join("parser-tools");
    std::fs::create_dir(&parser_tools).unwrap();
    write_executable(&parser_tools.join("jq"), "#!/bin/sh\nexit 127\n");
    let cli = world.dir.path().join("linear-with-unread-parser");
    write_executable(
        &cli,
        format!(
            "#!/bin/sh\nPATH='{}':\"$PATH\" exec '{}' \"$@\"\n",
            parser_tools.display(),
            world.dir.path().join("linear").display(),
        ),
    );
    let mut unread_parser = verifying::body(context(
        world.settings(&[("OVERSEE_WATCH_TRACKER", cli.to_str().unwrap())]),
    ));
    let before = baseline
        .get(verifying::DEADLINE_ROW, "KEN-1")
        .unwrap()
        .to_owned();
    let produced = pass_as(
        Duty::Verification,
        &mut unread_parser,
        &mut baseline,
        &clock,
        deadline + 20,
    )
    .unwrap();
    assert!(produced.events.is_empty());
    assert_eq!(
        baseline.get(verifying::DEADLINE_ROW, "KEN-1"),
        Some(before.as_str())
    );
    let recovered = pass_as(
        Duty::Verification,
        &mut body,
        &mut baseline,
        &clock,
        deadline + 30,
    )
    .unwrap();
    assert!(recovered.events.is_empty());
    assert_eq!(
        world
            .linear_calls()
            .iter()
            .filter(|call| call.starts_with("comments create KEN-1 --body-file "))
            .count(),
        1,
    );
}

/// A due check whose `Where:` is a GitHub job is read through that job's
/// elapsed seconds and its reading kept in the line and the row key: only
/// a met reading completes the box, once, through the tracker CLI; a failed
/// or inconclusive one takes one comment; a job still running reads
/// missing; a failed read changes only the heartbeat. A check with no
/// comparator reads unread with no GitHub call. Repeating the same answers
/// writes nothing more.
#[test]
fn a_due_check_is_read_through_its_job_and_only_a_met_reading_completes_its_box() {
    const NOW: u64 = 1_790_899_201;
    const JOB: &str = "https://github.com/owner/repo/actions/runs/5/job/77";
    let numeric = format!(
        "## Done when\n- [ ] Post-merge: job time <= 600 s; Where: {JOB}; Why after merge: runs on main; Deadline: 2026-10-03T00:00:00Z"
    );
    let outcome = format!(
        "## Done when\n- [ ] Post-merge: job finishes; Where: {JOB}; Why after merge: runs on main; Deadline: 2026-10-03T00:00:00Z"
    );
    let job = |status: &str, conclusion: Value, completed: Value| {
        json!({"body": {"id": 77, "run_id": 5, "name": "perf",
            "head_sha": "0000000000000000000000000000000000000000", "status": status,
            "conclusion": conclusion, "started_at": "2026-10-01T10:00:00Z", "completed_at": completed,
            "check_run_url": "https://api.github.com/repos/owner/repo/check-runs/77"}})
    };
    /// (description, the job's answer, the line's reading, completions,
    /// the comment's Result field where one is owed, job reads)
    type Row<'a> = (
        &'a str,
        Option<Value>,
        &'a str,
        usize,
        Option<&'a str>,
        usize,
    );
    let rows: Vec<Row> = vec![
        (
            numeric.as_str(),
            Some(job(
                "completed",
                json!("success"),
                json!("2026-10-01T10:06:52Z"),
            )),
            " read=met observed=412",
            1,
            None,
            1,
        ),
        (
            numeric.as_str(),
            Some(job(
                "completed",
                json!("success"),
                json!("2026-10-01T10:15:00Z"),
            )),
            " read=failed observed=900",
            0,
            Some("fail"),
            1,
        ),
        (
            numeric.as_str(),
            Some(job("in_progress", Value::Null, Value::Null)),
            " read=missing",
            0,
            None,
            1,
        ),
        (
            numeric.as_str(),
            Some(job(
                "completed",
                json!("cancelled"),
                json!("2026-10-01T10:01:00Z"),
            )),
            " read=inconclusive cause=cancelled",
            0,
            Some("unread"),
            1,
        ),
        (
            numeric.as_str(),
            None,
            " read=unread cause=read-failed",
            0,
            None,
            1,
        ),
        (
            outcome.as_str(),
            None,
            " read=unread cause=no-reader",
            0,
            None,
            0,
        ),
    ];
    for (description, answer, reading, completions, result, reads) in rows {
        let mut world = World::new();
        world.linear("statuses list", statuses());
        let mut verifying_item = item(
            "KEN-1",
            "2026-09-20T00:00:00Z",
            "Verifying",
            "started",
            json!(1),
            &[],
        );
        verifying_item["description"] = json!(description);
        world.linear("issues list", json!({"body": [verifying_item]}));
        world.linear(
            "issues bulk-get",
            json!({"body": {"issues": {"nodes": [
                {"identifier": "KEN-1", "state": {"type": "started"}, "children": {"nodes": []}}
            ]}}}),
        );
        world.linear("issues complete", json!({"body": {"success": true}}));
        world.linear("comments create", json!({"body": {"success": true}}));
        if let Some(answer) = answer {
            world.gh("repos/owner/repo/actions/jobs/77", answer);
        }
        let clock = FakeClock::new();
        let settings = world.settings(&[]);
        let ctx = world.context(settings.clone(), None);
        let shared = ctx.shared.clone();
        shared.lock().unwrap().github = Some(github::Inventory {
            merge_unread: ["KEN-1".to_owned()].into(),
            ..github::Inventory::default()
        });
        let mut tracker = tracker::body(ctx);
        let lines_slot = verifying::Lines::default();
        let mut verification = verifying::body(verifying::Context {
            settings,
            gh: world.dir.path().join("gh"),
            shared,
            lines: lines_slot.clone(),
        });
        let mut baseline = Baseline::default();
        let kind = reading.split(' ').nth(1).unwrap_or_default();
        let line = format!(
            "verifying KEN-1 box=1 trigger=\"merge\" status=due deadline=2026-10-03T00:00:00Z blocked_by=- reading={} where=\"{JOB}\" why=\"runs on main\"{reading}",
            if description == numeric {
                "\"job time <= 600 s\""
            } else {
                "\"job finishes\""
            }
        );
        let event = format!(
            "EVENT verifying-deadline KEN-1 box=1 trigger=\"merge\" status=due deadline=2026-10-03T00:00:00Z {kind}"
        );
        for round in [1, 2] {
            pass(&mut tracker, &mut baseline, &clock, NOW).unwrap();
            let produced = pass_as(
                Duty::Verification,
                &mut verification,
                &mut baseline,
                &clock,
                NOW,
            )
            .unwrap();
            assert_eq!(*lines_slot.lock().unwrap(), vec![line.clone()], "{reading}");
            let want = if round == 1 && reading != " read=unread cause=read-failed" {
                vec![event.clone(), line.clone()]
            } else {
                Vec::new()
            };
            assert_eq!(rendered(&produced), want, "{reading} round {round}");
        }
        let calls = world.linear_calls();
        let completed: Vec<&String> = calls
            .iter()
            .filter(|c| c.starts_with("issues complete"))
            .collect();
        assert_eq!(completed.len(), completions, "{reading}: {calls:?}");
        for call in completed {
            assert!(
                call.starts_with("issues complete KEN-1 --done-when-met 1 --evidence-file ")
                    && call.ends_with("/evidence"),
                "{call}"
            );
        }
        assert_eq!(
            calls
                .iter()
                .filter(|c| c.starts_with("comments create KEN-1 --body-file "))
                .count(),
            usize::from(result.is_some()),
            "{reading}: {calls:?}"
        );
        // The one comment opens with its result for the person, then
        // records the reading under its box, the watch's marker kept.
        let posted = world.posted_comments();
        let read: Vec<_> = posted
            .iter()
            .map(|(issue, parent, body)| {
                let fields = record_fields(body);
                (
                    issue.as_str(),
                    parent.as_str(),
                    opens_with_prose(body),
                    body.lines().filter(|l| l.starts_with("### Box ")).count(),
                    body.lines().any(|l| l == "### Box 1"),
                    fields.get("Result").cloned(),
                    fields.get("Observed at").cloned(),
                    body.lines().any(|l| l == "read-by=watch"),
                )
            })
            .collect();
        let want: Vec<_> = result
            .iter()
            .map(|result| {
                (
                    "KEN-1",
                    "",
                    true,
                    1,
                    true,
                    Some((*result).to_owned()),
                    Some("2026-10-02T00:00:01Z".to_owned()),
                    true,
                )
            })
            .collect();
        assert_eq!(read, want, "{reading}: {posted:?}");
        assert_eq!(
            world
                .gh_calls()
                .iter()
                .filter(|c| *c == "api repos/owner/repo/actions/jobs/77")
                .count(),
            reads * 2,
            "{reading}: one job read per pass"
        );
    }
}

/// A GitHub item a `Refs` merge left open is judged by the Linear rule
/// from its own merged pull request, and written on its issue: its
/// merge-triggered box, read failed, takes one comment on the issue; read
/// met, it is ticked in the body with its Evidence line, the tick asked
/// again after GitHub refused it. Its release-triggered box waits, also on a
/// later release that does not contain the merge; a release that does is
/// met, ticked, and the issue closes as completed with it. A person's
/// reopen stands even before the watch sees the issue closed. A box the
/// person adds and ticks by hand closes it again once it carries its
/// Evidence line, a refused close asked again. An issue an
/// outside author wrote is no item: its merge left it open, and it is said
/// once for the overseer. A Linear item's row stands while the tracker is
/// unread; no write reaches the tracker CLI.
#[test]
fn a_github_items_post_merge_boxes_are_judged_and_its_issue_closes_at_the_last() {
    const NOW: u64 = 1_790_899_201; // 2026-10-02T00:00:01Z
    const LATER: u64 = 1_791_007_200; // 2026-10-03T06:00:00Z
    const MERGE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const BODY: &str = "## Done when\n- [ ] Branch work lands\n- [ ] Post-merge: job time <= 600 s; Where: https://github.com/owner/repo/actions/runs/5/job/77; Why after merge: runs on main; Deadline: +48h\n- [ ] Post-merge: releases >= 1 release; Where: https://github.com/owner/repo/releases; Why after merge: ships in a release; Trigger: release owner/repo v*; Deadline: +24h\n";
    const ADDED: &str = "- [ ] Post-merge: health reads green; Where: service; Why after merge: the regression; Trigger: 2026-10-05T00:00:00Z; Deadline: 2026-10-06T00:00:00Z\n";
    let mut world = World::new();
    quiet_github(&mut world);
    let outside = json!({"number": 8, "state": "open", "title": "a report", "body": BODY,
        "created_at": "2026-09-20T00:00:00Z", "user": {"login": "visitor", "type": "User"},
        "author_association": "NONE"});
    // `None` is the issue closed: GitHub lists the open ones alone.
    let plant_issue = |world: &mut World, body: Option<&str>| {
        let issue = |state: &str, body: &str| {
            json!({"number": 7, "state": state, "title": "the item", "body": body,
                "created_at": "2026-09-20T00:00:00Z", "user": null, "author_association": "OWNER"})
        };
        let (listed, got) = match body {
            Some(body) => (
                vec![issue("open", body), outside.clone()],
                issue("open", body),
            ),
            None => (vec![outside.clone()], issue("closed", "")),
        };
        world.gh(
            "repos/owner/repo/issues?state=open&per_page=100&page=1",
            json!({ "body": listed }),
        );
        world.gh("repos/owner/repo/issues/7", json!({ "body": got }));
    };
    plant_issue(&mut world, Some(BODY));
    let mut pulls = Vec::new();
    for (number, item) in [(12, 7), (13, 8)] {
        let mut pull = merged_pull(number, &format!("issue-{item}"));
        pull["title"] = json!(format!("fix(issue-{item}): the item"));
        pull["body"] = json!(format!("Refs #{item}"));
        pull["merged_at"] = json!("2026-10-01T00:00:00Z");
        pull["merge_commit_sha"] = json!(MERGE);
        pull["author_association"] = json!("OWNER");
        world.gh(
            &format!("repos/owner/repo/pulls/{number}"),
            json!({"body": pull}),
        );
        pulls.push(pull);
    }
    world.gh(&closed_page("owner/repo", 1), json!({"body": pulls}));
    let job = |completed: &str| {
        json!({"body": {"id": 77, "run_id": 5, "name": "perf",
            "head_sha": "0000000000000000000000000000000000000000", "status": "completed",
            "conclusion": "success", "started_at": "2026-10-01T10:00:00Z",
            "completed_at": completed,
            "check_run_url": "https://api.github.com/repos/owner/repo/check-runs/77"}})
    };
    world.gh(
        "repos/owner/repo/actions/jobs/77",
        job("2026-10-01T10:15:00Z"),
    );
    world.gh(
        "POST repos/owner/repo/issues/7/comments",
        json!({"body": {}}),
    );
    let release =
        |tag: &str, at: &str| json!({"tag_name": tag, "published_at": at, "draft": false});
    world.gh(
        "repos/owner/repo/releases?per_page=100&page=1",
        json!({ "body": [release("v0.9", "2026-09-25T00:00:00Z")] }),
    );
    let clock = FakeClock::new();
    let settings = world.settings(&[]);
    let shared = Shared::default();
    let mut github =
        github::body(world.github_context(settings.clone(), None, &["owner/repo"], shared.clone()));
    let lines_slot = verifying::Lines::default();
    let mut verification = verifying::body(verifying::Context {
        settings,
        gh: world.dir.path().join("gh"),
        shared,
        lines: lines_slot.clone(),
    });
    // A Linear item's row from an earlier run; the tracker is never read here.
    let mut baseline = Baseline::default();
    baseline.apply(set(verifying::DEADLINE_ROW, "KEN-1", "-"));
    let writes = |world: &World| -> Vec<Value> {
        std::fs::read_to_string(world.dir.path().join("gh.log.input"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    };
    let status = |n: u64| -> String {
        let lines = lines_slot.lock().unwrap().clone();
        let prefix = format!("verifying owner/repo#7 box={n} ");
        let line = lines
            .iter()
            .find(|l| l.starts_with(&prefix))
            .unwrap_or_else(|| panic!("box {n}: {lines:?}"));
        line.split(' ')
            .find_map(|field| field.strip_prefix("status="))
            .unwrap()
            .to_owned()
    };
    let mut read_github = |baseline: &mut Baseline, at: u64| -> Result<usize, Error> {
        let said = rendered(&pass_as(Duty::GitHub, &mut github, baseline, &clock, at)?);
        Ok(said
            .iter()
            .filter(|l| *l == "EVENT verifying-unjudged owner/repo#8")
            .count())
    };

    assert_eq!(
        read_github(&mut baseline, NOW).unwrap(),
        1,
        "the outside author's merged issue is said once"
    );
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        NOW,
    )
    .unwrap();
    assert_eq!(
        (status(2), status(3)),
        ("due".to_owned(), "waiting".to_owned())
    );
    assert!(
        lines_slot
            .lock()
            .unwrap()
            .iter()
            .all(|l| !l.contains("owner/repo#8")),
        "an outside author's issue is no item"
    );
    let written = writes(&world);
    assert_eq!(written.len(), 1, "{written:?}");
    assert_eq!(
        written[0]["call"],
        "POST repos/owner/repo/issues/7/comments"
    );
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        NOW + 10,
    )
    .unwrap();
    assert_eq!(writes(&world).len(), 1, "a failed reading is said once");

    // Read met: the tick GitHub refuses is asked again on the next pass.
    world.gh(
        "repos/owner/repo/actions/jobs/77",
        job("2026-10-01T10:06:52Z"),
    );
    world.gh(
        "PATCH repos/owner/repo/issues/7",
        json!({"exit": 1, "stderr": "gh: HTTP 502"}),
    );
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        NOW + 20,
    )
    .unwrap();
    world.gh("PATCH repos/owner/repo/issues/7", json!({"body": {}}));
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        NOW + 30,
    )
    .unwrap();
    let written = writes(&world);
    assert_eq!(written.len(), 3, "{written:?}");
    for tick in &written[1..] {
        assert_eq!(tick["call"], "PATCH repos/owner/repo/issues/7");
        assert_eq!(tick["input"].get("state"), None, "{tick}");
        let lines: Vec<&str> = tick["input"]["body"].as_str().unwrap().lines().collect();
        assert_eq!(lines[1], "- [ ] Branch work lands");
        assert!(lines[2].starts_with("- [x] Post-merge: job time"), "{tick}");
        assert!(lines[3].starts_with("  Evidence: 412 s "), "{tick}");
        assert!(lines[4].starts_with("- [ ] Post-merge: releases"), "{tick}");
    }
    let ticked = written[2]["input"]["body"].as_str().unwrap().to_owned();

    // GitHub now holds the ticked body; a release after the merge that
    // does not contain it leaves the release box waiting.
    plant_issue(&mut world, Some(&ticked));
    world.gh(
        "repos/owner/repo/releases?per_page=100&page=1",
        json!({ "body": [release("v0.9", "2026-09-25T00:00:00Z"), release("v1.0", "2026-10-03T00:00:00Z")] }),
    );
    world.gh(
        &format!("repos/owner/repo/compare/{MERGE}...v1.0"),
        json!({"body": {"status": "behind"}}),
    );
    assert_eq!(read_github(&mut baseline, LATER).unwrap(), 0);
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        LATER,
    )
    .unwrap();
    assert_eq!(status(3), "waiting");
    assert_eq!(writes(&world).len(), 3);

    world.gh(
        &format!("repos/owner/repo/compare/{MERGE}...v1.0"),
        json!({"body": {"status": "ahead"}}),
    );
    // The older merge can prove a release write only if it is the latest.
    // The unread next page could contain a later, less recently edited PR.
    let before = baseline
        .get(verifying::DEADLINE_ROW, "owner/repo#7")
        .map(str::to_owned);
    let mut visible: Vec<_> = (100..200).map(|n| merged_pull(n, "other")).collect();
    visible[0] = pulls[0].clone();
    world.gh(&closed_page("owner/repo", 1), json!({"body": visible}));
    world.gh(
        &closed_page("owner/repo", 2),
        json!({"exit": 1, "stderr": "gh: HTTP 502"}),
    );
    assert_eq!(read_github(&mut baseline, LATER + 30).unwrap(), 0);
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        LATER + 30,
    )
    .unwrap();
    assert_eq!(
        writes(&world).len(),
        3,
        "partial merge history cannot settle the release"
    );
    assert_eq!(
        baseline.get(verifying::DEADLINE_ROW, "owner/repo#7"),
        before.as_deref()
    );
    world.gh(&closed_page("owner/repo", 1), json!({"body": pulls}));
    assert_eq!(read_github(&mut baseline, LATER + 60).unwrap(), 0);
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        LATER + 60,
    )
    .unwrap();
    assert_eq!(status(3), "due");
    let written = writes(&world);
    assert_eq!(written.len(), 4, "{written:?}");
    assert_eq!(
        (
            &written[3]["input"]["state"],
            &written[3]["input"]["state_reason"]
        ),
        (&json!("closed"), &json!("completed"))
    );
    let closed = written[3]["input"]["body"].as_str().unwrap().to_owned();
    assert!(closed.contains("\n- [x] Post-merge: releases"), "{closed}");

    // The issue reopens between GitHub reads, so the met due row still
    // stands from the verification pass that closed it.
    plant_issue(&mut world, Some(&closed));
    // Give the failed refresh its own baseline so the direct reopen
    // assertion still exercises the original route.
    let mut stale = baseline.clone();
    world.gh(
        "repos/owner/repo/issues?state=open&per_page=100&page=1",
        json!({"exit": 1, "stderr": "gh: HTTP 404"}),
    );
    assert!(read_github(&mut stale, LATER + 70).is_err());
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut stale,
        &clock,
        LATER + 70,
    )
    .unwrap();
    assert_eq!(
        writes(&world).len(),
        4,
        "the live issue differs from the inventory"
    );
    plant_issue(&mut world, Some(&closed));
    assert_eq!(read_github(&mut baseline, LATER + 90).unwrap(), 0);
    let prior = baseline
        .get(verifying::DEADLINE_ROW, "owner/repo#7")
        .unwrap();
    assert!(
        prior.starts_with("box=3 ") && prior.ends_with(" read=met"),
        "{prior}"
    );
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        LATER + 90,
    )
    .unwrap();
    assert_eq!(
        writes(&world).len(),
        4,
        "a reopen before the closed read stands"
    );
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut stale,
        &clock,
        LATER + 90,
    )
    .unwrap();
    assert_eq!(writes(&world).len(), 4, "a reopen survives stale inventory");

    // Closed, its row goes; reopened with every box ticked, it stays open.
    plant_issue(&mut world, None);
    assert_eq!(read_github(&mut baseline, LATER + 120).unwrap(), 0);
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        LATER + 120,
    )
    .unwrap();
    assert_eq!(baseline.get(verifying::DEADLINE_ROW, "owner/repo#7"), None);
    plant_issue(&mut world, Some(&closed));
    assert_eq!(read_github(&mut baseline, LATER + 180).unwrap(), 0);
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        LATER + 180,
    )
    .unwrap();
    assert_eq!(writes(&world).len(), 4, "a reopen stands");

    // A box the person adds waits; ticked by hand, the issue closes, the
    // close GitHub refuses asked again.
    let added = format!("{closed}{ADDED}");
    plant_issue(&mut world, Some(&added));
    assert_eq!(read_github(&mut baseline, LATER + 240).unwrap(), 0);
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        LATER + 240,
    )
    .unwrap();
    assert_eq!(status(4), "waiting");
    // Ticked by hand with no Evidence line, the box is not passed: the
    // issue stays open.
    let clicked = added.replace("- [ ] Post-merge: health", "- [x] Post-merge: health");
    plant_issue(&mut world, Some(&clicked));
    assert_eq!(read_github(&mut baseline, LATER + 270).unwrap(), 0);
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        LATER + 270,
    )
    .unwrap();
    assert_eq!(
        writes(&world).len(),
        4,
        "an unproved hand tick closes nothing"
    );
    let proved = format!("{clicked}  Evidence: read by the owner\n");
    plant_issue(&mut world, Some(&proved));
    world.gh(
        "PATCH repos/owner/repo/issues/7",
        json!({"exit": 1, "stderr": "gh: HTTP 502"}),
    );
    assert_eq!(read_github(&mut baseline, LATER + 300).unwrap(), 0);
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        LATER + 300,
    )
    .unwrap();
    let owed = baseline
        .get(verifying::DEADLINE_ROW, "owner/repo#7")
        .unwrap()
        .to_owned();
    world.gh(
        &closed_page("owner/repo", 1),
        json!({"exit": 1, "stderr": "gh: HTTP 502"}),
    );
    assert_eq!(read_github(&mut baseline, LATER + 330).unwrap(), 0);
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        LATER + 330,
    )
    .unwrap();
    assert_eq!(
        writes(&world).len(),
        5,
        "unread landing cannot retry settlement"
    );
    assert_eq!(
        baseline.get(verifying::DEADLINE_ROW, "owner/repo#7"),
        Some(owed.as_str())
    );
    world.gh(&closed_page("owner/repo", 1), json!({"body": pulls}));
    assert_eq!(read_github(&mut baseline, LATER + 360).unwrap(), 0);
    world.gh("PATCH repos/owner/repo/issues/7", json!({"body": {}}));
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        LATER + 360,
    )
    .unwrap();
    let written = writes(&world);
    assert_eq!(written.len(), 6, "{written:?}");
    for close in &written[4..] {
        assert_eq!(
            close["input"],
            json!({"state": "closed", "state_reason": "completed"})
        );
    }
    pass_as(
        Duty::Verification,
        &mut verification,
        &mut baseline,
        &clock,
        LATER + 420,
    )
    .unwrap();
    assert_eq!(
        writes(&world).len(),
        6,
        "a written close is not asked again"
    );

    // Read the release box met again. A refused closing PATCH or a
    // body-only PATCH leaves a later hand close owed. With an ambiguous
    // closing PATCH, the issue may have been closed and reopened.
    for (index, (label, other_box, error, close)) in [
        ("refused final tick", "", Some(422), true),
        ("unconfirmed final tick", "", Some(502), false),
        ("nonfinal tick", ADDED, None, true),
    ]
    .into_iter()
    .enumerate()
    {
        let at = LATER + 480 + index as u64 * 120;
        let body = format!("{ticked}{other_box}");
        plant_issue(&mut world, Some(&body));
        let reply = error.map_or_else(
            || json!({"body": {}}),
            |code| json!({"exit": 1, "stderr": format!("gh: HTTP {code}")}),
        );
        world.gh("PATCH repos/owner/repo/issues/7", reply);
        let before = writes(&world).len();
        assert_eq!(read_github(&mut baseline, at).unwrap(), 0);
        pass_as(
            Duty::Verification,
            &mut verification,
            &mut baseline,
            &clock,
            at,
        )
        .unwrap();
        let attempts = writes(&world);
        assert_eq!(attempts.len(), before + 1, "{label}");
        let attempt = &attempts[before]["input"];
        assert_eq!(
            attempt.get("state").is_some(),
            other_box.is_empty(),
            "{label}"
        );

        let attempted_body = attempt["body"].as_str().unwrap();
        let proved = match error {
            Some(422) => format!(
                "{}  Evidence: checked by hand\n",
                body.replace("- [ ] Post-merge: releases", "- [x] Post-merge: releases")
            ),
            Some(_) => attempted_body.to_owned(),
            None => format!(
                "{}  Evidence: checked by hand\n",
                attempted_body.replace("- [ ] Post-merge: health", "- [x] Post-merge: health")
            ),
        };
        plant_issue(&mut world, Some(&proved));
        world.gh("PATCH repos/owner/repo/issues/7", json!({"body": {}}));
        assert_eq!(read_github(&mut baseline, at + 60).unwrap(), 0);
        pass_as(
            Duty::Verification,
            &mut verification,
            &mut baseline,
            &clock,
            at + 60,
        )
        .unwrap();
        let after = writes(&world);
        assert_eq!(after.len(), before + 1 + usize::from(close), "{label}");
        if close {
            assert_eq!(
                after.last().unwrap()["input"],
                json!({"state": "closed", "state_reason": "completed"}),
                "{label}"
            );
        }
    }

    assert!(
        writes(&world)
            .iter()
            .all(|w| !w["call"].as_str().unwrap().contains("issues/8")),
        "nothing is written on the outside author's issue"
    );
    assert_eq!(baseline.get(verifying::DEADLINE_ROW, "KEN-1"), Some("-"));
    assert!(
        world
            .linear_calls()
            .iter()
            .all(|c| !c.starts_with("issues complete") && !c.starts_with("comments create")),
        "{:?}",
        world.linear_calls()
    );
}

/// The GitHub pass can confirm no merge in the same second Tracker sees
/// an open branch box. The event repeats only after the checklist clears
/// and opens again.
#[test]
fn a_verifying_item_with_an_open_branch_box_is_named_once() {
    if !isolated_row("a_verifying_item_with_an_open_branch_box_is_named_once") {
        return;
    }
    const NOW: u64 = 1_790_899_201;
    let mut world = World::new();
    quiet_github(&mut world);
    let mut fleet = world.fleet();
    fleet["lanes"] = json!([{
        "item": "KEN-1", "tracker": "linear", "repo": "owner/repo", "status": "running",
        "launched_at": agent_runtime::clock::iso_utc(NOW - 60),
    }]);
    world.write_fleet(&fleet);
    world.linear("statuses list", statuses());
    let verifying = |description: &str| {
        let mut item = item(
            "KEN-1",
            "2026-09-20T00:00:00Z",
            "Verifying",
            "started",
            json!(1),
            &[],
        );
        item["description"] = json!(description);
        json!({"body": [item]})
    };
    world.linear(
        "issues bulk-get",
        json!({"body": {"issues": {"nodes": [
            {"identifier": "KEN-1", "state": {"type": "started"}, "children": {"nodes": []}}
        ]}}}),
    );
    let clock = FakeClock::new();
    let settings = world.settings(&[]);
    let ctx = world.context(settings.clone(), None);
    let shared = ctx.shared.clone();
    let mut tracker = tracker::body(ctx);
    let mut github =
        github::body(world.github_context(settings.clone(), None, &["owner/repo"], shared.clone()));
    let mut verification = verifying::body(verifying::Context {
        settings,
        gh: world.dir.path().join("gh"),
        shared,
        lines: verifying::Lines::default(),
    });
    let mut baseline = Baseline::default();
    let open = "## Done when\n- [ ] first";
    let proved = "## Done when\n- [x] first\n  Evidence: tests/a.rs first_row";
    let invalid = vec!["EVENT verifying-invalid KEN-1".to_owned()];
    for (description, want, row) in [
        (open, invalid.clone(), "invalid"),
        (open, Vec::new(), "invalid"),
        (
            proved,
            vec![
                "EVENT verifying-deadline KEN-1 boxes=0".to_owned(),
                "verifying KEN-1 boxes=0".to_owned(),
            ],
            "boxes=0",
        ),
        (open, invalid, "invalid"),
    ] {
        world.linear("issues list", verifying(description));
        for (duty, body) in [(Duty::Tracker, &mut tracker), (Duty::GitHub, &mut github)] {
            let read = pass_as(duty, body, &mut baseline, &clock, NOW).unwrap();
            assert!(read.failed.is_none(), "{duty:?}: {read:?}");
            // The runner stamps the pass after committing the body's changes.
            baseline.apply(Change::Pass { duty, at: NOW });
        }
        let produced = pass_as(
            Duty::Verification,
            &mut verification,
            &mut baseline,
            &clock,
            NOW,
        )
        .unwrap();
        assert_eq!(rendered(&produced), want, "{description:?}");
        assert_eq!(
            baseline.get(verifying::DEADLINE_ROW, "KEN-1"),
            Some(row),
            "{description:?}"
        );
    }
}

/// A comment's record fields: each `**Label**: value` at a line's start,
/// a list item's included.
fn record_fields(body: &str) -> BTreeMap<String, String> {
    body.lines()
        .filter_map(|line| {
            let line = line.strip_prefix("- ").unwrap_or(line);
            let (label, value) = line.strip_prefix("**")?.split_once("**: ")?;
            Some((label.to_owned(), value.to_owned()))
        })
        .collect()
}

/// Whether a comment opens with its result for the person: a sentence,
/// not a record field, a heading or a `key=value` line.
fn opens_with_prose(body: &str) -> bool {
    let first = body.lines().next().unwrap_or_default();
    !first.is_empty()
        && !first.starts_with("**")
        && !first.starts_with('#')
        && !first.split(' ').next().unwrap_or_default().contains('=')
}

#[test]
fn owner_tracker_effects_and_due_asks_follow_the_mailbox_receipt() {
    let world = World::new();
    let root = world.dir.path();
    let mailbox = root.join("mailbox-fixture");
    let stdout = root.join("owner-answers.stdout");
    let stderr = root.join("owner-answers.stderr");
    let calls = root.join("mailbox.calls");
    let closed = root.join("ask.closed");
    std::fs::write(
        &mailbox,
        format!(
            r#"#!/bin/bash
set -eu
printf '%s\n' "$1" >> '{}'
case "$1" in
  owner-answers) cat '{}' ; cat '{}' >&2 ;;
  pending)
    case "$*" in *" --due --unanswered") ;; *) exit 64 ;; esac
    if [ ! -f '{}' ]; then
      printf '%s\n' '{{"id":"ask-1","kind":"ask","owner_tracker_bound":true}}'
      printf '%s\n' '{{"id":"ask-2","kind":"ask","owner_tracker_bound":true}}'
    fi ;;
  resolve)
    case "$*" in *" --default --unanswered") ;; *) exit 64 ;; esac
    if [ "$7" = ask-1 ]; then
      printf '%s\n' 'lane-mail: answer-present=ask-1 id=owner-reply' >&2
      exit 2
    fi
    touch '{}'
    printf '%s\n' 'lane-mail: resolved id=ask-2 by=default answer=answer-1' ;;
  *) exit 64 ;;
esac
"#,
            calls.display(),
            stdout.display(),
            stderr.display(),
            closed.display(),
            closed.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&mailbox, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut settings = world.settings(&[
        ("LANE_MAIL_CLI", mailbox.to_str().unwrap()),
        ("LINEAR_OWNER_ASK_TEAM", "OWNER"),
        ("LINEAR_OWNER_ASK_PROJECT", "Owner asks"),
        ("ORCH_OWNER_EMAIL", "owner@example.com"),
    ]);
    settings.linear_team = None;
    let mut body = tracker::body(world.context(settings, None));
    let clock = FakeClock::new();
    let mut baseline = Baseline::default();
    let unread = "EVENT owner-tracker-unread cause=events";
    let failure = "EVENT owner-ask-unmarked ask-1 issue=OWNER-1 step=close cause=unconfirmed";
    for (pass_n, cause, expected) in [
        (0, Some("unconfirmed"), vec![failure, unread]),
        (1, Some("unconfirmed"), vec![]),
        (2, None, vec![]),
        (3, Some("unconfirmed"), vec![failure, unread]),
    ] {
        let effect =
            json!({"kind":"effect","ask":"ask-1","issue":"OWNER-1","step":"close","cause":cause});
        let state = if cause.is_some() { "unread" } else { "read" };
        let diagnostic = if cause.is_some() {
            "KEN-3624-unread cause=events\n"
        } else {
            ""
        };
        std::fs::write(&stdout, format!("{effect}\nowner-answers: read={state}\n")).unwrap();
        std::fs::write(&stderr, diagnostic).unwrap();
        let produced = pass(&mut body, &mut baseline, &clock, SINCE_EPOCH + pass_n).unwrap();
        assert_eq!(rendered(&produced), expected);
        assert_eq!(produced.failed, None, "pass {pass_n}");
        assert_eq!(closed.exists(), pass_n >= 2, "pass {pass_n}");
    }
    assert_eq!(
        lines(&calls),
        [
            "owner-answers",
            "owner-answers",
            "owner-answers",
            "pending",
            "resolve",
            "resolve",
            "owner-answers"
        ],
        "only a whole read lets the watch check the due asks"
    );
    assert!(world.linear_calls().is_empty());
}

fn me() -> Identity {
    let pid = std::process::id();
    Identity {
        pid,
        start: start_of(pid),
    }
}

#[test]
fn lane_status_judges_the_recorded_pane_not_the_records_status_word() {
    let dir = tempfile::tempdir().unwrap();
    let server = support::Server::start(dir.path(), "fleet");
    let runner = support::Runner::new(&server, "stub-record");
    runner.init_fleet();
    let pane = server.open_window("gh-2", dir.path(), "bash --norc --noprofile");
    // The controller's own server, not the caller's: the one its record
    // names, where a lane it launched is read.
    let controller_dir = tempfile::tempdir().unwrap();
    let controller = support::Server::start(controller_dir.path(), "fleet");
    let there = controller.open_window("gh-5", dir.path(), "bash --norc --noprofile");
    let record = |item: &str, window: &str, launch: Value| {
        json!({
            "item": item, "window": window, "harness": "claude", "status": "running",
            "mail_root": runner.state_dir().display().to_string(),
            "launch": launch,
        })
    };
    let mut fleet = runner.fleet();
    fleet["controller"] = json!({"server_socket": controller.socket.display().to_string()});
    fleet["lanes"] = json!([
        record("KEN-2", "gh-2", json!({"pane": pane, "server": server.pid})),
        // A live process no socket answers for: its server cannot be told
        // from gone.
        record(
            "KEN-3",
            "gh-3",
            json!({"pane": pane, "server": std::process::id()})
        ),
        record("KEN-4", "gh-4", json!({})),
        record(
            "KEN-5",
            "gh-5",
            json!({"pane": there, "server": controller.pid, "server_start": controller.start})
        ),
    ]);
    runner.write_fleet(&fleet);
    let status = |item: &str| {
        let out = runner.run(&["lane", "status", "--item", item]);
        (out.status.code(), reply(&out))
    };
    let (code, answer) = status("KEN-2");
    assert_eq!(code, Some(0), "{answer}");
    assert_eq!(answer["result"]["state"], "exited", "{answer}");
    assert_eq!(answer["result"]["window"], "gh-2");
    assert_eq!(
        answer["result"]["pane_key"],
        format!("{} {pane}", server.pid)
    );
    let (_, answer) = status("KEN-3");
    assert_eq!(answer["result"]["state"], "unreadable", "{answer}");
    assert_eq!(answer["result"]["cause"], "server-unreachable");
    let (_, answer) = status("KEN-4");
    assert_eq!(answer["result"]["state"], "unjudged", "{answer}");
    assert_eq!(answer["result"]["cause"], "pane-unrecorded");
    let (code, answer) = status("KEN-5");
    assert_eq!(code, Some(0), "{answer}");
    assert_eq!(answer["result"]["state"], "exited", "{answer}");
    assert_eq!(
        answer["result"]["pane_key"],
        format!("{} {there}", controller.pid)
    );
    let (code, answer) = status("KEN-9");
    assert_eq!(code, Some(1));
    assert_eq!(answer["refusal"]["key"], "lane-missing", "{answer}");
}

/// The world of a hosted lane's status read: the catalog's packages linked
/// under the state directory, the project the runtime takes its scripts
/// from, so the runtime's provider call reaches the provider the record
/// names.
fn install_scripts(runner: &support::Runner) {
    let skills = runner.state_dir().join(".agents").join("skills");
    std::fs::create_dir_all(&skills).unwrap();
    let catalog = orch_package().parent().unwrap().to_path_buf();
    for package in ["orch", "mailbox", "agent-runtime"] {
        std::os::unix::fs::symlink(catalog.join(package), skills.join(package)).unwrap();
    }
}

fn orch_package() -> PathBuf {
    support::fixtures()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn lane_status_reads_a_provider_pane_through_its_capture_after_its_status_verb() {
    let dir = tempfile::tempdir().unwrap();
    let server = support::Server::start(dir.path(), "fleet");
    let runner = support::Runner::new(&server, "stub-record");
    runner.init_fleet();
    install_scripts(&runner);
    let pane = server.open_window("gh-2", dir.path(), "bash --norc --noprofile");
    let provider = orch_package()
        .join("tests")
        .join("fixtures")
        .join("lane-host");
    let screen = dir.path().join("provider-screen");
    std::fs::write(&screen, "› task\n  press to interrupt\n").unwrap();
    let caps = "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\tpane=verb";
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([{
        "item": "issue-2", "window": "fleet:gh-2", "harness": "codex",
        "host": provider, "status": "running", "mail_root": "/remote/issue-2",
        "launch": {"server": server.pid, "pane": pane}
    }]);
    runner.write_fleet(&fleet);
    let log = dir.path().join("host.log");
    let read = |caps: &str, capture: &str, state: &str, probe: &str| {
        let _ = std::fs::remove_file(&log);
        let env = [
            ("LANE_HOST_STUB_CAPABILITIES", caps),
            ("LANE_HOST_STUB_HARNESS_STATE", state),
            ("LANE_HOST_STUB_CAPTURE_STATUS", capture),
            ("LANE_HOST_STUB_PROBE_STATUS", probe),
            ("LANE_HOST_STUB_CAPTURE_FILE", screen.to_str().unwrap()),
            ("LANE_HOST_STUB_LOG", log.to_str().unwrap()),
        ];
        let out = runner.run_env(&["lane", "status", "--item", "issue-2"], &env);
        let answer = reply(&out);
        assert_eq!(out.status.code(), Some(0), "{answer}");
        (answer, std::fs::read_to_string(&log).unwrap_or_default())
    };
    let count = |calls: &str, verb: &str| calls.lines().filter(|l| l.starts_with(verb)).count();
    // The harness runs on the host and its own pane holds a turn in flight;
    // the local pane under the record is the transport's shell.
    let (answer, calls) = read(caps, "0", "running", "0");
    assert_eq!(answer["result"]["state"], "working", "{answer}");
    assert!(answer["result"]["last_activity"].is_null());
    assert_eq!(count(&calls, "capture --item issue-2"), 1, "{calls}");
    assert_eq!(
        count(&calls, "status --item issue-2 --harness codex"),
        1,
        "{calls}"
    );
    let (answer, _) = read(caps, "2", "running", "0");
    assert_eq!(answer["result"]["state"], "unreadable", "{answer}");
    let cause = answer["result"]["cause"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(cause.starts_with("capture-failed item=issue-2"), "{answer}");
    let (answer, calls) = read(caps, "0", "exited", "0");
    assert_eq!(answer["result"]["state"], "exited", "{answer}");
    assert_eq!(count(&calls, "capture --item issue-2"), 0, "{calls}");
    let (answer, calls) = read(caps, "0", "running", "7");
    assert_eq!(answer["result"]["state"], "unjudged", "{answer}");
    let cause = answer["result"]["cause"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        cause.starts_with("harness-probe-failed item=issue-2"),
        "{answer}"
    );
    assert_eq!(count(&calls, "capture --item issue-2"), 0, "{calls}");

    let activity_caps = format!("{caps}\tstatus-activity=verb");
    let (answer, calls) = read(&activity_caps, "0", "running\nlast_activity=123", "0");
    assert_eq!(answer["result"]["last_activity"], 123, "{answer}");
    assert_eq!(answer["result"]["state"], "working", "{answer}");
    assert_eq!(
        count(&calls, "status --item issue-2 --harness codex --activity"),
        1,
        "{calls}"
    );
    let (answer, _) = read(&activity_caps, "0", "running\nlast_activity=unknown", "0");
    assert!(answer["result"]["last_activity"].is_null());
    let none_caps = activity_caps.replace("status=verb", "status=none");
    let (answer, calls) = read(&none_caps, "0", "running\nlast_activity=123", "0");
    assert!(answer["result"]["last_activity"].is_null());
    assert_eq!(count(&calls, "status --item issue-2"), 0, "{calls}");
}

#[test]
fn lane_status_carries_the_lane_long_counts_read_from_the_items_state() {
    let dir = tempfile::tempdir().unwrap();
    let server = support::Server::start(dir.path(), "fleet");
    let runner = support::Runner::new(&server, "stub-record");
    runner.init_fleet();
    install_scripts(&runner);
    let pane = server.open_window("gh-2", dir.path(), "bash --norc --noprofile");
    let root = dir.path().join("worktree");
    std::fs::create_dir_all(root.join("tmp")).unwrap();
    std::fs::write(
        support::item_record(&root.join("tmp"), "KEN-2"),
        r#"{"stages":[{"kind":"fix"}],"restacks":1,"rereview_cycles":2}"#,
    )
    .unwrap();
    let record = |item: &str, window: &str| {
        json!({
            "item": item, "window": window, "harness": "claude", "status": "running",
            "mail_root": root.display().to_string(),
            "launch": {"pane": pane, "server": server.pid},
        })
    };
    let disk = dir.path().join("disk");
    let remote = disk.join("remote/KEN-4");
    std::fs::create_dir_all(remote.join(".git")).unwrap();
    std::fs::write(remote.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let provider = orch_package().join("tests/fixtures/lane-host");
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([
        record("KEN-2", "gh-2"),
        record("KEN-3", "gh-3"),
        {"item": "KEN-4", "window": "fleet:gh-4", "harness": "codex", "host": provider,
         "status": "running", "mail_root": "/remote/KEN-4"},
    ]);
    runner.write_fleet(&fleet);
    let log = dir.path().join("host.log");
    let env = [
        ("LANE_HOST_STUB_DIR", disk.to_str().unwrap()),
        ("LANE_HOST_STUB_LOG", log.to_str().unwrap()),
    ];
    let status = |item: &str| reply(&runner.run_env(&["lane", "status", "--item", item], &env));
    let answer = status("KEN-2");
    assert_eq!(answer["result"]["state"], "exited", "{answer}");
    assert_eq!(answer["result"]["review_rounds"], "0", "{answer}");
    assert_eq!(
        answer["result"]["review_rounds_with_findings"], "0",
        "{answer}"
    );
    assert_eq!(
        answer["result"]["review_rounds_without_findings"], "0",
        "{answer}"
    );
    assert_eq!(
        answer["result"]["review_round_coverage"], "complete",
        "{answer}"
    );
    assert_eq!(answer["result"]["fix_receipts"], "1", "{answer}");
    assert_eq!(answer["result"]["validation_runs"], "unread", "{answer}");
    assert_eq!(answer["result"]["restacks"], "1", "{answer}");
    assert_eq!(
        answer["result"]["repeated_class_rounds"], "unread",
        "{answer}"
    );
    assert_eq!(answer["result"]["counts_cause"], Value::Null, "{answer}");
    // Close-out between landings removes the item record; a corrupt record
    // cannot prove those zero counts. Both lane readers keep that distinction.
    for (item, checkout) in [("KEN-3", &root), ("KEN-4", &remote)] {
        let path = support::item_record(&checkout.join("tmp"), item);
        for (state, count, coverage, cause, stage) in [
            (None, "0", "complete", "state-absent", "none"),
            (Some("{"), "unread", "unread", "state-unreadable", "unread"),
        ] {
            if let Some(text) = state {
                std::fs::write(&path, text).unwrap();
            }
            let answer = status(item);
            for (key, want) in [
                ("review_rounds", count),
                ("review_rounds_with_findings", count),
                ("review_rounds_without_findings", count),
                ("review_round_coverage", coverage),
                ("fix_receipts", count),
                ("restacks", count),
                ("validation_runs", "unread"),
                ("repeated_class_rounds", "unread"),
                ("stage", stage),
            ] {
                assert_eq!(answer["result"][key], want, "{item} {key}: {answer}");
            }
            assert!(
                answer["result"]["counts_cause"]
                    .as_str()
                    .is_some_and(|value| value.ends_with(cause)),
                "{item}: {answer}"
            );
        }
    }
}

#[test]
fn lane_status_counts_zero_reviews_and_fixes_before_the_first_stage() {
    let dir = tempfile::tempdir().unwrap();
    let server = support::Server::start(dir.path(), "fleet");
    let runner = support::Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let checkout = dir.path();
    let pane = server.open_stub("gh-2", "stub-confirm", checkout, checkout);
    server.await_composer(&pane);

    let item = "KEN-2";
    let mailbox = orch_runtime::marker::mailbox_path(checkout, item);
    std::fs::create_dir_all(&mailbox).unwrap();
    std::fs::write(
        mailbox.join(agent_runtime::rows::LANE_FILE),
        "{\"harness\":\"claude\",\"event\":\"UserPromptSubmit\"}\n",
    )
    .unwrap();
    std::fs::write(
        support::item_record(&checkout.join("tmp"), item),
        r#"{"rereview_cycles":0,"pr_comment_review":{"iterations":0}}"#,
    )
    .unwrap();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([{
        "item": item, "window": "gh-2", "harness": "claude", "status": "running",
        "mail_root": checkout,
        "launch": {"pane": pane, "server": server.pid},
    }]);
    runner.write_fleet(&fleet);

    let out = runner.run(&["lane", "status", "--item", item]);
    let answer = reply(&out);
    assert_eq!(out.status.code(), Some(0), "{answer}");
    for (key, want) in [
        ("state", "working"),
        ("review_rounds", "0"),
        ("review_rounds_with_findings", "0"),
        ("review_rounds_without_findings", "0"),
        ("review_round_coverage", "complete"),
        ("fix_receipts", "0"),
    ] {
        assert_eq!(answer["result"][key], want, "{key}: {answer}");
    }
    assert_eq!(answer["result"]["counts_cause"], Value::Null, "{answer}");
}

/// The facts name the item's newest stage still open in the lane's current
/// session, the record's `session_since`, with its start: a closed stage, a
/// superseded one and one an earlier session left open name none.
#[test]
fn lane_status_names_a_stage_only_while_it_is_open_in_the_lanes_current_session() {
    let dir = tempfile::tempdir().unwrap();
    let server = support::Server::start(dir.path(), "fleet");
    let runner = support::Runner::new(&server, "stub-record");
    runner.init_fleet();
    let root = dir.path().join("worktree");
    std::fs::create_dir_all(root.join("tmp")).unwrap();
    let since: u64 = 1_769_700_000;
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([{
        "item": "KEN-2", "window": "gh-2", "harness": "claude", "status": "running",
        "mail_root": root.display().to_string(), "launch": {},
        "session_since": agent_runtime::clock::iso_utc(since),
    }]);
    runner.write_fleet(&fleet);
    let closed = json!({"kind": "dev", "start": since - 600, "end": since - 300});
    let open = |kind: &str, start: u64| json!({"kind": kind, "start": start});
    for (stages, stage, start) in [
        (
            json!([closed, open("dev", since + 30), open("review", since + 60)]),
            json!("review"),
            json!(since + 60),
        ),
        (
            json!([open("validate", since)]),
            json!("validate"),
            json!(since),
        ),
        (
            json!([closed, {"kind": "review", "start": since + 60, "end": since + 120}]),
            json!("none"),
            Value::Null,
        ),
        (
            json!([{"kind": "fix", "start": since + 60, "superseded": true}]),
            json!("none"),
            Value::Null,
        ),
        (
            json!([open("review", since - 60)]),
            json!("none"),
            Value::Null,
        ),
    ] {
        std::fs::write(
            support::item_record(&root.join("tmp"), "KEN-2"),
            json!({ "stages": stages }).to_string(),
        )
        .unwrap();
        let answer = reply(&runner.run(&["lane", "status", "--item", "KEN-2"]));
        assert_eq!(answer["result"]["stage"], stage, "{stages}: {answer}");
        assert_eq!(answer["result"]["stage_start"], start, "{stages}: {answer}");
    }
}

/// The facts carry the item's post-PR stop only where it was recorded in the
/// lane's current session: the stop the real verb records stands for a
/// session that began before it, and a later launch's `session_since`
/// leaves it unnamed.
#[test]
fn lane_status_names_the_post_pr_stop_only_when_recorded_in_the_lanes_current_session() {
    let dir = tempfile::tempdir().unwrap();
    let server = support::Server::start(dir.path(), "fleet");
    let runner = support::Runner::new(&server, "stub-record");
    runner.init_fleet();
    let ok = |args: &[&str]| {
        let out = runner.run(args);
        assert!(out.status.success(), "{args:?}: {}", support::stderr(&out));
    };
    ok(&["state", "init", "--item", "KEN-2"]);
    let comment = runner.state_dir().join("stop.md");
    ok(&[
        "state",
        "post-pr-stop",
        "record",
        "--item",
        "KEN-2",
        "--name",
        "review-round-cap",
        "--gate",
        "review",
        "--remaining",
        "one unresolved review thread",
        "--comment-file",
        comment.to_str().unwrap(),
    ]);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let stop_since = |since: u64| {
        let mut fleet = runner.fleet();
        fleet["lanes"] = json!([{
            "item": "KEN-2", "window": "gh-2", "harness": "claude", "status": "running",
            "launch": {}, "session_since": agent_runtime::clock::iso_utc(since),
        }]);
        runner.write_fleet(&fleet);
        reply(&runner.run(&["lane", "status", "--item", "KEN-2"]))["result"]["post_pr_stop"].clone()
    };
    let stop = stop_since(now - 3600);
    assert_eq!(stop["name"], "review-round-cap", "{stop}");
    assert_eq!(stop["gate"], "review", "{stop}");
    assert_eq!(stop["remaining"], json!(["one unresolved review thread"]));
    assert_eq!(stop_since(now + 3600), Value::Null);
}

/// A stop an earlier session recorded is not the current session's until
/// the lane reaches it again: the real `record-if-empty` keeps the standing
/// stop and records it now, and the facts name it.
#[test]
fn lane_status_names_a_kept_post_pr_stop_recorded_again_in_the_lanes_current_session() {
    let dir = tempfile::tempdir().unwrap();
    let server = support::Server::start(dir.path(), "fleet");
    let runner = support::Runner::new(&server, "stub-record");
    runner.init_fleet();
    let ok = |args: &[&str]| {
        let out = runner.run(args);
        assert!(out.status.success(), "{args:?}: {}", support::stderr(&out));
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([{
        "item": "KEN-2", "window": "gh-2", "harness": "claude", "status": "running",
        "launch": {}, "session_since": agent_runtime::clock::iso_utc(now - 3600),
    }]);
    runner.write_fleet(&fleet);
    ok(&["state", "init", "--item", "KEN-2"]);
    let remaining = "one unresolved review thread";
    let earlier = json!({
        "name": "review-round-cap", "gate": "review", "remaining": [remaining], "at": now - 7200,
    });
    ok(&[
        "state",
        "set",
        "--item",
        "KEN-2",
        "/post_pr_stop",
        &earlier.to_string(),
    ]);
    let facts = || {
        reply(&runner.run(&["lane", "status", "--item", "KEN-2"]))["result"]["post_pr_stop"].clone()
    };
    assert_eq!(facts(), Value::Null);
    let comment = runner.state_dir().join("stop.md");
    ok(&[
        "state",
        "post-pr-stop",
        "record-if-empty",
        "--item",
        "KEN-2",
        "--name",
        "review-round-cap",
        "--gate",
        "review",
        "--remaining",
        remaining,
        "--comment-file",
        comment.to_str().unwrap(),
    ]);
    let stop = facts();
    assert_eq!(stop["name"], "review-round-cap", "{stop}");
    assert_eq!(stop["gate"], "review", "{stop}");
    assert_eq!(stop["remaining"], json!([remaining]), "{stop}");
}

/// A `pane=local` kind's transport pane holds a shell in its foreground, so
/// the provider's answer is the process proof for both pane kinds and the
/// local pane is judged with it: a shell drawing Codex's idle screen reads
/// `idle`, with one status call and no capture; a provider line naming no
/// `pane` is refused by that key and the lane read unjudged, asking no
/// status.
#[test]
fn lane_status_keeps_a_providers_running_answer_over_a_local_transport_shell() {
    let dir = tempfile::tempdir().unwrap();
    let server = support::Server::start(dir.path(), "fleet");
    let runner = support::Runner::new(&server, "stub-record");
    runner.init_fleet();
    install_scripts(&runner);
    let pane = server.open_window(
        "gh-2",
        dir.path(),
        "printf '%s\\n' '› complete' '› Type a prompt'; exec bash --norc --noprofile",
    );
    let provider = orch_package()
        .join("tests")
        .join("fixtures")
        .join("lane-host");
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([{
        "item": "issue-2", "window": "fleet:gh-2", "harness": "codex",
        "host": provider, "status": "running", "mail_root": "/remote/issue-2",
        "launch": {"server": server.pid, "pane": pane}
    }]);
    runner.write_fleet(&fleet);
    let log = dir.path().join("host.log");
    let explicit = "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\tpane=local";
    let absent = explicit.trim_end_matches("\tpane=local");
    for caps in [explicit, absent] {
        let _ = std::fs::remove_file(&log);
        let env = [
            ("LANE_HOST_STUB_CAPABILITIES", caps),
            ("LANE_HOST_STUB_HARNESS_STATE", "running"),
            ("LANE_HOST_STUB_LOG", log.to_str().unwrap()),
        ];
        let out = runner.run_env(&["lane", "status", "--item", "issue-2"], &env);
        let answer = reply(&out);
        assert_eq!(out.status.code(), Some(0), "{answer}");
        let calls = std::fs::read_to_string(&log).unwrap_or_default();
        let probes = calls
            .lines()
            .filter(|l| l.starts_with("status --item issue-2 --harness codex"))
            .count();
        if caps == explicit {
            assert_eq!(answer["result"]["state"], "idle", "{caps}: {answer}");
            assert_eq!(probes, 1, "{calls}");
        } else {
            assert_eq!(answer["result"]["state"], "unjudged", "{caps}: {answer}");
            assert!(
                answer["result"]["cause"]
                    .as_str()
                    .is_some_and(|c| c.ends_with("cause=capability-invalid key=pane value=")),
                "{answer}"
            );
            assert_eq!(probes, 0, "{calls}");
            assert_eq!(answer["result"]["review_rounds"], "unread", "{answer}");
            assert_eq!(answer["result"]["counts_cause"], Value::Null, "{answer}");
            assert!(!calls.contains("cat --item issue-2"), "{calls}");
        }
        assert!(!calls.contains("capture"), "{calls}");
    }
}

/// The counts read the state where the checkout's own files put it: a local
/// repository whose settings file names `records`, with a decoy under
/// `tmp`; a checkout whose private env file outranks its settings file; two
/// worktrees of a real `git worktree add`, each `.git` a gitfile, the state
/// under the main checkout's `records` or `tmp` over decoys in the
/// worktree's own; a hosted checkout whose settings file comes through the
/// provider's `cat`, the state under the clone its `.git` names where its
/// `tmp` holds none, the clone's own `.git` directory and a worktree's
/// gitfile alike.
#[test]
fn lane_status_reads_the_counts_under_the_state_directory_the_lanes_checkout_names() {
    let dir = tempfile::tempdir().unwrap();
    let server = support::Server::start(dir.path(), "fleet");
    let runner = support::Runner::new(&server, "stub-record");
    runner.init_fleet();
    install_scripts(&runner);
    let pane = server.open_window("gh-2", dir.path(), "bash --norc --noprofile");
    let counts = r#"{"first_panel":{},"rereview_cycles":1,"pr_comment_review":{"iterations":3,"patched_causes":[{"cause":"a","commit":"aaa111"},{"cause":"a","commit":"bbb222"}]},"stages":[{"kind":"fix"},{"kind":"fix"},{"kind":"fix"}],"restacks":4}"#;
    let decoy = r#"{"stages":[{"kind":"fix"}],"restacks":1}"#;
    let settings = "[env]\nORCH_STATE_DIR = \"records\"\n";
    let plant = |root: &Path, files: &[(&str, &str)]| {
        for (name, text) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    };
    // Every `git` here runs under the row's own isolation: no global or
    // system configuration, no maintenance a removal could race.
    let git = |args: &[&str]| {
        let out = support::program("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "gc.auto=0", "-c", "maintenance.auto=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", support::stderr(&out));
    };
    let local = dir.path().join("local");
    std::fs::create_dir_all(&local).unwrap();
    git(&["init", "-q", "-b", "main", &local.display().to_string()]);
    plant(
        &local,
        &[
            ("kendex.settings.toml", settings),
            ("records/items/KEN-2/workflow-state-KEN-2.json", counts),
            ("tmp/items/KEN-2/workflow-state-KEN-2.json", decoy),
            ("tmp/lane-status-KEN-2.md", "Step: review\n"),
        ],
    );
    let private = dir.path().join("private");
    plant(
        &private,
        &[
            ("kendex.settings.toml", settings),
            (".env.local", "export ORCH_STATE_DIR=kept\n"),
            ("kept/items/KEN-3/workflow-state-KEN-3.json", counts),
            ("records/items/KEN-3/workflow-state-KEN-3.json", decoy),
        ],
    );
    let main = dir.path().canonicalize().unwrap().join("main");
    std::fs::create_dir_all(&main).unwrap();
    let main_word = main.display().to_string();
    git(&["init", "-q", "-b", "main", &main_word]);
    git(&[
        "-C",
        &main_word,
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "base",
    ]);
    let configured = main.with_file_name("wt-configured");
    let unnamed = main.with_file_name("wt-unnamed");
    for worktree in [&configured, &unnamed] {
        git(&[
            "-C",
            &main_word,
            "worktree",
            "add",
            "-q",
            "--detach",
            &worktree.display().to_string(),
        ]);
    }
    plant(
        &configured,
        &[
            ("kendex.settings.toml", settings),
            ("records/items/KEN-5/workflow-state-KEN-5.json", decoy),
            ("tmp/items/KEN-5/workflow-state-KEN-5.json", decoy),
        ],
    );
    plant(
        &unnamed,
        &[("tmp/items/KEN-6/workflow-state-KEN-6.json", decoy)],
    );
    plant(
        &main,
        &[
            ("records/items/KEN-5/workflow-state-KEN-5.json", counts),
            ("tmp/items/KEN-6/workflow-state-KEN-6.json", counts),
        ],
    );
    let disk = dir.path().join("disk");
    plant(
        &disk.join("remote").join("KEN-4"),
        &[
            (".git/HEAD", "ref: refs/heads/main\n"),
            ("kendex.settings.toml", settings),
            ("records/items/KEN-4/workflow-state-KEN-4.json", counts),
            ("tmp/lane-status-KEN-4.md", "Step: review\n"),
            (
                "tmp/validation-runs",
                "dev-validate-runs-v1\ndev-validate-a\ndev-validate-b\ndev-validate-c\ndev-validate-d\n",
            ),
        ],
    );
    plant(
        &disk.join("remote").join("KEN-7"),
        &[
            (".git", "gitdir: /remote/clone/.git/worktrees/KEN-7\n"),
            ("kendex.settings.toml", settings),
            ("records/items/KEN-7/workflow-state-KEN-7.json", decoy),
        ],
    );
    plant(
        &disk.join("remote").join("clone"),
        &[("records/items/KEN-7/workflow-state-KEN-7.json", counts)],
    );
    let provider = orch_package()
        .join("tests")
        .join("fixtures")
        .join("lane-host");
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([
        {"item": "KEN-2", "window": "gh-2", "harness": "claude", "status": "running",
         "mail_root": local, "launch": {"pane": pane, "server": server.pid}},
        {"item": "KEN-3", "window": "gh-3", "harness": "claude", "status": "running",
         "mail_root": private, "launch": {"pane": pane, "server": server.pid}},
        {"item": "KEN-4", "window": "fleet:gh-4", "harness": "codex", "host": provider,
         "status": "running", "mail_root": "/remote/KEN-4"},
        {"item": "KEN-5", "window": "gh-5", "harness": "claude", "status": "running",
         "mail_root": configured, "launch": {"pane": pane, "server": server.pid}},
        {"item": "KEN-6", "window": "gh-6", "harness": "claude", "status": "running",
         "mail_root": unnamed, "launch": {"pane": pane, "server": server.pid}},
        {"item": "KEN-7", "window": "fleet:gh-7", "harness": "codex", "host": provider,
         "status": "running", "mail_root": "/remote/KEN-7"},
    ]);
    runner.write_fleet(&fleet);
    let log = dir.path().join("host.log");
    let caps = "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\tpane=local";
    let status = |item: &str| {
        let env = [
            ("LANE_HOST_STUB_CAPABILITIES", caps),
            ("LANE_HOST_STUB_HARNESS_STATE", "exited"),
            ("LANE_HOST_STUB_DIR", disk.to_str().unwrap()),
            ("LANE_HOST_STUB_LOG", log.to_str().unwrap()),
        ];
        reply(&runner.run_env(&["lane", "status", "--item", item], &env))
    };
    for (item, runs) in [
        ("KEN-2", "unread"),
        ("KEN-3", "unread"),
        ("KEN-4", "4"),
        ("KEN-5", "unread"),
        ("KEN-6", "unread"),
        ("KEN-7", "unread"),
    ] {
        let answer = status(item);
        for (key, want) in [
            ("review_rounds", "0"),
            ("fix_receipts", "3"),
            ("validation_runs", runs),
            ("restacks", "4"),
            ("repeated_class_rounds", "1"),
        ] {
            assert_eq!(answer["result"][key], want, "{item} {key}: {answer}");
        }
        assert_eq!(
            answer["result"]["counts_cause"],
            Value::Null,
            "{item}: {answer}"
        );
    }
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    for (item, path) in [
        (
            "KEN-4",
            "/remote/KEN-4/tmp/items/KEN-4/workflow-state-KEN-4.json",
        ),
        ("KEN-4", "/remote/KEN-4/.git/HEAD"),
        ("KEN-4", "/remote/KEN-4/kendex.settings.toml"),
        (
            "KEN-4",
            "/remote/KEN-4/records/items/KEN-4/workflow-state-KEN-4.json",
        ),
        ("KEN-7", "/remote/KEN-7/.git"),
        ("KEN-7", "/remote/KEN-7/kendex.settings.toml"),
        (
            "KEN-7",
            "/remote/clone/records/items/KEN-7/workflow-state-KEN-7.json",
        ),
    ] {
        assert!(
            calls.contains(&format!("cat --item {item} {path}")),
            "{path}: {calls}"
        );
    }
    // The facts ask a host only for what they print: no lane status file is
    // read, nor touched where it is absent, as on the second hosted lane's.
    assert!(!calls.contains("lane-status-"), "{calls}");
    let hosted: Vec<&str> = calls
        .lines()
        .filter(|line| line.contains("--item KEN-7"))
        .map(str::trim_end)
        .collect();
    assert_eq!(
        hosted,
        [
            "status --item KEN-7 --harness codex",
            "cat --item KEN-7 /remote/KEN-7/tmp/validation-runs",
            "touch --item KEN-7",
            "cat --item KEN-7 /remote/KEN-7/tmp/items/KEN-7/workflow-state-KEN-7.json",
            "touch --item KEN-7",
            "cat --item KEN-7 /remote/KEN-7/.git",
            "cat --item KEN-7 /remote/KEN-7/kendex.settings.toml",
            "cat --item KEN-7 /remote/KEN-7/.kendex/settings.toml",
            "touch --item KEN-7",
            "cat --item KEN-7 /remote/KEN-7/.env.local",
            "touch --item KEN-7",
            "cat --item KEN-7 /remote/clone/records/items/KEN-7/workflow-state-KEN-7.json",
        ],
        "{calls}"
    );
}

/// Replace this process's claim with a runner over `world` whose tracker
/// stamp is 10 s old and whose heartbeat is overdue, as at an in-place
/// replacement inside one interval of the last tracker pass, and run it
/// past the tracker's due time; the log.
fn first_heartbeat_after_replacement(world: &World) -> Vec<String> {
    let settings = world.settings(&[]);
    let clock = FakeClock::new();
    let paths = Paths::of(&world.fleet_path()).unwrap();
    let identity = me();
    std::fs::write(
        &paths.pid,
        format!(
            "pid={}\nstate={}\npane=%1\norigin=hand\nscript=/x\ncwd=/x\nstart={}\n",
            identity.pid,
            paths.state.display(),
            identity.start
        ),
    )
    .unwrap();
    let wall = clock.wall_secs();
    let mut baseline = Baseline::default();
    baseline.passes.insert(Duty::Tracker, wall - 10);
    baseline.passes.insert(Duty::Heartbeat, wall - 6000);
    baseline.store(&paths.baseline).unwrap();
    let flags = Flags {
        interval: secs(240),
        max_loops: 25,
        since: None,
        repos: Vec::new(),
        fresh: false,
    };
    let recorded = Recorded {
        pane: "none".into(),
        script: "/w/orch-runtime".into(),
        cwd: "/w".into(),
    };
    let mut runner = Runner::new(
        paths.clone(),
        &clock,
        &settings,
        flags,
        identity.clone(),
        recorded,
    )
    .unwrap();
    let ctx = world.context(settings.clone(), None);
    let shared = ctx.shared.clone();
    runner.register(Duty::Tracker, tracker::body(ctx));
    runner.register(
        Duty::Heartbeat,
        heartbeat::body(heartbeat::Context {
            settings,
            path: world.fleet_path(),
            max_loops: 25,
            interval: secs(240),
            since: None,
            repos: Vec::new(),
            gh: world.dir.path().join("gh"),
            shared,
            verifying: verifying::Lines::default(),
            locking: Locking::FLOCK,
            nonce: 7,
            owner: None,
        }),
    );
    let ended = run_driven(runner, &clock, &paths, &identity, || {
        clock.await_sleepers(1);
        clock.pass(secs(240));
    });
    assert!(ended.is_ok(), "{ended:?}");
    lines(&paths.log)
}

/// A replacement's first heartbeat comes due before its tracker pass, and
/// its tracker slot is empty until that pass: the heartbeat waits for the
/// pass and reads the stub queue, and `unread` stands only for a tracker
/// read that failed, its `watch-step-failed step=tracker` line before it.
#[test]
fn a_replacements_first_heartbeat_reads_the_trackers_first_pass() {
    let mut world = World::new();
    world.linear("statuses list", statuses());
    world.linear("issues list", json!({"body": recorded_open_items()}));
    let nodes: Vec<Value> = recorded_open_items()
        .iter()
        .map(|i| json!({"identifier": i["id"], "state": {"type": i["state_type"]}, "children": {"nodes": []}}))
        .collect();
    world.linear(
        "issues bulk-get",
        json!({"body": {"issues": {"nodes": nodes}}}),
    );
    let log = first_heartbeat_after_replacement(&world);
    let heartbeat = log
        .iter()
        .position(|l| l.starts_with("EVENT heartbeat "))
        .unwrap_or_else(|| panic!("{log:?}"));
    assert!(
        !log.iter()
            .any(|l| l == "owed unread" || l.starts_with("open-unblocked count=unread")),
        "{log:?}"
    );
    assert!(
        log[heartbeat..].iter().any(
            |l| l.starts_with("open-unblocked count=") && l != "open-unblocked count=0 items=-"
        ),
        "{log:?}"
    );

    let mut world = World::new();
    world.linear("statuses list", statuses());
    let log = first_heartbeat_after_replacement(&world);
    let failed = log
        .iter()
        .position(|l| l.starts_with("EVENT watch-step-failed step=tracker "))
        .unwrap_or_else(|| panic!("{log:?}"));
    let heartbeat = log
        .iter()
        .position(|l| l.starts_with("EVENT heartbeat "))
        .unwrap_or_else(|| panic!("{log:?}"));
    assert!(failed < heartbeat, "{log:?}");
    assert!(
        log[heartbeat..].iter().any(|l| l == "owed unread"),
        "{log:?}"
    );
}
