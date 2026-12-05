//! Process tests of a session's own event rows written at its turn end: a
//! session with no lane item. Every row runs the real `orch-runtime
//! turn-end` in a [`support::TurnWorld`].
#![allow(
    clippy::disallowed_methods,
    reason = "the rows plant records and read the answer of the binary they start"
)]

#[path = "support.rs"]
mod support;

use serde_json::{Value, json};
use support::*;

const PANE: &str = "%3";
const SESSION: &str = "native-1";
// Herdr can start a core at a missing socket, but this path cannot hold one.
const UNAVAILABLE_HERDR_SOCKET: &str = "/dev/null/herdr.sock";

fn unrelated_herdr(tmux: &Value) -> Value {
    let process = json!({
        "pid": tmux["harness_pid"].as_str().unwrap().parse::<u32>().unwrap(),
        "start": tmux["harness_start"],
    });
    json!({
        "runtime": "herdr",
        "generation": 1,
        "harness": "copilot",
        "home": tmux["home"],
        "cwd": tmux["cwd"],
        "session_id": "another-native-session",
        "herdr": {
            "terminal": {"core": {"id": "unavailable-core"}, "address": "t1"},
            "original": process,
            "foreground": process,
        },
    })
}

/// A session on the pane `TMUX_PANE` names, where the server `$TMUX` names
/// does not answer, has no key its row could carry: its row tells
/// `rows-unwritten` with the pane left unkeyed, ahead of the box check, and
/// its turn end and its tool call tell nothing. Outside tmux nothing is
/// told.
#[test]
fn a_session_whose_server_does_not_answer_tells_its_row_unwritten() {
    let world = TurnWorld::new();
    let account = world.root.join("accounts/claude-1");
    std::fs::create_dir_all(&account).unwrap();
    // A socket the stand-in serves no server on.
    let refused = world.root.join("no-server");
    let env = [
        ("TMUX".to_owned(), format!("{},1,0", refused.display())),
        ("TMUX_PANE".to_owned(), PANE.to_owned()),
        (
            "CLAUDE_CONFIG_DIR".to_owned(),
            account.display().to_string(),
        ),
    ];
    let payload = json!({ "session_id": SESSION }).to_string();
    let cause = format!("\npane=unkeyed tmux_pane={PANE}\n");
    for (name, args) in [("turn end", &[][..]), ("tool call", &["halt"][..])] {
        let out = world.turn(&world.checkout, "claude", args, &payload, &env);
        assert_eq!(out.code, 0, "{name}: {}", out.stderr);
        assert!(out.keyed().is_empty(), "{name}: {}", out.stderr);
    }
    let overseer = world.checkout.join("tmp/lane-mail/overseer");
    let boxed = overseer.exists();
    let out = world.turn(
        &world.checkout,
        "claude",
        &["row", "SessionStart"],
        &payload,
        &env,
    );
    let rows = format!("rows-unwritten={}", world.checkout.display());
    assert_eq!(out.code, 0, "row: {}", out.stderr);
    assert_eq!(out.keyed(), [rows.as_str()], "row: {}", out.stderr);
    assert!(out.stderr.contains(&cause), "row: {}", out.stderr);
    assert_eq!(overseer.exists(), boxed, "row: the box changed");
    let calls = world.tmux_calls();
    assert!(
        !calls.is_empty()
            && calls
                .iter()
                .all(|call| call == "display-message -p #{pid} #{start_time}"),
        "{calls:?}"
    );
    // Outside tmux a named pane keys nothing either, and nothing is told.
    let outside: Vec<_> = env
        .iter()
        .filter(|(name, _)| name != "TMUX")
        .cloned()
        .collect();
    let out = world.turn(
        &world.checkout,
        "claude",
        &["row", "SessionStart"],
        &payload,
        &outside,
    );
    assert_eq!(out.code, 0, "outside tmux: {}", out.stderr);
    assert!(out.keyed().is_empty(), "outside tmux: {}", out.stderr);

    let mut paneless: Vec<_> = env
        .into_iter()
        .filter(|(name, _)| name != "TMUX_PANE")
        .collect();
    paneless.push(("HC_SOCKET".to_owned(), UNAVAILABLE_HERDR_SOCKET.to_owned()));
    let launch = json!({ "session_id": SESSION, "tool_name": "Agent" }).to_string();
    let mut matching = world.controller(PANE, "claude", &account, SESSION);
    matching["server_socket"] = json!(refused);
    let mut unrelated = matching.clone();
    unrelated["session_id"] = json!("another-native-session");
    let herdr = unrelated_herdr(&matching);
    for (name, member, expected) in [
        ("unreadable fleet", None, 2),
        ("matching controller", Some(matching), 2),
        ("unrelated controller", Some(unrelated), 0),
        ("unrelated Herdr controller", Some(herdr), 0),
    ] {
        if let Some(member) = member {
            world.plant_fleet(member);
        } else {
            world.plant_fleet(Value::Null);
            std::fs::write(world.fleet_path(), "{").unwrap();
        }
        let out = world.turn(&world.checkout, "claude", &["halt"], &launch, &paneless);
        assert_eq!(out.code, expected, "{name}: {}", out.stderr);
        assert_eq!(
            out.keyed().contains(&"agent-input=controller-binding"),
            expected == 2,
            "{name}: {}",
            out.stderr
        );
        if name == "unreadable fleet" {
            assert!(
                out.stderr
                    .contains(&world.fleet_path().display().to_string())
            );
            let row = world.turn(
                &world.checkout,
                "claude",
                &["row", "SessionStart"],
                &payload,
                &paneless,
            );
            assert_eq!(row.code, 0, "paneless row: {}", row.stderr);
            assert_eq!(row.keyed(), [rows.as_str()], "paneless row: {}", row.stderr);
            assert!(
                row.stderr
                    .contains(&world.fleet_path().display().to_string())
            );
        }
    }
}

#[test]
fn an_attached_launch_on_a_named_tmux_pane_ignores_an_unreachable_herdr_controller() {
    let world = TurnWorld::new();
    let account = world.root.join("accounts/claude-1");
    std::fs::create_dir_all(&account).unwrap();
    let mut env = world.on_pane(PANE);
    env.push((
        "CLAUDE_CONFIG_DIR".to_owned(),
        account.display().to_string(),
    ));
    env.push(("HC_SOCKET".to_owned(), UNAVAILABLE_HERDR_SOCKET.to_owned()));
    world.plant_fleet(unrelated_herdr(
        &world.controller(PANE, "claude", &account, SESSION),
    ));

    let launch = json!({ "session_id": SESSION, "tool_name": "Agent" }).to_string();
    let out = world.turn(&world.checkout, "claude", &["halt"], &launch, &env);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.keyed().is_empty(), "{}", out.stderr);
}
