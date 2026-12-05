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
#[derive(Deserialize, Eq, PartialEq, Serialize)]
pub struct ApprovedChecklist {
    pub uuid: String,
    ask: String,
    answer: String,
    pub body: String,
    repo: String,
    number: u64,
    verification: VerificationAuthor,
}

#[derive(Deserialize, Eq, PartialEq, Serialize)]
struct VerificationAuthor {
    actor: String,
    kind: AuthorKind,
    digest: String,
}

#[derive(Deserialize, Eq, PartialEq, Serialize)]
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
    ) -> std::result::Result<ApprovedLanding, String> {
        let path = state::item_path(&settings.state_dir, state::FLEET_KEY);
        let fleet = crate::watch::lanes::read_fleet(&path).map_err(|error| error.to_string())?;
        ApprovedLanding::from_lanes(settings, &fleet.lanes, item, &self.repo)
    }

    fn evidence_bound(&self, body: &str, shared: bool) -> bool {
        let expected = serde_json::json!({
            "uuid": self.uuid, "ask": self.ask, "answer": self.answer,
            "digest": self.verification.digest,
        });
        let mut bindings = body
            .lines()
            .filter_map(|line| line.strip_prefix("Approved Triage checklist: "));
        if !shared {
            return bindings
                .next()
                .and_then(|line| serde_json::from_str::<Value>(line).ok())
                == Some(expected)
                && bindings.next().is_none();
        }
        let mut matched = false;
        for line in bindings {
            let Ok(binding) = serde_json::from_str::<Value>(line) else {
                return false;
            };
            let Some(uuid) = binding["uuid"].as_str().filter(|uuid| !uuid.is_empty()) else {
                return false;
            };
            if uuid == self.uuid {
                if matched || binding != expected {
                    return false;
                }
                matched = true;
            } else if ["ask", "answer", "digest"]
                .iter()
                .any(|key| binding[*key].as_str().is_none_or(str::is_empty))
            {
                return false;
            }
        }
        matched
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

pub(crate) enum ApprovedLanding {
    Standalone,
    Recorded(RecordedDelivery),
}

pub(crate) struct RecordedDelivery {
    pull: state::BoxDelivery,
    source: DeliverySource,
}

enum DeliverySource {
    Shared {
        armed_at: Timestamp,
        head: String,
        recorded_merge: Option<Timestamp>,
    },
    ArchivedMicro {
        closed_out_at: Timestamp,
    },
}

impl ApprovedLanding {
    fn from_lanes(
        settings: &Settings,
        lanes: &[state::Lane],
        item: &str,
        repo: &str,
    ) -> std::result::Result<Self, String> {
        let mut carriers = lanes.iter().filter(|lane| lane.carries(item));
        let Some(lane) = carriers.next() else {
            return main_checkout_micro(settings, item, repo)?
                .ok_or_else(|| "approved-delivery-membership-missing".into());
        };
        if carriers.next().is_some() {
            return Err("approved-delivery-membership-ambiguous".into());
        }
        if lane.item == item && lane.carried.is_empty() {
            return Ok(Self::Standalone);
        }
        let admission = if lane.item == item {
            lane.launched_at.as_deref()
        } else {
            let mut memberships = lane.carried.iter().filter(|row| row.item == item);
            let row = memberships
                .next()
                .ok_or("approved-delivery-membership-missing")?;
            if memberships.next().is_some() {
                return Err("approved-delivery-membership-ambiguous".into());
            }
            (row.tracker.as_deref() == Some("linear")
                && row
                    .repo
                    .as_deref()
                    .is_some_and(|r| r.eq_ignore_ascii_case(repo)))
            .then_some(row.at.as_str())
        };
        let admitted_at = admission
            .and_then(|value| value.parse::<Timestamp>().ok())
            .ok_or("approved-delivery-membership-unread")?;
        RecordedDelivery::from_queue(settings, lane, repo, admitted_at).map(Self::Recorded)
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "read the standalone micro workflow's own item state or existing close-out receipt"
)]
fn main_checkout_micro(
    settings: &Settings,
    item: &str,
    repo: &str,
) -> std::result::Result<Option<ApprovedLanding>, String> {
    let matches = |doc: &serde_json::Map<String, Value>| {
        doc.get("issue_id").and_then(Value::as_str) == Some(item)
            && doc.get("tier").and_then(Value::as_str) == Some("micro")
            && doc.get("branch").and_then(Value::as_str) == Some(item.to_ascii_lowercase().as_str())
            && doc.get("worktree").and_then(Value::as_str).map(Path::new)
                == Some(settings.roots.common.as_path())
    };
    let path = state::item_path(&settings.state_dir, item);
    let load = |path: &Path| state::load(path).map_err(|error| error.to_string());
    if let Some(record) = load(&path)? {
        return Ok(matches(&record.doc).then_some(ApprovedLanding::Standalone));
    }
    let Some(receipt) = load(&crate::archive::close_out_receipt(&path))? else {
        return Ok(None);
    };
    let stamp: state::CloseOutStamp = serde_json::from_value(Value::Object(receipt.doc))
        .map_err(|_| "approved-delivery-close-out-unread")?;
    let Some(pull) = stamp.close_out_delivery else {
        return Ok(None);
    };
    let closed_out_at = stamp
        .closed_out_at
        .parse::<Timestamp>()
        .map_err(|_| "approved-delivery-close-out-unread")?;
    if stamp.close_out_attempt.is_some()
        || pull.pr == 0
        || !pull.repo.eq_ignore_ascii_case(repo)
        || crate::verify::validate_repo(repo).is_err()
    {
        return Ok(None);
    }
    Ok(saved_state(settings, pull.pr)?
        .filter(|record| matches(&record.doc))
        .map(|_| {
            ApprovedLanding::Recorded(RecordedDelivery {
                pull,
                source: DeliverySource::ArchivedMicro { closed_out_at },
            })
        }))
}

#[allow(
    clippy::disallowed_methods,
    reason = "read the merge workflow's existing saved item state"
)]
fn saved_state(
    settings: &Settings,
    pr: u64,
) -> std::result::Result<Option<state::Snapshot>, String> {
    let path = settings
        .roots
        .common
        .join(format!("tmp/cycle-state/workflow-state-pr-{pr}.json"));
    state::load(&path).map_err(|error| error.to_string())
}

impl RecordedDelivery {
    #[allow(
        clippy::disallowed_methods,
        reason = "read the carrier queue state or its existing close-out copy"
    )]
    fn from_queue(
        settings: &Settings,
        lane: &state::Lane,
        repo: &str,
        admitted_at: Timestamp,
    ) -> std::result::Result<Self, String> {
        let missing = "approved-delivery-record-missing";
        if crate::watch::hosted::host_of(lane) != "local"
            || crate::verify::validate_repo(repo).is_err()
            || !lane
                .repo
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case(repo))
        {
            return Err(missing.into());
        }
        let path = state::item_path(&settings.state_dir, &lane.item);
        let load = |path: &Path| state::load(path).map_err(|error| error.to_string());
        let (snapshot, archived) = match load(&path)? {
            Some(snapshot) => (snapshot, None),
            None => {
                // A cycle can be inferred. Use it to locate a saved item
                // state, whose own open-PR queue observation must agree.
                let cycle = lane.extra.get("cycle").ok_or(missing)?;
                if lane.status != state::LaneStatus::Done
                    || !cycle["repo"]
                        .as_str()
                        .is_some_and(|r| r.eq_ignore_ascii_case(repo))
                {
                    return Err(missing.into());
                }
                let pr = cycle["pr"].as_u64().filter(|pr| *pr > 0).ok_or(missing)?;
                let at = cycle
                    .pointer("/stamps/merged")
                    .and_then(Value::as_str)
                    .and_then(|stamp| stamp.parse::<Timestamp>().ok())
                    .ok_or(missing)?;
                (saved_state(settings, pr)?.ok_or(missing)?, Some((pr, at)))
            }
        };
        let doc = snapshot.doc;
        if doc.get("issue_id").and_then(Value::as_str) != Some(lane.item.as_str()) {
            return Err("approved-delivery-record-item-mismatch".into());
        }
        let memory: super::queue_watch::Memory =
            serde_json::from_value(doc.get("queue_watch").ok_or(missing)?.clone())
                .map_err(|_| "approved-delivery-queue-unread")?;
        if !memory.was_queued
            || memory.pr == 0
            || memory.head.is_empty()
            || archived.is_some_and(|(pr, _)| pr != memory.pr)
        {
            return Err("approved-delivery-queue-unread".into());
        }
        let armed_at = memory
            .enabled_at
            .as_deref()
            .and_then(|stamp| stamp.parse().ok())
            .ok_or("approved-delivery-queue-unread")?;
        if admitted_at > armed_at {
            return Err("approved-delivery-admitted-after-arm".into());
        }
        Ok(Self {
            pull: state::BoxDelivery {
                repo: repo.to_owned(),
                pr: memory.pr,
            },
            source: DeliverySource::Shared {
                armed_at,
                head: memory.head,
                recorded_merge: archived.map(|(_, at)| at),
            },
        })
    }

    pub(crate) fn require_candidate(
        &self,
        repo: &str,
        pr: u64,
    ) -> std::result::Result<(), &'static str> {
        if self.pull.pr == pr && self.pull.repo.eq_ignore_ascii_case(repo) {
            Ok(())
        } else {
            Err("approved-delivery-candidate-mismatch")
        }
    }

    pub(crate) fn confirm_merge(&self, pull: &Pull) -> std::result::Result<(), &'static str> {
        let unread = "approved-delivery-merge-unread";
        let merged = match &pull.merged_at {
            Nullable::Present(at) => at.parse::<Timestamp>().ok(),
            Nullable::Absent | Nullable::Null => None,
        }
        .ok_or(unread)?;
        if pull.number != self.pull.pr || pull.state != "closed" {
            return Err(unread);
        }
        let matches = match &self.source {
            DeliverySource::Shared {
                armed_at,
                head,
                recorded_merge,
            } => {
                pull.head.sha == *head
                    && matches!(&pull.head.repo, Nullable::Present(head) if head.full_name.eq_ignore_ascii_case(&self.pull.repo))
                    && merged >= *armed_at
                    && recorded_merge.is_none_or(|saved| saved == merged)
            }
            DeliverySource::ArchivedMicro { closed_out_at } => merged <= *closed_out_at,
        };
        matches.then_some(()).ok_or(unread)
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
    numbered_lines(lines.take_while(|l| !l.starts_with('#')))
}

fn item_evidence_lines(body: &str, item: &str) -> Evidence {
    let mut lines = body.lines().map(str::trim_end).peekable();
    if !lines.any(|line| line == HEADING) {
        return Evidence::Absent;
    }
    let mut section = std::iter::from_fn(|| {
        lines.next_if(|line| !line.starts_with("# ") && !line.starts_with("## "))
    })
    .peekable();
    let heading = format!("### {item}");
    let evidence = if section.any(|line| line == heading) {
        let evidence = numbered_lines(std::iter::from_fn(|| {
            section.next_if(|line| !line.starts_with('#'))
        }));
        if section.any(|line| line == heading) {
            return Evidence::Invalid;
        }
        evidence
    } else {
        Evidence::Absent
    };
    if lines.any(|line| line == HEADING) {
        return Evidence::Invalid;
    }
    evidence
}

fn numbered_lines<'a>(lines: impl Iterator<Item = &'a str>) -> Evidence {
    let mut found = BTreeMap::new();
    for line in lines {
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
pub fn complete_reading(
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
    let approval_file = match approved_checklist(settings, item).and_then(|current| {
        if current.as_ref() != approval {
            return Err("approved-triage-checklist-changed".to_owned());
        }
        approval.map(|scope| scope.write(&run)).transpose()
    }) {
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
    let delivery = match approval
        .as_ref()
        .map(|scope| scope.landing(settings, item))
        .transpose()
    {
        Ok(delivery) => delivery,
        Err(cause) => return unsettled(&format!("boxes-unticked cause={cause}")),
    };
    let recorded = match &delivery {
        Some(ApprovedLanding::Recorded(delivery)) => {
            if let Err(cause) = delivery.require_candidate(merged.repo, merged.pr) {
                return unsettled(&format!("boxes-unticked cause={cause}"));
            }
            Some(delivery)
        }
        Some(ApprovedLanding::Standalone) | None => None,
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
    if let Some(delivery) = recorded
        && let Err(cause) = delivery.confirm_merge(&pull)
    {
        return unsettled(&format!("boxes-unticked cause={cause}"));
    }
    let Nullable::Present(merged_at) = &pull.merged_at else {
        return unsettled("boxes-unticked cause=pr-unmerged");
    };
    let body = match &pull.body {
        Nullable::Present(body) => body.as_str(),
        Nullable::Absent | Nullable::Null => "",
    };
    let shared =
        recorded.is_some_and(|delivery| matches!(delivery.source, DeliverySource::Shared { .. }));
    let evidence = if shared {
        item_evidence_lines(body, item)
    } else {
        evidence_lines(body)
    };
    if shared {
        match evidence {
            Evidence::Absent => {
                return unsettled("boxes-unticked cause=approved-triage-proof-missing");
            }
            Evidence::Invalid => {
                return unsettled("boxes-unticked cause=approved-triage-proof-ambiguous");
            }
            Evidence::Lines(_) => {}
        }
    }
    let (word, lines) = match evidence {
        Evidence::Absent => ("evidence-absent", BTreeMap::new()),
        Evidence::Invalid => ("evidence-invalid", BTreeMap::new()),
        Evidence::Lines(lines) => ("evidence-partial", lines),
    };
    if let Some(approval) = &approval {
        if !approval.repo.eq_ignore_ascii_case(merged.repo)
            || !approval.evidence_bound(body, shared)
        {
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
        reason = "writes only private close fixtures"
    )]
    fn close_uses_the_admitted_mirrors_own_numbered_proof() {
        use serde_json::json;
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let linear = root.join("linear");
        let gh = root.join("gh");
        for (path, body) in [
            (
                &linear,
                r#"case "$1 $2" in
  'issues get') printf '%s\n' '{"description":"Approved check"}' ;;
  'done-when parse') printf '%s\n' '{"description":"","ticked":0,"errors":[],"boxes":[],"unmet_branch_boxes":[1],"missing_evidence_boxes":[],"outside_boxes":[]}' ;;
  'issues complete')
    item=$3
    shift 3
    while [ "$#" -gt 0 ]; do
      if [ "$1" = --evidence-file ]; then
        printf '%s\n' "$item" > "$root/write"
        cat "$2" >> "$root/write"
        exit
      fi
      shift
    done
    exit 2 ;;
  'graphql --query') printf '%s\n' '{"issue":{"description":"Ordinary check","state":{"name":"In Progress","type":"started"}}}' ;;
  *) exit 2 ;;
esac"#,
            ),
            (&gh, r#"cat "$root/pull""#),
        ] {
            fs::write(path, format!("#!/bin/sh\nroot=${{0%/*}}\n{body}\n")).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let settings = crate::settings::load(
            &agent_runtime::settings::Roots {
                project: root.clone(),
                common: root.clone(),
            },
            &[(
                crate::settings::TRACKER_CLI_KEY.into(),
                linear.into_os_string(),
            )],
            &crate::settings::Flags {
                state_dir: Some(root.clone()),
                private_env: false,
            },
        )
        .unwrap();
        let digest = "a".repeat(64);
        let binding = json!({
            "uuid": "mirror-uuid", "ask": "ask-id", "answer": "answer-id", "digest": digest
        });
        let approval = json!({"KEN-2": {
            "phase": "verified", "uuid": "mirror-uuid", "launch": {
                "kind": "approved", "ask": "ask-id", "answer": "answer-id",
                "body": "Approved check", "repo": "owner/repo", "number": 31,
                "verification": {"actor": "fleet-app", "kind": "bot", "digest": digest}
            }
        }});
        let carrier = json!({
            "item": "KEN-1", "tracker": "linear", "repo": "owner/repo", "status": "running",
            "carried": [{
                "item": "KEN-2", "tracker": "linear", "repo": "owner/repo",
                "at": "2026-10-01T10:00:00Z"
            }]
        });
        let mut done_carrier = carrier.clone();
        done_carrier["status"] = json!("done");
        done_carrier["cycle"] = json!({
            "repo": "owner/repo", "pr": 7, "stamps": {"merged": "2026-10-01T12:00:00Z"}
        });
        let live = state::item_path(&root, "KEN-1");
        let kept = root.join("tmp/cycle-state/workflow-state-pr-7.json");
        let micro = state::item_path(&root, "KEN-2");
        for path in [&live, &kept, &micro] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
        }
        let queue_state = json!({
            "issue_id": "KEN-1",
            "queue_watch": {"pr": 7, "head": "source", "enabled_at": "2026-10-01T11:00:00Z",
                "was_queued": true, "was_in_queue": true}
        });
        let mut different_item = queue_state.clone();
        different_item["issue_id"] = json!("KEN-4");
        let micro_state = json!({
            "issue_id": "KEN-2", "tier": "micro", "branch": "ken-2", "worktree": root
        });
        fs::write(
            crate::archive::close_out_receipt(&micro),
            json!({
                "closed_out_at": "2026-10-01T13:00:00Z",
                "close_out_delivery": {"repo": "owner/repo", "pr": 9}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            root.join("tmp/cycle-state/workflow-state-pr-9.json"),
            micro_state.to_string(),
        )
        .unwrap();
        let write = root.join("write");
        for (item, pr, lane, record, block, refusal, evidence) in [
            (
                "KEN-2",
                8,
                &carrier,
                Some((&live, &queue_state)),
                "### KEN-2\n1: mirror proof",
                Some("approved-delivery-candidate-mismatch"),
                None,
            ),
            (
                "KEN-2",
                7,
                &done_carrier,
                None,
                "### KEN-2\n1: mirror proof",
                Some("approved-delivery-record-missing"),
                None,
            ),
            (
                "KEN-2",
                7,
                &carrier,
                Some((&live, &queue_state)),
                "### KEN-2\n1: mirror proof\n1: different proof",
                Some("approved-triage-proof-ambiguous"),
                None,
            ),
            (
                "KEN-2",
                7,
                &carrier,
                Some((&live, &queue_state)),
                "### KEN-1\n1: more carrier proof",
                Some("approved-triage-proof-missing"),
                None,
            ),
            (
                "KEN-2",
                7,
                &carrier,
                Some((&live, &queue_state)),
                "### KEN-2\n1: mirror proof",
                None,
                Some("mirror proof"),
            ),
            (
                "KEN-2",
                7,
                &done_carrier,
                Some((&kept, &queue_state)),
                "### KEN-2\n1: mirror proof",
                None,
                Some("mirror proof"),
            ),
            (
                "KEN-2",
                7,
                &done_carrier,
                Some((&kept, &different_item)),
                "### KEN-2\n1: mirror proof",
                Some("approved-delivery-record-item-mismatch"),
                None,
            ),
            (
                "KEN-2",
                9,
                &Value::Null,
                Some((&micro, &micro_state)),
                "",
                None,
                Some("carrier proof"),
            ),
            (
                "KEN-2",
                9,
                &Value::Null,
                None,
                "",
                None,
                Some("carrier proof"),
            ),
            (
                "KEN-2",
                8,
                &Value::Null,
                None,
                "",
                Some("approved-delivery-candidate-mismatch"),
                None,
            ),
            (
                "KEN-3",
                9,
                &Value::Null,
                None,
                "",
                None,
                Some("carrier proof"),
            ),
        ] {
            let lanes = if lane.is_null() {
                json!([])
            } else {
                json!([lane])
            };
            fs::write(
                state::item_path(&root, state::FLEET_KEY),
                json!({
                    "lanes": lanes, "triage_decisions": approval
                })
                .to_string(),
            )
            .unwrap();
            if let Some((path, state)) = record {
                fs::write(path, state.to_string()).unwrap();
            }
            fs::write(root.join("pull"), json!({
                "number": pr, "state": "closed", "title": "fix(KEN-2): mirror work",
                "body": format!("Closes KEN-2\nApproved Triage checklist: {binding}\n\n{HEADING}\n1: carrier proof\n{block}\n"),
                "merged_at": "2026-10-01T12:00:00Z", "merge_commit_sha": null,
                "author_association": "OWNER", "user": null,
                "head": {"sha": "source", "ref": "ken-2",
                    "repo": {"full_name": "owner/repo", "owner": {"login": "owner", "type": "User"}}},
                "base": {"sha": "before", "ref": "main"}
            }).to_string()).unwrap();
            let merged = Merged {
                repo: "owner/repo",
                pr,
                explicit: item == "KEN-2",
            };
            let actual = complete(&settings, &gh, item, &merged, Cause::LaneEnded, false);
            if let Some((path, _)) = record {
                fs::remove_file(path).unwrap();
            }
            if let Some(reason) = refusal {
                assert_eq!(
                    actual,
                    Completion::Unsettled {
                        note: format!("boxes-unticked cause={reason}"),
                        comment: None,
                        may_have_written: false,
                    }
                );
                assert!(!write.exists(), "{reason}");
            } else {
                assert!(matches!(actual, Completion::Settled(Some(_))), "{actual:?}");
                let wrote = fs::read_to_string(&write).unwrap();
                assert!(
                    wrote.starts_with(&format!("{item}\n1: {} (merged", evidence.unwrap())),
                    "{wrote}"
                );
                fs::remove_file(&write).unwrap();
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
        assert!(approval.evidence_bound(&bound, false));
        assert!(!approval.evidence_bound(numbered, false));
        assert!(
            !approval.evidence_bound(&bound.replace("owner-answer", "different-answer"), false)
        );
        assert!(!approval.evidence_bound(&bound.replace(&digest, &"b".repeat(64)), false));
        assert!(!approval.evidence_bound(&format!("{bound}\n{bound}"), false));
        let other = binding
            .to_string()
            .replace("approved-mirror", "other-mirror");
        let separate = format!("Approved Triage checklist: {other}\n{bound}");
        assert!(approval.evidence_bound(&separate, true));
        assert!(!approval.evidence_bound(&separate, false));
        assert!(!approval.evidence_bound(&format!("{separate}\n{bound}"), true));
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
