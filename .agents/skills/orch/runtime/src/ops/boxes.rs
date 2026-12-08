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
use agent_runtime::intent::EffectOp;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::settings::Settings;
use crate::state;
use crate::verify::wire::{Nullable, PageInfo, Pull};
use crate::watch::tracker::{Quota, WORKFLOW_ROLES, WorkflowRoles};

/// The heading the lane writes its evidence under, in the pull request
/// body `submit-pr.md` § 2 step 3 builds.
pub const HEADING: &str = "## Done-when evidence";

const TAG: &str = "close-boxes";
const BOUND: Duration = Duration::from_secs(120);
pub(crate) const CHECKLIST_OPEN: &str = "approved-triage-checklist-open";
pub(crate) const SHARED_MIRROR: &str = "approved-shared-pr-manual-completion";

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

pub fn approved_checklist(
    settings: &Settings,
    item: &str,
) -> std::result::Result<Option<ApprovedChecklist>, String> {
    checklist(settings, item, ChecklistCompletion::Manual)
}

pub(crate) fn automatic_checklist(
    settings: &Settings,
    item: &str,
    delivery: Option<&state::DeliveryKey>,
) -> std::result::Result<Option<ApprovedChecklist>, String> {
    checklist(settings, item, ChecklistCompletion::Automatic(delivery))
}

enum ChecklistCompletion<'a> {
    Manual,
    Automatic(Option<&'a state::DeliveryKey>),
}

#[allow(
    clippy::disallowed_methods,
    reason = "read the same durable fleet Triage approval used by launch before resolving completion"
)]
fn checklist(
    settings: &Settings,
    item: &str,
    completion: ChecklistCompletion<'_>,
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
    let Some(approved) = decisions
        .get(item)
        .filter(|v| !v.is_null())
        .map(checklist_row)
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    if let ChecklistCompletion::Automatic(delivery) = completion {
        let delivery = delivery.ok_or(SHARED_MIRROR)?;
        let fleet = snapshot
            .into_fleet(&path)
            .map_err(|error| error.to_string())?;
        if !sole_delivery_item(&path, &fleet, delivery, item)? {
            return Err(SHARED_MIRROR.to_owned());
        }
    }
    Ok(Some(approved))
}

pub(crate) fn terminal_checklist(
    decisions: &Value,
    item: &str,
    github_synced: bool,
) -> std::result::Result<Option<ApprovedChecklist>, String> {
    if let Some(row) = decisions.get(item) {
        return checklist_row(row);
    }
    // No other item's approval can constrain a confirmed unsynced row.
    if github_synced {
        return Err("approved-triage-decision-unread".to_owned());
    }
    Ok(None)
}

fn checklist_row(row: &Value) -> std::result::Result<Option<ApprovedChecklist>, String> {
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

/// A shared delivery's numbered evidence can refer to another checklist.
/// A recovered close may record the PR after losing its join list. An empty
/// saved list needs corroboration from the lane for the same delivery.
fn sole_delivery_item(
    path: &Path,
    fleet: &state::FleetState,
    delivery: &state::DeliveryKey,
    item: &str,
) -> Result<bool, String> {
    let mut logged = None;
    for row in fleet.fleet_log.iter().filter(|row| row["kind"] == "cycle") {
        let Some(saved) = row.get("delivery") else {
            continue;
        };
        let saved: state::LoggedDelivery =
            serde_json::from_value(saved.clone()).map_err(|error| error.to_string())?;
        if saved.key == *delivery {
            let landing = (saved.phase, saved.merged_at);
            if row["item"] != item
                || !saved.carried_items.is_empty()
                || logged.is_some_and(|previous| previous != landing)
            {
                return Ok(false);
            }
            logged = Some(landing);
        }
    }
    let mut held_attempt = None;
    for intent in fleet.intents.iter().filter(|intent| {
        intent.open()
            && intent.op == EffectOp::CloseResources
            && intent.extra.contains_key("held_delivery")
    }) {
        let members = state::LaneMembers::of(path, intent).map_err(|error| error.to_string())?;
        if let Some(held) = members
            .held_delivery
            .filter(|held| held.proof.key == *delivery)
        {
            if intent.target != item || !held.joins.is_empty() || held_attempt.is_some() {
                return Ok(false);
            }
            held_attempt = Some((held.proof.phase, members.close_attempt));
        }
    }

    let mut owners = fleet.lanes.iter().filter(|lane| {
        if lane.read_only {
            return false;
        }
        let phase = super::cycle::phase_window(lane, &fleet.fleet_log);
        if lane.item == item
            && let Some((bound, attempt)) = &held_attempt
        {
            return phase == Some(*bound)
                && attempt
                    .as_ref()
                    .is_some_and(|attempt| attempt.matches(lane, phase));
        }
        // A superseded cycle cannot bind today's lane.
        crate::watch::github::recovery_recorded(lane, phase)
            .map(|(repo, pr)| state::DeliveryKey::pull(&repo, pr))
            .or_else(|| {
                let cycle = lane.extra.get("cycle")?;
                (cycle["delivery_historical"] != true
                    && (lane.status == state::LaneStatus::Done || phase.is_none()))
                .then(|| state::DeliveryKey::cycle(cycle, lane.repo.as_deref()))
                .flatten()
            })
            .as_ref()
            == Some(delivery)
    });
    let Some(owner) = owners
        .next()
        .filter(|lane| lane.item == item && lane.carried.is_empty() && owners.next().is_none())
    else {
        return Ok(false);
    };
    // A completed cycle binds the archived merge to the lane that still
    // has its membership. A later attempt can reuse that lane's item key.
    Ok(logged.is_none_or(|(phase, at)| {
        owner.extra.get("cycle").is_some_and(|cycle| {
            cycle["delivery_historical"] != true
                && state::DeliveryKey::cycle(cycle, owner.repo.as_deref()).as_ref()
                    == Some(delivery)
                && cycle.get("delivery_phase").and_then(|bound| {
                    serde_json::from_value::<super::cycle::PhaseWindow>(bound.clone()).ok()
                }) == Some(phase)
                && super::cycle::merged_stamp(cycle) == Some(at)
        })
    }))
}

enum ApprovedCompletion {
    Done,
    Open,
    Unread,
}

impl ApprovedChecklist {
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

    fn completion_state(
        &self,
        settings: &Settings,
        item: &str,
    ) -> std::result::Result<ApprovedCompletion, String> {
        Ok(match self.read(settings, item)?.get("completion_state") {
            Some(value) if value == "Done" => ApprovedCompletion::Done,
            Some(value) if value.is_null() || value == "Verifying" => ApprovedCompletion::Open,
            _ => ApprovedCompletion::Unread,
        })
    }

    pub(crate) fn require_complete(
        &self,
        settings: &Settings,
        item: &str,
    ) -> std::result::Result<(), String> {
        match self.completion_state(settings, item)? {
            ApprovedCompletion::Done => Ok(()),
            ApprovedCompletion::Open => Err(CHECKLIST_OPEN.to_owned()),
            ApprovedCompletion::Unread => Err("approved-triage-checklist-unread".to_owned()),
        }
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
    ProofCommitted(CommittedProof),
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
    approved: bool,
) -> Completion {
    match settle(settings, gh, item, merged, cause, approved) {
        None => Completion::Settled(None),
        Some(Outcome::Ticked(note)) => Completion::Settled(Some(note)),
        Some(Outcome::Supersession(retry)) => Completion::Supersession(retry),
        Some(Outcome::ProofCommitted(receipt)) => Completion::ProofCommitted(receipt),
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
pub(crate) fn complete_reading(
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
    match run_linear(settings, "complete", &args) {
        Ok(out) if out.status.success() => {
            ReadingCompletion::Known(format!("boxes-ticked by=watch boxes={number}"))
        }
        Ok(out) => {
            let stderr = host::stderr_text(&out);
            if let Some(receipt) = CommittedProof::of(&stderr) {
                return ReadingCompletion::Pending(receipt.note());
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
    ProofCommitted(CommittedProof),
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
    approved: bool,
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
    let delivery = state::DeliveryKey::pull(merged.repo, merged.pr);
    let authority = if approved {
        automatic_checklist(settings, item, Some(&delivery)).and_then(|scope| {
            scope
                .map(Some)
                .ok_or_else(|| "approved-triage-decision-unread".to_owned())
        })
    } else {
        Ok(None)
    };
    let approval = match authority {
        Ok(approval) => approval,
        Err(mut cause) => {
            if cause == SHARED_MIRROR {
                let manual = approved_checklist(settings, item).and_then(|scope| {
                    scope
                        .map(|scope| scope.completion_state(settings, item))
                        .transpose()
                });
                // Only confirmed manual completion lifts the shared-delivery hold.
                match manual {
                    Ok(Some(ApprovedCompletion::Done)) => return None,
                    Err(read) if read != CHECKLIST_OPEN => cause = read,
                    Ok(_) | Err(_) => {}
                }
            }
            return unsettled(&format!("boxes-unticked cause={cause}"));
        }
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
    let Nullable::Present(merged_at) = &pull.merged_at else {
        return unsettled("boxes-unticked cause=pr-unmerged");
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
            if let Some(receipt) = CommittedProof::of(&stderr) {
                return Some(Outcome::ProofCommitted(receipt));
            }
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
    if let Some(receipt) = CommittedProof::of(stderr) {
        return receipt.note();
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

pub(crate) const PROOF_COMMITTED: &str = "approved-triage-proof-committed";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CommittedProof {
    error: String,
    pub issue: String,
    pub comment_id: String,
    pub cause: String,
}

impl CommittedProof {
    fn of(stderr: &str) -> Option<Self> {
        stderr
            .lines()
            .filter_map(|line| serde_json::from_str::<Self>(line).ok())
            .find(|receipt| {
                receipt.error == PROOF_COMMITTED
                    && !receipt.issue.trim().is_empty()
                    && !receipt.comment_id.trim().is_empty()
                    && matches!(
                        receipt.cause.as_str(),
                        "readback-unread" | "readback-unmatched"
                    )
            })
    }

    fn note(&self) -> String {
        format!(
            "{PROOF_COMMITTED} issue={} comment_id={} cause={}",
            self.issue, self.comment_id, self.cause
        )
    }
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
    fn committed_proof_notes_preserve_the_acknowledged_identity_before_quota() {
        let quota = r#"{"code":"RATELIMITED","quota":{"reset":"2026-01-29T18:00:00Z"}}"#;
        for cause in ["readback-unread", "readback-unmatched"] {
            let receipt = serde_json::json!({"error": PROOF_COMMITTED, "issue": "KEN-1",
                "comment_id": "proof-2", "cause": cause});
            let stderr = format!("{WRITE_UNCONFIRMED}\n{quota}\n{receipt}\n");
            assert_eq!(
                completion_note(&stderr, Some(1)),
                format!(
                    "approved-triage-proof-committed issue=KEN-1 comment_id=proof-2 cause={cause}"
                )
            );
            for (field, invalid) in [("comment_id", " "), ("issue", ""), ("cause", "unknown")] {
                let mut malformed = receipt.clone();
                malformed[field] = invalid.into();
                let stderr = format!("{WRITE_UNCONFIRMED}\n{quota}\n{malformed}\n");
                assert_eq!(
                    completion_note(&stderr, Some(1)),
                    "boxes-unknown cause=unconfirmed"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "isolated tracker replies and the call log are local test fixtures"
    )]
    fn a_recorded_reading_with_unmatched_readback_stays_pending() {
        use crate::settings::{self, Flags};
        use agent_runtime::settings::Roots;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let cli = path.join("linear.sh");
        std::os::unix::fs::symlink(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../tests/rust/fixtures/linear-fixture/linear.sh"),
            &cli,
        )
        .unwrap();
        let settings = settings::load(
            &Roots {
                project: path.to_path_buf(),
                common: path.to_path_buf(),
            },
            &[(settings::TRACKER_CLI_KEY.into(), cli.into_os_string())],
            &Flags {
                state_dir: Some(path.to_path_buf()),
                private_env: false,
            },
        )
        .unwrap();
        let approval = serde_json::from_value(serde_json::json!({
            "uuid": "uuid-mirror", "ask": "ask-1", "answer": "answer-1",
            "body": "## Done when\n- [ ] Production check", "repo": "o/r", "number": 8,
            "verification": {"kind": "bot", "actor": "bot-id", "digest": "a".repeat(64)}
        }))
        .unwrap();
        let receipt = serde_json::json!({"error": PROOF_COMMITTED, "issue": "KEN-1",
            "comment_id": "proof-3", "cause": "readback-unmatched"});
        std::fs::write(
            path.join("linear.json"),
            serde_json::json!({"issues complete": {"exit": 1, "stderr": format!("{receipt}\n")}})
                .to_string(),
        )
        .unwrap();
        let ReadingCompletion::Pending(note) =
            complete_reading(&settings, "KEN-1", None, 1, "observed", Some(&approval))
        else {
            panic!("a committed write with unread confirmation must remain pending");
        };
        assert_eq!(
            note,
            "approved-triage-proof-committed issue=KEN-1 comment_id=proof-3 cause=readback-unmatched"
        );
        let log = std::fs::read_to_string(path.join("linear.log")).unwrap();
        let calls: Vec<_> = log.lines().collect();
        assert_eq!(calls.len(), 1, "{log}");
        assert!(
            calls[0].starts_with("issues complete KEN-1 --approved-triage-file "),
            "{log}"
        );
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
