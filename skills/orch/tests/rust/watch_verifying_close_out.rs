//! Rows for the verification pass's read of a hosted lane's close-out.

use super::*;

const HOSTED_ID: &str = "KEN-1";
const HOSTED_BEGAN: u64 = 1_790_000_000;

/// A lane on a provider at `provider` whose open branch box waits on a
/// merge one second after its session began, `intents` beside it.
#[allow(clippy::disallowed_methods, reason = "writes test records")]
fn hosted_lane(fleet: &Path, provider: &Path, intents: &Value) -> Baseline {
    let began = clock::iso_utc(HOSTED_BEGAN);
    let lanes = serde_json::json!({"lanes": [{"item": HOSTED_ID, "status": "running",
        "host": provider, "mail_root": "/w", "mail_root_confirmed": true,
        "launched_at": began, "session_since": began}], "intents": intents});
    std::fs::write(fleet, lanes.to_string()).unwrap();
    let mut baseline: Baseline = serde_json::from_value(serde_json::json!({"cadences": {
        "mail_secs": 20, "interval_secs": 60, "max_loops": 5}}))
    .unwrap();
    let merge = format!("owner/repo#1@{}", HOSTED_BEGAN + 1);
    baseline.apply(lanes::set(github::MERGED_ROW, HOSTED_ID, merge));
    baseline
}

const UNMET_BRANCH_BOX: &str = r#"{"description": "", "ticked": 0, "errors": [],
    "boxes": [{"number": 1, "checked": false, "post_merge": false, "text": "Branch proof"}],
    "unmet_branch_boxes": [1], "missing_evidence_boxes": [], "outside_boxes": []}"#;

/// Daytona's `cat` refuses with `item-unknown` once a held full close
/// has torn the sandbox down. The provider's `list` judges such a read:
/// gone only under a held full close and where no sandbox is listed.
#[test]
#[allow(clippy::disallowed_methods, reason = "writes test records")]
fn a_refused_hosted_close_out_read_is_gone_only_where_a_held_full_close_left_no_sandbox() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let fleet = agent_runtime::record::fleet_path(root);
    let (provider, listing) = (root.join("provider"), root.join("listing"));
    crate::write_executable(
        &provider,
        format!(
            "#!/bin/sh\ncase \"$1\" in\n\
             cat) echo 'lane-host-daytona: item-unknown item={HOSTED_ID}' >&2; exit 1 ;;\n\
             list) cat '{}' ;;\n\
             *) exit 1 ;;\nesac\n",
            listing.display()
        ),
    );
    let held = serde_json::json!([{
        "id": "close-resources:KEN-1:hold", "target": HOSTED_ID, "op": "close-resources",
        "created_at": clock::iso_utc(HOSTED_BEGAN + 1), "outcome": "unconfirmed",
        "lane_since": clock::iso_utc(HOSTED_BEGAN), "close": {"ground": "exited"},
        "held_delivery": {"proof": {"key": {"repo": "owner/repo", "kind": "pr", "pr": 1},
            "phase": {"bound": "phase", "at": HOSTED_BEGAN}, "at": HOSTED_BEGAN + 1,
            "named": true}, "joins": []},
    }]);
    let standing = "owner/repo/KEN-1\trunning\t1m\tsandbox-1\n";
    for (case, intents, listed, expected) in [
        ("held close, no sandbox", &held, "", Ok(false)),
        ("held close, sandbox standing", &held, standing, Err(())),
        ("no held close", &serde_json::json!([]), "", Err(())),
    ] {
        let baseline = hosted_lane(&fleet, &provider, intents);
        std::fs::write(&listing, listed).unwrap();
        let actual = close_out_owns_boxes(
            Some(UNMET_BRANCH_BOX),
            &fleet,
            &baseline,
            HOSTED_ID,
            root,
            root,
            HOSTED_BEGAN + 61,
        );
        assert_eq!(actual.map_err(|_| ()), expected, "{case}");
    }
}

/// One item's unread close-out holds that item's row, raises no
/// verifying-invalid alert and fails no step: the same pass judges the item
/// beside it. The held item's prior row is not the invalid row, so reading
/// the unread close-out as closed out would set that row and alert.
#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "writes test records and starts the duty's tick at the current instant"
)]
fn an_unread_close_out_holds_its_item_and_the_pass_judges_the_others() {
    const JUDGED: &str = "KEN-2";
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let fleet = agent_runtime::record::fleet_path(root);
    let provider = root.join("provider");
    crate::write_executable(&provider, "#!/bin/sh\necho 'disk-unreadable' >&2\nexit 1\n");
    let parser = root.join(crate::settings::TRACKER_CLI_DEFAULT);
    std::fs::create_dir_all(parser.parent().unwrap()).unwrap();
    let no_boxes = r#"{"description": "", "ticked": 0, "errors": [], "boxes": [],
        "unmet_branch_boxes": [], "missing_evidence_boxes": []}"#;
    crate::write_executable(
        &parser,
        format!(
            "#!/bin/sh\n\
             if [ \"$*\" = 'comments bulk-list {JUDGED} --format=safe' ]; then\n\
                 printf '%s' '{{\"{JUDGED}\":[]}}'\n\
                 exit 0\n\
             fi\n\
             case \"$4\" in\n\
             unmet) printf '%s' '{UNMET_BRANCH_BOX}' ;;\n\
             *) printf '%s' '{no_boxes}' ;;\nesac\n"
        ),
    );
    let mut baseline = hosted_lane(&fleet, &provider, &serde_json::json!([]));
    baseline.apply(lanes::set(DEADLINE_ROW, HOSTED_ID, "boxes=0".to_owned()));
    let settings = crate::settings::load(
        &agent_runtime::settings::Roots {
            project: root.to_path_buf(),
            common: root.to_path_buf(),
        },
        &[],
        &crate::settings::Flags {
            state_dir: Some(root.to_path_buf()),
            private_env: true,
        },
    )
    .unwrap();
    let item = |id: &str, description: &str| VerifyingItem {
        id: id.to_owned(),
        created_at: String::new(),
        description: description.to_owned(),
        priority: String::new(),
        container: false,
        blocked_by_open: Vec::new(),
    };
    let shared = Shared::default();
    shared.lock().unwrap().tracker = Some(crate::watch::tracker::TrackerInventory {
        verifying: vec![item(HOSTED_ID, "unmet"), item(JUDGED, "none")],
        ..Default::default()
    });
    let ctx = Context {
        settings,
        gh: PathBuf::from("gh-never-run"),
        shared,
        lines: Lines::default(),
    };
    let tick = Tick {
        duty: crate::schedule::Duty::Verification,
        now: std::time::Instant::now(),
        wall: HOSTED_BEGAN + 61,
        baseline: &baseline,
        clock: &clock::SystemClock,
    };
    let produced = run(&ctx, &tick, &fleet).unwrap();
    assert_eq!(produced.failed, None);
    assert!(produced.changes.contains(&Change::Set {
        kind: DEADLINE_ROW.to_owned(),
        identity: JUDGED.to_owned(),
        value: "boxes=0".to_owned(),
    }));
    assert!(!produced.changes.iter().any(|change| matches!(change,
        Change::Set { identity, .. } | Change::Clear { identity, .. } if identity == HOSTED_ID)));
    assert!(!produced.events.iter().any(|event| matches!(event,
        Event::VerifyingInvalid { id } if id == HOSTED_ID)));
}
