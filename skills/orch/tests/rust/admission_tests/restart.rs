use std::fs;

use serde_json::{Value, json};

use crate::support::*;

#[test]
fn a_confined_claude_restart_admits_the_first_review_before_any_hook() {
    const ITEM: &str = "KEN-6790";
    let (_dir, root) = outside_tmp();
    let server = Server::start(&root, "fleet");
    let mut runner = Runner::new(&server, "stub-resume");
    runner.init_fleet();
    plant_fixture_origin(runner.state_dir());
    let checkout = root.join("lane");
    fs::create_dir(&checkout).unwrap();
    git(&checkout, &["init", "-q", "-b", "main"]);
    link_private_file(runner.state_dir(), &checkout);
    let copied = program("cp")
        .arg(binary())
        .arg(checkout.join("orch-runtime"))
        .output()
        .unwrap();
    assert!(copied.status.success(), "{}", stderr(&copied));
    runner.stub = checkout.join("claude");
    write_executable(
        &runner.stub,
        r#"#!/bin/bash
set -eu
if [ "${1:-}" = --version ]; then echo '2.1.234 (Claude Code)'; exit 0; fi
if [ "${1:-}" = --help ]; then printf '%s\n' '  --resume <id>' '  --session-id <id>'; exit 0; fi
id= resume= previous=
for arg; do
    case $previous in
        --session-id) id=$arg ;;
        --resume) id=$arg; resume=1 ;;
    esac
    previous=$arg
done
test -n "$id"
test "$AGENT_RUNTIME_CONFINED" = 1
test -z "${TMUX+x}${TMUX_PANE+x}"
test ! -e "$ORCH_STATE_DIR/workflow-state-oversee.json"
export CLAUDE_CODE_SESSION_ID="$id" DISABLE_AUTO_COMPACT=1
slug="${CLAUDE_CODE_PROJECT_DIR_NAME:-${PWD//[\/.]/-}}"
rows="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/projects/$slug/$id.jsonl"
if [ -z "$resume" ]; then
    mkdir -p "${rows%/*}"
    printf '{"type":"assistant","sessionId":"%s","cwd":"%s","message":{"model":"claude-haiku-5-5","usage":{"input_tokens":993,"output_tokens":7}}}\n' "$id" "$PWD" > "$rows"
else
    test -f "$rows"
fi
printf '\xe2\x9d\xaf\xc2\xa0\n  ? for shortcuts\n'
admit() { ./orch-runtime --no-private-env admission --item "$AGENT_RUNTIME_LAUNCH_AGENT" --attached-launch; }
hook() {
    printf '{"session_id":"%s","transcript_path":"%s","cwd":"%s","source":"compact","tool_name":"Bash","tool_input":{"command":"true"}}\n' "$id" "$rows" "$PWD" |
        ./orch-runtime --no-private-env turn-end --hook-dir "$PWD/.claude/hooks" "$1"
}
while IFS= read -r action; do
    result=0
    case $action in
        startup) hook halt > "$action.out" 2> "$action.err" || result=$? ;;
        compact) { hook start && hook stop; } > "$action.out" 2> "$action.err" || result=$? ;;
        legacy) (unset CLAUDE_CODE_SESSION_ID; admit) > "$action.out" 2> "$action.err" || result=$? ;;
        review-*) admit > "$action.out" 2> "$action.err" || result=$? ;;
        *) continue ;;
    esac
    printf '%s\n' "$result" > "$action.pending"
    mv "$action.pending" "$action.status"
done
"#,
    );
    let launch = launch_request(ITEM, &checkout);
    let set_state = tmux(
        &server.socket,
        &[
            "set-environment",
            "-g",
            "ORCH_STATE_DIR",
            runner.state_dir().to_str().unwrap(),
        ],
    );
    assert!(set_state.status.success(), "{}", stderr(&set_state));
    let start = || {
        let report = effect_report(&runner.op_fleet(&launch));
        assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
        assert_eq!(
            report["intent"]["observation"]["confinement"]["state"], "confined",
            "{report}"
        );
        report
    };
    let ask = |pane: &str, action: &str, expected: &str| {
        server.send_line(pane, action);
        let status = checkout.join(format!("{action}.status"));
        await_ready(&status);
        let actual = fs::read_to_string(status).unwrap();
        let err = fs::read_to_string(checkout.join(format!("{action}.err"))).unwrap();
        assert_eq!(actual.trim(), expected, "{action}: {err}");
        err
    };
    let check_room = |pane, action| {
        ask(pane, action, "0");
        let out: Value =
            serde_json::from_slice(&fs::read(checkout.join(format!("{action}.out"))).unwrap())
                .unwrap();
        assert_eq!(out["verdict"], "room", "{action}: {out}");
    };
    let fresh = start();
    assert_eq!(fresh["intent"]["observation"]["route"], "fresh");
    let pane = fresh["lane"]["launch"]["pane"].as_str().unwrap();
    ask(pane, "startup", "0");
    check_room(pane, "review-fresh");
    let closed = effect_report(&runner.op_fleet(&json!({
        "op": "close-owned-resources", "item": ITEM,
        "terminal": {"verdict": "completed", "source": "test"},
    })));
    assert_eq!(closed["intent"]["outcome"], "confirmed", "{closed}");

    let resumed = start();
    assert_eq!(resumed["intent"]["observation"]["route"], "resume");
    assert_eq!(resumed["lane"]["session_id"], fresh["lane"]["session_id"]);
    let pane = resumed["lane"]["launch"]["pane"].as_str().unwrap();
    check_room(pane, "review-resumed");

    let context = orch_runtime::marker::mailbox_path(&checkout, ITEM).join("context.json");
    let read_context =
        || -> Value { serde_json::from_slice(&fs::read(&context).unwrap()).unwrap() };
    let retained = read_context();
    assert!(retained["pane_key"].is_null(), "{retained}");
    ask(pane, "compact", "0");
    let reading = read_context();
    assert_eq!(reading["session_id"], resumed["lane"]["session_id"]);
    assert!(reading["pane_key"].is_null(), "{reading}");
    assert_eq!(reading["tokens"], 1_000, "{reading}");
    check_room(pane, "review-after-hook");
    check_room(pane, "legacy");
    let mut foreign = reading;
    foreign["session_id"] = json!("different-session");
    fs::write(context, foreign.to_string()).unwrap();
    let refusal = ask(pane, "review-foreign", "2");
    assert!(
        refusal.starts_with("lane-mail-check: session-unrecorded="),
        "{refusal}"
    );
}
