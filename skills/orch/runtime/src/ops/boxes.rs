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
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::settings::Settings;
use crate::state::{self, BoxDelivery};
use crate::verify::wire::{Nullable, PageInfo, Pull};
use crate::watch::tracker::{Quota, WORKFLOW_ROLES, WorkflowRoles};

/// The heading the lane writes its evidence under, in the pull request
/// body `submit-pr.md` § 2 step 3 builds.
pub const HEADING: &str = "## Done-when evidence";

const TAG: &str = "close-boxes";
const BOUND: Duration = Duration::from_secs(120);
pub(crate) const APPROVED_DELIVERY_RECORD_MISSING: &str = "approved-delivery-record-missing";

/// The immutable approval for the mirrored issue. The tracker adapter
/// checks its live UUID, GitHub link and digest before using it.
#[derive(Deserialize, Serialize)]
pub struct ApprovedChecklist {
    pub uuid: String,
    ask: String,
    answer: String,
    pub body: String,
    repo: String,
    number: u64,
    verification: VerificationAuthor,
}

#[derive(Deserialize, Serialize)]
struct VerificationAuthor {
    actor: String,
    kind: AuthorKind,
    digest: String,
}

#[derive(Deserialize, Serialize)]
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
    let Some(decisions) = snapshot
        .doc
        .get("triage_decisions")
        .filter(|v| !v.is_null())
    else {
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
    Ok(Some(approved))
}

impl ApprovedChecklist {
    pub(crate) fn landing(
        &self,
        settings: &Settings,
        item: &str,
    ) -> Result<ApprovedLanding, DeliveryError> {
        use DeliveryError::{Refused, Unread};
        let path = state::item_path(&settings.state_dir, state::FLEET_KEY);
        let fleet =
            crate::watch::lanes::read_fleet(&path).map_err(|error| Unread(error.to_string()))?;
        let mut lanes = fleet.lanes.iter().filter(|lane| lane.carries(item));
        let lane = lanes.next();
        if lanes.next().is_some() {
            return Err(Refused("approved-delivery-membership-ambiguous"));
        }
        if lane.is_some_and(|lane| shares_delivery(lane, item))
            || fleet.fleet_log.iter().any(|row| {
                row["kind"] == "cycle"
                    && row["delivery"]["carried_items"]
                        .as_array()
                        .is_some_and(|items| {
                            items.iter().any(|carried| carried == item)
                                || !items.is_empty() && row["item"] == item
                        })
            })
        {
            // A close records the selected delivery, which may be a replacement.
            return Err(Refused(APPROVED_DELIVERY_RECORD_MISSING));
        }
        let workflow = StandaloneWorkflow {
            settings,
            fleet: &path,
            lane,
            item,
            repo: &self.repo,
        };
        if let Some(proof) = workflow.proof(&fleet.fleet_log)? {
            return Ok(proof);
        }
        if lane.is_some() {
            return Err(Refused(APPROVED_DELIVERY_RECORD_MISSING));
        }
        Err(Refused("approved-delivery-membership-missing"))
    }

    pub(crate) fn check_repo(&self, repo: &str) -> Result<(), &'static str> {
        if self.repo.eq_ignore_ascii_case(repo) {
            Ok(())
        } else {
            Err("approved-delivery-candidate-mismatch")
        }
    }

    fn evidence_bound(&self, body: &str) -> bool {
        let expected = serde_json::json!({
            "uuid": self.uuid, "ask": self.ask, "answer": self.answer,
            "digest": self.verification.digest,
        });
        let mut bindings = body
            .lines()
            .filter_map(|line| line.strip_prefix("Approved Triage checklist: "));
        bindings
            .next()
            .and_then(|line| serde_json::from_str::<Value>(line).ok())
            == Some(expected)
            && bindings.next().is_none()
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

    pub(crate) fn require_complete(
        &self,
        settings: &Settings,
        item: &str,
    ) -> std::result::Result<(), String> {
        if self.read(settings, item)?["completion_state"] != "Done" {
            return Err("approved-triage-checklist-open".to_owned());
        }
        Ok(())
    }
}

fn shares_delivery(lane: &state::Lane, item: &str) -> bool {
    lane.carries(item) && (lane.item != item || !lane.carried.is_empty())
}

pub(crate) enum DeliveryError {
    Refused(&'static str),
    Unread(String),
}

impl DeliveryError {
    fn cause(&self) -> &str {
        match self {
            Self::Refused(cause) => cause,
            Self::Unread(cause) => cause,
        }
    }
}

pub(crate) struct ApprovedLanding {
    publication: StandalonePublication,
    archived: Option<ArchivedMerge>,
}

struct StandalonePublication {
    repo: String,
    pr: Option<u64>,
    branch: String,
    head: String,
}

struct ArchivedMerge {
    delivery: BoxDelivery,
    closed_at: Option<Timestamp>,
    merged_at: Option<u64>,
}

impl ApprovedLanding {
    pub(crate) fn confirm_merge<'a>(
        &self,
        repo: &str,
        pr: u64,
        pull: &'a Pull,
    ) -> Result<&'a str, &'static str> {
        let publication = &self.publication;
        if !publication.repo.eq_ignore_ascii_case(repo)
            || publication.pr.is_some_and(|recorded| recorded != pr)
            || pull.head.branch != publication.branch
            || pull.head.sha != publication.head
            || !matches!(&pull.head.repo, Nullable::Present(source) if source.full_name.eq_ignore_ascii_case(repo))
            || self.archived.as_ref().is_some_and(|record| {
                record.delivery.pr != pr || !record.delivery.repo.eq_ignore_ascii_case(repo)
            })
        {
            return Err("approved-delivery-candidate-mismatch");
        }
        let unread = "approved-delivery-merge-unread";
        let Nullable::Present(merged_at) = &pull.merged_at else {
            return Err(unread);
        };
        let epoch = merged_at.parse::<Timestamp>().map_err(|_| unread)?;
        if pull.number != pr
            || pull.state != "closed"
            || self.archived.as_ref().is_some_and(|record| {
                record.closed_at.is_some_and(|closed_at| epoch > closed_at)
                    || record.merged_at.is_some_and(|merged_at| {
                        u64::try_from(epoch.as_second()).ok() != Some(merged_at)
                    })
            })
        {
            return Err(unread);
        }
        Ok(merged_at)
    }
}

fn standalone_route(
    doc: &serde_json::Map<String, Value>,
    item: &str,
    micro_root: Option<&Path>,
) -> bool {
    let branch = doc.get("branch").and_then(Value::as_str);
    let worktree = doc.get("worktree").and_then(Value::as_str).map(Path::new);
    doc.get("issue_id").and_then(Value::as_str) == Some(item)
        && branch.is_some_and(|s| !s.is_empty())
        && match doc.get("tier").and_then(Value::as_str) {
            Some("standard" | "small") => worktree.is_some_and(Path::is_absolute),
            Some("micro") => {
                worktree
                    .is_some_and(|worktree| worktree.is_absolute() && Some(worktree) == micro_root)
                    && branch == Some(item.to_ascii_lowercase().as_str())
            }
            Some(_) | None => false,
        }
}

struct StandaloneWorkflow<'a> {
    settings: &'a Settings,
    fleet: &'a Path,
    lane: Option<&'a state::Lane>,
    item: &'a str,
    repo: &'a str,
}

enum WorkflowProof {
    Live(ApprovedLanding),
    Saved {
        clone: PathBuf,
        archived: ArchivedMerge,
    },
}

impl StandaloneWorkflow<'_> {
    fn hosted(&self) -> Option<&state::Lane> {
        self.lane
            .filter(|lane| crate::watch::hosted::host_of(lane) != "local")
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "resolve a live connected checkout or the recorded common checkout for its saved workflow"
    )]
    fn dirs(&self) -> Result<Option<(PathBuf, PathBuf)>, DeliveryError> {
        let settings = self.settings;
        if let Some(lane) = self.hosted() {
            if lane.kind.as_deref() == Some(super::CLOUD_KIND) {
                return Ok(None);
            }
            return super::cycle::hosted_workflow_dirs(settings, self.fleet, lane)
                .map_err(DeliveryError::Unread);
        }
        if let Some(root) = self
            .lane
            .and_then(|lane| lane.mail_root.as_deref())
            .map(Path::new)
        {
            let checkout = if root.is_dir() {
                Some(root.to_path_buf())
            } else {
                crate::watch::hosted::retained_clone(self.fleet, self.item)
                    .map_err(DeliveryError::Unread)?
            };
            if let Some(checkout) = checkout {
                let dir = crate::watch::lanes::local_state_dir(
                    &checkout,
                    &settings.roots.project,
                    &settings.state_dir,
                )
                .map_err(DeliveryError::Unread)?;
                let common = agent_runtime::settings::roots(&checkout)
                    .map_err(|error| DeliveryError::Unread(error.to_string()))?
                    .common;
                return Ok(Some((dir, common)));
            }
        }
        Ok(Some((
            settings.state_dir.clone(),
            settings.roots.common.clone(),
        )))
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "read the exact item's workflow or its existing close-out receipt"
    )]
    fn read(&self, path: &Path) -> Result<Option<serde_json::Map<String, Value>>, DeliveryError> {
        if let Some(lane) = self.hosted() {
            return super::cycle::hosted_workflow_doc(self.settings, lane, path)
                .map_err(DeliveryError::Unread);
        }
        state::load(path)
            .map(|record| record.map(|snapshot| snapshot.doc))
            .map_err(|error| DeliveryError::Unread(error.to_string()))
    }

    fn publication(
        &self,
        doc: &serde_json::Map<String, Value>,
        archived: Option<ArchivedMerge>,
    ) -> Result<ApprovedLanding, DeliveryError> {
        let micro_root = self
            .lane
            .and_then(|lane| lane.mail_root.as_deref())
            .map(Path::new)
            .unwrap_or(&self.settings.roots.common);
        if !standalone_route(doc, self.item, Some(micro_root)) {
            return Err(DeliveryError::Refused(
                "approved-delivery-membership-missing",
            ));
        }
        let publication =
            published_standalone(self.settings, self.hosted().is_some(), doc, self.repo)?
                .ok_or(DeliveryError::Refused(APPROVED_DELIVERY_RECORD_MISSING))?;
        Ok(ApprovedLanding {
            publication,
            archived,
        })
    }

    fn proof(&self, log: &[Value]) -> Result<Option<ApprovedLanding>, DeliveryError> {
        let unavailable = match self.proof_from_files(log) {
            Ok(Some(WorkflowProof::Live(proof))) => return Ok(Some(proof)),
            Ok(Some(WorkflowProof::Saved { clone, archived })) => {
                let path = super::cycle::saved_workflow_path(&clone, archived.delivery.pr);
                return self.archived_proof(archived, self.read(&path));
            }
            Err(error @ DeliveryError::Refused(_)) => return Err(error),
            Err(error @ DeliveryError::Unread(_)) => Err(error),
            Ok(None) => Ok(None),
        };
        if let Some(lane) = self
            .hosted()
            .filter(|lane| lane.status == state::LaneStatus::Done)
            && let Some(archived) = self.logged_merge(log)?
            && let Some(saved) =
                super::cycle::kept_workflow_doc(self.fleet, lane, archived.delivery.pr)
        {
            return self.publication(&saved, Some(archived)).map(Some);
        }
        unavailable
    }

    fn proof_from_files(&self, log: &[Value]) -> Result<Option<WorkflowProof>, DeliveryError> {
        let Some((dir, clone)) = self.dirs()? else {
            return Ok(None);
        };
        let path = state::item_path(&dir, self.item);
        if let Some(record) = self.read(&path)?
            && !branch_only_retry(&record, self.item)
        {
            return self
                .publication(&record, None)
                .map(WorkflowProof::Live)
                .map(Some);
        }
        let logged = self.logged_merge(log)?;
        let archived = match self.read(&crate::archive::close_out_receipt(&path))? {
            Some(doc) => self.checked_receipt(doc, logged)?,
            None => match logged {
                Some(archived) => archived,
                None => return Ok(None),
            },
        };
        Ok(Some(WorkflowProof::Saved { clone, archived }))
    }

    fn archived_proof(
        &self,
        archived: ArchivedMerge,
        saved: Result<Option<serde_json::Map<String, Value>>, DeliveryError>,
    ) -> Result<Option<ApprovedLanding>, DeliveryError> {
        let saved = match saved {
            Ok(Some(doc)) => doc,
            unavailable => match self
                .hosted()
                .filter(|lane| lane.status == state::LaneStatus::Done)
                .and_then(|lane| {
                    super::cycle::kept_workflow_doc(self.fleet, lane, archived.delivery.pr)
                }) {
                Some(doc) => doc,
                None => return unavailable.map(|_| None),
            },
        };
        self.publication(&saved, Some(archived)).map(Some)
    }

    fn checked_receipt(
        &self,
        doc: serde_json::Map<String, Value>,
        logged: Option<ArchivedMerge>,
    ) -> Result<ArchivedMerge, DeliveryError> {
        let unread = || DeliveryError::Unread("approved-delivery-close-out-unread".into());
        let stamp: state::CloseOutStamp =
            serde_json::from_value(doc.into()).map_err(|_| unread())?;
        let attempt = self.lane.and_then(state::Lane::launch_attempt);
        if stamp.close_out_attempt.as_deref() != attempt {
            return Err(DeliveryError::Refused(
                "approved-delivery-close-out-attempt-mismatch",
            ));
        }
        let delivery = stamp
            .close_out_delivery
            .filter(|delivery| delivery.pr > 0 && delivery.repo.eq_ignore_ascii_case(self.repo))
            .ok_or(DeliveryError::Refused(APPROVED_DELIVERY_RECORD_MISSING))?;
        let closed_at = stamp.closed_out_at.parse().map_err(|_| unread())?;
        if logged
            .as_ref()
            .is_some_and(|record| !record.delivery.same_pull(&delivery))
        {
            return Err(DeliveryError::Refused(
                "approved-delivery-candidate-mismatch",
            ));
        }
        Ok(ArchivedMerge {
            delivery,
            closed_at: Some(closed_at),
            merged_at: logged.and_then(|record| record.merged_at),
        })
    }

    fn logged_merge(&self, log: &[Value]) -> Result<Option<ArchivedMerge>, DeliveryError> {
        let Some(lane) = self
            .hosted()
            .filter(|lane| lane.status == state::LaneStatus::Done)
        else {
            return Ok(None);
        };
        let Some(phase) = super::cycle::phase_window(lane, log) else {
            return Ok(None);
        };
        let mut found: Option<ArchivedMerge> = None;
        let phase_json = serde_json::to_value(phase).expect("a phase has a JSON representation");
        for row in log
            .iter()
            .filter(|row| row["kind"] == "cycle" && row["item"] == self.item)
        {
            let Some(raw) = row.get("delivery").filter(|raw| raw["phase"] == phase_json) else {
                continue;
            };
            let logged: state::LoggedDelivery =
                serde_json::from_value(raw.clone()).map_err(|error| {
                    DeliveryError::Unread(format!("approved-delivery-cycle-unread {error}"))
                })?;
            let state::DeliveryIdentity::Pr { pr } = logged.key.identity else {
                continue;
            };
            if !phase.contains(logged.merged_at) || pr == 0 {
                continue;
            }
            let delivery = BoxDelivery {
                repo: logged.key.repo,
                pr,
            };
            if found.as_ref().is_some_and(|known| {
                !known.delivery.same_pull(&delivery) || known.merged_at != Some(logged.merged_at)
            }) {
                return Err(DeliveryError::Refused(
                    "approved-delivery-candidates-ambiguous",
                ));
            }
            found = Some(ArchivedMerge {
                delivery,
                closed_at: None,
                merged_at: Some(logged.merged_at),
            });
        }
        Ok(found)
    }
}

// The already-merged workflow creates a branch-only state row before checking the saved proof.
fn branch_only_retry(doc: &serde_json::Map<String, Value>, item: &str) -> bool {
    doc.get("issue_id").and_then(Value::as_str) == Some(item)
        && doc.get("tier").is_none_or(Value::is_null)
        && doc
            .get("worktree")
            .is_none_or(|tree| tree.is_null() || tree.as_str() == Some(""))
}

fn published_standalone(
    settings: &Settings,
    hosted: bool,
    doc: &serde_json::Map<String, Value>,
    repo: &str,
) -> Result<Option<StandalonePublication>, DeliveryError> {
    use crate::repo::{self, EndpointHost, Unread};
    let Some(attempt) = doc
        .get("push_attempt")
        .filter(|attempt| attempt["state"] == "confirmed" && attempt["preserve"] != true)
    else {
        return Ok(None);
    };
    let send = &attempt["send"];
    let Some((branch, head)) =
        send["ref"]
            .as_str()
            .and_then(|reference| reference.strip_prefix("refs/heads/"))
            .filter(|branch| doc.get("branch").and_then(Value::as_str) == Some(*branch))
            .zip(send["head"].as_str().filter(|head| {
                head.len() == 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit())
            }))
    else {
        return Ok(None);
    };
    let Some(endpoints) = send["repositories"].as_array() else {
        return Ok(None);
    };
    let resolver = repo::resolver(&settings.roots.project);
    let host = if hosted {
        EndpointHost::Remote
    } else {
        EndpointHost::Checkout
    };
    let mut pushed = false;
    for endpoint in endpoints.iter().filter_map(Value::as_str) {
        match repo::public_endpoint(&resolver, endpoint, host) {
            Ok(candidate) => pushed |= candidate.eq_ignore_ascii_case(repo),
            Err(Unread::Unresolved | Unread::SlugForm(_)) => {}
            Err(Unread::Failed(_)) => {
                return Err(DeliveryError::Unread(
                    "approved-delivery-push-repository-unread".into(),
                ));
            }
        }
    }
    if !pushed {
        return Ok(None);
    }
    // A queue observation for an earlier head cannot bind a newly confirmed push.
    let pr = doc
        .get("queue_watch")
        .filter(|queue| queue["was_queued"] == true && queue["head"] == head)
        .and_then(|queue| queue["pr"].as_u64().filter(|pr| *pr > 0));
    Ok(Some(StandalonePublication {
        repo: repo.to_owned(),
        pr,
        branch: branch.to_owned(),
        head: head.to_owned(),
    }))
}

/// The manual merge workflow uses this checked snapshot for approved proof.
pub fn approved_pr_proof(
    settings: &Settings,
    gh: &Path,
    item: &str,
    delivery: &BoxDelivery,
) -> crate::error::Result<Value> {
    let unread = |cause: &str| {
        agent_runtime::Error::refused("boxes-unsettled", &[("item", item), ("cause", cause)])
    };
    let Some(scope) = approved_checklist(settings, item).map_err(|cause| unread(&cause))? else {
        return Ok(serde_json::json!({"approved": false}));
    };
    let landing = scope
        .landing(settings, item)
        .map_err(|error| unread(error.cause()))?;
    scope.check_repo(&delivery.repo).map_err(unread)?;
    let path = format!("repos/{}/pulls/{}", delivery.repo, delivery.pr);
    let pull = crate::watch::github::handle(gh)
        .object::<Pull>(TAG, &path)
        .map_err(|_| unread("approved-delivery-merge-unread"))?
        .ok_or_else(|| unread("approved-delivery-merge-unread"))?;
    let merged_at = landing
        .confirm_merge(&delivery.repo, delivery.pr, &pull)
        .map_err(unread)?;
    let Nullable::Present(body) = &pull.body else {
        return Err(unread("approved-triage-checklist-changed").into());
    };
    if !scope.evidence_bound(body) {
        return Err(unread("approved-triage-checklist-changed").into());
    }
    Ok(serde_json::json!({"approved": true, "merged_at": merged_at, "body": body}))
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

#[derive(Clone, Copy)]
enum NumberingIssue {
    BoundaryUnread,
    HistoryUnread,
    DescriptionEdited,
}

impl NumberingIssue {
    fn word(self) -> &'static str {
        match self {
            Self::BoundaryUnread => "boundary-unread",
            Self::HistoryUnread => "history-unread",
            Self::DescriptionEdited => "description-edited",
        }
    }
}

/// Numbered proof is safe to apply only when the complete tracker history
/// covers the PR's opening and still names the description we numbered.
fn numbering(
    settings: &Settings,
    item: &str,
    pull: &Pull,
    merged_at: &str,
    description: &str,
) -> Result<(), NumberingIssue> {
    use NumberingIssue::{BoundaryUnread, DescriptionEdited, HistoryUnread};
    let Nullable::Present(opened) = &pull.created_at else {
        return Err(BoundaryUnread);
    };
    let opened: Timestamp = opened.parse().map_err(|_| BoundaryUnread)?;
    let merged: Timestamp = merged_at.parse().map_err(|_| BoundaryUnread)?;
    if opened > merged {
        return Err(BoundaryUnread);
    }
    let out = run_linear(
        settings,
        "description-history",
        &["issues", "description-history", item],
    )
    .map_err(|_| HistoryUnread)?;
    if !out.status.success() {
        return Err(HistoryUnread);
    }
    let read: DescriptionHistory =
        serde_json::from_slice(&out.stdout).map_err(|_| HistoryUnread)?;
    let issue = read.issue;
    let created: Timestamp = issue.created_at.parse().map_err(|_| BoundaryUnread)?;
    if created > opened {
        return Err(BoundaryUnread);
    }
    if issue.history.page_info.has_next_page {
        return Err(HistoryUnread);
    }
    if issue.description != description {
        return Err(DescriptionEdited);
    }
    for edit in issue.history.nodes {
        let at: Timestamp = edit.created_at.parse().map_err(|_| HistoryUnread)?;
        let updated: Timestamp = edit.updated_at.parse().map_err(|_| HistoryUnread)?;
        match edit.updated_description {
            Nullable::Absent => return Err(HistoryUnread),
            Nullable::Present(true) if at >= opened || updated >= opened => {
                return Err(DescriptionEdited);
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
    let mut lines = body.lines().map(|l| l.trim_end_matches('\r'));
    if !lines.any(|l| l.trim_end() == HEADING) {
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
    KnownGap {
        ticked: Option<String>,
        note: String,
        comment: String,
        requires_disposal: bool,
    },
    NumberingUnread {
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
                | Self::KnownGap {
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
) -> Completion {
    match settle(settings, gh, item, merged, cause) {
        None => Completion::Settled(None),
        Some(Outcome::Ticked(note)) => Completion::Settled(Some(note)),
        Some(Outcome::Supersession(retry)) => Completion::Supersession(retry),
        Some(Outcome::NumberingUnread { note, comment }) => {
            Completion::NumberingUnread { note, comment }
        }
        Some(Outcome::Unevidenced {
            ticked,
            note,
            comment,
        }) => Completion::KnownGap {
            ticked,
            note,
            comment,
            requires_disposal: !merged.explicit,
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
    let approval_file = match approved_checklist(settings, item)
        .and_then(|scope| scope.map(|scope| scope.write(&run)).transpose())
    {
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
    NumberingUnread {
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
    issue: NumberingIssue,
) -> Outcome {
    let numbers = box_list(&published.keys().copied().collect::<Vec<_>>());
    let open = box_list(open);
    let reason = issue.word();
    let note =
        format!("boxes-unticked cause=evidence-{reason} boxes={open} manual-match={numbers}");
    let comment = format!(
        "## Done-when evidence needs manual matching\n\n\
             The close could not verify checklist numbering against {}#{} (`{reason}`).\n\n\
             - Numbered proofs to match manually: {numbers}\n\
             - Boxes missing proof at the checklist read: {open}\n\n\
             A box without evidence may already be checked.\n",
        merged.repo, merged.pr
    );
    match issue {
        NumberingIssue::DescriptionEdited => Outcome::Unevidenced {
            ticked: None,
            note,
            comment,
        },
        NumberingIssue::BoundaryUnread | NumberingIssue::HistoryUnread => {
            Outcome::NumberingUnread { note, comment }
        }
    }
}

fn settle(
    settings: &Settings,
    gh: &Path,
    item: &str,
    merged: &Merged<'_>,
    cause: Cause,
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
    let approval = match approved_checklist(settings, item) {
        Ok(approval) => approval,
        Err(cause) => return unsettled(&format!("boxes-unticked cause={cause}")),
    };
    let approved_landing = match approval
        .as_ref()
        .map(|approval| {
            let landing = approval
                .landing(settings, item)
                .map_err(|error| error.cause().to_owned())?;
            approval.check_repo(merged.repo)?;
            Ok::<_, String>(landing)
        })
        .transpose()
    {
        Ok(landing) => landing,
        Err(cause) => return unsettled(&format!("boxes-unticked cause={cause}")),
    };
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
    let pull = match crate::watch::github::handle(gh).object::<Pull>(TAG, &path) {
        Ok(Some(pull)) => pull,
        Ok(None) => return unsettled("boxes-unticked cause=pr-missing"),
        Err(_) => return unsettled("boxes-unticked cause=pr-unread"),
    };
    let merged_at = if let Some(landing) = approved_landing {
        match landing.confirm_merge(merged.repo, merged.pr, &pull) {
            Ok(at) => at,
            Err(cause) => return unsettled(&format!("boxes-unticked cause={cause}")),
        }
    } else {
        let Nullable::Present(at) = &pull.merged_at else {
            return unsettled("boxes-unticked cause=pr-unmerged");
        };
        at
    };
    let body = match &pull.body {
        Nullable::Present(body) => body.as_str(),
        Nullable::Absent | Nullable::Null => "",
    };
    let (word, lines) = match evidence_lines(body) {
        Evidence::Absent => ("evidence-absent", BTreeMap::new()),
        Evidence::Invalid => ("evidence-invalid", BTreeMap::new()),
        Evidence::Lines(lines) => ("evidence-partial", lines),
    };
    if let Some(approval) = &approval {
        if !approval.evidence_bound(body) {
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
        args.extend(["--post-merge-at".to_owned(), merged_at.to_owned()]);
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
    match run_linear(settings, "complete", &args) {
        Ok(out) if out.status.success() => {
            let ticked = format!(
                "boxes-ticked by=close cause={} boxes={}",
                cause.word(),
                box_list(&with)
            );
            if partial && approval.is_some() {
                Some(Outcome::Unsettled {
                    note: "boxes-unticked cause=approved-triage-proof-incomplete".to_owned(),
                    may_have_written: true,
                })
            } else if partial {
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
                return Some(manual_matching(
                    merged,
                    &open,
                    &lines,
                    NumberingIssue::DescriptionEdited,
                ));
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
}

impl RunDir {
    #[allow(
        clippy::disallowed_methods,
        reason = "the close's own run directory for the completion's inputs, created exclusively under the state directory"
    )]
    fn create(state_dir: &Path) -> std::io::Result<RunDir> {
        let dir = state_dir.join(format!("close-boxes.{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        Ok(RunDir { dir })
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the close's own input file in its run directory"
    )]
    fn write(&self, path: &Path, text: &str) -> std::io::Result<()> {
        std::fs::write(path, text)
    }
}

impl Drop for RunDir {
    #[allow(
        clippy::disallowed_methods,
        reason = "the close's own run directory, removed when the completion ends"
    )]
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "writes test records and reads test tracker calls"
    )]
    fn close_leaves_shared_mirror_boxes_open_and_completes_ordinary_boxes() {
        use serde_json::json;
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut settings = crate::settings::load(
            &agent_runtime::settings::Roots {
                project: root.into(),
                common: root.into(),
            },
            &[],
            &crate::settings::Flags {
                state_dir: Some(root.into()),
                private_env: false,
            },
        )
        .unwrap();
        settings.reads.tracker_cli = root.join("linear");
        crate::write_executable(
            &settings.reads.tracker_cli,
            r###"#!/bin/sh
set -eu
case "$1 $2" in
    'graphql --query')
        cat <<'JSON'
{"issue":{"description":"## Done when\n\n- [ ] Ship the proof","state":{"name":"In Review","type":"started"}}}
JSON
        ;;
    'done-when parse')
        cat <<'JSON'
{"description":"","ticked":0,"boxes":[],"errors":[],"unmet_branch_boxes":[1],"missing_evidence_boxes":[]}
JSON
        ;;
    'issues complete')
        [ "$3" = KEN-1 ]
        [ "$6 $7" = '--done-when-met 1' ]
        cat "$9" >> "${0%/*}/tracker-writes"
        ;;
    *) exit 1 ;;
esac
"###,
        );
        let gh = root.join("gh");
        crate::write_executable(
            &gh,
            r#"#!/bin/sh
[ "$1 $2" = 'api repos/owner/repo/pulls/8' ] || exit 1
cat "${0%/*}/pull"
"#,
        );
        let digest = "a".repeat(64);
        let binding = json!({"uuid":"mirror","ask":"ask","answer":"answer","digest":digest});
        let fleet = state::item_path(root, state::FLEET_KEY);
        let write = |path: &Path, value: Value| fs::write(path, value.to_string()).unwrap();
        write(
            &fleet,
            json!({
                "lanes":[{"item":"KEN-1","status":"running","repo":"owner/repo",
                   "carried":[{"item":"KEN-2","at":"2026-09-01T00:00:00Z"}]}],
                "triage_decisions":{"KEN-2":{"phase":"verified","uuid":"mirror","launch":{
                    "kind":"approved","ask":"ask","answer":"answer","body":"## Done when\n\n- [ ] Mirror proof",
                    "repo":"owner/repo","number":2,"verification":{"actor":"app","kind":"bot","digest":digest}
                }}}
            }),
        );
        let pull = |body| {
            json!({
                "number":8,"state":"closed","title":"Carrier","body":body,
                "merged_at":"2026-10-01T00:00:00Z","merge_commit_sha":null,
                "author_association":"OWNER","user":null,"head":{"sha":"head","ref":"ken-1","repo":null},
                "base":{"sha":"base","ref":"main"}
            })
        };
        let merged = Merged {
            repo: "owner/repo",
            pr: 8,
            explicit: false,
        };
        let records = root.join("tracker-writes");
        for body in [
            format!("Approved Triage checklist: {binding}\n\n{HEADING}\n1: mirror proof"),
            format!(
                "Approved Triage checklist: {binding}\n\n{HEADING}\n1: mirror proof\n1: carrier proof"
            ),
            format!("{HEADING}\n1: carrier proof"),
        ] {
            write(&root.join("pull"), pull(body));
            let result = complete(&settings, &gh, "KEN-2", &merged, Cause::LaneEnded, false);
            assert!(
                matches!(result, Completion::Unsettled {note, may_have_written: false, ..}
                if note == format!("boxes-unticked cause={APPROVED_DELIVERY_RECORD_MISSING}"))
            );
            assert!(!records.exists());
        }
        let result = complete(&settings, &gh, "KEN-1", &merged, Cause::LaneEnded, false);
        assert!(matches!(result, Completion::Settled(Some(_))));
        assert!(
            fs::read_to_string(records)
                .unwrap()
                .starts_with("1: carrier proof (merged in owner/repo#8")
        );
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "plants the workflow, provider and tracker proof fixtures"
    )]
    fn standalone_proof_survives_close_out_without_crediting_a_replacement() {
        use serde_json::json;
        use std::fs;

        let temp = tempfile::tempdir().unwrap();
        let root = &temp.path().canonicalize().unwrap();
        let github = crate::repo::resolver(root);
        fs::create_dir_all(github.parent().unwrap()).unwrap();
        // Use the installed GitHub parser so the fixture tests effective push URLs.
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../github/scripts/lib");
        for file in ["gh-repo.sh", "gh-origin.sh"] {
            fs::copy(source.join(file), github.with_file_name(file)).unwrap();
        }
        let mut settings = crate::settings::load(
            &agent_runtime::settings::Roots {
                project: root.into(),
                common: root.into(),
            },
            &[],
            &crate::settings::Flags {
                state_dir: Some(root.join("fleet")),
                private_env: false,
            },
        )
        .unwrap();
        let write = |path: &Path, value: &Value| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, value.to_string()).unwrap();
        };
        let item = "KEN-1";
        let repo = "owner/repo";
        let tracker = root.join("linear");
        let gh = root.join("gh");
        let provider = root.join("provider");
        let targets = root.join("tracker-writes");
        let approved = "## Done when\n\n- [ ] Standalone proof";
        let digest = "a".repeat(64);
        let binding = json!({"uuid":"mirror","ask":"ask","answer":"answer","digest":digest});
        let body =
            format!("Approved Triage checklist: {binding}\n\n{HEADING}\n1: standalone proof");
        let fleet_path = state::item_path(&settings.state_dir, state::FLEET_KEY);
        let approved_row = json!({"phase":"verified","uuid":"mirror","launch":{
            "kind":"approved","ask":"ask","answer":"answer","body":approved,
            "repo":repo,"number":2,"verification":{"actor":"app","kind":"bot","digest":digest}
        }});
        settings.reads.tracker_cli = tracker.clone();
        write(
            &root.join("issue"),
            &json!({"issue":{"description":approved,"state":{"name":"In Review","type":"started"}}}),
        );
        write(&root.join("approved"), &json!({"description":approved}));
        write(
            &root.join("parsed"),
            &json!({"description":approved,"ticked":0,"boxes":[],"errors":[],"unmet_branch_boxes":[1],"missing_evidence_boxes":[]}),
        );
        crate::write_executable(
            &tracker,
            r#"#!/bin/sh
set -eu
root=${0%/*}
case "$1 $2" in
  'graphql --query') cat "$root/issue";;
  'issues get') [ "$3 $4" = 'KEN-1 --approved-triage-file' ]; cat "$root/approved";;
  'done-when parse') cat "$root/parsed";;
  'issues complete')
    [ "$3 $4" = 'KEN-1 --approved-triage-file' ]
    [ "$8 $9" = '--done-when-met 1' ]
    cat "${11}" >> "$root/tracker-writes";;
  *) exit 1;;
esac
"#,
        );
        crate::write_executable(
            &gh,
            r#"#!/bin/sh
case "$1 $2" in
  'api repos/owner/repo/pulls/8'|'api repos/owner/repo/pulls/9') cat "${0%/*}/pull-${2##*/}";;
  *) exit 1;;
esac
"#,
        );
        crate::write_executable(
            &provider,
            r#"#!/bin/sh
case "$1" in
  cat)
    [ "$2 $3" = '--item KEN-1' ] || exit 3
    [ ! -d "$4" ] || exit 3
    [ -f "$4" ] || exit 2
    cat "$4";;
  touch) exit 0;;
  *) exit 3;;
esac
"#,
        );

        let tested_head = "a".repeat(40);
        let other_head = "b".repeat(40);
        let timely = "2026-10-01T00:00:00Z";
        let close_time = "2026-10-02T00:00:00Z";
        let late = "2026-10-03T00:00:00Z";
        let phase = "2026-09-01T00:00:00Z";
        let attempt = "launch-session:KEN-1:standalone";
        let pull = |number, head: &str, at: &str| {
            write(
                &root.join(format!("pull-{number}")),
                &json!({
                    "number":number,"state":"closed","title":"Standalone","body":body,"merged_at":at,
                    "merge_commit_sha":null,"author_association":"OWNER","user":null,
                    "head":{"sha":head,"ref":"ken-1","repo":{"full_name":repo,"owner":{"login":"owner","type":"User"}}},
                    "base":{"sha":"base","ref":"main"}
                }),
            );
        };
        let report = |number, expected: Result<&str, &str>| {
            let delivery = BoxDelivery {
                repo: repo.into(),
                pr: number,
            };
            let before = fs::read_to_string(&targets).unwrap_or_default();
            let proof = approved_pr_proof(&settings, &gh, item, &delivery);
            assert_eq!(fs::read_to_string(&targets).unwrap_or_default(), before);
            let result = complete(
                &settings,
                &gh,
                item,
                &Merged {
                    repo,
                    pr: number,
                    explicit: true,
                },
                Cause::LaneEnded,
                false,
            );
            let after = fs::read_to_string(&targets).unwrap_or_default();
            match expected {
                Ok(at) => {
                    assert_eq!(
                        proof.unwrap(),
                        json!({"approved":true,"merged_at":at,"body":body})
                    );
                    assert!(matches!(result, Completion::Settled(Some(_))));
                    assert!(after.strip_prefix(&before).is_some_and(|added| {
                        added
                            .starts_with(&format!("1: standalone proof (merged in {repo}#{number}"))
                    }));
                }
                Err(cause) => {
                    let refusal = proof.unwrap_err();
                    assert_eq!(refusal.key(), "boxes-unsettled");
                    assert!(
                        refusal
                            .fields()
                            .iter()
                            .any(|(key, value)| key == "cause" && value == cause)
                    );
                    assert!(
                        matches!(result, Completion::Unsettled { note, may_have_written: false, .. }
                        if note == format!("boxes-unticked cause={cause}"))
                    );
                    assert_eq!(after, before);
                }
            }
        };
        for (linked, hosted) in [(false, false), (true, false), (true, true)] {
            let mode = if hosted { "host" } else { "local" };
            let clone = if linked {
                root.join(format!("{mode}-clone"))
            } else {
                root.clone()
            };
            let worktree = if linked {
                root.join(format!("{mode}-worktree"))
            } else {
                root.clone()
            };
            let dir = if linked {
                clone.join("tmp")
            } else {
                settings.state_dir.clone()
            };
            let mut lane = json!({"item":item,"status":"running","repo":repo,
                "phase_since":phase, "launch_attempt":attempt,"session_since":phase});
            if linked {
                lane["mail_root"] = json!(worktree);
                if hosted {
                    lane["host"] = json!(provider);
                }
                fs::create_dir_all(&worktree).unwrap();
                let git_dir = clone.join(".git/worktrees/ken-1");
                fs::create_dir_all(&git_dir).unwrap();
                fs::create_dir_all(clone.join(".git/objects")).unwrap();
                fs::create_dir_all(clone.join(".git/refs")).unwrap();
                fs::write(
                    worktree.join(".git"),
                    format!("gitdir: {}\n", git_dir.display()),
                )
                .unwrap();
                fs::write(clone.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
                fs::write(git_dir.join("HEAD"), "ref: refs/heads/ken-1\n").unwrap();
                fs::write(git_dir.join("commondir"), "../..\n").unwrap();
            }
            let live = state::item_path(&dir, item);
            let receipt = crate::archive::close_out_receipt(&live);
            let fleet = |lane: &Value, log: &[Value]| {
                write(
                    &fleet_path,
                    &json!({"lanes":[lane], "fleet_log":log, "triage_decisions":{item:approved_row}}),
                );
            };
            let state = |queued_head: &str| {
                json!({
                    "issue_id":item,"branch":"ken-1","worktree":worktree,
                    "tier": if linked && !hosted { "micro" } else { "standard" },
                    "push_attempt":{"state":"confirmed","send":{
                        "repositories":["https://github.com/owner/repo.git"], "ref":"refs/heads/ken-1", "head":tested_head
                    }},
                    "queue_watch":{"was_queued":true,"head":queued_head,"pr":8}
                })
            };
            fleet(&lane, &[]);
            pull(8, &tested_head, timely);
            pull(9, &other_head, timely);
            write(&live, &state(&other_head));
            report(8, Ok(timely));
            report(9, Err("approved-delivery-candidate-mismatch"));
            let original = state(&tested_head);
            write(&live, &original);
            pull(9, &tested_head, timely);
            report(9, Err("approved-delivery-candidate-mismatch"));

            for number in [8, 9] {
                write(
                    &clone.join(format!("tmp/cycle-state/workflow-state-pr-{number}.json")),
                    &original,
                );
            }
            write(
                &live,
                &json!({"issue_id":item,"branch":"ken-1","worktree":null}),
            );
            let stamp = |number, identity: &str| {
                json!({
                    "closed_out_at":close_time,"close_out_delivery":{"repo":repo,"pr":number},"close_out_attempt":identity
                })
            };
            write(&receipt, &stamp(8, attempt));
            report(8, Ok(timely));
            pull(8, &tested_head, late);
            report(8, Err("approved-delivery-merge-unread"));
            pull(8, &tested_head, timely);
            write(&receipt, &stamp(9, attempt));
            report(9, Err("approved-delivery-candidate-mismatch"));
            write(&receipt, &stamp(8, "launch-session:KEN-1:previous"));
            report(8, Err("approved-delivery-close-out-attempt-mismatch"));

            if hosted {
                lane["status"] = json!("done");
                fs::remove_file(&live).unwrap();
                fs::remove_file(&receipt).unwrap();
                fs::remove_file(worktree.join(".git")).unwrap();
                fs::remove_dir(&worktree).unwrap();
                write(
                    &settings.state_dir.join("oversee-watch.baseline.json"),
                    &json!({
                        "rows":[{"kind":"clone-root","identity":item,"value":clone}]
                    }),
                );
                let logged = |at| {
                    json!({
                        "kind":"cycle","item":item,"delivery":{
                            "key":{"repo":repo,"kind":"pr","pr":8},
                            "phase":{"bound":"phase","at":agent_runtime::clock::epoch_secs(phase).unwrap()},
                            "merged_at":agent_runtime::clock::epoch_secs(at).unwrap(),"carried_items":[]
                        }
                    })
                };
                fleet(&lane, &[logged(timely)]);
                report(8, Ok(timely));
                pull(8, &tested_head, close_time);
                report(8, Err("approved-delivery-merge-unread"));

                let provider_copy = clone.join("tmp/cycle-state/workflow-state-pr-8.json");
                fs::remove_file(&provider_copy).unwrap();
                fs::create_dir(&provider_copy).unwrap();
                let members = root.join("archive-members");
                let saved_member = "saved/workflow-state-pr-8.json";
                write(&members.join(saved_member), &original);
                fs::write(members.join("lane-host-state"), "").unwrap();
                fs::write(members.join("lane-host-saved"), format!("{saved_member}\n")).unwrap();
                let archive = root.join("hosted-close.tgz");
                let packed = std::process::Command::new("tar")
                    .arg("-czf")
                    .arg(&archive)
                    .arg("-C")
                    .arg(&members)
                    .args(["lane-host-state", "lane-host-saved", saved_member])
                    .status()
                    .unwrap();
                assert!(packed.success());
                let kept = json!({
                    "kind":"close","item":item,"at":close_time,
                    "text":format!("lane-host close kept={}", archive.display())
                });
                write(&receipt, &stamp(8, attempt));
                pull(8, &tested_head, timely);
                fleet(&lane, &[kept.clone(), logged(timely)]);
                report(8, Ok(timely));
                pull(8, &tested_head, late);
                fleet(&lane, &[kept, logged(late)]);
                report(8, Err("approved-delivery-merge-unread"));
            }
        }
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
