use super::Payload;
use serde_json::json;

#[test]
fn context_window_accepts_a_positive_whole_size_in_either_form() {
    for (window, expected) in [
        (json!(1_000_000), Ok(Some(1_000_000))),
        (
            json!({"context_window_size": 1_000_000, "used_percentage": 4.5}),
            Ok(Some(1_000_000)),
        ),
        (json!(1_000_000.0), Ok(Some(1_000_000))),
        (
            json!({"context_window_size": 1_000_000.0}),
            Ok(Some(1_000_000)),
        ),
        (json!("1000000"), Err(())),
        (json!({}), Err(())),
        (json!({"context_window_size": "1000000"}), Err(())),
        (json!({"context_window_size": 1.5}), Err(())),
        (json!({"context_window_size": 0}), Err(())),
        (json!({"context_window_size": -1}), Err(())),
        (json!(true), Err(())),
        (json!([1_000_000]), Err(())),
        (json!(null), Ok(None)),
    ] {
        let input = json!({"context_window": window}).to_string();
        match Payload::decode(input.as_bytes(), false) {
            Ok(payload) => {
                assert_eq!(Ok(payload.context_window), expected, "{input}");
            }
            Err(cause) => {
                assert_eq!(expected, Err(()), "refused {input}: {}", cause.0);
                assert!(cause.0.contains("context_window"), "{}", cause.0);
            }
        }
    }
}

/// A payload the run cannot read or decode holds a fresh turn end, so the
/// session reads the gap, and passes a tool call about to run, the lane
/// answer and the turn end the hold continued, each with the keyed line:
/// refusing the tool call would refuse the repair, and holding the
/// continued turn would hold every turn after it.
#[test]
fn an_unjudged_payload_holds_only_a_fresh_turn_end() {
    struct Unreadable;
    impl std::io::Read for Unreadable {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("planted read failure"))
        }
    }
    // harness, arm, payload (`None` for a stdin that fails to read), held
    let rows: &[(&str, &str, Option<&str>, bool)] = &[
        ("claude", "stop", Some(r#"{"session_id":5}"#), true),
        ("claude", "stop", Some("not json"), true),
        ("claude", "stop", None, true),
        (
            "claude",
            "stop",
            Some(r#"{"session_id":5,"stop_hook_active":true}"#),
            false,
        ),
        (
            "claude",
            "stop",
            Some(r#"{"context_window":"9","stop_hook_active":true}"#),
            false,
        ),
        ("claude", "halt", Some(r#"{"session_id":5}"#), false),
        ("claude", "halt", Some("not json"), false),
        ("claude", "halt", None, false),
        ("claude", "lane", Some(r#"{"tool_name":{}}"#), false),
        ("copilot", "stop", Some(r#"{"sessionId":5}"#), true),
        (
            "copilot",
            "stop",
            Some(r#"{"sessionId":5,"stop_hook_active":true}"#),
            false,
        ),
        ("copilot", "halt", Some(r#"{"sessionId":5}"#), false),
    ];
    for (harness, arm, payload, held) in rows {
        let row = format!("{harness} {arm} {payload:?}");
        let hook_dir = match *harness {
            "claude" => "/lane/.claude/hooks",
            _ => "/lane/.github/hooks",
        };
        let mut turn = super::super::Turn::new(
            super::super::Harness::of(hook_dir.as_ref(), None),
            hook_dir.into(),
        );
        let vars = super::super::Vars {
            home: String::new(),
            project_dir: None,
            pwd: "/lane".into(),
            item: None,
            controller_launch: false,
            tmux_without_pane: false,
            tmux_socket: None,
            tmux_pane: None,
            herdr_terminal: false,
            managed_herdr: None,
            pi_dir: None,
            private_env: false,
        };
        let judged = match payload {
            Some(bytes) => {
                super::super::judge(&mut turn, &vars, Some(arm), None, &mut bytes.as_bytes())
            }
            None => super::super::judge(&mut turn, &vars, Some(arm), None, &mut Unreadable),
        };
        let answer = turn.finish(judged.expect_err("an unjudged payload ends the run"));
        let key = if payload.is_some() {
            "lane-mail-check: payload=invalid-json"
        } else {
            "lane-mail-check: payload=unreadable"
        };
        assert_eq!(answer.holds_stop(), *held, "{row}: {}", answer.stderr);
        assert_eq!(answer.stderr.lines().next(), Some(key), "{row}");
        if !held {
            assert_eq!(
                (answer.code, answer.stdout.as_str()),
                (0, ""),
                "{row}: {}",
                answer.stderr
            );
        }
    }
}
