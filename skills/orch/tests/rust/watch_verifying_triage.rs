use super::*;
use serde_json::json;

fn mirror_context(root: &Path) -> Context {
    let settings = crate::settings::load(
        &agent_runtime::settings::Roots {
            project: root.to_owned(),
            common: root.to_owned(),
        },
        &[],
        &crate::settings::Flags {
            state_dir: Some(root.to_owned()),
            private_env: true,
        },
    )
    .unwrap();
    Context {
        settings,
        gh: root.join("gh"),
        shared: Shared::default(),
        lines: Lines::default(),
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "writes the isolated Linear command fixture"
)]
fn mirror_tracker(ctx: &Context, fixtures: &str) {
    let cli = &ctx.settings.reads.tracker_cli;
    std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
    let real_cli = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../linear/scripts/linear.sh");
    crate::write_executable(
        cli,
        format!(
            "#!/bin/sh\ncase \"$1 $2\" in\n{fixtures}\n'done-when parse'|'workflow-roles ') exec \"{}\" \"$@\";;\n*) exit 1;;\nesac\n",
            real_cli.display()
        ),
    );
}

#[test]
#[allow(clippy::disallowed_methods, reason = "writes the fixture fleet record")]
fn ordinary_mirror_checklists_report_open_post_merge_boxes_without_writing() {
    const ID: &str = "KEN-6538";
    const CONTRACT: &str = "Triage contract:\n\n## Done when\n\n- [ ] Branch proof";
    const AMENDMENT: &str =
        "Triage contract amendment: the CI owner's ruling.\n\n- [ ] Updated branch proof\n";
    const VALID: &str = "- [ ] Post-merge: job duration <= 60 s; Where: https://github.com/owner/repo/actions/runs/1/job/2; Why after merge: queue-only check; Trigger: 2026-12-13T14:00:00Z; Deadline: +1h";
    const REPORTED: &str = "- [ ] Post-merge: for two weeks after the fix reaches Hyprtrade, count the changes the merge queue ejects because a conflict fix was broken, across Kendex and its consumers, and set the queue time they cost beside the local minutes saved; Where: merge-queue ejection records and lane validation records, read by the orch verification pass; Why after merge: only installed consumers produce the ejections; Trigger: the Hyprtrade refresh that carries this change; Deadline: +14d. If the ejections cost more, bring the choice back to Jarvis with those two figures.";

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let ctx = mirror_context(&root);
    let fleet = state::item_path(&root, state::FLEET_KEY);
    let item = VerifyingItem {
        id: ID.to_owned(),
        created_at: "2026-12-13T13:00:00Z".to_owned(),
        description: "The synced issue describes the queue behavior.".to_owned(),
        priority: String::new(),
        container: false,
        blocked_by_open: Vec::new(),
    };
    let comment = |id: &str, actor: &str, minute: u32, body: &str| {
        let (user, bot) = actor
            .strip_prefix("bot-")
            .map_or((actor, None), |_| ("owner", Some(actor)));
        json!({"id": id, "user_id": user, "bot_actor_id": bot, "created_at": format!("2026-12-13T13:{minute:02}:00Z"), "body": body})
    };
    let now = clock::epoch_secs("2026-12-13T14:30:00Z").unwrap();
    let base = format!("{CONTRACT}\n{VALID}");
    let amendment = format!("{AMENDMENT}{VALID}");
    let reported = format!("{AMENDMENT}{REPORTED}");
    let bound = json!({"triage_decisions": {ID: {
        "uuid": "uuid", "phase": "verified", "launch": {
            "kind": "location", "line": "**Location**: `src/lib.rs`", "comment": "base", "author": "bot-owner"
        }
    }}});
    for (name, fleet_record, comments, numbers) in [
        (
            "amendment is the only open post-merge box",
            json!({}),
            vec![
                comment("amend", "owner", 30, &amendment),
                comment("base", "owner", 29, CONTRACT),
            ],
            Some(&[3][..]),
        ),
        (
            "bound contract and both amendments",
            bound,
            vec![
                comment("later", "bot-owner", 32, &amendment),
                comment("stranger", "owner", 31, &reported),
                comment("amend", "bot-owner", 30, &amendment),
                comment("base", "bot-owner", 29, &base),
                comment("unbound", "other", 33, CONTRACT),
            ],
            Some(&[2, 4, 6][..]),
        ),
        (
            "reported metadata is invalid",
            json!({}),
            vec![
                comment("amend", "owner", 30, &reported),
                comment("base", "owner", 29, CONTRACT),
            ],
            None,
        ),
    ] {
        std::fs::write(&fleet, fleet_record.to_string()).unwrap();
        mirror_tracker(
            &ctx,
            &format!(
                "'comments bulk-list') cat <<'COMMENTS'\n{}\nCOMMENTS\n;;",
                json!({ID: comments})
            ),
        );
        let mut read = BTreeMap::from([(
            "repos/owner/repo/actions/jobs/2".to_owned(),
            json!({"id": 2, "run_id": 1, "name": "check", "head_sha": "abc",
                "check_run_url": "https://api.github.com/repos/owner/repo/check-runs/2",
                "status": "completed", "conclusion": "success",
                "started_at": "2026-12-13T14:00:00Z", "completed_at": "2026-12-13T14:00:30Z"}),
        )]);
        match (
            numbers,
            judge_item(&ctx, &item, None, None, now, &mut read).unwrap(),
        ) {
            (
                Some(numbers),
                Item::Read {
                    lines,
                    counts,
                    owed,
                    due,
                    ..
                },
            ) => {
                let actual: Vec<u64> = lines
                    .iter()
                    .filter_map(|line| line.split_whitespace().nth(2)?.strip_prefix("box="))
                    .map(|number| number.parse().unwrap())
                    .collect();
                assert_eq!(actual, numbers, "{name}: {lines:?}");
                assert_eq!(lines.len(), numbers.len(), "{name}: {lines:?}");
                assert_eq!(counts.met, numbers.len() as u64, "{name}");
                assert!(owed.is_empty(), "{name}");
                assert!(
                    lines
                        .iter()
                        .all(|line| line.ends_with(" checklist=comment")),
                    "{name}"
                );
                assert_eq!(due.len(), numbers.len(), "{name}");
                assert!(
                    due.iter().all(|(row, _)| row
                        .split(" status=")
                        .next()
                        .unwrap()
                        .ends_with(" checklist=comment")),
                    "{name}"
                );
                assert!(
                    due.iter()
                        .all(|(row, _)| box_deadline(row).unwrap().1 == "2026-12-13T15:00:00Z"),
                    "{name}"
                );
            }
            (None, Item::Invalid { evidence }) => {
                let parsed: Parsed = serde_json::from_str(&evidence).unwrap();
                assert!(
                    parsed
                        .boxes
                        .iter()
                        .any(|b| b.post_merge && b.text == REPORTED[6..]),
                    "{name}"
                );
            }
            _ => panic!("expected open post-merge boxes or invalid metadata in {name}"),
        }
    }
}

fn empty_mirror() -> VerifyingItem {
    VerifyingItem {
        id: "KEN-6538".to_owned(),
        created_at: "2026-12-13T13:00:00Z".to_owned(),
        description: "Synced issue body".to_owned(),
        priority: String::new(),
        container: false,
        blocked_by_open: Vec::new(),
    }
}

#[test]
fn an_unbound_amendment_cannot_disappear_from_a_mirror_checklist() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = mirror_context(&temp.path().canonicalize().unwrap());
    let item = empty_mirror();
    let base = json!({"id": "base", "user_id": "owner", "bot_actor_id": null,
        "created_at": "2026-12-13T13:01:00Z", "body": "Triage contract:\n\n## Done when"});
    let unconfirmed = json!({"id":"open-amendment", "user_id":"owner", "created_at":"2026-12-13T13:02:00Z",
        "body":"Triage contract amendment:\n\n- [ ] Post-merge: releases are healthy; Where: logs; Why after merge: consumer use; Deadline: +2h"});
    for (comments, expected) in [
        (vec![base, unconfirmed.clone()], "comment=open-amendment"),
        (vec![unconfirmed], "triage-contract-comment-unread"),
    ] {
        mirror_tracker(
            &ctx,
            &format!(
                "'comments bulk-list') cat <<'COMMENTS'\n{}\nCOMMENTS\n;;",
                json!({(&item.id): comments})
            ),
        );
        let judged = judge_item(&ctx, &item, None, None, 0, &mut BTreeMap::new()).unwrap();
        assert!(
            matches!(judged, Item::Unread { key: "verifying-checklist-unread", cause } if cause.contains(expected)),
            "{expected}"
        );
    }
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "writes the isolated repository and Github fixtures"
)]
fn reconciliation_reports_the_linear_refusal_when_github_also_fails() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let ctx = mirror_context(&root);
    let resolver = crate::repo::resolver(&root);
    std::fs::create_dir_all(resolver.parent().unwrap()).unwrap();
    std::fs::write(
        resolver,
        "kendex_github_resolve_gh_repo() { printf 'owner/repo\\n'; }\n",
    )
    .unwrap();
    crate::write_executable(
        &ctx.gh,
        r#"#!/bin/sh
printf 'gh: HTTP 502\n' >&2
printf '%s\n' "$*" > "${0%/*}/github-called"
exit 1
"#,
    );
    mirror_tracker(
        &ctx,
        r#"
'issues list') cat <<'ISSUES'
[{"id":"KEN-6538","title":"Mirror","description":"Synced issue body","state":"Verifying","state_type":"started","updated_at":"2026-12-13T13:15:00Z","created_at":"2026-12-13T13:00:00Z","parent_id":"","in_pr_bundle":false,"blocked_by_open":[]}]
ISSUES
;;
'comments bulk-list') printf 'fixture-linear-refusal\n' >&2; exit 2;;
"#,
    );
    let err = crate::watch::tracker::reconcile_items::run(
        &ctx.settings,
        Some(24),
        &[],
        None,
        Some(&ctx.gh),
        clock::epoch_secs("2026-12-13T14:30:00Z").unwrap(),
    )
    .unwrap_err()
    .to_string();
    assert!(
        root.join("github-called").exists(),
        "the competing read must reach GitHub"
    );
    assert!(
        err.contains("verifying-checklist-unread") && err.contains("fixture-linear-refusal"),
        "{err}"
    );
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "supplies the verification duty's test instant"
)]
fn a_comment_backed_zero_is_displayed_without_a_deadline_event() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = mirror_context(&temp.path().canonicalize().unwrap());
    let item = empty_mirror();
    mirror_tracker(
        &ctx,
        r#"
'comments bulk-list') cat <<'COMMENTS'
{"KEN-6538":[{"id":"base","user_id":"owner","bot_actor_id":null,"created_at":"2026-12-13T13:01:00Z","body":"Triage contract:\n\n## Done when"}]}
COMMENTS
;;
"#,
    );
    ctx.shared.lock().unwrap().tracker = Some(crate::watch::tracker::TrackerInventory {
        verifying: vec![item],
        ..Default::default()
    });
    let tick = Tick {
        duty: Duty::Verification,
        now: clock::Clock::now(&clock::SystemClock),
        wall: 1,
        baseline: &Baseline::default(),
        clock: &clock::SystemClock,
    };
    let produced = run(
        &ctx,
        &tick,
        &state::item_path(&ctx.settings.state_dir, state::FLEET_KEY),
    )
    .unwrap();
    assert_eq!(
        *ctx.lines.lock().unwrap(),
        ["verifying KEN-6538 boxes=0 checklist=comment"]
    );
    assert!(
        !produced
            .events
            .iter()
            .any(|event| matches!(event, Event::VerifyingDeadline { .. }))
    );
}
