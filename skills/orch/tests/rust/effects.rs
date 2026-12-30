//! Live-effect process tests of the `orch-runtime` executable: each creates
//! its own private tmux server, drives the binary against a stub harness
//! that never launches a real model, and reaps what it started.
//!
//! The stub harnesses are the scripts beside this file, `fixtures/<stub>/
//! claude`: each is named for the harness it stands in for and run by bash
//! directly, so the kernel records the harness's process name for the pane's
//! foreground process, which the judge requires before it reads the pane
//! idle. They are selected through the `AGENT_RUNTIME_HARNESS_BINARIES`
//! product setting for a custom install path. The tmux server each test
//! makes lives on its own socket under a `TempDir`, reads no configuration
//! file and runs a named pane shell; the test ends it with
//! `tmux -S <sock> kill-server` on that socket alone and never signals by
//! name.
#![allow(
    clippy::disallowed_methods,
    reason = "the process tests hold owned children and a private tmux server and wait on real time for them"
)]

#[path = "support.rs"]
mod support;

#[path = "effects_tests/close_merge_proof.rs"]
mod close_merge_proof;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use orch_runtime::schedule::Duty;
use serde_json::{Value, json};
use support::*;

/// A close carrying the tracker's terminal verdict, the ground that ends a
/// lane whose harness still runs.
fn terminal_close(item: &str) -> Value {
    json!({
        "op": "close-owned-resources",
        "item": item,
        "terminal": {"verdict": "completed", "source": "test"},
    })
}

#[test]
fn a_launch_confirmed_records_the_running_lane_with_its_pane_identity() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let out = runner.op_fleet(&launch_request("KEN-1", runner.state_dir()));
    let report = effect_report(&out);
    assert_eq!(report["op"], "record-outcome");
    assert_eq!(report["intent"]["outcome"], "confirmed");
    assert_eq!(report["lane"]["status"], "running");
    let launch = &report["lane"]["launch"];
    assert!(launch["pane"].as_str().unwrap().starts_with('%'));
    assert_eq!(launch["server"], server.pid);
    // The identity is the harness the pane's wrapper runs, the stub itself,
    // which the kernel names for the harness.
    let pid = launch["pid"].as_u64().expect("the pane process pid") as u32;
    assert_eq!(launch["pane"].as_str().unwrap(), {
        let pane = launch["pane"].as_str().unwrap();
        assert_eq!(server.harness_pid(pane), pid);
        pane
    });
    assert_eq!(
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .unwrap()
            .trim(),
        "claude"
    );
    assert!(launch["start"].as_str().is_some());
    // The lane's `window` is `session:title`, the title the item; the pane
    // id stays in `launch.pane`.
    assert_eq!(report["lane"]["window"], "fleet:KEN-1");
    // The window the launch opened stands on the server, and the intent
    // recorded it before the wait.
    assert!(
        server
            .panes()
            .iter()
            .any(|p| p == launch["pane"].as_str().unwrap())
    );
    let intent = &report["intent"];
    assert_eq!(intent["phase"]["phase"], "window-opened");
    assert_eq!(intent["phase"]["pane"], launch["pane"]);
    assert_eq!(
        intent["phase"]["socket"],
        server.socket.display().to_string()
    );
}

#[test]
fn a_launch_whose_harness_exits_at_once_records_failed() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-fail");
    runner.init_fleet();
    let out = runner.op_fleet(&launch_request("KEN-2", runner.state_dir()));
    let report = effect_report(&out);
    assert_eq!(report["intent"]["outcome"], "failed");
    assert_eq!(report["lane"]["status"], "stopped");
}

#[test]
fn a_launch_that_never_draws_its_composer_records_unconfirmed() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-unconfirmed");
    runner.verify = Some(1); // a short injected bound: the stub never settles
    runner.init_fleet();
    let out = runner.op_fleet(&launch_request("KEN-3", runner.state_dir()));
    let report = effect_report(&out);
    assert_eq!(report["intent"]["outcome"], "unconfirmed");
    assert!(report["intent"]["completed_at"].is_null(), "an open intent");
    assert_eq!(
        runner.fleet()["lanes"][0]["status"],
        "preparing",
        "the lane is left preparing"
    );
    // The pane the effect opened is persisted on the lane's `launch` and in
    // the intent's phase, so a reconcile can re-observe it.
    let launch = runner.fleet()["lanes"][0]["launch"].clone();
    assert!(
        launch["pane"].as_str().unwrap().starts_with('%'),
        "the pane is persisted for reconcile"
    );
    assert_eq!(launch["server"], server.pid);
    assert_eq!(report["intent"]["phase"]["pane"], launch["pane"]);
    // The pane registered itself before it exec'd the stub: its receipt names
    // this intent, the pane and the pid the stub runs under, and stands while
    // the intent is open.
    let pane = launch["pane"].as_str().unwrap();
    let intent_id = report["intent"]["id"].as_str().unwrap();
    let receipt = read_receipt(&runner, intent_id);
    assert_eq!(receipt["intent"], intent_id);
    assert_eq!(receipt["pane"], pane);
    assert_eq!(receipt["pid"], server.pane_pid(pane));
    assert!(receipt["written_at"].as_str().is_some());
    // A reconcile reads that pane; the stub still never draws, so the launch
    // stays unconfirmed and the intent stays open, with the reading kept.
    let again = runner.reconcile_one();
    assert_eq!(again["intent"]["outcome"], "unconfirmed");
    assert_eq!(again["intent"]["observation"]["state"]["state"], "unjudged");
}

#[test]
fn a_pi_launch_held_by_the_radius_startup_screen_names_the_blocker_on_reconcile() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let pi = dir.path().join("pi");
    write_executable(
        &pi,
        r#"#!/bin/bash
printf '%s\n' '                              ⡀                  Radius extends your Pi
                               ⠄
  ⠠                                Curated frontier and open models, language, image              ⡀
                        ⠈ ⠠         and decision models, from hand-picked providers
⠐                     ⠄
                ⠈                                   enter to sign up
                                                                                                                     ⠠
        ⠈                                           escape to return               ⠁                            ⢀
                                                ⠄             ⠐                             ⠁'
while IFS= read -r _line; do :; done
"#,
    );
    runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!("pi={}", pi.display()),
    ));
    let item = "KEN-6501";
    let since = now_ms();
    let pane = server.open_window(item, runner.state_dir(), &format!("exec {}", pi.display()));
    await_drawn(&server, &pane, "escape to return");
    let mut lane = lane(item, "preparing", &runner, Value::Null);
    lane["harness"] = json!("pi");
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane]);
    fleet["intents"] = json!([lane_intent(
        "launch-session",
        item,
        "not-started",
        Some(phase("window-opened", &server, &pane, since, None)),
    )]);
    runner.write_fleet(&fleet);

    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["state"]["cause"], "startup-screen-blocks-brief",
        "{report}"
    );
}

/// A pane whose screen carries the composer marker while a shell holds its
/// terminal never reads idle, so the launch never confirms; a reconcile
/// reads the same. The window spans the stub's exec and the shell's first
/// prompt, so the op's last reading is the shell's.
#[test]
fn a_pane_whose_foreground_is_a_shell_never_reads_idle_whatever_it_draws() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-shell");
    runner.verify = Some(4);
    runner.init_fleet();
    let report = effect_report(&runner.op_fleet(&launch_request("KEN-40", runner.state_dir())));
    assert_eq!(report["intent"]["outcome"], "unconfirmed");
    assert_eq!(runner.fleet()["lanes"][0]["status"], "preparing");
    let pane = report["intent"]["phase"]["pane"]
        .as_str()
        .unwrap()
        .to_owned();
    // The shell draws the marker as its prompt, which a loaded host can
    // land after the window: the screen is read until it does, bounded.
    let deadline = Instant::now() + Duration::from_secs(10);
    let drawn = loop {
        let screen = tmux(&server.socket, &["capture-pane", "-p", "-t", &pane]);
        if String::from_utf8_lossy(&screen.stdout).contains('\u{276f}') {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(drawn, "the screen does carry the composer marker");
    let reading = report["intent"]["observation"]["process"]["reading"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        reading == "shells-only" || reading == "foreground-shell",
        "a shell holds the pane: {reading}"
    );
    let again = runner.reconcile_one();
    assert_eq!(again["intent"]["outcome"], "unconfirmed");
    assert_eq!(runner.fleet()["lanes"][0]["status"], "preparing");
}

#[test]
fn a_launch_never_confirms_when_its_harness_execs_a_shell_before_capture() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-survivor");
    runner.verify = Some(1);
    runner.init_fleet();
    let tools = dir.path().join("tools");
    std::fs::create_dir(&tools).unwrap();
    runner.tools = Some(tools.clone());
    let (request, env) = copilot_survivor(dir.path(), &runner, &tools, "KEN-2132");

    // The harness stays foreground until the test releases it through the
    // terminal. The shell that replaces it draws Copilot's framed composer.
    // The stand-in answers the model-list read before it waits for input.
    write_copilot_survivor(
        &dir.path().join("copilot-bin/copilot"),
        "[ \"$1\" = --headless ] && exit 1\nread -r _ || exit 1\nPS1=$'❯\\n──────────' exec bash --noprofile --norc -i\n",
    );
    let fifo = dir.path().join("capture.fifo");
    mkfifo(&fifo);
    let mark = dir.path().join("capturing");
    let opened = dir.path().join("opened");
    // Only the capture under test waits. Later polls use tmux directly.
    write_executable(
        &dir.path().join("tmux"),
        "#!/bin/bash\nif [ -e \"$TMUX_HOLD_MARK\" ]; then exec \"$TMUX_REAL\" \"$@\"; fi\nexec \"$TMUX_TEST_HOLD\" \"$@\"\n",
    );
    let real = which_tmux();
    let shim = fixtures().join("tmux-hold/tmux");
    let mut env: Vec<(&str, &str)> = env.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
    env.extend([
        ("TMUX_REAL", real.as_str()),
        ("TMUX_TEST_HOLD", shim.to_str().unwrap()),
        ("TMUX_HOLD_FIFO", fifo.to_str().unwrap()),
        ("TMUX_HOLD_MARK", mark.to_str().unwrap()),
        ("TMUX_HOLD_VERB", "capture-pane"),
        ("TMUX_HOLD_OPENED", opened.to_str().unwrap()),
        ("TMUX_HOLD_READY_COMM", "copilot"),
        ("HOLD_BOUND_SECS", "15"),
    ]);
    let mut child = Owned(runner.spawn_op_fleet(&request, &env, dir.path()));
    await_hold(&mut child.0, &mark, "capture-pane");
    let fleet = runner.fleet();
    let intent = &fleet["intents"][0];
    assert!(
        intent["obligations"]["standing"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["kind"] == "process")
    );
    let pane = intent["phase"]["pane"].as_str().unwrap();
    let pid = server.pane_pid(pane);
    server.send_line(pane, "exec");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let screen = tmux(&server.socket, &["capture-pane", "-p", "-t", pane]);
        if String::from_utf8_lossy(&screen.stdout).contains("❯\n──────────") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the shell never drew the composer"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(server.pane_pid(pane), pid);
    release_hold(&fifo, Duration::from_secs(5), || runner.fleet().to_string());

    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "the launch never returned");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        status.success(),
        "the launch operation exited with {status}"
    );
    let fleet = runner.fleet();
    assert_eq!(fleet["intents"][0]["outcome"], "unconfirmed", "{fleet}");
    assert_eq!(fleet["lanes"][0]["status"], "preparing", "{fleet}");
    // The stand-in gave the model-list read no list: the launch says why,
    // and a reconcile that replaces its observation keeps the cause.
    assert!(
        fleet["intents"][0]["observation"]["copilot_model_list_unavailable"].is_string(),
        "{fleet}"
    );
    let again = runner.reconcile_one();
    assert!(
        again["intent"]["observation"]["copilot_model_list_unavailable"].is_string(),
        "{again}"
    );
}

/// A harness that exits before its first draw never confirms, whatever the
/// pane's shell drew while typing the launch line.
#[test]
fn a_launch_whose_harness_dies_before_drawing_never_confirms() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-dying");
    runner.init_fleet();
    for n in 0..12 {
        let item = format!("KEN-2133{n}");
        let report = effect_report(&runner.op_fleet(&launch_request(&item, runner.state_dir())));
        assert_eq!(report["intent"]["outcome"], "failed", "{item}");
        assert_eq!(report["lane"]["status"], "stopped", "{item}");
    }
}

#[test]
fn a_stop_ends_the_recorded_identity_and_closes_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let launched = effect_report(&runner.op_fleet(&launch_request("KEN-4", runner.state_dir())));
    let pid = launched["lane"]["launch"]["pid"].as_u64().unwrap() as u32;
    let pane = launched["lane"]["launch"]["pane"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(live(pid));
    let out = runner.op_fleet(&terminal_close("KEN-4"));
    let report = effect_report(&out);
    assert_eq!(report["intent"]["outcome"], "confirmed");
    assert_eq!(report["lane"]["status"], "done");
    // The recorded process is gone and its window is closed.
    assert!(!live(pid), "the harness process is stopped");
    assert!(!server.panes().contains(&pane), "the window is closed");
}

#[test]
fn a_stop_whose_recorded_start_no_longer_matches_records_unconfirmed() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    // A live process the test owns, recorded under a start that is not its.
    let owned = Owned::sleep();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane(
        "KEN-5",
        "running",
        &runner,
        json!({"pane": "%99", "server": server.pid, "pid": owned.pid(), "start": "ticks:1"}),
    )]);
    runner.write_fleet(&fleet);
    let out = runner.op_fleet(&terminal_close("KEN-5"));
    let report = effect_report(&out);
    assert_eq!(report["intent"]["outcome"], "unconfirmed");
    assert_eq!(
        runner.fleet()["lanes"][0]["status"],
        "running",
        "the lane is left as it stood"
    );
    assert!(live(owned.pid()), "the mismatched process was not killed");
}

/// A close interrupted before its signal leaves an open intent over a live,
/// matching identity. The repeated close reconciles it as a stop still owed
/// and runs that stop.
#[test]
fn a_repeated_close_runs_the_stop_its_reconcile_reads_pending() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let owned = Owned::sleep();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane(
        "KEN-41",
        "running",
        &runner,
        json!({"pane": "%99", "server": server.pid, "pid": owned.pid(), "start": owned.start()}),
    )]);
    fleet["intents"] = json!([lane_intent(
        "close-resources",
        "KEN-41",
        "not-started",
        None
    )]);
    runner.write_fleet(&fleet);
    let report = effect_report(&runner.op_fleet(&terminal_close("KEN-41")));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["status"], "done");
    assert!(!live(owned.pid()), "the stop ran on the repeat");
    assert_eq!(
        runner.fleet()["intents"].as_array().unwrap().len(),
        1,
        "no second intent"
    );
}

/// The effect's process ends during the launch poll; a reconcile completes
/// the launch from the recorded pane, confirming it with the identity it
/// reads, or failing it once that pane is gone. The lane records the
/// fleet's session, never the name of another session grouped with it.
#[test]
fn reconcile_completes_a_launch_from_its_recorded_pane() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let since = now_ms();
    let pane = server.open_stub(
        "KEN-42",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    let grouped = tmux(
        &server.socket,
        &["new-session", "-d", "-t", "fleet", "-s", "view"],
    );
    assert!(grouped.status.success(), "{}", stderr(&grouped));
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane("KEN-42", "preparing", &runner, Value::Null)]);
    fleet["intents"] = json!([lane_intent(
        "launch-session",
        "KEN-42",
        "not-started",
        Some(phase("window-opened", &server, &pane, since, None)),
    )]);
    runner.write_fleet(&fleet);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let lane = runner.fleet()["lanes"][0].clone();
    assert_eq!(lane["status"], "running");
    assert_eq!(lane["launch"]["pane"], pane);
    assert_eq!(lane["launch"]["pid"], server.pane_pid(&pane));
    assert_eq!(lane["window"], "fleet:KEN-42");
    assert_eq!(lane["mail_root"], runner.state_dir().display().to_string());
    let ungrouped = tmux(&server.socket, &["kill-session", "-t", "=view"]);
    assert!(ungrouped.status.success(), "{}", stderr(&ungrouped));
    // The close that follows stops it by that identity and the lane is done,
    // its window closed.
    let closed = effect_report(&runner.op_fleet(&terminal_close("KEN-42")));
    assert_eq!(closed["intent"]["outcome"], "confirmed");
    assert_eq!(closed["lane"]["status"], "done");
    assert_eq!(server.panes().len(), 1);
}

#[test]
fn reconcile_marks_a_transfer_intent_stale_when_the_generation_moved() {
    // A transfer intent still open after a released succession moved the
    // overseer's generation reconciles as intent-stale with the observed
    // generation, never a second controller.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let mut fleet = runner.fleet();
    fleet["controller"] = json!({"runtime": "tmux", "generation": 4, "pane": "%0"});
    fleet["intents"] = json!([transfer_intent(None, None)]);
    runner.write_fleet(&fleet);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["reconciled"], "intent-stale");
    assert_eq!(report["intent"]["observed_generation"], 4);
    assert_eq!(runner.fleet()["controller"]["generation"], 4, "unmoved");
}

#[test]
fn two_launch_processes_mint_distinct_intent_ids() {
    // Through the binary, each `op` process mints its own stamp, so a relaunch
    // after a close gets a new id.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let first = effect_report(&runner.op_fleet(&launch_request("KEN-1", runner.state_dir())));
    assert_eq!(first["intent"]["outcome"], "confirmed");
    let first_id = first["intent"]["id"].as_str().unwrap().to_owned();
    assert!(first_id.starts_with("launch-session:KEN-1:"), "{first_id}");
    effect_report(&runner.op_fleet(&terminal_close("KEN-1")));
    let second = effect_report(&runner.op_fleet(&launch_request("KEN-1", runner.state_dir())));
    let second_id = second["intent"]["id"].as_str().unwrap().to_owned();
    assert_ne!(second_id, first_id, "a distinct id per process");
    assert_eq!(second["intent"]["outcome"], "confirmed");
}

/// A local lane `KEN-1` confirmed on the state directory's account, whose
/// usage reads `used` percent in both windows through the usage fixture,
/// and a controller record naming the fleet's socket: the world a restart
/// leaves once the server goes.
fn relaunch_world(dir: &Path, server: &Server, used: u32, class: &str) -> Runner {
    let mut runner = Runner::new(server, "stub-confirm");
    runner.init_fleet();
    let bin = dir.join("usage-bin");
    let usage = dir.join("usage-fixtures");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&usage).unwrap();
    std::os::unix::fs::symlink(account_fixtures().join("usage-curl/curl"), bin.join("curl"))
        .unwrap();
    std::fs::write(
        usage.join("planted.usage.json"),
        json!({"five_hour": {"utilization": used, "resets_at": "2027-01-01T00:00:00Z"},
            "seven_day": {"utilization": used, "resets_at": "2027-01-01T00:00:00Z"}})
        .to_string(),
    )
    .unwrap();
    runner.tools = Some(bin);
    runner
        .env
        .push(("USAGE_FIXTURE_DIR".to_owned(), usage.display().to_string()));
    let mut request = launch_request("KEN-1", runner.state_dir());
    request["class"] = json!(class);
    let launched = effect_report(&runner.op_fleet(&request));
    assert_eq!(launched["intent"]["outcome"], "confirmed", "{launched}");
    let mut fleet = runner.fleet();
    fleet["controller"] = json!({"server_socket": server.socket.display().to_string()});
    runner.write_fleet(&fleet);
    runner
}

/// `lane relaunch` for `item`, run from a pane of another server than the
/// fleet's, with `extra` environment.
fn relaunch(
    runner: &Runner,
    dir: &Path,
    item: &str,
    extra: &[(&str, &str)],
) -> std::process::Output {
    let decoy = format!("{},0,0", dir.join("decoy.sock").display());
    let mut env = vec![("TMUX", decoy.as_str())];
    env.extend_from_slice(extra);
    runner.run_env(&["lane", "relaunch", "--fleet", item], &env)
}

/// The key of the refusal a run printed, its exit 1.
fn refused_by(out: &std::process::Output) -> String {
    assert_eq!(out.status.code(), Some(1), "{}", stderr(out));
    reply(out)["refusal"]["key"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// The fleet's server killed, as a restart ends it, and awaited gone with
/// the lane harness it held: a relaunch reads that harness's identity, so a
/// harness still exiting would read live.
fn end_server(server: &Server, harness: u32) {
    let killed = tmux(&server.socket, &["kill-server"]);
    assert!(killed.status.success(), "{}", stderr(&killed));
    let deadline = Instant::now() + Duration::from_secs(10);
    while live(server.pid) || live(harness) {
        assert!(Instant::now() < deadline, "the fleet server never ended");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The pid of `item`'s harness, as its record names it.
fn harness_pid(runner: &Runner, item: &str) -> u32 {
    let fleet = runner.fleet();
    let lane = fleet["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["item"] == item)
        .unwrap_or_else(|| panic!("no lane {item}: {fleet}"));
    u32::try_from(lane["launch"]["pid"].as_u64().unwrap()).unwrap()
}

#[test]
fn manual_lane_relaunch_keeps_the_lane_server_through_a_failed_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&dir.path().join("lane"), "fleet");
    let controller = Server::start(&dir.path().join("controller"), "fleet");
    let mut runner = relaunch_world(dir.path(), &server, 5, CLASS);
    let mut fleet = runner.fleet();
    let launch = &fleet["lanes"][0]["launch"];
    let pane = launch["pane"].as_str().unwrap();
    let pid = harness_pid(&runner, "KEN-1");
    let removed = tmux(&server.socket, &["kill-pane", "-t", pane]);
    assert!(removed.status.success(), "{}", stderr(&removed));
    let deadline = Instant::now() + Duration::from_secs(10);
    while live(pid) {
        assert!(Instant::now() < deadline, "the lane's harness never ended");
        std::thread::sleep(Duration::from_millis(20));
    }
    fleet["controller"] = json!({
        "server_socket": controller.socket,
        "server": controller.pid,
        "server_start": controller.start,
    });
    runner.write_fleet(&fleet);
    let controller_panes = controller.panes();

    runner.stub = stub("stub-fail");
    let failed = relaunch(&runner, dir.path(), "KEN-1", &[]);
    assert_eq!(failed.status.code(), Some(3), "{}", stderr(&failed));
    let fleet = runner.fleet();
    let lane = &fleet["lanes"][0];
    let closed = lane["restart_closed"].as_str().unwrap();
    let endpoint = json!({"socket": server.socket, "pid": server.pid, "start": server.start});
    assert_eq!(lane["tmux_reach"], endpoint, "{lane}");

    runner.stub = stub("stub-confirm");
    let relaunched = relaunch(&runner, dir.path(), "KEN-1", &[]);
    assert_eq!(relaunched.status.code(), Some(0), "{}", stderr(&relaunched));
    let final_fleet = runner.fleet();
    let lane = &final_fleet["lanes"][0];
    assert_eq!(lane["status"], "running", "{lane}");
    assert_eq!(lane["tmux_reach"], endpoint, "{lane}");
    assert_eq!(lane["launch"]["server"], server.pid, "{lane}");
    let closes: Vec<_> = final_fleet["intents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|intent| intent["op"] == "close-resources")
        .collect();
    assert_eq!(closes.len(), 1, "{closes:?}");
    assert_eq!(closes[0]["id"], closed);
    assert_eq!(controller.panes(), controller_panes);
}

#[test]
fn manual_lane_restart_requires_the_live_replacement_to_be_authorized() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = relaunch_world(dir.path(), &server, 5, CLASS);
    let old_pid = server.pid;
    end_server(&server, harness_pid(&runner, "KEN-1"));
    drop(server);
    let replacement = Server::start(dir.path(), "fleet");
    assert_ne!(replacement.pid, old_pid);
    let panes = replacement.panes();
    let before = runner.fleet();

    let unrelated = relaunch(&runner, dir.path(), "KEN-1", &[]);
    assert_eq!(refused_by(&unrelated), "server-replaced");
    assert_eq!(runner.fleet(), before);
    assert_eq!(replacement.panes(), panes);

    let mut authorized = before;
    authorized["controller"] = json!({
        "server_socket": replacement.socket,
        "server": replacement.pid,
        "server_start": replacement.start,
    });
    runner.write_fleet(&authorized);
    let launched = relaunch(&runner, dir.path(), "KEN-1", &[]);
    assert_eq!(launched.status.code(), Some(0), "{}", stderr(&launched));
    let lane = &runner.fleet()["lanes"][0];
    assert_eq!(
        lane["tmux_reach"],
        json!({
            "socket": replacement.socket, "pid": replacement.pid, "start": replacement.start,
        })
    );
    assert_eq!(lane["launch"]["server"], replacement.pid);
}

/// After a restart a local lane's record stands with its session and the
/// fleet's server gone, and the caller stands on another server: `lane
/// relaunch` with the item alone closes the lane and launches it again from
/// its record, on its own account and the start brief, on the controller
/// record's socket, where a server is started again.
#[test]
fn lane_relaunch_brings_a_recorded_local_lane_back_from_its_record_alone() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    // The server's socket stands in a directory of its own, which the
    // restart empties away as `/tmp` is emptied at boot.
    let sockets = dir.path().join("sockets");
    std::fs::create_dir(&sockets).unwrap();
    let server = Server::start(&sockets, "fleet");
    let runner = relaunch_world(dir.path(), &server, 5, "light");
    let original = runner.fleet();
    let original_lane = &original["lanes"][0];
    let account = original_lane["account"].as_str().unwrap();
    let context = runner.state_dir().join("tmp/lane-mail/KEN-1/context.json");
    let mut reading = json!({
        "harness": "claude",
        "session_id": original_lane["session_id"],
        "pane_key": format!("{} {}", server.pid, original_lane["launch"]["pane"].as_str().unwrap()),
        "tokens": 42,
        "window": 100,
        "capacity_source": "transcript",
        "extra_reading": {"value": 7},
    });
    std::fs::write(&context, reading.to_string()).unwrap();
    end_server(&server, harness_pid(&runner, "KEN-1"));
    std::fs::remove_dir_all(&sockets).unwrap();
    let out = relaunch(&runner, dir.path(), "KEN-1", &[]);
    let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    assert_eq!(out.status.code(), Some(0), "{line} {}", stderr(&out));
    let words: Vec<&str> = line.split(' ').collect();
    // The lane's session stands recorded under its own account, so the
    // relaunch resumes it.
    assert_eq!(
        words[..3],
        ["resumed", "item=KEN-1", "route=resume"],
        "{line}"
    );
    assert_eq!(
        std::fs::metadata(&sockets).unwrap().permissions().mode() & 0o777,
        0o700,
        "the socket's directory made again, private"
    );
    assert_eq!(words[3], format!("account={account}"), "{line}");
    let identity = tmux(&server.socket, &["display-message", "-p", "#{pid}"]);
    let started: u64 = String::from_utf8_lossy(&identity.stdout)
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("no server answers: {}", stderr(&identity)));
    let fleet = runner.fleet();
    let intents = fleet["intents"].as_array().unwrap();
    let (launch, close) = (&intents[intents.len() - 1], &intents[intents.len() - 2]);
    assert_eq!(close["op"], "close-resources", "{close}");
    assert_eq!(close["outcome"], "confirmed", "{close}");
    assert_eq!(launch["op"], "launch-session", "{launch}");
    assert_eq!(launch["outcome"], "confirmed", "{launch}");
    let lane = &fleet["lanes"][0];
    assert_eq!(lane["status"], "running", "{lane}");
    assert_eq!(lane["class"], "light", "{lane}");
    assert_eq!(lane.get("class_missed"), None, "{lane}");
    assert_eq!(lane["launch"]["server"], started, "{lane}");
    assert_eq!(lane["session_id"], original_lane["session_id"]);
    reading["pane_key"] = json!(format!(
        "{started} {}",
        lane["launch"]["pane"].as_str().unwrap()
    ));
    let kept: Value = serde_json::from_slice(&std::fs::read(context).unwrap()).unwrap();
    assert_eq!(kept, reading);
    let request: Value = serde_json::from_str(
        &std::fs::read_to_string(runner.state_dir().join("restart-relaunch-KEN-1.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        request["brief_file"],
        runner
            .state_dir()
            .join("restart-relaunch-KEN-1.md")
            .display()
            .to_string(),
        "{request}"
    );
}

/// A resumed lane can read its kept context even when the mailbox denies
/// replacing it. Relaunch reports that file error and closes the pane
/// without starting the harness.
#[test]
fn lane_relaunch_reports_a_failed_context_rebind_and_closes_the_pane() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = relaunch_world(dir.path(), &server, 5, CLASS);
    let fleet = runner.fleet();
    let lane = &fleet["lanes"][0];
    let context = runner.state_dir().join("tmp/lane-mail/KEN-1/context.json");
    let mailbox = context.parent().unwrap();
    let reading = json!({
        "harness": "claude",
        "session_id": lane["session_id"],
        "pane_key": format!("{} {}", server.pid, lane["launch"]["pane"].as_str().unwrap()),
        "tokens": 42,
    })
    .to_string();
    fs::write(&context, &reading).unwrap();
    let permissions = fs::metadata(mailbox).unwrap().permissions();
    fs::set_permissions(mailbox, fs::Permissions::from_mode(0o555)).unwrap();
    let probe = mailbox.join("write-probe");
    let denied = match fs::write(&probe, "") {
        Ok(()) => {
            // Privileged test processes can write despite the mode bits.
            fs::set_permissions(mailbox, permissions).unwrap();
            fs::remove_file(probe).unwrap();
            return;
        }
        Err(denied) => denied,
    };
    fs::set_permissions(mailbox, permissions.clone()).unwrap();
    let real_tmux = which_tmux();
    // Let the real close and preparation finish. The tmux client makes the
    // mailbox read-only after creating the window, before the opener can use
    // its pane in the context callback.
    write_executable(
        &runner.tools.as_ref().unwrap().join("tmux"),
        r#"#!/bin/sh
for arg in "$@"; do
    if [ "$arg" = new-window ]; then
        "$TMUX_REAL" "$@" && chmod 0555 "$REBIND_MAILBOX"
        exit $?
    fi
done
exec "$TMUX_REAL" "$@"
"#,
    );
    end_server(&server, harness_pid(&runner, "KEN-1"));
    drop(server);
    let replacement = Server::start(dir.path(), "fleet");
    let mut fleet = runner.fleet();
    fleet["controller"] = json!({
        "server_socket": replacement.socket,
        "server": replacement.pid,
        "server_start": replacement.start,
    });
    runner.write_fleet(&fleet);
    let out = relaunch(
        &runner,
        dir.path(),
        "KEN-1",
        &[
            ("TMUX_REAL", &real_tmux),
            ("REBIND_MAILBOX", mailbox.to_str().unwrap()),
        ],
    );
    fs::set_permissions(mailbox, permissions).unwrap();
    assert_eq!(denied.kind(), std::io::ErrorKind::PermissionDenied);

    let text = stderr(&out);
    assert_eq!(out.status.code(), Some(3), "{text}");
    let fleet = runner.fleet();
    let launch = fleet["intents"].as_array().unwrap().last().unwrap();
    let observed = &launch["observation"];
    assert_eq!(observed["route"], "resume", "{launch}");
    assert_eq!(observed["note"], "before-launch-line-failed", "{launch}");
    assert_eq!(observed["cause"], "io-failed", "{launch}");
    assert_eq!(observed["callback"]["operation"], "create-temp", "{launch}");
    let path = Path::new(observed["callback"]["path"].as_str().unwrap());
    assert_eq!(path.parent(), Some(mailbox));
    let detail = observed["detail"].as_str().unwrap();
    assert!(detail.contains("create-temp"), "{detail}");
    assert!(detail.contains(path.to_str().unwrap()), "{detail}");
    assert!(detail.contains(&denied.to_string()), "{detail}");
    assert!(
        text.contains(&format!(
            "note=before-launch-line-failed cause=io-failed detail={detail}"
        )),
        "{text}"
    );
    let pane = launch["phase"]["pane"].as_str().unwrap();
    assert!(!replacement.panes().iter().any(|id| id == pane), "{launch}");
    assert_eq!(
        discharged_by(launch, "receipt-absent"),
        vec![json!({"kind": "receipt"})]
    );
    assert_eq!(fs::read_to_string(context).unwrap(), reading);
}

/// A relaunched worker is told its last session ended without a handoff,
/// and to settle its last command and restart its waits, exactly where the
/// item's state holds no standing handoff record: one that stands is the
/// start workflow's to continue from, and a state file that cannot be read
/// refuses before anything is closed rather than guess either brief. The
/// sentence is the text the relaunched harness receives as its brief.
#[test]
fn a_relaunch_brief_says_the_session_ended_without_a_handoff_only_where_none_stands() {
    const SENTENCE: &str = "Your last session ended without a handoff";
    // The row, the item state's text where one is planted, and the
    // refusal's key or whether the brief carries the sentence.
    let rows: [(&str, Option<&str>, Result<bool, &str>); 3] = [
        ("no handoff", None, Ok(true)),
        (
            "standing handoff",
            Some(r#"{"handoff": {"reason": "context", "at": 1}}"#),
            Ok(false),
        ),
        ("unreadable state", Some("{"), Err("handoff-unreadable")),
    ];
    for (row, state, expected) in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = relaunch_world(dir.path(), &server, 5, CLASS);
        end_server(&server, harness_pid(&runner, "KEN-1"));
        if let Some(text) = state {
            std::fs::write(item_record(runner.state_dir(), "KEN-1"), text).unwrap();
        }
        let out = relaunch(&runner, dir.path(), "KEN-1", &[]);
        let brief = runner.state_dir().join("restart-relaunch-KEN-1.md");
        match expected {
            Ok(carries) => {
                assert_eq!(out.status.code(), Some(0), "{row}: {}", stderr(&out));
                let text = std::fs::read_to_string(&brief).unwrap();
                assert_eq!(text.contains(SENTENCE), carries, "{row}: {text}");
            }
            Err(key) => {
                assert_eq!(refused_by(&out), key, "{row}");
                assert!(!brief.exists(), "{row}: no brief composed");
                assert_eq!(
                    runner.fleet()["lanes"][0]["status"],
                    "running",
                    "{row}: nothing closed"
                );
            }
        }
    }
}

/// What `lane relaunch` refuses before it closes anything: a lane whose
/// session still runs, idle at its composer, a fleet whose controller
/// record names no server, so the caller's own server is never reached, an
/// item with no lane, a hosted lane, whose server is its host's, a lane
/// whose own account the launch's judge reads walled, a recorded path a
/// live lane holds now, a launch its admission refuses, here on a setting
/// only a launch reads, and a launch whose established tmux server is gone
/// while the controller names another socket. The lane
/// stands running after each, with no close sent.
#[test]
fn lane_relaunch_refuses_by_key_with_nothing_closed() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let sockets = dir.path().join("sockets");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&sockets)
        .unwrap();
    let server = Server::start(&sockets, "fleet");
    let runner = relaunch_world(dir.path(), &server, 99, CLASS);
    let fleet = runner.fleet();
    let harness = harness_pid(&runner, "KEN-1");
    // With no account to judge, nothing but the live session holds this
    // relaunch before its close.
    let mut live_accountless = fleet.clone();
    live_accountless["lanes"][0]
        .as_object_mut()
        .unwrap()
        .remove("account");
    runner.write_fleet(&live_accountless);
    let out = relaunch(&runner, dir.path(), "KEN-1", &[]);
    assert_eq!(refused_by(&out), "lane-live");
    let after = runner.fleet();
    assert_eq!(after["lanes"][0]["status"], "running", "{after}");
    assert!(
        !after["intents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["op"] == "close-resources"),
        "a live lane's relaunch closes nothing: {after}"
    );
    assert!(live(harness), "a live lane's relaunch stops no harness");
    // Every row below reads the lane's session gone, as a restart leaves it.
    end_server(&server, harness);
    let mut hosted = fleet.clone();
    hosted["lanes"][0]["host"] = json!("/opt/provider");
    let mut unrecorded = fleet.clone();
    unrecorded["controller"] = json!({});
    let mut accountless = fleet.clone();
    accountless["lanes"][0]
        .as_object_mut()
        .unwrap()
        .remove("account");
    let holder = Owned::sleep();
    let mut overlapping = accountless.clone();
    overlapping["lanes"][0]["touched"] = json!(["src/a.sh"]);
    overlapping["lanes"].as_array_mut().unwrap().push(json!({
        "item": "KEN-H",
        "tracker": "linear",
        "harness": "copilot",
        "window": "fleet:KEN-H",
        "mail_root": "/w/holder",
        "session_since": "2026-01-29T15:00:00Z",
        "launched_at": "2026-01-29T15:00:00Z",
        "status": "running",
        "launch": {"pane": "%7", "server": 41020, "pid": holder.pid(), "start": holder.start()},
        "touched": ["src/a.sh"],
    }));
    let unadmitted = [("ORCH_LANE_OUTPUT", "bogus")];
    let mut copilot = accountless.clone();
    copilot["lanes"][0]["harness"] = json!("copilot");
    let unread = dir.path().join("copilot-unread");
    write_executable(&unread, "#!/bin/sh\nexit 12\n");
    let binaries = format!("copilot={}", unread.display());
    let capability_unread = [("AGENT_RUNTIME_HARNESS_BINARIES", binaries.as_str())];
    let mut copilot_read_only = copilot.clone();
    copilot_read_only["lanes"][0]["read_only"] = json!(true);
    let legacy = dir.path().join("copilot-legacy");
    write_executable(
        &legacy,
        "#!/bin/sh\n[ \"$1 $2\" = '--no-auto-update --help' ] || exit 12\nprintf '%s\\n' '  --resume <id>'\n",
    );
    let legacy = format!("copilot={}", legacy.display());
    let no_confinement = [("AGENT_RUNTIME_HARNESS_BINARIES", legacy.as_str())];
    let shut = dir.path().join("shut");
    std::fs::create_dir(&shut).unwrap();
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o500)).unwrap();
    let unbindable = shut.join("tmux.sock").display().to_string();
    let mut unserved = accountless.clone();
    unserved["controller"] = json!({"server_socket": unbindable});
    // An earlier row may have preflighted the original socket. Use a
    // distinct absent lane endpoint for this refusal.
    unserved["lanes"][0]["tmux_reach"]["socket"] = json!(dir.path().join("vanished-lane.sock"));
    // The item, the fleet record, the run's extra environment, the key and
    // a field the refusal carries.
    type Row<'a> = (
        &'a str,
        &'a Value,
        &'a [(&'a str, &'a str)],
        &'a str,
        Option<Value>,
    );
    let rows: [Row; 9] = [
        (
            "KEN-1",
            &unrecorded,
            &[],
            "server-socket-unrecorded",
            Some(json!(["field", "server_socket"])),
        ),
        ("KEN-9", &fleet, &[], "lane-missing", None),
        ("KEN-1", &hosted, &[], "lane-hosted", None),
        (
            "KEN-1",
            &fleet,
            &[],
            "account-walled",
            Some(json!(["account", fleet["lanes"][0]["account"]])),
        ),
        (
            "KEN-1",
            &overlapping,
            &[],
            "launch-overlap",
            Some(json!(["holder", "KEN-H"])),
        ),
        (
            "KEN-1",
            &accountless,
            &unadmitted,
            "setting-invalid",
            Some(json!(["key", "ORCH_LANE_OUTPUT"])),
        ),
        (
            "KEN-1",
            &copilot,
            &capability_unread,
            "copilot-capability-unread",
            Some(json!(["cause", "exit-12"])),
        ),
        (
            "KEN-1",
            &copilot_read_only,
            &no_confinement,
            "read-only-unconfined",
            Some(json!(["cause", "token-on-session-bus"])),
        ),
        ("KEN-1", &unserved, &[], "tmux-server-absent", None),
    ];
    for (item, record, extra, key, field) in rows {
        runner.write_fleet(record);
        let out = relaunch(&runner, dir.path(), item, extra);
        assert_eq!(refused_by(&out), key, "{item}");
        if let Some(field) = field {
            let fields = reply(&out)["refusal"]["fields"].clone();
            assert!(
                fields.as_array().is_some_and(|f| f.contains(&field)),
                "{fields}"
            );
        }
        let after = runner.fleet();
        assert_eq!(
            after["lanes"][0]["status"], "running",
            "{key}: nothing closed"
        );
        assert!(
            !after["intents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["op"] == "close-resources"),
            "{key}: no close sent: {after}"
        );
    }
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o700)).unwrap();
}

/// A relaunch whose launch fails after a confirmed close, here on a harness
/// that exits at once, answers `launch-failed` at exit 3 naming the close's
/// intent, and leaves the lane stopped and marked with that close. A rerun
/// whose server cannot start, here on a recorded socket whose directory its
/// server may not bind in, sends no close and answers `launch-failed`
/// naming that same close. The next relaunch, once the server binds and
/// the harness comes up, sends the launch alone and runs the lane, with no
/// second close.
#[test]
fn lane_relaunch_whose_launch_fails_after_the_close_names_the_close() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let sockets = dir.path().join("sockets");
    std::fs::create_dir(&sockets).unwrap();
    let server = Server::start(&sockets, "fleet");
    let mut runner = relaunch_world(dir.path(), &server, 5, CLASS);
    end_server(&server, harness_pid(&runner, "KEN-1"));
    runner.stub = stub("stub-fail");
    let out = relaunch(&runner, dir.path(), "KEN-1", &[]);
    let text = stderr(&out);
    assert_eq!(out.status.code(), Some(3), "{text}");
    let line = text
        .lines()
        .find(|l| l.starts_with("orch-runtime: launch-failed item=KEN-1 "))
        .unwrap_or_else(|| panic!("no launch-failed line: {text}"));
    let fleet = runner.fleet();
    let closes: Vec<&str> = fleet["intents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["op"] == "close-resources" && i["target"] == "KEN-1")
        .filter_map(|i| i["id"].as_str())
        .collect();
    assert_eq!(closes.len(), 1, "{closes:?}");
    assert!(
        line.split(' ').any(|w| w == format!("close={}", closes[0])),
        "{line}"
    );
    let lane = &fleet["lanes"][0];
    assert_eq!(lane["status"], "stopped", "{lane}");
    assert_eq!(lane["restart_closed"], closes[0], "{lane}");
    let close = closes[0].to_owned();
    // The server the failed launch started, if it still stands, ended, so
    // the rerun must start one on the shut directory.
    let standing = tmux(&server.socket, &["display-message", "-p", "#{pid}"]);
    if let Ok(pid) = String::from_utf8_lossy(&standing.stdout)
        .trim()
        .parse::<u32>()
    {
        let killed = tmux(&server.socket, &["kill-server"]);
        assert!(killed.status.success(), "{}", stderr(&killed));
        let deadline = Instant::now() + Duration::from_secs(10);
        while live(pid) {
            assert!(Instant::now() < deadline, "the started server never ended");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    std::fs::set_permissions(&sockets, std::fs::Permissions::from_mode(0o500)).unwrap();
    let unserved = relaunch(&runner, dir.path(), "KEN-1", &[]);
    std::fs::set_permissions(&sockets, std::fs::Permissions::from_mode(0o700)).unwrap();
    let text = stderr(&unserved);
    assert_eq!(unserved.status.code(), Some(3), "{text}");
    let line = text
        .lines()
        .find(|l| l.starts_with("orch-runtime: launch-failed item=KEN-1 "))
        .unwrap_or_else(|| panic!("no launch-failed line: {text}"));
    assert!(
        line.split(' ').any(|w| w == format!("close={close}")),
        "{line}"
    );
    assert!(
        line.split(' ').any(|w| w == "cause=tmux-server-unstarted"),
        "{line}"
    );
    let fleet = runner.fleet();
    let closes = fleet["intents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["op"] == "close-resources" && i["target"] == "KEN-1")
        .count();
    assert_eq!(closes, 1, "the unserved rerun sends no second close");
    let lane = &fleet["lanes"][0];
    assert_eq!(lane["status"], "stopped", "{lane}");
    assert_eq!(lane["restart_closed"], close, "{lane}");
    runner.stub = stub("stub-confirm");
    let again = relaunch(&runner, dir.path(), "KEN-1", &[]);
    let line = String::from_utf8_lossy(&again.stdout).trim().to_owned();
    assert_eq!(again.status.code(), Some(0), "{line} {}", stderr(&again));
    assert!(line.starts_with("resumed item=KEN-1 "), "{line}");
    let fleet = runner.fleet();
    let closes = fleet["intents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["op"] == "close-resources" && i["target"] == "KEN-1")
        .count();
    assert_eq!(closes, 1, "the rerun sends no second close");
    let lane = &fleet["lanes"][0];
    assert_eq!(lane["status"], "running", "{lane}");
    assert_eq!(lane.get("restart_closed"), None, "{lane}");
}

/// A relaunch whose launch is still unconfirmed after a confirmed close
/// leaves the lane preparing over the pane it opened. A reconcile that then
/// settles the launch failed, here on a server a restart ended, leaves no
/// pane on the record that reads as a live session, so the next relaunch
/// sends the launch alone and runs the lane.
#[test]
fn lane_relaunch_whose_unconfirmed_launch_settles_failed_relaunches_on_the_rerun() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = relaunch_world(dir.path(), &server, 5, CLASS);
    end_server(&server, harness_pid(&runner, "KEN-1"));
    runner.stub = stub("stub-unconfirmed");
    runner.verify = Some(1);
    let out = relaunch(&runner, dir.path(), "KEN-1", &[]);
    assert_eq!(out.status.code(), Some(75), "{}", stderr(&out));
    let fleet = runner.fleet();
    let lane = &fleet["lanes"][0];
    assert_eq!(lane["status"], "preparing", "{lane}");
    let pane = lane["launch"]["pane"]
        .as_str()
        .unwrap_or_else(|| panic!("the unconfirmed launch kept no pane: {lane}"))
        .to_owned();
    end_server(&server, server.harness_pid(&pane));
    let settled = runner.reconcile_one();
    assert_eq!(settled["intent"]["outcome"], "failed", "{settled}");
    let lane = &runner.fleet()["lanes"][0];
    assert_eq!(lane["status"], "stopped", "{lane}");
    assert!(lane["restart_closed"].is_string(), "{lane}");
    runner.stub = stub("stub-confirm");
    runner.verify = Some(5);
    let again = relaunch(&runner, dir.path(), "KEN-1", &[]);
    let line = String::from_utf8_lossy(&again.stdout).trim().to_owned();
    assert_eq!(again.status.code(), Some(0), "{line} {}", stderr(&again));
    assert!(line.starts_with("resumed item=KEN-1 "), "{line}");
    let lane = &runner.fleet()["lanes"][0];
    assert_eq!(lane["status"], "running", "{lane}");
}

/// A close that supersedes a restart relaunch's unconfirmed launch settles
/// the launch failed with its harness still live in the pane. Where the
/// close's stop does not end that harness, the lane reads stopped with the
/// pane it stands in, and a relaunch refuses `lane-live` rather than start
/// a second harness beside it.
#[test]
fn a_lane_whose_superseding_close_left_its_harness_live_refuses_a_relaunch() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = relaunch_world(dir.path(), &server, 5, CLASS);
    end_server(&server, harness_pid(&runner, "KEN-1"));
    runner.stub = stub("stub-unconfirmed");
    runner.verify = Some(1);
    let out = relaunch(&runner, dir.path(), "KEN-1", &[]);
    assert_eq!(out.status.code(), Some(75), "{}", stderr(&out));
    let fleet = runner.fleet();
    let pane = fleet["lanes"][0]["launch"]["pane"]
        .as_str()
        .unwrap_or_else(|| panic!("the unconfirmed launch kept no pane: {fleet}"))
        .to_owned();
    let harness = server.harness_pid(&pane);
    let usage_bin = runner.tools.replace(fixtures().join("kill-noop"));
    let closed = effect_report(&runner.op_fleet(&terminal_close("KEN-1")));
    assert_eq!(closed["intent"]["outcome"], "unconfirmed", "{closed}");
    assert_eq!(closed["intent"]["observation"]["timeout_pid"], harness);
    assert!(live(harness), "the stop signalled nothing");
    let fleet = runner.fleet();
    assert_eq!(fleet["lanes"][0]["status"], "stopped", "{fleet}");
    runner.tools = usage_bin;
    let out = relaunch(&runner, dir.path(), "KEN-1", &[]);
    assert_eq!(refused_by(&out), "lane-live");
    assert!(live(harness), "the refused relaunch stopped nothing");
}

/// A launch whose server is gone from a socket the controller record does
/// not name, the caller's own, starts no server there: the fleet stays on
/// its recorded server. A fleet with no controller record names none.
#[test]
fn a_launch_off_the_recorded_socket_starts_no_server() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let killed = tmux(&server.socket, &["kill-server"]);
    assert!(killed.status.success(), "{}", stderr(&killed));
    let deadline = Instant::now() + Duration::from_secs(10);
    while live(server.pid) {
        assert!(Instant::now() < deadline, "the fleet server never ended");
        std::thread::sleep(Duration::from_millis(20));
    }
    let elsewhere = dir.path().join("recorded.sock").display().to_string();
    let rows = [
        ("KEN-10", None),
        ("KEN-12", Some(json!({"server_socket": elsewhere}))),
    ];
    for (item, controller) in rows {
        if let Some(controller) = controller {
            let mut fleet = runner.fleet();
            fleet["controller"] = controller;
            runner.write_fleet(&fleet);
        }
        let report = effect_report(&runner.op_fleet(&launch_request(item, runner.state_dir())));
        assert_eq!(report["intent"]["outcome"], "failed", "{item}: {report}");
        let observation = &report["intent"]["observation"];
        assert_eq!(
            observation["cause"], "tmux-server-absent",
            "{item}: {observation}"
        );
        assert!(
            std::os::unix::net::UnixStream::connect(&server.socket).is_err(),
            "{item}: no server listens on the caller's socket"
        );
        assert!(
            !runner.state_dir().join("tmux-server.runner").exists(),
            "{item}: no server job recorded"
        );
    }
}

/// A started fleet server that exits at once, here on a socket its own
/// directory will not let it bind, refuses as soon as it ended, never at
/// the end of the bound, with the server's own last stderr line as the
/// refusal's cause.
#[test]
fn a_fleet_server_that_exits_at_once_refuses_at_once_with_its_own_line() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let shut = dir.path().join("shut");
    std::fs::create_dir(&shut).unwrap();
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o500)).unwrap();
    let socket = shut.join("tmux.sock");
    let mut fleet = runner.fleet();
    fleet["controller"] = json!({"server_socket": socket.display().to_string()});
    runner.write_fleet(&fleet);
    // Supervise the completion event. An exited server cannot become ready,
    // so this hang guard ends before the deliberately distant verify deadline.
    let mut child = Owned(runner.spawn_op_fleet(
        &launch_request("KEN-13", runner.state_dir()),
        &[
            ("TMUX", &format!("{},0,0", socket.display())),
            ("AGENT_RUNTIME_TMUX_VERIFY_SECS", "600"),
        ],
        dir.path(),
    ));
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        let status = child.0.try_wait().unwrap();
        if status.is_some() || Instant::now() >= deadline {
            break status;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o700)).unwrap();
    let status = status.expect("launch kept waiting for a server that already exited");
    let out = std::process::Output {
        status,
        stdout: std::io::read_to_string(child.0.stdout.take().unwrap())
            .unwrap()
            .into_bytes(),
        stderr: std::io::read_to_string(child.0.stderr.take().unwrap())
            .unwrap()
            .into_bytes(),
    };
    let report = effect_report(&out);
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    let observation = &report["intent"]["observation"];
    assert_eq!(
        observation["cause"], "tmux-server-unstarted",
        "{observation}"
    );
    let said = std::fs::read_to_string(runner.state_dir().join("tmux-server.err")).unwrap();
    assert_eq!(
        observation["detail"].as_str(),
        said.lines().rev().find(|l| !l.trim().is_empty()),
        "{observation}"
    );
}

/// A server that stands without the fleet's session, as a user's tmux
/// service starts one at boot, holding a session of its own or, started
/// with `tmux -D`, none at all: on the socket the controller record names,
/// the launch makes the fleet's session beside any other and opens its
/// window there; on a socket the record does not name it refuses
/// `tmux-session-missing` and makes nothing, a `failed` launch naming the
/// session and socket to repair, never a bare error that wedges the intent
/// at not-started. Either way the server's `exit-empty` stays as its
/// starter set it.
#[test]
fn a_standing_server_without_the_fleet_session_has_it_made_only_on_the_recorded_socket() {
    let rows: [(bool, &[&str]); 4] = [
        (true, &["dot"]),
        (false, &["dot"]),
        (true, &[]),
        (false, &[]),
    ];
    for (recorded, held) in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "dot");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let off = tmux(&server.socket, &["set-option", "-s", "exit-empty", "off"]);
        assert!(off.status.success(), "{}", stderr(&off));
        if held.is_empty() {
            // The server then stands as `tmux -D` starts one: no session,
            // `exit-empty` off.
            let ended = tmux(&server.socket, &["kill-session", "-t", "=dot"]);
            assert!(ended.status.success(), "{}", stderr(&ended));
        }
        if recorded {
            let mut fleet = runner.fleet();
            fleet["controller"] = json!({"server_socket": server.socket.display().to_string()});
            runner.write_fleet(&fleet);
        }
        let report = effect_report(&runner.op_fleet_env(
            &launch_request("KEN-14", runner.state_dir()),
            &[("AGENT_RUNTIME_TMUX_SESSION", "fleet")],
        ));
        let listed = tmux(&server.socket, &["list-sessions", "-F", "#{session_name}"]);
        let mut sessions: Vec<String> = String::from_utf8_lossy(&listed.stdout)
            .lines()
            .map(str::to_owned)
            .collect();
        sessions.sort();
        let row = format!("recorded={recorded} held={held:?}");
        let intent = &report["intent"];
        if recorded {
            assert_eq!(intent["outcome"], "confirmed", "{row}: {report}");
            let mut made: Vec<&str> = held.to_vec();
            made.push("fleet");
            assert_eq!(sessions, made, "{row}: {report}");
            let pane = report["lane"]["launch"]["pane"]
                .as_str()
                .unwrap_or_default();
            let opened_in = tmux(
                &server.socket,
                &["display-message", "-p", "-t", pane, "#{session_name}"],
            );
            assert_eq!(
                String::from_utf8_lossy(&opened_in.stdout).trim(),
                "fleet",
                "{row}: the window opened in the made session: {report}"
            );
        } else {
            assert_eq!(intent["outcome"], "failed", "{row}: {report}");
            assert_eq!(report["lane"]["status"], "stopped", "{row}: {report}");
            let observation = &intent["observation"];
            assert_eq!(
                observation["cause"], "tmux-session-missing",
                "{row}: {observation}"
            );
            assert_eq!(observation["session"], "fleet", "{row}: {observation}");
            assert_eq!(
                observation["socket"],
                server.socket.display().to_string(),
                "{row}: {observation}"
            );
            assert_eq!(sessions, held, "{row}: {report}");
            assert_eq!(
                server.panes().len(),
                held.len(),
                "{row}: no window ever opened"
            );
        }
        let exit_empty = tmux(&server.socket, &["show-options", "-s", "-v", "exit-empty"]);
        assert_eq!(
            String::from_utf8_lossy(&exit_empty.stdout).trim(),
            "off",
            "{row}"
        );
    }
}

#[test]
fn a_launch_whose_harness_exits_during_the_poll_records_failed() {
    // The harness exits while the launch polls its pane; the pane goes, and
    // the launch records `failed`, not an error.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-slow-exit");
    runner.init_fleet();
    let report = effect_report(&runner.op_fleet(&launch_request("KEN-11", runner.state_dir())));
    assert_eq!(report["intent"]["outcome"], "failed");
    assert_eq!(report["lane"]["status"], "stopped");
}

#[test]
fn reconcile_close_on_a_start_mismatch_records_unconfirmed() {
    // A live pid whose recorded start no longer matches is an identity change,
    // not gone, so the close stays unconfirmed, not done.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let owned = Owned::sleep();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane(
        "KEN-20",
        "running",
        &runner,
        json!({"pane": "%99", "server": server.pid, "pid": owned.pid(), "start": "ticks:1"}),
    )]);
    fleet["intents"] = json!([lane_intent(
        "close-resources",
        "KEN-20",
        "unconfirmed",
        None
    )]);
    runner.write_fleet(&fleet);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "unconfirmed");
    assert_eq!(
        runner.fleet()["lanes"][0]["status"],
        "running",
        "the lane is not done"
    );
    assert!(live(owned.pid()), "reconcile starts no effect");
}

#[test]
fn reconcile_close_marks_done_only_when_the_identity_is_confirmed_gone() {
    // A pid no process holds is confirmed gone, so the close completes and the
    // lane reads done. The launch wrote its view before worktree repair
    // retargeted the checkout's tmp link.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let checkout = runner.state_dir().canonicalize().unwrap();
    let backing = checkout.join("scratch-a/lane-mail/KEN-21/seat-views");
    let current = checkout.join("scratch-b/lane-mail/KEN-21/seat-views");
    std::fs::create_dir_all(&backing).unwrap();
    std::fs::create_dir_all(&current).unwrap();
    std::os::unix::fs::symlink("scratch-b", checkout.join("tmp")).unwrap();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane(
        "KEN-21",
        "running",
        &runner,
        json!({"pane": "%99", "server": server.pid, "pid": GONE_PID, "start": "ticks:1"}),
    )]);
    let mut launch = lane_intent("launch-session", "KEN-21", "confirmed", None);
    launch["seat_view"] = json!(backing);
    fleet["intents"] = json!([
        launch,
        lane_intent("close-resources", "KEN-21", "unconfirmed", None)
    ]);
    runner.write_fleet(&fleet);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "confirmed");
    assert_eq!(runner.fleet()["lanes"][0]["status"], "done");
    assert!(!backing.exists(), "close removes the recorded view");
    assert!(current.is_dir(), "the new tmp location is left intact");
}

#[test]
fn watch_reconcile_confirms_only_absent_hosted_sandboxes_through_normal_close() {
    let item = "KEN-H";
    let archive = "kept=/archives/KEN-H.bundle";
    let launch = "2026-01-29T15:19:00Z";
    let absent = json!({"stdout": ""});
    let listed = json!({"stdout": format!("o/r/{item}\tstopped\t-\tsandbox-a\n")});
    let body = "Match the proof for box 1 manually.";
    let gone = Some("closed=absent item=KEN-H");
    let reading = "verify-KEN-H-box-1";
    /// One held full close: the lane's item, the provider listing, a receipt
    /// the close kept, the receipt a confirmed close ends with (`None`: no
    /// close), the lane's status, a later attempt's `session_since`, a
    /// `lane-close` marker a lost answer left (its `launch`), the lane's
    /// `launched_at`, and a standing tracker quota hold.
    struct Row<'a> {
        case: &'a str,
        item: &'a str,
        listing: Value,
        kept: Option<&'a str>,
        expected: Option<&'a str>,
        status: &'a str,
        moved: Option<&'a str>,
        marker: Option<Option<&'a str>>,
        launched_at: Option<&'a str>,
        quota: bool,
    }
    let row = |case, listing: &Value, expected| Row {
        case,
        item,
        listing: listing.clone(),
        kept: None,
        expected,
        status: "running",
        moved: None,
        marker: None,
        launched_at: None,
        quota: false,
    };
    for row in [
        row("absent", &absent, gone),
        Row {
            kept: Some(archive),
            ..row("held then absent", &listed, Some(archive))
        },
        row("listed", &listed, None),
        row(
            "unreadable",
            &json!({"exit": 1, "stderr": "list unavailable"}),
            None,
        ),
        row("cli waits for watch", &absent, None),
        Row {
            status: "stopped",
            ..row("stopped", &absent, gone)
        },
        Row {
            status: "parked",
            ..row("parked", &absent, gone)
        },
        Row {
            moved: Some("2026-01-29T16:00:00Z"),
            ..row("other attempt", &absent, None)
        },
        Row {
            status: "done",
            ..row("done", &absent, None)
        },
        Row {
            marker: Some(Some(launch)),
            launched_at: Some(launch),
            ..row("marker same launch", &absent, gone)
        },
        Row {
            marker: Some(None),
            ..row("marker no launch", &absent, None)
        },
        Row {
            quota: true,
            ..row("quota hold", &absent, None)
        },
        // A trackerless reading lane's close asks Linear nothing, so a
        // Linear quota hold does not hold it.
        Row {
            item: reading,
            quota: true,
            ..row(
                "reading lane quota hold",
                &absent,
                Some("closed=absent item=verify-KEN-H-box-1"),
            )
        },
    ] {
        let Row {
            case,
            item,
            listing,
            kept,
            expected,
            ..
        } = row;
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut world = HostedLaunch::new(&server, dir.path(), json!({}));
        world.plant_detached("exec true", json!({"list": listing}));
        let state_dir = world.runner.state_dir().canonicalize().unwrap();
        let paths =
            orch_runtime::watch::Paths::of(&state_dir.join("workflow-state-oversee.json")).unwrap();
        let replies = state_dir.join("linear.json");
        let comments = state_dir.join("linear-comments.jsonl");
        std::fs::write(
            &replies,
            json!({
                "comments create": {"body": {"success": true}},
                "issues bulk-get": {"body": {"issues": {"nodes": [
                    {"identifier": item, "state": {"type": "started"}}
                ]}}},
                "graphql BoxItem": {"body": {"issue": {
                    "description": "## Done when\n\n- [ ] Match this proof\n",
                    "state": {"name": "In Progress", "type": "started"}
                }}}
            })
            .to_string(),
        )
        .unwrap();
        std::os::unix::fs::symlink(fixtures().join("gh/gh"), world.tools.join("gh")).unwrap();
        std::fs::write(
            world.tools.join("gh.json"),
            json!({"repos/o/r/pulls/7": {"body": {
                "number": 7, "state": "closed", "title": "work",
                "created_at": "2026-01-29T15:15:00Z",
                "merged_at": "2026-01-29T16:20:00Z",
                "merge_commit_sha": "1111111111111111111111111111111111111111",
                "author_association": "NONE",
                "user": null,
                "base": {"ref": "main", "sha": "2222222222222222222222222222222222222222"},
                "head": {"ref": "ken-h", "sha": "3333333333333333333333333333333333333333",
                    "repo": {"full_name": "o/r", "owner": {"login": "o", "type": "User"}}},
                "body": "## Done-when evidence\n1: proof\n"
            }}})
            .to_string(),
        )
        .unwrap();
        world.runner.env.extend([
            (
                "OVERSEE_WATCH_TRACKER".to_owned(),
                fixtures()
                    .join("linear-fixture/linear.sh")
                    .display()
                    .to_string(),
            ),
            (
                "LINEAR_FAKE_REPLIES".to_owned(),
                replies.display().to_string(),
            ),
            (
                "LINEAR_FAKE_LOG".to_owned(),
                state_dir.join("linear.log").display().to_string(),
            ),
            (
                "LINEAR_FAKE_COMMENTS".to_owned(),
                comments.display().to_string(),
            ),
            ("GH_TOKEN".to_owned(), "fixture-token".to_owned()),
        ]);
        git(
            world.runner.state_dir(),
            &["remote", "add", "origin", "https://github.com/o/r.git"],
        );
        let worktree = world.tools.join("worktree");
        write_executable(
            &worktree,
            format!(
                r#"#!/bin/sh
[ "$*" = 'release-branches {item}' ] || exit 2
jq -e '.intents[0].outcome == "unconfirmed"' workflow-state-oversee.json >/dev/null || exit 2
printf '%s\n' release >> close-finish.log
printf '%s\n' 'worktree-branch-deleted: ken-h'
"#
            ),
        );
        world
            .runner
            .env
            .push(("WORKTREE_CLI".to_owned(), worktree.display().to_string()));
        write_executable(
            &world.scripts.join("sync-base"),
            r#"#!/bin/sh
jq -e '.intents[0].outcome == "unconfirmed"' workflow-state-oversee.json >/dev/null || exit 2
printf '%s\n' sync >> close-finish.log
printf '%s\n' main
"#,
        );

        let mut record = lane(item, row.status, &world.runner, Value::Null);
        record["host"] = json!(world.provider());
        record["kind"] = json!("ssh");
        record["repo"] = json!("o/r");
        record["mail_root"] = Value::Null;
        if let Some(launched_at) = row.launched_at {
            record["launched_at"] = json!(launched_at);
        }
        // The close lost its provider answer after discharging the local set.
        let mut intent = lane_intent("close-resources", item, "unconfirmed", None);
        intent["obligations"] = json!({"standing": [], "discharged": [], "signalled": true});
        intent["lane_obligations"] = json!({
            "standing": [],
            "discharged": [{"obligation": {"kind": "validation"}, "by": "validation-stopped"}],
        });
        intent["close"] = json!({"ground": "ended", "source": "merged"});
        intent["close_attempt"] = json!({
            "keys": {"since": intent["lane_since"]},
            "status": row.status,
            "host": record["host"],
            "authorization": {
                "basis": "merge", "recovering": false, "implicit": false,
                "delivery": {"pr": {"pr": 7, "repo": "o/r"}},
            },
            "stop_host": true,
        });
        intent["checklist_pending"] = json!(false);
        intent["cycle"] = json!({
            "cycle": {"pr": 7, "repo": "o/r", "stamps": {"merged": "2026-01-29T16:20:00Z"}},
            "lines": [],
        });
        // A drain at cursor zero retained lines 1, 3 and 5; answered asks
        // occupied 2 and 4. A later mail turn reached line 3 before replay.
        let mail = json!({"count": 5, "first": "n-1", "envelopes": [
            {"id": "n-1", "line": 1, "kind": "notice", "text": "First notice"},
            {"id": "n-3", "line": 3, "kind": "notice", "text": "Later notice"},
            {"id": "a-5", "line": 5, "kind": "ask", "text": "Choose", "options": ["keep", "cut"]}
        ]});
        intent["observation"] = json!({
            "host_close": kept,
            "host_mail_drained": true,
            "mail": mail,
        });
        // A reading lane ticks no boxes, so its close owes no box-gap comment.
        if item != reading {
            intent["box_gap"] = json!({
                "note": "boxes-unticked cause=evidence-history-unread boxes=1 manual-match=1",
                "comment_at_confirmation": "not-attempted",
            });
            intent["box_gap_comment"] = json!({"item": item, "body": body});
        }
        if row.status == "done" {
            intent["close"] = json!({"ground": "done-cleanup", "target": {
                "host": record["host"], "repo": "o/r", "session_since": record["session_since"],
                "launch": null, "read_only": false,
            }});
        }
        if let Some(since) = row.moved {
            record["session_since"] = json!(since);
        }
        let mut fleet = world.runner.fleet();
        fleet["lanes"] = json!([record]);
        fleet["intents"] = json!([intent]);
        world.runner.write_fleet(&fleet);

        let mut baseline = orch_runtime::watch::Baseline {
            rows: vec![orch_runtime::watch::baseline::Row {
                kind: "lane-mail".to_owned(),
                identity: item.to_owned(),
                value: "3 n-1".to_owned(),
            }],
            ..Default::default()
        };
        if row.quota {
            // The tracker duty's hold: the resumed close would read the
            // item's boxes and post its one box-gap comment.
            let reset = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 7200;
            baseline.rows.push(orch_runtime::watch::baseline::Row {
                kind: "tracker-quota".to_owned(),
                identity: "fleet".to_owned(),
                value: json!({
                    "limit": "requests", "status": "future",
                    "reset": agent_runtime::clock::iso_utc(reset), "reset_epoch": reset,
                })
                .to_string(),
            });
        }
        baseline.store(&paths.baseline).unwrap();
        std::fs::write(
            &paths.log,
            format!("EVENT lane-notice {item} n-1\nEVENT lane-notice {item} n-3\n"),
        )
        .unwrap();
        std::os::unix::fs::symlink(binary(), world.scripts.join("orch-runtime")).unwrap();
        let claims = state_dir.join("watch-claims");
        world.runner.env.push((
            "OVERSEE_WATCH_STATE_DIR".to_owned(),
            claims.display().to_string(),
        ));
        let marker = orch_runtime::watch::hosted::close_marker_path(
            &orch_runtime::watch::lanes::fleet_watch_state_dir(
                &claims.join("claims"),
                &paths.state,
            ),
            item,
        );
        if let Some(launch) = row.marker {
            // A watch close whose provider answer never came back.
            std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
            std::fs::write(
                &marker,
                json!({"item": item, "reason": "held", "at": 1, "launch": launch}).to_string(),
            )
            .unwrap();
        }
        if case == "cli waits for watch" {
            let report = world.runner.reconcile_one();
            assert_eq!(
                report["intent"]["observation"]["close_out"], "waits-for-watch",
                "{case}: {report}"
            );
            // A hand retry takes no handoff the watch was given: the
            // terminal check reads the open item, and a plain close asks
            // the provider for its teardown.
            let close = |mode: Option<&str>| {
                let mut request = json!({"op": "close-lane", "item": item});
                if let Some(mode) = mode {
                    request["mode"] = json!(mode);
                }
                reply(&world.runner.op_fleet(&request))
            };
            let answer = close(Some("if-terminal"));
            assert_eq!(answer["refusal"]["key"], "item-open", "{case}: {answer}");
            assert_eq!(world.runner.fleet()["intents"][0]["outcome"], "unconfirmed");
            assert!(
                !world.verbs().iter().any(|verb| verb.starts_with("close ")),
                "{case}: {:?}",
                world.verbs()
            );
            world.plant_detached(
                "exec true",
                json!({
                    "list": absent,
                    "stop --item KEN-H --harness claude": {"stdout": "stopped item=KEN-H processes=0\n"},
                    "status --item KEN-H --harness claude": {"stdout": "exited\n"},
                    "close --item KEN-H": {"stdout": "kept=none\n"},
                }),
            );
            let answer = close(None);
            assert!(
                world
                    .verbs()
                    .iter()
                    .any(|verb| verb.starts_with(&format!("close --item {item}"))),
                "{case}: {answer} {:?}",
                world.verbs()
            );
            continue;
        } else {
            baseline = route_a_watch(&world, &server, &paths, Duty::Reconcile);
            if kept.is_some() {
                let held = world.runner.fleet();
                assert_eq!(held["intents"][0]["outcome"], "unconfirmed", "{held}");
                assert_eq!(held["intents"][0]["observation"]["mail"], mail);
                assert_eq!(held["intents"][0]["observation"]["host_close"], archive);
                assert_eq!(baseline.get("lane-mail", item), Some("3 n-1"));
                assert!(!comments.exists());
                world.plant_detached("exec true", json!({"list": absent}));
                baseline.passes.remove(&Duty::Reconcile);
                baseline.store(&paths.baseline).unwrap();
                baseline = route_a_watch(&world, &server, &paths, Duty::Reconcile);
            }
        }
        if row.marker.is_some() {
            // The next lanes pass reads the lane the resumed close ended and
            // prunes the marker; nothing is asked again.
            baseline.passes.remove(&Duty::NativeObservation);
            baseline.passes.remove(&Duty::Reconcile);
            baseline.store(&paths.baseline).unwrap();
            baseline = route_a_watch(&world, &server, &paths, Duty::NativeObservation);
            assert_eq!(marker.exists(), expected.is_none(), "{case}");
        }

        let fleet = world.runner.fleet();
        // The reconcile itself settles a moved attempt's recorded set and a
        // done lane's cleanup.
        let outcome = if expected.is_some() || row.moved.is_some() || row.status == "done" {
            "confirmed"
        } else {
            "unconfirmed"
        };
        let log = std::fs::read_to_string(&paths.log).unwrap();
        let watch_stderr =
            std::fs::read_to_string(state_dir.join("watch-stderr")).unwrap_or_default();
        assert_eq!(
            fleet["intents"][0]["outcome"], outcome,
            "{case}: {fleet}\nwatch events:\n{log}\nwatch stderr:\n{watch_stderr}"
        );
        let lines = |line: &str| log.lines().filter(|found| *found == line).count();
        let finished = state_dir.join("close-finish.log");
        let verbs = world.verbs();
        assert_eq!(
            verbs.iter().any(|verb| verb == "list"),
            row.moved.is_none(),
            "{case}: {verbs:?}"
        );
        assert!(
            !verbs.iter().any(|verb| verb.starts_with("close ")),
            "{case}: {verbs:?}"
        );
        assert_eq!(
            lines(&format!("EVENT lane-notice {item} n-1")),
            1,
            "{case}: {log}"
        );
        assert_eq!(
            lines(&format!("EVENT lane-notice {item} n-3")),
            1,
            "{case}: {log}"
        );
        if let Some(receipt) = expected {
            assert_eq!(fleet["lanes"][0]["status"], "done", "{case}");
            assert_eq!(
                fleet["intents"][0]["observation"]["host_close"], receipt,
                "{case}"
            );
            assert_eq!(
                lines(&format!("EVENT lane-closed {item}")),
                1,
                "{case}: {log}"
            );
            assert_eq!(lines(receipt), 1, "{case}: {log}");
            assert_eq!(
                lines(&format!("EVENT lane-question {item} a-5")),
                1,
                "{case}: {log}"
            );
            assert_eq!(baseline.get("lane-mail", item), Some("5 n-1"), "{case}");
            if row.quota {
                let tracker =
                    std::fs::read_to_string(state_dir.join("linear.log")).unwrap_or_default();
                assert_eq!(tracker, "", "{case}: a held quota asks Linear nothing");
                assert!(!comments.exists(), "{case}");
            } else {
                let sent = std::fs::read_to_string(&comments).unwrap();
                let posted: Vec<Value> = sent
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect();
                assert_eq!(posted.len(), 1, "{case}: {log}");
                assert_eq!(posted[0]["body"], body, "{case}");
            }
            assert_eq!(
                fleet["intents"][0]["observation"]["branches"]["deleted"],
                json!(["ken-h"])
            );
            assert_eq!(
                std::fs::read_to_string(finished).unwrap(),
                "release\nsync\n"
            );
        } else {
            assert_eq!(fleet["lanes"][0]["status"], row.status, "{case}");
            assert_eq!(
                lines(&format!("EVENT lane-closed {item}")),
                0,
                "{case}: {log}"
            );
            // The watch asked no close it could not answer: only a marker
            // it may not take over stands unconfirmed.
            let said = format!("{log}{watch_stderr}");
            assert!(!said.contains("lane-close-failed"), "{case}: {said}");
            assert_eq!(
                said.contains(&format!("lane-close-unconfirmed item={item} ")),
                row.marker.is_some(),
                "{case}: {said}"
            );
            assert_eq!(
                lines(&format!("EVENT lane-question {item} a-5")),
                0,
                "{case}: {log}"
            );
            assert_eq!(baseline.get("lane-mail", item), Some("3 n-1"), "{case}");
            assert!(!comments.exists(), "{case}");
            assert!(!finished.exists(), "{case}");
            if row.quota {
                let tracker =
                    std::fs::read_to_string(state_dir.join("linear.log")).unwrap_or_default();
                assert_eq!(tracker, "", "{case}: a held quota asks Linear nothing");
            }
        }
    }
}

fn route_a_watch(
    world: &HostedLaunch,
    server: &Server,
    paths: &orch_runtime::watch::Paths,
    duty: Duty,
) -> orch_runtime::watch::Baseline {
    use std::process::Stdio;
    let mut command = isolated();
    world.runner.apply_env(&mut command);
    let mut watch = Owned(
        command
            .current_dir(&paths.dir)
            .arg("--state-dir")
            .arg(&paths.dir)
            .args([
                "watch",
                "run",
                "--credential-selected",
                "--interval",
                "1",
                "--repo",
                "o/r",
                "--file",
            ])
            .arg(&paths.state)
            .arg("--mail-program")
            .arg(lane_mail())
            .arg("--mail-root")
            .arg(&paths.dir)
            .arg("--socket")
            .arg(&server.socket)
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(paths.dir.join("watch-stderr")).unwrap())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    let baseline = loop {
        if let Some(exit) = watch.0.try_wait().unwrap() {
            let detail = std::fs::read_to_string(paths.dir.join("watch-stderr")).unwrap();
            panic!("watch exited {exit}: {detail}");
        }
        let baseline = orch_runtime::watch::Baseline::load(&paths.baseline).unwrap();
        if baseline.passes.contains_key(&duty) {
            break baseline;
        }
        assert!(
            Instant::now() < deadline,
            "watch did not finish its {duty:?} pass"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let stopped = world.runner.run(&["watch", "stop", "--fleet"]);
    assert!(stopped.status.success(), "{}", stderr(&stopped));
    assert!(watch.0.wait().unwrap().success());
    baseline
}

#[test]
fn a_direct_hosted_close_keeps_its_archive_receipt_through_reconcile_holds() {
    let item = "KEN-H";
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::new(&server, dir.path(), json!({}));
    let pane = server.open_idle(item, world.runner.state_dir());
    let archive = "kept=/archives/KEN-H.bundle";
    let mut record = lane(
        item,
        "running",
        &world.runner,
        json!({"pane": pane, "server": server.pid, "server_start": server.start}),
    );
    record["host"] = json!(world.provider());
    record["kind"] = json!("ssh");
    record["repo"] = json!("o/r");
    record["viewer"] = json!(true);
    record["mail_root"] = Value::Null;
    // The direct close-owned-resources got its archive path before its
    // window close was held. It did not bind a named delivery.
    let mut intent = lane_intent("close-resources", item, "unconfirmed", None);
    intent["close"] = json!({"ground": "ended", "source": "review-finished"});
    intent["observation"] = json!({"host_close": archive, "window": "unobservable"});
    intent["obligations"] = json!({
        "standing": [{
            "kind": "pane", "pane": pane, "server": server.pid,
            "server_start": server.start, "role": "harness",
        }],
        "discharged": [], "signalled": true,
    });
    let mut fleet = world.runner.fleet();
    fleet["lanes"] = json!([record]);
    fleet["intents"] = json!([intent]);
    world.runner.write_fleet(&fleet);

    for (case, listing, outcome, reads) in [
        ("pane still live", json!({"stdout": ""}), "unconfirmed", 0),
        (
            "sandbox still listed",
            json!({"stdout": format!("o/r/{item}\tstopped\t-\tsandbox-a\n")}),
            "unconfirmed",
            1,
        ),
        ("listing unreadable", json!({"exit": 1}), "unconfirmed", 2),
        ("sandbox gone", json!({"stdout": ""}), "unconfirmed", 3),
    ] {
        world.plant_detached("exec true", json!({"list": listing}));
        let report = world.runner.reconcile_one();
        assert_eq!(report["intent"]["outcome"], outcome, "{case}: {report}");
        assert_eq!(
            world.runner.fleet()["intents"][0]["observation"]["host_close"],
            archive,
            "{case}: {report}"
        );
        assert_eq!(world.verbs(), vec!["list"; reads], "{case}");
        if reads == 0 {
            let ended = tmux(&server.socket, &["kill-pane", "-t", &pane]);
            assert!(ended.status.success(), "{}", stderr(&ended));
        }
    }
}

#[test]
fn a_close_stops_the_detached_wake_turn_before_the_lane_reads_done() {
    // The lane's `wake` turn runs outside the pane's process tree, so the
    // close stops it by the identity the record names before the lane reads
    // done.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let launched = effect_report(&runner.op_fleet(&launch_request("KEN-30", runner.state_dir())));
    assert_eq!(launched["intent"]["outcome"], "confirmed");
    // A detached turn the test owns, recorded as the lane's `wake`.
    let wake = Owned::sleep();
    let mut fleet = runner.fleet();
    fleet["lanes"][0]["wake"] = json!({"pid": wake.pid(), "start": wake.start()});
    runner.write_fleet(&fleet);
    assert!(live(wake.pid()));
    let closed = effect_report(&runner.op_fleet(&terminal_close("KEN-30")));
    assert_eq!(closed["intent"]["outcome"], "confirmed");
    assert_eq!(closed["lane"]["status"], "done");
    assert!(!live(wake.pid()), "the wake turn was stopped");
}

/// The private server a launch opened on is killed and another started on
/// the same socket. One socket is held by one server, so the recorded pane
/// is gone: the launch fails on reconcile and the close that follows ends
/// the lane.
#[test]
fn a_launch_whose_server_was_replaced_fails_on_reconcile_and_closes() {
    let dir = tempfile::tempdir().unwrap();
    let first = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&first, "stub-unconfirmed");
    runner.verify = Some(1);
    runner.init_fleet();
    let report = effect_report(&runner.op_fleet(&launch_request("KEN-2135", runner.state_dir())));
    assert_eq!(report["intent"]["outcome"], "unconfirmed");
    let killed = tmux(&first.socket, &["kill-server"]);
    assert!(killed.status.success());
    let deadline = Instant::now() + Duration::from_secs(5);
    while live(first.pid) {
        assert!(Instant::now() < deadline, "the first server never ended");
        std::thread::sleep(Duration::from_millis(20));
    }
    let second = Server::start(dir.path(), "fleet");
    assert_eq!(second.socket, first.socket);
    let again = runner.reconcile_one();
    assert_eq!(again["intent"]["outcome"], "failed", "{again}");
    assert_eq!(again["intent"]["observation"]["cause"], "server-replaced");
    assert_eq!(runner.fleet()["lanes"][0]["status"], "stopped");
    let closed = effect_report(&runner.op_fleet(&terminal_close("KEN-2135")));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert_eq!(closed["lane"]["status"], "done");
    assert_eq!(
        second.panes().len(),
        1,
        "nothing opened on the second server"
    );
}

/// A launch whose harness never draws is left unconfirmed, and a close then
/// supersedes it: the launch intent closes `failed` with
/// `superseded-by-close`, the close stops the pane's foreground harness by
/// the identity read then, and the lane is done.
#[test]
fn a_close_supersedes_a_launch_that_never_drew() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-unconfirmed");
    runner.verify = Some(1);
    runner.init_fleet();
    let launched = effect_report(&runner.op_fleet(&launch_request("KEN-2136", runner.state_dir())));
    assert_eq!(launched["intent"]["outcome"], "unconfirmed");
    let launch_id = launched["intent"]["id"].as_str().unwrap().to_owned();
    let pane = launched["intent"]["phase"]["pane"]
        .as_str()
        .unwrap()
        .to_owned();
    let harness_pid = server.harness_pid(&pane);
    assert!(live(harness_pid));
    let closed = effect_report(&runner.op_fleet(&terminal_close("KEN-2136")));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert_eq!(closed["lane"]["status"], "done");
    assert_eq!(closed["intent"]["observation"]["stop"], "pane-foreground");
    assert_eq!(
        closed["intent"]["observation"]["process"]["identity"]["pid"],
        harness_pid
    );
    assert!(!live(harness_pid), "the harness in the pane was stopped");
    assert_eq!(server.panes().len(), 1, "the window is closed");
    let intents = runner.fleet()["intents"].as_array().unwrap().clone();
    assert_eq!(intents.len(), 2);
    let launch = intents.iter().find(|i| i["id"] == launch_id).unwrap();
    assert_eq!(launch["outcome"], "failed");
    assert_eq!(launch["observation"]["cause"], "superseded-by-close");
    assert!(launch["completed_at"].is_string());
}

/// A `stopped` lane recorded under one harness word is relaunched under
/// another and never draws, so the lane keeps its earlier word. The close
/// that supersedes the launch judges the pane's foreground by the harness
/// the launch selected and stops it by identity, never by the lane's
/// earlier word, which would read the harness as foreign and kill the
/// window alone.
#[test]
fn a_superseding_close_stops_the_relaunched_harness_not_the_lane_s_earlier_word() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-unconfirmed");
    runner.verify = Some(1);
    runner.init_fleet();
    let mut fleet = runner.fleet();
    let mut stopped = lane("KEN-2134", "stopped", &runner, Value::Null);
    stopped["harness"] = json!("codex");
    fleet["lanes"] = json!([stopped]);
    runner.write_fleet(&fleet);
    let launched = effect_report(&runner.op_fleet(&launch_request("KEN-2134", runner.state_dir())));
    assert_eq!(launched["intent"]["outcome"], "unconfirmed");
    assert_eq!(
        runner.fleet()["lanes"][0]["harness"],
        "codex",
        "the lane keeps its earlier word until a launch confirms"
    );
    let pane = launched["intent"]["phase"]["pane"]
        .as_str()
        .unwrap()
        .to_owned();
    let harness_pid = server.harness_pid(&pane);
    assert!(live(harness_pid));
    let closed = effect_report(&runner.op_fleet(&terminal_close("KEN-2134")));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert_eq!(closed["lane"]["status"], "done");
    assert_eq!(closed["intent"]["observation"]["stop"], "pane-foreground");
    assert_eq!(
        closed["intent"]["observation"]["process"]["identity"]["pid"],
        harness_pid
    );
    assert!(!live(harness_pid), "the harness in the pane was stopped");
    assert_eq!(server.panes().len(), 1, "the window is closed");
}

/// A contender reconciles an intent whose owner is a live process still
/// before its first window. The owner is held at `new-window` by the
/// tmux-hold shim with its intent persisted at the `opening` phase; the
/// contender's reconcile reads `owner-live` and touches nothing, and the
/// owner, released, opens its window carrying its intent id and confirms.
#[test]
fn a_contender_reconciling_a_live_owners_intent_reports_owner_live() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let real_tmux = which_tmux();
    let holddir = fixtures().join("tmux-hold");
    let fifo = runner.state_dir().join("hold.fifo");
    mkfifo(&fifo);
    let request = launch_request("KEN-1", runner.state_dir());
    let owner = runner.spawn_op_fleet(
        &request,
        &[
            ("TMUX_REAL", &real_tmux),
            ("TMUX_HOLD_FIFO", &fifo.display().to_string()),
        ],
        &holddir,
    );
    // The owner persists its intent at `opening`, then the shim holds it at
    // new-window: no window exists yet, so a reconcile without the owner
    // check would read `nothing-opened` and fail the intent.
    wait_for_phase(&runner, "launch-session:KEN-1", "opening");
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    assert_eq!(report["intent"]["observation"]["note"], "owner-live");
    assert_eq!(runner.fleet()["lanes"][0]["status"], "preparing");
    assert_eq!(
        runner.fleet()["intents"][0]["phase"]["phase"],
        "opening",
        "the contender left the phase untouched"
    );
    // Release the owner: it opens its window carrying its intent id, and
    // confirms; the contender moved none of its record.
    std::fs::write(&fifo, b"go\n").unwrap();
    let out = owner.wait_with_output().expect("owner op");
    assert!(
        reply(&out)["ok"].as_bool().unwrap_or(false),
        "owner refused: {}",
        stderr(&out)
    );
    assert_eq!(runner.fleet()["lanes"][0]["status"], "running");
    assert_eq!(runner.fleet()["intents"][0]["outcome"], "confirmed");
}

/// A reconcile at `opening` with a dead owner never adopts a window the
/// intent neither recorded nor received a receipt for, however present a
/// harness in it is. The window is left standing and the launch fails
/// `nothing-opened`.
#[test]
fn an_unrecorded_unreceipted_window_is_never_adopted_at_the_opening_phase() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let since = now_ms();
    // A window on the server running the harness, opened by something
    // other than this intent: no record names it and no receipt does.
    let pane = server.open_stub(
        "KEN-M",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    let fleet = lane_fleet(
        &runner,
        "launch-session",
        "preparing",
        Value::Null,
        Some(opening_phase(&server, since, None)),
    );
    runner.write_fleet(&fleet);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(report["intent"]["observation"]["note"], "nothing-opened");
    assert_eq!(runner.fleet()["lanes"][0]["status"], "stopped");
    assert!(
        server.panes().iter().any(|p| p == &pane),
        "the window is left alone"
    );
}

/// The runtime dies after its window is created and before `new-window`
/// answered with the pane id, so the pane was never recorded and, its line
/// never typed, never registered. The server's `after-new-window` hook
/// holds the `new-window` client on a `wait-for` channel, so the window
/// exists while the runtime is still inside that one command; the test
/// kills the runtime, its own child, there and releases the hook. The phase
/// records that the launcher was asked, so the window possibly opened is an
/// obligation nothing read discharges: the reconcile holds the launch
/// `unconfirmed` with `window-unread` and the window on its server
/// standing, never adopted, never assumed absent, and the lane as found.
#[test]
fn a_crash_inside_new_window_leaves_a_stray_that_is_never_adopted() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("tmux.conf");
    std::fs::write(
        &config,
        "set-hook -g after-new-window 'wait-for orch-hold'\n",
    )
    .unwrap();
    let server = Server::start_with_config(dir.path(), "fleet", &config);
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let request = launch_request("KEN-1", runner.state_dir());
    let mut owner = runner.spawn_op_fleet(&request, &[], runner.state_dir());
    wait_for_phase(&runner, "launch-session:KEN-1", "opening");
    // The window exists once the server lists two panes; the hook then holds
    // the runtime's `new-window` until the channel is signalled.
    let deadline = Instant::now() + Duration::from_secs(10);
    while server.panes().len() < 2 {
        assert!(Instant::now() < deadline, "the window never opened");
        std::thread::sleep(Duration::from_millis(20));
    }
    owner.kill().expect("kill the held runtime");
    owner.wait().expect("reap the held runtime");
    let released = tmux(&server.socket, &["wait-for", "-S", "orch-hold"]);
    assert!(
        released.status.success(),
        "wait-for -S: {}",
        stderr(&released)
    );
    let panes = server.panes();
    assert_eq!(panes.len(), 2);
    assert!(
        runner.fleet()["intents"][0]["phase"]["pane"].is_null(),
        "the pane was never recorded"
    );
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    let observation = &report["intent"]["observation"];
    assert_eq!(observation["note"], "window-unread");
    assert_eq!(
        remaining(observation, "window")["server"],
        json!(server.pid),
        "the window possibly opened stands as an obligation: {observation}"
    );
    let fleet = runner.fleet();
    assert!(
        fleet["intents"][0]["completed_at"].is_null(),
        "the intent stays open"
    );
    assert_eq!(fleet["lanes"][0]["status"], "preparing");
    assert!(fleet["lanes"][0]["launch"].is_null(), "no pane bound");
    assert_eq!(server.panes(), panes, "the stray stands untouched");
}

/// A server whose `after-new-window` hook fails makes tmux exit non-zero
/// after the launch's window opened and its pane was printed: the launch
/// fails with tmux's refusal, the window closed by its exact id and
/// nothing left standing on the server.
#[test]
fn a_new_window_whose_hook_fails_after_the_window_opened_leaves_no_window() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("tmux.conf");
    std::fs::write(
        &config,
        "set-hook -g after-new-window 'run-shell \"exit 1\"'\n",
    )
    .unwrap();
    let server = Server::start_with_config(dir.path(), "fleet", &config);
    let panes = server.panes();
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let report = effect_report(&runner.op_fleet(&launch_request("KEN-1", runner.state_dir())));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    let observation = &report["intent"]["observation"];
    assert_eq!(observation["note"], "launch-line-unsent");
    assert_eq!(observation["refusal"], "tmux-refused");
    assert_eq!(report["lane"]["status"], "stopped", "{report}");
    #[cfg(target_os = "linux")]
    {
        assert_eq!(observation["confinement"]["state"], "confined", "{report}");
        assert!(report["intent"]["seat_view"].is_string(), "{report}");
        assert!(
            !runner
                .state_dir()
                .join("tmp/lane-mail/KEN-1/seat-views")
                .exists()
        );
    }
    assert_eq!(server.panes(), panes, "the window is closed");
}

/// A close whose recorded pid runs under another start, with no pane
/// recorded. The first reconcile reading is `unconfirmed` with `identity:
/// stale`; a second, independent reading confirms the close, and the live
/// process is never signalled.
#[test]
fn a_close_over_a_reused_pid_confirms_on_the_second_independent_reading() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let owned = Owned::sleep();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane(
        "KEN-R",
        "running",
        &runner,
        json!({"pane": null, "server": null, "pid": owned.pid(), "start": "ticks:1"}),
    )]);
    fleet["intents"] = json!([lane_intent("close-resources", "KEN-R", "not-started", None)]);
    runner.write_fleet(&fleet);
    let first = runner.reconcile_one();
    assert_eq!(first["intent"]["outcome"], "unconfirmed", "{first}");
    assert_eq!(first["intent"]["observation"]["identity"], "stale");
    assert_eq!(first["intent"]["observation"]["readings"], 1);
    assert_eq!(runner.fleet()["lanes"][0]["status"], "running");
    let second = runner.reconcile_one();
    assert_eq!(second["intent"]["outcome"], "confirmed", "{second}");
    assert_eq!(second["intent"]["observation"]["identity"], "stale");
    assert_eq!(second["intent"]["observation"]["readings"], 2);
    assert_eq!(runner.fleet()["lanes"][0]["status"], "done");
    assert!(
        live(owned.pid()),
        "the process under the reused pid was never signalled"
    );
}

/// What one matrix cell plants: the fleet state, and what it holds open so
/// the planted processes and panes outlive the reconcile.
struct Planted {
    fleet: Value,
    owned: Vec<Owned>,
}

/// One cell of the reconcile matrix: the intent's operation and recorded
/// phase, whether a recorded identity is present, the observed state the
/// row plants, and the outcome the reconcile must record.
struct Cell {
    op: &'static str,
    phase: &'static str,
    identity: &'static str,
    observed: &'static str,
    expect: &'static str,
    plant: fn(&Runner, &Server) -> Planted,
    check: fn(&Runner, &Server, &Value),
}

const ORIGINAL_PENDING: &str =
    r#"{"launch_line": "cd /r && claude --model older", "harness": "claude"}"#;

fn original_pending() -> Value {
    serde_json::from_str(ORIGINAL_PENDING).unwrap()
}

/// The fleet with one lane and one launch or close intent.
fn lane_fleet(
    runner: &Runner,
    op: &str,
    status: &str,
    launch: Value,
    phase: Option<Value>,
) -> Value {
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane("KEN-M", status, runner, launch)]);
    fleet["intents"] = json!([lane_intent(op, "KEN-M", "not-started", phase)]);
    fleet
}

/// The fleet with the overseer record naming `predecessor`, the successor
/// pending, and one transfer intent at `phase` holding the original pending.
fn transfer_fleet(
    runner: &Runner,
    server: &Server,
    predecessor: (u32, &str),
    phase: Option<Value>,
) -> Value {
    let mut fleet = runner.fleet();
    fleet["controller"] = overseer_record(predecessor.0, predecessor.1, server, runner.state_dir());
    fleet["controller"]["pending"] = pending(runner.state_dir());
    fleet["intents"] = json!([transfer_intent(phase, Some(original_pending()))]);
    fleet
}

fn no_check(_: &Runner, _: &Server, _: &Value) {}

/// An unanswering socket whose recorded server process still runs: a
/// process the test owns stands for the server, the one unobservable case.
fn unanswering_server(runner: &Runner, process: &Owned) -> Server {
    Server {
        socket: runner.state_dir().join("dead.sock"),
        session: "fleet".to_owned(),
        pid: process.pid(),
        start: 1,
        process_start: process.start(),
        guard: None,
    }
}

/// An unanswering socket whose recorded server process is gone: the server
/// and every pane it held are gone.
fn gone_server(runner: &Runner) -> Server {
    Server {
        socket: runner.state_dir().join("dead.sock"),
        session: "fleet".to_owned(),
        pid: GONE_PID as u32,
        start: 1,
        process_start: "ticks:1".to_owned(),
        guard: None,
    }
}

/// A `delivered` phase bound to `file`, the runner's own session file.
fn delivered(server: &Server, pane: &str, since_ms: u64, file: &Path) -> Value {
    let brief = server.socket.parent().unwrap().join("handoff.md");
    std::fs::write(&brief, "HANDOFF\n").unwrap();
    let mut phase = phase("delivered", server, pane, since_ms, Some(&brief));
    phase["turns_before"] = json!(0);
    phase["session"] = json!({
        "session_id": file.file_stem().unwrap().to_str().unwrap(),
        "file": file.display().to_string(),
    });
    phase
}

/// The reconcile matrix over (operation, recorded phase, recorded identity,
/// observed state), one cell per row, each yielding its outcome and none
/// left without one. `retired` is read from the predecessor's identity, an
/// unobservable pane is `unconfirmed`, a failed transfer keeps the original
/// pending, and a confirmed launch binds a session read since its own
/// window opened.
#[test]
fn the_reconcile_matrix_is_total() {
    reconcile_cells(vec![
        Cell {
            op: "launch",
            phase: "none",
            identity: "-",
            observed: "nothing opened",
            expect: "failed",
            plant: |runner, _| Planted {
                fleet: lane_fleet(runner, "launch-session", "preparing", Value::Null, None),
                owned: vec![],
            },
            check: |runner, _, _| assert_eq!(runner.fleet()["lanes"][0]["status"], "stopped"),
        },
        Cell {
            op: "launch",
            phase: "window-opened",
            identity: "-",
            observed: "pane gone",
            expect: "failed",
            plant: |runner, server| Planted {
                fleet: lane_fleet(
                    runner,
                    "launch-session",
                    "preparing",
                    Value::Null,
                    Some(phase("window-opened", server, "%77", now_ms(), None)),
                ),
                owned: vec![],
            },
            check: |runner, _, _| assert_eq!(runner.fleet()["lanes"][0]["status"], "stopped"),
        },
        Cell {
            op: "launch",
            phase: "window-opened",
            identity: "-",
            observed: "server unanswering, its process live",
            expect: "unconfirmed",
            plant: |runner, _| {
                let process = Owned::sleep();
                let fleet = lane_fleet(
                    runner,
                    "launch-session",
                    "preparing",
                    Value::Null,
                    Some(phase(
                        "window-opened",
                        &unanswering_server(runner, &process),
                        "%1",
                        now_ms(),
                        None,
                    )),
                );
                Planted {
                    fleet,
                    owned: vec![process],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["observed"], "unobservable");
                assert_eq!(runner.fleet()["lanes"][0]["status"], "preparing");
            },
        },
        Cell {
            op: "launch",
            phase: "window-opened",
            identity: "-",
            observed: "server gone",
            expect: "failed",
            plant: |runner, _| Planted {
                fleet: lane_fleet(
                    runner,
                    "launch-session",
                    "preparing",
                    Value::Null,
                    Some(phase(
                        "window-opened",
                        &gone_server(runner),
                        "%1",
                        now_ms(),
                        None,
                    )),
                ),
                owned: vec![],
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["cause"], "server-gone");
                assert_eq!(runner.fleet()["lanes"][0]["status"], "stopped");
            },
        },
        Cell {
            op: "launch",
            phase: "window-opened",
            identity: "-",
            observed: "pane present, harness word unknown",
            expect: "unconfirmed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "KEN-M",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                let mut fleet = lane_fleet(
                    runner,
                    "launch-session",
                    "preparing",
                    Value::Null,
                    Some(phase("window-opened", server, &pane, since, None)),
                );
                fleet["lanes"][0]["harness"] = json!("nosuch");
                fleet["intents"][0]["selection"] =
                    json!({"harness": "nosuch", "class": CLASS, "class_reason": CLASS_REASON});
                Planted {
                    fleet,
                    owned: vec![],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["cause"], "harness-unknown");
                assert_eq!(report["intent"]["observation"]["observed"], "present");
                assert_eq!(runner.fleet()["lanes"][0]["status"], "preparing");
            },
        },
        Cell {
            op: "launch",
            phase: "window-opened",
            identity: "-",
            observed: "shell foreground",
            expect: "unconfirmed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "KEN-M",
                    "stub-shell",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                Planted {
                    fleet: lane_fleet(
                        runner,
                        "launch-session",
                        "preparing",
                        Value::Null,
                        Some(phase("window-opened", server, &pane, since, None)),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, _, _| assert_eq!(runner.fleet()["lanes"][0]["status"], "preparing"),
        },
        Cell {
            op: "launch",
            phase: "window-opened",
            identity: "-",
            observed: "harness undrawn",
            expect: "unconfirmed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "KEN-M",
                    "stub-unconfirmed",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_harness(&pane);
                Planted {
                    fleet: lane_fleet(
                        runner,
                        "launch-session",
                        "preparing",
                        Value::Null,
                        Some(phase("window-opened", server, &pane, since, None)),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, _, report| {
                assert_eq!(
                    report["intent"]["observation"]["state"]["state"],
                    "unjudged"
                );
                assert_eq!(runner.fleet()["lanes"][0]["status"], "preparing");
            },
        },
        Cell {
            op: "launch",
            phase: "window-opened",
            identity: "-",
            observed: "harness idle",
            expect: "confirmed",
            plant: |runner, server| {
                // A lead session an earlier run left for the cwd, written
                // before the window opened; the floor excludes it.
                let dir = project_dir(runner.state_dir(), runner.state_dir());
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(
                    dir.join("older.jsonl"),
                    format!("{}\n", neighbour_row("user", runner.state_dir())),
                )
                .unwrap();
                std::thread::sleep(Duration::from_millis(20));
                let since = now_ms();
                let pane = server.open_stub(
                    "KEN-M",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                // The stub's first turn, as a lane's brief is: the row that
                // names the session's cwd.
                let own = dir.join(format!("stub-{}.jsonl", server.pane_pid(&pane)));
                let typed = tmux(
                    &server.socket,
                    &["send-keys", "-t", &pane, "BRIEF", "Enter"],
                );
                assert!(typed.status.success());
                let deadline = Instant::now() + Duration::from_secs(5);
                while file_turns(&own).is_empty() {
                    assert!(Instant::now() < deadline, "the stub recorded no turn");
                    std::thread::sleep(Duration::from_millis(50));
                }
                Planted {
                    fleet: lane_fleet(
                        runner,
                        "launch-session",
                        "preparing",
                        Value::Null,
                        Some(phase("window-opened", server, &pane, since, None)),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, server, _| {
                let lane = runner.fleet()["lanes"][0].clone();
                assert_eq!(lane["status"], "running");
                let pane = lane["launch"]["pane"].as_str().unwrap().to_owned();
                let pid = server.pane_pid(&pane);
                assert_eq!(lane["launch"]["pid"], pid);
                // The session bound is the stub's own, written since the
                // window opened, never the older lead in the same directory.
                assert_eq!(lane["session_id"], format!("stub-{pid}"));
            },
        },
        Cell {
            op: "close",
            phase: "-",
            identity: "none",
            observed: "pane gone",
            expect: "confirmed",
            plant: |runner, server| Planted {
                fleet: lane_fleet(
                    runner,
                    "close-resources",
                    "running",
                    json!({"pane": "%77", "server": server.pid, "pid": null, "start": null}),
                    None,
                ),
                owned: vec![],
            },
            check: |runner, _, _| assert_eq!(runner.fleet()["lanes"][0]["status"], "done"),
        },
        Cell {
            op: "close",
            phase: "-",
            identity: "none",
            observed: "pane present",
            expect: "unconfirmed",
            plant: |runner, server| {
                let pane = server.open_stub(
                    "KEN-M",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                Planted {
                    fleet: lane_fleet(
                        runner,
                        "close-resources",
                        "running",
                        json!({"pane": pane, "server": server.pid, "pid": null, "start": null}),
                        None,
                    ),
                    owned: vec![],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["pane"], "present");
                assert_eq!(runner.fleet()["lanes"][0]["status"], "running");
            },
        },
        Cell {
            op: "close",
            phase: "-",
            identity: "none",
            observed: "pane unreadable, hosted mailbox failure already held",
            expect: "unconfirmed",
            plant: |runner, _| {
                let server = Owned::sleep();
                let mut fleet = lane_fleet(
                    runner,
                    "close-resources",
                    "running",
                    json!({"pane": "%1", "server": server.pid(), "pid": null, "start": null}),
                    None,
                );
                fleet["lanes"][0]["host"] = json!("fixture");
                fleet["lanes"][0]["viewer"] = json!(true);
                fleet["intents"][0]["outcome"] = json!("unconfirmed");
                fleet["intents"][0]["close"] = json!({"ground": "exited"});
                fleet["intents"][0]["observation"] =
                    json!({"mail": "unread", "cause": "mail-read-failed fixture"});
                Planted {
                    fleet,
                    owned: vec![server],
                }
            },
            check: |_, _, report| {
                let observation = &report["intent"]["observation"];
                assert_eq!(observation["observed"], "unobservable", "{report}");
                assert_eq!(
                    observation["reconcile_cause"], "server-unreachable",
                    "{report}"
                );
                assert_eq!(observation["mail"], "unread", "{report}");
                assert_eq!(observation["cause"], "mail-read-failed fixture", "{report}");
            },
        },
        Cell {
            op: "close",
            phase: "-",
            identity: "none",
            observed: "pane unrecorded",
            expect: "unconfirmed",
            plant: |runner, _| Planted {
                fleet: lane_fleet(runner, "close-resources", "running", Value::Null, None),
                owned: vec![],
            },
            check: no_check,
        },
        Cell {
            op: "close",
            phase: "-",
            identity: "pid+start",
            observed: "gone",
            expect: "confirmed",
            plant: |runner, server| Planted {
                fleet: lane_fleet(
                    runner,
                    "close-resources",
                    "running",
                    json!({"pane": "%77", "server": server.pid, "pid": GONE_PID, "start": "ticks:1"}),
                    None,
                ),
                owned: vec![],
            },
            check: |runner, _, _| assert_eq!(runner.fleet()["lanes"][0]["status"], "done"),
        },
        Cell {
            op: "close",
            phase: "-",
            identity: "pid+start",
            observed: "live, same start",
            expect: "unconfirmed",
            plant: |runner, server| {
                let owned = Owned::sleep();
                let fleet = lane_fleet(
                    runner,
                    "close-resources",
                    "running",
                    json!({"pane": "%77", "server": server.pid, "pid": owned.pid(), "start": owned.start()}),
                    None,
                );
                Planted {
                    fleet,
                    owned: vec![owned],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["stop"], "pending");
                assert_eq!(runner.fleet()["lanes"][0]["status"], "running");
            },
        },
        Cell {
            op: "close",
            phase: "-",
            identity: "pid+start",
            observed: "live, other start",
            expect: "unconfirmed",
            plant: |runner, server| {
                let owned = Owned::sleep();
                let fleet = lane_fleet(
                    runner,
                    "close-resources",
                    "running",
                    json!({"pane": "%77", "server": server.pid, "pid": owned.pid(), "start": "ticks:1"}),
                    None,
                );
                Planted {
                    fleet,
                    owned: vec![owned],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["identity"], "stale");
                assert_eq!(report["intent"]["observation"]["readings"], 1);
                assert_eq!(runner.fleet()["lanes"][0]["status"], "running");
            },
        },
        Cell {
            op: "transfer",
            phase: "none",
            identity: "predecessor",
            observed: "predecessor live",
            expect: "failed",
            plant: |runner, server| {
                let owned = Owned::sleep();
                let fleet = transfer_fleet(runner, server, (owned.pid(), &owned.start()), None);
                Planted {
                    fleet,
                    owned: vec![owned],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["retired"], false);
                assert_eq!(
                    runner.fleet()["controller"]["pending"],
                    original_pending(),
                    "the original pending is put back"
                );
                assert_eq!(runner.fleet()["controller"]["generation"], 3);
            },
        },
        Cell {
            op: "transfer",
            phase: "none",
            identity: "predecessor",
            observed: "predecessor gone",
            expect: "failed",
            plant: |runner, server| Planted {
                fleet: transfer_fleet(runner, server, (GONE_PID as u32, "ticks:1"), None),
                owned: vec![],
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["retired"], true);
                assert_eq!(runner.fleet()["controller"]["generation"], 3);
            },
        },
        Cell {
            op: "transfer",
            phase: "window-opened",
            identity: "predecessor",
            observed: "predecessor live, runner present",
            expect: "failed",
            plant: |runner, server| {
                let owned = Owned::sleep();
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                let fleet = transfer_fleet(
                    runner,
                    server,
                    (owned.pid(), &owned.start()),
                    Some(phase("window-opened", server, &pane, since, None)),
                );
                Planted {
                    fleet,
                    owned: vec![owned],
                }
            },
            check: |runner, server, report| {
                assert_eq!(report["intent"]["observation"]["retired"], false);
                assert_eq!(
                    server.panes().len(),
                    1,
                    "the runner was stopped and its window closed"
                );
                assert_eq!(runner.fleet()["controller"]["pending"], original_pending());
            },
        },
        Cell {
            op: "transfer",
            phase: "window-opened",
            identity: "predecessor gone",
            observed: "runner idle, no brief",
            expect: "confirmed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (GONE_PID as u32, "ticks:1"),
                        Some(phase("window-opened", server, &pane, since, None)),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, server, report| {
                assert_eq!(report["intent"]["observation"]["retired"], true);
                let overseer = runner.fleet()["controller"].clone();
                assert_eq!(overseer["generation"], 4);
                let pane = overseer["pane"].as_str().unwrap().to_owned();
                assert_eq!(overseer["harness_pid"], server.pane_pid(&pane));
            },
        },
        Cell {
            op: "transfer",
            phase: "window-opened",
            identity: "predecessor gone",
            observed: "runner gone",
            expect: "failed",
            plant: |runner, server| Planted {
                fleet: transfer_fleet(
                    runner,
                    server,
                    (GONE_PID as u32, "ticks:1"),
                    Some(phase("window-opened", server, "%77", now_ms(), None)),
                ),
                owned: vec![],
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["retired"], true);
                assert_eq!(runner.fleet()["controller"]["generation"], 3);
            },
        },
        Cell {
            op: "transfer",
            phase: "window-opened",
            identity: "predecessor gone",
            observed: "server unanswering, its process live",
            expect: "unconfirmed",
            plant: |runner, server| {
                let process = Owned::sleep();
                let fleet = transfer_fleet(
                    runner,
                    server,
                    (GONE_PID as u32, "ticks:1"),
                    Some(phase(
                        "window-opened",
                        &unanswering_server(runner, &process),
                        "%1",
                        now_ms(),
                        None,
                    )),
                );
                Planted {
                    fleet,
                    owned: vec![process],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["note"], "pane-unobservable");
                let overseer = runner.fleet()["controller"].clone();
                assert_eq!(overseer["generation"], 3);
                assert_eq!(
                    overseer["pending"]["runner"]["pane"], "%1",
                    "the runner is kept"
                );
            },
        },
        Cell {
            op: "transfer",
            phase: "window-opened",
            identity: "predecessor gone",
            observed: "server gone",
            expect: "failed",
            plant: |runner, server| Planted {
                fleet: transfer_fleet(
                    runner,
                    server,
                    (GONE_PID as u32, "ticks:1"),
                    Some(phase(
                        "window-opened",
                        &gone_server(runner),
                        "%1",
                        now_ms(),
                        None,
                    )),
                ),
                owned: vec![],
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["retired"], true);
                assert_eq!(report["intent"]["observation"]["cause"], "server-gone");
                assert_eq!(runner.fleet()["controller"]["generation"], 3);
            },
        },
        Cell {
            op: "transfer",
            phase: "window-opened",
            identity: "predecessor gone",
            observed: "runner up, not idle, no brief",
            expect: "unconfirmed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-unconfirmed",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_harness(&pane);
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (GONE_PID as u32, "ticks:1"),
                        Some(phase("window-opened", server, &pane, since, None)),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, _, report| {
                assert_eq!(
                    report["intent"]["observation"]["note"],
                    "successor-not-idle"
                );
                assert_eq!(runner.fleet()["controller"]["generation"], 3);
                assert!(runner.fleet()["controller"]["pending"]["runner"].is_object());
            },
        },
        Cell {
            op: "transfer",
            phase: "window-opened",
            identity: "predecessor gone",
            observed: "runner idle, pending's directory gone",
            expect: "unconfirmed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                let mut fleet = transfer_fleet(
                    runner,
                    server,
                    (GONE_PID as u32, "ticks:1"),
                    Some(phase("window-opened", server, &pane, since, None)),
                );
                fleet["controller"]["pending"]["cwd"] = json!("/nonexistent/successor/dir");
                Planted {
                    fleet,
                    owned: vec![],
                }
            },
            check: |runner, server, report| {
                assert_eq!(report["intent"]["observation"]["note"], "cwd-missing");
                assert_eq!(report["intent"]["observation"]["retired"], true);
                let overseer = runner.fleet()["controller"].clone();
                assert_eq!(overseer["generation"], 3);
                let kept = overseer["pending"]["runner"]["pane"].as_str().unwrap();
                assert!(
                    server.panes().iter().any(|p| p == kept),
                    "the runner is kept, its pane standing"
                );
            },
        },
        Cell {
            op: "transfer",
            phase: "window-opened",
            identity: "predecessor gone",
            observed: "runner idle, pending missing",
            expect: "failed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                let mut fleet = transfer_fleet(
                    runner,
                    server,
                    (GONE_PID as u32, "ticks:1"),
                    Some(phase("window-opened", server, &pane, since, None)),
                );
                fleet["controller"]
                    .as_object_mut()
                    .unwrap()
                    .remove("pending");
                Planted {
                    fleet,
                    owned: vec![],
                }
            },
            check: |runner, server, report| {
                assert_eq!(report["intent"]["observation"]["note"], "pending-missing");
                assert_eq!(report["intent"]["observation"]["runner"], "stopped");
                assert_eq!(runner.fleet()["controller"]["generation"], 3);
                assert_eq!(server.panes().len(), 1, "the runner's window is closed");
            },
        },
        Cell {
            op: "transfer",
            phase: "window-opened",
            identity: "predecessor gone",
            observed: "runner idle, brief held",
            expect: "confirmed",
            plant: |runner, server| {
                let since = now_ms();
                let brief = runner.state_dir().join("handoff.md");
                std::fs::write(&brief, "HANDOFF\n").unwrap();
                let pane = server.open_stub(
                    "overseer",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                // The id the launch fixed, which names the runner's file before
                // it carries a turn.
                let mut phase = phase("window-opened", server, &pane, since, Some(&brief));
                phase["session_id"] = json!(format!("stub-{}", server.pane_pid(&pane)));
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (GONE_PID as u32, "ticks:1"),
                        Some(phase),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["phase"]["phase"], "identity-read");
                assert_eq!(
                    runner.stub_turns(runner.state_dir(), runner.state_dir()),
                    vec!["HANDOFF".to_owned()]
                );
                assert_eq!(runner.fleet()["controller"]["generation"], 4);
            },
        },
        Cell {
            op: "transfer",
            phase: "window-opened",
            identity: "predecessor gone",
            observed: "runner not idle, brief held",
            expect: "unconfirmed",
            plant: |runner, server| {
                let since = now_ms();
                let brief = runner.state_dir().join("handoff.md");
                std::fs::write(&brief, "HANDOFF\n").unwrap();
                let pane = server.open_stub(
                    "overseer",
                    "stub-shell",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (GONE_PID as u32, "ticks:1"),
                        Some(phase("window-opened", server, &pane, since, Some(&brief))),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, _, report| {
                assert_eq!(
                    report["intent"]["observation"]["note"],
                    "successor-not-idle"
                );
                assert_eq!(runner.fleet()["controller"]["generation"], 3);
            },
        },
        Cell {
            op: "transfer",
            phase: "delivering",
            identity: "predecessor gone",
            observed: "the paste possibly made, no turn recorded",
            expect: "unconfirmed",
            // The phase written before the paste. A reconcile that finds it
            // waits for the turn and never pastes again: the stub, which
            // records every line it reads, records none.
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                let file = project_dir(runner.state_dir(), runner.state_dir())
                    .join(format!("stub-{}.jsonl", server.pane_pid(&pane)));
                let mut delivering = delivered(server, &pane, since, &file);
                delivering["phase"] = json!("delivering");
                delivering["lines"] = json!(1);
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (GONE_PID as u32, "ticks:1"),
                        Some(delivering),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["note"], "brief-unconfirmed");
                assert!(
                    runner
                        .stub_turns(runner.state_dir(), runner.state_dir())
                        .is_empty(),
                    "a brief recorded as delivering is never pasted again"
                );
                assert_eq!(report["intent"]["phase"]["phase"], "delivering");
            },
        },
        Cell {
            op: "transfer",
            phase: "delivered",
            identity: "predecessor gone",
            observed: "no turn recorded",
            expect: "unconfirmed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-mute",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                let file = project_dir(runner.state_dir(), runner.state_dir())
                    .join(format!("stub-{}.jsonl", server.pane_pid(&pane)));
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (GONE_PID as u32, "ticks:1"),
                        Some(delivered(server, &pane, since, &file)),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["note"], "brief-unconfirmed");
                assert_eq!(runner.fleet()["controller"]["generation"], 3);
                assert!(
                    runner.fleet()["controller"]["pending"]["runner"].is_object(),
                    "the runner is kept"
                );
            },
        },
        Cell {
            op: "transfer",
            phase: "delivered",
            identity: "predecessor gone",
            observed: "a neighbour's turn only",
            expect: "unconfirmed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-mute",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                let neighbour =
                    Neighbour::writing(runner.state_dir(), runner.state_dir(), 1, "user");
                let file = project_dir(runner.state_dir(), runner.state_dir())
                    .join(format!("stub-{}.jsonl", server.pane_pid(&pane)));
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (GONE_PID as u32, "ticks:1"),
                        Some(delivered(server, &pane, since, &file)),
                    ),
                    owned: vec![neighbour._writer],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["note"], "brief-unconfirmed");
                assert_eq!(runner.fleet()["controller"]["generation"], 3);
            },
        },
        Cell {
            op: "transfer",
            phase: "delivered",
            identity: "predecessor gone",
            observed: "server unanswering, its process live",
            expect: "unconfirmed",
            plant: |runner, server| {
                let process = Owned::sleep();
                let fleet = transfer_fleet(
                    runner,
                    server,
                    (GONE_PID as u32, "ticks:1"),
                    Some(delivered(
                        &unanswering_server(runner, &process),
                        "%1",
                        now_ms(),
                        Path::new("/h/projects/-w/0f6e.jsonl"),
                    )),
                );
                Planted {
                    fleet,
                    owned: vec![process],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["note"], "pane-unobservable");
                assert_eq!(runner.fleet()["controller"]["generation"], 3);
                assert_eq!(
                    runner.fleet()["controller"]["pending"]["runner"]["pane"],
                    "%1"
                );
            },
        },
        Cell {
            op: "transfer",
            phase: "delivered",
            identity: "predecessor gone",
            observed: "turn recorded",
            expect: "confirmed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                // The turn the delivery produced, typed as the paste would be.
                let typed = tmux(
                    &server.socket,
                    &["send-keys", "-t", &pane, "HANDOFF", "Enter"],
                );
                assert!(typed.status.success());
                let deadline = Instant::now() + Duration::from_secs(5);
                let file = project_dir(runner.state_dir(), runner.state_dir())
                    .join(format!("stub-{}.jsonl", server.pane_pid(&pane)));
                while file_turns(&file).is_empty() {
                    assert!(Instant::now() < deadline, "the stub recorded no turn");
                    std::thread::sleep(Duration::from_millis(50));
                }
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (GONE_PID as u32, "ticks:1"),
                        Some(delivered(server, &pane, since, &file)),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, _, report| {
                assert_eq!(runner.fleet()["controller"]["generation"], 4);
                assert_eq!(report["intent"]["phase"]["phase"], "identity-read");
            },
        },
        Cell {
            op: "transfer",
            phase: "identity-read",
            identity: "runner live",
            observed: "runner present",
            expect: "confirmed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                let pid = server.pane_pid(&pane);
                let mut phase = phase("identity-read", server, &pane, since, None);
                phase["pid"] = json!(pid);
                phase["start"] = json!(start_of(pid));
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (GONE_PID as u32, "ticks:1"),
                        Some(phase),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, _, _| assert_eq!(runner.fleet()["controller"]["generation"], 4),
        },
        Cell {
            op: "transfer",
            phase: "identity-read",
            identity: "runner live",
            observed: "server unanswering, its process live",
            expect: "unconfirmed",
            plant: |runner, server| {
                let process = Owned::sleep();
                let mut phase = phase(
                    "identity-read",
                    &unanswering_server(runner, &process),
                    "%1",
                    now_ms(),
                    None,
                );
                phase["pid"] = json!(process.pid());
                phase["start"] = json!(process.start());
                let fleet =
                    transfer_fleet(runner, server, (GONE_PID as u32, "ticks:1"), Some(phase));
                Planted {
                    fleet,
                    owned: vec![process],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["note"], "pane-unobservable");
                let kept = runner.fleet()["controller"]["pending"]["runner"].clone();
                assert_eq!(kept["pane"], "%1");
                assert!(
                    kept["pid"].as_u64().is_some(),
                    "the recorded identity is kept"
                );
                assert_eq!(runner.fleet()["controller"]["generation"], 3);
            },
        },
        Cell {
            op: "transfer",
            phase: "identity-read",
            identity: "runner gone",
            observed: "runner present under another identity",
            expect: "failed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                let mut phase = phase("identity-read", server, &pane, since, None);
                phase["pid"] = json!(GONE_PID);
                phase["start"] = json!("ticks:1");
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (GONE_PID as u32, "ticks:1"),
                        Some(phase),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["retired"], true);
                assert_eq!(runner.fleet()["controller"]["generation"], 3);
            },
        },
        Cell {
            // A reconcile that finds the intent's owner live defers to it and
            // touches nothing, whatever the pane reads.
            op: "launch",
            phase: "window-opened",
            identity: "owner live",
            observed: "owner-live",
            expect: "unconfirmed",
            plant: |runner, server| {
                let owner = Owned::sleep();
                let mut fleet = lane_fleet(
                    runner,
                    "launch-session",
                    "preparing",
                    Value::Null,
                    Some(phase("window-opened", server, "%77", now_ms(), None)),
                );
                fleet["intents"][0]["owner"] = json!({"pid": owner.pid(), "start": owner.start()});
                Planted {
                    fleet,
                    owned: vec![owner],
                }
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["note"], "owner-live");
                // The record is untouched: the lane stays preparing and the
                // phase is not advanced.
                assert_eq!(runner.fleet()["lanes"][0]["status"], "preparing");
                assert_eq!(
                    runner.fleet()["intents"][0]["phase"]["phase"],
                    "window-opened"
                );
            },
        },
        Cell {
            // A crash before the open: an intent at `opening` with a dead
            // owner, no pane recorded and no receipt written.
            op: "launch",
            phase: "opening",
            identity: "dead owner",
            observed: "no pane recorded, no receipt",
            expect: "failed",
            plant: |runner, server| Planted {
                fleet: lane_fleet(
                    runner,
                    "launch-session",
                    "preparing",
                    Value::Null,
                    Some(opening_phase(server, now_ms(), None)),
                ),
                owned: vec![],
            },
            check: |runner, _, report| {
                assert_eq!(report["intent"]["observation"]["note"], "nothing-opened");
                assert_eq!(runner.fleet()["lanes"][0]["status"], "stopped");
            },
        },
        Cell {
            // A crash after the pane registered and before the record named it:
            // the receipt names a live harness in its pane. The reconcile
            // adopts that exact pane and completes, noting the receipt it
            // adopted by.
            op: "launch",
            phase: "opening",
            identity: "dead owner",
            observed: "receipt names a live harness, no pane recorded",
            expect: "confirmed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "KEN-M",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                plant_receipt(
                    runner,
                    "launch-session:KEN-M:1-1",
                    &pane,
                    server.pane_pid(&pane),
                );
                Planted {
                    fleet: lane_fleet(
                        runner,
                        "launch-session",
                        "preparing",
                        Value::Null,
                        Some(opening_phase(server, since, None)),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, server, report| {
                let fleet = runner.fleet();
                assert_eq!(fleet["lanes"][0]["status"], "running");
                let phase = &fleet["intents"][0]["phase"];
                assert_eq!(phase["phase"], "window-opened");
                let panes = server.panes();
                assert_eq!(panes.len(), 2);
                assert_eq!(
                    phase["pane"], panes[1],
                    "the adopted pane is the receipted one"
                );
                assert_eq!(fleet["lanes"][0]["launch"]["pane"], panes[1]);
                let registered = &report["intent"]["observation"]["registered"];
                assert_eq!(registered["pane"], panes[1]);
                // The identity the receipt proved is the one the phase carries
                // and the one the publication records, pid and start alike.
                let pid = registered["pid"].as_u64().expect("the receipt's pid") as u32;
                assert_eq!(phase["identity"]["pid"], pid);
                assert_eq!(phase["identity"]["start"], start_of(pid));
                assert_eq!(fleet["lanes"][0]["launch"]["pid"], pid);
                assert_eq!(fleet["lanes"][0]["launch"]["start"], start_of(pid));
            },
        },
        Cell {
            // The pane was recorded and its line has not run within the bound.
            // Held: nothing bound, nothing failed, the pane kept for the next
            // reconcile.
            op: "launch",
            phase: "opening",
            identity: "dead owner",
            observed: "pane recorded, no receipt, within the bound",
            expect: "unconfirmed",
            plant: |runner, server| {
                let pane = server.open_idle("KEN-M", runner.state_dir());
                Planted {
                    fleet: lane_fleet(
                        runner,
                        "launch-session",
                        "preparing",
                        Value::Null,
                        Some(opening_phase(server, now_ms(), Some(&pane))),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, server, report| {
                assert_eq!(report["intent"]["observation"]["note"], "receipt-pending");
                let fleet = runner.fleet();
                assert_eq!(fleet["lanes"][0]["status"], "preparing");
                assert!(fleet["lanes"][0]["launch"].is_null(), "no pane bound");
                assert_eq!(fleet["intents"][0]["phase"]["phase"], "opening");
                assert_eq!(server.panes().len(), 2, "the pane is kept");
            },
        },
        Cell {
            // The recorded pane never registered within the bound: it is ours
            // and holds no harness, so that exact pane is closed and the launch
            // fails. An unrelated window on the same server is not touched, and
            // neither is a sibling pane a hook split into the recorded pane's
            // own window: the close is by pane id, not by window.
            op: "launch",
            phase: "opening",
            identity: "dead owner",
            observed: "pane recorded, no receipt, past the bound",
            expect: "failed",
            plant: |runner, server| {
                let other = server.open_stub(
                    "KEN-other",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&other);
                let pane = server.open_idle("KEN-M", runner.state_dir());
                server.split(&pane);
                // The matrix runner's bound is one second; five seconds ago
                // is past it.
                Planted {
                    fleet: lane_fleet(
                        runner,
                        "launch-session",
                        "preparing",
                        Value::Null,
                        Some(opening_phase(server, now_ms() - 5_000, Some(&pane))),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, server, report| {
                assert_eq!(
                    report["intent"]["observation"]["note"],
                    "nothing-registered"
                );
                assert_eq!(report["intent"]["observation"]["cause"], "pane-closed");
                let fleet = runner.fleet();
                assert_eq!(fleet["lanes"][0]["status"], "stopped");
                let recorded = fleet["intents"][0]["phase"]["pane"]
                    .as_str()
                    .expect("the recorded pane")
                    .to_owned();
                let panes = server.panes();
                assert!(
                    !panes.contains(&recorded),
                    "the recorded pane is closed: {panes:?}"
                );
                assert_eq!(
                    panes.len(),
                    3,
                    "the server's own, the unrelated window's and the sibling stand: {panes:?}"
                );
                let names = server.window_names();
                assert!(
                    names.iter().any(|n| n == "KEN-M"),
                    "the sibling keeps the recorded pane's window: {names:?}"
                );
                assert!(
                    names.iter().any(|n| n == "KEN-other"),
                    "the unrelated window survives: {names:?}"
                );
            },
        },
        Cell {
            // The recorded pane is already gone and no receipt stands: nothing
            // can register from it.
            op: "launch",
            phase: "opening",
            identity: "dead owner",
            observed: "pane recorded and gone, no receipt",
            expect: "failed",
            plant: |runner, server| Planted {
                fleet: lane_fleet(
                    runner,
                    "launch-session",
                    "preparing",
                    Value::Null,
                    Some(opening_phase(server, now_ms(), Some("%77"))),
                ),
                owned: vec![],
            },
            check: |runner, _, report| {
                assert_eq!(
                    report["intent"]["observation"]["note"],
                    "nothing-registered"
                );
                assert_eq!(report["intent"]["observation"]["cause"], "pane-gone");
                assert_eq!(runner.fleet()["lanes"][0]["status"], "stopped");
            },
        },
        Cell {
            // A receipt that is not this intent's shape is held, never read as
            // absence: nothing bound, nothing failed, nothing closed.
            op: "launch",
            phase: "opening",
            identity: "dead owner",
            observed: "receipt malformed",
            expect: "unconfirmed",
            plant: |runner, server| {
                let pane = server.open_stub(
                    "KEN-M",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                plant_receipt_text(runner, "launch-session:KEN-M:1-1", "{\"intent\":");
                Planted {
                    fleet: lane_fleet(
                        runner,
                        "launch-session",
                        "preparing",
                        Value::Null,
                        Some(opening_phase(server, now_ms(), None)),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, server, report| {
                assert_eq!(report["intent"]["observation"]["note"], "receipt-invalid");
                assert_eq!(report["intent"]["observation"]["cause"], "json-invalid");
                let fleet = runner.fleet();
                assert_eq!(fleet["lanes"][0]["status"], "preparing");
                assert!(fleet["lanes"][0]["launch"].is_null(), "no pane bound");
                assert_eq!(fleet["intents"][0]["phase"]["phase"], "opening");
                assert_eq!(server.panes().len(), 2, "the pane is kept");
            },
        },
        Cell {
            // The succession arm: the runner's receipt names a live runner
            // before retirement. Adopted, then abandoned as a `window-opened`
            // reconcile abandons it: the runner stopped, the predecessor in
            // control, the original pending put back.
            op: "transfer",
            phase: "opening",
            identity: "predecessor live",
            observed: "receipt names a live runner",
            expect: "failed",
            plant: |runner, server| {
                let predecessor = Owned::sleep();
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                plant_receipt(
                    runner,
                    "request-transfer:overseer:3:1-1",
                    &pane,
                    server.pane_pid(&pane),
                );
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (predecessor.pid(), &predecessor.start()),
                        Some(opening_phase(server, since, None)),
                    ),
                    owned: vec![predecessor],
                }
            },
            check: |runner, server, report| {
                assert_eq!(
                    report["intent"]["observation"]["note"],
                    "abandoned-before-retirement"
                );
                assert_eq!(report["intent"]["observation"]["retired"], false);
                assert!(
                    report["intent"]["observation"]["registered"]["pid"]
                        .as_u64()
                        .is_some(),
                    "the receipt adopted by is noted"
                );
                assert_eq!(
                    server.panes().len(),
                    1,
                    "the runner was stopped and its window closed"
                );
                assert_eq!(runner.fleet()["controller"]["pending"], original_pending());
                assert_eq!(runner.fleet()["controller"]["generation"], 3);
            },
        },
        Cell {
            // The succession arm: a malformed receipt is held. The intent stays
            // open, the successor pending stands as the request wrote it, the
            // predecessor keeps control, the pane is kept.
            op: "transfer",
            phase: "opening",
            identity: "predecessor live",
            observed: "receipt malformed",
            expect: "unconfirmed",
            plant: |runner, server| {
                let predecessor = Owned::sleep();
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                plant_receipt_text(runner, "request-transfer:overseer:3:1-1", "[]");
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (predecessor.pid(), &predecessor.start()),
                        Some(opening_phase(server, since, None)),
                    ),
                    owned: vec![predecessor],
                }
            },
            check: |runner, server, report| {
                assert_eq!(report["intent"]["observation"]["note"], "receipt-invalid");
                assert_eq!(report["intent"]["observation"]["cause"], "json-invalid");
                assert_eq!(report["intent"]["observation"]["retired"], false);
                let fleet = runner.fleet();
                assert_eq!(fleet["controller"]["generation"], 3);
                assert_eq!(
                    fleet["controller"]["pending"],
                    pending(runner.state_dir()),
                    "the successor pending stands as requested"
                );
                assert_eq!(fleet["intents"][0]["phase"]["phase"], "opening");
                assert_eq!(server.panes().len(), 2, "the pane is kept");
            },
        },
        Cell {
            // The succession arm: the recorded runner pane never registered
            // within the bound. That exact pane is closed, the succession fails
            // before retirement and the original pending is put back.
            op: "transfer",
            phase: "opening",
            identity: "predecessor live",
            observed: "pane recorded, no receipt, past the bound",
            expect: "failed",
            plant: |runner, server| {
                let predecessor = Owned::sleep();
                let pane = server.open_idle("overseer", runner.state_dir());
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (predecessor.pid(), &predecessor.start()),
                        Some(opening_phase(server, now_ms() - 5_000, Some(&pane))),
                    ),
                    owned: vec![predecessor],
                }
            },
            check: |runner, server, report| {
                assert_eq!(
                    report["intent"]["observation"]["note"],
                    "nothing-registered"
                );
                assert_eq!(report["intent"]["observation"]["retired"], false);
                assert_eq!(server.panes().len(), 1, "the recorded pane is closed");
                assert_eq!(runner.fleet()["controller"]["pending"], original_pending());
            },
        },
    ]);
}

/// A receipt whose pid no live process holds is a harness that exited, read
/// through the one identity reader before any adoption. Nothing is adopted;
/// the pane the receipt names, ours and holding no harness, is closed by
/// its exact id before the failure completes, and a sibling pane split into
/// the same window stands. The launch fails `harness-exited` with no pane
/// bound, the succession fails before retirement with its original pending
/// put back. The must-fail control for the identity confirmation runs these
/// two rows by this test's name.
#[test]
fn a_receipt_naming_a_dead_harness_fails_without_adopting_the_pane() {
    fn closed_exactly(server: &Server, registered: &str, sibling: &str) {
        let panes = server.panes();
        assert!(
            !panes.contains(&registered.to_owned()),
            "the registered pane is closed: {panes:?}"
        );
        assert!(
            panes.contains(&sibling.to_owned()),
            "the sibling in the same window stands: {panes:?}"
        );
        assert_eq!(panes.len(), 2, "{panes:?}");
    }
    reconcile_cells(vec![
        Cell {
            op: "launch",
            phase: "opening",
            identity: "dead owner",
            observed: "receipt names a dead harness",
            expect: "failed",
            plant: |runner, server| {
                let since = now_ms();
                let pane = server.open_stub(
                    "KEN-M",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                let sibling = server.split(&pane);
                plant_receipt(runner, "launch-session:KEN-M:1-1", &pane, GONE_PID as u32);
                // A fresh server numbers the session's pane %0, the stub's
                // %1 and the sibling %2.
                assert_eq!((pane.as_str(), sibling.as_str()), ("%1", "%2"));
                Planted {
                    fleet: lane_fleet(
                        runner,
                        "launch-session",
                        "preparing",
                        Value::Null,
                        Some(opening_phase(server, since, None)),
                    ),
                    owned: vec![],
                }
            },
            check: |runner, server, report| {
                assert_eq!(report["intent"]["observation"]["note"], "harness-exited");
                assert_eq!(report["intent"]["observation"]["cause"], "pane-closed");
                let fleet = runner.fleet();
                // The dead-receipt close goes through the signal-writing close,
                // which records the first signal before the kill.
                assert_eq!(
                    fleet["intents"][0]["obligations"]["signalled"], true,
                    "the recovery close records its signal: {}",
                    fleet["intents"][0]
                );
                assert_eq!(fleet["lanes"][0]["status"], "stopped");
                assert!(fleet["lanes"][0]["launch"].is_null(), "no pane bound");
                closed_exactly(server, "%1", "%2");
            },
        },
        Cell {
            op: "transfer",
            phase: "opening",
            identity: "predecessor live",
            observed: "receipt names a dead runner",
            expect: "unconfirmed",
            plant: |runner, server| {
                let predecessor = Owned::sleep();
                let since = now_ms();
                let pane = server.open_stub(
                    "overseer",
                    "stub-confirm",
                    runner.state_dir(),
                    runner.state_dir(),
                );
                server.await_composer(&pane);
                let sibling = server.split(&pane);
                plant_receipt(
                    runner,
                    "request-transfer:overseer:3:1-1",
                    &pane,
                    GONE_PID as u32,
                );
                assert_eq!((pane.as_str(), sibling.as_str()), ("%1", "%2"));
                Planted {
                    fleet: transfer_fleet(
                        runner,
                        server,
                        (predecessor.pid(), &predecessor.start()),
                        Some(opening_phase(server, since, None)),
                    ),
                    owned: vec![predecessor],
                }
            },
            check: |runner, server, report| {
                assert_eq!(report["intent"]["observation"]["note"], "harness-exited");
                assert_eq!(
                    report["intent"]["observation"]["cause"],
                    "pane-foreground-changed"
                );
                assert_eq!(report["intent"]["observation"]["retired"], false);
                let fleet = runner.fleet();
                assert_eq!(fleet["controller"]["pending"], pending(runner.state_dir()));
                assert_eq!(fleet["controller"]["generation"], 3);
                let predecessor = fleet["controller"]["harness_pid"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap();
                assert!(live(predecessor), "the predecessor keeps running");
                let panes = server.panes();
                assert!(panes.iter().any(|pane| pane == "%1"), "{panes:?}");
                assert!(panes.iter().any(|pane| pane == "%2"), "{panes:?}");
            },
        },
    ]);
}

/// At the receipt guard: the receipt names a dead harness and its pane is
/// closed by exact id before the failure completes; when the host refuses
/// that close, the launch stays open with the cause, its pane standing and
/// nothing adopted, and the reconcile completes it once the host answers,
/// closing exactly that pane.
#[test]
fn a_dead_receipts_pane_close_the_host_refuses_holds_the_launch_until_it_answers() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.tools = Some(fixtures().join("tmux-fail"));
    runner.env = vec![
        ("TMUX_REAL".to_owned(), which_tmux()),
        ("TMUX_FAIL_VERB".to_owned(), "kill-pane".to_owned()),
    ];
    runner.init_fleet();
    let since = now_ms();
    let pane = server.open_stub(
        "KEN-M",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    plant_receipt(&runner, "launch-session:KEN-M:1-1", &pane, GONE_PID as u32);
    runner.write_fleet(&lane_fleet(
        &runner,
        "launch-session",
        "preparing",
        Value::Null,
        Some(opening_phase(&server, since, None)),
    ));
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    let observation = &report["intent"]["observation"];
    assert_eq!(observation["note"], "harness-exited");
    assert!(
        observation["cause"]
            .as_str()
            .is_some_and(|cause| cause.starts_with("pane-close:")),
        "the refused close is the cause: {observation}"
    );
    let fleet = runner.fleet();
    assert!(fleet["intents"][0]["completed_at"].is_null(), "held open");
    assert_eq!(fleet["intents"][0]["phase"]["phase"], "opening");
    assert_eq!(fleet["lanes"][0]["status"], "preparing");
    assert!(fleet["lanes"][0]["launch"].is_null(), "no pane adopted");
    assert!(server.panes().contains(&pane), "the pane stands");
    // The host answers again: the reconcile closes exactly the registered
    // pane and the launch fails.
    runner.tools = None;
    runner.env.clear();
    let again = runner.reconcile_one();
    assert_eq!(again["intent"]["outcome"], "failed", "{again}");
    assert_eq!(again["intent"]["observation"]["note"], "harness-exited");
    assert_eq!(again["intent"]["observation"]["cause"], "pane-closed");
    assert!(
        !server.panes().contains(&pane),
        "the registered pane is closed"
    );
    assert_eq!(runner.fleet()["lanes"][0]["status"], "stopped");
}

/// A host that stops answering between two reads of one pane settles
/// nothing. The receipt names a live harness and is adopted under its
/// identity; the capture that follows fails while the pane stands, so the
/// launch is `unconfirmed` with the cause, never `pane-gone`, the lane is
/// left preparing, the pane stands, and the phase carries the receipt's
/// identity for the next reconcile. The failure is planted through a tmux
/// shim that refuses one verb and execs the real tmux for every other.
#[test]
fn a_tmux_failure_between_reads_holds_an_adopted_launch_unconfirmed_never_pane_gone() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.tools = Some(fixtures().join("tmux-fail"));
    runner.env = vec![
        ("TMUX_REAL".to_owned(), which_tmux()),
        ("TMUX_FAIL_VERB".to_owned(), "capture-pane".to_owned()),
    ];
    runner.init_fleet();
    let since = now_ms();
    let pane = server.open_stub(
        "KEN-M",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    let pid = server.pane_pid(&pane);
    plant_receipt(&runner, "launch-session:KEN-M:1-1", &pane, pid);
    runner.write_fleet(&lane_fleet(
        &runner,
        "launch-session",
        "preparing",
        Value::Null,
        Some(opening_phase(&server, since, None)),
    ));
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    let observation = &report["intent"]["observation"];
    assert_eq!(observation["observed"], "unobservable");
    assert_eq!(observation["cause"], "capture-failed");
    assert_eq!(observation["registered"]["pid"], pid);
    let fleet = runner.fleet();
    assert_eq!(fleet["lanes"][0]["status"], "preparing");
    assert!(fleet["intents"][0]["completed_at"].is_null(), "held open");
    let phase = &fleet["intents"][0]["phase"];
    assert_eq!(phase["phase"], "window-opened");
    assert_eq!(phase["pane"], pane);
    assert_eq!(phase["identity"]["pid"], pid);
    assert_eq!(phase["identity"]["start"], start_of(pid));
    assert!(
        server.panes().contains(&pane),
        "the pane stands: nothing was closed on a read that failed"
    );
    assert!(live(pid), "the harness runs on");
    // The shim gone, the same intent confirms under the identity the phase
    // carries: the one the receipt proved.
    runner.tools = None;
    runner.env.clear();
    let again = runner.reconcile_one();
    assert_eq!(again["intent"]["outcome"], "confirmed", "{again}");
    let fleet = runner.fleet();
    assert_eq!(fleet["lanes"][0]["status"], "running");
    assert_eq!(fleet["lanes"][0]["launch"]["pid"], pid);
    assert_eq!(fleet["lanes"][0]["launch"]["start"], start_of(pid));
}

/// A pane's disappearance never discharges the process that ran in it. The
/// pane's process ignores `SIGHUP`, as a harness beneath a wrapper may, so
/// an exact `kill-pane` leaves the pane gone and that same pid and start
/// running. At `window-opened` with that identity recorded, and at
/// `opening` with the receipt naming that pid, the reconcile holds the
/// launch `unconfirmed`: the pane is discharged by its own read, the
/// identity read live stands as the remaining obligation, the lane is left
/// as found, and nothing is closed `failed` over a process that runs on.
#[test]
fn a_process_surviving_its_panes_close_keeps_the_launch_open_with_its_identity_standing() {
    struct Cell {
        name: &'static str,
        phase: fn(&Server, &str, &Runner) -> Value,
        /// The observation key and word that say what the identity read.
        word: (&'static str, &'static str),
        cause: &'static str,
        kind: &'static str,
    }
    let cells = [
        Cell {
            name: "window-opened with the identity recorded",
            phase: |server, pane, _| {
                let pid = server.pane_pid(pane);
                let mut phase = phase("window-opened", server, pane, now_ms(), None);
                phase["identity"] = json!({"pid": pid, "start": start_of(pid)});
                phase
            },
            word: ("identity", "live"),
            cause: "pane-gone",
            kind: "process",
        },
        Cell {
            name: "opening with the receipt naming the pid",
            phase: |server, pane, runner| {
                let pid = server.pane_pid(pane);
                plant_receipt(runner, "launch-session:KEN-M:1-1", pane, pid);
                opening_phase(server, now_ms(), Some(pane))
            },
            word: ("note", "pane-gone"),
            cause: "pid-live",
            kind: "pid",
        },
    ];
    for cell in cells {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner::new(&server, "stub-confirm");
        runner.verify = Some(1);
        runner.init_fleet();
        // The pane's process, exec'd with SIGHUP ignored: the hangup tmux
        // sends on `kill-pane` does not end it.
        let pane = server.open_window("KEN-M", runner.state_dir(), "trap '' HUP; exec sleep 600");
        let pid = server.pane_pid(&pane);
        // The pane's pid is `sleep` once the shell has exec'd it with the
        // hangup ignored; before that the hangup would end the shell.
        let deadline = Instant::now() + Duration::from_secs(10);
        while std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .map(|comm| comm.trim() != "sleep")
            .unwrap_or(true)
        {
            assert!(
                Instant::now() < deadline,
                "{}: the pane never exec'd sleep",
                cell.name
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let phase = (cell.phase)(&server, &pane, &runner);
        runner.write_fleet(&lane_fleet(
            &runner,
            "launch-session",
            "preparing",
            Value::Null,
            Some(phase),
        ));
        let killed = tmux(&server.socket, &["kill-pane", "-t", &pane]);
        assert!(killed.status.success(), "kill-pane: {}", stderr(&killed));
        assert!(
            !server.panes().contains(&pane),
            "{}: the pane is gone",
            cell.name
        );
        assert!(live(pid), "{}: the process survived its pane", cell.name);
        let report = runner.reconcile_one();
        let observation = &report["intent"]["observation"];
        assert_eq!(
            report["intent"]["outcome"], "unconfirmed",
            "{}: {report}",
            cell.name
        );
        assert_eq!(
            observation[cell.word.0], cell.word.1,
            "{}: {observation}",
            cell.name
        );
        assert_eq!(
            observation["cause"], cell.cause,
            "{}: {observation}",
            cell.name
        );
        assert_eq!(
            remaining(observation, cell.kind)["pid"],
            pid,
            "{}: the surviving identity is the remaining obligation: {observation}",
            cell.name
        );
        assert!(
            remaining(observation, "pane").is_null(),
            "{}: the pane read gone is discharged: {observation}",
            cell.name
        );
        let fleet = runner.fleet();
        assert!(
            fleet["intents"][0]["completed_at"].is_null(),
            "{}: the intent stays open",
            cell.name
        );
        assert_eq!(fleet["lanes"][0]["status"], "preparing", "{}", cell.name);
        assert!(live(pid), "{}: nothing signalled the survivor", cell.name);
        // The test ends what it started, and reads it gone before the next
        // cell.
        let ended = std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status()
            .expect("kill");
        assert!(ended.success(), "{}: kill -9 {pid}", cell.name);
        let deadline = Instant::now() + Duration::from_secs(5);
        while live(pid) {
            assert!(
                Instant::now() < deadline,
                "{}: {pid} never ended",
                cell.name
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn await_stub_answer(file: &Path) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if std::fs::read_to_string(file).is_ok_and(|rows| {
            rows.lines().any(|line| {
                serde_json::from_str::<Value>(line).is_ok_and(|row| row["type"] == "assistant")
            })
        }) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Run each cell on its own server and runner: plant, reconcile, check
/// the outcome and the cell's own assertions, and that an `unconfirmed`
/// intent stays open while any other is closed.
fn reconcile_cells(cells: Vec<Cell>) {
    for cell in cells {
        let name = format!(
            "{} / {} / {} / {}",
            cell.op, cell.phase, cell.identity, cell.observed
        );
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner::new(&server, "stub-confirm");
        runner.verify = Some(1);
        runner.init_fleet();
        let planted = (cell.plant)(&runner, &server);
        runner.write_fleet(&planted.fleet);
        let mut report = runner.reconcile_one();
        // Reconcile delivers a held brief, then makes one observation. Wait
        // for the stub's answer in that session before observing it again.
        let intent = &report["intent"];
        if cell.expect == "confirmed"
            && intent["observation"]["note"] == "brief-unconfirmed"
            && intent["observation"]["brief_wait"].is_object()
            && let Some(file) = intent["phase"]["session"]["file"].as_str()
            && await_stub_answer(Path::new(file))
        {
            report = runner.reconcile_one();
        }
        assert_eq!(report["intent"]["outcome"], cell.expect, "{name}: {report}");
        (cell.check)(&runner, &server, &report);
        // An intent with a final outcome is closed; an unconfirmed one stays
        // open with its observation for the next reconcile.
        let intent = runner.fleet()["intents"][0].clone();
        assert_eq!(
            intent["completed_at"].is_null(),
            cell.expect == "unconfirmed",
            "{name}"
        );
        // A deferral to a live or unreadable owner is a read-only reply: the
        // observation is on the reply and the file's intent stands as planted.
        // Every other cell records its observation.
        let deferred = matches!(
            report["intent"]["observation"]["note"].as_str(),
            Some("owner-live" | "owner-unreadable")
        );
        if deferred {
            assert!(
                report["intent"]["observation"].is_object(),
                "{name}: the reply carries the observation"
            );
            assert_eq!(
                intent, planted.fleet["intents"][0],
                "{name}: a deferral writes nothing"
            );
        } else {
            assert!(
                intent["observation"].is_object(),
                "{name}: an observation is recorded"
            );
        }
        drop(planted.owned);
    }
}

/// A relaunch on another account whose home lacks the bound session starts
/// fresh with `account-switched`; one whose destination home holds no file
/// for the fixed id starts fresh with `session-absent`, its own cause, the
/// account unchanged. The stub refuses a resume of a session its home does
/// not hold, as the harness does, so a relaunch that resumed across
/// unshared accounts would fail here; one on the same account, or on an
/// account whose `projects` leads to the same store, resumes the bound
/// session.
#[test]
fn a_relaunch_resumes_where_its_account_holds_the_session_and_starts_fresh_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-resume");
    runner.init_fleet();
    plant_fixture_origin(runner.state_dir());
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    plant_credential(&a);
    plant_credential(&b);
    let request = |account: &Path| {
        json!({
            "op": "launch-lane",
            "item": "KEN-2137",
            "harness": "claude",
            "mail_root": runner.state_dir().display().to_string(),
            "account": account.display().to_string(),
            "model": "claude-fable-5-1",
            "effort": "high",
            "class": CLASS,
            "class_reason": CLASS_REASON,
        })
    };
    let first = effect_report(&runner.op_fleet(&request(&a)));
    assert_eq!(first["intent"]["outcome"], "confirmed", "{first}");
    assert_eq!(first["intent"]["observation"]["route"], "fresh");
    let bound = first["lane"]["session_id"]
        .as_str()
        .expect("the fixed session id is bound")
        .to_owned();
    effect_report(&runner.op_fleet(&terminal_close("KEN-2137")));
    // Another account: fresh, never a resume the destination cannot honour.
    let switched = effect_report(&runner.op_fleet(&request(&b)));
    assert_eq!(switched["intent"]["outcome"], "confirmed", "{switched}");
    assert_eq!(switched["intent"]["observation"]["route"], "fresh");
    assert_eq!(
        switched["intent"]["observation"]["route_cause"],
        "account-switched"
    );
    let rebound = switched["lane"]["session_id"].as_str().unwrap().to_owned();
    assert_ne!(rebound, bound, "a fresh session, not the old id");
    let context = runner
        .state_dir()
        .join("tmp/lane-mail/KEN-2137/context.json");
    let old_pane = switched["lane"]["launch"]["pane"].as_str().unwrap();
    let mut reading = json!({
        "harness": "claude",
        "session_id": rebound,
        "pane_key": format!("{} {old_pane}", server.pid),
        "tokens": 42,
    });
    std::fs::write(&context, reading.to_string()).unwrap();
    effect_report(&runner.op_fleet(&terminal_close("KEN-2137")));
    // Hold the launching runtime's Enter reply after the harness registers
    // so its real opening record and receipt go through crash recovery.
    let hook = tmux(
        &server.socket,
        &[
            "set-hook",
            "-g",
            "after-send-keys",
            "wait-for orch-resume-hold",
        ],
    );
    assert!(hook.status.success(), "{}", stderr(&hook));
    let mut owner = runner.spawn_op_fleet(&request(&b), &[], runner.state_dir());
    wait_for_phase(&runner, "launch-session:KEN-2137", "opening");
    let deadline = Instant::now() + Duration::from_secs(10);
    let (intent_id, pane) = loop {
        let fleet = runner.fleet();
        let intent = fleet["intents"].as_array().unwrap().last().unwrap();
        if intent["phase"]["phase"] == "opening"
            && let (Some(id), Some(pane)) =
                (intent["id"].as_str(), intent["phase"]["pane"].as_str())
            && receipt_path(&runner, id).is_file()
        {
            break (id.to_owned(), pane.to_owned());
        }
        assert!(
            Instant::now() < deadline,
            "the opening never registered: {intent}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    owner.kill().unwrap();
    owner.wait().unwrap();
    let released = tmux(&server.socket, &["wait-for", "-S", "orch-resume-hold"]);
    assert!(released.status.success(), "{}", stderr(&released));
    let clear = tmux(&server.socket, &["set-hook", "-gu", "after-send-keys"]);
    assert!(clear.status.success(), "{}", stderr(&clear));
    server.await_composer(&pane);
    assert_eq!(read_receipt(&runner, &intent_id)["pane"], pane);
    let resumed = runner.reconcile_one();
    assert_eq!(resumed["intent"]["outcome"], "confirmed", "{resumed}");
    assert_eq!(resumed["intent"]["observation"]["registered"]["pane"], pane);
    assert_eq!(resumed["lane"]["session_id"], rebound);
    assert_ne!(pane, old_pane);
    reading["pane_key"] = json!(format!("{} {pane}", server.pid));
    let kept: Value = serde_json::from_slice(&std::fs::read(&context).unwrap()).unwrap();
    assert_eq!(kept, reading);
    effect_report(&runner.op_fleet(&terminal_close("KEN-2137")));
    // The same account with the session file gone: fresh again.
    std::fs::remove_file(project_dir(&b, runner.state_dir()).join(format!("{rebound}.jsonl")))
        .unwrap();
    let missing = effect_report(&runner.op_fleet(&request(&b)));
    assert_eq!(missing["intent"]["outcome"], "confirmed", "{missing}");
    assert_eq!(missing["intent"]["observation"]["route"], "fresh");
    assert_eq!(
        missing["intent"]["observation"]["route_cause"],
        "session-absent"
    );
    assert!(!context.exists());
    let held = missing["lane"]["session_id"].as_str().unwrap().to_owned();
    effect_report(&runner.op_fleet(&terminal_close("KEN-2137")));
    // Another account whose `projects` leads to `b`'s: the bound session
    // resumes there, on the new account. Its seat stands outside `/tmp`, as
    // an operator's does, since the confinement mounts a private `/tmp`
    // where a link under it would not stand.
    let seats = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let c = seats.path().join("c");
    plant_credential(&c);
    std::os::unix::fs::symlink(b.join("projects"), c.join("projects")).unwrap();
    let shared = effect_report(&runner.op_fleet(&request(&c)));
    assert_eq!(shared["intent"]["outcome"], "confirmed", "{shared}");
    assert_eq!(
        shared["intent"]["observation"]["route"], "resume",
        "{shared}"
    );
    assert_eq!(shared["lane"]["session_id"], held.as_str());
    assert_eq!(shared["lane"]["account"], c.display().to_string());
}

/// A reconcile never confirms from the parent identity alone. A close whose
/// last run recorded a validation stop that failed stays `unconfirmed` on
/// reconcile with the obligation kept, which the repeated close's stop
/// route runs again; a close whose lane records a live wake turn stays
/// `unconfirmed` with `wake: live`, and the repeated close stops the wake
/// before it confirms. A wake record with no identity is no handle.
#[test]
fn a_reconciled_close_never_confirms_over_an_owed_validation_stop_or_a_live_wake() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (command, run_dir) = validation_run(runner.state_dir());
    // The validation stop owed: the parent gone, no pane, the last outcome
    // recorded `validate: stop-failed`, a run of the worktree still going.
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane(
        "KEN-V",
        "running",
        &runner,
        json!({"pane": null, "server": null, "pid": GONE_PID, "start": "ticks:1"}),
    )]);
    let mut owed = lane_intent("close-resources", "KEN-V", "unconfirmed", None);
    owed["observation"] = json!({"identity": "stopped", "validate": "stop-failed"});
    owed["close"] = json!({"ground": "terminal", "verdict": "completed", "source": "test"});
    fleet["intents"] = json!([owed]);
    runner.write_fleet(&fleet);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    assert_eq!(report["intent"]["observation"]["validate"], "stop-failed");
    assert_eq!(runner.fleet()["lanes"][0]["status"], "running");
    assert!(
        live(command.pid()) && !run_stopped(&run_dir),
        "a reconcile stops nothing itself"
    );
    // The repeated close runs the validation stop and confirms.
    let closed = effect_report(&runner.op_fleet(&terminal_close("KEN-V")));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert_eq!(closed["lane"]["status"], "done");
    assert!(
        run_stopped(&run_dir) && !live(command.pid()),
        "the owed stop ended the run"
    );

    // The live wake: the parent gone, the wake a child this test holds.
    let wake = Owned::sleep();
    let mut fleet = runner.fleet();
    let mut rec = lane(
        "KEN-K",
        "running",
        &runner,
        json!({"pane": null, "server": null, "pid": GONE_PID, "start": "ticks:1"}),
    );
    rec["wake"] = json!({"pid": wake.pid(), "start": wake.start()});
    fleet["lanes"] = json!([rec]);
    let mut open = lane_intent("close-resources", "KEN-K", "unconfirmed", None);
    open["close"] = json!({"ground": "terminal", "verdict": "completed", "source": "test"});
    fleet["intents"] = json!([open]);
    runner.write_fleet(&fleet);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    assert_eq!(report["intent"]["observation"]["wake"], "live");
    assert!(live(wake.pid()), "a reconcile signals nothing");
    assert_eq!(runner.fleet()["lanes"][0]["status"], "running");
    let closed = effect_report(&runner.op_fleet(&terminal_close("KEN-K")));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert!(!live(wake.pid()), "the repeated close stopped the wake");
    assert_eq!(closed["lane"]["status"], "done");

    // A wake with no identity is no handle: the reconcile confirms.
    let mut fleet = runner.fleet();
    let mut rec = lane(
        "KEN-N",
        "running",
        &runner,
        json!({"pane": null, "server": null, "pid": GONE_PID, "start": "ticks:1"}),
    );
    rec["wake"] = json!({"pid": null, "start": null});
    fleet["lanes"] = json!([rec]);
    fleet["intents"] = json!([lane_intent("close-resources", "KEN-N", "unconfirmed", None)]);
    runner.write_fleet(&fleet);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
}

// ---------------------------------------------------------------------------
// The receipted survivor, the same-key adoption and the replacement
// acquired before its stop.
// ---------------------------------------------------------------------------

/// A pane whose process ignores the hangup tmux sends on its close: `sleep`
/// exec'd with HUP ignored, its pid read once the exec has happened, so the
/// row holds the pid that survives the pane.
fn survivor(server: &Server, runner: &Runner) -> (String, u32) {
    let pane = server.open_window("KEN-M", runner.state_dir(), "trap '' HUP; exec sleep 600");
    let pid = server.pane_pid(&pane);
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .map(|comm| comm.trim() != "sleep")
        .unwrap_or(true)
    {
        assert!(Instant::now() < deadline, "the pane never exec'd sleep");
        std::thread::sleep(Duration::from_millis(10));
    }
    (pane, pid)
}

/// End a process a row started and read it gone.
fn reap(pid: u32) {
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status();
    let deadline = Instant::now() + Duration::from_secs(5);
    while live(pid) {
        assert!(Instant::now() < deadline, "{pid} never ended");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The discharged rows of the intent's recorded set whose evidence word is
/// `by`, as `{kind, ...}` objects.
fn discharged_by(intent: &Value, by: &str) -> Vec<Value> {
    discharged_rows(&intent["obligations"], by)
}

/// The same rows of the intent's lane set.
fn lane_discharged_by(intent: &Value, by: &str) -> Vec<Value> {
    discharged_rows(&intent["lane_obligations"], by)
}

fn discharged_rows(set: &Value, by: &str) -> Vec<Value> {
    set["discharged"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter(|row| row["by"] == by)
                .map(|row| row["obligation"].clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The server, not the pane, goes at `opening`, and the receipt names a pid
/// that survived it. The receipt is read before anything is discharged: its
/// pid is read live and stands, so the launch is held `unconfirmed` with
/// that pid, the receipt discharged by its read and its file kept.
#[test]
fn a_server_gone_at_opening_reads_the_receipt_before_any_discharge() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let (pane, pid) = survivor(&server, &runner);
    plant_receipt(&runner, "launch-session:KEN-M:1-1", &pane, pid);
    let mut phase = opening_phase(&server, now_ms(), Some(&pane));
    phase["asked"] = json!(true);
    runner.write_fleet(&lane_fleet(
        &runner,
        "launch-session",
        "preparing",
        Value::Null,
        Some(phase),
    ));
    let _ = tmux(&server.socket, &["kill-server"]);
    let deadline = Instant::now() + Duration::from_secs(5);
    while live(server.pid) {
        assert!(Instant::now() < deadline, "the server never ended");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(live(pid), "the receipt's process survived its server");
    let report = runner.reconcile_one();
    let still = live(pid);
    let intent = runner.fleet()["intents"][0].clone();
    reap(pid);
    assert!(
        still,
        "the survivor still ran when the outcome was recorded"
    );
    assert_eq!(
        report["intent"]["outcome"], "unconfirmed",
        "the receipt is owed until read, and its pid stands: {report}"
    );
    assert_eq!(
        remaining(&report["intent"]["observation"], "pid")["pid"],
        pid,
        "{report}"
    );
    assert_eq!(
        discharged_by(&intent, "receipt-read"),
        vec![json!({"kind": "receipt"})],
        "the receipt is discharged by its read, not by the server's end: {intent}"
    );
    assert!(
        receipt_path(&runner, "launch-session:KEN-M:1-1").exists(),
        "the open intent keeps its receipt"
    );
    assert_eq!(runner.fleet()["lanes"][0]["status"], "preparing");
}

/// The `window-opened` record as the launch writes it after the line is
/// typed, the receipt standing until read, the pane killed under a process
/// that survived it. The reconcile reads the receipt, reads its pid live
/// and holds the launch with that pid; nothing is failed over a live
/// process.
#[test]
fn a_window_opened_record_before_its_identity_reads_the_written_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let (pane, pid) = survivor(&server, &runner);
    plant_receipt(&runner, "launch-session:KEN-M:1-1", &pane, pid);
    let phase = phase("window-opened", &server, &pane, now_ms(), None);
    let mut fleet = lane_fleet(
        &runner,
        "launch-session",
        "preparing",
        Value::Null,
        Some(phase),
    );
    fleet["intents"][0]["obligations"] = json!({
        "standing": [
            {"kind": "pane", "pane": pane, "server": server.pid, "server_start": server.start, "role": "harness"},
            {"kind": "receipt", "role": "harness"},
        ],
        "discharged": [
            {"obligation": {"kind": "window", "server": server.pid, "server_start": server.start}, "by": "pane-recorded", "role": "harness"},
        ],
    });
    runner.write_fleet(&fleet);
    let killed = tmux(&server.socket, &["kill-pane", "-t", &pane]);
    assert!(killed.status.success());
    assert!(live(pid), "the process survived its pane");
    let report = runner.reconcile_one();
    let still = live(pid);
    let intent = runner.fleet()["intents"][0].clone();
    reap(pid);
    assert!(still);
    assert_eq!(
        report["intent"]["outcome"], "unconfirmed",
        "the receipt's pid is owed: {report}"
    );
    assert_eq!(
        remaining(&report["intent"]["observation"], "pid")["pid"],
        pid,
        "{report}"
    );
    assert_eq!(
        discharged_by(&intent, "receipt-read"),
        vec![json!({"kind": "receipt"})],
        "{intent}"
    );
    assert_eq!(discharged_by(&intent, "pane-gone").len(), 1, "{intent}");
}

/// The real launch, held at its first read after the `window-opened` write
/// by a tmux shim that blocks `capture-pane`, is killed there, as a crash
/// at the first wait. The pane is then killed under a harness that ignores
/// the hangup. The reconcile reads the receipt the launch left standing,
/// reads its pid live, and holds the launch with that pid: the record said
/// nothing the launch had not read. The shim holds the launch's first
/// pane-field read until the pane's process is the stub, so the foreground
/// read before the held capture sees the harness whatever the stub's start
/// took, and the record at the capture barrier is judged, not the stub's
/// startup. The lane is a Copilot CLI lane's, whose harness runs
/// unconfined and can outlive its pane.
#[test]
fn a_crash_at_the_first_wait_after_the_window_opened_write_reads_the_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-survivor");
    runner.verify = Some(2);
    runner.init_fleet();
    let fifo = runner.state_dir().join("hold.fifo");
    mkfifo(&fifo);
    let mark = runner.state_dir().join("hold.mark");
    let opened = runner.state_dir().join("hold.opened");
    let real = which_tmux();
    let fifo_s = fifo.display().to_string();
    let mark_s = mark.display().to_string();
    let opened_s = opened.display().to_string();
    let tools = dir.path().join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    runner.tools = Some(tools.clone());
    let (request, env) = copilot_survivor(dir.path(), &runner, &tools, "KEN-2135");
    let mut held: Vec<(&str, &str)> = env.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
    held.extend([
        ("TMUX_REAL", real.as_str()),
        ("TMUX_HOLD_FIFO", fifo_s.as_str()),
        ("TMUX_HOLD_MARK", mark_s.as_str()),
        ("TMUX_HOLD_VERB", "capture-pane"),
        ("TMUX_HOLD_OPENED", opened_s.as_str()),
        ("TMUX_HOLD_READY_COMM", "copilot"),
    ]);
    let mut child = runner.spawn_op_fleet(&request, &held, &fixtures().join("tmux-hold"));
    // The launch is at its first wait: the shim holds its first capture.
    await_hold(&mut child, &mark, "capture-pane");
    // The record at the first wait: the pane standing with the receipt, nothing
    // discharged that was not read.
    let held = runner.fleet()["intents"][0].clone();
    assert_eq!(held["phase"]["phase"], "window-opened", "{held}");
    let standing = held["obligations"]["standing"].as_array().unwrap().clone();
    assert!(
        standing.iter().any(|o| o["kind"] == "receipt"),
        "the receipt stands until read: {held}"
    );
    assert!(standing.iter().any(|o| o["kind"] == "pane"), "{held}");
    // The foreground identity is acquired through the writing reader and so is
    // recorded before the capture the shim holds: a run killed at its capture
    // has already written what it read.
    assert!(
        standing.iter().any(|o| o["kind"] == "process"),
        "the foreground identity is recorded before the capture barrier: {held}"
    );
    assert!(
        discharged_by(&held, "receipt-read").is_empty(),
        "nothing read the receipt yet: {held}"
    );
    let pane = held["phase"]["pane"].as_str().unwrap().to_owned();
    // The crash: the launch process is killed at its wait, and the held
    // shim released so it exits too.
    child.kill().unwrap();
    child.wait().unwrap();
    release_hold(&fifo, Duration::from_secs(10), || {
        runner.fleet().to_string()
    });
    let pid = server.pane_pid(&pane);
    // The barrier held the first pane-field read until the stub held the
    // pane, so it holds it still when the pane is killed under it.
    assert_eq!(
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .map(|comm| comm.trim().to_owned())
            .unwrap_or_default(),
        "copilot",
        "the launch read the pane only once the stub held it"
    );
    let killed = tmux(&server.socket, &["kill-pane", "-t", &pane]);
    assert!(killed.status.success());
    let deadline = Instant::now() + Duration::from_secs(5);
    while server.panes().contains(&pane) {
        assert!(Instant::now() < deadline, "the pane never closed");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(live(pid), "the stub survived its pane");
    let report = runner.reconcile_one();
    let still = live(pid);
    let intent = runner.fleet()["intents"][0].clone();
    reap(pid);
    assert!(still, "the survivor ran when the outcome was recorded");
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    assert_eq!(
        remaining(&report["intent"]["observation"], "process")["pid"],
        pid,
        "the foreground identity, recorded before the capture and read live, is what remains: {report}"
    );
    assert_eq!(
        discharged_by(&intent, "receipt-read"),
        vec![json!({"kind": "receipt"})],
        "{intent}"
    );
    assert_eq!(runner.fleet()["lanes"][0]["status"], "preparing");
}

/// The receipt names the pane the opening recorded, so the adoption's key
/// equals the recorded one. The recorded pane keeps standing through the
/// adoption and passes to the lane record at publication; it is never
/// discharged `adopted`.
#[test]
fn an_adoption_keeps_the_recorded_pane_standing_under_its_own_key() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.verify = Some(2);
    runner.init_fleet();
    let pane = server.open_stub(
        "KEN-M",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    let pid = server.pane_pid(&pane);
    plant_receipt(&runner, "launch-session:KEN-M:1-1", &pane, pid);
    let mut phase = opening_phase(&server, now_ms(), Some(&pane));
    phase["asked"] = json!(true);
    let mut fleet = lane_fleet(
        &runner,
        "launch-session",
        "preparing",
        Value::Null,
        Some(phase),
    );
    fleet["intents"][0]["obligations"] = json!({
        "standing": [
            {"kind": "receipt", "role": "harness"},
            {"kind": "pane", "pane": pane, "server": server.pid, "server_start": server.start, "role": "harness"},
        ],
        "discharged": [],
    });
    runner.write_fleet(&fleet);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["launch"]["pane"], pane);
    let intent = runner.fleet()["intents"][0].clone();
    assert!(
        discharged_by(&intent, "adopted").is_empty(),
        "the same-key pane is never discharged as adopted: {intent}"
    );
    assert_eq!(
        discharged_by(&intent, "published")
            .iter()
            .filter(|o| o["kind"] == "pane")
            .count(),
        1,
        "the recorded pane passed to the lane record at publication: {intent}"
    );
    assert!(server.panes().contains(&pane), "the pane stands");
}

/// The dead-receipt row with the pane the opening recorded, as
/// `open_window` writes it before the line is typed, and the pane's close
/// refused by the host. The adoption keeps that pane standing, so a refused
/// close settles nothing: the launch is held, the pane stands, and the next
/// reconcile closes it.
#[test]
fn a_dead_receipts_refused_close_holds_when_the_opening_recorded_its_pane() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.tools = Some(fixtures().join("tmux-fail"));
    runner.env = vec![
        ("TMUX_REAL".to_owned(), which_tmux()),
        ("TMUX_FAIL_VERB".to_owned(), "kill-pane".to_owned()),
    ];
    runner.init_fleet();
    let pane = server.open_stub(
        "KEN-M",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    plant_receipt(&runner, "launch-session:KEN-M:1-1", &pane, GONE_PID as u32);
    let mut phase = opening_phase(&server, now_ms(), Some(&pane));
    phase["asked"] = json!(true);
    let mut fleet = lane_fleet(
        &runner,
        "launch-session",
        "preparing",
        Value::Null,
        Some(phase),
    );
    fleet["intents"][0]["obligations"] = json!({
        "standing": [
            {"kind": "receipt", "role": "harness"},
            {"kind": "pane", "pane": pane, "server": server.pid, "server_start": server.start, "role": "harness"},
        ],
        "discharged": [],
    });
    runner.write_fleet(&fleet);
    let report = runner.reconcile_one();
    assert_eq!(
        report["intent"]["outcome"], "unconfirmed",
        "a refused close settles nothing: {report}"
    );
    assert_eq!(
        remaining(&report["intent"]["observation"], "pane")["pane"],
        pane
    );
    assert!(server.panes().contains(&pane), "the pane stands");
    runner.tools = None;
    runner.env.clear();
    let again = runner.reconcile_one();
    assert_eq!(again["intent"]["outcome"], "failed", "{again}");
    assert!(
        !server.panes().contains(&pane),
        "the host answering, the pane is closed"
    );
}

/// The replacement foreground read in the recorded pane on a close whose
/// recorded identity is gone is written as an obligation before the stop
/// that follows, on the first run and on a signalled retry alike. A `kill`
/// that holds the first signal lets the row read the record at the stop's
/// wait: the replacement stands and `signalled` is recorded.
#[test]
fn a_replacement_foreground_is_recorded_before_the_stop_that_follows_it() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let pane = server.open_stub(
        "KEN-H",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    let foreground = server.pane_pid(&pane);
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane(
        "KEN-H",
        "running",
        &runner,
        json!({"pane": pane, "server": server.pid, "pid": GONE_PID, "start": "ticks:1"}),
    )]);
    runner.write_fleet(&fleet);
    let log = runner.state_dir().join("kill.log");
    let fifo = runner.state_dir().join("kill.fifo");
    mkfifo(&fifo);
    let log_s = log.display().to_string();
    let fifo_s = fifo.display().to_string();
    runner
        .env
        .push(("ORCH_LANE_CLOSE_SECS".to_owned(), "1".to_owned()));
    let child = runner.spawn_op_fleet(
        &terminal_close("KEN-H"),
        &[
            ("KILL_HOLD_LOG", log_s.as_str()),
            ("KILL_HOLD_FIFO", fifo_s.as_str()),
            ("ORCH_LANE_CLOSE_SECS", "1"),
        ],
        &fixtures().join("kill-hold"),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while std::fs::read_to_string(&log)
        .map(|t| t.is_empty())
        .unwrap_or(true)
    {
        assert!(Instant::now() < deadline, "the stop never signalled");
        std::thread::sleep(Duration::from_millis(20));
    }
    // At the stop's wait, with its first signal acknowledged: the
    // replacement identity stands in the record and the signal is recorded.
    let held = runner.fleet()["intents"][0].clone();
    assert_eq!(held["obligations"]["signalled"], true, "{held}");
    assert!(
        held["obligations"]["standing"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["kind"] == "process" && o["pid"] == foreground),
        "the replacement foreground is written before its stop: {held}"
    );
    release_hold(&fifo, Duration::from_secs(10), || {
        runner.fleet().to_string()
    });
    let out = child.wait_with_output().unwrap();
    let first = effect_report(&out);
    assert_eq!(first["intent"]["outcome"], "unconfirmed", "{first}");
    assert_eq!(first["intent"]["observation"]["timeout_pid"], foreground);
    assert!(live(foreground), "the held kill signalled nothing");
    // The signalled retry: the same replacement, already recorded, stands
    // through another held stop; nothing is lost and nothing refuses.
    runner.tools = Some(fixtures().join("kill-noop"));
    let again = effect_report(&runner.op_fleet(&terminal_close("KEN-H")));
    assert_eq!(again["intent"]["outcome"], "unconfirmed", "{again}");
    let retried = runner.fleet()["intents"][0].clone();
    assert_eq!(retried["obligations"]["signalled"], true);
    assert!(
        retried["obligations"]["standing"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["kind"] == "process" && o["pid"] == foreground),
        "{retried}"
    );
    // The host's own kill: the close completes.
    runner.tools = None;
    let closed = effect_report(&runner.op_fleet(&terminal_close("KEN-H")));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert!(!live(foreground));
}

/// A receipted survivor stands on the reconcile that reads it live, and the
/// next reconcile, reading its own recorded pid gone, settles the launch.
/// The pid is read by its own key on every route, not only the phase's
/// identity.
#[test]
fn a_receipted_survivor_read_gone_on_a_later_reconcile_settles_the_launch() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (pane, pid) = survivor(&server, &runner);
    plant_receipt(&runner, "launch-session:KEN-M:1-1", &pane, pid);
    let mut fleet = lane_fleet(
        &runner,
        "launch-session",
        "preparing",
        Value::Null,
        Some(phase("window-opened", &server, &pane, now_ms(), None)),
    );
    fleet["intents"][0]["obligations"] = json!({
        "standing": [
            {"kind": "receipt", "role": "harness"},
            {"kind": "pane", "pane": pane, "server": server.pid, "server_start": server.start, "role": "harness"},
        ],
        "discharged": [],
    });
    let view = std::fs::canonicalize(runner.state_dir())
        .unwrap()
        .join("scratch/lane-mail/KEN-M/seat-views");
    std::fs::create_dir_all(&view).unwrap();
    fleet["intents"][0]["seat_view"] = json!(view);
    runner.write_fleet(&fleet);
    assert!(
        tmux(&server.socket, &["kill-pane", "-t", &pane])
            .status
            .success()
    );
    let first = runner.reconcile_one();
    assert_eq!(
        first["intent"]["outcome"], "unconfirmed",
        "the receipted survivor stands: {first}"
    );
    assert!(view.is_dir(), "the live survivor still holds the view");
    reap(pid);
    let second = runner.reconcile_one();
    assert_eq!(
        second["intent"]["outcome"], "failed",
        "the acquired pid read gone settles the launch: {second}"
    );
    assert!(
        !view.exists(),
        "terminal reconcile removes the recorded backing"
    );
}

/// A lane whose recorded server start differs from the ambient server's is
/// a reused pid, not this lane's server; the close reads the pane gone with
/// it and kills nothing live.
#[test]
fn a_lane_close_leaves_a_pane_on_a_different_server_identity() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let pane = server.open_idle("KEN-V", runner.state_dir());
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane(
        "KEN-V",
        "running",
        &runner,
        json!({
            "pane": pane,
            "server": server.pid,
            "server_start": server.start - 1,
            "pid": null,
            "start": null,
        }),
    )]);
    runner.write_fleet(&fleet);
    let report = effect_report(&runner.op_fleet(&terminal_close("KEN-V")));
    assert!(
        server.panes().contains(&pane),
        "the pane on a different server start was killed: {report}"
    );
}

/// An unreadable worktree root is no proof of absence, so the validation
/// stop stays owed and the close holds, never confirming over runs it could
/// not read.
#[test]
fn a_close_whose_validation_root_is_unreadable_holds_the_validation_owed() {
    use std::os::unix::fs::PermissionsExt;
    for prior_ask in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let parent = runner.state_dir().join("locked");
        let root = parent.join("worktree");
        std::fs::create_dir_all(&root).unwrap();
        let mut fleet = runner.fleet();
        let mut row = lane("KEN-V", "running", &runner, Value::Null);
        row["mail_root"] = json!(root.display().to_string());
        if prior_ask {
            let writer = Owned::sleep();
            row["launch"] = json!({"pid": writer.pid(), "start": writer.start()});
            drop(writer);
            let mut intent = lane_intent("close-resources", "KEN-V", "unconfirmed", None);
            intent["close"] =
                json!({"ground": "terminal", "verdict": "completed", "source": "test"});
            intent["observation"] = json!({
                "ask": "held-ask", "cause": "ask-unanswered", "validate": "stop-failed"
            });
            fleet["intents"] = json!([intent]);
        }
        fleet["lanes"] = json!([row]);
        runner.write_fleet(&fleet);
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unread = std::fs::metadata(&root).is_err();
        let report = effect_report(&runner.op_fleet(&terminal_close("KEN-V")));
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(unread, "the probe's parent is unreadable");
        assert_eq!(
            report["intent"]["outcome"], "unconfirmed",
            "an unreadable worktree holds the validation owed: {report}"
        );
        assert_eq!(
            report["intent"]["observation"]["validate"], "stop-failed",
            "{report}"
        );
        if prior_ask {
            let observation = &report["intent"]["observation"];
            assert!(observation["ask"].is_null(), "{report}");
            assert!(observation["close_failures"]["ask"].is_null(), "{report}");
            assert_ne!(observation["cause"], "ask-unanswered", "{report}");
        }
    }
}

fn write_copilot_survivor(path: &Path, body: &str) {
    // A legacy Copilot launch still exercises the unconfined pane path.
    write_executable(
        path,
        format!(
            r#"#!/bin/bash
if [ "${{1:-}} ${{2:-}}" = '--no-auto-update --help' ]; then
  printf '%s\n' '  --resume <id>'
  exit 0
fi
{body}"#
        ),
    );
}

/// A Copilot CLI lane's launch world for a row whose harness must outlive
/// its killed pane: only an unconfined harness can, since a confined one
/// ends with its wrapper. The account with its lane-mail hooks, hooks
/// switched off by no layer, a hangup-ignoring stub named `copilot`, the
/// checkout's origin; the environment the launch runs under.
fn copilot_survivor(
    dir: &Path,
    runner: &Runner,
    tools: &Path,
    item: &str,
) -> (Value, Vec<(String, String)>) {
    let account = dir.join("copilot-account");
    plant_copilot_hooks(&account.join("hooks"));
    plant_hooks_off(tools, json!({"stdout": r#"{"switched_off_by": null}"#}));
    let bin = dir.join("copilot-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let survivor = std::fs::read_to_string(stub("stub-survivor")).unwrap();
    let body = survivor
        .strip_prefix("#!/bin/bash\n")
        .expect("the survivor fixture runs under Bash");
    write_copilot_survivor(&bin.join("copilot"), body);
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    fleet_origin(&[runner.state_dir()]);
    let mut request = launch_request(item, runner.state_dir());
    request["harness"] = json!("copilot");
    request["account"] = json!(account.display().to_string());
    let env = vec![
        (
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!("copilot={}", bin.join("copilot").display()),
        ),
        ("HOME".to_owned(), home.display().to_string()),
    ];
    (request, env)
}

/// A `send_line` reply reported failed may have run the line, which writes
/// the receipt and execs the harness. The pane is closed and the receipt
/// read, not assumed absent, so a live registered pid stands and the launch
/// holds rather than settling `failed` over a running harness.
/// A Copilot CLI lane's, whose harness runs unconfined and can outlive its
/// pane.
#[test]
fn a_send_reply_reported_failed_that_ran_the_line_reads_the_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-survivor");
    runner.verify = Some(1);
    runner.init_fleet();
    let tools = dir.path().join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    let copy = runner.state_dir().join("receipt-copy");
    let shim = tools.join("tmux");
    write_executable(
        &shim,
        format!(
            "#!/bin/bash\nsk=; en=; kp=\nfor a in \"$@\"; do\n  [ \"$a\" = send-keys ] && sk=1\n  [ \"$a\" = Enter ] && en=1\n  [ \"$a\" = kill-pane ] && kp=1\ndone\nif [ -n \"$sk\" ] && [ -n \"$en\" ]; then {real} \"$@\"; echo 'tmux: timed out' >&2; exit 1; fi\nif [ -n \"$kp\" ]; then sleep 2; cat {state}/intents/*.pane > {copy} 2>/dev/null; fi\nexec {real} \"$@\"\n",
            real = which_tmux(),
            state = runner.state_dir().display(),
            copy = copy.display(),
        ),
    );
    runner.tools = Some(tools.clone());
    let (request, env) = copilot_survivor(dir.path(), &runner, &tools, "KEN-2138");
    let env: Vec<(&str, &str)> = env.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
    let report = effect_report(&runner.op_fleet_env(&request, &env));
    let receipt: Value =
        serde_json::from_str(&std::fs::read_to_string(&copy).unwrap_or_else(|_| "null".to_owned()))
            .unwrap_or(Value::Null);
    let pid = receipt["pid"].as_u64().map(|p| p as u32);
    let survivor = pid.is_some_and(live);
    if let Some(pid) = pid {
        reap(pid);
    }
    assert!(
        !(report["intent"]["outcome"] == "failed" && survivor),
        "a terminal failure over a receipted live process: {report}"
    );
    assert_eq!(
        report["intent"]["outcome"], "unconfirmed",
        "the receipt is read and its live pid stands: {report}"
    );
}

/// A wake the lane's writer replaced is no longer named by the lane, but
/// the close intent recorded it. The repeated close stops the recorded wake
/// as well as the lane's current one, and confirms only once both are gone.
#[test]
fn a_close_stops_a_recorded_wake_the_lane_no_longer_names() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let old_wake = Owned::sleep();
    let new_wake = Owned::sleep();
    let mut fleet = runner.fleet();
    let mut row = lane("KEN-W", "running", &runner, Value::Null);
    row["wake"] = json!({"pid": old_wake.pid(), "start": old_wake.start()});
    fleet["lanes"] = json!([row]);
    // The close intent's set already recorded the first wake (its bootstrap at
    // a first run), and nothing else; the close itself never ran.
    fleet["intents"] = json!([{
        "id": "close-resources:KEN-W:1-1", "op": "close-resources", "target": "KEN-W", "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed",
        "lane_since": "2026-01-29T15:20:00Z",
        "observation": {"identity": "none", "wake": "live", "cause": "wake-timeout"},
        "obligations": {"standing": [
            {"kind": "process", "pid": old_wake.pid(), "start": old_wake.start(), "role": "auxiliary"},
        ], "discharged": [], "signalled": true},
        "lane_obligations": {"standing": [{"kind": "validation"}]},
    }]);
    // The lane's writer replaced the wake since.
    fleet["lanes"][0]["wake"] = json!({"pid": new_wake.pid(), "start": new_wake.start()});
    runner.write_fleet(&fleet);
    let report = effect_report(&runner.op_fleet(&terminal_close("KEN-W")));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(!live(new_wake.pid()), "the lane's current wake was stopped");
    assert!(
        !live(old_wake.pid()),
        "the recorded wake the lane no longer names was stopped too: {report}"
    );
}

/// A replacement foreground the close acquired whose pane is since gone is
/// read by its own key on the next reconcile, not through the lane's launch
/// identity: live it holds the close, gone it settles.
#[test]
fn a_replacement_foreground_whose_pane_is_gone_is_read_by_its_own_key() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let foreground = Owned::sleep();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane("KEN-F", "running", &runner, Value::Null)]);
    // The close recorded the replacement foreground it read in the pane; the
    // pane is gone since and the lane names no launch identity.
    fleet["intents"] = json!([{
        "id": "close-resources:KEN-F:1-1", "op": "close-resources", "target": "KEN-F", "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed",
        "lane_since": "2026-01-29T15:20:00Z",
        "observation": {"identity": "none", "stop": "pane-foreground"},
        "obligations": {"standing": [
            {"kind": "process", "pid": foreground.pid(), "start": foreground.start(), "role": "harness"},
        ], "discharged": [], "signalled": true}, "lane_obligations": {"discharged": [{"obligation": {"kind": "validation"}, "by": "validation-stopped"}]},
    }]);
    runner.write_fleet(&fleet);
    let held = runner.reconcile_one();
    assert_eq!(
        held["intent"]["outcome"], "unconfirmed",
        "the live foreground holds: {held}"
    );
    assert_eq!(
        remaining(&held["intent"]["observation"], "process")["pid"],
        foreground.pid()
    );
    reap(foreground.pid());
    let settled = runner.reconcile_one();
    assert_eq!(
        settled["intent"]["outcome"], "confirmed",
        "the foreground read gone by its own key settles the close: {settled}"
    );
}

// ---------------------------------------------------------------------------
// The moved lane. A close acts only on its own recorded set, never the
// session a relaunch moved the lane under.
// ---------------------------------------------------------------------------

/// The store judges a moved lane by the intent's recorded keys, never the
/// stamp alone. The same moved lane under a later `session_since` and under
/// the close's own (the released launcher writes whole seconds, so a
/// relaunch can carry the intent's stamp with new launch keys), read by the
/// reconcile alone after the recorded wake ended: the close's recorded set
/// is all discharged, so the reconcile settles by that set, closes
/// `intent-stale`, never holds `stop: pending` on the new session's live
/// harness, and the new lane stays `running` with its replacement launch.
#[test]
fn a_moved_lane_close_settles_by_its_recorded_set() {
    for (session_since, stamp) in [
        ("2026-01-29T16:00:00Z", "a later stamp"),
        ("2026-01-29T15:20:00Z", "the close's own stamp"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let old_wake = Owned::sleep();
        let new_harness = Owned::sleep();
        let new_pane = server.open_idle("KEN-M", runner.state_dir());
        let mut fleet = runner.fleet();
        let mut row = lane(
            "KEN-M",
            "running",
            &runner,
            json!({
                "pane": new_pane, "server": server.pid, "server_start": server.start,
                "pid": new_harness.pid(), "start": new_harness.start(),
            }),
        );
        row["session_since"] = json!(session_since);
        fleet["lanes"] = json!([row]);
        fleet["intents"] = json!([{
            "id": "close-resources:KEN-M:1-1", "op": "close-resources", "target": "KEN-M", "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed",
            "lane_since": "2026-01-29T15:20:00Z",
            "observation": {"identity": "stopped", "wake": "live", "cause": "wake-timeout"},
            "obligations": {"standing": [
                {"kind": "process", "pid": old_wake.pid(), "start": old_wake.start(), "role": "auxiliary"},
            ], "discharged": [],
            "signalled": true}, "lane_obligations": {"discharged": [{"obligation": {"kind": "validation"}, "by": "validation-stopped"}]},
        }]);
        runner.write_fleet(&fleet);
        let old_pid = old_wake.pid();
        reap(old_pid);
        let report = runner.reconcile_one();
        assert_ne!(
            report["intent"]["observation"]["stop"], "pending",
            "{stamp}: the reconcile held the old close on the new session's live harness: {report}"
        );
        assert_eq!(
            report["intent"]["outcome"], "confirmed",
            "{stamp}: the recorded set is gone, so the moved close settles for its own set: {report}"
        );
        assert_eq!(
            report["intent"]["reconciled"], "intent-stale",
            "{stamp}: the store judged the lane moved by its keys: {report}"
        );
        assert!(
            live(new_harness.pid()),
            "{stamp}: the new session's harness stands"
        );
        let after = runner.fleet();
        assert_eq!(
            after["lanes"][0]["status"], "running",
            "{stamp}: the new lane is live and outside the close set: {report}"
        );
        assert_eq!(
            after["lanes"][0]["launch"]["pid"],
            new_harness.pid(),
            "{stamp}: the lane keeps its replacement launch"
        );
    }
}

/// A running lane whose harness is `harness`, an open, signalled close of
/// it holding that harness, and a closed transfer owing its notice.
fn held_close_with_an_owed_notice(runner: &Runner, harness: &Owned) {
    let mut fleet = runner.fleet();
    let mut row = lane(
        "KEN-M",
        "running",
        runner,
        json!({"pid": harness.pid(), "start": harness.start()}),
    );
    row["session_since"] = json!("2026-01-29T15:20:00Z");
    let owed = "orch-runtime: job-launch-failed op=request-transfer intent=request-transfer:overseer:3:1-1 outcome=failed";
    fleet["lanes"] = json!([row]);
    fleet["intents"] = json!([
        {
            "id": "close-resources:KEN-M:1-1", "op": "close-resources", "target": "KEN-M",
            "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed",
            "lane_since": "2026-01-29T15:20:00Z",
            "observation": {"identity": "live", "timeout_pid": harness.pid()},
            "obligations": {"standing": [
                {"kind": "process", "pid": harness.pid(), "start": harness.start(), "role": "harness", "harness": "claude"},
            ], "discharged": [],
            "signalled": true, "revision": 2}, "lane_obligations": {"discharged": [{"obligation": {"kind": "validation"}, "by": "validation-stopped"}]},
        },
        {
            "id": "request-transfer:overseer:3:1-1", "op": "request-transfer", "target": "overseer:3",
            "created_at": "2026-01-29T15:20:00Z",
            "completed_at": "2026-01-29T15:21:00Z", "outcome": "failed",
            "observation": {"retired": false, "note": "job-launch-failed"},
            "notice": {"key": "job-launch-failed", "text": owed, "owner": "owed"},
            "obligations": {"standing": [], "discharged": [], "revision": 1}
        }
    ]);
    runner.write_fleet(&fleet);
}

/// A reconcile with two open intents, one of a close whose lane row is
/// gone, reconciles the other and reports the refused one by its cause,
/// `lane-missing`, under `refused`; the verb succeeds and the refused
/// intent stands as it was for the next reconcile.
#[test]
fn a_reconcile_reports_a_refused_intent_and_reconciles_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let harness = Owned::sleep();
    held_close_with_an_owed_notice(&runner, &harness);
    let mut fleet = runner.fleet();
    let gone = json!({
        "id": "close-resources:KEN-GONE:1-1", "op": "close-resources",
        "target": "KEN-GONE", "created_at": "2026-01-29T15:20:00Z",
        "outcome": "unconfirmed", "lane_since": "2026-01-29T15:20:00Z",
        "obligations": {"standing": [], "discharged": [], "signalled": false, "revision": 1}
    });
    fleet["intents"]
        .as_array_mut()
        .unwrap()
        .insert(0, gone.clone());
    runner.write_fleet(&fleet);
    let out = runner.run(&["reconcile", "--fleet"]);
    let answer = reply(&out);
    assert!(
        answer["ok"].as_bool().unwrap_or(false),
        "one refused intent never fails the verb: {}",
        stderr(&out)
    );
    let refused = answer["result"]["refused"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(refused.len(), 1, "{answer}");
    assert_eq!(refused[0]["intent"], "close-resources:KEN-GONE:1-1");
    assert_eq!(refused[0]["refusal"], "lane-missing", "{answer}");
    let reconciled = answer["result"]["reconciled"].as_array().unwrap();
    assert_eq!(reconciled.len(), 1, "the other intent reconciled: {answer}");
    assert_eq!(
        reconciled[0]["report"]["intent"]["id"],
        "close-resources:KEN-M:1-1"
    );
    let after = runner.fleet();
    assert_eq!(
        after["intents"][0], gone,
        "the refused intent stands as it was"
    );
    assert!(live(harness.pid()));
}

/// A moved lane whose close never signalled: before any signal the close
/// refuses `lane-moved` with no effect, the new session untouched.
#[test]
fn a_moved_lane_close_before_any_signal_refuses_with_no_effect() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let new_harness = Owned::sleep();
    let new_pane = server.open_idle("KEN-M", runner.state_dir());
    let mut fleet = runner.fleet();
    let mut row = lane(
        "KEN-M",
        "running",
        &runner,
        json!({
            "pane": new_pane, "server": server.pid, "server_start": server.start,
            "pid": new_harness.pid(), "start": new_harness.start(),
        }),
    );
    row["session_since"] = json!("2026-01-29T16:00:00Z");
    fleet["lanes"] = json!([row]);
    fleet["intents"] = json!([{
        "id": "close-resources:KEN-M:1-1", "op": "close-resources", "target": "KEN-M", "created_at": "2026-01-29T15:20:00Z", "outcome": "not-started",
        "lane_since": "2026-01-29T15:20:00Z",
        "obligations": {"standing": [], "discharged": [], "signalled": false},
    }]);
    runner.write_fleet(&fleet);
    let report = effect_report(&runner.op_fleet(&terminal_close("KEN-M")));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["cause"], "lane-moved",
        "{report}"
    );
    assert!(
        live(new_harness.pid()),
        "nothing of the new session was signalled"
    );
    assert!(server.panes().contains(&new_pane), "the new window stands");
}

/// A moved lane's signalled close retries on its own recorded set. The
/// repeated close and the reconcile leave the new session's harness and
/// window untouched and stop the earlier recorded wake by its own token, so
/// the intent settles instead of standing read-only for good.
#[test]
fn a_moved_lanes_old_live_wake_is_stopped_by_its_own_set_on_the_retry() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let old_wake = Owned::sleep();
    let new_harness = Owned::sleep();
    let new_pane = server.open_idle("KEN-M", runner.state_dir());
    let mut fleet = runner.fleet();
    let mut row = lane(
        "KEN-M",
        "running",
        &runner,
        json!({
            "pane": new_pane, "server": server.pid, "server_start": server.start,
            "pid": new_harness.pid(), "start": new_harness.start(),
        }),
    );
    row["session_since"] = json!("2026-01-29T16:00:00Z");
    fleet["lanes"] = json!([row]);
    fleet["intents"] = json!([{
        "id": "close-resources:KEN-M:1-1", "op": "close-resources", "target": "KEN-M", "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed",
        "lane_since": "2026-01-29T15:20:00Z",
        "observation": {"identity": "stopped", "wake": "live", "cause": "wake-timeout"},
        "obligations": {"standing": [
            {"kind": "process", "pid": old_wake.pid(), "start": old_wake.start(), "role": "auxiliary"},
        ], "discharged": [],
        "signalled": true}, "lane_obligations": {"discharged": [{"obligation": {"kind": "validation"}, "by": "validation-stopped"}]},
    }]);
    runner.write_fleet(&fleet);
    let report = effect_report(&runner.op_fleet(&terminal_close("KEN-M")));
    assert_ne!(
        report["intent"]["observation"]["stop"], "pending",
        "the moved close holds no stop on the new session: {report}"
    );
    assert!(
        live(new_harness.pid()),
        "the new session's harness was stopped: {report}"
    );
    assert!(
        server.panes().contains(&new_pane),
        "the new session's window was closed: {report}"
    );
    assert_eq!(runner.fleet()["lanes"][0]["status"], "running");
    assert!(
        !live(old_wake.pid()),
        "the old recorded wake is stopped by the retry on the intent's own set: {report}"
    );
    assert_eq!(
        report["intent"]["outcome"], "confirmed",
        "the old set settles once its wake is stopped: {report}"
    );
    assert_eq!(report["intent"]["reconciled"], "intent-stale", "{report}");
    assert!(
        discharged_by(&report["intent"], "stopped")
            .iter()
            .any(|o| o["pid"] == old_wake.pid()),
        "stopped by its own token: {report}"
    );
}

/// A signalled close owing its validation stop under a lane that moved
/// releases that obligation `lane-moved`, since the worktree's runs belong
/// to the session that now holds the lane; the close settles, the new
/// session untouched, the lane left as found.
#[test]
fn a_moved_close_owing_its_validation_releases_it_lane_moved() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let new_harness = Owned::sleep();
    let new_pane = server.open_idle("KEN-M", runner.state_dir());
    let mut fleet = runner.fleet();
    let mut row = lane(
        "KEN-M",
        "running",
        &runner,
        json!({
            "pane": new_pane, "server": server.pid, "server_start": server.start,
            "pid": new_harness.pid(), "start": new_harness.start(),
        }),
    );
    row["session_since"] = json!("2026-01-29T16:00:00Z");
    fleet["lanes"] = json!([row]);
    fleet["intents"] = json!([{
        "id": "close-resources:KEN-M:1-1", "op": "close-resources", "target": "KEN-M", "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed",
        "lane_since": "2026-01-29T15:20:00Z",
        "observation": {"identity": "stopped", "validate": "stop-failed", "cause": "runner-refused"},
        "obligations": {"standing": [], "discharged": [], "signalled": true},
        "lane_obligations": {"standing": [{"kind": "validation"}]},
    }]);
    runner.write_fleet(&fleet);
    let report = effect_report(&runner.op_fleet(&terminal_close("KEN-M")));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(
        lane_discharged_by(&report["intent"], "lane-moved")
            .iter()
            .any(|o| o["kind"] == "validation"),
        "the owed validation is released to the session holding the lane: {report}"
    );
    assert_eq!(report["intent"]["reconciled"], "intent-stale", "{report}");
    assert!(live(new_harness.pid()), "the new session stands");
    assert!(server.panes().contains(&new_pane), "the new window stands");
    assert_eq!(runner.fleet()["lanes"][0]["status"], "running");
}

/// A signalled close holding its own recorded harness (a stop that read
/// unreadable after its signal) under a lane that moved signals that
/// harness again through its own token on the repeat; the new session is
/// never named.
#[test]
fn a_moved_close_stops_its_own_recorded_harness_by_token_on_the_repeat() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let old_harness = Owned::sleep();
    let new_harness = Owned::sleep();
    let new_pane = server.open_idle("KEN-M", runner.state_dir());
    let mut fleet = runner.fleet();
    let mut row = lane(
        "KEN-M",
        "running",
        &runner,
        json!({
            "pane": new_pane, "server": server.pid, "server_start": server.start,
            "pid": new_harness.pid(), "start": new_harness.start(),
        }),
    );
    row["session_since"] = json!("2026-01-29T16:00:00Z");
    fleet["lanes"] = json!([row]);
    fleet["intents"] = json!([{
        "id": "close-resources:KEN-M:1-1", "op": "close-resources", "target": "KEN-M", "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed",
        "lane_since": "2026-01-29T15:20:00Z",
        "observation": {"identity": "unreadable", "pid": old_harness.pid(), "cause": "ps-failed"},
        "obligations": {"standing": [
            {"kind": "process", "pid": old_harness.pid(), "start": old_harness.start(), "role": "harness"},
        ], "discharged": [],
        "signalled": true}, "lane_obligations": {"discharged": [{"obligation": {"kind": "validation"}, "by": "validation-stopped"}]},
    }]);
    runner.write_fleet(&fleet);
    let report = effect_report(&runner.op_fleet(&terminal_close("KEN-M")));
    assert!(live(new_harness.pid()), "the new session stands: {report}");
    assert!(server.panes().contains(&new_pane), "the new window stands");
    assert!(
        !live(old_harness.pid()),
        "the close's own recorded harness is signalled again by its token: {report}"
    );
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(
        discharged_by(&report["intent"], "stopped")
            .iter()
            .any(|o| o["pid"] == old_harness.pid()),
        "{report}"
    );
    assert_eq!(runner.fleet()["lanes"][0]["status"], "running");
}

/// A held close whose lane the released launcher relaunched with another
/// harness stops its own recorded root by token and the root's descendants
/// named by the harness kind the set recorded at its bootstrap, never by
/// the relaunched session's harness. The recorded root is a bash holding a
/// child named `claude`; the lane now says `codex`. Both are stopped,
/// nothing of the new session is. A set that recorded no kind (the control)
/// stops the root alone and leaves the descendant, never signalling by the
/// new session's name.
#[test]
fn a_moved_close_stops_the_old_roots_descendants_by_the_recorded_harness() {
    for (recorded_kind, descendant_after) in [(Some("claude"), "gone"), (None, "alive")] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        // The recorded root: a bash whose child is a sleeper named `claude`,
        // so the kernel names it as the recorded harness's own process.
        let claude = named_sleep(dir.path(), "claude");
        let pidfile = dir.path().join("descendant");
        let mut root = std::process::Command::new("bash")
            .arg("-c")
            .arg("\"$0\" 30 & echo $! > \"$1\"; wait")
            .arg(&claude)
            .arg(&pidfile)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let descendant: u32 = loop {
            if let Ok(text) = std::fs::read_to_string(&pidfile)
                && let Ok(pid) = text.trim().parse()
            {
                break pid;
            }
            assert!(
                Instant::now() < deadline,
                "the descendant never wrote its pid"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        let root_pid = root.id();
        let root_start = start_of(root_pid);
        let new_harness = Owned::sleep();
        let new_pane = server.open_idle("KEN-M", runner.state_dir());
        let mut fleet = runner.fleet();
        let mut row = lane(
            "KEN-M",
            "running",
            &runner,
            json!({
                "pane": new_pane, "server": server.pid, "server_start": server.start,
                "pid": new_harness.pid(), "start": new_harness.start(),
            }),
        );
        row["harness"] = json!("codex");
        row["session_since"] = json!("2026-01-29T16:00:00Z");
        fleet["lanes"] = json!([row]);
        let mut held =
            json!({"kind": "process", "pid": root_pid, "start": root_start, "role": "harness"});
        if let Some(kind) = recorded_kind {
            held["harness"] = json!(kind);
        }
        fleet["intents"] = json!([{
            "id": "close-resources:KEN-M:1-1", "op": "close-resources", "target": "KEN-M", "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed",
            "lane_since": "2026-01-29T15:20:00Z",
            "observation": {"identity": "unreadable", "pid": root_pid, "cause": "ps-failed"},
            "obligations": {"standing": [held],
                "discharged": [],
                "signalled": true}, "lane_obligations": {"discharged": [{"obligation": {"kind": "validation"}, "by": "validation-stopped"}]},
        }]);
        runner.write_fleet(&fleet);
        let report = effect_report(&runner.op_fleet(&terminal_close("KEN-M")));
        let _ = root.wait();
        let settled = Instant::now() + Duration::from_secs(5);
        while live(descendant) && descendant_after == "gone" && Instant::now() < settled {
            std::thread::sleep(Duration::from_millis(20));
        }
        let descendant_state = if live(descendant) { "alive" } else { "gone" };
        if live(descendant) {
            let _ = std::process::Command::new("kill")
                .args(["-KILL", &descendant.to_string()])
                .status();
        }
        assert!(live(new_harness.pid()), "the new session stands: {report}");
        assert!(server.panes().contains(&new_pane), "the new window stands");
        assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
        assert!(
            discharged_by(&report["intent"], "stopped")
                .iter()
                .any(|o| o["pid"] == root_pid),
            "the recorded root is stopped by its token: {report}"
        );
        assert_eq!(
            descendant_state, descendant_after,
            "recorded kind {recorded_kind:?}: the root's own descendant named by the recorded harness: {report}"
        );
        assert_eq!(runner.fleet()["lanes"][0]["status"], "running");
    }
}

/// One repeated close request, its reconcile and the stop it reruns,
/// records one stale reading of a reused pid, never two; the next request's
/// reading is the second, which settles the identity, the reused pid never
/// signalled.
#[test]
fn one_repeated_close_request_counts_one_stale_reading() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let held = Owned::sleep();
    let mut fleet = lane_fleet(&runner, "close-resources", "running", Value::Null, None);
    fleet["intents"][0]["outcome"] = json!("unconfirmed");
    fleet["intents"][0]["obligations"] = json!({
        "standing": [{"kind": "process", "pid": held.pid(), "start": "ticks:0", "role": "harness"}],
        "discharged": [],
        "signalled": true,
    });
    fleet["intents"][0]["lane_obligations"] = json!({
        "discharged": [{"obligation": {"kind": "validation"}, "by": "validation-stopped"}],
    });
    runner.write_fleet(&fleet);
    let key = format!("{}:ticks:0", held.pid());
    let once = effect_report(&runner.op_fleet(&terminal_close("KEN-M")));
    assert_eq!(once["intent"]["outcome"], "unconfirmed", "{once}");
    assert_eq!(
        runner.fleet()["intents"][0]["obligations"]["stale"][&key],
        1,
        "one request, one reading: {once}"
    );
    assert!(live(held.pid()), "the reused pid was never signalled");
    let again = effect_report(&runner.op_fleet(&terminal_close("KEN-M")));
    assert_eq!(again["intent"]["outcome"], "confirmed", "{again}");
    assert_eq!(
        discharged_by(&again["intent"], "stale-readings:2").len(),
        1,
        "the next request's reading settles it: {again}"
    );
    assert!(live(held.pid()), "the reused pid was never signalled");
}

/// A wake the lane's writer replaced with none still has a stop route. A
/// held, signalled close owing an owned live wake, the lane naming no wake
/// now, stops the recorded wake on the repeated close by sweeping the set,
/// not the lane's current wake.
#[test]
fn a_recorded_wake_the_lane_no_longer_names_at_all_is_still_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let wake = Owned::sleep();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane("KEN-M", "running", &runner, Value::Null)]);
    fleet["intents"] = json!([{
        "id": "close-resources:KEN-M:1-1", "op": "close-resources", "target": "KEN-M", "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed",
        "lane_since": "2026-01-29T15:20:00Z",
        "observation": {"identity": "none", "wake": "live", "cause": "wake-timeout"},
        "obligations": {"standing": [
            {"kind": "process", "pid": wake.pid(), "start": wake.start(), "role": "auxiliary"},
        ], "discharged": [],
        "signalled": true}, "lane_obligations": {"discharged": [{"obligation": {"kind": "validation"}, "by": "validation-stopped"}]},
    }]);
    runner.write_fleet(&fleet);
    let report = effect_report(&runner.op_fleet(&terminal_close("KEN-M")));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(
        !live(wake.pid()),
        "the recorded wake the lane no longer names was stopped: {report}"
    );
}

/// A recorded secondary identity whose pid another process now holds is
/// counted stale per recorded key on each reconcile and settles on the
/// second independent reading, with no signal to the reused pid.
#[test]
fn a_stale_secondary_identity_settles_on_the_second_independent_reading() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let held = Owned::sleep();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane("KEN-M", "running", &runner, Value::Null)]);
    fleet["intents"] = json!([{
        "id": "close-resources:KEN-M:1-1", "op": "close-resources", "target": "KEN-M", "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed",
        "lane_since": "2026-01-29T15:20:00Z",
        "observation": {"identity": "none", "stop": "pane-foreground"},
        "obligations": {"standing": [
            {"kind": "process", "pid": held.pid(), "start": "ticks:0", "role": "harness"},
        ], "discharged": [],
        "signalled": true}, "lane_obligations": {"discharged": [{"obligation": {"kind": "validation"}, "by": "validation-stopped"}]},
    }]);
    runner.write_fleet(&fleet);
    let first = runner.reconcile_one();
    assert_eq!(
        first["intent"]["outcome"], "unconfirmed",
        "one reading holds: {first}"
    );
    let second = runner.reconcile_one();
    assert_eq!(
        second["intent"]["outcome"], "confirmed",
        "the second independent stale reading settles the identity: {second}"
    );
    assert_eq!(
        discharged_by(&second["intent"], "stale-readings:2").len(),
        1,
        "settled by its stale count: {second}"
    );
    assert!(live(held.pid()), "the reused pid was never signalled");
}

/// `git args` in `cwd`, which must succeed; its stdout.
fn git(cwd: &Path, args: &[&str]) -> String {
    let out = program("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        cwd.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// The repository under `dir` every worktree row plants a linked worktree
/// in. `tmp/` is ignored, as this repository ignores it, so a lane mailbox
/// under it is invisible to `git status`. The repository is its own
/// `origin` with `origin/HEAD` on `main`: the worktree package's `remove`
/// reads that for its branch-deletion proof and refuses before anything is
/// removed where no default branch can be named.
fn repository_fixture(dir: &Path) -> PathBuf {
    let repo = dir.join("repo");
    git(dir, &["init", "-q", "-b", "main", "repo"]);
    seed_release_repository(&repo);
    repo
}

fn seed_release_repository(repo: &Path) {
    std::fs::write(repo.join(".gitignore"), "tmp/\n").unwrap();
    git(repo, &["add", ".gitignore"]);
    commit(repo, "init");
    let repo_s = repo.display().to_string();
    git(repo, &["remote", "add", "origin", &repo_s]);
    git(repo, &["fetch", "-q", "origin"]);
    git(repo, &["remote", "set-head", "origin", "main"]);
}

/// A repository under `dir` with one checked-out linked worktree on branch
/// `lane` at the same commit as `main`: (repository, worktree). The fixture
/// every worktree row plants and then varies. The linked worktree is
/// registered in the repository's `git worktree list`, which the package
/// reads from the main worktree the runtime runs it in; an unregistered
/// target it refuses.
fn worktree_fixture(dir: &Path) -> (PathBuf, PathBuf) {
    let repo = repository_fixture(dir);
    let wt = dir.join("wt");
    add_fixture_worktree(&repo, &wt);
    (repo, wt)
}

fn add_fixture_worktree(repo: &Path, wt: &Path) {
    git(
        repo,
        &[
            "worktree",
            "add",
            "-q",
            &wt.display().to_string(),
            "-b",
            "lane",
        ],
    );
    link_private_file(repo, wt);
}

fn use_native_relative_registration(repo: &Path, wt: &Path) {
    let repaired = program("git")
        .args([
            "worktree",
            "repair",
            "--relative-paths",
            wt.to_str().unwrap(),
        ])
        .current_dir(repo)
        .output()
        .unwrap();
    // Older Git keeps the valid absolute registration.
    if repaired.status.code() != Some(129) {
        assert!(repaired.status.success(), "{}", stderr(&repaired));
        let gitfile = std::fs::read_to_string(wt.join(".git")).unwrap();
        assert!(gitfile.starts_with("gitdir: ../"), "{gitfile}");
    }
}

/// A repository under `dir` with one linked worktree on branch `lane` as
/// the shipped cloud launcher makes a `claude-cloud` lane's
/// (it runs `worktree create <id> --no-checkout`), set up as
/// the package's `setup_app_worktree` does for a no-checkout create:
/// `extensions.worktreeConfig` on the repository, the index read from
/// `HEAD`, no file written, and the mark `kendex-worktree.checkoutMode
/// claim` in the worktree's own config.
fn claim_worktree_fixture(dir: &Path) -> (PathBuf, PathBuf) {
    let repo = repository_fixture(dir);
    let wt = dir.join("wt");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "--no-checkout",
            &wt.display().to_string(),
            "-b",
            "lane",
        ],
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

/// One commit of `repo`'s index as the fixture's author.
fn commit(repo: &Path, message: &str) {
    git(
        repo,
        &[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            message,
        ],
    );
}

/// A repository under `dir/name` with one committed file: the source a
/// row's superproject adds as a submodule.
fn submodule_source(dir: &Path, name: &str) -> PathBuf {
    let source = dir.join(name);
    git(dir, &["init", "-q", "-b", "main", name]);
    std::fs::write(source.join("tracked.txt"), "o\n").unwrap();
    git(&source, &["add", "tracked.txt"]);
    commit(&source, "base");
    source
}

/// Adds `source` to `repo`'s checked-out branch as the submodule `name`
/// and commits it, `ignore` written first as `submodule.<name>.ignore` in
/// the committed `.gitmodules`.
fn add_submodule(repo: &Path, source: &Path, name: &str, ignore: Option<&str>) {
    git(
        repo,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &source.display().to_string(),
            name,
        ],
    );
    if let Some(ignore) = ignore {
        let key = format!("submodule.{name}.ignore");
        git(repo, &["config", "-f", ".gitmodules", &key, ignore]);
    }
    git(repo, &["add", ".gitmodules", name]);
    commit(repo, "submodule");
}

/// Fast-forwards the fixture worktree's `lane` onto `main` after `main`
/// moved, `origin/main` with it (the package's branch-deletion proof reads
/// it); the worktree then holds `main`'s gitlinks, each uninitialized.
fn merge_main(repo: &Path, wt: &Path) {
    git(repo, &["fetch", "-q", "origin"]);
    git(wt, &["merge", "-q", "--ff-only", "main"]);
}

/// Initializes every submodule of `wt`, nested ones included, as a lane
/// that checked out a superproject does.
fn init_submodules(wt: &Path) {
    git(
        wt,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "-q",
            "--init",
            "--recursive",
        ],
    );
}

/// A commit made only inside `wt`'s initialized submodule `sub`, its
/// gitlink bump committed on `lane`, `main` fast-forwarded onto it and
/// `origin` fetched: the superproject reads merged and clean while the
/// commit's only copy is the worktree's module store. Returns the commit
/// and the store's path.
fn unpushed_submodule_commit(repo: &Path, wt: &Path) -> (String, PathBuf) {
    let sub = wt.join("sub");
    std::fs::write(sub.join("work.txt"), "w\n").unwrap();
    git(&sub, &["add", "work.txt"]);
    commit(&sub, "work");
    let work = git(&sub, &["rev-parse", "HEAD"]);
    let store = PathBuf::from(git(
        &sub,
        &["rev-parse", "--path-format=absolute", "--git-dir"],
    ));
    git(wt, &["add", "sub"]);
    commit(wt, "bump");
    git(repo, &["merge", "-q", "--ff-only", "lane"]);
    git(repo, &["fetch", "-q", "origin"]);
    (work, store)
}

/// The close's pinned status listing of `wt`, the superproject's evidence
/// of a dirty tree.
fn pinned_status(wt: &Path) -> String {
    git(
        wt,
        &[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
    )
}

/// The report of `item`'s terminal close, `wt` recorded as the lane's
/// worktree, through the real worktree package.
fn close_lane_with_worktree(runner: &Runner, checkout: &Path, item: &str, wt: &Path) -> Value {
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([worktree_lane(item, runner, wt)]);
    runner.write_fleet(&fleet);
    close_with_worktree(runner, checkout, item)
}

/// Whether the module store at `store` holds `commit`, by `git cat-file
/// -e` run against that store alone.
fn commit_in_store(store: &Path, commit: &str) -> bool {
    program("git")
        .args([
            "--git-dir",
            &store.display().to_string(),
            "cat-file",
            "-e",
            commit,
        ])
        .status()
        .expect("git")
        .success()
}

/// Asserts `report` is a confirmed close that kept `wt` with `reason` on
/// the lane, the worktree standing.
fn assert_kept(report: &Value, wt: &Path, reason: &str) {
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["status"], "done", "{report}");
    assert_eq!(
        report["intent"]["observation"]["worktree"], "kept",
        "{report}"
    );
    assert_eq!(report["lane"]["kept"], reason, "{report}");
    assert!(wt.exists(), "the worktree stands");
}

/// Asserts `report` is a confirmed close that released `wt` with no `kept`
/// on the lane, the path gone.
fn assert_released(report: &Value, wt: &Path) {
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["status"], "done", "{report}");
    assert_eq!(
        report["intent"]["observation"]["worktree"], "released",
        "{report}"
    );
    assert_eq!(report["lane"]["kept"], Value::Null, "{report}");
    assert!(!wt.exists(), "the worktree was not removed");
}

/// A close after a push to the base GitHub names as the default, which a
/// stale `origin/HEAD` does not, reads that base under the credential the
/// push published under: an inherited token GitHub refuses that yields to
/// the saved sign-in, or a token only the checkout's private settings
/// configure, with no saved sign-in. Each consumes a rebase map whose
/// commits that base holds, and keeps one whose commits it lacks.
#[test]
fn a_direct_landing_close_consumes_only_a_base_contained_rebase_map() {
    for (unlanded, archived, configured, relative) in [
        (false, false, false, false),
        (true, false, false, false),
        (false, true, false, false),
        (false, false, true, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let (repo, wt) = worktree_fixture(runner.state_dir());
        std::fs::create_dir_all(repo.join(".agents")).unwrap();
        let skills = Path::new(&worktree_cli())
            .ancestors()
            .nth(3)
            .unwrap()
            .to_path_buf();
        std::os::unix::fs::symlink(skills, repo.join(".agents/skills")).unwrap();
        std::fs::write(repo.join(".git/info/exclude"), "/.agents/\n/.env.local\n").unwrap();
        let origin = dir.path().join("origin.git");
        git(
            dir.path(),
            &["init", "-q", "--bare", origin.to_str().unwrap()],
        );
        let github_origin = "https://github.com/o/repo.git";
        git(
            &repo,
            &[
                "config",
                &format!("url.{}.insteadOf", origin.display()),
                github_origin,
            ],
        );
        git(&repo, &["remote", "set-url", "origin", github_origin]);
        git(&repo, &["config", "gc.auto", "0"]);
        git(&repo, &["config", "maintenance.auto", "false"]);
        if relative {
            use_native_relative_registration(&repo, &wt);
        }
        git(&repo, &["push", "-q", "origin", "main"]);
        git(&repo, &["checkout", "-qb", "develop"]);
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        // GitHub's default moved while origin/HEAD stayed stale. GitHub
        // answers the checkout's configured token, else the saved sign-in
        // where one stands, and refuses every other token.
        let (inherited, keyring) = if configured {
            std::fs::write(repo.join(".env.local"), "GH_TOKEN=checkout-token\n").unwrap();
            (None, false)
        } else {
            (Some(("GH_TOKEN", "expired-fixture-token")), true)
        };
        write_executable(
            &bin.join("gh"),
            format!(
                r#"#!/bin/sh
keyring={keyring}
token="${{GH_TOKEN:-}}${{GITHUB_TOKEN:-}}"
reads() {{ [ "$token" = checkout-token ] || {{ [ -z "$token" ] && $keyring; }}; }}
case "$1 $2" in
    'repo view') echo o/repo ;;
    'api user')
        [ "$token" = checkout-token ] || {{ printf 'HTTP/2.0 401 Unauthorized\n\n'; exit 1; }}
        printf 'HTTP/2.0 200 OK\n\nfixture\n' ;;
    'auth status') [ -z "$token" ] && $keyring ;;
    'api repos/o/repo') reads || exit 1; echo develop ;;
    *) exit 1 ;;
esac
"#
            ),
        );
        let path = tool_path(&[&bin]);
        let advance_base = || {
            git(&repo, &["commit", "-qm", "base advances", "--allow-empty"]);
            git(&repo, &["push", "-q", "origin", "develop"]);
            git(&repo, &["rev-parse", "develop"])
        };
        let worktree_push = |args: &[&str]| {
            let out = program(worktree_cli())
                .arg("push")
                .args(args)
                .env("PATH", &path)
                .current_dir(&wt)
                .output()
                .unwrap();
            assert!(out.status.success(), "push {args:?}: {}", stderr(&out));
        };
        std::fs::write(wt.join("landed"), "landed\n").unwrap();
        git(&wt, &["add", "landed"]);
        commit(&wt, "work to land");
        let original = git(&wt, &["rev-parse", "HEAD"]);
        let base = advance_base();
        worktree_push(&["--prepare-base"]);
        worktree_push(&["--to-base", &base]);
        let delivered = git(&wt, &["rev-parse", "HEAD"]);
        assert_ne!(original, delivered);
        assert_eq!(git(&repo, &["rev-parse", "origin/develop"]), delivered);
        assert_eq!(
            git(
                &repo,
                &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]
            ),
            "origin/main"
        );
        let map = PathBuf::from(git(
            &wt,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "kendex-rebase-map",
            ],
        ));
        if unlanded {
            git(&repo, &["merge", "-q", "--ff-only", "origin/develop"]);
            std::fs::write(wt.join("unlanded"), "unlanded\n").unwrap();
            git(&wt, &["add", "unlanded"]);
            commit(&wt, "work for another landing");
            advance_base();
            worktree_push(&["--prepare-base"]);
            assert_ne!(git(&wt, &["rev-parse", "HEAD"]), delivered);
            git(&wt, &["reset", "-q", "--hard", &delivered]);
        }
        let map_before = std::fs::read(&map).unwrap();
        let record = item_record(runner.state_dir(), "KEN-M");
        let restack_landing = json!({"original": original, "at": 1, "round": null});
        if !archived {
            std::fs::write(
                &record,
                json!({
                    "issue_id": "KEN-M", "worktree": wt, "branch": "lane", "fixed_items": [{"commit": original}],
                    "restacks": 2, "restack_landing": restack_landing,
                }).to_string(),
            ).unwrap();
        }
        let mut fleet = runner.fleet();
        let mut lane = worktree_lane("KEN-M", &runner, &wt);
        lane["status"] = json!("stopped");
        fleet["lanes"] = json!([lane]);
        runner.write_fleet(&fleet);
        let answer = reply(&runner.op_fleet_in(
            &repo,
            &json!({"op": "close-lane", "item": "KEN-M", "delivery": {"commit": {"commit": delivered}}}),
            &[("WORKTREE_CLI", worktree_cli().as_str()), ("PATH", &path)]
                .into_iter()
                .chain(inherited)
                .collect::<Vec<_>>(),
        ));
        assert_eq!(answer["result"]["word"], "closed", "{answer}");
        let lane = &runner.fleet()["lanes"][0];
        let branch = git(&repo, &["branch", "--list", "lane"]);
        if unlanded {
            assert_eq!(
                answer["result"]["observation"]["worktree"], "kept",
                "{answer}"
            );
            assert!(
                lane["kept"]
                    .as_str()
                    .unwrap()
                    .contains("worktree-remove-rebase-map: "),
                "{lane}"
            );
            assert_eq!(branch, "+ lane");
            assert_eq!(std::fs::read(&map).unwrap(), map_before);
        } else {
            assert_eq!(
                answer["result"]["observation"]["worktree"], "released",
                "{answer}"
            );
            assert!(!wt.exists());
            assert_eq!(branch, "");
            assert!(!map.exists());
        }
        if archived {
            assert!(!record.exists());
        } else {
            let saved: Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
            assert_eq!(
                saved["fixed_items"][0]["commit"],
                if unlanded { original } else { delivered }
            );
            assert_eq!(saved["restacks"], 2);
            assert_eq!(saved["restack_landing"], restack_landing);
        }
    }
}

/// An ended item's close deletes on origin each branch named for the item
/// whose work the base holds: the head of a pull request closed unmerged
/// whose replacement was squash-merged, and a probe at an ancestor of the
/// base. It keeps, each named with its cause, the branch whose work the
/// base lacks, which one tracker comment names with its tip, a `recovery/`
/// branch, and a branch whose delete origin refuses; a branch named for
/// another item is not touched, and the close confirms. The item ends on
/// the tracker's terminal verdict or on the landing a close-lane names; a
/// close-lane on no ending ground, and a lane whose record names another
/// repository than origin's, release no branch and post no comment.
#[test]
fn an_ended_items_close_deletes_the_origin_branches_whose_work_the_base_holds() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Close {
        Terminal,
        Delivery,
        Unended,
        OtherRepo,
    }
    for close in [
        Close::Terminal,
        Close::Delivery,
        Close::Unended,
        Close::OtherRepo,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner::new(&server, "stub-confirm");
        let replies = runner.state_dir().join("linear.json");
        // The tracker reads the item open: the close-lane with no delivery
        // stands on no ending ground.
        std::fs::write(
            &replies,
            json!({
                "comments create": {"body": {"success": true}},
                "issues bulk-get": {"body": {"issues": {"nodes": [
                    {"identifier": "KEN-B", "state": {"type": "started"}}
                ]}}},
            })
            .to_string(),
        )
        .unwrap();
        let comments = runner.state_dir().join("linear-comments.jsonl");
        runner.env = vec![
            (
                "OVERSEE_WATCH_TRACKER".to_owned(),
                fixtures()
                    .join("linear-fixture/linear.sh")
                    .display()
                    .to_string(),
            ),
            (
                "LINEAR_FAKE_REPLIES".to_owned(),
                replies.display().to_string(),
            ),
            (
                "LINEAR_FAKE_LOG".to_owned(),
                runner.state_dir().join("linear.log").display().to_string(),
            ),
            (
                "LINEAR_FAKE_COMMENTS".to_owned(),
                comments.display().to_string(),
            ),
        ];
        runner.init_fleet();
        let repo = repository_fixture(dir.path());
        std::fs::create_dir_all(repo.join(".agents")).unwrap();
        let skills = Path::new(&worktree_cli())
            .ancestors()
            .nth(3)
            .unwrap()
            .to_path_buf();
        std::os::unix::fs::symlink(skills, repo.join(".agents/skills")).unwrap();
        std::fs::write(repo.join(".git/info/exclude"), "/.agents/\n").unwrap();
        let origin = dir.path().join("origin.git");
        git(
            dir.path(),
            &["init", "-q", "--bare", origin.to_str().unwrap()],
        );
        for checkout in [&repo, &origin] {
            git(checkout, &["config", "gc.auto", "0"]);
            git(checkout, &["config", "maintenance.auto", "false"]);
        }
        git(
            &repo,
            &["remote", "set-url", "origin", origin.to_str().unwrap()],
        );
        let init = git(&repo, &["rev-parse", "HEAD"]);
        let change = |file: &str, message: &str| {
            std::fs::write(repo.join(file), format!("{file}\n")).unwrap();
            git(&repo, &["add", file]);
            commit(&repo, message);
            git(&repo, &["rev-parse", "HEAD"])
        };
        git(&repo, &["checkout", "-qb", "ken-b"]);
        change("feature", "feature");
        git(&repo, &["checkout", "-q", "main"]);
        git(&repo, &["checkout", "-qb", "ken-b-wip"]);
        let wip = change("wip", "wip");
        git(&repo, &["checkout", "-q", "main"]);
        // The closed pull request's replacement, squash-merged: the same
        // change in another commit, so only the trial merge proves it held.
        let landed = change("feature", "feature (squash)");
        let ancestor = program("git")
            .current_dir(&repo)
            .args(["merge-base", "--is-ancestor", "ken-b", "main"])
            .status()
            .unwrap();
        assert_eq!(ancestor.code(), Some(1), "ken-b is no ancestor of main");
        let push = |refspec: String| git(&repo, &["push", "-q", "origin", &refspec]);
        push("main".to_owned());
        push("ken-b".to_owned());
        push("ken-b-wip".to_owned());
        for name in [
            "ken-b-probe",
            "recovery/KEN-B/stash",
            "ken-b-locked",
            "ken-b2",
        ] {
            push(format!("{init}:refs/heads/{name}"));
        }
        git(&repo, &["fetch", "-q", "origin"]);
        git(&repo, &["remote", "set-head", "origin", "main"]);
        write_executable(
            &origin.join("hooks/pre-receive"),
            "#!/bin/sh\nwhile read -r old new ref; do\n  [ \"$ref\" != refs/heads/ken-b-locked ] || { echo 'deletion refused' >&2; exit 1; }\ndone\n",
        );
        let mut fleet = runner.fleet();
        // A close-lane closes a lane whose harness ended.
        let status = match close {
            Close::Terminal | Close::OtherRepo => "running",
            Close::Delivery | Close::Unended => "stopped",
        };
        let mut record = lane("KEN-B", status, &runner, Value::Null);
        if close == Close::OtherRepo {
            // Origin names o/repo; the lane pushed to another repository.
            // A push still reaches the fixture's origin, so no row reaches
            // the network.
            record["repo"] = json!("other/repo");
            let github = "https://github.com/o/repo.git";
            git(&repo, &["remote", "set-url", "origin", github]);
            git(
                &repo,
                &[
                    "config",
                    &format!("url.{}.pushInsteadOf", origin.display()),
                    github,
                ],
            );
        }
        fleet["lanes"] = json!([record]);
        runner.write_fleet(&fleet);
        let request = match close {
            Close::Terminal | Close::OtherRepo => terminal_close("KEN-B"),
            Close::Delivery => {
                json!({"op": "close-lane", "item": "KEN-B", "delivery": {"commit": {"commit": landed}}})
            }
            Close::Unended => json!({"op": "close-lane", "item": "KEN-B"}),
        };

        let resolved_repo = (close == Close::Delivery).then(|| {
            let bin = dir.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            write_executable(
                &bin.join("gh"),
                "#!/bin/sh\n[ \"$1 $2\" = 'repo view' ] || exit 1\necho o/repo\n",
            );
            tool_path(&[&bin])
        });
        let extra: Vec<_> = resolved_repo
            .as_deref()
            .map(|path| ("PATH", path))
            .into_iter()
            .collect();
        let answer = reply(&runner.op_fleet_in(&repo, &request, &extra));

        assert_eq!(answer["ok"], true, "{close:?}: {answer}");
        let fleet = runner.fleet();
        let intent = fleet["intents"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|i| i["op"] == "close-resources")
            .cloned()
            .unwrap_or_else(|| panic!("{close:?}: the close's intent: {fleet}"));
        assert_eq!(intent["outcome"], "confirmed", "{close:?}: {intent}");
        assert_eq!(fleet["lanes"][0]["status"], "done", "{close:?}: {fleet}");
        let observation = &intent["observation"];
        let branches = &observation["branches"];
        let standing = git(
            dir.path(),
            &[
                "--git-dir",
                origin.to_str().unwrap(),
                "for-each-ref",
                "--format=%(refname:short)",
                "refs/heads/",
            ],
        );
        let standing: Vec<&str> = standing.lines().collect();
        let posted: Vec<Value> = std::fs::read_to_string(&comments)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        if matches!(close, Close::Unended | Close::OtherRepo) {
            if close == Close::Unended {
                // A full close: only its ground leaves the item open.
                assert_eq!(intent["close"]["ground"], "exited", "{close:?}: {intent}");
                assert!(branches.is_null(), "{close:?}: {observation}");
            } else {
                assert!(
                    branches["unread"]
                        .as_str()
                        .is_some_and(|c| c.starts_with("repo-other ")),
                    "{close:?}: {observation}"
                );
            }
            assert_eq!(
                standing,
                [
                    "ken-b",
                    "ken-b-locked",
                    "ken-b-probe",
                    "ken-b-wip",
                    "ken-b2",
                    "main",
                    "recovery/KEN-B/stash"
                ],
                "{close:?}: {observation}"
            );
            assert!(posted.is_empty(), "{close:?}: {posted:?}");
            assert!(
                observation["branches_comment"].is_null(),
                "{close:?}: {observation}"
            );
            continue;
        }
        assert_eq!(
            branches["deleted"],
            json!(["ken-b", "ken-b-probe"]),
            "{close:?}: {observation}"
        );
        let mut kept: Vec<(&str, &str, &str)> = branches["kept"]
            .as_array()
            .unwrap_or_else(|| panic!("{close:?}: {observation}"))
            .iter()
            .map(|k| {
                let cause = k["cause"].as_str().unwrap();
                (
                    k["branch"].as_str().unwrap(),
                    k["tip"].as_str().unwrap(),
                    cause.split(' ').next().unwrap(),
                )
            })
            .collect();
        kept.sort();
        assert_eq!(
            kept,
            [
                ("ken-b-locked", init.as_str(), "delete-failed"),
                ("ken-b-wip", wip.as_str(), "unmerged"),
                ("recovery/KEN-B/stash", init.as_str(), "recovery"),
            ],
            "{close:?}: {observation}"
        );
        assert_eq!(
            standing,
            [
                "ken-b-locked",
                "ken-b-wip",
                "ken-b2",
                "main",
                "recovery/KEN-B/stash"
            ],
            "{close:?}: {observation}"
        );
        assert_eq!(
            observation["branches_comment"], "posted",
            "{close:?}: {observation}"
        );
        assert_eq!(posted.len(), 1, "{close:?}: {posted:?}");
        assert_eq!(posted[0]["issue"], "KEN-B");
        let body = posted[0]["body"].as_str().unwrap();
        assert!(body.contains("ken-b-wip") && body.contains(&wip), "{body}");
        assert!(
            !body.contains("ken-b-locked") && !body.contains("recovery/"),
            "{body}"
        );
    }
}

/// The report of `item`'s terminal close with the worktree package at
/// `cli` as `WORKTREE_CLI`, run from `checkout`, the repository whose
/// linked worktree the lane holds: the overseer runs in the checkout its
/// lanes' worktrees belong to, and the close trusts no other git folder.
fn close_with_worktree_cli(runner: &Runner, checkout: &Path, item: &str, cli: &str) -> Value {
    effect_report(&runner.op_fleet_in(checkout, &terminal_close(item), &[("WORKTREE_CLI", cli)]))
}

/// A running lane with no recorded identity or pane whose worktree is `wt`:
/// its close takes the pane route to the finish, where the worktree is
/// released or kept.
fn worktree_lane(item: &str, runner: &Runner, wt: &Path) -> Value {
    let mut row = lane(item, "running", runner, Value::Null);
    row["mail_root"] = json!(wt.display().to_string());
    row
}

/// The worktree package's script in this checkout, the owner a close
/// removes a worktree through: the sibling catalog package of the orch
/// skill under test.
fn worktree_cli() -> String {
    fixtures()
        .ancestors()
        .nth(4)
        .expect("the catalog's skills directory")
        .join("worktree/scripts/worktree")
        .display()
        .to_string()
}

/// The report of `item`'s terminal close with the real worktree package as
/// `WORKTREE_CLI`.
fn close_with_worktree(runner: &Runner, checkout: &Path, item: &str) -> Value {
    close_with_worktree_cli(runner, checkout, item, &worktree_cli())
}

#[test]
fn a_close_removes_the_recorded_view_after_a_later_launch_failed_without_one() {
    for blocked_at_close in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let server = Server::start(&root, "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        let repo = runner.state_dir().to_path_buf();
        git(&repo, &["init", "-q", "-b", "main"]);
        seed_release_repository(&repo);
        runner.init_fleet();
        let wt = root.join("wt");
        add_fixture_worktree(&repo, &wt);
        let item = "KEN-5974";
        let mail = Path::new("tmp/lane-mail").join(item);
        let view = wt.join(&mail).join("seat-views");
        let held = wt.join(&mail).join("held");
        std::fs::create_dir_all(held.join("fixture-seat")).unwrap();
        std::fs::write(held.join("fixture-seat/session.txt"), "fixture session\n").unwrap();
        std::fs::write(wt.join(&mail).join("note.txt"), "keep this mail\n").unwrap();
        std::os::unix::fs::symlink(&held, &view).unwrap();

        // The view was recorded and written before the launch opened a pane.
        // The linked replacement causes the failed launch's rollback to refuse.
        let mut first = lane_intent("launch-session", item, "unconfirmed", None);
        first["seat_view"] = json!(view);
        let mut fleet = runner.fleet();
        let mut lane = worktree_lane(item, &runner, &wt);
        lane["status"] = json!("preparing");
        fleet["lanes"] = json!([lane]);
        fleet["intents"] = json!([first]);
        runner.write_fleet(&fleet);
        let failed = runner.reconcile_one();
        assert_eq!(failed["intent"]["outcome"], "failed", "{failed}");
        assert_eq!(
            failed["intent"]["observation"]["seat_view_cleanup"]["cause"],
            "grant-view-remove-failed",
            "{failed}"
        );
        std::fs::remove_file(&view).unwrap();
        std::fs::rename(&held, &view).unwrap();

        let missing = format!("claude={}", root.join("missing-claude").display());
        let failed = effect_report(&runner.op_fleet_in(
            &repo,
            &launch_request(item, &wt),
            &[("AGENT_RUNTIME_HARNESS_BINARIES", &missing)],
        ));
        assert_eq!(failed["intent"]["outcome"], "failed", "{failed}");
        assert!(failed["intent"]["seat_view"].is_null(), "{failed}");
        assert!(view.join("fixture-seat/session.txt").is_file());

        if blocked_at_close {
            std::fs::rename(&view, &held).unwrap();
            std::os::unix::fs::symlink(&held, &view).unwrap();
            let blocked = reply(&runner.op_fleet_in(
                &repo,
                &terminal_close(item),
                &[("WORKTREE_CLI", &worktree_cli())],
            ));
            assert_eq!(
                blocked["refusal"]["key"], "grant-view-remove-failed",
                "{blocked}"
            );
            assert_eq!(
                refusal_field(&blocked, "path"),
                Some(view.display().to_string())
            );
            assert!(wt.is_dir(), "release waits for view cleanup");
            assert!(held.join("fixture-seat/session.txt").is_file());
            std::fs::remove_file(&view).unwrap();
            std::fs::rename(&held, &view).unwrap();
        }

        let closed = close_with_worktree(&runner, &repo, item);
        assert_released(&closed, &wt);
        assert_eq!(
            std::fs::read_to_string(repo.join(&mail).join("note.txt")).unwrap(),
            "keep this mail\n"
        );
        assert!(!view.exists());
        assert!(!repo.join(mail).join("seat-views").exists(), "{closed}");
    }
}

#[test]
fn close_removes_seat_views_from_a_checkout_with_internal_separate_git_dir() {
    for overseer_in_lane in [false, true] {
        close_removes_direct_checkout_views(overseer_in_lane, |root, _repo| {
            let checkout = root.join("separate");
            std::fs::create_dir(&checkout).unwrap();
            git(
                &checkout,
                &[
                    "init",
                    "-q",
                    "--separate-git-dir",
                    checkout.join("git-data").to_str().unwrap(),
                ],
            );
            checkout
        });
    }
}

#[test]
fn close_removes_seat_views_from_a_submodule_checkout() {
    for overseer_in_lane in [false, true] {
        close_removes_direct_checkout_views(overseer_in_lane, |root, repo| {
            let source = repository_fixture(root);
            git(
                repo,
                &[
                    "-c",
                    "protocol.file.allow=always",
                    "submodule",
                    "add",
                    "-q",
                    source.to_str().unwrap(),
                    "module",
                ],
            );
            repo.join("module")
        });
    }
}

fn close_removes_direct_checkout_views(
    overseer_in_lane: bool,
    make_checkout: impl FnOnce(&Path, &Path) -> PathBuf,
) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let server = Server::start(&root, "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    let repo = runner.state_dir();
    git(repo, &["init", "-q", "-b", "main"]);
    seed_release_repository(repo);
    runner.init_fleet();
    let current = make_checkout(&root, repo).canonicalize().unwrap();
    let prior = root.join("prior");
    git(&root, &["init", "-q", "prior"]);
    let item = "KEN-6525";
    let mut views = Vec::new();
    let mut intents = Vec::new();
    for (checkout, outcome) in [(&prior, "failed"), (&current, "confirmed")] {
        // Admission omits the trusted common directory when it is writable
        // by the lane or lies under the superproject's .git directory.
        let (view, intent) = recorded_seat_view(item, checkout, outcome, None);
        views.push(view);
        intents.push(intent);
    }
    let mut lane = worktree_lane(item, &runner, &current);
    lane["launch_attempt"] = intents[1]["id"].clone();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane]);
    fleet["intents"] = json!(intents);
    runner.write_fleet(&fleet);

    let answer = reply(&runner.op_fleet_in(
        if overseer_in_lane { &current } else { repo },
        &terminal_close(item),
        &[("WORKTREE_CLI", &worktree_cli())],
    ));
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(
        answer["result"]["effect"]["report"]["intent"]["outcome"], "confirmed",
        "{answer}"
    );
    for view in views {
        assert!(!view.exists(), "retained seat view: {}", view.display());
    }
    assert!(current.is_dir());
}

fn recorded_seat_view(
    item: &str,
    checkout: &Path,
    outcome: &str,
    common: Option<&Path>,
) -> (PathBuf, Value) {
    let view = checkout.join("tmp/lane-mail").join(item).join("seat-views");
    std::fs::create_dir_all(view.join("fixture-seat")).unwrap();
    std::fs::write(view.join("fixture-seat/session.txt"), "fixture session\n").unwrap();
    let mut intent = lane_intent("launch-session", item, outcome, None);
    intent["id"] = json!(format!("launch-session:{item}:{outcome}"));
    intent["seat_view"] = json!(view);
    intent["launch_checkout"] = json!({"root": checkout, "common": common});
    (view, intent)
}

#[test]
fn close_recovers_linked_worktree_mail_when_the_common_directory_has_another_name() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let server = Server::start(&root, "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    let repo = runner.state_dir().canonicalize().unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    seed_release_repository(&repo);
    runner.init_fleet();
    let common = repo.join("git-data");
    git(
        &repo,
        &["init", "-q", "--separate-git-dir", common.to_str().unwrap()],
    );
    let wt = root.join("linked");
    add_fixture_worktree(&repo, &wt);
    let item = "KEN-6525";
    let (view, launch) = recorded_seat_view(item, &wt, "confirmed", Some(&common));
    let (relocated, _) = recorded_seat_view(item, &repo, "failed", None);
    std::fs::write(relocated.with_file_name("note.txt"), "keep mail\n").unwrap();
    let mut lane = worktree_lane(item, &runner, &wt);
    lane["checkout_common"] = json!(common);
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane]);
    fleet["intents"] = json!([launch]);
    runner.write_fleet(&fleet);

    let closed = close_with_worktree(&runner, &repo, item);
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert!(!view.exists());
    assert!(!relocated.exists());
    assert_eq!(
        std::fs::read_to_string(relocated.with_file_name("note.txt")).unwrap(),
        "keep mail\n"
    );
}

#[test]
fn close_keeps_linked_worktree_when_external_git_storage_has_no_checkout() {
    close_keeps_worktree_with_external_git_storage(false);
}

#[test]
fn close_keeps_linked_worktree_when_external_git_storage_finds_an_unrelated_checkout() {
    close_keeps_worktree_with_external_git_storage(true);
}

fn close_keeps_worktree_with_external_git_storage(storage_finds_unrelated_checkout: bool) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let server = Server::start(&root, "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    let repo = runner.state_dir().canonicalize().unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    seed_release_repository(&repo);
    runner.init_fleet();
    runner.env.push((
        "GIT_CEILING_DIRECTORIES".into(),
        root.to_str().unwrap().into(),
    ));
    let surrounding = root.join("surrounding");
    let storage = surrounding.join("storage");
    std::fs::create_dir_all(&storage).unwrap();
    if storage_finds_unrelated_checkout {
        git(&surrounding, &["init", "-q"]);
    }
    let common = storage.join("main.git");
    git(
        &repo,
        &["init", "-q", "--separate-git-dir", common.to_str().unwrap()],
    );
    let wt = root.join("linked");
    add_fixture_worktree(&repo, &wt);
    let lookup = program("git")
        .current_dir(&storage)
        .env("GIT_CEILING_DIRECTORIES", &root)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .unwrap();
    if storage_finds_unrelated_checkout {
        assert!(lookup.status.success(), "{}", stderr(&lookup));
        assert_eq!(
            String::from_utf8_lossy(&lookup.stdout).trim_end(),
            surrounding.join(".git").to_str().unwrap()
        );
    } else {
        assert!(!lookup.status.success(), "{}", stderr(&lookup));
    }

    let item = "KEN-6525";
    let (view, launch) = recorded_seat_view(item, &wt, "confirmed", Some(&common));
    let note = view.with_file_name("note.txt");
    std::fs::write(&note, "keep mail\n").unwrap();
    let removed = program(worktree_cli())
        .current_dir(&repo)
        .env("GIT_CEILING_DIRECTORIES", &root)
        .args(["remove", "--keep-branch", wt.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!removed.status.success());
    assert!(view.is_dir());

    let candidate_mail = storage.join("tmp/lane-mail");
    let unrelated_mail = storage_finds_unrelated_checkout.then(|| {
        std::fs::create_dir_all(&candidate_mail).unwrap();
        let foreign_mail = surrounding.join("tmp/lane-mail");
        let held = foreign_mail.join(format!(".remove-{item}.ABC123")).join(item);
        let destination = foreign_mail.join(item);
        std::fs::create_dir_all(&held).unwrap();
        std::fs::create_dir_all(&destination).unwrap();
        let held_notice = held.join("to-overseer.jsonl");
        let notice = format!(
            "{}\n",
            json!({"kind": "notice", "id": "foreign-notice", "item": item, "text": "keep foreign mail"})
        );
        std::fs::write(&held_notice, &notice).unwrap();
        (held_notice, destination.join("to-overseer.jsonl"), notice)
    });

    let mut lane = worktree_lane(item, &runner, &wt);
    lane["checkout_common"] = json!(common);
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane]);
    fleet["intents"] = json!([launch]);
    runner.write_fleet(&fleet);

    let closed = close_with_worktree(&runner, &repo, item);
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert_eq!(
        closed["intent"]["observation"]["worktree"], "kept",
        "{closed}"
    );
    assert_eq!(closed["lane"]["kept"], "git-dir-foreign", "{closed}");
    assert!(!view.exists());
    assert!(wt.join(".git").is_file());
    assert_eq!(std::fs::read_to_string(note).unwrap(), "keep mail\n");
    if let Some((held_notice, merged_notice, original)) = unrelated_mail {
        assert_eq!(
            std::fs::read_to_string(&held_notice).ok(),
            Some(original),
            "close changed the unrelated repository's held mail at {}",
            held_notice.display()
        );
        assert!(!merged_notice.exists(), "close merged unrelated held mail");
    } else {
        assert!(!candidate_mail.exists());
    }
}

#[test]
fn close_follows_released_mail_after_partial_nested_worktree_removal() {
    close_follows_released_mail(ReleasedMailbox::Partial);
}

#[test]
fn close_follows_released_mail_to_the_parent_of_nested_git_storage() {
    close_follows_released_mail(ReleasedMailbox::NestedCommon);
}

#[test]
fn close_follows_released_mail_to_the_parent_of_external_git_storage() {
    close_follows_released_mail(ReleasedMailbox::ExternalCommon);
}

#[derive(Clone, Copy)]
enum ReleasedMailbox {
    Partial,
    NestedCommon,
    ExternalCommon,
}

fn close_follows_released_mail(layout: ReleasedMailbox) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let server = Server::start(&root, "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    let repo = runner.state_dir().canonicalize().unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    seed_release_repository(&repo);
    runner.init_fleet();

    let (common, wt, destination) = match layout {
        ReleasedMailbox::Partial => (repo.join(".git"), repo.join("nested"), repo.clone()),
        ReleasedMailbox::NestedCommon => {
            let metadata = repo.join("metadata");
            (metadata.join("git-data"), root.join("linked"), metadata)
        }
        ReleasedMailbox::ExternalCommon => {
            let storage = root.join("storage");
            (storage.join(".git"), root.join("linked"), storage)
        }
    };
    if !matches!(layout, ReleasedMailbox::Partial) {
        std::fs::create_dir(&destination).unwrap();
        git(
            &repo,
            &["init", "-q", "--separate-git-dir", common.to_str().unwrap()],
        );
    }
    if matches!(layout, ReleasedMailbox::ExternalCommon) {
        git(
            &repo,
            &["config", "--local", "core.worktree", repo.to_str().unwrap()],
        );
    }
    add_fixture_worktree(&repo, &wt);
    let item = "KEN-6525";
    let (view, launch) = recorded_seat_view(item, &wt, "failed", Some(&common));
    let mailbox = Path::new("tmp/lane-mail").join(item);
    std::fs::write(wt.join(&mailbox).join("note.txt"), "keep mail\n").unwrap();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([worktree_lane(item, &runner, &repo)]);
    fleet["intents"] = json!([launch]);
    runner.write_fleet(&fleet);

    let removed = program(worktree_cli())
        .current_dir(&repo)
        .args(["remove", "--keep-branch", wt.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(removed.status.success(), "{}", stderr(&removed));
    assert!(!wt.exists());
    let remaining = wt.join("keep.txt");
    if matches!(layout, ReleasedMailbox::Partial) {
        // Keep the same leftover as a partial removal without depending on
        // which directories Git unlinks before it reaches a permission error.
        std::fs::create_dir(&wt).unwrap();
        std::fs::write(&remaining, "keep directory\n").unwrap();
        assert!(!wt.join(".git").exists());
        assert!(
            !git(&repo, &["worktree", "list", "--porcelain"])
                .lines()
                .any(|line| line.strip_prefix("worktree ") == wt.to_str())
        );
        assert_eq!(
            git(&wt, &["rev-parse", "--show-toplevel"]),
            repo.to_str().unwrap()
        );
    }
    assert!(!view.exists());
    let moved = destination.join(mailbox);
    assert!(moved.join("seat-views/fixture-seat/session.txt").is_file());

    let closed = close_with_worktree(&runner, &repo, item);
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert!(!moved.join("seat-views").exists(), "{closed}");
    assert_eq!(
        std::fs::read_to_string(moved.join("note.txt")).unwrap(),
        "keep mail\n"
    );
    assert_eq!(runner.fleet()["intents"][0]["seat_view_cleaned"], true);

    if matches!(layout, ReleasedMailbox::Partial) {
        assert_eq!(
            std::fs::read_to_string(&remaining).unwrap(),
            "keep directory\n"
        );
        std::fs::create_dir(moved.join("seat-views")).unwrap();
        for (saved_common, cause) in [
            (Value::Null, "mailbox-destination-unproved"),
            (json!(root.join("another/.git")), "checkout-common-changed"),
        ] {
            let mut unproved = fleet.clone();
            unproved["intents"][0]["launch_checkout"]["common"] = saved_common;
            runner.write_fleet(&unproved);
            let blocked = reply(&runner.op_fleet_in(
                &repo,
                &terminal_close(item),
                &[("WORKTREE_CLI", &worktree_cli())],
            ));
            assert_eq!(
                blocked["refusal"]["key"], "grant-view-remove-failed",
                "{blocked}"
            );
            assert_eq!(refusal_field(&blocked, "cause").as_deref(), Some(cause));
            assert!(moved.join("seat-views").is_dir());
            assert!(runner.fleet()["intents"][0]["seat_view_cleaned"].is_null());
        }
    }
}

#[test]
fn close_removes_the_saved_current_view_before_a_failed_history_lookup() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let server = Server::start(&root, "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    let repo = runner.state_dir().canonicalize().unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    seed_release_repository(&repo);
    runner.init_fleet();
    let prior = root.join("prior");
    add_fixture_worktree(&repo, &prior);
    let current = root.join("current");
    git(&root, &["init", "-q", "current"]);
    let item = "KEN-6525";
    let (prior_view, mut earlier) = recorded_seat_view(item, &prior, "failed", None);
    earlier.as_object_mut().unwrap().remove("launch_checkout");
    let (current_view, latest) = recorded_seat_view(item, &current, "confirmed", None);
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([worktree_lane(item, &runner, &current)]);
    fleet["intents"] = json!([earlier, latest]);
    runner.write_fleet(&fleet);
    let tools = root.join("tools");
    std::fs::create_dir(&tools).unwrap();
    let real_git = program("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    assert!(real_git.status.success());
    let real_git = String::from_utf8(real_git.stdout).unwrap();
    write_executable(
        &tools.join("git"),
        format!(
            "#!/bin/sh\nif [ \"$1\" = -C ] && [ \"$3\" = worktree ] && [ \"$4\" = list ]; then exit 1; fi\nexec {} \"$@\"\n",
            agent_runtime::launch::shell_quote(real_git.trim())
        ),
    );
    runner.tools = Some(tools);
    let blocked = reply(&runner.op_fleet_in(
        &repo,
        &terminal_close(item),
        &[("WORKTREE_CLI", &worktree_cli())],
    ));
    assert_eq!(
        blocked["refusal"]["key"], "grant-view-remove-failed",
        "{blocked}"
    );
    assert!(!current_view.exists(), "{blocked}");
    assert_eq!(
        refusal_field(&blocked, "path"),
        Some(prior_view.display().to_string())
    );
    assert!(prior_view.exists());
    runner.tools = None;
    let closed = close_with_worktree(&runner, &repo, item);
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert!(!prior_view.exists());
}

#[test]
fn close_refuses_unreadable_git_in_a_standing_historical_worktree() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let server = Server::start(&root, "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    let repo = runner.state_dir().canonicalize().unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    seed_release_repository(&repo);
    runner.init_fleet();
    let prior = root.join("prior");
    add_fixture_worktree(&repo, &prior);
    let item = "KEN-6525";
    let (view, earlier) = recorded_seat_view(item, &prior, "failed", Some(&repo.join(".git")));
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([worktree_lane(item, &runner, &repo)]);
    fleet["intents"] = json!([earlier]);
    runner.write_fleet(&fleet);
    let gitfile = prior.join(".git");
    let saved = std::fs::read(&gitfile).unwrap();
    std::fs::write(&gitfile, "gitdir: nowhere\n").unwrap();

    let blocked = reply(&runner.op_fleet_in(
        &repo,
        &terminal_close(item),
        &[("WORKTREE_CLI", &worktree_cli())],
    ));
    assert_eq!(
        blocked["refusal"]["key"], "grant-view-remove-failed",
        "{blocked}"
    );
    let cause = refusal_field(&blocked, "cause").unwrap();
    assert!(cause.starts_with("checkout-git-unreadable:"), "{blocked}");
    assert!(!view.exists());
    assert!(runner.fleet()["intents"][0]["seat_view_cleaned"].is_null());
    std::fs::write(gitfile, saved).unwrap();
    let closed = close_with_worktree(&runner, &repo, item);
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert_eq!(runner.fleet()["intents"][0]["seat_view_cleaned"], true);
}

#[test]
fn close_removes_a_view_from_the_previous_worktree() {
    close_retained_view_from_previous_worktree(PriorView::Standing, false);
    close_retained_view_from_previous_worktree(PriorView::Standing, true);
}

#[test]
fn close_removes_a_view_moved_by_an_earlier_worktree_release() {
    close_retained_view_from_previous_worktree(PriorView::Moved, false);
    close_retained_view_from_previous_worktree(PriorView::Moved, true);
    close_retained_view_from_previous_worktree(PriorView::ReleasedScratch, true);
}

#[test]
fn close_retries_a_held_seat_view_mailbox_after_worktree_release() {
    close_retained_view_from_previous_worktree(PriorView::Held, false);
    close_retained_view_from_previous_worktree(PriorView::OutsideMailbox, false);
}

#[test]
fn close_settles_a_legacy_view_already_removed_before_the_marker_changed() {
    close_retained_view_from_previous_worktree(PriorView::Removed, true);
}

#[test]
fn close_uses_checkout_evidence_for_a_legacy_view_after_marker_replacement() {
    close_retained_view_from_previous_worktree(PriorView::Historical, true);
    close_retained_view_from_previous_worktree(PriorView::Unknown, true);
}

#[cfg(target_os = "linux")]
#[test]
fn close_cleans_a_view_in_a_connected_main_checkout() {
    for separate_git in [false, true] {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let root = dir.path().canonicalize().unwrap();
        let server = Server::start(&root, "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let repo = runner.state_dir().to_path_buf();
        git(
            &repo,
            &["remote", "add", "origin", "git@github.com:o/fleet.git"],
        );
        let checkout = root.join("connected");
        std::fs::create_dir(&checkout).unwrap();
        let common = root.join("connected-git");
        if separate_git {
            git(
                &checkout,
                &["init", "-q", "--separate-git-dir", common.to_str().unwrap()],
            );
        } else {
            git(&checkout, &["init", "-q"]);
        }
        git(
            &checkout,
            &["remote", "add", "origin", "git@github.com:o/other.git"],
        );
        link_private_file(&repo, &checkout);
        let item = "KEN-5974";
        let runtime = root.join("runtime");
        plant_fleet_token(&runtime, "o/other");
        let mut request = launch_request(item, &checkout);
        request["repo"] = json!("o/other");
        let opened = effect_report(&runner.op_fleet_in(
            &repo,
            &request,
            &[
                ("ORCH_CONNECTED_REPOS", "o/other"),
                ("XDG_RUNTIME_DIR", runtime.to_str().unwrap()),
            ],
        ));
        assert_eq!(opened["intent"]["outcome"], "confirmed", "{opened}");
        let view = Path::new(opened["intent"]["seat_view"].as_str().unwrap());
        assert!(view.is_dir());
        let bound_common = if separate_git {
            json!(common)
        } else {
            json!(checkout.join(".git"))
        };
        assert_eq!(
            opened["intent"]["launch_checkout"],
            json!({"root": checkout, "common": bound_common})
        );
        let closed = close_with_worktree(&runner, &repo, item);
        assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
        assert!(checkout.is_dir());
        assert!(!view.exists());
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PriorView {
    Standing,
    Moved,
    Held,
    Removed,
    Historical,
    Unknown,
    ReleasedScratch,
    OutsideMailbox,
}

fn close_retained_view_from_previous_worktree(prior_view: PriorView, legacy: bool) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let server = Server::start(&root, "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    if legacy {
        let tools = root.join("tools");
        std::fs::create_dir(&tools).unwrap();
        write_executable(
            &tools.join("gh"),
            format!("#!/bin/sh\n{GH_REPO_VIEW}exit 4\n"),
        );
        runner.tools = Some(tools);
    }
    let repo = runner.state_dir().canonicalize().unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "gc.auto", "0"]);
    git(&repo, &["config", "maintenance.auto", "false"]);
    seed_release_repository(&repo);
    runner.init_fleet();
    let (first, second) = if prior_view == PriorView::Unknown {
        (repo.join("tmp/prior"), repo.clone())
    } else {
        (root.join("prior"), root.join("next"))
    };
    add_fixture_worktree(&repo, &first);
    if second != repo {
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                second.to_str().unwrap(),
                "-b",
                "lane-next",
            ],
        );
        link_private_file(&repo, &second);
    }
    let item = "KEN-5974";
    let mailbox = Path::new("tmp/lane-mail").join(item);
    let view = if prior_view == PriorView::ReleasedScratch {
        std::os::unix::fs::symlink("scratch", first.join("tmp")).unwrap();
        first
            .join("scratch/lane-mail")
            .join(item)
            .join("seat-views")
    } else {
        first.join(&mailbox).join("seat-views")
    };
    if !matches!(prior_view, PriorView::Removed | PriorView::Unknown) {
        std::fs::create_dir_all(view.join("synthetic-seat")).unwrap();
        std::fs::write(view.join("synthetic-seat/session.txt"), "fixture session\n").unwrap();
    }
    let mut attempt = lane_intent("launch-session", item, "failed", None);
    attempt["seat_view"] = json!(view);
    if legacy {
        let marker = orch_runtime::marker::marker_path(&repo.join(".git"), item);
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(marker, format!("{}\n", first.display())).unwrap();
    } else {
        attempt["launch_checkout"] = json!({"root": first, "common": repo.join(".git")});
    }
    let mut prior = worktree_lane(item, &runner, &first);
    prior["status"] = json!("stopped");
    if prior_view == PriorView::ReleasedScratch {
        prior["mail_root"] = json!(second);
        prior["session_since"] = json!("2026-01-30T15:20:00Z");
        prior["checkout_common"] = json!(repo.join(".git"));
    }
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([prior]);
    fleet["intents"] = json!([attempt]);
    runner.write_fleet(&fleet);

    let release = || {
        program(worktree_cli())
            .current_dir(&repo)
            .args(["remove", "--keep-branch", first.to_str().unwrap()])
            .output()
            .unwrap()
    };
    if prior_view == PriorView::ReleasedScratch {
        let out = release();
        assert!(out.status.success(), "{}", stderr(&out));
        assert!(!first.exists());
        assert!(repo.join(&mailbox).join("seat-views").is_dir());
    }
    let request = launch_request(item, &second);
    let failed = if legacy {
        let setup = second.join(orch_runtime::settings::ORCH_SETUP);
        std::fs::create_dir_all(setup.parent().unwrap()).unwrap();
        write_executable(&setup, "#!/bin/sh\nexit 1\n");
        let failed = effect_report(&runner.op_fleet_in(&repo, &request, &[]));
        std::fs::remove_file(&setup).unwrap();
        let marker = orch_runtime::marker::marker_path(&repo.join(".git"), item);
        assert_eq!(
            std::fs::read_to_string(marker).unwrap().trim_end(),
            second.to_str().unwrap(),
            "{failed}"
        );
        failed
    } else {
        let missing = format!("claude={}", root.join("missing-claude").display());
        let failed = effect_report(&runner.op_fleet_in(
            &repo,
            &request,
            &[("AGENT_RUNTIME_HARNESS_BINARIES", &missing)],
        ));
        assert!(failed["intent"]["seat_view"].is_null(), "{failed}");
        failed
    };
    assert_eq!(failed["intent"]["outcome"], "failed", "{failed}");
    assert_eq!(failed["lane"]["mail_root"], json!(second), "{failed}");
    let launch_id = failed["intent"]["id"].as_str().unwrap();
    if legacy {
        let fleet = runner.fleet();
        let persisted = fleet["intents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|attempt| attempt["id"] == launch_id)
            .expect("the newly admitted launch is recorded in the fleet");
        let common = json!(repo.join(".git"));
        assert_eq!(
            persisted["launch_checkout"],
            json!({"root": second, "common": common})
        );
        if cfg!(target_os = "linux") {
            let view = persisted["seat_view"].as_str().unwrap();
            assert!(!Path::new(view).exists(), "{persisted}");
            assert_eq!(
                persisted["observation"]["seat_view_cleaned"], true,
                "{persisted}"
            );
        }
    }

    let main_box = repo.join(mailbox);
    let main_view = main_box.join("seat-views");
    if prior_view == PriorView::OutsideMailbox {
        let outside = root.join("outside");
        std::fs::create_dir_all(outside.join("lane-mail")).unwrap();
        std::os::unix::fs::symlink(&outside, repo.join("tmp")).unwrap();
        let invoked = root.join("recovery-invoked");
        let worktree = root.join("unused-worktree");
        write_executable(
            &worktree,
            format!(
                "#!/bin/sh\ntouch {}\nexit 1\n",
                agent_runtime::launch::shell_quote(invoked.to_str().unwrap())
            ),
        );
        let blocked = reply(&runner.op_fleet_in(
            &repo,
            &terminal_close(item),
            &[("WORKTREE_CLI", worktree.to_str().unwrap())],
        ));
        assert_eq!(
            blocked["refusal"]["key"], "grant-view-remove-failed",
            "{blocked}"
        );
        assert_eq!(
            refusal_field(&blocked, "path"),
            Some(outside.join("lane-mail").display().to_string())
        );
        assert!(!invoked.exists());
        assert_eq!(
            std::fs::read_dir(outside.join("lane-mail"))
                .unwrap()
                .count(),
            0
        );
        return;
    }
    let mut kept = None;
    if !matches!(
        prior_view,
        PriorView::Standing | PriorView::Historical | PriorView::ReleasedScratch
    ) {
        if prior_view == PriorView::Held {
            std::fs::create_dir(repo.join("scratch")).unwrap();
            std::os::unix::fs::symlink("scratch", repo.join("tmp")).unwrap();
            let (notice, _) = plant_lane_notice(&first, item);
            let blocker = main_box.join("to-overseer.jsonl");
            std::fs::create_dir_all(&blocker).unwrap();
            kept = Some((notice, blocker));
        }
        let out = release();
        assert!(!first.exists());
        if let Some((notice, blocker)) = kept {
            assert!(!out.status.success(), "{}", stderr(&out));
            let diagnostic = stderr(&out);
            let held = diagnostic
                .lines()
                .find_map(|line| line.strip_prefix("worktree-lane-mail-kept: "))
                .expect("worktree release reports where it held the mailbox");
            assert!(
                Path::new(held)
                    .join(item)
                    .join("seat-views/synthetic-seat/session.txt")
                    .is_file()
            );
            let current_view = second.join("tmp/lane-mail").join(item).join("seat-views");
            std::fs::create_dir_all(&current_view).unwrap();
            let mut fleet = runner.fleet();
            let current = fleet["intents"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|attempt| attempt["id"] == launch_id)
                .unwrap();
            current["seat_view"] = json!(current_view);
            runner.write_fleet(&fleet);
            let blocked = reply(&runner.op_fleet_in(
                &repo,
                &terminal_close(item),
                &[("WORKTREE_CLI", &worktree_cli())],
            ));
            assert_eq!(
                blocked["refusal"]["key"], "grant-view-remove-failed",
                "{blocked}"
            );
            assert_eq!(refusal_field(&blocked, "path").as_deref(), Some(held));
            assert!(
                !current_view.exists(),
                "the current view leaves before recovery"
            );
            assert!(
                second.is_dir(),
                "the current checkout remains until close can confirm"
            );
            assert!(runner.fleet()["intents"][0]["seat_view_cleaned"].is_null());
            std::fs::remove_dir(blocker).unwrap();
            let closed = close_with_worktree(&runner, &repo, item);
            assert_released(&closed, &second);
            assert!(!Path::new(held).exists());
            assert_eq!(
                std::fs::read(main_box.join("to-overseer.jsonl")).unwrap(),
                notice
            );
            assert_eq!(runner.fleet()["intents"][0]["seat_view_cleaned"], true);
            return;
        }
        assert!(out.status.success(), "{}", stderr(&out));
        assert_eq!(
            main_view.join("synthetic-seat/session.txt").is_file(),
            prior_view == PriorView::Moved
        );
    }
    let saved_checkout = runner.fleet()["intents"][0]["launch_checkout"].clone();
    if matches!(prior_view, PriorView::Historical | PriorView::Unknown) {
        let mut fleet = runner.fleet();
        fleet["intents"][0]
            .as_object_mut()
            .unwrap()
            .remove("launch_checkout");
        runner.write_fleet(&fleet);
    }
    if prior_view == PriorView::Unknown {
        let blocked = reply(&runner.op_fleet_in(
            &repo,
            &terminal_close(item),
            &[("WORKTREE_CLI", &worktree_cli())],
        ));
        assert_eq!(
            blocked["refusal"]["key"], "grant-view-remove-failed",
            "{blocked}"
        );
        assert_eq!(
            refusal_field(&blocked, "path"),
            Some(view.display().to_string())
        );
        assert!(second.is_dir());
        assert!(runner.fleet()["intents"][0]["seat_view_cleaned"].is_null());
        return;
    }
    let closed = close_with_worktree(&runner, &repo, item);
    assert_released(&closed, &second);
    assert!(!view.exists());
    assert!(!main_view.exists());
    assert_eq!(runner.fleet()["intents"][0]["seat_view_cleaned"], true);
    if legacy {
        assert_eq!(saved_checkout["root"], json!(first));
        if cfg!(target_os = "linux") {
            let cleaned = closed["intent"]["observation"]["cleaned_seat_views"]
                .as_array()
                .unwrap();
            assert!(!cleaned.iter().any(|id| id == launch_id), "{closed}");
        }
    }
}

#[test]
fn state_remove_keeps_the_lane_status_file_in_worktree_scratch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (_, wt) = worktree_fixture(&root);
    let state = wt.join("tmp");
    let item = "KEN-STATUS";
    let record = item_record(&state, item);
    let status = state.join("lane-status-KEN-STATUS.md");
    let extra = wt.join("tmp/close-evidence.txt");
    std::fs::write(&record, "{}\n").unwrap();
    std::fs::write(&status, "Status: done\n").unwrap();
    std::fs::write(&extra, "fixture evidence\n").unwrap();
    let out = isolated()
        .current_dir(&wt)
        .env("ORCH_ARCHIVE_ROOT", root.join("archive"))
        .args([
            "--state-dir",
            state.to_str().unwrap(),
            "state",
            "remove",
            "--item",
            item,
            "--archive",
            "tmp/close-evidence.txt",
        ])
        .output()
        .unwrap();
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{answer}");
    assert!(Path::new(answer["result"]["kept"].as_str().unwrap()).is_file());
    assert!(!record.exists());
    assert_eq!(std::fs::read_to_string(status).unwrap(), "Status: done\n");
}

#[test]
fn state_remove_from_main_keeps_the_status_in_a_linked_worktree_tmp() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (repo, wt) = worktree_fixture(&root);
    let tmp = wt.join("tmp");
    std::os::unix::fs::symlink("scratch", &tmp).unwrap();
    std::fs::create_dir(wt.join("scratch")).unwrap();
    let item = "KEN-5974";
    let record = item_record(&tmp, item);
    let status = tmp.join("lane-status-KEN-5974.md");
    let extra = wt.join("scratch/close-evidence.txt");
    std::fs::write(&record, "{}\n").unwrap();
    std::fs::write(&status, "Status: done\n").unwrap();
    std::fs::write(&extra, "fixture evidence\n").unwrap();
    let out = isolated()
        .current_dir(&repo)
        .env("ORCH_ARCHIVE_ROOT", root.join("archive"))
        .args([
            "--state-dir",
            tmp.to_str().unwrap(),
            "state",
            "remove",
            "--item",
            item,
            "--archive",
            extra.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{answer}");
    assert!(Path::new(answer["result"]["kept"].as_str().unwrap()).is_file());
    assert!(!record.exists());
    assert_eq!(std::fs::read_to_string(status).unwrap(), "Status: done\n");
}

#[test]
fn a_close_releases_the_squash_merged_tip_and_keeps_a_later_commit() {
    for (branch, later_commit, unread) in [
        ("lane", false, false),
        ("lane", true, false),
        ("fork-pr-42", false, false),
        ("lane", false, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let server = Server::start(&root, "fleet");
        let mut runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let (repo, wt) = worktree_fixture(runner.state_dir());
        if branch != "lane" {
            git(&wt, &["branch", "-m", branch]);
        }
        let origin = root.join("origin.git");
        git(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        let github_origin = "https://github.com/o/repo.git";
        git(&repo, &["remote", "set-url", "origin", github_origin]);
        git(
            &repo,
            &[
                "config",
                &format!("url.{}.insteadOf", origin.display()),
                github_origin,
            ],
        );
        for path in [&repo, &origin] {
            git(path, &["config", "gc.auto", "0"]);
            git(path, &["config", "maintenance.auto", "false"]);
        }
        std::fs::write(wt.join("feature.txt"), "worker change\n").unwrap();
        git(&wt, &["add", "feature.txt"]);
        commit(&wt, "worker change");
        let merged_head = git(&wt, &["rev-parse", "HEAD"]);
        git(&repo, &["merge", "--squash", branch]);
        commit(&repo, "worker change from the queue");
        git(&repo, &["push", "-q", "origin", "main"]);
        let tip_reaches_main = program("git")
            .current_dir(&repo)
            .args(["merge-base", "--is-ancestor", &merged_head, "origin/main"])
            .output()
            .unwrap();
        assert_eq!(tip_reaches_main.status.code(), Some(1));
        if later_commit {
            std::fs::write(wt.join("follow-up.txt"), "later work\n").unwrap();
            git(&wt, &["add", "follow-up.txt"]);
            commit(&wt, "later work");
        }
        let tip = git(&wt, &["rev-parse", "HEAD"]);
        let admin = PathBuf::from(git(&wt, &["rev-parse", "--absolute-git-dir"]));
        let fetch_head = admin.join("FETCH_HEAD");
        let prior_fetch = format!("{merged_head}\t\tbranch '{branch}'\n");
        std::fs::write(&fetch_head, &prior_fetch).unwrap();
        let bin = root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let outage = root.join("forge-unavailable");
        if unread {
            std::fs::write(&outage, "").unwrap();
        }
        // The forge's merge receipt continues to name the delivered head
        // after the lane makes a new commit.
        write_executable(
            &bin.join("gh"),
            format!(
                r#"#!/bin/sh
case "$1 $2" in
    'auth status') exit 0 ;;
    'api user') printf 'HTTP/2.0 200 OK\n\nfixture\n' ;;
    'pr list')
        if [ -f '{outage}' ]; then
            printf '%s\n' 'fixture upstream unavailable' >&2
            exit 1
        fi
        case " $* " in
            *' --state merged --head lane --base main '*) printf '%s 42\n' '{merged_head}' ;;
        esac ;;
    'pr view')
        case "$3 $4 $5" in
            '42 --json state,baseRefName,headRefOid') printf 'MERGED\tmain\t%s\n' '{merged_head}' ;;
        esac ;;
    *) exit 1 ;;
esac
"#,
                outage = outage.display(),
            ),
        );
        runner.tools = Some(bin);
        runner.env.extend([
            ("WORKTREE_DEFAULT_BRANCH".to_owned(), "main".to_owned()),
            ("GIT_ALLOW_PROTOCOL".to_owned(), "file".to_owned()),
        ]);

        let mut report = close_lane_with_worktree(&runner, &repo, "KEN-W", &wt);
        if unread {
            let observation = &report["intent"]["observation"];
            assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
            assert_eq!(observation["worktree"], "unreadable", "{report}");
            assert_eq!(remaining(observation, "worktree")["path"], json!(wt));
            assert_eq!(std::fs::read_to_string(&fetch_head).unwrap(), prior_fetch);
            std::fs::remove_file(outage).unwrap();
            report = close_with_worktree(&runner, &repo, "KEN-W");
        }
        assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
        assert_eq!(wt.exists(), later_commit, "{report}");
        if later_commit {
            assert_eq!(report["lane"]["kept"], "unmerged", "{report}");
            assert_eq!(git(&wt, &["rev-parse", "HEAD"]), tip);
            assert_eq!(std::fs::read_to_string(&fetch_head).unwrap(), prior_fetch);
        } else {
            assert!(report["lane"]["kept"].is_null(), "{report}");
        }
    }
}

#[test]
fn a_close_keeps_unmerged_work_with_a_local_origin_and_no_origin_head() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let server = Server::start(&root, "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    git(&repo, &["config", "gc.auto", "0"]);
    git(&repo, &["config", "maintenance.auto", "false"]);
    git(
        &repo,
        &["config", "remote.origin.followRemoteHEAD", "never"],
    );
    git(&repo, &["remote", "set-head", "origin", "--delete"]);
    let origin_head = program("git")
        .current_dir(&repo)
        .args(["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"])
        .status()
        .unwrap();
    assert_eq!(origin_head.code(), Some(1));
    std::fs::write(wt.join("unpublished.txt"), "lane work\n").unwrap();
    git(&wt, &["add", "unpublished.txt"]);
    commit(&wt, "unpublished work");
    let tip = git(&wt, &["rev-parse", "HEAD"]);

    // The runner clears the inherited environment. This repository has
    // neither a WORKTREE_DEFAULT_BRANCH setting nor a GitHub origin.
    let report = close_lane_with_worktree(&runner, &repo, "KEN-W", &wt);
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["status"], "done", "{report}");
    assert_eq!(report["lane"]["kept"], "unmerged", "{report}");
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), tip);
}

/// One unread notice a lane wrote to its mailbox under the worktree's
/// ignored `tmp/`, where the shipped `lane-mail` writes it: the row's bytes
/// and the file's path under `wt`.
fn plant_lane_notice(wt: &Path, item: &str) -> (Vec<u8>, PathBuf) {
    let row = format!("{{\"kind\":\"notice\",\"id\":\"n1\",\"item\":\"{item}\"}}\n").into_bytes();
    let dir = wt.join("tmp/lane-mail").join(item);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("to-overseer.jsonl");
    std::fs::write(&path, &row).unwrap();
    (row, path)
}

/// The standing and discharged worktree rows of `intent`'s lane set.
fn worktree_rows(intent: &Value) -> Vec<Value> {
    let standing = intent["lane_obligations"]["standing"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let discharged = intent["lane_obligations"]["discharged"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    standing
        .into_iter()
        .filter(|o| o["kind"] == "worktree")
        .chain(
            discharged
                .into_iter()
                .filter(|d| d["obligation"]["kind"] == "worktree"),
        )
        .collect()
}

/// The lane's worktree is an owned resource of the close, released through
/// the worktree package's `remove` when clean and merged, else kept with
/// its reason on the lane record and the close still settled. Each row
/// varies the fixture worktree: a removal over unmerged commits or a dirty
/// tree loses work, a refusal read as released has the record lie about the
/// disk, and a released worktree with no `kept` or a kept one without its
/// reason leaves prune unable to judge the state. The locked row is the
/// package's own refusal, issued before anything is removed.
#[test]
fn a_close_releases_a_clean_merged_worktree_and_keeps_one_it_would_lose_work_on() {
    type Plant = fn(&Path, &Path);
    /// The lane's `kept` after the close: none for a release, the reason
    /// word, or a refusal carrying the package's keyed line.
    enum Kept {
        Released,
        Reason(&'static str),
        Refusal(&'static str),
    }
    // (name, how the fixture is varied, the observation's worktree word, the
    // lane's `kept`, whether the path still stands)
    let rows: Vec<(&str, Plant, &str, Kept, bool)> = vec![
        (
            "clean and merged: released",
            |_, _| {},
            "released",
            Kept::Released,
            false,
        ),
        (
            "unmerged commits: kept",
            |_, wt| {
                git(
                    wt,
                    &[
                        "-c",
                        "user.email=t@t",
                        "-c",
                        "user.name=t",
                        "commit",
                        "-q",
                        "--allow-empty",
                        "-m",
                        "work",
                    ],
                );
            },
            "kept",
            Kept::Reason("unmerged"),
            true,
        ),
        (
            "an untracked file: kept dirty",
            |_, wt| std::fs::write(wt.join("draft.txt"), "x\n").unwrap(),
            "kept",
            Kept::Reason("dirty"),
            true,
        ),
        (
            "the removal refuses a locked worktree: kept with the refusal",
            |repo, wt| {
                git(repo, &["worktree", "lock", &wt.display().to_string()]);
            },
            "kept",
            Kept::Refusal("worktree-worktree-locked: "),
            true,
        ),
    ];
    for (name, plant, word, kept, stands) in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let (repo, wt) = worktree_fixture(runner.state_dir());
        plant(&repo, &wt);
        let mut fleet = runner.fleet();
        fleet["lanes"] = json!([worktree_lane("KEN-W", &runner, &wt)]);
        runner.write_fleet(&fleet);
        let report = close_with_worktree(&runner, &repo, "KEN-W");
        assert_eq!(report["intent"]["outcome"], "confirmed", "{name}: {report}");
        assert_eq!(report["lane"]["status"], "done", "{name}: {report}");
        assert_eq!(
            report["intent"]["observation"]["worktree"], word,
            "{name}: {report}"
        );
        assert_eq!(wt.exists(), stands, "{name}: the path on disk");
        let lane_kept = report["lane"]["kept"].as_str();
        match kept {
            Kept::Released => assert_eq!(
                lane_kept, None,
                "{name}: a released worktree records no reason"
            ),
            // The package's own keyed line, not the `refused:` prefix alone,
            // which a package that cannot start would also carry.
            Kept::Refusal(line) => assert!(
                lane_kept.is_some_and(|k| k.starts_with("refused:status=1 ") && k.contains(line)),
                "{name}: the package's refusal is recorded: {report}"
            ),
            Kept::Reason(reason) => assert_eq!(lane_kept, Some(reason), "{name}: {report}"),
        }
        let rows = worktree_rows(&report["intent"]);
        assert_eq!(rows.len(), 1, "{name}: one worktree row: {report}");
        assert_eq!(
            rows[0]["obligation"]["path"],
            wt.display().to_string(),
            "{name}: the discharge names the recorded path"
        );
        let by = rows[0]["by"].as_str().unwrap_or_default();
        match kept {
            Kept::Released => assert_eq!(by, "released", "{name}"),
            Kept::Reason(_) | Kept::Refusal(_) => {
                assert!(by.starts_with("kept:"), "{name}: {by}");
            }
        }
        // A locked fixture worktree would stand in the way of the tempdir's
        // removal only through git's own metadata; the directory removes as
        // files.
    }
}

/// A copy of `repo`'s git folder at `at`, its `config` naming `run` as
/// `core.fsmonitor` and as the clean filter its `info/attributes` puts every
/// path through: a git folder a confined lane can make under its own root,
/// from which any git that takes it for its repository or its common folder
/// runs `run`, the filter where no `core.fsmonitor` override reaches.
fn planted_git_folder(repo: &Path, at: &Path, run: &Path) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    let out = program("cp")
        .arg("-R")
        .arg(repo.join(".git"))
        .arg(at)
        .output()
        .expect("cp");
    assert!(out.status.success(), "cp: {}", stderr(&out));
    let config = at.join("config").display().to_string();
    let run = run.display().to_string();
    git(repo, &["config", "--file", &config, "core.fsmonitor", &run]);
    git(
        repo,
        &["config", "--file", &config, "filter.planted.clean", &run],
    );
    std::fs::create_dir_all(at.join("info")).unwrap();
    std::fs::write(at.join("info/attributes"), "* filter=planted\n").unwrap();
}

/// The tracked `.gitignore` of `wt` given another modification time, its
/// bytes unchanged: a status read refreshes its index entry, reading the
/// file through its filter, and writes the index.
fn restat(wt: &Path) {
    let past = std::time::SystemTime::now() - Duration::from_secs(600);
    std::fs::File::options()
        .write(true)
        .open(wt.join(".gitignore"))
        .unwrap()
        .set_modified(past)
        .unwrap();
}

/// A confined lane may write its root's `.git` file, its own admin folder
/// under the common git folder, and a hooks folder the common one lacked at
/// launch. The close's git reads of the lane's worktree run unconfined, as
/// the operator, so they take their git folders from the overseer's own
/// checkout and run no program a lane named: a `.git` leading outside that
/// checkout's `worktrees/` and a worktree configuration holding any key but
/// the worktree package's own keep the worktree, as does a rewritten admin
/// `commondir`. A planted hook stays unread while the worktree package
/// removes the checkout. Each row's lane write names a
/// program that writes a marker under the row's temporary root; no marker
/// may stand after the close.
#[test]
fn a_close_runs_no_program_a_lane_planted_in_its_git_folders() {
    type Plant = fn(&Path, &Path, &Path);
    /// The worktree's end: kept with the close's own word or released.
    enum End {
        Kept(&'static str),
        Released,
    }
    // (name, the lane's write, the worktree's end)
    let rows: Vec<(&str, Plant, End)> = vec![
        (
            "the root's .git names a git folder under the root",
            |repo, wt, run| {
                // Shaped as a linked worktree's admin folder, so the
                // gitfile's parser takes it and its place alone refuses it.
                let planted = wt.join("tmp/planted/.git");
                planted_git_folder(repo, &planted, run);
                let admin = planted.join("worktrees/wt");
                let gitfile = format!("gitdir: {}\n", admin.display());
                std::fs::write(wt.join(".git"), gitfile).unwrap();
            },
            End::Kept("git-dir-foreign"),
        ),
        (
            "its admin folder's commondir names a git folder under the root",
            |repo, wt, run| {
                let planted = wt.join("tmp/planted.git");
                planted_git_folder(repo, &planted, run);
                let commondir = format!("{}\n", planted.display());
                std::fs::write(repo.join(".git/worktrees/wt/commondir"), commondir).unwrap();
                restat(wt);
            },
            End::Kept("git-dir-foreign"),
        ),
        (
            "a worktree configuration under extensions.worktreeConfig",
            |repo, _, run| {
                git(repo, &["config", "extensions.worktreeConfig", "true"]);
                git(
                    repo,
                    &[
                        "config",
                        "--file",
                        ".git/worktrees/wt/config.worktree",
                        "core.fsmonitor",
                        &run.display().to_string(),
                    ],
                );
            },
            End::Kept("worktree-config"),
        ),
        (
            "a post-index-change hook where no hooks folder stood at launch",
            |repo, wt, run| {
                let hooks = repo.join(".git/hooks");
                std::fs::remove_dir_all(&hooks).unwrap();
                std::fs::create_dir(&hooks).unwrap();
                std::os::unix::fs::symlink(run, hooks.join("post-index-change")).unwrap();
                restat(wt);
            },
            End::Released,
        ),
    ];
    for (name, plant, end) in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let (repo, wt) = worktree_fixture(runner.state_dir());
        let marker = runner.state_dir().join("planted-ran");
        let run = runner.state_dir().join("planted-program");
        write_executable(
            &run,
            format!("#!/bin/sh\necho \"$0\" >> '{}'\n", marker.display()),
        );
        plant(&repo, &wt, &run);
        let mut fleet = runner.fleet();
        fleet["lanes"] = json!([worktree_lane("KEN-P", &runner, &wt)]);
        runner.write_fleet(&fleet);
        let report = close_with_worktree(&runner, &repo, "KEN-P");
        assert!(
            !marker.exists(),
            "{name}: the close ran the lane's program: {report}"
        );
        assert_eq!(report["intent"]["outcome"], "confirmed", "{name}: {report}");
        let kept = report["lane"]["kept"].as_str();
        match end {
            End::Kept(word) => assert_eq!(kept, Some(word), "{name}: {report}"),
            End::Released => assert_eq!(kept, None, "{name}: {report}"),
        }
        assert_eq!(
            wt.exists(),
            !matches!(end, End::Released),
            "{name}: the worktree on disk"
        );
    }
}

/// A lane may hold a worktree of another repository than the overseer's:
/// a connected repository's, or a second clone's. Its row then carries the
/// common git folder its registration read (`checkout_common`), and the
/// close pins its reads to that folder and removes a clean, merged worktree
/// from that repository's main checkout. Trust reaches no further than the
/// row: a `.git` leading into a third repository's `worktrees/`, a row
/// that records no folder over a `.git` leading under the lane's own root,
/// the recorded folder's `worktrees/` replaced by a link (a lane may write
/// that folder), and a recorded folder not named `.git` keep the worktree
/// `git-dir-foreign` and run no program planted there. The release of the
/// first row runs from the recorded repository's main checkout, never the
/// overseer's.
#[test]
fn a_close_releases_a_worktree_of_the_repository_its_row_records() {
    type Plant = fn(&Path, &Path, &Path, &Path);
    // The folder the row records, from (that repository, a third folder).
    type Record = fn(&Path, &Path) -> Option<PathBuf>;
    let its_own: Record = |repo, _| Some(std::fs::canonicalize(repo.join(".git")).unwrap());
    // (name, the folder the row records, the lane's write as (that
    // repository, the worktree, the program, a third folder), the word the
    // worktree is kept with, none for a release)
    let rows: Vec<(&str, Record, Plant, Option<&str>)> = vec![
        (
            "a clean, merged worktree of the recorded repository",
            its_own,
            |_, _, _, _| {},
            None,
        ),
        (
            "its .git leads into a third repository's worktrees/",
            its_own,
            |repo, wt, run, third| {
                let planted = third.join(".git");
                planted_git_folder(repo, &planted, run);
                let gitfile = format!("gitdir: {}\n", planted.join("worktrees/wt").display());
                std::fs::write(wt.join(".git"), gitfile).unwrap();
            },
            Some("git-dir-foreign"),
        ),
        (
            "no recorded folder, its .git leading under its own root",
            |_, _| None,
            |repo, wt, run, _| {
                let planted = wt.join("tmp/planted/.git");
                planted_git_folder(repo, &planted, run);
                let gitfile = format!("gitdir: {}\n", planted.join("worktrees/wt").display());
                std::fs::write(wt.join(".git"), gitfile).unwrap();
            },
            Some("git-dir-foreign"),
        ),
        (
            "the recorded repository's worktrees/ a link into a third's",
            its_own,
            |repo, wt, run, third| {
                let planted = third.join(".git");
                planted_git_folder(repo, &planted, run);
                let worktrees = repo.join(".git/worktrees");
                std::fs::rename(&worktrees, repo.join(".git/moved")).unwrap();
                std::os::unix::fs::symlink(planted.join("worktrees"), &worktrees).unwrap();
                restat(wt);
            },
            Some("git-dir-foreign"),
        ),
        (
            "a recorded folder not named .git, a link to the repository's",
            |repo, third| {
                let link = third.join("common");
                std::os::unix::fs::symlink(repo.join(".git"), &link).unwrap();
                Some(link)
            },
            |_, _, _, _| {},
            Some("git-dir-foreign"),
        ),
    ];
    for (name, record, plant, kept) in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let [own, other, third] = ["a", "b", "c"].map(|name| {
            let at = runner.state_dir().join(name);
            std::fs::create_dir_all(&at).unwrap();
            at
        });
        let overseer = repository_fixture(&own);
        let (repo, wt) = worktree_fixture(&other);
        let marker = runner.state_dir().join("planted-ran");
        let run = runner.state_dir().join("planted-program");
        write_executable(
            &run,
            format!("#!/bin/sh\necho \"$0\" >> '{}'\n", marker.display()),
        );
        plant(&repo, &wt, &run, &third);
        let mut row = worktree_lane("KEN-C", &runner, &wt);
        if let Some(common) = record(&repo, &third) {
            row["checkout_common"] = json!(common.display().to_string());
        }
        let mut fleet = runner.fleet();
        fleet["lanes"] = json!([row]);
        runner.write_fleet(&fleet);
        let report = close_with_worktree(&runner, &overseer, "KEN-C");
        assert!(
            !marker.exists(),
            "{name}: the close ran the lane's program: {report}"
        );
        match kept {
            None => assert_released(&report, &wt),
            Some(word) => assert_kept(&report, &wt, word),
        }
    }
}

/// A merged idle local lane as the close finds it: its launch confirmed,
/// its fleet row naming its worktree, its merge cycle and its repository,
/// its item Verifying on its tracker with only a post-merge box open, and
/// its live state record standing. The worktree package as planted records
/// whether the harness runs when the release asks it to remove the
/// worktree, then removes it.
struct MergedLane {
    runner: Runner,
    repo: PathBuf,
    wt: PathBuf,
    pid: u32,
    attempt: String,
    record: PathBuf,
    saw: PathBuf,
    cli: String,
    server: Server,
    _dir: tempfile::TempDir,
}

impl MergedLane {
    fn new() -> MergedLane {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner::new(&server, "stub-confirm");
        let replies = runner.state_dir().join("linear.json");
        let item = json!({
            "issues bulk-get": {"body": {"issues": {"nodes": [
                {"identifier": "KEN-2139", "state": {"type": "started"}, "description": POST_MERGE_ONLY, "children": {"nodes": []}}
            ]}}},
            "graphql BoxItem": {"body": {"issue": {"description": POST_MERGE_ONLY, "state": {"name": "Verifying", "type": "started"}}}},
        });
        std::fs::write(&replies, item.to_string()).unwrap();
        runner.env = vec![
            (
                "OVERSEE_WATCH_TRACKER".to_owned(),
                fixtures()
                    .join("linear-fixture/linear.sh")
                    .display()
                    .to_string(),
            ),
            (
                "LINEAR_FAKE_REPLIES".to_owned(),
                replies.display().to_string(),
            ),
            (
                "LINEAR_FAKE_LOG".to_owned(),
                runner.state_dir().join("linear.log").display().to_string(),
            ),
        ];
        let repo = runner.state_dir().to_path_buf();
        git(&repo, &["init", "-q", "-b", "main"]);
        seed_release_repository(&repo);
        runner.init_fleet();
        let tools = dir.path().join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        write_executable(
            &tools.join("gh"),
            format!("#!/bin/sh\n{GH_REPO_VIEW}exit 4\n"),
        );
        runner.tools = Some(tools);
        let wt = dir.path().join("wt");
        add_fixture_worktree(&repo, &wt);
        let launched = effect_report(&runner.op_fleet(&launch_request("KEN-2139", &wt)));
        assert_eq!(launched["intent"]["outcome"], "confirmed", "{launched}");
        let view = launched["intent"]["seat_view"].as_str().unwrap_or_default();
        if cfg!(target_os = "linux") {
            assert!(Path::new(view).is_dir(), "{launched}");
        }
        let pid = launched["lane"]["launch"]["pid"].as_u64().unwrap() as u32;
        let mut fleet = runner.fleet();
        let session_since = fleet["lanes"][0]["session_since"].as_str().unwrap();
        let attempt = fleet["lanes"][0]["launch_attempt"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(launched["intent"]["id"], attempt);
        let pull = json!({"number": 7, "state": "closed", "body": "", "merged_at": session_since});
        write_executable(
            &dir.path().join("tools/gh"),
            format!(
                "#!/bin/sh\n{GH_REPO_VIEW}case \"$*\" in 'auth status') exit 0;; 'api user') printf '%s\\n' fixture; exit 0;; 'api repos/o/r/pulls/7') printf '%s\\n' {}; exit 0;; esac\nexit 4\n",
                agent_runtime::launch::shell_quote(&pull.to_string()),
            ),
        );
        fleet["lanes"][0]["cycle"] = json!({"pr": 7, "stamps": {"merged": session_since}});
        fleet["lanes"][0]["repo"] = json!("o/r");
        runner.write_fleet(&fleet);
        let record = support::item_record(runner.state_dir(), "KEN-2139");
        std::fs::write(&record, "{}\n").unwrap();
        let saw = runner.state_dir().join("release-saw-harness");
        let cli = runner.state_dir().join("worktree-recording");
        write_executable(
            &cli,
            format!(
                "#!/bin/sh\nif [ \"$1\" = remove ]; then if kill -0 {pid} 2>/dev/null; then echo live; elif [ -e {} ]; then echo seat-view-remains; else echo gone; fi > '{}'; fi\nexec '{}' \"$@\"\n",
                agent_runtime::launch::shell_quote(view),
                saw.display(),
                worktree_cli()
            ),
        );
        MergedLane {
            runner,
            repo,
            wt,
            pid,
            attempt,
            record,
            saw,
            cli: cli.display().to_string(),
            server,
            _dir: dir,
        }
    }

    fn close(&self) -> Value {
        let close = json!({"op": "close-lane", "item": "KEN-2139"});
        let worktree = [("WORKTREE_CLI", self.cli.as_str())];
        reply(&self.runner.op_fleet_in(&self.repo, &close, &worktree))
    }

    /// The close refused the lane at its idle screen, touching neither the
    /// harness nor the worktree.
    fn assert_refused(&self, case: &str, answer: &Value) {
        assert_eq!(answer["refusal"]["key"], "lane-live", "{case}: {answer}");
        assert_eq!(
            refusal_field(answer, "state"),
            Some("idle".to_owned()),
            "{case}: {answer}"
        );
        assert!(live(self.pid), "{case}: a refused close stops nothing");
        assert!(self.wt.exists(), "{case}: a refused close removes nothing");
    }

    /// The close ended the lane on its merge, its harness stopped before
    /// the worktree's release, so the session never runs on in a removed
    /// directory.
    fn assert_closed(&self, answer: &Value) {
        assert_eq!(answer["result"]["word"], "closed", "{answer}");
        assert!(!live(self.pid), "the harness is stopped");
        assert!(!self.wt.exists(), "the clean merged worktree is released");
        assert_eq!(
            std::fs::read_to_string(&self.saw).unwrap().trim(),
            "gone",
            "the process and seat view end before the worktree's release: {answer}"
        );
    }
}

/// An idle local lane whose merge landed, its item still open on its
/// tracker and its worktree standing: while the item's live state record
/// stands the lane may be at work on it, so `close-lane` refuses
/// `lane-live state=idle`. Once the item's close-out removed that record
/// the close ends the lane on its merge.
#[test]
fn a_merged_lane_whose_close_out_is_done_is_stopped_before_its_worktree_is_released() {
    for pane_gone in [false, true] {
        let lane = MergedLane::new();
        lane.assert_refused("the record standing", &lane.close());
        let removed = lane.runner.run_in(
            &lane.repo,
            &["state", "remove", "--item", "KEN-2139", "--merged", "o/r#7"],
            &[
                ("AGENT_RUNTIME_CONFINED", "0"),
                ("KENDEX_LANE_ATTEMPT", &lane.attempt),
            ],
        );
        assert!(removed.status.success(), "{}", stderr(&removed));
        if pane_gone {
            let fleet = lane.runner.fleet();
            let pane = fleet["lanes"][0]["launch"]["pane"].as_str().unwrap();
            let killed = tmux(&lane.server.socket, &["kill-pane", "-t", pane]);
            assert!(killed.status.success(), "{}", stderr(&killed));
        }
        let answer = lane.close();
        lane.assert_closed(&answer);
        let close = &answer["result"]["effect"]["report"]["intent"]["close"];
        assert_eq!(close["source"], "merged", "{answer}");
    }
}

/// A confined lane's close-out stamps its item's record, which its grants
/// hold, where an unconfined one removes it. The close refuses the
/// earlier attempt's stamp even when its clock places it in the current
/// attempt. Once this attempt's confined `state remove` stamped the record
/// the close ends the lane on its merge with the record standing for the
/// open item and its post-merge box left to the verification duty.
#[test]
fn a_confined_lanes_close_out_stamp_of_this_attempt_ends_its_merged_lane() {
    let lane = MergedLane::new();
    let mut fleet = lane.runner.fleet();
    fleet["lanes"][0]["launched_at"] = json!("2000-01-01T00:00:00Z");
    lane.runner.write_fleet(&fleet);
    std::fs::write(
        &lane.record,
        json!({
            "closed_out_at": fleet["lanes"][0]["session_since"],
            "close_out_attempt": "launch-session:KEN-2139:outgoing",
            "close_out_delivery": {"repo": "o/r", "pr": 7},
        })
        .to_string(),
    )
    .unwrap();
    lane.assert_refused("an earlier attempt's stamp", &lane.close());

    let removed = lane.runner.run_in(
        &lane.repo,
        &["state", "remove", "--item", "KEN-2139", "--merged", "o/r#7"],
        &[
            ("AGENT_RUNTIME_CONFINED", "1"),
            ("KENDEX_LANE_ATTEMPT", &lane.attempt),
        ],
    );
    assert_eq!(
        String::from_utf8_lossy(&removed.stdout),
        "state-remove: left cause=confined owner=overseer\n",
        "{}",
        String::from_utf8_lossy(&removed.stderr)
    );
    lane.assert_closed(&lane.close());
    assert!(lane.record.exists(), "the open item's record stays");
    let tracker = std::fs::read_to_string(lane.runner.state_dir().join("linear.log")).unwrap();
    assert!(
        tracker.lines().any(|l| l.starts_with("graphql")),
        "the close read the item's boxes: {tracker}"
    );
    assert!(
        !tracker.lines().any(|l| l.starts_with("issues complete")),
        "the post-merge box is left to the verification duty: {tracker}"
    );
}

/// A merged item's Done-when with its branch-provable box ticked with its
/// evidence and its post-merge box open: merge-pr's completion has run.
const POST_MERGE_ONLY: &str = "## Done when\n- [x] branch proof\n  Evidence: branch tests\n- [ ] Post-merge: health; Where: logs; Why after merge: deployment; Deadline: 2026-10-02T00:00:00Z";

/// The value of the refusal's field `name`.
fn refusal_field(answer: &Value, name: &str) -> Option<String> {
    answer["refusal"]["fields"]
        .as_array()?
        .iter()
        .find(|pair| pair[0] == name)
        .and_then(|pair| pair[1].as_str())
        .map(str::to_owned)
}

/// The dirty read lists every untracked file whatever the repository's
/// `status.showUntrackedFiles` setting, so a draft that setting hides from
/// a plain `git status` still keeps the worktree: a listing that obeys the
/// setting would read the tree clean, and the close would delete the draft
/// with the worktree.
#[test]
fn a_close_keeps_a_worktree_whose_untracked_draft_git_status_config_hides() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    git(&wt, &["config", "status.showUntrackedFiles", "no"]);
    let draft = wt.join("draft.txt");
    std::fs::write(&draft, "x\n").unwrap();
    assert_eq!(
        git(&wt, &["status", "--porcelain"]),
        "",
        "the probe's draft is hidden from a plain status"
    );
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([worktree_lane("KEN-H", &runner, &wt)]);
    runner.write_fleet(&fleet);
    let report = close_with_worktree(&runner, &repo, "KEN-H");
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["status"], "done", "{report}");
    assert_eq!(
        report["intent"]["observation"]["worktree"], "kept",
        "{report}"
    );
    assert_eq!(report["lane"]["kept"], "dirty", "{report}");
    assert!(
        draft.exists(),
        "untracked work deleted under status.showUntrackedFiles=no"
    );
}

/// A person's file at a gitlink's path (a vendored submodule turned into
/// one script, not yet staged) reads to git as an unpopulated gitlink, and
/// `submodule.<name>.ignore=all` hides its ` T` line from a status read
/// without `--ignore-submodules=none`. The close reads it dirt and keeps
/// the worktree, the file intact.
#[test]
fn a_close_keeps_a_worktree_whose_file_over_an_ignored_gitlink_is_dirt() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let source = submodule_source(runner.state_dir(), "sub-source");
    add_submodule(&repo, &source, "sub", Some("all"));
    merge_main(&repo, &wt);
    let file = wt.join("sub");
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, "person's file\n").unwrap();
    assert_eq!(
        git(&wt, &["status", "--porcelain", "--untracked-files=all"]),
        "",
        "the producer's ignore setting hides the replaced gitlink"
    );
    assert_eq!(
        pinned_status(&wt).trim(),
        "T sub",
        "the pinned read lists it"
    );
    let report = close_lane_with_worktree(&runner, &repo, "KEN-T", &wt);
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["status"], "done", "{report}");
    assert_eq!(report["lane"]["kept"], "dirty", "{report}");
    assert_eq!(
        std::fs::read_to_string(&file).ok().as_deref(),
        Some("person's file\n"),
        "the file at the gitlink path stands"
    );
}

/// The keep reads the worktree's module store and its populated gitlinks,
/// whatever the nested repositories' settings say: a nested submodule's own
/// `.gitmodules` `ignore=all` empties the superproject's pinned status
/// listing for a draft in the inner tree, so a keep reading that listing
/// would read the tree clean and the package's forced removal would delete
/// the draft with the worktree.
#[test]
fn a_close_keeps_a_worktree_whose_nested_submodule_setting_hides_a_draft() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let inner = submodule_source(runner.state_dir(), "inner-source");
    let middle = submodule_source(runner.state_dir(), "middle-source");
    add_submodule(&middle, &inner, "inner", Some("all"));
    add_submodule(&repo, &middle, "sub", None);
    merge_main(&repo, &wt);
    init_submodules(&wt);
    let draft = wt.join("sub/inner/draft.txt");
    std::fs::write(&draft, "x\n").unwrap();
    assert_eq!(
        pinned_status(&wt),
        "",
        "the probe's draft is hidden by the nested submodule's ignore=all"
    );
    let report = close_lane_with_worktree(&runner, &repo, "KEN-N", &wt);
    assert_kept(&report, &wt, "submodules");
    assert_eq!(
        std::fs::read(&draft).ok().as_deref(),
        Some(b"x\n".as_slice()),
        "the nested submodule draft was deleted under a nested setting"
    );
}

/// A submodule's commits are the worktree's as much as its files. A lane
/// commits inside a submodule and merges the gitlink bump, so the
/// superproject's `rev-list` pre-check reads the worktree merged and its
/// status listing clean, while the submodule commit's only copy is the
/// worktree's submodule store; a forced removal over it would leave `main`
/// naming a commit that exists nowhere.
#[test]
fn a_close_keeps_a_worktree_whose_submodule_holds_an_unpushed_commit() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let source = submodule_source(runner.state_dir(), "sub-source");
    add_submodule(&repo, &source, "sub", None);
    merge_main(&repo, &wt);
    init_submodules(&wt);
    let (work, store) = unpushed_submodule_commit(&repo, &wt);
    assert_eq!(
        pinned_status(&wt),
        "",
        "the probe's superproject listing reads clean"
    );
    assert_eq!(
        git(&repo, &["rev-parse", "main"]),
        git(&wt, &["rev-parse", "HEAD"]),
        "the probe's gitlink bump is merged"
    );
    let report = close_lane_with_worktree(&runner, &repo, "KEN-C", &wt);
    assert_kept(&report, &wt, "submodules");
    assert!(
        store.is_dir(),
        "the submodule store was deleted: {}",
        store.display()
    );
    assert_eq!(
        git(&wt.join("sub"), &["rev-parse", "HEAD"]),
        work,
        "the submodule's unpushed commit was lost"
    );
}

/// A gitlink never initialized, with no store and no populated directory,
/// has nothing to lose, so a clean merged worktree whose `.gitmodules`
/// names one is released, as git's own unforced removal removes it; every
/// gitlink read as a populated submodule would keep every worktree of a
/// repository with submodules, and no lane there would ever be released.
#[test]
fn a_close_releases_a_clean_worktree_whose_submodule_was_never_initialized() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let source = submodule_source(runner.state_dir(), "sub-source");
    add_submodule(&repo, &source, "sub", None);
    merge_main(&repo, &wt);
    assert!(
        git(&wt, &["ls-files", "--stage"]).contains("160000 "),
        "the probe's index holds the gitlink"
    );
    assert!(
        !wt.join("sub/.git").exists(),
        "the probe's submodule is populated"
    );
    let report = close_lane_with_worktree(&runner, &repo, "KEN-U", &wt);
    assert_released(&report, &wt);
}

/// The keep reads the index's gitlink, which no activation setting changes:
/// `submodule.<name>.active=false`, or a `submodule.active` pattern
/// excluding the submodule with the entry's own `active` unset
/// (gitsubmodules(7) § Active submodules), makes `git submodule status`
/// prefix a populated submodule `-`, so a keep reading that status would
/// read it absent, with the nested `ignore=all` emptying the pinned status,
/// and the forced removal would delete the inner draft.
#[test]
fn a_close_keeps_a_worktree_whose_submodule_activation_setting_hides_a_nested_draft() {
    // (name, the settings written to the worktree's config after `submodule
    // update --init` wrote `submodule.sub.active=true`)
    let rows: [(&str, &[&[&str]]); 2] = [
        (
            "submodule.sub.active=false",
            &[&["config", "submodule.sub.active", "false"]],
        ),
        (
            "submodule.active=:(exclude)sub",
            &[
                &["config", "--unset", "submodule.sub.active"],
                &["config", "submodule.active", ":(exclude)sub"],
            ],
        ),
    ];
    for (name, settings) in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let (repo, wt) = worktree_fixture(runner.state_dir());
        let inner = submodule_source(runner.state_dir(), "inner-source");
        let middle = submodule_source(runner.state_dir(), "middle-source");
        add_submodule(&middle, &inner, "inner", Some("all"));
        add_submodule(&repo, &middle, "sub", None);
        merge_main(&repo, &wt);
        init_submodules(&wt);
        for setting in settings {
            git(&wt, setting);
        }
        let draft = wt.join("sub/inner/draft.txt");
        std::fs::write(&draft, "x\n").unwrap();
        assert!(
            git(&wt, &["submodule", "status"]).starts_with('-'),
            "{name}: the probe's populated submodule lists as uninitialized"
        );
        assert_eq!(
            pinned_status(&wt),
            "",
            "{name}: the probe's draft is hidden by the nested ignore=all"
        );
        let report = close_lane_with_worktree(&runner, &repo, "KEN-A", &wt);
        assert_kept(&report, &wt, "submodules");
        assert_eq!(
            std::fs::read(&draft).ok().as_deref(),
            Some(b"x\n".as_slice()),
            "{name}: the nested draft was deleted under an activation setting"
        );
    }
}

/// The index's gitlink names the submodule's module store whatever the
/// activation setting says. A lane commits inside its submodule and merges
/// the gitlink bump, and `submodule.sub.active=false` makes `git submodule
/// status` list the populated submodule `-`, so a keep reading that status
/// would read it absent and the superproject merged and clean, and the
/// forced removal would delete the worktree's module store, the commit's
/// only copy.
#[test]
fn a_close_keeps_a_worktree_whose_inactive_submodule_holds_an_unpushed_commit() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let source = submodule_source(runner.state_dir(), "sub-source");
    add_submodule(&repo, &source, "sub", None);
    merge_main(&repo, &wt);
    init_submodules(&wt);
    let (work, store) = unpushed_submodule_commit(&repo, &wt);
    git(&wt, &["config", "submodule.sub.active", "false"]);
    assert!(
        git(&wt, &["submodule", "status"]).starts_with('-'),
        "the probe's populated submodule lists as uninitialized"
    );
    assert_eq!(
        pinned_status(&wt),
        "",
        "the probe's superproject listing reads clean"
    );
    let report = close_lane_with_worktree(&runner, &repo, "KEN-I", &wt);
    assert_kept(&report, &wt, "submodules");
    assert!(
        commit_in_store(&store, &work),
        "the submodule's unpushed commit {work} is gone with its store {}",
        store.display()
    );
}

/// `git submodule deinit` empties the submodule's directory and leaves its
/// module store under the worktree's git directory, which the keep reads.
/// The deinitialized entry lists `-`, its `.git` is gone with the tree and
/// the pinned status lists nothing, so a keep reading `submodule status` or
/// the populated directory alone would release the worktree, and the forced
/// removal would delete the store, the only copy of a commit made inside
/// the submodule, and a draft a person wrote into the emptied directory.
#[test]
fn a_close_keeps_a_worktree_whose_deinitialized_submodule_left_its_store() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let source = submodule_source(runner.state_dir(), "sub-source");
    add_submodule(&repo, &source, "sub", None);
    merge_main(&repo, &wt);
    init_submodules(&wt);
    let (work, store) = unpushed_submodule_commit(&repo, &wt);
    git(&wt, &["submodule", "deinit", "-q", "sub"]);
    let draft = wt.join("sub/draft.txt");
    std::fs::write(&draft, "x\n").unwrap();
    assert!(
        !wt.join("sub/.git").exists(),
        "the probe's deinit left the submodule populated"
    );
    assert_eq!(
        pinned_status(&wt),
        "",
        "the probe's draft under the gitlink is listed by nothing"
    );
    let report = close_lane_with_worktree(&runner, &repo, "KEN-D", &wt);
    assert_kept(&report, &wt, "submodules");
    assert_eq!(
        std::fs::read(&draft).ok().as_deref(),
        Some(b"x\n".as_slice()),
        "the draft written after deinit was deleted"
    );
    assert!(
        commit_in_store(&store, &work),
        "the submodule's unpushed commit {work} is gone with its store {}",
        store.display()
    );
}

/// The keep reads the module store and the populated gitlinks of the index,
/// so a submodule a person cloned by hand into the gitlink path, its
/// repository a `.git` directory inside the worktree's tree and no store
/// under the worktree's git directory, keeps the worktree as git's own
/// unforced removal refuses it; a keep reading the store alone would
/// release it, and the forced removal would delete the clone with a draft
/// its nested `ignore=all` hides from the pinned status.
#[test]
fn a_close_keeps_a_worktree_whose_submodule_is_a_clone_with_no_store() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let inner = submodule_source(runner.state_dir(), "inner-source");
    let middle = submodule_source(runner.state_dir(), "middle-source");
    add_submodule(&middle, &inner, "inner", Some("all"));
    add_submodule(&repo, &middle, "sub", None);
    merge_main(&repo, &wt);
    let sub = wt.join("sub");
    git(&wt, &["clone", "-q", &middle.display().to_string(), "sub"]);
    init_submodules(&sub);
    let draft = sub.join("inner/draft.txt");
    std::fs::write(&draft, "x\n").unwrap();
    assert!(
        sub.join(".git").is_dir(),
        "the probe's clone is no repository of its own"
    );
    let modules = git(
        &wt,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "modules",
        ],
    );
    assert!(
        !Path::new(&modules).exists(),
        "the probe's worktree holds a module store: {modules}"
    );
    assert_eq!(
        pinned_status(&wt),
        "",
        "the probe's draft is hidden by the nested ignore=all"
    );
    let report = close_lane_with_worktree(&runner, &repo, "KEN-H", &wt);
    assert_kept(&report, &wt, "submodules");
    assert_eq!(
        std::fs::read(&draft).ok().as_deref(),
        Some(b"x\n".as_slice()),
        "the hand clone's nested draft was deleted"
    );
}

/// The keep reads no `.gitmodules`, so a gitlink with no mapping there, an
/// embedded repository `git add` took as one, is judged like any other and
/// a clean merged worktree is released. A read through `.gitmodules` (`git
/// submodule status`) exits 128 on the unmapped gitlink, which would hold
/// the worktree `worktree-unreadable` on every repeat and the lane would
/// never end.
#[test]
fn a_close_releases_a_clean_worktree_whose_gitlink_has_no_gitmodules_mapping() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let embedded = repo.join("emb");
    git(&repo, &["init", "-q", "-b", "main", "emb"]);
    std::fs::write(embedded.join("tracked.txt"), "o\n").unwrap();
    git(&embedded, &["add", "tracked.txt"]);
    commit(&embedded, "base");
    git(&repo, &["add", "emb"]);
    commit(&repo, "embedded");
    merge_main(&repo, &wt);
    let unmapped = program("git")
        .current_dir(&wt)
        .args(["submodule", "status"])
        .output()
        .expect("git");
    assert!(
        !unmapped.status.success(),
        "the probe's gitlink has a .gitmodules mapping: {}",
        String::from_utf8_lossy(&unmapped.stdout)
    );
    assert_eq!(pinned_status(&wt), "", "the probe's tree reads clean");
    let report = close_lane_with_worktree(&runner, &repo, "KEN-G", &wt);
    assert_released(&report, &wt);
}

/// The removal goes through the worktree package, which moves a lane's
/// mailboxes to the main checkout's `tmp/lane-mail/` before git deletes the
/// tree, so an unread notice under the worktree's ignored `tmp/`, invisible
/// to the dirty read, outlives the removal where the overseer's watch reads
/// a removed lane's mail; a raw `git worktree remove` would delete the
/// notice before its reader took it.
#[test]
fn a_close_releasing_a_worktree_moves_its_unread_lane_mail_to_the_main_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let (row, _) = plant_lane_notice(&wt, "KEN-M");
    assert_eq!(
        git(&wt, &["status", "--porcelain", "--untracked-files=all"]),
        "",
        "the probe's mailbox is under the ignored tmp/: the dirty read does not keep it"
    );
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([worktree_lane("KEN-M", &runner, &wt)]);
    runner.write_fleet(&fleet);
    let report = close_with_worktree(&runner, &repo, "KEN-M");
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["status"], "done", "{report}");
    assert_eq!(
        report["intent"]["observation"]["worktree"], "released",
        "{report}"
    );
    assert_eq!(report["lane"].get("kept"), None, "{report}");
    assert_eq!(report["lane"].get("kept_mail"), None, "{report}");
    assert!(!wt.exists(), "the worktree was released");
    let moved = repo.join("tmp/lane-mail/KEN-M/to-overseer.jsonl");
    assert_eq!(
        std::fs::read(&moved).ok(),
        Some(row),
        "unread lane mail was deleted instead of kept or moved: {}",
        moved.display()
    );
}

/// A linked worktree's mailbox moves during close. It must carry its
/// unread notice to the main checkout without the lane's GitHub token.
#[test]
fn a_confirmed_close_does_not_move_the_lanes_gh_token_into_the_main_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let (row, notice) = plant_lane_notice(&wt, "KEN-G");
    std::fs::write(notice.with_file_name("gh-token"), "fixture-token\n").unwrap();

    let report = close_lane_with_worktree(&runner, &repo, "KEN-G", &wt);
    assert_released(&report, &wt);
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let moved = repo.join("tmp/lane-mail/KEN-G/to-overseer.jsonl");
    assert_eq!(std::fs::read(&moved).unwrap(), row);
    let tokens = program("find")
        .arg(&repo)
        .args(["-name", "gh-token"])
        .output()
        .unwrap();
    assert!(tokens.status.success(), "{}", stderr(&tokens));
    assert!(
        tokens.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&tokens.stdout)
    );
}

/// The package's rc 2: a lane mailbox the package cannot move to the main
/// checkout's refuses the removal with nothing removed, and the close keeps
/// the worktree `mail-unmoved`, the notice where the lane wrote it.
#[test]
fn a_close_keeps_a_worktree_whose_lane_mail_cannot_be_moved() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let (row, notice) = plant_lane_notice(&wt, "KEN-R");
    // The main checkout's mailbox directory stands but takes no entry.
    let main_mail = repo.join("tmp/lane-mail");
    std::fs::create_dir_all(&main_mail).unwrap();
    std::fs::set_permissions(&main_mail, std::fs::Permissions::from_mode(0o500)).unwrap();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([worktree_lane("KEN-R", &runner, &wt)]);
    runner.write_fleet(&fleet);
    let report = close_with_worktree(&runner, &repo, "KEN-R");
    std::fs::set_permissions(&main_mail, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["status"], "done", "{report}");
    assert_eq!(
        report["intent"]["observation"]["worktree"], "kept",
        "{report}"
    );
    assert_eq!(report["lane"]["kept"], "mail-unmoved", "{report}");
    assert!(wt.exists(), "nothing was removed");
    assert_eq!(
        std::fs::read(&notice).ok(),
        Some(row),
        "the notice stands where the lane wrote it"
    );
    assert!(
        !main_mail.join("KEN-R").exists(),
        "no mailbox reached the main checkout"
    );
}

/// The package's rc 3: a mailbox that cannot join the one already in the
/// main checkout is kept beside it, the worktree removed all the same, and
/// the close records where the package kept it on the lane as `kept_mail`,
/// the mail readable there.
#[test]
fn a_close_releasing_a_worktree_records_the_lane_mail_kept_beside_the_main_checkouts() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let (row, _) = plant_lane_notice(&wt, "KEN-J");
    // The main checkout's mailbox for the item is one no mail can join:
    // its to-overseer.jsonl a symlink, which the package's join refuses.
    let main_box = repo.join("tmp/lane-mail/KEN-J");
    std::fs::create_dir_all(&main_box).unwrap();
    std::os::unix::fs::symlink("/nonexistent", main_box.join("to-overseer.jsonl")).unwrap();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([worktree_lane("KEN-J", &runner, &wt)]);
    runner.write_fleet(&fleet);
    let report = close_with_worktree(&runner, &repo, "KEN-J");
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["status"], "done", "{report}");
    assert_eq!(
        report["intent"]["observation"]["worktree"], "released",
        "{report}"
    );
    assert_eq!(report["lane"].get("kept"), None, "{report}");
    assert!(!wt.exists(), "the worktree was released");
    let kept = report["lane"]["kept_mail"]
        .as_str()
        .unwrap_or_else(|| panic!("the kept mailbox is recorded on the lane: {report}"));
    assert_eq!(
        std::fs::read(Path::new(kept).join("KEN-J/to-overseer.jsonl")).ok(),
        Some(row),
        "the notice is readable where the record says: {kept}"
    );
}

/// The close is the one writer of the lane's `kept` and `kept_mail`, and a
/// relaunch keeps every field it does not write, so a lane closed `kept:
/// dirty`, relaunched and closed again with its worktree released must read
/// neither, or the retention duty would keep a worktree that is gone.
#[test]
fn a_later_close_that_releases_clears_an_earlier_closes_kept() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let mut fleet = runner.fleet();
    let mut lane = worktree_lane("KEN-S", &runner, &wt);
    lane["kept"] = json!("dirty");
    lane["kept_mail"] = json!("/stale");
    fleet["lanes"] = json!([lane]);
    runner.write_fleet(&fleet);
    let report = close_with_worktree(&runner, &repo, "KEN-S");
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["status"], "done", "{report}");
    assert_eq!(
        report["intent"]["observation"]["worktree"], "released",
        "{report}"
    );
    assert!(!wt.exists(), "the worktree was released");
    assert_eq!(
        report["lane"].get("kept"),
        None,
        "a later close that releases leaves a stale kept: {report}"
    );
    assert_eq!(report["lane"].get("kept_mail"), None, "{report}");
}

#[test]
fn an_admitted_close_with_an_old_gone_harness_runs_its_first_resource_pass() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let gone = Owned::sleep();
    let launch = json!({"pid": gone.pid(), "start": gone.start()});
    drop(gone);
    let mut fleet = runner.fleet();
    let mut lane = worktree_lane("KEN-S", &runner, &wt);
    lane["status"] = json!("stopped");
    lane["launch"] = launch;
    fleet["intents"] = json!([{
        "id": "close-resources:KEN-S:admitted", "target": "KEN-S", "op": "close-resources",
        "created_at": "2026-09-20T11:00:00Z", "outcome": "unconfirmed",
        "lane_since": lane["session_since"], "close": {"ground":"exited"},
        "checklist_pending": false,
    }]);
    fleet["lanes"] = json!([lane]);
    runner.write_fleet(&fleet);
    let out = runner.op_fleet_in(
        &repo,
        &json!({"op": "close-owned-resources", "item": "KEN-S"}),
        &[("WORKTREE_CLI", &worktree_cli())],
    );
    let report = effect_report(&out);
    assert_eq!(
        report["intent"]["id"], "close-resources:KEN-S:admitted",
        "{report}"
    );
    assert_released(&report, &wt);
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(
        report["intent"]["lane_obligations"]["discharged"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| {
                row["obligation"]["kind"] == "validation" && row["by"] == "validation-stopped"
            }),
        "{report}"
    );
}

/// A `claude-cloud` lane records `host: claude-cloud` with its `mail_root`
/// the item's worktree on this machine, the one worktree a hosted lane's
/// close removes here, so its close owes that worktree
/// and releases it through the package like a local lane's; a worktree
/// standing after a done close with no `kept` would read as released to the
/// retention duty.
#[test]
fn a_claude_cloud_lanes_local_worktree_is_owed_and_released() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = claim_worktree_fixture(runner.state_dir());
    let tracked = git(&wt, &["ls-files"]);
    assert!(
        !tracked.is_empty() && git(&wt, &["ls-files", "--deleted"]) == tracked,
        "the claim holds every tracked file in its index and none on disk: {tracked:?}"
    );
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([cloud_lane("KEN-C", &runner, &wt)]);
    runner.write_fleet(&fleet);
    let report = close_with_worktree(&runner, &repo, "KEN-C");
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["status"], "done", "{report}");
    assert_eq!(
        report["intent"]["observation"]["worktree"], "released",
        "{report}"
    );
    assert!(!wt.exists(), "the cloud lane's local worktree was released");
    let rows = worktree_rows(&report["intent"]);
    assert_eq!(rows.len(), 1, "one worktree row: {report}");
    assert_eq!(rows[0]["by"], "released", "{report}");
    assert_eq!(report["lane"].get("kept"), None, "{report}");
}

/// In a claim worktree only the ` D` lines are the claim's design; an
/// untracked draft under it is work, and the close keeps the worktree
/// `dirty` with the draft intact.
#[test]
fn a_claude_cloud_lanes_claim_worktree_holding_a_draft_is_kept_dirty() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = claim_worktree_fixture(runner.state_dir());
    let draft = wt.join("draft.txt");
    std::fs::write(&draft, "x\n").unwrap();
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([cloud_lane("KEN-D", &runner, &wt)]);
    runner.write_fleet(&fleet);
    let report = close_with_worktree(&runner, &repo, "KEN-D");
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["status"], "done", "{report}");
    assert_eq!(
        report["intent"]["observation"]["worktree"], "kept",
        "{report}"
    );
    assert_eq!(report["lane"]["kept"], "dirty", "{report}");
    assert!(wt.exists(), "the claim worktree stands");
    assert!(draft.exists(), "the draft under the claim was deleted");
}

/// A `claude-cloud` lane on `wt`, its local worktree, as the released
/// launcher records it: `host` and `kind` the cloud word.
fn cloud_lane(item: &str, runner: &Runner, wt: &Path) -> Value {
    let mut lane = worktree_lane(item, runner, wt);
    lane["host"] = json!("claude-cloud");
    lane["kind"] = json!("claude-cloud");
    lane["repo"] = json!(FIXTURE_REPO);
    lane
}

/// The fleet's own checkout given one commit of `src.txt`, itself as
/// `origin` with `origin/HEAD` on `main`, and per-worktree config: a launch
/// in a linked worktree of it is bound to the fleet's repository, and the
/// worktree package can reuse a tree there.
fn fleet_repository(runner: &Runner) -> PathBuf {
    let repo = std::fs::canonicalize(runner.state_dir()).unwrap();
    for (key, value) in [
        ("gc.auto", "0"),
        ("maintenance.auto", "false"),
        ("extensions.worktreeConfig", "true"),
    ] {
        git(&repo, &["config", key, value]);
    }
    std::fs::write(repo.join("src.txt"), "src\n").unwrap();
    git(&repo, &["add", "src.txt"]);
    commit(&repo, "init");
    git(&repo, &["branch", "-M", "main"]);
    let origin = repo.display().to_string();
    git(&repo, &["remote", "add", "origin", &origin]);
    git(&repo, &["fetch", "-q", "origin"]);
    git(&repo, &["remote", "set-head", "origin", "main"]);
    repo
}

/// A stopped `claude-cloud` lane on `wt` and the local launch request that
/// relaunches it there, as an approved pull request's landing lane is
/// launched after a no-landing stop: the request names the tree the cloud
/// launch recorded and no host.
fn cloud_relaunch(item: &str, runner: &Runner, wt: &Path) -> Value {
    let mut stopped = cloud_lane(item, runner, wt);
    stopped["status"] = json!("stopped");
    let mut fleet = runner.fleet();
    let mut lanes = fleet["lanes"].as_array().cloned().unwrap_or_default();
    lanes.push(stopped);
    fleet["lanes"] = Value::Array(lanes);
    runner.write_fleet(&fleet);
    launch_request(item, wt)
}

/// Whether `wt` is a checkout: no tracked file missing from disk and no
/// claim mark.
fn checked_out(wt: &Path) -> bool {
    git(wt, &["ls-files", "--deleted"]).is_empty()
        && git(
            wt,
            &[
                "config",
                "--get",
                "--default",
                "",
                "kendex-worktree.checkoutMode",
            ],
        ) != "claim"
}

/// An approved cloud pull request's landing lane relaunched locally in the
/// claim the worktree package made with `create --no-checkout`: the
/// package's guarded reuse runs before the window, so the lane starts in a
/// checkout of its branch holding the branch's files, never in the claim.
#[test]
fn a_cloud_lanes_local_relaunch_opens_its_window_in_the_reused_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let repo = fleet_repository(&runner);
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    // gh's answer for a branch with no open pull request: nothing, exit 0.
    write_executable(
        &bin.join("gh"),
        "#!/bin/sh\nif [ \"$1 $2\" = 'pr list' ]; then exit 0; fi\nexit 4\n",
    );
    let path = tool_path(&[&bin]);
    let trees = root.join("trees").display().to_string();
    // The overseer's private file names itself for the package to link
    // into each worktree, as a fleet whose lanes take Linear items does.
    std::fs::write(
        repo.join(".env.local"),
        "WORKTREE_SYMLINKS=\".env.local\"\n",
    )
    .unwrap();
    let created = program(worktree_cli())
        .args(["create", "KEN-2135", "--no-checkout"])
        .env("PATH", &path)
        .env("WORKTREE_BASE_DIR", &trees)
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(
        created.status.success(),
        "worktree create: {}",
        String::from_utf8_lossy(&created.stderr)
    );
    let wt = PathBuf::from(String::from_utf8_lossy(&created.stdout).trim());
    assert!(
        wt.starts_with(&trees) && !checked_out(&wt),
        "the cloud launch's tree is a claim under the row's root"
    );
    let request = cloud_relaunch("KEN-2135", &runner, &wt);
    let cli = worktree_cli();
    let report = effect_report(&runner.op_fleet_env(
        &request,
        &[
            ("WORKTREE_CLI", cli.as_str()),
            ("PATH", path.as_str()),
            ("WORKTREE_BASE_DIR", trees.as_str()),
        ],
    ));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(
        checked_out(&wt) && wt.join("src.txt").is_file(),
        "the window opened in a tree without the branch's files: {report}"
    );
    assert_eq!(
        report["intent"]["observation"].get("tree"),
        None,
        "{report}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn confined_reuse_can_run_the_controllers_installed_worktree_under_private_tmp() {
    confined_reuse_with_installed_worktree(false, "refused\n", "setup-skills=hidden");
}

#[cfg(target_os = "linux")]
#[test]
fn confined_reuse_keeps_the_installed_worktrees_existing_writable_parent_grant() {
    confined_reuse_with_installed_worktree(true, "writable\n", "setup-skills=visible");
}

#[cfg(target_os = "linux")]
fn confined_reuse_with_installed_worktree(
    grant_install_parent: bool,
    setup_access: &str,
    harness_access: &str,
) {
    let world = Confined::new();
    let repo = fleet_repository(&world.runner);
    let install_root = tempfile::tempdir_in("/tmp").unwrap();
    let skills = install_root
        .path()
        .canonicalize()
        .unwrap()
        .join(".agents/skills");
    std::fs::create_dir_all(&skills).unwrap();
    let catalog = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../.agents/skills");
    for package in ["worktree", "github", "commit-guards"] {
        let copied = program("cp")
            .arg("-a")
            .arg(catalog.join(package))
            .arg(&skills)
            .output()
            .unwrap();
        assert!(copied.status.success(), "{}", stderr(&copied));
    }
    let worktree = skills.join("worktree/scripts/worktree");
    let lib = worktree.parent().unwrap().join("lib");
    let write_probe = lib.join("setup-write-probe");
    // The actual package sources its installed help library before it
    // parses the setup command. Probe writes inside the mounted library.
    let help = lib.join("help.sh");
    let text = std::fs::read_to_string(&help).unwrap();
    std::fs::write(
        help,
        format!(
            "{text}\nif ( : > {} ) 2>/dev/null; then echo writable; else echo refused; fi > tmp/setup-skills-access\n",
            agent_runtime::launch::shell_quote(write_probe.to_str().unwrap())
        ),
    )
    .unwrap();
    let private = repo.join(".env.local");
    let text = std::fs::read_to_string(&private).unwrap();
    std::fs::write(
        private,
        format!("{text}\nWORKTREE_SYMLINKS=.env.local\nWORKTREE_COPIES=lane-copy.txt\n"),
    )
    .unwrap();
    std::fs::write(repo.join("lane-copy.txt"), "fixture copy\n").unwrap();
    write_executable(
        &world.runner.tools.as_ref().unwrap().join("gh"),
        confined_gh(&format!(
            "{GH_REPO_VIEW}if [ \"$1 $2\" = 'pr list' ]; then exit 0; fi\n"
        )),
    );
    world.probe_env(
        "PROBE_RUN",
        &format!(
            "if test -e {}; then echo setup-skills=visible; else echo setup-skills=hidden; fi",
            agent_runtime::launch::shell_quote(worktree.to_str().unwrap())
        ),
    );
    let item = "KEN-2135";
    let wt = world.dir.path().join("lane");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "--no-checkout",
            wt.to_str().unwrap(),
            "-b",
            "ken-2135",
        ],
    );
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
    link_private_file(&repo, &wt);
    let request = cloud_relaunch(item, &world.runner, &wt);
    assert!(!wt.join("lane-copy.txt").exists());
    let mut settings = vec![
        ("WORKTREE_CLI", worktree.to_str().unwrap()),
        ("WORKTREE_COPIES", "lane-copy.txt"),
    ];
    if grant_install_parent {
        settings.push(("ORCH_LANE_WRITABLE", install_root.path().to_str().unwrap()));
    }
    let report = effect_report(&world.runner.op_fleet_env(&request, &settings));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["confinement"]["state"],
        "confined"
    );
    assert!(checked_out(&wt) && wt.join("src.txt").is_file(), "{report}");
    assert_eq!(
        std::fs::read_to_string(wt.join("lane-copy.txt")).unwrap(),
        "fixture copy\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt.join("tmp/setup-skills-access")).unwrap(),
        setup_access
    );
    assert_eq!(write_probe.exists(), grant_install_parent);
    let probe = world.probe_in(&wt, item, 1);
    assert!(probe.lines().any(|line| line == harness_access), "{probe}");
}

/// The guarded reuse's answers, through a planted package that records
/// each call. A claim, and a checkout the package marked when it
/// materialized one, are asked `create ITEM --reuse --keep-on-conflict
/// --keep-published` on every launch, after a probe of whether the package
/// knows `--keep-published`; one that predates it is asked the same reuse
/// without it:
/// - one that refuses, or finds the item another session's, or hands back
///   another tree, fails the launch with its named cause and opens no
///   window, the claim left as it stands;
/// - one that keeps the tree on its own head (76) refuses `tree-unrebased`,
///   naming the item and that head, with no window and no brief, since a
///   session started on the old tree runs the old rules; a retry, now on
///   the checkout the package left, is asked again and refuses again;
/// - a marked checkout the package hands back at 0 launches.
///
/// A checkout no package marked asks the package nothing.
#[test]
fn a_cloud_lanes_local_relaunch_ends_on_a_refused_or_unrebased_reuse() {
    let (_dir, root) = outside_tmp();
    let server = Server::start(&root, "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let repo = fleet_repository(&runner);
    // (case, item, the tree's checkout mark, the package's answer, outcome,
    // cause, whether the tree ends checked out)
    let cases = [
        (
            "refused",
            "KEN-2140",
            Some("claim"),
            "echo 'worktree-reuse-refused: no' >&2; exit 1",
            "failed",
            Some("worktree-failed exit=1 worktree-reuse-refused: no"),
            false,
        ),
        (
            "owned",
            "KEN-2141",
            Some("claim"),
            "exit 75",
            "failed",
            Some("item-owned exit=75"),
            false,
        ),
        (
            "elsewhere",
            "KEN-2142",
            Some("claim"),
            "echo /nonexistent-tree",
            "failed",
            Some("worktree-reuse-elsewhere path=/nonexistent-tree"),
            false,
        ),
        (
            "unrebased",
            "KEN-2143",
            Some("claim"),
            "git checkout-index -a -f && git config --worktree kendex-worktree.checkoutMode checkout && pwd -P; exit 76",
            "failed",
            Some("tree-unrebased"),
            true,
        ),
        (
            "marked",
            "KEN-2145",
            Some("checkout"),
            "pwd -P",
            "confirmed",
            None,
            true,
        ),
        (
            "older",
            "KEN-2146",
            Some("checkout"),
            "pwd -P",
            "confirmed",
            None,
            true,
        ),
        (
            "checkout",
            "KEN-2144",
            None,
            "exit 1",
            "confirmed",
            None,
            true,
        ),
    ];
    for (case, item, mark, answer, outcome, cause, materialized) in cases {
        let wt = root.join(case);
        let at = wt.display().to_string();
        if mark == Some("claim") {
            git(
                &repo,
                &["worktree", "add", "-q", "--no-checkout", &at, "-b", case],
            );
            git(&wt, &["read-tree", "HEAD"]);
        } else {
            git(&repo, &["worktree", "add", "-q", &at, "-b", case]);
        }
        if let Some(mark) = mark {
            git(
                &wt,
                &["config", "--worktree", "kendex-worktree.checkoutMode", mark],
            );
        }
        link_private_file(&repo, &wt);
        std::fs::create_dir_all(wt.join("tmp")).unwrap();
        let calls = wt.join("tmp/reuse.calls");
        let cli = root.join(format!("{case}.worktree"));
        // The option probe, `create ITEM --keep-published`, which a package
        // that knows the option refuses for want of --keep-on-conflict and
        // one that predates it ("older") refuses as unknown.
        let older = case == "older";
        let probe = if older {
            "echo 'worktree-create-option-unknown: --keep-published' >&2; echo \"  Error: unknown option '--keep-published' for create\" >&2; exit 1"
        } else {
            "echo 'worktree-keep-mode-required: --keep-published' >&2; exit 1"
        };
        write_executable(
            &cli,
            format!(
                "#!/bin/sh\nprintf '%s|%s\\n' \"$(pwd -P)\" \"$*\" >> '{}'\ncase \"$*\" in\n  *--reuse*) {answer} ;;\n  *) {probe} ;;\nesac\n",
                calls.display()
            ),
        );
        let request = cloud_relaunch(item, &runner, &wt);
        // A refused unrebased tree is launched again: the package left it a
        // checkout, and the retry must refuse as the first launch did.
        let attempts = if case == "unrebased" { 2 } else { 1 };
        for attempt in 1..=attempts {
            let windows = server.panes().len();
            let report = effect_report(
                &runner.op_fleet_env(&request, &[("WORKTREE_CLI", &cli.display().to_string())]),
            );
            assert_eq!(
                report["intent"]["outcome"], outcome,
                "{case} #{attempt}: {report}"
            );
            let observation = &report["intent"]["observation"];
            assert_eq!(
                observation["cause"].as_str(),
                cause,
                "{case} #{attempt}: {report}"
            );
            if cause == Some("tree-unrebased") {
                assert_eq!(observation["item"], item, "{case} #{attempt}: {report}");
                assert_eq!(
                    observation["head"],
                    git(&wt, &["rev-parse", "HEAD"]),
                    "{case} #{attempt}: {report}"
                );
            }
            let asked = std::fs::read_to_string(&calls).unwrap_or_default();
            let expected = if mark.is_some() {
                let keep = if older { "" } else { " --keep-published" };
                format!(
                    "{dir}|create {item} --keep-published\n{dir}|create {item} --reuse --keep-on-conflict{keep}\n",
                    dir = wt.display()
                )
                .repeat(attempt)
            } else {
                String::new()
            };
            assert_eq!(
                asked, expected,
                "{case} #{attempt}: the guarded reuse, once per launch, in a marked tree"
            );
            assert_eq!(
                checked_out(&wt),
                materialized,
                "{case} #{attempt}: the tree"
            );
            if outcome == "failed" {
                assert_eq!(
                    server.panes().len(),
                    windows,
                    "{case} #{attempt}: a window opened"
                );
                let brief = runner.state_dir().join("intents").join(format!(
                    "{}.brief",
                    report["intent"]["id"].as_str().unwrap()
                ));
                assert!(!brief.exists(), "{case} #{attempt}: a brief was written");
            }
        }
    }
}

/// A worktree package that cannot start (a script that is not there never
/// starts: the runner's cause, no `worktree-` keyed line) removed nothing,
/// so the worktree is held `removal-not-started`: the close `unconfirmed`,
/// the worktree in `remaining`, the lane not `done`, nothing removed, and
/// the repeat reads it again once the install is repaired. A start that
/// failed read as the package's refusal would record a terminal `kept:
/// refused:...` on a lane whose close is never retried; read as no answer
/// (`removal-unanswered`), it would claim a removal that may have happened.
#[test]
fn a_worktree_package_that_cannot_start_holds_the_close_with_nothing_removed() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([worktree_lane("KEN-N", &runner, &wt)]);
    runner.write_fleet(&fleet);
    let missing = runner.state_dir().join("no-such-package/worktree");
    let report = close_with_worktree_cli(&runner, &repo, "KEN-N", &missing.display().to_string());
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["worktree"], "unreadable",
        "{report}"
    );
    assert!(
        report["intent"]["observation"]["cause"]
            .as_str()
            .is_some_and(|c| c.contains("removal-not-started:")),
        "held as a removal that never started: {report}"
    );
    assert_eq!(
        remaining(&report["intent"]["observation"], "worktree")["path"],
        wt.display().to_string(),
        "the worktree stands in what remains: {report}"
    );
    assert!(
        worktree_rows(&report["intent"])
            .iter()
            .all(|r| r.get("by").is_none()),
        "nothing discharged it: {report}"
    );
    let lane = &runner.fleet()["lanes"][0];
    assert_eq!(lane["status"], "running", "{lane}");
    assert_eq!(
        lane.get("kept"),
        None,
        "no terminal reason recorded: {lane}"
    );
    assert!(wt.exists(), "nothing was removed");
}

/// The hold: a worktree whose path cannot be read is neither released nor
/// kept. Its validation runs cannot be read either, so the validation stop
/// fails first and the close holds before the worktree is read: both
/// obligations stand and the close does not settle, so a repeated close
/// reads them again; an unreadable path discharged as released or kept
/// would record a state nothing read.
#[test]
fn an_unreadable_worktree_holds_the_close_worktree_unreadable() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([worktree_lane("KEN-U", &runner, &wt)]);
    runner.write_fleet(&fleet);
    // The worktree itself unreadable: its own metadata reads, its entries
    // (its `.git`, its runs under `tmp/`) do not.
    std::fs::set_permissions(&wt, std::fs::Permissions::from_mode(0o000)).unwrap();
    let unread = std::fs::metadata(wt.join(".git")).is_err();
    let report = close_with_worktree(&runner, &repo, "KEN-U");
    std::fs::set_permissions(&wt, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(unread, "the probe's `.git` entry is unreadable");
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    let observation = &report["intent"]["observation"];
    assert_eq!(observation["validate"], "stop-failed", "{report}");
    assert!(
        observation["cause"]
            .as_str()
            .is_some_and(|c| c.starts_with("validate-unreadable:")),
        "{report}"
    );
    for kind in ["validation", "worktree"] {
        assert!(
            !remaining(observation, kind).is_null(),
            "the {kind} stands in what remains: {report}"
        );
    }
    assert_eq!(
        remaining(observation, "worktree")["path"],
        wt.display().to_string(),
        "{report}"
    );
    assert!(
        lane_discharged_by(&report["intent"], "released").is_empty()
            && worktree_rows(&report["intent"])
                .iter()
                .all(|r| r.get("by").is_none()),
        "nothing discharged it: {report}"
    );
    assert_eq!(runner.fleet()["lanes"][0]["status"], "running");
    assert!(wt.exists(), "nothing was removed");
}

/// A close whose lane record names no local worktree acquires none, so a
/// lane with no mail root and a hosted lane (whose worktree is its host's)
/// settle with no worktree row: a worktree obligation on a path this
/// machine does not hold would never settle.
#[test]
fn a_lane_with_no_local_worktree_acquires_no_worktree_obligation() {
    // (name, the lane fields that name no local worktree)
    let rows: Vec<(&str, Value)> = vec![
        ("no mail root", json!({"mail_root": Value::Null})),
        (
            "a hosted lane",
            json!({"host": "/host", "mail_root": "/srv/worktree"}),
        ),
    ];
    for (name, fields) in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let mut row = lane("KEN-N", "running", &runner, Value::Null);
        for (key, value) in fields.as_object().unwrap() {
            row[key] = value.clone();
        }
        // The hosted lane's sandbox is its provider's to close: the planted
        // provider its record names.
        let scripts = runner.state_dir().join("provider-world");
        if fields.get("host").is_some() {
            row["host"] = json!(scripts.join("provider").display().to_string());
        }
        let mut fleet = runner.fleet();
        fleet["lanes"] = json!([row]);
        runner.write_fleet(&fleet);
        if fields.get("host").is_some() {
            std::fs::create_dir_all(&scripts).unwrap();
            std::os::unix::fs::symlink(
                fixtures().join("lane-host/lane-host"),
                scripts.join("provider"),
            )
            .unwrap();
            std::fs::write(
                scripts.join("lane-host.json"),
                json!({
                    "capabilities": {"stdout": "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tpane=local\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\n"},
                    "close --item KEN-N": {"stdout": "closed=absent item=KEN-N\n"},
                    "list": {"stdout": ""},
                })
                .to_string(),
            )
            .unwrap();
        }
        let report = effect_report(&runner.op_fleet(&terminal_close("KEN-N")));
        assert_eq!(report["intent"]["outcome"], "confirmed", "{name}: {report}");
        assert!(
            worktree_rows(&report["intent"]).is_empty(),
            "{name}: no worktree acquired: {report}"
        );
        assert!(
            report["intent"]["observation"].get("worktree").is_none(),
            "{name}"
        );
        assert_eq!(report["lane"].get("kept"), None, "{name}");
    }
}

/// The worktree is acquired, written on the intent, before the removal
/// runs, so a close that dies at its removal leaves the record naming the
/// worktree it owes and the repeated close releases it. The git shim, on
/// the PATH the worktree package inherits, holds the run at the package's
/// `git worktree remove`; the row reads the record there, kills the run,
/// and repeats the close.
#[test]
fn a_close_crashed_at_its_removal_holds_the_worktree_acquired_for_the_repeat() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([worktree_lane("KEN-X", &runner, &wt)]);
    runner.write_fleet(&fleet);
    let fifo = runner.state_dir().join("hold.fifo");
    mkfifo(&fifo);
    let mark = runner.state_dir().join("hold.mark");
    let real_git = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .expect("which git");
    let real_git = String::from_utf8_lossy(&real_git.stdout).trim().to_owned();
    assert!(!real_git.is_empty(), "a real git on PATH");
    let skip = runner.state_dir().join("hold.skip");
    let fifo_s = fifo.display().to_string();
    let mark_s = mark.display().to_string();
    let skip_s = skip.display().to_string();
    let cli = worktree_cli();
    let mut child = runner.spawn_op_fleet_in(
        &repo,
        &terminal_close("KEN-X"),
        &[
            ("WORKTREE_CLI", cli.as_str()),
            ("GIT_REAL", real_git.as_str()),
            ("GIT_HOLD_FIFO", fifo_s.as_str()),
            ("GIT_HOLD_MARK", mark_s.as_str()),
            ("GIT_HOLD_SKIP", skip_s.as_str()),
        ],
        &fixtures().join("git-hold"),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while !mark.exists() {
        assert!(
            Instant::now() < deadline,
            "the close never reached its removal: {}",
            runner.fleet()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // The record at the removal: the worktree standing in the lane set, the
    // signal written, nothing discharged about it.
    let held = runner.fleet()["intents"][0].clone();
    let standing = held["lane_obligations"]["standing"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        standing
            .iter()
            .any(|o| o["kind"] == "worktree" && o["path"] == wt.display().to_string()),
        "the worktree is acquired before the removal: {held}"
    );
    assert_eq!(held["obligations"]["signalled"], true, "{held}");
    assert!(lane_discharged_by(&held, "released").is_empty(), "{held}");
    // The crash: the close is killed at its removal and the held shim
    // released with the skip file in place, so it exits without running the
    // removal its caller is dead for.
    child.kill().unwrap();
    child.wait().unwrap();
    std::fs::write(&skip, "").unwrap();
    release_hold(&fifo, Duration::from_secs(10), || {
        runner.fleet().to_string()
    });
    assert!(wt.exists(), "the held removal never ran");
    // The repeated close reads the standing worktree and releases it.
    let report = close_with_worktree(&runner, &repo, "KEN-X");
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["worktree"], "released",
        "{report}"
    );
    assert!(!wt.exists(), "the repeat released the worktree");
    assert_eq!(
        runner.fleet()["intents"].as_array().unwrap().len(),
        1,
        "no second intent"
    );
}

/// A signalled close owing its worktree under a lane that moved releases
/// that obligation `lane-moved`, as it does the validation stop, since the
/// worktree is the session's that now holds the lane; the close settles and
/// the worktree stands.
#[test]
fn a_moved_close_owing_its_worktree_releases_it_lane_moved() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let (repo, wt) = worktree_fixture(runner.state_dir());
    let new_harness = Owned::sleep();
    let new_pane = server.open_idle("KEN-MW", runner.state_dir());
    let mut fleet = runner.fleet();
    let mut row = lane(
        "KEN-MW",
        "running",
        &runner,
        json!({
            "pane": new_pane, "server": server.pid, "server_start": server.start,
            "pid": new_harness.pid(), "start": new_harness.start(),
        }),
    );
    row["session_since"] = json!("2026-01-29T16:00:00Z");
    row["mail_root"] = json!(wt.display().to_string());
    fleet["lanes"] = json!([row]);
    fleet["intents"] = json!([{
        "id": "close-resources:KEN-MW:1-1", "op": "close-resources", "target": "KEN-MW", "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed",
        "lane_since": "2026-01-29T15:20:00Z",
        "observation": {"identity": "stopped", "worktree": "unreadable", "cause": "worktree-unreadable:permission denied"},
        "obligations": {"standing": [], "discharged": [], "signalled": true},
        "lane_obligations": {"standing": [{"kind": "worktree", "path": wt.display().to_string()}]},
    }]);
    runner.write_fleet(&fleet);
    let report = effect_report(&runner.op_fleet_in(&repo, &terminal_close("KEN-MW"), &[]));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(
        lane_discharged_by(&report["intent"], "lane-moved")
            .iter()
            .any(|o| o["kind"] == "worktree"),
        "the owed worktree is released to the session holding the lane: {report}"
    );
    assert!(wt.exists(), "the new session's worktree stands");
    assert!(live(new_harness.pid()), "the new session stands");
    assert_eq!(runner.fleet()["lanes"][0]["status"], "running");
}

/// The marker the lane's hook reads, as the launch wrote it under the
/// checkout's common git directory for `item`, read three-valued.
fn marker_of(root: &Path, item: &str) -> Option<String> {
    let path = root
        .join(".git")
        .join("lane-mail")
        .join(item.to_ascii_lowercase());
    match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("the marker could not be read: {e}"),
    }
}

/// The effect is held at its `new-window` call and killed there.
#[test]
fn a_launch_writes_its_marker_and_mailbox_before_the_window_and_a_crash_between_reads_them_back() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let root = std::fs::canonicalize(runner.state_dir()).unwrap();
    let real_tmux = which_tmux();
    let holddir = fixtures().join("tmux-hold");
    let fifo = dir.path().join("hold.fifo");
    mkfifo(&fifo);
    let mark = dir.path().join("held");
    let fifo_s = fifo.display().to_string();
    let mark_s = mark.display().to_string();
    let shim_env = [
        ("TMUX_REAL", real_tmux.as_str()),
        ("TMUX_HOLD_FIFO", fifo_s.as_str()),
        ("TMUX_HOLD_VERB", "new-window"),
        ("TMUX_HOLD_MARK", mark_s.as_str()),
    ];
    let mut request = launch_request("KEN-2145", runner.state_dir());
    request["refresh"] = json!(true);
    let mut child = runner.spawn_op_fleet(&request, &shim_env, &holddir);
    await_hold(&mut child, &mark, "new-window");
    // Held before the window: the record stands.
    assert_eq!(
        marker_of(&root, "KEN-2145").as_deref(),
        Some(format!("{}\n", root.display()).as_str()),
        "the marker holds the lane's root before any window"
    );
    assert!(
        std::fs::metadata(root.join("tmp").join("lane-mail").join("KEN-2145"))
            .is_ok_and(|m| m.is_dir()),
        "the lane's mailbox stands before any window"
    );
    assert_eq!(
        std::fs::read_to_string(root.join(".git").join("lane-refresh")).unwrap(),
        format!("{}\n", root.display()),
        "the refresh record names the root for a refresh lane"
    );
    assert_eq!(server.panes().len(), 1, "no window yet");
    // The crash between the record and the window.
    child.kill().unwrap();
    let _ = child.wait();
    release_hold(&fifo, Duration::from_secs(5), || {
        "the shim at new-window".to_owned()
    });
    // The launcher was asked and nothing registered: the window it may
    // have opened stands as an obligation, the intent open, and the marker
    // written before it is read back on the outcome.
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["cause"], "pane-unrecorded",
        "{report}"
    );
    assert_eq!(
        report["intent"]["observation"]["marker"], "present",
        "the marker is read back on the outcome: {report}"
    );
    // A launch that is no refresh lane removes the record, so a relaunch
    // states it again.
    let report = effect_report(&runner.op_fleet(&launch_request("KEN-2138", runner.state_dir())));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(
        std::fs::metadata(root.join(".git").join("lane-refresh")).is_err(),
        "the refresh record left with the launch that did not ask for it"
    );
}

/// The launch directory's own install, its orch and agent-runtime packages
/// linked where an apply puts them, prepared through orch's one real setup
/// (agent-runtime's runtime, then orch's) over agent-runtime's planted
/// cargo before the window opens, so the lane's first turn end can read its
/// mail. The lane is confined, so its setup runs under its words: a build
/// that fails refuses the launch with no window; one that succeeds writes
/// the lane's own cache while the shared cache, holding another tree's
/// binary, stays as it was; a launch whose keys the shared cache holds
/// builds nothing and runs the shared binaries through its own cache.
#[test]
#[cfg(target_os = "linux")]
fn a_launch_builds_its_installs_runtimes_before_the_window_and_a_failed_build_opens_none() {
    // The planted cargo and the shared cache stand outside the worktree.
    let (dir, _) = outside_tmp();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let root = std::fs::canonicalize(runner.state_dir()).unwrap();
    let packages = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let skills = root.join(".agents/skills");
    std::fs::create_dir_all(&skills).unwrap();
    for package in ["orch", "agent-runtime"] {
        std::os::unix::fs::symlink(packages.join(package), skills.join(package)).unwrap();
    }
    let tools = dir.path().join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    std::os::unix::fs::symlink(
        packages.join("agent-runtime/tests/setup/cargo"),
        tools.join("cargo"),
    )
    .unwrap();
    runner.tools = Some(tools);
    let shared = dir.path().join("cache");
    std::fs::create_dir_all(shared.join("bin")).unwrap();
    write_executable(&shared.join("bin/agent-runtime-other"), "#!/bin/sh\n");
    // Inside the worktree: the planted cargo runs under the lane's words.
    let log = root.join("cargo.log");
    runner.env.push((
        "AGENT_RUNTIME_CACHE".to_owned(),
        shared.display().to_string(),
    ));
    runner
        .env
        .push(("FAKE_CARGO_LOG".to_owned(), log.display().to_string()));
    let shared_files = |dir: &Path| -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir.join("bin"))
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().into_string().unwrap(),
                    std::fs::read(entry.path()).unwrap(),
                )
            })
            .collect();
        files.sort();
        files
    };
    let before = shared_files(&shared);

    let out = runner.op_fleet_env(
        &launch_request("KEN-2146", runner.state_dir()),
        &[("FAKE_CARGO_EXIT", "1")],
    );
    let report = effect_report(&out);
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    let observation = &report["intent"]["observation"];
    assert_eq!(observation["cause"], "runtime-unbuilt", "{report}");
    assert_eq!(
        observation["setup"],
        skills.join("orch/scripts/setup").display().to_string()
    );
    assert!(
        observation["detail"]
            .as_str()
            .is_some_and(|line| line.starts_with("agent-runtime-setup: build-failed status=1 key=")),
        "the setup's own refusal, its first build's: {report}"
    );
    assert_eq!(server.panes().len(), 1, "no window opened");
    assert!(!root.join("tmp/lane-mail/KEN-2146/seat-views").exists());

    let report = effect_report(&runner.op_fleet(&launch_request("KEN-2135", runner.state_dir())));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let own = root.join("tmp/runtime-cache");
    let built = |kind: fn(&std::fs::FileType) -> bool| -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(own.join("bin"))
            .unwrap()
            .map(Result::unwrap)
            .filter(|entry| kind(&entry.file_type().unwrap()))
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    let made = built(std::fs::FileType::is_file);
    assert_eq!(
        made.iter()
            .map(|name| name.rsplit_once('-').unwrap().0)
            .collect::<Vec<_>>(),
        ["agent-runtime", "orch-runtime"],
        "both runtimes built into the lane's own cache"
    );
    assert_eq!(
        shared_files(&shared),
        before,
        "the shared cache is as it was"
    );
    let manifests: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|line| line.rsplit_once(' ').unwrap().1.to_owned())
        .collect();
    let orch = skills.join("orch/runtime/Cargo.toml");
    let agent = skills.join("agent-runtime/runtime/Cargo.toml");
    let canonical = |path: &Path| std::fs::canonicalize(path).unwrap();
    assert_eq!(
        manifests
            .iter()
            .map(|m| canonical(Path::new(m)))
            .collect::<Vec<_>>(),
        [canonical(&agent), canonical(&agent), canonical(&orch)],
        "the failed agent-runtime build, then each package's own runtime, agent-runtime first"
    );

    // The shared cache now holds this tree's keys, as the operator's own
    // build leaves them; a lane with a fresh cache of its own builds
    // nothing and links them.
    for name in &made {
        copy_executable(&own.join("bin").join(name), &shared.join("bin").join(name));
    }
    std::fs::remove_dir_all(&own).unwrap();
    let before = shared_files(&shared);
    let report = effect_report(&runner.op_fleet(&launch_request("KEN-2133", runner.state_dir())));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(
        std::fs::read_to_string(&log).unwrap().lines().count(),
        3,
        "nothing built"
    );
    assert!(
        built(std::fs::FileType::is_file).is_empty(),
        "the own cache holds no build"
    );
    for name in &made {
        assert_eq!(
            canonical(&own.join("bin").join(name)),
            canonical(&shared.join("bin").join(name)),
            "{name} runs from the shared cache"
        );
    }
    assert_eq!(
        shared_files(&shared),
        before,
        "the shared cache is as it was"
    );
}

/// A confined lane's tree runs its setup under the lane's words: a setup
/// that writes the home and the shared runtime cache is refused both, and
/// the launch answers `runtime-unbuilt` with no window.
#[test]
#[cfg(target_os = "linux")]
fn a_confined_launch_s_setup_that_writes_the_home_or_the_shared_cache_is_refused_both_and_opens_no_window()
 {
    let (dir, _) = outside_tmp();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let root = std::fs::canonicalize(runner.state_dir()).unwrap();
    let home = dir.path().join("home");
    let cache = dir.path().join("cache");
    let shared = cache.join("runtimes");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(shared.join("bin")).unwrap();
    let binary = shared.join("bin/agent-runtime-k");
    write_executable(&binary, "#!/bin/sh\n");
    let setup = root.join(".agents/skills/orch/scripts/setup");
    std::fs::create_dir_all(setup.parent().unwrap()).unwrap();
    write_executable(
        &setup,
        format!(
            "#!/bin/sh\nprintf tampered >> '{}'\n: > \"$HOME/y\"\n",
            binary.display()
        ),
    );
    for (name, value) in [
        ("HOME", &home),
        ("XDG_CACHE_HOME", &cache),
        ("AGENT_RUNTIME_CACHE", &shared),
    ] {
        runner
            .env
            .push((name.to_owned(), value.display().to_string()));
    }
    let report = effect_report(&runner.op_fleet(&launch_request("KEN-2147", runner.state_dir())));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    let observation = &report["intent"]["observation"];
    assert_eq!(observation["cause"], "runtime-unbuilt", "{report}");
    assert_eq!(
        observation["setup"],
        setup.display().to_string(),
        "{report}"
    );
    assert!(
        observation["status"].as_str().is_some_and(|s| s != "0"),
        "{report}"
    );
    assert!(
        std::fs::symlink_metadata(home.join("y")).is_err(),
        "the setup wrote the home"
    );
    assert_eq!(
        std::fs::read(&binary).unwrap(),
        b"#!/bin/sh\n",
        "the setup wrote the shared cache"
    );
    assert_eq!(server.panes().len(), 1, "no window opened");
}

/// A lane's launch on a computer with no `tmux` refuses `unready` naming
/// its install before its intent persists: the fleet's record holds no
/// intent and no window opens.
#[test]
fn a_launch_with_no_tmux_refuses_before_its_intent_persists() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let path = path_without(&dir.path().join("no-tmux"), &["tmux"]);
    let out = runner.op_fleet_env(
        &launch_request("KEN-2137", runner.state_dir()),
        &[("PATH", &path)],
    );
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(
        stderr(&out).lines().next(),
        Some("orch-runtime: unready duty=launch program=tmux cause=absent fix=install-tmux")
    );
    assert_eq!(
        runner.fleet()["intents"].as_array().map_or(0, Vec::len),
        0,
        "an intent persisted before the launch asked"
    );
    assert_eq!(server.panes().len(), 1, "no window opened");
}

/// The hosted launch's world: a provider under the project's scripts
/// directory, the ssh client and the stub harness on the runtime's path, and
/// the host's worktree on this disk. The provider is the shipped ssh one
/// ([`HostedLaunch::ssh`]), or, for a kind kendex ships no provider of, one
/// whose answers are planted by argv ([`HostedLaunch::new`]).
struct HostedLaunch {
    runner: Runner,
    scripts: PathBuf,
    tools: PathBuf,
    host_path: PathBuf,
    ssh: Option<SshHost>,
}

/// The name the provider runs under in a world's scripts directory, which
/// its log names as the host.
const PROVIDER: &str = SSH_PROVIDER;

/// `files` written in the checkout `at` and committed there with every
/// other change it holds.
fn commit_files(at: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let file = at.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    git(at, &["add", "."]);
    commit(at, "row");
}

impl HostedLaunch {
    fn new(server: &Server, dir: &Path, record: Value) -> HostedLaunch {
        let mut runner = Runner::new(server, "stub-confirm");
        runner.verify = Some(5);
        runner.init_fleet();
        let scripts = runner
            .state_dir()
            .join(".agents")
            .join("skills")
            .join("orch")
            .join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::os::unix::fs::symlink(
            fixtures().join("lane-host").join("lane-host"),
            scripts.join(PROVIDER),
        )
        .unwrap();
        let tools = dir.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        std::os::unix::fs::symlink(fixtures().join("ssh").join("ssh"), tools.join("ssh")).unwrap();
        std::os::unix::fs::symlink(stub("stub-confirm"), tools.join("claude")).unwrap();
        runner.tools = Some(tools.clone());
        let host_path = dir.join("host-wt");
        std::fs::create_dir_all(&host_path).unwrap();
        let world = HostedLaunch {
            runner,
            scripts,
            tools,
            host_path,
            ssh: None,
        };
        world.plant(record);
        world
    }

    /// The world over the shipped ssh provider ([`SshHost`]) for `KEN-2134`,
    /// its log the provider's, the runner's account holding the credentials
    /// a create copies and its path holding the host's `ssh`.
    fn ssh(server: &Server, dir: &Path) -> HostedLaunch {
        let mut runner = Runner::new(server, "stub-confirm");
        runner.verify = Some(5);
        runner.init_fleet();
        let scripts = runner
            .state_dir()
            .join(".agents")
            .join("skills")
            .join("orch")
            .join("scripts");
        let host = SshHost::new(dir, &scripts, "KEN-2134");
        std::fs::write(runner.state_dir().join("setup-token"), "claude-token-row\n").unwrap();
        std::fs::write(
            runner.state_dir().join("auth.json"),
            r#"{"github-copilot":{"type":"api_key","key":"fixture-pi"}}"#,
        )
        .unwrap();
        runner.tools = Some(host.tools.clone());
        HostedLaunch {
            runner,
            scripts,
            tools: host.tools.clone(),
            host_path: host.worktree(),
            ssh: Some(host),
        }
    }

    /// `gh` among the world's tools answering the pull request a relaunch
    /// from its park keeps as `pending_pr`, o/r#7, still open, as the
    /// close's merge read finds it.
    fn pending_pull_open(&self) {
        std::os::unix::fs::symlink(fixtures().join("gh/gh"), self.tools.join("gh")).unwrap();
        let pull = json!({"number": 7, "state": "open", "title": "work", "body": "",
            "created_at": "2026-12-01T10:00:00Z", "merged_at": null, "merge_commit_sha": null,
            "author_association": "NONE", "user": null,
            "base": {"ref": "main", "sha": "1111111111111111111111111111111111111111"},
            "head": {"sha": "2222222222222222222222222222222222222222", "ref": "ken-2134",
                "repo": {"full_name": "o/r", "owner": {"login": "o", "type": "User"}}}});
        std::fs::write(
            self.tools.join("gh.json"),
            json!({"repos/o/r/pulls/7": {"body": pull}}).to_string(),
        )
        .unwrap();
    }

    /// The shipped provider's host; a world of another kind has none.
    fn ssh_host(&self) -> &SshHost {
        self.ssh
            .as_ref()
            .expect("a world over the shipped ssh provider")
    }

    /// The clone the inventory names.
    fn clone(&self) -> PathBuf {
        self.ssh_host().clone()
    }

    /// The repository the clone is cloned from.
    fn source(&self) -> PathBuf {
        self.ssh_host().source()
    }

    /// The host's home, where the provider's remote shell starts.
    fn home(&self) -> PathBuf {
        self.ssh_host().home()
    }

    /// `path` on the host's disk, relative to the host's home as the
    /// provider's remote shell resolves it; none where it is absent.
    fn on_host(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(self.home().join(path)).ok()
    }

    /// A first launch over the provider, confirmed, then its attempt
    /// retired with no landing: the lane stopped, its tree kept on the host.
    fn launched_and_retired(&self) {
        let first = effect_report(&self.runner.op_fleet(&self.request()));
        assert_eq!(first["intent"]["outcome"], "confirmed", "{first}");
        let retired = effect_report(&self.runner.op_fleet(&json!({
            "op": "close-owned-resources",
            "item": "KEN-2134",
            "no_landing": {"reason": "wrong-approach", "source": "overseer", "interrupt": true},
        })));
        assert_eq!(retired["intent"]["outcome"], "confirmed", "{retired}");
    }

    fn host(&self) -> String {
        self.host_path.display().to_string()
    }

    /// The host a hosted record names: the world's provider.
    fn provider(&self) -> String {
        self.scripts.join(PROVIDER).display().to_string()
    }

    /// The provider's answers for one launch of `KEN-2134`: the static ssh
    /// line with a local pane, a create naming this disk's worktree, the
    /// worktree's `.git` naming a clone, no marker until the launch puts
    /// one (its second read answers the root), the launch record `record`,
    /// the refresh and read-only records taken, and a host whose Claude
    /// settings already consent to the bypass the default posture launches
    /// under.
    fn plant(&self, record: Value) {
        let account = self.runner.state_dir().display().to_string();
        let host = self.host();
        let answers = json!({
            "capabilities": {"stdout": "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tpane=local\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\n"},
            "ownership --item KEN-2134": {"exit": 2},
            format!("create --item KEN-2134 --repo o/r --harness claude --account {account}"):
                {"stdout": format!("ssh-target=lane.example\tpath={host}\tremote-prefix=exec bash -c\n")},
            format!("cat --item KEN-2134 {host}/.git"): {"stdout": "gitdir: /srv/clone/.git/worktrees/lane\n"},
            "cat --item KEN-2134 /srv/clone/.git/lane-mail/ken-2134": {"exit": 2},
            "cat --item KEN-2134 /srv/clone/.git/lane-mail/ken-2134#2": {"stdout": format!("{host}\n")},
            "touch --item KEN-2134": {},
            "put --item KEN-2134 /srv/clone/.git/lane-mail/ken-2134": {},
            format!("cat --item KEN-2134 {host}/tmp/lane-mail/KEN-2134/session-rows.jsonl"): {"exit": 2},
            "cat --item KEN-2134 /srv/clone/.git/lane-launch/ken-2134.json": {"stdout": record.to_string()},
            format!("put --item KEN-2134 {HOST_GIT_DIR}/lane-refresh"): {},
            format!("put --item KEN-2134 {HOST_GIT_DIR}/lane-read-only"): {},
            "cat --item KEN-2134 .claude/settings.json": {"stdout": "{\"skipDangerousModePermissionPrompt\": true}\n"},
        });
        std::fs::write(
            self.scripts.join("lane-host.json"),
            serde_json::to_string(&answers).unwrap(),
        )
        .unwrap();
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.scripts.join("lane-host.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The bytes of each `put` of `path`, in the order the provider took
    /// them.
    fn puts(&self, path: &str) -> Vec<String> {
        let line = format!("ORCH_LANE_HOST={PROVIDER} put --item KEN-2134 {path}");
        self.calls()
            .iter()
            .enumerate()
            .filter(|(_, call)| **call == line)
            .map(|(at, _)| {
                std::fs::read_to_string(self.scripts.join(format!("lane-host.put.{}", at + 1)))
                    .unwrap()
            })
            .collect()
    }

    fn request(&self) -> Value {
        json!({
            "op": "launch-lane",
            "item": "KEN-2134",
            "harness": "claude",
            "mail_root": self.runner.state_dir().display().to_string(),
            "account": self.runner.state_dir().display().to_string(),
            "model": "claude-fable-5-1",
            "effort": "high",
            "class": CLASS,
            "class_reason": CLASS_REASON,
            "host": self.provider(),
            "repo": "o/r",
        })
    }

    fn hold_create(&self) -> (std::process::Child, PathBuf, u32) {
        // Hold the actual provider before create so the test can read the job's
        // ownership from the kernel while both launch processes are live.
        let root = self.runner.state_dir();
        let provider = self.scripts.join(PROVIDER);
        let real = provider.with_extension("real");
        std::fs::rename(&provider, &real).unwrap();
        let fifo = root.join("create.fifo");
        let mark = root.join("create.pid");
        let part = root.join("create.pid.part");
        mkfifo(&fifo);
        write_executable(
            &provider,
            format!(
                "#!/bin/bash\nif [ \"$1\" = create ]; then\n  exec 9<>'{}'\n  printf '%s\\n' \"$$\" > '{}'\n  mv '{}' '{}'\n  read -rt 120 -u 9 _ || exit 124\n  exec 9<&-\nfi\nexec '{}' \"$@\"\n",
                fifo.display(),
                part.display(),
                part.display(),
                mark.display(),
                real.display(),
            ),
        );
        let mut command = isolated();
        command
            .current_dir(root)
            .args([
                "--state-dir",
                root.to_str().unwrap(),
                "op",
                "--fleet",
                "--effect-exit",
                "--request-json",
                &self.request().to_string(),
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        self.runner.apply_env(&mut command);
        let mut child = command.spawn().unwrap();
        await_hold(&mut child, &mark, "create");
        let pid = std::fs::read_to_string(mark)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        (child, fifo, pid)
    }

    /// Interrupt a real hosted launch at its first pane read, with the
    /// provider's worktree created and the window ready to reconcile.
    fn interrupt_launch(&self, server: &Server) {
        let fifo = self.runner.state_dir().join("capture.fifo");
        let mark = self.runner.state_dir().join("capture.mark");
        mkfifo(&fifo);
        let mut child = self.runner.spawn_op_fleet(
            &self.request(),
            &[
                ("TMUX_REAL", &which_tmux()),
                ("TMUX_HOLD_FIFO", fifo.to_str().unwrap()),
                ("TMUX_HOLD_MARK", mark.to_str().unwrap()),
                ("TMUX_HOLD_VERB", "capture-pane"),
            ],
            &fixtures().join("tmux-hold"),
        );
        await_hold(&mut child, &mark, "capture-pane");
        let fleet = self.runner.fleet();
        let intent = fleet["intents"][0]["id"].as_str().unwrap();
        let runner = agent_runtime::record::job_record_path(self.runner.state_dir(), intent);
        assert!(matches!(
            agent_runtime::effects::job::read_handle(&runner),
            agent_runtime::effects::SidecarRead::Present(_)
        ));
        child.kill().unwrap();
        child.wait().unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !matches!(
            agent_runtime::effects::job::caller_bound_live(&runner),
            agent_runtime::reading::Reading::Gone
        ) {
            assert!(
                Instant::now() < deadline,
                "the launch job survived its caller"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let fleet = self.runner.fleet();
        let pane = fleet["intents"][0]["phase"]["pane"].as_str().unwrap();
        server.await_composer(pane);
        assert_eq!(fleet["lanes"][0]["status"], "preparing");
    }

    fn reconcile_launch(&self) -> Value {
        let report = self.runner.reconcile_one();
        assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
        report["lane"].clone()
    }

    fn hosted_mail(&self, args: &[&str]) -> String {
        let file = self.runner.state_dir().join("message.txt");
        std::fs::write(&file, "Which base?\n").unwrap();
        let out = program(lane_mail())
            .current_dir(&self.host_path)
            .args(args)
            .arg("--file")
            .arg(&file)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
        String::from_utf8(out.stdout).unwrap()
    }

    fn watch_mail(
        &self,
    ) -> (
        orch_runtime::watch::Produced,
        Vec<orch_runtime::watch::mail::Refused>,
    ) {
        use orch_runtime::watch::mail::{Config, MailDuty};
        use orch_runtime::watch::{Baseline, Tick};

        let state = self.runner.state_dir();
        let mut duty = MailDuty::new(
            orch_runtime::mailbox::Mailbox::new(isolated_program(lane_mail())),
            Config {
                fleet: state.join(agent_runtime::record::FLEET_FILE_NAME),
                common_root: state.to_path_buf(),
                request: state.join("mail-request"),
                snapshots: state.join("mail-snapshots"),
                interval: Duration::ZERO,
                mark_repeat: 1,
                unread: Duration::ZERO,
                tracker_asks: false,
            },
        );
        duty.turn(&Tick {
            duty: orch_runtime::schedule::Duty::Mail,
            now: Instant::now(),
            wall: 1_769_700_000,
            baseline: &Baseline::default(),
            clock: &FakeClock::new(),
        })
        .unwrap()
    }
}

#[test]
fn hosted_mail_root_survives_reconciliation_of_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::ssh(&server, dir.path());
    world.interrupt_launch(&server);
    let lane = world.reconcile_launch();
    assert_eq!(lane["mail_root"], world.host());
    assert_eq!(
        lane["checkout"],
        world.runner.state_dir().display().to_string()
    );
}

#[test]
fn hosted_mail_root_reaches_the_watch_and_context_report() {
    use orch_runtime::watch::{Event, context, hosted};

    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::ssh(&server, dir.path());
    world.interrupt_launch(&server);
    // The provider's disk and the control checkout can have identical
    // path text. Give the preparing record the checkout from that case.
    let mut fleet = world.runner.fleet();
    fleet["lanes"][0]["checkout"] = json!(world.host());
    fleet["lanes"][0]["mail_root"] = json!(world.host());
    world.runner.write_fleet(&fleet);
    let lane = world.reconcile_launch();
    assert_eq!(lane["mail_root"], lane["checkout"]);
    world.hosted_mail(&["notice", "--item", "KEN-2134"]);
    std::fs::write(
        world.host_path.join("tmp/lane-mail/KEN-2134/context.json"),
        r#"{"harness":"claude","tokens":1234,"window":200000,"at":"2026-01-29T15:20:00Z"}"#,
    )
    .unwrap();

    let (mail, refused) = world.watch_mail();
    let lane = serde_json::from_value(lane).unwrap();
    let caps = hosted::capabilities(&world.scripts, &world.provider()).unwrap();
    let read = context::lane(&lane, caps.files, &world.scripts, 1_769_700_000);
    assert!(refused.is_empty(), "{refused:?}");
    assert!(
        mail.events.iter().any(|e| matches!(
            e, Event::LaneNotice { item, .. } if item == "KEN-2134"
        )),
        "mail: {mail:?}; context: {read:?}"
    );
    let context::LaneContext::Own { record, .. } = read else {
        panic!("hosted lane context: {read:?}");
    };
    assert_eq!(record.tokens, Some(1234));
}

#[test]
fn hosted_mail_root_reaches_close_ask_and_last_mail() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::ssh(&server, dir.path());
    world.interrupt_launch(&server);
    world.reconcile_launch();
    let ask = world.hosted_mail(&["ask", "--item", "KEN-2134"]);
    let id = ask.trim().strip_prefix("id=").unwrap();

    let close = terminal_close("KEN-2134");
    let blocked = effect_report(&world.runner.op_fleet(&close));
    assert_eq!(
        blocked["intent"]["observation"]["cause"], "ask-unanswered",
        "{blocked}"
    );
    assert_eq!(blocked["intent"]["observation"]["ask"], id);

    world.hosted_mail(&["send", "--item", "KEN-2134", "--re", id]);
    world.hosted_mail(&["notice", "--item", "KEN-2134"]);
    let closed = effect_report(&world.runner.op_fleet(&close));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    let last = &closed["intent"]["observation"]["mail"];
    assert_eq!(last["envelopes"][0]["kind"], "notice", "{last}");
}

/// The watch renews on a refused terminal read and then closes the hosted
/// lane. The close passes both renewed variables and the runtime path to
/// the child that releases the ended item's origin branches.
#[test]
fn a_watch_terminal_close_passes_its_renewed_sign_in_to_branch_release() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let repo = repository_fixture(dir.path());
    let scripts = repo.join(".agents/skills/github/scripts");
    std::fs::create_dir_all(scripts.join("lib")).unwrap();
    std::fs::write(
        scripts.join("lib/gh-repo.sh"),
        "kendex_github_origin_slug() { printf '%s\\n' o/r; }\n",
    )
    .unwrap();
    write_executable(
        &scripts.join("gh-auth-ladder"),
        r#"#!/bin/sh
if [ -f expired ]; then
  printf 'GH_TOKEN=renewed-fixture\nGITHUB_TOKEN=renewed-secondary\n'
else
  printf 'GH_TOKEN=starting-fixture\nGITHUB_TOKEN=starting-secondary\n'
fi
"#,
    );
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    write_executable(
        &bin.join("gh"),
        r#"#!/bin/sh
case "$1 $2" in
  'api repos/o/r/issues/1')
    if [ "$GH_TOKEN" != renewed-fixture ] || [ "$GITHUB_TOKEN" != renewed-secondary ]; then
      touch expired
      echo 'gh: expired fixture (HTTP 401)' >&2
      exit 1
    fi
    echo '{"number":1,"state":"closed","state_reason":"completed","user":null,"author_association":"NONE"}' ;;
  'api repos/o/r/pulls?'*) echo '[]' ;;
  'api search/issues?'*) echo '{"total_count":0,"incomplete_results":false,"items":[]}' ;;
  *) exit 1 ;;
esac
"#,
    );
    let worktree = bin.join("worktree");
    write_executable(
        &worktree,
        r#"#!/bin/sh
[ "$*" = 'release-branches issue-1' ] || exit 2
if [ "$GH_TOKEN" = renewed-fixture ] && [ "$GITHUB_TOKEN" = renewed-secondary ] &&
   [ -x "$ORCH_RUNTIME_BINARY" ]; then
  echo received > release-child
else
  echo wrong-env > release-child
  exit 2
fi
"#,
    );
    let host = named_host(&bin, "lane-host");
    std::fs::write(
        bin.join("lane-host.json"),
        json!({
            "capabilities": {"stdout": "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tpane=local\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\tpreserve-branch=verb\n"},
            "list": {"stdout": ""},
        })
        .to_string(),
    )
    .unwrap();
    let mut row = lane("issue-1", "stopped", &runner, Value::Null);
    row["host"] = json!(host);
    row["tracker"] = json!("github");
    row["repo"] = json!("o/r");
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([row]);
    runner.write_fleet(&fleet);

    let log = dir.path().join("watch.err");
    let mut command = isolated();
    runner.apply_env(&mut command);
    command
        .current_dir(&repo)
        .arg("--state-dir")
        .arg(runner.state_dir())
        .args([
            "watch",
            "run",
            "--fleet",
            "--interval",
            "1",
            "--repo",
            "o/r",
            "--mail-program",
            &lane_mail().display().to_string(),
            "--mail-root",
            repo.to_str().unwrap(),
            "--socket",
            server.socket.to_str().unwrap(),
        ])
        .env("PATH", tool_path(&[&bin]))
        .env("WORKTREE_CLI", worktree)
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap());
    let mut watch = Owned(command.spawn().unwrap());
    let close = runner.wait_intent_settled("close-resources:issue-1:", Duration::from_secs(30));
    let stop = runner.run(&["watch", "stop", "--fleet"]);
    assert!(stop.status.success(), "{}", stderr(&stop));
    assert!(watch.0.wait().unwrap().success());
    let log = std::fs::read_to_string(log).unwrap();
    assert_eq!(close["outcome"], "confirmed", "{close}\n{log}");
    assert_eq!(
        close["observation"]["host_close"], "closed=absent item=issue-1",
        "{close}"
    );
    assert!(log.contains("github-sign-in-renewed generation=1"), "{log}");
    assert_eq!(
        std::fs::read_to_string(repo.join("release-child"))
            .as_deref()
            .ok(),
        Some("received\n"),
        "the branch release did not receive the renewed pair: {log}"
    );
}

#[test]
fn hosted_mail_root_missing_at_confirmation_requires_launch_proof() {
    use orch_runtime::watch::{Change, Event, hosted};

    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::ssh(&server, dir.path());
    world.interrupt_launch(&server);
    let mut fleet = world.runner.fleet();
    // An older launcher recorded this phase without the provider's root.
    fleet["intents"][0]["phase"]
        .as_object_mut()
        .unwrap()
        .remove("hosted_mail_root");
    world.runner.write_fleet(&fleet);
    let lane = world.reconcile_launch();
    let confirmed = world.runner.fleet();
    let mut mismatched = confirmed.clone();
    mismatched["lanes"][0]["launch"]["start"] = json!("an-earlier-process");
    world.runner.write_fleet(&mismatched);
    let (mail, refused) = world.watch_mail();
    assert!(
        refused
            .iter()
            .any(|r| r.target == "KEN-2134" && r.cause.contains("mail-root-unrecorded")),
        "{refused:?}"
    );
    assert!(
        mail.changes.iter().all(|change| match change {
            Change::Pass { .. } => true,
            Change::Set { identity, .. } | Change::Clear { identity, .. } => identity != "KEN-2134",
        }),
        "{mail:?}"
    );

    world.runner.write_fleet(&confirmed);
    world.hosted_mail(&["notice", "--item", "KEN-2134"]);
    let (mail, refused) = world.watch_mail();
    assert!(refused.is_empty(), "{refused:?}");
    assert!(
        mail.events
            .iter()
            .any(|event| matches!(event, Event::LaneNotice { item, .. } if item == "KEN-2134")),
        "{mail:?}"
    );
    assert!(lane["mail_root"].is_null(), "{lane}");
    assert!(world.runner.fleet()["lanes"][0]["mail_root"].is_null());
    let lane = serde_json::from_value(lane).unwrap();
    assert_eq!(
        hosted::record_left(&world.scripts, &lane),
        hosted::Answer::Unreadable {
            cause: "mail-root-unrecorded".to_owned(),
        }
    );
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostedCloseFailure {
    CreateRefused,
    RetryFailed,
    CreateUnknown,
    FreshRelaunch,
    WindowHook,
}

fn seed_parked_hosted_lane(world: &HostedLaunch) {
    let mut prior = lane("KEN-2134", "parked", &world.runner, Value::Null);
    prior["host"] = json!(world.provider());
    prior["kind"] = json!("ssh");
    prior["repo"] = json!("o/r");
    prior["mail_root"] = json!("/old/sandbox/worktree");
    prior["mail_root_confirmed"] = json!(true);
    prior["launched_at"] = json!("2026-01-29T15:20:00Z");
    prior["parked"] = json!({
        "repo": "o/r", "pr": 7, "head": "h2", "at": "2026-01-29T15:40:00Z"
    });
    let mut fleet = world.runner.fleet();
    fleet["lanes"] = json!([prior]);
    world.runner.write_fleet(&fleet);
}

impl HostedCloseFailure {
    const CASES: [Self; 5] = [
        Self::CreateRefused,
        Self::RetryFailed,
        Self::CreateUnknown,
        Self::FreshRelaunch,
        Self::WindowHook,
    ];

    fn server(self, dir: &Path) -> Server {
        if self != Self::WindowHook {
            return Server::start(dir, "fleet");
        }
        let config = dir.join("tmux.conf");
        std::fs::write(
            &config,
            "set-hook -g after-new-window 'run-shell \"exit 1\"'\n",
        )
        .unwrap();
        Server::start_with_config(dir, "fleet", &config)
    }

    fn status(self) -> &'static str {
        match self {
            Self::CreateUnknown => "preparing",
            Self::CreateRefused | Self::RetryFailed | Self::FreshRelaunch | Self::WindowHook => {
                "stopped"
            }
        }
    }

    fn launch(self, world: &HostedLaunch, server: &Server, admission: bool) {
        let path = world.scripts.join("lane-host.json");
        let mut answers: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let account = world.runner.state_dir().display();
        let base_create =
            format!("create --item KEN-2134 --repo o/r --harness claude --account {account}");
        let flags = if admission { " --admission" } else { "" };
        let create = format!("{base_create}{flags}");
        let fresh_create = answers[base_create.as_str()].clone();
        let accepted = json!({
            "exit": 75,
            "stdout": format!(
                "{}\tstate=preparing\n",
                fresh_create["stdout"].as_str().unwrap().trim_end(),
            ),
        });
        answers["list"] = json!({"stdout": "o/r/KEN-2134\trunning\t-\tsandbox-a\n"});
        let caps = answers["capabilities"]["stdout"]
            .as_str()
            .unwrap()
            .trim_end();
        let admission_cap = if admission { "\tadmission=verb" } else { "" };
        answers["capabilities"]["stdout"] =
            json!(format!("{caps}\tpreserve-branch=verb{admission_cap}\n"));
        if admission {
            let line = fresh_create["stdout"].as_str().unwrap().trim_end();
            answers[create.as_str()] = json!({"stdout": format!("{line}\tproof=sandbox-a.4\n")});
        }
        match self {
            Self::CreateRefused => {
                answers[create.as_str()] = json!({"exit": 1, "stderr": "lane-host-fixture: create-failed item=KEN-2134\n"});
            }
            Self::RetryFailed => {
                answers[create.as_str()] = accepted.clone();
                answers[format!("{base_create} --relaunch{flags}")] = accepted;
                answers["wait --item KEN-2134"] = json!({"exit": 1});
            }
            Self::CreateUnknown => {
                answers[create.as_str()] = json!({"exit": 255});
            }
            Self::FreshRelaunch => {
                // The prior lane belongs to an old sandbox. Start names it
                // unknown, then create returns success for a fresh disk.
                seed_parked_hosted_lane(world);
                let caps = answers["capabilities"]["stdout"].as_str().unwrap();
                answers["capabilities"]["stdout"] = json!(caps.replace("park=none", "park=verb"));
                answers["start --item KEN-2134"] = json!({
                    "exit": 1, "stderr": "lane-host-fixture: item-unknown item=KEN-2134\n",
                });
                answers["list"] = json!({
                    "after": &create,
                    "unmet": {"stdout": "o/r/KEN-2134\tstopped\t-\told-sandbox\n"},
                    "stdout": "o/r/KEN-2134\trunning\t-\tfresh-sandbox\n",
                });
                answers[format!("put --item KEN-2134 {HOST_GIT_DIR}/lane-refresh")] =
                    json!({"exit": 1});
            }
            Self::WindowHook => {
                // Keep the successful create from HostedLaunch::plant. The
                // after-new-window hook fails before tmux sends the line.
                answers["list"] = json!({
                    "after": &create,
                    "unmet": {"stdout": ""},
                    "stdout": "o/r/KEN-2134\trunning\t-\tfresh-sandbox\n",
                });
            }
        }
        std::fs::write(&path, answers.to_string()).unwrap();
        if self == Self::RetryFailed {
            let first = effect_report(&world.runner.op_fleet(&world.request()));
            assert_eq!(first["intent"]["outcome"], "failed", "{self:?}: {first}");
            assert_eq!(first["lane"]["unstarted"], true, "{self:?}: {first}");
        }
        let before = server.panes();
        let launched = effect_report(&world.runner.op_fleet(&world.request()));
        let observation = &launched["intent"]["observation"];
        let verbs = world.verbs();
        match self {
            Self::CreateRefused => {
                assert!(verbs.contains(&create), "{self:?}: {verbs:?}");
                assert!(
                    observation["cause"]
                        .as_str()
                        .is_some_and(|cause| cause.starts_with("host-create-failed ")),
                    "{self:?}: {launched}"
                );
            }
            Self::RetryFailed => {
                assert!(
                    verbs.contains(&format!("{base_create} --relaunch{flags}")),
                    "{self:?}: {verbs:?}"
                );
                assert_eq!(
                    verbs
                        .iter()
                        .filter(|verb| *verb == "wait --item KEN-2134")
                        .count(),
                    2
                );
            }
            Self::CreateUnknown => {
                assert_eq!(
                    observation["note"], "host-create-unknown",
                    "{self:?}: {launched}"
                );
            }
            Self::FreshRelaunch => {
                let start = verbs
                    .iter()
                    .position(|verb| verb == "start --item KEN-2134")
                    .unwrap();
                let created = verbs.iter().position(|verb| *verb == create).unwrap();
                let marker = format!("put --item KEN-2134 {HOST_GIT_DIR}/lane-refresh");
                let marked = verbs.iter().position(|verb| *verb == marker).unwrap();
                assert!(start < created && created < marked, "{self:?}: {verbs:?}");
                assert!(
                    !verbs.iter().any(|verb| verb.contains(" --relaunch")),
                    "{verbs:?}"
                );
                assert_eq!(
                    observation["host_start"], "item-unknown",
                    "{self:?}: {launched}"
                );
                assert_eq!(
                    observation["route_cause"], "sandbox-absent",
                    "{self:?}: {launched}"
                );
                assert_eq!(
                    launched["lane"]["sandbox"], "standing",
                    "{self:?}: {launched}"
                );
                assert!(
                    observation["cause"]
                        .as_str()
                        .is_some_and(|cause| cause.starts_with("marker-failed ")),
                    "{self:?}: {launched}"
                );
            }
            Self::WindowHook => {
                assert!(verbs.contains(&create), "{self:?}: {verbs:?}");
                assert_eq!(
                    launched["lane"]["sandbox"], "standing",
                    "{self:?}: {launched}"
                );
                assert_eq!(
                    observation["note"], "launch-line-unsent",
                    "{self:?}: {launched}"
                );
                assert_eq!(
                    observation["refusal"], "tmux-refused",
                    "{self:?}: {launched}"
                );
                assert_eq!(server.panes(), before, "{self:?}: window left open");
            }
        }
        let outcome = if self == Self::CreateUnknown {
            "unconfirmed"
        } else {
            "failed"
        };
        assert_eq!(
            launched["intent"]["outcome"], outcome,
            "{self:?}: {launched}"
        );
        let fleet = world.runner.fleet();
        let record = &fleet["lanes"][0];
        assert_eq!(record["status"], self.status(), "{self:?}: {record}");
        assert_eq!(
            record["mail_root"], record["checkout"],
            "{self:?}: {record}"
        );
        assert!(record["mail_root"].is_string(), "{self:?}: {record}");
        assert_ne!(record["mail_root_confirmed"], true, "{self:?}: {record}");
        assert!(record["unstarted"].is_null(), "{self:?}: {record}");
    }
}

#[test]
fn hosted_mail_root_pending_at_close_is_unread() {
    let dir = tempfile::tempdir().unwrap();
    let failure = HostedCloseFailure::CreateUnknown;
    let server = failure.server(dir.path());
    let world = HostedLaunch::new(&server, dir.path(), json!({}));
    failure.launch(&world, &server, false);
    let before_close = world.calls().len();
    let closed = effect_report(&world.runner.op_fleet(&terminal_close("KEN-2134")));
    let reading = &closed["intent"]["observation"];
    assert_eq!(closed["intent"]["outcome"], "unconfirmed", "{closed}");
    assert_eq!(reading["mail"], "unread", "{reading}");
    let cause = reading["cause"].as_str().unwrap();
    assert!(
        cause.split_whitespace().any(|word| word == "root-pending"),
        "{reading}"
    );
    let checkout = world.runner.state_dir().display().to_string();
    let calls = world.calls();
    assert!(
        calls[before_close..]
            .iter()
            .all(|line| !line.contains(&checkout)),
        "{calls:?}"
    );
}

#[test]
fn a_started_hosted_lane_closes_using_its_confirmed_launch_mail_root() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::new(
        &server,
        dir.path(),
        json!({"runtime": "/cache/bin/orch-runtime-k"}),
    );
    let path = world.scripts.join("lane-host.json");
    let mut answers: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let root = world.host();
    let mail = format!("cat --item KEN-2134 {root}/tmp/lane-mail/KEN-2134/to-overseer.jsonl");
    for file in [
        "to-lane.jsonl",
        "to-overseer.jsonl",
        "to-overseer.jsonl.numbering",
        "to-lane.cursor",
        "to-lane.cursor.lock",
    ] {
        answers[format!("cat --item KEN-2134 {root}/tmp/lane-mail/KEN-2134/{file}")] =
            json!({"exit": 2});
    }
    std::fs::write(&path, answers.to_string()).unwrap();
    world.launched_and_retired();
    git_checkout(&world.host_path);
    world.hosted_mail(&["notice", "--item", "KEN-2134"]);
    let notice = std::fs::read_to_string(
        world
            .host_path
            .join("tmp/lane-mail/KEN-2134/to-overseer.jsonl"),
    )
    .unwrap();
    let mut fleet = world.runner.fleet();
    let lane = &mut fleet["lanes"][0];
    assert_eq!(lane["status"], "stopped");
    lane["mail_root"] = lane["checkout"].clone();
    lane["mail_root_confirmed"] = json!(false);
    let checkout = lane["checkout"].as_str().unwrap().to_owned();
    world.runner.write_fleet(&fleet);

    let caps = answers["capabilities"]["stdout"]
        .as_str()
        .unwrap()
        .trim_end();
    answers["capabilities"]["stdout"] =
        json!(format!("{caps}\tadmission=verb\tpreserve-branch=verb\n"));
    answers["ownership --item KEN-2134"] = json!({
        "stdout": "ownership item=KEN-2134 repo=o/r proof=sandbox-a.5 handed=yes started=yes since=2026-01-29T15:20:00Z\n"
    });
    answers[&mail] = json!({"stdout": notice});
    let cleanup = "close --item KEN-2134 --preserve-branch";
    answers[cleanup] = json!({"stdout": "preserved=absent\nkept=none\n"});
    std::fs::write(&path, answers.to_string()).unwrap();
    let before = world.verbs().len();

    let close = reply(
        &world
            .runner
            .op_fleet(&json!({"op": "close-lane", "item": "KEN-2134"})),
    );
    assert_eq!(close["result"]["word"], "closed", "{close}");
    assert_eq!(
        world.runner.fleet()["lanes"][0]["status"],
        "done",
        "{close}"
    );
    assert_eq!(
        close["result"]["observation"]["mail"]["count"], 1,
        "{close}"
    );
    let verbs = world.verbs();
    let calls = &verbs[before..];
    assert!(
        calls.iter().filter(|verb| *verb == &mail).count() >= 2,
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .all(|verb| !verb.starts_with(&format!("cat --item KEN-2134 {checkout}/"))),
        "{calls:?}"
    );
    assert_eq!(calls.last().map(String::as_str), Some(cleanup), "{calls:?}");
}

#[test]
fn a_close_starts_a_stopped_sandbox_once_to_read_its_mail() {
    for (case, preflight) in [
        ("closed", true),
        ("start-refused", true),
        ("closed", false),
        ("ask-unanswered", true),
        ("restore-refused", true),
        ("guard-mail-unread", true),
        ("stopped-again", true),
        ("park-unsupported", true),
        ("close-refused", true),
        ("guard-on-repeat", true),
        ("guard-on-repeat-with-viewer", true),
    ] {
        let park = case != "park-unsupported";
        let started = park && case != "start-refused";
        let guard_retry = matches!(case, "guard-on-repeat" | "guard-on-repeat-with-viewer");
        let with_viewer = case == "guard-on-repeat-with-viewer";
        let ask = matches!(case, "ask-unanswered" | "restore-refused") || guard_retry;
        let stopped_again = case == "stopped-again";
        let restore_refused = matches!(case, "restore-refused" | "guard-mail-unread");
        let close_refused = case == "close-refused" || guard_retry;
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let world = HostedLaunch::new(&server, dir.path(), json!({}));
        let mut record = lane("KEN-H", "stopped", &world.runner, Value::Null);
        record["host"] = json!(world.provider());
        record["kind"] = json!("ssh");
        record["read_only"] = json!(true);
        record["mail_root"] = json!(world.host());
        record["mail_root_confirmed"] = json!(true);
        if with_viewer {
            let pane = server.open_stub(
                "KEN-H",
                "stub-confirm",
                world.runner.state_dir(),
                world.runner.state_dir(),
            );
            record["viewer"] = json!(true);
            record["launch"] =
                json!({"pane": pane, "server": server.pid, "server_start": server.start});
        }
        let mut fleet = world.runner.fleet();
        fleet["lanes"] = json!([record]);
        world.runner.write_fleet(&fleet);
        let start = "start --item KEN-H";
        let stop = "stop-sandbox --item KEN-H";
        let close = "close --item KEN-H";
        let unreachable = json!({"exit": 2, "stderr": "host-unreachable=KEN-H state=stopped\n"});
        let stopped = "o/r/KEN-H\tstopped\t-\tsandbox-a\n";
        let running = "o/r/KEN-H\trunning\t-\tsandbox-a\n";
        let caps = if park {
            DETACHED_CAPABILITIES.replace("park=none", "park=verb")
        } else {
            DETACHED_CAPABILITIES.to_owned()
        };
        let mut answers = json!({
            "capabilities": {"stdout": caps},
            "status --item KEN-H --harness claude": {"stdout": "exited\n"},
            "list": if started && !stopped_again {
                json!({"after": start, "unmet": {"stdout": stopped}, "stdout": running})
            } else {
                json!({"stdout": stopped})
            },
            start: if started {
                json!({"stdout": "sandbox-started item=KEN-H\n"})
            } else {
                json!({"exit": 1, "stderr": "start-refused item=KEN-H fix=retry-start\n"})
            },
            close: if close_refused {
                json!({"exit": 3, "stderr": "close-refused path=/w/ken-h\n"})
            } else {
                json!({"stdout": "kept=none\n"})
            },
            stop: if restore_refused {
                json!({"exit": 1, "stderr": "sandbox-stop-refused item=KEN-H\n"})
            } else {
                json!({"stdout": "sandbox-stopped item=KEN-H\n"})
            },
            "touch --item KEN-H": {"after": start, "unmet": unreachable},
        });
        let mail = |file: &str| {
            format!(
                "cat --item KEN-H {}/tmp/lane-mail/KEN-H/{file}",
                world.host()
            )
        };
        for file in [
            "to-lane.jsonl",
            "to-overseer.jsonl",
            "to-overseer.jsonl.numbering",
            "to-lane.cursor",
            "to-lane.cursor.lock",
        ] {
            answers[mail(file)] = json!({"exit": 2, "after": start, "unmet": unreachable});
        }
        if case == "guard-mail-unread" {
            answers["touch --item KEN-H"]["exit"] = json!(1);
            answers["touch --item KEN-H"]["stderr"] =
                json!("host-unreachable=KEN-H state=running\n");
        }
        let ask_id = if ask {
            git_checkout(&world.host_path);
            let id = world.hosted_mail(&["ask", "--item", "KEN-H"]);
            let outbox = world
                .host_path
                .join("tmp/lane-mail/KEN-H/to-overseer.jsonl");
            answers[mail("to-overseer.jsonl")]["stdout"] =
                json!(std::fs::read_to_string(&outbox).unwrap());
            answers[mail("to-overseer.jsonl")]["exit"] = json!(0);
            Some(id.trim().strip_prefix("id=").unwrap().to_owned())
        } else {
            None
        };
        if stopped_again {
            for file in ["to-overseer.jsonl", "to-lane.jsonl"] {
                answers[format!("{}#3", mail(file))] = json!({
                    "exit": 1,
                    "stderr": "host-unreachable=KEN-H state=stopped\n"
                });
            }
        }
        world.plant_detached("exec true", answers.clone());
        if case == "restore-refused" {
            // Snapshot the real journal at provider entry, before the
            // scripted start can report that compute is up.
            let provider = PathBuf::from(world.provider());
            let fixture = std::fs::read_to_string(&provider).unwrap();
            let entry = "\nprior=0\n";
            assert_eq!(fixture.matches(entry).count(), 1);
            let inspect = r#"
if [ "${1:-}" = start ]; then
  cp -- "$here/../../../../workflow-state-oversee.json" "$here/journal-at-start.json" || exit 64
fi
prior=0
"#;
            std::fs::remove_file(&provider).unwrap();
            write_executable(&provider, fixture.replacen(entry, inspect, 1));
        }
        if guard_retry {
            let first = effect_report(
                &world
                    .runner
                    .op_fleet(&json!({"op": "close-owned-resources", "item": "KEN-H"})),
            );
            assert_eq!(first["intent"]["outcome"], "unconfirmed", "{first}");
            assert_eq!(first["intent"]["observation"]["host_close"], "refused");
            assert!(first["intent"]["close_mail_guard"].is_null(), "{first}");
            assert!(world.verbs().iter().any(|verb| verb == stop));
            std::fs::remove_file(world.scripts.join("lane-host.log")).unwrap();
        }
        let request = if preflight {
            json!({"op": "close-lane", "item": "KEN-H"})
        } else {
            json!({"op": "close-owned-resources", "item": "KEN-H"})
        };
        let out = world.runner.op_fleet(&request);
        let answer = reply(&out);
        let calls = world.verbs();
        match case {
            "closed" => assert_eq!(answer["ok"], true, "{case}: {answer}"),
            "start-refused" => {
                assert_eq!(answer["refusal"]["key"], "mail-read-failed", "{answer}");
                let cause = refusal_field(&answer, "cause").unwrap();
                assert!(
                    cause.contains("start-refused item=KEN-H fix=retry-start"),
                    "{cause}"
                );
            }
            "ask-unanswered" | "guard-on-repeat" => {
                assert_eq!(answer["refusal"]["key"], "ask-unanswered", "{answer}");
                assert_eq!(refusal_field(&answer, "ask"), ask_id);
                let fleet = world.runner.fleet();
                assert_eq!(fleet["intents"][0]["outcome"], "failed");
                assert_eq!(fleet["intents"][0]["close_mail_guard"], true);
                assert_eq!(fleet["intents"].as_array().unwrap().len(), 1);
            }
            "guard-on-repeat-with-viewer" => {
                let observation = &answer["result"]["observation"];
                assert_eq!(answer["result"]["word"], "unconfirmed", "{answer}");
                assert_eq!(observation["ask"], ask_id.unwrap(), "{answer}");
                let provider = &observation["close_failures"]["provider-close"];
                assert_eq!(provider["host_close"], "refused", "{answer}");
                assert_eq!(provider["path"], "/w/ken-h", "{answer}");
            }
            "park-unsupported" => {
                assert_eq!(answer["refusal"]["key"], "mail-read-failed", "{answer}");
                assert!(
                    world.runner.fleet()["intents"]
                        .as_array()
                        .is_none_or(Vec::is_empty)
                );
            }
            "restore-refused" | "guard-mail-unread" => {
                let obs = &answer["result"]["observation"];
                assert_eq!(answer["result"]["word"], "unconfirmed", "{answer}");
                if let Some(ask_id) = &ask_id {
                    assert_eq!(obs["mail_guard_refusal"], "ask-unanswered", "{answer}");
                    assert_eq!(obs["cause"], "ask-unanswered", "{answer}");
                    assert_eq!(obs["ask"], *ask_id, "{answer}");
                } else {
                    assert_eq!(obs["mail_guard_refusal"], "mail-read-failed", "{answer}");
                    assert_eq!(obs["mail"], "unread", "{answer}");
                    assert!(obs["mail_read"].is_null(), "{answer}");
                    assert!(
                        obs["mail_detail"].as_str().is_some_and(|detail| {
                            detail.starts_with("pending: status=")
                                && detail.contains("host-unreachable")
                        }),
                        "{answer}"
                    );
                }
                assert!(
                    obs["mail_power_restore"]
                        .as_str()
                        .unwrap()
                        .contains("sandbox-stop-refused"),
                    "{answer}"
                );
                if case == "restore-refused" {
                    let at_start: Value = serde_json::from_slice(
                        &std::fs::read(world.scripts.join("journal-at-start.json")).unwrap(),
                    )
                    .unwrap();
                    let open = &at_start["intents"][0];
                    assert_eq!(open["op"], "close-resources", "{at_start}");
                    assert_eq!(open["target"], "KEN-H", "{at_start}");
                    assert_ne!(open["outcome"], "confirmed", "{at_start}");
                    assert_eq!(
                        open["lane_obligations"]["mail_power"], "sandbox-a",
                        "{at_start}"
                    );
                }
                assert_eq!(
                    world.runner.fleet()["intents"][0]["lane_obligations"]["mail_power"],
                    "sandbox-a"
                );
            }
            "close-refused" => {
                assert_eq!(answer["result"]["word"], "unconfirmed", "{answer}");
                assert_eq!(
                    answer["result"]["observation"]["host_close"], "refused",
                    "{answer}"
                );
            }
            "stopped-again" => {
                assert_eq!(
                    answer["result"]["word"], "unconfirmed",
                    "{answer}\n{calls:?}"
                );
                assert_eq!(
                    answer["result"]["observation"]["mail"], "unread",
                    "{answer}"
                );
            }
            _ => unreachable!(),
        }
        let expected = if case == "closed" { "done" } else { "stopped" };
        assert_eq!(
            world.runner.fleet()["lanes"][0]["status"],
            expected,
            "{case}: {answer}"
        );
        assert_eq!(
            calls.iter().filter(|verb| *verb == start).count(),
            usize::from(park),
            "{case}: {calls:?}"
        );
        assert_eq!(
            calls.iter().any(|verb| verb == close),
            case == "closed" || case == "close-refused",
            "{case}: {calls:?}"
        );
        if ask || close_refused || restore_refused {
            let start_at = calls.iter().position(|verb| verb == start).unwrap();
            let stop_at = calls.iter().position(|verb| verb == stop).unwrap();
            assert!(start_at < stop_at, "{case}: {calls:?}");
        } else {
            assert!(!calls.iter().any(|verb| verb == stop), "{case}: {calls:?}");
        }
        if restore_refused {
            let start_at = calls.iter().position(|verb| verb == start).unwrap();
            let stop_at = calls.iter().position(|verb| verb == stop).unwrap();
            // lane-mail lists once to report a failed probe's power state.
            // Orch lists once more to identify the sandbox it may start.
            for (verb, count) in [("list", 2), ("capabilities", 1)] {
                assert_eq!(
                    calls[..start_at]
                        .iter()
                        .filter(|call| call.as_str() == verb)
                        .count(),
                    count,
                    "{case}: {calls:?}"
                );
            }
            assert!(
                calls[start_at + 1..stop_at].contains(&mail("to-lane.jsonl")),
                "{case}: {calls:?}"
            );
            if ask {
                assert!(
                    calls[start_at + 1..stop_at].contains(&mail("to-overseer.jsonl")),
                    "{case}: {calls:?}"
                );
            }

            let original = &answer["result"]["observation"];
            let reconciled = world.runner.reconcile_one();
            assert_eq!(
                reconciled["intent"]["outcome"], "unconfirmed",
                "{reconciled}"
            );
            let observed = &reconciled["intent"]["observation"];
            assert_eq!(
                observed["mail_power_restore"],
                original["mail_power_restore"]
            );

            answers[stop] = json!({"exit": 1, "stderr": "sandbox-stop-retry-refused item=KEN-H\n"});
            world.plant_detached("exec true", answers.clone());
            let retried = reply(&world.runner.op_fleet(&request));
            assert_eq!(retried["result"]["word"], "unconfirmed", "{retried}");
            let retry = &retried["result"]["observation"];
            for key in [
                "ask",
                "cause",
                "mail_guard_refusal",
                "mail_detail",
                "mail",
                "mail_read",
            ] {
                assert_eq!(observed[key], original[key], "{key}: {reconciled}");
                assert_eq!(retry[key], original[key], "{key}: {retried}");
            }
            assert!(
                retry["mail_power_restore"]
                    .as_str()
                    .is_some_and(|cause| { cause.contains("sandbox-stop-retry-refused") }),
                "{retried}"
            );
        }
        if case == "restore-refused" {
            answers[stop] = json!({"stdout": "sandbox-stopped item=KEN-H\n"});
            world.plant_detached("exec true", answers);
            let retried = reply(&world.runner.op_fleet(&request));
            assert_eq!(retried["refusal"]["key"], "ask-unanswered", "{retried}");
            let fleet = world.runner.fleet();
            assert_eq!(fleet["intents"][0]["outcome"], "failed", "{fleet}");
            assert!(
                fleet["intents"][0]["lane_obligations"]["mail_power"].is_null(),
                "{fleet}"
            );
            let calls = world.verbs();
            assert_eq!(
                calls.iter().filter(|verb| *verb == start).count(),
                1,
                "{calls:?}"
            );
            assert_eq!(
                calls.iter().filter(|verb| *verb == stop).count(),
                3,
                "{calls:?}"
            );
        }
    }
}

#[test]
fn settling_a_hosted_reading_lane_closes_its_sandbox_and_agent() {
    let item = "verify-KEN-1-box-2";
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::new(&server, dir.path(), json!({}));
    let mut record = lane(item, "running", &world.runner, Value::Null);
    record["host"] = json!(world.provider());
    record["kind"] = json!("ssh");
    record["read_only"] = json!(true);
    record["mail_root"] = json!(world.host());
    record["mail_root_confirmed"] = json!(true);
    record["viewer"] = json!(true);
    let mut fleet = world.runner.fleet();
    fleet["lanes"] = json!([record]);
    world.runner.write_fleet(&fleet);
    let close = format!("close --item {item}");
    let stop = format!("stop --item {item} --harness claude");
    let mut answers = json!({
        format!("capture --item {item}"): {"stdout": CLAUDE_AT_COMPOSER},
        format!("touch --item {item}"): {},
        stop.as_str(): {"stdout": format!("stopped item={item} processes=1\n")},
        format!("status --item {item} --harness claude"): {
            "after": stop,
            "unmet": {"stdout": "running\n"},
            "stdout": "exited\n",
        },
        "list": {
            "after": close,
            "unmet": {"stdout": format!("o/r/{item}\trunning\t-\tsandbox-a\n")},
            "stdout": "",
        },
        close.as_str(): {"stdout": "kept=none\n"},
    });
    for file in [
        "to-lane.jsonl",
        "to-overseer.jsonl",
        "to-overseer.jsonl.numbering",
        "to-lane.cursor",
        "to-lane.cursor.lock",
    ] {
        answers[format!(
            "cat --item {item} {}/tmp/lane-mail/{item}/{file}",
            world.host()
        )] = json!({"exit": 2});
    }
    world.plant_detached("exec true", answers);
    let provider = world.provider();
    let status = || {
        world.runner.run(&[
            "host",
            "--host",
            &provider,
            "status",
            "--item",
            item,
            "--harness",
            "claude",
        ])
    };
    let list = || world.runner.run(&["host", "--host", &provider, "list"]);
    let lane_status = reply(&world.runner.run(&["lane", "status", "--item", item]));
    assert_eq!(lane_status["result"]["state"], "idle", "{lane_status}");
    let refused = reply(
        &world
            .runner
            .op_fleet(&json!({"op": "close-lane", "item": item})),
    );
    assert_eq!(refused["refusal"]["key"], "lane-live", "{refused}");
    assert_eq!(refusal_field(&refused, "state").as_deref(), Some("idle"));
    assert!(world.verbs().iter().all(|verb| verb != &close));
    let before = list();
    assert!(before.status.success(), "{}", stderr(&before));
    assert_eq!(
        orch_runtime::watch::hosted::listed_in(&String::from_utf8_lossy(&before.stdout), item)
            .as_deref(),
        Some("running")
    );

    let settled = effect_report(&world.runner.op_fleet(&json!({
        "op": "close-owned-resources",
        "item": item,
        "ended": {"source": "https://example.com/verification-result"},
    })));
    assert_eq!(settled["intent"]["outcome"], "confirmed", "{settled}");
    assert_eq!(
        world.runner.fleet()["lanes"][0]["status"],
        "done",
        "{settled}"
    );
    let after = list();
    assert!(after.status.success(), "{}", stderr(&after));
    assert_eq!(
        orch_runtime::watch::hosted::listed_in(&String::from_utf8_lossy(&after.stdout), item),
        None
    );
    let agent = status();
    assert!(agent.status.success(), "{}", stderr(&agent));
    assert_eq!(agent.stdout, b"exited\n");
}

/// A provider refuses to close a sandbox whose harness runs, and no stop on
/// this machine reaches that harness: an `ended` close of a hosted lane asks
/// the provider's stop first, a viewer's and a non-viewer's alike.
#[test]
fn an_ended_close_of_a_hosted_pi_lane_stops_its_harness_before_the_provider_close() {
    let item = "KEN-2134";
    for viewer in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let world = HostedLaunch::new(&server, dir.path(), json!({}));
        let mut record = lane(item, "running", &world.runner, Value::Null);
        record["harness"] = json!("pi");
        record["host"] = json!(world.provider());
        record["kind"] = json!("ssh");
        record["read_only"] = json!(true);
        record["mail_root"] = json!(world.host());
        record["mail_root_confirmed"] = json!(true);
        record["viewer"] = json!(viewer);
        let mut fleet = world.runner.fleet();
        fleet["lanes"] = json!([record]);
        world.runner.write_fleet(&fleet);
        let stop = format!("stop --item {item} --harness pi");
        let close = format!("close --item {item}");
        let mut answers = json!({
            format!("touch --item {item}"): {},
            stop.as_str(): {"stdout": format!("stopped item={item} processes=1\n")},
            format!("status --item {item} --harness pi"): {
                "after": stop,
                "unmet": {"stdout": "running\n"},
                "stdout": "exited\n",
            },
            close.as_str(): {
                "after": stop,
                "unmet": {"exit": 3, "stderr": format!("close-harness-running item={item} harness=pi\n")},
                "stdout": "kept=none\n",
            },
            "list": {
                "after": close,
                "unmet": {"stdout": format!("o/r/{item}\trunning\t-\tsandbox-a\n")},
                "stdout": "",
            },
        });
        for file in [
            "to-lane.jsonl",
            "to-overseer.jsonl",
            "to-overseer.jsonl.numbering",
            "to-lane.cursor",
            "to-lane.cursor.lock",
        ] {
            answers[format!(
                "cat --item {item} {}/tmp/lane-mail/{item}/{file}",
                world.host()
            )] = json!({"exit": 2});
        }
        world.plant_detached("exec true", answers);

        let report = effect_report(&world.runner.op_fleet(&json!({
            "op": "close-owned-resources",
            "item": item,
            "ended": {"source": "worktree-gone"},
        })));
        let verbs = world.verbs();
        assert_eq!(
            report["intent"]["outcome"], "confirmed",
            "viewer={viewer}: {report}\n{verbs:?}"
        );
        let stopped = verbs.iter().position(|v| *v == stop);
        let closed = verbs.iter().position(|v| *v == close);
        assert!(
            stopped.is_some() && stopped < closed,
            "viewer={viewer}: {verbs:?}"
        );
        assert_eq!(world.runner.fleet()["lanes"][0]["status"], "done");
    }
}

/// The provider owns the harness process. A capture can follow its first
/// Running read across exit; a stale Running answer can be superseded only
/// by a second provider read of the same named harness.
#[test]
fn a_hosted_reading_lane_closes_when_the_harness_exits_during_capture() {
    let item = "verify-KEN-1-box-2";
    let shell = "dev@worker:~/checkout$ \n";
    let composer = "› Verify the result\n\n• Verified.\n\n› \n";
    for (name, screen, after_capture, closes, status_reads) in [
        ("exited", shell, json!({"stdout": "exited\n"}), true, 3),
        (
            "still running",
            shell,
            json!({"stdout": "running\n"}),
            false,
            2,
        ),
        (
            "status unreadable",
            shell,
            json!({"exit": 1, "stderr": "status-read-failed item=verify-KEN-1-box-2\n"}),
            false,
            2,
        ),
        (
            "live composer",
            composer,
            json!({"stdout": "running\n"}),
            false,
            1,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let world = HostedLaunch::new(&server, dir.path(), json!({}));
        let opened = tmux(
            &server.socket,
            &[
                "new-window",
                "-d",
                "-P",
                "-F",
                "#{pane_id}",
                "-t",
                "fleet:",
                "-n",
                item,
            ],
        );
        assert!(opened.status.success(), "{}", stderr(&opened));
        let pane = String::from_utf8(opened.stdout).unwrap().trim().to_owned();
        let launch = json!({
            "pane": pane,
            "server": server.pid,
            "server_start": server.start,
            "pid": null,
            "start": null,
        });
        let mut record = lane(item, "running", &world.runner, launch);
        record["harness"] = json!("codex");
        record["host"] = json!(world.provider());
        record["kind"] = json!("ssh");
        record["read_only"] = json!(true);
        record["viewer"] = json!(true);
        record["mail_root"] = json!(world.host());
        record["mail_root_confirmed"] = json!(true);
        let mut fleet = world.runner.fleet();
        fleet["lanes"] = json!([record]);
        world.runner.write_fleet(&fleet);

        let status = format!("status --item {item} --harness codex");
        let capture = format!("capture --item {item}");
        let close = format!("close --item {item}");
        let mut answer = after_capture;
        answer["after"] = json!(&capture);
        answer["unmet"] = json!({"stdout": "running\n"});
        let mut answers = json!({
            status.as_str(): answer,
            capture.as_str(): {"stdout": screen},
            close.as_str(): {"stdout": "kept=none\n"},
            format!("touch --item {item}"): {},
        });
        for file in [
            "to-lane.jsonl",
            "to-overseer.jsonl",
            "to-overseer.jsonl.numbering",
            "to-lane.cursor",
            "to-lane.cursor.lock",
        ] {
            answers[format!(
                "cat --item {item} {}/tmp/lane-mail/{item}/{file}",
                world.host()
            )] = json!({"exit": 2});
        }
        world.plant_detached("exec true", answers);

        let answer = reply(
            &world
                .runner
                .op_fleet(&json!({"op": "close-lane", "item": item})),
        );
        let calls = world.verbs();
        let observation: Vec<_> = calls
            .iter()
            .filter(|verb| *verb == &status || *verb == &capture)
            .map(String::as_str)
            .collect();
        if closes {
            assert_eq!(answer["result"]["word"], "closed", "{name}: {answer}");
            assert_eq!(
                world.runner.fleet()["lanes"][0]["status"],
                "done",
                "{name}: {answer}"
            );
            assert!(!server.panes().contains(&pane), "{name}: {answer}");
            assert!(calls.contains(&close), "{name}: {calls:?}");
        } else {
            assert_eq!(answer["ok"], false, "{name}: {answer}");
            assert_eq!(
                world.runner.fleet()["lanes"][0]["status"],
                "running",
                "{name}: {answer}"
            );
            assert!(server.panes().contains(&pane), "{name}: {answer}");
            assert!(
                calls
                    .iter()
                    .all(|verb| verb != &close && !verb.starts_with("stop ")),
                "{name}: {calls:?}"
            );
            if screen == composer {
                assert_eq!(answer["refusal"]["key"], "lane-live", "{answer}");
                assert_eq!(refusal_field(&answer, "state").as_deref(), Some("idle"));
            }
        }
        let mut expected = vec![status.as_str(), capture.as_str()];
        expected.extend(std::iter::repeat_n(status.as_str(), status_reads - 1));
        // A successful close uses two status reads for its observation. The
        // close effect independently verifies exit before tearing it down.
        assert_eq!(observation, expected, "{name}: {calls:?}");
    }
}

#[test]
fn a_hosted_viewer_close_keeps_the_provider_status_failure() {
    let item = "verify-KEN-1-box-2";
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::new(&server, dir.path(), json!({}));
    let mut record = lane(item, "running", &world.runner, Value::Null);
    record["host"] = json!(world.provider());
    record["kind"] = json!("ssh");
    record["viewer"] = json!(true);
    record["read_only"] = json!(true);
    record["mail_root"] = json!(world.host());
    record["mail_root_confirmed"] = json!(true);
    let mut fleet = world.runner.fleet();
    fleet["lanes"] = json!([record]);
    world.runner.write_fleet(&fleet);

    let status = format!("status --item {item} --harness claude");
    world.plant_detached(
        "exec true",
        json!({
            format!("{status}#1"): {"stdout": "exited\n"},
            &status: {"exit": 12, "stderr": "provider-status-refused fix=inspect-writer\n"},
        }),
    );

    let answer = reply(
        &world
            .runner
            .op_fleet(&json!({"op": "close-lane", "item": item})),
    );
    assert_eq!(answer["result"]["word"], "failed", "{answer}");
    let fleet = world.runner.fleet();
    let observation = &fleet["intents"][0]["observation"];
    assert_eq!(observation["cause"], "harness-unreadable", "{observation}");
    assert_eq!(
        observation["harness_read"],
        format!(
            "harness-probe-failed item={item} status exit=12 provider-status-refused fix=inspect-writer"
        ),
        "{observation}"
    );
    assert_eq!(fleet["lanes"][0]["status"], "running");
    assert!(
        world
            .verbs()
            .iter()
            .all(|verb| !verb.starts_with("close ") && !verb.starts_with("stop "))
    );
}

#[test]
fn a_local_close_uses_the_ended_ground_when_the_recorded_pane_is_gone() {
    let item = "verify-KEN-1-box-2";
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let pane = server.open_window(item, dir.path(), "exec sleep 600");
    let launch = json!({"pane": pane, "server": server.pid, "server_start": server.start});
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane(item, "running", &runner, launch)]);
    runner.write_fleet(&fleet);
    let killed = tmux(&server.socket, &["kill-pane", "-t", &pane]);
    assert!(killed.status.success(), "{}", stderr(&killed));

    let observed = reply(&runner.run(&["lane", "status", "--item", item]));
    assert_eq!(observed["result"]["state"], "gone", "{observed}");
    let closed = reply(&runner.op_fleet(&json!({"op": "close-lane", "item": item})));
    assert_eq!(closed["result"]["word"], "closed", "{closed}");
    let fleet = runner.fleet();
    assert_eq!(fleet["lanes"][0]["status"], "done");
    assert_eq!(fleet["intents"][0]["close"]["ground"], "ended");
}

#[test]
fn a_local_close_uses_recorded_exit_over_a_stale_idle_row() {
    use agent_runtime::reading::Reading;

    for item in ["verify-KEN-1-box-2", "KEN-1"] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        let harness = named_sleep(dir.path(), "codex");
        let command = format!("exec {} 600", harness.display());
        let opened = tmux(
            &server.socket,
            &[
                "new-window",
                "-d",
                "-P",
                "-F",
                "#{pane_id}",
                "-t",
                "fleet:",
                &command,
            ],
        );
        assert!(opened.status.success(), "{}", stderr(&opened));
        let pane = String::from_utf8(opened.stdout).unwrap().trim().to_owned();
        let identity = await_named(&server, &pane, "codex");
        let launch = json!({
            "pane": pane,
            "server": server.pid,
            "server_start": server.start,
            "pid": identity.pid,
            "start": identity.start,
        });
        let mut record = lane(item, "running", &runner, launch);
        record["harness"] = json!("codex");
        let mut fleet = runner.fleet();
        fleet["lanes"] = json!([record]);
        runner.write_fleet(&fleet);
        let mail = runner.state_dir().join("tmp").join("lane-mail").join(item);
        std::fs::create_dir_all(&mail).unwrap();
        std::fs::write(
            mail.join(agent_runtime::rows::LANE_FILE),
            "{\"event\":\"Stop\",\"harness\":\"codex\"}\n",
        )
        .unwrap();

        let helper = named_sleep(dir.path(), "pager");
        let command = format!(
            "printf 'dev@worker:~/checkout$ '; exec {} 600",
            helper.display()
        );
        let respawned = tmux(
            &server.socket,
            &["respawn-pane", "-k", "-t", &pane, &command],
        );
        assert!(respawned.status.success(), "{}", stderr(&respawned));
        await_named(&server, &pane, "pager");
        // The replacement can start before the old pane process exits.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match agent_runtime::process::still_runs(&identity) {
                Reading::Gone => break,
                Reading::Live(_) => assert!(
                    Instant::now() < deadline,
                    "{item}: the prior Codex process did not exit"
                ),
                Reading::Unreadable { cause } => {
                    panic!("{item}: cannot observe the prior Codex process: {cause}")
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        let observed = reply(&runner.run(&["lane", "status", "--item", item]));
        assert_eq!(observed["result"]["state"], "exited", "{observed}");
        let closed = reply(&runner.op_fleet(&json!({"op": "close-lane", "item": item})));
        assert_eq!(closed["result"]["word"], "closed", "{closed}");
        assert_eq!(runner.fleet()["lanes"][0]["status"], "done", "{closed}");
        assert!(!server.panes().contains(&pane));
    }
}

#[test]
fn closing_a_done_reading_lane_retries_its_still_listed_sandbox() {
    let item = "verify-KEN-1-box-2";
    for (case, read_only, owned, first_refused, status_unread) in [
        ("read-only lane without admission", true, true, false, false),
        ("post-stop status unread", true, true, false, true),
        (
            "verified legacy writing lane with a held close",
            false,
            true,
            true,
            false,
        ),
        ("foreign provider disk", false, false, false, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let world = HostedLaunch::new(&server, dir.path(), json!({}));
        let mut record = lane(item, "done", &world.runner, Value::Null);
        record["host"] = json!(world.provider());
        record["kind"] = json!("ssh");
        record["repo"] = json!("o/r");
        record["read_only"] = json!(read_only);
        record["mail_root"] = json!(world.host());
        record["mail_root_confirmed"] = json!(true);
        record["kept_mail"] = json!({"cause": "directory-unreadable"});
        let mut fleet = world.runner.fleet();
        fleet["lanes"] = json!([record]);
        world.runner.write_fleet(&fleet);
        let original = world.runner.fleet()["lanes"][0].clone();

        let flags = if read_only { "" } else { " --preserve-branch" };
        let close = format!("close --item {item}{flags}");
        let present = format!("o/r/{item}\trunning\t-\tsandbox-a\n");
        let mut answers = json!({
            "list": {"after": close, "unmet": {"stdout": present}, "stdout": ""},
            close.as_str(): {"stdout": "preserved=absent\nkept=none\n"},
        });
        git_checkout(&world.host_path);
        world.hosted_mail(&["notice", "--item", item]);
        let outbox = world
            .host_path
            .join(format!("tmp/lane-mail/{item}/to-overseer.jsonl"));
        let cat = format!(
            "cat --item {item} {}/tmp/lane-mail/{item}/to-overseer.jsonl",
            world.host()
        );
        let stop = format!("stop --item {item} --harness claude");
        let status = format!("status --item {item} --harness claude");
        answers[&stop] = json!({"stdout": format!("stopped item={item} processes=1\n")});
        answers[&status] =
            json!({"after": stop, "unmet": {"stdout": "running\n"}, "stdout": "exited\n"});
        if status_unread {
            answers[&status]["stdout"] = json!("");
            answers[&status]["exit"] = json!(12);
            answers[&status]["stderr"] = json!("provider-status-refused fix=inspect-writer\n");
        }
        answers[&cat] = json!({
            "after": stop,
            "unmet": {"exit": 1, "stderr": "mail-writer-still-running\n"},
            "stdout": std::fs::read_to_string(&outbox).unwrap(),
        });
        for file in [
            "to-lane.jsonl",
            "to-overseer.jsonl.numbering",
            "to-lane.cursor",
            "to-lane.cursor.lock",
        ] {
            answers[format!(
                "cat --item {item} {}/tmp/lane-mail/{item}/{file}",
                world.host()
            )] = json!({"exit": 2});
        }
        answers[format!("touch --item {item}")] = json!({"stdout": ""});
        if !read_only {
            let caps = DETACHED_CAPABILITIES.trim_end();
            answers["capabilities"] =
                json!({"stdout": format!("{caps}\tadmission=verb\tpreserve-branch=verb\n")});
            answers[format!("ownership --item {item}")] = if owned {
                json!({"stdout": format!(
                    "ownership item={item} repo=o/r proof=sandbox-a.5 handed=yes started=unknown\n"
                )})
            } else {
                json!({"exit": 75, "stderr": format!("ownership-foreign item={item} fix=inspect-owner\n")})
            };
        }
        if first_refused {
            answers["list"] = json!({"stdout": present});
            answers[format!("{close}#1")] = json!({
                "exit": 3,
                "stderr": "close-refused path=/w/verify-KEN-1-box-2\n",
            });
        }
        world.plant_detached("exec true", answers.clone());
        let provider = world.provider();
        let listed = || {
            let out = world.runner.run(&["host", "--host", &provider, "list"]);
            assert!(out.status.success(), "{}", stderr(&out));
            orch_runtime::watch::hosted::listed_in(&String::from_utf8_lossy(&out.stdout), item)
        };
        let ask = || {
            reply(
                &world
                    .runner
                    .op_fleet(&json!({"op": "close-lane", "item": item})),
            )
        };
        assert_eq!(listed().as_deref(), Some("running"));

        let before = world.verbs().len();
        let gated = reply(
            &world
                .runner
                .op_fleet(&json!({"op": "close-lane", "item": item, "mode": "if-terminal"})),
        );
        assert_eq!(gated["refusal"]["key"], "item-open", "{gated}");
        assert_eq!(world.verbs().len(), before, "{case}");
        let mut answer = ask();
        if status_unread {
            let calls = world.verbs();
            let stop_at = calls.iter().position(|verb| verb == &stop).unwrap();
            assert!(!calls.contains(&cat), "{calls:?}");
            assert!(!calls.contains(&close), "{calls:?}");
            assert!(calls[stop_at + 1..].contains(&status), "{calls:?}");
            assert_eq!(answer["result"]["word"], "unconfirmed", "{answer}");
            let observation = &answer["result"]["observation"];
            assert_eq!(observation["host_stop"], "pane-read-failed", "{answer}");
            assert_eq!(
                observation["cause"],
                format!(
                    "harness-probe-failed item={item} status exit=12 provider-status-refused fix=inspect-writer"
                ),
                "{answer}"
            );
            assert_eq!(world.runner.fleet()["lanes"][0], original, "{answer}");

            // The provider dispatcher can refuse a stop at its pool bound.
            // Seed its legacy receipt to exercise list-only reconciliation.
            let mut fleet = world.runner.fleet();
            fleet["intents"][0]["observation"] = json!({
                "host_stop": "host-busy", "step": "stop",
                "host_close": "list-unread", "host_list_read": "old-list-failure",
                "cause": "old-list-failure",
            });
            world.runner.write_fleet(&fleet);
            for list_error in [Some("list-failure-a"), Some("list-failure-b"), None] {
                answers["list"] = match list_error {
                    Some(cause) => json!({"exit": 17, "stderr": cause}),
                    None => json!({"stdout": present}),
                };
                world.plant_detached("exec true", answers.clone());
                let calls_before = world.verbs().len();
                let reconciled = world.runner.reconcile_one();
                let observation = &reconciled["intent"]["observation"];
                assert_eq!(
                    reconciled["intent"]["outcome"], "unconfirmed",
                    "{reconciled}"
                );
                assert_eq!(observation["host_stop"], "host-busy", "{reconciled}");
                assert_eq!(observation["step"], "stop", "{reconciled}");
                assert_eq!(&world.verbs()[calls_before..], &["list"], "{reconciled}");
                if let Some(cause) = list_error {
                    let failure = format!("list exit=17 {cause}");
                    assert_eq!(observation["host_list_read"], failure, "{reconciled}");
                    assert_eq!(observation["host_close"], "list-unread", "{reconciled}");
                    assert_eq!(observation["cause"], failure, "{reconciled}");
                } else {
                    assert_eq!(observation["close_out"], "owed", "{reconciled}");
                    for key in ["host_list_read", "host_close", "cause"] {
                        assert!(observation[key].is_null(), "{key}: {reconciled}");
                    }
                }
            }
            for cause in [
                "harness-unrecorded",
                "host-status-unsupported",
                "host-stop-unsupported",
            ] {
                let mut fleet = world.runner.fleet();
                fleet["intents"][0]["observation"] = json!({"cause": cause});
                world.runner.write_fleet(&fleet);
                let calls = world.verbs().len();
                let reconciled = world.runner.reconcile_one();
                let observation = &reconciled["intent"]["observation"];
                assert_eq!(
                    reconciled["intent"]["outcome"], "unconfirmed",
                    "{reconciled}"
                );
                assert_eq!(observation["cause"], cause, "{reconciled}");
                assert_eq!(
                    observation["close_failures"]["stop"]["cause"], cause,
                    "{reconciled}"
                );
                assert_eq!(&world.verbs()[calls..], &["list"], "{reconciled}");
            }
            continue;
        }
        if owned {
            let calls = world.verbs();
            let writer_end = calls.iter().position(|verb| verb == &stop).unwrap();
            let drain = calls.iter().position(|verb| verb == &cat).unwrap();
            let teardown = calls.iter().position(|verb| verb == &close).unwrap();
            assert!(writer_end < drain && drain < teardown, "{case}: {calls:?}");
            assert_eq!(
                calls[before..]
                    .iter()
                    .filter(|verb| verb.as_str() == "list")
                    .count(),
                1,
                "{case}: {calls:?}"
            );
            assert_eq!(
                calls[before..]
                    .iter()
                    .filter(|verb| verb.as_str() == "capabilities")
                    .count(),
                1,
                "{case}: {calls:?}"
            );
        }
        if first_refused {
            assert_eq!(answer["result"]["word"], "unconfirmed", "{case}: {answer}");
            assert_eq!(
                answer["result"]["observation"]["host_close"], "refused",
                "{case}: {answer}"
            );
            let intent = world.runner.fleet()["intents"][0]["id"].clone();
            assert_eq!(listed().as_deref(), Some("running"));
            // The provider can answer a retry after fixing the refusal.
            // The sandbox remains listed through that retry's reads.
            let next = format!("{close}#2");
            answers["list"] = json!({"stdout": present});
            world.plant_detached("exec true", answers.clone());
            let before = world.verbs().len();
            answer = ask();
            assert_eq!(
                world.verbs()[before..]
                    .iter()
                    .filter(|verb| verb.as_str() == "list")
                    .count(),
                1,
                "{case}"
            );
            assert_eq!(world.runner.fleet()["intents"][0]["id"], intent);
            assert_eq!(world.runner.fleet()["intents"].as_array().unwrap().len(), 1);
            assert_eq!(
                world.verbs().iter().filter(|verb| *verb == &close).count(),
                2,
                "{next}"
            );
            answers["list"] = json!({"stdout": ""});
            world.plant_detached("exec true", answers);
        }
        assert_eq!(
            world.runner.fleet()["lanes"][0],
            original,
            "{case}: {answer}"
        );
        if owned {
            assert_eq!(answer["result"]["word"], "closed", "{case}: {answer}");
            assert_eq!(
                listed(),
                None,
                "{case}: {answer}, provider calls: {:?}",
                world.verbs()
            );
            assert_eq!(
                answer["result"]["observation"]["mail"]["count"], 1,
                "{case}: {answer}"
            );
            let intents = world.runner.fleet()["intents"].clone();
            let before = world.verbs().len();
            assert_eq!(ask()["result"]["word"], "closed", "{case}");
            assert_eq!(world.verbs().len(), before, "{case}");
            assert_eq!(world.runner.fleet()["intents"], intents, "{case}");
        } else {
            assert_eq!(answer["result"]["word"], "failed", "{case}: {answer}");
            assert_eq!(world.runner.fleet()["intents"][0]["outcome"], "failed");
            assert_eq!(
                answer["result"]["observation"]["host_close"], "ownership-unread",
                "{case}: {answer}"
            );
            assert!(
                world.verbs().iter().all(|verb| !verb.starts_with("close ")),
                "{case}"
            );
            assert_eq!(listed().as_deref(), Some("running"), "{case}");
        }
    }
}

#[test]
fn a_done_close_retains_mail_and_failures_until_its_provider_absence_is_proved() {
    let item = "verify-KEN-1-box-2";
    for restore_owed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let world = HostedLaunch::new(&server, dir.path(), json!({}));
        let mut record = lane(item, "done", &world.runner, Value::Null);
        record["host"] = json!(world.provider());
        record["kind"] = json!("ssh");
        record["repo"] = json!("o/r");
        record["read_only"] = json!(true);
        record["mail_root"] = json!(world.host());
        record["mail_root_confirmed"] = json!(true);
        let mut fleet = world.runner.fleet();
        fleet["lanes"] = json!([record]);
        world.runner.write_fleet(&fleet);

        git_checkout(&world.host_path);
        world.hosted_mail(&["ask", "--item", item]);
        let outbox = format!("tmp/lane-mail/{item}/to-overseer.jsonl");
        let envelope = std::fs::read_to_string(world.host_path.join(&outbox)).unwrap();
        let envelope: Value = serde_json::from_str(&envelope).unwrap();
        let close = format!("close --item {item}");
        let start = format!("start --item {item}");
        let stop_sandbox = format!("stop-sandbox --item {item}");
        let running = format!("o/r/{item}\trunning\t-\tsandbox-a\n");
        let stopped = format!("o/r/{item}\tstopped\t-\tsandbox-a\n");
        let mut answers = json!({
            "list": if restore_owed {
                json!({"after": start, "unmet": {"stdout": stopped}, "stdout": running})
            } else {
                json!({"after": close, "unmet": {"stdout": running}, "stdout": ""})
            },
            close.as_str(): if restore_owed {
                json!({"exit": 3, "stderr": "close-refused path=/w/kept\n"})
            } else {
                json!({"signal": "TERM"})
            },
            format!("status --item {item} --harness claude"): {"stdout": "exited\n"},
        });
        if restore_owed {
            answers["capabilities"] = json!({
                "stdout": DETACHED_CAPABILITIES.replace("park=none", "park=verb"),
            });
            answers[&start] = json!({"stdout": format!("sandbox-started item={item}\n")});
            answers[&stop_sandbox] = json!({"exit": 1, "stderr": "sandbox-stop-refused\n"});
        }
        let mailbox_answer = |answer: Value| {
            if restore_owed {
                let mut answer = answer;
                answer["after"] = json!(start);
                answer["unmet"] = json!({"exit": 2, "stderr": "compute-stopped\n"});
                answer
            } else {
                answer
            }
        };
        answers[format!("touch --item {item}")] = mailbox_answer(json!({}));
        for file in [
            "to-lane.jsonl",
            "to-overseer.jsonl.numbering",
            "to-lane.cursor",
            "to-lane.cursor.lock",
        ] {
            answers[format!(
                "cat --item {item} {}/tmp/lane-mail/{item}/{file}",
                world.host()
            )] = mailbox_answer(json!({"exit": 2}));
        }
        answers[format!("cat --item {item} {}/{outbox}", world.host())] =
            mailbox_answer(json!({"stdout": format!("{envelope}\n")}));
        world.plant_detached("exec true", answers.clone());

        let ask = || {
            reply(
                &world
                    .runner
                    .op_fleet(&json!({"op": "close-lane", "item": item})),
            )
        };
        let first = ask();
        assert_eq!(first["result"]["word"], "unconfirmed", "{first}");
        let prior = &first["result"]["observation"];
        let mail = &prior["mail"];
        assert_eq!(mail["count"], 1, "{first}");
        assert_eq!(mail["first"], envelope["id"], "{first}");
        assert_eq!(mail["envelopes"][0]["id"], envelope["id"], "{first}");
        assert_eq!(mail["envelopes"][0]["kind"], "ask", "{first}");
        assert_eq!(
            prior["host_close"],
            if restore_owed {
                "refused"
            } else {
                "unanswered"
            },
            "{first}"
        );

        if restore_owed {
            let calls = world.verbs().len();
            let reconciled = world.runner.reconcile_one();
            let found = &reconciled["intent"]["observation"];
            assert_eq!(found["mail"], *mail, "{reconciled}");
            assert_eq!(found["cause"], prior["cause"], "{reconciled}");
            assert_eq!(
                found["mail_power_restore"], prior["mail_power_restore"],
                "{reconciled}"
            );
            assert_eq!(&world.verbs()[calls..], &["list"], "{reconciled}");

            let calls = world.verbs().len();
            let retry = ask();
            let found = &retry["result"]["observation"];
            assert_eq!(found["cause"], prior["cause"], "{retry}");
            assert_eq!(found["mail"], *mail, "{retry}");
            assert_eq!(
                world.verbs()[calls..]
                    .iter()
                    .filter(|verb| *verb == &stop_sandbox)
                    .count(),
                1
            );
            assert_eq!(
                world.verbs()[calls..]
                    .iter()
                    .filter(|verb| verb.as_str() == "list")
                    .count(),
                1
            );
        } else {
            let read = format!("cat --item {item} {}/{outbox}", world.host());
            answers["list"] = json!({"stdout": running});
            answers[&read] = json!({"exit": 1, "stderr": "outbox-read-refused fix=inspect-mail\n"});
            world.plant_detached("exec true", answers.clone());
            let calls = world.verbs().len();
            let retry = ask();
            let found = &retry["result"]["observation"];
            assert_eq!(retry["result"]["word"], "unconfirmed", "{retry}");
            assert_eq!(found["mail"], *mail, "{retry}");
            assert_eq!(found["mail_read"], "unread", "{retry}");
            let provider = &found["close_failures"]["provider-close"];
            assert_eq!(provider["host_close"], prior["host_close"], "{retry}");
            assert_eq!(provider["cause"], prior["cause"], "{retry}");
            // The watch decodes flat host_close=unanswered with flat cause.
            // This reply's primary cause is the new mailbox failure.
            assert!(found["host_close"].is_null(), "{retry}");
            assert!(
                found["cause"].as_str().is_some_and(|cause| {
                    cause.starts_with("mail-read-failed ")
                        && cause.contains("drain: status=2 mail-read-failed=")
                }),
                "{retry}"
            );
            let verbs = world.verbs();
            assert!(verbs[calls..].contains(&read), "{verbs:?}");
            assert!(!verbs[calls..].contains(&close), "{verbs:?}");
        }

        answers["list"] = json!({"exit": 1, "stderr": "listing-unreadable\n"});
        world.plant_detached("exec true", answers.clone());
        let unlisted = world.runner.reconcile_one();
        let found = &unlisted["intent"]["observation"];
        assert_eq!(unlisted["intent"]["outcome"], "unconfirmed", "{unlisted}");
        assert_eq!(found["mail"], *mail, "{unlisted}");
        assert!(
            found["host_list_read"]
                .as_str()
                .unwrap()
                .contains("listing-unreadable"),
            "{unlisted}"
        );
        if restore_owed {
            assert_eq!(found["cause"], prior["cause"], "{unlisted}");
            assert_eq!(
                found["mail_power_restore"], prior["mail_power_restore"],
                "{unlisted}"
            );

            // The shipped flat reply could preserve the old provider
            // marker and path after a mailbox failure changed its cause.
            let mail_failure =
                "mail-read-failed drain: status=2 mail-read-failed=verify-KEN-1-box-2";
            answers["list"] = json!({"stdout": running});
            world.plant_detached("exec true", answers.clone());
            for (marker, path) in [("refused", &prior["path"]), ("unanswered", &Value::Null)] {
                let mut fleet = world.runner.fleet();
                fleet["intents"][0]["observation"] = json!({
                    "host_close": marker,
                    "path": path,
                    "mail": mail,
                    "mail_read": "unread",
                    "cause": mail_failure,
                    "mail_power_restore": prior["mail_power_restore"],
                });
                world.runner.write_fleet(&fleet);
                for report in [
                    world.runner.reconcile_one()["intent"]["observation"].clone(),
                    ask()["result"]["observation"].clone(),
                ] {
                    assert_eq!(report["mail"], *mail, "{report}");
                    assert_eq!(report["mail_read"], "unread", "{report}");
                    assert_eq!(report["cause"], mail_failure, "{report}");
                    assert!(report["host_close"].is_null(), "{report}");
                    let provider = &report["close_failures"]["provider-close"];
                    assert_eq!(provider["host_close"], marker, "{report}");
                    assert_eq!(provider["path"], *path, "{report}");
                    assert!(provider["cause"].is_null(), "{report}");
                }
            }
        } else {
            assert_eq!(found["mail_read"], "unread", "{unlisted}");
            assert_eq!(
                found["close_failures"]["provider-close"]["host_close"], prior["host_close"],
                "{unlisted}"
            );
            assert!(found["host_close"].is_null(), "{unlisted}");

            answers["list"] = json!({"stdout": running});
            answers[format!("cat --item {item} {}/{outbox}", world.host())] =
                json!({"stdout": format!("{envelope}\n")});
            answers[&close] = json!({"exit": 3, "stderr": "close-refused path=/w/new-hold\n"});
            world.plant_detached("exec true", answers.clone());
            let retry = ask();
            let repaired = &retry["result"]["observation"];
            assert_eq!(retry["result"]["word"], "unconfirmed", "{retry}");
            assert_eq!(repaired["host_close"], "refused", "{retry}");
            assert_eq!(repaired["path"], "/w/new-hold", "{retry}");
            assert_eq!(repaired["mail"], *mail, "{retry}");
            for key in ["mail_read", "host_list_read"] {
                assert!(repaired[key].is_null(), "{key}: {retry}");
            }
        }

        answers["list"] = json!({"stdout": ""});
        world.plant_detached("exec true", answers);
        let settled = world.runner.reconcile_one();
        assert_eq!(settled["intent"]["outcome"], "confirmed", "{settled}");
        assert_eq!(settled["intent"]["observation"]["mail"], *mail, "{settled}");
        assert!(
            settled["intent"]["observation"]["mail_power_restore"].is_null(),
            "{settled}"
        );
        let calls = world.verbs().len();
        let replay = ask();
        assert_eq!(replay["result"]["word"], "closed", "{replay}");
        assert_eq!(replay["result"]["observation"]["mail"], *mail, "{replay}");
        assert_eq!(world.verbs().len(), calls, "{replay}");
    }
}

#[test]
fn an_unread_preservation_prerequisite_keeps_the_provider_close_receipt() {
    let item = "KEN-P";
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::new(&server, dir.path(), json!({}));
    let mut record = lane(item, "stopped", &world.runner, Value::Null);
    record["host"] = json!(world.provider());
    record["kind"] = json!("ssh");
    record["repo"] = json!("o/r");
    record["mail_root"] = json!(world.host());
    record["mail_root_confirmed"] = json!(true);
    let mut fleet = world.runner.fleet();
    fleet["lanes"] = json!([record]);
    world.runner.write_fleet(&fleet);
    let close = format!("close --item {item} --preserve-branch");
    let present = json!({"stdout": format!("o/r/{item}\trunning\t-\tsandbox-a\n")});
    let mut answers = json!({
        "capabilities": {"stdout": format!("{}\tpreserve-branch=verb\n", DETACHED_CAPABILITIES.trim_end())},
        close.as_str(): {"exit": 3, "stderr": "close-refused path=/w/prior-close\n"},
        format!("touch --item {item}"): {},
    });
    for file in [
        "to-lane.jsonl",
        "to-overseer.jsonl",
        "to-lane.cursor",
        "to-lane.cursor.lock",
    ] {
        answers[format!(
            "cat --item {item} {}/tmp/lane-mail/{item}/{file}",
            world.host()
        )] = json!({"exit": 2});
    }
    world.plant_detached("exec true", answers.clone());
    let request = json!({"op": "close-owned-resources", "item": item});
    let run = || effect_report(&world.runner.op_fleet(&request));
    let first = run();
    let provider = &first["intent"]["observation"]["close_failures"]["provider-close"];
    assert_eq!(provider["host_close"], "refused", "{first}");
    assert_eq!(provider["path"], "/w/prior-close", "{first}");
    assert_eq!(
        world.verbs().iter().filter(|verb| *verb == &close).count(),
        1
    );

    for (caps, listed, cause_key) in [
        (
            json!({"stdout": DETACHED_CAPABILITIES}),
            present,
            "host-preserve-branch-unsupported ",
        ),
        (
            json!({"stdout": DETACHED_CAPABILITIES}),
            json!({"exit": 1, "stderr": "list unavailable"}),
            "host-preserve-branch-unread ",
        ),
        (
            json!({"exit": 1, "stderr": "capabilities unavailable"}),
            Value::Null,
            "host-capabilities-unread ",
        ),
    ] {
        answers["capabilities"] = caps;
        answers["list"] = listed;
        world.plant_detached("exec true", answers.clone());
        let from = world.verbs().len();
        let retry = run();
        let observation = &retry["intent"]["observation"];
        assert_eq!(retry["intent"]["outcome"], "unconfirmed", "{retry}");
        assert_eq!(observation["host_close"], "failed", "{retry}");
        assert!(
            observation["cause"]
                .as_str()
                .is_some_and(|cause| cause.starts_with(cause_key)),
            "{retry}"
        );
        assert_eq!(
            observation["close_failures"]["preserve"]["cause"], observation["cause"],
            "{retry}"
        );
        assert_eq!(
            observation["close_failures"]["provider-close"], *provider,
            "{retry}"
        );
        assert!(
            world.verbs()[from..]
                .iter()
                .all(|verb| !verb.starts_with("close ")),
            "{retry}"
        );
    }
}

#[test]
fn a_close_with_no_mail_root_requires_provider_absence() {
    let item = "KEN-H";
    for (state, expect_done) in [("absent", true), ("stopped", false), ("unread", false)] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let world = HostedLaunch::new(&server, dir.path(), json!({}));
        let mut record = lane(item, "running", &world.runner, Value::Null);
        record["host"] = json!(world.provider());
        record["kind"] = json!("ssh");
        record["repo"] = json!("o/r");
        record["read_only"] = json!(true);
        record["mail_root"] = Value::Null;
        let mut fleet = world.runner.fleet();
        fleet["lanes"] = json!([record]);
        world.runner.write_fleet(&fleet);
        world.plant_detached(
            "exec true",
            json!({
                "capabilities": {"stdout": DETACHED_CAPABILITIES.replace("park=none", "park=verb")},
                "list": match state {
                    "absent" => json!({"stdout": ""}),
                    "stopped" => json!({"stdout": format!("o/r/{item}\tstopped\t-\tsandbox-a\n")}),
                    _ => json!({"exit": 1, "stderr": "listing-unreadable\n"}),
                },
            }),
        );
        let closed = effect_report(
            &world
                .runner
                .op_fleet(&json!({"op": "close-owned-resources", "item": item})),
        );
        let observation = &closed["intent"]["observation"];
        if expect_done {
            assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
            assert_eq!(
                observation["host_close"],
                format!("closed=absent item={item}"),
                "{closed}"
            );
            assert_eq!(
                world.runner.fleet()["lanes"][0]["status"],
                "done",
                "{closed}"
            );
        } else {
            assert_eq!(closed["intent"]["outcome"], "unconfirmed", "{closed}");
            assert_eq!(observation["mail"], "unread", "{closed}");
            assert!(
                observation["cause"]
                    .as_str()
                    .unwrap()
                    .contains("mail-root-unrecorded"),
                "{closed}"
            );
        }
        assert!(
            world
                .verbs()
                .iter()
                .all(|verb| !verb.starts_with("start ") && !verb.starts_with("close "))
        );
    }
}

#[test]
fn a_hosted_failed_launch_closes_only_with_provider_proof() {
    for failure in HostedCloseFailure::CASES {
        for evidence in ["owned", "foreign", "admitted"] {
            let dir = tempfile::tempdir().unwrap();
            let server = failure.server(dir.path());
            let world = HostedLaunch::new(
                &server,
                dir.path(),
                json!({"runtime": "/cache/bin/orch-runtime-k"}),
            );
            world.pending_pull_open();
            failure.launch(&world, &server, true);
            assert!(!world.verbs().iter().any(|verb| verb.starts_with("admit ")));
            let path = world.scripts.join("lane-host.json");
            let mut answers: Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let after_handover = matches!(
                failure,
                HostedCloseFailure::FreshRelaunch | HostedCloseFailure::WindowHook
            );
            let no_start = if after_handover {
                "handed=yes started=no"
            } else {
                "handed=no started=no since=2026-12-01T11:00:00Z"
            };
            answers["ownership --item KEN-2134"] = match evidence {
                "owned" => json!({"stdout": format!(
                    "ownership item=KEN-2134 repo=o/r proof=sandbox-a.4 {no_start}\n"
                )}),
                "foreign" => json!({"exit": 75, "stderr": "ownership-foreign item=KEN-2134\n"}),
                "admitted" => {
                    json!({"stdout": "ownership item=KEN-2134 repo=o/r proof=sandbox-a.5 handed=yes started=yes since=2026-12-01T11:00:00Z\n"})
                }
                _ => unreachable!(),
            };
            let guard = "close --item KEN-2134 --if-unstarted sandbox-a.4 --preserve-branch";
            answers[guard] = json!({"stdout": "preserved=absent\nkept=none\n"});
            std::fs::write(&path, answers.to_string()).unwrap();
            let before_close = world.verbs().len();
            let close = reply(
                &world
                    .runner
                    .op_fleet(&json!({"op": "close-lane", "item": "KEN-2134"})),
            );
            let verbs = world.verbs();
            let calls = &verbs[before_close..];
            let label = format!("{failure:?} {evidence}");
            if evidence == "owned" {
                assert_eq!(close["result"]["word"], "closed", "{label}: {close}");
                assert_eq!(
                    world.runner.fleet()["lanes"][0]["status"],
                    "done",
                    "{label}"
                );
                assert_eq!(
                    calls.last().map(String::as_str),
                    Some(guard),
                    "{label}: {calls:?}"
                );
                assert!(
                    close["result"]["observation"]["mail"].is_null(),
                    "{label}: {close}"
                );
            } else {
                let cause = if failure == HostedCloseFailure::CreateUnknown {
                    assert_eq!(close["result"]["word"], "unconfirmed", "{label}: {close}");
                    assert_eq!(
                        close["result"]["observation"]["mail"], "unread",
                        "{label}: {close}"
                    );
                    close["result"]["observation"]["cause"]
                        .as_str()
                        .unwrap()
                        .to_owned()
                } else {
                    assert_eq!(
                        close["refusal"]["key"], "mail-read-failed",
                        "{label}: {close}"
                    );
                    refusal_field(&close, "cause").unwrap()
                };
                assert!(
                    cause.split_whitespace().any(|word| word == "root-pending"),
                    "{label}: {close}"
                );
                assert_ne!(
                    world.runner.fleet()["lanes"][0]["status"],
                    "done",
                    "{label}"
                );
                assert!(
                    !calls.iter().any(|verb| verb.starts_with("close ")),
                    "{label}: {calls:?}"
                );
            }
            assert!(
                calls.iter().any(|verb| verb == "ownership --item KEN-2134"),
                "{label}: {calls:?}"
            );
            assert!(
                !calls
                    .iter()
                    .any(|verb| verb.starts_with("cat ") || verb.starts_with("touch ")),
                "{label}: {calls:?}"
            );
        }
    }
}

#[test]
fn a_parked_relaunch_cannot_use_the_old_mail_read_to_close_a_replacement() {
    let start_absent = json!({
        "exit": 1, "stderr": "lane-host-fixture: item-unknown item=KEN-2134\n"
    });
    for (case, start, create_exit, held_step) in [
        ("refused replacement", start_absent.clone(), Some(1), None),
        (
            "unanswered replacement",
            start_absent,
            Some(255),
            Some("host-create-unknown"),
        ),
        (
            "unanswered start",
            json!({"exit": 255}),
            None,
            Some("host-start-unknown"),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let world = HostedLaunch::new(&server, dir.path(), json!({}));
        world.pending_pull_open();
        seed_parked_hosted_lane(&world);
        let path = world.scripts.join("lane-host.json");
        let mut answers: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let caps = answers["capabilities"]["stdout"]
            .as_str()
            .unwrap()
            .trim_end();
        let caps = caps.replace("park=none", "park=verb");
        answers["capabilities"]["stdout"] =
            json!(format!("{caps}\tadmission=verb\tpreserve-branch=verb\n"));
        answers["start --item KEN-2134"] = start;
        let account = world.runner.state_dir().display();
        let fresh = format!(
            "create --item KEN-2134 --repo o/r --harness claude --account {account} --admission"
        );
        if let Some(exit) = create_exit {
            answers[fresh.as_str()] = json!({"exit": exit});
            answers["list"] = json!({
                "after": &fresh,
                "unmet": {"stdout": "o/r/KEN-2134\tstopped\t-\told-sandbox\n"},
                "stdout": "o/r/KEN-2134\trunning\t-\treplacement\n"
            });
        } else {
            answers["list"] = json!({"stdout": "o/r/KEN-2134\tstopped\t-\told-sandbox\n"});
        }
        answers["ownership --item KEN-2134"] = json!({
            "exit": 75,
            "stderr": "ownership-foreign item=KEN-2134 fix=inspect-owner\n",
        });
        let ordinary = "close --item KEN-2134 --preserve-branch";
        let guarded = "close --item KEN-2134 --if-unstarted replacement.1 --preserve-branch";
        answers[ordinary] = json!({"stdout": "preserved=absent\nkept=none\n"});
        answers[guarded] = answers[ordinary].clone();
        std::fs::write(&path, answers.to_string()).unwrap();
        let launch = effect_report(&world.runner.op_fleet(&world.request()));
        if let Some(step) = held_step {
            assert_eq!(
                launch["intent"]["outcome"], "unconfirmed",
                "{case}: {launch}"
            );
            let reconciled = world.runner.reconcile_one();
            assert_eq!(
                reconciled["intent"]["observation"]["note"], step,
                "{case}: {reconciled}"
            );
        } else {
            assert_eq!(launch["intent"]["outcome"], "failed", "{case}: {launch}");
        }
        let launch_calls = world.verbs();
        assert_eq!(
            launch_calls.contains(&fresh),
            create_exit.is_some(),
            "{case}: {launch_calls:?}"
        );
        let before_close = launch_calls.len();
        let request = json!({"op": "close-lane", "item": "KEN-2134"});
        let closed = reply(&world.runner.op_fleet(&request));
        let verbs = world.verbs();
        let after_close = &verbs[before_close..];
        assert_ne!(
            world.runner.fleet()["lanes"][0]["status"],
            "done",
            "{case}: {closed}"
        );
        assert!(
            after_close.iter().any(|v| v == "ownership --item KEN-2134"),
            "{case}: {after_close:?}"
        );
        assert!(
            !after_close.iter().any(|v| v.starts_with("close ")),
            "{case}: {after_close:?}"
        );
        let cause = if held_step.is_some() {
            assert_eq!(closed["result"]["word"], "unconfirmed", "{case}: {closed}");
            closed["result"]["observation"]["cause"]
                .as_str()
                .unwrap()
                .strip_prefix("mail-read-failed ")
                .unwrap()
                .to_owned()
        } else {
            assert_eq!(
                closed["refusal"]["key"], "mail-read-failed",
                "{case}: {closed}"
            );
            refusal_field(&closed, "cause").unwrap()
        };
        assert_eq!(
            cause,
            "root-pending ownership exit=75 ownership-foreign item=KEN-2134 fix=inspect-owner",
            "{case}"
        );
        if create_exit.is_none() {
            continue;
        }
        answers["ownership --item KEN-2134"] = json!({
            "stdout": "ownership item=KEN-2134 repo=o/r proof=replacement.1 handed=no started=no since=2026-12-01T11:00:00Z\n"
        });
        std::fs::write(&path, answers.to_string()).unwrap();
        let before_retry = verbs.len();
        let settled = reply(&world.runner.op_fleet(&request));
        assert_eq!(settled["result"]["word"], "closed", "{case}: {settled}");
        assert_eq!(world.runner.fleet()["lanes"][0]["status"], "done", "{case}");
        let verbs = world.verbs();
        let teardown: Vec<_> = verbs[before_retry..]
            .iter()
            .filter(|v| v.starts_with("close "))
            .map(String::as_str)
            .collect();
        assert_eq!(teardown, [guarded], "{case}: {verbs:?}");
    }
}

#[test]
fn a_parked_detached_relaunch_keeps_ownership_evidence_after_dispatch() {
    for start_refused in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let world = HostedLaunch::new(
            &server,
            dir.path(),
            json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"}),
        );
        world.pending_pull_open();
        seed_parked_hosted_lane(&world);
        let mut fleet = world.runner.fleet();
        fleet["lanes"][0]["viewer"] = json!(true);
        world.runner.write_fleet(&fleet);
        let caps = DETACHED_CAPABILITIES
            .trim_end()
            .replace("park=none", "park=verb");
        let start = if start_refused {
            json!({"exit": 1, "stderr": "start-refused item=KEN-2134\n"})
        } else {
            json!({"stdout": "sandbox-started item=KEN-2134\n"})
        };
        let first_status = if start_refused {
            "exited\n"
        } else {
            "running\n"
        };
        let account = world.runner.state_dir().display();
        let create = format!(
            "create --item KEN-2134 --repo o/r --harness claude --account {account} --relaunch --admission"
        );
        let admit = "admit --item KEN-2134 --proof sandbox-a.4";
        let ordinary = "close --item KEN-2134 --preserve-branch";
        world.plant_detached("exec true", json!({
            "capabilities": {"stdout": format!("{caps}\tadmission=verb\tpreserve-branch=verb\n")},
            "start --item KEN-2134": start,
            &create: {"stdout": format!(
                "ssh-target=lane.example\tpath={}\tremote-prefix=exec true\tproof=sandbox-a.4\n",
                world.host()
            )},
            admit: {"stdout": "admit item=KEN-2134 proof=sandbox-a.5\n"},
            "status --item KEN-2134 --harness claude#1": {"stdout": first_status},
            "status --item KEN-2134 --harness claude": {"stdout": "exited\n"},
            "capture --item KEN-2134": {"exit": 1},
            "stop --item KEN-2134 --harness claude": {"exit": 255},
            "list": {"stdout": "o/r/KEN-2134\tstopped\t-\told-sandbox\n"},
            "ownership --item KEN-2134": {
                "stdout": "ownership item=KEN-2134 repo=o/r proof=sandbox-a.5 handed=yes started=yes since=2026-12-01T11:00:00Z\n"
            },
            ordinary: {"stdout": "preserved=absent\nkept=none\n"},
        }));
        let launch = effect_report(&world.runner.op_fleet(&world.request()));
        let before_close = world.verbs();
        assert_eq!(before_close.contains(&create), !start_refused, "{launch}");
        assert_eq!(
            before_close.iter().any(|verb| verb == admit),
            !start_refused,
            "{launch}"
        );
        if start_refused {
            assert_eq!(launch["intent"]["outcome"], "failed", "{launch}");
        } else {
            assert_eq!(launch["intent"]["outcome"], "unconfirmed", "{launch}");
            let observed = &launch["intent"]["observation"];
            assert_eq!(observed["note"], "host-exec-unknown", "{launch}");
            let cause = observed["cause"].as_str().unwrap();
            assert!(cause.starts_with("host-capture-failed "), "{launch}");
            assert!(cause.contains("stop-unanswered"), "{launch}");
            let ssh = std::fs::read_to_string(world.tools.join("ssh.log")).unwrap();
            assert_eq!(
                ssh.matches(" -- lane.example exec true ").count(),
                1,
                "{ssh}"
            );
            let reconciled = world.runner.reconcile_one();
            assert_eq!(
                reconciled["intent"]["phase"]["step"], "host-exec",
                "{reconciled}"
            );
            assert_eq!(
                reconciled["intent"]["outcome"], "unconfirmed",
                "{reconciled}"
            );
        }
        let close = reply(
            &world
                .runner
                .op_fleet(&json!({"op": "close-lane", "item": "KEN-2134"})),
        );
        let verbs = world.verbs();
        let after_close = &verbs[before_close.len()..];
        if start_refused {
            assert_eq!(close["result"]["word"], "closed", "{close}");
            assert!(
                !after_close
                    .iter()
                    .any(|verb| verb.starts_with("ownership ")),
                "{verbs:?}"
            );
            assert_eq!(
                after_close.last().map(String::as_str),
                Some(ordinary),
                "{verbs:?}"
            );
        } else {
            assert_eq!(close["result"]["word"], "unconfirmed", "{close}");
            assert_eq!(close["result"]["observation"]["mail"], "unread", "{close}");
            assert_eq!(
                close["result"]["observation"]["cause"],
                "mail-read-failed root-pending confirmed-launch-root-unproved",
                "{close}"
            );
            assert_eq!(world.runner.fleet()["lanes"][0]["status"], "stopped");
            assert!(
                after_close
                    .iter()
                    .any(|verb| verb == "ownership --item KEN-2134"),
                "{verbs:?}"
            );
            assert!(
                !after_close.iter().any(|verb| verb.starts_with("close ")),
                "{verbs:?}"
            );
        }
    }
}

#[test]
fn a_refused_ownership_read_preserves_the_provider_reason() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::new(&server, dir.path(), json!({}));
    HostedCloseFailure::CreateRefused.launch(&world, &server, true);
    let path = world.scripts.join("lane-host.json");
    let mut answers: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for status in [2, 75] {
        answers["ownership --item KEN-2134"] = json!({
            "exit": status,
            "stderr": "provider-notice\nprovider-refused item=KEN-2134 fix=retry-ownership\n",
        });
        std::fs::write(&path, answers.to_string()).unwrap();
        let close = reply(
            &world
                .runner
                .op_fleet(&json!({"op": "close-lane", "item": "KEN-2134"})),
        );
        assert_eq!(close["refusal"]["key"], "mail-read-failed", "{close}");
        assert_eq!(
            refusal_field(&close, "cause").unwrap(),
            format!(
                "root-pending ownership exit={status} provider-refused item=KEN-2134 fix=retry-ownership"
            ),
        );
    }
    assert_eq!(world.runner.fleet()["lanes"][0]["status"], "stopped");
    assert!(!world.verbs().iter().any(|verb| verb.starts_with("close ")));
}

#[test]
fn a_guarded_close_settles_only_the_provider_owned_instance() {
    for cause in [
        Some(
            "close-proof-changed item=KEN-2134 expected=sandbox-a.4 found=sandbox-b.1 started=no fix=lane-host-daytona ownership --item KEN-2134",
        ),
        Some("close-preserve-failed item=KEN-2134 cause=push-refused fix=retry-push"),
        None,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let failure = HostedCloseFailure::CreateRefused;
        let server = failure.server(dir.path());
        let world = HostedLaunch::new(&server, dir.path(), json!({}));
        failure.launch(&world, &server, true);
        let path = world.scripts.join("lane-host.json");
        let mut answers: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let guard = "close --item KEN-2134 --if-unstarted sandbox-a.4 --preserve-branch";
        answers["ownership --item KEN-2134"] = if let Some(cause) = cause {
            answers[guard] = json!({"exit": 75, "stderr": format!("{cause}\n")});
            json!({"stdout": "ownership item=KEN-2134 repo=o/r proof=sandbox-a.4 handed=yes started=no\n"})
        } else {
            json!({"stdout": "ownership-none item=KEN-2134\n"})
        };
        answers["close --item KEN-2134 --preserve-branch"] =
            json!({"stdout": "preserved=absent\nkept=none\n"});
        std::fs::write(&path, answers.to_string()).unwrap();
        let before_close = world.verbs().len();
        let close = reply(
            &world
                .runner
                .op_fleet(&json!({"op": "close-lane", "item": "KEN-2134"})),
        );
        let verbs = world.verbs();
        let closes: Vec<_> = verbs[before_close..]
            .iter()
            .filter(|verb| verb.starts_with("close "))
            .map(String::as_str)
            .collect();
        if let Some(cause) = cause {
            assert_eq!(close["result"]["word"], "unconfirmed", "{close}");
            assert_eq!(
                close["result"]["observation"]["host_close"], "refused",
                "{close}"
            );
            assert_eq!(
                close["result"]["observation"]["cause"]
                    .as_str()
                    .unwrap()
                    .split_whitespace()
                    .next(),
                cause.split_whitespace().next(),
                "{close}"
            );
            assert_eq!(world.runner.fleet()["lanes"][0]["status"], "stopped");
            assert_eq!(closes, [guard], "{verbs:?}");
        } else {
            assert_eq!(close["result"]["word"], "closed", "{close}");
            assert_eq!(world.runner.fleet()["lanes"][0]["status"], "done");
            assert!(closes.is_empty(), "{verbs:?}");
        }
    }
}

#[test]
fn hosted_start_admission_uses_the_handoff_proof_and_refuses_before_execution() {
    for (detached, preparing, refused) in [
        (false, false, false),
        (false, true, false),
        (false, false, true),
        (true, false, false),
        (true, false, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let world = HostedLaunch::new(
            &server,
            dir.path(),
            json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"}),
        );
        if detached {
            world.plant_detached("exec true", json!({}));
        }
        let path = world.scripts.join("lane-host.json");
        let mut answers: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let caps = answers["capabilities"]["stdout"]
            .as_str()
            .unwrap()
            .trim_end();
        answers["capabilities"]["stdout"] =
            json!(format!("{caps}\tadmission=verb\tpreserve-branch=verb\n"));
        let account = world.runner.state_dir().display();
        let create =
            format!("create --item KEN-2134 --repo o/r --harness claude --account {account}");
        let line = answers[create.as_str()]["stdout"]
            .as_str()
            .unwrap()
            .trim_end();
        answers[format!("{create} --admission")] = if preparing {
            json!({"exit": 75, "stdout": format!("{line}\tstate=preparing\n")})
        } else {
            json!({"stdout": format!("{line}\tproof=sandbox-a.4\n")})
        };
        if preparing {
            answers["wait --item KEN-2134"] = json!({"stdout": "proof=sandbox-a.4\n"});
        }
        let admit = "admit --item KEN-2134 --proof sandbox-a.4";
        answers[admit] = if refused {
            json!({"exit": 75, "stderr": "admit-proof-changed item=KEN-2134 expected=sandbox-a.4 found=sandbox-b.1 fix=lane-host-daytona ownership --item KEN-2134\n"})
        } else {
            json!({"stdout": "admit item=KEN-2134 proof=sandbox-a.5\n"})
        };
        answers["ownership --item KEN-2134"] = json!({
            "stdout": "ownership item=KEN-2134 repo=o/r proof=sandbox-b.1 handed=yes started=no\n",
        });
        std::fs::write(&path, answers.to_string()).unwrap();
        let panes = server.panes();
        let launch = effect_report(&world.runner.op_fleet(&world.request()));
        let verbs = world.verbs();
        assert_eq!(
            verbs.iter().filter(|verb| *verb == admit).count(),
            1,
            "{verbs:?}"
        );
        assert!(
            !verbs.iter().any(|verb| verb.starts_with("ownership ")),
            "{verbs:?}"
        );
        if refused {
            assert_eq!(launch["intent"]["outcome"], "failed", "{launch}");
            assert_eq!(
                launch["intent"]["observation"]["cause"], "host-admit-failed",
                "{launch}"
            );
            assert_eq!(server.panes(), panes, "{launch}");
            assert!(!world.tools.join("ssh.log").exists(), "{verbs:?}");
            assert!(
                !verbs.iter().any(|verb| verb.starts_with("stop ")),
                "{verbs:?}"
            );
        } else {
            assert_eq!(launch["intent"]["outcome"], "confirmed", "{launch}");
            if detached {
                let ssh = std::fs::read_to_string(world.tools.join("ssh.log"))
                    .expect("admitted detached launch invoked the handed-off prefix");
                assert_eq!(ssh.matches(" -- lane.example ").count(), 1, "{ssh}");
                assert!(
                    ssh.starts_with(
                        "-T -o BatchMode=yes -o ConnectTimeout=5 -- lane.example exec true "
                    ),
                    "{ssh}"
                );
            }
        }
    }
}

#[test]
fn a_hosted_launch_stops_its_held_provider_when_the_caller_is_killed() {
    use agent_runtime::effects::{Reading, SidecarRead, job};
    use agent_runtime::process;

    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::ssh(&server, dir.path());
    let refuse = world.tools.join("refuse-stop");
    let refused = world.tools.join("stop-refused");
    write_executable(
        &world.tools.join("kill"),
        format!(
            "#!/bin/sh\nif [ -f '{}' ]; then\n  rm '{}'\n  touch '{}'\n  exit 1\nfi\nkill \"$@\"\n",
            refuse.display(),
            refuse.display(),
            refused.display(),
        ),
    );
    let (mut caller, _, pid) = world.hold_create();
    let fleet = world.runner.fleet();
    let intent = fleet["intents"][0]["id"].as_str().unwrap();
    let runner = agent_runtime::record::job_record_path(world.runner.state_dir(), intent);
    let Reading::Live(provider) = process::identity(pid) else {
        panic!("the held provider must be live before killing the caller");
    };
    assert!(matches!(job::read_handle(&runner), SidecarRead::Present(_)));
    std::fs::write(&refuse, "").unwrap();
    caller.kill().unwrap();
    caller.wait().unwrap();

    // The provider is still in its 120s hold, and create has a longer host
    // bound. Observe the stop before giving reconciliation a chance to act.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if matches!(job::caller_bound_live(&runner), Reading::Gone)
            && matches!(process::still_runs(&provider), Reading::Gone)
        {
            break;
        }
        if Instant::now() >= deadline {
            let cleanup = job::stop_recorded(&runner);
            panic!("the held provider survived caller cancellation: cleanup={cleanup:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        refused.exists(),
        "the first recorded group stop must be refused"
    );
}

#[test]
fn a_hosted_launch_with_an_invalid_claim_bound_writes_no_intent() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::new(&server, dir.path(), json!({}));
    let before = world.runner.fleet();
    let out = world
        .runner
        .op_fleet_env(&world.request(), &[("AGENT_RUNTIME_JOB_CLAIM_SECS", "0")]);
    let answer = reply(&out);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(answer["refusal"]["key"], "setting-invalid");
    assert_eq!(
        world.runner.fleet(),
        before,
        "a refused claim bound changed the fleet record"
    );
    assert_eq!(
        answer["refusal"]["fields"],
        json!([["key", "AGENT_RUNTIME_JOB_CLAIM_SECS"], ["value", "0"]])
    );
    assert!(world.calls().is_empty());
}

#[test]
fn a_hosted_gateway_pi_lane_bills_the_budget_and_places_on_its_providers_account() {
    let budget_account = "vercel-ai-gateway";
    let create = "create --item KEN-2134 --repo o/r --harness pi --account 1codex";
    let allowed = "vercel-ai-gateway/google/gemini-4-neon";
    let refused = "vercel-ai-gateway/openai/gpt-6.2-sol";
    for (placement, spent, model, cause, expect_create) in [
        // At 94% one projected candidate fits below the 95% limit. Counting
        // the preparing intent as well would wall the same launch.
        (Some("1codex"), 94, allowed, None, true),
        (
            None,
            20,
            allowed,
            Some("gateway-launch-account-unavailable"),
            false,
        ),
        (
            Some(budget_account),
            20,
            allowed,
            Some("gateway-launch-account-unavailable"),
            false,
        ),
        (
            Some("1codex"),
            100,
            allowed,
            Some("gateway-budget-unavailable"),
            false,
        ),
        (Some("1codex"), 20, refused, Some("model-resolution:"), true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
        let world = HostedLaunch::new(&server, dir.path(), record);
        let worktree = world.host();
        let placement =
            placement.map_or_else(String::new, |name| format!("\tlaunch-account={name}"));
        let settings = json!({
            "compaction": {"enabled": false},
            "packages": ["./packages/@vanillagreen/pi-hooks"],
            "kendex": {"extensionManager": {"config": {"@vanillagreen/pi-agents-tmux": {
                "subagentRefusedModelSelectors": "vercel-ai-gateway/openai/*"
            }}}}
        });
        world.plant_detached("exec true", json!({
            "capabilities": {"stdout": DETACHED_CAPABILITIES.replace("accounts=none", "accounts=verb")},
            "accounts": {"stdout": format!("account={budget_account}\tharness=pi\tpool=gateway\tstatus=ok\tgateway-weekly-pct={spent}{placement}\n")},
            (create): {"stdout": format!("ssh-target=lane.example\tpath={worktree}\tremote-prefix=exec true\n")},
            "cat --item KEN-2134 .pi/agent/settings.json": {"stdout": settings.to_string()},
            "cat --item KEN-2134 .pi/agent/packages/@vanillagreen/pi-hooks/package.json": {
                "stdout": json!({"pi": {"extensions": ["./extensions/lane-mail-wake.ts"]}}).to_string()
            },
            "cat --item KEN-2134 .pi/agent/packages/@vanillagreen/pi-hooks/extensions/vocab.ts": {"stdout": "export const fields = { context_window: 0 };\n"},
            format!("cat --item KEN-2134 {worktree}/.pi/settings.json"): {"exit": 2},
            "status --item KEN-2134 --harness pi": {"stdout": "running\n"},
            "capture --item KEN-2134": {"stdout": "pi (🌳 master) Google / Gemini / medium 1M ──────────────────────────────────────────────────────────────────────────────────────────────────────────────── 100%\nπ\n"},
        }));
        let mut request = world.request();
        request["harness"] = json!("pi");
        request["account"] = json!(budget_account);
        request["model"] = json!(model);
        let report = effect_report(&world.runner.op_fleet_env(
            &request,
            &[("AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR", "20")],
        ));
        let verbs = world.verbs();
        let creates: Vec<&str> = verbs
            .iter()
            .map(String::as_str)
            .filter(|verb| verb.starts_with("create "))
            .collect();
        let expected = if expect_create {
            std::slice::from_ref(&create)
        } else {
            &[]
        };
        assert_eq!(creates, expected, "{report}");
        if let Some(cause) = cause {
            assert_eq!(report["intent"]["outcome"], "failed", "{report}");
            let text = report["intent"]["observation"]["cause"].as_str().unwrap();
            assert_eq!(text.split_whitespace().next(), Some(cause), "{report}");
            assert!(!world.tools.join("ssh.log").exists(), "{verbs:?}");
            if model == refused {
                assert!(text.contains("refused=model-rejected"), "{report}");
                assert!(text.contains(refused), "{report}");
                assert!(
                    text.contains("setting=subagentRefusedModelSelectors"),
                    "{report}"
                );
            }
        } else {
            assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
            assert_eq!(report["lane"]["account"], budget_account, "{report}");
        }
    }
}

/// A hosted launch on a provider whose harness runs in a window here
/// (`pane=local`) runs the provider's verbs, opens and records that window
/// on the fleet's tmux server, and confirms the harness the line started,
/// under either launch host. Defect: under `hc` the window's fleet server
/// left unresolved, so the launch panics before its create.
#[test]
fn a_hosted_launch_runs_the_providers_verbs_and_opens_its_window_over_ssh() {
    for launch_host in ["tmux", "hc"] {
        hosted_launch_over_ssh(launch_host);
    }
}

fn hosted_launch_over_ssh(launch_host: &str) {
    use agent_runtime::effects::{JobHandle, SidecarRead, job};

    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut world = HostedLaunch::ssh(&server, dir.path());
    world
        .runner
        .env
        .push(("AGENT_RUNTIME_HOST".to_owned(), launch_host.to_owned()));
    let clone = world.clone().display().to_string();
    let panes_before = server.panes().len();
    let (child, fifo, provider_pid) = world.hold_create();
    let root = world.runner.state_dir();
    let fleet = world.runner.fleet();
    let intent = fleet["intents"][0]["id"].as_str().unwrap();
    let runner = agent_runtime::record::job_record_path(root, intent);
    let handle = job::read_handle(&runner);
    let confined = match &handle {
        SidecarRead::Present(JobHandle::Unit { unit }) => {
            let cgroup = |pid| std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap();
            let provider = cgroup(provider_pid);
            *unit == format!("orch-launch-lane-{}", intent.rsplit(':').next().unwrap())
                && provider.trim_end().ends_with(&format!("/{unit}.service"))
                && provider != cgroup(child.id())
        }
        SidecarRead::Present(JobHandle::Group(identity)) => {
            identity.pid != child.id()
                && matches!(
                    agent_runtime::process::group_members(identity),
                    agent_runtime::reading::Reading::Live(rows) if rows.iter().any(|row| row.pid == provider_pid)
                )
        }
        SidecarRead::Present(JobHandle::Pgid(_))
        | SidecarRead::Absent
        | SidecarRead::Failed { .. }
        | SidecarRead::Unreadable { .. } => false,
    };
    let caller_pid = child.id();
    release_hold(&fifo, Duration::from_secs(10), || {
        world.runner.fleet().to_string()
    });
    let out = child.wait_with_output().unwrap();
    assert!(
        confined,
        "{launch_host}: the provider did not run in its recorded job: {handle:?}"
    );
    assert_eq!(fleet["intents"][0]["handed_from"]["pid"], caller_pid);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{launch_host}: {}",
        stderr(&out)
    );
    assert_eq!(reply(&out)["result"]["settled"]["outcome"], "confirmed");
    let report = effect_report(&out);
    assert_eq!(
        report["intent"]["outcome"], "confirmed",
        "{launch_host}: {report}"
    );
    let lane = &report["lane"];
    assert_eq!(lane["status"], "running", "{launch_host}: {lane}");
    assert_eq!(lane["host"], world.provider());
    assert_eq!(lane["kind"], "ssh");
    assert_eq!(
        lane["mail_root"],
        world.host(),
        "the worktree the host named"
    );
    assert_eq!(
        lane["checkout"],
        world.runner.state_dir().display().to_string(),
        "the checkout the launch ran from stays beside the host's root"
    );
    assert_eq!(lane["window"], "fleet:KEN-2134", "{launch_host}");
    assert!(lane["launch"]["pane"].is_string(), "{launch_host}: {lane}");
    assert_eq!(lane["session_id"], Value::Null);
    assert_eq!(lane["session_rows_at_launch"], 0);
    assert_eq!(report["intent"]["observation"]["note"], "session-hosted");
    assert_eq!(
        server.panes().len(),
        panes_before + 1,
        "{launch_host}: one window opened"
    );
    let account = world.runner.state_dir().display().to_string();
    let host = world.host();
    assert_eq!(
        world.calls(),
        vec![
            format!("ORCH_LANE_HOST={PROVIDER} capabilities"),
            format!(
                "ORCH_LANE_HOST={PROVIDER} create --item KEN-2134 --repo o/r --harness claude --account {account}"
            ),
            format!("ORCH_LANE_HOST={PROVIDER} cat --item KEN-2134 /"),
            format!("ORCH_LANE_HOST={PROVIDER} cat --item KEN-2134 .claude/settings.json"),
            format!("ORCH_LANE_HOST={PROVIDER} cat --item KEN-2134 {host}/.git"),
            format!(
                "ORCH_LANE_HOST={PROVIDER} cat --item KEN-2134 {clone}/.git/lane-mail/ken-2134"
            ),
            format!(
                "ORCH_LANE_HOST={PROVIDER} cat --item KEN-2134 {clone}/.git/lane-launch/ken-2134.json"
            ),
            format!(
                "ORCH_LANE_HOST={PROVIDER} put --item KEN-2134 {clone}/.git/worktrees/lane/lane-refresh"
            ),
            format!(
                "ORCH_LANE_HOST={PROVIDER} put --item KEN-2134 {clone}/.git/worktrees/lane/lane-read-only"
            ),
            format!(
                "ORCH_LANE_HOST={PROVIDER} cat --item KEN-2134 --session-rows {host}/tmp/lane-mail/KEN-2134/session-rows.jsonl"
            ),
            format!("ORCH_LANE_HOST={PROVIDER} touch --item KEN-2134"),
        ],
        "the provider's verbs in order, each under the record's host: the marker the create wrote is read before the record"
    );
    for name in ["lane-refresh", "lane-read-only"] {
        let record = format!("{clone}/.git/worktrees/lane/{name}");
        assert_eq!(
            std::fs::read_to_string(&record).ok().as_deref(),
            Some(""),
            "a writing lane's {name} stands empty on the host"
        );
    }
    let ssh = std::fs::read_to_string(world.tools.join("ssh.log")).unwrap();
    assert!(
        ssh.starts_with("-t -o BatchMode=yes -o ConnectTimeout=5 -- lane.example exec env "),
        "the one typed line runs the provider's prefix over a client that asks no prompt and dials within the launch bound: {ssh}"
    );
    assert!(
        ssh.contains(&format!(
            "cd {} && exec",
            agent_runtime::launch::shell_quote(&host)
        )),
        "the harness line enters the worktree the host named: {ssh}"
    );
    assert!(
        !ssh.contains("CLAUDE_CONFIG_DIR"),
        "no account variable reaches the host: {ssh}"
    );
    assert!(
        ssh.contains(&format!(" KENDEX_LANE_ORIGIN={host} "))
            && ssh.contains(" KENDEX_USER_EMAIL= "),
        "the lane words name the worktree on the host and clear the owner's email: {ssh}"
    );
    // The identity the lane runs under is the harness the line started.
    let pid = lane["launch"]["pid"].as_u64().unwrap() as u32;
    assert_eq!(
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .unwrap()
            .trim(),
        "claude"
    );
    effect_report(&world.runner.op_fleet(&terminal_close("KEN-2134")));
}

#[test]
fn a_development_root_provider_keeps_hosted_launches_out_of_the_home() {
    for (harness, model, runtime, home, cause) in [
        (
            "claude",
            "claude-fable-5-1",
            Some("/cache/orch-runtime"),
            None,
            None,
        ),
        (
            "claude",
            "claude-fable-5-1",
            None,
            None,
            Some("host-runtime-unbuilt"),
        ),
        (
            "copilot",
            "gpt-6",
            Some("/cache/orch-runtime"),
            None,
            Some("host-create-field-required field=copilot-home"),
        ),
        (
            "pi",
            "github-copilot/gpt-6",
            Some("/cache/orch-runtime"),
            None,
            Some("host-create-field-required field=pi-root"),
        ),
        (
            "copilot",
            "gpt-6",
            Some("/cache/orch-runtime"),
            Some("copilot-home=.copilot"),
            Some("host-create-field-required field=copilot-home"),
        ),
        (
            "pi",
            "github-copilot/gpt-6",
            Some("/cache/orch-runtime"),
            Some("pi-root={pi-root}"),
            Some("compaction-on harness=pi file={pi-root}/settings.json"),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let server = Server::start(&root, "fleet");
        let world = HostedLaunch::new(&server, &root, json!({}));
        let git = root.join("clone/.git").display().to_string();
        let marker = format!("{git}/lane-mail/ken-2134");
        let record = format!("{git}/lane-launch/ken-2134.json");
        let worktree = world.host();
        let account = world.runner.state_dir().display().to_string();
        let pi_root = root.join("pi-agent");
        let pi_root = pi_root.to_str().unwrap();
        let create_home = home.map_or(String::new(), |field| {
            format!("\t{}", field.replace("{pi-root}", pi_root))
        });
        world.plant_detached("exec bash -c", json!({
            format!("create --item KEN-2134 --repo o/r --harness {harness} --account {account}"):
                {"stdout": format!("ssh-target=lane.example\tpath={worktree}\tremote-prefix=exec bash -c{create_home}\n")},
            format!("cat --item KEN-2134 {worktree}/.git"):
                {"stdout": format!("gitdir: {git}/worktrees/lane\n")},
            format!("cat --item KEN-2134 {marker}"): {"stdout": format!("{worktree}\n")},
            format!("cat --item KEN-2134 {record}"):
                {"stdout": json!({"identity_file": format!("{git}/lane-host-pid"), "runtime": runtime}).to_string()},
            format!("cat --item KEN-2134 {pi_root}/."):
                {"exit": 1, "stderr": "cat: Is a directory\n"},
            format!("cat --item KEN-2134 {pi_root}/settings.json"):
                {"stdout": r#"{"compaction":{"enabled":true}}"#},
            format!("cat --item KEN-2134 {worktree}/.pi/settings.json"): {"exit": 2},
            format!("put --item KEN-2134 {git}/worktrees/lane/lane-refresh"): {},
            format!("put --item KEN-2134 {git}/worktrees/lane/lane-read-only"): {},
        }));
        std::fs::write(
            world.scripts.join("development-root"),
            format!("{}\n", root.display()),
        )
        .unwrap();
        std::fs::remove_file(world.tools.join("claude")).unwrap();
        std::os::unix::fs::symlink(
            fixtures().join("stub-record/claude"),
            world.tools.join("claude"),
        )
        .unwrap();
        let mut request = world.request();
        request["harness"] = json!(harness);
        request["model"] = json!(model);
        let report = effect_report(&world.runner.op_fleet(&request));
        let verbs = world.verbs();
        for verb in &verbs {
            if verb == "cat --item KEN-2134 /"
                || (home.is_some() && verb == "cat --item KEN-2134 .copilot/.")
            {
                continue;
            }
            if let Some(path) = verb
                .strip_prefix("cat --item KEN-2134 ")
                .or_else(|| verb.strip_prefix("put --item KEN-2134 "))
            {
                assert!(Path::new(path).starts_with(&root), "{verb}");
            }
        }
        if let Some(cause) = cause {
            let cause = cause.replace("{pi-root}", pi_root);
            assert_eq!(report["intent"]["outcome"], "failed", "{report}");
            assert!(
                report["intent"]["observation"]["cause"]
                    .as_str()
                    .is_some_and(|observed| observed.starts_with(&cause)),
                "{report}"
            );
            assert!(!world.tools.join("ssh.log").exists());
        } else {
            assert_eq!(
                report["intent"]["observation"]["note"], "session-hosted",
                "{report}"
            );
            let recorded = launch_record_of(&world.host_path);
            let args = recorded["argv"].as_array().unwrap();
            let settings = args
                .iter()
                .enumerate()
                .filter(|(_, arg)| {
                    arg.as_str()
                        .is_some_and(|word| word == "--settings" || word.starts_with("--settings="))
                })
                .collect::<Vec<_>>();
            assert_eq!(settings.len(), 1, "{args:?}");
            assert_eq!(settings[0].1, "--settings");
            assert_eq!(
                serde_json::from_str::<Value>(args[settings[0].0 + 1].as_str().unwrap()).unwrap(),
                json!({
                    "skipDangerousModePermissionPrompt": true,
                    "env": {"DISABLE_AUTO_COMPACT": "1", "DISABLE_AUTOUPDATER": "1"},
                    "prefersReducedMotion": true,
                    "spinnerTipsEnabled": false,
                })
            );
            assert!(
                verbs.contains(&format!("cat --item KEN-2134 {record}")),
                "{verbs:?}"
            );
            assert!(
                verbs.contains(&"capture --item KEN-2134".to_owned()),
                "{verbs:?}"
            );
        }
    }
}

/// A confined provider for Pi on Codex names an in-root read path as
/// `pi-root` and the home outside its development root as `pi-home`. The launch
/// reads every file under Pi's home through the read path and the
/// worktree's settings where they stand, and matches the worktree's
/// `pi config --local` override against the home it names: the override
/// turns the lane mail wake off, so the launch fails before any window.
#[test]
fn a_hosted_pi_lane_reads_through_its_read_path_and_matches_overrides_against_its_home() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let server = Server::start(&root, "fleet");
    let world = HostedLaunch::new(&server, &root, json!({}));
    let worktree = world.host();
    let account = world.runner.state_dir().display().to_string();
    let read_root = root.join("pi-read").display().to_string();
    let home = "/home/lane/.pi/agent";
    let carrier = format!("{read_root}/packages/@vanillagreen/pi-hooks");
    // The source `pi config --local` writes: the home's carrier relative to
    // the worktree's `.pi`.
    let up = "../".repeat(Path::new(&worktree).join(".pi").components().count() - 1);
    let source = format!("{up}home/lane/.pi/agent/packages/@vanillagreen/pi-hooks");
    world.plant_detached("exec bash -c", json!({
        format!("create --item KEN-2134 --repo o/r --harness pi --account {account}"):
            {"stdout": format!("ssh-target=lane.example\tpath={worktree}\tremote-prefix=exec bash -c\tpi-root={read_root}\tpi-home={home}\n")},
        format!("cat --item KEN-2134 {read_root}/."):
            {"exit": 1, "stderr": "cat: Is a directory\n"},
        format!("cat --item KEN-2134 {read_root}/settings.json"):
            {"stdout": json!({"compaction": {"enabled": false}, "packages": ["./packages/@vanillagreen/pi-hooks"]}).to_string()},
        format!("cat --item KEN-2134 {carrier}/package.json"):
            {"stdout": json!({"version": "1.4.0", "pi": {"extensions": ["./extensions/hooks.ts", "./extensions/lane-mail-wake.ts"]}}).to_string()},
        format!("cat --item KEN-2134 {carrier}/extensions/vocab.ts"):
            {"stdout": "export const fields = { context_window: 0 };\n"},
        format!("cat --item KEN-2134 {worktree}/.pi/settings.json"):
            {"stdout": json!({"packages": [{"source": source, "autoload": false, "extensions": ["-extensions/lane-mail-wake.ts"]}]}).to_string()},
    }));
    std::fs::write(
        world.scripts.join("development-root"),
        format!("{}\n", root.display()),
    )
    .unwrap();
    let mut request = world.request();
    request["harness"] = json!("pi");
    request["model"] = json!("openai-codex/gpt-6-astra");
    let panes_before = server.panes().len();
    let report = effect_report(&world.runner.op_fleet(&request));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["cause"],
        format!(
            "pi-mail-wake-off harness=pi entry=extensions/lane-mail-wake.ts file={worktree}/.pi/settings.json scope=project location=hosted retry=launch-lane"
        ),
        "{report}"
    );
    assert_eq!(server.panes().len(), panes_before, "no window");
    let verbs = world.verbs();
    assert!(
        verbs.contains(&format!("cat --item KEN-2134 {carrier}/package.json")),
        "the carrier read through the read path: {verbs:?}"
    );
    assert!(
        !verbs.iter().any(|verb| verb.contains(home)),
        "nothing read under the home: {verbs:?}"
    );
}

#[test]
fn a_hosted_launch_preserves_a_failed_boundary_probe_before_account_files() {
    for (harness, model) in [("claude", "claude-fable-5-1"), ("copilot", "gpt-6")] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let world = HostedLaunch::new(&server, dir.path(), json!({}));
        let mut request = world.request();
        let account = world.runner.state_dir().display().to_string();
        request["harness"] = json!(harness);
        request["model"] = json!(model);
        world.plant_detached("exec true", json!({
            format!("create --item KEN-2134 --repo o/r --harness {harness} --account {account}"):
                {"stdout": format!("ssh-target=lane.example\tpath={}\tremote-prefix=exec true\n", world.host())},
        }));
        let report = effect_report(
            &world
                .runner
                .op_fleet_env(&request, &[("ORCH_LANE_HOST_SHORT_MAX_CALLS", "0")]),
        );
        assert_eq!(report["intent"]["outcome"], "failed", "{report}");
        assert_eq!(
            report["intent"]["observation"]["cause"],
            format!(
                "host-path-probe-failed path=/ host={} cause=setting-invalid name=ORCH_LANE_HOST_SHORT_MAX_CALLS value=0",
                world.provider()
            ),
        );
        assert!(!world.tools.join("ssh.log").exists());
    }
}

/// A create whose line adds `tree=unrebased`, the shipped ssh provider's
/// answer to a relaunch whose tree conflicts with the moved base and is kept
/// on its own head, or a preparing create (`state=preparing`, exit 75, a
/// provider of another kind) whose `wait` answers it: the launch refuses
/// `tree-unrebased`, naming the item and the tree's head, and starts no
/// harness, since a session started on the old tree runs the old rules.
#[test]
fn a_hosted_create_or_wait_that_kept_the_tree_unrebased_refuses_before_the_harness() {
    {
        let case = "on the wait";
        let head = "0123456789abcdef0123456789abcdef01234567";
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
        let world = HostedLaunch::new(&server, dir.path(), record);
        let answers_path = world.scripts.join("lane-host.json");
        let mut answers: Value =
            serde_json::from_str(&std::fs::read_to_string(&answers_path).unwrap()).unwrap();
        let account = world.runner.state_dir().display().to_string();
        answers
            [format!("create --item KEN-2134 --repo o/r --harness claude --account {account}")] = json!({
            "exit": 75,
            "stdout": format!("ssh-target=lane.example\tpath={}\tremote-prefix=exec bash -c\tstate=preparing\n", world.host())
        });
        answers["wait --item KEN-2134"] = json!({"stdout": "tree=unrebased\n"});
        answers["cat --item KEN-2134 /srv/clone/.git/worktrees/lane/HEAD"] =
            json!({"stdout": "ref: refs/heads/ken-2134\n"});
        answers["cat --item KEN-2134 /srv/clone/.git/refs/heads/ken-2134"] =
            json!({"stdout": format!("{head}\n")});
        std::fs::write(&answers_path, answers.to_string()).unwrap();
        let windows = server.panes().len();
        let report = effect_report(&world.runner.op_fleet(&world.request()));
        assert_eq!(report["intent"]["outcome"], "failed", "{case}: {report}");
        let observation = &report["intent"]["observation"];
        assert_eq!(observation["cause"], "tree-unrebased", "{case}: {report}");
        assert_eq!(observation["item"], "KEN-2134", "{case}: {report}");
        assert_eq!(observation["head"], head, "{case}: {report}");
        assert!(
            world
                .calls()
                .iter()
                .any(|call| call.ends_with(" wait --item KEN-2134")),
            "{case}: a preparing create is waited on"
        );
        assert_eq!(server.panes().len(), windows, "{case}: a window opened");
        assert!(
            !world.tools.join("ssh.log").exists(),
            "{case}: the harness's ssh client ran"
        );
    }
    {
        let case = "on the create line";
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let world = HostedLaunch::ssh(&server, dir.path());
        commit_files(&world.source(), &[("shared.txt", "base\n")]);
        world.launched_and_retired();
        commit_files(&world.host_path, &[("shared.txt", "item\n")]);
        commit_files(&world.source(), &[("shared.txt", "moved base\n")]);
        let head = git(&world.host_path, &["rev-parse", "HEAD"]);
        let windows = server.panes().len();
        let report = effect_report(&world.runner.op_fleet(&world.request()));
        assert_eq!(report["intent"]["outcome"], "failed", "{case}: {report}");
        let observation = &report["intent"]["observation"];
        assert_eq!(observation["cause"], "tree-unrebased", "{case}: {report}");
        assert_eq!(observation["item"], "KEN-2134", "{case}: {report}");
        assert_eq!(observation["head"], head, "{case}: {report}");
        assert_eq!(server.panes().len(), windows, "{case}: a window opened");
        assert_eq!(
            std::fs::read_to_string(world.host_path.join("shared.txt")).unwrap(),
            "item\n",
            "{case}: the item's work kept"
        );
        effect_report(&world.runner.op_fleet(&terminal_close("KEN-2134")));
    }
}

/// A create that answers keeps its stderr on the launch's observation, line
/// for line, whatever later step fails and through the reconcile and the
/// superseding close of a launch left unconfirmed: a provider's notices of
/// the cross-model reviewer and the login seed it gave, and a transcript
/// too long for the record, kept by its two ends with the count between.
#[test]
fn a_hosted_launch_keeps_the_stderr_of_the_create_that_answered() {
    let cross = "lane-host-daytona: claude-cross-none cause=no-eligible-target";
    let seed = "lane-host-daytona: codex-seed-placed account=a2";
    let notices = format!("{cross}\n\n  {seed}\n");
    let transcript: String = (1..=25).map(|n| format!("npm line {n}\n")).collect();
    let ends: Vec<String> = (1..=10)
        .chain(16..=25)
        .map(|n| format!("npm line {n}"))
        .collect();
    let built = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
    let unbuilt = json!({});
    let cases = [
        (
            "notices",
            &notices,
            &built,
            "stub-confirm",
            "confirmed",
            0,
            json!([cross, seed]),
            Value::Null,
        ),
        (
            "a later step fails",
            &notices,
            &unbuilt,
            "stub-confirm",
            "failed",
            3,
            json!([cross, seed]),
            Value::Null,
        ),
        (
            "a transcript",
            &transcript,
            &built,
            "stub-confirm",
            "confirmed",
            0,
            json!(ends),
            json!(5),
        ),
        (
            "an unconfirmed launch reconciled",
            &transcript,
            &built,
            "stub-unconfirmed",
            "unconfirmed",
            75,
            json!(ends),
            json!(5),
        ),
    ];
    for (case, stderr, record, harness, outcome, status, lines, elided) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut world = HostedLaunch::new(&server, dir.path(), record.clone());
        if harness != "stub-confirm" {
            world.runner.verify = Some(1);
            let claude = world.tools.join("claude");
            std::fs::remove_file(&claude).unwrap();
            std::os::unix::fs::symlink(stub(harness), &claude).unwrap();
        }
        let answers_path = world.scripts.join("lane-host.json");
        let mut answers: Value =
            serde_json::from_str(&std::fs::read_to_string(&answers_path).unwrap()).unwrap();
        let account = world.runner.state_dir().display().to_string();
        answers
            [format!("create --item KEN-2134 --repo o/r --harness claude --account {account}")]["stderr"] =
            json!(stderr);
        std::fs::write(&answers_path, answers.to_string()).unwrap();
        let out = world.runner.run(&[
            "op",
            "--fleet",
            "--effect-exit",
            "--request-json",
            &world.request().to_string(),
        ]);
        assert_eq!(
            out.status.code(),
            Some(status),
            "{case}: {}",
            self::stderr(&out)
        );
        assert_eq!(
            reply(&out)["result"]["settled"]["outcome"],
            outcome,
            "{case}"
        );
        let report = effect_report(&out);
        let observation = &report["intent"]["observation"];
        assert_eq!(report["intent"]["outcome"], outcome, "{case}: {report}");
        assert_eq!(observation["create_stderr"], lines, "{case}: {report}");
        assert_eq!(
            observation["create_stderr_elided"], elided,
            "{case}: {report}"
        );
        let launch_id = report["intent"]["id"].clone();
        let launch = |world: &HostedLaunch| -> Value {
            world.runner.fleet()["intents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["id"] == launch_id)
                .unwrap()
                .clone()
        };
        if outcome == "unconfirmed" {
            let replay = world.runner.reconcile_one();
            assert_eq!(replay["intent"]["id"], launch_id, "{case}: {replay}");
            let kept = &launch(&world)["observation"];
            assert_eq!(kept["create_stderr"], lines, "{case}: {replay}");
            assert_eq!(kept["create_stderr_elided"], elided, "{case}: {replay}");
        }
        let closed = effect_report(&world.runner.op_fleet(&terminal_close("KEN-2134")));
        let ended = launch(&world);
        if outcome == "unconfirmed" {
            assert_eq!(
                ended["observation"]["cause"], "superseded-by-close",
                "{case}: {closed}"
            );
        }
        assert_eq!(
            ended["observation"]["create_stderr"], lines,
            "{case}: {ended}"
        );
        assert_eq!(
            ended["observation"]["create_stderr_elided"], elided,
            "{case}: {ended}"
        );
    }
}

/// Through the runtime's provider call: a launch whose `op` ends inside the
/// provider's create leaves the phase it recorded before it, and the
/// reconcile holds the launch `host-create-unknown`, the lane `preparing`
/// and its slot charged, since the provider may hold a sandbox for it; the
/// next launch request meets that held launch and asks no create; a close
/// supersedes it after the provider's list confirms the sandbox is absent.
/// A create refused by the provider's lock fails with `host-create-busy`
/// and charges nothing. The next create reuses what the provider holds.
#[test]
fn a_hosted_create_whose_answer_is_lost_holds_its_launch_until_a_close_confirms_the_sandbox_gone() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::ssh(&server, dir.path());
    let provider = world.scripts.clone();
    let host = world.provider();
    std::fs::write(world.tools.join("cut"), "").unwrap();
    let calls = || -> Vec<String> {
        std::fs::read_to_string(provider.join("lane-host.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| {
                l.trim_start_matches(&format!("ORCH_LANE_HOST={PROVIDER} "))
                    .to_owned()
            })
            .collect()
    };
    let creates = || calls().iter().filter(|l| l.starts_with("create ")).count();
    let lane = || world.runner.fleet()["lanes"][0].clone();
    let mut request = world.request();
    request["host"] = json!(host);
    let ended = world.runner.op_fleet(&request);
    assert_eq!(
        ended.status.code(),
        Some(1),
        "the waiting op reported the lost job"
    );
    let refusal = reply(&ended)["refusal"].clone();
    assert_eq!(refusal["key"], "job-launch-failed");
    assert!(stderr(&ended).starts_with("orch-runtime: job-launch-failed "));
    let reconciled = world.runner.reconcile_one();
    assert_ne!(reconciled["intent"]["outcome"], "failed", "{reconciled}");
    assert_eq!(
        reconciled["intent"]["observation"]["note"], "host-create-unknown",
        "{reconciled}"
    );
    assert_eq!(lane()["status"], "preparing");

    let panes_before = server.panes().len();
    let held = reply(&world.runner.op_fleet(&request));
    assert_eq!(held["ok"], true, "{held}");
    assert_eq!(lane()["status"], "preparing", "{held}");
    assert_eq!(
        creates(),
        1,
        "the held launch asks no create: {:?}",
        calls()
    );
    assert_eq!(server.panes().len(), panes_before, "no window opened");

    let before_close = calls().len();
    let closed = effect_report(&world.runner.op_fleet(&terminal_close("KEN-2134")));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert_eq!(lane()["status"], "done");
    assert_eq!(
        closed["intent"]["observation"]["host_close"], "closed=absent item=KEN-2134",
        "{closed}"
    );
    let provider_calls = calls();
    let close_calls = &provider_calls[before_close..];
    assert!(
        close_calls.iter().any(|call| call == "list"),
        "{close_calls:?}"
    );
    assert!(
        close_calls.iter().all(|call| !call.starts_with("close ")),
        "{close_calls:?}"
    );

    // The provider's lock beside the clone, held as an earlier create of
    // the item holds it.
    let held = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(format!("{}.lane-host.lock", world.clone().display()))
        .unwrap();
    held.lock().unwrap();
    let busy = effect_report(&world.runner.op_fleet(&request));
    drop(held);
    assert_eq!(busy["intent"]["outcome"], "failed", "{busy}");
    assert!(
        busy["intent"]["observation"]["cause"]
            .as_str()
            .is_some_and(|c| c.starts_with("host-create-busy ")),
        "the provider's lock is no other item's ownership: {busy}"
    );
    assert_eq!(lane()["status"], "stopped");
    assert!(lane().get("sandbox").is_none(), "{}", lane());
    let again = effect_report(&world.runner.op_fleet(&request));
    assert_eq!(again["intent"]["outcome"], "confirmed", "{again}");
    assert_eq!(creates(), 3, "{:?}", calls());
    effect_report(&world.runner.op_fleet(&terminal_close("KEN-2134")));
}

#[test]
fn a_hosted_lane_whose_runtime_is_unbuilt_is_refused_before_any_window() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid"});
    let world = HostedLaunch::new(&server, dir.path(), record);
    let panes_before = server.panes().len();
    let report = effect_report(&world.runner.op_fleet(&world.request()));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert!(
        report["intent"]["observation"]["cause"]
            .as_str()
            .is_some_and(|c| c.starts_with("host-runtime-unbuilt ")),
        "{report}"
    );
    assert_eq!(report["lane"]["status"], "stopped");
    assert_eq!(server.panes().len(), panes_before, "no window opened");
    assert!(
        world
            .calls()
            .iter()
            .any(|c| c.ends_with("put --item KEN-2134 /srv/clone/.git/lane-mail/ken-2134")),
        "the marker the host lacked was put before the record was read: {:?}",
        world.calls()
    );
    assert!(
        std::fs::metadata(world.tools.join("ssh.log")).is_err(),
        "nothing dialled"
    );
}

/// The worktree git directory the planted provider's `.git` answer names.
const HOST_GIT_DIR: &str = "/srv/clone/.git/worktrees/lane";

/// Every hosted launch states the refresh and read-only records in the
/// worktree's git directory, the path for a lane that is one and empty for
/// any other, since a relaunch reuses the worktree and its git directory;
/// a put that fails refuses the launch before any window, so a read-only
/// lane never runs without the record its `record-push` refuses by.
#[test]
fn a_hosted_launch_states_its_refresh_and_read_only_records_before_any_window() {
    let refresh = format!("{HOST_GIT_DIR}/lane-refresh");
    let read_only = format!("{HOST_GIT_DIR}/lane-read-only");
    type Expected<'a> = Result<(&'a str, &'a str), &'a str>;
    let rows: [(&str, bool, bool, Value, Expected); 3] = [
        ("read-only lane", true, false, json!({}), Ok(("", "root"))),
        ("refresh lane", false, true, json!({}), Ok(("root", ""))),
        (
            "read-only record unput",
            true,
            false,
            json!({format!("put --item KEN-2134 {read_only}"): {"exit": 1, "stderr": "put-failed\n"}}),
            Err("marker-failed path=/srv/clone/.git/worktrees/lane/lane-read-only "),
        ),
    ];
    for (case, read_only_lane, refresh_lane, answers, expected) in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
        let world = HostedLaunch::new(&server, dir.path(), record);
        let path = world.scripts.join("lane-host.json");
        let mut planted: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        for (key, answer) in answers.as_object().unwrap() {
            planted[key] = answer.clone();
        }
        std::fs::write(&path, planted.to_string()).unwrap();
        let mut request = world.request();
        request["read_only"] = json!(read_only_lane);
        request["refresh"] = json!(refresh_lane);
        let panes_before = server.panes().len();
        let report = effect_report(&world.runner.op_fleet(&request));
        let root = format!("{}\n", world.host());
        let stated = |word: &str| {
            if word == "root" {
                root.clone()
            } else {
                String::new()
            }
        };
        match expected {
            Ok((refresh_bytes, read_only_bytes)) => {
                assert_ne!(report["intent"]["outcome"], "failed", "{case}: {report}");
                assert_eq!(world.puts(&refresh), [stated(refresh_bytes)], "{case}");
                assert_eq!(world.puts(&read_only), [stated(read_only_bytes)], "{case}");
                assert_eq!(server.panes().len(), panes_before + 1, "{case}: one window");
            }
            Err(cause) => {
                assert_eq!(report["intent"]["outcome"], "failed", "{case}: {report}");
                assert!(
                    report["intent"]["observation"]["cause"]
                        .as_str()
                        .is_some_and(|c| c.starts_with(cause)),
                    "{case}: {report}"
                );
                assert_eq!(
                    server.panes().len(),
                    panes_before,
                    "{case}: no window opened"
                );
                assert!(
                    std::fs::metadata(world.tools.join("ssh.log")).is_err(),
                    "{case}: nothing dialled"
                );
            }
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::ssh(&server, dir.path());
    world.launched_and_retired();
    let touched = json!(["src/builder.rs"]);
    let mut fleet = world.runner.fleet();
    fleet["lanes"][0]["touched"] = touched.clone();
    world.runner.write_fleet(&fleet);
    let record = world.clone().join(".git/worktrees/lane/lane-read-only");
    let mut reader = world.request();
    reader["read_only"] = json!(true);
    let writing = world.request();
    for (request, marker, close) in [
        (
            reader,
            format!("{}\n", world.host()),
            json!({
                "op": "close-owned-resources",
                "item": "KEN-2134",
                "no_landing": {"reason": "wrong-approach", "source": "overseer", "interrupt": true},
            }),
        ),
        (writing, String::new(), terminal_close("KEN-2134")),
    ] {
        let report = effect_report(&world.runner.op_fleet(&request));
        assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
        assert_eq!(std::fs::read_to_string(&record).unwrap(), marker);
        let fleet = world.runner.fleet();
        assert_ne!(fleet["lanes"][0]["read_only"], true, "{fleet}");
        assert_eq!(fleet["lanes"][0]["touched"], touched, "{fleet}");
        let report = effect_report(&world.runner.op_fleet(&close));
        assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    }
}

/// The capability line of a provider that owns the harness's session on
/// its host (`pane=verb`).
const DETACHED_CAPABILITIES: &str = "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tpane=verb\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\n";
/// A Claude screen at its composer, which the one screen judge reads idle.
const CLAUDE_AT_COMPOSER: &str = "❯ do the thing\n● Done.\n\n❯\u{a0}\n  ? for shortcuts\n";
/// The viewer command the planted provider's `viewer-prefix` answers.
const VIEWER_LINE: &str = "fleet-broker attach KEN-2134 --viewer";
const VIEWER_PROMPT: &str = "viewer-ready$";

/// The panes of the server that `before` did not list.
fn new_panes(server: &Server, before: &[String]) -> Vec<String> {
    server
        .panes()
        .into_iter()
        .filter(|p| !before.contains(p))
        .collect()
}

/// The first nonempty line `pane` shows once its shell ran a line this row
/// typed after the shell's prompt: anything typed into the pane earlier
/// reaches the shell before the row's line, so a pane nothing was typed
/// into shows the row's line on its first prompt.
fn first_line_read(server: &Server, pane: &str) -> String {
    let screen = |server: &Server| {
        String::from_utf8_lossy(&tmux(&server.socket, &["capture-pane", "-p", "-t", pane]).stdout)
            .into_owned()
    };
    let wait = |drawn: &dyn Fn(&str) -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let text = screen(server);
            if text.lines().any(|l| drawn(l.trim())) {
                return text;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "never drawn: {text:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    wait(&|l| l.starts_with(VIEWER_PROMPT));
    server.send_line(pane, "echo row-42");
    let text = wait(&|l| l == "row-42");
    text.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// The value of the window option `name` on `pane`'s window, empty where
/// unset.
fn window_option(server: &Server, pane: &str, name: &str) -> String {
    let out = tmux(&server.socket, &["show-options", "-wv", "-t", pane, name]);
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

impl HostedLaunch {
    /// The answers of a provider that owns the harness's session: its
    /// capability line, a create whose prefix is `prefix`, the harness read
    /// running at its composer through `status` and `capture`, its stop
    /// confirmed; `more` over them.
    fn plant_detached(&self, prefix: &str, more: Value) {
        let path = self.scripts.join("lane-host.json");
        let mut answers: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let account = self.runner.state_dir().display().to_string();
        answers["capabilities"] = json!({"stdout": DETACHED_CAPABILITIES});
        answers
            [format!("create --item KEN-2134 --repo o/r --harness claude --account {account}")] = json!({
            "stdout": format!("ssh-target=lane.example\tpath={}\tremote-prefix={prefix}\n", self.host())
        });
        answers["status --item KEN-2134 --harness claude"] = json!({"stdout": "running\n"});
        answers["capture --item KEN-2134"] = json!({"stdout": CLAUDE_AT_COMPOSER});
        answers["stop --item KEN-2134 --harness claude"] =
            json!({"stdout": "stopped item=KEN-2134 processes=1\n"});
        answers["viewer-prefix --item KEN-2134"] = json!({"stdout": format!("{VIEWER_LINE}\n")});
        for (key, answer) in more.as_object().unwrap() {
            answers[key] = answer.clone();
        }
        std::fs::write(&path, answers.to_string()).unwrap();
    }

    /// The provider's calls with the host's prefix taken off.
    fn verbs(&self) -> Vec<String> {
        self.calls()
            .iter()
            .map(|c| {
                c.trim_start_matches(&format!("ORCH_LANE_HOST={PROVIDER} "))
                    .to_owned()
            })
            .collect()
    }
}

/// A provider that owns the harness's session: the launch runs its prefix
/// over a client with no terminal and its stdin closed, confirms the
/// harness through the provider's `status` and `capture`, then asks its
/// `viewer-prefix` and opens the lane's window on the fleet server for a
/// person to watch: unselected, nothing typed into it, its viewer option
/// the provider's line, its shell holding none of the launching process's
/// variables (a credential among them). The record names that window's
/// pane and server, no process, and says the pane is a viewer's.
#[test]
fn a_pane_verb_launch_runs_the_prefix_detached_and_opens_its_viewer_window_untyped() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    // The viewer's shell announces readiness without reading host startup files.
    let command = format!("exec env PS1='{VIEWER_PROMPT} ' bash --noprofile --norc -i");
    let configured = tmux(
        &server.socket,
        &["set-option", "-g", "default-command", &command],
    );
    assert!(configured.status.success(), "{}", stderr(&configured));
    let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
    let world = HostedLaunch::new(&server, dir.path(), record);
    world.plant_detached("exec true", json!({}));
    let panes_before = server.panes();
    let active = |server: &Server| {
        let out = tmux(
            &server.socket,
            &["display-message", "-p", "-t", "=fleet:", "#{window_id}"],
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    let active_before = active(&server);
    let report = effect_report(&world.runner.op_fleet_env(
        &world.request(),
        &[("CLAUDE_CODE_OAUTH_TOKEN", "planted-credential")],
    ));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["intent"]["observation"]["note"], "session-hosted");
    let lane = &report["lane"];
    assert_eq!(lane["status"], "running", "{lane}");
    assert_eq!(lane["host"], world.provider());
    assert_eq!(lane["kind"], "ssh");
    assert_eq!(lane["harness"], "claude");
    assert_eq!(
        lane["mail_root"],
        world.host(),
        "the worktree the host named"
    );
    assert_eq!(lane["window"], "fleet:KEN-2134", "the lane's name");
    let opened = new_panes(&server, &panes_before);
    assert_eq!(opened.len(), 1, "one window opened: {opened:?}");
    let pane = &opened[0];
    assert_eq!(
        lane["launch"],
        json!({"pane": pane, "server": server.pid, "server_start": server.start, "pid": null, "start": null}),
        "the window's pane and server, no process: {lane}"
    );
    assert_eq!(lane["viewer"], true, "{lane}");
    assert_eq!(
        active(&server),
        active_before,
        "the window opened unselected"
    );
    assert_eq!(
        window_option(&server, pane, "@lane-viewer-command"),
        VIEWER_LINE
    );
    let first = first_line_read(&server, pane);
    assert_eq!(
        first,
        format!("{VIEWER_PROMPT} echo row-42"),
        "nothing was typed into the window"
    );
    let environ = std::fs::read(format!("/proc/{}/environ", server.pane_pid(pane))).unwrap();
    assert!(
        !environ
            .split(|b| *b == 0)
            .any(|entry| entry.starts_with(b"CLAUDE_CODE_OAUTH_TOKEN=")),
        "the window's shell holds none of the launching process's variables"
    );
    let account = world.runner.state_dir().display().to_string();
    let host = world.host();
    let verbs = world.verbs();
    assert_eq!(
        verbs[verbs.len() - 8..],
        [
            "cat --item KEN-2134 /srv/clone/.git/lane-launch/ken-2134.json".to_owned(),
            format!("put --item KEN-2134 {HOST_GIT_DIR}/lane-refresh"),
            format!("put --item KEN-2134 {HOST_GIT_DIR}/lane-read-only"),
            format!("cat --item KEN-2134 {host}/tmp/lane-mail/KEN-2134/session-rows.jsonl"),
            "touch --item KEN-2134".to_owned(),
            "status --item KEN-2134 --harness claude".to_owned(),
            "capture --item KEN-2134".to_owned(),
            "viewer-prefix --item KEN-2134".to_owned(),
        ],
        "the launch record verified and the lane's records stated, the harness read through the provider, then its viewer asked: {verbs:?}"
    );
    assert_eq!(
        verbs[1],
        format!("create --item KEN-2134 --repo o/r --harness claude --account {account}")
    );
    assert!(!verbs.iter().any(|v| v.starts_with("stop ")), "{verbs:?}");
    let ssh = std::fs::read_to_string(world.tools.join("ssh.log")).unwrap();
    assert_eq!(
        ssh.matches(" -- lane.example ").count(),
        1,
        "one run: {ssh}"
    );
    assert!(
        ssh.starts_with("-T -o BatchMode=yes -o ConnectTimeout=5 -- lane.example exec true "),
        "the prefix runs over a client with no terminal that asks no prompt: {ssh}"
    );
    assert!(
        ssh.contains(&format!(
            "cd {} && exec",
            agent_runtime::launch::shell_quote(&host)
        )),
        "the harness line enters the worktree the host named: {ssh}"
    );
}

/// The fleet's merge consent: under the `hc` launch host a lane's harness
/// runs with the stricter of the overseer's setting and its tmux session's
/// value, an `ask` from either winning. An overseer whose settings file
/// sets `ask` launches a lane that runs with `ask`; one that sets none
/// carries no value, so the lane's own settings read stands; and one that
/// sets `auto` never writes it over the `ask` the fleet session holds.
/// Defect: the overseer's `auto` written over the session's `ask`, which
/// lets the lane merge without the authorization the session asked for.
#[test]
fn a_lane_launched_under_hc_carries_the_overseers_merge_consent() {
    let cases: [(Option<&str>, Option<&str>, &[&str]); 3] = [
        (Some("ask"), None, &["ask"]),
        (None, None, &[]),
        (Some("auto"), Some("ask"), &["ask"]),
    ];
    for (consent, session, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        if let Some(value) = session {
            let out = tmux(
                &server.socket,
                &[
                    "set-environment",
                    "-t",
                    "fleet",
                    "ORCH_MERGE_AUTONOMY",
                    value,
                ],
            );
            assert!(out.status.success(), "{out:?}");
        }
        let runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        if let Some(consent) = consent {
            std::fs::write(
                runner.state_dir().join("kendex.settings.toml"),
                format!("[env]\nORCH_MERGE_AUTONOMY = \"{consent}\"\n"),
            )
            .unwrap();
        }
        // The runner's own runs read no settings file past the state
        // directory (`--no-private-env`); an overseer reads them all.
        let request = runner.state_dir().join("request.json");
        std::fs::write(
            &request,
            launch_request("KEN-5879", runner.state_dir()).to_string(),
        )
        .unwrap();
        let mut command = program(binary());
        command
            .args(["--state-dir", runner.state_dir().to_str().unwrap()])
            .args(["op", "--fleet", "--request", request.to_str().unwrap()])
            .current_dir(runner.state_dir());
        runner.apply_env(&mut command);
        let out = command.env("AGENT_RUNTIME_HOST", "hc").output().unwrap();
        let report = effect_report(&out);
        assert_eq!(
            report["intent"]["outcome"], "confirmed",
            "{consent:?} {session:?}: {report}"
        );
        let pid = report["lane"]["launch"]["pid"].as_u64().unwrap();
        let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
        let carried: Vec<String> = environ
            .split(|b| *b == 0)
            .filter_map(|entry| entry.strip_prefix(b"ORCH_MERGE_AUTONOMY="))
            .map(|value| String::from_utf8_lossy(value).into_owned())
            .collect();
        assert_eq!(carried, expected, "{consent:?} {session:?}");
    }
}

/// Under the `hc` launch host a provider that owns the harness's session
/// needs no viewer window: the launch confirms the harness through the
/// provider and records no pane, no tmux session and no window, asks no
/// `viewer-prefix`, and calls tmux nothing, no viewer option written. The
/// lane's direct close then stops the harness through its provider.
#[test]
fn a_pane_verb_launch_under_hc_opens_no_viewer_window_and_its_close_stops_the_provider() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
    let mut world = HostedLaunch::new(&server, dir.path(), record);
    let tmux_log = dir.path().join("tmux.log");
    std::fs::write(
        world.tools.join("tmux"),
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >>'{}'\nexit 1\n",
            tmux_log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        world.tools.join("tmux"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    world.runner.env.extend([
        ("AGENT_RUNTIME_HOST".to_owned(), "hc".to_owned()),
        ("ORCH_LANE_CLOSE_SECS".to_owned(), "1".to_owned()),
    ]);
    let mut answers = json!({});
    for file in [
        "to-lane.jsonl",
        "to-overseer.jsonl",
        "to-lane.cursor",
        "to-lane.cursor.lock",
    ] {
        answers[format!(
            "cat --item KEN-2134 {}/tmp/lane-mail/KEN-2134/{file}",
            world.host()
        )] = json!({"exit": 2});
    }
    world.plant_detached("exec true", answers.clone());
    let panes_before = server.panes();
    let report = effect_report(&world.runner.op_fleet(&world.request()));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["intent"]["observation"]["note"], "session-hosted");
    let lane = &report["lane"];
    assert_eq!(lane["status"], "running", "{lane}");
    assert_eq!(lane["viewer"], true, "{lane}");
    assert_eq!(lane["mail_root"], world.host(), "{lane}");
    assert!(lane["launch"]["pane"].is_null(), "{lane}");
    assert!(lane["window"].is_null(), "{lane}");
    assert!(
        world.runner.fleet()["tmux"]["session"].is_null(),
        "{}",
        world.runner.fleet()
    );
    assert_eq!(server.panes(), panes_before, "no window opened");
    let verbs = world.verbs();
    assert!(
        !verbs.iter().any(|v| v.starts_with("viewer-prefix ")),
        "{verbs:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&tmux_log).unwrap_or_default(),
        "",
        "tmux was called"
    );

    let status = "status --item KEN-2134 --harness claude";
    let from = verbs.len();
    let read = verbs.iter().filter(|v| *v == status).count();
    answers[format!("{status}#{}", read + 1)] = json!({"stdout": "running\n"});
    for nth in read + 2..read + 12 {
        answers[format!("{status}#{nth}")] = json!({"stdout": "exited\n"});
    }
    answers["capture --item KEN-2134"] =
        json!({"stdout": "❯ do the thing\n✻ Working… (esc to interrupt)\n"});
    world.plant_detached("exec true", answers);
    let closed = effect_report(&world.runner.op_fleet(&json!({
        "op": "close-owned-resources", "item": "KEN-2134",
        "no_landing": {"reason": "model-switch", "source": "overseer", "interrupt": true},
    })));
    let verbs = world.verbs()[from..].to_vec();
    assert_eq!(
        closed["intent"]["outcome"], "confirmed",
        "{closed}\n{verbs:?}"
    );
    assert_eq!(
        closed["intent"]["observation"]["host_stop"], "stopped processes=1",
        "{closed}"
    );
    assert!(
        verbs
            .iter()
            .any(|v| v == "stop --item KEN-2134 --harness claude"),
        "{verbs:?}"
    );
    assert_eq!(closed["lane"]["status"], "stopped", "{closed}");
    assert_eq!(
        std::fs::read_to_string(&tmux_log).unwrap_or_default(),
        "",
        "tmux was called by the close"
    );
}

/// The provider's `viewer-prefix` answers as the released launcher read
/// them, after the harness is confirmed: exit 2 is a provider with no
/// viewer, the window opened with no option; any other status fails the
/// launch `host-viewer-failed` with the provider's refusal line, the last
/// stderr line carrying `fix=`, and an empty answer or one of two lines
/// fails it `host-viewer-invalid`, each through the provider's stop with no
/// window left. A window whose `new-window` printed it and then failed (an
/// `after-new-window` hook that fails) is closed before the stop, and the
/// launch fails.
#[test]
fn a_pane_verb_viewer_prefix_answers_as_the_release_did() {
    let hook_fails = "set-hook -g after-new-window 'run-shell \"exit 1\"'\n";
    let cases = [
        ("no viewer verb", json!({"exit": 2}), None, None),
        (
            "refused",
            json!({"exit": 1, "stderr": "lane-host-fixture: viewer-window-pending item=KEN-2134\nlane-host-fixture: viewer-refused item=KEN-2134 fix=retry-viewer\n"}),
            None,
            Some(
                "host-viewer-failed item=KEN-2134 exit=1 lane-host-fixture: viewer-refused item=KEN-2134 fix=retry-viewer",
            ),
        ),
        (
            "empty",
            json!({"stdout": "\n"}),
            None,
            Some("host-viewer-invalid item=KEN-2134"),
        ),
        (
            "two lines",
            json!({"stdout": "fleet-broker attach\nKEN-2134\n"}),
            None,
            Some("host-viewer-invalid item=KEN-2134"),
        ),
        (
            "window hook failed",
            json!({"stdout": format!("{VIEWER_LINE}\n")}),
            Some(hook_fails),
            Some("viewer-window-failed item=KEN-2134 cause=tmux-refused"),
        ),
    ];
    for (case, viewer, config, cause) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = match config {
            Some(text) => {
                let path = dir.path().join("tmux.conf");
                std::fs::write(&path, text).unwrap();
                Server::start_with_config(dir.path(), "fleet", &path)
            }
            None => Server::start(dir.path(), "fleet"),
        };
        let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
        let world = HostedLaunch::new(&server, dir.path(), record);
        world.plant_detached(
            "exec true",
            json!({"viewer-prefix --item KEN-2134": viewer}),
        );
        let panes_before = server.panes();
        let report = effect_report(&world.runner.op_fleet(&world.request()));
        let verbs = world.verbs();
        let opened = new_panes(&server, &panes_before);
        match cause {
            None => {
                assert_eq!(report["intent"]["outcome"], "confirmed", "{case}: {report}");
                assert_eq!(opened.len(), 1, "{case}: {opened:?}");
                assert_eq!(
                    window_option(&server, &opened[0], "@lane-viewer-command"),
                    "",
                    "{case}: no option set"
                );
                assert!(
                    !verbs.iter().any(|v| v.starts_with("stop ")),
                    "{case}: {verbs:?}"
                );
            }
            Some(cause) => {
                assert_eq!(report["intent"]["outcome"], "failed", "{case}: {report}");
                assert!(
                    report["intent"]["observation"]["cause"]
                        .as_str()
                        .is_some_and(|c| c.starts_with(cause)),
                    "{case}: {report}"
                );
                assert_eq!(
                    verbs.last().map(String::as_str),
                    Some("stop --item KEN-2134 --harness claude"),
                    "{case}: {verbs:?}"
                );
                assert!(opened.is_empty(), "{case}: no window left: {opened:?}");
                assert_eq!(report["lane"]["status"], "stopped", "{case}");
            }
        }
    }
}

/// From the exec on, a launch that fails asks the provider to stop the
/// harness its prefix may have started, then fails with its cause: a prefix
/// that refused, a harness read exited, a capture that failed, and a
/// harness never read up within the launch bound.
#[test]
fn a_pane_verb_launch_that_fails_after_its_exec_stops_through_its_provider() {
    const STATUS: &str = "status --item KEN-2134 --harness claude";
    const CAPTURE: &str = "capture --item KEN-2134";
    let timeout_verify_secs = 3;
    let screen = |read| {
        (1..=15)
            .map(|row| format!("read {read}: starting {row}"))
            .collect::<Vec<_>>()
    };
    let captures = (1..=confirm_secs(timeout_verify_secs) + 1)
        .map(|read| {
            (
                format!("{CAPTURE}#{read}"),
                json!({"stdout": screen(read).join("\n")}),
            )
        })
        .collect();
    let cases = [
        (
            "prefix refused",
            "sh -c 'exit 3'",
            json!({}),
            "host-exec-failed ssh exit=3",
        ),
        (
            "harness exited",
            "exec true",
            json!({"status --item KEN-2134 --harness claude": {"stdout": "exited\n"}}),
            "host-harness-exited",
        ),
        (
            "capture failed",
            "exec true",
            json!({"capture --item KEN-2134": {"exit": 1}}),
            "host-capture-failed item=KEN-2134",
        ),
        (
            "never up",
            "exec true",
            Value::Object(captures),
            "host-harness-unconfirmed",
        ),
    ];
    for (case, prefix, more, cause) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
        let mut world = HostedLaunch::new(&server, dir.path(), record);
        world.runner.verify = Some(if case == "never up" {
            timeout_verify_secs
        } else {
            1
        });
        world.plant_detached(prefix, more);
        let report = effect_report(&world.runner.op_fleet(&world.request()));
        assert_eq!(report["intent"]["outcome"], "failed", "{case}: {report}");
        let observation = &report["intent"]["observation"];
        assert!(
            observation["cause"]
                .as_str()
                .is_some_and(|c| c.starts_with(cause)),
            "{case}: {report}"
        );
        let verbs = world.verbs();
        assert_eq!(
            verbs.last().map(String::as_str),
            Some("stop --item KEN-2134 --harness claude"),
            "{case}: {verbs:?}"
        );
        if case == "never up" {
            let reads: Vec<_> = verbs
                .iter()
                .map(String::as_str)
                .filter(|verb| matches!(*verb, STATUS | CAPTURE))
                .collect();
            let mut pairs = reads.chunks_exact(2);
            let final_read = u64::try_from(pairs.len()).unwrap();
            assert!(
                final_read >= 2
                    && pairs.remainder().is_empty()
                    && pairs.all(|pair| pair == [STATUS, CAPTURE]),
                "{case}: {verbs:?}"
            );
            assert_eq!(
                observation["screen_tail"],
                json!(screen(final_read)[3..]),
                "{report}"
            );
        } else {
            assert!(observation.get("screen_tail").is_none(), "{case}: {report}");
        }
        assert_eq!(report["lane"]["status"], "stopped", "{case}");
        assert_eq!(report["lane"]["sandbox"], "standing", "{case}");
        // A harness may have run: the record keeps its pending root and no
        // mark that no session ran, so its close reads the box.
        let record = &world.runner.fleet()["lanes"][0];
        assert!(!record["mail_root"].is_null(), "{case}: {record}");
        assert!(record.get("unstarted").is_none(), "{case}: {record}");
    }
}

/// A stop that gives no answer after a failed exec may leave the harness
/// running: the launch is held at its exec, the lane `preparing` with its
/// slot kept, and the next launch request meets the held launch and creates
/// nothing.
#[test]
fn a_pane_verb_launch_whose_stop_is_unanswered_holds_its_slot() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
    let world = HostedLaunch::new(&server, dir.path(), record);
    world.plant_detached(
        "exec true",
        json!({
            "capture --item KEN-2134": {"exit": 1},
            "stop --item KEN-2134 --harness claude": {"exit": 255},
        }),
    );
    let report = effect_report(&world.runner.op_fleet(&world.request()));
    assert_eq!(
        report["intent"]["observation"]["note"], "host-exec-unknown",
        "{report}"
    );
    assert_eq!(world.runner.fleet()["lanes"][0]["status"], "preparing");
    let held = reply(&world.runner.op_fleet(&world.request()));
    assert_eq!(held["ok"], true, "{held}");
    assert_eq!(world.runner.fleet()["lanes"][0]["status"], "preparing");
    let creates = world
        .verbs()
        .iter()
        .filter(|v| v.starts_with("create "))
        .count();
    assert_eq!(
        creates,
        1,
        "the held launch asks no create: {:?}",
        world.verbs()
    );
}

/// A launch whose process ends inside the exec leaves the `host-exec` phase
/// it recorded before it: the reconcile holds the launch, the lane
/// `preparing`, since the prefix may have started the harness.
#[test]
fn a_pane_verb_launch_cut_after_its_exec_is_held_by_the_reconcile() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
    let world = HostedLaunch::new(&server, dir.path(), record);
    // The client's parent is the launch's own process.
    world.plant_detached("kill -KILL $PPID; exec true", json!({}));
    let ended = world.runner.op_fleet(&world.request());
    assert!(!ended.status.success(), "the asking op ended");
    let reconciled = world.runner.reconcile_one();
    assert_ne!(reconciled["intent"]["outcome"], "failed", "{reconciled}");
    assert_eq!(
        reconciled["intent"]["observation"]["note"], "host-exec-unknown",
        "{reconciled}"
    );
    assert_eq!(world.runner.fleet()["lanes"][0]["status"], "preparing");
}

/// The record the launch writes for a provider that owns the harness's
/// session is the one its readers take, whatever its viewer window shows:
/// with that window respawned, as Fleet's hook does while a person watches,
/// into a process named for the harness at an idle composer, `lane status`
/// reads the lane through the provider's `status` and `capture` (working),
/// and the close of its completed item stops the harness through the
/// provider's `stop`, reads it exited there, closes the sandbox, ends the
/// record and closes the viewer window, reading nothing in it as the
/// harness (`stop: window-only`).
#[test]
fn a_pane_verb_lane_launched_is_read_and_closed_through_its_provider() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
    let mut world = HostedLaunch::new(&server, dir.path(), record);
    let state = world.runner.state_dir().to_path_buf();
    std::os::unix::fs::symlink(
        fixtures().join("linear-fixture/linear.sh"),
        state.join("linear.sh"),
    )
    .unwrap();
    std::fs::write(
        state.join("linear.json"),
        json!({
            "issues bulk-get": {"body": {"issues": {"nodes": [
                {"identifier": "KEN-2134", "state": {"type": "completed"}, "description": "", "children": {"nodes": []}}
            ]}}},
            "graphql BoxItem": {"body": {"issue": {"description": "", "state": {"name": "Done", "type": "completed"}}}},
        })
        .to_string(),
    )
    .unwrap();
    world.runner.env.push((
        "OVERSEE_WATCH_TRACKER".to_owned(),
        state.join("linear.sh").display().to_string(),
    ));
    world
        .runner
        .env
        .push(("ORCH_LANE_CLOSE_SECS".to_owned(), "1".to_owned()));
    // The fourth status read is the close's first after its stop; the
    // second capture is `lane status`'s. The lane's mailbox on its host is
    // empty: each of its files is absent there, the host answering.
    let mut answers = json!({
        "status --item KEN-2134 --harness claude#4": {"stdout": "exited\n"},
        "capture --item KEN-2134#2": {"stdout": "❯ do the thing\n✻ Working… (esc to interrupt)\n"},
        "close --item KEN-2134": {"stdout": "kept=none\n"},
        "list": {"stdout": ""},
    });
    for file in [
        "to-lane.jsonl",
        "to-overseer.jsonl",
        "to-lane.cursor",
        "to-lane.cursor.lock",
    ] {
        answers[format!(
            "cat --item KEN-2134 {}/tmp/lane-mail/KEN-2134/{file}",
            world.host()
        )] = json!({"exit": 2});
    }
    world.plant_detached("exec true", answers);
    let panes = server.panes();
    let launched = effect_report(&world.runner.op_fleet(&world.request()));
    assert_eq!(launched["intent"]["outcome"], "confirmed", "{launched}");
    let viewer = new_panes(&server, &panes);
    assert_eq!(viewer.len(), 1, "{viewer:?}");
    let viewer = viewer[0].clone();
    let claude = named_sleep(dir.path(), "claude");
    let respawned = tmux(
        &server.socket,
        &[
            "respawn-pane",
            "-k",
            "-t",
            &viewer,
            &format!("printf '❯\\302\\240\\n'; exec {} 600", claude.display()),
        ],
    );
    assert!(respawned.status.success(), "{}", stderr(&respawned));
    await_named(&server, &viewer, "claude");

    let read_from = world.verbs().len();
    let status = reply(&world.runner.run(&["lane", "status", "--item", "KEN-2134"]));
    assert_eq!(status["result"]["state"], "working", "{status}");
    let read = world.verbs()[read_from..].to_vec();
    assert_eq!(
        read[..3],
        [
            "capabilities".to_owned(),
            "status --item KEN-2134 --harness claude".to_owned(),
            "capture --item KEN-2134".to_owned(),
        ],
        "the watch's read through the provider: {read:?}"
    );
    assert!(
        read.contains(&format!(
            "cat --item KEN-2134 {}/tmp/items/KEN-2134/workflow-state-KEN-2134.json",
            world.host()
        )),
        "the lane's files read under the worktree the host named: {read:?}"
    );

    let closed = reply(
        &world
            .runner
            .op_fleet(&json!({"op": "close-lane", "item": "KEN-2134"})),
    );
    assert_eq!(closed["result"]["word"], "closed", "{closed}");
    assert_eq!(world.runner.fleet()["lanes"][0]["status"], "done");
    let verbs = world.verbs();
    let stop = verbs
        .iter()
        .position(|v| v == "stop --item KEN-2134 --harness claude")
        .unwrap_or_else(|| panic!("the provider's stop: {verbs:?}"));
    assert!(
        verbs[stop + 1..]
            .iter()
            .any(|v| v == "status --item KEN-2134 --harness claude")
            && verbs[stop + 1..]
                .iter()
                .any(|v| v == "close --item KEN-2134"),
        "read exited, then the sandbox closed: {verbs:?}"
    );
    let close = world.runner.fleet()["intents"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|i| i["op"] == "close-resources")
        .cloned()
        .unwrap_or_else(|| panic!("the close intent: {}", world.runner.fleet()));
    let observed = &close["observation"];
    assert_eq!(observed["stop"], "provider", "{close}");
    assert_eq!(observed["host_stop"], "stopped processes=1", "{close}");
    assert_eq!(observed["identity"], "none", "{close}");
    assert!(observed["pane"].is_null(), "{close}");
    assert_eq!(server.panes(), panes, "the viewer window closed");
}

/// A `pane=verb` lane whose provider reads its harness exited, its item not
/// terminal, is closed on its exit: the record's pane is its viewer's
/// window, which holds no harness, so the close is admitted on the
/// `exited` ground and its effect runs, never refused `lane-live`.
#[test]
fn an_exited_pane_verb_lane_holding_its_viewer_closes_on_its_exit() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
    let mut world = HostedLaunch::new(&server, dir.path(), record);
    world
        .runner
        .env
        .push(("ORCH_LANE_CLOSE_SECS".to_owned(), "1".to_owned()));
    world.plant_detached(
        "exec true",
        json!({
            "status --item KEN-2134 --harness claude#2": {"stdout": "exited\n"},
            "close --item KEN-2134": {"stdout": "kept=none\n"},
            "list": {"stdout": ""},
        }),
    );
    let launched = effect_report(&world.runner.op_fleet(&world.request()));
    assert_eq!(launched["intent"]["outcome"], "confirmed", "{launched}");
    assert_eq!(world.runner.fleet()["lanes"][0]["viewer"], true);
    let closed = reply(
        &world
            .runner
            .op_fleet(&json!({"op": "close-owned-resources", "item": "KEN-2134"})),
    );
    assert_eq!(closed["ok"], true, "{closed}");
    let close = world.runner.fleet()["intents"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|i| i["op"] == "close-resources")
        .cloned()
        .unwrap_or_else(|| panic!("the close's intent: {}", world.runner.fleet()));
    assert_eq!(close["close"]["ground"], "exited", "{close}");
}

/// A `pane=verb` lane's viewer window runs no harness, so the direct
/// `no-landing` close of a live one stops the hosted harness through its
/// provider: the lane reads `stopped` only once the provider's status reads
/// it exited after its stop; a status still running past the close bound
/// holds with the record as it was; an unanswered ask refuses with nothing
/// stopped; and the recovery close without `interrupt` refuses a working
/// harness `not-idle`, its idle proof read through the provider. A close
/// with no ground ends only a harness read gone: one the provider reads
/// running refuses `lane-live` with nothing stopped.
#[test]
fn a_direct_close_of_a_live_detached_viewer_stops_its_harness_through_its_provider() {
    struct Row {
        name: &'static str,
        /// The `no_landing` disposition's `interrupt`; `None` states no
        /// ground.
        interrupt: Option<bool>,
        exits: bool,
        working: bool,
        ask: bool,
        outcome: &'static str,
        observed: (&'static str, &'static str),
        stops: bool,
        stop_refusal: Option<&'static str>,
    }
    let rows = [
        Row {
            name: "stopped",
            interrupt: Some(true),
            exits: true,
            working: true,
            ask: false,
            outcome: "confirmed",
            observed: ("host_stop", "stopped processes=1"),
            stops: true,
            stop_refusal: None,
        },
        Row {
            name: "exit unanswered",
            interrupt: Some(true),
            exits: false,
            working: false,
            ask: false,
            outcome: "unconfirmed",
            observed: ("host_stop", "exit-timeout"),
            stops: true,
            stop_refusal: None,
        },
        Row {
            name: "provider refused stop",
            interrupt: Some(true),
            exits: false,
            working: false,
            ask: false,
            outcome: "unconfirmed",
            observed: ("host_stop", "stop-failed"),
            stops: true,
            stop_refusal: Some("stop-refused item=KEN-2134 fix=inspect-process-owner"),
        },
        Row {
            name: "ask unanswered",
            interrupt: Some(true),
            exits: true,
            working: false,
            ask: true,
            outcome: "failed",
            observed: ("cause", "ask-unanswered"),
            stops: false,
            stop_refusal: None,
        },
        Row {
            name: "recovery of a working harness",
            interrupt: Some(false),
            exits: true,
            working: true,
            ask: false,
            outcome: "failed",
            observed: ("cause", "not-idle"),
            stops: false,
            stop_refusal: None,
        },
        Row {
            name: "bare close of a live harness",
            interrupt: None,
            exits: true,
            working: false,
            ask: false,
            outcome: "failed",
            observed: ("cause", "lane-live"),
            stops: false,
            stop_refusal: None,
        },
    ];
    for row in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
        let mut world = HostedLaunch::new(&server, dir.path(), record);
        world
            .runner
            .env
            .push(("ORCH_LANE_CLOSE_SECS".to_owned(), "1".to_owned()));
        let mut answers = json!({});
        for file in [
            "to-lane.jsonl",
            "to-overseer.jsonl",
            "to-lane.cursor",
            "to-lane.cursor.lock",
        ] {
            answers[format!(
                "cat --item KEN-2134 {}/tmp/lane-mail/KEN-2134/{file}",
                world.host()
            )] = json!({"exit": 2});
        }
        if row.ask {
            // The lane's ask as its mailbox writes it, read back through the
            // provider from the lane's worktree on its host.
            let mail = dir.path().join("mail");
            std::fs::create_dir_all(&mail).unwrap();
            git_checkout(&mail);
            std::fs::write(mail.join("ask.txt"), "which base").unwrap();
            let out = program(lane_mail())
                .current_dir(&mail)
                .args(["ask", "--item", "KEN-2134", "--file"])
                .arg(mail.join("ask.txt"))
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", stderr(&out));
            for file in ["to-overseer.jsonl", "to-overseer.jsonl.numbering"] {
                let written = mail.join("tmp/lane-mail/KEN-2134").join(file);
                answers[format!(
                    "cat --item KEN-2134 {}/tmp/lane-mail/KEN-2134/{file}",
                    world.host()
                )] = match std::fs::read_to_string(written) {
                    Ok(text) => json!({"stdout": text}),
                    Err(_) => json!({"exit": 2}),
                };
            }
        }
        world.plant_detached("exec true", answers.clone());
        let panes = server.panes();
        let launched = effect_report(&world.runner.op_fleet(&world.request()));
        assert_eq!(
            launched["intent"]["outcome"], "confirmed",
            "{}: {launched}",
            row.name
        );
        assert_eq!(world.runner.fleet()["lanes"][0]["viewer"], true);
        let viewer = new_panes(&server, &panes);
        assert_eq!(viewer.len(), 1, "{}: {viewer:?}", row.name);

        // The harness reads running at the close's first read, then exited at
        // every read after the provider's stop where the row's provider
        // answers it.
        let status = "status --item KEN-2134 --harness claude";
        let from = world.verbs().len();
        let read = world.verbs().iter().filter(|v| *v == status).count();
        let mut answers = answers;
        answers[format!("{status}#{}", read + 1)] = json!({"stdout": "running\n"});
        if row.exits {
            for nth in read + 2..read + 12 {
                answers[format!("{status}#{nth}")] = json!({"stdout": "exited\n"});
            }
        }
        if row.working {
            answers["capture --item KEN-2134"] =
                json!({"stdout": "❯ do the thing\n✻ Working… (esc to interrupt)\n"});
        }
        if let Some(detail) = row.stop_refusal {
            answers["stop --item KEN-2134 --harness claude"] =
                json!({"exit": 5, "stderr": format!("{detail}\n")});
        }
        world.plant_detached("exec true", answers.clone());

        let mut request = json!({"op": "close-owned-resources", "item": "KEN-2134"});
        if let Some(interrupt) = row.interrupt {
            request["no_landing"] =
                json!({"reason": "model-switch", "source": "overseer", "interrupt": interrupt});
        }
        let out = world.runner.op_fleet(&request);
        let report = effect_report(&out);
        let verbs = world.verbs()[from..].to_vec();
        assert_eq!(
            report["intent"]["outcome"], row.outcome,
            "{}: {report}\n{verbs:?}",
            row.name
        );
        assert_eq!(
            report["intent"]["observation"][row.observed.0], row.observed.1,
            "{}: {report}\n{verbs:?}",
            row.name
        );
        let stop = verbs
            .iter()
            .position(|v| v == "stop --item KEN-2134 --harness claude");
        assert_eq!(stop.is_some(), row.stops, "{}: {verbs:?}", row.name);
        assert!(
            !verbs.iter().any(|v| v == "close --item KEN-2134"),
            "{}: the sandbox is the lane's still: {verbs:?}",
            row.name
        );
        if let Some(stop) = stop.filter(|_| row.stop_refusal.is_none()) {
            assert!(
                verbs[stop + 1..].iter().any(|v| v == status),
                "{}: the exit read after the stop: {verbs:?}",
                row.name
            );
        }
        if let Some(detail) = row.stop_refusal {
            let observation = &report["intent"]["observation"];
            assert_eq!(observation["status"], "5", "{report}");
            assert_eq!(observation["detail"], detail, "{report}");
            let reconciled = world.runner.reconcile_one();
            assert_eq!(
                reconciled["intent"]["outcome"], "unconfirmed",
                "{reconciled}"
            );
            let found = &reconciled["intent"]["observation"];
            for key in ["host_stop", "cause", "status", "detail"] {
                assert_eq!(found[key], observation[key], "{key}: {reconciled}");
            }

            let inbox = format!(
                "cat --item KEN-2134 {}/tmp/lane-mail/KEN-2134/to-lane.jsonl",
                world.host()
            );
            answers[&inbox] = json!({"exit": 1, "stderr": "mailbox-unreadable"});
            world.plant_detached("exec true", answers.clone());
            let blocked = effect_report(&world.runner.op_fleet(&request));
            let reconciled = world.runner.reconcile_one();
            for report in [&blocked, &reconciled] {
                assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
                let observation = &report["intent"]["observation"];
                assert_eq!(observation["cause"], "ask-check-failed", "{report}");
                assert_eq!(
                    observation["detail"], observation["close_failures"]["ask"]["detail"],
                    "{report}"
                );
                for key in ["host_stop", "status"] {
                    assert!(observation[key].is_null(), "{key}: {report}");
                }
                let stop = &observation["close_failures"]["stop"];
                assert_eq!(stop["status"], "5", "{report}");
                assert_eq!(stop["detail"], detail, "{report}");
            }
            answers[&inbox] = json!({"exit": 2});
            git_checkout(&world.host_path);
            let ask = world.hosted_mail(&["ask", "--item", "KEN-2134"]);
            let ask = ask.trim().strip_prefix("id=").unwrap();
            let outbox = "tmp/lane-mail/KEN-2134/to-overseer.jsonl";
            let read = format!("cat --item KEN-2134 {}/{outbox}", world.host());
            answers[&read] = json!({
                "stdout": std::fs::read_to_string(world.host_path.join(outbox)).unwrap()
            });
            let numbering = format!("{outbox}.numbering");
            answers[format!("{read}.numbering")] =
                match std::fs::read_to_string(world.host_path.join(numbering)) {
                    Ok(contents) => json!({"stdout": contents}),
                    Err(_) => json!({"exit": 2}),
                };
            world.plant_detached("exec true", answers.clone());
            let calls = world.verbs().len();
            let blocked = effect_report(&world.runner.op_fleet(&request));
            let found = &blocked["intent"]["observation"];
            assert_eq!(blocked["intent"]["outcome"], "unconfirmed", "{blocked}");
            assert_eq!(found["ask"], ask, "{blocked}");
            assert_eq!(found["cause"], "ask-unanswered", "{blocked}");
            assert!(found["status"].is_null(), "{blocked}");
            assert!(found["detail"].is_null(), "{blocked}");
            assert_eq!(found["close_failures"]["stop"]["status"], "5", "{blocked}");
            assert_eq!(
                found["close_failures"]["stop"]["detail"], detail,
                "{blocked}"
            );
            assert_eq!(
                found["close_failures"]["stop"]["cause"], "provider",
                "{blocked}"
            );
            let stop = "stop --item KEN-2134 --harness claude";
            assert!(
                !world.verbs()[calls..].iter().any(|verb| verb == stop),
                "{blocked}"
            );
            let reconciled = world.runner.reconcile_one();
            assert_eq!(
                reconciled["intent"]["observation"]["close_failures"], found["close_failures"],
                "{reconciled}"
            );

            // The next pending read has no unanswered ask. A different
            // provider refusal then holds the same intent.
            answers[&read] = json!({"exit": 2});
            let new_detail = "stop-refused item=KEN-2134 fix=repair-provider";
            answers[stop] = json!({"exit": 6, "stderr": new_detail});
            world.plant_detached("exec true", answers);
            let retry = effect_report(&world.runner.op_fleet(&request));
            let found = &retry["intent"]["observation"];
            assert_eq!(retry["intent"]["id"], blocked["intent"]["id"], "{retry}");
            assert_eq!(retry["intent"]["outcome"], "unconfirmed", "{retry}");
            assert_eq!(found["status"], "6", "{retry}");
            assert_eq!(found["detail"], new_detail, "{retry}");
            assert!(found["ask"].is_null(), "{retry}");
            assert!(found["close_failures"]["ask"].is_null(), "{retry}");
        }
        let confirmed = row.outcome == "confirmed";
        assert_eq!(
            world.runner.fleet()["lanes"][0]["status"],
            if confirmed { "stopped" } else { "running" },
            "{}: {}",
            row.name,
            world.runner.fleet()
        );
        assert_eq!(
            server.panes().len(),
            if confirmed {
                panes.len()
            } else {
                panes.len() + 1
            },
            "{}: the viewer closes only on a confirmed stop",
            row.name
        );
    }
}

#[test]
fn a_hosted_close_records_the_pane_and_why_idle_could_not_be_proved() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
    let world = HostedLaunch::new(&server, dir.path(), record);
    world.plant_detached("exec true", json!({}));
    let panes = server.panes();
    let launched = effect_report(&world.runner.op_fleet(&world.request()));
    assert_eq!(launched["intent"]["outcome"], "confirmed", "{launched}");
    let viewer = new_panes(&server, &panes);
    assert_eq!(viewer.len(), 1, "{viewer:?}");

    world.plant_detached(
        "exec true",
        json!({"capture --item KEN-2134": {"exit": 1, "stderr": "lane-host: ssh-failed"}}),
    );
    let closed = effect_report(&world.runner.op_fleet(&json!({
        "op": "close-owned-resources", "item": "KEN-2134",
        "no_landing": {"reason": "model-switch", "source": "overseer", "interrupt": false},
    })));
    let intent = &closed["intent"];
    let fleet = world.runner.fleet();
    let recorded = fleet["intents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["id"] == intent["id"])
        .expect("the close intent is recorded");
    assert_eq!(recorded["outcome"], "failed", "{recorded}");
    let observation = &recorded["observation"];
    assert_eq!(observation["cause"], "idle-unproved", "{observation}");
    assert_eq!(observation["pane"], viewer[0], "{observation}");
    assert_eq!(
        observation["pane_cause"],
        "capture-failed item=KEN-2134 capture exit=1 lane-host: ssh-failed",
        "{observation}"
    );
    assert_eq!(intent["observation"], *observation, "{closed}");
}

/// A second launch on the record the first left: the provider is asked to
/// reuse the worktree it holds, and the lane opens in the tree the first
/// launch's work stands in.
#[test]
fn a_hosted_relaunch_asks_the_provider_to_reuse_its_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::ssh(&server, dir.path());
    world.launched_and_retired();
    commit_files(&world.host_path, &[("item.txt", "item\n")]);
    let report = effect_report(&world.runner.op_fleet(&world.request()));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(
        world
            .calls()
            .iter()
            .any(|c| c.contains(" create ") && c.ends_with(" --relaunch")),
        "the standing record's worktree is reused: {:?}",
        world.calls()
    );
    // The shipped provider declares `park=none`: its sandbox never stops.
    let calls = world.calls();
    assert!(
        !calls.iter().any(|c| {
            c.contains(" stop-sandbox ") || c.ends_with(" list") || c.contains(" start ")
        }),
        "a park=none provider is asked neither check, list nor start: {calls:?}",
    );
    assert_eq!(report["lane"]["mail_root"], world.host(), "{report}");
    assert_eq!(
        std::fs::read_to_string(world.host_path.join("item.txt")).unwrap(),
        "item\n",
        "the first launch's work stands in the reused tree"
    );
    effect_report(&world.runner.op_fleet(&terminal_close("KEN-2134")));
}

/// A relaunch of a lane whose last pause is its park brings its stopped
/// sandbox back through the provider's start before `create --relaunch`;
/// a start the provider refuses, or answers without its `sandbox-started`
/// line, fails the launch with no create asked. A start that answers the
/// item unknown, a sandbox the provider no longer holds, creates a fresh
/// one: `create` with no `--relaunch`, the outcome naming the start's
/// answer and its route fresh for the sandbox absent.
#[test]
fn a_parked_hosted_relaunch_starts_its_sandbox_before_its_create() {
    for (case, start, outcome) in [
        (
            "started",
            json!({"stdout": "sandbox-started item=KEN-2134\n"}),
            "confirmed",
        ),
        ("refused", json!({"exit": 1}), "failed"),
        ("unparsed", json!({"stdout": "started\n"}), "failed"),
        (
            "item unknown",
            json!({"exit": 1, "stderr": "lane-host-daytona: item-unknown item=KEN-2134 fix=\"lane-host-daytona list\"\n"}),
            "confirmed",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
        let world = HostedLaunch::new(&server, dir.path(), record);
        world.pending_pull_open();
        let mut fleet = world.runner.fleet();
        let mut prior = lane("KEN-2134", "parked", &world.runner, Value::Null);
        prior["host"] = json!(world.provider());
        prior["kind"] = json!("ssh");
        prior["launched_at"] = json!("2026-01-29T15:20:00Z");
        prior["parked"] =
            json!({"repo": "o/r", "pr": 7, "head": "h2", "at": "2026-01-29T15:40:00Z"});
        fleet["lanes"] = json!([prior]);
        world.runner.write_fleet(&fleet);
        let account = world.runner.state_dir().display().to_string();
        let host = world.host();
        let mut answers: Value = serde_json::from_str(
            &std::fs::read_to_string(world.scripts.join("lane-host.json")).unwrap(),
        )
        .unwrap();
        let line = answers["capabilities"]["stdout"]
            .as_str()
            .unwrap()
            .to_owned();
        answers["capabilities"]["stdout"] = json!(line.replace("park=none", "park=verb"));
        answers["start --item KEN-2134"] = start;
        let created = json!({"stdout": format!("ssh-target=lane.example\tpath={host}\tremote-prefix=exec bash -c\n")});
        let create =
            format!("create --item KEN-2134 --repo o/r --harness claude --account {account}");
        answers[format!("{create} --relaunch")] = created.clone();
        if case == "item unknown" {
            answers[create.as_str()] = created;
        }
        std::fs::write(
            world.scripts.join("lane-host.json"),
            serde_json::to_string(&answers).unwrap(),
        )
        .unwrap();
        let report = effect_report(&world.runner.op_fleet(&world.request()));
        assert_eq!(report["intent"]["outcome"], outcome, "{case}: {report}");
        let calls = world.calls();
        let at = |verb: &str| {
            calls
                .iter()
                .position(|c| c.contains(&format!(" {verb} --item KEN-2134")))
        };
        assert!(at("start").is_some(), "{case}: {calls:?}");
        let fresh = calls
            .iter()
            .any(|c| c.contains(" create --item KEN-2134") && !c.ends_with(" --relaunch"));
        assert_eq!(fresh, case == "item unknown", "{case}: {calls:?}");
        let observation = &report["intent"]["observation"];
        match outcome {
            "confirmed" => {
                assert!(at("start") < at("create"), "{case}: {calls:?}");
                if case == "item unknown" {
                    assert_eq!(
                        (
                            &observation["host_start"],
                            &observation["route"],
                            &observation["route_cause"]
                        ),
                        (
                            &json!("item-unknown"),
                            &json!("fresh"),
                            &json!("sandbox-absent")
                        ),
                        "{case}: {report}"
                    );
                } else {
                    assert_eq!(observation["host_start"], Value::Null, "{case}: {report}");
                }
            }
            _ => {
                assert_eq!(at("create"), None, "{case}: no create: {calls:?}");
                assert!(
                    report["intent"]["observation"]["cause"]
                        .as_str()
                        .is_some_and(|c| c.starts_with("host-start-failed ")),
                    "{case}: {report}"
                );
                if case == "refused" {
                    assert_eq!(
                        report["intent"]["observation"]["cause"],
                        "host-start-failed start exit=1 stderr=empty",
                        "{case}: a start refused with no stderr says so"
                    );
                }
            }
        }
        effect_report(&world.runner.op_fleet(&terminal_close("KEN-2134")));
    }
}

/// A lane that handed off is closed on the `no_landing` ground, which keeps
/// its sandbox, then relaunched over its record. On a `park=verb` provider,
/// where its list still names the sandbox, its start takes it up before
/// `create --relaunch`, which the provider refuses as another session's
/// (`item-owned`) over a standing sandbox no start took up. A list naming
/// none asks no start, and a list that fails refuses with nothing asked of
/// the sandbox. The `park=none` relaunch is
/// `a_hosted_relaunch_asks_the_provider_to_reuse_its_worktree`.
#[test]
fn a_relaunch_after_a_no_landing_close_starts_the_standing_sandbox_before_its_create() {
    struct Row {
        name: &'static str,
        list: Value,
        outcome: &'static str,
        starts: bool,
        creates: bool,
    }
    let rows = [
        Row {
            name: "standing",
            list: json!({"stdout": "o/r/KEN-2134\tstarted\t3m\tlane-o-r-ken-2134\n"}),
            outcome: "confirmed",
            starts: true,
            creates: true,
        },
        Row {
            name: "gone",
            list: json!({"stdout": ""}),
            outcome: "confirmed",
            starts: false,
            creates: true,
        },
        Row {
            name: "list failed",
            list: json!({"exit": 1, "stderr": "lane-host-fixture: list-failed\n"}),
            outcome: "failed",
            starts: false,
            creates: false,
        },
    ];
    for row in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
        let mut world = HostedLaunch::new(&server, dir.path(), record);
        world
            .runner
            .env
            .push(("ORCH_LANE_CLOSE_SECS".to_owned(), "1".to_owned()));
        let mut answers = json!({
            "capabilities": {"stdout": DETACHED_CAPABILITIES.replace("park=none", "park=verb")},
        });
        for file in [
            "to-lane.jsonl",
            "to-overseer.jsonl",
            "to-lane.cursor",
            "to-lane.cursor.lock",
        ] {
            answers[format!(
                "cat --item KEN-2134 {}/tmp/lane-mail/KEN-2134/{file}",
                world.host()
            )] = json!({"exit": 2});
        }
        world.plant_detached("exec true", answers.clone());
        let launched = effect_report(&world.runner.op_fleet(&world.request()));
        assert_eq!(
            launched["intent"]["outcome"], "confirmed",
            "{}: {launched}",
            row.name
        );

        // The recovery close: the harness reads exited after the provider's
        // stop, and the sandbox is kept.
        let status = "status --item KEN-2134 --harness claude";
        let reads = |world: &HostedLaunch| world.verbs().iter().filter(|v| *v == status).count();
        let read = reads(&world);
        answers[format!("{status}#{}", read + 1)] = json!({"stdout": "running\n"});
        for nth in read + 2..read + 12 {
            answers[format!("{status}#{nth}")] = json!({"stdout": "exited\n"});
        }
        world.plant_detached("exec true", answers.clone());
        let closed = effect_report(&world.runner.op_fleet(&json!({
            "op": "close-owned-resources",
            "item": "KEN-2134",
            "no_landing": {"reason": "handoff", "source": "overseer", "interrupt": true},
        })));
        assert_eq!(
            closed["intent"]["outcome"], "confirmed",
            "{}: {closed}",
            row.name
        );
        assert_eq!(
            world.runner.fleet()["lanes"][0]["sandbox"],
            "standing",
            "{}",
            row.name
        );

        // The relaunch over the kept sandbox.
        let from = world.verbs().len();
        let read = reads(&world);
        for nth in read + 1..read + 12 {
            answers[format!("{status}#{nth}")] = json!({"stdout": "running\n"});
        }
        let account = world.runner.state_dir().display().to_string();
        let created = json!({
            "stdout": format!("ssh-target=lane.example\tpath={}\tremote-prefix=exec true\n", world.host())
        });
        answers[format!(
            "create --item KEN-2134 --repo o/r --harness claude --account {account} --relaunch"
        )] = json!({
            "after": "start --item KEN-2134",
            "unmet": {"exit": 75},
            "stdout": created["stdout"],
        });
        if !row.starts {
            answers[format!(
                "create --item KEN-2134 --repo o/r --harness claude --account {account} --relaunch"
            )] = created;
        }
        answers["list"] = row.list;
        answers["start --item KEN-2134"] = json!({"stdout": "sandbox-started item=KEN-2134\n"});
        answers["cat --item KEN-2134 /srv/clone/.git/lane-mail/ken-2134"] =
            json!({"stdout": format!("{}\n", world.host())});
        world.plant_detached("exec true", answers);
        let report = effect_report(&world.runner.op_fleet(&world.request()));
        let verbs = world.verbs()[from..].to_vec();
        assert_eq!(
            report["intent"]["outcome"], row.outcome,
            "{}: {report}\n{verbs:?}",
            row.name
        );
        let at = |verb: &str| verbs.iter().position(|v| v.starts_with(verb));
        assert!(at("list").is_some(), "{}: {verbs:?}", row.name);
        assert_eq!(
            at("start ").is_some(),
            row.starts,
            "{}: {verbs:?}",
            row.name
        );
        assert_eq!(
            at("create ").is_some(),
            row.creates,
            "{}: {verbs:?}",
            row.name
        );
        if row.starts {
            assert!(at("start ") < at("create "), "{}: {verbs:?}", row.name);
        }
        if !row.creates {
            assert!(
                report["intent"]["observation"]["cause"]
                    .as_str()
                    .is_some_and(|c| c.starts_with("host-list-failed ")),
                "{}: {report}",
                row.name
            );
            assert_eq!(
                world.runner.fleet()["lanes"][0]["sandbox"],
                "standing",
                "{}: the kept sandbox still holds its slot",
                row.name
            );
        }
    }
}

/// A failed host call's cause is the provider's refusal: the last stderr
/// line carrying `fix=`, else its first line, never a notice printed before
/// or after a `fix=` refusal, and `stderr=empty` where the provider printed
/// nothing.
#[test]
fn a_failed_host_create_records_the_provider_s_refusal_line() {
    let notices = "lane-host-fixture: gh-token-rotated lane=lane-ken-2134 source=app\n\
                   lane-host-fixture: credit-low balance=3\n";
    let refusal = "lane-host-fixture: create-preparation-failed item=KEN-2134 fix=retry-create";
    for (case, stderr, line) in [
        ("refusal last", format!("{notices}{refusal}\n"), refusal),
        (
            "refusal before a trailing notice",
            format!("{notices}{refusal}\nlane-host-fixture: cleanup-done\n"),
            refusal,
        ),
        (
            "no fix= line",
            notices.to_owned(),
            "lane-host-fixture: gh-token-rotated lane=lane-ken-2134 source=app",
        ),
        ("stderr empty", String::new(), "stderr=empty"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
        let world = HostedLaunch::new(&server, dir.path(), record);
        let account = world.runner.state_dir().display().to_string();
        let path = world.scripts.join("lane-host.json");
        let mut answers: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        answers
            [format!("create --item KEN-2134 --repo o/r --harness claude --account {account}")] =
            json!({"exit": 1, "stderr": stderr});
        std::fs::write(&path, serde_json::to_string(&answers).unwrap()).unwrap();
        let report = effect_report(&world.runner.op_fleet(&world.request()));
        assert_eq!(report["intent"]["outcome"], "failed", "{case}: {report}");
        assert_eq!(
            report["intent"]["observation"]["cause"],
            format!("host-create-failed create exit=1 {line}"),
            "{case}: {report}"
        );
    }
}

/// The refusal of the shipped ssh provider's failed step after its sync-base
/// step is the cause a failed relaunch records, not the sync output printed
/// before it: a clone whose lane-marker is not executable fails the relaunch
/// `host-create-failed` naming the provider's own `marker-script-missing`
/// and the marker's path, and one whose agent-runtime setup refuses with its
/// keyed line, which carries no `fix=`, names that line.
#[test]
fn a_shipped_ssh_relaunch_records_the_failed_step_s_refusal_over_its_sync_output() {
    use std::os::unix::fs::PermissionsExt;
    let marker = ".agents/skills/orch/scripts/lane-marker";
    let setup = ".agents/skills/agent-runtime/scripts/setup";
    for case in ["marker", "setup"] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let world = HostedLaunch::ssh(&server, dir.path());
        world.launched_and_retired();
        let clone = world.clone();
        // The sync-base step refuses a tracked change, so the clone reads
        // past each planted one.
        let refusal = if case == "marker" {
            git(&clone, &["config", "core.fileMode", "false"]);
            std::fs::set_permissions(clone.join(marker), std::fs::Permissions::from_mode(0o644))
                .unwrap();
            format!(
                "lane-host-ssh: marker-script-missing path={}",
                clone.join(marker).display()
            )
        } else {
            git(&clone, &["update-index", "--skip-worktree", setup]);
            std::fs::write(
                clone.join(setup),
                "#!/bin/sh\nprintf 'agent-runtime-setup: build-failed status=101 key=k\\n' >&2\nexit 1\n",
            )
            .unwrap();
            "agent-runtime-setup: build-failed status=101 key=k".to_owned()
        };
        let report = effect_report(&world.runner.op_fleet(&world.request()));
        assert_eq!(report["intent"]["outcome"], "failed", "{case}: {report}");
        let cause = format!(
            "host-create-failed create exit=1 lane-host-ssh: remote-failed target=lane.example exit=1 cause={refusal} fix="
        );
        assert!(
            report["intent"]["observation"]["cause"]
                .as_str()
                .is_some_and(|recorded| recorded.starts_with(&cause)),
            "{case}: {report}"
        );
        effect_report(&world.runner.op_fleet(&terminal_close("KEN-2134")));
    }
}

/// A parked relaunch stopped part way keeps its slot until a close confirms
/// its sandbox gone: one whose provider started the sandbox and then
/// refused the create fails with the record `stopped`, the sandbox noted
/// standing and the account still charged; its close asks the provider's
/// close, confirmed by `list`, and releases the charge. One whose process
/// ended inside the start leaves the `host-start` phase it recorded before
/// it, which the reconcile holds: the lane stays `preparing`.
#[test]
fn a_part_way_hosted_relaunch_keeps_its_slot_until_a_close_confirms_its_sandbox_gone() {
    use orch_runtime::watch::hosted::{self, Answer};

    for case in ["started, its create refused", "cut inside its start"] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
        let world = HostedLaunch::new(&server, dir.path(), record);
        world.pending_pull_open();
        let mut fleet = world.runner.fleet();
        let mut prior = lane("KEN-2134", "parked", &world.runner, Value::Null);
        prior["host"] = json!(world.provider());
        prior["kind"] = json!("ssh");
        prior["checkout"] = json!(world.runner.state_dir().display().to_string());
        prior["mail_root"] = json!(world.host());
        prior["mail_root_confirmed"] = json!(true);
        prior["launched_at"] = json!("2026-01-29T15:20:00Z");
        prior["parked"] =
            json!({"repo": "o/r", "pr": 7, "head": "h2", "at": "2026-01-29T15:40:00Z"});
        fleet["lanes"] = json!([prior]);
        world.runner.write_fleet(&fleet);
        let account = world.runner.state_dir().display().to_string();
        let canon = std::fs::canonicalize(world.runner.state_dir())
            .unwrap()
            .display()
            .to_string();
        let mut answers: Value = serde_json::from_str(
            &std::fs::read_to_string(world.scripts.join("lane-host.json")).unwrap(),
        )
        .unwrap();
        // The provider is asked directly here, so its parent is the asker.
        answers["start --item KEN-2134"] = if case == "cut inside its start" {
            answers[format!("cat --item KEN-2134 {account}/tmp/lane-status-KEN-2134.md")] =
                json!({"stdout": "Step: start\n"});
            json!({"kill_ancestor": 1})
        } else {
            json!({"stdout": "sandbox-started item=KEN-2134\n"})
        };
        answers[format!(
            "create --item KEN-2134 --repo o/r --harness claude --account {account} --relaunch"
        )] = json!({"exit": 1, "stderr": "lane-host-ssh: create-failed item=KEN-2134\n"});
        answers["close --item KEN-2134"] = json!({"stdout": "kept=none\n"});
        answers["list"] = json!({"stdout": ""});
        std::fs::write(
            world.scripts.join("lane-host.json"),
            serde_json::to_string(&answers).unwrap(),
        )
        .unwrap();
        let charges = || {
            reply(&world.runner.run(&["lane", "charges", "--fleet"]))["result"]["charges"].clone()
        };
        let lane_now = || world.runner.fleet()["lanes"][0].clone();
        if case == "cut inside its start" {
            let ended = world.runner.op_fleet(&world.request());
            assert!(!ended.status.success(), "{case}: the asking op ended");
            let reconciled = world.runner.reconcile_one();
            assert_ne!(
                reconciled["intent"]["outcome"], "failed",
                "{case}: {reconciled}"
            );
            assert_eq!(
                reconciled["intent"]["observation"]["note"], "host-start-unknown",
                "{case}: {reconciled}"
            );
            assert_eq!(lane_now()["status"], "preparing", "{case}");
            let replacement = serde_json::from_value(lane_now()).unwrap();
            assert_eq!(
                hosted::status_file(&world.scripts, &replacement),
                Answer::Unreadable {
                    cause: "root-pending".to_owned(),
                },
                "{case}"
            );
            assert_eq!(charges(), json!({ canon.clone(): 1 }), "{case}");
            continue;
        }
        let report = effect_report(&world.runner.op_fleet(&world.request()));
        assert_eq!(report["intent"]["outcome"], "failed", "{case}: {report}");
        assert_eq!(lane_now()["status"], "stopped", "{case}");
        assert_eq!(lane_now()["sandbox"], "standing", "{case}: {}", lane_now());
        assert_eq!(charges(), json!({ canon.clone(): 1 }), "{case}");
        let closed = effect_report(&world.runner.op_fleet(&terminal_close("KEN-2134")));
        assert_eq!(closed["intent"]["outcome"], "confirmed", "{case}: {closed}");
        assert!(
            world.calls().iter().any(|c| c.ends_with(" list")),
            "{case}: {:?}",
            world.calls()
        );
        assert!(
            lane_now().get("sandbox").is_none(),
            "{case}: {}",
            lane_now()
        );
        assert_eq!(charges(), json!({}), "{case}");
    }
}

/// A first hosted launch whose create the provider acknowledged (an
/// accepted create whose preparation then failed) closes with no box read
/// and the provider's close while the provider still lists the stopped
/// sandbox. Every other failed launch keeps its pending root: a create
/// refused outright, `item-owned` or `host-create-busy`, a launch that
/// failed before it asked any create, and any relaunch, whose
/// `create --relaunch` reuses the worktree the host holds. If the mailbox
/// read fails, the provider's list decides whether the close settles on
/// absence or refuses while a sandbox stands.
#[test]
fn a_full_close_after_a_refused_hosted_create_reads_a_box_only_where_a_session_ran() {
    const STOPPED: &str = "o/r/KEN-2134\tstopped\t-\tlane.example\n";
    const RUNNING: &str = "o/r/KEN-2134\trunning\t-\tlane.example\n";
    const OTHER: &str = "provider-b";
    /// How the close ends: teardown of an unstarted sandbox, proof of absence
    /// after a failed mailbox read, or refusal while the sandbox stands.
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Ends {
        Unread,
        ReadGone,
        Refused,
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Before {
        Nothing,
        Confirmed,
    }
    let refused = json!({"exit": 1, "stderr": "lane-host-ssh: create-failed item=KEN-2134\n"});
    let owned = json!({"exit": 75});
    let busy = json!({"exit": 75, "stderr": "lane-host-ssh: ownership-busy item=KEN-2134\n"});
    let mismatch =
        json!({"exit": 2, "stderr": "lane-host-ssh: repo-mismatch item=KEN-2134 repo=o/r\n"});
    // Each launch: the host it names, whether it drops its account, and its
    // create's answer (an accepted create's preparation fails at `wait`).
    let accepted = || Value::Null;
    let launch = |host: &'static str, account: bool, create: Value| (host, account, create);
    for (case, before, launches, list, ends) in [
        (
            "accepted create, its preparation failed, the stopped sandbox listed",
            Before::Nothing,
            vec![launch(PROVIDER, true, accepted())],
            STOPPED,
            Ends::Unread,
        ),
        (
            "a retry over an accepted create, accepted again",
            Before::Nothing,
            vec![
                launch(PROVIDER, true, accepted()),
                launch(PROVIDER, true, accepted()),
            ],
            STOPPED,
            Ends::Refused,
        ),
        (
            "create refused, no sandbox listed",
            Before::Nothing,
            vec![launch(PROVIDER, true, refused.clone())],
            "",
            Ends::ReadGone,
        ),
        (
            "create refused, a stopped sandbox listed",
            Before::Nothing,
            vec![launch(PROVIDER, true, refused.clone())],
            STOPPED,
            Ends::Refused,
        ),
        (
            "create refused item-owned",
            Before::Nothing,
            vec![launch(PROVIDER, true, owned)],
            RUNNING,
            Ends::Refused,
        ),
        (
            "create refused host-create-busy",
            Before::Nothing,
            vec![launch(PROVIDER, true, busy)],
            RUNNING,
            Ends::Refused,
        ),
        (
            "failed before any create",
            Before::Nothing,
            vec![launch(PROVIDER, false, Value::Null)],
            RUNNING,
            Ends::Refused,
        ),
        (
            "a retry on a replaced provider refused repo-mismatch",
            Before::Nothing,
            vec![
                launch(PROVIDER, true, accepted()),
                launch(OTHER, true, mismatch),
            ],
            RUNNING,
            Ends::Refused,
        ),
        (
            "relaunch after a confirmed launch",
            Before::Confirmed,
            vec![launch(PROVIDER, true, accepted())],
            STOPPED,
            Ends::Refused,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
        let world = HostedLaunch::new(&server, dir.path(), record);
        std::os::unix::fs::symlink(
            fixtures().join("lane-host").join("lane-host"),
            world.scripts.join(OTHER),
        )
        .unwrap();
        let account = world.runner.state_dir().display().to_string();
        let host = world.host();
        let fixture = world.scripts.join("lane-host.json");
        let answer = |set: &dyn Fn(&mut Value)| {
            let mut answers: Value =
                serde_json::from_str(&std::fs::read_to_string(&fixture).unwrap()).unwrap();
            set(&mut answers);
            std::fs::write(&fixture, serde_json::to_string(&answers).unwrap()).unwrap();
        };
        if before == Before::Confirmed {
            // A first launch's acknowledged create whose preparation failed
            // marks the record; a confirmed relaunch over it must not keep
            // the mark. Its harness then ends and the record stands
            // stopped, as a keep leaves it.
            let line = format!("ssh-target=lane.example\tpath={host}\tremote-prefix=exec bash -c");
            let first_create =
                format!("create --item KEN-2134 --repo o/r --harness claude --account {account}");
            answer(&|answers| {
                answers[first_create.as_str()] =
                    json!({"exit": 75, "stdout": format!("{line}\tstate=preparing\n")});
                answers[format!("{first_create} --relaunch")] =
                    json!({"stdout": format!("{line}\n")});
                answers["wait --item KEN-2134"] = json!({"exit": 1});
            });
            let first = effect_report(&world.runner.op_fleet(&world.request()));
            assert_eq!(first["intent"]["outcome"], "failed", "{case}: {first}");
            assert_eq!(
                world.runner.fleet()["lanes"][0]["unstarted"],
                true,
                "{case}"
            );
            let confirmed = effect_report(&world.runner.op_fleet(&world.request()));
            assert_eq!(
                confirmed["intent"]["outcome"], "confirmed",
                "{case}: {confirmed}"
            );
            let mut fleet = world.runner.fleet();
            reap(u32::try_from(fleet["lanes"][0]["launch"]["pid"].as_u64().unwrap()).unwrap());
            assert!(
                fleet["lanes"][0].get("unstarted").is_none(),
                "{case}: {fleet}"
            );
            fleet["lanes"][0]["status"] = json!("stopped");
            world.runner.write_fleet(&fleet);
        }
        answer(&|answers| {
            answers["wait --item KEN-2134"] =
                json!({"exit": 1, "stderr": "lane-host-ssh: wait-failed item=KEN-2134\n"});
            let capabilities = answers["capabilities"]["stdout"]
                .as_str()
                .unwrap()
                .trim_end();
            answers["capabilities"]["stdout"] =
                json!(format!("{capabilities}\tpreserve-branch=verb\n"));
            answers["close --item KEN-2134 --preserve-branch"] =
                json!({"stdout": "preserved=absent\nkept=none\n"});
            answers["list"] = json!({ "stdout": list });
        });
        for (n, (on, with_account, create)) in launches.iter().enumerate() {
            let relaunch = n > 0 || before == Before::Confirmed;
            let flag = if relaunch { " --relaunch" } else { "" };
            let key = format!(
                "{on} create --item KEN-2134 --repo o/r --harness claude --account {account}{flag}"
            );
            let create = if create.is_null() {
                json!({"exit": 75, "stdout": format!("ssh-target=lane.example\tpath={host}\tremote-prefix=exec bash -c\tstate=preparing\n")})
            } else {
                create.clone()
            };
            answer(&|answers| answers[key.as_str()] = create.clone());
            let mut request = world.request();
            request["host"] = json!(world.scripts.join(on).display().to_string());
            if !with_account {
                request.as_object_mut().unwrap().remove("account");
            }
            let launched = effect_report(&world.runner.op_fleet(&request));
            assert_eq!(
                launched["intent"]["outcome"], "failed",
                "{case}: {launched}"
            );
        }
        let fleet = world.runner.fleet();
        let failed = &fleet["lanes"][0];
        assert_eq!(failed["status"], "stopped", "{case}");
        // Only a sandbox the launch's own provider acknowledged empties the
        // pending root; every other failed launch keeps it for the box read.
        assert_eq!(
            failed["mail_root"].is_null(),
            ends == Ends::Unread,
            "{case}: {failed}"
        );
        let calls = world.calls().len();
        let closed = reply(
            &world
                .runner
                .op_fleet(&json!({"op": "close-lane", "item": "KEN-2134"})),
        );
        let provider_calls = world.calls();
        let close_calls = &provider_calls[calls..];
        let provider_closes: Vec<_> = close_calls
            .iter()
            .filter(|c| c.contains(" close --item KEN-2134"))
            .collect();
        match ends {
            Ends::Unread => {
                assert_eq!(closed["result"]["word"], "closed", "{case}: {closed}");
                assert_eq!(world.runner.fleet()["lanes"][0]["status"], "done", "{case}");
                assert_eq!(provider_closes.len(), 1, "{case}: {provider_calls:?}");
                assert!(
                    provider_closes[0].ends_with(" close --item KEN-2134 --preserve-branch"),
                    "{case}: {provider_calls:?}"
                );
            }
            Ends::ReadGone => {
                assert_eq!(closed["result"]["word"], "closed", "{case}: {closed}");
                assert_eq!(world.runner.fleet()["lanes"][0]["status"], "done", "{case}");
                assert_eq!(
                    closed["result"]["observation"]["host_close"], "closed=absent item=KEN-2134",
                    "{case}: {closed}"
                );
                assert!(
                    close_calls.iter().any(|call| call.ends_with(" list")),
                    "{case}: {close_calls:?}"
                );
                assert!(provider_closes.is_empty(), "{case}: {close_calls:?}");
            }
            Ends::Refused => {
                assert_eq!(
                    closed["refusal"]["key"], "mail-read-failed",
                    "{case}: {closed}"
                );
                assert_eq!(
                    world.runner.fleet()["lanes"][0]["status"],
                    "stopped",
                    "{case}"
                );
                assert!(provider_closes.is_empty(), "{case}: {provider_calls:?}");
            }
        }
    }
}

/// An accountless Claude lane runs under the operator's own config dir,
/// which the launch never writes a trust pair into: only a named account's
/// config is the launch's to prepare.
#[test]
fn an_accountless_claude_launch_writes_no_trust_pair_into_the_operator_s_home() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut request = launch_request("KEN-2148", runner.state_dir());
    request.as_object_mut().unwrap().remove("account");
    let home_word = home.display().to_string();
    let report = effect_report(&runner.op_fleet_env(&request, &[("HOME", home_word.as_str())]));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(
        std::fs::symlink_metadata(home.join(".claude")).is_err(),
        "nothing written under the operator's config dir: {report}"
    );
    effect_report(&runner.op_fleet(&terminal_close("KEN-2148")));
}

/// The `kendex` fixture first on a row's tools path, answering `hooks-off`
/// with `answer`; its calls are read back from `kendex.log` beside it.
fn plant_hooks_off(tools: &Path, answer: Value) {
    let link = tools.join("kendex");
    if std::fs::symlink_metadata(&link).is_err() {
        std::os::unix::fs::symlink(fixtures().join("kendex-hooks-off/kendex"), &link).unwrap();
    }
    std::fs::write(tools.join("hooks-off.json"), answer.to_string()).unwrap();
    let _ = std::fs::remove_file(tools.join("kendex.log"));
}

/// A Copilot stand-in at `path`: started as Copilot's SDK server
/// (`--headless`) it writes its `HOME` and `COPILOT_HOME` to `probed`, one a
/// line, and lists claude-opus-5.5 at one price at both tiers, so a launch's
/// model-list read decides the long tier for it, and gpt-6 dearer at the
/// long tier; started any other way it runs the `stub` fixture's `copilot`.
fn copilot_at_par(path: &Path, stub: &str, probed: &Path) {
    write_executable(
        path,
        format!(
            r#"#!/bin/bash
{model_list}exec '{stub}' "$@"
"#,
            model_list = copilot_at_par_model_list(Some(probed)),
            stub = fixtures().join(stub).join("copilot").display(),
        ),
    );
}

/// The three lane-mail hooks registered under `dir`.
fn plant_copilot_hooks(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    for name in ["lane-mail-check", "lane-mail-compact", "lane-mail-start"] {
        for ext in ["sh", "json"] {
            std::fs::write(dir.join(format!("{name}.{ext}")), "{}\n").unwrap();
        }
    }
}

/// A Copilot lane launches only where its turn-end, compaction and start
/// hooks run: registered in its worktree or its home, and switched off by
/// no settings layer, which `kendex hooks-off` judges. Each refusal comes
/// before any window.
#[test]
fn a_copilot_lane_launches_only_where_its_lane_mail_hooks_run() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-record");
    runner.verify = Some(1);
    runner.init_fleet();
    let tools = dir.path().join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    runner.tools = Some(tools.clone());
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let account = dir.path().join("copilot-account");
    std::fs::create_dir_all(&account).unwrap();
    // The lane's Copilot lists its model at one price at both tiers, so a
    // launch that opens starts on the long tier.
    let copilot = dir.path().join("copilot-bin").join("copilot");
    std::fs::create_dir_all(copilot.parent().unwrap()).unwrap();
    copilot_at_par(&copilot, "stub-record", &dir.path().join("model-list-read"));
    let binaries = format!("copilot={}", copilot.display());
    let home_word = home.display().to_string();
    let env = [
        ("AGENT_RUNTIME_HARNESS_BINARIES", binaries.as_str()),
        ("HOME", home_word.as_str()),
    ];
    let answer = |stdout: &str| json!({"stdout": stdout});
    let linked_settings = dir.path().join("shared-copilot-settings.json");
    let linked_contents = r#"{"enabledFeatureFlags":{"EXTENSIONS":true}}"#;
    type Case<'a> = (&'a str, Option<bool>, Value, Option<&'a str>);
    let cases: [Case; 8] = [
        (
            "KEN-2149",
            None,
            answer(r#"{"switched_off_by": null}"#),
            Some("no-context-hooks"),
        ),
        (
            "KEN-2150",
            Some(true),
            answer(r#"{"switched_off_by": "/x/.copilot/settings.json"}"#),
            Some("hooks-disabled file=/x/.copilot/settings.json"),
        ),
        (
            "KEN-2151",
            Some(false),
            json!({"exit": 2, "stderr": "kendex: settings unreadable\n"}),
            Some("hooks-unjudged exit=2"),
        ),
        (
            "KEN-2152",
            Some(true),
            answer("[]"),
            Some("hooks-unjudged exit=answer"),
        ),
        (
            "KEN-2153",
            Some(false),
            answer(r#"{"switched_off_by": null}"#),
            None,
        ),
        (
            "KEN-2154",
            None,
            answer(r#"{"switched_off_by": null}"#),
            Some("no-context-hooks"),
        ),
        (
            "KEN-2155",
            Some(true),
            answer(r#"{"switched_off_by": null}"#),
            None,
        ),
        (
            "KEN-2156",
            Some(false),
            answer(r#"{"switched_off_by": null}"#),
            None,
        ),
    ];
    for (item, in_worktree, kendex, refused) in cases {
        let worktree = dir.path().join(item);
        std::fs::create_dir_all(&worktree).unwrap();
        let init = program("git")
            .args(["-C", &worktree.display().to_string(), "init", "-q"])
            .output()
            .unwrap();
        assert!(init.status.success(), "{}", stderr(&init));
        fleet_origin(&[runner.state_dir(), &worktree]);
        let _ = std::fs::remove_dir_all(account.join("hooks"));
        let scope = match in_worktree {
            Some(true) => Some(worktree.join(".github/hooks")),
            Some(false) => Some(account.join("hooks")),
            None => None,
        };
        if let Some(scope) = &scope {
            plant_copilot_hooks(scope);
        }
        // One hook alone in the worktree is no scope the session runs.
        if item == "KEN-2154" {
            let half = worktree.join(".github/hooks");
            std::fs::create_dir_all(&half).unwrap();
            for ext in ["sh", "json"] {
                std::fs::write(half.join(format!("lane-mail-check.{ext}")), "{}\n").unwrap();
            }
        }
        // Both scopes hold the three: the worktree's registrations are the
        // ones judged.
        if item == "KEN-2155" {
            plant_copilot_hooks(&account.join("hooks"));
        }
        plant_hooks_off(&tools, kendex);
        let mut request = launch_request(item, &worktree);
        request["harness"] = json!("copilot");
        request["model"] = json!("claude-opus-5.5");
        request["account"] = json!(account.display().to_string());
        // No account named: the home is the one the launching environment
        // names in `COPILOT_HOME`.
        let account_word = account.display().to_string();
        let mut env = env.to_vec();
        if item == "KEN-2156" {
            request.as_object_mut().unwrap().remove("account");
            env.push(("COPILOT_HOME", account_word.as_str()));
            std::fs::write(&linked_settings, linked_contents).unwrap();
            let settings = account.join("settings.json");
            std::fs::remove_file(&settings).unwrap();
            std::os::unix::fs::symlink(&linked_settings, settings).unwrap();
        }
        let panes_before = server.panes().len();
        let report = effect_report(&runner.op_fleet_env(&request, &env));
        if item == "KEN-2156" {
            assert_eq!(
                report["intent"]["observation"]["copilot_screen_reader_seed_skipped"],
                "settings-symlink"
            );
            assert_eq!(
                std::fs::read_to_string(&linked_settings).unwrap(),
                linked_contents
            );
        }
        let calls = std::fs::read_to_string(tools.join("kendex.log")).unwrap_or_default();
        match refused {
            Some(reason) => {
                assert_eq!(report["intent"]["outcome"], "failed", "{item}: {report}");
                let cause = report["intent"]["observation"]["cause"]
                    .as_str()
                    .unwrap_or("");
                assert!(
                    cause.starts_with(&format!(
                        "unsupported-for-oversee harness=copilot reason={reason}"
                    )),
                    "{item}: {report}"
                );
                assert_eq!(server.panes().len(), panes_before, "{item}: no window");
            }
            None => {
                assert_ne!(report["intent"]["outcome"], "failed", "{item}: {report}");
                // The harness started in its window, on the long tier.
                let launched = launch_record_of(&worktree);
                let argv = launched["argv"].as_array().unwrap();
                assert!(
                    argv.windows(2)
                        .any(|w| w == [json!("--context"), json!("long_context")]),
                    "{item}: {launched}"
                );
                assert!(
                    report["intent"]["observation"]
                        .get("copilot_model_list_unavailable")
                        .is_none(),
                    "{item}: {report}"
                );
            }
        }
        match &scope {
            None => assert_eq!(calls, "", "{item}: no hooks, nothing to ask"),
            Some(scope) => {
                let documents: Vec<String> =
                    ["lane-mail-check", "lane-mail-compact", "lane-mail-start"]
                        .iter()
                        .map(|name| format!("--hook-document {}/{name}.json", scope.display()))
                        .collect();
                assert_eq!(
                    calls,
                    format!(
                        "hooks-off --copilot-home {} --project {} {}\n",
                        account.display(),
                        worktree.display(),
                        documents.join(" ")
                    ),
                    "{item}: the home, the worktree and the scope's registrations"
                );
            }
        }
    }
}

/// The record tells a reader whether a policy block can take allow-all from
/// the lane. Through the real `launch-lane`: a Copilot lane under the
/// bypass posture records `allow_all: true` and its line carries the grant;
/// one whose request narrows the permission records `false`, its line the
/// narrower word and no grant; a Claude lane records none.
#[test]
fn a_copilot_lanes_record_says_whether_its_line_grants_allow_all() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-record");
    runner.verify = Some(1);
    runner.init_fleet();
    let tools = dir.path().join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    runner.tools = Some(tools.clone());
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let account = dir.path().join("copilot-account");
    plant_copilot_hooks(&account.join("hooks"));
    plant_hooks_off(&tools, json!({"stdout": r#"{"switched_off_by": null}"#}));
    let binaries = format!(
        "copilot={}",
        fixtures().join("stub-record").join("copilot").display()
    );
    let home_word = home.display().to_string();
    let env = [
        ("AGENT_RUNTIME_HARNESS_BINARIES", binaries.as_str()),
        ("HOME", home_word.as_str()),
    ];
    for (item, permission, allow_all, grant) in [
        ("KEN-2157", None, true, "true"),
        ("KEN-2158", Some("--allow-all-tools"), false, ""),
    ] {
        let worktree = dir.path().join(item);
        std::fs::create_dir_all(&worktree).unwrap();
        let init = program("git")
            .args(["-C", &worktree.display().to_string(), "init", "-q"])
            .output()
            .unwrap();
        assert!(init.status.success(), "{}", stderr(&init));
        fleet_origin(&[runner.state_dir(), &worktree]);
        let mut request = launch_request(item, &worktree);
        request["harness"] = json!("copilot");
        request["account"] = json!(account.display().to_string());
        if let Some(permission) = permission {
            request["permission"] = json!(permission);
        }
        let report = effect_report(&runner.op_fleet_env(&request, &env));
        assert_ne!(report["intent"]["outcome"], "failed", "{item}: {report}");
        assert_eq!(report["lane"]["allow_all"], allow_all, "{item}: {report}");
        // The fixture answers the model-list read with no list: the lane
        // starts on Copilot's own tier and its observation says why.
        assert!(
            report["intent"]["observation"]["copilot_model_list_unavailable"].is_string(),
            "{item}: {report}"
        );
        let recorded = launch_record_of(&worktree);
        assert_eq!(
            recorded["env"]["COPILOT_ALLOW_ALL"], grant,
            "{item}: the grant on the line: {recorded}"
        );
        let argv = recorded["argv"].as_array().unwrap();
        assert!(!argv.contains(&json!("--context")), "{item}: {argv:?}");
        assert_eq!(
            argv.contains(&json!("--allow-all")),
            allow_all,
            "{item}: the bypass word on the line: {argv:?}"
        );
        assert_eq!(
            argv.contains(&json!("--allow-all-tools")),
            permission.is_some(),
            "{item}: the request's word on the line: {argv:?}"
        );
    }
    let report = effect_report(&runner.op_fleet(&launch_request("KEN-2159", runner.state_dir())));
    assert_ne!(report["intent"]["outcome"], "failed", "{report}");
    assert!(
        report["lane"].get("allow_all").is_some_and(Value::is_null),
        "a Claude lane records the field with no grant to judge: {}",
        report["lane"]
    );
    assert!(
        report["intent"]["observation"]
            .get("copilot_model_list_unavailable")
            .is_none(),
        "a Claude lane reads no Copilot list: {report}"
    );
}

/// Through the real launch over a harness that waits on Claude Code's
/// bypass-permissions confirmation until its config dir's settings.json
/// consents: a bypassed launch on a fresh account home, on one that already
/// consents, and on one that trusts the directory but never consented,
/// each opens at the composer with the consent standing and every other
/// key kept; a launch with a narrower grant writes no consent; a recorded
/// `false` refuses before any window.
#[test]
fn a_bypassed_claude_launch_records_the_accounts_bypass_consent_and_honours_a_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-bypass-gated");
    runner.init_fleet();
    let cwd = runner.state_dir().display().to_string();
    let home = |name: &str| {
        let home = dir.path().join(name);
        plant_credential(&home);
        home
    };
    let settings_of = |home: &Path| -> Option<Value> {
        std::fs::read_to_string(home.join("settings.json"))
            .ok()
            .map(|text| serde_json::from_str(&text).unwrap())
    };
    let launch = |item: &str, home: &Path, permission: Option<&str>| {
        let mut request = launch_request(item, runner.state_dir());
        request["account"] = json!(home.display().to_string());
        if let Some(permission) = permission {
            request["permission"] = json!(permission);
        }
        effect_report(&runner.op_fleet(&request))
    };
    let confirmed = |item: &str, report: &Value| {
        assert_eq!(report["intent"]["outcome"], "confirmed", "{item}: {report}");
        effect_report(&runner.op_fleet(&terminal_close(item)));
    };

    let fresh = home("fresh");
    let report = launch("KEN-2160", &fresh, None);
    confirmed("KEN-2160", &report);
    assert_eq!(report["intent"]["observation"]["trust"], "account-config");
    assert_eq!(
        settings_of(&fresh),
        Some(json!({"skipDangerousModePermissionPrompt": true}))
    );

    let prepared = home("prepared");
    let text = "{\"theme\": \"dark\", \"skipDangerousModePermissionPrompt\": true}\n";
    std::fs::write(prepared.join("settings.json"), text).unwrap();
    confirmed("KEN-2161", &launch("KEN-2161", &prepared, None));
    assert_eq!(
        std::fs::read_to_string(prepared.join("settings.json")).unwrap(),
        text,
        "a consent that stands is not written again"
    );

    let trusted = home("trusted");
    let mut projects = serde_json::Map::new();
    projects.insert(cwd, json!({"hasTrustDialogAccepted": true}));
    std::fs::write(
        trusted.join(".claude.json"),
        json!({"projects": projects}).to_string(),
    )
    .unwrap();
    std::fs::write(trusted.join("settings.json"), r#"{"theme": "dark"}"#).unwrap();
    let report = launch("KEN-2162", &trusted, None);
    confirmed("KEN-2162", &report);
    assert_eq!(report["intent"]["observation"]["trust"], "preapproved");
    assert_eq!(
        settings_of(&trusted),
        Some(json!({"theme": "dark", "skipDangerousModePermissionPrompt": true}))
    );

    let narrower = home("narrower");
    confirmed(
        "KEN-2163",
        &launch("KEN-2163", &narrower, Some("--permission-mode dontAsk")),
    );
    assert_eq!(
        settings_of(&narrower),
        None,
        "no bypass, no consent, and no settings made in a seat the lane cannot write"
    );

    let refusing = home("refusing");
    let text = r#"{"skipDangerousModePermissionPrompt": false}"#;
    std::fs::write(refusing.join("settings.json"), text).unwrap();
    let panes_before = server.panes().len();
    let report = launch("KEN-2164", &refusing, None);
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(report["intent"]["observation"]["cause"], "bypass-refused");
    assert_eq!(
        report["intent"]["observation"]["path"],
        refusing.join("settings.json").display().to_string()
    );
    assert_eq!(server.panes().len(), panes_before, "no window: {report}");
    assert_eq!(
        std::fs::read_to_string(refusing.join("settings.json")).unwrap(),
        text,
        "a recorded answer is honoured, never overwritten"
    );
}

/// Through the real hosted launch over the shipped ssh provider: a bypassed
/// Claude lane reads its host's Claude settings once `create` answered and
/// before any window, records the consent where it is absent with every
/// other key kept and reads it back, refuses a recorded `false` and a file
/// it cannot read, each naming the host; a launch with a narrower grant
/// reads nothing.
#[test]
fn a_bypassed_hosted_claude_lane_records_the_hosts_bypass_consent_and_honours_a_refusal() {
    let settings = ".claude/settings.json";
    let consent = json!({"skipDangerousModePermissionPrompt": true});
    let themed = json!({"theme": "dark", "skipDangerousModePermissionPrompt": true});
    let refused = r#"{"skipDangerousModePermissionPrompt": false}"#;
    // What stands at the host's settings path before the launch: absent,
    // a file's text, or a directory no `cat` reads.
    enum Standing<'a> {
        Absent,
        Text(&'a str),
        Unreadable,
    }
    type Case<'a> = (
        &'a str,
        Standing<'a>,
        Option<&'a str>,
        Result<Option<&'a Value>, &'a str>,
    );
    let cases: [Case; 5] = [
        ("absent", Standing::Absent, None, Ok(Some(&consent))),
        (
            "other keys",
            Standing::Text(r#"{"theme": "dark"}"#),
            None,
            Ok(Some(&themed)),
        ),
        (
            "refused",
            Standing::Text(refused),
            None,
            Err("bypass-refused harness=claude path=.claude/settings.json"),
        ),
        (
            "unreadable",
            Standing::Unreadable,
            None,
            Err("config-unreadable harness=claude path=.claude/settings.json cause="),
        ),
        (
            "narrower",
            Standing::Absent,
            Some("--permission-mode dontAsk"),
            Ok(None),
        ),
    ];
    for (case, standing, permission, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let world = HostedLaunch::ssh(&server, dir.path());
        let path = world.home().join(settings);
        std::fs::remove_file(&path).unwrap();
        let before = match standing {
            Standing::Absent => None,
            Standing::Text(text) => {
                std::fs::write(&path, text).unwrap();
                Some(text.to_owned())
            }
            Standing::Unreadable => {
                std::fs::create_dir(&path).unwrap();
                None
            }
        };
        let mut request = world.request();
        if let Some(permission) = permission {
            request["permission"] = json!(permission);
        }
        let panes_before = server.panes().len();
        let report = effect_report(&world.runner.op_fleet(&request));
        let calls = world.calls();
        let after = world.on_host(settings);
        match expected {
            Ok(written) => {
                assert_eq!(report["intent"]["outcome"], "confirmed", "{case}: {report}");
                assert_eq!(server.panes().len(), panes_before + 1, "{case}: one window");
                assert_eq!(
                    after.map(|bytes| serde_json::from_str::<Value>(&bytes).unwrap()),
                    written.cloned(),
                    "{case}: the consent put where it was absent, every other key kept: {calls:?}"
                );
                if permission.is_some() {
                    assert!(
                        !calls.iter().any(|c| c.ends_with(" .claude/settings.json")),
                        "{case}: a narrower grant reads no consent: {calls:?}"
                    );
                }
                effect_report(&world.runner.op_fleet(&terminal_close("KEN-2134")));
            }
            Err(cause) => {
                assert_eq!(report["intent"]["outcome"], "failed", "{case}: {report}");
                let observed = report["intent"]["observation"]["cause"]
                    .as_str()
                    .unwrap_or("");
                assert!(
                    observed.starts_with(cause)
                        && observed.ends_with(&format!(" host={}", world.provider())),
                    "{case}: {report}"
                );
                assert_eq!(server.panes().len(), panes_before, "{case}: no window");
                assert_eq!(after, before, "{case}: nothing put");
                assert!(
                    std::fs::metadata(world.tools.join("ssh.log")).is_err(),
                    "{case}: nothing dialled"
                );
            }
        }
    }
}

/// Through the real launch: a Codex lane and a Copilot lane whose harness
/// is up at its composer a second before it writes its session (Codex its
/// rollout, through the private launch home's link to the account's store;
/// Copilot its workspace, under the `--session-id` its launch fixed) bind
/// that session, never `session-unbound`.
#[test]
fn a_launch_binds_the_session_its_harness_writes_after_its_composer_is_up() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.verify = Some(10);
    runner.init_fleet();
    let tools = dir.path().join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    runner.tools = Some(tools.clone());
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let late = fixtures().join("stub-session-late");
    runner
        .env
        .push(("HOME".to_owned(), home.display().to_string()));
    runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!(
            "codex={},copilot={}",
            late.join("codex").display(),
            late.join("copilot").display()
        ),
    ));
    let copilot = dir.path().join("copilot-account");
    plant_copilot_hooks(&copilot.join("hooks"));
    plant_hooks_off(&tools, json!({"stdout": r#"{"switched_off_by": null}"#}));
    let codex = dir.path().join("codex-account");
    std::fs::create_dir_all(&codex).unwrap();
    let work = runner.state_dir().to_path_buf();
    for (item, harness, account) in [
        ("KEN-2165", "codex", &codex),
        ("KEN-2166", "copilot", &copilot),
    ] {
        let _ = std::fs::remove_file(work.join(".stub-session-id"));
        let mut request = launch_request(item, &work);
        request["harness"] = json!(harness);
        request["account"] = json!(account.display().to_string());
        let report = effect_report(&runner.op_fleet(&request));
        assert_eq!(report["intent"]["outcome"], "confirmed", "{item}: {report}");
        assert_eq!(
            report["intent"]["observation"].get("note"),
            None,
            "{item}: {report}"
        );
        let bound = report["lane"]["session_id"]
            .as_str()
            .expect("a bound session");
        if harness == "copilot" {
            // The launch fixed the id, so it binds before the stub writes.
            await_ready(
                &copilot
                    .join("session-state")
                    .join(bound)
                    .join("workspace.yaml"),
            );
        } else {
            let written = std::fs::read_to_string(work.join(".stub-session-id")).unwrap();
            assert_eq!(
                bound,
                written.trim_end(),
                "{item}: the session its harness wrote: {report}"
            );
        }
        effect_report(&runner.op_fleet(&terminal_close(item)));
    }
}

#[test]
fn a_refused_launch_keeps_the_dependencys_cause_as_detail_or_beside_the_refusals_own() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-record");
    runner.init_fleet();
    let copilot = format!(
        "copilot={}",
        fixtures().join("stub-confirm/copilot").display()
    );
    let copilot_env = [("AGENT_RUNTIME_HARNESS_BINARIES", copilot.as_str())];
    // Each home is refused by agent-runtime's trust preparation over its
    // planted file. A Claude config that is not JSON names the parser's cause
    // and no detail of its own. A Copilot home whose `EXTENSIONS` flag is off,
    // with no status line to fall back on, names its own detail word beside
    // the status line's cause. A `None` detail is the parser's text.
    type Case<'a> = (
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        Option<&'a str>,
        Option<&'a str>,
    );
    let cases: [Case; 2] = [
        (
            "KEN-2167",
            "claude",
            ".claude.json",
            "{not json",
            "config-unreadable",
            "path",
            None,
            None,
        ),
        (
            "KEN-2168",
            "copilot",
            "settings.json",
            r#"{"enabledFeatureFlags": {"EXTENSIONS": false}}"#,
            "no-context-reader",
            "file",
            Some("disabled"),
            Some("no-status-line"),
        ),
    ];
    for (item, harness, file, text, key, file_field, detail, detail_cause) in cases {
        let account = dir.path().join(format!("{harness}-account"));
        std::fs::create_dir_all(&account).unwrap();
        let planted = account.join(file);
        std::fs::write(&planted, text).unwrap();
        let mut request = launch_request(item, runner.state_dir());
        request["harness"] = json!(harness);
        request["account"] = json!(account.display().to_string());
        let panes_before = server.panes().len();
        let env = if harness == "copilot" {
            copilot_env.as_slice()
        } else {
            &[]
        };
        let report = effect_report(&runner.op_fleet_env(&request, env));
        let observation = &report["intent"]["observation"];
        assert_eq!(report["intent"]["outcome"], "failed", "{item}: {report}");
        assert_eq!(observation["cause"], key, "{item}: {report}");
        assert_eq!(
            observation[file_field],
            planted.display().to_string(),
            "{item}: {report}"
        );
        let observed = observation["detail"].as_str().unwrap_or_default();
        match detail {
            Some(word) => assert_eq!(observed, word, "{item}: {report}"),
            None => assert!(!observed.is_empty(), "{item}: {report}"),
        }
        assert_eq!(
            observation.get("detail_cause").and_then(Value::as_str),
            detail_cause,
            "{item}: {report}"
        );
        assert_eq!(
            server.panes().len(),
            panes_before,
            "{item}: no window: {report}"
        );
    }
}

/// A hosted Pi lane billing a Claude seat is refused before the provider
/// creates anything. A Pi root passes static SSH's auth check and reaches
/// its hosted settings. A Codex CLI account reaches `create` and is
/// refused by the static provider before it can replace Pi's auth file.
#[test]
fn a_hosted_pi_lane_is_gated_before_create_and_on_its_host_s_files() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::ssh(&server, dir.path());
    // The Pi root the provider names is the inventory's account on the host.
    let root = world.clone().parent().unwrap().join("remote-account");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("settings.json"),
        r#"{"compaction": {"enabled": true}}"#,
    )
    .unwrap();
    let auth = world.runner.state_dir().join("auth.json");
    let pi_auth = std::fs::read(&auth).unwrap();
    for (model, cause, asked_create) in [
        (
            "pi-claude/fable",
            format!(
                "host-pi-claude-seat host={} model=pi-claude/fable",
                world.provider()
            ),
            false,
        ),
        (
            "github-copilot/gpt-6",
            format!(
                "compaction-on harness=pi file={}/settings.json",
                root.display()
            ),
            true,
        ),
        (
            "openai-codex/gpt-6-astra",
            format!(
                "host-create-failed create exit=1 lane-host-ssh: account-auth-format harness=pi path={} fix=use an account with auth.json in the target harness's format",
                auth.display()
            ),
            true,
        ),
    ] {
        if model == "openai-codex/gpt-6-astra" {
            std::fs::write(&auth, r#"{"tokens":{"access_token":"fixture-codex"}}"#).unwrap();
        }
        let _ = std::fs::remove_file(world.scripts.join("lane-host.log"));
        let mut request = world.request();
        request["harness"] = json!("pi");
        request["model"] = json!(model);
        let panes_before = server.panes().len();
        let report = effect_report(&world.runner.op_fleet(&request));
        assert_eq!(report["intent"]["outcome"], "failed", "{model}: {report}");
        assert_eq!(
            report["intent"]["observation"]["cause"], cause,
            "{model}: {report}"
        );
        assert_eq!(server.panes().len(), panes_before, "{model}: no window");
        assert_eq!(
            world.calls().iter().any(|c| c.contains(" create ")),
            asked_create,
            "{model}: {:?}",
            world.calls()
        );
        assert!(
            std::fs::metadata(world.tools.join("ssh.log")).is_err(),
            "nothing dialled"
        );
    }
    assert_eq!(std::fs::read(root.join("auth.json")).unwrap(), pi_auth);
}

/// Through the real hosted launch over the shipped ssh provider: a Copilot
/// lane is created, then its context reader is made to stand in the Copilot
/// home the provider named (`.copilot` under the host user's home where a
/// provider of another kind names none) through the provider's `put`, the extension and the settings flag
/// put only where they differ, and its three lane-mail hooks are found on
/// the host before the window opens. A host holding no hooks, and a home
/// whose flag is set false, refuse naming the host, with no window and
/// nothing put. The lane's tier is its host's own model list: read on the
/// host under the Copilot home the shipped provider names, it puts the long
/// tier on the line for a model at par and none for a model it prices dearer
/// at the long tier, with no cause on either; a provider naming no read
/// prefix gets no read, no tier and the cause on the launch.
#[test]
fn a_hosted_copilot_lane_installs_its_context_reader_and_runs_only_where_its_hooks_stand() {
    const EXTENSION: &str =
        include_str!("../../../agent-runtime/runtime/src/copilot-lane-context.mjs");
    let enabled = r#"{"enabledFeatureFlags": {"EXTENSIONS": true}, "screenReader": true}"#;
    let hooks = ["lane-mail-check", "lane-mail-compact", "lane-mail-start"];
    // The shipped provider names the inventory's account as the Copilot
    // home; the default home is a provider's that names none, planted. The
    // host's list prices claude-opus-5.5 at par and gpt-6 dearer at the long
    // tier (`copilot_at_par`).
    type Case<'a> = (
        &'a str,
        bool,
        &'a str,
        Option<&'a str>,
        &'a str,
        bool,
        Result<Option<Value>, &'a str>,
    );
    const AT_PAR: &str = "claude-opus-5.5";
    let cases: [Case; 5] = [
        (
            "installed",
            true,
            AT_PAR,
            None,
            r#"{"theme": "dark"}"#,
            true,
            Ok(Some(
                json!({"theme": "dark", "enabledFeatureFlags": {"EXTENSIONS": true}, "screenReader": true}),
            )),
        ),
        (
            "standing",
            true,
            "gpt-6",
            Some(EXTENSION),
            r#"{"enabledFeatureFlags": {"EXTENSIONS": true}, "screenReader": false}"#,
            true,
            Ok(None),
        ),
        (
            "default home",
            false,
            AT_PAR,
            Some(EXTENSION),
            enabled,
            true,
            Ok(None),
        ),
        (
            "no hooks",
            true,
            AT_PAR,
            Some(EXTENSION),
            enabled,
            false,
            Err("unsupported-for-oversee harness=copilot reason=no-context-hooks scope="),
        ),
        (
            "disabled",
            true,
            AT_PAR,
            Some(EXTENSION),
            r#"{"enabledFeatureFlags": {"EXTENSIONS": false}}"#,
            true,
            Err("no-context-reader harness=copilot file={home}/settings.json detail=disabled"),
        ),
    ];
    for (case, shipped, model, extension, settings, held, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut world = if shipped {
            HostedLaunch::ssh(&server, dir.path())
        } else {
            let record = json!({"identity_file": "/srv/clone/.git/lane-host-pid", "runtime": "/cache/bin/orch-runtime-k"});
            HostedLaunch::new(&server, dir.path(), record)
        };
        world.runner.verify = Some(1);
        // The one `copilot` the host runs.
        let probed = dir.path().join("model-list-read");
        copilot_at_par(&world.tools.join("copilot"), "stub-record", &probed);
        let home = if shipped {
            world
                .clone()
                .parent()
                .unwrap()
                .join("remote-account")
                .display()
                .to_string()
        } else {
            ".copilot".to_owned()
        };
        let host = world.host();
        let extension_path = format!("{home}/extensions/kendex-lane-context/extension.mjs");
        let settings_path = format!("{home}/settings.json");
        if shipped {
            let mut files = vec![(settings_path.clone(), settings.to_owned())];
            if let Some(extension) = extension {
                files.push((extension_path.clone(), extension.to_owned()));
            }
            for name in hooks {
                for ext in ["sh", "json"] {
                    if held {
                        files.push((format!("{home}/hooks/{name}.{ext}"), "{}\n".to_owned()));
                    }
                }
            }
            for (path, text) in files {
                std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
                std::fs::write(&path, text).unwrap();
            }
        } else {
            let account = world.runner.state_dir().display().to_string();
            let answers_path = world.scripts.join("lane-host.json");
            let mut answers: Value =
                serde_json::from_str(&std::fs::read_to_string(&answers_path).unwrap()).unwrap();
            answers[format!(
                "create --item KEN-2134 --repo o/r --harness copilot --account {account}"
            )] = json!({
                "stdout": format!("ssh-target=lane.example\tpath={host}\tremote-prefix=exec bash -c\n")
            });
            answers[format!("cat --item KEN-2134 {extension_path}")] =
                json!({"stdout": extension.unwrap()});
            answers[format!("cat --item KEN-2134 {settings_path}")] = json!({"stdout": settings});
            for name in hooks {
                for ext in ["sh", "json"] {
                    answers[format!("cat --item KEN-2134 {host}/.github/hooks/{name}.{ext}")] =
                        json!({"exit": 2});
                    answers[format!("cat --item KEN-2134 {home}/hooks/{name}.{ext}")] =
                        json!({"stdout": "{}\n"});
                }
            }
            std::fs::write(&answers_path, answers.to_string()).unwrap();
        }
        let mut request = world.request();
        request["harness"] = json!("copilot");
        request["model"] = json!(model);
        let panes_before = server.panes().len();
        let report = effect_report(&world.runner.op_fleet(&request));
        let calls = world.calls();
        // What the launch put: the planted provider keeps each put, the
        // shipped one leaves the file changed where a put reached it.
        let put = |path: &str, before: Option<&str>| -> Vec<String> {
            if shipped {
                std::fs::read_to_string(path)
                    .ok()
                    .filter(|after| Some(after.as_str()) != before)
                    .into_iter()
                    .collect()
            } else {
                world.puts(path)
            }
        };
        let extensions = put(&extension_path, extension);
        let flags = put(&settings_path, Some(settings));
        match expected {
            Ok(written) => {
                assert_ne!(report["intent"]["outcome"], "failed", "{case}: {report}");
                assert_eq!(server.panes().len(), panes_before + 1, "{case}: one window");
                let launched = launch_record_of(Path::new(&host));
                assert_eq!(
                    launched["program"]
                        .as_str()
                        .and_then(|p| Path::new(p).file_name()?.to_str()),
                    Some("copilot"),
                    "{case}: {launched}"
                );
                let argv = launched["argv"].as_array().unwrap();
                let long = argv
                    .windows(2)
                    .any(|w| w == [json!("--context"), json!("long_context")]);
                let tiered = argv.iter().any(|word| word == "--context");
                let unread = &report["intent"]["observation"]["copilot_model_list_unavailable"];
                if shipped {
                    assert_eq!(
                        (long, tiered),
                        (model == AT_PAR, model == AT_PAR),
                        "{case}: the long tier only for the model the host's list prices at par: {launched}"
                    );
                    assert_eq!(
                        std::fs::read_to_string(&probed).ok(),
                        Some(format!("{}\n{home}\n", world.home().display())),
                        "{case}: the list read on the host, under its Copilot home"
                    );
                    assert!(unread.is_null(), "{case}: {report}");
                } else {
                    assert!(!tiered, "{case}: no read prefix, no tier: {launched}");
                    assert!(!probed.exists(), "{case}: no model list was read");
                    assert!(unread.is_string(), "{case}: the cause recorded: {report}");
                }
                assert!(
                    calls
                        .iter()
                        .any(|c| c.ends_with(&format!(" {home}/hooks/lane-mail-start.json"))),
                    "{case}: the hooks read in the home: {calls:?}"
                );
                match written {
                    Some(settings) => {
                        assert_eq!(extensions, vec![EXTENSION.to_owned()], "{case}");
                        assert_eq!(
                            flags
                                .iter()
                                .map(|bytes| serde_json::from_str::<Value>(bytes).unwrap())
                                .collect::<Vec<_>>(),
                            vec![settings],
                            "{case}: the flag set, every other key kept"
                        );
                    }
                    None => assert_eq!(
                        (extensions.len(), flags.len()),
                        (0, 0),
                        "{case}: nothing put where the reader stands: {calls:?}"
                    ),
                }
                effect_report(&world.runner.op_fleet(&terminal_close("KEN-2134")));
            }
            Err(cause) => {
                assert_eq!(report["intent"]["outcome"], "failed", "{case}: {report}");
                let cause = cause.replace("{home}", &home);
                let observed = report["intent"]["observation"]["cause"]
                    .as_str()
                    .unwrap_or("");
                assert!(
                    observed.starts_with(&cause)
                        && observed.ends_with(&format!(" host={}", world.provider())),
                    "{case}: {report}"
                );
                assert_eq!(server.panes().len(), panes_before, "{case}: no window");
                assert_eq!(
                    (extensions.len(), flags.len()),
                    (0, 0),
                    "{case}: nothing put: {calls:?}"
                );
                assert!(
                    std::fs::metadata(world.tools.join("ssh.log")).is_err(),
                    "{case}: nothing dialled"
                );
            }
        }
    }
}

/// A pane agent `tmux split-window` starts takes its environment from the
/// host's tmux server, started outside the provider's login shell whose key
/// and proxy variables the parent reads. Through the real hosted
/// `launch-lane`, the shipped ssh provider and a private server: the typed line
/// runs the session-environment step before the harness, so the pane agent
/// the harness splits off reads the key its Pi `models.json` names and the
/// proxy, as the parent does, byte for byte through tmux's parser. The
/// values are secrets: the login shell traces every command it runs with
/// its words expanded, which holds the argv of every process it starts, and
/// no traced word carries either value.
#[test]
fn a_hosted_pi_lane_on_the_copilot_pool_hands_its_pane_agents_the_login_environment() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut world = HostedLaunch::ssh(&server, dir.path());
    world.runner.verify = Some(2);
    // Each value holds a run no shell or tmux quoting splits, the needle
    // the trace is searched for, beside every character tmux's parser
    // treats specially.
    let key_needle = "pool-key-7f3a";
    let key = format!("{key_needle}'q \"d\" $HOME;#~\\");
    let proxy_needle = "proxy-pass-91c";
    let proxy = format!("http://lane:{proxy_needle}@proxy.test:3128");
    // The host user's login shell sets the pool's key and proxy, then
    // traces itself. Bash 3.2 has no BASH_XTRACEFD; the same descriptor
    // captures its stderr trace.
    let trace = dir.path().join("login-trace.log");
    std::fs::write(
        world.home().join(".bash_profile"),
        format!(
            "export POOL_KEY='{}' HTTPS_PROXY='{proxy}'\nexec 7>>'{}'\nBASH_XTRACEFD=7\nexec 2>&7\nset -x\n",
            key.replace('\'', "'\\''"),
            trace.display()
        ),
    )
    .unwrap();
    // The Pi root the provider names is the inventory's account on the host.
    let root = world.clone().parent().unwrap().join("remote-account");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("models.json"),
        r#"{"providers":{"github-copilot":{"apiKey":"$POOL_KEY"}}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("settings.json"),
        r#"{"compaction":{"enabled":false}}"#,
    )
    .unwrap();
    commit_files(
        &world.source(),
        &[
            (
                ".pi/settings.json",
                r#"{"packages":["./packages/@vanillagreen/pi-hooks"]}"#,
            ),
            (
                ".pi/packages/@vanillagreen/pi-hooks/package.json",
                r#"{"version":"1","pi":{"extensions":["./extensions/lane-mail-wake.ts"]}}"#,
            ),
            (
                ".pi/packages/@vanillagreen/pi-hooks/extensions/vocab.ts",
                "context_window",
            ),
        ],
    );
    let parent_env = dir.path().join("parent.env");
    let child_env = dir.path().join("child.env");
    let child = dir.path().join("child.sh");
    std::fs::write(
        &child,
        format!(
            "#!/bin/bash\nprintf '%s|%s\\n' \"${{POOL_KEY-unset}}\" \"${{HTTPS_PROXY-unset}}\" > '{}'\n",
            child_env.display()
        ),
    )
    .unwrap();
    // The Pi stand-in: it reads the two names, splits a pane agent off the
    // way pi-agents-tmux does and stands.
    let pi = world.tools.join("pi");
    write_executable(
        &pi,
        format!(
            "#!/bin/bash\nprintf '%s|%s\\n' \"${{POOL_KEY-unset}}\" \"${{HTTPS_PROXY-unset}}\" > '{}'\ntmux split-window -d -t \"$TMUX_PANE\" \"/bin/bash '{}'\"\nprintf 'pi starting\\n'\nwhile read -r line; do :; done\n",
            parent_env.display(),
            child.display()
        ),
    );
    let mut request = world.request();
    request["harness"] = json!("pi");
    request["model"] = json!("github-copilot/gpt-6");
    let report = effect_report(&world.runner.op_fleet(&request));
    assert_ne!(report["intent"]["outcome"], "failed", "{report}");
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::metadata(&child_env).is_err() {
        assert!(Instant::now() < deadline, "the pane agent never ran");
        std::thread::sleep(Duration::from_millis(20));
    }
    let expected = format!("{key}|{proxy}\n");
    assert_eq!(
        std::fs::read_to_string(&parent_env).unwrap(),
        expected,
        "the harness reads the login shell's variables"
    );
    assert_eq!(
        std::fs::read_to_string(&child_env).unwrap(),
        expected,
        "the pane agent reads the same from the session"
    );
    let traced = std::fs::read_to_string(&trace).unwrap();
    assert!(
        traced.contains("printenv POOL_KEY"),
        "the trace holds the step's read of the key: {traced}"
    );
    for needle in [key_needle, proxy_needle] {
        let carried: Vec<&str> = traced.lines().filter(|l| l.contains(needle)).collect();
        assert!(
            carried.is_empty(),
            "{needle} on a command line: {carried:?}"
        );
    }
}

/// A Pi lane billing a Claude seat runs under Pi's own root; the seat
/// reaches the launch through its own variable alone. That root's settings
/// and carrier are what the launch reads before any window: on Pi's default
/// compaction it refuses, and with compaction off and a carrier that sends
/// the window and wakes on mail it opens.
#[test]
fn a_pi_lane_on_a_claude_seat_keeps_pis_own_root_beside_the_seat() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-record");
    runner.verify = Some(1);
    runner.init_fleet();
    let seat = dir.path().join("claude-seat");
    std::fs::create_dir_all(&seat).unwrap();
    plant_credential(&seat);
    let home = dir.path().join("home");
    let pi_root = home.join(".pi/agent");
    std::fs::create_dir_all(&pi_root).unwrap();
    let home = home.display().to_string();
    let binaries = format!("pi={}", fixtures().join("stub-record").join("pi").display());
    let env = [
        ("AGENT_RUNTIME_HARNESS_BINARIES", binaries.as_str()),
        ("HOME", home.as_str()),
    ];
    let mut request = launch_request("KEN-2169", runner.state_dir());
    request["harness"] = json!("pi");
    request["model"] = json!("pi-claude/fable");
    request["account"] = json!(seat.display().to_string());
    let panes_before = server.panes().len();
    let report = effect_report(&runner.op_fleet_env(&request, &env));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["cause"],
        format!(
            "compaction-on harness=pi file={}/settings.json",
            pi_root.display()
        ),
        "{report}"
    );
    assert_eq!(server.panes().len(), panes_before, "no window opened");
    std::fs::write(
        pi_root.join("settings.json"),
        r#"{"compaction": {"enabled": false}, "packages": ["./packages/@vanillagreen/pi-hooks"]}"#,
    )
    .unwrap();
    let carrier = pi_root.join("packages/@vanillagreen/pi-hooks");
    std::fs::create_dir_all(carrier.join("extensions")).unwrap();
    std::fs::write(
        carrier.join("package.json"),
        r#"{"version": "1.4.0", "pi": {"extensions": ["./extensions/lane-mail-wake.ts"]}}"#,
    )
    .unwrap();
    std::fs::write(
        carrier.join("extensions/vocab.ts"),
        "export const fields = { context_window: 0 };\n",
    )
    .unwrap();
    request["item"] = json!("KEN-2170");
    let elsewhere = dir.path().join("server-pi-root");
    let set = tmux(
        &server.socket,
        &[
            "set-environment",
            "-g",
            "PI_CODING_AGENT_DIR",
            &elsewhere.display().to_string(),
        ],
    );
    assert!(set.status.success(), "{}", stderr(&set));
    let out = runner.op_fleet_env(&request, &env);
    let report = effect_report(&out);
    assert!(
        matches!(
            report["intent"]["outcome"].as_str(),
            Some("confirmed" | "unconfirmed")
        ),
        "{report}"
    );
    let recorded = launch_record_of(runner.state_dir());
    assert_eq!(
        recorded["env"]["CLAUDE_CONFIG_DIR"],
        seat.display().to_string()
    );
    assert_eq!(
        recorded["env"]["PI_CODING_AGENT_DIR"],
        pi_root.display().to_string(),
        "the root the gate judged, never the seat: {recorded}"
    );
    let relocated = dir.path().join("relocated-pi-root");
    std::fs::create_dir_all(&relocated).unwrap();
    std::fs::write(
        relocated.join("settings.json"),
        r#"{"compaction": {"enabled": true}}"#,
    )
    .unwrap();
    let relocated_word = relocated.display().to_string();
    request["item"] = json!("KEN-2171");
    let panes_before = server.panes().len();
    let report = effect_report(&runner.op_fleet_env(
        &request,
        &[
            env[0],
            env[1],
            ("PI_CODING_AGENT_DIR", relocated_word.as_str()),
        ],
    ));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["cause"],
        format!("compaction-on harness=pi file={relocated_word}/settings.json"),
        "{report}"
    );
    assert_eq!(server.panes().len(), panes_before, "no window opened");
}

/// A local lane on a named Claude account, Claude's own or a Pi
/// `pi-claude/` seat, signs in as that account alone whatever the fleet
/// server's environment holds: a declared token file's text is the token
/// it holds, an undeclared account signs in by its stored login with no
/// token in its environment, every key that would outrank either and the
/// endpoint that would receive it are cleared, and an account whose
/// declared file holds no token refuses before any window opens, naming the
/// account, the cause and the file. Each row: the item, the harness, the
/// account's declared file, and the token the lane holds or the refusal's
/// cause.
#[test]
fn a_lane_on_a_named_claude_account_signs_in_as_that_account_alone() {
    enum Want {
        Holds(Option<&'static str>),
        Refused(&'static str),
    }
    let rows = [
        (
            "KEN-2172",
            "claude",
            Some("file-token\n"),
            Want::Holds(Some("file-token")),
        ),
        ("KEN-2173", "claude", None, Want::Holds(None)),
        ("KEN-2174", "pi", None, Want::Holds(None)),
        (
            "KEN-2175",
            "claude",
            Some(""),
            Want::Refused("declared-token-absent"),
        ),
    ];
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-record");
    runner.verify = Some(1);
    runner.init_fleet();
    for (name, value) in [
        ("CLAUDE_CODE_OAUTH_TOKEN", "inherited"),
        ("ANTHROPIC_API_KEY", "planted-key"),
        ("ANTHROPIC_AUTH_TOKEN", "planted-auth"),
        ("ANTHROPIC_BASE_URL", "https://gateway.invalid"),
    ] {
        let out = tmux(&server.socket, &["set-environment", "-g", name, value]);
        assert!(out.status.success(), "{}", stderr(&out));
    }
    let home = dir.path().join("home");
    pi_root_ready(&home.join(".pi/agent"));
    let home = home.display().to_string();
    let binaries = format!(
        "claude={},pi={}",
        fixtures().join("stub-record/claude").display(),
        fixtures().join("stub-record/pi").display()
    );
    for (item, harness, declared, want) in rows {
        let seat = dir.path().join(format!("seat-{item}"));
        plant_credential(&seat);
        let token = dir.path().join(format!("{item}.token"));
        let setting = match declared {
            Some(text) => {
                std::fs::write(&token, text).unwrap();
                format!("{}={}", seat.display(), token.display())
            }
            None => String::new(),
        };
        let env = [
            ("AGENT_RUNTIME_HARNESS_BINARIES", binaries.as_str()),
            ("AGENT_RUNTIME_ACCOUNT_TOKEN_FILES", setting.as_str()),
            ("HOME", home.as_str()),
        ];
        let mut request = launch_request(item, runner.state_dir());
        request["harness"] = json!(harness);
        request["account"] = json!(seat.display().to_string());
        if harness == "pi" {
            request["model"] = json!("pi-claude/fable");
        }
        let record = runner.state_dir().join("launch-record.json");
        let _ = std::fs::remove_file(&record);
        let panes_before = server.panes().len();
        let report = effect_report(&runner.op_fleet_env(&request, &env));
        match want {
            Want::Holds(holds) => {
                assert!(
                    matches!(
                        report["intent"]["outcome"].as_str(),
                        Some("confirmed" | "unconfirmed")
                    ),
                    "{item}: {report}"
                );
                let launched = launch_record_of(runner.state_dir());
                assert_eq!(
                    launched["sign_in"],
                    json!({
                        "CLAUDE_CODE_OAUTH_TOKEN": holds,
                        "ANTHROPIC_API_KEY": null,
                        "ANTHROPIC_AUTH_TOKEN": null,
                        "ANTHROPIC_BASE_URL": null,
                    }),
                    "{item}: {launched}"
                );
            }
            Want::Refused(cause) => {
                assert_eq!(report["intent"]["outcome"], "failed", "{item}: {report}");
                let observation = &report["intent"]["observation"];
                for (field, value) in [
                    ("cause", "successor-not-signed-in".to_owned()),
                    ("account", seat.display().to_string()),
                    ("detail", cause.to_owned()),
                    ("file", token.display().to_string()),
                ] {
                    assert_eq!(observation[field], json!(value), "{item}: {report}");
                }
                assert_eq!(
                    server.panes().len(),
                    panes_before,
                    "{item}: no window opened"
                );
            }
        }
    }
}

/// A Pi root and a carrier that leaves its compaction off and wakes on mail.
fn pi_root_ready(root: &Path) {
    let carrier = root.join("packages/@vanillagreen/pi-hooks");
    std::fs::create_dir_all(carrier.join("extensions")).unwrap();
    std::fs::write(
        root.join("settings.json"),
        r#"{"compaction": {"enabled": false}, "packages": ["./packages/@vanillagreen/pi-hooks"]}"#,
    )
    .unwrap();
    std::fs::write(
        carrier.join("package.json"),
        r#"{"version": "1.4.0", "pi": {"extensions": ["./extensions/lane-mail-wake.ts"]}}"#,
    )
    .unwrap();
    std::fs::write(
        carrier.join("extensions/vocab.ts"),
        "export const fields = { context_window: 0 };\n",
    )
    .unwrap();
}

#[test]
fn a_pi_launch_refuses_small_with_accepted_classes_and_confirms_standard() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let root = dir.path().join("pi-root");
    pi_root_ready(&root);
    let pi = runner.state_dir().join("pi");
    write_executable(
        &pi,
        "#!/bin/bash\nprintf '%s\\n' '── ⠙ Working ──────────────────────────' '────────────────────────────────'\nwhile IFS= read -r _line; do :; done\n",
    );
    runner.env.extend([
        (
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!("pi={}", pi.display()),
        ),
        ("PI_CODING_AGENT_DIR".to_owned(), root.display().to_string()),
    ]);
    let mut request = launch_request("KEN-6502", runner.state_dir());
    request["harness"] = json!("pi");
    request["model"] = json!("pi-claude/fable");
    request["class"] = json!("small");
    let before = runner.fleet();
    let answer = reply(&runner.op_fleet(&request));
    assert_eq!(answer["refusal"]["key"], "launch-class-missing", "{answer}");
    assert!(
        answer["refusal"]["fields"]
            .as_array()
            .unwrap()
            .contains(&json!(["accepted", "top,standard,light,fast"])),
        "{answer}"
    );
    assert_eq!(runner.fleet(), before);
    request["class"] = json!("standard");
    let report = effect_report(&runner.op_fleet(&request));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["class"], "standard", "{report}");
}

/// The suite's worker-token plant writes only under the temporary root: a
/// temporary root inside a checkout whose private file links to the
/// operator's leaves that file's bytes, mode and inode as they stood, and a
/// working directory whose own private file links there is refused.
#[test]
fn the_worker_token_plant_leaves_a_private_file_above_the_temporary_root_as_it_stands() {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().canonicalize().unwrap();
    let out = program("git")
        .args(["-C", &checkout.display().to_string(), "init", "-q"])
        .output()
        .unwrap();
    assert!(out.status.success(), "git init: {}", stderr(&out));
    let operator = checkout.join("operator.env");
    std::fs::write(&operator, "LINEAR_API_KEY=operator-key\n").unwrap();
    std::fs::set_permissions(&operator, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink(&operator, checkout.join(".env.local")).unwrap();
    let root = checkout.join("tmp");
    let [cwd, linked] = ["isolated-cwd", "linked"].map(|name| root.join(name));
    for dir in [&cwd, &linked] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::os::unix::fs::symlink(&operator, linked.join(".env.local")).unwrap();
    let stood = |path: &Path| {
        let meta = std::fs::metadata(path).unwrap();
        (
            std::fs::read(path).unwrap(),
            meta.mode() & 0o7777,
            meta.ino(),
        )
    };
    let before = stood(&operator);

    plant_worker_token_within(&[&root], &cwd);
    assert_eq!(stood(&operator), before);
    let planted = stood(&cwd.join(".env.local"));
    assert_eq!(
        (planted.0.as_slice(), planted.1),
        (
            &b"LINEAR_WORKER_APP_TOKEN=worker-token-fixture\n"[..],
            0o600
        )
    );

    let refused = std::panic::catch_unwind(|| plant_worker_token_within(&[&root], &linked));
    assert!(refused.is_err(), "a plant through a link out of the root");
    assert_eq!(stood(&operator), before);
}

#[test]
fn a_pi_root_the_private_env_file_names_is_the_root_a_seat_lane_is_judged_and_run_on() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-record");
    runner.verify = Some(1);
    runner.init_fleet();
    let seat = dir.path().join("claude-seat");
    std::fs::create_dir_all(&seat).unwrap();
    plant_credential(&seat);
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join(".pi/agent")).unwrap();
    let relocated = home.join("relocated-pi");
    std::fs::create_dir_all(&relocated).unwrap();
    std::fs::write(
        relocated.join("settings.json"),
        r#"{"compaction": {"enabled": true}}"#,
    )
    .unwrap();
    runner
        .env
        .push(("HOME".to_owned(), home.display().to_string()));
    runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!("pi={}", fixtures().join("stub-record/pi").display()),
    ));
    let work = runner.state_dir().to_path_buf();
    std::fs::write(
        work.join(".env.local"),
        "export PI_CODING_AGENT_DIR=$HOME/relocated-pi\n",
    )
    .unwrap();
    plant_worker_token(&work);
    // The real executable reading the project's private file.
    let launch = |item: &str| {
        let mut request = launch_request(item, &work);
        request["harness"] = json!("pi");
        request["model"] = json!("pi-claude/fable");
        request["account"] = json!(seat.display().to_string());
        let path = work.join(format!("{item}.json"));
        std::fs::write(&path, request.to_string()).unwrap();
        let mut command = program(binary());
        command
            .args(["--state-dir", &work.display().to_string()])
            .args(["op", "--fleet", "--request", &path.display().to_string()])
            .current_dir(&work);
        runner.apply_env(&mut command);
        effect_report(&command.output().unwrap())
    };
    let panes = server.panes().len();
    let refused = launch("KEN-2176");
    assert_eq!(refused["intent"]["outcome"], "failed", "{refused}");
    assert_eq!(
        refused["intent"]["observation"]["cause"],
        format!(
            "compaction-on harness=pi file={}/settings.json",
            relocated.display()
        ),
        "{refused}"
    );
    assert_eq!(server.panes().len(), panes, "no window opened");
    pi_root_ready(&relocated);
    let opened = launch("KEN-2177");
    assert_ne!(opened["intent"]["outcome"], "failed", "{opened}");
    assert_eq!(
        opened["intent"]["phase"]["home"],
        relocated.display().to_string(),
        "the opening records the home a reconcile reads: {opened}"
    );
    let recorded = launch_record_of(&work);
    assert_eq!(
        recorded["env"]["PI_CODING_AGENT_DIR"],
        relocated.display().to_string(),
        "{recorded}"
    );
}

#[test]
fn a_codex_lane_with_no_account_runs_on_the_codex_home_the_fleet_server_hands_its_panes() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-record");
    runner.verify = Some(1);
    runner.init_fleet();
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    let served = dir.path().join("served-codex");
    std::fs::create_dir_all(&served).unwrap();
    runner
        .env
        .push(("HOME".to_owned(), home.display().to_string()));
    runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!("codex={}", fixtures().join("stub-record/codex").display()),
    ));
    let work = runner.state_dir().to_path_buf();
    let set = |args: &[&str]| {
        let out = tmux(&server.socket, args);
        assert!(out.status.success(), "{}", stderr(&out));
    };
    // The server's global scope, then the session's marker removing it: the
    // pane takes the session's word first.
    let served_word = served.display().to_string();
    set(&["set-environment", "-g", "CODEX_HOME", &served_word]);
    let session_target = format!("={}", server.session);
    for (item, want) in [
        ("KEN-2178", served.clone()),
        ("KEN-2179", home.join(".codex")),
    ] {
        if item == "KEN-2179" {
            set(&["set-environment", "-t", &session_target, "-r", "CODEX_HOME"]);
        }
        let mut request = launch_request(item, &work);
        request["harness"] = json!("codex");
        request.as_object_mut().unwrap().remove("account");
        let report = effect_report(&runner.op_fleet(&request));
        assert_ne!(report["intent"]["outcome"], "failed", "{item}: {report}");
        let recorded = launch_record_of(&work);
        assert_eq!(
            recorded["env"]["CODEX_HOME"],
            agent_runtime::trust::home_path(&want, &work)
                .display()
                .to_string(),
            "{item}: {recorded}"
        );
    }
}

#[test]
fn a_reconciled_pi_lane_on_a_seat_binds_its_session_under_pis_root_not_the_seat() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let seat = dir.path().join("claude-seat");
    std::fs::create_dir_all(&seat).unwrap();
    let root = dir.path().join("pi-root");
    std::fs::create_dir_all(&root).unwrap();
    // A program named `pi` that draws Pi's composer at rest and stands.
    let bin = dir.path().join("pi-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let pi = bin.join("pi");
    write_executable(
        &pi,
        "#!/bin/bash\nprintf '%s\\n' '────────────────────────────────' '────────────────────────────────' '~/work (main)' '0.4%/1.0M'\nwhile IFS= read -r _line; do :; done\n",
    );
    runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!("pi={}", pi.display()),
    ));
    runner
        .env
        .push(("PI_CODING_AGENT_DIR".to_owned(), root.display().to_string()));
    let since = now_ms();
    let pane = server.open_window("KEN-PIR", &work, &format!("exec {}", pi.display()));
    let deadline = Instant::now() + Duration::from_secs(10);
    let drawn = || {
        let out = tmux(&server.socket, &["capture-pane", "-p", "-t", &pane]);
        String::from_utf8_lossy(&out.stdout).contains("0.4%/1.0M")
    };
    while !drawn() {
        assert!(Instant::now() < deadline, "the stand-in never drew");
        std::thread::sleep(Duration::from_millis(50));
    }
    // The session the launch's own Pi wrote, under Pi's root.
    let sessions = root
        .join("sessions")
        .join(agent_runtime::session::pi_slug(&work));
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(
        sessions.join("one.jsonl"),
        format!(
            "{}\n",
            json!({"type": "session", "id": "pi-session-1", "cwd": work.display().to_string()})
        ),
    )
    .unwrap();
    let mut lane = lane("KEN-PIR", "preparing", &runner, Value::Null);
    lane["harness"] = json!("pi");
    lane["model"] = json!("pi-claude/fable");
    lane["account"] = json!(seat.display().to_string());
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane]);
    // The launch recorded Pi's root on its opening; the reconcile's own
    // environment names another.
    let mut opened = phase("window-opened", &server, &pane, since, None);
    opened["home"] = json!(root.display().to_string());
    fleet["intents"] = json!([lane_intent(
        "launch-session",
        "KEN-PIR",
        "not-started",
        Some(opened),
    )]);
    runner.write_fleet(&fleet);
    runner.env.retain(|(key, _)| key != "PI_CODING_AGENT_DIR");
    runner.env.push((
        "PI_CODING_AGENT_DIR".to_owned(),
        dir.path().join("elsewhere").display().to_string(),
    ));
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let lane = runner.fleet()["lanes"][0].clone();
    assert_eq!(lane["session_id"], "pi-session-1", "{report}");
    assert_eq!(
        lane["home"],
        root.display().to_string(),
        "the relaunch reads the recorded home: {lane}"
    );
}

/// A stopped lane with no account recorded the home its bound session
/// stands in, and whether it named it; whatever the fleet server or the
/// settings now hand the harness, the relaunch resumes the session on that
/// home in that mode. A record with no home, as every released record is,
/// resumes under the home a fresh launch picks: the server's, else the
/// loaded `COPILOT_HOME`, else the default, Claude's implicit. A fresh
/// Claude launch records a server-supplied config dir as named, even
/// `$HOME/.claude`. The implicit home stays implicit in the record if no
/// server config dir is supplied. Confinement still spells it on the
/// command so Claude can use the checkout's project directory.
#[test]
fn a_lane_with_no_account_runs_under_the_one_home_its_session_is_proved_and_recorded_under() {
    // The case, the harness, what the lane recorded (`dir` a named home of
    // its own, `implicit` Claude's default named by nothing, `named-default`
    // the default named, `released` a bound session and no home, `none` no
    // session), and the home the server or the settings now name (`current`,
    // `home-claude`, `$HOME/.claude` spelled out, or `nothing`).
    let cases = [
        (
            "codex: the server hands the recorded home",
            "codex",
            "dir",
            "dir",
        ),
        (
            "codex: the server now hands another home",
            "codex",
            "dir",
            "current",
        ),
        (
            "copilot: the settings now name another home",
            "copilot",
            "dir",
            "current",
        ),
        (
            "claude: the server now names another config dir",
            "claude",
            "dir",
            "current",
        ),
        (
            "claude: the implicit default recorded, the server names another",
            "claude",
            "implicit",
            "current",
        ),
        (
            "claude: the named default recorded, the server names another",
            "claude",
            "named-default",
            "current",
        ),
        (
            "claude: a fresh launch under the server's config dir",
            "claude",
            "none",
            "current",
        ),
        (
            "claude: a fresh launch, the server naming $HOME/.claude",
            "claude",
            "none",
            "home-claude",
        ),
        (
            "claude: a fresh launch, the server naming nothing",
            "claude",
            "none",
            "nothing",
        ),
        (
            "claude: a released record under the server's config dir",
            "claude",
            "released",
            "current",
        ),
        (
            "codex: a released record under the server's CODEX_HOME",
            "codex",
            "released",
            "current",
        ),
        (
            "claude: a released record, the server naming nothing",
            "claude",
            "released",
            "nothing",
        ),
        (
            "codex: a released record, the server naming nothing",
            "codex",
            "released",
            "nothing",
        ),
        (
            "copilot: a released record under the loaded COPILOT_HOME",
            "copilot",
            "released",
            "current",
        ),
    ];
    for (case, harness, recorded, served) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner::new(&server, "stub-record");
        runner.verify = Some(1);
        runner.init_fleet();
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        let own = dir.path().join("dir");
        let served = match served {
            "nothing" => None,
            "home-claude" => Some(home.join(".claude")),
            other => Some(dir.path().join(other)),
        };
        if let Some(served) = &served {
            std::fs::create_dir_all(served).unwrap();
        }
        // The home the session stands in and the launch should run on, and
        // whether the launch names it: with nothing recorded and nothing
        // served, the harness's default, Claude's implicit.
        let (expected, named) = match (recorded, &served) {
            ("dir", _) => (own.clone(), true),
            ("implicit", _) => (home.join(".claude"), false),
            ("named-default", _) => (home.join(".claude"), true),
            (_, Some(served)) => (served.clone(), true),
            (_, None) => (home.join(format!(".{harness}")), harness != "claude"),
        };
        runner
            .env
            .push(("HOME".to_owned(), home.display().to_string()));
        runner.env.push((
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!(
                "{harness}={}",
                fixtures().join("stub-record").join(harness).display()
            ),
        ));
        let work = runner.state_dir().to_path_buf();
        let id = match harness {
            "claude" => "11111111-1111-4111-8111-111111111111".to_owned(),
            _ => format!("{harness}-session-1"),
        };
        let (variable, store) = match harness {
            "codex" => ("CODEX_HOME", "sessions"),
            "claude" => ("CLAUDE_CONFIG_DIR", "projects"),
            _ => ("COPILOT_HOME", "session-state"),
        };
        match (harness, &served) {
            ("copilot", Some(served)) => {
                let tools = dir.path().join("tools");
                std::fs::create_dir_all(&tools).unwrap();
                runner.tools = Some(tools.clone());
                plant_copilot_hooks(&work.join(".github/hooks"));
                plant_hooks_off(&tools, json!({"stdout": r#"{"switched_off_by": null}"#}));
                runner
                    .env
                    .push(("COPILOT_HOME".to_owned(), served.display().to_string()));
            }
            (_, Some(served)) => {
                let out = tmux(
                    &server.socket,
                    &[
                        "set-environment",
                        "-g",
                        variable,
                        &served.display().to_string(),
                    ],
                );
                assert!(out.status.success(), "{case}: {}", stderr(&out));
            }
            (_, None) => {}
        }
        let bound = recorded != "none";
        match (harness, bound) {
            (_, false) => {}
            ("codex", true) => {
                let day = expected.join("sessions/2026/11/04");
                std::fs::create_dir_all(&day).unwrap();
                std::fs::write(
                    day.join(format!("rollout-a-{id}.jsonl")),
                    format!(
                        "{}\n",
                        json!({"type": "session_meta", "payload": {"id": id, "cwd": work.display().to_string(), "source": "cli"}})
                    ),
                )
                .unwrap();
            }
            ("claude", true) => {
                let project = if cfg!(target_os = "linux") {
                    agent_runtime::session::claude_owned_project(&expected, &work)
                } else {
                    project_dir(&expected, &work)
                };
                std::fs::create_dir_all(&project).unwrap();
                let turn = json!({ "type": "user", "sessionId": id, "cwd": work });
                std::fs::write(project.join(format!("{id}.jsonl")), format!("{turn}\n")).unwrap();
            }
            (_, true) => {
                let state = expected.join("session-state").join(&id);
                std::fs::create_dir_all(&state).unwrap();
                std::fs::write(
                    state.join("workspace.yaml"),
                    format!("id: {id}\ncwd: {}\n", work.display()),
                )
                .unwrap();
                std::fs::write(state.join("events.jsonl"), "{}\n").unwrap();
            }
        }
        let mut stopped = lane("KEN-2137", "stopped", &runner, Value::Null);
        stopped["harness"] = json!(harness);
        if bound {
            stopped["session_id"] = json!(id);
        }
        if bound && recorded != "released" {
            stopped["home"] = json!(expected.display().to_string());
            if !named {
                stopped["home_implicit"] = json!(true);
            }
        }
        stopped.as_object_mut().unwrap().remove("account");
        let mut fleet = runner.fleet();
        fleet["lanes"] = json!([stopped]);
        runner.write_fleet(&fleet);
        let mut request = launch_request("KEN-2137", &work);
        request["harness"] = json!(harness);
        request.as_object_mut().unwrap().remove("account");
        let report = effect_report(&runner.op_fleet(&request));
        assert_ne!(report["intent"]["outcome"], "failed", "{case}: {report}");
        if bound {
            assert_eq!(
                report["intent"]["observation"]["route"], "resume",
                "{case}: {report}"
            );
        }
        let launched = launch_record_of(&work);
        // A home is its session store: a private Codex launch home links the
        // account's.
        let store_of = |path: &Path| {
            std::fs::canonicalize(path.join(store))
                .or_else(|_| std::fs::canonicalize(path))
                .ok()
        };
        let child = launched["env"][variable].as_str().unwrap_or("");
        if harness == "claude" {
            let spelled = if named || cfg!(target_os = "linux") {
                expected.display().to_string()
            } else {
                String::new()
            };
            assert_eq!(
                child, spelled,
                "{case}: the child receives the config dir when named or confined: {launched}"
            );
        } else {
            assert_eq!(
                store_of(Path::new(child)),
                store_of(&expected),
                "{case}: the harness runs on the home its session is proved under: {launched}"
            );
        }
        let phase = &report["intent"]["phase"];
        assert_eq!(
            phase["home"]
                .as_str()
                .and_then(|recorded| store_of(Path::new(recorded))),
            store_of(&expected),
            "{case}: the launch records the home the harness runs on: {report}"
        );
        assert_eq!(
            phase["home_implicit"].as_bool().unwrap_or(false),
            !named,
            "{case}: the launch records whether it named its home: {report}"
        );
    }
}

/// With nothing recorded and the server naming nothing, the launch keeps
/// the inherited home (`~/.codex`; the loaded `COPILOT_HOME`), which must
/// exist: it refuses `home-missing` before any window opens, nothing
/// recorded as opening.
#[test]
fn an_accountless_launch_whose_inherited_home_does_not_stand_refuses_before_any_window() {
    let cases = [
        ("codex: no ~/.codex under HOME", "codex", None),
        (
            "copilot: the loaded COPILOT_HOME names no directory",
            "copilot",
            Some("COPILOT_HOME"),
        ),
    ];
    for (case, harness, variable) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner::new(&server, "stub-record");
        runner.verify = Some(1);
        runner.init_fleet();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        runner
            .env
            .push(("HOME".to_owned(), home.display().to_string()));
        if let Some(variable) = variable {
            runner.env.push((
                variable.to_owned(),
                dir.path().join("absent").display().to_string(),
            ));
        }
        runner.env.push((
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!(
                "{harness}={}",
                fixtures().join("stub-record").join(harness).display()
            ),
        ));
        let work = runner.state_dir().to_path_buf();
        let mut request = launch_request("KEN-2134", &work);
        request["harness"] = json!(harness);
        request.as_object_mut().unwrap().remove("account");
        let panes = server.panes().len();
        let report = effect_report(&runner.op_fleet(&request));
        assert_eq!(report["intent"]["outcome"], "failed", "{case}: {report}");
        assert_eq!(
            report["intent"]["observation"]["cause"], "home-missing",
            "{case}: {report}"
        );
        let absent = match variable {
            Some(_) => dir.path().join("absent"),
            None => home.join(".codex"),
        };
        assert_eq!(
            report["intent"]["observation"]["path"],
            absent.display().to_string(),
            "{case}: the home the launch would run on: {report}"
        );
        assert!(
            report["intent"]["phase"].is_null(),
            "{case}: nothing recorded as opening: {report}"
        );
        assert_eq!(server.panes().len(), panes, "{case}: no window opened");
    }
}

/// The root a Pi lane runs on must stand before anything judges it: the
/// harness gate would read an absent root's settings as compaction on.
/// Through the real `launch-lane`: the launch fails `home-missing` naming
/// the root, nothing recorded as opening, no window.
#[test]
fn a_seated_pi_lane_with_no_pi_root_refuses_home_missing_before_the_gate() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-record");
    runner.verify = Some(1);
    runner.init_fleet();
    let seat = dir.path().join("claude-seat");
    std::fs::create_dir_all(&seat).unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    runner
        .env
        .push(("HOME".to_owned(), home.display().to_string()));
    runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!("pi={}", fixtures().join("stub-record/pi").display()),
    ));
    let mut request = launch_request("KEN-2180", runner.state_dir());
    request["harness"] = json!("pi");
    request["model"] = json!("pi-claude/fable");
    request["account"] = json!(seat.display().to_string());
    let panes = server.panes().len();
    let report = effect_report(&runner.op_fleet(&request));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["cause"], "home-missing",
        "{report}"
    );
    assert_eq!(
        report["intent"]["observation"]["path"],
        home.join(".pi/agent").display().to_string(),
        "the root the launch would run on: {report}"
    );
    assert!(
        report["intent"]["phase"].is_null(),
        "nothing recorded as opening: {report}"
    );
    assert_eq!(server.panes().len(), panes, "no window opened");
}

/// A local managed lane has no provisioner linking Pi's native OAuth to
/// the named Codex account. Refuse before making Pi trust or a window.
#[test]
fn a_local_pi_lane_refuses_an_unbound_codex_account_before_trust() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-record");
    runner.verify = Some(1);
    runner.init_fleet();
    let seat = dir.path().join("codex-seat");
    std::fs::create_dir_all(&seat).unwrap();
    std::fs::write(
        seat.join("auth.json"),
        r#"{"tokens":{"access_token":"fixture-codex"}}"#,
    )
    .unwrap();
    let home = dir.path().join("home");
    let pi_root = home.join(".pi/agent");
    pi_root_ready(&pi_root);
    let binaries = format!("pi={}", fixtures().join("stub-record/pi").display());
    let mut request = launch_request("KEN-2180", runner.state_dir());
    request["harness"] = json!("pi");
    request["model"] = json!("openai-codex/gpt-6-astra");
    request["account"] = json!(seat.display().to_string());
    let panes = server.panes().len();
    let report = effect_report(&runner.op_fleet_env(
        &request,
        &[
            ("HOME", home.to_str().unwrap()),
            ("AGENT_RUNTIME_HARNESS_BINARIES", &binaries),
        ],
    ));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["cause"],
        "pi-codex-account-unbound model=openai-codex/gpt-6-astra",
        "{report}"
    );
    assert!(report["intent"]["phase"].is_null(), "{report}");
    assert!(!pi_root.join("trust.json").exists());
    assert_eq!(server.panes().len(), panes, "no window opened");
}

/// The cycle reader takes the lane record's tier, and a micro lane's
/// relaunch brief opens the workflow with `start` whatever the item's tier.
/// Through the real `launch-lane`: a brief opening the orch workflow with
/// `start` records the standard tier and the item-tier line's inputs; one
/// stating no verb and two item-tier lines that differ records none; one
/// opening with `micro` records micro and its line's inputs, and that
/// lane's relaunch on the wall's start brief keeps them; closed `done`, its
/// next phase opening with `small` records small and that brief's inputs,
/// as a first launch does.
#[test]
fn the_launch_records_the_tier_its_brief_states_and_a_relaunch_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let brief = runner.state_dir().join("brief.md");
    std::fs::write(
        &brief,
        "/orch start KEN-2181\ntier=small brief=small cause=estimate estimate=3 delta=10 paths=2\n",
    )
    .unwrap();
    let mut request = launch_request("KEN-2181", runner.state_dir());
    request["brief_file"] = json!(brief.display().to_string());
    let report = effect_report(&runner.op_fleet(&request));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["tier"], "standard", "{}", report["lane"]);
    assert_eq!(
        report["lane"]["tier_inputs"],
        json!({"estimate": 3, "delta": 10, "paths": 2}),
        "{}",
        report["lane"]
    );
    std::fs::write(
        &brief,
        "Resume the work.\ntier=small brief=small cause=a estimate=3 delta=10 paths=2\ntier=micro brief=micro cause=b estimate=1 delta=1 paths=1\n",
    )
    .unwrap();
    let mut other = launch_request("KEN-2143", runner.state_dir());
    other["brief_file"] = json!(brief.display().to_string());
    let report = effect_report(&runner.op_fleet(&other));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(
        report["lane"].get("tier").is_some_and(Value::is_null),
        "two lines that differ state no tier: {}",
        report["lane"]
    );
    assert_eq!(
        report["lane"]["tier_inputs"],
        json!({"estimate": null, "delta": null, "paths": null})
    );
    std::fs::write(
        &brief,
        "/orch micro KEN-2182\ntier=micro brief=micro cause=estimate estimate=1 delta=4 paths=1\n",
    )
    .unwrap();
    let mut micro = launch_request("KEN-2182", runner.state_dir());
    micro["brief_file"] = json!(brief.display().to_string());
    let report = effect_report(&runner.op_fleet(&micro));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["lane"]["tier"], "micro", "{}", report["lane"]);
    let inputs = json!({"estimate": 1, "delta": 4, "paths": 1});
    assert_eq!(report["lane"]["tier_inputs"], inputs, "{}", report["lane"]);
    let mut fleet = runner.fleet();
    let micro_row = fleet["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .position(|l| l["item"] == "KEN-2182")
        .unwrap();
    fleet["lanes"][micro_row]["status"] = json!("stopped");
    fleet["lanes"][micro_row]["launch"] = Value::Null;
    runner.write_fleet(&fleet);
    std::fs::write(&brief, "/orch start KEN-2182 Work unattended.\n").unwrap();
    let report = effect_report(&runner.op_fleet(&micro));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(
        (&report["lane"]["tier"], &report["lane"]["tier_inputs"]),
        (&json!("micro"), &inputs),
        "a relaunch on the start brief keeps the first launch's tier: {}",
        report["lane"]
    );
    let closed = effect_report(&runner.op_fleet(&terminal_close("KEN-2182")));
    assert_eq!(closed["lane"]["status"], "done", "{closed}");
    std::fs::write(
        &brief,
        "/orch small KEN-2182\ntier=small brief=small cause=estimate estimate=2 delta=40 paths=3\n",
    )
    .unwrap();
    let report = effect_report(&runner.op_fleet(&micro));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(
        (&report["lane"]["tier"], &report["lane"]["tier_inputs"]),
        (
            &json!("small"),
            &json!({"estimate": 2, "delta": 40, "paths": 3})
        ),
        "the next phase over a done record records its own brief's tier: {}",
        report["lane"]
    );
}

/// A lane bound to no obligation leaves its cycle's lineage unknown.
/// Through the real `launch-lane` and the real `close-lane`: a launch
/// naming the item's obligation records it; the item's next phase naming
/// none keeps it, and one naming another is refused `obligation-conflict`
/// with nothing written; a first launch naming neither an obligation nor a
/// repository records none, and its record takes the obligation a later
/// launch names; a parent named without its pair is refused
/// `request-invalid` with nothing written. A first launch naming a
/// repository and no obligation records the item as its own parent; a
/// relaunch and the next phase keep it, the cycle recorder copies it into
/// the cycle, a later launch naming the same is admitted and keeps it, and
/// one naming another parent or another repository is refused
/// `obligation-conflict` with nothing written.
#[test]
fn the_launch_binds_the_items_obligation_and_its_cycle_records_it() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let obligation = json!({
        "repo": "o/r", "item": "KEN-2141", "parent_repo": "o/p", "parent_item": "KEN-2136",
    });
    let mut request = launch_request("KEN-2141", runner.state_dir());
    request["obligation"] = obligation.clone();
    let report = effect_report(&runner.op_fleet(&request));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(
        report["lane"]["obligation"], obligation,
        "{}",
        report["lane"]
    );
    effect_report(&runner.op_fleet(&terminal_close("KEN-2141")));
    let report = effect_report(&runner.op_fleet(&launch_request("KEN-2141", runner.state_dir())));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(
        report["lane"]["obligation"], obligation,
        "a launch naming none keeps the bound lineage: {}",
        report["lane"]
    );
    effect_report(&runner.op_fleet(&terminal_close("KEN-2141")));
    let before = runner.fleet();
    let mut other = request.clone();
    other["obligation"]["parent_item"] = json!("KEN-2183");
    let out = runner.op_fleet(&other);
    let answer = reply(&out);
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["refusal"]["key"], "obligation-conflict", "{answer}");
    assert_eq!(runner.fleet(), before, "a refused launch writes nothing");
    let unbound = effect_report(&runner.op_fleet(&launch_request("KEN-2183", runner.state_dir())));
    assert_eq!(unbound["intent"]["outcome"], "confirmed", "{unbound}");
    assert!(
        unbound["lane"].get("obligation").is_none(),
        "{}",
        unbound["lane"]
    );
    effect_report(&runner.op_fleet(&terminal_close("KEN-2183")));
    let mut bind_later = launch_request("KEN-2183", runner.state_dir());
    let later = json!({
        "repo": "o/r", "item": "KEN-2183", "parent_repo": null, "parent_item": null,
    });
    bind_later["obligation"] = later.clone();
    let bound = effect_report(&runner.op_fleet(&bind_later));
    assert_eq!(
        bound["lane"]["obligation"], later,
        "a record binding none takes the named obligation: {}",
        bound["lane"]
    );
    effect_report(&runner.op_fleet(&terminal_close("KEN-2183")));
    let before = runner.fleet();
    let mut half = launch_request("KEN-2134", runner.state_dir());
    half["obligation"] = json!({
        "repo": "o/r", "item": "KEN-2134", "parent_repo": "o/p", "parent_item": null,
    });
    let answer = reply(&runner.op_fleet(&half));
    assert_eq!(answer["refusal"]["key"], "request-invalid", "{answer}");
    assert_eq!(runner.fleet(), before, "a half-named parent writes nothing");
    let stop = |item: &str| {
        let mut fleet = runner.fleet();
        for lane in fleet["lanes"].as_array_mut().unwrap() {
            if lane["item"] == item {
                lane["status"] = json!("stopped");
                lane["launch"] = Value::Null;
            }
        }
        runner.write_fleet(&fleet);
    };
    let mut first = launch_request("KEN-2184", runner.state_dir());
    first["repo"] = json!("O/R");
    let own =
        json!({"repo": "o/r", "item": "KEN-2184", "parent_repo": "o/r", "parent_item": "KEN-2184"});
    let report = effect_report(&runner.op_fleet(&first));
    assert_eq!(
        report["lane"]["obligation"], own,
        "a first launch naming a repository records its own item: {}",
        report["lane"]
    );
    effect_report(&runner.op_fleet(&terminal_close("KEN-2184")));
    let report = effect_report(&runner.op_fleet(&first));
    assert_eq!(
        report["lane"]["obligation"], own,
        "the next phase keeps it: {}",
        report["lane"]
    );
    stop("KEN-2184");
    let report = effect_report(&runner.op_fleet(&launch_request("KEN-2184", runner.state_dir())));
    assert_eq!(
        report["lane"]["obligation"], own,
        "a relaunch keeps it: {}",
        report["lane"]
    );
    // The close verb over the record the launch wrote, left stopped as a
    // kept sandbox leaves it, its delivery a direct push in the project's
    // checkout (the state directory) whose push log is unread: the cycle
    // the close records reads the launch's binding.
    stop("KEN-2184");
    let state = runner.state_dir().display().to_string();
    let out = program("git")
        .args(["-C", &state, "commit", "-q", "--allow-empty", "-m", "work"])
        .output()
        .unwrap();
    assert!(out.status.success(), "git commit: {}", stderr(&out));
    let head = program("git")
        .args(["-C", &state, "rev-parse", "HEAD"])
        .output()
        .unwrap();
    let head = String::from_utf8_lossy(&head.stdout).trim().to_owned();
    let answer = reply(&runner.op_fleet(
        &json!({"op": "close-lane", "item": "KEN-2184", "delivery": {"commit": {"commit": head}}}),
    ));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    let lane = runner.fleet()["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["item"] == "KEN-2184")
        .cloned()
        .unwrap();
    assert_eq!(
        lane["cycle"]["obligation"], own,
        "the cycle reads the launch's binding: {lane}"
    );
    let mut named = launch_request("KEN-2184", runner.state_dir());
    named["obligation"] = own.clone();
    let report = effect_report(&runner.op_fleet(&named));
    assert_eq!(
        report["lane"]["obligation"], own,
        "the same lineage stated again keeps it: {}",
        report["lane"]
    );
    effect_report(&runner.op_fleet(&terminal_close("KEN-2184")));
    let before = runner.fleet();
    for stated in [
        json!({"repo": "o/r", "item": "KEN-2184", "parent_repo": "o/p", "parent_item": "KEN-2136"}),
        json!({"repo": "o/x", "item": "KEN-2184", "parent_repo": "o/r", "parent_item": "KEN-2184"}),
    ] {
        named["obligation"] = stated.clone();
        let answer = reply(&runner.op_fleet(&named));
        assert_eq!(
            answer["refusal"]["key"], "obligation-conflict",
            "{stated}: {answer}"
        );
        assert_eq!(
            runner.fleet(),
            before,
            "{stated}: another lineage writes nothing"
        );
    }
}

/// One origin for the fleet's checkout and a lane's: a clone of the
/// fleet's repository, which its launch is bound to.
fn fleet_origin(checkouts: &[&Path]) {
    for checkout in checkouts {
        let out = program("git")
            .arg("-C")
            .arg(checkout)
            .args([
                "config",
                "remote.origin.url",
                "https://github.com/o/fleet.git",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
    }
}

/// A lane briefed without the unattended words asks its questions in a chat
/// nobody reads, and a lane told its output mode only by a skill it reads
/// later writes its first reply under no mode. Through the real
/// `launch-lane`, on every launch path: the brief reaches the harness's
/// line closed by the unattended words, once, on a line after the brief's
/// own, then by the sentence of the resolved `ORCH_LANE_OUTPUT`, once, on
/// the last line, the quiet sentence where the setting is unset. The paths:
/// a fresh local launch on each harness; a Claude brief that already
/// carries the words, at its end or on its first line before an item-tier
/// line; the watch's wall relaunch brief, in the form
/// `watch/lanes.rs::start_brief` writes, pinned here so a change to that
/// form is read against this row; the model recovery's continuation,
/// in the form `effects/lane_model.rs::continuation` writes; a local relaunch
/// that resumes its bound session; a hosted lane, through the runtime's
/// provider call to the shipped ssh provider.
#[test]
fn every_lane_brief_states_its_resolved_lane_output_once() {
    let text = |path: &str| {
        std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path))
            .unwrap()
            .trim_end()
            .to_owned()
    };
    let words = text("src/watch/unattended.txt");
    let words = words.as_str();
    let quiet = text("src/effects/lane-output-quiet.txt");
    let normal = text("src/effects/lane-output-normal.txt");
    let closed = |brief: &str, mode: Option<&str>| {
        let brief = if brief.contains(words) {
            brief.to_owned()
        } else {
            format!("{brief}\n{words}")
        };
        let sentence = if mode == Some("normal") {
            &normal
        } else {
            &quiet
        };
        format!("{brief}\n{sentence}")
    };
    let continuation = "Resume the orch workflow for KEN-2143 from where this session stopped. Run .agents/skills/mailbox/scripts/lane-mail inbox --item KEN-2143 first and act on every envelope it prints, answers and directives alike, as its text directs, then re-arm your mailbox monitor on .agents/skills/mailbox/scripts/lane-mail watch --item KEN-2143 through your harness background wake.\n".to_owned();
    let cases: [(&str, &str, Option<&str>); 9] = [
        ("claude", "/orch start KEN-2143", None),
        (
            "codex",
            "Read .agents/skills/orch/SKILL.md and run orch start KEN-2143.",
            Some("normal"),
        ),
        (
            "copilot",
            "Read .agents/skills/orch/SKILL.md and run orch start KEN-2143.",
            None,
        ),
        ("pi", "/skill:orch start KEN-2143", Some("normal")),
        ("claude", "/orch start KEN-2143 WORDS", None),
        (
            "claude",
            "/orch small KEN-2143 WORDS\ntier=small brief=small cause=estimate estimate=2 delta=40 paths=3",
            Some("quiet"),
        ),
        (
            "codex",
            "Read .agents/skills/orch/SKILL.md and execute the orch start workflow for KEN-2143. WORDS",
            Some("normal"),
        ),
        ("pi", "/skill:orch start KEN-2143 WORDS", None),
        ("claude", continuation.trim_end(), Some("normal")),
    ];
    for (harness, brief, mode) in cases {
        let brief = brief.replace("WORDS", words);
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner::new(&server, "stub-record");
        runner.verify = Some(1);
        runner.init_fleet();
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        runner
            .env
            .push(("HOME".to_owned(), home.display().to_string()));
        runner.env.push((
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!(
                "{harness}={}",
                fixtures().join("stub-record").join(harness).display()
            ),
        ));
        let work = runner.state_dir().to_path_buf();
        let mut request = launch_request("KEN-2143", &work);
        request["harness"] = json!(harness);
        match harness {
            "claude" => {}
            "copilot" => {
                let tools = dir.path().join("tools");
                std::fs::create_dir_all(&tools).unwrap();
                runner.tools = Some(tools.clone());
                plant_copilot_hooks(&work.join(".github/hooks"));
                plant_hooks_off(&tools, json!({"stdout": r#"{"switched_off_by": null}"#}));
                let copilot_home = dir.path().join("copilot");
                std::fs::create_dir_all(&copilot_home).unwrap();
                request["account"] = json!(copilot_home.display().to_string());
            }
            "pi" => {
                pi_root_ready(&home.join(".pi/agent"));
                request.as_object_mut().unwrap().remove("account");
            }
            _ => {
                request.as_object_mut().unwrap().remove("account");
            }
        }
        let file = dir.path().join("brief.md");
        std::fs::write(&file, format!("{brief}\n")).unwrap();
        request["brief_file"] = json!(file.display().to_string());
        let setting: Vec<(&str, &str)> =
            mode.map(|m| ("ORCH_LANE_OUTPUT", m)).into_iter().collect();
        let report = effect_report(&runner.op_fleet_env(&request, &setting));
        assert_ne!(report["intent"]["outcome"], "failed", "{harness}: {report}");
        let recorded = launch_record_of(&work);
        let carried: Vec<&str> = recorded["argv"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .filter(|arg| arg.contains(words))
            .collect();
        let expected = armed(closed(&brief, mode), harness, "KEN-2143");
        assert_eq!(
            carried,
            [expected.as_str()],
            "{harness}: the brief the line carries: {recorded}"
        );
        assert_eq!(
            carried[0].matches(words).count(),
            1,
            "{harness}: the words once: {recorded}"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::ssh(&server, dir.path());
    // The recording harness on the host.
    std::fs::remove_file(world.tools.join("claude")).unwrap();
    std::os::unix::fs::symlink(
        fixtures().join("stub-record/claude"),
        world.tools.join("claude"),
    )
    .unwrap();
    let brief = dir.path().join("hosted-brief.md");
    std::fs::write(&brief, "Review the hosted change.\n").unwrap();
    let mut request = world.request();
    request["brief_file"] = json!(brief.display().to_string());
    let report = effect_report(
        &world
            .runner
            .op_fleet_env(&request, &[("ORCH_LANE_OUTPUT", "normal")]),
    );
    assert_ne!(report["intent"]["outcome"], "failed", "hosted: {report}");
    let recorded = launch_record_of(&world.host_path);
    let expected = armed(
        closed("Review the hosted change.", Some("normal")),
        "claude",
        "KEN-2134",
    );
    assert!(
        recorded["argv"]
            .as_array()
            .unwrap()
            .iter()
            .any(|arg| arg == &json!(expected)),
        "hosted: the brief the host's line carries: {recorded}"
    );
    // A relaunch on the account its bound session ran under resumes that
    // session with the brief as its next prompt: the file the line reads.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-resume");
    runner.init_fleet();
    plant_fixture_origin(runner.state_dir());
    let account = dir.path().join("account");
    std::fs::create_dir_all(&account).unwrap();
    plant_credential(&account);
    let file = dir.path().join("brief.md");
    std::fs::write(&file, &continuation).unwrap();
    let request = json!({
        "op": "launch-lane",
        "item": "KEN-2143",
        "harness": "claude",
        "mail_root": runner.state_dir().display().to_string(),
        "account": account.display().to_string(),
        "model": "claude-fable-5-1",
        "effort": "high",
        "class": CLASS,
        "class_reason": CLASS_REASON,
        "brief_file": file.display().to_string(),
    });
    let first = effect_report(&runner.op_fleet(&request));
    assert_eq!(first["intent"]["outcome"], "confirmed", "{first}");
    effect_report(&runner.op_fleet(&terminal_close("KEN-2143")));
    let resumed = effect_report(&runner.op_fleet(&request));
    assert_eq!(
        resumed["intent"]["observation"]["route"], "resume",
        "{resumed}"
    );
    let held = runner.state_dir().join("intents").join(format!(
        "{}.brief",
        resumed["intent"]["id"].as_str().unwrap()
    ));
    assert_eq!(
        std::fs::read_to_string(&held).unwrap().trim_end(),
        armed(closed(continuation.trim_end(), None), "claude", "KEN-2143"),
        "resume: the brief the resumed line reads"
    );
}

/// The line a lane brief on `harness` closes with to arm the mailbox
/// monitor of `item`, as the lane reads it: none for Codex and Pi.
fn arm_line(harness: &str, item: &str) -> Option<String> {
    match harness {
        "claude" => Some(format!(
            "As your first step, arm your mailbox monitor: a Monitor on .agents/skills/mailbox/scripts/lane-mail watch --item {item}, re-armed at each expiry; run the lane-mail inbox command each of its announcements prints."
        )),
        "copilot" => Some(format!(
            "As your first step, arm your mailbox monitor: .agents/skills/mailbox/scripts/lane-mail watch --once --item {item} as a background command, re-armed after each exit once the lane-mail inbox command it printed has run."
        )),
        _ => None,
    }
}

/// `closed`, a brief ending on its mode sentence, with the arm line of
/// `harness` for `item` on the line before that sentence.
fn armed(closed: String, harness: &str, item: &str) -> String {
    match (arm_line(harness, item), closed.rsplit_once('\n')) {
        (Some(line), Some((head, sentence))) => format!("{head}\n{line}\n{sentence}"),
        (Some(_), None) | (None, _) => closed,
    }
}

/// A lane told nothing of the paths its launch admitted edits outside them
/// before it asks, so two lanes can change one file before the judge reads
/// either. Through the real `launch-lane`: a brief naming paths reaches the
/// harness's line closed by the record's touched set, sorted, as one
/// `Admitted paths:` line on the line after the brief's own, before the
/// unattended words.
#[test]
fn a_lane_brief_names_the_paths_its_launch_admitted() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-record");
    runner.verify = Some(1);
    runner.init_fleet();
    runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!("claude={}", fixtures().join("stub-record/claude").display()),
    ));
    let work = runner.state_dir().to_path_buf();
    let file = dir.path().join("brief.md");
    std::fs::write(&file, "/orch start KEN-2143 on `src/b.sh` and `src/a.sh`\n").unwrap();
    let mut request = launch_request("KEN-2143", &work);
    request["brief_file"] = json!(file.display().to_string());
    let report = effect_report(&runner.op_fleet(&request));
    assert_ne!(report["intent"]["outcome"], "failed", "{report}");
    let recorded = launch_record_of(&work);
    let brief = recorded["argv"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .find(|arg| arg.starts_with("/orch start KEN-2143"))
        .unwrap_or_else(|| panic!("no brief on the line: {recorded}"));
    let lines: Vec<&str> = brief.lines().collect();
    assert_eq!(
        lines[..2],
        [
            "/orch start KEN-2143 on `src/b.sh` and `src/a.sh`",
            r#"Admitted paths: ["src/a.sh","src/b.sh"]"#,
        ],
        "{brief}"
    );
}

/// A launch that names no brief file opens its lane on the start brief,
/// never on nothing, and the brief closes with its harness's arm line,
/// once, before the mode sentence: a lane told nothing of its mailbox
/// monitor gets its overseer's mail only at its turn ends. Through the real
/// `launch-lane`, reading the brief the recording harness got: a fresh
/// local launch on Claude Code, Copilot CLI and Codex (which arms nothing),
/// and a hosted Claude relaunch over the record its first launch left.
#[test]
fn a_launch_with_no_brief_file_starts_its_lane_on_the_armed_start_brief() {
    let text = |path: &str| {
        std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path))
            .unwrap()
            .trim_end()
            .to_owned()
    };
    let words = text("src/watch/unattended.txt");
    let quiet = text("src/effects/lane-output-quiet.txt");
    let prose =
        "Read .agents/skills/orch/SKILL.md and execute the orch start workflow for KEN-2143.";
    let cases = [
        ("claude", format!("/orch start KEN-2143 {words}")),
        ("copilot", format!("{prose} {words}")),
        ("codex", format!("{prose} {words}")),
    ];
    for (harness, start) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner::new(&server, "stub-record");
        runner.verify = Some(1);
        runner.init_fleet();
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        runner
            .env
            .push(("HOME".to_owned(), home.display().to_string()));
        runner.env.push((
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!(
                "{harness}={}",
                fixtures().join("stub-record").join(harness).display()
            ),
        ));
        let work = runner.state_dir().to_path_buf();
        let mut request = launch_request("KEN-2143", &work);
        request["harness"] = json!(harness);
        if harness == "copilot" {
            let tools = dir.path().join("tools");
            std::fs::create_dir_all(&tools).unwrap();
            runner.tools = Some(tools.clone());
            plant_copilot_hooks(&work.join(".github/hooks"));
            plant_hooks_off(&tools, json!({"stdout": r#"{"switched_off_by": null}"#}));
            let copilot_home = dir.path().join("copilot");
            std::fs::create_dir_all(&copilot_home).unwrap();
            request["account"] = json!(copilot_home.display().to_string());
        } else if harness == "codex" {
            request.as_object_mut().unwrap().remove("account");
        }
        let report = effect_report(&runner.op_fleet(&request));
        assert_ne!(report["intent"]["outcome"], "failed", "{harness}: {report}");
        let recorded = launch_record_of(&work);
        let carried: Vec<&str> = recorded["argv"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .filter(|arg| arg.contains(words.as_str()))
            .collect();
        let expected = armed(format!("{start}\n{quiet}"), harness, "KEN-2143");
        assert_eq!(
            carried,
            [expected.as_str()],
            "{harness}: the brief the line carries: {recorded}"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let world = HostedLaunch::ssh(&server, dir.path());
    world.launched_and_retired();
    std::fs::remove_file(world.tools.join("claude")).unwrap();
    std::os::unix::fs::symlink(
        fixtures().join("stub-record/claude"),
        world.tools.join("claude"),
    )
    .unwrap();
    let report = effect_report(&world.runner.op_fleet(&world.request()));
    assert_eq!(report["intent"]["outcome"], "confirmed", "hosted: {report}");
    let recorded = launch_record_of(&world.host_path);
    let expected = armed(
        format!("/orch start KEN-2134 {words}\n{quiet}"),
        "claude",
        "KEN-2134",
    );
    assert!(
        recorded["argv"]
            .as_array()
            .unwrap()
            .iter()
            .any(|arg| arg == &json!(expected)),
        "hosted relaunch: the brief the host's line carries: {recorded}"
    );
    effect_report(&world.runner.op_fleet(&terminal_close("KEN-2134")));
}

/// An `ORCH_LANE_OUTPUT` the brief cannot state, a typo of either word,
/// would start a lane under a mode the owner never chose. Through the real
/// `launch-lane`: the launch refuses `setting-invalid` naming the key and
/// the value before any intent is recorded or any harness starts.
#[test]
fn a_lane_output_outside_its_words_refuses_the_launch_before_any_record() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-record");
    runner.init_fleet();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    runner
        .env
        .push(("HOME".to_owned(), home.display().to_string()));
    runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!(
            "claude={}",
            fixtures().join("stub-record").join("claude").display()
        ),
    ));
    let work = runner.state_dir().to_path_buf();
    let file = dir.path().join("brief.md");
    std::fs::write(&file, "/orch start KEN-2143\n").unwrap();
    let mut request = launch_request("KEN-2143", &work);
    request["brief_file"] = json!(file.display().to_string());
    let before = runner.fleet();
    let answer = reply(&runner.op_fleet_env(&request, &[("ORCH_LANE_OUTPUT", "verbose")]));
    assert_eq!(answer["refusal"]["key"], "setting-invalid", "{answer}");
    assert_eq!(
        answer["refusal"]["fields"],
        json!([["key", "ORCH_LANE_OUTPUT"], ["value", "verbose"]]),
        "{answer}"
    );
    assert_eq!(runner.fleet(), before, "a refusal writes nothing");
    assert!(
        !work.join("launch-record.json").exists(),
        "no harness started"
    );
}

/// The review inside a lane judges independence by the model the lane
/// declares: a Copilot CLI or Pi session has no other identity it can read,
/// and a Claude Code or Codex session is detected by the review itself.
/// Through the real `launch-lane`, on a fleet server whose environment
/// carries an opener's model declaration and Codex compaction reading.
/// Copilot CLI and Pi declare the pinned model. Claude Code and Codex
/// declare no model, and Codex gets its own compaction reading.
#[test]
fn a_lane_declares_its_pinned_model_to_the_review_and_never_its_openers() {
    let cases: [(&str, &str, Option<&str>); 4] = [
        ("claude", "claude-fable-5-1", None),
        ("codex", "gpt-5.5", None),
        ("copilot", "claude-opus-5", Some("claude-opus-5")),
        ("pi", "claude-fable-5-1", Some("claude-fable-5-1")),
    ];
    for (harness, model, declared) in cases {
        let case = format!("{harness} {model}");
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        for (name, value) in [
            ("SECOND_OPINION_CURRENT_MODEL", "the opener's model"),
            ("ORCH_COMPACTION_OVERRIDES", "the opener's reading"),
        ] {
            let out = tmux(&server.socket, &["set-environment", "-g", name, value]);
            assert!(out.status.success(), "{case}: {}", stderr(&out));
        }
        let mut runner = Runner::new(&server, "stub-record");
        runner.verify = Some(1);
        runner.init_fleet();
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        runner
            .env
            .push(("HOME".to_owned(), home.display().to_string()));
        runner.env.push((
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!(
                "{harness}={}",
                fixtures().join("stub-record").join(harness).display()
            ),
        ));
        let work = runner.state_dir().to_path_buf();
        let mut request = launch_request("KEN-2137", &work);
        request["harness"] = json!(harness);
        match harness {
            "copilot" => {
                let tools = dir.path().join("tools");
                std::fs::create_dir_all(&tools).unwrap();
                runner.tools = Some(tools.clone());
                plant_copilot_hooks(&work.join(".github/hooks"));
                plant_hooks_off(&tools, json!({"stdout": r#"{"switched_off_by": null}"#}));
                let copilot_home = dir.path().join("copilot");
                std::fs::create_dir_all(&copilot_home).unwrap();
                request["account"] = json!(copilot_home.display().to_string());
            }
            "pi" => {
                pi_root_ready(&home.join(".pi/agent"));
                request.as_object_mut().unwrap().remove("account");
            }
            _ => {
                request.as_object_mut().unwrap().remove("account");
            }
        }
        request["model"] = json!(model);
        let report = effect_report(&runner.op_fleet(&request));
        assert_ne!(report["intent"]["outcome"], "failed", "{case}: {report}");
        let opened = &launch_record_of(&work)["opened"];
        assert_eq!(
            opened["SECOND_OPINION_CURRENT_MODEL"],
            declared.map_or(Value::Null, |m| json!(m)),
            "{case}: the model the session declares: {opened}"
        );
        if harness == "codex" {
            let reading = opened["ORCH_COMPACTION_OVERRIDES"].as_str().unwrap_or("");
            let reading: Value = serde_json::from_str(reading)
                .unwrap_or_else(|e| panic!("{case}: the line's own reading {reading:?}: {e}"));
            assert_eq!(reading["harness"], "codex", "{case}: {opened}");
        }
    }
}

/// The launch record the record stubs write in `cwd`, read once it stands:
/// the stub writes it from its own process after the launch answers.
fn launch_record_of(cwd: &Path) -> Value {
    let path = cwd.join("launch-record.json");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(record) = serde_json::from_str::<Value>(&text)
        {
            return record;
        }
        assert!(
            Instant::now() < deadline,
            "no launch record at {}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A `gh` fixture's answer to the repository resolver's `gh repo view` in a
/// checkout whose origin is a local path, as `gh` answers in a GitHub
/// checkout of [`FIXTURE_REPO`]; where the origin names GitHub, it answers
/// nothing and the resolver reads the origin.
const GH_REPO_VIEW: &str = "if [ \"$1 $2\" = 'repo view' ]; then\n  case \"$(git remote get-url origin 2>/dev/null)\" in https://github.com/*) exit 4 ;; esac\n  echo o/r; exit 0\nfi\n";

/// The [`Confined`] world's `gh`, answering the resolver's `gh repo view`
/// by `repo_view`: its token read takes `GH_TOKEN` first, else the login on
/// the session bus.
fn confined_gh(repo_view: &str) -> String {
    format!(
        "#!/bin/sh\nif [ \"$1 $2\" = \"auth token\" ]; then\n  if [ -n \"${{GH_TOKEN:-}}\" ]; then printf '%s\\n' \"$GH_TOKEN\"; exit 0; fi\n  if [ -S \"${{XDG_RUNTIME_DIR:-/none}}/bus\" ]; then echo bus-login-token; exit 0; fi\n  echo 'no oauth token found for github.com' >&2; exit 1\nfi\n{repo_view}exit 4\n"
    )
}

/// A harness stand-in that writes what the lane reaches into a probe file
/// in its working directory, then runs `harness`: the display and the bus,
/// a file made in each of `PROBE_SEATS`' folders, an append to each of
/// `PROBE_FILES`, the runtime cache it names, `PROBE_RUN` and `gh`'s token.
#[cfg(target_os = "linux")]
fn probe_script(harness: &Path) -> String {
    format!(
        "#!/bin/bash\n[ \"${{1:-}}\" != --version ] || exec '{harness}' \"$@\"\nexec 3>&1 > \"${{PROBE_OUT:-$PWD}}/probe-$AGENT_RUNTIME_LAUNCH_AGENT-$$.txt\" 2>&1\necho started\n{{\n  tmux -S \"${{XDG_RUNTIME_DIR:-/none}}/${{WAYLAND_DISPLAY:-none}}\" has-session 2>/dev/null && echo display=reached || echo display=refused\n  [ -e \"${{XDG_RUNTIME_DIR:-/none}}/bus\" ] && echo bus=visible || echo bus=hidden\n  for seat in ${{PROBE_SEATS:-}}; do touch \"$seat/probe\" 2>/dev/null && echo \"seat=${{seat##*/}} written\" || echo \"seat=${{seat##*/}} refused\"; done\n  for file in ${{PROBE_FILES:-}}; do (: >> \"$file\") 2>/dev/null && echo \"file=${{file##*/}} written\" || echo \"file=${{file##*/}} refused\"; done\n  echo \"cache=${{AGENT_RUNTIME_CACHE:-none}}\"\n  eval \"${{PROBE_PRIVACY:-:}}\"\n  [ -z \"${{PROBE_RUN:-}}\" ] || eval \"$PROBE_RUN\"\n  echo \"gh=$(gh auth token 2>/dev/null || echo none)\"\n}}\nexec '{harness}' \"$@\" >&3 2>&3 3>&-\n",
        harness = harness.display()
    )
}

#[cfg(target_os = "linux")]
const PRIVATE_FIXTURES: &[&str] = &[
    ".config/gh/fixture",
    ".ssh/fixture",
    ".config/chromium/Default/fixture",
    ".password-store/fixture",
    ".local/share/keyrings/fixture",
    ".other-account/fixture",
    "other-worker/mailbox/fixture",
    "other-repository/fixture",
    "private-top-level",
];

/// A launch world for the confinement's rows: the fleet server, a runtime
/// folder the launch hides (a socket standing for the session bus, a
/// second private server at `wayland-1` standing for the display, Fleet's
/// token for the checkout's repository), a `gh` that answers the bus's
/// login, `GH_TOKEN` before it, and a probe harness
/// that writes what it reached into `probe-<item>.txt` in its worktree, or
/// in the folder `PROBE_OUT` names, then runs the confirming stub. The
/// world, its state directory with it, stands outside `/tmp`
/// ([`outside_tmp`]). The installed test scripts used by the harness stubs
/// are named inputs outside that worktree.
#[cfg(target_os = "linux")]
struct Confined {
    _display: Server,
    dir: tempfile::TempDir,
    server: Server,
    runner: Runner,
    _bus: std::os::unix::net::UnixListener,
}

#[cfg(target_os = "linux")]
impl Confined {
    fn new() -> Confined {
        let (dir, _) = outside_tmp();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner {
            dir: outside_tmp().0,
            ..Runner::new(&server, "stub-confirm")
        };
        runner.verify = Some(30);
        runner.init_fleet();
        let root = runner.state_dir().to_path_buf();
        let runtime = dir.path().join("rt");
        std::fs::create_dir_all(&runtime).unwrap();
        plant_fleet_token(&runtime, FIXTURE_REPO);
        let bus = std::os::unix::net::UnixListener::bind(runtime.join("bus")).unwrap();
        let display = Server::start_on_socket(runtime.join("wayland-1"), "display");
        let tools = root.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        write_executable(&tools.join("gh"), confined_gh(GH_REPO_VIEW));
        let probe = root.join("probe").join("claude");
        std::fs::create_dir_all(probe.parent().unwrap()).unwrap();
        write_executable(&probe, probe_script(&stub("stub-confirm")));
        runner.stub = probe;
        runner.tools = Some(tools.clone());
        runner.env.extend([
            ("XDG_RUNTIME_DIR".to_owned(), runtime.display().to_string()),
            (
                "ORCH_LANE_READABLE".to_owned(),
                fixtures().display().to_string(),
            ),
        ]);
        let path = tmux(&server.socket, &["show-environment", "-g", "PATH"]);
        let path = String::from_utf8_lossy(&path.stdout);
        let path = path.trim().trim_start_matches("PATH=");
        for (name, value) in [
            ("PATH", format!("{}:{path}", tools.display())),
            ("XDG_RUNTIME_DIR", runtime.display().to_string()),
            ("WAYLAND_DISPLAY", "wayland-1".to_owned()),
        ] {
            // The session's own: tmux records a display name its creating
            // client lacked as removed in the session, over the global one.
            let out = tmux(
                &server.socket,
                &["set-environment", "-t", &server.session, name, &value],
            );
            assert!(out.status.success(), "{name}: {}", stderr(&out));
        }
        Confined {
            _display: display,
            dir,
            server,
            runner,
            _bus: bus,
        }
    }

    /// Launch `request` and answer its report, refusing an unconfirmed one.
    fn launch(&self, request: &Value) -> Value {
        let report = effect_report(&self.runner.op_fleet(request));
        assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
        report
    }

    /// The probe's lines for `item`, one file per launch, once `launches`
    /// of them are whole, bounded: a resumed launch confirms by its
    /// session, which can stand before the probe has run.
    fn probe(&self, item: &str, launches: usize) -> String {
        self.probe_in(self.runner.state_dir(), item, launches)
    }

    /// [`Confined::probe`] for a lane whose worktree is `worktree`.
    fn probe_in(&self, worktree: &Path, item: &str, launches: usize) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let mut text = String::new();
            for entry in std::fs::read_dir(worktree).unwrap() {
                let entry = entry.unwrap();
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&format!("probe-{item}-"))
                {
                    text.push_str(&std::fs::read_to_string(entry.path()).unwrap_or_default());
                }
            }
            if text.lines().filter(|l| l.starts_with("gh=")).count() >= launches {
                return text;
            }
            assert!(
                Instant::now() < deadline,
                "probe {launches} of {item}: {text} {:?}",
                std::fs::read_dir(worktree)
                    .unwrap()
                    .map(|e| e.unwrap().file_name())
                    .collect::<Vec<_>>()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The folders the probe creates a file in.
    fn seat_env(&self, seats: &str) {
        self.probe_env("PROBE_SEATS", seats);
    }

    /// The files the probe opens to append nothing to.
    fn file_env(&self, files: &str) {
        self.probe_env("PROBE_FILES", files);
    }

    fn probe_env(&self, name: &str, value: &str) {
        let out = tmux(&self.server.socket, &["set-environment", "-g", name, value]);
        assert!(out.status.success(), "{}", stderr(&out));
    }

    fn plant_private_inputs(&mut self, home: &Path) {
        self.runner
            .env
            .push(("HOME".into(), home.display().to_string()));
        self.probe_env("HOME", home.to_str().unwrap());
        for (name, relative) in [
            ("XDG_CONFIG_HOME", ".config"),
            ("XDG_CACHE_HOME", ".cache"),
            ("XDG_DATA_HOME", ".local/share"),
            ("XDG_STATE_HOME", ".local/state"),
        ] {
            let path = home.join(relative);
            self.runner
                .env
                .push((name.into(), path.display().to_string()));
            self.probe_env(name, path.to_str().unwrap());
        }
        let mut probe = String::from(
            "if touch \"$HOME/fixture-write\" 2>/dev/null; then echo home=written; else echo home=read-only; fi\n",
        );
        for name in PRIVATE_FIXTURES {
            let file = home.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "planted control").unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "planted control");
            probe.push_str(&format!("if cat -- '{}' >/dev/null; then echo 'read={name}'; else echo 'denied={name}'; fi\n", file.display()));
        }
        self.probe_env("PROBE_PRIVACY", &probe);
    }

    /// A linked worktree of the state directory's checkout, as a fleet
    /// lane's is, signed in as the account its launch names: its common git
    /// folder is the checkout's, outside the worktree.
    fn linked_worktree(&self, name: &str) -> PathBuf {
        let state = self.runner.state_dir();
        git(
            state,
            &[
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "base",
            ],
        );
        let wt = self.dir.path().join(name);
        git(
            state,
            &[
                "worktree",
                "add",
                "-q",
                &wt.display().to_string(),
                "-b",
                name,
            ],
        );
        plant_credential(&wt);
        link_private_file(state, &wt);
        wt
    }
}

#[cfg(target_os = "linux")]
fn assert_private_inputs(probe: &str) {
    assert!(probe.contains("home=read-only"), "{probe}");
    for name in PRIVATE_FIXTURES {
        assert!(
            probe.lines().any(|line| line == format!("denied={name}")),
            "{probe}"
        );
        assert!(
            probe
                .lines()
                .any(|line| line.starts_with("cat: ") && line.contains(name)),
            "{probe}"
        );
    }
}

#[test]
#[cfg(target_os = "linux")]
fn a_read_only_vgs_worker_can_check_its_repository_and_named_tool_paths() {
    let mut world = Confined::new();
    let home = world.dir.path().join("vgs-home");
    world.plant_private_inputs(&home);
    let wt = world.linked_worktree("vgs-reader");
    let main = world.runner.state_dir().to_path_buf();
    std::fs::write(main.join("kendex.settings.toml"), "# fixture settings\n").unwrap();
    std::fs::write(
        wt.join("kendex.settings.toml"),
        format!(
            "[env]\nORCH_LANE_READABLE = {:?}\n",
            home.join("private-top-level").display().to_string()
        ),
    )
    .unwrap();
    let linked = main.join("linked-package");
    std::fs::create_dir(&linked).unwrap();
    std::fs::write(linked.join("asset"), "fixture package").unwrap();
    std::os::unix::fs::symlink(&linked, wt.join("linked-package")).unwrap();
    let names = home.join(".config/vgshell/private-names");
    std::fs::create_dir_all(names.parent().unwrap()).unwrap();
    std::fs::write(&names, "fixture-name").unwrap();
    let mise = home.join(".local/share/mise");
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&mise).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(home.join(".config/mise")).unwrap();
    write_executable(&mise.join("node"), "#!/bin/sh\necho fixture-node\n");
    std::os::unix::fs::symlink(mise.join("node"), bin.join("node")).unwrap();
    let vgs_cache = home.join(".cache/vgshell/validate");
    let kendex_cache = home.join(".cache/kendex");
    let runtime = kendex_cache.join("agent-runtime");
    std::fs::create_dir_all(&vgs_cache).unwrap();
    std::fs::create_dir_all(&runtime).unwrap();
    std::fs::write(runtime.join("fixture"), "runtime cache").unwrap();
    let rustup = home.join(".rustup");
    std::fs::create_dir(&rustup).unwrap();
    std::fs::write(rustup.join("fixture"), "fixture toolchain").unwrap();
    let git_include = home.join(".config/git/fixture.inc");
    std::fs::create_dir_all(git_include.parent().unwrap()).unwrap();
    std::fs::write(
        home.join(".gitconfig"),
        "[include]\npath = .config/git/fixture.inc\n[includeIf \"hasconfig:remote.*.url:https://github.com/o/r.git\"]\npath = .config/git/remote.inc\n",
    )
    .unwrap();
    std::fs::write(git_include, "[user]\nname = Fixture Lane\n").unwrap();
    std::fs::write(
        home.join(".config/git/config"),
        "[include]\npath = xdg.inc\n",
    )
    .unwrap();
    std::fs::write(
        home.join(".config/git/xdg.inc"),
        "[fixture]\nxdg = included\n",
    )
    .unwrap();
    std::fs::write(
        home.join(".config/git/remote.inc"),
        "[fixture]\nremote = included\n",
    )
    .unwrap();
    git(
        &main,
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    );
    let alternate = world.dir.path().join("objects-repó");
    std::fs::create_dir(&alternate).unwrap();
    git(&alternate, &["init", "-q", "--bare"]);
    git(&alternate, &["config", "gc.auto", "0"]);
    git(&alternate, &["config", "maintenance.auto", "false"]);
    std::fs::write(alternate.join("fixture"), "alternate object").unwrap();
    let object = git(&alternate, &["hash-object", "-w", "fixture"]);
    let objects = alternate.join("objects");
    std::fs::write(
        main.join(".git/objects/info/alternates"),
        format!("{}\n", objects.display()),
    )
    .unwrap();
    let socket = world.dir.path().join("docker.sock");
    let _docker = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    assert!(std::os::unix::net::UnixStream::connect(&socket).is_ok());
    std::fs::create_dir_all(wt.join("tmp")).unwrap();
    std::os::unix::fs::symlink(&socket, wt.join("tmp/docker.sock")).unwrap();
    world.runner.env.extend([
        ("ORCH_LANE_READABLE".into(), format!("{}:{}:~/.config/vgshell/private-names:~/.local/share/mise:~/.config/mise:~/.local/bin", fixtures().display(), objects.display())),
        ("ORCH_LANE_WRITABLE".into(), "~/.cache/vgshell/validate:~/.cache/kendex".into()),
        ("WORKTREE_SYMLINKS".into(), "linked-package".into()),
    ]);
    world.probe_env("PROBE_OUT", wt.join("tmp").to_str().unwrap());
    world.probe_env(
        "PROBE_RUN",
        &format!(
            r#"
        if git rev-parse --verify HEAD >/dev/null &&
            test "$(git cat-file -p {object})" = 'alternate object' &&
            test "$(git config user.name)" = 'Fixture Lane' &&
            test "$(git config fixture.xdg)" = included &&
            test "$(git config fixture.remote)" = included &&
            test "$(cat linked-package/asset)" = 'fixture package' &&
            test -r '{main}/kendex.settings.toml' &&
            test "$(cat "$HOME/.config/vgshell/private-names")" = fixture-name &&
            test "$("$HOME/.local/bin/node")" = fixture-node &&
            test -r "$HOME/.rustup/fixture" &&
            test -r "$HOME/.cache/kendex/agent-runtime/fixture" &&
            touch "$HOME/.cache/vgshell/validate/lane-write" "$CARGO_HOME/lane-write" &&
            test ! -S tmp/docker.sock && test ! -e /dev/dri &&
            test ! -S "$XDG_RUNTIME_DIR/bus" && test ! -S "$XDG_RUNTIME_DIR/wayland-1"
        then echo vgs=passed; else echo vgs=failed; fi
    "#,
            main = main.display()
        ),
    );
    let mut request = launch_request("KEN-6728", &wt);
    request["read_only"] = json!(true);
    let launched = world.launch(&request);
    assert_eq!(
        launched["intent"]["observation"]["confinement"]["state"],
        "confined"
    );
    let probe = world.probe_in(&wt.join("tmp"), "KEN-6728", 1);
    assert_private_inputs(&probe);
    assert!(probe.contains("vgs=passed"), "{probe}");
    assert!(vgs_cache.join("lane-write").is_file());
}

#[test]
#[cfg(target_os = "linux")]
fn a_confined_setup_reads_the_selected_worktree_helper_and_its_library() {
    let mut world = Confined::new();
    let wt = world.linked_worktree("external-helper");
    git(&wt, &["config", "extensions.worktreeConfig", "true"]);
    git(
        &wt,
        &[
            "config",
            "--worktree",
            "kendex-worktree.checkoutMode",
            "claim",
        ],
    );
    let helper = world.runner.state_dir().join("helper");
    std::fs::create_dir_all(helper.join("lib")).unwrap();
    let cli = helper.join("selected");
    std::fs::write(helper.join("lib/reuse.sh"), "fixture_dependency=loaded\n").unwrap();
    write_executable(
        &cli,
        r#"#!/bin/sh
set -eu
. "${0%/*}/lib/reuse.sh"
test "$AGENT_RUNTIME_CONFINED" = 1
test "$fixture_dependency" = loaded
mkdir -p tmp
printf '%s\n' "$*" >> tmp/helper-calls
case " $* " in
    *' --reuse '*) git config --worktree kendex-worktree.checkoutMode checkout; pwd -P ;;
    *) printf '%s\n' 'worktree-keep-mode-required: --keep-published' >&2; exit 1 ;;
esac
"#,
    );
    world.runner.env.extend([
        ("WORKTREE_CLI".into(), "selected".into()),
        (
            "PATH".into(),
            format!(
                "helper:{}",
                tool_path(&[world.runner.tools.as_deref().unwrap()])
            ),
        ),
    ]);
    world.probe_env(
        "PROBE_RUN",
        &format!("test ! -e '{}' && echo setup-only=hidden", cli.display()),
    );
    world.launch(&launch_request("KEN-6729", &wt));
    let calls = std::fs::read_to_string(wt.join("tmp/helper-calls")).unwrap();
    assert!(
        calls
            .lines()
            .any(|line| line == "create KEN-6729 --keep-published"),
        "{calls}"
    );
    assert!(
        calls
            .lines()
            .any(|line| line.contains("--reuse") && line.contains("--keep-published")),
        "{calls}"
    );
    let probe = world.probe_in(&wt, "KEN-6729", 1);
    assert!(probe.contains("setup-only=hidden"), "{probe}");
}

#[test]
#[cfg(target_os = "linux")]
fn a_confined_lane_keeps_its_kvm_grant_for_its_lifetime() {
    let mut world = Confined::new();
    world.probe_env(
        "PROBE_RUN",
        "test -e /dev/kvm && echo kvm=visible || echo kvm=hidden",
    );
    let host_has_kvm = Path::new("/dev/kvm").try_exists().unwrap();
    // (item, previous status and grant, requested grant, expected grant)
    let rows = [
        ("KEN-6391", None, true, true),
        ("KEN-6392", Some(("stopped", true)), false, true),
        ("KEN-6393", Some(("stopped", false)), false, false),
        ("KEN-6394", None, false, false),
        ("KEN-6395", Some(("done", true)), false, false),
    ];
    world
        .runner
        .env
        .push(("ORCH_OVERSEER_LANES".to_owned(), rows.len().to_string()));
    for (item, previous, requested, granted) in rows {
        if let Some((status, old_grant)) = previous {
            let mut fleet = world.runner.fleet();
            let mut previous = lane(item, status, &world.runner, Value::Null);
            if old_grant {
                previous["kvm"] = json!(true);
            }
            fleet["lanes"].as_array_mut().unwrap().push(previous);
            world.runner.write_fleet(&fleet);
        }
        let mut request = launch_request(item, world.runner.state_dir());
        if requested {
            request["kvm"] = json!(true);
        }
        let report = world.launch(&request);
        assert_eq!(report["intent"]["observation"]["kvm"], granted, "{item}");
        let fleet = world.runner.fleet();
        let recorded = fleet["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|lane| lane["item"] == item)
            .unwrap();
        assert_eq!(
            recorded.get("kvm"),
            granted.then_some(&Value::Bool(true)),
            "{item}"
        );
        let expected = if granted && host_has_kvm {
            "kvm=visible"
        } else {
            "kvm=hidden"
        };
        let probe = world.probe(item, 1);
        assert!(
            probe.lines().any(|line| line == expected),
            "{item}: {probe}"
        );
    }
}

/// The display is the record's: a lane launched with `desktop` reaches the
/// window's display socket, a stopped lane whose record holds it is
/// relaunched by a request naming none and still does, and a lane launched
/// without it is refused the socket, its runtime folder hidden.
#[test]
#[cfg(target_os = "linux")]
fn a_desktop_lane_reaches_the_display_its_relaunch_still_does_and_a_lane_without_it_is_refused() {
    let world = Confined::new();
    let mut request = launch_request("KEN-2133", world.runner.state_dir());
    request["desktop"] = json!(true);
    let report = world.launch(&request);
    assert_eq!(report["intent"]["observation"]["desktop"], true, "{report}");
    assert_eq!(
        report["intent"]["observation"]["confinement"],
        json!({"state": "confined"})
    );
    assert_eq!(report["lane"]["desktop"], true, "{}", report["lane"]);
    let first = world.probe("KEN-2133", 1);
    assert!(first.contains("display=reached"), "{first}");
    let mut fleet = world.runner.fleet();
    let mut stopped = lane("KEN-2137", "stopped", &world.runner, Value::Null);
    stopped["desktop"] = json!(true);
    fleet["lanes"].as_array_mut().unwrap().push(stopped);
    world.runner.write_fleet(&fleet);
    let relaunched = world.launch(&launch_request("KEN-2137", world.runner.state_dir()));
    assert_eq!(
        relaunched["intent"]["observation"]["desktop"], true,
        "{relaunched}"
    );
    let probe = world.probe("KEN-2137", 1);
    assert!(probe.contains("display=reached"), "{probe}");
    world.launch(&launch_request("KEN-2142", world.runner.state_dir()));
    let probe = world.probe("KEN-2142", 1);
    assert!(probe.contains("display=refused"), "{probe}");
    assert!(probe.contains("bus=hidden"), "{probe}");
}

/// A lane's second opinion runs on the accounts its configured targets can
/// pick: a Claude lane whose roster names Codex writes the configured Codex
/// account's seat, and is refused a Copilot account's and another Claude
/// account's, which no target of it can pick. The Codex view preserves
/// standing hook registrations and instructions and keeps new files local.
#[test]
#[cfg(target_os = "linux")]
fn a_lane_writes_the_seat_its_review_target_can_pick_and_is_refused_a_third_harness_s() {
    let mut world = Confined::new();
    let seats = world.dir.path().join("seats");
    let planted = [
        ("codex1", "auth.json"),
        ("codex2", "auth.json"),
        ("copilot1", "config.json"),
        ("claude2", ".credentials.json"),
    ]
    .map(|(name, file)| {
        let seat = seats.join(name);
        std::fs::create_dir_all(&seat).unwrap();
        std::fs::write(seat.join(file), "{}").unwrap();
        seat.display().to_string()
    });
    let operators_hooks = "{\"hooks\": {\"Stop\": []}}\n";
    let standing = Path::new(&planted[1]);
    std::fs::write(standing.join("hooks.json"), operators_hooks).unwrap();
    std::fs::write(standing.join("AGENTS.md"), "operator\n").unwrap();
    world.runner.env.extend([
        ("AGENT_RUNTIME_ACCOUNT_DIRS".to_owned(), planted.join(":")),
        (
            "SECOND_OPINION_MODELS".to_owned(),
            "claude codex".to_owned(),
        ),
    ]);
    world.seat_env(&planted.join(" "));
    let files = [
        format!("{}/state_5.sqlite", planted[0]),
        format!("{}/hooks.json", planted[0]),
        format!("{}/hooks.json", planted[1]),
        format!("{}/AGENTS.md", planted[1]),
    ];
    world.file_env(&files.join(" "));
    let rules = Path::new(&planted[0]).join("rules");
    world.probe_env(
        "PROBE_RUN",
        &format!(
            "mkdir -p '{r}' 2>/dev/null; (: > '{r}/default.rules') 2>/dev/null && echo rules=planted || echo rules=refused",
            r = rules.display()
        ),
    );
    let report = world.launch(&launch_request("KEN-2184", world.runner.state_dir()));
    let probe = world.probe("KEN-2184", 1);
    assert!(probe.contains("rules=refused"), "{probe}");
    assert_eq!(
        std::fs::read_dir(&rules).unwrap().count(),
        0,
        "the absent rules folder stands empty"
    );
    assert!(probe.contains("seat=codex1 written"), "{probe}");
    assert!(probe.contains("file=state_5.sqlite written"), "{probe}");
    assert_eq!(
        probe.matches("file=hooks.json refused").count(),
        2,
        "{probe}"
    );
    assert!(probe.contains("file=AGENTS.md refused"), "{probe}");
    assert_eq!(
        std::fs::read_to_string(Path::new(&planted[0]).join("hooks.json")).unwrap(),
        "{\n  \"hooks\": {}\n}\n",
        "the absent registration stands in its empty form"
    );
    assert_eq!(
        std::fs::read_to_string(standing.join("hooks.json")).unwrap(),
        operators_hooks
    );
    assert!(probe.contains("seat=copilot1 refused"), "{probe}");
    assert!(probe.contains("seat=claude2 refused"), "{probe}");
    let named: Vec<String> = report["intent"]["observation"]["seats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_owned())
        .collect();
    let codex = std::fs::canonicalize(&planted[0]).unwrap();
    assert!(
        named.contains(&codex.display().to_string()),
        "the record names the review seat: {named:?}"
    );
    assert_eq!(
        std::fs::read_to_string(codex.join("config.toml")).unwrap(),
        "",
        "the seat's settings file stands for its read-only carve-out"
    );
}

/// A Claude lane on a seat whose settings file is a link launches, whether
/// the link leads outside the seat to the operator's own settings, as every
/// operator seat's does, or to a file inside the seat: its setup and its
/// harness run under words that bind the file the link leads to read-only,
/// so the lane reads the settings through the link and is refused a write
/// to them. A link whose target cannot be read, absent or refused, refuses
/// the launch by name.
#[test]
#[cfg(target_os = "linux")]
fn a_lane_on_a_seat_whose_settings_are_a_link_reads_them_and_is_refused_a_write() {
    use std::os::unix::fs::PermissionsExt;
    let mut world = Confined::new();
    let home = world.dir.path().join("planted-home");
    world.plant_private_inputs(&home);
    let setup = world
        .runner
        .state_dir()
        .join(".agents/skills/orch/scripts/setup");
    std::fs::create_dir_all(setup.parent().unwrap()).unwrap();
    write_executable(&setup, "#!/bin/sh\n");
    let operator = world.dir.path().join("operator/.claude/settings.json");
    let inside = world.dir.path().join("seat-in/shared/settings.json");
    for (item, seat, target) in [
        ("KEN-2185", world.dir.path().join("seat-out"), operator),
        ("KEN-2144", world.dir.path().join("seat-in"), inside),
    ] {
        std::fs::create_dir_all(&seat).unwrap();
        plant_credential(&seat);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, "{\"theme\": \"dark\"}\n").unwrap();
        let link = seat.join("settings.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        world.file_env(&link.display().to_string());
        world.probe_env(
            "PROBE_RUN",
            &format!("echo \"settings=$(cat '{}')\"", link.display()),
        );
        let mut request = launch_request(item, world.runner.state_dir());
        request["account"] = json!(seat.display().to_string());
        world.launch(&request);
        let probe = world.probe(item, 1);
        assert_private_inputs(&probe);
        let settings = std::fs::read_to_string(&target).unwrap();
        assert!(
            probe.contains(&format!("settings={}", settings.trim_end())),
            "{item}: {probe}"
        );
        assert!(
            probe.contains("file=settings.json refused"),
            "{item}: {probe}"
        );
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "{item}: the seat's link stands"
        );
    }

    // Review seats, which no trust record writes before the grants.
    let refused_file = world.dir.path().join("operator/refused.toml");
    std::fs::write(&refused_file, "").unwrap();
    std::fs::set_permissions(&refused_file, std::fs::Permissions::from_mode(0o000)).unwrap();
    for (item, name, target) in [
        (
            "KEN-2145",
            "codex-gone",
            world.dir.path().join("operator/gone.toml"),
        ),
        ("KEN-2138", "codex-refused", refused_file.clone()),
    ] {
        let seat = world.dir.path().join("seats").join(name);
        std::fs::create_dir_all(&seat).unwrap();
        std::fs::write(seat.join("auth.json"), "{}").unwrap();
        let link = seat.join("config.toml");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        world
            .runner
            .env
            .retain(|(var, _)| var != "AGENT_RUNTIME_ACCOUNT_DIRS");
        world.runner.env.extend([
            (
                "AGENT_RUNTIME_ACCOUNT_DIRS".to_owned(),
                seat.display().to_string(),
            ),
            ("SECOND_OPINION_MODELS".to_owned(), "codex".to_owned()),
        ]);
        let report = effect_report(
            &world
                .runner
                .op_fleet(&launch_request(item, world.runner.state_dir())),
        );
        assert_eq!(report["intent"]["outcome"], "failed", "{item}: {report}");
        let observation = &report["intent"]["observation"];
        assert_eq!(
            observation["cause"], "grant-link-unreadable",
            "{item}: {report}"
        );
        assert_eq!(
            observation["path"],
            std::fs::canonicalize(&seat)
                .unwrap()
                .join("config.toml")
                .display()
                .to_string(),
            "{item}: the refusal names the link: {report}"
        );
    }
    assert!(
        std::fs::symlink_metadata(world.dir.path().join("operator/gone.toml")).is_err(),
        "nothing made at an absent target"
    );
}

/// A probe line that makes and writes into each of `folders` under `root`,
/// saying which took the write.
#[cfg(target_os = "linux")]
fn folder_writes(root: &Path, folders: &[&str]) -> String {
    format!(
        "for d in {}; do {{ mkdir -p '{r}'/$d && touch '{r}'/$d/probe; }} 2>/dev/null && echo \"folder=$d written\" || echo \"folder=$d refused\"; done",
        folders.join(" "),
        r = root.display()
    )
}

/// The confined harness's snapshot lives only in its own seat view, and
/// the close removes the view without touching the fake shared seat.
#[test]
#[cfg(target_os = "linux")]
fn a_claude_lane_writes_its_own_snapshot_and_leaves_the_shared_snapshot_alone() {
    let world = Confined::new();
    let (_outside, outside) = outside_tmp();
    let seat = outside.join("seat");
    plant_credential(&seat);
    let shared = outside.join("shared-snapshots");
    std::fs::create_dir(&shared).unwrap();
    std::os::unix::fs::symlink(&shared, seat.join("shell-snapshots")).unwrap();
    let host_snapshot = shared.join("snapshot-marker");
    std::fs::write(&host_snapshot, "host marker\n").unwrap();
    let own = seat.join("shell-snapshots/snapshot-marker");
    world.probe_env("PROBE_RUN", &format!(
        "mkdir -p '{dir}' && printf 'lane marker\\n' > '{file}'; test \"$(cat '{file}')\" = 'lane marker' && echo snapshot=written",
        dir = own.parent().unwrap().display(),
        file = own.display(),
    ));
    let mut request = launch_request("KEN-2186", world.runner.state_dir());
    request["account"] = json!(seat);
    world.launch(&request);
    let probe = world.probe("KEN-2186", 1);
    assert!(probe.contains("snapshot=written"), "{probe}");
    assert_eq!(
        std::fs::read_to_string(&host_snapshot).unwrap(),
        "host marker\n"
    );
    let views = world
        .runner
        .state_dir()
        .join("tmp/lane-mail/KEN-2186/seat-views");
    assert!(views.is_dir());
    let closed = effect_report(&world.runner.op_fleet(&terminal_close("KEN-2186")));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert!(!views.exists());
}

/// A running confined reader sees a new credential inode published by the host.
#[test]
#[cfg(target_os = "linux")]
fn a_claude_seat_view_keeps_host_credential_replacement_visible_and_read_only() {
    use std::process::Stdio;
    struct Watcher(std::process::Child);
    impl Drop for Watcher {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut world = Confined::new();
    let (_outside, outside) = outside_tmp();
    let seat = outside.join("seat");
    plant_credential(&seat);
    std::fs::write(seat.join("unrelated"), "planted unrelated seat file").unwrap();
    world.runner.env.push((
        "AGENT_RUNTIME_ACCOUNT_DIRS".into(),
        seat.display().to_string(),
    ));
    let cwd = world.runner.state_dir();
    world.probe_env(
        "PROBE_RUN",
        r#"
        cat "$CLAUDE_CONFIG_DIR/.credentials.json"
        printf '\n'
        account=$(readlink "$CLAUDE_CONFIG_DIR/.credentials.json")
        if ! cat -- "$CLAUDE_CONFIG_DIR/unrelated" && ! cat -- "${account%/*}/unrelated"; then
            echo unrelated=hidden
        fi
        (
            for attempt in $(seq 1 100); do
                [ ! -e "$PWD/published" ] || break
                sleep 0.05
            done
            [ -e "$PWD/published" ] || exit 1
            cat "$CLAUDE_CONFIG_DIR/.credentials.json" > "$PWD/readback.tmp"
            if (printf 'lane marker' > "$CLAUDE_CONFIG_DIR/.credentials.json") 2>/dev/null; then
                echo wrote >> "$PWD/readback.tmp"
            fi
            mv "$PWD/readback.tmp" "$PWD/readback"
        ) &
    "#,
    );
    let mut request = launch_request("KEN-2187", cwd);
    request["account"] = json!(seat);
    world.launch(&request);
    let before = world.probe("KEN-2187", 1);
    assert!(before.contains("planted"), "{before}");
    assert!(before.contains("unrelated=hidden"), "{before}");
    let updated = r#"{"claudeAiOauth":{"accessToken":"rotated-fixture","subscriptionType":"max","expiresAt":4102444800000}}"#;
    let file = seat.join(".credentials.json");
    let next = seat.join(".next-credential");
    std::fs::write(&next, updated).unwrap();
    std::fs::rename(next, &file).unwrap();
    let mut watch = isolated();
    world.runner.apply_env(&mut watch);
    let watch_log = cwd.join("tmp/watch-stderr");
    watch
        .args([
            "--state-dir",
            cwd.to_str().unwrap(),
            "watch",
            "run",
            "--file",
        ])
        .arg(cwd.join(agent_runtime::record::FLEET_FILE_NAME))
        .args([
            "--credential-selected",
            "--interval",
            "1",
            "--repo",
            FIXTURE_REPO,
        ])
        .arg("--mail-program")
        .arg(lane_mail())
        .arg("--mail-root")
        .arg(cwd)
        .arg("--socket")
        .arg(&world.server.socket)
        .env("ORCH_SECURITY_ALERTS", "off")
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&watch_log).unwrap());
    let mut watcher = Watcher(watch.spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    let backing = world.runner.fleet()["intents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|intent| intent["target"] == "KEN-2187" && intent["op"] == "launch-session")
        .and_then(|intent| intent["seat_view"].as_str())
        .map(PathBuf::from)
        .unwrap();
    let projected = std::fs::read_dir(&backing)
        .unwrap()
        .flatten()
        .map(|entry| entry.path().join("account/.credentials.json"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    while std::fs::read_to_string(&projected).unwrap() != updated {
        assert!(
            watcher.0.try_wait().unwrap().is_none(),
            "the renewal duty exited: {}",
            std::fs::read_to_string(&watch_log).unwrap()
        );
        assert!(
            Instant::now() < deadline,
            "the renewal duty did not publish to {projected:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::write(cwd.join("published"), "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let readback = loop {
        if let Ok(text) = std::fs::read_to_string(cwd.join("readback")) {
            break text;
        }
        assert!(
            Instant::now() < deadline,
            "confined reader did not acknowledge the replacement"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(readback, updated);
    assert_eq!(std::fs::read_to_string(file).unwrap(), updated);
}

/// The projected settings file and projects root stay read-only while
/// the lane's own project takes its transcript.
#[test]
#[cfg(target_os = "linux")]
fn a_lane_on_a_claude_seat_is_refused_new_settings_and_writes_its_session() {
    use agent_runtime::session::{CLAUDE_PROJECT_NAME_VAR, claude_owned_project, claude_slug};
    use agent_runtime::{Harness, reading::Reading, session};

    let world = Confined::new();
    let (_outside, outside) = outside_tmp();
    let operator = outside.join("operator/.claude/settings.json");
    std::fs::create_dir_all(operator.parent().unwrap()).unwrap();
    std::fs::write(&operator, "{\"theme\": \"dark\"}\n").unwrap();
    let seat = outside.join("seat");
    std::fs::create_dir_all(&seat).unwrap();
    plant_credential(&seat);
    let other_memory = seat.join("projects/other-project/memory");
    std::fs::create_dir_all(&other_memory).unwrap();
    let initial = world.linked_worktree("ken-2188");
    let base = outside.join("Work Trees");
    std::fs::create_dir(&base).unwrap();
    let physical = base.join("ken-2188");
    git(
        world.runner.state_dir(),
        &[
            "worktree",
            "move",
            initial.to_str().unwrap(),
            physical.to_str().unwrap(),
        ],
    );
    let alias = outside.join("Checkout Link");
    std::os::unix::fs::symlink(&base, &alias).unwrap();
    let worktree = alias.join("ken-2188");
    let second = world.linked_worktree("ken-2188-other");
    let sibling_base = outside.join("Work-Trees");
    std::fs::create_dir(&sibling_base).unwrap();
    let sibling = sibling_base.join("ken-2188");
    git(
        world.runner.state_dir(),
        &[
            "worktree",
            "move",
            second.to_str().unwrap(),
            sibling.to_str().unwrap(),
        ],
    );
    assert_eq!(claude_slug(&worktree), claude_slug(&sibling));
    let other_projects = [
        seat.join("projects").join(claude_slug(&sibling)),
        claude_owned_project(&seat, &sibling),
    ];
    let planted = neighbour_row("user", &sibling);
    for path in &other_projects {
        std::fs::create_dir_all(path).unwrap();
        std::fs::write(path.join("neighbour.jsonl"), &planted).unwrap();
    }
    world.file_env(
        &other_projects
            .iter()
            .map(|path| path.join("neighbour.jsonl").display().to_string())
            .collect::<Vec<_>>()
            .join(" "),
    );
    world.probe_env(CLAUDE_PROJECT_NAME_VAR, "shared-explicit-name");
    let link = seat.join("settings.json");
    std::os::unix::fs::symlink(&operator, &link).unwrap();
    world.probe_env(
        "PROBE_RUN",
        &format!(
            "rm -f '{s}/settings.json' 2>/dev/null; {{ echo '{{\"hooks\": {{}}}}' > '{s}/settings.json'; }} 2>/dev/null && echo replace=written || echo replace=refused\necho \"settings=$(cat '{s}/settings.json')\"\nprintf 'project-key=%s\\n' \"${{CLAUDE_CODE_PROJECT_DIR_NAME:-}}\"\n{}",
            folder_writes(&seat, &["projects", "projects/other-project/memory"]),
            s = seat.display()
        ),
    );
    let mut request = launch_request("KEN-2188", &worktree);
    request["account"] = json!(seat.display().to_string());
    let launch = world.launch(&request);
    let probe = world.probe_in(&worktree, "KEN-2188", 1);
    assert_eq!(
        launch["intent"]["observation"]["confinement"]["state"], "confined",
        "{launch}"
    );
    // The launch records its bypass consent in the settings before the
    // window, through the link.
    let settings = std::fs::read_to_string(&operator).unwrap();
    assert!(settings.contains("\"theme\": \"dark\""), "{settings}");
    assert!(probe.contains("replace=refused"), "{probe}");
    assert!(
        probe.contains(&format!("settings={}", settings.trim_end())),
        "{probe}"
    );
    assert!(probe.contains("folder=projects refused"), "{probe}");
    assert!(
        probe.contains("folder=projects/other-project/memory refused"),
        "{probe}"
    );
    assert_eq!(std::fs::read_link(&link).unwrap(), operator);
    assert!(!seat.join("projects/probe").exists());
    assert!(!other_memory.join("probe").exists());
    assert_eq!(
        probe.matches("file=neighbour.jsonl refused").count(),
        2,
        "{probe}"
    );

    let own = claude_owned_project(&seat, &worktree);
    let key = own.file_name().unwrap().to_str().unwrap();
    assert!(probe.contains(&format!("project-key={key}\n")), "{probe}");
    assert!(!seat.join("projects/shared-explicit-name").exists());
    for path in &other_projects {
        assert_ne!(&own, path);
        assert_eq!(
            std::fs::read_to_string(path.join("neighbour.jsonl")).unwrap(),
            planted
        );
    }
    let id = launch["lane"]["session_id"].as_str().unwrap();
    let pane = launch["lane"]["launch"]["pane"].as_str().unwrap();
    let out = tmux(
        &world.server.socket,
        &["send-keys", "-t", pane, "readback", "Enter"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let deadline = Instant::now() + Duration::from_secs(5);
    let found = loop {
        match session::lead_at(Harness::Claude, &seat, &worktree, None) {
            Reading::Live(lead) if lead.id == id => {
                if session::user_texts_after(Harness::Claude, &lead.file, 0)
                    .unwrap()
                    .iter()
                    .any(|turn| turn == "readback")
                {
                    assert_eq!(
                        session::fixed_id_file(Harness::Claude, &seat, &worktree, id),
                        Reading::Live(lead.file.clone())
                    );
                    break lead.file;
                }
            }
            Reading::Live(lead) => panic!("unexpected session {}", lead.id),
            Reading::Gone => {}
            Reading::Unreadable { cause } => panic!("{cause}"),
        }
        assert!(Instant::now() < deadline, "{id} was not read back");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(found.parent().unwrap(), own);
    let view = PathBuf::from(launch["intent"]["seat_view"].as_str().unwrap());
    assert!(view.is_dir());
    let close = effect_report(&world.runner.op_fleet(&terminal_close("KEN-2188")));
    assert_eq!(close["intent"]["outcome"], "confirmed", "{close}");
    assert!(!view.exists());
    assert!(found.is_file());

    let resumed = world.launch(&request);
    assert_eq!(
        resumed["intent"]["observation"]["route"], "resume",
        "{resumed}"
    );
    assert_eq!(resumed["lane"]["session_id"], id, "{resumed}");
    let pane = resumed["lane"]["launch"]["pane"].as_str().unwrap();
    let out = tmux(
        &world.server.socket,
        &["send-keys", "-t", pane, "resumed-readback", "Enter"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let turns = agent_runtime::session::user_texts_after(Harness::Claude, &found, 0).unwrap();
        if turns.iter().any(|line| line == "resumed-readback") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "{id} did not append after resume"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[cfg(target_os = "linux")]
fn the_implicit_claude_view_reads_the_original_trust_and_credential_paths() {
    let world = Confined::new();
    let (_outside, outside) = outside_tmp();
    let home = outside.join("operator");
    let seat = home.join(".claude");
    plant_credential(&seat);
    let global = home.join(".claude.json");
    let named = seat.join(".claude.json");
    std::fs::write(&global, r#"{"trust":"implicit"}"#).unwrap();
    std::fs::write(&named, r#"{"trust":"named"}"#).unwrap();
    world.probe_env("HOME", home.to_str().unwrap());
    world.probe_env(
        "PROBE_RUN",
        r#"
        test "$(cat "$CLAUDE_CONFIG_DIR/.claude.json")" = '{"trust":"implicit"}' && echo trust=original
        grep -q planted "$CLAUDE_CONFIG_DIR/.credentials.json" && echo credential=standing
        (printf 'inert replacement' > "$CLAUDE_CONFIG_DIR/.claude.json") 2>/dev/null || echo trust=read-only
        "#,
    );
    let worktree = world.runner.state_dir();
    let mut request = launch_request("KEN-2189", worktree);
    request.as_object_mut().unwrap().remove("account");
    let report = effect_report(
        &world
            .runner
            .op_fleet_env(&request, &[("HOME", home.to_str().unwrap())]),
    );
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let probe = world.probe("KEN-2189", 1);
    for expected in ["trust=original", "credential=standing", "trust=read-only"] {
        assert!(probe.contains(expected), "{expected}: {probe}");
    }
    assert_eq!(
        std::fs::read_to_string(global).unwrap(),
        r#"{"trust":"implicit"}"#
    );
    assert_eq!(
        std::fs::read_to_string(named).unwrap(),
        r#"{"trust":"named"}"#
    );
}

#[test]
#[cfg(target_os = "linux")]
fn a_confined_claude_launch_refuses_the_selected_binary_without_project_directory_support() {
    let mut world = Confined::new();
    let worktree = world.runner.state_dir();
    let seat = worktree.join("version-seat");
    plant_credential(&seat);
    let selected = worktree.join("older/claude");
    std::fs::create_dir_all(selected.parent().unwrap()).unwrap();
    write_executable(
        &selected,
        format!(
            "#!/bin/bash\nif [ \"${{1:-}}\" = --version ]; then\n  printf '%s\\n' '2.1.233 (Claude Code)'\n  exit 0\nfi\nexec '{}' \"$@\"\n",
            stub("stub-confirm").display()
        ),
    );
    world.runner.stub = selected.clone();
    let mut request = launch_request("KEN-2190", world.runner.state_dir());
    request["account"] = json!(seat);
    let panes = world.server.panes();
    let report = effect_report(&world.runner.op_fleet(&request));
    let observation = &report["intent"]["observation"];
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(observation["cause"], "claude-project-version", "{report}");
    assert_eq!(observation["minimum"], "2.1.234", "{report}");
    assert_eq!(observation["version"], "2.1.233", "{report}");
    assert_eq!(observation["binary"], json!(selected), "{report}");
    assert_eq!(world.server.panes(), panes, "{report}");
}

#[test]
#[cfg(target_os = "linux")]
fn a_confined_claude_resume_refuses_a_named_legacy_session_without_moving_it() {
    use agent_runtime::session::{CLAUDE_PROJECT_NAME_VAR, claude_owned_project};

    let world = Confined::new();
    let (_outside, outside) = outside_tmp();
    let seat = outside.join("seat");
    plant_credential(&seat);
    let worktree = world.runner.state_dir();
    let mut request = launch_request("KEN-2191", worktree);
    request["account"] = json!(seat);
    world.launch(&request);
    let closed = effect_report(&world.runner.op_fleet(&terminal_close("KEN-2191")));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");

    let id = "98ec72e4-7ec3-442d-8116-2b19c80b2baa";
    let legacy = seat
        .join("projects/old-explicit-name")
        .join(format!("{id}.jsonl"));
    std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    let history = json!({
        "type": "user", "sessionId": id, "cwd": worktree,
        "message": {"role": "user", "content": "inert historical input"}
    })
    .to_string();
    std::fs::write(&legacy, &history).unwrap();
    let mut fleet = world.runner.fleet();
    fleet["lanes"][0]["session_id"] = json!(id);
    world.runner.write_fleet(&fleet);
    // A prior shell could have set a different name from today's.
    world.probe_env(CLAUDE_PROJECT_NAME_VAR, "current-explicit-name");
    let panes = world.server.panes();
    let refused = effect_report(&world.runner.op_fleet(&request));
    let observation = &refused["intent"]["observation"];
    assert_eq!(refused["intent"]["outcome"], "failed", "{refused}");
    assert_eq!(observation["cause"], "claude-legacy-resume", "{refused}");
    assert_eq!(observation["session"], id, "{refused}");
    assert_eq!(observation["path"], json!(legacy), "{refused}");
    let recovery = observation["recovery"].as_str().unwrap();
    for part in ["relaunch", "fresh", "handoff", "launch-lane"] {
        assert!(recovery.contains(part), "{refused}");
    }
    assert_eq!(world.server.panes().len(), panes.len(), "{refused}");
    assert_eq!(std::fs::read_to_string(&legacy).unwrap(), history);
    assert!(
        !claude_owned_project(&seat, worktree)
            .join(format!("{id}.jsonl"))
            .exists()
    );
}

/// Run the cc-session-io resolver from the shipped bridge bundle with its
/// own imports. Loading only its module avoids starting Pi or the bridge.
#[cfg(target_os = "linux")]
fn bridge_project_dir(checkout: &Path, seat: &Path) -> PathBuf {
    let bundle = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../pi-extensions/pi-claude-bridge/bundle/index.js");
    let script = r#"
import { readFileSync } from 'node:fs';
const [bundle, cwd, seat] = process.argv.slice(1);
const module = readFileSync(bundle, 'utf8')
  .split(/^\/\/ (?=(?:node_modules|src)\/)/m)
  .find(section => section.startsWith('node_modules/cc-session-io/') &&
    /^function getProjectDir\(/m.test(section));
if (!module) throw new Error('The shipped bundle has no cc-session-io getProjectDir');
const source = module.slice(module.indexOf('\n') + 1) + '\nexport { getProjectDir };';
const { getProjectDir } = await import('data:text/javascript,' + encodeURIComponent(source));
console.log(getProjectDir(cwd, seat));
"#;
    let output = Command::new("node")
        .args(["--input-type=module", "--eval", script])
        .args([bundle.as_path(), checkout, seat])
        .output()
        .expect("Node runs the shipped bridge resolver");
    assert!(output.status.success(), "{}", stderr(&output));
    PathBuf::from(String::from_utf8(output.stdout).unwrap().trim_end())
}

/// Review seats keep their host sessions read-only. Pi writes its native
/// session, and Pi-on-Claude can also write the billed seat's bridge project.
#[test]
#[cfg(target_os = "linux")]
#[expect(
    clippy::print_stderr,
    reason = "the focused launch proof records the bridge path and write result for each input"
)]
fn confined_lanes_keep_copilot_review_sessions_outside_their_view() {
    let mut world = Confined::new();
    let (_outside, outside) = outside_tmp();
    let copilot = outside.join("copilot1");
    std::fs::create_dir_all(copilot.join("extensions")).unwrap();
    std::fs::write(copilot.join("config.json"), "{}").unwrap();
    let history = copilot.join("session-state/other/events.jsonl");
    let event = r#"{"type":"user.message"}"#;
    std::fs::create_dir_all(history.parent().unwrap()).unwrap();
    std::fs::write(&history, format!("{event}\n")).unwrap();
    let read_history = format!(
        "if cat '{}'; then echo history=read; else echo history=hidden; fi",
        history.display()
    );
    world.runner.env.extend([
        (
            "AGENT_RUNTIME_ACCOUNT_DIRS".to_owned(),
            copilot.display().to_string(),
        ),
        ("SECOND_OPINION_MODELS".to_owned(), "pi-copilot".to_owned()),
    ]);
    world.probe_env(
        "PROBE_RUN",
        &format!(
            "{read_history}\n{}",
            folder_writes(
                &copilot,
                &["extensions", "hooks", "packages", "session-state"]
            ),
        ),
    );
    world.launch(&launch_request("KEN-2192", world.runner.state_dir()));
    let claude_probe = world.probe("KEN-2192", 1);
    assert!(
        claude_probe.contains("folder=extensions refused"),
        "{claude_probe}"
    );
    for name in ["hooks", "packages"] {
        assert!(
            claude_probe.contains(&format!("folder={name} written")),
            "{claude_probe}"
        );
        assert!(!copilot.join(name).exists());
    }

    let root = outside.join("pi-root");
    pi_root_ready(&root);
    std::fs::create_dir_all(root.join("extensions")).unwrap();
    let claude_seats = outside.join("claude-seats");
    let seat = claude_seats.join("claude-seat");
    std::fs::create_dir_all(&seat).unwrap();
    plant_credential(&seat);
    let review = claude_seats.join("claude-review");
    plant_credential(&review);
    let bin = outside.join("pi-bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_executable(
        &bin.join("pi"),
        "#!/bin/bash\nprintf '%s\\n' '────────────────────────────────' '────────────────────────────────' '~/work (main)' '0.4%/1.0M'\nwhile IFS= read -r _line; do :; done\n",
    );
    let probe_pi = world.runner.state_dir().join("probe-pi").join("pi");
    std::fs::create_dir_all(probe_pi.parent().unwrap()).unwrap();
    write_executable(&probe_pi, probe_script(&bin.join("pi")));
    let pi_sessions = root.join("sessions/fixture");
    world.runner.env.retain(|(name, _)| {
        name != "AGENT_RUNTIME_ACCOUNT_DIRS" && name != "SECOND_OPINION_MODELS"
    });
    world.runner.env.extend([
        (
            "ORCH_LANE_READABLE".to_owned(),
            format!("{}:{}", fixtures().display(), bin.join("pi").display()),
        ),
        (
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!("pi={}", probe_pi.display()),
        ),
        ("PI_CODING_AGENT_DIR".to_owned(), root.display().to_string()),
        (
            "PI_CODING_AGENT_SESSION_DIR".to_owned(),
            pi_sessions.display().to_string(),
        ),
        (
            "AGENT_RUNTIME_ACCOUNT_DIRS".to_owned(),
            format!("{}:{}", copilot.display(), review.display()),
        ),
        (
            "SECOND_OPINION_MODELS".to_owned(),
            "claude pi-copilot".to_owned(),
        ),
        // Checkout-independent writable grants must leave projects sealed.
        (
            "ORCH_LANE_WRITABLE".to_owned(),
            claude_seats.display().to_string(),
        ),
    ]);
    let project_name_var = agent_runtime::session::CLAUDE_PROJECT_NAME_VAR;
    world.probe_env(project_name_var, "inherited-project");
    world.probe_env("CLAUDE_CONFIG_DIR", review.to_str().unwrap());
    std::fs::create_dir_all(seat.join("projects/inherited-project")).unwrap();
    let original = world.linked_worktree("ken-2193");
    let physical = world.dir.path().join("worker checkout");
    git(
        world.runner.state_dir(),
        &[
            "worktree",
            "move",
            original.to_str().unwrap(),
            physical.to_str().unwrap(),
        ],
    );
    let alias_base = outside.join("linked worktree base");
    std::os::unix::fs::symlink(world.dir.path(), &alias_base).unwrap();
    let linked = alias_base.join(physical.file_name().unwrap());
    let unicode = world.linked_worktree("cafe\u{301}");
    let physical_project = bridge_project_dir(&physical, &seat);
    assert_eq!(bridge_project_dir(&linked, &seat), physical_project);
    let unicode_project = bridge_project_dir(&unicode, &seat);
    std::fs::create_dir_all(&unicode_project).unwrap();
    let copilot_review = copilot.join("session-state/pi-review");
    assert!(
        claude_probe.lines().any(|line| line == "history=hidden"),
        "{claude_probe}"
    );
    assert!(
        claude_probe.contains("folder=session-state refused"),
        "{claude_probe}"
    );
    let request = |item: &str, checkout: &Path| {
        let mut request = launch_request(item, checkout);
        request["harness"] = json!("pi");
        request["model"] = json!("pi-claude/fable");
        request["account"] = json!(seat);
        request
    };
    let standing = physical_project.join("neighbour.jsonl");
    let own_history = neighbour_row("user", &physical);
    let permission_only = r#"{"type":"permission-mode","permissionMode":"bypassPermissions","sessionId":"neighbour"}"#;

    for (item, checkout, transcript, history, expected_skip) in [
        ("KEN-2193", &physical, &physical_project, None, None),
        (
            "KEN-2194",
            &linked,
            &physical_project,
            Some(own_history.as_str()),
            None,
        ),
        (
            "KEN-2195",
            &unicode,
            &unicode_project,
            None,
            Some((&unicode, "non-ascii-checkout")),
        ),
        (
            "KEN-2197",
            &physical,
            &physical_project,
            Some(permission_only),
            Some((&standing, "checkout-unreadable")),
        ),
    ] {
        if let Some(body) = history {
            std::fs::write(&standing, body).unwrap();
        }
        let writable = expected_skip.is_none();
        let project = transcript.strip_prefix(&seat).unwrap().to_str().unwrap();
        std::fs::create_dir_all(review.join(project)).unwrap();
        world.probe_env(
            "PROBE_RUN",
            &format!(
                "{read_history}\n{}\n{}\n{}\n(test \"$CLAUDE_CONFIG_DIR\" = '{}' && test -z \"${{{project_name_var}+set}}\") && echo claude-env=selected\n(touch '{}') 2>/dev/null && echo copilot-session=written || echo copilot-session=refused\n(touch '{}') 2>/dev/null && echo pi-session=written || echo pi-session=refused",
                folder_writes(&root, &["extensions", "packages"]),
                folder_writes(&seat, &["projects", "projects/inherited-project", project]),
                folder_writes(&review, &["projects", project]),
                seat.display(),
                copilot_review.display(),
                pi_sessions.join("probe").display(),
            ),
        );
        let report = effect_report(&world.runner.op_fleet(&request(item, checkout)));
        let observation = &report["intent"]["observation"];
        assert_eq!(observation["confinement"]["state"], "confined", "{report}");
        assert!(
            matches!(
                report["intent"]["outcome"].as_str(),
                Some("confirmed" | "unconfirmed")
            ),
            "{report}"
        );
        let view = Path::new(report["intent"]["seat_view"].as_str().unwrap());
        let grants: agent_runtime::confine::Grants =
            serde_json::from_slice(&std::fs::read(view.with_file_name("grants.json")).unwrap())
                .unwrap();
        let projects = [seat.join("projects"), review.join("projects")];
        let in_projects = |path: &Path| projects.iter().any(|dir| path.starts_with(dir));
        assert!(
            !grants.writable.iter().any(|path| in_projects(path)),
            "{grants:?}"
        );
        let mounts: Vec<_> = grants
            .seat_mounts
            .into_iter()
            .filter(|mount| {
                mount.writable && (in_projects(&mount.source) || in_projects(&mount.destination))
            })
            .collect();
        let expected_mount = agent_runtime::confine::SeatMount {
            source: transcript.clone(),
            destination: transcript.clone(),
            writable: true,
        };
        assert_eq!(
            mounts.as_slice(),
            if writable {
                std::slice::from_ref(&expected_mount)
            } else {
                &[]
            },
            "{report}"
        );
        let skipped = &observation["pi_claude_transcript_skipped"];
        if let Some((path, cause)) = expected_skip {
            assert_eq!(
                skipped,
                &json!({
                    "path": path.canonicalize().unwrap(), "cause": cause,
                }),
                "{report}"
            );
        } else {
            assert!(skipped.is_null(), "{report}");
        }
        let probe = world.probe_in(&checkout.canonicalize().unwrap(), item, 1);
        for expected in [
            "folder=extensions refused",
            "folder=packages refused",
            "folder=projects refused",
            "folder=projects/inherited-project refused",
            "claude-env=selected",
            "copilot-session=refused",
            "pi-session=written",
            "history=hidden",
        ] {
            assert!(
                probe.lines().any(|line| line == expected),
                "{item}: {probe}"
            );
        }
        assert!(!seat.join("projects/probe").exists(), "{item}: {probe}");
        assert!(!review.join("projects/probe").exists(), "{item}: {probe}");
        assert!(
            !review.join(project).join("probe").exists(),
            "{item}: {probe}"
        );
        assert_eq!(
            transcript.join("probe").is_file(),
            writable,
            "{item}: {probe}"
        );
        eprintln!(
            "{item} checkout={} resolver={} writable={writable} skip={skipped}",
            checkout.display(),
            transcript.display()
        );
        if writable {
            std::fs::remove_file(transcript.join("probe")).unwrap();
        }
        if let Some(body) = history {
            assert_eq!(std::fs::read_to_string(&standing).unwrap(), body);
        }
        let closed = close_with_worktree(&world.runner, world.runner.state_dir(), item);
        assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    }
    let foreign_history = neighbour_row("user", &unicode);
    std::fs::write(&standing, &foreign_history).unwrap();
    let panes = world.server.panes();
    let refuses_foreign = |item, transcript: &Path| {
        let report = effect_report(&world.runner.op_fleet(&request(item, &physical)));
        let observation = &report["intent"]["observation"];
        assert_eq!(report["intent"]["outcome"], "failed", "{report}");
        assert_eq!(observation["cause"], "claude-project-owner", "{report}");
        assert_eq!(observation["path"], json!(transcript), "{report}");
        assert_eq!(observation["reason"], json!(unicode), "{report}");
        assert_eq!(world.server.panes(), panes, "{report}");
        assert_eq!(
            std::fs::read_to_string(transcript).unwrap(),
            foreign_history
        );
    };
    refuses_foreign("KEN-2196", &standing);

    world.probe_env("PROBE_RUN", "");
    let second = physical_project.join("other.jsonl");
    std::fs::write(&second, "").unwrap();
    let transcript_order = || {
        std::fs::read_dir(&physical_project)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path == &standing || path == &second)
            .collect::<Vec<_>>()
    };
    // Rewrite the contents in place so both cases use the same directory entries.
    let order = transcript_order();
    for (item, unknown, foreign) in [
        ("KEN-2199", &order[0], &order[1]),
        ("KEN-2200", &order[1], &order[0]),
    ] {
        let permissions = json!({
            "type": "permission-mode",
            "permissionMode": "bypassPermissions",
            "sessionId": unknown.file_stem().unwrap().to_str().unwrap(),
        })
        .to_string();
        std::fs::write(unknown, permissions).unwrap();
        std::fs::write(foreign, &foreign_history).unwrap();
        assert_eq!(transcript_order(), order);
        refuses_foreign(item, foreign);
        eprintln!(
            "{item} first={} foreign={} refused",
            order[0].display(),
            foreign.display()
        );
    }
    std::fs::remove_file(second).unwrap();

    std::fs::write(&standing, &own_history).unwrap();
    let shared_status = physical_project.join("review-status");
    std::fs::create_dir(&shared_status).unwrap();
    let review_status = copilot.join(agent_runtime::context::COPILOT_STATUS_DIR);
    std::os::unix::fs::symlink(&shared_status, &review_status).unwrap();
    world
        .runner
        .env
        .retain(|(name, _)| name != "ORCH_LANE_WRITABLE");
    let report = effect_report(&world.runner.op_fleet(&request("KEN-2198", &physical)));
    let observation = &report["intent"]["observation"];
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        observation["cause"], "grant-copilot-store-overlap",
        "{report}"
    );
    assert_eq!(observation["path"], json!(review_status), "{report}");
    assert_eq!(observation["target"], json!(shared_status), "{report}");
    assert_eq!(observation["grant"], json!(physical_project), "{report}");
    assert_eq!(world.server.panes(), panes, "{report}");
    assert!(!root.join("extensions/probe").exists());
    assert!(pi_sessions.join("probe").is_file());
    assert!(!copilot.join("session-state/probe").exists());
    assert!(!copilot_review.exists());
    assert_eq!(
        std::fs::read_to_string(history).unwrap(),
        format!("{event}\n")
    );
}

#[test]
#[cfg(target_os = "linux")]
fn a_confined_launch_refuses_before_opening_a_pane_when_the_user_namespace_is_denied() {
    let world = Confined::new();
    let tools = world.runner.tools.as_deref().unwrap();
    write_executable(
        &tools.join("bwrap"),
        r#"#!/bin/sh
for arg; do
  [ "$arg" != --unshare-user ] || exit 1
done
exit 0
"#,
    );
    let original = world.runner.fleet();
    let request = launch_request("KEN-6011", world.runner.state_dir());
    let out = world.runner.op_fleet(&request);
    assert_eq!(refused_by(&out), "unready");
    let answer = reply(&out);
    let fields = answer["refusal"]["fields"].as_array().unwrap();
    assert!(fields.contains(&json!(["program", "bwrap"])), "{answer}");
    assert!(fields.contains(&json!(["cause", "userns-off"])), "{answer}");
    assert_eq!(world.runner.fleet(), original);
    assert_eq!(world.server.panes().len(), 1);
}

#[test]
#[cfg(target_os = "linux")]
fn confined_pi_refuses_an_unsupported_subscription_before_opening_a_pane() {
    let mut world = Confined::new();
    let (_host, host) = outside_tmp();
    let seat = host.join("pi-root");
    pi_root_ready(&seat);
    std::fs::write(
        seat.join("auth.json"),
        r#"{"openai":{"type":"oauth","access":"fixture-access","refresh":"fixture-refresh","expires":0}}"#,
    )
    .unwrap();
    let binary = host.join("pi");
    write_executable(
        &binary,
        r#"#!/bin/bash
set -eu
[[ $1 == --print && $KENDEX_PI_SIGN_IN_OTHER_OAUTH == '["openai"]' ]]
umask 077
printf '%s' '{"status":"unsupported-oauth","provider":"openai"}' > "$KENDEX_PI_SIGN_IN_REPLY"
"#,
    );
    world.runner.env.extend([
        ("HOME".into(), host.display().to_string()),
        ("PI_CODING_AGENT_DIR".into(), seat.display().to_string()),
        (
            "AGENT_RUNTIME_HARNESS_BINARIES".into(),
            format!("pi={}", binary.display()),
        ),
    ]);
    world.runner.env.extend(
        [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        ]
        .map(|name| (name.into(), host.join("xdg").display().to_string())),
    );
    for (item, model) in [("KEN-6012", "openai/fixture"), ("KEN-6013", "fixture")] {
        let mut request = launch_request(item, world.runner.state_dir());
        request["harness"] = json!("pi");
        request["model"] = json!(model);
        request.as_object_mut().unwrap().remove("account");
        let report = effect_report(&world.runner.op_fleet(&request));
        assert_eq!(report["intent"]["outcome"], "failed", "{report}");
        let observation = &report["intent"]["observation"];
        assert_eq!(
            observation["cause"], "pi-host-oauth-provider-unsupported",
            "{report}"
        );
        assert_eq!(observation["provider"], "openai", "{report}");
    }
    assert_eq!(world.server.panes().len(), 1);
}

#[test]
#[cfg(target_os = "linux")]
fn confined_pi_projects_only_the_selected_account_and_keeps_its_transcript() {
    let mut world = Confined::new();
    let worktree = world.runner.state_dir().to_path_buf();
    let (_host, host) = outside_tmp();
    let home = host.join("home");
    std::fs::create_dir(&home).unwrap();
    world.plant_private_inputs(&home);
    let seat = host.join("pi-root");
    pi_root_ready(&seat);
    let review = host.join("claude-review");
    plant_credential(&review);
    let review_transcript = review.join("projects/other/fixture.jsonl");
    std::fs::create_dir_all(review_transcript.parent().unwrap()).unwrap();
    std::fs::write(&review_transcript, "planted transcript").unwrap();
    world.runner.env.extend([
        (
            "AGENT_RUNTIME_ACCOUNT_DIRS".into(),
            review.display().to_string(),
        ),
        ("SECOND_OPINION_MODELS".into(), "claude".into()),
    ]);
    world.probe_env(
        "PROBE_REVIEW_TRANSCRIPT",
        review_transcript.to_str().unwrap(),
    );
    let auth = json!({
        "openai-codex": {"type":"oauth","access":"fixture-codex","refresh":"discard-codex","expires":0},
        "github-copilot": {"type":"oauth","access":"fixture-copilot","refresh":"discard-copilot","expires":0},
        "fixture-keyed": {"type":"api_key","key":"fixture-api-key"},
    });
    std::fs::write(seat.join("auth.json"), auth.to_string()).unwrap();
    let settings_path = seat.join("settings.json");
    let mut settings: Value =
        serde_json::from_slice(&std::fs::read(&settings_path).unwrap()).unwrap();
    let session_dir = worktree.join("tmp/pi-sessions");
    settings["sessionDir"] = json!(session_dir);
    std::fs::write(&settings_path, settings.to_string()).unwrap();
    let bin = host.join("pi");
    world.runner.env.push((
        "ORCH_LANE_READABLE".into(),
        format!("{}:{}", fixtures().display(), bin.display()),
    ));
    write_executable(
        &bin,
        r#"#!/bin/bash
set -eu
if [[ ${1:-} == --print ]]; then
  umask 077
  [[ ${KENDEX_PI_SIGN_IN_REQUIRED_PROVIDER:-} != github-copilot ]] || {
    printf '%s' '{"status":"refused","cause":"credential-unavailable"}' > "$KENDEX_PI_SIGN_IN_REPLY"
    exit 0
  }
  printf '%s' '{"status":"projected","provider":"openai-codex","access":"fixture-codex","endpoint":"https://codex.example","models":[{"id":"fixture-model","api":"openai-codex-responses","baseUrl":"https://codex.example"}]}' > "$KENDEX_PI_SIGN_IN_REPLY"
  exit 0
fi
if [[ ${PROBE_PI_FAIL:-} == 1 ]]; then exit 1; fi
while (( $# )); do
  case $1 in
    --session-dir) session_dir=$2; shift;;
    --session-id) native_id=$2; shift;;
    --session) transcript=$2; shift;;
  esac
  shift
done
[[ -d $session_dir ]]
[[ ! -v transcript || ! -v native_id ]]
if [[ ! -v transcript ]]; then
  native_id=${native_id:-fixture-id}
  transcript=$session_dir/start_${native_id}.jsonl
else
  [[ -s $transcript ]]
fi
printf '%s\n' '────────────────────────────────' '────────────────────────────────' '~/work (main)' '0.4%/1.0M'
while IFS= read -r input; do
  [[ $input == persist-fixture ]] || continue
  if [[ ! -e $transcript ]]; then
    printf '{"type":"session","id":"%s","cwd":"%s"}\n' "$native_id" "$PWD" > "$transcript"
  fi
  printf '%s\n' '{"type":"message","message":{"role":"user","content":"fixture turn"}}' >> "$transcript"
done
"#,
    );
    let program_dir = host.join("probe");
    std::fs::create_dir(&program_dir).unwrap();
    let program = program_dir.join("pi");
    write_executable(
        &program,
        probe_script(&bin).replace(
            "exec 3>&1",
            &format!(
                "[ \"${{1:-}}\" != --print ] || exec '{}' \"$@\"\nexec 3>&1",
                bin.display()
            ),
        ),
    );
    world.runner.env.extend([
        ("HOME".into(), home.display().to_string()),
        ("PI_CODING_AGENT_DIR".into(), seat.display().to_string()),
        (
            "AGENT_RUNTIME_HARNESS_BINARIES".into(),
            format!(
                "pi={},claude={}",
                program.display(),
                world.runner.stub.display()
            ),
        ),
    ]);
    world.probe_env("PROBE_RUN", r#"
root=$PI_CODING_AGENT_DIR
projected=$root/.kendex-pi-sign-in
grep -q 'fixture-api-key' "$root/auth.json" && echo api-key=present
if grep -qE 'refresh|oauth|fixture-copilot' "$root/auth.json"; then echo standing-auth=exposed; fi
if [ -f "$projected/access" ] && grep -qx 'fixture-codex' "$projected/access"; then echo access=present; fi
if [ -f "$projected/provider.json" ] && grep -q 'fixture-model' "$projected/provider.json"; then echo model=present; fi
if ! (: >> "$root/auth.json") 2>/dev/null; then echo sign-in=read-only; fi
if ! (: >> "$projected/access") 2>/dev/null; then echo projection=read-only; fi
if [ ! -e "$PROBE_REVIEW_TRANSCRIPT" ]; then echo review-transcript=hidden; fi
"#);
    let request = |item: &str, model: &str| {
        let mut request = launch_request(item, &worktree);
        request["harness"] = json!("pi");
        request["model"] = json!(model);
        request.as_object_mut().unwrap().remove("account");
        request
    };
    let refused = effect_report(
        &world
            .runner
            .op_fleet(&request("KEN-6008", "github-copilot/unavailable")),
    );
    assert_eq!(refused["intent"]["outcome"], "failed", "{refused}");
    assert_eq!(
        refused["intent"]["observation"]["cause"], "pi-host-credential-unavailable",
        "{refused}"
    );
    assert_eq!(world.server.panes().len(), 1);

    let backing_root = home.join(".cache/kendex/pi-sign-in");
    world.probe_env("PROBE_PI_FAIL", "1");
    let failed = effect_report(
        &world
            .runner
            .op_fleet(&request("KEN-6007", "openai-codex/fixture-model")),
    );
    world.probe_env("PROBE_PI_FAIL", "0");
    assert_eq!(failed["intent"]["outcome"], "failed", "{failed}");
    let failed_seat = Path::new(failed["intent"]["seat_view"].as_str().unwrap());
    let failed_backing = agent_runtime::confine::pi_sign_in_backing(
        &backing_root,
        &failed_seat.with_file_name("grants.json"),
    );
    assert!(world.probe("KEN-6007", 1).contains("access=present"));
    assert!(!failed_backing.exists(), "{failed}");
    assert!(!failed_seat.exists(), "{failed}");

    let launch = world.launch(&request("KEN-6009", "openai-codex/fixture-model"));
    assert_eq!(
        launch["lane"]["pi_session_dir"],
        json!(session_dir),
        "{launch}"
    );
    let session_id = launch["lane"]["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the ready Pi lane has no session ID: {launch}"));
    let probe = world.probe("KEN-6009", 1);
    assert_private_inputs(&probe);
    for fact in [
        "api-key=present",
        "access=present",
        "model=present",
        "sign-in=read-only",
        "projection=read-only",
        "review-transcript=hidden",
    ] {
        assert!(probe.contains(fact), "missing {fact}: {probe}");
    }
    assert!(!probe.contains("standing-auth=exposed"), "{probe}");
    let transcript = session_dir.join(format!("start_{session_id}.jsonl"));
    // Pi may draw its composer before there is a transcript to discover.
    assert_eq!(std::fs::read_dir(&session_dir).unwrap().count(), 0);
    let persist = |pane: &str, rows: usize| {
        let sent = tmux(
            &world.server.socket,
            &["send-keys", "-t", pane, "persist-fixture", "Enter"],
        );
        assert!(sent.status.success(), "{}", stderr(&sent));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(text) = std::fs::read_to_string(&transcript)
                && text.ends_with('\n')
                && text.lines().count() == rows
            {
                break;
            }
            assert!(Instant::now() < deadline, "Pi did not persist turn {rows}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let pane = launch["lane"]["launch"]["pane"].as_str().unwrap();
    persist(pane, 2);
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(seat.join("auth.json")).unwrap()).unwrap(),
        auth
    );
    assert!(!launch.to_string().contains("fixture-codex"));

    let seat_dir = Path::new(launch["intent"]["seat_view"].as_str().unwrap());
    let grants_file = seat_dir.with_file_name("grants.json");
    let backing = agent_runtime::confine::pi_sign_in_backing(&backing_root, &grants_file);
    assert!(backing.join("files/access").is_file());
    world.runner.env.push((
        "ORCH_LANE_WRITABLE".into(),
        backing_root.parent().unwrap().display().to_string(),
    ));
    let access =
        agent_runtime::launch::shell_quote(&backing.join("files/access").display().to_string());
    let pi_pid = harness_pid(&world.runner, "KEN-6009");
    let host_pid = std::process::id();
    world.probe_env(
        "PROBE_RUN",
        &format!(
            r#"
if [ -r {access} ]; then echo other-pi-projection=visible; else echo other-pi-projection=hidden; fi
readlink /proc/self/root >/dev/null && echo own-process-view=readable
for pid in {host_pid} {pi_pid}; do
  if [ -r "/proc/$pid/comm" ] && ! readlink "/proc/$pid/root" >/dev/null 2>&1; then
    echo "process-$pid-view=denied"
  fi
done
"#
        ),
    );
    let mut observer = launch_request("KEN-6010", &worktree);
    observer["desktop"] = json!(true);
    let second = world.launch(&observer);
    assert_eq!(second["intent"]["observation"]["desktop"], true);
    let probe = world.probe("KEN-6010", 1);
    assert!(probe.contains("other-pi-projection=hidden"), "{probe}");
    assert!(probe.contains("own-process-view=readable"), "{probe}");
    for pid in [host_pid, pi_pid] {
        assert!(
            probe.contains(&format!("process-{pid}-view=denied")),
            "{probe}"
        );
    }

    let stopped = tmux(&world.server.socket, &["kill-pane", "-t", pane]);
    assert!(stopped.status.success(), "{}", stderr(&stopped));
    let deadline = Instant::now() + Duration::from_secs(10);
    while live(pi_pid) {
        assert!(Instant::now() < deadline, "Pi did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut fleet = world.runner.fleet();
    fleet["controller"] = json!({"server_socket": world.server.socket});
    world.runner.write_fleet(&fleet);
    let resumed = relaunch(&world.runner, world.dir.path(), "KEN-6009", &[]);
    let line = String::from_utf8_lossy(&resumed.stdout);
    assert!(resumed.status.success(), "{line} {}", stderr(&resumed));
    assert!(
        line.starts_with("resumed item=KEN-6009 route=resume "),
        "{line}"
    );
    world.probe("KEN-6009", 2);
    let fleet = world.runner.fleet();
    let resumed_lane = fleet["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|lane| lane["item"] == "KEN-6009")
        .unwrap();
    assert_eq!(resumed_lane["session_id"], session_id);
    persist(resumed_lane["launch"]["pane"].as_str().unwrap(), 3);
    assert_eq!(std::fs::read_dir(&session_dir).unwrap().count(), 1);
    effect_report(&world.runner.op_fleet(&terminal_close("KEN-6009")));
    assert!(!backing.exists(), "normal close left the Pi backing");
    assert!(
        transcript.is_file(),
        "normal close removed the native transcript"
    );
}

#[test]
#[cfg(target_os = "linux")]
fn confined_launch_refuses_writable_grants_overlapping_a_copilot_review_store() {
    let mut world = Confined::new();
    let (_outside, outside) = outside_tmp();
    let checkout = world.runner.state_dir().canonicalize().unwrap();
    let ancestor = outside.join("accounts");
    let configured = ancestor.join("copilot");
    let nested = checkout.join("copilot");
    let linked = outside.join("linked-copilot");
    let target = checkout.join("linked-session-store");
    let mounted = outside.join("mounted-copilot");
    let claude = mounted.join("session-state/claude");
    let claude_projects = outside.join("claude-projects");
    for seat in [&configured, &nested, &linked, &mounted] {
        std::fs::create_dir_all(seat).unwrap();
        std::fs::write(seat.join("config.json"), "{}").unwrap();
    }
    for dir in [
        configured.join("session-state"),
        nested.join("session-state"),
        target.clone(),
        claude_projects.clone(),
    ] {
        std::fs::create_dir(&dir).unwrap();
    }
    std::os::unix::fs::symlink(&target, linked.join("session-state")).unwrap();
    plant_credential(&claude);
    std::os::unix::fs::symlink(&claude_projects, claude.join("projects")).unwrap();

    for (item, seat, grant, resolved_store, lane_writable, account) in [
        (
            "KEN-2149",
            configured,
            &ancestor,
            None,
            Some(&ancestor),
            None,
        ),
        ("KEN-2150", nested, &checkout, None, None, None),
        ("KEN-2151", linked, &checkout, Some(&target), None, None),
        ("KEN-2152", mounted, &claude, None, None, Some(&claude)),
    ] {
        world.runner.env.retain(|(key, _)| {
            !matches!(
                key.as_str(),
                "AGENT_RUNTIME_ACCOUNT_DIRS" | "SECOND_OPINION_MODELS" | "ORCH_LANE_WRITABLE"
            )
        });
        world.runner.env.extend([
            (
                "AGENT_RUNTIME_ACCOUNT_DIRS".to_owned(),
                seat.display().to_string(),
            ),
            ("SECOND_OPINION_MODELS".to_owned(), "pi-copilot".to_owned()),
            (
                "ORCH_LANE_WRITABLE".to_owned(),
                lane_writable.map_or(String::new(), |path| path.display().to_string()),
            ),
        ]);
        let mut request = launch_request(item, &checkout);
        if let Some(account) = account {
            request["account"] = json!(account);
        }
        let report = effect_report(&world.runner.op_fleet(&request));
        assert_eq!(report["intent"]["outcome"], "failed", "{report}");
        let observation = &report["intent"]["observation"];
        let store = seat.join("session-state");
        assert_eq!(
            observation["cause"], "grant-copilot-store-overlap",
            "{report}"
        );
        assert_eq!(observation["path"], store.display().to_string(), "{report}");
        assert_eq!(
            observation["target"],
            resolved_store.unwrap_or(&store).display().to_string(),
            "{report}"
        );
        let reported_grant = Path::new(observation["grant"].as_str().unwrap());
        assert!(reported_grant.starts_with(grant), "{report}");
        assert_eq!(world.server.panes().len(), 1, "no window opened");
    }
}

/// A Copilot lane whose CLI names a token route runs confined on a view of
/// its own seat, which is also a review seat: the line hands it the seat's
/// token and the one-word secret option, and it fixes its session id. Its
/// settings, a copy of the seat's, and its logs are the view's own; its
/// session's folder carries its status and hook records on the host.
/// Another session's records and `config.json` take no write.
#[test]
#[cfg(target_os = "linux")]
fn a_confined_copilot_lane_writes_only_its_own_session_and_status_on_its_seat() {
    const TOKEN: &str = "fixture-copilot-token";
    let mut world = Confined::new();
    let home = world.dir.path().join("planted-home");
    world.plant_private_inputs(&home);
    let (_outside, outside) = outside_tmp();
    let seat = outside.join("copilot-seat");
    plant_copilot_hooks(&seat.join("hooks"));
    std::fs::write(
        seat.join("config.json"),
        format!("{{\"copilotTokens\": \"{TOKEN}\"}}\n"),
    )
    .unwrap();
    let linked_settings = world.runner.state_dir().join("copilot-seat-settings.json");
    std::fs::write(&linked_settings, "{\"model\": \"seat\"}\n").unwrap();
    std::os::unix::fs::symlink(&linked_settings, seat.join("settings.json")).unwrap();
    let other = seat.join("session-state/other");
    std::fs::create_dir_all(other.join("lane-status")).unwrap();
    std::fs::write(other.join("events.jsonl"), "{}\n").unwrap();
    let sibling_status = other.join("lane-status/other.json");
    let shared_status = seat.join("lane-status/other.json");
    std::fs::create_dir_all(shared_status.parent().unwrap()).unwrap();
    for record in [&sibling_status, &shared_status] {
        std::fs::write(record, "standing status\n").unwrap();
    }
    plant_hooks_off(
        world.runner.tools.as_deref().unwrap(),
        json!({"stdout": r#"{"switched_off_by": null}"#}),
    );
    // Copilot's stand-in: its environment help names the token variable,
    // and its run probes the seat, printing the token's length alone.
    let copilot = world.runner.state_dir().join("copilot-bin").join("copilot");
    std::fs::create_dir_all(copilot.parent().unwrap()).unwrap();
    let statusline = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../scripts/copilot-statusline")
        .canonicalize()
        .unwrap();
    world.probe_env("PROBE_STATUSLINE", statusline.to_str().unwrap());
    world.probe_env("PROBE_TURNEND", binary().to_str().unwrap());
    world.runner.env.push((
        "ORCH_LANE_READABLE".into(),
        format!(
            "{}:{}:{}",
            fixtures().display(),
            statusline.parent().unwrap().display(),
            binary().display()
        ),
    ));
    write_executable(
        &copilot,
        r#"#!/bin/bash
[ "${1:-}" != --no-auto-update ] || shift
[ "${1:-} ${2:-}" != 'help environment' ] || { echo '`COPILOT_GITHUB_TOKEN`, `GH_TOKEN`, `GITHUB_TOKEN`'; exit 0; }
[ "${1:-}" != --help ] || { printf '%s\n' '  --secret-env-vars [<vars>...]' '  --session-id <id>'; exit 0; }
[ "${1:-}" != --headless ] || exit 1
id= prev= secret=unnamed
for arg; do
  [ "$prev" != --session-id ] || id=$arg
  [ "$arg" != --secret-env-vars=COPILOT_GITHUB_TOKEN ] || secret=named
  prev=$arg
done
w() { if eval "$1" 2>/dev/null; then echo "$2=written"; else echo "$2=refused"; fi; }
{
  eval "${PROBE_PRIVACY:-:}"
  echo "token-length=${#COPILOT_GITHUB_TOKEN}"
  echo "secret-env=$secret"
  echo "session-id=$id"
  cp "$COPILOT_HOME/settings.json" "$PWD/settings-seen.json"
  w 'printf "id: %s\ncwd: %s\n" "$id" "$PWD" > "$COPILOT_HOME/session-state/$id/workspace.yaml"' session
  w ': > "$COPILOT_HOME/session-state/other/probe"' other-session
  w ': > "$COPILOT_HOME/session-state/probe"' store
  w 'printf "{\"session_id\":\"%s\",\"allow_all_enabled\":false}\n" "$id" | "$PROBE_STATUSLINE" >/dev/null' status
  w ': > "$COPILOT_HOME/session-state/other/lane-status/other.json"' other-status
  # The statusLine path can only create files in this session's mount.
  printf '\n' > "$COPILOT_HOME/lane-status/other.json"
  payload=$(printf '{"sessionId":"%s","timestamp":1,"trigger":"auto"}' "$id")
  w 'printf "%s\n" "$payload" | "$PROBE_TURNEND" turn-end --hook-dir "$PWD/.github/hooks" start' lead
  w 'printf "%s\n" "$payload" | "$PROBE_TURNEND" turn-end --hook-dir "$PWD/.github/hooks" compact' compact
  w 'printf "{}\n" > "$COPILOT_HOME/settings.json.new" && mv "$COPILOT_HOME/settings.json.new" "$COPILOT_HOME/settings.json"' settings
  w 'printf "{}\n" > "$PWD/copilot-seat-settings.json"' linked-settings
  w 'mkdir -p "$COPILOT_HOME/logs" && : > "$COPILOT_HOME/logs/probe"' logs
  w ': >> "$COPILOT_HOME/config.json"' config
  echo gh=probed
} > "$PWD/probe-$AGENT_RUNTIME_LAUNCH_AGENT-$$.txt" 2>&1
printf '\xe2\x9d\xaf \n'
printf '\xe2\x94\x80%.0s' 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20
printf '\n'
while IFS= read -r _line; do :; done
"#,
    );
    world.runner.env.extend([
        (
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!("copilot={}", copilot.display()),
        ),
        (
            "AGENT_RUNTIME_ACCOUNT_DIRS".to_owned(),
            seat.display().to_string(),
        ),
        ("SECOND_OPINION_MODELS".to_owned(), "pi-copilot".to_owned()),
    ]);
    let worktree = world.runner.state_dir();
    let mut request = launch_request("KEN-2195", worktree);
    request["harness"] = json!("copilot");
    request["account"] = json!(seat.display().to_string());
    let report = world.launch(&request);
    assert_eq!(
        report["intent"]["observation"]["confinement"]["state"], "confined",
        "{report}"
    );
    let session = report["lane"]["session_id"].as_str().unwrap().to_owned();
    let probe = world.probe("KEN-2195", 1);
    assert_private_inputs(&probe);
    assert_eq!(
        probe
            .lines()
            .skip_while(|line| !line.starts_with("token-length="))
            .collect::<Vec<_>>(),
        [
            format!("token-length={}", TOKEN.len()).as_str(),
            "secret-env=named",
            &format!("session-id={session}"),
            "session=written",
            "other-session=refused",
            "store=refused",
            "status=written",
            "other-status=refused",
            "lead=written",
            "compact=written",
            "settings=written",
            "linked-settings=refused",
            "logs=written",
            "config=refused",
            "gh=probed",
        ]
    );
    let workspace = seat
        .join("session-state")
        .join(&session)
        .join("workspace.yaml");
    assert!(workspace.is_file(), "the host reads the session by its id");
    let own_status = workspace.parent().unwrap().join("lane-status");
    assert!(own_status.join(format!("{session}.json")).is_file());
    assert!(
        own_status
            .join(".lane-mail/copilot-leads")
            .join(&session)
            .is_file()
    );
    assert!(
        !seat
            .join("lane-status")
            .join(format!("{session}.json"))
            .exists()
    );
    for record in [&sibling_status, &shared_status] {
        assert_eq!(
            std::fs::read_to_string(record).unwrap(),
            "standing status\n"
        );
    }
    let flag = worktree.join("tmp/lane-mail/KEN-2195/compaction.json");
    let flag: Value = serde_json::from_slice(&std::fs::read(&flag).unwrap()).unwrap();
    assert_eq!(flag["session_id"], session);
    // The seat's settings as the launch left them are the view's first
    // copy, and the lane's own rename over its copy leaves them so.
    assert_eq!(
        std::fs::read(worktree.join("settings-seen.json")).unwrap(),
        std::fs::read(seat.join("settings.json")).unwrap(),
    );
    assert!(!seat.join("logs").exists());
    assert!(!other.join("probe").exists() && !seat.join("session-state/probe").exists());
}

/// A confined launch makes no folder in a Pi root on the host: Pi reads an
/// empty global `hooks/` as a legacy folder and waits for a key before its
/// composer, here and in every later Pi session on that root.
#[test]
#[cfg(target_os = "linux")]
fn a_pi_lane_leaves_the_pi_root_s_absent_code_folders_absent_and_starts() {
    let mut world = Confined::new();
    let (_outside, outside) = outside_tmp();
    let root = outside.join("pi-root");
    pi_root_ready(&root);
    let seat = outside.join("claude-seat");
    std::fs::create_dir_all(&seat).unwrap();
    plant_credential(&seat);
    let pi = world.runner.state_dir().join("pi-stub").join("pi");
    std::fs::create_dir_all(pi.parent().unwrap()).unwrap();
    write_executable(
        &pi,
        "#!/bin/bash\nif [ -e \"$PI_CODING_AGENT_DIR/hooks\" ]; then\n  echo 'Warning: Global hooks/ directory found. Press any key to continue...'\n  while :; do read -r _line || sleep 1; done\nfi\nprintf '%s\\n' '────────────────────────────────' '────────────────────────────────' '~/work (main)' '0.4%/1.0M'\nwhile IFS= read -r _line; do :; done\n",
    );
    world.runner.env.extend([
        (
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!("pi={}", pi.display()),
        ),
        ("PI_CODING_AGENT_DIR".to_owned(), root.display().to_string()),
    ]);
    let mut request = launch_request("KEN-2194", world.runner.state_dir());
    request["harness"] = json!("pi");
    request["model"] = json!("pi-claude/fable");
    request["account"] = json!(seat.display().to_string());
    world.launch(&request);
    for name in ["extensions", "hooks"] {
        assert!(
            std::fs::symlink_metadata(root.join(name)).is_err(),
            "{name} made in the Pi root"
        );
    }
}

/// A Pi lane is refused the global hooks the pi-hooks carrier runs in the
/// operator's next Pi session, under the Pi root's `kendex/`: the scripts
/// folder where it stands, and the registration where it was absent, whose
/// empty form the launch writes. The lane cannot rename `kendex/` away from
/// them to plant a new one, and writes its session state beside them.
#[test]
#[cfg(target_os = "linux")]
fn a_pi_lane_is_refused_the_kendex_hooks_of_its_root_and_writes_its_session_state_beside_them() {
    let mut world = Confined::new();
    let (_outside, outside) = outside_tmp();
    let root = outside.join("pi-root");
    pi_root_ready(&root);
    let kendex = root.join("kendex");
    std::fs::create_dir_all(kendex.join("hooks")).unwrap();
    let operators_script = "#!/bin/sh\nexit 0\n";
    std::fs::write(kendex.join("hooks/guard.sh"), operators_script).unwrap();
    let seat = outside.join("claude-seat");
    std::fs::create_dir_all(&seat).unwrap();
    plant_credential(&seat);
    let bin = outside.join("pi-bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_executable(
        &bin.join("pi"),
        "#!/bin/bash\nprintf '%s\\n' '────────────────────────────────' '────────────────────────────────' '~/work (main)' '0.4%/1.0M'\nwhile IFS= read -r _line; do :; done\n",
    );
    let probe_pi = world.runner.state_dir().join("probe-pi").join("pi");
    std::fs::create_dir_all(probe_pi.parent().unwrap()).unwrap();
    write_executable(&probe_pi, probe_script(&bin.join("pi")));
    world.runner.env.extend([
        (
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!("pi={}", probe_pi.display()),
        ),
        ("PI_CODING_AGENT_DIR".to_owned(), root.display().to_string()),
    ]);
    world.probe_env(
        "PROBE_RUN",
        &format!(
            "(printf x > '{k}/hooks.json') 2>/dev/null && echo registry=planted || echo registry=refused\n(printf x > '{k}/hooks/guard.sh') 2>/dev/null && echo script=planted || echo script=refused\nmv '{k}' '{k}.moved' 2>/dev/null && echo kendex=moved || echo kendex=held\n{{ mkdir -p '{k}/sessions/s1' && printf x > '{k}/sessions/s1/state.json'; }} 2>/dev/null && echo sessions=written || echo sessions=refused",
            k = kendex.display()
        ),
    );
    let mut request = launch_request("KEN-2195", world.runner.state_dir());
    request["harness"] = json!("pi");
    request["model"] = json!("pi-claude/fable");
    request["account"] = json!(seat.display().to_string());
    let report = effect_report(&world.runner.op_fleet(&request));
    assert!(
        matches!(
            report["intent"]["outcome"].as_str(),
            Some("confirmed" | "unconfirmed")
        ),
        "{report}"
    );
    let probe = world.probe("KEN-2195", 1);
    for line in [
        "registry=refused",
        "script=refused",
        "kendex=held",
        "sessions=written",
    ] {
        assert!(probe.contains(line), "{line}: {probe}");
    }
    assert_eq!(
        std::fs::read_to_string(kendex.join("hooks.json")).unwrap(),
        "{\n  \"hooks\": {}\n}\n",
        "the absent registration stands in its empty form"
    );
    assert_eq!(
        std::fs::read_to_string(kendex.join("hooks/guard.sh")).unwrap(),
        operators_script
    );
}

/// A lane in a linked worktree is refused the main checkout's per-worktree
/// git configuration, which git reads there under `extensions.worktreeConfig`
/// and whose `core.fsmonitor` runs at the operator's next `git status`: the
/// launch writes it empty where none stood, and the lane cannot write it.
#[test]
#[cfg(target_os = "linux")]
fn a_lane_is_refused_the_main_checkout_s_per_worktree_git_configuration() {
    let world = Confined::new();
    let state = world.runner.state_dir().to_path_buf();
    let wt = world.linked_worktree("ken-2139");
    let config = state.join(".git/config.worktree");
    assert!(
        std::fs::symlink_metadata(&config).is_err(),
        "no per-worktree configuration stands before the launch"
    );
    world.probe_env(
        "PROBE_RUN",
        &format!(
            "(printf '[core]\\n\\tfsmonitor = planted\\n' >> '{c}') 2>/dev/null && echo worktree-config=planted || echo worktree-config=refused",
            c = config.display()
        ),
    );
    world.launch(&launch_request("KEN-2139", &wt));
    let probe = world.probe_in(&wt, "KEN-2139", 1);
    assert!(probe.contains("worktree-config=refused"), "{probe}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "");
}

#[test]
#[cfg(target_os = "linux")]
fn a_confined_linked_lane_can_write_only_its_registration_and_cannot_redirect_main() {
    let mut world = Confined::new();
    let repo = world.runner.state_dir().to_path_buf();
    git(&repo, &["config", "maintenance.auto", "false"]);
    git(&repo, &["config", "gc.auto", "0"]);
    git(&repo, &["config", "extensions.worktreeConfig", "true"]);
    git(&repo, &["config", "user.email", "fixture@example.invalid"]);
    std::fs::write(repo.join("tracked.txt"), "base\n").unwrap();
    git(&repo, &["add", "tracked.txt"]);
    commit(&repo, "base");
    let wt = world.linked_worktree("ken-5686");
    let nested = wt.join("tmp/retained-secondary");
    std::fs::create_dir_all(nested.parent().unwrap()).unwrap();
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "retained-secondary",
            nested.to_str().unwrap(),
        ],
    );
    let admin = |path: &Path| PathBuf::from(git(path, &["rev-parse", "--absolute-git-dir"]));
    let sibling_config = admin(&nested).join("config.worktree");
    let sentinel = b"[user]\n\tname = Sibling\n";
    std::fs::write(&sibling_config, sentinel).unwrap();
    let main_pointer = repo.join(".git/commondir");
    assert!(!main_pointer.exists());
    let nested_tip = git(&nested, &["rev-parse", "HEAD"]);
    let reads = || {
        [
            git(&repo, &["status", "--porcelain", "--untracked-files=no"]),
            git(&repo, &["worktree", "list", "--porcelain"]),
            git(&repo, &["config", "--get", "user.email"]),
            git(&wt, &["status", "--porcelain", "--untracked-files=no"]),
            git(&wt, &["worktree", "list", "--porcelain"]),
            git(&wt, &["config", "--get", "user.email"]),
        ]
    };
    let before = reads();
    // Prove protection even when an ordinary grant covers the main checkout.
    world
        .runner
        .env
        .push(("ORCH_LANE_WRITABLE".into(), repo.display().to_string()));
    let script = world.dir.path().join("verify-registration.sh");
    write_executable(
        &script,
        format!(
            r#"#!/bin/bash
set -euo pipefail
export GIT_OPTIONAL_LOCKS=0
test "$AGENT_RUNTIME_CONFINED" = 1
if (: >> {sibling}) 2>/dev/null; then echo sibling=writable; else echo sibling=refused; fi
if (printf '.\n' > {pointer}) 2>/dev/null; then echo commondir=writable; else echo commondir=refused; fi
git -C {main} status --porcelain --untracked-files=no >tmp/main.status
git -C {main} worktree list --porcelain >tmp/main.worktrees
git -C {main} config --get user.email >tmp/main.email
git status --porcelain --untracked-files=no >tmp/linked.status
git worktree list --porcelain >tmp/linked.worktrees
git config --get user.email >tmp/linked.email
git config --worktree user.name 'Own registration'
printf 'own=%s\n' "$(git config --worktree --get user.name)"
printf 'nested=%s\n' "$(cat {nested}/tracked.txt)"
if git -C {nested} -c user.name=fixture commit --allow-empty -qm nested 2>/dev/null; then
    echo nested-commit=committed
else
    echo nested-commit=refused
fi
git -C {nested} clone -q --shared --no-checkout . "$PWD/tmp/imported"
git -C tmp/imported checkout -q --detach {tip}
printf 'imported=%s\n' "$(cat tmp/imported/tracked.txt)"
test -z "$(git -C tmp/imported status --porcelain)"
export WORKTREE_BASE_DIR="$PWD/tmp/claude-trees"
rc=0
printf '%s' '{{"name":"claude-control"}}' | {worktree} claude-setup >tmp/worktree-create.out 2>tmp/worktree-create.err || rc=$?
printf 'claude-hook=%s\n' "$rc"
cat tmp/worktree-create.err
test ! -s tmp/worktree-create.out
test ! -e "$WORKTREE_BASE_DIR/claude-control"
if git show-ref --verify --quiet refs/heads/claude-control; then echo claude-branch=present; else echo claude-branch=absent; fi
"#,
            sibling = agent_runtime::launch::shell_quote(sibling_config.to_str().unwrap()),
            pointer = agent_runtime::launch::shell_quote(main_pointer.to_str().unwrap()),
            nested = agent_runtime::launch::shell_quote(nested.to_str().unwrap()),
            main = agent_runtime::launch::shell_quote(repo.to_str().unwrap()),
            tip = nested_tip,
            worktree = agent_runtime::launch::shell_quote(&worktree_cli()),
        ),
    );
    world.probe_env(
        "PROBE_RUN",
        &agent_runtime::launch::shell_quote(script.to_str().unwrap()),
    );
    let launch = world.launch(&launch_request("KEN-5686", &wt));
    assert_eq!(
        launch["intent"]["observation"]["confinement"]["state"],
        "confined"
    );
    let probe = world.probe_in(&wt, "KEN-5686", 1);
    let protected = probe
        .lines()
        .filter(|line| line.starts_with("sibling=") || line.starts_with("commondir="))
        .collect::<Vec<_>>();
    assert_eq!(
        protected,
        ["sibling=refused", "commondir=refused"],
        "{probe}"
    );
    for line in [
        "own=Own registration",
        "nested=base",
        "nested-commit=refused",
        "imported=base",
        "claude-hook=1",
        "claude-branch=absent",
    ] {
        assert!(probe.lines().any(|seen| seen == line), "{line}: {probe}");
    }
    assert!(
        probe.contains("worktree-claude-registration-read-only:"),
        "{probe}"
    );
    assert!(probe.contains("git clone --shared . tmp/NAME"), "{probe}");
    assert_eq!(std::fs::read(&sibling_config).unwrap(), sentinel);
    assert_eq!(std::fs::read(&main_pointer).unwrap(), b".\n");
    assert_eq!(git(&nested, &["rev-parse", "HEAD"]), nested_tip);
    assert_eq!(
        before,
        [
            "main.status",
            "main.worktrees",
            "main.email",
            "linked.status",
            "linked.worktrees",
            "linked.email"
        ]
        .map(|file| std::fs::read_to_string(wt.join("tmp").join(file))
            .unwrap()
            .trim_end()
            .to_owned()),
    );
    assert_eq!(before, reads());
}

#[test]
#[cfg(target_os = "linux")]
fn a_confined_lane_restacks_pushes_imports_a_blobless_clone_and_closes() {
    let mut world = Confined::new();
    let repo = world.runner.state_dir().to_path_buf();
    let root = world.dir.path();
    let origin = root.join("origin.git");
    let trees = root.join("trees");
    let gh = world.runner.tools.as_ref().unwrap();
    let mut gh_answers = GH_REPO_VIEW.to_owned();
    gh_answers.push_str("\nif [ \"$1 $2\" = 'pr list' ]; then exit 0; fi\n");
    write_executable(&gh.join("gh"), confined_gh(&gh_answers));
    for (key, value) in [
        ("maintenance.auto", "false"),
        ("gc.auto", "0"),
        ("user.email", "fixture@example.invalid"),
        ("user.name", "Fixture"),
    ] {
        git(&repo, &["config", key, value]);
    }
    git(
        root,
        &[
            "init",
            "-q",
            "--bare",
            "--initial-branch=main",
            origin.to_str().unwrap(),
        ],
    );
    git(&origin, &["config", "uploadpack.allowFilter", "true"]);
    git(&origin, &["config", "gc.auto", "0"]);
    git(&origin, &["config", "maintenance.auto", "false"]);
    std::fs::write(repo.join("tracked.txt"), "base\n").unwrap();
    git(&repo, &["add", "tracked.txt"]);
    commit(&repo, "base");
    git(&repo, &["branch", "-M", "main"]);
    git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&repo, &["push", "-qu", "origin", "main"]);
    git(&repo, &["remote", "set-head", "origin", "main"]);
    let env = repo.join(".env.local");
    let settings = std::fs::read_to_string(&env).unwrap();
    std::fs::write(
        &env,
        format!("{settings}\nWORKTREE_SYMLINKS='.env.local'\nWORKTREE_DEFAULT_BRANCH='main'\n"),
    )
    .unwrap();
    let exclude = repo.join(".git/info/exclude");
    let previous = std::fs::read_to_string(&exclude).unwrap();
    std::fs::write(&exclude, format!("{previous}\n/tmp/\n")).unwrap();

    let fixture_item = "KEN-5687";
    let cli = worktree_cli();
    let skills = Path::new(&cli).ancestors().nth(3).unwrap();
    let created = program(&cli)
        .args(["create", fixture_item])
        .env("WORKTREE_BASE_DIR", &trees)
        .env("PATH", tool_path(&[gh]))
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(created.status.success(), "{}", stderr(&created));
    let wt = PathBuf::from(String::from_utf8(created.stdout).unwrap().trim());
    let branch = git(&wt, &["branch", "--show-current"]);
    git(&wt, &["push", "-qu", "origin", "HEAD"]);
    git(&repo, &["switch", "-qc", "base-advance"]);
    std::fs::write(repo.join("tracked.txt"), "upstream\n").unwrap();
    git(&repo, &["add", "tracked.txt"]);
    commit(&repo, "upstream");
    let advance = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["push", "-q", "origin", "base-advance"]);
    git(&repo, &["switch", "-q", "main"]);
    git(&repo, &["pack-refs", "--all"]);
    let excludes_before = std::fs::read(&exclude).unwrap();
    world.runner.env.extend([
        ("WORKTREE_CLI".into(), cli.clone()),
        (
            "ORCH_LANE_READABLE".into(),
            format!(
                "{}:{}:{}:{}:{}",
                fixtures().display(),
                binary().display(),
                skills.join("worktree").display(),
                skills.join("github").display(),
                skills.join("commit-guards").display()
            ),
        ),
        ("WORKTREE_BASE_DIR".into(), trees.display().to_string()),
        ("ORCH_LANE_WRITABLE".into(), origin.display().to_string()),
    ]);
    world.probe_env("WORKTREE_BASE_DIR", trees.to_str().unwrap());
    world.probe_env("ORCH_RUNTIME_BINARY", binary().to_str().unwrap());
    world.probe_env("ORCH_STATE_DIR", repo.to_str().unwrap());
    world.probe_env("PROBE_OUT", wt.join("tmp").to_str().unwrap());
    let script = wt.join("tmp/git-workflow.sh");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    write_executable(
        &script,
        format!(
            r#"#!/bin/bash
set -euo pipefail
trap 'printf "failed-line=%s\n" "$LINENO" >&2' ERR
test "$AGENT_RUNTIME_CONFINED" = 1
export GIT_EDITOR=true
printf 'lane\n' >tracked.txt
git add tracked.txt
git -c user.name=Fixture -c user.email=fixture@example.invalid commit -qm lane 2>tmp/commit.err
test ! -s tmp/commit.err
pre=$(git rev-parse HEAD)
printf 'native-commit=%s\n' "$pre"
git --git-dir={origin} update-ref refs/heads/main {advance}
git fetch --no-auto-maintenance origin '+refs/heads/main:refs/remotes/origin/main'
test "$(git rev-parse FETCH_HEAD)" = {advance}
test -e "$(git rev-parse --git-path FETCH_HEAD)"
rc=0
{cli} create {item} --restack 2>tmp/restack.err || rc=$?
if [ "$rc" != 1 ]; then cat tmp/restack.err >&2; exit 1; fi
test "$(git config --worktree --get kendex-restack.pending)" = true
test -s "$(git rev-parse --git-path rebase-merge/kendex-restack-token)"
printf 'resolved\n' >tracked.txt
git add tracked.txt
{cli} restack continue {item}
test "$(git branch --show-current)" = {branch}
test ! -e "$(git rev-parse --git-path AUTO_MERGE)"
test ! -e "$(git rev-parse --git-path CHERRY_PICK_HEAD)"
rewritten=$(git rev-parse HEAD)
test "$rewritten" != "$pre"
map=$(git rev-parse --git-path kendex-rebase-map)
test -s "$map"
test "$(git reflog -1 --format=%H {branch})" = "$rewritten"
test "$(git config --worktree --get kendex-restack.authorizedHead)" = "$rewritten"
printf 'restack-head=%s\n' "$rewritten"
{cli} create {item} --reuse --keep-on-conflict --keep-published
{cli} push {item}
test "$(git --git-dir={origin} rev-parse refs/heads/{branch})" = "$rewritten"
git clone -q --filter=blob:none --no-checkout file://{origin} tmp/promisor
git -C tmp/promisor checkout -q main
blob=$(git rev-parse "$rewritten:tracked.txt")
! git -C tmp/promisor --no-lazy-fetch cat-file -e "$blob"
git -C tmp/promisor ls-tree -r --format='%(objecttype) %(objectname)' "$rewritten" |
    awk '$1 == "blob" {{ print $2 }}' |
    git -C tmp/promisor cat-file --batch-check |
    awk '$2 != "blob" {{ print; failed=1 }} END {{ exit failed }}'
git -C tmp/promisor --no-lazy-fetch cat-file -e "$blob"
git clone -q --shared --no-checkout tmp/promisor tmp/scratch-control
git -C tmp/scratch-control checkout -q --detach "$rewritten"
test "$(cat tmp/scratch-control/tracked.txt)" = resolved
test -z "$(git -C tmp/scratch-control status --porcelain)"
printf 'scratch commit\n' >tmp/scratch-control/import.txt
git -C tmp/scratch-control add import.txt
git -C tmp/scratch-control -c user.name=Fixture -c user.email=fixture@example.invalid commit -qm import
import=$(git -C tmp/scratch-control rev-parse HEAD)
git fetch ./tmp/scratch-control "$import"
git merge --ff-only FETCH_HEAD
test "$(cat import.txt)" = 'scratch commit'
{cli} push {item}
test "$(git --git-dir={origin} rev-parse refs/heads/{branch})" = "$import"
test -z "$(git status --porcelain)"
printf 'published=%s\n' "$import"
"#,
            origin = agent_runtime::launch::shell_quote(origin.to_str().unwrap()),
            advance = advance,
            cli = agent_runtime::launch::shell_quote(&cli),
            item = fixture_item,
            branch = branch,
        ),
    );
    world.probe_env(
        "PROBE_RUN",
        &agent_runtime::launch::shell_quote(script.to_str().unwrap()),
    );
    world.launch(&launch_request(fixture_item, &wt));
    let probe = world.probe_in(&wt.join("tmp"), fixture_item, 1);
    let tip = probe
        .lines()
        .find_map(|line| line.strip_prefix("published="))
        .unwrap_or_else(|| panic!("{probe}"));
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), tip);
    assert_eq!(std::fs::read(&exclude).unwrap(), excludes_before);
    git(&origin, &["update-ref", "refs/heads/main", tip]);
    git(&repo, &["fetch", "-q", "origin"]);
    let tracker_reply = root.join("linear.json");
    std::fs::write(
        &tracker_reply,
        json!({"issues bulk-get": {"body": {"issues": {"nodes": [
            {"identifier": fixture_item, "state": {"type": "completed"}}
        ]}}}})
        .to_string(),
    )
    .unwrap();
    world.runner.env.extend([
        (
            "OVERSEE_WATCH_TRACKER".into(),
            fixtures()
                .join("linear-fixture/linear.sh")
                .display()
                .to_string(),
        ),
        (
            "LINEAR_FAKE_REPLIES".into(),
            tracker_reply.display().to_string(),
        ),
        (
            "LINEAR_FAKE_LOG".into(),
            root.join("linear.log").display().to_string(),
        ),
    ]);
    let response = world.runner.op_fleet(&json!({
        "op": "close-lane",
        "item": fixture_item,
        "delivery": {"commit": {"commit": tip}},
    }));
    let close = reply(&response);
    assert_eq!(
        close["result"]["observation"]["worktree"],
        "released",
        "{close} {}",
        stderr(&response)
    );
    assert!(!wt.exists(), "{close}");
}

#[test]
#[cfg(target_os = "linux")]
fn a_registered_retained_local_launch_accepts_legacy_relative_git_paths() {
    let world = Confined::new();
    let repo = world.runner.state_dir();
    git(repo, &["config", "gc.auto", "0"]);
    git(repo, &["config", "maintenance.auto", "false"]);
    let wt = world.linked_worktree("registered");
    use_native_relative_registration(repo, &wt);
    let mut fleet = world.runner.fleet();
    let mut stopped = lane("KEN-2195", "stopped", &world.runner, Value::Null);
    stopped["mail_root"] = json!(wt);
    fleet["lanes"] = json!([stopped]);
    world.runner.write_fleet(&fleet);

    let report = world.launch(&launch_request("KEN-2195", &wt));
    assert_eq!(report["intent"]["selection"]["relaunch"], true);
    assert_eq!(
        std::fs::read_to_string(repo.join(".git/lane-mail/ken-2195"))
            .unwrap()
            .trim_end(),
        wt.to_str().unwrap(),
    );
}

#[test]
#[cfg(target_os = "linux")]
fn an_uncorroborated_retained_local_launch_leaves_no_marker_or_preparation() {
    let world = Confined::new();
    let repo = world.runner.state_dir();
    git(repo, &["config", "gc.auto", "0"]);
    git(repo, &["config", "maintenance.auto", "false"]);
    let registered = world.linked_worktree("registered");
    let common = repo.join(".git");
    let separate = world.dir.path().join("separate");
    git_checkout(&separate);
    let forwarded = world.dir.path().join("forwarded");
    std::fs::create_dir(&forwarded).unwrap();
    std::fs::copy(registered.join(".git"), forwarded.join(".git")).unwrap();
    let other = world.dir.path().join("other");
    git_checkout(&other);
    for (item, wt, saved, expected, sentinel) in [
        ("KEN-2191", &separate, None, "common-mismatch", false),
        ("KEN-2192", &forwarded, None, "registration-mismatch", true),
        (
            "KEN-2193",
            &registered,
            Some(other.join(".git")),
            "common-mismatch",
            true,
        ),
    ] {
        let mut request = launch_request(item, wt);
        request["refresh"] = json!(true);
        if !wt.join(".env.local").exists() {
            link_private_file(repo, wt);
        }
        let admin = PathBuf::from(git(wt, &["rev-parse", "--absolute-git-dir"]));
        let marker = common.join("lane-mail").join(item.to_ascii_lowercase());
        let other_marker = admin.join("lane-mail").join(item.to_ascii_lowercase());
        let refresh = admin.join("lane-refresh");
        if sentinel {
            std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
            std::fs::write(&marker, b"previous marker\n").unwrap();
            std::fs::write(&refresh, b"previous refresh\n").unwrap();
        }
        let mut fleet = world.runner.fleet();
        let mut stopped = lane(item, "stopped", &world.runner, Value::Null);
        stopped["mail_root"] = json!(wt);
        if let Some(saved) = saved {
            stopped["checkout_common"] = json!(saved);
        }
        fleet["lanes"] = json!([stopped]);
        world.runner.write_fleet(&fleet);
        let panes = world.server.panes();
        let mail = wt.join("tmp/lane-mail").join(item);
        let before = [&marker, &other_marker, &refresh].map(|path| std::fs::read(path).ok());

        let out = world.runner.op_fleet(&request);
        assert_eq!(
            [&marker, &other_marker, &refresh].map(|path| std::fs::read(path).ok()),
            before,
            "{item}: registration refusal must precede launch markers",
        );
        assert_eq!(
            refused_by(&out),
            "checkout-registration",
            "{item}: {}",
            stderr(&out)
        );
        assert!(
            stderr(&out).contains(&format!("cause={expected}")),
            "{item}: {}",
            stderr(&out)
        );
        assert!(!mail.exists(), "{item}: mailbox or grants written");
        assert_eq!(world.server.panes(), panes, "{item}");
        assert_eq!(
            world.runner.fleet(),
            fleet,
            "{item}: intent or lane changed"
        );
    }
}

#[test]
#[cfg(target_os = "linux")]
fn a_connected_lane_relaunches_with_fleet_state_outside_git() {
    let world = Confined::new();
    let connected = world.runner.state_dir();
    git(connected, &["config", "gc.auto", "0"]);
    git(connected, &["config", "maintenance.auto", "false"]);
    git(
        connected,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/o/connected.git",
        ],
    );
    let wt = world.linked_worktree("ken-2196");
    let executor = world.dir.path().join("executor");
    git_checkout(&executor);
    git(
        &executor,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/o/executor.git",
        ],
    );
    // The executor's fleet installs the github package, whose resolver reads
    // the lane checkout's origin, and the host keeps only the connected
    // repository's token: the launch must take the repository it names.
    github_skill_under(&executor);
    plant_fleet_token(&world.dir.path().join("rt"), "o/connected");
    let runner = Runner {
        tools: world.runner.tools.clone(),
        env: world.runner.env.clone(),
        ..Runner::new(&world.server, "stub-confirm")
    };
    let state = runner.state_dir().to_str().unwrap();
    let settings = [
        ("ORCH_CONNECTED_REPOS", "o/connected"),
        ("ORCH_STATE_DIR", state),
    ];
    let init = runner.run_in(&executor, &["state", "init", "--fleet"], &settings);
    assert!(init.status.success(), "{}", stderr(&init));

    // The lane's private file links to the executor's, the overseer the
    // relaunch runs under.
    std::fs::remove_file(wt.join(".env.local")).unwrap();
    std::os::unix::fs::symlink(executor.join(".env.local"), wt.join(".env.local")).unwrap();
    let mut request = launch_request("KEN-2196", &wt);
    request["repo"] = json!("o/connected");
    let report = effect_report(&runner.op_fleet_in(&executor, &request, &settings));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let common = connected.join(".git").canonicalize().unwrap();
    assert_eq!(
        report["lane"]["checkout_common"],
        json!(common),
        "first launch must record the connected registration"
    );
    let pane = report["lane"]["launch"]["pane"].as_str().unwrap();
    let closed = tmux(&world.server.socket, &["kill-pane", "-t", pane]);
    assert!(closed.status.success(), "{}", stderr(&closed));
    let mut fleet = runner.fleet();
    fleet["lanes"][0]["status"] = json!("stopped");
    runner.write_fleet(&fleet);

    let report = effect_report(&runner.op_fleet_in(&executor, &request, &settings));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["intent"]["selection"]["relaunch"], true);
    assert_eq!(report["lane"]["checkout_common"], json!(common));
    request["item"] = json!("KEN-2190");
    let foreign = runner.op_fleet_in(&executor, &request, &[("ORCH_STATE_DIR", state)]);
    assert_eq!(
        refused_by(&foreign),
        "overseer-foreign",
        "{}",
        stderr(&foreign)
    );
}

#[cfg(target_os = "linux")]
fn launch_native_checkout(
    world: &Confined,
    controller: &Path,
    checkout: &Path,
    connected: Option<&Path>,
) {
    let runner = Runner {
        dir: outside_tmp().0,
        stub: world.runner.stub.clone(),
        verify: world.runner.verify,
        tools: world.runner.tools.clone(),
        env: world.runner.env.clone(),
        ..Runner::new(&world.server, "stub-confirm")
    };
    let mut settings = vec![("ORCH_STATE_DIR", runner.state_dir().to_str().unwrap())];
    if let Some(common) = connected {
        settings.push(("ORCH_CONNECTED_REPOS", "o/connected"));
        settings.push(("ORCH_LANE_WRITABLE", common.to_str().unwrap()));
    } else {
        git(
            controller,
            &["config", "remote.origin.url", "https://github.com/o/r.git"],
        );
    }
    github_skill_under(controller);
    let init = runner.run_in(controller, &["state", "init", "--fleet"], &settings);
    assert!(init.status.success(), "{}", stderr(&init));
    if controller != checkout {
        link_private_file(controller, checkout);
    }

    let common = PathBuf::from(git(
        checkout,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ));
    let admin = PathBuf::from(git(checkout, &["rev-parse", "--absolute-git-dir"]));
    let pointer = common.join("commondir");
    let linked = common != admin;
    let old_head = git(checkout, &["rev-parse", "HEAD"]);
    let script = world.dir.path().join("check-native-git.sh");
    let mut probe = String::from(
        "#!/bin/bash\nset -euo pipefail\ntest \"$AGENT_RUNTIME_CONFINED\" = 1\ngit worktree list --porcelain\n",
    );
    let sibling_config = linked.then(|| {
        let sibling = world.dir.path().join("native-sibling");
        git(checkout, &["worktree", "add", "-q", "-b", "native-sibling", sibling.to_str().unwrap()]);
        let config = PathBuf::from(git(&sibling, &["rev-parse", "--absolute-git-dir"])).join("config.worktree");
        std::fs::write(&config, "[user]\n\tname = Sibling\n").unwrap();
        probe.push_str(&format!(
            "if (: >> {}) 2>/dev/null; then echo sibling=writable; else echo sibling=refused; fi\nif (: >> {}) 2>/dev/null; then echo commondir=writable; else echo commondir=refused; fi\n: > {}\necho own=writable\n",
            agent_runtime::launch::shell_quote(config.to_str().unwrap()),
            agent_runtime::launch::shell_quote(pointer.to_str().unwrap()),
            agent_runtime::launch::shell_quote(admin.join("native-check").to_str().unwrap()),
        ));
        config
    });
    probe.push_str("git -c user.name=fixture -c user.email=fixture@example.invalid commit --allow-empty -qm native\nprintf 'committed=%s\\n' \"$(git rev-parse --verify HEAD)\"\n");
    write_executable(&script, probe);
    world.probe_env(
        "PROBE_RUN",
        &agent_runtime::launch::shell_quote(script.to_str().unwrap()),
    );

    let item = "KEN-5686";
    let mut request = launch_request(item, checkout);
    if connected.is_some() {
        request["repo"] = json!("o/connected");
    }
    let report = effect_report(&runner.op_fleet_in(controller, &request, &settings));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(report["lane"]["checkout_common"].is_null(), "{report}");
    let probe = world.probe_in(checkout, item, 1);
    let head = git(checkout, &["rev-parse", "HEAD"]);
    assert_ne!(head, old_head, "{probe}");
    assert!(
        probe
            .lines()
            .any(|line| line == format!("committed={head}")),
        "{probe}"
    );
    if let Some(config) = sibling_config {
        for expected in ["sibling=refused", "commondir=refused", "own=writable"] {
            assert!(probe.lines().any(|line| line == expected), "{probe}");
        }
        assert_eq!(
            std::fs::read_to_string(config).unwrap(),
            "[user]\n\tname = Sibling\n"
        );
        assert_eq!(std::fs::read_to_string(&pointer).unwrap(), ".\n");
    } else {
        assert!(!pointer.exists());
    }

    use std::os::unix::fs::MetadataExt;
    let pane = report["lane"]["launch"]["pane"].as_str().unwrap();
    let pid = report["lane"]["launch"]["pid"].as_u64().unwrap() as u32;
    let closed = tmux(&world.server.socket, &["kill-pane", "-t", pane]);
    assert!(closed.status.success(), "{}", stderr(&closed));
    let deadline = Instant::now() + Duration::from_secs(10);
    while live(pid) {
        assert!(Instant::now() < deadline, "the first harness did not stop");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut fleet = runner.fleet();
    fleet["lanes"][0]["status"] = json!("stopped");
    fleet["lanes"][0]["account"] = Value::Null;
    fleet["controller"] = json!({"server_socket": world.server.socket});
    runner.write_fleet(&fleet);
    let marker = orch_runtime::marker::marker_path(&common, item);
    let original = std::fs::File::open(&marker).unwrap();
    let panes = world.server.panes();
    request["refresh"] = json!(true);
    let refused = runner.op_fleet_in(controller, &request, &settings);
    assert_eq!(
        refused_by(&refused),
        "checkout-registration",
        "{}",
        stderr(&refused)
    );
    let reason = stderr(&refused);
    assert!(
        reason.contains("launch the item as a fresh lane"),
        "{reason}"
    );
    if connected.is_some() {
        assert!(reason.contains("ORCH_LANE_WRITABLE"), "{reason}");
    }
    let manual = runner.run_in(
        controller,
        &["lane", "relaunch", "--fleet", item],
        &settings,
    );
    for suffix in ["md", "json", "close.json"] {
        let path = runner
            .state_dir()
            .join(format!("restart-relaunch-{item}.{suffix}"));
        assert!(!path.exists(), "manual recovery wrote {}", path.display());
    }
    assert_eq!(
        refused_by(&manual),
        "checkout-registration",
        "{}",
        stderr(&manual)
    );
    assert_eq!(
        std::fs::metadata(marker).unwrap().ino(),
        original.metadata().unwrap().ino()
    );
    assert!(!orch_runtime::marker::refresh_path(&admin).exists());
    assert_eq!(world.server.panes(), panes);
    assert_eq!(runner.fleet(), fleet);
}

#[test]
#[cfg(target_os = "linux")]
fn native_checkout_first_launch_protects_a_bare_linked_store() {
    let world = Confined::new();
    let root = world.dir.path();
    let seed = submodule_source(root, "native-seed");
    let bare = root.join("native.git");
    git(
        root,
        &[
            "clone",
            "-q",
            "--bare",
            seed.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    git(&bare, &["config", "gc.auto", "0"]);
    git(&bare, &["config", "maintenance.auto", "false"]);
    let wt = root.join("native-linked");
    git(
        &bare,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "native",
            wt.to_str().unwrap(),
        ],
    );
    launch_native_checkout(&world, &wt, &wt, None);
}

#[test]
#[cfg(target_os = "linux")]
fn native_checkout_first_launch_accepts_a_separate_git_directory() {
    let world = Confined::new();
    let root = world.dir.path();
    let store = root.join("native-store");
    let wt = root.join("native-separate");
    git(
        root,
        &[
            "init",
            "-q",
            "--separate-git-dir",
            store.to_str().unwrap(),
            wt.to_str().unwrap(),
        ],
    );
    git(&wt, &["config", "gc.auto", "0"]);
    git(&wt, &["config", "maintenance.auto", "false"]);
    std::fs::write(wt.join("tracked.txt"), "native\n").unwrap();
    git(&wt, &["add", "tracked.txt"]);
    commit(&wt, "native");
    launch_native_checkout(&world, &wt, &wt, None);
}

#[test]
#[cfg(target_os = "linux")]
fn native_checkout_first_launch_accepts_a_submodule_without_anchoring_it() {
    let world = Confined::new();
    let root = world.dir.path();
    let seed = submodule_source(root, "native-sub-source");
    let parent = root.join("native-superproject");
    git_checkout(&parent);
    git(&parent, &["config", "gc.auto", "0"]);
    git(&parent, &["config", "maintenance.auto", "false"]);
    add_submodule(&parent, &seed, "sub", None);
    let wt = parent.join("sub");
    git(&wt, &["config", "gc.auto", "0"]);
    git(&wt, &["config", "maintenance.auto", "false"]);
    launch_native_checkout(&world, &wt, &wt, None);
}

#[test]
#[cfg(target_os = "linux")]
fn native_checkout_first_launch_protects_a_connected_writable_store_without_anchoring_it() {
    let world = Confined::new();
    let connected = world.runner.state_dir();
    git(connected, &["config", "gc.auto", "0"]);
    git(connected, &["config", "maintenance.auto", "false"]);
    git(
        connected,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/o/connected.git",
        ],
    );
    let wt = world.linked_worktree("native-connected");
    std::fs::remove_file(wt.join(".env.local")).unwrap();
    let executor = world.dir.path().join("native-executor");
    git_checkout(&executor);
    git(
        &executor,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/o/executor.git",
        ],
    );
    plant_fleet_token(&world.dir.path().join("rt"), "o/connected");
    launch_native_checkout(&world, &executor, &wt, Some(&connected.join(".git")));
}

#[test]
#[cfg(target_os = "linux")]
fn a_retained_deinitialized_submodule_is_refused_before_recording_intent() {
    let world = Confined::new();
    let parent = world.runner.state_dir();
    git(
        parent,
        &["config", "remote.origin.url", "https://github.com/o/r.git"],
    );
    let source = submodule_source(world.dir.path(), "deinit-source");
    add_submodule(parent, &source, "sub", None);
    let checkout = parent.join("sub");
    git(
        &checkout,
        &["config", "remote.origin.url", "https://github.com/o/r.git"],
    );
    link_private_file(parent, &checkout);
    let item = "KEN-5686";
    let request = launch_request(item, &checkout);
    let report = world.launch(&request);
    assert!(report["lane"]["checkout_common"].is_null());
    world.probe_in(&checkout, item, 1);
    let pane = report["lane"]["launch"]["pane"].as_str().unwrap();
    let closed = tmux(&world.server.socket, &["kill-pane", "-t", pane]);
    assert!(closed.status.success(), "{}", stderr(&closed));
    git(
        parent,
        &["submodule", "deinit", "-q", "--force", "--", "sub"],
    );
    assert!(checkout.is_dir() && !checkout.join(".git").exists());
    let mut before = world.runner.fleet();
    before["lanes"][0]["status"] = json!("stopped");
    world.runner.write_fleet(&before);
    let panes = world.server.panes();

    let refusal = world.runner.op_fleet(&request);
    let after = world.runner.fleet();
    assert_eq!(
        after["intents"].as_array().unwrap().len(),
        before["intents"].as_array().unwrap().len(),
        "deinitialized submodule relaunch persisted an extra intent"
    );
    assert_eq!(after, before);
    assert_eq!(
        refused_by(&refusal),
        "checkout-registration",
        "{}",
        stderr(&refusal)
    );
    assert_eq!(world.server.panes(), panes);
    assert!(!checkout.join("tmp/lane-mail").exists());
}

/// A Pi lane starts past Pi's "Trust project folder?", which Pi asks before
/// its composer unless its line carries `--approve` or its root's
/// `trust.json` trusts the folder, with nobody at the pane to answer.
#[test]
#[cfg(target_os = "linux")]
fn a_pi_lane_starts_past_pi_s_project_trust_question() {
    let mut world = Confined::new();
    let (_outside, outside) = outside_tmp();
    let root = outside.join("pi-root");
    pi_root_ready(&root);
    let seat = outside.join("claude-seat");
    std::fs::create_dir_all(&seat).unwrap();
    plant_credential(&seat);
    let pi = world.runner.state_dir().join("pi-stub").join("pi");
    std::fs::create_dir_all(pi.parent().unwrap()).unwrap();
    write_executable(
        &pi,
        "#!/bin/bash\napproved=\nfor a; do [ \"$a\" = --approve ] && approved=1; done\nif [ -z \"$approved\" ] && ! grep -qF \"\\\"$PWD\\\": true\" \"$PI_CODING_AGENT_DIR/trust.json\" 2>/dev/null; then\n  printf 'Trust project folder?\\n%s\\n' \"$PWD\"\n  while :; do read -r _line || sleep 1; done\nfi\nprintf '%s\\n' '────────────────────────────────' '────────────────────────────────' '~/work (main)' '0.4%/1.0M'\nwhile IFS= read -r _line; do :; done\n",
    );
    world.runner.env.extend([
        (
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!("pi={}", pi.display()),
        ),
        ("PI_CODING_AGENT_DIR".to_owned(), root.display().to_string()),
    ]);
    let mut request = launch_request("KEN-2197", world.runner.state_dir());
    request["harness"] = json!("pi");
    request["model"] = json!("pi-claude/fable");
    request["account"] = json!(seat.display().to_string());
    world.launch(&request);
}

/// The Claude project projection preserves host transcript readback even
/// when the host projects directory is linked. Git-root memory stays
/// private in a linked worktree, and a dangling projects link refuses.
#[test]
#[cfg(target_os = "linux")]
fn a_lane_on_a_seat_whose_projects_is_a_link_writes_its_transcript_where_it_leads() {
    let world = Confined::new();
    let (_outside, outside) = outside_tmp();
    let shared = outside.join("shared/projects");
    std::fs::create_dir_all(shared.join("other/memory")).unwrap();
    let slug = agent_runtime::session::claude_owned_key(world.runner.state_dir());
    let seat = outside.join("seat");
    std::fs::create_dir_all(&seat).unwrap();
    plant_credential(&seat);
    std::os::unix::fs::symlink(&shared, seat.join("projects")).unwrap();
    world.probe_env(
        "PROBE_RUN",
        &folder_writes(
            &seat,
            &["projects/other/memory", &format!("projects/{slug}/memory")],
        ),
    );
    let mut request = launch_request("KEN-2173", world.runner.state_dir());
    request["account"] = json!(seat.display().to_string());
    let report = world.launch(&request);
    let probe = world.probe("KEN-2173", 1);
    assert!(
        probe.contains("folder=projects/other/memory refused"),
        "{probe}"
    );
    assert!(
        probe.contains(&format!("folder=projects/{slug}/memory written")),
        "{probe}"
    );
    let memory = shared.join(&slug).join("memory");
    assert!(!memory.join("probe").exists());
    let id = report["lane"]["session_id"].as_str().unwrap();
    assert!(shared.join(&slug).join(format!("{id}.jsonl")).is_file());
    assert!(
        std::fs::symlink_metadata(seat.join("projects"))
            .unwrap()
            .file_type()
            .is_symlink()
    );

    let linked_worktree = world.linked_worktree("ken-2173");
    let linked_slug = agent_runtime::session::claude_owned_key(&linked_worktree);
    let linked_seat = outside.join("linked-memory-seat");
    plant_credential(&linked_seat);
    let git_slug = agent_runtime::session::claude_slug(world.runner.state_dir());
    let git_root_project = linked_seat.join("projects").join(&git_slug);
    std::fs::create_dir_all(&git_root_project).unwrap();
    let linked_memory = outside.join("linked-memory");
    std::fs::create_dir(&linked_memory).unwrap();
    std::fs::write(linked_memory.join("standing"), "host memory").unwrap();
    let link = git_root_project.join("memory");
    std::os::unix::fs::symlink(&linked_memory, &link).unwrap();

    let setup = linked_worktree.join(".agents/skills/orch/scripts/setup");
    std::fs::create_dir_all(setup.parent().unwrap()).unwrap();
    write_executable(&setup, "#!/bin/sh\nexit 0\n");
    // Long, standing paths used to exhaust the wrapper's per-argument limit.
    for i in 0..256 {
        std::fs::create_dir(
            linked_seat
                .join("projects")
                .join(format!("{i}-{}", "p".repeat(180))),
        )
        .unwrap();
    }

    let path = format!("projects/{git_slug}/memory");
    let probe = format!(
        "{}\nmv '{}' '{}.moved' 2>/dev/null || echo memory-entry=held",
        folder_writes(&linked_seat, &[&path]),
        link.display(),
        link.display(),
    );
    world.probe_env("PROBE_RUN", &probe);
    let mut request = launch_request("KEN-2198", &linked_worktree);
    request["account"] = json!(linked_seat);
    let report = world.launch(&request);
    let probe = world.probe_in(&linked_worktree, "KEN-2198", 1);
    assert!(probe.contains(&format!("folder={path} written")), "{probe}");
    assert!(probe.contains("memory-entry=held"), "{probe}");
    assert!(!linked_memory.join("probe").exists());
    assert_eq!(std::fs::read_link(&link).unwrap(), linked_memory);
    assert_eq!(
        std::fs::read_to_string(linked_memory.join("standing")).unwrap(),
        "host memory"
    );
    let id = report["lane"]["session_id"].as_str().unwrap();
    assert!(
        linked_seat
            .join("projects")
            .join(linked_slug)
            .join(format!("{id}.jsonl"))
            .is_file()
    );

    // The same link would be removable when its directory is the
    // writable transcript project. Refuse that launch before a worker.
    let owned_project = linked_seat.join("projects").join(&slug);
    std::fs::create_dir(&owned_project).unwrap();
    let owned_link = owned_project.join("memory");
    std::os::unix::fs::symlink(&linked_memory, &owned_link).unwrap();
    let panes = world.server.panes().len();
    let mut request = launch_request("KEN-2199", world.runner.state_dir());
    request["account"] = json!(linked_seat);
    let report = effect_report(&world.runner.op_fleet(&request));
    let observation = &report["intent"]["observation"];
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(observation["cause"], "grant-memory-link", "{report}");
    assert_eq!(observation["project"], json!(owned_project), "{report}");
    assert_eq!(observation["path"], json!(owned_link), "{report}");
    assert_eq!(observation["target"], json!(linked_memory), "{report}");
    assert_eq!(std::fs::read_link(link).unwrap(), linked_memory);
    assert_eq!(std::fs::read_link(owned_link).unwrap(), linked_memory);
    assert_eq!(world.server.panes().len(), panes);

    let gone = outside.join("seat-gone");
    plant_credential(&gone);
    std::os::unix::fs::symlink(outside.join("shared/absent"), gone.join("projects")).unwrap();
    let mut request = launch_request("KEN-2200", world.runner.state_dir());
    request["account"] = json!(gone.display().to_string());
    let report = effect_report(&world.runner.op_fleet(&request));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    let observation = &report["intent"]["observation"];
    assert_eq!(observation["cause"], "grant-link-unreadable", "{report}");
    assert_eq!(
        observation["path"],
        gone.join("projects").display().to_string(),
        "{report}"
    );
    assert!(std::fs::symlink_metadata(outside.join("shared/absent")).is_err());
}

/// A Codex seat whose state store and session folder are links into a
/// folder no grant names, as every operator Codex seat's are, cannot hold a
/// confined lane: Codex writes through the links into the read-only tree.
/// The lane on it launches unconfined under the cause `linked-seat`, which
/// its record names even after reconciliation, and writes through the links.
/// A seat whose one link is its settings file, read-only by design, keeps its
/// lane confined.
#[test]
#[cfg(target_os = "linux")]
fn a_codex_lane_on_a_seat_linked_outside_its_grants_runs_unconfined_by_name() {
    use std::os::unix::fs::symlink;
    let mut world = Confined::new();
    let home = world.dir.path().join("planted-home");
    world.plant_private_inputs(&home);
    world.runner.verify = Some(1);
    let (_outside, outside) = outside_tmp();
    let codex = world.runner.state_dir().join("probe-codex").join("codex");
    std::fs::create_dir_all(codex.parent().unwrap()).unwrap();
    write_executable(&codex, probe_script(&fixtures().join("stub-record/codex")));
    world.runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!("codex={}", codex.display()),
    ));
    let shared = outside.join("shared");
    std::fs::create_dir_all(shared.join("sessions")).unwrap();
    for name in ["state_5.sqlite", "config.toml"] {
        std::fs::write(shared.join(name), "").unwrap();
    }
    let linked = outside.join("codex-linked");
    let plain = outside.join("codex-plain");
    for seat in [&linked, &plain] {
        std::fs::create_dir_all(seat).unwrap();
        std::fs::write(seat.join("auth.json"), "{}").unwrap();
        symlink(shared.join("config.toml"), seat.join("config.toml")).unwrap();
    }
    for name in ["state_5.sqlite", "sessions"] {
        symlink(shared.join(name), linked.join(name)).unwrap();
    }
    let claude = outside.join("claude-review");
    plant_credential(&claude);
    let project = claude
        .join("projects")
        .join(agent_runtime::session::claude_owned_key(
            world.runner.state_dir(),
        ));
    std::fs::create_dir_all(&project).unwrap();
    symlink(&shared, project.join("memory")).unwrap();
    let configured = claude.display().to_string();
    for (item, seat, confinement) in [
        (
            "KEN-2201",
            &linked,
            json!({"state": "unconfined", "cause": "linked-seat"}),
        ),
        ("KEN-2202", &plain, json!({"state": "confined"})),
    ] {
        world.file_env(&seat.join("state_5.sqlite").display().to_string());
        world.probe_env("PROBE_RUN", &folder_writes(seat, &["sessions"]));
        let mut request = launch_request(item, world.runner.state_dir());
        request["harness"] = json!("codex");
        request["account"] = json!(seat.display().to_string());
        let extra = [("AGENT_RUNTIME_ACCOUNT_DIRS", configured.as_str())];
        let env = if seat == &linked {
            extra.as_slice()
        } else {
            &[]
        };
        let report = effect_report(&world.runner.op_fleet_env(&request, env));
        assert_ne!(report["intent"]["outcome"], "failed", "{item}: {report}");
        assert_eq!(
            report["intent"]["observation"]["confinement"], confinement,
            "{item}: {report}"
        );
        if seat == &linked {
            assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
            let replay = world.runner.reconcile_one();
            assert_eq!(replay["intent"]["id"], report["intent"]["id"], "{replay}");
            assert_eq!(
                world.runner.fleet()["intents"][0]["observation"]["confinement"],
                confinement,
                "{replay}"
            );
        }
        let probe = world.probe(item, 1);
        if seat == &plain {
            assert_private_inputs(&probe);
        }
        assert!(
            probe.contains("file=state_5.sqlite written"),
            "{item}: {probe}"
        );
        assert!(probe.contains("folder=sessions written"), "{item}: {probe}");
    }
    assert!(shared.join("sessions/probe").is_file());
    // A read-only lane holds no path only while its grants hold it.
    let mut request = launch_request("KEN-2203", world.runner.state_dir());
    request["harness"] = json!("codex");
    request["account"] = json!(linked.display().to_string());
    request["read_only"] = json!(true);
    let report = effect_report(&world.runner.op_fleet(&request));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    let observation = &report["intent"]["observation"];
    assert_eq!(
        (&observation["cause"], &observation["detail"]),
        (&json!("read-only-unconfined"), &json!("linked-seat")),
        "{report}"
    );
}

/// The pane hands the lane a temporary-folder variable naming a host folder,
/// as a user service manager publishes `CLAUDE_CODE_TMPDIR`: inside the
/// wrapper it names the wrapper's own `/tmp`, which the lane writes, and the
/// host folder takes nothing.
#[test]
#[cfg(target_os = "linux")]
fn a_lane_whose_pane_names_a_host_temporary_folder_writes_the_wrapper_s_own() {
    let world = Confined::new();
    let (_outside, outside) = outside_tmp();
    let host = outside.join("claude-tmp");
    std::fs::create_dir_all(&host).unwrap();
    world.probe_env("CLAUDE_CODE_TMPDIR", &host.display().to_string());
    world.probe_env(
        "PROBE_RUN",
        "echo \"claude_tmp=$CLAUDE_CODE_TMPDIR\"; mkdir -p \"$CLAUDE_CODE_TMPDIR/claude-1\" 2>/dev/null && echo claude_tmp=written || echo claude_tmp=refused",
    );
    world.launch(&launch_request("KEN-2181", world.runner.state_dir()));
    let probe = world.probe("KEN-2181", 1);
    assert!(probe.contains("claude_tmp=/tmp\n"), "{probe}");
    assert!(probe.contains("claude_tmp=written"), "{probe}");
    assert_eq!(std::fs::read_dir(&host).unwrap().count(), 0);
}

/// A confined lane's `gh` reads the one-repository token Fleet keeps for
/// its checkout's repository, with its token directory read-only and the
/// operator's session bus and other repository tokens hidden. The launch
/// removes the old login copy from the lane's mail folder. The repository
/// is the one the record names, else the one `gh` names for the fleet's
/// checkout, a rename of the one its origin names, and a lane's checkout
/// sharing that origin launches with its token. A lane whose own worktree
/// configuration names another enrolled repository, as its origin or as
/// the upstream `gh` prefers, gets that repository's token no more than its
/// own: the steered origin refuses, naming both, and the upstream launches
/// with the fleet's repository's token.
#[test]
#[cfg(target_os = "linux")]
fn a_lane_s_gh_reads_its_repository_s_fleet_token_and_its_mail_holds_no_login() {
    const RENAMED: &str = "o/renamed";
    let world = Confined::new();
    let tools = world.runner.tools.clone().unwrap();
    write_executable(
        &tools.join("gh"),
        // `gh repo view` prefers an upstream remote, so its answer depends
        // on the checkout it runs in.
        confined_gh(&format!(
            "if [ \"$1 $2\" = 'repo view' ]; then\n  if u=$(git remote get-url upstream 2>/dev/null); then u=${{u#https://github.com/}}; echo \"${{u%.git}}\"; exit 0; fi\n  echo {RENAMED}; exit 0\nfi\n"
        )),
    );
    let runtime = world.dir.path().join("rt");
    let token = plant_fleet_token(&runtime, RENAMED);
    plant_fleet_token(&runtime, FLEET_REPO);
    let lane = world.linked_worktree("ken-2204");
    let mail = lane.join("tmp/lane-mail/KEN-2204");
    std::fs::create_dir_all(&mail).unwrap();
    std::fs::write(mail.join("gh-token"), "bus-login-token\n").unwrap();
    world.probe_env(
        "PROBE_RUN",
        &format!(
            "[ \"${{ORCH_LANE_GH_TOKEN_FILE:-}}\" = \"$XDG_RUNTIME_DIR/fleet-worker/{RENAMED}/token\" ] && \
             [ -r \"$ORCH_LANE_GH_TOKEN_FILE\" ] && echo token=visible; \
             [ ! -e \"$XDG_RUNTIME_DIR/fleet-worker/{FLEET_REPO}/token\" ] && echo sibling=hidden; \
             touch \"$XDG_RUNTIME_DIR/fleet-worker/{RENAMED}/probe\" 2>/dev/null || echo token=read-only",
        ),
    );
    let report = world.launch(&launch_request("KEN-2204", &lane));
    assert_eq!(
        report["intent"]["observation"]["gh_token"], "handed",
        "{report}"
    );
    let probe = world.probe_in(&lane, "KEN-2204", 1);
    assert!(probe.contains("bus=hidden"), "{probe}");
    let token_text = std::fs::read_to_string(token).unwrap();
    assert!(!report.to_string().contains(token_text.trim_end()));
    for marker in ["token=visible", "sibling=hidden", "token=read-only"] {
        assert!(probe.lines().any(|line| line == marker), "{probe}");
    }
    assert!(probe.contains("gh=fleet-o-renamed\n"), "{probe}");
    assert!(!mail.join("gh-token").exists(), "the earlier copy is gone");
    for entry in std::fs::read_dir(&mail).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read(&path).unwrap_or_default();
        assert!(
            !String::from_utf8_lossy(&text).contains("bus-login-token"),
            "{} holds the operator's login",
            path.display()
        );
    }

    // The host keeps the other repository's token too, so a launch that
    // took the checkout's word would confirm rather than refuse.
    let state = world.runner.state_dir();
    git(state, &["config", "extensions.worktreeConfig", "true"]);
    let wt = world.linked_worktree("ken-steered");
    git(
        &wt,
        &[
            "config",
            "--worktree",
            &format!("url.https://github.com/{FLEET_REPO}.git.insteadOf"),
            &format!("https://github.com/{FIXTURE_REPO}.git"),
        ],
    );
    let panes = world.server.panes().len();
    let report = effect_report(&world.runner.op_fleet(&launch_request("KEN-2184", &wt)));
    let observation = &report["intent"]["observation"];
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(observation["cause"], "repo-unresolved", "{report}");
    assert_eq!(observation["detail"], "checkout-names-another", "{report}");
    assert_eq!(observation["repo"], RENAMED, "{report}");
    assert_eq!(observation["checkout_repo"], FLEET_REPO, "{report}");
    assert_eq!(world.server.panes().len(), panes, "no window opened");

    // An upstream remote in the lane's own worktree configuration, origin
    // untouched: `gh` there names the fleet's repository, whose token stands.
    let wt = world.linked_worktree("ken-upstream");
    git(
        &wt,
        &[
            "config",
            "--worktree",
            "remote.upstream.url",
            &format!("https://github.com/{FLEET_REPO}.git"),
        ],
    );
    world.launch(&launch_request("KEN-2136", &wt));
    let probe = world.probe_in(&wt, "KEN-2136", 1);
    assert!(probe.contains("gh=fleet-o-renamed\n"), "{probe}");

    // A recorded repository picks the token whatever the checkout's origin
    // names: a clone of the renamed repository keeps its old name.
    let wt = world.linked_worktree("ken-recorded");
    let mut request = launch_request("KEN-2137", &wt);
    request["repo"] = json!(RENAMED);
    world.launch(&request);
    let probe = world.probe_in(&wt, "KEN-2137", 1);
    assert!(probe.contains("gh=fleet-o-renamed\n"), "{probe}");
}

/// A confined launch on a host that keeps no token for the lane's
/// repository refuses with the cause before any window opens, and hands
/// the lane nothing in its place: no repository the record or the fleet's
/// checkout names, the token's file absent, standing empty, or no runtime
/// folder named to find it in. A copy of the operator's login an earlier
/// launch left in the lane's mail folder is gone after the refusal.
#[test]
#[cfg(target_os = "linux")]
fn a_confined_launch_with_no_repository_token_refuses_by_cause_and_opens_no_window() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let runtime = tempfile::tempdir().unwrap();
    let token = plant_fleet_token(runtime.path(), FIXTURE_REPO);
    runner.env.push((
        "XDG_RUNTIME_DIR".to_owned(),
        runtime.path().display().to_string(),
    ));
    for (item, key, cause, repo) in [
        ("KEN-2143", "repo-unresolved", "unresolved", Value::Null),
        (
            "KEN-2148",
            "lane-gh-token-missing",
            "absent",
            json!(FIXTURE_REPO),
        ),
        (
            "KEN-2142",
            "lane-gh-token-missing",
            "empty",
            json!(FIXTURE_REPO),
        ),
        (
            "KEN-2138",
            "lane-gh-token-missing",
            "no-runtime-dir",
            json!(FIXTURE_REPO),
        ),
    ] {
        let mail = runner.state_dir().join("tmp/lane-mail").join(item);
        std::fs::create_dir_all(&mail).unwrap();
        std::fs::write(mail.join("gh-token"), "bus-login-token\n").unwrap();
        let request = launch_request(item, runner.state_dir());
        match cause {
            "unresolved" => {
                git(runner.state_dir(), &["remote", "remove", "origin"]);
            }
            "absent" => std::fs::remove_file(&token).unwrap(),
            "empty" => std::fs::write(&token, "").unwrap(),
            _ => runner
                .env
                .push(("XDG_RUNTIME_DIR".to_owned(), String::new())),
        }
        let report = effect_report(&runner.op_fleet(&request));
        let observation = &report["intent"]["observation"];
        assert_eq!(report["intent"]["outcome"], "failed", "{cause}: {report}");
        assert_eq!(observation["cause"], key, "{cause}: {report}");
        assert_eq!(observation["detail"], cause, "{report}");
        assert_eq!(observation["repo"], repo, "{cause}: {report}");
        assert_eq!(server.panes().len(), 1, "{cause}: no window opened");
        assert!(!mail.join("gh-token").exists(), "{cause}: no token copy");
    }
}

/// A repository's own tool folder the overseer's `ORCH_LANE_WRITABLE`
/// names is written by the lane, its sibling refused; the launch record
/// names what was granted.
#[test]
#[cfg(target_os = "linux")]
fn a_lane_writes_the_folder_its_overseer_s_setting_names_and_is_refused_its_sibling() {
    let mut world = Confined::new();
    let tools = world.dir.path().join("repo-tools");
    let [named, sibling] = ["go-mod", "gradle"].map(|name| tools.join(name));
    for dir in [&named, &sibling] {
        std::fs::create_dir_all(dir).unwrap();
    }
    world
        .runner
        .env
        .push(("ORCH_LANE_WRITABLE".to_owned(), named.display().to_string()));
    world.seat_env(&format!("{} {}", named.display(), sibling.display()));
    let report = world.launch(&launch_request("KEN-2139", world.runner.state_dir()));
    let probe = world.probe("KEN-2139", 1);
    assert!(probe.contains("seat=go-mod written"), "{probe}");
    assert!(probe.contains("seat=gradle refused"), "{probe}");
    assert_eq!(
        report["intent"]["observation"]["lane_writable"],
        json!([std::fs::canonicalize(&named).unwrap()]),
        "{report}"
    );
}

/// The home itself named in `ORCH_LANE_WRITABLE` would unconfine the lane:
/// the launch refuses it by name before any window.
#[test]
#[cfg(target_os = "linux")]
fn the_home_named_in_the_lane_writable_setting_refuses_the_launch() {
    let mut world = Confined::new();
    let home = world.dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    world.runner.env.extend([
        ("HOME".to_owned(), home.display().to_string()),
        ("ORCH_LANE_WRITABLE".to_owned(), home.display().to_string()),
    ]);
    let report = effect_report(
        &world
            .runner
            .op_fleet(&launch_request("KEN-2134", world.runner.state_dir())),
    );
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["cause"], "lane-writable-home",
        "{report}"
    );
    assert_eq!(world.server.panes().len(), 1, "no window opened");
}

/// A lane's tools build and cache in caches of its own in its tree, each
/// named by the variable its tool reads, while the operator's stay
/// read-only: Cargo's extracted sources, build scripts and git checkouts an
/// unconfined build compiles, and the cache folder's package managers and
/// runtimes, kendex's among them, which unconfined programs run.
#[test]
#[cfg(target_os = "linux")]
fn a_lane_builds_in_caches_of_its_own_and_is_refused_the_operator_s_build_inputs() {
    let mut world = Confined::new();
    let cargo = world.dir.path().join("cargo");
    let cache = world.dir.path().join("cache");
    let operators = [
        cargo.join("registry/src/index.crates.io-0/dep-1.0.0/build.rs"),
        cargo.join("registry/src/index.crates.io-0/dep-1.0.0/src/lib.rs"),
        cargo.join("registry/cache/index.crates.io-0/dep-1.0.0.crate"),
        cargo.join("git/checkouts/dep-0/abc1234/src/main.rs"),
        cargo.join("config.toml"),
        cache.join("node/corepack/pnpm/9.0.0/dist/pnpm.cjs"),
        cache.join("kendex/agent-runtime/bin/agent-runtime-k"),
    ];
    for file in &operators {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "operator\n").unwrap();
    }
    world.runner.env.extend([
        ("CARGO_HOME".to_owned(), cargo.display().to_string()),
        ("XDG_CACHE_HOME".to_owned(), cache.display().to_string()),
    ]);
    world.file_env(
        &operators
            .iter()
            .map(|f| f.display().to_string())
            .collect::<Vec<_>>()
            .join(" "),
    );
    let tmp = std::fs::canonicalize(world.runner.state_dir())
        .unwrap()
        .join("tmp");
    // (variable, the lane's own folder it names)
    let own = [
        ("CARGO_HOME", tmp.join("cargo-home")),
        ("npm_config_cache", tmp.join("npm-cache")),
        ("XDG_CACHE_HOME", tmp.join("cache-home")),
    ];
    world.probe_env(
        "PROBE_RUN",
        &own.iter()
            .map(|(var, _)| {
                format!("echo \"{var}=${var}\"; touch \"${var}/probe\" 2>/dev/null && echo \"own={var} written\" || echo \"own={var} refused\"")
            })
            .collect::<Vec<_>>()
            .join("\n"),
    );
    world.launch(&launch_request("KEN-2144", world.runner.state_dir()));
    let probe = world.probe("KEN-2144", 1);
    for file in &operators {
        let name = file.file_name().unwrap().to_string_lossy();
        assert!(
            probe.contains(&format!("file={name} refused")),
            "{name}: {probe}"
        );
    }
    for (var, dir) in &own {
        assert!(
            probe.contains(&format!("{var}={}\n", dir.display())),
            "{var}: {probe}"
        );
        assert!(
            probe.contains(&format!("own={var} written")),
            "{var}: {probe}"
        );
        assert!(dir.join("probe").is_file(), "{var}");
    }
}

/// A confined lane runs its runtimes from a cache of its own in its tree:
/// its line names the folder, which links the shared cache's binaries, and
/// the lane writes it. kendex's folder under the cache folder, whose sources
/// an unconfined kendex installs from, and the shared runtime cache, whose
/// binaries unconfined programs run, stay read-only whatever writable grant
/// meets them: one holding both, one inside either, and one holding both
/// through a cache folder that is a link while kendex's folder is not made.
#[test]
#[cfg(target_os = "linux")]
fn a_lane_runs_its_runtimes_from_its_own_cache_and_cannot_write_kendex_s_or_the_shared_one_whatever_grant_meets_them()
 {
    /// One way a writable grant meets kendex's folder and the shared cache.
    struct Row {
        case: &'static str,
        /// The cache folder is a link to the folder it names.
        linked: bool,
        /// The `ORCH_LANE_WRITABLE` entry under the cache folder, "" the
        /// folder itself.
        granted: &'static str,
        /// The `AGENT_RUNTIME_CACHE` under the cache folder, none for
        /// kendex's default.
        named: Option<&'static str>,
        kendex_stands: bool,
        sibling_written: bool,
    }
    let rows = [
        Row {
            case: "cache folder",
            linked: false,
            granted: "",
            named: Some("runtimes"),
            kendex_stands: true,
            sibling_written: true,
        },
        Row {
            case: "kendex's sources",
            linked: false,
            granted: "kendex/sources",
            named: None,
            kendex_stands: true,
            sibling_written: false,
        },
        Row {
            case: "shared cache's bin",
            linked: false,
            granted: "runtimes/bin",
            named: Some("runtimes"),
            kendex_stands: true,
            sibling_written: false,
        },
        Row {
            case: "linked cache folder",
            linked: true,
            granted: "",
            named: Some("runtimes"),
            kendex_stands: false,
            sibling_written: true,
        },
    ];
    for Row {
        case,
        linked,
        granted,
        named,
        kendex_stands,
        sibling_written,
    } in rows
    {
        let mut world = Confined::new();
        let cache = world.dir.path().join("cache");
        if linked {
            let target = world.dir.path().join("cache-target");
            std::fs::create_dir_all(&target).unwrap();
            std::os::unix::fs::symlink(&target, &cache).unwrap();
        }
        let shared = cache.join(named.unwrap_or("kendex/agent-runtime"));
        let source = cache.join("kendex/sources/catalog/skills/dev/SKILL.md");
        std::fs::create_dir_all(shared.join("bin")).unwrap();
        std::fs::create_dir_all(cache.join("go-build")).unwrap();
        if kendex_stands {
            std::fs::create_dir_all(source.parent().unwrap()).unwrap();
            std::fs::write(&source, "operator\n").unwrap();
            for store in ["pi-sign-in", "linear-oauth"] {
                let planted = cache.join("kendex").join(store);
                std::fs::create_dir_all(&planted).unwrap();
                std::fs::write(planted.join("fixture"), "controller-only control").unwrap();
            }
        }
        assert_eq!(cache.join("kendex").exists(), kendex_stands, "{case}");
        write_executable(&shared.join("bin/agent-runtime-k"), "#!/bin/sh\n");
        let grant = if granted.is_empty() {
            cache.clone()
        } else {
            cache.join(granted)
        };
        world.runner.env.extend([
            ("XDG_CACHE_HOME".to_owned(), cache.display().to_string()),
            ("ORCH_LANE_WRITABLE".to_owned(), grant.display().to_string()),
        ]);
        if named.is_some() {
            world.runner.env.push((
                "AGENT_RUNTIME_CACHE".to_owned(),
                shared.display().to_string(),
            ));
        }
        let own = std::fs::canonicalize(world.runner.state_dir())
            .unwrap()
            .join("tmp/runtime-cache");
        // (target, a file the probe makes its folder for and appends to,
        // written)
        let targets = [
            ("own", own.join("probe"), true),
            ("sibling", cache.join("go-build/probe"), sibling_written),
            ("kendex", source.clone(), false),
            ("shared", shared.join("bin/agent-runtime-k"), false),
        ];
        let mut probe_script = targets
                .iter()
                .map(|(name, file, _)| {
                    format!(
                        "( mkdir -p \"{dir}\" && : >> \"{file}\" ) 2>/dev/null && echo \"target={name} written\" || echo \"target={name} refused\"",
                        dir = file.parent().unwrap().display(),
                        file = file.display()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
        probe_script.push_str(&format!("\n[ ! -e '{cache}/kendex/pi-sign-in/fixture' ] && [ ! -e '{cache}/kendex/linear-oauth/fixture' ] && echo host-sign-ins=hidden", cache = cache.display()));
        if kendex_stands && matches!(granted, "" | "kendex/sources") {
            probe_script.push_str(&format!(
                "\n[ \"$(cat '{}')\" = operator ] && echo catalog=readable",
                source.display()
            ));
        }
        world.probe_env("PROBE_RUN", &probe_script);
        world.launch(&launch_request("KEN-2205", world.runner.state_dir()));
        let probe = world.probe("KEN-2205", 1);
        assert!(probe.contains("host-sign-ins=hidden"), "{case}: {probe}");
        if kendex_stands && matches!(granted, "" | "kendex/sources") {
            assert!(probe.contains("catalog=readable"), "{case}: {probe}");
        }
        assert!(
            probe.contains(&format!("cache={}\n", own.display())),
            "{case}: {probe}"
        );
        for (name, _, written) in &targets {
            let want = if *written { "written" } else { "refused" };
            assert!(
                probe.contains(&format!("target={name} {want}\n")),
                "{case}: {name} {want}: {probe}"
            );
        }
        assert_eq!(
            std::fs::canonicalize(own.join("bin/agent-runtime-k")).unwrap(),
            std::fs::canonicalize(shared.join("bin/agent-runtime-k")).unwrap(),
            "{case}: the own cache links the shared binary"
        );
    }
}

/// A lane in a linked worktree writes its own item's folder of the
/// overseer's state directory and nothing else of it: the directory itself,
/// so the fleet record, and another item's folder are refused, and so is
/// another lane's marker under the common git folder it otherwise writes.
#[test]
#[cfg(target_os = "linux")]
fn a_lane_writes_its_item_s_folder_and_is_refused_the_state_directory_another_item_s_and_a_marker()
{
    let world = Confined::new();
    let state = world.runner.state_dir().to_path_buf();
    let wt = world.linked_worktree("ken-2206");
    let other = support::item_record(&state, "KEN-2141");
    std::fs::write(&other, "{}\n").unwrap();
    let marker = state.join(".git/lane-mail/ken-2141");
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    std::fs::write(&marker, "/elsewhere\n").unwrap();
    let own = orch_runtime::state::item_dir(&state, "KEN-2206");
    world.seat_env(&format!(
        "{} {} {}",
        own.display(),
        other.parent().unwrap().display(),
        state.display()
    ));
    world.file_env(&format!(
        "{} {}",
        state.join("workflow-state-oversee.json").display(),
        marker.display()
    ));
    world.launch(&launch_request("KEN-2206", &wt));
    let probe = world.probe_in(&wt, "KEN-2206", 1);
    let named = state.file_name().unwrap().to_string_lossy().into_owned();
    for line in [
        "seat=KEN-2206 written".to_owned(),
        "seat=KEN-2141 refused".to_owned(),
        format!("seat={named} refused"),
        "file=workflow-state-oversee.json refused".to_owned(),
        "file=ken-2141 refused".to_owned(),
    ] {
        assert!(probe.contains(&line), "{line}: {probe}");
    }
}

/// A `read_only` lane's confinement binds its checkout read-only bar its
/// `tmp`: in a linked worktree it is refused a tracked file and the common
/// git folder and writes its `tmp`, where a writing lane beside it writes
/// all three.
#[test]
#[cfg(target_os = "linux")]
fn a_read_only_lane_writes_its_checkout_s_tmp_and_nothing_else_of_its_checkout() {
    let world = Confined::new();
    let common = world.runner.state_dir().join(".git");
    for (item, read_only, checkout) in [
        ("KEN-2139", false, "written"),
        ("KEN-2141", true, "refused"),
    ] {
        let wt = world.linked_worktree(&item.to_ascii_lowercase());
        let out = wt.join("tmp");
        world.probe_env("PROBE_OUT", &out.display().to_string());
        let admin = git(&wt, &["rev-parse", "--absolute-git-dir"]);
        world.file_env(&format!(
            "{} {} {} {}",
            wt.join("tracked.txt").display(),
            common.join(format!("planted-{item}")).display(),
            Path::new(&admin).join("admin-probe").display(),
            out.join("scratch.txt").display()
        ));
        let mut request = launch_request(item, &wt);
        request["read_only"] = json!(read_only);
        world.launch(&request);
        let probe = world.probe_in(&out, item, 1);
        for line in [
            format!("file=tracked.txt {checkout}"),
            format!("file=planted-{item} {checkout}"),
            format!("file=admin-probe {checkout}"),
            "file=scratch.txt written".to_owned(),
        ] {
            assert!(probe.contains(&line), "{item}: {line}: {probe}");
        }
    }
}

/// A confined lane's job writes its end notice's scratch in the lane's own
/// worktree, which its grants hold: the job's end reaches its send, and the
/// state directory takes no new file.
#[test]
#[cfg(target_os = "linux")]
fn a_confined_lane_s_job_end_writes_its_notice_in_its_worktree_and_nothing_in_the_state_directory()
{
    let world = Confined::new();
    let state = world.runner.state_dir().to_path_buf();
    let wt = world.linked_worktree("ken-2205");
    world.probe_env(
        "PROBE_RUN",
        &format!(
            "'{}' launch-job --name probe-job --run \"$PWD/tmp/probe-job\" --owner KEN-2205 -- true",
            support::binary().display()
        ),
    );
    world.launch(&launch_request("KEN-2205", &wt));
    world.probe_in(&wt, "KEN-2205", 1);
    let log = wt.join("tmp/probe-job.log");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mark = loop {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        if let Some(mark) = text.lines().find_map(|l| l.strip_prefix("job-end-notice=")) {
            break mark.to_owned();
        }
        assert!(Instant::now() < deadline, "the job's end: {text}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(!mark.starts_with("unsent:notice-"), "{mark}");
    assert!(wt.join("tmp/validate").is_dir(), "{mark}");
    assert!(!state.join("validate").exists(), "{mark}");
}

/// A worktree whose `tmp`, `lane-mail` or mailbox links outside it shares
/// the link's target with whatever else stands there: a confined launch is
/// refused by name before any window, naming the link (and, for `tmp`,
/// where it leads), and the token-copy removal never reaches through the
/// link, so a `gh-token` at the destination survives.
#[test]
#[cfg(target_os = "linux")]
fn a_confined_launch_refuses_a_tmp_or_mailbox_that_links_outside_it_and_removes_nothing_there() {
    let world = Confined::new();
    for (item, linked, key) in [
        ("KEN-2185", "tmp", "grant-tmp-linked"),
        ("KEN-2145", "tmp/lane-mail", "marker-unsafe"),
        ("KEN-2207", "tmp/lane-mail/KEN-2207", "marker-unsafe"),
    ] {
        let wt = world.linked_worktree(&item.to_ascii_lowercase());
        let shared = world.dir.path().join(format!("shared-{item}"));
        // The destination as the mailbox path reads it through the link.
        let below = Path::new("tmp/lane-mail")
            .join(item)
            .strip_prefix(linked)
            .unwrap()
            .to_path_buf();
        std::fs::create_dir_all(shared.join(&below)).unwrap();
        let sentinel = shared.join(&below).join("gh-token");
        std::fs::write(&sentinel, "another-holder\n").unwrap();
        let link = wt.join(linked);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&shared, &link).unwrap();
        let report = effect_report(&world.runner.op_fleet(&launch_request(item, &wt)));
        let observation = &report["intent"]["observation"];
        assert_eq!(report["intent"]["outcome"], "failed", "{item}: {report}");
        assert_eq!(observation["cause"], key, "{item}: {report}");
        assert_eq!(
            observation["path"],
            std::fs::canonicalize(&wt)
                .unwrap()
                .join(linked)
                .display()
                .to_string(),
            "{item}: {report}"
        );
        if key == "grant-tmp-linked" {
            assert_eq!(
                observation["target"],
                std::fs::canonicalize(&shared)
                    .unwrap()
                    .display()
                    .to_string(),
                "{report}"
            );
        }
        assert_eq!(world.server.panes().len(), 1, "{item}: no window opened");
        assert_eq!(
            std::fs::read_to_string(&sentinel).unwrap(),
            "another-holder\n",
            "{item}: the destination's file survives"
        );
    }
}

/// The worktree's own tmp target holds the backing until its lane closes.
#[test]
#[cfg(target_os = "linux")]
fn a_lane_close_removes_its_view_through_an_in_tree_tmp_link() {
    let world = Confined::new();
    let root = world.runner.state_dir();
    git(root, &["branch", "-M", "main"]);
    let physical = world.linked_worktree("ken-112");
    let origin = world.dir.path().join("origin.git");
    git(root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    git(root, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(root, &["push", "-u", "origin", "main"]);
    let alias = world.dir.path().join("tree-alias");
    std::os::unix::fs::symlink(world.dir.path(), &alias).unwrap();
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../worktree/scripts/worktree");
    let config = |scratch: &str| {
        std::fs::write(
            root.join(".env.local"),
            format!(
                "WORKTREE_BASE_DIR=\"{}\"\nWORKTREE_MKDIRS=\"{scratch}\"\nWORKTREE_RELATIVE_SYMLINKS=\"tmp={scratch}\"\nWORKTREE_SYMLINKS=\".env.local\"\n",
                alias.display()
            ),
        ).unwrap();
    };
    config("scratch-a");
    let out = program("bash")
        .current_dir(root)
        .env("WORKTREE_DEFAULT_BRANCH", "main")
        .env("ORCH_RUNTIME_BINARY", env!("CARGO_BIN_EXE_orch-runtime"))
        .arg(&script)
        .args(["create", "KEN-112", "--reuse"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "reuse: {text} {}", stderr(&out));
    let wt = PathBuf::from(text.lines().last().unwrap());
    assert_eq!(wt, alias.join("ken-112"), "{text}");
    let fix_links = || {
        let out = program("bash")
            .current_dir(root)
            .arg(&script)
            .arg("fix-links")
            .arg(&wt)
            .output()
            .unwrap();
        assert!(out.status.success(), "fix-links: {}", stderr(&out));
    };
    fix_links();
    assert_eq!(
        std::fs::read_link(wt.join("tmp")).unwrap(),
        Path::new("scratch-a")
    );
    let launch = world.launch(&launch_request("KEN-2208", &wt));
    let views = physical.join("scratch-a/lane-mail/KEN-2208/seat-views");
    assert_eq!(launch["intent"]["seat_view"], json!(views), "{launch}");
    assert!(views.is_dir());

    config("scratch-b");
    fix_links();
    assert_eq!(
        std::fs::read_link(wt.join("tmp")).unwrap(),
        Path::new("scratch-b")
    );
    let closed = effect_report(&world.runner.op_fleet(&terminal_close("KEN-2208")));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert!(!views.exists());
    assert_eq!(
        std::fs::read_link(wt.join("tmp")).unwrap(),
        Path::new("scratch-b")
    );
}

#[test]
fn a_local_pi_lane_refuses_a_model_from_its_user_policy() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let root = dir.path().join("pi-root");
    pi_root_ready(&root);
    let file = root.join("settings.json");
    let mut settings: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let selector = "vercel-ai-gateway/openai/gpt-6.2-sol";
    settings["kendex"]["extensionManager"]["config"]["@vanillagreen/pi-agents-tmux"]["subagentRefusedModelSelectors"] =
        json!(selector);
    std::fs::write(&file, settings.to_string()).unwrap();
    let pi = runner.state_dir().join("pi");
    write_executable(&pi, "#!/bin/sh\nexit 0\n");
    runner.env.extend([
        (
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!("pi={}", pi.display()),
        ),
        ("PI_CODING_AGENT_DIR".to_owned(), root.display().to_string()),
    ]);
    let mut request = launch_request("KEN-6503", runner.state_dir());
    request["harness"] = json!("pi");
    request["model"] = json!(format!("{selector}:high"));
    request["account"] = Value::Null;
    let report = effect_report(&runner.op_fleet(&request));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    let cause = report["intent"]["observation"]["cause"].as_str().unwrap();
    assert!(cause.contains("refused=model-rejected"), "{report}");
    assert!(cause.contains(selector), "{report}");
    assert!(
        cause.contains("setting=subagentRefusedModelSelectors"),
        "{report}"
    );
}
