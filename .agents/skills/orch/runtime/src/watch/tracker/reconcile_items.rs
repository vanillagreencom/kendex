//! A complete tracker inventory, read without changing an issue or a fleet record.

use super::{Answered, Linear, TRACKER_TIMEOUT, invalid, is_word, refused, stamp_epoch};
use crate::error::Result;
use crate::settings::Settings;
use crate::verify::{Answer, Gh};
use crate::watch::github::{self, Landing};
use crate::watch::tracker::{Shared, VerifyingItem};
use crate::watch::verifying::{self, Item};
use agent_runtime::host;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Deserialize)]
struct Issue {
    id: String,
    title: String,
    description: String,
    state: String,
    state_type: String,
    updated_at: String,
    created_at: String,
    parent_id: String,
    in_pr_bundle: bool,
    blocked_by_open: Vec<String>,
}

#[derive(Deserialize)]
struct Pull {
    state: String,
    #[serde(rename = "mergedAt")]
    merged_at: Option<String>,
    #[serde(rename = "isCrossRepository")]
    cross_repository: bool,
}

struct Pulls {
    open: usize,
    merged: usize,
    unmerged: usize,
    latest: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Finding {
    pub kind: &'static str,
    pub issue: String,
    pub detail: Value,
}

#[derive(Debug, Default, Serialize)]
pub struct Counts {
    pub due: u64,
    pub overdue: u64,
    pub blocked: u64,
    pub waiting: u64,
    pub met: u64,
    pub failed: u64,
    pub inconclusive: u64,
    pub missing: u64,
    pub unread: u64,
    pub items: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub lines: Vec<String>,
    pub counts: Counts,
}

impl Report {
    fn note(&mut self, kind: &'static str, item: &Issue, detail: Value) {
        self.findings.push(Finding {
            kind,
            issue: item.id.clone(),
            detail,
        });
    }
}

/// The branch's pull requests in the checkout's repository, with no
/// repository redirect from the environment.
fn pulls(gh: &Path, cwd: &Path, id: &str) -> std::result::Result<Pulls, String> {
    let answer = Gh::with_env(
        gh,
        vec![
            ("GH_REPO".to_owned(), "".into()),
            ("GITHUB_REPOSITORY".to_owned(), "".into()),
        ],
    )
    .tagged("reconcile-items")
    .in_dir(cwd)
    .bounded(TRACKER_TIMEOUT)
    .run(
        "pr-list",
        &[
            "pr",
            "list",
            "--state",
            "all",
            "--head",
            &id.to_ascii_lowercase(),
            "--json",
            "state,mergedAt,isCrossRepository",
        ],
        None,
    )
    .map_err(|unrun| unrun.detail())?;
    let stdout = match answer {
        Answer::Printed { stdout, .. } => stdout,
        Answer::Failed(failed) => return Err(failed.stderr),
    };
    let rows: Vec<Pull> = serde_json::from_slice(&stdout).map_err(|e| e.to_string())?;
    let mut found = Pulls {
        open: 0,
        merged: 0,
        unmerged: 0,
        latest: None,
    };
    let mut latest = None;
    let mut rows: Vec<Pull> = rows
        .into_iter()
        .filter(|row| !row.cross_repository)
        .collect();
    rows.sort_by_key(|row| row.merged_at.as_deref().and_then(stamp_epoch));
    for row in rows {
        match row.state.as_str() {
            "OPEN" => found.open += 1,
            "MERGED" => {
                let stamp = row.merged_at.as_deref().ok_or("mergedAt missing")?;
                let epoch = stamp_epoch(stamp).ok_or("mergedAt invalid")?;
                found.merged += 1;
                if latest.is_none_or(|at| epoch > at) {
                    latest = Some(epoch);
                    found.latest = Some(stamp.to_owned());
                }
            }
            "CLOSED" => found.unmerged += 1,
            _ => return Err("PR state invalid".to_owned()),
        }
    }
    Ok(found)
}

/// The inventory is the checkout's: a project root no repository holds
/// refuses `not-repository` before any read, since the pull request probe
/// answers for the repository it runs in.
#[allow(
    clippy::disallowed_methods,
    reason = "the reconciliation verb asks git once whether its project root is a checkout, through the bounded runner"
)]
pub fn repository(project: &Path) -> Result<()> {
    let path = project.display().to_string();
    let output = host::run_tagged_in(
        "reconcile-items",
        "git",
        Path::new("git"),
        "toplevel",
        &["-C", &path, "rev-parse", "--show-toplevel"],
        host::Place::default(),
        TRACKER_TIMEOUT,
    )?;
    if !output.status.success() {
        return Err(refused("not-repository", &[("path", &path)]));
    }
    Ok(())
}

/// The merged pull requests a reader names, `ITEM=OWNER/REPO#N` each, by
/// item: that item's merge evidence in place of the key search's, for a
/// merge the search cannot find (a pull request that names no item, or one
/// in a repository the fleet does not connect).
fn named_merges(merged: &[String]) -> Result<BTreeMap<String, Vec<String>>> {
    let mut named: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for value in merged {
        let parsed = value.split_once('=').and_then(|(item, key)| {
            let (repo, number) = key.split_once('#')?;
            let digits = !number.is_empty()
                && !number.starts_with('0')
                && number.bytes().all(|b| b.is_ascii_digit());
            (is_word(item) && crate::verify::validate_repo(repo).is_ok() && digits)
                .then(|| (item.to_owned(), key.to_owned()))
        });
        let Some((item, key)) = parsed else {
            return Err(refused("merged-invalid", &[("value", value)]));
        };
        named.entry(item).or_default().push(key);
    }
    Ok(named)
}

/// A lane's token can read its launch checkout's repository. An overseer
/// also searches the connected repositories. A failed read refuses only
/// an item whose boxes need its merge.
fn landed(
    settings: &Settings,
    gh: &Path,
    items: &[Landing],
) -> std::result::Result<BTreeMap<String, Vec<String>>, String> {
    let lane = settings.reads.lane_origin.as_deref();
    let project = lane.unwrap_or(&settings.roots.project);
    let own = crate::repo::of(&crate::repo::resolver(project), project)
        .map_err(|unread| format!("repo-unread {unread}"))?;
    let repos = match lane {
        Some(_) => vec![own.to_ascii_lowercase()],
        None => settings.reads.watched([own.as_str()]),
    };
    github::landings(&github::handle(gh), &repos, items).map_err(|e| e.to_string())
}

pub fn run(
    settings: &Settings,
    stale_hours: Option<u64>,
    merged: &[String],
    inventory: Option<&str>,
    gh: Option<&Path>,
    now: u64,
) -> Result<Report> {
    let named = named_merges(merged)?;
    let configured = &settings.reconcile_stale_hours;
    let stale_hours = match stale_hours {
        Some(hours) => hours,
        None => {
            if configured.is_empty()
                || !configured.bytes().all(|b| b.is_ascii_digit())
                || (configured.len() > 1 && configured.starts_with('0'))
            {
                return Err(refused(
                    "reconcile-threshold-invalid",
                    &[("value", configured)],
                ));
            }
            configured
                .parse::<u64>()
                .map_err(|_| refused("reconcile-threshold-invalid", &[("value", configured)]))?
        }
    };
    let gh = gh.unwrap_or(&settings.reconcile_gh_cli);
    let linear = Linear {
        cli: &settings.reads.tracker_cli,
    };
    let mut args = vec!["issues", "list", "--max"];
    if let Some(team) = &settings.linear_team {
        args.extend(["--team", team]);
    }
    args.push("--format=safe");
    if let Some(inventory) = inventory {
        args.extend(["--inventory", inventory]);
    }
    let items: Vec<Issue> = match linear.json("reconcile-items", &args)? {
        Answered::Value(items) => items,
        Answered::Quota(quota) => {
            return Err(refused("reconcile-quota", &[("quota", &quota.line(now))]));
        }
    };
    let mut ids = BTreeSet::new();
    for item in &items {
        if !is_word(&item.id)
            || !ids.insert(&item.id)
            || item.state.is_empty()
            || item.state_type.is_empty()
        {
            return Err(invalid("reconcile-items", "issue", &item.id));
        }
        if item.state_type == "started" && stamp_epoch(&item.updated_at).is_none() {
            return Err(invalid("reconcile-items", "updated_at", &item.updated_at));
        }
    }
    let roles = linear.roles()?.states;
    let in_verifying = |item: &Issue| item.state == roles.verifying;
    let in_review = |item: &Issue| item.state == roles.review;
    let containers = super::completed_containers(
        items
            .iter()
            .map(|i| (i.id.as_str(), i.state_type.as_str(), i.in_pr_bundle)),
        items
            .iter()
            .map(|i| (i.parent_id.as_str(), i.state_type.as_str())),
    );
    if let Some(item) = named.keys().find(|id| {
        !items
            .iter()
            .any(|i| &i.id == *id && (containers.contains(&i.id) || in_verifying(i)))
    }) {
        return Err(refused("merged-unjudged", &[("item", item)]));
    }
    let ctx = verifying::Context {
        settings: settings.clone(),
        gh: gh.to_owned(),
        shared: Shared::default(),
        lines: verifying::Lines::default(),
    };
    let approved_named: BTreeSet<&str> = named
        .keys()
        .map(String::as_str)
        .filter(|id| {
            crate::ops::boxes::approved_checklist(settings, id).is_ok_and(|scope| scope.is_some())
        })
        .collect();
    let discover = |id: &str| !named.contains_key(id) || approved_named.contains(id);
    let candidates: Vec<Landing> = items
        .iter()
        .filter(|i| containers.contains(&i.id) || in_verifying(i))
        .filter(|i| discover(&i.id))
        .map(|i| Landing {
            item: &i.id,
            floor: stamp_epoch(&i.created_at),
            recorded: None,
        })
        .collect();
    let landings = if candidates.is_empty() {
        Ok(BTreeMap::new())
    } else {
        landed(settings, gh, &candidates)
    };
    let mut report = Report::default();
    let mut read = BTreeMap::new();
    for item in &items {
        let container = containers.contains(&item.id);
        if container {
            report.note(
                "container-parked",
                item,
                json!({"state":item.state, "title":item.title}),
            );
        }
        if item.state_type == "completed" && item.description.contains("- [ ]") {
            report.note("done-unchecked", item, json!({"title":item.title}));
        }
        let verifying = container || in_verifying(item);
        // Whole hours rounded down, so an update stamped ahead of this
        // host's clock is a negative age and never stale.
        let age = stamp_epoch(&item.updated_at)
            .map(|at| (i128::from(now) - i128::from(at)).div_euclid(3600));
        // A started container is still a started item: its lifecycle
        // findings stand beside `container-parked`.
        let started = item.state_type == "started"
            && !in_verifying(item)
            && (in_review(item) || age.is_some_and(|h| h >= i128::from(stale_hours)));
        if started {
            let prs = pulls(gh, &settings.roots.project, &item.id);
            let evidence = match &prs {
                Ok(prs) => Some(prs),
                Err(cause) => {
                    report.note("pr-probe-failed", item, json!({"cause":cause}));
                    None
                }
            };
            if let Some(prs) = evidence
                && in_review(item)
                && prs.merged > 0
                && prs.open == 0
                && prs.unmerged == 0
            {
                report.note("merged-in-review", item, json!({"merged_at":prs.latest}));
            } else if age.is_some_and(|h| h >= i128::from(stale_hours))
                && evidence.is_none_or(|p| p.open == 0)
            {
                let state =
                    evidence.map_or(
                        "unverified",
                        |p| if p.merged > 0 { "merged" } else { "absent" },
                    );
                report.note("started-stale", item, json!({"age_hours":age, "pr":state}));
            }
        }
        if verifying {
            report.counts.items += 1;
            let named_keys = named.get(&item.id);
            let searched = discover(&item.id).then_some(&landings);
            let found = searched
                .and_then(|result| result.as_ref().ok())
                .map(|found| found.get(&item.id).map_or(&[][..], Vec::as_slice));
            let combined;
            let keys = match (named_keys, found) {
                (Some(keys), Some(found)) => {
                    combined = keys
                        .iter()
                        .chain(found)
                        .map(|key| key.to_ascii_lowercase())
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect::<Vec<_>>();
                    Some(combined.as_slice())
                }
                (Some(keys), None) if searched.is_none() => Some(keys.as_slice()),
                (_, found) => found,
            };
            let verifying_item = VerifyingItem {
                id: item.id.clone(),
                created_at: item.created_at.clone(),
                description: item.description.clone(),
                priority: "-".to_owned(),
                container,
                blocked_by_open: item.blocked_by_open.clone(),
            };
            match verifying::judge_item(&ctx, &verifying_item, None, keys, now, &mut read)? {
                Item::Invalid { evidence } => {
                    report.note("verifying-invalid", item, json!({"parser": evidence}));
                }
                Item::Unparsed { cause } => {
                    return Err(refused(
                        "verifying-checklist-unread",
                        &[("issue", &item.id), ("cause", &cause)],
                    ));
                }
                Item::ApprovedDeliveryUnread { cause } => {
                    let key = "verifying-merge-unread";
                    if let Some(failed) = searched.and_then(|s| s.as_ref().err()) {
                        return Err(refused(key, &[("issue", &item.id), ("cause", failed)]));
                    }
                    report.note(key, item, json!({"cause":cause}));
                }
                Item::Unread { key, cause } => {
                    // A read that failed has its cause; a merge no read
                    // found has none and is a finding.
                    let failed = searched.and_then(|s| s.as_ref().err());
                    if !cause.is_empty() || failed.is_some() {
                        let cause = failed.unwrap_or(&cause);
                        return Err(refused(key, &[("issue", &item.id), ("cause", cause)]));
                    }
                    report.note(key, item, json!({"cause":cause}));
                }
                Item::Read {
                    lines, key, counts, ..
                } => {
                    if key == "boxes=0" {
                        report.note("verifying-empty", item, json!({}));
                    }
                    if counts.overdue > 0 {
                        report.note("verifying-overdue", item, json!({"boxes":counts.overdue}));
                    }
                    report.lines.extend(lines);
                    report.counts.due += counts.due;
                    report.counts.overdue += counts.overdue;
                    report.counts.blocked += counts.blocked;
                    report.counts.waiting += counts.waiting;
                    report.counts.met += counts.met;
                    report.counts.failed += counts.failed;
                    report.counts.inconclusive += counts.inconclusive;
                    report.counts.missing += counts.missing;
                    report.counts.unread += counts.unread;
                }
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the regression owns its temporary checkout and GitHub fixture files"
)]
mod tests {
    use super::*;
    use crate::{settings, write_executable};
    use agent_runtime::settings::Roots;
    use std::fs;

    #[test]
    fn lane_landing_read_skips_unreadable_connected_repositories() {
        let checkout = tempfile::tempdir().unwrap();
        let root = checkout.path().canonicalize().unwrap();
        let roots = Roots {
            project: root.clone(),
            common: root.clone(),
        };
        let resolver = crate::repo::resolver(&root);
        fs::create_dir_all(resolver.parent().unwrap()).unwrap();
        fs::write(
            &resolver,
            "kendex_github_resolve_gh_repo() { printf 'Owner/Repo\\n'; }\n",
        )
        .unwrap();
        let gh = root.join("gh");
        write_executable(
            &gh,
            r#"#!/bin/sh
printf '%s\n' "${2%%/pulls\?*}" >> "${0%/*}/requests"
case "$2" in
  repos/owner/repo/pulls\?*) repo=owner/repo ;;
  repos/other/repo/pulls\?*)
    if [ ! -f "${0%/*}/connected-access" ]; then
      printf 'gh: Validation Failed (HTTP 422)\n' >&2
      exit 1
    fi
    repo=other/repo ;;
  *) exit 2 ;;
esac
cat <<EOF
[{"number":7,"state":"closed","title":"Repair","body":null,
  "merged_at":"2026-10-01T00:00:00Z","merge_commit_sha":null,"author_association":"NONE",
  "head":{"ref":"t-1","sha":"0","repo":{"full_name":"$repo","owner":{"login":"${repo%/*}","type":"User"}}},
  "base":{"ref":"main","sha":"0"},"user":null}]
EOF
"#,
        );
        let flags = settings::Flags {
            state_dir: None,
            private_env: false,
        };
        let mut environment = vec![("ORCH_CONNECTED_REPOS".into(), "other/repo".into())];
        let overseer = settings::load(&roots, &environment, &flags).unwrap();
        environment.push(("KENDEX_LANE_ORIGIN".into(), root.into_os_string()));
        let lane = settings::load(&roots, &environment, &flags).unwrap();
        let items = [Landing {
            item: "T-1",
            floor: None,
            recorded: None,
        }];

        let found = landed(&lane, &gh, &items).unwrap();
        assert_eq!(found["T-1"], ["owner/repo#7"]);
        let requests = fs::read_to_string(checkout.path().join("requests")).unwrap();
        assert_eq!(requests, "repos/owner/repo\n");
        assert!(landed(&overseer, &gh, &items).is_err());

        fs::write(checkout.path().join("connected-access"), "").unwrap();
        let found = landed(&overseer, &gh, &items).unwrap();
        assert_eq!(found["T-1"], ["owner/repo#7", "other/repo#7"]);
    }
}
