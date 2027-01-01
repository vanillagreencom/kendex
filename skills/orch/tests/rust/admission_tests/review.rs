use std::fs::{self, File};
use std::io::Write;
use std::process::{Output, Stdio};

use serde_json::{Value, json};

use crate::support::*;

#[test]
fn a_claude_review_with_fleet_visibility_requires_its_own_pane() {
    const ITEM: &str = "KEN-1";
    const SESSION: &str = "claude-session";
    let world = TurnWorld::new();
    let marker = orch_runtime::marker::marker_path(&world.checkout.join(".git"), ITEM);
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    std::fs::write(&marker, format!("{}\n", world.checkout.display())).unwrap();
    let mailbox = orch_runtime::marker::mailbox_path(&world.checkout, ITEM);
    std::fs::create_dir_all(&mailbox).unwrap();
    let context = mailbox.join("context.json");
    let transcript = world.root.join("claude.jsonl");
    let usage = json!({"type": "assistant", "message": {"model": "claude-haiku-5-5",
        "usage": {"input_tokens": 993, "output_tokens": 7}}});
    std::fs::write(&transcript, format!("{usage}\n")).unwrap();
    let server = world.server_pid();
    let own = format!("{server} %3");
    let foreign = format!("{server} %4");
    std::fs::write(
        &context,
        json!({
            "harness": "claude", "session_id": SESSION, "pane_key": own, "tokens": 1_000,
            "transcript": transcript, "at": "2026-12-11T00:42:14Z",
        })
        .to_string(),
    )
    .unwrap();
    let admission = || {
        let mut command = isolated();
        command
            .args(["admission", "--item", ITEM, "--attached-launch"])
            .current_dir(&world.checkout)
            .env("PWD", &world.checkout)
            .env("PATH", tool_path(&[&world.stand_ins()]))
            .env("DISABLE_AUTO_COMPACT", "1");
        command
    };
    let refused = |out: Output, caller: &str| {
        assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
        assert_eq!(
            stderr(&out).lines().next(),
            Some(format!("lane-mail-check: session-other-pane={own} caller={caller}").as_str()),
            "{}",
            stderr(&out)
        );
    };
    let from_pane = |pane| {
        admission()
            .envs(world.on_pane(pane))
            .env("CLAUDE_CODE_SESSION_ID", "unrelated-session")
            .output()
            .unwrap()
    };
    let other_pane = || from_pane("%4");
    refused(other_pane(), &foreign);
    let own_pane = from_pane("%3");
    assert!(own_pane.status.success(), "{}", stderr(&own_pane));

    let run_owned = |stale_start: Option<&str>| {
        let ready = mailbox.join("tool-ready");
        let stdout = mailbox.join("tool-stdout");
        let stderr = mailbox.join("tool-stderr");
        let mut child = hook_in_harness(&world.root, "claude", admission(), None, Some(&ready))
            .stdin(Stdio::piped())
            .stdout(File::create(&stdout).unwrap())
            .stderr(File::create(&stderr).unwrap())
            .spawn()
            .map(Owned)
            .unwrap();
        await_ready(&ready);
        std::fs::remove_file(&ready).unwrap();
        let start = stale_start
            .map(str::to_owned)
            .unwrap_or_else(|| child.start());
        std::fs::write(
            world.fleet_path(),
            json!({"lanes": [{
                "item": ITEM, "harness": "claude", "session_id": SESSION, "status": "running",
                "mail_root": world.checkout,
                "launch": {"server": server, "pane": "%3", "pid": child.pid(), "start": start},
            }]})
            .to_string(),
        )
        .unwrap();
        writeln!(child.0.stdin.take().unwrap(), "go").unwrap();
        Output {
            status: child.0.wait().unwrap(),
            stdout: fs::read(&stdout).unwrap(),
            stderr: fs::read(&stderr).unwrap(),
        }
    };
    for _ in 0..2 {
        let out = run_owned(None);
        assert!(out.status.success(), "{}", stderr(&out));
        let output: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(output["verdict"], "room", "{output}");
        refused(other_pane(), &foreign);
        refused(admission().output().unwrap(), "none");
    }
    refused(run_owned(Some("ticks:0")), "none");
}
