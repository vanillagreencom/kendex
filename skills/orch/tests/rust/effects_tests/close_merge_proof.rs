//! Close requests against fenced GitHub and Linear fixture processes.

use super::{refusal_field, terminal_close};
use crate::support::*;
use serde_json::{Value, json};

const ITEM: &str = "KEN-1";
const OPENED: &str = "2026-01-29T15:10:00Z";
const PHASE: &str = "2026-01-29T15:20:00Z";
const MERGED: &str = "2026-01-29T16:20:00Z";
const CHECKLIST: &str = "## Done when\n\n- [ ] first\n- [ ] second\n";

const REORDERED: &str = "## Done when\n\n- [ ] second\n- [ ] first\n";

fn cycle() -> Value {
    json!({"repo": "o/r", "pr": 7, "stamps": {"merged": MERGED}})
}

fn close_world(server: &Server, edit: &str, merge: &str, head: &str) -> Runner {
    let mut runner = Runner::new(server, "stub-confirm");
    runner.init_fleet();
    let bin = runner.state_dir().join("bin");
    std::fs::create_dir(&bin).unwrap();
    std::os::unix::fs::symlink(fixtures().join("gh/gh"), bin.join("gh")).unwrap();
    std::os::unix::fs::symlink(fixtures().join("linear-api/curl"), bin.join("curl")).unwrap();
    let edits = if edit == "before history" {
        json!([{"createdAt": "2026-01-29T16:00:00Z", "updatedAt": "2026-01-29T16:00:00Z",
            "updatedDescription": true}])
    } else {
        json!([])
    };
    let mut issue = json!({
        "identifier": ITEM, "team": "KEN", "description": CHECKLIST,
        "state": {"name": "In Progress", "type": "started"},
        "history_pages": {"": {"nodes": edits, "pageInfo": {"hasNextPage": false, "endCursor": null}}}
    });
    if edit == "after history" {
        issue["description_after_history"] = json!(REORDERED);
    }
    if edit == "unread history" {
        issue["history_pages"] = json!({"": null});
    }
    std::fs::write(bin.join("linear-api.json"), issue.to_string()).unwrap();
    let evidence = if edit == "unread history" {
        "## Done-when evidence\n1: first proof\n"
    } else {
        "## Done-when evidence\n1: first proof\n2: second proof\n"
    };
    let pull = json!({
        "number": 7, "state": "closed", "title": "work",
        "body": evidence,
        "created_at": OPENED, "merged_at": merge, "merge_commit_sha": "1111111111111111111111111111111111111111",
        "author_association": "NONE", "user": null,
        "base": {"ref": "main", "sha": "2222222222222222222222222222222222222222"},
        "head": {"sha": "3333333333333333333333333333333333333333", "ref": head,
            "repo": {"full_name": "o/r", "owner": {"login": "o", "type": "User"}}}
    });
    let mut owned_pull = pull.clone();
    owned_pull["number"] = json!(8);
    owned_pull["head"]["ref"] = json!("ken-1");
    std::fs::write(
        bin.join("gh.json"),
        json!({
            "repos/o/r/pulls/7": {"body": pull},
            "repos/o/r/pulls/8": {"body": owned_pull},
            "sign-in": {"stored": "valid"},
        })
        .to_string(),
    )
    .unwrap();
    let runtime_cache = runner.state_dir().join("runtime-cache");
    place_built_runtime(&runtime_cache);
    let linear = fixtures()
        .ancestors()
        .nth(4)
        .unwrap()
        .join("linear/scripts/linear.sh");
    runner.env = vec![
        (
            "OVERSEE_WATCH_TRACKER".to_owned(),
            linear.display().to_string(),
        ),
        (
            "LINEAR_API_KEY_OVERRIDE".to_owned(),
            "fixture-token".to_owned(),
        ),
        ("LINEAR_TEAM".to_owned(), "KEN".to_owned()),
        ("GH_TOKEN".to_owned(), "fixture-token".to_owned()),
        (
            "AGENT_RUNTIME_CACHE".to_owned(),
            runtime_cache.display().to_string(),
        ),
        (
            "XDG_CACHE_HOME".to_owned(),
            runner.state_dir().join("cache").display().to_string(),
        ),
        (
            "TMPDIR".to_owned(),
            runner.state_dir().display().to_string(),
        ),
    ];
    runner.tools = Some(bin);
    runner
}

fn row(runner: &Runner, status: &str) -> Value {
    let mut row = lane(ITEM, status, runner, Value::Null);
    row["tracker"] = json!("linear");
    row["repo"] = json!("o/r");
    row["phase_since"] = json!(PHASE);
    row
}

fn set_lane(runner: &Runner, lane: Value) {
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([lane]);
    runner.write_fleet(&fleet);
}

fn description(runner: &Runner) -> String {
    let path = runner.state_dir().join("bin/linear-api.json");
    let issue: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    issue["description"].as_str().unwrap().to_owned()
}

#[test]
fn named_close_uses_a_local_receipt_after_the_handoff_recreates_state() {
    const CURRENT: &str = "launch-session:KEN-1:1769700000-2-new";
    const OUTGOING: &str = "launch-session:KEN-1:1769700000-1-old";
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let unstamped = r#"{"handoff":{"merged":["o/r#7"],"written_at":"2026-01-29T16:20:00Z"}}"#;
    for (name, attempt, pull, state, landed, refusal) in [
        (
            "matching receipt",
            Some(CURRENT),
            "o/r#7",
            unstamped,
            true,
            None,
        ),
        (
            "no receipt",
            None,
            "o/r#7",
            unstamped,
            true,
            Some("close-out-owed"),
        ),
        (
            "other attempt",
            Some(OUTGOING),
            "o/r#7",
            unstamped,
            true,
            Some("close-out-owed"),
        ),
        (
            "other pull",
            Some(CURRENT),
            "o/r#8",
            unstamped,
            true,
            Some("close-out-owed"),
        ),
        (
            "no landing",
            Some(CURRENT),
            "o/r#7",
            unstamped,
            false,
            Some("merge-proof-missing"),
        ),
        (
            "unreadable state",
            Some(CURRENT),
            "o/r#7",
            "{",
            true,
            Some("state-unreadable"),
        ),
        (
            "stale live stamp",
            Some(CURRENT),
            "o/r#7",
            r#"{"closed_out_at":"2026-01-29T16:20:00Z","close_out_attempt":"launch-session:KEN-1:1769700000-1-old","close_out_delivery":{"repo":"o/r","pr":7}}"#,
            true,
            Some("close-out-owed"),
        ),
    ] {
        let runner = close_world(&server, "none", MERGED, "ken-1");
        let mut lane = row(&runner, "stopped");
        lane["launch_attempt"] = json!(CURRENT);
        let mut delivery = cycle();
        delivery["delivery_phase"] = json!({
            "bound": "phase", "at": agent_runtime::clock::epoch_secs(PHASE).unwrap()
        });
        if !landed {
            delivery["stamps"].as_object_mut().unwrap().remove("merged");
        }
        lane["cycle"] = delivery;
        set_lane(&runner, lane);
        let record = item_record(runner.state_dir(), ITEM);
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        if let Some(attempt) = attempt {
            std::fs::write(&record, "{}\n").unwrap();
            let remove = runner.run_env(
                &["state", "remove", "--item", ITEM, "--merged", pull],
                &[
                    ("AGENT_RUNTIME_CONFINED", "0"),
                    ("KENDEX_LANE_ATTEMPT", attempt),
                ],
            );
            assert!(remove.status.success(), "{name}: {}", stderr(&remove));
            assert!(!record.exists(), "{name}: close-out left a live record");
        }
        std::fs::write(&record, state).unwrap();

        let answer = reply(&runner.op_fleet(&json!({
            "op": "close-lane", "item": ITEM, "require_merge": true,
            "delivery": {"pr": {"repo": "o/r", "pr": 7}}
        })));
        if let Some(refusal) = refusal {
            assert_eq!(answer["refusal"]["key"], refusal, "{name}: {answer}");
            assert_eq!(refusal_field(&answer, "item").as_deref(), Some(ITEM));
            assert_eq!(runner.fleet()["lanes"][0]["status"], "stopped", "{name}");
            assert!(record.exists(), "{name}: refusal removed the record");
        } else {
            assert_eq!(answer["result"]["word"], "closed", "{name}: {answer}");
        }
    }
}

#[test]
fn a_direct_close_on_the_merge_ground_requires_the_close_attempt_proof() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = close_world(&server, "none", MERGED, "ken-1");
    set_lane(&runner, row(&runner, "stopped"));
    let answer = reply(&runner.op_fleet(&json!({
        "op": "close-owned-resources", "item": ITEM, "ended": {"source": "merged"}
    })));
    assert_eq!(answer["refusal"]["key"], "close-out-owed", "{answer}");
    assert_eq!(refusal_field(&answer, "item").as_deref(), Some(ITEM));
    assert_eq!(
        refusal_field(&answer, "route").as_deref(),
        Some("close-lane")
    );
    assert_eq!(runner.fleet()["lanes"][0]["status"], "stopped");
}

#[test]
fn close_merge_proof_rejects_foreign_and_out_of_phase_carried_pulls() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    for (merge, head, stamp) in [
        (MERGED, "ken-2", Some(MERGED)),
        (MERGED, "ken-2", None),
        ("2026-01-29T15:19:59Z", "ken-1", Some(MERGED)),
    ] {
        let runner = close_world(&server, "none", merge, head);
        let mut lane = row(&runner, "stopped");
        if head != "ken-1" {
            lane["pending_pr"] = json!({"repo": "o/r", "pr": 8});
        }
        set_lane(&runner, lane);
        let mut request = terminal_close(ITEM);
        let mut cycle = cycle();
        cycle["stamps"]["merged"] = json!(stamp);
        request["cycle"] = json!({"cycle": cycle, "lines": []});
        let answer = reply(&runner.op_fleet(&request));
        assert_eq!(
            answer["refusal"]["key"], "merge-proof-missing",
            "{head}, {merge}, {stamp:?}: {answer}"
        );
        assert_eq!(refusal_field(&answer, "item").as_deref(), Some(ITEM));
        assert_eq!(description(&runner), CHECKLIST);
    }
}

#[test]
fn close_merge_proof_checks_description_history_for_each_source() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    for source in ["inferred", "recorded", "carried", "parked named"] {
        for (edit, expected_gap) in [
            ("none", None),
            (
                "before history",
                Some(("evidence-description-edited", "1,2")),
            ),
            (
                "after history",
                Some(("evidence-description-edited", "1,2")),
            ),
            ("unread history", Some(("evidence-history-unread", "1"))),
        ] {
            let runner = close_world(&server, edit, MERGED, "ken-1");
            let mut lane = row(&runner, "stopped");
            let mut request = terminal_close(ITEM);
            match source {
                "inferred" => lane["pending_pr"] = json!({"repo": "o/r", "pr": 7}),
                "recorded" => lane["cycle"] = cycle(),
                "carried" => request["cycle"] = json!({"cycle": cycle(), "lines": []}),
                "parked named" => {
                    lane["status"] = json!("parked");
                    lane["parked"] = json!({"repo": "o/r", "pr": 7, "at": PHASE});
                    request = json!({
                        "op": "close-lane", "item": ITEM, "delivery": {"pr": {"pr": 7}},
                        "landing": {"disposed": {"by": "overseer", "id": "d-metrics",
                            "reason": "cycle metrics unavailable in this fixture", "of": "record"}}
                    });
                }
                _ => unreachable!(),
            }
            set_lane(&runner, lane);
            let answer = reply(&runner.op_fleet(&request));
            if let Some((cause, _)) = expected_gap
                && source != "parked named"
            {
                assert_eq!(
                    answer["refusal"]["key"], "boxes-unsettled",
                    "{source} {edit}: {answer}"
                );
                assert_eq!(
                    refusal_field(&answer, "cause").as_deref(),
                    Some(cause),
                    "{source} {edit}: {answer}"
                );
            } else {
                let note = expected_gap.map_or_else(
                    || "boxes-ticked by=close cause=lane-ended boxes=1,2".to_owned(),
                    |(cause, manual)| {
                        format!("boxes-unticked cause={cause} boxes=1,2 manual-match={manual}")
                    },
                );
                let notes = answer["result"]["notes"]
                    .as_array()
                    .unwrap_or_else(|| panic!("{source} {edit}: {answer}"));
                assert_eq!(answer["ok"], true, "{source} {edit}: {answer}");
                assert!(notes.contains(&json!(note)), "{source} {edit}: {answer}");
            }
            let description = description(&runner);
            if expected_gap.is_some() {
                let expected = if edit == "after history" {
                    REORDERED
                } else {
                    CHECKLIST
                };
                assert_eq!(description, expected, "{source} {edit}");
            } else {
                assert!(
                    description.contains("- [x] first\n  Evidence: first proof"),
                    "{source}: {description}"
                );
                assert!(
                    description.contains("- [x] second\n  Evidence: second proof"),
                    "{source}: {description}"
                );
            }
        }
    }
}

#[test]
fn close_merge_proof_reports_disposed_unread_numbering() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = close_world(&server, "unread history", MERGED, "ken-1");
    let mut lane = row(&runner, "parked");
    lane["parked"] = json!({"repo": "o/r", "pr": 7, "at": PHASE});
    lane["cycle"] = cycle();
    set_lane(&runner, lane);

    let answer = reply(&runner.op_fleet(&json!({
        "op": "close-lane", "item": ITEM,
        "landing": {"disposed": {"by": "overseer", "id": "d-history",
            "reason": "match proofs manually", "of": "boxes"}}
    })));
    assert_eq!(answer["result"]["word"], "closed", "{answer}");
    let intent = &answer["result"]["effect"]["report"]["intent"];
    assert_eq!(
        intent["box_gap"]["note"],
        "boxes-unticked cause=evidence-history-unread boxes=1,2 manual-match=1",
        "{intent}"
    );
    assert!(
        intent["box_gap_comment"]["body"]
            .as_str()
            .is_some_and(|body| body
                .lines()
                .any(|line| line == "- Numbered proofs to match manually: 1")),
        "{intent}"
    );
    let notes = answer["result"]["notes"].as_array().unwrap();
    assert!(notes.contains(&json!("boxes-comment=posted")), "{answer}");
    assert_eq!(description(&runner), CHECKLIST);
}
