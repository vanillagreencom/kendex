#![allow(
    clippy::disallowed_methods,
    reason = "the rows own their scratch files and run the executable with the common process isolation"
)]

mod support;

use agent_runtime::settings::Roots;
use orch_runtime::settings::{self, Flags};
use orch_runtime::watch::tracker::reconcile_items as reconcile;
use serde_json::{Value, json};
use std::fs;

const NOW: u64 = 1_791_072_000;

struct World {
    dir: tempfile::TempDir,
}

impl World {
    fn new(items: Vec<Value>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(
            support::fixtures().join("linear-reconcile/linear"),
            dir.path().join("linear"),
        )
        .unwrap();
        let out = support::program("git")
            .args(["init", "-q"])
            .arg(dir.path())
            .output()
            .unwrap();
        assert!(out.status.success());
        for (key, value) in [("gc.auto", "0"), ("maintenance.auto", "false")] {
            assert!(
                support::program("git")
                    .arg("-C")
                    .arg(dir.path())
                    .args(["config", key, value])
                    .status()
                    .unwrap()
                    .success()
            );
        }
        std::os::unix::fs::symlink(
            support::fixtures().join("linear-reconcile/curl"),
            dir.path().join("curl"),
        )
        .unwrap();
        fs::write(
            dir.path().join("issues.json"),
            json!({"issues":{"nodes":items}}).to_string(),
        )
        .unwrap();
        Self { dir }
    }

    fn settings(&self, extra: &[(&str, &str)]) -> settings::Settings {
        let root = self.dir.path();
        let mut env = vec![(
            "OVERSEE_WATCH_TRACKER".into(),
            support::isolated_program(&root.join("linear")).into(),
        )];
        env.extend(extra.iter().map(|(k, v)| ((*k).into(), (*v).into())));
        settings::load(
            &Roots {
                project: root.into(),
                common: root.into(),
            },
            &env,
            &Flags {
                state_dir: Some(root.join("state")),
                private_env: true,
            },
        )
        .unwrap()
    }

    fn run(&self) -> reconcile::Report {
        reconcile::run(
            &self.settings(&[]),
            None,
            &[],
            None,
            Some(&self.dir.path().join("gh-missing")),
            NOW,
        )
        .unwrap()
    }

    fn cli(&self, args: &[&str]) -> std::process::Output {
        support::isolated()
            .current_dir(self.dir.path())
            .env("OVERSEE_WATCH_TRACKER", self.dir.path().join("linear"))
            .args(args)
            .output()
            .unwrap()
    }

    /// The world as a checkout of `owner/repo`: the github package's real
    /// resolver installed, which names the repository by the origin remote
    /// where gh answers nothing. A row that calls this runs in its isolated
    /// child, whose `gh` on `PATH` refuses.
    fn checkout(&self) {
        support::github_skill_under(self.dir.path());
        assert!(
            support::program("git")
                .arg("-C")
                .arg(self.dir.path())
                .args([
                    "remote",
                    "add",
                    "origin",
                    "https://github.com/owner/repo.git"
                ])
                .status()
                .unwrap()
                .success()
        );
    }
}

fn issue(id: &str, state: &str, kind: &str, desc: &str, parent: Option<&str>) -> Value {
    json!({"id":format!("uuid-{id}"), "identifier":id, "title":id,
        "state":{"name":state,"type":kind}, "description":desc,
        "parent":parent.map(|id| json!({"identifier":id})),
        "updatedAt":"2026-10-01T00:00:00Z", "createdAt":"2026-09-01T00:00:00Z",
        "labels":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[]}, "assignee":{"name":"Maya Owner"},
        "team":{"id":"7d1e4b2a-9c3f-4a68-b5e0-2f8c6d1a9e47","key":"T","name":"Test"},
        "children":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[]},
        "inverseRelations":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[]}, "relations":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[]}})
}

fn kinds(report: &reconcile::Report) -> Vec<(&str, &str)> {
    report
        .findings
        .iter()
        .map(|f| (f.kind, f.issue.as_str()))
        .collect()
}

#[test]
fn lifecycle_findings_distinguish_parked_containers_from_live_items() {
    let world = World::new(vec![
        issue(
            "T-1",
            "Todo",
            "unstarted",
            "## Done when\n- [ ] Every child Done or cancelled",
            None,
        ),
        issue("T-2", "Done", "completed", "", Some("T-1")),
        issue("T-3", "Canceled", "canceled", "", Some("T-1")),
        issue("T-4", "Done", "completed", "- [ ] missing proof", None),
        issue(
            "T-5",
            "Done",
            "completed",
            "- [x] proved\n  Evidence: reading",
            None,
        ),
        issue("T-6", "Todo", "unstarted", "", None),
        issue("T-7", "In Progress", "started", "", Some("T-6")),
        issue(
            "T-8",
            "In Review",
            "started",
            "**In-PR bundle**: yes\n\n## Done when\n- [ ] branch",
            None,
        ),
        issue("T-9", "Canceled", "canceled", "", Some("T-8")),
        // A pending child beside a Done one holds its parent open.
        issue("T-10", "Done", "completed", "", Some("T-6")),
        // A closed parent is no container to close.
        issue("T-11", "Done", "completed", "", None),
        issue("T-12", "Done", "completed", "", Some("T-11")),
        // A trashed issue is archived: the list never asks for it.
        {
            let mut trashed = issue("T-15", "Done", "completed", "- [ ] two", None);
            trashed["trashed"] = json!(true);
            trashed["archivedAt"] = json!("2026-10-01T00:00:00Z");
            trashed
        },
    ]);
    let report = world.run();
    let found = kinds(&report);
    assert!(found.contains(&("container-parked", "T-1")));
    assert!(found.contains(&("verifying-empty", "T-1")));
    assert!(found.contains(&("done-unchecked", "T-4")));
    for id in ["T-5", "T-6", "T-8", "T-11"] {
        assert!(!found.contains(&("container-parked", id)));
        assert!(!found.contains(&("done-unchecked", id)));
    }
    assert!(!found.iter().any(|(_, id)| *id == "T-15"), "{found:?}");
    let out = world.cli(&["reconcile-items", "--stale-hours", "999999"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["result"]["counts"]["items"], 1);
    assert!(
        reply["result"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["kind"] == "done-unchecked")
    );
    assert!(!world.dir.path().join("state").exists());
}

/// Linear's state type `duplicate` is ended work as `canceled` is: a parent
/// whose children are Done and Duplicate is a parked container, and a
/// Duplicate parent whose children all ended is none.
#[test]
fn a_duplicate_item_is_ended_work_in_the_container_findings() {
    let world = World::new(vec![
        issue("T-1", "Todo", "unstarted", "", None),
        issue("T-2", "Done", "completed", "", Some("T-1")),
        issue("T-3", "Duplicate", "duplicate", "", Some("T-1")),
        issue("T-4", "Duplicate", "duplicate", "", None),
        issue("T-5", "Done", "completed", "", Some("T-4")),
    ]);
    let report = world.run();
    let found = kinds(&report);
    assert!(found.contains(&("container-parked", "T-1")), "{found:?}");
    assert!(!found.contains(&("container-parked", "T-4")), "{found:?}");
}

#[test]
fn inventory_reaches_the_list_and_its_refusal_keeps_the_package_cause() {
    let items = vec![issue("T-1", "Done", "completed", "- [ ] proof", None)];
    let world = World::new(items.clone());
    let run = |args: &[&str]| {
        support::isolated()
            .current_dir(world.dir.path())
            .env("OVERSEE_WATCH_TRACKER", world.dir.path().join("linear"))
            .env("LINEAR_TEAM", "T")
            .args(args)
            .output()
            .unwrap()
    };
    let live = run(&["reconcile-items"]);
    assert!(live.status.success(), "{}", support::stderr(&live));
    let live: Value = serde_json::from_slice(&live.stdout).unwrap();
    assert_eq!(live["result"]["findings"][0]["kind"], "done-unchecked");

    let fields = support::program("bash")
        .args([
            "-c",
            "source \"$1\"; printf '%s' \"$ISSUE_INVENTORY_FIELDS\"",
            "--",
        ])
        .arg(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../linear/scripts/lib/formatters.sh"),
        )
        .output()
        .unwrap();
    assert!(fields.status.success(), "{}", support::stderr(&fields));
    let inventory = world.dir.path().join("pass inventory.json");
    let contents = json!({
        "team": "7d1e4b2a-9c3f-4a68-b5e0-2f8c6d1a9e47",
        "fields": String::from_utf8(fields.stdout).unwrap(),
        "nodes": items,
    });
    fs::write(&inventory, contents.to_string()).unwrap();
    fs::write(world.dir.path().join("read.fail"), "").unwrap();
    fs::write(world.dir.path().join("linear.log"), "").unwrap();
    let args = [
        "reconcile-items",
        "--inventory",
        inventory.to_str().unwrap(),
    ];
    let cached = run(&args);
    assert!(cached.status.success(), "{}", support::stderr(&cached));
    let cached: Value = serde_json::from_slice(&cached.stdout).unwrap();
    assert_eq!(cached["result"], live["result"]);
    assert_eq!(
        fs::read_to_string(world.dir.path().join("linear.log")).unwrap(),
        format!(
            "issues list --max --team T --format=safe --inventory {}\n",
            inventory.display()
        )
    );

    for cause in ["other-team", "unreadable"] {
        if cause == "other-team" {
            let mut other = contents.clone();
            other["team"] = json!("another-team");
            fs::write(&inventory, other.to_string()).unwrap();
        } else {
            fs::remove_file(&inventory).unwrap();
            fs::create_dir(&inventory).unwrap();
        }
        let out = run(&args);
        assert_eq!(out.status.code(), Some(1), "{cause}: {out:?}");
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply["refusal"]["key"], "tracker-list-failed");
        let diagnostic = support::stderr(&out);
        assert!(diagnostic.contains("read=reconcile-items"), "{diagnostic}");
        assert!(diagnostic.contains("inventory-unread"), "{diagnostic}");
        assert!(
            diagnostic.contains(&format!("cause={cause}")),
            "{diagnostic}"
        );
        assert!(reply.get("result").is_none());
    }
}

#[test]
fn an_unread_or_invalid_inventory_never_becomes_clean() {
    let world = World::new(vec![]);
    let refusal = |out: &std::process::Output| {
        assert_eq!(
            out.status.code(),
            Some(1),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["refusal"]["key"].clone()
    };
    // Outside any checkout nothing is read.
    let out = support::isolated()
        .env("OVERSEE_WATCH_TRACKER", world.dir.path().join("linear"))
        .arg("reconcile-items")
        .output()
        .unwrap();
    assert_eq!(refusal(&out), "not-repository");
    assert!(!world.dir.path().join("linear.log").exists());
    // No tracker CLI to run.
    let out = support::isolated()
        .current_dir(world.dir.path())
        .env(
            "OVERSEE_WATCH_TRACKER",
            world.dir.path().join("linear-missing"),
        )
        .arg("reconcile-items")
        .output()
        .unwrap();
    assert_eq!(refusal(&out), "tracker-list-failed");
    assert!(world.run().findings.is_empty());
    fs::write(world.dir.path().join("read.fail"), "").unwrap();
    let out = world.cli(&["reconcile-items"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["refusal"]["key"],
        "tracker-list-failed"
    );
    fs::remove_file(world.dir.path().join("read.fail")).unwrap();
    for bad in [json!({}), issue("T-1", "In Progress", "started", "", None)] {
        let mut row = bad;
        row["updatedAt"] = json!("");
        fs::write(
            world.dir.path().join("issues.json"),
            json!({"issues":{"nodes":[row]}}).to_string(),
        )
        .unwrap();
        let out = world.cli(&["reconcile-items"]);
        assert_eq!(
            out.status.code(),
            Some(1),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}

#[test]
fn verification_uses_the_real_parser_for_empty_invalid_and_overdue_boxes() {
    let world = World::new(vec![
        issue(
            "T-1",
            "Verifying",
            "started",
            "## Done when\n- [x] proof\n  Evidence: tests",
            None,
        ),
        issue(
            "T-2",
            "Verifying",
            "started",
            "## Done when\n- [ ] branch\n- [ ] Post-merge: health; Where: logs; Why after merge: deployment; Deadline: 2026-10-02T00:00:00Z",
            None,
        ),
        issue(
            "T-3",
            "Verifying",
            "started",
            "## Done when\n- [ ] Post-merge: health; Where: logs; Why after merge: deployment; Deadline: 2026-10-02T00:00:00Z",
            None,
        ),
        issue(
            "T-4",
            "Verifying",
            "started",
            "## Done when\n- [ ] Post-merge: health",
            None,
        ),
    ]);
    let report = world.run();
    let found = kinds(&report);
    assert!(found.contains(&("verifying-empty", "T-1")));
    assert!(found.contains(&("verifying-invalid", "T-2")));
    assert!(found.contains(&("verifying-overdue", "T-3")));
    assert!(found.contains(&("verifying-invalid", "T-4")));
    // An invalid finding carries the parser's own reply: its open branch
    // box, its refused box.
    let parser = |id: &str| {
        report
            .findings
            .iter()
            .find(|f| f.kind == "verifying-invalid" && f.issue == id)
            .map(|f| f.detail["parser"].as_str().unwrap_or_default().to_owned())
            .unwrap_or_default()
    };
    assert!(
        parser("T-2").contains("\"unmet_branch_boxes\":[1]"),
        "{}",
        parser("T-2")
    );
    assert!(parser("T-4").contains("\"box\":1"), "{}", parser("T-4"));
    assert_eq!(report.counts.overdue, 1);
    assert_eq!(report.counts.items, 4);
    assert_eq!(report.lines.len(), 2);
    assert!(!found.iter().any(|(kind, _)| *kind == "started-stale"));
}

#[test]
fn settings_and_private_file_thresholds_scope_the_same_live_read() {
    let mut fresh = issue("T-2", "In Progress", "started", "", None);
    fresh["updatedAt"] = json!(agent_runtime::clock::iso_utc(NOW - 2 * 3600));
    let world = World::new(vec![
        issue("T-1", "In Progress", "started", "", None),
        fresh,
    ]);
    // With no setting the threshold is 24 hours: 72 hours is stale, 2 is not.
    let report = world.run();
    let found = kinds(&report);
    assert!(found.contains(&("started-stale", "T-1")), "{found:?}");
    assert!(!found.iter().any(|(_, id)| *id == "T-2"), "{found:?}");
    for (file, text) in [
        (
            "kendex.settings.toml",
            "[env]\nRECONCILE_STALE_HOURS = \"999999\"\nLINEAR_TEAM = \"T\"\n",
        ),
        (
            ".env.local",
            "RECONCILE_STALE_HOURS=999999\nLINEAR_TEAM=T\n",
        ),
    ] {
        fs::write(world.dir.path().join(file), text).unwrap();
        let report = world.run();
        assert!(report.findings.is_empty(), "{report:?}");
        assert!(
            fs::read_to_string(world.dir.path().join("linear.log"))
                .unwrap()
                .contains("issues list --max --team T --format=safe")
        );
        fs::remove_file(world.dir.path().join(file)).unwrap();
    }
    for value in ["bad", "01", "-1"] {
        let settings = world.settings(&[("RECONCILE_STALE_HOURS", value)]);
        assert_eq!(
            reconcile::run(&settings, None, &[], None, None, NOW)
                .unwrap_err()
                .key(),
            "reconcile-threshold-invalid"
        );
        assert!(
            reconcile::run(&settings, Some(999999), &[], None, None, NOW)
                .unwrap()
                .findings
                .is_empty()
        );
    }
}

#[test]
fn merged_review_is_reported_before_age_and_a_failed_probe_keeps_its_finding() {
    let world = World::new(vec![
        issue("T-1", "In Review", "started", "", None),
        issue("T-2", "In Progress", "started", "", None),
    ]);
    let gh = world.dir.path().join("gh");
    support::write_executable(
        &gh,
        "#!/bin/sh\n[ -z \"$GH_REPO\" ] && [ -z \"$GITHUB_REPOSITORY\" ] || exit 1\n[ ! -f \"${0%/*}/gh.fail\" ] || { echo 'gh-stub: pr-list-unavailable' >&2; exit 1; }\ncat \"${0%/*}/pulls.json\"\n",
    );
    let detail = |report: &reconcile::Report, kind: &str, id: &str| {
        report
            .findings
            .iter()
            .find(|f| f.kind == kind && f.issue == id)
            .map(|f| f.detail.clone())
            .unwrap_or_default()
    };
    for (rows, expected) in [
        (json!([]), false),
        (
            json!([{"state":"MERGED","mergedAt":"2026-10-01T00:00:00.123Z","isCrossRepository":false}]),
            true,
        ),
        (
            json!([{"state":"MERGED","mergedAt":"2026-10-01T00:00:00Z","isCrossRepository":true}]),
            false,
        ),
        (json!([{"state":"OPEN","isCrossRepository":false}]), false),
        (
            json!([{"state":"MERGED","mergedAt":"2026-10-01T00:00:00Z","isCrossRepository":false}, {"state":"OPEN","isCrossRepository":false}]),
            false,
        ),
        (
            json!([{"state":"MERGED","mergedAt":"2026-10-01T00:00:00Z","isCrossRepository":false}, {"state":"CLOSED","isCrossRepository":false}]),
            false,
        ),
    ] {
        fs::write(world.dir.path().join("pulls.json"), rows.to_string()).unwrap();
        let report = reconcile::run(
            &world.settings(&[]),
            Some(999999),
            &[],
            None,
            Some(&gh),
            NOW,
        )
        .unwrap();
        assert_eq!(
            kinds(&report).contains(&("merged-in-review", "T-1")),
            expected
        );
    }
    // Both items are 72 hours old at the 24-hour default.
    let pulls =
        |rows: Value| fs::write(world.dir.path().join("pulls.json"), rows.to_string()).unwrap();
    let stale = || reconcile::run(&world.settings(&[]), None, &[], None, Some(&gh), NOW).unwrap();
    // A merged pull request: the In Review item is merged-in-review, the In
    // Progress one is stale with its pull request merged, never in review.
    pulls(json!([{"state":"MERGED","mergedAt":"2026-10-01T00:00:00Z","isCrossRepository":false}]));
    let report = stale();
    assert_eq!(
        kinds(&report),
        [("merged-in-review", "T-1"), ("started-stale", "T-2")],
        "{report:?}"
    );
    assert_eq!(detail(&report, "started-stale", "T-2")["pr"], "merged");
    // An open pull request is live work, whatever the clock says.
    pulls(json!([{"state":"OPEN","isCrossRepository":false}]));
    assert!(stale().findings.is_empty());
    // A probe gh refuses: each item names it with gh's words and stays
    // stale, its pull request unverified.
    fs::write(world.dir.path().join("gh.fail"), "").unwrap();
    let report = stale();
    for id in ["T-1", "T-2"] {
        let cause = detail(&report, "pr-probe-failed", id)["cause"].clone();
        assert!(
            cause
                .as_str()
                .unwrap_or_default()
                .contains("gh-stub: pr-list-unavailable"),
            "{report:?}"
        );
        assert_eq!(
            detail(&report, "started-stale", id)["pr"],
            "unverified",
            "{report:?}"
        );
    }
    fs::remove_file(world.dir.path().join("gh.fail")).unwrap();
    // A reply that is no JSON fails the probe; a fresh item stays fresh.
    fs::write(world.dir.path().join("pulls.json"), "not-json\n").unwrap();
    let report = reconcile::run(
        &world.settings(&[]),
        Some(999999),
        &[],
        None,
        Some(&gh),
        NOW,
    )
    .unwrap();
    assert_eq!(kinds(&report), [("pr-probe-failed", "T-1")], "{report:?}");
    // No gh at all.
    let report = world.run();
    assert!(kinds(&report).contains(&("pr-probe-failed", "T-1")));
    assert!(
        !detail(&report, "pr-probe-failed", "T-1")["cause"]
            .as_str()
            .unwrap_or_default()
            .is_empty()
    );
    assert!(kinds(&report).contains(&("started-stale", "T-1")));
}

/// Reconciliation compares the review and verification states by the names
/// the linear package's role mapping gives the team: in a team that renamed
/// them, its review state with a merged pull request reads merged-in-review
/// and its verification state is judged, while the default names are other
/// started states, fresh and judged as neither.
#[test]
fn renamed_review_and_verification_states_reconcile_through_the_providers_roles() {
    let proved = "## Done when\n- [x] proof\n  Evidence: tests";
    let world = World::new(vec![
        issue("T-1", "Awaiting Review", "started", "", None),
        issue("T-2", "Checking", "started", proved, None),
        issue("T-3", "In Review", "started", "", None),
        issue("T-4", "Verifying", "started", proved, None),
    ]);
    fs::write(
        world.dir.path().join("workflow-roles.env"),
        "LINEAR_TEAM=T\nLINEAR_STATE_REVIEW='Awaiting Review'\nLINEAR_STATE_VERIFYING=Checking\n",
    )
    .unwrap();
    let gh = world.dir.path().join("gh");
    support::write_executable(
        &gh,
        "#!/bin/sh\necho '[{\"state\":\"MERGED\",\"mergedAt\":\"2026-10-01T00:00:00Z\",\"isCrossRepository\":false}]'\n",
    );
    let report = reconcile::run(
        &world.settings(&[]),
        Some(999999),
        &[],
        None,
        Some(&gh),
        NOW,
    )
    .unwrap();
    assert_eq!(
        kinds(&report),
        [("merged-in-review", "T-1"), ("verifying-empty", "T-2")],
        "{report:?}"
    );
    assert_eq!(report.counts.items, 1);
}

fn release_item(id: &str) -> Value {
    issue(
        id,
        "Verifying",
        "started",
        "## Done when\n- [ ] Post-merge: health; Where: logs; Why after merge: release; Trigger: release owner/repo v*; Deadline: +72h",
        None,
    )
}

/// GitHub's `GET /repos/owner/repo/pulls/N` reply, the fields of it the
/// judge reads: a bundle's pull request on a branch no item names, whose
/// body closes the child `T-<N>` on an indented line.
fn rest_pull(number: u64, at: &str, oid: &str) -> Value {
    json!({"number":number, "state":"closed", "title":"merged work", "body":format!("## Completed Issues\n  - Closes T-{number} - child\n"), "merged":true, "merged_at":at, "merge_commit_sha":oid,
        "author_association":"NONE", "head":{"sha":"0000000000000000000000000000000000000000", "ref":"bundle", "repo":{"full_name":"owner/repo", "owner":{"login":"owner", "type":"User"}}}, "base":{"ref":"main","sha":"0123456789abcdef0123456789abcdef01234567"}, "user":null})
}

fn release(tag: &str, at: &str) -> Value {
    json!({"tag_name":tag, "published_at":at, "draft":false})
}

const OID: &str = "1111111111111111111111111111111111111111";

/// One release world, a checkout of `owner/repo`: its items, the files its
/// `gh` answers from (`closed-<page>.json`; `pull-<number>.json`;
/// `releases-<page>.json`; `compare-<tag>.json`; a missing file is a failed
/// call), the verb's answer
/// and the `gh` calls it made.
fn release_world(
    items: Vec<Value>,
    files: &[(&str, Value)],
) -> (orch_runtime::Result<reconcile::Report>, Vec<String>) {
    release_world_named(items, files, &[])
}

/// [`release_world`] with the merged pull requests a reader names.
fn release_world_named(
    items: Vec<Value>,
    files: &[(&str, Value)],
    merged: &[&str],
) -> (orch_runtime::Result<reconcile::Report>, Vec<String>) {
    let (report, calls, _) = release_world_logged(items, files, merged);
    (report, calls)
}

/// [`release_world_named`] with the tracker CLI's calls beside `gh`'s.
fn release_world_logged(
    items: Vec<Value>,
    files: &[(&str, Value)],
    merged: &[&str],
) -> (
    orch_runtime::Result<reconcile::Report>,
    Vec<String>,
    Vec<String>,
) {
    let world = World::new(items);
    world.checkout();
    let dir = world.dir.path();
    let gh = dir.join("gh");
    support::write_executable(
        &gh,
        "#!/bin/sh\nd=\"${0%/*}\"\nprintf '%s\\n' \"$*\" >>\"$d/gh.log\"\ncase \"$1 $2\" in\n'api repos/owner/repo/pulls?state=closed&sort=updated&direction=desc&per_page=100&page='*) f=\"$d/closed-${2##*page=}.json\" ;;\n'api repos/owner/repo/pulls/'*) f=\"$d/pull-${2##*/}.json\" ;;\n'api repos/owner/repo/releases?'*) f=\"$d/releases-${2##*page=}.json\" ;;\n'api repos/owner/repo/compare/'*) f=\"$d/compare-${2##*...}.json\" ;;\n*) exit 1 ;;\nesac\n[ -f \"$f\" ] || { echo 'gh-stub: HTTP 502' >&2; exit 1; }\ncat \"$f\"\n",
    );
    for (name, value) in files {
        fs::write(dir.join(name), value.to_string()).unwrap();
    }
    // The state directory a tracker write would stage its input in stands,
    // so a write the verb must never make would reach the tracker CLI.
    fs::create_dir(dir.join("state")).unwrap();
    let merged: Vec<String> = merged.iter().map(|m| (*m).to_owned()).collect();
    let report = reconcile::run(&world.settings(&[]), None, &merged, None, Some(&gh), NOW);
    let log = |name: &str| {
        fs::read_to_string(dir.join(name))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    };
    (report, log("gh.log"), log("linear.log"))
}

/// The reconciliation reads a due check through the releases page its
/// `Where:` names, as the watch reads it, and reports the reading in its
/// lines and counts; it completes nothing and comments on nothing.
#[test]
fn reconcile_items_reports_a_releases_reading_and_completes_nothing() {
    if !support::isolated_row("reconcile_items_reports_a_releases_reading_and_completes_nothing") {
        return;
    }
    let item = issue(
        "T-1",
        "Verifying",
        "started",
        "## Done when\n- [ ] Post-merge: release count >= 1 release; Where: https://github.com/owner/repo/releases; Why after merge: ships in a release; Deadline: +72h",
        None,
    );
    let line = |report: &reconcile::Report| {
        report
            .lines
            .iter()
            .find(|l| l.starts_with("verifying T-1 "))
            .cloned()
            .unwrap_or_default()
    };
    // (merged at, the releases, the reading, the counts met and missing)
    let rows = [
        (
            "2026-10-02T00:00:00Z",
            json!([release("v1", "2026-10-03T00:00:00Z")]),
            " read=met observed=1",
            (1, 0),
        ),
        ("2026-10-02T00:00:00Z", json!([]), " read=missing", (0, 1)),
        (
            "2026-09-30T00:00:00Z",
            json!([]),
            " read=failed observed=0",
            (0, 0),
        ),
    ];
    for (merged_at, releases, reading, counts) in rows {
        let (report, _, linear) = release_world_logged(
            vec![item.clone()],
            &[
                ("closed-1.json", json!([rest_pull(1, merged_at, OID)])),
                ("pull-1.json", rest_pull(1, merged_at, OID)),
                ("releases-1.json", releases),
                ("compare-v1.json", json!({"status":"ahead"})),
            ],
            &[],
        );
        let report = report.unwrap();
        assert!(line(&report).ends_with(reading), "{reading}: {report:?}");
        assert_eq!(
            (report.counts.met, report.counts.missing),
            counts,
            "{reading}"
        );
        assert!(
            !linear
                .iter()
                .any(|c| c.starts_with("issues complete") || c.starts_with("comments create")),
            "{reading}: {linear:?}"
        );
    }
}

/// The released release reads, each item's merge found in the closed pull list
/// in the checkout's repository (a bundle child's, closed on its parent's
/// indented line) and judged by the shared judge: the publication that
/// fires the box, the unfired box, a blocker, every page of the list, a
/// draft, a publication before the merge, a tag behind the merge commit,
/// one release history shared by every item, and each read that cannot
/// answer.
#[test]
fn release_merge_evidence_from_the_real_probe_reaches_the_shared_judge() {
    if !support::isolated_row("release_merge_evidence_from_the_real_probe_reaches_the_shared_judge")
    {
        return;
    }
    let rest = rest_pull(1, "2026-10-01T00:00:00Z", OID);
    let pulls = json!([rest]);
    let ahead = json!({"status":"ahead"});
    let line = |report: &reconcile::Report, id: &str| {
        report
            .lines
            .iter()
            .find(|l| l.starts_with(&format!("verifying {id} ")))
            .cloned()
            .unwrap_or_default()
    };
    // A publication after the merge fires the box: its deadline counts from
    // it. The merge is found in the checkout's closed pull list.
    let (report, calls) = release_world(
        vec![release_item("T-1")],
        &[
            ("closed-1.json", pulls.clone()),
            ("pull-1.json", rest.clone()),
            (
                "releases-1.json",
                json!([release("v1", "2026-10-02T00:00:00Z")]),
            ),
            ("compare-v1.json", ahead.clone()),
        ],
    );
    let report = report.unwrap();
    assert_eq!(
        (report.counts.items, report.counts.due),
        (1, 1),
        "{report:?}"
    );
    assert!(line(&report, "T-1").contains(
        "status=due deadline=2026-10-05T00:00:00Z merged=2026-10-01T00:00:00Z blocked_by=-"
    ));
    assert!(report.findings.is_empty(), "{report:?}");
    let closed = calls
        .iter()
        .filter(|c| c.starts_with("api repos/owner/repo/pulls?state=closed"))
        .count();
    assert_eq!(closed, 1, "{calls:?}");
    assert!(
        !calls
            .iter()
            .any(|c| c.starts_with("api search/") || c.starts_with("pr ")),
        "{calls:?}"
    );
    // No release yet: waiting with no deadline, never overdue, the merge kept.
    let (report, _) = release_world(
        vec![release_item("T-1")],
        &[
            ("closed-1.json", pulls.clone()),
            ("pull-1.json", rest.clone()),
            ("releases-1.json", json!([])),
        ],
    );
    let report = report.unwrap();
    assert_eq!(report.counts.waiting, 1, "{report:?}");
    assert!(line(&report, "T-1").contains("status=waiting deadline=- merged=2026-10-01T00:00:00Z"));
    assert!(report.findings.is_empty(), "{report:?}");
    // A fired box with an open blocker is blocked.
    let mut blocked = release_item("T-1");
    blocked["inverseRelations"]["nodes"] = json!([{"id":"r-1", "type":"blocks",
        "issue":{"id":"uuid-KEN-99", "identifier":"KEN-99", "title":"KEN-99",
            "state":{"name":"In Progress", "type":"started"}}}]);
    let (report, _) = release_world(
        vec![blocked],
        &[
            ("closed-1.json", pulls.clone()),
            ("pull-1.json", rest.clone()),
            (
                "releases-1.json",
                json!([release("v1", "2026-10-02T00:00:00Z")]),
            ),
            ("compare-v1.json", ahead.clone()),
        ],
    );
    let report = report.unwrap();
    assert_eq!(report.counts.blocked, 1, "{report:?}");
    assert!(line(&report, "T-1").contains(
        "status=blocked deadline=2026-10-05T00:00:00Z merged=2026-10-01T00:00:00Z blocked_by=KEN-99"
    ));
    // The relation rows know each blocker's state even outside this inventory.
    let mut mixed = release_item("T-1");
    mixed["description"] = json!(format!(
        "{}\n- [ ] Post-merge: Read the result of FLT-7; Where: logs; Why after merge: release; Trigger: 2026-10-01T12:00:00Z; Deadline: 2026-10-03T00:00:00Z",
        mixed["description"].as_str().unwrap()
    ));
    mixed["inverseRelations"]["nodes"] = json!([
        {"id":"r-1", "type":"blocks", "issue":{"identifier":"FLT-7",
            "id":"uuid-FLT-7", "title":"Fleet blocker",
            "team":{"id":"a0974269-23fc-4a3c-a1c1-5b64da7326cd"}, "state":{"name":"Verifying","type":"started"}}},
        {"id":"r-2", "type":"blocks", "issue":{"identifier":"T-2",
            "id":"uuid-T-2", "title":"Team blocker",
            "team":{"id":"7d1e4b2a-9c3f-4a68-b5e0-2f8c6d1a9e47"}, "state":{"name":"Verifying","type":"started"}}}
    ]);
    let (report, _) = release_world(
        vec![mixed],
        &[
            ("closed-1.json", pulls.clone()),
            ("pull-1.json", rest.clone()),
            (
                "releases-1.json",
                json!([release("v1", "2026-10-02T00:00:00Z")]),
            ),
            ("compare-v1.json", ahead.clone()),
        ],
    );
    let report = report.unwrap();
    assert_eq!(report.lines.len(), 2, "{report:?}");
    assert!(
        report.lines[0].starts_with("verifying T-1 box=1 ")
            && report.lines[0].contains(" status=due ")
            && report.lines[0].contains(" blocked_by=- "),
        "{report:?}"
    );
    assert!(
        report.lines[1].starts_with("verifying T-1 box=2 ")
            && report.lines[1].contains(" status=blocked ")
            && report.lines[1].contains(" blocked_by=FLT-7 "),
        "{report:?}"
    );
    // Every page is read; a match on the second page fires.
    let full: Vec<Value> = (0..100)
        .map(|n| release(&format!("build-{n}"), "2026-10-02T00:00:00Z"))
        .collect();
    let (report, calls) = release_world(
        vec![release_item("T-1")],
        &[
            ("closed-1.json", pulls.clone()),
            ("pull-1.json", rest.clone()),
            ("releases-1.json", json!(full)),
            (
                "releases-2.json",
                json!([release("v1", "2026-10-02T12:00:00Z")]),
            ),
            ("compare-v1.json", ahead.clone()),
        ],
    );
    assert!(line(&report.unwrap(), "T-1").contains("status=due deadline=2026-10-05T12:00:00Z"));
    assert_eq!(
        calls.iter().filter(|c| c.contains("/releases?")).count(),
        2,
        "{calls:?}"
    );
    // A draft never fires; a publication before the merge never fires; the
    // earliest publication after it does.
    let (report, _) = release_world(
        vec![release_item("T-1")],
        &[
            ("closed-1.json", pulls.clone()),
            ("pull-1.json", rest.clone()),
            (
                "releases-1.json",
                json!([
                    {"tag_name":"v9", "published_at":null, "draft":true},
                    release("v0", "2026-09-30T00:00:00Z"),
                    release("v3", "2026-10-03T00:00:00Z"),
                    release("v2", "2026-10-02T06:00:00Z"),
                ]),
            ),
            ("compare-v0.json", ahead.clone()),
            ("compare-v2.json", ahead.clone()),
            ("compare-v3.json", ahead.clone()),
            ("compare-v9.json", ahead.clone()),
        ],
    );
    assert!(line(&report.unwrap(), "T-1").contains("deadline=2026-10-05T06:00:00Z"));
    // A tag behind the merge commit is passed over.
    let (report, _) = release_world(
        vec![release_item("T-1")],
        &[
            ("closed-1.json", pulls.clone()),
            ("pull-1.json", rest.clone()),
            (
                "releases-1.json",
                json!([
                    release("v1", "2026-10-02T00:00:00Z"),
                    release("v2", "2026-10-02T12:00:00Z")
                ]),
            ),
            ("compare-v1.json", json!({"status":"behind"})),
            ("compare-v2.json", ahead.clone()),
        ],
    );
    assert!(line(&report.unwrap(), "T-1").contains("deadline=2026-10-05T12:00:00Z"));
    // Two items share one release history, each judged from its own merge.
    let (report, calls) = release_world(
        vec![release_item("T-1"), release_item("T-2")],
        &[
            (
                "closed-1.json",
                json!([
                    rest_pull(1, "2026-10-02T00:00:00Z", OID),
                    rest_pull(2, "2026-10-01T00:00:00Z", OID),
                ]),
            ),
            ("pull-1.json", rest_pull(1, "2026-10-02T00:00:00Z", OID)),
            ("pull-2.json", rest_pull(2, "2026-10-01T00:00:00Z", OID)),
            (
                "releases-1.json",
                json!([
                    release("v2", "2026-10-02T12:00:00Z"),
                    release("v1", "2026-10-01T12:00:00Z")
                ]),
            ),
            ("compare-v1.json", ahead.clone()),
            ("compare-v2.json", ahead.clone()),
        ],
    );
    let report = report.unwrap();
    assert!(
        line(&report, "T-1").contains("deadline=2026-10-05T12:00:00Z"),
        "{report:?}"
    );
    assert!(
        line(&report, "T-2").contains("deadline=2026-10-04T12:00:00Z"),
        "{report:?}"
    );
    assert_eq!(
        calls.iter().filter(|c| c.contains("/releases?")).count(),
        1,
        "{calls:?}"
    );
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.contains("/pulls?state=closed"))
            .count(),
        1,
        "{calls:?}"
    );
    // Each read that cannot answer refuses the verb, its item named.
    for (case, key, files) in [
        ("closed pull list", "verifying-merge-unread", vec![]),
        (
            "merge commit",
            "verifying-release-unread",
            vec![
                ("closed-1.json", pulls.clone()),
                ("pull-1.json", rest_pull(1, "2026-10-01T00:00:00Z", "abc")),
                (
                    "releases-1.json",
                    json!([release("v1", "2026-10-02T00:00:00Z")]),
                ),
                ("compare-v1.json", ahead.clone()),
            ],
        ),
        (
            "release page",
            "verifying-release-unread",
            vec![
                ("closed-1.json", pulls.clone()),
                ("pull-1.json", rest.clone()),
            ],
        ),
        (
            "release fields",
            "verifying-release-unread",
            vec![
                ("closed-1.json", pulls.clone()),
                ("pull-1.json", rest.clone()),
                (
                    "releases-1.json",
                    json!([{"tag_name":"v1", "published_at":"2026-10-02T00:00:00Z"}]),
                ),
            ],
        ),
        (
            "comparison",
            "verifying-release-unread",
            vec![
                ("closed-1.json", pulls.clone()),
                ("pull-1.json", rest.clone()),
                (
                    "releases-1.json",
                    json!([release("v1", "2026-10-02T00:00:00Z")]),
                ),
            ],
        ),
        (
            "comparison status",
            "verifying-release-unread",
            vec![
                ("closed-1.json", pulls.clone()),
                ("pull-1.json", rest.clone()),
                (
                    "releases-1.json",
                    json!([release("v1", "2026-10-02T00:00:00Z")]),
                ),
                ("compare-v1.json", json!({"status":"unknown"})),
            ],
        ),
    ] {
        let (report, _) = release_world(vec![release_item("T-1")], &files);
        let err = report.expect_err(case);
        assert_eq!(err.key(), key, "{case}");
        assert!(
            err.fields().iter().any(|(k, v)| k == "issue" && v == "T-1"),
            "{case}"
        );
    }
    // A pull request the reader names directly need not mention the item.
    // The boxes count from the latest named merge without reading the list.
    let releases = (
        "releases-1.json",
        json!([release("v1", "2026-10-02T00:00:00Z")]),
    );
    let (report, calls) = release_world_named(
        vec![release_item("T-1")],
        &[
            ("pull-7.json", rest_pull(7, "2026-09-30T00:00:00Z", OID)),
            ("pull-8.json", rest_pull(8, "2026-10-01T00:00:00Z", OID)),
            releases.clone(),
            ("compare-v1.json", ahead.clone()),
        ],
        &["T-1=owner/repo#7", "T-1=owner/repo#8"],
    );
    let report = report.unwrap();
    assert!(
        line(&report, "T-1").contains(
            "status=due deadline=2026-10-05T00:00:00Z merged=2026-10-01T00:00:00Z blocked_by=-"
        ),
        "{report:?}"
    );
    assert!(report.findings.is_empty(), "{report:?}");
    assert!(
        !calls.iter().any(|c| c.contains("/pulls?state=closed")),
        "{calls:?}"
    );
    // A named pull request whose read fails refuses, its item named.
    let (report, _) = release_world_named(
        vec![release_item("T-1")],
        &[("closed-1.json", pulls.clone())],
        &["T-1=owner/repo#9"],
    );
    let err = report.unwrap_err();
    assert_eq!(err.key(), "verifying-merge-unread");
    assert!(err.fields().iter().any(|(k, v)| k == "issue" && v == "T-1"));
    // A value that names no item and pull request, and an item the
    // inventory judges no box of, refuse before any GitHub read.
    let mut started = release_item("T-2");
    started["state"] = json!({"name":"In Progress","type":"started"});
    for (merged, key, field) in [
        ("T-1=owner/repo", "merged-invalid", "T-1=owner/repo"),
        ("T-1=owner#7", "merged-invalid", "T-1=owner#7"),
        ("=owner/repo#7", "merged-invalid", "=owner/repo#7"),
        ("T-1=owner/repo#0", "merged-invalid", "T-1=owner/repo#0"),
        // Names GitHub never issues: a login holds no underscore, and a
        // repository's name is never dots alone.
        ("T-1=own_er/repo#7", "merged-invalid", "T-1=own_er/repo#7"),
        ("T-1=owner/..#7", "merged-invalid", "T-1=owner/..#7"),
        ("T-9=owner/repo#7", "merged-unjudged", "T-9"),
        ("T-2=owner/repo#7", "merged-unjudged", "T-2"),
    ] {
        let (report, calls) = release_world_named(
            vec![release_item("T-1"), started.clone()],
            &[("closed-1.json", pulls.clone())],
            &[merged],
        );
        let err = report.expect_err(merged);
        assert_eq!(err.key(), key, "{merged}");
        assert_eq!(err.fields()[0].1, field, "{merged}");
        assert!(calls.is_empty(), "{merged}: {calls:?}");
    }
    // The verb's flag reaches the judge.
    let world = World::new(vec![release_item("T-1")]);
    let out = world.cli(&["reconcile-items", "--merged", "T-1=owner/repo#0"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["refusal"]["key"],
        "merged-invalid"
    );
}

#[test]
fn completed_checklists_from_the_real_completion_owner_leave_no_findings() {
    let world = World::new(vec![
        issue(
            "T-1",
            "In Review",
            "started",
            "## Done when\n- [ ] branch proof\n- [ ] second proof",
            None,
        ),
        issue(
            "T-2",
            "In Review",
            "started",
            "## Done when\n- [x] branch proof\n  Evidence: branch tests\n- [ ] Post-merge: health; Where: logs; Why after merge: deployment; Deadline: 2026-10-02T00:00:00Z",
            None,
        ),
    ]);
    let proof = world.dir.path().join("proof.txt");
    fs::write(&proof, "1: branch tests passed\n2: deployment log read\n").unwrap();
    for (id, extra) in [
        ("T-1", vec![]),
        ("T-2", vec!["--post-merge-at", "2026-10-01T00:00:00Z"]),
    ] {
        let out = support::program(world.dir.path().join("linear"))
            .current_dir(world.dir.path())
            .args([
                "issues",
                "complete",
                id,
                "--done-when-met",
                "all",
                "--evidence-file",
            ])
            .arg(&proof)
            .args(extra)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{id}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let report = world.run();
    assert!(report.findings.is_empty(), "{report:?}");
    assert!(report.lines.is_empty());
    let stored: Value =
        serde_json::from_str(&fs::read_to_string(world.dir.path().join("issues.json")).unwrap())
            .unwrap();
    for row in stored["issues"]["nodes"].as_array().unwrap() {
        assert_eq!(row["state"]["type"], "completed");
        assert!(!row["description"].as_str().unwrap().contains("- [ ]"));
    }
}

#[test]
fn a_missing_merge_stays_a_finding_but_a_failed_verification_read_refuses() {
    if !support::isolated_row(
        "a_missing_merge_stays_a_finding_but_a_failed_verification_read_refuses",
    ) {
        return;
    }
    let world = World::new(vec![issue(
        "T-1",
        "Verifying",
        "started",
        "## Done when\n- [ ] Post-merge: health; Where: logs; Why after merge: deployment; Deadline: +24h",
        None,
    )]);
    world.checkout();
    let gh = world.dir.path().join("gh");
    support::write_executable(&gh, "#!/bin/sh\nprintf '[]\\n'\n");
    let report = reconcile::run(&world.settings(&[]), None, &[], None, Some(&gh), NOW).unwrap();
    assert!(kinds(&report).contains(&("verifying-merge-unread", "T-1")));
    assert!(report.lines.is_empty());
    let err = reconcile::run(
        &world.settings(&[]),
        None,
        &[],
        None,
        Some(&world.dir.path().join("missing-gh")),
        NOW,
    )
    .unwrap_err();
    assert_eq!(err.key(), "verifying-merge-unread");
    assert!(
        err.fields().iter().any(|(k, v)| k == "issue" && v == "T-1"),
        "{:?}",
        err.fields()
    );
}

#[test]
fn future_tracker_updates_never_become_stale_at_a_zero_hour_threshold() {
    let mut future = issue("T-FUTURE", "In Progress", "started", "", None);
    future["updatedAt"] = json!(agent_runtime::clock::iso_utc(NOW + 1800));
    let world = World::new(vec![future]);
    let report = reconcile::run(
        &world.settings(&[]),
        Some(0),
        &[],
        None,
        Some(&world.dir.path().join("missing-gh")),
        NOW,
    )
    .unwrap();
    assert!(report.findings.is_empty(), "{report:?}");
}

#[test]
fn a_stale_started_container_keeps_its_started_findings_beside_container_parked() {
    let world = World::new(vec![
        issue("T-1", "In Progress", "started", "", None),
        issue("T-2", "Done", "completed", "", Some("T-1")),
    ]);
    let gh = world.dir.path().join("gh");
    support::write_executable(&gh, "#!/bin/sh\nprintf '[]\\n'\n");
    let report = reconcile::run(&world.settings(&[]), None, &[], None, Some(&gh), NOW).unwrap();
    assert_eq!(
        kinds(&report),
        [
            ("container-parked", "T-1"),
            ("started-stale", "T-1"),
            ("verifying-empty", "T-1")
        ],
        "{report:?}"
    );
    let stale = &report.findings[1].detail;
    assert_eq!(stale["age_hours"], 72);
    assert_eq!(stale["pr"], "absent");
}

#[test]
fn a_checklist_the_parser_could_not_read_refuses_the_verb() {
    let world = World::new(vec![issue(
        "T-1",
        "Verifying",
        "started",
        "## Done when\n- [x] proof\n  Evidence: tests",
        None,
    )]);
    let out = world.cli(&["reconcile-items"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The real parser over a failing dependency: no checklist was read.
    let failing = world.dir.path().join("parser-path");
    fs::create_dir(&failing).unwrap();
    support::write_executable(&failing.join("jq"), "#!/bin/sh\nexit 127\n");
    let out = world.cli(&["reconcile-items"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["refusal"]["key"], "verifying-checklist-unread");
}

const WATCH_INVALID: &str = "The Verifying item has invalid post-merge metadata or an open branch-provable box. Correct its checklist before verification.";

fn verification_passes() {
    use agent_runtime::clock::{Clock, SystemClock};
    use orch_runtime::schedule::Duty;
    use orch_runtime::watch::tracker::{Latest, TrackerInventory, VerifyingItem};
    use orch_runtime::watch::{Baseline, Change, Event, Tick, verifying};
    let world = World::new(vec![]);
    let item = |id: &str, description: &str| VerifyingItem {
        id: id.to_owned(),
        created_at: "2026-09-01T00:00:00Z".to_owned(),
        description: description.to_owned(),
        priority: "-".to_owned(),
        container: false,
        blocked_by_open: Vec::new(),
    };
    let shared = std::sync::Arc::new(std::sync::Mutex::new(Latest {
        tracker: Some(TrackerInventory {
            verifying: vec![item("T-1", "## Done when\n- [x] proof\n  Evidence: tests")],
            ..TrackerInventory::default()
        }),
        ..Latest::default()
    }));
    let context = |settings| verifying::Context {
        settings,
        gh: world.dir.path().join("gh-missing"),
        shared: shared.clone(),
        lines: verifying::Lines::default(),
    };
    let mut duty = verifying::body(context(world.settings(&[])));
    let row = |identity: &str, value: &str| Change::Set {
        kind: verifying::DEADLINE_ROW.to_owned(),
        identity: identity.to_owned(),
        value: value.to_owned(),
    };
    let mut baseline = Baseline::default();
    baseline.apply(row("T-1", "boxes=0"));
    let clock = SystemClock;
    let pass = |duty: &mut orch_runtime::watch::Body<'_>, baseline: &Baseline| {
        duty(&Tick {
            duty: Duty::Verification,
            now: clock.now(),
            wall: NOW,
            baseline,
            clock: &clock,
        })
    };
    // Read whole, the item's row stands as it is.
    let first = pass(&mut duty, &baseline).unwrap();
    assert!(first.changes.is_empty(), "{:?}", first.changes);
    let failing = world.dir.path().join("parser-path");
    fs::create_dir(&failing).unwrap();
    support::write_executable(&failing.join("jq"), "#!/bin/sh\nexit 127\n");
    assert_eq!(
        pass(&mut duty, &baseline).unwrap().changes,
        [Change::Clear {
            kind: verifying::DEADLINE_ROW.to_owned(),
            identity: "T-1".to_owned(),
        }]
    );
    fs::remove_dir_all(&failing).unwrap();
    // An invalid item, then a due one, then one whose merge is unread with
    // a row from an earlier pass: the due item is judged and its row
    // written, the unread one keeps its row.
    shared.lock().unwrap().tracker.as_mut().unwrap().verifying = vec![
        item("T-0", "## Done when\n- [ ] Post-merge: malformed"),
        item(
            "T-1",
            "## Done when\n- [ ] Post-merge: health; Where: logs; Why after merge: deployment; Deadline: 2026-10-02T00:00:00Z",
        ),
        item(
            "T-2",
            "## Done when\n- [ ] Post-merge: health; Where: logs; Why after merge: deployment; Deadline: +24h",
        ),
    ];
    baseline.apply(row(
        "T-2",
        "box=1 trigger=\"merge\" status=due deadline=2026-10-03T00:00:00Z",
    ));
    let produced = pass(&mut duty, &baseline).unwrap();
    assert!(
        produced
            .events
            .iter()
            .any(|e| matches!(e, Event::VerifyingDeadline { id, .. } if id == "T-1")),
        "{:?}",
        produced.events
    );
    // The invalid item keeps no deadline: its row holds `invalid` alone, so
    // the duty names it once.
    assert!(
        produced.changes.contains(&row("T-0", "invalid")),
        "{:?}",
        produced.changes
    );
    let touched: Vec<&Change> = produced
        .changes
        .iter()
        .filter(|c| **c != row("T-0", "invalid"))
        .filter(|c| match c {
            Change::Set { identity, .. } | Change::Clear { identity, .. } => identity != "T-1",
            _ => true,
        })
        .collect();
    assert!(touched.is_empty(), "{touched:?}");
    assert!(
        produced
            .changes
            .iter()
            .any(|c| matches!(c, Change::Set { identity, .. } if identity == "T-1")),
        "{:?}",
        produced.changes
    );
    // No parser to run.
    let mut missing = verifying::body(context(
        world.settings(&[("OVERSEE_WATCH_TRACKER", "/nonexistent/linear")]),
    ));
    let err = pass(&mut missing, &baseline).unwrap_err();
    assert_eq!(err.key(), "missing-linear", "{err:?}");
}

#[test]
fn the_watch_reads_a_checklist_the_parser_could_not_read_as_invalid_and_keeps_no_deadline() {
    const ROW: &str =
        "the_watch_reads_a_checklist_the_parser_could_not_read_as_invalid_and_keeps_no_deadline";
    if std::env::var_os("VERIFICATION_CHILD").is_some() {
        verification_passes();
        return;
    }
    // The duty says the invalid item on this process's stderr: the passes
    // run in a child whose stderr the row reads.
    let out = support::program(std::env::current_exe().unwrap())
        .args(["--exact", ROW, "--nocapture"])
        .env("VERIFICATION_CHILD", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "{stdout}{stderr}"
    );
    let said = |words: &str| format!("verifying-invalid issue={words}");
    // A reader of the watch's stderr file keys on each line's first word.
    assert!(
        stderr
            .lines()
            .filter(|l| l.contains("verifying-invalid issue="))
            .all(|l| l.starts_with("verifying-invalid issue=")),
        "{stderr}"
    );
    assert_eq!(
        stderr
            .matches(&said(&format!(
                "T-1\n{WATCH_INVALID}\ndone-when parse exit="
            )))
            .count(),
        1,
        "{stderr}"
    );
    assert!(
        stderr.contains(&said(&format!(
            "T-0\n{WATCH_INVALID}\nverifying-invalid issue=T-0\n{{"
        ))),
        "{stderr}"
    );
    assert!(stderr.contains("\"box\":1"), "{stderr}");
    assert!(
        stderr.contains(&said(&format!(
            "T-2\n{WATCH_INVALID}\nverifying-merge-unread issue=T-2\n"
        ))),
        "{stderr}"
    );
}

#[test]
fn close_leaves_approved_shared_boxes_open_and_completes_ordinary_items() {
    use orch_runtime::ops::boxes::{Cause, Completion, HEADING, Merged, complete};
    use orch_runtime::state;
    use support::write_executable;

    if !support::isolated_row(
        "close_leaves_approved_shared_boxes_open_and_completes_ordinary_items",
    ) {
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut settings = settings::load(
        &agent_runtime::settings::Roots {
            project: root.into(),
            common: root.into(),
        },
        &[],
        &settings::Flags {
            state_dir: Some(root.into()),
            private_env: false,
        },
    )
    .unwrap();
    let linear = root.join("linear");
    settings.reads.tracker_cli = linear.clone();
    write_executable(
        &linear,
        r###"#!/bin/sh
case "$1 $2" in
  'graphql --query') printf '%s\n' '{"issue":{"description":"## Done when\n- [ ] Branch proof","state":{"name":"In Progress","type":"started"}}}' ;;
  'issues get') printf '%s\n' '{"description":"## Done when\n- [ ] Mirror proof"}' ;;
  'issues description-history') printf '%s\n' '{"issue":{"createdAt":"2026-09-20T00:00:00Z","description":"## Done when\n- [ ] Branch proof","history":{"nodes":[],"pageInfo":{"hasNextPage":false,"endCursor":null}}}}' ;;
  'done-when parse') printf '%s\n' '{"description":"","ticked":0,"errors":[],"boxes":[{"number":1,"checked":false,"post_merge":false,"text":"Branch proof"}],"unmet_branch_boxes":[1],"missing_evidence_boxes":[]}' ;;
  'issues complete')
    trail="${0%/*}/writes"
    printf '%s\n' "$3" >> "$trail"
    shift 3
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --evidence-file) cat "$2" >> "$trail"; exit $? ;;
      esac
      shift
    done
    exit 3 ;;
  *) exit 2 ;;
esac
"###,
    );
    let gh = root.join("gh");
    let digest = "a".repeat(64);
    let binding = json!({
        "uuid": "mirror", "ask": "ask", "answer": "answer", "digest": digest
    });
    let pull = |number, body| {
        json!({
            "number": number, "state": "closed", "title": "Delivery", "body": body,
            "created_at": "2026-09-30T00:00:00Z", "merged_at": "2026-10-01T00:00:00Z",
            "merge_commit_sha": null,
            "author_association": "OWNER", "user": null,
            "head": {"ref": "ken-1", "sha": "0", "repo": null},
            "base": {"ref": "main", "sha": "0"}
        })
    };
    fs::write(
        root.join("pull-1"),
        pull(
            1,
            format!("Approved Triage checklist: {binding}\n\n{HEADING}\n1: carrier proof"),
        )
        .to_string(),
    )
    .unwrap();
    fs::write(
        root.join("pull-2"),
        pull(2, format!("{HEADING}\n1: standalone proof")).to_string(),
    )
    .unwrap();
    write_executable(
        &gh,
        r#"#!/bin/sh
case "$2" in
  repos/owner/repo/pulls/1|repos/owner/repo/pulls/2) cat "${0%/*}/pull-${2##*/}" ;;
  *) exit 2 ;;
esac
"#,
    );
    let fleet = state::item_path(root, state::FLEET_KEY);
    let mut doc = json!({
        "lanes": [{
            "item": "KEN-1", "status": "running", "cycle": {"repo": "owner/repo", "pr": 1},
            "carried": [{"item": "KEN-2", "at": "2026-09-30T00:00:00Z"}]
        }, {
            "item": "KEN-3", "status": "running", "cycle": {"repo": "owner/repo", "pr": 2}
        }],
        "triage_decisions": {"KEN-2": {"phase": "verified", "uuid": "mirror", "launch": {
            "kind": "approved", "ask": "ask", "answer": "answer",
            "body": "## Done when\n- [ ] Mirror proof", "repo": "owner/repo", "number": 42,
            "verification": {"actor": "fleet-app", "kind": "bot", "digest": digest}
        }}}
    });
    fs::write(&fleet, doc.to_string()).unwrap();
    let close = |item, pr| {
        complete(
            &settings,
            &gh,
            item,
            &Merged {
                repo: "owner/repo",
                pr,
                explicit: false,
            },
            Cause::SandboxGone,
            false,
        )
    };
    let writes = root.join("writes");
    assert!(matches!(close("KEN-1", 1), Completion::Settled(Some(_))));
    assert!(matches!(close("KEN-3", 2), Completion::Settled(Some(_))));
    let written = fs::read_to_string(&writes).unwrap();
    let rows: Vec<_> = written.lines().collect();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0], "KEN-1");
    assert!(rows[1].starts_with("1: carrier proof"));
    assert_eq!(rows[2], "KEN-3");
    assert!(rows[3].starts_with("1: standalone proof"));

    let shared = doc["lanes"][0].clone();
    let standalone = doc["lanes"][1].clone();
    for membership in [Some(("KEN-1", "KEN-2")), Some(("KEN-2", "KEN-1")), None] {
        doc["lanes"] = if let Some((carrier, carried)) = membership {
            let mut lane = shared.clone();
            lane["item"] = json!(carrier);
            lane["carried"][0]["item"] = json!(carried);
            json!([lane, standalone])
        } else {
            json!([standalone])
        };
        for later in [false, true] {
            if later {
                // Read-only admission leaves this singleton outside the carrier.
                doc["lanes"].as_array_mut().unwrap().push(json!({
                    "item": "KEN-2", "status": "running", "read_only": true
                }));
            }
            fs::write(&fleet, doc.to_string()).unwrap();
            let result = close("KEN-2", 1);
            assert_eq!(
                fs::read_to_string(&writes).unwrap(),
                written,
                "{membership:?}, later read-only lane: {later}, {result:?}"
            );
            assert!(matches!(
                result,
                Completion::Unsettled { note, may_have_written: false, .. }
                    if note.split_whitespace().any(|word| word == "cause=approved-shared-pr-manual-completion")
            ));
        }
    }

    let began = "2026-09-29T00:00:00Z";
    let phase = json!({"bound": "phase", "at": agent_runtime::clock::epoch_secs(began).unwrap()});
    let lane = json!({"item": "KEN-2", "status": "running", "phase_since": began});
    let intent = json!({
        "id": "close-resources:KEN-2:held", "target": "KEN-2", "op": "close-resources",
        "created_at": began, "outcome": "unconfirmed", "close": {"ground": "exited"},
        "close_attempt": {"keys": {}, "status": "running", "phase_since": began,
            "authorization": {"basis": "independent"}, "stop_host": false},
        "held_delivery": {"proof": {"key": {"repo": "owner/repo", "kind": "pr", "pr": 1},
            "phase": phase, "named": true}, "joins": []}
    });
    for case in [
        "recovered shared",
        "recorded shared",
        "stale attempt",
        "bound solo",
    ] {
        doc["lanes"] = json!([lane]);
        doc["intents"] = json!([intent]);
        match case {
            "recovered shared" => {
                doc["lanes"][0]["carried"] = json!([{"item": "KEN-1", "at": began}]);
            }
            "recorded shared" => {
                doc["intents"][0]["held_delivery"]["joins"] = json!([["KEN-1", phase["at"]]]);
            }
            "stale attempt" => {
                doc["lanes"][0]["session_id"] = json!("replacement");
                doc["lanes"][0]["pending_pr"] = json!({"repo": "owner/repo", "pr": 1});
            }
            _ => {}
        }
        fs::write(&fleet, doc.to_string()).unwrap();
        let result = close("KEN-2", 1);
        if case == "bound solo" {
            assert!(matches!(result, Completion::Settled(Some(_))), "{result:?}");
            assert!(fs::read_to_string(&writes).unwrap().contains("KEN-2\n"));
        } else {
            assert_eq!(
                fs::read_to_string(&writes).unwrap(),
                written,
                "{case}: {result:?}"
            );
            assert!(
                matches!(
                    result,
                    Completion::Unsettled { note, may_have_written: false, .. }
                        if note.split_whitespace().any(|word| word == "cause=approved-shared-pr-manual-completion")
                ),
                "{case}"
            );
        }
    }
}

#[test]
fn shared_mirror_close_retry_accepts_manual_completion_without_a_tracker_write() {
    use orch_runtime::ops::boxes::{Cause, Completion, Merged, complete};
    use orch_runtime::state;
    use support::write_executable;

    if !support::isolated_row(
        "shared_mirror_close_retry_accepts_manual_completion_without_a_tracker_write",
    ) {
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut settings = settings::load(
        &Roots {
            project: root.into(),
            common: root.into(),
        },
        &[],
        &Flags {
            state_dir: Some(root.into()),
            private_env: false,
        },
    )
    .unwrap();
    let linear = root.join("linear");
    settings.reads.tracker_cli = linear.clone();
    write_executable(
        &linear,
        r#"#!/bin/sh
root="${0%/*}"
case "$1 $2" in
  'graphql --query') cat "$root/item" ;;
  'issues get')
    [ "$3" = KEN-2 ] && [ "$4" = --approved-triage-file ] && [ -s "$5" ] || exit 2
    if [ -f "$root/unread" ]; then
      printf 'approved-triage-proof-conflict\n' >&2
      exit 1
    fi
    cat "$root/checklist" ;;
  *) printf '%s\n' "$*" >> "$root/unexpected"; exit 2 ;;
esac
"#,
    );
    let approved_body = "## Done when\n- [ ] Mirror proof";
    let effective = |description, completion_state| {
        fs::write(
            root.join("checklist"),
            json!({"description": description, "completion_state": completion_state,
                   "merged_at": "2026-10-01T00:00:00Z"})
            .to_string(),
        )
        .unwrap();
    };
    let set_state = |name, kind| {
        fs::write(
            root.join("item"),
            json!({"issue": {"description": "Synced GitHub description",
                             "state": {"name": name, "type": kind}}})
            .to_string(),
        )
        .unwrap();
    };
    fs::write(
        state::item_path(root, state::FLEET_KEY),
        json!({
            "lanes": [{"item": "KEN-1", "status": "running",
                "cycle": {"repo": "owner/repo", "pr": 1},
                "carried": [{"item": "KEN-2", "at": "2026-09-30T00:00:00Z"}]}],
            "triage_decisions": {"KEN-2": {"phase": "verified", "uuid": "mirror", "launch": {
                "kind": "approved", "ask": "ask", "answer": "answer", "body": approved_body,
                "repo": "owner/repo", "number": 42,
                "verification": {"actor": "fleet-app", "kind": "bot", "digest": "a".repeat(64)}
            }}}
        })
        .to_string(),
    )
    .unwrap();
    let merged = Merged {
        repo: "owner/repo",
        pr: 1,
        explicit: true,
    };
    let close = |done| {
        complete(
            &settings,
            &root.join("gh-never-read"),
            "KEN-2",
            &merged,
            Cause::SandboxGone,
            done,
        )
    };
    set_state("In Progress", "started");
    effective(approved_body, None);
    let open = close(false);
    fs::write(root.join("unread"), "").unwrap();
    let unread = close(false);
    fs::remove_file(root.join("unread")).unwrap();
    set_state("Done", "completed");
    effective(
        "## Done when\n- [x] Mirror proof\n  Evidence: Manual verification",
        Some("Done"),
    );
    assert_eq!(close(true), Completion::Settled(None));
    for (result, reason) in [
        (open, "approved-shared-pr-manual-completion"),
        (unread, "approved-triage-proof-conflict"),
    ] {
        assert!(matches!(
            result,
            Completion::Unsettled { note, may_have_written: false, .. }
                if note.split_whitespace().any(|word| word.strip_prefix("cause=") == Some(reason))
        ));
    }
    assert!(!root.join("unexpected").exists());
}

#[test]
fn team_reconciliation_keeps_ordinary_results_around_a_shared_mirror() {
    use agent_runtime::clock::{self, Clock, SystemClock};
    use orch_runtime::schedule::Duty;
    use orch_runtime::watch::tracker::{Latest, TrackerInventory, VerifyingItem};
    use orch_runtime::watch::{Baseline, Tick, github, verifying};
    use orch_runtime::{state, watch};
    use std::sync::{Arc, Mutex};
    use support::write_executable;

    if !support::isolated_row("team_reconciliation_keeps_ordinary_results_around_a_shared_mirror") {
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut settings = settings::load(
        &agent_runtime::settings::Roots {
            project: root.into(),
            common: root.into(),
        },
        &[],
        &settings::Flags {
            state_dir: Some(root.into()),
            private_env: false,
        },
    )
    .unwrap();
    let linear = root.join("linear");
    settings.reads.tracker_cli = linear.clone();
    let stamp = "2026-09-30T00:00:00Z";
    let items = ["KEN-1", "KEN-2", "KEN-3"].map(|id| {
        json!({
            "id": id, "title": id, "description": "## Done when\n- [ ] Post-merge: Read results",
            "state": "Verifying", "state_type": "started", "updated_at": stamp,
            "created_at": stamp, "parent_id": "", "in_pr_bundle": false, "blocked_by_open": []
        })
    });
    fs::write(root.join("issues"), json!(items).to_string()).unwrap();
    write_executable(
        &linear,
        r###"#!/bin/sh
case "$1 $2" in
  'issues list') cat "${0%/*}/issues" ;;
  'workflow-roles ') printf '%s\n' '{"states":{"active":"In Progress","review":"In Review","verifying":"Verifying","canceled":"Canceled"},"labels":{"blocked":"blocked"}}' ;;
  'issues get') printf '%s\n' '{"description":"## Done when\n- [ ] Post-merge: Read results"}' ;;
  'done-when parse') printf '%s\n' '{"description":"","ticked":0,"errors":[],"boxes":[{"number":1,"checked":false,"post_merge":true,"text":"Read results","trigger_kind":"merge","deadline_hours":24,"where":"https://github.com/owner/repo/actions/runs/1/job/2","numeric":{"comparator":"<=","value":5,"unit":"s"}}],"unmet_branch_boxes":[],"missing_evidence_boxes":[]}' ;;
  'issues complete')
    printf '%s\n' "$3" >> "${0%/*}/attempts"
    [ "$4" = --approved-triage-file ] && [ -s "$5" ] || exit 2
    printf '%s\n' "$3" >> "${0%/*}/writes" ;;
  *) exit 2 ;;
esac
"###,
    );
    let gh = root.join("gh");
    write_executable(
        &gh,
        r#"#!/bin/sh
case "$2" in
  repos/owner/repo/pulls/1|repos/owner/repo/pulls/2) ;;
  repos/owner/repo/actions/jobs/2)
    printf '%s\n' '{"id":2,"run_id":1,"name":"check","head_sha":"0","check_run_url":"https://api.github.com/repos/owner/repo/check-runs/2","status":"completed","conclusion":"success","started_at":"2026-10-01T00:00:00Z","completed_at":"2026-10-01T00:00:01Z"}'
    exit 0 ;;
  *) exit 2 ;;
esac
printf '{"number":%s,"state":"closed","title":"Delivery","body":null,"merged_at":"2026-10-01T00:00:00Z","merge_commit_sha":null,"author_association":"OWNER","user":null,"head":{"ref":"ken-1","sha":"0","repo":null},"base":{"ref":"main","sha":"0"}}\n' "${2##*/}"
"#,
    );
    let fleet = state::item_path(root, state::FLEET_KEY);
    let mut doc = json!({
        "lanes": [{
            "item": "KEN-1", "status": "done", "cycle": {"repo": "owner/repo", "pr": 1},
            "carried": [{"item": "KEN-2", "at": stamp}]
        }],
        "triage_decisions": {"KEN-2": {"phase": "verified", "uuid": "mirror", "launch": {
            "kind": "approved", "ask": "ask", "answer": "answer",
            "body": items[1]["description"], "repo": "owner/repo", "number": 42,
            "verification": {"actor": "fleet-app", "kind": "bot", "digest": "a".repeat(64)}
        }}}
    });
    let merges = [
        "KEN-1=owner/repo#1",
        "KEN-2=owner/repo#1",
        "KEN-3=owner/repo#2",
    ]
    .map(str::to_owned);
    let now = clock::epoch_secs("2026-10-01T01:00:00Z").unwrap();
    let hold = "verifying KEN-2 cause=approved-shared-pr-manual-completion";
    fs::write(&fleet, doc.to_string()).unwrap();
    let report = reconcile::run(&settings, Some(24), &merges, None, Some(&gh), now).unwrap();
    assert_eq!(report.counts.items, 3);
    assert_eq!(report.counts.due, 2);
    assert_eq!(report.lines.len(), 3);
    assert!(report.lines[0].starts_with("verifying KEN-1 box=1 "));
    assert_eq!(report.lines[1], hold);
    assert!(report.lines[2].starts_with("verifying KEN-3 box=1 "));

    let mirror = VerifyingItem {
        id: "KEN-2".to_owned(),
        created_at: stamp.to_owned(),
        description: items[1]["description"].as_str().unwrap().to_owned(),
        priority: "-".to_owned(),
        container: false,
        blocked_by_open: Vec::new(),
    };
    let shared = Arc::new(Mutex::new(Latest {
        tracker: Some(TrackerInventory {
            verifying: vec![mirror],
            ..TrackerInventory::default()
        }),
        github: Some(github::Inventory {
            merged: [("KEN-2".to_owned(), vec!["owner/repo#1".to_owned()])].into(),
            ..github::Inventory::default()
        }),
        ..Latest::default()
    }));
    let lines = verifying::Lines::default();
    let mut duty = verifying::body(verifying::Context {
        settings,
        gh,
        shared: shared.clone(),
        lines: lines.clone(),
    });
    let clock = SystemClock;
    let pass = |duty: &mut watch::Body<'_>, baseline: &Baseline| {
        duty(&Tick {
            duty: Duty::Verification,
            now: clock.now(),
            wall: now,
            baseline,
            clock: &clock,
        })
        .unwrap()
    };
    // A met box would arm a tracker write on the first pass and write on the second.
    let run_twice = |duty: &mut watch::Body<'_>| {
        let mut baseline = Baseline::default();
        for change in pass(duty, &baseline).changes {
            baseline.apply(change);
        }
        pass(duty, &baseline);
    };
    doc["lanes"].as_array_mut().unwrap().push(json!({
        "item": "KEN-2", "status": "running", "read_only": true
    }));
    fs::write(&fleet, doc.to_string()).unwrap();
    let attempts = root.join("attempts");
    let writes = root.join("writes");
    run_twice(&mut duty);
    assert!(!attempts.exists());
    assert_eq!(*lines.lock().unwrap(), [hold]);

    shared
        .lock()
        .unwrap()
        .github
        .as_mut()
        .unwrap()
        .merged
        .insert("KEN-2".to_owned(), vec!["owner/repo#2".to_owned()]);
    let merged = "2026-10-01T00:00:00Z";
    let phase = json!({"bound": "phase", "at": clock::epoch_secs(stamp).unwrap()});
    let carrier = json!({"item": "KEN-2", "status": "done", "phase_since": stamp,
        "cycle": {"repo": "owner/repo", "pr": 2, "delivery_phase": phase, "stamps": {"merged": merged}}});
    let saved = json!({"kind": "cycle", "item": "KEN-2", "at": merged, "delivery": {
        "key": {"repo": "owner/repo", "kind": "pr", "pr": 2}, "phase": phase,
        "merged_at": clock::epoch_secs(merged).unwrap(), "carried_items": []}});
    for case in [
        "recovered shared",
        "recorded shared",
        "archived only",
        "recorded solo",
    ] {
        doc["lanes"] = json!([carrier]);
        doc["fleet_log"] = json!([saved]);
        match case {
            "recovered shared" => {
                doc["lanes"][0]["carried"] = json!([{"item": "KEN-1", "at": stamp}])
            }
            "recorded shared" => {
                doc["fleet_log"][0]["delivery"]["carried_items"] = json!(["KEN-1"])
            }
            "archived only" => doc["lanes"][0]["cycle"]["delivery_historical"] = json!(true),
            _ => {}
        }
        fs::write(&fleet, doc.to_string()).unwrap();
        run_twice(&mut duty);
        if case == "recorded solo" {
            assert_eq!(fs::read_to_string(&attempts).unwrap(), "KEN-2\n");
            assert_eq!(fs::read_to_string(&writes).unwrap(), "KEN-2\n");
        } else {
            assert!(!attempts.exists(), "{case}");
            assert_eq!(*lines.lock().unwrap(), [hold], "{case}");
        }
    }
}
