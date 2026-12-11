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
