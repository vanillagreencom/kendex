//! `accept` reads the live recovery ref for a checkpointed round, makes the
//! round's close through `accept-result`, then posts the Completion Summary
//! the request names through the tracker CLI through the one runner, the
//! tracker duty's route, so the item carries one summary: the acceptance's
//! own, with the round's screenshots attached. With no `summary_comment`
//! recorded it lists the item's comments first: the newest headed
//! `## Completion Summary` is the acceptance's own after a crash between
//! its create and the record (no other writer posts one on an item that
//! has an acceptance), so it is recorded and updated in place; where the
//! list names none the acceptance creates the comment with one `--attach`
//! per attachment the request names, and updates that one in place by its
//! recorded id on every later acceptance. On Linear a
//! comment's attachments are the `![name](url)` links the CLI appended
//! under its body, which an update replaces whole, so the acceptance reads
//! them back from the mutation answer (or the found comment's listed body),
//! records them beside the id, and renders them under the summary in the
//! body file of every update. The tracker CLI appends each new screenshot
//! to that body. Before an attachment-bearing create or update, acceptance
//! records the submitted body and round. A later acceptance reads the
//! item's comments if that mutation has no confirmed result. The draft is
//! recorded beside the posted `summary_comment` by repeating the acceptance
//! request. A fix summary goes in its own comment, keyed by the round, and
//! leaves both the Completion Summary and its attachment draft alone. A list
//! or post that fails, or an id the store refused to record, is reported in
//! the reply and the acceptance stands: the comment is advisory to
//! `container-close`, never the close's condition. A failed list creates
//! nothing: whether a comment exists is then not known, and the next
//! acceptance asks again. An unchanged result (`no-change`) on an item
//! keyed `issue-N` completes through the GitHub issue instead, through the
//! one GitHub module: the summary file, the comparison, is posted on the
//! issue once, and the issue is then closed as completed; the post's and
//! the close's outcomes are in the reply and the acceptance stands.
use agent_runtime::record::{self, Locking};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::host;
use agent_runtime::intent::{EffectOp, Intent};
use agent_runtime::protocol::Outcome;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::artifact::{self, HostedNoChangeProof, HostedRoundRead, Identity};
use super::boxes::ApprovedChecklist;
use super::item::{AcceptResult, EndSource, ResultAccepted};
use super::{Applied, Report, Request, apply};
use crate::error::Result;
use crate::settings::Settings;
use crate::state::{
    self, Attachment, Kind, Lane, LaneStatus, PendingAttachments, StageKind, StageOutcome,
    SummaryComment,
};
use crate::verify::wire::{Issue as WireIssue, IssueComment, Nullable};
use crate::verify::{Answer as GhAnswer, Gh};
use crate::watch::hosted::{self, NoChangeRound};
use crate::watch::tracker::{WORKFLOW_ROLES, WorkflowRoles, dropped, finished};
use agent_runtime::journal::Env;

/// How long one tracker call may take.
const POST_TIMEOUT: Duration = Duration::from_secs(120);

/// The heading the item's one summary comment begins with: what the dev
/// workflow writes (`dev-implement.md` § Completion Summary) and what
/// `container-close` asks for where `has_summary` is false.
const SUMMARY_HEADING: &str = "## Completion Summary";
const FIX_SUMMARY_HEADING: &str = "## Fix Summary";

/// How the acceptance's summary post ended, in the reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "posted", rename_all = "kebab-case")]
pub enum SummaryPost {
    /// The item's first summary comment, created where the item's comment
    /// list named none, and recorded.
    Created { id: String, at: String },
    /// The item's comment, updated in place by its recorded id or by the
    /// id the list found, the stamp recorded.
    Updated { id: String, at: String },
    /// The tracker CLI refused, could not run, or answered no list or no
    /// comment id, or the update could not be prepared. An attempted upload
    /// may still have a draft receipt to reconcile.
    Failed { cause: String },
    /// The comment was posted and the store refused the id's record: the
    /// id is in this reply alone, and the next acceptance reads it back
    /// from the item's comment list.
    Unrecorded { id: String, cause: String },
}

pub(super) struct CheckpointVerified(());

/// Accept the round's result and post its summary. The reply is the
/// close's report, with `summary` where a file was named; every request
/// naming a file posts, a repeat of a closed stage included. An unchanged
/// result on a GitHub issue reads the issue's repository before the close
/// ([`completed_issue`]) and ends the issue after it ([`end_issue`]), with
/// `issue` in the reply.
pub fn accept(
    path: &Path,
    r: &AcceptResult,
    settings: &Settings,
    env: &Env,
    locking: Locking,
) -> Result<AcceptReply> {
    if let Some(EndSource::Hosted { hosted_no_change }) = &r.end {
        return hosted_no_change_acceptance(path, r, hosted_no_change, settings, env, locking)
            .map(AcceptReply::Hosted);
    }
    if r.outcome == StageOutcome::NoChange
        && r.run_dir.is_none()
        && let Some(item) = state::item_of(path).filter(|item| artifact::linear_id(item))
    {
        hold_hosted_no_change(path, settings, item)?;
    }
    let issue = completed_issue(path, r, settings)?;
    let mut applied = super::apply_request(
        path,
        &Request::AcceptResult(r.clone()),
        env,
        locking,
        None,
        &|| {},
        |doc| {
            let verified = if let Some(stage) = super::item::checkpoint_stage(path, doc, r)? {
                let base = stage
                    .checkpoint_base
                    .as_deref()
                    .expect("stage requires checkpoint");
                super::push::confirm_checkpoint(path, doc, settings, &r.round_id, base)?;
                Some(CheckpointVerified(()))
            } else {
                None
            };
            Ok(Report::AcceptResult(super::item::accept_result(
                path, doc, r, env, verified,
            )?))
        },
    )?;
    let Report::AcceptResult(accepted) = &mut applied.report else {
        return Ok(AcceptReply::Conventional(applied));
    };
    if let Some(issue) = &issue {
        end_issue(path, r, issue, accepted, env, locking);
        return Ok(AcceptReply::Conventional(applied));
    }
    let Some(file) = &r.summary_file else {
        return Ok(AcceptReply::Conventional(applied));
    };
    if r.outcome != StageOutcome::NoChange {
        let body = match std::fs::read_to_string(file) {
            Ok(body) => body,
            Err(error) => {
                accepted.summary = Some(SummaryPost::Failed {
                    cause: format!("summary-read: {}: {error}", file.display()),
                });
                return Ok(AcceptReply::Conventional(applied));
            }
        };
        let fix_heading = format!("{FIX_SUMMARY_HEADING} (round {})", r.round_id);
        if let Some(body) = fix_summary_body(accepted.kind, &fix_heading, &body) {
            let posted = state::item_of(path)
                .ok_or_else(|| "the path names no item".to_owned())
                .and_then(|item| {
                    post_fix_summary(
                        path,
                        &settings.reads.tracker_cli,
                        item,
                        locking,
                        &body,
                        &r.attachments,
                        &env.iso(),
                    )
                });
            accepted.summary = Some(posted.unwrap_or_else(|cause| SummaryPost::Failed { cause }));
            return Ok(AcceptReply::Conventional(applied));
        }
    }
    let recorded = accepted.summary_comment.as_deref().cloned();
    let pending = accepted.pending_summary_attachments.take();
    let posted = match state::item_of(path) {
        Some(item) => post(
            &settings.reads.tracker_cli,
            item,
            recorded,
            pending.as_deref(),
            file,
            r,
            |comment, draft| store_summary(path, r, accepted, comment, draft, env, locking),
        ),
        None => Err("the path names no item".to_owned()),
    };
    let summary = match posted {
        Err(cause) => SummaryPost::Failed { cause },
        Ok(posted) => record_comment(path, r, accepted, posted, env, locking),
    };
    accepted.summary = Some(summary);
    Ok(AcceptReply::Conventional(applied))
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum AcceptReply {
    Conventional(Applied),
    Hosted(HostedApplied),
}

#[derive(Debug, Serialize, Deserialize)]
pub struct HostedApplied {
    pub kind: Kind,
    pub report: HostedNoChangeReport,
}

/// The hosted record owner reads and changes its local stage. Only the
/// controller's route reads the fleet decision and records acceptance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case", deny_unknown_fields)]
pub enum HostedNoChangeRequest {
    Bind,
    Verify,
    Accept {
        proof: HostedNoChangeProof,
    },
    Complete {
        commit: String,
        evidence: BTreeMap<String, String>,
    },
    ReadOpenLocal {
        worktree: PathBuf,
    },
    InspectLocal {
        worktree: PathBuf,
    },
    CloseLocal {
        worktree: PathBuf,
        proof: HostedNoChangeProof,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum HostedNoChangeReport {
    RoundRead {
        delegation: HostedRoundRead,
    },
    Bound {
        delegation: HostedRoundRead,
    },
    Verified {
        proof: HostedNoChangeProof,
        body: String,
    },
    Inspected {
        proof: HostedNoChangeProof,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end: Option<u64>,
    },
    Closed {
        proof: HostedNoChangeProof,
        stage: Box<ResultAccepted>,
    },
    Accepted {
        completion: HostedCompletion,
        summary: SummaryPost,
    },
    Completed {
        completion: HostedCompletion,
        tracker: Value,
    },
}

/// The controller's confirmation of the stage the provider closed, returned
/// to the controller's tracker completion workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostedCompletion {
    issue: String,
    round_id: String,
    host: String,
    worktree: String,
    commit: String,
    start: u64,
    end: u64,
}

const HOSTED_NO_CHANGE: &str = "hosted_no_change";

/// The route the controller's fleet record owns for this launch attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct HostedOwner {
    host: String,
    worktree: String,
    repo: String,
    launch_attempt: String,
}

impl HostedOwner {
    fn read(lane: &Lane, intents: &[Intent]) -> Result<Self> {
        let missing = |field| hosted_refused("hosted-no-change-owner-unread", field);
        let host = hosted::host_of(lane);
        if host == "local" {
            return Err(missing("host"));
        }
        if lane.status != LaneStatus::Running {
            return Err(hosted_refused(
                "hosted-no-change-launch-inactive",
                &lane.item,
            ));
        }
        let launch_attempt = lane
            .launch_attempt()
            .filter(|attempt| !attempt.is_empty())
            .ok_or_else(|| missing("launch_attempt"))?;
        intents
            .iter()
            .find(|intent| intent.id == launch_attempt)
            .filter(|intent| {
                intent.outcome == Outcome::Confirmed
                    && lane.session_since.as_deref() == Some(&intent.created_at)
            })
            .ok_or_else(|| hosted_refused("hosted-no-change-launch-unread", launch_attempt))?;
        if !lane.mail_root_confirmed {
            return Err(hosted_refused(
                "hosted-no-change-root-unread",
                launch_attempt,
            ));
        }
        Ok(Self {
            host: host.to_owned(),
            worktree: hosted::mail_root(lane)
                .map_err(|cause| hosted_refused("hosted-no-change-root-unread", cause))?
                .to_owned(),
            repo: lane
                .repo
                .clone()
                .filter(|repo| !repo.is_empty())
                .ok_or_else(|| missing("repo"))?,
            launch_attempt: launch_attempt.to_owned(),
        })
    }
}

/// Controller-owned observation of the initial HEAD and, once confirmed,
/// the host's close. The approval remains in the separate fleet decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct HostedBinding {
    owner: HostedOwner,
    delegation: HostedRoundRead,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    approval: Option<ApprovalRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    closing: Option<HostedNoChangeProof>,
    confirmed: Option<HostedConfirmation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    retired_rounds: Vec<String>,
}

/// Identifies the existing approval even when a new answer approves the same body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ApprovalRef {
    uuid: String,
    ask: String,
    answer: String,
    repo: String,
    number: u64,
    verification: ApprovalVerification,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ApprovalVerification {
    actor: String,
    kind: CommentAuthorKind,
    digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum CommentAuthorKind {
    Bot,
    User,
}

impl ApprovalRef {
    fn read(approved: &ApprovedChecklist) -> Result<Self> {
        Ok(serde_json::from_value(serde_json::to_value(approved)?)?)
    }
}

impl HostedBinding {
    fn require_approval(&self, approved: &ApprovalRef) -> Result<()> {
        if self.approval.as_ref() != Some(approved) {
            return Err(hosted_refused(
                "hosted-no-change-scope-changed",
                &self.delegation.round_id,
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct HostedConfirmation {
    proof: HostedNoChangeProof,
    end: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    summary_id: Option<String>,
    summary: Option<SummaryPost>,
}

impl HostedConfirmation {
    fn completion(&self, owner: &HostedOwner) -> HostedCompletion {
        HostedCompletion {
            issue: self.proof.issue.clone(),
            round_id: self.proof.round_id.clone(),
            host: owner.host.clone(),
            worktree: owner.worktree.clone(),
            commit: self.proof.commit.clone(),
            start: self.proof.start,
            end: self.end,
        }
    }
}

fn hosted_refused(key: &'static str, cause: impl ToString) -> crate::error::Error {
    agent_runtime::Error::refused(key, &[("cause", &cause.to_string())]).into()
}

#[allow(
    clippy::disallowed_methods,
    reason = "use the item's recorded checkout to route a conventional Linear no-change request"
)]
fn hold_hosted_no_change(path: &Path, settings: &Settings, item: &str) -> Result<()> {
    let approved = super::boxes::approved_checklist(settings, item)
        .map_err(|cause| hosted_refused("hosted-no-change-authority-unread", cause))?;
    if approved.is_some()
        && crate::send::lane_record(settings, item)?
            .is_some_and(|lane| hosted::host_of(&lane) != "local")
    {
        return Err(hosted_refused("hosted-no-change-controller-required", item));
    }
    if let Some(snapshot) = state::load(path)?
        && let Some(worktree) = snapshot
            .doc
            .get("worktree")
            .and_then(Value::as_str)
            .map(Path::new)
        && artifact::triage_scope(worktree, item)?.is_some()
        && (approved.is_none() || artifact::hosted_checkout(worktree, item)?)
    {
        return Err(hosted_refused("hosted-no-change-controller-required", item));
    }
    Ok(())
}

fn hosted_no_change_acceptance(
    path: &Path,
    r: &AcceptResult,
    source: &HostedNoChangeRequest,
    settings: &Settings,
    env: &Env,
    locking: Locking,
) -> Result<HostedApplied> {
    let item = state::item_of(path)
        .filter(|item| artifact::linear_id(item))
        .ok_or_else(|| hosted_refused("hosted-no-change-item-invalid", path.display()))?;
    artifact::token(&r.round_id)?;
    if path != state::item_path(&settings.state_dir, item) {
        return Err(hosted_refused(
            "hosted-no-change-state-mismatch",
            path.display(),
        ));
    }
    if r.outcome != StageOutcome::NoChange
        || r.run_dir.is_some()
        || r.authorization.is_some()
        || r.summary_file.is_some()
        || r.summary_comment.is_some()
        || !r.attachments.is_empty()
    {
        return Err(hosted_refused("hosted-no-change-request-invalid", item));
    }
    let context = HostedAcceptance {
        path,
        item,
        r,
        settings,
        env,
        locking,
    };
    match source {
        HostedNoChangeRequest::Bind => context.bind(),
        HostedNoChangeRequest::Verify => context.controller(None),
        HostedNoChangeRequest::Accept { proof } => context.controller(Some(proof)),
        HostedNoChangeRequest::Complete { commit, evidence } => context.complete(commit, evidence),
        HostedNoChangeRequest::ReadOpenLocal { worktree } => {
            context.local(worktree, NoChangeRound::ReadOpen)
        }
        HostedNoChangeRequest::InspectLocal { worktree } => {
            context.local(worktree, NoChangeRound::Inspect)
        }
        HostedNoChangeRequest::CloseLocal { worktree, proof } => {
            context.local(worktree, NoChangeRound::Close(proof))
        }
    }
}

struct HostedAcceptance<'a> {
    path: &'a Path,
    item: &'a str,
    r: &'a AcceptResult,
    settings: &'a Settings,
    env: &'a Env,
    locking: Locking,
}

fn hosted_report(report: HostedNoChangeReport) -> HostedApplied {
    HostedApplied {
        kind: Kind::Item,
        report,
    }
}

impl HostedAcceptance<'_> {
    #[allow(
        clippy::disallowed_methods,
        reason = "read the hosted item's own workflow state for an inspection"
    )]
    fn local(&self, worktree: &Path, action: NoChangeRound<'_>) -> Result<HostedApplied> {
        // The provider checks checkout ownership under its own lock before
        // dispatching this operation with ORCH_STATE_DIR=<worktree>/tmp.
        if self.path != state::item_path(&worktree.join("tmp"), self.item) {
            return Err(hosted_refused("hosted-no-change-owner-mismatch", self.item));
        }
        let id = Identity {
            worktree: worktree.to_owned(),
            issue: self.item.to_owned(),
            round_id: self.r.round_id.clone(),
        };
        let current = || {
            state::load(self.path)?
                .ok_or_else(|| hosted_refused("hosted-no-change-state-missing", self.item))
        };
        let expected = match action {
            NoChangeRound::ReadOpen => {
                let delegation = artifact::hosted_open_round(self.path, &current()?.doc, &id)?;
                return Ok(hosted_report(HostedNoChangeReport::RoundRead {
                    delegation,
                }));
            }
            NoChangeRound::Inspect => {
                let (proof, end) =
                    artifact::hosted_no_change_proof(self.path, &current()?.doc, &id)?;
                return Ok(hosted_report(HostedNoChangeReport::Inspected {
                    proof,
                    end,
                }));
            }
            NoChangeRound::Close(expected) => expected,
        };
        let close = AcceptResult {
            end: None,
            ..self.r.clone()
        };
        let applied = super::apply_request(
            self.path,
            &Request::AcceptResult(close.clone()),
            self.env,
            self.locking,
            None,
            &|| {},
            |doc| {
                let (proof, _) = artifact::hosted_no_change_proof(self.path, doc, &id)?;
                if &proof != expected {
                    return Err(hosted_refused(
                        "hosted-no-change-proof-changed",
                        &id.round_id,
                    ));
                }
                let stage = super::item::accept_result(self.path, doc, &close, self.env, None)?;
                Ok(Report::AcceptResult(stage))
            },
        )?;
        let Report::AcceptResult(stage) = applied.report else {
            unreachable!("the hosted stage transition returns its close report");
        };
        Ok(hosted_report(HostedNoChangeReport::Closed {
            proof: expected.clone(),
            stage: Box::new(stage),
        }))
    }

    fn approval(&self) -> Result<ApprovedChecklist> {
        super::boxes::approved_checklist(self.settings, self.item)
            .map_err(|cause| hosted_refused("hosted-no-change-authority-unread", cause))?
            .ok_or_else(|| {
                hosted_refused(
                    "hosted-no-change-authority-unread",
                    "fleet approval missing",
                )
            })
    }

    fn approved_identity(&self, approved: &ApprovedChecklist) -> Result<()> {
        let live = artifact::no_change_item(self.settings, self.item, None)?;
        if live.uuid.as_deref() != Some(&approved.uuid) {
            return Err(hosted_refused(
                "hosted-no-change-identity-mismatch",
                "approved Triage UUID changed",
            ));
        }
        // The existing adapter verifies the mirror link and body digest.
        approved
            .description(self.settings, self.item)
            .map_err(|cause| hosted_refused("hosted-no-change-authority-unread", cause))?;
        Ok(())
    }

    fn fleet_path(&self) -> PathBuf {
        state::item_path(&self.settings.state_dir, state::FLEET_KEY)
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "read the acceptance binding and its owning launch intent from one controller snapshot"
    )]
    fn owner_and_binding(&self) -> Result<(HostedOwner, Option<HostedBinding>)> {
        let path = self.fleet_path();
        let missing_lane = || hosted_refused("hosted-no-change-lane-unread", self.item);
        let snapshot = state::load(&path)?.ok_or_else(missing_lane)?;
        let fleet = self.fleet(&path, &snapshot.doc)?;
        let lane = fleet
            .lanes
            .iter()
            .find(|lane| lane.item == self.item)
            .ok_or_else(missing_lane)?;
        let owner = HostedOwner::read(lane, &fleet.intents)?;
        let binding = record::field::<HostedBinding>(&path, &lane.extra, HOSTED_NO_CHANGE)?;
        Ok((owner, binding))
    }

    fn fleet(&self, path: &Path, doc: &record::Document) -> Result<state::FleetState> {
        state::FleetState::view_matching(path, doc, |intent| {
            intent.op == EffectOp::LaunchSession && intent.target == self.item
        })
    }

    fn require_owner(&self, expected: &HostedOwner, current: &HostedOwner) -> Result<()> {
        if expected.launch_attempt != current.launch_attempt {
            return Err(hosted_refused(
                "hosted-no-change-relaunch",
                &self.r.round_id,
            ));
        }
        if current != expected {
            return Err(hosted_refused("hosted-no-change-owner-changed", self.item));
        }
        Ok(())
    }

    fn require_attempt(&self, owner: &HostedOwner, round: &HostedRoundRead) -> Result<()> {
        if round.launch_attempt.as_deref() != Some(owner.launch_attempt.as_str()) {
            return Err(hosted_refused("hosted-no-change-relaunch", &round.round_id));
        }
        Ok(())
    }

    fn require_binding(&self, owner: &HostedOwner, binding: &HostedBinding) -> Result<()> {
        self.require_owner(&binding.owner, owner)?;
        self.require_attempt(owner, &binding.delegation)
    }

    /// The static provider creates the ASCII-lowercased item branch
    /// (`worktree issue_branch_name`). Use the controller's item key.
    fn lane_branch(&self) -> String {
        self.item.to_ascii_lowercase()
    }

    fn prove_remote_head(&self, owner: &HostedOwner, commit: &str) -> Result<()> {
        let gh = crate::watch::github::handle(Path::new("gh"));
        let repo = format!("repos/{}", owner.repo);
        let unread = |cause| hosted_refused("hosted-no-change-remote-unread", cause);
        let read = |suffix: &str| {
            gh.object::<Value>("hosted-no-change", &format!("{repo}{suffix}"))
                .map_err(|error| unread(error.to_string()))
        };
        // Pin the default branch with Get a repository and Get a branch:
        // https://docs.github.com/en/rest/repos/repos#get-a-repository
        // https://docs.github.com/en/rest/branches/branches#get-a-branch
        let repository = read("")?.ok_or_else(|| unread(repo.clone()))?;
        let default = repository["default_branch"]
            .as_str()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| unread("default_branch absent".to_owned()))?;
        let branch_tip = |branch: &str| {
            read(&format!("/branches/{}", crate::verify::segment(branch)))?
                .map(|value| {
                    value["commit"]["sha"]
                        .as_str()
                        .filter(|sha| artifact::sha(sha))
                        .map(str::to_owned)
                        .ok_or_else(|| unread(format!("branch={branch} commit.sha absent")))
                })
                .transpose()
        };
        let tip = branch_tip(default)?.ok_or_else(|| unread(format!("branch={default} absent")))?;
        if tip == commit {
            return Ok(());
        }
        // Compare two commits orders base..head. A head ahead of the
        // proposed base proves the default tip contains the delegated commit.
        // https://docs.github.com/en/rest/commits/commits#compare-two-commits
        if let Some(comparison) = read(&format!("/compare/{commit}...{tip}"))? {
            match comparison["status"].as_str() {
                Some("ahead" | "identical") => return Ok(()),
                Some("behind" | "diverged") => {}
                _ => return Err(unread("compare status absent or unknown".to_owned())),
            }
        }
        if branch_tip(&self.lane_branch())?.as_deref() == Some(commit) {
            return Ok(());
        }
        Err(hosted_refused("hosted-no-change-head-unpublished", commit))
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the controller's hosted delegation and confirmation update the existing fleet lane under revision check"
    )]
    fn store_binding(
        &self,
        owner: &HostedOwner,
        update: impl Fn(Option<HostedBinding>) -> Result<HostedBinding>,
    ) -> Result<HostedBinding> {
        let path = self.fleet_path();
        let attempt = || {
            agent_runtime::journal::commit(&path, self.locking, &|| {}, |doc| {
                let fleet = self.fleet(&path, doc)?;
                let (index, lane) = fleet
                    .lanes
                    .iter()
                    .enumerate()
                    .find(|(_, lane)| lane.item == self.item)
                    .ok_or_else(|| hosted_refused("hosted-no-change-lane-unread", self.item))?;
                let current = HostedOwner::read(lane, &fleet.intents)?;
                self.require_owner(owner, &current)?;
                let row = super::lane_doc_mut(&path, doc, index)?;
                let previous = record::field::<HostedBinding>(&path, row, HOSTED_NO_CHANGE)?;
                let binding = update(previous)?;
                record::set(row, HOSTED_NO_CHANGE, serde_json::to_value(&binding)?);
                Ok(binding)
            })
        };
        record::reread(attempt, crate::error::Error::key)
    }

    fn provider(
        &self,
        owner: &HostedOwner,
        action: NoChangeRound<'_>,
    ) -> Result<HostedNoChangeReport> {
        hosted::no_change_round(
            &owner.host,
            &owner.repo,
            self.item,
            &owner.worktree,
            &self.r.round_id,
            action,
        )
    }

    fn inspect_delegation(
        &self,
        owner: &HostedOwner,
        binding: &HostedBinding,
        approved: &ApprovedChecklist,
    ) -> Result<(HostedNoChangeProof, Option<u64>)> {
        let round = &self.r.round_id;
        self.require_binding(owner, binding)?;
        binding.require_approval(&ApprovalRef::read(approved)?)?;
        let (proof, end) = self.read_stage(owner)?;
        if !proof.matches_delegation(&binding.delegation) {
            return Err(hosted_refused(
                "hosted-no-change-delegation-mismatch",
                round,
            ));
        }
        if proof.branch != self.lane_branch() {
            return Err(hosted_refused(
                "hosted-no-change-branch-mismatch",
                &proof.branch,
            ));
        }
        if proof.sandbox != binding.delegation.sandbox {
            let key = if proof.sandbox.is_none() {
                "hosted-no-change-retention-unread"
            } else {
                "hosted-no-change-sandbox-changed"
            };
            return Err(hosted_refused(key, round));
        }
        if binding
            .closing
            .as_ref()
            .is_some_and(|expected| *expected != proof)
            || binding
                .confirmed
                .as_ref()
                .is_some_and(|known| known.proof != proof || Some(known.end) != end)
        {
            return Err(hosted_refused("hosted-no-change-proof-changed", round));
        }
        self.approved_identity(approved)?;
        artifact::quote_no_change(self.item, &approved.body, &proof.clause)?;
        Ok((proof, end))
    }

    fn read_stage(&self, owner: &HostedOwner) -> Result<(HostedNoChangeProof, Option<u64>)> {
        match self.provider(owner, NoChangeRound::Inspect)? {
            HostedNoChangeReport::Inspected { proof, end } => Ok((proof, end)),
            _ => Err(hosted_refused(
                "hosted-no-change-inspection-unconfirmed",
                &self.r.round_id,
            )),
        }
    }

    fn bind(&self) -> Result<HostedApplied> {
        let (owner, binding) = self.owner_and_binding()?;
        let approved = self.approval()?;
        let approval = ApprovalRef::read(&approved)?;
        self.approved_identity(&approved)?;
        if let Some(binding) = binding
            .as_ref()
            .filter(|binding| binding.delegation.round_id == self.r.round_id)
        {
            self.require_binding(&owner, binding)?;
            binding.require_approval(&approval)?;
            return Ok(hosted_report(HostedNoChangeReport::Bound {
                delegation: binding.delegation.clone(),
            }));
        }
        if binding
            .as_ref()
            .is_some_and(|previous| previous.retired_rounds.contains(&self.r.round_id))
        {
            return Err(hosted_refused(
                "hosted-no-change-delegation-stale",
                &self.r.round_id,
            ));
        }
        if !approval.repo.eq_ignore_ascii_case(&owner.repo) {
            return Err(hosted_refused(
                "hosted-no-change-identity-mismatch",
                &owner.repo,
            ));
        }
        let HostedNoChangeReport::RoundRead { delegation } =
            self.provider(&owner, NoChangeRound::ReadOpen)?
        else {
            return Err(hosted_refused(
                "hosted-no-change-delegation-unread",
                &self.r.round_id,
            ));
        };
        if delegation.issue != self.item
            || delegation.round_id != self.r.round_id
            || !artifact::sha(&delegation.commit)
            || delegation.sandbox.is_none()
        {
            return Err(hosted_refused(
                "hosted-no-change-identity-mismatch",
                &self.r.round_id,
            ));
        }
        self.require_attempt(&owner, &delegation)?;
        self.prove_remote_head(&owner, &delegation.commit)?;
        if ApprovalRef::read(&self.approval()?)? != approval {
            return Err(hosted_refused(
                "hosted-no-change-scope-changed",
                &self.r.round_id,
            ));
        }
        let binding = self.store_binding(&owner, |previous| {
            if let Some(previous) = previous
                .as_ref()
                .filter(|record| record.delegation.round_id == self.r.round_id)
            {
                if previous.owner != owner || previous.delegation != delegation {
                    return Err(hosted_refused(
                        "hosted-no-change-delegation-changed",
                        &self.r.round_id,
                    ));
                }
                previous.require_approval(&approval)?;
                return Ok(previous.clone());
            }
            if previous != binding {
                return Err(hosted_refused(
                    "hosted-no-change-delegation-changed",
                    &self.r.round_id,
                ));
            }
            let mut retired_rounds = Vec::new();
            if let Some(previous) = previous {
                if previous.owner.launch_attempt == owner.launch_attempt
                    && delegation.start < previous.delegation.start
                {
                    return Err(hosted_refused(
                        "hosted-no-change-delegation-stale",
                        &self.r.round_id,
                    ));
                }
                retired_rounds = previous.retired_rounds;
                retired_rounds.push(previous.delegation.round_id);
            }
            Ok(HostedBinding {
                owner: owner.clone(),
                delegation: delegation.clone(),
                approval: Some(approval.clone()),
                closing: None,
                confirmed: None,
                retired_rounds,
            })
        })?;
        Ok(hosted_report(HostedNoChangeReport::Bound {
            delegation: binding.delegation,
        }))
    }

    fn controller(&self, expected: Option<&HostedNoChangeProof>) -> Result<HostedApplied> {
        let round = &self.r.round_id;
        let (owner, binding) = self.owner_and_binding()?;
        let approved = self.approval()?;
        let binding = binding
            .filter(|binding| binding.delegation.round_id == *round)
            .ok_or_else(|| hosted_refused("hosted-no-change-delegation-unread", round))?;
        let (proof, end) = self.inspect_delegation(&owner, &binding, &approved)?;
        let Some(expected) = expected else {
            return Ok(hosted_report(HostedNoChangeReport::Verified {
                proof,
                body: approved.body,
            }));
        };
        if expected != &proof {
            return Err(hosted_refused("hosted-no-change-proof-changed", round));
        }
        self.update_bound(&binding, |binding| {
            if binding.closing.get_or_insert_with(|| proof.clone()) != &proof {
                return Err(hosted_refused("hosted-no-change-proof-changed", round));
            }
            Ok(())
        })?;
        // After a lost reply, the read of the closed stage is the receipt.
        // A fresh compare-and-close must be followed by that same read.
        let end = match end {
            Some(end) => end,
            None => {
                let reported_end = self.close_stage(&owner, &proof)?;
                let (readback, end) = self.read_stage(&owner)?;
                if readback != proof || end != Some(reported_end) {
                    return Err(hosted_refused("hosted-no-change-close-unconfirmed", round));
                }
                reported_end
            }
        };
        if end < proof.start {
            return Err(hosted_refused("hosted-no-change-close-unconfirmed", round));
        }
        let approval = ApprovalRef::read(&self.approval()?)?;
        binding.require_approval(&approval)?;
        let confirmed = self.save_confirmation(&binding, &proof, end, None)?;
        let completion = confirmed.completion(&owner);
        let summary = match &confirmed.summary {
            Some(summary) => {
                self.require_summary(&approval.verification, &proof.summary, summary)?;
                summary.clone()
            }
            None => {
                let posted = self.post_summary(&binding, &approval.verification, &confirmed);
                if matches!(
                    posted,
                    SummaryPost::Created { .. } | SummaryPost::Updated { .. }
                ) {
                    self.save_confirmation(&binding, &proof, end, Some(&posted))?;
                }
                posted
            }
        };
        Ok(hosted_report(HostedNoChangeReport::Accepted {
            completion,
            summary,
        }))
    }

    fn close_stage(&self, owner: &HostedOwner, proof: &HostedNoChangeProof) -> Result<u64> {
        let round = &self.r.round_id;
        let HostedNoChangeReport::Closed {
            proof: closed,
            stage,
        } = self.provider(owner, NoChangeRound::Close(proof))?
        else {
            return Err(hosted_refused("hosted-no-change-close-unconfirmed", round));
        };
        if &closed != proof
            || stage.round_id != *round
            || stage.start != proof.start
            || stage.outcome != Some(StageOutcome::NoChange)
            || !matches!(stage.kind, StageKind::Dev | StageKind::Implement)
            || stage.run_dir.is_some()
            || stage.authorization.is_some()
        {
            return Err(hosted_refused("hosted-no-change-close-unconfirmed", round));
        }
        Ok(stage.end)
    }

    fn update_bound(
        &self,
        expected: &HostedBinding,
        update: impl Fn(&mut HostedBinding) -> Result<()>,
    ) -> Result<HostedBinding> {
        self.store_binding(&expected.owner, |previous| {
            let mut binding = previous
                .filter(|binding| {
                    binding.owner == expected.owner
                        && binding.delegation == expected.delegation
                        && binding.approval == expected.approval
                })
                .ok_or_else(|| {
                    hosted_refused("hosted-no-change-delegation-changed", &self.r.round_id)
                })?;
            update(&mut binding)?;
            Ok(binding)
        })
    }

    fn save_confirmation(
        &self,
        expected: &HostedBinding,
        proof: &HostedNoChangeProof,
        end: u64,
        summary: Option<&SummaryPost>,
    ) -> Result<HostedConfirmation> {
        let current = self.update_bound(expected, |binding| {
            if binding.closing.as_ref() != Some(proof) {
                return Err(hosted_refused(
                    "hosted-no-change-proof-changed",
                    &self.r.round_id,
                ));
            }
            let confirmation = binding.confirmed.get_or_insert_with(|| HostedConfirmation {
                proof: proof.clone(),
                end,
                summary_id: None,
                summary: None,
            });
            if confirmation.proof != *proof || confirmation.end != end {
                return Err(hosted_refused(
                    "hosted-no-change-confirmation-changed",
                    &self.r.round_id,
                ));
            }
            if let Some(summary) = summary {
                if confirmation
                    .summary
                    .as_ref()
                    .is_some_and(|current| current != summary)
                {
                    return Err(hosted_refused(
                        "hosted-no-change-summary-changed",
                        &self.r.round_id,
                    ));
                }
                confirmation.summary = Some(summary.clone());
            }
            Ok(())
        })?;
        Ok(current.confirmed.expect("stored confirmation"))
    }

    fn complete(&self, commit: &str, evidence: &BTreeMap<String, String>) -> Result<HostedApplied> {
        let (owner, binding) = self.owner_and_binding()?;
        let binding = binding
            .filter(|binding| binding.delegation.round_id == self.r.round_id)
            .ok_or_else(|| {
                hosted_refused("hosted-no-change-confirmation-required", &self.r.round_id)
            })?;
        self.require_binding(&owner, &binding)?;
        let confirmed = binding
            .confirmed
            .as_ref()
            .filter(|confirmed| confirmed.proof.commit == commit)
            .ok_or_else(|| {
                hosted_refused("hosted-no-change-confirmation-required", &self.r.round_id)
            })?;
        let approved = self.approval()?;
        self.inspect_delegation(&owner, &binding, &approved)?;
        let summary = confirmed.summary.as_ref().ok_or_else(|| {
            hosted_refused("hosted-no-change-summary-unconfirmed", &self.r.round_id)
        })?;
        let summarized = self.require_summary(
            &ApprovalRef::read(&approved)?.verification,
            &confirmed.proof.summary,
            summary,
        )?;
        let approved = self.approval()?;
        binding.require_approval(&ApprovalRef::read(&approved)?)?;
        if self.owner_and_binding()? != (owner.clone(), Some(binding.clone())) {
            return Err(hosted_refused(
                "hosted-no-change-confirmation-changed",
                &self.r.round_id,
            ));
        }
        let tracker = self
            .complete_tracker(&approved, evidence, &summarized)
            .map_err(|cause| hosted_refused("hosted-no-change-tracker-unconfirmed", cause))?;
        Ok(hosted_report(HostedNoChangeReport::Completed {
            completion: confirmed.completion(&owner),
            tracker,
        }))
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the controller writes its own private Linear inputs for the confirmed result"
    )]
    fn complete_tracker(
        &self,
        approved: &ApprovedChecklist,
        evidence: &BTreeMap<String, String>,
        summary_id: &str,
    ) -> std::result::Result<Value, String> {
        let scratch = tempfile::TempDir::new_in(&self.settings.state_dir)
            .map_err(|error| error.to_string())?;
        let approval = scratch.path().join("approval.json");
        let payload = serde_json::to_vec(approved).map_err(|error| error.to_string())?;
        std::fs::write(&approval, payload).map_err(|error| error.to_string())?;
        let approval = approval.display().to_string();
        let mut args = vec![
            "issues",
            "complete",
            self.item,
            "--approved-triage-file",
            &approval,
        ];
        let boxes;
        let file;
        if !evidence.is_empty() {
            if evidence.iter().any(|(number, text)| {
                number.parse::<u64>().ok().is_none_or(|number_value| {
                    number_value == 0 || number_value.to_string() != *number
                }) || text.trim().is_empty()
                    || text.contains(['\n', '\r'])
            }) {
                return Err("invalid numbered evidence".to_owned());
            }
            let path = scratch.path().join("evidence");
            let lines: String = evidence
                .iter()
                .map(|(number, text)| {
                    format!("{number}: {text} (Completion Summary {summary_id})\n")
                })
                .collect();
            std::fs::write(&path, lines).map_err(|error| error.to_string())?;
            boxes = evidence
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(",");
            file = path.display().to_string();
            args.extend(["--done-when-met", &boxes, "--evidence-file", &file]);
        }
        let out = mutate_tracker(&self.settings.reads.tracker_cli, &args)?;
        if !out.status.success() {
            return Err(host::stderr_text(&out));
        }
        let reply: Value =
            serde_json::from_slice(&out.stdout).map_err(|error| error.to_string())?;
        if reply["success"] != true
            || reply["identifier"] != self.item
            || reply["action"] != "completed"
            || reply["state"].as_str().is_none_or(str::is_empty)
        {
            return Err("tracker completion reply did not identify the item and state".to_owned());
        }
        Ok(reply)
    }

    fn summary_comments(&self) -> std::result::Result<Vec<ListedComment>, String> {
        // The ordinary list lacks bot actor identity. Reuse the same
        // paginated safe read that verifies approved Triage comments.
        let operation = "hosted-summary-list";
        let out = call(
            &self.settings.reads.tracker_cli,
            operation,
            &["comments", "bulk-list", self.item, "--format=safe"],
        )?;
        let mut comments: BTreeMap<String, Vec<ListedComment>> =
            serde_json::from_slice(&out).map_err(|error| format!("{operation}: {error}"))?;
        comments
            .remove(self.item)
            .ok_or_else(|| format!("{operation}: no comment list for {}", self.item))
    }

    fn require_summary(
        &self,
        author: &ApprovalVerification,
        comparison: &str,
        summary: &SummaryPost,
    ) -> Result<String> {
        let unread = |cause| hosted_refused("hosted-no-change-summary-unconfirmed", cause);
        let id = summary
            .id()
            .ok_or_else(|| unread(self.r.round_id.clone()))?;
        let body = hosted_summary_body(comparison);
        if self
            .summary_comments()
            .map_err(unread)?
            .iter()
            .any(|comment| comment.id == id && comment.is_hosted_summary(author, &body))
        {
            Ok(id.to_owned())
        } else {
            Err(unread(id.to_owned()))
        }
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "reserve one UUID in the confirmed round before Linear creates the comment"
    )]
    fn reserve_summary_id(&self, expected: &HostedBinding) -> Result<String> {
        let fresh = agent_runtime::session::fresh_session_id()?;
        let binding = self.update_bound(expected, |binding| {
            let confirmed = binding.confirmed.as_mut().ok_or_else(|| {
                hosted_refused("hosted-no-change-confirmation-required", &self.r.round_id)
            })?;
            if confirmed.summary_id.is_none() {
                confirmed.summary_id = Some(
                    confirmed
                        .summary
                        .as_ref()
                        .and_then(SummaryPost::id)
                        .unwrap_or(&fresh)
                        .to_owned(),
                );
            }
            Ok(())
        })?;
        Ok(binding
            .confirmed
            .and_then(|saved| saved.summary_id)
            .expect("reserved summary id"))
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the controller writes the summary in its own temporary directory for posting"
    )]
    fn post_summary(
        &self,
        binding: &HostedBinding,
        author: &ApprovalVerification,
        confirmed: &HostedConfirmation,
    ) -> SummaryPost {
        let post = || {
            let body = hosted_summary_body(&confirmed.proof.summary);
            let matches = |comment: &ListedComment| comment.is_hosted_summary(author, &body);
            let live = self.summary_comments()?;
            if let Some(comment) = live
                .iter()
                .filter(|comment| {
                    confirmed
                        .summary_id
                        .as_ref()
                        .is_none_or(|id| *id == comment.id)
                        && matches(comment)
                })
                .max_by(|a, b| a.created_at.cmp(&b.created_at))
            {
                return Ok(SummaryPost::Created {
                    id: comment.id.clone(),
                    at: comment.created_at.clone(),
                });
            }
            let id = self
                .reserve_summary_id(binding)
                .map_err(|error| error.to_string())?;
            if live.iter().any(|comment| comment.id == id) {
                return Err(format!("hosted-summary-readback: {id}"));
            }
            let dir = tempfile::TempDir::new_in(&self.settings.state_dir)
                .map_err(|error| error.to_string())?;
            let file = dir.path().join("summary.md");
            std::fs::write(&file, body.as_bytes()).map_err(|error| error.to_string())?;
            let file = file.display().to_string();
            // Linear CommentCreateInput.id accepts a caller-supplied UUID v4.
            // https://studio.apollographql.com/public/Linear-API/variant/current/schema/reference/inputs/CommentCreateInput
            // A lost response or concurrent retry reads the same entity.
            let posted = mutate(
                &self.settings.reads.tracker_cli,
                "hosted-summary-create",
                &[
                    "comments",
                    "create",
                    self.item,
                    "--body-file",
                    &file,
                    "--no-attribution",
                    "--id",
                    &id,
                ],
            );
            let live = self
                .summary_comments()?
                .into_iter()
                .find(|comment| comment.id == id && matches(comment))
                .ok_or_else(|| {
                    posted
                        .err()
                        .unwrap_or_else(|| format!("hosted-summary-readback: {id}"))
                })?;
            Ok(SummaryPost::Created {
                id: live.id,
                at: live.created_at,
            })
        };
        match post() {
            Ok(summary) => summary,
            Err(cause) => SummaryPost::Failed { cause },
        }
    }
}

fn hosted_summary_body(comparison: &str) -> std::borrow::Cow<'_, str> {
    if comparison.lines().next() == Some(SUMMARY_HEADING) {
        std::borrow::Cow::Borrowed(comparison)
    } else {
        std::borrow::Cow::Owned(format!("{SUMMARY_HEADING}\n\n{comparison}"))
    }
}

impl SummaryPost {
    fn id(&self) -> Option<&str> {
        match self {
            Self::Created { id, .. } | Self::Updated { id, .. } => Some(id),
            Self::Failed { .. } | Self::Unrecorded { .. } => None,
        }
    }
}

/// Record the comment `posted` earned as the item's `summary_comment`, by
/// the acceptance's own repeat of its request, and answer how the post
/// ended.
fn record_comment(
    path: &Path,
    r: &AcceptResult,
    accepted: &mut ResultAccepted,
    posted: Posted,
    env: &Env,
    locking: Locking,
) -> SummaryPost {
    let id = posted.id.clone();
    let comment = SummaryComment {
        id: id.clone(),
        at: env.iso(),
        attachments: posted.attachments.clone(),
        attachment_rounds: posted.attachment_rounds.clone(),
    };
    match store_summary(path, r, accepted, Some(comment), None, env, locking) {
        Ok(()) => posted.reply(env.iso()),
        Err(cause) => SummaryPost::Unrecorded { id, cause },
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "the acceptance's summary writes through `ops::apply`, repeating the closed request"
)]
fn store_summary(
    path: &Path,
    r: &AcceptResult,
    accepted: &mut ResultAccepted,
    comment: Option<SummaryComment>,
    draft: Option<PendingAttachments>,
    env: &Env,
    locking: Locking,
) -> std::result::Result<(), String> {
    let record = AcceptResult {
        summary_comment: comment.map(Box::new),
        pending_summary_attachments: draft.map(Box::new),
        ..r.clone()
    };
    // The close's report is the reply; the repeat lends it the
    // comment it recorded.
    match apply(path, &Request::AcceptResult(record), env, locking) {
        Ok(Applied {
            report: Report::AcceptResult(again),
            ..
        }) => {
            accepted.summary_comment = again.summary_comment;
            Ok(())
        }
        Ok(Applied { report, .. }) => Err(format!(
            "the record answered a {} report",
            report_name(&report)
        )),
        Err(e) => Err(format!("{}: {e}", e.key())),
    }
}

// --- An unchanged result on a GitHub issue ----------------------------------------

/// The number an item keyed `issue-N` names, a GitHub issue's; `None` for
/// every other key.
pub(super) fn issue_number(item: &str) -> Option<u64> {
    item.strip_prefix("issue-")
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse().ok())
}

/// The GitHub issue an unchanged result completes.
struct Issue {
    repo: String,
    number: u64,
}

/// How the acceptance ended the GitHub issue an unchanged result
/// completes, in the reply. The acceptance stands whichever it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "closed", rename_all = "kebab-case")]
pub enum IssueClose {
    /// GitHub answered the issue closed as completed.
    Completed { repo: String, number: u64 },
    /// gh exited non-zero: GitHub refused the close or gh could not reach
    /// it, in gh's words.
    Refused {
        repo: String,
        number: u64,
        cause: String,
    },
    /// The close's answer is unknown: gh was killed, did not start or
    /// answered outside GitHub's documented shape.
    Unconfirmed {
        repo: String,
        number: u64,
        cause: String,
    },
    /// The comparison is not on the issue, so no close was sent.
    Held {
        repo: String,
        number: u64,
        cause: String,
    },
}

/// The issue an unchanged result on an item keyed `issue-N` completes,
/// read before any write: `None` for every other acceptance. The item key
/// carries no repository (the item alphabet admits no `/`), so the issue's
/// repository is the item's lane's, as the close and the park read it
/// (`repo::of_lane`), where the fleet holds a lane record for the item: a
/// hosted lane's checkout is not on this host. With no lane record it is
/// the one repository identity of the item's recorded checkout. A
/// repository neither names is refused `repo-unresolved`, with nothing
/// written.
#[allow(
    clippy::disallowed_methods,
    reason = "the acceptance's one read of the item record for its recorded checkout, before the close"
)]
fn completed_issue(path: &Path, r: &AcceptResult, settings: &Settings) -> Result<Option<Issue>> {
    let Some((item, number)) = state::item_of(path).and_then(|i| Some((i, issue_number(i)?)))
    else {
        return Ok(None);
    };
    if r.outcome != StageOutcome::NoChange || r.run_dir.is_some() {
        return Ok(None);
    }
    let unresolved = |cause: &str| -> crate::error::Error {
        agent_runtime::Error::refused("repo-unresolved", &[("item", item), ("cause", cause)]).into()
    };
    let project = &settings.roots.project;
    if let Some(lane) = crate::send::lane_record(settings, item)? {
        let repo = crate::repo::of_lane(lane.repo.as_deref(), project)
            .map_err(|unread| unresolved(&unread.to_string()))?;
        return Ok(Some(Issue { repo, number }));
    }
    let worktree = state::load(path)?
        .and_then(|s| {
            s.doc
                .get("worktree")
                .and_then(Value::as_str)
                .filter(|w| !w.is_empty())
                .map(PathBuf::from)
        })
        .ok_or_else(|| unresolved("worktree-unrecorded"))?;
    let resolver = crate::repo::resolver(project);
    let repo =
        crate::repo::of(&resolver, &worktree).map_err(|unread| unresolved(&unread.to_string()))?;
    Ok(Some(Issue { repo, number }))
}

/// Post the comparison on the issue and close the issue as completed,
/// through the one GitHub module, after the close committed. The
/// comparison is the summary file the request names, posted once and
/// recorded as the item's `summary_comment`: a comment the item already
/// records is the comparison, and a repeat posts none. The issue is closed
/// only once the comparison is on it.
fn end_issue(
    path: &Path,
    r: &AcceptResult,
    issue: &Issue,
    accepted: &mut ResultAccepted,
    env: &Env,
    locking: Locking,
) {
    let gh = Gh::new(Path::new("gh")).tagged("accept");
    let held = |cause: &str| IssueClose::Held {
        repo: issue.repo.clone(),
        number: issue.number,
        cause: cause.to_owned(),
    };
    let on_issue = match (&accepted.summary_comment, &r.summary_file) {
        (Some(_), _) => true,
        (None, None) => {
            accepted.issue = Some(held("summary-unnamed"));
            return;
        }
        (None, Some(file)) => {
            let summary = match comment(&gh, issue, file) {
                Err(cause) => SummaryPost::Failed { cause },
                Ok(posted) => record_comment(path, r, accepted, posted, env, locking),
            };
            let posted = !matches!(summary, SummaryPost::Failed { .. });
            accepted.summary = Some(summary);
            posted
        }
    };
    accepted.issue = Some(if on_issue {
        close_issue(&gh, issue)
    } else {
        held("summary-unposted")
    });
}

/// The comparison as a comment on the issue (issues/comments, "Create an
/// issue comment"): the summary file's text as its body, the comment's id
/// as GitHub answered it, or the cause nothing is known by.
fn comment(gh: &Gh, issue: &Issue, file: &Path) -> std::result::Result<Posted, String> {
    let operation = "issue-comment";
    let body = std::fs::read_to_string(file)
        .map_err(|e| format!("{operation}: {}: {e}", file.display()))?;
    let payload = serde_json::to_vec(&serde_json::json!({ "body": body }))
        .map_err(|e| format!("{operation}: {e}"))?;
    let url = format!("repos/{}/issues/{}/comments", issue.repo, issue.number);
    match gh.run(
        operation,
        &["api", "--method", "POST", &url, "--input", "-"],
        Some(&payload),
    ) {
        Ok(GhAnswer::Printed { stdout, .. }) => serde_json::from_slice::<IssueComment>(&stdout)
            .map(|answer| Posted {
                id: answer.id.to_string(),
                attachments: Vec::new(),
                attachment_rounds: Vec::new(),
                sent: Sent::Created,
            })
            .map_err(|e| format!("{operation}: answer: {e}")),
        Ok(GhAnswer::Failed(failed)) => Err(format!("{operation}: {}", failed.detail())),
        Err(unrun) => Err(format!("{operation}: {}", unrun.detail())),
    }
}

/// The issue closed as completed (issues, "Update an issue"), judged by
/// the state GitHub answered.
fn close_issue(gh: &Gh, issue: &Issue) -> IssueClose {
    let operation = "issue-close";
    let url = format!("repos/{}/issues/{}", issue.repo, issue.number);
    let payload = br#"{"state":"closed","state_reason":"completed"}"#;
    let (repo, number) = (issue.repo.clone(), issue.number);
    let unconfirmed = |cause: String| IssueClose::Unconfirmed {
        repo: repo.clone(),
        number,
        cause: format!("{operation}: {cause}"),
    };
    match gh.run(
        operation,
        &["api", "--method", "PATCH", &url, "--input", "-"],
        Some(payload),
    ) {
        Ok(GhAnswer::Printed { stdout, .. }) => {
            match serde_json::from_slice::<WireIssue>(&stdout) {
                Ok(answer)
                    if answer.state == "closed"
                        && answer.state_reason == Nullable::Present("completed".to_owned()) =>
                {
                    IssueClose::Completed {
                        repo: repo.clone(),
                        number,
                    }
                }
                Ok(answer) => unconfirmed(format!("the answer reads state={}", answer.state)),
                Err(e) => unconfirmed(format!("answer: {e}")),
            }
        }
        Ok(GhAnswer::Failed(failed)) if failed.exit.is_some() => IssueClose::Refused {
            repo: repo.clone(),
            number,
            cause: format!("{operation}: {}", failed.detail()),
        },
        Ok(GhAnswer::Failed(failed)) => unconfirmed(failed.detail()),
        Err(unrun) => unconfirmed(unrun.detail()),
    }
}

/// The `op` word a report carries, for a cause naming one.
fn report_name(report: &Report) -> String {
    serde_json::to_value(report)
        .ok()
        .and_then(|v| v.get("op").and_then(|o| o.as_str()).map(str::to_owned))
        .unwrap_or_default()
}

/// A post's outcome: the comment the record names, the attachments its
/// body carries, and what was sent for it.
struct Posted {
    id: String,
    attachments: Vec<Attachment>,
    attachment_rounds: Vec<String>,
    sent: Sent,
}

/// What one post sent.
enum Sent {
    /// Created through the CLI where the list named none.
    Created,
    /// Updated in place, by the recorded id or the id the list found.
    Updated,
}

impl Posted {
    /// The reply's word, once the record took the comment at `at`.
    fn reply(self, at: String) -> SummaryPost {
        match self.sent {
            Sent::Created => SummaryPost::Created { id: self.id, at },
            Sent::Updated => SummaryPost::Updated { id: self.id, at },
        }
    }
}

fn fix_summary_body<'a>(
    kind: StageKind,
    heading: &str,
    body: &'a str,
) -> Option<std::borrow::Cow<'a, str>> {
    let body = body.trim();
    let first = body.lines().next();
    // dev-return check records the typed stage as an advisory write. The
    // workflow's round heading also identifies a fix when the stage stays Dev.
    if first == Some(heading) {
        return Some(std::borrow::Cow::Borrowed(body));
    }
    if first == Some(FIX_SUMMARY_HEADING) {
        let text = body[FIX_SUMMARY_HEADING.len()..].trim_start();
        return Some(std::borrow::Cow::Owned(format!("{heading}\n\n{text}")));
    }
    (kind == StageKind::Fix).then(|| std::borrow::Cow::Owned(format!("{heading}\n\n{body}")))
}

/// Each round creates its own comment. Serialize the read and create on the
/// lane, then read back the round heading and uploaded links on a retry.
#[allow(
    clippy::disallowed_methods,
    reason = "serialize fix comment creation, with its own scratch body for the tracker CLI"
)]
fn post_fix_summary(
    path: &Path,
    cli: &Path,
    item: &str,
    locking: Locking,
    body: &str,
    attachments: &[PathBuf],
    at: &str,
) -> std::result::Result<SummaryPost, String> {
    let heading = body.lines().next().expect("fix summary heading");
    let lock = path.with_extension("fix-summary");
    let post = || {
        let mut live = list_comments(cli, item)?
            .into_iter()
            .filter(|comment| comment.body.lines().next() == Some(heading));
        if let Some(comment) = live.next() {
            let (prefix, links) = attachment_suffix(&comment.body, Some(attachments.len()));
            if live.next().is_some()
                || comment.id.is_empty()
                || prefix != body.trim_end()
                || links.len() != attachments.len()
            {
                return Err(format!("fix-summary-reconcile: {item}: {heading}"));
            }
            return Ok(SummaryPost::Created {
                id: comment.id,
                at: comment.created_at,
            });
        }
        let operation = "fix-summary-create";
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let file = tempfile::NamedTempFile::new_in(parent)
            .map_err(|error| format!("{operation}: {}: {error}", parent.display()))?;
        std::fs::write(file.path(), body)
            .map_err(|error| format!("{operation}: {}: {error}", file.path().display()))?;
        let file_path = file.path().display().to_string();
        let args = ["comments", "create", item, "--body-file", &file_path];
        post_with_attachments(cli, operation, &args, attachments, Sent::Created)
            .map(|posted| posted.reply(at.to_owned()))
    };
    record::locked::<_, agent_runtime::Error>(&lock, locking, || Ok(post()))
        .map_err(|error| format!("fix-summary-lock: {item}: {error}"))?
}

/// One post through the tracker CLI: an update by the recorded id with its
/// recorded attachments, else by the id and links of the newest
/// summary-headed comment the item's list names, else a create. Either
/// mutation attaches each named new file. Returns the comment the CLI
/// confirms or the reason it could not be confirmed.
fn post(
    cli: &Path,
    item: &str,
    recorded: Option<SummaryComment>,
    pending: Option<&PendingAttachments>,
    file: &Path,
    r: &AcceptResult,
    mut store: impl FnMut(
        Option<SummaryComment>,
        Option<PendingAttachments>,
    ) -> std::result::Result<(), String>,
) -> std::result::Result<Posted, String> {
    let (comment, retry_create) = match (pending, recorded) {
        (Some(pending), previous) => {
            let comment = reconcile_attachments(cli, item, previous, pending)?;
            if let Some(found) = &comment {
                store(Some(found.clone()), None)?;
            }
            let retry_create = comment.is_none();
            (comment, retry_create)
        }
        (None, Some(comment)) => (Some(comment), false),
        (None, None) => (summary_of(cli, item)?, false),
    };
    let attachments: &[PathBuf] = if comment
        .as_ref()
        .is_some_and(|c| c.attachment_rounds.contains(&r.round_id))
    {
        &[]
    } else {
        &r.attachments
    };
    let (operation, action, target, sent, body) = match &comment {
        Some(current) => (
            "summary-update",
            "update",
            current.id.as_str(),
            Sent::Updated,
            update_body(file, &current.attachments)?,
        ),
        None => (
            "summary-create",
            "create",
            item,
            Sent::Created,
            file.to_path_buf(),
        ),
    };
    // If a previous create was absent on read, the new create supersedes
    // its draft even if this round brings no files.
    if !attachments.is_empty() || retry_create {
        let text = std::fs::read_to_string(&body)
            .map_err(|e| format!("{operation}: {}: {e}", body.display()))?;
        store(
            comment.clone(),
            Some(PendingAttachments {
                round: r.round_id.clone(),
                body: text.trim_end().to_owned(),
                count: attachments.len(),
            }),
        )?;
    }
    let body = body.display().to_string();
    let args = ["comments", action, target, "--body-file", &body];
    let mut posted = post_with_attachments(cli, operation, &args, attachments, sent)?;
    if let Some(mut previous) = comment {
        previous.attachments.append(&mut posted.attachments);
        posted.attachments = previous.attachments;
        posted.attachment_rounds = previous.attachment_rounds;
    }
    if !attachments.is_empty() {
        posted.attachment_rounds.push(r.round_id.clone());
    }
    Ok(posted)
}

/// The body of `comments update` is the summary file where the
/// comment carries no attachment, else a file written beside it with the
/// recorded links rendered under the summary, since the update replaces
/// the body whole. The CLI appends the requested new screenshots.
#[allow(
    clippy::disallowed_methods,
    reason = "the update's body file beside the summary file, the acceptance's own scratch, written whole before the one post that reads it and overwritten by the next update"
)]
fn update_body(file: &Path, kept: &[Attachment]) -> std::result::Result<PathBuf, String> {
    let operation = "summary-update";
    if kept.is_empty() {
        return Ok(file.to_path_buf());
    }
    let summary = std::fs::read_to_string(file)
        .map_err(|e| format!("{operation}: {}: {e}", file.display()))?;
    let mut text = summary.trim_end().to_owned();
    for link in kept {
        text.push_str("\n\n");
        text.push_str(&link.render());
    }
    text.push('\n');
    let path = file.with_extension("linear.md");
    std::fs::write(&path, text).map_err(|e| format!("{operation}: {}: {e}", path.display()))?;
    Ok(path)
}

/// The tracker CLI appends one link per uploaded path at the end of its
/// answer's body (`commands/comments.sh`). Read just those new links.
fn post_with_attachments(
    cli: &Path,
    operation: &'static str,
    args: &[&str],
    attachments: &[PathBuf],
    sent: Sent,
) -> std::result::Result<Posted, String> {
    let paths: Vec<_> = attachments
        .iter()
        .map(|path| path.to_string_lossy())
        .collect();
    let mut args = args.to_vec();
    for path in &paths {
        args.extend(["--attach", path]);
    }
    let answer = mutate(cli, operation, &args)?;
    let (_, uploaded) = attachment_suffix(&answer.body, Some(paths.len()));
    if uploaded.len() != paths.len() {
        return Err(format!(
            "{operation}: the answer is missing uploaded attachment links"
        ));
    }
    Ok(Posted {
        id: answer.id,
        attachments: uploaded,
        attachment_rounds: Vec::new(),
        sent,
    })
}

/// One comment mutation through the CLI: the comment it answered, by id,
/// with its body.
fn mutate(
    cli: &Path,
    operation: &'static str,
    args: &[&str],
) -> std::result::Result<AnswerComment, String> {
    let out = call(cli, operation, args)?;
    let answer: Answer =
        serde_json::from_slice(&out).map_err(|e| format!("{operation}: answer: {e}"))?;
    match answer.data.comment {
        Some(comment) if !comment.id.is_empty() => Ok(comment),
        _ => Err(format!("{operation}: the answer names no comment id")),
    }
}

/// The newest comment on the item whose body begins with the summary
/// heading, read through `comments list` in the CLI's safe shape (every
/// page, merged by the CLI); `None` where the list names none. A list that
/// fails is the cause: whether a comment exists is then not known.
fn summary_of(cli: &Path, item: &str) -> std::result::Result<Option<SummaryComment>, String> {
    Ok(list_comments(cli, item)?
        .into_iter()
        .filter(ListedComment::is_summary)
        .max_by(|a, b| a.created_at.cmp(&b.created_at))
        .map(|c| SummaryComment {
            id: c.id,
            at: c.created_at,
            attachments: attachment_suffix(&c.body, None).1,
            attachment_rounds: Vec::new(),
        }))
}

fn list_comments(cli: &Path, item: &str) -> std::result::Result<Vec<ListedComment>, String> {
    let operation = "summary-list";
    let out = call(cli, operation, &["comments", "list", item])?;
    serde_json::from_slice(&out).map_err(|e| format!("{operation}: answer: {e}"))
}

/// Confirm the pending mutation before choosing files for another round.
/// An update names its comment. A create followed an empty summary list;
/// the safe list must identify one comment with its submitted body and
/// appended links before another acceptance can adopt that comment.
fn reconcile_attachments(
    cli: &Path,
    item: &str,
    previous: Option<SummaryComment>,
    pending: &PendingAttachments,
) -> std::result::Result<Option<SummaryComment>, String> {
    let mut summaries = list_comments(cli, item)?
        .into_iter()
        .filter(ListedComment::is_summary)
        .peekable();
    if let Some(mut comment) = previous {
        let live = summaries
            .find(|c| c.id == comment.id)
            .ok_or_else(|| format!("summary-reconcile: missing summary comment {}", comment.id))?;
        if let Some(links) = uploaded_to(&live.body, pending) {
            comment.attachments.extend(links);
            comment.attachment_rounds.push(pending.round.clone());
        } else {
            for link in attachment_suffix(&live.body, None).1 {
                if !comment.attachments.contains(&link) {
                    comment.attachments.push(link);
                }
            }
        }
        return Ok(Some(comment));
    }
    if summaries.peek().is_none() {
        return Ok(None);
    }
    let mut matches = summaries.filter_map(|c| {
        let links = uploaded_to(&c.body, pending)?;
        Some(SummaryComment {
            id: c.id,
            at: c.created_at,
            attachments: links,
            attachment_rounds: (pending.count > 0)
                .then(|| pending.round.clone())
                .into_iter()
                .collect(),
        })
    });
    let found = matches.next().ok_or_else(|| {
        format!(
            "summary-reconcile: no comment matches create draft for round {}",
            pending.round
        )
    })?;
    if matches.next().is_some() {
        return Err(format!(
            "summary-reconcile: multiple comments match create draft for round {}",
            pending.round
        ));
    }
    Ok(Some(found))
}

/// The tracker CLI appends one whole-line link per upload to the submitted
/// body. The read must match the submitted body once those links are removed
/// before the round gets a receipt. A failed upload leaves no such suffix.
fn uploaded_to(body: &str, pending: &PendingAttachments) -> Option<Vec<Attachment>> {
    let (prefix, links) = attachment_suffix(body, Some(pending.count));
    (prefix == pending.body && links.len() == pending.count).then_some(links)
}

/// The attachment links under a comment's body, as the CLI appended them
/// (`commands/comments.sh`: each upload's `![name](assetUrl)` or
/// `[name](assetUrl)` as its own paragraph after the body): the run of
/// whole-line links the body ends with, in body order, at most `limit` of
/// them where the mutation's `--attach` count is known. A summary whose own
/// last lines are such links is read with them on a found comment, so an
/// update renders those lines twice: a repeated line, never a lost upload.
fn attachment_suffix(body: &str, limit: Option<usize>) -> (&str, Vec<Attachment>) {
    let mut prefix = body.trim_end();
    let mut links = Vec::new();
    while limit.is_none_or(|count| links.len() < count) {
        let (before, line) = prefix.rsplit_once('\n').unwrap_or(("", prefix));
        let Some(link) = Attachment::parse(line) else {
            break;
        };
        links.push(link);
        prefix = before.trim_end();
    }
    links.reverse();
    (prefix, links)
}

impl Attachment {
    /// One link line as the CLI wrote it: `![name](url)` for an image,
    /// `[name](url)` otherwise, the name as the CLI escaped it.
    fn parse(line: &str) -> Option<Attachment> {
        let (image, rest) = match line.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        let inner = rest.strip_prefix('[')?.strip_suffix(')')?;
        let (name, url) = inner.rsplit_once("](")?;
        if url.is_empty() || url.contains(char::is_whitespace) {
            return None;
        }
        Some(Attachment {
            name: name.to_owned(),
            url: url.to_owned(),
            image,
        })
    }

    /// The link line, byte for byte as [`Attachment::parse`] read it.
    fn render(&self) -> String {
        let bang = if self.image { "!" } else { "" };
        format!("{bang}[{}]({})", self.name, self.url)
    }
}

/// One tracker CLI call through the one runner: its stdout on success, or
/// the cause (the runner's refusal, or the exit and the first line said).
#[allow(
    clippy::disallowed_methods,
    reason = "the acceptance's calls of the tracker CLI through the one runner, after the close committed: the item's comment list, then the one post of the round's summary"
)]
fn call(
    cli: &Path,
    operation: &'static str,
    args: &[&str],
) -> std::result::Result<Vec<u8>, String> {
    let out = host::run_tagged("accept", "linear", cli, operation, args, POST_TIMEOUT)
        .map_err(|e| format!("{operation}: {e}"))?;
    if !out.status.success() {
        let line = host::stderr_text(&out)
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim()
            .to_owned();
        return Err(format!(
            "{operation}: exit {}: {line}",
            out.status.code().unwrap_or(-1)
        ));
    }
    Ok(out.stdout)
}

/// The CLI's answer to a comment mutation (`commands/comments.sh`,
/// `normalize_mutation_response`): `data` is the mutation's payload, whose
/// `comment` carries the id and the body as the tracker stored it.
#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    data: AnswerData,
}

#[derive(Default, Deserialize)]
struct AnswerData {
    #[serde(default)]
    comment: Option<AnswerComment>,
}

#[derive(Deserialize)]
struct AnswerComment {
    #[serde(default)]
    id: String,
    #[serde(default)]
    body: String,
}

/// One comment of the CLI's list answer (`commands/comments.sh` `list`, the
/// safe shape `format_comments_list` prints): the id, the body the heading
/// and the links are read from and the creation stamp the newest is chosen
/// by.
#[derive(Deserialize)]
struct ListedComment {
    #[serde(default)]
    id: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    user_id: String,
    #[serde(default)]
    bot_actor_id: Nullable<String>,
}

impl ListedComment {
    fn is_summary(&self) -> bool {
        !self.id.is_empty() && self.body.trim_start().starts_with(SUMMARY_HEADING)
    }

    fn is_hosted_summary(&self, author: &ApprovalVerification, body: &str) -> bool {
        let same_author = match (&author.kind, &self.bot_actor_id) {
            (CommentAuthorKind::Bot, Nullable::Present(id)) => *id == author.actor,
            (CommentAuthorKind::User, Nullable::Null) => self.user_id == author.actor,
            _ => false,
        };
        same_author
            && !self.id.is_empty()
            && !self.created_at.is_empty()
            && self.body.trim_end() == body.trim_end()
    }
}

// --- the container close ----------------------------------------------------------------

/// What a container close answers its caller: the one stdout line merge-pr
/// § 6 and the overseer's Verification route read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainerClosed {
    /// `closed ID`: the completion and its required work succeeded, or the
    /// parent already stood Done or Canceled.
    Closed { parent: String },
    /// `deferred` with the children still open; bare where the lock's
    /// wait passed.
    Deferred { pending: Vec<String> },
    /// `held ID RESET`: the tracker's quota hold stopped the completion,
    /// `RESET` its selected retry time or `unavailable`.
    Held { parent: String, reset: String },
}

impl ContainerClosed {
    pub fn line(&self) -> String {
        match self {
            ContainerClosed::Closed { parent } => format!("closed {parent}"),
            ContainerClosed::Deferred { pending } => std::iter::once("deferred")
                .chain(pending.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(" "),
            ContainerClosed::Held { parent, reset } => format!("held {parent} {reset}"),
        }
    }
}

/// A container close's answer, with the diagnostics its caller keeps, each
/// one stderr line: the completion's own, `canceled`, `completion-held`.
#[derive(Debug)]
pub struct ContainerClose {
    pub answer: ContainerClosed,
    pub notes: Vec<String>,
}

/// A container close that refused: its key and fields, the lines before
/// it (each refused row with its remedy), and its exit status, 2 for a
/// usage refusal.
#[derive(Debug)]
pub struct ContainerRefused {
    pub key: &'static str,
    pub fields: Vec<(&'static str, String)>,
    pub notes: Vec<String>,
    pub exit: i32,
}

impl ContainerRefused {
    fn new(key: &'static str, fields: &[(&'static str, &str)]) -> ContainerRefused {
        ContainerRefused {
            key,
            fields: fields.iter().map(|(k, v)| (*k, (*v).to_owned())).collect(),
            notes: Vec::new(),
            exit: 1,
        }
    }

    /// `container-close: KEY field=value ...`, the line its caller greps.
    pub fn line(&self) -> String {
        let mut line = format!("container-close: {}", self.key);
        for (field, value) in &self.fields {
            line.push_str(&format!(" {field}={value}"));
        }
        line
    }
}

type Closing<T> = std::result::Result<T, ContainerRefused>;

/// How long a closer waits for another closer's lock before it answers
/// bare `deferred`.
const CONTAINER_LOCK_WAIT: Duration = Duration::from_secs(120);

/// The parent's read (`issues bulk-get ID --format=safe`, one row): its state
/// type and whether it is an in-PR bundle root, a work item its own PR
/// completes, by the linear package's one rule for that mark.
#[derive(Debug, Deserialize)]
struct ParentRead {
    state_type: String,
    in_pr_bundle: bool,
}

/// The complete, flattened children from `issues get ID --format=safe`.
#[derive(Debug, Deserialize)]
struct ChildrenOf {
    children: Vec<ChildRead>,
}

/// One child at any depth, each before its own children.
#[derive(Debug, Deserialize)]
struct ChildRead {
    id: String,
    title: String,
    state_type: String,
}

impl ChildRead {
    fn pending(&self) -> bool {
        !finished(&self.state_type)
    }
}

/// The one decision a close makes from its reads, first match wins; a row
/// whose input is not read yet asks for that read, so an in-PR bundle root
/// reads no child and an open child defers before the validation's
/// per-child reads.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Decision {
    Refuse(&'static str),
    ReadChildren,
    Keep,
    ReadValidation,
    Noop { canceled: bool },
    CloseCanceled,
    CloseDone { summary: bool },
}

fn decide(
    id: &str,
    parent: &ParentRead,
    children: Option<&[ChildRead]>,
    validation: Option<&[Value]>,
) -> Decision {
    if parent.in_pr_bundle {
        return Decision::Refuse("in-pr-bundle");
    }
    let Some(children) = children else {
        return Decision::ReadChildren;
    };
    if children.is_empty() {
        return Decision::Refuse("no-children");
    }
    if children.iter().any(ChildRead::pending) {
        return Decision::Keep;
    }
    let Some(results) = validation else {
        return Decision::ReadValidation;
    };
    let own = results.iter().find(|r| r["id"] == id);
    let listed = |key: &str| {
        own.and_then(|r| r[key].as_array())
            .is_some_and(|a| !a.is_empty())
    };
    if listed("container_open_boxes") {
        return Decision::Refuse("open-box");
    }
    if listed("errors") {
        return Decision::Refuse("checklist-invalid");
    }
    if results.iter().any(|r| refused_child(r, id)) {
        return Decision::Refuse("child-not-ok");
    }
    let state = parent.state_type.as_str();
    if children.iter().all(|c| dropped(&c.state_type)) {
        return match state {
            ended if finished(ended) => Decision::Noop {
                canceled: dropped(ended),
            },
            _ => Decision::CloseCanceled,
        };
    }
    if dropped(state) {
        return Decision::Refuse("parent-canceled");
    }
    let summarized = own.is_some_and(|r| r["has_summary"] == true);
    Decision::CloseDone {
        summary: state != "completed" && !summarized,
    }
}

fn refused_child(row: &Value, id: &str) -> bool {
    row["id"] != id && row["ok"] == false
}

/// The boxes a remedy names: each as text, sorted, unique.
fn boxes<'a>(values: impl Iterator<Item = &'a Value>) -> String {
    let mut names: Vec<String> = values
        .map(|v| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .collect();
    names.sort();
    names.dedup();
    names.join(", ")
}

/// The fix a refused row's cause names.
fn remedy(row: &Value, cause: &str, id: &str) -> String {
    let empty = Vec::new();
    let array = |key: &str| row[key].as_array().unwrap_or(&empty);
    match cause {
        "open-box" => format!(
            "Move each open box of {id} ({}) into its own child item, then rerun container-close.",
            boxes(array("container_open_boxes").iter())
        ),
        "checklist-invalid" => format!(
            "Correct the Post-merge fields of each box of {id} that errors names ({}), then rerun container-close.",
            boxes(array("errors").iter().map(|e| &e["box"]))
        ),
        "child-not-ok" => {
            let child = row["id"].as_str().unwrap_or("");
            let mut fixes = Vec::new();
            if row["state_ok"] != true {
                fixes.push("set it Done".to_owned());
            }
            if row["has_summary"] != true {
                fixes.push(format!(
                    "post a comment headed {SUMMARY_HEADING} with comments create {child} --body-file SUMMARY_FILE"
                ));
            }
            format!(
                "On {child}: {}, then rerun container-close.",
                fixes.join("; ")
            )
        }
        _ => format!("Move {id} to a live state so it closes Done, then rerun container-close."),
    }
}

/// The validation's rows, typed as the decision reads them: one row for the
/// parent with its summary, its open boxes, its errors and its child box,
/// and every other row's ok, state and summary.
fn validation_rows(answer: &Value, id: &str) -> Option<Vec<Value>> {
    let rows = answer.get("results")?.as_array()?;
    if rows.iter().filter(|r| r["id"] == id).count() != 1 {
        return None;
    }
    let typed = rows.iter().all(|r| {
        if r["id"] == id {
            r["has_summary"].is_boolean()
                && r["container_open_boxes"].is_array()
                && r["errors"].is_array()
                && (r["child_box"].is_null() || r["child_box"].is_number())
        } else {
            r["ok"].is_boolean() && r["state_ok"].is_boolean() && r["has_summary"].is_boolean()
        }
    });
    typed.then(|| rows.clone())
}

/// The shared main checkout `checkout` is a linked worktree of, or itself.
fn main_root(checkout: &Path) -> Closing<PathBuf> {
    let checkout = std::fs::canonicalize(checkout).map_err(|_| {
        ContainerRefused::new(
            "checkout-invalid",
            &[("arg1", &checkout.display().to_string())],
        )
    })?;
    let roots = agent_runtime::settings::roots(&checkout).map_err(|_| {
        ContainerRefused::new(
            "root-unresolved",
            &[("repository-checkout", &checkout.display().to_string())],
        )
    })?;
    let root = std::fs::canonicalize(&roots.common).map_err(|_| {
        ContainerRefused::new(
            "root-invalid",
            &[("main-repo-root", &roots.common.display().to_string())],
        )
    })?;
    let inside = container_git(&root, &["rev-parse", "--is-inside-work-tree"])
        .is_ok_and(|out| out.trim() == "true");
    if !inside {
        return Err(ContainerRefused::new(
            "not-worktree",
            &[("main-repo-root", &root.display().to_string())],
        ));
    }
    Ok(root)
}

#[allow(
    clippy::disallowed_methods,
    reason = "the container close's one git read of the shared checkout through the one runner"
)]
fn container_git(cwd: &Path, args: &[&str]) -> std::result::Result<String, String> {
    let out = host::run_tagged_in(
        "container-close",
        "git",
        Path::new("git"),
        "git",
        args,
        host::Place {
            cwd: Some(cwd),
            env: &[],
        },
        POST_TIMEOUT,
    )
    .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(host::stdout_text(&out))
    } else {
        Err(host::stderr_text(&out))
    }
}

/// Close the Linear container `parent` once its last child is Done or
/// Canceled: it ticks the parent's "Every child Done or cancelled" box with
/// an Evidence line naming each child's state and sets Done with the bundle
/// summary, or sets Canceled when every child was canceled. One lock under
/// the shared main checkout, `tmp/container-close.lock`, serializes every
/// container's close across its linked checkouts. The close decides its own
/// parent alone: whether a container's own parent closes after it is the
/// workflow's to ask.
pub fn container_close(
    tracker_cli: &Path,
    checkout: &Path,
    parent: &str,
) -> Closing<ContainerClose> {
    let root = main_root(checkout)?;
    let shaped = parent
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && parent
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && !parent.contains("..");
    if !shaped {
        let mut refused = ContainerRefused::new("invalid-parent", &[("parent-id", parent)]);
        refused.exit = 2;
        return Err(refused);
    }
    let tmp = root.join("tmp");
    create_dir(&tmp).map_err(|_| ContainerRefused::new("temp-failed", &[("parent", parent)]))?;
    locked_close(&tmp.join("container-close"), || {
        close_held(tracker_cli, &root, parent)
    })
}

/// `f` under the lock every closer of this checkout takes, waiting up to
/// [`CONTAINER_LOCK_WAIT`] for it: a wait that passes answers bare
/// `deferred`; a lock that cannot be taken refuses `lock-failed`.
#[allow(
    clippy::disallowed_methods,
    reason = "the container close's own lock beside the shared checkout's tmp/, the file every closer, the released flock(1) ones among them, locks; no record is behind it"
)]
fn locked_close(
    lock: &Path,
    f: impl FnOnce() -> Closing<ContainerClose>,
) -> Closing<ContainerClose> {
    let parent_lock = |cause: String| ContainerRefused::new("lock-failed", &[("lock-rc", &cause)]);
    let mut guard = agent_runtime::record::lock(lock).map_err(|e| parent_lock(e.to_string()))?;
    let wait = agent_runtime::record::Wait {
        limit: CONTAINER_LOCK_WAIT,
        ..agent_runtime::record::Wait::DEFAULT
    };
    let mut held = None;
    let ran = guard.with_wait(&wait.start(), || {
        held = Some(f());
        Ok(())
    });
    match (ran, held) {
        (Ok(()), Some(answer)) => answer,
        (Err(e), None) if e.key() == "lock-timeout" => Ok(ContainerClose {
            answer: ContainerClosed::Deferred {
                pending: Vec::new(),
            },
            notes: Vec::new(),
        }),
        (Err(e), _) => Err(parent_lock(e.to_string())),
        (Ok(()), None) => unreachable!("the lock ran its body"),
    }
}

/// The close under the lock: the reads the decision asks for, then its one
/// mutation.
fn close_held(tracker_cli: &Path, root: &Path, id: &str) -> Closing<ContainerClose> {
    let refuse = |key: &'static str| ContainerRefused::new(key, &[("parent-id", id)]);
    let linear = |operation: &'static str, args: &[&str], failed: &'static str| {
        read_tracker(tracker_cli, operation, args).map_err(|read| match read {
            TrackerRead::Missing => ContainerRefused::new(
                "linear-missing",
                &[("linear", &tracker_cli.display().to_string())],
            ),
            TrackerRead::Failed => refuse(failed),
        })
    };
    let bytes = linear(
        "parent",
        &["issues", "bulk-get", id, "--format=safe"],
        "parent-unreadable",
    )?;
    let [parent]: [ParentRead; 1] = serde_json::from_slice::<Vec<ParentRead>>(&bytes)
        .ok()
        .and_then(|rows| rows.try_into().ok())
        .ok_or_else(|| refuse("parent-response"))?;
    let mut children: Option<Vec<ChildRead>> = None;
    let mut validation: Option<Vec<Value>> = None;
    let decision = loop {
        match decide(id, &parent, children.as_deref(), validation.as_deref()) {
            Decision::ReadChildren => {
                let bytes = linear(
                    "children",
                    &["issues", "get", id, "--format=safe"],
                    "children-unreadable",
                )?;
                let answer: ChildrenOf =
                    serde_json::from_slice(&bytes).map_err(|_| refuse("children-response"))?;
                if answer.children.iter().any(|c| c.id.is_empty()) {
                    return Err(refuse("children-response"));
                }
                children = Some(answer.children);
            }
            Decision::ReadValidation => {
                let bytes = linear(
                    "validation",
                    &[
                        "issues",
                        "validate-completion",
                        id,
                        "--include-children-of",
                        id,
                        "--container",
                    ],
                    "validation-failed",
                )?;
                let answer: Value =
                    serde_json::from_slice(&bytes).map_err(|_| refuse("validation-result"))?;
                validation =
                    Some(validation_rows(&answer, id).ok_or_else(|| refuse("validation-result"))?);
            }
            other => break other,
        }
    };
    let children = children.unwrap_or_default();
    let results = validation.unwrap_or_default();
    let mut notes = Vec::new();
    let canceled_note = format!("container-close: canceled parent-id={id}");
    let mutation: Vec<String> = match &decision {
        Decision::ReadChildren | Decision::ReadValidation => {
            unreachable!("the loop reads until the decision acts")
        }
        Decision::Refuse(cause) => {
            let mut refused = ContainerRefused::new("completion-refused", &[("parent-id", id)]);
            if matches!(*cause, "in-pr-bundle" | "no-children") {
                refused.key = *cause;
                return Err(refused);
            }
            refused.fields.push(("cause", (*cause).to_owned()));
            for row in results.iter().filter(|r| {
                if *cause == "child-not-ok" {
                    refused_child(r, id)
                } else {
                    r["id"] == id
                }
            }) {
                let mut row = row.clone();
                row["remedy"] = Value::from(remedy(&row, cause, id));
                refused.notes.push(row.to_string());
            }
            return Err(refused);
        }
        Decision::Keep => {
            return Ok(ContainerClose {
                answer: ContainerClosed::Deferred {
                    pending: children
                        .iter()
                        .filter(|c| c.pending())
                        .map(|c| c.id.clone())
                        .collect(),
                },
                notes,
            });
        }
        Decision::Noop { canceled } => {
            if *canceled {
                notes.push(canceled_note);
            }
            return Ok(closed(root, id, notes));
        }
        Decision::CloseCanceled => {
            let bytes = linear("roles", &WORKFLOW_ROLES, "roles-unreadable")?;
            let roles: WorkflowRoles =
                serde_json::from_slice(&bytes).map_err(|_| refuse("roles-response"))?;
            vec![
                "issues".into(),
                "update".into(),
                id.into(),
                "--state".into(),
                roles.states.canceled,
            ]
        }
        Decision::CloseDone { .. } => vec!["issues".into(), "complete".into(), id.into()],
    };
    let run = RunDir::create(root, id)
        .map_err(|_| ContainerRefused::new("temp-failed", &[("parent", id)]))?;
    let held = HeldDir::of(root, id);
    let mut mutation = mutation;
    let mut summary_built = false;
    if let Decision::CloseDone { summary: true } = decision {
        let rows: String = children
            .iter()
            .filter(|c| !dropped(&c.state_type))
            .map(|c| format!("{}\t{}\t{}\n", c.id, c.title, c.state_type))
            .collect();
        let summary = match held.summary_for(&rows) {
            Some(summary) => summary,
            None => {
                let mut summary = "## Bundle Complete\n\n".to_owned();
                for child in children.iter().filter(|c| !dropped(&c.state_type)) {
                    if child.state_type != "completed" {
                        return Err(ContainerRefused::new(
                            "summary-state",
                            &[("id", &child.id), ("state-type", &child.state_type)],
                        ));
                    }
                    let reference = child_pr(root, &child.id, &mut notes)?;
                    summary.push_str(&format!(
                        "- {} ✓ {} — PR {reference}\n",
                        child.id, child.title
                    ));
                }
                summary
            }
        };
        run.write("children.tsv", &rows)
            .map_err(|_| refuse("summary-rows"))?;
        run.write("summary.md", &summary)
            .map_err(|_| refuse("summary-rows"))?;
        mutation.extend(["--summary-file".to_owned(), run.path("summary.md")]);
        summary_built = true;
    }
    if let Decision::CloseDone { .. } = decision
        && let Some(child_box) = results
            .iter()
            .find(|r| r["id"] == id)
            .and_then(|r| r["child_box"].as_u64())
            .filter(|b| {
                let own = results.iter().find(|r| r["id"] == id);
                ["unmet_branch_boxes", "missing_evidence_boxes"]
                    .iter()
                    .any(|key| {
                        own.and_then(|r| r[*key].as_array())
                            .is_some_and(|a| a.iter().any(|v| v.as_u64() == Some(*b)))
                    })
            })
    {
        let states: Vec<String> = children
            .iter()
            .map(|c| {
                let word = if dropped(&c.state_type) {
                    "Canceled"
                } else {
                    "Done"
                };
                format!("{} {word}", c.id)
            })
            .collect();
        let evidence = format!(
            "{child_box}: container-close read every child Done or Canceled: {}\n",
            states.join(", ")
        );
        run.write("evidence", &evidence)
            .map_err(|_| refuse("evidence-failed"))?;
        mutation.extend([
            "--done-when-met".to_owned(),
            child_box.to_string(),
            "--evidence-file".to_owned(),
            run.path("evidence"),
        ]);
    }
    let args: Vec<&str> = mutation.iter().map(String::as_str).collect();
    let out = mutate_tracker(tracker_cli, &args).map_err(|_| refuse("completion-failed"))?;
    let stderr = host::stderr_text(&out);
    notes.extend(stderr.lines().filter(|l| !l.is_empty()).map(str::to_owned));
    if !out.status.success() {
        let Some((requests_reset, reset)) = crate::watch::tracker::Quota::receipt_resets(&stderr)
        else {
            let mut refused = refuse("completion-failed");
            refused.notes = notes;
            return Err(refused);
        };
        let kept = if summary_built {
            held.keep(&run)
                .map_or_else(|_| "unkept".to_owned(), |p| p.display().to_string())
        } else {
            "none".to_owned()
        };
        notes.push(format!(
            "container-close: completion-held parent-id={id} requests-reset={requests_reset} hold-reset={reset} summary={kept}"
        ));
        return Ok(ContainerClose {
            answer: ContainerClosed::Held {
                parent: id.to_owned(),
                reset,
            },
            notes,
        });
    }
    if decision == Decision::CloseCanceled {
        notes.push(canceled_note);
    }
    Ok(closed(root, id, notes))
}

/// `closed ID`, the held inputs released once the required work succeeded
/// (`held-release` on stderr where they could not be removed).
fn closed(root: &Path, id: &str, mut notes: Vec<String>) -> ContainerClose {
    let held = HeldDir::of(root, id);
    if held.release().is_err() {
        notes.push(format!(
            "container-close: held-release held-dir={}",
            held.dir.display()
        ));
    }
    ContainerClose {
        answer: ContainerClosed::Closed {
            parent: id.to_owned(),
        },
        notes,
    }
}

/// A child's merged pull request for the summary line, `#N`, or
/// `unavailable` where a valid lookup matched none; `lookup failed`, with
/// `gh-missing` on stderr, where no `gh` runs, since no rerun can produce
/// the reference there. A lookup that failed or would not parse refuses,
/// leaving the parent open and the summary unwritten. The caller's
/// `GH_REPO` and `GITHUB_REPOSITORY` are set empty, so a value the caller
/// carries never names another repository than the shared checkout's.
fn child_pr(root: &Path, child: &str, notes: &mut Vec<String>) -> Closing<String> {
    let gh = crate::watch::github::handle(Path::new("gh"))
        .tagged("container-close")
        .in_dir(root)
        .adding_env(vec![
            ("GH_REPO".to_owned(), std::ffi::OsString::new()),
            ("GITHUB_REPOSITORY".to_owned(), std::ffi::OsString::new()),
        ]);
    let args = [
        "pr",
        "list",
        "--state",
        "merged",
        "--search",
        child,
        "--limit",
        "100",
        "--json",
        "number,headRefName,mergedAt,isCrossRepository",
    ];
    let unresolved = || ContainerRefused::new("pr-unresolved", &[("child-id", child)]);
    let stdout = match gh.run("child-pr", &args, None) {
        Ok(crate::verify::Answer::Printed { stdout, .. }) => stdout,
        Ok(crate::verify::Answer::Failed(_)) => return Err(unresolved()),
        Err(crate::verify::Unrun::Runner(agent_runtime::Error::NotStarted { .. })) => {
            notes.push(format!("container-close: gh-missing child-id={child}"));
            return Ok("lookup failed".to_owned());
        }
        Err(_) => return Err(unresolved()),
    };
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Merged {
        number: u64,
        head_ref_name: String,
        merged_at: String,
        #[serde(default)]
        is_cross_repository: bool,
    }
    let rows: Vec<Merged> = serde_json::from_slice(&stdout)
        .map_err(|_| ContainerRefused::new("pr-response", &[("child-id", child)]))?;
    let needle = child.to_ascii_lowercase();
    let own = rows
        .iter()
        .filter(|r| !r.is_cross_repository)
        .filter(|r| {
            let branch = r.head_ref_name.to_ascii_lowercase();
            let branch = branch.rsplit('/').next().unwrap_or("");
            branch == needle
                || branch.starts_with(&format!("{needle}-"))
                || branch.starts_with(&format!("{needle}_"))
        })
        .max_by(|a, b| a.merged_at.cmp(&b.merged_at));
    Ok(own.map_or_else(|| "unavailable".to_owned(), |r| format!("#{}", r.number)))
}

/// Why a tracker read gave no answer: the CLI never started, or it failed.
enum TrackerRead {
    Missing,
    Failed,
}

/// One tracker read through the CLI, its stdout on exit 0.
#[allow(
    clippy::disallowed_methods,
    reason = "the container close's tracker reads through the one runner"
)]
fn read_tracker(
    cli: &Path,
    operation: &'static str,
    args: &[&str],
) -> std::result::Result<Vec<u8>, TrackerRead> {
    let out = host::run_tagged(
        "container-close",
        "linear",
        cli,
        operation,
        args,
        POST_TIMEOUT,
    )
    .map_err(|e| match e {
        agent_runtime::Error::NotStarted { .. } => TrackerRead::Missing,
        _ => TrackerRead::Failed,
    })?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(TrackerRead::Failed)
    }
}

/// The completion's one mutation through the tracker CLI, its output read
/// whole: its stderr is the caller's to keep, and a quota line on it holds.
#[allow(
    clippy::disallowed_methods,
    reason = "controller completions use the one tracker mutation runner"
)]
fn mutate_tracker(cli: &Path, args: &[&str]) -> std::result::Result<std::process::Output, String> {
    host::run_tagged(
        "container-close",
        "linear",
        cli,
        "complete",
        args,
        POST_TIMEOUT,
    )
    .map_err(|e| e.to_string())
}

/// This run's own inputs under the shared checkout's `tmp/`, removed when
/// the run ends.
struct RunDir {
    dir: PathBuf,
}

impl RunDir {
    #[allow(
        clippy::disallowed_methods,
        reason = "the container close's own run directory, created exclusively under the shared checkout's tmp/"
    )]
    fn create(root: &Path, id: &str) -> std::io::Result<RunDir> {
        let dir = root
            .join("tmp")
            .join(format!("container-close-{id}.{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        Ok(RunDir { dir })
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).display().to_string()
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the container close's own input file in its run directory"
    )]
    fn write(&self, name: &str, text: &str) -> std::io::Result<()> {
        std::fs::write(self.dir.join(name), text)
    }
}

impl Drop for RunDir {
    #[allow(
        clippy::disallowed_methods,
        reason = "the container close's own run directory, removed when the run ends"
    )]
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A rate-limited completion's inputs, kept under the shared checkout as
/// `tmp/container-close-held/ID/` for the next run; the lock every closer
/// holds owns the path, so no closer sees it half-written.
struct HeldDir {
    dir: PathBuf,
}

impl HeldDir {
    fn of(root: &Path, id: &str) -> HeldDir {
        HeldDir {
            dir: root.join("tmp").join("container-close-held").join(id),
        }
    }

    /// The held summary where its rows are exactly `rows`, the children it
    /// was built from; rows that differ or cannot be read rebuild it.
    #[allow(
        clippy::disallowed_methods,
        reason = "the container close's read of its own held inputs, under its lock"
    )]
    fn summary_for(&self, rows: &str) -> Option<String> {
        let held_rows = std::fs::read_to_string(self.dir.join("children.tsv")).ok()?;
        (held_rows == rows)
            .then(|| std::fs::read_to_string(self.dir.join("summary.md")).ok())
            .flatten()
    }

    /// Keep this run's summary and rows, the previous summary removed first, so a
    /// move that fails part way leaves no summary beside rows it was not
    /// built from.
    #[allow(
        clippy::disallowed_methods,
        reason = "the container close's own held inputs, moved under its lock"
    )]
    fn keep(&self, run: &RunDir) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(&self.dir)?;
        match std::fs::remove_file(self.dir.join("summary.md")) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        std::fs::rename(run.dir.join("children.tsv"), self.dir.join("children.tsv"))?;
        std::fs::rename(run.dir.join("summary.md"), self.dir.join("summary.md"))?;
        Ok(self.dir.join("summary.md"))
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the container close's own held inputs, released once the completion succeeded"
    )]
    fn release(&self) -> std::io::Result<()> {
        for name in ["summary.md", "children.tsv"] {
            match std::fs::remove_file(self.dir.join(name)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        match std::fs::remove_dir(&self.dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "the shared checkout's tmp/ the container close's lock and inputs live in"
)]
fn create_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fix_summary_uses_its_round_even_if_the_advisory_stage_write_failed() {
        let heading = "## Fix Summary (round r1)";
        let marked = format!("{heading}\n\nEvidence [report](https://example.test/report)");
        for (kind, body) in [
            (StageKind::Dev, marked.as_str()),
            (
                StageKind::Dev,
                "## Fix Summary\n\nEvidence [report](https://example.test/report)",
            ),
            (
                StageKind::Fix,
                "Evidence [report](https://example.test/report)",
            ),
        ] {
            assert_eq!(
                fix_summary_body(kind, heading, body).as_deref(),
                Some(marked.as_str())
            );
        }
        assert!(
            fix_summary_body(
                StageKind::Implement,
                heading,
                "## Completion Summary\n\nImplemented."
            )
            .is_none()
        );
    }

    #[cfg(unix)]
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "write the fake tracker CLI and its fixture files"
    )]
    fn a_lost_fix_comment_reply_reuses_the_rounds_comment_and_uploads() {
        use std::os::unix::fs::PermissionsExt;

        for uploads in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("workflow-state-KEN-1.json");
            let cli = dir.path().join("linear");
            let initial = serde_json::json!({"id":"implementation", "body":"## Completion Summary\n\nOriginal implementation."});
            let body =
                "## Fix Summary (round r1)\n\nEvidence [report](https://example.test/report)";
            let link = "\n\n![shot.png](https://example.test/shot.png)";
            let posted = if uploads {
                format!("{body}{link}")
            } else {
                body.to_owned()
            };
            let prior = serde_json::json!([initial]);
            let after =
                serde_json::json!([initial, {"id":"fix", "body":posted, "created_at":"stamp"}]);
            std::fs::write(dir.path().join("before.json"), prior.to_string()).unwrap();
            std::fs::write(dir.path().join("after.json"), after.to_string()).unwrap();
            std::fs::write(dir.path().join("body.md"), body).unwrap();
            std::fs::write(
                &cli,
                r#"#!/bin/sh
set -eu
root=${0%/*}
case "$2" in
    list)
        if test -f "$root/landed"; then cat "$root/after.json"; else cat "$root/before.json"; fi
        ;;
    create)
        test "$3" = KEN-1
        test "$4" = --body-file
        cmp "$5" "$root/body.md"
        test ! -f "$root/landed"
        touch "$root/landed"
        exit 4
        ;;
    *) exit 8 ;;
esac
"#,
            )
            .unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
            let screenshot = [dir.path().join("shot.png")];
            let attachments = if uploads { screenshot.as_slice() } else { &[] };
            let post = || {
                post_fix_summary(
                    &path,
                    &cli,
                    "KEN-1",
                    Locking::FLOCK,
                    body,
                    attachments,
                    "now",
                )
            };
            assert!(
                post()
                    .unwrap_err()
                    .starts_with("fix-summary-create: exit 4")
            );
            assert_eq!(
                post().unwrap(),
                SummaryPost::Created {
                    id: "fix".into(),
                    at: "stamp".into()
                }
            );
        }
    }

    /// The links the CLI appends are read back whole and in order, bounded
    /// by the mutation's count where known; a body line that is not a link
    /// ends the run. The defect: a link lost or a body line taken for one.
    #[test]
    fn the_links_under_a_body_are_the_trailing_run_of_link_lines() {
        let body = "## Completion Summary\n\n- `a` - done\n\n![a.png](https://u/a)\n\n[notes.pdf](https://u/n)\n";
        let (prefix, links) = attachment_suffix(body, None);
        assert_eq!(prefix, "## Completion Summary\n\n- `a` - done");
        assert_eq!(
            links.iter().map(Attachment::render).collect::<Vec<_>>(),
            ["![a.png](https://u/a)", "[notes.pdf](https://u/n)"]
        );
        assert!(links[0].image);
        assert!(!links[1].image);
        let (prefix, links) = attachment_suffix(body, Some(1));
        assert!(prefix.ends_with("![a.png](https://u/a)"));
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].name, "notes.pdf");
        assert!(attachment_suffix(body, Some(0)).1.is_empty());
        assert!(
            attachment_suffix("## Completion Summary\n\n[x](u) and more\n", None)
                .1
                .is_empty()
        );
        assert_eq!(attachment_suffix("[](https://u/a)\n", None).1.len(), 1);
        assert!(attachment_suffix("[a]()\n", None).1.is_empty());
        assert!(attachment_suffix("[a](u v)\n", None).1.is_empty());
        assert_eq!(
            attachment_suffix("![re\\]port.png](https://u/r)\n", None).1[0].name,
            "re\\]port.png"
        );
    }
}
