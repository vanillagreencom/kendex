//! Process-protocol tests of the `agent-runtime` executable: they run the
//! built binary against fixtures this harness owns.

use std::path::{Path, PathBuf};
use std::process::Command;

mod isolation;

fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_agent-runtime"))
}

/// `text` as the executable `path`, written by a child shell: a write
/// descriptor open in this process leaks into any sibling test's child
/// between its fork and exec, and an exec of the file meanwhile fails with
/// ETXTBSY.
fn write_executable(path: &std::path::Path, text: impl AsRef<str>) {
    let written = Command::new("sh")
        .args(["-c", "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"", "_"])
        .arg(path)
        .arg(text.as_ref())
        .status()
        .unwrap();
    assert!(written.success(), "write-executable {}", path.display());
}

#[test]
fn version_prints_the_protocol_reply() {
    let out = Command::new(binary()).arg("version").output().unwrap();
    assert!(out.status.success());
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["protocol"], "agent-runtime-v1");
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["result"]["protocol"], "agent-runtime-v1");
}

#[test]
fn unattended_words_match_the_runtime_launch_for_the_requested_role() {
    use agent_runtime::Harness;
    use agent_runtime::launch::{self, CONTROLLER_AGENT, LaunchIntent};

    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().canonicalize().unwrap();
    let cases = Harness::ALL
        .into_iter()
        .map(|harness| (harness, false))
        .chain([(Harness::Copilot, true)]);
    for (harness, controller) in cases {
        // Leave out per-launch options so the builder spells just the two
        // groups of arguments the query must return, in launch order.
        let intent: LaunchIntent = serde_json::from_value(serde_json::json!({
            "harness": harness,
            "cwd": cwd,
            "question_tool": "off",
            "agent": controller.then_some(CONTROLLER_AGENT),
        }))
        .unwrap();
        let launch = launch::build(&intent).unwrap();
        let mut query = Command::new(binary());
        query.env_clear().env("PATH", &cwd).current_dir(&cwd).args([
            "unattended-words",
            "--harness",
            harness.name(),
        ]);
        if controller {
            query.arg("--controller");
        }
        let out = query.output().unwrap();
        assert!(
            out.status.success(),
            "{harness}: {}",
            isolation::stderr(&out)
        );
        let reply: agent_runtime::protocol::Reply<serde_json::Value> =
            serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply.protocol, "agent-runtime-v1");
        assert!(reply.ok);
        let result = reply.result.unwrap();
        assert_eq!(result["words"], serde_json::json!(launch.args), "{harness}");
        let env = if harness == Harness::Pi {
            serde_json::json!({"PI_SKIP_VERSION_CHECK": launch.env["PI_SKIP_VERSION_CHECK"]})
        } else {
            serde_json::json!({})
        };
        assert_eq!(result["env"], env, "{harness}");
    }
}

#[test]
fn a_pi_hand_start_gets_approval_only_with_saved_trust() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let cwd = root.join("checkout with spaces");
    std::fs::create_dir(&cwd).unwrap();
    let key = cwd.to_str().unwrap();
    let user = root.join("user home");
    let default_denied_user = root.join("user with a denied default");
    let allowed = root.join("allowed");
    let denied = root.join("denied");
    let unrecorded = root.join("unrecorded");
    let malformed = root.join("malformed");
    for (dir, record) in [
        (allowed.clone(), serde_json::json!({key: true})),
        (denied.clone(), serde_json::json!({key: false})),
        (unrecorded.clone(), serde_json::json!({})),
        (malformed.clone(), serde_json::json!([])),
        (user.clone(), serde_json::json!({key: false})),
        (user.join(".pi/agent"), serde_json::json!({key: true})),
        (
            default_denied_user.join("profile"),
            serde_json::json!({key: true}),
        ),
        (
            default_denied_user.join(".pi/agent"),
            serde_json::json!({key: false}),
        ),
    ] {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("trust.json"), record.to_string()).unwrap();
    }
    let missing = root.join("no-store");
    let rows = [
        (
            "named denial",
            Some(denied.as_path()),
            Some(allowed.as_path()),
            &user,
            false,
        ),
        (
            "named allow",
            Some(allowed.as_path()),
            Some(denied.as_path()),
            &user,
            true,
        ),
        (
            "inherited allow",
            None,
            Some(allowed.as_path()),
            &user,
            true,
        ),
        ("no store", Some(missing.as_path()), None, &user, false),
        ("unrecorded", Some(unrecorded.as_path()), None, &user, false),
        ("malformed", Some(malformed.as_path()), None, &user, false),
        (
            "named tilde",
            Some(Path::new("~")),
            Some(allowed.as_path()),
            &user,
            false,
        ),
        (
            "inherited tilde",
            None,
            Some(Path::new("~/missing/../profile")),
            &default_denied_user,
            true,
        ),
        (
            "unanchored profile",
            None,
            Some(Path::new("relative")),
            &user,
            false,
        ),
        ("default profile", None, None, &user, true),
    ];
    for (name, explicit_home, inherited_home, user, approved) in rows {
        let mut command = Command::new(binary());
        command
            .env_clear()
            .env("HOME", user)
            .env("XDG_CONFIG_HOME", user.join(".config"))
            .env("XDG_DATA_HOME", user.join(".local/share"))
            .env("XDG_STATE_HOME", user.join(".local/state"))
            .env("XDG_CACHE_HOME", user.join(".cache"))
            .args(["unattended-words", "--harness", "pi", "--hand-start"])
            .arg(&cwd);
        if let Some(home) = explicit_home {
            command.arg("--home").arg(home);
        }
        if let Some(home) = inherited_home {
            command.env("PI_CODING_AGENT_DIR", home);
        }
        let out = command.output().unwrap();
        assert!(out.status.success(), "{name}: {}", isolation::stderr(&out));
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let words = if approved {
            vec!["--approve", "--exclude-tools", "question"]
        } else {
            vec!["--exclude-tools", "question"]
        };
        assert_eq!(reply["result"]["words"], serde_json::json!(words), "{name}");
        assert_eq!(
            reply["result"]["env"],
            serde_json::json!({"PI_SKIP_VERSION_CHECK": "1"}),
            "{name}"
        );
    }
}

#[test]
fn copilot_context_words_use_the_named_home_and_report_each_tier() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().canonicalize().unwrap();
    let home = cwd.join("copilot seat");
    std::fs::create_dir(&home).unwrap();
    write_executable(
        &cwd.join("copilot"),
        r#"#!/bin/sh
[ "$*" = "--headless --stdio --no-auto-update" ] || exit 2
[ -z "${COPILOT_GITHUB_TOKEN:-}${GH_TOKEN:-}${GITHUB_TOKEN:-}" ] || exit 3
IFS= read -r header
IFS= read -r blank
length=${header#Content-Length: }
body=$(head -c "${length%?}")
case $body in *'"method":"models.list"'*) ;; *) exit 4 ;; esac
cat "$COPILOT_HOME/models-reply" || exit 5
cat > /dev/null
"#,
    );
    let list = serde_json::json!({"result": {"models": [
        {"id": "claude-opus-5.5", "billing": {"tokenPrices": {
            "inputPrice": 4, "outputPrice": 20,
            "longContext": {"inputPrice": 4, "outputPrice": 20}}}},
        {"id": "gpt-6.2-sol", "billing": {"tokenPrices": {
            "inputPrice": 2, "outputPrice": 10,
            "longContext": {"inputPrice": 4, "outputPrice": 15}}}},
    ]}});
    let rows = [
        (
            list.clone(),
            "claude-opus-5.5",
            Some(&["--context", "long_context"][..]),
        ),
        (list, "gpt-6.2-sol", Some(&[][..])),
        (
            serde_json::json!({"error": {"code": -32000, "message": "fixture unread"}}),
            "claude-opus-5.5",
            None,
        ),
    ];
    for (mut response, model, expected) in rows {
        response["jsonrpc"] = serde_json::json!("2.0");
        response["id"] = serde_json::json!(1);
        let response = response.to_string();
        std::fs::write(
            home.join("models-reply"),
            format!("Content-Length: {}\r\n\r\n{response}", response.len()),
        )
        .unwrap();
        let out = isolation::program(binary())
            .current_dir(&cwd)
            .env("PATH", isolation::tool_path(&[&cwd]))
            .env("COPILOT_HOME", cwd.join("wrong seat"))
            .env("COPILOT_GITHUB_TOKEN", "fixture-copilot-token")
            .env("GH_TOKEN", "fixture-gh-token")
            .env("GITHUB_TOKEN", "fixture-github-token")
            .args(["copilot-context-words", "--model", model, "--home"])
            .arg(&home)
            .output()
            .unwrap();
        let reply: agent_runtime::protocol::Reply<serde_json::Value> =
            serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply.protocol, "agent-runtime-v1");
        match expected {
            Some(words) => {
                assert!(out.status.success(), "{model}: {:?}", reply.refusal);
                assert!(reply.ok);
                assert_eq!(reply.result.unwrap()["words"], serde_json::json!(words));
            }
            None => {
                assert_eq!(out.status.code(), Some(1));
                assert!(!reply.ok);
                let refusal = reply.refusal.unwrap();
                assert_eq!(refusal.key, "copilot_model_list_unavailable");
                assert_eq!(
                    refusal.fields,
                    [(
                        "cause".to_owned(),
                        "models.list answered: fixture unread".to_owned()
                    )]
                );
            }
        }
    }
}

#[test]
fn a_refusal_prints_one_keyed_line_and_a_refused_reply() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(binary())
        .args(["inspect", "--record"])
        .arg(dir.path().join("none.json"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.lines()
            .next()
            .unwrap()
            .starts_with("agent-runtime: record-missing path="),
        "{err}"
    );
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["refusal"]["key"], "record-missing");
}

/// A usage error is clap's, not a refusal: the keyed usage line, clap's
/// message, exit 2 and no JSON reply. orch-runtime answers the same way, so
/// a wrapper routing on the exit status reads both alike.
#[test]
fn a_usage_error_prints_the_usage_key_exits_2_and_gives_no_reply() {
    let rows: [&[&str]; 3] = [
        &["inspect"],
        &["judge", "--harness", "claude"],
        &["frobnicate"],
    ];
    for args in rows {
        let out = Command::new(binary()).args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            stderr.lines().next().unwrap_or_default(),
            "agent-runtime: usage",
            "{args:?}"
        );
        assert!(stderr.lines().count() >= 2, "{args:?}: {stderr}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let out = Command::new(binary()).arg("--help").output().unwrap();
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
}

/// The one runner drains both pipes while the child runs: a reply larger
/// than a pipe holds (more than 1 MiB on stdout beside 200 KiB on stderr)
/// arrives whole within the timeout instead of the child blocking on a
/// full pipe until the timeout kills it.
#[test]
fn the_runner_reads_an_answer_larger_than_a_pipe_within_the_timeout() {
    use std::path::Path;
    use std::time::Duration;
    let out = agent_runtime::host::run(
        "sh",
        Path::new("sh"),
        "flood",
        &[
            "-c",
            "head -c 1200000 /dev/zero | tr '\\0' x; head -c 200000 /dev/zero | tr '\\0' e >&2",
        ],
        Duration::from_secs(20),
    )
    .unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout.len(), 1_200_000);
    assert!(out.stdout.iter().all(|b| *b == b'x'));
    assert_eq!(out.stderr.len(), 200_000);
    assert!(out.stderr.iter().all(|b| *b == b'e'));
}

/// The bypass posture is the one place a harness's permission flag is
/// spelled; a native posture never carries it.
#[test]
fn a_bypass_launch_spells_the_claude_bypass_flag_and_a_native_one_does_not() {
    use agent_runtime::Harness;
    use agent_runtime::launch::{Brief, Compaction, LaunchIntent, Permission, QuestionTool, build};
    let intent = |permission: Permission| LaunchIntent {
        harness: Harness::Claude,
        home: Some("/home/x/.1claude".into()),
        account: None,
        cwd: "/work/tree".into(),
        model: Some("opus".into()),
        effort: None,
        agent: None,
        repo: None,
        permission,
        question_tool: QuestionTool::Off,
        compaction: Compaction::Native,
        brief: Brief::None,
        resume: None,
        session_id: None,
        env: Default::default(),
        env_remove: Vec::new(),
        compaction_env: None,
        extra_args: Vec::new(),
        program: None,
        grants: None,
        claude_sign_in: None,
        context_tier: Default::default(),
    };
    let flag = "--dangerously-skip-permissions".to_owned();
    let bypass = build(&intent(Permission::Bypass)).unwrap();
    assert_eq!(bypass.args.iter().filter(|a| **a == flag).count(), 1);
    let native = build(&intent(Permission::Native)).unwrap();
    assert!(!native.args.contains(&flag));
}

/// Pi 1.4.0's default composer at rest: the capture-pane output of a real
/// Pi session at rest once its turns ended.
const PI_IDLE: &str = include_str!("fixtures/pi-idle.txt");
/// The same session while its first turn ran: the drawn lines its
/// inspection kept, with the `── ⠹ Working ──` editor border.
const PI_WORKING: &str = include_str!("fixtures/pi-working.txt");

#[test]
fn pi_captures_judge_idle_at_rest_and_working_mid_turn() {
    use agent_runtime::Harness;
    use agent_runtime::observe::{ProcessReading, State, judge};
    assert_eq!(
        judge(PI_IDLE, Harness::Pi, &ProcessReading::HarnessUp, None),
        State::Idle
    );
    assert_eq!(
        judge(PI_WORKING, Harness::Pi, &ProcessReading::HarnessUp, None),
        State::Working
    );
    // The same idle capture settles nothing for a marker-drawing harness.
    assert!(matches!(
        judge(PI_IDLE, Harness::Claude, &ProcessReading::HarnessUp, None),
        State::Unjudged { .. }
    ));
}

/// `judge` over a capture file answers the screen's state with exit 0,
/// `working` as much as `idle`, so a sender reads the state and never the
/// exit status; a wall carries its banner rows as drawn, no other row. A
/// harness it has no rule for is a refusal, exit 1.
#[test]
fn judge_answers_the_screen_s_state_and_refuses_a_harness_it_does_not_know() {
    use agent_runtime::effects::prepare::up;
    use agent_runtime::observe::State;

    let runtime = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixtures = runtime.join("../tests/rust/fixtures");
    let dir = tempfile::tempdir().unwrap();
    let setup = dir.path().join("setup.txt");
    std::fs::write(&setup, "Choose a theme\n❯ 1. Dark\n  2. Light\n").unwrap();
    let dialog = dir.path().join("dialog.txt");
    std::fs::write(
        &dialog,
        "◉ Working ctrl+c interrupt\nSelect a model\n❯ 1. GPT-6.1 Sol\n  2. Auto\n",
    )
    .unwrap();
    let process_only = dir.path().join("process-only.txt");
    std::fs::write(&process_only, "Copilot v1.0.109 uses AI.\n").unwrap();
    // Pi screens that a shipped setting or state draws, derived from real
    // captures by text substitution.
    let derive = |name: &str, base: &str, from: &str, to: &str| {
        assert_eq!(base.matches(from).count(), 1, "{name}: {from:?}");
        let path = dir.path().join(name);
        std::fs::write(&path, base.replacen(from, to, 1)).unwrap();
        path
    };
    let qol_idle = std::fs::read_to_string(fixtures.join("pi-qol-idle.txt")).unwrap();
    let qol_working = std::fs::read_to_string(fixtures.join("pi-qol-working.txt")).unwrap();
    let tree = std::fs::read_to_string(
        runtime.join("../../orch/tests/fixtures/oversee-watch/pi-tree-confirm.txt"),
    )
    .unwrap();
    // No context reading yet, as after a compaction until the next reply.
    let qol_unread = derive("qol-unread.txt", &qol_idle, " 97%\n", " …%\n");
    // A pi-agents child pane: its name after the percent.
    let qol_child = derive("qol-child.txt", &qol_idle, " 97%\n", " 97%  reviewer\n");
    // pi-qol's non-static mode hands it Pi's default spinner, and
    // pi-tool-renderer's pulse draws its own frames, unicode or ASCII.
    let qol_frames: Vec<_> = ["⠹", "○", "·", "o", "-", "*"]
        .into_iter()
        .enumerate()
        .map(|(n, frame)| {
            derive(
                &format!("qol-frame-{n}.txt"),
                &qol_working,
                "● work",
                &format!("{frame} work"),
            )
        })
        .collect();
    // Pi's own editor border under pi-tool-renderer's hidden mode: the word
    // with no indicator frame.
    let pi_hidden = derive(
        "pi-hidden.txt",
        &std::fs::read_to_string(fixtures.join("pi-working.txt")).unwrap(),
        "── ⠹ Working",
        "── Working",
    );
    // Transcript text that looks like the status line over a `π` composer,
    // with Pi's selector drawn where the composer stands.
    assert_eq!(qol_idle.matches("\nπ\n").count(), 1);
    let qol_selector = derive(
        "qol-selector.txt",
        &qol_idle.replacen("\nπ\n", &format!("\n{tree}"), 1),
        "\ndone\n",
        "\nProgress: 97%\nπ\n",
    );
    // A draft in pi-qol's composer, which a paste would submit with it.
    let qol_draft = derive("qol-draft.txt", &qol_idle, "\nπ\n", "\nπ hello\n");
    let ask = |screen: &std::path::Path, harness: &str| {
        reply_of(&[
            "judge".as_ref(),
            "--screen".as_ref(),
            screen.as_os_str(),
            "--harness".as_ref(),
            harness.as_ref(),
        ])
    };
    let qol_rows = [
        (qol_unread, "pi", "idle", true, None),
        (qol_child, "pi", "idle", true, None),
        (qol_selector, "pi", "unjudged", false, None),
        (qol_draft, "pi", "unjudged", false, None),
        (pi_hidden, "pi", "working", true, None),
    ]
    .into_iter()
    .chain(
        qol_frames
            .into_iter()
            .map(|frame| (frame, "pi", "working", true, None)),
    );
    for (screen, harness, want, ready, banner) in qol_rows.chain([
        (fixtures.join("pi-idle.txt"), "pi", "idle", true, None),
        (fixtures.join("pi-working.txt"), "pi", "working", true, None),
        // Pi 1.6.1 with a session name, whose prompt line ends ` • <name>`.
        (fixtures.join("pi-named-idle.txt"), "pi", "idle", true, None),
        (
            fixtures.join("pi-named-working.txt"),
            "pi",
            "working",
            true,
            None,
        ),
        // Pi 1.6.1 under pi-qol: its status line over a `π` composer, the
        // working indicator at the head of that line mid-turn.
        (fixtures.join("pi-qol-idle.txt"), "pi", "idle", true, None),
        (
            fixtures.join("pi-qol-working.txt"),
            "pi",
            "working",
            true,
            None,
        ),
        // pi-qol mid-turn with the agents panel stacked between its status
        // line and its composer.
        (
            runtime.join("../../orch/tests/fixtures/oversee-watch/pi-current.txt"),
            "pi",
            "working",
            true,
            None,
        ),
        // Pi's trust question, drawn in place of the composer.
        (
            runtime.join("../../jarvis/tests/fixtures/pi-trust.txt"),
            "pi",
            "unjudged",
            false,
            None,
        ),
        (
            fixtures.join("copilot-model-turn-sidebar.txt"),
            "copilot",
            "working",
            true,
            None,
        ),
        (
            fixtures.join("copilot-model-turn.txt"),
            "copilot",
            "working",
            true,
            None,
        ),
        (
            runtime.join("../../orch/tests/fixtures/oversee-watch/copilot-dialog-trust.txt"),
            "copilot",
            "asking",
            false,
            None,
        ),
        (setup, "copilot", "asking", false, None),
        (
            runtime.join("../../orch/tests/fixtures/oversee-watch/copilot-idle.txt"),
            "copilot",
            "walled",
            false,
            // The wall line alone, never the blank row drawn above it.
            Some(" ✗ You must be logged in to send messages. Please run /login "),
        ),
        (dialog, "copilot", "asking", false, None),
        (process_only, "copilot", "unjudged", false, None),
    ]) {
        let (code, reply) = ask(&screen, harness);
        assert_eq!(code, Some(0), "{}: {reply}", screen.display());
        let state: State = serde_json::from_value(reply["result"].clone()).unwrap();
        assert_eq!(up(&state), ready, "{}: {reply}", screen.display());
        assert_eq!(
            reply["result"]["state"],
            want,
            "{}: {reply}",
            screen.display()
        );
        assert_eq!(
            reply["result"]["banner"].as_str(),
            banner,
            "{}: {reply}",
            screen.display()
        );
    }
    let (code, reply) = ask(&fixtures.join("pi-idle.txt"), "nope");
    assert_eq!(reply["refusal"]["key"], "harness-unknown", "{reply}");
    assert_eq!(code, Some(1), "{reply}");
}

/// Pi 1.5.2's foot in a lane: `pi-session-bridge` draws its status line
/// `bridge:<pid>` under the footer, at rest and mid-turn. The close guard
/// and delivery read idle from this screen alone, so an idle lane that
/// carries the bridge must read idle; the same foot with no status line
/// reads as before.
#[test]
fn a_pi_foot_with_an_extension_s_status_line_under_the_footer_reads_idle_at_rest_and_working_mid_turn()
 {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/rust/fixtures");
    let idle = fixtures.join("pi-status-idle.txt");
    let text = std::fs::read_to_string(&idle).unwrap();
    let (foot, status) = text.trim_end().rsplit_once('\n').unwrap();
    assert!(status.starts_with("bridge:"), "{status}");
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("pi-no-status.txt");
    std::fs::write(&bare, format!("{foot}\n")).unwrap();
    for (screen, want) in [
        (idle, "idle"),
        (fixtures.join("pi-status-working.txt"), "working"),
        (bare, "idle"),
    ] {
        let (code, reply) = reply_of(&[
            "judge".as_ref(),
            "--screen".as_ref(),
            screen.as_os_str(),
            "--harness".as_ref(),
            "pi".as_ref(),
        ]);
        assert_eq!(
            reply["result"]["state"],
            want,
            "{}: {reply}",
            screen.display()
        );
        assert_eq!(code, Some(0), "{reply}");
    }
}

/// Each first-run question a Claude launch can open on reads asking, with
/// the step a person takes named (a refusal's `step=`, which the overseer
/// acts on), as Claude Code 2.1.330 drew it under a fresh config dir on
/// 2026-11-22; any other dialog reads asking `other`, which names no step.
#[test]
fn a_first_run_dialog_reads_asking_with_its_step() {
    use agent_runtime::Harness;
    use agent_runtime::observe::{Dialog, ProcessReading, State, judge};
    let rows = [
        (
            include_str!("fixtures/claude-folder-trust.txt"),
            Dialog::FolderTrust,
            Some("folder-trust"),
        ),
        (
            include_str!("fixtures/claude-bypass-consent.txt"),
            Dialog::BypassConsent,
            Some("bypass-consent"),
        ),
        (
            "❯ fix the build\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n\n Esc to cancel",
            Dialog::Other,
            None,
        ),
    ];
    for (screen, dialog, step) in rows {
        assert_eq!(
            judge(screen, Harness::Claude, &ProcessReading::HarnessUp, None),
            State::Asking { dialog },
            "{screen}"
        );
        assert_eq!(dialog.step(), step, "{screen}");
    }
}

/// The three marker-drawing harnesses at rest, as the native probe's
/// `inspect` captured them after the first turn: each reads
/// idle under its own composer rule. Codex's `›` line is no other
/// harness's composer, and neither Claude's nor Copilot's is Codex's;
/// Copilot's unpadded `❯` is not Claude's. Claude frames its padded marker
/// with rules as Copilot does, so Copilot's rule reads it idle too.
#[test]
fn each_harness_s_real_idle_capture_reads_idle_under_its_own_rule() {
    use agent_runtime::Harness;
    use agent_runtime::observe::{ProcessReading, State, judge};
    let claude = include_str!("fixtures/claude-idle.txt");
    let codex = include_str!("fixtures/codex-idle.txt");
    let copilot = include_str!("fixtures/copilot-idle.txt");
    let rows = [
        (Harness::Claude, claude),
        (Harness::Codex, codex),
        (Harness::Copilot, copilot),
    ];
    for (harness, screen) in rows {
        assert_eq!(
            judge(screen, harness, &ProcessReading::HarnessUp, None),
            State::Idle,
            "{harness:?}"
        );
        // The same screen with a shell in the foreground is not idle.
        assert!(matches!(
            judge(
                screen,
                harness,
                &ProcessReading::ForegroundShell {
                    name: "fish".to_owned()
                },
                None
            ),
            State::Unjudged { .. }
        ));
    }
    let foreign = [
        (claude, Harness::Codex),
        (codex, Harness::Claude),
        (codex, Harness::Copilot),
        (copilot, Harness::Claude),
        (copilot, Harness::Codex),
    ];
    for (screen, other) in foreign {
        assert!(
            matches!(
                judge(screen, other, &ProcessReading::HarnessUp, None),
                State::Unjudged { .. }
            ),
            "under {other:?}"
        );
    }
}

/// A private tmux server on its own socket with one detached session,
/// started by the runtime's own constructor, so no configuration file, no
/// login shell and none of the host's environment reaches a pane, and
/// sized to 80 by 24; ended on drop. Its first pane is the one a planted
/// launch record names.
struct PrivatePane {
    socket: PathBuf,
    server_pid: u64,
    server_start: u64,
    pane: String,
    window: String,
    session: String,
}

/// One tmux command on the private server at `socket`, its stdout.
fn tmux_at(socket: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("tmux")
        .arg("-S")
        .arg(socket)
        .args(args)
        .output()
        .expect("tmux");
    assert!(
        out.status.success(),
        "tmux {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("tmux's answer is UTF-8")
}

impl PrivatePane {
    fn start(dir: &std::path::Path) -> PrivatePane {
        let socket = dir.join("tmux.sock");
        let server = agent_runtime::host::start_private_server(&socket, "probe", dir)
            .expect("a private tmux server");
        PrivatePane::sized(socket, u64::from(server.pid), server.start)
    }

    /// [`PrivatePane::start`] on a server started from a copy of the `tmux`
    /// on `PATH` named `multiplexer`: the runtime runs no program that is
    /// not named `tmux`, so it reaches this server through the `tmux` on
    /// `PATH`, where a row plants its own answer.
    fn behind_path(dir: &std::path::Path) -> PrivatePane {
        let real = std::env::var_os("PATH")
            .and_then(|path| {
                std::env::split_paths(&path)
                    .map(|d| d.join("tmux"))
                    .find(|p| p.is_file())
            })
            .expect("tmux on PATH");
        let program = dir.join("server-bin/multiplexer");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        // Copied by a child, so no write descriptor of this process is
        // inherited by a sibling test's child when the copy is run.
        let copied = Command::new("cp")
            .arg(&real)
            .arg(&program)
            .status()
            .unwrap();
        assert!(copied.success(), "the copy of {}", real.display());
        let socket = dir.join("tmux.sock");
        let started = Command::new(&program)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", dir)
            .env("SHELL", "/bin/sh")
            .arg("-S")
            .arg(&socket)
            .args(["-f", "/dev/null", "new-session", "-d", "-s", "probe", "-c"])
            .arg(dir)
            .args([
                "/bin/sh",
                ";",
                "set-option",
                "-g",
                "default-command",
                "/bin/sh",
            ])
            .output()
            .unwrap();
        assert!(
            started.status.success(),
            "the server: {}",
            String::from_utf8_lossy(&started.stderr)
        );
        let identity = tmux_at(&socket, &["display-message", "-p", "#{pid} #{start_time}"]);
        let (pid, start) = identity
            .trim()
            .split_once(' ')
            .expect("the server's identity");
        PrivatePane::sized(socket, pid.parse().unwrap(), start.parse().unwrap())
    }

    fn sized(socket: PathBuf, server_pid: u64, server_start: u64) -> PrivatePane {
        tmux_at(
            &socket,
            &["resize-window", "-t", "probe", "-x", "80", "-y", "24"],
        );
        let text = tmux_at(
            &socket,
            &[
                "display-message",
                "-p",
                "#{pane_id}\t#{window_id}\t#{session_name}",
            ],
        );
        let mut parts = text.trim_end().split('\t');
        let pane = parts.next().unwrap().to_owned();
        let window = parts.next().unwrap().to_owned();
        let session = parts.next().unwrap().to_owned();
        PrivatePane {
            socket,
            server_pid,
            server_start,
            pane,
            window,
            session,
        }
    }

    fn tmux(&self, args: &[&str]) -> String {
        tmux_at(&self.socket, args)
    }

    /// The pane's width in cells, as the server holds it.
    fn width(&self) -> usize {
        self.tmux(&["display-message", "-p", "-t", &self.pane, "#{pane_width}"])
            .trim()
            .parse()
            .expect("pane width")
    }

    /// Replace the pane's shell with `program`, run directly as the pane's
    /// own process: no shell echoes anything into the pane. tmux runs a
    /// one-word command through `/bin/sh -c`, and dash, Debian's and
    /// Ubuntu's `sh`, waits on its last command where bash replaces itself
    /// with it, so the `exec` is what makes `program` the pane's process.
    fn run(&self, program: &std::path::Path) {
        let program = agent_runtime::launch::shell_quote(&program.display().to_string());
        self.tmux(&[
            "respawn-pane",
            "-k",
            "-t",
            &self.pane,
            &format!("exec {program}"),
        ]);
    }

    /// The pane's screen, row by row with trailing blanks trimmed
    /// (`capture-pane -p`) or with wrapped rows joined (`-J`), read by the
    /// test's own tmux call: the two reads the runtime does not make.
    fn screen(&self, joined: bool) -> String {
        let mut args = vec!["capture-pane", "-p"];
        if joined {
            args.push("-J");
        }
        args.extend(["-t", self.pane.as_str()]);
        self.tmux(&args)
    }

    /// Replace the pane's shell with a bash script named `name` under
    /// `dir`, so the kernel names the pane's process for that harness, whose
    /// body is `script`; it ends with the pane.
    fn run_stub(&self, dir: &std::path::Path, name: &str, script: &str) {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let stub = bin.join(name);
        write_executable(&stub, format!("#!/bin/bash\n{script}read -r _\n"));
        self.run(&stub);
    }

    /// The pane's rows, polled until one satisfies `drawn`, bounded.
    fn await_row(&self, drawn: &dyn Fn(&str) -> bool) -> String {
        use std::time::{Duration, Instant};
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let rows = self.screen(false);
            if rows.lines().any(drawn) {
                return rows;
            }
            assert!(
                Instant::now() < deadline,
                "the row was never drawn:\n{rows}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A launch record naming this pane for `harness` in `cwd` under `home`,
    /// launched a minute ago, with `baseline` as given (`None`: no key, as
    /// a record written before the field).
    fn record(
        &self,
        harness: &str,
        home: &std::path::Path,
        cwd: &std::path::Path,
        baseline: Option<serde_json::Value>,
    ) -> serde_json::Value {
        let launched = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            - 60;
        let mut record = serde_json::json!({
            "record_version": 1,
            "revision": 1,
            "harness": harness,
            "intent": {"harness": harness, "home": home, "cwd": cwd},
            "command_line": harness,
            "pane": {
                "server": {"socket": self.socket, "pid": self.server_pid, "start": self.server_start},
                "id": self.pane,
                "window": self.window,
                "session": self.session,
            },
            "launched_at": agent_runtime::clock::iso_utc(launched),
        });
        if let Some(baseline) = baseline {
            record["baseline"] = baseline;
        }
        record
    }
}

impl Drop for PrivatePane {
    fn drop(&mut self) {
        let _ = Command::new("tmux")
            .arg("-S")
            .arg(&self.socket)
            .arg("kill-server")
            .output();
    }
}

#[test]
fn succession_moves_only_sessions_viewing_the_predecessor() {
    for (held, retained) in [(false, false), (true, false), (true, true)] {
        assert_viewers_follow_successor(held, retained);
    }
}

fn assert_viewers_follow_successor(held: bool, retained: bool) {
    use agent_runtime::{process, reading::Reading};
    use serde_json::{Value, json};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    struct Attached(std::process::Child);
    impl Drop for Attached {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().canonicalize().unwrap();
    let mux = PrivatePane::start(&cwd);
    let lane = mux.tmux(&["new-window", "-dPt", "probe:", "-F", "#{window_id}"]);
    let lane = lane.trim();
    for viewer in ["group viewer", "lane viewer"] {
        mux.tmux(&["new-session", "-ds", viewer, "-t", "probe"]);
    }
    // Give both viewers a last window other than the successor. Otherwise
    // tmux's fallback on close can land on the successor by chance.
    for viewer in ["probe", "group viewer", "lane viewer"] {
        mux.tmux(&["select-window", "-t", &format!("={viewer}:{lane}")]);
        if viewer != "lane viewer" {
            mux.tmux(&["select-window", "-t", &format!("={viewer}:{}", mux.window)]);
        }
    }
    mux.tmux(&["new-session", "-ds", "independent"]);
    mux.tmux(&["link-window", "-s", &mux.window, "-t", "=independent:"]);
    let _viewer = Attached(
        isolation::program("tmux")
            .arg("-S")
            .arg(&mux.socket)
            .args(["-C", "attach-session", "-t", "=independent"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let attached = Instant::now() + Duration::from_secs(5);
    while mux
        .tmux(&[
            "display-message",
            "-pt",
            "=independent:",
            "#{session_attached}",
        ])
        .trim()
        != "1"
    {
        assert!(
            Instant::now() < attached,
            "the independent client did not attach"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    let current = |name| {
        mux.tmux(&[
            "display-message",
            "-pt",
            &format!("={name}:"),
            "#{window_id}",
        ])
        .trim()
        .to_owned()
    };
    let viewers = ["probe", "group viewer", "independent", "lane viewer"];
    let previous = mux.window.as_str();
    for (viewer, before) in viewers
        .into_iter()
        .zip([previous, previous, previous, lane])
    {
        assert_eq!(current(viewer), before, "{viewer} before succession");
    }

    let record = cwd.join("workflow-state-oversee.json");
    let mut controller = json!({
        "generation": 1, "runtime": "tmux", "harness": "claude", "cwd": cwd,
        "server": mux.server_pid.to_string(), "server_start": mux.server_start,
        "server_socket": mux.socket, "pane": mux.pane, "window": mux.window,
    });
    if held {
        mux.run_stub(
            &cwd,
            "claude",
            "printf '❯\\302\\240\\n  ? for shortcuts\\n'\n",
        );
        mux.await_row(&|row| row.contains("? for shortcuts"));
        let pid = mux.tmux(&["display-message", "-pt", &mux.pane, "#{pane_pid}"]);
        let Reading::Live(identity) = process::identity(pid.trim().parse().unwrap()) else {
            panic!("the predecessor's harness did not stay live");
        };
        controller["harness_pid"] = json!(identity.pid);
        controller["harness_start"] = json!(identity.start);
    }
    std::fs::write(&record, json!({"controller": controller}).to_string()).unwrap();
    transfer_to_answering_claude(&mux, &cwd, &record, &controller, held);
    // The initiating process answers once the runner is up, before the
    // effect knows whether it can retire the predecessor.
    let read = || serde_json::from_slice::<Value>(&std::fs::read(&record).unwrap()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let state = loop {
        let state = read();
        if state["intents"][0]["outcome"] != "not-started" {
            break state;
        }
        assert!(
            Instant::now() < deadline,
            "transfer did not settle: {state}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let expected = if held { "unconfirmed" } else { "confirmed" };
    assert_eq!(state["intents"][0]["outcome"], expected, "{state}");
    let state = if held {
        assert_eq!(
            state["intents"][0]["observation"]["cause"], "successor-dialog-open",
            "{state}"
        );
        for (viewer, before) in viewers
            .into_iter()
            .zip([previous, previous, previous, lane])
        {
            assert_eq!(
                current(viewer),
                before,
                "{viewer} while the transfer is held"
            );
        }
        if retained {
            mux.tmux(&["set-option", "-w", "-t", previous, "remain-on-exit", "on"]);
            mux.tmux(&["send-keys", "-t", &mux.pane, "Enter"]);
            let deadline = Instant::now() + Duration::from_secs(5);
            while mux
                .tmux(&["display-message", "-pt", &mux.pane, "#{pane_dead}"])
                .trim()
                != "1"
            {
                assert!(Instant::now() < deadline, "the predecessor did not exit");
                std::thread::sleep(Duration::from_millis(20));
            }
            for (viewer, before) in viewers
                .into_iter()
                .zip([previous, previous, previous, lane])
            {
                assert_eq!(current(viewer), before, "{viewer} after predecessor exit");
            }
        }
        let pane = mux.tmux(&[
            "list-panes",
            "-s",
            "-t",
            "probe",
            "-F",
            "#{pane_id} #{window_id}",
        ]);
        let successor = pane
            .lines()
            .filter_map(|line| line.split_once(' '))
            .find(|(_, window)| *window != previous && *window != lane)
            .unwrap()
            .0;
        mux.tmux(&["send-keys", "-t", successor, "Enter"]);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !mux
            .tmux(&["capture-pane", "-p", "-t", successor])
            .contains("? for shortcuts")
        {
            assert!(
                Instant::now() < deadline,
                "the successor's dialog did not clear"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // The job writes the held outcome, then sends the notice it owes,
        // and a reconcile defers to it until it exits. The mail program
        // keeps it at that send until released, so this wait is exercised
        // on every run.
        let job = || {
            let standing = read();
            let intent: agent_runtime::intent::Intent =
                serde_json::from_value(standing["intents"][0].clone()).unwrap();
            (agent_runtime::effects::owner(&intent), standing)
        };
        let (owner, standing) = job();
        assert!(matches!(owner, Reading::Live(_)), "{standing}");
        std::fs::write(cwd.join(MAIL_RELEASE), "").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let (owner, standing) = job();
            match owner {
                Reading::Gone => break,
                Reading::Live(_) => {}
                Reading::Unreadable { cause } => panic!("job owner {cause}: {standing}"),
            }
            assert!(
                Instant::now() < deadline,
                "the job did not exit: {standing}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let reconciled = transfer_command(&cwd)
            .args(["controller", "reconcile", "--record"])
            .arg(&record)
            .arg("--mail-program")
            .arg(cwd.join("mail"))
            .arg("--mail-root")
            .arg(&cwd)
            .output()
            .unwrap();
        assert!(
            reconciled.status.success(),
            "{}",
            isolation::stderr(&reconciled)
        );
        // A reconcile that defers or refuses still exits 0: only its reply
        // says whether it moved the intent.
        let reply: Value = serde_json::from_slice(&reconciled.stdout).unwrap();
        let moved = &reply["result"]["reconciled"][0];
        assert_eq!(moved["intent"]["id"], state["intents"][0]["id"], "{reply}");
        assert_eq!(moved["intent"]["outcome"], "confirmed", "{reply}");
        read()
    } else {
        state
    };
    assert_eq!(state["controller"]["generation"], 2, "{state}");
    let successor_pane = state["controller"]["pane"].as_str().unwrap();
    let successor = mux.tmux(&["display-message", "-pt", successor_pane, "#{window_id}"]);
    let successor = successor.trim();
    assert_ne!(successor, previous);
    assert!(
        !mux.tmux(&["list-windows", "-a", "-F", "#{window_id}"])
            .lines()
            .any(|id| id == previous)
    );
    for (viewer, after) in viewers
        .into_iter()
        .zip([successor, successor, successor, lane])
    {
        assert_eq!(current(viewer), after, "{viewer} after succession");
    }
}

/// The file whose presence lets the transfer fixture's mail program answer.
const MAIL_RELEASE: &str = "mail-release";

fn transfer_to_answering_claude(
    mux: &PrivatePane,
    cwd: &Path,
    record: &Path,
    expected: &serde_json::Value,
    held: bool,
) {
    use agent_runtime::{launch::shell_quote, session::claude_slug};
    use serde_json::json;

    let home = cwd.join("account");
    plant_login(&home);
    let transcripts = home.join("projects").join(claude_slug(cwd));
    std::fs::create_dir_all(&transcripts).unwrap();
    let program = cwd.join("claude");
    write_executable(
        &program,
        format!(
            r#"#!/bin/bash
while [ "$#" -gt 0 ]; do
    case "$1" in --session-id) id=$2; shift ;; esac
    shift
done
[ -n "$id" ] || exit 1
file={transcripts}/"$id.jsonl"
printf '{{"type":"permission-mode","permissionMode":"bypassPermissions","sessionId":"%s","cwd":%s}}\n' "$id" {cwd_json} > "$file"
stty -echo
printf '❯ \n  ? for shortcuts\n'
while IFS= read -r line; do
    [ "$line" = 'take over' ] || continue
    {dialog}
    printf '%s\n' '{{"type":"user","message":{{"role":"user","content":"take over"}}}}' '{{"type":"assistant","message":{{"role":"assistant","content":[{{"type":"text","text":"ready"}}]}}}}' >> "$file"
    {dismiss}
    printf '❯ \n  ? for shortcuts\n'
done
"#,
            transcripts = shell_quote(transcripts.to_str().unwrap()),
            cwd_json = shell_quote(&json!(cwd).to_string()),
            dialog = if held {
                "printf '\\033[2J\\033[H'; ".to_owned() + DIALOG
            } else {
                String::new()
            },
            dismiss = if held {
                "IFS= read -r _; printf '\\033[2J\\033[H'"
            } else {
                ""
            },
        ),
    );
    let (request, brief, handoff, mail) = (
        cwd.join("request.json"),
        cwd.join("brief.md"),
        cwd.join("handoff.md"),
        cwd.join("mail"),
    );
    std::fs::write(&brief, "take over\n").unwrap();
    std::fs::write(&handoff, "Start here: generation=1\n").unwrap();
    let release = cwd.join(MAIL_RELEASE);
    if !held {
        std::fs::write(&release, "").unwrap();
    }
    write_executable(
        &mail,
        format!(
            // A test that fails before the release removes `cwd`, which
            // frees the job at once rather than at the runtime's notice bound.
            "#!/bin/sh\nwhile [ ! -e {release} ]; do [ -d {cwd} ] || exit 1; sleep 0.02; done\nprintf '%s\\n' '{{\"ok\":true}}'\n",
            release = shell_quote(release.to_str().unwrap()),
            cwd = shell_quote(cwd.to_str().unwrap()),
        ),
    );
    std::fs::write(&request, json!({
        "expected": expected, "cause": if held { "live" } else { "dead" }, "session": mux.session, "brief_file": brief,
        "successor": {"harness": "claude", "account": home, "cwd": cwd, "permission": "bypass", "handoff": handoff},
    }).to_string()).unwrap();
    let output = transfer_command(cwd)
        .args(["controller", "transfer", "--effect-exit", "--record"])
        .arg(record)
        .arg("--request")
        .arg(&request)
        .arg("--socket")
        .arg(&mux.socket)
        .arg("--mail-program")
        .arg(&mail)
        .arg("--mail-root")
        .arg(cwd)
        .output()
        .unwrap();
    assert!(
        output.status.success() || held && output.status.code() == Some(75),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        isolation::stderr(&output)
    );
}

fn transfer_command(cwd: &Path) -> Command {
    let mut command = isolation::program(binary());
    command
        .current_dir(cwd)
        .env(
            "AGENT_RUNTIME_HARNESS_BINARIES",
            format!("claude={}", cwd.join("claude").display()),
        )
        .env("AGENT_RUNTIME_TMUX_VERIFY_SECS", "6");
    command
}

#[test]
fn controller_transfer_distinguishes_admission_refusal_from_unknown() {
    use agent_runtime::controller::transition::{Request, transition};
    use agent_runtime::journal::Env;
    use agent_runtime::record::lock_path;
    use serde_json::{Value, json};

    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().canonicalize().unwrap();
    let record = cwd.join("fleet.json");
    let request = cwd.join("request.json");
    let socket = cwd.join("tmux.sock");
    let controller = json!({
        "generation": 1, "runtime": "tmux", "harness": "copilot", "cwd": cwd,
        "server": "42", "server_start": 9, "server_socket": socket, "pane": "%1",
    });
    let body = json!({
        "expected": controller, "cause": "dead", "brief_file": cwd.join("brief.md"),
        "successor": {"harness": "claude", "cwd": cwd, "handoff": cwd.join("handoff.md")},
    });
    std::fs::write(&request, body.to_string()).unwrap();
    let mut fleet = serde_json::from_value(json!({"controller": controller})).unwrap();
    let fresh = serde_json::to_string(&fleet).unwrap();
    let transfer = Request::RequestTransfer(Box::new(serde_json::from_value(body).unwrap()));
    transition(&record, &mut fleet, &transfer, &Env::system().unwrap()).unwrap();
    let standing = serde_json::to_string(&fleet).unwrap();

    // A directory at the lock path refuses the actual read-write open even
    // when the test runner can bypass file permissions.
    let lock = lock_path(&record);
    let invalid_host = ("AGENT_RUNTIME_HOST", "invalid");
    let invalid_verify = ("AGENT_RUNTIME_TMUX_VERIFY_SECS", "0");
    let rows = [
        (
            "verify takes priority over host",
            fresh.as_str(),
            &[invalid_verify, invalid_host][..],
            false,
            "setting-invalid",
            Some("refused"),
        ),
        (
            "host",
            fresh.as_str(),
            &[invalid_host][..],
            false,
            "setting-invalid",
            Some("refused"),
        ),
        (
            "fresh lock",
            fresh.as_str(),
            &[][..],
            true,
            "io-failed",
            Some("refused"),
        ),
        (
            "standing lock",
            standing.as_str(),
            &[invalid_host][..],
            true,
            "io-failed",
            None,
        ),
        (
            "unread fleet",
            "{",
            &[invalid_verify][..],
            false,
            "json-invalid",
            None,
        ),
    ];
    for (case, fleet, overrides, lock_blocked, key, admission) in rows {
        std::fs::write(&record, fleet).unwrap();
        if lock_blocked {
            std::fs::create_dir(&lock).unwrap();
        }
        let output = transfer_command(&cwd)
            .args(["controller", "transfer", "--effect-exit", "--record"])
            .arg(&record)
            .arg("--request")
            .arg(&request)
            .arg("--socket")
            .arg(&socket)
            .arg("--mail-program")
            .arg(cwd.join("mail"))
            .arg("--mail-root")
            .arg(&cwd)
            .envs(overrides.iter().copied())
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(1),
            "{case}: {}",
            isolation::stderr(&output)
        );
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["ok"], false, "{case}: {reply}");
        assert_eq!(reply["refusal"]["key"], key, "{case}: {reply}");
        let fields: Vec<(String, String)> =
            serde_json::from_value(reply["refusal"]["fields"].clone()).unwrap();
        let field = |name: &str| {
            fields
                .iter()
                .find_map(|(key, value)| (key == name).then_some(value.as_str()))
        };
        assert_eq!(field("transfer_admission"), admission, "{case}: {reply}");
        if lock_blocked {
            assert_eq!(field("operation"), Some("open-lock"), "{case}: {reply}");
            assert_eq!(field("path"), lock.to_str(), "{case}: {reply}");
            std::fs::remove_dir(&lock).unwrap();
        }
        if key == "setting-invalid" {
            assert_eq!(field("key"), Some(overrides[0].0), "{case}: {reply}");
        }
        assert_eq!(std::fs::read_to_string(&record).unwrap(), fleet, "{case}");
    }
}

/// `inspect` on a record written at `path`, the reply's result.
fn inspect(path: &std::path::Path, record: &serde_json::Value) -> serde_json::Value {
    std::fs::write(path, serde_json::to_vec(record).unwrap()).unwrap();
    inspect_saved(path)
}

fn inspect_saved(path: &Path) -> serde_json::Value {
    let out = Command::new(binary())
        .args(["inspect", "--record"])
        .arg(path)
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "no reply: {e}\nstderr={}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    assert_eq!(
        reply["ok"],
        true,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    reply["result"].clone()
}

#[test]
#[cfg(unix)]
fn inspect_reads_an_untagged_launch_and_rewrites_its_exact_pane_at_version_two() {
    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    let path = dir.path().join("record.json");
    let mut legacy = pane.record("codex", dir.path(), dir.path(), None);
    legacy["future_field"] = serde_json::json!({"preserve": true});

    let observed = inspect(&path, &legacy);
    assert_eq!(observed["pane"]["reading"], "live", "{observed}");
    assert_eq!(observed["pane"]["pane"], legacy["pane"], "{observed}");
    let rewritten: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(rewritten["record_version"], 2);
    assert_eq!(rewritten["revision"], 2);
    let mut tagged_pane = legacy["pane"].clone();
    tagged_pane["host"] = "tmux".into();
    assert_eq!(rewritten["pane"], tagged_pane);
    assert_eq!(rewritten["future_field"], legacy["future_field"]);

    assert_eq!(inspect_saved(&path)["pane"], observed["pane"]);
    let reread: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let mut rewritten = rewritten;
    rewritten["revision"] = 3.into();
    assert_eq!(reread, rewritten);
}

#[test]
#[cfg(unix)]
fn inspect_refuses_an_unsupported_explicit_launch_host_tag() {
    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    let path = dir.path().join("record.json");
    let legacy = pane.record("codex", dir.path(), dir.path(), None);
    for tag in [serde_json::json!("herdr"), serde_json::Value::Null] {
        let mut record = legacy.clone();
        record["pane"]["host"] = tag;
        let bytes = serde_json::to_vec(&record).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let out = Command::new(binary())
            .args(["inspect", "--record"])
            .arg(&path)
            .output()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(1), "{reply}");
        assert_eq!(reply["refusal"]["key"], "json-invalid", "{reply}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
}

#[cfg(unix)]
struct PrivateHerdr {
    root: tempfile::TempDir,
}

#[cfg(unix)]
impl PrivateHerdr {
    fn start() -> Self {
        let core = Self {
            root: tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap(),
        };
        std::fs::create_dir_all(core.root.path().join("config/herdr-core")).unwrap();
        std::fs::create_dir_all(core.root.path().join(".local/bin")).unwrap();
        let sockets = core.socket().parent().unwrap().to_owned();
        std::fs::create_dir(&sockets).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(sockets, std::fs::Permissions::from_mode(0o700)).unwrap();
        let output = core
            .command("hc")
            .args(["server", "start"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        core
    }

    fn socket(&self) -> PathBuf {
        self.root.path().join("sockets/hc.sock")
    }

    fn command(&self, executable: impl AsRef<std::ffi::OsStr>) -> Command {
        let root = self.root.path();
        let mut command = Command::new(executable);
        command
            .envs([
                ("HOME", root.to_path_buf()),
                ("XDG_CONFIG_HOME", root.join("config")),
                ("XDG_DATA_HOME", root.join("data")),
                ("XDG_CACHE_HOME", root.join("cache")),
                ("XDG_STATE_HOME", root.join("state")),
                ("XDG_RUNTIME_DIR", root.to_path_buf()),
                ("HC_SOCKET", self.socket()),
            ])
            .env_remove("HC_TERMINAL_ID")
            .env_remove("HC_TERMINAL_SOCKET")
            .env_remove("HC_SCOPE")
            .env_remove("HC_SESSION")
            .env("AGENT_RUNTIME_HOST", "hc")
            .env("CLAUDE_CODE_CHILD_SESSION", "1");
        command
    }

    fn cli(&self, args: &[&str], record: &Path) -> serde_json::Value {
        standalone_reply(&mut self.command(binary()), args, record)
    }

    fn engine(&self, args: &[&str]) -> serde_json::Value {
        let output = self.command("hc").args(args).output().unwrap();
        assert!(output.status.success(), "{}", isolation::stderr(&output));
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn config(&self, text: &str) {
        std::fs::write(self.root.path().join("config/herdr-core/config.toml"), text).unwrap();
    }

    fn guard(&self) {
        self.guard_with_recovery("printf 'guard recovered without a shell\\n'\nexec sleep 60");
    }

    fn guard_with_recovery(&self, recovery: &str) {
        let entry = self.root.path().join(".local/bin/agent-terminal-shell");
        write_executable(
            &entry,
            format!(
                "#!/bin/sh\nif [ \"${{AGENT_RUNTIME_MANAGED+x}}\" = x ] && [ \"$1\" = --first-start ] && [ \"$2\" = -- ]; then\n  shift 2\n  unset AGENT_RUNTIME_MANAGED\n  umask 027\n  exec \"$@\" 2>>\"$HOME/guard-stderr\"\nfi\n{recovery}\n"
            ),
        );
        let words = serde_json::json!([entry]);
        self.config(&format!("shell = {words}\nnotes = false\n"));
    }
}

#[test]
#[cfg(unix)]
fn herdr_controller_adoption_checks_guard_label_identity_and_retries_after_interruption() {
    use serde_json::{Value, json};
    use std::process::Stdio;
    if !herdr_available() {
        return;
    }
    let core = PrivateHerdr::start();
    let root = core.root.path();
    let home = root.join("home");
    std::fs::create_dir(&home).unwrap();
    let program = turns_stub(root, &home, false);
    let source = std::fs::read_to_string(&program).unwrap().replacen(
        "  printf '\\xe2",
        "  if [ \"$line\" = fixture-terminate ]; then kill -KILL \"$$\"; fi\n  printf '\\xe2",
        1,
    );
    write_executable(&program, source);
    let address = core.engine(&[
        "run",
        "--json",
        "--bg",
        "--keep",
        "--cwd",
        root.to_str().unwrap(),
        "--",
        program.to_str().unwrap(),
        "--session-id",
        "adopted",
    ])["address"]
        .as_str()
        .unwrap()
        .to_owned();
    let transcript = home
        .join("projects")
        .join(agent_runtime::session::claude_slug(root))
        .join("adopted.jsonl");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !transcript.is_file() {
        assert!(
            std::time::Instant::now() < deadline,
            "the fixture never started"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let record = root.join("workflow-state-oversee.json");
    std::fs::write(&record, r#"{"intents":[]}"#).unwrap();
    let adopt = [
        "controller",
        "adopt",
        "--terminal",
        &address,
        "--harness",
        "claude",
        "--home",
        home.to_str().unwrap(),
        "--session-id",
        "adopted",
    ];
    let detail = || core.engine(&["get", "--json", &address]);
    let read_record = || serde_json::from_slice::<Value>(&std::fs::read(&record).unwrap()).unwrap();
    for (config, key) in [
        (None, "hc-entry-missing"),
        (Some("shell = []\n"), "hc-entry-missing"),
        (Some("shell = ["), "hc-entry-unreadable"),
        (Some("shell = ['/bin/sh']\n"), "hc-entry-ineligible"),
    ] {
        if let Some(config) = config {
            core.config(config);
        }
        let reply = core.cli(&adopt, &record);
        assert_eq!(reply["refusal"]["key"], key, "{reply}");
        assert!(detail()["labels"]["kendex.launch"].is_null());
        assert!(read_record()["controller"].is_null());
    }
    core.guard();

    // Interrupt the command after the real core makes the label visible,
    // before the adoption can read it back or write its journal binding.
    let proxy_path = root.join("adoption-proxy.sock");
    let adopter_pid = root.join("adoption-pid");
    let mut proxy = Command::new("python3")
        .arg("-c")
        .arg(r#"
import json, os, pathlib, signal, socket, sys, time
listener = socket.socket(socket.AF_UNIX)
listener.bind(sys.argv[1])
listener.listen()
while True:
    client, _ = listener.accept()
    with client, socket.socket(socket.AF_UNIX) as core:
        core.connect(sys.argv[2])
        with client.makefile('rb') as requests, core.makefile('rb') as replies:
            for request in requests:
                core.sendall(request)
                reply = replies.readline()
                if json.loads(request)['method'] == 'terminal.label' and 'result' in json.loads(reply):
                    target = pathlib.Path(sys.argv[3])
                    for _ in range(200):
                        if target.exists():
                            os.kill(int(target.read_text()), signal.SIGKILL)
                            sys.exit(0)
                        time.sleep(0.01)
                    sys.exit(1)
                client.sendall(reply)
"#)
        .arg(&proxy_path).arg(core.socket()).arg(&adopter_pid)
        .spawn().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !proxy_path.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let adopter = core
        .command(binary())
        .env("HC_SOCKET", &proxy_path)
        .args(adopt)
        .arg("--record")
        .arg(&record)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::fs::write(&adopter_pid, adopter.id().to_string()).unwrap();
    let interrupted = adopter.wait_with_output().unwrap();
    let _ = proxy.kill();
    let _ = proxy.wait();
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(
        interrupted.status.signal(),
        Some(9),
        "{}",
        isolation::stderr(&interrupted)
    );
    assert_eq!(detail()["labels"]["kendex.launch"], "1");
    assert!(read_record()["controller"].is_null());

    let adopted = core.cli(&adopt, &record);
    assert_eq!(adopted["result"]["generation"], 1, "{adopted}");
    assert_eq!(
        read_record()["controller"]["cwd"],
        serde_json::json!(root.canonicalize().unwrap())
    );
    let binding = read_record()["controller"]["herdr"].clone();
    assert_eq!(binding["terminal"]["address"], address);
    assert_eq!(
        binding["terminal"]["core"]["socket"],
        serde_json::json!(core.socket())
    );
    assert_eq!(binding["original"]["pid"], detail()["pid"]);
    let mut legacy = read_record();
    legacy["controller"]["herdr"]["terminal"]["core"]
        .as_object_mut()
        .unwrap()
        .remove("socket");
    std::fs::write(&record, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let upgraded = core.cli(&adopt, &record);
    assert_eq!(upgraded["result"]["generation"], 1, "{upgraded}");
    assert_eq!(read_record()["controller"]["herdr"], binding);
    let status = core.cli(&["controller", "status"], &record);
    assert_eq!(status["result"]["live"], true, "{status}");

    let deliver = |core: &PrivateHerdr, text| {
        let output = core
            .command(binary())
            .args([
                "deliver",
                "--controller-generation",
                "1",
                "--bound-secs",
                "4",
                "--line",
                text,
                "--controller-record",
            ])
            .arg(&record)
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&output.stdout)
            .unwrap_or_else(|error| panic!("{error}: {}", isolation::stderr(&output)))
    };
    let delivered = deliver(&core, "guarded adoption turn");
    assert_eq!(delivered["result"]["delivery"], "confirmed", "{delivered}");

    let without_session = core.cli(&adopt[..adopt.len() - 2], &record);
    assert_eq!(
        without_session["result"]["generation"], 1,
        "{without_session}"
    );
    assert!(read_record()["controller"]["session_id"].is_null());
    let unbound = deliver(&core, "unbound controller sentinel");
    assert_eq!(unbound["result"]["cause"], "session-unbound", "{unbound}");
    let rebound = core.cli(&adopt, &record);
    assert_eq!(rebound["result"]["generation"], 1, "{rebound}");

    let second = PrivateHerdr::start();
    let other = second.engine(&[
        "run",
        "--json",
        "--bg",
        "--label",
        "kendex.launch=1",
        "--",
        "/bin/sleep",
        "30",
    ]);
    assert_eq!(other["address"], address);
    let stored = std::fs::read(&record).unwrap();
    let mut misrouted = read_record();
    misrouted["controller"]["herdr"]["terminal"]["core"]["socket"] = json!(second.socket());
    std::fs::write(&record, serde_json::to_vec(&misrouted).unwrap()).unwrap();
    let wrong_core = deliver(&second, "wrong-core sentinel");
    assert_eq!(
        wrong_core["refusal"]["key"], "hc-core-mismatch",
        "{wrong_core}"
    );
    std::fs::write(&record, stored).unwrap();
    let neighbour = second.engine(&["get", "--json", &address]);
    assert_eq!(neighbour["labels"]["kendex.launch"], "1");
    assert!(neighbour["pid"].is_number());

    core.engine(&["label", "--json", &address, "kendex.launch="]);
    let before = std::fs::read(&transcript).unwrap();
    let missing = deliver(&core, "removed-label sentinel");
    assert_eq!(
        missing["refusal"]["key"], "hc-adoption-label-missing",
        "{missing}"
    );
    assert_eq!(std::fs::read(&transcript).unwrap(), before);
    let retry = core.cli(&adopt, &record);
    assert_eq!(retry["result"]["generation"], 1, "{retry}");
    assert_eq!(retry["result"]["healed"], true, "{retry}");
    core.engine(&["send", "--json", &address, "fixture-terminate"]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while detail()["pid"] == binding["original"]["pid"] || detail()["pid"].is_null() {
        assert!(
            std::time::Instant::now() < deadline,
            "the fixture did not recover"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let refused = deliver(&core, "replacement sentinel");
    assert_eq!(
        refused["refusal"]["key"], "hc-program-mismatch",
        "{refused}"
    );
    assert_eq!(read_record()["controller"]["herdr"], binding);
    let replacement = detail();
    let mail = root.join("mail");
    write_executable(
        &mail,
        "#!/bin/sh
exit 0
",
    );
    let stopped = core.cli(
        &[
            "controller",
            "stop",
            "--mail-program",
            mail.to_str().unwrap(),
            "--mail-root",
            root.to_str().unwrap(),
        ],
        &record,
    );
    assert_eq!(stopped["ok"], true, "{stopped}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
    loop {
        let intent = &read_record()["intents"][0];
        if intent["outcome"] == "confirmed" {
            assert_eq!(
                intent["observation"]["terminal"], "original-ended",
                "{intent}"
            );
            assert_ne!(intent["obligations"]["signalled"], true, "{intent}");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{intent}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(detail()["pid"], replacement["pid"]);
    let transcript = std::fs::read_to_string(&transcript).unwrap();
    assert!(!transcript.contains("sentinel"), "{transcript}");
}

#[test]
#[cfg(unix)]
fn herdr_controller_stop_reconciles_exact_foreground_without_closing_its_shell() {
    use serde_json::Value;
    use std::time::{Duration, Instant};

    let Some(path) = std::env::var_os("PATH") else {
        return;
    };
    let Some(hc) = std::env::split_paths(&path)
        .map(|dir| dir.join("hc"))
        .find(|file| file.is_file())
    else {
        return;
    };
    let core = PrivateHerdr::start();
    core.guard();
    let root = core.root.path();
    let home = root.join("home");
    let program = turns_stub(root, &home, false);
    let detail = core.engine(&[
        "run",
        "--json",
        "--bg",
        "--keep",
        "--cwd",
        root.to_str().unwrap(),
        "--",
        "/bin/bash",
        "-c",
        r#""$@"; while :; do sleep 60; done"#,
        "--",
        program.to_str().unwrap(),
        "--session-id",
        "adopted-stop",
    ]);
    let address = detail["address"].as_str().unwrap();
    let transcript = home
        .join("projects")
        .join(agent_runtime::session::claude_slug(root))
        .join("adopted-stop.jsonl");
    let wait = |predicate: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(12);
        while !predicate() {
            assert!(Instant::now() < deadline, "fixture reached its deadline");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait(&|| transcript.is_file());
    let detail = core.engine(&["get", "--json", address]);
    let record = root.join("workflow-state-oversee.json");
    std::fs::write(&record, r#"{"intents":[]}"#).unwrap();
    let read = || serde_json::from_slice::<Value>(&std::fs::read(&record).unwrap()).unwrap();
    let adopted = core.cli(
        &[
            "controller",
            "adopt",
            "--terminal",
            address,
            "--harness",
            "claude",
            "--home",
            home.to_str().unwrap(),
            "--cwd",
            root.to_str().unwrap(),
            "--session-id",
            "adopted-stop",
        ],
        &record,
    );
    assert_eq!(adopted["ok"], true, "{adopted}");
    // A pre-socket binding still follows the caller's transport. The
    // relay below interrupts that route after its precise process stop.
    let mut legacy = read();
    legacy["controller"]["herdr"]["terminal"]["core"]
        .as_object_mut()
        .unwrap()
        .remove("socket");
    std::fs::write(&record, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let binding = read()["controller"]["herdr"].clone();
    assert_eq!(binding["original"]["pid"], detail["pid"]);
    assert_ne!(binding["original"], binding["foreground"], "{binding}");
    let foreground = serde_json::from_value(binding["foreground"].clone()).unwrap();
    let foreground_alive = || {
        matches!(
            agent_runtime::process::still_runs(&foreground),
            agent_runtime::reading::Reading::Live(_)
        )
    };

    let mail = root.join("mail");
    write_executable(
        &mail,
        "#!/bin/sh
exit 0
",
    );
    let stop = [
        "controller",
        "stop",
        "--mail-program",
        mail.to_str().unwrap(),
        "--mail-root",
        root.to_str().unwrap(),
    ];
    let reconcile = [
        "controller",
        "reconcile",
        "--mail-program",
        mail.to_str().unwrap(),
        "--mail-root",
        root.to_str().unwrap(),
    ];
    let second = PrivateHerdr::start();
    let other = second.engine(&[
        "run",
        "--json",
        "--bg",
        "--label",
        "kendex.launch=1",
        "--",
        "/bin/sleep",
        "60",
    ]);
    assert_eq!(other["address"], address);
    wait(&|| second.engine(&["get", "--json", address])["pid"].is_number());
    let other = second.engine(&["get", "--json", address]);
    let wait_for_job = |cause| {
        wait(&|| {
            let intent = &read()["intents"][0];
            assert!(
                foreground_alive(),
                "the stop signalled a foreground refused for {cause}: {intent}"
            );
            intent["observation"]["cause"] == cause
                && serde_json::from_value(intent["owner"].clone()).is_ok_and(|owner| {
                    matches!(
                        agent_runtime::process::still_runs(&owner),
                        agent_runtime::reading::Reading::Gone
                    )
                })
        })
    };
    let wrong_stop = second.cli(&stop, &record);
    assert_eq!(wrong_stop["ok"], true, "{wrong_stop}");
    wait_for_job("hc-core-mismatch");
    assert_ne!(read()["intents"][0]["obligations"]["signalled"], true);
    assert!(foreground_alive());
    assert_eq!(
        second.engine(&["get", "--json", address])["pid"],
        other["pid"]
    );
    core.engine(&["label", "--json", address, "kendex.launch="]);
    let started = core.cli(&stop, &record);
    assert_eq!(started["ok"], true, "{started}");
    wait_for_job("hc-adoption-label-missing");
    assert_ne!(read()["intents"][0]["obligations"]["signalled"], true);
    assert!(read()["controller"]["off"].is_null());
    assert!(foreground_alive());
    core.engine(&["label", "--json", address, "kendex.launch=1"]);

    // Interrupt the real job only after its exact process stop is durable,
    // just as it starts to read the terminal's separate disposition.
    let relay = root.join("stop-relay");
    std::fs::create_dir(&relay).unwrap();
    write_executable(
        &relay.join("hc"),
        r#"#!/usr/bin/env python3
import json, os, signal, subprocess, sys
with subprocess.Popen([os.environ["FIXTURE_HC"], "connect"], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as core:
    try:
        for line in sys.stdin.buffer:
            core.stdin.write(line)
            core.stdin.flush()
            reply = core.stdout.readline()
            if json.loads(line)["method"] == "terminal.get":
                with open(os.environ["FIXTURE_RECORD"]) as record:
                    intent = json.load(record)["intents"][0]
                if any(row["obligation"]["kind"] == "process" for row in intent["obligations"]["discharged"]):
                    with open(os.environ["FIXTURE_INTERRUPT"], "w") as marker:
                        marker.write(str(os.getppid()))
                    os.kill(os.getppid(), signal.SIGKILL)
                    break
            sys.stdout.buffer.write(reply)
            sys.stdout.buffer.flush()
    finally:
        core.terminate()
"#,
    );
    let relay_path =
        std::env::join_paths(std::iter::once(relay).chain(std::env::split_paths(&path))).unwrap();
    let interrupted = root.join("stop-interrupted");
    let out = core
        .command(binary())
        .env("PATH", relay_path)
        .env("FIXTURE_HC", hc)
        .env("FIXTURE_RECORD", &record)
        .env("FIXTURE_INTERRUPT", &interrupted)
        .args(stop)
        .arg("--record")
        .arg(&record)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", isolation::stderr(&out));
    wait(&|| interrupted.is_file());
    let stopped = read();
    assert!(stopped["controller"]["off"].is_null(), "{stopped}");
    assert_eq!(
        stopped["intents"][0]["obligations"]["signalled"], true,
        "{stopped}"
    );
    assert!(!foreground_alive());

    let wrong_core = second.cli(&reconcile, &record);
    assert_eq!(wrong_core["ok"], true, "{wrong_core}");
    assert_eq!(
        read()["intents"][0]["observation"]["cause"],
        "hc-core-mismatch",
        "{wrong_core}"
    );
    assert!(read()["controller"]["off"].is_null());
    assert_eq!(
        second.engine(&["get", "--json", address])["pid"],
        other["pid"]
    );

    let recovered = core.cli(&reconcile, &record);
    assert_eq!(recovered["ok"], true, "{recovered}");
    let finished = read();
    assert_eq!(finished["intents"][0]["outcome"], "confirmed", "{finished}");
    assert_eq!(
        finished["intents"][0]["observation"]["terminal"],
        "foreground-ended"
    );
    assert_eq!(
        finished["controller"]["off"]["generation"],
        adopted["result"]["generation"]
    );
    assert_eq!(
        core.engine(&["get", "--json", address])["pid"],
        detail["pid"]
    );
    let status = second.cli(&["controller", "status"], &record);
    assert_eq!(status["result"]["live"], false, "{status}");
}

#[cfg(unix)]
impl Drop for PrivateHerdr {
    fn drop(&mut self) {
        let _ = self.command("hc").args(["server", "stop"]).output();
    }
}

#[cfg(unix)]
fn standalone_reply(command: &mut Command, arguments: &[&str], record: &Path) -> serde_json::Value {
    let out = command
        .args(arguments)
        .arg("--record")
        .arg(record)
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|error| panic!("{arguments:?}: {error}: {}", isolation::stderr(&out)))
}

#[cfg(unix)]
fn standalone_intent(
    cwd: &Path,
    harness: agent_runtime::Harness,
    home: &Path,
    program: &Path,
    session_id: &str,
) -> PathBuf {
    let path = cwd.join("intent.json");
    std::fs::write(
        &path,
        serde_json::json!({
            "harness": harness, "home": home, "cwd": cwd, "program": program,
            "session_id": harness.fixes_session_id().then_some(session_id),
        })
        .to_string(),
    )
    .unwrap();
    path
}

#[cfg(unix)]
fn standalone_wait<T>(what: &str, mut read: impl FnMut() -> Option<T>) -> T {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Some(value) = read() {
            return value;
        }
        assert!(std::time::Instant::now() < deadline, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[cfg(unix)]
fn herdr_available() -> bool {
    Command::new("hc")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

#[cfg(unix)]
fn standalone_herdr_launch(
    core: &PrivateHerdr,
    cwd: &Path,
    program: &Path,
    home: &Path,
    id: &str,
    record: &Path,
) -> serde_json::Value {
    let intent = standalone_intent(cwd, agent_runtime::Harness::Claude, home, program, id);
    let launched = core.cli(
        &[
            "launch",
            "--intent",
            intent.to_str().unwrap(),
            "--window-name",
            "fixture",
        ],
        record,
    );
    assert_eq!(
        launched["ok"],
        true,
        "{launched}\n{}\n{:?}",
        core.engine(&["ls", "--json"]),
        std::fs::read_to_string(core.root.path().join("guard-stderr"))
    );
    launched["result"]["pane"].clone()
}

/// The shipping commands see the same screen, foreground, and native
/// transcript on both hosts. The stubs write the formats of the native
/// captures in fixtures/load. Only Claude takes a fixed launch ID.
#[test]
#[cfg(unix)]
fn standalone_host_matrix_uses_each_harness_native_receipt() {
    use agent_runtime::{Harness, launch::shell_quote, session};
    use serde_json::json;

    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let tmux = PrivatePane::start(&root);
    let herdr = herdr_available().then(|| {
        let core = PrivateHerdr::start();
        core.guard();
        core
    });
    for host in ["tmux", "herdr"] {
        if host == "herdr" && herdr.is_none() {
            continue;
        }
        for (harness, capture) in [
            (Harness::Claude, include_str!("fixtures/claude-idle.txt")),
            (Harness::Codex, include_str!("fixtures/codex-idle.txt")),
            (Harness::Copilot, include_str!("fixtures/copilot-idle.txt")),
            (Harness::Pi, PI_IDLE),
        ] {
            let name = harness.name();
            let cwd = root.join(format!("{host}-{name}"));
            let home = cwd.join("home");
            std::fs::create_dir_all(&home).unwrap();
            if harness == Harness::Claude {
                plant_login(&home);
            }
            let id = format!("fixture-{host}-{name}");
            let text = format!("one {name} turn from {host}");
            let (file, first, turn) = match harness {
                Harness::Claude => (
                    home.join("projects")
                        .join(session::claude_slug(&cwd))
                        .join(format!("{id}.jsonl")),
                    json!({"type":"permission-mode", "permissionMode":"bypassPermissions", "sessionId":id, "cwd":cwd}),
                    json!({"type":"user", "message":{"role":"user", "content":text}, "sessionId":id, "cwd":cwd}),
                ),
                Harness::Codex => (
                    home.join("sessions/2026/11/23")
                        .join(format!("rollout-fixture-{id}.jsonl")),
                    json!({"type":"session_meta", "payload":{"id":id, "cwd":cwd, "parent_thread_id":null, "source":"cli"}}),
                    json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","content":[{"type":"text","text":text}]}}}),
                ),
                Harness::Copilot => (
                    home.join("session-state").join(&id).join("workspace.yaml"),
                    json!({"type":"session.start", "data":{"sessionId":id, "version":1, "producer":"copilot-agent"}}),
                    json!({"type":"user.message", "data":{"content":text, "interactionId":"fixture-turn"}}),
                ),
                Harness::Pi => (
                    home.join("sessions")
                        .join(session::pi_slug(&cwd))
                        .join(format!("fixture_{id}.jsonl")),
                    json!({"type":"session", "version":3, "id":id, "cwd":cwd}),
                    json!({"type":"message", "id":"fixture-turn", "message":{"role":"user","content":[{"type":"text","text":text}]}}),
                ),
            };
            let rows = if harness == Harness::Copilot {
                file.with_file_name("events.jsonl")
            } else {
                file.clone()
            };
            let workspace = if harness == Harness::Copilot {
                format!(
                    "printf '%s\\n' {} > {}\n",
                    shell_quote(&format!("id: {id}\ncwd: {}", cwd.display())),
                    shell_quote(&file.display().to_string())
                )
            } else {
                String::new()
            };
            // Keep the captured composer and footer inside both test PTYs.
            let screen = cwd.join("screen");
            let footer = capture.lines().rev().take(5).collect::<Vec<_>>();
            let footer = footer
                .into_iter()
                .rev()
                .map(|line| {
                    let row = if harness == Harness::Pi && line.starts_with("~/") {
                        "~/fixture (main)"
                    } else {
                        line.trim_end_matches(' ')
                    };
                    row.chars().take(72).collect::<String>() + "\n"
                })
                .collect::<String>();
            std::fs::write(&screen, footer).unwrap();
            let program = cwd.join(name);
            let pid_file = cwd.join("harness.pid");
            write_executable(
                &program,
                format!(
                    "#!/bin/bash\nmkdir -p {parent}\nprintf '%s\\n' {first} > {rows}\n{workspace}printf '%s\\n' \"$$\" > {pid}\ncat {screen}\nwhile IFS= read -r line; do\n  if [ \"$line\" = {text} ]; then printf '%s\\n' {turn} >> {rows}; fi\ndone\n",
                    parent = shell_quote(&rows.parent().unwrap().display().to_string()),
                    first = shell_quote(&first.to_string()),
                    rows = shell_quote(&rows.display().to_string()),
                    pid = shell_quote(&pid_file.display().to_string()),
                    screen = shell_quote(&screen.display().to_string()),
                    text = shell_quote(&text),
                    turn = shell_quote(&turn.to_string()),
                ),
            );
            let intent = standalone_intent(&cwd, harness, &home, &program, &id);
            let record = cwd.join("launch.json");
            let command = || {
                if host == "herdr" {
                    herdr.as_ref().unwrap().command(binary())
                } else {
                    let mut command = isolation::program(binary());
                    command.env("AGENT_RUNTIME_HOST", "tmux");
                    command
                }
            };
            let mut launch = vec![
                "launch",
                "--intent",
                intent.to_str().unwrap(),
                "--window-name",
                name,
            ];
            if host == "tmux" {
                launch.extend([
                    "--socket",
                    tmux.socket.to_str().unwrap(),
                    "--session",
                    &tmux.session,
                ]);
            }
            let launched = standalone_reply(&mut command(), &launch, &record);
            assert_eq!(launched["ok"], true, "{host}/{name}: {launched}");
            let pid: u32 = standalone_wait("the stub writes its PID", || {
                std::fs::read_to_string(&pid_file).ok()?.trim().parse().ok()
            });
            let seen = standalone_wait(&format!("{host}/{name}: idle and bound"), || {
                let reply = standalone_reply(&mut command(), &["inspect"], &record);
                assert_eq!(reply["ok"], true, "{host}/{name}: {reply}");
                let result = reply["result"].clone();
                (result["state"]["state"] == "idle" && result["native_session"]["id"] == id)
                    .then_some(result)
            });
            assert_eq!(seen["harness_process"]["pid"], pid, "{host}/{name}: {seen}");
            assert_eq!(
                seen["harness_process"]["start"],
                identity_reading(pid)["start"]
            );
            assert_eq!(
                seen["native_session"]["file"],
                json!(file),
                "{host}/{name}: {seen}"
            );
            let probe = standalone_reply(&mut command(), &["deliver", "--no-paste"], &record);
            assert_eq!(probe["result"]["turns"], 0, "{host}/{name}: {probe}");
            let sent = standalone_reply(
                &mut command(),
                &[
                    "deliver",
                    "--line",
                    &text,
                    "--turns-before",
                    "0",
                    "--bound-secs",
                    "3",
                ],
                &record,
            );
            assert_eq!(
                sent["result"]["delivery"], "confirmed",
                "{host}/{name}: {sent}"
            );
            assert_eq!(sent["result"]["file"], json!(file), "{host}/{name}: {sent}");
            assert_eq!(sent["result"]["turns_after"], 1, "{host}/{name}: {sent}");
            assert_eq!(
                session::user_texts_after(harness, &file, 0).unwrap(),
                [text]
            );
            let stopped = standalone_reply(&mut command(), &["stop"], &record);
            assert_eq!(
                stopped["result"]["stop"]["outcome"], "stopped",
                "{host}/{name}: {stopped}"
            );
            let identity = serde_json::from_value(seen["harness_process"].clone()).unwrap();
            standalone_wait(&format!("{host}/{name}: exact foreground stopped"), || {
                matches!(
                    agent_runtime::process::still_runs(&identity),
                    agent_runtime::reading::Reading::Gone
                )
                .then_some(())
            });
        }
    }
}

/// One hc relay for losing a launch acknowledgement or delaying a delivery
/// reply. Calls still go to the fixture's real core.
#[cfg(unix)]
struct HerdrRelay {
    path: std::ffi::OsString,
    executable: PathBuf,
    seen: PathBuf,
    release: PathBuf,
    sent: PathBuf,
}

#[cfg(unix)]
impl HerdrRelay {
    fn new(root: &Path) -> Option<Self> {
        let path = std::env::var_os("PATH")?;
        let executable = std::env::split_paths(&path)
            .map(|dir| dir.join("hc"))
            .find(|file| file.is_file())?;
        let dir = root.join("relay");
        std::fs::create_dir(&dir).unwrap();
        write_executable(
            &dir.join("hc"),
            r#"#!/usr/bin/env python3
import json, os, subprocess, sys, time
from pathlib import Path
mode = os.environ["FIXTURE_REPLY"]
if mode == "core-unavailable":
    sys.stderr.write("fixture original core unavailable\n")
    sys.exit(1)
guarded = False
with subprocess.Popen([os.environ["FIXTURE_HC"], "connect"], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as core:
    try:
        for line in sys.stdin.buffer:
            req = json.loads(line)
            method = req["method"]
            if method == "terminal.run" and mode == "refuse":
                sys.stdout.write(json.dumps({"jsonrpc":"2.0", "id":req["id"],
                    "error":{"code":-32000, "message":"no holder: fixture holder startup failed",
                    "data":{"kind":"unavailable", "hint":"run hc server restart on this machine, then retry; see holder.log and core.log in the state directory"}}}) + "\n")
                sys.stdout.flush()
                break
            if method == "terminal.send":
                Path(os.environ["FIXTURE_SENT"]).write_bytes(line)
            core.stdin.write(line)
            core.stdin.flush()
            reply = core.stdout.readline()
            result = json.loads(reply).get("result")
            if method == "server.status":
                guarded = True
            if method == "terminal.keys" and mode == "drop-key" and result is not None:
                Path(os.environ["FIXTURE_SEEN"]).write_bytes(reply)
                break
            if method == "terminal.run" and mode in ("drop", "save-failed"):
                with Path(os.environ["FIXTURE_SEEN"]).open("a") as seen:
                    seen.write(json.dumps(result) + "\n")
                if mode == "save-failed":
                    sys.stdout.write(json.dumps({"jsonrpc":"2.0", "id":req["id"],
                        "error":{"code":-32000, "message":"cannot save terminals: fixture write failed; the operation may already have completed",
                        "data":{"kind":"unavailable", "hint":"check the terminal and disk before retrying"}}}) + "\n")
                    sys.stdout.flush()
                break
            pause = (mode == "foreground" and method == "terminal.get" and guarded
                     or mode == "accepted" and method == "terminal.send")
            if pause and result is not None:
                Path(os.environ["FIXTURE_SEEN"]).write_bytes(reply)
                deadline = time.monotonic() + 8
                while not Path(os.environ["FIXTURE_RELEASE"]).exists():
                    if time.monotonic() >= deadline:
                        raise TimeoutError("fixture did not release this reply")
                    time.sleep(0.01)
            sys.stdout.buffer.write(reply)
            sys.stdout.buffer.flush()
    finally:
        core.terminate()
"#,
        );
        let path =
            std::env::join_paths(std::iter::once(dir).chain(std::env::split_paths(&path))).unwrap();
        Some(Self {
            path,
            executable,
            seen: root.join("relay-reply.jsonl"),
            release: root.join("relay-release"),
            sent: root.join("relay-send.json"),
        })
    }

    fn command(&self, core: &PrivateHerdr, mode: &str) -> Command {
        let mut command = core.command(binary());
        command
            .env("PATH", &self.path)
            .env("FIXTURE_HC", &self.executable)
            .env("FIXTURE_REPLY", mode)
            .env("FIXTURE_SEEN", &self.seen)
            .env("FIXTURE_RELEASE", &self.release)
            .env("FIXTURE_SENT", &self.sent);
        command
    }

    fn paused_reply(&self) -> serde_json::Value {
        standalone_wait("the relay received the selected core reply", || {
            serde_json::from_slice(&std::fs::read(&self.seen).ok()?).ok()
        })
    }

    fn release(&self) {
        std::fs::write(&self.release, "").unwrap();
    }
}

/// A Claude test program with an already identifiable, zero-turn native file.
#[cfg(unix)]
fn standalone_claude_program(cwd: &Path, home: &Path, id: &str, body: &str) -> (PathBuf, PathBuf) {
    use agent_runtime::{launch::shell_quote, session::claude_slug};
    use serde_json::json;

    plant_login(home);
    let project = home.join("projects").join(claude_slug(cwd));
    let transcript = project.join(format!("{id}.jsonl"));
    let program = cwd.join("claude");
    write_executable(
        &program,
        format!(
            "#!/bin/bash\nmkdir -p {project}\nprintf '%s\\n' {row} > {file}\nstty -echo\nprintf '❯\u{a0}\\n  ? for shortcuts\\n'\n{body}\n",
            project = shell_quote(&project.display().to_string()),
            row = shell_quote(
                &json!({"type":"permission-mode", "sessionId":id, "cwd":cwd}).to_string()
            ),
            file = shell_quote(&transcript.display().to_string()),
        ),
    );
    (program, transcript)
}

#[test]
#[cfg(unix)]
fn managed_herdr_keeps_the_guard_in_charge_after_program_and_holder_loss() {
    use agent_runtime::{Harness, launch::shell_quote, session};
    use serde_json::{Value, json};

    if !herdr_available() {
        return;
    }
    for loss in ["program", "holder"] {
        let core = PrivateHerdr::start();
        let cwd = core.root.path().canonicalize().unwrap();
        let home = cwd.join("home");
        std::fs::create_dir(&home).unwrap();
        plant_login(&home);
        let guard = core.root.path().join(".local/bin/agent-terminal-shell");
        let start = cwd.join("guard-start");
        let recovery = cwd.join("guard-recovery");
        let recovered_input = cwd.join("recovered-input");
        let input = cwd.join("original-input");
        let guard_log = cwd.join("harness-mark");
        let q = |path: &Path| shell_quote(path.to_str().unwrap());
        write_executable(
            &guard,
            format!(
                r#"#!/bin/sh
if [ "${{AGENT_RUNTIME_MANAGED-}}" = 1 ] && [ "$1" = --first-start ] && [ "$2" = -- ]; then
    printf '%s\n' "$0" "$AGENT_RUNTIME_MANAGED" "$@" > {start}
    shift 2
    unset AGENT_RUNTIME_MANAGED
    exec "$@" 2>>"$HOME/guard-stderr"
fi
printf '%s\n' "$0" "${{AGENT_RUNTIME_MANAGED-unset}}" "$#" "$$" > {recovery}
stty -echo
if IFS= read -r line; then printf '%s\n' "$line" > {recovered_input}; fi
exec sleep 60
"#,
                start = q(&start),
                recovery = q(&recovery),
                recovered_input = q(&recovered_input),
            ),
        );
        core.config(&format!("shell = {}\nnotes = false\n", json!([guard])));
        core.engine(&["server", "restart", "--json"]);

        let program = cwd.join("claude");
        let transcripts = home.join("projects").join(session::claude_slug(&cwd));
        let cwd_json = shell_quote(&json!(cwd).to_string());
        let pending_line = "accepted delivery with no native answer";
        let opening_line = "opening managed turn";
        let resumed_line = "resumed managed turn";
        write_executable(
            &program,
            format!(
                r#"#!/bin/bash
while [ "$#" -gt 0 ]; do
    case "$1" in
        --session-id|--resume) id=$2; shift ;;
    esac
    shift
done
[ -n "$id" ] || exit 51
mkdir -p {transcripts}
file={transcripts}/"$id.jsonl"
if [ ! -f "$file" ]; then
    printf '{{"type":"permission-mode","permissionMode":"bypassPermissions","sessionId":"%s","cwd":%s}}\n' "$id" {cwd_json} > "$file"
fi
printf '%s %s\n' "${{AGENT_RUNTIME_MANAGED-unset}}" "${{CLAUDE_CODE_CHILD_SESSION-unset}}" >> {guard_log}
stty -echo
printf '❯ \n  ? for shortcuts\n'
while IFS= read -r line; do
    case "$line" in
        {pending}) printf '%s\n' "$line" > {input} ;;
        {opening}|{resumed})
            printf '{{"type":"user","message":{{"role":"user","content":"%s"}}}}\n' "$line" >> "$file"
            printf '%s\n' {answer} >> "$file"
            printf '❯ \n  ? for shortcuts\n'
            ;;
    esac
done
"#,
                transcripts = q(&transcripts),
                guard_log = q(&guard_log),
                input = q(&input),
                pending = shell_quote(pending_line),
                opening = shell_quote(opening_line),
                resumed = shell_quote(resumed_line),
                answer = shell_quote(
                    r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"turn answered"}]}}"#
                ),
            ),
        );
        let record = agent_runtime::record::fleet_path(&cwd);
        let brief = cwd.join("brief.md");
        let handoff = cwd.join("handoff.md");
        let request = cwd.join("request.json");
        let mail = cwd.join("mail");
        std::fs::write(&record, "{}\n").unwrap();
        std::fs::write(&handoff, "Start here: generation=0\n").unwrap();
        write_executable(&mail, "#!/bin/sh\nprintf '%s\\n' '{\"ok\":true}'\n");
        let read_record =
            || serde_json::from_slice::<Value>(&std::fs::read(&record).unwrap()).unwrap();
        let open = |pending: &Value, line, generation| {
            std::fs::write(&brief, format!("{line}\n")).unwrap();
            std::fs::write(
                &request,
                json!({"controller":pending,"brief_file":brief}).to_string(),
            )
            .unwrap();
            let output = core
                .command(binary())
                .env(
                    "AGENT_RUNTIME_HARNESS_BINARIES",
                    format!("claude={}", program.display()),
                )
                .env("AGENT_RUNTIME_TMUX_VERIFY_SECS", "6")
                .args(["controller", "start", "--effect-exit", "--record"])
                .arg(&record)
                .arg("--request")
                .arg(&request)
                .arg("--mail-program")
                .arg(&mail)
                .arg("--mail-root")
                .arg(&cwd)
                .output()
                .unwrap();
            let state = read_record();
            assert!(
                output.status.success(),
                "{loss}: {}\n{}\n{state}",
                String::from_utf8_lossy(&output.stdout),
                isolation::stderr(&output),
            );
            assert_eq!(state["controller"]["generation"], generation, "{state}");
            state["controller"].clone()
        };
        let original = open(
            &json!({"harness":"claude","account":home,"cwd":cwd,"permission":"bypass","handoff":handoff,"repo":"owner/repo"}),
            opening_line,
            1,
        );
        let inputs = cwd.join(".cache/kendex/pi-sign-in");
        assert!(std::fs::read_dir(inputs).unwrap().next().is_none());
        let saved = &original["herdr"];
        let address = saved["terminal"]["address"].as_str().unwrap();
        let detail = || core.engine(&["get", "--json", address]);
        let opened = detail();
        assert_eq!(opened["keep"], true, "{opened}");
        assert_eq!(opened["pid"], saved["original"]["pid"], "{opened}");
        let argv = opened["argv"].as_array().unwrap();
        assert_eq!(
            argv[..4],
            [
                json!(guard),
                json!("--first-start"),
                json!("--"),
                json!("/bin/sh")
            ]
        );
        let attempt = argv.last().unwrap();
        assert!(attempt.as_str().is_some_and(|token| token.contains('-')));
        assert_eq!(opened["labels"]["kendex.attempt"], *attempt);
        assert_eq!(opened["labels"]["kendex.launch"], "1", "{opened}");
        assert_eq!(opened["labels"]["kendex.repo"], "owner/repo", "{opened}");
        let observed = std::fs::read_to_string(&start).unwrap();
        let expected = argv
            .iter()
            .map(|word| word.as_str().unwrap())
            .collect::<Vec<_>>();
        let (entry, call) = expected.split_first().unwrap();
        assert_eq!(observed, format!("{entry}\n1\n{}\n", call.join("\n")));
        assert_eq!(
            std::fs::read_to_string(&guard_log).unwrap(),
            "unset unset\n"
        );
        let id = original["session_id"].as_str().unwrap();
        let transcript = transcripts.join(format!("{id}.jsonl"));
        let turns = || session::user_texts_after(Harness::Claude, &transcript, 0).unwrap();
        assert_eq!(turns(), [opening_line]);

        let wait_for_recovery = || {
            standalone_wait("the original address has a fresh guard witness", || {
                let recovered = detail();
                let pid = recovered["pid"].as_u64()?;
                if recovered["pid"] == saved["original"]["pid"] {
                    return None;
                }
                let witness = std::fs::read_to_string(&recovery).ok()?;
                let expected = format!("{}\n1\n0\n{pid}\n", guard.display());
                (witness == expected).then_some(recovered)
            })
        };
        let deliver = |line| {
            let output = core
                .command(binary())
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
                .arg(&record)
                .output()
                .unwrap();
            serde_json::from_slice::<Value>(&output.stdout)
                .unwrap_or_else(|error| panic!("{loss}: {error}: {}", isolation::stderr(&output)))
        };
        let answer = std::thread::scope(|scope| {
            let sending = scope.spawn(|| deliver(pending_line));
            standalone_wait(
                "the original harness received the accepted delivery",
                || (std::fs::read_to_string(&input).ok()?.trim() == pending_line).then_some(()),
            );
            kill_herdr_fixture_process(&core, saved, loss == "holder");
            if loss == "holder" {
                let lost = standalone_wait("the core reports the real holder loss", || {
                    let observed = detail();
                    (observed["reason"] == "holder_lost").then_some(observed)
                });
                assert!(lost["pid"].is_null(), "{lost}");
            } else {
                let recovered = wait_for_recovery();
                assert_eq!(recovered["argv"], json!([guard]));
                assert_eq!(recovered["labels"]["kendex.attempt"], *attempt);
            }
            sending.join().unwrap()
        });
        assert_eq!(answer["result"]["delivery"], "unconfirmed", "{answer}");
        assert_eq!(answer["result"]["cause"], "pane-gone", "{answer}");
        assert_eq!(answer["result"]["turns_before"], 1, "{answer}");
        assert_eq!(
            core.cli(&["controller", "status"], &record)["result"]["live"],
            false
        );
        assert_eq!(read_record()["controller"]["herdr"], *saved);
        let fresh_line = "fresh delivery must not cross the dead binding";
        let refused = deliver(fresh_line);
        assert_eq!(
            refused["refusal"]["key"], "hc-program-mismatch",
            "{refused}"
        );
        assert!(!recovered_input.exists());
        assert_eq!(turns(), [opening_line]);

        if loss == "holder" {
            core.engine(&["server", "restart", "--json"]);
            let recovered = wait_for_recovery();
            assert_eq!(recovered["argv"], json!([guard]));
            assert_eq!(recovered["labels"]["kendex.attempt"], *attempt);
        }
        let resume = core.cli(&["controller", "successor", "--resume"], &record);
        assert_eq!(resume["result"]["successor"]["resume"], id, "{resume}");
        let next = open(&resume["result"]["successor"], resumed_line, 2);
        assert_ne!(next["herdr"]["terminal"]["address"], json!(address));
        let next_address = next["herdr"]["terminal"]["address"].as_str().unwrap();
        let next_detail = core.engine(&["get", "--json", next_address]);
        assert_ne!(next_detail["labels"]["kendex.attempt"], *attempt);
        // The resumed successor's request names no repository.
        assert_eq!(next_detail["labels"]["kendex.launch"], "1", "{next_detail}");
        assert!(
            next_detail["labels"].get("kendex.repo").is_none(),
            "{next_detail}"
        );
        assert_eq!(next["session_id"], id);
        assert_eq!(
            std::fs::read_to_string(&guard_log).unwrap(),
            "unset unset\nunset unset\n"
        );
        assert_eq!(turns(), [opening_line, resumed_line]);
        assert!(!recovered_input.exists());
    }
}

#[cfg(unix)]
fn kill_herdr_fixture_process(core: &PrivateHerdr, pane: &serde_json::Value, holder: bool) {
    use agent_runtime::{process, reading::Reading};

    let original: process::Identity = serde_json::from_value(pane["original"].clone()).unwrap();
    assert!(matches!(process::still_runs(&original), Reading::Live(_)));
    let victim = if holder {
        let status = core.engine(&["server", "status", "--json"]);
        assert_eq!(
            status["core"]["id"], pane["terminal"]["core"]["id"],
            "{status}"
        );
        let pid = u32::try_from(status["holder"]["pid"].as_u64().unwrap()).unwrap();
        let row = process::table()
            .unwrap()
            .into_iter()
            .find(|row| row.pid == original.pid)
            .unwrap();
        assert_eq!(row.ppid, pid, "{status}");
        let Reading::Live(holder) = process::identity(pid) else {
            panic!("the private terminal's holder must be live: {status}");
        };
        holder
    } else {
        original
    };
    assert!(matches!(process::still_runs(&victim), Reading::Live(_)));
    assert!(
        Command::new("kill")
            .args(["-KILL", &victim.pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
#[cfg(unix)]
fn standalone_herdr_refuses_a_replaced_foreground_at_the_input_boundary() {
    use agent_runtime::launch::shell_quote;
    use serde_json::json;

    if !herdr_available() {
        return;
    }
    let core = PrivateHerdr::start();
    core.guard();
    let cwd = core.root.path().canonicalize().unwrap();
    let relay = HerdrRelay::new(&cwd).unwrap();
    let home = cwd.join("home");
    let switch = cwd.join("switch-foreground");
    let ready = cwd.join("replacement-pid");
    let captured = cwd.join("replacement-input");
    let id = "original-foreground";
    let (program, transcript) = standalone_claude_program(
        &cwd,
        &home,
        id,
        &format!(
            "while [ ! -f {} ]; do sleep 0.02; done",
            shell_quote(&switch.display().to_string()),
        ),
    );
    let replacement = cwd.join("replacement");
    write_executable(
        &replacement,
        format!(
            "#!/bin/bash\nprintf '❯\u{a0}\\n  ? for shortcuts\\n'\nprintf '%s\\n' \"$$\" > {ready}\nIFS= read -r line && printf '%s\\n' \"$line\" > {captured}\nread -r _\n",
            ready = shell_quote(&ready.display().to_string()),
            captured = shell_quote(&captured.display().to_string()),
        ),
    );
    let wrapper = cwd.join("fixture-supervisor");
    write_executable(
        &wrapper,
        format!(
            "#!/usr/bin/env python3\nimport subprocess, sys\nsubprocess.run([{program:?}] + sys.argv[1:], check=True)\nsubprocess.run([{replacement:?}], check=True)\n",
        ),
    );
    let record = cwd.join("record.json");
    let pane = standalone_herdr_launch(&core, &cwd, &wrapper, &home, id, &record);
    let address = pane["terminal"]["address"].as_str().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
    let seen = loop {
        let reply = core.cli(&["inspect"], &record);
        if reply["result"]["state"]["state"] == "idle" {
            break reply["result"].clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{reply}\n{}",
            core.engine(&["get", "--json", address])
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert_ne!(seen["harness_process"], pane["original"], "{seen}");
    let old_foreground = serde_json::from_value(seen["harness_process"].clone()).unwrap();
    let line = "foreign foreground sentinel";

    let refused = std::thread::scope(|scope| {
        let delivery = scope.spawn(|| {
            standalone_reply(
                &mut relay.command(&core, "foreground"),
                &["deliver", "--line", line, "--bound-secs", "0"],
                &record,
            )
        });
        let held = relay.paused_reply();
        assert_eq!(held["result"]["pid"], pane["original"]["pid"], "{held}");
        std::fs::write(&switch, "").unwrap();
        let new_pid: u32 = standalone_wait("a replacement foreground took over", || {
            std::fs::read_to_string(&ready).ok()?.trim().parse().ok()
        });
        assert!(matches!(
            agent_runtime::process::still_runs(&old_foreground),
            agent_runtime::reading::Reading::Gone
        ));
        let current = core.engine(&["get", "--json", address]);
        assert_eq!(current["pid"], pane["original"]["pid"], "{current}");
        let original =
            serde_json::from_value::<agent_runtime::process::Identity>(pane["original"].clone())
                .unwrap();
        let group = agent_runtime::process::foreground_group(original.pid);
        let groups = agent_runtime::process::table().unwrap();
        let replacement_group = groups.iter().find(|row| row.pid == new_pid).unwrap().pgrp;
        assert_eq!(
            group,
            agent_runtime::reading::Reading::Live(Some(replacement_group))
        );
        relay.release();
        delivery.join().unwrap()
    });
    assert!(
        !relay.sent.exists(),
        "the replacement foreground received a send RPC: {:?}",
        std::fs::read_to_string(&relay.sent)
    );
    assert_eq!(refused["refusal"]["key"], "paste-unsent", "{refused}");
    assert_eq!(
        refused["refusal"]["fields"],
        json!([["cause", "hc-foreground-mismatch"]]),
        "{refused}"
    );
    assert!(!captured.exists(), "the replacement read input");
    assert!(!std::fs::read_to_string(&transcript).unwrap().contains(line));
}

#[test]
#[cfg(unix)]
fn standalone_herdr_keeps_engine_acceptance_separate_from_the_transcript_after_loss() {
    use agent_runtime::launch::shell_quote;
    use serde_json::json;

    if !herdr_available() {
        return;
    }
    let core = PrivateHerdr::start();
    let cwd = core.root.path().canonicalize().unwrap();
    let relay = HerdrRelay::new(&cwd).unwrap();
    let home = cwd.join("home");
    let seen_input = cwd.join("original-input");
    let terminate = cwd.join("terminate-original");
    let recovered = cwd.join("guard-input");
    core.guard_with_recovery(&format!(
        "printf 'guard recovered without a shell\\n'\nIFS= read -r line && printf '%s\\n' \"$line\" > {}\nread -r _",
        shell_quote(&recovered.display().to_string()),
    ));
    let id = "accepted-before-loss";
    let (program, transcript) = standalone_claude_program(
        &cwd,
        &home,
        id,
        &format!(
            "IFS= read -r line && printf '%s\\n' \"$line\" > {}\nwhile [ ! -f {} ]; do sleep 0.02; done\nkill -KILL \"$$\"",
            shell_quote(&seen_input.display().to_string()),
            shell_quote(&terminate.display().to_string()),
        ),
    );
    let record = cwd.join("record.json");
    let pane = standalone_herdr_launch(&core, &cwd, &program, &home, id, &record);
    let address = pane["terminal"]["address"].as_str().unwrap();
    let cursor = standalone_wait("the original turn cursor is available", || {
        let reply = core.cli(&["deliver", "--no-paste"], &record);
        reply["result"]["turns"].as_u64()
    });
    assert_eq!(cursor, 0);
    let cursor = cursor.to_string();
    let line = "engine accepted before loss";
    let (answer, replacement_pid) = std::thread::scope(|scope| {
        let delivery = scope.spawn(|| {
            standalone_reply(
                &mut relay.command(&core, "accepted"),
                &[
                    "deliver",
                    "--line",
                    line,
                    "--turns-before",
                    &cursor,
                    "--bound-secs",
                    "0",
                ],
                &record,
            )
        });
        let receipt = relay.paused_reply();
        assert!(receipt["result"]["turn"].as_u64().is_some(), "{receipt}");
        standalone_wait("the original program read the accepted input", || {
            (std::fs::read_to_string(&seen_input).ok()?.trim() == line).then_some(())
        });
        std::fs::write(&terminate, "").unwrap();
        let replacement_pid =
            standalone_wait("the configured guard recovered on the same address", || {
                let detail = core.engine(&["get", "--json", address]);
                if detail["pid"].is_number() && detail["pid"] != pane["original"]["pid"] {
                    let screen = core.command("hc").args(["read", address]).output().unwrap();
                    if String::from_utf8_lossy(&screen.stdout)
                        .contains("guard recovered without a shell")
                    {
                        return Some(detail["pid"].clone());
                    }
                }
                None
            });
        relay.release();
        (delivery.join().unwrap(), replacement_pid)
    });
    assert_eq!(answer["result"]["delivery"], "unconfirmed", "{answer}");
    assert_eq!(answer["result"]["cause"], "pane-gone", "{answer}");
    assert_eq!(answer["result"]["turns_before"], 0, "{answer}");
    let lost = core.cli(&["inspect"], &record);
    assert_eq!(lost["result"]["herdr_program"]["program"], "lost", "{lost}");
    let replay = core.cli(
        &[
            "deliver",
            "--no-paste",
            "--line",
            line,
            "--turns-before",
            &cursor,
        ],
        &record,
    );
    assert_eq!(replay["refusal"]["key"], "pane-gone", "{replay}");
    std::fs::remove_file(&relay.sent).unwrap();
    let fresh_line = "fresh delivery after recovery";
    let fresh = standalone_reply(
        &mut relay.command(&core, "observe"),
        &["deliver", "--line", fresh_line],
        &record,
    );
    assert_eq!(fresh["refusal"]["key"], "pane-gone", "{fresh}");
    assert!(
        !relay.sent.exists(),
        "the fresh delivery dispatched terminal.send"
    );
    let stopped = core.cli(&["stop"], &record);
    assert_eq!(
        stopped["result"]["stop"]["outcome"], "already-gone",
        "{stopped}"
    );
    assert_eq!(
        stopped["result"]["window"]["cause"], "hc-program-mismatch",
        "{stopped}"
    );
    assert!(!recovered.exists(), "the recovered guard read input");
    assert!(!std::fs::read_to_string(&transcript).unwrap().contains(line));
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    assert_eq!(saved["pane"]["original"], pane["original"]);
    let detail = core.engine(&["get", "--json", address]);
    assert_eq!(detail["address"], json!(address));
    assert_eq!(detail["pid"], replacement_pid, "{detail}");
    let screen = core.command("hc").args(["read", address]).output().unwrap();
    assert!(screen.status.success(), "{}", isolation::stderr(&screen));
    let screen = String::from_utf8_lossy(&screen.stdout);
    assert!(!screen.contains(line));
    assert!(!screen.contains(fresh_line));
}

#[test]
#[cfg(unix)]
fn standalone_herdr_uses_the_reread_entry_for_launch_and_recovery() {
    use agent_runtime::launch::shell_quote;
    use serde_json::{Value, json};

    if !herdr_available() {
        return;
    }
    let core = PrivateHerdr::start();
    let root = core.root.path();
    let prepare = |home: &Path| {
        let entry = home.join(".local/bin/agent-terminal-shell");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        let proof = shell_quote(home.join("guard-calls").to_str().unwrap());
        write_executable(
            &entry,
            format!(
                r#"#!/bin/sh
printf '%s|%s|%s\n' "$0" "${{AGENT_RUNTIME_MANAGED-unset}}" "${{1-none}}" >> {proof}
if [ "${{AGENT_RUNTIME_MANAGED-}}" = 1 ] && [ "$1" = --first-start ] && [ "$2" = -- ]; then
    shift 2
    unset AGENT_RUNTIME_MANAGED
    exec "$@"
fi
exec sleep 60
"#,
            ),
        );
        core.config(&format!("shell = {}\nnotes = false\n", json!([entry])));
        let output = core
            .command("hc")
            .env("HOME", home)
            .args(["server", "restart", "--fresh", "--json"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", isolation::stderr(&output));
        let restarted: Value = serde_json::from_slice(&output.stdout).unwrap();
        (entry, restarted["core"]["id"].clone())
    };
    let (first, core_id) = prepare(root);
    let cwd = root.canonicalize().unwrap();
    let home = cwd.join("harness-home");
    let kill = cwd.join("kill-original");
    let (program, _) = standalone_claude_program(
        &cwd,
        &home,
        "first",
        &format!(
            "while [ ! -f {} ]; do sleep 0.02; done\nkill -KILL \"$$\"",
            shell_quote(kill.to_str().unwrap()),
        ),
    );
    let record = cwd.join("first.json");
    let original = standalone_herdr_launch(&core, &cwd, &program, &home, "first", &record);
    let address = original["terminal"]["address"].as_str().unwrap();
    let detail = || core.engine(&["get", "--json", address]);
    assert_eq!(detail()["argv"][0], json!(first));
    let other_home = root.join("new-core-home");
    let (second, reread_id) = prepare(&other_home);
    assert_eq!(reread_id, core_id);
    assert_eq!(detail()["pid"], original["original"]["pid"]);

    let second_cwd = cwd.join("second");
    std::fs::create_dir(&second_cwd).unwrap();
    let (program, _) = standalone_claude_program(&second_cwd, &home, "second", "exec sleep 60");
    let next = standalone_herdr_launch(
        &core,
        &second_cwd,
        &program,
        &home,
        "second",
        &cwd.join("second.json"),
    );
    let next_address = next["terminal"]["address"].as_str().unwrap();
    let next_detail = core.engine(&["get", "--json", next_address]);
    assert_eq!(next_detail["argv"][0], json!(second));
    assert_eq!(next_detail["argv"][1], "--first-start");
    std::fs::write(kill, "").unwrap();
    let expected = format!(
        "{}|1|--first-start\n{}|1|none\n",
        second.display(),
        second.display()
    );
    standalone_wait(
        "the same kept terminal reports a new pid and uses the new entry without first-start",
        || {
            let recovered = detail();
            recovered["pid"].as_u64()?;
            if recovered["pid"] == original["original"]["pid"]
                || recovered["argv"] != json!([second])
            {
                return None;
            }
            (std::fs::read_to_string(other_home.join("guard-calls")).ok()? == expected)
                .then_some(recovered)
        },
    );
    assert_eq!(
        std::fs::read_to_string(root.join("guard-calls")).unwrap(),
        format!("{}|1|--first-start\n", first.display()),
    );
}

#[test]
#[cfg(unix)]
fn standalone_herdr_distinguishes_unreadable_detail_from_a_normal_exit() {
    use agent_runtime::launch::shell_quote;

    if !herdr_available() {
        return;
    }
    let core = PrivateHerdr::start();
    core.guard();
    let cwd = core.root.path().canonicalize().unwrap();
    let home = cwd.join("home");
    let leave = cwd.join("normal-exit");
    let id = "normal-exit";
    let (program, _) = standalone_claude_program(
        &cwd,
        &home,
        id,
        &format!(
            "while [ ! -f {} ]; do sleep 0.02; done\nexit 7",
            shell_quote(&leave.display().to_string()),
        ),
    );
    let record = cwd.join("record.json");
    let pane = standalone_herdr_launch(&core, &cwd, &program, &home, id, &record);
    let unreadable = standalone_reply(
        core.command(binary())
            .env("HC_SOCKET", cwd.join("unavailable.sock")),
        &["inspect"],
        &record,
    );
    assert_eq!(
        unreadable["result"]["herdr_program"]["program"], "unreadable",
        "{unreadable}"
    );
    assert_eq!(
        unreadable["result"]["pane"]["reading"], "unreadable",
        "{unreadable}"
    );
    let live = core.cli(&["inspect"], &record);
    assert_eq!(live["result"]["herdr_program"]["program"], "live", "{live}");
    std::fs::write(leave, "").unwrap();
    let exited = standalone_wait("the real core reports the program exited", || {
        let reply = core.cli(&["inspect"], &record);
        (reply["result"]["herdr_program"]["program"] == "exited").then_some(reply)
    });
    assert_eq!(exited["result"]["herdr_program"]["code"], 7, "{exited}");
    assert_eq!(exited["result"]["pane"]["reading"], "gone", "{exited}");
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    assert_eq!(saved["pane"]["original"], pane["original"]);
}

#[test]
#[cfg(unix)]
fn standalone_herdr_reports_an_unanswered_key_as_unconfirmed() {
    if !herdr_available() {
        return;
    }
    let core = PrivateHerdr::start();
    core.guard();
    let cwd = core.root.path().canonicalize().unwrap();
    let relay = HerdrRelay::new(&cwd).unwrap();
    let home = cwd.join("home");
    let typed = cwd.join("dialog-input");
    let id = "herdr-key-unconfirmed";
    let (program, _) = standalone_claude_program(&cwd, &home, id, &recording(DIALOG, &typed));
    let record = cwd.join("record.json");
    let pane = standalone_herdr_launch(&core, &cwd, &program, &home, id, &record);
    let address = pane["terminal"]["address"].as_str().unwrap();
    standalone_wait("the original process displays its dialog", || {
        let screen = core.command("hc").args(["read", address]).output().unwrap();
        String::from_utf8_lossy(&screen.stdout)
            .contains("Do you want to proceed?")
            .then_some(())
    });
    let reply = standalone_reply(
        &mut relay.command(&core, "drop-key"),
        &["deliver", "--key", "Enter"],
        &record,
    );
    assert_eq!(reply["refusal"]["key"], "key-unconfirmed", "{reply}");
    assert!(relay.paused_reply()["result"].is_object());
    assert_eq!(typed_lines(&typed, "[]\n"), "[]\n");
}

#[test]
#[cfg(unix)]
fn standalone_herdr_checks_the_guard_core_and_original_process() {
    use agent_runtime::launch::shell_quote;

    let required = std::env::var_os("AGENT_RUNTIME_REQUIRE_HERDR_CONFINEMENT").is_some();
    if !herdr_available() {
        assert!(!required, "the Linux confinement fixture requires hc");
        return;
    }
    let core = PrivateHerdr::start();
    let root = core.root.path();
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    plant_login(&home);
    let program = turns_stub(root, &home, false);
    let source = std::fs::read_to_string(&program).unwrap().replacen(
        ": > \"$rows\"",
        "printf '{\"type\":\"user\",\"message\":{\"content\":\"opening turn\"},\"sessionId\":\"%s\",\"cwd\":\"%s\"}\\n' \"$session\" \"$PWD\" > \"$rows\"",
        1,
    );
    let work = root.join("work");
    std::fs::create_dir(&work).unwrap();
    let proof = work.join("launch-env");
    let socket_probe = work.join("socket-probe");
    let source = source.replacen("#!/bin/bash\n", &format!(
        "#!/bin/bash\nprintf '%s %s %s %s\\n' \"${{AGENT_RUNTIME_TERMINAL-unset}}\" \"${{AGENT_RUNTIME_MANAGED-unset}}\" \"${{CLAUDE_CODE_CHILD_SESSION-unset}}\" \"$(umask)\" > '{}'\n{{ if hc ls >/dev/null 2>&1; then echo open; else echo hidden; fi\nif [ -S {} ]; then echo socket; else echo masked; fi\nholder=$(find {} -maxdepth 1 -type s ! -name hc.sock -print -quit) || exit 1\nif [ -n \"$holder\" ]; then echo holder; else echo 'no holder'; fi; }} > '{}'\n", proof.display(), shell_quote(&core.socket().display().to_string()), shell_quote(&core.socket().parent().unwrap().display().to_string()), socket_probe.display()
    ), 1);
    write_executable(&program, source);
    let intent = root.join("intent.json");
    std::fs::write(
        &intent,
        serde_json::json!({
            "harness": "claude", "home": home, "cwd": root, "program": program,
            "session_id": "herdr-standalone", "repo": "owner/repo",
        })
        .to_string(),
    )
    .unwrap();
    let record = root.join("record.json");
    let launch = [
        "launch",
        "--intent",
        intent.to_str().unwrap(),
        "--window-name",
        "fixture",
    ];

    let missing = core.cli(&launch, &record);
    assert_eq!(missing["refusal"]["key"], "hc-entry-missing", "{missing}");
    core.config("shell = ['/bin/sh']\n");
    let ineligible = core.cli(&launch, &record);
    assert_eq!(
        ineligible["refusal"]["key"], "hc-entry-ineligible",
        "{ineligible}"
    );
    assert!(!record.exists());
    core.guard();
    let bad_selector = standalone_reply(
        core.command(binary())
            .env("HC_SOCKET", root.join("x".repeat(200))),
        &launch,
        &record,
    );
    assert_eq!(
        refusal_field(&bad_selector, "operation").as_deref(),
        Some("hc connect"),
        "{bad_selector}"
    );
    assert!(
        refusal_field(&bad_selector, "cause")
            .is_some_and(|cause| cause.contains("socket") && cause.contains("HC_SESSION")),
        "{bad_selector}"
    );
    let guard_config = std::fs::read_to_string(root.join("config/herdr-core/config.toml")).unwrap();
    core.config(&format!("{guard_config}headless = 'bogus'\n"));
    let invalid_config = core.cli(&launch, &record);
    assert_eq!(
        invalid_config["refusal"]["key"], "hc-launch-refused",
        "{invalid_config}"
    );
    assert_eq!(
        refusal_field(&invalid_config, "kind").as_deref(),
        Some("config"),
        "{invalid_config}"
    );
    assert!(
        refusal_field(&invalid_config, "message")
            .is_some_and(|message| message.contains("headless")),
        "{invalid_config}"
    );
    assert!(!record.exists());
    core.config(&guard_config);

    let opened = core.cli(&launch, &record);
    assert_eq!(opened["ok"], true, "{opened}");
    let pane = &opened["result"]["pane"];
    assert_eq!(pane["host"], "herdr");
    let address = pane["terminal"]["address"].as_str().unwrap();
    let labels = &core.engine(&["get", "--json", address])["labels"];
    assert_eq!(
        labels,
        &serde_json::json!({"kendex.launch": "1", "kendex.repo": "owner/repo"})
    );
    let core_id = pane["terminal"]["core"]["id"].as_str().unwrap();
    let original = &pane["original"];
    let inspect = || core.cli(&["inspect"], &record);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        let reply = inspect();
        if reply["result"]["state"]["state"] == "idle" {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{reply}");
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    assert_eq!(
        std::fs::read_to_string(&proof).unwrap(),
        format!("{core_id}/{address} unset unset 0027\n")
    );
    assert_eq!(
        std::fs::read_to_string(&socket_probe).unwrap(),
        "open\nsocket\nholder\n"
    );
    let forced = core.cli(&["deliver", "--line", "do not send", "--force"], &record);
    assert_eq!(forced["refusal"]["key"], "hc-force-unsupported", "{forced}");
    core.config("shell = ['/bin/sh']\n");
    let unguarded = core.cli(&["deliver", "--line", "do not send"], &record);
    assert_eq!(
        unguarded["refusal"]["fields"],
        serde_json::json!([["cause", "hc-entry-ineligible"]]),
        "{unguarded}"
    );
    core.guard();
    let sent = core.cli(&["deliver", "--line", "one guarded turn"], &record);
    assert_eq!(sent["result"]["delivery"], "confirmed", "{sent}");

    let second = PrivateHerdr::start();
    let wrong_core = second.cli(&["stop"], &record);
    assert_eq!(
        wrong_core["refusal"]["fields"],
        serde_json::json!([["cause", "hc-core-mismatch"]]),
        "{wrong_core}"
    );
    assert_eq!(inspect()["result"]["herdr_program"]["program"], "live");

    let stopped = core.cli(&["stop"], &record);
    assert_eq!(stopped["result"]["stop"]["outcome"], "stopped", "{stopped}");
    let after = inspect();
    assert_eq!(
        after["result"]["herdr_program"]["program"], "stopped",
        "{after}"
    );
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    assert_eq!(value["pane"]["original"], *original);

    #[cfg(target_os = "linux")]
    let confinement_available = Command::new("bwrap")
        .args(["--ro-bind", "/", "/", "--", "/bin/true"])
        .status()
        .is_ok_and(|status| status.success());
    #[cfg(target_os = "linux")]
    assert!(
        !required || confinement_available,
        "the Linux confinement fixture requires a working bwrap"
    );
    #[cfg(target_os = "linux")]
    if confinement_available {
        let mut confined: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&intent).unwrap()).unwrap();
        // This intentionally binds the parent of the core socket into the
        // sandbox. The Herdr socket mask must come after that grant.
        confined["grants"] = serde_json::json!({
            "writable": [&work, &home, core.socket().parent().unwrap()],
            "file": root.join("grants.json"),
        });
        std::fs::write(&intent, confined.to_string()).unwrap();
        std::fs::remove_file(&socket_probe).unwrap();
        let confined_record = root.join("confined.json");
        let ordinary_file = core.socket().with_file_name("not-a-socket");
        std::fs::write(&ordinary_file, "fixture data").unwrap();
        let refused = core.cli(&launch, &confined_record);
        assert_eq!(
            refused["refusal"]["key"], "hc-socket-directory-unsafe",
            "{refused}"
        );
        assert!(refusal_field(&refused, "hint").is_some());
        assert!(!confined_record.exists());
        assert!(!socket_probe.exists());

        let relay = HerdrRelay::new(root).unwrap();
        let held = standalone_reply(
            &mut relay.command(&core, "save-failed"),
            &launch,
            &confined_record,
        );
        assert_eq!(held["refusal"]["key"], "hc-launch-unconfirmed", "{held}");
        let pending = std::fs::read(&confined_record).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&pending).unwrap();
        let attempt = saved["herdr_attempt"].as_str().unwrap();
        let receipt = agent_runtime::record::receipt_path(root, attempt);
        standalone_wait("the guard's refusal receipt is present", || {
            receipt.is_file().then_some(())
        });
        let opened: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&relay.seen).unwrap()).unwrap();
        let refused_address = opened["address"].as_str().unwrap();
        standalone_wait("the guard exited on the fixture core", || {
            (core.engine(&["get", "--json", refused_address])["state"] == "finished").then_some(())
        });
        let unavailable = standalone_reply(
            &mut relay.command(&core, "core-unavailable"),
            &["inspect"],
            &confined_record,
        );
        assert_eq!(
            unavailable["refusal"]["key"], "hc-launch-unconfirmed",
            "{unavailable}"
        );
        assert_eq!(
            unavailable["refusal"]["fields"],
            serde_json::json!([["cause", "external-failed"]]),
            "{unavailable}"
        );
        assert_eq!(std::fs::read(&confined_record).unwrap(), pending);
        let confirmed = core.cli(&launch, &confined_record);
        assert_eq!(
            confirmed["refusal"]["key"], "hc-socket-directory-unsafe",
            "{confirmed}"
        );
        assert!(!confined_record.exists());
        assert!(!socket_probe.exists());
        std::fs::remove_file(&ordinary_file).unwrap();
        let launched = core.cli(&launch, &confined_record);
        assert_eq!(launched["ok"], true, "{launched}");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        let probe = loop {
            if let Ok(probe) = std::fs::read_to_string(&socket_probe)
                && probe.lines().count() == 3
            {
                break probe;
            }
            if std::time::Instant::now() >= deadline {
                let address = launched["result"]["pane"]["terminal"]["address"]
                    .as_str()
                    .unwrap();
                let screen = core.command("hc").args(["read", address]).output().unwrap();
                panic!(
                    "{launched}: {}{}\nguard stderr: {:?}",
                    String::from_utf8_lossy(&screen.stdout),
                    String::from_utf8_lossy(&screen.stderr),
                    std::fs::read_to_string(root.join("guard-stderr"))
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        };
        assert_eq!(probe, "hidden\nmasked\nno holder\n");
        let stopped = core.cli(&["stop"], &confined_record);
        assert_eq!(stopped["result"]["stop"]["outcome"], "stopped", "{stopped}");
    }
}

#[test]
#[cfg(target_os = "linux")]
fn standalone_herdr_reports_an_unreadable_copilot_token_as_a_launch_refusal() {
    if !herdr_available() {
        assert!(std::env::var_os("AGENT_RUNTIME_REQUIRE_HERDR_CONFINEMENT").is_none());
        return;
    }
    let core = PrivateHerdr::start();
    core.guard();
    let root = core.root.path();
    let work = root.join("work");
    std::fs::create_dir(&work).unwrap();
    let home = root.join("copilot-seat");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.json"), "{").unwrap();
    let program = root.join("copilot");
    write_executable(&program, "#!/bin/sh\n: > harness-started\n");
    let intent = root.join("intent.json");
    std::fs::write(
        &intent,
        serde_json::json!({
            "harness": "copilot", "home": home, "cwd": work, "program": program,
            "grants": {
                "writable": [work], "file": root.join("grants.json"),
                "copilot_token": {"program": binary(), "home": home},
            }
        })
        .to_string(),
    )
    .unwrap();
    let record = root.join("record.json");
    let reply = core.cli(
        &[
            "launch",
            "--intent",
            intent.to_str().unwrap(),
            "--window-name",
            "fixture",
        ],
        &record,
    );
    assert_eq!(reply["refusal"]["key"], "copilot-token-unread", "{reply}");
    assert!(!record.exists());
    assert!(!work.join("harness-started").exists());
}

#[test]
#[cfg(unix)]
fn standalone_herdr_recovers_a_lost_launch_reply_without_opening_again() {
    use std::os::unix::fs::PermissionsExt as _;

    if !herdr_available() {
        return;
    }
    let core = PrivateHerdr::start();
    core.guard();
    let root = core.root.path();
    let fixture_relay = HerdrRelay::new(root).unwrap();
    let opened = &fixture_relay.seen;
    let home = root.join("home");
    std::fs::create_dir(&home).unwrap();
    plant_login(&home);
    let program = turns_stub(root, &home, false);
    std::fs::create_dir(root.join("nested")).unwrap();
    let intent = root.join("intent.json");
    std::fs::write(
        &intent,
        serde_json::json!({
            "harness": "claude", "home": home, "cwd": "nested", "program": program,
            "session_id": "herdr-receipt",
        })
        .to_string(),
    )
    .unwrap();
    let record = root.join("record.json");
    let launch = [
        "launch",
        "--intent",
        intent.to_str().unwrap(),
        "--window-name",
        "fixture",
    ];
    let relay = |mode| {
        standalone_reply(
            fixture_relay.command(&core, mode).current_dir(root),
            &launch,
            &record,
        )
    };
    let refusal = relay("refuse");
    assert_eq!(refusal["refusal"]["key"], "hc-launch-refused", "{refusal}");
    assert!(!record.exists());
    assert_eq!(
        refusal["refusal"]["fields"][1],
        serde_json::json!(["kind", "unavailable"])
    );
    let lost = relay("save-failed");
    assert_eq!(lost["refusal"]["key"], "hc-launch-unconfirmed", "{lost}");
    assert_eq!(refusal_field(&lost, "kind").as_deref(), Some("unavailable"));
    assert!(
        refusal_field(&lost, "message")
            .is_some_and(|message| message.contains("fixture write failed"))
    );
    assert_eq!(
        refusal_field(&lost, "hint").as_deref(),
        Some("check the terminal and disk before retrying")
    );
    let opened_once = std::fs::read_to_string(opened).unwrap();
    let observed: serde_json::Value = serde_json::from_str(&opened_once).unwrap();
    let pending = std::fs::read(&record).unwrap();
    let mut saved: serde_json::Value = serde_json::from_slice(&pending).unwrap();
    assert_eq!(saved["pane"]["host"], "herdr-opening");
    assert_eq!(
        saved["intent"]["cwd"],
        serde_json::json!(root.canonicalize().unwrap().join("nested"))
    );
    assert!(saved["pane"].get("attempt").is_none());
    let attempt = saved["herdr_attempt"].as_str().unwrap().to_owned();
    let receipt = agent_runtime::record::receipt_path(root, &attempt);
    let input = agent_runtime::confine::pi_sign_in_backing(
        &root.join(".cache/kendex/pi-sign-in"),
        &receipt,
    )
    .join("herdr-launch");
    let mode = std::fs::metadata(&input).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !receipt.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the first-start receipt never appeared"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let original_receipt = std::fs::read(&receipt).unwrap();
    std::fs::remove_file(&receipt).unwrap();
    let retry = relay("drop");
    assert_eq!(
        retry["refusal"]["fields"],
        serde_json::json!([["cause", "receipt-missing"]]),
        "{retry}"
    );
    for args in [
        &["inspect"][..],
        &["deliver", "--line", "hold me"],
        &["stop"],
    ] {
        let held = core.cli(args, &record);
        assert_eq!(
            held["refusal"]["fields"],
            serde_json::json!([["cause", "receipt-missing"]]),
            "{held}"
        );
    }
    assert_eq!(std::fs::read(&record).unwrap(), pending);
    assert_eq!(std::fs::read_to_string(opened).unwrap(), opened_once);

    std::fs::write(&receipt, b"{broken").unwrap();
    let malformed = core.cli(&["inspect"], &record);
    assert_eq!(
        malformed["refusal"]["fields"],
        serde_json::json!([["cause", "receipt-invalid"]]),
        "{malformed}"
    );
    std::fs::remove_file(&receipt).unwrap();
    std::fs::create_dir(&receipt).unwrap();
    let unreadable = core.cli(&["inspect"], &record);
    assert_eq!(
        refusal_field(&unreadable, "cause").as_deref(),
        Some("receipt-unreadable"),
        "{unreadable}"
    );
    std::fs::remove_dir(&receipt).unwrap();
    assert_eq!(std::fs::read(&record).unwrap(), pending);

    // Matching metadata and a local address alone do not identify the
    // original program. The running core still holds its original argv.
    let bad_attempt = "1-1";
    saved["herdr_attempt"] = bad_attempt.into();
    let mut stale: serde_json::Value = serde_json::from_slice(&original_receipt).unwrap();
    stale["intent"] = bad_attempt.into();
    std::fs::write(
        agent_runtime::record::receipt_path(root, bad_attempt),
        stale.to_string(),
    )
    .unwrap();
    let stale_bytes = serde_json::to_vec(&saved).unwrap();
    std::fs::write(&record, &stale_bytes).unwrap();
    let held = core.cli(&["inspect"], &record);
    assert_eq!(
        refusal_field(&held, "cause").as_deref(),
        Some("hc-launch-identity-unreadable"),
        "{held}"
    );
    assert_eq!(std::fs::read(&record).unwrap(), stale_bytes);

    std::fs::write(&record, &pending).unwrap();
    std::fs::write(&receipt, &original_receipt).unwrap();
    let second = PrivateHerdr::start();
    let neighbour = second.engine(&["run", "--json", "--bg", "--", "/bin/sleep", "30"]);
    assert_eq!(neighbour["address"], observed["address"]);
    let address = neighbour["address"].as_str().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    let neighbour = loop {
        let detail = second.engine(&["get", "--json", address]);
        if detail["pid"].is_number() {
            break detail;
        }
        assert!(std::time::Instant::now() < deadline, "{detail}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let mismatch = second.cli(&["stop"], &record);
    assert_eq!(
        mismatch["refusal"]["fields"],
        serde_json::json!([["cause", "hc-core-mismatch"]]),
        "{mismatch}"
    );
    assert_eq!(std::fs::read(&record).unwrap(), pending);
    assert_eq!(
        second.engine(&["get", "--json", address])["pid"],
        neighbour["pid"]
    );
    let mut extended: serde_json::Value = serde_json::from_slice(&pending).unwrap();
    extended["future_field"] = "preserved".into();
    std::fs::write(&record, extended.to_string()).unwrap();
    let recovered = relay("drop");
    assert_eq!(recovered["ok"], true, "{recovered}");
    assert_eq!(
        recovered["result"]["pane"]["terminal"]["address"],
        observed["address"]
    );
    assert_eq!(
        recovered["result"]["pane"]["original"]["pid"],
        observed["pid"]
    );
    assert_eq!(std::fs::read_to_string(opened).unwrap(), opened_once);
    assert!(!receipt.exists());
    assert!(!input.exists());
    let published: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    assert_eq!(published["herdr_attempt"], attempt);
    assert_eq!(published["future_field"], "preserved");
    assert!(published["pane"].get("attempt").is_none());
    assert!(recovered["result"].get("herdr_attempt").is_none());
    let inspected = core.cli(&["inspect"], &record);
    assert_eq!(
        inspected["result"]["herdr_program"]["program"], "live",
        "{inspected}"
    );
    let stopped = core.cli(&["stop"], &record);
    assert_eq!(stopped["result"]["stop"]["outcome"], "stopped", "{stopped}");
}

/// The judge reads drawn rows, not joined lines. A harness-named process
/// holds the pane and has drawn an echo of the launch line that fills its
/// last row exactly, then its composer on the next row: the way a readline
/// shell's echo of a typed launch line lands when (prompt + line) is a
/// multiple of the pane width. tmux flags that next row as the echo's
/// wrapped continuation, so a `-J` capture appends the composer to the echo
/// and no line starts with it, while the row capture keeps it its own row.
/// `inspect` reads the pane idle; the same pane's joined capture judges
/// unjudged, which names the mechanism the row read avoids.
#[test]
#[cfg(unix)]
fn a_composer_row_after_an_echo_that_fills_its_row_exactly_reads_idle() {
    use agent_runtime::Harness;
    use agent_runtime::observe::{ProcessReading, State, judge};
    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    let width = pane.width();
    // A launch line's echo of exactly the pane width: the marker, a blank
    // and the line, padded to the width in single-cell characters.
    let echo = format!(
        "\u{276f} {:x<w$}",
        "exec claude --session-id 0f6e2c1a-7d1b-4a0e-9f3c-2b5d8e1f4a6c",
        w = width - 2
    );
    assert_eq!(echo.chars().count(), width);
    let composer = "\u{276f}\u{a0}";
    // The stub stands as the harness: it writes the echo with no newline,
    // so its composer's first glyph forces tmux's autowrap and the wrapped
    // flag on the echo's row.
    pane.run_stub(
        dir.path(),
        "claude",
        &format!("printf '%s' '{echo}'\nprintf '%s\\n  ? for shortcuts\\n' '{composer}'\n"),
    );
    let rows = pane.await_row(&|l| l == composer);
    // The plant reached the bound: the echo is one whole row, the composer
    // the next, and the joined capture of the same pane runs them together.
    assert!(rows.lines().any(|l| l == echo), "{rows}");
    let joined = pane.screen(true);
    let run_together = format!("{echo}{composer}");
    assert!(joined.lines().any(|l| l == run_together), "{joined}");
    assert!(!joined.lines().any(|l| l.starts_with(composer)), "{joined}");
    assert!(matches!(
        judge(&joined, Harness::Claude, &ProcessReading::HarnessUp, None),
        State::Unjudged { .. }
    ));
    let home = dir.path().join("home");
    let result = inspect(
        &dir.path().join("record.json"),
        &pane.record("claude", &home, dir.path(), None),
    );
    assert_eq!(result["state"]["state"], "idle", "{result}");
}

/// A trailing blank can be the drawing: Codex's composer over an empty
/// draft is `› ` and nothing after (its placeholder goes once the draft is
/// non-empty, a blank included), and a draft whose first row is blank
/// draws the arrow and blanks. tmux trims a row's trailing blanks unless
/// asked to keep them. The trimmed `›` row and the live `inspect` call
/// both read idle.
#[test]
#[cfg(unix)]
fn a_codex_composer_over_a_blank_draft_reads_idle() {
    use agent_runtime::Harness;
    use agent_runtime::observe::{ProcessReading, State, judge};
    // Each row: the composer line as drawn, trailing blanks included.
    let rows = ["\u{203a} ", "\u{203a}    "];
    for drawn in rows {
        let dir = tempfile::tempdir().unwrap();
        let pane = PrivatePane::start(dir.path());
        pane.run_stub(
            dir.path(),
            "codex",
            &format!("printf '%s\\n' '\u{203a} first turn' 'some answer' '{drawn}'\n"),
        );
        let trimmed = pane.await_row(&|l| l == "\u{203a}");
        assert_eq!(
            judge(&trimmed, Harness::Codex, &ProcessReading::HarnessUp, None),
            State::Idle
        );
        let result = inspect(
            &dir.path().join("record.json"),
            &pane.record("codex", &dir.path().join("home"), dir.path(), None),
        );
        assert_eq!(result["state"]["state"], "idle", "{drawn:?}: {result}");
    }
}

/// Through `inspect`: a cold directory. The launch read an
/// empty baseline (`baseline: []`), and the one Codex lead that appeared for
/// the cwd after it binds; the same record written before the field, with
/// no baseline key, binds nothing, since nothing tells its session from a
/// neighbour's.
#[test]
fn an_empty_baseline_read_binds_the_one_lead_that_appeared_and_no_baseline_binds_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    let home = dir.path().join("home");
    let cwd = dir.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let day = home.join("sessions").join("2026").join("10").join("27");
    std::fs::create_dir_all(&day).unwrap();
    std::fs::write(
        day.join("rollout-a-R.jsonl"),
        format!(
            r#"{{"type":"session_meta","payload":{{"id":"R","cwd":{},"parent_thread_id":null,"source":"cli"}}}}"#,
            serde_json::json!(cwd)
        ),
    )
    .unwrap();
    let record_path = dir.path().join("record.json");
    let cold = pane.record("codex", &home, &cwd, Some(serde_json::json!([])));
    let result = inspect(&record_path, &cold);
    assert_eq!(result["native_session"]["id"], "R", "{result}");
    assert!(result.get("native_session_unreadable").is_none());
    // The record as written carries the bound session and its empty
    // baseline, present.
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    assert_eq!(written["native_session"]["id"], "R");
    assert_eq!(written["baseline"], serde_json::json!([]));
    let unbound = pane.record("codex", &home, &cwd, None);
    let result = inspect(&dir.path().join("unbound.json"), &unbound);
    assert!(result["native_session"].is_null(), "{result}");
    assert!(result.get("native_session_unreadable").is_none());
}

/// The Codex fixed-id lookup reads the store's
/// root three-valued through the listing. No root is an absent session; a
/// root this process cannot list is unreadable, never absent; a rollout
/// whose name ends in the id is present.
#[test]
#[cfg(unix)]
fn the_codex_fixed_id_lookup_reads_an_unlistable_store_as_unreadable() {
    use agent_runtime::Harness;
    use agent_runtime::reading::Reading;
    use agent_runtime::session::resume_owner;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let cwd = dir.path().join("work");
    std::fs::create_dir_all(&home).unwrap();
    let id = "0f6e2c1a-7d1b-4a0e-9f3c-2b5d8e1f4a6c";
    assert_eq!(
        resume_owner(Harness::Codex, &home, &cwd, id),
        Reading::Gone,
        "no sessions root is a cold home"
    );
    let day = home.join("sessions").join("2026").join("10").join("30");
    std::fs::create_dir_all(&day).unwrap();
    assert_eq!(
        resume_owner(Harness::Codex, &home, &cwd, id),
        Reading::Gone,
        "a root with no rollout for the id is absent"
    );
    std::fs::write(
        day.join(format!("rollout-a-{id}.jsonl")),
        format!(
            "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"{}\",\"parent_thread_id\":null,\"source\":\"cli\"}}}}\n",
            cwd.display()
        ),
    )
    .unwrap();
    assert_eq!(
        resume_owner(Harness::Codex, &home, &cwd, id),
        Reading::Live(Some(cwd.clone())),
        "the rollout named by the id is present and names its directory"
    );
    let root = home.join("sessions");
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
    let denied = matches!(
        std::fs::read_dir(&root),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied
    );
    let read = resume_owner(Harness::Codex, &home, &cwd, id);
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        denied,
        "the fixture needs a directory this process cannot list; a root run reads everything"
    );
    assert!(
        matches!(read, Reading::Unreadable { .. }),
        "a root that cannot be listed is unreadable, never absent: {read:?}"
    );
}

/// Through `inspect`: a Copilot session directory this
/// process cannot enter beside one readable lead. The store is unread, so
/// nothing binds and the reply names the cause; with the directory readable
/// again the one lead binds.
#[test]
#[cfg(unix)]
fn an_unreadable_session_store_binds_nothing_and_names_its_cause() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    let home = dir.path().join("home");
    let cwd = dir.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let readable = home.join("session-state").join("S1");
    std::fs::create_dir_all(&readable).unwrap();
    std::fs::write(
        readable.join("workspace.yaml"),
        format!("id: S1\ncwd: {}\n", cwd.display()),
    )
    .unwrap();
    std::fs::write(readable.join("events.jsonl"), "{\"type\":\"x\"}\n").unwrap();
    let dark = home.join("session-state").join("S2");
    std::fs::create_dir_all(&dark).unwrap();
    // `inspect` asserts on its reply, so the guard gives the mode back
    // however the reading ends, and the temporary directory stays removable.
    struct Enterable<'a>(&'a std::path::Path);
    impl Drop for Enterable<'_> {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o755));
        }
    }
    std::fs::set_permissions(&dark, std::fs::Permissions::from_mode(0o000)).unwrap();
    let enterable = Enterable(&dark);
    let denied = matches!(
        std::fs::read_dir(&dark),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied
    );
    let record_path = dir.path().join("record.json");
    let record = pane.record("copilot", &home, &cwd, Some(serde_json::json!([])));
    let result = inspect(&record_path, &record);
    drop(enterable);
    assert!(
        denied,
        "the fixture needs a directory this process cannot enter; a root run reads everything"
    );
    assert!(result["native_session"].is_null(), "{result}");
    assert_eq!(
        result["native_session_unreadable"], "session-store-unreadable",
        "{result}"
    );
    let result = inspect(&record_path, &record);
    assert_eq!(result["native_session"]["id"], "S1", "{result}");
    assert!(result.get("native_session_unreadable").is_none());
}

/// A composer stub named `claude` under `dir`, recording each line it
/// reads as a user turn in the session file its `--session-id` names under
/// `home` (Claude Code's shape, as `session::user_turns` counts it), or
/// recording nothing when `drops`. Returns its path.
#[cfg(unix)]
fn turns_stub(dir: &std::path::Path, home: &std::path::Path, drops: bool) -> PathBuf {
    let bin = dir.join(if drops { "drops" } else { "keeps" });
    std::fs::create_dir_all(&bin).unwrap();
    let stub = bin.join("claude");
    let record = if drops {
        ""
    } else {
        "printf '{\"type\":\"user\",\"message\":{\"content\":\"%s\"},\"sessionId\":\"%s\",\"cwd\":\"%s\"}\\n' \"$line\" \"$session\" \"$PWD\" >> \"$rows\""
    };
    let script = format!(
        "#!/bin/bash\nhome='{}'\nsession=stub\nwhile [ $# -gt 0 ]; do case \"$1\" in --session-id) session=\"$2\"; shift ;; esac; shift; done\nslug=\"${{PWD//[\\/.]/-}}\"\nmkdir -p \"$home/projects/$slug\"\nrows=\"$home/projects/$slug/$session.jsonl\"\n: > \"$rows\"\nprintf '\\xe2\\x9d\\xaf\\xc2\\xa0\\n  ? for shortcuts\\n'\nwhile IFS= read -r line; do\n  {record}\n  printf '\\xe2\\x9d\\xaf\\xc2\\xa0\\n'\ndone\n",
        home.display()
    );
    write_executable(&stub, script);
    stub
}

/// `deliver` on a session named by its facts, the reply's JSON and exit.
fn deliver_on(
    pane: &PrivatePane,
    home: &std::path::Path,
    args: &[&str],
) -> (serde_json::Value, i32) {
    let out = Command::new(binary())
        .args([
            "deliver",
            "--harness",
            "claude",
            "--socket",
            &pane.socket.display().to_string(),
            "--server-pid",
            &pane.server_pid.to_string(),
            "--server-start",
            &pane.server_start.to_string(),
            "--pane",
            &pane.pane,
            "--home",
            &home.display().to_string(),
            "--cwd",
            &pane.socket.parent().unwrap().display().to_string(),
        ])
        .args(args)
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "no reply: {e}\nstderr={}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (reply, out.status.code().unwrap_or(-1))
}

#[test]
#[cfg(unix)]
fn deliver_matches_only_the_sent_text_after_the_cursor_on_readback() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let pane = PrivatePane::start(dir.path());
    let keeps = turns_stub(dir.path(), &home, false);
    pane.tmux(&[
        "respawn-pane",
        "-k",
        "-t",
        &pane.pane,
        &format!("{} --session-id receipt", keeps.display()),
    ]);
    pane.await_row(&|l| l == "\u{276f}\u{a0}");
    let file = home
        .join("projects")
        .join(agent_runtime::session::claude_slug(dir.path()))
        .join("receipt.jsonl");
    type Row<'a> = (&'a [&'a str], u64, &'a str, &'a str);
    let rows: &[Row] = &[
        (&["another prompt"], 0, "you have mail", "turn-unmatched"),
        (
            &["you have mail", "another prompt"],
            1,
            "you have mail",
            "turn-unmatched",
        ),
        (
            &["you have", "prefix you have mail suffix", "have mail"],
            0,
            "you have mail",
            "turn-unmatched",
        ),
        (&["you have mail"], 1, "you have mail", "turn-pending"),
        (&["another prompt", "you have mail"], 0, "you have mail", ""),
        (&["  first\nsecond"], 0, "  first \r\nsecond\t\r\n", ""),
        (&[" first\nsecond"], 0, "  first\nsecond", "turn-unmatched"),
        (
            &["\n\n<pasted_content id=\"634f\">\nfirst\nsecond\n</pasted_content id=\"634f\">\n"],
            0,
            "first\nsecond",
            "",
        ),
        (
            &[
                "<command-message>orch</command-message>\n<command-name>/orch</command-name>\n<command-args>oversee</command-args>",
            ],
            0,
            "/orch oversee",
            "",
        ),
        (
            &[
                "<command-message>orch</command-message>\n<command-name>/orch</command-name>\n<command-args>oversee now</command-args>",
            ],
            0,
            "/orch oversee",
            "turn-unmatched",
        ),
    ];
    for (texts, cursor, sent, cause) in rows {
        let content: String = texts
            .iter()
            .map(|text| {
                serde_json::json!({"type":"user", "message":{"content":text}}).to_string() + "\n"
            })
            .collect();
        std::fs::write(&file, &content).unwrap();
        let sent_file = dir.path().join("sent.txt");
        std::fs::write(&sent_file, sent).unwrap();
        let digest = agent_runtime::record::cksum(
            agent_runtime::session::normalize_user_text(sent).as_bytes(),
        )
        .to_string();
        for (flag, value) in [
            ("--line", sent.to_string()),
            ("--file", sent_file.display().to_string()),
            ("--line-digest", digest),
        ] {
            let (answer, code) = deliver_on(
                &pane,
                &home,
                &[
                    "--session-id",
                    "receipt",
                    "--no-paste",
                    "--turns-before",
                    &cursor.to_string(),
                    flag,
                    &value,
                    "--bound-secs",
                    "0",
                ],
            );
            assert_eq!(code, 0, "{flag}: {answer}");
            if cause.is_empty() {
                assert_eq!(
                    answer["result"]["delivery"], "confirmed",
                    "{flag}: {answer}"
                );
                assert_eq!(answer["result"]["route"], "session-read", "{answer}");
                assert_eq!(answer["result"]["turns_after"], texts.len(), "{answer}");
            } else {
                assert_eq!(
                    answer["result"]["delivery"], "unconfirmed",
                    "{flag}: {answer}"
                );
                assert_eq!(answer["result"]["cause"], *cause, "{flag}: {answer}");
            }
            assert_eq!(std::fs::read_to_string(&file).unwrap(), content);
        }
    }
    pane.run_stub(dir.path(), "claude", "printf 'starting up\\n'\n");
    pane.await_row(&|l| l == "starting up");
    std::fs::write(
        &file,
        "{\"type\":\"user\",\"message\":{\"content\":\"you have mail\"}}\n",
    )
    .unwrap();
    let (answer, code) = deliver_on(
        &pane,
        &home,
        &[
            "--session-id",
            "receipt",
            "--no-paste",
            "--turns-before",
            "0",
            "--line",
            "you have mail",
            "--bound-secs",
            "0",
        ],
    );
    assert_eq!(code, 0, "{answer}");
    assert_eq!(answer["result"]["delivery"], "confirmed", "{answer}");
}

/// A `--no-paste` read gives the idle state and the fixed file's turn
/// count; a paste into a stub that records the line is confirmed by that
/// file; a paste into one that records nothing is `unconfirmed` once the
/// bound passes; a session naming no id is a limit, nothing typed; a server
/// the socket does not answer for under the recorded pid is refused; a
/// server start left out matches the live server by its pid.
#[test]
#[cfg(unix)]
fn deliver_confirms_by_the_fixed_file_s_user_turn_and_never_by_the_paste_alone() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let pane = PrivatePane::start(dir.path());
    let keeps = turns_stub(dir.path(), &home, false);
    pane.tmux(&[
        "respawn-pane",
        "-k",
        "-t",
        &pane.pane,
        &format!("{} --session-id keeps-1", keeps.display()),
    ]);
    pane.await_row(&|l| l == "\u{276f}\u{a0}");
    let file = home
        .join("projects")
        .join(agent_runtime::session::claude_slug(dir.path()))
        .join("keeps-1.jsonl");
    let (read, code) = deliver_on(&pane, &home, &["--session-id", "keeps-1", "--no-paste"]);
    assert_eq!(code, 0, "{read}");
    assert_eq!(read["result"]["delivery"], "read", "{read}");
    assert_eq!(read["result"]["state"]["state"], "idle", "{read}");
    assert_eq!(read["result"]["turns"], 0, "{read}");
    assert_eq!(read["result"]["file"], file.display().to_string(), "{read}");
    let (confirmed, code) = deliver_on(
        &pane,
        &home,
        &[
            "--session-id",
            "keeps-1",
            "--turns-before",
            "0",
            "--line",
            "you have mail",
            "--bound-secs",
            "5",
        ],
    );
    assert_eq!(code, 0, "{confirmed}");
    assert_eq!(confirmed["result"]["delivery"], "confirmed", "{confirmed}");
    assert_eq!(confirmed["result"]["outcome"], "confirmed");
    assert_eq!(confirmed["result"]["turns_before"], 0);
    assert_eq!(confirmed["result"]["turns_after"], 1);
    assert_eq!(
        agent_runtime::session::user_turns(agent_runtime::Harness::Claude, &file).unwrap(),
        1
    );
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("you have mail"),
        "the harness's own record of the line"
    );
    // The server start left out: the live server at the socket stands for
    // the pid; a pid the socket does not answer for is refused before any
    // read of the pane.
    let out = Command::new(binary())
        .args([
            "deliver",
            "--harness",
            "claude",
            "--socket",
            &pane.socket.display().to_string(),
            "--server-pid",
            &pane.server_pid.to_string(),
            "--pane",
            &pane.pane,
            "--home",
            &home.display().to_string(),
            "--cwd",
            &dir.path().display().to_string(),
            "--session-id",
            "keeps-1",
            "--no-paste",
        ])
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["result"]["turns"], 1, "{reply}");
    let out = Command::new(binary())
        .args([
            "deliver",
            "--harness",
            "claude",
            "--socket",
            &pane.socket.display().to_string(),
            "--server-pid",
            &(pane.server_pid + 1).to_string(),
            "--pane",
            &pane.pane,
            "--cwd",
            &dir.path().display().to_string(),
            "--session-id",
            "keeps-1",
            "--no-paste",
        ])
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["refusal"]["key"], "server-unmatched", "{reply}");
    // No id: a limit, and the stub reads no line.
    let (limit, code) = deliver_on(&pane, &home, &["--line", "lost"]);
    assert_eq!(code, 0, "{limit}");
    assert_eq!(limit["result"]["delivery"], "limit", "{limit}");
    assert_eq!(limit["result"]["cause"], "session-unbound", "{limit}");
    assert_eq!(
        agent_runtime::session::user_turns(agent_runtime::Harness::Claude, &file).unwrap(),
        1,
        "nothing typed for a limit"
    );
    // A stub that records nothing: the paste goes in, no turn arrives.
    let drops = turns_stub(dir.path(), &home, true);
    pane.tmux(&[
        "respawn-pane",
        "-k",
        "-t",
        &pane.pane,
        &format!("{} --session-id drops-1", drops.display()),
    ]);
    pane.await_row(&|l| l == "\u{276f}\u{a0}");
    let started = std::time::Instant::now();
    let (unconfirmed, code) = deliver_on(
        &pane,
        &home,
        &[
            "--session-id",
            "drops-1",
            "--line",
            "you have mail",
            "--bound-secs",
            "1",
        ],
    );
    assert_eq!(code, 0, "{unconfirmed}");
    assert_eq!(
        unconfirmed["result"]["delivery"], "unconfirmed",
        "{unconfirmed}"
    );
    assert_eq!(unconfirmed["result"]["outcome"], "unconfirmed");
    assert_eq!(unconfirmed["result"]["cause"], "turn-pending");
    assert!(
        started.elapsed() >= std::time::Duration::from_secs(1),
        "the bound was waited out"
    );
    // A pane that is no composer is refused, nothing typed.
    pane.run_stub(dir.path(), "claude", "printf 'starting up\\n'\n");
    pane.await_row(&|l| l == "starting up");
    let (refused, code) = deliver_on(&pane, &home, &["--session-id", "x", "--line", "lost"]);
    assert_eq!(code, 1, "{refused}");
    assert_eq!(refused["refusal"]["key"], "deliver-refused", "{refused}");
    // A composer under a usage banner is a wall, refused; a caller that
    // read the account with room after its reset reads it idle.
    pane.run_stub(
        dir.path(),
        "claude",
        "printf '%s\\n' \"You've hit your session limit · resets 6pm (UTC)\"\nprintf '\\xe2\\x9d\\xaf\\xc2\\xa0\\n'\n",
    );
    pane.await_row(&|l| l.contains("session limit"));
    let read = ["--session-id", "keeps-1", "--no-paste"];
    let (walled, code) = deliver_on(&pane, &home, &read);
    assert_eq!(code, 1, "{walled}");
    assert_eq!(walled["refusal"]["key"], "deliver-refused", "{walled}");
    let state = walled["refusal"]["fields"]
        .as_array()
        .and_then(|fields| fields.iter().find(|field| field[0] == "state"))
        .map(|field| field[1].clone());
    assert_eq!(state, Some(serde_json::json!("walled")), "{walled}");
    let (past, code) = deliver_on(&pane, &home, &[&read[..], &["--account-room"]].concat());
    assert_eq!(code, 0, "{past}");
    assert_eq!(past["result"]["delivery"], "read", "{past}");
    assert_eq!(past["result"]["state"]["state"], "idle", "{past}");
}

/// A pane holding a transport: its foreground a client named `ssh`, never
/// the harness, whose screen the far session draws. With `--transport` an
/// idle composer is typed the line and the reply is `pasted`, unconfirmed;
/// without it the foreground settles nothing and nothing is typed. A screen
/// with no harness on it (the client dropped to a shell while the far
/// harness still reads running) is refused and its shell is typed nothing;
/// so is a working screen. `--transport` beside a session file's flag is a
/// usage error.
#[test]
#[cfg(unix)]
fn a_transport_pane_is_typed_after_a_harness_up_idle_read_and_answers_pasted() {
    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    let typed = dir.path().join("typed");
    let deliver = |args: &[&str]| -> (Option<i32>, String) {
        let out = Command::new(binary())
            .args([
                "deliver",
                "--harness",
                "claude",
                "--socket",
                &pane.socket.display().to_string(),
                "--server-pid",
                &pane.server_pid.to_string(),
                "--server-start",
                &pane.server_start.to_string(),
                "--pane",
                &pane.pane,
                "--cwd",
                &dir.path().display().to_string(),
            ])
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    let reply = |text: &str| -> serde_json::Value {
        serde_json::from_str(text).unwrap_or_else(|e| panic!("no reply: {e}: {text}"))
    };
    let lines = || std::fs::read_to_string(&typed).unwrap_or_default();
    // The client draws the far harness's composer and records each line the
    // pane is typed.
    let client = format!(
        "printf '\\xe2\\x9d\\xaf\\xc2\\xa0\\n'\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; printf '\\xe2\\x9d\\xaf\\xc2\\xa0\\n'; done\n",
        typed.display()
    );
    pane.run_stub(&dir.path().join("idle"), "ssh", &client);
    pane.await_row(&|l| l == "\u{276f}\u{a0}");
    let (code, out) = deliver(&["--line", "you have mail"]);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(reply(&out)["refusal"]["key"], "deliver-refused", "{out}");
    assert_eq!(lines(), "", "nothing typed past an unread foreground");
    let (code, out) = deliver(&["--transport", "--line", "you have mail"]);
    assert_eq!(code, Some(0), "{out}");
    let pasted = reply(&out);
    assert_eq!(pasted["result"]["delivery"], "pasted", "{out}");
    assert_eq!(pasted["result"]["outcome"], "unconfirmed", "{out}");
    assert_eq!(pasted["result"]["cause"], "transport", "{out}");
    assert_eq!(pasted["result"]["pane"], pane.pane.as_str(), "{out}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while lines() != "you have mail\n" {
        assert!(std::time::Instant::now() < deadline, "typed: {:?}", lines());
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // The client dropped to a shell: no harness on the screen, refused, and
    // the shell is typed nothing.
    pane.run_stub(
        &dir.path().join("dropped"),
        "ssh",
        &format!(
            "printf 'Connection to box closed.\\nuser@here:~$ \\n'\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; done\n",
            typed.display()
        ),
    );
    pane.await_row(&|l| l.starts_with("user@here"));
    let (code, out) = deliver(&["--transport", "--line", "lost"]);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(reply(&out)["refusal"]["key"], "deliver-refused", "{out}");
    // A turn in flight on the far session: refused, nothing typed.
    pane.run_stub(
        &dir.path().join("working"),
        "ssh",
        &format!(
            "printf '%s\\n' '\u{273b} Thinking\u{2026} (esc to interrupt)'\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; done\n",
            typed.display()
        ),
    );
    pane.await_row(&|l| l.contains("esc to interrupt"));
    let (code, out) = deliver(&["--transport", "--line", "lost"]);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(reply(&out)["refusal"]["key"], "deliver-refused", "{out}");
    assert_eq!(
        lines(),
        "you have mail\n",
        "a refused pane is typed nothing"
    );
    for flag in [
        &["--session-id", "s"][..],
        &["--home", "/h"],
        &["--pid", "1", "--start", "1"],
        &["--turns-before", "0"],
        &["--no-paste"],
        &["--force"],
    ] {
        let (code, out) = deliver(&[&["--transport", "--line", "x"][..], flag].concat());
        assert_eq!(code, Some(2), "{flag:?}: {out}");
        assert_eq!(out, "", "{flag:?}");
    }
}

/// A Claude Code permission dialog as the judge reads it: a question over
/// numbered rows, the selection marker on the first.
const DIALOG: &str = "printf 'Do you want to proceed?\\n\\xe2\\x9d\\xaf 1. Yes\\n  2. No\\n'\n";

/// A stub body that draws `screen` and then records every line its pane is
/// typed into `typed`, bracketed, so a bare Enter is the line `[]`.
fn recording(screen: &str, typed: &std::path::Path) -> String {
    format!(
        "{screen}while IFS= read -r line; do printf '[%s]\\n' \"$line\" >> '{}'; done\n",
        typed.display()
    )
}

/// `deliver --key` on the pane by its facts as Claude Code's, under the
/// caller's tmux variables `tmux` (none: the variables unset), with `args`
/// after; the exit and the reply's text.
fn press_on(
    pane: &PrivatePane,
    tmux: Option<(&str, &str)>,
    args: &[&str],
) -> (Option<i32>, String) {
    let mut command = Command::new(binary());
    command
        .args([
            "deliver",
            "--harness",
            "claude",
            "--socket",
            &pane.socket.display().to_string(),
            "--server-pid",
            &pane.server_pid.to_string(),
            "--server-start",
            &pane.server_start.to_string(),
            "--pane",
            &pane.pane,
            "--cwd",
            &pane.socket.parent().unwrap().display().to_string(),
        ])
        .args(args)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE");
    if let Some((tmux, own)) = tmux {
        command.env("TMUX", tmux).env("TMUX_PANE", own);
    }
    let out = command.output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

fn reply_text(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("no reply: {e}: {text}"))
}

/// The lines the stub recorded, once `wanted` holds them or the bound
/// passes.
fn typed_lines(typed: &std::path::Path, wanted: &str) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let lines = std::fs::read_to_string(typed).unwrap_or_default();
        if lines == wanted || std::time::Instant::now() >= deadline {
            return lines;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A key reaches a pane whose screen reads a dialog, and only such a pane:
/// a composer at rest and a turn in flight are refused `deliver-refused`
/// with the state, and nothing reaches the harness, where a key would land
/// as typing in its input or in the turn.
#[test]
#[cfg(unix)]
fn a_key_reaches_a_pane_that_shows_a_dialog_and_never_a_composer_or_a_turn() {
    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    let typed = dir.path().join("typed");
    pane.run_stub(
        &dir.path().join("idle"),
        "claude",
        &recording("printf '\\xe2\\x9d\\xaf\\xc2\\xa0\\n'\n", &typed),
    );
    pane.await_row(&|l| l == "\u{276f}\u{a0}");
    let (code, out) = press_on(&pane, None, &["--key", "Enter"]);
    assert_eq!(code, Some(1), "{out}");
    let refused = reply_text(&out);
    assert_eq!(refused["refusal"]["key"], "deliver-refused", "{out}");
    assert_eq!(
        refusal_field(&refused, "state").as_deref(),
        Some("idle"),
        "{out}"
    );
    pane.run_stub(
        &dir.path().join("working"),
        "claude",
        &recording(
            "printf '%s\\n' '\u{273b} Thinking\u{2026} (esc to interrupt)'\n",
            &typed,
        ),
    );
    pane.await_row(&|l| l.contains("esc to interrupt"));
    let (code, out) = press_on(&pane, None, &["--key", "Enter"]);
    assert_eq!(code, Some(1), "{out}");
    let refused = reply_text(&out);
    assert_eq!(refused["refusal"]["key"], "deliver-refused", "{out}");
    assert_eq!(
        refusal_field(&refused, "state").as_deref(),
        Some("working"),
        "{out}"
    );
    assert_eq!(
        typed_lines(&typed, ""),
        "",
        "a refused pane is pressed nothing"
    );
    pane.run_stub(
        &dir.path().join("asking"),
        "claude",
        &recording(DIALOG, &typed),
    );
    pane.await_row(&|l| l.starts_with("\u{276f} 1. Yes"));
    let (code, out) = press_on(&pane, None, &["--key", "Enter"]);
    assert_eq!(code, Some(0), "{out}");
    let pressed = reply_text(&out);
    assert_eq!(pressed["result"]["delivery"], "pressed", "{out}");
    assert_eq!(pressed["result"]["key"], "Enter", "{out}");
    assert_eq!(pressed["result"]["pane"], pane.pane.as_str(), "{out}");
    assert_eq!(
        typed_lines(&typed, "[]\n"),
        "[]\n",
        "the dialog took the key"
    );
}

#[test]
#[cfg(unix)]
fn a_recorded_dialog_takes_a_key_only_at_its_recorded_process_start() {
    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    let typed = dir.path().join("typed");
    pane.run_stub(
        &dir.path().join("asking"),
        "claude",
        &recording(DIALOG, &typed),
    );
    pane.await_row(&|l| l.starts_with("\u{276f} 1. Yes"));
    let path = dir.path().join("record.json");
    let record = pane.record("claude", &dir.path().join("home"), dir.path(), None);
    let result = inspect(&path, &record);
    assert!(result["harness_process"]["pid"].is_number(), "{result}");
    let recorded: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for changed_start in [true, false] {
        let mut record = recorded.clone();
        if changed_start {
            let start = record["harness_process"]["start"].as_str().unwrap();
            let different = if let Some(ticks) = start.strip_prefix("ticks:") {
                format!("ticks:{}", ticks.parse::<u64>().unwrap() + 1)
            } else {
                "lstart:Thu Jan  1 00:00:00 1970".to_owned()
            };
            assert_ne!(start, different);
            record["harness_process"]["start"] = different.into();
        }
        std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        let out = Command::new(binary())
            .args(["deliver", "--record"])
            .arg(&path)
            .args(["--key", "Enter"])
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .output()
            .unwrap();
        let reply = reply_text(&String::from_utf8_lossy(&out.stdout));
        if changed_start {
            assert_eq!(out.status.code(), Some(1), "{reply}");
            assert_eq!(reply["refusal"]["key"], "process-mismatch", "{reply}");
            assert_eq!(typed_lines(&typed, ""), "");
        } else {
            assert!(out.status.success(), "{reply}");
            assert_eq!(reply["result"]["delivery"], "pressed", "{reply}");
            assert_eq!(typed_lines(&typed, "[]\n"), "[]\n");
        }
    }
}

/// The caller's own pane, `$TMUX_PANE` on the server `$TMUX` names, is
/// refused `pane-self` with its dialog standing: a key the overseer meant
/// for a lane would answer its own prompt.
#[test]
#[cfg(unix)]
fn a_key_into_the_caller_s_own_pane_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    let typed = dir.path().join("typed");
    pane.run_stub(
        &dir.path().join("asking"),
        "claude",
        &recording(DIALOG, &typed),
    );
    pane.await_row(&|l| l.starts_with("\u{276f} 1. Yes"));
    let tmux = format!("{},{},0", pane.socket.display(), pane.server_pid);
    let (code, out) = press_on(&pane, Some((&tmux, &pane.pane)), &["--key", "Enter"]);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(reply_text(&out)["refusal"]["key"], "pane-self", "{out}");
    assert_eq!(
        typed_lines(&typed, ""),
        "",
        "the caller's pane is pressed nothing"
    );
}

/// A pane whose foreground is not the harness is refused
/// `process-mismatch` with what runs there, whatever its screen draws; under
/// `--transport` the foreground must be the transport's client, and a
/// client's dialog takes the key.
#[test]
#[cfg(unix)]
fn a_key_into_a_pane_that_runs_another_process_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    let typed = dir.path().join("typed");
    pane.run_stub(
        &dir.path().join("other"),
        "other",
        &recording(DIALOG, &typed),
    );
    pane.await_row(&|l| l.starts_with("\u{276f} 1. Yes"));
    let (code, out) = press_on(&pane, None, &["--key", "Enter"]);
    assert_eq!(code, Some(1), "{out}");
    let refused = reply_text(&out);
    assert_eq!(refused["refusal"]["key"], "process-mismatch", "{out}");
    assert_eq!(
        refusal_field(&refused, "expected").as_deref(),
        Some("claude"),
        "{out}"
    );
    assert_eq!(
        refusal_field(&refused, "running").as_deref(),
        Some("other"),
        "{out}"
    );
    let (code, out) = press_on(&pane, None, &["--transport", "--key", "Enter"]);
    assert_eq!(code, Some(1), "{out}");
    let refused = reply_text(&out);
    assert_eq!(refused["refusal"]["key"], "process-mismatch", "{out}");
    assert_eq!(
        refusal_field(&refused, "expected").as_deref(),
        Some("ssh"),
        "{out}"
    );
    assert_eq!(
        typed_lines(&typed, ""),
        "",
        "another process is pressed nothing"
    );
    pane.run_stub(
        &dir.path().join("client"),
        "ssh",
        &recording(DIALOG, &typed),
    );
    pane.await_row(&|l| l.starts_with("\u{276f} 1. Yes"));
    let (code, out) = press_on(&pane, None, &["--transport", "--key", "Down"]);
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(reply_text(&out)["result"]["delivery"], "pressed", "{out}");
}

/// A key outside the set (`Escape`, which declines a Claude Code dialog and
/// ends its turn) is refused `key-invalid` before the pane is read, its
/// dialog standing; a key beside text, a read or `--force` is a usage error.
#[test]
#[cfg(unix)]
fn a_key_outside_the_set_or_beside_text_is_refused_and_presses_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    let typed = dir.path().join("typed");
    pane.run_stub(
        &dir.path().join("asking"),
        "claude",
        &recording(DIALOG, &typed),
    );
    pane.await_row(&|l| l.starts_with("\u{276f} 1. Yes"));
    let (code, out) = press_on(&pane, None, &["--key", "Escape"]);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(reply_text(&out)["refusal"]["key"], "key-invalid", "{out}");
    let file = dir.path().join("line");
    std::fs::write(&file, "x").unwrap();
    for flag in [
        &["--line", "x"][..],
        &["--file", file.to_str().unwrap()],
        &["--no-paste"],
        &["--force"],
    ] {
        let (code, out) = press_on(&pane, None, &[&["--key", "Enter"][..], flag].concat());
        assert_eq!(code, Some(2), "{flag:?}: {out}");
        assert_eq!(out, "", "{flag:?}");
    }
    assert_eq!(typed_lines(&typed, ""), "", "a refused key presses nothing");
}

#[test]
#[cfg(unix)]
fn a_launch_whose_line_never_reached_its_window_closes_it_and_one_whose_paste_went_unanswered_keeps_its_record()
 {
    let real = std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|d| d.join("tmux"))
                .find(|p| p.is_file())
        })
        .expect("tmux on PATH");
    // (the tmux verb refused, the refusal, whether the window and its record
    // stand after it)
    for (verb, key, stands) in [
        ("load-buffer", "launch-line-unsent", false),
        ("paste-buffer", "launch-line-unanswered", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let pane = PrivatePane::behind_path(&root);
        let shims = root.join("refusing-tmux");
        std::fs::create_dir(&shims).unwrap();
        write_executable(
            &shims.join("tmux"),
            format!(
                "#!/bin/bash\nfor arg in \"$@\"; do [ \"$arg\" != {verb} ] || {{ echo refused >&2; exit 1; }}; done\nexec '{}' \"$@\"\n",
                real.display()
            ),
        );
        plant_login(&root.join("home"));
        let intent = root.join("intent.json");
        std::fs::write(
            &intent,
            serde_json::json!({"harness": "claude", "home": root.join("home"), "cwd": root})
                .to_string(),
        )
        .unwrap();
        let record = root.join("launch-record.json");
        let path = std::env::join_paths(std::iter::once(shims.clone()).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        let out = Command::new(binary())
            .env("XDG_CONFIG_HOME", &root)
            .args(["launch", "--intent"])
            .arg(&intent)
            .arg("--record")
            .arg(&record)
            .arg("--socket")
            .arg(&pane.socket)
            .args(["--session", &pane.session, "--window-name", "launched"])
            .env("AGENT_RUNTIME_HOST", "hc")
            .env("PATH", &path)
            .output()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        assert_eq!(reply["refusal"]["key"], key, "{verb}: {reply}");
        let windows = pane.tmux(&["list-windows", "-t", &pane.session, "-F", "#{window_name}"]);
        assert_eq!(
            windows.lines().any(|w| w == "launched"),
            stands,
            "{verb}: the window: {windows}"
        );
        assert_eq!(record.exists(), stands, "{verb}: the record");
        let script = record.with_added_extension("launch");
        assert_eq!(script.exists(), stands, "{verb}: the script");
        if stands {
            let recorded: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
            let inspected = inspect(&record, &recorded);
            assert_eq!(
                inspected["pane"]["reading"], "live",
                "{verb}: the record names the window it opened: {inspected}"
            );
            pane.tmux(&["kill-window", "-t", &format!("{}:launched", pane.session)]);
            let stopped = standalone_reply(&mut Command::new(binary()), &["stop"], &record);
            assert_eq!(
                stopped["result"]["window"]["close"], "already-gone",
                "{stopped}"
            );
            assert!(!script.exists(), "{verb}: stop retires the script");
        }
    }
}

/// Through the real binary on a private server, the record path already
/// holding a record, so the launch's write is refused after its window
/// opened: a close tmux answers leaves no window and the write's own
/// refusal; a `kill-window` tmux refuses leaves the window, and the refusal
/// names it.
#[test]
#[cfg(unix)]
fn a_launch_whose_record_cannot_be_written_closes_its_window_or_names_the_one_it_could_not_close() {
    let real = std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|d| d.join("tmux"))
                .find(|p| p.is_file())
        })
        .expect("tmux on PATH");
    let shims = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tests/rust/fixtures/tmux-refusing");
    // (the verb the tmux on PATH refuses, the refusal, whether the window stands)
    for (refuse, key, stands) in [
        ("", "revision-mismatch", false),
        ("kill-window", "launch-window-unclosed", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let pane = PrivatePane::behind_path(&root);
        plant_login(&root.join("home"));
        let intent = root.join("intent.json");
        std::fs::write(
            &intent,
            serde_json::json!({"harness": "claude", "home": root.join("home"), "cwd": root})
                .to_string(),
        )
        .unwrap();
        let record = root.join("launch-record.json");
        let standing = serde_json::json!({"version": 1, "revision": 1}).to_string();
        std::fs::write(&record, &standing).unwrap();
        let path = std::env::join_paths(std::iter::once(shims.clone()).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        let out = Command::new(binary())
            .env("XDG_CONFIG_HOME", &root)
            .args(["launch", "--intent"])
            .arg(&intent)
            .arg("--record")
            .arg(&record)
            .arg("--socket")
            .arg(&pane.socket)
            .args(["--session", &pane.session, "--window-name", "launched"])
            .env("PATH", &path)
            .env("TMUX_REAL", &real)
            .env("TMUX_REFUSE", refuse)
            .output()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        assert_eq!(reply["refusal"]["key"], key, "{key}: {reply}");
        let windows = pane.tmux(&[
            "list-windows",
            "-t",
            &pane.session,
            "-F",
            "#{window_id} #{window_name}",
        ]);
        let window = windows
            .lines()
            .find_map(|w| w.strip_suffix(" launched"))
            .map(str::to_owned);
        assert_eq!(window.is_some(), stands, "{key}: the window: {windows}");
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            standing,
            "{key}: the standing record is untouched"
        );
        if let Some(window) = window {
            let named = reply["refusal"]["fields"]
                .as_array()
                .and_then(|fields| fields.iter().find(|field| field[0] == "window"))
                .map(|field| field[1].clone());
            assert_eq!(
                named,
                Some(serde_json::json!(window)),
                "the refusal names the window: {reply}"
            );
        }
    }
}

/// Through the real binary on a private server, with a `tmux` on `PATH`
/// that answers one verb its own way: a `new-window` tmux refuses is
/// `tmux-refused`, no window opened; one that opens the window and then
/// gives no answer within the bound is `launch-window-unanswered`, naming
/// the session and the window, which stands. A server whose
/// `after-new-window` hook fails makes tmux exit non-zero after the window
/// opened and its pane printed: `tmux-refused`, the window closed.
#[test]
fn a_new_window_tmux_refused_is_refused_and_one_that_gave_no_answer_is_unanswered() {
    let real = std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|d| d.join("tmux"))
                .find(|p| p.is_file())
        })
        .expect("tmux on PATH");
    // (what the shim does on new-window, the server's after-new-window hook,
    // the refusal, whether the window stands)
    for (answer, hook, key, stands) in [
        ("echo refused >&2; exit 1", None, "tmux-refused", false),
        (
            "\"$real\" \"$@\" >/dev/null; exec sleep 30",
            None,
            "launch-window-unanswered",
            true,
        ),
        (":", Some("run-shell 'exit 1'"), "tmux-refused", false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let pane = PrivatePane::behind_path(&root);
        if let Some(hook) = hook {
            pane.tmux(&["set-hook", "-g", "after-new-window", hook]);
        }
        let shims = root.join("answering-tmux");
        std::fs::create_dir(&shims).unwrap();
        write_executable(
            &shims.join("tmux"),
            format!(
                "#!/bin/bash\nreal='{}'\nfor arg in \"$@\"; do [ \"$arg\" != new-window ] || {{ {answer}; }}; done\nexec \"$real\" \"$@\"\n",
                real.display()
            ),
        );
        plant_login(&root.join("home"));
        let intent = root.join("intent.json");
        std::fs::write(
            &intent,
            serde_json::json!({"harness": "claude", "home": root.join("home"), "cwd": root})
                .to_string(),
        )
        .unwrap();
        let record = root.join("launch-record.json");
        let path = std::env::join_paths(std::iter::once(shims.clone()).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        let out = Command::new(binary())
            .env("XDG_CONFIG_HOME", &root)
            .args(["launch", "--intent"])
            .arg(&intent)
            .arg("--record")
            .arg(&record)
            .arg("--socket")
            .arg(&pane.socket)
            .args(["--session", &pane.session, "--window-name", "launched"])
            .env("PATH", &path)
            .output()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        assert_eq!(reply["refusal"]["key"], key, "{key}: {reply}");
        let windows = pane.tmux(&["list-windows", "-t", &pane.session, "-F", "#{window_name}"]);
        assert_eq!(
            windows.lines().any(|w| w == "launched"),
            stands,
            "{key}: the window: {windows}"
        );
        assert!(!record.exists(), "{key}: no pane to record");
        if stands {
            let fields = &reply["refusal"]["fields"];
            assert!(
                fields.to_string().contains("\"launched\""),
                "the refusal names the window: {fields}"
            );
        }
    }
}

/// With no `$TMUX`, no numeric `$UID` and an `id` that fails, a launch that
/// names no socket refuses `uid-unread` before any tmux call.
#[test]
fn a_launch_whose_uid_cannot_be_read_refuses_and_names_no_socket() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let shims = root.join("failing-id");
    std::fs::create_dir(&shims).unwrap();
    write_executable(
        &shims.join("id"),
        "#!/bin/bash\necho 'id: unread' >&2\nexit 1\n",
    );
    plant_login(&root.join("home"));
    let intent = root.join("intent.json");
    std::fs::write(
        &intent,
        serde_json::json!({"harness": "claude", "home": root.join("home"), "cwd": root})
            .to_string(),
    )
    .unwrap();
    let path = std::env::join_paths(std::iter::once(shims.clone()).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();
    let out = Command::new(binary())
        .env("XDG_CONFIG_HOME", &root)
        .args(["launch", "--intent"])
        .arg(&intent)
        .arg("--record")
        .arg(root.join("launch-record.json"))
        .args(["--session", "probe", "--window-name", "launched"])
        .env("PATH", &path)
        .env("TMUX_TMPDIR", &root)
        .env_remove("TMUX")
        .env_remove("UID")
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    assert_eq!(reply["refusal"]["key"], "uid-unread", "{reply}");
}

#[test]
fn session_file_finds_the_rollout_by_its_id_and_answers_three_valued() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("codex");
    let day = home.join("sessions").join("2026").join("09").join("27");
    std::fs::create_dir_all(&day).unwrap();
    let rollout = day.join("rollout-2026-09-27T00-00-00-s1.jsonl");
    std::fs::write(&rollout, "{}\n").unwrap();
    std::fs::write(day.join("rollout-2026-09-27T00-00-01-s2.jsonl"), "{}\n").unwrap();
    let ask = |harness: &str, home: &std::path::Path, id: &str| {
        let out = Command::new(binary())
            .args(["session-file", "--harness", harness, "--home"])
            .arg(home)
            .arg("--cwd")
            .arg(dir.path())
            .args(["--id", id])
            .output()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(reply["result"].get("last_activity").is_none(), "{reply}");
        (out.status.code(), reply)
    };
    let (code, reply) = ask("codex", &home, "s1");
    assert_eq!(code, Some(0), "{reply}");
    assert_eq!(reply["result"]["reading"], "live", "{reply}");
    assert_eq!(reply["result"]["file"], rollout.display().to_string());
    let (_, reply) = ask("codex", &home, "s3");
    assert_eq!(reply["result"]["reading"], "gone", "{reply}");
    let (_, reply) = ask("codex", &dir.path().join("cold"), "s1");
    assert_eq!(reply["result"]["reading"], "gone", "{reply}");
    let sealed = dir.path().join("sealed");
    std::fs::create_dir_all(sealed.join("sessions")).unwrap();
    std::fs::set_permissions(
        sealed.join("sessions"),
        std::fs::Permissions::from_mode(0o000),
    )
    .unwrap();
    let (_, reply) = ask("codex", &sealed, "s1");
    std::fs::set_permissions(
        sealed.join("sessions"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    assert_eq!(reply["result"]["reading"], "unreadable", "{reply}");
    assert!(reply["result"]["cause"].is_string(), "{reply}");
    let (code, reply) = ask("nope", &home, "s1");
    assert_eq!(code, Some(1));
    assert_eq!(reply["refusal"]["key"], "harness-unknown", "{reply}");
}

#[test]
fn session_file_reports_newest_associated_transcript_or_unknown() {
    use std::fs::{self, File, FileTimes};
    use std::time::{Duration, UNIX_EPOCH};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let plant = |path: PathBuf, text: &str, seconds| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        File::open(&path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(seconds)))
            .unwrap();
    };
    let ask = |harness: &str| {
        let out = Command::new(binary())
            .args(["session-file", "--activity", "--harness", harness, "--home"])
            .arg(root.join(harness))
            .args(["--cwd", "/w", "--id", "own"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", out);
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply["result"]["reading"], "live", "{reply}");
        reply["result"]
            .get("last_activity")
            .expect("activity field")
            .clone()
    };

    // Claude's measured layout places agents in the lead's subagents
    // directory. A newer foreign lead and sidecar must not win.
    let claude = root.join("claude/projects/-w");
    plant(claude.join("own.jsonl"), "{}", 100);
    assert_eq!(ask("claude"), 100);
    plant(claude.join("own/subagents/agent-a.jsonl"), "{}", 200);
    plant(claude.join("own/subagents/agent-a.meta.json"), "{}", 900);
    plant(
        claude.join("other.jsonl"),
        r#"{"sessionId":"other","cwd":"/w"}"#,
        700,
    );
    plant(claude.join("other/subagents/agent-b.jsonl"), "{}", 800);
    assert_eq!(ask("claude"), 200);
    plant(claude.join("own.jsonl"), "{}", 300);
    assert_eq!(ask("claude"), 300);

    // The measured Codex parent_thread_id relation is transitive, regardless
    // of cwd or day. Exercise the relation with a synthetic grandchild.
    let codex = root.join("codex/sessions/2026/09");
    for (day, id, parent, cwd, seconds) in [
        ("27", "own", None, "/w", 100),
        ("27", "child", Some("own"), "/elsewhere", 200),
        ("28", "grandchild", Some("child"), "/another", 300),
        ("28", "foreign", None, "/w", 800),
        ("28", "foreign-child", Some("foreign"), "/w", 900),
    ] {
        let source = if parent.is_some() {
            serde_json::json!({"subagent": {}})
        } else {
            serde_json::json!("cli")
        };
        let mut row = serde_json::json!({"type":"session_meta","payload":{
            "id":id, "cwd":cwd, "parent_thread_id":parent, "source":source
        }});
        // Older lead metadata may omit source. An explicit null parent
        // still establishes the lead's ancestry.
        if id == "own" {
            row["payload"].as_object_mut().unwrap().remove("source");
        }
        plant(
            codex.join(day).join(format!("rollout-stamp-{id}.jsonl")),
            &row.to_string(),
            seconds,
        );
        if id == "own" {
            assert_eq!(ask("codex"), 100);
        }
    }
    assert_eq!(ask("codex"), 300);
    let lead = codex.join("27/rollout-stamp-own.jsonl");
    File::open(lead)
        .unwrap()
        .set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(500)))
        .unwrap();
    assert_eq!(ask("codex"), 500);
    plant(codex.join("28/rollout-stamp-unclassified.jsonl"), "{}", 400);
    assert!(ask("codex").is_null());

    plant(root.join("pi/sessions/--w--/stamp_own.jsonl"), "{}", 100);
    plant(
        root.join("copilot/session-state/own/workspace.yaml"),
        "id: own",
        100,
    );
    for harness in ["pi", "copilot"] {
        assert!(ask(harness).is_null());
    }
}

/// `rows verdict --kind KIND --file FILE`'s exit and reply, with `stdin`
/// piped in where given.
fn rows_verdict(
    kind: &str,
    file: &std::path::Path,
    stdin: Option<&[u8]>,
) -> (Option<i32>, serde_json::Value) {
    use std::io::Write as _;
    let mut child = Command::new(binary())
        .args(["rows", "verdict", "--kind", kind, "--file"])
        .arg(file)
        .stdin(match stdin {
            Some(_) => std::process::Stdio::piped(),
            None => std::process::Stdio::null(),
        })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(text) = stdin {
        let mut pipe = child.stdin.take().unwrap();
        pipe.write_all(text).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    let reply = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| {
        panic!(
            "rows verdict --kind {kind}: no reply: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out.status.code(), reply)
}

/// Each verdict word of the lane and the session table, `gone` and
/// `unreadable` with its cause, read from a planted rows file and from the
/// same text on stdin: the reading a provider gets for rows it fetched. A
/// last line a killed writer left half written is `unreadable`, never passed
/// over for the row before it. A lane Stop that ended on an error reads its
/// count first: agents still at work are `working`, an unread count
/// `unreadable`, whatever the error says.
#[test]
fn rows_verdict_reads_each_word_of_both_tables_from_a_file_and_from_stdin() {
    use serde_json::json;
    let live = |verdict: serde_json::Value| {
        let mut fields = verdict;
        fields["reading"] = json!("live");
        fields
    };
    let unreadable = |cause: &str| json!({"reading": "unreadable", "cause": cause});
    let gone = json!({"reading": "gone"});
    let earlier = r#"{"harness":"pi","event":"PreToolUse"}"#;
    let fragment = format!("{earlier}\n{{\"harness\":\"pi\",\"event\":\"Sto\n");
    let rows: Vec<(&str, String, serde_json::Value)> = vec![
        (
            "lane",
            r#"{"harness":"claude","event":"UserPromptSubmit"}"#.into(),
            live(json!({"verdict": "working"})),
        ),
        (
            "lane",
            r#"{"harness":"codex","event":"UserPromptSubmit"}"#.into(),
            live(json!({"verdict": "working"})),
        ),
        (
            "lane",
            r#"{"harness":"copilot","event":"UserPromptSubmit"}"#.into(),
            live(json!({"verdict": "working"})),
        ),
        (
            "lane",
            "{\"harness\":\"claude\",\"event\":\"UserPromptSubmit\"}\n{\"harness\":\"claude\",\"event\":\"StopFailure\",\"error\":\"model_not_found\"}".into(),
            live(json!({"verdict": "idle", "cause": "model_not_found"})),
        ),
        (
            "lane",
            r#"{"harness":"claude","event":"StopFailure","error":"rate_limit"}"#.into(),
            live(json!({"verdict": "walled", "kind": "usage"})),
        ),
        (
            "lane",
            r#"{"harness":"claude","event":"StopFailure","error":"authentication_failed"}"#.into(),
            live(json!({"verdict": "walled", "kind": "auth"})),
        ),
        (
            "lane",
            r#"{"harness":"pi","event":"PreToolUse"}"#.into(),
            live(json!({"verdict": "working"})),
        ),
        (
            "lane",
            r#"{"harness":"pi","event":"Stop","working_agents":2}"#.into(),
            live(json!({"verdict": "working"})),
        ),
        (
            "lane",
            format!("{earlier}\n{}", r#"{"harness":"pi","event":"Stop","working_agents":0}"#),
            live(json!({"verdict": "idle", "cause": null})),
        ),
        (
            "lane",
            r#"{"harness":"pi","event":"Stop","stop_reason":"length","working_agents":0}"#.into(),
            live(json!({"verdict": "idle", "cause": "length"})),
        ),
        (
            "lane",
            r#"{"harness":"pi","event":"Stop","stop_reason":"error","message":"429 Usage limit reached for this model"}"#.into(),
            live(json!({"verdict": "walled", "kind": "usage"})),
        ),
        (
            "lane",
            r#"{"harness":"pi","event":"Stop","stop_reason":"error","message":"429 Usage limit reached for this model","working_agents":1}"#.into(),
            live(json!({"verdict": "working"})),
        ),
        (
            "lane",
            r#"{"harness":"pi","event":"Stop","stop_reason":"error","message":"429 Usage limit reached for this model","working_agents":null}"#.into(),
            unreadable("working-agents-unread"),
        ),
        (
            "lane",
            r#"{"harness":"pi","event":"Stop","working_agents":null}"#.into(),
            unreadable("working-agents-unread"),
        ),
        (
            "lane",
            r#"{"harness":"pi","event":"Stop","working_agents":2.0}"#.into(),
            unreadable("working-agents-unread"),
        ),
        (
            "lane",
            r#"{"harness":"pi","event":"SessionStart"}"#.into(),
            unreadable("lane-row-unjudged"),
        ),
        (
            "session",
            r#"{"harness":"copilot","event":"SessionEnd","reason":"exit"}"#.into(),
            live(json!({"verdict": "unsupported"})),
        ),
        (
            "session",
            r#"{"harness":"claude","event":"SessionEnd","reason":"exit"}"#.into(),
            live(json!({"verdict": "ended"})),
        ),
        (
            "session",
            r#"{"harness":"claude","event":"StopFailure","error":"authentication_failed"}"#.into(),
            live(json!({"verdict": "walled", "kind": "auth"})),
        ),
        (
            "session",
            r#"{"harness":"claude","event":"StopFailure","error":"rate_limit","message":"You've hit your weekly limit"}"#.into(),
            live(json!({"verdict": "walled", "kind": "usage"})),
        ),
        (
            "session",
            r#"{"harness":"claude","event":"StopFailure","error":"other","message":"Prompt is too long"}"#.into(),
            live(json!({"verdict": "wedged"})),
        ),
        (
            "session",
            r#"{"harness":"claude","event":"Stop","session_id":"s"}"#.into(),
            live(json!({"verdict": "live"})),
        ),
        ("lane", fragment.clone(), unreadable("rows-row-unparsed")),
        ("session", fragment, unreadable("rows-row-unparsed")),
        ("lane", String::new(), gone.clone()),
        ("session", "\n\n".into(), gone.clone()),
    ];
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("session-rows.jsonl");
    for (kind, text, expected) in &rows {
        std::fs::write(&file, format!("{text}\n")).unwrap();
        for stdin in [None, Some(format!("{text}\n"))] {
            let path = match stdin {
                Some(_) => std::path::Path::new("-"),
                None => file.as_path(),
            };
            let (code, reply) = rows_verdict(kind, path, stdin.as_deref().map(str::as_bytes));
            assert_eq!(
                code,
                Some(0),
                "{kind} {text} stdin={}: {reply}",
                stdin.is_some()
            );
            assert_eq!(
                &reply["result"],
                expected,
                "{kind} {text} stdin={}",
                stdin.is_some()
            );
        }
    }
    for kind in ["lane", "session"] {
        let (code, reply) = rows_verdict(kind, &dir.path().join("absent.jsonl"), None);
        assert_eq!((code, &reply["result"]), (Some(0), &gone), "{kind} absent");
        let (code, reply) = rows_verdict(kind, dir.path(), None);
        assert_eq!(
            (code, &reply["result"]),
            (Some(0), &unreadable("rows-file-unreadable")),
            "{kind} directory"
        );
    }
}

/// Rows that are no text are `unreadable`, from a file as from stdin, never
/// `gone`: a read that failed says nothing of the session.
#[test]
fn rows_verdict_reads_rows_that_are_no_text_as_unreadable() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("session-rows.jsonl");
    let bytes = b"{\"harness\":\"pi\",\"event\":\"Stop\"}\n\xff\xfe\n";
    std::fs::write(&file, bytes).unwrap();
    let unreadable = serde_json::json!({"reading": "unreadable", "cause": "rows-file-unreadable"});
    for kind in ["lane", "session"] {
        for (path, stdin) in [
            (file.as_path(), None),
            (std::path::Path::new("-"), Some(&bytes[..])),
        ] {
            let (code, reply) = rows_verdict(kind, path, stdin);
            assert_eq!(
                (code, &reply["result"]),
                (Some(0), &unreadable),
                "{kind} stdin={}",
                stdin.is_some()
            );
        }
    }
}

#[test]
fn rows_verdict_refuses_a_kind_it_has_no_table_for() {
    let dir = tempfile::tempdir().unwrap();
    let (code, reply) = rows_verdict("overseer", &dir.path().join("rows.jsonl"), None);
    assert_eq!(code, Some(1), "{reply}");
    assert_eq!(reply["refusal"]["key"], "rows-kind-unknown", "{reply}");
    assert_eq!(refusal_field(&reply, "kind").as_deref(), Some("overseer"));
}

/// The binary's exit status and its one reply line, over `args`.
fn reply_of(args: &[&std::ffi::OsStr]) -> (Option<i32>, serde_json::Value) {
    let out = Command::new(binary())
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let reply = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| {
        panic!(
            "{args:?}: no reply: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out.status.code(), reply)
}

fn refusal_field(reply: &serde_json::Value, name: &str) -> Option<String> {
    reply["refusal"]["fields"]
        .as_array()?
        .iter()
        .find(|pair| pair[0] == name)
        .and_then(|pair| pair[1].as_str().map(str::to_owned))
}

/// The reading `process identity` gives for `pid`, a process this row started.
fn identity_reading(pid: u32) -> serde_json::Value {
    let pid = pid.to_string();
    reply_of(&["process".as_ref(), "identity".as_ref(), pid.as_ref()])
        .1
        .get("result")
        .cloned()
        .unwrap()
}

/// The pids a planted program wrote to `path`, once it wrote a whole line.
fn pids_at(path: &std::path::Path) -> Vec<u32> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && text.ends_with('\n')
        {
            return text
                .split_whitespace()
                .map(|p| p.parse().unwrap())
                .collect();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{} never written",
            path.display()
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// What a group row leaves on its way out, even past a failed assertion:
/// the group its record names, stopped through the verb under test by each
/// member's identity, then the session `setsid` made for the row, by its own
/// group id, then every child this row holds, reaped.
struct GroupWorld {
    record: PathBuf,
    session: Option<u32>,
    children: Vec<std::process::Child>,
}

impl Drop for GroupWorld {
    fn drop(&mut self) {
        let _ = Command::new(binary())
            .args(["process", "stop", "--grace-secs", "1", "--file"])
            .arg(&self.record)
            .output();
        if let Some(session) = self.session {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{session}")])
                .status();
        }
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(target_os = "linux")]
enum RecordedStop {
    Worker,
    WorkerTimeout,
    JobGroup,
}

#[cfg(target_os = "linux")]
fn stop_with_a_descendant_in_its_own_session(case: RecordedStop) {
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("lane-host-pid");
    let ready = dir.path().join("descendant");
    let leader = Command::new("setsid")
        .arg(binary())
        .args(["process", "lead", "--file"])
        .arg(&record)
        .args([
            "--",
            "sh",
            "-c",
            r#"setsid sh -c 'sleep 600 & printf "%s %s\n" "$$" "$!" > "$1"; wait' detached "$1" &
wait"#,
            "leader",
        ])
        .arg(&ready)
        .stdin(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let leader_pid = leader.id();
    let mut world = GroupWorld {
        record,
        session: None,
        children: vec![leader],
    };
    let pids = pids_at(&ready);
    let (session, descendant) = (pids[0], pids[1]);
    world.session = Some(session);

    let bystander_ready = dir.path().join("bystander");
    let bystander = Command::new("setsid")
        .args([
            "sh",
            "-c",
            r#"printf '%s\n' "$$" > "$1"; exec sleep 600"#,
            "bystander",
        ])
        .arg(&bystander_ready)
        .spawn()
        .unwrap();
    let bystander_pid = bystander.id();
    world.children.push(bystander);
    assert_eq!(pids_at(&bystander_ready), vec![bystander_pid]);
    let bystander_identity = identity_reading(bystander_pid);
    assert_eq!(bystander_identity["reading"], "live");

    let mut stop = Command::new(binary());
    stop.args(["process", "stop", "--grace-secs", "1", "--file"])
        .arg(&world.record);
    if matches!(case, RecordedStop::WorkerTimeout) {
        // The signal command returns success without delivering to the leaf.
        // The stop must confirm the same identity even after its parent exits.
        write_executable(
            &dir.path().join("kill"),
            "#!/bin/sh\n[ \"$2\" != \"$HELD_DESCENDANT\" ] || exit 0\nexec /bin/kill \"$@\"\n",
        );
        let path = std::env::var_os("PATH").unwrap_or_default();
        stop.env("HELD_DESCENDANT", descendant.to_string()).env(
            "PATH",
            std::env::join_paths(
                std::iter::once(dir.path().to_path_buf()).chain(std::env::split_paths(&path)),
            )
            .unwrap(),
        );
    }
    let result = if matches!(case, RecordedStop::JobGroup) {
        let reply =
            agent_runtime::group::stop(&world.record, std::time::Duration::from_secs(1)).unwrap();
        reply["stop"].clone()
    } else {
        let out = stop.output().unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(out.status.success(), "{reply}");
        reply["result"]["stop"].clone()
    };
    assert_eq!(identity_reading(leader_pid)["reading"], "gone");
    assert_eq!(
        identity_reading(descendant)["reading"],
        if matches!(case, RecordedStop::Worker) {
            "gone"
        } else {
            "live"
        },
        "detached descendant {descendant}, stop returned {result}"
    );
    assert_eq!(
        identity_reading(session)["reading"],
        if matches!(case, RecordedStop::JobGroup) {
            "live"
        } else {
            "gone"
        }
    );
    assert_eq!(identity_reading(bystander_pid), bystander_identity);
    if matches!(case, RecordedStop::WorkerTimeout) {
        assert_eq!(
            result,
            serde_json::json!({"outcome": "timeout", "pid": descendant}),
        );
    } else {
        assert_eq!(result["outcome"], "stopped", "{result}");
    }
    if matches!(case, RecordedStop::Worker) {
        world.session = None;
    }
}

#[cfg(target_os = "linux")]
#[test]
fn recorded_stop_ends_a_descendant_in_its_own_session() {
    stop_with_a_descendant_in_its_own_session(RecordedStop::Worker);
}

#[cfg(target_os = "linux")]
#[test]
fn recorded_stop_names_a_surviving_descendant_in_its_own_session() {
    stop_with_a_descendant_in_its_own_session(RecordedStop::WorkerTimeout);
}

#[cfg(target_os = "linux")]
#[test]
fn recorded_stop_of_a_job_leaves_a_descendant_in_its_own_group_running() {
    stop_with_a_descendant_in_its_own_session(RecordedStop::JobGroup);
}

/// A non-leader with no terminal, as an SSH server runs a command inside the
/// group it shares with every other session's commands: the lead makes a new
/// group in place, records its leader, and becomes the program; the group
/// reads live with its members and the stop ends that group alone, the
/// server's own group and its other member left running.
#[cfg(target_os = "linux")]
#[test]
fn a_lead_without_a_group_or_terminal_makes_the_group_the_stop_ends_alone() {
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("lane-host-pid");
    // `setsid` leads a new session and group here, the stand-in for the
    // server; its background member runs the lead.
    let server = r#"sleep 600 >/dev/null 2>&1 & printf '%s\n' "$!" > "$3/bystander"
"$1" process lead --file "$2" -- sh -c 'sleep 600 >/dev/null 2>&1 & printf "%s %s\n" "$$" "$!" > "$1/lane"; wait' lane "$3" &
wait"#;
    let child = Command::new("setsid")
        .args(["sh", "-c", server, "server"])
        .arg(binary())
        .arg(&record)
        .arg(dir.path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let server_pid = child.id();
    let _world = GroupWorld {
        record: record.clone(),
        session: Some(server_pid),
        children: vec![child],
    };
    let lane = pids_at(&dir.path().join("lane"));
    let (leader, member) = (lane[0], lane[1]);
    let bystander = pids_at(&dir.path().join("bystander"))[0];
    let recorded: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
    assert_eq!(recorded["pid"], leader, "{recorded}");
    assert_eq!(recorded["start"], identity_reading(leader)["start"]);
    let stat = std::fs::read_to_string(format!("/proc/{leader}/stat")).unwrap();
    let pgrp: u32 = stat[stat.rfind(')').unwrap() + 1..]
        .split_whitespace()
        .nth(2)
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!((pgrp, leader != server_pid), (leader, true));
    let file = record.as_os_str();
    let read = |member: u32| {
        let member = member.to_string();
        reply_of(&[
            "process".as_ref(),
            "group".as_ref(),
            "--file".as_ref(),
            file,
            "--member".as_ref(),
            member.as_ref(),
        ])
    };
    let (code, reply) = read(member);
    assert_eq!(code, Some(0), "{reply}");
    assert_eq!(
        (
            &reply["result"]["reading"],
            &reply["result"]["pid"],
            &reply["result"]["members"],
            &reply["result"]["member"],
        ),
        (
            &serde_json::json!("live"),
            &serde_json::json!(leader),
            &serde_json::json!(2),
            &serde_json::json!(true),
        ),
        "{reply}"
    );
    assert_eq!(read(bystander).1["result"]["member"], false);
    let stop = || {
        reply_of(&[
            "process".as_ref(),
            "stop".as_ref(),
            "--grace-secs".as_ref(),
            "5".as_ref(),
            "--file".as_ref(),
            file,
        ])
    };
    let (code, reply) = stop();
    assert_eq!(code, Some(0), "{reply}");
    assert_eq!(
        reply["result"]["stop"],
        serde_json::json!({"outcome": "stopped", "signaled": 2})
    );
    for pid in [leader, member] {
        assert_eq!(identity_reading(pid)["reading"], "gone", "{pid}");
    }
    for pid in [server_pid, bystander] {
        assert_eq!(identity_reading(pid)["reading"], "live", "{pid}");
    }
    assert_eq!(read(member).1["result"]["reading"], "gone");
    assert_eq!(
        stop().1["result"]["stop"],
        serde_json::json!({"outcome": "already-gone"})
    );
}

/// A caller that leads a group another process is in does not own that
/// group: the lead refuses before it records or runs anything.
#[cfg(target_os = "linux")]
#[test]
fn a_lead_over_a_group_another_process_is_in_refuses_group_shared() {
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("lane-host-pid");
    let shared = r#"sleep 600 >/dev/null 2>&1 &
exec "$1" process lead --file "$2" -- touch "$3/ran""#;
    let child = Command::new("setsid")
        .args(["sh", "-c", shared, "shared"])
        .arg(binary())
        .arg(&record)
        .arg(dir.path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let _world = GroupWorld {
        record: record.clone(),
        session: Some(child.id()),
        children: Vec::new(),
    };
    let out = child.wait_with_output().unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{reply}");
    assert_eq!(reply["refusal"]["key"], "group-shared", "{reply}");
    assert_eq!(refusal_field(&reply, "members").as_deref(), Some("1"));
    assert!(!record.exists() && !dir.path().join("ran").exists());
}

/// A record whose group still runs refuses a second lead over it, whatever
/// the caller's standing: a launch that skipped its stop never starts a
/// second program, and the record stays as it was.
#[test]
fn a_lead_over_a_recorded_group_that_still_runs_refuses_group_live() {
    use std::os::unix::process::CommandExt;
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("lane-host-pid");
    let running = Command::new("sleep")
        .arg("600")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = running.id();
    let _world = GroupWorld {
        record: dir.path().join("none"),
        session: None,
        children: vec![running],
    };
    let identity = identity_reading(pid);
    let text = serde_json::json!({"pid": pid, "start": identity["start"]}).to_string();
    std::fs::write(&record, &text).unwrap();
    let ran = dir.path().join("ran");
    let (code, reply) = reply_of(&[
        "process".as_ref(),
        "lead".as_ref(),
        "--file".as_ref(),
        record.as_os_str(),
        "--".as_ref(),
        "touch".as_ref(),
        ran.as_os_str(),
    ]);
    assert_eq!(code, Some(1), "{reply}");
    assert_eq!(reply["refusal"]["key"], "group-live", "{reply}");
    assert_eq!(refusal_field(&reply, "pid"), Some(pid.to_string()));
    assert_eq!(std::fs::read_to_string(&record).unwrap(), text);
    assert!(!ran.exists());
}

/// A lead whose program cannot be run leaves no record naming a group
/// nothing leads.
#[cfg(target_os = "linux")]
#[test]
fn a_lead_whose_program_cannot_run_removes_its_record_and_refuses_exec_failed() {
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("lane-host-pid");
    let out = Command::new("setsid")
        .arg(binary())
        .args(["process", "lead", "--file"])
        .arg(&record)
        .arg("--")
        .arg(dir.path().join("absent"))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{reply}");
    assert_eq!(reply["refusal"]["key"], "exec-failed", "{reply}");
    assert!(!record.exists());
}

/// The retired `--file --account` lead still records the account beside the
/// leader in the one folder the account picks count, warning `form-retired`;
/// a file anywhere else would leave the worker uncharged, so it refuses
/// before anything is written or run.
#[cfg(target_os = "linux")]
#[test]
fn a_lead_on_an_account_records_it_in_the_counted_folder_and_refuses_any_other() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let state = root.join("accounts");
    let cwd = root.join("cwd");
    let elsewhere = root.join("elsewhere");
    for made in [&cwd, &elsewhere] {
        std::fs::create_dir_all(made).unwrap();
    }
    let lead = |file: &std::path::Path, program: &[&std::ffi::OsStr]| {
        Command::new("setsid")
            .arg(binary())
            .args(["process", "lead", "--file"])
            .arg(file)
            .args(["--account", "/srv/.wclaude", "--"])
            .args(program)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &root)
            .env("GIT_CEILING_DIRECTORIES", &root)
            .env("AGENT_RUNTIME_ACCOUNT_STATE_DIR", &state)
            .current_dir(&cwd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let record = state.join("workers").join("w");
    let child = lead(&record, &["true".as_ref()]);
    let leader = child.id();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let warned = String::from_utf8_lossy(&out.stderr);
    assert!(
        warned.starts_with("agent-runtime: form-retired "),
        "{warned}"
    );
    let recorded: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
    assert_eq!(
        (&recorded["pid"], &recorded["account"]),
        (
            &serde_json::json!(leader),
            &serde_json::json!("/srv/.wclaude")
        ),
        "{recorded}"
    );
    assert!(recorded["start"].is_string(), "{recorded}");
    let outside = elsewhere.join("w");
    let ran = root.join("ran");
    let out = lead(&outside, &["touch".as_ref(), ran.as_os_str()])
        .wait_with_output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{reply}");
    assert_eq!(reply["refusal"]["key"], "group-file-uncounted", "{reply}");
    assert_eq!(
        refusal_field(&reply, "dir"),
        Some(state.join("workers").display().to_string())
    );
    assert!(!outside.exists() && !ran.exists());
}

/// Holds the TERM handler's child even when retiring the worker removes
/// its record. The marker names the identity the handler forked.
#[cfg(target_os = "linux")]
struct LateGroupMember(PathBuf);

#[cfg(target_os = "linux")]
impl LateGroupMember {
    fn identity(&self) -> Option<agent_runtime::process::Identity> {
        let marker = std::fs::read_to_string(&self.0).ok()?;
        let (pid, start) = marker.trim_end().split_once(' ')?;
        let start: u64 = start.parse().ok()?;
        Some(agent_runtime::process::Identity {
            pid: pid.parse().ok()?,
            start: format!("ticks:{start}"),
        })
    }
}

#[cfg(target_os = "linux")]
impl Drop for LateGroupMember {
    #[allow(
        clippy::disallowed_methods,
        reason = "clean up the fixture's exact forked identity after its worker record retires"
    )]
    fn drop(&mut self) {
        if let Some(id) = self.identity() {
            let _ =
                agent_runtime::process::stop_identities(&[id], std::time::Duration::from_secs(1));
        }
    }
}

/// A worker led by its name lands in the folder the account picks count
/// under the root the runtime resolves, here named only in the private env
/// file so a caller's own default (`~/.local/state`) would miss it; the
/// group and stop verbs read the same record by the same name, and the stop
/// removes it once it ended the group.
#[cfg(target_os = "linux")]
#[test]
fn a_worker_led_by_name_is_charged_under_the_root_the_private_env_file_names() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let state = root.join("accounts");
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join(".env.local"),
        format!("AGENT_RUNTIME_ACCOUNT_STATE_DIR={}\n", state.display()),
    )
    .unwrap();
    // Only the private env file names the root: no XDG folder, the home
    // under the scratch root, and no checkout above the project.
    let in_world = |mut command: Command| {
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &root)
            .env("GIT_CEILING_DIRECTORIES", &root)
            .current_dir(&project)
            .stdin(std::process::Stdio::null());
        command
    };
    let record = |name: &str| state.join("workers").join(name);
    let led = |name: &str, program: &[&str]| {
        let mut lead = in_world(Command::new("setsid"));
        let leader = lead
            .arg(binary())
            .args([
                "process",
                "lead",
                "--worker",
                name,
                "--account",
                "/srv/.wclaude",
            ])
            .arg("--")
            .args(program)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        GroupWorld {
            record: record(name),
            session: None,
            children: vec![leader],
        }
    };
    let reply = |args: &[&str]| -> serde_json::Value {
        let mut verb = in_world(Command::new(binary()));
        let out = verb.args(args).output().unwrap();
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let await_reading = |name: &str, reading: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while reply(&["process", "group", "--worker", name])["result"]["reading"] != reading {
            assert!(
                std::time::Instant::now() < deadline,
                "{name} never read {reading}"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    let _world = led("w", &["sleep", "300"]);
    await_reading("w", "live");
    let charges = || {
        agent_runtime::group::charges(
            &agent_runtime::group::workers_dir(&state),
            &agent_runtime::process::still_runs,
        )
        .unwrap()
    };
    assert_eq!(
        charges(),
        std::collections::BTreeMap::from([("/srv/.wclaude".to_owned(), 1)])
    );
    let stopped = reply(&["process", "stop", "--grace-secs", "5", "--worker", "w"]);
    assert_eq!(stopped["result"]["stop"]["outcome"], "stopped", "{stopped}");
    assert_eq!(charges(), std::collections::BTreeMap::new());
    assert!(!record("w").exists());
    // A leader whose TERM handler forks a member into its group and exits:
    // the stop ends that member too, so one stop leaves the group gone and
    // its record removed.
    let late = LateGroupMember(project.join("late-member"));
    let _forked = led(
        "t",
        &[
            "sh",
            "-c",
            // The start is field 22, the 20th field after the command.
            r#"trap '
    sleep 300 >/dev/null 2>&1 &
    child=$!
    read -r stat < "/proc/$child/stat"
    set -- ${stat##*) }
    printf "%s %s\n" "$child" "${20}" > late-member
    exit 0
' TERM
: > trapped
while :; do sleep 1; done"#,
        ],
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !project.join("trapped").exists() {
        assert!(std::time::Instant::now() < deadline, "t never set its trap");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    await_reading("t", "live");
    let stopped = reply(&["process", "stop", "--grace-secs", "5", "--worker", "t"]);
    assert_eq!(stopped["result"]["stop"]["outcome"], "stopped", "{stopped}");
    assert!(!record("t").exists());
    let member = late
        .identity()
        .expect("TERM handler never recorded its child");
    assert_eq!(
        agent_runtime::process::still_runs(&member),
        agent_runtime::reading::Reading::Gone,
        "late group member {} survived worker retirement",
        member.pid,
    );
}

/// The recorded group, read and stopped: a member whose parent exited still
/// names the leader's group and is reached; a process in another group is
/// not. No record reads gone and stops nothing; a record of another shape
/// refuses every verb that reads it.
#[test]
fn the_recorded_group_reads_and_stops_with_its_orphan_and_nothing_else() {
    use std::os::unix::process::CommandExt;
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("lane-host-pid");
    let lane = Command::new("sh")
        .args([
            "-c",
            r#"sleep 600 >/dev/null 2>&1 & printf '%s\n' "$!" > "$1/member"
(sleep 600 >/dev/null 2>&1 & printf '%s\n' "$!" > "$1/orphan")
exec sleep 600"#,
            "lane",
        ])
        .arg(dir.path())
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let leader = lane.id();
    let bystander = Command::new("sleep")
        .arg("600")
        .process_group(0)
        .spawn()
        .unwrap();
    let bystander_pid = bystander.id();
    let _world = GroupWorld {
        record: record.clone(),
        session: None,
        children: vec![lane, bystander],
    };
    let member = pids_at(&dir.path().join("member"))[0];
    let orphan = pids_at(&dir.path().join("orphan"))[0];
    let identity = identity_reading(leader);
    std::fs::write(
        &record,
        serde_json::json!({"pid": leader, "start": identity["start"]}).to_string(),
    )
    .unwrap();
    let file = record.as_os_str();
    let read = |member: u32| {
        let member = member.to_string();
        reply_of(&[
            "process".as_ref(),
            "group".as_ref(),
            "--file".as_ref(),
            file,
            "--member".as_ref(),
            member.as_ref(),
        ])
        .1["result"]
            .clone()
    };
    let live = read(orphan);
    assert_eq!(
        (&live["reading"], &live["members"], &live["member"]),
        (
            &serde_json::json!("live"),
            &serde_json::json!(3),
            &serde_json::json!(true)
        ),
        "{live}"
    );
    assert_eq!(read(bystander_pid)["member"], false);
    let stop = |file: &std::ffi::OsStr| {
        reply_of(&[
            "process".as_ref(),
            "stop".as_ref(),
            "--grace-secs".as_ref(),
            "5".as_ref(),
            "--file".as_ref(),
            file,
        ])
    };
    let (code, reply) = stop(file);
    assert_eq!(code, Some(0), "{reply}");
    assert_eq!(
        reply["result"]["stop"],
        serde_json::json!({"outcome": "stopped", "signaled": 3})
    );
    assert!(record.exists(), "a --file record is its caller's to remove");
    for pid in [leader, member, orphan] {
        assert_eq!(identity_reading(pid)["reading"], "gone", "{pid}");
    }
    assert_eq!(identity_reading(bystander_pid)["reading"], "live");
    assert_eq!(
        read(orphan),
        serde_json::json!({"reading": "gone", "member": false})
    );
    assert_eq!(
        stop(file).1["result"]["stop"],
        serde_json::json!({"outcome": "already-gone"})
    );
    let absent = dir.path().join("absent");
    assert_eq!(
        stop(absent.as_os_str()).1["result"]["stop"],
        serde_json::json!({"outcome": "already-gone"})
    );
    std::fs::write(&record, "4242 Tue Nov 11 09:00:00 2026\n").unwrap();
    for verb in [
        &["process", "group", "--file"][..],
        &["process", "stop", "--file"][..],
    ] {
        let mut args: Vec<&std::ffi::OsStr> = verb.iter().map(|word| word.as_ref()).collect();
        args.push(file);
        let (code, reply) = reply_of(&args);
        assert_eq!(
            (code, &reply["refusal"]["key"]),
            (Some(1), &serde_json::json!("record-shape")),
            "{verb:?}: {reply}"
        );
    }
}

/// A process is the recorded group's where it or one of its ancestors is a
/// member, so a hook its harness runs in a group of its own still reads as
/// the harness's: a member, a child that leads a group of its own under a
/// member, and a process outside the group whose ancestry never meets it,
/// each in the group this row made.
#[cfg(target_os = "linux")]
#[test]
fn a_process_is_the_recorded_groups_where_it_or_an_ancestor_is_a_member() {
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("lane-host-pid");
    let lane = Command::new("sh")
        .args([
            "-c",
            r#"sleep 600 >/dev/null 2>&1 & printf '%s\n' "$!" > "$1/member"
setsid sleep 600 >/dev/null 2>&1 & printf '%s\n' "$!" > "$1/own"
wait"#,
            "lane",
        ])
        .arg(dir.path())
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let leader = lane.id();
    let bystander = Command::new("sleep")
        .arg("600")
        .process_group(0)
        .spawn()
        .unwrap();
    let bystander_pid = bystander.id();
    let member = pids_at(&dir.path().join("member"))[0];
    let own = pids_at(&dir.path().join("own"))[0];
    let _world = GroupWorld {
        record: record.clone(),
        session: Some(own),
        children: vec![lane, bystander],
    };
    let identity = identity_reading(leader);
    std::fs::write(
        &record,
        serde_json::json!({"pid": leader, "start": identity["start"]}).to_string(),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let stat = std::fs::read_to_string(format!("/proc/{own}/stat")).unwrap();
        let pgrp: u32 = stat[stat.rfind(')').unwrap() + 1..]
            .split_whitespace()
            .nth(2)
            .unwrap()
            .parse()
            .unwrap();
        if pgrp == own {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "child {own} did not leave process group {pgrp} to lead its own"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    for (case, pid, want) in [
        ("a member", member, true),
        ("a child in a group of its own under a member", own, true),
        ("neither", bystander_pid, false),
    ] {
        let pid = pid.to_string();
        let (code, reply) = reply_of(&[
            "process".as_ref(),
            "group".as_ref(),
            "--file".as_ref(),
            record.as_os_str(),
            "--member".as_ref(),
            pid.as_ref(),
        ]);
        assert_eq!(code, Some(0), "{case}: {reply}");
        assert_eq!(
            (&reply["result"]["reading"], &reply["result"]["member"]),
            (&serde_json::json!("live"), &serde_json::json!(want)),
            "{case}: {reply}"
        );
    }
}

/// A launch into a window whose shell runs under another that waits on it,
/// as tmux's `sh -c` holds a default command under dash, records the
/// harness itself: the process the launch line `exec`s, by its own pid and
/// start, never the wrapper that holds the pane. The trailing `:` keeps
/// bash from replacing itself, so the wrapper stands on every host.
#[test]
#[cfg(target_os = "linux")]
fn a_launch_under_a_waiting_shell_records_the_harness_itself() {
    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    pane.tmux(&["set-option", "-g", "default-command", "/bin/sh; :"]);
    let own_pid = dir.path().join("harness-pid");
    let program = dir.path().join("bin").join("claude");
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    write_executable(
        &program,
        format!(
            "#!/bin/bash\nprintf '%s\\n' \"$$\" > '{}'\nprintf '\\342\\235\\257\\302\\240\\n'\nread -r _\n",
            own_pid.display()
        ),
    );
    let home = dir.path().join("home");
    plant_login(&home);
    let intent = dir.path().join("intent.json");
    std::fs::write(
        &intent,
        serde_json::json!({"harness": "claude", "home": home, "cwd": dir.path(), "program": program})
            .to_string(),
    )
    .unwrap();
    let record = dir.path().join("record.json");
    let out = Command::new(binary())
        .env("XDG_CONFIG_HOME", dir.path())
        .args(["launch", "--intent"])
        .arg(&intent)
        .arg("--record")
        .arg(&record)
        .arg("--socket")
        .arg(&pane.socket)
        .args(["--session", &pane.session, "--window-name", "lane"])
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("no reply: {}", String::from_utf8_lossy(&out.stderr)));
    assert_eq!(reply["ok"], true, "{reply}");
    let recorded: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    assert_eq!(recorded["record_version"], 2);
    assert_eq!(recorded["revision"], 1);
    assert_eq!(recorded["pane"]["host"], "tmux");
    // Jarvis reads the launch reply's existing untagged pane identity.
    let mut expected = recorded.clone();
    expected.as_object_mut().unwrap().remove("record_version");
    expected.as_object_mut().unwrap().remove("revision");
    expected["pane"].as_object_mut().unwrap().remove("host");
    assert_eq!(reply["protocol"], "agent-runtime-v1");
    assert_eq!(reply["result"], expected);
    // The launch answers once it has typed its line, which the pane's shell
    // may not have run yet, so the row waits for the harness's own write.
    let harness_pid = pids_at(&own_pid)[0];
    let lane = recorded["pane"]["id"].as_str().expect("the record's pane");
    let pane_pid: u32 = pane
        .tmux(&["display-message", "-p", "-t", lane, "#{pane_pid}"])
        .trim()
        .parse()
        .unwrap();
    assert_ne!(pane_pid, harness_pid, "the wrapper holds the pane");
    // The first read once the harness is up records its process.
    let result = inspect(&record, &recorded);
    assert_eq!(result["harness_process"]["pid"], harness_pid, "{result}");
    assert_eq!(
        result["harness_process"]["start"],
        identity_reading(harness_pid)["start"]
    );
}

/// A Claude stored login in `home`, which a launch billing that home signs
/// in with where no token file is declared for it.
fn plant_login(home: &Path) {
    std::fs::create_dir_all(home).unwrap();
    std::fs::write(
        home.join(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"planted","subscriptionType":"max"}}"#,
    )
    .unwrap();
}

/// `agent-runtime launch` of an intent billing a named Claude home, a
/// Claude intent's home or account or a Pi `pi-claude/` intent's account,
/// signs in as that home whatever the tmux server's environment holds: the
/// server's token never reaches the harness, the token file the setting
/// declares for the home does, and a home it declares nothing for signs in
/// by its stored login, no token in the environment. A home holding no
/// sign-in, a declared file absent, empty or unreadable among them, refuses
/// before any window opens, naming the home, the cause and the file. Each
/// row: the case, the harness and the field naming the home, the declared
/// file, whether the home holds a stored login, and the token the harness
/// holds or the refusal's cause.
#[test]
fn a_launch_naming_a_claude_home_signs_in_as_that_home_alone() {
    #[derive(Clone, Copy)]
    enum File {
        None,
        Held,
        Absent,
        Empty,
        Directory,
    }
    enum Want {
        Holds(Option<&'static str>),
        Refused(&'static str),
    }
    let rows = [
        (
            "a Claude home by file",
            "claude",
            "home",
            File::Held,
            false,
            Want::Holds(Some("file-token")),
        ),
        (
            "a Claude home by login",
            "claude",
            "home",
            File::None,
            true,
            Want::Holds(None),
        ),
        (
            "a Claude account by file",
            "claude",
            "account",
            File::Held,
            false,
            Want::Holds(Some("file-token")),
        ),
        (
            "a Claude account by login",
            "claude",
            "account",
            File::None,
            true,
            Want::Holds(None),
        ),
        (
            "a Pi seat by file",
            "pi",
            "account",
            File::Held,
            false,
            Want::Holds(Some("file-token")),
        ),
        (
            "a Pi seat by login",
            "pi",
            "account",
            File::None,
            true,
            Want::Holds(None),
        ),
        (
            "a declared file absent",
            "claude",
            "home",
            File::Absent,
            true,
            Want::Refused("declared-token-absent"),
        ),
        (
            "a declared file empty",
            "claude",
            "home",
            File::Empty,
            true,
            Want::Refused("declared-token-absent"),
        ),
        (
            "a declared directory",
            "claude",
            "home",
            File::Directory,
            true,
            Want::Refused("declared-token-unreadable"),
        ),
        (
            "neither",
            "claude",
            "home",
            File::None,
            false,
            Want::Refused("no-credential"),
        ),
    ];
    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    pane.tmux(&[
        "set-environment",
        "-g",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "inherited",
    ]);
    for (n, (case, harness, field, file, stored, want)) in rows.into_iter().enumerate() {
        let row = dir.path().join(format!("row{n}"));
        let seen = row.join("seen-token");
        let program = row.join("bin").join(harness);
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        write_executable(
            &program,
            format!(
                "#!/bin/bash\nprintf '%s\\n' \"${{CLAUDE_CODE_OAUTH_TOKEN-unset}}\" > '{seen}.part' && mv '{seen}.part' '{seen}'\nread -r _\n",
                seen = seen.display()
            ),
        );
        let home = row.join("home");
        std::fs::create_dir_all(&home).unwrap();
        if stored {
            plant_login(&home);
        }
        let token = row.join("home.token");
        match file {
            File::Held => std::fs::write(&token, "file-token\n").unwrap(),
            File::Empty => std::fs::write(&token, "\n").unwrap(),
            File::Directory => std::fs::create_dir_all(&token).unwrap(),
            File::None | File::Absent => {}
        }
        let mut body = serde_json::json!({"harness": harness, "cwd": row, "program": program});
        body[field] = serde_json::json!(home);
        if harness == "pi" {
            body["model"] = serde_json::json!("pi-claude/claude-fable-5-1");
        }
        let intent = row.join("intent.json");
        std::fs::write(&intent, body.to_string()).unwrap();
        let setting = match file {
            File::None => String::new(),
            File::Held | File::Absent | File::Empty | File::Directory => {
                format!("{}={}", home.display(), token.display())
            }
        };
        let windows = pane.tmux(&["list-windows", "-a", "-F", "#{window_id}"]);
        let out = Command::new(binary())
            .current_dir(&row)
            .env("XDG_CONFIG_HOME", &row)
            .args(["launch", "--intent"])
            .arg(&intent)
            .arg("--record")
            .arg(row.join("record.json"))
            .arg("--socket")
            .arg(&pane.socket)
            .args(["--session", &pane.session, "--window-name", "lane"])
            .env("AGENT_RUNTIME_ACCOUNT_TOKEN_FILES", &setting)
            .output()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| {
            panic!("{case}: no reply: {}", String::from_utf8_lossy(&out.stderr))
        });
        match want {
            Want::Holds(holds) => {
                assert_eq!(reply["ok"], true, "{case}: {reply}");
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
                let text = loop {
                    if let Ok(text) = std::fs::read_to_string(&seen) {
                        break text;
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "{case}: the harness never ran"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(50));
                };
                assert_eq!(text.trim_end(), holds.unwrap_or("unset"), "{case}");
            }
            Want::Refused(cause) => {
                assert_eq!(
                    reply["refusal"]["key"], "successor-not-signed-in",
                    "{case}: {reply}"
                );
                let mut fields = vec![
                    serde_json::json!(["account", home.display().to_string()]),
                    serde_json::json!(["cause", cause]),
                ];
                if !matches!(file, File::None) {
                    fields.push(serde_json::json!(["file", token.display().to_string()]));
                }
                assert_eq!(
                    reply["refusal"]["fields"],
                    serde_json::json!(fields),
                    "{case}: {reply}"
                );
                assert_eq!(
                    pane.tmux(&["list-windows", "-a", "-F", "#{window_id}"]),
                    windows,
                    "{case}: no window opened"
                );
                assert!(!seen.exists(), "{case}: the harness never ran");
            }
        }
    }
}

/// An adoption records the harness identity read in the pane's foreground,
/// never the caller's word for it, and the permission mode that harness
/// last stated in its pane's rows for the conversation the adoption names,
/// never its launch words or the launch setting's: with no such statement,
/// the exact cause it is unread by, and no posture; a record of another,
/// live controller refuses `overseer-live`; a pane holding no harness
/// refuses `pane-not-harness`; the same pane adopted again is healed in
/// place.
#[test]
fn adopt_controller_binds_the_harness_read_in_the_pane_and_refuses_a_live_record_or_a_shell() {
    use serde_json::json;

    // A child this test holds, killed and reaped on drop whatever is asserted.
    struct Held(std::process::Child);
    impl Drop for Held {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let pane = PrivatePane::start(dir.path());
    // The harness runs under a shell that waits on it, as tmux's `sh -c`
    // does under dash, on every host: the trailing `:` keeps bash from
    // replacing itself too. The harness is the shell's child, never the
    // pane's own process.
    let own_pid = dir.path().join("harness-pid");
    let stub = dir.path().join("bin").join("claude");
    std::fs::create_dir_all(stub.parent().unwrap()).unwrap();
    write_executable(
        &stub,
        format!(
            "#!/bin/bash\nprintf '%s\\n' \"$$\" > '{}'\necho ready\nread -r _\n",
            own_pid.display()
        ),
    );
    pane.tmux(&[
        "respawn-pane",
        "-k",
        "-t",
        &pane.pane,
        &format!("'{}'; :", stub.display()),
    ]);
    pane.await_row(&|row| row == "ready");
    let record = dir.path().join("workflow-state-oversee.json");
    std::fs::write(&record, r#"{"intents": []}"#).unwrap();
    let cwd = dir.path().display().to_string();
    let socket = pane.socket.display().to_string();
    // An adoption naming no directory, as a Jarvis pane adoption, reads
    // the one its harness runs in where the host keeps `/proc`.
    let adopt_in = |target: &str, named_cwd: bool| -> (Option<i32>, serde_json::Value) {
        let out = Command::new(binary())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", dir.path())
            .env("TMPDIR", dir.path())
            .env("LANG", "C.UTF-8")
            .args(["controller", "adopt", "--record"])
            .arg(&record)
            .args(["--pane", target, "--socket", &socket, "--harness", "claude"])
            .args(["--session-id", "by-hand-1", "--account", &cwd])
            .args(if named_cwd {
                vec!["--cwd", &cwd]
            } else {
                vec![]
            })
            .output()
            .unwrap();
        let reply = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("no reply: {}", String::from_utf8_lossy(&out.stderr)));
        (out.status.code(), reply)
    };
    let adopt = |target: &str| adopt_in(target, true);
    // The same adoption by a request file naming the posture's words alone.
    let adopt_naming_words =
        |words: serde_json::Value, named_cwd| -> (Option<i32>, serde_json::Value) {
            let request = dir.path().join("adopt-request.json");
            let mut body = json!({
                "pane": pane.pane,
                "socket": socket,
                "harness": "claude",
                "session_id": "by-hand-1",
                "account": cwd,
                "extra_args": words,
            });
            if named_cwd {
                body["cwd"] = json!(cwd);
            }
            std::fs::write(&request, body.to_string()).unwrap();
            let out = Command::new(binary())
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", dir.path())
                .env("TMPDIR", dir.path())
                .env("LANG", "C.UTF-8")
                .args(["controller", "adopt", "--record"])
                .arg(&record)
                .arg("--request")
                .arg(&request)
                .output()
                .unwrap();
            let reply = serde_json::from_slice(&out.stdout)
                .unwrap_or_else(|_| panic!("no reply: {}", String::from_utf8_lossy(&out.stderr)));
            (out.status.code(), reply)
        };
    let fleet = || -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap()
    };
    let harness_pid: u32 = std::fs::read_to_string(&own_pid)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let pane_pid: u32 = pane
        .tmux(&["display-message", "-p", "-t", &pane.pane, "#{pane_pid}"])
        .trim()
        .parse()
        .unwrap();
    assert_ne!(pane_pid, harness_pid, "the wrapper holds the pane");
    let rows = agent_runtime::rows::session_file(
        &dir.path().join(agent_runtime::rows::OVERSEER_DIR),
        u32::try_from(pane.server_pid).unwrap(),
        &pane.pane,
    );
    // Rows the pane's Claude harness writes: a conversation it opened from
    // `source`, then the mode a turn end stated.
    let say = |pid, session: &str, source: &str, mode: &str| {
        let identity = identity_reading(pid);
        let start = json!({"at": 1, "event": "SessionStart", "harness": "claude",
                           "session_id": session, "source": source,
                           "harness_pid": pid, "harness_start": identity["start"]});
        let stop = json!({"at": 2, "event": "Stop", "harness": "claude",
                          "session_id": session, "permission_mode": mode,
                          "harness_pid": pid, "harness_start": identity["start"]});
        let mut text = std::fs::read_to_string(&rows).unwrap_or_default();
        text.push_str(&format!("{start}\n{stop}\n"));
        std::fs::write(&rows, text).unwrap();
    };
    let unread = |cause: &str| {
        json!([format!(
            "permission-unread pane={} cause={cause}",
            pane.pane
        )])
    };

    let (code, answer) = adopt_in(&pane.pane, !cfg!(target_os = "linux"));
    assert_eq!(code, Some(0), "{answer}");
    assert_eq!(
        answer["result"],
        json!({"generation": 1, "healed": false, "notices": unread("rows-unrecorded")})
    );
    let overseer = fleet()["controller"].clone();
    // The record names the rows file the adoption read, made ready for its
    // hook, so a row its harness states later, its session's opening row
    // written before that directory stood or not, is read: the record need
    // name no directory.
    let named = std::path::PathBuf::from(overseer["session_rows"].as_str().unwrap());
    assert_eq!(
        std::fs::canonicalize(named.parent().unwrap()).unwrap(),
        std::fs::canonicalize(rows.parent().unwrap()).unwrap(),
        "{overseer}"
    );
    assert_eq!(named.file_name(), rows.file_name(), "{overseer}");
    let posture = || {
        let overseer: agent_runtime::controller::Overseer =
            serde_json::from_value(fleet()["controller"].clone()).unwrap();
        agent_runtime::controller::views::Record::read(Some(&overseer))
            .unwrap()
            .posture()
    };
    assert_eq!(
        posture(),
        Err(agent_runtime::controller::views::PermissionUnread {
            cause: "rows-unrecorded"
        })
    );
    std::fs::write(
        &named,
        format!(
            "{}\n",
            json!({"at": 1, "event": "UserPromptSubmit", "harness": "claude",
                   "session_id": "by-hand-1", "permission_mode": "plan",
                   "harness_pid": harness_pid, "harness_start": identity_reading(harness_pid)["start"]})
        ),
    )
    .unwrap();
    assert_eq!(
        posture(),
        Ok(agent_runtime::controller::views::Posture::Reported {
            permission: agent_runtime::launch::Permission::Native,
            extra_args: vec!["--permission-mode".to_owned(), "plan".to_owned()],
        })
    );
    std::fs::remove_file(&named).unwrap();
    assert_eq!(overseer["pane"], pane.pane);
    assert_eq!(overseer["server"], pane.server_pid.to_string());
    assert_eq!(overseer["server_start"], pane.server_start);
    assert_eq!(overseer["window"], pane.window);
    assert_eq!(overseer["harness_pid"], harness_pid);
    assert_eq!(
        overseer["harness_start"],
        identity_reading(harness_pid)["start"]
    );
    assert_eq!(overseer["session_id"], "by-hand-1");
    // No row states its mode: no posture, never its launch words' or the
    // launch setting's, a full bypass when unset as here.
    assert_eq!(overseer.get("permission"), None, "{overseer}");
    assert_eq!(overseer["permission_unread"], "rows-unrecorded");
    // Named words alone spell the posture, whatever the harness was
    // launched under: never native beside a full-bypass word, which the
    // successor's launch refuses.
    let (code, answer) = adopt_naming_words(json!(["--dangerously-skip-permissions"]), true);
    assert_eq!(code, Some(0), "{answer}");
    assert_eq!(answer["result"]["healed"], true, "{answer}");
    let overseer = fleet()["controller"].clone();
    assert_eq!(overseer["permission"], "bypass");
    assert_eq!(
        overseer["extra_args"],
        json!(["--dangerously-skip-permissions"])
    );
    assert_eq!(overseer.get("permission_unread"), None, "{overseer}");
    // The same pane and process adopted again naming nothing, still no row
    // stating its mode: the named bypass, which the harness may not run
    // under, is dropped for the cause.
    let (code, answer) = adopt(&pane.pane);
    assert_eq!(code, Some(0), "{answer}");
    assert_eq!(answer["result"]["healed"], true, "{answer}");
    assert_eq!(answer["result"]["notices"], unread("rows-unrecorded"));
    let overseer = fleet()["controller"].clone();
    assert_eq!(overseer.get("permission"), None, "{overseer}");
    assert_eq!(overseer["permission_unread"], "rows-unrecorded");
    // Its harness states Plan for the conversation adopted: that mode, in
    // Claude's own words.
    say(harness_pid, "by-hand-1", "startup", "plan");
    let (code, answer) = adopt(&pane.pane);
    assert_eq!(code, Some(0), "{answer}");
    assert_eq!(answer["result"].get("notices"), None, "{answer}");
    let overseer = fleet()["controller"].clone();
    assert_eq!(overseer["permission"], "native");
    assert_eq!(overseer["extra_args"], json!(["--permission-mode", "plan"]));
    assert_eq!(overseer.get("permission_unread"), None, "{overseer}");
    // A cleared conversation's window, which the adoption does not name.
    say(harness_pid, "cleared-2", "clear", "bypassPermissions");
    let (_, answer) = adopt(&pane.pane);
    assert_eq!(answer["result"]["notices"], unread("conversation-mismatch"));
    let overseer = fleet()["controller"].clone();
    assert_eq!(overseer.get("permission"), None, "{overseer}");
    assert_eq!(overseer["permission_unread"], "conversation-mismatch");
    // A new process reuses the pane and resumes the same conversation. It
    // has not written its start row, so the latest bypass is the old process's.
    say(harness_pid, "by-hand-1", "resume", "bypassPermissions");
    let prior = fleet();
    let stale_rows = std::fs::read_to_string(&rows).unwrap();
    let replacement_cwd = dir.path().join("replacement-cwd");
    std::fs::create_dir(&replacement_cwd).unwrap();
    std::fs::remove_file(&own_pid).unwrap();
    pane.tmux(&[
        "respawn-pane",
        "-k",
        "-t",
        &pane.pane,
        &format!(
            "cd '{}' && '{}' --dangerously-skip-permissions; :",
            replacement_cwd.display(),
            stub.display()
        ),
    ]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::fs::read_to_string(&own_pid).map_or(true, |pid| !pid.ends_with('\n')) {
        assert!(
            std::time::Instant::now() < deadline,
            "the harness never restarted"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let replacement_pid: u32 = std::fs::read_to_string(&own_pid)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    std::fs::remove_dir(&replacement_cwd).unwrap();
    for (case, legacy, named_cwd) in [
        ("lost start", false, true),
        ("lost start, legacy rows", true, true),
        ("cwd-less", false, false),
    ] {
        std::fs::write(&record, prior.to_string()).unwrap();
        if legacy {
            let unstamped: String = stale_rows
                .lines()
                .map(|line| {
                    let mut row: serde_json::Map<String, serde_json::Value> =
                        serde_json::from_str(line).unwrap();
                    row.remove("harness_pid");
                    row.remove("harness_start");
                    format!("{}\n", serde_json::Value::Object(row))
                })
                .collect();
            std::fs::write(&rows, unstamped).unwrap();
        } else {
            std::fs::write(&rows, &stale_rows).unwrap();
        }
        let (code, answer) = if named_cwd {
            adopt(&pane.pane)
        } else {
            // No checkout can resolve from the replacement's cwd. Naming
            // permission lets this adoption write the healed record anyway.
            adopt_naming_words(json!(["--permission-mode", "plan"]), false)
        };
        assert_eq!(code, Some(0), "{case}: {answer}");
        assert_eq!(answer["result"]["healed"], true, "{case}: {answer}");
        let healed = fleet()["controller"].clone();
        assert_eq!(healed["harness_pid"], replacement_pid, "{case}: {healed}");
        if named_cwd {
            let cause = if legacy {
                "rows-owner-unread"
            } else {
                "rows-unrecorded"
            };
            assert_eq!(healed["permission_unread"], cause, "{case}: {healed}");
            assert!(healed.get("permission").is_none(), "{case}: {healed}");
            assert_eq!(
                posture(),
                Err(agent_runtime::controller::views::PermissionUnread { cause }),
                "{case}: {healed}"
            );
        } else {
            assert!(healed.get("session_rows").is_none(), "{case}: {healed}");
        }
    }
    // The replacement's own start and turn end state its mode.
    say(replacement_pid, "by-hand-1", "resume", "bypassPermissions");
    let (_, answer) = adopt(&pane.pane);
    assert_eq!(answer["result"]["healed"], true, "{answer}");
    let overseer = fleet()["controller"].clone();
    assert_eq!(overseer["generation"], 1);
    assert_eq!(overseer["permission"], "bypass");
    assert_eq!(overseer["extra_args"], json!([]));
    assert_eq!(overseer.get("permission_unread"), None, "{overseer}");
    // A pane whose foreground is no harness.
    let idle = pane
        .tmux(&[
            "new-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            &pane.session,
            "exec sleep 600",
        ])
        .trim()
        .to_owned();
    let (code, answer) = adopt(&idle);
    assert_eq!(code, Some(1), "{answer}");
    assert_eq!(answer["refusal"]["key"], "pane-not-harness", "{answer}");
    // Another, live controller recorded: a second one is refused.
    let live = Held(Command::new("sleep").arg("600").spawn().unwrap());
    let identity = identity_reading(live.0.id());
    let mut doc = fleet();
    doc["controller"] = json!({
        "runtime": "tmux",
        "generation": 3,
        "server": pane.server_pid.to_string(),
        "server_start": pane.server_start,
        "server_socket": socket,
        "pane": "%99",
        "window": "@99",
        "harness_pid": live.0.id().to_string(),
        "harness_start": identity["start"],
        "harness": "claude",
        "cwd": cwd,
    });
    std::fs::write(&record, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    let (code, answer) = adopt(&pane.pane);
    assert_eq!(code, Some(1), "{answer}");
    assert_eq!(answer["refusal"]["key"], "overseer-live", "{answer}");
    assert_eq!(fleet()["controller"]["pane"], "%99", "nothing written");
    // That controller gone: adopted at the next generation.
    drop(live);
    let (code, answer) = adopt(&pane.pane);
    assert_eq!(code, Some(0), "{answer}");
    assert_eq!(answer["result"]["generation"], 4);
    assert_eq!(fleet()["controller"]["pane"], pane.pane);
}

/// The room a session inside a lane reads is its own `CODEX_HOME`'s, never
/// the default home under `HOME`.
#[test]
fn subagent_room_reads_the_config_under_codex_home() {
    let root = tempfile::tempdir().unwrap();
    let codex_home = root.path().join("lane-home");
    std::fs::create_dir_all(&codex_home).unwrap();
    std::fs::write(
        codex_home.join("config.toml"),
        "[features.multi_agent_v2]\nmax_concurrent_threads_per_session = 8\n",
    )
    .unwrap();
    let out = Command::new(binary())
        .args(["subagent", "room", "--harness", "codex"])
        .env_clear()
        .env("HOME", root.path())
        .env("CODEX_HOME", &codex_home)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{reply}");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        reply["result"],
        serde_json::json!({
            "config_path": codex_home.join("config.toml"),
            "effective_cap": 8,
            "cap_source": "config",
            "in_use": "unread",
        })
    );
}

/// A root for a row that runs the wrapper, under the build's own temporary
/// folder: under `/tmp` the wrapper's private `/tmp` would take a write to
/// the row's home for a granted one.
fn wrapper_root() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    assert!(!root.starts_with("/tmp"), "{}", root.display());
    (dir, root)
}

#[cfg(target_os = "linux")]
fn wrapper_fixture(test: &str) -> Option<PathBuf> {
    const ROOT: &str = "KENDEX_WRAPPER_FIXTURE_ROOT";
    if let Some(root) = std::env::var_os(ROOT) {
        return Some(root.into());
    }
    let (_dir, root) = wrapper_root();
    let home = root.join("home");
    let out = isolation::program(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .env(ROOT, &root)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("1 passed;"),
        "{test}: {stdout}\n{}",
        isolation::stderr(&out)
    );
    None
}

/// The wrapper's environment and words for `grants`, run as the pane's
/// line would run them: the environment set on the wrapper's process, the
/// words after its name. Grants with no display and no token spell no word
/// the pane's shell expands. The launch publisher uses the fixture's home.
#[cfg(target_os = "linux")]
fn plain_wrapper(
    grants: &agent_runtime::confine::Grants,
    home: &Path,
) -> (Vec<(String, String)>, Vec<String>) {
    use agent_runtime::confine::{Confinement, Word};
    use agent_runtime::launch;

    assert_eq!(std::env::home_dir().as_deref(), Some(home));
    let intent = serde_json::from_value(serde_json::json!({
        "harness": "claude", "cwd": home, "grants": grants,
    }))
    .unwrap();
    let command = launch::build(&intent).unwrap();
    let Some(Confinement::Confined { wrapper }) = &command.confinement else {
        panic!("expected a confined fixture")
    };
    command.prepare_tmux().unwrap().publish_inputs().unwrap();
    let plain = |word| match word {
        Word::Plain(word) => word,
        Word::Display(_) | Word::Text(_) | Word::CopilotToken(_) => {
            panic!("a shell word without its grant")
        }
    };
    let env = wrapper
        .env
        .clone()
        .into_iter()
        .map(|(name, value)| (name, plain(value)))
        .collect();
    (env, wrapper.words.iter().cloned().map(plain).collect())
}

#[test]
#[cfg(target_os = "linux")]
fn a_readable_main_checkout_keeps_its_nested_worktree_writable() {
    let Some(root) = wrapper_fixture("a_readable_main_checkout_keeps_its_nested_worktree_writable")
    else {
        return;
    };
    let home = root.join("home");
    let main = home.join("main");
    let worktree = main.join("worktrees/lane");
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(main.join("settings"), "planted settings\n").unwrap();
    let grants = serde_json::from_value(serde_json::json!({
        "file": worktree.join("grants.json"),
        "readable": [&main],
        "writable": [&worktree],
    }))
    .unwrap();
    let (env, words) = plain_wrapper(&grants, &home);
    let out = Command::new("bwrap")
        .args(words)
        .args([
            "/bin/sh",
            "-ec",
            r#"test "$(cat "$1/settings")" = 'planted settings'
if touch "$1/main-write" 2>/dev/null; then exit 42; fi
touch "$2/lane-write""#,
            "fixture",
        ])
        .args([&main, &worktree])
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .envs(env)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(worktree.join("lane-write").is_file());
}

#[test]
#[cfg(target_os = "linux")]
fn an_offline_worker_can_start_bubblewrap_with_a_private_proc() {
    let Some(root) = wrapper_fixture("an_offline_worker_can_start_bubblewrap_with_a_private_proc")
    else {
        return;
    };
    let home = root.join("home");
    std::fs::create_dir(&home).unwrap();
    let grants =
        serde_json::from_value(serde_json::json!({"file": root.join("grants.json")})).unwrap();
    let (env, words) = plain_wrapper(&grants, &home);
    let out = Command::new("bwrap")
        .args(words)
        .args([
            "/bin/sh",
            "-ec",
            r#"
        outer=$(readlink /proc/self/ns/pid)
        exec bwrap --unshare-user --unshare-pid --die-with-parent \
            --ro-bind /usr /usr --ro-bind /bin /bin --ro-bind /lib /lib \
            --ro-bind-try /lib64 /lib64 --proc /proc -- /bin/sh -ec '
                ns=$(readlink /proc/1/ns/pid)
                test "$(readlink /proc/self/ns/pid)" = "$ns"
                test "$ns" != "$1"
            ' inner "$outer"
        "#,
        ])
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .envs(env)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
#[cfg(target_os = "linux")]
fn a_shared_process_list_refuses_access_through_a_host_peers_proc_entries() {
    struct Peer(std::process::Child);
    impl Drop for Peer {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let Some(root) =
        wrapper_fixture("a_shared_process_list_refuses_access_through_a_host_peers_proc_entries")
    else {
        return;
    };
    let home = root.join("home");
    std::fs::create_dir(&home).unwrap();
    let planted = home.join("planted");
    std::fs::write(&planted, "host process fixture").unwrap();
    // A multicall coreutils binary selects its applet by this basename.
    let executable = home.join("sleep");
    std::fs::copy("/usr/bin/sleep", &executable).unwrap();
    let peer = Peer(
        Command::new("/bin/sh")
            .args(["-ec", "exec 9<\"$1\"; exec \"$2\" 120", "fixture"])
            .args([&planted, &executable])
            .current_dir(&home)
            .env_clear()
            .env("PROC_FIXTURE", "planted")
            .spawn()
            .unwrap(),
    );
    let proc = PathBuf::from(format!("/proc/{}", peer.0.id()));
    let descriptor = proc.join("fd/9");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !std::fs::read_link(&descriptor).is_ok_and(|path| path == planted) {
        assert!(
            std::time::Instant::now() < deadline,
            "host did not plant its descriptor"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        std::fs::read(&descriptor).is_ok_and(|bytes| bytes == b"host process fixture"),
        "host cannot read the planted descriptor"
    );
    let mapping = loop {
        let maps = std::fs::read_to_string(proc.join("maps")).unwrap();
        if let Some(entry) = maps.lines().find_map(|line| {
            let (range, path) = line.split_once(' ')?;
            path.ends_with(executable.to_str().unwrap())
                .then(|| range.to_owned())
        }) {
            break entry;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "host did not find the peer's planted mapping"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(
        std::fs::read_dir(proc.join("map_files"))
            .unwrap()
            .any(|entry| {
                entry.is_ok_and(|entry| entry.file_name() == std::ffi::OsStr::new(&mapping))
            }),
        "host map_files does not list the planted mapping"
    );
    let root_plant = proc.join("root").join(planted.strip_prefix("/").unwrap());
    assert!(
        std::fs::read(&root_plant).is_ok_and(|bytes| bytes == b"host process fixture"),
        "host cannot read the planted file through the peer root"
    );
    assert!(
        std::fs::read(proc.join("environ")).is_ok_and(|bytes| bytes
            .split(|byte| *byte == 0)
            .any(|entry| entry == b"PROC_FIXTURE=planted")),
        "host cannot read the planted peer environment"
    );
    let pid_ns = std::fs::read_link("/proc/self/ns/pid").unwrap();
    let user_ns = std::fs::read_link("/proc/self/ns/user").unwrap();
    let grants =
        serde_json::from_value(serde_json::json!({"file": root.join("grants.json")})).unwrap();
    let (env, words) = plain_wrapper(&grants, &home);
    let out = Command::new("bwrap")
        .args(words)
        .args([
            "/bin/sh",
            "-ec",
            r#"
test -d "$1"
test "$(readlink /proc/self/ns/pid)" = "$3"
test "$(readlink /proc/self/ns/user)" != "$4"
opens() { ( : < "$1" ) 2>/dev/null; }
require_no_open() {
    if opens "$2"; then printf 'opened: %s\n' "$1"; exit 42; fi
}
require_no_link() {
    if readlink "$2" >/dev/null 2>&1; then printf 'resolved: %s\n' "$1"; exit 42; fi
}
require_no_open root "$2"
require_no_open cwd "$1/cwd/"
require_no_open environ "$1/environ"
ls -1 "$1/fd/" | grep -qx 9
require_no_link fd-descriptor "$1/fd/9"
require_no_open fd-descriptor "$1/fd/9"
task=$1/task/${1##*/}
require_no_link task-fd-descriptor "$task/fd/9"
require_no_open task-fd-descriptor "$task/fd/9"
require_no_link task-root "$task/root"
require_no_open task-root "$task/root${2#"$1/root"}"
require_no_link task-cwd "$task/cwd"
require_no_open task-cwd "$task/cwd/"
require_no_open mem "$1/mem"
require_no_open maps "$1/maps"
if ls -a "$1/map_files/" >/dev/null 2>&1; then
    echo 'listed: map_files directory'
    exit 42
fi
require_no_link map-files-entry "$1/map_files/$5"
require_no_open map-files-entry "$1/map_files/$5"
if ( IFS= read -r line || [ -n "$line" ] ) 2>/dev/null < "$1/fdinfo/9"; then
    echo 'readable: fdinfo'
    exit 42
fi
"#,
            "fixture",
        ])
        .args([&proc, &root_plant, &pid_ns, &user_ns])
        .arg(mapping)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .envs(env)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
#[cfg(target_os = "linux")]
fn another_mount_only_exposes_the_named_disk_path_and_refuses_a_home_alias() {
    use agent_runtime::{Error, confine::linux_words};
    const CHILD: &str = "KENDEX_FIXTURE_DISK_ROOT";
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        let home = root.join("home");
        let disk = root.join("disk");
        let work = root.join("lane");
        std::fs::create_dir(disk.join("package")).unwrap();
        std::fs::write(disk.join("package/tool"), "allowed").unwrap();
        let private = disk.join("unrelated");
        std::fs::write(&private, "planted outside disk input").unwrap();
        assert_eq!(
            std::fs::read_to_string(&private).unwrap(),
            "planted outside disk input"
        );
        let mut grants: agent_runtime::confine::Grants = serde_json::from_value(serde_json::json!({
            "file": work.join("grants.json"), "writable": [&work], "readable": [disk.join("package")],
        })).unwrap();
        let (env, words) = plain_wrapper(&grants, &home);
        let out = Command::new("bwrap")
            .args(words)
            .args([
                "/bin/sh",
                "-ec",
                r#"
                test "$(cat "$1/package/tool")" = allowed
                if cat "$1/unrelated"; then exit 42; fi
            "#,
                "worker",
            ])
            .arg(&disk)
            .env_clear()
            .env("HOME", &home)
            .env("PATH", "/usr/bin:/bin")
            .envs(env)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains(private.to_str().unwrap()));
        let alias = root.join("alias");
        assert_eq!(
            std::fs::read_to_string(alias.join("marker")).unwrap(),
            "planted home input"
        );
        grants.readable.push(alias.clone());
        let error = linux_words(&grants, &home).unwrap_err();
        assert!(
            matches!(error, Error::Refused { key: "grant-source-home-alias", fields }
            if fields.iter().any(|(key, value)| key == "path" && value == alias.to_str().unwrap()))
        );
        return;
    }
    let (_dir, root) = wrapper_root();
    let [home, disk, alias, lane] = ["home", "disk", "alias", "lane"].map(|name| root.join(name));
    for path in [&home, &disk, &alias, &lane] {
        std::fs::create_dir(path).unwrap();
    }
    std::fs::write(home.join("marker"), "planted home input").unwrap();
    let out = Command::new("bwrap")
        .args([
            "--unshare-user",
            "--die-with-parent",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--bind",
        ])
        .args([&root, &root])
        .arg("--tmpfs")
        .arg(&disk)
        .arg("--bind")
        .args([&home, &alias])
        .arg("--")
        .arg(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "another_mount_only_exposes_the_named_disk_path_and_refuses_a_home_alias",
        ])
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .env(CHILD, &root)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The kernel holds what the grants say, for the program and its child:
/// the home refuses a write, the worktree and the seat's session folder
/// take one, the seat itself and its settings refuse a write and a
/// replacement, a socket in the runtime folder is hidden and the one bound
/// back stands. The words alone are run, as the pane would run them, with
/// no launch around them.
#[test]
#[cfg(target_os = "linux")]
fn a_program_under_the_words_writes_its_worktree_and_is_refused_its_home_and_the_runtime_sockets() {
    use agent_runtime::confine::Grants;
    use std::os::unix::net::UnixListener;
    let Some(root) = wrapper_fixture(
        "a_program_under_the_words_writes_its_worktree_and_is_refused_its_home_and_the_runtime_sockets",
    ) else {
        return;
    };
    let [home, wt, seat, rt] = ["home", "wt", "seat", "rt"].map(|n| root.join(n));
    for dir in [&home, &wt, &seat.join("projects"), &rt] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(seat.join("settings.json"), "{}").unwrap();
    let _bus = UnixListener::bind(rt.join("bus")).unwrap();
    let _agent = UnixListener::bind(rt.join("agent.sock")).unwrap();
    let grants = Grants {
        readable: Vec::new(),
        writable: vec![wt.clone(), seat.join("projects")],
        seats: vec![seat.clone()],
        seat_mounts: Vec::new(),
        shared_sqlite: None,
        network: None,
        read_only: vec![seat.join("settings.json")],
        runtime_dir: Some(rt.clone()),
        sockets: vec![rt.join("agent.sock")],
        desktop: false,
        kvm: false,
        gh_token: None,
        copilot_token: None,
        unconfined: None,
        launcher: None,
        file: root.join("grants.json"),
    };
    let (env, words) = plain_wrapper(&grants, &home);
    let script = r#"touch "$HOME/x" 2>/dev/null && echo home=written || echo home=refused
sh -c 'touch "$HOME/child"' 2>/dev/null && echo child=written || echo child=refused
touch "$1/y" && echo worktree=written || echo worktree=refused
touch "$2/credentials" 2>/dev/null && echo seat=written || echo seat=refused
touch "$2/projects/session.jsonl" && echo session=written || echo session=refused
{ echo '{"hooks":1}' > "$2/settings.json"; } 2>/dev/null && echo settings=written || echo settings=refused
mv "$2/settings.json" "$2/old.json" 2>/dev/null && echo replace=written || echo replace=refused
[ -S "$3/bus" ] && echo bus=visible || echo bus=hidden
[ -S "$3/agent.sock" ] && echo agent=bound || echo agent=hidden
echo "confined=${AGENT_RUNTIME_CONFINED:-none}"
"#;
    let out = Command::new("bwrap")
        .args(&words)
        .args(["/bin/sh", "-c", script, "_"])
        .args([&wt, &seat, &rt])
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .envs(env)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        [
            "home=refused",
            "child=refused",
            "worktree=written",
            "seat=refused",
            "session=written",
            "settings=refused",
            "replace=refused",
            "bus=hidden",
            "agent=bound",
            "confined=1",
        ]
    );
    assert!(!home.join("x").exists() && !home.join("child").exists());
    assert!(wt.join("y").exists() && seat.join("projects/session.jsonl").exists());
    assert!(!seat.join("credentials").exists());
    assert_eq!(
        std::fs::read_to_string(seat.join("settings.json")).unwrap(),
        "{}"
    );
}

/// A pane whose environment names a temporary folder outside the grants
/// (the tmux server's, as a user service manager publishes it) still hands
/// its program a scratch: the words point `TMPDIR` and each harness's own
/// temporary-folder variable at the private `/tmp`, and the outside folder
/// takes nothing.
#[test]
#[cfg(target_os = "linux")]
fn a_program_under_the_words_whose_tmpdir_is_outside_the_grants_writes_its_scratch() {
    use agent_runtime::confine::Grants;
    let Some(root) = wrapper_fixture(
        "a_program_under_the_words_whose_tmpdir_is_outside_the_grants_writes_its_scratch",
    ) else {
        return;
    };
    let [home, wt, outside] = ["home", "wt", "outside"].map(|n| root.join(n));
    for dir in [&home, &wt, &outside] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let grants = Grants {
        readable: Vec::new(),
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
    let (env, words) = plain_wrapper(&grants, &home);
    let names = [
        "TMPDIR",
        "CLAUDE_CODE_TMPDIR",
        "CLAUDE_TMPDIR",
        "BUN_TMPDIR",
        "SQLITE_TMPDIR",
    ];
    let script = r#"scratch=$(mktemp 2>/dev/null) && echo scratch=written || echo scratch=refused
mkdir -p "$CLAUDE_CODE_TMPDIR/claude" 2>/dev/null && echo claude=written || echo claude=refused
for name in "$@"; do eval "echo $name=\$$name"; done"#;
    let out = Command::new("bwrap")
        .args(&words)
        .args(["/bin/sh", "-c", script, "_"])
        .args(names)
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .envs(names.map(|name| (name, &outside)))
        .envs(env)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut expected = vec!["scratch=written".to_owned(), "claude=written".to_owned()];
    expected.extend(names.map(|name| format!("{name}=/tmp")));
    assert_eq!(
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}

/// A confined setup whose required mount source is missing names the
/// wrapper's refusal. A setup that fails under words that stand
/// keeps its own `runtime-unbuilt`.
#[test]
#[cfg(target_os = "linux")]
fn a_confined_setup_whose_words_fail_names_the_wrapper_and_one_that_fails_itself_is_unbuilt() {
    use agent_runtime::Error;
    use agent_runtime::confine::{Grants, Host, confinement};
    use agent_runtime::effects::prepare::build_runtimes;
    use agent_runtime::harness::Harness;
    use agent_runtime::launch::LaunchCommand;
    let (_dir, root) = wrapper_root();
    let wt = root.join("wt");
    let setup = ".agents/skills/orch/scripts/setup";
    std::fs::create_dir_all(wt.join(setup).parent().unwrap()).unwrap();
    write_executable(
        &wt.join(setup),
        "#!/bin/sh\necho 'setup: failed' >&2\nexit 3\n",
    );
    let absent = root.join("required-settings.json");
    let refusal = |read_only: Vec<PathBuf>| {
        let grants = Grants {
            readable: Vec::new(),
            writable: vec![wt.clone()],
            seats: Vec::new(),
            seat_mounts: Vec::new(),
            shared_sqlite: None,
            network: None,
            read_only,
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
        let command = LaunchCommand {
            program: "claude".to_owned(),
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
            env_remove: Vec::new(),
            env_files: Default::default(),
            cwd: wt.clone(),
            brief_arg: None,
            brief_path: None,
            confinement: Some(confinement(Host::Linux, Harness::Claude, &grants).unwrap()),
            copilot_model_list_unavailable: None,
        };
        match build_runtimes(&[setup], &command) {
            Err(Error::Refused { key, fields }) => (key, fields),
            other => panic!("{other:?}"),
        }
    };
    let (key, fields) = refusal(vec![absent.clone()]);
    assert_eq!(key, "confinement-failed", "{fields:?}");
    let field = |fields: &[(String, String)], name: &str| {
        fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    assert_eq!(
        field(&fields, "setup"),
        wt.join(setup).display().to_string()
    );
    assert!(
        field(&fields, "detail").starts_with("bwrap: "),
        "bwrap's own line: {fields:?}"
    );
    assert!(field(&fields, "detail").contains(absent.to_str().unwrap()));
    let (key, fields) = refusal(Vec::new());
    assert_eq!(key, "runtime-unbuilt", "{fields:?}");
    assert_eq!(field(&fields, "detail"), "setup: failed");
}

#[test]
#[cfg(unix)]
fn only_the_final_copilot_command_reads_and_receives_the_seat_token() {
    use agent_runtime::confine::{Confinement, CopilotToken, Word, Wrapper};
    use agent_runtime::effects::prepare::build_runtimes;
    use agent_runtime::launch::LaunchCommand;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let reader = root.join("reader");
    let wrapper = root.join("wrapper");
    let harness = root.join("copilot");
    let brief = root.join("brief");
    std::fs::write(&brief, "fixture prompt\n").unwrap();
    write_executable(
        &reader,
        "#!/bin/sh\n: > read-token\nprintf '%s' fixture-seat-login\n",
    );
    write_executable(
        &wrapper,
        r#"#!/bin/sh
case "$1" in
*/setup|/bin/sh) [ -z "${COPILOT_GITHUB_TOKEN:-}" ] || exit 10;;
esac
[ "$1" != /bin/sh ] || : > wrapper-tried
exec "$@"
"#,
    );
    write_executable(&root.join("setup"), "#!/bin/sh\n: > setup-ran\nexit 3\n");
    write_executable(
        &harness,
        "#!/bin/sh\n[ \"${COPILOT_GITHUB_TOKEN:-}\" = fixture-seat-login ] && [ \"$1\" = 'fixture prompt' ]\n",
    );
    let command = LaunchCommand {
        program: harness.display().to_string(),
        args: vec!["{brief}".into()],
        env: Default::default(),
        env_remove: vec!["COPILOT_GITHUB_TOKEN".into()],
        env_files: Default::default(),
        cwd: root.clone(),
        brief_arg: Some(0),
        brief_path: Some(brief),
        confinement: Some(Confinement::Confined {
            wrapper: Wrapper {
                program: wrapper.display().to_string(),
                env: vec![(
                    "COPILOT_GITHUB_TOKEN".into(),
                    Word::CopilotToken(CopilotToken {
                        program: reader,
                        home: root.clone(),
                    }),
                )],
                words: vec![],
                file: root.join("grants.json"),
                text: "{}".into(),
            },
        }),
        copilot_model_list_unavailable: None,
    };
    assert_eq!(
        build_runtimes(&["setup"], &command).unwrap_err().key(),
        "runtime-unbuilt"
    );
    assert!(root.join("setup-ran").is_file());
    assert!(root.join("wrapper-tried").is_file());
    assert!(!root.join("read-token").exists());

    let line = command.shell_line();
    let out = Command::new("/bin/sh")
        .args(["-c", &line])
        .env("COPILOT_GITHUB_TOKEN", "fixture-inherited-login")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(root.join("read-token").is_file());
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
}

/// The probe judges the `PATH` the launch's shell searches: no `bwrap`
/// there, a `bwrap` whose trial run is refused (its own line carried), and
/// the host's working one.
#[test]
#[cfg(target_os = "linux")]
fn the_probe_names_a_missing_bwrap_and_a_refused_trial_and_answers_a_working_one() {
    use agent_runtime::Error;
    use agent_runtime::confine::{Answer, Host};
    let probe =
        |path: Option<&std::ffi::OsStr>| agent_runtime::confine::probe(Host::Linux, path, None);
    let (_dir, root) = wrapper_root();
    let empty = root.join("empty");
    let planted = root.join("planted");
    std::fs::create_dir_all(&empty).unwrap();
    std::fs::create_dir_all(&planted).unwrap();
    write_executable(
        &planted.join("bwrap"),
        "#!/bin/sh\necho 'bwrap: planted refusal' >&2\nexit 1\n",
    );
    let refusal = |dir: &std::path::Path| match probe(Some(dir.as_os_str())) {
        Err(Error::Refused {
            key: "confinement-unavailable",
            fields,
        }) => fields,
        other => panic!("{}: {other:?}", dir.display()),
    };
    assert_eq!(
        refusal(&empty),
        [("cause".to_owned(), "bwrap-missing".to_owned())]
    );
    assert_eq!(
        refusal(&planted),
        [
            ("cause".to_owned(), "userns-off".to_owned()),
            ("detail".to_owned(), "bwrap: planted refusal".to_owned()),
        ]
    );
    let host = std::env::var_os("PATH").expect("PATH");
    assert_eq!(probe(Some(&host)).unwrap(), Answer::Confined);
}

/// A launch row's world: a root outside `/tmp`, a lanes' tmux server
/// whose socket stands in the runtime folder the grants hide, a second
/// server at that folder's `wayland-1` standing for the display (a tmux
/// client's answer is the proof a socket was reached), the display's name
/// in the lanes server's environment, and the seat and worktree a launch
/// is granted. Both servers end with the world.
struct ConfinedWorld {
    _dir: tempfile::TempDir,
    root: PathBuf,
    rt: PathBuf,
    wt: PathBuf,
    seat: PathBuf,
    lanes: PathBuf,
    display: PathBuf,
}

impl ConfinedWorld {
    fn new() -> ConfinedWorld {
        let (dir, root) = wrapper_root();
        let [rt, wt, seat] = ["rt", "wt", "seat"].map(|n| root.join(n));
        for dir in [&rt, &wt, &seat] {
            std::fs::create_dir_all(dir).unwrap();
        }
        plant_login(&seat);
        let lanes = rt.join("tmux");
        let display = rt.join("wayland-1");
        agent_runtime::host::start_private_server(&lanes, "lanes", &root)
            .expect("the lanes' server");
        agent_runtime::host::start_private_server(&display, "display", &root)
            .expect("the display's server");
        // The session's own: tmux records a display name its creating
        // client lacked as removed in the session, over the global one.
        tmux_at(
            &lanes,
            &[
                "set-environment",
                "-t",
                "lanes",
                "WAYLAND_DISPLAY",
                "wayland-1",
            ],
        );
        ConfinedWorld {
            _dir: dir,
            root,
            rt,
            wt,
            seat,
            lanes,
            display,
        }
    }

    /// Launch `harness` through the real `agent-runtime launch` in a window
    /// named `window`, its program a planted script that reports what it
    /// and its child reach into the worktree, under grants of the worktree
    /// and the seat with the runtime folder hidden, `desktop` as given.
    /// The reply, the grants as the intent named them, and the report.
    fn launch(
        &self,
        harness: &str,
        window: &str,
        desktop: bool,
    ) -> (
        serde_json::Value,
        serde_json::Value,
        std::collections::BTreeMap<String, String>,
    ) {
        self.launch_with(harness, window, desktop, None, &[])
    }

    fn launch_command(&self, intent: &Path, record: &Path, window: &str) -> Command {
        let mut command = Command::new(binary());
        command
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .args(["launch", "--intent"])
            .arg(intent)
            .arg("--record")
            .arg(record)
            .arg("--socket")
            .arg(&self.lanes)
            .args(["--session", "lanes", "--window-name", window]);
        command
    }

    /// [`ConfinedWorld::launch`] with the grants naming `copilot_token`
    /// where given; the report then names the token variable's length,
    /// never its value.
    fn launch_with(
        &self,
        harness: &str,
        window: &str,
        desktop: bool,
        copilot_token: Option<serde_json::Value>,
        readable: &[PathBuf],
    ) -> (
        serde_json::Value,
        serde_json::Value,
        std::collections::BTreeMap<String, String>,
    ) {
        let bin = self.root.join("bin").join(window);
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join(harness);
        let report = self.wt.join(window);
        write_executable(
            &program,
            format!(
                r#"#!/bin/sh
{{
touch "$HOME/x-{window}" 2>/dev/null && echo home=written || echo home=refused
sh -c 'touch "$HOME/child-{window}"' 2>/dev/null && echo child=written || echo child=refused
touch '{wt}/y-{window}' && echo worktree=written || echo worktree=refused
tmux -S '{lanes}' display-message -p ok >/dev/null 2>&1 && echo tmux=reached || echo tmux=refused
tmux -S '{display}' display-message -p ok >/dev/null 2>&1 && echo display=reached || echo display=refused
[ -n "${{TMUX:-}}" ] && echo tmux_var=set || echo tmux_var=none
echo "wayland_var=${{WAYLAND_DISPLAY:-none}}"
echo "confined=${{AGENT_RUNTIME_CONFINED:-none}}"
[ -z "${{COPILOT_GITHUB_TOKEN:-}}" ] || echo "token_length=${{#COPILOT_GITHUB_TOKEN}}"
test ! -e /proc/self/fd/3 || exit 1
}} > '{report}.tmp'
mv '{report}.tmp' '{report}'
"#,
                wt = self.wt.display(),
                lanes = self.lanes.display(),
                display = self.display.display(),
                report = report.display(),
            ),
        );
        let mut grants = serde_json::json!({
            "writable": [self.wt],
            "seats": [self.seat],
            "runtime_dir": self.rt,
            "desktop": desktop,
            "file": self.root.join(format!("grants-{window}.json")),
        });
        if let Some(token) = copilot_token {
            grants["copilot_token"] = token;
        }
        if !readable.is_empty() {
            grants["readable"] = serde_json::json!(readable);
        }
        let intent = self.root.join(format!("intent-{window}.json"));
        std::fs::write(
            &intent,
            serde_json::json!({
                "harness": harness,
                "home": self.seat,
                "cwd": self.wt,
                "program": program,
                "grants": grants,
            })
            .to_string(),
        )
        .unwrap();
        let out = self
            .launch_command(
                &intent,
                &self.root.join(format!("record-{window}.json")),
                window,
            )
            .output()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!(
                "{window}: no reply: {e}\n{}",
                String::from_utf8_lossy(&out.stderr)
            )
        });
        assert_eq!(reply["ok"], true, "{window}: {reply}");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !report.exists() {
            if std::time::Instant::now() >= deadline {
                let pane = Command::new("tmux")
                    .arg("-S")
                    .arg(&self.lanes)
                    .args(["capture-pane", "-p", "-t", &format!("lanes:{window}")])
                    .output()
                    .unwrap();
                panic!(
                    "{window}: no report; pane: {}{}; the line: {}",
                    String::from_utf8_lossy(&pane.stdout),
                    String::from_utf8_lossy(&pane.stderr),
                    reply["result"]["command_line"]
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let text = std::fs::read_to_string(&report).unwrap();
        let rows = text
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        (reply["result"].clone(), grants, rows)
    }
}

impl Drop for ConfinedWorld {
    fn drop(&mut self) {
        for socket in [&self.lanes, &self.display] {
            let _ = Command::new("tmux")
                .arg("-S")
                .arg(socket)
                .arg("kill-server")
                .output();
        }
    }
}

#[test]
#[cfg(target_os = "linux")]
fn tmux_launches_use_a_private_script_outside_posix_shells() {
    let world = ConfinedWorld::new();
    let shell = world.root.join("restricted-shell");
    write_executable(
        &shell,
        r#"#!/usr/bin/env python3
import os, shlex, stat
words = shlex.split(input())
if len(words) != 3 or words[:2] != ["exec", "/bin/sh"]:
    raise SystemExit("only exec /bin/sh FILE is supported")
if stat.S_IMODE(os.stat(words[2]).st_mode) != 0o600:
    raise SystemExit("launch file is not private")
os.execv(words[1], words[1:])
"#,
    );
    tmux_at(
        &world.lanes,
        &["set-option", "-g", "default-shell", shell.to_str().unwrap()],
    );
    let mut failed = Vec::new();
    let payload = "after-unlink".repeat(1024);
    for (window, protected) in [("protected", true), ("plain", false)] {
        let program = world.root.join("claude");
        let report = world.wt.join(window);
        write_executable(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s:%s' \"${{AGENT_RUNTIME_CONFINED:-plain}}\" \"$LAUNCH_PAYLOAD\" > {}\n",
                agent_runtime::launch::shell_quote(report.to_str().unwrap())
            ),
        );
        let intent = world.root.join("intent.json");
        let record = world.root.join(format!("record {window}.json"));
        let mut body = serde_json::json!({
            "harness": "claude", "home": world.seat, "cwd": world.wt, "program": program,
            "env": {"LAUNCH_PAYLOAD": payload},
        });
        if protected {
            body["grants"] = serde_json::json!({
                "writable": [world.wt], "seats": [world.seat], "runtime_dir": world.rt,
                "file": world.root.join("grants.json"),
            });
        }
        std::fs::write(&intent, body.to_string()).unwrap();
        let launched = world
            .launch_command(&intent, Path::new(record.file_name().unwrap()), window)
            .current_dir(&world.root)
            .output()
            .unwrap();
        assert!(launched.status.success(), "{window}: {:?}", launched);
        let launched: serde_json::Value = serde_json::from_slice(&launched.stdout).unwrap();
        assert!(launched["result"]["command_line"].as_str().unwrap().len() > 8192);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let confinement = if protected { "1" } else { "plain" };
        let expected = format!("{confinement}:{payload}");
        while std::fs::read_to_string(&report).as_deref().ok() != Some(expected.as_str()) {
            if std::time::Instant::now() >= deadline {
                failed.push(window);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(!record.with_added_extension("launch").exists(), "{window}");
    }
    assert!(failed.is_empty(), "harness did not start: {failed:?}");
}

fn reported(rows: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
    rows.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// A worker launched with grants runs its harness under the wrapper: the
/// home refuses its write and its child's, the worktree takes one, the
/// lanes' tmux server and the display are out of reach, `TMUX` is cleared
/// and the display's name with it, and the grants file it is pointed at
/// holds its grants. The same launch with `desktop` keeps the display's
/// name and reaches its socket, and still no tmux server.
#[test]
#[cfg(target_os = "linux")]
fn a_confined_launch_refuses_home_child_tmux_and_display_and_a_desktop_grant_reaches_the_display() {
    let world = ConfinedWorld::new();
    let (record, mut grants, report) = world.launch("claude", "lane", false);
    assert_eq!(
        report,
        reported(&[
            ("home", "refused"),
            ("child", "refused"),
            ("worktree", "written"),
            ("tmux", "refused"),
            ("display", "refused"),
            ("tmux_var", "none"),
            ("wayland_var", "none"),
            ("confined", "1"),
        ]),
        "{}",
        record["command_line"]
    );
    assert!(!world.root.join("x-lane").exists() && !world.root.join("child-lane").exists());
    assert_eq!(
        record["confinement"],
        serde_json::json!({"state": "confined"})
    );
    let mailbox = world.root.join("grants-lane.json");
    assert!(!mailbox.exists());
    let published = agent_runtime::confine::launch_grants_path(&mailbox).unwrap();
    let file = std::fs::read_to_string(published).unwrap();
    grants["readable"] = serde_json::json!([world.root.join("bin/lane/claude")]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&file).unwrap(),
        grants
    );
    tmux_at(&world.lanes, &["set-option", "-gw", "remain-on-exit", "on"]);
    let (record, _, report) = world.launch("claude", "desk", true);
    assert_eq!(
        report,
        reported(&[
            ("home", "refused"),
            ("child", "refused"),
            ("worktree", "written"),
            ("tmux", "refused"),
            ("display", "reached"),
            ("tmux_var", "none"),
            ("wayland_var", "wayland-1"),
            ("confined", "1"),
        ]),
        "{}",
        record["command_line"]
    );
}

#[test]
#[cfg(target_os = "linux")]
fn a_long_confined_tmux_start_refuses_missing_mount_words() {
    use agent_runtime::confine::{Word, linux_words};
    use std::os::unix::fs::MetadataExt;

    let world = ConfinedWorld::new();
    let reads = (0..5)
        .map(|index| {
            let dir = world
                .root
                .join(format!("input-{index}-{}", "x".repeat(140)));
            std::fs::create_dir(&dir).unwrap();
            dir
        })
        .collect::<Vec<_>>();
    tmux_at(&world.lanes, &["set-option", "-gw", "remain-on-exit", "on"]);
    let (record, _, report) = world.launch_with("claude", "long", true, None, &reads);
    assert_eq!(report["confined"], "1");
    assert_eq!(report["display"], "reached");
    assert_eq!(report["home"], "refused");
    assert_eq!(report["tmux"], "refused");

    let line = record["command_line"].as_str().unwrap();
    assert!(line.len() <= 4095, "{} bytes", line.len());
    let mailbox = world.root.join("grants-long.json");
    let grants_file = agent_runtime::confine::launch_grants_path(&mailbox).unwrap();
    let options_file = grants_file.with_added_extension("bwrap-args");
    assert!(!mailbox.exists());
    assert!(!mailbox.with_added_extension("bwrap-args").exists());
    let grants = serde_json::from_slice(&std::fs::read(&grants_file).unwrap()).unwrap();
    let words = linux_words(&grants, &std::env::home_dir().unwrap()).unwrap();
    let display = words
        .iter()
        .position(|word| matches!(word, Word::Display(_)))
        .unwrap();
    let mut expected = Vec::new();
    for word in &words[..display - 1] {
        let Word::Plain(word) = word else {
            panic!("dynamic word in the mount prefix")
        };
        expected.extend_from_slice(word.as_bytes());
        expected.push(0);
    }
    assert_eq!(std::fs::read(&options_file).unwrap(), expected);
    let options = std::fs::metadata(&options_file).unwrap();
    let grants = std::fs::metadata(&grants_file).unwrap();
    assert_eq!(
        (options.uid(), options.gid(), options.mode()),
        (grants.uid(), grants.gid(), grants.mode())
    );

    let record_path = world.root.join("record-long.json");
    let standing_record = std::fs::read(&record_path).unwrap();
    let standing_grants = std::fs::read(&grants_file).unwrap();
    let retry_path = world.root.join("intent-retry.json");
    let mut retry: serde_json::Value =
        serde_json::from_slice(&std::fs::read(world.root.join("intent-long.json")).unwrap())
            .unwrap();
    retry["grants"]["readable"] = serde_json::json!([]);
    std::fs::write(&retry_path, retry.to_string()).unwrap();
    let retry = world
        .launch_command(&retry_path, &record_path, "retry")
        .output()
        .unwrap();
    assert!(!retry.status.success(), "{retry:?}");
    let reply: serde_json::Value = serde_json::from_slice(&retry.stdout).unwrap();
    assert_eq!(reply["refusal"]["key"], "revision-mismatch", "{retry:?}");
    assert_eq!(std::fs::read(&record_path).unwrap(), standing_record);
    assert_eq!(std::fs::read(&grants_file).unwrap(), standing_grants);
    assert_eq!(std::fs::read(&options_file).unwrap(), expected);

    let report = world.wt.join("long");
    std::fs::remove_file(&report).unwrap();
    let replay = || {
        Command::new("/bin/sh")
            .args(["-c", line])
            .env("WAYLAND_DISPLAY", "wayland-1")
            .output()
            .unwrap()
    };
    let accepted = replay();
    assert!(accepted.status.success() && report.exists(), "{accepted:?}");
    std::fs::remove_file(&report).unwrap();
    let refused = || {
        let output = replay();
        assert!(!output.status.success(), "{output:?}");
        assert!(!report.exists(), "{output:?}");
    };
    std::fs::remove_file(&options_file).unwrap();
    refused();
    std::fs::create_dir(&options_file).unwrap();
    refused();
}

#[test]
#[cfg(target_os = "linux")]
fn a_confined_tmux_start_needs_no_checksum_program() {
    let world = ConfinedWorld::new();
    let (_, _, report) = world.launch("claude", "checksum", false);
    assert_eq!(report["confined"], "1");
    let output = world.wt.join("checksum");
    std::fs::remove_file(&output).unwrap();

    let mut intent: serde_json::Value =
        serde_json::from_slice(&std::fs::read(world.root.join("intent-checksum.json")).unwrap())
            .unwrap();
    intent["env"] = serde_json::json!({"PATH": std::env::var("PATH").unwrap()});
    intent["grants"]["file"] = serde_json::json!(world.root.join("grants-again.json"));
    let intent_path = world.root.join("intent-again.json");
    std::fs::write(&intent_path, intent.to_string()).unwrap();
    tmux_at(&world.lanes, &["set-option", "-gw", "remain-on-exit", "on"]);
    let bin = world.root.join("without-checksums");
    let path = isolation::path_without(&bin, &["sha256sum", "shasum"]);
    let run = world
        .launch_command(&intent_path, &world.root.join("record-again.json"), "again")
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    standalone_wait("start without a checksum program", || {
        if !output.is_file()
            && tmux_at(
                &world.lanes,
                &["display-message", "-p", "-t", "lanes:again", "#{pane_dead}"],
            )
            .trim()
                == "1"
            // The worker can write its file and end after the first read.
            && !output.is_file()
        {
            panic!(
                "worker exited: {}",
                tmux_at(&world.lanes, &["capture-pane", "-p", "-t", "lanes:again"])
            );
        }
        output.is_file().then_some(())
    });
}

/// A start outside the wrapper goes on unless this computer's user settings
/// say `refuse`, and is refused before a window opens where they do, where
/// they hold another word and where they cannot be read. The refusal names
/// the harness, the cause, the setting and the repair, in that order. No
/// repository, variable or name in the intent decides, and a protected start
/// never asks.
#[test]
#[cfg(target_os = "linux")]
fn an_unconfined_start_is_refused_only_where_the_user_s_own_settings_say_so() {
    const KEY: &str = "AGENT_RUNTIME_UNCONFINED_START";
    let world = ConfinedWorld::new();
    let refuse = format!("[env]\n{KEY} = \"refuse\"\n");
    let settings = world.root.join("config/kendex/user-settings/env.toml");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(world.wt.join("kendex.settings.toml"), &refuse).unwrap();
    // The windows stay to be counted, each start's harness ended or not.
    tmux_at(&world.lanes, &["set-option", "-gw", "remain-on-exit", "on"]);
    let windows = || {
        tmux_at(
            &world.lanes,
            &["list-windows", "-t", "lanes", "-F", "#{window_name}"],
        )
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    };
    let program = world.root.join("bin/harness");
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    write_executable(&program, "#!/bin/sh\nexit 0\n");
    let start = |window: &str, harness: &str, grants: Option<serde_json::Value>| {
        let mut intent = serde_json::json!({
            "harness": harness, "home": world.seat, "cwd": world.wt, "program": program,
            "agent": "controller",
        });
        if let Some(mut grants) = grants {
            grants["writable"] = serde_json::json!([world.wt]);
            grants["file"] = serde_json::json!(world.root.join(format!("grants-{window}.json")));
            intent["grants"] = grants;
        }
        let path = world.root.join(format!("intent-{window}.json"));
        std::fs::write(&path, intent.to_string()).unwrap();
        let record = world.root.join(format!("record-{window}.json"));
        let out = world
            .launch_command(&path, &record, window)
            .env(KEY, "refuse")
            .output()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(record.exists(), reply["ok"] == true, "{window}: {reply}");
        assert_eq!(
            windows().iter().any(|name| name == window),
            reply["ok"] == true,
            "{window}: {reply}"
        );
        reply
    };
    let causes = [
        (
            "codex",
            None,
            "grants-missing",
            "name-the-grants-of-the-start",
        ),
        (
            "copilot",
            Some(serde_json::json!({})),
            "token-on-session-bus",
            "update-copilot-cli",
        ),
        (
            "codex",
            Some(serde_json::json!({"unconfined": "linked-seat"})),
            "linked-seat",
            "move-the-linked-files-into-the-codex-home",
        ),
    ];
    let shown = settings.display().to_string();
    // What the settings hold: `None` no file, `Some(None)` a folder in its
    // place; the repair where it is not the cause's own, and what follows it.
    let empty = format!("[env]\n{KEY} = \"\"\n");
    let word = format!("[env]\n{KEY} = \"on\"\n");
    let unread = [
        ("path", shown.as_str()),
        ("key", ""),
        ("reason", "not-file"),
    ];
    for (state, text, refused) in [
        ("absent", None, None),
        ("empty", Some(Some(&empty)), None),
        ("refuse", Some(Some(&refuse)), Some((None, &[][..]))),
        (
            "word",
            Some(Some(&word)),
            Some((Some("set-refuse-or-unset-it"), &[("value", "on")][..])),
        ),
        (
            "unread",
            Some(None),
            Some((Some("repair-the-settings-file"), &unread[..])),
        ),
    ] {
        let _ = std::fs::remove_file(&settings);
        match text {
            None => {}
            Some(Some(text)) => std::fs::write(&settings, text).unwrap(),
            Some(None) => std::fs::create_dir(&settings).unwrap(),
        }
        for (harness, grants, cause, repair) in &causes {
            let window = format!("{state}-{cause}");
            let reply = start(&window, harness, grants.clone());
            let Some((fix, more)) = refused else {
                assert_eq!(reply["ok"], true, "{window}: {reply}");
                continue;
            };
            let mut fields = vec![
                ("harness", *harness),
                ("cause", *cause),
                ("setting", KEY),
                ("fix", fix.unwrap_or(*repair)),
            ];
            fields.extend(more);
            assert_eq!(
                reply["refusal"]["key"], "launch-unconfined",
                "{window}: {reply}"
            );
            assert_eq!(
                reply["refusal"]["fields"],
                serde_json::json!(fields),
                "{window}: {reply}"
            );
        }
        let window = format!("{state}-protected");
        let reply = start(
            &window,
            "codex",
            Some(serde_json::json!({"seats": [world.seat]})),
        );
        assert_eq!(
            reply["result"]["confinement"]["state"], "confined",
            "{window}: {reply}"
        );
    }
}

/// A Copilot launch whose grants name no route for its token is
/// unconfined: under the same grants as a confined one it runs the harness
/// bare, which reaches what the operator reaches, and the record names the
/// cause. Its grants naming the route, the same launch runs confined, the
/// seat's token read by this runtime's `copilot-token` as the line runs.
#[test]
#[cfg(target_os = "linux")]
fn an_unconfined_harness_launches_bare_and_its_record_names_the_cause() {
    const TOKEN: &str = "fixture-copilot-token";
    let world = ConfinedWorld::new();
    std::fs::write(
        world.seat.join("config.json"),
        format!("{{\"copilotTokens\": \"{TOKEN}\"}}"),
    )
    .unwrap();
    let (record, _, report) = world.launch_with(
        "copilot",
        "routed",
        false,
        Some(serde_json::json!({"program": binary(), "home": world.seat})),
        &[],
    );
    assert_eq!(
        record["confinement"]["state"], "confined",
        "{}",
        record["command_line"]
    );
    assert_eq!(
        (
            report.get("home").map(String::as_str),
            report.get("confined").map(String::as_str),
            report.get("token_length").cloned(),
        ),
        (Some("refused"), Some("1"), Some(TOKEN.len().to_string())),
        "{}",
        record["command_line"]
    );
    assert!(
        !record.to_string().contains(TOKEN),
        "no record holds the token"
    );
    let (record, _, report) = world.launch("copilot", "copilot", false);
    assert_eq!(
        record["confinement"],
        serde_json::json!({"state": "unconfined", "cause": "token-on-session-bus"})
    );
    assert_eq!(
        report,
        reported(&[
            ("home", "written"),
            ("child", "written"),
            ("worktree", "written"),
            ("tmux", "reached"),
            ("display", "reached"),
            ("tmux_var", "set"),
            ("wayland_var", "none"),
            ("confined", "none"),
        ]),
        "{}",
        record["command_line"]
    );
}
