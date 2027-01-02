//! Live-effect process tests of the controller lifetimes, normally driven
//! through the `orch-runtime` executable against a private tmux server and
//! a stub harness: a self-succession started from the predecessor's own
//! pane and completed by the detached job, the succession rows, death
//! recovery with and without a recorded identity, the walled and off
//! refusals and the explicit stop, the first launch and the adoption. The
//! subprocess rows poll a child's own signal within `SETTLE`. The live
//! unanswered-brief row drives the same effect with an injected clock.
#![allow(
    clippy::disallowed_methods,
    reason = "the process tests hold owned children and a private tmux server and wait on real time for them"
)]

#[path = "support.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::*;

/// The bound a detached job's succession settles in, and the bound its
/// caller waits for the job's claim.
const SETTLE: Duration = Duration::from_secs(40);

/// The binary as every row runs it: the job's claim waited for as long as
/// the row waits for the intent, and the launch bound the production one. A
/// row that needs a bound to elapse sets its own.
fn suite_runner(server: &Server, stub: &str) -> Runner {
    let mut runner = Runner::new(server, stub);
    // The state folder lives inside the server's: the runner drops before
    // the server, and a stub or job the server still runs then writes into
    // a folder that goes with the server's, never a fresh one under TMPDIR.
    runner.dir =
        tempfile::tempdir_in(server.socket.parent().expect("the server's folder")).unwrap();
    runner.verify = None;
    runner.env.push((
        "AGENT_RUNTIME_JOB_CLAIM_SECS".to_owned(),
        SETTLE.as_secs().to_string(),
    ));
    runner
}

fn worker_checkouts(controller: &Path, first: &Path, others: &[PathBuf]) {
    registered_worktree(controller, first, None);
    link_private_file(controller, first);
    for checkout in others {
        git(
            controller,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                checkout.to_str().unwrap(),
            ],
        );
        github_skill_under(checkout);
        link_private_file(controller, checkout);
    }
}

/// A caller on a different tmux server can open a new lane beside the
/// adopted controller.
#[test]
fn a_fresh_local_lane_opens_on_the_recorded_controller_server() {
    let dir = tempfile::tempdir().unwrap();
    let caller = Server::start(&dir.path().join("caller"), "fleet");
    let controller = Server::start(&dir.path().join("controller"), "fleet");
    let runner = suite_runner(&caller, "stub-confirm");
    runner.init_fleet();
    let home = runner.state_dir();
    let worker = dir.path().join("worker");
    worker_checkouts(home, &worker, &[]);
    let pane = harness_held(&controller, &runner);
    let adopted = reply(&adopt(
        &runner,
        &pane,
        home,
        &["--socket", controller.socket.to_str().unwrap()],
    ));
    assert_eq!(adopted["ok"], true, "{adopted}");
    assert_eq!(
        runner.fleet()["controller"]["server_socket"],
        json!(controller.socket)
    );
    let caller_panes = caller.panes();

    let launched = effect_report(&runner.op_fleet(&launch_request("KEN-1", &worker)));
    assert_eq!(launched["intent"]["outcome"], "confirmed", "{launched}");
    let launch = &launched["lane"]["launch"];
    assert_eq!(
        launch["server"], controller.pid,
        "fresh lane must confirm on the recorded controller server: {launch}"
    );
    assert_eq!(
        launched["intent"]["phase"]["socket"],
        json!(controller.socket)
    );
    assert_eq!(caller.panes(), caller_panes);
}

#[test]
fn an_absent_controller_server_first_launch_retries_on_the_restored_server() {
    let dir = tempfile::tempdir().unwrap();
    let caller = Server::start(&dir.path().join("caller"), "fleet");
    let controller_dir = dir.path().join("controller");
    let original = Server::start(&controller_dir, "fleet");
    let runner = suite_runner(&caller, "stub-confirm");
    runner.init_fleet();
    let home = runner.state_dir();
    let worker = dir.path().join("worker");
    worker_checkouts(home, &worker, &[]);
    let pane = harness_held(&original, &runner);
    let socket = original.socket.clone();
    let adopted = reply(&adopt(
        &runner,
        &pane,
        home,
        &["--socket", socket.to_str().unwrap()],
    ));
    assert_eq!(adopted["ok"], true, "{adopted}");
    let deadline = Instant::now() + Duration::from_secs(5);
    let original_pid = original.pid;
    drop(original);
    while live(original_pid) {
        assert!(
            Instant::now() < deadline,
            "the original controller stayed live"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    if socket.exists() {
        std::fs::remove_file(&socket).unwrap();
    }

    let request = launch_request("KEN-1", &worker);
    let caller_panes = caller.panes();
    let failed = effect_report(&runner.op_fleet(&request));
    assert_eq!(failed["intent"]["outcome"], "failed", "{failed}");
    assert_eq!(
        failed["intent"]["observation"]["cause"], "tmux-server-absent",
        "{failed}"
    );
    assert!(failed["intent"]["phase"].is_null(), "{failed}");
    assert!(failed["lane"]["tmux_reach"].is_null(), "{failed}");
    assert!(!socket.exists(), "the absent socket was created");
    assert!(!home.join("tmux-server.runner").exists());

    let restored = Server::start(&controller_dir, "fleet");
    let pane = harness_held(&restored, &runner);
    let adopted = reply(&adopt(
        &runner,
        &pane,
        home,
        &["--socket", socket.to_str().unwrap()],
    ));
    assert_eq!(adopted["ok"], true, "{adopted}");
    let launched = effect_report(&runner.op_fleet(&request));
    assert_eq!(launched["intent"]["outcome"], "confirmed", "{launched}");
    assert_eq!(
        launched["lane"]["tmux_reach"],
        json!({
            "socket": socket, "pid": restored.pid, "start": restored.start,
        })
    );
    assert_eq!(
        launched["intent"]["phase"]["socket"],
        json!(restored.socket)
    );
    assert_eq!(launched["intent"]["phase"]["server"], restored.pid);
    assert_eq!(launched["intent"]["phase"]["server_start"], restored.start);
    assert_eq!(caller.panes(), caller_panes);
}

#[test]
fn a_live_redirected_server_gets_one_fleet_session() {
    let dir = tempfile::tempdir().unwrap();
    let caller = Server::start(&dir.path().join("caller"), "fleet");
    let controller = Server::start(&dir.path().join("controller"), "personal");
    let runner = suite_runner(&caller, "stub-confirm");
    runner.init_fleet();
    let home = runner.state_dir();
    let worker = dir.path().join("worker");
    worker_checkouts(home, &worker, &[]);
    let pane = harness_held(&controller, &runner);
    let adopted = reply(&adopt(
        &runner,
        &pane,
        home,
        &["--socket", controller.socket.to_str().unwrap()],
    ));
    assert_eq!(adopted["ok"], true, "{adopted}");
    let personal = controller.session_panes();
    let caller_panes = caller.panes();
    let exit_empty = tmux(&controller.socket, &["show-option", "-sv", "exit-empty"]);
    assert!(exit_empty.status.success(), "{}", stderr(&exit_empty));

    let launched = effect_report(&runner.op_fleet(&launch_request("KEN-1", &worker)));
    assert_eq!(launched["intent"]["outcome"], "confirmed", "{launched}");
    assert_eq!(launched["intent"]["phase"]["server"], controller.pid);
    assert_eq!(
        launched["intent"]["phase"]["server_start"],
        controller.start
    );
    assert_eq!(
        launched["intent"]["phase"]["socket"],
        json!(controller.socket)
    );
    let sessions = tmux(
        &controller.socket,
        &["list-sessions", "-F", "#{session_name}"],
    );
    assert_eq!(
        String::from_utf8(sessions.stdout).unwrap(),
        "fleet\npersonal\n"
    );
    assert_eq!(controller.session_panes(), personal);
    assert_eq!(caller.panes(), caller_panes);
    assert_eq!(
        tmux(&controller.socket, &["show-option", "-sv", "exit-empty"]).stdout,
        exit_empty.stdout
    );
    assert!(!home.join("tmux-server.runner").exists());
}

/// A manual launch-lane of a stopped lane is a relaunch on the lane's
/// server even after the controller is adopted on another server.
#[test]
fn a_manual_local_lane_relaunch_keeps_its_recorded_server() {
    let dir = tempfile::tempdir().unwrap();
    let caller = Server::start(&dir.path().join("caller"), "fleet");
    let controller = Server::start(&dir.path().join("controller"), "fleet");
    let runner = suite_runner(&caller, "stub-confirm");
    runner.init_fleet();
    let home = runner.state_dir();
    let worker = dir.path().join("worker");
    worker_checkouts(home, &worker, &[]);
    let request = launch_request("KEN-1", &worker);
    let first = effect_report(&runner.op_fleet(&request));
    assert_eq!(first["intent"]["outcome"], "confirmed", "{first}");
    assert_eq!(first["lane"]["launch"]["server"], caller.pid, "{first}");
    let closed = effect_report(&runner.op_fleet(&json!({
        "op": "close-owned-resources",
        "item": "KEN-1",
        "no_landing": {"reason": "restart-recovery", "source": "overseer"},
    })));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");
    assert_eq!(closed["lane"]["status"], "stopped", "{closed}");
    let pane = harness_held(&controller, &runner);
    let adopted = reply(&adopt(
        &runner,
        &pane,
        home,
        &["--socket", controller.socket.to_str().unwrap()],
    ));
    assert_eq!(adopted["ok"], true, "{adopted}");
    let before = runner.fleet();
    assert_eq!(
        before["controller"]["server_socket"],
        json!(controller.socket)
    );
    let intent_count = before["intents"].as_array().unwrap().len();
    let controller_panes = controller.panes();

    let relaunched = effect_report(&runner.op_fleet(&request));
    assert_eq!(relaunched["intent"]["outcome"], "confirmed", "{relaunched}");
    assert_eq!(
        relaunched["lane"]["launch"]["server"], first["lane"]["launch"]["server"],
        "manual relaunch must confirm on the lane's recorded server: {relaunched}"
    );
    assert_eq!(
        relaunched["intent"]["phase"]["socket"],
        first["intent"]["phase"]["socket"]
    );
    assert_eq!(controller.panes(), controller_panes);
    let fleet = runner.fleet();
    let intents = fleet["intents"].as_array().unwrap();
    let [intent] = &intents[intent_count..] else {
        panic!("manual relaunch persisted more than one effect: {intents:?}");
    };
    assert_eq!(intent["id"], relaunched["intent"]["id"]);
    assert_eq!(intent["selection"]["relaunch"], true, "{intent}");
}

#[test]
fn a_legacy_lane_keeps_its_confirmation_through_a_failed_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let lane_server = Server::start(&dir.path().join("lane"), "fleet");
    let controller = Server::start(&dir.path().join("controller"), "fleet");
    let mut runner = suite_runner(&lane_server, "stub-confirm");
    runner.init_fleet();
    let request = launch_request("KEN-1", runner.state_dir());
    let first = effect_report(&runner.op_fleet(&request));
    assert_eq!(first["intent"]["outcome"], "confirmed", "{first}");
    let closed = effect_report(&runner.op_fleet(&json!({
        "op": "close-owned-resources",
        "item": "KEN-1",
        "no_landing": {"reason": "restart-recovery", "source": "overseer"},
    })));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");

    let mut fleet = runner.fleet();
    fleet["controller"] = json!({
        "server_socket": controller.socket,
        "server": controller.pid,
        "server_start": controller.start,
    });
    // A legacy lane has no saved socket and may have pruned closed intents.
    fleet["lanes"][0]
        .as_object_mut()
        .unwrap()
        .remove("tmux_reach");
    fleet["intents"] = json!([]);
    assert!(fleet["lanes"][0]["running_at"].is_string());
    runner.write_fleet(&fleet);
    let controller_panes = controller.panes();

    runner.session = "missing".to_owned();
    let failed = effect_report(&runner.op_fleet(&request));
    assert_eq!(failed["intent"]["outcome"], "failed", "{failed}");
    assert_eq!(
        failed["intent"]["observation"]["cause"],
        "tmux-session-missing"
    );
    assert!(failed["lane"]["launch"].is_null(), "{failed}");
    assert!(failed["lane"]["running_at"].is_null(), "{failed}");

    runner.session = "fleet".to_owned();
    let relaunched = effect_report(&runner.op_fleet(&request));
    assert_eq!(relaunched["intent"]["outcome"], "confirmed", "{relaunched}");
    assert_eq!(
        relaunched["lane"]["tmux_reach"],
        json!({
            "socket": lane_server.socket, "pid": lane_server.pid, "start": lane_server.start,
        })
    );
    assert_eq!(controller.panes(), controller_panes);
}

/// Gate the runner's readiness on the stub holding its pane: the tmux shim
/// answers the job's first pane-field read of a pane it opened only once
/// `/proc/<pane pid>/comm` names the harness, so a short launch bound
/// measures what the stub does once it runs, never its start.
fn gated_readiness(runner: &mut Runner) {
    let opened = runner.state_dir().join("hold.opened");
    runner.tools = Some(fixtures().join("tmux-hold"));
    runner.env.extend([
        ("TMUX_REAL".to_owned(), which_tmux()),
        ("TMUX_HOLD_OPENED".to_owned(), opened.display().to_string()),
        ("TMUX_HOLD_READY_COMM".to_owned(), "claude".to_owned()),
    ]);
}

/// Gate the runner's readiness on its harness having drawn `text`, which a
/// stub draws after all it writes: the tmux shim joins the runner's tools
/// and answers the job's first pane-field read of a pane it opened only
/// then. The runtime ends a harness that misses its launch bound, so a wait
/// after the launch cannot stand in for this one.
fn gated_on_drawn(runner: &mut Runner, text: &str) {
    let tools = runner.tools.take().unwrap_or_else(|| {
        let tools = runner.state_dir().join("drawn-gate");
        std::fs::create_dir(&tools).unwrap();
        tools
    });
    let gate = drawn_gate(runner, &tools, text);
    runner.env.extend(gate);
    runner.tools = Some(tools);
}

/// The environment of [`gated_on_drawn`], its shim linked into `tools`.
fn drawn_gate(runner: &Runner, tools: &Path, text: &str) -> [(String, String); 3] {
    std::os::unix::fs::symlink(fixtures().join("tmux-hold/tmux"), tools.join("tmux")).unwrap();
    let opened = runner.state_dir().join("hold.opened");
    [
        ("TMUX_REAL".to_owned(), which_tmux()),
        ("TMUX_HOLD_OPENED".to_owned(), opened.display().to_string()),
        ("TMUX_HOLD_READY_TEXT".to_owned(), text.to_owned()),
    ]
}

/// The composer marker a `claude` stub draws.
const COMPOSER: &str = "\u{276f}";

/// What the `stub-record` stand-in of `harness` draws once its launch
/// record is written.
fn recorded_line(harness: &str) -> &'static str {
    match harness {
        "claude" => COMPOSER,
        _ => "starting, no composer",
    }
}

/// The fixture record on the test's own server at its real start, naming
/// `pane`, with the predecessor identity given or none recorded.
fn record_on(server: &Server, cwd: &Path, pane: &str, identity: Option<(u32, &str)>) -> Value {
    let mut record = overseer_record(0, "", server, cwd);
    record["server_start"] = json!(server.start);
    record["pane"] = json!(pane);
    match identity {
        Some((pid, start)) => {
            record["harness_pid"] = json!(pid.to_string());
            record["harness_start"] = json!(start);
        }
        None => {
            let record = record.as_object_mut().unwrap();
            record.remove("harness_pid");
            record.remove("harness_start");
        }
    }
    record
}

/// A transfer request under `cause` whose expected set is `record` with the
/// test's pending standing, and the same pending as successor.
fn request_for(record: &Value, cwd: &Path, cause: &str) -> Value {
    json!({
        "op": "request-transfer",
        "cause": cause,
        "expected": {
            "server": record["server"],
            "server_start": record["server_start"],
            "pane": record["pane"],
            "generation": record["generation"],
            "launch_line": record["launch_line"],
            "cwd": record["cwd"],
            "pending": pending(cwd),
        },
        "successor": pending(cwd),
    })
}

fn plant(runner: &Runner, record: Value) {
    let mut fleet = runner.fleet();
    fleet["controller"] = record;
    fleet["controller"]["pending"] = pending(runner.state_dir());
    runner.write_fleet(&fleet);
}

fn wait_until(what: &str, bound: Duration, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + bound;
    while !f() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The reply a run inside a pane wrote to `path`, once it parses; `evidence`
/// is read into the failure when none comes.
fn wait_reply(path: &Path, bound: Duration, evidence: impl Fn() -> String) -> Value {
    let deadline = Instant::now() + bound;
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && let Ok(value) = serde_json::from_str::<Value>(&text)
            && value.get("ok").is_some()
        {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "no reply at {}: {:?}\n{}",
            path.display(),
            std::fs::read_to_string(path),
            evidence()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The refusal a run printed: the key after the program's name on the first
/// `orch-runtime: ` line of stderr, `orch-runtime: <key> field=value...`; a
/// settings notice may stand ahead of it.
fn refusal_key(out: &std::process::Output) -> String {
    let answer = reply(out);
    assert_eq!(answer["ok"], false, "{answer}");
    let err = stderr(out);
    let line = err
        .lines()
        .find(|line| line.starts_with("orch-runtime: "))
        .unwrap_or_else(|| panic!("no refusal line: {err}"));
    line.split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned()
}

/// The predecessor here is a stub harness in a pane that runs the `op` as a
/// foreground child, as the overseer's shell tool does. The op hands the
/// effect to a detached job and answers `transfer-started`; the job types
/// the brief, retires the predecessor once the runner's turn stands, whose
/// exit closes the pane the op asked from, and completes the succession
/// from beyond it. The tmux shim holds the job at each `send-keys`: the
/// launch line typed into the runner's window, released at once, and the
/// brief, held while the predecessor still runs.
#[test]
fn a_self_succession_from_the_predecessors_own_pane_completes() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let pane = server.open_stub(
        "overseer",
        "stub-succeed",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    let pid = server.pane_pid(&pane);
    let start = start_of(pid);
    let record = record_on(&server, runner.state_dir(), &pane, Some((pid, &start)));
    plant(&runner, record.clone());
    let brief = runner.state_dir().join("handoff.md");
    std::fs::write(&brief, "HANDOFF\n").unwrap();
    let mut request = request_for(&record, runner.state_dir(), "live");
    request["brief_file"] = json!(brief.display().to_string());
    let request_path = runner.state_dir().join("self.json");
    std::fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
    let out = runner.state_dir().join("op.out");
    let err = runner.state_dir().join("op.err");
    let fifo = runner.state_dir().join("hold.fifo");
    let mark = runner.state_dir().join("hold.mark");
    mkfifo(&fifo);
    let holddir = fixtures().join("tmux-hold");
    let mut words = runner.env_words();
    words.push(format!("PATH={}", support::tool_path(&[holddir.as_path()])));
    words.push(format!("TMUX_REAL={}", which_tmux()));
    words.push(format!("TMUX_HOLD_FIFO={}", fifo.display()));
    words.push(format!("TMUX_HOLD_MARK={}", mark.display()));
    words.push("TMUX_HOLD_VERB=send-keys".to_owned());
    // The command goes through a script: a line typed into a pane is cut at
    // the terminal's canonical line length, which the inherited PATH alone
    // can exceed.
    let script = runner.state_dir().join("self.sh");
    let quoted: Vec<String> = words.iter().map(|w| format!("'{w}'")).collect();
    std::fs::write(
        &script,
        format!(
            "exec env {} {} --no-private-env --state-dir {} op --fleet --request {} > {} 2> {}\n",
            quoted.join(" "),
            binary().display(),
            runner.state_dir().display(),
            request_path.display(),
            out.display(),
            err.display(),
        ),
    )
    .unwrap();
    server.send_line(&pane, &format!("RUN bash {}", script.display()));
    let evidence = || {
        format!(
            "op.err {:?}\nscreen {:?}\nfleet {}",
            std::fs::read_to_string(&err),
            String::from_utf8_lossy(
                &tmux(&server.socket, &["capture-pane", "-p", "-t", &pane]).stdout
            ),
            runner.fleet()
        )
    };
    // Each release waits for the shim's mark of the hold it is for, taken
    // away again before the write: a line written while only the previous
    // hold has the FIFO open is lost when that hold closes it, and the
    // brief's hold then waits for a release that never comes.
    let reached = |what: &str| {
        let deadline = Instant::now() + secs(30);
        while !mark.exists() {
            assert!(Instant::now() < deadline, "never: {what}\n{}", evidence());
            std::thread::sleep(Duration::from_millis(20));
        }
        std::fs::remove_file(&mark).unwrap();
    };
    // The first hold, the launch line into the runner's window: released
    // as soon as whatever runs the effect reaches it, within the bound every
    // other wait here has, so a route that never opens the window fails the
    // row with the phase it reached.
    reached("the job reached the launch line");
    release_hold(&fifo, secs(30), evidence);
    // The op answers at once, the effect handed to the job that now owns
    // the intent.
    let answer = wait_reply(&out, secs(30), evidence);
    assert_eq!(
        answer["ok"],
        true,
        "{answer}\n{}",
        std::fs::read_to_string(&err).unwrap_or_default()
    );
    let effect = &answer["result"]["effect"];
    assert_eq!(effect["started"], "transfer-started", "{effect}");
    let owner = effect["owner"].clone();
    let owner_pid = owner["pid"].as_u64().unwrap() as u32;
    assert_ne!(
        owner_pid,
        effect["handed_from"]["pid"].as_u64().unwrap() as u32,
        "the job, not the op, owns the intent"
    );
    // An early claim makes the launcher's next write yield to the job, so
    // the reply carries the claimant's identity and an empty job string.
    assert!(
        effect["job"]
            .as_str()
            .is_some_and(|job| job.is_empty() || job.starts_with("runner=")),
        "{effect}"
    );
    assert_eq!(runner.fleet()["intents"][0]["owner"], owner);
    assert_eq!(
        runner.fleet()["intents"][0]["handed_from"],
        effect["handed_from"]
    );
    assert!(live(pid), "the predecessor runs until the runner's turn");
    assert_eq!(
        start_of(owner_pid),
        owner["start"],
        "under its recorded identity"
    );
    // The second hold, the brief, typed while the predecessor still runs:
    // released, the job confirms the turn, retires the predecessor, whose
    // exit closes the pane the op asked from, and publishes from beyond it.
    // Its three waits before the stop are each bounded by the verify bound,
    // so the row waits the settle bound, not a shorter one.
    reached("the job reached the brief");
    release_hold(&fifo, secs(30), evidence);
    wait_until("the predecessor stopped", SETTLE, || !live(pid));
    wait_until("the predecessor's pane closed", secs(10), || {
        !server.panes().contains(&pane)
    });
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert_eq!(intent["phase"]["phase"], "identity-read");
    assert_eq!(intent["observation"]["retired_by"], "identity");
    assert_eq!(intent["owner"], owner, "recorded by the job");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["generation"], 4);
    let successor = overseer["pane"].as_str().unwrap().to_owned();
    assert_ne!(successor, pane);
    assert_eq!(overseer["harness_pid"], server.pane_pid(&successor));
    assert!(overseer["pending"].is_null());
    assert_eq!(
        runner.stub_turns(runner.state_dir(), runner.state_dir()),
        vec!["HANDOFF".to_owned()],
        "the brief reached the successor"
    );
    assert!(
        !live(effect["handed_from"]["pid"].as_u64().unwrap() as u32),
        "the op that asked is gone with its pane"
    );
}

/// The repeat reconciles against the live owner and touches nothing; the
/// runner that records no turn for its brief is never published and the
/// predecessor is never retired for it: the runner is stopped and the
/// predecessor stays in control. The outcome keeps the screen the stub
/// drew after it received the brief, within the launch inspection's tail.
#[test]
fn a_repeated_request_reads_the_job_as_owner_live_and_a_lost_brief_keeps_the_runner() {
    let verify_secs = 3;
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-mute");
    runner.verify = Some(verify_secs);
    gated_readiness(&mut runner);
    runner.init_fleet();
    let brief = runner.state_dir().join("handoff.md");
    std::fs::write(&brief, "HANDOFF\n").unwrap();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let mut request = transfer_request(&server, runner.state_dir());
    request["brief_file"] = json!(brief.display().to_string());
    // The tmux shim holds the job at each `send-keys`, writing the mark just
    // before it: the launch line typed into the runner's window, held until
    // the repeat has read the record, so the repeat meets a live owner and no
    // other writer however the two processes are scheduled; then the brief.
    // The mark is taken away before the first release, so its return says
    // the first hold's reader is gone and the second release reaches the
    // second hold. A held tmux call ends at agent-runtime's 15 s command
    // bound, so the first hold spans the repeat alone.
    let fifo = runner.state_dir().join("hold.fifo");
    let mark = runner.state_dir().join("hold.mark");
    mkfifo(&fifo);
    let hold = [
        ("TMUX_HOLD_FIFO", fifo.to_str().unwrap()),
        ("TMUX_HOLD_MARK", mark.to_str().unwrap()),
        ("TMUX_HOLD_VERB", "send-keys"),
    ];
    let started = runner.transfer_started_env(&request, &hold);
    wait_until("the job reached the launch line", SETTLE, || mark.exists());
    let answer = reply(&runner.op_fleet(&request));
    assert_eq!(answer["ok"], true, "{answer}");
    let repeat = &answer["result"]["effect"]["report"];
    assert_eq!(repeat["intent"]["outcome"], "unconfirmed", "{repeat}");
    assert_eq!(repeat["intent"]["observation"]["note"], "owner-live");
    assert_eq!(repeat["intent"]["owner"], started["owner"]);
    std::fs::remove_file(&mark).unwrap();
    release_hold(&fifo, secs(10), || runner.fleet().to_string());
    wait_until("the job reached the brief", SETTLE, || mark.exists());
    release_hold(&fifo, secs(10), || runner.fleet().to_string());
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(intent["observation"]["note"], "brief-unconfirmed");
    assert_eq!(intent["observation"]["runner"], "stopped");
    assert_eq!(
        intent["observation"]["verify_secs"],
        confirm_secs(verify_secs),
        "{intent}"
    );
    let tail: Vec<_> = intent["observation"]["screen_tail"]
        .as_array()
        .expect("the screen was captured before the runner stopped")
        .iter()
        .map(|line| line.as_str().unwrap().trim_end_matches(' '))
        .collect();
    let expected: Vec<_> = (3..=14)
        .map(|row| format!("  unrecorded row {row:02}"))
        .collect();
    assert_eq!(tail, expected, "{intent}");
    assert_eq!(intent["phase"]["phase"], "delivered");
    assert!(live(predecessor.pid()), "never retired without the turn");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["generation"], 3, "nothing published");
    assert!(
        overseer["pending"].get("runner").is_none(),
        "no runner is kept: {overseer}"
    );
}

#[test]
fn a_succession_retires_the_predecessor_then_publishes_the_successor() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    runner.transfer_started(&transfer_request(&server, runner.state_dir()));
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert!(!live(predecessor.pid()), "the predecessor was retired");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["generation"], 4);
    // The published record names the successor's own pane on the server,
    // with the tmux server start and socket, so its watch start keeps it.
    assert_eq!(overseer["server"], server.pid.to_string());
    assert_eq!(overseer["server_start"], server.start);
    assert_eq!(
        overseer["server_socket"],
        server.socket.display().to_string()
    );
    let pane = overseer["pane"].as_str().unwrap().to_owned();
    assert!(pane.starts_with('%'));
    // The successor's identity is the runner's own process, written as a
    // number.
    assert_eq!(overseer["harness_pid"], server.pane_pid(&pane));
    assert!(overseer["pending"].is_null(), "pending dropped on publish");
    // The intent recorded every phase on its way.
    assert_eq!(intent["phase"]["phase"], "identity-read");
    assert_eq!(intent["phase"]["pid"], server.pane_pid(&pane));
    assert_eq!(intent["cause"], "live");
}

/// The job types the brief into the runner's pane while the predecessor
/// still runs, then retires it and publishes the answering runner.
#[test]
fn a_succession_retires_only_after_the_runner_answers_its_recorded_brief() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    gated_readiness(&mut runner);
    runner.init_fleet();
    let brief = runner.state_dir().join("handoff.md");
    std::fs::write(&brief, "HANDOFF\n").unwrap();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let mut request = transfer_request(&server, runner.state_dir());
    request["brief_file"] = json!(brief.display().to_string());
    // The tmux shim holds the job at each `send-keys`, writing the mark just
    // before it: the launch line, then the brief.
    let fifo = runner.state_dir().join("hold.fifo");
    let mark = runner.state_dir().join("hold.mark");
    mkfifo(&fifo);
    let hold = [
        ("TMUX_HOLD_FIFO", fifo.to_str().unwrap()),
        ("TMUX_HOLD_MARK", mark.to_str().unwrap()),
        ("TMUX_HOLD_VERB", "send-keys"),
    ];
    runner.transfer_started_env(&request, &hold);
    wait_until("the job reached the launch line", SETTLE, || mark.exists());
    std::fs::remove_file(&mark).unwrap();
    release_hold(&fifo, secs(10), || runner.fleet().to_string());
    wait_until("the job reached the brief", SETTLE, || mark.exists());
    assert!(
        live(predecessor.pid()),
        "the brief is typed while the predecessor runs"
    );
    assert_eq!(
        runner.fleet()["intents"][0]["phase"]["phase"],
        "delivering",
        "{}",
        runner.fleet()
    );
    release_hold(&fifo, secs(10), || runner.fleet().to_string());
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert!(!live(predecessor.pid()), "retired after the runner's turn");
    assert_eq!(
        runner.stub_turns(runner.state_dir(), runner.state_dir()),
        vec!["HANDOFF".to_owned()],
        "the runner recorded the brief as its turn"
    );
    assert_eq!(runner.fleet()["controller"]["generation"], 4);
    assert_eq!(intent["phase"]["phase"], "identity-read");
}

#[test]
fn a_claude_transfer_declines_auto_mode_once_before_the_recorded_brief() {
    for (migration, replay, dead, expected_outcome, generation) in [
        ("clear", false, false, "confirmed", 4),
        ("sticky", false, false, "failed", 3),
        ("sticky", true, false, "failed", 3),
        ("late", false, false, "confirmed", 4),
        ("sticky", false, true, "failed", 3),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.verify = Some(3);
        runner.init_fleet();
        let root = runner.state_dir().to_path_buf();
        let root = root.as_path();
        std::fs::write(
            root.join(".stub-auto-mode-migration"),
            format!("{migration}\n"),
        )
        .unwrap();
        let hold = root.join("migration-hold.fifo");
        let mark = root.join("migration-hold.mark");
        let show = root.join(".stub-auto-mode-show");
        if !replay && matches!(migration, "sticky" | "late") {
            mkfifo(&hold);
            if migration == "late" {
                mkfifo(&show);
            }
            let tools = root.join("migration-tools");
            std::fs::create_dir(&tools).unwrap();
            let shim = r#"#!/bin/bash
for arg in "$@"; do
  if [ "$MIGRATION" = sticky ] && [ "$arg" = Escape ]; then
    exec "$HOLD_TMUX" "$@"
  fi
  if [ "$MIGRATION" = late ] && [ "$arg" = load-buffer ]; then
    if [ -f "$TMUX_HOLD_MARK.launch" ]; then
      exec "$HOLD_TMUX" "$@"
    fi
    : > "$TMUX_HOLD_MARK.launch"
  fi
done
exec "$TMUX_REAL" "$@"
"#;
            write_executable(&tools.join("tmux"), shim);
            runner.tools = Some(tools);
            runner.env.extend([
                ("MIGRATION".to_owned(), migration.to_owned()),
                ("TMUX_REAL".to_owned(), which_tmux()),
                (
                    "HOLD_TMUX".to_owned(),
                    fixtures().join("tmux-hold/tmux").display().to_string(),
                ),
                ("TMUX_HOLD_FIFO".to_owned(), hold.display().to_string()),
                ("TMUX_HOLD_MARK".to_owned(), mark.display().to_string()),
                (
                    "TMUX_HOLD_VERB".to_owned(),
                    if migration == "late" {
                        "load-buffer"
                    } else {
                        "send-keys"
                    }
                    .to_owned(),
                ),
            ]);
        }
        let brief = root.join("handoff.md");
        std::fs::write(&brief, "HANDOFF\n").unwrap();
        let predecessor = (!dead).then(Owned::sleep);
        let mut request = match &predecessor {
            Some(predecessor) => {
                plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
                transfer_request(&server, root)
            }
            None => {
                let record = record_on(&server, root, "%99", None);
                let mut request = request_for(&record, root, "dead");
                plant(&runner, record);
                request["successor"]["model"] = json!("sonnet");
                request
            }
        };
        let intent = if replay {
            let pane = server.open_stub("successor", "stub-confirm", root, root);
            let identity = await_named(&server, &pane, "claude");
            wait_until("Claude draws the migration footer", SETTLE, || {
                let captured = tmux(&server.socket, &["capture-pane", "-p", "-t", &pane]);
                String::from_utf8_lossy(&captured.stdout).contains("esc to decline")
            });
            let opened = phase("window-opened", &server, &pane, now_ms(), Some(&brief));
            let mut intent = transfer_intent(Some(opened), None);
            intent["cause"] = json!("live");
            let standing = intent["obligations"]["standing"].as_array_mut().unwrap();
            let marker = standing
                .iter_mut()
                .find(|row| row["kind"] == "tmux-transfer")
                .unwrap();
            marker["progress"]["auto_mode_decline"] = json!(identity);
            standing.push(json!({
                "kind": "process", "role": "runner", "pid": identity.pid, "start": identity.start,
            }));
            let mut fleet = runner.fleet();
            fleet["intents"] = json!([intent]);
            runner.write_fleet(&fleet);
            // Start at the crash boundary after the reserved key reached Claude.
            let pressed = tmux(&server.socket, &["send-keys", "-t", &pane, "Escape"]);
            assert!(pressed.status.success(), "{}", stderr(&pressed));
            wait_until("Claude receives the first Escape", SETTLE, || {
                root.join(".stub-auto-mode-keys").is_file()
            });
            runner.reconcile_one()["intent"].clone()
        } else {
            request["brief_file"] = json!(brief);
            runner.transfer_started(&request);
            if matches!(migration, "sticky" | "late") {
                wait_until("transfer reaches its held tmux command", SETTLE, || {
                    mark.exists()
                });
                let current = runner.fleet();
                let intent = &current["intents"][0];
                assert_eq!(intent["phase"]["phase"], "window-opened", "{intent}");
                let pane = intent["phase"]["pane"].as_str().unwrap();
                if migration == "late" {
                    // The original screen passed and the bound brief reached buffer loading.
                    release_hold(&show, SETTLE, || current.to_string());
                    wait_until("Claude draws the late question", SETTLE, || {
                        let read = tmux(&server.socket, &["capture-pane", "-p", "-t", pane]);
                        String::from_utf8_lossy(&read.stdout).contains("esc to decline")
                    });
                } else {
                    let successor = await_named(&server, pane, "claude");
                    let transfer = intent["obligations"]["standing"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|obligation| obligation["kind"] == "tmux-transfer")
                        .unwrap();
                    assert_eq!(transfer["progress"]["auto_mode_decline"], json!(successor));
                    assert!(!root.join(".stub-auto-mode-keys").exists());
                    // Generic lane-key automation must never choose the highlighted Yes.
                    let mut key = program(agent_runtime());
                    runner.apply_env(&mut key);
                    let answer = key
                        .args(["deliver", "--harness", "claude", "--program"])
                        .arg(&runner.stub)
                        .arg("--socket")
                        .arg(&server.socket)
                        .args([
                            "--server-pid",
                            &server.pid.to_string(),
                            "--server-start",
                            &server.start.to_string(),
                            "--pane",
                            pane,
                        ])
                        .arg("--cwd")
                        .arg(root)
                        .args(["--key", "Enter"])
                        .output()
                        .unwrap();
                    let response = reply(&answer);
                    assert_eq!(response["refusal"]["key"], "deliver-refused", "{response}");
                    assert!(
                        response["refusal"]["fields"]
                            .as_array()
                            .unwrap()
                            .contains(&json!(["dialog", "auto-mode-migration"])),
                        "{response}"
                    );
                }
                release_hold(&hold, SETTLE, || current.to_string());
            }
            runner.wait_intent_settled("request-transfer:", SETTLE)
        };
        assert_eq!(
            intent["outcome"], expected_outcome,
            "{migration} replay={replay} dead={dead}: {intent}"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".stub-auto-mode-keys")).unwrap(),
            "Escape\n",
            "{migration}: exactly one decline before the composer"
        );
        let fleet = runner.fleet();
        assert_eq!(
            fleet["intents"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|intent| intent["op"] == "request-transfer")
                .count(),
            1,
            "{migration}: {fleet}"
        );
        assert_eq!(fleet["controller"]["generation"], generation, "{migration}");
        if expected_outcome == "confirmed" {
            let session_id = fleet["controller"]["session_id"].as_str().unwrap();
            let file = project_dir(root, root).join(format!("{session_id}.jsonl"));
            assert_eq!(file_turns(&file), ["HANDOFF"]);
            let transcript = std::fs::read_to_string(file).unwrap();
            assert!(transcript.lines().any(|line| {
                let row: Value = serde_json::from_str(line).unwrap();
                row["type"] == "assistant" && row["message"]["content"][0]["text"] == "Ready."
            }));
            assert!(!live(predecessor.as_ref().unwrap().pid()));
        } else {
            assert!(runner.stub_turns(root, root).is_empty());
            assert_eq!(intent["observation"]["cause"], "auto-mode-migration-open");
            assert_eq!(
                intent["observation"]["state"]["dialog"],
                "auto-mode-migration"
            );
            assert_eq!(intent["observation"]["retired"], dead, "{intent}");
            if let Some(predecessor) = &predecessor {
                assert!(live(predecessor.pid()));
            } else {
                assert_eq!(intent["observation"]["retired_by"], "pane-gone", "{intent}");
                assert_eq!(fleet["controller"]["pending"]["model"], "sonnet", "{fleet}");
            }
        }
    }
}

#[test]
fn a_live_transfer_with_a_delivered_brief_and_no_answer_keeps_the_predecessor() {
    use std::time::SystemTime;

    use agent_runtime::controller::transition::Request;
    use agent_runtime::{clock, controller, effects, journal, settings};

    // The launch uses ordinary time until the native transcript proves
    // delivery. Only a sleep in the production wait can advance the clock
    // past the response bound.
    struct AnswerClock<'a> {
        runner: &'a Runner,
        offset: std::sync::Mutex<Duration>,
    }
    impl clock::Clock for AnswerClock<'_> {
        fn now(&self) -> Instant {
            clock::SystemClock.now() + *self.offset.lock().unwrap()
        }
        fn wall(&self) -> SystemTime {
            clock::SystemClock.wall() + *self.offset.lock().unwrap()
        }
        fn sleep(&self, duration: Duration) {
            let root = self.runner.state_dir();
            if self.runner.stub_turns(root, root) == ["HANDOFF"] {
                *self.offset.lock().unwrap() += secs(120);
            } else {
                clock::SystemClock.sleep(duration);
            }
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let root = runner.state_dir();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    std::fs::write(root.join(".stub-withhold-answer"), "").unwrap();
    let brief = root.join("brief");
    std::fs::write(&brief, "HANDOFF\n").unwrap();
    let mut request = transfer_request(&server, root);
    request["brief_file"] = json!(brief);
    let Request::RequestTransfer(transfer) = serde_json::from_value::<Request>(request).unwrap()
    else {
        panic!("a transfer request");
    };
    let env = journal::Env::system().unwrap();
    let path = root.join(agent_runtime::record::FLEET_FILE_NAME);
    let policy = agent_runtime::record::Locking::FLOCK;
    let controller::transition::Report::RequestTransfer(persisted) = controller::transition::apply(
        &path,
        &controller::transition::Request::RequestTransfer(transfer.clone()),
        &env,
        policy,
    )
    .unwrap() else {
        panic!("a transfer report");
    };
    let journal::Effect::Persisted { intent } = persisted.effect else {
        panic!("a new transfer");
    };
    let keys = settings::Keys {
        read: &[],
        load: &[],
    };
    let defaults = settings::layered(root, &[], false, &keys).unwrap();
    let mut engine = settings::EngineSettings::read(&defaults);
    engine.tmux_session = Some(server.session.clone());
    engine.account_state = settings::Judged::of("account-state", Ok(root.join("account-state")));
    engine.harness_binaries = settings::Judged::of(
        "harness-binaries",
        Ok([(
            agent_runtime::harness::Harness::Claude,
            stub("stub-confirm"),
        )]
        .into()),
    );
    let config = controller::effect::Settings {
        engine: &engine,
        launch: &settings::LaunchSettings::read(&defaults),
        controller: &settings::ControllerSettings::read(&defaults),
        inherited: effects::prepare::Inherited {
            copilot_home: None,
            pi_root: None,
            setups: &[],
            account_state: &engine.account_state,
        },
        opener: |_, _| effects::prepare::OpenerEnv::default(),
        opener_session: |_| Ok(None),
    };
    let clock = AnswerClock {
        runner: &runner,
        offset: std::sync::Mutex::new(Duration::ZERO),
    };
    let run = controller::effect::Run {
        engine: effects::Run {
            speaker: "agent-runtime",
            path: &path,
            settings: &engine,
            state_dir: root.to_path_buf(),
            close_grace: settings::Judged::of("close-grace", Ok(secs(15))),
            reach: effects::Reach {
                mail_program: lane_mail().to_path_buf(),
                mail_root: root.to_path_buf(),
                notice_to: effects::NoticeAudience::Owner,
                socket: Some(server.socket.clone()),
            },
            env: &env,
            locking: policy,
            clock: &clock,
            outcome_arm: controller::transition::outcome_arm,
            job_words: |_, _| unreachable!("the effect runs in this test"),
        },
        settings: &config,
        companion: |_| unreachable!("the transfer starts no watch"),
    };
    let outcome = controller::effect::transfer_effect(&run, &intent.id, &transfer).unwrap();
    let result = effects::apply_outcome(&run.engine, outcome).unwrap();
    assert_eq!(
        result.intent.outcome,
        agent_runtime::protocol::Outcome::Failed
    );
    assert_eq!(
        result.intent.observation.unwrap()["cause"],
        "answer-unrecorded"
    );
    assert_eq!(runner.stub_turns(root, root), ["HANDOFF"]);
    assert!(live(predecessor.pid()));
    assert_eq!(runner.fleet()["controller"]["generation"], 3);
    assert!(runner.fleet()["controller"]["unproved"].is_null());
}

/// The record's `unproved` entries with each one's `at` stamp read as a
/// stamp and taken off, for a row that compares the rest.
fn unstamped(unproved: Option<Value>) -> Option<Value> {
    unproved.map(|mut marked| {
        for entry in marked.as_array_mut().unwrap() {
            let at = entry.as_object_mut().unwrap().remove("at");
            assert!(
                at.as_ref()
                    .and_then(Value::as_str)
                    .and_then(agent_runtime::clock::epoch_secs)
                    .is_some(),
                "{entry} {at:?}"
            );
        }
        marked
    })
}

/// A successor whose first turn meets a login wall is refused before
/// retirement with its cause and the account it ran on: the predecessor
/// keeps running, the runner's window is closed, the record stands as it
/// was, and the owner is told once.
#[test]
fn a_successor_meeting_a_login_wall_at_its_first_turn_is_refused_before_retirement_with_the_predecessor_live()
 {
    for banner in [
        "Not logged in · Please run /login",
        "Your organization has disabled Claude subscription access for Claude Code",
        "403 oauth_org_not_allowed",
        "account_on_hold",
        "authentication_failed",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-unsigned");
        std::fs::write(
            runner.state_dir().join(".stub-auth-banner"),
            format!("{banner}\n"),
        )
        .unwrap();
        runner.init_fleet();
        let predecessor = Owned::sleep();
        plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
        let before = runner.fleet()["controller"].clone();
        let refuse_cleanup = banner == "Not logged in · Please run /login";
        if refuse_cleanup {
            let tools = dir.path().join("refuse-cleanup-tools");
            std::fs::create_dir_all(&tools).unwrap();
            std::os::unix::fs::symlink("kill", tools.join("kill")).unwrap();
            runner.tools = Some(tools);
        }
        runner.transfer_started(&transfer_request(&server, runner.state_dir()));
        let mut intent = runner.wait_intent_settled("request-transfer:", SETTLE);
        if refuse_cleanup {
            assert_eq!(intent["outcome"], "unconfirmed", "{intent}");
            assert_eq!(intent["observation"]["cause"], "auth-wall", "{intent}");
            assert!(
                intent["observation"]["cleanup"]["cause"].is_string(),
                "{intent}"
            );
            runner.tools = None;
            intent = runner.reconcile_one()["intent"].clone();
        }
        assert_eq!(intent["outcome"], "failed", "{intent}");
        let observation = &intent["observation"];
        assert_eq!(
            observation["note"], "successor-not-signed-in",
            "{banner}: {intent}"
        );
        assert_eq!(observation["cause"], "auth-wall");
        assert_eq!(
            observation["account"],
            runner.state_dir().display().to_string()
        );
        assert_eq!(observation["retired"], false);
        assert!(live(predecessor.pid()), "the predecessor keeps running");
        let runner_pane = intent["phase"]["pane"].as_str().unwrap().to_owned();
        assert!(
            !server.panes().contains(&runner_pane),
            "the runner's window is closed"
        );
        let mut record = runner.fleet()["controller"].clone();
        let unproved = record.as_object_mut().unwrap().remove("unproved");
        assert_eq!(record, before, "the record as it stood");
        assert_eq!(
            unstamped(unproved),
            Some(json!([{
                "account": runner.state_dir().display().to_string(),
                "note": "successor-not-signed-in",
                "cause": "auth-wall",
            }])),
            "the attempt's account unproved"
        );
        assert_eq!(intent["notice"]["key"], "successor-not-signed-in");
        assert_eq!(intent["notice"]["owner"], "sent");
        let notices = owner_notices(runner.state_dir());
        assert_eq!(notices.len(), 1, "{notices:?}");
    }
}

/// A named account holding no credential its harness signs in with is no
/// successor: refused `successor-not-signed-in` before any window opens or
/// any trust record is written into it, the predecessor running. A token
/// the server's environment carries signs no named account in, since it
/// bills whoever owns it and the launch clears it, so the account is
/// refused the same under one.
#[test]
fn a_named_account_holding_no_credential_opens_nothing_and_writes_no_trust_file() {
    for token in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        if token {
            let out = tmux(
                &server.socket,
                &[
                    "set-environment",
                    "-g",
                    "CLAUDE_CODE_OAUTH_TOKEN",
                    "planted",
                ],
            );
            assert!(out.status.success(), "{}", stderr(&out));
        }
        let account = runner.state_dir().join("unsigned");
        std::fs::create_dir_all(&account).unwrap();
        let predecessor = Owned::sleep();
        plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
        let mut unsigned = pending(runner.state_dir());
        unsigned["account"] = json!(account.display().to_string());
        unsigned["home"] = json!(account.display().to_string());
        let mut fleet = runner.fleet();
        fleet["controller"]["pending"] = unsigned.clone();
        runner.write_fleet(&fleet);
        let panes = server.panes();
        let mut request = transfer_request(&server, runner.state_dir());
        request["expected"]["pending"] = unsigned.clone();
        request["successor"] = unsigned;
        runner.transfer_started(&request);
        let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
        assert_eq!(intent["outcome"], "failed", "token {token}: {intent}");
        let observation = &intent["observation"];
        assert_eq!(observation["note"], "successor-not-signed-in", "{intent}");
        assert_eq!(
            observation["fields"],
            json!({"account": account.display().to_string(), "cause": "no-credential"})
        );
        assert!(
            std::fs::symlink_metadata(account.join(".claude.json")).is_err(),
            "no trust record was written into the account"
        );
        assert_eq!(server.panes(), panes, "nothing opened");
        assert!(live(predecessor.pid()), "the predecessor keeps running");
    }
}

/// A transfer to the named account `account`, which holds no stored login,
/// under `env` and the server variables `server_env`: the intent once it
/// settles, the panes that stood before it and the predecessor.
fn transfer_to_account(
    server: &Server,
    runner: &Runner,
    account: &Path,
    env: &[(&str, &str)],
    server_env: &[(&str, &str)],
) -> (Value, Vec<String>, Owned) {
    for (name, value) in server_env {
        let out = tmux(&server.socket, &["set-environment", "-g", name, value]);
        assert!(out.status.success(), "{}", stderr(&out));
    }
    std::fs::create_dir_all(account).unwrap();
    let predecessor = Owned::sleep();
    plant_transfer(runner, server, predecessor.pid(), &predecessor.start());
    let mut named = pending(runner.state_dir());
    named["account"] = json!(account.display().to_string());
    named["home"] = json!(account.display().to_string());
    let mut fleet = runner.fleet();
    fleet["controller"]["pending"] = named.clone();
    runner.write_fleet(&fleet);
    let panes = server.panes();
    let mut request = transfer_request(server, runner.state_dir());
    request["expected"]["pending"] = named.clone();
    request["successor"] = named;
    runner.transfer_started_env(&request, env);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    (intent, panes, predecessor)
}

/// A named Claude account whose declared token file holds a token signs
/// the successor in with that token in its own window alone: the harness's
/// environment carries it, a key the server holds that would outrank it and
/// an endpoint it would be sent to are cleared, and neither the tmux
/// server's environment nor the pane's screen holds it.
#[test]
fn a_declared_token_file_signs_the_successor_in_its_own_window_only() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let account = runner.state_dir().join("6claude");
    let token = runner.state_dir().join("6claude.token");
    std::fs::write(&token, "planted-token\n").unwrap();
    let setting = format!("{}={}", account.display(), token.display());
    let (intent, _, _predecessor) = transfer_to_account(
        &server,
        &runner,
        &account,
        &[("AGENT_RUNTIME_ACCOUNT_TOKEN_FILES", &setting)],
        &[
            ("ANTHROPIC_API_KEY", "planted-key"),
            ("ANTHROPIC_BASE_URL", "https://gateway.invalid"),
        ],
    );
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert_eq!(
        intent["observation"]["sign_in"],
        json!({"token_file": token.display().to_string()}),
        "{intent}"
    );
    let pane = runner.fleet()["controller"]["pane"]
        .as_str()
        .unwrap()
        .to_owned();
    let environ = std::fs::read(format!("/proc/{}/environ", server.pane_pid(&pane))).unwrap();
    let entries: Vec<&[u8]> = environ.split(|b| *b == 0).collect();
    assert!(
        entries.contains(&&b"CLAUDE_CODE_OAUTH_TOKEN=planted-token"[..]),
        "the harness signs in with the file's token"
    );
    assert!(
        !entries.iter().any(|e| e.starts_with(b"ANTHROPIC_API_KEY=")),
        "a key that outranks the token is cleared"
    );
    assert!(
        !entries
            .iter()
            .any(|e| e.starts_with(b"ANTHROPIC_BASE_URL=")),
        "an endpoint that would receive the token is cleared"
    );
    for scope in [vec!["-g"], vec!["-t", runner.session.as_str()]] {
        let mut args = vec!["show-environment"];
        args.extend(&scope);
        args.push("CLAUDE_CODE_OAUTH_TOKEN");
        let out = tmux(&server.socket, &args);
        assert!(
            !out.status.success(),
            "{scope:?}: the server holds no token: {}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
    let screen = tmux(&server.socket, &["capture-pane", "-p", "-t", &pane]);
    assert!(
        !String::from_utf8_lossy(&screen.stdout).contains("planted-token"),
        "the pane's screen never shows the token"
    );
}

/// A successor on a named Claude account, Claude's own or a Pi
/// `pi-claude/` seat, signs in as that account alone, whatever the tmux
/// server's environment holds: the server's token never reaches it, a
/// declared token file's text does, the keys that would outrank its sign-in
/// are cleared, and no endpoint that would receive the account's token
/// stands. A Claude successor on a declared file is
/// `a_declared_token_file_signs_the_successor_in_its_own_window_only`'s.
/// Each row: the harness, and whether the account signs in by a declared
/// token file (else by its stored login).
#[test]
fn a_named_claude_successor_signs_in_as_its_account_whatever_the_server_holds() {
    let rows = [("claude", false), ("pi", false), ("pi", true)];
    for (harness, by_file) in rows {
        let case = format!("{harness} by_file={by_file}");
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-record");
        runner.verify = Some(1);
        gated_on_drawn(&mut runner, recorded_line(harness));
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
        let account = runner.state_dir().join("6claude");
        std::fs::create_dir_all(&account).unwrap();
        let token = runner.state_dir().join("6claude.token");
        let mut env = vec![(
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!(
                "claude={},pi={}",
                fixtures().join("stub-record/claude").display(),
                fixtures().join("stub-record/pi").display()
            ),
        )];
        if by_file {
            std::fs::write(&token, "file-token\n").unwrap();
            env.push((
                "AGENT_RUNTIME_ACCOUNT_TOKEN_FILES".to_owned(),
                format!("{}={}", account.display(), token.display()),
            ));
        } else {
            plant_credential(&account);
        }
        let predecessor = Owned::sleep();
        plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
        let mut named = pending(runner.state_dir());
        named["account"] = json!(account.display().to_string());
        named["home"] = json!(account.display().to_string());
        if harness == "pi" {
            let pi_home = dir.path().join("pi-home");
            pi_root_marked(&pi_home);
            named["harness"] = json!("pi");
            named["home"] = json!(pi_home.display().to_string());
            named["model"] = json!("pi-claude/claude-fable-5-1");
            named["permission"] = json!("native");
        }
        let mut fleet = runner.fleet();
        fleet["controller"]["pending"] = named.clone();
        runner.write_fleet(&fleet);
        let mut request = transfer_request(&server, runner.state_dir());
        request["expected"]["pending"] = named.clone();
        request["successor"] = named;
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        runner.transfer_started_env(&request, &env);
        runner.wait_intent_settled("request-transfer:", SETTLE);
        let launched = launch_record(runner.state_dir());
        assert_eq!(
            launched["sign_in"],
            json!({
                "CLAUDE_CODE_OAUTH_TOKEN": by_file.then_some("file-token"),
                "ANTHROPIC_API_KEY": null,
                "ANTHROPIC_AUTH_TOKEN": null,
                "ANTHROPIC_BASE_URL": null,
            }),
            "{case}: {launched}"
        );
        assert_eq!(
            launched["env"]["CLAUDE_CONFIG_DIR"],
            account.display().to_string(),
            "{case}: {launched}"
        );
        drop(predecessor);
    }
}

/// An account whose declared token file holds no token is no successor,
/// whatever token the server's environment holds, and the refusal names
/// the file; an account the setting does not declare is judged as before.
/// Either way nothing opens, no trust record is written into the account and
/// the predecessor keeps running.
#[test]
fn a_named_account_the_token_setting_does_not_sign_in_opens_nothing() {
    struct Row {
        name: &'static str,
        /// The declared account is the transfer's own, else another.
        declares_own: bool,
        cause: &'static str,
    }
    let rows = [
        Row {
            name: "declared file absent",
            declares_own: true,
            cause: "declared-token-absent",
        },
        Row {
            name: "another account declared",
            declares_own: false,
            cause: "no-credential",
        },
    ];
    for row in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let account = runner.state_dir().join("6claude");
        let declared = match row.declares_own {
            true => account.clone(),
            false => runner.state_dir().join("7claude"),
        };
        let token = runner.state_dir().join("absent.token");
        let setting = format!("{}={}", declared.display(), token.display());
        let server_env: &[(&str, &str)] = match row.declares_own {
            true => &[("CLAUDE_CODE_OAUTH_TOKEN", "planted")],
            false => &[],
        };
        let (intent, panes, predecessor) = transfer_to_account(
            &server,
            &runner,
            &account,
            &[("AGENT_RUNTIME_ACCOUNT_TOKEN_FILES", &setting)],
            server_env,
        );
        assert_eq!(intent["outcome"], "failed", "{}: {intent}", row.name);
        let observation = &intent["observation"];
        assert_eq!(observation["note"], "successor-not-signed-in", "{intent}");
        let mut fields = json!({
            "account": account.display().to_string(),
            "cause": row.cause,
        });
        if row.declares_own {
            fields["file"] = json!(token.display().to_string());
        }
        assert_eq!(observation["fields"], fields, "{}", row.name);
        assert!(
            std::fs::symlink_metadata(account.join(".claude.json")).is_err(),
            "{}: no trust record was written into the account",
            row.name
        );
        assert_eq!(server.panes(), panes, "{}: nothing opened", row.name);
        assert!(
            live(predecessor.pid()),
            "{}: the predecessor keeps running",
            row.name
        );
    }
}

/// The transfer reads the walk's one sign-in answer: a Claude account
/// whose stored login nothing here reads opens, its note naming the cause
/// for the first turn to judge, signed in by that login and never by the
/// token the tmux server holds, and a token setting naming the account
/// twice in two spellings refuses before any window opens, the predecessor
/// running. Each row: the case, the credential file's text, whether the
/// setting declares the account twice, and the outcome with its note.
#[test]
fn a_transfer_judges_the_successor_by_the_walks_sign_in_answer() {
    let rows = [
        (
            "a login nothing reads",
            Some("not json\n"),
            false,
            ("confirmed", json!({"unjudged": "credential-invalid"})),
        ),
        (
            "one account declared twice",
            None,
            true,
            ("failed", json!("setting-invalid")),
        ),
    ];
    for (case, credential, twice, (outcome, note)) in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = suite_runner(&server, "stub-record");
        runner.init_fleet();
        let account = runner.state_dir().join("6claude");
        std::fs::create_dir_all(&account).unwrap();
        if let Some(text) = credential {
            std::fs::write(account.join(".credentials.json"), text).unwrap();
        }
        let token = runner.state_dir().join("6claude.token");
        std::fs::write(&token, "file-token\n").unwrap();
        let setting = if twice {
            format!(
                "{a}={t},{a}/={t}",
                a = account.display(),
                t = token.display()
            )
        } else {
            String::new()
        };
        let (intent, panes, predecessor) = transfer_to_account(
            &server,
            &runner,
            &account,
            &[("AGENT_RUNTIME_ACCOUNT_TOKEN_FILES", &setting)],
            &[("CLAUDE_CODE_OAUTH_TOKEN", "inherited")],
        );
        assert_eq!(intent["outcome"], outcome, "{case}: {intent}");
        match outcome {
            "confirmed" => {
                assert_eq!(intent["observation"]["sign_in"], note, "{case}: {intent}");
                let launched = launch_record(runner.state_dir());
                assert_eq!(
                    launched["sign_in"]["CLAUDE_CODE_OAUTH_TOKEN"],
                    Value::Null,
                    "{case}: {launched}"
                );
            }
            _ => {
                assert_eq!(intent["observation"]["note"], note, "{case}: {intent}");
                assert_eq!(server.panes(), panes, "{case}: nothing opened");
                assert!(
                    live(predecessor.pid()),
                    "{case}: the predecessor keeps running"
                );
            }
        }
    }
}

/// A runner a wrapper handed another account than its launch named is
/// refused before its brief is typed, the predecessor left running.
#[test]
fn a_successor_running_another_account_than_its_launch_named_is_refused_before_retirement() {
    for replay in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-rehomed");
        runner.init_fleet();
        gated_readiness(&mut runner);
        let capture = dir.path().join("capture");
        let capturing = dir.path().join("capturing");
        let rehome = dir.path().join("rehome");
        mkfifo(&capture);
        mkfifo(&rehome);
        let wrapper = dir.path().join("claude");
        write_executable(
            &wrapper,
            format!(
                "#!/bin/bash\nif [ \"${{1:-}}\" != --version ]; then\n  exec 9<>'{}'\n  read -r -t 40 -u 9 _ || exit 124\n  exec 9<&-\nfi\nexec '{}' \"$@\"\n",
                rehome.display(),
                stub("stub-rehomed").display(),
            ),
        );
        runner.stub = wrapper;
        let tools = dir.path().join("tools");
        std::fs::create_dir(&tools).unwrap();
        write_executable(
            &tools.join("tmux"),
            format!(
                "#!/bin/bash\n[ ! -e \"$TMUX_HOLD_MARK\" ] || unset TMUX_HOLD_FIFO\nexec '{}' \"$@\"\n",
                fixtures().join("tmux-hold/tmux").display(),
            ),
        );
        runner.tools = Some(tools);
        runner.env.extend([
            ("TMUX_HOLD_VERB".to_owned(), "capture-pane".to_owned()),
            ("TMUX_HOLD_FIFO".to_owned(), capture.display().to_string()),
            ("TMUX_HOLD_MARK".to_owned(), capturing.display().to_string()),
        ]);
        let predecessor = Owned::sleep();
        plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
        let started = runner.transfer_started(&transfer_request(&server, runner.state_dir()));
        // The gate saw the wrapper on the named seat before asking to see an
        // idle composer. Rehome by exec while the capture is held.
        wait_until(
            "capture reached after the initial account read",
            SETTLE,
            || capturing.exists(),
        );
        let pane = runner_pane(&server);
        if replay {
            let job = started["owner"]["pid"].as_u64().unwrap() as u32;
            let _ = std::process::Command::new("kill")
                .args(["-KILL", "--", &format!("-{job}")])
                .status();
            wait_until("the opening job ended", SETTLE, || !live(job));
            assert_eq!(
                runner.fleet()["intents"][0]["phase"]["phase"],
                "window-opened"
            );
        }
        release_hold(&rehome, SETTLE, || format!("wrapper in {pane}"));
        await_drawn(&server, &pane, "? for shortcuts");
        let intent = if replay {
            runner.tools = None;
            runner.reconcile_one()["intent"].clone()
        } else {
            release_hold(&capture, SETTLE, || format!("capture of {pane}"));
            runner.wait_intent_settled("request-transfer:", SETTLE)
        };
        assert_eq!(intent["outcome"], "failed", "{intent}");
        let account = runner.state_dir().display().to_string();
        assert_eq!(
            intent["observation"]["note"], "successor-wrong-account",
            "{intent}"
        );
        assert_eq!(intent["observation"]["account"], account.as_str());
        assert_eq!(
            intent["observation"]["found"],
            format!("{account}-wrapped"),
            "{intent}"
        );
        assert_eq!(
            intent["phase"]["phase"], "window-opened",
            "no brief was typed"
        );
        assert!(live(predecessor.pid()), "the predecessor keeps running");
    }
}

fn split_sleep_sibling(server: &Server, pane: &str) -> (String, u32) {
    let split = tmux(
        &server.socket,
        &[
            "split-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id} #{pane_pid}",
            "-t",
            pane,
            "exec /bin/sleep 90",
        ],
    );
    assert!(split.status.success(), "{}", stderr(&split));
    let split = String::from_utf8(split.stdout).unwrap();
    let (sibling, pid) = split.trim().split_once(' ').unwrap();
    (sibling.to_owned(), pid.parse().unwrap())
}

/// A succession whose job ended while its delivered brief waited for the
/// runner's turn, the predecessor still running, is abandoned by the
/// reconcile: the runner stopped, the predecessor left in control, nothing
/// published over it.
#[test]
fn a_reconcile_at_delivered_with_the_predecessor_live_abandons_the_runner() {
    for auth_on_replay in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-mute");
        runner.verify = Some(30);
        runner.init_fleet();
        let predecessor = Owned::sleep();
        plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
        let started = runner.transfer_started(&transfer_request(&server, runner.state_dir()));
        wait_until("the brief delivered", SETTLE, || {
            runner.fleet()["intents"][0]["phase"]["phase"] == "delivered"
        });
        let job = started["owner"]["pid"].as_u64().unwrap() as u32;
        let _ = std::process::Command::new("kill")
            .args(["-KILL", "--", &format!("-{job}")])
            .status();
        wait_until("the job ended", SETTLE, || !live(job));
        let delivered = runner.fleet()["intents"][0].clone();
        let pane = delivered["phase"]["pane"].as_str().unwrap();
        let (sibling, sibling_pid) = split_sleep_sibling(&server, pane);
        if auth_on_replay {
            let tools = dir.path().join("replay-auth-tools");
            std::fs::create_dir(&tools).unwrap();
            write_executable(
                &tools.join("tmux"),
                format!(
                    "#!/bin/sh
    for arg; do
      if [ \"$arg\" = capture-pane ]; then printf '%s\\n' 'Not logged in · Please run /login'; exit 0; fi
    done
    exec '{}' \"$@\"
    ",
                    which_tmux(),
                ),
            );
            runner.tools = Some(tools);
            let report = runner.reconcile_one();
            assert_eq!(report["intent"]["outcome"], "failed", "{report}");
            assert_eq!(
                report["intent"]["observation"]["cause"], "auth-wall",
                "{report}"
            );
            assert_eq!(
                report["intent"]["observation"]["retired"], false,
                "{report}"
            );
            assert_eq!(
                runner.fleet()["controller"]["unproved"][0]["account"],
                json!(runner.state_dir()),
            );
            assert!(!server.panes().iter().any(|id| id == pane));
            assert!(server.panes().contains(&sibling));
            assert!(live(sibling_pid));
            assert!(live(predecessor.pid()));
            assert_eq!(runner.fleet()["controller"]["generation"], 3);
            continue;
        }
        let waiting = runner.reconcile_one();
        assert_eq!(waiting["intent"]["outcome"], "unconfirmed", "{waiting}");
        assert!(
            waiting["intent"]["observation"]["brief_wait"]["until_ms"].is_u64(),
            "{waiting}"
        );
        assert!(
            live(predecessor.pid()),
            "the predecessor keeps running while proof is pending"
        );
        let mut fleet = runner.fleet();
        fleet["intents"][0]["observation"]["brief_wait"]["until_ms"] = json!(now_ms() - 1);
        runner.write_fleet(&fleet);
        let report = runner.reconcile_one();
        assert_eq!(report["intent"]["outcome"], "failed", "{report}");
        assert_eq!(report["intent"]["observation"]["note"], "brief-unconfirmed");
        assert_eq!(report["intent"]["observation"]["retired"], false);
        assert!(live(predecessor.pid()), "the predecessor keeps running");
        let runner_pane = report["intent"]["phase"]["pane"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(!server.panes().contains(&runner_pane), "the runner stopped");
        assert_eq!(runner.fleet()["controller"]["generation"], 3);
        assert!(server.panes().contains(&sibling));
        assert!(live(sibling_pid));
    }
}

/// A precondition read before retirement refuses `failed` with the
/// predecessor in control and no runner left. The job reads them, so its
/// environment carries each row's setting; the bound is short, since the
/// fourth row needs it to elapse over a stub that never draws.
#[test]
fn a_succession_whose_preconditions_fail_never_retires() {
    struct Row {
        name: &'static str,
        env: &'static [(&'static str, &'static str)],
        brief: Option<&'static str>,
        cwd: Option<&'static str>,
        note: &'static str,
    }
    let rows = [
        Row {
            name: "missing binary",
            env: &[(
                "AGENT_RUNTIME_HARNESS_BINARIES",
                "claude=/nonexistent/bin/claude",
            )],
            brief: None,
            cwd: None,
            note: "harness-binary-missing",
        },
        Row {
            name: "unreadable brief",
            env: &[],
            brief: Some("/nonexistent/handoff.md"),
            cwd: None,
            note: "brief-unreadable",
        },
        Row {
            name: "missing directory",
            env: &[],
            brief: None,
            cwd: Some("/nonexistent/successor/dir"),
            note: "cwd-missing",
        },
        Row {
            name: "never-drawing successor",
            env: &[("AGENT_RUNTIME_HARNESS_BINARIES", "claude=STUB_UNCONFIRMED")],
            brief: None,
            cwd: None,
            note: "successor-not-ready",
        },
    ];
    for row in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.verify = Some(1);
        runner.init_fleet();
        let predecessor = Owned::sleep();
        plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
        let mut request = transfer_request(&server, runner.state_dir());
        if let Some(cwd) = row.cwd {
            let mut p = pending(runner.state_dir());
            p["cwd"] = json!(cwd);
            p["handoff"] = json!(
                runner
                    .state_dir()
                    .join("tmp/handoffs/OVERSEER-HANDOFF.md")
                    .display()
                    .to_string()
            );
            let mut fleet = runner.fleet();
            fleet["controller"]["pending"] = p.clone();
            runner.write_fleet(&fleet);
            request["expected"]["pending"] = p.clone();
            request["successor"] = p;
        }
        if let Some(brief) = row.brief {
            request["brief_file"] = json!(brief);
        }
        let unconfirmed = stub("stub-unconfirmed").display().to_string();
        let env: Vec<(&str, String)> = row
            .env
            .iter()
            .map(|(k, v)| (*k, v.replace("STUB_UNCONFIRMED", &unconfirmed).to_owned()))
            .collect();
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        runner.transfer_started_env(&request, &env);
        let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
        assert_eq!(intent["outcome"], "failed", "{}: {intent}", row.name);
        assert_eq!(intent["observation"]["note"], row.note, "{}", row.name);
        assert_eq!(intent["observation"]["retired"], false, "{}", row.name);
        assert!(
            live(predecessor.pid()),
            "{}: the predecessor still runs",
            row.name
        );
        assert_eq!(
            server.panes().len(),
            1,
            "{}: no runner window is left",
            row.name
        );
        assert_eq!(
            runner.fleet()["controller"]["generation"],
            3,
            "{}",
            row.name
        );
    }
}

/// The predecessor's handles join the intent's set at the start of its
/// retirement, before the first signal. A recorded start that is not the
/// live process's reads stale: nothing is signalled, the waiting runner is
/// stopped, and the intent holds `predecessor-not-retired` with the
/// recorded identity standing on one stale reading. The reconcile's second
/// independent reading settles that identity, and the succession, its
/// runner gone, fails after retirement; the live process under the reused
/// pid is never signalled.
#[test]
fn a_succession_that_cannot_retire_the_predecessor_holds_it_and_signals_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    // A recorded start that is not the live process's: the stop reads the
    // identity as stale and never signals it.
    plant_transfer(&runner, &server, predecessor.pid(), "ticks:1");
    runner.transfer_started(&transfer_request(&server, runner.state_dir()));
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "unconfirmed", "{intent}");
    assert_eq!(intent["observation"]["note"], "predecessor-not-retired");
    assert_eq!(intent["observation"]["retired"], false);
    assert_eq!(
        remaining(&intent["observation"], "process")["pid"],
        predecessor.pid(),
        "the predecessor's recorded identity stands, acquired at the start of retirement: {intent}"
    );
    assert_eq!(runner.fleet()["controller"]["generation"], 3);
    assert!(
        live(predecessor.pid()),
        "the live process was never signalled"
    );
    // The runner opened at its composer was stopped: the only pane is the
    // server's own.
    assert_eq!(server.panes().len(), 1);
    // The second independent reading settles the stale identity: the
    // recorded controller is gone, and with the runner gone too the
    // succession fails after retirement, the live process still untouched.
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["note"],
        "predecessor-not-retired"
    );
    assert_eq!(report["intent"]["observation"]["retired"], true);
    assert_eq!(runner.fleet()["controller"]["generation"], 3);
    assert!(live(predecessor.pid()), "still never signalled");
}

/// A neighbouring lead session in the same home and directory takes turns
/// throughout; they never confirm the runner's delivery, which is read in
/// the runner's own file alone. The runner is read ready through the gate,
/// so the short bound measures the turn that never comes. Each submit returns
/// once the neighbour has taken a turn after it, so one stands for the whole
/// wait however slow the computer. Where the neighbour goes silent, the
/// runtime's limit on a tmux call ends the submit, and the row fails.
#[test]
fn a_neighbour_session_s_turns_never_confirm_the_runner_s_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-mute");
    runner.verify = Some(2);
    gated_on_drawn(&mut runner, COMPOSER);
    runner.init_fleet();
    let brief = runner.state_dir().join("handoff.md");
    std::fs::write(&brief, "HANDOFF\n").unwrap();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let neighbour = Neighbour::writing(runner.state_dir(), runner.state_dir(), 0, "user");
    wait_until("the neighbour takes turns", SETTLE, || {
        neighbour.user_turns() >= 2
    });
    let submit = dir.path().join("submit-then-neighbour");
    write_executable(
        &submit,
        format!(
            "#!/bin/bash\n'{}' \"$@\" || exit\ncase \" $* \" in\n  *' send-keys '*' Enter ')\n    taken=$(wc -l < '{file}')\n    until [ \"$(wc -l < '{file}')\" -gt \"$taken\" ]; do sleep 0.02; done ;;\nesac\n",
            which_tmux(),
            file = neighbour.file.display(),
        ),
    );
    runner
        .env
        .push(("TMUX_REAL".to_owned(), submit.display().to_string()));
    let before = neighbour.user_turns();
    let mut request = transfer_request(&server, runner.state_dir());
    request["brief_file"] = json!(brief.display().to_string());
    runner.transfer_started(&request);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(intent["observation"]["note"], "brief-unconfirmed");
    assert!(
        neighbour.user_turns() > before,
        "the neighbour took user rows while the succession waited"
    );
    // The bound file is the runner's own, named by the id the launch fixed,
    // with no turn before the paste.
    let phase = &intent["phase"];
    assert_eq!(phase["phase"], "delivered");
    let session_id = phase["session_id"].as_str().expect("the fixed session id");
    assert_eq!(phase["session"]["session_id"], session_id);
    let file = phase["session"]["file"].as_str().unwrap();
    assert_eq!(
        Path::new(file),
        project_dir(runner.state_dir(), runner.state_dir()).join(format!("{session_id}.jsonl"))
    );
    assert_eq!(phase["turns_before"], 0);
    assert!(live(predecessor.pid()), "never retired without the turn");
    assert_eq!(
        runner.fleet()["controller"]["generation"],
        3,
        "nothing published"
    );
}

/// A neighbouring lead session holding more turns than the runner is kept
/// the newest file by replies; the runner's recorded turn in its own file
/// still publishes the succession.
#[test]
fn a_neighbour_holding_more_turns_never_hides_the_runner_s_recorded_turn() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let brief = runner.state_dir().join("handoff.md");
    std::fs::write(&brief, "HANDOFF\n").unwrap();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let neighbour = Neighbour::writing(runner.state_dir(), runner.state_dir(), 3, "assistant");
    let mut request = transfer_request(&server, runner.state_dir());
    request["brief_file"] = json!(brief.display().to_string());
    runner.transfer_started(&request);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert_eq!(intent["phase"]["phase"], "identity-read");
    let session_id = intent["phase"]["session_id"]
        .as_str()
        .expect("the fixed session id");
    let own =
        project_dir(runner.state_dir(), runner.state_dir()).join(format!("{session_id}.jsonl"));
    assert_eq!(file_turns(&own), vec!["HANDOFF".to_owned()]);
    assert_eq!(
        neighbour.user_turns(),
        3,
        "the neighbour's turns are its own"
    );
    assert!(neighbour.rows() > 3, "the neighbour was written throughout");
    assert_eq!(runner.fleet()["controller"]["generation"], 4);
}

/// In a dead-cause recovery the generation-bound exit record proves it
/// terminal whatever the pane shows; so does the recorded pane gone on the
/// proven server. A pane standing on that server is an unknown stop,
/// refused before anything opens; absence on a server that is not the
/// recorded one proves nothing. The successor's readiness is read through
/// the gate: the retirement judgement is what each row proves.
#[test]
fn a_dead_predecessor_with_no_identity_is_proven_terminal_by_the_exit_record_or_its_pane_alone() {
    struct Row {
        name: &'static str,
        /// What the record names, on a fresh server: the pane and an exit
        /// record, or an unproven server.
        plant: fn(&Server, &Runner) -> Value,
        outcome: &'static str,
        note: &'static str,
        retired_by: Option<&'static str>,
        cause: Option<&'static str>,
    }
    let rows = [
        Row {
            name: "exit record at the generation, pane standing",
            plant: |server, runner| {
                let standing = server.open_idle("overseer", runner.state_dir());
                let mut record = record_on(server, runner.state_dir(), &standing, None);
                record["exit"] = json!({
                    "status": 0,
                    "at": "2026-10-26T10:00:00Z",
                    "run": {"generation": 3, "pane": standing},
                });
                record
            },
            outcome: "confirmed",
            note: "successor-confirmed",
            retired_by: Some("exit-record"),
            cause: None,
        },
        Row {
            name: "exit record of an earlier generation, pane gone",
            plant: |server, runner| {
                let mut record = record_on(server, runner.state_dir(), "%99", None);
                record["exit"] = json!({"status": 0, "run": {"generation": 2}});
                record
            },
            outcome: "confirmed",
            note: "successor-confirmed",
            retired_by: Some("pane-gone"),
            cause: None,
        },
        Row {
            name: "pane standing on the proven server",
            plant: |server, runner| {
                let standing = server.open_idle("overseer", runner.state_dir());
                record_on(server, runner.state_dir(), &standing, None)
            },
            outcome: "failed",
            note: "predecessor-identity-missing",
            retired_by: None,
            cause: None,
        },
        Row {
            name: "unproven server: its socket gone with its process",
            plant: |server, runner| {
                let mut record = record_on(server, runner.state_dir(), "%99", None);
                record["server"] = json!(GONE_PID.to_string());
                record["server_start"] = json!(1);
                record["server_socket"] = json!(
                    runner
                        .state_dir()
                        .join("no-such.sock")
                        .display()
                        .to_string()
                );
                record
            },
            outcome: "failed",
            note: "predecessor-unproven",
            retired_by: None,
            cause: Some("server-gone"),
        },
    ];
    for row in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        gated_readiness(&mut runner);
        runner.init_fleet();
        let record = (row.plant)(&server, &runner);
        plant(&runner, record.clone());
        let panes_before = server.panes().len();
        runner.transfer_started(&request_for(&record, runner.state_dir(), "dead"));
        let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
        assert_eq!(intent["outcome"], row.outcome, "{}: {intent}", row.name);
        assert_eq!(intent["observation"]["note"], row.note, "{}", row.name);
        assert_eq!(intent["cause"], "dead", "{}", row.name);
        let overseer = runner.fleet()["controller"].clone();
        match row.retired_by {
            Some(by) => {
                assert_eq!(intent["observation"]["retired_by"], by, "{}", row.name);
                assert_eq!(overseer["generation"], 4, "{}", row.name);
                assert!(overseer.get("exit").is_none(), "{}: exit dropped", row.name);
            }
            None => {
                assert_eq!(intent["observation"]["retired"], false, "{}", row.name);
                assert_eq!(overseer["generation"], 3, "{}", row.name);
                assert_eq!(
                    server.panes().len(),
                    panes_before,
                    "{}: nothing opened",
                    row.name
                );
                assert_eq!(
                    overseer["pending"],
                    pending(runner.state_dir()),
                    "{}: the held line stands",
                    row.name
                );
            }
        }
        if let Some(cause) = row.cause {
            assert_eq!(intent["observation"]["cause"], cause, "{}", row.name);
        }
    }
}

/// A pane where the recorded harness ran and its shell now holds alone: a
/// stub that hands its terminal to a shell, waited until the shell has
/// replaced it.
fn shell_left(server: &Server, runner: &Runner) -> String {
    let pane = server.open_stub(
        "overseer",
        "stub-shell",
        runner.state_dir(),
        runner.state_dir(),
    );
    await_named(server, &pane, "bash");
    pane
}

/// A pane the stub harness holds, drawn.
fn harness_held(server: &Server, runner: &Runner) -> String {
    let pane = server.open_stub(
        "overseer",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    pane
}

/// A pane whose process exited, which its server keeps dead.
fn kept_dead(server: &Server, runner: &Runner) -> String {
    server.open_kept_dead("overseer", runner.state_dir())
}

/// `agent-runtime controller adopt` of `pane` running Claude in `cwd` on the
/// runner's fleet record, with `flags` after, under the runner's
/// environment: the fleet server is the caller's `$TMUX`.
fn adopt(runner: &Runner, pane: &str, cwd: &Path, flags: &[&str]) -> std::process::Output {
    let record = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    let mut command = program(agent_runtime());
    runner.apply_env(&mut command);
    command
        .args(["controller", "adopt", "--record"])
        .arg(&record)
        .args(["--pane", pane, "--harness", "claude", "--cwd"])
        .arg(cwd)
        .args(flags)
        .current_dir(runner.state_dir())
        .output()
        .expect("agent-runtime")
}

/// The key of the refusal an agent-runtime reply carries.
fn adoption_refusal(out: &std::process::Output) -> String {
    let answer = reply(out);
    assert_eq!(answer["ok"], false, "{answer}");
    answer["refusal"]["key"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// A recorded controller with no identity whose pane its shell holds alone,
/// or whose pane its server keeps dead, has ended: a start replaces the
/// record and closes the predecessor's window, a dead-cause transfer
/// proceeds with the predecessor proven `harness-gone` or `pane-dead`, and
/// a live-cause transfer refuses `predecessor-not-live`, since an ended
/// controller is the dead recovery's. The same record over a pane the
/// harness still holds refuses the start `overseer-live` and the dead
/// transfer `predecessor-identity-missing`, as an unknown stop.
#[test]
fn a_recorded_controller_whose_pane_holds_only_its_shell_or_is_kept_dead_is_replaced_and_one_holding_a_harness_is_not()
 {
    struct Row {
        name: &'static str,
        /// The recorded pane, on the row's own server.
        pane: fn(&Server, &Runner) -> String,
        /// `start`, or a transfer's cause.
        mode: &'static str,
        outcome: &'static str,
        note: &'static str,
        retired_by: Option<&'static str>,
    }
    let rows = [
        Row {
            name: "start over the shell",
            pane: shell_left,
            mode: "start",
            outcome: "confirmed",
            note: "successor-confirmed",
            retired_by: Some("harness-gone"),
        },
        Row {
            name: "start over the harness",
            pane: harness_held,
            mode: "start",
            outcome: "failed",
            note: "overseer-live",
            retired_by: None,
        },
        Row {
            name: "dead transfer over the shell",
            pane: shell_left,
            mode: "dead",
            outcome: "confirmed",
            note: "successor-confirmed",
            retired_by: Some("harness-gone"),
        },
        Row {
            name: "dead transfer over the harness",
            pane: harness_held,
            mode: "dead",
            outcome: "failed",
            note: "predecessor-identity-missing",
            retired_by: None,
        },
        Row {
            name: "live transfer over the shell",
            pane: shell_left,
            mode: "live",
            outcome: "failed",
            note: "predecessor-not-live",
            retired_by: None,
        },
        Row {
            name: "start over the kept dead pane",
            pane: kept_dead,
            mode: "start",
            outcome: "confirmed",
            note: "successor-confirmed",
            retired_by: Some("pane-dead"),
        },
        Row {
            name: "dead transfer over the kept dead pane",
            pane: kept_dead,
            mode: "dead",
            outcome: "confirmed",
            note: "successor-confirmed",
            retired_by: Some("pane-dead"),
        },
        Row {
            name: "live transfer over the kept dead pane",
            pane: kept_dead,
            mode: "live",
            outcome: "failed",
            note: "predecessor-not-live",
            retired_by: None,
        },
    ];
    for row in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        if row.mode != "start" {
            gated_readiness(&mut runner);
        }
        runner.init_fleet();
        let pane = (row.pane)(&server, &runner);
        let record = record_on(&server, runner.state_dir(), &pane, None);
        let intent = if row.mode == "start" {
            let mut fleet = runner.fleet();
            fleet["controller"] = record.clone();
            runner.write_fleet(&fleet);
            let brief = runner.state_dir().join("brief.md");
            std::fs::write(&brief, "START HERE\n").unwrap();
            effect_report(&runner.op_fleet(&json!({
                "op": "start-controller",
                "controller": pending(runner.state_dir()),
                "brief_file": brief.display().to_string(),
            })))["intent"]
                .clone()
        } else {
            plant(&runner, record.clone());
            runner.transfer_started(&request_for(&record, runner.state_dir(), row.mode));
            runner.wait_intent_settled("request-transfer:", SETTLE)
        };
        assert_eq!(intent["outcome"], row.outcome, "{}: {intent}", row.name);
        assert_eq!(intent["observation"]["note"], row.note, "{}", row.name);
        let overseer = runner.fleet()["controller"].clone();
        match row.retired_by {
            Some(by) => {
                assert_eq!(intent["observation"]["retired_by"], by, "{}", row.name);
                assert_eq!(overseer["generation"], 4, "{}", row.name);
                assert_ne!(overseer["pane"], json!(pane), "{}: replaced", row.name);
                assert!(
                    !server.panes().contains(&pane),
                    "{}: the predecessor's window closed",
                    row.name
                );
            }
            None => {
                assert_eq!(overseer["generation"], 3, "{}", row.name);
                assert_eq!(overseer["pane"], json!(pane), "{}: kept", row.name);
            }
        }
    }
}

/// An adoption over a recorded controller with no identity whose pane its
/// shell holds alone binds the adopted pane; one whose pane the harness
/// holds refuses `overseer-live`. A stop of the ended controller is
/// confirmed by the same proof and records `off`.
#[test]
fn an_ended_controller_with_no_identity_is_adopted_over_and_stopped_by_its_bare_pane() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let adopted = harness_held(&server, &runner);
    let held = harness_held(&server, &runner);
    let mut fleet = runner.fleet();
    fleet["controller"] = record_on(&server, runner.state_dir(), &held, None);
    runner.write_fleet(&fleet);
    assert_eq!(
        adoption_refusal(&adopt(&runner, &adopted, runner.state_dir(), &[])),
        "overseer-live"
    );
    assert_eq!(
        runner.fleet()["controller"]["pane"],
        json!(held),
        "nothing written"
    );
    let ended = shell_left(&server, &runner);
    let mut fleet = runner.fleet();
    fleet["controller"] = record_on(&server, runner.state_dir(), &ended, None);
    runner.write_fleet(&fleet);
    let answer = reply(&adopt(&runner, &adopted, runner.state_dir(), &[]));
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["result"]["generation"], 4);
    assert_eq!(runner.fleet()["controller"]["pane"], json!(adopted));

    let mut fleet = runner.fleet();
    fleet["controller"] = record_on(&server, runner.state_dir(), &ended, None);
    fleet["intents"] = json!([]);
    runner.write_fleet(&fleet);
    runner.op_fleet(&json!({"op": "stop-controller"}));
    let intent = runner.wait_intent_settled("stop-controller:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert_eq!(intent["observation"]["retired_by"], "harness-gone");
    assert_eq!(runner.fleet()["controller"]["off"]["generation"], 3);
}

/// The takeover brief an overseer's transfer holds is written once its
/// intent stands; a brief that cannot be written refuses `io-failed
/// operation=write-brief` naming that intent as `persisted_intent`, so the
/// caller's reconcile finds it, and no job starts.
#[test]
fn a_held_brief_that_cannot_be_written_names_the_intent_it_left_standing() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    std::fs::write(runner.state_dir().join("intents"), "not a directory").unwrap();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let mut request = transfer_request(&server, runner.state_dir());
    request["cause"] = json!("walled");
    request["exclude_account"] = json!(elsewhere.display().to_string());
    let answer = reply(&runner.op_fleet(&request));
    assert_eq!(answer["refusal"]["key"], "io-failed", "{answer}");
    let fields = &answer["refusal"]["fields"];
    let named = |name: &str| {
        fields
            .as_array()
            .and_then(|all| all.iter().find(|pair| pair[0] == name))
            .map(|pair| pair[1].clone())
            .unwrap_or(Value::Null)
    };
    assert_eq!(named("operation"), "write-brief", "{answer}");
    let open = runner.fleet()["intents"]
        .as_array()
        .and_then(|all| {
            all.iter()
                .find(|i| {
                    i["id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with("request-transfer:"))
                        && !i["completed_at"].is_string()
                })
                .cloned()
        })
        .unwrap_or(Value::Null);
    assert_eq!(named("persisted_intent"), open["id"], "{answer} {open}");
    assert!(open["id"].is_string(), "the intent stands: {open}");
    assert!(live(predecessor.pid()), "no job retired the predecessor");
}

/// `AGENT_RUNTIME_CONTROLLER_SUCCESSION=off` refuses a transfer before any transition,
/// so the record and the intents directory are as they were; a stop under
/// the same setting is admitted.
#[test]
fn succession_off_refuses_a_transfer_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let path = runner.state_dir().join("workflow-state-oversee.json");
    let before = std::fs::read_to_string(&path).unwrap();
    let out = runner.op_fleet_env(
        &transfer_request(&server, runner.state_dir()),
        &[("AGENT_RUNTIME_CONTROLLER_SUCCESSION", "off")],
    );
    assert_eq!(refusal_key(&out), "succession-off");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    assert!(
        !runner.state_dir().join("intents").exists(),
        "no job request was written"
    );
    assert!(live(predecessor.pid()));
    // A key the transfer's effect reads, outside its form, refuses the
    // transfer the same way before any transition; `state path`, which
    // reads none, answers under it.
    for (key, value) in [
        ("AGENT_RUNTIME_CONTROLLER_SUCCESSION", "maybe"),
        ("AGENT_RUNTIME_QUESTION_TOOL", "lane"),
        ("AGENT_RUNTIME_JOB_CLAIM_SECS", "0"),
        ("AGENT_RUNTIME_TMUX_VERIFY_SECS", "1.5"),
        ("ORCH_LANE_CLOSE_SECS", "-1"),
        ("AGENT_RUNTIME_LAUNCH_PERMISSION", "yes"),
        ("AGENT_RUNTIME_HARNESS_BINARIES", "claude=bin/claude"),
    ] {
        let env = [(key, value)];
        let out = runner.op_fleet_env(&transfer_request(&server, runner.state_dir()), &env);
        let answer = reply(&out);
        assert_eq!(
            answer["refusal"]["key"], "setting-invalid",
            "{key}: {answer}"
        );
        assert_eq!(
            answer["refusal"]["fields"],
            json!([["key", key], ["value", value]]),
            "{key}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before, "{key}");
        assert!(!runner.state_dir().join("intents").exists(), "{key}");
        let control = runner.run_env(&["state", "path", "--fleet"], &env);
        assert!(control.status.success(), "{key}: {}", stderr(&control));
    }
    let started = reply(&runner.op_fleet_env(
        &json!({"op": "stop-controller"}),
        &[("AGENT_RUNTIME_CONTROLLER_SUCCESSION", "off")],
    ));
    assert_eq!(
        started["result"]["effect"]["started"], "stop-started",
        "{started}"
    );
    let intent = runner.wait_intent_settled("stop-controller:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert!(!live(predecessor.pid()));
}

/// The `setsid` route's world for a job that never claims: `bin`, for the
/// op's `PATH`, holds the `setsid-sleeper` fixture (a `setsid` that logs
/// its argv to `SETSID_LOG` and execs a sleep the row owns) and its
/// `loginctl` saying the user manager does not linger. Returns `bin` and
/// the log.
fn sleeper_world(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let bin = dir.join("sleeper-bin");
    std::fs::create_dir_all(&bin).unwrap();
    for tool in ["setsid", "loginctl"] {
        std::os::unix::fs::symlink(fixtures().join("setsid-sleeper").join(tool), bin.join(tool))
            .unwrap();
    }
    (bin, dir.join("setsid.log"))
}

/// The launches the `setsid` fixture logged.
fn launches(log: &Path) -> usize {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .count()
}

/// The pid the standing job obligation of the one open intent names, as
/// the fleet records it.
fn standing_job_pid(runner: &Runner) -> u32 {
    let intent = runner.fleet()["intents"][0].clone();
    intent["obligations"]["standing"]
        .as_array()
        .and_then(|rows| rows.iter().find(|o| o["kind"] == "job-group"))
        .and_then(|o| o["pid"].as_u64())
        .unwrap_or_else(|| panic!("a job group stands: {intent}")) as u32
}

/// End the sleeper the row owns by its pid and wait until it reads gone.
fn end_sleeper(pid: u32) {
    let _ = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status();
    wait_until("the sleeper ended", secs(10), || !live(pid));
}

/// One outstanding-job predicate serves both routes, so a repeated stop
/// whose job never claimed reconciles that job rather than starting a
/// second; the launcher spawns once.
#[test]
fn a_repeated_stop_with_an_unclaimed_job_does_not_start_a_second_job() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let (bin, log) = sleeper_world(runner.state_dir());
    runner.tools = Some(bin);
    runner
        .env
        .push(("AGENT_RUNTIME_JOB_CLAIM_SECS".to_owned(), "1".to_owned()));
    runner
        .env
        .push(("SETSID_LOG".to_owned(), log.display().to_string()));
    // The job never claims within the bound: it stands by its identity, the
    // stop intent open.
    let out = runner.op_fleet(&json!({"op": "stop-controller"}));
    assert_eq!(refusal_key(&out), "job-unclaimed", "{}", stderr(&out));
    let job = standing_job_pid(&runner);
    assert!(live(job), "the job the launcher recorded runs");
    // A job whose own settings put its effect's bound outside its form
    // refuses by key and value before its claim: the intent stays its
    // caller's, unclaimed.
    let before = runner.fleet();
    let intent = before["intents"][0]["id"].as_str().unwrap().to_owned();
    let mail_program = lane_mail();
    let mail_root = runner.state_dir().display().to_string();
    let refused = runner.run_env(
        &[
            "job",
            "--fleet",
            "--intent",
            &intent,
            "--mail-program",
            mail_program.to_str().unwrap(),
            "--mail-root",
            &mail_root,
        ],
        &[("AGENT_RUNTIME_JOB_CLAIM_SECS", "0")],
    );
    let refusal = &reply(&refused)["refusal"];
    assert_eq!(refusal["key"], "setting-invalid", "{}", stderr(&refused));
    assert_eq!(
        refusal["fields"],
        json!([["key", "AGENT_RUNTIME_JOB_CLAIM_SECS"], ["value", "0"]])
    );
    assert_eq!(runner.fleet(), before, "the refused job claimed nothing");
    // The repeated stop reconciles the standing job and starts no second one.
    let out2 = runner.op_fleet(&json!({"op": "stop-controller"}));
    let report = effect_report(&out2);
    assert_eq!(
        report["intent"]["observation"]["job"], "possibly-started",
        "{report}"
    );
    assert_eq!(
        remaining(&report["intent"]["observation"], "job")["pid"],
        job,
        "the standing group is what holds the repeat: {report}"
    );
    wait_until("the sleeper logged its launch", SETTLE, || {
        launches(&log) > 0
    });
    assert_eq!(launches(&log), 1, "a second job while the first stands");
    assert!(live(predecessor.pid()), "nothing retired the predecessor");
    end_sleeper(job);
}

/// The explicit stop retires the controller exactly by its identity and
/// records `off`; a death recovery then refuses `controller-off`; the one
/// way back is `start-controller`, whose confirmation clears the mark.
#[test]
fn stop_controller_retires_exactly_and_records_off_which_death_recovery_honours() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    let bystander = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    // The stop runs as a detached job: the reply is its start, the outcome
    // is read off the intent once the job recorded it.
    let started = runner.op_fleet(&json!({"op": "stop-controller"}));
    assert_eq!(
        reply(&started)["result"]["effect"]["started"],
        "stop-started",
        "{}",
        stderr(&started)
    );
    let intent = runner.wait_intent_settled("stop-controller:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert_eq!(intent["observation"]["retired_by"], "identity");
    assert!(!live(predecessor.pid()), "the recorded identity ended");
    assert!(live(bystander.pid()), "nothing else was signalled");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["off"]["generation"], 3);
    assert!(overseer["off"]["at"].is_string());
    assert_eq!(overseer["generation"], 3);
    // Death recovery never relaunches an off controller.
    let mut dead = transfer_request(&server, runner.state_dir());
    dead["cause"] = json!("dead");
    let out = runner.op_fleet(&dead);
    assert_eq!(refusal_key(&out), "controller-off");
    assert_eq!(runner.fleet()["controller"], overseer, "nothing written");
    // An explicit start opens a controller again and clears the mark.
    let report = effect_report(&runner.op_fleet(&json!({
        "op": "start-controller",
        "controller": pending(runner.state_dir()),
    })));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["generation"], 4);
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["generation"], 4);
    assert!(overseer.get("off").is_none(), "{overseer}");
    let pane = overseer["pane"].as_str().unwrap().to_owned();
    assert_eq!(overseer["harness_pid"], server.pane_pid(&pane));
}

/// The terminal proof confirms the stop (the pane gone on the proven
/// server) and `off` is recorded; a pane standing with nothing naming what
/// runs in it fails the stop, since an exact retirement has nothing to act
/// on, and records nothing.
#[test]
fn stop_controller_without_an_identity_takes_the_proof_or_fails() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    plant(&runner, record_on(&server, runner.state_dir(), "%99", None));
    runner.op_fleet(&json!({"op": "stop-controller"}));
    let intent = runner.wait_intent_settled("stop-controller:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert_eq!(intent["observation"]["retired_by"], "pane-gone");
    assert_eq!(runner.fleet()["controller"]["off"]["generation"], 3);

    let standing = server.open_idle("overseer", runner.state_dir());
    let mut fleet = runner.fleet();
    fleet["intents"] = json!([]);
    runner.write_fleet(&fleet);
    plant(
        &runner,
        record_on(&server, runner.state_dir(), &standing, None),
    );
    runner.op_fleet(&json!({"op": "stop-controller"}));
    let intent = runner.wait_intent_settled("stop-controller:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(intent["observation"]["note"], "identity-missing");
    assert!(runner.fleet()["controller"].get("off").is_none());
    assert!(
        server.panes().contains(&standing),
        "the pane was not touched"
    );
}

/// A controller the real `start-controller` opens and publishes on the
/// runner's server: its pane.
fn started_controller(runner: &Runner) -> String {
    let report = effect_report(&runner.op_fleet(&json!({
        "op": "start-controller",
        "controller": pending(runner.state_dir()),
    })));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    runner.fleet()["controller"]["pane"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// End the published controller's harness as a crash does, by the identity
/// its record names, and wait for its pane to stand dead or to go.
fn crash_controller(server: &Server, runner: &Runner, pane: &str) {
    let pid = runner.fleet()["controller"]["harness_pid"]
        .as_u64()
        .expect("the published identity");
    let out = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    wait_until("the harness's pane ended", SETTLE, || {
        server.pane_dead(pane) || !server.panes().iter().any(|p| p == pane)
    });
}

/// A session whose one window is the controller's, its idle shell closed
/// at the start's publication, outlives the controller's harness: the published
/// pane is kept dead, so the watch reads the death and its recovery opens
/// the successor in that same session, then closes the dead window, and the
/// successor's window stands alone.
#[test]
fn a_controller_alone_in_its_session_outlives_its_harness_and_is_recovered_there() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (bin, env) = watch_world(runner.state_dir());
    runner.tools = Some(bin);
    runner.env.extend(env);
    let predecessor = started_controller(&runner);
    assert_eq!(server.session_panes(), vec![predecessor.clone()]);
    crash_controller(&server, &runner, &predecessor);
    let intent = watched_transfer(&runner);
    assert_eq!(intent["cause"], "dead", "{intent}");
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    let successor = runner.fleet()["controller"]["pane"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(successor, predecessor);
    assert_eq!(
        server.session_panes(),
        vec![successor],
        "the dead window is closed and the successor's alone stands"
    );
}

/// A completed hand-over leaves one controller window: the predecessor's
/// pane, kept past its harness, has its window closed by the retirement,
/// and the successor's window stands alone in the session.
#[test]
fn a_completed_hand_over_closes_the_kept_predecessor_and_leaves_one_controller_window() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = started_controller(&runner);
    let mut fleet = runner.fleet();
    fleet["controller"]["pending"] = pending(runner.state_dir());
    runner.write_fleet(&fleet);
    let record = runner.fleet()["controller"].clone();
    runner.transfer_started(&request_for(&record, runner.state_dir(), "live"));
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    let successor = runner.fleet()["controller"]["pane"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(successor, predecessor);
    assert_eq!(
        server.session_panes(),
        vec![successor],
        "the predecessor's window is gone and one controller window stands"
    );
}

/// The name and the `window_active` flag of the window `pane` stands in.
fn window_of(server: &Server, pane: &str) -> (String, bool) {
    let out = tmux(
        &server.socket,
        &[
            "display-message",
            "-p",
            "-t",
            pane,
            "#{window_name}\t#{window_active}",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let (name, active) = text.split_once('\t').expect("two fields");
    (name.to_owned(), active == "1")
}

/// Transfer the published controller to the pending's own successor naming
/// its window `window`, and answer the successor's pane.
fn transferred_to_window(runner: &Runner, window: &str) -> String {
    let mut fleet = runner.fleet();
    fleet["controller"]["pending"] = pending(runner.state_dir());
    runner.write_fleet(&fleet);
    let record = runner.fleet()["controller"].clone();
    let mut request = request_for(&record, runner.state_dir(), "live");
    request["successor"]["window"] = json!(window);
    runner.transfer_started(&request);
    let this = format!("request-transfer:overseer:{}:", record["generation"]);
    let intent = runner.wait_intent_settled(&this, SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    runner.fleet()["controller"]["pane"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The successor's window takes the name its request gives it, and comes to
/// the front where the predecessor's window stood there; where the person
/// keeps another window in front, that window stays there.
#[test]
fn the_successors_window_is_named_as_asked_and_takes_the_front_only_from_a_front_predecessor() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = started_controller(&runner);
    let select = |pane: &str| {
        let out = tmux(&server.socket, &["select-window", "-t", pane]);
        assert!(out.status.success(), "{}", stderr(&out));
    };
    // The helper is the window last in front before the predecessor's, the
    // one tmux picks once the predecessor's front window closes.
    let helper = server.open_shell_window("helper", dir.path());
    select(&helper);
    select(&predecessor);
    let successor = transferred_to_window(&runner, "jarvis");
    assert_eq!(
        window_of(&server, &successor),
        ("jarvis".to_owned(), true),
        "named as asked and in front"
    );
    select(&helper);
    let next = transferred_to_window(&runner, "jarvis");
    assert_eq!(
        window_of(&server, &next),
        ("jarvis".to_owned(), false),
        "behind the window the person keeps in front"
    );
    assert!(window_of(&server, &helper).1, "the helper stays in front");
}

/// The seat a start names stays on the record: through an adoption from the
/// controller's own pane, a transfer and a stop then a start whose pendings
/// name none, so the seat's turn end keeps the hand-over its seat names.
#[test]
fn a_seat_the_start_names_stays_through_an_own_pane_adoption_a_transfer_and_a_stop_then_start() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let mut seated = pending(runner.state_dir());
    seated["seat"] = json!("jarvis");
    let report = effect_report(&runner.op_fleet(&json!({
        "op": "start-controller",
        "controller": seated,
    })));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let seat = || runner.fleet()["controller"]["seat"].clone();
    assert_eq!(seat(), "jarvis", "the start writes its seat");
    let pane = runner.fleet()["controller"]["pane"]
        .as_str()
        .unwrap()
        .to_owned();
    let answer = reply(&adopt(&runner, &pane, runner.state_dir(), &[]));
    assert_eq!(answer["result"]["healed"], true, "{answer}");
    assert_eq!(seat(), "jarvis", "kept by the own-pane adoption");
    transferred_to_window(&runner, "overseer");
    assert_eq!(seat(), "jarvis", "kept by a transfer naming none");
    let generation = runner.fleet()["controller"]["generation"].clone();
    runner.op_fleet(&json!({"op": "stop-controller"}));
    let intent =
        runner.wait_intent_settled(&format!("stop-controller:overseer:{generation}:"), SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    started_controller(&runner);
    assert_eq!(seat(), "jarvis", "kept by a stop then a start naming none");
}

/// An explicit stop of a published controller leaves no controller window:
/// the pane kept past its harness, opened beside the session's own two
/// windows, has its window closed by the stop.
#[test]
fn a_stop_closes_the_kept_controller_window() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    server.open_shell_window("second", dir.path());
    let before = server.session_panes();
    started_controller(&runner);
    runner.op_fleet(&json!({"op": "stop-controller"}));
    let intent = runner.wait_intent_settled("stop-controller:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert_eq!(
        server.session_panes(),
        before,
        "no controller window stands"
    );
}

/// The first launch of a controller on a fleet that recorded none publishes
/// generation 1 with the runner's identity; a start over a controller whose
/// identity reads live fails `overseer-live` before anything opens.
#[test]
fn start_controller_opens_the_first_controller_and_refuses_over_a_live_one() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    assert!(runner.fleet().get("controller").is_none());
    let brief = runner.state_dir().join("brief.md");
    std::fs::write(&brief, "START HERE\n").unwrap();
    let report = effect_report(&runner.op_fleet(&json!({
        "op": "start-controller",
        "controller": pending(runner.state_dir()),
        "brief_file": brief.display().to_string(),
    })));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["generation"], 1);
    assert_eq!(
        report["intent"]["observation"]["retired_by"], "record-empty",
        "a bare fleet's record names no session"
    );
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["generation"], 1);
    assert_eq!(overseer["harness"], "claude");
    assert_eq!(overseer["server"], server.pid.to_string());
    let pane = overseer["pane"].as_str().unwrap().to_owned();
    assert_eq!(overseer["harness_pid"], server.pane_pid(&pane));
    assert_eq!(overseer["model"], "opus");
    assert_eq!(
        runner.stub_turns(runner.state_dir(), runner.state_dir()),
        vec!["START HERE".to_owned()],
        "the brief was delivered"
    );
    // Over a live controller: nothing opens, the record stands.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let live_controller = Owned::sleep();
    let mut fleet = runner.fleet();
    fleet["controller"] = overseer_record(
        live_controller.pid(),
        &live_controller.start(),
        &server,
        runner.state_dir(),
    );
    runner.write_fleet(&fleet);
    let before = runner.fleet()["controller"].clone();
    let report = effect_report(&runner.op_fleet(&json!({
        "op": "start-controller",
        "controller": pending(runner.state_dir()),
    })));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(report["intent"]["observation"]["note"], "overseer-live");
    assert_eq!(report["intent"]["observation"]["retired"], false);
    assert_eq!(
        runner.fleet()["controller"],
        before,
        "the pending is gone again"
    );
    assert_eq!(server.panes().len(), 1, "nothing opened");
    assert!(live(live_controller.pid()));
}

/// A Copilot controller starts with no prompt, and Copilot writes its
/// session's first event only at its first turn: the start binds the
/// session its workspace names in the start's directory, types the brief
/// into it and confirms the brief as that session's own first turn.
#[test]
fn a_copilot_controller_start_binds_the_session_it_opened_and_delivers_the_brief() {
    for fixed_id in [true, false] {
        copilot_controller_start(fixed_id);
    }
}

fn copilot_controller_start(fixed_id: bool) {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(5);
    runner.init_fleet();
    let seat = dir.path().join("copilot-home");
    std::fs::create_dir_all(&seat).unwrap();
    copilot_gate_passed(&mut runner, &seat);
    let cwd = runner.state_dir().to_path_buf();
    let mut controller = pending(&cwd);
    controller["harness"] = json!("copilot");
    controller["account"] = json!(seat.display().to_string());
    controller["home"] = json!(seat.display().to_string());
    controller["model"] = json!("claude-opus-5.5");
    let brief = cwd.join("brief.md");
    std::fs::write(&brief, "START HERE\n").unwrap();
    // The seat's Copilot lists the model at one price at both tiers, and
    // records the words its session starts with.
    let copilot = dir.path().join("copilot-bin").join("copilot");
    std::fs::create_dir_all(copilot.parent().unwrap()).unwrap();
    let argv = dir.path().join("copilot-argv");
    let legacy_help = if fixed_id {
        ""
    } else {
        let old = seat.join("session-state/0199c002-0000-7000-8000-000000000001");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(
            old.join("workspace.yaml"),
            format!(
                "id: 0199c002-0000-7000-8000-000000000001\ncwd: {}\n",
                cwd.display()
            ),
        )
        .unwrap();
        "[ \"$1 ${2:-}\" = '--no-auto-update --help' ] && { echo '  --resume <id>'; exit 0; }\n"
    };
    write_executable(
        &copilot,
        format!(
            r#"#!/bin/bash
{legacy_help}{model_list}printf '%s\n' "$@" > '{argv}'
exec '{stub}' "$@"
"#,
            model_list = copilot_at_par_model_list(None),
            argv = argv.display(),
            stub = fixtures().join("stub-confirm/copilot").display(),
        ),
    );
    let binaries = format!("copilot={}", copilot.display());
    let report = effect_report(&runner.op_fleet_env(
        &json!({
            "op": "start-controller",
            "controller": controller,
            "brief_file": brief.display().to_string(),
        }),
        &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)],
    ));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let settings: Value =
        serde_json::from_slice(&std::fs::read(seat.join("settings.json")).unwrap()).unwrap();
    assert_eq!(settings["enabledFeatureFlags"]["EXTENSIONS"], true);
    assert!(settings.get("screenReader").is_none(), "{settings}");
    let opened = std::fs::read_to_string(cwd.join(".stub-session-id")).unwrap();
    let opened = opened.trim_end();
    assert_eq!(
        runner.fleet()["controller"]["session_id"],
        opened,
        "{report}"
    );
    let events = seat.join("session-state").join(opened).join("events.jsonl");
    let turns: Vec<Value> = std::fs::read_to_string(&events)
        .unwrap()
        .lines()
        .map(|row| serde_json::from_str::<Value>(row).unwrap()["data"]["content"].clone())
        .collect();
    assert_eq!(turns, vec![json!("START HERE")], "{report}");
    let words = std::fs::read_to_string(&argv).unwrap();
    assert_eq!(
        words.lines().any(|word| word == "--session-id"),
        fixed_id,
        "{words}"
    );
    assert!(
        words
            .lines()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|w| w == ["--context", "long_context"]),
        "the successor starts on the long tier: {words}"
    );
}

/// Copilot keeps the brief in its composer when it drops Enter while
/// loading managed account policy, with or without a warning. Delivery
/// retries the submit and needs the native turn before it confirms.
#[test]
fn a_copilot_start_whose_submit_copilot_refuses_submits_the_held_brief_again() {
    let verify_secs = 8;
    for (refusals, warns, confirms) in [(1, false, true), (1, true, true), (99, true, false)] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.verify = Some(verify_secs);
        runner.init_fleet();
        let seat = dir.path().join("copilot-home");
        std::fs::create_dir_all(&seat).unwrap();
        copilot_gate_passed(&mut runner, &seat);
        let cwd = runner.state_dir().to_path_buf();
        std::fs::write(cwd.join(".stub-refusals"), refusals.to_string()).unwrap();
        if !warns {
            std::fs::write(cwd.join(".stub-silent-refusal"), "").unwrap();
        }
        let mut controller = pending(&cwd);
        controller["harness"] = json!("copilot");
        controller["account"] = json!(seat.display().to_string());
        controller["home"] = json!(seat.display().to_string());
        controller["model"] = json!("claude-opus-5.5");
        let brief = cwd.join("brief.md");
        let text = if warns {
            "START HERE".to_owned()
        } else {
            format!(
                "Read the overseer handoff at {}handoff.md",
                "long-directory/".repeat(14)
            )
        };
        std::fs::write(&brief, format!("{text}\n")).unwrap();
        let binaries = format!(
            "copilot={}",
            fixtures().join("stub-policy-loading/copilot").display()
        );
        let report = effect_report(&runner.op_fleet_env(
            &json!({
                "op": "start-controller",
                "controller": controller,
                "brief_file": brief.display().to_string(),
            }),
            &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)],
        ));
        let reads = std::fs::read_to_string(cwd.join(".stub-reads")).unwrap();
        let reads: Vec<&str> = reads.lines().collect();
        assert_eq!(reads.first(), Some(&text.as_str()), "{report}");
        assert!(
            reads[1..].iter().all(|read| read.is_empty()),
            "the brief is typed once: {reads:?} {report}"
        );
        let opened = std::fs::read_to_string(cwd.join(".stub-session-id")).unwrap();
        let events = seat
            .join("session-state")
            .join(opened.trim_end())
            .join("events.jsonl");
        if confirms {
            assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
            assert_eq!(reads.len(), 2, "one bare Enter: {reads:?} {report}");
            let turns: Vec<Value> = std::fs::read_to_string(&events)
                .unwrap()
                .lines()
                .map(|row| serde_json::from_str::<Value>(row).unwrap()["data"]["content"].clone())
                .collect();
            assert_eq!(turns, vec![json!(text)], "{report}");
            // The fixture gives the model-list read no list: the start
            // says why its successor runs on Copilot's own tier.
            assert!(
                report["intent"]["observation"]["copilot_model_list_unavailable"].is_string(),
                "{report}"
            );
        } else {
            let observation = &report["intent"]["observation"];
            assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
            assert_eq!(observation["note"], "brief-unconfirmed", "{report}");
            assert_eq!(observation["cause"], "submit-refused", "{report}");
            assert_eq!(
                observation["verify_secs"],
                confirm_secs(verify_secs),
                "{report}"
            );
            assert!(
                observation["screen_tail"].as_array().is_some_and(|lines| {
                    lines.iter().any(|line| {
                        line.as_str()
                            .is_some_and(|line| line.trim_end_matches(' ') == "❯ START HERE")
                    })
                }),
                "the refused draft is on the captured screen: {report}"
            );
            // The last press may not have reached the stub's log yet.
            let presses = observation["presses"].as_u64().unwrap();
            assert!(reads.len() > 1, "the refused brief was submitted again");
            assert!(reads.len() as u64 - 1 <= presses, "{reads:?} {report}");
            assert!(!events.exists(), "{report}");
        }
    }
}

/// A start left `unconfirmed` holds its own brief: once its caller removed
/// the file it handed (Jarvis does as its start returns) and Copilot takes
/// submits, the reconcile confirms the start against that brief, and a stop
/// then ends the controller's process.
#[test]
fn an_unconfirmed_copilot_start_whose_caller_removed_its_brief_reconciles_and_stops() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(3);
    runner.init_fleet();
    let seat = dir.path().join("copilot-home");
    std::fs::create_dir_all(&seat).unwrap();
    copilot_gate_passed(&mut runner, &seat);
    runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!(
            "copilot={}",
            fixtures().join("stub-policy-loading/copilot").display()
        ),
    ));
    let cwd = runner.state_dir().to_path_buf();
    let refusals = cwd.join(".stub-refusals");
    std::fs::write(&refusals, "99").unwrap();
    let mut controller = pending(&cwd);
    controller["harness"] = json!("copilot");
    controller["account"] = json!(seat.display().to_string());
    controller["home"] = json!(seat.display().to_string());
    controller["model"] = json!("claude-opus-5.5");
    let brief = cwd.join("brief.md");
    std::fs::write(&brief, "START HERE\n").unwrap();
    let report = effect_report(&runner.op_fleet(&json!({
        "op": "start-controller",
        "controller": controller,
        "brief_file": brief.display().to_string(),
    })));
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    let phase = &report["intent"]["phase"];
    assert_eq!(phase["phase"], "delivered", "{report}");
    let pane = phase["pane"].as_str().unwrap();
    let workspace = Path::new(phase["session"]["file"].as_str().unwrap());
    std::fs::remove_file(&brief).unwrap();
    std::fs::write(&refusals, "0").unwrap();
    // Let Copilot accept the held draft and record its turn before reconcile
    // checks it against the intent's copy of the brief.
    let enter = tmux(&server.socket, &["send-keys", "-t", pane, "Enter"]);
    assert!(
        enter.status.success(),
        "send-keys Enter: {}",
        stderr(&enter)
    );
    wait_until("Copilot to record the submitted turn", SETTLE, || {
        agent_runtime::session::user_turns(agent_runtime::Harness::Copilot, workspace).unwrap() > 0
    });
    let reconciled = runner.reconcile_one();
    assert_eq!(reconciled["intent"]["outcome"], "confirmed", "{reconciled}");
    let pid = runner.fleet()["controller"]["harness_pid"]
        .as_u64()
        .unwrap() as u32;
    assert!(live(pid), "{reconciled}");
    runner.op_fleet(&json!({"op": "stop-controller"}));
    let stopped = runner.wait_intent_settled("stop-controller:", SETTLE);
    assert_eq!(stopped["outcome"], "confirmed", "{stopped}");
    assert!(!live(pid), "the controller's process ended: {stopped}");
}

/// A controller's start builds its directory's own install before its
/// window, through the preparation a lane's launch shares: the orch and
/// agent-runtime packages linked where an apply puts them, orch's one real
/// setup over agent-runtime's planted cargo. A build that fails is `failed` before
/// retirement with the setup's refusal, nothing opened.
#[test]
fn a_controller_start_whose_install_does_not_build_opens_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let skills = runner.state_dir().join(".agents/skills");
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
    runner.env.extend([
        (
            "AGENT_RUNTIME_CACHE".to_owned(),
            dir.path().join("cache").display().to_string(),
        ),
        (
            "FAKE_CARGO_LOG".to_owned(),
            dir.path().join("cargo.log").display().to_string(),
        ),
        ("FAKE_CARGO_EXIT".to_owned(), "1".to_owned()),
    ]);
    let report = effect_report(&runner.op_fleet(&json!({
        "op": "start-controller",
        "controller": pending(runner.state_dir()),
    })));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    let observation = &report["intent"]["observation"];
    assert_eq!(observation["note"], "runtime-unbuilt", "{report}");
    assert_eq!(observation["retired"], false);
    assert!(
        observation["fields"]["detail"]
            .as_str()
            .is_some_and(|line| line.starts_with("agent-runtime-setup: build-failed status=1 key=")),
        "the setup's own refusal, its first build's: {report}"
    );
    assert_eq!(server.panes().len(), 1, "nothing opened");
}

/// A controller's start on a computer with no `tmux` refuses `unready`
/// naming its install before it claims: the fleet's record is as it was
/// and no window opens.
#[test]
fn a_controller_start_with_no_tmux_refuses_before_it_claims() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let record = runner.state_dir().join("workflow-state-oversee.json");
    let before = std::fs::read_to_string(&record).unwrap();
    let no_tmux = path_without(&runner.state_dir().join("no-tmux"), &["tmux"]);
    let out = runner.op_fleet_env(
        &json!({
            "op": "start-controller",
            "controller": pending(runner.state_dir()),
        }),
        &[("PATH", &no_tmux)],
    );
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(
        stderr(&out).lines().next(),
        Some("orch-runtime: unready duty=controller program=tmux cause=absent fix=install-tmux")
    );
    assert_eq!(
        std::fs::read_to_string(&record).unwrap(),
        before,
        "the start claimed before it asked"
    );
    assert_eq!(server.panes().len(), 1, "nothing opened");
}

/// A transfer and a stop on a computer with no `tmux` each refuse `unready`
/// naming its install before either claims: the fleet's record is as it
/// was, no job request is written, the row's planted `setsid` launches no
/// job, and the predecessor still runs. A job a broken admission started is
/// ended before the row judges, so the row leaves nothing behind.
#[test]
fn a_transfer_or_a_stop_with_no_tmux_refuses_before_any_job() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let (sleepers, log) = sleeper_world(runner.state_dir());
    let no_tmux = path_without(&runner.state_dir().join("no-tmux"), &["tmux"]);
    runner.env.extend([
        (
            "PATH".to_owned(),
            format!("{}:{no_tmux}", sleepers.display()),
        ),
        ("SETSID_LOG".to_owned(), log.display().to_string()),
        ("AGENT_RUNTIME_JOB_CLAIM_SECS".to_owned(), "1".to_owned()),
    ]);
    let record = runner.state_dir().join("workflow-state-oversee.json");
    let before = std::fs::read_to_string(&record).unwrap();
    for (name, request) in [
        ("transfer", transfer_request(&server, runner.state_dir())),
        ("stop", json!({"op": "stop-controller"})),
    ] {
        let out = runner.op_fleet(&request);
        end_standing_jobs(&runner);
        assert_eq!(out.status.code(), Some(1), "{name}: {}", stderr(&out));
        assert_eq!(
            stderr(&out).lines().next(),
            Some("orch-runtime: unready duty=job program=tmux cause=absent fix=install-tmux"),
            "{name}"
        );
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            before,
            "{name}: claimed before it asked"
        );
        assert!(
            !runner.state_dir().join("intents").exists(),
            "{name}: a job request was written"
        );
        assert_eq!(launches(&log), 0, "{name}: a job was launched");
    }
    assert!(live(predecessor.pid()));
}

/// End every job group the fleet's open intents record as standing.
fn end_standing_jobs(runner: &Runner) {
    let fleet = runner.fleet();
    let standing = fleet["intents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|intent| intent["obligations"]["standing"].as_array())
        .flatten()
        .filter(|o| o["kind"] == "job-group")
        .filter_map(|o| o["pid"].as_u64());
    for pid in standing {
        end_sleeper(pid as u32);
    }
}

/// The table `kendex list` prints for a checkout whose install covers the
/// Claude harness with the turn-end hook.
const CLAUDE_HOOK: &str = "hook Stop::lane-mail-check claude project\n";

/// The `kendex` fixture first on the runner's PATH, its `list` answering
/// `table` at `exit`; the directory it is linked into, its log beside it.
fn register_tools(runner: &mut Runner, table: &str, exit: i32) -> std::path::PathBuf {
    let tools = runner.state_dir().join("register-tools");
    std::fs::create_dir_all(&tools).unwrap();
    let link = tools.join("kendex");
    if std::fs::symlink_metadata(&link).is_err() {
        std::os::unix::fs::symlink(fixtures().join("kendex-register/kendex"), &link).unwrap();
    }
    std::fs::write(tools.join("list.txt"), table).unwrap();
    std::fs::write(tools.join("list.exit"), exit.to_string()).unwrap();
    runner.tools = Some(tools.clone());
    tools
}

/// A fleet of its own on `server`, its install covering Claude.
fn register_runner(server: &Server) -> Runner {
    let mut runner = suite_runner(server, "stub-confirm");
    runner.init_fleet();
    register_tools(&mut runner, CLAUDE_HOOK, 0);
    runner
}

struct HerdrCore {
    root: std::path::PathBuf,
}
impl HerdrCore {
    fn start(root: std::path::PathBuf) -> Self {
        Self::with_shell(root, "#!/bin/sh\nexec sleep 30\n")
    }

    fn with_shell(root: std::path::PathBuf, shell: &str) -> Self {
        let core = Self { root };
        let config = core.root.join("config/herdr-core");
        let guard = core.root.join(".local/bin/agent-terminal-shell");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::create_dir_all(guard.parent().unwrap()).unwrap();
        write_herdr_fixture(&guard, shell);
        std::fs::write(
            config.join("config.toml"),
            format!("shell = {}\n", json!([guard])),
        )
        .unwrap();
        core.run(&["server", "start"]);
        core
    }

    fn hc(&self, args: &[&str]) -> std::process::Output {
        std::process::Command::new("hc")
            .args(args)
            .env("HOME", &self.root)
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("XDG_CACHE_HOME", self.root.join("cache"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_RUNTIME_DIR", &self.root)
            .env("HC_SOCKET", self.root.join("hc.sock"))
            .env_remove("HC_TERMINAL_ID")
            .env_remove("HC_TERMINAL_SOCKET")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .output()
            .unwrap()
    }
    fn run(&self, args: &[&str]) -> std::process::Output {
        let output = self.hc(args);
        assert!(output.status.success(), "{}", stderr(&output));
        output
    }
}
impl Drop for HerdrCore {
    fn drop(&mut self) {
        let _ = self.hc(&["server", "stop"]);
    }
}

fn has_herdr() -> bool {
    std::process::Command::new("hc")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
}

/// A socket at `at` that relays each connection to the Herdr core's socket
/// `core`, and appends `connect` to the log the file `phase` names when it
/// accepts one while that file names a log. A hook reaches the core over its
/// terminal's socket or through `hc connect`, and either connects here.
/// A caller waits on the core's reply, so a connection is accepted before
/// the hook that made it ends.
fn counting_core_relay(at: &Path, core: &Path, phase: &Path) {
    use std::io::Write;
    use std::net::Shutdown;
    use std::os::unix::net::{UnixListener, UnixStream};

    let listener = UnixListener::bind(at).unwrap();
    let (core, phase) = (core.to_owned(), phase.to_owned());
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(client) = client else { return };
            let log = std::fs::read_to_string(&phase).unwrap_or_default();
            if !log.is_empty() {
                std::fs::OpenOptions::new()
                    .append(true)
                    .open(&log)
                    .and_then(|mut log| log.write_all(b"connect\n"))
                    .unwrap();
            }
            let Ok(upstream) = UnixStream::connect(&core) else {
                continue;
            };
            for (mut from, to) in [
                (client.try_clone().unwrap(), upstream.try_clone().unwrap()),
                (upstream, client),
            ] {
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from, &mut &to);
                    let _ = to.shutdown(Shutdown::Write);
                });
            }
        }
    });
}

/// A Herdr core socket at `at` that never answers: each connection's first
/// line, its request, is written to `request`, and the connection stays open
/// until its caller closes it.
fn stalled_core(at: &Path, request: &Path) {
    use std::io::{BufRead, BufReader, Read};
    use std::os::unix::net::UnixListener;

    let listener = UnixListener::bind(at).unwrap();
    let request = request.to_owned();
    std::thread::spawn(move || {
        for caller in listener.incoming() {
            let Ok(caller) = caller else { return };
            let request = request.clone();
            std::thread::spawn(move || {
                let mut caller = BufReader::new(caller);
                let mut line = String::new();
                if caller.read_line(&mut line).is_ok() {
                    std::fs::write(&request, &line).unwrap();
                }
                let _ = caller.read_to_end(&mut Vec::new());
            });
        }
    });
}

fn write_herdr_fixture(path: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;

    std::fs::write(path, script).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_directly_adopted_herdr_controller_cannot_deliver_after_holder_loss() {
    use agent_runtime::launch::shell_quote;
    use agent_runtime::{process, reading::Reading};

    if !has_herdr() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&dir.path().join("tmux"), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let home = runner.state_dir().canonicalize().unwrap();
    let record = agent_runtime::record::fleet_path(&home);
    let input = dir.path().join("adopted-input");
    let recovery = dir.path().join("recovery");
    let recovered_input = dir.path().join("recovered-input");
    let quote = |path: &Path| shell_quote(path.to_str().unwrap());
    let core = HerdrCore::with_shell(
        dir.path().join("hc"),
        &format!(
            "#!/bin/sh\nprintf '%s %s\\n' \"$#\" \"$$\" > {}\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> {}; done\n",
            quote(&recovery),
            quote(&recovered_input),
        ),
    );
    let session = "987f12bd-348b-47dd-af27-640724aa2d60";
    let transcript = plant_claude_session(&home, &home, session);
    let original_transcript = std::fs::read(&transcript).unwrap();
    let claude = dir.path().join("claude");
    write_herdr_fixture(
        &claude,
        &format!(
            "#!/bin/sh\nstty -echo\nprintf '%s\\n' '❯ ' '  ? for shortcuts'\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> {}; done\n",
            quote(&input),
        ),
    );
    let hc_json = |args: &[&str]| serde_json::from_slice::<Value>(&core.run(args).stdout).unwrap();
    let terminal = hc_json(&[
        "run",
        "--json",
        "--bg",
        "--keep",
        "--cwd",
        home.to_str().unwrap(),
        "--",
        claude.to_str().unwrap(),
    ]);
    let address = terminal["address"].as_str().unwrap();
    let command = || {
        let mut command = std::process::Command::new(agent_runtime());
        runner.apply_env(&mut command);
        command.env("HC_SOCKET", core.root.join("hc.sock")).env(
            "AGENT_RUNTIME_HARNESS_BINARIES",
            format!("claude={}", claude.display()),
        );
        command
    };
    let adoption = command()
        .args([
            "controller",
            "adopt",
            "--terminal",
            address,
            "--harness",
            "claude",
            "--cwd",
            home.to_str().unwrap(),
            "--home",
            home.to_str().unwrap(),
            "--session-id",
            session,
            "--record",
        ])
        .arg(&record)
        .output()
        .unwrap();
    assert!(adoption.status.success(), "{}", stderr(&adoption));
    let binding = runner.fleet()["controller"]["herdr"].clone();
    assert_eq!(binding["terminal"]["address"], address);
    let original: process::Identity = serde_json::from_value(binding["original"].clone()).unwrap();
    let holder = hc_json(&["server", "status", "--json"]);
    assert_eq!(holder["core"]["id"], binding["terminal"]["core"]["id"]);
    let pid = u32::try_from(holder["holder"]["pid"].as_u64().unwrap()).unwrap();
    let Reading::Live(holder) = process::identity(pid) else {
        panic!("private holder ended")
    };
    assert!(
        process::table()
            .unwrap()
            .iter()
            .any(|proc| proc.pid == original.pid && proc.ppid == pid)
    );
    let delivery = |line: &str| {
        let mut command = command();
        command
            .args([
                "deliver",
                "--controller-generation",
                "1",
                "--bound-secs",
                "5",
                "--line",
                line,
                "--controller-record",
            ])
            .arg(&record);
        command
    };
    let pending = "the adopted program accepts input before its holder ends";
    let child = delivery(pending)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    wait_until(
        "the original adopted program accepted input",
        SETTLE,
        || std::fs::read_to_string(&input).is_ok_and(|text| text.trim() == pending),
    );
    assert!(matches!(process::still_runs(&holder), Reading::Live(_)));
    assert!(matches!(process::still_runs(&original), Reading::Live(_)));
    assert!(
        std::process::Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    wait_until("the recorded terminal reports holder loss", SETTLE, || {
        let detail = hc_json(&["get", "--json", address]);
        detail["reason"] == "holder_lost" && detail["pid"].is_null()
    });
    let answer = child.wait_with_output().unwrap();
    let answer: Value = serde_json::from_slice(&answer.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", stderr(&answer)));
    assert_eq!(answer["result"]["delivery"], "unconfirmed", "{answer}");
    assert_eq!(answer["result"]["cause"], "pane-gone", "{answer}");

    core.run(&["server", "restart", "--json"]);
    let guard = core.root.join(".local/bin/agent-terminal-shell");
    wait_until(
        "the exact address relaunched only the recovery guard",
        SETTLE,
        || {
            let detail = hc_json(&["get", "--json", address]);
            detail["argv"] == json!([guard])
                && detail["pid"].as_u64().is_some_and(|pid| {
                    std::fs::read_to_string(&recovery)
                        .is_ok_and(|line| line.trim() == format!("0 {pid}"))
                })
        },
    );
    let refused = delivery("fresh input cannot reach the recovery guard")
        .output()
        .unwrap();
    let answer: Value = serde_json::from_slice(&refused.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", stderr(&refused)));
    assert_eq!(answer["refusal"]["key"], "hc-program-mismatch", "{answer}");
    assert_eq!(runner.fleet()["controller"]["herdr"], binding);
    assert_eq!(std::fs::read(&transcript).unwrap(), original_transcript);
    assert!(!recovered_input.exists());
}

#[test]
fn herdr_registration_and_turn_end_bind_only_the_callers_native_session() {
    if !has_herdr() {
        return;
    }
    for start_row_first in [true, false] {
        let parent = tempfile::tempdir().unwrap();
        let server = Server::start(parent.path(), "fleet");
        let runner = register_runner(&server);
        let project = runner.state_dir().canonicalize().unwrap();
        let hooks = project.join(".claude/hooks");
        let dir = project.join("tmp/lane-mail/overseer");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let core = HerdrCore::start(parent.path().join("hc"));

        let harness = project.join("claude");
        let registration = project.join("registration.json");
        let fleet = project.join("workflow-state-oversee.json");
        let gate = project.join("run-heal");
        let turn_reply = project.join("turn-stderr");
        let finished = project.join("turn-finished");
        let halt_connects = project.join("halt-connects");
        let deliver_connects = project.join("deliver-connects");
        let relay = parent.path().join("relay.sock");
        let relay_phase = parent.path().join("relay-phase");
        counting_core_relay(&relay, &core.root.join("hc.sock"), &relay_phase);
        let mail = project.join("mail-fixture");
        let mail_seen = project.join("mail-peeked");
        write_herdr_fixture(
            &mail,
            &format!(
                "#!/bin/sh\n[ \"$1\" = inbox ] || exit 1\nprintf '%s\\n' \"$*\" > '{}'\nprintf 'count=0 first=none\\n'\n",
                mail_seen.display()
            ),
        );
        std::fs::write(dir.join("to-lane.jsonl"), "").unwrap();
        let watch = start_row_first.then(Owned::sleep);
        if let Some(watch) = &watch {
            use orch_runtime::watch::claim;
            let paths = claim::Paths::of(&fleet).unwrap();
            let agent_runtime::reading::Reading::Live(identity) =
                agent_runtime::process::identity(watch.pid())
            else {
                panic!("watch fixture did not start");
            };
            assert_eq!(
                claim::write(
                    &paths,
                    &claim::Record {
                        identity: &identity,
                        pane: "",
                        origin: "fixture",
                        script: "fixture",
                        cwd: project.to_str().unwrap(),
                        cleanup: None,
                    }
                )
                .unwrap(),
                claim::Written::Claimed
            );
        }
        let hook_payload = project.join("hook.json");
        std::fs::write(
            &hook_payload,
            json!({"session_id":"native-herdr","cwd":project}).to_string(),
        )
        .unwrap();
        if start_row_first {
            let mut row = isolated();
            runner.apply_env(&mut row);
            let output = row
                .env(agent_runtime::host::HERDR_TERMINAL_VAR, "managed-core/t7")
                .env("HC_SOCKET", "/dev/null/herdr.sock")
                .env("CLAUDE_PROJECT_DIR", &project)
                .current_dir(&project)
                .args([
                    "turn-end",
                    "--hook-dir",
                    hooks.to_str().unwrap(),
                    "row",
                    "SessionStart",
                ])
                .stdin(std::fs::File::open(&hook_payload).unwrap())
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", stderr(&output));
            let rows =
                agent_runtime::rows::managed_herdr_session_file(&dir, "managed-core/t7").unwrap();
            assert!(matches!(
                agent_runtime::rows::start_row(&rows),
                agent_runtime::reading::Reading::Live(row) if row.session_id.as_deref() == Some("native-herdr")
            ));
            assert!(runner.fleet()["controller"].is_null());
        }
        let stale_tmux = if start_row_first {
            let departed = Server::start(parent.path(), "departed");
            let selectors = format!(
                "export TMUX='{},{},0' TMUX_PANE='{}'",
                departed.socket.display(),
                departed.pid,
                departed.panes()[0],
            );
            drop(departed);
            selectors
        } else {
            String::new()
        };
        let orch = binary();
        let shell = |path: &Path| format!("'{}'", path.display());
        let script = format!(
            "#!/bin/bash\n{stale_tmux}\nexport HC_SOCKET={relay} HC_TERMINAL_SOCKET={relay}\nexport ORCH_STATE_DIR={project}\nexport CLAUDE_CONFIG_DIR={home}\nexport CLAUDE_PROJECT_DIR={project}\nexport AGENT_RUNTIME_HARNESS_BINARIES=claude={harness}\nexport LANE_MAIL_CLI={mail}\nrow() {{ {orch} turn-end --hook-dir {hook_dir} row SessionStart <{payload}; }}\n{first}\n{orch} register --fleet >{registration}\nwhile [ ! -f {gate} ]; do sleep 0.02; done\n{orch} turn-end --hook-dir {hook_dir} <{payload} 2>{turn_reply}\nprobe() {{ : >\"$2\"; printf '%s' \"$2\" >{relay_phase}; {orch} turn-end --hook-dir {hook_dir} \"$1\" <{payload}; : >{relay_phase}; }}\nprobe halt {halt_connects}\nprobe deliver {deliver_connects}\n: >{finished}\nexec sleep 30\n",
            project = shell(&project),
            home = shell(&project.join("home")),
            harness = shell(&harness),
            orch = shell(&orch),
            hook_dir = shell(&hooks),
            payload = shell(&hook_payload),
            first = if start_row_first { "row" } else { ":" },
            registration = shell(&registration),
            gate = shell(&gate),
            mail = shell(&mail),
            turn_reply = shell(&turn_reply),
            finished = shell(&finished),
            relay = shell(&relay),
            relay_phase = shell(&relay_phase),
            halt_connects = shell(&halt_connects),
            deliver_connects = shell(&deliver_connects),
        );
        write_herdr_fixture(&harness, &script);
        let out = core.run(&[
            "run",
            "--json",
            "--bg",
            "--cwd",
            project.to_str().unwrap(),
            "--",
            "/usr/bin/env",
            &format!("CLAUDE_CONFIG_DIR={}", project.join("home").display()),
            harness.to_str().unwrap(),
        ]);
        let terminal: Value = serde_json::from_slice(&out.stdout).unwrap();
        let address = terminal["address"].as_str().unwrap();
        let registered = wait_reply(&registration, Duration::from_secs(10), || {
            stderr(&core.hc(&["read", address]))
        });
        assert_eq!(registered["ok"], true, "{registered}");
        assert_eq!(registered["result"]["terminal"], address);
        let controller = || {
            serde_json::from_slice::<Value>(&std::fs::read(&fleet).unwrap()).unwrap()["controller"]
                .clone()
        };
        let before = controller();
        assert_eq!(
            before["session_id"],
            if start_row_first {
                json!("native-herdr")
            } else {
                Value::Null
            }
        );
        assert_eq!(before["herdr"]["terminal"]["address"], address);
        std::fs::write(&gate, "").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while controller()["session_id"] != "native-herdr" {
            assert!(
                Instant::now() < deadline,
                "native heal absent: {}\n{}",
                controller(),
                String::from_utf8_lossy(&core.run(&["read", address]).stdout)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(controller()["herdr"], before["herdr"]);
        assert_eq!(controller()["generation"], before["generation"]);
        wait_until("the first turn end finished", secs(10), || {
            finished.is_file()
        });
        let connects = |path: &Path| std::fs::read_to_string(path).unwrap().lines().count();
        assert_eq!(
            (connects(&halt_connects), connects(&deliver_connects)),
            (0, 1)
        );
        if watch.is_some() {
            assert!(!mail_seen.exists());
            assert!(
                std::fs::read_to_string(&turn_reply)
                    .unwrap()
                    .contains("wake=unarmed")
            );
        } else {
            assert!(
                std::fs::read_to_string(&mail_seen)
                    .unwrap()
                    .contains("--peek")
            );
        }

        let socket = core.root.join("hc.sock");
        let config = core.root.join("config");
        let state = core.root.join("state");
        let stop = runner.op_fleet_env(
            &json!({"op": "stop-controller"}),
            &[
                ("HC_SOCKET", socket.to_str().unwrap()),
                ("XDG_CONFIG_HOME", config.to_str().unwrap()),
                ("XDG_STATE_HOME", state.to_str().unwrap()),
                ("XDG_RUNTIME_DIR", core.root.to_str().unwrap()),
                ("HOME", core.root.to_str().unwrap()),
            ],
        );
        assert_eq!(
            reply(&stop)["result"]["effect"]["started"],
            "stop-started",
            "{}",
            stderr(&stop)
        );
        let settled = runner.wait_intent_settled("stop-controller:", SETTLE);
        assert_eq!(settled["outcome"], "confirmed", "{settled}");
        assert_eq!(controller()["off"]["generation"], before["generation"]);
    }
}

/// A managed Herdr Claude controller judges its `PostModelSwitch` whether
/// the hook sees Herdr's live terminal selector beside the managed marker,
/// as on an unconfined launch, or the confined marker alone.
#[test]
fn a_managed_herdr_claude_controller_judges_its_model_switch_under_either_selector() {
    if !has_herdr() {
        return;
    }
    for live_selector in [true, false] {
        let parent = tempfile::tempdir().unwrap();
        let server = Server::start(parent.path(), "fleet");
        let runner = register_runner(&server);
        let project = runner.state_dir().canonicalize().unwrap();
        let hooks = project.join(".claude/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::create_dir_all(project.join("tmp/lane-mail/overseer")).unwrap();
        let core = HerdrCore::start(parent.path().join("hc"));
        let harness = project.join("claude");
        let registration = project.join("registration.json");
        let fleet = project.join("workflow-state-oversee.json");
        let marker = project.join("managed-marker");
        let switched = project.join("switch-out");
        let finished = project.join("switch-finished");
        let mail = project.join("mail-fixture");
        write_herdr_fixture(
            &mail,
            "#!/bin/sh\n[ \"$1\" = inbox ] || exit 1\nprintf 'count=0 first=none\\n'\n",
        );
        let turn = project.join("turn.json");
        std::fs::write(
            &turn,
            json!({"session_id": "native-herdr", "cwd": project}).to_string(),
        )
        .unwrap();
        let switch = project.join("switch.json");
        std::fs::write(
            &switch,
            json!({
                "hook_event_name": "PostModelSwitch", "session_id": "native-herdr",
                "to_model": "claude-sonnet-5-5", "cwd": project,
            })
            .to_string(),
        )
        .unwrap();
        let shell = |path: &Path| format!("'{}'", path.display());
        let script = format!(
            "#!/bin/bash\nexport ORCH_STATE_DIR={project}\nexport CLAUDE_CONFIG_DIR={home}\nexport CLAUDE_PROJECT_DIR={project}\nexport AGENT_RUNTIME_HARNESS_BINARIES=claude={harness}\nexport LANE_MAIL_CLI={mail}\n{orch} register --fleet >{registration}\n{orch} turn-end --hook-dir {hooks} <{turn} 2>/dev/null\nwhile [ ! -s {marker} ]; do sleep 0.02; done\nexport {var}=\"$(cat {marker})\"\n{unset}\n{orch} turn-end --hook-dir {hooks} <{switch} >{switched} 2>&1\n: >{finished}\nexec sleep 30\n",
            project = shell(&project),
            home = shell(&project.join("home")),
            harness = shell(&harness),
            mail = shell(&mail),
            orch = shell(&binary()),
            registration = shell(&registration),
            hooks = shell(&hooks),
            turn = shell(&turn),
            marker = shell(&marker),
            var = agent_runtime::host::HERDR_TERMINAL_VAR,
            unset = if live_selector {
                ""
            } else {
                "unset HC_TERMINAL_SOCKET"
            },
            switch = shell(&switch),
            switched = shell(&switched),
            finished = shell(&finished),
        );
        write_herdr_fixture(&harness, &script);
        let out = core.run(&[
            "run",
            "--json",
            "--bg",
            "--cwd",
            project.to_str().unwrap(),
            "--",
            "/usr/bin/env",
            &format!("CLAUDE_CONFIG_DIR={}", project.join("home").display()),
            harness.to_str().unwrap(),
        ]);
        let terminal: Value = serde_json::from_slice(&out.stdout).unwrap();
        let address = terminal["address"].as_str().unwrap();
        let registered = wait_reply(&registration, Duration::from_secs(10), || {
            stderr(&core.hc(&["read", address]))
        });
        assert_eq!(registered["ok"], true, "{registered}");
        let controller = || {
            serde_json::from_slice::<Value>(&std::fs::read(&fleet).unwrap()).unwrap()["controller"]
                .clone()
        };
        wait_until("the native session is healed", secs(10), || {
            controller()["session_id"] == "native-herdr"
        });
        let core_id = controller()["herdr"]["terminal"]["core"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{}", controller()))
            .to_owned();
        std::fs::write(&marker, format!("{core_id}/{address}")).unwrap();
        wait_until("the model switch was judged", secs(10), || {
            finished.is_file()
        });
        let said = std::fs::read_to_string(&switched).unwrap();
        assert!(
            controller()["model_check"].is_object(),
            "live_selector={live_selector}: {said}\n{}",
            controller()
        );
    }
}

/// A registered Copilot foreground exercises the hook with live Herdr proof.
/// The parent bounds each tool hook even if its child never reaches a reply.
#[test]
#[expect(
    clippy::print_stderr,
    reason = "the live Herdr latency check reports both measured hook times"
)]
fn herdr_copilot_overseer_keeps_its_usage_compaction_and_reserve_checks() {
    if !has_herdr() {
        return;
    }
    use std::fs;

    const SESSION: &str = "copilot-herdr";
    const TOOL_REPLY: Duration = Duration::from_secs(4);
    let parent = tempfile::tempdir().unwrap();
    let server = Server::start(parent.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    register_tools(
        &mut runner,
        "hook sessionEnd::lane-mail-check copilot project\n",
        0,
    );
    let project = runner.state_dir().canonicalize().unwrap();
    let hooks = project.join(".github/hooks");
    let mailbox = project.join("tmp/lane-mail/overseer");
    let copilot = project.join("copilot");
    let account = project.join("account");
    let registration = project.join("registration.json");
    let fleet = project.join("workflow-state-oversee.json");
    let probes = project.join("probes");
    let tools = project.join("tools");
    let stalled = probes.join("stall");
    let connected = probes.join("connected");
    let stalled_socket = parent.path().join("stalled.sock");
    let refused_socket = parent.path().join("refused.sock");
    for dir in [&hooks, &mailbox, &probes, &tools, &account] {
        fs::create_dir_all(dir).unwrap();
    }
    let core = HerdrCore::start(parent.path().join("hc"));
    let on_path = |name: &str| {
        std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|path| path.join(name))
            .find(|path| path.is_file())
            .unwrap()
    };
    stalled_core(&stalled_socket, &connected);
    let q = |path: &Path| format!("'{}'", path.display());
    write_herdr_fixture(
        &tools.join("git"),
        &format!(
            r#"#!/bin/sh
if [ -n "${{FIXTURE_SETTINGS_CALLS:-}}" ] && [ "$1" = -C ] &&
    [ "$3" = rev-parse ]; then
  case "$#:${{4:-}}:${{5:-}}" in
    5:--show-toplevel:--git-common-dir) printf '%s\n' roots >>"$FIXTURE_SETTINGS_CALLS" ;;
    4:--show-toplevel:|4:--git-common-dir:) printf '%s\n' "$4" >>"$FIXTURE_SETTINGS_CALLS" ;;
  esac
fi
exec {git} "$@"
"#,
            git = q(&on_path("git")),
        ),
    );
    // A no-mail reply leaves controller holds and their Copilot answers visible.
    let mail = tools.join("lane-mail");
    write_herdr_fixture(&mail, "#!/bin/sh\nprintf 'count=0 first=none\\n'\n");
    write_herdr_fixture(
        &copilot,
        &format!(
            r#"#!/bin/bash
export ORCH_STATE_DIR={project}
export LANE_MAIL_CLI={mail}
export PATH={tools}:"$PATH"
export AGENT_RUNTIME_HARNESS_BINARIES=copilot={copilot}
{orch} --no-private-env register --fleet >{registration}
cd {probes} || exit 1
step=1
while :; do
  while [ ! -f "$step/arm" ]; do sleep 0.02; done
  core=
  case "$(cat {stalled} 2>/dev/null)" in
    refuse) core={refused_socket} ;;
    '') [ -f {stalled} ] && core={stalled_socket} ;;
  esac
  FIXTURE_SETTINGS_CALLS="$PWD/$step/settings-calls" \
    ${{core:+env HC_SOCKET="$core" HC_TERMINAL_SOCKET="$core"}} \
    {orch} --no-private-env turn-end --hook-dir {hooks} "$(cat "$step/arm")" \
    <"$step/input" >"$step/output" 2>"$step/error"
  printf '%s\n' "$?" >"$step/exit"
  mv "$step/exit" "$step/done"
  step=$((step + 1))
done
"#,
            project = q(&project),
            mail = q(&mail),
            tools = q(&tools),
            copilot = q(&copilot),
            orch = q(&binary()),
            registration = q(&registration),
            probes = q(&probes),
            hooks = q(&hooks),
            stalled = q(&stalled),
            stalled_socket = q(&stalled_socket),
            refused_socket = q(&refused_socket),
        ),
    );
    let terminal = core.run(&[
        "run",
        "--json",
        "--bg",
        "--cwd",
        project.to_str().unwrap(),
        "--",
        "/usr/bin/env",
        &format!("COPILOT_HOME={}", account.display()),
        copilot.to_str().unwrap(),
    ]);
    let terminal: Value = serde_json::from_slice(&terminal.stdout).unwrap();
    let address = terminal["address"].as_str().unwrap();
    let registered = wait_reply(&registration, secs(10), || {
        stderr(&core.hc(&["read", address]))
    });
    assert_eq!(registered["ok"], true, "{registered}");
    assert_eq!(registered["result"]["terminal"], address);

    let step = std::cell::Cell::new(0);
    let probe = |arm: &str, extra: Value, bound: Duration| {
        let next = step.get() + 1;
        step.set(next);
        let dir = probes.join(next.to_string());
        fs::create_dir(&dir).unwrap();
        let mut input = json!({"session_id": SESSION, "cwd": project});
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        fs::write(dir.join("input"), input.to_string()).unwrap();
        fs::write(dir.join("ready"), arm).unwrap();
        let start = Instant::now();
        fs::rename(dir.join("ready"), dir.join("arm")).unwrap();
        let done = dir.join("done");
        wait_until(&format!("Herdr Copilot {arm}, probe {next}"), bound, || {
            done.is_file()
        });
        (
            fs::read_to_string(done)
                .unwrap()
                .trim()
                .parse::<u8>()
                .unwrap(),
            fs::read_to_string(dir.join("output")).unwrap(),
            fs::read_to_string(dir.join("error")).unwrap(),
            start.elapsed(),
        )
    };
    let normal = |arm, extra| probe(arm, extra, secs(10));
    let usage = |tokens| {
        normal(
            "usage",
            json!({"current_tokens": tokens, "token_limit": 200_000}),
        )
    };
    assert_eq!(normal("start", json!({})).0, 0);
    let recorded = mailbox.join("context.json");
    let out = usage(130_000);
    assert_eq!(out.0, 0, "{}", out.2);
    let first = fs::read(&recorded).expect("Herdr usage must reach the overseer mailbox");
    let sample: Value = serde_json::from_slice(&first).unwrap();
    let key = sample["pane_key"].as_str().unwrap();
    assert!(key.starts_with("hc-"), "{sample}");
    assert_eq!(sample["session_id"], SESSION);
    assert_eq!(sample["tokens"], 130_000);

    let fleet_bytes = fs::read(&fleet).unwrap();
    let mut unstarted: Value = serde_json::from_slice(&fleet_bytes).unwrap();
    unstarted["controller"]["session_id"] = Value::Null;
    let unstarted = unstarted.to_string();
    fs::write(&fleet, &unstarted).unwrap();
    let launch = || normal("halt", json!({"toolName": "task"}));
    let out = launch();
    assert_eq!(out.0, 2, "{out:?}");
    assert!(
        out.2
            .contains("lane-mail-check: agent-unobserved=task tokens=130000"),
        "{out:?}"
    );
    assert_eq!(
        fs::read_to_string(&fleet).unwrap(),
        unstarted,
        "a Halt healed the controller"
    );
    fs::write(&fleet, "unreadable fleet JSON").unwrap();
    let out = launch();
    assert_eq!(out.0, 2, "{out:?}");
    assert!(
        out.2
            .contains("lane-mail-check: agent-input=controller-binding"),
        "{out:?}"
    );
    assert!(
        out.2
            .contains("lane-mail-check: detached-route=orch-job-runner"),
        "{out:?}"
    );
    assert!(out.2.contains("workflow-state-oversee.json"), "{out:?}");
    assert_eq!(normal("halt", json!({"toolName": "read_agent"})).0, 0);
    let out = usage(99_000);
    assert_eq!(out.0, 2, "{out:?}");
    assert!(
        out.2
            .contains("lane-mail-check: controller-unjudged=status"),
        "{out:?}"
    );
    assert_eq!(fs::read(&recorded).unwrap(), first);
    let out = normal("stop", json!({}));
    assert_eq!((out.0, out.1.as_str()), (0, ""), "{out:?}");
    assert!(
        out.2
            .contains("lane-mail-check: controller-unjudged=status"),
        "{out:?}"
    );
    fs::write(&fleet, &fleet_bytes).unwrap();

    let out = usage(180_000);
    assert_eq!(out.0, 0, "{out:?}");
    let call = || probe("deliver", json!({"toolName": "view"}), TOOL_REPLY);
    let out = call();
    assert_eq!(out.0, 0, "{out:?}");
    assert!(out.1.contains("lane-mail-check: context=180000"), "{out:?}");
    let reached_settings = probes.join(step.get().to_string()).join("settings-calls");
    let out = normal("stop", json!({}));
    let decision: Value = serde_json::from_str(&out.1).unwrap_or_default();
    assert_eq!(decision["decision"], "block", "{out:?}");
    assert!(
        decision["reason"]
            .as_str()
            .unwrap()
            .starts_with("lane-mail-check: context=180000\n"),
        "{out:?}"
    );
    // The independent compaction case below starts with a fresh told record.
    fs::remove_file(mailbox.join("handoff-told")).unwrap();
    assert_eq!(
        fs::read_to_string(reached_settings).unwrap(),
        "roots\n",
        "a finished tool call reloads its binding's settings"
    );
    let measured = fs::read(&recorded).unwrap();
    let stale_key = format!("hc-{}", "0".repeat(64));
    assert_ne!(key, stale_key);
    let mut stale_measurement: Value = serde_json::from_slice(&measured).unwrap();
    stale_measurement["pane_key"] = json!(stale_key);
    fs::write(&recorded, stale_measurement.to_string()).unwrap();
    let out = call();
    assert_eq!(out.0, 0, "{out:?}");
    assert!(
        !out.1.contains("lane-mail-check: context=180000"),
        "{out:?}"
    );
    fs::write(&recorded, &measured).unwrap();
    let pending = core
        .root
        .join(".cache/lane-mail/copilot-usage")
        .join(SESSION);
    fs::create_dir_all(pending.parent().unwrap()).unwrap();
    fs::write(&pending, "").unwrap();
    let out = call();
    assert_eq!((out.0, out.1.as_str()), (0, ""), "{out:?}");
    assert!(out.3 < TOOL_REPLY, "pending context hook took {:?}", out.3);
    eprintln!("pending context hook took {:?}", out.3);
    assert_eq!(fs::read(&recorded).unwrap(), measured);
    assert_eq!(
        fs::read_to_string(probes.join(step.get().to_string()).join("settings-calls")).unwrap(),
        "roots\n",
        "a pending reading reloads its binding's settings"
    );
    fs::remove_file(&pending).unwrap();
    fs::write(&stalled, "").unwrap();
    let out = call();
    assert_eq!(out.0, 0, "{out:?}");
    assert!(out.3 < TOOL_REPLY, "stalled identity hook took {:?}", out.3);
    eprintln!("stalled identity hook took {:?}", out.3);
    assert!(
        fs::read_to_string(&connected)
            .unwrap()
            .contains("\"method\":\"hello\"")
    );
    assert!(
        out.2.contains("lane-mail-check: controller-unjudged=herdr"),
        "{out:?}"
    );
    assert_eq!(fs::read(&recorded).unwrap(), measured);
    fs::remove_file(&stalled).unwrap();

    // An inherited address and the same native id from outside the foreground
    // are insufficient even though the core and its recorded program are live.
    let payload = project.join("outside-usage.json");
    fs::write(
        &payload,
        json!({
            "session_id": SESSION, "cwd": project, "current_tokens": 1, "token_limit": 200_000
        })
        .to_string(),
    )
    .unwrap();
    let outside = |arm| {
        isolated()
            .env("HOME", &core.root)
            .env("XDG_CONFIG_HOME", core.root.join("config"))
            .env("XDG_DATA_HOME", core.root.join("data"))
            .env("XDG_CACHE_HOME", core.root.join("cache"))
            .env("XDG_STATE_HOME", core.root.join("state"))
            .env("XDG_RUNTIME_DIR", &core.root)
            .env("HC_SOCKET", core.root.join("hc.sock"))
            .env("HC_TERMINAL_SOCKET", core.root.join("hc.sock"))
            .env("HC_TERMINAL_ID", address)
            .env("ORCH_STATE_DIR", &project)
            .env("COPILOT_HOME", &account)
            .env(
                "AGENT_RUNTIME_HARNESS_BINARIES",
                format!("copilot={}", copilot.display()),
            )
            .current_dir(&project)
            .args(["turn-end", "--hook-dir", hooks.to_str().unwrap(), arm])
            .stdin(fs::File::open(&payload).unwrap())
            .output()
            .unwrap()
    };
    let out = outside("usage");
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("hc-caller-unproved"),
        "{}",
        stderr(&out)
    );
    let out = outside("stop");
    assert!(out.status.success() && out.stdout.is_empty(), "{out:?}");
    assert!(
        stderr(&out).contains("lane-mail-check: controller-unjudged=herdr"),
        "{out:?}"
    );
    assert!(stderr(&out).contains("hc-caller-unproved"), "{out:?}");
    assert_eq!(fs::read(&recorded).unwrap(), measured);

    assert_eq!(usage(130_000).0, 0);
    let lead = core
        .root
        .join(".cache/lane-mail/copilot-leads")
        .join(SESSION);
    let lead_bytes = fs::read(&lead).unwrap();
    fs::remove_file(&lead).unwrap();
    let out = launch();
    assert_eq!(out.0, 2, "{out:?}");
    assert!(
        out.2
            .contains("lane-mail-check: agent-unobserved=task tokens=130000"),
        "{out:?}"
    );
    fs::write(&fleet, "unreadable fleet JSON").unwrap();
    let out = launch();
    assert_eq!(out.0, 2, "{out:?}");
    assert!(
        out.2
            .contains("lane-mail-check: agent-input=controller-binding"),
        "{out:?}"
    );
    assert_eq!(normal("halt", json!({"toolName": "read_agent"})).0, 0);
    let row_payload = project.join("paneless-row.json");
    fs::write(
        &row_payload,
        json!({"session_id": SESSION, "cwd": project}).to_string(),
    )
    .unwrap();
    let row = isolated()
        .env("TMUX", format!("{},0,0", server.socket.display()))
        .env("ORCH_STATE_DIR", &project)
        .current_dir(&project)
        .args([
            "turn-end",
            "--hook-dir",
            hooks.to_str().unwrap(),
            "row",
            "SessionStart",
        ])
        .stdin(fs::File::open(row_payload).unwrap())
        .output()
        .unwrap();
    assert!(row.status.success(), "{}", stderr(&row));
    assert!(
        stderr(&row).contains("lane-mail-check: rows-unwritten="),
        "{}",
        stderr(&row)
    );
    assert!(
        stderr(&row).contains("workflow-state-oversee.json"),
        "{}",
        stderr(&row)
    );
    fs::write(&fleet, &fleet_bytes).unwrap();
    fs::write(&lead, lead_bytes).unwrap();

    let out = normal("compact", json!({"trigger": "auto"}));
    assert_eq!(out.0, 0, "{out:?}");
    let flag_path = mailbox.join("compaction.json");
    let flag: Value = serde_json::from_slice(&fs::read(&flag_path).unwrap()).unwrap();
    assert_eq!(flag["pane_key"], key);
    assert_eq!(flag["session_id"], SESSION);
    let mut stale_flag = flag.clone();
    stale_flag["pane_key"] = json!(stale_key);
    fs::write(&flag_path, stale_flag.to_string()).unwrap();
    let out = normal("stop", json!({}));
    assert_eq!((out.0, out.1.as_str()), (0, ""), "{out:?}");
    assert!(!out.2.contains("lane-mail-check: compacted="), "{out:?}");
    fs::write(&flag_path, flag.to_string()).unwrap();
    let out = normal("stop", json!({}));
    let decision: Value = serde_json::from_str(&out.1).unwrap_or_default();
    assert_eq!(decision["decision"], "block", "{out:?}");
    let reason = decision["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("lane-mail-check: compacted=auto\n"),
        "{reason}"
    );
    assert!(reason.contains("op --fleet --request-json"), "{reason}");
    assert!(!reason.contains("--predecessor"), "{reason}");

    let wake_settings = project.join("kendex.settings.toml");
    fs::write(
        &wake_settings,
        "[env]\nORCH_WAKE_PROCESS = '^herdr-copilot-fixture-unarmed$'\nORCH_WAKE_START = 'true'\n",
    )
    .unwrap();
    let out = normal("stop", json!({}));
    assert!(out.1.contains("lane-mail-check: wake=unarmed"), "{out:?}");
    let mut handed: Value = serde_json::from_slice(&fleet_bytes).unwrap();
    handed["handoff"] = json!({"session_id": SESSION, "pane_key": key});
    let rows = Path::new(handed["controller"]["session_rows"].as_str().unwrap());
    let before = fs::read_to_string(rows).unwrap();
    fs::write(&fleet, handed.to_string()).unwrap();
    let timestamp = 1_784_000_000_123_u64;
    let out = normal("stop", json!({"timestamp": timestamp}));
    assert_eq!((out.0, out.1.as_str()), (0, ""), "{out:?}");
    assert!(!out.2.contains("lane-mail-check: wake=unarmed"), "{out:?}");
    let after = fs::read_to_string(rows).unwrap();
    let appended = after.strip_prefix(&before).unwrap();
    let row: Value = serde_json::from_str(appended).unwrap();
    assert_eq!(row["event"], "Stop");
    assert_eq!(row["session_id"], SESSION);
    assert_eq!(row["at_ms"], timestamp);
    fs::remove_file(wake_settings).unwrap();

    let reading = fs::read(&recorded).unwrap();
    let mut retired: Value = serde_json::from_slice(&fleet_bytes).unwrap();
    retired["controller"]["off"] = json!({"generation": retired["controller"]["generation"]});
    fs::write(&fleet, retired.to_string()).unwrap();
    assert_eq!(usage(90_000).0, 0);
    assert_eq!(fs::read(&recorded).unwrap(), reading);
    assert_eq!(launch().0, 0);
    let out = normal("stop", json!({}));
    assert_eq!((out.0, out.1.as_str()), (0, ""), "{out:?}");

    fs::write(&stalled, "refuse").unwrap();
    let out = normal("stop", json!({}));
    assert_eq!((out.0, out.1.as_str()), (0, ""), "{out:?}");
    assert!(
        out.2.contains("lane-mail-check: rows-unwritten="),
        "{out:?}"
    );
    assert!(
        out.2.contains("hc-connect") && out.2.contains(refused_socket.to_str().unwrap()),
        "{out:?}"
    );
    assert!(
        !out.2.contains("lane-mail-check: controller-unjudged="),
        "{out:?}"
    );
}

/// `orch-runtime register --fleet ARGS` run as from `pane`.
fn register(
    runner: &Runner,
    pane: &str,
    extra: &[(&str, &str)],
    args: &[&str],
) -> std::process::Output {
    let mut words = vec!["register", "--fleet"];
    words.extend_from_slice(args);
    let mut env = vec![("TMUX_PANE", pane)];
    env.extend_from_slice(extra);
    runner.run_env(&words, &env)
}

/// The rows file the hook keeps for `pane`: under the checkout's overseer
/// mailbox, named for the server and the pane.
fn rows_file(runner: &Runner, server: &Server, pane: &str) -> std::path::PathBuf {
    std::fs::canonicalize(runner.state_dir())
        .unwrap()
        .join("tmp/lane-mail/overseer")
        .join(format!(
            "session-{}-{}.jsonl",
            server.pid,
            pane.trim_start_matches('%')
        ))
}

/// The `SessionStart` row a Claude harness writes for the conversation
/// `session` it opened in `cwd` from `source`.
fn start_said(session: &str, source: &str, cwd: &Path) -> Value {
    json!({"event": "SessionStart", "harness": "claude", "session_id": session,
           "source": source, "cwd": cwd.display().to_string()})
}

/// The Stop row a Claude harness writes for `session` at a turn end that
/// stated the permission `mode`.
fn stop_said(session: &str, mode: &str) -> Value {
    json!({"event": "Stop", "harness": "claude", "session_id": session,
           "permission_mode": mode})
}

/// Append `said` to the pane rows file with the live harness's stamp.
fn append_rows(rows: &Path, pid: u32, said: &[Value]) {
    let agent_runtime::reading::Reading::Live(identity) = agent_runtime::process::identity(pid)
    else {
        panic!("the row writer must be live: {pid}");
    };
    use std::io::Write as _;
    std::fs::create_dir_all(rows.parent().unwrap()).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(rows)
        .unwrap();
    for mut row in said.iter().cloned() {
        row["harness_pid"] = json!(identity.pid);
        row["harness_start"] = json!(identity.start);
        writeln!(file, "{row}").unwrap();
    }
}

/// Append to `rows` a conversation `session` opened in `cwd` from `source`
/// and the permission `mode` its next turn end stated.
fn plant_stated(rows: &Path, pid: u32, session: &str, source: &str, cwd: &Path, mode: &str) {
    append_rows(
        rows,
        pid,
        &[start_said(session, source, cwd), stop_said(session, mode)],
    );
}

#[test]
fn registration_refuses_released_lane_statuses_before_writing_the_controller() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = register_runner(&server);
    let pane = server.open_stub(
        "hand",
        "stub-confirm",
        runner.state_dir(),
        &runner.state_dir().join("pane-home"),
    );
    server.await_composer(&pane);
    let fleet_path = runner.state_dir().join("workflow-state-oversee.json");
    let mut fleet = runner.fleet();

    for status in ["closed", "handed-off", "canceled"] {
        fleet["lanes"] = json!([
            {"item": "KEN-1", "status": "done"},
            {"item": "KEN-2", "status": status},
        ]);
        runner.write_fleet(&fleet);
        let before = std::fs::read(&fleet_path).unwrap();

        let out = register(&runner, &pane, &[], &[]);

        assert!(
            std::fs::read(&fleet_path).unwrap() == before,
            "registration wrote the fleet with status {status}; controller: {}",
            runner.fleet()["controller"]
        );
        assert_eq!(refusal_key(&out), "released-lane-status");
        let err = stderr(&out);
        for field in [
            "row=lanes/1",
            "item=KEN-2",
            &format!("status={status}"),
            "repair=set-status-done",
        ] {
            assert!(err.split_whitespace().any(|word| word == field), "{err}");
        }
    }

    fleet["lanes"][1]["status"] = json!("done");
    runner.write_fleet(&fleet);
    let out = register(&runner, &pane, &[], &[]);
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
    assert_eq!(runner.fleet()["controller"]["pane"], pane);
}

/// A hand-opened Claude session registers from its own pane: outside a pane
/// it is refused; with no SessionStart row the pane is read, the named
/// fallback said, and its permission recorded unread, since no row states
/// one; the account is always the one the harness process's own
/// environment names, ahead of the caller's and the row's; with the rows its
/// harness wrote, the row's model, directory and conversation and the mode
/// its rows last stated, the
/// record naming this pane keeping its generation, a stale pending and an
/// ended session's exit dropped, and `--account` taken. A failed install
/// inventory is reported unread. A server start that cannot be read writes
/// nothing.
#[test]
fn a_hand_opened_session_registers_from_its_start_row_or_its_pane_and_registering_again_rebinds_it()
{
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = register_runner(&server);
    let tools = runner.tools.clone().unwrap();
    let work = runner.state_dir().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let pane_home = runner.state_dir().join("pane-home");
    let pane = server.open_stub("hand", "stub-confirm", &work, &pane_home);
    server.await_composer(&pane);
    let pane_home = pane_home.display().to_string();
    let caller_home = runner
        .state_dir()
        .join("caller-claude")
        .display()
        .to_string();
    let fleet_file = runner.state_dir().join("workflow-state-oversee.json");

    let out = runner.run_env(&["register", "--fleet"], &[]);
    assert_eq!(refusal_key(&out), "tmux-missing");
    assert_eq!(
        refusal_key(&register(&runner, "fleet:0", &[], &[])),
        "pane-invalid"
    );
    assert_eq!(
        refusal_key(&register(&runner, "%999", &[], &[])),
        "pane-gone"
    );
    assert_eq!(runner.fleet()["controller"], Value::Null, "nothing written");

    let rows = rows_file(&runner, &server, &pane);
    let fallbacks = [
        ("absent", "no-start-row", "rows-unrecorded"),
        ("legacy", "start-row-unowned", "rows-owner-unread"),
        ("reused pid", "start-row-unowned", "rows-unrecorded"),
    ];
    for (case, cause, unread) in fallbacks {
        if case != "absent" {
            let mut stale = start_said("previous", "resume", Path::new("/previous"));
            stale["model"] = json!("claude-fable-5-1");
            let mut stop = stop_said("previous", "bypassPermissions");
            if case == "reused pid" {
                for row in [&mut stale, &mut stop] {
                    row["harness_pid"] = json!(server.pane_pid(&pane));
                    row["harness_start"] = json!("ticks:1");
                }
            }
            std::fs::write(&rows, format!("{stale}\n{stop}\n")).unwrap();
        }
        let out = register(&runner, &pane, &[("CLAUDE_CONFIG_DIR", &caller_home)], &[]);
        let answer = reply(&out);
        assert_eq!(answer["ok"], true, "{case}: {answer} {}", stderr(&out));
        assert_eq!(
            answer["result"]["notices"],
            json!([format!("identity-fallback session={pane} cause={cause}")])
        );
        assert_eq!(answer["result"]["adopted"]["report"]["generation"], 1);
        assert_eq!(
            answer["result"]["adopted"]["report"]["notices"],
            json!([format!("permission-unread pane={pane} cause={unread}")]),
            "{case}: {answer}"
        );
        let record = runner.fleet()["controller"].clone();
        assert_eq!(record["permission_unread"], unread, "{case}: {record}");
        assert_eq!(record["model"], Value::Null, "{case}: {record}");
        assert_eq!(record["session_id"], Value::Null, "{case}: {record}");
        assert_eq!(
            record["cwd"],
            std::fs::canonicalize(&work).unwrap().display().to_string(),
            "{case}: {record}"
        );
    }
    let record = runner.fleet()["controller"].clone();
    let project = std::fs::canonicalize(runner.state_dir()).unwrap();
    assert_eq!(record["harness"], "claude");
    // The account the harness process runs under, not the caller's own.
    assert_eq!(record["account"], pane_home.as_str());
    assert_eq!(record["home"], pane_home.as_str());
    assert_eq!(record["permission"], Value::Null, "{record}");
    assert_eq!(record["effort"], Value::Null);
    assert_eq!(record["session_rows"], rows.display().to_string());
    assert_eq!(record["server_socket"], server.socket.display().to_string());
    assert_eq!(record["harness_pid"], server.pane_pid(&pane));
    let log = std::fs::read_to_string(tools.join("kendex.log")).unwrap();
    assert!(
        log.contains(&format!("list --harness claude cwd={}", project.display())),
        "{log}"
    );

    std::fs::create_dir_all(rows.parent().unwrap()).unwrap();
    let stated = runner
        .state_dir()
        .join("stated-account")
        .display()
        .to_string();
    let start = json!({
        "event": "SessionStart",
        "harness": "claude",
        "session_id": "after-resume",
        "source": "resume",
        "account": stated,
        "model": "claude-fable-5-1",
        "cwd": "/elsewhere",
    });
    append_rows(
        &rows,
        server.pane_pid(&pane),
        &[start, stop_said("after-resume", "plan")],
    );
    let mut fleet = runner.fleet();
    fleet["controller"]["session_id"] = json!("before-resume");
    fleet["controller"]["pending"] = json!({"harness": "claude"});
    fleet["controller"]["exit"] = json!({"status": 0});
    runner.write_fleet(&fleet);
    let out = register(&runner, &pane, &[("CLAUDE_CONFIG_DIR", &caller_home)], &[]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{answer} {}", stderr(&out));
    assert_eq!(answer["result"]["notices"], json!([]));
    assert_eq!(answer["result"]["adopted"]["report"]["healed"], true);
    let record = runner.fleet()["controller"].clone();
    assert_eq!(record["generation"], 1);
    assert_eq!(
        record["account"],
        pane_home.as_str(),
        "the process's environment ahead of the row's {stated}"
    );
    assert_eq!(record["model"], "claude-fable-5-1");
    assert_eq!(record["cwd"], "/elsewhere");
    assert_eq!(
        record["session_id"], "after-resume",
        "the start row's binding"
    );
    assert_eq!(record["permission"], "native", "{record}");
    assert_eq!(
        record["extra_args"],
        json!(["--permission-mode", "plan"]),
        "{record}"
    );
    assert!(record.get("permission_unread").is_none(), "{record}");
    assert!(
        record.get("pending").is_none() && record.get("exit").is_none(),
        "{record}"
    );
    let log = std::fs::read_to_string(tools.join("kendex.log")).unwrap();
    assert_eq!(
        log.matches(&format!("cwd={}", project.display())).count(),
        fallbacks.len() + 1,
        "the checkout's install is asked, never the row's directory: {log}"
    );

    let named = runner
        .state_dir()
        .join("named-account")
        .display()
        .to_string();
    let out = register(&runner, &pane, &[], &["--account", &named]);
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
    let record = runner.fleet()["controller"].clone();
    assert_eq!(record["generation"], 1);
    assert_eq!(record["account"], named.as_str());

    register_tools(&mut runner, "", 1);
    let out = register(&runner, &pane, &[], &[]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(
        answer["result"]["notices"],
        json!(["turn-end-hook=unread harness=claude cause=exit-1"])
    );

    let before = std::fs::read_to_string(&fleet_file).unwrap();
    let real = which_tmux();
    let shim = fixtures().join("tmux-fail");
    let path = tool_path(&[runner.tools.as_deref().unwrap(), shim.as_path()]);
    let out = register(
        &runner,
        &pane,
        &[
            ("PATH", &path),
            ("TMUX_FAIL_VERB", "display-message"),
            ("TMUX_REAL", &real),
        ],
        &[],
    );
    assert_eq!(reply(&out)["ok"], false, "{}", stderr(&out));
    assert_eq!(
        std::fs::read_to_string(&fleet_file).unwrap(),
        before,
        "nothing written"
    );
}

/// A session a launch opened on a server of its own socket, the harness the
/// pane's process itself as the launch's `exec` leaves it, writes its start
/// row through the real installed SessionStart hook under the rows path
/// register reads, and registers from that row with no `identity-fallback`.
#[test]
fn a_session_that_is_its_pane_s_process_writes_its_start_row_and_registers_from_it() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "managed");
    let runner = register_runner(&server);
    let checkout = runner.state_dir();
    install_hook(checkout);
    let hook = checkout.join(".claude/hooks/session-start-row.sh");
    std::fs::copy(
        shipped_scripts().join("../../../hooks/session-start-row.sh"),
        &hook,
    )
    .unwrap();
    let cache = checkout.join("runtime-cache");
    place_built_runtime(&cache);
    std::fs::create_dir_all(checkout.join("tmp/lane-mail/overseer")).unwrap();
    let home = checkout.join("pane-home");
    let registration = checkout.join("nested-registration.json");
    let nested_hook = checkout.join("register-from-pane");
    let unreadable = checkout.join("unreadable-pane.out");
    std::fs::write(
        &nested_hook,
        format!(
            "#!/bin/sh\npayload=$(cat)\nprintf '%s' \"$payload\" | bash '{}' \"$@\" || exit\nPATH='{}':\"$PATH\" '{}' register --fleet > '{}' || exit\nunset HC_TERMINAL_ID HC_TERMINAL_SOCKET\nprintf '%s' \"$payload\" | PATH='{}':\"$PATH\" TMUX_FAIL_VERB=display-message TMUX_REAL='{}' bash '{}' \"$@\" > '{}' 2>&1\nprintf '%s' \"$payload\" | TMUX_PANE=%2147483647 bash '{}' \"$@\" >/dev/null 2>&1 || printf 'departed-pane hook failed\\n'\n",
            hook.display(),
            runner.tools.as_ref().unwrap().display(),
            binary().display(),
            registration.display(),
            fixtures().join("tmux-fail").display(),
            which_tmux(),
            hook.display(),
            unreadable.display(),
            hook.display(),
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&nested_hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let pane = server.open_window(
        "jarvis",
        checkout,
        &format!(
            "exec env HC_TERMINAL_ID=t1 HC_TERMINAL_SOCKET=/dev/null/outer-herdr.sock AGENT_RUNTIME_TERMINAL=outer-core/t1 CLAUDE_CONFIG_DIR={} CLAUDE_PROJECT_DIR={} AGENT_RUNTIME_CACHE={} ORCH_STATE_DIR={} STUB_SESSION_START={} {}",
            home.display(),
            checkout.display(),
            cache.display(),
            checkout.display(),
            nested_hook.display(),
            stub("stub-start-row").display()
        ),
    );
    server.await_composer(&pane);
    let hook_said = std::fs::read_to_string(checkout.join("session-start-row.out")).unwrap();
    assert_eq!(hook_said, "", "the hook says nothing");
    let rows = rows_file(&runner, &server, &pane);
    let text = std::fs::read_to_string(&rows)
        .unwrap_or_else(|e| panic!("the start row at {}: {e}", rows.display()));
    // The departed pane's run writes its row here too: the pane the record
    // binds to its native session is recovered for it.
    let row: Value = serde_json::from_str(text.lines().next().unwrap_or_default()).unwrap();
    assert_eq!(
        [
            &row["event"],
            &row["harness"],
            &row["session_id"],
            &row["model"]
        ],
        ["SessionStart", "claude", "start-row-1", "claude-fable-5-1"],
        "{row}"
    );

    let answer = wait_reply(&registration, Duration::from_secs(10), || {
        String::from_utf8_lossy(&tmux(&server.socket, &["capture-pane", "-p", "-t", &pane]).stdout)
            .into_owned()
    });
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["result"]["notices"], json!([]), "{answer}");
    let outer_rows = agent_runtime::rows::managed_herdr_session_file(
        &checkout.join("tmp/lane-mail/overseer"),
        "outer-core/t1",
    )
    .unwrap();
    assert!(
        !outer_rows.exists(),
        "an unreadable or departed pane wrote the outer Herdr row"
    );
    let notice = std::fs::read_to_string(&unreadable).unwrap();
    assert!(notice.contains("rows-unwritten"), "{notice}");
    assert!(
        notice.contains("tmux-fail: refused verb=display-message"),
        "{notice}"
    );
    let record = runner.fleet()["controller"].clone();
    assert_eq!(record["session_rows"], rows.display().to_string());
    assert_eq!(record["model"], "claude-fable-5-1", "{record}");
    // The conversation the start row names, under the mode it states.
    assert_eq!(record["session_id"], "start-row-1", "{record}");
    assert_eq!(record["permission"], "native", "{record}");
    assert_eq!(
        record["extra_args"],
        json!(["--permission-mode", "default"]),
        "{record}"
    );
    assert!(record.get("permission_unread").is_none(), "{record}");
}

/// A Claude session a person started by hand, with no permission word on
/// its command line, whose turn end stated the full bypass it runs under,
/// registers in that bypass and is handed to Copilot under it, with neither
/// `AGENT_RUNTIME_LAUNCH_PERMISSION` nor `JARVIS_UNATTENDED_HARNESSES` set.
/// Registered before any turn end stated a mode, its permission is unread:
/// the successor, the model recovery and the provider move are refused on
/// that cause, while a provider stop inside its patience is resumed in the
/// same process.
#[test]
fn a_hand_started_claude_stating_bypass_is_handed_to_copilot_with_no_permission_setting() {
    const COPILOT: &str = "copilot:claude-opus-5.5:high";
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = register_runner(&server);
    let mut world = MarksWorld::new();
    let reset = agent_runtime::clock::iso_utc(now_secs() + 20 * 86_400);
    world.plant(
        None,
        &[
            json!({"alias": "ecopilot", "harness": "copilot", "config_dir": "/home/me/.ecopilot",
                "measured_through": "local", "status": "ok", "plan": "business",
                "monthly_pct": 10, "resets": {"monthly": &reset[..10]}}),
            measured_account("eclaude", 20),
        ],
    );
    let home = world.dir("eclaude");
    let work = runner.state_dir().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let work = std::fs::canonicalize(&work).unwrap();
    let pane = server.open_window(
        "hand",
        &work,
        &format!(
            "exec env CLAUDE_CONFIG_DIR={home} {}",
            stub("stub-confirm").display()
        ),
    );
    server.await_composer(&pane);
    let rows = rows_file(&runner, &server, &pane);
    let session = "429345ac-12a0-4605-960f-fded4d831d76";
    append_rows(
        &rows,
        server.pane_pid(&pane),
        &[start_said(session, "startup", &work)],
    );
    let fleet = world.path().join(agent_runtime::record::FLEET_FILE_NAME);
    let registered = || {
        let out = register(&runner, &pane, &[], &[]);
        assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
        let record = runner.fleet();
        std::fs::write(&fleet, serde_json::to_vec(&record).unwrap()).unwrap();
        record["controller"].clone()
    };
    let in_world = |mut command: std::process::Command| {
        command
            .current_dir(world.path())
            .env("PATH", tool_path(&[&world.path().join("bin")]));
        for (key, value) in &world.env {
            command.env(key, value);
        }
        command
            .env("AGENT_RUNTIME_CONTROLLER_PREFERENCE", COPILOT)
            .env_remove("AGENT_RUNTIME_LAUNCH_PERMISSION")
            .env_remove("JARVIS_UNATTENDED_HARNESSES")
            .output()
            .unwrap()
    };
    let work_word = work.display().to_string();
    let successor = |extra: &[&str]| {
        let mut command = isolated();
        command
            .args([
                "successor",
                "--fleet",
                "--cwd",
                &work_word,
                "--predecessor",
                &pane,
            ])
            .args(extra);
        in_world(command)
    };
    let stop = |succession: &str, extra: &[&str]| {
        let mut command = program(agent_runtime());
        command
            .args(["controller", "successor", "--record"])
            .arg(&fleet)
            .args([
                "--cwd",
                &work_word,
                "--predecessor",
                &pane,
                "--stop",
                "provider",
            ])
            .args(extra)
            .env("AGENT_RUNTIME_CONTROLLER_SUCCESSION", succession);
        in_world(command)
    };

    let unread = registered();
    assert_eq!(unread["permission"], Value::Null, "{unread}");
    assert_eq!(unread["permission_unread"], "mode-unreported", "{unread}");
    let cause = json!(["cause", "mode-unreported"]);
    for (case, out) in [
        ("successor", successor(&[])),
        ("model recovery", successor(&["--recover"])),
    ] {
        let refusal = &reply(&out)["refusal"];
        assert_eq!(
            refusal["key"],
            "permission-unread",
            "{case}: {}",
            stderr(&out)
        );
        assert!(
            refusal["fields"].as_array().unwrap().contains(&cause),
            "{case}: {refusal}"
        );
    }
    let last = now_secs();
    let since = last - agent_runtime::stop::PROVIDER_PATIENCE.as_secs() - 1;
    let (since, last) = (since.to_string(), last.to_string());
    for (case, out, move_due) in [
        ("provider retry", stop("off", &[]), false),
        (
            "provider move",
            stop("on", &["--since", &since, "--last", &last]),
            true,
        ),
    ] {
        let answer = reply(&out);
        assert_eq!(answer["ok"], true, "{case}: {answer} {}", stderr(&out));
        let result = &answer["result"];
        assert_eq!(result["action"]["action"], "resume", "{case}: {result}");
        assert_eq!(result["walk"], Value::Null, "{case}: {result}");
        assert_eq!(result["successor"], Value::Null, "{case}: {result}");
        if move_due {
            assert_eq!(
                result["walk_refused"]["key"], "permission-unread",
                "{result}"
            );
            assert!(
                result["walk_refused"]["fields"]
                    .as_array()
                    .unwrap()
                    .contains(&cause),
                "{result}"
            );
        } else {
            assert!(result.get("walk_refused").is_none(), "{case}: {result}");
        }
    }

    append_rows(
        &rows,
        server.pane_pid(&pane),
        &[stop_said(session, "bypassPermissions")],
    );
    let stated = registered();
    assert_eq!(stated["session_id"], session, "{stated}");
    assert_eq!(stated["permission"], "bypass", "{stated}");
    assert_eq!(stated["extra_args"], json!([]), "{stated}");
    assert!(stated.get("permission_unread").is_none(), "{stated}");
    let out = successor(&[]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{answer} {}", stderr(&out));
    let chosen = &answer["result"]["successor"];
    assert_eq!(chosen["harness"], "copilot", "{answer}");
    assert_eq!(chosen["permission"], "bypass", "{answer}");
    assert_eq!(chosen["account"], json!(world.dir("ecopilot")), "{answer}");
}

/// A session a person started by hand, with its own model, effort and a
/// narrower permission word on its command line and its own config dir in
/// its environment, registers from a start row naming none of them, its
/// harness having stated that narrower mode at a turn end; the next
/// hand-over, composed by the real `successor --recover` from that record
/// alone, launches its successor with the same words on the same account
/// and no bypass word, and the successor takes over with no hand step. A Pi
/// session on a `pi-claude/` model records the Claude seat its model bills
/// as its account and its own root as its home, and its successor launches
/// with each in its own variable.
#[test]
fn a_hand_started_session_records_its_command_line_and_its_next_hand_over_launches_from_it() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-record");
    runner.init_fleet();
    register_tools(&mut runner, CLAUDE_HOOK, 0);
    let work = runner.state_dir().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let work = std::fs::canonicalize(&work).unwrap();
    let account = runner.state_dir().join("hand-account");
    plant_credential(&account);
    let pane = server.open_window(
        "hand",
        &work,
        &format!(
            "exec env CLAUDE_CONFIG_DIR={} {} --model opus --effort high --permission-mode dontAsk",
            account.display(),
            stub("stub-confirm").display()
        ),
    );
    server.await_composer(&pane);
    let pid = server.pane_pid(&pane);
    let rows = rows_file(&runner, &server, &pane);
    plant_stated(&rows, pid, "hand-1", "startup", &work, "dontAsk");
    let out = register(&runner, &pane, &[], &[]);
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
    let record = runner.fleet()["controller"].clone();
    assert_eq!(record["account"], account.display().to_string(), "{record}");
    assert_eq!(record["model"], "opus");
    assert_eq!(record["effort"], "high");
    assert_eq!(record["permission"], "native");
    assert_eq!(
        record["extra_args"],
        json!(["--permission-mode", "dontAsk"])
    );
    // The handoff snapshot the live transfer is admitted on, written by the
    // real verb where the successor's brief names it.
    let body = runner.state_dir().join("handoff-body.md");
    std::fs::write(&body, "## State\nHanded over by hand.\n").unwrap();
    let handoff = work.join("tmp/handoffs/OVERSEER-HANDOFF.md");
    let out = runner.run(&[
        "handoff",
        "--fleet",
        "--body",
        &body.display().to_string(),
        "--handoff",
        &handoff.display().to_string(),
    ]);
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));

    let out = runner.run(&[
        "successor",
        "--fleet",
        "--predecessor",
        &pane,
        "--recover",
        "--cwd",
        &work.display().to_string(),
    ]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{answer} {}", stderr(&out));
    let request = json!({
        "op": "request-transfer",
        "cause": "live",
        "expected": answer["result"]["expected"],
        "successor": answer["result"]["successor"],
    });
    runner.transfer_started(&request);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert!(!live(pid), "the hand-started predecessor was retired");
    let launched = launch_record(&work);
    assert_eq!(
        launched_var(&launched, "CLAUDE_CONFIG_DIR"),
        &json!(account.display().to_string()),
        "{launched}"
    );
    let argv = argv_of(&launched);
    for words in [
        ["--model", "opus"],
        ["--effort", "high"],
        ["--permission-mode", "dontAsk"],
    ] {
        assert!(argv.windows(2).any(|w| w == words), "{words:?} in {argv:?}");
    }
    assert!(
        !argv.iter().any(|a| a == "--dangerously-skip-permissions"),
        "no bypass word under the native posture: {argv:?}"
    );

    let mut runner = register_runner(&server);
    runner.verify = Some(1);
    gated_on_drawn(&mut runner, recorded_line("pi"));
    let root = runner.state_dir().join("pi-root");
    let seat = runner.state_dir().join("claude-seat");
    std::fs::create_dir_all(&root).unwrap();
    pi_root_marked(&root);
    plant_credential(&seat);
    let pi = fixtures().join("stub-record/pi");
    runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!("pi={}", pi.display()),
    ));
    let pane = server.open_window(
        "hand-pi",
        runner.state_dir(),
        &format!(
            "exec env PI_CODING_AGENT_DIR={} CLAUDE_CONFIG_DIR={} {} --model pi-claude/opus",
            root.display(),
            seat.display(),
            pi.display(),
        ),
    );
    await_named(&server, &pane, "pi");
    let out = register(&runner, &pane, &[], &[]);
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
    let record = runner.fleet()["controller"].clone();
    assert_eq!(record["account"], seat.display().to_string(), "{record}");
    assert_eq!(record["home"], root.display().to_string(), "{record}");
    let out = runner.run(&[
        "handoff",
        "--fleet",
        "--body",
        &body.display().to_string(),
        "--handoff",
        &runner
            .state_dir()
            .join("tmp/handoffs/OVERSEER-HANDOFF.md")
            .display()
            .to_string(),
    ]);
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
    let out = runner.run(&[
        "successor",
        "--fleet",
        "--predecessor",
        &pane,
        "--recover",
        "--cwd",
        &runner.state_dir().display().to_string(),
    ]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{answer} {}", stderr(&out));
    // The record the hand start wrote is the predecessor's own.
    launch_record(runner.state_dir());
    std::fs::remove_file(runner.state_dir().join("launch-record.json")).unwrap();
    runner.transfer_started(&json!({
        "op": "request-transfer",
        "cause": "live",
        "expected": answer["result"]["expected"],
        "successor": answer["result"]["successor"],
    }));
    let launched = launch_record(runner.state_dir());
    assert_eq!(
        launched_var(&launched, "CLAUDE_CONFIG_DIR"),
        &json!(seat.display().to_string()),
        "{launched}"
    );
    assert_eq!(
        launched_var(&launched, "PI_CODING_AGENT_DIR"),
        &json!(root.display().to_string()),
        "{launched}"
    );
    runner.wait_intent_settled("request-transfer:", SETTLE);
}

/// A register never takes a record another session may still hold: from a
/// second server whose pane carries the recorded pane's id it is refused
/// while the recorded controller lives, and takes over once that server
/// stopped; a record naming this pane on this server pid at another server
/// start is a gone server's, taken over; a record with no identity whose
/// server cannot be judged is refused unread, the record kept.
#[test]
fn a_register_never_takes_a_record_another_live_or_unjudged_server_may_hold() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let a = Server::start(dir_a.path(), "fleet");
    let b = Server::start(dir_b.path(), "fleet");
    let runner = register_runner(&a);
    let pane_a = a.open_stub(
        "hand",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    let pane_b = b.open_stub(
        "hand",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    a.await_composer(&pane_a);
    b.await_composer(&pane_b);
    assert_eq!(pane_a, pane_b, "both servers hand out the same pane id");
    let on_b = format!("{},0,0", b.socket.display());
    let fleet_file = runner.state_dir().join("workflow-state-oversee.json");
    let out = register(&runner, &pane_a, &[], &[]);
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));

    let before = std::fs::read_to_string(&fleet_file).unwrap();
    assert_eq!(
        refusal_key(&register(&runner, &pane_b, &[("TMUX", &on_b)], &[])),
        "overseer-live"
    );
    assert_eq!(
        std::fs::read_to_string(&fleet_file).unwrap(),
        before,
        "kept"
    );

    drop(a);
    let out = register(&runner, &pane_b, &[("TMUX", &on_b)], &[]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{answer} {}", stderr(&out));
    assert_eq!(answer["result"]["adopted"]["report"]["generation"], 2);
    assert_eq!(runner.fleet()["controller"]["server"], b.pid.to_string());

    let gone = Owned::sleep();
    let (pid, start) = (gone.pid(), gone.start());
    drop(gone);
    let mut fleet = runner.fleet();
    fleet["controller"]["server_start"] = json!(b.start - 5);
    fleet["controller"]["harness_pid"] = json!(pid);
    fleet["controller"]["harness_start"] = json!(start);
    runner.write_fleet(&fleet);
    let out = register(&runner, &pane_b, &[("TMUX", &on_b)], &[]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{answer} {}", stderr(&out));
    assert_eq!(answer["result"]["adopted"]["report"]["healed"], false);
    assert_eq!(answer["result"]["adopted"]["report"]["generation"], 3);

    let unjudged = Owned::sleep();
    let mut fleet = runner.fleet();
    let record = fleet["controller"].as_object_mut().unwrap();
    record.remove("harness_pid");
    record.remove("harness_start");
    record.insert("server".into(), json!(unjudged.pid().to_string()));
    record.insert("server_start".into(), json!(1));
    record.insert(
        "server_socket".into(),
        json!(dir_b.path().join("none.sock").display().to_string()),
    );
    runner.write_fleet(&fleet);
    let before = std::fs::read_to_string(&fleet_file).unwrap();
    assert_eq!(
        refusal_key(&register(&runner, &pane_b, &[("TMUX", &on_b)], &[])),
        "overseer-unreadable"
    );
    assert_eq!(
        std::fs::read_to_string(&fleet_file).unwrap(),
        before,
        "kept"
    );
}

/// Each harness a hand-opened pane runs is read off its foreground, with
/// the account its own home variable names: Codex's account apart from its
/// private `CODEX_HOME`, a Copilot CLI under its `node` launcher on the
/// `COPILOT_HOME` its process runs with (`--account` ahead of it), Pi's
/// root. A Copilot home gets the context reader, said to load at the next
/// start, and its missing hooks said; one whose extensions are off and
/// that runs no status line is said to have no reader and still
/// registered; another harness's missing turn-end hook is said. A pane no
/// harness holds is refused.
#[test]
fn a_register_reads_each_harness_and_its_account_off_its_pane_and_says_what_its_coverage_lacks() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for name in ["codex", "copilot"] {
        named_sleep(&bin, name);
    }
    write_executable(&bin.join("node"), "#!/bin/bash\n\"${0%/*}/copilot\" 600\n");
    let fix = |name: &str| {
        format!("fix=add {name} to [install] harnesses in kendex.toml and run kendex apply")
    };

    let runner = register_runner(&server);
    let account = runner.state_dir().join("codex-account");
    let private = account.join("lane-launch/work-1/home");
    let pane = server.open_window(
        "codex",
        runner.state_dir(),
        &format!(
            "exec env CODEX_HOME={} {} 600",
            private.display(),
            bin.join("codex").display()
        ),
    );
    await_named(&server, &pane, "codex");
    let out = register(&runner, &pane, &[], &[]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{answer} {}", stderr(&out));
    let record = runner.fleet()["controller"].clone();
    assert_eq!(record["harness"], "codex");
    assert_eq!(record["account"], account.display().to_string());
    assert_eq!(record["home"], private.display().to_string());
    assert_eq!(
        answer["result"]["notices"][1],
        format!(
            "turn-end-hook=missing harness=codex exit=0 {}",
            fix("codex")
        )
    );

    let runner = register_runner(&server);
    let copilot_home = runner.state_dir().join("copilot-home");
    std::fs::create_dir_all(&copilot_home).unwrap();
    let caller = runner.state_dir().join("caller-home");
    std::fs::create_dir_all(&caller).unwrap();
    let caller = caller.display().to_string();
    let pane = server.open_window(
        "copilot",
        runner.state_dir(),
        &format!(
            "exec env COPILOT_HOME={} {}",
            copilot_home.display(),
            bin.join("node").display()
        ),
    );
    await_named(&server, &pane, "node");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let out = register(&runner, &pane, &[("HOME", &caller)], &[]);
        if reply(&out)["ok"] == true {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the Copilot child never ran: {}",
            stderr(&out)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let record = runner.fleet()["controller"].clone();
    assert_eq!(record["harness"], "copilot");
    assert_eq!(record["account"], copilot_home.display().to_string());
    assert!(
        copilot_home
            .join("extensions/kendex-lane-context/extension.mjs")
            .is_file()
    );
    let copilot_settings: Value =
        serde_json::from_slice(&std::fs::read(copilot_home.join("settings.json")).unwrap())
            .unwrap();
    assert_eq!(copilot_settings["enabledFeatureFlags"]["EXTENSIONS"], true);
    assert!(copilot_settings.get("screenReader").is_none());
    let named = runner.state_dir().join("named-copilot");
    std::fs::create_dir_all(&named).unwrap();
    std::fs::write(
        named.join("settings.json"),
        r#"{"enabledFeatureFlags": {"EXTENSIONS": false}}"#,
    )
    .unwrap();
    let named = named.display().to_string();
    let out = register(&runner, &pane, &[("HOME", &caller)], &["--account", &named]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{answer} {}", stderr(&out));
    let record = runner.fleet()["controller"].clone();
    assert_eq!(record["account"], named.as_str());
    let notices = answer["result"]["notices"].as_array().unwrap().clone();
    assert!(
        notices[1]
            .as_str()
            .unwrap()
            .starts_with(&format!("context-reader=missing home={named} cause=")),
        "{notices:?}"
    );
    assert!(
        notices[2]
            .as_str()
            .unwrap()
            .starts_with("turn-end-hook=missing harness=copilot reason=unsupported-for-oversee"),
        "{notices:?}"
    );
    std::fs::remove_dir_all(&named).unwrap();
    let out = register(&runner, &pane, &[("HOME", &caller)], &["--account", &named]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(
        answer["result"]["notices"][1],
        format!("context-reader=next-start home={named}")
    );

    // A fleet with no state yet: the register makes it first.
    let runner = register_runner(&server);
    std::fs::remove_file(runner.state_dir().join("workflow-state-oversee.json")).unwrap();
    let root = runner.state_dir().join("pi-root").display().to_string();
    // A model Pi bills to its own root, so the root is the account too.
    let pane = server.open_window(
        "pi",
        runner.state_dir(),
        &format!(
            "exec env PI_CODING_AGENT_DIR={root} {} --model github-copilot/gpt-5",
            fixtures().join("stub-record/pi").display()
        ),
    );
    await_named(&server, &pane, "pi");
    let out = register(&runner, &pane, &[], &[]);
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
    let record = runner.fleet()["controller"].clone();
    assert_eq!(record["harness"], "pi");
    assert_eq!(record["account"], root.as_str());

    let runner = register_runner(&server);
    let idle = server.open_idle("idle", runner.state_dir());
    assert_eq!(
        refusal_key(&register(&runner, &idle, &[], &[])),
        "pane-not-harness"
    );
    assert_eq!(runner.fleet()["controller"], Value::Null, "nothing written");
}

/// Abandoning a waiting runner before retirement completes `failed` only
/// once its stop and its window's close both answered. A pane the host does
/// not answer for is left as it stands and the intent stays open; a window
/// close the host refuses after the runner's stop holds the intent open
/// with the cause. The runner stands at its composer before the reconcile,
/// so the bound is short: it is what an unanswering host is retried for.
#[test]
fn an_abandonment_whose_runner_cannot_be_read_or_closed_holds_the_intent_open() {
    struct Row {
        name: &'static str,
        /// The fixture directory put ahead of `PATH`, and the tmux verbs
        /// its shim refuses where it is the tmux shim.
        tools: &'static str,
        fail_verb: Option<&'static str>,
        runner: &'static str,
        cause_prefix: &'static str,
        pane_stands: bool,
        /// Whether the runner's identity is still an obligation afterwards:
        /// discharged by its own stop, never by the window's close.
        identity_stands: bool,
        /// The stop's grace where the stop's timeout is the answer, so it
        /// times out within the row; a stop that completes keeps the
        /// product's grace, which its answer never waits out.
        grace: Option<&'static str>,
    }
    let rows = [
        Row {
            name: "the pane cannot be read",
            tools: "tmux-fail",
            fail_verb: Some("display-message"),
            runner: "unobservable",
            cause_prefix: "server-unreachable",
            pane_stands: true,
            identity_stands: true,
            grace: None,
        },
        Row {
            name: "the window close is refused",
            tools: "tmux-fail",
            fail_verb: Some("kill-pane"),
            runner: "unsettled",
            cause_prefix: "pane-close:",
            pane_stands: false,
            identity_stands: false,
            grace: None,
        },
        // The runner's stop times out: a `kill` that signals nothing stands
        // in for a process that ignores its signals, and the runner's
        // identity stays on the outcome for the next reconcile.
        Row {
            name: "the runner's stop times out",
            tools: "kill-noop",
            fail_verb: None,
            runner: "unsettled",
            cause_prefix: "stop-timeout:",
            pane_stands: true,
            identity_stands: true,
            grace: Some("1"),
        },
    ];
    for row in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.verify = Some(1);
        runner.init_fleet();
        let predecessor = Owned::sleep();
        let pane = server.open_stub(
            "overseer",
            "stub-confirm",
            runner.state_dir(),
            runner.state_dir(),
        );
        server.await_composer(&pane);
        let runner_pid = server.pane_pid(&pane);
        let mut fleet = runner.fleet();
        fleet["controller"] = overseer_record(
            predecessor.pid(),
            &predecessor.start(),
            &server,
            runner.state_dir(),
        );
        fleet["controller"]["pending"] = pending(runner.state_dir());
        // The runner's identity was read before this process ended: the
        // phase carries it, so the abandonment stops exactly that process
        // and carries it on an unsettled outcome.
        let mut opened = phase("window-opened", &server, &pane, now_ms(), None);
        opened["identity"] = json!({"pid": runner_pid, "start": start_of(runner_pid)});
        fleet["intents"] = json!([transfer_intent(Some(opened), None)]);
        runner.write_fleet(&fleet);
        runner.tools = Some(fixtures().join(row.tools));
        runner.env.push(("TMUX_REAL".to_owned(), which_tmux()));
        if let Some(grace) = row.grace {
            runner
                .env
                .push(("ORCH_LANE_CLOSE_SECS".to_owned(), grace.to_owned()));
        }
        if let Some(verb) = row.fail_verb {
            runner
                .env
                .push(("TMUX_FAIL_VERB".to_owned(), verb.to_owned()));
        }
        let report = runner.reconcile_one();
        assert_eq!(
            report["intent"]["outcome"], "unconfirmed",
            "{}: {report}",
            row.name
        );
        assert_eq!(
            report["intent"]["observation"]["retired"], false,
            "{}",
            row.name
        );
        assert_eq!(
            report["intent"]["observation"]["runner"], row.runner,
            "{}",
            row.name
        );
        let observation = &report["intent"]["observation"];
        let cause = if row.runner == "unsettled" {
            assert_eq!(
                observation["cause"], "abandoned-before-retirement",
                "{report}"
            );
            &observation["cleanup"]["cause"]
        } else {
            &observation["cause"]
        };
        assert!(
            cause
                .as_str()
                .is_some_and(|cause| cause.starts_with(row.cause_prefix)),
            "{}: cause {cause}",
            row.name
        );
        if row.runner == "unsettled" {
            let observation = &report["intent"]["observation"];
            assert_eq!(
                remaining(observation, "pane")["pane"],
                pane,
                "{}: the pane is on the outcome",
                row.name
            );
            let identity = &remaining(observation, "process")["pid"];
            if row.identity_stands {
                assert_eq!(
                    *identity, runner_pid,
                    "{}: the runner identity stands on the outcome",
                    row.name
                );
            } else {
                assert!(
                    identity.is_null(),
                    "{}: the stopped identity is discharged: {observation}",
                    row.name
                );
            }
        }
        let intent = runner.fleet()["intents"][0].clone();
        assert!(
            intent["completed_at"].is_null(),
            "{}: the intent stays open",
            row.name
        );
        assert_eq!(intent["phase"]["phase"], "window-opened", "{}", row.name);
        assert_eq!(
            runner.fleet()["controller"]["pending"],
            pending(runner.state_dir()),
            "{}: the pending stands as requested",
            row.name
        );
        assert!(
            live(predecessor.pid()),
            "{}: the predecessor runs on",
            row.name
        );
        if row.pane_stands {
            assert!(
                server.panes().contains(&pane),
                "{}: the runner's pane stands",
                row.name
            );
            assert!(
                live(runner_pid),
                "{}: the runner was not signalled",
                row.name
            );
        }
        // With the host answering again, the abandonment completes.
        runner.tools = None;
        runner
            .env
            .retain(|(name, _)| name != "TMUX_FAIL_VERB" && name != "ORCH_LANE_CLOSE_SECS");
        let report = runner.reconcile_one();
        assert_eq!(
            report["intent"]["outcome"], "failed",
            "{}: {report}",
            row.name
        );
        assert_eq!(
            report["intent"]["observation"]["note"], "abandoned-before-retirement",
            "{}",
            row.name
        );
        assert!(
            !server.panes().contains(&pane),
            "{}: the runner's window is closed",
            row.name
        );
        assert!(
            live(predecessor.pid()),
            "{}: the predecessor keeps control",
            row.name
        );
    }
}

/// A succession guard reads `state inspect` before it acts: an open
/// transfer is listed, a closed one is not, and an item file lists none.
#[test]
fn inspect_lists_the_open_intents_the_runtime_judges_open() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let mut fleet = runner.fleet();
    let mut closed = transfer_intent(None, None);
    closed["id"] = json!("request-transfer:overseer:2:1-0");
    closed["outcome"] = json!("failed");
    closed["completed_at"] = json!("2026-01-29T15:21:00Z");
    fleet["intents"] = json!([closed, transfer_intent(None, None)]);
    runner.write_fleet(&fleet);
    let out = runner.run(&["state", "inspect", "--fleet"]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{}", stderr(&out));
    let open = answer["result"]["open_intents"].as_array().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0]["id"], "request-transfer:overseer:3:1-1");
    assert_eq!(open[0]["op"], "request-transfer");
    assert_eq!(
        answer["result"]["state"]["intents"]
            .as_array()
            .unwrap()
            .len(),
        2,
        "the raw record keeps both"
    );
}

/// The explicit stop runs as the detached job the succession runs as. The
/// predecessor here is a stub harness in a pane that runs the `op` as a
/// foreground child, as the overseer's shell tool runs an explicit off from
/// its own pane. The op hands the stop to the job and answers
/// `stop-started`; the job lets the op exit, retires the predecessor by its
/// identity, whose exit closes the pane the op asked from, closes the
/// window and records `off`.
#[test]
fn a_self_stop_from_the_predecessors_own_pane_records_off_and_closes_the_pane() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let pane = server.open_stub(
        "overseer",
        "stub-succeed",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    let pid = server.pane_pid(&pane);
    let start = start_of(pid);
    let record = record_on(&server, runner.state_dir(), &pane, Some((pid, &start)));
    plant(&runner, record);
    let request_path = runner.state_dir().join("stop.json");
    std::fs::write(
        &request_path,
        serde_json::to_vec(&json!({"op": "stop-controller"})).unwrap(),
    )
    .unwrap();
    let out = runner.state_dir().join("op.out");
    let err = runner.state_dir().join("op.err");
    let words = runner.env_words();
    let script = runner.state_dir().join("self-stop.sh");
    let quoted: Vec<String> = words.iter().map(|w| format!("'{w}'")).collect();
    std::fs::write(
        &script,
        format!(
            "exec env {} {} --no-private-env --state-dir {} op --fleet --request {} > {} 2> {}\n",
            quoted.join(" "),
            binary().display(),
            runner.state_dir().display(),
            request_path.display(),
            out.display(),
            err.display(),
        ),
    )
    .unwrap();
    server.send_line(&pane, &format!("RUN bash {}", script.display()));
    let answer = wait_reply(&out, secs(30), || {
        format!(
            "op.err {:?}\nscreen {:?}\nfleet {}",
            std::fs::read_to_string(&err),
            String::from_utf8_lossy(
                &tmux(&server.socket, &["capture-pane", "-p", "-t", &pane]).stdout
            ),
            runner.fleet()
        )
    });
    assert_eq!(
        answer["ok"],
        true,
        "{answer}\n{}",
        std::fs::read_to_string(&err).unwrap_or_default()
    );
    let effect = &answer["result"]["effect"];
    assert_eq!(effect["started"], "stop-started", "{effect}");
    let owner = effect["owner"].clone();
    let owner_pid = owner["pid"].as_u64().unwrap() as u32;
    assert_ne!(
        owner_pid,
        effect["handed_from"]["pid"].as_u64().unwrap() as u32,
        "the job, not the op, owns the intent"
    );
    // The job retires the predecessor: the stub ends and its exit closes
    // the pane the op asked from; the job outlives both and records `off`.
    // The job's own waits before the stop are each bounded by the verify
    // bound, so the row waits the settle bound, not a shorter one.
    wait_until("the predecessor stopped", SETTLE, || !live(pid));
    wait_until("the predecessor's pane closed", secs(10), || {
        !server.panes().contains(&pane)
    });
    let intent = runner.wait_intent_settled("stop-controller:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert_eq!(intent["observation"]["retired_by"], "identity");
    // The stub's exit closed its own pane before the window close reached
    // it: the recorded pane read gone on the proven server.
    assert_eq!(intent["observation"]["window"], "pane-gone");
    assert_eq!(intent["owner"], owner, "recorded by the job");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["off"]["generation"], 3, "{overseer}");
    assert!(overseer["off"]["at"].is_string());
    assert_eq!(overseer["generation"], 3);
    assert!(
        !live(effect["handed_from"]["pid"].as_u64().unwrap() as u32),
        "the op that asked is gone with its pane"
    );
    wait_until("the job exited", secs(10), || !live(owner_pid));
}

/// A live stub in a pane the record names on this server with no server
/// start and no identity is unresolved, not absent. A start refuses
/// `predecessor-unproven` and opens nothing; an adoption from another pane
/// refuses the same; a stop names nothing to retire and touches the pane;
/// the stub runs on throughout. The remedy, adoption from the record's own
/// pane, binds the start and heals the record.
#[test]
fn an_unproven_predecessor_is_never_replaced_and_its_pane_never_closed() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let pane = server.open_stub(
        "overseer",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    let pid = server.pane_pid(&pane);
    let mut record = record_on(&server, runner.state_dir(), &pane, None);
    record.as_object_mut().unwrap().remove("server_start");
    plant(&runner, record);
    let panes_before = server.panes();
    let report = effect_report(&runner.op_fleet(&json!({
        "op": "start-controller",
        "controller": pending(runner.state_dir()),
    })));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["note"],
        "predecessor-unproven"
    );
    assert_eq!(
        report["intent"]["observation"]["cause"],
        "server-start-unrecorded"
    );
    assert_eq!(
        server.panes(),
        panes_before,
        "nothing opened, nothing closed"
    );
    assert!(live(pid), "the live stub was never signalled");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["generation"], 3);
    assert_eq!(overseer["pane"], pane);
    // An adoption from another pane: the record is not replaced either.
    let other = server.open_stub(
        "other",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&other);
    let out = adopt(&runner, &other, runner.state_dir(), &[]);
    assert_eq!(adoption_refusal(&out), "predecessor-unproven");
    assert_eq!(
        runner.fleet()["controller"]["pane"],
        pane,
        "nothing written"
    );
    // A stop names nothing to retire and closes nothing.
    let report = effect_report(&runner.op_fleet(&json!({"op": "stop-controller"})));
    let intent = runner.wait_intent_settled("stop-controller:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{report}\n{intent}");
    assert_eq!(intent["observation"]["note"], "identity-missing");
    assert_eq!(intent["observation"]["cause"], "server-start-unrecorded");
    assert!(server.panes().contains(&pane), "the pane stands");
    assert!(live(pid), "the stub runs on");
    assert!(runner.fleet()["controller"].get("off").is_none());
    // Adoption from the record's own pane heals it: the server start bound,
    // the identity read in the pane.
    let answer = reply(&adopt(&runner, &pane, runner.state_dir(), &[]));
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["result"]["healed"], true);
    let healed = runner.fleet()["controller"].clone();
    assert_eq!(healed["server_start"], server.start);
    assert_eq!(healed["harness_pid"], pid);
}

/// The window is a handle the publication settles. With its close refused
/// by the host, the succession stays `unconfirmed` at `identity-read` with
/// the successor live and the brief delivered, nothing published; the host
/// answering again, the reconcile closes the window and publishes.
#[test]
fn a_publication_waits_for_the_predecessors_window_to_read() {
    for login_wall in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let predecessor = Owned::sleep();
        // The record names an idle pane on this server as the predecessor's,
        // with the held child as its identity: the identity stops, the pane
        // stands for the window close.
        let idle = server.open_idle("overseer", runner.state_dir());
        let split = tmux(
            &server.socket,
            &[
                "split-window",
                "-d",
                "-P",
                "-F",
                "#{pane_id} #{pane_pid}",
                "-t",
                &idle,
                "exec /bin/sleep 90",
            ],
        );
        assert!(split.status.success(), "{}", stderr(&split));
        let sibling = String::from_utf8(split.stdout).unwrap();
        let (sibling, pid) = sibling.trim().split_once(' ').unwrap();
        let sibling_identity = agent_runtime::process::Identity {
            pid: pid.parse().unwrap(),
            start: start_of(pid.parse().unwrap()),
        };
        let record = record_on(
            &server,
            runner.state_dir(),
            &idle,
            Some((predecessor.pid(), &predecessor.start())),
        );
        plant(&runner, record.clone());
        let brief = runner.state_dir().join("handoff.md");
        std::fs::write(&brief, "HANDOFF\n").unwrap();
        runner.tools = Some(fixtures().join("tmux-fail"));
        runner.env.push(("TMUX_REAL".to_owned(), which_tmux()));
        runner
            .env
            .push(("TMUX_FAIL_VERB".to_owned(), "kill-pane".to_owned()));
        let mut request = request_for(&record, runner.state_dir(), "live");
        request["brief_file"] = json!(brief.display().to_string());
        runner.transfer_started(&request);
        let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
        assert_eq!(intent["outcome"], "unconfirmed", "{intent}");
        assert_eq!(intent["observation"]["note"], "predecessor-window-unread");
        assert_eq!(intent["observation"]["retired"], true);
        assert!(
            intent["observation"]["cause"]
                .as_str()
                .unwrap_or_default()
                .starts_with("pane-close:"),
            "{intent}"
        );
        // A failed publication consumed nothing: the predecessor's window stands
        // among the held handles, beside the runner's own, which the publication
        // did not take.
        assert!(
            intent["observation"]["remaining"]
                .as_array()
                .is_some_and(|rows| rows
                    .iter()
                    .any(|o| o["kind"] == "pane" && o["pane"] == json!(idle))),
            "{intent}"
        );
        // The runner's own process was not published either: a failed
        // publication consumes nothing.
        assert!(
            intent["obligations"]["standing"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|o| o["kind"] == "process")),
            "the unpublished runner stands: {intent}"
        );
        assert_eq!(intent["phase"]["phase"], "identity-read");
        assert!(!live(predecessor.pid()), "the predecessor was retired");
        assert!(server.panes().contains(&idle), "its window stands unread");
        assert_eq!(
            runner.stub_turns(runner.state_dir(), runner.state_dir()),
            vec!["HANDOFF".to_owned()],
            "the brief was delivered"
        );
        let overseer = runner.fleet()["controller"].clone();
        assert_eq!(overseer["generation"], 3, "nothing published");
        assert!(
            overseer["pending"]["runner"]["pid"].is_u64(),
            "the runner is kept"
        );
        // The host answers again: the reconcile closes the window and publishes.
        runner.tools = None;
        runner.env.retain(|(name, _)| name != "TMUX_FAIL_VERB");
        if login_wall {
            let successor = intent["phase"]["pane"].as_str().unwrap();
            let successor_pid = intent["phase"]["pid"].as_u64().unwrap() as u32;
            let (runner_sibling, runner_sibling_pid) = split_sleep_sibling(&server, successor);
            let tools = dir.path().join("publication-screen");
            let screen = tools.join("capture");
            std::fs::create_dir(&tools).unwrap();
            write_executable(
                &tools.join("tmux"),
                format!(
                    r#"#!/bin/sh
    capture=
    target=
    for arg; do
      case "$arg" in capture-pane) capture=1;; '{successor}') target=1;; esac
    done
    if [ "$capture$target" = 11 ]; then exec cat '{screen}'; fi
    exec '{tmux}' "$@"
    "#,
                    screen = screen.display(),
                    tmux = which_tmux(),
                ),
            );
            runner.tools = Some(tools);
            std::fs::write(&screen, "Do you want to proceed?\n").unwrap();
            let prompt = runner.reconcile_one();
            assert_eq!(prompt["intent"]["outcome"], "unconfirmed", "{prompt}");
            assert_eq!(
                prompt["intent"]["observation"]["cause"], "successor-dialog-open",
                "{prompt}"
            );
            assert!(live(successor_pid));

            std::fs::write(&screen, "Not logged in · Please run /login\n").unwrap();
            let refused = runner.reconcile_one();
            assert_eq!(refused["intent"]["outcome"], "failed", "{refused}");
            assert_eq!(
                refused["intent"]["observation"]["cause"], "auth-wall",
                "{refused}"
            );
            assert_eq!(
                refused["intent"]["observation"]["retired"], true,
                "{refused}"
            );
            let controller = &runner.fleet()["controller"];
            assert_eq!(
                controller["unproved"][0]["account"],
                json!(runner.state_dir()),
                "{refused}"
            );
            assert_eq!(controller["generation"], 3);
            assert!(!server.panes().iter().any(|id| id == successor));
            assert!(!live(successor_pid));
            assert!(server.panes().contains(&idle));
            assert!(server.panes().iter().any(|id| id == sibling));
            assert!(live(sibling_identity.pid));
            assert!(server.panes().contains(&runner_sibling));
            assert!(live(runner_sibling_pid));
            continue;
        }
        let report = runner.reconcile_one();
        assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
        assert_eq!(
            report["intent"]["observation"]["predecessor_window"],
            "closed"
        );
        assert!(
            !server.panes().contains(&idle),
            "the recorded pane is closed"
        );
        assert!(server.panes().iter().any(|id| id == sibling));
        assert_eq!(
            agent_runtime::process::still_runs(&sibling_identity),
            agent_runtime::reading::Reading::Live(sibling_identity),
        );
        let overseer = runner.fleet()["controller"].clone();
        assert_eq!(overseer["generation"], 4);
        let successor = overseer["pane"].as_str().unwrap().to_owned();
        assert_eq!(overseer["harness_pid"], server.pane_pid(&successor));
    }
}

#[test]
fn an_old_open_transfer_remains_visible_but_requires_hand_finish() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let path = agent_runtime::record::fleet_path(runner.state_dir());
    let mut open = transfer_intent(None, None);
    open.as_object_mut().unwrap().remove("obligations");
    let id = open["id"].as_str().unwrap().to_owned();
    let mut closed = open.clone();
    closed["id"] = json!("request-transfer:overseer:2:1-1");
    closed["outcome"] = json!("failed");
    let mut fleet = runner.fleet();
    fleet["intents"] = json!([closed, open]);
    runner.write_fleet(&fleet);
    let before = std::fs::read(&path).unwrap();
    let view = agent_runtime::effects::fleet_view(&path).unwrap();
    assert_eq!(view.intents.len(), 2);
    assert_eq!(view.intents[1].id, id);

    let document = agent_runtime::record::read_document(&path)
        .unwrap()
        .unwrap();
    let error = agent_runtime::journal::find_intent(&path, &document, &id).unwrap_err();
    assert_eq!(error.key(), "unsupported-open-transfer");
    let response = reply(&runner.run(&["reconcile", "--fleet"]));
    assert_eq!(
        response["refusal"]["key"], "unsupported-open-transfer",
        "{response}"
    );
    assert_eq!(
        response["refusal"]["fields"],
        json!([["path", path.display().to_string()], ["intent", id]]),
        "{response}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(live(predecessor.pid()));

    fleet["intents"][1]["outcome"] = json!("failed");
    runner.write_fleet(&fleet);
    let settled = reply(&runner.run(&["reconcile", "--fleet"]));
    assert_eq!(settled["ok"], true, "{settled}");
    assert!(live(predecessor.pid()));
}

#[test]
fn a_fresh_orch_transfer_uses_the_recorded_fleet_socket_over_ambient_reach() {
    let dir = tempfile::tempdir().unwrap();
    let ambient_dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let ambient = Server::start(ambient_dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.server_socket = ambient.socket.clone();
    runner.init_fleet();

    let predecessor = Owned::sleep();
    let predecessor_pane = server.open_idle("predecessor", runner.state_dir());
    let record = record_on(
        &server,
        runner.state_dir(),
        &predecessor_pane,
        Some((predecessor.pid(), &predecessor.start())),
    );
    plant(&runner, record.clone());
    let ambient_panes = ambient.panes();

    let started = runner.transfer_started(&request_for(&record, runner.state_dir(), "live"));
    let settled = runner.wait_intent_settled(started["intent"].as_str().unwrap(), SETTLE);
    assert_eq!(settled["outcome"], "confirmed", "{settled}");
    assert_eq!(
        settled["phase"]["socket"],
        json!(server.socket),
        "{settled}"
    );
    let fleet = runner.fleet();
    let controller = &fleet["controller"];
    assert_eq!(controller["generation"], 4, "{controller}");
    assert_eq!(
        controller["server_socket"],
        json!(server.socket),
        "{controller}"
    );
    let pane = controller["pane"].as_str().unwrap();
    assert_eq!(settled["phase"]["pane"], pane, "{settled}");
    assert!(server.panes().iter().any(|candidate| candidate == pane));
    assert!(!server.panes().contains(&predecessor_pane));
    assert!(!live(predecessor.pid()));
    assert_eq!(ambient.panes(), ambient_panes);
}

#[test]
fn a_fresh_orch_transfer_saves_reach_before_launch_and_replays_before_new_policy() {
    let dir = tempfile::tempdir().unwrap();
    let other_dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let other = Server::start(other_dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-mute");
    runner.verify = Some(30);
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let mut fleet = runner.fleet();
    fleet["controller"]
        .as_object_mut()
        .unwrap()
        .remove("server_socket");
    runner.write_fleet(&fleet);

    let mut request = transfer_request(&server, runner.state_dir());
    let first = reply(&runner.op_fleet(&request));
    let persisted = &first["result"]["persisted"]["report"]["effect"]["intent"];
    let id = persisted["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{first}"));
    assert!(persisted["phase"].is_null(), "{first}");
    let marker = persisted["obligations"]["standing"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == "tmux-transfer")
        .unwrap();
    assert_eq!(
        marker["progress"]["socket"],
        json!(server.socket),
        "{first}",
    );
    let owner = first["result"]["effect"]["owner"]["pid"].as_u64().unwrap() as u32;
    wait_until("the brief was delivered", SETTLE, || {
        runner.fleet()["intents"][0]["phase"]["phase"] == "delivered"
    });
    let _ = std::process::Command::new("kill")
        .args(["-KILL", "--", &format!("-{owner}")])
        .status();
    wait_until("the first job ended", SETTLE, || !live(owner));
    let intent = runner.fleet()["intents"][0].clone();
    let pane = intent["phase"]["pane"].as_str().unwrap();
    let (sibling, sibling_pid) = split_sleep_sibling(&server, pane);

    request["successor"]["harness"] = json!("not-a-harness");
    runner.server_socket = other.socket.clone();
    let wrong_server_before = other.panes();
    let replay =
        || reply(&runner.op_fleet_env(&request, &[("AGENT_RUNTIME_CONTROLLER_SUCCESSION", "off")]));
    let held = replay();
    let held_intent = &held["result"]["effect"]["report"]["intent"];
    assert_eq!(held_intent["id"], id, "{held}");
    assert_eq!(held_intent["outcome"], "unconfirmed", "{held}");
    assert!(
        held_intent["observation"]["brief_wait"]["until_ms"].is_u64(),
        "{held}"
    );
    let mut fleet = runner.fleet();
    fleet["intents"][0]["observation"]["brief_wait"]["until_ms"] = json!(1);
    runner.write_fleet(&fleet);

    let settled = replay();
    let failed = &settled["result"]["effect"]["report"]["intent"];
    assert_eq!(failed["id"], id, "{settled}");
    assert_eq!(failed["outcome"], "failed", "{settled}");
    assert_eq!(
        failed["observation"]["note"], "brief-unconfirmed",
        "{settled}"
    );
    assert!(live(predecessor.pid()));
    assert!(!server.panes().iter().any(|id| id == pane));
    assert!(server.panes().contains(&sibling));
    assert!(live(sibling_pid));
    assert_eq!(other.panes(), wrong_server_before);
}

/// A crash between a job intent's failed outcome write and its send leaves
/// a closed intent whose notice is recorded `owed`. The next reconcile,
/// with no open intent to reconcile, sends that notice once and marks it
/// `sent`; the reconcile after it sends nothing again.
#[test]
fn a_reconcile_sends_the_notice_a_closed_intent_still_owes_once() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let id = "request-transfer:overseer:3:1-1";
    let text =
        format!("orch-runtime: job-launch-failed op=request-transfer intent={id} outcome=failed");
    let mut fleet = runner.fleet();
    fleet["intents"] = json!([{
        "id": id, "op": "request-transfer", "target": "overseer:3", "created_at": "2026-01-29T15:20:00Z",
        "completed_at": "2026-01-29T15:21:00Z", "outcome": "failed",
        "observation": {"retired": false, "note": "job-launch-failed", "cause": "launch-failed status=exited-7"},
        "notice": {"key": "job-launch-failed", "text": text, "owner": "owed"},
        "obligations": {"standing": [], "discharged": [{"obligation": {"kind": "job-sidecar", "record": job_record(&runner, id)}, "by": "launch-failed:7", "role": "job"}], "revision": 2}
    }]);
    runner.write_fleet(&fleet);
    let first = reply(&runner.run(&["reconcile", "--fleet"]));
    assert_eq!(
        first["result"]["reconciled"].as_array().map(Vec::len),
        Some(0),
        "no open intent: {first}"
    );
    let notices = owner_notices(runner.state_dir());
    assert_eq!(
        notices,
        std::slice::from_ref(&text),
        "the owed notice is sent once"
    );
    let intent = runner.fleet()["intents"][0].clone();
    assert_eq!(intent["notice"]["owner"], "sent", "{intent}");
    assert_eq!(intent["notice"]["text"], text);
    assert_eq!(
        intent["outcome"], "failed",
        "the closed intent stays as it was"
    );
    let _ = reply(&runner.run(&["reconcile", "--fleet"]));
    assert_eq!(
        owner_notices(runner.state_dir()),
        [text],
        "a sent notice is never sent again"
    );
}

/// The launcher's record of the intent `id`'s detached job, the address its
/// sidecar obligation records.
fn job_record(runner: &Runner, id: &str) -> String {
    runner
        .state_dir()
        .join("intents")
        .join(format!("{id}.job"))
        .display()
        .to_string()
}

/// A live `request-transfer` on a fleet whose closed intent of an earlier
/// generation still owes its notice sends the notice once, marks it `sent`,
/// and proceeds to its own effect, `transfer-started`; the walk never fails
/// the request it precedes.
#[test]
fn a_live_request_with_an_owed_notice_proceeds() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let id = "request-transfer:overseer:2:1-1";
    let text =
        format!("orch-runtime: job-launch-failed op=request-transfer intent={id} outcome=failed");
    let mut fleet = runner.fleet();
    fleet["intents"] = json!([{
        "id": id, "op": "request-transfer", "target": "overseer:2",
        "created_at": "2026-01-29T15:20:00Z",
        "completed_at": "2026-01-29T15:21:00Z", "outcome": "failed",
        "observation": {"retired": false, "note": "job-launch-failed", "cause": "launch-failed status=exited-7"},
        "notice": {"key": "job-launch-failed", "text": text, "owner": "owed"},
        "obligations": {"standing": [], "discharged": [{"obligation": {"kind": "job-sidecar", "record": job_record(&runner, id)}, "by": "launch-failed:7", "role": "job"}], "revision": 2}
    }]);
    runner.write_fleet(&fleet);
    let request = transfer_request(&server, runner.state_dir());
    let out = runner.op_fleet(&request);
    let answer = reply(&out);
    assert!(
        answer["ok"].as_bool().unwrap_or(false),
        "the request ran its effect: {}",
        stderr(&out)
    );
    assert_eq!(
        answer["result"]["effect"]["started"], "transfer-started",
        "{answer}"
    );
    assert!(
        answer["result"].get("notices_unmarked").is_none(),
        "the mark was written: {answer}"
    );
    assert_eq!(owner_notices(runner.state_dir()), [text], "sent once");
    let closed = runner.fleet()["intents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id)
        .cloned()
        .unwrap();
    assert_eq!(closed["notice"]["owner"], "sent", "{closed}");
    // The job the request handed its effect to settles before the fleet goes.
    runner.wait_intent_settled("request-transfer:overseer:3", SETTLE);
}

/// A detached job's failure is announced once: to the fleet log and to the
/// owner through the mailbox CLI, keyed by its cause;
/// the intent records the announcement, and a repeated reconcile of the same
/// outcome announces nothing again.
#[test]
fn a_job_failure_reaches_the_fleet_log_and_the_owner_once() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-mute");
    runner.verify = Some(2);
    gated_on_drawn(&mut runner, COMPOSER);
    runner.init_fleet();
    let brief = runner.state_dir().join("handoff.md");
    std::fs::write(&brief, "HANDOFF\n").unwrap();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let rows_before = runner.fleet()["fleet_log"].as_array().map_or(0, Vec::len);
    let mut request = transfer_request(&server, runner.state_dir());
    request["brief_file"] = json!(brief.display().to_string());
    runner.transfer_started(&request);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(intent["observation"]["note"], "brief-unconfirmed");
    let id = intent["id"].as_str().unwrap().to_owned();
    let text =
        format!("orch-runtime: brief-unconfirmed op=request-transfer intent={id} outcome=failed");
    assert_eq!(intent["notice"]["key"], "brief-unconfirmed");
    assert_eq!(intent["notice"]["text"], text);
    assert_eq!(intent["notice"]["owner"], "sent");
    let log = runner.fleet()["fleet_log"].as_array().unwrap().clone();
    assert_eq!(log.len(), rows_before + 1, "{log:?}");
    assert_eq!(log.last().unwrap()["kind"], "close");
    assert_eq!(log.last().unwrap()["item"], "overseer");
    assert_eq!(log.last().unwrap()["text"], text);
    assert_eq!(
        owner_notices(runner.state_dir()),
        std::slice::from_ref(&text)
    );
    // A reconcile after the closed outcome announces nothing again.
    let out = runner.run(&["reconcile", "--fleet"]);
    assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
    assert_eq!(runner.fleet()["intents"][0]["notice"]["text"], text);
    assert_eq!(
        runner.fleet()["fleet_log"].as_array().unwrap().len(),
        rows_before + 1
    );
    assert_eq!(owner_notices(runner.state_dir()), [text]);
}

/// The runtime builds the successor's command from the typed launch fields
/// through the one launch builder, which routes the account by the
/// harness's table. A Pi successor on a `pi-claude/` model is launched with
/// Pi's own root in `PI_CODING_AGENT_DIR` and the chosen Claude seat in
/// `CLAUDE_CONFIG_DIR`, its model word carrying the provider and the
/// effort, the caller's own words appended; the recorded `launch_line` is
/// never what runs. A Claude successor under `native` keeps the caller's
/// permission words and gains no bypass word.
#[test]
fn the_successor_is_launched_from_its_typed_fields_with_the_account_routed() {
    // Pi: the stub records what it was launched as and draws no composer,
    // so the succession abandons it before retirement; the record is read.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-record");
    runner.verify = Some(1);
    gated_on_drawn(&mut runner, recorded_line("pi"));
    runner.init_fleet();
    let seat = dir.path().join("seat");
    let pi_home = dir.path().join("pi-home");
    plant_credential(&seat);
    pi_root_marked(&pi_home);
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let mut pi = pending(runner.state_dir());
    pi["harness"] = json!("pi");
    pi["home"] = json!(pi_home.display().to_string());
    pi["account"] = json!(seat.display().to_string());
    pi["model"] = json!("pi-claude/claude-fable-5-1");
    pi["effort"] = json!("high");
    pi["permission"] = json!("native");
    pi["extra_args"] = json!(["--thinking", "high"]);
    pi["launch_line"] = json!("cd /r && pi --model never-run");
    let mut fleet = runner.fleet();
    fleet["controller"]["pending"] = pi.clone();
    runner.write_fleet(&fleet);
    let mut request = transfer_request(&server, runner.state_dir());
    request["expected"]["pending"] = pi.clone();
    request["successor"] = pi;
    let binaries = format!(
        "claude={},pi={}",
        stub("stub-record").display(),
        fixtures().join("stub-record/pi").display()
    );
    runner.transfer_started_env(&request, &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)]);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(intent["observation"]["note"], "successor-not-ready");
    let launched = launch_record(runner.state_dir());
    assert_eq!(
        launched["env"]["PI_CODING_AGENT_DIR"],
        pi_home.display().to_string(),
        "{launched}"
    );
    assert_eq!(
        launched["env"]["CLAUDE_CONFIG_DIR"],
        seat.display().to_string(),
        "{launched}"
    );
    let argv: Vec<String> = launched["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_owned())
        .collect();
    let at = argv.iter().position(|a| a == "--model").unwrap();
    assert_eq!(argv[at + 1], "pi-claude/claude-fable-5-1:high", "{argv:?}");
    assert!(
        argv.ends_with(&["--thinking".to_owned(), "high".to_owned()]),
        "{argv:?}"
    );
    assert!(
        !argv.iter().any(|a| a == "never-run"),
        "the recorded line never runs"
    );
    assert!(live(predecessor.pid()), "abandoned before retirement");

    // Claude under native permission: the caller's words, no bypass word.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-record");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let mut native = pending(runner.state_dir());
    native["permission"] = json!("native");
    native["extra_args"] = json!(["--permission-mode", "dontAsk", "--verbose"]);
    let mut fleet = runner.fleet();
    fleet["controller"]["pending"] = native.clone();
    runner.write_fleet(&fleet);
    let mut request = transfer_request(&server, runner.state_dir());
    request["expected"]["pending"] = native.clone();
    request["successor"] = native;
    runner.transfer_started(&request);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    let launched = launch_record(runner.state_dir());
    let argv: Vec<String> = launched["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_owned())
        .collect();
    assert!(
        !argv.iter().any(|a| a == "--dangerously-skip-permissions"),
        "{argv:?}"
    );
    assert!(
        argv.ends_with(&[
            "--permission-mode".to_owned(),
            "dontAsk".to_owned(),
            "--verbose".to_owned()
        ]),
        "{argv:?}"
    );
    assert!(argv.iter().any(|a| a == "--session-id"), "{argv:?}");
    assert_eq!(
        launched["env"]["CLAUDE_CONFIG_DIR"],
        runner.state_dir().display().to_string()
    );
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["generation"], 4);
    assert_eq!(
        overseer["launch_line"],
        Value::Null,
        "a released pending's display line is not published"
    );

    // Copilot under the bypass posture: the builder owns the permission
    // environment, so `COPILOT_ALLOW_ALL=true` reaches the
    // launched process whatever the argv words, read off the recorded env.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-record");
    runner.verify = Some(1);
    runner.init_fleet();
    let seat = dir.path().join("copilot-home");
    std::fs::create_dir_all(&seat).unwrap();
    copilot_gate_passed(&mut runner, &seat);
    gated_on_drawn(&mut runner, recorded_line("copilot"));
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let mut copilot = pending(runner.state_dir());
    copilot["harness"] = json!("copilot");
    copilot["account"] = json!(seat.display().to_string());
    copilot["home"] = json!(seat.display().to_string());
    copilot["model"] = json!("claude-opus-5.5");
    copilot["permission"] = json!("bypass");
    copilot["extra_args"] = json!([]);
    copilot["launch_line"] = json!("cd /r && copilot --model never-run");
    let mut fleet = runner.fleet();
    fleet["controller"]["pending"] = copilot.clone();
    runner.write_fleet(&fleet);
    let mut request = transfer_request(&server, runner.state_dir());
    request["expected"]["pending"] = copilot.clone();
    request["successor"] = copilot;
    let binaries = format!(
        "claude={},copilot={}",
        stub("stub-record").display(),
        fixtures().join("stub-record/copilot").display()
    );
    runner.transfer_started_env(&request, &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)]);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(intent["observation"]["note"], "successor-not-ready");
    let launched = launch_record(runner.state_dir());
    assert_eq!(
        launched["env"]["COPILOT_ALLOW_ALL"], "true",
        "the bypass posture sets the Copilot permission environment: {launched}"
    );
    let argv: Vec<String> = launched["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_owned())
        .collect();
    assert!(argv.iter().any(|a| a == "--allow-all"), "{argv:?}");
    assert!(live(predecessor.pid()), "abandoned before retirement");
}

// ---------------------------------------------------------------------------
// The recorded set across a crash, the job identity and the posture guard.
// ---------------------------------------------------------------------------

/// The discharged rows of the intent's recorded set whose evidence word is
/// `by`, as `{kind, ...}` objects.
fn discharged_by(intent: &Value, by: &str) -> Vec<Value> {
    intent["obligations"]["discharged"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter(|row| row["by"] == by)
                .map(|row| row["obligation"].clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The launch record a record stub writes in `cwd`, read once it stands:
/// the stub writes it from its own process, which may run after the launch
/// answers.
fn launch_record(cwd: &Path) -> Value {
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

fn argv_of(launched: &Value) -> Vec<String> {
    launched["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_owned())
        .collect()
}

/// The variables the record stubs read back, as `launched` names them.
fn launched_var<'a>(launched: &'a Value, name: &str) -> &'a Value {
    &launched["env"][name]
}

/// The recorded set is the window-opened one; the predecessor is gone and
/// its window's close is refused by the host. The reconcile acquires the
/// predecessor's handles before it acts and publishes nothing over its
/// unread window: `unconfirmed`, the window standing.
#[test]
fn a_crash_before_the_retired_write_never_publishes_over_an_unread_window() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let since = now_ms();
    let pane = server.open_stub(
        "overseer",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    let idle = server.open_idle("predecessor", runner.state_dir());
    let pid = server.pane_pid(&pane);
    let mut ph = phase("window-opened", &server, &pane, since, None);
    ph["identity"] = json!({"pid": pid, "start": start_of(pid)});
    let mut fleet = runner.fleet();
    fleet["controller"] = overseer_record(GONE_PID as u32, "ticks:1", &server, runner.state_dir());
    fleet["controller"]["pane"] = json!(idle);
    fleet["controller"]["server_start"] = json!(server.start);
    fleet["controller"]["pending"] = pending(runner.state_dir());
    let mut intent = transfer_intent(Some(ph), None);
    intent["obligations"] = json!({
        "standing": [
            transfer_marker(intent.get("phase")),
            {"kind": "pane", "pane": pane, "server": server.pid, "server_start": server.start, "role": "runner"},
            {"kind": "process", "pid": pid, "start": start_of(pid), "role": "runner"},
        ],
        "discharged": [{"obligation": {"kind": "receipt"}, "by": "receipt-read", "role": "runner"}],
    });
    fleet["intents"] = json!([intent]);
    runner.write_fleet(&fleet);
    runner.tools = Some(fixtures().join("tmux-fail"));
    runner.env.push(("TMUX_REAL".to_owned(), which_tmux()));
    runner
        .env
        .push(("TMUX_FAIL_VERB".to_owned(), "capture-pane".to_owned()));
    let unread = runner.reconcile_one();
    assert_eq!(unread["intent"]["outcome"], "unconfirmed", "{unread}");
    assert_eq!(
        unread["intent"]["observation"]["note"], "pane-unobservable",
        "{unread}"
    );
    assert_eq!(
        unread["intent"]["observation"]["cause"], "capture-failed",
        "{unread}"
    );
    assert_eq!(
        runner.fleet()["controller"]["generation"],
        3,
        "nothing published"
    );
    runner.env.last_mut().unwrap().1 = "kill-pane".to_owned();
    let report = runner.reconcile_one();
    assert_eq!(
        report["intent"]["outcome"], "unconfirmed",
        "the predecessor window is unread: {report}"
    );
    assert_eq!(
        report["intent"]["observation"]["note"],
        "predecessor-window-unread"
    );
    // A failed publication consumed nothing: the predecessor's window stands
    // among the held handles, beside the runner's own.
    assert!(
        report["intent"]["observation"]["remaining"]
            .as_array()
            .is_some_and(|rows| rows
                .iter()
                .any(|o| o["kind"] == "pane" && o["pane"] == json!(idle))),
        "{report}"
    );
    assert!(
        server.panes().contains(&idle),
        "the predecessor window stands"
    );
    assert_eq!(
        runner.fleet()["controller"]["generation"],
        3,
        "nothing published"
    );
    // The host answering, the reconcile closes it and publishes.
    runner.tools = None;
    runner.env.retain(|(name, _)| name != "TMUX_FAIL_VERB");
    let again = runner.reconcile_one();
    assert_eq!(again["intent"]["outcome"], "confirmed", "{again}");
    assert!(!server.panes().contains(&idle));
    assert_eq!(runner.fleet()["controller"]["generation"], 4);
}

#[test]
fn a_recovered_copilot_transfer_retries_only_its_retained_draft_within_the_bound() {
    for (policy_loads, capture_crosses_bound, live_prior, unread_screen) in [
        (true, false, false, false),
        (false, false, false, false),
        (false, true, false, false),
        (true, false, true, false),
        (false, false, true, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let root = runner.state_dir().to_path_buf();
        let home = root.join("copilot-home");
        std::fs::create_dir(&home).unwrap();
        let program = fixtures().join("stub-policy-loading/copilot");
        runner.env.push((
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!("copilot={}", program.display()),
        ));
        let prior = if live_prior {
            server.open_window("predecessor", &root, "exec /bin/sleep 90")
        } else {
            server.open_kept_dead("predecessor", &root)
        };
        let prior_pid = live_prior.then(|| server.pane_pid(&prior));
        let prior_start = prior_pid.map(start_of);
        let pane = server.open_window(
            "successor",
            &root,
            &format!(
                "export COPILOT_HOME='{}'; exec '{}'",
                home.display(),
                program.display()
            ),
        );
        let identity = await_named(&server, &pane, "copilot");
        let session_file = root.join(".stub-session-id");
        wait_until("the stub opened its session", SETTLE, || {
            std::fs::read_to_string(&session_file).is_ok_and(|id| id.ends_with('\n'))
        });
        let session = std::fs::read_to_string(session_file).unwrap();
        let session = session.trim();
        let transcript = home
            .join("session-state")
            .join(session)
            .join("events.jsonl");
        std::fs::write(&transcript, "").unwrap();
        let brief = root.join("brief");
        std::fs::write(&brief, "HANDOFF\n").unwrap();
        let reads = root.join(".stub-reads");
        std::fs::write(
            root.join(".stub-refusals"),
            if policy_loads { "1" } else { "99" },
        )
        .unwrap();
        server.send_line(&pane, "HANDOFF");
        wait_until("the stub drew the retained draft", SETTLE, || {
            let server = agent_runtime::host::server(&server.socket).unwrap();
            let agent_runtime::reading::Reading::Live(fields) =
                agent_runtime::host::pane_fields(&server, &pane)
            else {
                return false;
            };
            agent_runtime::host::capture(&fields.pane)
                .is_ok_and(|screen| screen.contains("❯ HANDOFF"))
        });
        let mut fleet = runner.fleet();
        fleet["controller"] = record_on(
            &server,
            &root,
            &prior,
            prior_pid.zip(prior_start.as_deref()),
        );
        let mut proposed = pending(&root);
        proposed["harness"] = json!("copilot");
        proposed["model"] = json!("claude-opus-5.5");
        proposed["account"] = json!(home);
        proposed["home"] = json!(home);
        fleet["controller"]["pending"] = proposed;
        let mut delivered = phase("delivered", &server, &pane, now_ms(), Some(&brief));
        delivered["identity"] = json!(identity);
        delivered["turns_before"] = json!(0);
        delivered["session"] = json!({"session_id": session, "file": transcript});
        let mut intent = transfer_intent(Some(delivered), None);
        intent["cause"] = json!(if live_prior { "live" } else { "dead" });
        intent["obligations"] = json!({
            "standing": [
                transfer_marker(intent.get("phase")),
                {"kind": "pane", "pane": pane, "server": server.pid, "server_start": server.start, "role": "runner"},
                {"kind": "process", "pid": identity.pid, "start": identity.start, "role": "runner"},
            ],
            "discharged": [{"obligation": {"kind": "receipt"}, "by": "receipt-read", "role": "runner"}],
        });
        fleet["intents"] = json!([intent]);
        if unread_screen {
            fleet["intents"][0]["observation"] = json!({
                "brief_wait": {"answering": false, "until_ms": 1},
            });
        }
        runner.write_fleet(&fleet);

        if unread_screen {
            let (sibling, sibling_pid) = split_sleep_sibling(&server, &pane);
            runner.tools = Some(fixtures().join("tmux-fail"));
            runner.env.extend([
                ("TMUX_REAL".to_owned(), which_tmux()),
                ("TMUX_FAIL_VERB".to_owned(), "capture-pane".to_owned()),
            ]);
            let report = runner.reconcile_one();
            let seen = &report["intent"]["observation"];
            assert_eq!(report["intent"]["outcome"], "failed", "{report}");
            assert_eq!(seen["note"], "brief-screen-unreadable", "{report}");
            assert_eq!(seen["cause"], "delivery-screen-unreadable", "{report}");
            assert!(
                seen["screen_cause"]
                    .as_str()
                    .unwrap()
                    .contains("refused verb=capture-pane"),
                "{report}"
            );
            assert_eq!(seen["file"], json!(transcript), "{report}");
            assert!(
                runner.fleet()["controller"]["unproved"].is_null(),
                "{report}"
            );
            assert_eq!(runner.fleet()["controller"]["generation"], 3);
            assert!(live(prior_pid.unwrap()));
            assert!(!server.panes().contains(&pane));
            assert!(server.panes().contains(&sibling));
            assert!(live(sibling_pid));
            continue;
        }
        let sibling = live_prior.then(|| split_sleep_sibling(&server, &prior));
        let first = runner.reconcile_one();
        assert_eq!(first["intent"]["outcome"], "unconfirmed", "{first}");
        let wait = &first["intent"]["observation"]["brief_wait"];
        let bound = &wait["until_ms"];
        assert_eq!(wait["refused"], true, "{first}");
        assert_eq!(wait["presses"], 0, "{first}");
        if live_prior {
            assert_eq!(
                remaining(&first["intent"]["observation"], "tmux-transfer")["stop"]["state"],
                "unsent",
                "{first}"
            );
            assert!(live(prior_pid.unwrap()));
        }
        assert_eq!(std::fs::read_to_string(&reads).unwrap(), "HANDOFF\n");

        let make_retry_due = |runner: &Runner| {
            let mut fleet = runner.fleet();
            fleet["intents"][0]["observation"]["brief_wait"]["next_press_ms"] = json!(1);
            runner.write_fleet(&fleet);
        };
        if capture_crosses_bound {
            let fifo = root.join("hold-capture.fifo");
            let started = root.join("capture-started");
            mkfifo(&fifo);
            runner.tools = Some(fixtures().join("tmux-hold"));
            runner.env.extend([
                ("TMUX_REAL".to_owned(), which_tmux()),
                ("TMUX_HOLD_FIFO".to_owned(), fifo.display().to_string()),
                ("TMUX_HOLD_MARK".to_owned(), started.display().to_string()),
                ("TMUX_HOLD_VERB".to_owned(), "capture-pane".to_owned()),
                ("HOLD_BOUND_SECS".to_owned(), "10".to_owned()),
            ]);
            let mut fleet = runner.fleet();
            let deadline = now_ms() + 5_000;
            let wait = &mut fleet["intents"][0]["observation"]["brief_wait"];
            wait["until_ms"] = json!(deadline);
            wait["next_press_ms"] = json!(1);
            runner.write_fleet(&fleet);
            let report = std::thread::scope(|scope| {
                let reconcile = scope.spawn(|| runner.reconcile_one());
                wait_until("capture started before the verify bound", SETTLE, || {
                    started.exists()
                });
                assert!(now_ms() < deadline, "capture started after the deadline");
                wait_until("the verify bound passed during capture", SETTLE, || {
                    now_ms() >= deadline
                });
                release_hold(&fifo, secs(10), || runner.fleet().to_string());
                reconcile.join().unwrap()
            });
            assert_eq!(report["intent"]["outcome"], "failed", "{report}");
            assert_eq!(report["intent"]["observation"]["presses"], 0, "{report}");
            assert!(
                report["intent"]["observation"]["screen_tail"].is_array(),
                "{report}"
            );
            assert_eq!(std::fs::read_to_string(reads).unwrap(), "HANDOFF\n");
            continue;
        }
        let attempts = if policy_loads { 1 } else { 5 };
        let mut submit_error = None;
        let mut keys_received = 0;
        for count in 1..=attempts {
            let fail_send = !policy_loads && count == 1;
            if fail_send {
                let tools = root.join("fail-submit");
                std::fs::create_dir(&tools).unwrap();
                write_executable(
                    &tools.join("tmux"),
                    format!(
                        r#"#!/bin/bash
for word do
  if [ "$word" = '#{{pane_in_mode}}' ]; then
    printf '%s\n' 'fixture mode-read unavailable' >&2
    exit 1
  fi
done
exec '{}' "$@"
"#,
                        which_tmux()
                    ),
                );
                runner.tools = Some(tools);
            }
            make_retry_due(&runner);
            let report = runner.reconcile_one();
            let wait = &report["intent"]["observation"]["brief_wait"];
            assert_eq!(&wait["until_ms"], bound, "{report}");
            assert_eq!(wait["presses"], count, "{report}");
            if fail_send {
                runner.tools = None;
                let error = &wait["submit_error"];
                assert_eq!(error["key"], "tmux-refused", "{report}");
                let fields = error["fields"].as_array().unwrap();
                assert!(
                    fields.contains(&json!(["operation", "mode-read"])),
                    "{report}"
                );
                assert!(
                    fields.contains(&json!(["cause", "fixture mode-read unavailable"])),
                    "{report}"
                );
                assert_eq!(std::fs::read_to_string(&reads).unwrap(), "HANDOFF\n");
                submit_error = Some(error.clone());
            } else {
                keys_received += 1;
                wait_until("the stub read a bare Enter", SETTLE, || {
                    std::fs::read_to_string(&reads).unwrap().lines().count() == keys_received + 1
                });
                if let Some(error) = &submit_error {
                    assert_eq!(&wait["submit_error"], error, "{report}");
                }
            }
        }
        if policy_loads {
            let delivered = runner.reconcile_one();
            assert_eq!(delivered["intent"]["outcome"], "unconfirmed", "{delivered}");
            assert_eq!(
                delivered["intent"]["observation"]["brief_wait"]["answering"], true,
                "{delivered}"
            );
            let mut events = std::fs::OpenOptions::new()
                .append(true)
                .open(&transcript)
                .unwrap();
            use std::io::Write;
            writeln!(
                events,
                r#"{{"type":"assistant.message","data":{{"content":"I have the handoff."}}}}"#
            )
            .unwrap();
            let answered = runner.reconcile_one();
            assert_eq!(answered["intent"]["outcome"], "confirmed", "{answered}");
            if let Some((sibling, sibling_pid)) = sibling {
                assert!(!live(prior_pid.unwrap()));
                assert!(!server.panes().contains(&prior));
                assert!(server.panes().contains(&pane));
                assert!(server.panes().contains(&sibling));
                assert!(live(sibling_pid));
                assert_eq!(runner.fleet()["controller"]["harness_pid"], identity.pid);
            }
        } else {
            make_retry_due(&runner);
            let capped = runner.reconcile_one();
            assert_eq!(
                capped["intent"]["observation"]["brief_wait"]["presses"], 5,
                "{capped}"
            );
            let mut fleet = runner.fleet();
            fleet["intents"][0]["observation"]["brief_wait"]["until_ms"] = json!(1);
            runner.write_fleet(&fleet);
            let expired = runner.reconcile_one();
            assert_eq!(expired["intent"]["outcome"], "failed", "{expired}");
            assert_eq!(
                expired["intent"]["observation"]["cause"], "submit-refused",
                "{expired}"
            );
            assert_eq!(
                &expired["intent"]["observation"]["submit_error"],
                submit_error.as_ref().unwrap(),
                "{expired}"
            );
            assert!(runner.fleet()["controller"]["unproved"].is_null());
            assert!(server.pane_dead(&prior));
        }
        assert_eq!(
            std::fs::read_to_string(reads).unwrap(),
            format!("HANDOFF\n{}", "\n".repeat(keys_received))
        );
    }
}

#[test]
fn a_retired_transfer_preserves_the_only_recovery_pane_when_its_runner_never_answers() {
    let pi_brief = r#"{"type":"message","id":"brief-turn","message":{"role":"user","content":[{"type":"text","text":"HANDOFF"}]}}"#;
    let claude_brief = r#"{"type":"user","message":{"role":"user","content":"HANDOFF"}}"#;
    let codex_brief = r#"{"type":"event_msg","payload":{"type":"item_completed","turn_id":"brief-turn","item":{"type":"UserMessage","content":[{"type":"text","text":"HANDOFF"}]}}}"#;
    let copilot_brief = r#"{"type":"user.message","data":{"content":"HANDOFF"}}"#;
    let copilot_overload =
        include_str!("../../../agent-runtime/tests/rust/fixtures/stops/copilot-overload.jsonl");
    let cases = [
        (
            "pi",
            pi_brief,
            include_str!("../../../agent-runtime/tests/rust/fixtures/stops/pi-auth.jsonl"),
            None,
            "successor-not-signed-in",
            "auth-wall",
            true,
        ),
        (
            "pi",
            pi_brief,
            include_str!("../../../agent-runtime/tests/rust/fixtures/stops/pi-overload.jsonl"),
            None,
            "brief-unconfirmed",
            "answer-unrecorded",
            false,
        ),
        (
            "claude",
            claude_brief,
            r#"{"type":"assistant","isApiErrorMessage":true,"message":{"model":"<synthetic>","role":"assistant","content":[{"type":"text","text":"API Error: 529 Overloaded"}]}}"#,
            None,
            "successor-turn-failed",
            "first-turn-failed",
            false,
        ),
        (
            "claude",
            claude_brief,
            "",
            Some("You've hit your weekly limit · resets Dec 2 at 8am"),
            "successor-not-up",
            "usage-wall",
            true,
        ),
        (
            "copilot",
            copilot_brief,
            copilot_overload.lines().last().unwrap(),
            None,
            "successor-not-up",
            "first-turn-failed",
            true,
        ),
        (
            "codex",
            codex_brief,
            r#"{"type":"event_msg","payload":{"type":"turn_aborted","turn_id":"brief-turn","reason":"interrupted"}}"#,
            None,
            "successor-turn-failed",
            "turn-aborted",
            false,
        ),
    ];
    for (harness, prompt, failed_row, banner, note, cause, held) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let bootstrap = server.panes().into_iter().next().unwrap();
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let root = runner.state_dir().to_path_buf();
        let program = if banner.is_some() {
            stub("stub-unsigned")
        } else {
            fixtures().join("stub-record").join(harness)
        };
        let pane = server.open_window("successor", &root, &format!("exec '{}'", program.display()));
        let identity = await_named(&server, &pane, harness);
        let claude = if harness == "claude" {
            program.clone()
        } else {
            stub("stub-confirm")
        };
        runner.env.push((
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!(
                "claude={},codex={},pi={},copilot={}",
                claude.display(),
                fixtures().join("stub-record/codex").display(),
                fixtures().join("stub-record/pi").display(),
                fixtures().join("stub-record/copilot").display(),
            ),
        ));
        if let Some(banner) = banner {
            std::fs::write(root.join(".stub-auth-banner"), format!("{banner}\n")).unwrap();
            server.send_line(&pane, "HANDOFF");
            wait_until("the stub drew its terminal wall", SETTLE, || {
                let server_id = agent_runtime::host::server(&server.socket).unwrap();
                let agent_runtime::reading::Reading::Live(fields) =
                    agent_runtime::host::pane_fields(&server_id, &pane)
                else {
                    return false;
                };
                agent_runtime::host::capture(&fields.pane)
                    .is_ok_and(|screen| screen.contains("weekly limit"))
            });
        }
        let brief = root.join("brief");
        let transcript = root.join(if harness == "copilot" {
            "events.jsonl"
        } else {
            "native-session.jsonl"
        });
        std::fs::write(&brief, "HANDOFF\n").unwrap();
        std::fs::write(&transcript, format!("{prompt}\n{failed_row}\n")).unwrap();
        let prior = server.open_kept_dead("predecessor", &root);
        let out = tmux(&server.socket, &["kill-pane", "-t", &bootstrap]);
        assert!(out.status.success(), "{}", stderr(&out));
        assert_eq!(server.panes().len(), 2);
        let mut fleet = runner.fleet();
        fleet.as_object_mut().unwrap().remove("tmux");
        fleet["controller"] = record_on(&server, &root, &prior, None);
        let walk_world = (harness == "copilot").then(|| {
            let mut world = MarksWorld::new();
            let reset = agent_runtime::clock::iso_utc(now_secs() + 20 * 86_400);
            world.plant(
                None,
                &[
                    json!({"alias": "ecopilot", "harness": "copilot", "config_dir": "/home/me/.ecopilot",
                        "measured_through": "local", "status": "ok", "plan": "business",
                        "monthly_pct": 10, "resets": {"monthly": &reset[..10]}}),
                    measured_account("eclaude", 20),
                ],
            );
            fleet["controller"]["account"] = json!(world.dir("eclaude"));
            fleet["controller"]["home"] = json!(world.dir("eclaude"));
            fleet["controller"]["permission"] = json!("bypass");
            world
        });
        let choose = |runner: &Runner, world: &MarksWorld, account: &Value| {
            std::fs::write(
                world.path().join(agent_runtime::record::FLEET_FILE_NAME),
                serde_json::to_vec(&runner.fleet()).unwrap(),
            )
            .unwrap();
            let out = world.run(
                &[
                    "successor",
                    "--fleet",
                    "--cwd",
                    root.to_str().unwrap(),
                    "--predecessor",
                    &prior,
                ],
                &[(
                    "AGENT_RUNTIME_CONTROLLER_PREFERENCE",
                    "copilot:claude-opus-5.5:high,claude:opus:high",
                )],
            );
            let answer = reply(&out);
            assert_eq!(answer["ok"], true, "{answer} {}", stderr(&out));
            assert_eq!(
                &answer["result"]["successor"]["account"], account,
                "{answer}"
            );
        };
        let attempted = walk_world
            .as_ref()
            .map_or_else(|| json!(root), |world| json!(world.dir("ecopilot")));
        let mut proposed = pending(&root);
        proposed["harness"] = json!(harness);
        proposed["model"] = json!(match harness {
            "pi" => "pi-claude/claude-sonnet-4-5",
            "codex" => "gpt-6.1-sol",
            "copilot" => "claude-opus-5.5",
            _ => "opus",
        });
        proposed["account"] = attempted.clone();
        proposed["home"] = attempted.clone();
        fleet["controller"]["pending"] = proposed;
        let mut opened = phase("delivered", &server, &pane, now_ms(), Some(&brief));
        opened["identity"] = json!(identity);
        opened["turns_before"] = json!(0);
        opened["session"] = json!({"session_id": "native-session", "file": transcript});
        let mut intent = transfer_intent(Some(opened), None);
        intent["cause"] = json!("dead");
        intent["obligations"] = json!({
            "standing": [
                transfer_marker(intent.get("phase")),
                {"kind": "pane", "pane": pane, "server": server.pid, "server_start": server.start, "role": "runner"},
                {"kind": "process", "pid": identity.pid, "start": identity.start, "role": "runner"},
            ],
            "discharged": [{"obligation": {"kind": "receipt"}, "by": "receipt-read", "role": "runner"}],
        });
        fleet["intents"] = json!([intent]);
        runner.write_fleet(&fleet);
        if let Some(world) = &walk_world {
            choose(&runner, world, &attempted);
        }
        let mut original_diagnostics = None;
        if cause == "answer-unrecorded" {
            let pending = runner.reconcile_one();
            assert_eq!(pending["intent"]["outcome"], "unconfirmed", "{pending}");
            let until = pending["intent"]["observation"]["brief_wait"]["until_ms"]
                .as_u64()
                .unwrap();
            assert_eq!(
                pending["intent"]["observation"]["brief_wait"]["answering"],
                true
            );
            let pending = runner.reconcile_one();
            assert_eq!(
                pending["intent"]["observation"]["brief_wait"]["until_ms"],
                until
            );
            assert!(live(identity.pid));
            // Restart with the same persisted deadline already elapsed.
            let mut fleet = runner.fleet();
            fleet["intents"][0]["observation"]["brief_wait"]["until_ms"] = json!(1);
            runner.write_fleet(&fleet);
            let tools = dir.path().join("refuse-cleanup-tools");
            std::fs::create_dir_all(&tools).unwrap();
            std::os::unix::fs::symlink("kill", tools.join("kill")).unwrap();
            runner.tools = Some(tools);
            let refused = runner.reconcile_one();
            assert_eq!(refused["intent"]["outcome"], "unconfirmed", "{refused}");
            assert_eq!(
                refused["intent"]["observation"]["cause"],
                "answer-unrecorded"
            );
            assert!(
                refused["intent"]["observation"]["cleanup"]["cause"].is_string(),
                "{refused}"
            );
            assert!(live(identity.pid));
            let binding = runner.fleet()["controller"]["pending"]["runner"].clone();
            assert_eq!(binding["pane"], pane, "{binding}");
            assert_eq!(binding["pid"], identity.pid, "{binding}");
            assert_eq!(binding["session_id"], "native-session", "{binding}");
            assert_eq!(binding["server_start"], server.start, "{binding}");
            assert_eq!(binding["socket"], json!(server.socket), "{binding}");
            let diagnostics = &refused["intent"]["observation"];
            assert_eq!(diagnostics["file"], json!(transcript), "{refused}");
            assert!(diagnostics["answer_secs"].is_u64(), "{refused}");
            assert!(diagnostics["screen_tail"].is_array(), "{refused}");
            original_diagnostics = Some(diagnostics.clone());

            let again = runner.reconcile_one();
            assert_eq!(again["intent"]["outcome"], "unconfirmed", "{again}");
            assert!(
                again["intent"]["observation"]["cleanup"]["cause"].is_string(),
                "{again}"
            );
            assert_eq!(
                runner.fleet()["controller"]["pending"]["runner"],
                binding,
                "{again}"
            );
            for key in [
                "cause",
                "file",
                "turns_before",
                "verify_secs",
                "answer_secs",
                "screen_tail",
            ] {
                assert_eq!(
                    again["intent"]["observation"][key], diagnostics[key],
                    "{key}: {again}"
                );
            }
            let late =
                include_str!("../../../agent-runtime/tests/rust/fixtures/load/pi-uncounted.jsonl")
                    .lines()
                    .last()
                    .unwrap();
            std::fs::write(&transcript, format!("{prompt}\n{late}\n")).unwrap();
            runner.tools = None;
        }
        let report = runner.reconcile_one();
        assert_eq!(report["intent"]["outcome"], "failed", "{report}");
        assert_eq!(report["intent"]["observation"]["note"], note, "{report}");
        assert_eq!(report["intent"]["observation"]["cause"], cause, "{report}");
        assert_eq!(report["intent"]["observation"]["retired"], true, "{report}");
        if let Some(diagnostics) = original_diagnostics {
            for key in [
                "cause",
                "file",
                "turns_before",
                "verify_secs",
                "answer_secs",
                "screen_tail",
            ] {
                assert_eq!(
                    report["intent"]["observation"][key], diagnostics[key],
                    "{key}: {report}"
                );
            }
            assert!(
                report["intent"]["observation"]["cleanup"].is_null(),
                "{report}"
            );
        }
        assert_eq!(server.panes(), std::slice::from_ref(&prior), "{report}");
        // Closing the sole pane would respawn its original command in place.
        assert!(server.pane_dead(&prior), "{report}");
        assert!(!live(identity.pid), "{report}");
        let account = runner.fleet()["controller"]["unproved"][0]["account"].clone();
        assert_eq!(account, if held { attempted } else { Value::Null });
        if let Some(world) = &walk_world {
            choose(&runner, world, &json!(world.dir("eclaude")));
        }

        let replacement = root.join("replacement");
        plant_credential(&replacement);
        let record = runner.fleet()["controller"].clone();
        let mut request = request_for(&record, &root, "dead");
        request["successor"]["account"] = json!(replacement);
        request["successor"]["home"] = json!(replacement);
        let binaries = format!("claude={}", stub("stub-confirm").display());
        let started = runner.transfer_started_env(
            &request,
            &[
                ("AGENT_RUNTIME_TMUX_SESSION", ""),
                ("AGENT_RUNTIME_HARNESS_BINARIES", &binaries),
            ],
        );
        let intent = runner.wait_intent_settled(started["intent"].as_str().unwrap(), SETTLE);
        assert_eq!(intent["outcome"], "confirmed", "{intent}");
        assert_eq!(runner.fleet()["controller"]["generation"], 4);
        assert_eq!(runner.fleet()["controller"]["account"], json!(replacement));
        assert!(!server.panes().contains(&prior));
    }
}

/// The close lands on the predecessor's own pane key. With the runner's own
/// window close refused and the runner's identity gone, the predecessor's
/// window is closed and discharged by that close while the runner's pane
/// stands held; two reconciles later the intent is still open, never
/// `failed` with the runner's window standing.
#[test]
fn the_predecessors_close_never_discharges_the_runners_pane() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let since = now_ms();
    let pane = server.open_idle("overseer", runner.state_dir());
    let idle = server.open_idle("predecessor", runner.state_dir());
    let mut ph = phase("identity-read", &server, &pane, since, None);
    ph["pid"] = json!(GONE_PID - 7);
    ph["start"] = json!("ticks:7");
    let mut fleet = runner.fleet();
    fleet["controller"] = overseer_record(GONE_PID as u32, "ticks:1", &server, runner.state_dir());
    fleet["controller"]["pane"] = json!(idle);
    fleet["controller"]["server_start"] = json!(server.start);
    fleet["controller"]["pending"] = pending(runner.state_dir());
    let mut intent = transfer_intent(Some(ph), None);
    // The set as `succeed` records it at `retired` and on: the runner's pane
    // and identity, then the predecessor's pane and identity.
    intent["obligations"] = json!({
        "standing": [
            transfer_marker(intent.get("phase")),
            {"kind": "pane", "pane": pane, "server": server.pid, "server_start": server.start, "role": "runner"},
            {"kind": "process", "pid": GONE_PID - 7, "start": "ticks:7", "role": "runner"},
            {"kind": "pane", "pane": idle, "server": server.pid, "server_start": server.start, "role": "predecessor"},
            {"kind": "process", "pid": GONE_PID, "start": "ticks:1", "role": "predecessor"},
        ],
        "discharged": [{"obligation": {"kind": "receipt"}, "by": "receipt-read", "role": "runner"}],
    });
    fleet["intents"] = json!([intent]);
    runner.write_fleet(&fleet);
    // A shim that refuses only the runner's own pane close.
    let tools = dir.path().join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    let shim = tools.join("tmux");
    write_executable(
        &shim,
        format!(
            "#!/bin/bash\nfor a in \"$@\"; do [ \"$a\" = kill-pane ] && k=1; [ \"$a\" = '{pane}' ] && w=1; done\n[ -n \"$k\" ] && [ -n \"$w\" ] && {{ echo refused >&2; exit 1; }}\nexec {} \"$@\"\n",
            which_tmux()
        ),
    );
    runner.tools = Some(tools);
    let first = runner.reconcile_one();
    assert_eq!(first["intent"]["outcome"], "unconfirmed", "{first}");
    let recorded = runner.fleet()["intents"][0].clone();
    assert_eq!(
        discharged_by(&recorded, "closed"),
        vec![
            json!({"kind": "pane", "pane": idle, "server": server.pid, "server_start": server.start})
        ],
        "the predecessor's own pane is what its close discharged: {recorded}"
    );
    assert_eq!(
        remaining(&first["intent"]["observation"], "pane")["pane"],
        pane
    );
    assert!(
        !server.panes().contains(&idle),
        "the predecessor's window is closed"
    );
    assert!(
        server.panes().contains(&pane),
        "the runner's pane stands, its close refused"
    );
    let second = runner.reconcile_one();
    assert_eq!(second["intent"]["outcome"], "unconfirmed", "{second}");
    assert!(server.panes().contains(&pane));
    // The host answering, the runner's window closes and the failure completes.
    runner.tools = None;
    let third = runner.reconcile_one();
    assert_eq!(third["intent"]["outcome"], "failed", "{third}");
    assert_eq!(third["intent"]["observation"]["note"], "successor-exited");
    assert!(!server.panes().contains(&pane));
}

/// The controller stop records `signalled` before its first signal. Its
/// `kill` stands in for a process that ignores the signal, so the stop
/// times out and holds; with the record then moved under the open intent by
/// another writer, the reconcile holds `target-moved` with `stop` not
/// `none`: a refusal is impossible after a signal on the intent. That moved
/// reconcile retries on the intent's own set, so the signalled predecessor
/// is stopped by its own token there, never left live for the operator. The
/// predecessor's pane is planted on a server process that is live (this
/// test's own) but answers at no socket, the unobservable reading that
/// holds the set open; a pane on a server replaced at the recorded pid
/// reads gone instead and settles it.
#[test]
fn a_signalled_controller_stop_never_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let mut fleet = runner.fleet();
    fleet["controller"]["server"] = json!(std::process::id().to_string());
    runner.write_fleet(&fleet);
    runner.tools = Some(fixtures().join("kill-noop"));
    runner
        .env
        .push(("ORCH_LANE_CLOSE_SECS".to_owned(), "1".to_owned()));
    runner.op_fleet(&json!({"op": "stop-controller"}));
    let intent = runner.wait_intent_settled("stop-controller:", SETTLE);
    assert_eq!(intent["outcome"], "unconfirmed", "{intent}");
    assert_eq!(intent["observation"]["stop"], "pending");
    assert_eq!(
        intent["obligations"]["signalled"], true,
        "the signal is recorded on the intent: {intent}"
    );
    assert!(live(predecessor.pid()), "the noop kill signalled nothing");
    runner.tools = None;
    // This stop has to complete, so it runs under the product's grace.
    runner
        .env
        .retain(|(name, _)| name != "ORCH_LANE_CLOSE_SECS");
    // Another writer of the record moves the generation under the open
    // intent.
    let mut fleet = runner.fleet();
    fleet["controller"]["generation"] = json!(4);
    fleet["controller"].as_object_mut().unwrap().remove("off");
    runner.write_fleet(&fleet);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    assert_eq!(report["intent"]["observation"]["cause"], "target-moved");
    assert_eq!(report["intent"]["observation"]["signalled"], true);
    assert_ne!(
        report["intent"]["observation"]["stop"], "none",
        "a signalled stop cannot refuse: {report}"
    );
    assert!(report["intent"]["observation"].get("untouched").is_none());
    // The moved target closes the intent only on a terminal word. Held
    // `unconfirmed` on its planted pane
    // the host cannot prove, it stays open with the generation it observed
    // noted, its receipt and job files kept.
    let after = runner.fleet()["intents"][0].clone();
    assert!(
        after["completed_at"].is_null(),
        "an unconfirmed moved target stays open: {after}"
    );
    assert!(after["reconciled"].is_null(), "{after}");
    assert_eq!(after["observed_generation"], 4, "{after}");
    // The moved reconcile stopped the signalled predecessor through its own
    // set's token, with the real `kill` now in reach; nothing the record
    // names at generation 4 was read for it.
    assert!(
        discharged_by(&after, "stopped")
            .iter()
            .any(|o| o["kind"] == "process" && o["pid"] == predecessor.pid()),
        "the signalled identity is stopped by the retry on its own set: {report}"
    );
    assert!(
        !live(predecessor.pid()),
        "the predecessor the intent signalled is ended by its own retry"
    );
}

/// With the pending gone, the runner's pane standing and its recorded
/// identity gone, the recorded set holds the predecessor's pane and
/// identity. The failure consumes the whole recorded set: the runner
/// stopped and its window closed, the predecessor's identity read and its
/// window closed, nothing dropped.
#[test]
fn pending_missing_after_retirement_consumes_the_predecessor() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let since = now_ms();
    let pane = server.open_stub(
        "overseer",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    let runner_pid = server.pane_pid(&pane);
    let runner_start = start_of(runner_pid);
    let idle = server.open_idle("predecessor", runner.state_dir());
    let mut ph = phase("delivered", &server, &pane, since, None);
    ph["identity"] = json!({"pid": runner_pid, "start": runner_start});
    ph["turns_before"] = json!(0);
    ph["session"] = json!({"session_id": "s", "file": runner.state_dir().join("s.jsonl")});
    let mut fleet = runner.fleet();
    fleet["controller"] = overseer_record(GONE_PID as u32, "ticks:1", &server, runner.state_dir());
    fleet["controller"]["pane"] = json!(idle);
    fleet["controller"]["server_start"] = json!(server.start);
    fleet["controller"]
        .as_object_mut()
        .unwrap()
        .remove("pending");
    let mut intent = transfer_intent(Some(ph), None);
    intent["obligations"] = json!({
        "standing": [
            transfer_marker(intent.get("phase")),
            {"kind": "pane", "pane": pane, "server": server.pid, "server_start": server.start, "role": "runner"},
            {"kind": "process", "pid": runner_pid, "start": runner_start, "role": "runner"},
            {"kind": "pane", "pane": idle, "server": server.pid, "server_start": server.start, "role": "predecessor"},
            {"kind": "process", "pid": GONE_PID, "start": "ticks:1", "role": "predecessor"},
        ],
        "discharged": [{"obligation": {"kind": "receipt"}, "by": "receipt-read", "role": "runner"}],
    });
    fleet["intents"] = json!([intent]);
    runner.write_fleet(&fleet);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(report["intent"]["observation"]["note"], "pending-missing");
    assert_eq!(report["intent"]["observation"]["retired"], true);
    assert!(
        !server.panes().contains(&idle),
        "the predecessor's window is closed"
    );
    assert!(
        !server.panes().contains(&pane),
        "the runner's window is closed"
    );
    let recorded = runner.fleet()["intents"][0].clone();
    assert!(
        recorded["obligations"]["standing"]
            .as_array()
            .unwrap()
            .is_empty(),
        "every recorded obligation discharged, none dropped: {recorded}"
    );
    assert_eq!(
        recorded["obligations"]["discharged"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
}

/// An earlier job of the intent claimed it; the repeat's own job was
/// launched and never claimed, and its group identity reads live: a further
/// repeat starts no other job while that one stands.
#[test]
fn a_repeat_after_a_claimed_job_starts_no_job_while_one_stands() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let (bin, log) = sleeper_world(runner.state_dir());
    runner.tools = Some(bin);
    runner
        .env
        .push(("AGENT_RUNTIME_JOB_CLAIM_SECS".to_owned(), "1".to_owned()));
    runner
        .env
        .push(("SETSID_LOG".to_owned(), log.display().to_string()));
    let out = runner.op_fleet(&json!({"op": "stop-controller"}));
    assert_eq!(refusal_key(&out), "job-unclaimed", "{}", stderr(&out));
    let job = standing_job_pid(&runner);
    // An earlier job of this intent had claimed it.
    let mut fleet = runner.fleet();
    fleet["intents"][0]["handed_from"] = json!({"pid": 1, "start": "ticks:1"});
    runner.write_fleet(&fleet);
    let out2 = runner.op_fleet(&json!({"op": "stop-controller"}));
    let report = effect_report(&out2);
    assert_eq!(
        report["intent"]["observation"]["job"], "possibly-started",
        "{report}"
    );
    assert_eq!(
        remaining(&report["intent"]["observation"], "job")["pid"],
        job,
        "the standing group is what holds the repeat: {report}"
    );
    wait_until("the sleeper logged its launch", SETTLE, || {
        launches(&log) > 0
    });
    assert_eq!(launches(&log), 1, "a second job while the first stands");
    assert!(live(job));
    assert!(live(predecessor.pid()), "nothing retired the predecessor");
    end_sleeper(job);
}

/// Where no user manager lingers the launcher forks the job under `setsid`
/// and reads its identity from the kernel's table before it returns,
/// records it before the claim wait, and a child that exits before it
/// claims stands as its recorded group until the reconcile reads it gone by
/// that identity and discharges `job-exited`: `failed`, the request
/// removed, the predecessor it never retired standing. The child is a sleep
/// that never claims, so the claim bound is one second and the row ends the
/// child itself once the identity is recorded.
#[test]
fn a_job_is_a_setsid_group_where_no_manager_lingers_and_a_job_that_exits_before_claiming_is_read_gone_by_its_recorded_identity()
 {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let (bin, log) = sleeper_world(runner.state_dir());
    runner.tools = Some(bin);
    runner
        .env
        .push(("AGENT_RUNTIME_JOB_CLAIM_SECS".to_owned(), "1".to_owned()));
    runner
        .env
        .push(("SETSID_LOG".to_owned(), log.display().to_string()));
    let out = runner.op_fleet(&transfer_request(&server, runner.state_dir()));
    assert_eq!(refusal_key(&out), "job-unclaimed", "{}", stderr(&out));
    let intent = runner.fleet()["intents"][0].clone();
    assert_eq!(intent["outcome"], "unconfirmed", "{intent}");
    // The refusal came after the intent was persisted, and names it.
    assert!(
        stderr(&out)
            .lines()
            .next()
            .unwrap_or_default()
            .ends_with(&format!(
                " persisted_intent={}",
                intent["id"].as_str().unwrap()
            )),
        "{}",
        stderr(&out)
    );
    let job = remaining(&intent["observation"], "job").clone();
    let pid = job["pid"]
        .as_u64()
        .expect("the launcher read the child's pid") as u32;
    let start = job["start"].as_str().expect("and its start").to_owned();
    assert_eq!(start, start_of(pid), "the start the kernel reports for it");
    let id = intent["id"].as_str().unwrap().to_owned();
    let record = std::fs::read_to_string(job_record(&runner, &id)).unwrap();
    assert!(
        record.contains(&format!("pid={pid}\nstart={start}\n")),
        "the launcher's record names the identity it read: {record}"
    );
    assert!(
        record.lines().any(|l| l.starts_with("line=runner=setsid ")),
        "the setsid route, with its reason: {record}"
    );
    let request = runner
        .state_dir()
        .join("intents")
        .join(format!("{id}.request"));
    assert!(request.exists(), "the request is kept for the job");
    wait_until("the sleeper logged its launch", SETTLE, || {
        launches(&log) > 0
    });
    assert_eq!(launches(&log), 1);
    // The child exits before claiming: the reconcile reads the recorded
    // group gone and discharges the job, so the intent fails rather than
    // standing forever.
    end_sleeper(pid);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(report["intent"]["observation"]["job"], "ended");
    assert!(
        remaining(&report["intent"]["observation"], "job").is_null(),
        "the exited job is discharged: {report}"
    );
    assert!(!request.exists(), "the request is removed with the outcome");
    assert!(live(predecessor.pid()), "nothing retired the predecessor");
}

#[test]
fn a_unit_start_whose_reply_and_state_read_are_lost_keeps_the_unit_standing() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (bin, env) = watch_world(runner.state_dir());
    // The manager starts the unit and its reply is lost: the start answers
    // a failure, and the manager refuses the state read that follows.
    let launcher = bin.join("systemd-run");
    let text = std::fs::read_to_string(&launcher).unwrap();
    let started = text
        .strip_suffix("exit 0\n")
        .expect("the fake ends on its answer");
    write_executable(&launcher, format!("{started}exit 1\n"));
    write_executable(&bin.join("systemctl"), "#!/bin/bash\nexit 1\n");
    runner.tools = Some(bin.clone());
    runner
        .env
        .push(("AGENT_RUNTIME_JOB_CLAIM_SECS".to_owned(), "1".to_owned()));
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let report = effect_report(&runner.op_fleet_env(
        &json!({
            "op": "start-controller",
            "controller": pending(runner.state_dir()),
            // The start's reach joins the words as the sleeper's ignored
            // arguments.
            "watch": ["sh", "-c", "exec sleep 30", "sleeper"],
        }),
        &env,
    ));
    let units: Vec<std::path::PathBuf> = std::fs::read_dir(bin.join("units"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(units.len(), 1, "the manager started one unit: {units:?}");
    let pid: u32 = std::fs::read_to_string(&units[0])
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let unit_ran = live(pid);
    end_sleeper(pid);
    assert!(unit_ran, "the unit the manager started ran");
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    let unit = units[0].file_name().unwrap().to_str().unwrap();
    let standing = report["intent"]["obligations"]["standing"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        standing
            .iter()
            .any(|o| o["kind"] == "job-unit" && o["unit"] == unit),
        "the unit stands as the job's obligation: {report}"
    );
}

/// `orch-runtime launch-job` and `stop-job` in `dir` with `path` as `PATH`
/// where a row names one, the mailbox and a tmux socket no server holds
/// planted in `dir`.
fn job_verb(dir: &Path, path: Option<&Path>, args: &[&str]) -> std::process::Output {
    let mut command = isolated();
    command
        .args(args)
        .current_dir(dir)
        .env("LANE_MAIL_CLI", lane_mail())
        .env("TMUX", format!("{},0,0", dir.join("tmux.sock").display()));
    if let Some(path) = path {
        command.env("PATH", path);
    }
    command.output().unwrap()
}

/// A job `launch-job` starts where no manager lingers runs as a `setsid`
/// group: the reply names the identity the record holds, the command's
/// standard error lands in the run's log, and `stop-job` ends the group by
/// that record, then answers `stopped: null` once nothing runs. A record
/// naming no identity, as an unread launch leaves it, is refused, never
/// read as stopped.
#[test]
fn a_launched_job_runs_as_its_recorded_group_and_stop_job_ends_it_by_that_record() {
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("wait.runner");
    let log = dir.path().join("wait.log");
    let out = job_verb(
        dir.path(),
        None,
        &[
            "launch-job",
            "--name",
            "wait-row",
            "--run",
            "wait",
            "--",
            "sh",
            "-c",
            "printf '%s\\n' job-stderr >&2; exec sleep 60",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let job = reply(&out)["result"].clone();
    assert_eq!(job["launch"], "started", "{job}");
    assert_eq!(job["runner"], "setsid", "{job}");
    let pid = job["pid"].as_u64().expect("the group's pid") as u32;
    assert_eq!(job["start"], start_of(pid), "{job}");
    let text = std::fs::read_to_string(&record).unwrap();
    assert!(
        text.contains(&format!("pid={pid}\nstart={}\n", start_of(pid))),
        "{text}"
    );
    wait_until("the job's stderr", secs(10), || {
        std::fs::read_to_string(&log).is_ok_and(|t| t.lines().any(|l| l == "job-stderr"))
    });
    let stop = |record: &str| job_verb(dir.path(), None, &["stop-job", "--record", record]);
    let out = stop("wait.runner");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(reply(&out)["result"]["stopped"], "setsid");
    wait_until("the stopped job ended", secs(10), || !live(pid));
    let out = stop("wait.runner");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        reply(&out)["result"]["stopped"].is_null(),
        "{}",
        stderr(&out)
    );
    std::fs::write(
        dir.path().join("unread.runner"),
        "runner=setsid\nline=runner=setsid reason=no-linger\n",
    )
    .unwrap();
    assert_eq!(refusal_key(&stop("unread.runner")), "stop-unreadable");
}

/// A job a confined lane starts stays inside the lane's wrapper: under the
/// wrapper's words `launch-job` takes `setsid` for the reason `confined`
/// before asking any manager, and the job's write to the home is refused.
/// The row's own `loginctl` answers that no manager lingers, so no row
/// path reaches the operator's manager. Its root is outside `/tmp`, which
/// the wrapper replaces with a private one.
#[test]
#[cfg(target_os = "linux")]
fn a_job_launched_inside_the_wrapper_stays_inside_and_says_confined() {
    use agent_runtime::Harness;
    use agent_runtime::confine::{self, Confinement, Grants, Host};
    use agent_runtime::launch::LaunchCommand;
    use std::path::PathBuf;

    const ROOT: &str = "ORCH_TEST_CONFINED_JOB_ROOT";
    let Some(root) = std::env::var_os(ROOT).map(PathBuf::from) else {
        let (_dir, root) = outside_tmp();
        let out = program(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "a_job_launched_inside_the_wrapper_stays_inside_and_says_confined",
                "--nocapture",
            ])
            .env(ROOT, &root)
            .env("HOME", root.join("home"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("test result: ok. 1 passed;"),
            "{stdout}{}",
            stderr(&out)
        );
        return;
    };
    let [home, wt, bin] = ["home", "wt", "bin"].map(|n| root.join(n));
    for dir in [&home, &wt, &bin] {
        std::fs::create_dir_all(dir).unwrap();
    }
    write_executable(&bin.join("loginctl"), "#!/bin/sh\necho no\n");
    write_executable(
        &bin.join("systemd-run"),
        "#!/bin/sh\necho 'systemd-run: planted refusal' >&2\nexit 1\n",
    );
    let harness = bin.join("harness");
    write_executable(
        &harness,
        format!(
            r#"#!/bin/sh
exec '{orch}' --no-private-env launch-job --name confined-row --run '{wt}/job' -- sh -c 'touch "$HOME/x" 2>/dev/null && echo home=written || echo home=refused' > '{wt}/reply.json'
"#,
            orch = binary().display(),
            wt = wt.display(),
        ),
    );
    let grants = Grants {
        readable: vec![bin.clone(), binary()],
        writable: vec![wt.clone()],
        seats: Vec::new(),
        seat_mounts: Vec::new(),
        shared_sqlite: None,
        network: None,
        read_only: Vec::new(),
        runtime_dir: None,
        sockets: Vec::new(),
        desktop: false,
        kvm: false,
        gh_token: None,
        copilot_token: None,
        unconfined: None,
        launcher: None,
        file: root.join("grants.json"),
    };
    let confinement = confine::confinement(Host::Linux, Harness::Claude, &grants).unwrap();
    assert!(matches!(confinement, Confinement::Confined { .. }));
    let command = LaunchCommand {
        program: harness.to_str().unwrap().into(),
        args: Vec::new(),
        env: Default::default(),
        env_remove: Vec::new(),
        env_files: Default::default(),
        cwd: wt.clone(),
        brief_arg: None,
        brief_path: None,
        confinement: Some(confinement),
        copilot_model_list_unavailable: None,
    };
    let start = command.prepare_tmux().unwrap();
    start.publish_inputs().unwrap();
    let out = program("bash")
        .arg("-c")
        .arg(&start.line)
        .env("HOME", &home)
        .env("PATH", tool_path(&[&bin]))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let launched: Value =
        serde_json::from_str(&std::fs::read_to_string(wt.join("reply.json")).unwrap()).unwrap();
    assert_eq!(launched["result"]["runner"], "setsid", "{launched}");
    wait_until("the job's exit", secs(30), || wt.join("job.exit").exists());
    let record = std::fs::read_to_string(wt.join("job.runner")).unwrap();
    assert!(
        record
            .lines()
            .filter_map(|l| l.strip_prefix("line="))
            .any(|l| l
                .split(' ')
                .take(2)
                .eq(["runner=setsid", "reason=confined"])),
        "{record}"
    );
    let log = std::fs::read_to_string(wt.join("job.log")).unwrap();
    assert!(log.lines().any(|l| l == "home=refused"), "{log}");
    assert!(!home.join("x").exists());
}

/// Under a lingering manager `launch-job` starts a unit and answers 0 with
/// the unit its record names, which `stop-job` stops; a start whose answer
/// is lost while the manager cannot say whether it holds the unit answers
/// 75, possibly started, so its caller starts nothing again.
#[test]
fn a_launched_unit_is_started_or_possibly_started_and_never_refused_while_the_manager_may_hold_it()
{
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for fake in ["systemd-run", "systemctl", "loginctl"] {
        write_executable(
            &bin.join(fake),
            std::fs::read_to_string(fixtures().join("cutover-fakes").join(fake)).unwrap(),
        );
    }
    let path = tool_path(&[bin.as_path()]);
    let launch = || {
        job_verb(
            dir.path(),
            Some(Path::new(&path)),
            &[
                "launch-job",
                "--name",
                "wait-row",
                "--run",
                "wait",
                "--",
                "sleep",
                "60",
            ],
        )
    };
    let out = launch();
    assert!(out.status.success(), "{}", stderr(&out));
    let job = reply(&out)["result"].clone();
    assert_eq!(job["launch"], "started", "{job}");
    assert_eq!(job["runner"], "systemd", "{job}");
    let unit = job["unit"].as_str().unwrap().to_owned();
    assert!(unit.starts_with("orch-wait-row-"), "{unit}");
    assert!(bin.join("units").join(&unit).is_file(), "{unit}");
    let out = job_verb(
        dir.path(),
        Some(Path::new(&path)),
        &["stop-job", "--record", "wait.runner"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(reply(&out)["result"]["stopped"], "systemd");
    // The manager starts the unit and its reply is lost: the start answers
    // a failure, and the manager refuses the state read that follows.
    let launcher = bin.join("systemd-run");
    let text = std::fs::read_to_string(&launcher).unwrap();
    let started = text
        .strip_suffix("exit 0\n")
        .expect("the fake ends on its answer");
    write_executable(&launcher, format!("{started}exit 1\n"));
    write_executable(&bin.join("systemctl"), "#!/bin/bash\nexit 1\n");
    let out = launch();
    let units: Vec<std::path::PathBuf> = std::fs::read_dir(bin.join("units"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(units.len(), 1, "the manager started one unit: {units:?}");
    let pid: u32 = std::fs::read_to_string(&units[0])
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // The unit's leader is the job, whose command runs in its group.
    let _ = std::process::Command::new("kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .status();
    wait_until("the unit's group ended", secs(10), || !live(pid));
    assert_eq!(out.status.code(), Some(75), "{}", stderr(&out));
    assert_eq!(reply(&out)["result"]["launch"], "unanswered");
}

#[test]
fn an_overseers_detached_job_publishes_its_unit_and_exit_to_the_fleet_watch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    git_checkout(&root);
    for args in [
        &["config", "gc.auto", "0"][..],
        &["config", "maintenance.auto", "false"][..],
        &["commit", "-q", "--allow-empty", "-m", "base"][..],
        &["worktree", "add", "-q", "--detach", "lane", "HEAD"][..],
    ] {
        let git = program("git")
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(git.status.success(), "git {args:?}: {}", stderr(&git));
    }
    let linked = root.join("lane");
    let bin = root.join("bin");
    let default_state = root.join("tmp");
    for directory in [&bin, &default_state, &root.join("other-state")] {
        std::fs::create_dir_all(directory).unwrap();
    }
    std::fs::write(
        default_state.join("oversee-watch.log"),
        "EVENT handoff KEN-1\n",
    )
    .unwrap();
    for fake in ["systemd-run", "systemctl", "loginctl"] {
        write_executable(
            &bin.join(fake),
            std::fs::read_to_string(fixtures().join("cutover-fakes").join(fake)).unwrap(),
        );
    }
    let path = tool_path(&[bin.as_path()]);
    for (checkout, name, flags, exit, next_line, publishes) in [
        (&root, "home-default", &[][..], 3, "2", true),
        (&linked, "lane-default", &[][..], 3, "3", false),
        (
            &linked,
            "home-explicit",
            &["--state-dir", "other-state"][..],
            0,
            "1",
            true,
        ),
    ] {
        let run_dir = checkout.join("home run");
        std::fs::create_dir_all(&run_dir).unwrap();
        let run = format!("home run/{name}");
        let exit_arg = exit.to_string();
        let args = [
            "launch-job",
            "--name",
            name,
            "--run",
            &run,
            "--",
            "/bin/sh",
            "-c",
            "exit \"$1\"",
            "sh",
            &exit_arg,
        ];
        let out = job_verb(checkout, Some(Path::new(&path)), &[flags, &args].concat());
        assert!(out.status.success(), "{}", stderr(&out));
        let started = &reply(&out)["result"];
        assert_eq!(started["runner"], "systemd");
        let unit = started["unit"].as_str().unwrap();
        let pid = lines_of(&bin.join("units").join(unit))[0].parse().unwrap();
        wait_until("the detached job ended", secs(10), || !live(pid));
        assert_eq!(lines_of(&checkout.join(format!("{run}.exit"))), [exit_arg]);
        let read = ["watch", "log", "--fleet", "--since", next_line];
        let out = job_verb(checkout, None, &[flags, &read].concat());
        assert!(out.status.success(), "{}", stderr(&out));
        let response = reply(&out);
        let lines = response["result"]["lines"].as_array().unwrap();
        if !publishes {
            assert!(lines.is_empty(), "{lines:?}");
            continue;
        }
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0]["n"], next_line.parse::<u64>().unwrap());
        let payload = lines[0]["line"]
            .as_str()
            .unwrap()
            .strip_prefix("EVENT job-ended ")
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(payload).unwrap(),
            json!({"name": name, "unit": unit, "exit": exit, "run_dir": run_dir})
        );
    }
}

/// A launch that starts nothing is refused `job-launch-failed` at exit 1:
/// a host with neither `systemd-run` nor `setsid`, whose record the
/// launcher closes as nothing started, and a record that cannot be written.
#[test]
fn a_launch_that_starts_nothing_is_refused_and_its_record_says_nothing_runs() {
    let dir = tempfile::tempdir().unwrap();
    let empty = dir.path().join("no-tools");
    std::fs::create_dir_all(&empty).unwrap();
    for (run, path) in [("wait", Some(empty.as_path())), ("missing/wait", None)] {
        let out = job_verb(
            dir.path(),
            path,
            &[
                "launch-job",
                "--name",
                "wait-row",
                "--run",
                run,
                "--",
                "sleep",
                "60",
            ],
        );
        assert_eq!(out.status.code(), Some(1), "{run}: {}", stderr(&out));
        assert_eq!(refusal_key(&out), "job-launch-failed", "{run}");
    }
    let text = std::fs::read_to_string(dir.path().join("wait.runner")).unwrap();
    assert!(
        text.lines().any(|l| l == "status=setsid-unrun"),
        "the record says nothing runs: {text}"
    );
}

/// `orch-runtime launch-job` in `root`, a checkout of its own, with `mail`
/// as the mailbox program; the job's pid once the launch answers.
fn job_in(root: &Path, mail: &Path, args: &[&str]) -> u32 {
    let out = isolated()
        .args(args)
        .current_dir(root)
        .env("LANE_MAIL_CLI", mail)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let job = reply(&out)["result"].clone();
    assert_eq!(job["launch"], "started", "{job}");
    job["pid"].as_u64().expect("the job's pid") as u32
}

/// The lines of a file the row reads whole.
fn lines_of(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_review_deadline_records_only_a_confirmed_stop_and_preserves_the_original_log_and_exit() {
    const WARNING: &str = "warning: Falling back from WebSockets to HTTPS transport. stream disconnected before completion: Attack attempt detected";
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let stop = |run: &str| job_verb(root, None, &["stop-job", "--review-run", run]);

    let out = job_verb(
        root,
        None,
        &[
            "launch-job",
            "--name",
            "review-denied",
            "--run",
            "denied",
            "--",
            "sh",
            "-c",
            "printf '%s\\n' \"$@\" >&2; exec sleep 30",
            "sh",
            WARNING,
            "ERROR: Reconnecting... 1/5",
            "ERROR: Reconnecting... 2/5",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let pid = reply(&out)["result"]["pid"].as_u64().unwrap() as u32;
    let log = root.join("denied.log");
    wait_until("the HTTPS retries are in the log", secs(10), || {
        lines_of(&log)
            .last()
            .is_some_and(|line| line == "ERROR: Reconnecting... 2/5")
    });
    assert!(
        live(pid),
        "the reviewer is still running after the retry log"
    );
    assert!(!root.join("denied.exit").exists());
    let original = std::fs::read(&log).unwrap();
    let out = stop("denied");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(reply(&out)["result"]["stopped"], "setsid");
    assert!(!live(pid), "the exit represents a terminal job");
    assert_eq!(lines_of(&root.join("denied.exit")), ["124"]);
    assert_eq!(std::fs::read(log).unwrap(), original);
    assert!(
        lines_of(&root.join("denied.log"))[1..]
            .iter()
            .any(|line| line == WARNING)
    );

    git_checkout(root);
    let mail = root.join("lane-mail");
    write_executable(&mail, "#!/bin/sh\n: > \"$0.started\"\nexec sleep 30\n");
    let pid = job_in(
        root,
        &mail,
        &[
            "launch-job",
            "--name",
            "review-healthy",
            "--run",
            "healthy",
            "--owner",
            "KEN-1",
            "--",
            "sh",
            "-c",
            "printf '%s\\n' \"$1\" >&2; printf '%s\\n' '{\"verdict\":\"pass\"}' > healthy.json",
            "sh",
            WARNING,
        ],
    );
    wait_until(
        "the healthy review recorded its exit and started its notice",
        secs(10),
        || root.join("lane-mail.started").exists(),
    );
    let out = stop("healthy");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(reply(&out)["result"]["stopped"], "setsid");
    assert!(!live(pid), "the stop also ended the blocked notice");
    assert_eq!(lines_of(&root.join("healthy.exit")), ["0"]);
    assert_eq!(
        lines_of(&root.join("healthy.json")),
        [r#"{"verdict":"pass"}"#]
    );
    assert!(
        lines_of(&root.join("healthy.log"))
            .iter()
            .any(|line| line == WARNING)
    );

    std::fs::write(root.join("unread.runner"), "runner=setsid\n").unwrap();
    assert_eq!(refusal_key(&stop("unread")), "stop-unreadable");
    assert!(!root.join("unread.exit").exists());
    assert!(reply(&stop("missing"))["result"]["stopped"].is_null());
    assert!(!root.join("missing.exit").exists());
}

/// A job launched for its owner writes the runner line, the command's
/// output and its exit code, then appends one `job-end` note naming them
/// to the owner lane's inbox through the shipped mailbox, and says so
/// on its log's last line. A job launched for no owner writes the same
/// files and sends nothing. A launched job and a validation run both wake
/// the lane on completion without generating directive events.
#[test]
fn a_job_launched_for_its_owner_appends_one_end_notice_to_the_owners_inbox_and_one_for_none_sends_nothing()
 {
    if !isolated_row(
        "a_job_launched_for_its_owner_appends_one_end_notice_to_the_owners_inbox_and_one_for_none_sends_nothing",
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("work");
    std::fs::create_dir_all(root.join("home")).unwrap();
    let mail = real_mail(&root);
    let out = job_verb(&root, None, &["state", "init", "--fleet"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let fleet = agent_runtime::record::fleet_path(&root.join("tmp"));
    let mut state: Value = serde_json::from_slice(&std::fs::read(&fleet).unwrap()).unwrap();
    state["lanes"] = json!([{
        "item": "KEN-1", "harness": "claude", "kind": "local",
        "status": "running", "mail_root": root,
    }]);
    std::fs::write(&fleet, serde_json::to_vec(&state).unwrap()).unwrap();
    let inbox = root.join("tmp/lane-mail/KEN-1/to-lane.jsonl");
    let command = ["--", "sh", "-c", "echo hi; exit 3"];
    let unowned = [
        &["launch-job", "--name", "free-row", "--run", "free"][..],
        &command[..],
    ]
    .concat();
    let pid = job_in(&root, &mail, &unowned);
    wait_until("the unowned job ended", secs(30), || !live(pid));
    // The job reads its record's runner line as it starts, which may be
    // before the launcher adds the identity it reads after the start.
    let ran = |word: &str| {
        let line = lines_of(&root.join(format!("{word}.runner")))
            .iter()
            .find_map(|l| l.strip_prefix("line=").map(str::to_owned))
            .expect("the record's runner line");
        let mut log = lines_of(&root.join(format!("{word}.log")));
        assert!(
            !log.is_empty() && log[0].starts_with("runner=setsid") && line.starts_with(&log[0]),
            "{word}: {line} / {log:?}"
        );
        log.remove(0);
        log
    };
    assert_eq!(ran("free"), ["hi"]);
    assert_eq!(lines_of(&root.join("free.exit")), ["3"]);
    assert!(lines_of(&inbox).is_empty(), "no owner, no notice");
    assert!(!root.join("tmp/oversee-watch.log").exists());
    let owned = [
        &[
            "launch-job",
            "--name",
            "owned-row",
            "--run",
            "owned",
            "--owner",
            "KEN-1",
        ][..],
        &command[..],
    ]
    .concat();
    let pid = job_in(&root, &mail, &owned);
    wait_until("the owned job ended", secs(30), || !live(pid));
    assert_eq!(ran("owned"), ["hi", "job-end-notice=sent"]);
    assert_eq!(lines_of(&root.join("owned.exit")), ["3"]);
    let sent = lines_of(&inbox);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let notice: Value = serde_json::from_str(&sent[0]).unwrap();
    assert_eq!(
        notice["text"],
        format!(
            "job-end name=owned-row exit=3 log={} exit-file={}",
            root.join("owned.log").display(),
            root.join("owned.exit").display()
        ),
        "{notice}"
    );
    assert_eq!(notice["delivery_id"], "job-owned-row", "{notice}");
    assert_end_notice_wakes_without_directive_events(&root, &mail, &fleet, &notice, "launch-job");

    install_orch_scripts(&root);
    let round = "1769600000123456789-1837";
    let item = item_record(&root.join("tmp"), "KEN-1");
    let state = json!({
        "issue_id": "KEN-1", "worktree": root, "dev_round_id": round,
        "stages": [{"kind": "dev", "round_id": round, "start": 1769600000}],
    });
    std::fs::write(&item, state.to_string()).unwrap();
    let request = root.join("tmp/admit-validation.json");
    std::fs::write(
        &request,
        json!({"op": "record-validation-admission", "round_id": round}).to_string(),
    )
    .unwrap();
    let admitted = job_verb(
        &root,
        None,
        &[
            "op",
            "--item",
            "KEN-1",
            "--request",
            request.to_str().unwrap(),
        ],
    );
    assert!(admitted.status.success(), "{}", stderr(&admitted));
    let admission = reply(&admitted);
    let run_id = admission["result"]["report"]["run_id"].as_str().unwrap();
    let validated = isolated()
        .args([
            "validate",
            "entry",
            "--worktree",
            root.to_str().unwrap(),
            "--foreground",
            "--validate-mode",
            "full",
            "--poll",
            "1",
            "--run-id",
            run_id,
        ])
        .current_dir(&root)
        .env("DEV_VALIDATE_CMD", "true")
        .env("LANE_MAIL_CLI", &mail)
        .output()
        .unwrap();
    assert!(validated.status.success(), "{}", stderr(&validated));
    let sent = lines_of(&inbox);
    assert_eq!(sent.len(), 3, "{sent:?}");
    let notice: Value = serde_json::from_str(&sent[2]).unwrap();
    assert_eq!(
        notice["delivery_id"],
        format!("validate-{run_id}"),
        "{notice}"
    );
    assert_end_notice_wakes_without_directive_events(&root, &mail, &fleet, &notice, "validate");
}

fn assert_end_notice_wakes_without_directive_events(
    root: &Path,
    mail: &Path,
    fleet: &Path,
    notice: &Value,
    source: &str,
) {
    use std::process::Stdio;

    use agent_runtime::clock::epoch_secs;
    use orch_runtime::mailbox::Mailbox;
    use orch_runtime::schedule::Duty;
    use orch_runtime::watch::mail::{Config, MailDuty};
    use orch_runtime::watch::wake::UNREAD_KIND;
    use orch_runtime::watch::{Baseline, Event, Tick};

    let lane_mail = |args: &[&str]| {
        let mut command = program(mail);
        command
            .current_dir(root)
            .args(args)
            .args(["--item", "KEN-1"]);
        command
    };
    let mut monitor = Owned(
        lane_mail(&["watch", "--once"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    wait_until("the end note woke the mailbox monitor", secs(30), || {
        monitor.0.try_wait().unwrap().is_some_and(|status| {
            assert!(status.success(), "lane-mail watch: {status}");
            true
        })
    });
    let announcement = std::io::read_to_string(monitor.0.stdout.take().unwrap()).unwrap();
    let mut lines = announcement.lines();
    assert_eq!(lines.next(), Some("lane-mail: mail=KEN-1 new=1"));
    let read = lines.last().expect("the monitor's inbox command");
    let expected = program("/bin/bash")
        .args([
            "-c",
            "printf '%q inbox --item KEN-1 --root %q' \"$1\" \"$2\"",
            "bash",
        ])
        .arg(shipped_mail())
        .arg(root.canonicalize().unwrap())
        .output()
        .unwrap();
    assert!(expected.status.success(), "{}", stderr(&expected));
    assert_eq!(read.as_bytes(), expected.stdout);

    let mut duty = MailDuty::new(
        Mailbox::new(mail.to_owned()),
        Config {
            fleet: fleet.to_owned(),
            common_root: root.to_owned(),
            request: root.join("mail-request"),
            snapshots: root.join("mail-snapshots"),
            interval: secs(1),
            mark_repeat: 1,
            unread: secs(1),
            tracker_asks: false,
        },
    );
    let clock = FakeClock::new();
    let start = Instant::now();
    let wall = epoch_secs(notice["at"].as_str().unwrap()).unwrap() + 1;
    let mut baseline = Baseline::default();
    let mut directive_events = |baseline: &mut Baseline, elapsed| {
        let (pass, refused) = duty
            .turn(&Tick {
                duty: Duty::Mail,
                now: start + secs(elapsed),
                wall: wall + elapsed,
                baseline,
                clock: &clock,
            })
            .unwrap();
        assert!(refused.is_empty(), "mail duty: {refused:?}");
        for change in pass.changes {
            baseline.apply(change);
        }
        pass.events
            .into_iter()
            .filter(|e| {
                matches!(
                    e,
                    Event::DirectiveRead { .. } | Event::DirectiveUnread { .. }
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        directive_events(&mut baseline, 0),
        [],
        "the unread {source} note has no directive event"
    );
    assert!(
        baseline.get(UNREAD_KIND, "KEN-1").is_some(),
        "{source} wakes the lane"
    );

    let directive = root.join("directive.txt");
    std::fs::write(&directive, format!("Read the {source} log.\n")).unwrap();
    let sent = lane_mail(&["send", "--directive", "--file", directive.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(sent.status.success(), "{}", stderr(&sent));
    let inbox = program("/bin/bash")
        .args(["-c", read])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(inbox.status.success(), "{}", stderr(&inbox));
    let mail: Vec<Value> = String::from_utf8(inbox.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(mail[0]["id"], notice["id"]);
    assert_eq!(mail[1]["kind"], "directive");
    assert_eq!(
        directive_events(&mut baseline, 1),
        [Event::DirectiveRead {
            item: "KEN-1".into(),
            id: mail[1]["id"].as_str().unwrap().into()
        }],
        "only the instruction has a directive-read event after {source}"
    );
    assert_eq!(notice["kind"], "data", "{notice}");
    assert_eq!(notice["source"], source, "{notice}");
}

/// A job whose owner's mailbox refuses the notice by its keyed line still
/// stands on its exit file, and its log's last line says the notice went
/// unsent with the refusal.
#[test]
fn a_job_whose_end_notice_is_refused_keeps_its_exit_and_says_unsent_in_its_log() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("work");
    std::fs::create_dir_all(&root).unwrap();
    git_checkout(&root);
    let mail = dir.path().join("lane-mail");
    write_executable(
        &mail,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$0.log\"\nprintf 'lane-mail: root-unresolved=KEN-1\\nThe lane root could not be resolved. Pass --root.\\n' >&2\nexit 2\n",
    );
    let pid = job_in(
        &root,
        &mail,
        &[
            "launch-job",
            "--name",
            "refused-row",
            "--run",
            "refused",
            "--owner",
            "KEN-1",
            "--",
            "sh",
            "-c",
            "echo done",
        ],
    );
    wait_until("the job ended", secs(30), || !live(pid));
    assert_eq!(lines_of(&root.join("refused.exit")), ["0"]);
    let log = lines_of(&root.join("refused.log"));
    let mark = log.last().cloned().unwrap_or_default();
    assert!(
        mark.starts_with("job-end-notice=unsent:") && mark.contains("root-unresolved=KEN-1"),
        "{log:?}"
    );
    let calls = lines_of(&dir.path().join("lane-mail.log"));
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(
        calls[0].starts_with("send --item KEN-1 --data launch-job --file ")
            && calls[0].ends_with(" --delivery-id job-refused-row"),
        "{calls:?}"
    );
}

#[test]
fn a_dead_recovery_whose_transfer_fails_is_said_and_asked_once_more_then_reported() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-unconfirmed");
    runner.verify = Some(1);
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let (bin, env) = watch_world(&work);
    runner.tools = Some(bin);
    runner.env.extend(env);
    let pane = server.open_window("overseer", &work, "bash --norc --noprofile");
    let agent_runtime::reading::Reading::Live(fields) = agent_runtime::host::pane_fields(
        &agent_runtime::host::server(&server.socket).unwrap(),
        &pane,
    ) else {
        panic!("the overseer's pane reads")
    };
    let ended = Owned::sleep();
    let mut record = overseer_record(ended.pid(), &ended.start(), &server, &work);
    drop(ended);
    record["pane"] = json!(pane);
    record["window"] = json!(fields.pane.window);
    record["server_start"] = json!(server.start);
    record.as_object_mut().unwrap().remove("launch_line");
    let mut fleet = runner.fleet();
    fleet["controller"] = record;
    runner.write_fleet(&fleet);
    let state = work.join(agent_runtime::record::FLEET_FILE_NAME);
    let paths = orch_runtime::watch::claim::Paths::of(&state).unwrap();
    let err = work.join("watch.err");
    let mut watch = isolated();
    watch
        .args(["--state-dir", &work.display().to_string()])
        .args(["watch", "run", "--file", &state.display().to_string()])
        .args(watch_reach(&runner, &work))
        .args(["--interval", "1", "--since", "2026-01-01T00:00:00Z"])
        .current_dir(&work)
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&err).unwrap());
    runner.apply_env(&mut watch);
    let mut watch = Owned(watch.spawn().expect("watch run"));
    let transfers = |runner: &Runner| -> Vec<Value> {
        runner.fleet()["intents"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|i| i["op"] == "request-transfer")
            .collect()
    };
    let key = format!("{} {pane}", server.pid);
    let row = || {
        orch_runtime::watch::Baseline::load(&paths.baseline)
            .ok()
            .and_then(|b| b.get("overseer-dead", &key).map(str::to_owned))
    };
    // The watch is stopped before any assertion, so a failing row leaves no
    // watch running.
    let deadline = Instant::now() + Duration::from_secs(120);
    while row().as_deref() != Some("reported") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let reported = row();
    let asked = transfers(&runner);
    let said = std::fs::read_to_string(&err).unwrap_or_default();
    stop_live_watch(&runner, &state);
    let _ = watch.0.wait();
    assert_eq!(reported.as_deref(), Some("reported"), "{said}");
    assert_eq!(
        asked.len(),
        2,
        "the failed transfer is asked once more: {asked:?}"
    );
    for intent in &asked {
        assert_eq!(intent["outcome"], "failed", "{intent}");
        assert_eq!(
            intent["observation"]["note"], "successor-not-ready",
            "{intent}"
        );
    }
    for (attempt, retry) in [(1, "pending"), (2, "exhausted")] {
        let line = format!(
            "overseer-relaunch-failed pane={pane} attempt={attempt} retry={retry} step=successor-not-ready"
        );
        assert_eq!(
            said.lines().filter(|l| *l == line).count(),
            1,
            "each failed transfer is said once: {said}"
        );
    }
}

#[test]
fn a_brief_refused_before_its_paste_is_typed_on_the_repeat_and_one_whose_paste_went_unanswered_never_twice()
 {
    // (the tmux verb refused once, the note, the repeat's outcome, the
    // turns the runner recorded after the repeat)
    let cases = [
        ("load-buffer", "brief-unsent", "confirmed", 1),
        ("paste-buffer", "brief-undelivered", "unconfirmed", 0),
    ];
    for (verb, note, repeat, turns) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.verify = Some(3);
        runner.init_fleet();
        let work = runner.state_dir();
        let tools = work.join("refusing-tools");
        std::fs::create_dir(&tools).unwrap();
        // The first launch types its line through load-buffer and
        // paste-buffer; the brief is the second of each, refused once.
        let shim = tools.join("tmux");
        let body = r#"#!/bin/bash
set -eu
for arg in "$@"; do
  if [ "$arg" = "__VERB__" ]; then
    count=0
    [ ! -f "$REFUSE_COUNT" ] || count="$(cat "$REFUSE_COUNT")"
    count=$((count + 1))
    printf '%s\n' "$count" > "$REFUSE_COUNT"
    if [ "$count" -eq 2 ]; then
      printf 'refused: %s\n' "$arg" >&2
      exit 1
    fi
  fi
done
exec "__TMUX__" "$@"
"#;
        write_executable(
            &shim,
            body.replace("__VERB__", verb)
                .replace("__TMUX__", &which_tmux()),
        );
        runner.env.push((
            "REFUSE_COUNT".to_owned(),
            work.join("refuse-count").display().to_string(),
        ));
        runner.tools = Some(tools);
        let request = json!({"op": "start-controller", "controller": pending(runner.state_dir())});
        let first = effect_report(&runner.op_fleet(&request));
        assert_eq!(first["intent"]["outcome"], "unconfirmed", "{verb}: {first}");
        assert_eq!(
            first["intent"]["observation"]["note"], note,
            "{verb}: {first}"
        );
        assert!(
            runner
                .stub_turns(runner.state_dir(), runner.state_dir())
                .is_empty(),
            "{verb}: no turn before the repeat"
        );
        let second = effect_report(&runner.op_fleet(&request));
        assert_eq!(second["intent"]["outcome"], repeat, "{verb}: {second}");
        assert_eq!(
            runner
                .stub_turns(runner.state_dir(), runner.state_dir())
                .len(),
            turns,
            "{verb}: the brief typed once at most"
        );
    }
}

#[test]
fn a_transfer_asked_with_effect_exit_answers_its_jobs_outcome_not_its_start() {
    // A successor that never draws its composer fails before retirement,
    // the predecessor kept, status 3 with the job's note; one at its
    // composer is up under its recorded identity, status 0, and the job
    // goes on to retire the predecessor once this caller has exited.
    for (stub, code) in [("stub-unconfirmed", 3), ("stub-confirm", 0)] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, stub);
        // Only the row that fails waits its bound out.
        runner.verify = (code == 3).then_some(1);
        runner.init_fleet();
        let predecessor = Owned::sleep();
        plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
        let path = runner.state_dir().join("transfer.json");
        std::fs::write(
            &path,
            serde_json::to_vec(&transfer_request(&server, runner.state_dir())).unwrap(),
        )
        .unwrap();
        let mut op = isolated();
        op.args(["--state-dir", &runner.state_dir().display().to_string()])
            .args(["op", "--fleet", "--effect-exit", "--request"])
            .arg(&path);
        runner.apply_env(&mut op);
        let out = op.output().unwrap();
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        assert_eq!(
            out.status.code(),
            Some(code),
            "{stub}: {reply}\n{}",
            stderr(&out)
        );
        assert_eq!(
            reply["result"]["effect"]["started"], "transfer-started",
            "{stub}: {reply}"
        );
        let settled = &reply["result"]["settled"];
        if code == 3 {
            assert_eq!(settled["outcome"], "failed", "{stub}: {reply}");
            assert_eq!(
                settled["observation"]["note"], "successor-not-ready",
                "{stub}: {reply}"
            );
            assert!(live(predecessor.pid()), "the predecessor keeps running");
        } else {
            assert!(
                settled["outcome"] == "confirmed" || settled["phase"]["identity"].is_object(),
                "{stub}: the successor stands under its identity: {reply}"
            );
            let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
            assert_eq!(intent["outcome"], "confirmed", "{stub}: {intent}");
        }
    }
}

#[test]
fn a_notice_whose_send_got_no_answer_is_sent_once_more_by_the_heartbeat_and_never_by_a_walk() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-unconfirmed");
    runner.verify = Some(1);
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let (bin, env) = watch_world(&work);
    runner.tools = Some(bin);
    runner.env.extend(env);
    // The mailbox's first notice runs to its end and then ends by a signal
    // before its answer reaches the caller; every later call answers.
    let sends = work.join("notices.log");
    let lost = work.join("notice-lost");
    let mailbox = work.join("lane-mail-lossy");
    write_executable(
        &mailbox,
        format!(
            "#!/bin/bash\nif [ \"${{1:-}}\" = notice ]; then\n  printf 'notice\\n' >> '{sends}'\n  out=\"$('{mail}' \"$@\")\" || exit $?\n  if [ ! -e '{lost}' ]; then : > '{lost}'; kill -KILL $$; fi\n  printf '%s\\n' \"$out\"\n  exit 0\nfi\nexec '{mail}' \"$@\"\n",
            sends = sends.display(),
            lost = lost.display(),
            mail = lane_mail().display(),
        ),
    );
    runner
        .env
        .push(("LANE_MAIL_CLI".to_owned(), mailbox.display().to_string()));
    let sent = || {
        std::fs::read_to_string(&sends)
            .unwrap_or_default()
            .lines()
            .count()
    };
    let mark = |runner: &Runner| {
        runner.fleet()["intents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["op"] == "request-transfer")
            .map(|i| i["notice"]["owner"].as_str().unwrap_or("").to_owned())
            .unwrap_or_default()
    };
    // A transfer whose successor never draws fails and owes its notice; the
    // send gets no answer.
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    runner.transfer_started(&transfer_request(&server, &work));
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert!(
        mark(&runner).starts_with("unanswered:"),
        "{}",
        mark(&runner)
    );
    assert_eq!(sent(), 1);
    // A request's walk and a reconcile send nothing more.
    let _ = runner.op_fleet(&json!({"op": "close-owned-resources", "item": "KEN-NONE"}));
    let _ = runner.run(&["reconcile", "--fleet"]);
    assert_eq!(sent(), 1, "no walk resends an unanswered notice");
    // The record's server named by a live process no socket answers for:
    // the watch cannot tell its controller from gone, so the overseer duty
    // says nothing and sends no death alert of its own.
    let mut fleet = runner.fleet();
    fleet["controller"]["server"] = json!(predecessor.pid().to_string());
    runner.write_fleet(&fleet);
    // The watch's heartbeat sends it once more, and marks it.
    let state = work.join(agent_runtime::record::FLEET_FILE_NAME);
    let mut watch = isolated();
    watch
        .args(["--state-dir", &work.display().to_string()])
        .args(["watch", "run", "--file", &state.display().to_string()])
        .args(watch_reach(&runner, &work))
        .args(["--interval", "1", "--max-loops", "1"])
        .args(["--since", "2026-01-01T00:00:00Z"])
        .current_dir(&work)
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(work.join("watch.err")).unwrap());
    runner.apply_env(&mut watch);
    let mut watch = Owned(watch.spawn().expect("watch run"));
    let deadline = Instant::now() + SETTLE;
    while mark(&runner) != "sent" && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let marked = mark(&runner);
    stop_live_watch(&runner, &state);
    let _ = watch.0.wait();
    let log = runner.run(&["watch", "log", "--fleet"]);
    assert_eq!(
        marked,
        "sent",
        "{}\n{}",
        std::fs::read_to_string(work.join("watch.err")).unwrap_or_default(),
        String::from_utf8_lossy(&log.stdout)
    );
    assert_eq!(sent(), 2, "sent once more");
}

#[test]
fn a_transfer_the_watch_asked_whose_job_never_claimed_is_settled_by_the_watch_itself() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let (bin, env) = watch_world(&work);
    // The job launcher takes its setsid route, whose child never claims.
    for fake in ["systemd-run", "systemctl", "loginctl"] {
        std::fs::remove_file(bin.join(fake)).unwrap();
    }
    for tool in ["setsid", "loginctl"] {
        std::os::unix::fs::symlink(fixtures().join("setsid-sleeper").join(tool), bin.join(tool))
            .unwrap();
    }
    runner.tools = Some(bin);
    runner.env.extend(env);
    runner
        .env
        .push(("AGENT_RUNTIME_JOB_CLAIM_SECS".to_owned(), "1".to_owned()));
    let pane = server.open_window("overseer", &work, "bash --norc --noprofile");
    let agent_runtime::reading::Reading::Live(fields) = agent_runtime::host::pane_fields(
        &agent_runtime::host::server(&server.socket).unwrap(),
        &pane,
    ) else {
        panic!("the overseer's pane reads")
    };
    let ended = Owned::sleep();
    let mut record = overseer_record(ended.pid(), &ended.start(), &server, &work);
    drop(ended);
    record["pane"] = json!(pane);
    record["window"] = json!(fields.pane.window);
    record["server_start"] = json!(server.start);
    record.as_object_mut().unwrap().remove("launch_line");
    let mut fleet = runner.fleet();
    fleet["controller"] = record;
    runner.write_fleet(&fleet);
    let state = work.join(agent_runtime::record::FLEET_FILE_NAME);
    let mut watch = isolated();
    watch
        .args(["--state-dir", &work.display().to_string()])
        .args(["watch", "run", "--file", &state.display().to_string()])
        .args(watch_reach(&runner, &work))
        .args(["--interval", "1", "--since", "2026-01-01T00:00:00Z"])
        .current_dir(&work)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    runner.apply_env(&mut watch);
    let mut watch = Owned(watch.spawn().expect("watch run"));
    let transfers = |runner: &Runner| -> Vec<Value> {
        runner.fleet()["intents"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|i| i["op"] == "request-transfer")
            .collect()
    };
    let sleepers = |runner: &Runner| -> Vec<u32> {
        transfers(runner)
            .iter()
            .filter_map(|i| remaining(&i["observation"], "job")["pid"].as_u64())
            .map(|pid| pid as u32)
            .collect()
    };
    // The first transfer's job is launched and never claims: the intent
    // stands open, the watch its owner.
    let deadline = Instant::now() + SETTLE;
    while sleepers(&runner).is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let first = transfers(&runner).first().cloned().unwrap_or(Value::Null);
    let held = (first["outcome"].clone(), first["owner"]["pid"].as_u64());
    for pid in sleepers(&runner) {
        end_sleeper(pid);
    }
    // Its job ended: the watch's own reconcile reads it gone and closes the
    // intent, where it deferred to itself as a live owner.
    let id = first["id"].clone();
    let settled = || {
        transfers(&runner)
            .into_iter()
            .find(|i| i["id"] == id)
            .is_some_and(|i| i["outcome"] == "failed")
    };
    let deadline = Instant::now() + SETTLE;
    while !settled() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let closed = settled();
    stop_live_watch(&runner, &state);
    let _ = watch.0.wait();
    for pid in sleepers(&runner) {
        end_sleeper(pid);
    }
    assert_eq!(
        held,
        (json!("unconfirmed"), Some(u64::from(watch.pid()))),
        "{first}"
    );
    assert!(closed, "{}", json!(transfers(&runner)));
}

/// The caller's argv reaches the launched command exactly as given, the
/// judged posture travels as its own field, and the builder derives the
/// environment from the posture: a `native` posture whose words carry the
/// harness's bypass word refuses `permission-mismatch` before any window; a
/// `bypass` posture whose words already carry it adds no second word and
/// sets the prompt-suppression values; the dead-pane Copilot bypass
/// replay's half, a Copilot `bypass` with `--allow-all` among its words,
/// sets `COPILOT_ALLOW_ALL=true` with the word once.
#[test]
fn the_callers_argv_reaches_the_launch_as_given_under_the_posture_it_spells() {
    // A two-word value stays one argv element.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-record");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let mut native = pending(runner.state_dir());
    native["permission"] = json!("native");
    native["extra_args"] = json!(["--append-system-prompt", "two words"]);
    let mut fleet = runner.fleet();
    fleet["controller"]["pending"] = native.clone();
    runner.write_fleet(&fleet);
    let mut request = transfer_request(&server, runner.state_dir());
    request["expected"]["pending"] = native.clone();
    request["successor"] = native;
    runner.transfer_started(&request);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    let argv = argv_of(&launch_record(runner.state_dir()));
    assert!(
        argv.ends_with(&["--append-system-prompt".to_owned(), "two words".to_owned()]),
        "two words reach the launch as two argv elements, the value whole: {argv:?}"
    );

    // A bypass word under the native posture: refused before any window.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-record");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let mut mismatched = pending(runner.state_dir());
    mismatched["permission"] = json!("native");
    mismatched["extra_args"] = json!(["--dangerously-skip-permissions"]);
    let mut fleet = runner.fleet();
    fleet["controller"]["pending"] = mismatched.clone();
    runner.write_fleet(&fleet);
    let mut request = transfer_request(&server, runner.state_dir());
    request["expected"]["pending"] = mismatched.clone();
    request["successor"] = mismatched;
    runner.transfer_started(&request);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(intent["observation"]["note"], "permission-mismatch");
    assert_eq!(intent["observation"]["fields"]["posture"], "native");
    assert_eq!(server.panes().len(), 1, "no window opened");
    assert!(live(predecessor.pid()));

    // The bypass posture with the word already given: once, with the
    // values the posture derives.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-record");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let mut bypass = pending(runner.state_dir());
    bypass["permission"] = json!("bypass");
    bypass["extra_args"] = json!(["--dangerously-skip-permissions", "--verbose"]);
    let mut fleet = runner.fleet();
    fleet["controller"]["pending"] = bypass.clone();
    runner.write_fleet(&fleet);
    let mut request = transfer_request(&server, runner.state_dir());
    request["expected"]["pending"] = bypass.clone();
    request["successor"] = bypass;
    runner.transfer_started(&request);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    let launched = launch_record(runner.state_dir());
    let argv = argv_of(&launched);
    assert_eq!(
        argv.iter()
            .filter(|a| *a == "--dangerously-skip-permissions")
            .count(),
        1,
        "the bypass word once, as the caller gave it: {argv:?}"
    );
    assert!(argv.ends_with(&[
        "--dangerously-skip-permissions".to_owned(),
        "--verbose".to_owned()
    ]));
    assert_eq!(
        launched_var(&launched, "CLAUDE_CODE_DISABLE_INLINE_SHELL_RM_PROMPT"),
        "1"
    );
    assert_eq!(
        launched_var(&launched, "CLAUDE_CODE_DISABLE_SUBSTITUTION_RM_PROMPT"),
        "1"
    );
    assert_eq!(
        launched_var(
            &launched,
            "CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS"
        ),
        "1"
    );

    // Copilot under bypass with its replayed `--allow-all`: the word once and
    // `COPILOT_ALLOW_ALL=true`.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-record");
    runner.verify = Some(1);
    runner.init_fleet();
    let seat = dir.path().join("copilot-home");
    std::fs::create_dir_all(&seat).unwrap();
    copilot_gate_passed(&mut runner, &seat);
    gated_on_drawn(&mut runner, recorded_line("copilot"));
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let mut copilot = pending(runner.state_dir());
    copilot["harness"] = json!("copilot");
    copilot["account"] = json!(seat.display().to_string());
    copilot["home"] = json!(seat.display().to_string());
    copilot["model"] = json!("claude-opus-5.5");
    copilot["permission"] = json!("bypass");
    copilot["extra_args"] = json!(["--allow-all"]);
    let mut fleet = runner.fleet();
    fleet["controller"]["pending"] = copilot.clone();
    runner.write_fleet(&fleet);
    let mut request = transfer_request(&server, runner.state_dir());
    request["expected"]["pending"] = copilot.clone();
    request["successor"] = copilot;
    let binaries = format!(
        "claude={},copilot={}",
        stub("stub-record").display(),
        fixtures().join("stub-record/copilot").display()
    );
    runner.transfer_started_env(&request, &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)]);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(intent["observation"]["note"], "successor-not-ready");
    let launched = launch_record(runner.state_dir());
    assert_eq!(
        launched_var(&launched, "COPILOT_ALLOW_ALL"),
        "true",
        "{launched}"
    );
    assert_eq!(
        argv_of(&launched)
            .iter()
            .filter(|a| *a == "--allow-all")
            .count(),
        1,
        "{launched}"
    );
}

/// A stop that reads `Unreadable` before it sends any signal (a `ps` that
/// fails for the predecessor's pid, whose recorded start is the `lstart`
/// form read through `ps`) leaves the predecessor as it was. Its handles
/// return to its record, discharged `not-signalled` by that answer, and the
/// succession fails before retirement with the pending restored: the
/// healthy predecessor runs on and a new controller operation is not
/// refused `intent-open`.
#[test]
fn a_stop_unread_before_any_signal_fails_before_retirement_and_restores_the_pending() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    let lstart = String::from_utf8(
        std::process::Command::new("/usr/bin/ps")
            .env("TZ", "UTC")
            .env("LC_ALL", "C")
            .args(["-o", "lstart=", "-p", &predecessor.pid().to_string()])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let lstart = format!(
        "lstart:{}",
        lstart.split_whitespace().collect::<Vec<_>>().join(" ")
    );
    plant_transfer(&runner, &server, predecessor.pid(), &lstart);
    let tools = dir.path().join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    let ps = tools.join("ps");
    write_executable(
        &ps,
        format!(
            "#!/bin/bash\nfor a; do last=$a; done\nif [ \"$last\" = {pid} ]; then exit 2; fi\nexec /usr/bin/ps \"$@\"\n",
            pid = predecessor.pid()
        ),
    );
    runner.tools = Some(tools);
    runner.transfer_started(&transfer_request(&server, runner.state_dir()));
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(intent["observation"]["note"], "predecessor-unreadable");
    assert_eq!(intent["observation"]["retired"], false);
    assert!(
        discharged_by(&intent, "not-signalled")
            .iter()
            .any(|o| o["kind"] == "process"),
        "the predecessor's identity returned to its record: {intent}"
    );
    assert!(
        live(predecessor.pid()),
        "the predecessor was never signalled"
    );
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["generation"], 3, "nothing published");
    assert_eq!(
        overseer["pending"],
        original_pending_of(&runner),
        "the pending is restored"
    );
    // The intent is closed: the next controller operation is not refused
    // `intent-open`.
    runner.tools = None;
    let again = runner.op_fleet(&transfer_request(&server, runner.state_dir()));
    assert_eq!(
        reply(&again)["ok"],
        true,
        "a new succession is taken, not refused intent-open: {}",
        stderr(&again)
    );
}

/// A failed first stop and its failed cleanup cannot authorize retirement
/// on retry. Reconcile reads the original server even when another socket
/// is configured, and a retained successor's sibling keeps its process.
#[test]
fn a_transfer_retries_unsent_stop_cleanup_on_the_saved_pane() {
    let dir = tempfile::tempdir().unwrap();
    let other_dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let other = Server::start(other_dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let tools = dir.path().join("signal-tools");
    std::fs::create_dir_all(&tools).unwrap();
    // ELOOP makes exec of kill fail before any command starts.
    std::os::unix::fs::symlink("kill", tools.join("kill")).unwrap();
    runner.tools = Some(tools);
    let request = transfer_request(&server, runner.state_dir());
    let started = runner.transfer_started(&request);
    let intent = runner.wait_intent_settled(started["intent"].as_str().unwrap(), SETTLE);
    assert_eq!(intent["outcome"], "unconfirmed", "{intent}");
    assert_eq!(
        intent["observation"]["predecessor_stop"]["state"],
        "proved-unsent"
    );
    assert!(
        intent["observation"]["cleanup"]["cause"].is_string(),
        "{intent}"
    );
    assert!(
        discharged_by(&intent, "not-signalled")
            .iter()
            .any(|handle| { handle["kind"] == "process" && handle["pid"] == predecessor.pid() }),
        "{intent}"
    );
    assert_eq!(runner.fleet()["controller"]["generation"], 3);
    assert!(live(predecessor.pid()));
    let opened = &intent["phase"];
    let pane = opened["pane"].as_str().unwrap();
    let identity: agent_runtime::process::Identity =
        serde_json::from_value(opened["identity"].clone()).unwrap();
    assert!(live(identity.pid));
    assert_eq!(opened["socket"], json!(server.socket));

    let keep = tmux(
        &server.socket,
        &["set-option", "-p", "-t", pane, "remain-on-exit", "on"],
    );
    assert!(keep.status.success(), "{}", stderr(&keep));
    let split = tmux(
        &server.socket,
        &[
            "split-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id} #{pane_pid}",
            "-t",
            pane,
            "exec /bin/sleep 90",
        ],
    );
    assert!(split.status.success(), "{}", stderr(&split));
    let split = String::from_utf8(split.stdout).unwrap();
    let (sibling, sibling_pid) = split.trim().split_once(' ').unwrap();
    let sibling_pid = sibling_pid.parse::<u32>().unwrap();
    let sibling_start = start_of(sibling_pid);
    assert!(matches!(
        agent_runtime::process::stop_identities(&[identity], secs(3)).unwrap(),
        agent_runtime::process::Stop::Stopped { .. },
    ));
    wait_until("tmux retains the ended successor", SETTLE, || {
        tmux(
            &server.socket,
            &["display-message", "-p", "-t", pane, "#{pane_dead}"],
        )
        .stdout
            == b"1\n"
    });

    let other_panes = other.panes();
    runner.server_socket = other.socket.clone();
    runner.tools = Some(fixtures().join("tmux-fail"));
    runner.env.extend([
        ("TMUX_REAL".to_owned(), which_tmux()),
        ("TMUX_FAIL_VERB".to_owned(), "kill-pane".to_owned()),
    ]);
    let refused = runner.reconcile_one();
    let refused = &refused["intent"];
    assert!(
        live(sibling_pid),
        "cleanup must leave the sibling process in use"
    );
    assert_eq!(refused["outcome"], "unconfirmed", "{refused}");
    assert_eq!(
        refused["observation"]["cause"],
        intent["observation"]["cause"]
    );
    assert!(
        refused["observation"]["cleanup"]["cause"].is_string(),
        "{refused}"
    );
    assert_eq!(remaining(&refused["observation"], "pane")["pane"], pane);
    assert!(live(predecessor.pid()));
    assert!(live(sibling_pid));

    runner.tools = None;
    let settled = runner.reconcile_one();
    let settled = &settled["intent"];
    assert_eq!(settled["outcome"], "failed", "{settled}");
    assert_eq!(settled["observation"]["retired"], false);
    assert_eq!(
        settled["observation"]["predecessor_stop"]["state"],
        "proved-unsent"
    );
    assert!(
        settled["obligations"]["standing"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{settled}"
    );
    assert!(
        !settled["obligations"]["discharged"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["obligation"]["kind"] == "tmux-transfer"),
        "{settled}"
    );
    assert_eq!(runner.fleet()["controller"]["generation"], 3);
    assert_eq!(
        runner.fleet()["controller"]["pending"],
        original_pending_of(&runner)
    );
    assert!(live(predecessor.pid()));
    assert!(!server.panes().iter().any(|id| id == pane));
    assert!(server.panes().iter().any(|id| id == sibling));
    assert!(live(sibling_pid));
    assert_eq!(start_of(sibling_pid), sibling_start);
    assert_eq!(other.panes(), other_panes);
    runner.server_socket = server.socket.clone();
    let next = runner.op_fleet(&request);
    assert_eq!(reply(&next)["ok"], true, "{}", stderr(&next));
}

#[test]
fn an_initial_post_answer_permission_prompt_keeps_both_controllers_live() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(5);
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());

    let tools = dir.path().join("initial-dialog-tools");
    std::fs::create_dir(&tools).unwrap();
    let prompt = dir.path().join("permission-dialog");
    std::fs::write(&prompt, "").unwrap();
    write_executable(
        &tools.join("tmux"),
        format!(
            r#"#!/bin/sh
for arg; do
  if [ "$arg" = capture-pane ] && [ -f '{prompt}' ]; then
    for transcript in '{home}'/projects/*/*.jsonl; do
      if [ -f "$transcript" ] && grep -Fq '"text":"Ready."' "$transcript"; then
        printf '%s\n' 'Do you want to proceed?'
        exit 0
      fi
    done
  fi
done
exec '{tmux}' "$@"
"#,
            prompt = prompt.display(),
            home = runner.state_dir().display(),
            tmux = which_tmux(),
        ),
    );
    runner.tools = Some(tools);
    let started = runner.transfer_started(&transfer_request(&server, runner.state_dir()));
    let held = runner.wait_intent_settled(started["intent"].as_str().unwrap(), SETTLE);
    assert_eq!(held["outcome"], "unconfirmed", "{held}");
    assert_eq!(held["phase"]["phase"], "delivered", "{held}");
    assert_eq!(
        held["observation"]["cause"], "successor-dialog-open",
        "{held}"
    );
    let pane = held["phase"]["pane"].as_str().unwrap();
    let successor = held["phase"]["identity"]["pid"].as_u64().unwrap() as u32;
    let (sibling, sibling_pid) = split_sleep_sibling(&server, pane);
    assert!(live(predecessor.pid()));
    assert!(live(successor));
    assert_eq!(runner.fleet()["controller"]["generation"], 3);

    std::fs::remove_file(prompt).unwrap();
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert!(!live(predecessor.pid()));
    assert!(live(successor));
    assert!(server.panes().iter().any(|id| id == pane));
    assert!(server.panes().contains(&sibling));
    assert!(live(sibling_pid));
    assert_eq!(runner.fleet()["controller"]["harness_pid"], successor);
    assert_eq!(runner.fleet()["controller"]["generation"], 4);
}

#[test]
fn a_transfer_rechecks_its_proof_after_a_stop_answer_is_lost() {
    for (sent, successor_ends) in [(false, false), (false, true), (true, false)] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let predecessor = Owned::sleep();
        plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
        let tools = dir.path().join("signal-tools");
        std::fs::create_dir_all(&tools).unwrap();
        let fifo = dir.path().join("stop-reply");
        mkfifo(&fifo);
        let reached = dir.path().join("stop-reached");
        let send = if sent {
            "/bin/kill \"$@\" || exit"
        } else {
            ":"
        };
        write_executable(
            &tools.join("kill"),
            format!(
                "#!/bin/sh
if [ \"$2\" != '{}' ]; then exec /bin/kill \"$@\"; fi
{send}
: > '{}'
read -r unused < '{}'
",
                predecessor.pid(),
                reached.display(),
                fifo.display(),
            ),
        );
        runner.tools = Some(tools);
        let request = transfer_request(&server, runner.state_dir());
        let started = runner.transfer_started(&request);
        wait_until(
            "the stop command reached the reply boundary",
            SETTLE,
            || reached.is_file(),
        );
        let intent = runner.wait_intent_settled(started["intent"].as_str().unwrap(), SETTLE);
        assert_eq!(intent["outcome"], "unconfirmed", "{intent}");
        let progress = remaining(&intent["observation"], "tmux-transfer");
        assert_eq!(progress["stop"]["state"], "uncertain", "{intent}");
        assert_eq!(runner.fleet()["controller"]["generation"], 3);
        assert_eq!(live(predecessor.pid()), !sent);
        let successor: agent_runtime::process::Identity =
            serde_json::from_value(intent["phase"]["identity"].clone()).unwrap();
        assert!(live(successor.pid));

        if successor_ends {
            let tools = dir.path().join("timed-reconcile-tools");
            std::fs::create_dir_all(&tools).unwrap();
            write_executable(
                &tools.join("kill"),
                format!(
                    "#!/bin/sh
[ \"$2\" = '{}' ] && exit 0
exec /bin/kill \"$@\"
",
                    predecessor.pid(),
                ),
            );
            runner.tools = Some(tools);
            runner
                .env
                .push(("ORCH_LANE_CLOSE_SECS".to_owned(), "1".to_owned()));
            let retried = runner.reconcile_one();
            assert_eq!(retried["intent"]["outcome"], "unconfirmed", "{retried}");
            assert_eq!(
                remaining(&retried["intent"]["observation"], "tmux-transfer")["stop"]["state"],
                "sent",
                "{retried}",
            );
            runner.tools = None;
            assert!(matches!(
                agent_runtime::process::stop_identities(&[successor], secs(3)).unwrap(),
                agent_runtime::process::Stop::Stopped { .. },
            ));
            let pane = intent["phase"]["pane"].as_str().unwrap();
            wait_until("the ended successor loses its pane", SETTLE, || {
                !server.panes().iter().any(|id| id == pane)
            });
            let held = runner.reconcile_one();
            assert_eq!(held["intent"]["outcome"], "unconfirmed", "{held}");
            assert_eq!(
                held["intent"]["observation"]["predecessor"]["cause"], "predecessor-stop-grace",
                "{held}"
            );
            let mut fleet = runner.fleet();
            let progress = fleet["intents"][0]["obligations"]["standing"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|row| row["kind"] == "tmux-transfer")
                .unwrap();
            let ended_ms = progress["progress"]["job_ended_ms"].as_u64().unwrap();
            progress["progress"]["job_ended_ms"] = json!(ended_ms - 1_000);
            runner.write_fleet(&fleet);
            let settled = runner.reconcile_one();
            assert_eq!(settled["intent"]["outcome"], "failed", "{settled}");
            assert_eq!(
                settled["intent"]["observation"]["predecessor_stop"]["state"], "survived",
                "{settled}"
            );
            assert!(live(predecessor.pid()));
            assert_eq!(runner.fleet()["controller"]["generation"], 3);
            continue;
        }

        if !sent {
            runner.tools = None;
            let transcript = Path::new(intent["phase"]["session"]["file"].as_str().unwrap());
            let parked = transcript.with_extension("unread");
            std::fs::rename(transcript, &parked).unwrap();
            let unproved = runner.reconcile_one();
            assert_eq!(unproved["intent"]["outcome"], "unconfirmed", "{unproved}");
            assert_eq!(runner.fleet()["controller"]["generation"], 3, "{unproved}");
            assert!(live(predecessor.pid()), "{unproved}");
            assert!(live(successor.pid));
            std::fs::rename(&parked, transcript).unwrap();

            let tools = dir.path().join("dialog-tools");
            std::fs::create_dir_all(&tools).unwrap();
            write_executable(
                &tools.join("tmux"),
                format!(
                    "#!/bin/sh
for arg; do
  if [ \"$arg\" = capture-pane ]; then printf 'Do you want to proceed?\n'; exit 0; fi
done
exec '{}' \"$@\"
",
                    which_tmux(),
                ),
            );
            runner.tools = Some(tools);
            let dialog = runner.reconcile_one();
            assert_eq!(dialog["intent"]["outcome"], "unconfirmed", "{dialog}");
            assert_eq!(
                dialog["intent"]["observation"]["cause"], "successor-dialog-open",
                "{dialog}"
            );
            assert!(live(predecessor.pid()));
            assert!(live(successor.pid));

            let tools = dir.path().join("unsent-tools");
            std::fs::create_dir_all(&tools).unwrap();
            std::os::unix::fs::symlink("kill", tools.join("kill")).unwrap();
            runner.tools = Some(tools);
            let held = runner.reconcile_one();
            assert_eq!(held["intent"]["outcome"], "unconfirmed", "{held}");
            assert_eq!(
                remaining(&held["intent"]["observation"], "tmux-transfer")["stop"]["state"],
                "uncertain",
                "{held}",
            );
            assert!(live(predecessor.pid()));
            assert!(live(successor.pid));
        }

        runner.tools = None;
        let settled = runner.reconcile_one();
        assert_eq!(settled["intent"]["outcome"], "confirmed", "{settled}");
        assert!(!live(predecessor.pid()));
        assert_eq!(runner.fleet()["controller"]["generation"], 4);
        assert_eq!(runner.fleet()["controller"]["harness_pid"], successor.pid);
        assert!(live(successor.pid));
    }
}

/// A predecessor that outlives both signals leaves the successor waiting.
/// Reconcile stops the predecessor and publishes that successor.
#[test]
fn a_live_predecessor_after_a_timed_out_stop_is_re_signalled_by_the_reconcile() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let tools = dir.path().join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    write_executable(
        &tools.join("kill"),
        format!(
            "#!/bin/sh\nif [ \"$2\" = {} ]; then exit 0; fi\nexec /bin/kill \"$@\"\n",
            predecessor.pid(),
        ),
    );
    runner.tools = Some(tools);
    runner
        .env
        .push(("ORCH_LANE_CLOSE_SECS".to_owned(), "1".to_owned()));
    runner.transfer_started(&transfer_request(&server, runner.state_dir()));
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "unconfirmed", "{intent}");
    assert_eq!(intent["observation"]["note"], "predecessor-not-retired");
    assert_eq!(intent["obligations"]["signalled"], true);
    assert!(live(predecessor.pid()), "the predecessor outlived the stop");
    runner.tools = None;
    // This stop has to complete, so it runs under the product's grace.
    runner
        .env
        .retain(|(name, _)| name != "ORCH_LANE_CLOSE_SECS");
    let report = runner.reconcile_one();
    assert!(
        !live(predecessor.pid()),
        "the reconcile re-signalled the live predecessor: {report}"
    );
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(report["intent"]["observation"]["retired"], true, "{report}");
    let fleet = runner.fleet();
    let controller = &fleet["controller"];
    assert_eq!(controller["generation"], 4, "{controller}");
    let pane = controller["pane"].as_str().unwrap();
    let pid = u32::try_from(controller["harness_pid"].as_u64().unwrap()).unwrap();
    assert!(live(pid), "the published successor is running");
    // The record names a pane on a server since restarted, so the session's
    // idle shell closed at the publication.
    assert_eq!(server.panes(), vec![pane.to_owned()], "the successor alone");
    assert_eq!(server.pane_pid(pane), pid);
}

#[test]
fn an_interrupted_inline_stop_can_be_read_by_its_guarded_group() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    runner.tools = Some(fixtures().join("kill-noop"));
    runner
        .env
        .push(("ORCH_LANE_CLOSE_SECS".to_owned(), "1".to_owned()));
    let request = transfer_request(&server, runner.state_dir());
    let started = runner.transfer_started(&request);
    let initial = runner.wait_intent_settled(started["intent"].as_str().unwrap(), SETTLE);
    assert_eq!(initial["outcome"], "unconfirmed", "{initial}");

    let tools = dir.path().join("hold-kill-tools");
    std::fs::create_dir_all(&tools).unwrap();
    let fifo = dir.path().join("stop-reply");
    mkfifo(&fifo);
    let reached = dir.path().join("kill-pid");
    write_executable(
        &tools.join("kill"),
        format!(
            "#!/bin/sh
[ \"$2\" = '{}' ] || exec /bin/kill \"$@\"
printf '%s\n' \"$$\" > '{}'
read -r unused < '{}'
",
            predecessor.pid(),
            reached.display(),
            fifo.display(),
        ),
    );
    runner.tools = Some(tools);
    let mut command = isolated();
    command
        .args([
            "--state-dir",
            runner.state_dir().to_str().unwrap(),
            "reconcile",
            "--fleet",
        ])
        .current_dir(runner.state_dir())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    runner.apply_env(&mut command);
    command.env("ORCH_LANE_CLOSE_SECS", "15");
    let mut caller = Owned(command.spawn().unwrap());
    let read_helper_pid = || {
        std::fs::read_to_string(&reached)
            .ok()
            .and_then(|pid| pid.trim().parse::<u32>().ok())
    };
    wait_until("the inline kill helper is held", SETTLE, || {
        read_helper_pid().is_some()
    });
    let helper_pid = read_helper_pid().unwrap();
    // The owner ends a `kill` that outlasts its own bound. Stopped, it holds
    // its guard and reaches no bound, however long the reads below take.
    let stopped = std::process::Command::new("kill")
        .args(["-STOP", &caller.pid().to_string()])
        .status()
        .unwrap();
    assert!(stopped.success());
    assert!(live(helper_pid));
    let fleet = runner.fleet();
    let recorded = fleet["intents"][0]["obligations"]["standing"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == "tmux-transfer")
        .unwrap();
    let execution = &recorded["progress"]["execution"];
    assert_eq!(execution["state"], "guarded", "{recorded}");
    let group: agent_runtime::process::Identity =
        serde_json::from_value(execution["group"].clone()).unwrap();
    assert_ne!(group.pid, caller.pid());
    let second_tools = dir.path().join("watch-for-a-second-stop");
    std::fs::create_dir(&second_tools).unwrap();
    let later_signal = dir.path().join("unexpected-later-signal");
    write_executable(
        &second_tools.join("kill"),
        format!(
            "#!/bin/sh
[ \"$2\" != '{}' ] || : > '{}'
exec /bin/kill \"$@\"
",
            predecessor.pid(),
            later_signal.display(),
        ),
    );
    runner.tools = Some(second_tools);
    let held = runner.reconcile_one();
    assert_eq!(held["intent"]["outcome"], "unconfirmed", "{held}");
    assert_eq!(
        held["intent"]["observation"]["cause"], "predecessor-stop-live",
        "{held}"
    );
    assert!(!later_signal.exists(), "{held}");
    assert!(live(helper_pid));
    assert!(live(predecessor.pid()));
    assert_eq!(runner.fleet()["controller"]["generation"], 3);
    // Interrupt only the owner. A group signal from the fixture would hide
    // a missing lifeline in the actual stop implementation.
    caller.0.kill().unwrap();
    caller.0.wait().unwrap();
    wait_until("the caller's guard ends its helper", SETTLE, || {
        !live(helper_pid)
    });
    assert!(live(predecessor.pid()));
    runner.tools = None;
    // This stop has to complete, so it runs under the product's grace.
    runner
        .env
        .retain(|(name, _)| name != "ORCH_LANE_CLOSE_SECS");
    let replayed = runner.reconcile_one();
    assert_eq!(replayed["intent"]["outcome"], "confirmed", "{replayed}");
    assert!(!live(predecessor.pid()));
    assert_eq!(runner.fleet()["controller"]["generation"], 4);
}

#[test]
fn two_stale_successor_readings_settle_cleanup_without_signalling_the_reused_pid() {
    for retained in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let predecessor = Owned::sleep();
        let reused = Owned::sleep();
        plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
        let pane = server.open_kept_dead("successor", runner.state_dir());
        if !retained {
            let response = tmux(&server.socket, &["kill-pane", "-t", &pane]);
            assert!(response.status.success(), "{}", stderr(&response));
        }
        let brief = runner.state_dir().join("brief");
        std::fs::write(
            &brief, "HANDOFF
",
        )
        .unwrap();
        let mut opened = phase("window-opened", &server, &pane, now_ms(), Some(&brief));
        opened["identity"] = json!({"pid": reused.pid(), "start": "lstart:other-start"});
        let mut fleet = runner.fleet();
        fleet["intents"] = json!([transfer_intent(Some(opened), None)]);
        runner.write_fleet(&fleet);
        let first = runner.reconcile_one();
        assert_eq!(first["intent"]["outcome"], "unconfirmed", "{first}");
        assert_eq!(server.panes().contains(&pane), retained);
        assert!(live(reused.pid()));
        let second = runner.reconcile_one();
        assert_eq!(second["intent"]["outcome"], "failed", "{second}");
        assert_eq!(
            second["intent"]["observation"]["note"], "successor-exited",
            "{second}"
        );
        assert!(!server.panes().contains(&pane));
        assert!(live(reused.pid()));
        assert!(live(predecessor.pid()));
        assert_eq!(runner.fleet()["controller"]["generation"], 3);
    }
}

/// A `native` posture with a narrower permission word launches with exactly
/// that word and no bypass word or environment, for each harness's narrower
/// spelling; a `native` posture carrying a full-bypass alias refuses
/// `permission-mismatch`.
#[test]
fn a_native_posture_keeps_a_narrower_permission_word_and_refuses_a_bypass_alias() {
    // `started`: the words admit the posture, so the successor's stub runs
    // and its record is read once it stands; a mismatch is refused before
    // any window, and no record is awaited.
    let launch = |harness: &str, words: &[&str], started: bool| -> (Value, Value) {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-record");
        runner.verify = Some(1);
        runner.init_fleet();
        let seat = dir.path().join("seat");
        plant_credential(&seat);
        plant_codex_credential(&seat);
        copilot_gate_passed(&mut runner, &seat);
        gated_on_drawn(&mut runner, recorded_line(harness));
        let predecessor = Owned::sleep();
        plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
        let mut native = pending(runner.state_dir());
        native["harness"] = json!(harness);
        native["account"] = json!(seat.display().to_string());
        native["home"] = json!(seat.display().to_string());
        native["model"] = json!("m");
        native["permission"] = json!("native");
        native["extra_args"] = json!(words);
        let mut fleet = runner.fleet();
        fleet["controller"]["pending"] = native.clone();
        runner.write_fleet(&fleet);
        let mut request = transfer_request(&server, runner.state_dir());
        request["expected"]["pending"] = native.clone();
        request["successor"] = native;
        let binaries = format!(
            "claude={},codex={},copilot={}",
            stub("stub-record").display(),
            fixtures().join("stub-record/codex").display(),
            fixtures().join("stub-record/copilot").display()
        );
        runner.transfer_started_env(&request, &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)]);
        let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
        let launched = if started {
            launch_record(runner.state_dir())
        } else {
            Value::Null
        };
        (intent, launched)
    };
    // (harness, words, the bypass word that must not appear, the bypass
    // environment variable that must not be set to its bypass value)
    let narrower: [(&str, &[&str], &str, Option<&str>); 4] = [
        (
            "codex",
            &["-a", "never"],
            "--dangerously-bypass-approvals-and-sandbox",
            None,
        ),
        (
            "codex",
            &["--approve-for-me"],
            "--dangerously-bypass-approvals-and-sandbox",
            None,
        ),
        (
            "claude",
            &["--permission-mode=dontAsk"],
            "--dangerously-skip-permissions",
            Some("CLAUDE_CODE_DISABLE_INLINE_SHELL_RM_PROMPT"),
        ),
        (
            "copilot",
            &["--allow-all-tools"],
            "--allow-all",
            Some("COPILOT_ALLOW_ALL"),
        ),
    ];
    for (harness, words, bypass, var) in narrower {
        let (intent, launched) = launch(harness, words, true);
        assert_ne!(
            intent["observation"]["note"], "permission-mismatch",
            "{harness} {words:?}: a narrower word is no mismatch: {intent}"
        );
        let argv = argv_of(&launched);
        for word in words {
            assert!(
                argv.contains(&(*word).to_owned()),
                "{harness}: {word} kept: {argv:?}"
            );
        }
        assert!(
            !argv.contains(&bypass.to_owned()),
            "{harness}: no bypass word: {argv:?}"
        );
        if let Some(var) = var {
            let value = launched_var(&launched, var);
            assert!(
                value.is_null() || value == "",
                "{harness}: no bypass environment ({var}={value}): {launched}"
            );
        }
    }
    let (intent, _) = launch("copilot", &["--yolo"], false);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(
        intent["observation"]["note"], "permission-mismatch",
        "{intent}"
    );
    // A `native` posture whose words carry a narrower permission word before
    // a full-bypass one is a mismatch; the builder reads every word, not the
    // first.
    let (intent, _) = launch(
        "claude",
        &[
            "--permission-mode=dontAsk",
            "--dangerously-skip-permissions",
        ],
        false,
    );
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(
        intent["observation"]["note"], "permission-mismatch",
        "a full bypass after a narrower word is still a mismatch: {intent}"
    );
}

/// The pending the fleet fixture's transfer names, as `record-outcome`
/// restores it on a failure before retirement.
fn original_pending_of(runner: &Runner) -> Value {
    pending(runner.state_dir())
}

/// The reconcile reads the launcher's record at the sidecar's recorded
/// address three-valued: a `status=` word, the rewrite a launch that ended
/// after its fork leaves, settles the job as nothing started; a record
/// naming no identity, what a launcher crash between its pre-write and its
/// identity read leaves, holds the job `possibly-started`; a record naming
/// a gone identity discharges the job `job-exited` and the transfer fails;
/// a record that cannot be read holds the job. The predecessor the job
/// never retired stands in every case.
#[test]
fn the_reconcile_reads_a_launcher_record_three_valued() {
    // record text (a directory where `None`), outcome, observation job word, a job remains
    let rows: [(Option<&str>, &str, Option<&str>, bool); 4] = [
        (
            Some("runner=setsid\nstatus=identity-unread\nline=runner=setsid reason=no-linger\n"),
            "failed",
            None,
            false,
        ),
        (
            Some("runner=setsid\nline=runner=setsid reason=no-linger\n"),
            "unconfirmed",
            Some("possibly-started"),
            true,
        ),
        (
            Some(
                "runner=setsid\npid=2000000000\nstart=ticks:1\nline=runner=setsid reason=no-linger\n",
            ),
            "failed",
            Some("ended"),
            false,
        ),
        (None, "unconfirmed", Some("possibly-started"), true),
    ];
    for (text, outcome, job, remains) in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let predecessor = Owned::sleep();
        plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
        let id = "request-transfer:overseer:3:1-1";
        let mut fleet = runner.fleet();
        fleet["intents"] = json!([{
            "id": id, "op": "request-transfer", "target": "overseer:3", "created_at": "2026-01-29T15:20:00Z", "outcome": "not-started",
            "obligations": {"standing": [transfer_marker(None), {"kind": "job-sidecar", "record": job_record(&runner, id), "role": "job"}], "discharged": [], "signalled": false},
        }]);
        runner.write_fleet(&fleet);
        let record = runner.state_dir().join("intents").join(format!("{id}.job"));
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        match text {
            Some(text) => std::fs::write(&record, text).unwrap(),
            None => std::fs::create_dir(&record).unwrap(),
        }
        let report = runner.reconcile_one();
        let observation = &report["intent"]["observation"];
        assert_eq!(report["intent"]["outcome"], outcome, "{text:?}: {report}");
        assert_eq!(
            observation.get("job").and_then(Value::as_str),
            job,
            "{text:?}: {report}"
        );
        assert_eq!(
            !remaining(observation, "job").is_null(),
            remains,
            "{text:?}: {report}"
        );
        assert!(
            live(predecessor.pid()),
            "{text:?}: nothing retired the predecessor"
        );
    }
}

/// The world a start's fleet watch launches into, in the runner's state
/// directory `dir`: `bin`, for the op's `PATH`, holds the cutover fakes as
/// the user manager (`systemd-run` runs a unit's argv under setsid and
/// records its pid under `bin/units/<unit>`), the `gh` fixture that
/// answers the credential ladder and the usage fixture as `curl`, its
/// answers under `usage-fixtures`; beside it the runtime wrapper the watch
/// words name (the test binary, as the shipped wrapper execs the keyed
/// binary), and the github skill under the
/// project's install layout, whose ladder `watch run` runs before it
/// claims. The op's environment reaches the job as the launcher's own.
/// Returns `bin` and the environment the op carries for the watch.
fn watch_world(dir: &Path) -> (std::path::PathBuf, Vec<(String, String)>) {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for fake in ["systemd-run", "systemctl", "loginctl"] {
        let to = bin.join(fake);
        write_executable(
            &to,
            std::fs::read_to_string(fixtures().join("cutover-fakes").join(fake)).unwrap(),
        );
    }
    std::os::unix::fs::symlink(fixtures().join("gh-auth-fixture/gh"), bin.join("gh")).unwrap();
    // The account the state directory holds (`init_fleet`'s credential) has
    // room for the watch's whole life: a controller the watch reads live has
    // its account marks judged on every pass.
    std::os::unix::fs::symlink(account_fixtures().join("usage-curl/curl"), bin.join("curl"))
        .unwrap();
    let usage = dir.join("usage-fixtures");
    std::fs::create_dir_all(&usage).unwrap();
    std::fs::write(
        usage.join("planted.usage.json"),
        json!({"five_hour": {"utilization": 5, "resets_at": "2027-01-01T00:00:00Z"},
            "seven_day": {"utilization": 20, "resets_at": "2027-01-01T00:00:00Z"}})
        .to_string(),
    )
    .unwrap();
    github_skill_under(dir);
    let wrapper = dir.join("orch-runtime");
    write_executable(
        &wrapper,
        format!(
            "#!/bin/bash\nexec \"{}\" --no-private-env \"$@\"\n",
            binary().display()
        ),
    );
    let env = vec![
        ("ORCH_SECURITY_ALERTS".to_owned(), "off".to_owned()),
        (
            "ORCH_AGENT_RUNTIME".to_owned(),
            agent_runtime().display().to_string(),
        ),
        ("ORCH_STATE_DIR".to_owned(), dir.display().to_string()),
        ("USAGE_FIXTURE_DIR".to_owned(), usage.display().to_string()),
    ];
    (bin, env)
}

/// The watch words a `start-controller` request carries for the fleet
/// state `state`: the runtime wrapper beside it, `watch run --file` the
/// state and the flags the workflow's launch composes.
fn watch_words(state: &Path) -> Value {
    let wrapper = state.parent().unwrap().join("orch-runtime");
    json!([
        wrapper.display().to_string(),
        "watch",
        "run",
        "--file",
        state.display().to_string(),
        "--interval",
        "240",
        "--since",
        "2026-01-01T00:00:00Z",
        "--repo",
        "owner/watch-fixture",
    ])
}

/// The request carries the watch words; the effect launches them through
/// its own launcher as a unit of the cutover fakes' user manager once the
/// runner is read at its composer, and the row reads the claim the runtime
/// wrote, the record's `overseer.watch` naming the unit the manager
/// started, and the job discharged by that claim. A launch that cannot open
/// the watch's stderr file (a directory stands at its path) leaves the
/// start `unconfirmed` naming the launch, the record naming no controller
/// and the runner standing for the reconcile.
#[test]
fn start_controller_launches_the_fleet_watch_and_a_refused_launch_is_unconfirmed() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (bin, env) = watch_world(runner.state_dir());
    runner.tools = Some(bin.clone());
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let report = effect_report(&runner.op_fleet_env(
        &json!({
            "op": "start-controller",
            "controller": pending(runner.state_dir()),
            "watch": watch_words(&state),
        }),
        &env,
    ));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["generation"], 1, "{overseer}");
    assert_eq!(overseer["watch"]["runner"], "systemd", "{overseer}");
    let unit = overseer["watch"]["unit"].as_str().unwrap().to_owned();
    assert!(unit.starts_with("orch-watch-"), "{unit}");
    assert!(
        bin.join("units").join(&unit).is_file(),
        "the manager started the unit the record names"
    );
    let paths = orch_runtime::watch::claim::Paths::of(&state).unwrap();
    let claim = orch_runtime::watch::claim::read(&paths)
        .unwrap()
        .expect("the runtime claimed the fleet state");
    assert!(live(claim.pid), "a live runtime claim: {claim:?}");
    // The watch names on its own command line, after the request's words,
    // the mailbox and the server the start reached.
    let argv: Vec<String> = std::fs::read(format!("/proc/{}/cmdline", claim.pid))
        .unwrap()
        .split(|b| *b == 0)
        .filter(|w| !w.is_empty())
        .map(|w| String::from_utf8_lossy(w).into_owned())
        .collect();
    let intent = runner.fleet()["intents"][0].clone();
    let out = runner.run(&["watch", "stop", "--file", &state.display().to_string()]);
    assert!(out.status.success(), "watch stop: {}", stderr(&out));
    wait_until("the stopped watch ended", secs(20), || !live(claim.pid));
    assert_eq!(
        discharged_by(&intent, "watch-claimed").len(),
        1,
        "the job is the fleet's once its claim stands: {intent}"
    );
    let at = argv.iter().position(|w| w == "--mail-program").unwrap_or(0);
    let reach = &argv[at..(at + 6).min(argv.len())];
    assert_eq!(reach.len(), 6, "{argv:?}");
    let canonical = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
    assert_eq!(
        (
            reach[0].as_str(),
            std::path::PathBuf::from(&reach[1]),
            reach[2].as_str(),
            canonical(&reach[3]),
            reach[4].as_str(),
            std::path::PathBuf::from(&reach[5]),
        ),
        (
            "--mail-program",
            lane_mail().to_path_buf(),
            "--mail-root",
            std::fs::canonicalize(runner.state_dir()).unwrap(),
            "--socket",
            server.socket.clone(),
        ),
        "{argv:?}"
    );

    // The watch's stderr file cannot be opened: nothing started, the start
    // held with the cause.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    let bin = runner.state_dir().join("no-linger-bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(
        fixtures().join("setsid-sleeper/loginctl"),
        bin.join("loginctl"),
    )
    .unwrap();
    std::fs::create_dir(runner.state_dir().join("oversee-watch.err")).unwrap();
    runner.tools = Some(bin);
    let report = effect_report(&runner.op_fleet(&json!({
        "op": "start-controller",
        "controller": pending(runner.state_dir()),
        "watch": watch_words(&state),
    })));
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["note"], "watch-launch-failed",
        "{report}"
    );
    let overseer = runner.fleet()["controller"].clone();
    assert!(
        overseer.get("generation").is_none(),
        "no controller is published without its watch: {overseer}"
    );
    assert!(overseer.get("watch").is_none(), "{overseer}");
    assert!(
        overseer["pending"]["runner"]["pane"].is_string(),
        "the runner stands for the reconcile: {overseer}"
    );
    assert!(
        orch_runtime::watch::claim::read(&orch_runtime::watch::claim::Paths::of(&state).unwrap())
            .unwrap()
            .is_none(),
        "nothing claimed the fleet state"
    );
    // The hold owes the owner one notice, sent once through the mailbox and
    // marked.
    let intent = runner.fleet()["intents"][0].clone();
    let text = format!(
        "orch-runtime: watch-launch-failed op=start-controller intent={} outcome=unconfirmed cause={}",
        intent["id"].as_str().unwrap(),
        intent["observation"]["cause"].as_str().unwrap()
    );
    assert_eq!(intent["notice"]["key"], "watch-launch-failed", "{intent}");
    assert_eq!(intent["notice"]["text"], text, "{intent}");
    assert_eq!(intent["notice"]["owner"], "sent", "{intent}");
    assert_eq!(
        owner_notices(runner.state_dir()),
        std::slice::from_ref(&text),
        "sent once"
    );
    let log = runner.fleet()["fleet_log"].clone();
    assert_eq!(
        log.as_array().unwrap().last().unwrap()["text"],
        text,
        "{log}"
    );
}

/// The lines an earlier fleet's watch left in the log.
const EARLIER_FLEET: &str =
    "EVENT owner-note from=an-earlier-fleet\nEVENT peer-note from=an-earlier-fleet kind=ask\n";

/// The watch log a confirmed start leaves over [`EARLIER_FLEET`]'s lines in
/// a fresh world on `stub`, read once the watch holding the fleet state is
/// stopped and ended, so its start has run whole. `request` is the start,
/// its `watch` the fleet's words; with `hand_watch` a hand `watch run`
/// claims the fleet state first and the start adopts it.
fn log_after_start(stub: &str, request: impl Fn(&Runner) -> Value, hand_watch: bool) -> String {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, stub);
    runner.init_fleet();
    let (bin, env) = watch_world(runner.state_dir());
    runner.tools = Some(bin);
    runner.env.extend(env);
    let work = runner.state_dir().to_path_buf();
    let state = work.join(agent_runtime::record::FLEET_FILE_NAME);
    let paths = orch_runtime::watch::claim::Paths::of(&state).unwrap();
    std::fs::write(&paths.log, EARLIER_FLEET).unwrap();
    let hand = hand_watch.then(|| {
        let mut watch = isolated();
        watch
            .args(["--state-dir", &work.display().to_string()])
            .args(["watch", "run", "--file", &state.display().to_string()])
            .args(watch_reach(&runner, &work))
            .current_dir(&work)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        runner.apply_env(&mut watch);
        let watch = Owned(watch.spawn().expect("watch run"));
        wait_until("the hand watch claimed", secs(20), || {
            orch_runtime::watch::claim::read(&paths)
                .ok()
                .flatten()
                .is_some_and(|c| live(c.pid))
        });
        watch
    });
    let mut start = request(&runner);
    start["watch"] = watch_words(&state);
    let report = effect_report(&runner.op_fleet(&start));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    stop_live_watch(&runner, &state);
    if let Some(mut watch) = hand {
        let _ = watch.0.wait();
    }
    std::fs::read_to_string(&paths.log).unwrap()
}

/// The watch log is emptied at a fleet's first start and kept at every
/// other: a fresh session reads from line 1, so a log an earlier fleet left
/// hands it that fleet's owner notes and asks to act on, while a resumed
/// session or one whose watch outlived its controller follows the log from
/// the line it stood at. A first start's watch claims, then empties the
/// log; a resume's watch keeps it; a first start over a live watch adopts
/// that watch, whose log stands.
#[test]
fn a_first_start_empties_the_watch_log_and_a_resume_or_a_start_over_a_live_watch_keeps_it() {
    let kept = |log: &str| log.contains("from=an-earlier-fleet");
    let first = log_after_start(
        "stub-confirm",
        |runner| json!({"op": "start-controller", "controller": pending(runner.state_dir())}),
        false,
    );
    let id = "0f6e2c1a-7d1b-4a0e-9f3c-2b5d8e1f4a6c";
    let resumed = log_after_start(
        "stub-resume",
        |runner| {
            let home = runner.state_dir();
            plant_claude_session(home, home, id);
            resume_request(home, "claude", home, id)
        },
        false,
    );
    let adopted = log_after_start(
        "stub-confirm",
        |runner| json!({"op": "start-controller", "controller": pending(runner.state_dir())}),
        true,
    );
    assert_eq!(
        (kept(&first), kept(&resumed), kept(&adopted)),
        (false, true, true),
        "first start: {first:?}\nresume: {resumed:?}\nover a live watch: {adopted:?}"
    );
}

/// The start's process dies the moment it has recorded the launched job's
/// identity in the intent's set, before the claim wait: the `setsid`
/// fixture that execs the job watches the fleet record for the group naming
/// its own pid, then kills its launcher and sleeps on as the job the row
/// owns. The reconcile then reads the job by that identity: live, it holds
/// the start with the job standing and launches nothing, owing the owner
/// one notice; gone, it discharges `job-exited` and launches once more, the
/// fixture this time execing the real `setsid` on the words as given, so
/// the watch claims and the reconcile confirms the start.
#[test]
fn a_crash_between_the_watch_launch_and_its_record_read_launches_no_second_watch() {
    use std::os::unix::process::ExitStatusExt;
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (bin, env) = watch_world(runner.state_dir());
    for fake in ["systemd-run", "systemctl", "loginctl"] {
        std::fs::remove_file(bin.join(fake)).unwrap();
    }
    for tool in ["setsid", "loginctl"] {
        std::os::unix::fs::symlink(fixtures().join("setsid-crash").join(tool), bin.join(tool))
            .unwrap();
    }
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    let log = runner.state_dir().join("setsid.log");
    let once = runner.state_dir().join("setsid.crashed");
    let real_setsid = {
        let out = std::process::Command::new("sh")
            .args(["-c", "command -v setsid"])
            .output()
            .expect("which setsid");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    let mut crash_env: Vec<(&str, &str)> =
        env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let log_s = log.display().to_string();
    let once_s = once.display().to_string();
    crash_env.extend([
        ("SETSID_LOG", log_s.as_str()),
        ("SETSID_CRASH_ONCE", once_s.as_str()),
        ("SETSID_REAL", real_setsid.as_str()),
    ]);
    let mut op = runner.spawn_op_fleet(
        &json!({
            "op": "start-controller",
            "controller": pending(runner.state_dir()),
            "watch": watch_words(&state),
        }),
        &crash_env,
        &bin,
    );
    let status = op.wait().unwrap();
    assert_eq!(
        status.signal(),
        Some(9),
        "the job's fixture ended the start once its identity was recorded: {status:?}"
    );
    let intent = runner.fleet()["intents"][0].clone();
    assert_eq!(intent["outcome"], "not-started", "{intent}");
    let watch = standing_job_pid(&runner);
    assert!(live(watch), "the job the start recorded runs on: {intent}");
    let crashed_start = start_of(watch);
    let record = std::fs::read_to_string(runner.state_dir().join("oversee-watch.runner")).unwrap();
    assert!(
        record.contains(&format!("pid={watch}\nstart={crashed_start}\n")),
        "the record names the job the set names: {record}"
    );
    assert_eq!(launches(&log), 1, "the crashed start's own launch");
    runner.tools = Some(bin.clone());
    runner.env.extend(env.iter().cloned());
    runner.env.extend([
        ("SETSID_LOG".to_owned(), log_s.clone()),
        ("SETSID_CRASH_ONCE".to_owned(), once_s.clone()),
        ("SETSID_REAL".to_owned(), real_setsid.clone()),
    ]);
    // Live: the job stands by its identity; nothing launches over it.
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "unconfirmed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["note"], "watch-unclaimed",
        "{report}"
    );
    assert_eq!(report["intent"]["observation"]["job"], "setsid", "{report}");
    assert_eq!(
        launches(&log),
        1,
        "a live job is the watch's start; nothing launches over it"
    );
    let intent = runner.fleet()["intents"][0].clone();
    assert_eq!(
        intent["notice"]["key"], "watch-unclaimed",
        "the hold owes the owner its notice: {intent}"
    );
    assert_eq!(intent["notice"]["owner"], "sent", "{intent}");
    // Gone: the job ended, read so by its identity, and the watch is
    // launched once more, which claims and confirms the start.
    end_sleeper(watch);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(launches(&log), 2, "one more launch, for the job read gone");
    let intent = runner.fleet()["intents"][0].clone();
    assert_eq!(
        discharged_by(&intent, "job-exited"),
        [json!({"kind": "job-group", "pid": watch, "start": crashed_start})],
        "{intent}"
    );
    assert_eq!(
        intent["notice"]["key"], "watch-unclaimed",
        "one notice per intent: {intent}"
    );
    let overseer = runner.fleet()["controller"].clone();
    let paths = orch_runtime::watch::claim::Paths::of(&state).unwrap();
    let claim = orch_runtime::watch::claim::read(&paths)
        .unwrap()
        .expect("the replacement watch claimed the fleet state");
    let record = std::fs::read_to_string(runner.state_dir().join("oversee-watch.runner")).unwrap();
    stop_live_watch(&runner, &state);
    let start = claim
        .start
        .expect("the replacement claim records its start");
    assert_ne!((claim.pid, &start), (watch, &crashed_start));
    assert!(
        record.starts_with(&format!(
            "runner=setsid\npid={}\nstart={start}\n",
            claim.pid
        )),
        "the launcher recorded the replacement claim's identity: {record}"
    );
    assert_eq!(
        discharged_by(&intent, "watch-claimed"),
        [json!({"kind": "job-group", "pid": claim.pid, "start": start})],
        "{intent}"
    );
    // The watch's startup reconcile can publish after the launch obligation
    // has been discharged. Both publishers report the replacement identity.
    let recorded_watch = &overseer["watch"];
    assert!(
        matches!(
            recorded_watch["runner"].as_str(),
            Some("setsid" | "claimed")
        ),
        "{overseer}"
    );
    assert_eq!(recorded_watch["pid"], claim.pid, "{overseer}");
    assert_eq!(recorded_watch["start"], start, "{overseer}");
}

/// The orch package's `scripts/` directory beside these tests.
fn shipped_scripts() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("scripts")
}

/// The checkout a launch of the workflow runs from, under the runner's
/// state directory: `skills/orch/scripts` links every shipped script but
/// the two this world answers for (`orch-runtime` is the wrapper
/// `watch_world` wrote around the test binary, `lanes` nothing), and the
/// sibling skills the scripts source are linked beside `orch`. The listing the
/// launcher's pick reads through the runtime's judge lists `account` on
/// `harness` as the one measured account, with room: its credential under
/// the account and its usage from the usage fixture `watch_world` plants
/// as `curl` in `bin`, named to the launch through `env`. The walk's
/// `kendex tier-model` finds the `kendex-launch` fixture in `bin`, the
/// watch world's directory first on the rows' `PATH`, never the operator's
/// install. The runtime sources are linked beside `scripts` and
/// agent-runtime's planted cargo is `cargo` in `bin`, into a cache of the
/// world's own, so a successor whose directory holds this install builds
/// it as a real one does. Returns the scripts directory the launch runs
/// from.
fn launcher_checkout(
    runner: &Runner,
    bin: &Path,
    env: &mut Vec<(String, String)>,
    account: &Path,
    harness: &str,
) -> std::path::PathBuf {
    use std::os::unix::fs::symlink;
    let dir = runner.state_dir();
    symlink(
        account_fixtures().join("kendex-launch/kendex"),
        bin.join("kendex"),
    )
    .unwrap();
    let shipped = shipped_scripts();
    let skills = shipped.parent().unwrap().parent().unwrap();
    let scripts = dir.join("skills/orch/scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    for entry in std::fs::read_dir(skills).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() != "orch" {
            symlink(entry.path(), dir.join("skills").join(entry.file_name())).unwrap();
        }
    }
    for entry in std::fs::read_dir(&shipped).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if ["orch-runtime", "lanes"].iter().any(|n| name == *n) {
            continue;
        }
        symlink(entry.path(), scripts.join(name)).unwrap();
    }
    symlink(dir.join("orch-runtime"), scripts.join("orch-runtime")).unwrap();
    symlink(shipped.join("../runtime"), dir.join("skills/orch/runtime")).unwrap();
    symlink(
        skills.join("agent-runtime/tests/setup/cargo"),
        bin.join("cargo"),
    )
    .unwrap();
    env.push((
        "AGENT_RUNTIME_CACHE".to_owned(),
        dir.join("runtime-cache").display().to_string(),
    ));
    env.push((
        "FAKE_CARGO_LOG".to_owned(),
        dir.join("cargo.log").display().to_string(),
    ));
    let usage = dir.join("usage-fixtures");
    let (credential, body) = if harness == "codex" {
        (
            json!({"tokens": {"access_token": "token-fixture", "account_id": "acct-fixture"}}),
            json!({"rate_limit": {
                "primary_window": {"used_percent": 5, "reset_at": 1_798_761_600, "limit_window_seconds": 18_000},
                "secondary_window": {"used_percent": 20, "reset_at": 1_798_761_600, "limit_window_seconds": 604_800}}}),
        )
    } else {
        (
            json!({"claudeAiOauth": {"accessToken": "token-fixture", "refreshToken": "refresh-fixture",
                "expiresAt": 4_102_444_800_000u64, "subscriptionType": "max"}}),
            json!({"five_hour": {"utilization": 5, "resets_at": "2027-01-01T00:00:00Z"},
                "seven_day": {"utilization": 20, "resets_at": "2027-01-01T00:00:00Z"}}),
        )
    };
    let file = if harness == "codex" {
        "auth.json"
    } else {
        ".credentials.json"
    };
    std::fs::write(account.join(file), credential.to_string()).unwrap();
    std::fs::write(usage.join("token-fixture.usage.json"), body.to_string()).unwrap();
    env.push((
        "AGENT_RUNTIME_ACCOUNT_DIRS".to_owned(),
        account.display().to_string(),
    ));
    env.push((
        "OVERSEE_WATCH_STATE_DIR".to_owned(),
        dir.join("watch-state").display().to_string(),
    ));
    env.push((
        "AGENT_RUNTIME_ACCOUNT_STATE_DIR".to_owned(),
        dir.join("watch-state").display().to_string(),
    ));
    scripts
}

/// The fleet's controller launched as `workflows/oversee.md` § 1 spells it,
/// from `work` on the row's server through the runtime wrapper the scripts
/// checkout links, with one preference entry, `harness:model:high`, and
/// `program_path` as that harness's executable: the watch's world `bin` and
/// `env`, the mailbox and validation runner the quiet fixtures. `run` asks
/// the steps in the workflow's order.
#[allow(
    clippy::too_many_arguments,
    reason = "the launch's whole world, named once per row"
)]
fn workflow_launch(
    runner: &Runner,
    scripts: &Path,
    bin: &Path,
    env: &[(String, String)],
    work: &Path,
    harness: &str,
    model: &str,
    program_path: &Path,
) -> Launch {
    let mut world = vec![
        ("PATH".to_owned(), tool_path(&[bin])),
        (
            "TMUX".to_owned(),
            format!("{},0,0", runner.server_socket.display()),
        ),
        (
            "AGENT_RUNTIME_TMUX_SESSION".to_owned(),
            runner.session.clone(),
        ),
        (
            "AGENT_RUNTIME_CONTROLLER_PREFERENCE".to_owned(),
            format!("{harness}:{model}:high"),
        ),
        (
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!("{harness}={}", program_path.display()),
        ),
        (
            "AGENT_RUNTIME_JOB_CLAIM_SECS".to_owned(),
            SETTLE.as_secs().to_string(),
        ),
        (
            "LANE_MAIL_CLI".to_owned(),
            lane_mail().display().to_string(),
        ),
    ];
    world.extend(env.iter().cloned());
    Launch {
        runtime: scripts.join("orch-runtime"),
        state: runner
            .state_dir()
            .join(agent_runtime::record::FLEET_FILE_NAME),
        work: work.to_owned(),
        env: world,
        predecessor: None,
        words: Vec::new(),
        wait_secs: 10,
    }
}

/// One launch of the workflow. `wait_secs` is the bound the runtime gives
/// the session to reach its composer.
struct Launch {
    runtime: std::path::PathBuf,
    state: std::path::PathBuf,
    work: std::path::PathBuf,
    env: Vec<(String, String)>,
    predecessor: Option<String>,
    /// The caller's own permission words under the native posture, the
    /// controller's `extra_args`.
    words: Vec<String>,
    wait_secs: u64,
}

impl Launch {
    fn env(mut self, name: &str, value: &str) -> Launch {
        self.env.push((name.to_owned(), value.to_owned()));
        self
    }

    fn predecessor(mut self, pane: &str) -> Launch {
        self.predecessor = Some(pane.to_owned());
        self
    }

    fn wait_secs(mut self, secs: u64) -> Launch {
        self.wait_secs = secs;
        self
    }

    fn wrapper(mut self, path: &Path) -> Launch {
        self.runtime = path.to_owned();
        self
    }

    fn words(mut self, words: &[&str]) -> Launch {
        self.words = words.iter().map(|w| (*w).to_owned()).collect();
        self
    }

    fn runtime(&self, args: &[&str]) -> std::process::Command {
        let mut command = program(&self.runtime);
        command.args(args).current_dir(&self.work);
        for (name, value) in &self.env {
            command.env(name, value);
        }
        command
    }

    /// The workflow's steps: the fleet state where none stands, the
    /// successor the walk chose, its brief under the state's `intents/`,
    /// and the one request handed to `op --fleet`: `start-controller` with
    /// the successor as the controller and the fleet watch's words, or,
    /// named a predecessor, `request-transfer` with cause `live`, waited
    /// for under `--effect-exit`. `sync-base`, the checkout step between,
    /// is the worktree skill's own command and is not run here.
    fn run(&self) -> Launched {
        self.run_with_effect_exit(self.predecessor.is_some())
    }

    fn run_with_effect_exit(&self, effect_exit: bool) -> Launched {
        let exists = reply(
            &self
                .runtime(&["state", "exists", "--fleet"])
                .output()
                .unwrap(),
        );
        if exists["result"]["exists"] != true {
            let out = self
                .runtime(&["state", "init", "--fleet"])
                .output()
                .unwrap();
            assert!(out.status.success(), "state init: {}", stderr(&out));
        }
        let cwd = self.work.display().to_string();
        let mut args = vec!["successor", "--fleet", "--cwd", &cwd];
        if let Some(pane) = &self.predecessor {
            args.extend(["--predecessor", pane]);
        }
        let verb = self.runtime(&args).output().unwrap();
        let chosen = reply(&verb);
        if chosen["result"]["walk"]["answer"] != "lane" {
            return Launched { verb, op: None };
        }
        let mut successor = chosen["result"]["successor"].clone();
        if !self.words.is_empty() {
            successor["extra_args"] = json!(self.words);
        }
        let dir = self.state.parent().unwrap();
        let intents = dir.join("intents");
        std::fs::create_dir_all(&intents).unwrap();
        let op = if self.predecessor.is_some() {
            "request-transfer"
        } else {
            "start-controller"
        };
        let brief = intents.join(format!("{op}.{}.{}.brief", now_ms(), std::process::id()));
        std::fs::write(
            &brief,
            format!("{}\n", chosen["result"]["brief"].as_str().unwrap()),
        )
        .unwrap();
        if self.predecessor.is_some() {
            let body = intents.join("handoff-body.md");
            std::fs::write(&body, "## State\nSession: live\n").unwrap();
            let handoff = successor["handoff"]
                .as_str()
                .unwrap_or("tmp/handoffs/OVERSEER-HANDOFF.md");
            let out = self
                .runtime(&[
                    "handoff",
                    "--fleet",
                    "--body",
                    &body.display().to_string(),
                    "--handoff",
                    handoff,
                ])
                .output()
                .unwrap();
            assert!(out.status.success(), "handoff: {}", stderr(&out));
        }
        let request = if self.predecessor.is_some() {
            json!({
                "op": op,
                "cause": "live",
                "expected": chosen["result"]["expected"],
                "successor": successor,
                "brief_file": brief,
            })
        } else {
            json!({
                "op": op,
                "controller": successor,
                "brief_file": brief,
                "watch": watch_words(&self.state),
            })
        };
        let file = dir.join(format!("request.{}.json", now_ms()));
        std::fs::write(&file, request.to_string()).unwrap();
        let file = file.display().to_string();
        let mut args = vec!["op", "--fleet"];
        if effect_exit {
            args.push("--effect-exit");
        }
        args.extend(["--request", &file]);
        let op = self
            .runtime(&args)
            .env(
                "AGENT_RUNTIME_TMUX_VERIFY_SECS",
                confirm_secs(self.wait_secs).to_string(),
            )
            .output()
            .unwrap();
        Launched { verb, op: Some(op) }
    }
}

struct Launched {
    verb: std::process::Output,
    op: Option<std::process::Output>,
}

impl Launched {
    fn chosen(&self) -> Value {
        reply(&self.verb)
    }

    fn op(&self) -> &std::process::Output {
        self.op
            .as_ref()
            .expect("the walk chose a lane, so the request was handed over")
    }

    /// The intent a start's reply reports.
    fn started(&self) -> Value {
        reply(self.op())["result"]["effect"]["report"]["intent"].clone()
    }

    /// The intent a succession settled under `--effect-exit`.
    fn settled(&self) -> Value {
        reply(self.op())["result"]["settled"].clone()
    }
}

/// The runner's one window on the server, as the record and the receipt
/// name it: the one pane opened beside the session's first, or that first
/// pane itself, the session's shell a start ran in.
fn runner_pane(server: &Server) -> String {
    let panes = server.panes();
    match panes.iter().filter(|p| *p != "%0").collect::<Vec<_>>()[..] {
        [] if panes == ["%0"] => "%0".to_owned(),
        [opened] => opened.clone(),
        _ => panic!("one runner opened: {panes:?}"),
    }
}

fn rollouts(home: &Path) -> Vec<std::path::PathBuf> {
    fn walk(dir: &Path, into: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, into);
            } else if path.extension().is_some_and(|e| e == "jsonl") {
                into.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(&home.join("sessions"), &mut files);
    files.sort();
    files
}

/// The user turns the gated Codex stub's rollouts under `home` record, as
/// the text of each completed `UserMessage` item, in file order.
fn codex_turns(home: &Path) -> Vec<String> {
    let mut turns = Vec::new();
    for file in rollouts(home) {
        for line in std::fs::read_to_string(&file).unwrap().lines() {
            let row: Value = serde_json::from_str(line).unwrap();
            if row["type"] == "event_msg"
                && row["payload"]["type"] == "item_completed"
                && row["payload"]["item"]["type"] == "UserMessage"
            {
                turns.push(
                    row["payload"]["item"]["content"][0]["text"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                );
            }
        }
    }
    turns
}

/// The fake user manager starts the watch's unit and then its `systemd-run`
/// ends by a signal, or exits 1 with the real client's line for a reply the
/// bus dropped (`Connection reset by peer`) or for its own method timeout
/// (`Connection timed out`), or with that line carrying a manager answer
/// that holds the words of a refusal the client makes before it asks (the
/// client prints the manager's text verbatim after its own words), and the
/// manager reads the unit `not-found`, as `--collect` leaves a unit that
/// ran and ended. The launch holds the job by its unit, never a second
/// watch beside it: the record names the unit the manager started, one unit
/// stands, and no `setsid` route ran.
#[test]
fn a_unit_start_whose_answer_was_lost_or_failed_after_the_manager_acted_is_held_by_its_unit_and_never_launched_again()
 {
    // (the case, how the fake `systemd-run` ends once the unit started)
    for (case, ending) in [
        ("signal", "kill -KILL $$\n"),
        (
            "bus-reset",
            "echo 'Failed to start transient service unit: Connection reset by peer' >&2\nexit 1\n",
        ),
        (
            "client-timeout",
            "echo 'Failed to start transient service unit: Connection timed out' >&2\nexit 1\n",
        ),
        (
            "answer-with-connect-words",
            "echo 'Failed to start transient service unit: Failed to connect to the moon: No such file or directory' >&2\nexit 1\n",
        ),
        (
            "answer-with-assign-words",
            "echo 'Failed to start transient service unit: Cannot assign environment variable X: Invalid argument' >&2\nexit 1\n",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let (bin, env) = watch_world(runner.state_dir());
        let fake = std::fs::read_to_string(bin.join("systemd-run")).unwrap();
        let lost = fake
            .strip_suffix("exit 0\n")
            .expect("the fake ends its start with exit 0")
            .to_owned()
            + ending;
        write_executable(&bin.join("systemd-run"), lost);
        let show_gone = "#!/bin/bash\nd=\"$(cd \"$(dirname \"$0\")\" && pwd)\"\nprintf 'systemctl %s\\n' \"$*\" >> \"$d/systemd.log\"\ncase \" $* \" in\n  *\" show \"*) echo not-found; echo inactive; exit 0 ;;\nesac\nlast=\"${!#}\"\nunit=\"${last%.service}\"\n[[ -f \"$d/units/$unit\" ]] || exit 5\npid=\"$(<\"$d/units/$unit\")\"\nrm -f \"$d/units/$unit\"\nkill -TERM -- \"-$pid\" 2>/dev/null || true\nexit 0\n";
        write_executable(&bin.join("systemctl"), show_gone);
        runner.tools = Some(bin.clone());
        let state = runner
            .state_dir()
            .join(agent_runtime::record::FLEET_FILE_NAME);
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let report = effect_report(&runner.op_fleet_env(
            &json!({
                "op": "start-controller",
                "controller": pending(runner.state_dir()),
                "watch": watch_words(&state),
            }),
            &env,
        ));
        let overseer = runner.fleet()["controller"].clone();
        let units = units_started(&bin);
        let record = std::fs::read_to_string(runner.state_dir().join("oversee-watch.runner"))
            .unwrap_or_default();
        stop_live_watch(&runner, &state);
        assert_eq!(report["intent"]["outcome"], "confirmed", "{case}: {report}");
        assert_eq!(overseer["watch"]["runner"], "systemd", "{case}: {overseer}");
        assert_eq!(units, 1, "{case}: one unit, no second launch: {record}");
        assert!(
            record.contains("runner=systemd") && !record.contains("runner=setsid"),
            "{case}: the launcher's record names the unit alone: {record}"
        );
    }
}

/// The fake user manager answers as the real client does under a private
/// runtime directory and a private bus: a `--setenv` name outside shell
/// syntax or a value holding a noncharacter is its parser's refusal, a bus
/// it cannot reach is its connect's, the line shaped by its own logging
/// settings and put after a planted warning, and `SYSTEMD_INVOKED_AS=run0`
/// in its own environment is run0's parser refusing `--collect` before any
/// connect. An exported bash function, or a variable holding a
/// noncharacter: the launch hands neither over and the watch runs as its
/// unit. The bus unreachable after the probe, on a plain host, one whose
/// environment asks systemd for debug logging, one whose empty ratelimit
/// setting draws the warning, or one whose `LD_PRELOAD` names a missing
/// object: the launch falls to `setsid` and the watch runs there, the job's
/// value of the client's own name handed to the unit explicitly. The
/// environment naming run0: the client runs as itself and the watch runs as
/// its unit.
#[test]
fn a_unit_start_the_client_refused_before_asking_the_manager_runs_the_job_and_no_variable_it_refuses_is_handed_to_it()
 {
    // (the case, the op's added environment, the bus unreachable after the
    // probe, the warning the client puts before its own line, the runner the
    // watch runs under, the `--setenv` word the client's invocation holds)
    for (case, extra, unreachable, warning, runner, handed) in [
        (
            "bash-function",
            ("BASH_FUNC_probe%%", "() {  :\n}"),
            false,
            None,
            "systemd",
            None,
        ),
        (
            "noncharacter",
            ("ORCH_PROBE_VALUE", "v\u{FFFF}w"),
            false,
            None,
            "systemd",
            None,
        ),
        (
            "bus-unreachable",
            ("ORCH_PROBE_VALUE", "plain"),
            true,
            None,
            "setsid",
            Some("--setenv=ORCH_PROBE_VALUE "),
        ),
        (
            "debug-logging",
            ("SYSTEMD_LOG_LEVEL", "debug"),
            true,
            None,
            "setsid",
            Some("--setenv=SYSTEMD_LOG_LEVEL=debug "),
        ),
        (
            "extra-logging",
            ("SYSTEMD_LOG_RATELIMIT_KMSG", ""),
            true,
            Some("Failed to parse log ratelimit kmsg boolean '', ignoring.\n"),
            "setsid",
            Some("--setenv=SYSTEMD_LOG_RATELIMIT_KMSG= "),
        ),
        (
            "loader",
            ("LD_PRELOAD", "/nonexistent/x.so"),
            true,
            None,
            "setsid",
            Some("--setenv=LD_PRELOAD=/nonexistent/x.so "),
        ),
        (
            "run0",
            ("SYSTEMD_INVOKED_AS", "run0"),
            false,
            None,
            "systemd",
            Some("--setenv=SYSTEMD_INVOKED_AS=run0 "),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner_world = suite_runner(&server, "stub-confirm");
        runner_world.init_fleet();
        let (bin, env) = watch_world(runner_world.state_dir());
        if unreachable {
            std::fs::write(bin.join("unreachable"), "").unwrap();
        }
        if let Some(warning) = warning {
            std::fs::write(bin.join("warning"), warning).unwrap();
        }
        runner_world.tools = Some(bin.clone());
        let state = runner_world
            .state_dir()
            .join(agent_runtime::record::FLEET_FILE_NAME);
        let mut env: Vec<(&str, &str)> =
            env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        env.push(extra);
        let report = effect_report(&runner_world.op_fleet_env(
            &json!({
                "op": "start-controller",
                "controller": pending(runner_world.state_dir()),
                "watch": watch_words(&state),
            }),
            &env,
        ));
        let overseer = runner_world.fleet()["controller"].clone();
        let units = units_started(&bin);
        let calls = std::fs::read_to_string(bin.join("systemd.log")).unwrap_or_default();
        let record = std::fs::read_to_string(runner_world.state_dir().join("oversee-watch.runner"))
            .unwrap_or_default();
        if report["intent"]["outcome"] == "confirmed" {
            stop_live_watch(&runner_world, &state);
        }
        assert_eq!(report["intent"]["outcome"], "confirmed", "{case}: {report}");
        assert_eq!(overseer["watch"]["runner"], runner, "{case}: {overseer}");
        assert_eq!(
            units,
            usize::from(runner == "systemd"),
            "{case}: the units the manager started: {record}"
        );
        assert!(
            !calls.contains("--setenv=BASH_FUNC") && !calls.contains("\u{FFFF}"),
            "{case}: no variable the client refuses is handed to it: {calls}"
        );
        if let Some(handed) = handed {
            assert!(
                calls.contains(handed),
                "{case}: the client's invocation hands the job's value as the client takes it: {calls}"
            );
        }
    }
}

/// Every local user reads the client's command line through
/// `/proc/<pid>/cmdline` while it runs, so no exported value, a lane's
/// token among them, may stand there. The op's environment carries a
/// token-shaped value and asks systemd for debug logging; the fake user
/// manager starts the watch's unit with the variables its `--setenv`
/// arguments resolve to, as a unit gets them. The client's recorded
/// invocation holds the variable's name and never its value, and the unit's
/// environment holds the variable with its value and the job's logging
/// setting, where the client itself runs on the runtime's.
#[test]
fn a_unit_launch_hands_the_jobs_variables_to_the_unit_and_no_value_to_the_clients_command_line() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (bin, env) = watch_world(runner.state_dir());
    runner.tools = Some(bin.clone());
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    let token = "ghp_value_never_on_a_command_line";
    let mut env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    env.push(("ORCH_PROBE_TOKEN", token));
    env.push(("SYSTEMD_LOG_LEVEL", "debug"));
    let report = effect_report(&runner.op_fleet_env(
        &json!({
            "op": "start-controller",
            "controller": pending(runner.state_dir()),
            "watch": watch_words(&state),
        }),
        &env,
    ));
    let overseer = runner.fleet()["controller"].clone();
    let calls = std::fs::read_to_string(bin.join("systemd.log")).unwrap_or_default();
    let unit_env: Vec<String> = std::fs::read_dir(bin.join("units"))
        .map(|units| units.map(|unit| unit.unwrap().path()).collect::<Vec<_>>())
        .unwrap_or_default()
        .iter()
        .map(|unit| std::fs::read_to_string(unit).unwrap())
        .flat_map(|pid| std::fs::read(format!("/proc/{}/environ", pid.trim())).unwrap_or_default())
        .collect::<Vec<u8>>()
        .split(|byte| *byte == 0)
        .map(|variable| String::from_utf8_lossy(variable).into_owned())
        .collect();
    if report["intent"]["outcome"] == "confirmed" {
        stop_live_watch(&runner, &state);
    }
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(overseer["watch"]["runner"], "systemd", "{overseer}");
    assert!(
        calls.contains("--setenv=ORCH_PROBE_TOKEN ") && !calls.contains(token),
        "the client's command line names the variable and never its value: {calls}"
    );
    assert!(
        unit_env.contains(&format!("ORCH_PROBE_TOKEN={token}")),
        "the unit gets the variable with its value: {unit_env:?}"
    );
    assert!(
        unit_env.contains(&"SYSTEMD_LOG_LEVEL=debug".to_owned()),
        "the unit gets the job's logging setting, not the client's: {unit_env:?}"
    );
}

/// The number of units the fake user manager started under `bin`: the fleet
/// watches launched.
fn units_started(bin: &Path) -> usize {
    std::fs::read_dir(bin.join("units")).map_or(0, |d| d.count())
}

/// The runtime's claim on the fleet state at `state`, live, then the watch
/// holding it stopped and read gone, so no row leaves a watch behind.
fn stop_live_watch(runner: &Runner, state: &Path) {
    let paths = orch_runtime::watch::claim::Paths::of(state).unwrap();
    let claim = orch_runtime::watch::claim::read(&paths)
        .unwrap()
        .expect("the runtime claimed the fleet state");
    assert!(live(claim.pid), "a live watch claim: {claim:?}");
    let out = runner.run(&["watch", "stop", "--fleet"]);
    assert!(out.status.success(), "watch stop: {}", stderr(&out));
    wait_until("the stopped watch ended", secs(20), || !live(claim.pid));
}

/// The first launch's brief outlives the process that wrote it, because the
/// runtime confirms it, and a start held after its brief was typed is
/// completed by a reconcile that runs after the launch ended, never typing
/// it again. The row drives the workflow's launch into the real runtime's
/// `start-controller`, the join of the request and the runtime's effect
/// that a row pinned against a fixture of either half misses: the start
/// types the brief at the gated Codex stub's composer, the stub writes no
/// rollout until the gate is released, and the start answers `unconfirmed`
/// with the brief recorded as typed and no session bound; the brief file
/// the intent names stands under the state directory; a repeated launch
/// before the release meets the same intent and holds, opening no second
/// runner and no watch; the gate released, the next reconcile binds the
/// session, confirms that file's text as its one turn and publishes the
/// controller, one intent.
#[test]
fn a_launchers_brief_outlives_it_for_the_reconcile_that_delivers_a_held_start() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (bin, mut env) = watch_world(runner.state_dir());
    let work = runner.state_dir().join("work");
    let account = runner.state_dir().join("codex-account");
    std::fs::create_dir(&work).unwrap();
    github_skill_under(&work);
    std::fs::create_dir(&account).unwrap();
    // The account trusts the launch directory already, so the launch runs
    // under the account as its home, where the stub writes its rollout.
    std::fs::write(
        account.join("config.toml"),
        format!(
            "[projects.\"{}\"]\ntrust_level = \"trusted\"\n",
            work.display()
        ),
    )
    .unwrap();
    let gate = account.join("rollout-gate");
    mkfifo(&gate);
    let scripts = launcher_checkout(&runner, &bin, &mut env, &account, "codex");
    let codex = fixtures().join("stub-codex-gated/codex");
    let launch = workflow_launch(
        &runner,
        &scripts,
        &bin,
        &env,
        &work,
        "codex",
        "gpt-6-astra",
        &codex,
    );
    let held = launch.run().started();
    assert_eq!(
        held["outcome"], "unconfirmed",
        "held before delivery: {held}"
    );
    assert_eq!(held["observation"]["note"], "session-unbound", "{held}");
    assert_eq!(held["observation"]["fallback"], "no-start-record", "{held}");
    let fleet = runner.fleet();
    let intents = fleet["intents"].as_array().unwrap();
    assert_eq!(intents.len(), 1, "{fleet}");
    let intent = intents[0].clone();
    assert_eq!(intent["outcome"], "unconfirmed", "{intent}");
    assert_eq!(intent["observation"]["note"], "session-unbound", "{intent}");
    assert_eq!(intent["phase"]["phase"], "delivering", "typed: {intent}");
    assert!(intent["phase"].get("session").is_none(), "{intent}");
    assert!(fleet["controller"].get("generation").is_none(), "{fleet}");
    let brief = Path::new(intent["phase"]["brief"].as_str().unwrap());
    assert!(
        brief.starts_with(runner.state_dir().join("intents")),
        "the brief lives with the runtime's per-intent files: {}",
        brief.display()
    );
    let text = std::fs::read_to_string(brief)
        .unwrap_or_else(|e| panic!("the brief left with the launch: {} {e}", brief.display()));
    let pane = runner_pane(&server);

    // A repeated launch before the release meets the open intent and holds
    // where it held: no second runner, no watch.
    let repeated = launch.run().started();
    assert_eq!(
        repeated["outcome"], "unconfirmed",
        "the same hold: {repeated}"
    );
    assert_eq!(
        repeated["observation"]["note"], "session-unbound",
        "{repeated}"
    );
    let fleet = runner.fleet();
    assert_eq!(fleet["intents"].as_array().unwrap().len(), 1, "{fleet}");
    assert_eq!(fleet["intents"][0]["id"], intent["id"], "{fleet}");
    assert_eq!(runner_pane(&server), pane, "the same runner");
    assert_eq!(units_started(&bin), 0, "no watch before the controller");

    // The rollout appears, holding the typed line; the reconcile binds it,
    // confirms the launch's brief and publishes the controller.
    release_hold(&gate, secs(10), || format!("{:?}", server.window_names()));
    // The reconcile binds the runner by the rollout's `session_meta` line,
    // which the stub writes after it makes the directory.
    wait_until("the stub wrote its session metadata", secs(10), || {
        rollouts(&account).iter().any(|file| {
            std::fs::read_to_string(file).is_ok_and(|text| {
                text.split_once('\n')
                    .and_then(|(first, _)| serde_json::from_str::<Value>(first).ok())
                    .is_some_and(|row| row["type"] == "session_meta")
            })
        })
    });
    runner.tools = Some(bin.clone());
    runner.env.extend(env.iter().cloned());
    runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!("codex={}", codex.display()),
    ));
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["fallback"], "no-start-record",
        "{report}"
    );
    let fleet = runner.fleet();
    assert_eq!(fleet["intents"].as_array().unwrap().len(), 1, "{fleet}");
    let overseer = &fleet["controller"];
    assert_eq!(overseer["generation"], 1, "{overseer}");
    assert_eq!(overseer["harness"], "codex", "{overseer}");
    assert_eq!(overseer["pane"], pane, "{overseer}");
    assert_eq!(overseer["model"], "gpt-6-astra", "{overseer}");
    assert_eq!(
        overseer["account"],
        account.display().to_string(),
        "{overseer}"
    );
    assert_eq!(overseer["permission"], "bypass", "{overseer}");
    assert_eq!(
        codex_turns(&account),
        vec![text.trim_end().to_owned()],
        "the start typed the file the launch wrote, once"
    );
    assert_eq!(units_started(&bin), 1, "the controller's one watch");
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    stop_live_watch(&runner, &state);
}

/// A Codex whose rollout appears only at its first user turn completes its
/// start in one call: the brief is typed once at its composer, the session
/// that appeared for the cwd after the window opened is bound, the brief is
/// confirmed as that session's first turn and the controller is published
/// with its one watch.
#[test]
fn a_codex_start_whose_session_appears_at_its_first_turn_types_its_brief_then_binds() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (bin, mut env) = watch_world(runner.state_dir());
    let work = runner.state_dir().join("work");
    let account = runner.state_dir().join("codex-account");
    std::fs::create_dir(&work).unwrap();
    github_skill_under(&work);
    std::fs::create_dir(&account).unwrap();
    std::fs::write(
        account.join("config.toml"),
        format!(
            "[projects.\"{}\"]\ntrust_level = \"trusted\"\n",
            work.display()
        ),
    )
    .unwrap();
    let scripts = launcher_checkout(&runner, &bin, &mut env, &account, "codex");
    let launched = workflow_launch(
        &runner,
        &scripts,
        &bin,
        &env,
        &work,
        "codex",
        "gpt-6-astra",
        &fixtures().join("stub-codex-first-turn/codex"),
    )
    .run();
    let started = launched.started();
    assert_eq!(
        started["outcome"],
        "confirmed",
        "{started}\n{}",
        stderr(launched.op())
    );
    let fleet = runner.fleet();
    let overseer = &fleet["controller"];
    assert_eq!(overseer["generation"], 1, "{overseer}");
    assert_eq!(overseer["harness"], "codex", "{overseer}");
    assert_eq!(overseer["pane"], runner_pane(&server), "{overseer}");
    let intent = &fleet["intents"][0];
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    let brief = Path::new(intent["phase"]["brief"].as_str().unwrap());
    let text = std::fs::read_to_string(brief)
        .unwrap_or_else(|e| panic!("the brief left with the launch: {} {e}", brief.display()));
    let turns = codex_turns(&account);
    assert_eq!(
        turns,
        vec![text.trim_end().to_owned()],
        "the start typed the file the launch wrote, once"
    );
    for instruction in [
        "handoff at tmp/handoffs/OVERSEER-HANDOFF.md",
        "follow with unified exec (exec_command) and a 600-second process deadline",
        "poll its session_id with write_stdin, empty chars and yield_time_ms 300000",
        "read the mailbox and handle all new watch log lines",
        "re-arm from the next unhandled line",
        "Keep the turn open between polls",
    ] {
        assert!(
            turns[0].contains(instruction),
            "missing {instruction}: {turns:?}"
        );
    }
    assert_eq!(units_started(&bin), 1, "the controller's one watch");
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    stop_live_watch(&runner, &state);
}

/// The workflow's request against the real effect in one call, the healthy
/// path: the launch's steps with the Claude stub confirm in their own call,
/// and the record carries the launch's directory, model, account and pane;
/// the brief typed into the stub is the file the request named, which the
/// launch left standing; the record names the launch's posture and handoff.
#[test]
fn a_first_launch_confirmed_in_its_call_records_the_launchers_identity() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (bin, mut env) = watch_world(runner.state_dir());
    let work = runner.state_dir().join("work");
    let account = runner.state_dir().join("claude-account");
    std::fs::create_dir(&work).unwrap();
    github_skill_under(&work);
    std::fs::create_dir(&account).unwrap();
    let scripts = launcher_checkout(&runner, &bin, &mut env, &account, "claude");
    let launched = workflow_launch(
        &runner,
        &scripts,
        &bin,
        &env,
        &work,
        "claude",
        "fable",
        &stub("stub-confirm"),
    )
    .run();
    let started = launched.started();
    assert_eq!(
        started["outcome"],
        "confirmed",
        "{started}\n{}",
        stderr(launched.op())
    );
    let fleet = runner.fleet();
    let overseer = &fleet["controller"];
    assert_eq!(overseer["generation"], 1, "{overseer}");
    assert_eq!(overseer["cwd"], work.display().to_string(), "{overseer}");
    assert_eq!(
        overseer["account"],
        account.display().to_string(),
        "{overseer}"
    );
    assert_eq!(overseer["model"], "fable", "{overseer}");
    assert_eq!(overseer["pane"], runner_pane(&server), "{overseer}");
    assert_eq!(
        overseer["handoff"], "tmp/handoffs/OVERSEER-HANDOFF.md",
        "{overseer}"
    );
    assert_eq!(overseer["permission"], "bypass", "{overseer}");
    let intent = &fleet["intents"][0];
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    let brief = Path::new(intent["phase"]["brief"].as_str().unwrap());
    let text = std::fs::read_to_string(brief)
        .unwrap_or_else(|e| panic!("the brief left with the launch: {} {e}", brief.display()));
    assert_eq!(
        runner.stub_turns(&account, &work),
        vec![text.trim_end().to_owned()],
        "the start typed the file the launch wrote"
    );
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    stop_live_watch(&runner, &state);
}

/// The real hook installed in the checkout `work` as a kendex install has
/// it: a repository, the hook copied into its hook directory, the orch and
/// mailbox packages linked under its install, so the hook runs the shipped
/// wrapper, which [`run_hook`] points at the binary under test. Returns the
/// hook's path.
fn install_hook(work: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::symlink;
    let git = program("git")
        .args(["init", "-q"])
        .arg(work)
        .output()
        .unwrap();
    assert!(git.status.success(), "git init: {}", stderr(&git));
    let skills = shipped_scripts()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned();
    let installed = work.join(".agents/skills");
    std::fs::create_dir_all(&installed).unwrap();
    symlink(skills.join("orch"), installed.join("orch")).unwrap();
    symlink(skills.join("mailbox"), installed.join("mailbox")).unwrap();
    let hook = work.join(".claude/hooks/lane-mail-check.sh");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::copy(
        skills.parent().unwrap().join("hooks/lane-mail-check.sh"),
        &hook,
    )
    .unwrap();
    hook
}

/// The real installed hook's `PostModelSwitch` for the overseer `record`
/// names, run as the harness runs it from `work` under `home` and the
/// fleet's environment `env` ([`install_hook`]'s install, made once per
/// checkout). Returns the hook's output and the check the record carries
/// after it.
fn model_switch(
    runner: &Runner,
    env: &[(String, String)],
    home: &Path,
    work: &Path,
    record: &Value,
) -> (std::process::Output, Value) {
    let installed = work.join(".claude/hooks/lane-mail-check.sh");
    let hook = if installed.exists() {
        installed
    } else {
        install_hook(work)
    };
    let session = record["session_id"].as_str().unwrap();
    let payload = json!({
        "session_id": session,
        "hook_event_name": "PostModelSwitch",
        "to_model": "claude-sonnet-5-5",
        "transcript_path": project_dir(home, work).join(format!("{session}.jsonl")),
    });
    let out = run_hook(runner, &hook, env, home, work, record, &payload);
    (out, runner.fleet()["controller"]["model_check"].clone())
}

/// The installed `hook` run as the harness runs it for the overseer
/// `record` names, from `work` under `home` and `env`, `payload` on its
/// standard input, inside the record's pane on the runner's server; the
/// shipped wrapper it runs finds the binary under test in the row's own
/// runtime cache ([`place_built_runtime`]).
fn run_hook(
    runner: &Runner,
    hook: &Path,
    env: &[(String, String)],
    home: &Path,
    work: &Path,
    record: &Value,
    payload: &Value,
) -> std::process::Output {
    use std::io::Write;
    let cache = env
        .iter()
        .find(|(name, _)| name == "AGENT_RUNTIME_CACHE")
        .map_or_else(
            || runner.state_dir().join("runtime-cache"),
            |(_, value)| std::path::PathBuf::from(value),
        );
    place_built_runtime(&cache);
    let mut child = program("/bin/bash");
    for (name, value) in env {
        child.env(name, value);
    }
    let mut child = child
        .arg(hook)
        .current_dir(work)
        .env("AGENT_RUNTIME_CACHE", &cache)
        .env("ORCH_STATE_DIR", runner.state_dir())
        .env("CLAUDE_CONFIG_DIR", home)
        .env("TMUX", format!("{},0,0", runner.server_socket.display()))
        .env("TMUX_PANE", record["pane"].as_str().unwrap())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

const MODEL_SWITCHED: &str = "lane-mail-check: model-switched=fable observed=claude-sonnet-5-5";

/// The recovery the real hook asked after a model switch, followed to its
/// settled outcome: the transfer of generation `generation` confirmed, the
/// successor published on the model the predecessor was launched with
/// (`launched`), not the one it switched to, on the same account, under the
/// snapshot the handoff verb wrote over the predecessor's: one `Start here`
/// line at that generation, the recovery's own words below it.
fn recovered(runner: &Runner, work: &Path, generation: u64, launched: &str, account: &Value) {
    let intent =
        runner.wait_intent_settled(&format!("request-transfer:overseer:{generation}:"), SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["generation"], generation + 1, "{overseer}");
    assert_eq!(
        overseer["model"], launched,
        "the launched model: {overseer}"
    );
    assert_eq!(&overseer["account"], account, "{overseer}");
    let snapshot = std::fs::read_to_string(work.join("tmp/handoffs/OVERSEER-HANDOFF.md")).unwrap();
    let headers: Vec<&str> = snapshot
        .lines()
        .filter(|l| l.starts_with("Start here:"))
        .collect();
    assert_eq!(headers.len(), 1, "{snapshot}");
    assert!(
        headers[0].ends_with(&format!(" generation={generation}")),
        "{snapshot}"
    );
    assert!(
        snapshot.contains(&format!(
            "The predecessor changed from {launched} to claude-sonnet-5-5."
        )),
        "{snapshot}"
    );
}

const HERDR_CONTROLLER_GUARD: &str = "#!/bin/sh\nif [ \"${AGENT_RUNTIME_MANAGED+x}\" = x ] && [ \"$1\" = --first-start ] && [ \"$2\" = -- ]; then\n  shift 2\n  unset AGENT_RUNTIME_MANAGED\n  umask 027\n  exec \"$@\"\nfi\nexec sleep 60\n";

#[test]
fn a_fresh_unguarded_transfer_refuses_before_replaying_owed_notices() {
    if !has_herdr() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let home = runner.state_dir().canonicalize().unwrap();
    let core = HerdrCore::with_shell(dir.path().join("hc"), HERDR_CONTROLLER_GUARD);
    let socket = core.root.join("hc.sock");
    let started = runner.op_fleet_env(
        &json!({"op": "start-controller", "controller": pending(&home)}),
        &[("AGENT_RUNTIME_HOST", "tmux")],
    );
    assert_eq!(effect_report(&started)["intent"]["outcome"], "confirmed");
    std::fs::write(
        core.root.join("config/herdr-core/config.toml"),
        "shell = [\"/bin/sh\"]\n",
    )
    .unwrap();
    let mut fleet = runner.fleet();
    fleet["intents"][0]["notice"] = json!({
        "key": "fixture-owed",
        "text": "notice owed by the older outcome",
        "owner": "owed",
    });
    runner.write_fleet(&fleet);
    let original = &fleet["controller"];
    let generation = original["generation"].as_u64().unwrap();
    let handoff = home.join("transfer-handoff.md");
    std::fs::write(
        &handoff,
        format!("Start here: fixture generation={generation}\n"),
    )
    .unwrap();
    let brief = home.join("transfer-brief.md");
    std::fs::write(&brief, "Take the fleet.").unwrap();
    let mut successor = pending(&home);
    successor["handoff"] = json!(handoff);
    let mut request = json!({
        "op": "request-transfer",
        "cause": "live",
        "expected": original,
        "successor": successor,
        "brief_file": brief,
    });
    let record = agent_runtime::record::fleet_path(&home);
    let before = std::fs::read(&record).unwrap();
    let before_panes = server.panes();
    let before_terminals = core.run(&["ls", "--json"]).stdout;
    let orch = runner.op_fleet_env(
        &request,
        &[
            ("AGENT_RUNTIME_HOST", "hc"),
            ("HC_SOCKET", socket.to_str().unwrap()),
        ],
    );
    assert_eq!(
        reply(&orch)["refusal"]["key"],
        "hc-entry-ineligible",
        "{}",
        stderr(&orch)
    );
    assert_eq!(std::fs::read(&record).unwrap(), before);

    let request_path = home.join("transfer-request.json");
    std::fs::write(&request_path, request.to_string()).unwrap();
    let mut launcher = program(agent_runtime());
    runner.apply_env(&mut launcher);
    let agent = launcher
        .env("AGENT_RUNTIME_HOST", "hc")
        .env("HC_SOCKET", &socket)
        .args(["controller", "transfer", "--record"])
        .arg(&record)
        .arg("--request")
        .arg(request_path)
        .arg("--mail-program")
        .arg(lane_mail())
        .arg("--mail-root")
        .arg(&home)
        .output()
        .unwrap();
    assert_eq!(
        reply(&agent)["refusal"]["key"],
        "hc-entry-ineligible",
        "{}",
        stderr(&agent)
    );
    assert_eq!(std::fs::read(&record).unwrap(), before);
    assert_eq!(server.panes(), before_panes);
    assert_eq!(core.run(&["ls", "--json"]).stdout, before_terminals);

    let fixture_config = core.root.join("config/herdr-core/config.toml");
    std::fs::write(&fixture_config, "socket = [\n").unwrap();
    let refused = runner.op_fleet_env(
        &request,
        &[
            ("AGENT_RUNTIME_HOST", "hc"),
            ("HC_SOCKET", ""),
            ("HC_TERMINAL_SOCKET", socket.to_str().unwrap()),
            (
                "XDG_CONFIG_HOME",
                core.root.join("config").to_str().unwrap(),
            ),
        ],
    );
    assert_eq!(
        reply(&refused)["refusal"]["key"],
        "hc-selector-invalid",
        "{}",
        stderr(&refused)
    );
    assert_eq!(std::fs::read(&record).unwrap(), before);

    let guard = core.root.join(".local/bin/agent-terminal-shell");
    std::fs::write(
        &fixture_config,
        format!("shell = {}\nnotes = false\n", json!([guard])),
    )
    .unwrap();
    let pane = original["pane"].as_str().unwrap();
    let pid = original["harness_pid"].as_u64().unwrap();
    assert!(
        program("kill")
            .args(["-KILL", &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    wait_until("the exact pane is retained dead", SETTLE, || {
        server.pane_dead(pane)
    });
    request["cause"] = json!("dead");
    let started = runner.transfer_started_env(
        &request,
        &[
            ("AGENT_RUNTIME_HOST", "hc"),
            ("HC_SOCKET", socket.to_str().unwrap()),
        ],
    );
    let intent = runner.wait_intent_settled(started["intent"].as_str().unwrap(), SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert_eq!(runner.fleet()["controller"]["runtime"], "herdr");
}

#[test]
fn a_cold_herdr_fleet_refuses_a_tmux_transfer_without_destination_reach() {
    use agent_runtime::clock::SystemClock;
    use agent_runtime::journal::Env;
    use agent_runtime::record::Locking;
    use agent_runtime::settings::Roots;
    use orch_runtime::{settings, watch::overseer};

    if !has_herdr() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let home = runner.state_dir().canonicalize().unwrap();
    let core = HerdrCore::with_shell(dir.path().join("hc"), HERDR_CONTROLLER_GUARD);
    let socket = core.root.join("hc.sock");
    let started = runner.op_fleet_env(
        &json!({"op": "start-controller", "controller": pending(&home)}),
        &[
            ("AGENT_RUNTIME_HOST", "hc"),
            ("HC_SOCKET", socket.to_str().unwrap()),
            ("TMUX", ""),
        ],
    );
    assert_eq!(effect_report(&started)["intent"]["outcome"], "confirmed");
    let controller = runner.fleet()["controller"].clone();
    assert!(controller.get("server_socket").is_none(), "{controller}");
    let handoff = home.join("transfer-handoff.md");
    std::fs::write(
        &handoff,
        format!(
            "Start here: fixture generation={}\n",
            controller["generation"]
        ),
    )
    .unwrap();
    let mut request = request_for(&controller, &home, "live");
    request["expected"] = controller;
    request["successor"]["handoff"] = json!(handoff);
    let request_file = home.join("transfer-request.json");
    let brief = home.join("transfer-brief.md");
    std::fs::write(&brief, "Take the fleet.").unwrap();
    request["brief_file"] = json!(brief);
    std::fs::write(&request_file, request.to_string()).unwrap();

    let record = agent_runtime::record::fleet_path(&home);
    let before = std::fs::read(&record).unwrap();
    let before_terminals = core.run(&["ls", "--json"]).stdout;
    let mut launcher = program(agent_runtime());
    runner.apply_env(&mut launcher);
    let agent = launcher
        .env("AGENT_RUNTIME_HOST", "tmux")
        .env("HC_SOCKET", &socket)
        .env("TMUX", "")
        .args(["controller", "transfer", "--record"])
        .arg(&record)
        .arg("--request")
        .arg(request_file)
        .arg("--mail-program")
        .arg(lane_mail())
        .arg("--mail-root")
        .arg(&home)
        .output()
        .unwrap();
    assert_eq!(
        reply(&agent)["refusal"]["key"],
        "tmux-server-unnamed",
        "{}",
        stderr(&agent)
    );
    assert_eq!(std::fs::read(&record).unwrap(), before);

    let mut loaded = settings::load(
        &Roots {
            project: home.clone(),
            common: home.clone(),
        },
        &[
            (
                "ORCH_AGENT_RUNTIME".into(),
                agent_runtime().as_os_str().to_owned(),
            ),
            ("LANE_MAIL_CLI".into(), lane_mail().as_os_str().to_owned()),
        ],
        &settings::Flags {
            state_dir: Some(home.clone()),
            private_env: false,
        },
    )
    .unwrap();
    loaded.reach = Some(agent_runtime::effects::Reach {
        mail_program: lane_mail().to_path_buf(),
        mail_root: home,
        socket: None,
        notice_to: agent_runtime::effects::NoticeAudience::Overseer,
    });
    let err = overseer::run_transfer(
        &record,
        &loaded,
        &Env::system().unwrap(),
        Locking::FLOCK,
        &SystemClock,
        serde_json::from_value(request.clone()).unwrap(),
    )
    .unwrap_err();
    assert_eq!(err.key(), "tmux-server-unnamed", "{err}");
    assert_eq!(std::fs::read(&record).unwrap(), before);
    assert_eq!(core.run(&["ls", "--json"]).stdout, before_terminals);

    let hidden = socket.with_extension("hidden");
    std::fs::rename(&socket, &hidden).unwrap();
    let refused = runner.op_fleet_env(&request, &[("AGENT_RUNTIME_HOST", "tmux")]);
    std::fs::rename(&hidden, &socket).unwrap();
    assert_eq!(
        reply(&refused)["refusal"]["key"],
        "io-failed",
        "{}",
        stderr(&refused)
    );
    assert_eq!(std::fs::read(&record).unwrap(), before);
}

#[test]
fn a_tmux_transfer_refuses_to_retire_an_adopted_child_over_its_live_shell() {
    if !has_herdr() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let home = runner.state_dir().canonicalize().unwrap();
    let core = HerdrCore::with_shell(dir.path().join("hc"), HERDR_CONTROLLER_GUARD);
    let terminals = core.run(&["ls", "--json"]).stdout;
    let pane = server.panes().remove(0);
    let shell = server.pane_pid(&pane);
    let id = "a8bf284a-7556-42a7-98de-20c7660878b8";
    server.send_line(
        &pane,
        &format!(
            "cd '{}' && CLAUDE_CONFIG_DIR='{}' '{}' --session-id {id}",
            home.display(),
            home.display(),
            stub("stub-confirm").display()
        ),
    );
    server.await_composer(&pane);
    let adopted = adopt(
        &runner,
        &pane,
        &home,
        &["--session-id", id, "--home", home.to_str().unwrap()],
    );
    assert_eq!(reply(&adopted)["ok"], true, "{}", stderr(&adopted));
    let fleeted = runner.fleet();
    let source = &fleeted["controller"];
    let worker = source["harness_pid"].as_u64().unwrap() as u32;
    assert_ne!(shell, worker);
    let handoff = home.join("parent-shell-handoff.md");
    runner.snapshot(&handoff);
    let mut successor = pending(&home);
    successor["handoff"] = json!(handoff);
    let request = json!({"op": "request-transfer", "cause": "live", "expected": source, "successor": successor});
    let response = runner.op_fleet_env(
        &request,
        &[
            ("AGENT_RUNTIME_HOST", "hc"),
            ("HC_SOCKET", core.root.join("hc.sock").to_str().unwrap()),
        ],
    );
    assert_eq!(
        reply(&response)["refusal"]["key"],
        "predecessor-pane-not-dedicated",
        "{}",
        stderr(&response)
    );
    assert_eq!(runner.fleet(), fleeted);
    assert_eq!(server.pane_pid(&pane), shell);
    assert_eq!(server.harness_pid(&pane), worker);
    assert!(live(shell) && live(worker));
    assert_eq!(core.run(&["ls", "--json"]).stdout, terminals);
}

#[test]
fn lanes_keep_exact_reach_across_two_tmux_departures() {
    if !has_herdr() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let a = Server::start(&dir.path().join("a"), "fleet");
    let b = Server::start(&dir.path().join("b"), "fleet");
    let decoy = Server::start(&dir.path().join("decoy"), "fleet");
    let core = HerdrCore::with_shell(dir.path().join("hc"), HERDR_CONTROLLER_GUARD);
    let hc = core.root.join("hc.sock");
    let mut runner = suite_runner(&a, "stub-confirm");
    runner.init_fleet();
    let home = runner.state_dir().canonicalize().unwrap();
    let [first, others @ ..] =
        ["KEN-1", "KEN-2", "KEN-3", "KEN-4"].map(|item| dir.path().join(item));
    worker_checkouts(&home, &first, &others);

    // A confined lane sees a fresh /tmp, so its harness must sit under a
    // root the launch binds, not beside the tempdir's servers.
    let dialog_stub = home.join("dialog-stub/claude");
    std::fs::create_dir(dialog_stub.parent().unwrap()).unwrap();
    let fixture = std::fs::read_to_string(stub("stub-confirm")).unwrap();
    let anchor = "while IFS= read -r line; do\n";
    assert_eq!(fixture.matches(anchor).count(), 1);
    write_executable(
        &dialog_stub,
        fixture.replace(
            anchor,
            concat!(
                "while IFS= read -r line; do\n",
                "  if [ \"$line\" = show-retained-dialog ]; then\n",
                "    printf 'Do you want to proceed?\\n\\xe2\\x9d\\xaf 1. Yes\\n  2. No\\n'\n",
                "    IFS= read -r unused || exit\n",
                "    printf '\\033[2J\\033[Hretained dialog accepted\\n\\xe2\\x9d\\xaf\\xc2\\xa0\\n  ? for shortcuts\\n'\n",
                "    continue\n",
                "  fi\n",
            ),
        ),
    );
    runner.stub = dialog_stub;

    let ambient = |server: &Server| format!("{},0,0", server.socket.display());
    let controller = effect_report(&runner.op_fleet_env(
        &json!({"op": "start-controller", "controller": pending(&home)}),
        &[("AGENT_RUNTIME_HOST", "tmux")],
    ));
    assert_eq!(controller["intent"]["outcome"], "confirmed", "{controller}");
    let launch = |item: &str, caller: &Server| {
        let worker = dir.path().join(item);
        let launched = effect_report(&runner.op_fleet_env(
            &launch_request(item, &worker),
            &[("TMUX", &ambient(caller))],
        ));
        assert_eq!(launched["intent"]["outcome"], "confirmed", "{launched}");
        launched["lane"].clone()
    };
    let lane_a = launch("KEN-1", &a);
    let transfer = |host: &str, caller: &Server| {
        let before = runner.fleet()["controller"].clone();
        let generation = before["generation"].as_u64().unwrap();
        let handoff = home.join(format!("handover-{generation}.md"));
        let brief = home.join(format!("brief-{generation}.md"));
        std::fs::write(
            &handoff,
            format!("Start here: fixture generation={generation}\n"),
        )
        .unwrap();
        std::fs::write(&brief, "Continue after changing controller hosts.").unwrap();
        let mut successor = pending(&home);
        successor["handoff"] = json!(handoff);
        let effect = runner.transfer_started_env(
            &json!({
                "op": "request-transfer", "cause": "live", "expected": before,
                "successor": successor, "brief_file": brief, "session": "fleet",
            }),
            &[
                ("AGENT_RUNTIME_HOST", host),
                ("TMUX", &ambient(caller)),
                ("HC_SOCKET", hc.to_str().unwrap()),
            ],
        );
        let id = effect["intent"].as_str().unwrap();
        let intent = runner.wait_intent_settled(id, SETTLE);
        if intent["outcome"] == "unconfirmed" {
            // Herdr can still be updating its terminal after the original
            // process ended. The unread cleanup leaves the intent for replay.
            assert_eq!(host, "tmux", "{intent}");
            assert_eq!(
                intent["observation"]["note"], "predecessor-cleanup-unreadable",
                "{intent}"
            );
            assert_eq!(
                intent["observation"]["cause"], "hc-foreground-unreadable",
                "{intent}"
            );
            let env = [
                ("TMUX", ambient(caller)),
                ("HC_SOCKET", hc.display().to_string()),
            ];
            let env = env.each_ref().map(|(key, value)| (*key, value.as_str()));
            wait_until(
                "the exact Herdr retirement becomes readable",
                SETTLE,
                || {
                    let replay = runner.run_env(&["reconcile", "--fleet"], &env);
                    assert!(replay.status.success(), "{}", stderr(&replay));
                    runner.fleet()["controller"]["generation"] == generation + 1
                },
            );
        }
        let intent = runner.wait_intent_settled(id, SETTLE);
        assert_eq!(intent["outcome"], "confirmed", "{intent}");
        assert_eq!(runner.fleet()["controller"]["generation"], generation + 1);
    };
    let endpoint = |server: &Server| {
        json!({
            "socket": server.socket, "pid": server.pid, "start": server.start,
        })
    };
    // A departure records the server process's start beside its endpoint;
    // a lane's own reach does not.
    let retained = |server: &Server| {
        let mut retained = endpoint(server);
        retained["process_start"] = json!(server.process_start);
        retained
    };
    let untouched = decoy.panes();
    transfer("hc", &a);
    assert_eq!(runner.fleet()["lane_tmux_servers"], json!([retained(&a)]));
    assert_eq!(launch("KEN-2", &decoy)["tmux_reach"], endpoint(&a));

    transfer("tmux", &b);
    assert_eq!(
        runner.fleet()["controller"]["server_socket"],
        json!(b.socket)
    );
    assert_eq!(runner.fleet()["lane_tmux_servers"], json!([retained(&a)]));
    let lane_b = launch("KEN-3", &decoy);
    assert_eq!(lane_b["tmux_reach"], endpoint(&b));
    assert_eq!(lane_a["launch"]["pane"], lane_b["launch"]["pane"]);
    let pane = lane_a["launch"]["pane"].as_str().unwrap();
    let drawn = |server: &Server, text: &str| {
        let out = tmux(&server.socket, &["capture-pane", "-p", "-t", pane]);
        assert!(out.status.success(), "{}", stderr(&out));
        String::from_utf8_lossy(&out.stdout).contains(text)
    };
    for server in [&a, &b] {
        server.send_line(pane, "show-retained-dialog");
        wait_until("the private lane drew its dialog", SETTLE, || {
            drawn(server, "Do you want to proceed?")
        });
    }

    transfer("hc", &b);
    assert_eq!(
        runner.fleet()["lane_tmux_servers"],
        json!([retained(&b), retained(&a)])
    );
    for (item, server, other) in [("KEN-1", &a, &b), ("KEN-3", &b, &a)] {
        let other_before = drawn(other, "retained dialog accepted");
        let key = runner.run_env(
            &["lane", "key", "--item", item, "--key", "Enter"],
            &[("TMUX", &ambient(&decoy))],
        );
        assert!(key.status.success(), "{}", stderr(&key));
        wait_until("only the recorded lane accepted the dialog", SETTLE, || {
            drawn(server, "retained dialog accepted")
        });
        assert_eq!(drawn(other, "retained dialog accepted"), other_before);
    }
    assert_retained_wake_pass(&home, &runner.stub, &ambient(&decoy));
    assert_eq!(launch("KEN-4", &decoy)["tmux_reach"], endpoint(&b));
    assert_eq!(decoy.panes(), untouched);
}

#[test]
fn a_real_stray_pass_keeps_equal_pane_ids_on_separate_servers() {
    use agent_runtime::settings::Roots;
    use orch_runtime::settings::{self, Flags, WallRelaunch};
    use orch_runtime::watch::{Baseline, Event, hosted, lanes};

    if !isolated_row("a_real_stray_pass_keeps_equal_pane_ids_on_separate_servers") || !has_herdr() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let a = Server::start(&dir.path().join("a"), "fleet");
    let b = Server::start(&dir.path().join("b"), "fleet");
    let decoy = Server::start(&dir.path().join("decoy"), "fleet");
    let core = HerdrCore::with_shell(dir.path().join("hc"), HERDR_CONTROLLER_GUARD);
    let hc = core.root.join("hc.sock");
    let runner = suite_runner(&a, "stub-confirm");
    runner.init_fleet();
    let home = runner.state_dir().canonicalize().unwrap();
    let stray = a.open_window("departed-unowned", &home, "exec sleep 120");
    let start = |server: &Server| {
        let report = effect_report(&runner.op_fleet_env(
            &json!({"op": "start-controller", "controller": pending(&home)}),
            &[
                ("AGENT_RUNTIME_HOST", "tmux"),
                ("TMUX", &format!("{},0,0", server.socket.display())),
            ],
        ));
        assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    };
    start(&a);
    for (index, (host, server)) in [("hc", &a), ("tmux", &b)].into_iter().enumerate() {
        let handoff = home.join(format!("stray-handoff-{index}.md"));
        let brief = home.join(format!("stray-brief-{index}.md"));
        std::fs::write(
            &handoff,
            format!(
                "Start here: fixture generation={}\n\nWatch the fleet from its next host.",
                index + 1
            ),
        )
        .unwrap();
        std::fs::write(&brief, "Review the retained fleet sessions.").unwrap();
        let mut successor = pending(&home);
        successor["handoff"] = json!(handoff);
        let tmux = format!("{},0,0", server.socket.display());
        let env = [
            ("AGENT_RUNTIME_HOST", host),
            ("TMUX", tmux.as_str()),
            ("HC_SOCKET", hc.to_str().unwrap()),
        ];
        let effect = runner.transfer_started_env(
            &json!({
                "op": "request-transfer", "cause": "live", "expected": runner.fleet()["controller"],
                "successor": successor, "brief_file": brief, "session": "fleet",
            }),
            &env,
        );
        let id = effect["intent"].as_str().unwrap();
        let intent = runner.wait_intent_settled(id, SETTLE);
        if intent["outcome"] == "unconfirmed" {
            assert_eq!(host, "tmux", "{intent}");
            assert_eq!(
                intent["observation"]["note"],
                "predecessor-cleanup-unreadable"
            );
            wait_until("Herdr predecessor cleanup is observable", SETTLE, || {
                let replay = runner.run_env(&["reconcile", "--fleet"], &env);
                assert!(replay.status.success(), "{}", stderr(&replay));
                runner.fleet()["controller"]["generation"] == 3
            });
        }
        let intent = runner.wait_intent_settled(id, SETTLE);
        assert_eq!(intent["outcome"], "confirmed", "{intent}");
    }
    assert_eq!(runner.fleet()["controller"]["pane"], stray);
    assert_eq!(
        runner.fleet()["controller"]["server_socket"],
        json!(b.socket)
    );
    assert_eq!(
        runner.fleet()["lane_tmux_servers"],
        json!([{
            "socket": a.socket, "pid": a.pid, "start": a.start,
            "process_start": a.process_start,
        }])
    );
    let path = agent_runtime::record::fleet_path(&home);
    let fleet = orch_runtime::state::load(&path)
        .unwrap()
        .unwrap()
        .into_fleet(&path)
        .unwrap();
    let settings = settings::load(
        &Roots {
            project: home.clone(),
            common: home.clone(),
        },
        &[],
        &Flags {
            state_dir: Some(home.clone()),
            private_env: false,
        },
    )
    .unwrap();
    let route = lanes::WallRoute {
        relaunch: WallRelaunch::Ask,
        walk: &|_, _| panic!("the stray pass does not walk accounts"),
        preference: None,
        host: Ok(None),
        halted: &|_| Ok(false),
        exited: &|_| panic!("the stray pass does not relaunch"),
        start: &|_| panic!("the stray pass does not start jobs"),
    };
    let owned_b = b.panes();
    let prior_a = a.panes();
    let prior_decoy = decoy.panes();
    let observed = lanes::observe(&lanes::Pass {
        fleet: &fleet,
        fleet_path: &path,
        readers: &lanes::Readers::kernel(),
        baseline: &Baseline::default(),
        settings: &settings.watch.get().unwrap(),
        now: 1_800_000_000,
        session: Some("fleet"),
        own_panes: &[],
        state_dir: &home,
        claim_store: &settings.claim_store,
        account_state: &settings.account_state,
        scripts: &home,
        route: &route,
        wall_pauses: &|_| panic!("there are no walls"),
        hosted: &hosted::Reads {
            gh: Path::new("/nonexistent"),
            roster: &|| panic!("there are no hosted lanes"),
            project: &home,
            reads: &settings.reads,
        },
        copilot_home: None,
        server: Some(&decoy.socket),
    });
    assert!(observed.failed.is_none(), "{observed:?}");
    let same_pane: Vec<_> = observed
        .events
        .iter()
        .filter_map(|event| match event {
            Event::StrayWindow {
                pane, name, server, ..
            } if pane == &stray || *server == u64::from(decoy.pid) => {
                Some((*server, name.as_str()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        same_pane,
        [(u64::from(a.pid), "departed-unowned")],
        "{observed:?}"
    );
    assert_eq!(a.panes(), prior_a);
    assert_eq!(b.panes(), owned_b);
    assert_eq!(decoy.panes(), prior_decoy);

    runner.op_fleet(&json!({"op": "stop-controller"}));
    let stop = runner.wait_intent_settled("stop-controller:", SETTLE);
    assert_eq!(stop["outcome"], "confirmed", "{stop}");
    start(&b);
    let worker = dir.path().join("worker");
    worker_checkouts(&home, &worker, &[]);
    let launch = effect_report(&runner.op_fleet_env(
        &launch_request("KEN-1", &worker),
        &[("TMUX", &format!("{},0,0", decoy.socket.display()))],
    ));
    assert_eq!(launch["intent"]["outcome"], "confirmed", "{launch}");
    assert_eq!(
        launch["lane"]["tmux_reach"],
        json!({
            "socket": b.socket, "pid": b.pid, "start": b.start,
        })
    );
    assert_eq!(a.panes(), prior_a);
    assert_eq!(decoy.panes(), prior_decoy);
}

fn assert_retained_wake_pass(home: &Path, stub: &Path, ambient: &str) {
    use agent_runtime::clock::{Clock, SystemClock};
    use agent_runtime::settings::Roots;
    use orch_runtime::schedule::Duty;
    use orch_runtime::settings::{self, Flags};
    use orch_runtime::watch::{Baseline, Change, Tick, wake};

    let settings = settings::load(
        &Roots {
            project: home.to_path_buf(),
            common: home.to_path_buf(),
        },
        &[
            ("TMUX".into(), ambient.into()),
            (
                "ORCH_AGENT_RUNTIME".into(),
                agent_runtime().as_os_str().into(),
            ),
            (
                "AGENT_RUNTIME_HARNESS_BINARIES".into(),
                format!("claude={}", stub.display()).into(),
            ),
            ("LANE_MAIL_CLI".into(), lane_mail().as_os_str().into()),
        ],
        &Flags {
            state_dir: Some(home.to_path_buf()),
            private_env: false,
        },
    )
    .unwrap();
    let mut baseline = Baseline::default();
    for item in ["KEN-1", "KEN-3"] {
        baseline.apply(Change::Set {
            kind: wake::UNREAD_KIND.into(),
            identity: item.into(),
            value: "1".into(),
        });
    }
    let record = agent_runtime::record::fleet_path(home);
    let pass = wake::body(&record, &settings)(&Tick {
        duty: Duty::Wake,
        now: SystemClock.now(),
        wall: SystemClock
            .wall()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
        baseline: &baseline,
        clock: &SystemClock,
    })
    .unwrap();
    assert!(pass.failed.is_none(), "{pass:?}");
    for item in ["KEN-1", "KEN-3"] {
        assert!(
            pass.events
                .iter()
                .any(|event| event.render() == format!("EVENT wake-delivered {item}")),
            "{pass:?}"
        );
    }
}

#[test]
fn a_mixed_host_transfer_recovers_on_both_sides_of_exact_retirement() {
    use agent_runtime::host::{self, PaneState};
    use agent_runtime::process::{self, Identity};
    use agent_runtime::reading::Reading;

    if !has_herdr() {
        return;
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Replay {
        Publish,
        SuccessorEnded,
        PredecessorReplaced,
    }
    for (predecessor_host, successor_host, signal_before_loss, replay) in [
        ("tmux", "hc", false, Replay::Publish),
        ("tmux", "hc", true, Replay::Publish),
        ("hc", "tmux", false, Replay::Publish),
        ("hc", "tmux", true, Replay::Publish),
        ("hc", "tmux", false, Replay::SuccessorEnded),
        ("tmux", "hc", true, Replay::SuccessorEnded),
        ("hc", "tmux", false, Replay::PredecessorReplaced),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let home = runner.state_dir().canonicalize().unwrap();
        let guard = if replay == Replay::PredecessorReplaced {
            HERDR_CONTROLLER_GUARD.replace("exec sleep 60", &format!(
                "cd '{}' && export CLAUDE_CONFIG_DIR='{}' && exec '{}' --session-id replace-source",
                home.display(), home.display(), stub("stub-confirm").display()
            ))
        } else {
            HERDR_CONTROLLER_GUARD.to_owned()
        };
        let core = HerdrCore::with_shell(dir.path().join("hc"), &guard);
        let core_socket = core.root.join("hc.sock");
        let shell_pane = server.panes().remove(0);
        let shell_pid = server.pane_pid(&shell_pane);
        let shell = Identity {
            pid: shell_pid,
            start: start_of(shell_pid),
        };
        let adopted = predecessor_host == "tmux";
        if adopted {
            let id = "a8bf284a-7556-42a7-98de-20c7660878b8";
            let command = format!(
                "cd '{}' && export CLAUDE_CONFIG_DIR='{}' && exec '{}' --session-id {id}",
                home.display(),
                home.display(),
                stub("stub-confirm").display()
            );
            if signal_before_loss {
                server.send_line(&shell_pane, &command);
            } else {
                let started = tmux(
                    &server.socket,
                    &["respawn-pane", "-k", "-t", &shell_pane, &command],
                );
                assert!(started.status.success(), "{}", stderr(&started));
            }
            let kept = tmux(
                &server.socket,
                &[
                    "set-option",
                    "-p",
                    "-t",
                    &shell_pane,
                    "remain-on-exit",
                    "on",
                ],
            );
            assert!(kept.status.success(), "{}", stderr(&kept));
            server.await_composer(&shell_pane);
            wait_until("the manually started Claude session stands", SETTLE, || {
                project_dir(&home, &home)
                    .join(format!("{id}.jsonl"))
                    .is_file()
            });
            let out = adopt(
                &runner,
                &shell_pane,
                &home,
                &["--session-id", id, "--home", home.to_str().unwrap()],
            );
            assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
        } else {
            let source = runner.op_fleet_env(
                &json!({"op": "start-controller", "controller": pending(&home)}),
                &[
                    ("AGENT_RUNTIME_HOST", predecessor_host),
                    ("HC_SOCKET", core_socket.to_str().unwrap()),
                ],
            );
            let started = effect_report(&source);
            assert_eq!(started["intent"]["outcome"], "confirmed", "{started}");
        }
        let mut original_fleet = runner.fleet();
        original_fleet["controller"]["session_rows"] = json!(home.join("predecessor-rows.jsonl"));
        original_fleet["controller"]["model_check"] =
            json!({"outcome": "unavailable", "session_id": "predecessor"});
        runner.write_fleet(&original_fleet);
        let before = original_fleet["controller"].clone();
        let generation = before["generation"].as_u64().unwrap();
        let predecessor = Identity {
            pid: before["harness_pid"].as_u64().unwrap() as u32,
            start: before["harness_start"].as_str().unwrap().to_owned(),
        };
        if adopted {
            assert_eq!(before["pane"], shell_pane);
            assert_eq!(predecessor.pid, server.pane_pid(&shell_pane));
            if signal_before_loss {
                assert_eq!(predecessor, shell);
            }
        }
        let reading = || process::still_runs(&predecessor);
        assert!(matches!(reading(), Reading::Live(_)), "{before}");
        let sibling = before["pane"]
            .as_str()
            .filter(|_| predecessor_host == "tmux" && signal_before_loss)
            .map(|pane| split_sleep_sibling(&server, pane));
        let lane = if sibling.is_some() && replay == Replay::Publish {
            let worker = dir.path().join("worker");
            worker_checkouts(&home, &worker, &[]);
            let launch = effect_report(&runner.op_fleet(&launch_request("KEN-1", &worker)));
            assert_eq!(launch["intent"]["outcome"], "confirmed", "{launch}");
            Some(runner.fleet()["lanes"][0].clone())
        } else {
            None
        };
        let tools = dir.path().join("signal-tools");
        std::fs::create_dir(&tools).unwrap();
        let reached = dir.path().join("stop-reached");
        let released = dir.path().join("release-stop");
        let after_signal = dir.path().join("signal-sent");
        let stop_reply = dir.path().join("stop-reply");
        mkfifo(&stop_reply);
        write_executable(
            &tools.join("kill"),
            format!(
                "#!/bin/sh
if [ \"$2\" != '{}' ]; then exec /bin/kill \"$@\"; fi
: > '{}'
while [ ! -f '{}' ]; do sleep 0.02; done
/bin/kill \"$@\" || exit
: > '{}'
read -r unused < '{}'
",
                predecessor.pid,
                reached.display(),
                released.display(),
                after_signal.display(),
                stop_reply.display(),
            ),
        );
        runner.tools = Some(tools.clone());
        let brief_text = "take the mixed host handover";
        let brief = home.join("mixed-handover.md");
        std::fs::write(&brief, brief_text).unwrap();
        let handoff = home.join("mixed-handoff.md");
        std::fs::write(
            &handoff,
            format!("Start here: fixture generation={generation}\n"),
        )
        .unwrap();
        let mut successor = pending(&home);
        successor["handoff"] = json!(handoff);
        let request = json!({
            "op": "request-transfer",
            "cause": "live",
            "expected": before,
            "successor": successor,
            "brief_file": brief,
        });
        let mut env = vec![
            ("AGENT_RUNTIME_HOST", successor_host),
            ("HC_SOCKET", core_socket.to_str().unwrap()),
        ];
        let inherited = (predecessor_host == "tmux"
            && replay == Replay::Publish
            && !signal_before_loss)
            .then(|| HerdrCore::with_shell(dir.path().join("decoy-hc"), HERDR_CONTROLLER_GUARD));
        let inherited_socket = inherited.as_ref().map(|core| core.root.join("hc.sock"));
        let config = dir.path().join("caller-settings");
        if let Some(socket) = &inherited_socket {
            std::fs::create_dir_all(config.join("herdr-core")).unwrap();
            std::fs::write(
                config.join("herdr-core/config.toml"),
                format!("socket = {}\n", json!(core_socket)),
            )
            .unwrap();
            env[1].1 = "";
            env.extend([
                ("HC_TERMINAL_SOCKET", socket.to_str().unwrap()),
                ("XDG_CONFIG_HOME", config.to_str().unwrap()),
            ]);
        }
        let handover = if replay == Replay::Publish && !signal_before_loss {
            hold_mixed_opening_and_answer(
                &runner, &tools, &request, &env, &reached, generation, brief_text,
            )
        } else {
            runner.transfer_started_env(&request, &env)
        };
        let intent_id = handover["intent"].as_str().unwrap();
        wait_until(
            "the controller reached its exact predecessor signal",
            SETTLE,
            || reached.is_file(),
        );
        let pending = runner.fleet();
        let intent = pending["intents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|intent| intent["id"] == intent_id)
            .unwrap();
        assert_eq!(pending["controller"]["generation"], generation);
        assert!(matches!(reading(), Reading::Live(_)));
        let phase = if successor_host == "hc" {
            &intent["phase"]["state"]
        } else {
            &intent["phase"]
        };
        assert_eq!(phase["phase"], "delivered", "{phase}");
        let delivered: Identity = serde_json::from_value(phase["identity"].clone()).unwrap();
        assert!(matches!(process::still_runs(&delivered), Reading::Live(_)));
        let tmux_successor = phase["pane"].as_str().map(|pane| {
            let socket = Path::new(phase["socket"].as_str().unwrap());
            let reached = host::recorded_server(socket, phase["server"].as_u64().unwrap()).unwrap();
            assert_eq!(reached.pid as u64, phase["server"].as_u64().unwrap());
            assert_eq!(reached.start, phase["server_start"].as_u64().unwrap());
            assert_eq!(phase["server_process_start"], start_of(reached.pid));
            let Reading::Live(PaneState::Running(fields)) = host::pane_state(&reached, pane) else {
                panic!("the delivered successor pane stands: {phase}");
            };
            assert_ne!(fields.pane.id, shell_pane);
            assert!(phase.get("idle_shell").is_none(), "{phase}");
            fields.pane
        });
        let session = phase["session"]["session_id"].as_str().unwrap();
        let transcript = Path::new(phase["session"]["file"].as_str().unwrap());
        let original = std::fs::read_to_string(transcript).unwrap();
        let rows: Vec<Value> = original
            .lines()
            .map(|row| serde_json::from_str(row).unwrap())
            .collect();
        assert!(
            rows.iter().any(|row| row["type"] == "assistant"),
            "{rows:?}"
        );
        assert_eq!(file_turns(transcript), [brief_text]);
        if signal_before_loss {
            std::fs::write(&released, "\n").unwrap();
            wait_until(
                "the exact predecessor ended before the stop reply",
                SETTLE,
                || after_signal.is_file() && matches!(reading(), Reading::Gone),
            );
        }
        let held = runner.wait_intent_settled(intent_id, SETTLE);
        assert_eq!(held["outcome"], "unconfirmed", "{held}");
        assert_eq!(runner.fleet()["controller"]["generation"], generation);
        assert_eq!(matches!(reading(), Reading::Gone), signal_before_loss);

        if successor_host == "tmux" && signal_before_loss {
            let mut fleet = runner.fleet();
            let saved = fleet["intents"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|intent| intent["id"] == intent_id)
                .unwrap();
            saved["phase"]["idle_shell"] = json!(shell_pane);
            runner.write_fleet(&fleet);
        }
        if predecessor_host == "hc" && !signal_before_loss && replay == Replay::Publish {
            let saved = transcript.with_extension("saved");
            std::fs::rename(transcript, &saved).unwrap();
            std::fs::create_dir(transcript).unwrap();
            let witness = dir.path().join("replay-stop-reached");
            write_executable(
                &tools.join("kill"),
                format!(
                    "#!/bin/sh\nif [ \"$2\" != '{}' ]; then exec /bin/kill \"$@\"; fi\n: > '{}'\nexit 1\n",
                    predecessor.pid,
                    witness.display(),
                ),
            );
            let unread = runner.run_env(
                &["reconcile", "--fleet"],
                &[("HC_SOCKET", core_socket.to_str().unwrap())],
            );
            std::fs::remove_dir(transcript).unwrap();
            std::fs::rename(&saved, transcript).unwrap();
            let report = reply(&unread);
            assert_eq!(
                report["result"]["refused"][0]["intent"], intent_id,
                "{report}"
            );
            assert_eq!(
                report["result"]["refused"][0]["refusal"], "io-failed",
                "{report}"
            );
            assert!(!witness.exists());
            assert!(matches!(reading(), Reading::Live(_)));
            assert_eq!(runner.fleet()["controller"]["generation"], generation);
            assert_eq!(std::fs::read_to_string(transcript).unwrap(), original);
        }

        if replay != Replay::Publish {
            let victim = if replay == Replay::SuccessorEnded {
                &delivered
            } else {
                &predecessor
            };
            assert!(matches!(process::still_runs(victim), Reading::Live(_)));
            assert!(
                program("kill")
                    .args(["-KILL", &victim.pid.to_string()])
                    .status()
                    .unwrap()
                    .success()
            );
            wait_until("the original process ended", SETTLE, || {
                matches!(process::still_runs(victim), Reading::Gone)
            });
            let replacement = if replay == Replay::PredecessorReplaced {
                let address = before["herdr"]["terminal"]["address"].as_str().unwrap();
                wait_until("the Guard has a replacement process", SETTLE, || {
                    let detail: Value =
                        serde_json::from_slice(&core.run(&["get", "--json", address]).stdout)
                            .unwrap();
                    detail["pid"]
                        .as_u64()
                        .is_some_and(|pid| pid != u64::from(predecessor.pid))
                });
                let detail: Value =
                    serde_json::from_slice(&core.run(&["get", "--json", address]).stdout).unwrap();
                let pid = detail["pid"].as_u64().unwrap() as u32;
                Some((address, pid, start_of(pid)))
            } else {
                None
            };
            runner.tools = None;
            let mut final_intent = Value::Null;
            wait_until(
                "the abandoned transfer releases its exact runner",
                SETTLE,
                || {
                    final_intent = runner.reconcile_one()["intent"].clone();
                    assert_eq!(runner.fleet()["controller"]["generation"], generation);
                    final_intent["outcome"] == "failed"
                },
            );
            if let Some((address, pid, start)) = replacement {
                let found: Value =
                    serde_json::from_slice(&core.run(&["get", "--json", address]).stdout).unwrap();
                assert_eq!(found["pid"], pid);
                assert_eq!(start_of(pid), start);
                assert_eq!(final_intent["observation"]["note"], "predecessor-replaced");
                assert_eq!(runner.fleet()["controller"]["herdr"], before["herdr"]);
            } else if !signal_before_loss {
                assert!(matches!(reading(), Reading::Live(_)));
            }
            if signal_before_loss {
                assert!(runner.fleet()["controller"]["pending"].is_object());
            }
            if !adopted {
                assert_eq!(server.pane_pid(&shell_pane), shell.pid);
            }
            assert_eq!(file_turns(transcript), [brief_text]);
            continue;
        }

        runner.tools = None;
        let decoy = Server::start(&dir.path().join("decoy-tmux"), "decoy");
        let decoy_panes = decoy.panes();
        let decoy_core = inherited.unwrap_or_else(|| {
            HerdrCore::with_shell(dir.path().join("decoy-hc"), HERDR_CONTROLLER_GUARD)
        });
        let decoy_terminals = decoy_core.run(&["ls", "--json"]).stdout;
        runner.env.extend([
            ("AGENT_RUNTIME_HOST".to_owned(), predecessor_host.to_owned()),
            ("TMUX".to_owned(), format!("{},0,0", decoy.socket.display())),
            (
                "HC_SOCKET".to_owned(),
                decoy_core.root.join("hc.sock").display().to_string(),
            ),
        ]);
        let deadline = Instant::now() + SETTLE;
        loop {
            let result = runner.reconcile_one();
            if result["intent"]["outcome"] == "confirmed" {
                break;
            }
            assert_eq!(result["intent"]["outcome"], "unconfirmed", "{result}");
            assert_eq!(runner.fleet()["controller"]["generation"], generation);
            assert!(
                Instant::now() < deadline,
                "{result}\n{}",
                String::from_utf8_lossy(&core.run(&["ls", "--all", "--json"]).stdout)
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        let published = runner.fleet()["controller"].clone();
        assert_eq!(published["generation"], generation + 1);
        assert_eq!(published["session_id"], session);
        let runtime = if successor_host == "hc" {
            "herdr"
        } else {
            "tmux"
        };
        assert_eq!(published["runtime"], runtime);
        assert!(published.get("model_check").is_none(), "{published}");
        assert_ne!(published["session_rows"], before["session_rows"]);
        assert_eq!(published["harness_pid"], delivered.pid);
        assert_eq!(published["harness_start"], delivered.start);
        assert!(matches!(process::still_runs(&delivered), Reading::Live(_)));
        if let Some(pane) = tmux_successor {
            assert!(published.get("herdr").is_none(), "{published}");
            assert!(published.get("session_rows").is_none(), "{published}");
            assert_eq!(published["pane"], pane.id);
            assert_eq!(published["server"], pane.server.pid.to_string());
            assert_eq!(published["server_start"], pane.server.start);
            assert_eq!(
                published["server_socket"],
                pane.server.socket.display().to_string()
            );
            let Reading::Live(PaneState::Running(fields)) =
                host::pane_state(&pane.server, &pane.id)
            else {
                panic!("the published successor pane stands: {published}");
            };
            assert_eq!(fields.pane, pane);
        } else {
            let mut binding = phase["herdr"].clone();
            assert!(
                binding
                    .as_object_mut()
                    .unwrap()
                    .remove("attempt")
                    .is_some_and(|attempt| attempt.is_string())
            );
            binding["foreground"] = phase["identity"].clone();
            assert_eq!(published["herdr"], binding);
            for key in [
                "pane",
                "server",
                "server_start",
                "server_socket",
                "tmux_session",
                "window",
            ] {
                assert!(published.get(key).is_none(), "{key}: {published}");
            }
            let binding: host::HerdrController = serde_json::from_value(binding.clone()).unwrap();
            let expected_rows = agent_runtime::rows::managed_herdr_session_file(
                &agent_runtime::settings::roots(&home)
                    .unwrap()
                    .common
                    .join(agent_runtime::rows::OVERSEER_DIR),
                &binding.terminal.local_name(),
            )
            .unwrap();
            assert_eq!(published["session_rows"], json!(expected_rows));
            core.run(&["get", "--json", binding.terminal.address.as_str()]);
        }
        assert!(matches!(reading(), Reading::Gone));
        assert_eq!(file_turns(transcript), [brief_text]);
        assert_eq!(decoy.panes(), decoy_panes);
        if let Some((pane, pid)) = sibling {
            assert!(server.panes().contains(&pane));
            assert!(live(pid));
        }
        if let Some(lane) = lane {
            close_and_relaunch_saved_lane(&runner, &server, &decoy, &lane);
        }
        assert_eq!(decoy_core.run(&["ls", "--json"]).stdout, decoy_terminals);
        if adopted && signal_before_loss {
            assert!(!server.panes().contains(&shell_pane));
        } else if adopted {
            assert!(server.pane_dead(&shell_pane));
        } else {
            assert!(server.panes().contains(&shell_pane));
            assert_eq!(server.pane_pid(&shell_pane), shell.pid);
            assert!(matches!(process::still_runs(&shell), Reading::Live(_)));
        }
        let repeated = runner.run(&["reconcile", "--fleet"]);
        assert!(repeated.status.success(), "{}", stderr(&repeated));
        assert_eq!(runner.fleet()["controller"], published);
    }
}

fn close_and_relaunch_saved_lane(runner: &Runner, server: &Server, decoy: &Server, lane: &Value) {
    let item = lane["item"].as_str().unwrap();
    let pane = lane["launch"]["pane"].as_str().unwrap();
    let pid = lane["launch"]["pid"].as_u64().unwrap() as u32;
    assert_eq!(
        runner.fleet()["lane_tmux_servers"],
        json!([{
            "socket": server.socket, "pid": server.pid, "start": server.start,
            "process_start": server.process_start,
        }])
    );
    assert!(live(pid));
    let decoy_panes = decoy.panes();
    let ambient = format!("{},0,0", decoy.socket.display());
    let worktree = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../worktree/scripts/worktree");
    let env = [
        ("TMUX", ambient.as_str()),
        ("AGENT_RUNTIME_HOST", "tmux"),
        ("WORKTREE_CLI", worktree.to_str().unwrap()),
    ];
    let kept = tmux(
        &server.socket,
        &["set-option", "-p", "-t", pane, "remain-on-exit", "on"],
    );
    assert!(kept.status.success(), "{}", stderr(&kept));
    assert!(
        program("kill")
            .args(["-KILL", &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    wait_until("the lane's exact pane is retained dead", SETTLE, || {
        server.pane_dead(pane)
    });
    let closed = runner.op_fleet_env(
        &json!({"op":"close-lane", "item":item, "mode":"keep-sandbox"}),
        &env,
    );
    assert!(closed.status.success(), "{}", stderr(&closed));
    let closed = reply(&closed);
    assert_eq!(closed["result"]["word"], "stopped", "{closed}");
    assert_eq!(runner.fleet()["lanes"][0]["status"], "stopped", "{closed}");
    let bin = runner.state_dir().join("usage-tool");
    let usage = runner.state_dir().join("usage-fixture");
    std::fs::create_dir(&bin).unwrap();
    std::fs::create_dir(&usage).unwrap();
    std::os::unix::fs::symlink(account_fixtures().join("usage-curl/curl"), bin.join("curl"))
        .unwrap();
    std::fs::write(
        usage.join("planted.usage.json"),
        json!({
            "five_hour": {"utilization": 5, "resets_at": "2027-01-01T00:00:00Z"},
            "seven_day": {"utilization": 5, "resets_at": "2027-01-01T00:00:00Z"},
        })
        .to_string(),
    )
    .unwrap();
    let path = tool_path(&[&bin]);
    let relaunched = runner.run_env(
        &["lane", "relaunch", "--fleet", item],
        &[
            env[0],
            env[1],
            ("PATH", path.as_str()),
            ("USAGE_FIXTURE_DIR", usage.to_str().unwrap()),
        ],
    );
    assert!(relaunched.status.success(), "{}", stderr(&relaunched));
    let after = runner.fleet()["lanes"][0].clone();
    assert_eq!(after["status"], "running", "{after}");
    let new = after["launch"]["pid"].as_u64().unwrap() as u32;
    assert_ne!(new, pid);
    assert!(live(new));
    assert_eq!(after["launch"]["server"], server.pid);
    assert!(
        server
            .panes()
            .iter()
            .any(|pane| after["launch"]["pane"] == *pane)
    );
    assert_eq!(decoy.panes(), decoy_panes);
}

/// Pause the real launcher before it can ask for a terminal. Then hold the
/// harness's first answer after its native transcript records the brief.
fn hold_mixed_opening_and_answer(
    runner: &Runner,
    tools: &Path,
    request: &Value,
    env: &[(&str, &str)],
    reached: &Path,
    generation: u64,
    brief: &str,
) -> Value {
    let home = runner.state_dir();
    let at_launch = home.join("at-launch");
    let open = home.join("release-launch");
    let answer = home.join("hold-assistant");
    std::fs::write(&answer, "").unwrap();
    let real = program("sh")
        .args(["-c", "command -v setsid"])
        .output()
        .unwrap();
    assert!(real.status.success());
    let real = String::from_utf8(real.stdout).unwrap();
    std::os::unix::fs::symlink(
        fixtures().join("setsid-sleeper/loginctl"),
        tools.join("loginctl"),
    )
    .unwrap();
    write_executable(
        &tools.join("setsid"),
        format!(
            r#"#!/bin/sh
: > '{}'
n=0
while [ ! -f '{}' ]; do
  [ "$n" -lt 1500 ] || exit 1
  n=$((n + 1))
  sleep 0.02
done
exec '{}' "$@"
"#,
            at_launch.display(),
            open.display(),
            real.trim(),
        ),
    );
    let wrapper = tools.join("claude");
    let producer = std::fs::read_to_string(stub("stub-confirm")).unwrap();
    let guard = r#"  if [ -f "$cwd/.stub-withhold-answer" ]; then
    continue
  fi"#;
    assert!(producer.contains(guard));
    write_executable(
        &wrapper,
        producer.replacen(
            guard,
            r#"  while [ -f "$cwd/hold-assistant" ]; do sleep 0.02; done"#,
            1,
        ),
    );
    let binaries = format!("claude={}", wrapper.display());
    let mut started_env = env.to_vec();
    started_env.push(("AGENT_RUNTIME_HARNESS_BINARIES", &binaries));
    let launch = runner.spawn_op_fleet(request, &started_env, tools);
    wait_until("the launcher has persisted admission", SETTLE, || {
        at_launch.is_file()
    });
    let fleet = runner.fleet();
    let admitted = fleet["intents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|intent| intent["op"] == "request-transfer" && intent["completed_at"].is_null())
        .unwrap();
    assert!(admitted["phase"].is_null(), "{admitted}");
    assert!(
        admitted["obligations"]["standing"]
            .as_array()
            .unwrap()
            .iter()
            .any(|obligation| obligation["kind"] == "mixed-transfer"),
        "{admitted}"
    );
    std::fs::write(&open, "").unwrap();
    let started = launch.wait_with_output().unwrap();
    let effect = reply(&started)["result"]["effect"].clone();
    assert_eq!(
        effect["started"],
        "transfer-started",
        "{}",
        stderr(&started)
    );
    let id = effect["intent"].as_str().unwrap();
    let until = Instant::now() + SETTLE;
    loop {
        let fleet = runner.fleet();
        let intent = fleet["intents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap();
        let phase = &intent["phase"];
        let phase = phase.get("state").unwrap_or(phase);
        if phase["session"]["file"]
            .as_str()
            .is_some_and(|file| file_turns(Path::new(file)) == [brief])
        {
            break;
        }
        assert!(
            intent["completed_at"].is_null() && Instant::now() < until,
            "the waiting runner did not record its brief: {intent}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let reconcile = runner.run_env(&["reconcile", "--fleet"], env);
    assert!(reconcile.status.success(), "{}", stderr(&reconcile));
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !reached.is_file(),
        "the predecessor was signalled before the assistant wrote"
    );
    assert_eq!(runner.fleet()["controller"]["generation"], generation);
    std::fs::remove_file(answer).unwrap();
    effect
}

/// A model switch after a first launch through the fence: the real hook's
/// `PostModelSwitch` acquires the check and recovers the controller through
/// the runtime, the real `successor --recover`, `handoff` and
/// `request-transfer`, onto the model the record says it was launched with.
/// A second switch, on the recovered controller, whose successor exits
/// before it comes up is said by the transfer's own outcome, failed, never
/// by its admission, the controller standing.
#[test]
fn a_model_switch_after_a_first_launch_recovers_the_launched_model_through_the_typed_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (bin, mut env) = watch_world(runner.state_dir());
    let work = runner.state_dir().join("work");
    let account = runner.state_dir().join("claude-account");
    std::fs::create_dir(&work).unwrap();
    github_skill_under(&work);
    std::fs::create_dir(&account).unwrap();
    let scripts = launcher_checkout(&runner, &bin, &mut env, &account, "claude");
    let launch = workflow_launch(
        &runner,
        &scripts,
        &bin,
        &env,
        &work,
        "claude",
        "fable",
        &stub("stub-confirm"),
    );
    let launched = launch.run();
    let started = launched.started();
    assert_eq!(
        started["outcome"],
        "confirmed",
        "{started}\n{}",
        stderr(launched.op())
    );
    let overseer = runner.fleet()["controller"].clone();
    let (out, check) = model_switch(&runner, &launch.env, &account, &work, &overseer);
    assert_eq!(
        check["outcome"],
        "switched",
        "{check}\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        stderr(&out)
    );
    assert_eq!(check["launched"], "fable", "{check}");
    assert_eq!(check["observed"], "claude-sonnet-5-5", "{check}");
    assert_eq!(check["recovery_started"], true, "{check}");
    assert_eq!(
        stderr(&out).lines().next().unwrap_or_default(),
        MODEL_SWITCHED,
        "the overseer's notice: {}",
        stderr(&out)
    );
    recovered(&runner, &work, 1, "fable", &overseer["account"]);
    let controller = runner.fleet()["controller"].clone();
    let mut failing: Vec<(String, String)> = launch
        .env
        .iter()
        .filter(|(name, _)| name != "AGENT_RUNTIME_HARNESS_BINARIES")
        .cloned()
        .collect();
    failing.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!("claude={}", stub("stub-fail").display()),
    ));
    let home = controller["home"]
        .as_str()
        .map_or_else(|| account.clone(), std::path::PathBuf::from);
    let (out, _) = model_switch(&runner, &failing, &home, &work, &controller);
    let context: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    assert_eq!(
        context["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .and_then(|text| text.lines().next())
            .unwrap_or_default(),
        "lane-mail-check: model-unavailable=recovery-failed",
        "the transfer's own outcome, handed to the session: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        stderr(&out)
    );
    let intent = runner.wait_intent_settled("request-transfer:overseer:2:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(
        runner.fleet()["controller"]["session_id"],
        controller["session_id"],
        "the controller stands"
    );
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    stop_live_watch(&runner, &state);
}

/// A model switch whose transfer job never claims: the real hook's recovery
/// reads the runtime's refusal naming its `persisted_intent` as the
/// outcome unknown, never as nothing done, and hands the session
/// `recovery-unconfirmed`; the intent stands `unconfirmed` for its
/// reconcile and the controller stands.
#[test]
fn a_model_switch_whose_transfer_job_never_claims_is_handed_over_unconfirmed() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (bin, mut env) = watch_world(runner.state_dir());
    let work = runner.state_dir().join("work");
    let account = runner.state_dir().join("claude-account");
    std::fs::create_dir(&work).unwrap();
    github_skill_under(&work);
    std::fs::create_dir(&account).unwrap();
    let scripts = launcher_checkout(&runner, &bin, &mut env, &account, "claude");
    let launch = workflow_launch(
        &runner,
        &scripts,
        &bin,
        &env,
        &work,
        "claude",
        "fable",
        &stub("stub-confirm"),
    );
    let launched = launch.run();
    let started = launched.started();
    assert_eq!(
        started["outcome"],
        "confirmed",
        "{started}\n{}",
        stderr(launched.op())
    );
    let overseer = runner.fleet()["controller"].clone();
    let (sleepers, log) = sleeper_world(runner.state_dir());
    let mut unclaimed: Vec<(String, String)> = launch
        .env
        .iter()
        .filter(|(name, _)| name != "PATH" && name != "AGENT_RUNTIME_JOB_CLAIM_SECS")
        .cloned()
        .collect();
    unclaimed.push((
        "PATH".to_owned(),
        tool_path(&[sleepers.as_path(), bin.as_path()]),
    ));
    unclaimed.push(("AGENT_RUNTIME_JOB_CLAIM_SECS".to_owned(), "1".to_owned()));
    unclaimed.push(("SETSID_LOG".to_owned(), log.display().to_string()));
    let (out, _) = model_switch(&runner, &unclaimed, &account, &work, &overseer);
    let intent = runner.fleet()["intents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| {
            i["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("request-transfer:overseer:1:"))
        })
        .cloned()
        .expect("the recovery's transfer intent");
    // The sleeper ends before any assertion, so a red row leaves none.
    let job = remaining(&intent["observation"], "job")["pid"].as_u64();
    if let Some(pid) = job {
        // The sleeper logs as it starts; the count below judges the log.
        let deadline = Instant::now() + SETTLE;
        while launches(&log) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        end_sleeper(pid as u32);
    }
    let context: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    assert_eq!(
        context["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .and_then(|text| text.lines().next())
            .unwrap_or_default(),
        "lane-mail-check: model-unavailable=recovery-unconfirmed",
        "the persisted refusal, handed to the session: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        stderr(&out)
    );
    assert_eq!(intent["outcome"], "unconfirmed", "{intent}");
    assert!(
        job.is_some(),
        "the launcher read the sleeper's pid: {intent}"
    );
    assert_eq!(launches(&log), 1, "{intent}");
    assert_eq!(
        runner.fleet()["controller"]["session_id"],
        overseer["session_id"],
        "the controller stands"
    );
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    stop_live_watch(&runner, &state);
}

/// The native turn end's `PostModelSwitch` for the overseer `record` names,
/// run as the installed hook runs it ([`run_hook`]'s environment, from
/// `work` under `home`, inside the record's pane on the runner's server),
/// with the hook directory [`install_hook`] made.
fn native_switch(
    runner: &Runner,
    env: &[(String, String)],
    home: &Path,
    work: &Path,
    record: &Value,
) -> std::process::Output {
    use std::io::Write;
    let session = record["session_id"].as_str().unwrap();
    let payload = json!({
        "session_id": session,
        "hook_event_name": "PostModelSwitch",
        "to_model": "claude-sonnet-5-5",
        "transcript_path": project_dir(home, work).join(format!("{session}.jsonl")),
    });
    let mut child = program(binary());
    for (name, value) in env {
        child.env(name, value);
    }
    let mut child = child
        .args(["--no-private-env", "turn-end", "--hook-dir"])
        .arg(work.join(".claude/hooks"))
        .current_dir(work)
        .env("PWD", work)
        .env("ORCH_STATE_DIR", runner.state_dir())
        .env("CLAUDE_CONFIG_DIR", home)
        .env("TMUX", format!("{},0,0", runner.server_socket.display()))
        .env("TMUX_PANE", record["pane"].as_str().unwrap())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// The switch's handoff bodies left in the state directory.
fn handoff_bodies(runner: &Runner) -> Vec<String> {
    std::fs::read_dir(runner.state_dir())
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("model-handoff."))
        .collect()
}

/// A controller's switch through the native turn end, past its successor:
/// the body it writes reaches the snapshot the successor is admitted on and
/// is removed, the transfer recovers the launched model and the switch is
/// told; on the recovered controller, a snapshot that cannot be written is
/// handed to the session, its body removed and no transfer asked.
#[test]
fn a_controllers_native_switch_past_its_successor_writes_its_body_and_tells_the_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (bin, mut env) = watch_world(runner.state_dir());
    let work = runner.state_dir().join("work");
    let account = runner.state_dir().join("claude-account");
    std::fs::create_dir(&work).unwrap();
    github_skill_under(&work);
    std::fs::create_dir(&account).unwrap();
    let scripts = launcher_checkout(&runner, &bin, &mut env, &account, "claude");
    let launch = workflow_launch(
        &runner,
        &scripts,
        &bin,
        &env,
        &work,
        "claude",
        "fable",
        &stub("stub-confirm"),
    );
    let launched = launch.run();
    let started = launched.started();
    assert_eq!(
        started["outcome"],
        "confirmed",
        "{started}\n{}",
        stderr(launched.op())
    );
    install_hook(&work);
    let overseer = runner.fleet()["controller"].clone();
    let out = native_switch(&runner, &launch.env, &account, &work, &overseer);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        stderr(&out).lines().next().unwrap_or_default(),
        MODEL_SWITCHED,
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        stderr(&out)
    );
    assert_eq!(handoff_bodies(&runner), Vec::<String>::new());
    recovered(&runner, &work, 1, "fable", &overseer["account"]);
    let controller = runner.fleet()["controller"].clone();
    let home = controller["home"]
        .as_str()
        .map_or_else(|| account.clone(), std::path::PathBuf::from);
    let snapshot = work.join("tmp/handoffs/OVERSEER-HANDOFF.md");
    std::fs::remove_file(&snapshot).unwrap();
    std::fs::create_dir(&snapshot).unwrap();
    let out = native_switch(&runner, &launch.env, &home, &work, &controller);
    let context: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    assert_eq!(
        context["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .and_then(|text| text.lines().next())
            .unwrap_or_default(),
        "lane-mail-check: model-unavailable=handoff-unwritten",
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        stderr(&out)
    );
    assert_eq!(handoff_bodies(&runner), Vec::<String>::new());
    let asked = runner.fleet()["intents"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| {
            i["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("request-transfer:overseer:2:"))
        });
    assert!(!asked, "a transfer was asked past an unwritten snapshot");
    assert_eq!(
        runner.fleet()["controller"]["session_id"],
        controller["session_id"],
        "the controller stands"
    );
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    stop_live_watch(&runner, &state);
}

/// The real `marks` verb through the real installed hook: at a launched
/// controller's turn end the hook asks the runtime's judge on the reading
/// it took off the session's transcript and acts on the reply's key. A
/// reading past the context cap is refused with the figure the judge read
/// and the succession route named. A reading below the marks passes with
/// the session's compaction window recorded.
#[test]
fn the_installed_hook_acts_on_the_real_marks_verbs_reply_at_a_controllers_turn_end() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (bin, mut env) = watch_world(runner.state_dir());
    let work = runner.state_dir().join("work");
    let account = runner.state_dir().join("claude-account");
    std::fs::create_dir(&work).unwrap();
    github_skill_under(&work);
    std::fs::create_dir(&account).unwrap();
    let scripts = launcher_checkout(&runner, &bin, &mut env, &account, "claude");
    let launch = workflow_launch(
        &runner,
        &scripts,
        &bin,
        &env,
        &work,
        "claude",
        "fable",
        &stub("stub-confirm"),
    );
    let launched = launch.run();
    let started = launched.started();
    assert_eq!(
        started["outcome"],
        "confirmed",
        "{started}\n{}",
        stderr(launched.op())
    );
    let overseer = runner.fleet()["controller"].clone();
    let session = overseer["session_id"].as_str().unwrap().to_owned();
    let transcript = project_dir(&account, &work).join(format!("{session}.jsonl"));
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    let hook = install_hook(&work);
    let mut hook_env = launch.env.clone();
    hook_env.push(("ORCH_OVERSEER_WALL_MINUTES".to_owned(), "0".to_owned()));
    // The controller's wake, armed as the turn-end check asks: a follower
    // of the live watch's log in a waiter under the claim's checkout, in a
    // process group of its own the row ends.
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    let claim =
        orch_runtime::watch::claim::read(&orch_runtime::watch::claim::Paths::of(&state).unwrap())
            .unwrap()
            .expect("the launch claimed the fleet state");
    let waiter = Path::new(&claim.cwd).join("tmp/waiter.fixture");
    std::fs::create_dir_all(&waiter).unwrap();
    struct Group(std::process::Child);
    impl Drop for Group {
        fn drop(&mut self) {
            let _ = program("kill")
                .args(["-KILL", "--", &format!("-{}", self.0.id())])
                .status();
            let _ = self.0.wait();
        }
    }
    let _wake = {
        use std::os::unix::process::CommandExt;
        Group(
            program("sh")
                .args(["-c", "sleep 600; :", "follow.sh"])
                .arg(waiter.join("watch.log"))
                .process_group(0)
                .spawn()
                .unwrap(),
        )
    };
    let stop = |tokens: u64| {
        let line = json!({"type": "assistant", "message": {"model": "claude-opus-5-5", "usage": {
            "input_tokens": 1, "cache_read_input_tokens": tokens - 8,
            "cache_creation_input_tokens": 0, "output_tokens": 7}}});
        std::fs::write(&transcript, format!("{line}\n")).unwrap();
        let payload = json!({
            "session_id": session,
            "hook_event_name": "Stop",
            "stop_hook_active": false,
            "transcript_path": transcript,
        });
        run_hook(
            &runner, &hook, &hook_env, &account, &work, &overseer, &payload,
        )
    };
    let due = stop(650_000);
    assert_eq!(
        (
            due.status.code(),
            stderr(&due).lines().next().unwrap_or_default().to_owned()
        ),
        (Some(2), "lane-mail-check: context=650000".to_owned()),
        "{}",
        stderr(&due)
    );
    assert!(
        stderr(&due).contains("orch-runtime successor --fleet"),
        "the refusal names the runtime's succession: {}",
        stderr(&due)
    );
    let below = stop(1_000);
    let said = stderr(&below);
    assert_eq!((below.status.code(), said.as_str()), (Some(0), ""));
    let reading: Value = serde_json::from_slice(
        &std::fs::read(work.join("tmp/lane-mail/overseer/context.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        (&reading["tokens"], &reading["window"]),
        (&json!(1_000), &json!(967_000)),
        "{reading}"
    );
    stop_live_watch(&runner, &state);
}

// ---------------------------------------------------------------------------
// The controller's resume, an adopted controller's own succession owner and
// the record heal.
// ---------------------------------------------------------------------------

/// The Claude session file `id` names under `home` for `cwd`, laid out as
/// the harness lays it out, holding its permission row.
fn plant_claude_session(home: &Path, cwd: &Path, id: &str) -> std::path::PathBuf {
    let dir = project_dir(home, cwd);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{id}.jsonl"));
    std::fs::write(
        &file,
        format!(
            "{{\"type\":\"permission-mode\",\"permissionMode\":\"bypassPermissions\",\"sessionId\":\"{id}\"}}\n"
        ),
    )
    .unwrap();
    file
}

/// A `start-controller` request continuing the native session `id` in
/// `harness` under `home`, from `cwd`.
fn resume_request(cwd: &Path, harness: &str, home: &Path, id: &str) -> Value {
    let mut controller = pending(cwd);
    controller["harness"] = json!(harness);
    controller["home"] = json!(home.display().to_string());
    controller["account"] = json!(home.display().to_string());
    controller["resume"] = json!(id);
    json!({"op": "start-controller", "controller": controller})
}

/// The start continues the recorded native session in each harness's own
/// resume form: the Claude stub refuses a resume of a file the home lacks,
/// so a confirmed start, the bound id and the brief typed into that id's
/// own file prove the line; Codex and Copilot draw no composer, so their
/// words are read off the launch record; an id the home never held fails
/// before anything opens.
#[test]
fn a_controller_resume_continues_the_recorded_session_in_each_harness_s_own_form() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-resume");
    runner.init_fleet();
    let home = runner.state_dir().to_path_buf();
    let id = "0f6e2c1a-7d1b-4a0e-9f3c-2b5d8e1f4a6c";
    let file = plant_claude_session(&home, &home, id);
    let brief = home.join("brief.md");
    std::fs::write(&brief, "RESUME HERE\n").unwrap();
    let mut request = resume_request(&home, "claude", &home, id);
    request["brief_file"] = json!(brief.display().to_string());
    let report = effect_report(&runner.op_fleet(&request));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["session_id"], id, "{overseer}");
    assert_eq!(overseer["generation"], 1, "{overseer}");
    assert_eq!(
        file_turns(&file),
        vec!["RESUME HERE".to_owned()],
        "the brief went into the resumed session's own file"
    );
    assert!(
        overseer.get("resume").is_none(),
        "a launch field, not a record field: {overseer}"
    );

    // An id the home never held: nothing opens, the record names nothing.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-resume");
    runner.init_fleet();
    let home = runner.state_dir().to_path_buf();
    let report =
        effect_report(&runner.op_fleet(&resume_request(&home, "claude", &home, "never-held")));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["note"], "session-missing",
        "{report}"
    );
    assert_eq!(server.panes().len(), 1, "nothing opened");

    // Codex and Copilot: the harness's own resume word on the line, no
    // fresh id fixed, read off the record the stub writes.
    for harness in ["codex", "copilot"] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-resume");
        runner.verify = Some(1);
        runner.init_fleet();
        hold_server(&server);
        let cwd = runner.state_dir().to_path_buf();
        let home = dir.path().join(format!("{harness}-home"));
        if harness == "codex" {
            let day = home.join("sessions/2026/01/01");
            std::fs::create_dir_all(&day).unwrap();
            std::fs::write(
                day.join(format!("rollout-2026-01-01T00-00-00-{id}.jsonl")),
                format!(
                    "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"{}\",\"parent_thread_id\":null,\"source\":\"cli\"}}}}\n",
                    cwd.display()
                ),
            )
            .unwrap();
            plant_codex_credential(&home);
        } else {
            let session = home.join("session-state").join(id);
            std::fs::create_dir_all(&session).unwrap();
            std::fs::write(session.join("workspace.yaml"), "cwd: /r\n").unwrap();
            copilot_gate_passed(&mut runner, &home);
        }
        gated_on_drawn(&mut runner, recorded_line(harness));
        let binaries = format!(
            "claude={},{harness}={}",
            stub("stub-resume").display(),
            fixtures().join("stub-record").join(harness).display()
        );
        let report = effect_report(&runner.op_fleet_env(
            &resume_request(&cwd, harness, &home, id),
            &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)],
        ));
        assert_eq!(report["intent"]["outcome"], "failed", "{harness}: {report}");
        assert_eq!(
            report["intent"]["observation"]["note"], "successor-not-ready",
            "{harness}: {report}"
        );
        let argv = argv_of(&launch_record(&cwd));
        let resumed = match harness {
            "codex" => argv.windows(2).any(|w| w[0] == "resume" && w[1] == id),
            _ => argv.iter().any(|a| *a == format!("--resume={id}")),
        };
        assert!(resumed, "{harness}: {argv:?}");
        assert!(
            !argv.iter().any(|a| a == "--session-id"),
            "{harness}: no fresh id beside a resume: {argv:?}"
        );
    }
}

/// An overseer's start through orch hands its session what a lane's launch
/// does. On a fleet server whose environment carries an opener's own
/// declaration and Codex compaction reading, a Copilot CLI controller
/// declares the model its pending pins, and a Codex controller declares
/// nothing and sees its own line's compaction reading. Both stubs draw no
/// composer, so each start is abandoned once the stub has written what it
/// was opened with.
#[test]
fn an_overseer_s_start_declares_its_pinned_model_to_the_review_as_a_lane_does() {
    for (harness, model, declared) in [
        ("copilot", "claude-opus-5", Some("claude-opus-5")),
        ("codex", "gpt-5.5", None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        for (name, value) in [
            ("SECOND_OPINION_CURRENT_MODEL", "the opener's model"),
            ("ORCH_COMPACTION_OVERRIDES", "the opener's reading"),
        ] {
            let out = tmux(&server.socket, &["set-environment", "-g", name, value]);
            assert!(
                out.status.success(),
                "{harness}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let mut runner = suite_runner(&server, "stub-record");
        runner.verify = Some(1);
        runner.init_fleet();
        let cwd = runner.state_dir().to_path_buf();
        let home = dir.path().join(format!("{harness}-home"));
        std::fs::create_dir_all(&home).unwrap();
        if harness == "codex" {
            plant_codex_credential(&home);
        } else {
            copilot_gate_passed(&mut runner, &home);
        }
        gated_on_drawn(&mut runner, recorded_line(harness));
        let mut controller = pending(&cwd);
        controller["harness"] = json!(harness);
        controller["home"] = json!(home.display().to_string());
        controller["account"] = json!(home.display().to_string());
        controller["model"] = json!(model);
        let binaries = format!(
            "claude={},{harness}={}",
            stub("stub-record").display(),
            fixtures().join("stub-record").join(harness).display()
        );
        let report = effect_report(&runner.op_fleet_env(
            &json!({"op": "start-controller", "controller": controller}),
            &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)],
        ));
        assert_eq!(
            report["intent"]["observation"]["note"], "successor-not-ready",
            "{harness}: {report}"
        );
        let opened = &launch_record(&cwd)["opened"];
        assert_eq!(
            opened["SECOND_OPINION_CURRENT_MODEL"],
            declared.map_or(Value::Null, |m| json!(m)),
            "{harness}: the model the controller declares: {opened}"
        );
        if harness == "codex" {
            let reading = opened["ORCH_COMPACTION_OVERRIDES"].as_str().unwrap_or("");
            let reading: Value = serde_json::from_str(reading)
                .unwrap_or_else(|e| panic!("the line's own reading {reading:?}: {e}"));
            assert_eq!(reading["harness"], "codex", "{opened}");
        }
    }
}

/// An accountless start resuming the session its pending names under a home
/// resumes it there, the home named as the pending names it (the resume
/// stub refuses a file its config dir lacks, so a confirmed start is the
/// proof); a fresh accountless Claude or Codex start runs on, and records,
/// the home the fleet server hands its panes, a Claude config dir named as
/// found even where it spells `$HOME/.claude`, and the implicit default,
/// the variable cleared, only where the server names none.
#[test]
fn a_controller_with_no_account_runs_under_the_one_home_its_session_is_proved_and_recorded_under() {
    // The case, the harness, the home the pending names its session under
    // (`dir` a home of its own, `default` `$HOME/.claude`, `none` no resume),
    // what the server names (`current`, `home-claude` `$HOME/.claude`
    // spelled out, `nothing`), and the stub.
    let cases = [
        (
            "claude: resumes under its recorded config dir",
            "claude",
            "dir",
            "current",
            "stub-resume",
        ),
        (
            "claude: resumes under the default the pending names",
            "claude",
            "default",
            "current",
            "stub-record",
        ),
        (
            "claude: a fresh start under the server's config dir",
            "claude",
            "none",
            "current",
            "stub-record",
        ),
        (
            "claude: a fresh start, the server naming $HOME/.claude",
            "claude",
            "none",
            "home-claude",
            "stub-record",
        ),
        (
            "claude: a fresh start, the server naming nothing",
            "claude",
            "none",
            "nothing",
            "stub-record",
        ),
        (
            "codex: a fresh start",
            "codex",
            "none",
            "current",
            "stub-record",
        ),
    ];
    let id = "0f6e2c1a-7d1b-4a0e-9f3c-2b5d8e1f4a6c";
    for (case, harness, recorded, served, stub_name) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, stub_name);
        if stub_name == "stub-record" {
            runner.verify = Some(1);
            gated_on_drawn(&mut runner, recorded_line(harness));
        }
        runner.init_fleet();
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        runner
            .env
            .push(("HOME".to_owned(), home.display().to_string()));
        let cwd = runner.state_dir().to_path_buf();
        let (variable, store) = match harness {
            "codex" => ("CODEX_HOME", "sessions"),
            _ => ("CLAUDE_CONFIG_DIR", "projects"),
        };
        let served = match served {
            "nothing" => None,
            "home-claude" => Some(home.join(".claude")),
            other => Some(dir.path().join(other)),
        };
        if let Some(served) = &served {
            std::fs::create_dir_all(served).unwrap();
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
        let recorded = match recorded {
            "dir" => Some(dir.path().join("dir")),
            "default" => Some(home.join(".claude")),
            _ => None,
        };
        // The home the harness should run on, and whether it is named.
        let (expected, named) = match (&recorded, &served) {
            (Some(recorded), _) => (recorded.clone(), true),
            (None, Some(served)) => (served.clone(), true),
            (None, None) => (home.join(".claude"), false),
        };
        let mut controller = pending(&cwd);
        controller["harness"] = json!(harness);
        controller.as_object_mut().unwrap().remove("account");
        controller.as_object_mut().unwrap().remove("home");
        if harness == "codex" {
            controller["model"] = json!("gpt-6.1");
        }
        if let Some(recorded) = &recorded {
            plant_claude_session(recorded, &cwd, id);
            controller["home"] = json!(recorded.display().to_string());
            controller["resume"] = json!(id);
        }
        let mut request = json!({"op": "start-controller", "controller": controller});
        let brief = cwd.join("brief.md");
        std::fs::write(&brief, "RESUME HERE\n").unwrap();
        request["brief_file"] = json!(brief.display().to_string());
        let binaries = format!(
            "{harness}={}",
            fixtures().join(stub_name).join(harness).display()
        );
        let report = effect_report(
            &runner.op_fleet_env(&request, &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)]),
        );
        // A home is its session store: a private Codex launch home links the
        // account's.
        let store_of = |path: &Path| {
            std::fs::canonicalize(path.join(store))
                .or_else(|_| std::fs::canonicalize(path))
                .ok()
        };
        if stub_name == "stub-resume" {
            assert_eq!(report["intent"]["outcome"], "confirmed", "{case}: {report}");
            assert_eq!(runner.fleet()["controller"]["session_id"], id, "{case}");
        } else {
            // The harness wrote its record: the session was proved and the
            // window opened.
            let launched = launch_record(&cwd);
            let child = launched["env"][variable].as_str().unwrap_or("");
            if harness == "claude" {
                let spelled = if named {
                    expected.display().to_string()
                } else {
                    String::new()
                };
                assert_eq!(
                    child, spelled,
                    "{case}: the config dir named as it was found, or none: {launched}"
                );
            } else {
                assert_eq!(
                    store_of(Path::new(child)),
                    store_of(&expected),
                    "{case}: the harness runs on the home its session is proved under: {launched}"
                );
            }
        }
        let phase = &report["intent"]["phase"];
        assert_eq!(
            phase["home"]
                .as_str()
                .and_then(|recorded| store_of(Path::new(recorded))),
            store_of(&expected),
            "{case}: the start records the home the harness runs on: {report}"
        );
        assert_eq!(
            phase["home_implicit"].as_bool().unwrap_or(false),
            !named,
            "{case}: the start records whether it named its home: {report}"
        );
    }
}

/// A Pi successor's fallback root is the lane launch's one rule, so a root
/// that does not stand refuses `home-missing` as a lane launch on the same
/// host does, never at the harness gate as a settings choice under it.
#[test]
fn an_accountless_pi_successor_with_no_root_kept_refuses_home_missing_before_any_window() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-record");
    runner.verify = Some(1);
    runner.init_fleet();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    runner
        .env
        .push(("HOME".to_owned(), home.display().to_string()));
    let cwd = runner.state_dir().to_path_buf();
    let mut controller = pending(&cwd);
    controller["harness"] = json!("pi");
    controller["model"] = json!("openrouter/anthropic/claude-fable-5-1");
    controller.as_object_mut().unwrap().remove("account");
    controller.as_object_mut().unwrap().remove("home");
    let mut request = json!({"op": "start-controller", "controller": controller});
    let brief = cwd.join("brief.md");
    std::fs::write(&brief, "RESUME HERE\n").unwrap();
    request["brief_file"] = json!(brief.display().to_string());
    let binaries = format!("pi={}", fixtures().join("stub-record/pi").display());
    let panes = server.panes().len();
    let report = effect_report(
        &runner.op_fleet_env(&request, &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)]),
    );
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["note"], "home-missing",
        "the successor's fallback root is checked as the lane launch's is: {report}"
    );
    assert_eq!(server.panes().len(), panes, "no window opened: {report}");
    assert!(
        !home.join(".pi/agent").exists(),
        "the root was never made: {report}"
    );
}

/// Pi continues a session by its file: a start whose pending names that
/// file launches `--session <file>` with no fresh id; one whose session has
/// no file under the home fails `session-missing`, one naming no file
/// `resume-file-missing`, and one naming another file `session-missing`,
/// each before anything opens.
#[test]
fn a_pi_controller_resume_continues_by_the_session_file_its_pending_names() {
    let id = "abc";
    for case in ["no-file", "unnamed", "other", "named"] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-record");
        runner.verify = Some(1);
        gated_on_drawn(&mut runner, recorded_line("pi"));
        runner.init_fleet();
        if case == "named" {
            hold_server(&server);
        }
        let cwd = runner.state_dir().to_path_buf();
        let home = dir.path().join("pi-home");
        // The pending names the root as its `pi-claude/` seat too, which
        // must hold the Claude sign-in it bills.
        plant_credential(&home);
        pi_root_marked(&home);
        let sessions = home
            .join("sessions")
            .join(agent_runtime::session::pi_slug(&cwd));
        let file = sessions.join(format!("2026-11-12T00-00-00-000Z_{id}.jsonl"));
        if case != "no-file" {
            std::fs::create_dir_all(&sessions).unwrap();
            std::fs::write(&file, "{}\n").unwrap();
        }
        let mut request = resume_request(&cwd, "pi", &home, id);
        request["controller"]["model"] = json!("pi-claude/claude-fable-5-1");
        match case {
            "named" | "no-file" => {
                request["controller"]["resume_file"] = json!(file.display().to_string());
            }
            "other" => {
                request["controller"]["resume_file"] =
                    json!(home.join("other.jsonl").display().to_string());
            }
            _ => {}
        }
        let brief = cwd.join("brief.md");
        std::fs::write(&brief, "RESUME HERE\n").unwrap();
        request["brief_file"] = json!(brief.display().to_string());
        let binaries = format!("pi={}", fixtures().join("stub-record/pi").display());
        let report = effect_report(
            &runner.op_fleet_env(&request, &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)]),
        );
        assert_eq!(report["intent"]["outcome"], "failed", "{case}: {report}");
        let owed = match case {
            "no-file" | "other" => "session-missing",
            "unnamed" => "resume-file-missing",
            _ => "successor-not-ready",
        };
        assert_eq!(
            report["intent"]["observation"]["note"], owed,
            "{case}: {report}"
        );
        if case != "named" {
            assert_eq!(server.panes().len(), 1, "{case}: nothing opened");
            continue;
        }
        let argv = argv_of(&launch_record(&cwd));
        assert!(
            argv.windows(2)
                .any(|w| w[0] == "--session" && w[1] == file.display().to_string()),
            "{argv:?}"
        );
        assert!(
            !argv.iter().any(|a| a == "--session-id"),
            "no fresh id beside a resume: {argv:?}"
        );
    }
}

/// After a restart the record names a controller whose server is gone and
/// whose session recorded its end; a
/// start of its own launch resuming its recorded session (the shape
/// `agent-runtime controller successor --resume` answers) opens in the
/// standing session the setting names and continues that session, and
/// where that session does not stand fails `tmux-session-missing` with
/// nothing opened and the record as it stood.
#[test]
fn a_resume_after_a_restart_opens_in_the_standing_session_or_none() {
    let id = "5b2d9c3e-1f4a-4e6b-8c7d-0a9b8c7d6e5f";
    for session in ["fleet", "nosuch"] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = suite_runner(&server, "stub-resume");
        runner.init_fleet();
        let home = runner.state_dir().to_path_buf();
        let file = plant_claude_session(&home, &home, id);
        let mut fleet = runner.fleet();
        let mut gone = pending(&home);
        gone["server"] = json!("1");
        gone["server_start"] = json!(1);
        gone["pane"] = json!("%99");
        gone["generation"] = json!(4);
        gone["session_id"] = json!(id);
        // The session recorded its end before the server went: a replaced
        // server alone proves nothing (`predecessor-unproven`).
        gone["exit"] = json!({"run": {"generation": 4}});
        fleet["controller"] = gone;
        runner.write_fleet(&fleet);
        let before = runner.fleet()["controller"].clone();
        let mut request = resume_request(&home, "claude", &home, id);
        let brief = home.join("brief.md");
        std::fs::write(&brief, "RESUME HERE\n").unwrap();
        request["brief_file"] = json!(brief.display().to_string());
        let report = effect_report(
            &runner.op_fleet_env(&request, &[("AGENT_RUNTIME_TMUX_SESSION", session)]),
        );
        if session == "nosuch" {
            assert_eq!(report["intent"]["outcome"], "failed", "{report}");
            assert_eq!(
                report["intent"]["observation"]["note"], "tmux-session-missing",
                "{report}"
            );
            assert_eq!(server.panes().len(), 1, "nothing opened");
            assert_eq!(
                runner.fleet()["controller"],
                before,
                "the record as it stood"
            );
            continue;
        }
        assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
        let overseer = runner.fleet()["controller"].clone();
        assert_eq!(overseer["session_id"], id, "{overseer}");
        assert_ne!(overseer["pane"], "%99", "{overseer}");
        assert_eq!(
            file_turns(&file),
            vec!["RESUME HERE".to_owned()],
            "the brief went into the resumed session's own file"
        );
    }
}

/// After a restart the record names a controller whose session recorded
/// its end and whose server is gone from the recorded socket, and the
/// caller stands on another server: `resume-controller` alone resumes the
/// record's own session on the recorded socket, with the watch flags the
/// last runner recorded, and answers one keyed line. A record naming no
/// native session id, or a fleet whose runner recorded no flags, refuses
/// naming what is missing, with the record as it stood; a start that fails
/// names its refusal's key and cause.
#[test]
fn resume_controller_resumes_the_recorded_session_on_its_own_server_and_watch() {
    use std::os::unix::fs::PermissionsExt;
    let id = "7c1e5a2b-3d4f-4a6b-9c8d-1e2f3a4b5c6d";
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-resume");
    runner.init_fleet();
    let (bin, env) = watch_world(runner.state_dir());
    runner.tools = Some(bin);
    let home = runner.state_dir().to_path_buf();
    let file = plant_claude_session(&home, &home, id);
    let state = home.join(agent_runtime::record::FLEET_FILE_NAME);
    let mut gone = pending(&home);
    gone["server"] = json!("1");
    gone["server_start"] = json!(1);
    gone["server_socket"] = json!(server.socket.display().to_string());
    gone["pane"] = json!("%99");
    gone["generation"] = json!(4);
    gone["exit"] = json!({"run": {"generation": 4}});
    let mut fleet = runner.fleet();
    fleet["controller"] = gone.clone();
    runner.write_fleet(&fleet);
    let decoy = format!("{},0,0", dir.path().join("decoy.sock").display());
    let mut env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    env.push(("TMUX", &decoy));
    let resume = |runner: &Runner| runner.run_env(&["resume-controller", "--fleet"], &env);
    plant_followed_base(&home);

    let before = runner.fleet()["controller"].clone();
    let out = resume(&runner);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(refusal_key(&out), "session-unrecorded");
    assert_eq!(
        reply(&out)["refusal"]["fields"],
        json!([["field", "session_id"], ["pane", "%99"]])
    );
    assert_eq!(
        runner.fleet()["controller"],
        before,
        "the record as it stood"
    );

    gone["session_id"] = json!(id);
    fleet["controller"] = gone;
    runner.write_fleet(&fleet);
    let before = runner.fleet()["controller"].clone();
    let out = resume(&runner);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(refusal_key(&out), "watch-flags-unrecorded");
    assert_eq!(
        runner.fleet()["controller"],
        before,
        "the record as it stood"
    );
    assert_eq!(server.panes().len(), 1, "nothing opened");

    let paths = orch_runtime::watch::claim::Paths::of(&state).unwrap();
    std::fs::write(
        &paths.flags,
        serde_json::to_vec(&orch_runtime::watch::claim::StartFlags {
            interval: 240,
            max_loops: 25,
            since: Some("2026-01-01T00:00:00Z".to_owned()),
            repos: vec!["acme/one".to_owned(), "acme/two".to_owned()],
        })
        .unwrap(),
    )
    .unwrap();

    // A start that fails before any window answers the refusal's key and
    // its own cause: here a recorded socket whose directory its server may
    // not bind in. The fake manager keeps no unit's stderr, so the server
    // runs as a `setsid` group behind a bus the manager cannot reach.
    let unreachable = home.join("bin").join("unreachable");
    std::fs::write(&unreachable, "").unwrap();
    let shut = dir.path().join("shut");
    std::fs::create_dir(&shut).unwrap();
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o500)).unwrap();
    let mut unbound = fleet.clone();
    unbound["controller"]["server_socket"] = json!(shut.join("tmux.sock").display().to_string());
    runner.write_fleet(&unbound);
    let out = resume(&runner);
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::remove_file(&unreachable).unwrap();
    let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    assert_eq!(out.status.code(), Some(3), "{line} {}", stderr(&out));
    let said = std::fs::read_to_string(home.join("tmux-server.err")).unwrap();
    let said = said
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or_else(|| panic!("the server said nothing: {line}"));
    assert!(line.starts_with("controller-resume-failed "), "{line}");
    assert!(line.contains(" note=tmux-server-unstarted "), "{line}");
    assert!(line.ends_with(&format!(" cause={said}")), "{line}");
    runner.write_fleet(&fleet);

    let killed = tmux(&server.socket, &["kill-server"]);
    assert!(killed.status.success(), "{}", stderr(&killed));
    wait_until("the fleet server ended", secs(10), || !live(server.pid));
    let out = resume(&runner);
    let lines: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(out.status.code(), Some(0), "{lines:?} {}", stderr(&out));
    let fleet = runner.fleet();
    // The resumed watch is stopped before any assertion, so a failing row
    // leaves no watch running.
    stop_live_watch(&runner, &state);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("controller-resumed "), "{lines:?}");
    let overseer = fleet["controller"].clone();
    assert_eq!(overseer["session_id"], id, "{overseer}");
    assert_ne!(overseer["pane"], "%99", "{overseer}");
    assert_eq!(
        overseer["server_socket"],
        server.socket.display().to_string(),
        "{overseer}"
    );
    assert_eq!(
        file_turns(&file).len(),
        1,
        "the brief went into the session's own file"
    );
    let watch: Vec<&str> = fleet["intents"]
        .as_array()
        .and_then(|intents| intents.iter().find(|i| i["op"] == "start-controller"))
        .and_then(|intent| intent["watch"].as_array())
        .map(|words| words.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    for pair in [
        ["--interval", "240"],
        ["--max-loops", "25"],
        ["--since", "2026-01-01T00:00:00Z"],
        ["--repo", "acme/one"],
        ["--repo", "acme/two"],
    ] {
        assert!(watch.windows(2).any(|w| w == pair), "{pair:?}: {watch:?}");
    }
}

/// The checkout a resume starts from, by what stands before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Checkout {
    /// One commit behind its origin, with no change: the sync follows.
    Behind,
    /// Behind, with a tracked change: the sync refuses `dirty`.
    Dirty,
    /// Behind, under a controller whose identity reads live: nothing syncs.
    Live,
    /// Behind, under a record with no identity and no exit whose server
    /// the socket no longer answers as: the start cannot prove it gone.
    Unproven,
    /// Behind again after a first resume whose watch never launched: the
    /// retry reconciles that start, its runner still standing.
    Reconciled,
    /// Behind, under an open stop: the start's transition refuses.
    IntentOpen,
}

/// A resume brings its checkout to the landed base through the real
/// `sync-base` once its start judges the predecessor gone, before the start
/// runs, read by the harness itself as it starts: a clean checkout one
/// commit behind its origin starts at the origin's head; one with a tracked
/// change still starts, left where it stood, its line led by the sync's
/// refusal key at the exit apart from a refusal's, a failed start's and an
/// unconfirmed one's. A checkout the start does not reach the follow for
/// never moves: under a controller that still runs, refused
/// `overseer-live`; under one it cannot prove gone, refused
/// `predecessor-unproven`; on a retry that reconciles a standing start
/// whose runner still runs; and under an open stop, refused `intent-open`.
#[test]
fn resume_controller_follows_the_base_once_its_start_judges_the_predecessor_gone() {
    let id = "4d2f6b3c-5e7a-4b8c-9d1e-2f3a4b5c6d7e";
    for checkout in [
        Checkout::Behind,
        Checkout::Dirty,
        Checkout::Live,
        Checkout::Unproven,
        Checkout::Reconciled,
        Checkout::IntentOpen,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-resume");
        runner.init_fleet();
        let (bin, env) = watch_world(runner.state_dir());
        runner.tools = Some(bin);
        let project = runner.state_dir().to_path_buf();
        plant_claude_session(&project, &project, id);
        let state = project.join(agent_runtime::record::FLEET_FILE_NAME);
        let controller = Owned::sleep();
        let mut gone = pending(&project);
        gone["server"] = json!("1");
        gone["server_start"] = json!(1);
        gone["server_socket"] = json!(server.socket.display().to_string());
        gone["pane"] = json!("%99");
        gone["generation"] = json!(4);
        gone["session_id"] = json!(id);
        gone["exit"] = json!({"run": {"generation": 4}});
        match checkout {
            Checkout::Live => {
                gone["harness_pid"] = json!(controller.pid().to_string());
                gone["harness_start"] = json!(controller.start());
            }
            // Server `1` never answers on the live socket: replaced.
            Checkout::Unproven => {
                gone.as_object_mut().unwrap().remove("exit");
            }
            Checkout::Behind | Checkout::Dirty | Checkout::Reconciled | Checkout::IntentOpen => {}
        }
        let mut fleet = runner.fleet();
        fleet["controller"] = gone;
        if checkout == Checkout::IntentOpen {
            fleet["intents"] = json!([{
                "id": "stop-controller:overseer:4:1-1", "op": "stop-controller",
                "target": "overseer:4", "created_at": "2026-01-29T15:20:00Z",
                "outcome": "not-started",
            }]);
        }
        runner.write_fleet(&fleet);
        let paths = orch_runtime::watch::claim::Paths::of(&state).unwrap();
        std::fs::write(
            &paths.flags,
            serde_json::to_vec(&orch_runtime::watch::claim::StartFlags {
                interval: 240,
                max_loops: 25,
                since: None,
                repos: vec!["owner/watch-fixture".to_owned()],
            })
            .unwrap(),
        )
        .unwrap();

        // The checkout installs the orch package's `sync-base` and the
        // resolver it runs beside it, never the package's `setup`, which a
        // launch from the checkout would run to build its runtime; git
        // excludes the links, so only `tracked.txt` is tracked.
        let scripts = project.join(".agents/skills/orch/scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        for name in ["sync-base", "resolve-base-branch"] {
            std::os::unix::fs::symlink(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../scripts")
                    .join(name),
                scripts.join(name),
            )
            .unwrap();
        }
        std::fs::write(
            project.join(".git/info/exclude"),
            "/.agents/skills/github\n/.agents/skills/orch\n",
        )
        .unwrap();
        let origin = tempfile::tempdir().unwrap();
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
        git(&project, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        for repository in [origin.path(), project.as_path()] {
            git(repository, &["config", "gc.auto", "0"]);
            git(repository, &["config", "maintenance.auto", "false"]);
        }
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
        if checkout == Checkout::Dirty {
            std::fs::write(project.join("tracked.txt"), "local\n").unwrap();
        }

        // The harness records the commit its checkout holds as it starts,
        // so the row reads the order of the sync and the start, not only
        // where the checkout ends.
        let wrap = dir.path().join("wrap");
        std::fs::create_dir_all(&wrap).unwrap();
        let harness = wrap.join("claude");
        write_executable(
            &harness,
            format!(
                "#!/bin/bash\nunset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE\n\
                 git rev-parse HEAD > .git/started-head\nexec \"{}\" \"$@\"\n",
                runner.stub.display()
            ),
        );
        let binaries = format!("claude={}", harness.display());
        let mut env: Vec<(&str, &str)> =
            env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        env.push(("AGENT_RUNTIME_HARNESS_BINARIES", &binaries));
        if checkout == Checkout::Behind {
            let saved = std::fs::read(&paths.flags).unwrap();
            let mut legacy: Value = serde_json::from_slice(&saved).unwrap();
            legacy["repos"] = json!([]);
            let legacy = legacy.to_string();
            std::fs::write(&paths.flags, &legacy).unwrap();
            let fleet = std::fs::read(&state).unwrap();
            let panes = server.panes();
            let out = runner.run_env(&["resume-controller", "--fleet"], &env);
            assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
            assert_eq!(refusal_key(&out), "watch-repo-unresolved");
            assert_eq!(std::fs::read(&state).unwrap(), fleet);
            assert_eq!(std::fs::read_to_string(&paths.flags).unwrap(), legacy);
            assert_eq!(server.panes(), panes);
            assert_eq!(git(&project, &["rev-parse", "HEAD"]), behind);
            assert!(!project.join(".git/started-head").exists());
            assert!(!paths.pid.exists() && !paths.log.exists());
            std::fs::write(&paths.flags, saved).unwrap();
        }
        // The first resume follows and opens its runner, then holds
        // `watch-launch-failed`: the fake manager's bus is unreachable, and
        // the watch stderr its `setsid` fallback opens is a directory. The
        // runner is kept for the reconcile, and the checkout is put back
        // behind before the retry.
        let runner_pane = (checkout == Checkout::Reconciled).then(|| {
            std::fs::write(project.join("bin/unreachable"), "").unwrap();
            std::fs::create_dir(project.join("oversee-watch.err")).unwrap();
            let out = runner.run_env(&["resume-controller", "--fleet"], &env);
            let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            assert_eq!(
                out.status.code(),
                Some(75),
                "first resume: {line} {}",
                stderr(&out)
            );
            assert!(
                line.starts_with("controller-resume-unconfirmed "),
                "first resume: {line}"
            );
            let intent = runner.fleet()["intents"][0].clone();
            assert_eq!(
                intent["observation"]["note"], "watch-launch-failed",
                "{intent}"
            );
            assert_eq!(git(&project, &["rev-parse", "HEAD"]), landed, "{line}");
            git(&project, &["reset", "-q", "--hard", &behind]);
            std::fs::remove_file(project.join(".git/started-head")).unwrap();
            let fleet = runner.fleet();
            fleet["controller"]["pending"]["runner"]["pane"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| panic!("the runner stands: {fleet}"))
        });
        let out = runner.run_env(&["resume-controller", "--fleet"], &env);
        let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let started = out.status.code() == Some(0) || out.status.code() == Some(4);
        if started {
            stop_live_watch(&runner, &state);
        }
        let head = git(&project, &["rev-parse", "HEAD"]);
        let started_head = std::fs::read_to_string(project.join(".git/started-head"))
            .ok()
            .map(|head| head.trim().to_owned());
        let lead = line.split_whitespace().next().unwrap_or("");
        let context = format!("{checkout:?}: {line} {}", stderr(&out));
        match checkout {
            Checkout::Behind => {
                assert_eq!(
                    (out.status.code(), lead),
                    (Some(0), "controller-resumed"),
                    "{context}"
                );
                assert_eq!(
                    started_head.as_deref(),
                    Some(landed.as_str()),
                    "the start ran on the landed base: {context}"
                );
                assert_eq!(head, landed, "{context}");
            }
            Checkout::Dirty => {
                assert_eq!(
                    (out.status.code(), lead),
                    (Some(4), "sync-base-dirty"),
                    "{context}"
                );
                assert_eq!(
                    started_head.as_deref(),
                    Some(behind.as_str()),
                    "the start ran where the checkout stood: {context}"
                );
                assert_eq!(head, behind, "{context}");
            }
            Checkout::Live => {
                assert_eq!(
                    (out.status.code(), lead),
                    (Some(3), "controller-resume-failed"),
                    "{context}"
                );
                assert!(line.contains(" base=sync-base-not-run "), "{context}");
                assert!(line.contains(" note=overseer-live "), "{context}");
                assert_eq!(started_head, None, "nothing started: {context}");
                assert_eq!(
                    head, behind,
                    "a running controller's checkout never moves: {context}"
                );
                assert!(live(controller.pid()), "{context}");
            }
            Checkout::Unproven => {
                assert_eq!(
                    (out.status.code(), lead),
                    (Some(3), "controller-resume-failed"),
                    "{context}"
                );
                assert!(line.contains(" base=sync-base-not-run "), "{context}");
                assert!(line.contains(" note=predecessor-unproven "), "{context}");
                assert_eq!(started_head, None, "nothing started: {context}");
                assert_eq!(
                    head, behind,
                    "an unproven controller's checkout never moves: {context}"
                );
            }
            Checkout::Reconciled => {
                assert!(
                    line.split_whitespace()
                        .any(|word| word == "sync-base-not-run" || word == "base=sync-base-not-run"),
                    "{context}"
                );
                assert_eq!(started_head, None, "nothing started again: {context}");
                assert_eq!(
                    head, behind,
                    "a standing runner's checkout never moves: {context}"
                );
                let pane = runner_pane.expect("the first resume left a runner");
                assert!(
                    server.panes().contains(&pane),
                    "the runner still stands: {pane} {:?} {context}",
                    server.panes()
                );
            }
            Checkout::IntentOpen => {
                assert_eq!(out.status.code(), Some(1), "{context}");
                assert_eq!(refusal_key(&out), "intent-open", "{context}");
                assert_eq!(started_head, None, "nothing started: {context}");
                assert_eq!(head, behind, "a refused start moves nothing: {context}");
            }
        }
    }
}

/// A `sync-base` under the checkout's orch scripts that moves nothing and
/// answers the branch it followed: the base follow every resume runs
/// before its start, for a row that judges the start alone.
fn plant_followed_base(checkout: &Path) {
    let scripts = checkout.join(".agents/skills/orch/scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    write_executable(&scripts.join("sync-base"), "#!/bin/sh\nprintf 'main\\n'\n");
}

#[test]
fn a_controller_start_records_the_session_for_resume_without_a_lane() {
    resume_started_controller(ResumeHome::Account);
}

/// An accountless Claude controller resumes in the config dir its record
/// keeps, in the mode it ran in, once nothing in the environment names it:
/// started on a named home, a named `$HOME/.claude` or the implicit default,
/// or adopted naming its home, whether that home is a named one or the
/// implicit process's default path. The implicit default resumes under the
/// `HOME` it ran with, its config dir variable unset, where the resume's
/// caller and the fleet server hold another `HOME` and another config dir.
#[test]
fn an_accountless_controller_resumes_in_its_recorded_home_and_mode() {
    for mode in [
        ResumeHome::Named,
        ResumeHome::NamedDefault,
        ResumeHome::Implicit,
        ResumeHome::Adopted,
        ResumeHome::AdoptedDefault,
    ] {
        resume_started_controller(mode);
    }
}

/// A controller registered from a pane on its implicit default, which the
/// registration bills as the account at that path, resumes on that default
/// under the `HOME` it ran with, its config dir variable unset, and keeps
/// its account.
#[test]
fn a_registered_implicit_controller_resumes_on_its_default_and_keeps_its_account() {
    resume_started_controller(ResumeHome::Registered);
}

/// A same-pane adoption keeps the recorded mode for the process the record
/// names and reads a replacement's own: the replaced process's mode never
/// carries over to the process now in the pane.
#[test]
fn a_same_pane_adoption_keeps_the_mode_of_the_process_it_names() {
    resume_started_controller(ResumeHome::Readopted);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResumeHome {
    /// Started on an account.
    Account,
    /// Started with the fleet server naming a home of its own.
    Named,
    /// Started with the fleet server naming `$HOME/.claude`.
    NamedDefault,
    /// Started on the implicit default.
    Implicit,
    /// Opened by hand on a named home and adopted naming it.
    Adopted,
    /// Opened by hand on the implicit default and adopted naming its path.
    AdoptedDefault,
    /// Started on the implicit default, adopted again from its pane, then
    /// replaced in that pane by a process naming the same path.
    Readopted,
    /// Opened by hand on the implicit default and registered from its pane.
    Registered,
}

fn resume_started_controller(mode: ResumeHome) {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-resume");
    runner.init_fleet();
    let (bin, watch_env) = watch_world(runner.state_dir());
    runner.tools = Some(bin);
    let login_home = dir.path().join("home");
    std::fs::create_dir(&login_home).unwrap();
    let set_home = |runner: &mut Runner, home: &Path| {
        for (key, subdir) in [
            ("HOME", ""),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_CACHE_HOME", "cache"),
        ] {
            let value = home.join(subdir);
            runner.env.retain(|(name, _)| name != key);
            runner
                .env
                .push((key.to_owned(), value.display().to_string()));
            let set = tmux(
                &server.socket,
                &["set-environment", "-g", key, value.to_str().unwrap()],
            );
            assert!(set.status.success(), "{}", stderr(&set));
        }
    };
    set_home(&mut runner, &login_home);
    let cwd = runner.state_dir().to_path_buf();
    let cwd = cwd.as_path();
    let state = cwd.join(agent_runtime::record::FLEET_FILE_NAME);
    let brief = cwd.join("brief.md");
    std::fs::write(&brief, "START HERE\n").unwrap();
    let mut controller = pending(cwd);
    let home = match mode {
        ResumeHome::Account => cwd.to_path_buf(),
        ResumeHome::Named | ResumeHome::Adopted => cwd.join("native-home"),
        ResumeHome::NamedDefault
        | ResumeHome::Implicit
        | ResumeHome::AdoptedDefault
        | ResumeHome::Readopted
        | ResumeHome::Registered => login_home.join(".claude"),
    };
    // The mode the record keeps beside its home, `home_implicit`: a host
    // with no `/proc` reads no process environment, so an adoption naming a
    // path records none.
    let mut recorded = match mode {
        ResumeHome::Account
        | ResumeHome::Named
        | ResumeHome::NamedDefault
        | ResumeHome::Adopted => Some(false),
        ResumeHome::AdoptedDefault => cfg!(target_os = "linux").then_some(true),
        ResumeHome::Implicit | ResumeHome::Readopted | ResumeHome::Registered => Some(true),
    };
    if mode == ResumeHome::Account {
        assert!(runner.fleet().get("tmux").is_none());
    } else {
        // Isolate the native home from session persistence.
        let mut fleet = runner.fleet();
        fleet["tmux"] = json!({"session": "fleet"});
        runner.write_fleet(&fleet);
        controller.as_object_mut().unwrap().remove("account");
        controller.as_object_mut().unwrap().remove("home");
        std::fs::create_dir(&home).unwrap();
    }
    let set_config_dir = |value: Option<&Path>| {
        let out = match value {
            Some(value) => tmux(
                &server.socket,
                &[
                    "set-environment",
                    "-g",
                    "CLAUDE_CONFIG_DIR",
                    value.to_str().unwrap(),
                ],
            ),
            None => tmux(
                &server.socket,
                &["set-environment", "-gu", "CLAUDE_CONFIG_DIR"],
            ),
        };
        assert!(out.status.success(), "{}", stderr(&out));
    };
    if matches!(mode, ResumeHome::Named | ResumeHome::NamedDefault) {
        set_config_dir(Some(&home));
    }

    let run = |runner: &Runner, args: &[&str]| {
        let mut command = isolated();
        command
            .args(["--state-dir", cwd.to_str().unwrap()])
            .args(args)
            .current_dir(cwd);
        runner.apply_env(&mut command);
        command.envs(watch_env.iter().map(|(key, value)| (key, value)));
        command.env_remove("AGENT_RUNTIME_TMUX_SESSION");
        command.env_remove("CLAUDE_CONFIG_DIR");
        command.output().unwrap()
    };
    if matches!(
        mode,
        ResumeHome::Adopted | ResumeHome::AdoptedDefault | ResumeHome::Registered
    ) {
        let id = "a8bf284a-7556-42a7-98de-20c7660878b8";
        plant_claude_session(&home, cwd, id);
        let config_dir = if mode == ResumeHome::Adopted {
            format!("CLAUDE_CONFIG_DIR={} ", home.display())
        } else {
            String::new()
        };
        let pane = server.open_window(
            "manual-controller",
            cwd,
            &format!(
                "exec env {config_dir}{} --resume {id}",
                stub("stub-resume").display()
            ),
        );
        server.await_composer(&pane);
        // The mode its harness stated, which an adoption naming none reads.
        plant_stated(
            &rows_file(&runner, &server, &pane),
            server.pane_pid(&pane),
            id,
            "resume",
            cwd,
            "default",
        );
        if mode == ResumeHome::Registered {
            // The account the registration derives is the default path, whose
            // sign-in the resume judges.
            plant_credential(&home);
            let watch_tools = runner.tools.clone();
            register_tools(&mut runner, CLAUDE_HOOK, 0);
            let out = register(&runner, &pane, &[], &[]);
            assert_eq!(reply(&out)["ok"], true, "{}", stderr(&out));
            runner.tools = watch_tools;
            // The id the session's next hook run binds.
            let mut fleet = runner.fleet();
            fleet["controller"]["session_id"] = json!(id);
            runner.write_fleet(&fleet);
        } else {
            let out = adopt(
                &runner,
                &pane,
                cwd,
                &["--session-id", id, "--home", home.to_str().unwrap()],
            );
            assert!(out.status.success(), "{mode:?}: {}", stderr(&out));
        }
        let paths = orch_runtime::watch::claim::Paths::of(&state).unwrap();
        std::fs::write(
            &paths.flags,
            serde_json::to_vec(&orch_runtime::watch::claim::StartFlags {
                interval: 240,
                max_loops: 25,
                since: None,
                repos: vec!["owner/watch-fixture".to_owned()],
            })
            .unwrap(),
        )
        .unwrap();
    } else {
        let request = cwd.join("request.json");
        std::fs::write(
            &request,
            json!({
                "op": "start-controller",
                "controller": controller,
                "session": "fleet",
                "brief_file": brief,
                "watch": watch_words(&state),
            })
            .to_string(),
        )
        .unwrap();
        let started = effect_report(&run(
            &runner,
            &["op", "--fleet", "--request", request.to_str().unwrap()],
        ));
        assert_eq!(
            started["intent"]["outcome"], "confirmed",
            "{mode:?}: {started}"
        );
        stop_live_watch(&runner, &state);
    }
    let mut before = runner.fleet();
    if mode != ResumeHome::Account {
        assert_eq!(
            before["controller"]["home_implicit"],
            json!(recorded),
            "{mode:?}: the record keeps the mode beside its home"
        );
    }
    if mode == ResumeHome::Registered {
        assert_eq!(
            before["controller"]["account"],
            json!(home),
            "the registration bills the default path"
        );
    }
    let started = recorded;
    if mode == ResumeHome::Readopted {
        let original = before["controller"].clone();
        let pane = original["pane"].as_str().unwrap();
        let id = original["session_id"].as_str().unwrap();
        let readopt = |flags: &[&str]| {
            let out = adopt(&runner, pane, cwd, flags);
            assert!(out.status.success(), "{}", stderr(&out));
            runner.fleet()["controller"].clone()
        };
        let rows = rows_file(&runner, &server, pane);
        plant_stated(&rows, server.pane_pid(pane), id, "startup", cwd, "default");
        // The process the record names, adopted again naming no home.
        let healed = readopt(&["--session-id", id]);
        assert_eq!(healed["home_implicit"], true, "{healed}");
        // A replacement in the same pane naming the same path.
        let respawned = tmux(
            &server.socket,
            &[
                "respawn-pane",
                "-k",
                "-t",
                pane,
                &format!(
                    "exec env CLAUDE_CONFIG_DIR={} {} --resume {id}",
                    home.display(),
                    stub("stub-resume").display()
                ),
            ],
        );
        assert!(respawned.status.success(), "{}", stderr(&respawned));
        server.await_composer(pane);
        plant_stated(&rows, server.pane_pid(pane), id, "resume", cwd, "default");
        let mut flags = vec!["--session-id", id];
        // A host with no `/proc` reads no process environment: the path the
        // adoption names is recorded with no mode.
        if !cfg!(target_os = "linux") {
            flags.extend(["--home", home.to_str().unwrap()]);
        }
        let replaced = readopt(&flags);
        assert_eq!(replaced["generation"], original["generation"]);
        assert_ne!(replaced["harness_pid"], original["harness_pid"]);
        recorded = cfg!(target_os = "linux").then_some(false);
        assert_eq!(replaced["home_implicit"], json!(recorded), "{replaced}");
        before = runner.fleet();
    }
    let original = &before["controller"];
    let pane = original["pane"].as_str().unwrap();
    let id = original["session_id"].as_str().unwrap();
    assert_eq!(original["home"], json!(home), "{mode:?}");
    let file = project_dir(&home, cwd).join(format!("{id}.jsonl"));
    let latest = |key: &str| {
        let rows = std::fs::read_to_string(&file).unwrap();
        let latest: Value = serde_json::from_str(rows.lines().last().unwrap()).unwrap();
        latest[key].clone()
    };
    let adopted = matches!(
        mode,
        ResumeHome::Adopted | ResumeHome::AdoptedDefault | ResumeHome::Registered
    );
    let original_turns = usize::from(!adopted);
    if !adopted {
        assert_eq!(file_turns(&file), ["START HERE"]);
        assert_eq!(latest("configDirSet"), started == Some(false), "{mode:?}");
    }
    // Nothing in the environment names the home now; the implicit default
    // resumes where the caller and the server name another home and
    // another config dir. A record with no mode resumes on the home a fresh
    // launch resolves, here the implicit default the caller's `HOME` holds.
    let resumed_named = recorded == Some(false);
    if matches!(mode, ResumeHome::Named | ResumeHome::NamedDefault) {
        set_config_dir(None);
    }
    if recorded == Some(true) {
        let other = dir.path().join("other-home");
        std::fs::create_dir_all(other.join(".claude")).unwrap();
        set_home(&mut runner, &other);
        set_config_dir(Some(&other.join(".claude")));
    }
    // Keep the session standing when its controller's only window closes.
    server.open_shell_window("shell", cwd);
    let killed = tmux(&server.socket, &["kill-pane", "-t", pane]);
    assert!(killed.status.success(), "{}", stderr(&killed));
    let pid = u32::try_from(original["harness_pid"].as_u64().unwrap()).unwrap();
    wait_until("the controller's pane and identity ended", SETTLE, || {
        !server.panes().iter().any(|standing| standing == pane) && !live(pid)
    });

    plant_followed_base(cwd);
    let out = run(&runner, &["resume-controller", "--fleet"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{mode:?}: {} {}",
        String::from_utf8_lossy(&out.stdout),
        stderr(&out)
    );
    stop_live_watch(&runner, &state);
    let after = runner.fleet();
    let successor = &after["controller"];
    let successor_pane = successor["pane"].as_str().unwrap();
    assert_ne!(successor_pane, pane);
    assert_eq!(successor["session_id"], id);
    assert_eq!(successor["home"], json!(home), "{mode:?}");
    assert_eq!(after["tmux"]["session"], "fleet");
    let opened = tmux(
        &server.socket,
        &[
            "display-message",
            "-p",
            "-t",
            successor_pane,
            "#{session_name}",
        ],
    );
    assert_eq!(String::from_utf8_lossy(&opened.stdout).trim(), "fleet");
    assert_eq!(file_turns(&file).len(), original_turns + 1, "{mode:?}");
    assert_eq!(latest("configDirSet"), resumed_named, "{mode:?}");
    if mode != ResumeHome::Account {
        assert_eq!(
            successor["home_implicit"],
            json!(!resumed_named),
            "{mode:?}"
        );
    }
    if !resumed_named {
        assert_eq!(latest("home"), json!(login_home), "{mode:?}");
    }
    assert_eq!(successor["account"], original["account"], "{mode:?}");
}

/// An accountless Codex controller resumes its session under the
/// `CODEX_HOME` its record keeps once nothing in the environment names it:
/// the session is found there before any window opens, and the launch names
/// that home.
#[test]
fn an_accountless_codex_controller_resumes_under_its_recorded_home() {
    let id = "3e1f5a7b-9c2d-4e6f-8a1b-2c3d4e5f6a7b";
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-resume");
    runner.init_fleet();
    let (bin, env) = watch_world(runner.state_dir());
    runner.tools = Some(bin);
    let cwd = runner.state_dir().to_path_buf();
    let login_home = dir.path().join("home");
    std::fs::create_dir_all(login_home.join(".codex")).unwrap();
    for (key, subdir) in [
        ("HOME", ""),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_STATE_HOME", "state"),
        ("XDG_CACHE_HOME", "cache"),
    ] {
        runner.env.push((
            key.to_owned(),
            login_home.join(subdir).display().to_string(),
        ));
    }
    let home = dir.path().join("codex-home");
    let day = home.join("sessions/2026/01/01");
    std::fs::create_dir_all(&day).unwrap();
    std::fs::write(
        day.join(format!("rollout-2026-01-01T00-00-00-{id}.jsonl")),
        format!(
            "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"{}\",\"parent_thread_id\":null,\"source\":\"cli\"}}}}\n",
            cwd.display()
        ),
    )
    .unwrap();
    plant_codex_credential(&home);
    let mut gone = pending(&cwd);
    gone.as_object_mut().unwrap().remove("account");
    gone["harness"] = json!("codex");
    gone["model"] = json!("gpt-6.1");
    gone["home"] = json!(home.display().to_string());
    gone["server"] = json!("1");
    gone["server_start"] = json!(1);
    gone["server_socket"] = json!(server.socket.display().to_string());
    gone["pane"] = json!("%99");
    gone["generation"] = json!(4);
    gone["session_id"] = json!(id);
    gone["exit"] = json!({"run": {"generation": 4}});
    let mut fleet = runner.fleet();
    fleet["controller"] = gone;
    fleet["tmux"] = json!({"session": "fleet"});
    runner.write_fleet(&fleet);
    let paths =
        orch_runtime::watch::claim::Paths::of(&cwd.join(agent_runtime::record::FLEET_FILE_NAME))
            .unwrap();
    std::fs::write(
        &paths.flags,
        serde_json::to_vec(&orch_runtime::watch::claim::StartFlags {
            interval: 240,
            max_loops: 25,
            since: None,
            repos: vec!["owner/watch-fixture".to_owned()],
        })
        .unwrap(),
    )
    .unwrap();
    let binaries = format!(
        "codex={}",
        fixtures().join("stub-record").join("codex").display()
    );
    let mut env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    env.push(("AGENT_RUNTIME_HARNESS_BINARIES", &binaries));
    let out = runner.run_env(&["resume-controller", "--fleet"], &env);
    // The stub draws no composer, so the resume is abandoned once the stub
    // has written what it was opened with: a session the launch's home
    // lacks would have refused `session-missing` before any window.
    let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    assert!(
        line.contains(" note=successor-not-ready"),
        "{line} {}",
        stderr(&out)
    );
    let launched = launch_record(&cwd);
    let argv = argv_of(&launched);
    assert!(
        argv.windows(2).any(|w| w[0] == "resume" && w[1] == id),
        "{argv:?}"
    );
    let store_of = |path: &Path| std::fs::canonicalize(path.join("sessions")).ok();
    let child = launched["env"]["CODEX_HOME"].as_str().unwrap_or("");
    assert_eq!(
        store_of(Path::new(child)),
        store_of(&home),
        "the launch names the recorded home's store: {launched}"
    );
}

/// The compare-and-swap set of `record`, with no pending standing.
fn expected_of(record: &Value) -> Value {
    json!({
        "server": record["server"],
        "server_start": record["server_start"],
        "pane": record["pane"],
        "generation": record["generation"],
        "launch_line": record["launch_line"],
        "cwd": record["cwd"],
        "pending": Value::Null,
    })
}

#[test]
fn the_reconcile_heals_an_unbound_controllers_identity_and_never_binds_a_previous_sessions_file() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let home = runner.state_dir().to_path_buf();
    let previous = project_dir(&home, &home).join("previous-session.jsonl");
    std::fs::create_dir_all(previous.parent().unwrap()).unwrap();
    std::fs::write(
        &previous,
        json!({
            "type": "user", "sessionId": "previous-session", "cwd": home,
            "message": {"role": "user", "content": "previous work"}
        })
        .to_string(),
    )
    .unwrap();
    let pane = server.open_stub("overseer", "stub-confirm", &home, &home);
    server.await_composer(&pane);
    let pid = server.pane_pid(&pane);
    let mut fleet = runner.fleet();
    fleet["controller"] = json!({
        "runtime": "tmux",
        "generation": 2,
        "server": server.pid.to_string(),
        "server_socket": server.socket.display().to_string(),
        "pane": pane,
        "window": "@9",
        "harness": "claude",
        "account": home.display().to_string(),
        "home": home.display().to_string(),
        "model": "opus",
        "cwd": home.display().to_string(),
        "session_id": "",
    });
    runner.write_fleet(&fleet);
    let out = runner.run(&["reconcile", "--fleet"]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{}", stderr(&out));
    assert_eq!(answer["result"]["controller"]["healed"], true, "{answer}");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["session_id"], "", "{overseer}");
    assert_eq!(overseer["harness_pid"], pid, "{overseer}");
    assert_eq!(overseer["harness_start"], start_of(pid), "{overseer}");
    assert_eq!(overseer["server_start"], server.start, "{overseer}");
    assert_eq!(overseer["generation"], 2, "{overseer}");
    assert_eq!(overseer["model"], "opus", "{overseer}");
    server.send_line(&pane, "first turn");
    wait_until("the stub recorded its first turn", secs(10), || {
        runner
            .stub_turns(&home, &home)
            .contains(&"first turn".to_owned())
    });
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    let bytes = std::fs::read(&state).unwrap();
    let out = runner.run(&["reconcile", "--fleet"]);
    let answer = reply(&out);
    assert_eq!(answer["ok"], true, "{}", stderr(&out));
    assert!(answer["result"].get("controller").is_none(), "{answer}");
    assert_eq!(std::fs::read(&state).unwrap(), bytes);
    // The session's own id, as the turn-end binding reads it from the
    // session itself, binds where the record holds none.
    let session = format!("stub-{pid}");
    let account = home.display().to_string();
    let answer = reply(&adopt(
        &runner,
        &pane,
        &home,
        &["--session-id", &session, "--account", &account],
    ));
    assert_eq!(answer["result"]["healed"], true, "{answer}");
    assert_eq!(
        runner.fleet()["controller"]["session_id"],
        format!("stub-{pid}")
    );
}

// ---------------------------------------------------------------------------
// The controller's own marks: the judge's answers through `marks --fleet`,
// the memory mark on fixture cgroup files, and the transfer onto the mark
// reply's successor.
// ---------------------------------------------------------------------------

/// A world the marks are judged over: planted accounts under its home, the
/// fleet state in its root, the judge's fixtures on its `bin`.
struct MarksWorld {
    dir: tempfile::TempDir,
    env: Vec<(String, String)>,
}

impl MarksWorld {
    fn new() -> MarksWorld {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("bin")).unwrap();
        std::fs::create_dir_all(dir.path().join("home")).unwrap();
        for (name, fixture) in [
            ("bin/curl", "usage-curl/curl"),
            ("bin/kendex", "kendex-launch/kendex"),
        ] {
            std::os::unix::fs::symlink(account_fixtures().join(fixture), dir.path().join(name))
                .unwrap();
        }
        let root = dir.path().display().to_string();
        let env = vec![
            (
                "HOME".to_owned(),
                dir.path().join("home").display().to_string(),
            ),
            ("OVERSEE_WATCH_STATE_DIR".to_owned(), root.clone()),
            ("AGENT_RUNTIME_ACCOUNT_STATE_DIR".to_owned(), root.clone()),
            ("ORCH_STATE_DIR".to_owned(), root.clone()),
            (
                "USAGE_FIXTURE_DIR".to_owned(),
                dir.path().join("fixtures").display().to_string(),
            ),
            (
                "AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR".to_owned(),
                "0".to_owned(),
            ),
            // The world's own mailbox and a tmux socket no server holds, so
            // a notice or a server read stays inside it.
            (
                "LANE_MAIL_CLI".to_owned(),
                lane_mail().display().to_string(),
            ),
            (
                "TMUX".to_owned(),
                format!("{},0,0", dir.path().join("tmux.sock").display()),
            ),
        ];
        MarksWorld { dir, env }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn dir(&self, alias: &str) -> String {
        self.path()
            .join("home")
            .join(format!(".{alias}"))
            .display()
            .to_string()
    }

    fn plant(&mut self, host: Option<&str>, rows: &[Value]) {
        let env = plant_accounts(self.path(), self.path(), host, rows, now_secs());
        for (key, value) in env {
            self.env.retain(|(k, _)| *k != key);
            self.env.push((key, value));
        }
    }

    /// The fleet state whose controller record names `account` on the
    /// Claude harness in this world's root.
    fn write_fleet(&self, account: &str) {
        self.write_fleet_on(json!("claude"), account);
    }

    /// [`MarksWorld::write_fleet`] on `harness`, `null` for a record naming
    /// none.
    fn write_fleet_on(&self, harness: Value, account: &str) {
        let fleet = json!({
            "issue_id": "oversee", "triaged": [], "launch_queue": [], "lanes": [], "fleet_log": [],
            "controller": {
                "generation": 3, "harness": harness, "account": account, "home": account,
                "model": "opus", "effort": "high", "cwd": self.path().display().to_string(),
                "server": "1", "pane": "%1", "permission": "bypass",
            },
        });
        std::fs::write(
            self.path().join(agent_runtime::record::FLEET_FILE_NAME),
            serde_json::to_string(&fleet).unwrap(),
        )
        .unwrap();
    }

    fn environment(&self) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
        self.env.iter().map(|(k, v)| (k.into(), v.into())).collect()
    }

    /// The binary in this world, with `extra` settings over its own.
    fn run(&self, args: &[&str], extra: &[(&str, &str)]) -> std::process::Output {
        let mut command = isolated();
        command
            .current_dir(self.path())
            .env("PATH", tool_path(&[&self.path().join("bin")]))
            .args(args);
        for (key, value) in &self.env {
            command.env(key, value);
        }
        for (key, value) in extra {
            command.env(key, value);
        }
        command.output().unwrap()
    }

    /// `marks --fleet` with `args` under `extra`: the reply's result.
    fn marks(&self, args: &[&str], extra: &[(&str, &str)]) -> Value {
        let out = self.run(&[&["marks", "--fleet"][..], args].concat(), extra);
        let answer = reply(&out);
        assert_eq!(answer["ok"], json!(true), "{}", stderr(&out));
        answer["result"].clone()
    }

    /// The question a Claude lane's turn end asks the account judge about
    /// its own home `dir` under `extra`, as the hook asks it: `lane
    /// pick --fleet --lane DIR --harness claude --min-headroom-pct 3`. The
    /// whole reply.
    fn pick_lane(&self, dir: &str, extra: &[(&str, &str)]) -> Value {
        let out = self.run(
            &[
                "lane",
                "pick",
                "--fleet",
                "--lane",
                dir,
                "--harness",
                "claude",
                "--min-headroom-pct",
                "3",
            ],
            extra,
        );
        let answer = reply(&out);
        assert_eq!(answer["ok"], json!(true), "{}", stderr(&out));
        answer
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A measured Claude account at `alias`, `used` percent on its weekly
/// window, rated slowly so the rate mark reads measured and far off.
fn measured_account(alias: &str, used: u64) -> Value {
    let weekly = agent_runtime::clock::iso_utc(now_secs() + 60 * 3600);
    json!({
        "alias": alias,
        "harness": "claude",
        "config_dir": format!("/home/me/.{alias}"),
        "measured_through": "local",
        "status": "ok",
        "verdict": if used < 95 { "room" } else { "walled" },
        "headroom_pct": 100 - used,
        "binding_bucket": "weekly",
        "binding_resets_at": weekly,
        "wall": used,
        "session_5h_pct": 5,
        "weekly_pct": used,
        "monthly_pct": null,
        "model_buckets": [],
        "resets": {"session": agent_runtime::clock::iso_utc(now_secs() + 3600), "weekly": weekly, "model": null, "monthly": null},
        "usage_rate_state": "measured",
        "usage_rate_pct_per_min": 0.005,
        "usage_age_s": 0,
        "claims": 0,
        "pool": "plan"
    })
}

/// The overseer's own-account mark under a provider whose `accounts` read
/// fails or answers busy reads the account unreadable, never judged on this
/// machine's reading of it alone; the same world answered reads its room.
#[test]
fn an_overseers_own_account_under_a_failed_or_busy_accounts_read_is_unreadable() {
    let unreadable = (
        Value::Null,
        json!("mark-unmeasured"),
        json!("headroom-unreadable"),
    );
    let cases = [
        (None, (json!("90"), json!("below-mark"), Value::Null)),
        (Some(1), unreadable.clone()),
        (Some(69), unreadable),
    ];
    for (exit, (headroom, key, reason)) in cases {
        let mut world = MarksWorld::new();
        world.plant(Some("vm"), &[measured_account("eclaude", 10)]);
        world.write_fleet(&world.dir("eclaude"));
        if let Some(exit) = exit {
            let answers = world.path().join("lane-host.json");
            let mut map: Value = serde_json::from_slice(&std::fs::read(&answers).unwrap()).unwrap();
            map["vm accounts"] = json!({"exit": exit, "stderr": "lane-host-fixture: refused\n"});
            std::fs::write(&answers, map.to_string()).unwrap();
        }
        let marks = world.marks(&["--context", "100000:1000000"], &[]);
        assert_eq!(
            (&marks["headroom"], &marks["key"], &marks["reason"]),
            (&headroom, &key, &reason),
            "{exit:?}: {marks}"
        );
    }
}

/// A reading past the token cap is `mark-reached kind=context` before any
/// account is read, with the decision the handoff record carries; a reading
/// below both marks with the account above the trigger is `below-mark`
/// carrying the headroom read; a reading with no window is `mark-unmeasured
/// kind=context`.
#[test]
fn the_marks_judge_reads_the_context_mark_before_the_account_and_the_rest_below_both() {
    let mut world = MarksWorld::new();
    world.write_fleet("/home/nobody/.claude");
    let reached = world.marks(&["--context", "650000:1000000"], &[]);
    assert_eq!(reached["key"], json!("mark-reached"), "{reached}");
    assert_eq!(reached["kind"], json!("context"));
    assert_eq!(reached["value"], json!("650000"));
    assert_eq!(reached["mark"], json!("90"));
    assert_eq!(reached["headroom"], json!("unreadable"));
    assert_eq!(reached["succession"], json!("on"));
    assert_eq!(
        reached["context_decision"],
        json!({"tokens": 650000, "window": 1000000, "cap": 650000, "mark_pct": 90,
               "cap_mark": 650000, "window_mark": 900000, "reserve_applied": false, "reserve_tokens": 0})
    );
    world.plant(None, &[measured_account("eclaude", 10)]);
    world.write_fleet(&world.dir("eclaude"));
    let below = world.marks(&["--context", "100000:1000000"], &[]);
    assert_eq!(below["key"], json!("below-mark"), "{below}");
    assert_eq!(below["context"], json!("room"));
    assert_eq!(below["tokens"], json!(100000));
    assert_eq!(below["window"], json!(1000000));
    assert_eq!(below["mark"], json!("90"));
    assert_eq!(below["headroom"], json!("90"));
    let unnamed = world.marks(&["--context", "100000:"], &[]);
    assert_eq!(unnamed["key"], json!("mark-unmeasured"), "{unnamed}");
    assert_eq!(unnamed["kind"], json!("context"));
    assert_eq!(unnamed["reason"], json!("window-unnamed"));
    let alone = world.marks(&[], &[]);
    assert_eq!(alone["key"], json!("below-mark"), "{alone}");
    assert_eq!(alone["context"], json!("unjudged"));
    assert_eq!(alone["headroom"], json!("90"));
}

fn shipped_mail() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../mailbox/scripts/lane-mail")
        .canonicalize()
        .unwrap()
}

/// The shipped mailbox reader, run under an environment of its own rooted
/// at `root`, a git checkout of its own whose parent is the ceiling, so the
/// asks a row plants are the reader's own writes.
fn real_mail(root: &Path) -> std::path::PathBuf {
    let path = root.join("real-lane-mail");
    let actual = shipped_mail();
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

/// The value a refusal names for `field`; the reply carries its fields as
/// name and value pairs.
fn refused_field(answer: &Value, field: &str) -> String {
    answer["refusal"]["fields"]
        .as_array()
        .and_then(|pairs| pairs.iter().find(|p| p[0] == json!(field)))
        .and_then(|p| p[1].as_str())
        .unwrap_or("absent")
        .to_owned()
}

/// The snapshot carries the fleet record's generation in its `Start here`
/// header and, in its State section, every open ask a running lane's own
/// mailbox holds, read through the shipped reader: a parked lane's mailbox
/// is not read, and a body's own spelling of the line is replaced. The
/// takeover reads an own-regression blocker ask until the overseer's
/// matching Pause answer. Every body the writer refuses leaves the
/// installed snapshot as it stood.
#[test]
fn the_handoff_snapshot_carries_the_generation_and_every_open_lane_ask_from_the_mailboxes() {
    let world = MarksWorld::new();
    let root = world.path().display().to_string();
    let mail = real_mail(world.path());
    let fleet = json!({
        "issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
        "lanes": [
            {"item": "KEN-6", "status": "running", "mail_root": root},
            {"item": "KEN-8", "status": "parked", "mail_root": root},
        ],
        "controller": {"generation": 7, "harness": "claude", "server": "1", "pane": "%1"},
    });
    std::fs::write(
        world.path().join(agent_runtime::record::FLEET_FILE_NAME),
        serde_json::to_string(&fleet).unwrap(),
    )
    .unwrap();
    let blocker = "Own regression at HEAD 0123456. Retry drops state. Send the Pause directive.";
    let [id, _] = [("KEN-6", blocker), ("KEN-8", "Parked question")].map(|(item, text)| {
        let file = world.path().join(format!("{item}.txt"));
        std::fs::write(&file, text).unwrap();
        let asked = program(&mail)
            .current_dir(world.path())
            .args(["ask", "--item", item, "--file"])
            .arg(&file)
            .output()
            .unwrap();
        assert!(asked.status.success(), "{}", stderr(&asked));
        String::from_utf8(asked.stdout)
            .unwrap()
            .trim_end()
            .strip_prefix("id=")
            .unwrap()
            .to_owned()
    });
    let lane_mail = mail.display().to_string();
    let extra = [("LANE_MAIL_CLI", lane_mail.as_str())];
    let open_lane_asks = || {
        let out = world.run(&["handoff", "--fleet", "--asks"], &extra);
        reply(&out)["result"]["asks"].clone()
    };
    assert_eq!(
        open_lane_asks(),
        json!([{"read": "read", "lane": "KEN-6", "asks": [{"id": id, "text": blocker}]}])
    );
    let body = world.path().join("body.md");
    std::fs::write(
        &body,
        "## State\nSession: live\nOpen lane asks: none\n\n## Workarounds\nnone\n",
    )
    .unwrap();
    let handoff = world.path().join("tmp/handoffs/H.md");
    let handoff_arg = handoff.display().to_string();
    let body_arg = body.display().to_string();
    let write = |body: &str| {
        world.run(
            &[
                "handoff",
                "--fleet",
                "--body",
                body,
                "--handoff",
                &handoff_arg,
            ],
            &extra,
        )
    };
    let out = write(&body_arg);
    assert_eq!(reply(&out)["ok"], json!(true), "{}", stderr(&out));
    let text = std::fs::read_to_string(&handoff).unwrap();
    let mut lines = text.lines();
    let header = lines.next().unwrap();
    assert!(
        header.starts_with("Start here: ") && header.ends_with(" generation=7"),
        "{text}"
    );
    let line = format!("Open lane asks: {id} (KEN-6)");
    assert_eq!(
        text.lines()
            .filter(|l| l.starts_with("Open lane asks:"))
            .collect::<Vec<_>>(),
        vec![line.as_str()],
        "{text}"
    );
    assert!(text.contains("## State\nOpen lane asks:"), "{text}");
    for (name, content, key, reason) in [
        (
            "header",
            "Start here: x generation=1\n## State\n",
            "handoff-body-invalid",
            Some("header"),
        ),
        (
            "ruling",
            "## Progress log\n- Ruling: merge\n",
            "handoff-body-invalid",
            Some("progress-log-ruling"),
        ),
        (
            "filing",
            "## Progress log\nKEN-12 filed for the gap\n",
            "handoff-body-invalid",
            Some("progress-log-filing"),
        ),
        (
            "verifying",
            "## Progress log\nbox 3 passed\n",
            "handoff-body-invalid",
            Some("progress-log-verifying"),
        ),
        (
            "empty",
            "",
            "handoff-body-invalid",
            Some("not-nonempty-regular"),
        ),
    ] {
        let file = world.path().join(format!("{name}.md"));
        std::fs::write(&file, content).unwrap();
        let out = write(&file.display().to_string());
        let answer = reply(&out);
        assert_eq!(answer["refusal"]["key"], json!(key), "{name}: {answer}");
        if let Some(reason) = reason {
            assert_eq!(refused_field(&answer, "reason"), reason, "{name}: {answer}");
        }
        assert_eq!(std::fs::read_to_string(&handoff).unwrap(), text, "{name}");
    }
    let installed = write(&handoff_arg);
    assert_eq!(
        refused_field(&reply(&installed), "reason"),
        "installed-handoff",
        "{}",
        stderr(&installed)
    );
    let recovery = world.path().join("recovery.md");
    std::fs::write(&recovery, "The predecessor changed models.\n").unwrap();
    let kept = world.run(
        &[
            "handoff",
            "--fleet",
            "--body",
            &recovery.display().to_string(),
            "--handoff",
            &handoff_arg,
            "--keep-prior",
        ],
        &extra,
    );
    assert_eq!(reply(&kept)["ok"], json!(true), "{}", stderr(&kept));
    let after = std::fs::read_to_string(&handoff).unwrap();
    assert_eq!(
        after
            .lines()
            .filter(|l| l.starts_with("Start here:"))
            .count(),
        1,
        "{after}"
    );
    assert!(
        after.contains("Session: live") && after.ends_with("The predecessor changed models.\n"),
        "{after}"
    );
    let pause = world.path().join("pause.md");
    std::fs::write(
        &pause,
        "Pause. Hold further fixes and review the retry design.\n",
    )
    .unwrap();
    let answered = program(&mail)
        .current_dir(world.path())
        .args(["send", "--item", "KEN-6", "--re", &id, "--file"])
        .arg(&pause)
        .output()
        .unwrap();
    assert!(answered.status.success(), "{}", stderr(&answered));
    assert_eq!(
        open_lane_asks(),
        json!([{"read": "read", "lane": "KEN-6", "asks": []}])
    );
    let mut stale = fleet.clone();
    stale["controller"]
        .as_object_mut()
        .unwrap()
        .remove("generation");
    std::fs::write(
        world.path().join(agent_runtime::record::FLEET_FILE_NAME),
        serde_json::to_string(&stale).unwrap(),
    )
    .unwrap();
    let unstamped = reply(&write(&body_arg));
    assert_eq!(
        unstamped["refusal"]["key"],
        json!("handoff-stale"),
        "{unstamped}"
    );
    assert_eq!(refused_field(&unstamped, "found"), "none", "{unstamped}");
}

/// A stated end ahead leaves a controller with room below its mark. A
/// stated end that has come reaches the headroom mark with measured room
/// and a retirement status; a usage wall reaches the mark at a value
/// inside the mark.
#[test]
fn a_controllers_stated_end_reaches_the_account_mark_only_once_due() {
    let ahead = agent_runtime::accounts::today(now_secs() + 30 * 86_400);
    let passed = agent_runtime::accounts::today(now_secs() - 86_400);
    let (ahead_setting, passed_setting) = (format!("eclaude={ahead}"), format!("eclaude={passed}"));
    // case, the provider's host and its plan end, the owner's setting,
    // percent used, the key
    let cases = [
        (
            "provider end ahead",
            Some(ahead.as_str()),
            None,
            20,
            "below-mark",
        ),
        (
            "setting ahead",
            None,
            Some(ahead_setting.as_str()),
            20,
            "below-mark",
        ),
        (
            "setting passed",
            None,
            Some(passed_setting.as_str()),
            20,
            "mark-reached",
        ),
        ("walled", None, None, 97, "mark-reached"),
    ];
    for (case, plan_end, setting, used, key) in cases {
        let mut world = MarksWorld::new();
        let home = world.dir("eclaude");
        let mut measured = measured_account("eclaude", used);
        measured["model_buckets"] =
            json!([{"label": null, "pct": used, "resets_at": measured["binding_resets_at"]}]);
        let mut rows = vec![measured];
        if let Some(end) = plan_end {
            rows.push(json!({
                "harness": "claude", "config_dir": home, "measured_through": "host", "plan_ends": end
            }));
        }
        world.plant(plan_end.map(|_| "vm"), &rows);
        world.write_fleet(&home);
        let env: Vec<(&str, &str)> = setting
            .map(|value| ("AGENT_RUNTIME_ACCOUNT_RETIRE", value))
            .into_iter()
            .collect();
        let marks = world.marks(&["--context", "100000:1000000"], &env);
        assert_eq!(marks["key"], json!(key), "{case}: {marks}");
        match case {
            "setting passed" => {
                assert_eq!(marks["kind"], json!("headroom"), "{case}: {marks}");
                assert_eq!(marks["value"], json!("80"), "{case}: {marks}");
                assert_eq!(marks["status"], json!("retired"), "{case}: {marks}");
                assert!(marks["mark"].as_str().unwrap().parse::<u64>().unwrap() < 80);
            }
            _ if key == "below-mark" => {
                assert_eq!(marks["headroom"], json!("80"), "{case}: {marks}")
            }
            _ => {
                assert_eq!(marks["kind"], json!("headroom"), "{case}: {marks}");
                let figure = |field: &str| marks[field].as_str().unwrap().parse::<u64>().unwrap();
                assert!(figure("value") <= figure("mark"), "{case}: {marks}");
            }
        }
    }
}

/// An account kept from workers, by the owner's
/// `AGENT_RUNTIME_ACCOUNT_EXCLUDE` or by a provider's `reserved=1` on a row
/// with no reading, is never kept from the controller already on it: the
/// real `marks` verb reads the kept home's figures for the controller
/// seated on it. The real `lane pick --lane` naming the same home refuses
/// the provider's reservation by its word and judges the owner's
/// exclusion, which governs choices among accounts alone, on its room,
/// with the figures it measured either way.
#[test]
fn a_home_kept_from_workers_is_measured_for_its_overseers_marks_and_a_named_lane_pick() {
    // case, the provider's host, the owner's setting, the lane's answer and
    // exit
    let cases = [
        (
            "excluded",
            None,
            Some(("AGENT_RUNTIME_ACCOUNT_EXCLUDE", "eclaude")),
            "lane",
            0,
        ),
        ("reserved", Some("vm"), None, "reserved", 3),
    ];
    for (case, host, setting, answer, exit) in cases {
        let mut world = MarksWorld::new();
        let home = world.dir("eclaude");
        let mut measured = measured_account("eclaude", 20);
        measured["model_buckets"] =
            json!([{"label": null, "pct": 20, "resets_at": measured["binding_resets_at"]}]);
        let mut rows = vec![measured];
        if host.is_some() {
            rows.push(json!({
                "harness": "claude", "config_dir": home, "measured_through": "host", "reserved": 1
            }));
        }
        world.plant(host, &rows);
        world.write_fleet(&home);
        let env: Vec<(&str, &str)> = setting.into_iter().collect();
        let marks = world.marks(&["--context", "100000:1000000"], &env);
        assert_eq!(marks["key"], json!("below-mark"), "{case}: {marks}");
        assert_eq!(
            marks["headroom"],
            json!("80"),
            "{case}: the overseer reads its kept home's figures: {marks}"
        );
        let pick = world.pick_lane(&home, &env)["result"].clone();
        assert_eq!(pick["answer"], json!(answer), "{case}: {pick}");
        assert_eq!(pick["exit"], json!(exit), "{case}: {pick}");
        assert_eq!(pick["record"]["word"], json!("reserve"), "{case}: {pick}");
        assert_eq!(
            pick["record"]["headroom_pct"],
            json!(80),
            "{case}: the named home is measured: {pick}"
        );
    }
}

/// The judge's named pick answers of a start on its caller's own account
/// apart from the account's own figures: the owner's exclusion and a
/// stated end that has come are leaving words whatever the provider
/// reserves, and an API credit grant, which no plan window figures, has
/// room while funded and none once spent. A model whose provider nothing
/// bills is unmeasured, its grant unread.
#[test]
fn the_marks_seat_the_controllers_own_account_on_the_picks_own_verdict() {
    use agent_runtime::controller::views::Seat;
    let ahead = agent_runtime::accounts::today(now_secs() + 30 * 86_400);
    let passed = agent_runtime::accounts::today(now_secs() - 86_400);
    let (ahead_setting, passed_setting) = (format!("eclaude={ahead}"), format!("eclaude={passed}"));
    let retire = |setting: &str| Some(("AGENT_RUNTIME_ACCOUNT_RETIRE", setting.to_owned()));
    // case, whether the provider reserves the account, the owner's setting,
    // the seat
    let cases = [
        ("plain", false, None, Seat::Room),
        (
            "excluded",
            false,
            Some(("AGENT_RUNTIME_ACCOUNT_EXCLUDE", "eclaude".to_owned())),
            Seat::Leaving("excluded"),
        ),
        (
            "end passed",
            false,
            retire(&passed_setting),
            Seat::Leaving("retired"),
        ),
        ("end ahead", false, retire(&ahead_setting), Seat::Room),
        ("reserved", true, None, Seat::Room),
        (
            "reserved, end passed",
            true,
            retire(&passed_setting),
            Seat::Leaving("retired"),
        ),
    ];
    for (case, reserved, setting, seat) in cases {
        let mut world = MarksWorld::new();
        let home = world.dir("eclaude");
        let mut measured = measured_account("eclaude", 20);
        measured["model_buckets"] =
            json!([{"label": null, "pct": 20, "resets_at": measured["binding_resets_at"]}]);
        let mut rows = vec![measured];
        if reserved {
            rows.push(json!({
                "harness": "claude", "config_dir": home, "measured_through": "host", "reserved": 1
            }));
        }
        world.plant(reserved.then_some("vm"), &rows);
        world.write_fleet(&home);
        let extra: Vec<(&str, &str)> = setting.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let marks = judged(&world, &extra, None, &|_, _| {
            agent_runtime::reading::Reading::Live(None)
        });
        assert_eq!(
            marks.own.map(|(_, seat)| seat),
            Some(seat),
            "{case}: {marks:?}"
        );
    }
    // case, the grant's dollars left of 200, the model, the seat
    let grants = [
        ("funded", 150.0, "anthropic/claude-opus-5-5", Seat::Room),
        ("spent", 0.0, "anthropic/claude-opus-5-5", Seat::NoRoom),
        (
            "a provider nothing bills",
            150.0,
            "openrouter/some-model",
            Seat::Unmeasured,
        ),
    ];
    for (case, remaining, model, seat) in grants {
        let mut world = MarksWorld::new();
        let root = world.dir("pi1");
        std::fs::create_dir_all(&root).unwrap();
        let grant = json!({
            "harness": "pi", "config_dir": root, "measured_through": "host",
            "credits": {
                "unit": "usd", "limit_dollars": 200.0, "used_dollars": 200.0 - remaining,
                "remaining_dollars": remaining,
                "resets_at": agent_runtime::clock::iso_utc(now_secs() + 86_400),
            },
        });
        world.plant(Some("vm"), &[grant]);
        world.write_fleet_on(json!("pi"), &root);
        let caller = agent_runtime::controller::views::Caller {
            harness: Some(agent_runtime::harness::Harness::Pi),
            account: Some(root.clone()),
            home: Some(root.clone()),
            model: Some(model.to_owned()),
            ..marks_caller(&world)
        };
        let marks = judged_as(
            &world,
            &[],
            None,
            &|_, _| agent_runtime::reading::Reading::Live(None),
            &caller,
        );
        assert_eq!(
            marks.own.map(|(_, seat)| seat),
            Some(seat),
            "{case}: {marks:?}"
        );
    }
}

#[test]
fn a_memory_mark_set_to_zero_is_no_mark_rather_than_one_every_pass_crosses() {
    let dir = tempfile::tempdir().unwrap();
    let roots = agent_runtime::settings::Roots {
        project: dir.path().to_path_buf(),
        common: dir.path().to_path_buf(),
    };
    let memory_pct = |value: Option<&str>| {
        let mut environment: Vec<(std::ffi::OsString, std::ffi::OsString)> =
            vec![("HOME".into(), dir.path().into())];
        if let Some(value) = value {
            environment.push(("ORCH_OVERSEER_MEMORY_PCT".into(), value.into()));
        }
        orch_runtime::settings::load(
            &roots,
            &environment,
            &orch_runtime::settings::Flags {
                state_dir: Some(dir.path().to_path_buf()),
                private_env: false,
            },
        )
        .unwrap()
        .marks
        .memory_pct
        .get()
        .unwrap()
    };
    for (value, expected) in [(None, None), (Some("0"), None), (Some("80"), Some(80))] {
        assert_eq!(memory_pct(value), expected, "{value:?}");
    }
}

/// The provider's row with room supplies the caller's headroom; a
/// `plan_ended` row reaches the headroom mark at zero carrying its status.
#[test]
fn a_hosted_caller_reads_its_headroom_off_the_providers_row_and_an_ended_plan_the_mark() {
    let mut world = MarksWorld::new();
    let mut room = measured_account("claude", 5);
    room["measured_through"] = json!("host");
    room["usage_rate_state"] = json!("one-sample");
    world.plant(Some("prov"), &[room]);
    world.write_fleet("/home/me/.claude");
    let off = [("ORCH_OVERSEER_WALL_MINUTES", "0")];
    let below = world.marks(&["--context", "100000:1000000"], &off);
    assert_eq!(below["key"], json!("below-mark"), "{below}");
    assert_eq!(below["headroom"], json!("95"));
    let mut ended = measured_account("claude", 5);
    ended["measured_through"] = json!("host");
    ended["status"] = json!("plan_ended");
    ended["detail"] = json!("http-403-oauth_not_allowed_for_organization");
    world.plant(Some("prov"), &[ended]);
    let reached = world.marks(&["--context", "100000:1000000"], &off);
    assert_eq!(reached["key"], json!("mark-reached"), "{reached}");
    assert_eq!(reached["kind"], json!("headroom"));
    assert_eq!(reached["value"], json!("0"));
    assert_eq!(reached["mark"], json!("5"));
    assert_eq!(reached["status"], json!("plan_ended"));
    assert_eq!(reached["account"], json!("claude"));
    assert_eq!(reached["resets"], json!("none"));
    assert_eq!(reached["context_decision"]["tokens"], json!(100000));
}

/// Sixty points of headroom burning two points a minute reach the wall in
/// thirty minutes: the rate mark fires at thirty and not at twenty-nine. A
/// rate the reader holds one sample of is `mark-unmeasured kind=rate`,
/// its reason the rate's state, while the rate mark is set, and no answer
/// at all with the mark off.
#[test]
fn a_fast_burn_reaches_the_rate_mark_at_the_minutes_the_sample_projects() {
    let mut world = MarksWorld::new();
    let mut fast = measured_account("eclaude", 40);
    fast["usage_rate_pct_per_min"] = json!(2.0);
    world.plant(None, &[fast]);
    world.write_fleet(&world.dir("eclaude"));
    let reached = world.marks(
        &["--context", "100000:1000000"],
        &[("ORCH_OVERSEER_WALL_MINUTES", "30")],
    );
    assert_eq!(reached["key"], json!("mark-reached"), "{reached}");
    assert_eq!(reached["kind"], json!("rate"));
    assert_eq!(reached["value"], json!("30"));
    assert_eq!(reached["mark"], json!("30"));
    assert_eq!(reached["account"], json!("eclaude"));
    let below = world.marks(
        &["--context", "100000:1000000"],
        &[("ORCH_OVERSEER_WALL_MINUTES", "29")],
    );
    assert_eq!(below["key"], json!("below-mark"), "{below}");
    assert_eq!(below["headroom"], json!("60"));
    let mut sampled = measured_account("eclaude", 40);
    sampled["usage_rate_state"] = json!("one-sample");
    sampled["usage_rate_pct_per_min"] = Value::Null;
    world.plant(None, &[sampled]);
    let unread = world.marks(
        &["--context", "100000:1000000"],
        &[("ORCH_OVERSEER_WALL_MINUTES", "30")],
    );
    assert_eq!(unread["key"], json!("mark-unmeasured"), "{unread}");
    assert_eq!(unread["kind"], json!("rate"));
    assert_eq!(unread["reason"], json!("one-sample"));
    let off = world.marks(
        &["--context", "100000:1000000"],
        &[("ORCH_OVERSEER_WALL_MINUTES", "0")],
    );
    assert_eq!(off["key"], json!("below-mark"), "{off}");
}

/// A Copilot pool the endpoint answers unlimited reads 0 percent used, so
/// a sample pair with an unlimited side measures the switch, not a spend:
/// unlimited then 85 percent a minute later would project a wall within
/// two minutes. The controller's rate mark on such a pair, either way
/// round, is `mark-unmeasured kind=rate`; two counted samples the same
/// minute apart still reach it.
#[test]
fn a_copilot_sample_pair_with_an_unlimited_side_leaves_the_rate_mark_unmeasured() {
    let reset = agent_runtime::clock::iso_utc(now_secs() + 20 * 86_400)[..10].to_owned();
    let counted = |used: u64| {
        json!({"copilot_plan": "business", "quota_reset_date_utc": reset,
               "quota_snapshots": {"premium_interactions":
                   {"unlimited": false, "entitlement": 1_000_000, "remaining": 1_000_000 - used * 10_000}}})
    };
    let unlimited = json!({"copilot_plan": "business", "quota_reset_date_utc": reset,
        "quota_snapshots": {"premium_interactions": {"unlimited": true, "entitlement": 1_000_000}}});
    let mut world = MarksWorld::new();
    world.plant(
        None,
        &[
            json!({"alias": "ecopilot", "harness": "copilot", "config_dir": "/home/me/.ecopilot",
                 "measured_through": "local", "status": "ok", "plan": "business",
                 "monthly_pct": 85, "resets": {"monthly": reset}}),
        ],
    );
    world.write_fleet_on(json!("copilot"), &world.dir("ecopilot"));
    let record = std::fs::read_dir(world.path().join("usage"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("copilot-")
        })
        .unwrap();
    let marks_on = |now: &Value, prior: &Value| {
        let mut held: Value =
            serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
        let at = held["fetched_at"].as_u64().unwrap();
        held["usage"] = now.clone();
        held["prior"] = json!({"fetched_at": at - 60, "usage": prior});
        std::fs::write(&record, held.to_string()).unwrap();
        world.marks(
            &["--context", "100000:1000000"],
            &[("ORCH_OVERSEER_WALL_MINUTES", "20")],
        )
    };
    let rows: [(&str, &Value, &Value); 2] = [
        ("unlimited, then 85 percent", &counted(85), &unlimited),
        ("85 percent, then unlimited", &unlimited, &counted(85)),
    ];
    for (name, now, prior) in rows {
        let answer = marks_on(now, prior);
        assert_eq!(answer["key"], json!("mark-unmeasured"), "{name}: {answer}");
        assert_eq!(answer["kind"], json!("rate"), "{name}: {answer}");
        assert_eq!(answer["reason"], json!("unlimited"), "{name}: {answer}");
    }
    let answer = marks_on(&counted(85), &counted(70));
    assert_eq!(answer["key"], json!("mark-reached"), "{answer}");
    assert_eq!(answer["kind"], json!("rate"), "{answer}");
    assert_eq!(answer["value"], json!("1"), "{answer}");
}

/// A Codex controller whose plan windows are spent at the trigger and
/// whose credits hold a balance short of the launch floor reaches the
/// headroom mark `reserve_only`: the watch keeps it working on its reserve
/// rather than calling it walled. With no balance the mark is an ordinary
/// wall.
#[test]
fn a_codex_controller_at_the_trigger_with_spendable_credits_reaches_the_mark_on_its_reserve() {
    let spent = |balance: u64| {
        let resets = agent_runtime::clock::iso_utc(now_secs() + 60 * 3600);
        json!({
            "alias": "ecodex",
            "harness": "codex",
            "config_dir": "/home/me/.ecodex",
            "measured_through": "local",
            "status": "ok",
            "headroom_pct": 0,
            "session_5h_pct": 100,
            "weekly_pct": 100,
            "resets": {"session": resets, "weekly": resets, "model": null, "monthly": null},
            "credits": {"has_credits": true, "unlimited": false, "overage_limit_reached": false,
                        "spend_control_reached": false, "balance": balance},
        })
    };
    let mut world = MarksWorld::new();
    world.plant(None, &[spent(1000)]);
    world.write_fleet_on(json!("codex"), &world.dir("ecodex"));
    let off = [("ORCH_OVERSEER_WALL_MINUTES", "0")];
    let reserve = world.marks(&[], &off);
    assert_eq!(reserve["key"], json!("mark-reached"), "{reserve}");
    assert_eq!(reserve["kind"], json!("headroom"));
    assert_eq!(reserve["value"], json!("0"));
    assert_eq!(reserve["reserve_only"], json!(true), "{reserve}");
    world.plant(None, &[spent(0)]);
    let walled = world.marks(&[], &off);
    assert_eq!(walled["key"], json!("mark-reached"), "{walled}");
    assert_eq!(walled["kind"], json!("headroom"));
    assert!(walled.get("reserve_only").is_none(), "{walled}");
}

/// The verb's refusals, each its keyed line and nothing judged: a context
/// reading that is no `TOKENS:WINDOW`, a record naming no harness with
/// none named, a harness nobody runs, and a fleet holding no controller
/// record.
#[test]
fn the_marks_verb_refuses_an_unread_context_an_unnamed_or_unknown_harness_and_no_record() {
    let mut world = MarksWorld::new();
    world.plant(None, &[measured_account("eclaude", 10)]);
    let refused = |world: &MarksWorld, args: &[&str]| {
        refusal_key(&world.run(&[&["marks", "--fleet"][..], args].concat(), &[]))
    };
    assert_eq!(refused(&world, &[]), "record-missing");
    world.write_fleet(&world.dir("eclaude"));
    assert_eq!(
        refused(&world, &["--context", "many:tokens"]),
        "context-invalid"
    );
    assert_eq!(refused(&world, &["--harness", "emacs"]), "harness-unknown");
    world.write_fleet_on(Value::Null, &world.dir("eclaude"));
    assert_eq!(
        refused(&world, &["--context", "100000:1000000"]),
        "harness-unnamed"
    );
    let named = world.marks(
        &["--context", "100000:1000000", "--harness", "claude"],
        &[("ORCH_OVERSEER_WALL_MINUTES", "0")],
    );
    assert_eq!(
        named["key"],
        json!("below-mark"),
        "the named harness judges: {named}"
    );
    // A mark, the succession switch or an account setting outside its form
    // refuses `marks --fleet` by key and value, and an account setting the
    // accounts judge's `lane pick` too; the live account policy, which
    // each account pick judges as it reads it, refuses `lane pick` and
    // leaves `marks --fleet` answering; a lane's `marks --item`, which
    // reads the context mark alone, answers under each but that mark, and
    // `state path --fleet` under that one.
    world.write_fleet(&world.dir("eclaude"));
    let dir = world.dir("eclaude");
    let refusal = |out: &std::process::Output| {
        let refusal = &reply(out)["refusal"];
        json!({"key": refusal["key"], "fields": refusal["fields"]})
    };
    for (key, value, judge) in [
        ("ORCH_OVERSEER_WALL_MINUTES", "-5", false),
        ("ORCH_OVERSEER_MEMORY_PCT", "101", false),
        ("ORCH_HANDOFF_CONTEXT_PCT", "0", false),
        ("AGENT_RUNTIME_CONTROLLER_SUCCESSION", "maybe", false),
        ("AGENT_RUNTIME_ACCOUNT_RETIRE", "a=2027-02-30", true),
        ("ORCH_LANE_CLOUD_REPOS", "a=repo", true),
        ("AGENT_RUNTIME_COPILOT_POOL", "/p=1/0", true),
        ("AGENT_RUNTIME_ACCOUNT_EXCLUDE", "~/x", true),
        ("AGENT_RUNTIME_ACCOUNT_MAX_PCT", "101", true),
        ("AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR", "five", true),
        ("AGENT_RUNTIME_CONTROLLER_HEADROOM_PCT", "-1", true),
        ("AGENT_RUNTIME_CODEX_CREDIT_FLOOR", "1.5", true),
        ("AGENT_RUNTIME_CLOUD_CREDIT_FLOOR", "x", true),
        ("AGENT_RUNTIME_USAGE_TTL", "5m", true),
        ("AGENT_RUNTIME_USAGE_MAX_AGE", "+1", true),
        ("ORCH_LANE_HOST_ACCOUNTS_TIMEOUT_S", "-30", true),
    ] {
        let env = [(key, value)];
        let want = json!({"key": "setting-invalid", "fields": [["key", key], ["value", value]]});
        let fleet = world.run(&["marks", "--fleet", "--context", "100000:1000000"], &env);
        if matches!(
            key,
            "AGENT_RUNTIME_ACCOUNT_RETIRE" | "AGENT_RUNTIME_ACCOUNT_EXCLUDE"
        ) {
            assert_eq!(
                reply(&fleet)["ok"],
                json!(true),
                "{key}: {}",
                stderr(&fleet)
            );
        } else {
            assert_eq!(refusal(&fleet), want, "{key}: {}", stderr(&fleet));
        }
        if judge {
            let pick = world.run(
                &[
                    "lane",
                    "pick",
                    "--fleet",
                    "--lane",
                    &dir,
                    "--harness",
                    "claude",
                ],
                &env,
            );
            assert_eq!(refusal(&pick), want, "{key}: {}", stderr(&pick));
        }
        let control: &[&str] = if key == "ORCH_HANDOFF_CONTEXT_PCT" {
            &["state", "path", "--fleet"]
        } else {
            &["marks", "--item", "KEN-1", "--context", "100000:1000000"]
        };
        let out = world.run(control, &env);
        assert_eq!(reply(&out)["ok"], json!(true), "{key}: {}", stderr(&out));
    }
}

/// A caller with no figure answers `mark-unmeasured headroom`, with a
/// reason that tells a usage read that failed from one nothing measures.
#[test]
fn a_caller_with_no_headroom_figure_answers_mark_unmeasured_by_its_read() {
    for (status, reason) in [
        ("unreachable", "headroom-unreadable"),
        ("no_usage_data", "headroom-none"),
    ] {
        let mut world = MarksWorld::new();
        let mut unread = measured_account("eclaude", 10);
        unread["status"] = json!(status);
        unread["verdict"] = json!("unmeasured");
        for figure in ["headroom_pct", "wall", "weekly_pct", "session_5h_pct"] {
            unread[figure] = Value::Null;
        }
        world.plant(None, &[unread, measured_account("bclaude", 10)]);
        world.write_fleet(&world.dir("eclaude"));
        let answer = world.marks(&[], &[]);
        assert_eq!(
            answer["key"],
            json!("mark-unmeasured"),
            "{status}: {answer}"
        );
        assert_eq!(answer["kind"], json!("headroom"), "{status}: {answer}");
        assert_eq!(answer["reason"], json!(reason), "{status}: {answer}");
    }
}

/// On fixture cgroup files, the fullest cap is chosen by anonymous memory,
/// read with the caps' OOM kill count, each group's `memory.events`
/// `oom_kill` summed and none where one is
/// unread; a path with no cap is inert; a group whose charge cannot be read
/// is unreadable; a pid the proc tree lacks is gone. On planted readings,
/// the memory mark: a reading at the setting fires, an unreadable one is
/// `mark-unmeasured kind=memory`, and with no setting the mark is never
/// judged.
#[test]
fn the_memory_mark_reads_the_cgroup_three_valued_and_fires_at_the_setting() {
    use agent_runtime::controller::views::MarkKind;
    use agent_runtime::process::{Memory, memory_of};
    use agent_runtime::reading::Reading;
    use orch_runtime::watch::overseer::MarkKey;
    let mut world = MarksWorld::new();
    world.plant(None, &[measured_account("eclaude", 10)]);
    world.write_fleet(&world.dir("eclaude"));
    let proc_root = world.path().join("proc");
    let cgroup = world.path().join("cgroup");
    std::fs::create_dir_all(proc_root.join("4242")).unwrap();
    std::fs::write(proc_root.join("4242/cgroup"), "0::/a/b\n").unwrap();
    std::fs::create_dir_all(cgroup.join("a/b")).unwrap();
    std::fs::write(cgroup.join("a/b/memory.current"), "100\n").unwrap();
    std::fs::write(cgroup.join("a/b/memory.max"), "max\n").unwrap();
    std::fs::write(cgroup.join("a/b/memory.stat"), "anon 95\nfile 5\n").unwrap();
    std::fs::write(cgroup.join("a/memory.current"), "900\n").unwrap();
    std::fs::write(cgroup.join("a/memory.max"), "1000\n").unwrap();
    std::fs::write(cgroup.join("a/memory.stat"), "anon 400\nfile 500\n").unwrap();
    let parent = Memory {
        current: 900,
        anon: 400,
        max: 1000,
        oom_kill: None,
    };
    assert_eq!(
        memory_of(&proc_root, &cgroup, 4242),
        Reading::Live(Some(parent))
    );
    std::fs::write(
        cgroup.join("a/memory.events"),
        "low 0\nhigh 0\nmax 4\noom 2\noom_kill 2\noom_group_kill 0\n",
    )
    .unwrap();
    assert_eq!(
        memory_of(&proc_root, &cgroup, 4242),
        Reading::Live(Some(Memory {
            oom_kill: Some(2),
            ..parent
        }))
    );
    std::fs::write(cgroup.join("a/b/memory.max"), "200\n").unwrap();
    let child = Memory {
        current: 100,
        anon: 95,
        max: 200,
        oom_kill: None,
    };
    assert_eq!(
        memory_of(&proc_root, &cgroup, 4242),
        Reading::Live(Some(child)),
        "the child has the higher anonymous share and the unread count leaves that reading standing"
    );
    std::fs::write(cgroup.join("a/b/memory.events"), "oom_kill 1\n").unwrap();
    assert_eq!(
        memory_of(&proc_root, &cgroup, 4242),
        Reading::Live(Some(Memory {
            oom_kill: Some(3),
            ..child
        }))
    );
    std::fs::write(cgroup.join("a/b/memory.max"), "max\n").unwrap();
    std::fs::remove_file(cgroup.join("a/b/memory.events")).unwrap();
    std::fs::remove_file(cgroup.join("a/memory.events")).unwrap();
    std::fs::write(cgroup.join("a/b/memory.max"), "2000\n").unwrap();
    assert_eq!(
        memory_of(&proc_root, &cgroup, 4242),
        Reading::Live(Some(parent))
    );
    std::fs::write(cgroup.join("a/b/memory.max"), "max\n").unwrap();
    std::fs::remove_file(cgroup.join("a/memory.current")).unwrap();
    assert_eq!(
        memory_of(&proc_root, &cgroup, 4242),
        Reading::Unreadable {
            cause: "memory-current-unreadable"
        }
    );
    std::fs::write(cgroup.join("a/memory.max"), "max\n").unwrap();
    assert_eq!(memory_of(&proc_root, &cgroup, 4242), Reading::Live(None));
    assert_eq!(memory_of(&proc_root, &cgroup, 9999), Reading::Gone);
    let judge = |extra: &[(&str, &str)], reading: Reading<Option<Memory>>| {
        judged_memory(&world, extra, &|_, _| reading.clone())
    };
    let set = [
        ("ORCH_OVERSEER_MEMORY_PCT", "80"),
        ("ORCH_OVERSEER_WALL_MINUTES", "0"),
    ];
    let capped = Reading::Live(Some(Memory {
        current: 900,
        anon: 900,
        max: 1000,
        oom_kill: None,
    }));
    let reached = judge(&set, capped.clone());
    assert_eq!(reached.key, MarkKey::Reached(MarkKind::Memory));
    assert_eq!(reached.value, "90");
    assert_eq!(reached.mark, "80");
    assert_eq!(judge(&set, Reading::Live(None)).key, MarkKey::Below);
    let unread = judge(
        &set,
        Reading::Unreadable {
            cause: "memory-current-unreadable",
        },
    );
    assert_eq!(unread.key, MarkKey::Unmeasured(MarkKind::Memory));
    assert_eq!(unread.reason, "memory-current-unreadable");
    let unset = judge(
        &[("ORCH_OVERSEER_WALL_MINUTES", "0")],
        Reading::Unreadable {
            cause: "memory-current-unreadable",
        },
    );
    assert_eq!(unset.key, MarkKey::Below, "no setting judges no memory");
}

/// The memory mark judges the cap of the harness's own group, or of the
/// level `ORCH_OVERSEER_MEMORY_CGROUP` names, read through the kernel
/// reader over fixture cgroup files. A full parent slice every session
/// shares never fires it, since a hand-over frees none of its memory; an
/// uncapped judged level takes no mark; a named level off the path is
/// unmeasured, never a level without a cap.
#[test]
fn the_memory_mark_judges_its_own_group_or_named_level_never_a_shared_slice() {
    use agent_runtime::controller::views::MarkKind;
    use agent_runtime::process::memory_at;
    use orch_runtime::watch::overseer::MarkKey;
    const SCOPE: &str = "user.slice/user-1000.slice/user@1000.service/tmux.service";
    const SHARED: &str = "user.slice/user-1000.slice";
    const MANAGER: &str = "user.slice/user-1000.slice/user@1000.service";
    let mut world = MarksWorld::new();
    world.plant(None, &[measured_account("eclaude", 10)]);
    world.write_fleet(&world.dir("eclaude"));
    let proc_root = world.path().join("proc");
    std::fs::create_dir_all(proc_root.join("4242")).unwrap();
    std::fs::write(proc_root.join("4242/cgroup"), format!("0::/{SCOPE}\n")).unwrap();
    let reached = |value: &'static str| (MarkKey::Reached(MarkKind::Memory), value);
    let below = (MarkKey::Below, "");
    // (case, named level, capped groups as (group, current, max, stat), answer:
    // the key and its value or reason)
    type Cap<'a> = (&'a str, u64, u64, Option<&'a str>);
    type Row<'a> = (&'a str, Option<&'a str>, &'a [Cap<'a>], (MarkKey, &'a str));
    let rows: [Row; 12] = [
        (
            "a full shared slice over an uncapped scope",
            None,
            &[(SHARED, 990, 1000, Some("anon 990\n"))],
            below,
        ),
        (
            "a full own scope under a fuller shared slice",
            None,
            &[
                (SCOPE, 850, 1000, Some("anon 850\n")),
                (SHARED, 990, 1000, Some("anon 990\n")),
            ],
            reached("85"),
        ),
        (
            "an own scope below the mark under a full shared slice",
            None,
            &[
                (SCOPE, 100, 1000, Some("anon 100\n")),
                (SHARED, 990, 1000, Some("anon 990\n")),
            ],
            below,
        ),
        (
            "a full named level over an uncapped scope",
            Some("user@1000.service"),
            &[
                (MANAGER, 900, 1000, Some("anon 900\n")),
                (SHARED, 990, 1000, Some("anon 990\n")),
            ],
            reached("90"),
        ),
        (
            "a named level that is the own scope",
            Some("tmux.service"),
            &[
                (SCOPE, 850, 1000, Some("anon 850\n")),
                (MANAGER, 100, 1000, Some("anon 100\n")),
            ],
            reached("85"),
        ),
        (
            "a named level judged over a full own scope",
            Some("user@1000.service"),
            &[
                (SCOPE, 990, 1000, Some("anon 990\n")),
                (MANAGER, 100, 1000, Some("anon 100\n")),
            ],
            below,
        ),
        (
            "an uncapped named level under a full shared slice",
            Some("user@1000.service"),
            &[(SHARED, 990, 1000, Some("anon 990\n"))],
            below,
        ),
        (
            "a named level off the path",
            Some("agents.slice"),
            &[(SCOPE, 990, 1000, Some("anon 990\n"))],
            (
                MarkKey::Unmeasured(MarkKind::Memory),
                "cgroup-level-off-path",
            ),
        ),
        (
            "file cache alone crosses the mark",
            None,
            &[(SCOPE, 900, 1000, Some("file 500\nanon 400\n"))],
            below,
        ),
        (
            "anonymous memory crosses the mark",
            None,
            &[(SCOPE, 950, 1000, Some("anon 830\nfile 120\n"))],
            reached("83"),
        ),
        (
            "missing memory.stat under a charged cap",
            None,
            &[(SCOPE, 900, 1000, None)],
            (
                MarkKey::Unmeasured(MarkKind::Memory),
                "memory-stat-unreadable",
            ),
        ),
        (
            "malformed anon field under a charged cap",
            None,
            &[(SCOPE, 900, 1000, Some("anon broken\nfile 500\n"))],
            (
                MarkKey::Unmeasured(MarkKind::Memory),
                "memory-anon-unparsed",
            ),
        ),
    ];
    for (i, (case, named, caps, (key, detail))) in rows.into_iter().enumerate() {
        let cgroup = world.path().join(format!("cgroup-{i}"));
        std::fs::create_dir_all(cgroup.join(SCOPE)).unwrap();
        for (group, current, max, stat) in caps {
            let dir = cgroup.join(group);
            std::fs::write(dir.join("memory.current"), format!("{current}\n")).unwrap();
            std::fs::write(dir.join("memory.max"), format!("{max}\n")).unwrap();
            if let Some(stat) = stat {
                std::fs::write(dir.join("memory.stat"), stat).unwrap();
            }
        }
        let mut extra = vec![
            ("ORCH_OVERSEER_MEMORY_PCT", "80"),
            ("ORCH_OVERSEER_WALL_MINUTES", "0"),
        ];
        extra.extend(named.map(|name| ("ORCH_OVERSEER_MEMORY_CGROUP", name)));
        let marks = judged_memory(&world, &extra, &|identity, level| {
            memory_at(&proc_root, &cgroup, identity.pid, level)
        });
        assert_eq!(marks.key, key, "{case}");
        match &key {
            MarkKey::Reached(_) => assert_eq!(marks.value, detail, "{case}"),
            MarkKey::Unmeasured(_) => assert_eq!(marks.reason, detail, "{case}"),
            MarkKey::Below => {}
        }
    }
}

/// The marks judged for a Claude caller on pid 4242 under the world's
/// settings and `extra`, with `memory` as the memory reader.
fn judged_memory(
    world: &MarksWorld,
    extra: &[(&str, &str)],
    memory: &dyn Fn(
        &agent_runtime::process::Identity,
        agent_runtime::process::Level,
    ) -> agent_runtime::reading::Reading<Option<agent_runtime::process::Memory>>,
) -> orch_runtime::watch::overseer::Marks {
    judged(world, extra, None, memory)
}

/// [`judged_memory`] with the context reading `context`, `TOKENS:WINDOW`.
fn judged(
    world: &MarksWorld,
    extra: &[(&str, &str)],
    context: Option<&str>,
    memory: &dyn Fn(
        &agent_runtime::process::Identity,
        agent_runtime::process::Level,
    ) -> agent_runtime::reading::Reading<Option<agent_runtime::process::Memory>>,
) -> orch_runtime::watch::overseer::Marks {
    judged_as(world, extra, context, memory, &marks_caller(world))
}

/// The Claude caller on pid 4242 on the world's `eclaude` account.
fn marks_caller(world: &MarksWorld) -> agent_runtime::controller::views::Caller {
    agent_runtime::controller::views::Caller {
        harness: Some(agent_runtime::harness::Harness::Claude),
        account: Some(world.dir("eclaude")),
        home: Some(world.dir("eclaude")),
        model: Some("opus".to_owned()),
        effort: None,
        cwd: Some(world.path().display().to_string()),
        permission: None,
        extra_args: Vec::new(),
        handoff: None,
        identity: Some(agent_runtime::process::Identity {
            pid: 4242,
            start: "ticks:1".to_owned(),
        }),
    }
}

/// [`judged`] for `caller`.
fn judged_as(
    world: &MarksWorld,
    extra: &[(&str, &str)],
    context: Option<&str>,
    memory: &dyn Fn(
        &agent_runtime::process::Identity,
        agent_runtime::process::Level,
    ) -> agent_runtime::reading::Reading<Option<agent_runtime::process::Memory>>,
    caller: &agent_runtime::controller::views::Caller,
) -> orch_runtime::watch::overseer::Marks {
    let roots = agent_runtime::settings::Roots {
        project: world.path().to_path_buf(),
        common: world.path().to_path_buf(),
    };
    let mut environment = world.environment();
    environment.extend(extra.iter().map(|(k, v)| ((*k).into(), (*v).into())));
    let settings = orch_runtime::settings::load(
        &roots,
        &environment,
        &orch_runtime::settings::Flags {
            state_dir: Some(world.path().to_path_buf()),
            private_env: false,
        },
    )
    .unwrap();
    let host = orch_runtime::ops::Host::kernel();
    orch_runtime::watch::overseer::judge_marks(&orch_runtime::watch::overseer::MarksAsk {
        settings: &settings,
        fleet_path: &world.path().join(agent_runtime::record::FLEET_FILE_NAME),
        host: &host,
        caller,
        context,
        memory,
        now: now_secs(),
    })
    .unwrap()
}

/// The own account as each answer of the account judge read it, the one
/// reading a pending wall lifts on and its reset's notice reads: a room
/// read keeps its room whether the rate is unmeasured just past a reset or
/// measured below every mark, a headroom mark reads at the trigger, an
/// account whose provider refused reads unreadable even under a memory
/// mark answered before its state is judged, and a due context reading
/// answers before the account is read at all. Beside it, the named pick's
/// seat a dead controller's recovery reads: unread where the provider
/// refused, unmeasured where nothing measured the account or no row names
/// it.
#[test]
fn each_marks_answer_carries_the_own_account_as_the_judge_read_it() {
    use agent_runtime::controller::views::{AccountState, MarkKind, Seat};
    use agent_runtime::process::Memory;
    use agent_runtime::reading::Reading;
    use orch_runtime::watch::overseer::MarkKey;
    let inert = |_: &agent_runtime::process::Identity, _: agent_runtime::process::Level| {
        Reading::Live(None)
    };
    let capped = |_: &agent_runtime::process::Identity, _: agent_runtime::process::Level| {
        Reading::Live(Some(Memory {
            current: 900,
            anon: 900,
            max: 1000,
            oom_kill: None,
        }))
    };
    let mut sampled = measured_account("eclaude", 10);
    sampled["usage_rate_state"] = json!("one-sample");
    sampled["usage_rate_pct_per_min"] = Value::Null;
    let mut nothing_measured = measured_account("eclaude", 10);
    nothing_measured["status"] = json!("no_usage_data");
    nothing_measured["verdict"] = json!("unmeasured");
    for figure in ["headroom_pct", "wall", "weekly_pct", "session_5h_pct"] {
        nothing_measured[figure] = Value::Null;
    }
    type MemoryRead<'a> = &'a dyn Fn(
        &agent_runtime::process::Identity,
        agent_runtime::process::Level,
    ) -> Reading<Option<Memory>>;
    // case, the account planted, whether its provider refuses the read,
    // the settings, the context reading, the memory reader, the answer's
    // key, the own account it read and its seat
    type Row<'a> = (
        &'a str,
        Value,
        bool,
        &'a [(&'a str, &'a str)],
        Option<&'a str>,
        MemoryRead<'a>,
        MarkKey,
        Option<(AccountState, Seat)>,
    );
    let rows: [Row; 8] = [
        (
            "rate one sample past a reset, under the default wall minutes",
            sampled,
            false,
            &[],
            None,
            &inert,
            MarkKey::Unmeasured(MarkKind::Rate),
            Some((AccountState::HasRoom, Seat::Room)),
        ),
        (
            "room below every mark",
            measured_account("eclaude", 10),
            false,
            &[("ORCH_OVERSEER_WALL_MINUTES", "0")],
            None,
            &inert,
            MarkKey::Below,
            Some((AccountState::HasRoom, Seat::Room)),
        ),
        (
            "headroom at the trigger",
            measured_account("eclaude", 97),
            false,
            &[],
            None,
            &inert,
            MarkKey::Reached(MarkKind::Headroom),
            Some((AccountState::AtTrigger, Seat::NoRoom)),
        ),
        (
            "provider refused the account read",
            measured_account("eclaude", 10),
            true,
            &[],
            None,
            &inert,
            MarkKey::Unmeasured(MarkKind::Headroom),
            Some((AccountState::Unreadable, Seat::Unread)),
        ),
        (
            "nothing measured the account",
            nothing_measured,
            false,
            &[],
            None,
            &inert,
            MarkKey::Unmeasured(MarkKind::Headroom),
            Some((AccountState::Unmeasured, Seat::Unmeasured)),
        ),
        (
            "no row names the account",
            measured_account("bclaude", 10),
            false,
            &[],
            None,
            &inert,
            MarkKey::Unmeasured(MarkKind::Headroom),
            Some((AccountState::Unmeasured, Seat::Unmeasured)),
        ),
        (
            "memory mark over an account the provider refused",
            measured_account("eclaude", 10),
            true,
            &[("ORCH_OVERSEER_MEMORY_PCT", "80")],
            None,
            &capped,
            MarkKey::Reached(MarkKind::Memory),
            Some((AccountState::Unreadable, Seat::Unread)),
        ),
        (
            "context due",
            measured_account("eclaude", 10),
            false,
            &[],
            Some("650000:1000000"),
            &inert,
            MarkKey::Reached(MarkKind::Context),
            None,
        ),
    ];
    for (case, account, refused, extra, context, memory, key, own) in rows {
        let mut world = MarksWorld::new();
        world.plant(refused.then_some("vm"), &[account]);
        world.write_fleet(&world.dir("eclaude"));
        if refused {
            let answers = world.path().join("lane-host.json");
            let mut map: Value = serde_json::from_slice(&std::fs::read(&answers).unwrap()).unwrap();
            map["vm accounts"] = json!({"exit": 1, "stderr": "lane-host-fixture: refused\n"});
            std::fs::write(&answers, map.to_string()).unwrap();
        }
        let marks = judged(&world, extra, context, memory);
        assert_eq!((marks.key, marks.own), (key, own), "{case}");
    }
}

// ---------------------------------------------------------------------------
// The watch a start launches over a released loop's record.
// ---------------------------------------------------------------------------

/// A released repeat loop that died without its trap leaves a claim record
/// naming a dead pid and no `start=`. The start's watch step reads that
/// record gone, launches `watch run`, which takes the record over with one
/// `watch-taken-over` line naming `start=none`, claims under its own
/// identity, and the start confirms with the job discharged by that claim.
#[test]
fn a_stale_start_less_claim_is_taken_over_by_the_starts_watch_with_one_line() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (bin, env) = watch_world(runner.state_dir());
    runner.tools = Some(bin);
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    let paths = orch_runtime::watch::claim::Paths::of(&state).unwrap();
    std::fs::write(
        &paths.pid,
        format!(
            "pid={GONE_PID}\nstate={}\npane=%1\norigin=hand\nscript=/w/oversee-watch\ncwd=/w\n",
            paths.state.display()
        ),
    )
    .unwrap();
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let report = effect_report(&runner.op_fleet_env(
        &json!({
            "op": "start-controller",
            "controller": pending(runner.state_dir()),
            "watch": watch_words(&state),
        }),
        &env,
    ));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let claim = orch_runtime::watch::claim::read(&paths)
        .unwrap()
        .expect("the runtime's claim replaced the released record");
    assert!(
        claim.start.is_some(),
        "the claim names an identity: {claim:?}"
    );
    // The watch claims before it opens its log, so the log is read once it
    // has ended.
    stop_live_watch(&runner, &state);
    let lines: Vec<String> = std::fs::read_to_string(&paths.log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        lines.first().map(String::as_str),
        Some(format!("EVENT watch-taken-over pid={GONE_PID} start=none reason=gone").as_str()),
        "{lines:?}"
    );
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.starts_with("EVENT watch-taken-over "))
            .count(),
        1,
        "one takeover line: {lines:?}"
    );
    let intent = runner.fleet()["intents"][0].clone();
    assert_eq!(discharged_by(&intent, "watch-claimed").len(), 1, "{intent}");
}

// ---------------------------------------------------------------------------
// The workflow's launch: the runtime's `successor` verb, its answer through
// the real `start-controller` and `request-transfer`.
// ---------------------------------------------------------------------------

/// A running controller the row owns: on SIGTERM it copies the fleet state
/// at `fleet` to `snapshot`, so a row reads what the record said when the
/// controller was stopped, then exits.
struct Stopped(std::process::Child);

impl Stopped {
    fn start(fleet: &Path, snapshot: &Path) -> Stopped {
        let script = format!(
            "trap 'cp -- \"{}\" \"{}\"; exit 0' TERM; while :; do sleep 0.1; done",
            fleet.display(),
            snapshot.display()
        );
        Stopped(
            std::process::Command::new("bash")
                .args(["-c", &script])
                .spawn()
                .expect("bash"),
        )
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The launch's world on the runner's server: the watch world's `bin` and
/// environment, the checkout the launch runs from, the accounts `rows`
/// planted for the walk's judge, and the work directory the launch starts
/// in. Returns the scripts directory, `bin`, the environment and the work
/// directory.
fn walk_world(
    runner: &Runner,
    rows: &[Value],
) -> (
    std::path::PathBuf,
    std::path::PathBuf,
    Vec<(String, String)>,
    std::path::PathBuf,
) {
    walk_world_on(runner, None, rows)
}

/// [`walk_world`] with the provider `host` named, its rows the ones
/// measured through `host`.
fn walk_world_on(
    runner: &Runner,
    host: Option<&str>,
    rows: &[Value],
) -> (
    std::path::PathBuf,
    std::path::PathBuf,
    Vec<(String, String)>,
    std::path::PathBuf,
) {
    let (bin, mut env) = watch_world(runner.state_dir());
    let work = runner.state_dir().join("work");
    std::fs::create_dir(&work).unwrap();
    github_skill_under(&work);
    // A controller a row starts with `pending(&work)` names it its account.
    plant_credential(&work);
    let unplanted = runner.state_dir().join("unplanted");
    std::fs::create_dir(&unplanted).unwrap();
    let scripts = launcher_checkout(runner, &bin, &mut env, &unplanted, "claude");
    env.extend(plant_accounts(
        &runner.state_dir().join("accounts"),
        &runner.state_dir().join("watch-state"),
        host,
        rows,
        now_secs(),
    ));
    env.push((
        "AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR".to_owned(),
        "0".to_owned(),
    ));
    (scripts, bin, env, work)
}

/// The directory `walk_world` planted the account `alias` at.
fn planted(runner: &Runner, alias: &str) -> String {
    runner
        .state_dir()
        .join("accounts/home")
        .join(format!(".{alias}"))
        .display()
        .to_string()
}

/// The controller record a succession replaces: `pid` running on the
/// account `alias` in `work`, under `permission` with `words`.
fn recorded_on(
    runner: &Runner,
    server: &Server,
    pid: u32,
    alias: &str,
    work: &Path,
    permission: &str,
    words: &[&str],
) -> Value {
    let mut record = overseer_record(pid, &start_of(pid), server, work);
    record["account"] = json!(planted(runner, alias));
    record["home"] = json!(planted(runner, alias));
    record["permission"] = json!(permission);
    record["extra_args"] = json!(words);
    let mut fleet = runner.fleet();
    fleet["controller"] = record.clone();
    runner.write_fleet(&fleet);
    record
}

fn intents(runner: &Runner) -> usize {
    runner.fleet()["intents"].as_array().map_or(0, Vec::len)
}

/// The workflow asks the runtime's walk and hands its answer to the real
/// `start-controller`: with the first entry's only account walled, that
/// entry is passed over by name and the overseer opens on the second
/// entry's account with the walk's model and the settings' posture
/// recorded; with that walled entry alone, the walk answers `none` with its
/// counts and no successor, so no request is composed and no window, intent
/// or record is made.
#[test]
fn a_first_launch_opens_on_the_walks_choice_past_a_walled_entry_and_a_walk_choosing_none_opens_nothing()
 {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let mut walled = measured_account("xcodex", 99);
    walled["harness"] = json!("codex");
    let (scripts, bin, env, work) = walk_world(&runner, &[walled, measured_account("aclaude", 5)]);
    let launch = |preference: &str| {
        workflow_launch(
            &runner,
            &scripts,
            &bin,
            &env,
            &work,
            "claude",
            "fable",
            &stub("stub-confirm"),
        )
        .env("AGENT_RUNTIME_CONTROLLER_PREFERENCE", preference)
        .run()
    };
    let none = launch("codex:gpt-6.1-sol:high");
    let chosen = none.chosen();
    let walk = &chosen["result"]["walk"];
    assert_eq!(walk["answer"], "none", "{chosen}");
    assert_eq!(
        (&walk["entries"], &walk["walled"], &walk["unmeasured"]),
        (&json!(1), &json!(1), &json!(0)),
        "{walk}"
    );
    assert!(chosen["result"]["successor"].is_null(), "{chosen}");
    assert!(none.op.is_none(), "no request where the walk chose none");
    assert_eq!(server.panes().len(), 1, "nothing opened");
    assert_eq!(intents(&runner), 0, "no intent: {}", runner.fleet());
    assert!(runner.fleet().get("controller").is_none(), "no record");

    let opened = launch("codex:gpt-6.1-sol:high,claude:fable:high");
    let chosen = opened.chosen();
    let skipped = &chosen["result"]["walk"]["skipped"][0];
    assert_eq!(skipped["entry"], "codex:gpt-6.1-sol:high", "{chosen}");
    assert_eq!(skipped["reason"], "walled", "{chosen}");
    assert_eq!(skipped["lane"], planted(&runner, "xcodex"), "{chosen}");
    let started = opened.started();
    assert_eq!(
        started["outcome"],
        "confirmed",
        "{started}\n{}",
        stderr(opened.op())
    );
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["generation"], 1, "{overseer}");
    assert_eq!(overseer["harness"], "claude", "{overseer}");
    assert_eq!(
        overseer["account"],
        planted(&runner, "aclaude"),
        "{overseer}"
    );
    assert_eq!(overseer["model"], "fable", "{overseer}");
    assert_eq!(overseer["permission"], "bypass", "{overseer}");
    assert_eq!(overseer["pane"], runner_pane(&server), "{overseer}");
    // The publication seats the controller on its account, its harness the
    // one it published, read as every fleet's pick reads seats.
    let account_state = env
        .iter()
        .find(|(key, _)| key == "AGENT_RUNTIME_ACCOUNT_STATE_DIR")
        .map(|(_, dir)| std::path::PathBuf::from(dir))
        .expect("the world names the account records' root");
    let seats = agent_runtime::group::seats(
        &account_state,
        Some(
            &runner
                .state_dir()
                .join(agent_runtime::record::FLEET_FILE_NAME),
        ),
        &agent_runtime::process::still_runs,
    )
    .unwrap();
    assert_eq!(
        seats.own,
        Some((
            agent_runtime::accounts::wall::canon(&planted(&runner, "aclaude")),
            true
        )),
        "{overseer}"
    );
    stop_live_watch(
        &runner,
        &runner
            .state_dir()
            .join(agent_runtime::record::FLEET_FILE_NAME),
    );
}

/// The workflow, named the live recorded controller, asks the runtime for
/// the successor and hands it to the real `request-transfer`: when the
/// predecessor is signalled the intent already records the successor's
/// runner by its process identity; the successor is published on the
/// account the walk chose, launched with the predecessor's own permission
/// words and no bypass word, and its record carries that posture on.
#[test]
fn a_named_predecessor_is_succeeded_on_the_walks_choice_with_its_posture_once_the_successor_stands_recorded()
 {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (scripts, bin, env, work) = walk_world(
        &runner,
        &[
            measured_account("eclaude", 50),
            measured_account("bclaude", 5),
        ],
    );
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    let snapshot = runner.state_dir().join("at-stop.json");
    let predecessor = Stopped::start(&state, &snapshot);
    let words = ["--permission-mode", "dontAsk"];
    recorded_on(
        &runner,
        &server,
        predecessor.pid(),
        "eclaude",
        &work,
        "native",
        &words,
    );
    let out = workflow_launch(
        &runner,
        &scripts,
        &bin,
        &env,
        &work,
        "claude",
        "fable",
        &stub("stub-record"),
    )
    .predecessor("%99")
    .run();
    let op = out.op();
    assert!(op.status.success(), "{}", stderr(op));
    assert_eq!(
        reply(op)["result"]["effect"]["started"],
        "transfer-started",
        "{}",
        reply(op)
    );
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    let at_stop: Value = serde_json::from_str(
        &std::fs::read_to_string(&snapshot)
            .unwrap_or_else(|e| panic!("the predecessor was stopped by its signal: {e} {intent}")),
    )
    .unwrap();
    let at_stop_intent = &at_stop["intents"][0];
    let runner_pid = json!(server.pane_pid(&runner_pane(&server)));
    assert_eq!(
        at_stop_intent["phase"]["identity"]["pid"], runner_pid,
        "the successor's runner was recorded by its identity before the stop: {at_stop}"
    );
    assert!(
        at_stop_intent["obligations"]["standing"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["kind"] == "process" && o["role"] == "runner" && o["pid"] == runner_pid),
        "the runner stands in the intent's set at the stop: {at_stop}"
    );
    assert_eq!(
        at_stop["controller"]["pending"]["account"],
        planted(&runner, "bclaude"),
        "{at_stop}"
    );
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert!(!live(predecessor.pid()), "the predecessor was retired");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["generation"], 4, "{overseer}");
    assert_eq!(
        overseer["account"],
        planted(&runner, "bclaude"),
        "{overseer}"
    );
    assert_eq!(overseer["permission"], "native", "{overseer}");
    assert_eq!(overseer["extra_args"], json!(words), "{overseer}");
    let argv = argv_of(&launch_record(&work));
    assert!(
        argv.windows(2).any(|w| w == words),
        "the predecessor's words reach the successor: {argv:?}"
    );
    assert!(
        !argv.iter().any(|a| a == "--dangerously-skip-permissions"),
        "no bypass word under a native posture: {argv:?}"
    );
}

/// The hook's model-switch recovery relaunches the model and account the
/// published record names, so a record naming the predecessor's would
/// relaunch its model on the account it spent. The predecessor holds its
/// own pane on the fleet server, its record carrying the line a released
/// launch wrote for it, planted as `main` wrote it; the successor's record
/// names what it was launched with and no display line, and the real hook's
/// recovery reopens that.
#[test]
fn a_succession_publishes_the_successor_it_launched_and_a_model_switch_recovers_it() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (scripts, bin, env, work) = walk_world(
        &runner,
        &[
            measured_account("eclaude", 50),
            measured_account("bclaude", 5),
        ],
    );
    let pane = server.open_window(
        "overseer",
        &work,
        "trap 'exit 0' TERM; while :; do sleep 0.1; done",
    );
    let pid = server.pane_pid(&pane);
    let window = tmux(
        &server.socket,
        &["display-message", "-p", "-t", &pane, "#{window_id}"],
    );
    let spent = planted(&runner, "eclaude");
    let released = format!(
        "CLAUDE_CONFIG_DIR={spent} claude -n overseer --model opus --effort low \
         --dangerously-skip-permissions 'Read .agents/skills/orch/SKILL.md and follow \
         .agents/skills/orch/workflows/oversee-takeover.md with the overseer handoff at \
         tmp/handoffs/OVERSEER-HANDOFF.md'"
    );
    let mut record = recorded_on(&runner, &server, pid, "eclaude", &work, "bypass", &[]);
    record["pane"] = json!(pane);
    record["window"] = json!(String::from_utf8_lossy(&window.stdout).trim());
    record["effort"] = json!("low");
    record["launch_line"] = json!(released);
    let mut fleet = runner.fleet();
    fleet["controller"] = record;
    runner.write_fleet(&fleet);
    let launch = workflow_launch(
        &runner,
        &scripts,
        &bin,
        &env,
        &work,
        "claude",
        "fable",
        &stub("stub-confirm"),
    )
    .predecessor(&pane);
    let out = launch.run();
    let op = out.op();
    assert!(op.status.success(), "{}", stderr(op));
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert!(!live(pid), "the predecessor was retired");
    let overseer = runner.fleet()["controller"].clone();
    let chosen = planted(&runner, "bclaude");
    assert_eq!(overseer["account"], chosen, "{overseer}");
    assert_eq!(
        overseer["model"], "fable",
        "the successor's model: {overseer}"
    );
    assert_eq!(
        overseer["effort"], "high",
        "the successor's effort: {overseer}"
    );
    assert_eq!(overseer["permission"], "bypass", "{overseer}");
    assert_eq!(
        overseer["launch_line"],
        Value::Null,
        "the predecessor's released line is dropped with its session: {overseer}"
    );
    let home = Path::new(overseer["home"].as_str().unwrap()).to_owned();
    let generation = overseer["generation"].as_u64().unwrap();
    let (hook, check) = model_switch(&runner, &launch.env, &home, &work, &overseer);
    assert_eq!(
        check["outcome"],
        "switched",
        "{check}\n{}\n{}",
        String::from_utf8_lossy(&hook.stdout),
        stderr(&hook)
    );
    assert_eq!(
        stderr(&hook).lines().next().unwrap_or_default(),
        MODEL_SWITCHED,
        "the successor's notice: {}",
        stderr(&hook)
    );
    recovered(&runner, &work, generation, "fable", &json!(chosen));
}

/// Named another pane than the recorded one, the transfer is refused before
/// anything is written, its key read on the first `orch-runtime: ` line
/// after the settings notice that stands ahead of it; named the recorded
/// pane whose process has ended, the transfer fails `predecessor-not-live`
/// before any window opens, the pending put back.
#[test]
fn a_predecessor_that_is_not_the_live_recorded_controller_is_refused_with_nothing_opened() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (scripts, bin, env, work) = walk_world(&runner, &[measured_account("bclaude", 5)]);
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    // A settings notice ahead of the refusal: the state directory's private
    // settings file carries an account key in a form only a shell reads (a
    // user's tilde), which the runtime passes over with a notice on stderr
    // before any verb answers, read through a wrapper that keeps the private
    // file.
    std::fs::write(
        runner.state_dir().join(".env.local"),
        "AGENT_RUNTIME_ACCOUNT_DIRS=~orch-no-such-user/accounts\n",
    )
    .unwrap();
    let private = runner.state_dir().join("orch-runtime-private");
    write_executable(
        &private,
        format!("#!/bin/bash\nexec \"{}\" \"$@\"\n", binary().display()),
    );
    let launch = |pane: &str| {
        workflow_launch(
            &runner,
            &scripts,
            &bin,
            &env,
            &work,
            "claude",
            "fable",
            &stub("stub-confirm"),
        )
        .predecessor(pane)
        .wrapper(&private)
        .run()
    };
    let running = Stopped::start(&state, &runner.state_dir().join("unused.json"));
    let before = recorded_on(
        &runner,
        &server,
        running.pid(),
        "bclaude",
        &work,
        "bypass",
        &[],
    );
    let other = launch("%98");
    assert!(
        stderr(other.op()).starts_with("settings-skipped "),
        "the notice stands ahead of the refusal: {}",
        stderr(other.op())
    );
    assert_eq!(
        refusal_key(other.op()),
        "overseer-changed",
        "{}",
        stderr(other.op())
    );
    assert_eq!(intents(&runner), 0, "nothing written: {}", runner.fleet());
    assert_eq!(runner.fleet()["controller"], before);
    assert!(live(running.pid()));

    let ended = Stopped::start(&state, &runner.state_dir().join("unused.json"));
    let gone = ended.pid();
    let before = recorded_on(&runner, &server, gone, "bclaude", &work, "bypass", &[]);
    drop(ended);
    let dead = launch("%99");
    let op = dead.op();
    assert_eq!(op.status.code(), Some(3), "{}", stderr(op));
    assert_eq!(
        dead.settled()["observation"]["note"],
        "predecessor-not-live",
        "{}",
        reply(op)
    );
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(
        intent["observation"]["note"], "predecessor-not-live",
        "{intent}"
    );
    assert_eq!(server.panes().len(), 1, "nothing opened");
    assert_eq!(
        runner.fleet()["controller"],
        before,
        "the pending is put back"
    );
}

/// The successor's harness never draws its composer within the launch's
/// bound: the transfer fails before retirement, the runner's window is
/// closed, the predecessor keeps running and the record is as it stood. The
/// outcome carries the unjudged screen it last read and the runner's session
/// id, so a screen no rule knows arrives with its evidence.
#[test]
fn a_successor_that_never_comes_up_leaves_the_predecessor_running_and_its_record_put_back() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (scripts, bin, mut env, work) = walk_world(&runner, &[measured_account("bclaude", 5)]);
    env.extend(drawn_gate(&runner, &bin, "starting up, no composer yet"));
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    let running = Stopped::start(&state, &runner.state_dir().join("unused.json"));
    let before = recorded_on(
        &runner,
        &server,
        running.pid(),
        "bclaude",
        &work,
        "bypass",
        &[],
    );
    let out = workflow_launch(
        &runner,
        &scripts,
        &bin,
        &env,
        &work,
        "claude",
        "fable",
        &stub("stub-unconfirmed"),
    )
    .predecessor("%99")
    .wait_secs(1)
    .run();
    let op = out.op();
    assert_eq!(op.status.code(), Some(3), "{}", stderr(op));
    assert_eq!(
        out.settled()["observation"]["note"],
        "successor-not-ready",
        "{}",
        reply(op)
    );
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(
        intent["observation"]["note"], "successor-not-ready",
        "{intent}"
    );
    assert_eq!(intent["observation"]["retired"], false, "{intent}");
    assert_eq!(
        intent["observation"]["state"],
        json!({"state": "unjudged", "cause": "no-marker"}),
        "{intent}"
    );
    let screen = intent["observation"]["screen_tail"]
        .as_array()
        .expect("the screen read");
    assert_eq!(
        screen.last().and_then(Value::as_str).map(str::trim_end),
        Some("starting up, no composer yet"),
        "the stub's last row: {intent}"
    );
    let launched = intent["phase"]["session_id"]
        .as_str()
        .expect("the fixed session id");
    assert_eq!(intent["observation"]["session_id"], launched, "{intent}");
    assert!(live(running.pid()), "the predecessor keeps running");
    assert_eq!(server.panes().len(), 1, "the runner's window is closed");
    let mut record = runner.fleet()["controller"].clone();
    let unproved = record.as_object_mut().unwrap().remove("unproved");
    assert_eq!(record, before, "the record as it stood");
    assert_eq!(
        unstamped(unproved),
        Some(json!([{
            "account": out.chosen()["result"]["successor"]["account"],
            "note": "successor-not-ready",
            "cause": null,
        }])),
        "the attempt's account unproved"
    );
}

/// A Copilot successor that stays up on a screen no rule knows fails
/// `successor-not-ready` with the id of the session it opened and the
/// screen it last drew in its outcome.
#[test]
fn a_copilot_successor_not_ready_records_the_session_it_opened() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-record");
    runner.verify = Some(1);
    runner.init_fleet();
    let seat = dir.path().join("copilot-home");
    std::fs::create_dir_all(&seat).unwrap();
    copilot_gate_passed(&mut runner, &seat);
    gated_on_drawn(&mut runner, "copilot starting, no composer");
    // Opens its session under the `--session-id` its launch fixed as
    // Copilot CLI does, a workspace.yaml under the home's session-state,
    // then stands on a screen with no composer.
    let copilot_bin = dir.path().join("stub-bin").join("copilot");
    std::fs::create_dir_all(copilot_bin.parent().unwrap()).unwrap();
    std::fs::write(
        &copilot_bin,
        "#!/bin/bash\n\
         [ \"$1\" = --headless ] && exit 1\n\
         [ \"$1\" != --no-auto-update ] || shift\n\
         [ \"$1\" = --help ] && { echo '  --session-id <id>'; exit 0; }\n\
         [ \"$1\" = help ] && exit 0\n\
         while [ $# -gt 0 ]; do [ \"$1\" = --session-id ] && id=$2; shift; done\n\
         s=\"$COPILOT_HOME/session-state/$id\"\n\
         mkdir -p \"$s\"\n\
         printf 'id: %s\\ncwd: %s\\n' \"$id\" \"$PWD\" > \"$s/workspace.yaml\"\n\
         printf 'copilot starting, no composer\\n'\n\
         while IFS= read -r _line; do :; done\n",
    )
    .unwrap();
    std::fs::set_permissions(&copilot_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let mut copilot = pending(runner.state_dir());
    copilot["harness"] = json!("copilot");
    copilot["account"] = json!(seat.display().to_string());
    copilot["home"] = json!(seat.display().to_string());
    copilot["model"] = json!("claude-opus-5.5");
    copilot["permission"] = json!("bypass");
    copilot["extra_args"] = json!([]);
    let mut fleet = runner.fleet();
    fleet["controller"]["pending"] = copilot.clone();
    runner.write_fleet(&fleet);
    let mut request = transfer_request(&server, runner.state_dir());
    request["expected"]["pending"] = copilot.clone();
    request["successor"] = copilot;
    let binaries = format!(
        "claude={},copilot={}",
        stub("stub-record").display(),
        copilot_bin.display()
    );
    runner.transfer_started_env(&request, &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)]);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    let observation = &intent["observation"];
    assert_eq!(observation["note"], "successor-not-ready", "{intent}");
    assert_eq!(observation["fallback"], "no-start-record", "{intent}");
    assert_eq!(
        observation["state"],
        json!({"state": "unjudged", "cause": "no-marker"}),
        "{intent}"
    );
    let session = observation["session_id"].as_str().expect("the session id");
    assert!(
        seat.join("session-state")
            .join(session)
            .join("workspace.yaml")
            .is_file(),
        "the session it opened: {intent}"
    );
    let screen = observation["screen_tail"]
        .as_array()
        .expect("the screen read");
    assert_eq!(
        screen.last().and_then(Value::as_str).map(str::trim_end),
        Some("copilot starting, no composer"),
        "the stub's last row: {intent}"
    );
    assert!(live(predecessor.pid()), "abandoned before retirement");
}

fn pi_transfer(with_rows_dir: bool) -> (Value, Value, tempfile::TempDir, Owned) {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    if with_rows_dir {
        std::fs::create_dir_all(runner.state_dir().join("tmp/lane-mail/overseer")).unwrap();
    }
    let seat = dir.path().join("seat");
    let pi_home = dir.path().join("pi-home");
    plant_credential(&seat);
    pi_root_marked(&pi_home);
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let mut pi = pending(runner.state_dir());
    pi["harness"] = json!("pi");
    pi["home"] = json!(pi_home.display().to_string());
    pi["account"] = json!(seat.display().to_string());
    pi["model"] = json!("pi-claude/claude-fable-5-1");
    pi["permission"] = json!("native");
    pi["extra_args"] = json!([]);
    let mut fleet = runner.fleet();
    fleet["controller"]["pending"] = pi.clone();
    runner.write_fleet(&fleet);
    let mut request = transfer_request(&server, runner.state_dir());
    request["expected"]["pending"] = pi.clone();
    request["successor"] = pi;
    let binaries = format!(
        "claude={},pi={}",
        stub("stub-confirm").display(),
        fixtures().join("stub-unknown-screen/pi").display()
    );
    runner.transfer_started_env(&request, &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)]);
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    (intent, runner.fleet(), dir, predecessor)
}

#[test]
fn ken6137_a_pi_successor_whose_screen_no_rule_knows_reads_ready_by_its_start_row() {
    let (intent, fleet, _dir, predecessor) = pi_transfer(true);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert!(intent["observation"]["fallback"].is_null(), "{intent}");
    assert_eq!(
        intent["observation"]["paste_screen"]["state"]["state"], "unjudged",
        "{intent}"
    );
    assert_eq!(
        fleet["controller"]["session_id"], "0199c003-0000-7000-8000-000000000001",
        "the session id from the Pi stub's start row: {fleet}"
    );
    assert!(!live(predecessor.pid()), "the predecessor is retired");
}

#[test]
fn ken6137_a_pi_successor_with_no_rows_dir_takes_the_screen_fallback() {
    let (intent, _fleet, _dir, predecessor) = pi_transfer(false);
    let observation = &intent["observation"];
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(observation["note"], "successor-not-ready", "{intent}");
    assert_eq!(
        observation["fallback"], "start-rows-unavailable",
        "{intent}"
    );
    assert_eq!(observation["state"]["state"], "unjudged", "{intent}");
    assert!(live(predecessor.pid()), "the predecessor keeps running");
}

#[test]
fn ken6137_a_pi_reconcile_checks_the_billed_seat_before_delivering() {
    for same_seat in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.verify = Some(2);
        runner.init_fleet();
        let root = runner.state_dir();
        let home = root.join("pi-home");
        let seat = root.join("seat");
        let other = root.join("other-seat");
        for path in [&home, &seat, &other, &root.join("tmp/lane-mail/overseer")] {
            std::fs::create_dir_all(path).unwrap();
        }
        let program = fixtures().join("stub-unknown-screen/pi");
        let prior = server.open_kept_dead("predecessor", root);
        let since = now_ms();
        let billed = if same_seat { &seat } else { &other };
        let pane = server.open_window(
            "successor",
            root,
            &format!(
                "exec env PI_CODING_AGENT_DIR='{}' CLAUDE_CONFIG_DIR='{}' '{}'",
                home.display(),
                billed.display(),
                program.display(),
            ),
        );
        // The stub draws after its start row stands.
        await_drawn(&server, &pane, "stub frame 9.9");
        let identity = await_named(&server, &pane, "pi");
        let brief = root.join("brief");
        std::fs::write(&brief, "HANDOFF\n").unwrap();
        let mut opened = phase("window-opened", &server, &pane, since, Some(&brief));
        opened["home"] = json!(home);
        let mut fleet = runner.fleet();
        fleet["controller"] = record_on(&server, root, &prior, None);
        let mut proposed = pending(root);
        proposed["harness"] = json!("pi");
        proposed["model"] = json!("pi-claude/claude-fable-5-1");
        proposed["home"] = json!(home);
        proposed["account"] = json!(seat);
        fleet["controller"]["pending"] = proposed;
        let mut intent = transfer_intent(Some(opened), None);
        intent["cause"] = json!("dead");
        intent["obligations"] = json!({
            "standing": [
                transfer_marker(intent.get("phase")),
                {"kind": "pane", "pane": pane, "server": server.pid, "server_start": server.start, "role": "runner"},
                {"kind": "process", "pid": identity.pid, "start": identity.start, "role": "runner"},
            ],
            "discharged": [{"obligation": {"kind": "receipt"}, "by": "receipt-read", "role": "runner"}],
        });
        fleet["intents"] = json!([intent]);
        runner.write_fleet(&fleet);
        runner.env.push((
            "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
            format!("pi={}", program.display()),
        ));
        // The reconcile reads the brief's answer once, after its submit, so
        // the submit returns once the stub has written that answer.
        let tools = dir.path().join("answered-submit");
        std::fs::create_dir(&tools).unwrap();
        write_executable(
            &tools.join("tmux"),
            format!(
                "#!/bin/bash\n'{}' \"$@\" || exit\ncase \" $* \" in\n  *' send-keys '*' Enter ')\n    until grep -rqs '\"stopReason\":\"stop\"' '{}'; do sleep 0.02; done ;;\nesac\n",
                which_tmux(),
                home.join("sessions").display(),
            ),
        );
        runner.tools = Some(tools);
        let report = runner.reconcile_one();
        let observation = &report["intent"]["observation"];
        if same_seat {
            assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
            assert_eq!(
                observation["paste_screen"]["state"]["state"], "unjudged",
                "{report}"
            );
            assert_eq!(runner.fleet()["controller"]["account"], json!(seat));
        } else {
            assert_eq!(report["intent"]["outcome"], "failed", "{report}");
            assert_eq!(observation["note"], "successor-wrong-account", "{report}");
            assert_eq!(observation["found"], json!(other), "{report}");
            assert!(
                !home.join("sessions").exists(),
                "the stub received no brief"
            );
        }
    }
}

/// A successor whose harness stands on a dialog at the end of the launch's
/// bound fails before retirement: the predecessor keeps running and the
/// runner's window is closed. A named first-run question fails
/// `successor-asking` with its `step` and the account, the record standing
/// as it was, since the question is a step in the account and not its
/// failure. A dialog no recorded drawing names gives no step: it fails
/// `successor-not-ready` with the screen it read and marks the account
/// unproved, so the next walk moves on.
#[test]
fn a_successor_on_a_dialog_ends_the_wait_naming_its_first_run_step_or_marking_the_account() {
    // the stub's screen, the last line it draws, the note, the step it names
    let rows = [
        (
            "stub-first-run",
            "Esc to cancel",
            "successor-asking",
            Some("folder-trust"),
        ),
        (
            "stub-autocompact",
            "esc to close",
            "successor-asking",
            Some("autocompact-default"),
        ),
        (
            "stub-unnamed-dialog",
            "Esc to cancel",
            "successor-not-ready",
            None,
        ),
    ];
    for (screen, drawn, note, step) in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        if screen == "stub-autocompact" {
            let size = tmux(
                &server.socket,
                &["set-option", "-t", "fleet", "default-size", "120x50"],
            );
            assert!(size.status.success(), "{size:?}");
        }
        let runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let (scripts, bin, mut env, work) = walk_world(&runner, &[measured_account("bclaude", 5)]);
        let state = runner
            .state_dir()
            .join(agent_runtime::record::FLEET_FILE_NAME);
        let running = Stopped::start(&state, &runner.state_dir().join("unused.json"));
        let before = recorded_on(
            &runner,
            &server,
            running.pid(),
            "bclaude",
            &work,
            "bypass",
            &[],
        );
        let tools = dir.path().join("refuse-startup-cleanup");
        std::fs::create_dir(&tools).unwrap();
        std::os::unix::fs::symlink("kill", tools.join("kill")).unwrap();
        env.extend(drawn_gate(&runner, &tools, drawn));
        let path = std::env::join_paths(
            std::iter::once(tools).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let program_path = stub(screen);
        let out = workflow_launch(
            &runner,
            &scripts,
            &bin,
            &env,
            &work,
            "claude",
            "fable",
            &program_path,
        )
        .predecessor("%99")
        .env("PATH", path.to_str().unwrap())
        .wait_secs(1)
        .run_with_effect_exit(false);
        let held = runner.wait_intent_settled("request-transfer:", SETTLE);
        assert_eq!(held["outcome"], "unconfirmed", "{screen}: {held}");
        assert!(
            held["observation"]["cleanup"]["cause"].is_string(),
            "{held}"
        );
        let pane = held["phase"]["pane"].as_str().unwrap();
        if screen == "stub-autocompact" {
            let width = tmux(
                &server.socket,
                &["display-message", "-p", "-t", pane, "#{pane_width}"],
            );
            assert!(width.status.success(), "{width:?}");
            assert_eq!(width.stdout, b"120\n");
            let mut key = program(agent_runtime());
            runner.apply_env(&mut key);
            let answer = key
                .args(["deliver", "--harness", "claude", "--program"])
                .arg(&program_path)
                .arg("--socket")
                .arg(&server.socket)
                .args([
                    "--server-pid",
                    &server.pid.to_string(),
                    "--server-start",
                    &server.start.to_string(),
                    "--pane",
                    pane,
                ])
                .arg("--cwd")
                .arg(&work)
                .args(["--key", "Enter"])
                .output()
                .unwrap();
            let response = reply(&answer);
            assert_eq!(response["refusal"]["key"], "deliver-refused", "{response}");
            assert_eq!(answer.status.code(), Some(1), "{response}");
            assert!(
                response["refusal"]["fields"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(["dialog", "autocompact-default"])),
                "{response}"
            );
            // The successor is still waiting for cleanup. Neither the
            // transfer nor explicit key delivery should precede the probe.
            let probe = "CHOOSER_INPUT_PROBE";
            let send = tmux(&server.socket, &["send-keys", "-t", pane, "-l", probe]);
            assert!(send.status.success(), "{send:?}");
            let input = work.join(".stub-autocompact-input");
            let mut received = Vec::new();
            wait_until("the chooser reads the probe", SETTLE, || {
                received = std::fs::read(&input).unwrap();
                received.ends_with(probe.as_bytes())
            });
            assert_eq!(
                received,
                probe.as_bytes(),
                "the chooser received extra input"
            );
        }
        let (sibling, sibling_pid) = split_sleep_sibling(&server, pane);
        let intent = runner.reconcile_one()["intent"].clone();
        assert_eq!(intent["outcome"], "failed", "{screen}: {intent}");
        let fields: &[&str] = if step.is_some() {
            &["note", "step", "account"]
        } else {
            &["note", "state", "process", "screen_tail", "session_id"]
        };
        for field in fields {
            assert!(!held["observation"][field].is_null(), "{field}: {held}");
            assert_eq!(
                intent["observation"][field], held["observation"][field],
                "{field}: {intent}"
            );
        }
        assert!(intent["observation"]["cleanup"].is_null(), "{intent}");
        let observation = &intent["observation"];
        assert_eq!(observation["note"], note, "{screen}: {intent}");
        assert_eq!(observation["retired"], false, "{screen}: {intent}");
        assert!(
            live(running.pid()),
            "{screen}: the predecessor keeps running"
        );
        assert!(!server.panes().iter().any(|id| id == pane));
        assert!(server.panes().contains(&sibling));
        assert!(live(sibling_pid));
        let account = &out.chosen()["result"]["successor"]["account"];
        let controller = runner.fleet()["controller"].clone();
        match step {
            Some(step) => {
                assert_eq!(observation["step"], step, "{screen}: {intent}");
                assert_eq!(&observation["account"], account, "{screen}: {intent}");
                assert_eq!(
                    controller, before,
                    "{screen}: the record as it stood, no account unproved"
                );
            }
            None => {
                assert_eq!(observation["step"], Value::Null, "{screen}: {intent}");
                assert_eq!(
                    observation["state"],
                    json!({"state": "asking", "dialog": "other"}),
                    "{screen}: {intent}"
                );
                let marked: Vec<&Value> = controller["unproved"]
                    .as_array()
                    .map(|entries| entries.iter().map(|e| &e["account"]).collect())
                    .unwrap_or_default();
                assert_eq!(marked, vec![account], "{screen}: {controller}");
            }
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-first-run");
    runner.verify = Some(30);
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let started = runner.transfer_started(&transfer_request(&server, runner.state_dir()));
    wait_until("the successor opened before readiness", SETTLE, || {
        runner.fleet()["intents"][0]["phase"]["phase"] == "window-opened"
    });
    let intent = runner.fleet()["intents"][0].clone();
    let pane = intent["phase"]["pane"].as_str().unwrap();
    await_drawn(&server, pane, "Esc to cancel");
    let job = started["owner"]["pid"].as_u64().unwrap() as u32;
    let _ = std::process::Command::new("kill")
        .args(["-KILL", "--", &format!("-{job}")])
        .status();
    wait_until("the original startup job ended", SETTLE, || !live(job));
    let (sibling, sibling_pid) = split_sleep_sibling(&server, pane);
    runner.verify = Some(1);
    let replay = runner.reconcile_one();
    let observation = &replay["intent"]["observation"];
    assert_eq!(replay["intent"]["outcome"], "failed", "{replay}");
    assert_eq!(observation["note"], "successor-asking", "{replay}");
    assert_eq!(observation["step"], "folder-trust", "{replay}");
    assert_eq!(
        observation["account"],
        json!(runner.state_dir()),
        "{replay}"
    );
    assert!(
        runner.fleet()["controller"]["unproved"].is_null(),
        "{replay}"
    );
    assert!(live(predecessor.pid()));
    assert!(!server.panes().iter().any(|id| id == pane));
    assert!(server.panes().contains(&sibling));
    assert!(live(sibling_pid));
}

/// The fleet's session the server does not hold fails the start
/// `tmux-session-missing`, naming it, before any window opens, and nothing
/// is published.
#[test]
fn a_start_into_a_tmux_session_the_server_lacks_fails_with_nothing_opened() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let report = effect_report(&runner.op_fleet_env(
        &json!({"op": "start-controller", "controller": pending(runner.state_dir())}),
        &[("AGENT_RUNTIME_TMUX_SESSION", "nosuch")],
    ));
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["note"], "tmux-session-missing",
        "{report}"
    );
    assert_eq!(
        report["intent"]["observation"]["fields"]["session"], "nosuch",
        "{report}"
    );
    assert_eq!(server.panes().len(), 1, "nothing opened");
    assert!(
        runner.fleet()["controller"].get("generation").is_none(),
        "nothing published: {}",
        runner.fleet()
    );
}

/// The fleet's tmux server is gone, as after a restart: a start on its
/// socket starts a server there as the fleet's own recorded job, a `setsid`
/// group where no user manager lingers and a unit of the manager's where
/// one does, makes the fleet's session in it and opens the controller
/// there. The server stands outside the caller's process group, so killing
/// that whole group once the start answered, as stopping the Jarvis
/// controller that ran it does, leaves the session standing. A server that
/// stands without the session still refuses
/// (`a_start_into_a_tmux_session_the_server_lacks_fails_with_nothing_opened`).
#[test]
fn a_start_with_the_fleet_server_gone_starts_one_that_outlives_its_caller() {
    use std::os::unix::process::CommandExt;
    for route in ["setsid", "systemd"] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        if route == "systemd" {
            let bin = dir.path().join("manager-bin");
            std::fs::create_dir_all(&bin).unwrap();
            for fake in ["systemd-run", "systemctl", "loginctl"] {
                write_executable(
                    &bin.join(fake),
                    std::fs::read_to_string(fixtures().join("cutover-fakes").join(fake)).unwrap(),
                );
            }
            runner.tools = Some(bin);
        }
        // The record of a controller whose session recorded its end, on the
        // fleet's socket: the server a start may start again is that one.
        let mut gone = pending(runner.state_dir());
        gone["server"] = json!("1");
        gone["server_start"] = json!(1);
        gone["server_socket"] = json!(server.socket.display().to_string());
        gone["pane"] = json!("%99");
        gone["generation"] = json!(4);
        gone["exit"] = json!({"run": {"generation": 4}});
        let mut fleet = runner.fleet();
        fleet["controller"] = gone;
        runner.write_fleet(&fleet);
        let killed = tmux(&server.socket, &["kill-server"]);
        assert!(killed.status.success(), "{route}: {}", stderr(&killed));
        wait_until("the fleet server ended", secs(10), || !live(server.pid));
        let request = runner.state_dir().join("request.json");
        std::fs::write(
            &request,
            json!({"op": "start-controller", "controller": pending(runner.state_dir())})
                .to_string(),
        )
        .unwrap();
        let answer = runner.state_dir().join("answer.json");
        let mut command = program("sh");
        runner.apply_env(&mut command);
        command
            .args(["-c", "\"$@\" > \"$ANSWER\"; exec sleep 300", "caller"])
            .arg(binary())
            .args(["--no-private-env", "--state-dir"])
            .arg(runner.state_dir())
            .args(["op", "--fleet", "--request"])
            .arg(&request)
            .env("ANSWER", &answer)
            .current_dir(runner.state_dir())
            .process_group(0);
        let caller = Owned(command.spawn().expect("the caller"));
        let reply = wait_reply(&answer, SETTLE, String::new);
        let report = &reply["result"]["effect"]["report"];
        assert_eq!(report["intent"]["outcome"], "confirmed", "{route}: {reply}");
        let record = std::fs::read_to_string(runner.state_dir().join("tmux-server.runner"))
            .unwrap_or_default();
        assert!(
            record.lines().any(|l| l == format!("runner={route}")),
            "{route}: {record}"
        );
        if route == "systemd" {
            assert!(
                record
                    .lines()
                    .any(|l| l.starts_with("unit=orch-tmux-server-")),
                "{record}"
            );
            // Every pane runs in the server's unit: one pane's OOM kill
            // must not stop the unit and every pane with it.
            let log = std::fs::read_to_string(dir.path().join("manager-bin/systemd.log"))
                .unwrap_or_default();
            let start = log
                .lines()
                .find(|l| l.contains("--unit=orch-tmux-server-"))
                .unwrap_or_else(|| panic!("no server unit started: {log}"));
            assert!(
                start.split(' ').any(|w| w == "OOMPolicy=continue"),
                "{start}"
            );
        }
        let identity = tmux(&server.socket, &["display-message", "-p", "#{pid}"]);
        let started: u32 = String::from_utf8_lossy(&identity.stdout)
            .trim()
            .parse()
            .unwrap_or_else(|_| panic!("{route}: no server answers: {}", stderr(&identity)));
        let recorded = runner.fleet()["controller"]["server"].clone();
        assert_eq!(
            recorded
                .as_u64()
                .map(|pid| pid.to_string())
                .or_else(|| recorded.as_str().map(str::to_owned)),
            Some(started.to_string()),
            "{route}: the controller opened on the started server"
        );
        let group = |pid: u32| -> String {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
            let fields: Vec<&str> = stat
                .rsplit_once(')')
                .unwrap()
                .1
                .split_whitespace()
                .collect();
            fields[2].to_owned()
        };
        let caller_group = caller.pid().to_string();
        assert_eq!(
            group(caller.pid()),
            caller_group,
            "the caller leads its group"
        );
        assert_ne!(group(started), caller_group, "{route}");
        let out = program("kill")
            .args(["-KILL", "--", &format!("-{caller_group}")])
            .output()
            .unwrap();
        assert!(out.status.success(), "{route}: {}", stderr(&out));
        drop(caller);
        let session = tmux(&server.socket, &["has-session", "-t", "=fleet"]);
        assert!(
            session.status.success(),
            "{route}: the session outlived its caller: {}",
            stderr(&session)
        );
        assert!(live(started), "{route}");
        let ended = tmux(&server.socket, &["kill-session", "-t", "=fleet"]);
        assert!(ended.status.success(), "{route}: {}", stderr(&ended));
        wait_until(
            "the started server ended with its last session",
            secs(10),
            || !live(started),
        );
    }
}

/// Where neither the request nor `AGENT_RUNTIME_TMUX_SESSION` names a
/// session, a controller opens in the session the fleet's lanes open in,
/// the record's `tmux.session`.
#[test]
fn a_start_naming_no_session_opens_in_the_session_the_fleets_lanes_open_in() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let lanes = tmux(&server.socket, &["new-session", "-d", "-s", "lanes"]);
    assert!(lanes.status.success(), "new-session: {}", stderr(&lanes));
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let mut fleet = runner.fleet();
    fleet["tmux"] = json!({"session": "lanes"});
    runner.write_fleet(&fleet);
    let report = effect_report(&runner.op_fleet_env(
        &json!({"op": "start-controller", "controller": pending(runner.state_dir())}),
        &[("AGENT_RUNTIME_TMUX_SESSION", "")],
    ));
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let pane = runner.fleet()["controller"]["pane"].clone();
    let opened = tmux(
        &server.socket,
        &[
            "display-message",
            "-p",
            "-t",
            pane.as_str().unwrap(),
            "#{session_name}",
        ],
    );
    assert_eq!(String::from_utf8_lossy(&opened.stdout).trim(), "lanes");

    runner.op_fleet(&json!({"op": "stop-controller"}));
    let stop = runner.wait_intent_settled("stop-controller:", SETTLE);
    assert_eq!(stop["outcome"], "confirmed", "{stop}");
    let later = effect_report(&runner.op_fleet(&json!({
        "op": "start-controller",
        "controller": pending(runner.state_dir()),
        "session": "fleet",
    })));
    assert_eq!(later["intent"]["outcome"], "confirmed", "{later}");
    assert_eq!(runner.fleet()["tmux"]["session"], "lanes");
}

// ---------------------------------------------------------------------------
// The successor's launch prerequisites: the home and trust the launch's own
// preparation makes, and the brief a controller opens on, for every
// succession the watch asks.
// ---------------------------------------------------------------------------

#[test]
fn the_fleet_walk_requires_stated_policy_to_cross_from_native() {
    let mut world = MarksWorld::new();
    world.plant(
        None,
        &[
            measured_account("aclaude", 20),
            measured_codex("bcodex", 20),
        ],
    );
    let cwd = world.path().to_str().unwrap();
    let path = world.path().join(agent_runtime::record::FLEET_FILE_NAME);
    world.write_fleet(&world.dir("aclaude"));
    let mut fleet: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    fleet["controller"]["permission"] = json!("native");
    fleet["controller"]["extra_args"] = json!(["--permission-mode", "dontAsk"]);
    std::fs::write(path, fleet.to_string()).unwrap();
    let preference = (
        "AGENT_RUNTIME_CONTROLLER_PREFERENCE",
        "codex::high,claude::high",
    );
    for (policy, crosses) in [
        (None, false),
        (Some(""), false),
        (Some("native"), false),
        (Some("bypass"), true),
    ] {
        let mut env = vec![preference];
        env.extend(policy.map(|word| ("AGENT_RUNTIME_LAUNCH_PERMISSION", word)));
        let result = reply(&world.run(
            &["successor", "--fleet", "--cwd", cwd, "--predecessor", "%1"],
            &env,
        ));
        assert_eq!(result["ok"], true, "{policy:?}: {result}");
        let pending = &result["result"]["successor"];
        if crosses {
            assert_eq!(pending["harness"], "codex", "{result}");
            assert_eq!(pending["permission"], "bypass", "{result}");
        } else {
            assert_eq!(pending["harness"], "claude", "{policy:?}: {result}");
            assert_eq!(pending["permission"], "native", "{result}");
            assert_eq!(
                pending["extra_args"],
                json!(["--permission-mode", "dontAsk"])
            );
            let codex = &result["result"]["walk"]["skipped"][0];
            assert_eq!(codex["harness"], "codex", "{result}");
            assert_eq!(
                codex["reason"], "entry-permission-untransferable",
                "{result}"
            );
        }
    }
    let fresh = reply(&world.run(&["successor", "--fleet", "--cwd", cwd], &[preference]));
    assert_eq!(fresh["result"]["successor"]["harness"], "codex", "{fresh}");
    assert_eq!(
        fresh["result"]["successor"]["permission"], "bypass",
        "{fresh}"
    );
}

#[test]
fn succession_uses_the_authorized_target_posture_in_preference_order() {
    use agent_runtime::accounts::walk::{self, Hosted, WalkRequest};
    use agent_runtime::accounts::{AccountRow, Judged, PickAnswer, PickRequest};
    use agent_runtime::controller::Pending;
    use agent_runtime::controller::successor::{self, Choosing, Ground, Stopped};
    use agent_runtime::harness::Harness;
    use agent_runtime::launch::Permission;
    use agent_runtime::record::FLEET_FILE_NAME;
    use agent_runtime::settings::{CONTROLLER_PREFERENCE_KEY, LAUNCH_PERMISSION_KEY, Roots};
    use agent_runtime::stop::{Episode, Kind, PROVIDER_PATIENCE};
    use orch_runtime::{ops::accounts, settings};

    const NAME: &str = "succession_uses_the_authorized_target_posture_in_preference_order";
    const NOW: u64 = 1_800_000_000;
    if !isolated_row(NAME) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FLEET_FILE_NAME);
    let roots = Roots {
        project: dir.path().to_owned(),
        common: dir.path().to_owned(),
    };
    for (from, to, model, native_words) in [
        (
            Harness::Claude,
            Harness::Codex,
            "opus",
            ["--permission-mode", "dontAsk"],
        ),
        (
            Harness::Codex,
            Harness::Claude,
            "gpt-6.2-sol",
            ["--ask-for-approval", "never"],
        ),
    ] {
        let preference = format!("{}::high,{}::high", to.name(), from.name());
        for (recorded_posture, policy, crosses) in [
            (Permission::Native, Some(Permission::Bypass), true),
            (Permission::Native, Some(Permission::Native), false),
            (Permission::Bypass, Some(Permission::Native), false),
            (Permission::Native, None, false),
            (Permission::Bypass, None, true),
        ] {
            let words = if recorded_posture == Permission::Native {
                native_words.as_slice()
            } else {
                &[]
            };
            std::fs::write(
                &path,
                json!({
                    "controller": {
                        "server": 123,
                        "pane": "%7",
                        "harness": from,
                        "model": model,
                        "account": "/a/predecessor",
                        "permission": recorded_posture,
                        "extra_args": words,
                    },
                })
                .to_string(),
            )
            .unwrap();
            let mut environment =
                vec![(CONTROLLER_PREFERENCE_KEY.into(), preference.clone().into())];
            if let Some(permission) = policy {
                let word = match permission {
                    Permission::Bypass => "bypass",
                    Permission::Native => "native",
                };
                environment.push((LAUNCH_PERMISSION_KEY.into(), word.into()));
            }
            let settings = settings::load(
                &roots,
                &environment,
                &settings::Flags {
                    state_dir: None,
                    private_env: false,
                },
            )
            .unwrap();
            let account_settings = settings.accounts.get().unwrap();
            let env = accounts::env(&settings, &settings.accounts);
            let choosing = Choosing {
                accounts: env,
                launch: &settings.launch,
                controller: &settings.controller,
                wall_minutes: &settings.marks.wall_minutes,
                omit_accounts: &[],
            };
            for kind in [None, Some(Kind::Usage), Some(Kind::Provider)] {
                let mut run_walk = |request: &WalkRequest| {
                    let mut pick = |req: &PickRequest, _: Option<&str>| {
                        match kind {
                            Some(Kind::Usage) => assert_eq!(req.exclude, ["/a/predecessor"]),
                            Some(Kind::Provider) => assert_eq!(req.harness, to),
                            _ => {}
                        }
                        let account = format!("/a/{}-room", req.harness.name());
                        let row = AccountRow::parse(
                            &json!({
                                "alias": "room", "harness": req.harness, "config_dir": account,
                                "status": "ok", "verdict": "room", "headroom_pct": 60,
                            }),
                            &account_settings,
                        )
                        .unwrap();
                        PickAnswer::Lane(Judged {
                            row,
                            verdict: "room".to_owned(),
                            wall: Some(40.0),
                            binding: None,
                            claims: 0,
                            projection: None,
                            seat: false,
                            credits: false,
                            grant: None,
                            score: None,
                            qualifying: None,
                            usage_stale: false,
                        })
                    };
                    walk::walk(
                        &env,
                        walk::Ground {
                            host: &mut |_, _, _| {
                                Ok(Hosted::Judge {
                                    host: None,
                                    launch: None,
                                })
                            },
                            pick: &mut pick,
                            controller_launch: Some(&settings.launch),
                        },
                        request,
                        NOW,
                    )
                };
                let ground = Ground {
                    walk: &mut run_walk,
                    pick: &mut |_, _| panic!("the walk either moves or resumes"),
                };
                let result = match kind {
                    None => successor::successor(
                        &choosing,
                        &path,
                        Some("%7"),
                        None,
                        dir.path(),
                        None,
                        ground,
                        NOW,
                    ),
                    Some(kind) => successor::stopped(
                        &choosing,
                        &path,
                        "%7",
                        Stopped {
                            kind,
                            recorded: Some(Episode {
                                since: NOW - PROVIDER_PATIENCE.as_secs() - 1,
                                last: NOW - 1,
                            }),
                        },
                        dir.path(),
                        None,
                        ground,
                        NOW,
                    ),
                }
                .unwrap();
                let pending: Option<Pending> =
                    serde_json::from_value(result["successor"].clone()).unwrap();
                let case =
                    format!("{from:?} to {to:?}, {recorded_posture:?}, {policy:?}, {kind:?}");
                if crosses {
                    let pending = pending.unwrap();
                    assert_eq!(
                        pending.harness.as_deref(),
                        Some(to.name()),
                        "{case}: {result}"
                    );
                    assert_eq!(pending.permission, Some(Permission::Bypass), "{case}");
                    assert!(pending.extra_args.is_empty(), "{case}");
                } else {
                    let skip = &result["walk"]["skipped"][0];
                    assert_eq!(skip["reason"], "entry-permission-untransferable", "{case}");
                    assert_eq!(skip["harness"], json!(to), "{case}");
                    if kind == Some(Kind::Provider) {
                        assert!(pending.is_none(), "{case}: {result}");
                        assert_eq!(result["action"]["action"], "resume", "{case}");
                    } else {
                        let pending = pending.unwrap();
                        assert_eq!(
                            pending.harness.as_deref(),
                            Some(from.name()),
                            "{case}: {result}"
                        );
                        assert_eq!(pending.permission, Some(recorded_posture), "{case}");
                        assert_eq!(pending.extra_args, words, "{case}");
                    }
                }
            }
        }
    }
}

/// The pending the watch's walled succession opens for the recorded
/// controller when its walk chose `entry` on `account`: the watch's own
/// `Caller::successor_of` over the record as the fleet state holds it.
fn walled_successor(runner: &Runner, entry: &str, account: &Path) -> Value {
    use agent_runtime::accounts::walk::Chosen;
    use agent_runtime::controller::views::{Caller, Record};
    use orch_runtime::state::{FleetState, Record as _};
    let path = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    let snapshot = orch_runtime::state::load(&path).unwrap().unwrap();
    let fleet = FleetState::view(&path, &snapshot.doc).unwrap();
    let record = Record::read(fleet.overseer.as_ref()).expect("the recorded controller");
    let mut words = entry.split(':');
    let (harness, model, effort) = (
        words.next().unwrap(),
        words.next().unwrap(),
        words.next().unwrap(),
    );
    let chosen = Chosen {
        entry: entry.to_owned(),
        harness: agent_runtime::harness::Harness::named(harness).unwrap(),
        host: None,
        model: model.to_owned(),
        class: None,
        effort: effort.to_owned(),
        pick_model: model.to_owned(),
        account: Some(account.display().to_string()),
        record: None,
        warning: None,
        launch: None,
        cross_permission: (record.harness.map(|h| h.name()) != Some(harness))
            .then_some(agent_runtime::launch::Permission::Bypass),
        kept: false,
        kept_unmeasured: false,
    };
    serde_json::to_value(
        Caller::of(&record, agent_runtime::controller::views::Posture::Stored)
            .successor_of(&chosen),
    )
    .unwrap()
}

/// A walled controller of `caller` on the account `spent` under `home`,
/// running as a sleep the row owns, recorded under `runner`'s server; the
/// predecessor is returned so it stands until the row ends.
fn walled_on(runner: &Runner, server: &Server, caller: &str, spent: &Path, home: &Path) -> Owned {
    std::fs::create_dir_all(spent).unwrap();
    std::fs::create_dir_all(home).unwrap();
    let predecessor = Owned::sleep();
    let mut fleet = runner.fleet();
    let mut record = overseer_record(
        predecessor.pid(),
        &predecessor.start(),
        server,
        runner.state_dir(),
    );
    record["harness"] = json!(caller);
    record["account"] = json!(spent.display().to_string());
    record["home"] = json!(home.display().to_string());
    record["permission"] = json!("bypass");
    fleet["controller"] = record;
    runner.write_fleet(&fleet);
    predecessor
}

/// The watch's walled request for `successor` off the spent account,
/// through the real `request-transfer` with the recording stubs as every
/// harness; the settled intent, and the launch record the successor's stub
/// wrote in the working directory.
fn walled_transfer(runner: &Runner, spent: &Path, successor: &Value) -> (Value, Value) {
    let before = runner.fleet()["controller"].clone();
    let binaries = ["claude", "codex", "pi"]
        .map(|h| format!("{h}={}", fixtures().join("stub-record").join(h).display()))
        .join(",");
    runner.transfer_started_env(
        &json!({
            "op": "request-transfer",
            "cause": "walled",
            "exclude_account": spent.display().to_string(),
            "expected": expected_of(&before),
            "successor": successor,
        }),
        &[("AGENT_RUNTIME_HARNESS_BINARIES", &binaries)],
    );
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    let launched = launch_record(runner.state_dir());
    (intent, launched)
}

#[test]
fn a_walled_successor_on_another_harness_runs_on_the_home_its_launch_prepared() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(1);
    gated_on_drawn(&mut runner, recorded_line("codex"));
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let spent = work.join("claude-a");
    let codex = work.join("codex-b");
    plant_codex_credential(&codex);
    let _predecessor = walled_on(&runner, &server, "claude", &spent, &spent);
    let successor = walled_successor(&runner, "codex:gpt-6.1-sol:high", &codex);
    let (intent, launched) = walled_transfer(&runner, &spent, &successor);
    let prepared = agent_runtime::trust::home_path(&codex, &work);
    assert_eq!(
        launched["env"]["CODEX_HOME"],
        prepared.display().to_string(),
        "the prepared home, not the account's root: {launched} {intent}"
    );
    let config = std::fs::read_to_string(prepared.join("config.toml")).unwrap_or_default();
    assert!(
        config.contains(&format!("[projects.\"{}\"]", work.display()))
            && config.contains("trust_level = \"trusted\""),
        "the checkout is trusted before the window opened: {config}"
    );

    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(5);
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let spent = work.join("codex-a");
    let claude = work.join("claude-b");
    plant_credential(&claude);
    let _predecessor = walled_on(&runner, &server, "codex", &spent, &spent);
    let successor = walled_successor(&runner, "claude:fable:high", &claude);
    let (intent, launched) = walled_transfer(&runner, &spent, &successor);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert_eq!(
        launched["env"]["CLAUDE_CONFIG_DIR"],
        claude.display().to_string(),
        "{launched}"
    );
    let state: Value = serde_json::from_str(
        &std::fs::read_to_string(claude.join(".claude.json")).unwrap_or_default(),
    )
    .unwrap_or(Value::Null);
    assert_eq!(
        state["projects"][work.display().to_string()]["hasTrustDialogAccepted"],
        true,
        "the checkout is trusted before the window opened: {state}"
    );
    assert_eq!(
        runner.fleet()["controller"]["home"],
        claude.display().to_string(),
        "the record names the home the launch ran under"
    );
}

#[test]
fn a_pi_successor_keeps_pi_s_own_root_and_bills_the_chosen_seat() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let home = work.join("home");
    std::fs::create_dir_all(home.join(".pi/agent")).unwrap();
    runner
        .env
        .push(("HOME".to_owned(), home.display().to_string()));
    let spent = work.join("claude-a");
    let seat = work.join("claude-b");
    plant_credential(&seat);
    let _predecessor = walled_on(&runner, &server, "claude", &spent, &spent);
    let before = runner.fleet()["controller"].clone();
    let panes = server.panes().len();
    let successor = walled_successor(&runner, "pi:pi-claude/claude-fable-5-1:high", &seat);
    runner.transfer_started_env(
        &json!({
            "op": "request-transfer",
            "cause": "walled",
            "exclude_account": spent.display().to_string(),
            "expected": expected_of(&before),
            "successor": successor,
        }),
        &[(
            "AGENT_RUNTIME_HARNESS_BINARIES",
            &format!("pi={}", fixtures().join("stub-record/pi").display()),
        )],
    );
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(
        intent["observation"]["note"], "launch-gate-refused",
        "{intent}"
    );
    assert_eq!(
        intent["observation"]["cause"],
        format!(
            "compaction-on harness=pi file={}/.pi/agent/settings.json",
            home.display()
        ),
        "{intent}"
    );
    assert_eq!(server.panes().len(), panes, "no window opened");
    let mut record = runner.fleet()["controller"].clone();
    let unproved = record.as_object_mut().unwrap().remove("unproved");
    assert_eq!(record, before, "the record as it stood");
    assert_eq!(
        unstamped(unproved),
        Some(json!([{
            "account": successor["account"],
            "note": "launch-gate-refused",
            "cause": intent["observation"]["cause"],
        }])),
        "the attempt's account unproved"
    );

    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(1);
    gated_on_drawn(&mut runner, recorded_line("pi"));
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let home = work.join("home");
    pi_root_marked(&home.join(".pi/agent"));
    runner
        .env
        .push(("HOME".to_owned(), home.display().to_string()));
    let spent = work.join("claude-a");
    let seat = work.join("claude-b");
    plant_credential(&seat);
    let _predecessor = walled_on(&runner, &server, "claude", &spent, &spent);
    let successor = walled_successor(&runner, "pi:pi-claude/claude-fable-5-1:high", &seat);
    let (intent, launched) = walled_transfer(&runner, &spent, &successor);
    assert_eq!(
        launched["env"]["PI_CODING_AGENT_DIR"],
        home.join(".pi/agent").display().to_string(),
        "Pi's own root, never the caller's home: {launched} {intent}"
    );
    assert_eq!(
        launched["env"]["CLAUDE_CONFIG_DIR"],
        seat.display().to_string(),
        "{launched}"
    );

    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(1);
    gated_on_drawn(&mut runner, recorded_line("pi"));
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let spent = work.join("claude-a");
    let root = work.join("pi-root");
    let seat = work.join("claude-b");
    plant_credential(&seat);
    let _predecessor = walled_on(&runner, &server, "pi", &spent, &root);
    pi_root_marked(&root);
    let mut fleet = runner.fleet();
    fleet["controller"]["model"] = json!("pi-claude/claude-fable-5-1");
    runner.write_fleet(&fleet);
    let successor = walled_successor(&runner, "pi:pi-claude/claude-fable-5-1:high", &seat);
    let (intent, launched) = walled_transfer(&runner, &spent, &successor);
    assert_eq!(
        launched["env"]["PI_CODING_AGENT_DIR"],
        root.display().to_string(),
        "a Pi caller's successor keeps its root: {launched} {intent}"
    );
    assert_eq!(
        launched["env"]["CLAUDE_CONFIG_DIR"],
        seat.display().to_string(),
        "{launched}"
    );
}

#[test]
fn one_watch_pass_fetches_usage_only_for_the_overseers_account() {
    use orch_runtime::schedule::Duty;
    use orch_runtime::watch::{Baseline, claim::Paths};

    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let (bin, env) = watch_world(&work);
    let fixtures = work.join("usage-fixtures");
    let mut accounts = Vec::new();
    for name in ["other-a", "own", "other-b"] {
        let account = work.join(name);
        std::fs::create_dir(&account).unwrap();
        std::fs::write(
            account.join(".credentials.json"),
            json!({"claudeAiOauth": {"accessToken": name, "subscriptionType": "max"}}).to_string(),
        )
        .unwrap();
        std::fs::copy(
            fixtures.join("planted.usage.json"),
            fixtures.join(format!("{name}.usage.json")),
        )
        .unwrap();
        accounts.push(account.display().to_string());
    }
    runner.env.extend(env);
    runner
        .env
        .push(("AGENT_RUNTIME_ACCOUNT_DIRS".to_owned(), accounts.join(":")));
    let claude = named_sleep(&bin, "claude");
    runner.tools = Some(bin);
    let pane = server.open_window("overseer", &work, &format!("exec {} 600", claude.display()));
    let identity = await_named(&server, &pane, "claude");
    let mut fleet = runner.fleet();
    let mut record = record_on(&server, &work, &pane, Some((identity.pid, &identity.start)));
    record["account"] = json!(accounts[1]);
    record["home"] = json!(accounts[1]);
    fleet["controller"] = record;
    runner.write_fleet(&fleet);

    let state = work.join(agent_runtime::record::FLEET_FILE_NAME);
    let paths = Paths::of(&state).unwrap();
    let mut watch = isolated();
    watch
        .args(["--state-dir", &work.display().to_string()])
        .args(["watch", "run", "--file", &state.display().to_string()])
        .args(watch_reach(&runner, &work))
        // A one-second interval gives every state path the same phase.
        .args(["--interval", "1"])
        .current_dir(&work)
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(work.join("watch.err")).unwrap());
    runner.apply_env(&mut watch);
    let mut watch = Owned(watch.spawn().expect("watch run"));
    wait_until("native observation pass completed", SETTLE, || {
        Baseline::load(&paths.baseline)
            .unwrap()
            .passes
            .contains_key(&Duty::NativeObservation)
    });
    stop_live_watch(&runner, &state);
    assert!(watch.0.wait().unwrap().success());

    let mut requests = lines_of(&fixtures.join("curl.log"));
    requests.sort_unstable();
    assert_eq!(requests, ["usage own", "usage-grants own"]);
}

#[test]
fn a_dead_controller_recovered_by_the_watch_opens_its_successor_on_the_takeover_brief() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let (bin, env) = watch_world(&work);
    runner.tools = Some(bin);
    runner.env.extend(env);
    let pane = server.open_window("overseer", &work, "bash --norc --noprofile");
    let agent_runtime::reading::Reading::Live(fields) = agent_runtime::host::pane_fields(
        &agent_runtime::host::server(&server.socket).unwrap(),
        &pane,
    ) else {
        panic!("the overseer's pane reads")
    };
    let ended = Owned::sleep();
    let mut record = overseer_record(ended.pid(), &ended.start(), &server, &work);
    drop(ended);
    record["pane"] = json!(pane);
    record["window"] = json!(fields.pane.window);
    record["server_start"] = json!(server.start);
    record.as_object_mut().unwrap().remove("launch_line");
    let mut fleet = runner.fleet();
    fleet["controller"] = record;
    runner.write_fleet(&fleet);
    let handoff = work.join("tmp/handoffs/OVERSEER-HANDOFF.md");
    let stale = "Start here: 2026-01-01T00:00:00Z generation=2\n";
    std::fs::write(&handoff, stale).unwrap();
    let intent = watched_transfer(&runner);
    assert_eq!(intent["cause"], "dead", "{intent}");
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    let paths =
        orch_runtime::watch::claim::Paths::of(&work.join(agent_runtime::record::FLEET_FILE_NAME))
            .unwrap();
    let log = std::fs::read_to_string(paths.log).unwrap();
    assert!(
        log.lines()
            .any(|line| line.contains("EVENT overseer-dead ")),
        "{log}"
    );
    assert_eq!(std::fs::read_to_string(handoff).unwrap(), stale);
    assert_eq!(
        runner.stub_turns(&work, &work),
        vec![
            "Read .agents/skills/orch/SKILL.md and follow \
             .agents/skills/orch/workflows/oversee-takeover.md with the overseer \
             handoff at tmp/handoffs/OVERSEER-HANDOFF.md"
                .to_owned()
        ],
        "the successor's first turn is the takeover brief"
    );
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["generation"], 4, "{overseer}");
    assert_eq!(overseer["home"], work.display().to_string(), "{overseer}");
    assert_eq!(
        overseer["permission"], "bypass",
        "the settings' posture, where the dead record named none: {overseer}"
    );
}

#[test]
fn a_dead_controller_recovery_skips_the_account_that_failed_its_takeover_brief() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (_, bin, env, work) = walk_world(
        &runner,
        &[
            measured_account("eclaude", 10),
            measured_account("bclaude", 20),
        ],
    );
    runner.tools = Some(bin);
    runner.env.extend(env);
    runner.env.push((
        "AGENT_RUNTIME_CONTROLLER_PREFERENCE".to_owned(),
        "claude:fable:high".to_owned(),
    ));
    let held = planted(&runner, "eclaude");
    let replacement = planted(&runner, "bclaude");
    let pane = server.open_window("overseer", &work, "bash --norc --noprofile");
    let agent_runtime::reading::Reading::Live(fields) = agent_runtime::host::pane_fields(
        &agent_runtime::host::server(&server.socket).unwrap(),
        &pane,
    ) else {
        panic!("the overseer's pane reads")
    };
    let ended = Owned::sleep();
    let mut record = overseer_record(ended.pid(), &ended.start(), &server, &work);
    drop(ended);
    record["pane"] = json!(pane);
    record["window"] = json!(fields.pane.window);
    record["server_start"] = json!(server.start);
    record.as_object_mut().unwrap().remove("launch_line");
    // The failed transfer restores the pending choice and stamps the account
    // that failed to answer its brief (agent-runtime's `mark_unproved`).
    record["pending"] = json!({"harness": "claude", "account": held,
        "cwd": work, "model": "fable", "effort": "high", "permission": "bypass"});
    record["unproved"] = json!([{"account": held, "note": "brief-unconfirmed",
        "cause": null, "at": agent_runtime::clock::iso_utc(now_secs())}]);
    let mut fleet = runner.fleet();
    fleet["controller"] = record;
    runner.write_fleet(&fleet);

    let intent = watched_transfer(&runner);
    assert_eq!(intent["cause"], "dead", "{intent}");
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["account"], replacement, "{overseer}");
    assert!(
        !runner.stub_turns(Path::new(&replacement), &work).is_empty(),
        "the replacement answered the takeover brief"
    );
}

/// A Copilot home holding the three lane-mail hooks, and on the runner's
/// tools a `kendex` that reads none of them switched off: the harness
/// gate's terms.
fn copilot_gate_passed(runner: &mut Runner, home: &Path) {
    let hooks = home.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    for name in ["lane-mail-check", "lane-mail-compact", "lane-mail-start"] {
        for ext in ["sh", "json"] {
            std::fs::write(hooks.join(format!("{name}.{ext}")), "").unwrap();
        }
    }
    let tools = runner.state_dir().join("gate-tools");
    std::fs::create_dir_all(&tools).unwrap();
    std::os::unix::fs::symlink(
        fixtures().join("kendex-hooks-off/kendex"),
        tools.join("kendex"),
    )
    .unwrap();
    std::fs::write(
        tools.join("hooks-off.json"),
        r#"{"stdout": "{\"switched_off_by\": null}"}"#,
    )
    .unwrap();
    runner.tools = Some(tools);
}

/// A Pi root whose session will not compact and whose pi-hooks carrier
/// sends the context window and wakes on mail, the harness gate's terms.
fn pi_root_marked(root: &Path) {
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

/// The repository and reach a row's watch start names, as the fleet's own reach reads in
/// the runner's world: the mailbox program a row plants, else the quiet
/// stub, over the checkout `work`, and the fleet server.
fn watch_reach(runner: &Runner, work: &Path) -> Vec<String> {
    let program = runner
        .env
        .iter()
        .find(|(name, _)| name == "LANE_MAIL_CLI")
        .map(|(_, value)| std::path::PathBuf::from(value))
        .unwrap_or_else(|| lane_mail().to_path_buf());
    vec![
        "--repo".to_owned(),
        "owner/watch-fixture".to_owned(),
        "--mail-program".to_owned(),
        program.display().to_string(),
        "--mail-root".to_owned(),
        work.display().to_string(),
        "--socket".to_owned(),
        runner.server_socket.display().to_string(),
    ]
}

/// The real `watch run` on the runner's fleet state, its interval one
/// second, until its overseer duty's transfer settles; the watch stopped
/// and the settled intent returned. The watch is held [`Owned`], so a row
/// that fails before the stop kills it before its world is removed.
fn watched_transfer(runner: &Runner) -> Value {
    let work = runner.state_dir();
    let state = work.join(agent_runtime::record::FLEET_FILE_NAME);
    let mut watch = isolated();
    watch
        .args(["--state-dir", &work.display().to_string()])
        .args(["watch", "run", "--file", &state.display().to_string()])
        .args(watch_reach(runner, work))
        .args(["--interval", "1", "--since", "2026-01-01T00:00:00Z"])
        .current_dir(work)
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(work.join("watch.err")).unwrap());
    runner.apply_env(&mut watch);
    let mut watch = Owned(watch.spawn().expect("watch run"));
    let deadline = Instant::now() + SETTLE;
    while runner.fleet()["intents"].as_array().is_none_or(|intents| {
        !intents.iter().any(|i| {
            i["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("request-transfer:"))
        })
    }) {
        if Instant::now() >= deadline {
            let log = runner.run(&["watch", "log", "--fleet"]);
            panic!(
                "the watch asked no transfer: {} {}",
                String::from_utf8_lossy(&log.stdout),
                std::fs::read_to_string(work.join("watch.err")).unwrap_or_default()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    stop_live_watch(runner, &state);
    let _ = watch.0.wait();
    intent
}

#[test]
fn an_org_auth_walled_controller_is_reported_and_its_watch_walks_across_harnesses() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let mut codex = measured_account("xcodex", 5);
    codex["harness"] = json!("codex");
    let (_, bin, env, work) = walk_world(&runner, &[measured_account("eclaude", 99), codex]);
    runner.tools = Some(bin);
    runner.env.extend(env);
    gated_on_drawn(&mut runner, recorded_line("codex"));
    runner.env.push((
        "AGENT_RUNTIME_CONTROLLER_PREFERENCE".to_owned(),
        "claude:fable:high,codex:gpt-6.1-sol:high".to_owned(),
    ));
    runner.env.push((
        "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
        format!(
            "claude={},codex={}",
            stub("stub-confirm").display(),
            fixtures().join("stub-record/codex").display()
        ),
    ));
    let banner = "Your organization has disabled Claude subscription access for Claude Code";
    std::fs::write(work.join(".stub-auth-banner"), format!("{banner}\n")).unwrap();
    let pane = server.open_stub("overseer", "stub-unsigned", &work, &work);
    server.await_composer(&pane);
    let pid = server.pane_pid(&pane);
    let agent_runtime::reading::Reading::Live(fields) = agent_runtime::host::pane_fields(
        &agent_runtime::host::server(&server.socket).unwrap(),
        &pane,
    ) else {
        panic!("the overseer's pane reads")
    };
    server.send_line(&pane, "HANDOFF");
    await_drawn(&server, &pane, "disabled Claude subscription access");
    let mut record = overseer_record(pid, &start_of(pid), &server, &work);
    record["pane"] = json!(pane);
    record["window"] = json!(fields.pane.window);
    record["server_start"] = json!(server.start);
    record["account"] = json!(planted(&runner, "eclaude"));
    record["home"] = json!(planted(&runner, "eclaude"));
    record["permission"] = json!("bypass");
    let mut fleet = runner.fleet();
    fleet["controller"] = record;
    runner.write_fleet(&fleet);
    let intent = watched_transfer(&runner);
    assert_eq!(intent["cause"], "walled", "{intent}");
    let paths = orch_runtime::watch::claim::Paths::of(
        &runner
            .state_dir()
            .join(agent_runtime::record::FLEET_FILE_NAME),
    )
    .unwrap();
    let log = std::fs::read_to_string(paths.log).unwrap();
    assert!(
        log.lines()
            .any(|line| line.contains("EVENT overseer-walled ") && line.contains("source=auth")),
        "{log}"
    );
    let launched = launch_record(&work);
    assert_eq!(
        launched["env"]["CODEX_HOME"],
        agent_runtime::trust::home_path(Path::new(&planted(&runner, "xcodex")), &work)
            .display()
            .to_string(),
        "{launched}"
    );
}

#[test]
fn a_controller_started_on_its_own_handoff_is_recovered_dead_onto_a_brief_naming_it() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let work = runner.state_dir().to_path_buf();
    let (bin, env) = watch_world(&work);
    runner.tools = Some(bin);
    runner.env.extend(env);
    let handoff = "tmp/handoffs/FLEET-B.md";
    let brief = format!(
        "Read .agents/skills/orch/SKILL.md and follow .agents/skills/orch/workflows/oversee-takeover.md with the overseer handoff at {handoff}"
    );
    let mut controller = pending(&work);
    controller["handoff"] = json!(handoff);
    let report = effect_report(
        &runner.op_fleet(&json!({"op": "start-controller", "controller": controller})),
    );
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["handoff"], handoff, "{overseer}");
    assert_eq!(runner.stub_turns(&work, &work), vec![brief.clone()]);
    let pid: u32 = match &overseer["harness_pid"] {
        Value::String(text) => text.parse().unwrap(),
        other => other.as_u64().unwrap() as u32,
    };
    // The harness ends and its pane stands holding a shell alone.
    let respawned = tmux(
        &server.socket,
        &[
            "respawn-pane",
            "-k",
            "-t",
            overseer["pane"].as_str().unwrap(),
            "bash --norc --noprofile",
        ],
    );
    assert!(respawned.status.success(), "{}", stderr(&respawned));
    wait_until("the controller's harness ended", secs(10), || !live(pid));
    let intent = watched_transfer(&runner);
    assert_eq!(intent["cause"], "dead", "{intent}");
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert_eq!(
        runner.stub_turns(&work, &work),
        vec![brief.clone(), brief],
        "the recovered successor opens on the launch's own handoff"
    );
    assert_eq!(runner.fleet()["controller"]["handoff"], handoff);
}

#[test]
fn a_succession_by_hand_through_the_verb_keeps_the_predecessors_own_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (_, bin, env, work) = walk_world(&runner, &[measured_account("bclaude", 5)]);
    runner.tools = Some(bin);
    runner.env.extend(env);
    runner.env.push((
        "AGENT_RUNTIME_CONTROLLER_PREFERENCE".to_owned(),
        "claude:fable:high".to_owned(),
    ));
    let handoff = "tmp/handoffs/FLEET-B.md";
    let brief = format!(
        "Read .agents/skills/orch/SKILL.md and follow .agents/skills/orch/workflows/oversee-takeover.md with the overseer handoff at {handoff}"
    );
    let mut controller = pending(&work);
    controller["handoff"] = json!(handoff);
    let report = effect_report(
        &runner.op_fleet(&json!({"op": "start-controller", "controller": controller})),
    );
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let pane = runner.fleet()["controller"]["pane"]
        .as_str()
        .unwrap()
        .to_owned();
    let out = runner.run(&[
        "successor",
        "--fleet",
        "--cwd",
        &work.display().to_string(),
        "--predecessor",
        &pane,
    ]);
    let answer = reply(&out);
    let result = answer["result"].clone();
    assert_eq!(result["successor"]["handoff"], handoff, "{answer}");
    assert_eq!(result["brief"], brief.as_str(), "{answer}");
    // The posture the successor launches under and the account judge's
    // settings, outside their form, refuse the verb by key and value.
    for (key, value) in [
        ("AGENT_RUNTIME_LAUNCH_PERMISSION", "yes"),
        ("AGENT_RUNTIME_ACCOUNT_MAX_PCT", "101"),
    ] {
        let refused = runner.run_env(
            &[
                "successor",
                "--fleet",
                "--cwd",
                &work.display().to_string(),
                "--predecessor",
                &pane,
            ],
            &[(key, value)],
        );
        let refusal = &reply(&refused)["refusal"];
        assert_eq!(
            refusal["key"],
            "setting-invalid",
            "{key}: {}",
            stderr(&refused)
        );
        assert_eq!(
            refusal["fields"],
            json!([["key", key], ["value", value]]),
            "{key}"
        );
    }
    runner.snapshot(&work.join(handoff));
    runner.transfer_started(&json!({
        "op": "request-transfer",
        "cause": "live",
        "expected": result["expected"],
        "successor": result["successor"],
    }));
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["handoff"], handoff, "{overseer}");
    assert_eq!(
        overseer["account"],
        planted(&runner, "bclaude"),
        "{overseer}"
    );
    assert_eq!(
        runner.stub_turns(Path::new(&planted(&runner, "bclaude")), &work),
        vec![brief],
        "the successor opens on the predecessor's own handoff"
    );
}

/// The overseer walk admits a Claude account whose shared windows the
/// provider measured and whose window scoped to the model nothing read,
/// this machine's reading holding none either: the real `successor` verb
/// chooses it, judged on the shared windows, and names `scope: unread` on
/// the successor, which the transfer publishes on the controller record.
#[test]
fn an_overseer_walk_admits_an_account_whose_model_window_is_unread_and_records_the_scope() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let account = planted(&runner, "bclaude");
    let mut shared = measured_account("bclaude", 20);
    shared["measured_through"] = json!("host");
    shared["config_dir"] = json!(account);
    let (_, bin, env, work) = walk_world_on(
        &runner,
        Some("vm"),
        &[measured_account("bclaude", 20), shared],
    );
    runner.tools = Some(bin);
    runner.env.extend(env);
    runner.env.push((
        "AGENT_RUNTIME_CONTROLLER_PREFERENCE".to_owned(),
        "claude:fable:high".to_owned(),
    ));
    let report = effect_report(
        &runner.op_fleet(&json!({"op": "start-controller", "controller": pending(&work)})),
    );
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let pane = runner.fleet()["controller"]["pane"]
        .as_str()
        .unwrap()
        .to_owned();
    let answer = reply(&runner.run(&[
        "successor",
        "--fleet",
        "--cwd",
        &work.display().to_string(),
        "--predecessor",
        &pane,
    ]));
    let result = answer["result"].clone();
    assert_eq!(result["walk"]["answer"], "lane", "{answer}");
    assert_eq!(result["successor"]["account"], account, "{answer}");
    assert_eq!(result["successor"]["scope"], "unread", "{answer}");
    let model = result["walk"]["chosen"]["pick_model"]
        .as_str()
        .unwrap_or_default();
    assert!(
        !model.is_empty(),
        "the walk judged a model's window: {answer}"
    );
    runner.snapshot(&work.join("tmp/handoffs/OVERSEER-HANDOFF.md"));
    runner.transfer_started(&json!({
        "op": "request-transfer",
        "cause": "live",
        "expected": result["expected"],
        "successor": result["successor"],
    }));
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["account"], account, "{overseer}");
    assert_eq!(overseer["scope"], "unread", "{overseer}");
}

/// A controller at its headroom mark, every measured account at the mark
/// too, hands over by itself to a signed-in account whose usage query this
/// machine and the provider both had refused with a 429 and no figure: the
/// real `successor` verb takes it as `kept_unmeasured` with
/// `scope: unmeasured`, and the transfer confirms with that scope on the
/// controller record.
#[test]
fn a_controller_at_its_headroom_mark_hands_over_to_a_signed_in_account_whose_usage_query_was_refused()
 {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let account = planted(&runner, "bclaude");
    let mut refused = measured_account("bclaude", 10);
    for key in ["headroom_pct", "wall", "session_5h_pct", "weekly_pct"] {
        refused[key] = Value::Null;
    }
    refused["status"] = json!("rate_limited");
    refused["verdict"] = json!("unmeasured");
    let mut provider = refused.clone();
    provider["measured_through"] = json!("host");
    provider["config_dir"] = json!(account);
    let (_, bin, env, work) = walk_world_on(
        &runner,
        Some("vm"),
        &[measured_account("aclaude", 97), refused, provider],
    );
    runner.tools = Some(bin);
    runner.env.extend(env);
    runner.env.push((
        "AGENT_RUNTIME_CONTROLLER_PREFERENCE".to_owned(),
        "claude:fable:high".to_owned(),
    ));
    let report = effect_report(
        &runner.op_fleet(&json!({"op": "start-controller", "controller": pending(&work)})),
    );
    assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
    let pane = runner.fleet()["controller"]["pane"]
        .as_str()
        .unwrap()
        .to_owned();
    let answer = reply(&runner.run(&[
        "successor",
        "--fleet",
        "--cwd",
        &work.display().to_string(),
        "--predecessor",
        &pane,
        "--mark",
        "headroom",
    ]));
    let result = answer["result"].clone();
    assert_eq!(result["walk"]["answer"], "lane", "{answer}");
    assert_eq!(
        result["walk"]["chosen"]["kept_unmeasured"], true,
        "{answer}"
    );
    assert_eq!(result["successor"]["account"], account, "{answer}");
    assert_eq!(result["successor"]["scope"], "unmeasured", "{answer}");
    runner.snapshot(&work.join("tmp/handoffs/OVERSEER-HANDOFF.md"));
    runner.transfer_started(&json!({
        "op": "request-transfer",
        "cause": "live",
        "expected": result["expected"],
        "successor": result["successor"],
    }));
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["account"], account, "{overseer}");
    assert_eq!(overseer["scope"], "unmeasured", "{overseer}");
}

/// The real `successor` verb's choice of a first controller over `rows`,
/// under the provider `vm`, on a Claude entry then a Codex one: the reply's
/// `result`.
fn first_choice_on_vm(runner: &mut Runner, rows: &[Value]) -> Value {
    let (_, bin, env, work) = walk_world_on(runner, Some("vm"), rows);
    runner.tools = Some(bin);
    runner.env.extend(env);
    runner.env.push((
        "AGENT_RUNTIME_CONTROLLER_PREFERENCE".to_owned(),
        "claude:fable:high,codex:gpt-6.1-sol:high".to_owned(),
    ));
    let answer =
        reply(&runner.run(&["successor", "--fleet", "--cwd", &work.display().to_string()]));
    assert_eq!(answer["ok"], true, "{answer}");
    answer["result"].clone()
}

/// A measured Codex account at `alias`, `used` percent on its weekly window.
fn measured_codex(alias: &str, used: u64) -> Value {
    let mut row = measured_account(alias, used);
    row["harness"] = json!("codex");
    row
}

/// A controller opens on this machine and signs in as this machine reads
/// its home's sign-in: a home holding no credential here and no declared
/// token file, which the provider measures with room through its own
/// token, is no candidate, so the real `successor` verb passes its entry
/// over and opens on the next entry's credentialed home.
#[test]
fn a_controller_is_not_placed_on_a_home_this_machine_cannot_sign_in_to() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let signed_out = planted(&runner, "aclaude");
    let mut local = measured_account("aclaude", 10);
    local["status"] = json!("no_credentials");
    let mut provider = measured_account("aclaude", 10);
    provider["measured_through"] = json!("host");
    provider["config_dir"] = json!(signed_out);
    let result = first_choice_on_vm(
        &mut runner,
        &[local, provider, measured_codex("xcodex", 20)],
    );
    assert_eq!(
        result["successor"]["account"],
        planted(&runner, "xcodex"),
        "{result}"
    );
    let skipped = &result["walk"]["skipped"][0];
    assert_eq!(skipped["entry"], "claude:fable:high", "{result}");
    assert_eq!(skipped["reason"], "no-candidate", "{result}");
}

/// A provider's row naming a home this machine does not list is no
/// candidate for a controller, which would open here with nothing to sign
/// in with: the real `successor` verb passes over the provider-only home
/// with room and opens on the next entry's home.
#[test]
fn a_controller_is_not_placed_on_a_home_only_the_provider_lists() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let mut provider = measured_account("zclaude", 5);
    provider["measured_through"] = json!("host");
    provider["config_dir"] = json!(planted(&runner, "zclaude"));
    let result = first_choice_on_vm(&mut runner, &[provider, measured_codex("xcodex", 20)]);
    assert_eq!(
        result["successor"]["account"],
        planted(&runner, "xcodex"),
        "{result}"
    );
    let skipped = &result["walk"]["skipped"][0];
    assert_eq!(skipped["entry"], "claude:fable:high", "{result}");
    assert_eq!(skipped["reason"], "no-candidate", "{result}");
}

/// A provider's reservation is a fact of the account, read apart from any
/// measurement: an account the provider's row reserves with no reading at
/// all, whose home here measures the most room, is chosen by no walk: the
/// real `successor` verb opens the controller on the other home, and a
/// lane's pick takes the other home too.
#[test]
fn a_reserved_account_reported_with_no_reading_is_chosen_by_no_walk() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let reserved = planted(&runner, "rclaude");
    let mut measured = measured_account("rclaude", 10);
    measured["model_buckets"] =
        json!([{"label": null, "pct": 10, "resets_at": measured["binding_resets_at"]}]);
    let result = first_choice_on_vm(
        &mut runner,
        &[
            measured,
            json!({"harness": "claude", "config_dir": reserved, "measured_through": "host", "reserved": 1}),
            measured_account("bclaude", 40),
        ],
    );
    let other = planted(&runner, "bclaude");
    assert_eq!(result["successor"]["account"], other, "{result}");
    let lane = reply(&runner.run(&["lane", "pick", "--fleet", "--harness", "claude"]));
    assert_eq!(lane["result"]["answer"], "lane", "{lane}");
    assert_eq!(lane["result"]["record"]["config_dir"], other, "{lane}");
}

/// A provider's reservation reaches every overseer's choice, on an entry
/// whose figures the provider does not judge too: a Codex account the
/// provider reserves, whose home here measures the most room, is passed
/// over by the real `successor` verb for the other Codex home.
#[test]
fn a_providers_reservation_keeps_an_account_from_an_overseer_whose_figures_it_does_not_judge() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let reserved = planted(&runner, "rcodex");
    let result = first_choice_on_vm(
        &mut runner,
        &[
            measured_codex("rcodex", 10),
            json!({"harness": "codex", "config_dir": reserved, "measured_through": "host", "reserved": 1}),
            measured_codex("bcodex", 40),
        ],
    );
    assert_eq!(
        result["successor"]["account"],
        planted(&runner, "bcodex"),
        "{result}"
    );
}

/// An overseer's every entry spends an account the provider `vm` bills, so
/// a provider nobody can read leaves no entry to judge: the real
/// `successor` verb refuses `account-unjudged` naming the host and the
/// cause, whether the capability line or the `accounts` answer went
/// unread or refused at the provider-call bound with every slot held, the
/// bound's refusal told apart by its cause, and judges no entry on this
/// machine's homes, which have room; the provider is asked once for the
/// walk, and never for `accounts` at the bound.
#[test]
fn an_overseers_walk_under_an_unread_provider_refuses_naming_the_host_and_the_cause() {
    for (key, exit, calls, cause) in [
        (
            "vm accounts",
            None,
            &["ORCH_LANE_HOST=vm capabilities"][..],
            "host-busy count=1 cap=1 verb=accounts item=- step=accounts",
        ),
        (
            "vm accounts",
            Some(1),
            &[
                "ORCH_LANE_HOST=vm capabilities",
                "ORCH_LANE_HOST=vm accounts",
            ][..],
            "host-accounts-unreadable host={host} exit=1 ",
        ),
        (
            "vm capabilities",
            Some(1),
            &["ORCH_LANE_HOST=vm capabilities"][..],
            "host-capabilities-unread host={host} cause=capabilities exit=1 ",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let (_, bin, env, work) = walk_world_on(
            &runner,
            Some("vm"),
            &[
                measured_account("aclaude", 10),
                measured_codex("xcodex", 20),
            ],
        );
        let planted = runner.state_dir().join("accounts");
        let host = planted.join("vm").display().to_string();
        let cause = cause.replace("{host}", &host);
        runner.tools = Some(bin);
        runner.env.extend(env);
        match exit {
            Some(exit) => {
                let answers = planted.join("lane-host.json");
                let mut map: Value =
                    serde_json::from_slice(&std::fs::read(&answers).unwrap()).unwrap();
                map[key] = json!({"exit": exit, "stderr": "lane-host-fixture: refused\n"});
                std::fs::write(&answers, map.to_string()).unwrap();
            }
            None => runner.env.extend(hold_host_slots(&dir.path().join("home"))),
        }
        runner.env.push((
            "AGENT_RUNTIME_CONTROLLER_PREFERENCE".to_owned(),
            "claude:fable:high,codex:gpt-6.1-sol:high".to_owned(),
        ));
        let out = runner.run(&["successor", "--fleet", "--cwd", &work.display().to_string()]);
        let answer = reply(&out);
        assert_eq!(answer["ok"], false, "{key}: {answer}");
        assert_eq!(
            answer["refusal"]["key"], "account-unjudged",
            "{key}: {answer}"
        );
        let fields = answer["refusal"]["fields"].as_array().unwrap();
        assert_eq!(fields.len(), 3, "{key}: one host and its cause: {answer}");
        assert_eq!(
            (&fields[0], &fields[1], &fields[2][0]),
            (
                &json!(["step", "host"]),
                &json!(["host", host]),
                &json!("cause")
            ),
            "{key}: {answer}"
        );
        assert!(
            fields[2][1].as_str().unwrap().starts_with(&cause),
            "{key}: {answer}"
        );
        let log: Vec<String> = std::fs::read_to_string(planted.join("lane-host.log"))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        assert_eq!(log, calls, "{key}");
    }
}

/// A provider line that answers with no `files=` is an unread line: the
/// real `successor` verb refuses `account-unjudged` naming the host and the
/// cause for an overseer's Claude entry and its Codex entry alike, its
/// `accounts` answer and this machine's homes, which have room, never
/// judging either, whichever entry the preference names first; the line
/// is asked once for the walk.
#[test]
fn an_overseers_walk_under_an_unparsed_line_refuses_naming_the_host_and_the_cause() {
    for preference in [
        "claude:fable:high,codex:gpt-6.1-sol:high",
        "codex:gpt-6.1-sol:high,claude:fable:high",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let (_, bin, env, work) = walk_world_on(
            &runner,
            Some("vm"),
            &[
                measured_account("aclaude", 10),
                measured_codex("xcodex", 20),
            ],
        );
        let planted = runner.state_dir().join("accounts");
        let host = planted.join("vm").display().to_string();
        let answers = planted.join("lane-host.json");
        let mut map: Value = serde_json::from_slice(&std::fs::read(&answers).unwrap()).unwrap();
        map["vm capabilities"] = json!({
            "stdout": "kind=ssh\tlaunch=ssh\tchannel=mailbox\tstatus=verb\tstop=verb\tpool=plan\n"
        });
        std::fs::write(&answers, map.to_string()).unwrap();
        runner.tools = Some(bin);
        runner.env.extend(env);
        runner.env.push((
            "AGENT_RUNTIME_CONTROLLER_PREFERENCE".to_owned(),
            preference.to_owned(),
        ));
        let out = runner.run(&["successor", "--fleet", "--cwd", &work.display().to_string()]);
        let answer = reply(&out);
        assert_eq!(answer["ok"], false, "{preference}: {answer}");
        assert_eq!(
            answer["refusal"]["fields"],
            json!([
                ["step", "host"],
                ["host", host],
                [
                    "cause",
                    format!(
                        "host-capabilities-unread host={host} cause=capability-invalid key=files value="
                    )
                ]
            ]),
            "{preference}: {answer}"
        );
        assert_eq!(answer["refusal"]["key"], "account-unjudged", "{answer}");
        let log = std::fs::read_to_string(planted.join("lane-host.log")).unwrap();
        assert_eq!(log, "ORCH_LANE_HOST=vm capabilities\n", "{preference}");
    }
}

/// An overseer's entry spending no account the judge measures is chosen
/// before any provider is asked for it: under a provider nobody can read,
/// the Pi entry billed to the API before it is passed over with the host
/// and the cause, and the unbilled Pi entry is the walk's choice.
#[test]
fn an_overseers_unbilled_entry_is_chosen_past_an_unread_provider() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let (_, bin, env, work) = walk_world_on(&runner, Some("vm"), &[]);
    let planted = runner.state_dir().join("accounts");
    let host = planted.join("vm").display().to_string();
    let answers = planted.join("lane-host.json");
    let mut map: Value = serde_json::from_slice(&std::fs::read(&answers).unwrap()).unwrap();
    map["vm capabilities"] = json!({"exit": 1, "stderr": "lane-host-fixture: refused\n"});
    std::fs::write(&answers, map.to_string()).unwrap();
    runner.tools = Some(bin);
    runner.env.extend(env);
    let root = work.join("custom-pi-root");
    pi_root_marked(&root);
    runner.env.push((
        "AGENT_RUNTIME_CONTROLLER_PREFERENCE".to_owned(),
        "pi:anthropic/claude-fable-5-1:high,pi:openrouter/anthropic/claude-fable-5-1:high"
            .to_owned(),
    ));
    let _predecessor = walled_on(&runner, &server, "pi", &work.join("unused"), &root);
    let mut fleet = runner.fleet();
    fleet["controller"]["model"] = json!("openrouter/anthropic/claude-fable-5-1");
    fleet["controller"]
        .as_object_mut()
        .unwrap()
        .remove("account");
    runner.write_fleet(&fleet);
    let pane = fleet["controller"]["pane"].as_str().unwrap().to_owned();
    let out = runner.run(&[
        "successor",
        "--fleet",
        "--cwd",
        &work.display().to_string(),
        "--predecessor",
        &pane,
    ]);
    let answer = reply(&out);
    let walk = &answer["result"]["walk"];
    assert_eq!(
        walk["chosen"]["entry"], "pi:openrouter/anthropic/claude-fable-5-1:high",
        "{answer}"
    );
    let skipped = walk["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 1, "{answer}");
    assert_eq!(
        (
            &skipped[0]["entry"],
            &skipped[0]["reason"],
            &skipped[0]["host"]
        ),
        (
            &json!("pi:anthropic/claude-fable-5-1:high"),
            &json!("host-unread"),
            &json!(host)
        ),
        "{answer}"
    );
    assert!(
        skipped[0]["cause"].as_str().unwrap().starts_with(&format!(
            "host-capabilities-unread host={host} cause=capabilities exit=1 "
        )),
        "{answer}"
    );
    let log = std::fs::read_to_string(planted.join("lane-host.log")).unwrap();
    assert_eq!(log, "ORCH_LANE_HOST=vm capabilities\n");
}

#[test]
fn an_accountless_pi_successor_runs_on_the_pi_root_its_predecessor_kept() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let (_, bin, env, _) = walk_world(&runner, &[]);
    runner.tools = Some(bin);
    runner.env.extend(env);
    gated_on_drawn(&mut runner, recorded_line("pi"));
    let work = runner.state_dir().to_path_buf();
    let root = work.join("custom-pi-root");
    let home = work.join("operator-home");
    pi_root_marked(&root);
    pi_root_marked(&home.join(".pi/agent"));
    runner
        .env
        .push(("HOME".to_owned(), home.display().to_string()));
    let predecessor = walled_on(&runner, &server, "pi", &work.join("unused"), &root);
    let mut fleet = runner.fleet();
    fleet["controller"]["model"] = json!("openrouter/anthropic/claude-fable-5-1");
    fleet["controller"]
        .as_object_mut()
        .unwrap()
        .remove("account");
    runner.write_fleet(&fleet);
    let pane = fleet["controller"]["pane"].as_str().unwrap().to_owned();
    let answer = reply(&runner.run(&[
        "successor",
        "--fleet",
        "--cwd",
        &work.display().to_string(),
        "--predecessor",
        &pane,
        "--recover",
    ]));
    let result = &answer["result"];
    assert_eq!(answer["ok"], true, "{answer}");
    assert!(result["successor"]["account"].is_null(), "{answer}");
    runner.transfer_started_env(
        &json!({
            "op": "request-transfer",
            "cause": "live",
            "expected": result["expected"],
            "successor": result["successor"],
        }),
        &[(
            "AGENT_RUNTIME_HARNESS_BINARIES",
            &format!("pi={}", fixtures().join("stub-record/pi").display()),
        )],
    );
    let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
    assert!(live(predecessor.pid()), "{intent}");
    let launched = launch_record(&work);
    assert_eq!(
        launched["env"]["PI_CODING_AGENT_DIR"],
        root.display().to_string(),
        "{launched} {intent}"
    );
}

#[test]
fn a_reconcile_of_an_opened_successor_writes_no_trust_record_and_asks_no_gate() {
    for harness in ["claude", "copilot"] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, "stub-confirm");
        runner.verify = Some(1);
        runner.init_fleet();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        runner
            .env
            .push(("HOME".to_owned(), home.display().to_string()));
        let account = dir.path().join("account");
        std::fs::create_dir_all(&account).unwrap();
        if harness == "copilot" {
            copilot_gate_passed(&mut runner, &account);
            runner.env.push((
                "AGENT_RUNTIME_HARNESS_BINARIES".to_owned(),
                format!("copilot={}", stub("stub-confirm").display()),
            ));
        }
        let since = now_ms();
        let pane = server.open_stub(
            "overseer",
            "stub-confirm",
            runner.state_dir(),
            runner.state_dir(),
        );
        server.await_composer(&pane);
        let idle = server.open_idle("predecessor", runner.state_dir());
        let pid = server.pane_pid(&pane);
        let mut ph = phase("window-opened", &server, &pane, since, None);
        ph["identity"] = json!({"pid": pid, "start": start_of(pid)});
        // The home the runner's launch recorded, where its sessions are.
        ph["home"] = json!(runner.state_dir().display().to_string());
        let mut fleet = runner.fleet();
        fleet["controller"] =
            overseer_record(GONE_PID as u32, "ticks:1", &server, runner.state_dir());
        fleet["controller"]["pane"] = json!(idle);
        fleet["controller"]["server_start"] = json!(server.start);
        let mut successor = pending(runner.state_dir());
        successor["harness"] = json!(harness);
        successor["account"] = json!(account.display().to_string());
        successor.as_object_mut().unwrap().remove("home");
        fleet["controller"]["pending"] = successor;
        let mut intent = transfer_intent(Some(ph), None);
        intent["obligations"] = json!({
            "standing": [
                transfer_marker(intent.get("phase")),
                {"kind": "pane", "pane": pane, "server": server.pid, "server_start": server.start, "role": "runner"},
                {"kind": "process", "pid": pid, "start": start_of(pid), "role": "runner"},
            ],
            "discharged": [{"obligation": {"kind": "receipt"}, "by": "receipt-read", "role": "runner"}],
        });
        fleet["intents"] = json!([intent]);
        runner.write_fleet(&fleet);
        let report = runner.reconcile_one();
        let written: Vec<String> = [".claude.json", "settings.json", "extensions"]
            .iter()
            .filter(|name| account.join(name).exists())
            .map(|name| (*name).to_owned())
            .collect();
        assert_eq!(written, Vec::<String>::new(), "{harness}: {report}");
        let asked = runner.state_dir().join("gate-tools/kendex.log").exists();
        assert!(!asked, "{harness}: {report}");
        if harness == "claude" {
            assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
            assert_eq!(
                runner.fleet()["controller"]["home"],
                runner.state_dir().display().to_string(),
                "the published home is the one the launch recorded"
            );
        }
    }
}

#[test]
fn a_marks_succession_leaves_the_account_a_rate_mark_spends_and_keeps_one_a_context_mark_can_keep()
{
    // The case, the accounts, the preference set (none: unset), the context
    // reading the marks judge and the account the successor spends.
    type Case<'a> = (&'a str, Vec<Value>, Option<&'a str>, &'a str, &'a str);
    let mut fast = measured_account("eclaude", 40);
    fast["usage_rate_pct_per_min"] = json!(2.0);
    let mut unread = measured_account("eclaude", 10);
    unread["status"] = json!("unreachable");
    unread["headroom_pct"] = Value::Null;
    unread["wall"] = Value::Null;
    let mut codex = measured_account("ccodex", 20);
    codex["harness"] = json!("codex");
    let mut burning = measured_account("eclaude", 40);
    burning["usage_rate_pct_per_min"] = json!(2.0);
    let cases: [Case; 6] = [
        (
            "rate",
            vec![fast.clone(), measured_account("bclaude", 70)],
            Some("claude:opus:high"),
            "100000:1000000",
            "bclaude",
        ),
        (
            "rate, empty preference",
            vec![fast, measured_account("bclaude", 70)],
            Some(""),
            "100000:1000000",
            "bclaude",
        ),
        (
            "context, unmeasured caller",
            vec![unread, measured_account("bclaude", 99)],
            Some("claude:opus:high"),
            "950000:1000000",
            "eclaude",
        ),
        (
            "context, caller with room",
            vec![
                measured_account("eclaude", 50),
                measured_account("bclaude", 10),
            ],
            None,
            "950000:1000000",
            "eclaude",
        ),
        (
            "context, caller at its trigger",
            vec![measured_account("eclaude", 97), codex],
            Some("claude:standard:high,codex:gpt-6.1-sol:high"),
            "950000:1000000",
            "ccodex",
        ),
        (
            "context, caller's rate mark due too",
            vec![burning, measured_account("bclaude", 70)],
            None,
            "950000:1000000",
            "bclaude",
        ),
    ];
    for (case, rows, preference, context, account) in cases {
        let mut world = MarksWorld::new();
        world.plant(None, &rows);
        world.write_fleet(&world.dir("eclaude"));
        let mut extra = vec![("ORCH_OVERSEER_WALL_MINUTES", "30")];
        if let Some(preference) = preference {
            extra.push(("AGENT_RUNTIME_CONTROLLER_PREFERENCE", preference));
        }
        let reached = world.marks(&["--context", context], &extra);
        let kind = reached["kind"].as_str().unwrap_or_default().to_owned();
        let cwd = world.path().display().to_string();
        let out = world.run(
            &[
                "successor",
                "--fleet",
                "--cwd",
                &cwd,
                "--predecessor",
                "%1",
                "--mark",
                &kind,
            ],
            &extra,
        );
        let answer = reply(&out);
        assert_eq!(
            answer["result"]["successor"]["account"],
            json!(world.dir(account)),
            "{case}: {reached} {answer} {}",
            stderr(&out)
        );
    }
}

/// An account a failed attempt left unproved is no successor while its
/// mark holds. At a context mark the caller's own account with room is
/// kept, and once it is unproved the walk passes it; at a headroom mark the
/// walk's best account is chosen, and once that one is unproved too the
/// walk names the next. A mark past its hold, one with no stamp and one
/// whose stamp does not read as one hold nothing: the best account is
/// walked again.
#[test]
fn an_unproved_mark_holds_its_account_out_of_the_walk_until_it_expires() {
    let mut world = MarksWorld::new();
    world.plant(
        None,
        &[
            measured_account("eclaude", 50),
            measured_account("bclaude", 10),
            measured_account("aclaude", 60),
        ],
    );
    world.write_fleet(&world.dir("eclaude"));
    let cwd = world.path().display().to_string();
    let chosen = |mark: &str| {
        let out = world.run(
            &[
                "successor",
                "--fleet",
                "--cwd",
                &cwd,
                "--predecessor",
                "%1",
                "--mark",
                mark,
            ],
            &[],
        );
        let answer = reply(&out);
        assert_eq!(answer["ok"], true, "{answer} {}", stderr(&out));
        answer["result"]["successor"]["account"].clone()
    };
    let state = world.path().join(agent_runtime::record::FLEET_FILE_NAME);
    let fresh = json!(agent_runtime::clock::iso_utc(now_secs()));
    let unprove = |aliases: &[&str], at: &Value| {
        let mut fleet: Value = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
        fleet["controller"]["unproved"] = aliases
            .iter()
            .map(|alias| {
                let mut entry = json!({
                    "account": world.dir(alias),
                    "note": "successor-not-ready",
                    "cause": null,
                });
                if !at.is_null() {
                    entry["at"] = at.clone();
                }
                entry
            })
            .collect();
        std::fs::write(&state, serde_json::to_vec(&fleet).unwrap()).unwrap();
    };
    assert_eq!(chosen("context"), json!(world.dir("eclaude")), "kept");
    assert_eq!(chosen("headroom"), json!(world.dir("bclaude")), "the best");
    unprove(&["eclaude"], &fresh);
    assert_eq!(
        chosen("context"),
        json!(world.dir("bclaude")),
        "the caller's own unproved account is not kept"
    );
    unprove(&["eclaude", "bclaude"], &fresh);
    assert_eq!(
        chosen("headroom"),
        json!(world.dir("aclaude")),
        "the unproved best account passed"
    );
    let expired = json!(agent_runtime::clock::iso_utc(now_secs() - 1801));
    for (case, at) in [
        ("past its hold", expired),
        ("unstamped", Value::Null),
        ("unreadable stamp", json!("yesterday")),
    ] {
        unprove(&["eclaude", "bclaude"], &at);
        assert_eq!(chosen("headroom"), json!(world.dir("bclaude")), "{case}");
    }
}

/// The launch starts with no fleet state, which its first step makes, and
/// names the caller's permission words as the controller's `extra_args`:
/// they reach the harness's argv and the record's line alike, and neither
/// carries a bypass word.
#[test]
fn a_first_launch_under_the_native_posture_opens_with_no_bypass_word_in_its_argv() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    // The state directory is its own checkout root, so the runtime reads no
    // settings file of the repository these tests run under.
    let git = program("git")
        .args([
            "-C",
            &runner.state_dir().display().to_string(),
            "init",
            "-q",
        ])
        .output()
        .unwrap();
    assert!(git.status.success(), "git init: {}", stderr(&git));
    let (scripts, bin, env, work) = walk_world(&runner, &[measured_account("aclaude", 5)]);
    let opened = workflow_launch(
        &runner,
        &scripts,
        &bin,
        &env,
        &work,
        "claude",
        "fable",
        &stub("stub-record"),
    )
    .env("AGENT_RUNTIME_LAUNCH_PERMISSION", "native")
    .words(&["--permission-mode", "dontAsk"])
    .run();
    let state = runner
        .state_dir()
        .join(agent_runtime::record::FLEET_FILE_NAME);
    let started = opened.started();
    if started["outcome"] == "confirmed" {
        stop_live_watch(&runner, &state);
    }
    assert_eq!(
        started["outcome"],
        "confirmed",
        "{started}\n{}",
        stderr(opened.op())
    );
    let overseer = runner.fleet()["controller"].clone();
    assert_eq!(overseer["permission"], "native", "{overseer}");
    let argv = argv_of(&launch_record(&work));
    assert!(
        argv.windows(2)
            .any(|w| w == ["--permission-mode", "dontAsk"]),
        "the caller's permission words reach the launch: {argv:?}"
    );
    assert!(
        !argv.iter().any(|a| a == "--dangerously-skip-permissions"),
        "no bypass word under the native posture: {argv:?}"
    );
    assert_eq!(
        overseer["extra_args"],
        json!(["--permission-mode", "dontAsk"]),
        "the caller's permission words stand on the record: {overseer}"
    );
}

/// A second session on the server, as a person's server holds others: a
/// runner that ends the fleet session it ran alone in, its shell exec'd
/// away, leaves the server standing for the close that reads its window.
fn hold_server(server: &Server) {
    let held = tmux(&server.socket, &["new-session", "-d", "-s", "bystander"]);
    assert!(held.status.success(), "new-session: {}", stderr(&held));
}

/// What holds `pane`'s terminal, as tmux names it.
fn foreground_name(server: &Server, pane: &str) -> String {
    let out = tmux(
        &server.socket,
        &[
            "display-message",
            "-p",
            "-t",
            pane,
            "#{pane_current_command}",
        ],
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// The fleet session's windows, each as its pane and its name, in window
/// order.
fn session_windows(server: &Server) -> Vec<(String, String)> {
    let out = tmux(
        &server.socket,
        &[
            "list-windows",
            "-t",
            &format!("={}", server.session),
            "-F",
            "#{pane_id}\t#{window_name}",
        ],
    );
    assert!(out.status.success(), "list-windows: {}", stderr(&out));
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|line| {
            let (pane, name) = line.split_once('\t').expect("two fields");
            (pane.to_owned(), name.to_owned())
        })
        .collect()
}

/// The fleet session as fleet opens a repository's: one window, an idle
/// shell named `shell`. Answers the shell's pane.
fn shell_session(server: &Server) -> String {
    let shell = server.session_panes()[0].clone();
    let named = tmux(&server.socket, &["rename-window", "-t", &shell, "shell"]);
    assert!(named.status.success(), "rename-window: {}", stderr(&named));
    wait_until("the session's shell is idle", SETTLE, || {
        foreground_name(server, &shell) == "bash"
    });
    shell
}

/// A controller launched over a session whose one window is an idle shell
/// named `shell` opens its own window, named `overseer`, and the shell's
/// window closes once the controller is published, so the session holds
/// that one window: for a start and for a transfer whose record names a
/// pane on a server since restarted alike. A record naming a pane on the
/// session's own server names the predecessor's, whose window the
/// retirement closes, and the shell stands beside the controller's window.
#[test]
fn a_controller_launched_over_the_sessions_idle_shell_leaves_its_window_alone_unless_the_record_names_a_pane_on_that_server()
 {
    struct Row {
        name: &'static str,
        /// The controller record planted before the launch, none for a
        /// fleet that never started one.
        plant: fn(&Server, &Runner) -> Option<Value>,
        /// A dead-cause transfer over the planted record, else a start.
        transfer: bool,
        shell_stands: bool,
    }
    let rows = [
        Row {
            name: "start, no controller recorded",
            plant: |_, _| None,
            transfer: false,
            shell_stands: false,
        },
        Row {
            name: "transfer, the record's server restarted",
            plant: |server, runner| {
                let mut record = record_on(server, runner.state_dir(), "%99", None);
                record["server"] = json!("1");
                record["server_start"] = json!(1);
                record["exit"] = json!({"status": 0, "run": {"generation": 3}});
                Some(record)
            },
            transfer: true,
            shell_stands: false,
        },
        Row {
            name: "start, the record naming a pane on this server",
            plant: |server, runner| {
                let out = tmux(
                    &server.socket,
                    &[
                        "new-session",
                        "-d",
                        "-s",
                        "bystander",
                        "-P",
                        "-F",
                        "#{pane_id}",
                    ],
                );
                assert!(out.status.success(), "new-session: {}", stderr(&out));
                let pane = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                await_named(server, &pane, "bash");
                Some(record_on(server, runner.state_dir(), &pane, None))
            },
            transfer: false,
            shell_stands: true,
        },
    ];
    for row in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let shell = shell_session(&server);
        let record = (row.plant)(&server, &runner);
        if let Some(record) = &record {
            plant(&runner, record.clone());
        }
        let pane = match (&record, row.transfer) {
            (Some(record), true) => {
                runner.transfer_started(&request_for(record, runner.state_dir(), "dead"));
                let intent = runner.wait_intent_settled("request-transfer:", SETTLE);
                assert_eq!(intent["outcome"], "confirmed", "{}: {intent}", row.name);
                runner.fleet()["controller"]["pane"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            }
            (_, false) => started_controller(&runner),
            (None, true) => unreachable!("a transfer row plants its record"),
        };
        let mut expected = vec![(pane, "overseer".to_owned())];
        if row.shell_stands {
            expected.insert(0, (shell, "shell".to_owned()));
        }
        assert_eq!(session_windows(&server), expected, "{}", row.name);
    }
}

/// A start beside a pane that is not an idle shell opens a window of its
/// own and leaves that pane as it stood: the session's shell running a
/// command, replaced by one, or running a shell as its job, or a second
/// window standing.
#[test]
fn a_start_beside_a_busy_shell_or_a_second_window_opens_its_own_window() {
    // (what the session's shell is given, what then holds its terminal)
    let cases = [
        (Some("sleep 600"), "sleep"),
        (Some("exec sleep 600"), "sleep"),
        (Some("sh -c 'read line'"), "sh"),
        (None, ""),
    ];
    for (line, holder) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let runner = suite_runner(&server, "stub-confirm");
        runner.init_fleet();
        let shell = server.session_panes()[0].clone();
        match line {
            Some(line) => {
                server.send_line(&shell, line);
                wait_until("the job holds the shell's terminal", SETTLE, || {
                    foreground_name(&server, &shell) == holder
                });
            }
            None => {
                server.open_shell_window("second", dir.path());
            }
        }
        let before = server.session_panes();
        let pane = started_controller(&runner);
        let after = server.session_panes();
        assert_eq!(after.len(), before.len() + 1, "{line:?}: {after:?}");
        assert!(!before.contains(&pane), "{line:?}: its own window");
        assert!(after.contains(&shell), "{line:?}: the shell stands");
        if line.is_some() {
            assert_eq!(
                foreground_name(&server, &shell),
                holder,
                "{line:?}: the job still holds the shell"
            );
        }
    }
}

/// A start over the session's idle shell abandoned before its controller is
/// published leaves the session standing with that shell, its window
/// untouched: the launch line refused before its paste, or the runner
/// exiting at once.
#[test]
fn a_start_abandoned_before_its_publication_leaves_the_sessions_shell_standing() {
    struct Row {
        name: &'static str,
        stub: &'static str,
        /// Refuse the paste of the launch line.
        refuse_paste: bool,
        note: &'static str,
    }
    let rows = [
        Row {
            name: "launch line refused",
            stub: "stub-confirm",
            refuse_paste: true,
            note: "launch-line-unsent",
        },
        Row {
            name: "runner exits at once",
            stub: "stub-fail",
            refuse_paste: false,
            note: "successor-exited",
        },
    ];
    for row in rows {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = suite_runner(&server, row.stub);
        runner.init_fleet();
        if row.refuse_paste {
            let tools = runner.state_dir().join("refusing-tools");
            std::fs::create_dir(&tools).unwrap();
            write_executable(
                &tools.join("tmux"),
                format!(
                    "#!/bin/sh\nfor arg in \"$@\"; do\n  if [ \"$arg\" = load-buffer ]; then\n    echo 'refused: load-buffer' >&2\n    exit 1\n  fi\ndone\nexec '{}' \"$@\"\n",
                    which_tmux()
                ),
            );
            runner.tools = Some(tools);
        }
        let shell = shell_session(&server);
        let pid = server.pane_pid(&shell);
        let report = effect_report(&runner.op_fleet(&json!({
            "op": "start-controller",
            "controller": pending(runner.state_dir()),
        })));
        assert_eq!(
            report["intent"]["outcome"], "failed",
            "{}: {report}",
            row.name
        );
        assert_eq!(
            report["intent"]["observation"]["note"], row.note,
            "{}: {report}",
            row.name
        );
        assert_eq!(
            session_windows(&server),
            vec![(shell.clone(), "shell".to_owned())],
            "{}",
            row.name
        );
        assert_eq!(
            server.pane_pid(&shell),
            pid,
            "{}: the shell untouched",
            row.name
        );
    }
}

/// A stop of a controller alone in its session gives its pane back as the
/// session's shell: kendex never ends a session it did not make. The next
/// start closes that shell once it is published: one window across the
/// start, the stop and the start.
#[test]
fn a_stop_of_a_controller_alone_leaves_its_sessions_shell_and_the_next_start_closes_it() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let first = started_controller(&runner);
    assert_eq!(server.session_panes(), vec![first.clone()]);
    runner.op_fleet(&json!({"op": "stop-controller"}));
    let intent = runner.wait_intent_settled("stop-controller:", SETTLE);
    assert_eq!(intent["outcome"], "confirmed", "{intent}");
    assert_eq!(
        server.session_panes(),
        vec![first.clone()],
        "the session's one window stands"
    );
    wait_until("the window holds an idle shell", SETTLE, || {
        foreground_name(&server, &first) == "bash"
    });
    let next = started_controller(&runner);
    assert_ne!(next, first, "the next start opens its own window");
    assert_eq!(server.session_panes(), vec![next], "one window stands");
}

/// A start an earlier runtime left at `opening` over the session's idle
/// shell it typed into (`adopted`), its job ended before its line ran
/// there, is failed by the reconcile once the launch bound has passed, and
/// the shell is left as it stands: no receipt ever made it the effect's
/// own.
#[test]
fn a_start_ended_before_its_line_ran_in_the_idle_shell_fails_and_leaves_the_shell() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.verify = Some(1);
    runner.init_fleet();
    let shell = server.session_panes()[0].clone();
    let pid = server.pane_pid(&shell);
    let mut opening = opening_phase(&server, now_ms() - 5_000, Some(&shell));
    opening["adopted"] = json!(true);
    let mut fleet = runner.fleet();
    fleet["controller"] = json!({"pending": pending(runner.state_dir())});
    fleet["intents"] = json!([{
        "id": "start-controller:overseer:0:1-1",
        "op": "start-controller",
        "target": "overseer:0",
        "created_at": "2026-01-29T15:20:00Z",
        "outcome": "not-started",
        "phase": opening,
        "obligations": {"standing": [{"kind": "receipt", "role": "runner"}], "discharged": []},
    }]);
    runner.write_fleet(&fleet);
    let report = runner.reconcile_one();
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["note"], "nothing-registered",
        "{report}"
    );
    assert_eq!(report["intent"]["observation"]["cause"], "pane-kept");
    assert_eq!(server.session_panes(), vec![shell.clone()]);
    assert_eq!(server.pane_pid(&shell), pid, "the shell is untouched");
}

#[test]
fn an_ended_transfer_opening_settles_on_its_saved_socket() {
    let dir = tempfile::tempdir().unwrap();
    let other_dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let other = Server::start(other_dir.path(), "fleet");
    let mut runner = suite_runner(&server, "stub-confirm");
    runner.init_fleet();
    let predecessor = Owned::sleep();
    plant_transfer(&runner, &server, predecessor.pid(), &predecessor.start());
    let pane = server.open_stub(
        "successor",
        "stub-confirm",
        runner.state_dir(),
        runner.state_dir(),
    );
    server.await_composer(&pane);
    let pid = server.pane_pid(&pane);
    let keep = tmux(
        &server.socket,
        &["set-option", "-p", "-t", &pane, "remain-on-exit", "on"],
    );
    assert!(keep.status.success(), "{}", stderr(&keep));
    let id = agent_runtime::process::Identity {
        pid,
        start: start_of(pid),
    };
    assert!(matches!(
        agent_runtime::process::stop_identities(&[id], secs(3)).unwrap(),
        agent_runtime::process::Stop::Stopped { .. },
    ));
    wait_until("tmux holds the dead opening", SETTLE, || {
        tmux(
            &server.socket,
            &["display-message", "-p", "-t", &pane, "#{pane_dead}"],
        )
        .stdout
            == b"1\n"
    });
    let mut fleet = runner.fleet();
    let opening = opening_phase(&server, now_ms(), Some(&pane));
    let mut intent = transfer_intent(Some(opening), None);
    intent["obligations"]["standing"][0] = transfer_marker(None);
    let id = intent["id"].as_str().unwrap();
    plant_receipt(&runner, id, &pane, pid);
    fleet["intents"] = json!([intent]);
    runner.write_fleet(&fleet);
    runner.server_socket = other.socket.clone();

    let untouched = other.panes();
    let settled = runner.reconcile_one();
    assert_eq!(settled["intent"]["outcome"], "failed", "{settled}");
    assert_eq!(settled["intent"]["observation"]["note"], "harness-exited");
    assert!(!server.panes().contains(&pane));
    assert_eq!(other.panes(), untouched);
    assert!(live(predecessor.pid()));
    assert_eq!(runner.fleet()["controller"]["generation"], 3);
}
