//! The hand-over's verbs at the `agent-runtime` command line: each runs the
//! built binary over a controller record this harness writes, in a world of
//! its own that holds what lies behind every guard: a root no git walk
//! leaves, a tmux stand-in that answers no server, a mailbox program that
//! records each notice, and nothing set but what the row names.

use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

#[path = "account_planters.rs"]
mod account_planters;
#[path = "isolation.rs"]
mod isolation;
use account_planters::{account_fixtures, plant_listing};
use isolation::*;

const FLEET: &str = include_str!("fixtures/workflow-state-oversee.json");
/// The server the fixture's controller record names.
const FIXTURE_SOCKET: &str = "\"server_socket\": \"/tmp/tmux-1000/default\"";
const MAIL_PROGRAM: &str = ".agents/skills/mailbox/scripts/lane-mail";

fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_agent-runtime"))
}

/// A row's world under a temporary root below git's ceiling: `bin/tmux`
/// logs every call to `tmux.log` and answers that no server runs, so the
/// code behind a removed guard asks no real server; `mail/lane-mail` logs
/// every notice to `mail.log`; `mail-root` and `tmux.sock` are the mailbox
/// root and the server the row's requests name. Dropping it waits for every
/// process whose command line names the root and kills what is left.
struct World {
    dir: tempfile::TempDir,
}

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::create_dir_all(root.join("mail-root")).unwrap();
        write_executable(
            &root.join("bin/tmux"),
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\necho 'no server running on stand-in' >&2\nexit 1\n",
                root.join("tmux.log").display()
            ),
        );
        let world = World { dir };
        world.mailbox(&world.mail_program(), &world.root().join("mail.log"));
        world
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    /// A mailbox program at `program` that appends each call to `log`.
    fn mailbox(&self, program: &Path, log: &Path) {
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        write_executable(
            program,
            format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n", log.display()),
        );
    }

    fn mail_program(&self) -> PathBuf {
        self.root().join("mail/lane-mail")
    }

    fn socket(&self) -> PathBuf {
        self.root().join("tmux.sock")
    }

    /// The flags naming the world's mailbox and server.
    fn reach(&self) -> Vec<String> {
        vec![
            "--mail-program".to_owned(),
            self.mail_program().display().to_string(),
            "--mail-root".to_owned(),
            self.root().join("mail-root").display().to_string(),
            "--socket".to_owned(),
            self.socket().display().to_string(),
        ]
    }

    /// The fixture record at `path` with `fleet`'s text, its recorded server
    /// the world's.
    fn record(&self, path: &Path, fleet: &str) -> String {
        let text = fleet.replacen(
            FIXTURE_SOCKET,
            &format!("\"server_socket\": \"{}\"", self.socket().display()),
            1,
        );
        assert!(
            !text.contains("/tmp/tmux-"),
            "the record names a server outside the world"
        );
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, &text).unwrap();
        text
    }

    fn log(&self, name: &str) -> String {
        std::fs::read_to_string(self.root().join(name)).unwrap_or_default()
    }

    /// `agent-runtime controller <args>` in `cwd` under the isolated
    /// environment, the stand-in tmux first on `PATH`, tmux's default
    /// socket directory and the home inside the world, and the pairs the
    /// row names.
    fn controller(&self, cwd: &Path, args: &[String], pairs: &[(&str, &str)]) -> Output {
        let mut command = program(binary());
        command
            .arg("controller")
            .args(args)
            .current_dir(cwd)
            .env("PATH", tool_path(&[&self.root().join("bin")]))
            .env("TMUX_TMPDIR", self.root())
            .env("HOME", self.root());
        for (key, value) in pairs {
            command.env(key, value);
        }
        command.output().unwrap()
    }

    /// The processes other than this one whose command line names the root.
    fn naming(&self) -> Vec<u32> {
        let root = self.root().as_os_str().as_encoded_bytes().to_vec();
        let own = std::process::id();
        std::fs::read_dir("/proc")
            .map(|entries| {
                entries
                    .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
                    .filter(|pid| *pid != own && names(*pid, &root))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Whether `pid`'s command line holds `root`.
fn names(pid: u32, root: &[u8]) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .is_ok_and(|line| line.windows(root.len()).any(|w| w == root))
}

impl Drop for World {
    fn drop(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.naming().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        let root = self.root().as_os_str().as_encoded_bytes().to_vec();
        for pid in self.naming() {
            // Signalled only while its command line still names the root,
            // so a reused pid is never touched.
            if names(pid, &root) {
                let _ = std::process::Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .output();
            }
        }
    }
}

/// The refusal's key and its fields as the reply carries them.
fn refusal(out: &Output) -> (String, Value) {
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["ok"], false);
    (
        reply["refusal"]["key"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        reply["refusal"]["fields"].clone(),
    )
}

fn field<'a>(fields: &'a Value, name: &str) -> Option<&'a str> {
    fields
        .as_array()?
        .iter()
        .find(|pair| pair[0] == name)
        .and_then(|pair| pair[1].as_str())
}

/// The fixture controller as the requester saw it.
fn expected() -> Value {
    json!({
        "server": "41020",
        "server_start": 1769590000,
        "pane": "%7",
        "generation": 3,
        "launch_line": "cd /home/u/dev/kendex && CLAUDE_CONFIG_DIR=/home/u/.claude-lanes/a1 claude --model claude-opus-5-5 --effort high",
        "cwd": "/home/u/dev/kendex",
    })
}

fn successor() -> Value {
    json!({
        "harness": "codex",
        "account": "/a/c2",
        "model": "gpt-5.5-codex",
        "cwd": "/r",
        "handoff": "tmp/handoffs/H.md",
    })
}

/// A transfer the hand-over admits: its predecessor read dead, its brief
/// and handoff named.
fn dead_transfer() -> Value {
    json!({"expected": expected(), "successor": successor(), "brief_file": "/r/brief.md", "cause": "dead"})
}

fn write(path: &Path, value: &Value) -> PathBuf {
    std::fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    path.to_path_buf()
}

/// `words` as owned arguments with the record and, where named, the
/// request file.
fn args(words: &[&str], record: &Path, request: Option<&Path>) -> Vec<String> {
    let mut args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
    args.extend(["--record".to_owned(), record.display().to_string()]);
    if let Some(path) = request {
        args.extend(["--request".to_owned(), path.display().to_string()]);
    }
    args
}

/// A request the hand-over refuses before any intent writes nothing: a
/// transfer under the switched-off succession, a start or a transfer that
/// names no brief, a transfer on a record another writer moved, a stop with
/// no controller recorded. Each refusal is keyed as the contract names it,
/// the record keeps its bytes, and no server is asked and no notice sent.
#[test]
fn a_request_the_hand_over_refuses_before_any_intent_writes_nothing() {
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    let dead = |mut request: Value| {
        request["cause"] = json!("dead");
        request
    };
    let transfer =
        json!({"expected": expected(), "successor": successor(), "brief_file": "/r/brief.md"});
    let mut moved = expected();
    moved["pane"] = json!("%9");
    let no_overseer = FLEET.replacen("\"controller\"", "\"overseer_was\"", 1);
    // (verb, record, request, settings, refusal key, a field it names)
    type Row<'a> = (
        &'a str,
        &'a str,
        Option<Value>,
        Vec<(&'a str, &'a str)>,
        &'a str,
        Option<(&'a str, &'a str)>,
    );
    let rows: Vec<Row> = vec![
        (
            "transfer",
            FLEET,
            Some(dead(transfer.clone())),
            vec![("AGENT_RUNTIME_CONTROLLER_SUCCESSION", "off")],
            "succession-off",
            None,
        ),
        (
            "transfer",
            FLEET,
            Some(dead(
                json!({"expected": expected(), "successor": successor()}),
            )),
            vec![],
            "brief-missing",
            Some(("field", "brief_file")),
        ),
        (
            "start",
            FLEET,
            Some(
                json!({"controller": {"harness": "codex", "cwd": "/r"}, "brief_file": "/r/brief.md"}),
            ),
            vec![],
            "brief-missing",
            Some(("field", "handoff")),
        ),
        (
            "transfer",
            FLEET,
            Some(dead(
                json!({"expected": moved, "successor": successor(), "brief_file": "/r/brief.md"}),
            )),
            vec![],
            "overseer-changed",
            Some(("fields", "pane")),
        ),
        ("stop", &no_overseer, None, vec![], "overseer-missing", None),
    ];
    for (verb, fleet, request, pairs, key, named) in rows {
        let text = world.record(&record, fleet);
        let request_path = request.map(|r| write(&world.root().join("request.json"), &r));
        let mut words = args(&[verb], &record, request_path.as_deref());
        words.extend(world.reach());
        let out = world.controller(world.root(), &words, &pairs);
        let (found, fields) = refusal(&out);
        assert_eq!(
            found,
            key,
            "{verb}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        if let Some((name, value)) = named {
            assert_eq!(field(&fields, name), Some(value), "{verb} {key}: {fields}");
        }
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            text,
            "{verb} {key}"
        );
    }
    assert_eq!(
        world.log("tmux.log"),
        "",
        "a refused request asks no server"
    );
    assert_eq!(
        world.log("mail.log"),
        "",
        "a refused request sends no notice"
    );
}

#[test]
fn malformed_departed_servers_refuse_a_transfer_before_reserving_it() {
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    let request = write(&world.root().join("request.json"), &dead_transfer());
    let mut words = args(&["transfer"], &record, Some(&request));
    words.extend(world.reach());
    let endpoint = json!({"socket": world.socket(), "pid": 123, "start": 456});
    let mut conflict = endpoint.clone();
    conflict["start"] = json!(457);
    for (retained, expected) in [
        (
            json!([{"socket": "", "pid": 123, "start": 456}]),
            "lane-tmux-endpoint-invalid",
        ),
        (json!([endpoint, conflict]), "lane-tmux-endpoint-conflict"),
        (json!({"socket": world.socket()}), "record-shape"),
        (Value::Null, "record-shape"),
    ] {
        let mut fleet: Value = serde_json::from_str(FLEET).unwrap();
        fleet["lane_tmux_servers"] = retained;
        let before = world.record(&record, &serde_json::to_string_pretty(&fleet).unwrap());
        let (key, _) = refusal(&world.controller(world.root(), &words, &[]));
        assert_eq!(key, expected);
        assert_eq!(std::fs::read_to_string(&record).unwrap(), before);
    }
    assert!(world.log("tmux.log").is_empty());
    assert!(world.log("mail.log").is_empty());
}

/// A request that names no mailbox, or no server where its record names
/// none, is refused before any intent, job or server: its key names what
/// is missing, the record keeps its bytes, no server is asked and no notice
/// sent. The detached job is held to the same, so a job started by hand
/// with nothing named reaches nothing either.
#[test]
fn a_request_naming_no_mailbox_or_server_is_refused_before_any_intent() {
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    let request = write(&world.root().join("request.json"), &dead_transfer());
    let unbound = FLEET.replacen(FIXTURE_SOCKET, "\"server_socket\": null", 1);
    let reach = world.reach();
    let without = |flag: &str| -> Vec<String> {
        let at = reach.iter().position(|w| w == flag).unwrap();
        let mut words = reach.clone();
        words.drain(at..at + 2);
        words
    };
    // (verb, record text, request, reach flags, refusal key, field)
    type Row<'a> = (
        &'a str,
        &'a str,
        Option<&'a Path>,
        Vec<String>,
        &'a str,
        Option<&'a str>,
    );
    let rows: Vec<Row> = vec![
        (
            "transfer",
            FLEET,
            Some(&request),
            without("--mail-program"),
            "mailbox-unnamed",
            Some("mail_program"),
        ),
        (
            "transfer",
            FLEET,
            Some(&request),
            without("--mail-root"),
            "mailbox-unnamed",
            Some("mail_root"),
        ),
        (
            "stop",
            FLEET,
            None,
            vec![],
            "mailbox-unnamed",
            Some("mail_program"),
        ),
        (
            "transfer",
            &unbound,
            Some(&request),
            without("--socket"),
            "tmux-server-unnamed",
            None,
        ),
        (
            "reconcile",
            &unbound,
            None,
            without("--socket"),
            "tmux-server-unnamed",
            None,
        ),
    ];
    for (verb, fleet, request, flags, key, named) in rows {
        let text = world.record(&record, fleet);
        let mut words = args(&[verb], &record, request);
        words.extend(flags);
        let (found, fields) = refusal(&world.controller(world.root(), &words, &[]));
        assert_eq!(found, key, "{verb}: {fields}");
        assert_eq!(named, field(&fields, "field"), "{verb} {key}: {fields}");
        assert_eq!(std::fs::read_to_string(&record).unwrap(), text, "{verb}");
    }
    let mut job = args(&["job"], &record, None);
    job.extend([
        "--intent".to_owned(),
        "request-transfer:overseer:3:1-1".to_owned(),
    ]);
    let (found, fields) = refusal(&world.controller(world.root(), &job, &[]));
    assert_eq!(found, "mailbox-unnamed", "{fields}");
    assert_eq!(world.log("tmux.log"), "", "nothing named, no server asked");
    assert_eq!(world.log("mail.log"), "", "nothing named, no notice sent");
}

/// A job under a record that stands inside a checkout with a mailbox of its
/// own writes its owner notice only to the mailbox its request names, and
/// asks no server but the one named: the checkout the process stands in,
/// which the detached job inherits, is never where its notice goes.
#[test]
fn a_job_inside_a_checkout_notifies_only_the_mailbox_its_request_names() {
    let world = World::new();
    let checkout = world.root().join("checkout");
    std::fs::create_dir_all(&checkout).unwrap();
    let init = program("git")
        .args(["init", "-q"])
        .current_dir(&checkout)
        .output()
        .unwrap();
    assert!(init.status.success(), "{}", stderr(&init));
    world.mailbox(
        &checkout.join(MAIL_PROGRAM),
        &world.root().join("checkout-mail.log"),
    );
    let record = checkout.join("tmp/state/workflow-state-oversee.json");
    world.record(&record, FLEET);
    let request = write(&world.root().join("request.json"), &dead_transfer());
    let mut words = args(&["transfer"], &record, Some(&request));
    words.extend(world.reach());
    let out = world.controller(&checkout, &words, &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        reply["result"]["effect"]["started"], "transfer-started",
        "{reply}"
    );
    // The job's notice is its last act: read the record until the owed
    // notice is marked.
    let deadline = Instant::now() + Duration::from_secs(90);
    let intent = loop {
        let fleet: Value =
            serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
        let intent = fleet["intents"]
            .as_array()
            .and_then(|all| all.iter().find(|i| i["op"] == "request-transfer").cloned())
            .unwrap_or(Value::Null);
        let marked = intent["notice"]["owner"]
            .as_str()
            .is_some_and(|owner| owner != "owed");
        if marked {
            break intent;
        }
        assert!(
            Instant::now() < deadline,
            "the job never sent its notice: {intent}"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(intent["outcome"], "failed", "{intent}");
    assert_eq!(
        world.log("checkout-mail.log"),
        "",
        "the checkout's own mailbox took a notice"
    );
    let notices = world.log("mail.log");
    let named_root = format!("--root {}", world.root().join("mail-root").display());
    assert!(
        notices.lines().count() == 1
            && notices.contains("notice ")
            && notices.contains(&named_root),
        "{notices}"
    );
    let named_server = format!("-S {} ", world.socket().display());
    let calls = world.log("tmux.log");
    assert!(
        calls.lines().all(|call| call.starts_with(&named_server)),
        "a server the request does not name was asked: {calls}"
    );
}

/// The identity read: the recorded controller, whether it still runs (its
/// recorded harness process), the recorded start and the open controller
/// intents; with the caller group, how the record stands to the caller's
/// pane (bound on the caller's server started at the recorded start,
/// unstarted on a record with no start, other, none with no controller; a
/// record holding it under another member, `overseer` among them, has none),
/// whether the record's native identity admits the caller's session, and
/// the launch a model check is bound to. A record with no document refuses
/// `record-missing`; a server is asked only on the record's socket.
#[test]
fn controller_status_reads_the_record_and_how_it_stands_to_the_callers_pane() {
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    let started = 1769590000_u64;
    let session = "0f3d2c1b-9a8e-4d7c-b6a5-443322110000";
    let home = "/home/u/.claude-lanes/a1";
    let child = Reaped(
        std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap(),
    );
    let child = &child.0;
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", child.id())).unwrap();
    let ticks = stat
        .rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .nth(19)
        .unwrap()
        .to_owned();
    let running = FLEET
        .replacen("\"41388\"", &format!("\"{}\"", child.id()), 1)
        .replacen("ticks:9912345", &format!("ticks:{ticks}"), 1);
    let unstarted = FLEET.replacen("\"server_start\": 1769590000", "\"server_start\": null", 1);
    let no_overseer = FLEET.replacen("\"controller\"", "\"overseer_was\"", 1);
    let overseer_member = FLEET.replacen("\"controller\"", "\"overseer\"", 1);
    // (record, the start the caller's server answers, caller pane, caller
    // session, live, binding, native_match)
    type Row<'a> = (&'a str, u64, &'a str, &'a str, bool, Option<&'a str>, bool);
    let rows: Vec<Row> = vec![
        (
            &overseer_member,
            started,
            "%7",
            session,
            false,
            Some("none"),
            true,
        ),
        (FLEET, started, "", "", false, None, false),
        (FLEET, started, "%7", session, false, Some("bound"), true),
        (
            FLEET,
            started + 9,
            "%7",
            session,
            false,
            Some("other"),
            true,
        ),
        (FLEET, started, "%8", session, false, Some("other"), true),
        (FLEET, started, "%7", "another", false, Some("bound"), false),
        (
            &unstarted,
            started,
            "%7",
            "",
            false,
            Some("unstarted"),
            false,
        ),
        (
            &no_overseer,
            started,
            "%7",
            session,
            false,
            Some("none"),
            true,
        ),
        (&running, started, "", "", true, None, false),
    ];
    for (fleet, answer, pane, caller_session, live, binding, native) in rows {
        world.record(&record, fleet);
        write_executable(
            &world.root().join("bin/tmux"),
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$*\" in *display-message*) echo '41020 {answer}' ;; *) exit 1 ;; esac\n",
                world.root().join("tmux.log").display()
            ),
        );
        let mut words = args(&["status"], &record, None);
        if !pane.is_empty() {
            words.extend(
                [
                    "--server",
                    "41020",
                    "--pane",
                    pane,
                    "--harness",
                    "claude",
                    "--home",
                    home,
                ]
                .map(str::to_owned),
            );
            words.extend(["--session".to_owned(), caller_session.to_owned()]);
        }
        let out = world.controller(world.root(), &words, &[]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let result = serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone();
        let row = format!("{pane} {caller_session} {answer}: {result}");
        assert_eq!(result["live"], live, "{row}");
        assert_eq!(result["open_intents"], json!([]), "{row}");
        assert_eq!(result["binding"].as_str(), binding, "{row}");
        if fleet == no_overseer || fleet == overseer_member {
            assert_eq!(result["recorded"], Value::Null, "{row}");
            continue;
        }
        assert_eq!(result["recorded"]["generation"], 3, "{row}");
        assert_eq!(result["server_start"], world_start(fleet), "{row}");
        if binding.is_some() {
            assert_eq!(result["native_match"], native, "{row}");
            assert_eq!(result["model_launch"]["pane"], "%7", "{row}");
            assert_eq!(result["model_launch"]["generation"], 3, "{row}");
        }
    }
    let named_server = format!("-S {} ", world.socket().display());
    let calls = world.log("tmux.log");
    assert!(
        calls.lines().all(|call| call.starts_with(&named_server)),
        "a server the record does not name was asked: {calls}"
    );
    let (key, _) = refusal(&world.controller(
        world.root(),
        &args(&["status"], &world.root().join("absent.json"), None),
        &[],
    ));
    assert_eq!(key, "record-missing");
}

/// A child the row holds, ended and reaped when the row ends however it
/// ends.
struct Reaped(std::process::Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A tmux server on the world's socket started from `program`, a copy of
/// the `tmux` on this process's `PATH`, its one pane running a stub the
/// kernel names `claude`, the recorded harness; ended on drop by the `PATH`
/// tmux, the same build.
#[cfg(target_os = "linux")]
struct CopiedServer {
    tmux: PathBuf,
    socket: PathBuf,
    pid: u32,
    start: u64,
    pane: String,
    pane_pid: u32,
}

#[cfg(target_os = "linux")]
impl CopiedServer {
    fn start(world: &World, program: &Path) -> CopiedServer {
        let tmux = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|dir| dir.join("tmux"))
            .find(|path| path.is_file())
            .expect("a tmux on PATH");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        // Copied by a child, so no write descriptor of this process is
        // inherited by a sibling test's child when the copy is run.
        let copied = std::process::Command::new("cp")
            .arg(&tmux)
            .arg(program)
            .status()
            .unwrap();
        assert!(copied.success(), "the copy of {}", tmux.display());
        let stub = world.root().join("harness/claude");
        std::fs::create_dir_all(stub.parent().unwrap()).unwrap();
        write_executable(&stub, "#!/bin/sh\nread -r _\n");
        let socket = world.socket();
        let ask = |args: &[&str]| {
            let out = std::process::Command::new(program)
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", world.root())
                .env("SHELL", "/bin/sh")
                .arg("-S")
                .arg(&socket)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {}", stderr(&out));
            String::from_utf8(out.stdout).unwrap()
        };
        let exec = format!("exec {}", stub.display());
        ask(&["-f", "/dev/null", "new-session", "-d", "-s", "t", &exec]);
        let answer = ask(&[
            "display-message",
            "-p",
            "-t",
            "t",
            "#{pid} #{start_time} #{pane_id} #{pane_pid}",
        ]);
        let words: Vec<&str> = answer.split_whitespace().collect();
        let [pid, start, pane, pane_pid] = words[..] else {
            panic!("the server's answer: {answer:?}");
        };
        // The pane's process is the stub once its shell has exec'd it.
        let comm = format!("/proc/{pane_pid}/comm");
        let deadline = Instant::now() + Duration::from_secs(10);
        while std::fs::read_to_string(&comm).unwrap_or_default().trim() != "claude" {
            assert!(Instant::now() < deadline, "the pane never ran the stub");
            std::thread::sleep(Duration::from_millis(20));
        }
        CopiedServer {
            tmux,
            socket,
            pid: pid.parse().unwrap(),
            start: start.parse().unwrap(),
            pane: pane.to_owned(),
            pane_pid: pane_pid.parse().unwrap(),
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for CopiedServer {
    fn drop(&mut self) {
        let _ = std::process::Command::new(&self.tmux)
            .arg("-S")
            .arg(&self.socket)
            .arg("kill-server")
            .output();
    }
}

/// A controller whose server a tmux update left behind is read through that
/// server's own program, whatever `tmux` stands first on `PATH`: here a
/// stale client, answering as a tmux 3.4 client does a live tmux 3.8
/// server, and a reconcile heals the record's missing harness identity
/// through the same program. The program reads so after the update removed
/// it from disk. A server whose program is no tmux is asked through `PATH`,
/// and the stale client's answer is the version mismatch, never an
/// unreachable server, with the record left as it stood.
#[cfg(target_os = "linux")]
#[test]
fn a_live_controller_reads_through_its_servers_own_program_past_a_stale_client_on_path() {
    // (row, the program the server starts from, removed once it runs, the
    // cause the status and the heal refuse with)
    let rows: [(&str, &str, bool, Option<&str>); 3] = [
        ("own program", "tmux", false, None),
        ("own program removed", "tmux", true, None),
        (
            "no tmux",
            "multiplexer",
            false,
            Some("tmux-version-mismatch"),
        ),
    ];
    for (row, name, removed, refused) in rows {
        let world = World::new();
        write_executable(
            &world.root().join("bin/tmux"),
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\necho 'server exited unexpectedly' >&2\nexit 1\n",
                world.root().join("tmux.log").display()
            ),
        );
        let program = world.root().join("server-bin").join(name);
        let server = CopiedServer::start(&world, &program);
        if removed {
            std::fs::remove_file(&program).unwrap();
        }
        let fleet = FLEET
            .replacen("\"41020\"", &format!("\"{}\"", server.pid), 1)
            .replacen("1769590000", &server.start.to_string(), 1)
            .replacen("\"%7\"", &format!("\"{}\"", server.pane), 1)
            .replacen("    \"harness_pid\": \"41388\",\n", "", 1)
            .replacen("    \"harness_start\": \"ticks:9912345\",\n", "", 1)
            .replacen(
                "    \"harness\": \"claude\",\n",
                "    \"harness\": \"claude\",\n    \"permission\": \"bypass\",\n    \"extra_args\": [],\n",
                1,
            );
        assert!(
            !fleet.contains("harness_pid"),
            "{row}: no recorded identity"
        );
        assert!(
            fleet.contains("\"permission\""),
            "{row}: a recorded posture"
        );
        let record = world.root().join("workflow-state-oversee.json");
        world.record(&record, &fleet);
        let out = world.controller(world.root(), &args(&["status"], &record, None), &[]);
        let asked = world.log("tmux.log");
        match refused {
            None => {
                assert!(out.status.success(), "{row}: {}", stderr(&out));
                let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(reply["result"]["live"], true, "{row}: {reply}");
                assert_eq!(asked, "", "{row}: the stale client was asked");
            }
            Some(cause) => {
                let (key, fields) = refusal(&out);
                assert_eq!(key, "controller-unreadable", "{row}");
                assert_eq!(field(&fields, "cause"), Some(cause), "{row}: {fields}");
                assert_ne!(asked, "", "{row}: the client on PATH was asked");
            }
        }
        // The reconcile heals the identity the record lacks on the same
        // server, through the same program.
        let before = std::fs::read_to_string(&record).unwrap();
        let mut words = args(&["reconcile"], &record, None);
        words.extend(world.reach());
        let out = world.controller(world.root(), &words, &[]);
        assert!(out.status.success(), "{row}: {}", stderr(&out));
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        let healed = &reply["result"]["controller"];
        let after = std::fs::read_to_string(&record).unwrap();
        match refused {
            None => {
                assert_eq!(healed["healed"], true, "{row}: {reply}");
                let doc: Value = serde_json::from_str(&after).unwrap();
                assert_eq!(
                    doc["controller"]["harness_pid"], server.pane_pid,
                    "{row}: {after}"
                );
                // The heal keeps the recorded posture, never the one the
                // pane's harness, started with no permission word, spells.
                assert_eq!(doc["controller"]["permission"], "bypass", "{row}: {after}");
                assert_eq!(doc["controller"]["extra_args"], json!([]), "{row}: {after}");
                assert_eq!(
                    world.log("tmux.log"),
                    "",
                    "{row}: the stale client was asked"
                );
            }
            Some(cause) => {
                assert_eq!(healed["refusal"], cause, "{row}: {reply}");
                assert_eq!(after, before, "{row}: the record moved");
            }
        }
    }
}

/// The recorded start a fixture text carries.
fn world_start(fleet: &str) -> Value {
    serde_json::from_str::<Value>(fleet).unwrap()["controller"]["server_start"].clone()
}

/// The job a transfer or a stop runs in reads the request its launcher
/// wrote beside the record; an intent with none refuses before any claim
/// and the record keeps its bytes.
#[test]
fn a_job_with_no_request_written_for_its_intent_refuses_before_any_claim() {
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    let text = world.record(&record, FLEET);
    let mut words = args(&["job"], &record, None);
    words.extend([
        "--intent".to_owned(),
        "request-transfer:overseer:3:1-1".to_owned(),
    ]);
    words.extend(world.reach());
    let (key, fields) = refusal(&world.controller(world.root(), &words, &[]));
    assert_eq!(key, "io-failed", "{fields}");
    assert_eq!(
        field(&fields, "operation"),
        Some("read-job-request"),
        "{fields}"
    );
    assert_eq!(std::fs::read_to_string(&record).unwrap(), text);
}

/// The handoff's one header writer: the snapshot leads with its one `Start
/// here:` line naming the record's controller generation, the body below it
/// as written; a body that already carries a header is refused and the
/// handoff is left as it stood.
#[test]
fn the_handoff_is_written_under_one_header_naming_the_records_generation() {
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    world.record(&record, FLEET);
    let body = world.root().join("body.md");
    let handoff = world.root().join("handoffs/H.md");
    std::fs::write(&body, "## State\nall quiet\n").unwrap();
    let words = |body: &Path| {
        let mut words = args(&["handoff"], &record, None);
        words.extend([
            "--body".to_owned(),
            body.display().to_string(),
            "--handoff".to_owned(),
            handoff.display().to_string(),
        ]);
        words
    };
    let out = world.controller(world.root(), &words(&body), &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["result"]["generation"], 3);
    let written = std::fs::read_to_string(&handoff).unwrap();
    let headers: Vec<&str> = written
        .lines()
        .filter(|l| l.starts_with("Start here:"))
        .collect();
    assert_eq!(headers.len(), 1, "{written}");
    assert!(headers[0].ends_with(" generation=3"), "{written}");
    assert!(written.ends_with("## State\nall quiet\n"), "{written}");
    let headed = world.root().join("headed.md");
    std::fs::write(&headed, "Start here: 2026-01-01T00:00:00Z generation=2\n").unwrap();
    let (key, fields) = refusal(&world.controller(world.root(), &words(&headed), &[]));
    assert_eq!(key, "handoff-body-invalid");
    assert_eq!(field(&fields, "reason"), Some("header"), "{fields}");
    assert_eq!(std::fs::read_to_string(&handoff).unwrap(), written);
}

/// A live succession is admitted only on a snapshot of the generation its
/// requester saw: one written by `controller handoff` passes the admission
/// to the transition, whose compare-and-swap then refuses the pane the
/// requester named; a handoff with no header, another generation or two
/// headers refuses `handoff-stale` naming what it found, with nothing
/// written. A dead recovery asks no snapshot.
#[test]
fn a_live_succession_is_admitted_only_on_its_generations_snapshot() {
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    world.record(&record, FLEET);
    let handoff = world.root().join("handoffs/H.md");
    let body = world.root().join("body.md");
    std::fs::write(&body, "## State\nSession: live\n").unwrap();
    let mut written = args(&["handoff"], &record, None);
    written.extend([
        "--body".to_owned(),
        body.display().to_string(),
        "--handoff".to_owned(),
        handoff.display().to_string(),
    ]);
    let out = world.controller(world.root(), &written, &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let current = std::fs::read_to_string(&handoff).unwrap();
    let mut moved = expected();
    moved["pane"] = json!("%9");
    let mut pending = successor();
    pending["handoff"] = json!(handoff.display().to_string());
    let ask = |cause: &str| {
        let request = json!({
            "cause": cause,
            "expected": moved,
            "successor": pending,
            "brief_file": "/r/brief.md",
        });
        let path = write(&world.root().join("request.json"), &request);
        let mut words = args(&["transfer"], &record, Some(&path));
        words.extend(world.reach());
        refusal(&world.controller(world.root(), &words, &[]))
    };
    let (admitted, fields) = ask("live");
    assert_eq!(admitted, "overseer-changed", "{fields}");
    let before = std::fs::read_to_string(&record).unwrap();
    // (case, the handoff's text, what the refusal names as found)
    let rows: [(&str, Option<&str>, &str); 3] = [
        ("absent", None, "none"),
        (
            "another generation",
            Some("Start here: 2026-01-29T15:20:00Z generation=2\n"),
            "2",
        ),
        (
            "two headers",
            Some("Start here: a generation=3\nStart here: b generation=3\n"),
            "several",
        ),
    ];
    for (name, text, found) in rows {
        match text {
            Some(text) => std::fs::write(&handoff, text).unwrap(),
            None => std::fs::remove_file(&handoff).unwrap(),
        }
        let (key, fields) = ask("live");
        assert_eq!(key, "handoff-stale", "{name}: {fields}");
        assert_eq!(field(&fields, "expected"), Some("3"), "{name}: {fields}");
        assert_eq!(field(&fields, "found"), Some(found), "{name}: {fields}");
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            before,
            "{name}: nothing written"
        );
        let (dead, fields) = ask("dead");
        assert_eq!(dead, "overseer-changed", "{name}: {fields}");
    }
    std::fs::write(&handoff, current).unwrap();
    assert_eq!(
        world.log("tmux.log"),
        "",
        "a refused request asks no server"
    );
    assert_eq!(
        world.log("mail.log"),
        "",
        "a refused request sends no notice"
    );
}

/// An adoption is made from the session's own pane: an adoption request
/// that names no server, and a registration of the caller's pane, run where
/// `$TMUX` is unset refuse `tmux-missing var=TMUX` before any server is
/// asked, the user's default socket included, and the record keeps its
/// bytes.
#[test]
fn an_adoption_or_registration_with_no_server_named_refuses_before_asking_any() {
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    let text = world.record(&record, FLEET);
    let request = write(
        &world.root().join("adopt.json"),
        &json!({"pane": "%7", "harness": "claude"}),
    );
    let adopt = world.controller(
        world.root(),
        &args(&["adopt"], &record, Some(&request)),
        &[],
    );
    let register = world.controller(
        world.root(),
        &args(&["adopt"], &record, None),
        &[("TMUX_PANE", "%7")],
    );
    for (form, out) in [("adopt --request", adopt), ("adopt", register)] {
        let (key, fields) = refusal(&out);
        assert_eq!(key, "tmux-missing", "{form}: {fields}");
        assert_eq!(field(&fields, "var"), Some("TMUX"), "{form}: {fields}");
        assert_eq!(std::fs::read_to_string(&record).unwrap(), text, "{form}");
    }
    assert_eq!(
        world.log("tmux.log"),
        "",
        "an adoption with no server named asked one"
    );
}

/// The flag forms: `adopt --pane` reads the pane on the server `--socket`
/// names and on no other, and with neither `--socket` nor `$TMUX` refuses
/// `tmux-missing`; `successor --preference` walks the call's preference
/// over the setting's, so an empty one refuses `preference-empty` naming the
/// setting where the setting is unset, as the setting set empty does.
#[test]
fn the_flag_forms_reach_the_named_server_and_walk_the_called_preference() {
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    let text = world.record(&record, FLEET);
    let mut pane = args(&["adopt"], &record, None);
    pane.extend(["--pane", "%7", "--harness", "claude"].map(str::to_owned));
    let (key, fields) = refusal(&world.controller(world.root(), &pane, &[]));
    assert_eq!(key, "tmux-missing", "{fields}");
    assert_eq!(world.log("tmux.log"), "", "no server named, none asked");
    pane.extend(["--socket".to_owned(), world.socket().display().to_string()]);
    let (key, fields) = refusal(&world.controller(world.root(), &pane, &[]));
    assert_eq!(key, "tmux-server-absent", "{fields}");
    let named_server = format!("-S {} ", world.socket().display());
    let calls = world.log("tmux.log");
    assert!(
        !calls.is_empty() && calls.lines().all(|call| call.starts_with(&named_server)),
        "{calls}"
    );
    assert_eq!(std::fs::read_to_string(&record).unwrap(), text);
    let mut successor = args(&["successor"], &record, None);
    successor.extend(
        [
            "--cwd",
            &world.root().display().to_string(),
            "--preference",
            "",
        ]
        .map(str::to_owned),
    );
    let (key, fields) = refusal(&world.controller(world.root(), &successor, &[]));
    assert_eq!(key, "preference-empty", "{fields}");
    assert_eq!(
        field(&fields, "setting"),
        Some("AGENT_RUNTIME_CONTROLLER_PREFERENCE"),
        "{fields}"
    );
    // The setting itself set empty, with no flag, is the same refusal.
    successor.truncate(successor.len() - 2);
    let (key, fields) = refusal(&world.controller(
        world.root(),
        &successor,
        &[("AGENT_RUNTIME_CONTROLLER_PREFERENCE", "")],
    ));
    assert_eq!(key, "preference-empty", "{fields}");
}

/// `adopt --check` answers the harness identity the adoption binds, read
/// in the named pane or Herdr terminal, and writes nothing: the record
/// keeps its bytes on both hosts and the Herdr terminal takes no
/// `kendex.launch` label. Jarvis Start refuses a process that is not this
/// harness on the answer, before any adoption writes.
#[cfg(target_os = "linux")]
#[test]
fn an_adoption_check_answers_the_harness_and_writes_no_record_or_label() {
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    let empty = r#"{"intents":[]}"#;
    std::fs::write(&record, empty).unwrap();
    let identity = |out: &Output| -> u64 {
        assert!(out.status.success(), "{}", stderr(out));
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        reply["result"]["identity"]["pid"]
            .as_u64()
            .unwrap_or_else(|| panic!("{reply}"))
    };

    let server = CopiedServer::start(&world, &world.root().join("server-bin/tmux"));
    // The server's identity is read through the tmux on `PATH`, not the
    // world's stand-in.
    let path = tool_path(&[]);
    let real = [("PATH", path.as_str())];
    let mut pane = args(&["adopt"], &record, None);
    pane.extend(["--pane", &server.pane, "--harness", "claude", "--socket"].map(str::to_owned));
    pane.push(server.socket.display().to_string());
    let mut check = pane.clone();
    check.push("--check".to_owned());
    let checked = identity(&world.controller(world.root(), &check, &real));
    assert_eq!(checked, u64::from(server.pane_pid));
    assert_eq!(std::fs::read_to_string(&record).unwrap(), empty);
    // The adoption itself binds the identity the check answered.
    let out = world.controller(world.root(), &pane, &real);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    assert_eq!(doc["controller"]["harness_pid"], checked, "{doc}");

    if !program("hc")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
    {
        return;
    }
    std::fs::write(&record, empty).unwrap();
    let core = ScratchCore::start(world.root());
    let stub = world.root().join("harness/claude");
    let reply = core.hc(&[
        "run",
        "--json",
        "--bg",
        "--keep",
        "--cwd",
        &world.root().display().to_string(),
        "--",
        &stub.display().to_string(),
    ]);
    let address = reply["address"].as_str().unwrap().to_owned();
    let detail = || core.hc(&["get", "--json", &address]);
    let pid = detail()["pid"].as_u64().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .unwrap_or_default()
        .trim()
        != "claude"
    {
        assert!(Instant::now() < deadline, "the terminal never ran the stub");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut check = args(&["adopt"], &record, None);
    check.extend(["--terminal", &address, "--harness", "claude", "--check"].map(str::to_owned));
    let selected = core.pairs();
    let selected: Vec<(&str, &str)> = selected.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let checked = identity(&world.controller(world.root(), &check, &selected));
    assert_eq!(checked, pid);
    assert_eq!(std::fs::read_to_string(&record).unwrap(), empty);
    assert!(
        detail()["labels"]["kendex.launch"].is_null(),
        "{}",
        detail()
    );
}

/// A Herdr core of its own under `root`, with no shell entry configured;
/// stopped on drop.
#[cfg(target_os = "linux")]
struct ScratchCore {
    root: PathBuf,
}

#[cfg(target_os = "linux")]
impl ScratchCore {
    fn start(root: &Path) -> ScratchCore {
        let sockets = root.join("hc");
        std::fs::create_dir(&sockets).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&sockets, std::fs::Permissions::from_mode(0o700)).unwrap();
        let core = ScratchCore {
            root: root.to_path_buf(),
        };
        let out = core.command().args(["server", "start"]).output().unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
        core
    }

    /// The environment that selects this core, for `hc` and the runtime.
    fn pairs(&self) -> Vec<(&'static str, String)> {
        let at = |path: &str| self.root.join(path).display().to_string();
        vec![
            ("HC_SOCKET", at("hc/hc.sock")),
            ("XDG_RUNTIME_DIR", at("hc")),
            ("XDG_CONFIG_HOME", at("config")),
            ("XDG_DATA_HOME", at("data")),
            ("XDG_STATE_HOME", at("state")),
            ("XDG_CACHE_HOME", at("cache")),
            ("AGENT_RUNTIME_HOST", "hc".to_owned()),
        ]
    }

    fn command(&self) -> std::process::Command {
        let mut command = program("hc");
        command.env("HOME", &self.root).envs(self.pairs());
        command
    }

    fn hc(&self, args: &[&str]) -> Value {
        let out = self.command().args(args).output().unwrap();
        assert!(out.status.success(), "hc {args:?}: {}", stderr(&out));
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

#[cfg(target_os = "linux")]
impl Drop for ScratchCore {
    fn drop(&mut self) {
        let _ = self.command().args(["server", "stop"]).output();
    }
}

/// The fixture record with its controller's native id and home unrecorded.
fn unhealed() -> String {
    let mut doc: Value = serde_json::from_str(FLEET).unwrap();
    let member = doc["controller"].as_object_mut().unwrap();
    member.remove("session_id");
    member.remove("home");
    serde_json::to_string_pretty(&doc).unwrap()
}

/// `controller heal` writes the start, and the harness, home and native id
/// the record lacks, for the session the record names on that server and
/// pane; another pane, a start that is not a number and an absent document
/// are refused by name with the record's bytes kept. Nothing asks a server
/// or sends a notice.
#[test]
fn the_heal_fills_only_the_session_the_record_names() {
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    let heal = |pane: &str, start: &str| {
        let mut words = args(&["heal"], &record, None);
        words.extend(
            [
                "--server",
                "41020",
                "--pane",
                pane,
                "--start",
                start,
                "--harness",
                "claude",
                "--home",
                "/h/claude",
                "--session",
                "S-1",
            ]
            .map(str::to_owned),
        );
        world.controller(world.root(), &words, &[])
    };
    let (key, _) = refusal(&heal("%7", "1769590000"));
    assert_eq!(key, "record-missing");
    let held = world.record(&record, &unhealed());
    for (pane, start, owed) in [
        ("%8", "1769590000", "overseer-native-unbound"),
        ("%7", "1769590001", "overseer-native-unbound"),
    ] {
        let (key, fields) = refusal(&heal(pane, start));
        assert_eq!(key, owed, "{pane} {start}: {fields}");
        assert_eq!(std::fs::read_to_string(&record).unwrap(), held);
    }
    let out = heal("%7", "1769590000");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
    let member = &doc["controller"];
    assert_eq!(member["session_id"], "S-1");
    assert_eq!(member["home"], "/h/claude");
    assert_eq!(member["harness"], "claude");
    assert_eq!(member["server_start"], 1769590000);
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(&reply["result"]["controller"], member);
    let unstarted = unhealed().replace("\"server_start\": 1769590000,", "\"server_start\": null,");
    assert!(unstarted.contains("\"server_start\": null,"));
    world.record(&record, &unstarted);
    let mut words = args(&["heal"], &record, None);
    words.extend(
        [
            "--server",
            "41020",
            "--pane",
            "%7",
            "--start",
            "soon",
            "--harness",
            "claude",
            "--session",
            "S-1",
        ]
        .map(str::to_owned),
    );
    let (key, _) = refusal(&world.controller(world.root(), &words, &[]));
    assert_eq!(key, "server-start-invalid");
    assert_eq!(world.log("tmux.log"), "");
    assert_eq!(world.log("mail.log"), "");
}

/// `controller model-check record` acquires a switch bound to the launch
/// the reader read once: again before its recovery started it is acquired
/// in place, its fleet log row replaced, never doubled; once `start` marked
/// it, a duplicate. A reading of a launch the record no longer runs is
/// stale and writes nothing; an outcome other than the two, a start with no
/// switch of the session and a missing expected file are refused by name.
#[test]
fn the_controllers_model_check_is_acquired_once_per_launch() {
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    world.record(&record, FLEET);
    let doc: Value = serde_json::from_str(FLEET).unwrap();
    let session = doc["controller"]["session_id"].as_str().unwrap().to_owned();
    let read = write(&world.root().join("expected.json"), &doc["controller"]);
    let check = |outcome: &str, expected: &Path| {
        let mut words = args(&["model-check", "record"], &record, None);
        words.extend([
            "--session".to_owned(),
            session.clone(),
            "--outcome".to_owned(),
            outcome.to_owned(),
            "--launched".to_owned(),
            "claude-opus-5-5".to_owned(),
            "--observed".to_owned(),
            "claude-sonnet-5-5".to_owned(),
            "--expected".to_owned(),
            expected.display().to_string(),
        ]);
        world.controller(world.root(), &words, &[])
    };
    let start = || {
        let mut words = args(&["model-check", "start"], &record, None);
        words.extend(["--session".to_owned(), session.clone()]);
        world.controller(world.root(), &words, &[])
    };
    let answer = |out: &Output| -> Value {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone()
    };
    let rows = || -> usize {
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
        doc["fleet_log"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["kind"] == "model-switched" && r["item"] == "oversee")
            .count()
    };
    let (key, _) = refusal(&start());
    assert_eq!(key, "model-check-missing");
    // The reader read the same session and model on another pane: only the
    // launch it is bound to moved.
    let mut elsewhere = doc["controller"].clone();
    elsewhere["pane"] = json!("%9");
    let moved = write(&world.root().join("moved.json"), &elsewhere);
    let before = std::fs::read_to_string(&record).unwrap();
    assert_eq!(answer(&check("switched", &moved))["result"], "stale");
    assert_eq!(std::fs::read_to_string(&record).unwrap(), before);
    let first = answer(&check("switched", &read));
    assert_eq!(first["result"], "acquired");
    assert_eq!(first["record"]["model_check"]["recovery_started"], false);
    assert_eq!(rows(), 1);
    assert_eq!(answer(&check("switched", &read))["result"], "acquired");
    assert_eq!(rows(), 1);
    let started = answer(&start());
    assert_eq!(started["started_now"], true);
    assert_eq!(started["place"], "overseer");
    assert_eq!(answer(&start())["started_now"], false);
    assert_eq!(answer(&check("switched", &read))["result"], "duplicate");
    assert_eq!(answer(&check("unavailable", &read))["result"], "duplicate");
    assert_eq!(rows(), 1);
    let (key, _) = refusal(&check("matching", &read));
    assert_eq!(key, "model-outcome");
    let (key, _) = refusal(&check("switched", &world.root().join("absent.json")));
    assert_eq!(key, "expected-missing");
    assert_eq!(world.log("tmux.log"), "");
    assert_eq!(world.log("mail.log"), "");
}

/// `controller successor --resume` answers the recorded controller's own
/// launch continuing its native session, with no walk: the record's id as
/// the resume, and for Pi the file that id names under its home for its
/// working directory. An absent document refuses `record-missing`, a Pi
/// session with no file standing `session-missing`, a Pi store that cannot
/// be listed `session-store-unreadable`, a record naming no native id
/// `session-unrecorded` and one naming no harness `harness-unnamed`;
/// nothing asks a server.
#[test]
fn a_resume_continues_the_recorded_session_and_pi_names_its_file() {
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    let resume = || {
        let words = args(&["successor", "--resume"], &record, None);
        world.controller(world.root(), &words, &[])
    };
    let answer = |out: &Output| -> Value {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"]["successor"].clone()
    };
    let (key, _) = refusal(&resume());
    assert_eq!(key, "record-missing");
    world.record(&record, FLEET);
    let claude = answer(&resume());
    assert_eq!(claude["harness"], "claude");
    assert_eq!(claude["resume"], "0f3d2c1b-9a8e-4d7c-b6a5-443322110000");
    assert_eq!(claude["cwd"], "/home/u/dev/kendex");
    assert!(claude.get("resume_file").is_none(), "{claude}");

    let pi_root = world.root().join("pi-root");
    let work = world.root().join("w");
    let id = "7a1c0e2d-4b3f-4e5a-8d6c-1f2e3d4c5b6a";
    let mut doc: Value = serde_json::from_str(FLEET).unwrap();
    let member = doc["controller"].as_object_mut().unwrap();
    member.insert("harness".into(), json!("pi"));
    member.insert("home".into(), json!(pi_root.display().to_string()));
    member.insert("cwd".into(), json!(work.display().to_string()));
    member.insert("model".into(), json!("pi-claude/claude-fable-5-1"));
    member.insert("session_id".into(), json!(id));
    member.remove("account");
    world.record(&record, &serde_json::to_string_pretty(&doc).unwrap());
    let (key, fields) = refusal(&resume());
    assert_eq!(key, "session-missing", "{fields}");
    let dir = pi_root.join("sessions").join(format!(
        "-{}--",
        work.display().to_string().replace('/', "-")
    ));
    // A file where the session directory stands cannot be listed.
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::fs::write(&dir, "").unwrap();
    let (key, fields) = refusal(&resume());
    assert_eq!(key, "session-store-unreadable", "{fields}");
    std::fs::remove_file(&dir).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("2026-11-12T00-00-00-000Z_{id}.jsonl"));
    std::fs::write(&file, "{}\n").unwrap();
    let pi = answer(&resume());
    assert_eq!(pi["harness"], "pi");
    assert_eq!(pi["resume"], id);
    assert_eq!(pi["resume_file"], file.display().to_string());

    // On a model Pi's root bills, the account is the root the start's launch
    // runs on and the record's home is not read: the file is found under the
    // account, never under another home or the default one.
    let member = doc["controller"].as_object_mut().unwrap();
    member.insert("model".into(), json!("anthropic/claude-fable-5-1"));
    member.insert("account".into(), json!(pi_root.display().to_string()));
    member.insert(
        "home".into(),
        json!(world.root().join("elsewhere").display().to_string()),
    );
    world.record(&record, &serde_json::to_string_pretty(&doc).unwrap());
    let default = world.root().join("default-pi").display().to_string();
    let words = args(&["successor", "--resume"], &record, None);
    let billed =
        answer(&world.controller(world.root(), &words, &[("PI_CODING_AGENT_DIR", &default)]));
    assert_eq!(billed["resume_file"], file.display().to_string());

    doc["controller"]
        .as_object_mut()
        .unwrap()
        .insert("session_id".into(), Value::Null);
    world.record(&record, &serde_json::to_string_pretty(&doc).unwrap());
    let (key, _) = refusal(&resume());
    assert_eq!(key, "session-unrecorded");
    doc["controller"].as_object_mut().unwrap().remove("harness");
    world.record(&record, &serde_json::to_string_pretty(&doc).unwrap());
    let (key, _) = refusal(&resume());
    assert_eq!(key, "harness-unnamed");
    assert_eq!(world.log("tmux.log"), "");
}

/// The epoch second this row reads its accounts and episodes against.
fn epoch_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A local account `alias` on `harness` as the listing reads it, `used`
/// percent through its weekly window, which binds; that window resets at
/// `resets`, or states no reset where `None`.
fn account(alias: &str, harness: &str, used: u64, resets: Option<u64>, now: u64) -> Value {
    let weekly = resets.map(agent_runtime::clock::iso_utc);
    json!({
        "alias": alias, "harness": harness, "config_dir": format!("/home/me/.{alias}"),
        "measured_through": "local", "status": "ok",
        "verdict": if used < 95 { "room" } else { "walled" },
        "headroom_pct": 100 - used, "binding_bucket": "weekly", "binding_resets_at": weekly,
        "wall": used, "session_5h_pct": 5, "weekly_pct": used, "monthly_pct": null,
        "model_buckets": [],
        "resets": {"session": agent_runtime::clock::iso_utc(now + 3600), "weekly": weekly,
                   "model": null, "monthly": null},
        "usage_rate_state": "one-sample", "usage_age_s": 0, "claims": 0, "pool": "plan"
    })
}

/// `controller successor --stop` answers Jarvis's stop decision through
/// `stop::action`, one row per action, over a controller on Claude account
/// `a1` and accounts planted as the listing reads them, the preference a
/// Claude entry then a Codex one. A provider stop inside the patience
/// resumes with no walk run; past it, room on another provider moves it to
/// a pending on no entry of the caller's provider, and no room, a walk that
/// refuses, succession off or a record naming no account resumes it. A
/// limit or an ended sign-in with room moves it off the stopped account,
/// the sign-in telling the owner's channel; a limit with no room waits for
/// its own account's reset, or with none or nothing measuring that account
/// notifies, and decides nothing where the walk left an entry unread or
/// the judge could not read its own account: a usage or keyring read that
/// failed, on Claude or Copilot, or an account the judge gave no answer
/// for. Each answer names the episode start that stands and writes
/// nothing; an exited harness is refused.
#[test]
fn a_stop_answers_the_one_action_jarvis_takes_with_its_successor_or_reset() {
    const MINUTE: u64 = 60;
    const PREFERENCE: &str = "claude:standard:high,codex:gpt-6.1-sol:high";
    const CLASS_PREFERENCE: &str = "claude:standard:high,codex:standard:high";
    let now = epoch_now();
    let reset = now + 40 * 3600;
    let own = |used| account("a1", "claude", used, Some(reset), now);
    let other_claude = account("a2", "claude", 20, Some(reset), now);
    let walled_claude = account("a2", "claude", 99, Some(reset), now);
    let codex = |used| account("c1", "codex", used, Some(reset), now);
    // The own account on `harness` read with no figure, under `status`: a
    // 5xx (`unreachable`), a 429 whose last figure is older than the five
    // hours a refusal answers from (`rate_limited`), or a fresh answer
    // carrying no window (`no_usage_data`).
    let figureless = |harness: &str, status: &str| {
        let mut row = account("a1", harness, 99, Some(reset), now);
        let age = if status == "rate_limited" {
            6 * 3600
        } else {
            0
        };
        for (key, value) in [
            ("status", json!(status)),
            ("verdict", json!("unmeasured")),
            ("headroom_pct", Value::Null),
            ("wall", Value::Null),
            ("weekly_pct", Value::Null),
            ("session_5h_pct", Value::Null),
            ("usage_age_s", json!(age)),
        ] {
            row[key] = value;
        }
        row
    };
    let copilot = vec![("harness", json!("copilot")), ("model", json!("gpt-5"))];
    /// What a row answers: the action, the successor's harness and account
    /// (alias), the reset, and the key of the walk's refusal a provider
    /// stop resumes past; or the verb's refusal with one field it names.
    enum Answer {
        Action {
            action: Value,
            moved: Option<(&'static str, &'static str)>,
            reset: Option<u64>,
            walk_refused: Option<&'static str>,
        },
        /// The verb's refusal and one field it names, if any is
        /// asserted.
        Refused {
            key: &'static str,
            field: Option<(&'static str, &'static str)>,
        },
    }
    let act = |action: Value, moved, reset| Answer::Action {
        action,
        moved,
        reset,
        walk_refused: None,
    };
    struct Row {
        case: &'static str,
        kind: &'static str,
        /// The episode recorded: the age of its start and of its latest
        /// failure.
        episode: Option<(u64, u64)>,
        accounts: Vec<Value>,
        /// The settings beside the preference, and the preference.
        env: Vec<(&'static str, &'static str)>,
        /// Whether the record names the controller's account.
        account: bool,
        /// The controller's recorded fields beside its account and home.
        controller: Vec<(&'static str, Value)>,
        /// Whether a walk may run.
        walks: bool,
        /// The model a class-based move passes to the successor.
        native_model: Option<&'static str>,
        /// Files written under the root after the accounts are planted,
        /// each executable under `bin/`.
        files: Vec<(&'static str, &'static str)>,
        answer: Answer,
    }
    let row = |case, kind, episode, accounts, answer| Row {
        case,
        kind,
        episode,
        accounts,
        env: vec![("AGENT_RUNTIME_CONTROLLER_PREFERENCE", PREFERENCE)],
        account: true,
        controller: Vec::new(),
        walks: true,
        native_model: None,
        files: Vec::new(),
        answer,
    };
    let past = Some((31 * MINUTE, MINUTE));
    let rows: Vec<Row> = vec![
        Row {
            walks: false,
            ..row(
                "provider inside the patience",
                "provider",
                Some((5 * MINUTE, MINUTE)),
                vec![own(20), codex(20)],
                act(json!({"action": "resume"}), None, None),
            )
        },
        row(
            "provider past the patience, another provider with room",
            "provider",
            past,
            vec![own(20), other_claude.clone(), codex(20)],
            act(
                json!({"action": "move-provider"}),
                Some(("codex", "c1")),
                None,
            ),
        ),
        row(
            "provider past the patience, no other provider with room",
            "provider",
            past,
            vec![own(20), other_claude.clone(), codex(99)],
            act(json!({"action": "resume"}), None, None),
        ),
        Row {
            env: vec![("AGENT_RUNTIME_CONTROLLER_PREFERENCE", CLASS_PREFERENCE)],
            native_model: Some("gpt-6.2-sol"),
            ..row(
                "provider past the patience, an explicit class on another provider",
                "provider",
                past,
                vec![own(20), other_claude.clone(), codex(20)],
                act(
                    json!({"action": "move-provider"}),
                    Some(("codex", "c1")),
                    None,
                ),
            )
        },
        Row {
            env: Vec::new(),
            ..row(
                "provider past the patience, the built-in preference stays on Claude",
                "provider",
                past,
                vec![own(20), other_claude.clone(), codex(20)],
                act(json!({"action": "resume"}), None, None),
            )
        },
        // Older kendex leaves the explicit Codex class unverified, so
        // the stop resumes without an account judgement.
        Row {
            env: vec![
                ("AGENT_RUNTIME_CONTROLLER_PREFERENCE", CLASS_PREFERENCE),
                ("KENDEX_TEST_NO_SELECTOR_HINT", "1"),
            ],
            ..row(
                "provider past the patience, older kendex leaves the class unverified",
                "provider",
                past,
                vec![own(20), other_claude.clone(), codex(20)],
                Answer::Action {
                    action: json!({"action": "resume"}),
                    moved: None,
                    reset: None,
                    walk_refused: Some("account-unjudged"),
                },
            )
        },
        Row {
            env: vec![
                ("AGENT_RUNTIME_CONTROLLER_PREFERENCE", PREFERENCE),
                ("AGENT_RUNTIME_CONTROLLER_SUCCESSION", "off"),
            ],
            walks: false,
            ..row(
                "provider past the patience, succession off",
                "provider",
                past,
                vec![own(20), other_claude.clone(), codex(20)],
                act(json!({"action": "resume"}), None, None),
            )
        },
        Row {
            account: false,
            walks: false,
            ..row(
                "provider past the patience, no account recorded",
                "provider",
                past,
                vec![own(20), other_claude.clone(), codex(20)],
                act(json!({"action": "resume"}), None, None),
            )
        },
        row(
            "usage limit, another account with room",
            "usage",
            None,
            vec![own(99), other_claude.clone(), codex(99)],
            act(
                json!({"action": "move-account", "tell": null}),
                Some(("claude", "a2")),
                None,
            ),
        ),
        row(
            "ended sign-in, another account with room",
            "auth",
            None,
            vec![own(20), other_claude.clone(), codex(99)],
            act(
                json!({"action": "move-account", "tell": "channel"}),
                Some(("claude", "a2")),
                None,
            ),
        ),
        row(
            "usage limit, no room, its reset known",
            "usage",
            None,
            vec![own(99), codex(99)],
            act(json!({"action": "wait-for-reset"}), None, Some(reset)),
        ),
        row(
            "usage limit, no room, no reset",
            "usage",
            None,
            vec![account("a1", "claude", 99, None, now), codex(99)],
            act(json!({"action": "notify", "to": "channel"}), None, None),
        ),
        // A Pi controller on its Claude seat: nothing measures the Copilot
        // pool its second entry spends, so the walk cannot read that entry.
        Row {
            env: vec![(
                "AGENT_RUNTIME_CONTROLLER_PREFERENCE",
                "pi:pi-claude/opus:high,pi:github-copilot/gpt-5:high",
            )],
            controller: vec![("harness", json!("pi")), ("model", json!("pi-claude/opus"))],
            ..row(
                "usage limit, no room, an entry unread",
                "usage",
                None,
                vec![own(99), walled_claude.clone()],
                Answer::Refused {
                    key: "walk-unread",
                    field: Some(("entries", "pi:github-copilot/gpt-5:high")),
                },
            )
        },
        row(
            "usage limit, no room, its own usage query answered a 5xx",
            "usage",
            None,
            vec![
                figureless("claude", "unreachable"),
                walled_claude.clone(),
                codex(99),
            ],
            Answer::Refused {
                key: "account-unread",
                field: Some(("status", "unreachable")),
            },
        ),
        row(
            "usage limit, no room, nothing measures its own account",
            "usage",
            None,
            vec![
                figureless("claude", "no_usage_data"),
                walled_claude.clone(),
                codex(99),
            ],
            act(json!({"action": "notify", "to": "channel"}), None, None),
        ),
        // The listing cannot read an account below a file, so the judge
        // gives no answer for it; under succession off no walk reads it
        // first.
        Row {
            env: vec![
                ("AGENT_RUNTIME_CONTROLLER_PREFERENCE", PREFERENCE),
                ("AGENT_RUNTIME_CONTROLLER_SUCCESSION", "off"),
            ],
            controller: vec![("account", json!("{root}/home/.a2/.credentials.json/a1"))],
            walks: false,
            ..row(
                "usage limit, no room, the judge gave no answer for its own account",
                "usage",
                None,
                vec![walled_claude.clone(), codex(99)],
                Answer::Refused {
                    key: "account-unread",
                    field: None,
                },
            )
        },
        Row {
            controller: copilot.clone(),
            ..row(
                "usage limit, no room, its own Copilot usage query answered a 5xx",
                "usage",
                None,
                vec![
                    figureless("copilot", "unreachable"),
                    walled_claude.clone(),
                    codex(99),
                ],
                Answer::Refused {
                    key: "account-unread",
                    field: Some(("status", "unreachable")),
                },
            )
        },
        Row {
            controller: copilot.clone(),
            ..row(
                "usage limit, no room, its own Copilot usage query answered a 429",
                "usage",
                None,
                vec![
                    figureless("copilot", "rate_limited"),
                    walled_claude.clone(),
                    codex(99),
                ],
                Answer::Refused {
                    key: "account-unread",
                    field: Some(("status", "rate_limited")),
                },
            )
        },
        // A keyring login whose search fails, no pool stated for it.
        Row {
            controller: copilot.clone(),
            files: vec![
                (
                    "home/.a1/config.json",
                    r#"{"lastLoggedInUser": {"host": "https://github.com", "login": "probe"}}"#,
                ),
                (
                    "bin/secret-tool",
                    "#!/bin/sh\necho 'secret-tool: The name is not activatable' >&2\nexit 1\n",
                ),
            ],
            ..row(
                "usage limit, no room, its own Copilot keyring read failed",
                "usage",
                None,
                vec![
                    figureless("copilot", "unreachable"),
                    walled_claude.clone(),
                    codex(99),
                ],
                Answer::Refused {
                    key: "account-unread",
                    field: Some(("status", "error")),
                },
            )
        },
    ];
    for row in rows {
        let case = row.case;
        let world = World::new();
        for (name, fixture) in [
            ("bin/curl", "usage-curl/curl"),
            ("bin/kendex", "kendex-launch/kendex"),
        ] {
            std::os::unix::fs::symlink(account_fixtures().join(fixture), world.root().join(name))
                .unwrap();
        }
        let planted = plant_listing(world.root(), world.root(), &row.accounts, now);
        let dir = |alias: &str| {
            world
                .root()
                .join("home")
                .join(format!(".{alias}"))
                .display()
                .to_string()
        };
        let mut doc: Value = serde_json::from_str(FLEET).unwrap();
        doc["controller"]["account"] = json!(dir("a1"));
        doc["controller"]["home"] = json!(dir("a1"));
        if !row.account {
            doc["controller"].as_object_mut().unwrap().remove("account");
        }
        for (key, value) in &row.controller {
            doc["controller"][*key] = match value.as_str() {
                Some(text) => json!(text.replace("{root}", &world.root().display().to_string())),
                None => value.clone(),
            };
        }
        for (path, text) in &row.files {
            let path = world.root().join(path);
            if path.starts_with(world.root().join("bin")) {
                write_executable(&path, text);
            } else {
                std::fs::write(&path, text).unwrap();
            }
        }
        // A recorded bypass crosses to another harness's entry.
        doc["controller"]["permission"] = json!("bypass");
        let record = world.root().join("workflow-state-oversee.json");
        world.record(&record, &serde_json::to_string_pretty(&doc).unwrap());
        let written = std::fs::read(&record).unwrap();
        let mut words = args(&["successor"], &record, None);
        words.extend(
            [
                "--cwd",
                &world.root().display().to_string(),
                "--predecessor",
                "%7",
                "--stop",
                row.kind,
            ]
            .map(str::to_owned),
        );
        if let Some((since, last)) = row.episode {
            words.extend([
                "--since".to_owned(),
                (now - since).to_string(),
                "--last".to_owned(),
                (now - last).to_string(),
            ]);
        }
        let fixtures = world.root().join("fixtures").display().to_string();
        let mut pairs: Vec<(&str, &str)> = planted
            .env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        pairs.extend([
            ("USAGE_FIXTURE_DIR", fixtures.as_str()),
            ("AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR", "0"),
        ]);
        pairs.extend(row.env.iter().copied());
        let out = world.controller(world.root(), &words, &pairs);
        match row.answer {
            Answer::Action {
                action,
                moved,
                reset,
                walk_refused,
            } => {
                assert!(
                    out.status.success(),
                    "{case}: {}",
                    String::from_utf8_lossy(&out.stdout)
                );
                let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
                let result = &reply["result"];
                assert_eq!(result["action"], action, "{case}: {result}");
                assert_eq!(
                    result["successor"].as_object().map(|pending| (
                        pending["harness"].as_str().unwrap_or_default().to_owned(),
                        pending["account"].as_str().unwrap_or_default().to_owned()
                    )),
                    moved.map(|(harness, alias)| (harness.to_owned(), dir(alias))),
                    "{case}: {result}"
                );
                if let Some(model) = row.native_model {
                    assert_eq!(
                        result["successor"]["model"],
                        json!(model),
                        "{case}: {result}"
                    );
                    assert_eq!(
                        result["successor"]["launch_model"], "standard",
                        "{case}: {result}"
                    );
                }
                assert_eq!(result["reset"].as_u64(), reset, "{case}: {result}");
                assert_eq!(
                    result["walk_refused"]["key"].as_str(),
                    walk_refused,
                    "{case}: {result}"
                );
                let since = row
                    .episode
                    .map_or(result["episode"]["last"].as_u64().unwrap(), |(since, _)| {
                        now - since
                    });
                assert_eq!(result["episode"]["since"], since, "{case}: {result}");
            }
            Answer::Refused { key, field } => {
                assert!(
                    !out.status.success(),
                    "{case}: {}",
                    String::from_utf8_lossy(&out.stdout)
                );
                let (refused, fields) = refusal(&out);
                assert_eq!(refused, key, "{case}: {fields}");
                assert!(
                    field.is_none_or(|field| fields
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|pair| *pair == json!([field.0, field.1]))),
                    "{case}: {fields}"
                );
            }
        }
        // A walk classifies the preference's Claude class word through
        // `kendex tier-model`.
        if !row.walks {
            assert!(
                !world.root().join("bin/kendex.log").exists(),
                "{case}: a walk ran"
            );
        }
        assert_eq!(std::fs::read(&record).unwrap(), written, "{case}: written");
    }
    let world = World::new();
    let record = world.root().join("workflow-state-oversee.json");
    world.record(&record, FLEET);
    let mut words = args(&["successor"], &record, None);
    words.extend(
        [
            "--cwd",
            &world.root().display().to_string(),
            "--predecessor",
            "%7",
            "--stop",
            "exited",
        ]
        .map(str::to_owned),
    );
    let (key, fields) = refusal(&world.controller(world.root(), &words, &[]));
    assert_eq!(key, "stop-kind-unjudged", "{fields}");
}

/// A start-controller intent left open at its opening on `phase`'s host.
fn unfinished_start(phase: Value) -> String {
    use agent_runtime::controller::transition::overseer_target;
    use agent_runtime::intent::EffectOp;
    let env = agent_runtime::journal::Env::system().unwrap();
    let mut intent =
        agent_runtime::journal::new_intent(EffectOp::StartController, &overseer_target(0), &env)
            .unwrap();
    intent.phase = Some(serde_json::from_value(phase).unwrap());
    let mut intent = serde_json::to_value(intent).unwrap();
    // This process under another start: an owner read gone, whose intent
    // a reconcile takes.
    intent["owner"]["start"] = json!("ticks:1");
    json!({"controller": {}, "intents": [intent]}).to_string()
}

/// `controller host` answers the host `controller start` opens on, for the
/// same record, server flag and host setting, and changes nothing. The
/// world's stand-in tmux logs a call only where the start went to tmux, and
/// a start that went to Herdr ends at the core, none standing in the world.
/// An unfinished start's recorded host wins over the setting; a named or
/// recorded tmux server does not change the answer; where the read refuses,
/// the start refuses with the same key.
#[test]
fn the_host_read_names_the_host_controller_start_opens_on() {
    let herdr_opening = |_: &World| {
        unfinished_start(json!({
            "phase": "herdr",
            "state": {"phase": "opening", "since_ms": 3, "herdr": {"core": {"id": "saved-core"}}},
        }))
    };
    let tmux_opening = |world: &World| {
        unfinished_start(json!({
            "phase": "opening", "since_ms": 3, "server": 1, "server_start": 2,
            "socket": world.socket(),
        }))
    };
    let empty = |_: &World| "{}".to_owned();
    let recorded = |_: &World| FLEET.to_owned();
    type Fleet = fn(&World) -> String;
    // (row, record, AGENT_RUNTIME_HOST, --socket named, the read's answer or refusal)
    type Row<'a> = (
        &'a str,
        Fleet,
        Option<&'a str>,
        bool,
        Result<&'a str, &'a str>,
    );
    let rows: [Row; 10] = [
        ("unset", empty, None, true, Ok("tmux")),
        ("tmux", empty, Some("tmux"), true, Ok("tmux")),
        ("hc", empty, Some("hc"), false, Ok("hc")),
        ("hc-named-server", empty, Some("hc"), true, Ok("hc")),
        ("hc-recorded-server", recorded, Some("hc"), false, Ok("hc")),
        (
            "unfinished-herdr",
            herdr_opening,
            Some("tmux"),
            true,
            Ok("hc"),
        ),
        (
            "unfinished-tmux",
            tmux_opening,
            Some("hc"),
            false,
            Ok("tmux"),
        ),
        (
            "invalid",
            empty,
            Some("bogus"),
            true,
            Err("setting-invalid"),
        ),
        (
            "tmux-unnamed",
            empty,
            Some("tmux"),
            false,
            Err("tmux-server-unnamed"),
        ),
        (
            "unset-unnamed",
            empty,
            None,
            false,
            Err("tmux-server-unnamed"),
        ),
    ];
    for (row, fleet, host, named, expected) in rows {
        let world = World::new();
        let record = world.root().join("workflow-state-oversee.json");
        let text = world.record(&record, &fleet(&world));
        // A Herdr start meets no core: the selector names one the world
        // never starts, so no row reaches a core on this machine.
        let core = world.root().join("hc.sock").display().to_string();
        let mut pairs = vec![("HC_SOCKET", core.as_str())];
        pairs.extend(host.map(|h| ("AGENT_RUNTIME_HOST", h)));
        let socket = world.socket().display().to_string();
        let server: &[&str] = if named { &["--socket", &socket] } else { &[] };

        let mut read = args(&["host"], &record, None);
        read.extend(server.iter().map(|w| (*w).to_owned()));
        let out = world.controller(world.root(), &read, &pairs);
        let answer = match expected {
            Ok(_) => {
                assert_eq!(out.status.code(), Some(0), "{row}: {}", stderr(&out));
                let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
                Ok(reply["result"]["host"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned())
            }
            Err(_) => Err(refusal(&out).0),
        };
        assert_eq!(answer.as_deref().map_err(String::as_str), expected, "{row}");
        assert_eq!(std::fs::read_to_string(&record).unwrap(), text, "{row}");
        assert_eq!(world.log("tmux.log"), "", "{row}: the read asks no server");

        std::fs::create_dir_all(world.root().join(".codex")).unwrap();
        let brief = world.root().join("brief.md");
        std::fs::write(&brief, "Start here\n").unwrap();
        let request = write(
            &world.root().join("request.json"),
            &json!({
                "controller": {"harness": "codex", "cwd": world.root(), "handoff": "tmp/handoffs/H.md"},
                "brief_file": brief,
                "session": "fleet",
            }),
        );
        let mut start = args(&["start", "--effect-exit"], &record, Some(&request));
        start.extend(
            [
                "--mail-program",
                &world.mail_program().display().to_string(),
                "--mail-root",
                &world.root().join("mail-root").display().to_string(),
            ]
            .map(str::to_owned),
        );
        start.extend(server.iter().map(|w| (*w).to_owned()));
        let out = world.controller(world.root(), &start, &pairs);
        match expected {
            Ok(host) => {
                let reply: Value = serde_json::from_slice(&out.stdout)
                    .unwrap_or_else(|e| panic!("{row}: {e}: {}", stderr(&out)));
                assert_eq!(started_on(&world, &reply), Some(host), "{row}: {reply}");
            }
            Err(key) => {
                assert_eq!(refusal(&out).0, key, "{row}");
                assert_eq!(std::fs::read_to_string(&record).unwrap(), text, "{row}");
            }
        }
    }
}

/// The host a `controller start` run went to, read from what it did, or
/// `None` where nothing it did names one. tmux: the stand-in tmux was asked,
/// or the reconcile of a recorded tmux opening read its server. Herdr: the
/// opening asked for a core, or the reconcile settled a recorded Herdr
/// opening that asked none.
fn started_on(world: &World, reply: &Value) -> Option<&'static str> {
    let settled = &reply["result"]["settled"];
    let seen = &settled["observation"];
    let reconciled = &reply["result"]["persisted"]["effect"]["intent"];
    let herdr_phase = reconciled["phase"]["phase"] == "herdr";
    if !world.log("tmux.log").is_empty() || seen["cause"] == "server-unreachable" {
        Some("tmux")
    } else if seen["fields"]["operation"] == "hc-connect"
        || (herdr_phase && seen["note"] == "nothing-opened")
    {
        Some("hc")
    } else {
        None
    }
}
