//! Process tests of who a session with no lane item is at its turn end: the
//! controller the fleet record binds and the pane a session that lost
//! `TMUX_PANE` recovers. Every row runs the real
//! `orch-runtime turn-end` in a [`support::TurnWorld`].
#![allow(
    clippy::disallowed_methods,
    reason = "the rows plant records and read the answer of the binary they start"
)]

#[path = "support.rs"]
mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use serde_json::{Value, json};
use support::*;

const PANE: &str = "%3";
const SESSION: &str = "native-1";

/// A Claude session on the world's pane `pane` with its account directory
/// named, and that directory.
fn claude_on(world: &TurnWorld, pane: &str) -> (Vec<(String, String)>, PathBuf) {
    let account = world.root.join("accounts/claude-1");
    let mut env = world.on_pane(pane);
    env.push((
        "CLAUDE_CONFIG_DIR".to_owned(),
        account.display().to_string(),
    ));
    (env, account)
}

/// A turn end of the session `SESSION` from the fleet's checkout.
fn stop(world: &TurnWorld, env: &[(String, String)]) -> TurnOut {
    let payload = json!({ "session_id": SESSION }).to_string();
    world.turn(&world.checkout, "claude", &[], &payload, env)
}

#[test]
fn pi_controller_binding_checks_the_home_used_by_its_context_reader() {
    let world = TurnWorld::new();
    let home = world.root.join("pi-agent");
    let other = world.root.join("other-pi-agent");
    let settings = home.join("settings.json");
    fs::create_dir_all(&home).unwrap();
    fs::write(&settings, "not json").unwrap();
    fs::create_dir_all(world.checkout.join("tmp/lane-mail/overseer")).unwrap();
    let transcript = world.root.join("pi.jsonl");
    fs::write(&transcript, "{}\n").unwrap();
    let mut env = world.on_pane(PANE);
    env.push(("PI_CODING_AGENT_DIR".to_owned(), home.display().to_string()));
    let payload = json!({
        "session_id": SESSION,
        "transcript_path": transcript,
        "context_window": 1_000
    })
    .to_string();
    world.plant_fleet(world.controller(PANE, "pi", &home, SESSION));
    let read = world.turn(&world.checkout, "pi", &["deliver"], &payload, &env);
    assert_eq!(read.code, 0, "{}", read.stderr);
    assert!(
        read.stderr
            .contains(&format!("pi-settings={}", settings.display())),
        "{}",
        read.stderr
    );

    world.plant_fleet(world.controller(PANE, "pi", &other, SESSION));
    let unbound = world.turn(&world.checkout, "pi", &["deliver"], &payload, &env);
    assert_eq!(unbound.code, 0, "{}", unbound.stderr);
    assert_eq!(
        unbound.keyed(),
        [format!(
            "session-unbound={SESSION} harness=pi home={} remedy=orch-runtime register --fleet",
            other.display()
        )],
        "{}",
        unbound.stderr
    );
}

#[test]
fn the_fleet_records_pane_on_its_server_start_names_the_overseer_and_a_native_mismatch_names_none()
{
    // Each case: the member's pane, start and native session, the start the
    // caller's server answers, and whether the turn end heals the record or
    // tells the native mismatch. A held binding is seen by its heal: the
    // record names no native session, which the heal fills from the
    // caller's; a binding that is not held leaves the record as it was.
    struct Case {
        name: &'static str,
        pane: &'static str,
        start: Option<u64>,
        session: &'static str,
        served: u64,
        healed: bool,
        unbound: bool,
    }
    let cases = [
        Case {
            name: "bound on its server's start",
            pane: PANE,
            start: Some(TURN_SERVER_START),
            session: "",
            served: TURN_SERVER_START,
            healed: true,
            unbound: false,
        },
        Case {
            name: "unstarted, its start written",
            pane: PANE,
            start: None,
            session: "",
            served: TURN_SERVER_START,
            healed: true,
            unbound: false,
        },
        Case {
            name: "another pane",
            pane: "%9",
            start: Some(TURN_SERVER_START),
            session: "",
            served: TURN_SERVER_START,
            healed: false,
            unbound: false,
        },
        Case {
            name: "another start of the same pid",
            pane: PANE,
            start: Some(TURN_SERVER_START),
            session: "",
            served: TURN_SERVER_START + 60,
            healed: false,
            unbound: false,
        },
        Case {
            name: "its pane, another native session",
            pane: PANE,
            start: Some(TURN_SERVER_START),
            session: "native-other",
            served: TURN_SERVER_START,
            healed: false,
            unbound: true,
        },
        Case {
            name: "another pane, another native session",
            pane: "%9",
            start: Some(TURN_SERVER_START),
            session: "native-other",
            served: TURN_SERVER_START,
            healed: false,
            unbound: false,
        },
    ];
    for case in cases {
        let world = TurnWorld::new();
        let (env, account) = claude_on(&world, PANE);
        let mut member = world.controller(case.pane, "claude", &account, case.session);
        match case.start {
            Some(start) => member["server_start"] = json!(start),
            None => {
                member.as_object_mut().unwrap().remove("server_start");
            }
        }
        world.plant_fleet(member.clone());
        world.serve(case.served);
        let out = stop(&world, &env);
        assert_eq!(out.code, 0, "{}: {}", case.name, out.stderr);
        let told = if case.unbound {
            vec![format!(
                "session-unbound={SESSION} harness=claude home={} remedy=orch-runtime register --fleet",
                account.display()
            )]
        } else {
            Vec::new()
        };
        assert_eq!(out.keyed(), told, "{}: {}", case.name, out.stderr);
        let after = &world.fleet()["controller"];
        if case.healed {
            assert_eq!(after["session_id"], SESSION, "{}", case.name);
            assert_eq!(after["server_start"], json!(case.served), "{}", case.name);
        } else {
            assert_eq!(after, &member, "{}: the record moved", case.name);
        }
    }
}

#[test]
fn a_record_missing_its_start_harness_or_session_is_healed_once_and_an_unwritable_one_reports_record_unhealed()
 {
    // Each case: the field the record lacks and the value the heal writes,
    // the caller's own: its server's start, its harness, its native session
    // and its account directory.
    type Healed = fn(&TurnWorld) -> Value;
    let cases: [(&str, Healed); 4] = [
        ("server_start", |_| json!(TURN_SERVER_START)),
        ("harness", |_| json!("claude")),
        ("session_id", |_| json!(SESSION)),
        ("home", |world| {
            json!(world.root.join("accounts/claude-1").display().to_string())
        }),
    ];
    for (field, healed) in cases {
        let world = TurnWorld::new();
        let (env, account) = claude_on(&world, PANE);
        let mut member = world.controller(PANE, "claude", &account, SESSION);
        member.as_object_mut().unwrap().remove(field);
        world.plant_fleet(member);
        let out = stop(&world, &env);
        assert_eq!(out.code, 0, "{field}: {}", out.stderr);
        assert!(out.keyed().is_empty(), "{field}: {}", out.stderr);
        assert_eq!(
            world.fleet()["controller"][field],
            healed(&world),
            "{field}"
        );
        let written = fs::read(world.fleet_path()).unwrap();
        let again = stop(&world, &env);
        assert!(again.keyed().is_empty(), "{field}: {}", again.stderr);
        assert_eq!(
            fs::read(world.fleet_path()).unwrap(),
            written,
            "{field}: a healed record is written again"
        );
    }

    let world = TurnWorld::new();
    let (env, account) = claude_on(&world, PANE);
    let mut member = world.controller(PANE, "claude", &account, SESSION);
    member.as_object_mut().unwrap().remove("session_id");
    world.plant_fleet(member.clone());
    let state = world.fleet_path().parent().unwrap().to_path_buf();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o555)).unwrap();
    let out = stop(&world, &env);
    fs::set_permissions(&state, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(out.code, 0, "{}", out.stderr);
    let unhealed = format!("record-unhealed={} {PANE}", world.server_pid());
    assert_eq!(out.keyed(), [unhealed.as_str()], "{}", out.stderr);
    assert_eq!(world.fleet()["controller"], member, "the record moved");
}

#[test]
fn a_session_in_tmux_with_no_pane_takes_its_controllers_pane_and_one_neither_names_is_told_once() {
    // Each world's session runs in tmux with `TMUX_PANE` lost. The file that
    // tells a session once that it is unjudged, under the home's cache.
    let told = |world: &TurnWorld| {
        world
            .home
            .join(".cache/lane-mail/unjudged")
            .join(format!("claude-{SESSION}"))
    };
    let paneless = |world: &TurnWorld| {
        let (mut env, account) = claude_on(world, PANE);
        env.retain(|(name, _)| name != "TMUX_PANE");
        (env, account)
    };

    // The fleet record names this native session on `PANE` and no start: the
    // recovered pane keys the session, and the heal writes its start.
    let world = TurnWorld::new();
    let (env, account) = paneless(&world);
    let mut member = world.controller(PANE, "claude", &account, SESSION);
    member.as_object_mut().unwrap().remove("server_start");
    world.plant_fleet(member);
    let out = stop(&world, &env);
    assert_eq!(out.code, 0, "controller: {}", out.stderr);
    assert_eq!(out.stdout, "", "controller: {}", out.stderr);
    assert!(out.keyed().is_empty(), "controller: {}", out.stderr);
    assert_eq!(
        world.fleet()["controller"]["server_start"],
        json!(TURN_SERVER_START),
        "controller: the recovered pane keyed nothing"
    );
    assert!(fs::metadata(told(&world)).is_err(), "controller: told");

    // The record names this native session on `PANE` at another start of
    // its server: a subagent's turn end is not
    // told, the session is told once through Claude's visible warning, and
    // its next turn end passes.
    let world = TurnWorld::new();
    let (env, account) = paneless(&world);
    world.plant_fleet(world.controller(PANE, "claude", &account, SESSION));
    world.serve(TURN_SERVER_START + 60);
    let subagent = json!({ "session_id": SESSION, "hook_event_name": "SubagentStop" }).to_string();
    let out = world.turn(&world.checkout, "claude", &[], &subagent, &env);
    assert_eq!(out.code, 0, "subagent: {}", out.stderr);
    assert_eq!(out.stdout, "", "subagent: told");
    assert!(
        fs::metadata(told(&world)).is_err(),
        "subagent: recorded told"
    );
    let out = stop(&world, &env);
    assert_eq!(out.code, 0, "neither: {}", out.stderr);
    let notice: Value = serde_json::from_str(&out.stdout).unwrap_or(Value::Null);
    let first = notice["systemMessage"]
        .as_str()
        .and_then(|text| text.lines().next());
    assert_eq!(
        first,
        Some("lane-mail-check: session-unjudged=missing-pane"),
        "neither: {} {}",
        out.stdout,
        out.stderr
    );
    assert!(
        fs::metadata(told(&world)).is_ok(),
        "neither: not recorded told"
    );
    let again = stop(&world, &env);
    assert_eq!(again.code, 0, "neither again: {}", again.stderr);
    assert_eq!(again.stdout, "", "neither again: told twice");
    assert_eq!(
        world.fleet()["controller"]["server_start"],
        json!(TURN_SERVER_START)
    );

    // An automatic compaction of a session neither names is refused, and
    // records no told file: its next turn end is still told.
    let world = TurnWorld::new();
    let (env, _) = paneless(&world);
    let payload = json!({ "session_id": SESSION, "trigger": "auto" }).to_string();
    let out = world.turn(&world.checkout, "claude", &["compact"], &payload, &env);
    assert_eq!(out.code, 2, "compact: {}", out.stderr);
    assert_eq!(
        out.keyed(),
        ["session-unjudged=missing-pane"],
        "compact: {}",
        out.stderr
    );
    assert!(fs::metadata(told(&world)).is_err(), "compact: told");

    // A Pi session neither names is told as context, and a told file that
    // cannot be written is said under the notice's answer.
    let world = TurnWorld::new();
    let (env, _) = paneless(&world);
    fs::create_dir_all(&world.home).unwrap();
    fs::write(world.home.join(".cache"), "").unwrap();
    let payload = json!({ "session_id": SESSION }).to_string();
    let out = world.turn(&world.checkout, "pi", &[], &payload, &env);
    assert_eq!(out.code, 0, "pi: {}", out.stderr);
    let notice: Value = serde_json::from_str(&out.stdout).unwrap_or(Value::Null);
    let first = notice["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .and_then(|text| text.lines().next());
    assert_eq!(
        first,
        Some("lane-mail-check: session-unjudged=missing-pane"),
        "pi: {} {}",
        out.stdout,
        out.stderr
    );
    let unwritten = format!(
        "session-unjudged-cache={}",
        world
            .home
            .join(format!(".cache/lane-mail/unjudged/pi-{SESSION}"))
            .display()
    );
    assert_eq!(out.keyed(), [unwritten.as_str()], "pi: {}", out.stderr);

    // A Codex session neither names is told at its row through Codex's
    // visible warning, as Claude Code's is.
    let world = TurnWorld::new();
    let mut env = world.on_pane(PANE);
    env.retain(|(name, _)| name != "TMUX_PANE");
    env.push((
        "CODEX_HOME".to_owned(),
        world.root.join("accounts/codex-1").display().to_string(),
    ));
    let payload = json!({ "session_id": SESSION, "hook_event_name": "SessionStart" }).to_string();
    let out = world.turn(
        &world.checkout,
        "codex",
        &["row", "SessionStart"],
        &payload,
        &env,
    );
    assert_eq!(out.code, 0, "codex: {}", out.stderr);
    let notice: Value = serde_json::from_str(&out.stdout).unwrap_or(Value::Null);
    let first = notice["systemMessage"]
        .as_str()
        .and_then(|text| text.lines().next());
    assert_eq!(
        first,
        Some("lane-mail-check: session-unjudged=missing-pane"),
        "codex: {} {}",
        out.stdout,
        out.stderr
    );

    // A Copilot context reading of a session neither names is refused with
    // nothing on stdout and records no told file; a compaction Copilot did
    // not start itself recovers nothing and passes.
    let world = TurnWorld::new();
    let mut env = world.on_pane(PANE);
    env.retain(|(name, _)| name != "TMUX_PANE");
    env.push((
        "COPILOT_HOME".to_owned(),
        world.root.join("accounts/copilot-1").display().to_string(),
    ));
    let reading = json!({ "session_id": SESSION, "cwd": world.checkout,
                          "current_tokens": 199_000, "token_limit": 272_000 });
    let out = world.turn(
        &world.checkout,
        "copilot",
        &["usage"],
        &reading.to_string(),
        &env,
    );
    assert_eq!(out.code, 2, "copilot: {}", out.stderr);
    assert_eq!(out.stdout, "", "copilot: {}", out.stderr);
    assert_eq!(
        out.keyed(),
        ["session-unjudged=missing-pane"],
        "copilot: {}",
        out.stderr
    );
    let cache = world.home.join(".cache/lane-mail/unjudged");
    assert!(fs::metadata(&cache).is_err(), "copilot: told");
    let (env, _) = paneless(&world);
    let payload = json!({ "session_id": SESSION, "trigger": "manual" }).to_string();
    let out = world.turn(&world.checkout, "claude", &["compact"], &payload, &env);
    assert_eq!(out.code, 0, "manual compact: {}", out.stderr);
    assert!(out.keyed().is_empty(), "manual compact: {}", out.stderr);
    assert!(fs::metadata(&cache).is_err(), "manual compact: told");
}

/// A Herdr core stand-in serving at `socket`: its `hello` names the core
/// `id` at a supported version, and it answers every other call that no
/// such terminal stands, so no proof past the `hello` holds.
fn core_named(socket: &std::path::Path, id: &'static str) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            std::thread::spawn(move || {
                let Ok(mut writer) = stream.try_clone() else {
                    return;
                };
                for line in BufReader::new(stream).lines() {
                    let Ok(request) = line.map(|line| serde_json::from_str::<Value>(&line)) else {
                        return;
                    };
                    let Ok(request) = request else { return };
                    let reply = if request["method"] == "hello" {
                        json!({"jsonrpc": "2.0", "id": request["id"], "result": {
                            "core": {"id": id}, "version": "0.1.23", "generation": 1, "framed": false,
                        }})
                    } else {
                        json!({"jsonrpc": "2.0", "id": request["id"], "error": {
                            "code": -32004, "message": "no such terminal", "data": {"kind": "not_found"},
                        }})
                    };
                    if writeln!(writer, "{reply}").is_err() {
                        return;
                    }
                }
            });
        }
    });
}

/// Two cores hand out the same local address, so a terminal is its core id
/// and its address together. The fleet binds `c1/t1`. A caller at `t1` on
/// `c1` is judged against that binding: these stand-in cores prove no
/// terminal, so its binding reads unjudged. A caller at `t1` on `c2` is
/// another terminal: the record binds it nothing, nothing reads unjudged,
/// and a managed one writes its Stop row under its own launch key. A
/// managed caller names its core in `AGENT_RUNTIME_TERMINAL`; one started
/// by hand names its address alone, and the `hello` on its own terminal
/// socket names its core.
#[test]
fn two_cores_holding_one_address_keep_separate_bindings_and_rows() {
    struct Case {
        name: &'static str,
        managed: bool,
        core: &'static str,
        judged: bool,
    }
    let cases = [
        Case {
            name: "managed on the recorded core",
            managed: true,
            core: "c1",
            judged: true,
        },
        Case {
            name: "managed on another core",
            managed: true,
            core: "c2",
            judged: false,
        },
        Case {
            name: "by hand on the recorded core",
            managed: false,
            core: "c1",
            judged: true,
        },
        Case {
            name: "by hand on another core",
            managed: false,
            core: "c2",
            judged: false,
        },
    ];
    for case in cases {
        let world = TurnWorld::new();
        let (tmux, account) = claude_on(&world, PANE);
        let socket = world.root.join(format!("{}.sock", case.core));
        core_named(&socket, case.core);
        let overseer = world.checkout.join("tmp/lane-mail/overseer");
        fs::create_dir_all(&overseer).unwrap();
        let tmux_member = world.controller(PANE, "claude", &account, SESSION);
        let process = json!({
            "pid": tmux_member["harness_pid"].as_str().unwrap().parse::<u32>().unwrap(),
            "start": tmux_member["harness_start"],
        });
        let member = json!({
            "runtime": "herdr",
            "generation": 1,
            "harness": "claude",
            "home": account.display().to_string(),
            "cwd": world.checkout.display().to_string(),
            "session_id": SESSION,
            "herdr": {
                "terminal": {"core": {"id": "c1"}, "address": "t1"},
                "original": process,
                "foreground": process,
            },
        });
        world.plant_fleet(member);
        let before = world.fleet();
        let mut env: Vec<(String, String)> = tmux
            .into_iter()
            .filter(|(name, _)| name == "CLAUDE_CONFIG_DIR")
            .collect();
        let socket = socket.display().to_string();
        for (name, value) in [
            ("AGENT_RUNTIME_HOST", "hc"),
            ("HC_TERMINAL_ID", "t1"),
            ("HC_TERMINAL_SOCKET", &socket),
            ("HC_SOCKET", &socket),
        ] {
            env.push((name.to_owned(), value.to_owned()));
        }
        let key = format!("{}/t1", case.core);
        if case.managed {
            env.push((
                agent_runtime::host::HERDR_TERMINAL_VAR.to_owned(),
                key.clone(),
            ));
        }
        let out = stop(&world, &env);
        assert_eq!(out.code, 0, "{}: {}", case.name, out.stderr);
        assert_eq!(
            out.keyed().contains(&"controller-unjudged=herdr"),
            case.judged,
            "{}: {}",
            case.name,
            out.stderr
        );
        assert_eq!(world.fleet(), before, "{}: the record moved", case.name);
        let rows = |key: &str| agent_runtime::rows::managed_herdr_session_file(&overseer, key);
        if case.managed {
            let own = rows(&key).unwrap();
            assert_eq!(
                own.is_file(),
                !case.judged,
                "{}: its own rows: {}",
                case.name,
                out.stderr
            );
        }
        if case.core == "c2" {
            assert!(
                !rows("c1/t1").unwrap().exists(),
                "{}: the recorded terminal's rows",
                case.name
            );
        }
    }
}

/// A Herdr core of this row's own under `root`, its home, configuration,
/// state and socket all there, so no row reaches the operator's core.
struct OwnCore {
    root: PathBuf,
}

impl OwnCore {
    fn hc(&self, args: &[&str]) -> std::process::Output {
        let mut command = std::process::Command::new("hc");
        command.args(args).env("HOME", &self.root);
        for (name, dir) in [
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_STATE_HOME", "state"),
        ] {
            command.env(name, self.root.join(dir));
        }
        command
            .env("XDG_RUNTIME_DIR", &self.root)
            .env("HC_SOCKET", self.socket())
            .env_remove("HC_TERMINAL_ID")
            .env_remove("HC_TERMINAL_SOCKET")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .output()
            .unwrap()
    }

    fn socket(&self) -> PathBuf {
        self.root.join("hc.sock")
    }
}

impl Drop for OwnCore {
    fn drop(&mut self) {
        let _ = self.hc(&["server", "stop"]);
    }
}

/// An engine rows file names a hash of its terminal, so the retention
/// removes an unnamed one by its age alone, even while its session lives.
/// A session started by hand in a terminal of a real core writes its Stop
/// row, the file goes, and its next turn end writes the file again.
#[test]
fn a_live_session_started_by_hand_whose_rows_file_left_writes_it_at_its_next_turn_end() {
    if !std::process::Command::new("hc")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
    {
        return;
    }
    let world = TurnWorld::new();
    let core_dir = tempfile::tempdir().unwrap();
    let core = OwnCore {
        root: core_dir.path().to_path_buf(),
    };
    let started = core.hc(&["server", "start"]);
    assert!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    let overseer = world.checkout.join("tmp/lane-mail/overseer");
    fs::create_dir_all(&overseer).unwrap();
    let harness = world.root.join("claude");
    let payload = world.root.join("stop.json");
    fs::write(
        &payload,
        json!({ "session_id": SESSION, "cwd": world.checkout }).to_string(),
    )
    .unwrap();
    let gate = world.root.join("gate");
    let ended = |n: u32| world.root.join(format!("turn-{n}"));
    let quoted =
        |path: &std::path::Path| agent_runtime::launch::shell_quote(&path.display().to_string());
    let script = format!(
        "#!/bin/bash\nexport HC_SOCKET=\"$HC_TERMINAL_SOCKET\" AGENT_RUNTIME_HOST=hc\nexport CLAUDE_CONFIG_DIR={home} CLAUDE_PROJECT_DIR={checkout}\nexport AGENT_RUNTIME_HARNESS_BINARIES=claude={harness}\nturn() {{ {orch} --no-private-env turn-end --hook-dir {hooks} <{payload} 2>\"$1.err\"; : >\"$1\"; }}\nturn {first}\nwhile [ ! -f {gate} ]; do sleep 0.02; done\nturn {second}\nexec sleep 30\n",
        home = quoted(&world.root.join("accounts/claude-1")),
        checkout = quoted(&world.checkout),
        harness = quoted(&harness),
        orch = quoted(&binary()),
        hooks = quoted(&world.hooks("claude")),
        payload = quoted(&payload),
        first = quoted(&ended(1)),
        gate = quoted(&gate),
        second = quoted(&ended(2)),
    );
    fs::write(&harness, script).unwrap();
    fs::set_permissions(&harness, fs::Permissions::from_mode(0o755)).unwrap();
    let run = core.hc(&[
        "run",
        "--json",
        "--bg",
        "--cwd",
        world.checkout.to_str().unwrap(),
        "--",
        harness.to_str().unwrap(),
    ]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let turned = |n: u32| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !ended(n).exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "turn {n} never ended: {}",
                String::from_utf8_lossy(&core.hc(&["read", "t1"]).stdout)
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        fs::read_to_string(world.root.join(format!("turn-{n}.err"))).unwrap_or_default()
    };
    let engine_rows = || -> Vec<PathBuf> {
        fs::read_dir(&overseer)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("session-hc-"))
            })
            .collect()
    };
    let said = turned(1);
    let first = engine_rows();
    assert_eq!(first.len(), 1, "{first:?}: {said}");
    fs::remove_file(&first[0]).unwrap();
    fs::write(&gate, "").unwrap();
    let said = turned(2);
    assert_eq!(engine_rows(), first, "{said}");
    let row: Value = serde_json::from_str(
        fs::read_to_string(&first[0])
            .unwrap()
            .lines()
            .last()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(row["event"], "Stop", "{row}");
}

/// An engine overseer that registers by hand, as `overseer-session-events.md`
/// routes `home-unnamed` and `home-mismatch`, is recorded with the rows file
/// its own turn ends write, on a terminal of a real core: a managed launch's,
/// the one its launch key `AGENT_RUNTIME_TERMINAL` names; a session started
/// by hand, with no launch key, the one its proven binding names. Its start
/// row is read from there and its Stop row lands there. Defect: the record
/// names the other kind's file, which no turn end of this session writes, so
/// the watch reads no Stop and the retention ages the written file out.
#[test]
fn an_engine_overseer_registers_the_rows_file_its_turn_ends_write() {
    if !std::process::Command::new("hc")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
    {
        return;
    }
    for managed in [true, false] {
        engine_registration(managed);
    }
}

/// One row of [`an_engine_overseer_registers_the_rows_file_its_turn_ends_write`].
fn engine_registration(managed: bool) {
    let world = TurnWorld::new();
    let core_dir = tempfile::tempdir().unwrap();
    let core = OwnCore {
        root: core_dir.path().to_path_buf(),
    };
    // Adoption reads the core's guarded shell entry, as provisioning
    // installs it.
    let guard = core.root.join(".local/bin/agent-terminal-shell");
    let config = core.root.join("config/herdr-core");
    fs::create_dir_all(guard.parent().unwrap()).unwrap();
    fs::create_dir_all(&config).unwrap();
    fs::write(&guard, "#!/bin/sh\nexec sleep 30\n").unwrap();
    fs::set_permissions(&guard, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        config.join("config.toml"),
        format!("shell = {}\n", json!([guard])),
    )
    .unwrap();
    let started = core.hc(&["server", "start"]);
    assert!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    let status: Value =
        serde_json::from_slice(&core.hc(&["server", "status", "--json"]).stdout).unwrap();
    let core_id = status["core"]["id"].as_str().unwrap().to_owned();
    let mut init = isolated();
    let init = init
        .args(["state", "init", "--fleet"])
        .current_dir(&world.checkout)
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let overseer = world.checkout.join("tmp/lane-mail/overseer");
    fs::create_dir_all(&overseer).unwrap();
    let harness = world.root.join("claude");
    let payload = world.root.join("turn.json");
    fs::write(
        &payload,
        json!({ "session_id": SESSION, "cwd": world.checkout }).to_string(),
    )
    .unwrap();
    let registration = world.root.join("registration.json");
    let ended = world.root.join("turn-ended");
    let quoted =
        |path: &std::path::Path| agent_runtime::launch::shell_quote(&path.display().to_string());
    let script = format!(
        "#!/bin/bash\nexport HC_SOCKET=\"$HC_TERMINAL_SOCKET\" AGENT_RUNTIME_HOST=hc\n{launch_key}\nexport CLAUDE_CONFIG_DIR={home} CLAUDE_PROJECT_DIR={checkout} ORCH_STATE_DIR={state}\nexport AGENT_RUNTIME_HARNESS_BINARIES=claude={harness}\nexport LANE_MAIL_CLI={mail}\n{orch} --no-private-env turn-end --hook-dir {hooks} row SessionStart <{payload}\n{orch} --no-private-env register --fleet >{registration} 2>&1\n{orch} --no-private-env turn-end --hook-dir {hooks} <{payload} 2>{ended}.err\n: >{ended}\nexec sleep 30\n",
        launch_key = if managed {
            format!(
                "export {}={core_id}/\"$HC_TERMINAL_ID\"",
                agent_runtime::host::HERDR_TERMINAL_VAR
            )
        } else {
            String::new()
        },
        home = quoted(&world.root.join("accounts/claude-1")),
        checkout = quoted(&world.checkout),
        state = quoted(&world.checkout.join("tmp")),
        harness = quoted(&harness),
        mail = quoted(lane_mail()),
        orch = quoted(&binary()),
        hooks = quoted(&world.hooks("claude")),
        payload = quoted(&payload),
        registration = quoted(&registration),
        ended = quoted(&ended),
    );
    fs::write(&harness, script).unwrap();
    fs::set_permissions(&harness, fs::Permissions::from_mode(0o755)).unwrap();
    let run = core.hc(&[
        "run",
        "--json",
        "--bg",
        "--cwd",
        world.checkout.to_str().unwrap(),
        "--",
        harness.to_str().unwrap(),
    ]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let terminal: Value = serde_json::from_slice(&run.stdout).unwrap();
    let address = terminal["address"].as_str().unwrap().to_owned();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !ended.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the turn never ended: {}",
            String::from_utf8_lossy(&core.hc(&["read", &address]).stdout)
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let registered = fs::read_to_string(&registration).unwrap();
    let said = fs::read_to_string(world.root.join("turn-ended.err")).unwrap_or_default();
    let recorded = world.fleet()["controller"]["session_rows"]
        .as_str()
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("managed={managed}: no rows file recorded: {registered}"));
    if managed {
        let launched = agent_runtime::rows::managed_herdr_session_file(
            &overseer,
            &format!("{core_id}/{address}"),
        )
        .unwrap();
        assert_eq!(recorded, launched, "{registered}");
    }
    let text = fs::read_to_string(&recorded).unwrap_or_else(|e| {
        panic!(
            "managed={managed}: the recorded {} was never written ({e}): {said}",
            recorded.display()
        )
    });
    let last: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert_eq!(last["event"], "Stop", "managed={managed}: {last}: {said}");
}
