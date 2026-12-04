//! A merged item's branch-provable Done-when boxes completed by the close
//! where its lane can no longer: the merged pull request's `## Done-when
//! evidence` section, the `N: text` lines the lane wrote before merge,
//! ticks the item's open branch boxes through the linear package's
//! `issues complete`. For a named delivery with incomplete evidence, that
//! command records the proved boxes while preserving the item's state. The
//! confirmed close reports the remaining boxes. A post-merge box the
//! verification duty reads met completes through the same command.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::host;
use agent_runtime::journal::Env;
use agent_runtime::record::{self, Document, Locking};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::settings::Settings;
use crate::state;
use crate::verify::wire::{Nullable, PageInfo, Pull};
use crate::watch::tracker::{Quota, WORKFLOW_ROLES, WorkflowRoles};

/// The heading the lane writes its evidence under, in the pull request
/// body `submit-pr.md` § 2 step 3 builds.
pub const HEADING: &str = "## Done-when evidence";

const TAG: &str = "close-boxes";
const BOUND: Duration = Duration::from_secs(120);

/// The immutable approval for the mirrored issue. The tracker adapter
/// checks its live UUID, GitHub link and digest before using it.
#[derive(Clone, Deserialize, Serialize)]
pub struct ApprovedChecklist {
    pub uuid: String,
    ask: String,
    answer: String,
    pub body: String,
    repo: String,
    number: u64,
    verification: VerificationAuthor,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery: Option<ApprovedDelivery>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    legacy_proofs: BTreeMap<String, Value>,
}

#[derive(Clone, Deserialize, Serialize)]
struct VerificationAuthor {
    actor: String,
    kind: AuthorKind,
    digest: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum AuthorKind {
    Bot,
    User,
}

#[allow(
    clippy::disallowed_methods,
    reason = "read the same durable fleet Triage approval used by launch before resolving completion"
)]
pub fn approved_checklist(
    settings: &Settings,
    item: &str,
) -> std::result::Result<Option<ApprovedChecklist>, String> {
    let path = state::item_path(&settings.state_dir, state::FLEET_KEY);
    let snapshot = state::load(&path).map_err(|error| error.to_string())?;
    let Some(snapshot) = snapshot else {
        return Ok(None);
    };
    approved_in(&snapshot.doc, item)
}

fn approved_in(
    doc: &Document,
    item: &str,
) -> std::result::Result<Option<ApprovedChecklist>, String> {
    let Some(decisions) = doc.get("triage_decisions").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let decisions = decisions
        .as_object()
        .ok_or_else(|| "triage-decisions-not-an-object".to_owned())?;
    let Some(row) = decisions.get(item).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    if row["phase"] != "verified" {
        return Err("triage-decision-pending".to_owned());
    }
    match row["launch"]["kind"].as_str() {
        Some("approved") => {}
        Some("location") => return Ok(None),
        None if row["launch"].is_null() && row["action"] != "take-over" => return Ok(None),
        Some(_) | None => return Err("approved-triage-launch-contract-invalid".to_owned()),
    }
    let mut checklist = row["launch"].clone();
    checklist["uuid"] = row["uuid"].clone();
    checklist["delivery"] = row["delivery"].clone();
    if let Some(proofs) = row.get("legacy_proofs") {
        checklist["legacy_proofs"] = proofs.clone();
    }
    let approved: ApprovedChecklist =
        serde_json::from_value(checklist).map_err(|error| error.to_string())?;
    if approved.number == 0
        || [
            &approved.uuid,
            &approved.ask,
            &approved.answer,
            &approved.body,
            &approved.repo,
            &approved.verification.actor,
        ]
        .iter()
        .any(|value| value.trim().is_empty())
        || approved.verification.digest.len() != 64
        || !approved
            .verification
            .digest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("approved-triage-checklist-unverified".to_owned());
    }
    if let Some(delivery) = &approved.delivery
        && delivery.approval != approved.binding()
    {
        return Err("approved-triage-delivery-approval-changed".to_owned());
    }
    Ok(Some(approved))
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
struct ApprovalBinding {
    uuid: String,
    ask: String,
    answer: String,
    digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct ApprovedDelivery {
    approval: ApprovalBinding,
    pub repo: String,
    pub pr: u64,
    head: String,
    pub merged: Option<MergeIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct MergeIdentity {
    pub commit: String,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordPublication {
    carrier: String,
    #[serde(flatten)]
    step: PublicationStep,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "kebab-case")]
enum PublicationStep {
    Publish {
        repo: String,
        branch: String,
        base: String,
        head: String,
        title: String,
        body_file: PathBuf,
        #[serde(default)]
        draft: bool,
    },
    Reconcile,
    Resolve {
        #[serde(default)]
        supplied: Option<state::BoxDelivery>,
    },
    Settle {
        supplied: state::BoxDelivery,
    },
    Check {
        repo: String,
        pr: u64,
        head: String,
        base: String,
    },
}

const PUBLICATIONS: &str = "delivery_publications";
const DECISIONS: &str = "triage_decisions";

pub(super) fn check_owned(before: &Document, after: &Document) -> Result<()> {
    let refuse =
        |field| super::records::owned_refusal(field, "record-publication", "owner-required");
    if before.get(PUBLICATIONS) != after.get(PUBLICATIONS) {
        return Err(refuse(PUBLICATIONS));
    }
    let older = before.get(DECISIONS).and_then(Value::as_object);
    let newer = after.get(DECISIONS).and_then(Value::as_object);
    for key in older.into_iter().chain(newer).flat_map(|rows| rows.keys()) {
        let old = older.and_then(|rows| rows.get(key));
        let new = newer.and_then(|rows| rows.get(key));
        if ["delivery", "pending_proof", "legacy_proofs"]
            .iter()
            .any(|field| old.and_then(|row| row.get(field)) != new.and_then(|row| row.get(field)))
        {
            return Err(refuse(DECISIONS));
        }
    }
    Ok(())
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
struct Publication {
    attempt: String,
    repo: String,
    branch: String,
    base: String,
    head: String,
    lane: Option<String>,
    approved: BTreeMap<String, ApprovalBinding>,
    pr: Option<u64>,
}

fn delivery_refusal(item: &str, cause: &str) -> Error {
    agent_runtime::Error::refused(
        "approved-triage-delivery-unresolved",
        &[("item", item), ("cause", cause)],
    )
    .into()
}

fn item_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn publication_in(doc: &Document, carrier: &str) -> Result<Option<Publication>> {
    doc.get(PUBLICATIONS)
        .and_then(|rows| rows.get(carrier))
        .map(|row| serde_json::from_value(row.clone()).map_err(Error::from))
        .transpose()
}

fn carrier_members(
    path: &Path,
    doc: &Document,
    carrier: &str,
    repo: &str,
) -> Result<(Option<String>, BTreeMap<String, ApprovalBinding>)> {
    let lanes = super::lanes(path, doc)?;
    let lane = lanes.iter().rfind(|lane| lane.item == carrier);
    if lane
        .and_then(|lane| lane.repo.as_deref())
        .is_some_and(|r| !r.eq_ignore_ascii_case(repo))
    {
        return Err(delivery_refusal(carrier, "carrier-repository-mismatch"));
    }
    let mut members = BTreeMap::new();
    for item in std::iter::once(carrier).chain(
        lane.into_iter()
            .flat_map(|lane| lane.carried.iter().map(|r| r.item.as_str())),
    ) {
        if let Some(approval) = approved_in(doc, item).map_err(|e| delivery_refusal(item, &e))? {
            if !approval.repo.eq_ignore_ascii_case(repo) {
                return Err(delivery_refusal(item, "approval-repository-mismatch"));
            }
            members.insert(item.to_owned(), approval.binding());
        }
    }
    let identity = lane
        .and_then(|lane| lane.launch_attempt().or(lane.launched_at.as_deref()))
        .map(str::to_owned);
    if lane.is_some_and(|lane| !lane.carried.is_empty()) && identity.is_none() {
        return Err(delivery_refusal(carrier, "carrier-attempt-unrecorded"));
    }
    Ok((identity, members))
}

#[allow(
    clippy::disallowed_methods,
    reason = "change publication and its approval rows together in the fleet record"
)]
fn write_fleet(
    path: &Path,
    locking: Locking,
    change: impl Fn(&mut Document) -> Result<Value>,
) -> Result<Value> {
    record::reread(
        || {
            let snapshot = super::loaded(path)?;
            let mut doc = snapshot.doc.clone();
            let reply = change(&mut doc)?;
            record::store(path, &snapshot.doc, &doc, locking)?;
            Ok(reply)
        },
        Error::key,
    )
}

fn write_publication(doc: &mut Document, carrier: &str, next: Option<&Publication>) -> Result<()> {
    let mut rows = doc
        .get(PUBLICATIONS)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(next) = next {
        rows.insert(carrier.to_owned(), serde_json::to_value(next)?);
    } else {
        rows.remove(carrier);
    }
    record::set(doc, PUBLICATIONS, Value::Object(rows));
    Ok(())
}

fn pin_approved(
    doc: &mut Document,
    publication: &Publication,
    pr: u64,
    head: &str,
    members: &BTreeMap<String, ApprovalBinding>,
) -> Result<()> {
    if members.is_empty() {
        return Ok(());
    }
    let mut decisions = doc.get(DECISIONS).cloned().unwrap_or(Value::Null);
    for (item, binding) in members {
        let approved = approved_in(doc, item)
            .map_err(|e| delivery_refusal(item, &e))?
            .filter(|approved| &approved.binding() == binding)
            .ok_or_else(|| delivery_refusal(item, "approval-changed"))?;
        let mut delivery = ApprovedDelivery {
            approval: binding.clone(),
            repo: publication.repo.clone(),
            pr,
            head: head.to_owned(),
            merged: None,
        };
        if let Some(prior) = approved.delivery {
            if prior.repo != publication.repo || prior.pr != pr {
                return Err(delivery_refusal(item, "original-delivery-mismatch"));
            }
            delivery.merged = prior.merged;
        }
        decisions[item]["delivery"] = serde_json::to_value(delivery)?;
    }
    record::set(doc, DECISIONS, decisions);
    Ok(())
}

fn creation_path(path: &Path, publication: &Publication) -> PathBuf {
    path.with_file_name(format!("pr-create-{}", publication.attempt))
}

#[allow(
    clippy::disallowed_methods,
    reason = "run only the GitHub package's configured creation route on the fleet host"
)]
fn publication_route(settings: &Settings, args: &[&str]) -> Result<String> {
    let cli = settings
        .roots
        .project
        .join(".agents/skills/github/scripts/github.sh");
    let out = host::run_tagged_in(
        TAG,
        "github",
        &cli,
        "pr-create",
        args,
        host::Place {
            cwd: Some(&settings.roots.project),
            env: &[],
        },
        BOUND,
    )?;
    if !out.status.success() {
        return Err(agent_runtime::Error::refused(
            "publication-route-unread",
            &[(
                "cause",
                host::stderr_text(&out)
                    .lines()
                    .next()
                    .unwrap_or("no diagnostic"),
            )],
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn project_github(settings: &Settings, cli: &Path) -> Result<crate::verify::Gh<'static>> {
    let project = &settings.roots.project;
    let credentials =
        crate::watch::github::select_sign_in(project, &crate::watch::github::renewed_credential())?;
    Ok(crate::verify::Gh::with_env(cli, credentials)
        .tagged(TAG)
        .in_dir(project))
}

fn exact_pull(settings: &Settings, repo: &str, pr: u64) -> std::result::Result<Pull, String> {
    project_github(settings, Path::new("gh"))
        .map_err(|err| err.to_string())?
        .object::<Pull>(TAG, &format!("repos/{repo}/pulls/{pr}"))
        .map_err(|_| "delivery-pr-unread".to_owned())?
        .filter(|pull| pull.number == pr)
        .ok_or_else(|| "delivery-pr-missing".to_owned())
}

fn matches_publication(pull: &Pull, publication: &Publication, head: &str, base: &str) -> bool {
    pull.head.sha == head
        && pull.head.branch == publication.branch
        && pull.base.branch == base
        && matches!(&pull.head.repo, Nullable::Present(repo)
            if repo.full_name.eq_ignore_ascii_case(&publication.repo))
}

fn reconcile_publication(
    path: &Path,
    settings: &Settings,
    carrier: &str,
    publication: &Publication,
    locking: Locking,
) -> Result<Value> {
    if let Some(pr) = publication.pr {
        let pull = exact_pull(settings, &publication.repo, pr)
            .map_err(|err| delivery_refusal(carrier, &err))?;
        let status = if pull.state == "open" {
            "published"
        } else {
            "closed"
        };
        return Ok(json!({"status":status, "repo":publication.repo, "pr":pr}));
    }
    let record = creation_path(path, publication);
    let receipt = publication_route(
        settings,
        &[
            "pr-create",
            "--read-creation-record",
            &record.to_string_lossy(),
        ],
    )?;
    let stale = || delivery_refusal(carrier, "publication-attempt-changed");
    if receipt == "refused" {
        return write_fleet(path, locking, |doc| {
            if publication_in(doc, carrier)?.as_ref() != Some(publication) {
                return Err(stale());
            }
            write_publication(doc, carrier, None)?;
            Ok(json!({"status":"refused"}))
        });
    }
    let Some(url) = receipt.strip_prefix("created ") else {
        return Ok(json!({"status":"pending", "attempt":publication.attempt}));
    };
    let (repo, number) = url
        .strip_prefix("https://github.com/")
        .and_then(|path| path.rsplit_once("/pull/"))
        .ok_or_else(|| delivery_refusal(carrier, "creation-receipt-invalid"))?;
    let pr = number
        .parse::<u64>()
        .ok()
        .filter(|&pr| pr > 0 && repo.eq_ignore_ascii_case(&publication.repo))
        .ok_or_else(|| delivery_refusal(carrier, "creation-receipt-mismatch"))?;
    let pull = exact_pull(settings, repo, pr).map_err(|e| delivery_refusal(carrier, &e))?;
    if !matches_publication(&pull, publication, &publication.head, &publication.base) {
        return Err(delivery_refusal(carrier, "creation-pull-mismatch"));
    }
    write_fleet(path, locking, |doc| {
        if publication_in(doc, carrier)?.as_ref() != Some(publication) {
            return Err(stale());
        }
        let (lane, mut active) = carrier_members(path, doc, carrier, repo)?;
        if lane != publication.lane {
            return Err(delivery_refusal(carrier, "creation-carrier-changed"));
        }
        active.retain(|item, binding| publication.approved.get(item) == Some(binding));
        pin_approved(doc, publication, pr, &publication.head, &active)?;
        let mut settled = publication.clone();
        settled.pr = Some(pr);
        write_publication(doc, carrier, Some(&settled))?;
        Ok(json!({"status":"published", "repo":repo, "pr":pr}))
    })
}

#[allow(
    clippy::disallowed_methods,
    reason = "standalone publication can create the fleet's record exclusively before its first write"
)]
pub(super) fn run_publication(
    path: &Path,
    request: &RecordPublication,
    settings: &Settings,
    env: &Env,
    locking: Locking,
) -> Result<Value> {
    let carrier = &request.carrier;
    let refuse = |cause| delivery_refusal(carrier, cause);
    if !item_key(carrier) {
        return Err(refuse("carrier-invalid"));
    }
    let doc = match approval_snapshot(path).map_err(|err| delivery_refusal(carrier, &err))? {
        Some(doc) => doc,
        None if matches!(request.step, PublicationStep::Publish { .. }) => {
            // Another standalone publisher may win the create. In that
            // case the reload must see its record before this one proceeds.
            let created = record::create_document(path, &Document::new());
            match approval_snapshot(path).map_err(|err| delivery_refusal(carrier, &err))? {
                Some(doc) => doc,
                None => {
                    created?;
                    return Err(refuse("fleet-record-unread"));
                }
            }
        }
        None => Document::new(),
    };
    let prior = publication_in(&doc, carrier)?;
    match &request.step {
        PublicationStep::Reconcile => prior.as_ref().map_or_else(
            || Ok(json!({"status":"unrecorded"})),
            |prior| reconcile_publication(path, settings, carrier, prior, locking),
        ),
        PublicationStep::Resolve { supplied } => {
            let supplied = supplied.as_ref().map(|pr| (pr.repo.as_str(), pr.pr));
            let Some(delivery) = approved_delivery(settings, carrier, supplied, locking)
                .map_err(|err| delivery_refusal(carrier, &err))?
            else {
                return Ok(json!({"status":"ordinary"}));
            };
            let pull = exact_pull(settings, &delivery.repo, delivery.pr)
                .map_err(|err| delivery_refusal(carrier, &err))?;
            if exact_merge(&pull) != delivery.merged {
                return Err(refuse("original-merge-changed"));
            }
            Ok(json!({
                "status":"resolved", "repo":delivery.repo, "pr":delivery.pr,
                "branch":pull.head.branch, "title":pull.title, "merged":delivery.merged
            }))
        }
        PublicationStep::Settle { supplied } => {
            let Some(delivery) = approved_delivery(
                settings,
                carrier,
                Some((&supplied.repo, supplied.pr)),
                locking,
            )
            .map_err(|err| delivery_refusal(carrier, &err))?
            else {
                return Ok(json!({"status":"ordinary"}));
            };
            let merged = Merged {
                repo: &delivery.repo,
                pr: delivery.pr,
                explicit: true,
            };
            match complete(
                settings,
                Path::new("gh"),
                carrier,
                &merged,
                Cause::LaneEnded,
                false,
                locking,
            ) {
                Completion::Settled(note) => Ok(json!({"status":"settled","note":note})),
                Completion::ReportedGap { note, .. } | Completion::Unsettled { note, .. } => {
                    Ok(json!({"status":"pending","cause":note}))
                }
                Completion::Supersession(retry) => {
                    Ok(json!({"status":"pending","cause":retry.cause}))
                }
            }
        }
        PublicationStep::Publish {
            repo,
            branch,
            base,
            head,
            title,
            body_file,
            draft,
        } => {
            if let Some(prior) = &prior {
                let reply = reconcile_publication(path, settings, carrier, prior, locking)?;
                if reply["status"] != "closed" {
                    return Ok(reply);
                }
            }
            crate::verify::validate_repo(repo)?;
            let repo = repo.to_ascii_lowercase();
            let carrier_path = state::item_path(&settings.state_dir, carrier);
            let carrier_state =
                approval_snapshot(&carrier_path).map_err(|e| delivery_refusal(carrier, &e))?;
            let conventional = carrier.to_ascii_lowercase();
            let recorded_branch = carrier_state
                .as_ref()
                .and_then(|doc| doc.get("branch"))
                .and_then(Value::as_str)
                .unwrap_or(&conventional);
            if recorded_branch != branch {
                return Err(refuse("publication-carrier-ref-mismatch"));
            }
            if branch.eq(base)
                || [branch, base]
                    .iter()
                    .any(|r| r.is_empty() || r.starts_with('-'))
                || !full_commit(head)
            {
                return Err(refuse("publication-refs-invalid"));
            }
            let gh = project_github(settings, Path::new("gh"))?;
            for (reference, expected) in [(branch, Some(head)), (base, None)] {
                let endpoint = format!(
                    "repos/{repo}/git/ref/heads/{}",
                    crate::verify::segment(reference)
                );
                let answer = gh
                    .object::<Value>(TAG, &endpoint)
                    .map_err(|_| refuse("publication-ref-unread"))?
                    .ok_or_else(|| refuse("publication-ref-missing"))?;
                if answer["ref"] != format!("refs/heads/{reference}")
                    || answer["object"]["type"] != "commit"
                    || expected.is_some_and(|sha| answer["object"]["sha"] != *sha)
                {
                    return Err(refuse("publication-ref-mismatch"));
                }
            }
            let (requested_lane, requested_members) = carrier_members(path, &doc, carrier, &repo)?;
            for item in requested_members.keys() {
                let approval = approved_in(&doc, item)
                    .map_err(|err| delivery_refusal(item, &err))?
                    .ok_or_else(|| delivery_refusal(item, "approval-changed"))?;
                if approval.delivery.is_some()
                    || legacy_delivery(path, &doc, item, &approval)?.is_some()
                {
                    return Err(delivery_refusal(item, "original-delivery-exists"));
                }
                let progress = approval
                    .read(settings, item)
                    .map_err(|err| delivery_refusal(item, &err))?;
                if progress["approved_proof_count"] != 0 || progress["merged_at"] != "" {
                    return Err(delivery_refusal(item, "legacy-proof-needs-reconciliation"));
                }
            }
            let receipt = write_fleet(path, locking, |doc| {
                let current = publication_in(doc, carrier)?;
                if current != prior {
                    let existing = current.ok_or_else(|| refuse("publication-attempt-changed"))?;
                    return Ok(json!({"fresh":false, "attempt":existing}));
                }
                let (lane, approved) = carrier_members(path, doc, carrier, &repo)?;
                if lane != requested_lane || approved != requested_members {
                    return Err(refuse("publication-membership-changed"));
                }
                for item in approved.keys() {
                    let current = approved_in(doc, item)
                        .map_err(|err| delivery_refusal(item, &err))?
                        .ok_or_else(|| delivery_refusal(item, "approval-changed"))?;
                    if current.delivery.is_some()
                        || legacy_delivery(path, doc, item, &current)?.is_some()
                    {
                        return Err(delivery_refusal(item, "original-delivery-exists"));
                    }
                }
                let attempt = Publication {
                    attempt: env.round_id(),
                    repo: repo.clone(),
                    branch: branch.clone(),
                    base: base.clone(),
                    head: head.clone(),
                    lane,
                    approved,
                    pr: None,
                };
                write_publication(doc, carrier, Some(&attempt))?;
                Ok(json!({"fresh":true, "attempt":attempt}))
            })?;
            let attempt: Publication = serde_json::from_value(receipt["attempt"].clone())?;
            if receipt["fresh"] == true {
                let record = creation_path(path, &attempt);
                let record = record.to_string_lossy();
                let body_file = body_file.to_string_lossy();
                let mut args = vec![
                    "pr-create",
                    "--creation-record",
                    &record,
                    "--creation-repo",
                    &repo,
                    "--head",
                    branch,
                    "--base",
                    base,
                    "--title",
                    title,
                    "--body-file",
                    &body_file,
                    "--force",
                ];
                if *draft {
                    args.push("--draft");
                }
                // Its exit may follow creation. Only the independently
                // retained receipt can settle or release the attempt.
                let route = publication_route(settings, &args);
                let reconciled = reconcile_publication(path, settings, carrier, &attempt, locking)?;
                if reconciled["status"] == "pending"
                    && let Err(error) = route
                {
                    return Ok(
                        json!({"status":"pending", "attempt":attempt.attempt, "diagnostic":error.to_string()}),
                    );
                }
                return Ok(reconciled);
            }
            reconcile_publication(path, settings, carrier, &attempt, locking)
        }
        PublicationStep::Check {
            repo,
            pr,
            head,
            base,
        } => {
            crate::verify::validate_repo(repo)?;
            let (lane, approved) = carrier_members(path, &doc, carrier, repo)?;
            let Some(prior) = prior else {
                return if approved.is_empty() {
                    Ok(json!({"status":"unrecorded"}))
                } else {
                    Err(refuse("original-publication-unrecorded"))
                };
            };
            if prior.pr != Some(*pr)
                || !prior.repo.eq_ignore_ascii_case(repo)
                || lane != prior.lane
                || prior.base != *base
            {
                return Err(refuse("original-publication-mismatch"));
            }
            let pull =
                exact_pull(settings, repo, *pr).map_err(|e| delivery_refusal(carrier, &e))?;
            if pull.state != "open" || !matches_publication(&pull, &prior, head, base) {
                return Err(refuse("publication-head-unverified"));
            }
            let body = match &pull.body {
                Nullable::Present(body) => body.as_str(),
                Nullable::Absent | Nullable::Null => "",
            };
            let mut eligible = approved.clone();
            for item in approved.keys() {
                let checklist = approved_in(&doc, item)
                    .map_err(|err| delivery_refusal(item, &err))?
                    .ok_or_else(|| delivery_refusal(item, "approval-changed"))?;
                let progress = checklist
                    .read(settings, item)
                    .map_err(|err| delivery_refusal(item, &err))?;
                if progress["dropped"] == true {
                    eligible.remove(item);
                    continue;
                }
                if !checklist.evidence_bound(body) {
                    return Err(delivery_refusal(item, "publication-checklist-mismatch"));
                }
                if checklist.delivery.is_none() {
                    if legacy_delivery(path, &doc, item, &checklist)?.is_some() {
                        return Err(delivery_refusal(item, "original-delivery-exists"));
                    }
                    if progress["approved_proof_count"] != 0 || progress["merged_at"] != "" {
                        return Err(delivery_refusal(item, "legacy-proof-needs-reconciliation"));
                    }
                }
                let approved_body = progress["description"]
                    .as_str()
                    .ok_or_else(|| delivery_refusal(item, "publication-checklist-unread"))?;
                let open = crate::watch::verifying::open_branch_boxes(settings, approved_body)
                    .map_err(|err| delivery_refusal(item, err))?;
                if !open.is_empty()
                    && !matches!(approved_evidence(body, item), Evidence::Lines(lines)
                        if open.iter().all(|box_number| lines.contains_key(box_number)))
                {
                    return Err(delivery_refusal(item, "publication-branch-proof-missing"));
                }
            }
            write_fleet(path, locking, |doc| {
                let current = publication_in(doc, carrier)?;
                let (current_lane, current_members) = carrier_members(path, doc, carrier, repo)?;
                if current.as_ref() != Some(&prior)
                    || current_lane != lane
                    || current_members != approved
                {
                    return Err(refuse("publication-membership-changed"));
                }
                pin_approved(doc, &prior, *pr, head, &eligible)?;
                Ok(json!({"status":"bound", "repo":repo, "pr":pr, "approved":approved}))
            })
        }
    }
}

fn full_commit(commit: &str) -> bool {
    commit.len() == 40 && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn exact_merge(pull: &Pull) -> Option<MergeIdentity> {
    match (&pull.merged_at, &pull.merge_commit_sha) {
        (Nullable::Present(at), Nullable::Present(commit))
            if pull.state == "closed" && at.parse::<Timestamp>().is_ok() && full_commit(commit) =>
        {
            Some(MergeIdentity {
                commit: commit.clone(),
                at: at.clone(),
            })
        }
        _ => None,
    }
}

fn legacy_delivery(
    path: &Path,
    doc: &Document,
    item: &str,
    approval: &ApprovedChecklist,
) -> Result<Option<(state::BoxDelivery, Option<String>)>> {
    use agent_runtime::intent::EffectOp;
    use agent_runtime::protocol::Outcome;

    let lanes = super::lanes(path, doc)?;
    let intents = agent_runtime::journal::intents_matching(path, doc, |intent| {
        intent.op == EffectOp::CloseResources && intent.outcome == Outcome::Confirmed
    })?;
    let mut candidates = BTreeMap::new();
    for lane in lanes.iter().filter(|lane| lane.carries(item)) {
        for intent in intents.iter().filter(|intent| intent.target == lane.item) {
            let members = state::LaneMembers::of(path, intent)?;
            if members.lane_since.is_none() || members.lane_since != lane.session_since {
                continue;
            }
            if item != lane.item
                && !lane
                    .carried
                    .iter()
                    .any(|member| member.item == item && member.at <= intent.created_at)
            {
                continue;
            }
            let Some(delivery) = members.box_check_delivery else {
                continue;
            };
            let at = members.cycle.as_ref().and_then(|row| {
                (row.cycle["pr"] == delivery.pr
                    && row.cycle["repo"]
                        .as_str()
                        .is_some_and(|repo| repo.eq_ignore_ascii_case(&delivery.repo)))
                .then(|| row.cycle["stamps"]["merged"].as_str().map(str::to_owned))
                .flatten()
            });
            let Some(at) = at.filter(|at| at.parse::<Timestamp>().is_ok()) else {
                continue;
            };
            if !delivery.repo.eq_ignore_ascii_case(&approval.repo) {
                return Err(delivery_refusal(item, "legacy-repository-mismatch"));
            }
            let key = (delivery.repo.to_ascii_lowercase(), delivery.pr);
            if let Some(old) = candidates.insert(key, Some(at.clone()))
                && old.as_ref() != Some(&at)
            {
                return Err(delivery_refusal(item, "legacy-merge-conflict"));
            }
        }
    }
    if candidates.len() > 1 {
        return Err(delivery_refusal(item, "legacy-delivery-ambiguous"));
    }
    Ok(candidates
        .into_iter()
        .next()
        .map(|((repo, pr), at)| (state::BoxDelivery { repo, pr }, at)))
}

pub(crate) fn guard_close_delivery(
    doc: &Document,
    request: &super::CloseOwnedResources,
) -> Result<()> {
    let item = &request.item;
    let finished = request
        .terminal
        .as_ref()
        .is_some_and(|terminal| terminal.verdict == state::TerminalVerdict::Completed);
    if !finished
        && request.cycle.is_none()
        && request.box_check_delivery.is_none()
        && request.box_gap_delivery.is_none()
    {
        return Ok(());
    }
    let Some(approval) = approved_in(doc, item).map_err(|e| delivery_refusal(item, &e))? else {
        return Ok(());
    };
    let delivery = approval
        .delivery
        .ok_or_else(|| delivery_refusal(item, "original-delivery-unrecorded"))?;
    let merged = delivery
        .merged
        .ok_or_else(|| delivery_refusal(item, "original-merge-unconfirmed"))?;
    for observed in [&request.box_check_delivery, &request.box_gap_delivery]
        .into_iter()
        .flatten()
    {
        if !delivery.repo.eq_ignore_ascii_case(&observed.repo) || delivery.pr != observed.pr {
            return Err(delivery_refusal(item, "original-delivery-mismatch"));
        }
    }
    if let Some(row) = &request.cycle
        && (row.cycle["pr"] != delivery.pr
            || !row.cycle["repo"]
                .as_str()
                .is_some_and(|repo| delivery.repo.eq_ignore_ascii_case(repo))
            || row.cycle["stamps"]["merged"]
                .as_str()
                .and_then(|at| at.parse::<Timestamp>().ok())
                != merged.at.parse::<Timestamp>().ok())
    {
        return Err(delivery_refusal(item, "original-cycle-mismatch"));
    }
    Ok(())
}

/// Resolve the original PR and record its exact immutable merge before proof.
pub(crate) fn approved_delivery(
    settings: &Settings,
    item: &str,
    supplied: Option<(&str, u64)>,
    locking: Locking,
) -> std::result::Result<Option<ApprovedDelivery>, String> {
    let path = state::item_path(&settings.state_dir, state::FLEET_KEY);
    let Some(snapshot) = approval_snapshot(&path)? else {
        return Ok(None);
    };
    let Some(approval) = approved_in(&snapshot, item)? else {
        return Ok(None);
    };
    let matches_supplied = |repo: &str, pr| {
        supplied.is_none_or(|(given_repo, given_pr)| {
            repo.eq_ignore_ascii_case(given_repo) && pr == given_pr
        })
    };
    let (identity, legacy_at) = match &approval.delivery {
        Some(known) => {
            if !matches_supplied(&known.repo, known.pr) {
                return Err("original-delivery-mismatch".to_owned());
            }
            if known.merged.is_some() {
                return Ok(Some(known.clone()));
            }
            (
                state::BoxDelivery {
                    repo: known.repo.clone(),
                    pr: known.pr,
                },
                None,
            )
        }
        None => legacy_delivery(&path, &snapshot, item, &approval)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "original-delivery-unrecorded".to_owned())?,
    };
    if !matches_supplied(&identity.repo, identity.pr) {
        return Err("original-delivery-mismatch".to_owned());
    }
    let pull = exact_pull(settings, &identity.repo, identity.pr)?;
    let merged = exact_merge(&pull).ok_or_else(|| "original-merge-unconfirmed".to_owned())?;
    let tracker = approval.read(settings, item)?;
    let tracker_at = tracker["merged_at"].as_str().filter(|at| !at.is_empty());
    if [tracker_at, legacy_at.as_deref()]
        .into_iter()
        .flatten()
        .any(|at| at.parse::<Timestamp>().ok() != merged.at.parse::<Timestamp>().ok())
    {
        return Err("original-merge-timestamp-conflict".to_owned());
    }
    let legacy_proofs = if approval.delivery.is_none() {
        let exact_at = merged.at.parse::<Timestamp>().ok();
        let records = tracker["approved_proofs"]
            .as_object()
            .ok_or_else(|| "legacy-proof-history-unread".to_owned())?;
        Some(Value::Object(
            records
                .iter()
                .filter(|(_, record)| {
                    record["delivery"].is_null()
                        && record["merged_at"]
                            .as_str()
                            .and_then(|at| at.parse::<Timestamp>().ok())
                            == exact_at
                })
                .map(|(id, record)| (id.clone(), record.clone()))
                .collect(),
        ))
    } else {
        None
    };
    let binding = approval.binding();
    let delivery = ApprovedDelivery {
        approval: binding.clone(),
        repo: identity.repo,
        pr: identity.pr,
        head: pull.head.sha,
        merged: Some(merged),
    };
    write_fleet(&path, locking, |doc| {
        let current = approved_in(doc, item)
            .map_err(|e| delivery_refusal(item, &e))?
            .filter(|current| current.binding() == binding)
            .ok_or_else(|| delivery_refusal(item, "approval-changed"))?;
        if current.delivery != approval.delivery && current.delivery.as_ref() != Some(&delivery) {
            return Err(delivery_refusal(item, "delivery-changed"));
        }
        if current.delivery.is_none()
            && legacy_delivery(&path, doc, item, &current)
                .map_err(|e| delivery_refusal(item, &e.to_string()))?
                != Some((
                    state::BoxDelivery {
                        repo: delivery.repo.clone(),
                        pr: delivery.pr,
                    },
                    legacy_at.clone(),
                ))
        {
            return Err(delivery_refusal(item, "legacy-delivery-changed"));
        }
        let mut rows = doc.get(DECISIONS).cloned().unwrap_or(Value::Null);
        rows[item]["delivery"] = serde_json::to_value(&delivery)?;
        if current.delivery.is_none()
            && let Some(legacy_proofs) = &legacy_proofs
        {
            rows[item]["legacy_proofs"] = legacy_proofs.clone();
        }
        record::set(doc, DECISIONS, rows);
        Ok(Value::Null)
    })
    .map_err(|e| e.to_string())?;
    Ok(Some(delivery))
}

#[allow(
    clippy::disallowed_methods,
    reason = "load the approval and its independently recorded original delivery from the same fleet snapshot"
)]
fn approval_snapshot(path: &Path) -> std::result::Result<Option<Document>, String> {
    state::load(path)
        .map(|snapshot| snapshot.map(|snapshot| snapshot.doc))
        .map_err(|e| e.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
struct PendingProof {
    id: String,
    delivery: ApprovedDelivery,
    body: String,
    evidence_only: bool,
    #[serde(default)]
    confirmed: bool,
}

const PENDING: &str = "pending_proof";

fn pending_proof(doc: &Document, item: &str) -> Result<Option<PendingProof>> {
    doc.get(DECISIONS)
        .and_then(|rows| rows.get(item))
        .and_then(|row| row.get(PENDING))
        .filter(|proof| !proof.is_null())
        .map(|proof| serde_json::from_value(proof.clone()).map_err(Error::from))
        .transpose()
}

fn store_proof(doc: &mut Document, item: &str, proof: Option<&PendingProof>) -> Result<()> {
    let mut rows = doc.get(DECISIONS).cloned().unwrap_or(Value::Null);
    rows[item][PENDING] = serde_json::to_value(proof)?;
    record::set(doc, DECISIONS, rows);
    Ok(())
}

#[allow(
    clippy::disallowed_methods,
    reason = "mint an RFC 9562 UUID for the Linear mutation with the runtime's existing host random reader"
)]
fn proof_uuid() -> agent_runtime::Result<String> {
    agent_runtime::session::fresh_session_id()
}

fn linear_json(
    settings: &Settings,
    operation: &'static str,
    args: &[&str],
) -> std::result::Result<Value, String> {
    let output = run_linear(settings, operation, args).map_err(|err| err.to_string())?;
    if !output.status.success() {
        return Err(host::stderr_text(&output));
    }
    serde_json::from_slice(&output.stdout).map_err(|err| err.to_string())
}

#[derive(PartialEq, Eq)]
enum ProofRead {
    Absent,
    Confirmed,
}

fn read_proof(
    settings: &Settings,
    approval: &ApprovedChecklist,
    proof: &PendingProof,
) -> std::result::Result<ProofRead, String> {
    let got = linear_json(settings, "proof-get", &["comments", "proof-get", &proof.id])?;
    judge_proof(approval, proof, &got)
}

fn judge_proof(
    approval: &ApprovedChecklist,
    proof: &PendingProof,
    got: &Value,
) -> std::result::Result<ProofRead, String> {
    if got["status"] == "absent" {
        return Ok(ProofRead::Absent);
    }
    let comment = &got["comment"];
    let attributed = match approval.verification.kind {
        AuthorKind::Bot => comment["botActor"]["id"] == approval.verification.actor,
        AuthorKind::User => {
            comment.get("botActor") == Some(&Value::Null)
                && comment["user"]["id"] == approval.verification.actor
        }
    };
    if got["status"] != "found"
        || comment["id"] != proof.id
        || comment["issue"]["id"] != approval.uuid
        || !attributed
        || comment["body"] != format!("{}\n", proof.body)
    {
        return Err("approved-proof-readback-conflict".to_owned());
    }
    Ok(ProofRead::Confirmed)
}

fn resume_proof(
    settings: &Settings,
    item: &str,
    approval: &ApprovedChecklist,
    path: &Path,
    locking: Locking,
    run: &RunDir,
    proof: &PendingProof,
) -> std::result::Result<(), String> {
    let confirm = |now: &PendingProof| -> Result<()> {
        if now.id != proof.id || now.delivery != proof.delivery || now.body != proof.body {
            return Err(delivery_refusal(item, "pending-proof-changed"));
        }
        Ok(())
    };
    if approval.delivery.as_ref() != Some(&proof.delivery) {
        return Err("pending-proof-delivery-mismatch".to_owned());
    }
    let approval_file = approval.write(run)?;
    let tracker = linear_json(
        settings,
        "proof-item",
        &[
            "issues",
            "get",
            item,
            "--approved-triage-file",
            &approval_file,
        ],
    )?;
    if tracker["dropped"] == true {
        write_fleet(path, locking, |doc| {
            if let Some(current) = pending_proof(doc, item)? {
                confirm(&current)?;
                store_proof(doc, item, None)?;
            }
            Ok(Value::Null)
        })
        .map_err(|err| err.to_string())?;
        return Ok(());
    }
    if !proof.confirmed {
        if read_proof(settings, approval, proof)? == ProofRead::Absent {
            let body = run.dir.join("prepared-proof");
            run.write(&body, &proof.body)
                .map_err(|err| err.to_string())?;
            // Read back the preassigned identity after every attempted write,
            // even when the create adapter gives no usable reply.
            let _ = run_linear(
                settings,
                "proof-create",
                &[
                    "comments",
                    "create",
                    &approval.uuid,
                    "--id",
                    &proof.id,
                    "--body-file",
                    &body.to_string_lossy(),
                    "--no-attribution",
                ],
            );
            if read_proof(settings, approval, proof)? != ProofRead::Confirmed {
                return Err("approved-proof-unconfirmed".to_owned());
            }
        }
        write_fleet(path, locking, |doc| {
            if let Some(mut current) = pending_proof(doc, item)? {
                confirm(&current)?;
                current.confirmed = true;
                store_proof(doc, item, Some(&current))?;
            }
            Ok(Value::Null)
        })
        .map_err(|err| err.to_string())?;
    } else if read_proof(settings, approval, proof)? != ProofRead::Confirmed {
        return Err("approved-proof-readback-missing".to_owned());
    }
    if !proof.evidence_only {
        resume_tracker_state(settings, item, approval, run)?;
    }
    write_fleet(path, locking, |doc| {
        if let Some(current) = pending_proof(doc, item)? {
            confirm(&current)?;
            store_proof(doc, item, None)?;
        }
        Ok(Value::Null)
    })
    .map_err(|err| err.to_string())?;
    Ok(())
}

fn resume_tracker_state(
    settings: &Settings,
    item: &str,
    approval: &ApprovedChecklist,
    run: &RunDir,
) -> std::result::Result<(), String> {
    let file = approval.write(run)?;
    let merged = approval
        .delivery
        .as_ref()
        .and_then(|d| d.merged.as_ref())
        .ok_or_else(|| "original-merge-unconfirmed".to_owned())?;
    let reply = linear_json(
        settings,
        "proof-resume",
        &[
            "issues",
            "complete",
            item,
            "--approved-triage-file",
            &file,
            "--post-merge-at",
            &merged.at,
            "--resume-approved-proof",
        ],
    )?;
    if reply["success"] != true {
        return Err("approved-proof-state-unconfirmed".to_owned());
    }
    Ok(())
}

fn settle_approved_proof(
    settings: &Settings,
    item: &str,
    approval: &ApprovedChecklist,
    run: &RunDir,
    args: &[&str],
    evidence_only: bool,
    locking: Locking,
) -> std::result::Result<(), String> {
    let path = state::item_path(&settings.state_dir, state::FLEET_KEY);
    let doc = approval_snapshot(&path)?.ok_or_else(|| "fleet-missing".to_owned())?;
    if let Some(proof) = pending_proof(&doc, item).map_err(|err| err.to_string())? {
        resume_proof(settings, item, approval, &path, locking, run, &proof)?;
    }
    let mut prep = args.to_vec();
    prep.push("--prepare-approved-proof");
    let prepared = linear_json(settings, "proof-prepare", &prep)?;
    if prepared.is_null() {
        if !evidence_only {
            resume_tracker_state(settings, item, approval, run)?;
        }
        return Ok(());
    }
    let proof = PendingProof {
        id: proof_uuid().map_err(|err| err.to_string())?,
        delivery: approval
            .delivery
            .clone()
            .ok_or_else(|| "original-delivery-unrecorded".to_owned())?,
        body: prepared["body"]
            .as_str()
            .filter(|body| !body.is_empty())
            .ok_or_else(|| "approved-proof-preparation-unread".to_owned())?
            .to_owned(),
        evidence_only,
        confirmed: false,
    };
    let reserved = write_fleet(&path, locking, |doc| {
        let current = approved_in(doc, item)
            .map_err(|err| delivery_refusal(item, &err))?
            .filter(|current| current.binding() == approval.binding())
            .ok_or_else(|| delivery_refusal(item, "approval-changed"))?;
        if current.delivery.as_ref() != Some(&proof.delivery) {
            return Err(delivery_refusal(item, "delivery-changed"));
        }
        if let Some(standing) = pending_proof(doc, item)? {
            return Ok(serde_json::to_value(standing)?);
        }
        store_proof(doc, item, Some(&proof))?;
        Ok(serde_json::to_value(&proof)?)
    })
    .map_err(|err| err.to_string())?;
    let reserved: PendingProof = serde_json::from_value(reserved).map_err(|err| err.to_string())?;
    resume_proof(settings, item, approval, &path, locking, run, &reserved)?;
    if reserved.id != proof.id {
        return Err("approved-proof-resumed-recheck".to_owned());
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ProofDisposition {
    Met,
    Waived,
    Failed,
    Superseded,
}

impl ProofDisposition {
    fn flag(self) -> &'static str {
        match self {
            Self::Met => "--done-when-met",
            Self::Waived => "--done-when-waived",
            Self::Failed => "--done-when-failed",
            Self::Superseded => "--done-when-superseded",
        }
    }
}

pub(crate) fn settle_manual_proof(
    settings: &Settings,
    item: &str,
    approval: &ApprovedChecklist,
    proof: Option<(u64, ProofDisposition, &str)>,
    locking: Locking,
) -> std::result::Result<(), String> {
    let run = RunDir::create(&settings.state_dir).map_err(|err| err.to_string())?;
    let file = approval.write(&run)?;
    let at = approval
        .delivery
        .as_ref()
        .and_then(|d| d.merged.as_ref())
        .map(|merge| merge.at.as_str())
        .ok_or_else(|| "original-merge-unconfirmed".to_owned())?;
    let mut args = vec![
        "issues",
        "complete",
        item,
        "--approved-triage-file",
        &file,
        "--post-merge-at",
        at,
    ];
    let number;
    let evidence_path;
    if let Some((selected, disposition, evidence)) = proof {
        let path = run.dir.join("manual-evidence");
        run.write(&path, &format!("{selected}: {evidence}\n"))
            .map_err(|err| err.to_string())?;
        number = selected.to_string();
        evidence_path = path.display().to_string();
        args.extend([
            disposition.flag(),
            &number,
            "--evidence-file",
            &evidence_path,
        ]);
    }
    settle_approved_proof(settings, item, approval, &run, &args, false, locking)
}

pub(crate) fn resume_item_proof(
    settings: &Settings,
    item: &str,
    locking: Locking,
) -> std::result::Result<bool, String> {
    let path = state::item_path(&settings.state_dir, state::FLEET_KEY);
    let Some(doc) = approval_snapshot(&path)? else {
        return Ok(false);
    };
    let Some(proof) = pending_proof(&doc, item).map_err(|err| err.to_string())? else {
        return Ok(false);
    };
    let approval = approved_in(&doc, item)?.ok_or_else(|| "approval-changed".to_owned())?;
    let run = RunDir::create(&settings.state_dir).map_err(|err| err.to_string())?;
    resume_proof(settings, item, &approval, &path, locking, &run, &proof)?;
    Ok(true)
}

impl ApprovedChecklist {
    pub(crate) fn delivery(&self) -> Option<&ApprovedDelivery> {
        self.delivery.as_ref()
    }

    fn binding(&self) -> ApprovalBinding {
        ApprovalBinding {
            uuid: self.uuid.clone(),
            ask: self.ask.clone(),
            answer: self.answer.clone(),
            digest: self.verification.digest.clone(),
        }
    }

    fn evidence_bound(&self, body: &str) -> bool {
        let expected = self.binding();
        let mut bindings = body
            .lines()
            .filter_map(|line| line.strip_prefix("Approved Triage checklist: "))
            .filter_map(|line| serde_json::from_str::<ApprovalBinding>(line).ok())
            .filter(|binding| binding.uuid == expected.uuid);
        bindings.next().as_ref() == Some(&expected) && bindings.next().is_none()
    }

    fn write(&self, run: &RunDir) -> std::result::Result<String, String> {
        let file = run.dir.join("approval");
        let contents = serde_json::to_string(self).map_err(|error| error.to_string())?;
        run.write(&file, &contents)
            .map_err(|error| error.to_string())?;
        Ok(file.display().to_string())
    }

    fn read(&self, settings: &Settings, item: &str) -> std::result::Result<Value, String> {
        let run = RunDir::create(&settings.state_dir).map_err(|error| error.to_string())?;
        let file = self.write(&run)?;
        let out = run_linear(
            settings,
            "approved-checklist",
            &["issues", "get", item, "--approved-triage-file", &file],
        )
        .map_err(|error| error.to_string())?;
        if !out.status.success() {
            return Err(host::stderr_text(&out));
        }
        serde_json::from_slice(&out.stdout).map_err(|error| error.to_string())
    }

    pub(crate) fn description(
        &self,
        settings: &Settings,
        item: &str,
    ) -> std::result::Result<String, String> {
        self.read(settings, item)?["description"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "approved-triage-checklist-unread".to_owned())
    }
}

pub(crate) fn verification_approval(
    settings: &Settings,
    item: &str,
) -> std::result::Result<Option<ApprovedChecklist>, String> {
    let Some(mut approved) = approved_checklist(settings, item)? else {
        return Ok(None);
    };
    approved.delivery = approved_delivery(settings, item, None, proof_locking())?;
    Ok(Some(approved))
}

const CUTOFF_MARKER: &str = "Approved verification cutoff: ";
const ACCEPT_LATE_READING: &str = "Accept this late reading";

pub(crate) fn cutoff_binding(approval: &ApprovedChecklist, number: u64, deadline: u64) -> Value {
    json!({
        "approval": approval.binding(),
        "delivery": approval.delivery,
        "box": number,
        "deadline": agent_runtime::clock::iso_utc(deadline),
    })
}

pub(crate) fn late_ruling(
    settings: &Settings,
    item: &str,
    approval: &ApprovedChecklist,
    number: u64,
    deadline: u64,
) -> std::result::Result<Option<String>, String> {
    let expected = cutoff_binding(approval, number, deadline);
    let reach = crate::effects::fleet_mailbox(settings);
    let events = crate::mailbox::Mailbox::new(reach.mail_program)
        .events_of("overseer", &reach.mail_root)
        .map_err(|e| e.to_string())?;
    let mut answers = events.iter().filter(|answer| {
        answer.kind() == "answer"
            && answer.sender.as_deref() == Some("owner")
            && answer
                .text
                .as_deref()
                .is_some_and(|text| text.trim() == ACCEPT_LATE_READING)
            && events.iter().any(|ask| {
                ask.kind() == "ask"
                    && !ask.id().is_empty()
                    && answer.re.as_deref() == Some(ask.id())
                    && ask.to.as_deref() == Some("owner")
                    && ask.issue.as_deref() == Some(item)
                    && ask
                        .options
                        .iter()
                        .any(|option| option == ACCEPT_LATE_READING)
                    && ask.text.as_deref().is_some_and(|text| {
                        text.lines().any(|line| {
                            line.strip_prefix(CUTOFF_MARKER)
                                .and_then(|value| serde_json::from_str::<Value>(value).ok())
                                .as_ref()
                                == Some(&expected)
                        })
                    })
            })
    });
    let found = answers.next().and_then(|answer| answer.id.clone());
    if answers.next().is_some() {
        return Err("approved-late-ruling-ambiguous".to_owned());
    }
    Ok(found)
}

pub(crate) fn resume_verification_proofs(
    settings: &Settings,
) -> std::result::Result<Vec<(String, std::result::Result<(), String>)>, String> {
    let path = state::item_path(&settings.state_dir, state::FLEET_KEY);
    let Some(doc) = approval_snapshot(&path)? else {
        return Ok(Vec::new());
    };
    let Some(rows) = doc.get(DECISIONS).and_then(Value::as_object) else {
        return Ok(Vec::new());
    };
    let locking = proof_locking();
    Ok(rows
        .iter()
        .filter(|(_, row)| row.get(PENDING).is_some_and(|proof| !proof.is_null()))
        .map(|(item, _)| {
            (
                item.clone(),
                (|| {
                    let approval =
                        approved_in(&doc, item)?.ok_or_else(|| "approval-changed".to_owned())?;
                    let proof = pending_proof(&doc, item)
                        .map_err(|err| err.to_string())?
                        .ok_or_else(|| "pending-proof-changed".to_owned())?;
                    let run = RunDir::create(&settings.state_dir).map_err(|e| e.to_string())?;
                    resume_proof(settings, item, &approval, &path, locking, &run, &proof)
                })(),
            )
        })
        .collect())
}

/// Match the record policy selected by the shell's flock availability.
#[allow(
    clippy::disallowed_methods,
    reason = "select the fleet record lock shared with shell writers on this host"
)]
pub(crate) fn proof_locking() -> Locking {
    Locking {
        wait: agent_runtime::record::Wait::DEFAULT,
        mkdir_mutex: !record::flock_on_path(std::env::var_os("PATH").as_deref()),
    }
}

/// Why the close completes the boxes rather than the lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The close observed that the lane's sandbox was absent.
    SandboxGone,
    /// The lane ended. The close did not establish sandbox absence.
    LaneEnded,
}

impl Cause {
    fn word(self) -> &'static str {
        match self {
            Cause::SandboxGone => "sandbox-gone",
            Cause::LaneEnded => "lane-ended",
        }
    }
}

/// The merged pull request the item landed by.
pub struct Merged<'a> {
    pub repo: &'a str,
    pub pr: u64,
    /// A delivery named on this close can record partial evidence.
    pub explicit: bool,
}

/// The item read the completion judges: its description and state.
const BOX_ITEM: &str =
    "query BoxItem($id: String!) { issue(id: $id) { description state { name type } } }";

#[derive(Deserialize)]
struct Got {
    issue: GotIssue,
}

#[derive(Deserialize)]
struct GotIssue {
    #[serde(default)]
    description: Option<String>,
    state: GotState,
}

#[derive(Deserialize)]
struct GotState {
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct DescriptionHistory {
    issue: HistoryIssue,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryIssue {
    created_at: String,
    description: String,
    history: History,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct History {
    nodes: Vec<HistoryEdit>,
    page_info: PageInfo,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryEdit {
    created_at: String,
    updated_at: String,
    #[serde(default)]
    updated_description: Nullable<bool>,
}

/// Numbered proof is safe to apply only when the complete tracker history
/// covers the PR's opening and still names the description we numbered.
fn numbering(
    settings: &Settings,
    item: &str,
    pull: &Pull,
    merged_at: &str,
    description: &str,
) -> std::result::Result<(), &'static str> {
    let Nullable::Present(opened) = &pull.created_at else {
        return Err("boundary-unread");
    };
    let opened: Timestamp = opened.parse().map_err(|_| "boundary-unread")?;
    let merged: Timestamp = merged_at.parse().map_err(|_| "boundary-unread")?;
    if opened > merged {
        return Err("boundary-unread");
    }
    let out = run_linear(
        settings,
        "description-history",
        &["issues", "description-history", item],
    )
    .map_err(|_| "history-unread")?;
    if !out.status.success() {
        return Err("history-unread");
    }
    let read: DescriptionHistory =
        serde_json::from_slice(&out.stdout).map_err(|_| "history-unread")?;
    let issue = read.issue;
    let created: Timestamp = issue.created_at.parse().map_err(|_| "boundary-unread")?;
    if created > opened {
        return Err("boundary-unread");
    }
    if issue.history.page_info.has_next_page {
        return Err("history-unread");
    }
    if issue.description != description {
        return Err("description-edited");
    }
    for edit in issue.history.nodes {
        let at: Timestamp = edit.created_at.parse().map_err(|_| "history-unread")?;
        let updated: Timestamp = edit.updated_at.parse().map_err(|_| "history-unread")?;
        match edit.updated_description {
            Nullable::Absent => return Err("history-unread"),
            Nullable::Present(true) if at >= opened || updated >= opened => {
                return Err("description-edited");
            }
            Nullable::Null | Nullable::Present(_) => {}
        }
    }
    Ok(())
}

/// The evidence section's lines by box number, as `--evidence-file`
/// reads them: `Absent` where the body holds no heading, `Invalid` where a
/// line under it is neither blank nor `N: text`, or names a box twice.
#[derive(Debug, PartialEq, Eq)]
enum Evidence {
    Absent,
    Invalid,
    Lines(BTreeMap<u64, String>),
}

fn evidence_lines(body: &str) -> Evidence {
    evidence_section(body, HEADING)
}

fn approved_evidence(body: &str, item: &str) -> Evidence {
    let mentions = body
        .lines()
        .filter(|line| line.starts_with("Approved Triage checklist: "))
        .count();
    match evidence_section(body, &format!("{HEADING} ({item})")) {
        Evidence::Absent if mentions == 1 => evidence_lines(body),
        named => named,
    }
}

fn evidence_section(body: &str, heading: &str) -> Evidence {
    let mut lines = body.lines().map(|l| l.trim_end_matches('\r'));
    if !lines.any(|l| l.trim_end() == heading) {
        return Evidence::Absent;
    }
    let mut found = BTreeMap::new();
    for line in lines.take_while(|l| !l.starts_with('#')) {
        if line.trim().is_empty() {
            continue;
        }
        let Some((number, text)) = line.split_once(':') else {
            return Evidence::Invalid;
        };
        let text = text.trim();
        let number = match number.parse::<u64>() {
            Ok(n) if n > 0 && !number.starts_with('0') && !text.is_empty() => n,
            Ok(_) | Err(_) => return Evidence::Invalid,
        };
        if found.insert(number, text.to_owned()).is_some() {
            return Evidence::Invalid;
        }
    }
    Evidence::Lines(found)
}

fn box_list(boxes: &[u64]) -> String {
    if boxes.is_empty() {
        return "none".to_owned();
    }
    boxes
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

/// The completion's note, if owed, and any gaps the close reports. The
/// confirmed close posts the comment once it has ended the lane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Completion {
    Settled(Option<String>),
    ReportedGap {
        ticked: Option<String>,
        note: String,
        comment: String,
    },
    Supersession(SupersessionRetry),
    Unsettled {
        note: String,
        comment: Option<String>,
        may_have_written: bool,
    },
}

impl Completion {
    pub(crate) fn may_have_written(&self) -> bool {
        matches!(
            self,
            Self::Settled(Some(_))
                | Self::ReportedGap {
                    ticked: Some(_),
                    ..
                }
                | Self::Supersession(_)
                | Self::Unsettled {
                    may_have_written: true,
                    ..
                }
        )
    }
}

/// Complete `item`'s branch-provable boxes from `merged`'s evidence
/// section. A box the section gives no evidence for is named in the item's
/// comment; an item the tracker reads Done (`done`) is read by no duty
/// again, so any other completion it leaves open is named there too.
pub fn complete(
    settings: &Settings,
    gh: &Path,
    item: &str,
    merged: &Merged<'_>,
    cause: Cause,
    done: bool,
    locking: Locking,
) -> Completion {
    match settle(settings, gh, item, merged, cause, locking) {
        None => Completion::Settled(None),
        Some(Outcome::Ticked(note)) => Completion::Settled(Some(note)),
        Some(Outcome::Supersession(retry)) => Completion::Supersession(retry),
        Some(Outcome::Unevidenced {
            ticked,
            note,
            comment,
        }) if merged.explicit => Completion::ReportedGap {
            ticked,
            note,
            comment,
        },
        Some(Outcome::Unevidenced { note, comment, .. }) => Completion::Unsettled {
            note,
            comment: Some(comment),
            may_have_written: false,
        },
        Some(Outcome::Unsettled {
            note,
            may_have_written,
        }) => {
            let comment = done.then(|| {
                format!(
                    "## Done-when boxes left open at close\n\n\
                     The close completed no box of this Done item from the merged pull request \
                     {}#{}: `{note}`. No duty reads a Done item again: complete its branch-provable \
                     boxes through merge-pr's completion step.\n\n\
                     ticked-by=close cause={}\n",
                    merged.repo,
                    merged.pr,
                    cause.word()
                )
            });
            Completion::Unsettled {
                note,
                comment,
                may_have_written,
            }
        }
    }
}

/// Complete `item`'s post-merge box `number` from the watch's met reading,
/// `evidence` its Evidence line, through `issues complete`, whose own rule
/// sets the item's state; `merged_at` where the item's merge was read. The
/// note names what the completion left.
pub fn complete_reading(
    settings: &Settings,
    item: &str,
    merged_at: Option<&str>,
    number: u64,
    evidence: &str,
) -> ReadingCompletion {
    let approval = match approved_checklist(settings, item) {
        Ok(approval) => approval,
        Err(cause) => return ReadingCompletion::Pending(cause),
    };
    if approval.is_some() {
        return ReadingCompletion::Pending("approved-reading-needs-bound-deadline".to_owned());
    }
    complete_reading_with_approval(settings, item, merged_at, number, evidence, None)
}

pub(crate) fn complete_reading_with_approval(
    settings: &Settings,
    item: &str,
    merged_at: Option<&str>,
    number: u64,
    evidence: &str,
    approval: Option<&ApprovedChecklist>,
) -> ReadingCompletion {
    let run = match RunDir::create(&settings.state_dir) {
        Ok(run) => run,
        Err(e) => {
            return ReadingCompletion::Known(format!(
                "boxes-unticked cause=run-dir-failed error={e}"
            ));
        }
    };
    let file = run.dir.join("evidence");
    if let Err(e) = run.write(&file, &format!("{number}: {evidence}\n")) {
        return ReadingCompletion::Known(format!(
            "boxes-unticked cause=evidence-unwritten error={e}"
        ));
    }
    let number = number.to_string();
    let file = file.display().to_string();
    let mut args = vec!["issues", "complete", item];
    let approval_file = match approval.map(|scope| scope.write(&run)).transpose() {
        Ok(file) => file,
        Err(cause) => {
            return ReadingCompletion::Pending(format!("approved-triage-checklist: {cause}"));
        }
    };
    if let Some(file) = &approval_file {
        args.extend(["--approved-triage-file", file]);
    }
    if let Some(at) = merged_at {
        args.extend(["--post-merge-at", at]);
    }
    args.extend(["--done-when-met", &number, "--evidence-file", &file]);
    if let Some(approval) = approval {
        return match settle_approved_proof(
            settings,
            item,
            approval,
            &run,
            &args,
            false,
            proof_locking(),
        ) {
            Ok(()) => ReadingCompletion::Known(format!("boxes-ticked by=watch boxes={number}")),
            Err(cause) => ReadingCompletion::Pending(cause),
        };
    }
    match run_linear(settings, "complete", &args) {
        Ok(out) if out.status.success() => {
            ReadingCompletion::Known(format!("boxes-ticked by=watch boxes={number}"))
        }
        Ok(out) => {
            let stderr = host::stderr_text(&out);
            match SupersessionRetry::of(&stderr, out.status.code()) {
                Some(retry) => ReadingCompletion::Pending(retry.cause),
                None if stderr
                    .lines()
                    .any(|line| line.starts_with(WRITE_UNCONFIRMED)) =>
                {
                    ReadingCompletion::Pending("boxes-unknown cause=unconfirmed".to_owned())
                }
                None => ReadingCompletion::Known(completion_note(&stderr, out.status.code())),
            }
        }
        Err(agent_runtime::Error::NotStarted { .. }) => {
            ReadingCompletion::Known("boxes-unticked cause=tracker-unstarted".to_owned())
        }
        Err(_) => ReadingCompletion::Pending("boxes-unknown cause=unanswered".to_owned()),
    }
}

pub enum ReadingCompletion {
    Known(String),
    Pending(String),
}

/// The item's one comment, `text`: `posted`, `failed` or `unknown`.
pub fn post(settings: &Settings, item: &str, text: &str) -> &'static str {
    match RunDir::create(&settings.state_dir) {
        Ok(run) => post_comment(settings, &run, item, text),
        Err(_) => "failed",
    }
}

/// What a completion read.
enum Outcome {
    /// The boxes ticked.
    Ticked(String),
    Supersession(SupersessionRetry),
    /// The boxes ticked, if any, and the gaps named in the close comment.
    Unevidenced {
        ticked: Option<String>,
        note: String,
        comment: String,
    },
    /// Boxes left unticked, held or unknown.
    Unsettled {
        note: String,
        may_have_written: bool,
    },
}

fn manual_matching(
    merged: &Merged<'_>,
    open: &[u64],
    published: &BTreeMap<u64, String>,
    reason: &str,
) -> Outcome {
    let numbers = box_list(&published.keys().copied().collect::<Vec<_>>());
    let open = box_list(open);
    Outcome::Unevidenced {
        ticked: None,
        note: format!("boxes-unticked cause=evidence-{reason} boxes={open} manual-match={numbers}"),
        comment: format!(
            "## Done-when evidence needs manual matching\n\n\
             The close could not verify checklist numbering against {}#{} (`{reason}`).\n\n\
             - Numbered proofs to match manually: {numbers}\n\
             - Boxes missing proof at the checklist read: {open}\n\n\
             A box without evidence may already be checked.\n",
            merged.repo, merged.pr
        ),
    }
}

fn settle(
    settings: &Settings,
    gh: &Path,
    item: &str,
    merged: &Merged<'_>,
    cause: Cause,
    locking: Locking,
) -> Option<Outcome> {
    let unsettled = |note: &str| {
        Some(Outcome::Unsettled {
            note: note.to_owned(),
            may_have_written: false,
        })
    };
    let variables = serde_json::json!({ "id": item }).to_string();
    let read = [
        "graphql",
        "--query",
        BOX_ITEM,
        "--variables",
        variables.as_str(),
    ];
    let got = match run_linear(settings, "get", &read) {
        Ok(out) if out.status.success() => serde_json::from_slice::<Got>(&out.stdout).ok(),
        Ok(_) | Err(_) => None,
    };
    let Some(Got { issue }) = got else {
        return unsettled("boxes-unticked cause=item-unread");
    };
    let mut approval = match approved_checklist(settings, item) {
        Ok(approval) => approval,
        Err(cause) => return unsettled(&format!("boxes-unticked cause={cause}")),
    };
    if let Some(approval) = &mut approval {
        if matches!(issue.state.kind.as_str(), "canceled" | "duplicate") {
            return None;
        }
        match approved_delivery(settings, item, Some((merged.repo, merged.pr)), locking) {
            Ok(Some(delivery)) => approval.delivery = Some(delivery),
            Ok(None) => return unsettled("boxes-unticked cause=approval-changed"),
            Err(cause) => return unsettled(&format!("boxes-unticked cause={cause}")),
        }
    }
    let description = match &approval {
        Some(approval) => match approval.description(settings, item) {
            Ok(description) => description,
            Err(cause) => return unsettled(&format!("boxes-unticked cause={cause}")),
        },
        None => issue.description.unwrap_or_default(),
    };
    let open = match crate::watch::verifying::open_branch_boxes(settings, &description) {
        Ok(open) => open,
        Err(cause) => return unsettled(&format!("boxes-unticked cause={cause}")),
    };
    if open.is_empty() && approval.is_none() {
        if issue.state.kind == "completed" {
            return None;
        }
        let roles = match run_linear(settings, "roles", &WORKFLOW_ROLES) {
            Ok(out) if out.status.success() => {
                serde_json::from_slice::<WorkflowRoles>(&out.stdout).ok()
            }
            Ok(_) | Err(_) => None,
        };
        let Some(roles) = roles else {
            return unsettled("boxes-unticked cause=roles-unread");
        };
        if issue.state.name == roles.states.verifying {
            return None;
        }
    }
    let path = format!("repos/{}/pulls/{}", merged.repo, merged.pr);
    let reader = if approval.is_some() {
        match project_github(settings, gh) {
            Ok(reader) => reader,
            Err(_) => return unsettled("boxes-unticked cause=pr-auth-unread"),
        }
    } else {
        crate::watch::github::handle(gh)
    };
    let pull = match reader.object::<Pull>(TAG, &path) {
        Ok(Some(pull)) => pull,
        Ok(None) => return unsettled("boxes-unticked cause=pr-missing"),
        Err(_) => return unsettled("boxes-unticked cause=pr-unread"),
    };
    let Nullable::Present(merged_at) = &pull.merged_at else {
        return unsettled("boxes-unticked cause=pr-unmerged");
    };
    let body = match &pull.body {
        Nullable::Present(body) => body.as_str(),
        Nullable::Absent | Nullable::Null => "",
    };
    if let Some(approval) = &approval
        && approval.delivery.as_ref().and_then(|d| d.merged.as_ref()) != exact_merge(&pull).as_ref()
    {
        return unsettled("boxes-unticked cause=original-merge-changed");
    }
    let evidence = if approval.is_some() {
        approved_evidence(body, item)
    } else {
        match evidence_section(body, &format!("{HEADING} ({item})")) {
            Evidence::Absent => evidence_lines(body),
            named => named,
        }
    };
    let (word, lines) = match evidence {
        Evidence::Absent => ("evidence-absent", BTreeMap::new()),
        Evidence::Invalid => ("evidence-invalid", BTreeMap::new()),
        Evidence::Lines(lines) => ("evidence-partial", lines),
    };
    if let Some(approval) = &approval {
        if !approval.repo.eq_ignore_ascii_case(merged.repo) || !approval.evidence_bound(body) {
            return unsettled("boxes-unticked cause=approved-triage-checklist-changed");
        }
    } else if merged.explicit
        && !lines.is_empty()
        && let Err(reason) = numbering(settings, item, &pull, merged_at, &description)
    {
        return Some(manual_matching(merged, &open, &lines, reason));
    }
    let (with, without): (Vec<u64>, Vec<u64>) = open.iter().partition(|b| lines.contains_key(b));
    let gap = |ticked| {
        let action = if !merged.explicit {
            "`issues complete` ticks every open branch-provable box or none."
        } else {
            "The close records the proofs it finds."
        };
        let comment = format!(
            "## Done-when evidence missing at close\n\n\
             The merged pull request {}#{} gives no usable `{HEADING}` line for the listed boxes. {action}\n\n\
             - Boxes with evidence: {}\n\
             - Boxes without evidence: {}\n\n\
             A box without evidence may already be checked.\n\n\
             ticked-by=close cause={}\n",
            merged.repo,
            merged.pr,
            box_list(&with),
            box_list(&without),
            cause.word()
        );
        Some(Outcome::Unevidenced {
            ticked,
            note: format!("boxes-unticked cause={word} boxes={}", box_list(&without)),
            comment,
        })
    };
    let partial = !without.is_empty();
    if partial && (!merged.explicit || with.is_empty()) {
        if approval.is_some() {
            return unsettled("boxes-unticked cause=approved-triage-proof-missing");
        }
        return gap(None);
    }
    let run = match RunDir::create(&settings.state_dir) {
        Ok(run) => run,
        Err(e) => return unsettled(&format!("boxes-unticked cause=run-dir-failed error={e}")),
    };
    let merge = match &pull.merge_commit_sha {
        Nullable::Present(sha) => format!(" as {sha}"),
        Nullable::Absent | Nullable::Null => String::new(),
    };
    let proof: String = with
        .iter()
        .map(|b| {
            format!(
                "{b}: {} (merged{merge} in {}#{}; ticked-by=close cause={})\n",
                lines[b],
                merged.repo,
                merged.pr,
                cause.word()
            )
        })
        .collect();
    let mut args = vec!["issues".to_owned(), "complete".to_owned(), item.to_owned()];
    if let Some(approval) = &approval {
        match approval.write(&run) {
            Ok(file) => args.extend(["--approved-triage-file".to_owned(), file]),
            Err(cause) => return unsettled(&format!("boxes-unticked cause={cause}")),
        }
    }
    if partial {
        args.push("--record-evidence-only".to_owned());
    } else {
        args.extend(["--post-merge-at".to_owned(), merged_at.clone()]);
    }
    if !with.is_empty() {
        let file = run.dir.join("evidence");
        if let Err(e) = run.write(&file, &proof) {
            return unsettled(&format!(
                "boxes-unticked cause=evidence-unwritten error={e}"
            ));
        }
        args.extend([
            "--done-when-met".to_owned(),
            box_list(&with),
            "--evidence-file".to_owned(),
            file.display().to_string(),
        ]);
        if merged.explicit && approval.is_none() {
            let snapshot = run.dir.join("description");
            if let Err(e) = run.write(&snapshot, &description) {
                return unsettled(&format!(
                    "boxes-unticked cause=description-snapshot-unwritten error={e}"
                ));
            }
            args.extend([
                "--expected-description-file".to_owned(),
                snapshot.display().to_string(),
            ]);
        }
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Some(approval) = &approval {
        return Some(
            match settle_approved_proof(settings, item, approval, &run, &args, partial, locking) {
                Ok(()) if partial => Outcome::Unsettled {
                    note: "boxes-unticked cause=approved-triage-proof-incomplete".to_owned(),
                    may_have_written: true,
                },
                Ok(()) => Outcome::Ticked(format!(
                    "boxes-ticked by=close cause={} boxes={}",
                    cause.word(),
                    box_list(&with)
                )),
                Err(cause) => Outcome::Unsettled {
                    note: format!("boxes-unticked cause={cause}"),
                    may_have_written: true,
                },
            },
        );
    }
    match run_linear(settings, "complete", &args) {
        Ok(out) if out.status.success() => {
            let ticked = format!(
                "boxes-ticked by=close cause={} boxes={}",
                cause.word(),
                box_list(&with)
            );
            if partial {
                gap(Some(ticked))
            } else {
                Some(Outcome::Ticked(ticked))
            }
        }
        Ok(out) => {
            let stderr = host::stderr_text(&out);
            if merged.explicit
                && diagnostic(&stderr, |key| key == "done-when-description-changed").is_some()
            {
                return Some(manual_matching(merged, &open, &lines, "description-edited"));
            }
            match SupersessionRetry::of(&stderr, out.status.code()) {
                Some(retry) => Some(Outcome::Supersession(retry)),
                None => Some(Outcome::Unsettled {
                    note: completion_note(&stderr, out.status.code()),
                    may_have_written: true,
                }),
            }
        }
        Err(agent_runtime::Error::NotStarted { .. }) => {
            unsettled("boxes-unticked cause=tracker-unstarted")
        }
        // Started with no answer: the item may have moved.
        Err(_) => Some(Outcome::Unsettled {
            note: "boxes-unknown cause=unanswered".to_owned(),
            may_have_written: true,
        }),
    }
}

/// The Done transition has landed. Its remaining effect carries no input file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupersessionRetry {
    pub cause: String,
}

fn diagnostic(stderr: &str, matches: impl Fn(&str) -> bool) -> Option<String> {
    stderr.lines().find_map(|line| {
        let value: serde_json::Value = serde_json::from_str(line).ok()?;
        value["error"].as_str().filter(|key| matches(key))?;
        Some(line.to_owned())
    })
}

impl SupersessionRetry {
    fn of(stderr: &str, code: Option<i32>) -> Option<Self> {
        diagnostic(stderr, |key| key == "supersession-incomplete")?;
        Some(Self {
            cause: supersession_cause(stderr, code),
        })
    }
}

fn supersession_cause(stderr: &str, code: Option<i32>) -> String {
    let outer = diagnostic(stderr, |key| {
        key.starts_with("supersession-") && key != "supersession-incomplete"
    });
    let inner = stderr
        .lines()
        .find(|line| line.starts_with(WRITE_UNCONFIRMED))
        .map(str::to_owned)
        .or_else(|| diagnostic(stderr, |key| !key.starts_with("supersession-")));
    match (outer, inner) {
        (Some(outer), Some(inner)) => format!("{outer} cause={inner}"),
        (Some(cause), None) | (None, Some(cause)) => cause,
        (None, None) => completion_note(stderr, code),
    }
}

pub(crate) enum Supersession {
    Settled,
    NotDone,
    Unsettled(String),
}

pub(crate) fn retry_supersession(settings: &Settings, item: &str) -> Supersession {
    match run_linear(
        settings,
        "retry-supersession",
        &["issues", "complete", item, "--retry-supersession"],
    ) {
        Ok(out) if out.status.success() => Supersession::Settled,
        Ok(out) => {
            let stderr = host::stderr_text(&out);
            if diagnostic(&stderr, |key| key == "supersession-retry-not-done").is_some() {
                return Supersession::NotDone;
            }
            Supersession::Unsettled(supersession_cause(&stderr, out.status.code()))
        }
        Err(e) => Supersession::Unsettled(e.to_string()),
    }
}

/// The line the linear package prints for a write Linear may have applied:
/// a 5xx or a lost answer (`lib/common.sh` `linear_retry_wait`).
const WRITE_UNCONFIRMED: &str = "linear-http: write=unconfirmed";

/// The note a completion the tracker CLI refused leaves: a write Linear
/// may have applied, the checklist's own refusal with the boxes it names, a
/// quota hold, or the exit.
fn completion_note(stderr: &str, code: Option<i32>) -> String {
    if stderr.lines().any(|l| l.starts_with(WRITE_UNCONFIRMED)) {
        return "boxes-unknown cause=unconfirmed".to_owned();
    }
    if let Some((_, reset)) = Quota::receipt_resets(stderr) {
        return format!("boxes-held cause=quota reset={reset}");
    }
    let checklist = stderr
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find(|v| v["error"] == "post-merge-checklist");
    if let Some(refusal) = checklist {
        let mut boxes: Vec<u64> = ["unmet_branch_boxes", "missing_evidence_boxes"]
            .iter()
            .filter_map(|key| refusal[*key].as_array())
            .flatten()
            .filter_map(serde_json::Value::as_u64)
            .collect();
        boxes.sort_unstable();
        boxes.dedup();
        return format!(
            "boxes-unticked cause=post-merge-checklist boxes={}",
            box_list(&boxes)
        );
    }
    format!(
        "boxes-unticked cause=completion-failed exit={}",
        code.map_or_else(|| "signal".to_owned(), |c| c.to_string())
    )
}

#[derive(Deserialize)]
struct CommentReceipt {
    success: bool,
}

/// The one comment on the item: `posted`, `failed`, or `unknown` where the
/// call started and gave no answer or the package reads the write as one
/// Linear may have applied.
fn post_comment(settings: &Settings, run: &RunDir, item: &str, text: &str) -> &'static str {
    let file = run.dir.join("comment.md");
    if run.write(&file, text).is_err() {
        return "failed";
    }
    let file = file.display().to_string();
    match run_linear(
        settings,
        "comment",
        &["comments", "create", item, "--body-file", &file],
    ) {
        Ok(out) if out.status.success() => {
            match serde_json::from_slice::<CommentReceipt>(&out.stdout) {
                Ok(CommentReceipt { success: true }) => "posted",
                Ok(CommentReceipt { success: false }) => "failed",
                Err(_) => "unknown",
            }
        }
        Ok(out)
            if host::stderr_text(&out)
                .lines()
                .any(|l| l.starts_with(WRITE_UNCONFIRMED)) =>
        {
            "unknown"
        }
        Ok(_) | Err(agent_runtime::Error::NotStarted { .. }) => "failed",
        Err(_) => "unknown",
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "the tracker calls for a merged item's boxes through the one runner: the close's item read, the team's role names, a completion and one comment"
)]
fn run_linear(
    settings: &Settings,
    operation: &'static str,
    args: &[&str],
) -> agent_runtime::Result<std::process::Output> {
    host::run_tagged(
        TAG,
        "linear",
        &settings.reads.tracker_cli,
        operation,
        args,
        BOUND,
    )
}

/// The completion's own input files under the state directory, removed
/// when it ends.
struct RunDir {
    dir: PathBuf,
    _temp: tempfile::TempDir,
}

impl RunDir {
    #[allow(
        clippy::disallowed_methods,
        reason = "the close's own run directory for the completion's inputs, created exclusively under the state directory"
    )]
    fn create(state_dir: &Path) -> std::io::Result<RunDir> {
        let temp = tempfile::Builder::new()
            .prefix("close-boxes.")
            .tempdir_in(state_dir)?;
        Ok(RunDir {
            dir: temp.path().to_path_buf(),
            _temp: temp,
        })
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the close's own input file in its run directory"
    )]
    fn write(&self, path: &Path, text: &str) -> std::io::Result<()> {
        std::fs::write(path, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approval_row(uuid: &str) -> Value {
        json!({
            "uuid": uuid, "phase": "verified",
            "launch": {
                "kind":"approved", "ask":"ask", "answer":"answer",
                "body":"## Done when\n- [ ] approved check", "repo":"owner/repo",
                "number":1, "verification":{"actor":"app-id","kind":"bot","digest":"a".repeat(64)}
            }
        })
    }

    #[test]
    fn approved_members_keep_the_exact_pr_through_fix_pushes() {
        let mut doc = Document::new();
        record::set(
            &mut doc,
            DECISIONS,
            json!({
                "KEN-1":approval_row("carrier"),"KEN-2":approval_row("joined")
            }),
        );
        let members = ["KEN-1", "KEN-2"]
            .into_iter()
            .map(|item| {
                (
                    item.to_owned(),
                    approved_in(&doc, item).unwrap().unwrap().binding(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let publication = Publication {
            attempt: "first-attempt".into(),
            repo: "owner/repo".into(),
            branch: "ken-1".into(),
            base: "main".into(),
            head: "a".repeat(40),
            lane: Some("lane-attempt".into()),
            approved: members.clone(),
            pr: Some(42),
        };
        pin_approved(&mut doc, &publication, 42, &publication.head, &members).unwrap();
        let fix = "b".repeat(40);
        pin_approved(&mut doc, &publication, 42, &fix, &members).unwrap();
        let before = doc.clone();
        assert!(pin_approved(&mut doc, &publication, 43, &fix, &members).is_err());
        assert_eq!(doc, before);
        for item in members.keys() {
            let kept = approved_in(&doc, item).unwrap().unwrap().delivery.unwrap();
            assert_eq!((kept.pr, kept.head.as_str()), (42, fix.as_str()));
        }
        let mut rows = doc[DECISIONS].clone();
        rows["KEN-2"]["delivery"]["pr"] = json!(43);
        record::set(&mut doc, DECISIONS, rows);
        assert!(check_owned(&before, &doc).is_err());
    }

    #[test]
    fn a_pending_proof_checks_the_uuid_body_issue_and_bot_actor() {
        let mut doc = Document::new();
        record::set(&mut doc, DECISIONS, json!({"KEN-2":approval_row("joined")}));
        let approval = approved_in(&doc, "KEN-2").unwrap().unwrap();
        let pending = PendingProof {
            id: "2547878a-8ea2-4503-82bd-d2cdba6acb1a".to_owned(),
            delivery: ApprovedDelivery {
                approval: approval.binding(),
                repo: "owner/repo".to_owned(),
                pr: 42,
                head: "a".repeat(40),
                merged: None,
            },
            body: "the prepared proof".to_owned(),
            evidence_only: false,
            confirmed: false,
        };
        let found = json!({"status":"found", "comment":{
            "id":pending.id, "body":"the prepared proof\n",
            "issue":{"id":approval.uuid}, "user":null, "botActor":{"id":"app-id"},
        }});
        assert!(matches!(
            judge_proof(&approval, &pending, &json!({"status":"absent"})),
            Ok(ProofRead::Absent)
        ));
        assert!(matches!(
            judge_proof(&approval, &pending, &found),
            Ok(ProofRead::Confirmed)
        ));
        for (pointer, value) in [
            ("/comment/id", json!("other-comment")),
            ("/comment/body", json!("edited proof")),
            ("/comment/issue/id", json!("other-item")),
            ("/comment/botActor/id", json!("other-actor")),
        ] {
            let mut changed = found.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            assert!(
                judge_proof(&approval, &pending, &changed).is_err(),
                "{pointer}"
            );
        }
        assert!(judge_proof(&approval, &pending, &json!({"status":"unread"})).is_err());
    }

    #[test]
    fn numbered_pr_evidence_requires_the_exact_approved_checklist() {
        let digest = "a".repeat(64);
        let approval: ApprovedChecklist = serde_json::from_value(serde_json::json!({
            "uuid": "approved-mirror", "ask": "owner-ask", "answer": "owner-answer",
            "body": "## Done when\n- [ ] approved check", "repo": "owner/repo", "number": 42,
            "verification": {"actor": "fleet-app", "kind": "bot", "digest": digest}
        }))
        .unwrap();
        let binding = serde_json::json!({
            "uuid": "approved-mirror", "ask": "owner-ask", "answer": "owner-answer", "digest": digest
        });
        let numbered = "## Done-when evidence\n1: observed\n";
        let bound = format!("Approved Triage checklist: {binding}\n\n{numbered}");
        assert!(approval.evidence_bound(&bound));
        assert!(!approval.evidence_bound(numbered));
        assert!(!approval.evidence_bound(&bound.replace("owner-answer", "different-answer")));
        assert!(!approval.evidence_bound(&bound.replace(&digest, &"b".repeat(64))));
        assert!(!approval.evidence_bound(&format!("{bound}\n{bound}")));
    }

    /// The section's lines as `--evidence-file` takes them, read to the
    /// next heading.
    #[test]
    fn the_evidence_section_reads_as_the_evidence_file_form() {
        let lines = |pairs: &[(u64, &str)]| {
            Evidence::Lines(pairs.iter().map(|(n, t)| (*n, (*t).to_owned())).collect())
        };
        let rows = [
            ("## Summary\n- x\n", Evidence::Absent),
            (
                "## Summary\n\n## Done-when evidence\n1: a test\n\n2:  b test \n## Test Plan\n3: not this\n",
                lines(&[(1, "a test"), (2, "b test")]),
            ),
            ("## Done-when evidence\r\n1: a\r\n", lines(&[(1, "a")])),
            ("## Done-when evidence\n", lines(&[])),
            ("## Done-when evidence\n- 1: a\n", Evidence::Invalid),
            ("## Done-when evidence\n1:\n", Evidence::Invalid),
            ("## Done-when evidence\n0: a\n", Evidence::Invalid),
            ("## Done-when evidence\n01: a\n", Evidence::Invalid),
            ("## Done-when evidence\n1: a\n1: b\n", Evidence::Invalid),
        ];
        for (body, want) in rows {
            assert_eq!(evidence_lines(body), want, "{body:?}");
        }
    }
}
