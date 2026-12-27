//! Process tests of the turn-end verb through the `orch-runtime`
//! executable: a planted payload on stdin and a planted world (a lane's
//! checkout, its launch marker and mailbox directory, the user's cache) and
//! the answer read back as a harness reads it, stdout, stderr and the exit
//! status. Every row runs the real binary and the real `git`.
#![allow(
    clippy::disallowed_methods,
    reason = "the rows plant checkouts, markers, caches and file times and read the answer of the binary they start"
)]

#[path = "support.rs"]
mod support;

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use support::*;
use tempfile::TempDir;

/// What the harness was handed.
struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Out {
    fn first(&self) -> &str {
        self.stderr.lines().next().unwrap_or("")
    }

    fn last(&self) -> &str {
        self.stderr.lines().last().unwrap_or("")
    }

    /// The keyed line after the account mark's, asserted to be
    /// `account=<account>`: a lane's Stop in a world planting no account
    /// tells its account mark first.
    fn after(&self, account: &str) -> &str {
        let mut keyed = self
            .stderr
            .lines()
            .filter(|l| l.starts_with("lane-mail-check: "));
        let told = format!("lane-mail-check: account={account}");
        assert_eq!(keyed.next(), Some(told.as_str()), "{}", self.stderr);
        keyed.next().unwrap_or("")
    }

    /// The JSON answer on stdout.
    fn json(&self) -> Value {
        serde_json::from_str(self.stdout.trim_end())
            .unwrap_or_else(|e| panic!("stdout is no JSON answer ({e}): {:?}", self.stdout))
    }
}

/// A scratch root holding a lane's checkout on its item's branch, the
/// user's home and the install directories a hook sits in.
struct World {
    _dir: TempDir,
    root: PathBuf,
    home: PathBuf,
    lane: PathBuf,
}

const ITEM: &str = "ken-1";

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

impl World {
    /// A lane checked out on its item's branch, with no marker and no
    /// mailbox.
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let home = root.join("home");
        let lane = root.join("lane");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&lane).unwrap();
        repository(&lane, ITEM);
        let world = World {
            _dir: dir,
            root,
            home,
            lane,
        };
        fs::create_dir_all(world.stand_ins()).unwrap();
        for name in ["node", "pi"] {
            write_executable(
                &world.stand_ins().join(name),
                format!(
                    "#!/bin/sh\nprintf '{name}: no stand-in answers: %s\\n' \"$*\" >&2\nexit 4\n"
                ),
            );
        }
        world
    }

    /// The directory first on the verb's `PATH`: `node` and `pi` stand-ins
    /// that refuse unless a row plants an answer, so no row reaches a real
    /// Pi install or its registry.
    fn stand_ins(&self) -> PathBuf {
        self.root.join("stand-ins")
    }

    /// The install directory of `harness` under the scratch root.
    fn hooks(&self, harness: &str) -> PathBuf {
        let dir = match harness {
            "claude" => ".claude/hooks",
            "codex" => ".codex/hooks",
            "copilot" => ".github/hooks",
            "pi" => ".pi/kendex/hooks",
            other => panic!("no install directory for {other}"),
        };
        self.root.join("install").join(dir)
    }

    fn common(&self) -> PathBuf {
        self.lane.join(".git")
    }

    /// The launch marker for `item`, binding `root`.
    fn mark(&self, item: &str, root: &Path) {
        let dir = self.common().join("lane-mail");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(item.to_ascii_lowercase()),
            format!("{}\n", root.display()),
        )
        .unwrap();
    }

    fn mail_root(&self) -> PathBuf {
        self.lane.join("tmp").join("lane-mail")
    }

    fn mailbox(&self, item: &str) {
        fs::create_dir_all(self.mail_root().join(item)).unwrap();
    }

    /// A marked lane whose mailbox directory is gone.
    fn boxless() -> World {
        let world = World::new();
        world.mark(ITEM, &world.lane);
        world
    }

    /// A lane its marker binds, with its mailbox.
    fn launched() -> World {
        let world = World::boxless();
        world.mailbox(ITEM);
        world
    }

    fn leads(&self) -> PathBuf {
        self.home.join(".cache/lane-mail/copilot-leads")
    }

    fn usage(&self) -> PathBuf {
        self.home.join(".cache/lane-mail/copilot-usage")
    }

    /// The verb run from the lane under `harness`'s install.
    fn turn(&self, harness: &str, args: &[&str], payload: &str) -> Out {
        self.turn_in(&self.lane, &self.hooks(harness), args, payload, &[])
    }

    /// The verb run from `dir` under the install `hooks`, with `env` added.
    fn turn_in(
        &self,
        dir: &Path,
        hooks: &Path,
        args: &[&str],
        payload: &str,
        env: &[(&str, &str)],
    ) -> Out {
        self.run_in(isolated(), dir, hooks, args, payload, env)
    }

    /// `command`, which starts the verb, run as [`World::turn_in`] runs it.
    fn run_in(
        &self,
        mut command: std::process::Command,
        dir: &Path,
        hooks: &Path,
        args: &[&str],
        payload: &str,
        env: &[(&str, &str)],
    ) -> Out {
        command
            .arg("turn-end")
            .arg("--hook-dir")
            .arg(hooks)
            .args(args)
            .current_dir(dir)
            .env("PWD", dir)
            .env("HOME", &self.home)
            .env("PATH", tool_path(&[&self.stand_ins()]))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, value) in env {
            command.env(name, value);
        }
        let mut child = command.spawn().expect("orch-runtime");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        Out {
            code: out.status.code().expect("an exit status"),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }
}

fn repository(dir: &Path, branch: &str) {
    git(dir, &["init", "-q"]);
    git(dir, &["config", "gc.auto", "0"]);
    git(dir, &["config", "maintenance.auto", "false"]);
    git(dir, &["checkout", "-q", "-b", branch]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "base"]);
}

/// `path`'s modification time moved `age` into the past.
fn aged(path: &Path, age: Duration) {
    let file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - age).unwrap();
}

fn days(n: u64) -> Duration {
    Duration::from_secs(n * 86_400)
}

fn plant(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "").unwrap();
}

fn mailbox_missing(world: &World) -> String {
    format!(
        "lane-mail-check: mailbox-missing={}",
        world.mail_root().display()
    )
}

#[test]
fn an_unknown_arm_is_refused_before_the_payload_in_every_harness() {
    let world = World::launched();
    for harness in ["claude", "codex", "copilot"] {
        for word in ["bogus", "-x"] {
            let out = world.turn(harness, &[word], "no payload is read");
            let row = format!("{harness} {word}");
            assert_eq!(out.code, 2, "{row}: {}", out.stderr);
            assert_eq!(out.stdout, "", "{row}");
            assert_eq!(out.first(), format!("lane-mail-check: arm={word}"), "{row}");
        }
    }
}

/// A row of the refusal shapes: the harness, the arguments, the payload,
/// the exit status and the field the stdout answer carries the text in.
type Shape<'a> = (&'a str, &'a [&'a str], &'a str, i32, Option<&'a str>);

#[test]
fn a_refusal_takes_the_shape_its_harness_and_arm_read() {
    let world = World::boxless();
    let cwd = json!({"cwd": world.lane.display().to_string()}).to_string();
    let copilot = r#"{"sessionId":"s1","timestamp":1}"#;
    let halt = r#"{"tool_input":{"command":"ls"}}"#;
    let rows: &[Shape] = &[
        ("claude", &[], "{}", 2, None),
        ("codex", &["halt"], halt, 2, None),
        ("claude", &["deliver"], "{}", 2, None),
        ("claude", &["compact"], "{}", 2, None),
        ("claude", &["usage"], &cwd, 2, None),
        (
            "claude",
            &[],
            r#"{"hook_event_name":"PostModelSwitch"}"#,
            2,
            None,
        ),
        ("claude", &["start"], "{}", 0, None),
        ("claude", &["prompt"], "{}", 0, None),
        ("copilot", &[], copilot, 0, Some("reason")),
        (
            "copilot",
            &["halt"],
            copilot,
            2,
            Some("permissionDecisionReason"),
        ),
        (
            "copilot",
            &["deliver"],
            copilot,
            0,
            Some("additionalContext"),
        ),
        ("copilot", &["start"], copilot, 0, None),
        ("copilot", &["prompt"], copilot, 0, None),
    ];
    for (harness, args, payload, code, field) in rows {
        let row = format!("{harness} {args:?}");
        let out = world.turn(harness, args, payload);
        assert_eq!(out.code, *code, "{row}: {}", out.stderr);
        assert_eq!(out.first(), mailbox_missing(&world), "{row}");
        match field {
            None => assert_eq!(out.stdout, "", "{row}"),
            Some(field) => {
                let answer = out.json();
                assert_eq!(answer[field], json!(out.stderr.trim_end()), "{row}");
                let kind = match *field {
                    "reason" => ("decision", "block"),
                    "permissionDecisionReason" => ("permissionDecision", "deny"),
                    _ => ("additionalContext", out.stderr.trim_end()),
                };
                assert_eq!(answer[kind.0], json!(kind.1), "{row}");
            }
        }
    }
}

#[test]
fn a_launched_lane_with_nothing_to_hold_passes_every_arm_with_nothing_written() {
    let world = World::launched();
    let copilot = r#"{"sessionId":"s1","timestamp":1}"#;
    // A Stop tells the account mark, which no account here measures.
    let told = "lane-mail-check: account=unlisted";
    let rows: &[(&str, &[&str], &str, &str)] = &[
        ("claude", &[], "{}", told),
        ("claude", &[], r#"{"stop_hook_active":true}"#, told),
        (
            "claude",
            &[],
            r#"{"hook_event_name":"PostModelSwitch"}"#,
            "",
        ),
        (
            "claude",
            &["halt"],
            r#"{"tool_input":{"command":"ls"}}"#,
            "",
        ),
        ("claude", &["deliver"], "{}", ""),
        ("claude", &["start"], "{}", ""),
        ("claude", &["prompt"], "{}", ""),
        ("claude", &["compact"], "{}", ""),
        ("claude", &["row", "SessionStart"], "{}", ""),
        ("copilot", &["start"], copilot, ""),
    ];
    for (harness, args, payload, keys) in rows {
        let out = world.turn(harness, args, payload);
        assert_eq!(
            (out.code, out.stdout.as_str(), keyed(&out).as_str()),
            (0, "", *keys),
            "{harness} {args:?} {payload}"
        );
    }
}

#[test]
fn the_mailbox_restoring_command_alone_passes_a_tool_call() {
    let world = World::boxless();
    let restore = format!("mkdir -p -- {}", world.mail_root().display());
    let encoded = json!({"command": restore}).to_string();
    let claude = |command: &str, agent: bool| {
        let mut payload = json!({"tool_input": {"command": command}});
        if agent {
            payload["agent_id"] = json!("a1");
        }
        payload.to_string()
    };
    let copilot =
        |args: Value| json!({"sessionId": "s1", "timestamp": 1, "toolArgs": args}).to_string();
    // harness, arm, payload, exit status, the refusal names the command
    let rows: &[(&str, &str, String, i32, Option<bool>)] = &[
        ("claude", "halt", claude(&restore, false), 0, None),
        ("claude", "halt", claude("ls", false), 2, Some(true)),
        ("claude", "halt", claude(&restore, true), 2, Some(false)),
        ("claude", "stop", claude(&restore, false), 2, Some(true)),
        ("copilot", "halt", copilot(json!(encoded)), 0, None),
        (
            "copilot",
            "halt",
            copilot(json!({"command": restore})),
            0,
            None,
        ),
        (
            "copilot",
            "halt",
            copilot(json!({"command": "ls"})),
            2,
            Some(true),
        ),
    ];
    for (harness, arm, payload, code, names) in rows {
        let row = format!("{harness} {arm} {payload}");
        let out = world.turn(harness, &[arm], payload);
        assert_eq!(out.code, *code, "{row}: {}", out.stderr);
        match names {
            None => assert_eq!(out.stderr, "", "{row}"),
            Some(names) => {
                assert_eq!(out.first(), mailbox_missing(&world), "{row}");
                assert_eq!(out.last() == restore, *names, "{row}: {}", out.stderr);
                assert_eq!(out.stderr.contains(&restore), *names, "{row}");
            }
        }
    }
    let out = world.turn("copilot", &["halt"], &copilot(json!("not json")));
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: payload=invalid-json");
    assert_eq!(out.json()["permissionDecision"], json!("deny"));
}

#[test]
fn a_recovered_lane_leaves_the_mailbox_spelling_to_the_first_send() {
    let world = World::new();
    world.mark("KEN-1", &world.lane);
    git(&world.lane, &["checkout", "-q", "-b", "split-branch"]);
    fs::create_dir_all(world.mail_root()).unwrap();
    let reader = lane_mail().display().to_string();
    let env = [("LANE_MAIL_CLI", reader.as_str())];
    for brief in [&env[..], &[env[0], ("LANE_MAIL_ITEM", "KEN-1")][..]] {
        let turn = |args: &[&str], payload: &str| {
            world.turn_in(&world.lane, &world.hooks("codex"), args, payload, brief)
        };
        let lane = turn(&["lane"], "{}");
        assert_eq!(
            (lane.code, lane.stdout.as_str()),
            (0, "lane\n"),
            "{}",
            lane.stderr
        );
        for tool in ["request_user_input", "Bash"] {
            let call =
                json!({"session_id": "s1", "tool_name": tool, "tool_input": {"command": "true"}});
            let out = turn(&["halt"], &call.to_string());
            assert_eq!(
                (out.code, out.first()),
                (2, "lane-mail-check: mailbox-pending=ken-1"),
                "{}",
                out.stderr
            );
        }
    }
    assert!(fs::read_dir(world.mail_root()).unwrap().next().is_none());

    let note = world.root.join("directive");
    fs::write(&note, "Continue the work.\n").unwrap();
    let sent = program(lane_mail())
        .current_dir(&world.lane)
        .args(["send", "--item", "KEN-1", "--root"])
        .arg(&world.lane)
        .args(["--directive", "--file"])
        .arg(note)
        .env("HOME", &world.home)
        .output()
        .unwrap();
    assert!(sent.status.success(), "{}", stderr(&sent));
    assert!(!world.mail_root().join(ITEM).exists());

    world.tool_call("codex", None, &env);
    let context = world.mail_root().join("KEN-1/context.json");
    assert!(context.is_file(), "{}", context.display());
}

#[test]
fn a_subagents_call_that_hands_context_passes_before_any_lane_read() {
    let world = World::boxless();
    let sub = r#"{"agent_id":"a1","agent_type":"general-purpose"}"#;
    for args in [&["deliver"][..], &["start"], &["prompt"]] {
        let out = world.turn("claude", args, sub);
        assert_eq!(
            (out.code, out.stdout.as_str(), out.stderr.as_str()),
            (0, "", ""),
            "{args:?}"
        );
    }
    let switch = r#"{"hook_event_name":"PostModelSwitch","agent_type":"x"}"#;
    let out = world.turn("claude", &[], switch);
    assert_eq!(
        (out.code, out.stderr.as_str()),
        (0, ""),
        "a subagent's model switch"
    );
    let out = world.turn("claude", &[], sub);
    assert_eq!(
        out.code, 2,
        "a subagent's turn end is judged: {}",
        out.stderr
    );
    assert_eq!(out.first(), mailbox_missing(&world));
    let out = world.turn("claude", &["deliver"], "{}");
    assert_eq!(
        out.code, 2,
        "the lead's finished call is judged: {}",
        out.stderr
    );
}

#[test]
fn a_compaction_no_lead_made_flags_nothing_and_reports_an_unknown_automatic_one() {
    let world = World::boxless();
    let compact = |session: Option<&str>, trigger: &str| {
        let mut payload = json!({"timestamp": 1, "trigger": trigger});
        if let Some(session) = session {
            payload["sessionId"] = json!(session);
        }
        payload.to_string()
    };
    let out = world.turn("copilot", &["compact"], &compact(Some("s7"), "auto"));
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: session-unrecorded=s7");
    let out = world.turn("copilot", &["compact"], &compact(None, "auto"));
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: session-unrecorded=none");
    let out = world.turn("copilot", &["compact"], &compact(Some("s7"), "manual"));
    assert_eq!(
        (out.code, out.stderr.as_str()),
        (0, ""),
        "a manual one is not reported"
    );
    let out = world.turn(
        "claude",
        &["compact"],
        r#"{"agent_id":"a1","trigger":"auto"}"#,
    );
    assert_eq!((out.code, out.stderr.as_str()), (0, ""), "a subagent's");
    plant(&world.leads().join("s7"));
    let out = world.turn("copilot", &["compact"], &compact(Some("s7"), "manual"));
    assert_eq!(out.code, 2, "a recorded lead's is judged: {}", out.stderr);
    assert_eq!(out.first(), mailbox_missing(&world));
}

#[test]
fn a_copilot_call_through_another_harness_install_passes_silently() {
    let world = World::boxless();
    let payload = r#"{"sessionId":"s1","timestamp":1}"#;
    let out = world.turn("claude", &[], payload);
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (0, "", "")
    );
    let out = world.turn("copilot", &[], payload);
    assert_eq!(
        out.json()["decision"],
        json!("block"),
        "the Copilot install judges it"
    );
}

#[test]
fn a_copilot_lead_is_recorded_at_its_start_and_proved_by_its_own_transcript() {
    let world = World::boxless();
    let compact = |session: &str| json!({"sessionId": session, "timestamp": 1}).to_string();
    let out = world.turn("copilot", &["compact"], &compact("s1"));
    assert_eq!(
        out.code, 0,
        "an unrecorded session's compaction passes: {}",
        out.stderr
    );
    world.turn("copilot", &["start"], &compact("s1"));
    assert!(
        world.leads().join("s1").is_file(),
        "the start records its lead"
    );
    let out = world.turn("copilot", &["compact"], &compact("s1"));
    assert_eq!(
        out.code, 2,
        "the recorded lead's compaction is judged: {}",
        out.stderr
    );

    let stop = |dir: &str, session: &str| {
        let transcript = world.root.join("state").join(dir).join("events.jsonl");
        json!({"sessionId": session, "timestamp": 1, "transcriptPath": transcript.display().to_string()}).to_string()
    };
    let restore = format!("mkdir -p -- {}", world.mail_root().display());
    let out = world.turn("copilot", &[], &stop("s2", "s2"));
    assert!(
        world.leads().join("s2").is_file(),
        "a stop in its own session's directory records it"
    );
    let reason = out.json()["reason"].as_str().unwrap_or_default().to_owned();
    assert!(
        reason.ends_with(&restore),
        "the lead is shown the command: {reason}"
    );
    let out = world.turn("copilot", &[], &stop("s2", "s3"));
    assert!(
        !world.leads().join("s3").exists(),
        "a stop in another session's directory records nothing"
    );
    let reason = out.json()["reason"].as_str().unwrap_or_default().to_owned();
    assert!(reason.starts_with(&mailbox_missing(&world)), "{reason}");
    assert!(
        !reason.contains(&restore),
        "a subagent is never shown the command: {reason}"
    );
}

#[test]
fn lead_records_and_pending_markers_untouched_past_thirty_whole_days_are_pruned_at_a_start() {
    let world = World::new();
    let leads = world.leads();
    let usage = world.usage();
    let old = [
        leads.join("old"),
        usage.join("old"),
        usage.join("nested").join("old"),
    ];
    let kept = [leads.join("young"), usage.join("boundary")];
    for path in old.iter().chain(&kept) {
        plant(path);
    }
    for path in &old {
        aged(path, days(31) + Duration::from_secs(3600));
    }
    aged(&kept[0], days(10));
    aged(&kept[1], days(30) + Duration::from_secs(12 * 3600));
    let outside = world.root.join("outside");
    plant(&outside);
    aged(&outside, days(40));
    std::os::unix::fs::symlink(&outside, leads.join("link")).unwrap();
    let out = world.turn("copilot", &["start"], r#"{"sessionId":"s1","timestamp":1}"#);
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
    for path in &old {
        assert!(!path.exists(), "pruned: {}", path.display());
    }
    for path in kept.iter().chain([&outside, &leads.join("s1")]) {
        assert!(path.exists(), "kept: {}", path.display());
    }
    assert!(
        leads.join("link").symlink_metadata().is_ok(),
        "a link is never removed"
    );
}

#[test]
fn a_lead_record_that_cannot_be_written_or_pruned_is_reported_and_the_session_goes_on() {
    let start = r#"{"sessionId":"s1","timestamp":1}"#;
    let world = World::new();
    let out = world.turn("copilot", &["start"], r#"{"timestamp":1}"#);
    assert_eq!(
        (out.code, out.first()),
        (0, "lane-mail-check: lead-unrecorded=none")
    );

    let world = World::new();
    plant(&world.home.join(".cache/lane-mail"));
    let out = world.turn("copilot", &["start"], start);
    let want = format!(
        "lane-mail-check: lead-unrecorded={}",
        world.leads().join("s1").display()
    );
    assert_eq!(
        (out.code, out.first()),
        (0, want.as_str()),
        "{}",
        out.stderr
    );

    let world = World::new();
    let held = world.leads().join("held");
    let stale = held.join("old");
    plant(&stale);
    aged(&stale, days(40));
    fs::set_permissions(&held, fs::Permissions::from_mode(0o555)).unwrap();
    let out = world.turn("copilot", &["start"], start);
    fs::set_permissions(&held, fs::Permissions::from_mode(0o755)).unwrap();
    let want = format!(
        "lane-mail-check: leads-unpruned={}",
        world.leads().display()
    );
    assert_eq!(
        (out.code, out.first()),
        (0, want.as_str()),
        "{}",
        out.stderr
    );
    assert!(
        world.leads().join("s1").is_file(),
        "the session's own record stands"
    );
}

#[test]
fn a_gap_the_lane_cannot_clear_is_held_on_a_fresh_turn_end_and_reported_where_holding_loops() {
    let world = World::new();
    let plain = world.root.join("plain");
    fs::create_dir_all(plain.join("tmp/lane-mail")).unwrap();
    let hooks = world.hooks("claude");
    let git_line = format!(
        "lane-mail-check: git=-C {} rev-parse --show-toplevel --git-common-dir",
        plain.display()
    );
    // arm, payload, exit status
    let rows: &[(&[&str], &str, i32)] = &[
        (&[], "{}", 2),
        (&[], r#"{"stop_hook_active":true}"#, 0),
        (&["halt"], "{}", 0),
        (&["lane"], "{}", 0),
        (&["row", "SessionStart"], "{}", 0),
        (&["deliver"], "{}", 2),
    ];
    for (args, payload, code) in rows {
        let out = world.turn_in(&plain, &hooks, args, payload, &[]);
        assert_eq!(out.code, *code, "{args:?} {payload}: {}", out.stderr);
        assert_eq!(
            (out.first(), out.stdout.as_str()),
            (git_line.as_str(), ""),
            "{args:?}"
        );
    }
    let out = world.turn_in(&plain, &hooks, &[], "{}", &[("TMUX", "/x,1,0")]);
    let branch_line = format!(
        "lane-mail-check: git=-C {} symbolic-ref -q --short HEAD",
        plain.display()
    );
    assert_eq!(
        (out.code, out.first()),
        (2, branch_line.as_str()),
        "tmux with no pane reads no lane discovery"
    );

    let bare = world.root.join("bare");
    fs::create_dir_all(&bare).unwrap();
    let out = world.turn_in(&bare, &hooks, &[], "{}", &[]);
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (0, "", "")
    );
    let out = world.turn_in(&bare, &hooks, &["lane"], "{}", &[]);
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (0, "none\n", "")
    );
}

#[test]
fn a_branch_git_cannot_read_is_held_never_read_as_no_lane() {
    let world = World::new();
    world.mailbox(ITEM);
    fs::write(world.common().join("HEAD"), "ref: refs/heads/a..b\n").unwrap();
    let line = format!(
        "lane-mail-check: git=-C {} symbolic-ref -q --short HEAD",
        world.lane.display()
    );
    let out = world.turn("claude", &[], "{}");
    assert_eq!(
        (out.code, out.first()),
        (2, line.as_str()),
        "{}",
        out.stderr
    );
    let out = world.turn("claude", &["halt"], "{}");
    assert_eq!(
        (out.code, out.first()),
        (0, line.as_str()),
        "{}",
        out.stderr
    );
}

#[test]
fn the_lane_arm_names_a_launched_lane_and_nothing_else() {
    let sub = r#"{"agent_id":"a1"}"#;
    // world, payload, stdout, first stderr line (`@` is the marker path)
    let rows: &[(&str, &str, &str, &str)] = &[
        ("launched", "{}", "lane\n", ""),
        ("launched", sub, "lane\n", ""),
        ("unmarked", "{}", "none\n", ""),
        ("rebound", "{}", "none\n", ""),
        ("boxless", "{}", "none\n", ""),
        ("bare", "{}", "none\n", ""),
        ("marker-dir", "{}", "", "lane-mail-check: marker=@"),
        ("marker-link", "{}", "", "lane-mail-check: marker=@"),
    ];
    for (shape, payload, stdout, first) in rows {
        let world = World::new();
        let marker = world.common().join("lane-mail").join(ITEM);
        match *shape {
            "launched" => {
                world.mark(ITEM, &world.lane);
                world.mailbox(ITEM);
            }
            "unmarked" => world.mailbox(ITEM),
            "rebound" => {
                world.mark(ITEM, &world.root.join("another-root"));
                world.mailbox(ITEM);
            }
            "boxless" => world.mark(ITEM, &world.lane),
            "bare" => {}
            "marker-dir" => {
                world.mailbox(ITEM);
                fs::create_dir_all(&marker).unwrap();
            }
            "marker-link" => {
                world.mailbox(ITEM);
                let held = world.root.join("held-root");
                fs::write(&held, format!("{}\n", world.lane.display())).unwrap();
                fs::create_dir_all(marker.parent().unwrap()).unwrap();
                std::os::unix::fs::symlink(&held, &marker).unwrap();
            }
            other => panic!("no world {other}"),
        }
        let out = world.turn("claude", &["lane"], payload);
        let first = first.replace('@', &marker.display().to_string());
        assert_eq!(
            (out.code, out.stdout.as_str(), out.first()),
            (0, *stdout, first.as_str()),
            "{shape} {payload}: {}",
            out.stderr
        );
    }
}

#[test]
fn the_item_is_the_markers_or_the_one_the_brief_or_branch_names() {
    let world = World::new();
    world.mailbox(ITEM);
    let out = world.turn_in(
        &world.lane,
        &world.hooks("claude"),
        &[],
        "{}",
        &[("LANE_MAIL_ITEM", "a/b")],
    );
    assert_eq!(
        (out.code, out.first()),
        (2, "lane-mail-check: item=invalid"),
        "{}",
        out.stderr
    );
    let out = world.turn_in(
        &world.lane,
        &world.hooks("claude"),
        &[],
        r#"{"stop_hook_active":true}"#,
        &[("LANE_MAIL_ITEM", "a/b")],
    );
    assert_eq!(
        (out.code, out.first()),
        (0, "lane-mail-check: item=invalid")
    );

    let world = World::new();
    world.mark(ITEM, &world.lane);
    world.mailbox("KEN-1");
    let out = world.turn("claude", &["lane"], "{}");
    assert_eq!(
        out.stdout, "lane\n",
        "the branch names its mailbox in any case: {}",
        out.stderr
    );
    world.mailbox(".ken-1");
    let out = world.turn("claude", &["lane"], "{}");
    assert_eq!(
        out.stdout, "lane\n",
        "a hidden directory is no mailbox: {}",
        out.stderr
    );
    world.mailbox(ITEM);
    let out = world.turn("claude", &[], "{}");
    assert_eq!(
        (out.code, out.first()),
        (2, "lane-mail-check: item=ambiguous"),
        "{}",
        out.stderr
    );
    git(&world.lane, &["checkout", "-q", "-b", "split-branch"]);
    let out = world.session(&[("LANE_MAIL_ITEM", ITEM)]);
    assert_eq!(
        (out.code, out.first()),
        (2, "lane-mail-check: item=ambiguous")
    );
    assert_eq!(
        out.stderr.lines().nth(1),
        Some(
            "more than one directory under tmp/lane-mail/ matches the launch marker for ken-1. The directory with the work item's exact spelling is its mailbox. Keep both directories and their mail until you have read all unread envelopes in the other directory."
        )
    );

    fs::remove_file(world.common().join("lane-mail").join(ITEM)).unwrap();
    git(&world.lane, &["checkout", "-q", ITEM]);
    let out = world.session(&[]);
    assert_eq!(
        (out.code, out.first()),
        (2, "lane-mail-check: item=ambiguous")
    );
    assert!(out.stderr.contains("set LANE_MAIL_ITEM"));

    let world = World::new();
    world.mark(ITEM, &world.lane);
    world.mailbox("KEN-1");
    world.mailbox("other");
    world.mark("other", &world.root);
    git(&world.lane, &["checkout", "-q", "-b", "other"]);
    let out = world.turn_in(
        &world.lane,
        &world.hooks("claude"),
        &["lane"],
        "{}",
        &[("LANE_MAIL_ITEM", "other")],
    );
    assert_eq!(
        out.stdout, "lane\n",
        "the binding names this root ahead of the brief: {}",
        out.stderr
    );
    let out = world.turn("claude", &["lane"], "{}");
    assert_eq!(
        out.stdout, "lane\n",
        "the branch and its mailbox cannot select another root's marker: {}",
        out.stderr
    );
}

#[test]
fn a_lane_run_from_its_main_clone_is_read_at_the_root_its_marker_binds() {
    let world = World::new();
    let worktree = world.root.join("worktree");
    let path = worktree.display().to_string();
    git(
        &world.lane,
        &["worktree", "add", "-q", "-b", "ken-2", &path],
    );
    world.mark("ken-2", &worktree);
    fs::create_dir_all(worktree.join("tmp/lane-mail/ken-2")).unwrap();
    let hooks = world.hooks("claude");
    let out = world.turn_in(
        &world.lane,
        &hooks,
        &["lane"],
        "{}",
        &[("LANE_MAIL_ITEM", "ken-2")],
    );
    assert_eq!(out.stdout, "lane\n", "{}", out.stderr);
    let project = world.lane.display().to_string();
    let out = world.turn_in(
        &world.lane,
        &hooks,
        &["lane"],
        "{}",
        &[
            ("LANE_MAIL_ITEM", "ken-2"),
            ("CLAUDE_PROJECT_DIR", &project),
        ],
    );
    assert_eq!(
        out.stdout, "none\n",
        "the session's own directory first: {}",
        out.stderr
    );
}

#[test]
fn a_payload_field_of_another_type_refuses_it_and_an_empty_payload_passes() {
    let world = World::new();
    // arm, payload, refused
    let rows: &[(&str, &str, bool)] = &[
        ("stop", "", false),
        ("stop", "null", false),
        ("stop", "{}", false),
        (
            "stop",
            r#"{"context_window":200000,"stop_hook_active":"yes"}"#,
            false,
        ),
        ("stop", r#"{"context_window":2e5}"#, false),
        (
            "stop",
            r#"{"transcript_path":"/t","transcriptPath":5}"#,
            false,
        ),
        (
            "stop",
            r#"{"hook_event_name":"SubagentStop","agent_id":1}"#,
            false,
        ),
        ("stop", r#"{"cwd":5}"#, false),
        ("stop", r#"{"session_id":"a b"}"#, false),
        ("stop", "not json", true),
        ("stop", "[]", true),
        ("stop", r#""text""#, true),
        ("stop", "{} {}", true),
        ("stop", r#"{"session_id":5}"#, true),
        ("stop", r#"{"transcriptPath":[]}"#, true),
        ("stop", r#"{"tool_name":{}}"#, true),
        ("stop", r#"{"agent_id":1}"#, true),
        ("stop", r#"{"trigger":true}"#, true),
        ("usage", r#"{"cwd":5}"#, true),
    ];
    for (arm, payload, refused) in rows {
        let out = world.turn("claude", &[arm], payload);
        let want = if *refused {
            (2, "lane-mail-check: payload=invalid-json")
        } else {
            (0, "")
        };
        assert_eq!(
            (out.code, out.first()),
            want,
            "{arm} {payload}: {}",
            out.stderr
        );
    }
}

#[test]
fn a_payload_that_cannot_be_read_is_refused() {
    let world = World::new();
    let mut command = isolated();
    let out = command
        .args(["turn-end", "--hook-dir"])
        .arg(world.hooks("claude"))
        .current_dir(&world.lane)
        .env("HOME", &world.home)
        .stdin(fs::File::open(&world.root).unwrap())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert_eq!(
        text.lines().next(),
        Some("lane-mail-check: payload=unreadable")
    );
}

/// The mailbox package's own reader, which every mail row runs.
fn lane_mail() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../mailbox/scripts/lane-mail")
}

/// The plain read that acknowledges a halt, as the lead is told to run it.
fn read_command(world: &World) -> String {
    format!(
        "{} inbox --item {ITEM} --root {}",
        lane_mail().display(),
        world.lane.display()
    )
}

impl World {
    fn lane_box(&self) -> PathBuf {
        self.mail_root().join(ITEM)
    }

    /// The lane's record of the sessions told at a handoff mark removed, so
    /// a row's turn end is a session's first at its mark.
    fn untold(&self) {
        match fs::remove_file(self.lane_box().join("handoff-told")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("untold: {e}"),
            _ => {}
        }
    }

    /// One line appended to the lane's box `file`, as the mailbox writes it.
    fn append(&self, file: &str, line: Value) {
        let mut handle = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.lane_box().join(file))
            .unwrap();
        writeln!(handle, "{line}").unwrap();
    }

    /// A directive the overseer sent the lane, a halt where `halt`.
    fn direct(&self, id: &str, text: &str, halt: bool) {
        let mut line = json!({"id": id, "kind": "directive", "at": "2026-11-11T00:00:00Z", "from": "overseer", "text": text});
        if halt {
            line["halt"] = json!(true);
        }
        self.append("to-lane.jsonl", line);
    }

    /// An ask or a notice the lane sent its overseer.
    fn report(&self, id: &str, kind: &str) {
        let line = json!({"id": id, "kind": kind, "at": "2026-11-11T00:00:00Z", "from": ITEM, "text": "x"});
        self.append("to-overseer.jsonl", line);
    }

    /// The count the lane's cursor stands at, none before a first read.
    fn cursor(&self) -> String {
        fs::read_to_string(self.lane_box().join("to-lane.cursor"))
            .unwrap_or_default()
            .trim()
            .to_owned()
    }

    fn sent_count(&self) -> String {
        fs::read_to_string(self.lane_box().join("sent-count")).unwrap_or_default()
    }

    /// The verb run from the lane under `harness`'s install, with the
    /// mailbox package's reader named.
    fn mail(&self, harness: &str, args: &[&str], payload: &str) -> Out {
        let reader = lane_mail().display().to_string();
        let env = [("LANE_MAIL_CLI", reader.as_str())];
        self.turn_in(&self.lane, &self.hooks(harness), args, payload, &env)
    }

    /// The Copilot lead `session`, as its start records it.
    fn lead(&self, session: &str) {
        plant(&self.leads().join(session));
    }
}

#[test]
fn unread_mail_holds_a_lanes_turn_end_and_is_marked_read_once_the_refusal_is_written() {
    let world = World::launched();
    world.direct("d1", "rebase onto main", false);
    world.direct("d2", "then push", false);
    let out = world.mail("claude", &[], "{}");
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(out.stdout, "");
    assert_eq!(out.first(), "lane-mail-check: unread=2");
    assert!(
        out.stderr.contains(
            "the overseer sent these messages to this lane; act on each as its text directs:\n{\"id\":\"d1\""
        ),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr.contains("\"text\":\"then push\""),
        "{}",
        out.stderr
    );
    assert!(!out.stderr.contains("a halt among them"), "{}", out.stderr);
    assert_eq!(world.cursor(), "2");
    let out = world.mail("claude", &[], "{}");
    assert_eq!(
        out.after("unlisted"),
        format!("lane-mail-check: idle={ITEM}"),
        "read once"
    );

    world.direct("d3", "and report", false);
    let out = world.mail("copilot", &[], "{}");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let answer = out.json();
    assert_eq!(answer["decision"], "block");
    assert!(
        answer["reason"]
            .as_str()
            .unwrap()
            .starts_with("lane-mail-check: unread=1\n"),
        "{answer}"
    );
    assert_eq!(world.cursor(), "3");

    // A subagent's turn end is handed none; a continued one is not read.
    world.direct("d4", "later", false);
    let out = world.mail("claude", &[], r#"{"agent_id":"a1"}"#);
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
    let out = world.mail("claude", &[], r#"{"stop_hook_active":true}"#);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(!out.stderr.contains("unread="), "{}", out.stderr);
    assert_eq!(world.cursor(), "3");
}

impl World {
    /// The fleet record holding the lane's record, bound to `session` or,
    /// before its launch binds one, to none.
    fn bind(&self, session: Option<&str>) {
        let lane = json!({"item": ITEM, "status": "running", "session_id": session});
        fs::write(
            self.lane
                .join("tmp")
                .join(agent_runtime::record::FLEET_FILE_NAME),
            json!({ "lanes": [lane] }).to_string(),
        )
        .unwrap();
    }
}

/// A Claude payload of the session `session`, with `fields` added.
fn of_session(session: &str, fields: Value) -> String {
    let mut payload = json!({ "session_id": session });
    for (key, value) in fields.as_object().unwrap() {
        payload[key] = value.clone();
    }
    payload.to_string()
}

fn lane_turn_rows(world: &World) -> Vec<Value> {
    let file = world.mail_root().join(ITEM).join("session-rows.jsonl");
    match fs::read_to_string(file) {
        Ok(text) => text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("lane rows: {error}"),
    }
}

#[test]
fn lanes_write_prompt_tool_and_passed_stop_rows_for_each_harness() {
    for harness in ["claude", "codex", "copilot", "pi"] {
        let world = World::launched();
        let transcript = world.root.join("s1/events.jsonl");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        fs::write(
            &transcript,
            "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"stopReason\":\"length\"}}\n",
        )
        .unwrap();
        let mut payload = json!({
            "prompt": "work  \r\n",
            "tool_name": "Bash", "tool_input": {"command": "pwd"},
            "working_agents": if harness == "pi" { 0 } else { 2 },
        });
        if harness == "copilot" {
            payload["sessionId"] = json!("s1");
            payload["transcriptPath"] = json!(transcript);
        } else {
            payload["session_id"] = json!("s1");
            payload["transcript_path"] = json!(transcript);
        }
        let payload = payload.to_string();
        if harness == "copilot" {
            let out = world.mail(harness, &["start"], &payload);
            assert_eq!(out.code, 0, "{}", out.stderr);
        }
        let out = world.mail(harness, &["prompt"], &payload);
        assert_eq!(out.code, 0, "{harness}: {}", out.stderr);
        let rows = lane_turn_rows(&world);
        if harness == "pi" {
            assert!(rows.is_empty());
        } else {
            assert_eq!(rows.len(), 1, "{harness}: {rows:?}");
            assert_eq!(rows[0]["event"], "UserPromptSubmit", "{harness}");
            assert_eq!(
                rows[0]["digest"],
                agent_runtime::session::text_digest("work"),
                "{harness}"
            );
        }
        let out = world.mail(harness, &["halt"], &payload);
        assert_eq!(out.code, 0, "{harness}: {}", out.stderr);
        world.report("reported", "notice");
        let out = world.mail(harness, &[], &payload);
        assert_eq!(out.code, 0, "{harness}: {}", out.stderr);
        let rows = lane_turn_rows(&world);
        assert_eq!(rows.len(), 2, "{harness}: {rows:?}");
        assert_eq!(
            rows[0]["event"],
            if harness == "pi" {
                "PreToolUse"
            } else {
                "UserPromptSubmit"
            }
        );
        assert_eq!(rows[1]["event"], "Stop", "{harness}");
        assert_eq!(rows[1]["harness"], harness);
        assert_eq!(
            rows[1]["stop_reason"],
            if harness == "pi" {
                json!("length")
            } else {
                Value::Null
            }
        );
        assert_eq!(
            rows[1]["working_agents"],
            if harness == "pi" {
                json!(0)
            } else {
                Value::Null
            }
        );
    }
}

#[test]
fn lane_stop_rows_follow_each_harness_answer() {
    for harness in ["claude", "codex", "copilot", "pi"] {
        let world = World::launched();
        world.report("reported", "notice");
        let out = world.mail(harness, &[], "{}");
        assert_eq!(out.code, 0, "{harness}: {}", out.stderr);
        assert_eq!(lane_turn_rows(&world).last().unwrap()["event"], "Stop");
        let out = world.mail(harness, &[], "{}");
        if harness == "copilot" {
            assert_eq!(out.code, 0, "{}", out.stderr);
            assert_eq!(out.json()["decision"], "block");
        } else {
            assert_eq!(out.code, 2, "{harness}: {}", out.stderr);
        }
        let rows = lane_turn_rows(&world);
        assert_eq!(rows.len(), 2, "{harness}: {rows:?}");
        assert_eq!(rows.last().unwrap()["event"], "PreToolUse", "{harness}");
        let out = world.mail(harness, &[], r#"{"stop_hook_active":true}"#);
        assert_eq!(out.code, 0, "{harness}: {}", out.stderr);
        let rows = lane_turn_rows(&world);
        assert_eq!(rows.len(), 3, "{harness}: {rows:?}");
        assert_eq!(rows.last().unwrap()["event"], "Stop", "{harness}");
    }
}

#[test]
fn a_claude_lane_failure_ends_its_prompt_without_a_stop() {
    for error in ["model_not_found", "rate_limit", "authentication_failed"] {
        let world = World::launched();
        let prompt = world.mail("claude", &["prompt"], r#"{"prompt":"work"}"#);
        assert_eq!(prompt.code, 0, "{}", prompt.stderr);
        let payload = json!({"error": error}).to_string();
        let out = world.mail("claude", &["row", "StopFailure"], &payload);
        assert_eq!(out.code, 0, "{}", out.stderr);
        let rows = lane_turn_rows(&world);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0]["event"], "UserPromptSubmit");
        assert_eq!(rows[1]["event"], "StopFailure");
        assert_eq!(rows[1]["harness"], "claude");
        assert_eq!(rows[1]["error"], error);
    }
}

#[test]
fn nested_hosted_codex_cannot_record_the_leads_turn_or_handoff() {
    let usage = json!({"type": "event_msg", "payload": {"type": "token_count", "info": {
        "last_token_usage": {"total_tokens": 650_000}, "model_context_window": 1_000_000}}});
    for retained_shell in [false, true] {
        nested_hosted_turn("codex", &usage, retained_shell);
    }
}

#[test]
fn nested_hosted_claude_cannot_record_the_leads_turn_or_handoff() {
    let usage = claude_usage("claude-haiku-5-5", 650_000);
    for retained_shell in [false, true] {
        nested_hosted_turn("claude", &usage, retained_shell);
    }
}

#[test]
fn nested_hosted_codex_cannot_act_as_a_configured_claude_lead() {
    let world = World::launched();
    let identity = hosted_identity(&world);
    let outer = world.root.join("lane-harness");
    let inner = world.root.join("codex");
    for program in [&outer, &inner] {
        copy_executable(Path::new("/bin/sh"), program);
    }
    let configured = format!("claude={}", outer.display());
    let shell = r#""$@"; exit $?"#;
    let run = |nested: bool, payload: &str, binaries: &str| {
        let mut launch = program(agent_runtime());
        launch
            .args(["process", "lead", "--file"])
            .arg(&identity)
            .arg("--")
            .arg(&outer)
            .args(["-c", shell, "lead"]);
        let harness = if nested {
            launch
                .args(["/bin/sh", "-c", shell, "shell-tool"])
                .arg(&inner)
                .args(["-c", shell, "nested"]);
            "codex"
        } else {
            "claude"
        };
        launch.arg(binary()).arg("--no-private-env");
        world.run_in(
            launch,
            &world.lane,
            &world.hooks(harness),
            &[],
            payload,
            &[
                ("AGENT_RUNTIME_HARNESS_BINARIES", binaries),
                ("ORCH_HANDOFF_CONTEXT_TOKENS", "123457"),
            ],
        )
    };
    let transcript = world.transcript(
        "nested.jsonl",
        &[json!({
            "type": "event_msg", "payload": {"type": "token_count", "info": {
                "last_token_usage": {"total_tokens": 650_000}, "model_context_window": 1_000_000}}
        })],
    );
    let stop = of_session("nested", json!({"transcript_path": transcript}));
    let nested = run(true, &stop, &configured);
    assert_eq!(
        (nested.code, nested.stdout.as_str(), nested.stderr.as_str()),
        (0, "", "")
    );
    let unread = run(true, &stop, "invalid-binary-setting");
    assert_eq!((unread.code, unread.stdout.as_str()), (0, ""));
    assert_eq!(unread.first(), "lane-mail-check: lane-lead=unread");
    assert!(
        unread
            .stderr
            .lines()
            .any(|line| line == "harness-binaries-invalid")
    );
    assert!(lane_turn_rows(&world).is_empty());
    assert!(!world.lane_box().join("handoff-told").exists());

    world.report("reported", "notice");
    let lead = run(false, &of_session("lead", json!({})), &configured);
    assert_eq!(lead.code, 0, "{}", lead.stderr);
    let rows = lane_turn_rows(&world);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["event"], "Stop");
    assert_eq!(rows[0]["harness"], "claude");
}

#[derive(Clone, Copy)]
enum HostedCall {
    Lead,
    Nested,
    ImmediateChild,
}

fn hosted_identity(world: &World) -> PathBuf {
    let identity = world.root.join("identity");
    let launches = world.common().join("lane-launch");
    fs::create_dir_all(&launches).unwrap();
    fs::write(
        launches.join("ken-1.json"),
        json!({"identity_file": identity, "runtime": "tmux"}).to_string(),
    )
    .unwrap();
    identity
}

fn nested_hosted_turn(harness: &str, usage: &Value, retained_shell: bool) {
    use HostedCall::{ImmediateChild, Lead, Nested};
    let world = World::launched();
    let identity = hosted_identity(&world);
    let harness_program = world.root.join(harness);
    copy_executable(Path::new("/bin/sh"), &harness_program);
    let shell = r#""$@"; result=$?; exit "$result""#;
    let run = |caller: HostedCall, args: &[&str], payload: &str| {
        let mut lead = program(agent_runtime());
        lead.args(["process", "lead", "--file"])
            .arg(&identity)
            .arg("--");
        if retained_shell {
            // The provider's Bash waits for the harness when it cannot exec it.
            lead.args(["/bin/bash", "-c", shell, "launch"]);
        }
        lead.arg(&harness_program).args(["-c", shell, "lead"]);
        if matches!(caller, Nested) {
            lead.args(["/bin/sh", "-c", shell, "shell-tool"]);
        }
        if matches!(caller, Nested | ImmediateChild) {
            lead.arg(&harness_program).args(["-c", shell, "nested"]);
        }
        lead.arg(binary()).arg("--no-private-env");
        world.run_in(
            lead,
            &world.lane,
            &world.hooks(harness),
            args,
            payload,
            &[
                ("LANE_MAIL_ITEM", ITEM),
                ("DISABLE_AUTO_COMPACT", "1"),
                ("ORCH_HANDOFF_CONTEXT_TOKENS", "123457"),
            ],
        )
    };
    let transcript = world.transcript("near-limit.jsonl", std::slice::from_ref(usage));
    let stop = |session: &str| of_session(session, json!({"transcript_path": transcript}));
    let prompt = |session: &str| of_session(session, json!({"prompt": "work"}));
    let tool = |session: &str| {
        of_session(
            session,
            json!({"tool_name": "Bash", "tool_input": {"command": "pwd"}}),
        )
    };
    let state_dir = world.lane.join("tmp");
    let runtime = world.lane.join(".agents/skills/orch/scripts/orch-runtime");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(binary(), &runtime).unwrap();
    world.report("reported", "notice");

    let nested_stop = run(Nested, &[], &of_session("nested", json!({})));
    let nested_mark = run(Nested, &[], &stop("nested"));
    assert!(
        lane_turn_rows(&world).is_empty(),
        "nested Stop wrote lane rows: {:?}",
        lane_turn_rows(&world)
    );
    assert!(!world.lane_box().join("handoff-told").exists());
    for out in [
        nested_stop,
        nested_mark,
        run(Nested, &["prompt"], &prompt("nested")),
        run(Nested, &["halt"], &tool("nested")),
        world.turn(harness, &[], &stop("unrelated")),
    ] {
        assert_eq!(
            (out.code, out.stdout.as_str(), out.stderr.as_str()),
            (0, "", "")
        );
    }
    assert!(lane_turn_rows(&world).is_empty());
    let nested = run(ImmediateChild, &[], &stop("immediate-child"));
    assert_eq!(
        (nested.code, nested.stdout.as_str(), nested.stderr.as_str()),
        (0, "", ""),
        "immediate child of {harness}, retained_shell={retained_shell}",
    );
    assert!(lane_turn_rows(&world).is_empty());
    assert!(!world.lane_box().join("handoff-told").exists());

    let settings = world.lane.join("kendex.settings.toml");
    fs::create_dir(&settings).unwrap();
    let unread = run(Nested, &[], &stop("nested"));
    fs::remove_dir(&settings).unwrap();
    assert_eq!(unread.code, 0, "{}", unread.stderr);
    assert_eq!(unread.first(), "lane-mail-check: lane-lead=unread");
    assert!(lane_turn_rows(&world).is_empty());
    assert!(!world.lane_box().join("handoff-told").exists());

    assert_eq!(run(Lead, &["halt"], &tool("lead")).code, 0);
    assert_eq!(run(Lead, &["prompt"], &prompt("lead")).code, 0);
    let lead_mark = run(Lead, &[], &stop("lead"));
    assert_eq!(
        lead_mark.code, 2,
        "{harness} retained_shell={retained_shell}: {}",
        lead_mark.stderr,
    );
    let prefix = format!(
        "  {} --state-dir {} ",
        runtime.display(),
        state_dir.display()
    );
    for verb in ["state init ", "op "] {
        let command = lead_mark
            .stderr
            .lines()
            .find(|line| {
                line.strip_prefix(&prefix)
                    .is_some_and(|tail| tail.starts_with(verb))
            })
            .unwrap_or_else(|| panic!("missing handoff command for {verb}: {}", lead_mark.stderr));
        let ran = program("/bin/sh")
            .args(["-c", command])
            .current_dir(&world.lane)
            .env("HOME", &world.home)
            .env("PATH", tool_path(&[]))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(ran.status.success(), "{command}: {}", stderr(&ran));
    }
    let record: Value =
        serde_json::from_str(&fs::read_to_string(item_record(&state_dir, ITEM)).unwrap()).unwrap();
    assert_eq!(record["handoff"]["context"]["source"]["session_id"], "lead");
    assert_eq!(run(Lead, &[], &stop("lead")).code, 0);
    let rows = lane_turn_rows(&world);
    assert_eq!(
        rows.iter()
            .map(|row| row["event"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["PreToolUse", "UserPromptSubmit", "Stop"],
    );
    assert!(rows.iter().all(|row| row["harness"] == harness));
    assert_eq!(
        rows[1]["digest"],
        agent_runtime::session::text_digest("work")
    );
}

#[test]
fn calls_outside_the_lane_lead_leave_its_turn_rows_untouched() {
    let world = World::launched();
    world.bind(Some("lead-1"));
    let out = world.mail("claude", &["prompt"], &of_session("lead-1", json!({})));
    assert_eq!(out.code, 0, "{}", out.stderr);
    let before = lane_turn_rows(&world);
    assert_eq!(before.len(), 1);
    for args in [
        vec!["prompt"],
        vec!["halt"],
        vec!["row", "StopFailure"],
        vec![],
    ] {
        for fields in [
            json!({"session_id":"job-1","error":"model_not_found","tool_input":{"command":"pwd"}}),
            json!({"session_id":"lead-1","agent_id":"a1","error":"model_not_found","tool_input":{"command":"pwd"}}),
        ] {
            world.mail("claude", &args, &fields.to_string());
            assert_eq!(lane_turn_rows(&world), before, "{args:?} {fields}");
        }
    }
}

#[test]
fn lane_mail_is_the_session_its_record_names_and_a_call_before_the_binding_is_the_leads() {
    let world = World::launched();
    world.bind(Some("lead-1"));
    world.direct("d1", "rebase", false);
    let bash = json!({"tool_name": "Bash"});

    // Another session in the lane's checkout is handed nothing, reads no
    // cursor, and its turn end is held neither for the mail nor as idle.
    let out = world.mail("claude", &["deliver"], &of_session("job-1", bash.clone()));
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    assert_eq!(world.cursor(), "", "{}", out.stderr);
    let out = world.mail("claude", &[], &of_session("job-1", json!({})));
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(!out.stderr.contains("unread="), "{}", out.stderr);
    assert!(!out.stderr.contains("idle="), "{}", out.stderr);
    assert_eq!(world.sent_count(), "", "no idle judgement recorded");
    assert_eq!(world.cursor(), "");

    // The session the record names is handed it and marks it read.
    let out = world.mail("claude", &[], &of_session("lead-1", json!({})));
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: unread=1");
    assert_eq!(world.cursor(), "1");

    // Before the launch binds a session, a call is the lead's.
    world.bind(None);
    world.direct("d2", "push", false);
    let out = world.mail("claude", &["deliver"], &of_session("job-1", bash.clone()));
    let context = out.json()["hookSpecificOutput"]["additionalContext"].clone();
    assert!(
        context
            .as_str()
            .is_some_and(|c| c.starts_with("lane-mail-check: unread=1\n")),
        "{}",
        out.stdout
    );
    assert_eq!(world.cursor(), "2");

    // A record that cannot be read holds no turn end with nothing unread,
    // and refuses no tool call that meets no halt.
    fs::write(world.fleet(), "{").unwrap();
    let out = world.mail("claude", &[], &of_session("lead-1", json!({})));
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        out.stderr
            .lines()
            .any(|line| line == "lane-mail-check: lane-record=unread"),
        "{}",
        out.stderr
    );
    assert_eq!(world.sent_count(), "", "no idle judgement recorded");
    world.direct("d3", "report", false);
    let out = world.mail("claude", &["halt"], &of_session("lead-1", bash.clone()));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
    assert_eq!(world.cursor(), "2");

    // A halt refuses another session as it refuses a subagent: the read is
    // neither shown nor passed.
    world.bind(Some("lead-1"));
    world.direct("h1", "stop the push", true);
    let command = read_command(&world);
    let read = json!({"tool_name": "Bash", "tool_input": {"command": command}});
    let out = world.mail("claude", &["halt"], &of_session("job-1", read.clone()));
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: halt=h1");
    assert!(!out.stderr.contains(&command), "{}", out.stderr);
    let out = world.mail("claude", &["halt"], &of_session("lead-1", read));
    assert_eq!(
        (out.code, out.stderr.as_str()),
        (0, ""),
        "the lead's read passes"
    );

    // A record that cannot be read hands the mail to no session.
    fs::write(
        world
            .lane
            .join("tmp")
            .join(agent_runtime::record::FLEET_FILE_NAME),
        "{",
    )
    .unwrap();
    let out = world.mail("claude", &["deliver"], &of_session("lead-1", bash.clone()));
    assert_eq!(
        out.first(),
        "lane-mail-check: lane-record=unread",
        "{}",
        out.stderr
    );
    let out = world.mail("claude", &["halt"], &of_session("lead-1", bash));
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(
        out.first(),
        "lane-mail-check: lane-record=unread",
        "{}",
        out.stderr
    );
    assert_eq!(world.cursor(), "2");
}

impl World {
    /// The fleet record holding the lane's record, bound to `session` and
    /// to a launch whose harness process is this test process under `start`,
    /// so a verb this process starts runs under the lane's own harness.
    fn bind_here(&self, session: Option<&str>, start: &str) {
        let lane = json!({
            "item": ITEM,
            "harness": "claude",
            "status": "running",
            "session_id": session,
            "session_since": "2026-11-15T10:00:00Z",
            "launch": {"pane": "%7", "server": 41020, "pid": std::process::id(), "start": start},
        });
        fs::write(self.fleet(), json!({ "lanes": [lane] }).to_string()).unwrap();
    }

    fn fleet(&self) -> PathBuf {
        self.lane
            .join("tmp")
            .join(agent_runtime::record::FLEET_FILE_NAME)
    }

    fn lane_record(&self) -> Value {
        let fleet: Value =
            serde_json::from_str(&fs::read_to_string(self.fleet()).unwrap()).unwrap();
        fleet["lanes"][0].clone()
    }

    /// The verb run from the lane under `harness`'s install, with the
    /// mailbox package's reader named, as a child of the program `job`.
    fn job_mail(&self, job: &Path, harness: &str, args: &[&str], payload: &str) -> Out {
        let reader = lane_mail().display().to_string();
        let env = [("LANE_MAIL_CLI", reader.as_str())];
        let mut command = program(job);
        command.arg(binary()).arg("--no-private-env");
        self.run_in(
            command,
            &self.lane,
            &self.hooks(harness),
            args,
            payload,
            &env,
        )
    }
}

/// A session start of `session` from `source`.
fn started(session: &str, source: &str) -> String {
    of_session(
        session,
        json!({"hook_event_name": "SessionStart", "source": source}),
    )
}

#[test]
fn a_new_session_in_the_lanes_own_harness_is_handed_its_mail_and_kept_on_its_item_record_at_a_cleared_start()
 {
    let world = World::launched();
    let start = start_of(std::process::id());
    world.bind_here(Some("s0"), &start);
    let before = world.lane_record();
    world.direct("d1", "rebase", false);
    let row = ["row", "SessionStart"];
    let kept = || {
        let path = item_record(&world.lane.join("tmp"), ITEM);
        fs::read_to_string(path).map_or(Value::Null, |text| {
            serde_json::from_str::<Value>(&text).unwrap()["lane_session"].clone()
        })
    };

    // A start that keeps the session keeps nothing; a cleared one keeps the
    // new session and the launch it started in on the item's own record,
    // for the watch to bind, and leaves the fleet record as it was.
    let out = world.mail("claude", &row, &started("s1", "startup"));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
    assert_eq!(world.lane_record(), before);
    assert_eq!(kept(), Value::Null);
    let out = world.mail("claude", &row, &started("s1", "clear"));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
    assert_eq!(world.lane_record(), before);
    let bound = json!({"session_id": "s1",
                       "launch": {"pid": std::process::id(), "start": start}});
    assert_eq!(kept(), bound);

    // A session the record does not name, in the lane's own process, is
    // the lead: its turn end is handed the mail and marks it read.
    let out = world.mail("claude", &[], &of_session("s2", json!({})));
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: unread=1");
    assert_eq!(world.cursor(), "1");

    // The recorded pid under another start is no longer the lane's process:
    // a cleared start binds nothing and the mail waits.
    world.bind_here(Some("s1"), "ticks:1");
    world.direct("d2", "push", false);
    let moved = world.lane_record();
    let out = world.mail("claude", &row, &started("s3", "clear"));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
    assert_eq!(world.lane_record(), moved);
    assert_eq!(kept(), bound);
    let out = world.mail("claude", &[], &of_session("s3", json!({})));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
    assert_eq!(world.cursor(), "1");

    // A record naming no session is the launch's to bind: the call is the
    // lead's and binds nothing.
    world.bind_here(None, &start);
    let unbound = world.lane_record();
    let out = world.mail("claude", &row, &started("s4", "clear"));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
    assert_eq!(world.lane_record(), unbound);
    assert_eq!(kept(), bound);
    let out = world.mail("claude", &[], &of_session("s4", json!({})));
    assert_eq!(out.first(), "lane-mail-check: unread=1", "{}", out.stderr);
    assert_eq!(world.cursor(), "2");
}

#[test]
fn an_unbound_local_lane_with_an_unreadable_start_leaves_its_mail_and_rows_untouched() {
    let world = World::launched();
    world.bind_here(None, "unreadable-start");
    world.direct("d1", "rebase", false);
    let cursor = world.cursor();

    let out = world.mail("claude", &[], &of_session("s1", json!({})));
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: lane-lead=unread");
    assert!(out.stderr.lines().any(|line| line == "start-form"));
    assert_eq!(world.cursor(), cursor);
    assert!(lane_turn_rows(&world).is_empty());
    assert!(!world.lane_box().join("handoff-told").exists());
}

#[test]
fn a_job_under_the_lane_lead_is_handed_nothing_and_moves_no_record_of_the_lanes() {
    let world = World::launched();
    world.bind_here(Some("s0"), &start_of(std::process::id()));
    let before = world.lane_record();
    world.direct("d1", "rebase", false);
    // A harness of its own between the verb and the lane's process: the
    // kernel names a script's process for its file.
    let job = world.root.join("job").join("claude");
    fs::create_dir_all(job.parent().unwrap()).unwrap();
    write_executable(&job, "#!/bin/sh\n\"$@\"\nexit $?\n");
    let context = world.lane_box().join("context.json");
    let bash = json!({"tool_name": "Bash"});

    let out = world.job_mail(&job, "claude", &["halt"], &of_session("j1", bash.clone()));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
    assert!(
        !context.exists(),
        "the job's tool call binds no context record"
    );
    let out = world.job_mail(
        &job,
        "claude",
        &["deliver"],
        &of_session("j1", bash.clone()),
    );
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    let out = world.job_mail(&job, "claude", &[], &of_session("j1", json!({})));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
    let out = world.job_mail(&job, "pi", &[], &of_session("j1", json!({})));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
    let out = world.job_mail(
        &job,
        "claude",
        &["row", "SessionStart"],
        &started("j2", "clear"),
    );
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
    assert_eq!(world.cursor(), "0", "the job moves no cursor");
    assert_eq!(world.sent_count(), "", "no idle judgement recorded");
    assert!(
        !world
            .lane_box()
            .join(agent_runtime::rows::LANE_FILE)
            .exists()
    );
    assert_eq!(world.lane_record(), before);

    // The process binding precedes the fleet's first recorded session.
    world.bind_here(None, &start_of(std::process::id()));
    let out = world.job_mail(&job, "claude", &[], &of_session("j1", json!({})));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
    assert_eq!(world.cursor(), "0");
    assert!(lane_turn_rows(&world).is_empty());

    // The same tool call from the lane's own process binds the context
    // record to its session.
    let out = world.mail("claude", &["halt"], &of_session("j1", bash));
    assert_eq!(out.code, 0, "{}", out.stderr);
    let record: Value = serde_json::from_str(&fs::read_to_string(&context).unwrap()).unwrap();
    assert_eq!(record["session_id"], "j1");

    // A process named for the lane's configured harness binary, a name no
    // harness owns, is a harness between as well.
    let configured = world.root.join("job").join("lane-harness");
    write_executable(&configured, "#!/bin/sh\n\"$@\"\nexit $?\n");
    let binaries = format!("claude={}", configured.display());
    let reader = lane_mail().display().to_string();
    let env = [
        ("LANE_MAIL_CLI", reader.as_str()),
        ("AGENT_RUNTIME_HARNESS_BINARIES", binaries.as_str()),
    ];
    let mut command = program(&configured);
    command.arg(binary()).arg("--no-private-env");
    let call = of_session("j1", json!({"tool_name": "Bash"}));
    let out = world.run_in(
        command,
        &world.lane,
        &world.hooks("claude"),
        &["deliver"],
        &call,
        &env,
    );
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    assert_eq!(world.cursor(), "0");
}

#[test]
fn a_halt_refuses_every_tool_call_but_the_read_that_acknowledges_it() {
    let world = World::launched();
    let call = |command: &str| {
        json!({"tool_name": "Bash", "tool_input": {"command": command}}).to_string()
    };
    world.direct("d1", "go on", false);
    let out = world.mail("claude", &["halt"], &call("ls"));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""), "no halt stands");

    world.direct("h1", "stop the push", true);
    let command = read_command(&world);
    let out = world.mail("claude", &["halt"], &call("ls"));
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: halt=h1");
    assert!(
        out.stderr.ends_with(&format!(
            "Run exactly this command, then act on the directive:\n{command}\nstop the push\n"
        )),
        "{}",
        out.stderr
    );
    let out = world.mail("claude", &["halt"], &call(&command));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""), "the read passes");
    // A context window in a shape this install does not take is read by
    // no halt: the call is still refused and the read still passes.
    let windowed = |command: &str| {
        json!({"tool_name": "Bash", "tool_input": {"command": command},
            "context_window": {"used_percentage": 4.5}})
        .to_string()
    };
    let out = world.mail("claude", &["halt"], &windowed("ls"));
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: halt=h1");
    let out = world.mail("claude", &["halt"], &windowed(&command));
    assert_eq!(
        (out.code, out.stderr.as_str()),
        (0, ""),
        "the read passes beside an unread window"
    );

    let out = world.mail(
        "claude",
        &["halt"],
        &json!({"agent_id": "a1", "tool_input": {"command": command}}).to_string(),
    );
    assert_eq!(out.code, 2, "a subagent is refused the read");
    assert_eq!(out.first(), "lane-mail-check: halt=h1");
    assert!(!out.stderr.contains(&command), "{}", out.stderr);
    assert!(
        out.stderr
            .contains("Stop, and report the halt to the lead:\nstop the push")
    );

    let unknown =
        json!({"sessionId": "s9", "toolName": "bash", "toolArgs": {"command": "ls"}}).to_string();
    let out = world.mail("copilot", &["halt"], &unknown);
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(out.json()["permissionDecision"], "deny");
    assert!(!out.stderr.contains(&command), "{}", out.stderr);
    assert!(out.stderr.contains("is not shown here"), "{}", out.stderr);
    let unknown = json!({"sessionId": "s9", "toolName": "bash", "toolArgs": {"command": command}})
        .to_string();
    let out = world.mail("copilot", &["halt"], &unknown);
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (0, ""),
        "an unknown caller may run the read"
    );
    assert_eq!(world.cursor(), "0", "the halt arm acknowledges nothing");

    // A turn end shows the lead the read, and its acknowledgement stops
    // short of the halt, which still stands.
    let out = world.mail("claude", &[], "{}");
    assert_eq!(out.first(), "lane-mail-check: unread=2");
    assert!(
        out.stderr.ends_with(&format!(
            "a halt among them refuses every tool call but one until the lane runs exactly this command:\n{command}\n"
        )),
        "{}",
        out.stderr
    );
    assert_eq!(world.cursor(), "1");
    let out = world.mail("claude", &["halt"], &call("ls"));
    assert_eq!(out.first(), "lane-mail-check: halt=h1");
}

#[test]
fn unread_mail_travels_as_context_after_a_tool_call_at_a_start_and_at_a_prompt() {
    let world = World::launched();
    world.direct("d1", "rebase", false);
    let out = world.mail("claude", &["deliver"], "{}");
    assert_eq!((out.code, out.stderr.as_str()), (0, ""), "{}", out.stderr);
    let answer = out.json();
    assert_eq!(answer["hookSpecificOutput"]["hookEventName"], "PostToolUse");
    let context = answer["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        context.starts_with("lane-mail-check: unread=1\n"),
        "{context}"
    );
    assert!(context.contains("\"text\":\"rebase\""), "{context}");
    assert_eq!(answer.as_object().unwrap().len(), 1, "{answer}");
    assert_eq!(world.cursor(), "1");

    world.direct("d2", "push", false);
    let out = world.mail("claude", &["start"], "{}");
    assert_eq!(
        out.json()["hookSpecificOutput"]["hookEventName"],
        "SessionStart"
    );
    assert_eq!(world.cursor(), "2");

    world.lead("s1");
    world.direct("d3", "report", false);
    let out = world.mail(
        "copilot",
        &["deliver"],
        r#"{"sessionId":"s1","toolName":"bash"}"#,
    );
    let answer = out.json();
    assert!(
        answer["additionalContext"]
            .as_str()
            .unwrap()
            .starts_with("lane-mail-check: unread=1\n"),
        "{answer}"
    );
    assert_eq!(answer.as_object().unwrap().len(), 1, "{answer}");
    assert_eq!(world.cursor(), "3");

    // A Copilot prompt's context may be dropped: it acknowledges nothing.
    world.direct("d4", "again", false);
    let out = world.mail("copilot", &["prompt"], r#"{"sessionId":"s1","prompt":"x"}"#);
    assert!(
        out.json()["additionalContext"].is_string(),
        "{}",
        out.stdout
    );
    assert_eq!(world.cursor(), "3");
    let out = world.mail("claude", &["prompt"], "{}");
    assert_eq!(
        out.json()["hookSpecificOutput"]["hookEventName"],
        "UserPromptSubmit"
    );
    assert_eq!(world.cursor(), "4");
}

#[test]
fn a_caller_that_sends_the_context_on_is_handed_the_acknowledgement() {
    let world = World::launched();
    world.direct("d1", "rebase", false);
    world.direct("d2", "push", false);
    let out = world.mail("pi", &["deliver"], r#"{"kendex_ack":"caller"}"#);
    assert_eq!((out.code, out.stderr.as_str()), (0, ""), "{}", out.stderr);
    let answer = out.json();
    let argv: Vec<String> = serde_json::from_value(answer["kendex_ack"].clone()).unwrap();
    let root = world.lane.display().to_string();
    let reader = lane_mail().display().to_string();
    assert_eq!(
        argv,
        [
            reader.as_str(),
            "inbox",
            "--item",
            ITEM,
            "--root",
            root.as_str(),
            "--ack",
            "2"
        ]
    );
    assert!(answer["hookSpecificOutput"]["additionalContext"].is_string());
    assert_eq!(world.cursor(), "0", "the caller moves the cursor");
    let ran = program(&argv[0]).args(&argv[1..]).output().unwrap();
    assert!(ran.status.success(), "{}", stderr(&ran));
    assert_eq!(world.cursor(), "2");
}

#[test]
fn a_copilot_tool_call_from_no_recorded_lead_is_handed_no_mail() {
    let world = World::launched();
    world.direct("d1", "rebase", false);
    let out = world.mail(
        "copilot",
        &["deliver"],
        r#"{"sessionId":"s9","toolName":"bash"}"#,
    );
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: session-unrecorded=s9");
    assert!(
        out.stderr.contains("finished Copilot tool call"),
        "{}",
        out.stderr
    );
    assert_eq!(world.cursor(), "0");
}

#[test]
fn a_context_answer_stdout_cannot_take_is_refused_and_leaves_the_lines_unread() {
    let world = World::launched();
    world.direct("d1", "rebase", false);
    let mut command = isolated();
    let mut child = command
        .args(["turn-end", "--hook-dir"])
        .arg(world.hooks("claude"))
        .arg("deliver")
        .current_dir(&world.lane)
        .env("PWD", &world.lane)
        .env("HOME", &world.home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("LANE_MAIL_CLI", lane_mail())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    child.stdin.take().unwrap().write_all(b"{}").unwrap();
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert_eq!(
        text.lines().next(),
        Some("lane-mail-check: notice=unwritten")
    );
    assert_eq!(world.cursor(), "0");
}

#[test]
fn a_reader_that_cannot_answer_is_refused_never_read_as_an_empty_mailbox() {
    let world = World::launched();
    world.direct("d1", "rebase", false);
    let absent = world.root.join("no-reader");
    let env = [("LANE_MAIL_CLI", absent.to_str().unwrap())];
    let out = world.turn_in(&world.lane, &world.hooks("claude"), &[], "{}", &env);
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(
        out.first(),
        format!("lane-mail-check: reader={}", absent.display())
    );

    fs::remove_file(world.lane_box().join("to-lane.jsonl")).unwrap();
    fs::create_dir(world.lane_box().join("to-lane.jsonl")).unwrap();
    let out = world.mail("claude", &["halt"], r#"{"tool_input":{"command":"ls"}}"#);
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: inbox=2");
    assert!(
        out.stderr.contains("lane-mail: mailbox-unsafe="),
        "{}",
        out.stderr
    );
}

#[test]
fn the_question_tool_is_refused_in_a_launched_lane_with_the_route_its_lead_runs() {
    let world = World::launched();
    let call = |extra: Value| {
        let mut payload = json!({"tool_name": "AskUserQuestion", "tool_input": {}});
        payload
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        payload.to_string()
    };
    let out = world.mail("claude", &["halt"], &call(json!({})));
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(
        out.first(),
        "lane-mail-check: question-tool=AskUserQuestion"
    );
    let (reader, root) = (
        lane_mail().display().to_string(),
        world.lane.display().to_string(),
    );
    assert!(
        out.stderr.ends_with(&format!(
            "then wait on the id the send prints:\n  {reader} ask --item {ITEM} --root {root} --file [PATH]\n  {reader} wait --item {ITEM} --root {root} --id [MSGID]\n"
        )),
        "{}",
        out.stderr
    );
    for tool in ["EnterPlanMode", "request_user_input", "question"] {
        let out = world.mail("claude", &["halt"], &call(json!({"tool_name": tool})));
        assert_eq!(
            out.first(),
            format!("lane-mail-check: question-tool={tool}")
        );
    }
    let out = world.mail(
        "claude",
        &["halt"],
        &call(json!({"agent_type": "reviewer"})),
    );
    assert_eq!(out.code, 2);
    assert!(
        out.stderr
            .contains("Stop, and report the question to the lead"),
        "{}",
        out.stderr
    );
    assert!(!out.stderr.contains(" ask --item "), "{}", out.stderr);
    let out = world.mail("claude", &["halt"], &call(json!({"tool_name": "Bash"})));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));

    // A session that is no launched lane asks its user as it always did.
    fs::remove_file(world.common().join("lane-mail").join(ITEM)).unwrap();
    let out = world.mail("claude", &["halt"], &call(json!({})));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
}

#[test]
fn an_idle_turn_end_is_held_once_then_told_to_the_overseer() {
    let world = World::launched();
    let out = world.mail("claude", &[], "{}");
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(
        out.after("unlisted"),
        format!("lane-mail-check: idle={ITEM}")
    );
    let (reader, root) = (
        lane_mail().display().to_string(),
        world.lane.display().to_string(),
    );
    assert!(
        out.stderr.contains(&format!(
            "continue the workflow:\n  {reader} inbox --item {ITEM} --root {root}\nSend a question"
        )),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr.ends_with(&format!(
            "Send changed work as a notice:\n  {reader} notice --item {ITEM} --root {root} --file [PATH]\nFor a wait that continues, update this lane status file and end the turn:\n  {root}/tmp/lane-status-{ITEM}.md\n"
        )),
        "{}",
        out.stderr
    );
    assert_eq!(world.sent_count(), "0 held\n");

    let out = world.mail("claude", &[], r#"{"stop_hook_active":true}"#);
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    assert_eq!(
        out.after("unlisted"),
        format!("lane-mail-check: idle-notice={ITEM}")
    );
    assert_eq!(world.sent_count(), "1\n");
    let sent = fs::read_to_string(world.lane_box().join("to-overseer.jsonl")).unwrap();
    assert!(
        sent.contains(&format!("lane-mail-check: lane-idle={ITEM}")),
        "{sent}"
    );

    // The told notice is the lane's last report: the next turn end is held.
    let out = world.mail("claude", &[], "{}");
    assert_eq!(
        out.after("unlisted"),
        format!("lane-mail-check: idle={ITEM}")
    );
    // A turn another hook continued is held as a fresh one.
    fs::write(world.lane_box().join("sent-count"), "1\n").unwrap();
    let out = world.mail("claude", &[], r#"{"stop_hook_active":true}"#);
    assert_eq!(
        out.after("unlisted"),
        format!("lane-mail-check: idle={ITEM}")
    );
}

fn plant_live_validation(worktree: &Path) -> PathBuf {
    let run = worktree.join("tmp/dev-validate-standing");
    fs::create_dir(&run).unwrap();
    fs::write(
        run.join("start"),
        format!("worktree={}\nstart=1\n", worktree.display()),
    )
    .unwrap();
    let pid = std::process::id();
    let agent_runtime::reading::Reading::Live(owner) = agent_runtime::process::identity(pid) else {
        panic!("the test process must have an identity");
    };
    fs::write(
        run.join("runner"),
        format!("runner=attached\npid={pid}\nstart={}\n", owner.start),
    )
    .unwrap();
    fs::write(run.join("job.err"), "").unwrap();
    run
}

#[test]
fn a_bound_codex_stop_holds_its_validation_until_the_run_ends() {
    let world = World::launched();
    world.bind(Some("lane"));
    let run = plant_live_validation(&world.lane);
    world.report("reported", "notice");
    for continued in [false, true, true] {
        let payload = of_session("lane", json!({"stop_hook_active": continued}));
        let out = world.mail("codex", &[], &payload);
        assert_eq!(out.code, 2, "{}", out.stderr);
        assert!(keyed(&out).contains(&format!("workflow-open=run-dir={}", run.display())));
    }
    let other = world.mail("codex", &[], &of_session("job", json!({})));
    assert_eq!(other.code, 0, "{}", other.stderr);
    fs::write(run.join("exit"), "guard-exit=0\n").unwrap();
    let out = world.mail(
        "codex",
        &[],
        &of_session("lane", json!({"stop_hook_active": true})),
    );
    assert_eq!(out.code, 0, "{}", out.stderr);
}

#[test]
fn a_bound_codex_stop_leaves_open_work_with_its_writer() {
    for (case, read_only) in [
        ("absent", false),
        ("empty", false),
        ("unreadable", false),
        ("holds bytes", true),
    ] {
        let mut world = World::new();
        let clone = world.lane.clone();
        let worktree = world.root.join("reader");
        git(
            &clone,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "reader",
                worktree.to_str().unwrap(),
            ],
        );
        world.mark(ITEM, &worktree);
        world.lane = worktree;
        world.mailbox(ITEM);
        world.bind(Some("lane"));
        let record = clone.join(".git/worktrees/reader/lane-read-only");
        match case {
            "absent" => {}
            "empty" => fs::write(&record, "").unwrap(),
            // A directory cannot be read as a record, even by a privileged runner.
            "unreadable" => fs::create_dir(&record).unwrap(),
            _ => fs::write(&record, format!("{}\n", world.lane.display())).unwrap(),
        }
        let reader = lane_mail();
        let state = world.lane.join("tmp");
        let stop = |continued| {
            world.turn_in(
                &clone,
                &world.hooks("codex"),
                &[],
                &of_session("lane", json!({"stop_hook_active": continued})),
                &[
                    ("LANE_MAIL_ITEM", ITEM),
                    ("LANE_MAIL_CLI", reader.to_str().unwrap()),
                    ("ORCH_STATE_DIR", state.to_str().unwrap()),
                ],
            )
        };
        let (head, _) = plant_restack(&world.lane, ITEM, "reader");
        world.report("restack", "notice");
        let restack = stop(false);
        let run = plant_live_validation(&world.lane);
        world.report("validation", "notice");
        let validation = stop(false);
        let workflow = |out: &Out| {
            out.stderr
                .lines()
                .find_map(|line| line.strip_prefix("lane-mail-check: workflow-open="))
                .map(str::to_owned)
        };
        let expected = if read_only {
            [(0, None), (0, None)]
        } else {
            [
                (
                    2,
                    Some(format!("landing-step=restack-before-push head={head}")),
                ),
                (2, Some(format!("run-dir={}", run.display()))),
            ]
        };
        assert_eq!(
            [
                (restack.code, workflow(&restack)),
                (validation.code, workflow(&validation))
            ],
            expected,
            "{case}"
        );
        if read_only {
            let idle = stop(false);
            assert_eq!(idle.code, 2, "{}", idle.stderr);
            assert!(keyed(&idle).contains(&format!("idle={ITEM}")));
            let continued = stop(true);
            assert_eq!(continued.code, 0, "{}", continued.stderr);
            let mail = fs::read_to_string(world.lane_box().join("to-overseer.jsonl")).unwrap();
            assert!(mail.contains(&format!("lane-idle={ITEM}")), "{mail}");
            assert!(
                !mail.contains("run-dir=") && !mail.contains("landing-step="),
                "{mail}"
            );
        }
    }
}

#[test]
fn a_bound_codex_stop_preserves_an_unreadable_work_read_and_a_standing_halt() {
    let world = World::launched();
    world.bind(Some("lane"));
    world.report("reported", "notice");
    let run = world.lane.join("tmp/dev-validate-unreadable");
    fs::create_dir(&run).unwrap();
    fs::write(run.join("start"), "start=1\n").unwrap();
    fs::write(run.join("command"), "wrong JSON\n").unwrap();
    let stop = || {
        world.mail(
            "codex",
            &[],
            &of_session("lane", json!({"stop_hook_active": true})),
        )
    };
    let held = stop();
    assert_eq!(held.code, 2, "{}", held.stderr);
    assert!(keyed(&held).contains("workflow-open=unreadable"));
    assert!(
        held.stderr.contains("command-identity") && held.stderr.contains(run.to_str().unwrap())
    );
    fs::write(run.join("exit"), "guard-exit=0\n").unwrap();
    let state = orch_runtime::state::item_path(&world.lane.join("tmp"), ITEM);
    fs::create_dir_all(state.parent().unwrap()).unwrap();
    fs::write(&state, "unreadable\n").unwrap();
    let held = stop();
    assert_eq!(held.code, 2, "{}", held.stderr);
    assert!(keyed(&held).contains("workflow-open=unreadable"));
    assert!(held.stderr.contains(state.to_str().unwrap()));
    world.direct("halt", "hold", true);
    fs::write(world.lane_box().join("to-lane.cursor"), "1\n").unwrap();
    let halted = stop();
    assert_eq!(halted.code, 0, "{}", halted.stderr);
}

#[test]
fn a_bound_codex_stop_holds_the_restack_and_an_idle_notice_names_the_remaining_round() {
    let world = World::launched();
    world.bind(Some("lane"));
    let (head, map) = plant_restack(&world.lane, ITEM, ITEM);
    let stop = |continued| {
        world.mail(
            "codex",
            &[],
            &of_session("lane", json!({"stop_hook_active": continued})),
        )
    };
    let out = stop(true);
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert!(keyed(&out).contains(&format!(
        "workflow-open=landing-step=restack-before-push head={head}"
    )));
    fs::remove_file(map).unwrap();
    let path = orch_runtime::state::item_path(&world.lane.join("tmp"), ITEM);
    let mut doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    doc["stages"] = json!([{"kind":"dev","round_id":"round-17","start":1}]);
    fs::write(path, doc.to_string()).unwrap();
    let out = stop(false);
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert!(keyed(&out).contains(&format!("idle={ITEM}")));
    let out = stop(true);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let mail = fs::read_to_string(world.lane_box().join("to-overseer.jsonl")).unwrap();
    let notice: Value = serde_json::from_str(mail.lines().last().unwrap()).unwrap();
    assert!(
        notice["text"]
            .as_str()
            .unwrap()
            .contains("round-id=round-17 stage=dev")
    );
}

#[test]
fn a_report_since_the_last_judged_turn_end_passes_it() {
    let world = World::launched();
    let stop = |world: &World| world.mail("claude", &[], "{}");
    assert_eq!(
        stop(&world).after("unlisted"),
        format!("lane-mail-check: idle={ITEM}")
    );
    world.report("n1", "notice");
    let out = stop(&world);
    assert_eq!(
        (out.code, keyed(&out).as_str()),
        (0, "lane-mail-check: account=unlisted"),
        "a notice sent"
    );
    assert_eq!(world.sent_count(), "1\n", "the hold clears");
    world.report("a1", "ask");
    assert_eq!((stop(&world).code, world.sent_count().as_str()), (0, "2\n"));
    world.report("x1", "answer");
    assert_eq!(stop(&world).code, 2, "an answer is no report");

    let status = world
        .lane
        .join("tmp")
        .join(format!("lane-status-{ITEM}.md"));
    fs::write(&status, "waiting on CI\n").unwrap();
    let out = stop(&world);
    assert_eq!(
        (out.code, keyed(&out).as_str()),
        (0, "lane-mail-check: account=unlisted"),
        "a status file update"
    );
    assert_eq!(stop(&world).code, 2, "the same state again");
    fs::write(&status, "waiting on CI\n").unwrap();
    assert_eq!(stop(&world).code, 0, "a rewrite of the same text");
    fs::remove_file(&status).unwrap();
    assert_eq!(stop(&world).code, 2, "a removed file is no report");

    world.direct("h1", "stop", true);
    let out = stop(&world);
    assert_eq!(
        out.first(),
        "lane-mail-check: unread=1",
        "the mail is held first"
    );
    let read = program(lane_mail())
        .args(["inbox", "--item", ITEM, "--root"])
        .arg(&world.lane)
        .output()
        .unwrap();
    assert!(read.status.success(), "{}", stderr(&read));
    let out = stop(&world);
    assert_eq!(
        (out.code, keyed(&out).as_str()),
        (0, "lane-mail-check: account=unlisted"),
        "a halt standing"
    );
    assert!(
        !world.sent_count().contains("held"),
        "{}",
        world.sent_count()
    );
    world.direct("d2", "go on", false);
    assert_eq!(stop(&world).first(), "lane-mail-check: unread=1");
    assert_eq!(
        stop(&world).after("unlisted"),
        format!("lane-mail-check: idle={ITEM}"),
        "a later directive lifts the halt"
    );
}

#[test]
fn a_continued_pi_turn_end_tells_the_overseer_instead_of_holding() {
    let world = World::launched();
    let out = world.mail("pi", &[], r#"{"stop_hook_active":true}"#);
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    assert_eq!(
        out.after("unmeasured"),
        format!("lane-mail-check: idle-notice={ITEM}")
    );
    assert_eq!(world.sent_count(), "1\n");
}

#[test]
fn a_record_or_listing_the_idle_judge_cannot_read_passes_the_turn_end_reported() {
    let world = World::launched();
    let record = world.lane_box().join("sent-count");
    for text in [
        "x\n",
        "1 held held\n",
        "01\n",
        "1 status=a/b held\n",
        "1 maybe\n",
    ] {
        fs::write(&record, text).unwrap();
        let out = world.mail("claude", &[], "{}");
        assert_eq!(
            (out.code, out.stdout.as_str()),
            (0, ""),
            "{text:?}: {}",
            out.stderr
        );
        assert_eq!(
            out.after("unlisted"),
            format!("lane-mail-check: idle-record={}", record.display()),
            "{text:?}"
        );
        assert_eq!(world.sent_count(), "0\n", "{text:?}: rewritten");
    }
    fs::remove_file(&record).unwrap();
    fs::create_dir(&record).unwrap();
    let out = world.mail("claude", &[], "{}");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let lines: Vec<&str> = out
        .stderr
        .lines()
        .filter(|l| l.starts_with("lane-mail-check: "))
        .collect();
    assert_eq!(
        lines,
        [
            "lane-mail-check: account=unlisted".to_owned(),
            format!("lane-mail-check: idle-record={}", record.display()),
            format!("lane-mail-check: idle-unrecorded={}", record.display())
        ]
    );
    assert!(
        out.stderr
            .ends_with("compares against the record it already holds:\n"),
        "left, never written over: {}",
        out.stderr
    );
    fs::remove_dir(&record).unwrap();

    let status = world
        .lane
        .join("tmp")
        .join(format!("lane-status-{ITEM}.md"));
    std::os::unix::fs::symlink(world.root.join("elsewhere"), &status).unwrap();
    let out = world.mail("claude", &[], "{}");
    assert_eq!(
        out.after("unlisted"),
        format!("lane-mail-check: idle-status={}", status.display())
    );
    assert!(
        out.stderr.contains("no symbolic link at the file itself"),
        "{}",
        out.stderr
    );
    assert_eq!(
        out.last(),
        format!("  {}", status.display()),
        "held on the mail alone"
    );
    fs::remove_file(&status).unwrap();

    fs::create_dir(world.lane_box().join("to-overseer.jsonl")).unwrap();
    let out = world.mail("claude", &[], "{}");
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    assert_eq!(out.after("unlisted"), "lane-mail-check: events=2");
    assert!(
        out.stderr.contains("lane-mail: mailbox-unsafe="),
        "{}",
        out.stderr
    );
}

#[test]
fn an_idle_notice_the_mailbox_or_the_record_cannot_take_is_reported_and_the_turn_ends() {
    let world = World::launched();
    let outbox = world.lane_box().join("to-overseer.jsonl");
    fs::write(&outbox, "").unwrap();
    fs::set_permissions(&outbox, fs::Permissions::from_mode(0o444)).unwrap();
    let out = world.mail("pi", &[], r#"{"stop_hook_active":true}"#);
    fs::set_permissions(&outbox, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    assert_eq!(
        out.after("unmeasured"),
        "lane-mail-check: idle-notice-unsent=2"
    );
    assert!(
        out.stderr.contains("lane-mail: write-failed="),
        "{}",
        out.stderr
    );
    assert_eq!(world.sent_count(), "", "nothing recorded");

    let dir = world.lane_box();
    let mode = fs::metadata(&dir).unwrap().permissions();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let out = world.mail("pi", &[], r#"{"stop_hook_active":true}"#);
    fs::set_permissions(&dir, mode).unwrap();
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    let lines: Vec<&str> = out
        .stderr
        .lines()
        .filter(|l| l.starts_with("lane-mail-check: "))
        .collect();
    assert_eq!(
        lines,
        [
            "lane-mail-check: account=unmeasured".to_owned(),
            format!(
                "lane-mail-check: idle-notice-unrecorded={}",
                dir.join("sent-count").display()
            ),
            format!("lane-mail-check: idle-notice={ITEM}"),
        ]
    );
    let sent = fs::read_to_string(&outbox).unwrap();
    assert!(sent.contains("lane-idle="), "the notice was sent: {sent}");
}

#[test]
fn a_hold_the_record_cannot_take_is_not_made() {
    let world = World::launched();
    let dir = world.lane_box();
    let mode = fs::metadata(&dir).unwrap().permissions();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let out = world.mail("claude", &[], "{}");
    fs::set_permissions(&dir, mode).unwrap();
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    assert_eq!(
        out.after("unlisted"),
        format!(
            "lane-mail-check: idle-hold-unrecorded={}",
            dir.join("sent-count").display()
        )
    );
}

// --- the handoff marks -----------------------------------------------------

/// The variables a row adds to the verb's environment.
type Env<'a> = &'a [(&'a str, &'a str)];

/// A Claude Code usage line as the session writes it, summing to `tokens`.
fn claude_usage(model: &str, tokens: u64) -> Value {
    json!({"type": "assistant", "message": {"model": model, "usage": {
        "input_tokens": 1, "cache_read_input_tokens": tokens - 8,
        "cache_creation_input_tokens": 0, "output_tokens": 7}}})
}

/// Claude's measured background `Agent` call and its launch result, the
/// result record stamped with `session` where one is named.
fn claude_launch(id: &str, session: Option<&str>) -> Vec<Value> {
    let call = format!("call-{id}");
    let mut result = json!({"type": "user", "toolUseResult": null, "message": {"role": "user",
        "content": [{"type": "tool_result", "tool_use_id": call,
            "content": format!("Async agent launched successfully. agentId: {id}"), "is_error": false}]}});
    if let Some(session) = session {
        result["sessionId"] = json!(session);
    }
    vec![
        json!({"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "tool_use", "id": call, "name": "Agent", "input": {"run_in_background": true}}]}}),
        result,
    ]
}

/// A task notification Claude Code appends to a tool call's result.
fn claude_notification(id: &str, status: &str) -> Vec<Value> {
    vec![
        json!({"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "tool_use", "id": format!("bash-{id}"), "name": "Bash", "input": {"command": "true"}}]}}),
        json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result",
            "tool_use_id": format!("bash-{id}"), "is_error": false,
            "content": format!("done\n<task-notification><task-id>{id}</task-id><status>{status}</status></task-notification>")}]}}),
    ]
}

impl World {
    /// A session file of `lines` under the scratch root.
    fn transcript(&self, name: &str, lines: &[Value]) -> PathBuf {
        let path = self.root.join(name);
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        fs::write(&path, text).unwrap();
        path
    }

    fn record(&self) -> Value {
        let path = self.mail_root().join(ITEM).join("context.json");
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }
}

#[test]
fn a_claude_turn_end_records_and_uses_the_sessions_declared_window() {
    let world = World::launched();
    let haiku = "claude-haiku-4-5";
    let declaration = "CLAUDE_CODE_MAX_CONTEXT_TOKENS";
    let unlisted = "lane-mail-check: account=unlisted";
    for (model, flag, limit, tokens, window, source, code, first) in [
        (
            haiku,
            ("DISABLE_COMPACT", "1"),
            "400,000",
            210_000,
            400_000,
            Some(declaration),
            0,
            unlisted,
        ),
        (
            haiku,
            ("DISABLE_COMPACT", " TrUe "),
            "400000",
            210_000,
            400_000,
            Some(declaration),
            0,
            unlisted,
        ),
        (
            "my-gateway-opus[1m]",
            ("DISABLE_COMPACT", "1"),
            "400000",
            320_001,
            400_000,
            Some(declaration),
            2,
            "lane-mail-check: context=320001",
        ),
        (
            haiku,
            ("DISABLE_AUTO_COMPACT", "1"),
            "400000",
            210_000,
            200_000,
            None,
            2,
            "lane-mail-check: context=210000",
        ),
    ] {
        let row = format!("{model} {flag:?} {limit:?} {tokens}");
        world.untold();
        let transcript = world.transcript("t.jsonl", &[claude_usage(model, tokens)]);
        let payload = json!({"session_id": "s1", "transcript_path": transcript}).to_string();
        let out = world.turn_in(
            &world.lane,
            &world.hooks("claude"),
            &[],
            &payload,
            &[
                flag,
                (declaration, limit),
                ("ORCH_HANDOFF_CONTEXT_PCT", "80"),
            ],
        );
        let record = world.record();
        assert_eq!(record["window"], window, "{row}");
        assert_eq!(record["model"], model, "{row}");
        assert_eq!(record["capacity_source"], json!(source), "{row}");
        assert_eq!(out.code, code, "{row}: {}", out.stderr);
        assert_eq!(out.first(), first, "{row}");
    }
}

/// The record a lane's turn end leaves, and the context mark judged on it:
/// a reading below the mark passes and is recorded; one strictly past the
/// share of the window, or at the token count the setting names, whichever
/// comes first, is held with the commands that record the handoff and told
/// that count; a share or a count out of its form is held on the setting.
#[test]
fn a_lane_turn_end_records_its_reading_and_is_held_past_the_context_mark() {
    let world = World::launched();
    let off = ("DISABLE_AUTO_COMPACT", "1");
    let cap = ("ORCH_HANDOFF_CONTEXT_TOKENS", "123457");
    // Below the context mark, the account mark reports the unlisted account.
    let told = "lane-mail-check: account=unlisted";
    let rows: &[(u64, Env, i32, &str)] = &[
        (1_000, &[off], 0, told),
        (180_000, &[off], 0, told),
        (180_001, &[off], 2, "lane-mail-check: context=180001"),
        (
            100_001,
            &[off, ("ORCH_HANDOFF_CONTEXT_PCT", "50")],
            2,
            "lane-mail-check: context=100001",
        ),
        (123_457, &[off, cap], 2, "lane-mail-check: context=123457"),
        (123_456, &[off, cap], 0, told),
        (150_000, &[off, cap], 2, "lane-mail-check: context=150000"),
        (1_000, &[], 0, told),
        (
            1_000,
            &[("ORCH_HANDOFF_CONTEXT_PCT", "101")],
            2,
            "lane-mail-check: setting-range=ORCH_HANDOFF_CONTEXT_PCT=101",
        ),
        (
            1_000,
            &[("ORCH_HANDOFF_CONTEXT_PCT", "0")],
            2,
            "lane-mail-check: setting-range=ORCH_HANDOFF_CONTEXT_PCT=0",
        ),
        (
            1_000,
            &[("ORCH_HANDOFF_CONTEXT_TOKENS", "65k")],
            2,
            "lane-mail-check: setting-range=ORCH_HANDOFF_CONTEXT_TOKENS=65k",
        ),
        (
            1_000,
            &[("ORCH_HANDOFF_CONTEXT_TOKENS", "0")],
            2,
            "lane-mail-check: setting-range=ORCH_HANDOFF_CONTEXT_TOKENS=0",
        ),
    ];
    for (tokens, env, code, first) in rows {
        let row = format!("{tokens} {env:?}");
        world.untold();
        let transcript = world.transcript("t.jsonl", &[claude_usage("claude-haiku-4-5", *tokens)]);
        let payload = json!({"session_id": "s1", "transcript_path": transcript}).to_string();
        let out = world.turn_in(&world.lane, &world.hooks("claude"), &[], &payload, env);
        assert_eq!(out.code, *code, "{row}: {}", out.stderr);
        assert_eq!(out.first(), *first, "{row}");
        // The refusal the session reads names the count it was judged at.
        if *code == 2 && env.contains(&cap) {
            assert!(
                out.stderr.contains("123457 tokens used"),
                "{row}: {}",
                out.stderr
            );
        }
        if out.first().starts_with("lane-mail-check: setting-range") {
            continue;
        }
        let record = world.record();
        assert_eq!(record["tokens"], json!(tokens), "{row}");
        assert_eq!(record["session_id"], json!("s1"), "{row}");
        assert_eq!(record["window"], 200_000, "{row}");
    }
    // A record that cannot be written is reported and the reading still
    // judged; an install naming no harness reads no context and says so.
    let transcript = world.transcript("t.jsonl", &[claude_usage("claude-haiku-5-5", 1_000)]);
    let payload = json!({"session_id": "s1", "transcript_path": transcript}).to_string();
    let record = world.mail_root().join(ITEM).join("context.json");
    fs::remove_file(&record).unwrap();
    fs::create_dir_all(record.join("held")).unwrap();
    let out = world.turn_in(&world.lane, &world.hooks("claude"), &[], &payload, &[off]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        out.first(),
        format!("lane-mail-check: context-unrecorded={}", record.display())
    );
    fs::remove_dir_all(&record).unwrap();
    let unlisted = world.root.join("install").join("hooks");
    let out = world.turn_in(&world.lane, &unlisted, &[], &payload, &[off]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        out.first(),
        format!("lane-mail-check: harness-unlisted={}", unlisted.display())
    );
    assert!(!record.exists());
    // The refusal names the commands that record the handoff, the state
    // file's directory and the item's init on its branch, and the attached
    // agents the Stop payload's registry still names out. A session runs the
    // two commands as printed: each succeeds against the real runtime, and
    // the record they write ends the refusal.
    let transcript = world.transcript("t.jsonl", &[claude_usage("claude-haiku-5-5", 650_000)]);
    let payload = json!({"session_id": "s1", "transcript_path": transcript,
        "background_tasks": [{"type": "subagent", "id": "a1", "status": "running"},
            {"type": "shell", "id": "b1", "status": "running"}]})
    .to_string();
    world.untold();
    let out = world.turn("claude", &[], &payload);
    assert_eq!(out.code, 2, "{}", out.stderr);
    let state_dir = world.lane.join("tmp");
    assert!(
        out.stderr
            .contains("lane-mail-check: attached-agent=a1 status=running output=unknown"),
        "{}",
        out.stderr
    );
    assert!(!out.stderr.contains("attached-agent=b1"), "{}", out.stderr);
    assert!(!out.stderr.contains("agents=unknown"), "{}", out.stderr);
    let runtime = world.lane.join(".agents/skills/orch/scripts/orch-runtime");
    let printed = |tail: &str| {
        let head = format!(
            "  {} --state-dir {} {tail}",
            runtime.display(),
            state_dir.display()
        );
        out.stderr
            .lines()
            .find(|line| line.starts_with(&head))
            .unwrap_or_else(|| panic!("no `{tail}` command: {}", out.stderr))
            .to_owned()
    };
    let init = printed("state init ");
    assert!(
        init.ends_with(&format!(" --item {ITEM} --branch {ITEM}")),
        "{init}"
    );
    let record = printed("op ");
    let request: Value = serde_json::from_str(
        record
            .split_once(" --request-json '")
            .map(|(_, word)| word.trim_end_matches('\''))
            .unwrap_or_else(|| panic!("no request: {record}")),
    )
    .unwrap();
    assert_eq!(request["context"]["decision"]["tokens"], json!(650_000));
    assert_eq!(request["context"]["decision"]["cap_mark"], json!(650_000));
    assert_eq!(request["context"]["source"]["session_id"], json!("s1"));
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(binary(), &runtime).unwrap();
    for line in [&init, &record] {
        let ran = program("/bin/sh")
            .args(["-c", line])
            .current_dir(&world.lane)
            .env("HOME", &world.home)
            .env("PATH", tool_path(&[]))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(ran.status.success(), "{line}: {}", stderr(&ran));
    }
    let state = orch_runtime::state::item_path(&state_dir, ITEM);
    let state: Value = serde_json::from_str(&fs::read_to_string(state).unwrap()).unwrap();
    assert_eq!(state["branch"], ITEM, "{state}");
    assert_eq!(state["handoff"]["context"], request["context"], "{state}");
    let out = world.turn("claude", &[], &payload);
    assert_eq!((out.code, out.stderr.as_str()), (0, ""), "{}", out.stderr);
}

/// A lane whose handoff record stands is handing itself off and is never
/// held, whatever its reading; a transcript named and unreadable is held,
/// and a usage line the adapter cannot read is reported and passed.
#[test]
fn a_standing_handoff_passes_and_an_unreadable_transcript_is_held() {
    let world = World::launched();
    let past = world.transcript("t.jsonl", &[claude_usage("m", 650_000)]);
    let state = support::item_record(&world.lane.join("tmp"), ITEM);
    fs::write(&state, json!({"handoff": {"remaining": ["x"]}}).to_string()).unwrap();
    let payload = json!({"transcript_path": past}).to_string();
    let out = world.turn("claude", &[], &payload);
    assert_eq!((out.code, out.stderr.as_str()), (0, ""), "{}", out.stderr);
    // A state file that cannot be read passes a turn end with the gap named
    // and refuses an attached launch on that input.
    fs::write(&state, "not json").unwrap();
    let out = world.turn("claude", &[], &payload);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        out.first(),
        format!("lane-mail-check: handoff-unreadable={}", state.display())
    );
    let launch = json!({"transcript_path": past, "tool_name": "Agent"}).to_string();
    let out = world.turn("claude", &["halt"], &launch);
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: agent-input=unreadable");
    assert!(
        out.stderr
            .contains("\nlane-mail-check: detached-route=orch-job-runner\n"),
        "{}",
        out.stderr
    );
    fs::remove_file(&state).unwrap();

    let missing = world.root.join("missing.jsonl");
    let payload = json!({"transcript_path": missing}).to_string();
    let out = world.turn("claude", &[], &payload);
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: transcript=unreadable");

    let unread = world.transcript(
        "u.jsonl",
        &[json!({"type": "assistant", "message": {"model": "m", "usage": {"other": 1}}})],
    );
    let payload = json!({"transcript_path": unread}).to_string();
    let out = world.turn("claude", &[], &payload);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        out.first(),
        format!("lane-mail-check: usage-unread={}", unread.display())
    );
}

/// An attached launch below both marks passes; at the context mark it is
/// refused with the handoff; past the mark less the reserve it is refused
/// while an agent the lead launched is out and passes once a record proves
/// that agent ended. A reserve out of its form is held on the setting.
#[test]
fn an_attached_launch_keeps_the_reserve_only_while_an_agent_may_be_out() {
    let world = World::launched();
    let off = ("DISABLE_AUTO_COMPACT", "1");
    let launched = claude_launch("a1", None);
    let ended: Vec<Value> = launched
        .iter()
        .cloned()
        .chain(claude_notification("a1", "completed"))
        .collect();
    let none: Vec<Value> = Vec::new();
    // The window 200000: 180000 plain, 150000 less the sixth kept unset.
    let rows: &[(u64, &[Value], Env, i32, &str)] = &[
        (20_000, &launched, &[off], 0, ""),
        (149_999, &launched, &[off], 0, ""),
        (150_000, &none, &[off], 0, ""),
        (
            150_000,
            &launched,
            &[off],
            2,
            "lane-mail-check: agent-reserve=Agent tokens=150000 reserve=30000",
        ),
        (150_000, &ended, &[off], 0, ""),
        (
            150_000,
            &launched,
            &[off, ("ORCH_HANDOFF_AGENT_RESERVE_TOKENS", "0")],
            0,
            "",
        ),
        (
            30_000,
            &launched,
            &[off, ("ORCH_HANDOFF_AGENT_RESERVE_TOKENS", "1e5")],
            2,
            "lane-mail-check: setting-range=ORCH_HANDOFF_AGENT_RESERVE_TOKENS=1e5",
        ),
        (
            180_001,
            &none,
            &[off],
            2,
            "lane-mail-check: agent-launch=Agent tokens=180001",
        ),
        (
            20_000,
            &launched,
            &[off, ("ORCH_HANDOFF_AGENT_RESERVE_TOKENS", "400000")],
            2,
            "lane-mail-check: agent-reserve=Agent tokens=20000 reserve=400000",
        ),
        (1_000, &none, &[], 0, ""),
    ];
    for (tokens, agents, env, code, first) in rows {
        let row = format!("{tokens} {} {env:?}", agents.len());
        let mut lines = agents.to_vec();
        lines.push(claude_usage("claude-haiku-4-5", *tokens));
        let transcript = world.transcript("t.jsonl", &lines);
        let payload = json!({"session_id": "s1", "transcript_path": transcript,
            "tool_name": "Agent", "tool_input": {}})
        .to_string();
        let out = world.turn_in(
            &world.lane,
            &world.hooks("claude"),
            &["halt"],
            &payload,
            env,
        );
        assert_eq!(out.code, *code, "{row}: {}", out.stderr);
        assert_eq!(out.first(), *first, "{row}");
        if first.contains("agent-reserve") {
            assert!(
                out.stderr
                    .contains("lane-mail-check: attached-agent=a1 status=running output=unknown"),
                "{row}: {}",
                out.stderr
            );
            assert!(
                !out.stderr.contains("record-handoff"),
                "{row}: {}",
                out.stderr
            );
        }
    }
    let other = world.transcript("t.jsonl", &[claude_usage("m", 1_000)]);
    let payload = json!({"transcript_path": other, "tool_name": "Read"}).to_string();
    let out = world.turn("claude", &["halt"], &payload);
    assert_eq!((out.code, out.stderr.as_str()), (0, ""), "no launch tool");
    // A launch with no reading to judge is refused on the gap that left it.
    let empty = world.transcript("e.jsonl", &[]);
    for (payload, gap) in [
        (json!({"tool_name": "Agent"}), "transcript-unnamed"),
        (
            json!({"tool_name": "Agent", "transcript_path": empty}),
            "usage-absent",
        ),
    ] {
        let out = world.turn("claude", &["halt"], &payload.to_string());
        assert_eq!(out.code, 2, "{gap}: {}", out.stderr);
        assert_eq!(out.first(), format!("lane-mail-check: agent-input={gap}"));
    }
}

/// A Pi lane's reading takes a window only where Pi's settings turn its
/// compaction off: the one the payload names, else the one its own record
/// holds for the same session and model. Settings that cannot be read are
/// reported and judged as compaction on.
#[test]
fn a_pi_reading_takes_its_window_from_the_payload_or_its_own_record() {
    let world = World::launched();
    let hooks = world.root.join("install").join(".pi/kendex/hooks");
    let agent = world.root.join("pi-agent");
    fs::create_dir_all(&agent).unwrap();
    let pi = |tokens: u64| {
        json!({"type": "message", "message": {"role": "assistant", "model": "m", "provider": "p",
            "usage": {"input": 1, "output": 7, "cacheRead": tokens - 8, "cacheWrite": 0}}})
    };
    let transcript = world.transcript("pi.jsonl", &[pi(950)]);
    let record = world.mail_root().join(ITEM).join("context.json");
    let dir = agent.display().to_string();
    let env = [("PI_CODING_AGENT_DIR", dir.as_str())];
    let held = json!({"harness": "pi", "model": "p/m", "tokens": 1, "window": 1000,
        "session_id": "s1", "pane_key": null, "gap": null, "at": "2026-11-11T00:00:00Z"})
    .to_string();
    let rows: &[(&str, Option<Value>, bool, i32, &str)] = &[
        (
            r#"{"compaction":{"enabled":false}}"#,
            None,
            true,
            2,
            "lane-mail-check: context=950",
        ),
        (
            r#"{"compaction":{"enabled":false}}"#,
            Some(json!(2000)),
            true,
            0,
            "lane-mail-check: account=unmeasured",
        ),
        // A window named in a shape this install does not take is said and
        // left unread, never replaced by the record's: the record's window
        // would put this reading at its mark.
        (
            r#"{"compaction":{"enabled":false}}"#,
            Some(json!({"used_percentage": 4.5})),
            true,
            0,
            "lane-mail-check: payload=window-unsupported",
        ),
        (
            r#"{"compaction":{"enabled":false}}"#,
            None,
            false,
            0,
            "lane-mail-check: window-unread=p/m",
        ),
        ("{}", None, true, 0, "lane-mail-check: window-unread=p/m"),
        (
            "not json",
            None,
            true,
            0,
            "lane-mail-check: compaction-unread=pi",
        ),
    ];
    for (settings, window, recorded, code, first) in rows {
        let row = format!("{settings} {window:?} {recorded}");
        world.untold();
        fs::write(agent.join("settings.json"), settings).unwrap();
        if *recorded {
            fs::write(&record, &held).unwrap();
        } else {
            let _ = fs::remove_file(&record);
        }
        let mut payload = json!({"session_id": "s1", "transcript_path": transcript});
        if let Some(window) = window {
            payload["context_window"] = json!(window);
        }
        let out = world.turn_in(&world.lane, &hooks, &[], &payload.to_string(), &env);
        assert_eq!(out.code, *code, "{row}: {}", out.stderr);
        assert_eq!(out.first(), *first, "{row}");
    }
    // Neither the payload nor the record names a window: Pi's own registry
    // is read through the `node` and the `pi` first on the turn end's PATH,
    // the window it names is recorded, and a registry that names none
    // leaves the window unread.
    fs::write(
        agent.join("settings.json"),
        r#"{"compaction":{"enabled":false}}"#,
    )
    .unwrap();
    let payload = json!({"session_id": "s1", "transcript_path": transcript}).to_string();
    let rows: &[(&str, i32, &str, Value)] = &[
        ("echo 1000", 2, "lane-mail-check: context=950", json!(1000)),
        ("true", 0, "lane-mail-check: window-unread=p/m", json!(null)),
    ];
    for (answer, code, first, window) in rows {
        world.untold();
        let _ = fs::remove_file(&record);
        world.pi_registry(&agent, answer);
        let out = world.turn_in(&world.lane, &hooks, &[], &payload, &env);
        assert_eq!(out.code, *code, "{answer}: {}", out.stderr);
        assert_eq!(out.first(), *first, "{answer}");
        assert_eq!(world.record()["window"], *window, "{answer}");
    }
}

/// A managed Codex controller keeps the window in its rollout and judges
/// it alongside the compaction limit its settings establish.
#[test]
fn a_codex_controller_hands_over_at_the_earliest_context_mark() {
    let rows = [
        (
            474_305,
            475_000,
            None,
            "body_after_prefix",
            false,
            427_500,
            "window-percent",
            true,
        ),
        (
            427_499,
            475_000,
            None,
            "body_after_prefix",
            false,
            427_500,
            "window-percent",
            false,
        ),
        (
            427_500,
            475_000,
            None,
            "body_after_prefix",
            false,
            427_500,
            "window-percent",
            true,
        ),
        (
            427_500,
            475_000,
            None,
            "body_after_prefix",
            true,
            427_500,
            "window-percent",
            true,
        ),
        (
            409_999,
            475_000,
            Some((410_000, Some(410_000))),
            "body_after_prefix",
            false,
            410_000,
            "compaction-limit",
            false,
        ),
        (
            410_000,
            475_000,
            Some((410_000, Some(410_000))),
            "body_after_prefix",
            false,
            410_000,
            "compaction-limit",
            true,
        ),
        (
            427_500,
            475_000,
            Some((450_000, Some(450_000))),
            "body_after_prefix",
            false,
            427_500,
            "window-percent",
            true,
        ),
        (
            650_000,
            1_000_000,
            Some((800_000, Some(800_000))),
            "body_after_prefix",
            false,
            650_000,
            "token-cap",
            true,
        ),
        (
            410_000,
            475_000,
            Some((410_000, Some(410_000))),
            "total",
            false,
            410_000,
            "compaction-limit",
            true,
        ),
        (
            427_500,
            475_000,
            Some((427_500, Some(427_500))),
            "total",
            false,
            427_500,
            "window-percent",
            true,
        ),
        (
            427_500,
            475_000,
            Some((427_501, None)),
            "total",
            false,
            427_500,
            "window-percent",
            true,
        ),
    ];
    let pane = "%3";
    let session = "native-1";
    for (tokens, window, limit, scope, unread, mark, source, reached) in rows {
        let world = TurnWorld::new();
        let account = world.root.join("accounts/codex-1");
        let sessions = account.join("sessions/2026/12/10");
        fs::create_dir_all(&sessions).unwrap();
        let config = account.join("config.toml");
        if let Some((configured, _)) = limit.filter(|_| scope != "total") {
            fs::write(
                &config,
                format!(
                    "model_auto_compact_token_limit = {configured}\n\
                     model_auto_compact_token_limit_scope = \"{scope}\"\n\
                     model_post_turn_compact_threshold_percent = 0\n"
                ),
            )
            .unwrap();
        }
        if unread {
            fs::create_dir(&config).unwrap();
        }
        let transcript = sessions.join(format!("rollout-2026-12-10-{session}.jsonl"));
        let context = json!({"type": "turn_context", "payload": {"model": "gpt-6"}});
        let count = |tokens, window| {
            json!({"type": "event_msg", "payload": {"type": "token_count", "info": {
                "last_token_usage": {"total_tokens": tokens}, "model_context_window": window
            }}})
        };
        fs::write(
            &transcript,
            format!(
                "{context}\n{}\n{}\n",
                count(1_000, 258_400),
                count(tokens, window)
            ),
        )
        .unwrap();
        let mut member = world.controller(pane, "codex", &account, session);
        member["seat"] = json!("jarvis");
        world.plant_fleet(member);
        let mut env = world.on_pane(pane);
        env.extend([
            ("CODEX_HOME".to_owned(), account.display().to_string()),
            (
                "ORCH_HANDOFF_CONTEXT_TOKENS".to_owned(),
                "650000".to_owned(),
            ),
            ("ORCH_HANDOFF_CONTEXT_PCT".to_owned(), "90".to_owned()),
        ]);
        if let Some((configured, _)) = limit.filter(|_| scope == "total") {
            env.push((
                "ORCH_COMPACTION_OVERRIDES".to_owned(),
                json!({"harness": "codex", "settings": {
                    "model_auto_compact_token_limit": configured.to_string(),
                    "model_auto_compact_token_limit_scope": scope,
                    "model_post_turn_compact_threshold_percent": "0",
                }})
                .to_string(),
            ));
        }
        let payload = json!({"session_id": session, "transcript_path": transcript});
        let out = world.turn(&world.checkout, "codex", &[], &payload.to_string(), &env);
        let record = fs::read(world.checkout.join("tmp/lane-mail/overseer/context.json")).unwrap();
        let record: Value = serde_json::from_slice(&record).unwrap();
        let row = format!("{tokens}/{window} with {scope} limit {limit:?}, unread {unread}");
        assert_eq!(record["tokens"], tokens, "{row}");
        assert_eq!(record["window"], window, "{row}");
        assert_eq!(record["used_pct"], tokens * 100 / window, "{row}");
        assert!(
            record["capacity_source"]
                .as_str()
                .is_some_and(|s| s.contains("token_count")),
            "{row}: {record}"
        );
        assert_eq!(
            record["compaction_limit"],
            json!(limit.and_then(|(_, expected)| expected)),
            "{row}"
        );
        assert_eq!(record["context_mark_tokens"], mark, "{row}");
        assert_eq!(record["context_mark_source"], source, "{row}");
        assert_eq!(
            out.code,
            if reached { 2 } else { 0 },
            "{row}: {}",
            out.stderr
        );
        assert_eq!(
            out.stderr.contains("compaction-unread=codex"),
            unread,
            "{row}"
        );
        assert_eq!(
            out.stderr.contains("jarvis-session succeed"),
            reached,
            "{row}"
        );
    }
}

impl World {
    /// The registry read passes Pi's path, provider and model ID to `node`
    /// under the named Pi user directory in offline mode. The stand-in
    /// accepts that call and prints the window as one whole number or nothing.
    fn pi_registry(&self, agent: &Path, answer: &str) {
        let pi = self.stand_ins().join("pi");
        let node = format!(
            "#!/bin/sh\nfor a; do p3=$p2; p2=$p1; p1=$a; done\n[ \"$p3\" = '{}' ] && [ \"$p2\" = p ] && [ \"$p1\" = m ] && [ \"$PI_OFFLINE\" = 1 ] && [ \"$PI_CODING_AGENT_DIR\" = '{}' ] || exit 4\n{answer}\n",
            pi.display(),
            agent.display()
        );
        write_executable(&self.stand_ins().join("node"), node);
    }
}

/// A helper last put out by a record of another session than the one the
/// payload names is no helper this session can wait for: it keeps the
/// reserve, and the refusal names the handoff instead of a wait.
#[test]
fn a_helper_from_another_session_keeps_the_reserve_unobserved() {
    let world = World::launched();
    let env = [("DISABLE_AUTO_COMPACT", "1")];
    for (launched_in, first) in [
        (
            "s1",
            "lane-mail-check: agent-reserve=Agent tokens=160000 reserve=30000",
        ),
        (
            "s0",
            "lane-mail-check: agent-unobserved=Agent tokens=160000 reserve=30000",
        ),
    ] {
        let mut lines = claude_launch("a1", Some(launched_in));
        lines.push(claude_usage("claude-haiku-4-5", 160_000));
        let transcript = world.transcript("t.jsonl", &lines);
        let payload =
            json!({"session_id": "s1", "transcript_path": transcript, "tool_name": "Agent"})
                .to_string();
        let out = world.turn_in(
            &world.lane,
            &world.hooks("claude"),
            &["halt"],
            &payload,
            &env,
        );
        assert_eq!(out.code, 2, "{launched_in}: {}", out.stderr);
        assert_eq!(out.first(), first, "{launched_in}");
        let names_handoff = out
            .stderr
            .contains(&format!(" op --item {ITEM} --request-json '"));
        assert_eq!(names_handoff, launched_in == "s0", "{}", out.stderr);
    }
}

/// Codex's rollout: a spawned or resumed agent keeps its reserve until a
/// full listing or its automatic completion event reads it returned.
#[test]
fn a_codex_launch_keeps_the_reserve_until_a_listing_or_event_reads_the_agent_returned() {
    let world = World::launched();
    let overrides = json!({"harness": "codex", "settings": {
        "model_auto_compact_token_limit": "1000000",
        "model_auto_compact_token_limit_scope": "body_after_prefix",
        "model_post_turn_compact_threshold_percent": "0"}})
    .to_string();
    let env = [("ORCH_COMPACTION_OVERRIDES", overrides.as_str())];
    let item = |kind: &str, fields: Value| {
        let mut payload = fields;
        payload["type"] = json!(kind);
        json!({"type": "response_item", "payload": payload})
    };
    let spawned = vec![
        json!({"type": "turn_context", "payload": {"model": "gpt-5"}}),
        item(
            "function_call",
            json!({"name": "spawn_agent", "call_id": "c1", "arguments": "{}"}),
        ),
        item(
            "function_call_output",
            json!({"call_id": "c1", "output": "{\"task_name\":\"/root/runtime\"}"}),
        ),
    ];
    let listed: Vec<Value> = spawned
        .iter()
        .cloned()
        .chain([
            item("function_call", json!({"name": "list_agents", "call_id": "c2", "arguments": "{}"})),
            item(
                "function_call_output",
                json!({"call_id": "c2", "output": "{\"agents\":[{\"agent_name\":\"/root/runtime\",\"agent_status\":\"completed\"}]}"}),
            ),
        ])
        .collect();
    let completed: Vec<Value> = spawned
        .iter()
        .cloned()
        .chain([serde_json::from_str(r#"{"timestamp":"2026-10-18T11:35:46.698Z","ordinal":181,"type":"event_msg","payload":{"type":"item_completed","thread_id":"01a14ec9-b8b8-7823-8c1c-f937e13b0adf","turn_id":"01a14ec9-b976-7643-a76c-3d1d8af8ba7c","item":{"type":"SubAgentActivity","model":null,"reasoning_effort":null,"id":"subagent-completed-01a14eca-ec30-7af3-baf7-b715e459bfac","kind":"completed","agent_thread_id":"01a14eca-ec0a-7e52-8b43-a4674ef4d38e","agent_path":"/root/runtime"},"started_at_ms":1792323346698,"completed_at_ms":1792323346698}}"#).unwrap()])
        .collect();
    let resumed: Vec<Value> = completed
        .iter()
        .cloned()
        .chain([
            item("function_call", json!({"name": "followup_task", "call_id": "c3", "arguments": "{\"target\":\"/root/runtime\",\"message\":\"Review again.\"}"})),
            item("function_call_output", json!({"call_id": "c3", "output": ""})),
        ])
        .collect();
    let returned: Vec<Value> = resumed
        .iter()
        .cloned()
        .chain([serde_json::from_str(r#"{"timestamp":"2026-10-18T11:36:14.744Z","ordinal":220,"type":"event_msg","payload":{"type":"item_completed","thread_id":"01a14ec9-b8b8-7823-8c1c-f937e13b0adf","turn_id":"01a14ec9-b976-7643-a76c-3d1d8af8ba7c","item":{"type":"SubAgentActivity","model":null,"reasoning_effort":null,"id":"subagent-completed-01a14ecc-0742-7171-8e53-c1a5a8109860","kind":"completed","agent_thread_id":"01a14eca-ec0a-7e52-8b43-a4674ef4d38e","agent_path":"/root/runtime"},"started_at_ms":1792323374744,"completed_at_ms":1792323374744}}"#).unwrap()])
        .collect();
    let count = json!({"type": "event_msg", "payload": {"type": "token_count", "info": {
        "last_token_usage": {"total_tokens": 510_000}, "model_context_window": 1_000_000}}});
    for (name, lines, code) in [
        ("spawned", spawned, 2),
        ("listed", listed, 0),
        ("completed", completed, 0),
        ("resumed", resumed, 2),
        ("returned", returned, 0),
    ] {
        let mut lines = lines;
        lines.push(count.clone());
        let transcript = world.transcript("r.jsonl", &lines);
        let payload = json!({"session_id": "s1", "transcript_path": transcript,
            "tool_name": "spawn_agent", "tool_use_id": "c9"})
        .to_string();
        let out = world.turn_in(
            &world.lane,
            &world.hooks("codex"),
            &["halt"],
            &payload,
            &env,
        );
        assert_eq!(out.code, code, "{name}: {}", out.stderr);
        if code == 2 {
            assert_eq!(
                out.first(),
                "lane-mail-check: agent-reserve=spawn_agent tokens=510000 reserve=150000"
            );
            assert!(out.stderr.contains("Call list_agents"), "{}", out.stderr);
            assert!(
                out.stderr.contains(
                    "lane-mail-check: attached-agent=/root/runtime status=running output=unknown"
                ),
                "{}",
                out.stderr
            );
        }
    }
}

// --- the Copilot readings ----------------------------------------------------

impl World {
    /// The account directory a Copilot lane runs on, as `COPILOT_HOME`.
    fn copilot_home(&self) -> PathBuf {
        self.root.join("copilot-account")
    }

    /// A status-line record for `s1` written by the shipped
    /// `copilot-statusline` from the object the CLI hands it: `tokens` of a
    /// `window`, `transcript` bound where named, `allow_all` where named.
    fn status_line(
        &self,
        tokens: u64,
        window: u64,
        transcript: Option<&Path>,
        allow_all: Option<bool>,
    ) {
        let mut status = json!({"session_id": "s1", "model": {"id": "claude-opus-5"},
            "context_window": {"current_context_tokens": tokens, "context_window_size": window}});
        if let Some(transcript) = transcript {
            status["transcript_path"] = json!(transcript);
        }
        if let Some(allow_all) = allow_all {
            status["allow_all_enabled"] = json!(allow_all);
        }
        let scripts = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../scripts");
        let out = program("bash")
            .args(["-c", r#"printf '%s' "$2" | "$1/copilot-statusline""#, "_"])
            .arg(scripts)
            .arg(status.to_string())
            .env("COPILOT_HOME", self.copilot_home())
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
    }

    /// The folder Copilot keeps `s1` in under the account's store, which its
    /// status line names as the session's transcript.
    fn copilot_folder(&self) -> PathBuf {
        self.copilot_home().join("session-state/s1")
    }

    /// The transcript Copilot writes for `s1` under the account's store.
    fn copilot_transcript(&self) -> PathBuf {
        self.copilot_folder().join("events.jsonl")
    }

    /// The CLI's own record of `s1` under the account's store: the first
    /// `rows` rows of agent-runtime's Copilot record fixture.
    fn session_record(&self, rows: usize) {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../agent-runtime/tests/rust/fixtures/copilot-events.jsonl");
        let text: String = fs::read_to_string(fixture)
            .unwrap()
            .lines()
            .take(rows)
            .map(|line| format!("{line}\n"))
            .collect();
        let folder = self.copilot_folder();
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("workspace.yaml"), "id: s1\n").unwrap();
        fs::write(folder.join("events.jsonl"), text).unwrap();
    }

    /// The status-line record's own file.
    fn status_record(&self) -> PathBuf {
        self.copilot_home().join("lane-status").join("s1.json")
    }

    /// A reading recorded in the lane's mailbox as the usage arm records the
    /// extension's: `capacity` the share it compacts at, for `session`,
    /// under `source`.
    fn extension_reading(&self, tokens: Option<u64>, capacity: u64, session: &str, source: &str) {
        let gap = if tokens.is_none() {
            json!("pane-unrecorded")
        } else {
            Value::Null
        };
        let record = json!({"harness": "copilot", "model": null, "tokens": tokens,
            "window": capacity, "capacity_source": source, "session_id": session,
            "pane_key": null, "gap": gap, "at": "2026-11-11T00:00:00Z"});
        fs::write(
            self.mail_root().join(ITEM).join("context.json"),
            record.to_string(),
        )
        .unwrap();
    }

    /// A Copilot lead's turn end of `s1`, its transcript under the account's
    /// store, with `env` added to the account's `COPILOT_HOME`: each call
    /// the session's first turn end at a handoff mark.
    fn copilot_stop(&self, env: Env) -> Out {
        self.untold();
        self.copilot_stop_again(env)
    }

    /// [`World::copilot_stop`] of a session already told at any mark it
    /// was held at.
    fn copilot_stop_again(&self, env: Env) -> Out {
        let transcript = self.copilot_transcript();
        let payload =
            json!({"sessionId": "s1", "transcriptPath": transcript, "timestamp": 1}).to_string();
        let home = self.copilot_home().display().to_string();
        let mut env = env.to_vec();
        env.push(("COPILOT_HOME", home.as_str()));
        self.turn_in(&self.lane, &self.hooks("copilot"), &[], &payload, &env)
    }
}

const EXTENSION: &str = "80% of tokenLimit, Copilot's backgroundCompactionThreshold default";

/// The keyed lines of an answer's stderr.
fn keyed(out: &Out) -> String {
    out.stderr
        .lines()
        .filter(|l| l.starts_with("lane-mail-check: "))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A status-line row: the record's tokens and window, the transcript it is
/// bound to and its allow-all report, the variables the turn end runs
/// with, its first line and its decision.
type StatusRow<'a> = (u64, u64, &'a Path, Option<bool>, Env<'a>, &'a str, &'a str);

/// A Copilot lane with no extension reading is read from its fresh
/// status-line record, judged on the share of its window Copilot compacts
/// at and recorded; a record of another transcript, a stale one or none,
/// with no figure in the session's own record, is said under the word of a
/// session no source measures, recorded as the lane's gap, and passes; a
/// policy that took the granted allow-all mode is reported beside the
/// judgement.
#[test]
fn a_copilot_lane_with_no_extension_reading_is_judged_on_its_status_line_record() {
    let world = World::launched();
    let gap = |out: &Out, reason: &str, row: &str| {
        assert_eq!(
            keyed(out),
            "lane-mail-check: context-unmeasurable=s1\nlane-mail-check: account=unmeasured",
            "{row}"
        );
        assert!(
            out.stderr.contains(&format!("\n{reason}\n")),
            "{row}: {}",
            out.stderr
        );
        let record = world.record();
        assert_eq!(
            [&record["tokens"], &record["gap"], &record["session_id"]],
            [&Value::Null, &json!("context-unmeasurable"), &json!("s1")],
            "{row}"
        );
    };
    let out = world.copilot_stop(&[]);
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    gap(&out, "missing", "none");
    let folder = world.copilot_folder();
    let other = world.root.join("session-state/s2");
    let grant: Env = &[("COPILOT_ALLOW_ALL", "true")];
    let policy = "lane-mail-check: stop-cause=allow-all-blocked-by-policy";
    // Below the mark the account mark is told, which nothing here measures.
    let told = "lane-mail-check: account=unmeasured";
    let rows: &[StatusRow] = &[
        (100_000, 1_000_000, &folder, None, &[], told, ""),
        (
            650_000,
            1_000_000,
            &folder,
            None,
            &[],
            "lane-mail-check: context=650000",
            "block",
        ),
        (
            150_000,
            200_000,
            &folder,
            None,
            &[],
            "lane-mail-check: context=150000",
            "block",
        ),
        (140_000, 200_000, &folder, None, &[], told, ""),
        (
            100_000,
            1_000_000,
            &other,
            None,
            &[],
            "wrong-transcript",
            "",
        ),
        (100_000, 1_000_000, &folder, Some(false), grant, policy, ""),
        (100_000, 1_000_000, &folder, Some(false), &[], told, ""),
    ];
    for (tokens, window, bound, allow_all, env, first, decision) in rows {
        let row = format!("{tokens} {window} {bound:?} {allow_all:?} {env:?}");
        world.status_line(*tokens, *window, Some(bound), *allow_all);
        let out = world.copilot_stop(env);
        assert_eq!(out.code, 0, "{row}: {}", out.stderr);
        if !first.is_empty() && !first.contains(' ') {
            gap(&out, first, &row);
            continue;
        }
        assert_eq!(out.first(), *first, "{row}");
        let answer = if decision.is_empty() {
            Value::Null
        } else {
            out.json()["decision"].clone()
        };
        let want = if decision.is_empty() {
            Value::Null
        } else {
            json!(decision)
        };
        assert_eq!(answer, want, "{row}");
        let record = world.record();
        assert_eq!(
            [
                &record["harness"],
                &record["tokens"],
                &record["window"],
                &record["model"],
                &record["capacity_source"]
            ],
            [
                &json!("copilot"),
                &json!(tokens),
                &json!(window * 80 / 100),
                &json!("claude-opus-5"),
                &json!("80% of context_window_size, from the Copilot statusLine session record")
            ],
            "{row}"
        );
    }
    // A record the status line stopped refreshing is never read as room.
    world.status_line(650_000, 1_000_000, Some(&folder), None);
    let mut record: Value =
        serde_json::from_str(&fs::read_to_string(world.status_record()).unwrap()).unwrap();
    record["written_at"] = json!(1);
    fs::write(world.status_record(), record.to_string()).unwrap();
    let out = world.copilot_stop(&[]);
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    gap(&out, "stale", "stale");
}

/// A Copilot lane neither the extension nor the status line measures is
/// read from the CLI's own record of the session: its last tool row, or the
/// count a later compaction left, against the extension's share of the
/// CLI's limit, recorded under the record's own source and judged; a record
/// holding no figure row is the word of a session no source measures. A
/// live reading of the extension or the status line is taken over the
/// record whatever the record holds.
#[test]
fn a_copilot_lane_with_no_other_reading_is_judged_on_its_own_record() {
    let world = World::launched();
    let source = "80% of the token limit, from the Copilot session's own events.jsonl";
    // `(the fixture's first rows, the first line, the decision, the tokens
    // recorded)`: past the cap at the tool row before the compaction, below
    // it at the count the compaction left and at the last tool row after
    // it, a tool row with no figure passed over, no figure row at all.
    let below = "lane-mail-check: account=unmeasured";
    let rows: &[(usize, &str, Value, Value)] = &[
        (
            8,
            "lane-mail-check: context=760050",
            json!("block"),
            json!(760_050),
        ),
        (13, below, Value::Null, json!(44_648)),
        (18, below, Value::Null, json!(44_644)),
        (7, below, Value::Null, json!(51_958)),
        (
            2,
            "lane-mail-check: context-unmeasurable=s1",
            Value::Null,
            Value::Null,
        ),
    ];
    for (count, first, decision, tokens) in rows {
        world.session_record(*count);
        let out = world.copilot_stop(&[]);
        assert_eq!(out.code, 0, "{count}: {}", out.stderr);
        assert_eq!(out.first(), *first, "{count}");
        let answer = if out.stdout.is_empty() {
            Value::Null
        } else {
            out.json()["decision"].clone()
        };
        assert_eq!(answer, *decision, "{count}");
        let record = world.record();
        assert_eq!(record["tokens"], *tokens, "{count}");
        if !tokens.is_null() {
            assert_eq!(
                [&record["window"], &record["capacity_source"]],
                [&json!(761_600), &json!(source)],
                "{count}"
            );
        }
    }
    // Past the cap in the record, a live reading of another source below
    // the mark is the one judged.
    world.session_record(8);
    world.extension_reading(Some(100_000), 800_000, "s1", EXTENSION);
    let out = world.copilot_stop(&[]);
    assert_eq!((out.code, out.first()), (0, below), "{}", out.stderr);
    fs::remove_file(world.mail_root().join(ITEM).join("context.json")).unwrap();
    world.status_line(100_000, 1_000_000, Some(&world.copilot_folder()), None);
    let out = world.copilot_stop(&[]);
    assert_eq!((out.code, out.first()), (0, below), "{}", out.stderr);
    assert_eq!(world.record()["tokens"], json!(100_000));
}

/// The extension's reading of this session is read first and never
/// overridden by the status-line record; one of another session and a gap
/// record give way to it. A flagged automatic compaction holds the turn end
/// whatever the reading, a record that stands and cannot be read is held,
/// and a reading still on its way leaves the context unmeasured.
#[test]
fn a_copilot_lanes_extension_reading_comes_first_and_its_compaction_flag_holds() {
    let world = World::launched();
    let folder = world.copilot_folder();
    // The extension's reading stands alone where no status-line record
    // answers.
    world.extension_reading(Some(720_001), 800_000, "s1", EXTENSION);
    let out = world.copilot_stop(&[]);
    assert_eq!(out.first(), "lane-mail-check: context=720001");
    // Copilot's block on stdout is a hold given once: the session's next
    // turn end at the mark passes with nothing on stdout.
    let out = world.copilot_stop_again(&[]);
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: handoff-stopped=context");
    world.status_line(650_000, 1_000_000, Some(&folder), None);
    let held = "lane-mail-check: context=650000";
    let rows: &[(Option<u64>, &str, &str, &str)] = &[
        (
            Some(100_000),
            "s1",
            EXTENSION,
            "lane-mail-check: account=unmeasured",
        ),
        (
            Some(720_001),
            "s1",
            EXTENSION,
            "lane-mail-check: context=720001",
        ),
        (Some(100_000), "s0", EXTENSION, held),
        (None, "s1", "pane-unrecorded", held),
    ];
    for (tokens, session, source, first) in rows {
        let row = format!("{tokens:?} {session} {source}");
        world.extension_reading(*tokens, 800_000, session, source);
        let out = world.copilot_stop(&[]);
        assert_eq!(out.code, 0, "{row}: {}", out.stderr);
        assert_eq!(out.first(), *first, "{row}");
    }
    let record = world.mail_root().join(ITEM).join("context.json");
    fs::write(&record, "not json").unwrap();
    let out = world.copilot_stop(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        out.first(),
        format!("lane-mail-check: record={}", record.display())
    );
    assert_eq!(out.json()["decision"], json!("block"));
    fs::remove_file(&record).unwrap();
    // The compaction flag: this session's holds whatever the reading, and
    // the handoff it names records the compaction; one of another session,
    // or of none, flags nothing.
    world.status_line(100_000, 1_000_000, Some(&folder), None);
    let flag = world.mail_root().join(ITEM).join("compaction.json");
    let flags = [
        (json!("s1"), "lane-mail-check: compacted=auto"),
        (json!("s0"), "lane-mail-check: account=unmeasured"),
        (Value::Null, "lane-mail-check: account=unmeasured"),
    ];
    for (session, first) in flags {
        let planted = json!({"harness": "copilot", "trigger": "auto", "session_id": session,
            "pane_key": null, "at": "2026-11-11T00:00:00Z"});
        fs::write(&flag, planted.to_string()).unwrap();
        let out = world.copilot_stop(&[]);
        assert_eq!(out.code, 0, "{session}: {}", out.stderr);
        assert_eq!(out.first(), first, "{session}");
        if first == "lane-mail-check: compacted=auto" {
            assert!(
                out.stderr.contains(r#""compacted":true"#),
                "{session}: {}",
                out.stderr
            );
        }
    }
    // A flag that stands and cannot be read as one is held.
    fs::write(&flag, "[]").unwrap();
    let out = world.copilot_stop(&[]);
    assert_eq!(
        out.first(),
        format!("lane-mail-check: record={}", flag.display())
    );
    fs::remove_file(&flag).unwrap();
    fs::create_dir(&flag).unwrap();
    let out = world.copilot_stop(&[]);
    assert_eq!(
        out.first(),
        format!("lane-mail-check: record={}", flag.display())
    );
    fs::remove_dir(&flag).unwrap();
    // A reading still on its way: its pending marker outlasts the wait, and
    // the record past the mark is not judged in its place.
    world.status_line(650_000, 1_000_000, Some(&folder), None);
    let confined = [("AGENT_RUNTIME_CONFINED", "1")];
    for (env, marker) in [
        (&[][..], world.usage().join("s1")),
        (
            &confined[..],
            world
                .copilot_home()
                .join("lane-status/.lane-mail/copilot-usage/s1"),
        ),
    ] {
        plant(&marker);
        let out = world.copilot_stop(env);
        assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
        assert_eq!(
            out.first(),
            format!("lane-mail-check: reading-pending={}", marker.display())
        );
        fs::remove_file(marker).unwrap();
    }
    // A payload naming no session has no reading on its way, whatever
    // markers other sessions left.
    let home = world.copilot_home().display().to_string();
    let out = world.turn_in(
        &world.lane,
        &world.hooks("copilot"),
        &[],
        r#"{"timestamp":1}"#,
        &[("COPILOT_HOME", home.as_str())],
    );
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        out.first(),
        format!("lane-mail-check: reading-unrecorded={}", record.display())
    );
}

/// A Copilot lead's attached launch: refused on the gap where no reading
/// stands, passed below the mark less the reserve its window scales, and
/// past that mark refused unobserved, since no record of Copilot's names an
/// attached agent's return.
#[test]
fn a_copilot_attached_launch_is_refused_on_a_gap_and_unobserved_past_the_reserve() {
    let world = World::launched();
    world.lead("s1");
    let home = world.copilot_home().display().to_string();
    let payload = json!({"sessionId": "s1", "toolName": "task", "timestamp": 1}).to_string();
    let launch = || {
        world.turn_in(
            &world.lane,
            &world.hooks("copilot"),
            &["halt"],
            &payload,
            &[("COPILOT_HOME", home.as_str())],
        )
    };
    let out = launch();
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: context-unmeasurable=s1");
    assert!(
        out.stderr
            .contains("\nlane-mail-check: agent-input=context-unmeasurable\n"),
        "{}",
        out.stderr
    );
    world.status_line(30_000, 200_000, None, None);
    let out = launch();
    assert_eq!((out.code, out.first()), (0, ""), "{}", out.stderr);
    world.status_line(130_000, 200_000, None, None);
    let out = launch();
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(
        out.first(),
        "lane-mail-check: agent-unobserved=task tokens=130000 reserve=24000"
    );
    assert!(
        out.stderr.contains("agent-roster=unread harness=copilot"),
        "{}",
        out.stderr
    );
    // A flagged automatic compaction leaves no reading to judge the launch on.
    let flag = json!({"harness": "copilot", "trigger": "auto", "session_id": "s1",
        "pane_key": null, "at": "2026-11-11T00:00:00Z"});
    fs::write(
        world.mail_root().join(ITEM).join("compaction.json"),
        flag.to_string(),
    )
    .unwrap();
    let out = launch();
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(out.first(), "lane-mail-check: agent-input=usage-absent");
}

// --- the record the review admission reads -----------------------------------

/// The pid the planted `tmux` server answers, and so the server half of
/// every pane key a row's session carries.
const SERVER_PID: &str = "4242";

impl World {
    /// The environment of a session on `pane` of a planted tmux server: a
    /// `tmux` stand-in first on `PATH` answers the server read alone, with
    /// [`SERVER_PID`], and refuses every other call.
    fn on_pane(&self, pane: &str) -> Vec<(String, String)> {
        write_executable(
            &self.stand_ins().join("tmux"),
            format!(
                "#!/bin/sh\n[ \"$1\" = -S ] && shift 2\ncase \"$*\" in\n  'display-message -p #{{pid}} #{{start_time}}') printf '{SERVER_PID} 1700000000\\n' ;;\n  *) printf 'tmux stand-in: no answer for: %s\\n' \"$*\" >&2; exit 1 ;;\nesac\n"
            ),
        );
        vec![
            (
                "TMUX".to_owned(),
                format!("{},{SERVER_PID},0", self.root.join("tmux-socket").display()),
            ),
            ("TMUX_PANE".to_owned(), pane.to_owned()),
        ]
    }

    /// The lane's context record as a row plants it.
    fn plant_record(&self, record: Value) {
        fs::write(
            self.mail_root().join(ITEM).join("context.json"),
            record.to_string(),
        )
        .unwrap();
    }
}

fn borrowed(env: &[(String, String)]) -> Vec<(&str, &str)> {
    env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

/// A lane's tool call binds its record to the session the payload names,
/// with the caller's pane key and the transcript, wherever the record names
/// another session or none; a record of this session stands as it is; and
/// the turn end's reading carries the same key and transcript.
#[test]
fn a_tool_call_binds_the_lanes_record_to_its_own_session_and_pane() {
    let world = World::launched();
    let pane = world.on_pane("%3");
    let env = borrowed(&pane);
    let transcript = world.transcript("t.jsonl", &[claude_usage("claude-haiku-5-5", 1_000)]);
    let call = json!({"session_id": "s1", "transcript_path": transcript,
        "tool_name": "Bash", "tool_input": {"command": "true"}})
    .to_string();
    let bound = |record: &Value| {
        json!([
            record["session_id"],
            record["pane_key"],
            record["transcript"],
            record["tokens"]
        ])
    };
    let key = format!("{SERVER_PID} %3");
    let fresh = json!(["s1", key, transcript, null]);
    // `(the record standing, the record after the call)`: none, another
    // session's at another pane and one naming no session are replaced;
    // this session's own reading stands.
    let own = json!({"harness": "claude", "tokens": 900, "session_id": "s1",
        "pane_key": format!("{SERVER_PID} %3"), "gap": null, "at": "2026-11-11T00:00:00Z"});
    let rows: &[(Option<Value>, Value)] = &[
        (None, fresh.clone()),
        (
            Some(json!({"harness": "claude", "tokens": 5, "session_id": "s0",
                "pane_key": format!("{SERVER_PID} %1"), "gap": null, "at": "2026-11-11T00:00:00Z"})),
            fresh.clone(),
        ),
        (
            Some(
                json!({"harness": "claude", "tokens": 5, "gap": null, "at": "2026-11-11T00:00:00Z"}),
            ),
            fresh.clone(),
        ),
        (Some(own.clone()), bound(&own)),
    ];
    for (standing, want) in rows {
        let record = world.mail_root().join(ITEM).join("context.json");
        match standing {
            Some(standing) => world.plant_record(standing.clone()),
            None => {
                let _ = fs::remove_file(&record);
            }
        }
        let out = world.turn_in(&world.lane, &world.hooks("claude"), &["halt"], &call, &env);
        assert_eq!((out.code, out.stderr.as_str()), (0, ""), "{standing:?}");
        assert_eq!(bound(&world.record()), *want, "{standing:?}");
    }
    let off = ("DISABLE_AUTO_COMPACT", "1");
    let mut stop_env = env.clone();
    stop_env.push(off);
    let stop = json!({"session_id": "s1", "transcript_path": transcript}).to_string();
    let out = world.turn_in(&world.lane, &world.hooks("claude"), &[], &stop, &stop_env);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        bound(&world.record()),
        json!(["s1", key, transcript, 1_000])
    );
}

impl World {
    /// The review admission for `launch` run from the lane, with `env`
    /// added.
    fn admission(&self, launch: &str, env: Env) -> Out {
        let mut command = isolated();
        command
            .args(["admission", "--item", ITEM, launch])
            .current_dir(&self.lane)
            .env("PWD", &self.lane)
            .env("HOME", &self.home)
            .env("PATH", tool_path(&[&self.stand_ins()]))
            .env("GIT_CONFIG_NOSYSTEM", "1");
        for (name, value) in env {
            command.env(name, value);
        }
        let out = command.output().expect("orch-runtime");
        Out {
            code: out.status.code().expect("an exit status"),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    /// A tool call of session `s1` under `harness`'s install naming
    /// `transcript`, the one that binds the lane's record.
    fn tool_call(&self, harness: &str, transcript: Option<&Path>, env: Env) {
        let mut call = json!({"session_id": "s1", "tool_name": "Bash",
            "tool_input": {"command": "true"}});
        if let Some(transcript) = transcript {
            call["transcript_path"] = json!(transcript);
        }
        let out = self.turn_in(
            &self.lane,
            &self.hooks(harness),
            &["halt"],
            &call.to_string(),
            env,
        );
        assert_eq!((out.code, out.stderr.as_str()), (0, ""), "{call}");
    }
}

/// One setting a row adds, where it adds one.
type Setting<'a> = Option<(&'a str, &'a str)>;

/// The transcript lines a row writes, where it writes any.
type Lines<'a> = Option<&'a [Value]>;

/// The verdict and the first keyed line of an admission's answer.
fn admitted(out: &Out) -> (i32, String) {
    if out.code == 0 {
        assert_eq!(out.stderr, "", "a pass names nothing on stderr");
        return (0, out.json()["verdict"].as_str().unwrap_or("").to_owned());
    }
    assert_eq!(out.stdout, "", "a refusal prints no verdict");
    (out.code, out.first().to_owned())
}

#[test]
fn standalone_admission_judges_native_session_inputs_without_a_lane_record() {
    let world = World::new();
    world.mailbox(ITEM);
    let input = world.root.join("admission.json");
    // The isolated subprocess inherits neither compaction-disable flag.
    for model in ["claude-fable-5-2", "claude-opus-5-5"] {
        let transcript = world.transcript("t.jsonl", &[claude_usage(model, 300_000)]);
        fs::write(
            &input,
            json!({"harness": "claude", "session_id": "s1", "transcript_path": transcript})
                .to_string(),
        )
        .unwrap();
        let output = isolated()
            .args(["admission", "--item", ITEM, "--attached-launch"])
            .current_dir(&world.lane)
            .env("PWD", &world.lane)
            .env("HOME", &world.home)
            .env("PATH", tool_path(&[&world.stand_ins()]))
            .stdin(fs::File::open(&input).unwrap())
            .output()
            .unwrap();
        assert!(output.status.success(), "{model}: {}", stderr(&output));
        let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(answer["verdict"], "room", "{model}");
        assert_eq!(answer["decision"]["window"], 967_000, "{model}");
        assert_eq!(answer["source"]["session_id"], "s1", "{model}");
        assert!(!world.mail_root().join(ITEM).join("context.json").exists());
    }
}

/// The admission answers from the record the session's own tool call bound,
/// reading the transcript fresh at every call: an attached launch is judged
/// with the attached-agent reserve and a checkpoint on the plain mark, each
/// settings word and each missing input refused by name, and the answer
/// names the decision and the native session it was read for.
#[test]
fn the_admission_judges_the_session_its_own_tool_call_bound() {
    let world = World::launched();
    let pane = world.on_pane("%3");
    let mut env = borrowed(&pane);
    env.push(("DISABLE_AUTO_COMPACT", "1"));
    let transcript = world.root.join("t.jsonl");
    world.tool_call("claude", Some(&transcript), &env);
    // `(tokens, launch, setting, verdict or first keyed line)`, the window
    // 200000 and the mark 90 percent: 180000 plain, 150000 less the reserve.
    let reserve = |value| ("ORCH_HANDOFF_AGENT_RESERVE_TOKENS", value);
    let rows: &[(u64, &str, Setting, i32, &str)] = &[
        (20_000, "--attached-launch", None, 0, "room"),
        (150_000, "--attached-launch", None, 0, "due"),
        (30_000, "--checkpoint", None, 0, "room"),
        (180_000, "--checkpoint", None, 0, "room"),
        (180_001, "--checkpoint", None, 0, "due"),
        (20_000, "--attached-launch", Some(reserve("0")), 0, "room"),
        (
            20_000,
            "--attached-launch",
            Some(reserve("1e5")),
            2,
            "lane-mail-check: setting-range=ORCH_HANDOFF_AGENT_RESERVE_TOKENS=1e5",
        ),
        (20_000, "--checkpoint", Some(reserve("1e5")), 0, "room"),
        (
            20_000,
            "--checkpoint",
            Some(("ORCH_HANDOFF_CONTEXT_PCT", "101")),
            2,
            "lane-mail-check: setting-range=ORCH_HANDOFF_CONTEXT_PCT=101",
        ),
    ];
    for (tokens, launch, setting, code, want) in rows {
        let row = format!("{tokens} {launch} {setting:?}");
        world.transcript("t.jsonl", &[claude_usage("claude-haiku-4-5", *tokens)]);
        let mut env = env.clone();
        env.extend(setting.iter().copied());
        let out = world.admission(launch, &env);
        assert_eq!(
            admitted(&out),
            (*code, (*want).to_owned()),
            "{row}: {}",
            out.stderr
        );
        if *code == 0 {
            let answer = out.json();
            assert_eq!(answer["decision"]["tokens"], json!(tokens), "{row}");
            let reserved = *launch == "--attached-launch";
            assert_eq!(
                answer["decision"]["reserve_applied"],
                json!(reserved),
                "{row}"
            );
            assert_eq!(
                answer["source"],
                json!({"harness": "claude", "session_id": "s1", "transcript": transcript,
                    "pane_key": null, "capacity_source": null, "compacted": false}),
                "{row}"
            );
        }
    }
    // Each input a reading needs, refused by name with nothing started.
    let unread = json!({"type": "assistant", "message": {"model": "m", "usage": {"other": 1}}});
    let missing = world.root.join("missing.jsonl");
    let rows: &[(Lines, Option<&Path>, &str)] = &[
        (
            None,
            None,
            "lane-mail-check: agent-input=transcript-unnamed",
        ),
        (
            None,
            Some(&missing),
            "lane-mail-check: transcript=unreadable",
        ),
        (
            Some(&[]),
            Some(&transcript),
            "lane-mail-check: agent-input=usage-absent",
        ),
        (
            Some(&[unread]),
            Some(&transcript),
            "lane-mail-check: agent-input=usage-unread",
        ),
    ];
    for (lines, named, want) in rows {
        if let Some(lines) = lines {
            world.transcript("t.jsonl", lines);
        }
        world.plant_record(
            json!({"harness": "claude", "gap": "tool-call", "session_id": "s1",
            "pane_key": format!("{SERVER_PID} %3"), "transcript": named,
            "at": "2026-11-11T00:00:00Z"}),
        );
        let out = world.admission("--attached-launch", &env);
        assert_eq!(admitted(&out), (2, (*want).to_owned()), "{}", out.stderr);
    }
}

/// The admission binds only a record of the session at the caller's own
/// pane: none, one of zero bytes or not an object, one naming no session
/// and one written at another pane are refused by name; a lane with no pane
/// is told apart by the session id its own tool call wrote.
#[test]
fn the_admission_refuses_a_record_of_no_session_or_another_pane() {
    let world = World::launched();
    let record = world.mail_root().join(ITEM).join("context.json");
    let unrecorded = format!("lane-mail-check: session-unrecorded={}", record.display());
    let at_three = world.on_pane("%3");
    let at_four = world.on_pane("%4");
    let mut three = borrowed(&at_three);
    three.push(("DISABLE_AUTO_COMPACT", "1"));
    let mut four = borrowed(&at_four);
    four.push(("DISABLE_AUTO_COMPACT", "1"));
    let transcript = world.transcript("t.jsonl", &[claude_usage("claude-haiku-5-5", 1_000)]);
    let out = world.admission("--attached-launch", &three);
    assert_eq!(admitted(&out), (2, unrecorded.clone()), "{}", out.stderr);
    for text in ["", "[]"] {
        fs::write(&record, text).unwrap();
        let out = world.admission("--attached-launch", &three);
        assert_eq!(
            admitted(&out),
            (2, unrecorded.clone()),
            "{text:?}: {}",
            out.stderr
        );
    }
    world.plant_record(json!({"harness": "claude", "tokens": 5, "gap": null,
        "pane_key": format!("{SERVER_PID} %3"), "at": "2026-11-11T00:00:00Z"}));
    let out = world.admission("--attached-launch", &three);
    assert_eq!(admitted(&out), (2, unrecorded), "{}", out.stderr);
    world.tool_call("claude", Some(&transcript), &three);
    let out = world.admission("--attached-launch", &four);
    assert_eq!(
        admitted(&out),
        (
            2,
            format!("lane-mail-check: session-other-pane={SERVER_PID} %3 caller={SERVER_PID} %4")
        ),
        "{}",
        out.stderr
    );
    let out = world.admission("--attached-launch", &three);
    assert_eq!(admitted(&out), (0, "room".to_owned()), "{}", out.stderr);
    let paneless = [("DISABLE_AUTO_COMPACT", "1")];
    let out = world.admission("--attached-launch", &paneless);
    assert_eq!(
        admitted(&out),
        (
            2,
            format!("lane-mail-check: session-other-pane={SERVER_PID} %3 caller=none")
        ),
        "{}",
        out.stderr
    );
    fs::remove_file(&record).unwrap();
    world.tool_call("claude", Some(&transcript), &paneless);
    let out = world.admission("--attached-launch", &paneless);
    assert_eq!(admitted(&out), (0, "room".to_owned()), "{}", out.stderr);
}

impl World {
    /// `orch-runtime session` run from the lane, with `env` added.
    fn session(&self, env: Env) -> Out {
        self.session_process(isolated(), env)
    }

    fn session_process(&self, mut command: std::process::Command, env: Env) -> Out {
        command
            .arg("session")
            .current_dir(&self.lane)
            .env("PWD", &self.lane)
            .env("HOME", &self.home)
            .env("PATH", tool_path(&[&self.stand_ins()]))
            .env("GIT_CONFIG_NOSYSTEM", "1");
        for (name, value) in env {
            command.env(name, value);
        }
        let out = command.output().expect("orch-runtime");
        Out {
            code: out.status.code().expect("an exit status"),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }
}

/// A call naming no session answers for the session the lane's record binds
/// at the caller's pane, read from that session's own transcript, with the
/// name its launch declared: `agent-runtime session model`'s three lines.
/// With no record, or one bound at another pane, it is `session-unnamed`
/// naming the record, and nothing of the record's session is printed.
#[test]
fn a_call_naming_no_session_reads_the_session_bound_at_its_pane() {
    let world = World::launched();
    let record = world.mail_root().join(ITEM).join("context.json");
    let unnamed = format!("session-unnamed record={} cause=", record.display());
    let at_three = world.on_pane("%3");
    let at_four = world.on_pane("%4");
    let mut three = borrowed(&at_three);
    three.push(("AGENT_RUNTIME_LAUNCH_AGENT", ITEM));
    let four = borrowed(&at_four);
    let transcript = world.transcript("t.jsonl", &[claude_usage("claude-haiku-5-5", 1_000)]);
    let refused = |out: &Out| {
        out.code == 2 && out.stdout.lines().count() == 1 && out.stdout.starts_with(&unnamed)
    };
    let out = world.session(&three);
    assert!(refused(&out), "no record: {} {}", out.stdout, out.stderr);
    world.tool_call("claude", Some(&transcript), &three);
    let out = world.session(&three);
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (
            1,
            "model=claude-haiku-5-5 source=session\nsession-effort-unrecorded harness=claude session=s1\nagent=ken-1 source=launch\n"
        ),
        "{}",
        out.stderr
    );
    let out = world.session(&four);
    assert!(refused(&out), "another pane: {} {}", out.stdout, out.stderr);
    fs::write(world.fleet(), "{").unwrap();
    let out = world.session(&three);
    assert!(
        refused(&out),
        "unreadable fleet: {} {}",
        out.stdout,
        out.stderr
    );
    assert!(out.stdout.contains(world.fleet().to_str().unwrap()));
}

#[test]
fn a_lane_session_uses_only_its_own_launch_effort() {
    let world = World::launched();
    let env = [
        ("AGENT_RUNTIME_LAUNCH_AGENT", ITEM),
        ("AGENT_RUNTIME_LAUNCH_EFFORT", "medium"),
    ];
    let transcript = world.transcript("t.jsonl", &[claude_usage("claude-haiku-5-5", 1_000)]);
    world.tool_call("claude", Some(&transcript), &env);
    let mut context = world.record();
    let pane = world.on_pane("%3");
    let mut pane_env = borrowed(&pane);
    pane_env.extend(env);
    let unrelated = Owned::sleep();
    let here = json!({"pid": std::process::id(), "start": start_of(std::process::id())});
    let elsewhere = json!({"pid": unrelated.pid(), "start": unrelated.start()});
    for (session, launch, pane_bound, code, line) in [
        ("s1", here.clone(), false, 0, "effort=medium source=launch"),
        (
            "previous",
            here,
            false,
            1,
            "session-effort-unrecorded harness=claude session=s1",
        ),
        ("s1", elsewhere, false, 2, "session-unnamed"),
        ("s1", Value::Null, false, 2, "session-unnamed"),
        ("s1", Value::Null, true, 0, "effort=high source=launch"),
    ] {
        context["pane_key"] = json!(pane_bound.then(|| format!("{SERVER_PID} %3")));
        world.plant_record(context.clone());
        fs::write(
            world.fleet(),
            json!({"lanes": [{"item": ITEM, "harness": "claude",
        "status": "running", "session_id": session, "effort": "high",
        "launch": launch}]})
            .to_string(),
        )
        .unwrap();
        let out = world.session(if pane_bound { &pane_env } else { &env });
        assert_eq!(out.code, code, "{} {}", out.stdout, out.stderr);
        if code == 2 {
            assert_eq!(out.stdout.lines().count(), 1, "{}", out.stdout);
            assert_eq!(out.stdout.split_whitespace().next(), Some(line));
        } else {
            assert_eq!(out.stdout.lines().nth(1), Some(line));
        }
    }
}

#[test]
fn a_session_is_named_from_its_launch_marker_on_a_differently_named_branch() {
    let world = World::launched();
    let env = [("AGENT_RUNTIME_LAUNCH_AGENT", ITEM)];
    let transcript = world.transcript(
        "session.jsonl",
        &[json!({"type": "turn_context", "payload": {"model": "gpt-5", "effort": "medium"}})],
    );
    world.tool_call("codex", Some(&transcript), &env);
    fs::write(
        world.fleet(),
        json!({"lanes": [{"item": ITEM, "harness": "codex", "status": "running",
            "session_id": "s1", "launch": {"pid": std::process::id(),
            "start": start_of(std::process::id())}}]})
        .to_string(),
    )
    .unwrap();
    git(&world.lane, &["checkout", "-q", "-b", "ken-1-session"]);

    let out = world.session(&env);
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (
            0,
            "model=gpt-5 source=session\neffort=medium source=session\nagent=ken-1 source=launch\n"
        ),
        "{}",
        out.stderr
    );
}

#[test]
fn a_session_reports_unreadable_marker_and_mailbox_paths() {
    for input in ["marker", "mail-root", "mailbox"] {
        let world = World::boxless();
        git(&world.lane, &["checkout", "-q", "-b", "split-branch"]);
        let (key, path) = match input {
            "marker" => {
                world.mailbox("KEN-1");
                let path = world.common().join("lane-mail").join(ITEM);
                fs::write(&path, [0xff]).unwrap();
                ("marker", path)
            }
            "mail-root" => {
                fs::create_dir_all(world.lane.join("tmp")).unwrap();
                fs::write(world.mail_root(), "").unwrap();
                ("mailbox-unreadable", world.mail_root())
            }
            "mailbox" => {
                fs::create_dir_all(world.mail_root()).unwrap();
                let path = world.mail_root().join("KEN-1");
                std::os::unix::fs::symlink(&path, &path).unwrap();
                ("mailbox-unreadable", path)
            }
            _ => unreachable!(),
        };
        let line = format!("lane-mail-check: {key}={}", path.display());
        for out in [world.session(&[]), world.turn("codex", &["halt"], "{}")] {
            assert_eq!((out.code, out.first()), (2, line.as_str()), "{input}");
            assert_eq!(out.stdout, "", "{input}");
            assert!(out.stderr.lines().count() > 2, "{}", out.stderr);
        }
    }
}

#[test]
fn an_unreadable_sibling_marker_cannot_let_a_tool_past_a_halt() {
    let world = World::launched();
    let sibling = world.root.join("sibling");
    git(
        &world.lane,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "ken-2",
            sibling.to_str().unwrap(),
        ],
    );
    world.mark("KEN-2", &sibling);
    world.direct("h1", "Stop the tool.", true);
    let halt = || {
        world.mail(
            "codex",
            &["halt"],
            r#"{"tool_name":"Bash","tool_input":{"command":"true"}}"#,
        )
    };
    let out = halt();
    assert_eq!(
        (out.code, out.first()),
        (2, "lane-mail-check: halt=h1"),
        "{}",
        out.stderr
    );
    let marker = world.common().join("lane-mail/ken-2");
    fs::write(&marker, [0xff]).unwrap();
    let out = halt();
    let line = format!("lane-mail-check: marker={}", marker.display());
    assert_eq!(
        (out.code, out.first()),
        (2, line.as_str()),
        "{}",
        out.stderr
    );
    assert!(out.stderr.lines().count() > 2, "{}", out.stderr);
}

#[test]
fn a_session_uses_launch_effort_only_when_the_native_effort_is_unrecorded() {
    let world = World::launched();
    let env = [("AGENT_RUNTIME_LAUNCH_AGENT", ITEM)];
    let transcript = world.transcript(
        "r.jsonl",
        &[json!({"type": "turn_context", "payload": {"model": "gpt-5", "effort": "medium"}})],
    );
    world.tool_call("codex", Some(&transcript), &env);
    fs::write(
        world.fleet(),
        json!({"lanes": [{"item": ITEM, "harness": "codex", "status": "running",
            "session_id": "s1", "effort": "high", "launch": {"pid": std::process::id(),
            "start": start_of(std::process::id())}}]})
        .to_string(),
    )
    .unwrap();
    let native = world.session(&env);
    fs::remove_file(&transcript).unwrap();
    let unread = world.session(&env);
    assert_eq!(
        [native.code, unread.code],
        [0, 2],
        "{}{}{}{}",
        native.stdout,
        native.stderr,
        unread.stdout,
        unread.stderr
    );
    assert_eq!(
        [
            native.stdout.lines().nth(1),
            unread
                .stdout
                .lines()
                .nth(1)
                .and_then(|line| line.split_whitespace().next())
        ],
        [
            Some("effort=medium source=session"),
            Some("session-file-unreadable")
        ]
    );
}

#[test]
fn a_hosted_lane_session_is_named_only_for_its_launch_lead() {
    let world = World::launched();
    let env = [
        ("AGENT_RUNTIME_LAUNCH_AGENT", ITEM),
        ("AGENT_RUNTIME_LAUNCH_EFFORT", "high"),
    ];
    let transcript = world.transcript("t.jsonl", &[claude_usage("claude-haiku-5-5", 1_000)]);
    world.tool_call("claude", Some(&transcript), &env);
    let identity = world.root.join("identity");
    let launches = world.common().join("lane-launch");
    fs::create_dir_all(&launches).unwrap();
    fs::write(
        launches.join("ken-1.json"),
        json!({"identity_file": identity}).to_string(),
    )
    .unwrap();
    // The hosted provider can record a shell that stays above the harness.
    let harness = world.root.join("claude");
    copy_executable(Path::new("/bin/sh"), &harness);
    let shell = r#""$@"; result=$?; exit "$result""#;
    let run = |nested: Option<&Path>| {
        let mut lead = program(agent_runtime());
        lead.args(["process", "lead", "--file"])
            .arg(&identity)
            .args(["--", "/bin/bash", "-c", shell, "hosted"])
            .arg(&harness)
            .args(["-c", shell, "lead"]);
        if let Some(nested) = nested {
            lead.arg(nested).args(["-c", shell, "nested"]);
        }
        lead.arg(binary());
        world.session_process(lead, &env)
    };
    let out = run(None);
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (
            0,
            "model=claude-haiku-5-5 source=session\neffort=high source=launch\nagent=ken-1 source=launch\n"
        ),
        "{}",
        out.stderr
    );
    let nested = world.root.join("pi");
    copy_executable(Path::new("/bin/sh"), &nested);
    for out in [run(Some(&nested)), world.session(&env)] {
        assert_eq!(out.code, 2, "{} {}", out.stdout, out.stderr);
        assert_eq!(out.stdout.lines().count(), 1, "{}", out.stdout);
        assert_eq!(
            out.stdout.split_whitespace().next(),
            Some("session-unnamed")
        );
    }
}

#[test]
fn a_controller_session_is_named_only_for_its_own_caller() {
    for jarvis in [false, true] {
        let mut world = World::new();
        if jarvis {
            // Jarvis starts its controller from a home outside any repository.
            world.lane = world.root.join("jarvis-home");
        }
        fs::create_dir_all(world.lane.join("tmp")).unwrap();
        let pane = world.on_pane("%3");
        let mut env = borrowed(&pane);
        env.push(("AGENT_RUNTIME_LAUNCH_AGENT", "controller"));
        let account = world.home.join(".claude");
        let transcript = agent_runtime::session::fixed_file(
            agent_runtime::harness::Harness::Claude,
            &account,
            &world.lane,
            "s1",
        )
        .unwrap();
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        fs::write(
            transcript,
            format!("{}\n", claude_usage("claude-haiku-5-5", 1_000)),
        )
        .unwrap();
        let socket = world.root.join("tmux-socket");
        let mut controller = json!({"harness": "claude", "session_id": "s1",
            "seat": if jarvis { "jarvis" } else { "overseer" }, "cwd": world.lane,
            "effort": "high", "server": SERVER_PID, "server_start": 1700000000,
            "server_socket": socket, "pane": "%3", "harness_pid": std::process::id(),
            "harness_start": start_of(std::process::id())});
        fs::write(world.fleet(), json!({"controller": controller}).to_string()).unwrap();
        for (declared, effort) in [(None, "high"), (Some("medium"), "medium")] {
            let mut caller = env.clone();
            if let Some(declared) = declared {
                caller.push(("AGENT_RUNTIME_LAUNCH_EFFORT", declared));
            }
            let out = world.session(&caller);
            assert_eq!(
                out.code, 0,
                "jarvis={jarvis} effort={declared:?}: {} {}",
                out.stdout, out.stderr
            );
            assert_eq!(
                out.stdout,
                format!(
                    "model=claude-haiku-5-5 source=session\neffort={effort} source=launch\nagent=controller source=launch\n"
                )
            );
        }
        let unnamed = |out: Out| {
            assert_eq!(out.code, 2, "{} {}", out.stdout, out.stderr);
            assert_eq!(out.stdout.lines().count(), 1, "{}", out.stdout);
            assert!(out.stdout.starts_with("session-unnamed "), "{}", out.stdout);
        };
        let other = world.on_pane("%4");
        unnamed(world.session(&borrowed(&other)));
        unnamed(world.session(&[]));
        let unrelated = Owned::sleep();
        controller["harness_pid"] = json!(unrelated.pid());
        controller["harness_start"] = json!(unrelated.start());
        fs::write(world.fleet(), json!({"controller": controller}).to_string()).unwrap();
        unnamed(world.session(&env));
        fs::write(world.fleet(), "{").unwrap();
        let out = world.session(&env);
        assert!(out.stdout.contains(world.fleet().to_str().unwrap()));
        unnamed(out);
    }
}

#[test]
fn pi_attribution_requires_the_current_native_session() {
    for (world, agent) in [(World::new(), "controller"), (World::launched(), ITEM)] {
        fs::create_dir_all(world.lane.join("tmp")).unwrap();
        let pane = world.on_pane("%3");
        let mut env = borrowed(&pane);
        env.extend([
            ("AGENT_RUNTIME_LAUNCH_AGENT", agent),
            ("PI_REASONING_LEVEL", "medium"),
        ]);
        let sessions = world
            .home
            .join(".pi/agent/sessions")
            .join(agent_runtime::session::pi_slug(&world.lane));
        fs::create_dir_all(&sessions).unwrap();
        let transcript = sessions.join("start_s1.jsonl");
        fs::write(
            &transcript,
            format!(
                "{}\n",
                json!({
                    "type": "message", "message": {"role": "assistant", "provider": "openai",
                        "model": "gpt-5", "usage": {"input": 100, "output": 10}}
                })
            ),
        )
        .unwrap();
        if agent == ITEM {
            world.tool_call("pi", Some(&transcript), &env);
        } else {
            fs::write(
                world.fleet(),
                json!({"controller": {
                    "harness": "pi", "session_id": "s1", "cwd": world.lane, "effort": "high",
                    "server": SERVER_PID, "server_start": 1700000000,
                    "server_socket": world.root.join("tmux-socket"), "pane": "%3",
                    "harness_pid": std::process::id(), "harness_start": start_of(std::process::id())
                }})
                .to_string(),
            )
            .unwrap();
        }
        // Pi's Bash tool supplies the active session ID anew after a switch.
        for (id, code) in [(Some("s1"), 0), (Some("replacement"), 2), (None, 2)] {
            let mut caller = env.clone();
            if let Some(id) = id {
                caller.push(("PI_SESSION_ID", id));
            }
            let out = world.session(&caller);
            assert_eq!(
                out.code, code,
                "{agent} {id:?}: {} {}",
                out.stdout, out.stderr
            );
            if code == 0 {
                assert_eq!(
                    out.stdout,
                    format!(
                        "model=openai/gpt-5 source=session\neffort=medium source=session\nagent={agent} source=launch\n"
                    )
                );
            } else {
                assert_eq!(out.stdout.lines().count(), 1, "{}", out.stdout);
                assert_eq!(
                    out.stdout.split_whitespace().next(),
                    Some("session-unnamed")
                );
            }
        }
    }
}

/// A Codex attached launch the reserve alone refuses, the plain mark still
/// with room, is admitted to process-owned reviewers; at the plain mark it
/// is due, and a checkpoint or another harness keeps its plain verdict. A
/// Copilot session flagged compacting is due before any judgement, and its
/// extension reading is judged as any other.
#[test]
fn the_admission_names_codex_alternate_review_and_copilot_compaction() {
    let world = World::launched();
    let pane = world.on_pane("%3");
    let overrides = json!({"harness": "codex", "settings": {
        "model_auto_compact_token_limit": "1000000",
        "model_auto_compact_token_limit_scope": "body_after_prefix",
        "model_post_turn_compact_threshold_percent": "0"}})
    .to_string();
    let mut env = borrowed(&pane);
    env.push(("ORCH_COMPACTION_OVERRIDES", overrides.as_str()));
    let transcript = world.root.join("r.jsonl");
    world.tool_call("codex", Some(&transcript), &env);
    // The token cap is 650000; the reserve 150000 a 1000000-token window
    // keeps unset leaves 500000 below it and 750000 below the window mark,
    // and a reserve set to 200000 is kept as written.
    let set = ("ORCH_HANDOFF_AGENT_RESERVE_TOKENS", "200000");
    let rows: &[(u64, &str, Setting, &str, u64)] = &[
        (499_999, "--attached-launch", None, "room", 150_000),
        (
            510_000,
            "--attached-launch",
            None,
            "alternate-review",
            150_000,
        ),
        (510_000, "--checkpoint", None, "room", 0),
        (650_000, "--attached-launch", None, "due", 150_000),
        (449_999, "--attached-launch", Some(set), "room", 200_000),
        (
            450_000,
            "--attached-launch",
            Some(set),
            "alternate-review",
            200_000,
        ),
    ];
    for (tokens, launch, setting, want, reserve) in rows {
        let mut env = env.clone();
        env.extend(setting.iter().copied());
        world.transcript(
            "r.jsonl",
            &[
                json!({"type": "turn_context", "payload": {"model": "gpt-5"}}),
                json!({"type": "event_msg", "payload": {"type": "token_count", "info": {
                    "last_token_usage": {"total_tokens": tokens}, "model_context_window": 1_000_000}}}),
            ],
        );
        let out = world.admission(launch, &env);
        let row = format!("{tokens} {launch} {setting:?}");
        assert_eq!(
            admitted(&out),
            (0, (*want).to_owned()),
            "{row}: {}",
            out.stderr
        );
        let decision = &out.json()["decision"];
        assert_eq!(decision["reserve_tokens"], json!(reserve), "{row}");
        if *reserve > 0 {
            assert_eq!(decision["reserve_applied"], json!(true), "{row}");
            assert_eq!(decision["window_mark"], json!(900_000 - reserve), "{row}");
        }
        if *want == "alternate-review" {
            assert_eq!(out.json()["source"]["harness"], json!("codex"));
        }
    }
    // Copilot: the extension's reading judged, then the compaction flag.
    let copilot = World::launched();
    let pane = copilot.on_pane("%3");
    let mut env = borrowed(&pane);
    let account = copilot.copilot_home().display().to_string();
    env.push(("COPILOT_HOME", account.as_str()));
    copilot.plant_record(json!({"harness": "copilot", "model": null, "tokens": 1_000,
        "window": 200_000, "capacity_source": EXTENSION, "session_id": "s1",
        "pane_key": format!("{SERVER_PID} %3"), "gap": null, "at": "2026-11-11T00:00:00Z"}));
    let out = copilot.admission("--attached-launch", &env);
    assert_eq!(admitted(&out), (0, "room".to_owned()), "{}", out.stderr);
    // A 160000-token limit's capacity of 128000: its plain mark of 115200
    // less the sixth it keeps unset leaves room early, and past the plain
    // mark the launch is due.
    for (tokens, want) in [(20_000, "room"), (96_000, "due"), (115_201, "due")] {
        copilot.plant_record(
            json!({"harness": "copilot", "model": null, "tokens": tokens,
            "window": 128_000, "capacity_source": EXTENSION, "session_id": "s1",
            "pane_key": format!("{SERVER_PID} %3"), "gap": null, "at": "2026-11-11T00:00:00Z"}),
        );
        let out = copilot.admission("--attached-launch", &env);
        assert_eq!(
            admitted(&out),
            (0, want.to_owned()),
            "{tokens}: {}",
            out.stderr
        );
        assert_eq!(
            out.json()["decision"]["reserve_tokens"],
            json!(19_200),
            "{tokens}"
        );
    }
    fs::write(
        copilot.mail_root().join(ITEM).join("compaction.json"),
        json!({"harness": "copilot", "trigger": "auto", "session_id": "s1"}).to_string(),
    )
    .unwrap();
    let out = copilot.admission("--attached-launch", &env);
    assert_eq!(admitted(&out), (0, "due".to_owned()), "{}", out.stderr);
    let answer = out.json();
    assert_eq!(
        (
            answer["decision"].clone(),
            answer["source"]["compacted"].clone()
        ),
        (Value::Null, json!(true))
    );
}

/// The settings load's notice follows the turn end's own answer, once: a
/// harness reads the keyed line first, and a lane whose private env file
/// holds a line the load passes over is still told so, though the turn
/// loads its settings more than once.
#[test]
fn the_settings_loads_notice_follows_the_turn_ends_keyed_answer() {
    let world = World::launched();
    world.direct("d1", "rebase onto main", false);
    fs::write(
        world.lane.join(".env.local"),
        "GH_TOKEN=$(printf example)\n",
    )
    .unwrap();
    let reader = lane_mail().display().to_string();
    // The verb as the hook runs it, the private env file read.
    let stop = || {
        let mut child = program(binary())
            .arg("turn-end")
            .arg("--hook-dir")
            .arg(world.hooks("claude"))
            .current_dir(&world.lane)
            .env("PWD", &world.lane)
            .env("HOME", &world.home)
            .env("PATH", tool_path(&[&world.stand_ins()]))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("LANE_MAIL_CLI", &reader)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("orch-runtime");
        child.stdin.take().unwrap().write_all(b"{}").unwrap();
        let out = child.wait_with_output().unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let notice = format!(
        "settings-skipped path={}/.env.local key=GH_TOKEN reason=shell-form",
        world.lane.display()
    );
    let (code, said) = stop();
    assert_eq!(code, Some(2), "{said}");
    assert_eq!(
        said.lines().next(),
        Some("lane-mail-check: unread=1"),
        "{said}"
    );
    let told: Vec<&str> = said
        .lines()
        .filter(|l| l.starts_with("settings-skipped "))
        .collect();
    assert_eq!(told, [notice.as_str()], "{said}");
    assert_eq!(said.lines().last(), Some(notice.as_str()), "{said}");
    // The mail read, the turn end reaches the marks and the idle judge,
    // each loading the settings again: its own notice is said once, at the
    // end (the account read's own run says its notice in its cause).
    let (_, said) = stop();
    assert!(
        said.starts_with("lane-mail-check: account=unlisted\n"),
        "{said}"
    );
    let closing: Vec<&str> = said
        .lines()
        .rev()
        .take_while(|l| l.starts_with("settings-skipped "))
        .collect();
    assert_eq!(closing, [notice.as_str()], "{said}");
}
