use super::*;

#[test]
#[allow(clippy::disallowed_methods, reason = "writes the fixture fleet record")]
fn ordinary_mirror_checklists_report_open_post_merge_boxes_without_writing() {
    use serde_json::json;

    const ID: &str = "KEN-6538";
    const CONTRACT: &str = "Triage contract:\n\n## Done when\n\n- [ ] Branch proof";
    const AMENDMENT: &str =
        "Triage contract amendment: the CI owner's ruling.\n\n- [ ] Updated branch proof\n";
    const VALID: &str = "- [ ] Post-merge: job duration <= 60 s; Where: https://github.com/owner/repo/actions/runs/1/job/2; Why after merge: queue-only check; Trigger: 2026-12-13T14:00:00Z; Deadline: +1h";
    const REPORTED: &str = "- [ ] Post-merge: for two weeks after the fix reaches Hyprtrade, count the changes the merge queue ejects because a conflict fix was broken, across Kendex and its consumers, and set the queue time they cost beside the local minutes saved; Where: merge-queue ejection records and lane validation records, read by the orch verification pass; Why after merge: only installed consumers produce the ejections; Trigger: the Hyprtrade refresh that carries this change; Deadline: +14d. If the ejections cost more, bring the choice back to Jarvis with those two figures.";

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let cli = root.join(crate::settings::TRACKER_CLI_DEFAULT);
    std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
    let real_cli = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../linear/scripts/linear.sh");
    let settings = crate::settings::load(
        &agent_runtime::settings::Roots {
            project: root.clone(),
            common: root.clone(),
        },
        &[],
        &crate::settings::Flags {
            state_dir: Some(root.clone()),
            private_env: true,
        },
    )
    .unwrap();
    let ctx = Context {
        settings,
        gh: root.join("gh"),
        shared: Shared::default(),
        lines: Lines::default(),
    };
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
        crate::write_executable(
            &cli,
            format!(
                "#!/bin/sh\ncase \"$1 $2\" in\n'comments bulk-list') cat <<'COMMENTS'\n{}\nCOMMENTS\n;;\n'done-when parse') exec \"{}\" \"$@\";;\n*) exit 1;;\nesac\n",
                json!({ID: comments}),
                real_cli.display()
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
