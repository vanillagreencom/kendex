//! Process tests of the lane cap and the close guard through the
//! `orch-runtime` executable: the identities the
//! fleet records are processes this test starts and holds, so the kernel
//! table answers for them as it would for a harness, and no model or
//! mailbox takes part. The admission rows run with no tmux server at all: a
//! launch the cap admits fails before any window, since the fleet server it
//! is given does not exist, which is what those rows want, the admission
//! being the transition under test and the committed `preparing` row what
//! the next admission must see. The one row that needs a window opened
//! takes the shared private server.
//!
//! The whole suite reads the kernel's `/proc` process table for the
//! identities it holds, so it runs on Linux alone.
#![cfg(target_os = "linux")]
#![allow(
    clippy::disallowed_methods,
    reason = "the process tests hold owned children and a private tmux server and wait on real time for them"
)]

#[path = "support.rs"]
mod support;

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant, UNIX_EPOCH};

use agent_runtime::clock;
use serde_json::{Value, json};
use support::*;
use tempfile::TempDir;

/// The kernel's state letter for a pid, `None` once its entry is gone.
fn state_of(pid: u32) -> Option<char> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .and_then(|f| f.chars().next())
}

/// End a held child and wait until the kernel holds it as a zombie, exited
/// and awaiting this test; it stays held unreaped, so its pid is reused by
/// nothing this test can see, and it reads gone from here.
fn end(owned: &mut Owned) {
    owned.0.kill().unwrap();
    for _ in 0..500 {
        if state_of(owned.pid()) == Some('Z') {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the ended child never became a zombie");
}

/// The binary against a fleet state in its own directory, with no tmux
/// server to reach (the socket named does not exist), a cap, and the two
/// CLIs a close runs pointed at their quiet stubs.
struct Fleet {
    dir: TempDir,
    cap: u32,
    env: Vec<(String, String)>,
    /// The ssh host of a [`Fleet::ssh`] world, in a folder of its own.
    host: Option<(TempDir, SshHost)>,
}

impl Fleet {
    fn new(cap: u32) -> Fleet {
        Fleet {
            dir: tempfile::tempdir().unwrap(),
            cap,
            env: Vec::new(),
            host: None,
        }
    }

    fn state_dir(&self) -> &Path {
        self.dir.path()
    }

    fn fleet_path(&self) -> PathBuf {
        self.state_dir().join("workflow-state-oversee.json")
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_in(self.state_dir(), args)
    }

    /// [`Fleet::run`] with `cwd` as the runtime's working directory, the
    /// checkout whose worktree list the worktree package reads.
    fn run_in(&self, cwd: &Path, args: &[&str]) -> Output {
        let mut command = isolated();
        command
            .args(["--state-dir", &self.state_dir().display().to_string()])
            .args(args)
            .env(
                "TMUX",
                format!("{},0,0", self.state_dir().join("no-such.sock").display()),
            )
            .env("AGENT_RUNTIME_TMUX_SESSION", "fleet")
            .env("ORCH_OVERSEER_LANES", self.cap.to_string())
            .env("LANE_MAIL_CLI", lane_mail())
            .current_dir(cwd);
        for (name, value) in &self.env {
            command.env(name, value);
        }
        command.output().expect("orch-runtime")
    }

    fn op(&self, request: &Value) -> Output {
        let path = self.state_dir().join("request.json");
        std::fs::write(&path, serde_json::to_vec(request).unwrap()).unwrap();
        self.run(&["op", "--fleet", "--request", &path.display().to_string()])
    }

    fn init_fleet(&self) {
        let out = self.run(&["state", "init", "--fleet"]);
        assert!(out.status.success(), "init: {}", stderr(&out));
    }

    fn registered_checkout(&self) -> PathBuf {
        let checkout = self.state_dir().join("lane");
        registered_worktree(
            self.state_dir(),
            &checkout,
            Some("https://github.com/o/r.git"),
        );
        checkout
    }

    fn fleet(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.fleet_path()).unwrap()).unwrap()
    }

    fn write_lanes(&self, lanes: Vec<Value>) {
        let mut fleet = self.fleet();
        fleet["lanes"] = Value::Array(lanes);
        fleet["intents"] = json!([]);
        std::fs::write(
            self.fleet_path(),
            serde_json::to_string_pretty(&fleet).unwrap(),
        )
        .unwrap();
    }

    fn lane(&self, item: &str) -> Value {
        self.fleet()["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["item"] == item)
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// The accounts judge's listing: `rows` planted as the provider's
    /// `accounts` answer under `fleet-vm`, the host fixture linked into the
    /// state directory, so the listing lists them under that host and
    /// every row keeps the directory it names.
    fn plant_listing(&mut self, rows: &[Value]) {
        let rows: Vec<Value> = rows
            .iter()
            .map(|row| {
                let mut row = row.clone();
                row["measured_through"] = json!("host");
                row
            })
            .collect();
        let env = plant_accounts(
            self.state_dir(),
            self.state_dir(),
            Some("fleet-vm"),
            &rows,
            epoch_now(),
        );
        for (key, value) in env {
            self.env.retain(|(name, _)| *name != key);
            self.env.push((key, value));
        }
    }

    /// The listing made unreadable, or readable again: the host's
    /// capability line refused.
    fn refuse_listing(&self, refused: bool) {
        let path = self.state_dir().join("lane-host.json");
        let mut map: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        map["fleet-vm capabilities"] = if refused {
            json!({"exit": 1, "stderr": "lane-host-fixture: capabilities-refused\n"})
        } else {
            json!({"stdout": "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=verb\tpool=plan\trelaunch=resume\tpark=none\taccounts=none\tland=lane\tpane=local\n"})
        };
        std::fs::write(path, map.to_string()).unwrap();
    }
}

/// The one measured account of the room rows.
const ACCOUNT: &str = "/home/me/.aclaude";

fn epoch_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// [`ACCOUNT`]'s row of `lanes list --json`: a measured Claude account with
/// its weekly window, the binding, at `weekly` percent, read this instant
/// with a week to its reset. Under [`HOURLY_BURN`] each lane on it, the
/// live ones and the candidate, is charged one hour of the week's burn,
/// 100 × 5/168, about 2.98 points, so at 90 percent one live lane and the
/// candidate leave 4.05, under the bound's 5, and the candidate alone 7.02.
fn listing_row(weekly_pct: u64, now: u64) -> Value {
    let weekly = clock::iso_utc(now + 7 * 86_400);
    json!({
        "alias": "aclaude",
        "harness": "claude",
        "config_dir": ACCOUNT,
        "measured_through": "local",
        "status": "ok",
        "verdict": "room",
        "headroom_pct": 100 - weekly_pct,
        "binding_bucket": "weekly",
        "binding_resets_at": weekly,
        "wall": weekly_pct,
        "weekly_pct": weekly_pct,
        "monthly_pct": null,
        "model_buckets": [],
        "resets": {"weekly": weekly, "model": null, "monthly": null},
        "usage_rate_state": "one-sample",
        "usage_age_s": 0,
        "claims": 0,
        "pool": "plan"
    })
}

/// The burn setting at its greatest, so one lane's hour on a weekly window
/// is a charge a test can tell from two lanes'.
const HOURLY_BURN: (&str, &str) = ("AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR", "100");

/// A lane record on [`ACCOUNT`], its harness `process`, holding its slot
/// through a reservation to `until` where one is named.
fn lane_on(
    item: &str,
    status: &str,
    process: Option<&Owned>,
    until: Option<&str>,
    mail_root: &Path,
) -> Value {
    let mut lane = record(item, status, process, mail_root);
    lane["account"] = json!(ACCOUNT);
    if let Some(until) = until {
        lane["reservation"] = json!({"reason": "resume", "until": until});
    }
    lane
}

/// A launch of `item` on [`ACCOUNT`] for `opus` that asks for the
/// account's room to be judged, the request the room judge reads.
fn launch_on(item: &str, mail_root: &Path) -> Value {
    let mut request = launch(item, mail_root);
    request["account"] = json!(ACCOUNT);
    request["model"] = json!("opus");
    request["effort"] = json!("high");
    request["judge_account"] = json!(true);
    request
}

/// A refusal's fields by name.
fn refusal_fields(answer: &Value) -> HashMap<String, String> {
    answer["refusal"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| {
            (
                pair[0].as_str().unwrap().to_owned(),
                pair[1].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// A relaunch is judged without its own lane's charge, and never admitted
/// onto an account another lane has filled. The account's weekly window
/// leaves room for no second lane. KEN-1's record stands stopped with a
/// reservation (a charge) and KEN-2 runs live on the account: KEN-1's
/// relaunch is refused `account-walled` on KEN-2's charge and its own as
/// the candidate (two lanes' projection, not three) and moves nothing but
/// the stamp of its wait for room; with the other lane ended it is admitted, its own
/// reservation left out of the judgement as the relaunch drops it, its
/// record carrying none after and the wait closed into its pauses.
#[test]
fn a_relaunch_is_judged_with_its_own_lanes_charge_left_out() {
    let mut fleet = Fleet::new(4);
    let checkout = fleet.registered_checkout();
    fleet.init_fleet();
    fleet
        .env
        .push((HOURLY_BURN.0.to_owned(), HOURLY_BURN.1.to_owned()));
    let now = epoch_now();
    fleet.plant_listing(&[listing_row(90, now)]);
    let mut other = Owned::sleep();
    let until = clock::iso_utc(now + 3600);
    fleet.write_lanes(vec![
        lane_on("KEN-1", "stopped", None, Some(&until), &checkout),
        lane_on("KEN-2", "running", Some(&other), None, &checkout),
    ]);
    let before = fleet.lane("KEN-1");

    let out = fleet.op(&launch_on("KEN-1", &checkout));
    let answer = reply(&out);
    assert_eq!(
        answer["refusal"]["key"],
        "account-walled",
        "{}",
        stderr(&out)
    );
    let fields = refusal_fields(&answer);
    assert_eq!(fields["account"], ACCOUNT);
    assert_eq!(fields["model"], "opus");
    assert_eq!(fields["bucket"], "weekly");
    assert_eq!(fields["pct"], "90");
    assert_eq!(
        fields["resets-at"],
        clock::iso_utc(now + 7 * 86_400),
        "the walled window's reset, when the start can next be judged"
    );
    let headroom: f64 = fields["projected-headroom"].parse().unwrap();
    assert!(
        (3.9..4.2).contains(&headroom),
        "KEN-2's charge and the candidate's, not KEN-1's own reservation: {headroom}"
    );
    assert!(
        stderr(&out).starts_with(&format!(
            "orch-runtime: account-walled item=KEN-1 account={ACCOUNT} model=opus pct=90 bucket=weekly projected-headroom="
        )),
        "{}",
        stderr(&out)
    );
    let mut held = fleet.lane("KEN-1");
    let wait = held.as_object_mut().unwrap().remove("capacity_wait");
    assert_eq!(
        held, before,
        "a refused relaunch moves nothing but its wait's stamp"
    );
    assert!(live(other.pid()), "a refused relaunch signals nothing");

    end(&mut other);
    let out = fleet.op(&launch_on("KEN-1", &checkout));
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{}", stderr(&out));
    assert_eq!(
        answer["result"]["persisted"]["report"]["admission"]["cap"],
        4
    );
    let relaunched = fleet.lane("KEN-1");
    assert!(
        relaunched.get("reservation").is_none(),
        "the relaunch takes its own reservation's slot: {relaunched}"
    );
    assert_eq!(
        relaunched["pauses"],
        json!([{"from": wait.unwrap()["at"], "to": relaunched["session_since"], "cause": "capacity"}]),
        "an account with no room held the relaunch: {relaunched}"
    );
}

/// The owner's exclusion refuses the runtime's own placing of a lane, never
/// a launch a person names the account for. KEN-1's stopped record is on
/// [`ACCOUNT`], which `AGENT_RUNTIME_ACCOUNT_EXCLUDE` names and which has
/// room: its relaunch from the record is refused `account-excluded`, and
/// the launch request naming the account by hand (`judge_account`) is
/// admitted on that room.
#[test]
fn an_excluded_account_refuses_a_relaunch_from_the_record_and_admits_a_launch_naming_it() {
    let mut fleet = Fleet::new(4);
    let checkout = fleet.registered_checkout();
    fleet.init_fleet();
    fleet.env.push((
        "AGENT_RUNTIME_ACCOUNT_EXCLUDE".to_owned(),
        "aclaude".to_owned(),
    ));
    fleet.plant_listing(&[listing_row(10, epoch_now())]);
    let mut stopped = lane_on("KEN-1", "stopped", None, None, &checkout);
    stopped["model"] = json!("opus");
    fleet.write_lanes(vec![stopped]);
    let mut record = fleet.fleet();
    record["controller"] = json!({
        "server_socket": fleet.state_dir().join("no-such.sock").display().to_string()
    });
    std::fs::write(fleet.fleet_path(), record.to_string()).unwrap();
    let before = fleet.lane("KEN-1");

    let out = fleet.run(&["lane", "relaunch", "--fleet", "KEN-1"]);
    let answer = reply(&out);
    assert_eq!(
        answer["refusal"]["key"],
        "account-excluded",
        "{}",
        stderr(&out)
    );
    assert_eq!(refusal_fields(&answer)["account"], ACCOUNT);
    assert_eq!(
        fleet.lane("KEN-1"),
        before,
        "a refused relaunch moves nothing"
    );

    let out = fleet.op(&launch_on("KEN-1", &checkout));
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{}", stderr(&out));
    assert_eq!(fleet.lane("KEN-1")["account"], ACCOUNT);
}

/// A launch with no record replaces no lane, so every standing charge
/// counts against it. KEN-1's reservation on the account counts against a
/// fresh launch of KEN-3, refused `account-walled` on that one charge with
/// no record written; the listing made unreadable refuses it
/// `account-unjudged`; an account with no row is admitted unjudged, the
/// launch proceeding as given.
#[test]
fn a_launch_with_no_record_is_judged_fresh_and_an_unread_listing_admits_nothing() {
    let mut fleet = Fleet::new(4);
    fleet.init_fleet();
    fleet
        .env
        .push((HOURLY_BURN.0.to_owned(), HOURLY_BURN.1.to_owned()));
    let now = epoch_now();
    fleet.plant_listing(&[listing_row(90, now)]);
    let until = clock::iso_utc(now + 3600);
    fleet.write_lanes(vec![lane_on(
        "KEN-1",
        "stopped",
        None,
        Some(&until),
        fleet.state_dir(),
    )]);

    let out = fleet.op(&launch_on("KEN-3", fleet.state_dir()));
    let answer = reply(&out);
    assert_eq!(
        answer["refusal"]["key"],
        "account-walled",
        "{}",
        stderr(&out)
    );
    let headroom: f64 = refusal_fields(&answer)["projected-headroom"]
        .parse()
        .unwrap();
    assert!(
        (3.9..4.2).contains(&headroom),
        "KEN-1's reservation and the candidate charge a launch that replaces nothing: {headroom}"
    );
    assert_eq!(
        fleet.fleet()["lanes"].as_array().unwrap().len(),
        1,
        "a refused launch writes no record"
    );

    fleet.refuse_listing(true);
    let out = fleet.op(&launch_on("KEN-3", fleet.state_dir()));
    let answer = reply(&out);
    assert_eq!(
        answer["refusal"]["key"],
        "account-unjudged",
        "{}",
        stderr(&out)
    );
    assert_eq!(fleet.fleet()["lanes"].as_array().unwrap().len(), 1);
    fleet.refuse_listing(false);

    let mut unlisted = launch_on("KEN-3", fleet.state_dir());
    unlisted["account"] = json!("/home/me/.other");
    let out = fleet.op(&unlisted);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{}", stderr(&out));
    assert_eq!(fleet.lane("KEN-3")["account"], "/home/me/.other");
}

/// Whether a launch over a record is a relaunch for its account's room is
/// the record's status: a `done` record's request is the item's next phase,
/// judged as a first launch, while a stopped record's is the relaunch it
/// replaces. The account's usage read is refused (`rate_limited`, its kept
/// figure 10 percent used, room for a first launch): the next phase over a
/// `done` record is admitted onto it, and the stopped record's relaunch is
/// refused `account-unmeasured`, since its successor would hold again on
/// that reading.
#[test]
fn a_done_records_next_phase_is_judged_for_room_as_a_first_launch() {
    let cases = [("done", None), ("stopped", Some("account-unmeasured"))];
    for (status, refusal) in cases {
        let mut fleet = Fleet::new(4);
        let checkout = fleet.registered_checkout();
        fleet.init_fleet();
        let now = epoch_now();
        let mut refused = listing_row(10, now);
        refused["status"] = json!("rate_limited");
        refused["usage_age_s"] = json!(600);
        fleet.plant_listing(&[refused]);
        fleet.write_lanes(vec![lane_on("KEN-1", status, None, None, &checkout)]);

        let out = fleet.op(&launch_on("KEN-1", &checkout));
        let answer = reply(&out);
        match refusal {
            None => assert_eq!(answer["ok"], true, "{status}: {}", stderr(&out)),
            Some(key) => assert_eq!(answer["refusal"]["key"], key, "{status}: {}", stderr(&out)),
        }
    }
}

/// A launch that asks for its account's room under a provider whose
/// `accounts` read fails, or is refused at the provider-call bound with
/// every slot held, is refused `account-unjudged`, naming the host and the
/// cause, and writes nothing; the same world answered admits it.
#[test]
fn a_launch_under_a_failed_or_busy_accounts_read_is_refused_and_writes_nothing() {
    let refused = "lane-host-fixture: accounts-refused";
    let cases = [
        (None, None),
        (
            Some(1),
            Some(format!(
                "account-unjudged step=host host={{host}} cause=host-accounts-unreadable host={{host}} exit=1 {refused}"
            )),
        ),
        (
            Some(0),
            Some(
                "account-unjudged step=host host={host} cause=host-busy count=1 cap=1 verb=accounts item=- step=accounts"
                    .to_owned(),
            ),
        ),
    ];
    for (exit, cause) in cases {
        let mut fleet = Fleet::new(4);
        fleet.init_fleet();
        fleet.plant_listing(&[listing_row(10, epoch_now())]);
        let host = fleet.state_dir().join("fleet-vm").display().to_string();
        let cause = cause.map(|c| c.replace("{host}", &host));
        match exit {
            Some(0) => {
                let held = hold_host_slots(&fleet.state_dir().join("home"));
                fleet.env.extend(held);
            }
            Some(exit) => {
                let path = fleet.state_dir().join("lane-host.json");
                let mut map: Value =
                    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                map["fleet-vm accounts"] = json!({"exit": exit, "stderr": format!("{refused}\n")});
                std::fs::write(path, map.to_string()).unwrap();
            }
            None => {}
        }
        let out = fleet.op(&launch_on("KEN-3", fleet.state_dir()));
        let answer = reply(&out);
        let lanes = fleet.fleet()["lanes"].as_array().map_or(0, Vec::len);
        match cause {
            None => {
                assert_eq!(answer["ok"], true, "{}", stderr(&out));
                assert_eq!(lanes, 1);
            }
            Some(cause) => {
                assert_eq!(
                    answer["refusal"]["key"], "account-unjudged",
                    "{exit:?}: {answer}"
                );
                assert_eq!(refusal_fields(&answer)["cause"], cause, "{exit:?}");
                assert_eq!(lanes, 0, "{exit:?}: a refused launch writes no record");
            }
        }
    }
}

/// A launch that names its host is judged on that host, not the fleet's.
/// On a fleet whose provider is this machine, an account with room and no
/// cloud repository grant asked for a Claude cloud session is refused
/// `account-unjudged` by the cloud rule, nothing written; the same account
/// asked for this machine by name is admitted.
#[test]
fn a_named_launch_is_judged_on_the_host_it_names() {
    let mut fleet = Fleet::new(4);
    fleet.init_fleet();
    let env = plant_accounts(
        fleet.state_dir(),
        fleet.state_dir(),
        None,
        &[listing_row(10, epoch_now())],
        epoch_now(),
    );
    fleet.env.extend(env);
    // This machine's listing holds the account under its own home.
    let account = fleet
        .state_dir()
        .join("home/.aclaude")
        .display()
        .to_string();
    let on = |host: &str| {
        let mut request = launch_on("KEN-3", fleet.state_dir());
        request["account"] = json!(account);
        request["host"] = json!(host);
        request
    };

    let out = fleet.op(&on("claude-cloud"));
    let answer = reply(&out);
    assert_eq!(answer["refusal"]["key"], "account-unjudged", "{answer}");
    assert_eq!(
        refusal_fields(&answer)["cause"],
        format!("cloud-repo-unset account={account}"),
        "{answer}"
    );
    assert_eq!(
        fleet.fleet()["lanes"].as_array().map_or(0, Vec::len),
        0,
        "a refused launch writes no record"
    );

    let out = fleet.op(&on("local"));
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
    assert_eq!(fleet.lane("KEN-3")["account"], json!(account));
}

/// An account its word refuses, reserved or retired from its day, may have
/// room, so the refusal is the word's own key, never `account-walled` with
/// the wall's figures: its line naming the word, or the day and who stated
/// it, with no window's figure; nothing is written.
#[test]
fn a_named_reserved_or_retired_account_is_refused_by_its_word_and_writes_nothing() {
    let mut fleet = Fleet::new(4);
    fleet.init_fleet();
    let now = epoch_now();
    let mut reserved = listing_row(0, now);
    reserved["reserved"] = json!(1);
    fleet.plant_listing(&[reserved]);
    let out = fleet.op(&launch_on("KEN-1", fleet.state_dir()));
    let answer = reply(&out);
    assert_eq!(
        answer["refusal"]["key"],
        "account-reserved",
        "{}",
        stderr(&out)
    );
    let fields = refusal_fields(&answer);
    assert_eq!(fields["account"], ACCOUNT);
    assert_eq!(fields["model"], "opus");
    assert_eq!(fields["word"], "reserve");
    assert!(
        !fields.contains_key("pct") && !fields.contains_key("bucket"),
        "no window's figure in a word's refusal: {fields:?}"
    );
    assert!(
        stderr(&out).starts_with(&format!(
            "orch-runtime: account-reserved item=KEN-1 account={ACCOUNT} model=opus word=reserve"
        )),
        "{}",
        stderr(&out)
    );
    let mut ended = listing_row(0, now);
    ended["plan_ends"] = json!("2000-01-01");
    fleet.plant_listing(&[ended]);
    let out = fleet.op(&launch_on("KEN-1", fleet.state_dir()));
    let answer = reply(&out);
    assert_eq!(
        answer["refusal"]["key"],
        "account-retired",
        "{}",
        stderr(&out)
    );
    let fields = refusal_fields(&answer);
    assert_eq!(fields["ends"], "2000-01-01");
    assert_eq!(fields["source"], "provider");
    assert!(
        !fields.contains_key("pct") && !fields.contains_key("bucket"),
        "{fields:?}"
    );
    assert!(
        fleet.fleet()["lanes"]
            .as_array()
            .is_none_or(|lanes| lanes.is_empty()),
        "a refused launch writes no record: {}",
        fleet.fleet()
    );
}

/// The shell launcher reads `account-unmeasured` with
/// `status=provider-unmeasured` as `lane-provider-unmeasured`.
#[test]
fn a_pi_launch_on_a_provider_nothing_bills_is_refused_as_provider_unmeasured() {
    let mut fleet = Fleet::new(4);
    fleet.init_fleet();
    fleet.plant_listing(&[listing_row(0, epoch_now())]);
    let mut request = launch_on("KEN-1", fleet.state_dir());
    request["harness"] = json!("pi");
    request["model"] = json!("sonnet:high");
    let out = fleet.op(&request);
    let answer = reply(&out);
    assert_eq!(
        answer["refusal"]["key"],
        "account-unmeasured",
        "{}",
        stderr(&out)
    );
    let fields = refusal_fields(&answer);
    assert_eq!(fields["status"], "provider-unmeasured");
    assert_eq!(fields["detail"], "none");
    assert!(
        stderr(&out).starts_with(&format!(
            "orch-runtime: account-unmeasured item=KEN-1 account={ACCOUNT} model=sonnet:high status=provider-unmeasured detail=none"
        )),
        "{}",
        stderr(&out)
    );
    assert!(
        fleet.fleet()["lanes"]
            .as_array()
            .is_none_or(|lanes| lanes.is_empty()),
        "a refused launch writes no record: {}",
        fleet.fleet()
    );
}

/// A lane record as a confirmed launch leaves it, its harness `process`,
/// with a pending return and a counter retained.
fn record(item: &str, status: &str, process: Option<&Owned>, mail_root: &Path) -> Value {
    let launch = match process {
        Some(p) => json!({"pane": "%7", "server": 41020, "pid": p.pid(), "start": p.start()}),
        None => Value::Null,
    };
    json!({
        "item": item,
        "harness": "claude",
        "window": format!("fleet:{item}"),
        "mail_root": mail_root.display().to_string(),
        "session_since": "2026-01-29T15:00:00Z",
        "launched_at": "2026-01-29T15:00:00Z",
        "status": status,
        "launch": launch,
        "pending_pr": {"pr": 5814, "repo": "o/r", "head": "abc"},
        "cycles": 2,
    })
}

fn launch(item: &str, mail_root: &Path) -> Value {
    json!({
        "op": "launch-lane",
        "item": item,
        "harness": "claude",
        "mail_root": mail_root.display().to_string(),
        "model": "claude-fable-5-1",
        "class": CLASS,
        "class_reason": CLASS_REASON,
    })
}

fn terminal_close(item: &str) -> Value {
    json!({
        "op": "close-owned-resources",
        "item": item,
        "terminal": {"verdict": "completed", "source": "linear"},
    })
}

/// Through the executable: a lane whose recorded harness is a
/// live process this test holds charges the cap and refuses the next lane
/// at a cap of one with the stable key and its values; the same lane ended
/// charges nothing though its status, pane and pending return still stand,
/// so the next lane is admitted with occupancy zero, its preparing row then
/// charges the cap, and the ended lane's record keeps every field; a stopped
/// lane whose harness runs holds its slot and refuses its own relaunch.
#[test]
fn the_cap_charges_a_live_harness_and_releases_an_ended_one() {
    let fleet = Fleet::new(1);
    let checkout = fleet.registered_checkout();
    fleet.init_fleet();
    let mut harness = Owned::sleep();
    fleet.write_lanes(vec![record(
        "KEN-2101",
        "running",
        Some(&harness),
        &checkout,
    )]);
    let before = fleet.lane("KEN-2101");

    let out = fleet.op(&launch("KEN-2102", &checkout));
    assert!(!out.status.success());
    let answer = reply(&out);
    assert_eq!(answer["ok"], false);
    assert_eq!(answer["refusal"]["key"], "cap-reached");
    assert_eq!(
        answer["refusal"]["fields"],
        json!([
            ["occupancy", "1"],
            ["cap", "1"],
            ["lanes", "1"],
            ["setting", "ORCH_OVERSEER_LANES"],
            [
                "charges",
                json!([{"source": "lane", "item": "KEN-2101", "reason": "live"}]).to_string()
            ]
        ])
    );
    assert!(
        stderr(&out).starts_with(
            "orch-runtime: cap-reached occupancy=1 cap=1 lanes=1 setting=ORCH_OVERSEER_LANES"
        ),
        "{}",
        stderr(&out)
    );
    assert_eq!(fleet.fleet()["lanes"].as_array().unwrap().len(), 1);
    assert!(live(harness.pid()), "a refused launch signals nothing");

    end(&mut harness);
    let out = fleet.op(&launch("KEN-2102", &checkout));
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{}", stderr(&out));
    let admission = &answer["result"]["persisted"]["report"]["admission"];
    assert_eq!(admission["occupancy"], 0);
    assert_eq!(admission["cap"], 1);
    assert_eq!(admission["charges"], json!([]));
    // No fleet server exists here, so the admitted launch fails before any
    // window; the record it leaves is `stopped`, not a charge.
    assert_eq!(
        answer["result"]["effect"]["report"]["intent"]["outcome"],
        "failed"
    );
    assert_eq!(
        fleet.lane("KEN-2101"),
        before,
        "the ended lane keeps every field"
    );

    // A preparing row under an open launch intent charges the cap: plant
    // one as an admission that has not yet confirmed or failed.
    let mut doc = fleet.fleet();
    let lanes = doc["lanes"].as_array_mut().unwrap();
    lanes[1]["status"] = json!("preparing");
    doc["intents"] = json!([{
        "id": "launch-session:KEN-2102:1-1",
        "op": "launch-session",
        "target": "KEN-2102",
        "created_at": "2026-01-29T15:00:00Z",
        "owner": {"pid": 1, "start": "ticks:0"},
        "outcome": "not-started",
        "lane_since": "2026-01-29T15:00:00Z",
    }]);
    std::fs::write(
        fleet.fleet_path(),
        serde_json::to_string_pretty(&doc).unwrap(),
    )
    .unwrap();
    let out = fleet.op(&launch("KEN-2103", &checkout));
    let answer = reply(&out);
    assert_eq!(answer["refusal"]["key"], "cap-reached");
    assert_eq!(answer["refusal"]["fields"][0], json!(["occupancy", "1"]));

    // A stopped lane whose harness still runs holds its slot, and its own
    // relaunch is refused rather than doubling it; once it ends, the
    // relaunch replaces its own lane.
    let fleet = Fleet::new(1);
    let checkout = fleet.registered_checkout();
    fleet.init_fleet();
    let mut stopped = Owned::sleep();
    fleet.write_lanes(vec![record(
        "KEN-2104",
        "stopped",
        Some(&stopped),
        &checkout,
    )]);
    let answer = reply(&fleet.op(&launch("KEN-2105", &checkout)));
    assert_eq!(answer["refusal"]["key"], "cap-reached", "{answer}");
    let answer = reply(&fleet.op(&launch("KEN-2104", &checkout)));
    assert_eq!(answer["refusal"]["key"], "harness-live", "{answer}");
    end(&mut stopped);
    let answer = reply(&fleet.op(&launch("KEN-2104", &checkout)));
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(
        answer["result"]["persisted"]["report"]["admission"]["occupancy"],
        0
    );
}

/// A wall close gives its own replacement one slot past the cap. Fresh
/// starts and ordinary resumes still see the cap, even for the closed item.
#[test]
fn a_confirmed_wall_close_allows_its_replacement_at_and_over_the_cap() {
    for (cap, expired, prior_hold) in [
        ("3", false, false),
        ("2", false, false),
        ("1", false, false),
        ("3", false, true),
        ("2", false, true),
        ("1", false, true),
        ("2", true, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let work = runner.state_dir();
        let old = dir.path().join("old-account");
        let new = dir.path().join("new-account");
        plant_credential(&old);
        plant_credential(&new);

        let mut original = launch_request("KEN-2106", work);
        original["account"] = json!(old);
        let started = effect_report(&runner.op_fleet(&original));
        assert_eq!(started["intent"]["outcome"], "confirmed", "{started}");

        let resume = json!({"reason": "resume", "until": clock::iso_utc(epoch_now() + 600)});
        if prior_hold {
            let reserved = reply(&runner.op_fleet(&json!({
                "op": "reserve-lane",
                "item": "KEN-2106",
                "reason": resume["reason"],
                "until": resume["until"],
            })));
            assert_eq!(reserved["ok"], true, "{reserved}");
        }

        let a = Owned::sleep();
        let b = Owned::sleep();
        let mut fleet = runner.fleet();
        fleet["lanes"].as_array_mut().unwrap().extend([
            record("KEN-2101", "running", Some(&a), work),
            record("KEN-2102", "running", Some(&b), work),
        ]);
        std::fs::write(
            work.join("workflow-state-oversee.json"),
            serde_json::to_vec(&fleet).unwrap(),
        )
        .unwrap();

        let op = |request: &Value| runner.op_fleet_env(request, &[("ORCH_OVERSEER_LANES", cap)]);
        let closed = effect_report(&op(&json!({
            "op": "close-owned-resources",
            "item": "KEN-2106",
            "no_landing": {"reason": "usage-limit", "source": "wall-route"},
        })));
        assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
        assert_eq!(closed["lane"]["status"], "stopped", "{closed}");
        if prior_hold {
            assert_eq!(closed["lane"]["reservation"], resume, "{closed}");
        }

        let mut replacement = launch_request("KEN-2106", work);
        replacement["account"] = json!(new);
        for unrelated in [launch_request("KEN-2107", work), replacement.clone()] {
            let out = op(&unrelated);
            let denied = reply(&out);
            assert_eq!(denied["refusal"]["key"], "cap-reached", "{denied}");
            assert_eq!(refusal_fields(&denied)["occupancy"], "3", "{denied}");
            assert_eq!(refusal_fields(&denied)["cap"], cap, "{denied}");
            let charges_field = &refusal_fields(&denied)["charges"];
            assert!(
                stderr(&out)
                    .lines()
                    .any(|line| line.contains(&format!(" charges={charges_field}")))
            );
            let charges: Vec<Value> = serde_json::from_str(charges_field).unwrap();
            assert_eq!(charges.len(), 3);
            for (item, reason) in [
                ("KEN-2106", "reservation"),
                ("KEN-2101", "live"),
                ("KEN-2102", "live"),
            ] {
                assert!(
                    charges
                        .iter()
                        .any(|c| c["item"] == item && c["reason"] == reason)
                );
            }
        }

        replacement["exclude_account"] = json!(old);
        if expired {
            let mut fleet = runner.fleet();
            fleet["lanes"][0]["reservation"]["until"] = json!("2026-01-29T15:00:00Z");
            runner.write_fleet(&fleet);
            let denied = reply(&op(&replacement));
            assert_eq!(denied["refusal"]["key"], "cap-reached", "{denied}");
            assert_eq!(refusal_fields(&denied)["occupancy"], "2", "{denied}");
            continue;
        }
        let out = op(&replacement);
        let answer = reply(&out);
        assert_eq!(answer["ok"], true, "cap={cap}: {answer}");
        assert_eq!(
            answer["result"]["persisted"]["report"]["admission"]["occupancy"],
            2
        );
        let replaced = effect_report(&out);
        assert_eq!(replaced["intent"]["outcome"], "confirmed", "{replaced}");
        assert_eq!(replaced["lane"]["status"], "running", "{replaced}");
        assert_eq!(replaced["lane"]["account"], json!(new), "{replaced}");
    }
}

/// Ending the wall transfer restores the ordinary same-item exchange. A
/// new operator reservation after the close is also an ordinary hold.
#[test]
fn an_ordinary_resume_can_exchange_its_hold_after_wall_recovery_ends() {
    for new_hold in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let work = runner.state_dir();
        let op = |request: &Value| runner.op_fleet_env(request, &[("ORCH_OVERSEER_LANES", "1")]);
        let launch = launch_request("KEN-2106", work);
        let launched = effect_report(&op(&launch));
        assert_eq!(launched["intent"]["outcome"], "confirmed", "{launched}");
        let until = clock::iso_utc(epoch_now() + 600);
        let reserve = json!({
            "op": "reserve-lane", "item": "KEN-2106", "reason": "resume", "until": until,
        });
        if !new_hold {
            assert_eq!(reply(&op(&reserve))["ok"], true);
        }
        let closed = effect_report(&op(&json!({
            "op": "close-owned-resources",
            "item": "KEN-2106",
            "no_landing": {"reason": "usage-limit", "source": "wall-route"},
        })));
        assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
        assert_eq!(reply(&op(&launch))["refusal"]["key"], "cap-reached");
        let ended = if new_hold {
            op(&reserve)
        } else {
            op(&json!({
                "op": "release-lane", "item": "KEN-2106",
                "session_since": closed["lane"]["session_since"],
                "reason": "wall-relaunch",
            }))
        };
        assert_eq!(reply(&ended)["ok"], true, "{}", stderr(&ended));
        assert_eq!(
            runner.fleet()["lanes"][0]["reservation"],
            json!({"reason": "resume", "until": until})
        );
        assert_eq!(
            reply(&op(&launch_request("KEN-2107", work)))["refusal"]["key"],
            "cap-reached"
        );

        let resumed = op(&launch);
        let reply = reply(&resumed);
        assert_eq!(reply["ok"], true, "new_hold={new_hold}: {reply}");
        let report = effect_report(&resumed);
        assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
        assert_eq!(report["lane"]["status"], "running", "{report}");
    }
}

/// Through the executable: a stopped lane's relaunch the cap refuses is a
/// wait from its first refusal to its admission. The first refusal stamps
/// `capacity_wait` at its own time and a later one leaves that stamp; each
/// prints the refusal a launch with no record prints, byte for byte, with
/// its exit. The admitted relaunch closes the wait into `pauses` with cause
/// `capacity`, ahead of the park the record ended on, and a lane never
/// refused carries neither.
#[test]
fn a_relaunch_held_for_the_cap_is_a_wait_from_its_first_refusal_to_its_admission() {
    let fleet = Fleet::new(1);
    let checkout = fleet.registered_checkout();
    fleet.init_fleet();
    let mut harness = Owned::sleep();
    let park =
        json!({"from": "2026-01-29T15:10:00Z", "to": "2026-01-29T15:20:00Z", "cause": "parked"});
    let mut held = record("KEN-2102", "stopped", None, &checkout);
    held["pauses"] = json!([park]);
    fleet.write_lanes(vec![
        record("KEN-2101", "running", Some(&harness), &checkout),
        held,
        record("KEN-2104", "stopped", None, &checkout),
    ]);
    let before = fleet.lane("KEN-2102");

    let from = epoch_now();
    let first = fleet.op(&launch("KEN-2102", &checkout));
    let to = epoch_now();
    assert_eq!(reply(&first)["refusal"]["key"], "cap-reached");
    let mut stamped = fleet.lane("KEN-2102");
    let at = stamped
        .as_object_mut()
        .unwrap()
        .remove("capacity_wait")
        .expect("the first refusal stamps the wait");
    let at = clock::epoch_secs(at["at"].as_str().unwrap()).unwrap();
    assert!((from..=to).contains(&at), "stamped at its refusal: {at}");
    assert_eq!(stamped, before, "the stamp is all a refusal writes");

    // The stamp stands in for a first refusal earlier than this one.
    let mut doc = fleet.fleet();
    doc["lanes"][1]["capacity_wait"] = json!({"at": "2026-01-29T15:30:00Z"});
    std::fs::write(
        fleet.fleet_path(),
        serde_json::to_string_pretty(&doc).unwrap(),
    )
    .unwrap();
    let second = fleet.op(&launch("KEN-2102", &checkout));
    assert_eq!(
        fleet.lane("KEN-2102")["capacity_wait"],
        json!({"at": "2026-01-29T15:30:00Z"}),
        "a later refusal leaves the first stamp"
    );
    let fresh = fleet.op(&launch("KEN-2103", &checkout));
    assert!(
        stderr(&fresh).starts_with(
            "orch-runtime: cap-reached occupancy=1 cap=1 lanes=1 setting=ORCH_OVERSEER_LANES"
        ),
        "{}",
        stderr(&fresh)
    );
    for out in [&first, &second] {
        assert_eq!(
            (&out.status, &out.stdout, &out.stderr),
            (&fresh.status, &fresh.stdout, &fresh.stderr),
            "a held relaunch prints a fresh launch's refusal"
        );
    }

    end(&mut harness);
    let out = fleet.op(&launch("KEN-2102", &checkout));
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
    let relaunched = fleet.lane("KEN-2102");
    assert_eq!(relaunched.get("capacity_wait"), None, "{relaunched}");
    assert_eq!(
        relaunched["pauses"],
        json!([
            {"from": "2026-01-29T15:30:00Z", "to": relaunched["session_since"], "cause": "capacity"},
            park,
        ])
    );

    let out = fleet.op(&launch("KEN-2104", &checkout));
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
    let never = fleet.lane("KEN-2104");
    assert_eq!(
        (never.get("pauses"), never.get("capacity_wait")),
        (None, None),
        "{never}"
    );
}

/// Through the executable: a bare close on a lane whose harness
/// runs refuses `lane-live` and signals nothing; with the tracker's terminal
/// verdict the close asks the mailbox for unanswered asks first and refuses
/// `ask-unanswered` while one stands, the harness still live; with none it
/// ends the harness exactly, stops the worktree's validation runs through
/// the runner and records the lane done with the verdict on its log row.
#[test]
fn a_close_needs_a_ground_asks_the_mailbox_and_then_ends_the_harness() {
    let mut fleet = Fleet::new(4);
    fleet.pending_pull_open();
    fleet.init_fleet();
    let harness = Owned::sleep();
    fleet.write_lanes(vec![record(
        "KEN-A",
        "running",
        Some(&harness),
        fleet.state_dir(),
    )]);
    let bare = json!({"op": "close-owned-resources", "item": "KEN-A"});
    let answer = reply(&fleet.op(&bare));
    assert_eq!(answer["refusal"]["key"], "lane-live");
    assert!(live(harness.pid()));
    assert_eq!(fleet.lane("KEN-A")["status"], "running");

    // The lane's ask, written by the mailbox into the lane's own mailbox.
    git_checkout(fleet.state_dir());
    let mail = |args: &[&str], text: &str| {
        let file = fleet.state_dir().join("mail.txt");
        std::fs::write(&file, text).unwrap();
        let out = program(lane_mail())
            .current_dir(fleet.state_dir())
            .args(args)
            .arg("--file")
            .arg(&file)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let asked = mail(&["ask", "--item", "KEN-A"], "which base");
    let ask = asked.trim().strip_prefix("id=").unwrap().to_owned();
    let answer = reply(&fleet.op(&terminal_close("KEN-A")));
    assert_eq!(answer["ok"], true, "{answer}");
    let report = &answer["result"]["effect"]["report"];
    assert_eq!(report["intent"]["outcome"], "failed");
    assert_eq!(report["intent"]["observation"]["cause"], "ask-unanswered");
    assert_eq!(report["intent"]["observation"]["ask"], json!(ask));
    assert!(live(harness.pid()), "an unanswered ask stops nothing");
    assert_eq!(fleet.lane("KEN-A")["status"], "running");
    mail(&["send", "--item", "KEN-A", "--re", &ask], "main");

    let (command, run_dir) = validation_run(fleet.state_dir());
    let archive_root = tempfile::tempdir().unwrap();
    let mut env = fleet.env.clone();
    env.push((
        "ORCH_ARCHIVE_ROOT".to_owned(),
        archive_root.path().display().to_string(),
    ));
    let fleet = Fleet { env, ..fleet };
    // The item's own files beside the fleet record: the close on the
    // tracker's verdict is the item's close-out too.
    // The item record is read as a record: the validation stop reads every
    // item of the state directory for a stage that admitted a run.
    let item_state = plant(fleet.state_dir(), "items/KEN-A/workflow-state-KEN-A.json");
    std::fs::write(&item_state, json!({"stages": []}).to_string()).unwrap();
    let status_file = plant(fleet.state_dir(), "lane-status-KEN-A.md");
    let answer = reply(&fleet.op(&terminal_close("KEN-A")));
    assert_eq!(answer["ok"], true, "{answer}");
    let report = &answer["result"]["effect"]["report"];
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(!live(harness.pid()), "the recorded harness ended");
    let lane = fleet.lane("KEN-A");
    assert_eq!(lane["status"], "done");
    assert!(
        std::fs::symlink_metadata(&item_state).is_err(),
        "the item's state left with the terminal close"
    );
    assert!(
        std::fs::symlink_metadata(&status_file).is_err(),
        "the lane status file left with the terminal close"
    );
    let archives = archive_root
        .path()
        .join(fleet.state_dir().file_name().unwrap())
        .join("oversee");
    assert!(
        std::fs::read_dir(&archives).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("close-KEN-A-")
        }),
        "the close-out's archive under {}",
        archives.display()
    );
    assert!(
        lane.get("pending_pr").is_none(),
        "a full close drops the PR identity"
    );
    assert!(
        run_stopped(&run_dir) && !live(command.pid()),
        "the worktree's validation run ended"
    );
    let log = fleet.fleet()["fleet_log"].as_array().unwrap().clone();
    let row = log.last().unwrap();
    assert_eq!(row["kind"], "close");
    assert_eq!(row["verdict"], "completed");
    assert_eq!(row["source"], "linear");
}

/// The shipped mailbox reader under a cleared environment rooted at `root`,
/// a git checkout of its own, so an ask a row plants is the reader's own
/// write.
fn shipped_mail(root: &Path) -> PathBuf {
    let path = root.join("shipped-lane-mail");
    let actual = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../mailbox/scripts/lane-mail")
        .canonicalize()
        .unwrap();
    write_executable(
        &path,
        format!(
            "#!/bin/sh\nexec env -i HOME='{}' PATH='{}' LANG=C.UTF-8 TMPDIR='{}' GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_CEILING_DIRECTORIES='{}' '{}' \"$@\"\n",
            root.join("home").display(),
            tool_path(&[]),
            std::env::temp_dir().display(),
            ceilings(root.parent().unwrap()).to_string_lossy(),
            actual.display()
        ),
    );
    for args in [
        vec!["init", "--quiet"],
        vec!["config", "gc.auto", "0"],
        vec!["config", "maintenance.auto", "false"],
    ] {
        let out = program("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
    }
    path
}

/// Through the executable and the shipped mailbox: an ask the lane's own
/// mailbox holds, written by that mailbox, refuses the interrupting close
/// `ask-unanswered` naming the id the mailbox lists, the harness live and
/// the lane running.
#[test]
fn a_close_reads_the_lanes_open_ask_through_the_shipped_mailbox() {
    let fleet = Fleet::new(4);
    fleet.init_fleet();
    let root = fleet.state_dir().canonicalize().unwrap();
    let mail = shipped_mail(&root);
    let question = root.join("question.txt");
    std::fs::write(&question, "Which base?").unwrap();
    let asked = program(&mail)
        .current_dir(&root)
        .args(["ask", "--item", "KEN-A", "--file"])
        .arg(&question)
        .output()
        .unwrap();
    assert!(asked.status.success(), "{}", stderr(&asked));
    let listed = program(&mail)
        .current_dir(&root)
        .args(["pending", "--item", "KEN-A", "--root"])
        .arg(&root)
        .output()
        .unwrap();
    assert!(listed.status.success(), "{}", stderr(&listed));
    let rows: Vec<Value> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let ask = rows
        .iter()
        .find(|r| r["kind"] == "ask")
        .and_then(|r| r["id"].as_str())
        .unwrap_or_else(|| panic!("the mailbox lists no ask: {rows:?}"))
        .to_owned();
    let harness = Owned::sleep();
    fleet.write_lanes(vec![record("KEN-A", "running", Some(&harness), &root)]);
    let asking = Fleet {
        env: vec![("LANE_MAIL_CLI".to_owned(), mail.display().to_string())],
        ..fleet
    };
    let close = json!({
        "op": "close-owned-resources",
        "item": "KEN-A",
        "no_landing": {"reason": "model-switch", "source": "model-recovery", "interrupt": true},
    });
    let answer = reply(&asking.op(&close));
    assert_eq!(answer["ok"], true, "{answer}");
    let report = &answer["result"]["effect"]["report"];
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(report["intent"]["observation"]["cause"], "ask-unanswered");
    assert_eq!(report["intent"]["observation"]["ask"], json!(ask));
    assert!(live(harness.pid()), "an unanswered ask stops nothing");
    assert_eq!(asking.lane("KEN-A")["status"], "running");
}

/// Through the executable: each is refused `permission-unrepresentable`
/// naming the harness and the word, and nothing is written.
#[test]
fn a_permission_word_the_launch_line_cannot_carry_is_refused_before_any_record() {
    let fleet = Fleet::new(4);
    fleet.init_fleet();
    let before = fleet.fleet();
    for word in ["--permission-mode unknown", "--permission-mode"] {
        let mut request = launch("KEN-2101", fleet.state_dir());
        request["permission"] = json!(word);
        let answer = reply(&fleet.op(&request));
        assert_eq!(
            answer["refusal"]["key"], "permission-unrepresentable",
            "{word}: {answer}"
        );
        let fields = refusal_fields(&answer);
        assert_eq!(
            (fields["harness"].as_str(), fields["permission"].as_str()),
            ("claude", word)
        );
        assert_eq!(fleet.fleet(), before, "{word}: a refusal writes nothing");
    }
    // A launch setting outside its form is refused by key and value before
    // any record: the bounds, posture and programs the launch's effect
    // reads, and the cap its admission judges; so is a lane close's grace
    // before the close reads anything; `state path` answers under each.
    for (key, value, request) in [
        ("AGENT_RUNTIME_TMUX_VERIFY_SECS", "0", "launch"),
        ("ORCH_LANE_CLOSE_SECS", "x", "launch"),
        ("AGENT_RUNTIME_LAUNCH_PERMISSION", "yes", "launch"),
        ("AGENT_RUNTIME_HARNESS_BINARIES", "claude", "launch"),
        ("ORCH_OVERSEER_LANES", "03", "launch"),
        ("ORCH_OVERSEER_CLOUD_LANES", "0", "cloud"),
        ("ORCH_LANE_CLOSE_SECS", "0", "close"),
    ] {
        let mut fleet = Fleet::new(4);
        fleet.init_fleet();
        fleet.env.push((key.into(), value.into()));
        let before = fleet.fleet();
        let request = match request {
            "close" => json!({"op": "close-lane", "item": "KEN-2101"}),
            kind => {
                let mut request = launch("KEN-2101", fleet.state_dir());
                if kind == "cloud" {
                    request["host"] = json!("claude-cloud");
                    request["account"] = json!(fleet.state_dir().display().to_string());
                    request["model"] = json!("opus");
                    request["effort"] = json!("high");
                }
                request
            }
        };
        let answer = reply(&fleet.op(&request));
        assert_eq!(
            answer["refusal"]["key"], "setting-invalid",
            "{key}: {answer}"
        );
        assert_eq!(
            answer["refusal"]["fields"],
            json!([["key", key], ["value", value]]),
            "{key}"
        );
        assert_eq!(fleet.fleet(), before, "{key}: a refusal writes nothing");
        let control = fleet.run(&["state", "path", "--fleet"]);
        assert!(control.status.success(), "{key}: {}", stderr(&control));
    }
}

/// Through the executable: a validation step is the validation start's own
/// in-process request, so one sent to `op` is refused `request-invalid`
/// before any record is read or written.
#[test]
fn a_validate_step_sent_over_the_wire_is_refused_as_an_invalid_request() {
    let fleet = Fleet::new(4);
    let step = json!({"op": "validate", "step": "stop", "round_id": "r1", "run_dir": "/w/run"});
    let out = fleet.run(&["op", "--item", "KEN-1", "--request-json", &step.to_string()]);
    assert_ne!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        reply(&out)["refusal"]["key"],
        "request-invalid",
        "{}",
        stderr(&out)
    );
    assert_eq!(
        std::fs::read_dir(fleet.state_dir()).unwrap().count(),
        0,
        "nothing written"
    );
}

/// Through the executable: a launch whose repository is no `owner/name`
/// GitHub issues is refused `repo-invalid` naming it, and nothing is
/// written; one GitHub issues, in any case, is admitted.
#[test]
fn a_launch_naming_a_repository_github_never_issues_is_refused_before_any_record() {
    let fleet = Fleet::new(4);
    fleet.init_fleet();
    let before = fleet.fleet();
    for repo in ["o/..", "own_er/r", "o/r/x", "o"] {
        let mut request = launch("KEN-2101", fleet.state_dir());
        request["repo"] = json!(repo);
        let answer = reply(&fleet.op(&request));
        assert_eq!(answer["refusal"]["key"], "repo-invalid", "{repo}: {answer}");
        assert_eq!(refusal_fields(&answer)["repo"], repo, "{repo}");
        assert_eq!(fleet.fleet(), before, "{repo}: a refusal writes nothing");
    }
    let mut request = launch("KEN-2101", fleet.state_dir());
    request["repo"] = json!("O/r.x_y-z");
    let answer = reply(&fleet.op(&request));
    assert_ne!(answer["refusal"]["key"], "repo-invalid", "{answer}");
    assert_eq!(fleet.lane("KEN-2101")["repo"], "O/r.x_y-z", "{answer}");
}

/// orch starts, records and watches lanes and controllers on the four
/// harnesses alone. Through the executable, every verb that takes a
/// caller's harness word refuses OpenCode's `harness-unknown` naming it and
/// the four, and writes nothing: a lane's and a controller's launch, a
/// succession, a controller record's heal, the account verbs and the marks;
/// a preference entry naming it is refused naming the entry, the harness
/// and the four.
#[test]
fn every_verb_taking_a_harness_refuses_one_outside_the_four_by_its_name_and_writes_nothing() {
    let fleet = Fleet::new(4);
    fleet.init_fleet();
    let mut doc = fleet.fleet();
    doc["controller"] = json!({"server": "11", "pane": "%1", "server_start": null});
    std::fs::write(fleet.fleet_path(), doc.to_string()).unwrap();
    let before = fleet.fleet();
    let mut launch_lane = launch("KEN-2101", fleet.state_dir());
    launch_lane["harness"] = json!("opencode");
    let opencode = json!({"harness": "opencode"});
    let requests = [
        ("launch-lane", launch_lane),
        (
            "start-controller",
            json!({"op": "start-controller", "controller": opencode}),
        ),
        (
            "request-transfer",
            json!({"op": "request-transfer", "cause": "dead", "expected": {}, "successor": opencode}),
        ),
    ];
    let mut cases: Vec<(&str, Vec<String>)> = requests
        .iter()
        .map(|(name, request)| {
            let path = fleet.state_dir().join(format!("{name}.json"));
            std::fs::write(&path, request.to_string()).unwrap();
            let args =
                ["op", "--fleet", "--request", &path.display().to_string()].map(str::to_owned);
            (*name, args.to_vec())
        })
        .collect();
    let verbs: [(&str, &[&str]); 5] = [
        (
            "state heal",
            &[
                "state",
                "heal",
                "--fleet",
                "--server",
                "11",
                "--pane",
                "%1",
                "--start",
                "5",
                "--harness",
                "opencode",
                "--session",
                "s1",
            ],
        ),
        (
            "lane pick",
            &[
                "lane",
                "pick",
                "--fleet",
                "--harness",
                "opencode",
                "--native-model",
                "m",
            ],
        ),
        (
            "lane walk source",
            &["lane", "walk", "--fleet", "--source-harness", "opencode"],
        ),
        (
            "lane walk caller",
            &["lane", "walk", "--fleet", "--caller-harness", "opencode"],
        ),
        ("marks", &["marks", "--fleet", "--harness", "opencode"]),
    ];
    cases.extend(
        verbs
            .iter()
            .map(|(name, args)| (*name, args.iter().map(|a| (*a).to_owned()).collect())),
    );
    for (name, args) in &cases {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = fleet.run(&args);
        assert_eq!(out.status.code(), Some(1), "{name}: {}", stderr(&out));
        let answer = reply(&out);
        assert_eq!(
            answer["refusal"]["key"], "harness-unknown",
            "{name}: {answer}"
        );
        assert_eq!(
            answer["refusal"]["fields"],
            json!([
                ["harness", "opencode"],
                ["supported", "claude,codex,copilot,pi"]
            ]),
            "{name}"
        );
        assert_eq!(fleet.fleet(), before, "{name}: a refusal writes nothing");
    }
    let mut preferring = Fleet::new(4);
    preferring.init_fleet();
    preferring
        .env
        .push(("ORCH_LANE_PREFERENCE".into(), "opencode:m:high".into()));
    let answer = reply(&preferring.run(&["lane", "walk", "--fleet"]));
    assert_eq!(answer["refusal"]["key"], "preference-invalid", "{answer}");
    assert_eq!(
        answer["refusal"]["fields"],
        json!([
            ["entry", "opencode:m:high"],
            ["harness", "opencode"],
            ["supported", "claude,codex,copilot,pi"]
        ])
    );
}

/// A launch on a named account that names no model runs the harness's
/// default model, which spends an account window the judge never read.
/// Through the real `launch-lane`: a launch naming an account and no model,
/// or an empty one, on each harness, and a relaunch over a stopped record
/// alike, is refused `launch-model-missing` naming the harness, the account
/// and the line's model spellings, before any record; a launch naming no
/// account is not judged here.
#[test]
fn a_launch_on_an_account_naming_no_model_is_refused_before_any_record() {
    let fleet = Fleet::new(4);
    fleet.init_fleet();
    let account = fleet.state_dir().display().to_string();
    let rows: [(&str, Option<&str>, &str); 5] = [
        ("claude", None, "--model"),
        ("claude", Some(""), "--model"),
        ("codex", None, "-m,--model"),
        ("copilot", None, "--model"),
        ("pi", None, "--model"),
    ];
    for relaunch in [false, true] {
        if relaunch {
            fleet.write_lanes(vec![record("KEN-2108", "stopped", None, fleet.state_dir())]);
        }
        let before = fleet.fleet();
        for (harness, model, spellings) in rows {
            let mut request = launch("KEN-2108", fleet.state_dir());
            request["harness"] = json!(harness);
            request["account"] = json!(account);
            request["effort"] = json!("high");
            match model {
                Some(model) => request["model"] = json!(model),
                None => {
                    request.as_object_mut().unwrap().remove("model");
                }
            }
            let answer = reply(&fleet.op(&request));
            assert_eq!(
                answer["refusal"]["key"], "launch-model-missing",
                "{harness} {model:?} relaunch={relaunch}: {answer}"
            );
            let fields = refusal_fields(&answer);
            assert_eq!(
                (
                    fields["harness"].as_str(),
                    fields["lane"].as_str(),
                    fields["spellings"].as_str()
                ),
                (harness, account.as_str(), spellings),
                "{harness}"
            );
            assert_eq!(fleet.fleet(), before, "{harness}: a refusal writes nothing");
        }
    }
    let mut unnamed = launch("KEN-2109", fleet.state_dir());
    unnamed["harness"] = json!("codex");
    unnamed.as_object_mut().unwrap().remove("model");
    let answer = reply(&fleet.op(&unnamed));
    assert_ne!(
        answer["refusal"]["key"], "launch-model-missing",
        "a launch naming no account is not judged: {answer}"
    );
}

/// Through the real `launch-lane`: a launch naming an account and a model
/// but no effort is refused `launch-effort-missing` with the line's effort
/// spellings, before any record; a Pi model carrying its level
/// (`provider/id:level`) names the effort.
#[test]
fn a_launch_on_an_account_naming_no_effort_is_refused_before_any_record() {
    let fleet = Fleet::new(4);
    fleet.init_fleet();
    let account = fleet.state_dir().display().to_string();
    let before = fleet.fleet();
    for (harness, model, spellings) in [
        ("claude", "claude-fable-5-1", "--effort"),
        ("codex", "gpt-6.1-sol", "model_reasoning_effort="),
        ("copilot", "claude-opus-5.5", "--reasoning-effort"),
        ("pi", "github-copilot/claude-opus-5.5", "--thinking"),
    ] {
        let mut request = launch("KEN-2105", fleet.state_dir());
        request["harness"] = json!(harness);
        request["account"] = json!(account);
        request["model"] = json!(model);
        let answer = reply(&fleet.op(&request));
        assert_eq!(
            answer["refusal"]["key"], "launch-effort-missing",
            "{harness}: {answer}"
        );
        let fields = refusal_fields(&answer);
        assert_eq!(
            (
                fields["harness"].as_str(),
                fields["lane"].as_str(),
                fields["spellings"].as_str()
            ),
            (harness, account.as_str(), spellings)
        );
        assert_eq!(fleet.fleet(), before, "{harness}: a refusal writes nothing");
    }
    let mut leveled = launch("KEN-2105", fleet.state_dir());
    leveled["harness"] = json!("pi");
    leveled["account"] = json!(account);
    leveled["model"] = json!("github-copilot/claude-opus-5.5:high");
    let answer = reply(&fleet.op(&leveled));
    assert_ne!(
        answer["refusal"]["key"], "launch-effort-missing",
        "the level on Pi's model word names the effort: {answer}"
    );
}

/// `request` with its class and reason as `stated` names them, a member
/// left out where it names none.
fn stating(mut request: Value, (class, reason): (Option<&str>, Option<&str>)) -> Value {
    let members = request.as_object_mut().unwrap();
    for (key, value) in [("class", class), ("class_reason", reason)] {
        match value {
            Some(value) => members.insert(key.to_owned(), json!(value)),
            None => members.remove(key),
        };
    }
    request
}

/// Every launch states the class its assignment runs at and why. Through
/// the real `launch-lane` on a private server with the stub harness: a
/// first launch naming no class, no reason, one without the other, an
/// empty reason, a word that is no class word or a Claude family name, and
/// a relaunch naming neither over a record that names none, are each
/// refused `launch-class-missing` naming the item and the harness, before
/// any intent; a class word in any case is admitted and recorded as the
/// record spells it.
#[test]
fn a_launch_naming_no_class_or_reason_is_refused_before_any_intent() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let refused = |request: &Value, case: &str| {
        let before = runner.fleet();
        let answer = reply(&runner.op_fleet(request));
        assert_eq!(
            answer["refusal"]["key"], "launch-class-missing",
            "{case}: {answer}"
        );
        let fields = refusal_fields(&answer);
        assert_eq!(
            (fields["item"].as_str(), fields["harness"].as_str()),
            (request["item"].as_str().unwrap(), "claude"),
            "{case}"
        );
        assert_eq!(runner.fleet(), before, "{case}: a refusal writes nothing");
    };
    let rows: [(Option<&str>, Option<&str>); 7] = [
        (None, None),
        (Some(CLASS), None),
        (None, Some(CLASS_REASON)),
        (Some(CLASS), Some("")),
        (Some(CLASS), Some("  ")),
        (Some("medium"), Some(CLASS_REASON)),
        (Some("opus"), Some(CLASS_REASON)),
    ];
    for stated in rows {
        refused(
            &stating(launch_request("KEN-2103", &work), stated),
            &format!("{stated:?}"),
        );
    }
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([record("KEN-2110", "stopped", None, &work)]);
    runner.write_fleet(&fleet);
    refused(
        &stating(launch_request("KEN-2110", &work), (None, None)),
        "a relaunch over a record naming none",
    );
    let admitted = effect_report(&runner.op_fleet(&stating(
        launch_request("KEN-2103", &work),
        (Some("Light"), Some("a one-file rename")),
    )));
    assert_eq!(admitted["intent"]["outcome"], "confirmed", "{admitted}");
    assert_eq!(
        (
            &admitted["lane"]["class"],
            &admitted["lane"]["class_reason"]
        ),
        (&json!("light"), &json!("a one-file rename"))
    );
}

/// An assignment keeps its class and reason through a relaunch. Through
/// the real `launch-lane` and close over the stub harness: a relaunch
/// naming neither runs at the record's class and reason, one naming a
/// class without its reason is refused `launch-class-missing`, and one
/// naming a pair replaces the record's when it confirms.
#[test]
fn a_relaunch_keeps_its_class_and_reason_and_a_named_pair_replaces_them() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let pair = |lane: &Value| (lane["class"].clone(), lane["class_reason"].clone());
    let light = (json!("light"), json!("a one-file rename"));
    let first = effect_report(&runner.op_fleet(&stating(
        launch_request("KEN-2111", &work),
        (Some("light"), Some("a one-file rename")),
    )));
    assert_eq!(first["intent"]["outcome"], "confirmed", "{first}");
    assert_eq!(pair(&first["lane"]), light);
    effect_report(&runner.op_fleet(&terminal_close("KEN-2111")));
    let kept =
        effect_report(&runner.op_fleet(&stating(launch_request("KEN-2111", &work), (None, None))));
    assert_eq!(kept["intent"]["outcome"], "confirmed", "{kept}");
    assert_eq!(
        pair(&kept["lane"]),
        light,
        "the relaunch runs at the record's"
    );
    effect_report(&runner.op_fleet(&terminal_close("KEN-2111")));
    let before = runner.fleet();
    let answer = reply(&runner.op_fleet(&stating(
        launch_request("KEN-2111", &work),
        (Some(CLASS), None),
    )));
    assert_eq!(answer["refusal"]["key"], "launch-class-missing", "{answer}");
    assert_eq!(runner.fleet(), before, "a refusal writes nothing");
    let replaced = effect_report(&runner.op_fleet(&launch_request("KEN-2111", &work)));
    assert_eq!(replaced["intent"]["outcome"], "confirmed", "{replaced}");
    assert_eq!(pair(&replaced["lane"]), (json!(CLASS), json!(CLASS_REASON)));
}

/// A launch naming no model runs the harness's default, which shows no
/// class. Through the real `launch-lane` on a private server, every harness
/// the stub: a launch naming no account and no model, or an empty one, on
/// each harness, and a relaunch naming neither model nor class over a
/// record whose class is `light`, are refused `class-unverified` naming the
/// class and the harness, before any intent; one naming an account and no
/// model keeps its `launch-model-missing`; a Claude launch naming the
/// class's alias is admitted.
#[test]
fn a_launch_whose_model_shows_no_class_is_refused_class_unverified() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    let stub = runner.stub.display().to_string();
    runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!("claude={stub},codex={stub},copilot={stub},pi={stub}"),
    ));
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let accountless = |item: &str, harness: &str, model: Option<&str>| {
        let mut request = launch_request(item, &work);
        let members = request.as_object_mut().unwrap();
        members.remove("account");
        members.remove("effort");
        members.insert("harness".to_owned(), json!(harness));
        match model {
            Some(model) => members.insert("model".to_owned(), json!(model)),
            None => members.remove("model"),
        };
        request
    };
    let refused = |request: &Value, key: &str, class: &str| {
        let before = runner.fleet();
        let answer = reply(&runner.op_fleet(request));
        assert_eq!(answer["refusal"]["key"], key, "{request}: {answer}");
        if key == "class-unverified" {
            let fields = refusal_fields(&answer);
            assert_eq!(
                (fields["class"].as_str(), fields["harness"].as_str()),
                (class, request["harness"].as_str().unwrap()),
                "{request}"
            );
        }
        assert_eq!(
            runner.fleet(),
            before,
            "{request}: a refusal writes nothing"
        );
    };
    for harness in ["claude", "codex", "copilot", "pi"] {
        refused(
            &accountless("KEN-2112", harness, None),
            "class-unverified",
            CLASS,
        );
        refused(
            &accountless("KEN-2112", harness, Some("")),
            "class-unverified",
            CLASS,
        );
    }
    let mut on_account = launch_request("KEN-2112", &work);
    on_account.as_object_mut().unwrap().remove("model");
    refused(&on_account, "launch-model-missing", CLASS);
    let mut fleet = runner.fleet();
    let mut record = record("KEN-2110", "stopped", None, &work);
    record["class"] = json!("light");
    record["class_reason"] = json!("a one-file rename");
    fleet["lanes"] = json!([record]);
    runner.write_fleet(&fleet);
    refused(
        &stating(accountless("KEN-2110", "claude", None), (None, None)),
        "class-unverified",
        "light",
    );
    let admitted =
        effect_report(&runner.op_fleet(&accountless("KEN-2112", "claude", Some("opus"))));
    assert_eq!(admitted["intent"]["outcome"], "confirmed", "{admitted}");
}

/// A close that retires `item`'s attempt with no landing for `reason`,
/// interrupting its harness, a judged park where `park` is set.
fn retire(item: &str, reason: &str, park: bool) -> Value {
    let mut request = json!({
        "op": "close-owned-resources",
        "item": item,
        "no_landing": {"reason": reason, "source": "overseer", "interrupt": true},
    });
    if park {
        request["no_landing"]["park"] = json!({"pr": 12, "head": "h12"});
    }
    request
}

/// An attempt below `standard` retired with no landing for its outcome is
/// the item's miss. Through the real `launch-lane` and the real close over
/// the stub harness: a `light` or `fast` attempt the close retires for the
/// overseer's own reason, `keep-sandbox` among them, records
/// `class_missed` with the class, the reason and the close's time; one
/// retired for a model switch, a usage wall or a park, and a `standard`
/// attempt for any reason, records none.
#[test]
fn a_no_landing_close_below_standard_records_its_miss_unless_the_cause_is_outside_the_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let rows: [(&str, &str, &str, bool, bool); 6] = [
        ("KEN-2113", "light", "wrong-approach", false, true),
        ("KEN-2114", "fast", "keep-sandbox", false, true),
        ("KEN-2115", "light", "model-switch", false, false),
        ("KEN-2116", "light", "usage-limit", false, false),
        ("KEN-2117", "light", "wrong-approach", true, false),
        ("KEN-2118", "standard", "wrong-approach", false, false),
    ];
    for (item, class, reason, park, missed) in rows {
        let launched = effect_report(&runner.op_fleet(&stating(
            launch_request(item, &work),
            (Some(class), Some("a one-file rename")),
        )));
        assert_eq!(
            launched["intent"]["outcome"], "confirmed",
            "{item}: {launched}"
        );
        let closed = effect_report(&runner.op_fleet(&retire(item, reason, park)));
        assert_eq!(closed["intent"]["outcome"], "confirmed", "{item}: {closed}");
        let lane = &closed["lane"];
        assert_eq!(lane["status"], "stopped", "{item}");
        if missed {
            assert_eq!(
                (
                    &lane["class_missed"]["class"],
                    &lane["class_missed"]["cause"]
                ),
                (&json!(class), &json!(reason)),
                "{item}: {lane}"
            );
            assert_eq!(
                lane["class_missed"]["at"], closed["intent"]["completed_at"],
                "{item}"
            );
        } else {
            assert_eq!(lane.get("class_missed"), None, "{item}: {lane}");
        }
    }
}

/// After its miss an item runs at `standard` or above. Through the real
/// `launch-lane` over the stub harness: a relaunch below `standard`, the
/// record's class kept or `fast` named, is refused `launch-class-missed`
/// naming the item, the missed class and its cause, before any intent; one
/// at `standard` is admitted and its confirmation clears the miss, after
/// which a launch at `light` runs again.
#[test]
fn a_launch_below_standard_after_its_miss_is_refused_until_one_at_standard_confirms() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let light = (Some("light"), Some("a one-file rename"));
    let launched =
        effect_report(&runner.op_fleet(&stating(launch_request("KEN-2119", &work), light)));
    assert_eq!(launched["intent"]["outcome"], "confirmed", "{launched}");
    effect_report(&runner.op_fleet(&retire("KEN-2119", "wrong-approach", false)));
    for stated in [(None, None), (Some("fast"), Some("a typo"))] {
        let before = runner.fleet();
        let answer = reply(&runner.op_fleet(&stating(launch_request("KEN-2119", &work), stated)));
        assert_eq!(
            answer["refusal"]["key"], "launch-class-missed",
            "{stated:?}: {answer}"
        );
        let fields = refusal_fields(&answer);
        assert_eq!(
            (
                fields["item"].as_str(),
                fields["class"].as_str(),
                fields["cause"].as_str()
            ),
            ("KEN-2119", "light", "wrong-approach"),
            "{stated:?}"
        );
        assert_eq!(
            runner.fleet(),
            before,
            "{stated:?}: a refusal writes nothing"
        );
    }
    let standard = effect_report(&runner.op_fleet(&launch_request("KEN-2119", &work)));
    assert_eq!(standard["intent"]["outcome"], "confirmed", "{standard}");
    assert_eq!(standard["lane"]["class"], json!(CLASS));
    assert_eq!(standard["lane"].get("class_missed"), None, "{standard}");
    effect_report(&runner.op_fleet(&terminal_close("KEN-2119")));
    let again = effect_report(&runner.op_fleet(&stating(launch_request("KEN-2119", &work), light)));
    assert_eq!(again["intent"]["outcome"], "confirmed", "{again}");
}

/// Through the executable: a `no-landing` disposition on a lane
/// whose recorded harness is gone retires the attempt and keeps the item's
/// work: the lane reads stopped with its pending return, parked record,
/// launch, recovery route and counter, the log row carries the disposition,
/// the worktree's unfinished validation run goes on unstopped for the
/// session that takes the item over, and the retired
/// attempt charges nothing.
#[test]
fn a_no_landing_disposition_retires_the_attempt_and_keeps_the_work() {
    let fleet = Fleet::new(1);
    fleet.init_fleet();
    let mut harness = Owned::sleep();
    let mut lane = record("KEN-2101", "running", Some(&harness), fleet.state_dir());
    lane["parked"] = json!({"head": "abc", "repo": "o/r", "at": "2026-10-24T20:00:00Z"});
    fleet.write_lanes(vec![lane]);
    end(&mut harness);
    let (command, run_dir) = validation_run(fleet.state_dir());
    let before = fleet.lane("KEN-2101");
    let disposition = json!({
        "op": "close-owned-resources",
        "item": "KEN-2101",
        "no_landing": {"reason": "diagnosis-complete", "source": "overseer"},
    });
    let answer = reply(&fleet.op(&disposition));
    assert_eq!(answer["ok"], true, "{answer}");
    let report = &answer["result"]["effect"]["report"];
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["intent"]["close"]["ground"], "no-landing");
    assert!(
        live(command.pid()) && !run_stopped(&run_dir),
        "the worktree's validation run goes on"
    );
    let mut kept = before.clone();
    kept["status"] = json!("stopped");
    assert_eq!(
        fleet.lane("KEN-2101"),
        kept,
        "everything but the status stands"
    );
    let log = fleet.fleet()["fleet_log"].as_array().unwrap().clone();
    let row = log.last().unwrap();
    assert_eq!(row["disposition"], "no-landing");
    assert_eq!(row["reason"], "diagnosis-complete");
    // The retired attempt holds no slot: the next lane is admitted at a cap
    // of one.
    let answer = reply(&fleet.op(&launch("KEN-2102", fleet.state_dir())));
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(
        answer["result"]["persisted"]["report"]["admission"]["occupancy"],
        0
    );
}

/// A recorded identity live under another
/// start is a reused pid. With a recorded pane on a server the host does not
/// answer for (the server process lives, its socket does not), the close is
/// `unconfirmed` on every reading, counts none, and the lane stands with its
/// handle; with no pane recorded at all, the second independent reading
/// confirms and the lane is done.
#[test]
fn a_recorded_pane_the_host_does_not_answer_for_never_confirms_a_stale_close() {
    let mut fleet = Fleet::new(4);
    fleet.pending_pull_open();
    fleet.init_fleet();
    // The reused pid: a live child under a start the record does not carry.
    let reused = Owned::sleep();
    // The "server": a live process whose pid the record names as the tmux
    // server and no socket answers for, so the pane is unobservable.
    let server = Owned::sleep();
    let with_pane = |pane: Value, server_pid: Value| {
        let mut rec = record("KEN-S", "running", None, fleet.state_dir());
        rec["launch"] = json!({
            "pane": pane,
            "server": server_pid,
            "pid": reused.pid(),
            "start": "ticks:0",
        });
        rec
    };
    fleet.write_lanes(vec![with_pane(json!("%7"), json!(server.pid()))]);
    for reading in 1..=2 {
        let answer = reply(&fleet.op(&terminal_close("KEN-S")));
        assert_eq!(answer["ok"], true, "{answer}");
        let report = &answer["result"]["effect"]["report"];
        assert_eq!(
            report["intent"]["outcome"], "unconfirmed",
            "reading {reading}: {report}"
        );
        let observation = &report["intent"]["observation"];
        assert_eq!(observation["identity"], "stale", "reading {reading}");
        assert_eq!(observation["observed"], "unobservable", "reading {reading}");
        assert_eq!(
            observation["cause"], "server-unreachable",
            "reading {reading}"
        );
        assert!(
            observation.get("readings").is_none(),
            "reading {reading}: an unreadable recorded pane counts no reading: {observation}"
        );
        assert_eq!(fleet.lane("KEN-S")["status"], "running");
        assert!(live(reused.pid()), "the reused pid is never signalled");
    }
    // The same identity with no pane recorded: the second
    // reading confirms.
    fleet.write_lanes(vec![with_pane(Value::Null, Value::Null)]);
    let first = reply(&fleet.op(&terminal_close("KEN-S")));
    let report = &first["result"]["effect"]["report"];
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    assert_eq!(report["intent"]["observation"]["observed"], "unrecorded");
    assert_eq!(report["intent"]["observation"]["readings"], 1);
    let second = reply(&fleet.op(&terminal_close("KEN-S")));
    let report = &second["result"]["effect"]["report"];
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["intent"]["observation"]["readings"], 2);
    assert_eq!(fleet.lane("KEN-S")["status"], "done");
    assert!(live(reused.pid()), "the reused pid is never signalled");
}

#[test]
fn a_worker_that_exits_at_start_leaves_bounded_output_and_no_window() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.stub = dir.path().join("claude");
    std::fs::write(
        &runner.stub,
        r#"#!/bin/bash
if [ "${1:-}" = --version ]; then
    printf '%s\n' '2.1.234 (Claude Code)'
    exit 0
fi
for row in {1..12}; do
    printf '\033[31m%0160d\033[0m\n' "$row"
done
printf '\033[31mfixture worker could not write\033[0m\n'
exit 1
"#,
    )
    .unwrap();
    std::fs::set_permissions(&runner.stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    runner.init_fleet();
    let before = server.panes();
    let out = runner.op_fleet(&launch_request("KEN-1", runner.state_dir()));
    let report = effect_report(&out);
    let intent = &report["intent"];
    assert_eq!(intent["outcome"], "failed", "{report}");
    let output = &intent["observation"]["startup_output"];
    let lines = output.as_array().expect("the failed start's output");
    assert!(lines.len() <= 6, "{lines:?}");
    let lines: Vec<&str> = lines.iter().map(|line| line.as_str().unwrap()).collect();
    assert_eq!(
        lines.iter().map(|line| line.chars().count()).sum::<usize>(),
        512
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("fixture worker could not write"))
    );
    assert!(
        !lines
            .iter()
            .flat_map(|line| line.chars())
            .any(char::is_control)
    );
    assert_eq!(
        runner.fleet()["intents"][0]["observation"]["startup_output"],
        *output
    );
    assert_eq!(server.panes(), before, "the failed worker's window is gone");
}

fn exit_retention(server: &Server, pane: &str) -> String {
    let result = tmux(
        &server.socket,
        &["display-message", "-pt", pane, "#{remain-on-exit}"],
    );
    assert!(result.status.success(), "{}", stderr(&result));
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

#[test]
fn a_live_worker_releases_retention_for_each_start_verdict() {
    for (stub, verdict, tmux_refusal, kept) in [
        ("stub-confirm", "confirmed", "", "off"),
        ("stub-unconfirmed", "unconfirmed", "", "off"),
        ("stub-confirm", "confirmed", "on", "off"),
        ("stub-unconfirmed", "unconfirmed", "on", "off"),
        ("stub-confirm", "confirmed", "-pu", "on"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner::new(&server, stub);
        if verdict == "unconfirmed" {
            runner.verify = Some(1);
        }
        if !tmux_refusal.is_empty() {
            runner.tools = Some(fixtures().join("tmux-fail"));
            runner.env = vec![
                ("TMUX_REAL".to_owned(), which_tmux()),
                ("TMUX_FAIL_VERB".to_owned(), tmux_refusal.to_owned()),
            ];
        }
        runner.init_fleet();
        let out = runner.op_fleet(&launch_request("KEN-1", runner.state_dir()));
        let report = effect_report(&out);
        assert_eq!(report["intent"]["outcome"], verdict, "{report}");
        assert_eq!(
            report["intent"]["observation"]["retention_reset"].as_str(),
            (kept == "on").then_some("tmux-refused"),
        );
        assert_eq!(
            report["intent"]["observation"]["retention_set"].as_str(),
            (tmux_refusal == "on").then_some("tmux-refused"),
        );
        let pane = report["intent"]["observation"]["pane"].as_str().unwrap();
        assert!(server.panes().iter().any(|id| id == pane));
        assert_eq!(exit_retention(&server, pane), kept);
        if verdict == "unconfirmed" && tmux_refusal == "on" {
            let sent = tmux(&server.socket, &["send-keys", "-t", pane, "C-d"]);
            assert!(sent.status.success(), "{}", stderr(&sent));
            let deadline = Instant::now() + Duration::from_secs(10);
            while server.panes().iter().any(|id| id == pane) {
                assert!(Instant::now() < deadline, "the worker did not exit");
                std::thread::sleep(Duration::from_millis(20));
            }
            let reconciled = runner.reconcile_one();
            assert_eq!(reconciled["intent"]["outcome"], "failed", "{reconciled}");
            assert_eq!(
                reconciled["intent"]["observation"]["retention_set"],
                "tmux-refused",
            );
        }
    }
}

#[test]
fn a_failed_capture_leaves_its_cause_and_closes_the_dead_pane() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-fail");
    runner.tools = Some(fixtures().join("tmux-fail"));
    runner.env = vec![
        ("TMUX_REAL".to_owned(), which_tmux()),
        ("TMUX_FAIL_VERB".to_owned(), "capture-pane".to_owned()),
    ];
    runner.init_fleet();
    let before = server.panes();
    let report = effect_report(&runner.op_fleet(&launch_request("KEN-1", runner.state_dir())));
    let intent = &report["intent"];
    assert_eq!(intent["outcome"], "failed", "{report}");
    assert_eq!(
        intent["observation"]["startup_output_unread"],
        "tmux-refused"
    );
    assert!(intent["observation"].get("startup_output").is_none());
    assert_eq!(server.panes(), before);
}

#[test]
fn a_refused_close_keeps_the_failed_workers_output_for_reconcile() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-fail");
    runner.tools = Some(fixtures().join("tmux-fail"));
    runner.env = vec![
        ("TMUX_REAL".to_owned(), which_tmux()),
        ("TMUX_FAIL_VERB".to_owned(), "kill-pane".to_owned()),
    ];
    runner.init_fleet();
    let before = server.panes();
    let report = effect_report(&runner.op_fleet(&launch_request("KEN-1", runner.state_dir())));
    let intent = &report["intent"];
    assert_eq!(intent["outcome"], "unconfirmed", "{report}");
    assert_eq!(
        intent["observation"]["cause"],
        "startup-pane-close-unconfirmed"
    );
    let output = &intent["observation"]["startup_output"];
    assert!(output.is_array(), "{report}");
    assert_eq!(server.panes().len(), before.len() + 1);
    let refused = runner.reconcile_one();
    runner.tools = None;
    runner.env.clear();
    let report = runner.reconcile_one();
    assert_eq!(refused["intent"]["outcome"], "unconfirmed", "{refused}");
    assert_eq!(refused["intent"]["observation"]["observed"], "present");
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(report["intent"]["observation"]["observed"], "gone");
    assert_eq!(report["intent"]["observation"]["startup_output"], *output);
    assert!(runner.fleet()["lanes"][0]["launch"].is_null(), "{report}");
    assert_eq!(server.panes(), before);
}

#[test]
fn an_interrupted_start_releases_retention_when_reconciled() {
    for exits in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner::new(&server, "stub-unconfirmed");
        runner.verify = Some(60);
        runner.init_fleet();
        let request = launch_request("KEN-1", runner.state_dir());
        let mut owner = Owned(runner.spawn_op_fleet(&request, &[], dir.path()));
        wait_for_phase(&runner, "launch-session:KEN-1", "window-opened");
        let fleet = runner.fleet();
        let pane = fleet["intents"][0]["phase"]["pane"].as_str().unwrap();
        await_drawn(&server, pane, "starting up, no composer yet");
        assert_eq!(exit_retention(&server, pane), "on");
        owner.0.kill().unwrap();
        owner.0.wait().unwrap();
        if exits {
            let sent = tmux(&server.socket, &["send-keys", "-t", pane, "C-d"]);
            assert!(sent.status.success(), "{}", stderr(&sent));
            let deadline = Instant::now() + Duration::from_secs(10);
            while String::from_utf8_lossy(
                &tmux(
                    &server.socket,
                    &["display-message", "-pt", pane, "#{pane_dead}"],
                )
                .stdout,
            )
            .trim()
                != "1"
            {
                assert!(Instant::now() < deadline, "the worker did not exit");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let report = runner.reconcile_one();
        let intent = &report["intent"];
        if exits {
            assert_eq!(intent["outcome"], "failed", "{report}");
            assert!(
                intent["observation"]["startup_output"].is_array(),
                "{report}"
            );
            assert!(!server.panes().iter().any(|id| id == pane));
        } else {
            assert_eq!(intent["outcome"], "unconfirmed", "{report}");
            assert!(server.panes().iter().any(|id| id == pane));
            assert_eq!(exit_retention(&server, pane), "off");
        }
    }
}

/// A launch whose window opened but whose line could not
/// be typed closes its one pane by exact id; when that close does not
/// confirm either, the launch stays `unconfirmed` at `opening` with the pane
/// recorded and the intent open, the lane `preparing`, and the pane still
/// standing on the server. Once the host answers again, the reconcile past
/// the bound closes that recorded pane and fails the launch.
#[test]
fn a_launch_whose_line_and_cleanup_both_fail_keeps_its_intent_and_pane() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.tools = Some(fixtures().join("tmux-fail"));
    runner.env = vec![
        ("TMUX_REAL".to_owned(), which_tmux()),
        // The line's paste and the pane's close both refused: the host
        // answers for the window and for nothing after it.
        (
            "TMUX_FAIL_VERB".to_owned(),
            "load-buffer kill-pane".to_owned(),
        ),
    ];
    runner.init_fleet();
    let panes_before = server.panes().len();
    let report = effect_report(&runner.op_fleet(&launch_request("KEN-2120", runner.state_dir())));
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    let observation = &report["intent"]["observation"];
    assert_eq!(observation["phase"], "opening");
    assert_eq!(observation["note"], "launch-line-unsent");
    assert_eq!(observation["refusal"], "external-failed");
    assert!(
        observation["cause"]
            .as_str()
            .is_some_and(|cause| cause.starts_with("pane-close:")),
        "the close's cause travels: {observation}"
    );
    let fleet = runner.fleet();
    let intent = &fleet["intents"][0];
    assert!(
        intent["completed_at"].is_null(),
        "the intent stays open: {intent}"
    );
    assert_eq!(intent["phase"]["phase"], "opening");
    let pane = intent["phase"]["pane"]
        .as_str()
        .expect("the recorded pane")
        .to_owned();
    assert_eq!(
        remaining(observation, "pane")["pane"],
        pane,
        "the standing pane is on the outcome"
    );
    assert_eq!(fleet["lanes"][0]["status"], "preparing");
    assert_eq!(server.panes().len(), panes_before + 1, "the pane stands");
    assert!(server.panes().contains(&pane));
    assert_eq!(exit_retention(&server, &pane), "off");
    // The host answers again: past the bound the reconcile closes exactly
    // the recorded pane and the launch fails, nothing registered.
    runner.tools = None;
    runner.env = Vec::new();
    std::thread::sleep(Duration::from_millis(1100));
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["note"],
        "nothing-registered"
    );
    assert_eq!(report["intent"]["observation"]["cause"], "pane-closed");
    assert!(
        !server.panes().contains(&pane),
        "the recorded pane is closed"
    );
    assert_eq!(server.panes().len(), panes_before);
    assert_eq!(runner.fleet()["lanes"][0]["status"], "stopped");
}

/// A lane whose recorded harness is gone and
/// whose record names no pane holds nothing to close. The close confirms on
/// the first request and the lane reads done; no second reading is asked
/// for, since no handle was recorded, which is not a recorded handle the
/// host did not answer for.
#[test]
fn a_close_of_a_gone_identity_with_no_pane_recorded_confirms_on_the_first_request() {
    let mut fleet = Fleet::new(4);
    fleet.pending_pull_open();
    fleet.init_fleet();
    let mut gone = Owned::sleep();
    let start = gone.start();
    end(&mut gone);
    let mut rec = record("KEN-G", "running", None, fleet.state_dir());
    rec["launch"] = json!({"pane": null, "server": null, "pid": gone.pid(), "start": start});
    fleet.write_lanes(vec![rec]);
    let answer = reply(&fleet.op(&terminal_close("KEN-G")));
    assert_eq!(answer["ok"], true, "{answer}");
    let report = &answer["result"]["effect"]["report"];
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(
        report["intent"]["observation"].get("readings").is_none(),
        "no second reading is owed with no handle recorded: {report}"
    );
    assert_eq!(fleet.lane("KEN-G")["status"], "done");
}

/// On a lane close: the recorded harness is stopped
/// exactly, then the close of its recorded window is refused by the host.
/// The close stays `unconfirmed` with the recorded pane on the outcome and
/// the lane not done, nothing claimed past the close that did not answer;
/// once the host answers, the repeated close closes the standing window and
/// the lane reads done. The recorded harness is a process this test holds
/// and the recorded pane an idle shell, so the window stands after the exact
/// stop, as a harness under a wrapper shell leaves it.
#[test]
fn a_close_whose_window_close_is_refused_stays_unconfirmed_until_the_host_answers() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let pane = server.open_idle("KEN-W", runner.state_dir());
    let harness = Owned::sleep();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane(
        "KEN-W",
        "running",
        &runner,
        json!({
            "pane": pane,
            "server": server.pid,
            "pid": harness.pid(),
            "start": harness.start(),
        }),
    )]);
    runner.write_fleet(&fleet);
    runner.tools = Some(fixtures().join("tmux-fail"));
    runner.env.push(("TMUX_REAL".to_owned(), which_tmux()));
    runner
        .env
        .push(("TMUX_FAIL_VERB".to_owned(), "kill-window".to_owned()));
    let closed = effect_report(&runner.op_fleet(&terminal_close("KEN-W")));
    assert_eq!(closed["intent"]["outcome"], "unconfirmed", "{closed}");
    let observation = &closed["intent"]["observation"];
    assert_eq!(observation["identity"], "stopped");
    assert!(
        observation["cause"]
            .as_str()
            .is_some_and(|cause| cause.starts_with("pane-close:")),
        "the refused close is the cause: {observation}"
    );
    assert_eq!(
        remaining(observation, "pane")["pane"],
        pane,
        "the recorded pane is on the outcome"
    );
    assert!(!live(harness.pid()), "the harness was stopped exactly");
    assert!(server.panes().contains(&pane), "the pane stands unclosed");
    let fleet = runner.fleet();
    assert_eq!(
        fleet["lanes"][0]["status"], "running",
        "the lane is not done"
    );
    assert!(
        fleet["intents"][0]["completed_at"].is_null(),
        "the close stays open"
    );
    // The host answers again: the repeated close closes the standing window
    // of the stopped harness and confirms.
    runner.tools = None;
    runner.env.retain(|(name, _)| name != "TMUX_FAIL_VERB");
    let again = effect_report(&runner.op_fleet(&terminal_close("KEN-W")));
    assert_eq!(again["intent"]["outcome"], "confirmed", "{again}");
    assert_eq!(runner.fleet()["lanes"][0]["status"], "done");
    assert!(
        !server.panes().contains(&pane),
        "the lane's window is closed"
    );
}

/// A pane recorded with no server
/// (the launch object admits a null server) is a handle
/// this host cannot address, not an absent one. With the recorded identity
/// gone, the close discharges that identity by its own read and holds the
/// pane unaddressed as the remaining obligation: `unconfirmed`, the lane
/// never `done`, on the first request and on the repeat alike.
#[test]
fn a_pane_recorded_without_its_server_is_never_read_as_absent() {
    let mut fleet = Fleet::new(4);
    fleet.pending_pull_open();
    fleet.init_fleet();
    let mut gone = Owned::sleep();
    let start = gone.start();
    end(&mut gone);
    let mut rec = record("KEN-U", "running", None, fleet.state_dir());
    rec["launch"] = json!({"pane": "%7", "server": null, "pid": gone.pid(), "start": start});
    fleet.write_lanes(vec![rec]);
    for request in 1..=2 {
        let answer = reply(&fleet.op(&terminal_close("KEN-U")));
        assert_eq!(answer["ok"], true, "request {request}: {answer}");
        let report = &answer["result"]["effect"]["report"];
        assert_eq!(
            report["intent"]["outcome"], "unconfirmed",
            "request {request}: {report}"
        );
        let observation = &report["intent"]["observation"];
        assert_eq!(observation["identity"], "gone", "request {request}");
        assert_eq!(observation["observed"], "unrecorded", "request {request}");
        let pane = remaining(observation, "pane");
        assert_eq!(pane["pane"], "%7", "request {request}: {observation}");
        assert_eq!(
            pane["unaddressable"], true,
            "request {request}: {observation}"
        );
        assert!(pane["server"].is_null(), "request {request}: {observation}");
        assert!(
            remaining(observation, "process").is_null(),
            "request {request}: the gone identity is discharged: {observation}"
        );
        assert_eq!(
            fleet.lane("KEN-U")["status"],
            "running",
            "request {request}: the lane is never done over an unaddressed pane"
        );
    }
}

/// The fleet launch lock as the test holds it: `flock(1)` on
/// `<fleet>.launch.lock`, the lock the admission takes around its count,
/// kept by a child the test owns until the child is ended (`-o`: the held
/// descriptor is the holder's alone, so ending the holder releases the lock).
fn hold_launch_lock(fleet: &Fleet) -> (PathBuf, Owned) {
    let lock = PathBuf::from(format!(
        "{}/workflow-state-oversee.json.launch.lock",
        std::fs::canonicalize(fleet.state_dir()).unwrap().display()
    ));
    let holder = Owned(
        Command::new("flock")
            .args(["-x", "-o"])
            .arg(&lock)
            .args(["sleep", "60"])
            .spawn()
            .expect("flock"),
    );
    // Held once a non-blocking take refuses.
    for _ in 0..500 {
        let probe = Command::new("flock")
            .args(["-n", "-x"])
            .arg(&lock)
            .arg("true")
            .output()
            .expect("flock probe");
        if !probe.status.success() {
            return (lock, holder);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the holder never took the launch lock");
}

/// A fleet `op` spawned as a child the test drives, its request in a file
/// of its own so two may run at once, with `extra` environment and `tools`
/// ahead of the inherited `PATH`.
fn spawn_op(
    fleet: &Fleet,
    request: &Value,
    extra: &[(&str, &str)],
    tools: Option<&Path>,
) -> std::process::Child {
    let name = format!("request-{}.json", request["item"].as_str().unwrap());
    let path = fleet.state_dir().join(name);
    std::fs::write(&path, serde_json::to_vec(request).unwrap()).unwrap();
    let mut command = isolated();
    command
        .args(["--state-dir", &fleet.state_dir().display().to_string()])
        .args(["op", "--fleet", "--request", &path.display().to_string()])
        .env(
            "TMUX",
            format!("{},0,0", fleet.state_dir().join("no-such.sock").display()),
        )
        .env("AGENT_RUNTIME_TMUX_SESSION", "fleet")
        .env("ORCH_OVERSEER_LANES", fleet.cap.to_string())
        .env("LANE_MAIL_CLI", lane_mail())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .current_dir(fleet.state_dir());
    if let Some(tools) = tools {
        command.env("PATH", support::tool_path(&[tools]));
    }
    for (name, value) in extra {
        command.env(name, value);
    }
    command.spawn().expect("spawn orch-runtime op")
}

/// Whether `pid` holds an open descriptor on `path`, read from the kernel's
/// own table of its descriptors.
fn holds_open(pid: u32, path: &Path) -> bool {
    let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return false;
    };
    fds.flatten()
        .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|target| target == path))
}

/// Wait until the contender `child` stands at the launch lock: `record::lock`
/// opens `<fleet>.launch.lock` before its bounded poll of the flock and holds
/// the descriptor through it, so a contender holding one while this test's
/// holder holds the lock has reached the lock boundary and not passed it.
/// Bounded by a deadline of the test's own; a contender that ends first
/// fails the row.
fn await_at_lock(lock: &Path, child: &mut std::process::Child) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        assert!(
            child.try_wait().unwrap().is_none(),
            "the contender ended before reaching the launch lock"
        );
        if holds_open(child.id(), lock) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the contender never reached the launch lock"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Two runtime contenders at cap minus one: both reach
/// the launch lock the test holds and wait there; released together, exactly
/// one is admitted and the other, counting the winner's committed preparing
/// row under the same lock, refuses `cap-reached`, not `record-changed`. The
/// winner's effect is held at its first tmux call by the tmux-hold shim, so
/// its preparing row stands while the loser counts.
#[test]
fn two_contenders_at_cap_minus_one_admit_exactly_one_under_the_launch_lock() {
    let fleet = Fleet::new(1);
    let checkout = fleet.registered_checkout();
    fleet.init_fleet();
    let real_tmux = which_tmux();
    let holddir = fixtures().join("tmux-hold");
    let fifo = fleet.state_dir().join("hold.fifo");
    mkfifo(&fifo);
    let (lock, holder) = hold_launch_lock(&fleet);
    let shim_env = [
        ("TMUX_REAL", real_tmux.as_str()),
        ("TMUX_HOLD_FIFO", &fifo.display().to_string()),
        ("TMUX_HOLD_VERB", "display-message"),
    ];
    let mut contenders = vec![
        spawn_op(
            &fleet,
            &launch("KEN-2101", &checkout),
            &shim_env,
            Some(&holddir),
        ),
        spawn_op(
            &fleet,
            &launch("KEN-2102", &checkout),
            &shim_env,
            Some(&holddir),
        ),
    ];
    for contender in &mut contenders {
        await_at_lock(&lock, contender);
    }
    drop(holder);
    // The loser ends first: the winner is held in its effect.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let loser = loop {
        if let Some(index) = contenders
            .iter_mut()
            .position(|c| c.try_wait().unwrap().is_some())
        {
            break contenders.remove(index);
        }
        assert!(std::time::Instant::now() < deadline, "no contender ended");
        std::thread::sleep(Duration::from_millis(20));
    };
    let refused = reply(&loser.wait_with_output().unwrap());
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["refusal"]["key"], "cap-reached", "{refused}");
    assert_eq!(refused["refusal"]["fields"][0], json!(["occupancy", "1"]));
    let standing = fleet.fleet();
    assert_eq!(standing["lanes"].as_array().unwrap().len(), 1);
    assert_eq!(standing["lanes"][0]["status"], "preparing");
    // Release the winner: its effect meets no fleet server and fails; the
    // admission it reports is the one that committed.
    std::fs::write(&fifo, b"go\n").unwrap();
    let winner = contenders.remove(0);
    let admitted = reply(&winner.wait_with_output().unwrap());
    assert_eq!(admitted["ok"], true, "{admitted}");
    assert_eq!(
        admitted["result"]["persisted"]["report"]["admission"]["occupancy"],
        0
    );
    assert_eq!(fleet.fleet()["lanes"].as_array().unwrap().len(), 1);
}

/// Through the real `launch-lane` at a lane cap of one and a cloud cap of
/// one: a running cloud session refuses the next session `cap-reached`
/// naming the cloud setting and writes nothing, and charges no lane slot,
/// so a lane is admitted beside it; a live lane at the lane cap charges no
/// cloud slot, so a session is admitted beside it; `over_cap` admits a
/// session past the cloud cap and is recorded; with no cloud setting the
/// tenth running session fills the cap; and a stopped session's standing
/// reservation holds its slot until it lapses.
#[test]
fn a_cloud_session_is_bounded_by_the_cloud_cap_and_charges_no_lane_slot() {
    let mut fleet = Fleet::new(1);
    fleet
        .env
        .push(("ORCH_OVERSEER_CLOUD_LANES".into(), "1".into()));
    fleet.init_fleet();
    let state_dir = fleet.state_dir().to_path_buf();
    let session = |item: &str| {
        json!({
            "item": item,
            "harness": "claude",
            "host": "claude-cloud",
            "kind": "claude-cloud",
            "status": "running",
            "session_id": "session_held",
            "mail_root": state_dir.display().to_string(),
            "launch": Value::Null,
        })
    };
    let cloud = |item: &str| {
        let mut request = launch(item, &state_dir);
        request["host"] = json!("claude-cloud");
        request["account"] = json!(state_dir.display().to_string());
        request["model"] = json!("opus");
        request["effort"] = json!("high");
        request
    };
    fleet.write_lanes(vec![session("KEN-2121")]);
    let before = fleet.fleet();
    let refused = reply(&fleet.op(&cloud("KEN-2122")));
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["refusal"]["key"], "cap-reached", "{refused}");
    let fields = refusal_fields(&refused);
    assert_eq!(fields["setting"], "ORCH_OVERSEER_CLOUD_LANES", "{refused}");
    assert_eq!(fields["cap"], "1", "{refused}");
    assert_eq!(fleet.fleet(), before, "a refusal writes nothing");
    let admitted = reply(&fleet.op(&launch("KEN-2123", fleet.state_dir())));
    assert_eq!(admitted["ok"], true, "{admitted}");
    assert_eq!(
        admitted["result"]["persisted"]["report"]["admission"]["occupancy"], 0,
        "the session charges no lane slot: {admitted}"
    );
    let harness = Owned::sleep();
    fleet.write_lanes(vec![record(
        "KEN-2124",
        "running",
        Some(&harness),
        fleet.state_dir(),
    )]);
    let admitted = reply(&fleet.op(&cloud("KEN-2125")));
    assert_eq!(admitted["ok"], true, "{admitted}");
    let admission = &admitted["result"]["persisted"]["report"]["admission"];
    assert_eq!(
        (admission["cap"].as_u64(), admission["occupancy"].as_u64()),
        (Some(1), Some(0)),
        "the lane charges no cloud slot: {admitted}"
    );
    assert_eq!(fleet.lane("KEN-2125")["kind"], "claude-cloud");
    fleet.write_lanes(vec![session("KEN-2121")]);
    let mut over = cloud("KEN-2126");
    over["over_cap"] = json!("cloud-cap");
    let admitted = reply(&fleet.op(&over));
    assert_eq!(admitted["ok"], true, "{admitted}");
    assert_eq!(fleet.lane("KEN-2126")["over_cap"], "cloud-cap");
    fleet.env.clear();
    let ten: Vec<Value> = (1..=10).map(|n| session(&format!("KEN-2104{n}"))).collect();
    fleet.write_lanes(ten[..9].to_vec());
    let admitted = reply(&fleet.op(&cloud("KEN-2127")));
    assert_eq!(
        admitted["ok"], true,
        "the ninth session leaves room: {admitted}"
    );
    fleet.write_lanes(ten);
    let refused = reply(&fleet.op(&cloud("KEN-2128")));
    assert_eq!(refused["refusal"]["key"], "cap-reached", "{refused}");
    assert_eq!(refusal_fields(&refused)["cap"], "10", "{refused}");
    fleet
        .env
        .push(("ORCH_OVERSEER_CLOUD_LANES".into(), "1".into()));
    let mut reserved = session("KEN-2121");
    reserved["status"] = json!("stopped");
    reserved["reservation"] =
        json!({"reason": "resume", "until": clock::iso_utc(epoch_now() + 3600)});
    fleet.write_lanes(vec![reserved.clone()]);
    let refused = reply(&fleet.op(&cloud("KEN-2129")));
    assert_eq!(
        refused["refusal"]["key"], "cap-reached",
        "a standing reservation charges the cloud cap: {refused}"
    );
    reserved["reservation"]["until"] = json!(clock::iso_utc(epoch_now() - 1));
    fleet.write_lanes(vec![reserved]);
    let admitted = reply(&fleet.op(&cloud("KEN-2130")));
    assert_eq!(
        admitted["ok"], true,
        "a lapsed reservation holds nothing: {admitted}"
    );
}

/// The paths an archive holds, as `tar` lists them, each relative to `/`.
fn archived(archive: &Path) -> Vec<String> {
    let out = program("tar")
        .args(["-tzf", &archive.display().to_string()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect()
}

fn relative(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .strip_prefix("/")
        .unwrap()
        .display()
        .to_string()
}

fn plant(dir: &Path, rel: &str) -> PathBuf {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "x\n").unwrap();
    path
}

fn age(path: &Path, secs: u64) {
    let now = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let at = UNIX_EPOCH + Duration::from_secs(now - secs);
    std::fs::File::open(path).unwrap().set_modified(at).unwrap();
}

/// A confined lane's `state remove` is the overseer's close-out: under the
/// wrapper's marker the command says so, stamps its record's
/// `closed_out_at` with the time it ran, the one close-out write its grants
/// hold, and removes and archives nothing; the same remove unmarked, the
/// close-out the overseer's terminal close runs, takes the item's files
/// after their archive.
#[test]
fn a_confined_state_remove_stamps_its_record_and_an_unconfined_one_takes_its_files() {
    let archive_root = tempfile::tempdir().unwrap();
    let mut fleet = Fleet {
        env: vec![
            (
                "ORCH_ARCHIVE_ROOT".to_owned(),
                archive_root.path().display().to_string(),
            ),
            ("AGENT_RUNTIME_CONFINED".to_owned(), "1".to_owned()),
        ],
        ..Fleet::new(1)
    };
    let dir = fleet.state_dir().to_path_buf();
    git_checkout(&dir);
    let record = plant(&dir, "items/KEN-A/workflow-state-KEN-A.json");
    std::fs::write(&record, "{}\n").unwrap();
    let status = plant(&dir, "lane-status-KEN-A.md");
    let remove = ["state", "remove", "--item", "KEN-A"];
    let before = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let out = fleet.run(&remove);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        stdout_of(&out),
        "state-remove: left cause=confined owner=overseer\n"
    );
    for path in [&record, &status] {
        assert!(path.exists(), "{} left", path.display());
    }
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
    let stamped = doc["closed_out_at"].as_str().and_then(clock::epoch_secs);
    assert!(
        stamped.is_some_and(|at| at >= before),
        "the record is stamped with the remove's time: {doc}"
    );
    assert_eq!(
        std::fs::read_dir(archive_root.path()).unwrap().count(),
        0,
        "an archive written"
    );
    fleet
        .env
        .retain(|(name, _)| name != "AGENT_RUNTIME_CONFINED");
    let answer = reply(&fleet.run(&remove));
    assert_eq!(answer["ok"], true, "{answer}");
    for path in [&record, &status] {
        assert!(!path.exists(), "{} stands", path.display());
    }
}

/// `state remove` through the executable on a directory with no fleet
/// state: the item's state with every file of its own folder, its status
/// file, handoff and run directory leave,
/// the mailbox and the record's lock stay, the siblings stand, the archive
/// the reply names holds every path that left beside the mailbox and the
/// `--archive` path, its `records.json` declaring the item's record the
/// `state` member and every other path `along`, and the directory's own
/// retention ran, since no watch
/// runs it there, taking another item's expired record.
#[test]
fn state_remove_takes_the_items_files_after_their_archive_and_leaves_its_siblings() {
    let archive_root = tempfile::tempdir().unwrap();
    let fleet = Fleet {
        env: vec![(
            "ORCH_ARCHIVE_ROOT".to_owned(),
            archive_root.path().display().to_string(),
        )],
        ..Fleet::new(1)
    };
    let dir = fleet.state_dir();
    git_checkout(dir);
    let leaves = [
        plant(dir, "items/KEN-A/workflow-state-KEN-A.json"),
        plant(dir, "items/KEN-A/review.notice"),
        plant(dir, "handoffs/KEN-A-handoff.md"),
        plant(dir, "KEN-A.run/stdout.log"),
        plant(dir, "lane-status-KEN-A.md"),
    ];
    let stays = [
        plant(dir, "items/KEN-A/workflow-state-KEN-A.json.lock"),
        plant(dir, "lane-mail/KEN-A/to-lane.jsonl"),
        plant(dir, "items/KEN-AB/workflow-state-KEN-AB.json"),
        plant(dir, "audit-KEN-B.json"),
    ];
    let extra = plant(dir, "extra/tmp/dev-return-KEN-A-1-1.json");
    let expired = support::item_record(dir, "KEN-Z");
    std::fs::write(&expired, "{}\n").unwrap();
    age(&expired, 10 * 86_400);
    let out = fleet.run(&[
        "state",
        "remove",
        "--item",
        "KEN-A",
        "--archive",
        &dir.join("extra").join("tmp").display().to_string(),
    ]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{answer}");
    for path in &leaves {
        assert!(
            std::fs::symlink_metadata(path).is_err(),
            "{} left",
            path.display()
        );
    }
    for path in &stays {
        assert!(
            std::fs::symlink_metadata(path).is_ok(),
            "{} stands",
            path.display()
        );
    }
    let mut removed: Vec<String> = answer["result"]["removed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| relative(Path::new(p.as_str().unwrap())))
        .collect();
    removed.sort();
    let mut want: Vec<String> = [
        "KEN-A.run",
        "handoffs/KEN-A-handoff.md",
        "items/KEN-A/review.notice",
        "items/KEN-A/workflow-state-KEN-A.json",
        "lane-status-KEN-A.md",
    ]
    .iter()
    .map(|rel| format!("{}/{rel}", relative(dir)))
    .collect();
    want.sort();
    assert_eq!(removed, want);
    let kept = PathBuf::from(answer["result"]["kept"].as_str().expect("the archive"));
    let listed = archived(&kept);
    for rel in [
        "items/KEN-A/workflow-state-KEN-A.json",
        "items/KEN-A/review.notice",
        "handoffs/KEN-A-handoff.md",
        "KEN-A.run/stdout.log",
        "lane-status-KEN-A.md",
        "lane-mail/KEN-A/to-lane.jsonl",
    ] {
        let path = format!("{}/{rel}", relative(dir));
        assert!(listed.contains(&path), "{path} archived: {listed:?}");
    }
    assert!(
        listed.contains(&relative(&extra)),
        "the --archive path's file archived: {listed:?}"
    );
    assert!(
        !listed.iter().any(|p| p.ends_with("audit-KEN-B.json")),
        "a sibling's file is not archived: {listed:?}"
    );
    let record = format!(
        "{}/records.json",
        relative(&kept).strip_suffix(".tgz").unwrap()
    );
    let out = program("tar")
        .args(["-xzOf", &kept.display().to_string(), &record])
        .output()
        .unwrap();
    assert!(out.status.success(), "{record}: {}", stderr(&out));
    let declared: Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut members: Vec<(String, String)> = declared["members"]
        .as_array()
        .unwrap_or_else(|| panic!("{declared}"))
        .iter()
        .map(|m| {
            (
                m["path"].as_str().unwrap().to_owned(),
                m["role"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    members.sort();
    let mut want: Vec<(String, String)> = [
        ("items/KEN-A/workflow-state-KEN-A.json", "state"),
        ("items/KEN-A/review.notice", "along"),
        ("handoffs/KEN-A-handoff.md", "along"),
        ("KEN-A.run", "along"),
        ("lane-status-KEN-A.md", "along"),
        ("lane-mail/KEN-A", "along"),
    ]
    .iter()
    .map(|(rel, role)| (format!("{}/{rel}", relative(dir)), (*role).to_owned()))
    .chain([(relative(&dir.join("extra/tmp")), "along".to_owned())])
    .collect();
    want.sort();
    assert_eq!(members, want, "each packed path declared with its role");
    assert!(
        std::fs::symlink_metadata(&expired).is_err(),
        "the expired record left with the directory's retention"
    );
    let pruned: Vec<String> = answer["result"]["pruned"]["paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| relative(Path::new(p.as_str().unwrap())))
        .collect();
    assert_eq!(
        pruned,
        vec![format!(
            "{}/items/KEN-Z/workflow-state-KEN-Z.json",
            relative(dir)
        )]
    );
    assert!(
        std::fs::symlink_metadata(dir.join("extra")).is_ok(),
        "the --archive path is the caller's to remove"
    );
}

/// A run directory whose mode forbids unlinking inside it: the close-out
/// refuses `remove-failed` naming the archive, which holds the file, and
/// the file still stands.
#[test]
fn state_remove_refuses_a_failed_removal_naming_the_archive_that_holds_the_path() {
    let archive_root = tempfile::tempdir().unwrap();
    let fleet = Fleet {
        env: vec![(
            "ORCH_ARCHIVE_ROOT".to_owned(),
            archive_root.path().display().to_string(),
        )],
        ..Fleet::new(1)
    };
    let dir = fleet.state_dir();
    git_checkout(dir);
    let held = plant(dir, "KEN-A.run/stdout.log");
    let run_dir = held.parent().unwrap().to_path_buf();
    std::fs::set_permissions(&run_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    if std::fs::write(run_dir.join("probe"), "x").is_ok() {
        // A process the mode does not bind cannot plant the failure.
        std::fs::set_permissions(&run_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        return;
    }
    let out = fleet.run(&["state", "remove", "--item", "KEN-A"]);
    let answer = reply(&out);
    std::fs::set_permissions(&run_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["refusal"]["key"], "remove-failed");
    let fields: HashMap<String, String> = answer["refusal"]["fields"]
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
    let kept = PathBuf::from(&fields["kept"]);
    assert!(
        archived(&kept).contains(&format!("{}/KEN-A.run/stdout.log", relative(dir))),
        "the archive holds the path that could not be removed"
    );
    assert!(std::fs::symlink_metadata(&held).is_ok(), "the file stands");
}

// --- the close verb ---

/// The provider kendex's rows stand up behind the runtime's provider call:
/// the reusable fixture provider, which declares the static ssh
/// kind's line and answers from its `LANE_HOST_STUB_*` environment.
fn provider() -> String {
    orch_package()
        .join("tests/fixtures/lane-host")
        .display()
        .to_string()
}

fn orch_package() -> PathBuf {
    fixtures()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

/// The lane's root on its host.
const REMOTE_ROOT: &str = "/w/ken-1";

/// The file of the hosted lane's mailbox on its host that holds its asks.
const MAILBOX: &str = "/w/ken-1/tmp/lane-mail/KEN-1/to-overseer.jsonl";

/// The provider's answers that leave the hosted lane's mailbox out of
/// reach: its first file's read fails and the host's probe after it.
const MAIL_UNREACHABLE: [(&str, &str); 3] = [
    ("CAT_STATUS", "1"),
    ("CAT_PATH", "/w/ken-1/tmp/lane-mail/KEN-1/to-lane.jsonl"),
    ("TOUCH_STATUS", "1"),
];

impl Fleet {
    /// A fleet whose project is its state directory (outside any
    /// repository), the catalog's orch, mailbox, github and agent-runtime packages
    /// linked under it, so the runtime calls the fixture provider a hosted
    /// record names; the provider's disk an empty directory (every file absent),
    /// its calls logged; the tracker the linear fixture beside the record.
    fn hosted(cap: u32) -> Fleet {
        let mut fleet = Fleet::new(cap);
        let skills = fleet.state_dir().join(".agents/skills");
        std::fs::create_dir_all(&skills).unwrap();
        let catalog = orch_package().parent().unwrap().to_path_buf();
        for package in ["orch", "mailbox", "github", "agent-runtime"] {
            std::os::unix::fs::symlink(catalog.join(package), skills.join(package)).unwrap();
        }
        let tracker = fleet.state_dir().join("linear.sh");
        std::os::unix::fs::symlink(fixtures().join("linear-fixture/linear.sh"), &tracker).unwrap();
        let disk = fleet.state_dir().join("provider-disk");
        std::fs::create_dir_all(&disk).unwrap();
        let path = |name: &str| fleet.state_dir().join(name).display().to_string();
        // The shared hosted_lane fixture carries this merge. Its live body
        // owes no deferred consumer delivery; row-specific API stubs can
        // replace this neutral answer through PATH.
        let tools = fleet.state_dir().join("merged-lane-gh");
        std::fs::create_dir(&tools).unwrap();
        let pull = json!({"number": 7, "state": "closed", "body": "", "merged_at": "2026-01-29T15:10:00Z"});
        write_executable(
            &tools.join("gh"),
            format!(
                "#!/bin/sh\ncase \"$*\" in 'auth status') exit 0;; 'api user') printf '%s\\n' fixture; exit 0;; 'api repos/o/r/pulls/7') printf '%s\\n' {}; exit 0;; esac\nexec {} \"$@\"\n",
                agent_runtime::launch::shell_quote(&pull.to_string()),
                agent_runtime::launch::shell_quote(isolated_bin().join("gh").to_str().unwrap()),
            ),
        );
        fleet.env = vec![
            ("PATH".to_owned(), tool_path(&[&tools])),
            (
                "OVERSEE_WATCH_TRACKER".to_owned(),
                tracker.display().to_string(),
            ),
            ("LANE_HOST_STUB_LOG".to_owned(), path("provider.log")),
            ("LANE_HOST_STUB_DIR".to_owned(), disk.display().to_string()),
        ];
        fleet.init_fleet();
        fleet
    }

    /// [`Fleet::hosted`] whose lanes the shipped ssh provider hosts
    /// ([`SshHost`] for the rows' one item) in place of the fixture provider: no
    /// `LANE_HOST_STUB_*` answer, the host's clone not yet made.
    fn ssh(cap: u32) -> Fleet {
        let mut fleet = Fleet::hosted(cap);
        fleet
            .env
            .retain(|(name, _)| !name.starts_with("LANE_HOST_STUB_"));
        let dir = tempfile::tempdir().unwrap();
        let host = SshHost::new(dir.path(), &dir.path().join("scripts"), "KEN-1");
        fleet.host = Some((dir, host));
        fleet
    }

    fn host(&self) -> &SshHost {
        &self.host.as_ref().expect("an ssh world").1
    }

    /// [`hosted_lane`] on this fleet's ssh host: the record names its
    /// provider, and the root its lane has there.
    fn ssh_lane(&self, item: &str) -> Value {
        let mut lane = hosted_lane(item);
        lane["host"] = json!(self.host().provider());
        lane["mail_root"] = json!(self.host().worktree().display().to_string());
        lane
    }

    /// One more `LANE_HOST_STUB_*` answer for the provider.
    fn answer(&mut self, name: &str, value: &str) {
        self.env
            .push((format!("LANE_HOST_STUB_{name}"), value.to_owned()));
    }

    fn can_preserve_branch(&mut self) {
        self.answer("CAPABILITIES", concat!(
            "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=verb\t",
            "relaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\tpane=local\tpreserve-branch=verb"
        ));
        self.answer(
            "CLOSE_LINE",
            &format!("preserved={MERGE_SHA}\nkept=/srv/archive/KEN-1"),
        );
    }
    /// The tracker's answer for `item`: its state type, and an item with no
    /// open Done-when box past the lane's own completion, so a close owes
    /// its boxes nothing.
    fn plant_tracker(&self, item: &str, state: &str) {
        let name = if state == "completed" {
            "Done"
        } else {
            "Verifying"
        };
        let reply = json!({
            "issues bulk-get": {"body": {"issues": {"nodes": [
                {"identifier": item, "state": {"type": state}, "description": "", "children": {"nodes": []}}
            ]}}},
            "graphql BoxItem": {"body": {"issue": {"description": "", "state": {"name": name, "type": state}}}},
        });
        std::fs::write(self.state_dir().join("linear.json"), reply.to_string()).unwrap();
    }

    fn lines(&self, name: &str) -> Vec<String> {
        std::fs::read_to_string(self.state_dir().join(name))
            .unwrap_or_default()
            .lines()
            .map(|l| l.trim_end().to_owned())
            .collect()
    }

    /// The provider's calls past the dispatcher, one argv per line (its
    /// capability line answered before the log), the mailbox's reads left
    /// out.
    fn provider_calls(&self) -> Vec<String> {
        self.provider_log().1
    }

    /// The mailbox's reads of the lane's mailbox through the provider.
    fn mail_log(&self) -> Vec<String> {
        self.provider_log().0
    }

    /// The provider's log split into the mailbox's calls and the rest: the
    /// real `lane-mail` reads the lane's mailbox files on its host through
    /// the same provider, probes it with one `touch` after a read that
    /// found no file, and reads its state with `list` where the probe fails.
    /// An ssh host's log is read as the fixture's: the runtime's calls
    /// alone, under the record's host, their capability reads left out.
    fn provider_log(&self) -> (Vec<String>, Vec<String>) {
        let lines = match &self.host {
            Some((_, host)) => host
                .calls()
                .iter()
                .filter_map(|l| l.strip_prefix(&format!("ORCH_LANE_HOST={SSH_PROVIDER} ")))
                .filter(|l| *l != "capabilities")
                .map(str::to_owned)
                .collect(),
            None => self.lines("provider.log"),
        };
        let (mut mail, mut rest) = (Vec::new(), Vec::new());
        let (mut after_read, mut after_probe) = (false, false);
        for line in lines {
            let read = line.contains("/tmp/lane-mail/");
            let probe = after_read && line.starts_with("touch --item ");
            let state = after_probe && line == "list";
            if read || probe || state {
                mail.push(line);
            } else {
                rest.push(line);
            }
            (after_read, after_probe) = (read, probe);
        }
        (mail, rest)
    }

    fn close(&self, request: Value) -> Value {
        reply(&self.op(&request))
    }
}

/// A running lane on the fixture provider whose merged pull request its
/// record carries, its harness and launch read through the provider alone.
fn hosted_lane(item: &str) -> Value {
    json!({
        "item": item, "window": format!("fleet:{item}"), "harness": "claude",
        "host": provider(), "kind": "ssh", "mail_root": REMOTE_ROOT, "status": "running",
        "launched_at": "2026-01-29T15:00:00Z", "session_since": "2026-01-29T15:00:00Z",
        "cycle": {"pr": 7, "stamps": {"merged": "2026-01-29T15:10:00Z"}}, "repo": "o/r",
    })
}

/// The stopped record a provider close with `keep-sandbox` leaves.
fn kept_sandbox(item: &str) -> Value {
    let mut lane = hosted_lane(item);
    lane["status"] = json!("stopped");
    lane["sandbox"] = json!("standing");
    lane
}

fn retry_after_hosted_close_dispatch(ground: &str, mode: &str, list: (&str, &str), closed: bool) {
    let mut fleet = Fleet::hosted(4);
    fleet.can_preserve_branch();
    fleet.plant_tracker(
        "KEN-1",
        if ground == "terminal" {
            "completed"
        } else {
            "started"
        },
    );
    plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");

    // Capture the durable state as the provider receives teardown. Restoring
    // it after the provider has answered models a lost caller at that point.
    let snapshot = fleet.state_dir().join("close-dispatch.json");
    let hook = fleet.state_dir().join("snapshot-provider");
    let state = fleet.fleet_path();
    write_executable(
        &hook,
        format!(
            "#!/bin/sh\nset -e\nif [ \"$1\" = close ]; then cp -- '{state}' '{snapshot}'; fi\nexec '{provider}' \"$@\"\n",
            state = state.display(),
            snapshot = snapshot.display(),
            provider = provider(),
        ),
    );
    let mut lane = hosted_lane("KEN-1");
    lane["viewer"] = json!(true);
    lane["host"] = json!(hook);
    fleet.write_lanes(vec![lane]);

    let first = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    assert_eq!(first["result"]["word"], "closed", "{first}");
    let saved = std::fs::read(&snapshot).unwrap();
    let interrupted: Value = serde_json::from_slice(&saved).unwrap();
    let intent = &interrupted["intents"][0];
    assert_eq!(intent["close"]["ground"], ground, "{intent}");
    assert_eq!(intent["outcome"], "unconfirmed", "{intent}");
    assert_eq!(
        intent["observation"]["close_failures"]["provider-close"]["host_close"], "unanswered",
        "{intent}"
    );
    assert!(intent["observation"].get("host_stop").is_none(), "{intent}");
    std::fs::write(state, saved).unwrap();
    assert_eq!(fleet.lane("KEN-1")["status"], "running");

    for (name, value) in MAIL_UNREACHABLE {
        fleet.answer(name, value);
    }
    fleet.answer(list.0, list.1);
    fleet.answer("STOP_STATUS", "75");
    fleet.answer("STOP_ERROR", "stop-unowned item=KEN-1");
    fleet.answer("CLOSE_LINE", "closed=absent item=KEN-1");
    let before = fleet.provider_calls().len();
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1", "mode": mode}));
    let result = &answer["result"];
    if closed {
        assert_eq!(result["word"], "closed", "{answer}");
        assert_eq!(fleet.lane("KEN-1")["status"], "done", "{answer}");
    } else {
        assert_eq!(result["word"], "unconfirmed", "{answer}");
        assert_eq!(
            result["observation"]["cause"], "ask-check-failed",
            "{answer}"
        );
        let calls = fleet.provider_calls();
        assert!(
            calls[before..]
                .iter()
                .all(|call| !call.starts_with("stop ") && !call.starts_with("close ")),
            "{calls:?}"
        );
        assert_eq!(fleet.lane("KEN-1")["status"], "running", "{answer}");
    }
    assert_eq!(
        result["effect"]["report"]["intent"]["id"], intent["id"],
        "{answer}"
    );
}

macro_rules! interrupted_hosted_close_cases {
    ($(($name:ident, $ground:literal, $mode:literal, $list:expr, $closed:literal)),+ $(,)?) => {
        $(#[test]
        fn $name() {
            retry_after_hosted_close_dispatch($ground, $mode, $list, $closed);
        })+
    };
}

interrupted_hosted_close_cases!(
    (
        interrupted_hosted_close_terminal_absent,
        "terminal",
        "close",
        ("LIST", ""),
        true
    ),
    (
        interrupted_hosted_close_ended_absent,
        "ended",
        "close",
        ("LIST", ""),
        true
    ),
    (
        interrupted_hosted_close_if_terminal_absent,
        "terminal",
        "if-terminal",
        ("LIST", ""),
        true
    ),
    (
        interrupted_hosted_close_listed,
        "terminal",
        "close",
        ("LIST", "o/r/KEN-1\tstarted\t-\tlane.example"),
        false
    ),
    (
        interrupted_hosted_close_list_unread,
        "terminal",
        "close",
        ("LIST_STATUS", "1"),
        false
    ),
);

#[test]
fn a_recovered_hosted_ask_allows_keeping_a_sandbox_held_for_preservation() {
    let mut fleet = Fleet::verb_pane("❯ do the thing\n● Done.\n\n❯\u{a0}\n  ? for shortcuts\n");
    fleet.answer(
        "CAPABILITIES",
        &format!("{VERB_PANE_LINE}\tpreserve-branch=verb"),
    );
    fleet.answer("STOP_ENDS", "1");
    let mut lane = hosted_lane("KEN-1");
    lane["viewer"] = json!(true);
    fleet.write_lanes(vec![lane]);
    fleet.plant_tracker("KEN-1", "completed");
    plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");
    let full = json!({"op": "close-lane", "item": "KEN-1"});

    fleet.answer("STOP_STATUS", "1");
    let first = fleet.close(full.clone());
    assert_eq!(first["result"]["word"], "unconfirmed", "{first}");
    assert_eq!(
        first["result"]["observation"]["host_stop"], "stop-failed",
        "{first}"
    );
    assert!(
        !fleet
            .provider_calls()
            .iter()
            .any(|call| call.starts_with("close "))
    );

    fleet.answer("LIST_STATUS", "1");
    let readable = fleet.env.len();
    for (name, value) in MAIL_UNREACHABLE {
        fleet.answer(name, value);
    }
    let unread = fleet.close(full.clone());
    assert_eq!(unread["result"]["word"], "unconfirmed", "{unread}");
    let ask = &unread["result"]["observation"]["close_failures"]["ask"];
    assert_eq!(ask["cause"], "ask-check-failed", "{unread}");
    assert!(
        ask["detail"].as_str().unwrap().contains("list=list exit=1"),
        "{unread}"
    );

    // The mailbox recovers while the provider's list remains unreadable.
    fleet.env.truncate(readable);
    fleet.answer("STOP_STATUS", "0");
    fleet.answer("CLOSE_STATUS", "75");
    fleet.answer(
        "CLOSE_ERROR",
        "close-preserve-failed item=KEN-1 cause=push-refused fix=retry-push",
    );
    let held = fleet.close(full);
    assert_eq!(held["result"]["word"], "unconfirmed", "{held}");
    let observation = &held["result"]["observation"];
    assert_eq!(observation["host_close"], "refused", "{held}");
    assert!(observation["close_failures"].get("ask").is_none(), "{held}");
    assert!(
        fleet
            .provider_calls()
            .iter()
            .any(|call| call.contains("--preserve-branch"))
    );

    let kept = fleet.close(json!({"op": "close-lane", "item": "KEN-1", "mode": "keep-sandbox"}));
    assert_eq!(
        kept["result"]["word"], "stopped",
        "{kept}\nPrevious close: {held}"
    );
    assert_eq!(fleet.lane("KEN-1")["sandbox"], "standing", "{kept}");
}

#[test]
fn a_fresh_launch_ignores_the_power_of_stopped_workers_kept_sandboxes() {
    for (power, list_status) in [("started", "0"), ("stopped", "0"), ("started", "1")] {
        let mut fleet = Fleet::hosted(1);
        let mut ended = Owned::sleep();
        let mut kept = kept_sandbox("KEN-1");
        kept["launch"] =
            record("KEN-1", "stopped", Some(&ended), fleet.state_dir())["launch"].clone();
        end(&mut ended);
        fleet.write_lanes(vec![kept.clone()]);
        fleet.answer("LIST", &format!("o/r/KEN-1\t{power}\t1h\tlane-one"));
        fleet.answer("LIST_STATUS", list_status);

        let answer = reply(&fleet.op(&launch("KEN-2", fleet.state_dir())));
        let admission = &answer["result"]["persisted"]["report"]["admission"];
        assert_eq!(
            admission,
            &json!({"cap": 1, "occupancy": 0, "charges": []}),
            "{power} {list_status}: {answer}"
        );
        assert_eq!(fleet.lane("KEN-1"), kept);
        assert!(fleet.provider_calls().is_empty());
    }
}

#[test]
fn a_launch_joining_a_running_lane_skips_the_provider_capacity_read() {
    let mut fleet = Fleet::hosted(2);
    let harness = Owned::sleep();
    let checkout = fleet.state_dir().join("checkout");
    git_checkout(&checkout);
    let mut holder = record("KEN-2", "running", Some(&harness), &checkout);
    holder["pending_pr"] = Value::Null;
    holder["touched"] = json!(["src/shared.sh"]);
    fleet.write_lanes(vec![kept_sandbox("KEN-1"), holder]);
    fleet.answer("LIST", "o/r/KEN-1\tstarted\t1h\tlane-one");
    let tracker = json!({
        "issues get": {"body": {
            "uuid": "uuid-KEN-3",
            "state": "Todo",
            "state_type": "unstarted",
            "blocked_by_launch": ["KEN-2"]
        }}
    });
    std::fs::write(fleet.state_dir().join("linear.json"), tracker.to_string()).unwrap();
    let brief = fleet.state_dir().join("brief.md");
    std::fs::write(&brief, "Change `src/shared.sh`.\n").unwrap();
    let mut request = launch("KEN-3", &checkout);
    request["tracker"] = json!("linear");
    request["brief_file"] = json!(brief);

    let answer = reply(&fleet.op(&request));
    let report = &answer["result"]["report"];
    assert_eq!(report["op"], "joined", "{answer}");
    assert_eq!(report["holder"], "KEN-2", "{answer}");
    let calls = fleet.provider_calls();
    assert!(calls.is_empty(), "{calls:?}");
}

/// The provider calls a close of a running KEN-1 no pane carries makes on
/// its item's terminal verdict, the provider's close last.
const RUNNING_CLOSE: [&str; 3] = [
    "status --item KEN-1 --harness claude",
    "stop --item KEN-1 --harness claude",
    "close --item KEN-1 --preserve-branch",
];

/// One provider close case: its name, the provider's answers, then the
/// close's word, its observed provider close and the record's status.
type CloseCase<'a> = (
    &'static str,
    &'a [(&'static str, &'a str)],
    &'static str,
    &'static str,
    &'static str,
);

/// A hosted lane whose item its tracker ended closes through its provider,
/// the real dispatcher between: the harness stopped through `lane-host
/// stop`, the item's files archived and removed, then the provider's close,
/// preserving the branch while the cycle alone cannot prove the attempt
/// landed, and the mailbox read under
/// the record's host. The provider's close answer decides the close, and no
/// `list` is asked after it: an archive line closes the lane with that line
/// on the observation, none reads `kept=none`, `closed=absent` is the
/// provider's own word that no sandbox stands, and a row its `list` would
/// still name `started` while its teardown runs holds nothing; a refusal, a
/// failure or no answer of the close itself leaves the lane running and the
/// close unconfirmed with what it read, the item's files already gone. A
/// confirmed stop followed by `close-unpushed` allows an explicit keep
/// to retire the stopped attempt and preserve the sandbox for relaunch
/// only when every provider close has answered.
#[test]
fn a_hosted_close_stops_through_its_provider_and_closes_its_sandbox_after_the_items_files() {
    let cause_prefix = "lane-host-ssh: close-unpushed unpushed=stash:644c8259";
    let fix = "fix=push the stash before closing";
    let short_cause = format!("{cause_prefix} {fix}");
    let short_stderr = format!("lane-host-ssh: checking checkout\n{short_cause}");
    let long_cause = format!(
        "{cause_prefix} paths={} {fix}",
        "/srv/work/ééé ".repeat(250)
    );
    let long_stderr = format!("lane-host-ssh: checking checkout\n{long_cause}");
    let rows: [CloseCase<'_>; 9] = [
        ("kept", &[], "closed", "kept=/srv/archive/KEN-1", "done"),
        (
            "listed started",
            &[("LIST", "o/r/KEN-1\tstarted\t-\tlane.example")],
            "closed",
            "kept=/srv/archive/KEN-1",
            "done",
        ),
        (
            "absent",
            &[("CLOSE_LINE", "closed=absent item=KEN-1")],
            "closed",
            "closed=absent item=KEN-1",
            "done",
        ),
        (
            "absent, a stale row listed",
            &[
                ("CLOSE_LINE", "closed=absent item=KEN-1"),
                ("LIST", "o/r/KEN-1\tstarted\t-\tlane.example"),
            ],
            "closed",
            "closed=absent item=KEN-1",
            "done",
        ),
        (
            "silent",
            &[("CLOSE_LINE", "preserved=absent")],
            "closed",
            "kept=none",
            "done",
        ),
        (
            "refused",
            &[("CLOSE_STATUS", "3"), ("CLOSE_ERROR", &short_stderr)],
            "unconfirmed",
            "refused",
            "running",
        ),
        (
            "refused with a long cause",
            &[("CLOSE_STATUS", "3"), ("CLOSE_ERROR", &long_stderr)],
            "unconfirmed",
            "refused",
            "running",
        ),
        (
            "failed",
            &[("CLOSE_STATUS", "1")],
            "unconfirmed",
            "failed",
            "running",
        ),
        (
            "unanswered",
            &[("CLOSE_STATUS", "137")],
            "unconfirmed",
            "unanswered",
            "running",
        ),
    ];
    for (case, answers, word, host_close, status) in rows {
        let mut fleet = Fleet::hosted(4);
        fleet.can_preserve_branch();
        for (name, value) in answers {
            fleet.answer(name, value);
        }
        if case == "refused" {
            let harness_state = fleet.state_dir().join("harness-state");
            std::fs::write(&harness_state, "running\n").unwrap();
            fleet.answer("HARNESS_STATE_FILE", harness_state.to_str().unwrap());
            fleet.answer("STOP_ENDS", "1");
        }
        fleet.write_lanes(vec![hosted_lane("KEN-1")]);
        fleet.plant_tracker("KEN-1", "completed");
        let item_state = plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");
        let full = json!({"op": "close-lane", "item": "KEN-1"});
        let answer = fleet.close(full.clone());
        assert_eq!(answer["ok"], true, "{case}: {answer}");
        let result = &answer["result"];
        assert_eq!(result["word"], word, "{case}: {result}");
        assert_eq!(
            result["observation"]["host_close"], host_close,
            "{case}: {result}"
        );
        if host_close == "refused" {
            let observation = &result["observation"];
            assert_eq!(observation["path"], "/srv/clone", "{result}");
            let saved = fleet.fleet();
            let intent = &saved["intents"][0];
            assert_eq!(intent["outcome"], "unconfirmed", "{intent}");
            assert_eq!(intent["observation"], *observation, "{intent}");
            let cause = observation["cause"]
                .as_str()
                .unwrap_or_else(|| panic!("provider close lost its cause: {observation}"));
            if case == "refused" {
                assert_eq!(cause, short_cause);
            } else {
                assert!(cause.len() <= 2048, "{} bytes", cause.len());
                assert!(cause.starts_with(cause_prefix), "{cause}");
                assert!(cause.ends_with(fix), "{cause}");
                assert!(cause.contains(" … "), "{cause}");
                assert!(!cause.contains('\u{fffd}'), "{cause}");
            }
        }
        assert_eq!(fleet.lane("KEN-1")["status"], status, "{case}");
        assert!(
            std::fs::symlink_metadata(&item_state).is_err(),
            "{case}: the item's files left before the provider's close"
        );
        assert_eq!(fleet.provider_calls(), RUNNING_CLOSE, "{case}");
        let mail = fleet.mail_log();
        assert!(
            mail.iter()
                .any(|line| line.contains(&format!("{REMOTE_ROOT}/tmp/lane-mail/KEN-1/"))),
            "{case}: the mailbox was read on the record's host: {mail:?}"
        );
        if case == "unanswered" {
            let id = fleet.fleet()["intents"][0]["id"].clone();
            fleet.answer("CLOSE_STATUS", "3");
            fleet.answer("CLOSE_ERROR", &short_stderr);
            let retry = fleet.close(full);
            assert_eq!(retry["result"]["word"], "unconfirmed", "{retry}");
            let observation = &retry["result"]["observation"];
            assert_eq!(observation["host_close"], "refused", "{retry}");
            assert_eq!(observation["cause"], short_cause, "{retry}");
            let calls = fleet.provider_calls();
            assert_eq!(
                calls
                    .iter()
                    .filter(|call| call.starts_with("close "))
                    .count(),
                2,
                "{calls:?}"
            );

            let keep = fleet.close(json!({
                "op": "close-lane", "item": "KEN-1", "mode": "keep-sandbox"
            }));
            assert_eq!(keep["refusal"]["key"], "close-kind-differs", "{keep}");
            assert_eq!(refusal_fields(&keep)["intent"], id.as_str().unwrap());
            let saved = fleet.fleet();
            assert_eq!(saved["intents"][0]["id"], id, "{saved}");
            assert_eq!(saved["intents"][0]["outcome"], "unconfirmed", "{saved}");
            assert_eq!(fleet.provider_calls(), calls, "{keep}");
        }
        if case == "refused" {
            let keep = fleet.close(json!({
                "op": "close-lane", "item": "KEN-1", "mode": "keep-sandbox"
            }));
            assert_eq!(keep["result"]["word"], "stopped", "{keep}");
            let lane = fleet.lane("KEN-1");
            assert_eq!(lane["status"], "stopped", "{lane}");
            assert_eq!(lane["sandbox"], "standing", "{lane}");
            let saved = fleet.fleet();
            let prior = &saved["intents"][0];
            assert_eq!(prior["outcome"], "failed", "{saved}");
            assert_eq!(saved["intents"][1]["outcome"], "confirmed", "{saved}");
            assert_eq!(
                prior["observation"]["superseded_by"], saved["intents"][1]["id"],
                "{saved}"
            );
            assert_eq!(fleet.provider_calls(), RUNNING_CLOSE, "{keep}");

            // The provider fixture has no launch account. The launch still
            // reaches admission and replaces the stopped attempt.
            let mut relaunch = launch("KEN-1", fleet.state_dir());
            relaunch["host"] = json!(provider());
            relaunch["repo"] = json!("o/r");
            let answer = reply(&fleet.op(&relaunch));
            let admitted = &answer["result"]["persisted"]["report"];
            assert_eq!(admitted["op"], "launch-lane", "{answer}");
            assert_eq!(admitted["lane"]["status"], "preparing", "{answer}");
        }
    }
}

/// The lane's last notice on its host, which no watch pass read before its
/// sandbox goes.
const LAST_NOTICE: &str = r#"{"kind":"notice","id":"n-last","text":"result: done"}"#;

/// A hosted lane's last mail reaches the overseer on each route its sandbox
/// goes by a provider's close: a merged lane's close and a stopped record's
/// close on an item its tracker ended each read the lane's box on its host
/// before the provider's close and carry what the watch had not announced on
/// its answer's observation, `mail`, which the watch says as it says a
/// drain. A line the watch's cursor already passed is not carried again. A
/// lane relaunched from a park, running or still preparing over a sandbox
/// that came back, is read the same way.
#[test]
fn a_hosted_lanes_last_mail_reaches_the_overseer_on_each_route_its_sandbox_goes() {
    let notice = json!([{"id": "n-last", "kind": "notice", "text": "result: done", "line": 1}]);
    for (case, announced) in [
        ("merged close", false),
        ("stopped close, item ended", false),
        ("merged close, line announced", true),
        ("running relaunch from a park", false),
        ("preparing relaunch from a park", false),
    ] {
        let fleet = Fleet::hosted(4);
        let mut lane = hosted_lane("KEN-1");
        if case.starts_with("stopped") {
            lane["status"] = json!("stopped");
        }
        if case.ends_with("from a park") {
            lane["pauses"] = json!([park_pause()]);
        }
        if case.starts_with("preparing") {
            lane["status"] = json!("preparing");
        }
        fleet.write_lanes(vec![lane]);
        fleet.plant_tracker("KEN-1", "completed");
        fleet.disk(MAILBOX, &format!("{LAST_NOTICE}\n"));
        if announced {
            std::fs::write(
                fleet.state_dir().join("oversee-watch.baseline.json"),
                json!({"rows": [{"kind": "lane-mail", "identity": "KEN-1", "value": "1 n-last"}]})
                    .to_string(),
            )
            .unwrap();
        }
        let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
        let result = &answer["result"];
        assert_eq!(result["word"], "closed", "{case}: {answer}");
        let mail = &result["observation"]["mail"];
        if announced {
            assert_eq!(*mail, Value::Null, "{case}: {result}");
            continue;
        }
        assert_eq!(mail["envelopes"], notice, "{case}: {result}");
        assert_eq!(
            (mail["count"].clone(), mail["first"].clone()),
            (json!(1), json!("n-last")),
            "{case}: {result}"
        );
    }
}

/// A stopped or parked record whose sandbox its provider no longer holds,
/// its mailbox unreadable and no row listed for the item or only one torn
/// down (`destroyed`, `exited`), closes on an item its tracker holds open
/// too: nothing on the host is left to read or ask, the provider's close
/// answers the sandbox absent, and the open item's files stay. A running
/// record whose merge stands and whose worktree is gone, the host answering
/// the probe that reads it gone, closes the same way, asking its provider
/// no stop.
#[test]
fn a_stopped_or_parked_record_whose_sandbox_is_gone_closes_on_an_open_item() {
    let rows = [
        ("stopped", ""),
        ("stopped", "o/r/KEN-1\tdestroyed\t-\tlane.example"),
        ("stopped", "o/r/KEN-1\texited\t-\tlane.example"),
        ("parked", ""),
        ("running", ""),
    ];
    for (status, listed) in rows {
        let mut fleet = Fleet::hosted(4);
        let unreachable = if status == "running" {
            &MAIL_UNREACHABLE[..2]
        } else {
            &MAIL_UNREACHABLE[..]
        };
        for (name, value) in unreachable {
            fleet.answer(name, value);
        }
        fleet.answer("LIST", listed);
        fleet.answer("CLOSE_LINE", "closed=absent item=KEN-1");
        let mut lane = hosted_lane("KEN-1");
        lane["status"] = json!(status);
        fleet.write_lanes(vec![lane]);
        fleet.plant_tracker("KEN-1", "started");
        let item_state = plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");
        let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
        let result = &answer["result"];
        assert_eq!(result["word"], "closed", "{status}: {answer}");
        assert_eq!(
            result["observation"]["host_close"], "closed=absent item=KEN-1",
            "{status}: {result}"
        );
        assert_eq!(fleet.lane("KEN-1")["status"], "done", "{status}");
        assert!(
            std::fs::symlink_metadata(&item_state).is_ok(),
            "{status}: the open item's files stay"
        );
        let calls = fleet.provider_calls();
        assert!(
            !calls.iter().any(|c| c.starts_with("stop ")),
            "{status}: {calls:?}"
        );
    }
}

#[test]
fn a_legacy_close_requires_proof_of_sandbox_absence() {
    for (tracker_status, list_status, cause) in [
        ("completed", "0", "host-preserve-branch-unsupported"),
        ("started", "1", "host-preserve-branch-unread"),
    ] {
        let mut fleet = Fleet::hosted(4);
        let mut lane = hosted_lane("KEN-1");
        lane["status"] = json!("stopped");
        lane["sandbox"] = json!("standing");
        lane["cycle"] = json!({"pr": 7, "stamps": {"merged": "2026-01-28T15:00:00Z"}});
        fleet.write_lanes(vec![lane]);
        fleet.plant_tracker("KEN-1", tracker_status);
        fleet.answer("LIST", "o/r/KEN-1\tstopped\t-\tlane.example");
        fleet.answer("LIST_STATUS", list_status);
        let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
        assert_eq!(answer["result"]["word"], "unconfirmed", "{answer}");
        assert!(
            answer["result"]["observation"]["cause"]
                .as_str()
                .unwrap_or_default()
                .starts_with(cause),
            "{answer}"
        );
        assert!(
            !fleet
                .provider_calls()
                .iter()
                .any(|call| call.starts_with("close "))
        );
        assert_eq!(fleet.lane("KEN-1")["status"], "stopped");
    }
}

/// The pause a relaunch's admission closes a park into.
fn park_pause() -> Value {
    json!({"from": "2026-01-29T15:10:00Z", "to": "2026-01-29T15:20:00Z", "cause": "parked"})
}

/// A record whose relaunch from a park failed before its provider answered
/// a start: it is `stopped` over a sandbox that stays stopped and listed,
/// its box unreadable, and no session has run there since the park read
/// it. Its close, on an item its tracker ended or holds open, reads no box
/// and no ask, and the provider's close ends the sandbox. A relaunch from a
/// park still `preparing` may have brought its sandbox back, so a box read
/// that fails holds its close with `mail: unread`, asking no provider close.
#[test]
fn a_relaunch_from_a_park_that_brought_no_sandbox_back_closes_through_its_provider() {
    for (case, tracker) in [
        ("failed, item ended", "completed"),
        ("failed, item open", "started"),
    ] {
        let mut fleet = Fleet::hosted(4);
        fleet.can_preserve_branch();
        for (name, value) in MAIL_UNREACHABLE {
            fleet.answer(name, value);
        }
        fleet.answer("LIST", "o/r/KEN-1\tstopped\t-\tlane.example");
        fleet.answer("LIST_CLOSED", "");
        let mut lane = hosted_lane("KEN-1");
        lane["status"] = json!("stopped");
        lane["pauses"] = json!([park_pause()]);
        fleet.write_lanes(vec![lane]);
        fleet.plant_tracker("KEN-1", tracker);
        let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
        let result = &answer["result"];
        assert_eq!(result["word"], "closed", "{case}: {answer}");
        assert_eq!(
            result["observation"]["mail"],
            Value::Null,
            "{case}: {result}"
        );
        assert!(
            fleet
                .provider_calls()
                .iter()
                .any(|c| c == "close --item KEN-1 --preserve-branch"),
            "{case}: the provider's close was asked: {:?}",
            fleet.provider_calls()
        );
        assert_eq!(fleet.lane("KEN-1")["status"], "done", "{case}");
    }

    let mut fleet = Fleet::hosted(4);
    for (name, value) in MAIL_UNREACHABLE {
        fleet.answer(name, value);
    }
    fleet.answer("LIST", "o/r/KEN-1\tstopped\t-\tlane.example");
    let mut lane = hosted_lane("KEN-1");
    lane["status"] = json!("preparing");
    lane["pauses"] = json!([park_pause()]);
    fleet.write_lanes(vec![lane]);
    fleet.plant_tracker("KEN-1", "completed");
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    let result = &answer["result"];
    assert_eq!(result["word"], "unconfirmed", "preparing: {answer}");
    assert_eq!(
        result["observation"]["mail"], "unread",
        "preparing: {result}"
    );
    assert!(
        result["observation"]["cause"]
            .as_str()
            .is_some_and(|c| c.starts_with("mail-read-failed ")),
        "preparing: {result}"
    );
    let calls = fleet.provider_calls();
    assert!(
        !calls.iter().any(|c| c.starts_with("close ")),
        "preparing: no provider close: {calls:?}"
    );
    assert_eq!(fleet.lane("KEN-1")["status"], "preparing", "preparing");
}

/// A terminal close removes the item's own records and keeps a caller's
/// folders whose names hold the item key, wherever it stands:
/// `KEN-1-final/` and `final-KEN-1/`, where a person saved the lane's last
/// mail and its launch request, stand beside the item's folder, its run
/// directory and its status file, and outlive them.
#[test]
fn a_terminal_close_keeps_a_callers_folders_named_after_the_item() {
    let fleet = Fleet::hosted(4);
    fleet.write_lanes(vec![hosted_lane("KEN-1")]);
    fleet.plant_tracker("KEN-1", "completed");
    let dir = fleet.state_dir();
    let own = [
        plant(dir, "items/KEN-1/workflow-state-KEN-1.json"),
        plant(dir, "KEN-1.run/stdout.log"),
        plant(dir, "lane-status-KEN-1.md"),
    ];
    let saved = [
        plant(dir, "KEN-1-final/to-overseer.jsonl"),
        plant(dir, "KEN-1-final/close-request.json"),
        plant(dir, "final-KEN-1/launch-request.json"),
        plant(dir, "final-KEN-1/brief.md"),
    ];
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    assert_eq!(
        answer["result"]["observation"]["item_files"], "removed",
        "{answer}"
    );
    for path in own {
        assert!(
            std::fs::symlink_metadata(&path).is_err(),
            "the item's record left: {}",
            path.display()
        );
    }
    for path in saved {
        assert!(
            std::fs::symlink_metadata(&path).is_ok(),
            "the caller's file stays: {}",
            path.display()
        );
    }
}

/// A close held after the item's files left, its provider's close failed,
/// is asked again once the sandbox is gone, now with the merge it delivered:
/// the repeat ends the lane done with that merge's cycle, keeps the first
/// answer's local archive of the item's files, which the repeat's removal
/// of files already gone cannot give, and reads no box the sandbox took
/// with it.
#[test]
fn a_held_hosted_close_asked_again_keeps_its_receipts_and_records_its_delivery() {
    held_hosted_close(HeldReplay::Admitted);
}

#[test]
fn a_held_hosted_close_rechecks_the_live_consumer_receipt() {
    held_hosted_close(HeldReplay::ReceiptChanged);
}

#[test]
fn a_legacy_disposed_cycle_keeps_its_named_delivery_and_holds_without_it() {
    held_hosted_close(HeldReplay::Legacy);
}

#[test]
fn a_legacy_disposed_cycle_recovers_with_a_receipt_bound_to_its_attempt() {
    held_hosted_close(HeldReplay::Recovery);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeldReplay {
    Admitted,
    ReceiptChanged,
    Legacy,
    Recovery,
}

fn held_hosted_close(case: HeldReplay) {
    let archive_root = tempfile::tempdir().unwrap();
    let mut fleet = Fleet::hosted(4);
    fleet.env.push((
        "ORCH_ARCHIVE_ROOT".to_owned(),
        archive_root.path().display().to_string(),
    ));
    git_checkout(fleet.state_dir());
    let bin = fleet.state_dir().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh")).unwrap();
    let declaration = "## Callers\n- Consumer notice for consumer/repo: action-before-merge=no Refresh after merge.\n";
    let receipt = "- Consumer notice receipt for consumer/repo: recipient=consumer/repo id=1769703600-123-1 at=2026-01-29T16:20:00Z\n";
    let mut replies = json!({"graphql number=7 cursor=": merged_timeline(),
        "repos/o/r/pulls/7": recovered_pull(7, "ken-1", "o"),
        "sign-in": {},
    });
    if case == HeldReplay::ReceiptChanged {
        replies["repos/o/r/pulls/7"]["body"]["body"] = json!(format!("{declaration}{receipt}"));
    }
    let save_replies = |replies: &Value| {
        std::fs::write(bin.join("gh.json"), replies.to_string()).unwrap();
    };
    save_replies(&replies);
    fleet.env.extend([
        ("PATH".to_owned(), tool_path(&[bin.as_path()])),
        ("GH_TOKEN".to_owned(), "fixture-token".to_owned()),
    ]);
    let mut lane = hosted_lane("KEN-1");
    lane.as_object_mut().unwrap().remove("cycle");
    if case == HeldReplay::Recovery {
        lane["phase_since"] = lane["launched_at"].clone();
        lane["session_since"] = json!("2026-01-29T16:25:00Z");
        lane["launch_attempt"] = json!(REPLACEMENT_ATTEMPT);
    }
    fleet.write_lanes(vec![lane]);
    fleet.plant_tracker("KEN-1", "completed");
    plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");
    fleet.answer("CLOSE_STATUS", "1");
    let held = fleet.close(json!({
        "op": "close-lane", "item": "KEN-1", "delivery": {"pr": {"pr": 7, "repo": "O/R"}},
    }));
    let observation = &held["result"]["observation"];
    assert_eq!(held["result"]["word"], "unconfirmed", "{held}");
    assert_eq!(observation["host_close"], "failed", "{held}");
    let archive = observation["archive"].clone();
    assert!(archive.is_string(), "the first close archived: {held}");
    let held_intent = &held["result"]["effect"]["report"]["intent"];
    assert_eq!(
        held_intent["held_delivery"]["proof"]["key"],
        json!({"kind": "pr", "repo": "o/r", "pr": 7}),
        "{held}"
    );
    let before = fleet.fleet()["intents"].clone();
    let calls = fleet.provider_calls();
    let refused = fleet.close(json!({
        "op": "close-lane", "item": "KEN-1", "delivery": {"pr": {"pr": 7, "repo": "other/repo"}},
        "landing": {"disposed": {"by": "overseer", "id": "d-2", "reason": "unread evidence", "of": "both"}},
    }));
    assert_eq!(
        refused["refusal"]["key"], "merge-delivery-mismatch",
        "{refused}"
    );
    assert_eq!(fleet.fleet()["intents"], before);
    assert_eq!(fleet.provider_calls(), calls);
    let mut retry = json!({"op": "close-lane", "item": "KEN-1"});
    if matches!(case, HeldReplay::Legacy | HeldReplay::Recovery) {
        let mut stored = fleet.fleet();
        let intent = stored["intents"][0].as_object_mut().unwrap();
        for field in [
            "held_delivery",
            "cycle",
            "checklist_pending",
            "box_check_delivery",
            "box_gap",
        ] {
            intent.remove(field);
        }
        intent.insert(
            "disposed".to_owned(),
            json!({
                "by": "overseer", "id": "d-1", "reason": "cycle record unread", "of": "record",
            }),
        );
        let save = |stored: &Value| std::fs::write(fleet.fleet_path(), stored.to_string()).unwrap();
        save(&stored);
        let unresolved = fleet.close(json!({
            "op": "close-lane", "item": "KEN-1", "delivery": {"pr": {"pr": 8, "repo": "o/r"}},
            "landing": {"disposed": {"by": "overseer", "id": "d-2", "reason": "another delivery", "of": "both"}},
        }));
        assert_eq!(
            unresolved["refusal"]["key"], "held-delivery-unresolved",
            "{unresolved}"
        );
        assert_eq!(fleet.fleet()["intents"], stored["intents"]);
        assert_eq!(fleet.provider_calls(), calls);
        if case == HeldReplay::Legacy {
            stored["intents"][0]["box_check_delivery"] = json!({"repo": "o/r", "pr": 7});
            save(&stored);
        } else {
            retry["recover_close_out"] = json!(true);
            retry["delivery"] = json!({"pr": {"repo": "o/r", "pr": 7}});
            let missing = fleet.close(retry.clone());
            assert_eq!(
                missing["refusal"]["key"], "held-delivery-unresolved",
                "{missing}"
            );
            assert_eq!(fleet.fleet()["intents"], stored["intents"]);
            let remote = fleet.state_dir().join("provider-disk/w/ken-1/tmp");
            let item = support::item_record(&remote, "KEN-1");
            std::fs::create_dir_all(item.parent().unwrap()).unwrap();
            std::fs::write(item, "{}").unwrap();
            let verified = remove_verified_hosted_item_state(
                &fleet,
                &remote,
                Some("o/r#7"),
                Some(REPLACEMENT_ATTEMPT),
            );
            assert_eq!(verified["ok"], true, "{verified}");
        }
    }
    fleet
        .env
        .retain(|(name, _)| name != "LANE_HOST_STUB_CLOSE_STATUS");

    fleet.answer("CLOSE_LINE", "closed=absent item=KEN-1");
    if case != HeldReplay::Recovery {
        for (name, value) in MAIL_UNREACHABLE {
            fleet.answer(name, value);
        }
    }
    if case == HeldReplay::ReceiptChanged {
        let held_lane = fleet.lane("KEN-1");
        replies["repos/o/r/pulls/7"]["body"]["body"] = json!(declaration);
        save_replies(&replies);
        let refused = fleet.close(retry.clone());
        assert_eq!(
            refused["refusal"]["key"], "consumer-notice-unsettled",
            "{refused}"
        );
        assert_eq!(fleet.fleet()["intents"], before);
        assert_eq!(fleet.lane("KEN-1"), held_lane);
        assert!(
            !fleet.provider_calls()[calls.len()..]
                .iter()
                .any(|call| call.starts_with("close "))
        );
        assert!(!fleet.state_dir().join("provider.log.closed").exists());
        replies["repos/o/r/pulls/7"]["body"]["body"] = json!(format!("{declaration}{receipt}"));
        save_replies(&replies);
    }
    let closed = fleet.close(retry);
    let observation = &closed["result"]["observation"];
    assert_eq!(closed["result"]["word"], "closed", "{closed}");
    assert_eq!(
        observation["host_close"], "closed=absent item=KEN-1",
        "{closed}"
    );
    assert_eq!(observation["archive"], archive, "{closed}");
    assert_eq!(observation["mail"], Value::Null, "{closed}");
    let lane = fleet.lane("KEN-1");
    assert_eq!(lane["status"], "done", "{lane}");
    if matches!(case, HeldReplay::Legacy | HeldReplay::Recovery) {
        assert!(
            lane["cycle"].is_null(),
            "the disposed cycle stays absent: {lane}"
        );
        let intent = &closed["result"]["effect"]["report"]["intent"];
        assert_eq!(intent["held_delivery"]["proof"]["key"]["pr"], 7, "{intent}");
        assert_eq!(intent["disposed"]["id"], "d-1", "{intent}");
        assert_eq!(
            intent["close_attempt"], held_intent["close_attempt"],
            "{intent}"
        );
        if case == HeldReplay::Recovery {
            assert!(
                intent["held_delivery"]["proof"]["at"].is_number(),
                "{intent}"
            );
            assert!(
                !fleet
                    .provider_calls()
                    .iter()
                    .any(|call| call.contains("--merged"))
            );
        }
    } else {
        assert_eq!(
            lane["cycle"]["pr"], 7,
            "the repeat's delivery recorded: {lane}"
        );
    }
}

/// A merged hosted lane whose provider no longer answers its mailbox reads
/// fails the mail duty's turn while its record runs; the close that ends
/// it on the provider's `closed=absent`, a stale row still listed, ends
/// those reads, so no failure repeats.
#[test]
fn a_merged_hosted_close_ends_the_mail_duty_failures_of_a_gone_sandbox() {
    use orch_runtime::mailbox::Mailbox;
    use orch_runtime::schedule::Duty;
    use orch_runtime::watch::mail::{Config, MailDuty};
    use orch_runtime::watch::{Baseline, Tick};

    if !isolated_row("a_merged_hosted_close_ends_the_mail_duty_failures_of_a_gone_sandbox") {
        return;
    }
    let mut fleet = Fleet::hosted(4);
    fleet.can_preserve_branch();
    let dir = fleet.state_dir().to_path_buf();
    git_checkout(&dir);
    // The provider's batched read fails, as a gone sandbox's does; its
    // other verbs are the fixture's.
    let reads = dir.join("mail-reads");
    let gone = dir.join("gone-provider");
    write_executable(
        &gone,
        format!(
            "#!/bin/sh\nif [ \"$1\" = read-many ]; then printf '%s\\n' \"$1\" >> '{reads}'; exit 1; fi\nexec '{provider}' \"$@\"\n",
            reads = reads.display(),
            provider = provider(),
        ),
    );
    let mut lane = hosted_lane("KEN-1");
    lane["host"] = json!(gone);
    fleet.write_lanes(vec![lane]);
    fleet.plant_tracker("KEN-1", "completed");
    fleet.answer("HARNESS_STATE", "exited");
    fleet.answer("CLOSE_LINE", "closed=absent item=KEN-1");
    fleet.answer("LIST", "o/r/KEN-1\tstarted\t-\tlane.example");
    let mut duty = MailDuty::new(
        Mailbox::new(lane_mail().into()),
        Config {
            fleet: fleet.fleet_path(),
            common_root: dir.clone(),
            request: dir.join("mail-request"),
            snapshots: dir.join("mail-snapshots"),
            interval: Duration::ZERO,
            mark_repeat: 1,
            unread: Duration::ZERO,
            tracker_asks: false,
        },
    );
    let baseline = Baseline::default();
    let clock = clock::SystemClock;
    let tick = Tick {
        duty: Duty::Mail,
        now: std::time::Instant::now(),
        wall: 1,
        baseline: &baseline,
        clock: &clock,
    };
    let failed = duty.run(&tick).unwrap().failed;
    assert!(
        failed.as_deref().is_some_and(|f| f.contains("item=KEN-1")),
        "{failed:?}"
    );
    let closed = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    assert_eq!(closed["result"]["word"], "closed", "{closed}");
    for _ in 0..2 {
        assert_eq!(duty.run(&tick).unwrap().failed, None);
    }
    assert_eq!(std::fs::read_to_string(reads).unwrap(), "read-many\n");
}

/// A keep asked over a full close whose provider close refused, its dirt
/// since cleaned, is refused `close-kind-differs` naming both kinds: the
/// open full close is not rerun, so its provider close is not asked again
/// and the sandbox stands with the lane running. A park is refused the
/// same; the full close asked again still runs it.
#[test]
fn a_keep_over_a_refused_full_close_is_refused_and_asks_no_provider_close() {
    let mut fleet = Fleet::hosted(4);
    fleet.answer("HARNESS_STATE", "exited");
    fleet.answer("CLOSE_STATUS", "3");
    fleet.write_lanes(vec![hosted_lane("KEN-1")]);
    fleet.plant_tracker("KEN-1", "started");
    let full = json!({"op": "close-lane", "item": "KEN-1"});
    let answer = fleet.close(full.clone());
    assert_eq!(
        answer["result"]["observation"]["host_close"], "refused",
        "{answer}"
    );
    fleet.answer("CLOSE_STATUS", "0");
    let asked = fleet.provider_calls();
    for (mode, kind) in [
        (json!("keep-sandbox"), "keep"),
        (json!({"park": {"pr": 7}}), "park"),
    ] {
        let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1", "mode": mode}));
        assert_eq!(answer["refusal"]["key"], "close-kind-differs", "{answer}");
        let fields = refusal_fields(&answer);
        assert_eq!(
            (fields["open"].as_str(), fields["asked"].as_str()),
            ("full", kind),
            "{answer}"
        );
        assert_eq!(fleet.provider_calls(), asked, "{kind}: no provider call");
        assert_eq!(fleet.lane("KEN-1")["status"], "running", "{kind}");
    }
    let answer = fleet.close(full);
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    assert_eq!(
        fleet.provider_calls().last().map(String::as_str),
        Some("close --item KEN-1"),
        "the full close asked again ran its provider close"
    );
}

/// A merged lane whose item stands in the team's verification state with
/// no open box owes its boxes nothing, by the name the linear package's role
/// mapping gives that state: the close reads the merged body for consumer
/// delivery alone, needs no checklist evidence read, and ends the lane.
#[test]
fn a_merged_item_in_the_teams_renamed_verification_state_closes_with_no_box_work() {
    let mut fleet = Fleet::hosted(4);
    let bin = fleet.state_dir().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh")).unwrap();
    std::fs::write(
        bin.join("gh.json"),
        json!({"repos/o/r/pulls/7": {"body": {"number": 7, "state": "closed", "body": "", "merged_at": "2026-01-29T15:10:00Z"}}, "sign-in": {"stored": "valid"}}).to_string(),
    ).unwrap();
    fleet
        .env
        .push(("PATH".to_owned(), tool_path(&[bin.as_path()])));
    std::fs::write(
        fleet.state_dir().join("workflow-roles.env"),
        "LINEAR_TEAM=kendex\nLINEAR_STATE_VERIFYING=Checking\n",
    )
    .unwrap();
    let reply = json!({
        "issues bulk-get": {"body": {"issues": {"nodes": [
            {"identifier": "KEN-1", "state": {"type": "started"}, "description": "", "children": {"nodes": []}}
        ]}}},
        "graphql BoxItem": {"body": {"issue": {"description": "", "state": {"name": "Checking", "type": "started"}}}},
    });
    std::fs::write(fleet.state_dir().join("linear.json"), reply.to_string()).unwrap();
    fleet.write_lanes(vec![hosted_lane("KEN-1")]);
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    assert_eq!(fleet.lane("KEN-1")["status"], "done", "{answer}");
    assert_eq!(
        fleet
            .lines("bin/gh.log")
            .into_iter()
            .filter(|line| line.contains("pulls/7"))
            .collect::<Vec<_>>(),
        ["api repos/o/r/pulls/7"],
        "the notice read alone is owed"
    );
}

/// A merged hosted lane whose clone left its host closes all the same: the
/// shipped provider over a host holding no clone refuses `status` and
/// `stop` `<verb>-unowned` with status 75 and answers its `close`
/// `closed=absent`, its own word that no sandbox stands, so no `list` is
/// asked. The close checks for a receipt, reports the skipped stop, and
/// archives the item's files before removing them.
#[test]
fn a_hosted_close_over_a_gone_clone_ends_done_with_the_items_files_archived_and_removed() {
    let archive_root = tempfile::tempdir().unwrap();
    let mut fleet = Fleet::ssh(4);
    fleet.env.push((
        "ORCH_ARCHIVE_ROOT".to_owned(),
        archive_root.path().display().to_string(),
    ));
    git_checkout(fleet.state_dir());
    fleet.write_lanes(vec![fleet.ssh_lane("KEN-1")]);
    fleet.plant_tracker("KEN-1", "completed");
    let item_state = plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");
    let held = relative(&item_state);
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    assert_eq!(answer["ok"], true, "{answer}");
    let result = &answer["result"];
    assert_eq!(result["word"], "closed", "{result}");
    assert_eq!(
        result["observation"]["host_close"], "closed=absent item=KEN-1",
        "{result}"
    );
    assert!(
        result["notes"].as_array().unwrap().contains(&json!(
            "stop-skipped item=KEN-1 harness=claude cause=unowned"
        )),
        "{result}"
    );
    assert_eq!(fleet.lane("KEN-1")["status"], "done");
    assert!(
        std::fs::symlink_metadata(&item_state).is_err(),
        "the item's files left"
    );
    let mut tarballs = Vec::new();
    for project in std::fs::read_dir(archive_root.path()).unwrap() {
        let oversee = project.unwrap().path().join("oversee");
        for entry in std::fs::read_dir(oversee).unwrap() {
            tarballs.push(entry.unwrap().path());
        }
    }
    assert_eq!(tarballs.len(), 1, "{tarballs:?}");
    assert!(
        archived(&tarballs[0]).contains(&held),
        "the archive holds {held}"
    );
    assert_eq!(
        fleet.provider_calls(),
        [
            "status --item KEN-1 --harness claude".to_owned(),
            format!(
                "cat --item KEN-1 {}/.git",
                fleet.host().worktree().display()
            ),
            "touch --item KEN-1".to_owned(),
            format!(
                "cat --item KEN-1 {}/tmp/items/KEN-1/workflow-state-KEN-1.json",
                fleet.host().worktree().display()
            ),
            "touch --item KEN-1".to_owned(),
            format!(
                "cat --item KEN-1 {}/tmp/items/KEN-1/close-out.json",
                fleet.host().worktree().display()
            ),
            "touch --item KEN-1".to_owned(),
            "stop --item KEN-1 --harness claude".to_owned(),
            "close --item KEN-1 --preserve-branch".to_owned(),
        ]
    );
}

/// An unmerged hosted lane whose clone left its host closes as an exited
/// one does: the shipped provider's `status-unowned` refusal is no lane to
/// judge, the stop it cannot make is skipped, and the canceled item's files
/// leave before the provider's close answers `closed=absent`.
#[test]
fn an_unmerged_hosted_close_over_a_gone_clone_ends_done_with_the_items_files_removed() {
    let fleet = Fleet::ssh(4);
    let mut unmerged = fleet.ssh_lane("KEN-1");
    unmerged.as_object_mut().unwrap().remove("cycle");
    fleet.write_lanes(vec![unmerged]);
    fleet.plant_tracker("KEN-1", "canceled");
    let item_state = plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    assert_eq!(answer["ok"], true, "{answer}");
    let result = &answer["result"];
    assert_eq!(result["word"], "closed", "{result}");
    assert_eq!(
        result["observation"]["host_close"], "closed=absent item=KEN-1",
        "{result}"
    );
    assert!(
        result["notes"].as_array().unwrap().contains(&json!(
            "stop-skipped item=KEN-1 harness=claude cause=unowned"
        )),
        "{result}"
    );
    assert_eq!(fleet.lane("KEN-1")["status"], "done");
    assert!(
        std::fs::symlink_metadata(&item_state).is_err(),
        "the item's files left"
    );
    assert_eq!(
        fleet.provider_calls(),
        [
            "status --item KEN-1 --harness claude",
            "stop --item KEN-1 --harness claude",
            "close --item KEN-1 --preserve-branch",
        ]
    );
}

/// The item's files leave before the provider's close: a removal that
/// fails holds the close unconfirmed with `item_files` failed, and the
/// shipped provider, which stopped the running lane, is never asked to
/// close; the repeat, the files free to go, runs the close again, removes
/// them and closes the sandbox, no archive root configured.
#[test]
fn a_hosted_close_whose_items_files_cannot_leave_never_asks_the_provider_to_close() {
    let fleet = Fleet::ssh(4);
    let _lane = fleet.host().lead("KEN-1", "claude");
    fleet.write_lanes(vec![fleet.ssh_lane("KEN-1")]);
    fleet.plant_tracker("KEN-1", "completed");
    let held = plant(fleet.state_dir(), "KEN-1.run/stdout.log");
    let run_dir = held.parent().unwrap().to_path_buf();
    std::fs::set_permissions(&run_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    if std::fs::write(run_dir.join("probe"), "x").is_ok() {
        // A process the mode does not bind cannot plant the failure.
        std::fs::set_permissions(&run_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        return;
    }
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    std::fs::set_permissions(&run_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let result = &answer["result"];
    assert_eq!(result["word"], "unconfirmed", "{answer}");
    assert_eq!(result["observation"]["item_files"], "failed", "{result}");
    assert_eq!(fleet.provider_calls(), RUNNING_CLOSE[..2], "no close asked");
    assert_eq!(fleet.lane("KEN-1")["status"], "running");

    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    let result = &answer["result"];
    assert_eq!(result["word"], "closed", "{answer}");
    assert_eq!(
        result["observation"]["host_close"],
        "kept=none",
        "{answer} {:?}",
        fleet.provider_calls()
    );
    assert!(std::fs::symlink_metadata(&held).is_err());
    assert_eq!(fleet.lane("KEN-1")["status"], "done");
}

/// A running hosted lane no pane carries (its kind captures none and none
/// is recorded) is windowless: on an open item with no landed merge the
/// close refuses `pane-missing` and stops nothing; once its merge landed and
/// its worktree left, the lane ends on that ground although its item stays
/// open, its harness stop skipped where the provider answers the worktree
/// removed, the provider's close not `--merged` (the item did not end
/// completed), and the item's files kept.
#[test]
fn a_hosted_lane_whose_merge_landed_and_worktree_left_ends_with_its_items_files_kept() {
    let mut fleet = Fleet::hosted(4);
    fleet.answer("STOP_STATUS", "4");
    fleet.answer(
        "STOP_ERROR",
        "lane-host-ssh: stop-worktree-removed item=KEN-1",
    );
    let mut unmerged = hosted_lane("KEN-1");
    unmerged.as_object_mut().unwrap().remove("cycle");
    fleet.write_lanes(vec![unmerged]);
    fleet.plant_tracker("KEN-1", "started");
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    assert_eq!(answer["refusal"]["key"], "pane-missing", "{answer}");
    assert!(
        !fleet
            .provider_calls()
            .iter()
            .any(|l| l.starts_with("stop ")),
        "a refused close stops nothing: {:?}",
        fleet.provider_calls()
    );

    fleet.write_lanes(vec![hosted_lane("KEN-1")]);
    let item_state = plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    let result = &answer["result"];
    assert_eq!(result["word"], "closed", "{answer}");
    let notes: Vec<&str> = result["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(notes.contains(&"item-files-kept cause=open"), "{notes:?}");
    assert!(
        notes.contains(&"stop-skipped item=KEN-1 harness=claude cause=worktree-removed"),
        "{notes:?}"
    );
    let calls = fleet.provider_calls();
    assert_eq!(calls.last().map(String::as_str), Some("close --item KEN-1"));
    assert!(
        std::fs::symlink_metadata(&item_state).is_ok(),
        "the open item's files stay"
    );
    assert_eq!(fleet.lane("KEN-1")["status"], "done");
    let log = fleet.fleet()["fleet_log"].as_array().unwrap().clone();
    let row = log.iter().rev().find(|r| r["kind"] == "close").unwrap();
    assert_eq!(row["disposition"], "ended", "{row}");
    assert_eq!(row["source"], "worktree-removed", "{row}");
}

fn remove_verified_hosted_item_state(
    fleet: &Fleet,
    state_dir: &Path,
    merged: Option<&str>,
    attempt: Option<&str>,
) -> Value {
    let mut command = isolated();
    if let Some(attempt) = attempt {
        command.env("KENDEX_LANE_ATTEMPT", attempt);
    }
    command
        .current_dir(fleet.state_dir())
        .env("ORCH_ARCHIVE_ROOT", "")
        .arg("--state-dir")
        .arg(state_dir)
        .args(["state", "remove", "--item", "KEN-1"]);
    if let Some(merged) = merged {
        command.args(["--merged", merged]);
    }
    reply(&command.output().unwrap())
}

/// A merged hosted lane whose worktree stands is done once its item's
/// close-out removed the item's live record from the clone the worktree's
/// `.git` names, both read on the provider's disk: with the record
/// standing the close refuses `pane-missing` and stops nothing; with it
/// removed the lane ends on the merge, its harness stopped and the
/// provider's close asked; a record the host cannot read refuses
/// `worktree-read-failed` with the provider's cause, and a read refused at
/// the provider-call bound with every slot held refuses `host-busy`,
/// asking the provider nothing.
#[test]
fn a_merged_hosted_lane_whose_worktree_stands_is_done_once_its_items_record_left_the_clone() {
    const RECORD: &str = "/w/clone/tmp/items/KEN-1/workflow-state-KEN-1.json";
    for (case, close_out, cat_status, refused) in [
        ("record standing", false, None, Some(("pane-missing", None))),
        (
            "record unreadable",
            false,
            Some("1"),
            Some(("worktree-read-failed", Some("cat exit=1"))),
        ),
        (
            "record read capped",
            false,
            Some("held"),
            Some((
                "host-busy",
                Some("cat host-busy count=1 cap=1 verb=cat item=KEN-1"),
            )),
        ),
        ("record removed", true, None, None),
    ] {
        let mut fleet = Fleet::hosted(4);
        let disk = fleet.state_dir().join("provider-disk");
        let worktree = disk.join(REMOTE_ROOT.trim_start_matches('/'));
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            "gitdir: /w/clone/.git/worktrees/ken-1\n",
        )
        .unwrap();
        let record = disk.join(RECORD.trim_start_matches('/'));
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(&record, "{}").unwrap();
        if close_out {
            git_checkout(fleet.state_dir());
            let removed = remove_verified_hosted_item_state(
                &fleet,
                &disk.join("w/clone/tmp"),
                Some("o/r#7"),
                Some(OUTGOING_ATTEMPT),
            );
            assert_eq!(removed["ok"], true, "{case}: {removed}");
        }
        match cat_status {
            Some("held") => {
                let held = hold_host_slots(&fleet.state_dir().join("home"));
                fleet.env.extend(held);
            }
            Some(status) => {
                fleet.answer("CAT_STATUS", status);
                fleet.answer("CAT_PATH", RECORD);
            }
            None => {}
        }
        let mut lane = hosted_lane("KEN-1");
        lane["launch_attempt"] = json!(OUTGOING_ATTEMPT);
        fleet.write_lanes(vec![lane]);
        fleet.plant_tracker("KEN-1", "started");
        let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
        let calls = fleet.provider_calls();
        if cat_status == Some("held") {
            assert!(calls.is_empty(), "{case}: nothing ran: {calls:?}");
        } else {
            assert!(
                calls.contains(&format!("cat --item KEN-1 {RECORD}")),
                "{case}: the record is read in the clone: {calls:?}"
            );
        }
        match refused {
            Some((key, cause)) => {
                assert_eq!(answer["refusal"]["key"], key, "{case}: {answer}");
                if let Some(cause) = cause {
                    let fields = refusal_fields(&answer);
                    assert!(fields["cause"].starts_with(cause), "{case}: {fields:?}");
                }
                assert!(
                    !calls.iter().any(|l| l.starts_with("stop ")),
                    "{case}: a refused close stops nothing: {calls:?}"
                );
                assert_eq!(fleet.lane("KEN-1")["status"], "running", "{case}");
            }
            None => {
                assert_eq!(answer["result"]["word"], "closed", "{case}: {answer}");
                assert!(
                    calls.contains(&"stop --item KEN-1 --harness claude".to_owned()),
                    "{case}: {calls:?}"
                );
                assert_eq!(
                    calls.last().map(String::as_str),
                    Some("close --item KEN-1"),
                    "{case}"
                );
                assert_eq!(fleet.lane("KEN-1")["status"], "done", "{case}");
            }
        }
    }
}

/// A merged hosted lane whose item stays in Verifying, its record in its
/// worktree's `tmp`, the state directory its launch names, closes on one
/// close once merge-pr § 5 step 6 has run there: the close-out takes the
/// record, its lock staying, and the close that follows reads the record
/// gone and ends the lane done, asking no `list` after the provider's
/// close though the provider still lists the sandbox `started` while its
/// teardown runs.
#[test]
fn a_merged_hosted_lane_in_verifying_closes_once_after_its_close_out() {
    let archive_root = tempfile::tempdir().unwrap();
    let mut fleet = Fleet::hosted(4);
    fleet.can_preserve_branch();
    fleet.env.push((
        "ORCH_ARCHIVE_ROOT".to_owned(),
        archive_root.path().display().to_string(),
    ));
    git_checkout(fleet.state_dir());
    let disk = fleet.state_dir().join("provider-disk");
    let worktree = disk.join(REMOTE_ROOT.trim_start_matches('/'));
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(
        worktree.join(".git"),
        "gitdir: /w/clone/.git/worktrees/ken-1\n",
    )
    .unwrap();
    let record = worktree.join("tmp/items/KEN-1/workflow-state-KEN-1.json");
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::fs::write(&record, "{}\n").unwrap();
    let lock = plant(&worktree, "tmp/items/KEN-1/workflow-state-KEN-1.json.lock");
    let mut remove = isolated();
    remove
        .args(["--state-dir", &worktree.join("tmp").display().to_string()])
        .env("KENDEX_LANE_ATTEMPT", OUTGOING_ATTEMPT)
        .args([
            "state",
            "remove",
            "--item",
            "KEN-1",
            "--merged",
            "o/r#7",
            "--archive",
        ])
        .arg(worktree.join("tmp"))
        .current_dir(fleet.state_dir());
    for (name, value) in &fleet.env {
        remove.env(name, value);
    }
    let removed = reply(&remove.output().unwrap());
    assert_eq!(removed["ok"], true, "{removed}");
    assert!(
        std::fs::symlink_metadata(&record).is_err(),
        "the close-out took the record: {removed}"
    );
    assert!(std::fs::symlink_metadata(&lock).is_ok(), "the lock stays");

    fleet.answer("LIST", "o/r/KEN-1\tstarted\t-\tlane.example");
    let mut lane = hosted_lane("KEN-1");
    lane["launch_attempt"] = json!(OUTGOING_ATTEMPT);
    fleet.write_lanes(vec![lane]);
    fleet.plant_tracker("KEN-1", "started");
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    assert_eq!(fleet.lane("KEN-1")["status"], "done");
    assert_eq!(
        fleet.provider_calls().last().map(String::as_str),
        Some("close --item KEN-1")
    );
}

/// The close reads a lane where the watch does: on the tmux server the
/// controller record names before the caller's own. A lane whose pane is an
/// idle shell on the controller's server, its harness ended and the
/// caller's server unreachable, is read exited there and closes, its window
/// closed on that server.
#[test]
fn a_close_reads_its_lane_on_the_controllers_recorded_server() {
    let fleet = Fleet::new(4);
    fleet.init_fleet();
    let dir = tempfile::tempdir().unwrap();
    let controller = Server::start(dir.path(), "fleet");
    let pane = controller.open_window("gh-c", fleet.state_dir(), "bash --norc --noprofile");
    let mut harness = Owned::sleep();
    let start = harness.start();
    end(&mut harness);
    let mut state = fleet.fleet();
    state["controller"] = json!({"server_socket": controller.socket.display().to_string()});
    state["intents"] = json!([]);
    state["lanes"] = json!([{
        "item": "KEN-C", "window": "fleet:gh-c", "harness": "claude",
        "mail_root": fleet.state_dir().display().to_string(), "status": "running",
        "launched_at": "2026-01-29T15:00:00Z", "session_since": "2026-01-29T15:00:00Z",
        "launch": {
            "pane": pane, "server": controller.pid, "server_start": controller.start,
            "pid": harness.pid(), "start": start,
        },
    }]);
    std::fs::write(
        fleet.fleet_path(),
        serde_json::to_string_pretty(&state).unwrap(),
    )
    .unwrap();
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-C"}));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    let intent = &answer["result"]["effect"]["report"]["intent"];
    assert_eq!(intent["close"]["ground"], "exited", "{answer}");
    assert_eq!(fleet.lane("KEN-C")["status"], "done");
    assert!(
        !controller.panes().contains(&pane),
        "the lane's window is closed on the controller's server"
    );
}

/// A standalone close of a retained dead pane settles only the recorded
/// lane. A retry stays settled with the sibling lane and the caller's tmux
/// server, which has the same pane id, still running.
#[test]
fn a_standalone_close_settles_a_retained_dead_pane_and_its_retry() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&dir.path().join("lanes"), "fleet");
    let decoy = Server::start(&dir.path().join("decoy"), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let root = runner.state_dir();
    let target = server.open_window("KEN-DEAD", root, "read line; exit 3");
    let decoy_pane = decoy.open_idle("KEN-DEAD", root);
    assert_eq!(target, decoy_pane, "the decoy must have the same pane id");
    let sibling = server.open_idle("KEN-LIVE", root);
    let sibling_pid = server.pane_pid(&sibling);
    let decoy_pid = decoy.pane_pid(&decoy_pane);

    let launch = |pane: &str, pid| {
        json!({
            "pane": pane, "server": server.pid, "server_start": server.start,
            "pid": pid, "start": start_of(pid),
        })
    };
    let pid = server.pane_pid(&target);
    let mut state = runner.fleet();
    state["controller"] = json!({"server_socket": server.socket});
    state["lanes"] = json!([
        lane("KEN-DEAD", "running", &runner, launch(&target, pid)),
        lane(
            "KEN-LIVE",
            "running",
            &runner,
            launch(&sibling, sibling_pid)
        ),
    ]);
    runner.write_fleet(&state);
    let kept = tmux(
        &server.socket,
        &["set-option", "-w", "-t", &target, "remain-on-exit", "on"],
    );
    assert!(kept.status.success(), "remain-on-exit: {}", stderr(&kept));
    server.send_line(&target, "end");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !server.pane_dead(&target) {
        assert!(Instant::now() < deadline, "the target pane never died");
        std::thread::sleep(Duration::from_millis(20));
    }

    let caller = format!("{},0,0", decoy.socket.display());
    let request = json!({"op": "close-lane", "item": "KEN-DEAD", "mode": "keep-sandbox"});
    let panes_before = server.panes();
    let expected: Vec<_> = panes_before
        .into_iter()
        .filter(|pane| pane != &target)
        .collect();
    let decoy_before = decoy.panes();
    for attempt in ["close", "retry"] {
        let answer = reply(&runner.op_fleet_env(&request, &[("TMUX", &caller)]));
        assert_eq!(answer["ok"], true, "{attempt}: {answer}");
        assert_eq!(answer["result"]["word"], "stopped", "{attempt}: {answer}");
        let state = runner.fleet();
        assert_eq!(state["lanes"][0]["status"], "stopped", "{attempt}: {state}");
        assert_eq!(state["lanes"][1]["status"], "running", "{attempt}: {state}");
        assert_eq!(
            server.panes(),
            expected,
            "{attempt}: only the target closes"
        );
        assert_eq!(decoy.panes(), decoy_before, "{attempt}: decoy panes");
        assert_eq!(
            server.pane_pid(&sibling),
            sibling_pid,
            "{attempt}: sibling pid"
        );
        assert_eq!(
            decoy.pane_pid(&decoy_pane),
            decoy_pid,
            "{attempt}: decoy pid"
        );
        assert!(
            live(sibling_pid) && live(decoy_pid),
            "{attempt}: other processes live"
        );
    }
}

/// `keep-sandbox` on a hosted lane the shipped provider reads exited, its
/// led harness ended, ends the attempt and keeps the sandbox: nothing is
/// stopped or closed through the provider, the record reads stopped with
/// its work kept, its sandbox standing and no park owed.
#[test]
fn a_kept_sandbox_retires_the_attempt_and_asks_the_provider_for_no_stop_or_close() {
    let fleet = Fleet::ssh(4);
    drop(fleet.host().lead("KEN-1", "claude"));
    fleet.write_lanes(vec![fleet.ssh_lane("KEN-1")]);
    fleet.plant_tracker("KEN-1", "started");
    let item_state = plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1", "mode": "keep-sandbox"}));
    let result = &answer["result"];
    assert_eq!(result["word"], "stopped", "{answer}");
    let lane = fleet.lane("KEN-1");
    assert_eq!(lane["status"], "stopped");
    assert_eq!(lane["cycle"], hosted_lane("KEN-1")["cycle"]);
    assert_eq!(lane["sandbox"], "standing", "{lane}");
    assert!(lane.get("park_owed").is_none(), "{lane}");
    assert_eq!(
        fleet.provider_calls(),
        ["status --item KEN-1 --harness claude"]
    );
    assert!(std::fs::symlink_metadata(&item_state).is_ok());
}

#[test]
fn closing_a_stopped_lane_preserves_its_head_and_frees_its_place_despite_overlap() {
    for status in ["stopped", "running"] {
        a_stopped_disk_is_preserved_before_release(status);
    }
}

#[test]
fn an_inferred_pull_keeps_the_approval_gate_and_preserves_a_stopped_writers_tip() {
    if !isolated_row("an_inferred_pull_keeps_the_approval_gate_and_preserves_a_stopped_writers_tip")
    {
        return;
    }
    let mut fleet = Fleet::ssh(2);
    git_checkout(fleet.state_dir());
    let bin = fleet.state_dir().join("bin");
    std::fs::create_dir(&bin).unwrap();
    std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh")).unwrap();
    let mut pull = recovered_pull(7, "other-branch", "o");
    pull["body"]["body"] = json!("Closes KEN-1");
    pull["body"]["head"]["repo"]["owner"]["type"] = json!("Organization");
    std::fs::write(
        bin.join("gh.json"),
        json!({
            "repo view": {"text": "o/r\n"},
            "repos/o/r/pulls?state=closed&head=o%3Aken-1&per_page=100&page=1": {"body": []},
            "search/issues?q=repo%3Ao%2Fr%20is%3Apr%20is%3Amerged%20%22KEN-1%22%20in%3Atitle%2Cbody%20merged%3A%3E%3D2026-01-29T15%3A00%3A00Z&per_page=100&page=1":
                {"body": {"total_count": 1, "incomplete_results": false,
                    "items": [{"number": 7, "pull_request": {}}]}},
            "repos/o/r/pulls/7": pull,
            "graphql number=7 cursor=": merged_timeline(),
            "sign-in": {"stored": "valid"},
        })
        .to_string(),
    )
    .unwrap();
    let tracker = fleet.state_dir().join("tracker");
    write_executable(
        &tracker,
        r#"#!/bin/sh
root=${0%/*}
if [ "$1 $2 ${4-}" = 'issues get --approved-triage-file' ]; then
    if [ -f "$root/approved-complete" ]; then
        printf '%s\n' '{"completion_state":"Done"}'
    else
        printf '%s\n' '{"completion_state":"Verifying"}'
    fi
    exit 0
fi
exec "$root/linear.sh" "$@"
"#,
    );
    fleet.env.extend([
        ("PATH".to_owned(), tool_path(&[bin.as_path()])),
        ("GH_TOKEN".to_owned(), "fixture-token".to_owned()),
        ("ORCH_CONNECTED_REPOS".to_owned(), "O/R".to_owned()),
        (
            "OVERSEE_WATCH_TRACKER".to_owned(),
            tracker.display().to_string(),
        ),
    ]);

    let host = fleet.host();
    drop(host.lead("KEN-1", "claude"));
    let git = |dir: &Path, args: &[&str]| {
        let out = program("git").current_dir(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let worktree = host.worktree();
    std::fs::write(worktree.join("only-tip.txt"), "unpublished lane work\n").unwrap();
    git(&worktree, &["add", "only-tip.txt"]);
    git(
        &worktree,
        &["commit", "-m", "fix(ken-1): keep the unpublished tip"],
    );
    let head = git(&worktree, &["rev-parse", "HEAD"]);
    let branch = git(&worktree, &["branch", "--show-current"]);
    let reference = format!("refs/heads/{branch}");
    assert!(git(&host.source(), &["for-each-ref", &reference]).is_empty());

    let mut lane = fleet.ssh_lane("KEN-1");
    lane["status"] = json!("stopped");
    lane["sandbox"] = json!("standing");
    lane["launch_attempt"] = json!(OUTGOING_ATTEMPT);
    lane["carried"] = json!([{"item": "KEN-2", "tracker": "linear", "at": "2026-01-29T15:05:00Z"}]);
    lane.as_object_mut().unwrap().remove("repo");
    lane.as_object_mut().unwrap().remove("cycle");
    fleet.write_lanes(vec![lane]);
    fleet.plant_tracker("KEN-1", "completed");
    let linear = fleet.state_dir().join("linear.json");
    let mut replies: Value = serde_json::from_slice(&std::fs::read(&linear).unwrap()).unwrap();
    replies["issues bulk-get"]["body"]["issues"]["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "identifier": "KEN-2", "state": {"type": "completed"}, "description": "",
            "children": {"nodes": []}
        }));
    std::fs::write(linear, replies.to_string()).unwrap();
    let mut stored = fleet.fleet();
    stored["triage_decisions"] = json!({"KEN-1": {
        "phase": "verified", "uuid": "triage-issue", "launch": {
            "kind": "approved", "ask": "ask-id", "answer": "answer-id",
            "body": "Approved work", "repo": "o/r", "number": 42,
            "verification": {"actor": "maintainer", "kind": "user", "digest": "a".repeat(64)}
        }
    }});
    std::fs::write(fleet.fleet_path(), stored.to_string()).unwrap();

    let request = json!({"op": "close-lane", "item": "KEN-1"});
    let refused = fleet.close(request.clone());
    assert_eq!(refused["refusal"]["key"], "boxes-unsettled", "{refused}");
    assert_eq!(
        refused["refusal"]["fields"],
        json!([
            ["item", "KEN-1"],
            ["cause", "approved-triage-checklist-open"]
        ]),
        "{refused}"
    );
    assert_eq!(fleet.fleet(), stored);
    assert!(
        !fleet
            .provider_calls()
            .iter()
            .any(|call| call.starts_with("close "))
    );
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), head);

    std::fs::write(fleet.state_dir().join("approved-complete"), "").unwrap();
    let answer = fleet.close(request);
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    let calls = fleet.provider_calls();
    assert!(
        calls
            .iter()
            .any(|call| call == "close --item KEN-1 --preserve-branch"),
        "{calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|call| call.starts_with("close ") && call.contains("--merged")),
        "{calls:?}"
    );
    assert_eq!(git(&host.source(), &["rev-parse", &reference]), head);
    assert!(!worktree.exists());
    let fleet = fleet.fleet();
    let delivery = fleet["fleet_log"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|row| row.get("delivery"))
        .unwrap();
    assert_eq!(
        delivery["key"],
        json!({"kind": "pr", "repo": "o/r", "pr": 7})
    );
    assert_eq!(delivery["carried_items"], json!(["KEN-2"]));
}

// The provider's recorded process group ended in both cases. The watcher
// can route the close before the fleet row changes from Running.
fn a_stopped_disk_is_preserved_before_release(status: &str) {
    let fleet = Fleet::ssh(2);
    let host = fleet.host();
    drop(host.lead("KEN-1", "claude"));
    let worktree = host.worktree();
    let git = |dir: &Path, args: &[&str]| {
        let out = program("git").current_dir(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    std::fs::write(worktree.join("shared.txt"), "stopped lane's only copy\n").unwrap();
    git(&worktree, &["add", "shared.txt"]);
    git(
        &worktree,
        &["commit", "-m", "fix(ken-1): save the shared change"],
    );
    let head = git(&worktree, &["rev-parse", "HEAD"]);
    let branch = git(&worktree, &["branch", "--show-current"]);
    let reference = format!("refs/heads/{branch}");
    assert!(git(&host.source(), &["for-each-ref", &reference]).is_empty());

    let mut stopped = fleet.ssh_lane("KEN-1");
    stopped["status"] = json!(status);
    stopped["sandbox"] = json!("standing");
    stopped["touched"] = json!(["shared.txt"]);
    stopped["cycle"] = json!({"pr": 7, "stamps": {"merged": "2026-01-28T15:00:00Z"}});
    let holder = Owned::sleep();
    let mut running = record("KEN-2", "running", Some(&holder), fleet.state_dir());
    running["repo"] = json!("o/r");
    running["touched"] = json!(["shared.txt"]);
    fleet.write_lanes(vec![stopped, running]);
    fleet.plant_tracker("KEN-1", "started");
    let next = launch("KEN-3", fleet.state_dir());
    if status == "running" {
        assert_eq!(reply(&fleet.op(&next))["refusal"]["key"], "cap-reached");
    }

    let deny_receive = host.source().join(".git/hooks/pre-receive");
    write_executable(&deny_receive, "#!/bin/sh\nexit 1\n");
    let request = json!({"op": "close-lane", "item": "KEN-1"});
    let refused = fleet.close(request.clone());
    assert_eq!(refused["result"]["word"], "unconfirmed", "{refused}");
    assert_eq!(
        refused["result"]["observation"]["host_close"], "refused",
        "{refused}"
    );
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), head);
    assert!(git(&host.source(), &["for-each-ref", &reference]).is_empty());
    if status == "running" {
        assert_eq!(reply(&fleet.op(&next))["refusal"]["key"], "cap-reached");
    }
    std::fs::remove_file(deny_receive).unwrap();

    let answer = fleet.close(request);
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    assert_eq!(git(&host.source(), &["rev-parse", &reference]), head);
    assert!(!worktree.exists());
    assert_eq!(fleet.lane("KEN-1")["status"], "done");
    assert_eq!(fleet.lane("KEN-2")["touched"], json!(["shared.txt"]));
    let admitted = reply(&fleet.op(&next));
    assert_eq!(
        admitted["result"]["persisted"]["report"]["admission"]["occupancy"], 1,
        "{admitted}"
    );
}

/// An overseer can give a hosted read-only lane writing admission when
/// restarting it. Its worktree can then publish the commit already on it.
#[test]
fn a_hosted_relaunch_can_lift_its_read_only_hold_and_publish_existing_work() {
    let item = "KEN-1";
    for (was_read_only, requested, refuses_push) in [
        (true, Some(false), false),
        (true, None, true),
        (true, Some(true), true),
        (false, Some(true), true),
        (false, None, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner::new(&server, "stub-confirm");
        runner.verify = Some(5);
        runner.init_fleet();
        let host = SshHost::new(
            dir.path(),
            &runner.state_dir().join(".agents/skills/orch/scripts"),
            item,
        );
        let git = |dir: &Path, args: &[&str]| {
            let out = program("git").current_dir(dir).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        let promotes = was_read_only && requested == Some(false);
        let old = "docs/old.md";
        let moved = "docs/moved.md";
        if promotes {
            let source = host.source();
            std::fs::create_dir_all(source.join("docs")).unwrap();
            std::fs::write(source.join(old), "Document to move\n").unwrap();
            git(&source, &["add", old]);
            git(&source, &["commit", "-qm", "Add original document"]);
        }
        std::fs::rename(host.tools.join("gh"), host.tools.join("gh-host")).unwrap();
        write_executable(
            &host.tools.join("gh"),
            r#"#!/bin/sh
case "$1 $2" in
  'api repos/o/r/pulls?state=open&per_page=100&page=1') printf '[]\n' ;;
  *) exec "$(dirname "$0")/gh-host" "$@" ;;
esac
"#,
        );
        runner.tools = Some(host.tools.clone());
        let tracker = runner.state_dir().join("linear.sh");
        std::os::unix::fs::symlink(fixtures().join("linear-fixture/linear.sh"), &tracker).unwrap();
        runner.env.extend([
            (
                "OVERSEE_WATCH_TRACKER".to_owned(),
                tracker.display().to_string(),
            ),
            (
                "CHANGE_SCOPE_PATHS_CLI".to_owned(),
                orch_package()
                    .parent()
                    .unwrap()
                    .join("change-scope/scripts/harness-only")
                    .display()
                    .to_string(),
            ),
        ]);
        let checkout = runner.state_dir();
        std::fs::write(checkout.join("setup-token"), "claude-token-row\n").unwrap();
        let mut request = launch_request(item, checkout);
        request["account"] = json!(checkout);
        request["host"] = json!(host.provider());
        request["repo"] = json!(FIXTURE_REPO);
        request["read_only"] = json!(was_read_only);
        let brief = checkout.join("tmp/brief.md");
        let path = "docs/existing.md";
        let first_tier = if promotes {
            "tier=small brief=small cause=fixture production=0 estimate=2 delta=- paths=1\n"
        } else {
            ""
        };
        std::fs::write(&brief, format!("{first_tier}Update `{path}`.\n")).unwrap();
        request["brief_file"] = json!(brief);
        let first = effect_report(&runner.op_fleet(&request));
        assert_eq!(first["intent"]["outcome"], "confirmed", "{first}");

        let worktree = host.worktree();
        std::fs::create_dir_all(worktree.join("docs")).unwrap();
        std::fs::write(worktree.join(path), "Existing work\n").unwrap();
        git(&worktree, &["add", path]);
        if promotes {
            git(&worktree, &["mv", old, moved]);
            std::fs::write(worktree.join("LICENSE"), "Example license\n").unwrap();
            git(&worktree, &["add", "LICENSE"]);
        }
        git(&worktree, &["commit", "-qm", "Existing work"]);
        let head = git(&worktree, &["rev-parse", "HEAD"]);
        let branch = git(&worktree, &["branch", "--show-current"]);
        let branch_ref = format!("refs/heads/{branch}");
        let push =
            json!({"op": "record-push", "mode": "branch", "worktree": worktree, "preserve": true});
        let record_push = || {
            isolated()
                .current_dir(&worktree)
                .env("PATH", tool_path(&[&host.tools]))
                .args(["--state-dir", worktree.join("tmp").to_str().unwrap()])
                .args(["op", "--item", item, "--request-json", &push.to_string()])
                .output()
                .unwrap()
        };
        if was_read_only {
            let before = record_push();
            assert_eq!(reply(&before)["refusal"]["key"], "push-read-only");
        }
        let closed = effect_report(&runner.op_fleet(&retire(item, "restart-recovery", false)));
        assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
        if promotes {
            git(&worktree, &["config", "diff.relative", "true"]);
            git(&worktree, &["config", "diff.ignoreSubmodules", "all"]);
            let range = format!("origin/main...{branch}");
            let paths = git(
                &worktree.join("docs"),
                &[
                    "diff",
                    "--no-relative",
                    "--ignore-submodules=none",
                    "--no-renames",
                    "--name-only",
                    "-z",
                    &range,
                    "--",
                ],
            );
            let saved: Vec<_> = paths.split_terminator('\0').collect();
            assert_eq!(saved, ["LICENSE", path, moved, old]);
            let mut text = String::from(
                "tier=standard brief=start cause=fixture production=0 estimate=3 delta=5 paths=4\n",
            );
            for path in saved {
                let prefix = if path.contains('/') { "" } else { "./" };
                text.push_str(&format!("Saved change to `{prefix}{path}`.\n"));
            }
            std::fs::write(&brief, text).unwrap();
            let mut writing = request.clone();
            writing["read_only"] = json!(false);
            for (field, value) in [
                ("mail_root", json!(worktree)),
                ("kind", json!("claude-cloud")),
            ] {
                let mut moved = writing.clone();
                moved[field] = value;
                assert_eq!(
                    reply(&runner.op_fleet(&moved))["refusal"]["key"],
                    "writing-relaunch-checkout-changed",
                    "{field}"
                );
            }

            let holder = Owned::sleep();
            let mut other = record("KEN-2", "running", Some(&holder), checkout);
            other["repo"] = json!(FIXTURE_REPO);
            let stopped = runner.fleet();
            let mut overlapping = stopped.clone();
            overlapping["lanes"].as_array_mut().unwrap().push(other);
            for held_path in ["LICENSE", moved, old] {
                overlapping["lanes"][1]["touched"] = json!([held_path]);
                runner.write_fleet(&overlapping);
                assert_eq!(
                    reply(&runner.op_fleet(&writing))["refusal"]["key"],
                    "launch-overlap",
                    "{held_path}"
                );
                assert_eq!(runner.fleet(), overlapping);
            }
            runner.write_fleet(&stopped);

            // The same checkout and live, pre-review holder can take a
            // first launch. A promotion must keep its own checkout.
            let mut blocked = overlapping;
            blocked["lanes"][1]["pending_pr"] = Value::Null;
            runner.write_fleet(&blocked);
            std::fs::write(
                checkout.join("linear.json"),
                json!({
                    "issues get": {"body": {
                        "uuid": "uuid-KEN-1", "state": "Todo", "state_type": "unstarted",
                        "blocked_by_launch": ["KEN-2"],
                    }}
                })
                .to_string(),
            )
            .unwrap();
            let mut tracked = writing.clone();
            tracked["tracker"] = json!("linear");
            let answer = reply(&runner.op_fleet(&tracked));
            assert_eq!(answer["refusal"]["key"], "launch-blocked", "{answer}");
            assert_eq!(refusal_fields(&answer)["blockers"], "KEN-2");
            assert_eq!(runner.fleet(), blocked);
            runner.write_fleet(&stopped);

            let narrow = checkout.join("tmp/narrow.md");
            std::fs::write(
                &narrow,
                "tier=micro brief=micro cause=estimate-within-micro production=1 estimate=1 delta=- paths=1\nUpdate `.github/workflows/ci.yml`.\n",
            ).unwrap();
            let mut too_narrow = writing.clone();
            too_narrow["brief_file"] = json!(narrow);
            let answer = reply(&runner.op_fleet(&too_narrow));
            assert_eq!(answer["refusal"]["key"], "tier-narrower", "{answer}");
            assert_eq!(refusal_fields(&answer)["judged"], "standard");
            assert_eq!(runner.fleet(), stopped);

            let provider = host.scripts.join(SSH_PROVIDER);
            let original = provider.with_extension("real");
            let inventory_mode = host.scripts.join("inventory-mode");
            std::fs::rename(&provider, &original).unwrap();
            write_executable(
                &provider,
                format!(
                    r#"#!/bin/sh
case "$1" in
  capabilities) '{original}' "$@" | sed 's/park=none/park=verb/' ;;
  list)
    case "$(cat '{inventory_mode}')" in
      failed) exit 1 ;;
      empty) exit 0 ;;
      busy|listed) printf 'o/r/KEN-1\tstopped\t1h\tlane-o-r-ken-1\n' ;;
      *) exit 2 ;;
    esac ;;
  start)
    case "$(cat '{inventory_mode}')" in
      busy) printf '%s\n' 'lane-host-fixture: host-busy count=1 cap=1 verb=start item=KEN-1' >&2 ;;
      *) printf '%s\n' 'lane-host-fixture: item-unknown item=KEN-1' >&2 ;;
    esac
    exit 1 ;;
  *) exec '{original}' "$@" ;;
esac
"#,
                    original = original.display(),
                    inventory_mode = inventory_mode.display(),
                ),
            );
            let mut held = stopped.clone();
            held["lanes"][0]["in_scope"] = json!(["docs/{old,alias}.md"]);
            runner.write_fleet(&held);
            writing["in_scope"] = json!(["docs/new.md"]);
            let call_count = host.calls().len();
            let assert_read_only = |lane: &Value| {
                for field in ["read_only", "tier", "tier_inputs", "in_scope", "touched"] {
                    assert_eq!(lane[field], held["lanes"][0][field], "{field}");
                }
            };
            std::fs::write(&inventory_mode, "failed").unwrap();
            let failed = effect_report(&runner.op_fleet(&writing));
            assert_eq!(failed["intent"]["outcome"], "failed", "{failed}");
            assert!(
                failed["intent"]["observation"]["cause"]
                    .as_str()
                    .is_some_and(|cause| cause.starts_with("host-list-failed ")),
                "{failed}"
            );
            let after_failure = runner.fleet();
            assert_read_only(&after_failure["lanes"][0]);
            let mut newly_held = after_failure.clone();
            newly_held["lanes"]
                .as_array_mut()
                .unwrap()
                .push(blocked["lanes"][1].clone());
            newly_held["lanes"][1]["touched"] = json!(["LICENSE"]);
            runner.write_fleet(&newly_held);
            assert_eq!(
                reply(&runner.op_fleet(&writing))["refusal"]["key"],
                "launch-overlap"
            );
            runner.write_fleet(&after_failure);

            std::fs::write(&inventory_mode, "busy").unwrap();
            let refused = effect_report(&runner.op_fleet(&writing));
            assert_eq!(refused["intent"]["outcome"], "failed", "{refused}");
            assert!(
                refused["intent"]["observation"]["cause"]
                    .as_str()
                    .is_some_and(|cause| cause.starts_with("host-start-failed ")),
                "{refused}"
            );
            assert_read_only(&runner.fleet()["lanes"][0]);

            for (mode, host_start) in [("empty", Value::Null), ("listed", json!("item-unknown"))] {
                std::fs::write(&inventory_mode, mode).unwrap();
                let absent = effect_report(&runner.op_fleet(&writing));
                assert_eq!(absent["intent"]["outcome"], "failed", "{absent}");
                assert_eq!(
                    absent["intent"]["observation"]["cause"], "writing-relaunch-sandbox-absent",
                    "{absent}"
                );
                assert_eq!(absent["intent"]["observation"]["host_start"], host_start);
                assert_read_only(&runner.fleet()["lanes"][0]);
            }
            assert!(
                host.calls()[call_count..]
                    .iter()
                    .all(|call| !call.contains(" create "))
            );
            std::fs::rename(&original, &provider).unwrap();
        }
        request.as_object_mut().unwrap().remove("read_only");
        if let Some(requested) = requested {
            request["read_only"] = json!(requested);
        }
        if promotes {
            request.as_object_mut().unwrap().remove("repo");
        }
        let again = effect_report(&runner.op_fleet(&request));
        assert_eq!(again["intent"]["outcome"], "confirmed", "{again}");
        assert_eq!(again["lane"]["mail_root"], json!(worktree), "{again}");
        assert_eq!(git(&worktree, &["branch", "--show-current"]), branch);
        assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), head);
        if !was_read_only {
            let fleet = runner.fleet();
            let lane = &fleet["lanes"][0];
            assert!(
                lane["read_only"].is_null() || lane["read_only"] == false,
                "{lane}"
            );
            assert_eq!(lane["touched"], json!([path]), "{lane}");
        }

        let published = record_push();
        let answer = reply(&published);
        if refuses_push {
            assert_eq!(answer["refusal"]["key"], "push-read-only", "{answer}");
            assert!(git(&host.source(), &["for-each-ref", &branch_ref]).is_empty());
        } else {
            assert!(
                published.status.success(),
                "{answer}\n{}",
                stderr(&published)
            );
            assert_eq!(git(&host.source(), &["rev-parse", &branch_ref]), head);
            if promotes {
                assert_eq!(
                    again["lane"]["touched"],
                    json!(["LICENSE", path, moved, old])
                );
                assert_eq!(again["lane"]["tier"], "standard");
                assert_eq!(
                    again["lane"]["tier_inputs"],
                    json!({"estimate": 3, "delta": 5, "paths": 4})
                );
            }
        }
        let closed = effect_report(&runner.op_fleet(&retire(item, "restart-recovery", false)));
        assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    }
}

#[test]
fn ssh_close_releases_a_landed_tip_without_pushing() {
    let fleet = Fleet::ssh(1);
    let host = fleet.host();
    drop(host.lead("KEN-1", "claude"));
    let tree = host.worktree();
    let git = |dir: &Path, args: &[&str]| {
        let out = program("git").current_dir(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let branch = git(&tree, &["branch", "--show-current"]);
    let item_ref = format!("refs/heads/{branch}");
    let head = git(&tree, &["rev-parse", "HEAD"]);
    git(
        &host.source(),
        &["commit", "--allow-empty", "-m", "Advance base"],
    );
    let base = git(&host.source(), &["rev-parse", "refs/heads/main"]);
    assert_ne!(head, base);
    git(
        &host.source(),
        &["merge-base", "--is-ancestor", &head, &base],
    );
    assert!(git(&host.source(), &["for-each-ref", &item_ref]).is_empty());
    write_executable(
        &host.source().join(".git/hooks/pre-receive"),
        "#!/bin/sh\necho 'unexpected provider push' >&2\nexit 1\n",
    );
    let closed = program(host.provider())
        .args(["close", "--item", "KEN-1", "--preserve-branch"])
        .output()
        .unwrap();
    assert!(closed.status.success(), "{}", stderr(&closed));
    let stdout = String::from_utf8(closed.stdout).unwrap();
    let preserved = format!("preserved={head}");
    assert!(stdout.lines().any(|line| line == preserved), "{stdout}");
    assert!(!tree.exists());
    assert!(git(&host.source(), &["for-each-ref", &item_ref]).is_empty());
    assert!(git(&host.clone(), &["for-each-ref", &item_ref]).is_empty());
}

#[test]
fn ssh_close_retries_the_mailbox_join_after_the_worktree_is_removed() {
    let fleet = Fleet::ssh(1);
    let host = fleet.host();
    drop(host.lead("KEN-1", "claude"));
    let worktree = host.worktree();
    let source = worktree.join("tmp/lane-mail/KEN-1");
    let target = host.clone().join("tmp/lane-mail/KEN-1");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(target.join("to-overseer.jsonl")).unwrap();
    let ask = "{\"kind\":\"ask\",\"id\":\"a-held\",\"text\":\"Question\"}\n";
    let reply = "{\"kind\":\"reply\",\"id\":\"r-held\",\"re\":\"a-held\"}\n";
    std::fs::write(source.join("to-overseer.jsonl"), ask).unwrap();
    std::fs::write(source.join("to-lane.jsonl"), reply).unwrap();
    let close = || {
        program(host.provider())
            .args(["close", "--item", "KEN-1", "--preserve-branch"])
            .output()
            .unwrap()
    };
    let first = close();
    assert!(!first.status.success());
    assert!(
        stderr(&first).contains("worktree-lane-mail-kept:"),
        "{}",
        stderr(&first)
    );
    assert!(!worktree.exists());
    assert!(host.clone().join(".git/lane-host-item").exists());
    assert_eq!(
        std::fs::read_to_string(target.join("to-lane.jsonl")).unwrap(),
        reply
    );

    let still_held = close();
    assert!(!still_held.status.success());
    assert!(
        stderr(&still_held).contains("worktree-lane-mail-kept:"),
        "{}",
        stderr(&still_held)
    );
    assert!(host.clone().join(".git/lane-host-item").exists());

    std::fs::remove_dir(target.join("to-overseer.jsonl")).unwrap();
    let recovered = close();
    assert!(recovered.status.success(), "{}", stderr(&recovered));
    assert!(!host.clone().join(".git/lane-host-item").exists());
    assert_eq!(
        std::fs::read_to_string(target.join("to-overseer.jsonl")).unwrap(),
        ask
    );
    assert_eq!(
        std::fs::read_to_string(target.join("to-lane.jsonl")).unwrap(),
        reply
    );
}

#[test]
fn preservation_recovers_the_recorded_rewrite_lease_after_the_base_moves() {
    let fleet = Fleet::ssh(1);
    let host = fleet.host();
    drop(host.lead("KEN-1", "claude"));
    let worktree = host.worktree();
    let git = |dir: &Path, args: &[&str]| {
        let out = program("git").current_dir(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let branch = git(&worktree, &["branch", "--show-current"]);
    let reference = format!("refs/heads/{branch}");
    git(
        &worktree,
        &["commit", "--allow-empty", "-m", "fix(ken-1): lane work"],
    );
    git(&worktree, &["push", "-u", "origin", &reference]);
    let original = git(&worktree, &["rev-parse", "HEAD"]);
    let advance_base = |file: &str| {
        std::fs::write(host.source().join(file), "base work\n").unwrap();
        git(&host.source(), &["add", file]);
        git(&host.source(), &["commit", "-m", "base advances"]);
    };
    advance_base("first-base.txt");
    let pre_push = host.clone().join(".git/hooks/pre-push");
    write_executable(&pre_push, "#!/bin/sh\nexit 1\n");
    let ordinary = program(
        host.clone()
            .join(".agents/skills/worktree/scripts/worktree"),
    )
    .current_dir(host.clone())
    .arg("push")
    .arg(&worktree)
    .output()
    .unwrap();
    assert!(!ordinary.status.success());
    let authorized = git(&worktree, &["rev-parse", "HEAD"]);
    assert_ne!(authorized, original);
    assert_eq!(
        git(
            &worktree,
            &[
                "config",
                "--worktree",
                "--get",
                "kendex-restack.authorizedHead"
            ]
        ),
        authorized
    );
    assert_eq!(git(&host.source(), &["rev-parse", &reference]), original);
    std::fs::remove_file(pre_push).unwrap();
    advance_base("second-base.txt");
    let item_state = isolated()
        .current_dir(&worktree)
        .arg("--state-dir")
        .arg(worktree.join("tmp"))
        .args(["state", "init", "--item", "KEN-1"])
        .output()
        .unwrap();
    assert!(item_state.status.success(), "{}", stderr(&item_state));

    let mut stopped = fleet.ssh_lane("KEN-1");
    stopped["status"] = json!("stopped");
    stopped.as_object_mut().unwrap().remove("cycle");
    fleet.write_lanes(vec![stopped]);
    fleet.plant_tracker("KEN-1", "started");
    let result = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    assert_eq!(result["result"]["word"], "closed", "{result}");
    assert_eq!(git(&host.source(), &["rev-parse", &reference]), authorized);
    assert_eq!(git(&host.clone(), &["rev-parse", &reference]), authorized);
}

/// A Claude cloud session, which nothing here stops: on its tracker's
/// terminal verdict the close ends the record and the item's files, asks
/// no provider (the dispatcher answers the cloud kind's line itself), says
/// the session kept, and writes the cloud close row.
#[test]
fn a_cloud_close_ends_the_record_keeps_the_session_and_writes_its_close_row() {
    let fleet = Fleet::hosted(4);
    fleet.write_lanes(vec![json!({
        "item": "KEN-1", "harness": "claude", "host": "claude-cloud", "kind": "claude-cloud",
        "repo": "o/r", "account": "/a", "session_id": "S1",
        "mail_root": fleet.state_dir().join("no-such-cloud-root").display().to_string(),
        "status": "running", "launched_at": "2026-01-29T15:00:00Z",
        "session_since": "2026-01-29T15:00:00Z",
    })]);
    fleet.plant_tracker("KEN-1", "completed");
    let item_state = plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");
    let refused = fleet.close(json!({"op": "close-lane", "item": "KEN-1", "require_merge": true}));
    assert_eq!(
        refused["refusal"]["key"], "merge-proof-missing",
        "{refused}"
    );
    assert_eq!(fleet.lane("KEN-1")["status"], "running");
    assert!(item_state.exists());

    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    let result = &answer["result"];
    assert_eq!(result["word"], "closed", "{answer}");
    assert!(
        result["notes"]
            .as_array()
            .unwrap()
            .contains(&json!("host-kept kind=claude-cloud session=S1")),
        "{result}"
    );
    assert_eq!(fleet.lane("KEN-1")["status"], "done");
    assert!(std::fs::symlink_metadata(&item_state).is_err());
    assert!(fleet.provider_calls().is_empty());
    let log = fleet.fleet()["fleet_log"].as_array().unwrap().clone();
    assert!(
        log.iter().any(
            |r| r["kind"] == "close" && r["text"] == "cloud lane closed; session=S1 account=/a"
        ),
        "{log:?}"
    );
}

/// A repository under `dir` with a linked worktree on branch `lane` as the
/// cloud launcher makes a `claude-cloud` lane's claim: no file checked out,
/// the index read from `HEAD`, the claim mark in the worktree's own config.
/// (repository, worktree).
fn claim_checkout(dir: &Path) -> (PathBuf, PathBuf) {
    let git = |cwd: &Path, args: &[&str]| {
        let out = program("git").current_dir(cwd).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    };
    let repo = dir.join("repo");
    git(dir, &["init", "-q", "-b", "main", "repo"]);
    std::fs::write(repo.join(".gitignore"), "tmp/\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(
        &repo,
        &[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    );
    let origin = repo.display().to_string();
    git(&repo, &["remote", "add", "origin", &origin]);
    git(&repo, &["fetch", "-q", "origin"]);
    git(&repo, &["remote", "set-head", "origin", "main"]);
    let wt = dir.join("wt");
    let at = wt.display().to_string();
    git(
        &repo,
        &["worktree", "add", "-q", "--no-checkout", &at, "-b", "lane"],
    );
    git(&repo, &["config", "extensions.worktreeConfig", "true"]);
    git(&wt, &["read-tree", "HEAD"]);
    git(
        &wt,
        &[
            "config",
            "--worktree",
            "kendex-worktree.checkoutMode",
            "claim",
        ],
    );
    (repo, wt)
}

/// `keep-sandbox` on a Claude cloud lane whose tracker reads the item
/// completed is refused `keep-refused reason=stop-none` before any effect:
/// nothing here stops a cloud session, so a keep could only take the full
/// close, ending the record with the session live. The item's files and
/// the clean claim worktree stand and the lane runs; the full close asked
/// after releases that worktree and ends the record.
#[test]
fn a_cloud_keep_is_refused_and_leaves_the_items_files_and_its_claim_worktree() {
    let mut fleet = Fleet::hosted(4);
    let (repo, wt) = claim_checkout(fleet.state_dir());
    let worktree = orch_package()
        .parent()
        .unwrap()
        .join("worktree/scripts/worktree");
    fleet
        .env
        .push(("WORKTREE_CLI".to_owned(), worktree.display().to_string()));
    fleet.write_lanes(vec![json!({
        "item": "KEN-1", "harness": "claude", "host": "claude-cloud", "kind": "claude-cloud",
        "repo": "o/r", "account": "/a", "session_id": "S1",
        "mail_root": wt.display().to_string(),
        "status": "running", "launched_at": "2026-01-29T15:00:00Z",
        "session_since": "2026-01-29T15:00:00Z",
    })]);
    fleet.plant_tracker("KEN-1", "completed");
    let item_state = plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");
    let close = |mode: Option<&str>| {
        let mut request = json!({"op": "close-lane", "item": "KEN-1"});
        if let Some(mode) = mode {
            request["mode"] = json!(mode);
        }
        let path = fleet.state_dir().join("request.json");
        std::fs::write(&path, serde_json::to_vec(&request).unwrap()).unwrap();
        reply(&fleet.run_in(
            &repo,
            &["op", "--fleet", "--request", &path.display().to_string()],
        ))
    };
    let answer = close(Some("keep-sandbox"));
    assert_eq!(answer["refusal"]["key"], "keep-refused", "{answer}");
    assert_eq!(refusal_fields(&answer)["reason"], "stop-none", "{answer}");
    assert!(
        std::fs::symlink_metadata(&item_state).is_ok(),
        "the item's files stand"
    );
    assert!(wt.exists(), "the claim worktree stands");
    assert_eq!(fleet.lane("KEN-1")["status"], "running");
    assert_eq!(
        fleet.fleet()["intents"],
        json!([]),
        "no close was persisted"
    );
    let answer = close(None);
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    assert!(!wt.exists(), "the full close released the claim worktree");
    assert!(std::fs::symlink_metadata(&item_state).is_err());
}

/// The identity a close supplies fills a record that left it empty and
/// never overrides one it recorded: a harness the record contradicts is
/// refused `record-invalid` naming both before any read of the host; an
/// absent tracker and repository are written with the close.
#[test]
fn a_close_fills_an_empty_identity_and_refuses_one_the_record_contradicts() {
    let mut fleet = Fleet::hosted(4);
    fleet.answer("HARNESS_STATE", "exited");
    fleet.write_lanes(vec![hosted_lane("KEN-1")]);
    fleet.plant_tracker("KEN-1", "completed");
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1", "harness": "codex"}));
    assert_eq!(answer["refusal"]["key"], "record-invalid", "{answer}");
    let fields = refusal_fields(&answer);
    assert_eq!(
        (
            fields["field"].as_str(),
            fields["recorded"].as_str(),
            fields["option"].as_str()
        ),
        ("harness", "claude", "codex")
    );
    assert!(
        fleet.provider_calls().is_empty(),
        "{:?}",
        fleet.provider_calls()
    );

    let answer = fleet.close(json!({
        "op": "close-lane", "item": "KEN-1", "harness": "claude", "tracker": "linear", "repo": "o/r",
    }));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    let lane = fleet.lane("KEN-1");
    assert_eq!(
        (lane["tracker"].as_str(), lane["repo"].as_str()),
        (Some("linear"), Some("o/r"))
    );

    // GitHub reads a repository's name without case: a record naming `O/R`
    // closes under a request naming `o/r`, its own spelling kept.
    let mut fleet = Fleet::hosted(4);
    fleet.answer("HARNESS_STATE", "exited");
    fleet.write_lanes(vec![with("repo", json!("O/R"))]);
    fleet.plant_tracker("KEN-1", "completed");
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1", "repo": "o/r"}));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    assert_eq!(fleet.lane("KEN-1")["repo"], "O/R");
}

/// A weekly-limit banner dated ahead of every clock these rows run under,
/// a clock-only one, and one in a zone no zoneinfo names.
const DATED_WALL: &str = "  ⎿ \u{a0}You've hit your weekly limit · resets Oct 4, 2099, 6pm (UTC)";
const CLOCK_WALL: &str = "  ⎿ \u{a0}You've hit your session limit · resets 6pm (UTC)";
const ZONELESS_WALL: &str = "  ⎿ \u{a0}You've hit your session limit · resets 6pm (Mars/Olympus)";

/// A limit banner stays on a lane's screen after its window resets. A
/// local Claude lane whose pane shows a usage banner below its last turn,
/// its item ended by its tracker, its account measured by the local listing
/// while the caller's own setting names another host (`ORCH_LANE_HOST`): the
/// wall lifts where the account read under the record's host has room and
/// the banner names no reset ahead, and the lane closes, its harness ended;
/// a dated reset ahead, a zone with no zoneinfo, and an account walled each
/// keep the wall, refused `lane-live state=walled` with the reading's
/// `account=` word and the reset, the harness untouched.
#[test]
fn a_stale_wall_over_an_account_with_room_closes_the_lane() {
    type Case = (
        &'static str,
        &'static str,
        u64,
        Option<(&'static str, Option<&'static str>)>,
    );
    let rows: [Case; 5] = [
        (
            "a clock reset on an account with room",
            CLOCK_WALL,
            20,
            None,
        ),
        // The account is walled on its Opus window alone: the record's
        // Sonnet model has room, which the whole account's reading has not.
        ("a model's own window with room", CLOCK_WALL, 20, None),
        (
            "a dated reset ahead",
            DATED_WALL,
            20,
            Some(("room", Some("2099-10-04T18:00:00Z"))),
        ),
        (
            "a zone with no zoneinfo",
            ZONELESS_WALL,
            20,
            Some(("room", Some("unresolved"))),
        ),
        // A walled account's reading names no reset: the banner is read
        // only once the account has room.
        ("an account walled", DATED_WALL, 100, Some(("walled", None))),
    ];
    for (case, banner, weekly, refused) in rows {
        let mut fleet = Fleet::new(4);
        fleet.init_fleet();
        let state = fleet.state_dir().to_path_buf();
        let server = Server::start(&state, "fleet");
        let now = epoch_now();
        let mut row = listing_row(weekly, now);
        let model = case.starts_with("a model's own window");
        if model {
            row["headroom_pct"] = json!(2);
            row["binding_bucket"] = json!("model");
            row["wall"] = json!(98);
            row["verdict"] = json!("walled");
            row["model_buckets"] = json!([
                {"label": "Opus 5", "pct": 98, "resets_at": clock::iso_utc(now + 4 * 86_400)},
                {"label": "Sonnet 5.5", "pct": 10, "resets_at": clock::iso_utc(now + 4 * 86_400)}
            ]);
        }
        let env = plant_accounts(&state, &state, None, &[row], now);
        fleet.env.extend(env);
        let tracker = state.join("linear.sh");
        std::os::unix::fs::symlink(fixtures().join("linear-fixture/linear.sh"), &tracker).unwrap();
        std::fs::write(
            state.join("linear.json"),
            json!({"issues bulk-get": {"body": {"issues": {"nodes": [
                {"identifier": "KEN-W", "state": {"type": "completed"}, "description": "", "children": {"nodes": []}}
            ]}}}})
            .to_string(),
        )
        .unwrap();
        fleet.env.extend([
            (
                "TMUX".to_owned(),
                format!("{},0,0", server.socket.display()),
            ),
            (
                "OVERSEE_WATCH_TRACKER".to_owned(),
                tracker.display().to_string(),
            ),
            ("ORCH_LANE_HOST".to_owned(), "fleet-vm".to_owned()),
        ]);
        let claude = named_sleep(&state, "claude");
        let screen = state.join("screen.txt");
        std::fs::write(
            &screen,
            format!(
                "⏺ Working through the queue.\n{banner}\nRun /usage-credits to raise it\n❯\u{a0}\n"
            ),
        )
        .unwrap();
        let line = format!("cat {}; exec {} 600", screen.display(), claude.display());
        let pane = server.open_window("gh-w", &state, &format!("bash -c \"{line}\""));
        let identity = await_named(&server, &pane, "claude");
        await_drawn(&server, &pane, "limit");
        let account = state.join("home/.aclaude").display().to_string();
        let mut lane = json!({
            "item": "KEN-W", "window": "fleet:gh-w", "harness": "claude", "account": account,
            "mail_root": state.display().to_string(), "status": "running",
            "launched_at": "2026-01-29T15:00:00Z", "session_since": "2026-01-29T15:00:00Z",
            "launch": {"pane": pane, "server": server.pid, "pid": identity.pid, "start": identity.start},
        });
        if model {
            lane["model"] = json!("claude-sonnet-5-5");
        }
        fleet.write_lanes(vec![lane]);
        let answer = reply(&fleet.op(&json!({"op": "close-lane", "item": "KEN-W"})));
        match refused {
            None => {
                assert_eq!(answer["result"]["word"], "closed", "{case}: {answer}");
                assert_eq!(fleet.lane("KEN-W")["status"], "done", "{case}");
                assert!(!live(identity.pid), "{case}: the harness ended");
            }
            Some((word, resets)) => {
                assert_eq!(answer["refusal"]["key"], "lane-live", "{case}: {answer}");
                let fields = refusal_fields(&answer);
                assert_eq!(
                    (
                        fields["state"].as_str(),
                        fields["account"].as_str(),
                        fields.get("resets").map(String::as_str)
                    ),
                    ("walled", word, resets),
                    "{case}"
                );
                assert_eq!(fleet.lane("KEN-W")["status"], "running", "{case}");
                assert!(live(identity.pid), "{case}: the harness untouched");
            }
        }
    }
}

/// A stale wall on a Copilot lane is weighed as a Claude lane's is: a local
/// Copilot lane whose pane shows a usage banner naming no reset ahead, its
/// item ended by its tracker, its account at room on the local listing,
/// closes, its harness ended.
#[test]
fn a_stale_wall_on_a_copilot_lane_over_an_account_with_room_closes_the_lane() {
    let mut fleet = Fleet::new(4);
    fleet.init_fleet();
    let state = fleet.state_dir().to_path_buf();
    let server = Server::start(&state, "fleet");
    let now = epoch_now();
    let account = state.join("home/.acopilot").display().to_string();
    let mut row = listing_row(20, now);
    row["alias"] = json!("acopilot");
    row["harness"] = json!("copilot");
    row["config_dir"] = json!(account);
    row["pool"] = json!("copilot");
    let env = plant_accounts(&state, &state, None, &[row], now);
    fleet.env.extend(env);
    let tracker = state.join("linear.sh");
    std::os::unix::fs::symlink(fixtures().join("linear-fixture/linear.sh"), &tracker).unwrap();
    std::fs::write(
        state.join("linear.json"),
        json!({"issues bulk-get": {"body": {"issues": {"nodes": [
            {"identifier": "KEN-W", "state": {"type": "completed"}, "description": "", "children": {"nodes": []}}
        ]}}}})
        .to_string(),
    )
    .unwrap();
    fleet.env.extend([
        (
            "TMUX".to_owned(),
            format!("{},0,0", server.socket.display()),
        ),
        (
            "OVERSEE_WATCH_TRACKER".to_owned(),
            tracker.display().to_string(),
        ),
    ]);
    let copilot = named_sleep(&state, "copilot");
    let screen = state.join("screen.txt");
    std::fs::write(
        &screen,
        format!(
            "● Working through the queue.\n{CLOCK_WALL}\n{rule}\n❯ \n{rule}\n",
            rule = "─".repeat(40)
        ),
    )
    .unwrap();
    let line = format!("cat {}; exec {} 600", screen.display(), copilot.display());
    let pane = server.open_window("gh-w", &state, &format!("bash -c \"{line}\""));
    let identity = await_named(&server, &pane, "copilot");
    await_drawn(&server, &pane, "limit");
    fleet.write_lanes(vec![json!({
        "item": "KEN-W", "window": "fleet:gh-w", "harness": "copilot", "account": account,
        "mail_root": state.display().to_string(), "status": "running",
        "launched_at": "2026-01-29T15:00:00Z", "session_since": "2026-01-29T15:00:00Z",
        "launch": {"pane": pane, "server": server.pid, "pid": identity.pid, "start": identity.start},
    })]);
    let answer = reply(&fleet.op(&json!({"op": "close-lane", "item": "KEN-W"})));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    assert_eq!(fleet.lane("KEN-W")["status"], "done");
    assert!(!live(identity.pid), "the harness ended");
}

/// A hosted lane's wall is weighed against its account read under the
/// record's host. A Claude lane on the fixture provider whose captured pane
/// shows a usage banner naming no reset ahead, its item ended by its
/// tracker, its account at room on this machine's listing, while the
/// provider's `accounts` read fails or answers busy: the read is unjudged,
/// the wall kept, refused `lane-live state=walled account=read-failed`, the
/// record running, the provider asked for its accounts and for no stop and
/// no close.
#[test]
fn a_stale_wall_under_a_failed_or_busy_accounts_read_keeps_the_lane_and_stops_nothing() {
    for status in ["1", "69"] {
        let mut fleet = Fleet::verb_pane(&format!(
            "⏺ Working through the queue.\n{CLOCK_WALL}\nRun /usage-credits to raise it\n❯\u{a0}\n"
        ));
        fleet.answer("ACCOUNTS_STATUS", status);
        let state = fleet.state_dir().to_path_buf();
        let now = epoch_now();
        let env = plant_accounts(&state, &state, None, &[listing_row(20, now)], now);
        fleet.env.extend(env);
        let mut lane = without("cycle");
        lane["account"] = json!(state.join("home/.aclaude").display().to_string());
        fleet.write_lanes(vec![lane]);
        fleet.plant_tracker("KEN-1", "completed");
        let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
        let fields = [
            ("item", "KEN-1"),
            ("state", "walled"),
            ("window", "fleet:KEN-1"),
            ("account", "read-failed"),
        ];
        assert_eq!(
            answer,
            json!({
                "protocol": "orch-runtime-v1",
                "ok": false,
                "refusal": {
                    "key": "lane-live",
                    "fields": fields,
                    "text": format!("refused lane-live: {fields:?}"),
                },
            }),
            "{status}"
        );
        assert_eq!(fleet.lane("KEN-1")["status"], "running", "{status}");
        let calls = fleet.provider_calls();
        assert!(calls.iter().any(|c| c == "accounts"), "{status}: {calls:?}");
        assert!(
            !calls
                .iter()
                .any(|c| c.starts_with("stop ") || c.starts_with("close ")),
            "{status}: {calls:?}"
        );
    }
}

/// One close-lane case over a hosted world: the records, the provider's
/// answers, the world's environment, the lane's mailbox on its host (the
/// envelopes its `to-overseer.jsonl` holds, none when empty), a close-out receipt, the
/// tracker's state type (`None`
/// plants no answer), the request, and the provider-call slots under the
/// world's own home bound to one call: every slot held from the start
/// (`Held`), or held by the close itself once the provider answered the
/// verb named (`After`).
struct CloseCase2 {
    name: &'static str,
    lanes: Vec<Value>,
    answers: Vec<(&'static str, &'static str)>,
    env: Vec<(&'static str, &'static str)>,
    mail: &'static str,
    close_out: Option<Value>,
    tracker: Option<&'static str>,
    bulk_refusal: Option<&'static str>,
    request: Value,
    slots: Option<Slots>,
}

#[derive(Clone, Copy)]
enum Slots {
    Held,
    After(&'static str),
}

impl CloseCase2 {
    fn new(name: &'static str, lanes: Vec<Value>) -> CloseCase2 {
        CloseCase2 {
            name,
            lanes,
            answers: Vec::new(),
            env: Vec::new(),
            mail: "",
            close_out: None,
            tracker: Some("completed"),
            bulk_refusal: None,
            request: json!({"op": "close-lane", "item": "KEN-1"}),
            slots: None,
        }
    }

    fn run(&self) -> (Fleet, Value) {
        let mut fleet = Fleet::hosted(4);
        for (name, value) in &self.answers {
            fleet.answer(name, value);
        }
        let home = fleet.state_dir().join("home");
        match self.slots {
            Some(Slots::Held) => fleet.env.extend(hold_host_slots(&home)),
            Some(Slots::After(verb)) => {
                fleet.env.extend(host_slot_bound(&home));
                fleet.answer("HOLD_AFTER", verb);
            }
            None => {}
        }
        for (name, value) in &self.env {
            fleet.env.push(((*name).to_owned(), (*value).to_owned()));
        }
        if !self.mail.is_empty() {
            fleet.disk(MAILBOX, &format!("{}\n", self.mail));
        }
        if let Some(receipt) = &self.close_out {
            fleet.disk(
                "/w/ken-1/tmp/items/KEN-1/close-out.json",
                &receipt.to_string(),
            );
        }
        fleet.write_lanes(self.lanes.clone());
        if let Some(state) = self.tracker {
            fleet.plant_tracker("KEN-1", state);
        }
        if let Some(stderr) = self.bulk_refusal {
            std::fs::write(
                fleet.state_dir().join("linear.json"),
                json!({"issues bulk-get": {"exit": 1, "stderr": stderr}}).to_string(),
            )
            .unwrap();
        }
        plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");
        let answer = fleet.close(self.request.clone());
        (fleet, answer)
    }
}

/// A hosted record with `field` removed.
fn without(field: &str) -> Value {
    let mut lane = hosted_lane("KEN-1");
    lane.as_object_mut().unwrap().remove(field);
    lane
}

/// A hosted record with `field` set to `value`.
fn with(field: &str, value: Value) -> Value {
    let mut lane = hosted_lane("KEN-1");
    lane[field] = value;
    lane
}

/// Every read the close makes before it acts refuses with its key and the
/// fields that name the read, and nothing past the refusal runs: the record
/// stands as it was and the provider's sandbox is never closed.
#[test]
fn a_close_refuses_each_read_that_does_not_answer_by_its_key() {
    let mut cases = vec![
        (
            CloseCase2::new(
                "two records",
                vec![hosted_lane("KEN-1"), hosted_lane("KEN-1")],
            ),
            "lane-duplicate",
            vec![("count", "2")],
        ),
        (
            CloseCase2::new("no mail root", vec![without("mail_root")]),
            "record-invalid",
            vec![("field", "mail_root")],
        ),
        (
            CloseCase2::new("empty mail root", vec![with("mail_root", json!(""))]),
            "record-invalid",
            vec![("field", "mail_root")],
        ),
        (
            CloseCase2::new(
                "unnamed hosted mail root",
                vec![with("mail_root", Value::Null)],
            ),
            "mail-read-failed",
            vec![("cause", "listed=hosted mail-root-unrecorded")],
        ),
        (
            CloseCase2::new("capabilities unread", vec![hosted_lane("KEN-1")]),
            "host-capabilities-unread",
            vec![],
        ),
        (
            CloseCase2::new("mailbox capped", vec![hosted_lane("KEN-1")]),
            "host-busy",
            vec![("step", "mail-read")],
        ),
        (
            CloseCase2::new("no harness", vec![without("harness")]),
            "harness-unsupported",
            vec![("harness", "unknown")],
        ),
        (
            CloseCase2::new("park without a pull request", vec![hosted_lane("KEN-1")]),
            "request-invalid",
            vec![("field", "park")],
        ),
        (
            CloseCase2::new(
                "park of a preparing record",
                vec![with("status", json!("preparing"))],
            ),
            "record-invalid",
            vec![("field", "status"), ("value", "preparing")],
        ),
        (
            CloseCase2::new("worktree unreadable", vec![hosted_lane("KEN-1")]),
            "worktree-read-failed",
            vec![],
        ),
        (
            CloseCase2::new("worktree read capped", vec![hosted_lane("KEN-1")]),
            "host-busy",
            vec![],
        ),
        (
            CloseCase2::new("provider stop refused", vec![hosted_lane("KEN-1")]),
            "stop-failed",
            vec![
                ("cause", "provider"),
                ("status", "1"),
                (
                    "detail",
                    "lane-host-fixture: stop-refused item=KEN-1 fix=retry-stop",
                ),
            ],
        ),
        (
            CloseCase2::new("provider stop busy", vec![hosted_lane("KEN-1")]),
            "stop-failed",
            vec![("cause", "provider"), ("status", "75")],
        ),
        (
            CloseCase2::new("provider stop unparsed", vec![hosted_lane("KEN-1")]),
            "stop-failed",
            vec![("cause", "answer-unparsed")],
        ),
        (
            CloseCase2::new("provider stop capped", vec![hosted_lane("KEN-1")]),
            "host-busy",
            vec![("step", "stop")],
        ),
        (
            // Unmerged: a merged lane whose work left its host closes
            // whatever its screen reads.
            CloseCase2::new("provider status unread", vec![without("cycle")]),
            "lane-live",
            vec![("state", "unjudged")],
        ),
        (
            CloseCase2::new("if-terminal on an open item", vec![hosted_lane("KEN-1")]),
            "item-open",
            vec![],
        ),
        (
            CloseCase2::new(
                "if-terminal with a merge on an open item",
                vec![with("launch_attempt", json!(OUTGOING_ATTEMPT))],
            ),
            "item-open",
            vec![("item", "KEN-1")],
        ),
        (
            CloseCase2::new("tracker unread", vec![hosted_lane("KEN-1")]),
            "tracker-read-failed",
            vec![("cause", "read-failed")],
        ),
        (
            CloseCase2::new(
                "joined tracker batch unread",
                vec![with(
                    "carried",
                    json!([{"item": "KEN-2", "tracker": "linear", "at": "2026-01-29T15:05:00Z"}]),
                )],
            ),
            "tracker-read-failed",
            vec![
                ("items", "KEN-1,KEN-2"),
                ("tracker", "linear"),
                ("source", "derived"),
                ("cause", "read-failed"),
            ],
        ),
        (
            CloseCase2::new("no record", vec![hosted_lane("KEN-2")]),
            "lane-missing",
            vec![("item", "KEN-1")],
        ),
        (
            CloseCase2::new("an unanswered ask", vec![hosted_lane("KEN-1")]),
            "ask-unanswered",
            vec![("ask", "a2")],
        ),
        (
            CloseCase2::new("mailbox unread on an open item", vec![hosted_lane("KEN-1")]),
            "mail-read-failed",
            vec![],
        ),
        (
            CloseCase2::new("a stop word with no arm", vec![hosted_lane("KEN-1")]),
            "host-capabilities-unread",
            vec![],
        ),
        (
            CloseCase2::new(
                "an issue key with no tracker",
                vec![with("item", json!("issue-5"))],
            ),
            "tracker-read-failed",
            vec![("tracker", ""), ("source", "derived")],
        ),
    ];
    for (case, _, _) in &mut cases {
        match case.name {
            "capabilities unread" => case.answers.push(("NO_CAPABILITIES", "1")),
            // The close holds its slot once the provider answered `status`:
            // the mailbox's read on the host meets the bound.
            "mailbox capped" => case.slots = Some(Slots::After("status")),
            "unnamed hosted mail root" => case
                .answers
                .push(("LIST", "o/r/KEN-1\thosted\t-\tlane.example")),
            "park without a pull request" => {
                case.request = json!({"op": "close-lane", "item": "KEN-1", "mode": {"park": {}}});
            }
            "park of a preparing record" => {
                case.request =
                    json!({"op": "close-lane", "item": "KEN-1", "mode": {"park": {"pr": 7}}});
            }
            "worktree unreadable" => {
                case.answers.push(("CAT_STATUS", "1"));
                case.tracker = Some("started");
            }
            "worktree read capped" => {
                case.slots = Some(Slots::Held);
                case.tracker = Some("started");
            }
            // A notice, then the keyed refusal the cause line selects.
            "provider stop refused" => {
                case.answers.push(("STOP_STATUS", "1"));
                case.answers.push((
                    "STOP_ERROR",
                    "lane-host-fixture: stopping item=KEN-1\nlane-host-fixture: stop-refused item=KEN-1 fix=retry-stop",
                ));
            }
            // Status 75 is no lane of the item only beside its own line.
            "provider stop busy" => {
                case.answers.push(("STOP_STATUS", "75"));
                case.answers.push((
                    "STOP_ERROR",
                    "lane-host-ssh: ownership-busy target=lane.example clone=/srv/clone exit=75",
                ));
            }
            "provider stop unparsed" => case.answers.push(("STOP_LINE", "stopped")),
            // A second short slot for the mailbox's reads, the long one the
            // stop takes held.
            "provider stop capped" => {
                case.slots = Some(Slots::After("status"));
                case.env.push(("ORCH_LANE_HOST_SHORT_MAX_CALLS", "2"));
            }
            "provider status unread" => case.answers.push(("PROBE_STATUS", "1")),
            "if-terminal on an open item" => {
                case.tracker = Some("started");
                case.request = json!({"op": "close-lane", "item": "KEN-1", "mode": "if-terminal"});
            }
            "if-terminal with a merge on an open item" => {
                case.tracker = Some("started");
                case.request = json!({
                    "op": "close-lane", "item": "KEN-1", "mode": "if-terminal", "require_merge": true
                });
                case.close_out = Some(json!({
                    "closed_out_at": "2026-01-29T15:20:00Z",
                    "close_out_attempt": OUTGOING_ATTEMPT,
                    "close_out_delivery": {"repo": "o/r", "pr": 7}
                }));
            }
            "tracker unread" => {
                case.tracker = None;
                case.request =
                    json!({"op": "close-lane", "item": "KEN-1", "mode": "terminal-state"});
            }
            "joined tracker batch unread" => {
                // issues bulk-get refuses the batch when a joined ref lookup fails.
                case.tracker = None;
                case.bulk_refusal = Some("linear-http: HTTP 502");
                case.request = json!({
                    "op": "close-lane", "item": "KEN-1", "mode": "if-terminal", "require_merge": true
                });
            }
            // The ask behind a row of another kind is the one that holds.
            "an unanswered ask" => {
                case.mail = "{\"kind\":\"notice\",\"id\":\"n1\"}\n{\"kind\":\"ask\",\"id\":\"a2\"}";
            }
            // An open item's merged lane, its worktree gone, ends on the
            // merge, which an unread mailbox holds while its provider still
            // lists the sandbox.
            // The host answers its probe; the mailbox's file alone fails.
            "mailbox unread on an open item" => {
                case.tracker = Some("started");
                case.answers.extend(&MAIL_UNREACHABLE[..2]);
                case.answers
                    .push(("LIST", "o/r/KEN-1\thosted\t-\tlane.example"));
            }
            // An `issue-N` key names no tracker: the key is a GitHub
            // lane's and may be a Linear lane's.
            "an issue key with no tracker" => {
                case.request =
                    json!({"op": "close-lane", "item": "issue-5", "mode": "terminal-state"});
            }
            "a stop word with no arm" => case.answers.push((
                "CAPABILITIES",
                "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=teleport\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane",
            )),
            _ => {}
        }
    }
    for (case, key, fields) in cases {
        let (fleet, answer) = case.run();
        if case.name.starts_with("provider stop") {
            assert_eq!(
                answer["result"]["word"], "unconfirmed",
                "{}: {answer}",
                case.name
            );
            let stopped = &answer["result"]["observation"]["close_failures"]["stop"];
            assert_eq!(stopped["host_stop"], key, "{}: {answer}", case.name);
            for (field, value) in fields {
                assert_eq!(
                    stopped[field].as_str(),
                    Some(value),
                    "{}: {answer}",
                    case.name
                );
            }
        } else {
            assert_eq!(answer["refusal"]["key"], key, "{}: {answer}", case.name);
            let got = refusal_fields(&answer);
            for (field, value) in fields {
                assert_eq!(
                    got.get(field).map(String::as_str),
                    Some(value),
                    "{}: {answer}",
                    case.name
                );
            }
        }
        let status = case.lanes[0]["status"].clone();
        for lane in fleet.fleet()["lanes"].as_array().unwrap() {
            assert_eq!(lane["status"], status, "{}: the record stands", case.name);
        }
        let calls = fleet.provider_calls();
        if case.bulk_refusal.is_some() {
            assert_eq!(
                fleet.lines("linear.log"),
                ["issues bulk-get KEN-1 KEN-2 --format=raw"]
            );
            assert!(calls.is_empty(), "{}: {calls:?}", case.name);
        }
        assert!(
            !calls
                .iter()
                .any(|c| c.starts_with("close ") || key == "item-open" && c.starts_with("stop ")),
            "{}: {calls:?}",
            case.name,
        );
    }
}

/// The records a close ends by what they already are: a hosted done record
/// answers `closed` after checking its provider's listing for a leftover
/// sandbox; `terminal-state` answers the tracker's word alone, for a record
/// parked on its own ask too, which
/// waits on no pull request; a stopped or parked record's full close on a
/// terminal item is the provider's close alone, with no stop and a stopped
/// one's last mail read from its host before it; a parked record's close,
/// and that of a stopped one owing a park, reads no box; a park or a keep of a parked record answers `parked` and
/// changes nothing; a terminal close whose mailbox read fails on a provider
/// that lists no sandbox for the item ends the record with no provider
/// call, `host-absent`.
#[test]
fn a_close_answers_a_record_by_what_it_already_is() {
    let parked = json!({"repo": "o/r", "pr": 7, "head": "h2", "at": "2026-01-29T16:00:00Z"});
    let mut parked_lane = with("status", json!("parked"));
    parked_lane["parked"] = parked.clone();
    let mut ask_parked = with("status", json!("parked"));
    ask_parked["parked"] =
        json!({"repo": "o/r", "head": "h2", "at": "2026-01-29T16:00:00Z", "ask": "a1"});
    let mut owes_park = with("status", json!("stopped"));
    owes_park["sandbox"] = json!("standing");
    owes_park["park_owed"] = json!({"pr": 7, "head": "h2"});
    let mut rows = vec![
        (
            CloseCase2::new("ask parked, terminal state", vec![ask_parked]),
            "state",
            "parked",
            vec![],
        ),
        (
            CloseCase2::new("done", vec![with("status", json!("done"))]),
            "closed",
            "done",
            vec!["list"],
        ),
        (
            CloseCase2::new("terminal state", vec![hosted_lane("KEN-1")]),
            "state",
            "running",
            vec![],
        ),
        (
            CloseCase2::new("stopped", vec![with("status", json!("stopped"))]),
            "closed",
            "done",
            vec!["list", "close --item KEN-1"],
        ),
        (
            CloseCase2::new("stopped, park owed", vec![owes_park]),
            "closed",
            "done",
            vec!["list", "close --item KEN-1"],
        ),
        (
            CloseCase2::new("parked", vec![parked_lane.clone()]),
            "closed",
            "done",
            vec!["close --item KEN-1"],
        ),
        (
            CloseCase2::new("parked, park asked", vec![parked_lane.clone()]),
            "parked",
            "parked",
            vec![],
        ),
        (
            CloseCase2::new("parked, keep asked", vec![parked_lane]),
            "parked",
            "parked",
            vec![],
        ),
        (
            CloseCase2::new("host absent", vec![hosted_lane("KEN-1")]),
            "closed",
            "done",
            vec!["status --item KEN-1 --harness claude", "list"],
        ),
        // An exited harness reads no ask: none can reach the session.
        (
            CloseCase2::new("exited holding an ask", vec![hosted_lane("KEN-1")]),
            "closed",
            "done",
            vec![
                "status --item KEN-1 --harness claude",
                "list",
                "close --item KEN-1",
            ],
        ),
    ];
    for (case, _, _, _) in &mut rows {
        match case.name {
            "terminal state" | "ask parked, terminal state" => {
                case.request =
                    json!({"op": "close-lane", "item": "KEN-1", "mode": "terminal-state"});
            }
            "parked, park asked" => {
                case.request =
                    json!({"op": "close-lane", "item": "KEN-1", "mode": {"park": {"pr": 7}}});
            }
            "parked, keep asked" => {
                case.request = json!({"op": "close-lane", "item": "KEN-1", "mode": "keep-sandbox"});
            }
            "host absent" => {
                case.answers.extend(MAIL_UNREACHABLE);
                case.answers
                    .push(("LIST", "lane.example:/srv/other/ken-9\tbusy"));
            }
            "exited holding an ask" => {
                case.answers.push(("HARNESS_STATE", "exited"));
                case.mail = ASK_A1;
            }
            // A stopped sandbox's provider refuses every read.
            "stopped, park owed" => {
                case.answers.extend([
                    ("CAT_STATUS", "4"),
                    ("CAT_STATE", "stopped"),
                    ("TOUCH_STATUS", "4"),
                ]);
                case.mail = LAST_NOTICE;
            }
            _ => {}
        }
    }
    for (case, word, status, calls) in rows {
        let (fleet, answer) = case.run();
        assert_eq!(answer["result"]["word"], word, "{}: {answer}", case.name);
        assert_eq!(fleet.lane("KEN-1")["status"], status, "{}", case.name);
        assert_eq!(fleet.provider_calls(), calls, "{}", case.name);
        // The item's files leave with a close that ends the item, the done
        // record's an earlier close's to have taken.
        let item_state = support::item_record(fleet.state_dir(), "KEN-1");
        assert_eq!(
            std::fs::symlink_metadata(&item_state).is_ok(),
            !matches!(
                case.name,
                "stopped"
                    | "stopped, park owed"
                    | "parked"
                    | "host absent"
                    | "exited holding an ask"
            ),
            "{}: the item's files",
            case.name
        );
        match case.name {
            "terminal state" | "ask parked, terminal state" => {
                assert_eq!(answer["result"]["state"], "completed", "{}", case.name);
            }
            "stopped" => assert!(
                fleet
                    .mail_log()
                    .contains(&format!("cat --item KEN-1 {MAILBOX}")),
                "stopped: its last mail read from its host: {:?}",
                fleet.mail_log()
            ),
            "parked" | "stopped, park owed" => {
                assert!(
                    fleet.mail_log().is_empty(),
                    "{}: no mailbox read: {:?}",
                    case.name,
                    fleet.mail_log()
                );
                assert_eq!(
                    answer["result"]["observation"]["mail"],
                    Value::Null,
                    "{}: {answer}",
                    case.name
                );
            }
            "parked, park asked" | "parked, keep asked" => {
                assert_eq!(fleet.lane("KEN-1")["parked"], parked, "{}", case.name);
            }
            "host absent" => assert!(
                answer["result"]["notes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|n| n.as_str().is_some_and(|n| n.starts_with("host-absent "))),
                "{answer}"
            ),
            _ => {}
        }
    }
}

/// close-lane reads Linear's state type `duplicate` as it reads `canceled`:
/// on a parked record `terminal-state` answers `canceled`, and `if-terminal`
/// closes the lane with the same provider calls a canceled item's close makes.
#[test]
fn close_lane_reads_a_duplicate_item_as_a_canceled_one() {
    let mut parked = with("status", json!("parked"));
    parked["parked"] =
        json!({"repo": "o/r", "head": "h2", "at": "2026-01-29T16:00:00Z", "ask": "a1"});
    let mut closes = Vec::new();
    for kind in ["canceled", "duplicate"] {
        let mut state = CloseCase2::new("terminal state", vec![parked.clone()]);
        state.tracker = Some(kind);
        state.request = json!({"op": "close-lane", "item": "KEN-1", "mode": "terminal-state"});
        let (_, answer) = state.run();
        assert_eq!(answer["result"]["word"], "state", "{kind}: {answer}");
        assert_eq!(answer["result"]["state"], "canceled", "{kind}: {answer}");
        let mut close = CloseCase2::new("if terminal", vec![parked.clone()]);
        close.tracker = Some(kind);
        close.request = json!({"op": "close-lane", "item": "KEN-1", "mode": "if-terminal"});
        let (fleet, answer) = close.run();
        assert_eq!(answer["result"]["word"], "closed", "{kind}: {answer}");
        assert_eq!(fleet.lane("KEN-1")["status"], "done", "{kind}");
        closes.push(fleet.provider_calls());
    }
    assert_eq!(closes[0], closes[1], "the same close for both");
}

#[test]
fn a_full_close_replays_supersession_on_the_moved_issue() {
    let fleet = Fleet::hosted(4);
    let mut lane = hosted_lane("OLD-7");
    lane["status"] = json!("parked");
    fleet.write_lanes(vec![lane]);
    std::fs::write(
        fleet.state_dir().join("linear.json"),
        json!({
            "issues bulk-get": {"body": {
                "refs": {"OLD-7": "KEN-4"},
                "issues": {"nodes": [{
                    "identifier": "KEN-4",
                    "state": {"type": "completed"},
                    "description": "**Supersedes**:\n- KEN-2 (at-completion): Replaced scope"
                }]}
            }},
            "graphql BoxItem": {"body": {"issue": {"description": "", "state": {"name": "Done", "type": "completed"}}}},
            "issues complete": {"body": {"success": true, "identifier": "KEN-4", "state": "Done"}}
        })
        .to_string(),
    )
    .unwrap();

    let answer = fleet.close(json!({"op": "close-lane", "item": "OLD-7"}));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    assert_eq!(fleet.lane("OLD-7")["status"], "done");
    let calls = fleet.lines("linear.log");
    let item_calls: Vec<_> = calls
        .iter()
        .filter(|line| line.starts_with("issues "))
        .map(String::as_str)
        .collect();
    assert_eq!(
        item_calls,
        [
            "issues bulk-get OLD-7 --format=raw",
            "issues complete KEN-4 --retry-supersession"
        ]
    );
}

#[test]
fn a_full_close_of_a_reading_lane_skips_linear() {
    const ITEM: &str = "verify-KEN-4-box-1";
    let fleet = Fleet::hosted(4);
    let mut lane = hosted_lane(ITEM);
    lane["status"] = json!("parked");
    fleet.write_lanes(vec![lane]);

    let answer = fleet.close(json!({"op": "close-lane", "item": ITEM}));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    assert_eq!(fleet.lane(ITEM)["status"], "done");
    assert_eq!(fleet.lines("linear.log"), Vec::<String>::new());
}

/// The lane's one open ask, as the mailbox's `pending` lists it.
const ASK_A1: &str = r#"{"kind":"ask","id":"a1"}"#;

/// The pull request a park of KEN-1 reads on `o/r` (number 7, or a
/// dependency's), open, armed and clean on the lane's head and branch.
fn park_pull() -> Value {
    json!({"state": "OPEN", "headRefOid": "h2", "headRefName": "ken-1",
        "autoMergeRequest": {"enabledAt": "2026-01-29T16:00:00Z"}, "mergeStateStatus": "CLEAN",
        "isInMergeQueue": false, "mergeQueueEntry": null})
}

impl Fleet {
    /// A hosted world a park of KEN-1 is judged in: the lane's linked
    /// worktree on the provider's disk at head `h2` on `ken-1`, pushed to
    /// `origin`, with its clean status file, the `gh` fixture first on `PATH` answering the
    /// pull requests planted, and the github package's reducer, which reads
    /// pull request 7 of `o/r` approved and armed with no open thread.
    fn park_world() -> Fleet {
        let mut fleet = Fleet::hosted(4);
        let bin = fleet.state_dir().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh")).unwrap();
        std::fs::write(bin.join("gh.json"), "{}").unwrap();
        let reducer = real_github_script(&bin.join("pr-watch"), "pr-watch.sh");
        fleet.plant_reducer_pull(reducer_pull(7, REDUCER_HEAD, "APPROVED", true, 0));
        fleet.env.extend([
            ("PATH".to_owned(), tool_path(&[bin.as_path()])),
            (
                "OVERSEE_WATCH_PR_WATCH".to_owned(),
                reducer.display().to_string(),
            ),
        ]);
        fleet.disk("/w/ken-1/.git", "gitdir: /w/main/.git/worktrees/ken-1\n");
        fleet.disk(
            "/w/main/.git/worktrees/ken-1/HEAD",
            "ref: refs/heads/ken-1\n",
        );
        fleet.disk("/w/main/.git/refs/heads/ken-1", "h2\n");
        fleet.disk("/w/main/.git/refs/remotes/origin/ken-1", "h2\n");
        fleet.disk(
            "/w/ken-1/tmp/park-status.json",
            r#"{"head":"h2","branch":"ken-1","porcelain":"","at":"2026-01-29T16:00:00Z"}"#,
        );
        fleet.plant_pull(7, park_pull());
        fleet
    }

    /// A file on the provider's disk at `path`; `None` removes it.
    fn disk(&self, path: &str, text: &str) {
        let at = self
            .state_dir()
            .join("provider-disk")
            .join(path.trim_start_matches('/'));
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }

    fn undisk(&self, path: &str) {
        std::fs::remove_file(
            self.state_dir()
                .join("provider-disk")
                .join(path.trim_start_matches('/')),
        )
        .unwrap();
    }

    /// Pull request `number`'s GraphQL answer, the `pullRequest` node.
    fn plant_pull(&self, number: u64, pull: Value) {
        let path = self.state_dir().join("bin/gh.json");
        let mut map: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        map[format!("graphql number={number} cursor=")] =
            json!({"body": {"data": {"repository": {"pullRequest": pull}}}});
        std::fs::write(path, map.to_string()).unwrap();
    }

    /// `pull` of `o/r` as GitHub answers the reducer's read of it by number.
    fn plant_reducer_pull(&self, pull: Value) {
        let path = self.state_dir().join("bin/gh.json");
        let mut map: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let mut repository = reducer_repository("o/r", Value::Null);
        repository["pullRequest"] = pull;
        map["graphql pulls owner=o name=r"] = json!({"body": {"data": {"repository": repository}}});
        std::fs::write(path, map.to_string()).unwrap();
    }
}

/// The head the reducer reads on pull request 7: GitHub's forty hex digits,
/// which the reducer binds its lines to.
const REDUCER_HEAD: &str = "abcdef0123456789abcdef0123456789abcdef01";

/// A park is admitted by its pull request or by the lane's own oldest open
/// ask, judged before anything is signalled: the provider's sandbox check,
/// the ask it names the open one (a pull request's park refuses any open
/// ask `ask-unanswered`), the pull request open on the
/// lane's own head and branch (read through the provider's `cat`, loose or
/// packed, else the item's recorded branch), a head read there named by the
/// sandbox's `origin` remote-tracking ref, its clean status file bound to
/// that head, the queue or an armed and clean merge, and the reducer silent
/// on it; a dependency park reads the dependency in its own repository,
/// which the fleet must watch, and none of the lane's own checks. Each
/// refusal names its reason and stops nothing; an admitted park stops the
/// harness through the provider, then the sandbox, and records the park; a
/// sandbox stop that fails leaves the record stopped with its sandbox
/// standing and the park owed.
#[test]
fn a_park_is_judged_before_anything_is_signalled() {
    let park = |pr: Value| json!({"op": "close-lane", "item": "KEN-1", "mode": {"park": pr}});
    type Setup = fn(&mut Fleet);
    let rows: Vec<(&str, Value, Setup, Option<&str>)> = vec![
        ("armed and clean", park(json!({"pr": 7})), |_| {}, None),
        (
            "in the queue",
            park(json!({"pr": 7})),
            |f| {
                let mut pull = park_pull();
                pull["autoMergeRequest"] = Value::Null;
                pull["mergeStateStatus"] = json!("BLOCKED");
                pull["isInMergeQueue"] = json!(true);
                f.plant_pull(7, pull);
            },
            None,
        ),
        (
            "packed head",
            park(json!({"pr": 7})),
            |f| {
                f.undisk("/w/main/.git/refs/heads/ken-1");
                f.disk(
                    "/w/main/.git/packed-refs",
                    "# pack-refs\nh2 refs/heads/ken-1\n",
                );
            },
            None,
        ),
        (
            "recorded branch",
            park(json!({"pr": 7})),
            |f| {
                f.answer("CAT_PATH", "/w/main/.git/worktrees/ken-1/HEAD");
                f.answer("CAT_STATUS", "1");
                std::fs::write(
                    support::item_record(f.state_dir(), "KEN-1"),
                    r#"{"version":1,"issue_id":"KEN-1","branch":"ken-1"}"#,
                )
                .unwrap();
            },
            None,
        ),
        (
            "no sandbox pair",
            park(json!({"pr": 7})),
            |f| f.answer("SANDBOX_STATUS", "2"),
            Some("provider-unsupported"),
        ),
        (
            "not open",
            park(json!({"pr": 7})),
            |f| {
                let mut pull = park_pull();
                pull["state"] = json!("MERGED");
                f.plant_pull(7, pull);
            },
            Some("pr-not-open"),
        ),
        (
            "pull unread",
            park(json!({"pr": 8})),
            |_| {},
            Some("pr-read-failed"),
        ),
        (
            "another branch",
            park(json!({"pr": 7})),
            |f| {
                let mut pull = park_pull();
                pull["headRefName"] = json!("ken-1-old");
                f.plant_pull(7, pull);
            },
            Some("pr-branch-mismatch"),
        ),
        (
            "another head",
            park(json!({"pr": 7})),
            |f| {
                let mut pull = park_pull();
                pull["headRefOid"] = json!("h1");
                f.plant_pull(7, pull);
            },
            Some("pr-head-mismatch"),
        ),
        (
            "no head nor recorded branch",
            park(json!({"pr": 7})),
            |f| f.undisk("/w/ken-1/.git"),
            Some("worktree-unread"),
        ),
        (
            "no clean status",
            hold_request(),
            |f| f.undisk("/w/ken-1/tmp/park-status.json"),
            Some("clean-status-unread"),
        ),
        (
            "unreadable clean status",
            hold_request(),
            |f| {
                f.answer("CAT_PATH", "/w/ken-1/tmp/park-status.json");
                f.answer("CAT_STATUS", "4");
                f.answer("CAT_STATE", "stopped");
            },
            Some("clean-status-unread"),
        ),
        (
            "a dirty status",
            park(json!({"pr": 7})),
            |f| {
                f.disk(
            "/w/ken-1/tmp/park-status.json",
            r#"{"head":"h2","branch":"ken-1","porcelain":" M src/x.rs","at":"2026-01-29T16:00:00Z"}"#,
        )
            },
            Some("clean-status-invalid"),
        ),
        (
            "unarmed",
            park(json!({"pr": 7})),
            |f| {
                let mut pull = park_pull();
                pull["autoMergeRequest"] = Value::Null;
                f.plant_pull(7, pull);
            },
            Some("not-armed"),
        ),
        (
            "not clean",
            park(json!({"pr": 7})),
            |f| {
                let mut pull = park_pull();
                pull["mergeStateStatus"] = json!("BLOCKED");
                f.plant_pull(7, pull);
            },
            Some("merge-state"),
        ),
        (
            "the reducer's attention",
            park(json!({"pr": 7})),
            |f| f.plant_reducer_pull(reducer_pull(7, REDUCER_HEAD, "APPROVED", true, 1)),
            Some("attention"),
        ),
        (
            "no reducer",
            park(json!({"pr": 7})),
            |f| {
                let gone = f.state_dir().join("no-such-reducer").display().to_string();
                f.env.push(("OVERSEE_WATCH_PR_WATCH".to_owned(), gone));
            },
            Some("reducer-missing"),
        ),
        (
            "a dependency unwatched",
            park(json!({"until_pr": 9, "until_repo": "Other/Repo"})),
            |_| {},
            Some("repo-unwatched"),
        ),
        (
            "a watched dependency",
            park(json!({"until_pr": 9, "until_repo": "Other/Repo"})),
            |f| {
                f.env
                    .push(("ORCH_CONNECTED_REPOS".to_owned(), "other/repo".to_owned()));
                let mut pull = park_pull();
                pull["headRefName"] = json!("theirs");
                pull["headRefOid"] = json!("t9");
                pull["autoMergeRequest"] = Value::Null;
                f.plant_pull(9, pull);
            },
            None,
        ),
        // A dependency park reads the lane's own head: the item's recorded
        // branch, which a queue park falls back on, names none.
        (
            "a dependency, no worktree",
            park(json!({"until_pr": 9, "until_repo": "o/r"})),
            |f| {
                f.undisk("/w/ken-1/.git");
                std::fs::write(
                    support::item_record(f.state_dir(), "KEN-1"),
                    r#"{"version":1,"issue_id":"KEN-1","branch":"ken-1"}"#,
                )
                .unwrap();
                f.plant_pull(9, park_pull());
            },
            Some("worktree-unread"),
        ),
        // A head its sandbox's remote-tracking ref does not name would be
        // stranded with the agent that can push it stopped.
        (
            "a dependency, head unpushed",
            park(json!({"until_pr": 9, "until_repo": "o/r"})),
            |f| {
                f.disk("/w/main/.git/refs/remotes/origin/ken-1", "h1\n");
                f.plant_pull(9, park_pull());
            },
            Some("unpushed"),
        ),
        (
            "a dependency, no remote branch",
            park(json!({"until_pr": 9, "until_repo": "o/r"})),
            |f| {
                f.undisk("/w/main/.git/refs/remotes/origin/ken-1");
                f.plant_pull(9, park_pull());
            },
            Some("unpushed"),
        ),
        (
            "the sandbox stop refused",
            park(json!({"pr": 7})),
            |f| f.answer("SANDBOX_STOP_STATUS", "1"),
            Some("park-failed"),
        ),
        // A park on the lane's own open ask reads no pull request; one
        // naming another ask, and a pull request's park beside an open ask,
        // stop nothing.
        (
            "an ask park on the open ask",
            park(json!({"ask": "a1"})),
            |f| f.disk(MAILBOX, &format!("{ASK_A1}\n")),
            None,
        ),
        (
            "an ask park on another ask",
            park(json!({"ask": "a2"})),
            |f| f.disk(MAILBOX, &format!("{ASK_A1}\n")),
            Some("ask-not-open"),
        ),
        (
            "a pull request's park beside an open ask",
            park(json!({"pr": 7})),
            |f| f.disk(MAILBOX, &format!("{ASK_A1}\n")),
            Some("ask-unanswered"),
        ),
    ];
    for (case, request, setup, refused) in rows {
        let mut fleet = Fleet::park_world();
        setup(&mut fleet);
        fleet.write_lanes(vec![with("repo", json!("o/r"))]);
        fleet.plant_tracker("KEN-1", "started");
        let answer = fleet.close(request);
        let calls = fleet.provider_calls();
        let stopped = calls.iter().any(|c| c.starts_with("stop "));
        match refused {
            None => {
                assert_eq!(answer["result"]["word"], "parked", "{case}: {answer}");
                let lane = fleet.lane("KEN-1");
                assert_eq!(lane["status"], "parked", "{case}");
                assert_eq!(lane["parked"]["head"], "h2", "{case}: {lane}");
                assert!(lane.get("sandbox").is_none(), "{case}: {lane}");
                assert!(lane.get("park_owed").is_none(), "{case}: {lane}");
                if case == "a watched dependency" {
                    assert_eq!(lane["parked"]["until_repo"], "other/repo", "{case}: {lane}");
                }
                if case == "an ask park on the open ask" {
                    assert_eq!(lane["parked"]["ask"], "a1", "{case}: {lane}");
                    assert!(lane["parked"].get("pr").is_none(), "{case}: {lane}");
                }
                let check = calls
                    .iter()
                    .position(|c| c.starts_with("stop-sandbox --check "))
                    .unwrap();
                let stop = calls.iter().position(|c| c.starts_with("stop ")).unwrap();
                let sandbox = calls
                    .iter()
                    .position(|c| c == "stop-sandbox --item KEN-1")
                    .unwrap();
                assert!(check < stop && stop < sandbox, "{case}: {calls:?}");
            }
            Some("park-failed") => {
                assert_eq!(answer["refusal"]["key"], "park-failed", "{case}: {answer}");
                let lane = fleet.lane("KEN-1");
                assert_eq!(lane["status"], "stopped", "{case}");
                assert_eq!(lane["sandbox"], "standing", "{case}: {lane}");
                assert_eq!(
                    lane["park_owed"],
                    json!({"pr": 7, "head": "h2"}),
                    "{case}: {lane}"
                );
            }
            Some("ask-unanswered") => {
                assert_eq!(
                    answer["refusal"]["key"], "ask-unanswered",
                    "{case}: {answer}"
                );
                assert!(!stopped, "{case}: nothing is signalled: {calls:?}");
                assert_eq!(fleet.lane("KEN-1")["status"], "running", "{case}");
            }
            Some(reason) => {
                assert_eq!(answer["refusal"]["key"], "park-refused", "{case}: {answer}");
                let fields = refusal_fields(&answer);
                assert_eq!(fields["reason"], reason, "{case}: {answer}");
                let expected_cause = match case {
                    "no clean status" => Some("missing /w/ken-1/tmp/park-status.json"),
                    "unreadable clean status" => {
                        Some("cat exit=4 lane-stopped item=KEN-1 state=stopped verb=cat")
                    }
                    _ => None,
                };
                if let Some(cause) = expected_cause {
                    assert_eq!(
                        fields.get("cause").map(String::as_str),
                        Some(cause),
                        "{case}: {answer}"
                    );
                }
                if reason == "attention" {
                    assert_eq!(fields["kinds"], "threads-open", "{case}: {answer}");
                }
                if reason == "unpushed" {
                    let remote = if case.ends_with("no remote branch") {
                        "absent"
                    } else {
                        "h1"
                    };
                    assert_eq!(fields["head"], "h2", "{case}: {answer}");
                    assert_eq!(fields["remote"], remote, "{case}: {answer}");
                }
                if reason == "ask-not-open" {
                    assert_eq!(fields["ask"], "a2", "{case}: {answer}");
                    assert_eq!(fields["open"], "a1", "{case}: {answer}");
                }
                assert!(!stopped, "{case}: nothing is signalled: {calls:?}");
                assert_eq!(fleet.lane("KEN-1")["status"], "running", "{case}");
            }
        }
    }
}

/// A park asked of a stopped record writes the park owed before its sandbox
/// stop: a kept sandbox whose stop the provider refuses as still stopping
/// (no `sandbox-stopped` line) stays stopped and standing with the park
/// owed; the same park asked again over a sandbox already down, answered
/// by its `sandbox-stopped` line, parks and clears both marks.
#[test]
fn a_park_of_a_kept_sandbox_whose_stop_fails_stays_owed_until_a_park_confirms() {
    let mut fleet = Fleet::park_world();
    let mut kept = with("repo", json!("o/r"));
    kept["status"] = json!("stopped");
    kept["sandbox"] = json!("standing");
    fleet.write_lanes(vec![kept]);
    fleet.plant_tracker("KEN-1", "started");
    let park = json!({"op": "close-lane", "item": "KEN-1", "mode": {"park": {"pr": 7}}});
    fleet.answer("SANDBOX_STOP_STATUS", "3");
    let refused = fleet.close(park.clone());
    assert_eq!(refused["refusal"]["key"], "park-failed", "{refused}");
    let fields = refused["refusal"]["fields"].as_array().unwrap();
    for field in [
        json!(["session", "ended"]),
        json!(["status", "stopped"]),
        json!(["park", "owed"]),
    ] {
        assert!(fields.contains(&field), "{refused}");
    }
    let lane = fleet.lane("KEN-1");
    assert_eq!(lane["status"], "stopped", "{lane}");
    assert_eq!(lane["sandbox"], "standing", "{lane}");
    assert_eq!(lane["park_owed"], json!({"pr": 7, "head": "h2"}), "{lane}");
    fleet
        .env
        .retain(|(name, _)| name != "LANE_HOST_STUB_SANDBOX_STOP_STATUS");
    let parked = fleet.close(park);
    assert_eq!(parked["result"]["word"], "parked", "{parked}");
    let lane = fleet.lane("KEN-1");
    assert_eq!(lane["status"], "parked", "{lane}");
    assert!(lane.get("park_owed").is_none(), "{lane}");
    assert!(lane.get("sandbox").is_none(), "{lane}");
}

/// A park a stopped record owes is confirmed by its provider's sandbox stop
/// alone: over a sandbox already down, whose provider refuses every `cat`,
/// `touch` and mailbox read, the owed park asks none of them nor the stop's
/// check. It reads GitHub again, so a pull request merged, or moved to
/// another head, while the park is owed refuses with nothing stopped; once
/// the stop confirms, the record parks on the head judged when the park was
/// first asked; a park owed on the lane's own ask parks the same way. A park
/// naming another wait is not owed and is judged in full, so it is refused
/// at its mailbox read.
#[test]
fn an_owed_park_over_a_sandbox_already_down_is_confirmed_by_the_providers_stop_alone() {
    let mut fleet = Fleet::park_world();
    fleet.write_lanes(vec![with("repo", json!("o/r"))]);
    fleet.plant_tracker("KEN-1", "started");
    let park = json!({"op": "close-lane", "item": "KEN-1", "mode": {"park": {"pr": 7}}});
    let owed = json!({"pr": 7, "head": "h2"});
    let sandbox_stops = |fleet: &Fleet| {
        fleet
            .provider_calls()
            .iter()
            .filter(|c| *c == "stop-sandbox --item KEN-1")
            .count()
    };
    // A running lane's park whose sandbox stop the provider refuses as
    // still stopping.
    fleet.answer("SANDBOX_STOP_STATUS", "1");
    let refused = fleet.close(park.clone());
    assert_eq!(refused["refusal"]["key"], "park-failed", "{refused}");
    let lane = fleet.lane("KEN-1");
    assert_eq!(lane["status"], "stopped", "{lane}");
    assert_eq!(lane["sandbox"], "standing", "{lane}");
    assert_eq!(lane["park_owed"], owed, "{lane}");
    let provider_from = fleet.provider_calls().len();
    let mail_from = fleet.mail_log().len();
    // The provider's answers over a sandbox already down: each `cat`
    // refused `lane-stopped` with exit 4, its `touch` probe the same, the
    // mailbox's host read refused; its check answers.
    fleet.answer("CAT_STATUS", "4");
    fleet.answer("CAT_STATE", "stopped");
    fleet.answer("TOUCH_STATUS", "4");
    let stopping = fleet.close(park.clone());
    assert_eq!(stopping["refusal"]["key"], "park-failed", "{stopping}");
    assert_eq!(fleet.lane("KEN-1")["park_owed"], owed);
    let mail = fleet.mail_log();
    assert!(mail[mail_from..].is_empty(), "{mail:?}");
    let other = fleet.close(json!({"op": "close-lane", "item": "KEN-1",
        "mode": {"park": {"until_pr": 9, "until_repo": "o/r"}}}));
    assert_eq!(other["refusal"]["key"], "mail-read-failed", "{other}");
    assert_eq!(fleet.lane("KEN-1")["park_owed"], owed);
    let mail_from = fleet.mail_log().len();
    let stops = sandbox_stops(&fleet);
    for (field, value, reason) in [
        ("state", json!("MERGED"), "pr-not-open"),
        ("headRefOid", json!("h1"), "pr-head-mismatch"),
    ] {
        let mut pull = park_pull();
        pull[field] = value;
        fleet.plant_pull(7, pull);
        let answer = fleet.close(park.clone());
        assert_eq!(
            answer["refusal"]["key"], "park-refused",
            "{reason}: {answer}"
        );
        let fields = refusal_fields(&answer);
        assert_eq!(fields["reason"], reason, "{answer}");
        if reason == "pr-head-mismatch" {
            assert_eq!(fields["branch-source"], "park-owed", "{answer}");
        }
        assert_eq!(fleet.lane("KEN-1")["park_owed"], owed, "{reason}");
        assert_eq!(sandbox_stops(&fleet), stops, "{reason}: nothing is stopped");
    }
    fleet.plant_pull(7, park_pull());
    fleet
        .env
        .retain(|(name, _)| name != "LANE_HOST_STUB_SANDBOX_STOP_STATUS");
    let parked = fleet.close(park);
    assert_eq!(parked["result"]["word"], "parked", "{parked}");
    let lane = fleet.lane("KEN-1");
    assert_eq!(lane["status"], "parked", "{lane}");
    assert_eq!(lane["parked"]["head"], "h2", "{lane}");
    assert!(lane.get("park_owed").is_none(), "{lane}");
    assert!(lane.get("sandbox").is_none(), "{lane}");
    // A park owed on the lane's own ask, its mark as its judge wrote it:
    // the ask was read then, so the down mailbox is not read again.
    let mut asking = with("repo", json!("o/r"));
    asking["status"] = json!("stopped");
    asking["sandbox"] = json!("standing");
    asking["park_owed"] = json!({"ask": "a1", "head": "h2"});
    fleet.write_lanes(vec![asking]);
    let parked =
        fleet.close(json!({"op": "close-lane", "item": "KEN-1", "mode": {"park": {"ask": "a1"}}}));
    assert_eq!(parked["result"]["word"], "parked", "{parked}");
    let lane = fleet.lane("KEN-1");
    assert_eq!(lane["parked"]["ask"], "a1", "{lane}");
    assert_eq!(lane["parked"]["head"], "h2", "{lane}");
    assert!(lane.get("park_owed").is_none(), "{lane}");
    let calls = fleet.provider_calls();
    assert!(
        !calls[provider_from..].iter().any(|c| c.starts_with("cat ")
            || c.starts_with("touch ")
            || c.starts_with("stop-sandbox --check ")),
        "{calls:?}"
    );
    let mail = fleet.mail_log();
    assert!(mail[mail_from..].is_empty(), "{mail:?}");
}

/// A park of a record that names no repository is judged in the fleet's
/// own: with gh naming none in the project, a project whose origin names no
/// GitHub repository refuses `repo-unresolved` and signals nothing, and one
/// whose origin names `o/r` on github.com parks against `o/r`.
#[test]
fn a_park_of_a_record_naming_no_repository_reads_the_fleets_own() {
    let fleet = Fleet::park_world();
    let project = fleet.state_dir();
    let git = |args: &[&str]| {
        let out = program("git")
            .arg("-C")
            .arg(project)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    };
    git(&["init", "-q", "-b", "main", "."]);
    git(&["remote", "add", "origin", "https://gitlab.example/g/r"]);
    fleet.write_lanes(vec![{
        let mut lane = hosted_lane("KEN-1");
        lane.as_object_mut().unwrap().remove("repo");
        lane
    }]);
    fleet.plant_tracker("KEN-1", "started");
    let park = json!({"op": "close-lane", "item": "KEN-1", "mode": {"park": {"pr": 7}}});
    let answer = fleet.close(park.clone());
    assert_eq!(answer["refusal"]["key"], "park-refused", "{answer}");
    assert_eq!(
        refusal_fields(&answer)["reason"],
        "repo-unresolved",
        "{answer}"
    );
    let calls = fleet.provider_calls();
    assert!(!calls.iter().any(|c| c.starts_with("stop ")), "{calls:?}");
    assert_eq!(fleet.lane("KEN-1")["status"], "running");
    git(&["remote", "set-url", "origin", "git@github.com:o/r.git"]);
    let answer = fleet.close(park);
    assert_eq!(answer["result"]["word"], "parked", "{answer}");
    assert_eq!(fleet.lane("KEN-1")["parked"]["repo"], "o/r");
}

/// A provider can report Pi exited while delegated panes still need its stop.
#[test]
fn a_park_stops_the_sandbox_and_records_parked() {
    for (case, status, harness, state, expected_stop) in [
        ("stopped", "stopped", "claude", "running", None),
        (
            "running",
            "running",
            "claude",
            "running",
            Some("stop --item KEN-1 --harness claude"),
        ),
        ("exited", "running", "claude", "exited", None),
        (
            "exited Pi",
            "running",
            "pi",
            "exited",
            Some("stop --item KEN-1 --harness pi"),
        ),
    ] {
        let mut fleet = Fleet::park_world();
        fleet.answer("HARNESS_STATE", state);
        if expected_stop.is_some() {
            fleet.answer("STOP_LINE", "stopped item=KEN-1 processes=0");
        }
        fleet.write_lanes(vec![{
            let mut lane = with("repo", json!("o/r"));
            lane["status"] = json!(status);
            lane["harness"] = json!(harness);
            lane
        }]);
        fleet.plant_tracker("KEN-1", "started");
        let answer =
            fleet.close(json!({"op": "close-lane", "item": "KEN-1", "mode": {"park": {"pr": 7}}}));
        assert_eq!(answer["result"]["word"], "parked", "{case}: {answer}");
        assert_eq!(fleet.lane("KEN-1")["status"], "parked", "{case}");
        let calls = fleet.provider_calls();
        let sandbox_stops: Vec<_> = calls
            .iter()
            .enumerate()
            .filter_map(|(position, call)| {
                (call == "stop-sandbox --item KEN-1").then_some(position)
            })
            .collect();
        assert_eq!(sandbox_stops.len(), 1, "{case}: {calls:?}");
        assert!(
            !calls.iter().any(|call| call.starts_with("close --")),
            "{case}: {calls:?}"
        );
        let harness_stop = calls
            .iter()
            .enumerate()
            .find(|(_, c)| c.starts_with("stop --"));
        assert_eq!(
            harness_stop.map(|(_, c)| c.as_str()),
            expected_stop,
            "{case}: {calls:?}"
        );
        if let Some((position, _)) = harness_stop {
            assert!(position < sandbox_stops[0], "{case}: {calls:?}");
        }
    }
}

#[test]
fn a_queue_park_refuses_a_stash_until_it_is_gone() {
    const STASH: &str = "0123456789abcdef0123456789abcdef01234567";
    for (path, contents) in [
        ("/w/main/.git/refs/stash", format!("{STASH}\n")),
        (
            "/w/main/.git/packed-refs",
            format!("# pack-refs with: peeled fully-peeled sorted\n{STASH} refs/stash\n"),
        ),
    ] {
        let fleet = Fleet::park_world();
        fleet.write_lanes(vec![with("repo", json!("o/r"))]);
        fleet.plant_tracker("KEN-1", "started");
        fleet.disk(path, &contents);
        let park = json!({"op": "close-lane", "item": "KEN-1", "mode": {"park": {"pr": 7}}});

        let before = fleet.lane("KEN-1");
        let refused = fleet.close(park.clone());
        assert_eq!(
            refused["refusal"]["key"], "park-refused",
            "{path}: {refused}"
        );
        let fields = refusal_fields(&refused);
        assert_eq!(fields["reason"], "unpushed", "{path}: {refused}");
        assert_eq!(fields["stash"], STASH, "{path}: {refused}");
        assert_eq!(fleet.lane("KEN-1"), before);
        assert!(
            !fleet
                .provider_calls()
                .iter()
                .any(|c| c.starts_with("stop ") || c == "stop-sandbox --item KEN-1")
        );

        fleet.undisk(path);
        let parked = fleet.close(park);
        assert_eq!(parked["result"]["word"], "parked", "{path}: {parked}");
        assert_eq!(fleet.lane("KEN-1")["status"], "parked");
    }
}

#[test]
fn a_queue_park_refuses_unread_stash_evidence_with_a_recorded_branch() {
    for (path, cat_status, touch_status) in [
        ("/w/ken-1/.git", "1", "0"),
        ("/w/main/.git/refs/stash", "1", "0"),
        ("/w/main/.git/refs/stash", "2", "1"),
        ("/w/main/.git/packed-refs", "1", "0"),
    ] {
        let mut fleet = Fleet::park_world();
        fleet.write_lanes(vec![with("repo", json!("o/r"))]);
        fleet.plant_tracker("KEN-1", "started");
        std::fs::write(
            support::item_record(fleet.state_dir(), "KEN-1"),
            r#"{"version":1,"issue_id":"KEN-1","branch":"ken-1"}"#,
        )
        .unwrap();
        fleet.answer("CAT_PATH", path);
        fleet.answer("CAT_STATUS", cat_status);
        fleet.answer("TOUCH_STATUS", touch_status);
        let before = fleet.lane("KEN-1");
        let answer =
            fleet.close(json!({"op": "close-lane", "item": "KEN-1", "mode": {"park": {"pr": 7}}}));
        assert_eq!(answer["refusal"]["key"], "park-refused", "{path}: {answer}");
        assert_eq!(
            refusal_fields(&answer)["reason"],
            "worktree-unread",
            "{path}: {answer}"
        );
        assert_eq!(fleet.lane("KEN-1"), before);
        assert!(
            !fleet
                .provider_calls()
                .iter()
                .any(|c| c.starts_with("stop ") || c == "stop-sandbox --item KEN-1")
        );
    }
}

fn hold_request() -> Value {
    json!({"op": "close-lane", "item": "KEN-1", "mode": {"park": {"hold": true}}})
}

fn held_lane() -> Value {
    let mut lane = without("cycle");
    lane["tracker"] = json!("linear");
    lane
}

/// A hold releases compute while keeping the item and its work on disk.
#[test]
fn a_hold_park_stops_the_sandbox_and_records_parked_without_a_pull_read() {
    for status in ["running", "stopped"] {
        let mut fleet = Fleet::park_world();
        fleet.answer("CAPABILITIES", VERB_PANE_LINE);
        let capture = fleet.state_dir().join("idle-screen");
        std::fs::write(
            &capture,
            "❯ do the thing\n● Done.\n\n❯\u{a0}\n  ? for shortcuts\n",
        )
        .unwrap();
        let state = fleet.state_dir().join("harness-state");
        std::fs::write(&state, "running\n").unwrap();
        fleet.answer("CAPTURE_FILE", &capture.display().to_string());
        fleet.answer("HARNESS_STATE_FILE", &state.display().to_string());
        fleet.answer("STOP_ENDS", "1");
        let mut lane = held_lane();
        lane["status"] = json!(status);
        fleet.write_lanes(vec![lane]);
        fleet.plant_tracker("KEN-1", "unstarted");
        let item = item_record(fleet.state_dir(), "KEN-1");
        let work = r#"{"version":1,"issue_id":"KEN-1","stage":"hold","note":"keep this work"}"#;
        std::fs::write(&item, work).unwrap();
        let answer = fleet.close(hold_request());
        assert_eq!(answer["result"]["word"], "parked", "{status}: {answer}");
        let lane = fleet.lane("KEN-1");
        assert_eq!(lane["status"], "parked", "{lane}");
        assert_eq!(lane["parked"]["hold"], true, "{lane}");
        assert_eq!(lane["parked"]["head"], "h2", "{lane}");
        for key in ["pr", "until_pr", "ask"] {
            assert!(lane["parked"].get(key).is_none(), "{lane}");
        }
        assert_eq!(std::fs::read_to_string(item).unwrap(), work);
        assert!(lane.get("sandbox").is_none(), "{lane}");
        assert!(lane.get("park_owed").is_none(), "{lane}");
        let calls = fleet.provider_calls();
        assert!(
            calls.iter().any(|c| c == "stop-sandbox --item KEN-1"),
            "{calls:?}"
        );
        assert_eq!(fleet.lines("bin/gh.log"), Vec::<String>::new());
    }
}

#[test]
fn a_hold_park_refuses_an_open_ask_without_signalling() {
    for state in ["running", "stopped", "exited"] {
        let mut fleet = Fleet::park_world();
        let mut lane = held_lane();
        if state == "stopped" {
            lane["status"] = json!("stopped");
        } else {
            fleet.answer("HARNESS_STATE", state);
        }
        fleet.write_lanes(vec![lane]);
        fleet.disk(MAILBOX, &format!("{ASK_A1}\n"));
        let before = fleet.lane("KEN-1");
        let answer = fleet.close(hold_request());
        assert_eq!(
            answer["refusal"]["key"], "ask-unanswered",
            "{state}: {answer}"
        );
        assert_eq!(refusal_fields(&answer)["ask"], "a1", "{answer}");
        assert_eq!(fleet.lane("KEN-1"), before);
        assert!(
            !fleet
                .provider_calls()
                .iter()
                .any(|c| c.starts_with("stop ") || c == "stop-sandbox --item KEN-1")
        );
        let mailbox = fleet
            .state_dir()
            .join("provider-disk")
            .join(MAILBOX.trim_start_matches('/'));
        assert_eq!(
            std::fs::read_to_string(mailbox).unwrap(),
            format!("{ASK_A1}\n")
        );
    }
}

#[test]
fn a_hold_park_refuses_dirty_or_unpushed_work_without_signalling() {
    for reason in ["clean-status-invalid", "unpushed"] {
        let fleet = Fleet::park_world();
        fleet.write_lanes(vec![held_lane()]);
        if reason == "unpushed" {
            fleet.disk("/w/main/.git/refs/remotes/origin/ken-1", "h1\n");
        } else {
            fleet.disk("/w/ken-1/tmp/park-status.json", r#"{"head":"h2","branch":"ken-1","porcelain":" M src/x.rs","at":"2026-01-29T16:00:00Z"}"#);
        }
        let before = fleet.lane("KEN-1");
        let answer = fleet.close(hold_request());
        assert_eq!(
            answer["refusal"]["key"], "park-refused",
            "{reason}: {answer}"
        );
        assert_eq!(refusal_fields(&answer)["reason"], reason, "{answer}");
        assert_eq!(fleet.lane("KEN-1"), before);
        assert!(
            !fleet
                .provider_calls()
                .iter()
                .any(|c| c.starts_with("stop ") || c == "stop-sandbox --item KEN-1")
        );
    }
}

#[test]
fn a_hold_park_on_a_local_lane_refuses_local() {
    let fleet = Fleet::park_world();
    let mut lane = held_lane();
    lane.as_object_mut().unwrap().remove("host");
    lane["kind"] = json!("local");
    fleet.write_lanes(vec![lane]);
    let answer = fleet.close(hold_request());
    assert_eq!(answer["refusal"]["key"], "park-refused", "{answer}");
    assert_eq!(refusal_fields(&answer)["reason"], "local", "{answer}");
    assert_eq!(fleet.lane("KEN-1")["status"], "running");
    assert!(fleet.provider_calls().is_empty());
}

#[test]
fn a_hold_is_the_only_zero_wait_park_and_cannot_name_a_wait() {
    let fleet = Fleet::park_world();
    fleet.write_lanes(vec![held_lane()]);
    for wait in [
        json!({}),
        json!({"hold": false}),
        json!({"hold": true, "pr": 7}),
        json!({"hold": true, "until_pr": 9}),
        json!({"hold": true, "until_repo": "o/r"}),
        json!({"hold": true, "ask": "a1"}),
    ] {
        let answer = fleet.close(json!({"op":"close-lane", "item":"KEN-1", "mode":{"park":wait}}));
        assert_eq!(
            answer["refusal"]["key"], "request-invalid",
            "{wait}: {answer}"
        );
    }
    assert!(fleet.provider_calls().is_empty());
}

#[test]
fn a_retained_hold_is_valid_but_an_empty_retained_wait_is_invalid() {
    for hold in [
        Some(json!(true)),
        Some(json!(false)),
        Some(json!("true")),
        None,
    ] {
        let fleet = Fleet::park_world();
        let mut lane = held_lane();
        lane["status"] = json!("parked");
        lane["parked"] = json!({"repo":"o/r", "head":"h2", "at":"2026-01-29T16:00:00Z"});
        if let Some(value) = &hold {
            lane["parked"]["hold"] = value.clone();
        }
        fleet.write_lanes(vec![lane]);
        fleet.plant_tracker("KEN-1", "unstarted");
        let answer =
            fleet.close(json!({"op":"close-lane", "item":"KEN-1", "mode":"terminal-state"}));
        if hold == Some(json!(true)) {
            assert_eq!(answer["result"]["state"], "open", "{answer}");
        } else {
            assert_eq!(answer["refusal"]["key"], "tracker-read-failed", "{answer}");
            assert_eq!(
                refusal_fields(&answer)["cause"],
                "parked-record-invalid",
                "{answer}"
            );
        }
        assert!(fleet.provider_calls().is_empty());
        assert!(fleet.lines("bin/gh.log").is_empty());
    }
}

#[test]
fn a_hold_owed_after_a_failed_sandbox_stop_keeps_its_hold() {
    let mut fleet = Fleet::park_world();
    let mut lane = held_lane();
    lane["status"] = json!("stopped");
    fleet.write_lanes(vec![lane]);
    fleet.answer("SANDBOX_STOP_STATUS", "1");
    let answer = fleet.close(hold_request());
    assert_eq!(answer["refusal"]["key"], "park-failed", "{answer}");
    assert_eq!(
        fleet.lane("KEN-1")["park_owed"],
        json!({"hold":true, "head":"h2"})
    );
    fleet.answer("SANDBOX_STOP_STATUS", "0");
    let answer = fleet.close(hold_request());
    assert_eq!(answer["result"]["word"], "parked", "{answer}");
    assert_eq!(fleet.lane("KEN-1")["parked"]["hold"], true);
}

/// The real watch completes its park, observation, mail and wake passes
/// over a hold without starting its sandbox or sending to its session.
#[test]
fn a_watch_pass_over_a_hold_park_wakes_nothing() {
    use orch_runtime::schedule::Duty;
    use orch_runtime::watch::{Baseline, Paths};
    use std::process::Stdio;
    use std::time::Instant;

    let fleet = Fleet::park_world();
    let mut lane = held_lane();
    lane["status"] = json!("stopped");
    fleet.write_lanes(vec![lane]);
    let answer = fleet.close(hold_request());
    assert_eq!(answer["result"]["word"], "parked", "{answer}");
    let before = fleet.lane("KEN-1");
    let calls_before = fleet.provider_calls();
    let bin = fleet.state_dir().join("bin");
    let mut replies: Value =
        serde_json::from_str(&std::fs::read_to_string(bin.join("gh.json")).unwrap()).unwrap();
    replies["repos/o/r/pulls?state=closed&sort=updated&direction=desc&per_page=100&page=1"] =
        json!({"body":[]});
    replies["repos/o/r/actions/workflows?per_page=100&page=1"] =
        json!({"body":{"total_count":0,"workflows":[]}});
    replies["repos/o/r/pulls?state=open&per_page=100&page=1"] = json!({"body":[]});
    replies["repos/o/r/issues?state=open&per_page=100&page=1"] = json!({"body":[]});
    replies["graphql pulls owner=o name=r"] = reducer_listing("o/r", Vec::new(), Value::Null);
    std::fs::write(bin.join("gh.json"), replies.to_string()).unwrap();
    let err_path = fleet.state_dir().join("watch.stderr");
    let mut command = isolated();
    command
        .current_dir(fleet.state_dir())
        .args([
            "--state-dir",
            &fleet.state_dir().display().to_string(),
            "watch",
            "run",
            "--fleet",
            "--repo",
            "o/r",
            "--credential-selected",
            "--interval",
            "1",
            "--mail-program",
        ])
        .arg(lane_mail())
        .arg("--mail-root")
        .arg(fleet.state_dir())
        .arg("--socket")
        .arg(fleet.state_dir().join("no-such.sock"))
        .env("ORCH_AGENT_RUNTIME", agent_runtime())
        .env("ORCH_SECURITY_ALERTS", "off")
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&err_path).unwrap());
    for (name, value) in &fleet.env {
        command.env(name, value);
    }
    let mut child = Owned(command.spawn().unwrap());
    let paths = Paths::of(&fleet.fleet_path()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(baseline) = Baseline::load(&paths.baseline)
            && [
                Duty::Tracker,
                Duty::NativeObservation,
                Duty::Mail,
                Duty::Wake,
                Duty::GitHub,
            ]
            .iter()
            .all(|d| baseline.passes.contains_key(d))
        {
            break;
        }
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "watch ended: {}",
            std::fs::read_to_string(&err_path).unwrap()
        );
        assert!(
            Instant::now() < deadline,
            "watch did not pass: {}",
            std::fs::read_to_string(&paths.log).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let stop = fleet.run(&["watch", "stop", "--fleet"]);
    assert!(stop.status.success(), "{}", stderr(&stop));
    assert!(
        child.0.wait().unwrap().success(),
        "{}",
        std::fs::read_to_string(err_path).unwrap()
    );
    let log = std::fs::read_to_string(&paths.log).unwrap();
    for event in [
        "watch-step-failed step=tracker ",
        "watch-step-failed step=github ",
        "watch-step-failed step=native-observation ",
        "watch-step-failed step=mail ",
        "watch-step-failed step=wake ",
        "parked-merged",
        "parked-closed",
        "lane-relaunched",
        "wake-",
    ] {
        assert!(!log.contains(event), "{event}: {log}");
    }
    assert_eq!(fleet.lane("KEN-1"), before);
    assert_eq!(fleet.provider_calls(), calls_before);
}

/// The ssh kind's line for a provider that captures its own pane.
const VERB_PANE_LINE: &str = "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\tpane=verb";

impl Fleet {
    /// A hosted fleet whose provider captures its own pane, drawn as
    /// `screen`, and reports the harness running through a status file a
    /// stop or a sent text may end.
    fn verb_pane(screen: &str) -> Fleet {
        let mut fleet = Fleet::hosted(4);
        let capture = fleet.state_dir().join("provider-screen");
        std::fs::write(&capture, screen).unwrap();
        let state = fleet.state_dir().join("provider-harness-state");
        std::fs::write(&state, "running\n").unwrap();
        fleet.answer("CAPABILITIES", VERB_PANE_LINE);
        fleet.answer("CAPTURE_FILE", &capture.display().to_string());
        fleet.answer("HARNESS_STATE_FILE", &state.display().to_string());
        fleet.answer(
            "SENT_FILE",
            &fleet
                .state_dir()
                .join("provider-sent")
                .display()
                .to_string(),
        );
        fleet.answer(
            "SENT_KEY_FILE",
            &fleet
                .state_dir()
                .join("provider-keys")
                .display()
                .to_string(),
        );
        fleet
            .env
            .push(("ORCH_LANE_CLOSE_SECS".to_owned(), "1".to_owned()));
        fleet
    }
}

/// After the provider's stop the lane must read exited before the close
/// goes on: a provider-pane lane at its composer on a terminal item is
/// stopped, then read through the provider's status until it reads exited
/// within `ORCH_LANE_CLOSE_SECS`, and closes; one the stop leaves running is
/// held with `exit-timeout` naming the processes the stop signalled, its
/// sandbox never closed and its record running.
#[test]
fn a_hosted_harness_is_read_exited_after_its_provider_stop_within_the_bound() {
    let idle = "❯ do the thing\n● Done.\n\n❯\u{a0}\n  ? for shortcuts\n";
    for ends in [true, false] {
        let mut fleet = Fleet::verb_pane(idle);
        if ends {
            fleet.answer("STOP_ENDS", "1");
        }
        fleet.write_lanes(vec![hosted_lane("KEN-1")]);
        fleet.plant_tracker("KEN-1", "completed");
        let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
        let calls = fleet.provider_calls();
        let stop = calls
            .iter()
            .position(|c| c == "stop --item KEN-1 --harness claude")
            .expect("the provider's stop");
        assert!(
            calls[stop + 1..]
                .iter()
                .any(|c| c == "status --item KEN-1 --harness claude"),
            "ends={ends}: the status read after the stop: {calls:?}"
        );
        if ends {
            assert_eq!(answer["result"]["word"], "closed", "{answer}");
            assert_eq!(fleet.lane("KEN-1")["status"], "done");
        } else {
            assert_eq!(answer["result"]["word"], "unconfirmed", "{answer}");
            let stopped = &answer["result"]["observation"]["close_failures"]["stop"];
            assert_eq!(stopped["host_stop"], "exit-timeout", "{answer}");
            assert_eq!(stopped["processes"], 1, "{answer}");
            assert!(!calls.iter().any(|c| c.starts_with("close ")), "{calls:?}");
            assert_eq!(fleet.lane("KEN-1")["status"], "running");
        }
    }
}

/// A direct terminal close of a finished provider-hosted lane whose window
/// is a viewer's, with no stop held from an earlier close, stops the
/// harness its provider still reads running before the provider closes the
/// sandbox, whatever its screen's turn, and ends the lane done; a stop the
/// provider does not answer holds the close before that teardown and before
/// the item's files leave, the lane still running with its workflow state.
/// A parked viewer, whose park already stopped its harness and sandbox,
/// takes the provider's close alone.
#[test]
fn a_direct_terminal_close_of_a_hosted_viewer_stops_its_harness_before_teardown() {
    enum Expect {
        Stopped,
        Held,
        CloseAlone,
    }
    use Expect::*;
    let idle = "❯ do the thing\n● Done.\n\n❯\u{a0}\n  ? for shortcuts\n";
    let working = "❯ do the thing\n✻ Working… (esc to interrupt)\n";
    for (case, screen, parked, stop, expect) in [
        (
            "idle, its stop answered",
            idle,
            false,
            ("STOP_ENDS", "1"),
            Stopped,
        ),
        (
            "working, its stop answered",
            working,
            false,
            ("STOP_ENDS", "1"),
            Stopped,
        ),
        (
            "working, its stop unanswered",
            working,
            false,
            ("STOP_STATUS", "137"),
            Held,
        ),
        ("parked", idle, true, ("STOP_STATUS", "1"), CloseAlone),
    ] {
        let mut fleet = Fleet::verb_pane(screen);
        fleet.answer(stop.0, stop.1);
        let mut lane = hosted_lane("KEN-1");
        lane.as_object_mut().unwrap().remove("cycle");
        lane["viewer"] = json!(true);
        if parked {
            lane["status"] = json!("parked");
            lane["parked"] =
                json!({"repo": "o/r", "head": "h2", "at": "2026-01-29T16:00:00Z", "hold": true});
        }
        fleet.write_lanes(vec![lane]);
        fleet.plant_tracker("KEN-1", "completed");
        let workflow = plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");
        let answer = fleet.close(json!({
            "op": "close-owned-resources",
            "item": "KEN-1",
            "terminal": {"verdict": "completed",
                "source": "https://github.com/o/r/pull/7#issuecomment-1"},
        }));
        let calls = fleet.provider_calls();
        let intent = &answer["result"]["effect"]["report"]["intent"];
        let stop = calls
            .iter()
            .position(|c| c == "stop --item KEN-1 --harness claude");
        let close = calls
            .iter()
            .position(|c| c.starts_with("close --item KEN-1"));
        match expect {
            Stopped => {
                assert_eq!(intent["outcome"], "confirmed", "{case}: {answer}");
                let (stop, close) = (
                    stop.expect("the provider's stop"),
                    close.expect("its close"),
                );
                assert!(
                    stop < close,
                    "{case}: the stop precedes teardown: {calls:?}"
                );
                assert!(
                    std::fs::symlink_metadata(&workflow).is_err(),
                    "{case}: the item's workflow state left"
                );
                assert_eq!(fleet.lane("KEN-1")["status"], "done", "{case}");
            }
            Held => {
                assert_eq!(intent["outcome"], "unconfirmed", "{case}: {answer}");
                assert!(stop.is_some(), "{case}: {calls:?}");
                let held = &intent["observation"]["close_failures"]["stop"];
                assert_eq!(held["host_stop"], "stop-failed", "{case}: {answer}");
                assert!(
                    held["cause"]
                        .as_str()
                        .is_some_and(|cause| cause.starts_with("stop-unanswered ")),
                    "{case}: {answer}"
                );
                assert!(
                    close.is_none(),
                    "{case}: no teardown past a held stop: {calls:?}"
                );
                assert!(
                    std::fs::symlink_metadata(&workflow).is_ok(),
                    "{case}: a held stop keeps the item's workflow state"
                );
                assert_eq!(fleet.lane("KEN-1")["status"], "running", "{case}");
            }
            CloseAlone => {
                assert_eq!(intent["outcome"], "confirmed", "{case}: {answer}");
                assert!(
                    !calls
                        .iter()
                        .any(|c| c.starts_with("status ") || c.starts_with("stop ")),
                    "{case}: no harness read or stop: {calls:?}"
                );
                assert!(close.is_some(), "{case}: {calls:?}");
                assert_eq!(fleet.lane("KEN-1")["status"], "done", "{case}");
            }
        }
    }
}

/// Copilot writes its session totals on `/exit`: a hosted Copilot lane on a
/// provider that captures its pane gets `C-c`, then `/exit` as the input
/// file's text, through the provider's own input, and needs no provider
/// stop where that ends it; one `/exit` leaves running is stopped through
/// the provider after the bound.
#[test]
fn a_hosted_copilot_lane_gets_exit_before_its_provider_stop() {
    let rule = "─".repeat(40);
    let idle = format!(" ~/work [⎇ main]\n{rule}\n❯ \n{rule}\n");
    for ends in [true, false] {
        let mut fleet = Fleet::verb_pane(&idle);
        if ends {
            fleet.answer("SEND_ENDS", "1");
        } else {
            fleet.answer("STOP_ENDS", "1");
        }
        let mut lane = hosted_lane("KEN-1");
        lane["harness"] = json!("copilot");
        fleet.write_lanes(vec![lane]);
        fleet.plant_tracker("KEN-1", "completed");
        let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
        assert_eq!(answer["result"]["word"], "closed", "ends={ends}: {answer}");
        let calls = fleet.provider_calls();
        let key = calls
            .iter()
            .position(|c| c == "send --item KEN-1 --key C-c")
            .expect("the interrupt key");
        assert!(
            calls[key + 1].starts_with("send --item KEN-1 --file "),
            "{calls:?}"
        );
        assert_eq!(
            std::fs::read_to_string(fleet.state_dir().join("provider-sent")).unwrap(),
            "/exit"
        );
        assert_eq!(
            calls
                .iter()
                .any(|c| c == "stop --item KEN-1 --harness copilot"),
            !ends,
            "ends={ends}: {calls:?}"
        );
        assert!(
            !std::fs::read_dir(fleet.state_dir()).unwrap().any(|e| e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("send.")),
            "the input file is removed"
        );
    }
}

/// A hosted Copilot lane in a window of this machine (`pane=local`) on the
/// shipped ssh provider ([`Fleet::ssh`]), the window on a private server:
/// the record names the window and its client as its launch, as the window
/// launch records them. The client is a stand-in named `ssh` that draws
/// Copilot's idle composer, writes each line it reads to the provider's log
/// as `typed LINE`, so one log orders the window's input among the
/// provider's calls, and ends on `/exit`, as the client ends with its
/// harness. The server is held until the row ends.
fn copilot_window() -> (Fleet, Server) {
    let mut fleet = Fleet::ssh(4);
    let state = fleet.state_dir().to_path_buf();
    let server = Server::start(&state, "fleet");
    fleet.env.extend([
        (
            "TMUX".to_owned(),
            format!("{},0,0", server.socket.display()),
        ),
        ("ORCH_LANE_CLOSE_SECS".to_owned(), "10".to_owned()),
    ]);
    let bin = state.join("client");
    std::fs::create_dir(&bin).unwrap();
    let rule = "─".repeat(40);
    let log = fleet.host().scripts.join("lane-host.log");
    write_executable(
        &bin.join("ssh"),
        format!(
            "#!/bin/bash\ntrap '' INT\nprintf ' ~/work [⎇ main]\\n{rule}\\n❯ \\n{rule}\\n'\nwhile IFS= read -r line; do\n  printf 'typed %s\\n' \"$line\" >> '{}'\n  [ \"$line\" = /exit ] && exit 0\ndone\n",
            log.display()
        ),
    );
    let pane = server.open_window(
        "KEN-1",
        &state,
        &format!("exec {}", bin.join("ssh").display()),
    );
    let client = await_named(&server, &pane, "ssh");
    await_drawn(&server, &pane, "❯");
    let mut lane = fleet.ssh_lane("KEN-1");
    lane["harness"] = json!("copilot");
    lane["launch"] = json!({
        "pane": pane, "server": server.pid, "pid": client.pid, "start": client.start,
    });
    fleet.write_lanes(vec![lane]);
    (fleet, server)
}

/// Where `line` stands first among the provider's log lines.
fn logged_at(fleet: &Fleet, line: &str) -> usize {
    let calls = fleet.host().calls();
    calls
        .iter()
        .position(|c| c == line)
        .unwrap_or_else(|| panic!("{line:?} is not logged: {calls:?}"))
}

/// Copilot writes its session totals on `/exit`: a hosted Copilot lane in
/// a window of this machine is typed `/exit` in that window before its
/// provider's stop, which the close's effect asks after the exit, then the
/// provider's close; the lane ends done.
#[test]
fn a_windowed_copilot_lane_is_typed_exit_before_its_provider_stop() {
    let (fleet, _server) = copilot_window();
    let _lane = fleet.host().lead("KEN-1", "copilot");
    fleet.plant_tracker("KEN-1", "completed");
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    let result = &answer["result"];
    assert_eq!(result["word"], "closed", "{answer}");
    assert_eq!(fleet.lane("KEN-1")["status"], "done");
    let exit = logged_at(&fleet, "typed /exit");
    let stop = logged_at(
        &fleet,
        &format!("ORCH_LANE_HOST={SSH_PROVIDER} stop --item KEN-1 --harness copilot"),
    );
    let close = logged_at(
        &fleet,
        &format!("ORCH_LANE_HOST={SSH_PROVIDER} close --item KEN-1 --preserve-branch"),
    );
    assert!(exit < stop && stop < close, "{:?}", fleet.host().calls());
    assert_eq!(
        result["observation"]["host_stop"], "stopped processes=1",
        "{result}"
    );
}

/// A terminal close can exit the window before the provider answers its stop.
/// Fresh merge proof on retry keeps that stop owed until the provider runs it.
#[test]
fn a_held_terminal_copilot_close_keeps_its_owed_stop_after_merge_proof() {
    let (fleet, _server) = copilot_window();
    let _harness = fleet.host().lead("KEN-1", "copilot");
    fleet.plant_tracker("KEN-1", "completed");
    let mut lane = fleet.lane("KEN-1");
    lane["launch_attempt"] = json!(OUTGOING_ATTEMPT);
    fleet.write_lanes(vec![lane]);

    let provider = PathBuf::from(fleet.host().provider());
    let original = provider.with_extension("real");
    let stop_once = provider.with_extension("stop-once");
    let close_once = provider.with_extension("close-once");
    let capabilities_once = provider.with_extension("capabilities-once");
    std::fs::rename(&provider, &original).unwrap();
    std::fs::write(&stop_once, "").unwrap();
    write_executable(
        &provider,
        format!(
            "#!/bin/sh\ncase \"$1\" in\n  stop) fault='{}';;\n  close) fault='{}';;\n  capabilities) fault='{}';;\n  *) fault=;;\nesac\nif [ -n \"$fault\" ] && [ -e \"$fault\" ]; then\n  rm -f \"$fault\"\n  printf '%s\\n' \"provider-$1-refused item=KEN-1\" >&2\n  exit 1\nfi\nexec '{}' \"$@\"\n",
            stop_once.display(),
            close_once.display(),
            capabilities_once.display(),
            original.display()
        ),
    );
    let state = fleet.host().clone_of("KEN-1").join("tmp");
    let record = support::item_record(&state, "KEN-1");
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::fs::write(&record, "{}\n").unwrap();

    let held = fleet.close(json!({"op":"close-lane","item":"KEN-1"}));
    assert_eq!(held["result"]["word"], "unconfirmed", "{held}");
    assert_eq!(
        held["result"]["observation"]["host_stop"], "stop-failed",
        "{held}"
    );
    assert!(fleet.host().worktree().is_dir());

    let merged = json!({"op":"close-lane","item":"KEN-1","require_merge":true});
    let before = fleet.host().calls().len();
    let refused = fleet.close(merged.clone());
    assert_eq!(refused["refusal"]["key"], "close-out-owed", "{refused}");
    assert!(fleet.host().calls()[before..].iter().all(|call| {
        !call.contains(" stop --item KEN-1") && !call.contains(" close --item KEN-1")
    }));

    let removed =
        remove_verified_hosted_item_state(&fleet, &state, Some("o/r#7"), Some(OUTGOING_ATTEMPT));
    assert_eq!(removed["ok"], true, "{removed}");

    std::fs::write(&stop_once, "").unwrap();
    let bound = fleet.close(merged.clone());
    let intent = &bound["result"]["effect"]["report"]["intent"];
    assert_eq!(intent["close_attempt"]["stop_host"], true, "{bound}");
    assert_eq!(intent["observation"]["host_stop"], "stop-failed", "{bound}");

    let before = fleet.host().calls().len();
    std::fs::write(&capabilities_once, "").unwrap();
    let unread = reply(&fleet.op(&terminal_close("KEN-1")));
    let intent = &unread["result"]["effect"]["report"]["intent"];
    assert_eq!(intent["outcome"], "unconfirmed", "{unread}");
    assert_eq!(
        intent["observation"]["host_close"], "capabilities-unread",
        "{unread}"
    );
    assert!(fleet.host().calls()[before..].iter().all(|call| {
        !call.contains(" stop --item KEN-1") && !call.contains(" close --item KEN-1")
    }));

    let before = fleet.host().calls().len();
    std::fs::write(&close_once, "").unwrap();
    let pending = fleet.close(merged.clone());
    assert_eq!(pending["result"]["word"], "unconfirmed", "{pending}");
    let stopped = &pending["result"]["observation"]["host_stop"];
    assert_eq!(stopped, "stopped processes=1", "{pending}");

    let closed = fleet.close(merged);
    assert_eq!(&closed["result"]["observation"]["host_stop"], stopped);
    let calls = fleet.host().calls();
    assert_eq!(
        calls[before..]
            .iter()
            .filter(|line| line.contains(" stop --item KEN-1 --harness copilot"))
            .count(),
        1,
        "{calls:?}"
    );
    let stop = calls[before..]
        .iter()
        .position(|line| line.contains(" stop --item KEN-1 --harness copilot"))
        .unwrap_or_else(|| {
            panic!("merge-proof retry skipped the owed provider stop: {closed}, {calls:?}")
        });
    let close = calls[before..]
        .iter()
        .position(|line| line.contains(" close --item KEN-1"))
        .unwrap_or_else(|| panic!("provider close is owed after stop: {closed}, {calls:?}"));
    assert!(stop < close, "{calls:?}");
    assert_eq!(closed["result"]["word"], "closed", "{closed}");
}

/// The keep of a hosted Copilot lane in its window, on a host that holds no
/// lane of the item: its provider's stop, asked after the exit, answers 75
/// `stop-unowned`, so the close stands `unconfirmed` and says why, with the
/// refusal's key and fields a keep before its transition refuses with.
fn held_keep() -> (Fleet, Server, Value) {
    let (fleet, server) = copilot_window();
    fleet.plant_tracker("KEN-1", "started");
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1", "mode": "keep-sandbox"}));
    (fleet, server, answer)
}

#[test]
fn a_kept_windowed_copilot_lane_whose_provider_stop_answers_75_holds_with_its_cause() {
    let (fleet, _server, answer) = held_keep();
    let result = &answer["result"];
    assert_eq!(result["word"], "unconfirmed", "{answer}");
    let observation = &result["observation"];
    assert_eq!(
        (
            &observation["host_stop"],
            &observation["cause"],
            &observation["status"]
        ),
        (&json!("stop-failed"), &json!("provider"), &json!("75")),
        "{result}"
    );
    let stop = logged_at(
        &fleet,
        &format!("ORCH_LANE_HOST={SSH_PROVIDER} stop --item KEN-1 --harness copilot"),
    );
    assert!(
        logged_at(&fleet, "typed /exit") < stop,
        "{:?}",
        fleet.host().calls()
    );
}

/// A close that ended between the window's exit and the provider's stop
/// owes that stop: the reconcile of the held keep, its client and window
/// gone, holds it `close_out: owed` and confirms nothing.
#[test]
fn the_reconcile_of_a_windowed_copilot_keep_owes_the_provider_stop() {
    let (fleet, server, answer) = held_keep();
    assert_eq!(answer["result"]["word"], "unconfirmed", "{answer}");
    assert!(
        !server.window_names().contains(&"KEN-1".to_owned()),
        "the window left with its client"
    );
    let out = fleet.run(&["reconcile", "--fleet"]);
    let reconciled = reply(&out);
    let report = &reconciled["result"]["reconciled"][0]["report"];
    let intent = &report["intent"];
    assert_eq!(intent["outcome"], "unconfirmed", "{reconciled}");
    assert_eq!(
        (
            &intent["observation"]["identity"],
            &intent["observation"]["close_out"]
        ),
        (&json!("gone"), &json!("owed")),
        "{reconciled}"
    );
    assert_eq!(fleet.lane("KEN-1")["status"], "running");
}

// --- the container close ---

/// A container close's world: a checkout of its own (a git repository the
/// closers' lock lives under), the linear fixture as the tracker beside it
/// answering `replies` by verb, and the `gh` fixture first on `PATH`
/// answering `gh` where given.
struct Container {
    fleet: Fleet,
    checkout: PathBuf,
}

impl Container {
    fn new(replies: Value, gh: Option<Value>) -> Container {
        let mut fleet = Fleet::new(4);
        let checkout = fleet.state_dir().join("checkout");
        std::fs::create_dir_all(&checkout).unwrap();
        let out = program("git")
            .args(["-C", &checkout.display().to_string(), "init", "-q"])
            .output()
            .unwrap();
        assert!(out.status.success(), "git init: {}", stderr(&out));
        let tracker = fleet.state_dir().join("linear.sh");
        std::os::unix::fs::symlink(fixtures().join("linear-fixture/linear.sh"), &tracker).unwrap();
        std::fs::write(fleet.state_dir().join("linear.json"), replies.to_string()).unwrap();
        fleet.env.push((
            "OVERSEE_WATCH_TRACKER".to_owned(),
            tracker.display().to_string(),
        ));
        if let Some(gh) = gh {
            let bin = fleet.state_dir().join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh")).unwrap();
            std::fs::write(bin.join("gh.json"), gh.to_string()).unwrap();
            fleet
                .env
                .push(("PATH".to_owned(), tool_path(&[bin.as_path()])));
        }
        Container { fleet, checkout }
    }

    fn close(&self, parent: &str) -> Output {
        self.fleet.run(&[
            "container-close",
            &self.checkout.display().to_string(),
            parent,
        ])
    }

    fn calls(&self) -> Vec<String> {
        self.fleet.lines("linear.log")
    }

    fn replies(&self, replies: Value) {
        std::fs::write(
            self.fleet.state_dir().join("linear.json"),
            replies.to_string(),
        )
        .unwrap();
    }
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The tracker's answers for a container KEN-C: the parent in `state`, its
/// `children`, and a validation whose parent row has its summary where
/// `summarized`, no open box, no error and its child box 3 unmet.
fn container_replies(state: &str, children: Value, summarized: bool) -> Value {
    let mut results = vec![
        json!({"id": "KEN-C", "has_summary": summarized, "container_open_boxes": [],
        "errors": [], "child_box": 3, "unmet_branch_boxes": [3]}),
    ];
    for child in children.as_array().unwrap() {
        results.push(json!({"id": child["id"], "ok": true, "state_ok": true, "has_summary": true}));
    }
    json!({
        "issues bulk-get": {"body": [{"state_type": state, "in_pr_bundle": false}]},
        "issues get": {"body": {"children": children}},
        "issues validate-completion": {"body": {"results": results}},
        "issues complete": {"body": {}},
        "issues update": {"body": {}},
    })
}

/// One closed Linear connection.
fn child_page(nodes: Value) -> Value {
    json!({"pageInfo": {"hasNextPage": false}, "nodes": nodes})
}

fn child(id: &str, state: &str) -> Value {
    json!({"id": id, "title": format!("work {id}"), "state_type": state})
}

/// A container closes only when its last child ends, by one decision table
/// read in order: an open child defers with the children still open; every
/// child Done completes the parent with the bundle summary and the child
/// box's evidence; every child canceled sets the parent Canceled; a parent
/// already Done or Canceled is left as it is; and each refusal names its
/// cause, the refused rows with their remedies before it, nothing mutated.
#[test]
fn a_container_closes_only_when_its_children_end() {
    let done = json!([child("KEN-1", "completed"), child("KEN-2", "completed")]);
    let gh = json!({"pr list": {"body": []}});
    // (case, replies, stdout, the mutation's verb words, a refusal's key)
    type Case = (
        &'static str,
        Value,
        &'static str,
        Option<&'static str>,
        Option<&'static str>,
    );
    let mut open_box = container_replies("started", done.clone(), false);
    open_box["issues validate-completion"]["body"]["results"][0]["container_open_boxes"] =
        json!([2]);
    let mut not_ok = container_replies("started", done.clone(), false);
    not_ok["issues validate-completion"]["body"]["results"][1]["ok"] = json!(false);
    not_ok["issues validate-completion"]["body"]["results"][1]["state_ok"] = json!(false);
    let mut invalid = container_replies("started", done.clone(), false);
    invalid["issues validate-completion"]["body"]["results"][0]["errors"] = json!([{"box": 4}]);
    let mut bundle = container_replies("started", done.clone(), false);
    bundle["issues bulk-get"]["body"][0]["in_pr_bundle"] = json!(true);
    let nested = json!([child("KEN-1", "completed"), child("KEN-3", "started")]);
    let mut unread = container_replies("started", done.clone(), false);
    unread["issues validate-completion"] = json!({"body": {"results": []}});
    let rows: Vec<Case> = vec![
        (
            "a child open",
            container_replies(
                "started",
                json!([child("KEN-1", "completed"), child("KEN-2", "started")]),
                false,
            ),
            "deferred KEN-2\n",
            None,
            None,
        ),
        (
            "a grandchild open",
            container_replies("started", nested, false),
            "deferred KEN-3\n",
            None,
            None,
        ),
        (
            "every child done",
            container_replies("started", done.clone(), false),
            "closed KEN-C\n",
            Some("issues complete"),
            None,
        ),
        (
            "every child canceled",
            container_replies("started", json!([child("KEN-1", "canceled")]), false),
            "closed KEN-C\n",
            Some("issues update"),
            None,
        ),
        (
            "already done",
            container_replies("completed", done.clone(), true),
            "closed KEN-C\n",
            Some("issues complete"),
            None,
        ),
        (
            "already canceled",
            container_replies("canceled", json!([child("KEN-1", "canceled")]), false),
            "closed KEN-C\n",
            None,
            None,
        ),
        (
            "no children",
            container_replies("started", json!([]), false),
            "",
            None,
            Some("no-children"),
        ),
        (
            "an in-PR bundle root",
            bundle,
            "",
            None,
            Some("in-pr-bundle"),
        ),
        (
            "an open box",
            open_box,
            "",
            None,
            Some("completion-refused"),
        ),
        (
            "a child not ok",
            not_ok,
            "",
            None,
            Some("completion-refused"),
        ),
        (
            "a checklist error",
            invalid,
            "",
            None,
            Some("completion-refused"),
        ),
        (
            "a canceled parent with a done child",
            container_replies("canceled", done.clone(), false),
            "",
            None,
            Some("completion-refused"),
        ),
        (
            "a validation that does not type",
            unread,
            "",
            None,
            Some("validation-result"),
        ),
    ];
    for (case, replies, stdout, mutation, refused) in rows {
        let container = Container::new(replies, Some(gh.clone()));
        let out = container.close("KEN-C");
        assert_eq!(stdout_of(&out), stdout, "{case}: {}", stderr(&out));
        let calls = container.calls();
        let mutated: Vec<&String> = calls
            .iter()
            .filter(|c| c.starts_with("issues complete") || c.starts_with("issues update"))
            .collect();
        match mutation {
            Some(verb) => {
                assert_eq!(mutated.len(), 1, "{case}: {calls:?}");
                assert!(mutated[0].starts_with(verb), "{case}: {calls:?}");
            }
            None => assert!(mutated.is_empty(), "{case}: nothing mutated: {calls:?}"),
        }
        if let Some(key) = refused {
            assert_eq!(out.status.code(), Some(1), "{case}");
            assert!(
                stderr(&out).contains(&format!("container-close: {key} ")),
                "{case}: {}",
                stderr(&out)
            );
        }
        match case {
            "every child done" => {
                let complete = mutated[0];
                assert!(complete.contains("--summary-file"), "{complete}");
                assert!(
                    complete.contains("--done-when-met 3 --evidence-file"),
                    "{complete}"
                );
            }
            "already done" => assert!(
                !mutated[0].contains("--summary-file"),
                "a resumed parent posts no second summary: {}",
                mutated[0]
            ),
            "every child canceled" | "already canceled" => assert!(
                stderr(&out).contains("container-close: canceled parent-id=KEN-C"),
                "{case}: {}",
                stderr(&out)
            ),
            "an open box" | "a child not ok" | "a checklist error" => {
                let row = stderr(&out)
                    .lines()
                    .find(|l| l.starts_with('{'))
                    .map(|l| serde_json::from_str::<Value>(l).unwrap())
                    .unwrap_or(Value::Null);
                assert!(
                    row["remedy"]
                        .as_str()
                        .is_some_and(|r| r.ends_with("then rerun container-close.")),
                    "{case}: {}",
                    stderr(&out)
                );
            }
            _ => {}
        }
    }
}

/// A container whose children all ended canceled is set to the canceled
/// state by the name the linear package's role mapping gives the team.
#[test]
fn a_container_whose_children_all_canceled_takes_the_teams_canceled_state() {
    for (case, roles, state) in [
        ("default roles", None, "Canceled"),
        (
            "renamed",
            Some("LINEAR_TEAM=kendex\nLINEAR_STATE_CANCELED=Dropped\n"),
            "Dropped",
        ),
    ] {
        let container = Container::new(
            container_replies("started", json!([child("KEN-1", "canceled")]), false),
            None,
        );
        if let Some(roles) = roles {
            std::fs::write(
                container.fleet.state_dir().join("workflow-roles.env"),
                roles,
            )
            .unwrap();
        }
        let out = container.close("KEN-C");
        assert_eq!(
            stdout_of(&out),
            "closed KEN-C\n",
            "{case}: {}",
            stderr(&out)
        );
        let updates: Vec<String> = container
            .calls()
            .into_iter()
            .filter(|c| c.starts_with("issues update"))
            .collect();
        assert_eq!(
            updates,
            [format!("issues update KEN-C --state {state}")],
            "{case}"
        );
    }
}

/// A container close reads Linear's state type `duplicate` as it reads
/// `canceled`, for a child and for the parent: a Duplicate child beside a
/// canceled one sets the parent Canceled; beside a Done one it is left out
/// of the bundle summary and its held rows and named Canceled in the child
/// box's evidence; a Duplicate parent whose children all dropped is left as
/// it is; one with a Done child refuses as a Canceled parent does.
#[test]
fn a_duplicate_reads_as_canceled_in_a_container_close() {
    let done_and_duplicate = json!([child("KEN-1", "completed"), child("KEN-2", "duplicate")]);
    let mut held = container_replies("started", done_and_duplicate, false);
    held["issues complete"] = json!({"exit": 1, "stderr": "{\"code\":\"RATELIMITED\",\"quota\":{\"reset\":\"2026-01-01T02:00:00Z\"}}\n"});
    let gh = json!({"pr list": {"body": [{"number": 21, "headRefName": "ken-1", "mergedAt": "2026-01-01T00:00:00Z", "isCrossRepository": false}]}});
    // (case, replies, stdout, the mutation's verb words, a refusal's cause)
    type Case = (
        &'static str,
        Value,
        &'static str,
        Option<&'static str>,
        Option<&'static str>,
    );
    let rows: [Case; 4] = [
        (
            "a duplicate child beside a canceled one",
            container_replies(
                "started",
                json!([child("KEN-1", "canceled"), child("KEN-2", "duplicate")]),
                false,
            ),
            "closed KEN-C\n",
            Some("issues update"),
            None,
        ),
        (
            "a done child beside a duplicate one",
            held,
            "held KEN-C 2026-01-01T02:00:00Z\n",
            Some("issues complete"),
            None,
        ),
        (
            "an already duplicate parent",
            container_replies("duplicate", json!([child("KEN-1", "duplicate")]), false),
            "closed KEN-C\n",
            None,
            None,
        ),
        (
            "a duplicate parent with a done child",
            container_replies("duplicate", json!([child("KEN-1", "completed")]), false),
            "",
            None,
            Some("parent-canceled"),
        ),
    ];
    for (case, replies, stdout, mutation, refused) in rows {
        let container = Container::new(replies, Some(gh.clone()));
        // The tracker keeps the evidence file the completion names: the
        // close removes its run directory once the call returns.
        let state = container.fleet.state_dir();
        let tracker = state.join("linear.sh");
        std::fs::remove_file(&tracker).unwrap();
        write_executable(
            &tracker,
            format!(
                "#!/bin/bash\nprev=\nfor a in \"$@\"; do [ \"$prev\" = --evidence-file ] && cp -- \"$a\" '{dir}/evidence.seen'; prev=$a; done\nLINEAR_FAKE_REPLIES='{dir}/linear.json' LINEAR_FAKE_LOG='{dir}/linear.log' exec '{fixture}' \"$@\"\n",
                dir = state.display(),
                fixture = fixtures().join("linear-fixture/linear.sh").display(),
            ),
        );
        let out = container.close("KEN-C");
        assert_eq!(stdout_of(&out), stdout, "{case}: {}", stderr(&out));
        let calls = container.calls();
        let mutated: Vec<&String> = calls
            .iter()
            .filter(|c| c.starts_with("issues complete") || c.starts_with("issues update"))
            .collect();
        match mutation {
            Some(verb) => {
                assert_eq!(mutated.len(), 1, "{case}: {calls:?}");
                assert!(mutated[0].starts_with(verb), "{case}: {calls:?}");
            }
            None => assert!(mutated.is_empty(), "{case}: nothing mutated: {calls:?}"),
        }
        if let Some(cause) = refused {
            assert_eq!(out.status.code(), Some(1), "{case}");
            assert!(
                stderr(&out).contains(&format!(
                    "container-close: completion-refused parent-id=KEN-C cause={cause}"
                )),
                "{case}: {}",
                stderr(&out)
            );
        }
        let held_dir = container.checkout.join("tmp/container-close-held/KEN-C");
        match case {
            "a duplicate child beside a canceled one" | "an already duplicate parent" => assert!(
                stderr(&out).contains("container-close: canceled parent-id=KEN-C"),
                "{case}: {}",
                stderr(&out)
            ),
            "a done child beside a duplicate one" => {
                assert_eq!(
                    std::fs::read_to_string(held_dir.join("children.tsv")).unwrap(),
                    "KEN-1\twork KEN-1\tcompleted\n",
                    "{case}"
                );
                assert_eq!(
                    std::fs::read_to_string(held_dir.join("summary.md")).unwrap(),
                    "## Bundle Complete\n\n- KEN-1 ✓ work KEN-1 — PR #21\n",
                    "{case}"
                );
                assert_eq!(
                    std::fs::read_to_string(state.join("evidence.seen")).unwrap(),
                    "3: container-close read every child Done or Canceled: KEN-1 Done, KEN-2 Canceled\n",
                    "{case}"
                );
            }
            _ => {}
        }
    }
}

/// The bundle summary names each Done child's merged pull request from the
/// shared checkout: its own branch's latest merge as `#N`, `unavailable`
/// where a valid lookup matched none; a lookup that fails refuses
/// `pr-unresolved` with the parent left open.
#[test]
fn a_container_summary_names_each_childs_pull_request() {
    let done = json!([child("KEN-1", "completed"), child("KEN-2", "completed")]);
    let gh = |list: Value| json!({"pr list": list});
    let rows = [
        (
            "a merged child and one unmatched",
            Some(json!({"body": [
                {"number": 11, "headRefName": "feature/ken-1-work", "mergedAt": "2026-01-01T00:00:00Z", "isCrossRepository": false},
                {"number": 12, "headRefName": "ken-1", "mergedAt": "2026-01-02T00:00:00Z", "isCrossRepository": false},
                {"number": 13, "headRefName": "ken-1", "mergedAt": "2026-01-03T00:00:00Z", "isCrossRepository": true}
            ]})),
            true,
        ),
        (
            "a failed lookup",
            Some(json!({"exit": 1, "stderr": "HTTP 502"})),
            false,
        ),
    ];
    for (case, list, closes) in rows {
        // The completion held, so the summary it built stands to be read.
        let mut replies = container_replies("started", done.clone(), false);
        replies["issues complete"] = json!({"exit": 1, "stderr": "{\"code\":\"RATELIMITED\",\"quota\":{\"reset\":\"2026-01-01T02:00:00Z\"}}\n"});
        let container = Container::new(replies, list.map(gh));
        let out = container.close("KEN-C");
        if closes {
            assert_eq!(
                stdout_of(&out),
                "held KEN-C 2026-01-01T02:00:00Z\n",
                "{case}: {}",
                stderr(&out)
            );
            let summary = std::fs::read_to_string(
                container
                    .checkout
                    .join("tmp/container-close-held/KEN-C/summary.md"),
            )
            .unwrap();
            assert_eq!(
                summary,
                "## Bundle Complete\n\n- KEN-1 ✓ work KEN-1 — PR #12\n- KEN-2 ✓ work KEN-2 — PR unavailable\n",
                "{case}"
            );
        } else {
            assert_eq!(out.status.code(), Some(1), "{case}");
            assert!(
                stderr(&out).contains("container-close: pr-unresolved child-id=KEN-1"),
                "{case}: {}",
                stderr(&out)
            );
            assert!(
                !container
                    .calls()
                    .iter()
                    .any(|c| c.starts_with("issues complete")),
                "{case}"
            );
        }
    }
}

/// A completion the tracker's quota hold stops holds `held ID RESET`, the
/// summary it built kept under the shared checkout; the next run, its
/// children unchanged, reuses that summary with no second lookup, completes
/// and releases the held inputs.
#[test]
fn a_rate_limited_container_close_holds_and_resumes_once() {
    let done = json!([child("KEN-1", "completed")]);
    let mut replies = container_replies("started", done.clone(), false);
    let receipt = json!({"code": "RATELIMITED", "requests_reset": "2026-01-01T01:00:00Z", "quota": {"reset": "2026-01-01T02:00:00Z"}});
    replies["issues complete"] = json!({"exit": 1, "stderr": format!("{receipt}\n")});
    let gh = json!({"pr list": {"body": [{"number": 21, "headRefName": "ken-1", "mergedAt": "2026-01-01T00:00:00Z", "isCrossRepository": false}]}});
    let container = Container::new(replies, Some(gh));
    let out = container.close("KEN-C");
    assert_eq!(
        stdout_of(&out),
        "held KEN-C 2026-01-01T02:00:00Z\n",
        "{}",
        stderr(&out)
    );
    let held = container
        .checkout
        .join("tmp/container-close-held/KEN-C/summary.md");
    let summary = std::fs::read_to_string(&held).expect("the held summary");
    assert!(summary.contains("KEN-1 ✓ work KEN-1 — PR #21"), "{summary}");
    let lookups = || {
        container
            .fleet
            .lines("bin/gh.log")
            .iter()
            .filter(|c| c.starts_with("pr list"))
            .count()
    };
    assert_eq!(lookups(), 1);
    container.replies(container_replies("started", done, false));
    let out = container.close("KEN-C");
    assert_eq!(stdout_of(&out), "closed KEN-C\n", "{}", stderr(&out));
    assert_eq!(lookups(), 1, "the held summary is reused, no second lookup");
    assert!(
        std::fs::symlink_metadata(&held).is_err(),
        "the held inputs are released"
    );
}

/// The close decides its own parent alone: a container whose own parent is
/// another container closes and reads nothing of that grandparent.
#[test]
fn a_container_close_infers_no_cascade() {
    let mut replies = container_replies("completed", json!([child("KEN-1", "completed")]), true);
    replies["issues bulk-get"]["body"][0]["parent_id"] = json!("KEN-G");
    let container = Container::new(replies, None);
    let out = container.close("KEN-C");
    assert_eq!(stdout_of(&out), "closed KEN-C\n", "{}", stderr(&out));
    assert!(
        container.calls().iter().all(|c| !c.contains("KEN-G")),
        "{:?}",
        container.calls()
    );
}

#[test]
fn a_container_closes_after_reading_the_second_children_page() {
    let first = child("KEN-1", "canceled");
    let second = child("KEN-2", "completed");
    let raw = |child: &Value| {
        let mut node = json!({
            "id": child["id"],
            "identifier": child["id"],
            "title": child["title"],
            "state": {"type": child["state_type"]}
        });
        for field in ["children", "labels", "relations", "inverseRelations"] {
            node[field] = child_page(json!([]));
        }
        node
    };
    let replies = container_replies("started", json!([first, second]), true);
    let mut container = Container::new(replies, Some(json!({"pr list": {"body": []}})));
    let state = container.fleet.state_dir();
    let pages = state.join("pages.json");
    let log = state.join("pages.log");
    std::os::unix::fs::symlink(
        fixtures().join("linear-fixture/linear.sh"),
        state.join("bin/curl"),
    )
    .unwrap();
    let closed = child_page(json!([]));
    std::fs::write(
        &pages,
        json!({
            "first": {
                "id": "container", "identifier": "KEN-C",
                "labels": closed, "relations": closed, "inverseRelations": closed,
                "children": {
                    "nodes": [raw(&first)],
                    "pageInfo": {"hasNextPage": true, "endCursor": "child-next"}
                }
            },
            "second": {"id": "container", "children": child_page(json!([raw(&second)]))}
        })
        .to_string(),
    )
    .unwrap();
    container.fleet.env.extend([
        ("LINEAR_API_KEY_OVERRIDE".into(), "fixture".into()),
        ("LINEAR_PAGE_REPLIES".into(), pages.display().to_string()),
        ("LINEAR_PAGE_LOG".into(), log.display().to_string()),
    ]);

    let out = container.close("KEN-C");
    assert_eq!(
        stdout_of(&out),
        "closed KEN-C\n",
        "{}\nrequests: {:?}\nLinear: {:?}",
        stderr(&out),
        std::fs::read_to_string(&log),
        std::fs::read_to_string(container.fleet.state_dir().join("pages.err"))
    );
    assert_eq!(std::fs::read_to_string(log).unwrap(), "first\nsecond\n");
    assert!(
        container
            .calls()
            .iter()
            .any(|c| c.starts_with("issues complete KEN-C")),
        "{:?}",
        container.calls()
    );
}

/// A parent id that is not one item key refuses `invalid-parent` at exit 2
/// before any tracker read.
#[test]
fn a_container_close_refuses_an_invalid_parent_id() {
    for parent in ["../KEN-C", "KEN..C", "-KEN", "KEN C"] {
        let container = Container::new(container_replies("started", json!([]), false), None);
        let out = container.close(parent);
        assert_eq!(out.status.code(), Some(2), "{parent}");
        assert!(
            stderr(&out).contains("container-close: invalid-parent "),
            "{parent}: {}",
            stderr(&out)
        );
        assert!(container.calls().is_empty(), "{parent}");
    }
}

/// A confined lane's close of its container is the overseer's: under the
/// wrapper's marker the command says so and leaves the container with no
/// tracker read, no lock and no folder; the overseer's run of the same
/// close, unmarked, closes it.
#[test]
fn a_confined_lanes_container_close_steps_aside_and_the_overseers_closes_it() {
    let mut container = Container::new(
        container_replies("completed", json!([child("KEN-1", "completed")]), true),
        None,
    );
    container
        .fleet
        .env
        .push(("AGENT_RUNTIME_CONFINED".to_owned(), "1".to_owned()));
    let out = container.close("KEN-C");
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        stdout_of(&out),
        "container-close: left cause=confined owner=overseer\n"
    );
    assert!(container.calls().is_empty(), "{:?}", container.calls());
    assert!(
        !container.checkout.join("tmp").exists(),
        "a lock or folder made"
    );
    container
        .fleet
        .env
        .retain(|(name, _)| name != "AGENT_RUNTIME_CONFINED");
    let out = container.close("KEN-C");
    assert_eq!(stdout_of(&out), "closed KEN-C\n", "{}", stderr(&out));
}

/// One lock under the shared checkout serializes every closer: while
/// another closer holds `tmp/container-close.lock`, a close mutates
/// nothing; once it is released, the close goes on and completes.
#[test]
fn two_closers_of_one_container_mutate_it_once() {
    let container = Container::new(
        container_replies("completed", json!([child("KEN-1", "completed")]), true),
        None,
    );
    let tmp = container.checkout.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    // The other closer: `flock` holding the lock until the release file
    // stands, the barrier this row lifts. Its waiter also ends with this
    // test's process or after 30 s, and its output goes nowhere, so a killed
    // run leaves no holder and no holder keeps the runner's pipes open.
    let holder = Holder {
        release: tmp.join("release"),
        child: program("flock")
            .arg(tmp.join("container-close.lock"))
            .args([
                "sh",
                "-c",
                "i=0; while [ ! -e \"$1\" ] && kill -0 \"$2\" 2>/dev/null && [ \"$i\" -lt 600 ]; \
                 do sleep 0.05; i=$((i + 1)); done",
                "_",
            ])
            .arg(tmp.join("release"))
            .arg(std::process::id().to_string())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("flock"),
    };
    // `flock` starts its command only once it holds the lock.
    let children = format!("/proc/{0}/task/{0}/children", holder.child.id());
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::fs::read_to_string(&children)
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the holder never locked"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut command = isolated();
    command
        .args([
            "--state-dir",
            &container.fleet.state_dir().display().to_string(),
        ])
        .args([
            "container-close",
            &container.checkout.display().to_string(),
            "KEN-C",
        ])
        .current_dir(container.fleet.state_dir())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (name, value) in &container.fleet.env {
        command.env(name, value);
    }
    let closer = command.spawn().expect("the closer");
    // Time for the closer to reach its lock wait: a close that took no lock
    // reads the parent within it.
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        container.calls().is_empty(),
        "nothing is read under another closer's lock"
    );
    drop(holder);
    let out = closer.wait_with_output().unwrap();
    assert_eq!(stdout_of(&out), "closed KEN-C\n", "{}", stderr(&out));
}

/// The other closer of the lock row and its barrier: dropping it, on a pass
/// or on a failed assertion alike, writes the release file and reaps the
/// holder, so the row ends its own processes before its temp root goes.
struct Holder {
    release: PathBuf,
    child: std::process::Child,
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = std::fs::write(&self.release, "");
        let _ = self.child.wait();
    }
}

// --- the cycle verbs ---

/// The cycle verbs over the fleet record: with none, `report` and
/// `rollup` print nothing and write nothing; `report` prints
/// each class's rollup row and each recorded stage's row and leaves the
/// record byte for byte; `rollup` appends each row to the fleet log under
/// its class; `stages ITEM` prints a running lane's stages by start, with
/// `superseded=1` and `reason=`, from the lane's own state; an item no
/// record names refuses `record-missing`, and a lane with no state
/// `stages-unread`. The ended lane's `cycle` is a released record planted
/// as `main`'s close wrote it.
#[test]
fn the_cycle_verbs_print_the_rollup_and_a_running_lanes_stages() {
    let fleet = Fleet::new(4);
    let cycle = |args: &[&str]| -> Output { fleet.run(&[&["cycle"], args].concat()) };
    for (verb, out) in [
        ("report", cycle(&["report"])),
        ("rollup", fleet.run(&["cycle", "rollup"])),
    ] {
        assert_eq!(
            (out.status.code(), stdout_of(&out)),
            (Some(0), String::new()),
            "{verb} with no fleet record: {}",
            stderr(&out)
        );
    }
    assert!(!fleet.fleet_path().exists(), "nothing is written");
    fleet.init_fleet();
    fleet.write_lanes(vec![
        json!({"item": "KEN-1", "status": "done", "cycle": {"class": "micro", "actual": 100, "lane_secs": 100,
            "verdict": "met", "rounds": null, "pr_rounds": null,
            "stages": [{"kind": "dev", "round_id": "r1", "start": 5, "end": 9}]}}),
        json!({"item": "KEN-2", "status": "running"}),
        json!({"item": "KEN-3", "status": "running"}),
    ]);
    std::fs::write(
        support::item_record(fleet.state_dir(), "KEN-2"),
        json!({"stages": [
            {"kind": "fix", "round_id": "r2", "start": 20, "end": null, "superseded": true, "reason": "restacked"},
            {"kind": "dev", "round_id": "r1", "start": 10, "end": 15}
        ]})
        .to_string(),
    )
    .unwrap();
    let rollup = "rollup class=micro items=1 median=100 p90=100 lane_median=100 open_median=- miss_share=0/1 misses=0 draft=- review=- fix=- bot=- full_mode_runs=- rounds_unread=1 escaped=0 estimate_miss=0 path_miss=0 refixed=0 pr_rounds=- pr_rounds_unread=1 round_median=- fix_median=- rounds_untimed=0";
    let before = std::fs::read(fleet.fleet_path()).unwrap();
    let out = cycle(&["report"]);
    assert_eq!(
        stdout_of(&out),
        format!("{rollup}\nstage item=KEN-1 kind=dev round_id=r1 start=5 end=9\n"),
        "{}",
        stderr(&out)
    );
    assert_eq!(
        std::fs::read(fleet.fleet_path()).unwrap(),
        before,
        "report writes nothing"
    );
    let out = fleet.run(&["cycle", "rollup"]);
    assert_eq!(stdout_of(&out), format!("{rollup}\n"), "{}", stderr(&out));
    let log = fleet.fleet()["fleet_log"].clone();
    assert_eq!(
        log.as_array()
            .unwrap()
            .iter()
            .map(|row| (
                row["kind"].clone(),
                row["item"].clone(),
                row["text"].clone()
            ))
            .collect::<Vec<_>>(),
        vec![(json!("cycle"), json!("micro"), json!(rollup))],
        "the rollup row joins the fleet log under its class"
    );
    let out = cycle(&["stages", "KEN-2"]);
    assert_eq!(
        stdout_of(&out),
        "stage item=KEN-2 kind=dev round_id=r1 start=10 end=15\nstage item=KEN-2 kind=fix round_id=r2 start=20 end=- superseded=1 reason=restacked\n",
        "{}",
        stderr(&out)
    );
    for (item, key) in [("KEN-9", "record-missing"), ("KEN-3", "stages-unread")] {
        let out = cycle(&["stages", item]);
        assert_ne!(out.status.code(), Some(0), "{item}");
        assert!(stderr(&out).contains(key), "{item}: {}", stderr(&out));
    }
}

/// Each read a container close makes refuses by its key, nothing mutated
/// before it: the parent's, the children's and the validation's reads that
/// fail or do not type, a completion that fails with no quota receipt, a
/// tracker CLI that cannot start, and a checkout that is not one.
#[test]
fn a_container_close_refuses_each_read_by_its_key() {
    let done = json!([child("KEN-1", "completed")]);
    let with = |verb: &str, reply: Value| {
        let mut replies = container_replies("started", done.clone(), false);
        replies[verb] = reply;
        replies
    };
    let mutated = |container: &Container| {
        container
            .calls()
            .iter()
            .filter(|c| c.starts_with("issues complete") || c.starts_with("issues update"))
            .count()
    };
    for (case, replies, key, mutations) in [
        (
            "a parent read that fails",
            with("issues bulk-get", json!({"exit": 1})),
            "parent-unreadable",
            0,
        ),
        (
            "a parent that does not type",
            with("issues bulk-get", json!({"body": [{"state_type": 5}]})),
            "parent-response",
            0,
        ),
        (
            "children that fail",
            with("issues get", json!({"exit": 1})),
            "children-unreadable",
            0,
        ),
        (
            "a child with no id",
            with(
                "issues get",
                json!({"body": {"children": [child("", "completed")]}}),
            ),
            "children-response",
            0,
        ),
        (
            "a validation that fails",
            with("issues validate-completion", json!({"exit": 1})),
            "validation-failed",
            0,
        ),
        (
            "a completion that fails",
            with("issues complete", json!({"exit": 1, "stderr": "boom\n"})),
            "completion-failed",
            1,
        ),
    ] {
        let container = Container::new(replies, Some(json!({"pr list": {"body": []}})));
        let out = container.close("KEN-C");
        assert_eq!(out.status.code(), Some(1), "{case}: {}", stderr(&out));
        assert!(
            stderr(&out).contains(&format!("container-close: {key} ")),
            "{case}: {}",
            stderr(&out)
        );
        assert_eq!(
            mutated(&container),
            mutations,
            "{case}: {:?}",
            container.calls()
        );
    }
    let mut container = Container::new(container_replies("started", done, false), None);
    let missing = container.fleet.state_dir().join("no-linear.sh");
    container.fleet.env.push((
        "OVERSEE_WATCH_TRACKER".to_owned(),
        missing.display().to_string(),
    ));
    let out = container.close("KEN-C");
    assert!(
        stderr(&out).contains("container-close: linear-missing "),
        "a tracker CLI that cannot start: {}",
        stderr(&out)
    );
    let elsewhere = container.fleet.state_dir().join("no-checkout");
    let out = container
        .fleet
        .run(&["container-close", &elsewhere.display().to_string(), "KEN-C"]);
    assert!(
        stderr(&out).contains("container-close: checkout-invalid "),
        "a checkout that is not one: {}",
        stderr(&out)
    );
}

/// pr-timeline's one GraphQL read of the merged pull request 7, its three
/// selections of `commits` planted under their arguments.
fn merged_timeline() -> Value {
    json!({"body": {"data": {"repository": {"pullRequest": {
        "number": 7, "state": "MERGED", "body": "", "createdAt": "2026-01-29T15:10:00Z", "mergedAt": "2026-01-29T16:20:00Z",
        "author": {"login": "lane-app"}, "headRefName": "", "headRepository": null,
        "mergeCommit": {"__typename": "Commit", "oid": "m1",
            "checkSuites": {"__typename": "CheckSuiteConnection", "pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": []}},
        "commits(first: 1)": {"nodes": [{"commit": {"authoredDate": "2026-01-29T15:05:00Z"}}]},
        "commits(last: 1)": {"nodes": [{"commit": {"__typename": "Commit", "oid": "h2", "committedDate": "2026-01-29T15:50:00Z",
            "status": {"context": {"state": "SUCCESS", "createdAt": "2026-01-29T16:00:00Z"}},
            "checkSuites": {"__typename": "CheckSuiteConnection", "pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": []}}}]},
        "commits(last: 100)": {"totalCount": 0, "nodes": []},
        "reviews": {"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": []},
        "timelineItems": {"pageInfo": {"hasNextPage": false}, "nodes": []}
    }}}}})
}

/// Cycle metrics and the matching live PR body for the terminal notice read.
fn merged_timeline_replies() -> Value {
    json!({
        "graphql number=7 cursor=": merged_timeline(),
        "repos/o/r/pulls/7": recovered_pull(7, "ken-1", "o"),
        "sign-in": {"stored": "valid"},
    })
}

/// The lane state whose fix rounds are `fix`, with one review, three bot
/// iterations and one full validation besides, and its merge question held
/// 15:30 to 16:10, the 2400 seconds the cycle takes off as a wait.
fn rounds_state(fix: u64) -> Value {
    json!({"first_panel": {"agents": ["a"]}, "rereview_cycles": 1, "cycles": fix,
        "pr_comment_review": {"iterations": 3}, "validate_rounds": [{"mode": "full"}, {"mode": "range"}],
        "pauses": [{"from": "2026-01-29T15:30:00Z", "to": "2026-01-29T16:10:00Z", "cause": "merge-hold"}]})
}

/// A merged hosted lane's close records its cycle through the real
/// pr-timeline over the `gh` fixture, its rounds read where its host kept
/// its state, through the real dispatcher and the shipped ssh provider over
/// a led lane: the clone its worktree's `.git`
/// names, else the copy its merge saved there, which the clone the watch
/// kept still names once the merge's close-out removed the worktree, else
/// the archive the fleet log's last `kept=` row names, read only where it
/// declares its state: a state marker's member; with an empty marker, this
/// merge's copy among the saved copies its list names, never another merge's
/// nor a copy the list leaves out; a close-out archive's `records.json`
/// member of role `state`, never a nested copy that sorts first. An archive
/// declaring neither answers nothing, its path tried with
/// `cause=undeclared`; with no state anywhere, the rounds are null and the
/// close's notes name the paths tried. The class stays unread with its
/// cause, the checkout no repository. The hosted archives are planted in the
/// forms `lane-host-ssh::archive_tmp` writes; the close-out archive is the
/// real `state remove`'s. Under the C locale, where tar lists a non-ASCII
/// name escaped, a marker naming one still answers. A marker naming the
/// physical path of a clone recorded through a symlink names the hard-link
/// entry its second archiving left, and still answers.
#[test]
fn a_closed_lanes_cycle_reads_its_rounds_where_its_host_kept_them() {
    for (case, fix) in [
        ("the clone's state", Some(2)),
        ("the merge's saved copy", Some(4)),
        ("the saved copy after the worktree's removal", Some(4)),
        ("the archive its close kept", Some(6)),
        ("the archive's saved copy alone", Some(6)),
        ("an empty marker with no saved list", None),
        ("the archive with no state marker", None),
        ("a marker naming a non-ASCII path", Some(10)),
        ("a marker naming a hard-link entry", Some(14)),
        ("the close-out archive's declared state", Some(16)),
        ("no state anywhere", None),
    ] {
        let mut fleet = Fleet::ssh(4);
        let _lane = fleet.host().lead("KEN-1", "claude");
        let archive_root = tempfile::tempdir().unwrap();
        let bin = fleet.state_dir().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh")).unwrap();
        std::fs::write(bin.join("gh.json"), merged_timeline_replies().to_string()).unwrap();
        fleet
            .env
            .push(("PATH".to_owned(), tool_path(&[bin.as_path()])));
        fleet
            .env
            .push(("GH_TOKEN".to_owned(), "fixture-token".to_owned()));
        let (clone, worktree) = (fleet.host().clone(), fleet.host().worktree());
        let put = |at: &Path, text: &str| {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        };
        // The worktree's removal by the merge's close-out, its `.git` gone.
        let removed = || std::fs::remove_dir_all(&worktree).unwrap();
        let on_host = |pr: u64| clone.join(format!("tmp/cycle-state/workflow-state-pr-{pr}.json"));
        let saved = |pr: u64| format!("/w/clone/tmp/cycle-state/workflow-state-pr-{pr}.json");
        // The clone a watch pass read from the worktree's `.git`, kept in
        // the baseline beside the fleet state.
        let retained = || {
            removed();
            std::fs::write(
                fleet.state_dir().join("oversee-watch.baseline.json"),
                json!({"rows": [{"kind": "clone-root", "identity": "KEN-1",
                    "value": clone.display().to_string()}]})
                .to_string(),
            )
            .unwrap();
        };
        let kept_row = |archive: &Path| {
            json!({"at": "2026-01-29T16:30:00Z", "kind": "close", "item": "KEN-1",
                "text": format!("lane-host close kept={}", archive.display())})
        };
        let undeclared = format!(
            "{} cause=undeclared",
            fleet.state_dir().join("kept.tgz").display()
        );
        let mut tried = vec![format!("{}/.git", worktree.display())];
        // The archive a close kept, `marker` its `lane-host-state` member
        // where it has one and `listed` its `lane-host-saved` member, each
        // `linked` member a hard link to the member it names, archived after
        // it, and the fleet log's row naming it; the worktree it was kept
        // from removed.
        let archive = |marker: Option<&str>,
                       listed: Option<&str>,
                       members: &[(&str, Value)],
                       linked: &[(&str, &str)]| {
            removed();
            let kept = fleet.state_dir().join("kept");
            for (member, state) in members {
                let at = kept.join(member);
                std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                std::fs::write(at, state.to_string()).unwrap();
            }
            for (link, target) in linked {
                let at = kept.join(link);
                std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                std::fs::hard_link(kept.join(target), at).unwrap();
            }
            let mut names: Vec<&str> = members.iter().map(|(member, _)| *member).collect();
            names.extend(linked.iter().map(|(link, _)| *link));
            if let Some(listed) = listed {
                std::fs::write(kept.join("lane-host-saved"), listed).unwrap();
                names.insert(0, "lane-host-saved");
            }
            if let Some(marker) = marker {
                std::fs::write(kept.join("lane-host-state"), marker).unwrap();
                names.insert(0, "lane-host-state");
            }
            let archive = fleet.state_dir().join("kept.tgz");
            let out = program("tar")
                .arg("-czf")
                .arg(&archive)
                .arg("-C")
                .arg(&kept)
                .args(&names)
                .output()
                .unwrap();
            assert!(out.status.success(), "tar: {}", stderr(&out));
            kept_row(&archive)
        };
        let mut log = Vec::new();
        match (case, fix) {
            ("the clone's state", Some(fix)) => put(
                &clone.join("tmp/items/KEN-1/workflow-state-KEN-1.json"),
                &rounds_state(fix).to_string(),
            ),
            ("the merge's saved copy", Some(fix)) => {
                put(&on_host(7), &rounds_state(fix).to_string());
            }
            ("the saved copy after the worktree's removal", Some(fix)) => {
                retained();
                put(&on_host(6), &rounds_state(9).to_string());
                put(&on_host(7), &rounds_state(fix).to_string());
            }
            ("the archive its close kept", Some(fix)) => log.push(archive(
                Some("clone/tmp/items/KEN-1/workflow-state-KEN-1.json\n"),
                None,
                &[(
                    "clone/tmp/items/KEN-1/workflow-state-KEN-1.json",
                    rounds_state(fix),
                )],
                &[],
            )),
            // A copy of this merge the list leaves out comes first in the
            // archive and in name order.
            ("the archive's saved copy alone", Some(fix)) => log.push(archive(
                Some("\n"),
                Some(&format!("{}\n{}\n", &saved(6)[1..], &saved(7)[1..])),
                &[
                    (
                        "a/tmp/cycle-state/workflow-state-pr-7.json",
                        rounds_state(9),
                    ),
                    (&saved(6)[1..], rounds_state(9)),
                    (&saved(7)[1..], rounds_state(fix)),
                ],
                &[],
            )),
            ("an empty marker with no saved list", None) => {
                log.push(archive(
                    Some("\n"),
                    None,
                    &[(&saved(7)[1..], rounds_state(9))],
                    &[],
                ));
                tried.push(undeclared.clone());
            }
            ("the archive with no state marker", None) => {
                log.push(archive(
                    None,
                    None,
                    &[
                        (
                            "w/clone/tmp/items/KEN-1/workflow-state-KEN-1.json",
                            rounds_state(9),
                        ),
                        (&saved(7)[1..], rounds_state(9)),
                    ],
                    &[],
                ));
                tried.push(undeclared.clone());
            }
            ("a marker naming a non-ASCII path", Some(fix)) => log.push(archive(
                Some("clon\u{e9}/tmp/items/KEN-1/workflow-state-KEN-1.json\n"),
                None,
                &[(
                    "clon\u{e9}/tmp/items/KEN-1/workflow-state-KEN-1.json",
                    rounds_state(fix),
                )],
                &[],
            )),
            // The clone's tmp archived through its recorded path, then the
            // state file through its physical one, which the marker names.
            ("a marker naming a hard-link entry", Some(fix)) => log.push(archive(
                Some("var/w/clone/tmp/items/KEN-1/workflow-state-KEN-1.json\n"),
                None,
                &[(
                    "w/clone/tmp/items/KEN-1/workflow-state-KEN-1.json",
                    rounds_state(fix),
                )],
                &[(
                    "var/w/clone/tmp/items/KEN-1/workflow-state-KEN-1.json",
                    "w/clone/tmp/items/KEN-1/workflow-state-KEN-1.json",
                )],
            )),
            // The item's close-out over an `--archive` tree holding another
            // copy of its record, whose path sorts before the record's.
            // The remove runs from a checkout of its own, which a configured
            // archive root is judged against: the lane's directory stays no
            // repository for the cycle read.
            ("the close-out archive's declared state", Some(fix)) => {
                removed();
                let dir = fleet.state_dir();
                std::fs::write(
                    support::item_record(dir, "KEN-1"),
                    rounds_state(fix).to_string(),
                )
                .unwrap();
                let nested = dir.join("a-tree/tmp/items/KEN-1/workflow-state-KEN-1.json");
                std::fs::create_dir_all(nested.parent().unwrap()).unwrap();
                std::fs::write(&nested, rounds_state(9).to_string()).unwrap();
                let project = tempfile::tempdir().unwrap();
                git_checkout(project.path());
                let removed = reply(
                    &isolated()
                        .args(["--state-dir", &dir.display().to_string()])
                        .args(["state", "remove", "--item", "KEN-1", "--archive"])
                        .arg(dir.join("a-tree"))
                        .env("ORCH_ARCHIVE_ROOT", archive_root.path())
                        .current_dir(project.path())
                        .output()
                        .unwrap(),
                );
                let kept = removed["result"]["kept"].as_str().expect("the archive");
                log.push(kept_row(Path::new(kept)));
            }
            _ => {
                retained();
                tried.push(on_host(7).display().to_string());
            }
        }
        if case.contains("non-ASCII") {
            fleet.env.push(("LC_ALL".to_owned(), "C".to_owned()));
        }
        let mut lane = fleet.ssh_lane("KEN-1");
        lane["phase_since"] = lane["launched_at"].clone();
        fleet.write_lanes(vec![lane]);
        let mut doc = fleet.fleet();
        doc["fleet_log"] = json!(log);
        std::fs::write(fleet.fleet_path(), doc.to_string()).unwrap();
        fleet.plant_tracker("KEN-1", "completed");
        let answer = fleet.close(
            json!({"op": "close-lane", "item": "KEN-1", "delivery": {"pr": {"pr": 7, "repo": "o/r"}}}),
        );
        assert_eq!(answer["result"]["word"], "closed", "{case}: {answer}");
        let cycle = fleet.lane("KEN-1")["cycle"].clone();
        assert_eq!(cycle["pr"], json!(7), "{case}: {cycle}");
        assert_eq!(
            (cycle["class"].clone(), cycle["class_cause"].clone()),
            (Value::Null, json!("checkout-absent")),
            "{case}: {cycle}"
        );
        let notes: Vec<String> = answer["result"]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|n| n.as_str().map(str::to_owned))
            .collect();
        match fix {
            Some(fix) => assert_eq!(
                (cycle["rounds"].clone(), cycle["waited"].clone()),
                (
                    json!({"review": 2, "fix": fix, "bot": 3, "full_mode_runs": 1}),
                    json!(2400)
                ),
                "{case}: {notes:?}"
            ),
            None => {
                assert_eq!(
                    (cycle["rounds"].clone(), cycle["waited"].clone()),
                    (Value::Null, json!(0)),
                    "{case}"
                );
                assert!(
                    notes.iter().any(|n| n == "cycle: rounds-unread item=KEN-1"),
                    "{case}: {notes:?}"
                );
                for path in &tried {
                    let line = format!("lane-gitfile: state-tried item=KEN-1 path={path}");
                    assert!(
                        notes.iter().flat_map(|n| n.lines()).any(|l| l == line),
                        "{case}: {line} in {notes:?}"
                    );
                }
            }
        }
    }
}

/// A closed hosted lane's merged class is read in the fleet's checkout only
/// where that checkout is of the repository the pull request was merged in:
/// with gh naming none, a checkout whose origin names another repository on
/// github.com leaves the class unread as `checkout-other-repo`.
#[test]
fn a_closed_lanes_class_is_unread_in_a_checkout_of_another_repository() {
    let mut fleet = Fleet::ssh(4);
    let _lane = fleet.host().lead("KEN-1", "claude");
    let project = fleet.state_dir().to_path_buf();
    let bin = project.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh")).unwrap();
    std::fs::write(bin.join("gh.json"), merged_timeline_replies().to_string()).unwrap();
    fleet.env.extend([
        ("PATH".to_owned(), tool_path(&[bin.as_path()])),
        ("GH_TOKEN".to_owned(), "fixture-token".to_owned()),
        // No fetch this row's checkout runs may leave the machine.
        ("GIT_ALLOW_PROTOCOL".to_owned(), "file".to_owned()),
    ]);
    let git = |args: &[&str]| {
        let out = program("git")
            .arg("-C")
            .arg(&project)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    };
    git(&["init", "-q", "-b", "main", "."]);
    git(&["remote", "add", "origin", "git@github.com:o/other.git"]);
    fleet.write_lanes(vec![fleet.ssh_lane("KEN-1")]);
    fleet.plant_tracker("KEN-1", "completed");
    let answer = fleet.close(
        json!({"op": "close-lane", "item": "KEN-1", "delivery": {"pr": {"pr": 7, "repo": "o/r"}}}),
    );
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    let cycle = fleet.lane("KEN-1")["cycle"].clone();
    assert_eq!(
        (cycle["class"].clone(), cycle["class_cause"].clone()),
        (Value::Null, json!("checkout-other-repo")),
        "{cycle}"
    );
}

/// A hosted lane's validation runs are its host's: its close, which the
/// shipped provider stops on its host, stops none here, even where its
/// root names a directory this machine also holds.
#[test]
fn a_hosted_close_stops_no_validation_run_of_this_machine() {
    let fleet = Fleet::ssh(4);
    let _lane = fleet.host().lead("KEN-1", "claude");
    let (command, run_dir) = validation_run(fleet.state_dir());
    let mut lane = fleet.ssh_lane("KEN-1");
    lane["mail_root"] = json!(fleet.state_dir().display().to_string());
    fleet.write_lanes(vec![lane]);
    fleet.plant_tracker("KEN-1", "completed");
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    assert!(
        live(command.pid()) && !run_stopped(&run_dir),
        "no validation run stopped on this machine"
    );
}

// --- a merged item's boxes, completed by the close ------------------------------

/// The merge commit the planted pull request names.
const MERGE_SHA: &str = "0123456789abcdef0123456789abcdef01234567";

/// A Done-when of two branch-provable boxes, open or ticked with evidence.
fn done_when(ticked: bool) -> String {
    if ticked {
        "## Done when\n\n- [x] first\n  Evidence: lane proof one\n- [x] second\n  Evidence: lane proof two\n".to_owned()
    } else {
        "## Done when\n\n- [ ] first\n- [ ] second\n".to_owned()
    }
}

impl Fleet {
    /// `gh` on PATH answering the pull request [`record`]'s relaunch kept as
    /// `pending_pr`, o/r#5814, still open, as the close's merge read finds
    /// it.
    fn pending_pull_open(&mut self) {
        let bin = self.state_dir().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh")).unwrap();
        let pull = json!({"number": 5814, "state": "open", "title": "work", "body": "",
            "created_at": "2026-01-29T15:10:00Z", "merged_at": null, "merge_commit_sha": null,
            "author_association": "NONE", "user": null,
            "base": {"ref": "main", "sha": "1111111111111111111111111111111111111111"},
            "head": {"sha": "2222222222222222222222222222222222222222", "ref": "ken-1",
                "repo": {"full_name": "o/r", "owner": {"login": "o", "type": "User"}}}});
        std::fs::write(
            bin.join("gh.json"),
            json!({"repos/o/r/pulls/5814": {"body": pull}}).to_string(),
        )
        .unwrap();
        self.env.extend([
            ("PATH".to_owned(), tool_path(&[bin.as_path()])),
            ("GH_TOKEN".to_owned(), "fixture-token".to_owned()),
        ]);
    }

    /// A hosted world whose tracker is the linear package's own CLI over
    /// the planted Linear API (`linear-api/curl`) for KEN-1, in `state`
    /// with `description`, and whose `gh` answers pull request 7 of `o/r`
    /// merged with `body`. The state directory is the git checkout the CLI
    /// resolves its project from.
    fn boxes_world(state: &str, description: &str, body: &str) -> Fleet {
        let mut fleet = Fleet::hosted(4);
        fleet.answer("STOP_STATUS", "4");
        fleet.answer(
            "STOP_ERROR",
            "lane-host-ssh: stop-worktree-removed item=KEN-1",
        );
        let git = |args: &[&str]| {
            let out = program("git")
                .current_dir(fleet.state_dir())
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
        };
        git(&["init", "-q"]);
        git(&["config", "gc.auto", "0"]);
        git(&["config", "maintenance.auto", "false"]);
        let bin = fleet.state_dir().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(fixtures().join("linear-api/curl"), bin.join("curl")).unwrap();
        std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh")).unwrap();
        let kind = match state {
            "Done" => "completed",
            "Canceled" => "canceled",
            "Duplicate" => "duplicate",
            _ => "started",
        };
        std::fs::write(
            bin.join("linear-api.json"),
            json!({"identifier": "KEN-1", "team": "KEN", "description": description,
                "state": {"name": state, "type": kind}})
            .to_string(),
        )
        .unwrap();
        let pull = json!({"number": 7, "state": "closed", "title": "work", "body": body,
            "created_at": "2026-01-29T15:10:00Z",
            "merged_at": "2026-01-29T16:20:00Z", "merge_commit_sha": MERGE_SHA,
            "author_association": "NONE", "user": null,
            "base": {"ref": "main", "sha": "1111111111111111111111111111111111111111"},
            "head": {"sha": "2222222222222222222222222222222222222222", "ref": "ken-1",
                "repo": {"full_name": "o/r", "owner": {"login": "o", "type": "User"}}}});
        std::fs::write(
            bin.join("gh.json"),
            json!({"repos/o/r/pulls/7": {"body": pull}, "graphql number=7 cursor=": merged_timeline(), "sign-in": {"stored": "valid"}})
                .to_string(),
        )
        .unwrap();
        let linear = orch_package()
            .parent()
            .unwrap()
            .join("linear/scripts/linear.sh");
        // The real Linear comment command asks orch for attribution.
        let runtime_cache = fleet.state_dir().join("runtime-cache");
        place_built_runtime(&runtime_cache);
        fleet.env.extend([
            ("PATH".to_owned(), tool_path(&[bin.as_path()])),
            ("GH_TOKEN".to_owned(), "fixture-token".to_owned()),
            (
                "AGENT_RUNTIME_CACHE".to_owned(),
                runtime_cache.display().to_string(),
            ),
            // Linear looks for quota holds in both its cache and temp
            // directory. Keep both in this fixture's world.
            (
                "XDG_CACHE_HOME".to_owned(),
                fleet.state_dir().join("cache").display().to_string(),
            ),
            ("TMPDIR".to_owned(), fleet.state_dir().display().to_string()),
            (
                "OVERSEE_WATCH_TRACKER".to_owned(),
                linear.display().to_string(),
            ),
            (
                "LINEAR_API_KEY_OVERRIDE".to_owned(),
                "test-token".to_owned(),
            ),
            ("LINEAR_TEAM".to_owned(), "KEN".to_owned()),
        ]);
        let mut lane = hosted_lane("KEN-1");
        lane["tracker"] = json!("linear");
        lane["repo"] = json!("o/r");
        lane["cycle"]["stamps"]["merged"] = pull["merged_at"].clone();
        fleet.write_lanes(vec![lane]);
        fleet
    }

    /// The issue as the planted API holds it after the close.
    fn issue(&self) -> Value {
        serde_json::from_str(
            &std::fs::read_to_string(self.state_dir().join("bin/linear-api.json")).unwrap(),
        )
        .unwrap()
    }

    /// Read the complete issue written by the fake API after its mutation.
    fn issue_after_update(&self, before: &Value) -> Value {
        let path = self.state_dir().join("bin/linear-api.json");
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(bytes) = std::fs::read(&path)
                && let Ok(issue) = serde_json::from_slice::<Value>(&bytes)
                && issue
                    .get("description")
                    .is_some_and(|description| description != before)
            {
                return issue;
            }
            assert!(
                Instant::now() < deadline,
                "{} never recorded the update: {:?}",
                path.display(),
                self.sent("issueUpdate")
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The GraphQL payloads the CLI sent whose document names `operation`.
    fn sent(&self, operation: &str) -> Vec<Value> {
        self.lines("bin/linear-api.log")
            .iter()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|p| p["query"].as_str().is_some_and(|q| q.contains(operation)))
            .collect()
    }
}

/// An exited hosted lane can close against an explicit merged delivery even
/// after its sandbox is gone. The proof survives on GitHub. A missing proof
/// leaves that box open and is reported on the confirmed close.
#[test]
fn an_explicit_merged_delivery_records_proved_boxes_when_a_hosted_lane_exits() {
    let body = "## Done-when evidence\n1: tests/a.rs first_row\n2: tests/a.rs second_row\n";
    let post_merge = "- [ ] Post-merge: Check deployment; Where: GitHub; Why after merge: The deployment follows merge; Deadline: +24h";
    for sandbox_gone in [true, false] {
        let missing = if sandbox_gone { "- [ ] third\n" } else { "" };
        let description = format!("{}{missing}{post_merge}\n", done_when(false));
        let state = if sandbox_gone {
            "In Progress"
        } else {
            "Verifying"
        };
        let mut fleet = Fleet::boxes_world(state, &description, body);
        fleet.answer("HARNESS_STATE", "exited");
        if sandbox_gone {
            fleet.answer("CLOSE_LINE", "closed=absent item=KEN-1");
            fleet.answer("LIST", "");
        } else {
            fleet.answer("LIST", "o/r/KEN-1\thosted\t-\tlane.example");
            fleet.can_preserve_branch();
            fleet.answer("CLOSE_LINE", &format!("preserved={MERGE_SHA}\nkept=none"));
            plant(&fleet.state_dir().join("provider-disk"), "w/ken-1/.git");
        }
        let mut lane = fleet.lane("KEN-1");
        lane.as_object_mut().unwrap().remove("cycle");
        fleet.write_lanes(vec![lane]);

        let answer = fleet.close(json!({
            "op": "close-lane", "item": "KEN-1", "delivery": {"pr": {"pr": 7}}
        }));
        assert_eq!(answer["result"]["word"], "closed", "{answer}");
        let notes = answer["result"]["notes"].as_array().unwrap();
        assert!(
            notes.contains(&json!("boxes-ticked by=close cause=lane-ended boxes=1,2")),
            "{answer}"
        );
        let issue = fleet.issue();
        let description = issue["description"].as_str().unwrap();
        assert!(description.contains("- [x] first\n  Evidence: tests/a.rs first_row"));
        assert!(description.contains("- [x] second\n  Evidence: tests/a.rs second_row"));
        assert!(description.contains("- [ ] Post-merge: Check deployment"));
        assert_eq!(issue["state"]["name"], state);
        assert_eq!(fleet.sent("issueUpdate").len(), 1);
        if sandbox_gone {
            assert_eq!(
                answer["result"]["observation"]["host_close"],
                "closed=absent item=KEN-1"
            );
            assert!(
                notes.contains(&json!("boxes-unticked cause=evidence-partial boxes=3")),
                "{answer}"
            );
            assert!(notes.contains(&json!("boxes-comment=posted")), "{answer}");
            assert!(description.contains("- [ ] third\n"));
            let comments = fleet.sent("commentCreate");
            assert_eq!(comments.len(), 1, "{comments:?}");
            let body = comments[0]["variables"]["input"]["body"].as_str().unwrap();
            assert!(
                body.lines()
                    .any(|line| line == "- Boxes without evidence: 3"),
                "{body}"
            );
        }
    }
}

/// Old position 1 now names an inserted criterion. Either an edit on the
/// next history page or an unread next page keeps that proof off the issue.
#[test]
fn a_named_close_leaves_numbered_proofs_for_manual_matching_when_history_is_unsafe() {
    let inserted = "## Done when\n\n- [ ] inserted\n- [ ] first\n- [ ] second\n";
    let mixed = "## Done-when evidence\n1: original first proof\n4: removed fourth proof\n";
    let edit = json!({"nodes": [{"createdAt": "2026-01-29T15:10:00.000Z",
        "updatedAt": "2026-01-29T15:10:00.001Z", "updatedDescription": true}],
        "pageInfo": {"hasNextPage": false, "endCursor": null}});
    for (description, body, second, cause, boxes, manual, dispose) in [
        (
            inserted,
            mixed,
            edit.clone(),
            "description-edited",
            "1,2,3",
            "1,4",
            false,
        ),
        (
            inserted,
            mixed,
            Value::Null,
            "history-unread",
            "1,2,3",
            "1,4",
            false,
        ),
        (
            inserted,
            mixed,
            Value::Null,
            "history-unread",
            "1,2,3",
            "1,4",
            true,
        ),
        (
            "## Done when\n\n- [ ] first\n",
            "## Done-when evidence\n2: removed second proof\n",
            edit.clone(),
            "description-edited",
            "1",
            "2",
            false,
        ),
    ] {
        let fleet = Fleet::boxes_world("In Progress", description, body);
        let mut issue = fleet.issue();
        issue["history_pages"] = json!({
            "": {"nodes": [{"createdAt": "2026-01-29T15:01:00.000Z",
                "updatedAt": "2026-01-29T15:01:00.000Z", "updatedDescription": null}],
                "pageInfo": {"hasNextPage": true, "endCursor": "next"}},
            "next": second,
        });
        std::fs::write(
            fleet.state_dir().join("bin/linear-api.json"),
            issue.to_string(),
        )
        .unwrap();
        let mut request = json!({
            "op": "close-lane", "item": "KEN-1", "delivery": {"pr": {"pr": 7}}
        });
        let disposal = json!({
            "by": "overseer", "id": "d-history", "reason": "match unchecked proofs manually", "of": "boxes"
        });
        if dispose {
            request["landing"] = json!({"disposed": disposal});
        }
        let answer = fleet.close(request);
        assert_eq!(answer["result"]["word"], "closed", "{answer}");
        let saved = fleet.fleet();
        let recorded = saved["fleet_log"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["kind"] == "landing-disposed");
        assert_eq!(recorded.is_some(), dispose, "{answer}");
        if let Some(row) = recorded {
            assert_eq!(row["item"], "KEN-1");
            for field in ["by", "id", "reason", "of"] {
                assert_eq!(row[field], disposal[field], "{row}");
            }
        }
        let notes = answer["result"]["notes"].as_array().unwrap();
        assert!(
            notes.contains(&json!(format!(
                "boxes-unticked cause=evidence-{cause} boxes={boxes} manual-match={manual}"
            ))),
            "{answer}"
        );
        assert!(notes.contains(&json!("boxes-comment=posted")), "{answer}");
        let comments = fleet.sent("commentCreate");
        assert_eq!(comments.len(), 1);
        assert!(
            comments[0]["variables"]["input"]["body"]
                .as_str()
                .unwrap()
                .lines()
                .any(|line| line == format!("- Numbered proofs to match manually: {manual}"))
        );
        assert_eq!(fleet.issue()["description"], description);
        assert_eq!(fleet.issue()["state"]["name"], "In Progress");
        assert!(fleet.sent("issueUpdate").is_empty());
        assert_eq!(
            fleet.sent("BoxDescriptionHistory").last().unwrap()["variables"]["after"],
            "next"
        );
    }

    let reordered = "## Done when\n\n- [ ] second\n- [ ] first\n";
    let proofs = "## Done-when evidence\n1: original first proof\n2: original second proof\n";
    let mut fleet = Fleet::boxes_world("Verifying", reordered, proofs);
    let mut issue = fleet.issue();
    issue["history_pages"] = json!({"": edit});
    std::fs::write(
        fleet.state_dir().join("bin/linear-api.json"),
        issue.to_string(),
    )
    .unwrap();
    let mut lane = fleet.lane("KEN-1");
    lane["launch_attempt"] = json!(OUTGOING_ATTEMPT);
    fleet.write_lanes(vec![lane]);
    let remote = fleet.state_dir().join("provider-disk/w/ken-1/tmp");
    let record = support::item_record(&remote, "KEN-1");
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::fs::write(record, "{}").unwrap();
    let removed =
        remove_verified_hosted_item_state(&fleet, &remote, Some("o/r#7"), Some(OUTGOING_ATTEMPT));
    assert_eq!(removed["ok"], true, "{removed}");
    fleet.answer("CLOSE_STATUS", "1");
    let bare = json!({"op": "close-lane", "item": "KEN-1", "landing": {"disposed": {
        "by": "overseer", "id": "d-7", "reason": "match the reordered proofs manually", "of": "boxes",
    }}});
    let mut named = bare.clone();
    named["delivery"] = json!({"pr": {"pr": 7}});
    named["require_merge"] = json!(true);
    let first = fleet.close(named);
    assert_eq!(first["result"]["word"], "unconfirmed", "{first}");
    let intent = &first["result"]["effect"]["report"]["intent"];
    assert_eq!(
        intent["box_gap"]["note"],
        "boxes-unticked cause=evidence-description-edited boxes=1,2 manual-match=1,2",
        "{first}"
    );

    let mut issue = fleet.issue();
    issue["history_pages"] = json!({
        "": {"nodes": [], "pageInfo": {"hasNextPage": true, "endCursor": "next"}},
        "next": null,
    });
    std::fs::write(
        fleet.state_dir().join("bin/linear-api.json"),
        issue.to_string(),
    )
    .unwrap();
    let retry = fleet.close(bare);
    assert_eq!(retry["result"]["word"], "unconfirmed", "{retry}");
    let renewed = &retry["result"]["effect"]["report"]["intent"];
    assert_eq!(renewed["id"], intent["id"], "{retry}");
    assert_eq!(renewed["box_gap"], intent["box_gap"], "{retry}");
    assert_eq!(
        renewed["box_gap_comment"], intent["box_gap_comment"],
        "{retry}"
    );
    assert!(
        retry["result"]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| {
                note.as_str()
                    .is_some_and(|note| note.contains("evidence-history-unread"))
            }),
        "{retry}"
    );
    assert_eq!(fleet.issue()["description"], reordered);
    assert_eq!(
        fleet.sent("BoxDescriptionHistory").last().unwrap()["variables"]["after"],
        "next"
    );
    assert!(fleet.sent("issueUpdate").is_empty());
}

#[test]
fn a_named_pull_close_on_an_open_item_releases_contained_branches() {
    let mut fleet = Fleet::boxes_world("Verifying", "", "");
    fleet.can_preserve_branch();
    let mut lane = fleet.lane("KEN-1");
    lane["status"] = json!("stopped");
    lane["sandbox"] = json!("standing");
    lane.as_object_mut().unwrap().remove("repo");
    fleet.write_lanes(vec![lane]);
    let worktree = fleet.state_dir().join("bin/worktree");
    write_executable(
        &worktree,
        "#!/bin/sh\n[ \"$*\" = 'release-branches KEN-1' ] || exit 2\necho 'worktree-branch-deleted: ken-1'\n",
    );
    fleet
        .env
        .push(("WORKTREE_CLI".to_owned(), worktree.display().to_string()));
    let answer = fleet.close(json!({
        "op": "close-lane", "item": "KEN-1", "delivery": {"pr": {"repo": "o/r", "pr": 7}},
    }));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    assert_eq!(
        answer["result"]["observation"]["branches"]["deleted"],
        json!(["ken-1"]),
        "{answer}"
    );
    assert_eq!(fleet.issue()["state"]["name"], "Verifying");
    let calls = fleet.provider_calls();
    assert!(
        calls
            .iter()
            .any(|call| call == "close --item KEN-1 --preserve-branch"),
        "{calls:?}"
    );
}

/// An edit after the history answer must fail the description check
/// in the real completion command, for either named write mode.
#[test]
fn named_numbered_writes_recheck_the_description_used_by_completion() {
    let description = done_when(false);
    let replaced = "## Done when\n\n- [ ] replacement\n- [ ] second\n";
    for (proof, manual) in [
        ("1: first proof\n", "1"),
        ("1: first proof\n2: second proof\n", "1,2"),
    ] {
        let body = format!("## Done-when evidence\n{proof}");
        let fleet = Fleet::boxes_world("In Progress", &description, &body);
        let mut issue = fleet.issue();
        issue["description_after_history"] = json!(replaced);
        std::fs::write(
            fleet.state_dir().join("bin/linear-api.json"),
            issue.to_string(),
        )
        .unwrap();
        let answer = fleet.close(json!({
            "op": "close-lane", "item": "KEN-1", "delivery": {"pr": {"pr": 7}}
        }));
        assert_eq!(answer["result"]["word"], "closed", "{answer}");
        let notes = answer["result"]["notes"].as_array().unwrap();
        assert!(
            notes.contains(&json!(format!(
                "boxes-unticked cause=evidence-description-edited boxes=1,2 manual-match={manual}"
            ))),
            "{answer}"
        );
        assert!(notes.contains(&json!("boxes-comment=posted")), "{answer}");
        assert_eq!(fleet.issue()["description"], replaced);
        assert_eq!(fleet.issue()["state"]["name"], "In Progress");
        assert!(fleet.sent("issueUpdate").is_empty());
        assert_eq!(fleet.sent("BoxDescriptionHistory").len(), 1);
    }
}

/// Linear can return a rejected mutation receipt with a successful HTTP
/// status and command exit. The close still confirms and reports the failure.
#[test]
fn a_rejected_tracker_comment_does_not_report_posted_on_a_confirmed_close() {
    let fleet = Fleet::boxes_world("Verifying", &done_when(false), "## Summary\nLanded");
    let mut issue = fleet.issue();
    issue["comment_success"] = json!(false);
    std::fs::write(
        fleet.state_dir().join("bin/linear-api.json"),
        issue.to_string(),
    )
    .unwrap();
    let answer = fleet.close(json!({
        "op": "close-lane", "item": "KEN-1", "delivery": {"pr": {"pr": 7}}
    }));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    let notes = answer["result"]["notes"].as_array().unwrap();
    assert!(notes.contains(&json!("boxes-comment=failed")), "{answer}");
    assert!(
        notes.contains(&json!("boxes-unticked cause=evidence-absent boxes=1,2")),
        "{answer}"
    );
    assert_eq!(fleet.sent("commentCreate").len(), 1);
}

/// A provider holds a named-delivery close unconfirmed until the operator
/// records its outcome. This route keeps the proof gap with the confirmed
/// intent and fleet log, with the comment explicitly unattempted.
#[test]
fn operator_confirmation_reports_the_current_named_delivery_evidence_gap() {
    for (bare_retry, restore_history, restore_update, bind_attempt) in [
        (false, false, false, false),
        (true, false, false, false),
        (false, true, false, false),
        (false, false, true, false),
        (false, true, false, true),
        (false, false, true, true),
    ] {
        let recover = restore_history || restore_update;
        let body = if recover {
            "## Done-when evidence\n1: first proof\n2: second proof\n"
        } else {
            "## Summary\nWork landed"
        };
        let state = if restore_update { "Done" } else { "Verifying" };
        let mut fleet = Fleet::boxes_world(state, &done_when(false), body);
        let issue_file = fleet.state_dir().join("bin/linear-api.json");
        let initial_issue = fleet.issue();
        if restore_history {
            let mut issue = initial_issue.clone();
            issue["history_pages"] = json!({"": null});
            std::fs::write(&issue_file, issue.to_string()).unwrap();
        }
        if restore_update {
            let mut issue = initial_issue.clone();
            issue["codes"] = json!({"UpdateIssue": 502});
            std::fs::write(&issue_file, issue.to_string()).unwrap();
        }
        fleet.can_preserve_branch();
        fleet.answer("HARNESS_STATE", "exited");
        fleet.answer("CLOSE_STATUS", "1");
        let mut lane = fleet.lane("KEN-1");
        lane.as_object_mut().unwrap().remove("cycle");
        if bind_attempt {
            lane["launch_attempt"] = json!(OUTGOING_ATTEMPT);
            if restore_update {
                lane["pending_pr"] = json!({"repo": "o/r", "pr": 7});
            }
            let remote = fleet.state_dir().join("provider-disk/w/ken-1/tmp");
            let item = support::item_record(&remote, "KEN-1");
            std::fs::create_dir_all(item.parent().unwrap()).unwrap();
            std::fs::write(item, "{}").unwrap();
            let removed = remove_verified_hosted_item_state(
                &fleet,
                &remote,
                Some("o/r#7"),
                Some(OUTGOING_ATTEMPT),
            );
            assert_eq!(removed["ok"], true, "{removed}");
        }
        fleet.write_lanes(vec![lane]);
        let bare = json!({"op": "close-lane", "item": "KEN-1"});
        let mut request = bare.clone();
        request["delivery"] = json!({"pr": {"pr": 7}});
        if bind_attempt {
            request["require_merge"] = json!(true);
        }
        let mut initial = request.clone();
        if restore_update {
            initial["landing"] = json!({"disposed": {
                "by": "overseer", "id": "d-1", "reason": "tracker update unconfirmed", "of": "boxes",
            }});
        }
        let first = fleet.close(initial);
        assert_eq!(first["result"]["word"], "unconfirmed", "{first}");
        assert_eq!(
            first["result"]["observation"]["host_close"], "failed",
            "{first}"
        );
        let first_intent = &first["result"]["effect"]["report"]["intent"];
        assert_eq!(
            first_intent["close_attempt"]["authorization"]["basis"],
            if bind_attempt { "merge" } else { "independent" }
        );
        let held = if bare_retry {
            let repeat = fleet.close(bare.clone());
            assert_eq!(repeat["result"]["word"], "unconfirmed", "{repeat}");
            assert_eq!(
                repeat["result"]["observation"]["host_close"], "failed",
                "{repeat}"
            );
            repeat
        } else {
            first.clone()
        };
        let intent = &held["result"]["effect"]["report"]["intent"];
        assert_eq!(intent["id"], first_intent["id"], "{held}");
        let note = if restore_update {
            assert_eq!(intent["disposed"]["of"], "boxes", "{held}");
            "boxes-unknown cause=unconfirmed"
        } else if restore_history {
            "boxes-unticked cause=evidence-history-unread boxes=1,2 manual-match=1,2"
        } else {
            "boxes-unticked cause=evidence-absent boxes=1,2"
        };
        let gap = json!({
            "note": note,
            "comment_at_confirmation": "not-attempted",
        });
        assert_eq!(intent["box_gap"], gap, "{held}");
        if restore_history {
            let unchecked = fleet.close(bare.clone());
            assert_eq!(unchecked["result"]["word"], "unconfirmed", "{unchecked}");
            let unchecked_intent = &unchecked["result"]["effect"]["report"]["intent"];
            assert_eq!(unchecked_intent["id"], intent["id"], "{unchecked}");
            assert_eq!(unchecked_intent["box_gap"], gap, "{unchecked}");
            assert!(fleet.sent("issueUpdate").is_empty());
        }
        let confirmed_gap = if recover {
            std::fs::write(&issue_file, initial_issue.to_string()).unwrap();
            if bind_attempt {
                let gh = fleet.state_dir().join("bin/gh.json");
                let mut pulls: Value =
                    serde_json::from_str(&std::fs::read_to_string(&gh).unwrap()).unwrap();
                let mut competing = pulls["repos/o/r/pulls/7"].clone();
                competing["body"]["number"] = json!(8);
                pulls["repos/o/r/pulls/8"] = competing;

                let mut other = request.clone();
                other["delivery"] = json!({"pr": {"repo": "o/r", "pr": 8}});
                let updates = fleet.sent("issueUpdate");
                for timeline_available in [false, true] {
                    if timeline_available {
                        let mut timeline = pulls["graphql number=7 cursor="].clone();
                        timeline["body"]["data"]["repository"]["pullRequest"]["number"] = json!(8);
                        pulls["graphql number=8 cursor="] = timeline;
                    }
                    std::fs::write(&gh, pulls.to_string()).unwrap();

                    let refused = fleet.close(other.clone());
                    assert_eq!(
                        refused["refusal"]["key"], "merge-delivery-mismatch",
                        "{refused}"
                    );
                    assert_eq!(fleet.sent("issueUpdate"), updates);
                }
            }
            let recheck = if bind_attempt {
                assert!(fleet.lane("KEN-1")["cycle"].is_null());
                let mut retry = bare.clone();
                if restore_update {
                    retry["mode"] = json!("if-terminal");
                    let mut reopened = initial_issue.clone();
                    reopened["state"] = json!({"name": "Verifying", "type": "started"});
                    std::fs::write(&issue_file, reopened.to_string()).unwrap();
                    let calls = fleet.provider_calls();
                    let intents = fleet.fleet()["intents"].clone();
                    let refused = fleet.close(retry.clone());
                    assert_eq!(refused["refusal"]["key"], "item-open", "{refused}");
                    assert_eq!(fleet.provider_calls(), calls);
                    assert_eq!(fleet.fleet()["intents"], intents);
                    std::fs::write(&issue_file, initial_issue.to_string()).unwrap();
                }
                retry["landing"] = json!({"disposed": {
                    "by": "overseer", "id": "d-1", "reason": "retry the held check", "of": "boxes",
                }});
                retry
            } else {
                request.clone()
            };
            let close_calls = || {
                fleet
                    .provider_calls()
                    .iter()
                    .filter(|call| call.starts_with("close "))
                    .count()
            };
            let before = close_calls();
            let rechecked = fleet.close(recheck);
            assert_eq!(rechecked["result"]["word"], "unconfirmed", "{rechecked}");
            if restore_update && bind_attempt {
                assert_eq!(
                    rechecked["result"]["observation"]["host_close"], "failed",
                    "{rechecked}"
                );
                assert_eq!(close_calls(), before + 1);
            }
            let renewed = &rechecked["result"]["effect"]["report"]["intent"];
            assert_eq!(renewed["id"], intent["id"], "{rechecked}");
            assert_eq!(
                fleet.sent("issueUpdate").len(),
                usize::from(restore_update) + 1
            );
            let description = fleet.issue()["description"].as_str().unwrap().to_owned();
            assert!(description.contains("- [x] first"), "{description}");
            assert!(description.contains("- [x] second"), "{description}");
            assert!(renewed["box_gap"].is_null(), "{rechecked}");
            if bind_attempt {
                let proof = &renewed["held_delivery"]["proof"];
                assert_eq!(proof["key"], json!({"repo": "o/r", "kind": "pr", "pr": 7}));
                assert_eq!(proof["named"], true);
                assert!(fleet.lane("KEN-1")["cycle"].is_null());
            }
            Value::Null
        } else {
            gap
        };
        let confirmed = reply(&fleet.op(&json!({
            "op": "record-outcome", "intent_id": intent["id"], "outcome": "confirmed",
        })));
        assert_eq!(
            confirmed["result"]["report"]["recorded_now"], true,
            "{confirmed}"
        );
        assert_eq!(fleet.lane("KEN-1")["status"], "done");
        assert_eq!(
            confirmed["result"]["report"]["intent"]["box_gap"], confirmed_gap,
            "{confirmed}"
        );
        let saved = fleet.fleet();
        let row = saved["fleet_log"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["kind"] == "close")
            .unwrap();
        assert_eq!(row["box_gap"], confirmed_gap, "{row}");
        assert_eq!(fleet.close(request)["result"]["word"], "closed");
        assert!(fleet.sent("commentCreate").is_empty());
    }
}

/// A merged item its lane left with branch-provable boxes open, in
/// Verifying or Done, its sandbox gone, its harness exited, or its lane
/// parked on or relaunched over the pull request that merged, has the boxes the merged pull
/// request's `## Done-when evidence` section proves ticked by the close,
/// `close-lane` or a direct `close-owned-resources`, through the linear
/// package's own `issues complete`, each Evidence line citing the merge and
/// the close's cause, and the state the command sets. Missing proof refuses
/// the close before any tracker write. A retry keeps the admitted checklist
/// mode. Its boxes disposal records the evidence gap on confirmation. A
/// canceled or Duplicate item gets no completion, whatever ground the close
/// took.
#[test]
fn a_merged_items_proved_boxes_are_ticked_by_the_close_where_its_lane_could_not() {
    const NO_EVIDENCE: &str = "## Summary\n- work\n";
    let proved = "## Summary\n- work\n\n## Done-when evidence\n1: tests/a.rs first_row\n2: tests/a.rs second_row\n\n## Test Plan\n- rows\n";
    let one = "## Done-when evidence\n1: tests/a.rs first_row\n";
    struct Case {
        name: &'static str,
        state: &'static str,
        ticked: bool,
        body: &'static str,
        note: Option<&'static str>,
        after: &'static str,
        comment: Option<(&'static str, &'static str)>,
        /// The mailbox read fails and the provider lists no sandbox for
        /// the item: the terminal close's `host-absent` ground.
        absent: bool,
        /// The provider reads the lane's harness exited.
        exited: bool,
        /// The record that names the lane's own pull request, which merged,
        /// where the record holds no cycle: `parked` (the lane parked on
        /// it) or `pending_pr` (a relaunch kept it). The close's own GitHub
        /// read proves the merge.
        wait: Option<&'static str>,
        op: &'static str,
    }
    let cases = [
        Case {
            name: "sandbox gone, both proved",
            state: "Verifying",
            ticked: false,
            body: proved,
            note: Some("boxes-ticked by=close cause=lane-ended boxes=1,2"),
            after: "Done",
            comment: None,
            absent: false,
            exited: false,
            wait: None,
            op: "close-lane",
        },
        Case {
            name: "Done, its sandbox gone from the provider",
            state: "Done",
            ticked: false,
            body: proved,
            note: Some("boxes-ticked by=close cause=sandbox-gone boxes=1,2"),
            after: "Done",
            comment: None,
            absent: true,
            exited: false,
            wait: None,
            op: "close-lane",
        },
        Case {
            name: "Done by the integration, the lane ended",
            state: "Done",
            ticked: false,
            body: proved,
            note: Some("boxes-ticked by=close cause=lane-ended boxes=1,2"),
            after: "Done",
            comment: None,
            absent: false,
            exited: false,
            wait: None,
            op: "close-lane",
        },
        Case {
            name: "one box without evidence",
            state: "Verifying",
            ticked: false,
            body: one,
            note: Some("boxes-unticked cause=evidence-partial boxes=2"),
            after: "Verifying",
            comment: Some(("with evidence: 1", "without evidence: 2")),
            absent: false,
            exited: false,
            wait: None,
            op: "close-lane",
        },
        Case {
            name: "no evidence section",
            state: "Verifying",
            ticked: false,
            body: NO_EVIDENCE,
            note: Some("boxes-unticked cause=evidence-absent boxes=1,2"),
            after: "Verifying",
            comment: Some(("with evidence: none", "without evidence: 1,2")),
            absent: false,
            exited: false,
            wait: None,
            op: "close-lane",
        },
        Case {
            name: "the lane completed it",
            state: "Verifying",
            ticked: true,
            body: proved,
            note: None,
            after: "Verifying",
            comment: None,
            absent: false,
            exited: false,
            wait: None,
            op: "close-lane",
        },
        Case {
            name: "Verifying, its harness exited, through close-lane",
            state: "Verifying",
            ticked: false,
            body: proved,
            note: Some("boxes-ticked by=close cause=lane-ended boxes=1,2"),
            after: "Done",
            comment: None,
            absent: false,
            exited: true,
            wait: None,
            op: "close-lane",
        },
        Case {
            name: "Verifying, its harness exited, through close-owned-resources",
            state: "Verifying",
            ticked: false,
            body: proved,
            note: Some("boxes-ticked by=close cause=lane-ended boxes=1,2"),
            after: "Done",
            comment: None,
            absent: false,
            exited: true,
            wait: None,
            op: "close-owned-resources",
        },
        Case {
            name: "Verifying, parked on its merged pull request, through close-lane",
            state: "Verifying",
            ticked: false,
            body: proved,
            note: Some("boxes-ticked by=close cause=lane-ended boxes=1,2"),
            after: "Done",
            comment: None,
            absent: false,
            exited: false,
            wait: Some("parked"),
            op: "close-lane",
        },
        Case {
            name: "Verifying, parked on its merged pull request, through close-owned-resources",
            state: "Verifying",
            ticked: false,
            body: proved,
            note: Some("boxes-ticked by=close cause=lane-ended boxes=1,2"),
            after: "Done",
            comment: None,
            absent: false,
            exited: false,
            wait: Some("parked"),
            op: "close-owned-resources",
        },
        Case {
            name: "Verifying, its pending_pr merged and its harness exited, through close-lane",
            state: "Verifying",
            ticked: false,
            body: proved,
            note: Some("boxes-ticked by=close cause=lane-ended boxes=1,2"),
            after: "Done",
            comment: None,
            absent: false,
            exited: true,
            wait: Some("pending_pr"),
            op: "close-lane",
        },
        Case {
            name: "Verifying, its pending_pr merged and its harness exited, through close-owned-resources",
            state: "Verifying",
            ticked: false,
            body: proved,
            note: Some("boxes-ticked by=close cause=lane-ended boxes=1,2"),
            after: "Done",
            comment: None,
            absent: false,
            exited: true,
            wait: Some("pending_pr"),
            op: "close-owned-resources",
        },
        Case {
            name: "one box without evidence, through close-owned-resources",
            state: "Verifying",
            ticked: false,
            body: one,
            note: Some("boxes-unticked cause=evidence-partial boxes=2"),
            after: "Verifying",
            comment: Some(("with evidence: 1", "without evidence: 2")),
            absent: false,
            exited: true,
            wait: None,
            op: "close-owned-resources",
        },
        Case {
            name: "Canceled, through close-lane",
            state: "Canceled",
            ticked: false,
            body: proved,
            note: None,
            after: "Canceled",
            comment: None,
            absent: false,
            exited: true,
            wait: None,
            op: "close-lane",
        },
        Case {
            name: "Canceled, through a bare close-owned-resources",
            state: "Canceled",
            ticked: false,
            body: proved,
            note: None,
            after: "Canceled",
            comment: None,
            absent: false,
            exited: true,
            wait: None,
            op: "close-owned-resources",
        },
        Case {
            name: "Duplicate, through a bare close-owned-resources",
            state: "Duplicate",
            ticked: false,
            body: proved,
            note: None,
            after: "Duplicate",
            comment: None,
            absent: false,
            exited: true,
            wait: None,
            op: "close-owned-resources",
        },
    ];
    for case in cases {
        let name = case.name;
        let mut fleet = Fleet::boxes_world(case.state, &done_when(case.ticked), case.body);
        if case.absent {
            for (name, value) in MAIL_UNREACHABLE {
                fleet.answer(name, value);
            }
            fleet.answer("LIST", "lane.example:/srv/other/ken-9\tbusy");
        }
        if case.exited {
            fleet.answer("HARNESS_STATE", "exited");
        }
        if let Some(wait) = case.wait {
            let mut lane = fleet.lane("KEN-1");
            lane.as_object_mut().unwrap().remove("cycle");
            lane[wait] = json!({"pr": 7, "repo": "o/r", "head": "abc"});
            if wait == "parked" {
                lane["status"] = json!("parked");
                lane["parked"]["at"] = json!("2026-01-29T16:00:00Z");
            }
            fleet.write_lanes(vec![lane]);
        }
        let before = fleet.issue()["description"].clone();
        let mut request = json!({"op": case.op, "item": "KEN-1"});
        let open = case.comment.is_some();
        if open {
            let answer = fleet.close(request.clone());
            assert_eq!(
                answer["refusal"]["key"], "boxes-unsettled",
                "{name}: {answer}"
            );
            let fields = refusal_fields(&answer);
            let cause = case.note.unwrap().split_whitespace().nth(1).unwrap();
            assert_eq!(
                format!("cause={}", fields["cause"]),
                cause,
                "{name}: {fields:?}"
            );
            assert_eq!(fleet.lane("KEN-1")["status"], "running", "{name}");
            assert!(
                fleet.sent("commentCreate").is_empty(),
                "{name}: nothing posted"
            );
            assert!(
                !fleet
                    .provider_calls()
                    .iter()
                    .any(|l| l.starts_with("stop ")),
                "{name}: a refused close stops nothing"
            );
            if case.body == NO_EVIDENCE {
                let mut named = request.clone();
                named["delivery"] = json!({"pr": {"pr": 7}});
                let retry = fleet.close(named);
                assert_eq!(retry["refusal"]["key"], "boxes-unsettled", "{retry}");
                assert!(fleet.sent("issueUpdate").is_empty());
            }
            let disposed = json!({"by": "overseer", "id": "1769700000-9-31",
                "reason": "the lane wrote no evidence", "of": "boxes"});
            // A direct request names its disposal at its top level.
            if case.op == "close-owned-resources" {
                request["disposed"] = disposed;
            } else {
                request["landing"] = json!({ "disposed": disposed });
            }
        }
        let answer = fleet.close(request);
        let result = &answer["result"];
        assert_eq!(answer["ok"], true, "{name}: {answer}");
        // A direct close with no landing notes answers none.
        let notes: Vec<&str> = result["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|n| n.starts_with("boxes-"))
            .collect();
        let mut want: Vec<&str> = case.note.into_iter().collect();
        if open {
            want.push("boxes-comment=posted");
        }
        assert_eq!(notes, want, "{name}");
        let disposed: Vec<Value> = fleet.fleet()["fleet_log"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["kind"] == "landing-disposed")
            .cloned()
            .collect();
        if open {
            assert_eq!(disposed.len(), 1, "{name}: {disposed:?}");
            assert_eq!(disposed[0]["of"], "boxes", "{name}");
            assert_eq!(disposed[0]["by"], "overseer", "{name}");
            assert_eq!(disposed[0]["id"], "1769700000-9-31", "{name}");
        } else {
            assert!(disposed.is_empty(), "{name}: {disposed:?}");
        }
        let updates_expected = case.note.is_some_and(|n| n.starts_with("boxes-ticked"));
        let issue = if updates_expected {
            fleet.issue_after_update(&before)
        } else {
            fleet.issue()
        };
        assert_eq!(issue["state"]["name"], case.after, "{name}: {issue}");
        let description = issue["description"].as_str().unwrap();
        let updates = fleet.sent("issueUpdate");
        if updates_expected {
            let cause = if case.absent {
                "sandbox-gone"
            } else {
                "lane-ended"
            };
            for (n, row) in [("first", "first_row"), ("second", "second_row")] {
                let proof = format!(
                    "- [x] {n}\n  Evidence: tests/a.rs {row} (merged as {MERGE_SHA} in o/r#7; ticked-by=close cause={cause})\n"
                );
                assert!(description.contains(&proof), "{name}: {description}");
            }
            assert_eq!(updates.len(), 1, "{name}: one update: {updates:?}");
        } else {
            assert_eq!(issue["description"], before, "{name}");
            assert!(updates.is_empty(), "{name}: no update: {updates:?}");
        }
        let comments = fleet.sent("commentCreate");
        match case.comment {
            Some((with, without)) => {
                assert_eq!(comments.len(), 1, "{name}: one comment: {comments:?}");
                let body = comments[0]["variables"]["input"]["body"].as_str().unwrap();
                assert!(
                    body.lines()
                        .any(|line| line.strip_prefix("- Boxes ") == Some(with))
                        && body
                            .lines()
                            .any(|line| line.strip_prefix("- Boxes ") == Some(without)),
                    "{name}: {body}"
                );
            }
            None => assert!(comments.is_empty(), "{name}: no comment: {comments:?}"),
        }
        if case.note.is_none() {
            assert_eq!(
                fleet
                    .lines("bin/gh.log")
                    .iter()
                    .filter(|l| l.contains("pulls/7"))
                    .count(),
                1,
                "{name}: only the consumer notice read is owed for an item the lane completed"
            );
        }
        assert_eq!(fleet.lane("KEN-1")["status"], "done", "{name}");
    }

    // A box ticked with no Evidence line is one the command refuses on, so
    // the section's line for it is given beside the open box's.
    let fleet = Fleet::boxes_world(
        "Verifying",
        "## Done when\n\n- [x] first\n- [ ] second\n",
        proved,
    );
    let before = fleet.issue()["description"].clone();
    let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
    let notes: Vec<&str> = answer["result"]["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|n| n.starts_with("boxes-"))
        .collect();
    assert_eq!(
        notes,
        ["boxes-ticked by=close cause=lane-ended boxes=1,2"],
        "{answer}"
    );
    assert_eq!(
        fleet.issue_after_update(&before)["state"]["name"],
        "Done",
        "{answer}"
    );

    let box_notes = |answer: &Value| -> Vec<String> {
        answer["result"]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .filter(|n| n.starts_with("boxes-"))
            .map(str::to_owned)
            .collect()
    };
    let disposed = |request: &mut Value| {
        request["landing"] = json!({"disposed": {"by": "owner-directive", "id": "d-1",
            "reason": "boxes completed by hand", "of": "boxes"}});
    };

    // A completion left open refuses the close by its state and cause, with
    // nothing posted; a Done item is read by no duty again, so the close its
    // disposal ends names the completion in one comment there. A write
    // Linear answers with a 5xx may have landed: it is unknown, never failed.
    for (case, state, body, operation, refusal, notes) in [
        (
            "its checklist read loses the pull request",
            "Done",
            proved,
            None,
            ("unticked", "pr-missing"),
            ["boxes-unticked cause=pr-missing", "boxes-comment=posted"],
        ),
        (
            "its completion unconfirmed",
            "Verifying",
            proved,
            Some("UpdateIssue"),
            ("unknown", "unconfirmed"),
            ["boxes-unknown cause=unconfirmed", ""],
        ),
        (
            "its comment unconfirmed",
            "Done",
            one,
            Some("CreateComment"),
            ("unticked", "evidence-partial"),
            [
                "boxes-unticked cause=evidence-partial boxes=2",
                "boxes-comment=unknown",
            ],
        ),
    ] {
        let fleet = Fleet::boxes_world(state, &done_when(false), body);
        if operation.is_none() {
            // The live notice check must succeed before the independent
            // checklist read can report a missing PR. Repeat that pair on
            // the disposal request; disposal waives only the checklist.
            let bin = fleet.state_dir().join("bin");
            std::fs::rename(bin.join("gh"), bin.join("gh-response")).unwrap();
            write_executable(
                &bin.join("gh"),
                r#"#!/bin/sh
root=${0%/*}
if [ "$*" = 'api repos/o/r/pulls/7' ]; then
    reads=$(grep -Fxc -- "$*" "$root/gh.log" 2>/dev/null || true)
    if [ "$(( ${reads:-0} % 2 ))" = 1 ]; then
        printf '%s\n' "$*" >> "$root/gh.log"
        printf '%s\n' 'gh: Not Found (HTTP 404)' >&2
        exit 1
    fi
fi
exec "$root/gh-response" "$@"
"#,
            );
        }
        if let Some(operation) = operation {
            let path = fleet.state_dir().join("bin/linear-api.json");
            let mut world: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            world["codes"] = json!({ operation: 502 });
            std::fs::write(&path, world.to_string()).unwrap();
        }
        let mut request = json!({"op": "close-lane", "item": "KEN-1"});
        let answer = fleet.close(request.clone());
        assert_eq!(
            answer["refusal"]["key"], "boxes-unsettled",
            "{case}: {answer}"
        );
        let fields = refusal_fields(&answer);
        assert_eq!(
            (fields["state"].as_str(), fields["cause"].as_str()),
            refusal,
            "{case}"
        );
        assert_eq!(fleet.lane("KEN-1")["status"], "running", "{case}");
        assert!(fleet.sent("commentCreate").is_empty(), "{case}");
        disposed(&mut request);
        let answer = fleet.close(request);
        assert_eq!(answer["result"]["word"], "closed", "{case}: {answer}");
        let want: Vec<&str> = notes.into_iter().filter(|n| !n.is_empty()).collect();
        assert_eq!(box_notes(&answer), want, "{case}: {answer}");
        if case == "its checklist read loses the pull request" {
            let comments = fleet.sent("commentCreate");
            assert_eq!(comments.len(), 1, "{comments:?}");
            let body = comments[0]["variables"]["input"]["body"].as_str().unwrap();
            assert!(body.contains("boxes-unticked cause=pr-missing"), "{body}");
        }
    }

    // A provider close that fails leaves the close unconfirmed, which is
    // asked again: the comment waits for the close that confirms and is
    // posted once.
    for (case, operator_settled) in [("refused", false), ("operator settled", true)] {
        let mut fleet = Fleet::boxes_world("Verifying", &done_when(false), one);
        fleet.answer("CLOSE_STATUS", "1");
        let mut request = json!({"op": "close-lane", "item": "KEN-1"});
        disposed(&mut request);
        let bare = json!({"op": "close-lane", "item": "KEN-1"});
        for retry in [request, bare.clone()] {
            let answer = fleet.close(retry);
            assert_eq!(answer["result"]["word"], "unconfirmed", "{case}: {answer}");
            assert!(
                !box_notes(&answer)
                    .iter()
                    .any(|n| n.starts_with("boxes-comment")),
                "{case}: {answer}"
            );
        }
        assert_eq!(fleet.sent("commentCreate"), Vec::<Value>::new(), "{case}");
        if operator_settled {
            let mut saved = fleet.fleet();
            let intent = saved["intents"][0].as_object_mut().unwrap();
            assert!(intent["close_attempt"].is_object());
            let gap = intent["box_gap"].clone();
            // A close stored before checklist keys were recorded still has
            // the exact named PR in its attempt authorization.
            intent.remove("box_check_delivery");
            std::fs::write(fleet.fleet_path(), saved.to_string()).unwrap();

            let issue_file = fleet.state_dir().join("bin/linear-api.json");
            let issue = fleet.issue();
            let mut unread = issue.clone();
            unread["codes"] = json!({"BoxItem": 502});
            std::fs::write(&issue_file, unread.to_string()).unwrap();
            let answer = fleet.close(bare.clone());
            assert_eq!(answer["result"]["word"], "unconfirmed", "{answer}");
            assert_eq!(fleet.fleet()["intents"][0]["box_gap"], gap, "{answer}");

            let mut settled = issue;
            settled["description"] = json!(done_when(true));
            settled["state"] = json!({"name": "Done", "type": "completed"});
            std::fs::write(&issue_file, settled.to_string()).unwrap();
            let answer = fleet.close(bare.clone());
            assert_eq!(answer["result"]["word"], "unconfirmed", "{answer}");
            let intent = &fleet.fleet()["intents"][0];
            assert!(
                intent["box_gap"].is_null(),
                "the conclusive check clears the held gap: {intent}"
            );
            assert_eq!(
                intent["box_check_delivery"],
                json!({"repo": "o/r", "pr": 7})
            );
            assert!(fleet.sent("issueUpdate").is_empty());
        }
        fleet.answer("CLOSE_STATUS", "0");
        let answer = fleet.close(bare);
        assert_eq!(answer["result"]["word"], "closed", "{case}: {answer}");
        assert_eq!(
            fleet.sent("commentCreate").len(),
            usize::from(!operator_settled),
            "{case}: {answer}"
        );
        let fleet = fleet.fleet();
        let closed = fleet["fleet_log"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["kind"] == "close")
            .unwrap();
        assert_eq!(closed["box_gap"].is_null(), operator_settled, "{closed}");
    }
}

/// A direct `close-owned-resources` request with no stated ground over a
/// local lane whose harness still runs refuses `lane-live` before it writes
/// to the tracker, though a relaunch kept the phase's merge, every box
/// proved, on the record: the item keeps its description and gets no
/// comment.
#[test]
fn a_direct_close_of_a_live_lane_refuses_before_any_tracker_write() {
    let fleet = Fleet::boxes_world(
        "Verifying",
        &done_when(false),
        "## Done-when evidence\n1: tests/a.rs first_row\n2: tests/a.rs second_row\n",
    );
    let harness = Owned::sleep();
    let mut lane = record("KEN-1", "running", Some(&harness), fleet.state_dir());
    lane["tracker"] = json!("linear");
    lane["repo"] = json!("o/r");
    lane.as_object_mut().unwrap().remove("pending_pr");
    lane["cycle"] = json!({"pr": 7, "repo": "o/r", "stamps": {"merged": "2026-01-29T16:20:00Z"}});
    fleet.write_lanes(vec![lane]);
    let before = fleet.issue()["description"].clone();
    let answer = fleet.close(json!({"op": "close-owned-resources", "item": "KEN-1"}));
    assert_eq!(answer["refusal"]["key"], "lane-live", "{answer}");
    assert_eq!(fleet.issue()["description"], before);
    assert!(fleet.sent("issueUpdate").is_empty());
    assert!(fleet.sent("commentCreate").is_empty());
    assert_eq!(fleet.lane("KEN-1")["status"], "running");
}

#[test]
fn an_unknown_legacy_checklist_mode_cannot_use_implicit_numbered_proof() {
    let reordered = "## Done when\n\n- [ ] second\n- [ ] first\n";
    let proofs = "## Done-when evidence\n1: original first proof\n2: original second proof\n";
    let mut fleet = Fleet::boxes_world("Verifying", reordered, proofs);
    let issue_file = fleet.state_dir().join("bin/linear-api.json");
    let issue = fleet.issue();
    let mut unread = issue.clone();
    unread["codes"] = json!({"BoxItem": 502});
    std::fs::write(&issue_file, unread.to_string()).unwrap();
    fleet.answer("CLOSE_STATUS", "1");
    let bare = json!({"op": "close-lane", "item": "KEN-1", "landing": {"disposed": {
        "by": "overseer", "id": "d-7", "reason": "fixture checklist unread", "of": "boxes",
    }}});
    let mut named = bare.clone();
    named["delivery"] = json!({"pr": {"pr": 7}});
    let held = fleet.close(named);
    assert_eq!(held["result"]["word"], "unconfirmed", "{held}");
    let mut state = fleet.fleet();
    let legacy = state["intents"][0].as_object_mut().unwrap();
    for key in ["held_delivery", "checklist_pending", "box_check_delivery"] {
        legacy.remove(key);
    }
    assert!(!legacy["cycle"].is_null(), "{held}");
    std::fs::write(fleet.fleet_path(), state.to_string()).unwrap();
    std::fs::write(issue_file, issue.to_string()).unwrap();
    fleet.answer("CLOSE_STATUS", "0");
    let closed = fleet.close(bare);
    assert_eq!(closed["result"]["word"], "closed", "{closed}");
    let intent = &closed["result"]["effect"]["report"]["intent"];
    assert_eq!(
        intent["held_delivery"]["proof"]["key"],
        json!({"repo": "o/r", "kind": "pr", "pr": 7}),
        "{intent}"
    );
    assert!(
        intent["held_delivery"]["proof"]["named"].is_null(),
        "{intent}"
    );
    assert_eq!(fleet.issue()["description"], reordered);
    assert!(fleet.sent("BoxDescriptionHistory").is_empty());
    assert!(fleet.sent("issueUpdate").is_empty());
}

#[test]
fn a_held_implicit_check_can_settle_after_the_live_cycle_is_removed() {
    let fleet = Fleet::boxes_world("Verifying", &done_when(false), "## Summary\nWork landed");
    let request = json!({"op": "close-lane", "item": "KEN-1"});
    let refused = fleet.close(request.clone());
    assert_eq!(refused["refusal"]["key"], "boxes-unsettled", "{refused}");
    let mut state = fleet.fleet();
    let held = state["intents"][0].clone();
    assert_eq!(held["checklist_pending"], true, "{held}");
    assert_eq!(held["held_delivery"]["proof"]["named"], false, "{held}");
    assert!(
        !state["lanes"][0]
            .as_object_mut()
            .unwrap()
            .remove("cycle")
            .unwrap()
            .is_null()
    );
    std::fs::write(fleet.fleet_path(), state.to_string()).unwrap();

    let mut issue = fleet.issue();
    issue["description"] = json!(done_when(true));
    std::fs::write(
        fleet.state_dir().join("bin/linear-api.json"),
        issue.to_string(),
    )
    .unwrap();
    let initial_reads = fleet.sent("BoxItem").len();
    let closed = fleet.close(request);
    assert_eq!(closed["result"]["word"], "closed", "{closed}");
    let intent = &closed["result"]["effect"]["report"]["intent"];
    assert_eq!(intent["id"], held["id"], "{intent}");
    assert_eq!(intent["held_delivery"], held["held_delivery"], "{intent}");
    assert_eq!(intent["checklist_pending"], false, "{intent}");
    assert_eq!(
        intent["box_check_delivery"],
        json!({"repo": "o/r", "pr": 7}),
        "{intent}"
    );
    assert!(fleet.sent("BoxItem").len() > initial_reads);
    assert!(fleet.sent("BoxDescriptionHistory").is_empty());
    assert!(fleet.sent("issueUpdate").is_empty());
}

#[test]
fn a_held_implicit_check_preserves_the_refreshed_gap_when_the_last_read_is_unavailable() {
    let three_boxes = format!("{}- [ ] third\n", done_when(false));
    let mut fleet = Fleet::boxes_world("Verifying", &three_boxes, "## Summary\nWork landed");
    fleet.answer("CLOSE_STATUS", "1");
    let bare = json!({"op": "close-lane", "item": "KEN-1"});
    let mut initial = bare.clone();
    initial["landing"] = json!({"disposed": {
        "by": "overseer", "id": "d-1", "reason": "the lane left boxes without evidence",
        "of": "boxes",
    }});
    let held = fleet.close(initial);
    assert_eq!(held["result"]["word"], "unconfirmed", "{held}");
    let prior = &held["result"]["effect"]["report"]["intent"];
    let proof = &prior["held_delivery"]["proof"];
    assert_eq!(proof["key"], json!({"repo": "o/r", "kind": "pr", "pr": 7}));
    assert_eq!(proof["named"], false);
    assert_eq!(
        prior["box_gap"]["note"],
        "boxes-unticked cause=evidence-absent boxes=1,2,3"
    );

    let issue_file = fleet.state_dir().join("bin/linear-api.json");
    let mut issue = fleet.issue();
    issue["description"] = json!(
        "## Done when\n\n- [x] first\n  Evidence: operator proof\n- [ ] second\n- [ ] third\n"
    );
    std::fs::write(&issue_file, issue.to_string()).unwrap();
    let github_file = fleet.state_dir().join("bin/gh.json");
    let mut github: Value =
        serde_json::from_str(&std::fs::read_to_string(&github_file).unwrap()).unwrap();
    github["repos/o/r/pulls/7"]["body"]["body"] =
        json!("## Done-when evidence\n2: partial branch proof\n");
    std::fs::write(github_file, github.to_string()).unwrap();

    let mut named = bare.clone();
    named["delivery"] = json!({"pr": {"repo": "O/R", "pr": 7}});
    let prior_history_reads = fleet.sent("BoxDescriptionHistory").len();
    let narrower = fleet.close(named);
    assert_eq!(narrower["result"]["word"], "unconfirmed", "{narrower}");
    let refreshed = &narrower["result"]["effect"]["report"]["intent"];
    assert_eq!(refreshed["id"], prior["id"], "{narrower}");
    assert_eq!(refreshed["held_delivery"]["proof"], *proof, "{narrower}");
    let gap = &refreshed["box_gap"];
    assert_eq!(
        gap["note"], "boxes-unticked cause=evidence-partial boxes=3",
        "{narrower}"
    );
    assert!(fleet.sent("BoxDescriptionHistory").len() > prior_history_reads);
    assert!(fleet.sent("issueUpdate").is_empty());
    assert!(fleet.sent("commentCreate").is_empty());

    let wrong = fleet.close(json!({
        "op": "close-lane", "item": "KEN-1", "delivery": {"pr": {"repo": "other/repo", "pr": 7}},
    }));
    assert_eq!(
        wrong["refusal"]["key"], "merge-delivery-mismatch",
        "{wrong}"
    );
    assert_eq!(fleet.fleet()["intents"][0]["box_gap"], *gap);
    assert!(fleet.sent("issueUpdate").is_empty());

    issue["codes"] = json!({"BoxItem": 502});
    std::fs::write(&issue_file, issue.to_string()).unwrap();
    fleet.answer("CLOSE_STATUS", "0");
    let closed = fleet.close(bare.clone());
    assert_eq!(closed["result"]["word"], "closed", "{closed}");
    let intent = &closed["result"]["effect"]["report"]["intent"];
    assert_eq!(intent["id"], prior["id"], "{closed}");
    assert_eq!(intent["held_delivery"]["proof"], *proof, "{closed}");
    assert_eq!(intent["box_gap"], *gap, "{closed}");
    let log = fleet.fleet();
    let record = log["fleet_log"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == "close")
        .unwrap();
    assert_eq!(record["box_gap"], *gap, "{record}");
    let comments = fleet.sent("commentCreate");
    assert_eq!(comments.len(), 1, "{comments:?}");
    let body = comments[0]["variables"]["input"]["body"].as_str().unwrap();
    assert!(
        body.lines()
            .any(|line| line == "- Boxes without evidence: 3"),
        "{body}"
    );
    assert!(fleet.sent("issueUpdate").is_empty());
    assert_eq!(fleet.close(bare)["result"]["word"], "closed");
    assert_eq!(fleet.sent("commentCreate").len(), 1);
}

// --- a landing the close cannot record ------------------------------------------

/// A delivery whose merge cycle the recorder cannot write refuses the close
/// `cycle-unrecorded` with nothing moved: the lane running, no provider
/// stop or close asked, its item's files standing. A disposal that gives up
/// the boxes alone still refuses; one that gives up the record ends the
/// lane with the cause noted, a direct delivery's boxes noted unread, and
/// one `landing-disposed` row naming the authority and what it gave up.
#[test]
fn a_landing_the_close_cannot_record_holds_the_lane_until_a_disposal_gives_it_up() {
    let mut fleet = Fleet::hosted(4);
    let bin = fleet.state_dir().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh")).unwrap();
    std::fs::write(bin.join("gh.json"), "{}").unwrap();
    fleet
        .env
        .push(("PATH".to_owned(), tool_path(&[bin.as_path()])));
    fleet.write_lanes(vec![hosted_lane("KEN-1")]);
    fleet.plant_tracker("KEN-1", "completed");
    let item_state = plant(fleet.state_dir(), "items/KEN-1/workflow-state-KEN-1.json");
    let delivery = json!({"commit": {"commit": "0123456789abcdef0123456789abcdef01234567"}});
    let mut request = json!({"op": "close-lane", "item": "KEN-1", "delivery": delivery});
    let disposal = |of: &str| {
        json!({"disposed": {"by": "overseer", "id": "1769700000-9-31",
            "reason": "the merge's timeline is unreadable", "of": of}})
    };

    for landing in [None, Some(disposal("boxes"))] {
        if let Some(landing) = landing {
            request["landing"] = landing;
        }
        let answer = fleet.close(request.clone());
        assert_eq!(answer["refusal"]["key"], "cycle-unrecorded", "{answer}");
        let fields = refusal_fields(&answer);
        assert_eq!(fields["item"], "KEN-1");
        assert!(!fields["cause"].is_empty(), "{fields:?}");
        assert_eq!(fleet.lane("KEN-1")["status"], "running");
        assert!(
            !fleet
                .provider_calls()
                .iter()
                .any(|l| l.starts_with("stop ") || l.starts_with("close ")),
            "a refused close acts on nothing: {:?}",
            fleet.provider_calls()
        );
        assert!(std::fs::symlink_metadata(&item_state).is_ok());
    }

    request["landing"] = disposal("record");
    let answer = fleet.close(request);
    let result = &answer["result"];
    assert_eq!(result["word"], "closed", "{answer}");
    let notes: Vec<&str> = result["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        notes
            .iter()
            .any(|n| n.starts_with("cycle-unrecorded cause=")),
        "{notes:?}"
    );
    assert!(
        notes.contains(&"boxes-unread cause=direct-delivery"),
        "{notes:?}"
    );
    let lane = fleet.lane("KEN-1");
    assert_eq!(lane["status"], "done");
    assert!(
        lane.get("cycle")
            .is_none_or(|c| c == &hosted_lane("KEN-1")["cycle"]),
        "{lane}"
    );
    let log = fleet.fleet()["fleet_log"].as_array().unwrap().clone();
    let rows: Vec<&Value> = log
        .iter()
        .filter(|r| r["kind"] == "landing-disposed")
        .collect();
    assert_eq!(rows.len(), 1, "{log:?}");
    let row = rows[0];
    assert_eq!(
        (&row["item"], &row["by"], &row["id"], &row["of"]),
        (
            &json!("KEN-1"),
            &json!("overseer"),
            &json!("1769700000-9-31"),
            &json!("record")
        ),
        "{row}"
    );
    assert_eq!(row["reason"], "the merge's timeline is unreadable");
}

// --- a merged lane whose work left its host -------------------------------------

/// A merged close needs the Linear identity before it can repair boxes.
#[test]
fn a_close_preserves_a_failed_tracker_read_before_box_repair() {
    for (stderr, key, cause) in [
        (
            Some(r#"{"missing":["KEN-2"]}"#),
            "tracker-list-failed",
            r#"{"missing":["KEN-2"]}"#,
        ),
        (
            Some(
                r#"{"code":"RATELIMITED","quota":{"limit":"requests","status":"missing","reset":"unavailable","reset_epoch":null}}"#,
            ),
            "supersession-unsettled",
            "quota",
        ),
        (None, "boxes-unsettled", "item-unread"),
    ] {
        let mut fleet = Fleet::boxes_world(
            "Verifying",
            &done_when(false),
            "## Done-when evidence\n1: tests/a.rs first_row\n2: tests/a.rs second_row\n",
        );
        let mut lane = fleet.lane("KEN-1");
        lane["launch_attempt"] = json!(OUTGOING_ATTEMPT);
        let hosted_state = fleet
            .state_dir()
            .join("provider-disk")
            .join(REMOTE_ROOT.trim_start_matches('/'))
            .join("tmp/items/KEN-1/workflow-state-KEN-1.json");
        std::fs::create_dir_all(hosted_state.parent().unwrap()).unwrap();
        std::fs::write(
            hosted_state,
            json!({"closed_out_at": "2026-01-29T16:35:00Z",
                "close_out_attempt": OUTGOING_ATTEMPT,
                "close_out_delivery": {"repo": "o/r", "pr": 7}
            })
            .to_string(),
        )
        .unwrap();
        let tracker = if let Some(stderr) = stderr {
            lane["carried"] =
                json!([{"item": "KEN-2", "tracker": "linear", "at": "2026-01-29T16:00:00Z"}]);
            std::fs::write(
                fleet.state_dir().join("linear.json"),
                json!({"issues bulk-get": {"exit": 1, "stderr": stderr}}).to_string(),
            )
            .unwrap();
            fleet.state_dir().join("linear.sh")
        } else {
            fleet.state_dir().join("missing-linear")
        };
        fleet.write_lanes(vec![lane]);
        fleet.env.push((
            "OVERSEE_WATCH_TRACKER".to_owned(),
            tracker.display().to_string(),
        ));

        let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1"}));
        assert_eq!(answer["refusal"]["key"], key, "{answer}");
        assert_eq!(refusal_fields(&answer)["cause"], cause, "{answer}");
        assert_eq!(fleet.lane("KEN-1")["status"], "running");
        if stderr.is_some() {
            assert_eq!(
                fleet.lines("linear.log"),
                ["issues bulk-get KEN-1 KEN-2 --format=raw"]
            );
        } else {
            let answer = fleet.close(json!({"op": "close-lane", "item": "KEN-1", "landing": {
                "disposed": {"by": "overseer", "id": "1769700000-9-31",
                    "reason": "the tracker is unavailable", "of": "boxes"}
            }}));
            assert_eq!(answer["result"]["word"], "closed", "{answer}");
            assert_eq!(fleet.lane("KEN-1")["status"], "done");
            assert!(
                fleet.fleet()["fleet_log"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["kind"] == "landing-disposed" && row["of"] == "boxes")
            );
            assert_eq!(fleet.issue()["state"]["name"], "Verifying");
            assert!(fleet.sent("issueUpdate").is_empty());
            assert!(fleet.sent("commentCreate").is_empty());
        }
    }
}

/// A merged hosted lane whose work left nothing on its host closes whatever
/// its screen reads: on a provider that captures its own pane drawn at the
/// harness's working hint, or failing its capture, the lane ends on its
/// merge (`disposition: ended`, item files kept on its open item) with its
/// harness stopped through the provider. While the state stands or before
/// its first write, the same screen refuses and the sandbox remains.
const OUTGOING_ATTEMPT: &str = "launch-session:KEN-1:1769700000-1-old";
const REPLACEMENT_ATTEMPT: &str = "launch-session:KEN-1:1769700000-2-new";

fn recovered_pull(number: u64, branch: &str, owner: &str) -> Value {
    json!({"body": {
        "number": number, "state": "closed", "title": "fix: improve behavior", "body": "",
        "merged_at": "2026-01-29T16:20:00Z", "merge_commit_sha": "m1",
        "head": {"sha": "h2", "ref": branch, "repo": {"full_name": format!("{owner}/r"), "owner":{"login": owner, "type": "User"}}},
        "base": {"sha": "b1", "ref": "main"}, "user": null, "author_association": "OWNER",
    }})
}

#[test]
fn a_merged_hosted_lane_whose_work_left_its_host_closes_whatever_its_screen_reads() {
    const RECORD: &str = "/w/clone/tmp/items/KEN-1/workflow-state-KEN-1.json";
    const SAVED: &str = "/w/clone/tmp/cycle-state/workflow-state-pr-7.json";
    #[derive(Clone, Copy)]
    enum CloseOut {
        Absent,
        Live,
        Handoff(Option<(&'static str, &'static str)>),
        Receipt,
        UnnamedReceipt,
        WrongReceipt(&'static str),
        OutgoingReceipt(&'static str),
        Saved(&'static str),
    }
    enum Merge {
        CurrentCycle,
        PriorCycle,
        CurrentPr(&'static str),
        MissingRepo,
        PriorPr,
        OrdinaryExit,
        LegacyNamed {
            exited: bool,
        },
        Moved {
            terminal: bool,
        },
        Recovery {
            phase: &'static str,
            original: Option<(&'static str, u64)>,
            exited: bool,
        },
        /// Relaunched after its own queue merge to finish close-out, its
        /// saved wait naming `wait`, its phase from `phase`, closed on the
        /// merged event's request.
        Relaunched {
            phase: &'static str,
            wait: (&'static str, u64),
        },
    }
    use CloseOut::*;
    use Merge::*;
    let working = "❯ do the thing\n✻ Working… (esc to interrupt)\n";
    let phase = "2026-01-29T15:00:00Z";
    let replacement = "2026-01-29T16:30:00Z";
    let recovery = |phase, original, exited| Recovery {
        phase,
        original,
        exited,
    };
    let relaunched = |phase, wait| Relaunched { phase, wait };
    let original = Some(("o/r", 7));
    for (case, capture_fails, close_out, merge, closes) in [
        (
            "handoff recreates state beside its exact receipt",
            false,
            Handoff(Some(("o/r#7", OUTGOING_ATTEMPT))),
            CurrentPr("o/r"),
            true,
        ),
        (
            "named close uses only the configured project bot credential",
            false,
            Receipt,
            CurrentPr("o/r"),
            true,
        ),
        (
            "named close falls back from inherited reference to saved login",
            false,
            Receipt,
            CurrentPr("o/r"),
            true,
        ),
        (
            "handoff stands without a receipt",
            false,
            Handoff(None),
            CurrentPr("o/r"),
            false,
        ),
        (
            "handoff stands beside another attempt's receipt",
            false,
            Handoff(Some(("o/r#7", REPLACEMENT_ATTEMPT))),
            CurrentPr("o/r"),
            false,
        ),
        (
            "handoff stands beside another pull request's receipt",
            false,
            Handoff(Some(("o/r#8", OUTGOING_ATTEMPT))),
            CurrentPr("o/r"),
            false,
        ),
        (
            "current merge before the first state write",
            false,
            Absent,
            CurrentCycle,
            false,
        ),
        (
            "working, its record standing",
            false,
            Live,
            CurrentCycle,
            false,
        ),
        (
            "a receipt with the right attempt and no named pull request",
            false,
            UnnamedReceipt,
            CurrentPr("o/r"),
            false,
        ),
        (
            "a bare pull request with no repository still requires named proof",
            false,
            UnnamedReceipt,
            MissingRepo,
            false,
        ),
        (
            "its prior attempt merged",
            false,
            Receipt,
            PriorCycle,
            false,
        ),
        (
            "the watch names a prior merge",
            false,
            Receipt,
            PriorPr,
            false,
        ),
        (
            "ordinary exit with an earlier delivery",
            false,
            Live,
            OrdinaryExit,
            true,
        ),
        (
            "a tokenless worker can leave an exact receipt yet still be working",
            false,
            Receipt,
            LegacyNamed { exited: false },
            false,
        ),
        (
            "a tokenless worker with the same receipt can close after its own exit",
            false,
            Receipt,
            LegacyNamed { exited: true },
            true,
        ),
        (
            "working, its close-out complete",
            false,
            Receipt,
            CurrentCycle,
            true,
        ),
        (
            "its capture failing, its close-out complete",
            true,
            Receipt,
            CurrentCycle,
            true,
        ),
        (
            "cycle copy alone gives no close-out",
            false,
            Saved("KEN-1"),
            CurrentPr("o/r"),
            false,
        ),
        (
            "an ordinary close rejects another pull request's receipt",
            false,
            WrongReceipt("o/r#8"),
            CurrentPr("o/r"),
            false,
        ),
        (
            "an ordinary close rejects a same-number receipt in another repository",
            false,
            WrongReceipt("other/r#7"),
            CurrentPr("o/r"),
            false,
        ),
        (
            "recovered close-out of this phase",
            false,
            Receipt,
            recovery(phase, original, false),
            true,
        ),
        (
            "exited replacement with proof",
            false,
            Receipt,
            recovery(phase, original, true),
            true,
        ),
        (
            "exited replacement without proof",
            false,
            Live,
            recovery(phase, original, true),
            false,
        ),
        (
            "merged-event recovery without a fleet delivery or handoff",
            false,
            Receipt,
            recovery(phase, None, true),
            true,
        ),
        (
            "merged-event recovery past a historical delivery key",
            false,
            Receipt,
            recovery(phase, None, true),
            true,
        ),
        (
            "a replacement's receipt names another pull request",
            false,
            WrongReceipt("o/r#8"),
            recovery(phase, None, true),
            false,
        ),
        (
            "the outgoing receipt names the same PR at the replacement's start",
            false,
            OutgoingReceipt(replacement),
            recovery(phase, None, false),
            false,
        ),
        (
            "the outgoing worker's clock was one second ahead",
            false,
            OutgoingReceipt("2026-01-29T16:30:01Z"),
            recovery(phase, None, false),
            false,
        ),
        (
            "a merge at the exact replacement start belongs to the current attempt",
            false,
            Receipt,
            recovery(phase, Some(("o/r", 7)), false),
            false,
        ),
        (
            "recovery on a new phase",
            false,
            Receipt,
            recovery(replacement, original, false),
            false,
        ),
        (
            "recovery names another PR",
            false,
            Receipt,
            recovery(phase, Some(("o/r", 8)), false),
            false,
        ),
        (
            "recovery names another repository's PR",
            false,
            Receipt,
            recovery(phase, Some(("other/r", 7)), false),
            false,
        ),
        (
            "recovery has only the original saved copy",
            false,
            Saved("KEN-1"),
            recovery(phase, original, true),
            false,
        ),
        (
            "a relaunch's own merged wait with its exact close-out",
            false,
            Receipt,
            relaunched(phase, ("o/r", 7)),
            true,
        ),
        (
            "a relaunch's own merged wait with another pull request's receipt",
            false,
            WrongReceipt("o/r#8"),
            relaunched(phase, ("o/r", 7)),
            false,
        ),
        (
            "a relaunch whose saved wait names another pull request",
            false,
            Receipt,
            relaunched(phase, ("o/r", 8)),
            false,
        ),
        (
            "a relaunch's own merged wait with the outgoing attempt's receipt",
            false,
            OutgoingReceipt("2026-01-29T16:25:00Z"),
            relaunched(phase, ("o/r", 7)),
            false,
        ),
        (
            "a relaunch on a new phase",
            false,
            Receipt,
            relaunched(replacement, ("o/r", 7)),
            false,
        ),
        (
            "merge proof read before a replacement",
            false,
            Receipt,
            Moved { terminal: false },
            false,
        ),
        (
            "terminal disposition still binds the attempt",
            false,
            Receipt,
            Moved { terminal: true },
            false,
        ),
    ] {
        let mut fleet = Fleet::verb_pane(working);
        git_checkout(fleet.state_dir());
        if capture_fails {
            fleet.answer("CAPTURE_STATUS", "1");
        }
        let disk = fleet.state_dir().join("provider-disk");
        let worktree = disk.join(REMOTE_ROOT.trim_start_matches('/'));
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            "gitdir: /w/clone/.git/worktrees/ken-1\n",
        )
        .unwrap();
        if matches!(
            close_out,
            Live | Handoff(Some(_))
                | Receipt
                | UnnamedReceipt
                | WrongReceipt(_)
                | OutgoingReceipt(_)
        ) {
            let record = disk.join(RECORD.trim_start_matches('/'));
            std::fs::create_dir_all(record.parent().unwrap()).unwrap();
            std::fs::write(&record, "{}").unwrap();
        }
        if matches!(
            close_out,
            Handoff(Some(_)) | Receipt | UnnamedReceipt | WrongReceipt(_) | OutgoingReceipt(_)
        ) {
            let delivery = match close_out {
                WrongReceipt(delivery) => Some(delivery),
                Handoff(Some((delivery, _))) => Some(delivery),
                UnnamedReceipt => None,
                _ => Some("o/r#7"),
            };
            let attempt = match (close_out, &merge) {
                (Handoff(Some((_, attempt))), _) => Some(attempt),
                (OutgoingReceipt(_), _) => Some(OUTGOING_ATTEMPT),
                (_, Recovery { .. } | Relaunched { .. }) => Some(REPLACEMENT_ATTEMPT),
                (_, LegacyNamed { .. }) => None,
                _ => Some(OUTGOING_ATTEMPT),
            };
            let removed = remove_verified_hosted_item_state(
                &fleet,
                &disk.join("w/clone/tmp"),
                delivery,
                attempt,
            );
            assert_eq!(removed["ok"], true, "{case}: {removed}");
            if let OutgoingReceipt(stamp) = close_out {
                let receipt = disk.join("w/clone/tmp/items/KEN-1/close-out.json");
                let mut doc: Value =
                    serde_json::from_str(&std::fs::read_to_string(&receipt).unwrap()).unwrap();
                doc["closed_out_at"] = json!(stamp);
                std::fs::write(receipt, doc.to_string()).unwrap();
            }
        }
        if matches!(close_out, Handoff(_)) {
            fleet.disk(
                RECORD,
                r#"{"handoff":{"merged":["o/r#7"],"written_at":"2026-01-29T16:20:00Z"}}"#,
            );
        }
        if let Saved(item) = close_out {
            fleet.disk(SAVED, &json!({"issue_id": item}).to_string());
        }
        fleet.answer("STOP_ENDS", "1");
        let exited = matches!(
            merge,
            PriorPr | OrdinaryExit | Recovery { exited: true, .. } | LegacyNamed { exited: true }
        );
        if exited {
            std::fs::write(fleet.state_dir().join("provider-harness-state"), "exited\n").unwrap();
        }
        if matches!(
            merge,
            Recovery { .. } | LegacyNamed { .. } | Relaunched { .. }
        ) {
            fleet.answer(
                "CAPABILITIES",
                &format!("{VERB_PANE_LINE}\tpreserve-branch=verb"),
            );
            fleet.answer("CLOSE_LINE", &format!("preserved={MERGE_SHA}\nkept=none"));
        }
        let mut lane = hosted_lane("KEN-1");
        if !matches!(merge, LegacyNamed { .. }) {
            lane["launch_attempt"] = json!(OUTGOING_ATTEMPT);
        }
        let mut request = json!({"op": "close-lane", "item": "KEN-1"});
        let project_bot_only =
            case == "named close uses only the configured project bot credential";
        let inherited_reference =
            case == "named close falls back from inherited reference to saved login";
        if project_bot_only || inherited_reference {
            request["mode"] = json!("if-terminal");
        }
        if matches!(merge, MissingRepo) {
            lane.as_object_mut().unwrap().remove("repo");
            request["require_merge"] = json!(true);
            request["delivery"] = json!({"pr": {"pr": 7}});
        }
        if matches!(
            merge,
            PriorCycle | PriorPr | OrdinaryExit | Recovery { .. } | Relaunched { .. }
        ) {
            lane["session_since"] = json!(replacement);
        }
        if matches!(
            merge,
            CurrentPr(_)
                | PriorPr
                | OrdinaryExit
                | Recovery { .. }
                | Moved { .. }
                | LegacyNamed { .. }
                | Relaunched { .. }
        ) {
            lane.as_object_mut().unwrap().remove("cycle");
            let mut replies = merged_timeline_replies();
            if project_bot_only {
                replies["sign-in"] = json!({});
            }
            if inherited_reference {
                replies["sign-in"] =
                    json!({"expired": ["op://fixture/gh/token"], "stored": "valid"});
            }
            if let Recovery {
                phase, original, ..
            } = merge
            {
                lane["phase_since"] = json!(phase);
                lane["launch_attempt"] = json!(REPLACEMENT_ATTEMPT);
                request["recover_close_out"] = json!(true);
                if let Some((repo, pr)) = original {
                    lane["pending_pr"] = json!({"repo": repo, "pr": pr});
                }
                if case == "merged-event recovery past a historical delivery key" {
                    lane["cycle"] = json!({
                        "repo": "o/r", "pr": 8, "delivery_historical": true,
                        "stamps": {"merged": "2026-01-28T13:00:00Z"},
                    });
                }
                replies["repos/o/r/pulls/7"] = recovered_pull(7, "ken-1", "o");
                if case == "a merge at the exact replacement start belongs to the current attempt" {
                    replies["repos/o/r/pulls/7"]["body"]["merged_at"] = json!(replacement);
                }
                replies["sign-in"] = json!({});
            }
            if let Relaunched {
                phase,
                wait: (repo, pr),
            } = merge
            {
                lane["phase_since"] = json!(phase);
                lane["launch_attempt"] = json!(REPLACEMENT_ATTEMPT);
                lane["pending_pr"] = json!({"repo": repo, "pr": pr});
            }
            if matches!(
                merge,
                PriorPr | CurrentPr(_) | Moved { .. } | LegacyNamed { .. } | Relaunched { .. }
            ) {
                request["require_merge"] = json!(true);
            }
            let project = fleet.state_dir().to_path_buf();
            let bin = project.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            if matches!(merge, Moved { .. }) {
                std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh-fixture"))
                    .unwrap();
                write_executable(
                    &bin.join("gh"),
                    format!(
                        r#"#!/bin/sh
set -eu
if [ "${{1:-}} ${{2:-}}" = 'api graphql' ] && [ ! -f '{moved}.seen' ]; then
  jq '.lanes[0].launch_attempt = "{REPLACEMENT_ATTEMPT}"' '{fleet}' > '{moved}'
  mv '{moved}' '{fleet}'
  : > '{moved}.seen'
fi
exec '{fixture}' "$@"
"#,
                        moved = project.join("replacement.json").display(),
                        fleet = fleet.fleet_path().display(),
                        fixture = bin.join("gh-fixture").display(),
                    ),
                );
            } else {
                std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh")).unwrap();
            }
            std::fs::write(bin.join("gh.json"), replies.to_string()).unwrap();
            fleet
                .env
                .push(("PATH".to_owned(), tool_path(&[bin.as_path()])));
            if inherited_reference {
                write_executable(&bin.join("op"), "#!/bin/sh\nexit 1\n");
                std::fs::write(
                    project.join("kendex.settings.toml"),
                    "[env]\nGH_TOKEN = \"op://fixture/gh/token\"\n",
                )
                .unwrap();
                fleet
                    .env
                    .push(("GH_TOKEN".to_owned(), "op://fixture/gh/token".to_owned()));
            } else if project_bot_only || matches!(merge, Recovery { original: None, .. }) {
                std::fs::write(
                    project.join("kendex.settings.toml"),
                    "[env]\nGH_BOT_TOKEN = \"fixture-token\"\n",
                )
                .unwrap();
            } else {
                fleet
                    .env
                    .push(("GH_TOKEN".to_owned(), "fixture-token".to_owned()));
            }
            let repo = match merge {
                CurrentPr(repo) => repo,
                _ => "o/r",
            };
            request["delivery"] = json!({"pr": {"pr": 7, "repo": repo}});
        }
        fleet.write_lanes(vec![lane]);
        let tracker =
            if project_bot_only || inherited_reference || matches!(merge, Moved { terminal: true })
            {
                "completed"
            } else {
                "started"
            };
        fleet.plant_tracker("KEN-1", tracker);
        let answer = fleet.close(request);
        let calls = fleet.provider_calls();
        if !closes {
            let key = match merge {
                Moved { .. } => "lane-moved",
                CurrentPr(_) | LegacyNamed { .. } => "close-out-owed",
                Recovery { .. } | Relaunched { .. } if !matches!(close_out, Receipt) => {
                    "close-out-owed"
                }
                PriorPr | MissingRepo | Recovery { .. } | Relaunched { .. } => {
                    "merge-proof-missing"
                }
                _ => "lane-live",
            };
            assert_eq!(answer["refusal"]["key"], key, "{case}: {answer}");
            if matches!(merge, Moved { .. }) {
                assert_eq!(
                    fleet.lane("KEN-1")["launch_attempt"],
                    REPLACEMENT_ATTEMPT,
                    "{case}"
                );
            }
            assert!(
                !calls
                    .iter()
                    .any(|l| l.starts_with("stop ") || l.starts_with("close ")),
                "{case}: {calls:?}"
            );
            assert_eq!(fleet.lane("KEN-1")["status"], "running", "{case}");
            assert!(worktree.exists(), "{case}: the working folder remains");
            continue;
        }
        assert_eq!(answer["result"]["word"], "closed", "{case}: {answer}");
        if project_bot_only || inherited_reference {
            let reads: Vec<_> = fleet
                .lines("bin/gh.env")
                .into_iter()
                .filter(|line| line.ends_with("api repos/o/r/pulls/7"))
                .collect();
            let token = if project_bot_only {
                "fixture-token"
            } else {
                ""
            };
            assert_eq!(
                reads,
                [format!("GH_TOKEN={token} api repos/o/r/pulls/7")],
                "{case}"
            );
        }
        assert_eq!(
            calls
                .iter()
                .any(|call| call == "stop --item KEN-1 --harness claude"),
            !exited,
            "{case}: {calls:?}"
        );
        if matches!(
            merge,
            Recovery { .. } | LegacyNamed { .. } | Relaunched { .. }
        ) {
            assert!(
                calls
                    .iter()
                    .any(|call| call == "close --item KEN-1 --preserve-branch"),
                "{case}: {calls:?}"
            );
            assert_eq!(fleet.lane("KEN-1")["cycle"]["pr"], 7);
        }
        assert_eq!(fleet.lane("KEN-1")["status"], "done", "{case}");
        let log = fleet.fleet()["fleet_log"].as_array().unwrap().clone();
        let row = log.iter().rev().find(|r| r["kind"] == "close").unwrap();
        if project_bot_only || inherited_reference {
            assert_eq!(
                (&row["verdict"], &row["source"]),
                (&json!("completed"), &json!("close-lane")),
                "{case}: {row}"
            );
            continue;
        }
        if exited {
            assert!(row.get("source").is_none(), "{case}: {row}");
            continue;
        }
        assert_eq!(
            (&row["disposition"], &row["source"]),
            (&json!("ended"), &json!("merged")),
            "{case}: {row}"
        );
    }
}

// --- the base checkout after a landing ------------------------------------------

/// After a recorded landing the project's base checkout follows the landed
/// base through the real `sync-base`: a close whose delivery's cycle the
/// recorder wrote, over a project checkout one commit behind its origin,
/// leaves the checkout at the origin's head; one whose tracked file is
/// dirty is left where it stood, the close noting `base-follow refused
/// cause=dirty` and ending the lane all the same.
#[test]
fn a_recorded_landing_brings_the_base_checkout_to_the_landed_base() {
    for dirty in [false, true] {
        let mut fleet = Fleet::ssh(4);
        let _lane = fleet.host().lead("KEN-1", "claude");
        let bin = fleet.state_dir().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh")).unwrap();
        std::fs::write(bin.join("gh.json"), merged_timeline_replies().to_string()).unwrap();
        fleet
            .env
            .push(("PATH".to_owned(), tool_path(&[bin.as_path()])));
        fleet
            .env
            .push(("GH_TOKEN".to_owned(), "fixture-token".to_owned()));
        let origin = TempDir::new().unwrap();
        let project = fleet.state_dir().to_path_buf();
        let git = |dir: &Path, args: &[&str]| -> String {
            let out = program("git")
                .current_dir(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        git(origin.path(), &["init", "-q", "--bare", "-b", "main"]);
        git(&project, &["init", "-q", "-b", "main"]);
        git(&project, &["config", "gc.auto", "0"]);
        git(&project, &["config", "maintenance.auto", "false"]);
        std::fs::write(project.join("tracked.txt"), "one\n").unwrap();
        git(&project, &["add", "tracked.txt"]);
        git(&project, &["commit", "-q", "-m", "one"]);
        let behind = git(&project, &["rev-parse", "HEAD"]);
        std::fs::write(project.join("tracked.txt"), "two\n").unwrap();
        git(&project, &["commit", "-q", "-am", "two"]);
        let landed = git(&project, &["rev-parse", "HEAD"]);
        let remote = origin.path().display().to_string();
        git(&project, &["remote", "add", "origin", &remote]);
        git(&project, &["push", "-q", "origin", "main"]);
        git(&project, &["reset", "-q", "--hard", &behind]);
        if dirty {
            std::fs::write(project.join("tracked.txt"), "local\n").unwrap();
        }
        fleet.write_lanes(vec![fleet.ssh_lane("KEN-1")]);
        fleet.plant_tracker("KEN-1", "completed");
        let answer = fleet.close(
            json!({"op": "close-lane", "item": "KEN-1", "delivery": {"pr": {"pr": 7, "repo": "o/r"}}}),
        );
        let result = &answer["result"];
        assert_eq!(result["word"], "closed", "dirty={dirty}: {answer}");
        assert_eq!(fleet.lane("KEN-1")["status"], "done");
        let notes: Vec<&str> = result["notes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .filter(|n| n.starts_with("base-follow"))
            .collect();
        let head = git(&project, &["rev-parse", "HEAD"]);
        if dirty {
            assert_eq!(notes, ["base-follow refused cause=dirty"], "{answer}");
            assert_eq!(head, behind, "a dirty checkout stays where it stood");
        } else {
            assert!(notes.is_empty(), "{answer}");
            assert_eq!(result["observation"]["base"], "followed branch=main");
            assert_eq!(head, landed, "the checkout follows the landed base");
        }
    }
}

#[test]
fn a_named_paced_account_can_launch_and_reports_its_pace() {
    let mut fleet = Fleet::new(4);
    fleet.init_fleet();
    fleet.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!(
            "copilot={}",
            fixtures().join("stub-confirm/copilot").display()
        ),
    ));
    let account = "/accounts/.copilot";
    let reset = clock::iso_utc(epoch_now() + 17 * 86_400);
    fleet.plant_listing(&[json!({
        "harness": "copilot",
        "config_dir": account,
        "status": "ok",
        "monthly_pct": 46,
        "resets": {"monthly": reset},
    })]);

    let model = "gpt-5.2";
    let mut request = launch("KEN-1", fleet.state_dir());
    request["harness"] = json!("copilot");
    request["account"] = json!(account);
    request["model"] = json!(model);
    request["effort"] = json!("high");
    request["judge_account"] = json!(true);
    let launched = reply(&fleet.op(&request));
    assert_eq!(launched["ok"], true, "{launched}");
    assert_eq!(fleet.lane("KEN-1")["account"], account);

    let read = reply(&fleet.run(&[
        "lane",
        "pick",
        "--fleet",
        "--harness",
        "copilot",
        "--native-model",
        model,
        "--lane",
        account,
    ]));
    let result = &read["result"];
    assert_eq!(result["answer"], "lane", "{read}");
    assert_eq!(result["exit"], 0, "{read}");
    assert_eq!(result["record"]["verdict"], "paced", "{read}");
    let paced = result["record"]["paced_headroom_pct"].as_f64().unwrap();
    assert!((-10.0..0.0).contains(&paced), "{read}");
}

#[test]
fn a_worker_reaches_its_headroom_mark_on_a_paced_account() {
    let mut fleet = Fleet::new(4);
    fleet.init_fleet();
    let account = "/accounts/.copilot";
    let reset = clock::iso_utc(epoch_now() + 17 * 86_400);
    fleet.plant_listing(&[json!({
        "harness": "copilot",
        "config_dir": account,
        "status": "ok",
        "monthly_pct": 98,
        "resets": {"monthly": reset},
    })]);

    // The worker's turn end asks this named question and reads its exit
    // and verdict together. The same account can still take a start.
    let base = [
        "lane",
        "pick",
        "--fleet",
        "--harness",
        "copilot",
        "--lane",
        account,
    ];
    let cases: [(&[&str], &str, i32, &str); 3] = [
        (&[], "lane", 0, "paced"),
        (
            &["--projected", "--min-headroom-pct", "3"],
            "lane",
            0,
            "paced",
        ),
        (&["--min-headroom-pct", "3"], "walled", 3, "walled"),
    ];
    for (extra, answer, exit, verdict) in cases {
        let read = reply(&fleet.run(&[&base[..], extra].concat()));
        let result = &read["result"];
        assert_eq!(result["answer"], answer, "{extra:?}: {read}");
        assert_eq!(result["exit"], exit, "{read}");
        assert_eq!(result["record"]["verdict"], verdict, "{read}");
        assert_eq!(result["record"]["binding_bucket"], "monthly", "{read}");
        assert_eq!(result["record"]["wall"], 98, "{read}");
        assert!(
            result["record"]["paced_headroom_pct"].as_f64().unwrap() < 0.0,
            "{read}"
        );
    }
}

#[test]
fn running_headroom_marks_read_the_balance_of_a_paced_account() {
    let mut fleet = Fleet::new(4);
    fleet.init_fleet();
    let account = "/accounts/.copilot";
    let reset = clock::iso_utc(epoch_now() + 26 * 86_400);
    fleet.plant_listing(&[json!({
        "harness": "copilot",
        "config_dir": account,
        "status": "ok",
        "monthly_pct": 46,
        "resets": {"monthly": reset},
    })]);
    fleet.env.extend([
        (
            "AGENT_RUNTIME_CONTROLLER_HEADROOM_PCT".to_owned(),
            "5".to_owned(),
        ),
        ("ORCH_OVERSEER_WALL_MINUTES".to_owned(), "0".to_owned()),
    ]);
    let mut record = fleet.fleet();
    record["controller"] = json!({
        "generation": 1, "harness": "copilot", "account": account, "server": 1, "pane": "%1",
    });
    std::fs::write(fleet.fleet_path(), record.to_string()).unwrap();

    let worker = reply(&fleet.run(&[
        "lane",
        "pick",
        "--fleet",
        "--harness",
        "copilot",
        "--lane",
        account,
        "--min-headroom-pct",
        "3",
    ]));
    let controller = reply(&fleet.run(&["marks", "--fleet"]));
    let worker = &worker["result"];
    let controller = &controller["result"];
    assert!(
        worker["record"]["paced_headroom_pct"].as_f64().unwrap() < 0.0,
        "{worker}"
    );
    assert_eq!(worker["record"]["headroom_pct"], 54, "{worker}");
    assert_eq!(
        (worker["exit"].as_i64(), controller["key"].as_str()),
        (Some(0), Some("below-mark")),
        "worker={worker}\ncontroller={controller}"
    );
    assert_eq!(controller["headroom"], "54", "{controller}");
}

#[test]
fn running_headroom_marks_include_the_exact_counted_credit_boundary() {
    for (remaining, granted, mark) in [(70_000.0, 1_000_000.0, "7"), (5_000.1, 100_002.0, "5")] {
        assert_local_credit_mark(remaining, granted, mark);
    }
}

fn assert_local_credit_mark(remaining: f64, granted: f64, mark: &str) {
    let mut fleet = Fleet::new(4);
    fleet.init_fleet();
    let account = fleet.state_dir().join(".copilot");
    let bin = fleet.state_dir().join("bin");
    std::fs::create_dir_all(&account).unwrap();
    std::fs::create_dir(&bin).unwrap();
    std::fs::write(
        account.join("config.json"),
        json!({"copilotTokens": "token-counted-mark"}).to_string(),
    )
    .unwrap();
    std::os::unix::fs::symlink(account_fixtures().join("usage-curl/curl"), bin.join("curl"))
        .unwrap();
    std::fs::write(
        fleet.state_dir().join("token-counted-mark.copilot.json"),
        json!({
            "quota_reset_date_utc": clock::iso_utc(epoch_now() + 26 * 86_400),
            "quota_snapshots": {"premium_interactions": {
                "entitlement": granted,
                "remaining": remaining,
                "token_based_billing": true,
            }},
        })
        .to_string(),
    )
    .unwrap();
    let state = fleet.state_dir().display().to_string();
    let account = account.display().to_string();
    fleet.env.extend([
        ("PATH".to_owned(), tool_path(&[&bin])),
        ("USAGE_FIXTURE_DIR".to_owned(), state.clone()),
        ("AGENT_RUNTIME_ACCOUNT_STATE_DIR".to_owned(), state),
        ("AGENT_RUNTIME_ACCOUNT_DIRS".to_owned(), account.clone()),
        (
            "AGENT_RUNTIME_CONTROLLER_HEADROOM_PCT".to_owned(),
            mark.to_owned(),
        ),
        ("ORCH_OVERSEER_WALL_MINUTES".to_owned(), "0".to_owned()),
    ]);
    let mut record = fleet.fleet();
    record["controller"] = json!({
        "generation": 1, "harness": "copilot", "account": account, "server": 1, "pane": "%1",
    });
    std::fs::write(fleet.fleet_path(), record.to_string()).unwrap();

    let worker = reply(&fleet.run(&[
        "lane",
        "pick",
        "--fleet",
        "--harness",
        "copilot",
        "--lane",
        &account,
        "--min-headroom-pct",
        mark,
    ]));
    let controller = reply(&fleet.run(&["marks", "--fleet"]));
    let worker = &worker["result"];
    let controller = &controller["result"];
    assert_eq!(worker["record"]["measured_through"], "local", "{worker}");
    assert_eq!(
        worker["record"]["credits"]["remaining"].as_f64(),
        Some(remaining),
        "{worker}"
    );
    assert_eq!(
        worker["record"]["credits"]["granted"].as_f64(),
        Some(granted),
        "{worker}"
    );
    assert_eq!(
        (worker["exit"].as_i64(), controller["key"].as_str()),
        (Some(3), Some("mark-reached")),
        "{remaining} of {granted} at {mark}%\nworker={worker}\ncontroller={controller}"
    );
    assert_eq!(controller["kind"], "headroom", "{controller}");
    assert_eq!(controller["value"], mark, "{controller}");
}
