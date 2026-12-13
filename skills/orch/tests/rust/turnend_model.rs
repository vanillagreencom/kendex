//! Process tests of a Claude session's model switch at `PostModelSwitch`:
//! the check recorded once per launch, the once-only notice of a model that
//! cannot be read, and the controller's recovery marked started before it
//! asks its successor. Every row runs the real `orch-runtime turn-end` in a
//! [`support::TurnWorld`].
#![allow(
    clippy::disallowed_methods,
    reason = "the rows plant records and read the answer of the binary they start"
)]

#[path = "support.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};

use agent_runtime::process;
use agent_runtime::reading::Reading;
use serde_json::{Value, json};
use support::*;

const ITEM: &str = "ken-1";
const PANE: &str = "%5";
const SESSION: &str = "native-1";

fn git(dir: &Path, args: &[&str]) {
    let out = program("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git");
    assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
}

/// A launched lane under the world's root: its checkout on its item's
/// branch, the launch marker binding it and its mailbox.
fn lane_in(world: &TurnWorld) -> PathBuf {
    let lane = world.root.join("lane");
    fs::create_dir_all(&lane).unwrap();
    for args in [
        &["init", "-q"][..],
        &["config", "gc.auto", "0"],
        &["config", "maintenance.auto", "false"],
        &["checkout", "-q", "-b", ITEM],
        &["commit", "-q", "--allow-empty", "-m", "base"],
    ] {
        git(&lane, args);
    }
    let marks = lane.join(".git/lane-mail");
    fs::create_dir_all(&marks).unwrap();
    fs::write(marks.join(ITEM), format!("{}\n", lane.display())).unwrap();
    fs::create_dir_all(lane.join("tmp/lane-mail").join(ITEM)).unwrap();
    lane
}

/// The lane's fleet entry: launched on `model` on the world's pane `PANE`
/// for the native session `SESSION`.
fn entry(world: &TurnWorld, model: &str) -> Value {
    json!({
        "item": ITEM,
        "model": model,
        "launch": { "pane": PANE, "server": world.server_pid().to_string() },
        "launched_at": "2026-11-12T00:00:00Z",
        "session_id": SESSION,
    })
}

fn fleet_path(lane: &Path) -> PathBuf {
    lane.join("tmp")
        .join(agent_runtime::record::FLEET_FILE_NAME)
}

fn plant_lanes(lane: &Path, lanes: Value) {
    fs::write(fleet_path(lane), json!({ "lanes": lanes }).to_string()).unwrap();
}

fn read(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

/// The `PostModelSwitch` payload of `session` naming `to`.
fn switched(session: &str, to: Option<&str>) -> String {
    let mut payload = json!({ "hook_event_name": "PostModelSwitch", "session_id": session });
    if let Some(to) = to {
        payload["to_model"] = json!(to);
    }
    payload.to_string()
}

/// The first line of the context a switch handed the session, empty where
/// it handed none.
fn handed(out: &TurnOut) -> String {
    if out.stdout.is_empty() {
        return String::new();
    }
    let answer: Value = serde_json::from_str(out.stdout.trim_end()).unwrap();
    assert_eq!(
        answer["hookSpecificOutput"]["hookEventName"], "PostModelSwitch",
        "{}",
        out.stdout
    );
    answer["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_default()
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn lane_turn(world: &TurnWorld, lane: &Path, harness: &str, payload: &str, pane: &str) -> TurnOut {
    world.turn(lane, harness, &[], payload, &world.on_pane(pane))
}

/// The lane's fleet entry as a launch records it, with what a recovery
/// relaunches from: its harness, model class and reason, status and
/// checkout `lane`.
fn launched_entry(world: &TurnWorld, model: &str, lane: &Path) -> Value {
    let mut entry = entry(world, model);
    entry["launch"]["server"] = json!(world.server_pid());
    for (key, value) in [
        ("harness", "claude"),
        ("class", CLASS),
        ("class_reason", CLASS_REASON),
        ("status", "running"),
    ] {
        entry[key] = json!(value);
    }
    entry["mail_root"] = json!(lane.display().to_string());
    entry
}

/// The item's record under the lane's state directory.
fn item_path(lane: &Path) -> PathBuf {
    support::item_record(&lane.join("tmp"), ITEM)
}

/// The recovery's job record beside the fleet record, which its launcher
/// writes once the job is started.
fn recovery_job(lane: &Path) -> PathBuf {
    lane.join("tmp").join(format!("model-recovery-{ITEM}.unit"))
}

/// The keyed lines of the switch's answer: its stderr and the context it
/// handed the session.
fn told(out: &TurnOut) -> Vec<String> {
    let mut lines: Vec<String> = out.keyed().into_iter().map(str::to_owned).collect();
    if !out.stdout.is_empty() {
        let answer: Value = serde_json::from_str(out.stdout.trim_end()).unwrap();
        let context = answer["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap_or_default();
        lines.extend(
            context
                .lines()
                .filter_map(|line| line.strip_prefix("lane-mail-check: "))
                .map(str::to_owned),
        );
    }
    lines
}

/// The fleet record's lock taken as a directory, so every write of the
/// fleet record is refused as a confined lane's is.
fn refuse_fleet_writes(lane: &Path) {
    let mut lock = fleet_path(lane).into_os_string();
    lock.push(".lock");
    fs::create_dir(lock).unwrap();
}

/// A lane's switch on the pane and session its launch recorded, with every
/// fleet write refused as a confined lane's is, is kept once for that
/// launch on its own item record: the check bound to the launch, the
/// handoff its replacement resumes from superseding a record a resume
/// consumed, then the start mark the watch recovers it from, and the switch
/// told; the fleet record is left as it was and no job starts. The same
/// switch told again records and tells nothing. A switch inside the
/// launch's own family, and one told by a session or a pane the launch does
/// not run, record nothing.
#[test]
fn a_lanes_switch_is_kept_once_per_launch_on_its_item_record_and_a_repeat_or_a_moved_launch_records_nothing()
 {
    let world = TurnWorld::new();
    let lane = lane_in(&world);
    let entry = launched_entry(&world, "opus", &lane);
    plant_lanes(&lane, json!([entry]));
    let init = isolated()
        .args(["--state-dir", &lane.join("tmp").display().to_string()])
        .args(["state", "init", "--item", ITEM])
        .current_dir(&lane)
        .output()
        .unwrap();
    assert!(init.status.success(), "init: {}", stderr(&init));
    let mut record = read(&item_path(&lane));
    record["handoff"] = json!({"remaining": ["old"], "merged": [], "open_pr": null,
                               "traps": [], "resumed_at": "2026-11-11T09:00:00Z"});
    fs::write(item_path(&lane), record.to_string()).unwrap();
    refuse_fleet_writes(&lane);
    let fleet_before = fs::read(fleet_path(&lane)).unwrap();
    let payload = switched(SESSION, Some("claude-sonnet-4-5"));
    for (told_now, recovered) in [("first", true), ("again", false)] {
        let out = lane_turn(&world, &lane, "claude", &payload, PANE);
        assert_eq!(out.code, 0, "{told_now}: {}", out.stderr);
        assert_eq!(out.stdout, "", "{told_now}: handed");
        let said: Vec<String> = told(&out)
            .into_iter()
            .filter(|line| line.starts_with("model-"))
            .collect();
        let want: Vec<String> = if recovered {
            vec!["model-switched=opus observed=claude-sonnet-4-5".to_owned()]
        } else {
            Vec::new()
        };
        assert_eq!(said, want, "{told_now}: {}", out.stderr);
        assert_eq!(
            fs::read(fleet_path(&lane)).unwrap(),
            fleet_before,
            "{told_now}: the fleet record moved"
        );
        assert!(!recovery_job(&lane).exists(), "{told_now}: a job started");
        let item = read(&item_path(&lane));
        let check = &item["model_checks"][SESSION];
        assert_eq!(check["outcome"], "switched", "{told_now}: {item}");
        assert_eq!(check["recovery_started"], true, "{told_now}: {item}");
        assert_eq!(check["launched"], "opus", "{told_now}");
        assert_eq!(check["observed"], "claude-sonnet-4-5", "{told_now}");
        assert_eq!(
            check["launch_identity"],
            json!({"launch": entry["launch"], "launched_at": entry["launched_at"]}),
            "{told_now}"
        );
        let handoff = &item["handoff"];
        assert_eq!(handoff["cause"], "model-switched", "{told_now}: {handoff}");
        assert_eq!(handoff["session_id"], SESSION, "{told_now}");
        assert_eq!(handoff["model"], "opus", "{told_now}");
        // A consumed record stands as none, so the recovery's own default
        // replaces it whole.
        assert_eq!(
            handoff["remaining"],
            json!(["Resume durable workflow state after model recovery."]),
            "{told_now}"
        );
        assert_eq!(handoff["branch"], ITEM, "{told_now}");
        assert!(handoff["resumed_at"].is_null(), "{told_now}: {handoff}");
    }

    for (case, model, to, session, pane) in [
        ("same family", "opus", "claude-opus-5-5", SESSION, PANE),
        ("another pane", "opus", "claude-sonnet-4-5", SESSION, "%6"),
        (
            "another session",
            "opus",
            "claude-sonnet-4-5",
            "native-2",
            PANE,
        ),
    ] {
        let world = TurnWorld::new();
        let lane = lane_in(&world);
        plant_lanes(&lane, json!([launched_entry(&world, model, &lane)]));
        let out = lane_turn(&world, &lane, "claude", &switched(session, Some(to)), pane);
        assert_eq!(out.code, 0, "{case}: {}", out.stderr);
        assert_eq!(out.stdout, "", "{case}: handed");
        assert!(!item_path(&lane).exists(), "{case}: an item record written");
        assert!(!recovery_job(&lane).exists(), "{case}: a job started");
    }
}

/// A model the launch names none of, cannot resolve or the event does not
/// name, and a switch that cannot be bound to the launch or names a lane
/// the record does not hold, is handed to the session once: the check, or
/// the item's slot for the session, takes it, and the same session's next
/// switch is handed nothing.
#[test]
fn an_unavailable_model_is_handed_over_once_per_session() {
    for (case, lanes, session, to, cause) in [
        (
            "no model",
            Some(""),
            SESSION,
            Some("claude-sonnet-4-5"),
            "launch-missing",
        ),
        (
            "alien model",
            Some("gpt-5"),
            SESSION,
            Some("claude-sonnet-4-5"),
            "launch-unresolved",
        ),
        ("no target", Some("opus"), SESSION, None, "observed-unread"),
        (
            "no session",
            Some("opus"),
            "",
            Some("claude-sonnet-4-5"),
            "launch-unbound",
        ),
        (
            "no lane",
            None,
            SESSION,
            Some("claude-sonnet-4-5"),
            "launch-missing",
        ),
    ] {
        let world = TurnWorld::new();
        let lane = lane_in(&world);
        match lanes {
            Some(model) => plant_lanes(&lane, json!([entry(&world, model)])),
            None => plant_lanes(&lane, json!([])),
        }
        let payload = switched(session, to);
        let out = lane_turn(&world, &lane, "claude", &payload, PANE);
        assert_eq!(out.code, 0, "{case}: {}", out.stderr);
        assert_eq!(
            handed(&out),
            format!("lane-mail-check: model-unavailable={cause}"),
            "{case}: {}",
            out.stderr
        );
        let again = lane_turn(&world, &lane, "claude", &payload, PANE);
        assert_eq!(again.code, 0, "{case} again: {}", again.stderr);
        assert_eq!(handed(&again), "", "{case} again: handed twice");
    }
}

/// The lane's fleet entry once its replacement runs: a switched check whose
/// recovery started under the earlier launch on pane `%4`.
fn replaced(world: &TurnWorld) -> Value {
    let mut replaced = entry(world, "opus");
    let earlier = json!({ "pane": "%4", "server": world.server_pid().to_string() });
    replaced["model_check"] = json!({
        "outcome": "switched",
        "session_id": SESSION,
        "recovery_started": true,
        "launch_identity": { "launch": earlier, "launched_at": "2026-11-11T00:00:00Z" },
    });
    replaced
}

/// A replacement's first Stop on the launch its record now names, with
/// every fleet write refused as a confined lane's is, keeps the fact the
/// watch resets the switched check from on the lane's item record: this
/// session under the launch the record runs, however often it stops; a
/// Stop from a pane the launch does not run keeps nothing.
#[test]
fn a_replacements_first_stop_keeps_its_reset_on_its_item_record() {
    for (case, pane, reset) in [("replaced", PANE, true), ("another pane", "%6", false)] {
        let world = TurnWorld::new();
        let lane = lane_in(&world);
        let entry = replaced(&world);
        plant_lanes(&lane, json!([entry]));
        refuse_fleet_writes(&lane);
        let fleet_before = fs::read(fleet_path(&lane)).unwrap();
        let payload = json!({ "hook_event_name": "Stop", "session_id": SESSION }).to_string();
        for told in ["first", "again"] {
            let out = lane_turn(&world, &lane, "claude", &payload, pane);
            assert_eq!(out.code, 0, "{case} {told}: {}", out.stderr);
            assert!(
                !out.keyed().iter().any(|l| l.starts_with("model-")),
                "{case} {told}: {}",
                out.stderr
            );
            assert_eq!(fs::read(fleet_path(&lane)).unwrap(), fleet_before);
            let fact = if item_path(&lane).exists() {
                read(&item_path(&lane))["model_reset"].clone()
            } else {
                Value::Null
            };
            let want = if reset {
                json!({"session_id": SESSION,
                       "launch_identity": {"launch": entry["launch"], "launched_at": entry["launched_at"]}})
            } else {
                Value::Null
            };
            assert_eq!(fact, want, "{case} {told}");
        }
    }
}

/// A replacement's first Stop whose reset cannot read the fleet record,
/// cannot read the server its pane runs on, or has its write refused tells
/// that cause as a note and passes; the switched check stands as it was.
#[test]
fn a_replacements_reset_that_cannot_read_bind_or_write_tells_its_cause() {
    for (case, cause) in [
        ("record unread", "reset-launch-unread"),
        ("server unread", "reset-launch-unbound"),
        ("write refused", "reset-record-unwritten"),
    ] {
        let world = TurnWorld::new();
        let lane = lane_in(&world);
        let fleet = fleet_path(&lane);
        plant_lanes(&lane, json!([replaced(&world)]));
        let mut env = world.on_pane(PANE);
        match case {
            "record unread" => fs::write(&fleet, "{").unwrap(),
            "server unread" => env.retain(|(name, _)| name != "TMUX"),
            _ => {
                let item = item_path(&lane);
                fs::write(&item, "{}").unwrap();
                let mut lock = item.into_os_string();
                lock.push(".lock");
                fs::create_dir(lock).unwrap();
            }
        }
        let payload = json!({ "hook_event_name": "Stop", "session_id": SESSION }).to_string();
        let out = world.turn(&lane, "claude", &[], &payload, &env);
        assert_eq!(out.code, 0, "{case}: {}", out.stderr);
        let told = format!("model-unavailable={cause}");
        assert!(
            out.keyed().contains(&told.as_str()),
            "{case}: {}",
            out.stderr
        );
        if case != "record unread" {
            let fleet = read(&fleet);
            let check = &fleet["lanes"][0]["model_check"];
            assert_eq!(check["outcome"], "switched", "{case}: {fleet}");
            assert!(fleet["fleet_log"].is_null(), "{case}: {fleet}");
        }
    }
}

/// A refused successor leaves the fleet check and pending reservation free,
/// so the next switch tries the recovery again: refused by a launch setting
/// out of its form, or by a controller whose permission is unread.
#[test]
fn a_controllers_switch_reserves_nothing_when_successor_admission_refuses() {
    for case in ["setting refused", "permission unread"] {
        let world = TurnWorld::new();
        let account = world.root.join("accounts/claude-1");
        let mut env = world.on_pane(PANE);
        env.push((
            "CLAUDE_CONFIG_DIR".to_owned(),
            account.display().to_string(),
        ));
        let mut member = world.controller(PANE, "claude", &account, SESSION);
        member["model"] = json!("opus");
        if case == "setting refused" {
            env.push((
                "AGENT_RUNTIME_LAUNCH_PERMISSION".to_owned(),
                "no-such-posture".to_owned(),
            ));
        } else {
            // An adoption no row has stated the mode for.
            member["permission_unread"] = json!("rows-unrecorded");
            member.as_object_mut().unwrap().remove("permission");
        }
        world.plant_fleet(member);
        let payload = switched(SESSION, Some("claude-sonnet-4-5"));
        let out = world.turn(&world.checkout, "claude", &[], &payload, &env);
        assert_eq!(out.code, 0, "{case}: {}", out.stderr);
        assert_eq!(
            handed(&out),
            "lane-mail-check: model-unavailable=recovery-unstarted",
            "{case}: {}",
            out.stderr
        );
        let fleet = world.fleet();
        assert!(
            fleet["controller"]["model_check"].is_null(),
            "{case}: {fleet}"
        );
        assert!(fleet["controller"]["pending"].is_null(), "{case}: {fleet}");
        assert!(
            fleet["intents"].as_array().is_none_or(Vec::is_empty),
            "{case}: {fleet}"
        );
        let reads = "display-message -p #{pid} #{start_time}";
        for call in world.tmux_calls() {
            assert_eq!(call, reads, "{case}: a tmux call past the server read");
        }
        let again = world.turn(&world.checkout, "claude", &[], &payload, &env);
        assert_eq!(again.code, 0, "{case}: again: {}", again.stderr);
        assert_eq!(handed(&again), "", "{case}: again: handed twice");
    }
}

/// The planted account a lane's credential lives in, as the listing names it.
const ACCOUNT: &str = "/home/me/.aclaude";

/// [`ACCOUNT`]'s row of the listing: a measured Claude account whose weekly
/// window, its binding, is `weekly` percent used, read this instant.
fn account_row(weekly: u64) -> Value {
    let now = now_ms() / 1000;
    let iso = |secs: u64| agent_runtime::clock::iso_utc(now + secs);
    json!({
        "alias": "aclaude",
        "harness": "claude",
        "config_dir": ACCOUNT,
        "measured_through": "local",
        "status": "ok",
        "headroom_pct": 100 - weekly,
        "binding_bucket": "weekly",
        "binding_resets_at": iso(60 * 3600),
        "session_5h_pct": 5,
        "weekly_pct": weekly,
        "model_buckets": [],
        "resets": {"session": iso(3600), "weekly": iso(60 * 3600), "model": null, "monthly": null},
        "usage_rate_state": "measured",
        "usage_rate_pct_per_min": 0.005,
        "usage_age_s": 0,
    })
}

/// [`account_row`] on a week in use: the reader measured 0.06 a point a
/// minute, and the week resets 150 hours on.
fn busy_row(weekly: u64) -> Value {
    let reset = agent_runtime::clock::iso_utc(now_ms() / 1000 + 150 * 3600);
    let mut row = account_row(weekly);
    row["binding_resets_at"] = json!(reset);
    row["resets"]["weekly"] = json!(reset);
    row["usage_rate_pct_per_min"] = json!(0.06);
    row
}

/// Whether the keyed `line` opens with `want`'s fields, a field `want`
/// leaves empty (`age=`) taking any value: the child reads a planted
/// reading's age on its own clock, which can pass a second boundary after
/// the planter's.
fn tells(line: &str, want: &str) -> bool {
    let mut fields = line.split(' ');
    want.split(' ').all(|field| {
        fields
            .next()
            .is_some_and(|got| match field.strip_suffix('=') {
                Some(key) => got.split_once('=').is_some_and(|(k, _)| k == key),
                None => got == field,
            })
    })
}

/// The line the account mark told, the first keyed line naming the account,
/// its mark or its setting; `None` where it told nothing.
fn account_line(out: &TurnOut) -> Option<String> {
    out.keyed()
        .into_iter()
        .find(|line| {
            ["account=", "headroom=", "setting-range="]
                .iter()
                .any(|key| line.starts_with(key))
        })
        .map(str::to_owned)
}

/// A Stop of the lane's lead naming no transcript, so the context mark
/// takes no reading and the account is judged account-wide.
fn stop() -> String {
    json!({ "hook_event_name": "Stop", "session_id": SESSION }).to_string()
}

/// The verb run from `lane` under the install `hooks`, as
/// [`TurnWorld::turn`] runs it, for an install no harness names.
fn turn_under(world: &TurnWorld, lane: &Path, hooks: &Path, env: &[(String, String)]) -> TurnOut {
    use std::io::Write;
    let mut command = isolated();
    command
        .arg("turn-end")
        .arg("--hook-dir")
        .arg(hooks)
        .current_dir(lane)
        .env("PWD", lane)
        .env("HOME", &world.home)
        .env("XDG_STATE_HOME", world.root.join("state"))
        .env("PATH", tool_path(&[&world.stand_ins()]))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .envs(env.iter().map(|(name, value)| (name, value)))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().expect("orch-runtime");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stop().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    TurnOut {
        code: out.status.code().expect("an exit status"),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// What a case plants beside the listing.
#[derive(Clone, Copy)]
enum Beside {
    Nothing,
    /// The fleet's controller spends the lane's account: an overseer's seat.
    Seat,
    /// The launch record names a native identity file, as a hosted
    /// provider records it.
    Hosted,
    /// A launch record that is no JSON.
    LaunchUnread,
    /// A launch record whose bytes are no text.
    LaunchNotText,
}

/// The lane's launch record, holding `record`.
fn plant_launch_record(lane: &Path, record: &[u8]) {
    let launch = lane.join(".git/lane-launch");
    fs::create_dir_all(&launch).unwrap();
    fs::write(launch.join(format!("{ITEM}.json")), record).unwrap();
}

/// The account hook runs under the harness whose hosted launch it reads.
fn hosted_account_turn(
    world: &TurnWorld,
    lane: &Path,
    harness: &str,
    payload: &str,
    env: &[(String, String)],
) -> TurnOut {
    let identity = world.root.join("account-lead");
    plant_launch_record(
        lane,
        json!({"identity_file": identity}).to_string().as_bytes(),
    );
    let program_path = world.root.join(harness);
    copy_executable(Path::new("/bin/sh"), &program_path);
    let mut lead = program(agent_runtime());
    lead.args(["process", "lead", "--file"])
        .arg(&identity)
        .arg("--")
        .arg(program_path)
        .args(["-c", r#""$@"; exit $?"#, "lead"])
        .arg(binary())
        .arg("--no-private-env");
    world.turn_with(lead, lane, harness, &[], payload, env)
}

/// A lane's account mark at a Stop that left its context mark nothing to
/// hold, judged by this binary's own pick over the planted listing: room
/// tells nothing, on an account a controller sits on too, whatever that
/// controller spends; the headroom mark holds the turn end with the
/// handoff, on a seat as on any account, and so does a usage read refused
/// with a 429 whose last figure the account's burn could have spent to the
/// mark since it was taken, while a young figure with room passes; the owner's word, a directory the inventory does not
/// hold, an account nothing measured, a hosted lane, a Pi reading that named
/// no model and an install naming no harness are told and passed; a
/// headroom setting outside its form holds on the setting.
#[test]
fn a_lanes_account_mark_tells_each_answer_the_judge_gives() {
    let mut unmeasured = account_row(10);
    unmeasured["status"] = json!("no_credentials");
    let refused = |weekly: u64| {
        let mut row = account_row(weekly);
        row["status"] = json!("rate_limited");
        row["usage_age_s"] = json!(3300);
        row
    };
    type Case<'a> = (
        &'a str,
        Value,
        &'a str,
        &'a [(&'a str, &'a str)],
        &'a str,
        Beside,
        i32,
        Option<&'a str>,
    );
    let cases: Vec<Case> = vec![
        (
            "room",
            account_row(10),
            "claude",
            &[],
            ".aclaude",
            Beside::Nothing,
            0,
            None,
        ),
        (
            "walled",
            account_row(98),
            "claude",
            &[],
            ".aclaude",
            Beside::Nothing,
            2,
            Some("headroom=2 bucket=weekly mark=3"),
        ),
        (
            "a refused read on a young figure with room",
            refused(10),
            "claude",
            &[],
            ".aclaude",
            Beside::Nothing,
            0,
            None,
        ),
        (
            "a refused read on a figure its burn could have spent to the mark",
            refused(95),
            "claude",
            &[("AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR", "100")],
            ".aclaude",
            Beside::Nothing,
            2,
            Some("headroom=refused last=5 bucket=weekly age= mark=3"),
        ),
        (
            "a seat with room on a measured week",
            busy_row(50),
            "claude",
            &[],
            ".aclaude",
            Beside::Seat,
            0,
            None,
        ),
        (
            "a seat at the headroom mark",
            busy_row(98),
            "claude",
            &[],
            ".aclaude",
            Beside::Seat,
            2,
            Some("headroom=2 bucket=weekly mark=3"),
        ),
        (
            "the owner's word",
            account_row(10),
            "claude",
            &[("AGENT_RUNTIME_ACCOUNT_RETIRE", "aclaude=2020-01-01")],
            ".aclaude",
            Beside::Nothing,
            0,
            Some("account=retired"),
        ),
        (
            "unlisted account",
            account_row(10),
            "claude",
            &[],
            ".other",
            Beside::Nothing,
            0,
            Some("account=unlisted"),
        ),
        (
            "unmeasured",
            unmeasured,
            "claude",
            &[],
            ".aclaude",
            Beside::Nothing,
            0,
            Some("account=unmeasured"),
        ),
        (
            "hosted",
            account_row(98),
            "claude",
            &[],
            ".aclaude",
            Beside::Hosted,
            0,
            Some("account=host-measured"),
        ),
        (
            "launch record unread",
            account_row(98),
            "claude",
            &[],
            ".aclaude",
            Beside::LaunchUnread,
            0,
            None,
        ),
        (
            "launch record not text",
            account_row(98),
            "claude",
            &[],
            ".aclaude",
            Beside::LaunchNotText,
            0,
            None,
        ),
        (
            "pi with no model",
            account_row(10),
            "pi",
            &[],
            ".aclaude",
            Beside::Nothing,
            0,
            Some("account=unmeasured"),
        ),
        (
            "unlisted harness",
            account_row(10),
            "",
            &[],
            ".aclaude",
            Beside::Nothing,
            0,
            Some("account=unlisted"),
        ),
        (
            "headroom setting",
            account_row(10),
            "claude",
            &[("ORCH_HANDOFF_HEADROOM_PCT", "101")],
            ".aclaude",
            Beside::Nothing,
            2,
            Some("setting-range=ORCH_HANDOFF_HEADROOM_PCT=101"),
        ),
    ];
    for (case, row, harness, extra, dir, beside, code, want) in cases {
        let world = TurnWorld::new();
        let lane = lane_in(&world);
        let now = now_ms() / 1000;
        let planted = plant_listing(&world.root, &world.account_state(), &[row], now);
        let account = world.home.join(dir);
        match beside {
            Beside::Nothing | Beside::Hosted => {}
            Beside::Seat => {
                fs::write(fleet_path(&lane), json!({ "lanes": [] }).to_string()).unwrap();
                let Reading::Live(own) = process::identity(std::process::id()) else {
                    panic!("this test's own identity reads");
                };
                agent_runtime::group::seat(
                    &world.account_state(),
                    &fleet_path(&lane),
                    &own,
                    &world.home.join(".aclaude").display().to_string(),
                )
                .unwrap();
            }
            Beside::LaunchUnread => plant_launch_record(&lane, b"{"),
            Beside::LaunchNotText => plant_launch_record(&lane, &[0xff, 0xfe]),
        }
        let mut env = planted.env;
        env.push((
            "CLAUDE_CONFIG_DIR".to_owned(),
            account.display().to_string(),
        ));
        env.extend(
            extra
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
        );
        let out = if matches!(beside, Beside::Hosted) {
            hosted_account_turn(&world, &lane, harness, &stop(), &env)
        } else if harness.is_empty() {
            turn_under(&world, &lane, &world.root.join("install/hooks"), &env)
        } else {
            world.turn(&lane, harness, &[], &stop(), &env)
        };
        assert_eq!(out.code, code, "{case}: {}", out.stderr);
        if matches!(beside, Beside::LaunchUnread | Beside::LaunchNotText) {
            assert_eq!(out.keyed(), ["lane-lead=unread"], "{case}: {}", out.stderr);
        }
        let told = account_line(&out);
        match want {
            None => assert_eq!(told, None, "{case}: {}", out.stderr),
            Some(want) => assert!(
                told.as_deref().is_some_and(|line| tells(line, want)),
                "{case}: {told:?}\n{}",
                out.stderr
            ),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum CoSpender {
    Relaunched,
    EarlyWorker,
    LateWorker,
    UndatedWorker,
    Stopped,
    StoppedIntent,
    Parked,
    ModelWindow,
    RestartRecoveryLog,
    RestartRecoveryIntent,
    ProviderRecoveryIntent,
    RestartBeforeConfirmation,
    RestartWithoutConfirmationTime,
}

/// A refused reading at 87% has ten points to the 97% mark.
/// At twelve points per hour, a sampled lane relaunched on the same
/// account leaves six points of spend over thirty minutes. A recorded
/// worker beside a sampled lane splits that rate, so a new lane brings
/// the projected spend to nine points.
fn refused_reading_with_fleet_spend(case: CoSpender, weekly: u64, expected: i32) {
    use agent_runtime::accounts::cache::{Refusal, record_path, write_refusal};
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    let world = TurnWorld::new();
    let lane = lane_in(&world);
    let now = now_ms() / 1000;
    let mut row = account_row(weekly);
    row["usage_age_s"] = json!(1800);
    row["usage_rate_pct_per_min"] = json!(0.2);
    let stamp = agent_runtime::clock::iso_utc;
    if matches!(case, CoSpender::ModelWindow) {
        row["weekly_pct"] = json!(10);
        row["binding_bucket"] = json!("model");
        row["binding_resets_at"] = json!(stamp(now + 60 * 3600));
        row["model_buckets"] =
            json!([{"label": "Opus", "pct": weekly, "resets_at": row["binding_resets_at"]}]);
    }
    let state = world.account_state();
    let mut env = plant_listing(&world.root, &state, &[row], now).env;
    let account = world.home.join(".aclaude");
    let account = account.to_str().unwrap();
    write_refusal(
        &record_path(&state.join("usage"), "claude", account),
        "claude",
        account,
        Refusal {
            endpoint: "usage".into(),
            status: "rate_limited".into(),
            code: Some("429".into()),
            detail: "usage query refused with HTTP 429".into(),
            expires_at: now + 300,
        },
        now,
    )
    .unwrap();
    env.push(("CLAUDE_CONFIG_DIR".to_owned(), account.to_owned()));
    let Reading::Live(leader) = process::identity(std::process::id()) else {
        panic!("this test's own identity reads");
    };
    let live_lane = |item, since| {
        json!({"item": item, "status": "running", "account": account,
            "session_since": stamp(since), "launch": {"pid": leader.pid, "start": leader.start}})
    };
    let sampled = live_lane("ken-sampled", now - 2700);
    let mut later = live_lane("ken-later", now - 900);
    let mut log = Vec::new();
    let mut intents = Vec::new();
    let mut worker = None;
    if matches!(
        case,
        CoSpender::EarlyWorker | CoSpender::LateWorker | CoSpender::UndatedWorker
    ) {
        let path = agent_runtime::group::worker_file(&state, "recorded").unwrap();
        let mut process = Owned(
            program(agent_runtime())
                .args([
                    "process",
                    "lead",
                    "--worker",
                    "recorded",
                    "--account",
                    account,
                    "--",
                    "/bin/sh",
                    "-c",
                    "printf 'ready\\n'; exec sleep 30",
                ])
                .env("AGENT_RUNTIME_ACCOUNT_STATE_DIR", &state)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut ready = String::new();
        BufReader::new(process.0.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready, "ready\n");
        let mut record = read(&path);
        match case {
            CoSpender::EarlyWorker => record["started_at"] = json!(stamp(now - 2700)),
            CoSpender::UndatedWorker => {
                record.as_object_mut().unwrap().remove("started_at");
            }
            _ => {}
        }
        if !matches!(case, CoSpender::LateWorker) {
            fs::write(&path, record.to_string()).unwrap();
        }
        worker = Some((process, path));
    } else {
        later["account_spend_since"] = json!(stamp(now - 2700));
        let restart_close = |at| {
            json!({
                "kind": "close", "item": "ken-later", "at": stamp(at),
                "disposition": "no-landing", "reason": "restart-recovery", "source": "overseer",
            })
        };
        let restart_intent = |completed_at: Option<u64>| {
            json!({
                "id": "launch-session:ken-later:2-1", "op":"launch-session", "target":"ken-later",
                "created_at":stamp(now - 2000), "outcome":"confirmed",
                "completed_at":completed_at.map(stamp), "lane_since":stamp(now - 2000),
            })
        };
        match case {
            CoSpender::Relaunched => {
                log.push(restart_close(now - 2100));
                intents.push(restart_intent(Some(now - 1900)));
                log.push(json!({"kind":"close", "item":"ken-later", "at":stamp(now - 1200),
                    "disposition":"no-landing", "reason":"model-switch", "source":"model-recovery"}));
            }
            CoSpender::Stopped => log.push(json!({"kind":"close", "item":"ken-later",
                "at": stamp(now - 2100), "disposition":"no-landing"})),
            CoSpender::StoppedIntent => intents.push(json!({
                "id":"close-resources:ken-later:1-1", "op":"close-resources",
                "target":"ken-later", "outcome":"confirmed",
                "created_at":stamp(now - 2110), "completed_at":stamp(now - 2100),
            })),
            CoSpender::Parked => {
                later["pauses"] = json!([{"from":stamp(now - 2100),
                "to":stamp(now - 900), "cause":"parked"}])
            }
            CoSpender::RestartRecoveryLog => log.push(restart_close(now - 1200)),
            CoSpender::RestartRecoveryIntent | CoSpender::ProviderRecoveryIntent => intents.push(json!({
                "id":"close-resources:ken-later:1-1", "op":"close-resources",
                "target":"ken-later", "outcome":"confirmed",
                "created_at":stamp(now - 1210), "completed_at":stamp(now - 1200),
                "lane_since":stamp(now - 2700),
                "close":{"ground":"no-landing",
                    "reason":if matches!(case, CoSpender::ProviderRecoveryIntent) {"provider-stop"} else {"restart-recovery"},
                    "source":if matches!(case, CoSpender::ProviderRecoveryIntent) {"provider-route"} else {"overseer"}},
            })),
            CoSpender::RestartBeforeConfirmation | CoSpender::RestartWithoutConfirmationTime => {
                log.push(restart_close(now - 2100));
                let confirmation =
                    matches!(case, CoSpender::RestartBeforeConfirmation).then_some(now - 1600);
                intents.push(restart_intent(confirmation));
            }
            _ => {}
        }
    }
    fs::write(
        fleet_path(&lane),
        json!({"lanes":[sampled,later],"fleet_log":log,"intents":intents}).to_string(),
    )
    .unwrap();
    let out = world.turn(&lane, "claude", &[], &stop(), &env);
    assert_eq!(out.code, expected, "{case:?}: {}", out.stderr);
    let bucket = if matches!(case, CoSpender::ModelWindow) {
        "model"
    } else {
        "weekly"
    };
    let want = format!(
        "headroom=refused last={} bucket={bucket} age= mark=3",
        100 - weekly
    );
    let answer = account_line(&out);
    if expected == 0 {
        assert_eq!(answer, None, "{case:?}: {}", out.stderr);
    } else {
        assert!(
            answer.is_some_and(|line| tells(&line, &want)),
            "{case:?}: {}",
            out.stderr
        );
    }
    if matches!(case, CoSpender::LateWorker) {
        let (_, path) = worker.as_ref().unwrap();
        assert!(
            read(path)["started_at"]
                .as_str()
                .and_then(agent_runtime::clock::epoch_secs)
                .is_some_and(|start| start >= now)
        );
    }
}

#[test]
fn a_same_account_relaunch_does_not_add_spend_to_a_refused_reading() {
    refused_reading_with_fleet_spend(CoSpender::Relaunched, 87, 0);
}

#[test]
fn a_recorded_worker_shares_the_sample_rate_on_a_refused_reading() {
    refused_reading_with_fleet_spend(CoSpender::EarlyWorker, 87, 0);
}

#[test]
fn a_refused_reading_charges_a_recorded_worker_that_may_have_joined_after_it() {
    for case in [CoSpender::LateWorker, CoSpender::UndatedWorker] {
        // The two fleet lanes burn 12 points. The wider 13-point margin
        // only closes when the additional worker's spend is charged.
        refused_reading_with_fleet_spend(case, 87, 2);
        refused_reading_with_fleet_spend(case, 84, 2);
    }
}

#[test]
fn a_refused_reading_charges_a_relaunch_that_could_not_spend_at_the_sample() {
    for case in [
        CoSpender::Stopped,
        CoSpender::StoppedIntent,
        CoSpender::Parked,
        CoSpender::ModelWindow,
    ] {
        refused_reading_with_fleet_spend(case, 87, 2);
    }
}

#[test]
fn a_refused_reading_charges_restart_recovery_before_the_close_receipt() {
    for case in [
        CoSpender::RestartRecoveryLog,
        CoSpender::RestartRecoveryIntent,
        CoSpender::ProviderRecoveryIntent,
    ] {
        refused_reading_with_fleet_spend(case, 87, 2);
    }
}

#[test]
fn a_refused_reading_charges_restart_recovery_until_a_dated_confirmation() {
    for case in [
        CoSpender::RestartBeforeConfirmation,
        CoSpender::RestartWithoutConfirmationTime,
    ] {
        refused_reading_with_fleet_spend(case, 87, 2);
    }
}

/// A lane at its account's headroom mark is told to hand off once. A later turn
/// end of the same session without the handoff, continued or fresh, ends
/// the turn under `handoff-stopped` and sends the overseer a
/// `lane-stopped` notice from the lane; a new session is told again; the
/// handoff record written passes the turn end as it always did.
#[test]
fn a_lane_told_at_its_account_mark_is_held_once_and_its_stop_told_to_the_overseer() {
    let world = TurnWorld::new();
    let lane = lane_in(&world);
    let now = now_ms() / 1000;
    let planted = plant_listing(&world.root, &world.account_state(), &[account_row(98)], now);
    let account = world.home.join(".aclaude").display().to_string();
    let mut env = planted.env;
    env.push(("CLAUDE_CONFIG_DIR".to_owned(), account));
    env.push((
        "LANE_MAIL_CLI".to_owned(),
        lane_mail().display().to_string(),
    ));
    let stop_of = |session: &str, active: bool| {
        json!({"hook_event_name": "Stop", "session_id": session, "stop_hook_active": active})
            .to_string()
    };
    let sent = || {
        let outbox = lane
            .join("tmp/lane-mail")
            .join(ITEM)
            .join("to-overseer.jsonl");
        fs::read_to_string(outbox).unwrap_or_default()
    };
    let stopped = format!("lane-mail-check: lane-stopped={ITEM}");

    let told = world.turn(&lane, "claude", &[], &stop_of(SESSION, false), &env);
    assert_eq!(told.code, 2, "{}", told.stderr);
    let line = account_line(&told).unwrap_or_default();
    assert!(
        line.starts_with("headroom=2 bucket=weekly"),
        "{}",
        told.stderr
    );
    assert!(!sent().contains(&stopped), "{}", sent());

    for (case, payload) in [
        ("continued", stop_of(SESSION, true)),
        ("fresh", stop_of(SESSION, false)),
    ] {
        let out = world.turn(&lane, "claude", &[], &payload, &env);
        assert_eq!(
            (out.code, out.stdout.as_str()),
            (0, ""),
            "{case}: {}",
            out.stderr
        );
        assert_eq!(
            out.keyed().first().copied(),
            Some("handoff-stopped=headroom"),
            "{case}: {}",
            out.stderr
        );
        assert!(
            sent().contains(&stopped),
            "{case}: {}\n{}",
            out.stderr,
            sent()
        );
    }

    let other = world.turn(&lane, "claude", &[], &stop_of("native-2", false), &env);
    assert_eq!(other.code, 2, "{}", other.stderr);

    // A record that cannot take the session still holds a fresh turn end,
    // and then a continued one ends the turn.
    let record = lane.join("tmp/lane-mail").join(ITEM).join("handoff-told");
    fs::remove_file(&record).unwrap();
    fs::create_dir(&record).unwrap();
    let unrecorded = format!("handoff-told-unrecorded={}", record.display());
    for (active, code, stop) in [(false, 2, false), (true, 0, true)] {
        let out = world.turn(&lane, "claude", &[], &stop_of("native-4", active), &env);
        assert_eq!(out.code, code, "{active}: {}", out.stderr);
        let keyed = out.keyed();
        assert!(
            keyed.contains(&unrecorded.as_str()),
            "{active}: {}",
            out.stderr
        );
        assert_eq!(
            keyed.contains(&"handoff-stopped=headroom"),
            stop,
            "{active}: {}",
            out.stderr
        );
    }
    fs::remove_dir(&record).unwrap();

    let state = support::item_record(&lane.join("tmp"), ITEM);
    fs::create_dir_all(state.parent().unwrap()).unwrap();
    fs::write(&state, json!({"handoff": {"remaining": ["x"]}}).to_string()).unwrap();
    let handed = world.turn(&lane, "claude", &[], &stop_of("native-3", false), &env);
    assert_eq!(
        (handed.code, handed.stdout.as_str()),
        (0, ""),
        "{}",
        handed.stderr
    );
    assert_eq!(account_line(&handed), None, "{}", handed.stderr);
}

/// A row of the listing for `harness`'s own directory under the home,
/// walled at 98 percent of its binding bucket.
fn walled_home_row(harness: &str) -> Value {
    let mut row = account_row(98);
    row["alias"] = json!(format!("{harness}-home"));
    row["harness"] = json!(harness);
    row["config_dir"] = json!(format!("/home/me/.{harness}"));
    if harness == "copilot" {
        row["binding_bucket"] = json!("monthly");
        row["monthly_pct"] = json!(98);
        row["plan"] = json!("individual");
        row["resets"]["monthly"] = row["resets"]["weekly"].clone();
    }
    row
}

/// How a case's session names the account it runs, and what it plants
/// beside its listing.
#[derive(Clone, Copy)]
enum Named {
    /// No home variable: the harness's own directory under `HOME`.
    Home,
    /// `LANES_HOME` names the home the harness's directory is under.
    LanesHome,
    /// `LANES_HOME` set empty, which names no home.
    LanesHomeEmpty,
    /// The harness's own directory under `HOME`, and a launch record
    /// naming a native identity file.
    HomeHosted,
    /// `CLAUDE_CONFIG_DIR` names [`ACCOUNT`]'s directory, and the lane
    /// root's private env file retires that account.
    PrivateEnv,
    /// `CLAUDE_CONFIG_DIR` names [`ACCOUNT`]'s directory, and the Stop
    /// names a transcript whose session runs the model held here.
    Transcript(&'static str),
    /// No home variable, and the Stop names a Pi transcript whose session
    /// runs the `github-copilot/` model held here; the owner states the
    /// Copilot pool of the Pi root under `HOME`, walled at 98 percent.
    PiTranscript(&'static str),
}

/// The account a lane's mark judges is the one its session runs: with no
/// home variable, the harness's own directory under `LANES_HOME`, or under
/// `HOME` where `LANES_HOME` is unset or empty; a Codex lane's launch record
/// makes no hosted lane; the pick reads no private env file the turn end
/// reads none of; and a session's own model is judged on that model's
/// window, so a walled Opus window holds an Opus session and leaves a
/// Sonnet session its room; a Pi lane's is the Pi root under `HOME` its
/// transcript's provider bills.
#[test]
fn a_lanes_account_mark_judges_the_account_and_model_its_session_names() {
    let walled = "headroom=2 bucket=weekly";
    let mut opus = account_row(10);
    opus["model_buckets"] = json!([{"label": "Opus 5", "pct": 98,
        "resets_at": agent_runtime::clock::iso_utc(now_ms() / 1000 + 4 * 86_400)}]);
    let cases = [
        (
            "claude home",
            "claude",
            walled_home_row("claude"),
            Named::Home,
            2,
            Some(walled),
        ),
        (
            "lanes home",
            "claude",
            walled_home_row("claude"),
            Named::LanesHome,
            2,
            Some(walled),
        ),
        (
            "empty lanes home",
            "claude",
            walled_home_row("claude"),
            Named::LanesHomeEmpty,
            2,
            Some(walled),
        ),
        (
            "codex home",
            "codex",
            walled_home_row("codex"),
            Named::Home,
            2,
            Some(walled),
        ),
        (
            "codex launch record",
            "codex",
            walled_home_row("codex"),
            Named::HomeHosted,
            2,
            Some(walled),
        ),
        (
            "copilot home",
            "copilot",
            walled_home_row("copilot"),
            Named::Home,
            // Copilot's Stop is refused on stdout at status 0.
            0,
            Some("headroom=2 bucket=monthly"),
        ),
        (
            "private env file",
            "claude",
            account_row(10),
            Named::PrivateEnv,
            0,
            None,
        ),
        (
            "own model",
            "claude",
            opus.clone(),
            Named::Transcript("claude-opus-5"),
            2,
            Some("headroom=2 bucket=model"),
        ),
        (
            "another model's window",
            "claude",
            opus,
            Named::Transcript("claude-sonnet-5-5"),
            0,
            None,
        ),
        (
            "pi root",
            "pi",
            account_row(10),
            Named::PiTranscript("gpt-5"),
            2,
            Some("headroom=2 bucket=monthly"),
        ),
    ];
    for (case, harness, row, named, code, want) in cases {
        let world = TurnWorld::new();
        let lane = lane_in(&world);
        let listed = match named {
            Named::LanesHome => world.root.join("lanes"),
            _ => world.root.clone(),
        };
        let planted = plant_listing(&listed, &world.account_state(), &[row], now_ms() / 1000);
        let mut env: Vec<(String, String)> = planted
            .env
            .into_iter()
            .filter(|(name, _)| name != "HOME")
            .collect();
        let mut add = |name: &str, value: String| env.push((name.to_owned(), value));
        let account = world.home.join(".aclaude").display().to_string();
        let mut payload = stop();
        match named {
            Named::Home | Named::HomeHosted => {}
            Named::LanesHome => add("LANES_HOME", listed.join("home").display().to_string()),
            Named::LanesHomeEmpty => add("LANES_HOME", String::new()),
            Named::PrivateEnv => {
                add("CLAUDE_CONFIG_DIR", account);
                fs::write(
                    lane.join(".env.local"),
                    "AGENT_RUNTIME_ACCOUNT_RETIRE=aclaude=2020-01-01\n",
                )
                .unwrap();
            }
            Named::Transcript(model) => {
                add("CLAUDE_CONFIG_DIR", account);
                add("DISABLE_AUTO_COMPACT", "1".to_owned());
                let transcript = world.root.join("transcript.jsonl");
                let usage = json!({"type": "assistant", "message": {"model": model,
                    "usage": {"input_tokens": 1, "cache_read_input_tokens": 992,
                              "cache_creation_input_tokens": 0, "output_tokens": 7}}});
                fs::write(&transcript, format!("{usage}\n")).unwrap();
                payload = json!({ "hook_event_name": "Stop", "session_id": SESSION,
                                  "transcript_path": transcript })
                .to_string();
            }
            Named::PiTranscript(model) => {
                let root = world.home.join(".pi").join("agent");
                fs::create_dir_all(&root).unwrap();
                add(
                    "AGENT_RUNTIME_COPILOT_POOL",
                    format!("{}=98/100", root.display()),
                );
                let transcript = world.root.join("transcript.jsonl");
                let usage = json!({"type": "message", "message": {"role": "assistant",
                    "provider": "github-copilot", "model": model,
                    "usage": {"input": 1, "output": 7, "cacheRead": 992, "cacheWrite": 0}}});
                fs::write(&transcript, format!("{usage}\n")).unwrap();
                payload = json!({ "hook_event_name": "Stop", "session_id": SESSION,
                                  "transcript_path": transcript })
                .to_string();
            }
        }
        let out = if matches!(named, Named::HomeHosted) {
            hosted_account_turn(&world, &lane, harness, &payload, &env)
        } else {
            world.turn(&lane, harness, &[], &payload, &env)
        };
        assert_eq!(out.code, code, "{case}: {}", out.stderr);
        let told = account_line(&out);
        match want {
            None => assert_eq!(told, None, "{case}: {}", out.stderr),
            Some(want) => assert!(
                told.as_deref().is_some_and(|line| line.starts_with(want)),
                "{case}: {told:?}\n{}",
                out.stderr
            ),
        }
    }
}

/// An account read that outlasts the ceiling, here the provider's listing
/// held past it, is killed with its group and told `account=timeout`, and the
/// turn ends; the held read is the planted provider's, which would end on
/// its own bound past the ceiling.
#[test]
fn an_account_read_past_its_ceiling_is_told_and_passed() {
    let world = TurnWorld::new();
    let lane = lane_in(&world);
    let fifo = world.root.join("accounts.fifo");
    mkfifo(&fifo);
    let now = now_ms() / 1000;
    let mut env = plant_listing(&world.root, &world.account_state(), &[], now).env;
    for (name, value) in [
        (
            "ORCH_LANE_HOST",
            fixtures()
                .join("lane-host-hold/lane-host")
                .display()
                .to_string(),
        ),
        ("LANE_HOST_HOLD_FIFO", fifo.display().to_string()),
        ("HOLD_BOUND_SECS", "25".to_owned()),
        (
            "CLAUDE_CONFIG_DIR",
            world.home.join(".aclaude").display().to_string(),
        ),
    ] {
        env.push((name.to_owned(), value));
    }
    let out = world.turn(&lane, "claude", &[], &stop(), &env);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        account_line(&out).as_deref(),
        Some("account=timeout"),
        "{}",
        out.stderr
    );
    let held = fs::read_to_string(world.root.join("accounts.fifo.log")).unwrap_or_default();
    assert_eq!(
        held, "accounts\n",
        "the held read is the provider's listing"
    );
}

/// Only a Claude session's switch is judged, the one harness whose model
/// ids the rule reads: the same event under another harness's install
/// records nothing.
#[test]
fn a_model_switch_under_another_harness_install_passes_silently() {
    let world = TurnWorld::new();
    let lane = lane_in(&world);
    plant_lanes(&lane, json!([entry(&world, "opus")]));
    let payload = switched(SESSION, Some("claude-sonnet-4-5"));
    let out = lane_turn(&world, &lane, "codex", &payload, PANE);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout, "", "handed");
    let fleet = read(&fleet_path(&lane));
    assert!(fleet["lanes"][0]["model_check"].is_null(), "{fleet}");
}

/// A lane's Stop under settings that do not load, a mark key out of form
/// in the checkout's settings file, passes with the gap told before any
/// mark: no account is judged.
#[test]
fn settings_that_do_not_load_pass_a_lanes_stop_unanswered() {
    let world = TurnWorld::new();
    let lane = lane_in(&world);
    plant_lanes(&lane, json!([entry(&world, "opus")]));
    fs::write(
        lane.join("kendex.settings.toml"),
        "[env]\nORCH_HANDOFF_CONTEXT_PCT = \"90\n",
    )
    .unwrap();
    let out = lane_turn(&world, &lane, "claude", &stop(), PANE);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        out.keyed().first().copied(),
        Some("handoff-unanswered=settings"),
        "{}",
        out.stderr
    );
    assert_eq!(account_line(&out), None, "{}", out.stderr);
}

/// The runtime's entry a hosted switch's stop job runs, installed where the
/// lane's checkout names it.
fn install_entry(lane: &Path) {
    let scripts = lane.join(".agents/skills/orch/scripts");
    fs::create_dir_all(&scripts).unwrap();
    write_executable(
        &scripts.join("orch-runtime"),
        format!(
            "#!/bin/bash\nexec '{}' --no-private-env \"$@\"\n",
            binary().display()
        ),
    );
}

/// A hosted lane with no fleet record: its launch record naming the group
/// record `file`, launched on `opus`, and the stop job's entry installed.
fn hosted_lane(world: &TurnWorld, file: &Path) -> PathBuf {
    let lane = lane_in(world);
    let record = json!({"identity_file": file, "model": "opus",
                        "launched_at": "2026-11-12T00:00:00Z"});
    plant_launch_record(&lane, record.to_string().as_bytes());
    install_entry(&lane);
    lane
}

/// A process group this row made and recorded, stopped through the verb
/// under test and its leader reaped on the way out, past a failed assertion
/// too.
struct Group {
    file: PathBuf,
    leader: std::process::Child,
}

impl Drop for Group {
    fn drop(&mut self) {
        let _ = program(agent_runtime())
            .args(["process", "stop", "--grace-secs", "1", "--file"])
            .arg(&self.file)
            .output();
        let _ = self.leader.kill();
        let _ = self.leader.wait();
    }
}

/// The verb run as [`TurnWorld::turn`] runs it on `payload`, inside a group
/// a lead made and recorded at `file`. The launch leads a member beside the
/// verb and waits on it after the hook returns. A second harness can serve
/// the hook instead of the lead.
fn turn_in_group(
    world: &TurnWorld,
    lane: &Path,
    file: &Path,
    payload: &str,
    nested: bool,
) -> Group {
    let input = world.root.join("payload.json");
    fs::write(&input, payload).unwrap();
    let line = r#"sleep 600 >/dev/null 2>&1 & printf '%s\n' "$!" > "$1/member"; shift; "$@" < "$TURN_PAYLOAD" > "$TURN_OUT" 2> "$TURN_ERR"; printf 'done\n' > "$TURN_DONE"; wait"#;
    let harness = world.root.join("claude");
    copy_executable(Path::new("/bin/bash"), &harness);
    let mut launch = program(agent_runtime());
    launch
        .args(["process", "lead", "--file"])
        .arg(file)
        .arg("--")
        .arg(&harness)
        .args(["-c", line, "lane"])
        .arg(&world.root);
    if nested {
        launch
            .arg(&harness)
            .args(["-c", r#""$@"; exit $?"#, "nested"]);
    }
    let leader = launch
        .arg(binary())
        .args(["--no-private-env", "turn-end", "--hook-dir"])
        .arg(world.hooks("claude"))
        .current_dir(lane)
        .env("PWD", lane)
        .env("HOME", &world.home)
        .env("XDG_STATE_HOME", world.root.join("state"))
        .env("PATH", tool_path(&[&world.stand_ins()]))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("TURN_PAYLOAD", &input)
        .env("TURN_OUT", world.root.join("turn.out"))
        .env("TURN_ERR", world.root.join("turn.err"))
        .env("TURN_DONE", world.root.join("turn.done"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    Group {
        file: file.to_path_buf(),
        leader,
    }
}

/// What the verb inside the group answered, once it marked itself done.
fn group_answer(world: &TurnWorld, group: &mut Group) -> TurnOut {
    let done = world.root.join("turn.done");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !done.exists() {
        assert!(
            group.leader.try_wait().unwrap().is_none(),
            "the group ended before the hook answered"
        );
        assert!(
            std::time::Instant::now() < deadline,
            "the turn end inside the group never finished"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    TurnOut {
        code: 0,
        stdout: fs::read_to_string(world.root.join("turn.out")).unwrap_or_default(),
        stderr: fs::read_to_string(world.root.join("turn.err")).unwrap_or_default(),
    }
}

/// The member the group's leader started beside the verb.
fn group_member(world: &TurnWorld) -> u32 {
    let path = world.root.join("member");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if let Ok(text) = fs::read_to_string(&path)
            && text.ends_with('\n')
        {
            return text.trim().parse().unwrap();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the member was never started"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The predecessor stop's job log beside the item's record.
fn stop_log(lane: &Path) -> PathBuf {
    item_path(lane).with_extension("predecessor-stop.log")
}

/// A hosted lane's switch whose turn end runs in the group its launch
/// recorded is checked, marked started and handed off on the item's record,
/// and its predecessor stopped by its own job: the whole group ends and a
/// process outside it lives. A switch whose turn end is outside the
/// recorded group is told `launch-unread` once and stops nothing.
#[test]
fn a_hosted_lanes_switch_stops_only_a_predecessor_whose_group_holds_this_turn_end() {
    use std::os::unix::process::CommandExt;
    let payload = switched(SESSION, Some("claude-sonnet-4-5"));
    let world = TurnWorld::new();
    let file = world.root.join("lane-host-pid");
    let lane = hosted_lane(&world, &file);
    let bystander = Owned(
        program("sleep")
            .arg("600")
            .process_group(0)
            .spawn()
            .unwrap(),
    );
    let mut group = turn_in_group(&world, &lane, &file, &payload, false);
    let member = group_member(&world);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while group.leader.try_wait().unwrap().is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "the group was never stopped"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while live(member) {
        assert!(
            std::time::Instant::now() < deadline,
            "a member outlived the stop"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        live(bystander.pid()),
        "a process outside the group was stopped"
    );
    assert!(stop_log(&lane).exists(), "the stop ran as its own job");
    let record = read(&item_path(&lane));
    let check = &record["model_checks"][SESSION];
    assert_eq!(check["outcome"], "switched", "{record}");
    assert_eq!(check["recovery_started"], true, "{record}");
    assert_eq!(record["handoff"]["cause"], "model-switched", "{record}");
    assert_eq!(record["handoff"]["session_id"], SESSION, "{record}");
    assert!(record["handoff"]["stop_failure"].is_null(), "{record}");
    // The stop can end the turn end before it tells the switch: where it
    // told anything, it told the switch.
    let told_lines = told(&TurnOut {
        code: 0,
        stdout: fs::read_to_string(world.root.join("turn.out")).unwrap_or_default(),
        stderr: fs::read_to_string(world.root.join("turn.err")).unwrap_or_default(),
    });
    let said: Vec<&String> = told_lines
        .iter()
        .filter(|l| l.starts_with("model-"))
        .collect();
    assert!(
        said.is_empty() || said == ["model-switched=opus observed=claude-sonnet-4-5"],
        "{said:?}"
    );

    let world = TurnWorld::new();
    let file = world.root.join("lane-host-pid");
    let lane = hosted_lane(&world, &file);
    let outside = Owned(
        program("sleep")
            .arg("600")
            .process_group(0)
            .spawn()
            .unwrap(),
    );
    fs::write(
        &file,
        json!({"pid": outside.pid(), "start": start_of(outside.pid())}).to_string(),
    )
    .unwrap();
    for (told_now, want) in [
        ("first", "lane-mail-check: model-unavailable=launch-unread"),
        ("again", ""),
    ] {
        let out = world.turn(&lane, "claude", &[], &payload, &[]);
        assert_eq!(out.code, 0, "outside {told_now}: {}", out.stderr);
        assert_eq!(handed(&out), want, "outside {told_now}: {}", out.stderr);
    }
    assert!(
        live(outside.pid()),
        "the recorded group was stopped from outside it"
    );
    assert!(
        !stop_log(&lane).exists(),
        "a stop job started from outside the group"
    );
    assert!(read(&item_path(&lane))["handoff"].is_null());
}

#[test]
fn a_nested_hosted_model_switch_leaves_the_leads_record_and_process_alone() {
    let world = TurnWorld::new();
    let file = world.root.join("lane-host-pid");
    let lane = hosted_lane(&world, &file);
    let mut payload: Value =
        serde_json::from_str(&switched("nested", Some("claude-sonnet-4-5"))).unwrap();
    payload["source"] = json!("resume");
    let mut group = turn_in_group(&world, &lane, &file, &payload.to_string(), true);
    let out = group_answer(&world, &mut group);
    assert_eq!((out.stdout.as_str(), out.stderr.as_str()), ("", ""));
    assert!(
        !item_path(&lane).exists(),
        "the nested switch wrote the item record"
    );
    assert!(
        !stop_log(&lane).exists(),
        "the nested switch started a stop"
    );
    assert!(group.leader.try_wait().unwrap().is_none());
}

/// A hosted lane's switch inside its group whose handoff cannot be written,
/// or whose stop's job cannot start, is handed to the session with the
/// step's words, and the group stands.
#[test]
fn a_hosted_lanes_switch_whose_handoff_or_stop_cannot_start_stops_nothing() {
    type Plant = fn(&Path);
    let cases: [(&str, Plant, &str, &str); 2] = [
        (
            "handoff unwritten",
            |lane| {
                let mut record = read(&item_path(lane));
                record["handoff"] = json!({"round_id": "r-unknown", "merged": [],
                    "remaining": ["work"], "open_pr": null, "traps": []});
                fs::write(item_path(lane), record.to_string()).unwrap();
            },
            "handoff-unwritten",
            "round",
        ),
        (
            "stopper refused",
            |lane| {
                fs::create_dir(item_path(lane).with_extension("predecessor-stop.unit")).unwrap();
            },
            "recovery-unstarted",
            "model-predecessor-unstarted",
        ),
    ];
    for (case, plant, cause, words) in cases {
        let world = TurnWorld::new();
        let file = world.root.join("lane-host-pid");
        let lane = hosted_lane(&world, &file);
        let init = isolated()
            .args(["--state-dir", &lane.join("tmp").display().to_string()])
            .args(["state", "init", "--item", ITEM])
            .current_dir(&lane)
            .output()
            .unwrap();
        assert!(init.status.success(), "{case}: init: {}", stderr(&init));
        plant(&lane);
        let payload = switched(SESSION, Some("claude-sonnet-4-5"));
        let mut group = turn_in_group(&world, &lane, &file, &payload, false);
        let member = group_member(&world);
        let out = group_answer(&world, &mut group);
        assert_eq!(
            handed(&out),
            format!("lane-mail-check: model-unavailable={cause}"),
            "{case}: {}",
            out.stderr
        );
        assert!(out.stdout.contains(words), "{case}: {}", out.stdout);
        assert!(live(member), "{case}: the group was stopped");
        assert!(!stop_log(&lane).exists(), "{case}: a stop job started");
    }
}
