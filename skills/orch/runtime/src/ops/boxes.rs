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
use agent_runtime::record::{Document, Locking, field};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::settings::Settings;
use crate::state::{self, Lane};
use crate::verify::wire::{Nullable, PageInfo, Pull};
use crate::watch::tracker::{Quota, WORKFLOW_ROLES, WorkflowRoles};

/// The heading the lane writes its evidence under, in the pull request
/// body `submit-pr.md` § 2 step 3 builds.
pub const HEADING: &str = "## Done-when evidence";

const TAG: &str = "close-boxes";
const BOUND: Duration = Duration::from_secs(120);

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delivery_pr: Option<ApprovedPr>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct ApprovedPr {
    repo: String,
    pr: u64,
    head: String,
}

#[derive(Deserialize)]
pub(crate) struct ApprovedProgress {
    pub description: String,
    pub completion_state: Option<String>,
    pub delivery: Option<ApprovedDelivery>,
    #[serde(default)]
    pub merged_at: String,
    #[serde(default)]
    records: BTreeMap<String, Option<Value>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct ApprovedDelivery {
    pub repo: String,
    pub pr: Option<u64>,
    pub head: String,
    pub commit: String,
    pub merged_at: String,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub(crate) struct ApprovalBinding {
    uuid: String,
    ask: String,
    answer: String,
    digest: String,
    actor: String,
    kind: AuthorKind,
}

#[derive(Deserialize)]
struct PullEvidence {
    #[serde(flatten)]
    approval: PullApproval,
    repo: String,
    pr: u64,
    head: String,
    boxes: BTreeMap<u64, String>,
}

#[derive(Deserialize, PartialEq)]
struct PullApproval {
    uuid: String,
    ask: String,
    answer: String,
    digest: String,
}

#[derive(Deserialize, Serialize)]
struct VerificationAuthor {
    actor: String,
    kind: AuthorKind,
    digest: String,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum AuthorKind {
    Bot,
    User,
}

pub(crate) enum TriageLaunch {
    Approved(Box<ApprovedChecklist>),
    Ordinary,
    Unrecorded,
}

fn fleet(settings: &Settings) -> PathBuf {
    state::item_path(&settings.state_dir, state::FLEET_KEY)
}

#[allow(
    clippy::disallowed_methods,
    reason = "the one fleet snapshot for the approved launch, carrier and recorded delivery"
)]
fn approval_fleet(path: &Path) -> crate::error::Result<Option<Document>> {
    state::load(path).map(|snapshot| snapshot.map(|snapshot| snapshot.doc))
}

pub fn approved_checklist(
    settings: &Settings,
    item: &str,
) -> std::result::Result<Option<ApprovedChecklist>, String> {
    launch_context(settings, item, false).map(|(launch, _)| launch.approved())
}

impl TriageLaunch {
    fn approved(self) -> Option<ApprovedChecklist> {
        match self {
            Self::Approved(approval) => Some(*approval),
            Self::Ordinary | Self::Unrecorded => None,
        }
    }
}

fn carrying_lanes(path: &Path, doc: &Document) -> std::result::Result<Vec<Lane>, String> {
    field(path, doc, "lanes")
        .map(Option::unwrap_or_default)
        .map_err(|error| error.to_string())
}

pub(crate) fn launch_context(
    settings: &Settings,
    item: &str,
    read_host: bool,
) -> std::result::Result<(TriageLaunch, bool), String> {
    let path = fleet(settings);
    let Some(doc) = approval_fleet(&path).map_err(|error| error.to_string())? else {
        return Ok((TriageLaunch::Unrecorded, false));
    };
    let launch = triage_launch(&doc, item)?;
    let hosted = read_host
        && matches!(launch, TriageLaunch::Approved(_))
        && carrying_lanes(&path, &doc)?
            .iter()
            .rfind(|lane| lane.carries(item))
            .is_some_and(|lane| crate::watch::hosted::host_of(lane) != "local");
    Ok((launch, hosted))
}

pub(crate) fn approved_in(
    doc: &Document,
    item: &str,
) -> std::result::Result<Option<ApprovedChecklist>, String> {
    triage_launch(doc, item).map(TriageLaunch::approved)
}

fn triage_launch(doc: &Document, item: &str) -> std::result::Result<TriageLaunch, String> {
    let Some(decisions) = doc.get("triage_decisions").filter(|v| !v.is_null()) else {
        return Ok(TriageLaunch::Unrecorded);
    };
    let decisions = decisions
        .as_object()
        .ok_or_else(|| "triage-decisions-not-an-object".to_owned())?;
    let Some(row) = decisions.get(item).filter(|v| !v.is_null()) else {
        return Ok(TriageLaunch::Unrecorded);
    };
    if row["phase"] != "verified" {
        return Err("triage-decision-pending".to_owned());
    }
    match row["launch"]["kind"].as_str() {
        Some("approved") => {}
        Some("location") => return Ok(TriageLaunch::Ordinary),
        None if row["launch"].is_null() && row["action"] != "take-over" => {
            return Ok(TriageLaunch::Ordinary);
        }
        Some(_) | None => return Err("approved-triage-launch-contract-invalid".to_owned()),
    }
    let mut checklist = row["launch"].clone();
    checklist["uuid"] = row["uuid"].clone();
    checklist["delivery_pr"] = row["delivery_pr"].clone();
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
    Ok(TriageLaunch::Approved(Box::new(approved)))
}

fn delivery_refusal(item: &str, cause: &str) -> crate::error::Error {
    agent_runtime::Error::refused(
        "approved-triage-delivery-unverified",
        &[("item", item), ("cause", cause)],
    )
    .into()
}

pub(super) fn recorded_publication(
    path: &Path,
    doc: &Document,
    item: &str,
) -> std::result::Result<Option<(String, u64)>, String> {
    let lanes = carrying_lanes(path, doc)?;
    let Some(lane) = lanes.iter().rfind(|lane| lane.carries(item)) else {
        return Ok(None);
    };
    let mut original = crate::watch::github::recorded(lane);
    // An open-first carrier can take a join before review. The new member
    // may use the controller's earlier pinned PR for this same fleet lane.
    for key in lane.item_keys().filter(|key| *key != item) {
        if let Some(delivery) = approved_in(doc, key)?.and_then(|approval| approval.delivery_pr) {
            let delivery = (delivery.repo, delivery.pr);
            if original.as_ref().is_some_and(|prior| prior != &delivery) {
                return Err("carrier-publication-conflict".to_owned());
            }
            original = Some(delivery);
        }
    }
    Ok(original)
}

#[derive(Deserialize)]
pub struct ApprovedPrCreate {
    pub carrier: String,
    pub repo: String,
    pub branch: String,
    pub base: String,
    pub head: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

/// Create the first PR on the controller and pin the exact creation answer.
/// A lost or ambiguous answer leaves the publication held for reconciliation.
pub fn create_publication(
    settings: &Settings,
    request: &ApprovedPrCreate,
    locking: Locking,
) -> crate::error::Result<Value> {
    use crate::verify::Answer;

    let item = &request.carrier;
    let refuse = |cause| delivery_refusal(item, cause);
    let repo = request.repo.to_ascii_lowercase();
    crate::verify::validate_repo(&repo)?;
    if request.branch == request.base {
        return Err(refuse("publication-refs-invalid"));
    }
    let path = fleet(settings);
    let doc = approval_fleet(&path)?.ok_or_else(|| refuse("fleet-missing"))?;
    let lanes = carrying_lanes(&path, &doc).map_err(|e| delivery_refusal(item, &e))?;
    let lane = lanes
        .iter()
        .rfind(|lane| {
            &lane.item == item
                && lane
                    .repo
                    .as_deref()
                    .is_some_and(|r| r.eq_ignore_ascii_case(&repo))
        })
        .ok_or_else(|| refuse("carrier-unrecorded"))?;
    let mut approvals = BTreeMap::new();
    for key in lane.item_keys() {
        if let Some(approval) = approved_in(&doc, key).map_err(|e| delivery_refusal(key, &e))? {
            let progress = approval
                .read(settings, key)
                .map_err(|e| delivery_refusal(key, &e))?;
            if !approval.repo.eq_ignore_ascii_case(&repo)
                || approval.delivery_pr.is_some()
                || crate::watch::github::recorded(lane).is_some()
                || progress.delivery.is_some()
                || !progress.merged_at.is_empty()
                || !progress.records.is_empty()
            {
                return Err(delivery_refusal(key, "original-publication-already-exists"));
            }
            approvals.insert(key.to_owned(), approval.binding());
        }
    }
    if approvals.is_empty() {
        return Err(refuse("carrier-has-no-approved-item"));
    }
    let gh = crate::watch::github::handle(Path::new("gh"));
    let reference = gh
        .object::<Value>(
            TAG,
            &format!("repos/{repo}/git/ref/heads/{}", request.branch),
        )
        .map_err(|_| refuse("publication-head-unread"))?
        .filter(|reference| reference["object"]["sha"] == request.head)
        .ok_or_else(|| refuse("publication-head-changed"))?;
    if reference["object"]["type"] != "commit"
        || request.head.len() != 40
        || !request.head.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(refuse("publication-head-invalid"));
    }
    let body = serde_json::to_vec(&serde_json::json!({
        "base":request.base, "head":request.branch,
        "title":request.title, "body":request.body, "draft":request.draft
    }))?;
    let pending = serde_json::json!({"repo":repo, "head":request.head, "branch":request.branch, "base":request.base});
    super::record_pr_creation(&path, locking, &approvals, &pending, None)?;
    let endpoint = format!("repos/{repo}/pulls");
    let Ok(Answer::Printed { stdout, .. }) = gh.run(
        "create-approved-pr",
        &["api", &endpoint, "--method", "POST", "--input", "-"],
        Some(&body),
    ) else {
        return Err(refuse("publication-create-unconfirmed"));
    };
    let pull: Pull =
        serde_json::from_slice(&stdout).map_err(|_| refuse("publication-create-unread"))?;
    if pull.number == 0
        || pull.state != "open"
        || pull.head.sha != request.head
        || pull.head.branch != request.branch
        || pull.base.branch != request.base
        || !matches!(&pull.head.repo, Nullable::Present(head) if head.full_name.eq_ignore_ascii_case(&repo))
    {
        return Err(refuse("publication-create-result-mismatch"));
    }
    let delivery = ApprovedPr {
        repo,
        pr: pull.number,
        head: pull.head.sha,
    };
    super::record_pr_creation(&path, locking, &approvals, &pending, Some(&delivery))?;
    Ok(serde_json::json!({"delivery":delivery,"items":approvals.keys().collect::<Vec<_>>() }))
}

impl ApprovedChecklist {
    pub(crate) fn binding(&self) -> ApprovalBinding {
        ApprovalBinding {
            uuid: self.uuid.clone(),
            ask: self.ask.clone(),
            answer: self.answer.clone(),
            digest: self.verification.digest.clone(),
            actor: self.verification.actor.clone(),
            kind: self.verification.kind.clone(),
        }
    }

    fn matches_pull_approval(&self, value: &PullApproval) -> bool {
        value.uuid == self.uuid
            && value.ask == self.ask
            && value.answer == self.answer
            && value.digest == self.verification.digest
    }

    pub(super) fn can_bind(
        &self,
        observed: &Self,
        delivery: &ApprovedPr,
        recorded: Option<(String, u64)>,
    ) -> bool {
        match &self.delivery_pr {
            Some(bound) => {
                bound == delivery
                    || (Some(bound) == observed.delivery_pr.as_ref()
                        && bound.repo == delivery.repo
                        && bound.pr == delivery.pr)
            }
            None => recorded == Some((delivery.repo.clone(), delivery.pr)),
        }
    }

    fn matches_pr(&self, actual: &ApprovedDelivery) -> bool {
        self.delivery_pr.as_ref().is_some_and(|record| {
            Some(record.pr) == actual.pr && record.repo == actual.repo && record.head == actual.head
        })
    }

    pub(crate) fn matches_launch(&self, scope: &Value) -> bool {
        scope["uuid"] == self.uuid
            && scope["ask"] == self.ask
            && scope["answer"] == self.answer
            && scope["body"] == self.body
    }

    fn pull_evidence(
        &self,
        body: &str,
        delivery: &ApprovedDelivery,
    ) -> Option<BTreeMap<u64, String>> {
        if !self.repo.eq_ignore_ascii_case(&delivery.repo) {
            return None;
        }
        let mut matched = None;
        let mut lines = body.lines();
        if !lines.any(|line| line.trim_end() == "## Approved Triage evidence") {
            return None;
        }
        for line in lines
            .take_while(|line| !line.starts_with('#'))
            .filter(|line| !line.trim().is_empty())
        {
            let line = line.strip_prefix("Approved Triage delivery: ")?;
            let row: PullEvidence = serde_json::from_str(line).ok()?;
            if row.approval.uuid != self.uuid {
                continue;
            }
            if matched.is_some()
                || !self.matches_pull_approval(&row.approval)
                || !row.repo.eq_ignore_ascii_case(&delivery.repo)
                || Some(row.pr) != delivery.pr
                || row.head != delivery.head
                || row.boxes.iter().any(|(n, text)| {
                    *n == 0 || text.trim().is_empty() || text.contains(['\r', '\n'])
                })
            {
                return None;
            }
            matched = Some(row.boxes);
        }
        matched
    }

    fn legacy_evidence(&self, body: &str) -> Option<BTreeMap<u64, String>> {
        let mut markers = body
            .lines()
            .filter_map(|line| line.strip_prefix("Approved Triage checklist: "));
        let binding = serde_json::from_str(markers.next()?).ok()?;
        if markers.next().is_some() || !self.matches_pull_approval(&binding) {
            return None;
        }
        match evidence_lines(body) {
            Evidence::Lines(lines) => Some(lines),
            Evidence::Absent => Some(BTreeMap::new()),
            Evidence::Invalid => None,
        }
    }

    fn write(&self, run: &RunDir) -> std::result::Result<String, String> {
        let file = run.dir.join("approval");
        let contents = serde_json::to_string(self).map_err(|error| error.to_string())?;
        run.write(&file, &contents)
            .map_err(|error| error.to_string())?;
        Ok(file.display().to_string())
    }

    pub(crate) fn read(
        &self,
        settings: &Settings,
        item: &str,
    ) -> std::result::Result<ApprovedProgress, String> {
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

    pub(crate) fn require_complete(
        &self,
        settings: &Settings,
        item: &str,
    ) -> std::result::Result<(), String> {
        if self.read(settings, item)?.completion_state.as_deref() != Some("Done") {
            return Err("approved-triage-checklist-open".to_owned());
        }
        Ok(())
    }
}

pub(crate) fn approved_progress(
    settings: &Settings,
    item: &str,
) -> std::result::Result<Option<ApprovedProgress>, String> {
    approved_checklist(settings, item)?
        .map(|approval| approval.read(settings, item))
        .transpose()
}

/// Register the exact approved body record before publication can arm its head.
pub fn bind_publication(
    settings: &Settings,
    item: &str,
    repo: &str,
    pr: u64,
    locking: agent_runtime::record::Locking,
) -> crate::error::Result<Value> {
    let refuse = |cause: &str| {
        crate::error::Error::from(agent_runtime::Error::refused(
            "approved-triage-delivery-unverified",
            &[("item", item), ("cause", cause)],
        ))
    };
    let approval = approved_checklist(settings, item)
        .map_err(|e| refuse(&e))?
        .ok_or_else(|| refuse("approval-missing"))?;
    let progress = approval.read(settings, item).map_err(|e| refuse(&e))?;
    if !progress.merged_at.is_empty() || progress.delivery.is_some() {
        return Err(refuse("delivery-already-recorded"));
    }
    let pull = crate::watch::github::handle(Path::new("gh"))
        .object::<Pull>(TAG, &format!("repos/{repo}/pulls/{pr}"))
        .map_err(|_| refuse("pr-unread"))?
        .filter(|pull| pull.number == pr && pull.state == "open")
        .ok_or_else(|| refuse("pr-not-open"))?;
    let delivery = ApprovedPr {
        repo: repo.to_ascii_lowercase(),
        pr,
        head: pull.head.sha,
    };
    let candidate = ApprovedDelivery {
        repo: delivery.repo.clone(),
        pr: Some(pr),
        head: delivery.head.clone(),
        commit: String::new(),
        merged_at: String::new(),
    };
    if !matches!(&pull.body, Nullable::Present(body) if approval.pull_evidence(body, &candidate).is_some())
    {
        return Err(refuse("pr-proof-unbound"));
    }
    let path = state::item_path(&settings.state_dir, state::FLEET_KEY);
    super::bind_approved_pr(&path, item, &approval, &delivery, locking)?;
    Ok(serde_json::json!({"item": item, "delivery": delivery}))
}

pub fn settle_publication(
    settings: &Settings,
    item: &str,
    repo: &str,
    pr: u64,
) -> crate::error::Result<Value> {
    let refuse = |cause: &str| {
        crate::error::Error::from(agent_runtime::Error::refused(
            "approved-triage-delivery-unverified",
            &[("item", item), ("cause", cause)],
        ))
    };
    if approved_checklist(settings, item)
        .map_err(|cause| refuse(&cause))?
        .is_none()
    {
        return Err(refuse("approval-missing"));
    }
    let merged = Merged {
        repo,
        pr,
        explicit: true,
    };
    let result = match complete(
        settings,
        Path::new("gh"),
        item,
        &merged,
        Cause::Publication,
        false,
    ) {
        Completion::Settled(note) => serde_json::json!({"status":"settled", "note":note}),
        Completion::Unsettled {
            note,
            may_have_written,
            ..
        } => {
            serde_json::json!({"status":"unsettled", "note":note, "may_have_written":may_have_written})
        }
        Completion::ReportedGap { note, .. } => {
            serde_json::json!({"status":"unsettled", "note":note})
        }
        Completion::Supersession(retry) => {
            serde_json::json!({"status":"unsettled", "note":retry.cause})
        }
    };
    Ok(result)
}

pub(crate) fn dropped_item(settings: &Settings, item: &str) -> std::result::Result<bool, String> {
    get_item(settings, item).map(|item| crate::watch::tracker::dropped(&item.state.kind))
}

pub(crate) fn synced_mirror(settings: &Settings, item: &str) -> std::result::Result<bool, String> {
    let item = get_item(settings, item)?;
    Ok(item.synced_with.into_iter().flatten().any(|link| {
        let metadata = &link["metadata"];
        metadata["owner"].is_string()
            && metadata["repo"].is_string()
            && metadata["number"].is_number()
    }))
}

fn get_item(settings: &Settings, item: &str) -> std::result::Result<GotIssue, String> {
    let variables = serde_json::json!({ "id": item }).to_string();
    let args = [
        "graphql",
        "--query",
        BOX_ITEM,
        "--variables",
        variables.as_str(),
    ];
    let output = run_linear(settings, "get", &args).map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(host::stderr_text(&output));
    }
    serde_json::from_slice::<Got>(&output.stdout)
        .map(|got| got.issue)
        .map_err(|error| error.to_string())
}

/// Why the close completes the boxes rather than the lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The close observed that the lane's sandbox was absent.
    SandboxGone,
    /// The lane ended. The close did not establish sandbox absence.
    LaneEnded,
    /// The merge workflow is completing the tracker before closing the lane.
    Publication,
}

impl Cause {
    fn word(self) -> &'static str {
        match self {
            Cause::SandboxGone => "sandbox-gone",
            Cause::LaneEnded => "lane-ended",
            Cause::Publication => "publication",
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
const BOX_ITEM: &str = "query BoxItem($id: String!) { issue(id: $id) { description state { name type } syncedWith { metadata { ... on ExternalEntityInfoGithubMetadata { owner repo number } } } } }";

#[derive(Deserialize)]
struct Got {
    issue: GotIssue,
}

#[derive(Deserialize)]
struct GotIssue {
    #[serde(default)]
    description: Option<String>,
    state: GotState,
    #[serde(rename = "syncedWith")]
    synced_with: Option<Vec<Value>>,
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
) -> Result<(), &'static str> {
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
) -> Completion {
    match settle(settings, gh, item, merged, cause) {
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
pub(crate) fn complete_reading(
    settings: &Settings,
    item: &str,
    merged_at: Option<&str>,
    number: u64,
    evidence: &str,
    expected: Option<&ApprovalBinding>,
    delivery: Option<&ApprovedDelivery>,
) -> ReadingCompletion {
    let approval = match approved_checklist(settings, item) {
        Ok(approval) if approval.as_ref().map(ApprovedChecklist::binding).as_ref() == expected => {
            approval
        }
        Ok(_) => return ReadingCompletion::Pending("approved-triage-checklist-changed".to_owned()),
        Err(cause) => {
            return ReadingCompletion::Pending(format!("approved-triage-checklist: {cause}"));
        }
    };
    write_reading(
        settings,
        item,
        merged_at,
        number,
        evidence,
        (approval.as_ref(), delivery),
        None,
    )
}

fn write_reading(
    settings: &Settings,
    item: &str,
    merged_at: Option<&str>,
    number: u64,
    evidence: &str,
    approved: (Option<&ApprovedChecklist>, Option<&ApprovedDelivery>),
    retry: Option<&Value>,
) -> ReadingCompletion {
    let (approval, delivery) = approved;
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
    let delivery = delivery.map(|delivery| {
        serde_json::to_string(delivery).expect("delivery serialization cannot fail")
    });
    if let Some(file) = &approval_file {
        args.extend(["--approved-triage-file", file]);
    }
    if let Some(delivery) = &delivery {
        args.extend(["--approved-delivery", delivery]);
    }
    if let Some(at) = merged_at {
        args.extend(["--post-merge-at", at]);
    }
    args.extend(["--done-when-met", &number, "--evidence-file", &file]);
    let retry_file = run.dir.join("proof-retry.json");
    let retry_path = retry_file.display().to_string();
    if let Some(retry) = retry {
        if let Err(error) = run.write(&retry_file, &retry.to_string()) {
            return ReadingCompletion::Known(format!(
                "boxes-unticked cause=retry-unwritten error={error}"
            ));
        }
        args.extend(["--approved-proof-retry-file", &retry_path]);
    }

    match run_linear(settings, "complete", &args) {
        Ok(out) if out.status.success() => {
            ReadingCompletion::Known(format!("boxes-ticked by=watch boxes={number}"))
        }
        Ok(out) => {
            let stderr = host::stderr_text(&out);
            if let Some(proof) = proof_unconfirmed(&stderr) {
                return ReadingCompletion::Pending(proof);
            }
            if let Some(state) =
                diagnostic(&stderr, |key| key == "approved-triage-state-unconfirmed")
            {
                return ReadingCompletion::Pending(state);
            }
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
) -> Option<Outcome> {
    let unsettled = |note: &str| {
        Some(Outcome::Unsettled {
            note: note.to_owned(),
            may_have_written: false,
        })
    };
    let Ok(issue) = get_item(settings, item) else {
        return unsettled("boxes-unticked cause=item-unread");
    };
    let fleet_path = fleet(settings);
    let doc = match approval_fleet(&fleet_path) {
        Ok(doc) => doc,
        Err(cause) => return unsettled(&format!("boxes-unticked cause={cause}")),
    };
    let approval = match doc.as_ref().map(|doc| approved_in(doc, item)).transpose() {
        Ok(approval) => approval.flatten(),
        Err(cause) => return unsettled(&format!("boxes-unticked cause={cause}")),
    };
    let progress = match &approval {
        Some(approval) => match approval.read(settings, item) {
            Ok(progress) => Some(progress),
            Err(cause) => return unsettled(&format!("boxes-unticked cause={cause}")),
        },
        None => None,
    };
    if approval.is_some() && crate::watch::tracker::dropped(&issue.state.kind) {
        return None;
    }
    if issue.state.kind == "completed"
        && progress
            .as_ref()
            .is_some_and(|p| p.completion_state.as_deref() == Some("Done"))
    {
        return None;
    }
    let description = progress
        .as_ref()
        .map(|p| p.description.as_str())
        .or(issue.description.as_deref())
        .unwrap_or_default();
    let open = match crate::watch::verifying::open_branch_boxes(settings, description) {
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
    let Nullable::Present(merged_at) = &pull.merged_at else {
        return unsettled("boxes-unticked cause=pr-unmerged");
    };
    let body = match &pull.body {
        Nullable::Present(body) => body.as_str(),
        Nullable::Absent | Nullable::Null => "",
    };
    let mut delivery = None;
    let (word, lines) = if let Some(approval) = &approval {
        let Nullable::Present(commit) = &pull.merge_commit_sha else {
            return unsettled("boxes-unticked cause=approved-triage-delivery-unread");
        };
        let actual = ApprovedDelivery {
            repo: merged.repo.to_ascii_lowercase(),
            pr: Some(merged.pr),
            head: pull.head.sha.clone(),
            commit: commit.clone(),
            merged_at: merged_at.clone(),
        };
        if Some(pull.number) != actual.pr || !approval.repo.eq_ignore_ascii_case(merged.repo) {
            return unsettled("boxes-unticked cause=approved-triage-delivery-unread");
        }
        if let Some(previous) = progress.as_ref().and_then(|p| p.delivery.as_ref())
            && previous != &actual
        {
            return unsettled("boxes-unticked cause=approved-triage-delivery-conflict");
        }
        let progress = progress.as_ref().expect("approved progress read above");
        let bound = approval.matches_pr(&actual);
        let already_proved = progress.delivery.as_ref() == Some(&actual);
        let legacy = approval.delivery_pr.is_none()
            && progress.delivery.is_none()
            && (progress.merged_at.is_empty() || progress.merged_at == actual.merged_at)
            && doc.as_ref().is_some_and(|doc| {
                recorded_publication(&fleet_path, doc, item)
                    .is_ok_and(|recorded| recorded == Some((actual.repo.clone(), merged.pr)))
            });
        if (!bound && approval.delivery_pr.is_some()) || !(bound || already_proved || legacy) {
            return unsettled("boxes-unticked cause=approved-triage-delivery-unverified");
        }
        if open.is_empty() && already_proved {
            return Some(match complete_recorded(settings, item, approval) {
                Supersession::Settled => {
                    Outcome::Ticked("boxes-settled by=approved-delivery".to_owned())
                }
                Supersession::Unsettled(cause) => Outcome::Unsettled {
                    note: cause,
                    may_have_written: true,
                },
                Supersession::NotDone => {
                    unreachable!("recorded completion either settles or refuses")
                }
            });
        }
        let Some(lines) = approval.pull_evidence(body, &actual).or_else(|| {
            (legacy || already_proved)
                .then(|| approval.legacy_evidence(body))
                .flatten()
        }) else {
            return unsettled("boxes-unticked cause=approved-triage-checklist-changed");
        };
        delivery = Some(actual);
        ("evidence-partial", lines)
    } else {
        match evidence_lines(body) {
            Evidence::Absent => ("evidence-absent", BTreeMap::new()),
            Evidence::Invalid => ("evidence-invalid", BTreeMap::new()),
            Evidence::Lines(lines) => ("evidence-partial", lines),
        }
    };
    if approval.is_none()
        && merged.explicit
        && !lines.is_empty()
        && let Err(reason) = numbering(settings, item, &pull, merged_at, description)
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
    if partial && ((approval.is_none() && !merged.explicit) || with.is_empty()) {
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
    if let Some(delivery) = delivery {
        args.extend([
            "--approved-delivery".to_owned(),
            serde_json::to_string(&delivery).expect("delivery serialization cannot fail"),
        ]);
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
            if let Err(e) = run.write(&snapshot, description) {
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

fn proof_unconfirmed(stderr: &str) -> Option<String> {
    diagnostic(stderr, |key| {
        matches!(
            key,
            "approved-triage-proof-committed" | "approved-triage-proof-write-unconfirmed"
        )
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

/// On an approved mirror a proof may have landed before the state write.
/// Resume that completion against the same attributed checklist.
pub(crate) fn retry_verification(
    settings: &Settings,
    item: &str,
    armed: bool,
    prior: Option<&str>,
) -> Supersession {
    let pending = prior.and_then(|row| {
        let (number, proof) = row.strip_prefix("box=")?.split_once(' ')?;
        let proof = proof_unconfirmed(proof)?;
        let proof = serde_json::from_str::<Value>(&proof).ok()?;
        Some((number.parse::<u64>().ok()?, proof))
    });
    let remains_pending = |cause: String| {
        Supersession::Unsettled(if pending.is_some() {
            prior.unwrap_or(&cause).to_owned()
        } else {
            cause
        })
    };
    let approval = match approved_checklist(settings, item) {
        Ok(Some(approval)) => approval,
        Ok(None) if pending.is_some() => return remains_pending("approval-missing".to_owned()),
        Ok(None) if armed => return Supersession::NotDone,
        Ok(None) => return retry_supersession(settings, item),
        Err(cause) => return remains_pending(cause),
    };
    if let Some(prior) = prior
        && prior.starts_with("box=")
        && prior.contains(" boxes-unknown ")
    {
        // No comment identity came back from the adapter. Leave the exact
        // write unresolved rather than deriving a new one from a fresh read.
        return Supersession::Unsettled(prior.to_owned());
    }
    let progress = match approval.read(settings, item) {
        Ok(progress) => progress,
        Err(cause) => return remains_pending(cause),
    };
    if let Some((number, proof)) = pending.as_ref() {
        let hold = || remains_pending("proof-unread".to_owned());
        let Some(id) = proof["comment_id"].as_str() else {
            return hold();
        };
        let patch = &proof["patch"];
        let number_key = number.to_string();
        match progress.records.get(id) {
            Some(Some(record))
                if record["boxes"][&number_key]["action"] == "met"
                    && (patch.is_null() || record == patch) => {}
            Some(_) => return hold(),
            None => {
                let Some(evidence) = patch["boxes"][&number_key]["evidence"].as_str() else {
                    return hold();
                };
                let Ok(delivery) = ApprovedDelivery::deserialize(&patch["delivery"]) else {
                    return hold();
                };
                if proof["error"] != "approved-triage-proof-write-unconfirmed"
                    || proof["issue"] != item
                    || progress.delivery.as_ref() != Some(&delivery)
                    || patch["merged_at"] != delivery.merged_at
                {
                    return hold();
                }
                match write_reading(
                    settings,
                    item,
                    Some(&delivery.merged_at),
                    *number,
                    evidence,
                    (Some(&approval), Some(&delivery)),
                    Some(proof),
                ) {
                    ReadingCompletion::Known(_) | ReadingCompletion::Pending(_) => return hold(),
                }
            }
        }
    }
    if progress.completion_state.as_deref() != Some("Done") {
        return Supersession::NotDone;
    }
    complete_recorded(settings, item, &approval)
}

fn complete_recorded(
    settings: &Settings,
    item: &str,
    approval: &ApprovedChecklist,
) -> Supersession {
    let retry = || -> std::result::Result<_, String> {
        let run = RunDir::create(&settings.state_dir).map_err(|e| e.to_string())?;
        let file = approval.write(&run)?;
        run_linear(
            settings,
            "complete",
            &["issues", "complete", item, "--approved-triage-file", &file],
        )
        .map_err(|e| e.to_string())
    };
    match retry() {
        Ok(out) if out.status.success() => Supersession::Settled,
        Ok(out) => {
            Supersession::Unsettled(completion_note(&host::stderr_text(&out), out.status.code()))
        }
        Err(cause) => Supersession::Unsettled(cause),
    }
}

/// The line the linear package prints for a write Linear may have applied:
/// a 5xx or a lost answer (`lib/common.sh` `linear_retry_wait`).
const WRITE_UNCONFIRMED: &str = "linear-http: write=unconfirmed";

/// The note a completion the tracker CLI refused leaves: a write Linear
/// may have applied, the checklist's own refusal with the boxes it names, a
/// quota hold, or the exit.
fn completion_note(stderr: &str, code: Option<i32>) -> String {
    if let Some(line) = proof_unconfirmed(stderr)
        && let Ok(proof) = serde_json::from_str::<Value>(&line)
    {
        return format!(
            "boxes-unknown cause={} comment_id={}",
            proof["error"].as_str().unwrap_or("proof-unconfirmed"),
            proof["comment_id"].as_str().unwrap_or("-")
        );
    }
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
    fn shared_pr_reads_each_approval_at_its_exact_delivery() {
        let digest = "a".repeat(64);
        let approval: ApprovedChecklist = serde_json::from_value(serde_json::json!({
            "uuid": "approved-mirror", "ask": "owner-ask", "answer": "owner-answer",
            "body": "## Done when\n- [ ] approved check", "repo": "owner/repo", "number": 42,
            "verification": {"actor": "fleet-app", "kind": "bot", "digest": digest}
        }))
        .unwrap();
        let head = "c".repeat(40);
        let delivery = ApprovedDelivery {
            repo: "owner/repo".to_owned(),
            pr: Some(17),
            head: head.clone(),
            commit: "d".repeat(40),
            merged_at: "2026-12-01T10:00:00Z".to_owned(),
        };
        let row = serde_json::json!({
            "uuid": "approved-mirror", "ask": "owner-ask", "answer": "owner-answer", "digest": digest,
            "repo": "owner/repo", "pr": 17, "head": head, "boxes": {"1": "observed"}
        });
        let mut other = row.clone();
        other["uuid"] = serde_json::json!("joined-mirror");
        other["boxes"]["1"] = serde_json::json!("joined proof");
        let body = format!(
            "## Approved Triage evidence\nApproved Triage delivery: {other}\nApproved Triage delivery: {row}\n"
        );
        assert_eq!(
            approval.pull_evidence(&body, &delivery),
            Some(BTreeMap::from([(1, "observed".to_owned())]))
        );
        let mut joined = approval;
        joined.uuid = "joined-mirror".to_owned();
        assert_eq!(
            joined.pull_evidence(&body, &delivery),
            Some(BTreeMap::from([(1, "joined proof".to_owned())]))
        );
        let later = ApprovedDelivery {
            pr: Some(18),
            ..delivery.clone()
        };
        assert_eq!(joined.pull_evidence(&body, &later), None);
        assert_eq!(
            joined.pull_evidence(&body.replace("owner-answer", "other-answer"), &delivery),
            None
        );
        let repeated = format!("{body}Approved Triage delivery: {other}\n");
        assert_eq!(joined.pull_evidence(&repeated, &delivery), None);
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
