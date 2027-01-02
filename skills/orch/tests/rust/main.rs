//! Process-protocol tests of the `orch-runtime` executable: they run the
//! built binary against the released-shape fixtures beside this file.
#![allow(
    clippy::disallowed_methods,
    reason = "the process tests run the built binary"
)]

use std::fs;
use std::path::{Path, PathBuf};
mod support;

use std::process::Output;

const ITEM: &str = include_str!("fixtures/workflow-state-KEN-4687.json");
const FLEET: &str = include_str!("fixtures/workflow-state-oversee.json");
const NEWER: &str = include_str!("fixtures/workflow-state-newer.json");

fn run(args: &[&str], paths: &[&Path]) -> Output {
    let mut command = support::isolated();
    command.args(args);
    for path in paths {
        command.arg(path);
    }
    command.output().unwrap()
}

fn reply(out: &Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "no reply: {e}\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn first_stderr_line(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, text).unwrap();
    path
}

#[test]
fn version_prints_the_protocol_reply() {
    let out = run(&["version"], &[]);
    assert!(out.status.success());
    let answer = reply(&out);
    assert_eq!(answer["protocol"], "orch-runtime-v1");
    assert_eq!(answer["ok"], true);
    assert_eq!(answer["result"]["protocol"], "orch-runtime-v1");
    assert_eq!(
        answer["result"]["agent_runtime_protocol"],
        "agent-runtime-v1"
    );
}

/// `orch-runtime ready` in `root` under `env`, its stdout lines and exit.
/// The Copilot CLI a launch runs is [`copilot_cli`] naming no token route,
/// unless `env` names another, so no row reads this host's install.
fn ready_in(root: &Path, args: &[&str], env: &[(&str, &std::ffi::OsStr)]) -> (Vec<String>, i32) {
    enrolled_checkout(root);
    let mut command = support::isolated();
    command.arg("ready").args(args).current_dir(root);
    command.env(
        "AGENT_RUNTIME_HARNESS_BINARIES",
        format!("copilot={}", copilot_cli(root, false).display()),
    );
    for (name, value) in env {
        command.env(name, value);
    }
    let out = command.output().unwrap();
    let lines = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    (lines, out.status.code().unwrap_or(-1))
}

/// `root` as a checkout of the repository the fixture host is enrolled for,
/// unless it is one already.
fn enrolled_checkout(root: &Path) {
    if !root.join(".git").exists() {
        support::git_checkout(root);
        let url = format!("https://github.com/{}.git", support::FIXTURE_REPO);
        support::git(root, &["remote", "add", "origin", &url]);
        support::github_skill_under(root);
    }
}

/// A stub Copilot CLI under `root` whose environment help names
/// `COPILOT_GITHUB_TOKEN` where `routed`, as 1.0.124's does.
fn copilot_cli(root: &Path, routed: bool) -> PathBuf {
    let (name, help) = if routed {
        (
            "copilot-routed",
            "`COPILOT_GITHUB_TOKEN`, `GH_TOKEN`, `GITHUB_TOKEN`",
        )
    } else {
        ("copilot-unrouted", "`GH_TOKEN`, `GITHUB_TOKEN`")
    };
    let path = root.join(name);
    support::write_executable(
        &path,
        format!(
            "#!/bin/sh
[ \"$1\" = --no-auto-update ] || exit 3
shift
case \"$1\" in
--help) printf '%s\\n' '  --session-id <id>' '  --secret-env-vars [<vars>...]' ;;
help) echo '{help}' ;;
*) exit 2 ;;
esac
"
        ),
    );
    path
}

/// The lines `ready` says beside the launch duty: each harness a launch
/// runs unconfined by name on this host, Copilot CLI's where it names no
/// token route and every harness's off Linux.
fn unconfined() -> Vec<&'static str> {
    if cfg!(target_os = "linux") {
        vec!["confinement=off harness=copilot cause=token-on-session-bus"]
    } else {
        vec![
            "confinement=off harness=claude cause=macos-profile-unbuilt",
            "confinement=off harness=codex cause=macos-profile-unbuilt",
            "confinement=off harness=copilot cause=token-on-session-bus",
            "confinement=off harness=pi cause=macos-profile-unbuilt",
        ]
    }
}

/// A Linux host without the confinement cannot launch a confined lane:
/// `ready` names `bwrap` absent with its install, or a wrapper whose trial
/// the kernel refuses with the user-namespace fix, beside the Copilot CLI
/// lanes it launches unconfined, and exits 1.
#[test]
#[cfg(target_os = "linux")]
fn ready_names_a_host_without_the_confinement_and_its_fix() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let no_bwrap = std::ffi::OsString::from(support::path_without(&root.join("bin"), &["bwrap"]));
    let (lines, code) = ready_in(&root, &["--duty", "launch"], &[("PATH", &no_bwrap)]);
    assert_eq!(
        (lines, code),
        (
            vec![
                "unready duty=launch program=bwrap cause=bwrap-missing fix=install-bwrap"
                    .to_owned(),
                "confinement=off harness=copilot cause=token-on-session-bus".to_owned(),
            ],
            1
        )
    );
    let refusing = root.join("refusing");
    fs::create_dir_all(&refusing).unwrap();
    support::write_executable(
        &refusing.join("bwrap"),
        "#!/bin/sh\necho 'bwrap: setting up uid map: Permission denied' >&2\nexit 1\n",
    );
    let path = std::ffi::OsString::from(support::tool_path(&[&refusing]));
    let (lines, code) = ready_in(&root, &["--duty", "launch"], &[("PATH", &path)]);
    assert_eq!(
        (lines, code),
        (
            vec![
                "unready duty=launch program=bwrap cause=userns-off fix=enable-unprivileged-user-namespaces".to_owned(),
                "confinement=off harness=copilot cause=token-on-session-bus".to_owned(),
            ],
            1
        )
    );
}

/// `ready` names Copilot lanes unconfined only where the Copilot CLI a
/// launch runs names no token route.
#[test]
#[cfg(target_os = "linux")]
fn ready_names_copilot_unconfined_only_where_its_cli_names_no_token_route() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    support::write_executable(&bin.join("bwrap"), "#!/bin/sh\nexit 0\n");
    let path = support::tool_path(&[&bin]);
    for routed in [true, false] {
        let binaries = format!("copilot={}", copilot_cli(&root, routed).display());
        let (lines, code) = ready_in(
            &root,
            &["--duty", "launch"],
            &[
                ("AGENT_RUNTIME_HARNESS_BINARIES", binaries.as_ref()),
                ("PATH", path.as_ref()),
            ],
        );
        assert_eq!(code, 0, "routed={routed}: {lines:?}");
        assert!(
            lines.iter().any(|line| line == "ready duty=launch"),
            "routed={routed}: {lines:?}"
        );
        assert_eq!(
            lines
                .iter()
                .any(|line| line == "confinement=off harness=copilot cause=token-on-session-bus"),
            !routed,
            "routed={routed}: {lines:?}"
        );
    }
    let failed = root.join("copilot-failed");
    support::write_executable(&failed, "#!/bin/sh\nexit 12\n");
    let binaries = format!("copilot={}", failed.display());
    let (lines, code) = ready_in(
        &root,
        &["--duty", "launch"],
        &[
            ("AGENT_RUNTIME_HARNESS_BINARIES", binaries.as_ref()),
            ("PATH", path.as_ref()),
        ],
    );
    assert_eq!(code, 0, "{lines:?}");
    assert!(
        lines.iter().any(|line| line == "ready duty=launch"),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line
            .starts_with("confinement=refused harness=copilot cause=copilot-capability-unread ")
            && line.ends_with("probe=exit-12")),
        "{lines:?}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.starts_with("confinement=off harness=copilot ")),
        "{lines:?}"
    );
}

/// Readiness names the outside state link and its target. A stow-style
/// Codex seat with only links to read-only entries reports confinement on.
#[test]
#[cfg(target_os = "linux")]
fn ready_names_a_codex_seat_linked_outside_its_grants() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let shared = root.join("shared");
    fs::create_dir_all(shared.join("sessions")).unwrap();
    write(&shared, "config.toml", "");
    write(&shared, "hooks.json", "{\"hooks\": {}}\n");
    write(&shared, "AGENTS.md", "operator\n");
    fs::create_dir_all(shared.join("rules")).unwrap();
    fs::create_dir_all(shared.join("skills")).unwrap();
    let [linked, plain, rollback] =
        ["codex-linked", "codex-plain", "codex-rollback"].map(|name| root.join(name));
    for seat in [&linked, &plain, &rollback] {
        fs::create_dir_all(seat).unwrap();
        write(seat, "auth.json", "{}");
        for name in ["config.toml", "hooks.json", "AGENTS.md", "rules", "skills"] {
            symlink(shared.join(name), seat.join(name)).unwrap();
        }
    }
    symlink(shared.join("sessions"), linked.join("sessions")).unwrap();
    let database_dir = plain.join("shared-state");
    fs::create_dir(&database_dir).unwrap();
    let database = database_dir.join("state_5.sqlite");
    create_sqlite_database(&database, "delete");
    let database_link = rollback.join("state_5.sqlite");
    symlink(&database, &database_link).unwrap();
    let dirs = std::env::join_paths([&linked, &plain, &rollback]).unwrap();
    let (lines, _) = ready_in(
        &root,
        &["--duty", "launch"],
        &[("AGENT_RUNTIME_ACCOUNT_DIRS", &dirs)],
    );
    let named: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains(" harness=codex cause=linked-seat "))
        .collect();
    assert!(
        !named
            .iter()
            .any(|line| line.contains(&format!("seat={}", plain.display()))),
        "stow-style seat gave cause=linked-seat: {lines:?}"
    );
    assert_eq!(named.len(), 1, "{lines:?}");
    let (sessions, target) = (linked.join("sessions"), shared.join("sessions"));
    assert_linked_seat(named[0], &linked, &sessions, &target);
    assert!(
        lines.contains(&format!(
            "confinement=on harness=codex seat={}",
            plain.display()
        )),
        "{lines:?}"
    );
    assert!(lines.contains(&format!(
        "confinement=refused harness=codex cause=shared-sqlite-wal-required seat={} link={} target={}",
        rollback.display(),
        database_link.display(),
        database.display()
    )));
    let writable_dirs = std::env::join_paths([database_dir, shared.join("sessions")]).unwrap();
    let (lines, _) = ready_in(
        &root,
        &["--duty", "launch"],
        &[
            ("AGENT_RUNTIME_ACCOUNT_DIRS", &dirs),
            ("ORCH_LANE_WRITABLE", &writable_dirs),
        ],
    );
    for seat in [&linked, &rollback] {
        assert!(
            lines.contains(&format!(
                "confinement=on harness=codex seat={}",
                seat.display()
            )),
            "{lines:?}"
        );
    }
}

/// The line of a Codex seat whose start refuses over `link`, with the
/// refusal's own path and repair.
#[cfg(target_os = "linux")]
fn assert_linked_seat(line: &str, seat: &Path, link: &Path, target: &Path) {
    let fields = format!(
        "confinement=refused harness=codex cause=linked-seat seat={} target={} path={} fix=",
        seat.display(),
        target.display(),
        link.display()
    );
    assert!(
        line.len() > fields.len() && line.starts_with(&fields),
        "{line}"
    );
}

/// Each harness whose start this computer's own setting would refuse reads
/// `refused` with the refusal's fields, before any start; an unknown word
/// refuses too and leaves the report whole. The closed network speaks first
/// where both stand. A linked Codex seat reads `refused` under every value.
#[test]
#[cfg(target_os = "linux")]
fn ready_names_each_start_the_user_s_setting_refuses() {
    const KEY: &str = "AGENT_RUNTIME_UNCONFINED_START";
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let seat = root.join("codex-linked");
    let shared = root.join("shared");
    fs::create_dir_all(&seat).unwrap();
    fs::create_dir_all(&shared).unwrap();
    write(&seat, "auth.json", "{}");
    std::os::unix::fs::symlink(&shared, seat.join("sessions")).unwrap();
    let config = root.join("config");
    let settings = config.join("kendex/user-settings");
    fs::create_dir_all(&settings).unwrap();
    let path = {
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        support::write_executable(&bin.join("bwrap"), "#!/bin/sh\nexit 0\n");
        support::write_executable(&bin.join("pasta"), "#!/bin/sh\nexit 0\n");
        support::tool_path(&[&bin])
    };
    let set = |fix: &str| Some((KEY, fix.to_owned()));
    let word = "set-refuse-or-unset-it value=on";
    for (value, network, copilot) in [
        ("", "", None),
        ("refuse", "", set("update-copilot-cli")),
        ("on", "", set(word)),
        (
            "refuse",
            "closed",
            Some(("ORCH_LANE_NETWORK", "unset-ORCH_LANE_NETWORK".to_owned())),
        ),
    ] {
        write(
            &settings,
            "env.toml",
            &format!("[env]\n{KEY} = \"{value}\"\n"),
        );
        let (lines, _) = ready_in(
            &root,
            &["--duty", "launch"],
            &[
                ("PATH", path.as_ref()),
                ("XDG_CONFIG_HOME", config.as_ref()),
                ("AGENT_RUNTIME_ACCOUNT_DIRS", seat.as_ref()),
                ("ORCH_LANE_NETWORK", network.as_ref()),
            ],
        );
        let (state, off) = match &copilot {
            Some((setting, fix)) => ("refused", format!(" setting={setting} fix={fix}")),
            None => ("off", String::new()),
        };
        assert_eq!(lines.len(), 3, "{value} {network}: {lines:?}");
        assert_eq!(
            lines[1],
            format!("confinement={state} harness=copilot cause=token-on-session-bus{off}"),
            "{value} {network}"
        );
        assert_linked_seat(&lines[2], &seat, &seat.join("sessions"), &shared);
    }
}

/// A checkout for whose repository this computer holds no worker token is
/// named by the refusal its start would get, never ready, and so is one
/// whose repository cannot be read.
#[test]
#[cfg(target_os = "linux")]
fn ready_names_a_checkout_without_a_worker_token() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let env = [("XDG_RUNTIME_DIR", runtime.as_os_str())];
    let launch = |env: &[(&str, &std::ffi::OsStr)]| {
        let (lines, code) = ready_in(&root, &["--duty", "launch"], env);
        (lines[0].clone(), code)
    };
    let missing = format!(
        "unready duty=launch refused=lane-gh-token-missing repo=o/r path={} cause=absent \
         fix=enroll-the-repository-in-the-fleet-token-renewer",
        runtime.join("fleet-worker/o/r/token").display()
    );
    assert_eq!(launch(&env), (missing, 1));
    support::plant_fleet_token(&runtime, support::FIXTURE_REPO);
    assert_eq!(launch(&env), ("ready duty=launch".to_owned(), 0));
    support::git(&root, &["remote", "remove", "origin"]);
    assert_eq!(
        launch(&env),
        (
            "unready duty=launch refused=repo-unresolved cause=unresolved \
             fix=name-the-repository-in-the-origin-remote"
                .to_owned(),
            1
        )
    );
}

#[cfg(target_os = "linux")]
fn create_sqlite_database(path: &Path, mode: &str) {
    let output = std::process::Command::new("python3")
        .args([
            "-I",
            "-c",
            "import sqlite3, sys\nwith sqlite3.connect(sys.argv[1]) as db:\n    assert db.execute('PRAGMA journal_mode=' + sys.argv[2]).fetchone() == (sys.argv[2],)\n    db.execute('CREATE TABLE seed (value INTEGER)')",
        ])
        .arg(path)
        .arg(mode)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[cfg(target_os = "linux")]
fn a_codex_shared_store_survives_host_reopen_without_writable_siblings() {
    const ROW: &str = "a_codex_shared_store_survives_host_reopen_without_writable_siblings";
    const CHILD: &str = "ORCH_TEST_SHARED_STORE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let mut child = support::program(std::env::current_exe().unwrap());
        child.args([ROW, "--exact", "--test-threads=1"]);
        child.env(CHILD, "1");
        if let Some(required) = std::env::var_os("ORCH_REQUIRE_CLOSED_NETWORK") {
            child.env("ORCH_REQUIRE_CLOSED_NETWORK", required);
        }
        let out = child.output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("test result: ok. 1 passed;"),
            "{ROW} in its isolated child:\n{stdout}{}",
            support::stderr(&out)
        );
        return;
    }
    codex_shared_store(None);
    if let Some(network) = closed_network(None) {
        codex_shared_store(Some(network));
    }
}

#[cfg(target_os = "linux")]
#[allow(
    clippy::print_stderr,
    reason = "report an unavailable Linux namespace in the test log"
)]
fn codex_shared_store(network: Option<agent_runtime::confine::ClosedNetwork>) {
    use agent_runtime::confine::{self, Confinement, Grants, Host, SharedSqlite, Word};
    use agent_runtime::launch;
    use std::io::{BufRead as _, BufReader};
    use std::os::unix::fs::symlink;
    use std::process::{Command, Stdio};

    if let Err(error) = confine::probe(Host::Linux, std::env::var_os("PATH").as_deref(), None) {
        eprintln!("SQLite namespace check unavailable: {error}");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let primary = root.join("first");
    let seat = root.join("second");
    let sessions = primary.join("sessions");
    let dotfiles = root.join("dotfiles");
    fs::create_dir_all(&sessions).unwrap();
    fs::create_dir(&seat).unwrap();
    fs::create_dir_all(dotfiles.join("rules")).unwrap();
    fs::write(dotfiles.join("config.toml"), "").unwrap();
    for name in ["config.toml", "rules"] {
        symlink(dotfiles.join(name), primary.join(name)).unwrap();
    }
    let db = primary.join("state_5.sqlite");
    symlink(&db, seat.join("state_5.sqlite")).unwrap();
    symlink(&sessions, seat.join("sessions")).unwrap();
    let script = r#"
import errno
import pathlib
import socket
import sqlite3
import sys

role, seat, db = sys.argv[1], *map(pathlib.Path, sys.argv[2:])
sidecars = [pathlib.Path(str(db) + suffix) for suffix in ("-wal", "-shm")]

def inodes():
    return [path.stat().st_ino for path in sidecars]

with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sync:
    sync.settimeout(15)
    if role == "host":
        connection = sqlite3.connect(db)
        assert connection.execute("PRAGMA journal_mode=WAL").fetchone() == ("wal",)
        connection.execute("CREATE TABLE events (n INTEGER)")
        connection.execute("INSERT INTO events VALUES (1)")
        connection.commit()
        connection.close()
        assert not any(path.exists() for path in sidecars)
        sync.bind(str(seat / "sync"))
        sync.listen()
        print("ready", flush=True)
        peer, _ = sync.accept()
        with peer:
            peer.settimeout(15)
            assert peer.recv(1) == b"1"
            original = inodes()
            connection = sqlite3.connect(db)
            assert connection.execute("SELECT n FROM events").fetchall() == [(1,)]
            connection.close()
            assert inodes() == original
            connection = sqlite3.connect(db)
            connection.execute("INSERT INTO events VALUES (2)")
            connection.commit()
            assert inodes() == original
            peer.sendall(b"2")
            assert peer.recv(1) == b"3"
            assert connection.execute("SELECT n FROM events ORDER BY n").fetchall() == [(1,), (2,), (3,)]
            connection.close()
    else:
        sync.connect(str(seat / "sync"))
        original = inodes()
        sync.sendall(b"1")
        assert sync.recv(1) == b"2"
        assert inodes() == original
        connection = sqlite3.connect(seat / db.name)
        assert connection.execute("SELECT n FROM events ORDER BY n").fetchall() == [(1,), (2,)]
        connection.execute("INSERT INTO events VALUES (3)")
        connection.commit()
        connection.close()
        (seat / "sessions" / "fixture").write_text("shared")
        for link in (db.parent / "config.toml", db.parent / "rules"):
            assert link.is_symlink(), link
            try:
                link.unlink()
            except OSError as error:
                assert error.errno == errno.EROFS, error
            else:
                raise AssertionError(f"could replace {link}")
        sync.sendall(b"3")
"#;
    let mut host = Command::new("python3")
        .args(["-I", "-B", "-c", script, "host"])
        .arg(&seat)
        .arg(&db)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = host.stdout.take().unwrap();
    let outcome = std::panic::catch_unwind(|| {
        let mut ready = String::new();
        BufReader::new(stdout).read_line(&mut ready).unwrap();
        assert_eq!(ready.trim(), "ready");

        let grants = Grants {
            readable: Vec::new(),
            writable: vec![seat.clone(), sessions.clone()],
            seats: vec![seat.clone()],
            seat_mounts: Vec::new(),
            shared_sqlite: Some(SharedSqlite {
                launcher: PathBuf::from(env!("CARGO_BIN_EXE_orch-runtime")),
                databases: vec![db.clone()],
            }),
            network: network.clone(),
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
        let intent = serde_json::from_value(serde_json::json!({
            "harness": "codex", "cwd": seat, "grants": grants,
        }))
        .unwrap();
        let command = launch::build(&intent).unwrap();
        let Some(Confinement::Confined { wrapper }) = &command.confinement else {
            panic!("expected a confined launch");
        };
        command.prepare_tmux().unwrap().publish_inputs().unwrap();
        let mut args: Vec<std::ffi::OsString> = wrapper
            .words
            .iter()
            .cloned()
            .map(|word| match word {
                Word::Plain(word) => word.into(),
                Word::Display(_) | Word::Text(_) | Word::CopilotToken(_) => {
                    panic!("expected a plain wrapper word")
                }
            })
            .collect();
        // Keep the fixture visible below Bubblewrap's private /tmp.
        let pos = args.iter().position(|word| word == "--bind").unwrap();
        args.splice(
            pos..pos,
            ["--ro-bind".into(), root.clone().into(), root.clone().into()],
        );
        let mut worker = Command::new(&wrapper.program);
        if network.is_some() {
            // The prepared pane line supplies this before it enters the wrapper.
            worker.env(
                "AGENT_RUNTIME_NETWORK_HOST_PATH",
                std::env::var_os("PATH").unwrap(),
            );
        }
        let worker = worker
            .args(args)
            .args(["python3", "-I", "-B", "-c", script, "worker"])
            .arg(&seat)
            .arg(&db)
            .current_dir("/")
            .output()
            .unwrap();
        assert!(
            worker.status.success(),
            "{}",
            String::from_utf8_lossy(&worker.stderr)
        );
    });
    if outcome.is_err() {
        let _ = host.kill();
    }
    let host_status = host.wait().unwrap();
    if let Err(error) = outcome {
        std::panic::resume_unwind(error);
    }
    assert!(host_status.success());
    assert_eq!(
        fs::read_to_string(sessions.join("fixture")).unwrap(),
        "shared"
    );
}

/// The closed network's launcher on a computer that can make one. A
/// computer that cannot skips the row and prints the cause, except where
/// `ORCH_REQUIRE_CLOSED_NETWORK` is set, as in the CI job.
#[cfg(target_os = "linux")]
#[allow(
    clippy::print_stderr,
    reason = "report an unavailable closed network in the test log"
)]
fn closed_network(port: Option<u16>) -> Option<agent_runtime::confine::ClosedNetwork> {
    use agent_runtime::confine::{ClosedNetwork, Host, probe};
    let network = ClosedNetwork {
        launcher: PathBuf::from(env!("CARGO_BIN_EXE_orch-runtime")),
        port,
    };
    match probe(
        Host::Linux,
        std::env::var_os("PATH").as_deref(),
        Some(&network),
    ) {
        Ok(_) => Some(network),
        Err(error) => {
            assert!(
                std::env::var_os("ORCH_REQUIRE_CLOSED_NETWORK").is_none(),
                "{error}"
            );
            eprintln!("closed network unavailable: {error}");
            None
        }
    }
}

/// `program` as a worker whose grants name `network` and write `root`, which
/// stands outside `/tmp` and every checkout.
#[cfg(target_os = "linux")]
fn closed_lane(
    network: agent_runtime::confine::ClosedNetwork,
    root: &Path,
    readable: Vec<PathBuf>,
    program: Vec<String>,
) -> agent_runtime::launch::LaunchCommand {
    use agent_runtime::confine::{Grants, Host, confinement};
    let grants = Grants {
        readable,
        writable: vec![root.to_owned()],
        seats: Vec::new(),
        seat_mounts: Vec::new(),
        shared_sqlite: None,
        network: Some(network),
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
    let mut words = program.into_iter();
    agent_runtime::launch::LaunchCommand {
        program: words.next().unwrap(),
        args: words.collect(),
        env: Default::default(),
        env_remove: Vec::new(),
        env_files: Default::default(),
        cwd: root.to_owned(),
        brief_arg: None,
        brief_path: None,
        confinement: Some(
            confinement(Host::Linux, agent_runtime::Harness::Claude, &grants).unwrap(),
        ),
        copilot_model_list_unavailable: None,
    }
}

/// A worker that answers each line of its stdin, run by the pane's line.
/// Its shell becomes the launcher and then Bubblewrap, so `child` is the
/// process `pasta` was given.
#[cfg(target_os = "linux")]
struct Answering {
    child: std::process::Child,
    said: std::io::BufReader<std::process::ChildStdout>,
}

#[cfg(target_os = "linux")]
impl Answering {
    fn start(line: &str) -> Answering {
        use std::process::Stdio;
        let mut child = support::program("/bin/sh")
            .args(["-c", line])
            .env("PATH", support::tool_path(&[]))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let said = std::io::BufReader::new(child.stdout.take().unwrap());
        Answering { child, said }
    }

    /// The lines it prints up to `end`.
    fn ask(&mut self) -> Vec<String> {
        use std::io::{BufRead as _, Write as _};
        let asked = writeln!(self.child.stdin.as_mut().unwrap(), "go");
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            let read = self.said.read_line(&mut line).unwrap();
            assert!(read > 0, "the worker ended: {asked:?} {lines:?}");
            match line.trim() {
                "end" => return lines,
                line => lines.push(line.to_owned()),
            }
        }
    }

    /// The one `pasta` this worker's launcher was joined by.
    fn pasta(&self) -> Vec<u32> {
        let joined = self.child.id().to_string();
        fs::read_dir("/proc")
            .unwrap()
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
            .filter(|pid| {
                let words = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
                let mut words = words
                    .split(|byte| *byte == 0)
                    .filter(|word| !word.is_empty());
                words.next().is_some_and(|name| name.ends_with(b"pasta"))
                    && words.next_back() == Some(joined.as_bytes())
            })
            .collect()
    }

    /// Await the end of its `pasta`, which looks for its worker each second.
    fn pasta_ends(&self) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !self.pasta().is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "pasta outlives its worker"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for Answering {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A folder of a row's own that a worker sees where it stands: outside the
/// worker's private `/tmp`, and outside every checkout.
#[cfg(target_os = "linux")]
fn lane_root() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir_in("/var/tmp").unwrap();
    let root = dir.path().canonicalize().unwrap();
    (dir, root)
}

/// Programs that trust everybody on the computer: TCP and UDP on both
/// loopback addresses and an abstract socket, each answering `planted`.
/// The words name each for [`REACH`]. A computer without IPv6 has none on
/// `::1`, and the log says so.
#[cfg(target_os = "linux")]
#[allow(
    clippy::print_stderr,
    reason = "report an absent IPv6 loopback in the test log"
)]
fn plant_services() -> Vec<String> {
    use std::io::{Read, Write};
    use std::net::{TcpListener, UdpSocket};
    use std::os::linux::net::SocketAddrExt as _;
    use std::os::unix::net::{SocketAddr, UnixListener};

    // A peer that closes before it was asked would read as a closed port.
    fn answer(mut peer: impl Read + Write) {
        let _ = peer.read(&mut [0; 8]);
        let _ = peer.write_all(b"planted");
    }
    let mut words = Vec::new();
    for (family, address) in [("4", "127.0.0.1:0"), ("6", "[::1]:0")] {
        let (tcp, udp) = match (TcpListener::bind(address), UdpSocket::bind(address)) {
            (Ok(tcp), Ok(udp)) => (tcp, udp),
            (tcp, _) if family == "6" => {
                eprintln!("::1 is not tested: this computer has no IPv6 loopback: {tcp:?}");
                continue;
            }
            (tcp, udp) => panic!("{tcp:?} {udp:?}"),
        };
        words.push(format!("tcp{family}={}", tcp.local_addr().unwrap().port()));
        words.push(format!("udp{family}={}", udp.local_addr().unwrap().port()));
        std::thread::spawn(move || {
            for peer in tcp.incoming() {
                answer(peer.unwrap());
            }
        });
        std::thread::spawn(move || {
            loop {
                let (_, peer) = udp.recv_from(&mut [0; 8]).unwrap();
                let _ = udp.send_to(b"planted", peer);
            }
        });
    }
    let name = format!("kendex-closed-network-{}", std::process::id());
    let address = SocketAddr::from_abstract_name(&name).unwrap();
    let socket = UnixListener::bind_addr(&address).unwrap();
    std::thread::spawn(move || {
        for peer in socket.incoming() {
            answer(peer.unwrap());
        }
    });
    words.push(format!("abstract={name}"));
    words
}

/// Tries each planted service. Given a process outside, it also tries the
/// loopback ones at the gateway address and then the network of that process,
/// also from a user namespace of its own. Given 0, it is the process outside:
/// the gateway there is the real one, where nothing is planted and which can
/// stay silent.
#[cfg(target_os = "linux")]
const REACH: &str = r#"
import ctypes, os, socket, struct, sys

libc = ctypes.CDLL(None, use_errno=True)

def gateway():
    for line in open("/proc/net/route").read().splitlines()[1:]:
        fields = line.split()
        if fields[1] == "00000000":
            return socket.inet_ntoa(struct.pack("<L", int(fields[2], 16)))

def answer(family, kind, address):
    with socket.socket(family, kind) as tried:
        # Outside, each address tried holds a planted service, so the 60
        # seconds only end a hang: a slow computer must not reach them. In a
        # closed network no answer comes, and the 1 second ends each wait.
        tried.settimeout(60 if sys.argv[1] == "0" else 1)
        try:
            tried.connect(address)
            tried.send(b"ask")
            return tried.recv(16).decode()
        except OSError:
            return "closed"

def joined(kind, flag):
    try:
        target = os.open(f"/proc/{sys.argv[1]}/ns/{kind}", os.O_RDONLY)
    except PermissionError:
        return "refused"
    return "joined" if libc.setns(target, flag) == 0 else "refused"

def namespaces(where):
    print(f"{where}-user={joined('user', 0x10000000)}")
    print(f"{where}-net={joined('net', 0x40000000)}")

for line in sys.stdin:
    print("resolver=" + open("/etc/resolv.conf").read().strip())
    for word in sys.argv[2:]:
        name, value = word.split("=", 1)
        if name == "abstract":
            print("abstract=" + answer(socket.AF_UNIX, socket.SOCK_STREAM, "\0" + value))
            continue
        kind = socket.SOCK_STREAM if name[:3] == "tcp" else socket.SOCK_DGRAM
        if name[3] == "6":
            print(f"{name}=" + answer(socket.AF_INET6, kind, ("::1", int(value))))
        else:
            print(f"{name}=" + answer(socket.AF_INET, kind, ("127.0.0.1", int(value))))
            address = gateway()
            if sys.argv[1] != "0" and address:
                print(f"gateway-{name}=" + answer(socket.AF_INET, kind, (address, int(value))))
    if sys.argv[1] != "0" and os.fork() == 0:
        namespaces("setns")
        assert libc.unshare(0x10000000) == 0, ctypes.get_errno()
        namespaces("nested")
        sys.stdout.flush()
        os._exit(0)
    if sys.argv[1] != "0":
        assert os.wait()[1] == 0
    print("end", flush=True)
"#;

/// The binary where the kernel limit of `kind` namespaces reads 0: a user
/// namespace has limits of its own. The wrapper the rows need makes it.
#[cfg(target_os = "linux")]
fn without_namespaces(kind: &str) -> std::process::Command {
    let inner = support::isolated();
    let mut outer = support::program("bwrap");
    outer
        .args(
            "--unshare-user --uid 0 --gid 0 --cap-add ALL --dev-bind / / -- /bin/sh -c".split(' '),
        )
        .arg("echo 0 > /proc/sys/user/max_$0_namespaces && exec \"$@\"")
        .arg(kind)
        .arg(inner.get_program())
        .args(inner.get_args());
    for (name, value) in inner.get_envs() {
        if let Some(value) = value {
            outer.env(name, value);
        }
    }
    outer
}

/// What `task-launch`, started by `run`, answers under `path` for a task of `harness` on the
/// account `root/seat`, working in `root/work`, with its own folders in
/// `root/private`.
#[cfg(target_os = "linux")]
fn ask_task(
    mut run: std::process::Command,
    root: &Path,
    private: &str,
    path: &str,
    network: &str,
    (harness, seat): (&str, &str),
    browser: bool,
) -> serde_json::Value {
    let private = root.join(private);
    let _ = fs::remove_dir_all(&private);
    fs::create_dir_all(private.join("own")).unwrap();
    let request = private.join("request.json");
    let asked = serde_json::json!({
        "harness": harness, "account": root.join(seat), "model": null,
        "cwd": root.join("work"), "private": private, "own": private.join("own"),
        "records": root.join("records"), "skills": root.join("skills"),
        "scratch": root.join("scratch"), "session_id": "task", "writable": [root.join("work")],
        "added": [], "readable": [], "named": [], "terminal": null, "desktop": browser,
        "browser": browser,
    });
    fs::write(&request, asked.to_string()).unwrap();
    let out = run
        .arg("task-launch")
        .arg(&request)
        .current_dir(root.join("work"))
        .env("PATH", path)
        .env("HOME", root.join("home"))
        .env("AGENT_RUNTIME_ACCOUNT_DIRS", root.join(seat))
        .env("ORCH_LANE_NETWORK", network)
        .output()
        .unwrap();
    let reply: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{}", support::stderr(&out)));
    reply["result"].clone()
}

/// A task starts unprotected only where the end of a trial proves a fact of
/// this computer. Every other end refuses in one line that says to start
/// again, the trial's own time limit among them.
#[test]
#[cfg(target_os = "linux")]
fn a_task_goes_on_unprotected_only_over_a_proved_fact_of_the_computer() {
    let (_dir, root) = lane_root();
    for name in ["home", "work", "scratch", "view"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    // An interpreter that no start shows.
    std::os::unix::fs::symlink("/bin/sh", root.join("view/sh")).unwrap();
    // The computer's programs that the start and the rows run, and no others:
    // each link in a folder of PATH adds arguments to the wrapper's command.
    let (rest, wrapper_bin) = (root.join("rest"), root.join("wrapper"));
    for (bin, name) in [(&rest, "git"), (&rest, "sleep"), (&wrapper_bin, "bwrap")] {
        fs::create_dir_all(bin).unwrap();
        let program = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join(name))
            .find(|program| program.is_file())
            .unwrap_or_else(|| panic!("no {name} on PATH"));
        std::os::unix::fs::symlink(program, bin.join(name)).unwrap();
    }
    let codex = "#!/bin/sh\necho 'codex-cli 1.0.0'\n";
    let bwrap = |said: &str| format!("#!/bin/sh\necho '{said}' >&2\nexit 1\n");
    let late = |said: &str| {
        format!(
            "#!/bin/sh\nfor word; do\n  [ \"$word\" != --unshare-net ] || {{ echo '{said}' >&2; exit 1; }}\ndone\n"
        )
    };
    let full = "bwrap: Creating new namespace failed: nesting depth or /proc/sys/user/max_*_namespaces exceeded (ENOSPC)";
    let kernel = "bwrap: Creating new namespace failed, likely because the kernel does not support user namespaces.  bwrap must be installed setuid on such systems.";
    let hidden = format!(
        "#!{}\necho 'codex-cli 1.0.0'\n",
        root.join("view/sh").display()
    );
    // Each trial: the program, its text, what the refusal keeps of it, or the
    // cause an unprotected start carries.
    let wrapper = "confinement-unavailable";
    let program = "harness-binary-unavailable-in-view";
    let help = "copilot-capability-unread";
    let rows: [(&str, String, &str, Option<&str>); 33] = [
        ("bwrap", bwrap("bwrap: No permissions to creating new namespace, likely because the kernel does not allow non-privileged user namespaces."), wrapper, None),
        ("bwrap", bwrap(kernel), wrapper, None),
        ("bwrap", bwrap("bwrap: Unknown option --fixture"), wrapper, None),
        ("bwrap", bwrap("bwrap: setting up uid map: Operation not permitted"), wrapper, None),
        ("bwrap", bwrap("bwrap: setting up uid map: Permission denied"), wrapper, None),
        ("bwrap", bwrap("bwrap: Creating new namespace failed: Function not implemented"), wrapper, None),
        // A limit at 0: the wrapper's trial needs the first, the program's the second.
        ("user", codex.to_owned(), wrapper, None),
        ("net", codex.to_owned(), program, None),
        // The limits of this computer are not 0, so these pass with the load.
        ("bwrap", bwrap(full), wrapper, Some("(ENOSPC)")),
        ("bwrap", bwrap("bwrap: unshare user ns: No space left on device"), wrapper, Some("No space left on device")),
        ("bwrap", bwrap("bwrap: Creating new namespace failed: Resource temporarily unavailable"), wrapper, Some("Resource temporarily unavailable")),
        ("bwrap", bwrap("fixture: Permission denied"), wrapper, Some("fixture: Permission denied")),
        ("bwrap", "#!/bin/sh\nkill -9 $$\n".to_owned(), wrapper, Some("cause=userns-off")),
        ("bwrap", "#!/absent\n".to_owned(), wrapper, Some("confinement-trial")),
        ("bwrap", "#!/bin/sh\nexec sleep 60\n".to_owned(), wrapper, Some("no answer within")),
        ("codex", hidden, program, None),
        // The wrapper stands and fails in the program's trial alone.
        ("bwrap", late(full), program, Some("(ENOSPC)")),
        ("bwrap", late("bwrap: fixture: Permission denied"), program, Some("fixture: Permission denied")),
        ("codex", "#!/bin/sh\nexit 3\n".to_owned(), program, Some("exit status: 3")),
        // Its own last words are no answer.
        ("codex", "#!/bin/sh\necho 'fixture: No such file or directory' >&2\nexec sleep 60 >/dev/null 2>&1\n".to_owned(), program, Some("no answer within")),
        ("mise", "#!/bin/sh\necho 'fixture: No such file or directory' >&2\nexit 1\n".to_owned(), program, Some("fixture: No such file")),
        ("claude", "#!/bin/sh\necho fixture\n".to_owned(), "claude-project-version", Some("version=fixture")),
        ("copilot", "#!/bin/sh\n[ \"$1\" = --version ] || exit 4\n".to_owned(), help, Some("exit-4")),
        ("copilot", "#!/bin/sh\n[ \"$1\" = --version ] || exec sleep 60\n".to_owned(), help, Some("program=")),
        // A first program that failed, and a second one behind it on PATH.
        ("claude+", "#!/bin/sh\nexit 3\n".to_owned(), "claude-project-version", Some("version=1.0.0")),
        ("copilot+", "#!/bin/sh\nexit 3\n".to_owned(), help, Some("path=")),
        ("codex+", "#!/bin/sh\nexit 3\n".to_owned(), "", None),
        // No wrapper on PATH, and the place where the task could have had it.
        ("none", codex.to_owned(), wrapper, None),
        ("standing", codex.to_owned(), wrapper, Some("/bwrap ")),
        ("gone", codex.to_owned(), wrapper, Some("/bwrap ")),
        ("link", codex.to_owned(), wrapper, Some("/absent ")),
        // A folder of PATH in the account, which Codex writes and Claude does not.
        ("account", codex.to_owned(), wrapper, Some("/bwrap ")),
        ("claude-account", codex.to_owned(), wrapper, None),
    ];
    std::thread::scope(|scope| {
        for (n, (name, text, cause, refused)) in rows.iter().enumerate() {
            let (root, codex, rest, wrapper_bin) = (&root, &codex, &rest, &wrapper_bin);
            scope.spawn(move || {
                let bin = root.join(format!("bin-{n}"));
                fs::create_dir(&bin).unwrap();
                support::write_executable(&bin.join("codex"), codex);
                let first = name.trim_end_matches(['+']).trim_end_matches("-account");
                let harness = match first {
                    "claude" | "copilot" => first,
                    _ => "codex",
                };
                // Starts that share an account prepare it one after another.
                let seat = format!("seat-{n}");
                fs::create_dir(root.join(&seat)).unwrap();
                let sign_in = match harness {
                    "copilot" => "config.json",
                    _ => "auth.json",
                };
                write(&root.join(&seat), sign_in, "{}");
                if *name == "mise" {
                    fs::remove_file(bin.join("codex")).unwrap();
                    fs::create_dir(bin.join("manager")).unwrap();
                    support::write_executable(&bin.join("manager/mise"), text);
                    std::os::unix::fs::symlink("manager/mise", bin.join("codex")).unwrap();
                } else {
                    support::write_executable(&bin.join(first), text);
                }
                let absent = [
                    "none",
                    "standing",
                    "gone",
                    "link",
                    "account",
                    "claude-account",
                ]
                .contains(name);
                let mut behind = root.join(format!("behind-{n}"));
                match *name {
                    "standing" | "gone" => behind = root.join(format!("work/tools-{n}")),
                    "account" | "claude-account" => behind = root.join(&seat).join("guard"),
                    "link" => {
                        let target = root.join("work/absent");
                        std::os::unix::fs::symlink(target, bin.join("bwrap")).unwrap();
                    }
                    _ => {}
                }
                if *name != "gone" {
                    fs::create_dir(&behind).unwrap();
                }
                if name.ends_with('+') {
                    let second = match first {
                        "claude" => "#!/bin/sh\necho '1.0.0 (Claude Code)'\n",
                        "copilot" => "#!/bin/sh\necho 'copilot 1.0.124'\n",
                        _ => codex,
                    };
                    support::write_executable(&behind.join(first), second);
                }
                let mut folders = vec![&bin, &behind, rest];
                if !absent {
                    folders.push(wrapper_bin);
                }
                let path = std::env::join_paths(folders).unwrap();
                let path = path.to_str().unwrap();
                let run = match *name {
                    "user" | "net" => without_namespaces(name),
                    _ => support::isolated(),
                };
                let answer = ask_task(
                    run,
                    root,
                    &format!("private-{n}"),
                    path,
                    "",
                    (harness, &seat),
                    false,
                );
                if *name == "codex+" {
                    assert_eq!(answer["confinement"]["state"], "confined", "{answer}");
                    assert_eq!(answer["program"], serde_json::json!(behind.join("codex")));
                    return;
                }
                let Some(kept) = refused else {
                    assert_eq!(
                        answer["confinement"]["state"], "unconfined",
                        "{text}: {answer}"
                    );
                    assert_eq!(answer["confinement"]["cause"], *cause, "{text}: {answer}");
                    return;
                };
                assert_eq!(
                    answer["refused"]["key"], "grant-project-input",
                    "{text}: {answer}"
                );
                let detail = answer["refused"]["detail"].as_str().unwrap();
                let fix = if absent {
                    "fix=keep it outside"
                } else {
                    "fix=launch again"
                };
                for field in [&format!("grant-cause={cause} "), *kept, fix] {
                    assert!(detail.contains(field), "{field}: {answer}");
                }
                if *name != "bwrap" && *name != "claude" {
                    let place = match *name {
                        "mise" => bin.join("codex"),
                        "standing" | "gone" | "account" => behind.join("bwrap"),
                        "link" => root.join("work/absent"),
                        _ => bin.join(first),
                    };
                    let place = format!("path={} ", place.display());
                    assert!(detail.contains(&place), "{place}: {answer}");
                }
            });
        }
    });
}

/// A Jarvis task takes the closed network the user's settings ask for, and
/// one that drives a browser keeps the computer's network. Where the network
/// cannot be made, or the task could not have it, the request is refused as
/// a worker's is.
#[test]
#[cfg(target_os = "linux")]
fn a_task_takes_the_closed_network_unless_it_drives_a_browser() {
    use std::io::Write as _;
    let (_dir, root) = lane_root();
    // A made-up local service.
    let service = std::net::TcpListener::bind("127.0.0.1:9223")
        .or_else(|_| std::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let port = service.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for peer in service.incoming() {
            let _ = peer.unwrap().write_all(b"planted");
        }
    });
    for name in [
        "bin", "home", "seat", "linked", "legacy", "work", "scratch", "store",
    ] {
        fs::create_dir(root.join(name)).unwrap();
    }
    std::os::unix::fs::symlink(root.join("store"), root.join("linked/sessions")).unwrap();
    for seat in ["seat", "linked"] {
        write(&root.join(seat), "auth.json", "{}");
    }
    let reach = format!(
        "import socket\ntry: print(socket.create_connection((\"127.0.0.1\", {port}), 5).recv(9).decode())\nexcept OSError: print(\"closed\")"
    );
    support::write_executable(
        &root.join("bin/codex"),
        format!(
            "#!/bin/sh\n[ \"$1\" != --version ] || {{ echo 'codex-cli 1.0.0'; exit 0; }}\nexec python3 -I -c '{reach}'\n"
        ),
    );
    write(&root.join("legacy"), "config.json", "{}");
    support::write_executable(
        &root.join("bin/copilot"),
        "#!/bin/sh\nprintf 'copilot 1.0.124\\n'\n",
    );
    let bin = root.join("bin");
    let path = support::tool_path(&[&bin]);
    let ask_harness = |path: &str, network: &str, harness: &str, seat: &str, browser: bool| {
        ask_task(
            support::isolated(),
            &root,
            "private",
            path,
            network,
            (harness, seat),
            browser,
        )
    };
    let ask = |path, network, seat, browser| ask_harness(path, network, "codex", seat, browser);
    let missing = support::path_without(&root.join("missing"), &["pasta", "codex"]);
    let missing = format!("{}:{missing}", bin.display());
    for (path, network, key) in [
        (&missing, "closed", "confinement-unavailable"),
        (&path, "open", "grant-project-input"),
    ] {
        let refused = ask(path, network, "seat", false);
        assert_eq!(refused["refused"]["key"], key, "{refused}");
        assert!(refused.get("grants").is_none(), "{refused}");
    }
    if closed_network(None).is_none() {
        return;
    }
    let linked = ask(&path, "closed", "linked", false);
    assert_eq!(linked["refused"]["key"], "grant-project-input", "{linked}");
    let detail = linked["refused"]["detail"].as_str().unwrap();
    assert!(
        detail.contains(root.join("linked/sessions").to_str().unwrap()),
        "{linked}"
    );
    assert!(detail.contains("fix="), "{linked}");
    assert!(linked.get("grants").is_none(), "{linked}");
    let legacy = ask_harness(&path, "closed", "copilot", "legacy", false);
    assert_eq!(
        legacy["refused"]["key"], "lane-network-unconfined",
        "{legacy}"
    );
    assert!(
        legacy["refused"]["detail"]
            .as_str()
            .unwrap()
            .contains("token-on-session-bus"),
        "{legacy}"
    );
    assert!(legacy.get("grants").is_none(), "{legacy}");
    for (network, browser, reach) in [
        ("closed", false, "closed"),
        ("closed", true, "planted"),
        ("", false, "planted"),
    ] {
        let answer = ask(&path, network, "seat", browser);
        assert_eq!(answer["confinement"]["state"], "confined", "{answer}");
        let intent = serde_json::from_value(serde_json::json!({
            "harness": "codex", "cwd": root.join("work"), "program": answer["program"],
            "home": answer["home"], "env": answer["env"], "grants": answer["grants"],
        }))
        .unwrap();
        let command = agent_runtime::launch::build(&intent).unwrap();
        let start = command.prepare_tmux().unwrap();
        start.publish_inputs().unwrap();
        let ran = support::program("/bin/sh")
            .args(["-c", &start.line])
            .env("PATH", &path)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&ran.stdout).trim(),
            reach,
            "{network} {browser}: {}",
            support::stderr(&ran)
        );
    }
}

/// The computer's own addresses and abstract sockets are closed to a worker
/// in a closed network, over the tmux line's options file, and open to a
/// process outside. No network of an outside process takes the worker in.
/// The network stays closed where `pasta` ends first.
#[test]
#[cfg(target_os = "linux")]
fn a_closed_network_refuses_every_address_of_the_computer_s_own() {
    let Some(network) = closed_network(None) else {
        return;
    };
    let (_dir, root) = lane_root();
    let services = plant_services();
    let reach = |outside: u32| {
        let words = ["python3", "-I", "-B", "-u", "-c", REACH];
        let mut words = words.map(str::to_owned).to_vec();
        words.push(outside.to_string());
        words.extend(services.iter().cloned());
        words
    };
    let quoted = |words: Vec<String>| {
        let words = words
            .iter()
            .map(|word| agent_runtime::launch::shell_quote(word));
        words.collect::<Vec<_>>().join(" ")
    };
    let planted: Vec<String> = services
        .iter()
        .map(|word| word.split_once('=').unwrap().0.to_owned())
        .collect();
    let mut outside = Answering::start(&format!("exec {}", quoted(reach(0))));
    let answered = outside.ask();
    for name in &planted {
        assert!(
            answered.contains(&format!("{name}=planted")),
            "{answered:?}"
        );
    }

    let command = closed_lane(network, &root, Vec::new(), reach(outside.child.id()));
    let start = command.prepare_tmux().unwrap();
    start.publish_inputs().unwrap();
    let mut lane = Answering::start(&start.line);
    let closed = lane.ask();
    let pasta = lane.pasta();
    assert_eq!(pasta.len(), 1, "{pasta:?}");
    let killed = support::program("kill")
        .args(["-KILL", &pasta[0].to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    lane.pasta_ends();
    for (when, lines) in [("joined", closed), ("without pasta", lane.ask())] {
        for name in &planted {
            assert!(
                lines.contains(&format!("{name}=closed")),
                "{when}: {lines:?}"
            );
        }
        for name in ["setns-user", "setns-net", "nested-user", "nested-net"] {
            assert!(
                lines.contains(&format!("{name}=refused")),
                "{when}: {lines:?}"
            );
        }
        assert!(
            lines.contains(&"resolver=nameserver 169.254.1.1".to_owned()),
            "{when}: {lines:?}"
        );
        let gateway = lines.iter().filter(|line| line.starts_with("gateway-"));
        let gateway: Vec<_> = gateway.collect();
        // The route goes with pasta's interface.
        assert!(when != "joined" || gateway.len() == 2, "{when}: {lines:?}");
        assert!(
            gateway.iter().all(|line| line.ends_with("=closed")),
            "{when}: {lines:?}"
        );
    }
}

/// A worker's resolver file keeps the search lines of the computer's, which
/// a short name needs, and none of its other lines.
#[test]
#[cfg(target_os = "linux")]
fn a_closed_lane_looks_names_up_in_the_computer_s_search_domains() {
    let Some(network) = closed_network(None) else {
        return;
    };
    let (_dir, root) = lane_root();
    let resolver = fs::canonicalize("/etc/resolv.conf").unwrap();
    let planted = root.join("resolv.conf");
    let read = vec!["cat".to_owned(), "/etc/resolv.conf".to_owned()];
    let command = closed_lane(network, &root, Vec::new(), read);
    let start = command.prepare_tmux().unwrap();
    start.publish_inputs().unwrap();
    // A new Linux pipe normally holds 16 pages. This search list exceeds
    // that capacity even on Linux with 64 KiB pages.
    let long_search = format!(
        "search {}\n",
        (0..65_536)
            .map(|index| format!("domain{index}.example.test"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    for (case, computer, search) in [
        (
            "search",
            "# search comment.test\nnameserver 192.0.2.1\nsearch a.test b.test\noptions edns0\n",
            "search a.test b.test\n",
        ),
        (
            "domain",
            "domain\tc.test\nnameserver 192.0.2.1",
            "domain\tc.test\n",
        ),
        ("empty", "", ""),
        ("large", long_search.as_str(), long_search.as_str()),
    ] {
        fs::write(&planted, computer).unwrap();
        let out = support::program("timeout")
            .args(["--kill-after=1s", "30s", "bwrap", "--die-with-parent"])
            .args(["--dev-bind", "/", "/", "--bind"])
            .args([&planted, &resolver])
            .args(["--", "/bin/sh", "-c", &start.line])
            .env("PATH", support::tool_path(&[]))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{case}: {} {}",
            out.status,
            support::stderr(&out)
        );
        let contents = String::from_utf8(out.stdout).unwrap();
        let actual = contents.strip_prefix("nameserver 169.254.1.1\n").unwrap();
        assert_eq!(actual.len(), search.len(), "{case}");
        assert!(
            actual == search,
            "{case}: resolver search directives differ"
        );
    }
}

/// The named port leads from the computer's `127.0.0.1` into the worker and
/// no other port does. A taken port starts no worker, and the setup that
/// runs just before the start leaves it free.
#[test]
#[cfg(target_os = "linux")]
fn a_closed_network_opens_its_named_port_alone_and_refuses_a_taken_one() {
    use std::io::{Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};
    // Below the range the kernel hands out, so no other row's service takes
    // one between the listener's end and the worker's start.
    let first = 20000 + (std::process::id() % 10000) as u16;
    let mut free = (first..).filter_map(|port| TcpListener::bind(("127.0.0.1", port)).ok());
    let taken = [free.next().unwrap(), free.next().unwrap()];
    let [port, other] = [0, 1].map(|at: usize| taken[at].local_addr().unwrap().port());
    let Some(mut network) = closed_network(None) else {
        return;
    };
    network.port = Some(port);
    let (_dir, root) = lane_root();
    let script = r#"
import os, socket, sys, threading
assert os.path.basename(os.environ["PATH"].split(":")[0]) == "worker-bin"
assert "AGENT_RUNTIME_NETWORK_HOST_PATH" not in os.environ
def serve(port):
    service = socket.create_server(("127.0.0.1", int(port)))
    while True:
        peer, _ = service.accept()
        peer.recv(8)
        peer.sendall(b"inside")
        peer.close()
for port in sys.argv[1:]:
    threading.Thread(target=serve, args=(port,), daemon=True).start()
for line in sys.stdin:
    print("end", flush=True)
"#;
    let words = ["python3", "-I", "-B", "-u", "-c", script];
    let mut words = words.map(str::to_owned).to_vec();
    words.extend([port, other].map(|port| port.to_string()));
    let mut command = closed_lane(network, &root, Vec::new(), words);
    let worker_bin = root.join("worker-bin");
    fs::create_dir(&worker_bin).unwrap();
    for tool in ["bwrap", "pasta"] {
        support::write_executable(&worker_bin.join(tool), "#!/bin/sh\nexit 86\n");
    }
    command
        .env
        .insert("PATH".to_owned(), support::tool_path(&[&worker_bin]));
    let run = |line: &str| {
        support::program("/bin/sh")
            .args(["-c", line])
            .env("PATH", support::tool_path(&[]))
            .output()
            .unwrap()
    };
    let start = command.prepare_tmux().unwrap();
    start.publish_inputs().unwrap();
    let refused = run(&start.line);
    assert_eq!(refused.status.code(), Some(1));
    let said = support::stderr(&refused);
    assert!(
        said.starts_with(
            "orch-runtime: closed-network-unavailable cause=network-port-unavailable "
        ),
        "{said}"
    );
    drop(taken);

    let setup = command
        .prepare_setup("true".to_owned(), Vec::new())
        .unwrap();
    setup.publish_inputs().unwrap();
    let setup_result = run(&setup.line);
    assert!(
        setup_result.status.success(),
        "{}",
        support::stderr(&setup_result)
    );
    start.publish_inputs().unwrap();
    let mut lane = Answering::start(&start.line);
    lane.ask();
    let answer = |port: u16| {
        let mut peer = TcpStream::connect(("127.0.0.1", port)).ok()?;
        peer.set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut said = String::new();
        let _ = peer.write_all(b"ask");
        peer.read_to_string(&mut said).ok()?;
        Some(said)
    };
    // The worker's own server can come up after its first answer.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while answer(port).as_deref() != Some("inside") {
        assert!(
            std::time::Instant::now() < deadline,
            "the port stays closed"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(answer(other), None);
}

/// A worker's process number is the computer's own, so the worktree
/// reservation it writes reads `live` while it runs, and ended after a
/// normal end and after a kill, when the next worker takes it. The records
/// orch follows a validation run by hold the same number and start.
#[test]
#[cfg(target_os = "linux")]
fn a_closed_lane_s_reservation_is_held_while_it_runs_and_released_after_any_end() {
    use agent_runtime::process::{self, Identity};
    use agent_runtime::reading::Reading;
    let Some(network) = closed_network(None) else {
        return;
    };
    let (_dir, root) = lane_root();
    let (main, worktree) = (root.join("main"), root.join("tree"));
    fs::create_dir(&main).unwrap();
    for args in [
        &["init", "-q"][..],
        &["config", "gc.auto", "0"],
        &["config", "maintenance.auto", "false"],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "base",
        ],
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "lane",
            worktree.to_str().unwrap(),
        ],
    ] {
        let made = support::program("git")
            .arg("-C")
            .arg(&main)
            .args(args)
            .output()
            .unwrap();
        assert!(made.status.success(), "{}", support::stderr(&made));
    }
    let package = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../worktree")
        .canonicalize()
        .unwrap();
    let guard = package.join("scripts/worktree-session-guard");
    // The guard records the nearest ancestor that is no shell.
    let script = r#"
import os, subprocess, sys
for line in sys.stdin:
    claimed = subprocess.run([sys.argv[1], "claim", sys.argv[2], "--adopt", "--owner", sys.argv[3]], stdout=subprocess.DEVNULL)
    print(claimed.returncode)
    print(os.getpid())
    print("end", flush=True)
"#;
    let release = || {
        let out = support::program(&guard)
            .args(["release", worktree.to_str().unwrap(), "--ended"])
            .output()
            .unwrap();
        out.status.code()
    };
    for (owner, kill) in [("first", false), ("second", true), ("third", false)] {
        let words = ["python3", "-I", "-B", "-u", "-c", script];
        let mut words = words.map(str::to_owned).to_vec();
        words.extend([&guard, &worktree].map(|path| path.display().to_string()));
        words.push(owner.to_owned());
        let command = closed_lane(network.clone(), &root, vec![package.clone()], words);
        let start = command.prepare_tmux().unwrap();
        start.publish_inputs().unwrap();
        let mut lane = Answering::start(&start.line);
        let said = lane.ask();
        assert_eq!(said[0], "0", "{owner} takes the reservation");
        let pid: u32 = said[1].parse().unwrap();
        let Reading::Live(worker) = process::identity(pid) else {
            panic!("the worker's number names no process outside");
        };
        let inside = Identity { ..worker.clone() };
        assert!(matches!(process::still_runs(&inside), Reading::Live(_)));
        assert_eq!(release(), Some(7), "{owner} runs");
        if kill {
            lane.child.kill().unwrap();
        } else {
            drop(lane.child.stdin.take());
        }
        lane.child.wait().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !matches!(process::still_runs(&worker), Reading::Gone) {
            assert!(std::time::Instant::now() < deadline, "{owner} still runs");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(release(), Some(0), "{owner} ended");
        lane.pasta_ends();
    }
}

/// Where the setting closes the network, `ready` and the launcher itself
/// each refuse with one cause, and `ready` names the repair. A Copilot lane
/// that would run outside the wrapper is named as refused, with the way to
/// turn the setting off.
#[test]
#[cfg(target_os = "linux")]
fn ready_and_the_start_name_what_a_closed_network_lacks_and_its_fix() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let bin = root.join("bin");
    let missing = support::path_without(&bin.join("missing"), &["pasta"]);
    let stubbed = |name: &str, text: &str| {
        let at = bin.join(name);
        fs::create_dir_all(&at).unwrap();
        support::write_executable(&at.join("pasta"), text);
        support::tool_path(&[&at])
    };
    let failing = stubbed(
        "failing",
        "#!/bin/sh\n[ \"$1\" = --version ] && exit 0\necho 'no route' >&2\nexit 1\n",
    );
    let mute = stubbed(
        "mute",
        "#!/bin/sh\n[ \"$1\" = --version ] || exit 0\necho 'no answer' >&2\nexit 1\n",
    );
    let standing = stubbed("standing", "#!/bin/sh\nexit 0\n");
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    enrolled_checkout(&root);
    // The one kernel limit a test can set without privilege.
    let limited = "echo 0 >/proc/sys/user/max_user_namespaces && exec \"$@\"";
    let limit = ["unshare", "-Ur", "sh", "-c", limited, "sh"];
    for (path, port, before, program, cause, fix) in [
        (
            &missing,
            None,
            &[][..],
            "pasta",
            "pasta-missing",
            "install-passt",
        ),
        (
            &failing,
            None,
            &[],
            "pasta",
            "pasta-failed",
            "repair-pasta detail=no route",
        ),
        (
            &mute,
            None,
            &[],
            "pasta",
            "pasta-failed",
            "repair-pasta detail=no answer",
        ),
        (
            &standing,
            Some(&port),
            &[],
            "pasta",
            "network-port-unavailable",
            "free-the-port-or-name-another",
        ),
        (
            &standing,
            None,
            &limit,
            "orch-runtime",
            "launcher-userns-off",
            "allow-the-launcher-unprivileged-user-namespaces",
        ),
    ] {
        let run = |program: &str, args: &[&str]| {
            let mut words = before.to_vec();
            words.push(program);
            words.extend(args);
            let mut command = support::program(words[0]);
            command
                .args(&words[1..])
                .current_dir(&root)
                .env("PATH", path)
                .env("XDG_RUNTIME_DIR", support::isolated_runtime())
                .env("ORCH_LANE_NETWORK", "closed")
                .env(
                    "AGENT_RUNTIME_HARNESS_BINARIES",
                    format!("copilot={}", copilot_cli(&root, false).display()),
                );
            if let Some(port) = port {
                command.env("ORCH_LANE_NETWORK_PORT", port);
            }
            command.output().unwrap()
        };
        let ready = run(
            env!("CARGO_BIN_EXE_orch-runtime"),
            &["--no-private-env", "ready", "--duty", "launch"],
        );
        let said = String::from_utf8_lossy(&ready.stdout).into_owned();
        assert_eq!(ready.status.code(), Some(1), "{cause}: {said}");
        let lines: Vec<&str> = said.lines().collect();
        let expected = format!("unready duty=launch program={program} cause={cause} fix={fix}");
        assert!(
            lines[0].starts_with(&expected),
            "{cause}: {lines:?} {}",
            support::stderr(&ready)
        );
        assert_eq!(
            lines[1..],
            [
                "confinement=refused harness=copilot cause=token-on-session-bus setting=ORCH_LANE_NETWORK fix=unset-ORCH_LANE_NETWORK"
            ],
            "{cause}"
        );
        let network = agent_runtime::confine::ClosedNetwork {
            launcher: PathBuf::from(env!("CARGO_BIN_EXE_orch-runtime")),
            port: port.map(|value| value.parse().unwrap()),
        };
        let command = closed_lane(network, &root, Vec::new(), vec!["true".to_owned()]);
        let start = command.prepare_tmux().unwrap();
        start.publish_inputs().unwrap();
        let started = run("/bin/sh", &["-c", &start.line]);
        assert_eq!(started.status.code(), Some(1), "{cause}");
        let said = support::stderr(&started);
        assert!(
            said.starts_with(&format!(
                "orch-runtime: closed-network-unavailable cause={cause} "
            )),
            "{said}"
        );
    }
}

/// `orch-runtime ready` judges every duty's programs on this computer:
/// agent-runtime's real wrapper finding its key unbuilt on a computer
/// without cargo, where it builds nothing, names orch's setup,
/// a mailbox program and a worktree program that are gone name the
/// packages' install, a missing `tmux` names its install for every duty
/// that opens or reads a pane, and a duty that lacks nothing reads `ready`;
/// it exits 1 while any is unready, 0 once every one stands, and a duty
/// asked by name is answered alone.
#[test]
fn ready_names_what_each_duty_lacks_and_its_fix() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let wrapper = packages.join("agent-runtime/scripts/agent-runtime");
    let no_tmux =
        std::ffi::OsString::from(support::path_without(&root.join("bin"), &["tmux", "cargo"]));
    let cache = root.join("cache");
    let gone = root.join("gone");
    let (lines, code) = ready_in(
        &root,
        &[],
        &[
            ("PATH", &no_tmux),
            ("ORCH_AGENT_RUNTIME", wrapper.as_os_str()),
            ("AGENT_RUNTIME_CACHE", cache.as_os_str()),
            ("LANE_MAIL_CLI", gone.as_os_str()),
            ("WORKTREE_CLI", gone.as_os_str()),
        ],
    );
    assert_eq!(code, 1, "{lines:?}");
    let setup = lines
        .first()
        .and_then(|l| l.strip_prefix("unready duty=watch program=agent-runtime cause=unbuilt fix="))
        .unwrap_or_else(|| panic!("{lines:?}"));
    assert!(
        setup.ends_with("/.agents/skills/orch/scripts/setup"),
        "the fix is orch's one setup: {setup}"
    );
    let mut expected = vec![
        "unready duty=watch program=lane-mail cause=absent fix=kendex-apply",
        "unready duty=watch program=tmux cause=absent fix=install-tmux",
        "unready duty=launch program=tmux cause=absent fix=install-tmux",
    ];
    expected.extend(unconfined());
    expected.extend([
        "unready duty=controller program=tmux cause=absent fix=install-tmux",
        "unready duty=job program=tmux cause=absent fix=install-tmux",
        "unready duty=register program=tmux cause=absent fix=install-tmux",
        "ready duty=ci-proof",
        "ready duty=reconcile-items",
        "unready duty=prune program=worktree cause=absent fix=kendex-apply",
        "ready duty=overseer",
    ]);
    assert_eq!(lines[1..], expected);
    let path = std::ffi::OsString::from(support::tool_path(&[]));
    let lane_mail = packages.join("mailbox/scripts/lane-mail");
    let worktree = packages.join("worktree/scripts/worktree");
    let ready_env = [
        ("PATH", path.as_os_str()),
        ("ORCH_AGENT_RUNTIME", support::agent_runtime().as_os_str()),
        ("LANE_MAIL_CLI", lane_mail.as_os_str()),
        ("WORKTREE_CLI", worktree.as_os_str()),
    ];
    let (lines, code) = ready_in(&root, &[], &ready_env);
    assert_eq!(code, 0, "{lines:?}");
    let mut expected = vec!["ready duty=watch", "ready duty=launch"];
    expected.extend(unconfined());
    expected.extend([
        "ready duty=controller",
        "ready duty=job",
        "ready duty=register",
        "ready duty=ci-proof",
        "ready duty=reconcile-items",
        "ready duty=prune",
        "ready duty=overseer",
    ]);
    assert_eq!(lines, expected);
    let (lines, code) = ready_in(&root, &["--duty", "prune"], &ready_env);
    assert_eq!((lines, code), (vec!["ready duty=prune".to_owned()], 0));
}

/// Mailbox-only installs read ready. Selecting a Linear destination without
/// all of its settings names each missing key.
#[test]
fn ready_names_only_missing_keys_for_a_selected_owner_ask_projection() {
    let team = "unready duty=overseer setting=LINEAR_OWNER_ASK_TEAM cause=unset fix=set-LINEAR_OWNER_ASK_TEAM";
    let project = "unready duty=overseer setting=LINEAR_OWNER_ASK_PROJECT cause=unset fix=set-LINEAR_OWNER_ASK_PROJECT";
    let email =
        "unready duty=overseer setting=ORCH_OWNER_EMAIL cause=unset fix=set-ORCH_OWNER_EMAIL";
    /// The caller's environment, the lines and the exit.
    type Row<'a> = (&'a [(&'a str, &'a str)], &'a [&'a str], i32);
    let rows: [Row; 5] = [
        (&[], &["ready duty=overseer"], 0),
        (
            &[("ORCH_OWNER_EMAIL", "owner@example.com")],
            &["ready duty=overseer"],
            0,
        ),
        (&[("LINEAR_OWNER_ASK_TEAM", "OWNER")], &[project, email], 1),
        (
            &[("LINEAR_OWNER_ASK_PROJECT", "Owner asks")],
            &[team, email],
            1,
        ),
        (
            &[
                ("LINEAR_OWNER_ASK_TEAM", "OWNER"),
                ("LINEAR_OWNER_ASK_PROJECT", "Owner asks"),
                ("KENDEX_USER_EMAIL", "user@example.com"),
            ],
            &["ready duty=overseer"],
            0,
        ),
    ];
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    for (env, expected, code) in rows {
        let env: Vec<(&str, &std::ffi::OsStr)> = env
            .iter()
            .map(|(key, value)| (*key, std::ffi::OsStr::new(value)))
            .collect();
        let answer = ready_in(&root, &["--duty", "overseer"], &env);
        let expected = expected.iter().map(|l| (*l).to_owned()).collect();
        assert_eq!(answer, (expected, code), "{env:?}");
    }
}

/// On a computer with cargo agent-runtime's real wrapper builds its
/// unbuilt key first, under agent-runtime's planted cargo: a build the
/// verify bound ends reads `building`, never `unanswered`, and a build that
/// fails reads `unbuilt` with the setup's own refusal as `build=`, to the
/// line's end.
#[test]
fn ready_reads_a_wrapper_building_its_key_and_the_build_s_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let wrapper = packages.join("agent-runtime/scripts/agent-runtime");
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(
        packages
            .join("agent-runtime/tests/setup/cargo")
            .canonicalize()
            .unwrap(),
        bin.join("cargo"),
    )
    .unwrap();
    let path = std::ffi::OsString::from(support::path_without(&bin, &[]));
    let setup = root.join(".agents/skills/orch/scripts/setup");
    let log = root.join("cargo.log");
    let hold = root.join("hold");
    let judge = |cache: &Path, extra: &[(&str, &std::ffi::OsStr)]| {
        let mut env = vec![
            ("PATH", path.as_os_str()),
            ("ORCH_AGENT_RUNTIME", wrapper.as_os_str()),
            ("AGENT_RUNTIME_CACHE", cache.as_os_str()),
            ("AGENT_RUNTIME_TMUX_VERIFY_SECS", std::ffi::OsStr::new("1")),
            ("FAKE_CARGO_LOG", log.as_os_str()),
        ];
        env.extend_from_slice(extra);
        let (lines, _) = ready_in(&root, &["--duty", "watch"], &env);
        lines.into_iter().next().unwrap_or_default()
    };
    fs::write(&hold, "").unwrap();
    let building = root.join("cache-building");
    let first = judge(&building, &[("FAKE_CARGO_HOLD", hold.as_os_str())]);
    fs::remove_file(&hold).unwrap();
    assert_eq!(
        first,
        format!(
            "unready duty=watch program=agent-runtime cause=building fix={}",
            setup.display()
        )
    );
    // The build the bound left goes on once its hold is gone.
    let placed = || {
        fs::read_dir(building.join("bin"))
            .map(|entries| entries.count() > 0)
            .unwrap_or(false)
    };
    for _ in 0..200 {
        if placed() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let failed = judge(
        &root.join("cache-failed"),
        &[("FAKE_CARGO_EXIT", std::ffi::OsStr::new("1"))],
    );
    let prefix = format!(
        "unready duty=watch program=agent-runtime cause=unbuilt fix={} build=agent-runtime-setup: build-failed status=1 key=",
        setup.display()
    );
    assert!(failed.starts_with(&prefix), "{failed}");
}

/// The judge's other answers, each a duty asked alone: a runtime whose
/// wrapper is gone names the packages' install; a wrapper that answers
/// neither built nor unbuilt reads `unanswered` and names orch's setup; a
/// mailbox program that is not executable names the packages' install; and
/// a lane launch, a controller start and a job on a computer without
/// `setsid` each name it, a `systemd-run` there or not: a detached job's
/// launcher falls to `setsid` wherever the service manager runs no unit.
#[test]
fn ready_names_a_gone_or_silent_runtime_a_closed_program_and_no_job_runner() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let lane_mail = packages.join("mailbox/scripts/lane-mail");
    let built = support::agent_runtime();
    let path = std::ffi::OsString::from(support::tool_path(&[]));
    let watch = |runtime: &Path, mail: &Path| {
        ready_in(
            &root,
            &["--duty", "watch"],
            &[
                ("PATH", path.as_os_str()),
                ("ORCH_AGENT_RUNTIME", runtime.as_os_str()),
                ("LANE_MAIL_CLI", mail.as_os_str()),
            ],
        )
    };
    let (lines, code) = watch(&root.join("gone"), &lane_mail);
    assert_eq!(
        (lines, code),
        (
            vec![
                "unready duty=watch program=agent-runtime cause=absent fix=kendex-apply".to_owned()
            ],
            1
        )
    );
    let silent = root.join("silent");
    support::write_executable(&silent, "#!/bin/sh\nexit 2\n");
    let (lines, code) = watch(&silent, &lane_mail);
    assert_eq!(code, 1, "{lines:?}");
    let [line] = lines.as_slice() else {
        panic!("one line: {lines:?}")
    };
    assert!(
        line.strip_prefix("unready duty=watch program=agent-runtime cause=unanswered fix=")
            .is_some_and(|fix| fix.ends_with("/.agents/skills/orch/scripts/setup")),
        "{line}"
    );
    let closed = root.join("closed-lane-mail");
    fs::write(&closed, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o644)).unwrap();
    let (lines, code) = watch(built, &closed);
    assert_eq!(
        (lines, code),
        (
            vec![
                "unready duty=watch program=lane-mail cause=not-executable fix=kendex-apply"
                    .to_owned()
            ],
            1
        )
    );
    let bin = root.join("no-runner");
    let no_runner = std::ffi::OsString::from(support::path_without(&bin, &["setsid"]));
    let _ = fs::remove_file(bin.join("systemd-run"));
    let no_setsid = |duty: &str| {
        let mut lines = vec![format!(
            "unready duty={duty} program=setsid cause=absent fix=install-setsid"
        )];
        if duty == "launch" {
            lines.extend(unconfined().into_iter().map(str::to_owned));
        }
        (lines, 1)
    };
    for duty in ["launch", "controller", "job"] {
        let answer = ready_in(&root, &["--duty", duty], &[("PATH", &no_runner)]);
        assert_eq!(answer, no_setsid(duty), "{duty}");
    }
    support::write_executable(&bin.join("systemd-run"), "#!/bin/sh\nexit 4\n");
    let answer = ready_in(&root, &["--duty", "job"], &[("PATH", &no_runner)]);
    assert_eq!(answer, no_setsid("job"), "a systemd-run beside no setsid");
}

/// `args` run in a fresh `root` on a search path without `absent`.
fn without(absent: &str, args: &[&str]) -> (PathBuf, tempfile::TempDir, Output) {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let path = support::path_without(&root.join("bin"), &[absent]);
    let mut command = support::isolated();
    command
        .args(["--state-dir", &root.display().to_string()])
        .args(args)
        .current_dir(&root)
        .env("PATH", path);
    let out = command.output().unwrap();
    (root, dir, out)
}

/// Each duty that reads before it acts asks first: `register` with no
/// `tmux` refuses before it makes the fleet's file, and `ci-proof` and
/// `reconcile-items` with no `gh` refuse before any read, each naming the
/// program and its install.
#[test]
fn a_duty_whose_program_is_missing_refuses_before_it_reads_or_writes() {
    let (root, _dir, out) = without("tmux", &["register", "--fleet"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        first_stderr_line(&out),
        "orch-runtime: unready duty=register program=tmux cause=absent fix=install-tmux"
    );
    assert!(
        fs::symlink_metadata(root.join(agent_runtime::record::FLEET_FILE_NAME)).is_err(),
        "register made the fleet's file before it asked"
    );
    let (_root, _dir, out) = without(
        "gh",
        &["ci-proof", "7", &"a".repeat(40), "--repo", "owner/repo"],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        first_stderr_line(&out),
        "orch-runtime: unready duty=ci-proof program=gh cause=absent fix=install-gh"
    );
    let (_root, _dir, out) = without("gh", &["reconcile-items"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        first_stderr_line(&out),
        "orch-runtime: unready duty=reconcile-items program=gh cause=absent fix=install-gh"
    );
}

#[test]
fn inspect_reads_an_unstamped_file_as_an_item_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "workflow-state-KEN-4687.json", ITEM);
    let out = run(&["state", "inspect", "--file"], &[&path]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let answer = reply(&out);
    assert_eq!(answer["ok"], true);
    let result = &answer["result"];
    assert_eq!(result["kind"], "item");
    assert_eq!(result["state"]["issue_id"], "KEN-4687");
    assert_eq!(result["state"]["dev_round_id"], "1769600000123456789-1837");
    assert_eq!(fs::read_to_string(&path).unwrap(), ITEM);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

/// Unparsable bytes are `json-invalid`; a shape this build cannot read is
/// `record-shape` with the field named, never `json-invalid`, so a caller
/// routing on the key tells a corrupt file from an older shape; a file
/// stamped with record meta keys is `record-stamped` naming the key.
#[test]
fn inspect_refuses_a_stamped_file_and_malformed_input_without_touching_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let rows: [(&str, String, &str, Option<&str>); 6] = [
        (
            "workflow-state-KEN-9999.json",
            NEWER.to_owned(),
            "record-stamped",
            Some("key=record_version"),
        ),
        (
            "workflow-state-KEN-7.json",
            "{\"issue_id\": \"KEN-7\",".to_owned(),
            "json-invalid",
            None,
        ),
        (
            "workflow-state-KEN-8.json",
            "\"a string\"".to_owned(),
            "record-shape",
            Some("field= reason=not-object"),
        ),
        (
            "workflow-state-KEN-6.json",
            ITEM.replacen("\"start\": 1769600000", "\"start\": \"soon\"", 1),
            "record-shape",
            Some("field=stages reason=type-mismatch"),
        ),
        (
            "workflow-state-oversee.json",
            FLEET.replacen("\"done\"", "\"closing\"", 1),
            "record-shape",
            Some("field=lanes reason=type-mismatch"),
        ),
        (
            "workflow-state-oversee.json",
            FLEET.replacen("\"KEN-4470\"", "4470", 1),
            "record-shape",
            Some("field=launch_queue reason=type-mismatch"),
        ),
    ];
    for (name, text, key, fields) in rows {
        let path = write(dir.path(), name, &text);
        let out = run(&["state", "inspect", "--file"], &[&path]);
        assert_eq!(out.status.code(), Some(1), "{name}");
        let line = first_stderr_line(&out);
        assert!(
            line.starts_with(&format!("orch-runtime: {key} path=")),
            "{name}: {line}"
        );
        if let Some(fields) = fields {
            assert!(line.ends_with(fields), "{name}: {line}");
        }
        let answer = reply(&out);
        assert_eq!(answer["protocol"], "orch-runtime-v1");
        assert_eq!(answer["ok"], false);
        assert_eq!(answer["refusal"]["key"], key, "{name}");
        assert_eq!(fs::read_to_string(&path).unwrap(), text, "{name}");
    }
}

/// A usage error is clap's, not a refusal: the keyed usage line, clap's
/// message, exit 2 and no JSON reply, as agent-runtime answers one.
#[test]
fn a_usage_error_prints_the_usage_key_exits_2_and_gives_no_reply() {
    let rows: [&[&str]; 3] = [
        &["state", "inspect"],
        &["op", "--file", "x.json"],
        &["frobnicate"],
    ];
    for args in rows {
        let out = run(args, &[]);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_eq!(first_stderr_line(&out), "orch-runtime: usage", "{args:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.lines().count() >= 2, "{args:?}: {stderr}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let out = run(&["--help"], &[]);
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
}

#[test]
fn a_missing_file_refuses_as_record_missing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workflow-state-KEN-1.json");
    let out = run(&["state", "inspect", "--file"], &[&path]);
    assert_eq!(out.status.code(), Some(1));
    assert!(first_stderr_line(&out).starts_with("orch-runtime: record-missing path="));
    assert_eq!(reply(&out)["refusal"]["key"], "record-missing");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// An operation patches only the keys it writes and adds no meta keys.
#[test]
fn op_applies_a_request_and_prints_the_committed_transition() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "workflow-state-KEN-4687.json", ITEM);
    let request = write(
        dir.path(),
        "begin.json",
        r#"{"op": "begin-round", "kind": "dev"}"#,
    );
    let out = run(
        &["op", "--file"],
        &[&path, Path::new("--request"), &request],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let answer = reply(&out);
    let result = &answer["result"];
    assert_eq!(result["kind"], "item");
    assert_eq!(result["report"]["op"], "begin-round");
    assert_eq!(
        result["report"]["superseded"],
        serde_json::json!(["1769600000123456789-1837"])
    );
    let round_id = result["report"]["round_id"].as_str().unwrap().to_owned();
    let state: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let mut before: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(ITEM).unwrap();
    assert!(before.shift_remove("dev_delegated_at").is_some());
    assert!(state.get("record_version").is_none());
    assert!(state.get("revision").is_none());
    assert_eq!(state["dev_round_id"], round_id);
    assert_eq!(state["stages"][1]["round_id"], round_id);
    assert_eq!(state["stages"][0]["superseded"], true);
    let keys: Vec<&String> = state.as_object().unwrap().keys().collect();
    let before_keys: Vec<&String> = before.keys().collect();
    assert_eq!(
        keys, before_keys,
        "key order after clearing dev_delegated_at"
    );
    for (key, value) in &before {
        if !matches!(key.as_str(), "dev_round_id" | "stages") {
            assert_eq!(&state[key], value, "{key}");
        }
    }
    // The released fields the type does not name are still there.
    assert_eq!(
        state["round_prunes"]["1769600000123456789-1837"]["action"],
        "below-mark"
    );

    let bad = write(
        dir.path(),
        "bad.json",
        r#"{"op": "launch-lane", "item": "KEN-1"}"#,
    );
    let out = run(&["op", "--file"], &[&path, Path::new("--request"), &bad]);
    assert_eq!(out.status.code(), Some(1));
    let line = first_stderr_line(&out);
    assert_eq!(
        line,
        format!("orch-runtime: request-invalid path={}", bad.display()),
        "the parser's message is not a field"
    );

    let fleet_only = write(
        dir.path(),
        "close.json",
        r#"{"op": "close-owned-resources", "item": "KEN-1"}"#,
    );
    let out = run(
        &["op", "--file"],
        &[&path, Path::new("--request"), &fleet_only],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(reply(&out)["refusal"]["key"], "op-kind");
}

/// `record-verification` through the binary writes
/// `.verification` and reports it; a word that is no verdict refuses on the
/// keyed line with the word, and the file keeps its bytes.
#[test]
fn op_records_a_verification_verdict_and_refuses_a_word_that_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "workflow-state-KEN-4687.json", ITEM);
    let head = "f".repeat(40);
    let request = write(
        dir.path(),
        "verify.json",
        &format!(
            r#"{{"op": "record-verification", "head": "{head}", "verdict": "none", "reason": "no CI configured: no active workflows and no required checks on main", "source": "verify-pr"}}"#
        ),
    );
    let out = run(
        &["op", "--file"],
        &[&path, Path::new("--request"), &request],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = &reply(&out)["result"]["report"];
    assert_eq!(report["op"], "record-verification");
    assert_eq!(report["verdict"], "none");
    assert_eq!(report["replaced"], false);
    let state: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(state["verification"]["head"], head);
    assert_eq!(state["verification"]["verdict"], "none");
    assert_eq!(state["verification"]["source"], "verify-pr");
    assert!(state["verification"]["at"].as_str().is_some());

    let text = fs::read_to_string(&path).unwrap();
    let pending = write(
        dir.path(),
        "pending.json",
        &format!(
            r#"{{"op": "record-verification", "head": "{head}", "verdict": "pending", "reason": "checks still running", "source": "verify-pr"}}"#
        ),
    );
    let out = run(
        &["op", "--file"],
        &[&path, Path::new("--request"), &pending],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        first_stderr_line(&out),
        "orch-runtime: verdict-invalid verdict=pending"
    );
    assert_eq!(reply(&out)["refusal"]["key"], "verdict-invalid");
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
}

// --- the host verb ---

/// The static ssh kind's capability line before a peer-mail declaration.
const SSH_LINE: &str = "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\tpane=local";

/// A planted provider at `dir/provider`: each call logged to
/// `provider.log` beside it as `ORCH_LANE_HOST=<value> <argv>`;
/// `capabilities` prints `PROVIDER_LINE`, or exits `PROVIDER_CAPS_STATUS`
/// with the absent-verb line; any other verb waits for `PROVIDER_HOLD` to
/// exist where it is named, then prints its argv and its stdin, names its
/// verb on stderr and exits 7.
fn plant_provider(dir: &Path) -> String {
    let path = dir.join("provider");
    support::write_executable(
        &path,
        format!(
            r#"#!/bin/sh
printf 'ORCH_LANE_HOST=%s %s\n' "${{ORCH_LANE_HOST-unset}}" "$*" >> '{log}'
case "$1" in
  capabilities)
    if [ -n "${{PROVIDER_CAPS_STATUS:-}}" ]; then
      echo 'provider: verb-unsupported verb=capabilities' >&2
      exit "$PROVIDER_CAPS_STATUS"
    fi
    printf '%s\n' "$PROVIDER_LINE"
    exit 0 ;;
esac
if [ -n "${{PROVIDER_HOLD:-}}" ]; then
  n=0
  while [ ! -e "$PROVIDER_HOLD" ] && [ "$n" -lt 300 ]; do sleep 0.1; n=$((n + 1)); done
fi
printf 'out:%s\n' "$*"
cat
printf 'err:%s\n' "$1" >&2
exit 7
"#,
            log = dir.join("provider.log").display()
        ),
    );
    path.display().to_string()
}

/// `orch-runtime host ARGS` from `cwd` under `home`, `env` beside the
/// isolation, `stdin` fed.
fn host_verb(
    cwd: &Path,
    home: &Path,
    env: &[(String, String)],
    args: &[&str],
    stdin: &[u8],
) -> Output {
    use std::io::Write;
    use std::process::Stdio;
    let mut command = support::isolated();
    command
        .current_dir(cwd)
        .env("HOME", home)
        .arg("host")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env {
        command.env(key, value);
    }
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().unwrap()
}

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// One input of the verb and its answer: the case, the host setting, the
/// arguments, the provider's settings, and the status, stdout and stderr.
type HostCase<'a> = (
    &'a str,
    Option<&'a str>,
    Vec<&'a str>,
    Vec<(&'a str, &'a str)>,
    i32,
    String,
    String,
);

/// The verb answers each input as the shell dispatcher released it did,
/// but for the named departures: `resolve` prints the host (the flag over
/// the setting over `local`); a verb outside the contract refuses
/// `verb-invalid`, exit 2; the `local` and `claude-cloud` lines come from
/// the runtime itself, and each refuses a provider verb, exit 2; a host
/// that is no executable file refuses `host-unavailable`, exit 1; a
/// provider's line is printed only whole (`pane` among its keys), and a
/// provider with no line passes its own failure, no line guessed; any
/// other verb is the provider's own call, its arguments, stdin, output and
/// status unchanged and `ORCH_LANE_HOST` naming it.
#[test]
fn host_verb_answers_as_the_dispatcher() {
    const LOCAL: &str = "kind=local\tlaunch=window\tchannel=mailbox\tfiles=local\tstatus=pane\tstop=window\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\tpane=local";
    const CLOUD: &str = "kind=claude-cloud\tlaunch=cloud-session\tchannel=session\tfiles=none\tstatus=none\tstop=none\trelaunch=fresh\tpark=none\taccounts=none\tpool=cloud-credit\tland=handoff\tpane=local";
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let provider = plant_provider(dir.path());
    let absent = dir.path().join("absent").display().to_string();
    let no_pane = SSH_LINE.trim_end_matches("\tpane=local");
    let peer_mail = format!("{SSH_LINE}\tpeer-mail=verb");
    let invalid_peer_mail = format!("{SSH_LINE}\tpeer-mail=none");
    let repeated_peer_mail = format!("{peer_mail}\tpeer-mail=verb");
    let preserve_file = format!("{SSH_LINE}\tpreserve-file=verb");
    let invalid_preserve_file = format!("{SSH_LINE}\tpreserve-file=none");
    let repeated_preserve_file = format!("{preserve_file}\tpreserve-file=verb");
    let cases: Vec<HostCase> = vec![
        (
            "resolve unset",
            None,
            vec!["resolve"],
            vec![],
            0,
            "local\n".into(),
            String::new(),
        ),
        (
            "resolve set",
            Some(&provider),
            vec!["resolve"],
            vec![],
            0,
            format!("{provider}\n"),
            String::new(),
        ),
        (
            "resolve flag",
            Some(&provider),
            vec!["--host", "claude-cloud", "resolve"],
            vec![],
            0,
            "claude-cloud\n".into(),
            String::new(),
        ),
        (
            "verb outside",
            None,
            vec!["teleport"],
            vec![],
            2,
            String::new(),
            "orch-runtime: verb-invalid verb=teleport\n".into(),
        ),
        (
            "local line",
            None,
            vec!["capabilities"],
            vec![],
            0,
            format!("{LOCAL}\n"),
            String::new(),
        ),
        (
            "cloud line",
            Some("claude-cloud"),
            vec!["capabilities"],
            vec![],
            0,
            format!("{CLOUD}\n"),
            String::new(),
        ),
        (
            "local verb",
            Some("local"),
            vec!["cat", "--item", "K-1", "/p"],
            vec![],
            2,
            String::new(),
            "orch-runtime: host-local verb=cat\n".into(),
        ),
        (
            "cloud verb",
            Some("claude-cloud"),
            vec!["cat", "--item", "K-1", "/p"],
            vec![],
            2,
            String::new(),
            "orch-runtime: host-kind-verb kind=claude-cloud verb=cat\n".into(),
        ),
        (
            "unavailable",
            Some(&absent),
            vec!["cat", "--item", "K-1", "/p"],
            vec![],
            1,
            String::new(),
            format!("orch-runtime: host-unavailable path={absent}\n"),
        ),
        (
            "provider line",
            Some(&provider),
            vec!["capabilities"],
            vec![("PROVIDER_LINE", SSH_LINE)],
            0,
            format!("{SSH_LINE}\n"),
            String::new(),
        ),
        (
            "provider declares peer mail",
            Some(&provider),
            vec!["capabilities"],
            vec![("PROVIDER_LINE", &peer_mail)],
            0,
            format!("{peer_mail}\n"),
            String::new(),
        ),
        (
            "invalid peer-mail value",
            Some(&provider),
            vec!["capabilities"],
            vec![("PROVIDER_LINE", &invalid_peer_mail)],
            1,
            String::new(),
            "orch-runtime: capability-invalid key=peer-mail value=none\n".into(),
        ),
        (
            "repeated peer-mail declaration",
            Some(&provider),
            vec!["capabilities"],
            vec![("PROVIDER_LINE", &repeated_peer_mail)],
            1,
            String::new(),
            "orch-runtime: capability-invalid key=peer-mail value=verb\n".into(),
        ),
        (
            "provider declares preserve file",
            Some(&provider),
            vec!["capabilities"],
            vec![("PROVIDER_LINE", &preserve_file)],
            0,
            format!("{preserve_file}\n"),
            String::new(),
        ),
        (
            "invalid preserve-file value",
            Some(&provider),
            vec!["capabilities"],
            vec![("PROVIDER_LINE", &invalid_preserve_file)],
            1,
            String::new(),
            "orch-runtime: capability-invalid key=preserve-file value=none\n".into(),
        ),
        (
            "repeated preserve-file declaration",
            Some(&provider),
            vec!["capabilities"],
            vec![("PROVIDER_LINE", &repeated_preserve_file)],
            1,
            String::new(),
            "orch-runtime: capability-invalid key=preserve-file value=verb\n".into(),
        ),
        (
            "line without pane",
            Some(&provider),
            vec!["capabilities"],
            vec![("PROVIDER_LINE", no_pane)],
            1,
            String::new(),
            "orch-runtime: capability-invalid key=pane value=\n".into(),
        ),
        (
            "no line",
            Some(&provider),
            vec!["capabilities"],
            vec![("PROVIDER_CAPS_STATUS", "64")],
            64,
            String::new(),
            "provider: verb-unsupported verb=capabilities\n".into(),
        ),
        (
            "provider call",
            Some(&provider),
            vec!["cat", "--item", "K-1", "/p"],
            vec![],
            7,
            "out:cat --item K-1 /p\nfed\n".into(),
            "err:cat\n".into(),
        ),
    ];
    for (name, host, args, extra, status, stdout, stderr) in cases {
        let mut env = owned(&extra);
        if let Some(host) = host {
            env.push(("ORCH_LANE_HOST".to_owned(), host.to_owned()));
        }
        let out = host_verb(dir.path(), &home, &env, &args, b"fed\n");
        assert_eq!(
            (
                out.status.code(),
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned()
            ),
            (Some(status), stdout, stderr),
            "{name}"
        );
    }
    let log = fs::read_to_string(dir.path().join("provider.log")).unwrap();
    assert!(
        log.lines()
            .any(|l| l == format!("ORCH_LANE_HOST={provider} cat --item K-1 /p")),
        "{log}"
    );
}

/// With every slot of the short pool held under the home, a provider call
/// waits out the pool's wait and refuses `host-busy` with the count, the
/// cap, the verb and the item, exit 1, and starts no provider; the kind's
/// line is answered all the same, since `capabilities` takes no slot.
#[test]
fn host_verb_busy_is_its_own_key() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let provider = plant_provider(dir.path());
    let mut env = support::hold_host_slots(&home);
    env.push(("ORCH_LANE_HOST".to_owned(), provider));
    env.push(("PROVIDER_LINE".to_owned(), SSH_LINE.to_owned()));
    let out = host_verb(
        dir.path(),
        &home,
        &env,
        &["cat", "--item", "K-1", "/p"],
        b"",
    );
    assert_eq!(out.status.code(), Some(1), "{}", support::stderr(&out));
    assert_eq!(
        first_stderr_line(&out),
        "orch-runtime: host-busy count=1 cap=1 verb=cat item=K-1"
    );
    let log = fs::read_to_string(dir.path().join("provider.log")).unwrap_or_default();
    assert_eq!(log, "", "no provider started");
    let out = host_verb(dir.path(), &home, &env, &["capabilities"], b"");
    assert_eq!(out.status.code(), Some(0), "{}", support::stderr(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("{SSH_LINE}\n")
    );
}

#[test]
fn a_host_call_prints_no_settings_warning_ahead_of_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    support::git_checkout(&project);
    let private = write(&project, ".env.local", "ORCH_PR_ORDER=$(false)\n");
    let mut env = support::hold_host_slots(&project);
    env.push(("ORCH_LANE_HOST".into(), plant_provider(&project)));
    let warning = format!(
        "settings-skipped path={} key=ORCH_PR_ORDER reason=shell-form\n",
        private.display()
    );
    let busy = "orch-runtime: host-busy count=1 cap=1 verb=cat item=K-1\n";
    let host = ["host", "cat", "--item", "K-1", "/p"];
    for (args, home, code, stderr) in [
        (&["cycle", "report"][..], &project, 0, warning.as_str()),
        (&host[..], &project, 1, busy),
        (&host[..], &project.join("open-home"), 7, "err:cat\n"),
    ] {
        let out = support::program(env!("CARGO_BIN_EXE_orch-runtime"))
            .current_dir(&project)
            .envs(env.iter().cloned())
            .env("HOME", home)
            .args(args)
            .output()
            .unwrap();
        let actual = (out.status.code(), support::stderr(&out));
        assert_eq!(actual, (Some(code), stderr.to_owned()), "{args:?}");
    }
}

/// A slot whose owner is gone, or whose pid now names a process of
/// another start, holds nothing: under a cap of one, both are reclaimed
/// and the call runs.
#[test]
fn a_dead_or_reused_slot_owner_holds_no_slot() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let provider = plant_provider(dir.path());
    let slots = home.join(".cache/orch/host-slots/short");
    fs::create_dir_all(&slots).unwrap();
    // A child this row started and ended, held unreaped: its pid names no
    // live process and no other process can take it while it is held.
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let dead = child.id();
    let dead_start = match agent_runtime::process::identity(dead) {
        agent_runtime::reading::Reading::Live(id) => id.start,
        other => panic!("{other:?}"),
    };
    child.kill().unwrap();
    for _ in 0..500 {
        if matches!(
            agent_runtime::process::identity(dead),
            agent_runtime::reading::Reading::Gone
        ) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    fs::write(slots.join(format!("slot.{dead}.0")), &dead_start).unwrap();
    // This process under a start that is not its own: a reused pid.
    fs::write(
        slots.join(format!("slot.{}.0", std::process::id())),
        "ticks:1",
    )
    .unwrap();
    let mut env = support::host_slot_bound(&home);
    env.push(("ORCH_LANE_HOST".to_owned(), provider));
    let out = host_verb(
        dir.path(),
        &home,
        &env,
        &["cat", "--item", "K-1", "/p"],
        b"",
    );
    assert_eq!(out.status.code(), Some(7), "{}", support::stderr(&out));
    child.wait().unwrap();
}

/// The bound is the home's, whichever checkout asks: a call held open
/// from one project's root fills a pool of one, and a call from another
/// project's root under the same home refuses `host-busy`; once the first
/// ends, the second runs.
#[test]
fn two_checkouts_share_one_bound() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let provider = plant_provider(dir.path());
    let release = dir.path().join("release");
    let (one, two) = (dir.path().join("one"), dir.path().join("two"));
    for root in [&one, &two] {
        fs::create_dir_all(root).unwrap();
    }
    let mut env = support::host_slot_bound(&home);
    env.push(("ORCH_LANE_HOST".to_owned(), provider));
    let mut held = support::isolated();
    held.current_dir(&one)
        .env("HOME", &home)
        .env("PROVIDER_HOLD", &release)
        .args(["host", "cat", "--item", "K-1", "/p"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    for (key, value) in &env {
        held.env(key, value);
    }
    let mut held = held.spawn().unwrap();
    // The provider started is a call past its slot, which it holds until
    // it is released.
    let started = || {
        fs::read_to_string(dir.path().join("provider.log"))
            .is_ok_and(|log| log.contains("cat --item K-1 /p"))
    };
    for _ in 0..300 {
        if started() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(started(), "the first call runs its provider");
    let out = host_verb(&two, &home, &env, &["cat", "--item", "K-2", "/q"], b"");
    fs::write(&release, "").unwrap();
    assert_eq!(held.wait().unwrap().code(), Some(7));
    assert_eq!(
        first_stderr_line(&out),
        "orch-runtime: host-busy count=1 cap=1 verb=cat item=K-2"
    );
    let out = host_verb(&two, &home, &env, &["cat", "--item", "K-2", "/q"], b"");
    assert_eq!(out.status.code(), Some(7), "{}", support::stderr(&out));
}
